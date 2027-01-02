//! Multi-session P2P tunnel manager supporting Many-to-One, Mesh, hot-reloadable
//! port mapping, dedicated RPC streams (`CONTROL_RPC_RULE_IDX`), and optional TUN.

use std::collections::{BTreeSet, HashMap};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use p2p_core::constants::{NAT_CONE, NAT_LINEAR_SYMMETRIC, NAT_RANDOM_SYMMETRIC, NAT_UNCLASSIFIED};
use p2p_core::{PunchConfig, PunchEngine};
use p2p_proto::{
    AgentToController, DeviceInfo, LinkPathKind, LinkStatus, MappingProto, NetworkConfig,
    NetworkMode, PeerEndpointInfo, PortMappingRule, TransportPreference, CONTROL_RPC_RULE_IDX,
    TUN_CHANNEL_ID,
};
use p2p_rpc::{handle_rpc_stream, OsPowerExecutor, PowerExecutor, RpcClient};
use p2p_tunnel::{
    IncomingStreamEvent, TunnelConfig, TunnelError, TunnelSession, TunnelTcpStream,
    TunnelTransport, UdpTransport,
};
use rand::RngCore;
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{mpsc, Notify, RwLock};
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

use crate::config::{now_unix, AgentConfig};
use crate::discovery::{self, DiscoveredCandidates};
use crate::warm_pool::WarmUdpPool;

const CANDIDATE_CACHE_TTL: Duration = Duration::from_secs(60);
const UNKNOWN_CANDIDATE_CACHE_TTL: Duration = Duration::from_secs(10);
const PRESERVE_STALE_CACHE_MAX_AGE: Duration = Duration::from_secs(600);
const FAILED_PHASE_TTL: Duration = Duration::from_secs(2);
const IN_FLIGHT_TTL: Duration = Duration::from_secs(30);
const INBOUND_DUPLICATE_OFFER_DEDUP_WINDOW: Duration = Duration::from_secs(6);
const PENDING_OFFER_TTL: Duration = Duration::from_secs(30);
const PENDING_OFFER_ANSWER_TIMEOUT: Duration = Duration::from_secs(6);
const PENDING_OFFER_YIELD_AGE: Duration = Duration::from_secs(4);
const PUNCH_ENGINE_FAST_TIMEOUT: Duration = Duration::from_secs(6);
const PUNCH_ENGINE_SYMMETRIC_TIMEOUT: Duration = Duration::from_secs(16);
const FAST_STUN_TIMEOUT: Duration = Duration::from_millis(1_400);
const FALLBACK_CONTROLLER_STUN_TIMEOUT: Duration = Duration::from_millis(2_500);
const IPV6_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(3);
const IPV4_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(6);
const IPV6_FAILURE_COOLDOWN: Duration = Duration::from_secs(30);
const IPV6_FAILURE_COOLDOWN_MAX: Duration = Duration::from_secs(600);
const IPV6_FAILURE_COOLDOWN_DOUBLE_SYMMETRIC: Duration = Duration::from_secs(5);
const IPV6_ESTABLISHED_NO_BLACKLIST_MIN_AGE: Duration = Duration::from_secs(5);
const IPV6_WARMUP_MAGIC: &[u8; 8] = b"P2PV6PN\0";
/// Front-loaded simultaneous-open warmup inter-packet intervals (10 packets over 900ms):
/// 5 fast intervals (60ms) for low-RTT links followed by 4 steady intervals (150ms) so overseas
/// controller signaling latency (~150-300ms) never outlasts the pinhole warmup window.
const IPV6_WARMUP_INTERVALS_MS: &[u64] = &[60, 60, 60, 60, 60, 150, 150, 150, 150];
const HAPPY_EYEBALLS_WAN_HEADSTART: Duration = Duration::from_millis(180);
const LAN_OVER_IPV6_HEADSTART: Duration = Duration::from_millis(40);
const MAX_IPV6_CANDIDATES: usize = 3;
/// Minimum cooldown between manual coordinated force-repunch triggers on the same agent.
const REPUNCH_DEBOUNCE: Duration = Duration::from_secs(3);
/// Per-peer rate limit on forced session eviction via `force_repunch: true` offers (anti-thrash).
const PEER_FORCE_EVICT_COOLDOWN: Duration = Duration::from_secs(5);

fn ipv6_cooldown_for_failures(failures: u32) -> Duration {
    match failures {
        0 | 1 => IPV6_FAILURE_COOLDOWN,
        2 => Duration::from_secs(120),
        _ => IPV6_FAILURE_COOLDOWN_MAX,
    }
}

fn ipv6_cooldown_for_pair(failures: u32, both_symmetric: bool) -> Duration {
    let base = ipv6_cooldown_for_failures(failures);
    if both_symmetric {
        base.min(IPV6_FAILURE_COOLDOWN_DOUBLE_SYMMETRIC)
    } else {
        base
    }
}

/// Exponential backoff after 2+ consecutive dual-symmetric (Mode 6/7/8/9) failures
/// to protect ONT conntrack tables from tight retry storms (`10s -> 30s -> 60s -> 120s`).
fn dual_sym_cooldown_for_failures(failures: u32) -> Option<Duration> {
    match failures {
        0 | 1 => None,
        2 => Some(Duration::from_secs(10)),
        3 => Some(Duration::from_secs(30)),
        4 => Some(Duration::from_secs(60)),
        _ => Some(Duration::from_secs(120)),
    }
}

/// Returns `true` only when a closed `DirectIpv6` session died before proving
/// established traffic (i.e. handshake/immediate path failure). An established
/// session that lived `>= 5s` or received authenticated packets died due to
/// roaming or network drop and must NOT blacklist IPv6.
fn should_blacklist_ipv6_on_session_close(
    established: bool,
    rx_packets: u64,
    uptime: Duration,
) -> bool {
    if !established {
        return true;
    }
    rx_packets == 0 && uptime < IPV6_ESTABLISHED_NO_BLACKLIST_MIN_AGE
}

/// RAII handle that immediately aborts the IPv6 simultaneous-open warmup task when dropped
/// (e.g., as soon as the IPv6 handshake succeeds, fails, or is cancelled by `race_three_way`).
#[must_use]
struct Ipv6WarmupGuard(tokio::task::JoinHandle<()>);

impl Drop for Ipv6WarmupGuard {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Send a bounded, front-loaded burst of lightweight 8-byte IPv6 simultaneous-open warmup
/// datagrams (`b"P2PV6PN\0"`) so stateful IPv6 firewalls open a bidirectional pinhole on both
/// initiator and responder sides across overseas signaling delays. Returns an [`Ipv6WarmupGuard`]
/// whose `Drop` immediately aborts the task so cancelled/completed races never leak packets.
#[cfg(test)]
fn spawn_ipv6_simultaneous_open_warmup(
    sock: Arc<UdpSocket>,
    target: SocketAddr,
) -> Ipv6WarmupGuard {
    spawn_ipv6_simultaneous_open_warmup_multi(sock, vec![target])
}

fn spawn_ipv6_simultaneous_open_warmup_multi(
    sock: Arc<UdpSocket>,
    targets: Vec<SocketAddr>,
) -> Ipv6WarmupGuard {
    let local_addr = sock.local_addr().ok();
    debug!(
        ?local_addr,
        ?targets,
        packets = IPV6_WARMUP_INTERVALS_MS.len() + 1,
        "Starting lifecycle-bound IPv6 simultaneous-open warmup"
    );
    let handle = tokio::spawn(async move {
        for &target in &targets {
            let _ = sock.send_to(IPV6_WARMUP_MAGIC, target).await;
        }
        for &delay_ms in IPV6_WARMUP_INTERVALS_MS {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            for &target in &targets {
                let _ = sock.send_to(IPV6_WARMUP_MAGIC, target).await;
            }
        }
    });
    Ipv6WarmupGuard(handle)
}

fn compute_v6_headstart(same_lan_24: bool, has_lan_path: bool) -> Duration {
    if same_lan_24 && has_lan_path {
        LAN_OVER_IPV6_HEADSTART
    } else {
        Duration::ZERO
    }
}

/// Returns `true` when `PunchAnswer` should run fast concurrent STUN on freshly
/// bound IPv4 WAN sockets. Never skips STUN solely because `same_lan_24` matched
/// when `want_wan_sockets` is true (e.g. two peers on different WANs that both
/// happen to use `192.168.1.0/24`).
fn should_run_punch_answer_wan_stun(
    loopback: bool,
    want_wan_sockets: bool,
    has_warm_v4: bool,
    has_fresh_v4: bool,
) -> bool {
    !loopback && want_wan_sockets && !has_warm_v4 && has_fresh_v4
}

/// Returns `true` when the 2.5s controller STUN fallback probe must run because
/// fast STUN yielded no public IPv4 mapping. Intentionally independent of
/// `lan_candidates` / `lan_socket` / `v6_sock` so a host with a LAN interface
/// never silently emits a LAN-only `PunchAnswer` or `PunchOffer` to a WAN peer.
fn should_run_fallback_controller_stun(
    loopback: bool,
    want_wan_sockets: bool,
    mapped_v4_empty: bool,
) -> bool {
    !loopback && want_wan_sockets && mapped_v4_empty
}

/// Returns `true` when a `PunchAnswer` to a true WAN peer (`want_wan_sockets && !same_lan_24`)
/// has neither a public IPv4 STUN mapping nor any IPv6 candidate. Sending a LAN-only
/// `PunchAnswer` (e.g. `192.168.1.2`) to a WAN peer is guaranteed to fail after a 16s punch
/// timeout; aborting cleanly lets peers retry immediately.
fn should_abort_wan_punch_answer(
    loopback: bool,
    want_wan_sockets: bool,
    same_lan_24: bool,
    mapped_v4_empty: bool,
    ans_v6_empty: bool,
) -> bool {
    !loopback && want_wan_sockets && !same_lan_24 && mapped_v4_empty && ans_v6_empty
}

fn count_public_ipv4_candidates(candidates: &[String]) -> usize {
    candidates
        .iter()
        .filter(|s| {
            s.parse::<SocketAddr>()
                .ok()
                .is_some_and(|a| match a.ip() {
                    IpAddr::V4(v4) => is_public_ipv4(v4),
                    IpAddr::V6(_) => false,
                })
        })
        .count()
}
const TUNNEL_HEARTBEAT_INTERVAL: Duration = Duration::from_millis(1000);
const ZOMBIE_SESSION_RX_STALE: Duration = Duration::from_millis(5000);
const HEALTHY_SESSION_OFFER_RX_STALE: Duration = Duration::from_millis(1_500);
const OFFER_GLARE_PROTECTION_WINDOW: Duration = Duration::from_secs(2);
const TUNNEL_IDLE_TIMEOUT: Duration = Duration::from_secs(15);
const IPV6_DEGRADATION_MIN_AGE_SECS: u64 = 10;
const IPV6_DEGRADATION_SAMPLES: u32 = 3;
const IPV6_DEGRADATION_LOSS_PCT: f64 = 5.0;
const IPV6_DEGRADATION_RTT_MS: f64 = 180.0;
const FORWARDER_STOP_TIMEOUT: Duration = Duration::from_millis(500);
const HOST_UDP_IDLE_REBIND: Duration = Duration::from_secs(20);
const HOST_UDP_DISCONNECTED_PRUNE: Duration = Duration::from_secs(30);
const HOST_UDP_IDLE_PRUNE: Duration = Duration::from_secs(120);
const STALE_REMOVED_PEER_TTL: Duration = Duration::from_secs(600);
const UDP_CLIENT_PORT_NOTIFY_CHANNEL: u16 = 0xFFFF;
const PREBOUND_V4_SOCKETS_CONE: usize = 2;
const PREBOUND_V4_SOCKETS_SYMMETRIC: usize = 3;
const MAX_HANDOFF_UDP_PAIRS: usize = 8;
const M13_PREDICT_WINDOW: usize = 20;
const M13_DENSE_WINDOW_MIN: usize = 64;
const M13_DENSE_WINDOW_MAX: usize = 256;

/// Errors produced by `SessionManager` operations.
#[derive(Debug, Error)]
pub enum AgentError {
    #[error("configuration error: {0}")]
    Config(String),
    #[error("peer '{0}' is not connected")]
    PeerNotConnected(String),
    #[error("tunnel error: {0}")]
    Tunnel(#[from] TunnelError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("protocol error: {0}")]
    Proto(String),
}

/// Active encrypted session entry keyed by `peer_device_id`.
pub struct PeerSessionEntry {
    pub peer_device_id: String,
    pub session: Arc<TunnelSession>,
    pub session_gen: u64,
    pub path_kind: LinkPathKind,
    pub peer_endpoint: String,
    pub phase_detail: String,
    pub attempt_count: u32,
    pub established_at_unix: u64,
    pub established_at: Instant,
    event_task: JoinHandle<()>,
}

impl PeerSessionEntry {
    pub fn abort_tasks(&self) {
        self.event_task.abort();
    }

    pub fn is_alive(&self) -> bool {
        !self.session.is_closed()
    }
}

struct ActiveForwarder {
    rule: PortMappingRule,
    rule_idx: u16,
    session_gen: u64,
    session: Arc<TunnelSession>,
    task: JoinHandle<()>,
}

struct ActiveTun {
    device: Arc<p2p_tun::TunDevice>,
    virtual_ip: Ipv4Addr,
    prefix_len: u8,
    #[allow(dead_code)]
    mtu: u16,
    external: bool,
    rx_task: JoinHandle<()>,
}

impl ActiveTun {
    fn shutdown(self) {
        self.rx_task.abort();
        drop(self.device);
    }
}

fn prefix_len_to_netmask(prefix_len: u8) -> Ipv4Addr {
    if prefix_len == 0 {
        Ipv4Addr::new(0, 0, 0, 0)
    } else {
        Ipv4Addr::from(u32::MAX << (32 - prefix_len.min(32)))
    }
}

/// Resolve the local device's `(Ipv4Addr, prefix_len)` from `NetworkConfig::virtual_cidr`
/// and `NetworkConfig::members`. If this device has no valid in-subnet `virtual_ip`,
/// tries remapping a stale out-of-subnet host suffix first, then deterministically
/// assigns an unused host IP inside `config.virtual_cidr`.
pub fn resolve_local_virtual_ip(device_id: &str, config: &NetworkConfig) -> Option<(Ipv4Addr, u8)> {
    let (addr_str, prefix_str) = config.virtual_cidr.trim().split_once('/')?;
    let base_ip: Ipv4Addr = addr_str.trim().parse().ok()?;
    let prefix_len: u8 = prefix_str.trim().parse().ok()?;
    if prefix_len == 0 || prefix_len > 32 {
        return None;
    }

    if prefix_len >= 31 {
        for member in &config.members {
            if member.device_id == device_id {
                if let Some(ref vip_str) = member.virtual_ip {
                    if let Ok(ip) = vip_str.trim().parse::<Ipv4Addr>() {
                        return Some((ip, prefix_len));
                    }
                }
            }
        }
        return Some((base_ip, prefix_len));
    }

    let mask = u32::MAX << (32 - prefix_len);
    let network = u32::from(base_ip) & mask;
    let broadcast = network | !mask;
    let host_mask = !mask;
    let is_valid_host = |ip: u32| (ip & mask) == network && ip != network && ip != broadcast;

    let mut used_ips: std::collections::HashSet<u32> = std::collections::HashSet::new();
    let mut stale_target_ip: Option<Ipv4Addr> = None;
    for member in &config.members {
        if let Some(ref vip_str) = member.virtual_ip {
            if let Ok(ip) = vip_str.trim().parse::<Ipv4Addr>() {
                let ip_u32 = u32::from(ip);
                if is_valid_host(ip_u32) {
                    if member.device_id == device_id {
                        return Some((ip, prefix_len));
                    }
                    used_ips.insert(ip_u32);
                } else if member.device_id == device_id && stale_target_ip.is_none() {
                    stale_target_ip = Some(ip);
                }
            }
        }
    }

    if let Some(stale_ip) = stale_target_ip {
        let candidate = network | (u32::from(stale_ip) & host_mask);
        if is_valid_host(candidate) && !used_ips.contains(&candidate) {
            return Some((Ipv4Addr::from(candidate), prefix_len));
        }
    }

    let host_count = broadcast.saturating_sub(network).saturating_sub(1);
    if host_count == 0 {
        return None;
    }

    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in device_id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let start_offset = (hash % u64::from(host_count)) as u32;

    for step in 0..host_count {
        let offset = (start_offset + step) % host_count;
        let candidate = network + 1 + offset;
        if !used_ips.contains(&candidate) {
            return Some((Ipv4Addr::from(candidate), prefix_len));
        }
    }

    None
}

#[cfg(target_os = "linux")]
fn install_linux_shared_routes(iface: &str, local_device_id: &str, config: &NetworkConfig) {
    for member in &config.members {
        if member.device_id == local_device_id {
            continue;
        }
        for cidr in &member.shared_routes {
            let trimmed = cidr.trim();
            if p2p_tun::Ipv4Cidr::parse(trimmed).is_none() {
                continue;
            }
            match std::process::Command::new("ip")
                .args(["route", "replace", trimmed, "dev", iface])
                .status()
            {
                Ok(status) if status.success() => {
                    info!(iface, route = %trimmed, peer = %member.device_id, "Installed Linux TUN shared route");
                }
                Ok(status) => {
                    warn!(iface, route = %trimmed, status = %status, "Failed to install Linux TUN shared route");
                }
                Err(e) => {
                    warn!(iface, route = %trimmed, error = %e, "Failed to invoke `ip route replace`");
                }
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn install_windows_shared_routes(iface: &str, local_device_id: &str, config: &NetworkConfig) {
    for member in &config.members {
        if member.device_id == local_device_id {
            continue;
        }
        for cidr in &member.shared_routes {
            let trimmed = cidr.trim();
            if p2p_tun::Ipv4Cidr::parse(trimmed).is_none() {
                continue;
            }
            let _ = std::process::Command::new("netsh")
                .args([
                    "interface",
                    "ipv4",
                    "add",
                    "route",
                    trimmed,
                    iface,
                    "store=active",
                ])
                .status();
        }
    }
}

struct PendingOffer {
    created_at: Instant,
    v6: Option<Arc<UdpSocket>>,
    v4_sockets: Vec<Arc<UdpSocket>>,
    v4_advertised: Vec<SocketAddr>,
    lan_socket: Option<Arc<UdpSocket>>,
}

struct HostUdpSocketEntry {
    target: String,
    socket: Arc<UdpSocket>,
    rx_task: JoinHandle<()>,
    last_activity: Instant,
    last_client_port: Option<u16>,
}

#[derive(Debug, Clone)]
struct PeerPunchPhase {
    state: String,
    path_kind: LinkPathKind,
    peer_endpoint: String,
    phase_detail: String,
    attempt_count: u32,
    updated_at_unix: u64,
    updated_instant: Instant,
}

#[derive(Debug, Clone)]
struct InFlightPunchMeta {
    session_id: String,
    is_inbound_responder: bool,
    started_at: Instant,
    remote_v4_endpoints: Vec<SocketAddr>,
}

impl InFlightPunchMeta {
    fn outbound(session_id: String, started_at: Instant) -> Self {
        Self {
            session_id,
            is_inbound_responder: false,
            started_at,
            remote_v4_endpoints: Vec::new(),
        }
    }

    fn inbound(
        session_id: String,
        started_at: Instant,
        remote_v4_endpoints: Vec<SocketAddr>,
    ) -> Self {
        Self {
            session_id,
            is_inbound_responder: true,
            started_at,
            remote_v4_endpoints,
        }
    }
}

fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    !ip.is_private()
        && !ip.is_loopback()
        && !ip.is_link_local()
        && !ip.is_unspecified()
        && !ip.is_broadcast()
        && !ip.is_multicast()
}

fn is_public_ipv6(ip: std::net::Ipv6Addr) -> bool {
    discovery::is_global_unicast_ipv6(ip)
}

/// Bind a UDP socket, enforcing `IPV6_V6ONLY` via `socket2` for IPv6 addresses
/// so Linux/Android dual-stack kernels never pollute IPv6 sockets with `::ffff:` packets.
async fn bind_udp_socket(addr: SocketAddr) -> std::io::Result<UdpSocket> {
    if addr.is_ipv6() {
        let sock = socket2::Socket::new(
            socket2::Domain::IPV6,
            socket2::Type::DGRAM,
            Some(socket2::Protocol::UDP),
        )?;
        sock.set_only_v6(true)?;
        sock.set_nonblocking(true)?;
        sock.bind(&addr.into())?;
        let std_sock: std::net::UdpSocket = sock.into();
        UdpSocket::from_std(std_sock)
    } else {
        UdpSocket::bind(addr).await
    }
}

/// Parse up to `max` deduplicated IPv6 socket endpoints (`port != 0`, loopback or global unicast).
fn parse_ipv6_candidates_up_to(candidates: &[String], max: usize) -> Vec<SocketAddr> {
    if max == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(max);
    for raw in candidates {
        let Ok(addr) = raw.trim().parse::<SocketAddr>() else {
            continue;
        };
        if let SocketAddr::V6(v6) = addr {
            if v6.port() == 0 {
                continue;
            }
            let ip = *v6.ip();
            if ip.is_loopback() || is_public_ipv6(ip) {
                let sa = SocketAddr::V6(v6);
                if !out.contains(&sa) {
                    out.push(sa);
                    if out.len() >= max {
                        break;
                    }
                }
            }
        }
    }
    out
}

/// Assemble up to `max` deduplicated IPv6 `"[ip]:port"` candidate strings,
/// prioritizing any STUN-mapped IPv6 address first, then `primary_v6`, then `extra_v6`.
fn collect_ipv6_offer_candidates(
    mapped_v6: Option<SocketAddr>,
    primary_v6: Option<std::net::Ipv6Addr>,
    extra_v6: &[std::net::Ipv6Addr],
    local_port: u16,
    max: usize,
) -> Vec<String> {
    if max == 0 {
        return Vec::new();
    }
    let mut out: Vec<String> = Vec::with_capacity(max);
    if let Some(SocketAddr::V6(mapped)) = mapped_v6 {
        if mapped.port() != 0 && (mapped.ip().is_loopback() || is_public_ipv6(*mapped.ip())) {
            out.push(SocketAddr::V6(mapped).to_string());
        }
    }
    if local_port != 0 {
        for ip in primary_v6.into_iter().chain(extra_v6.iter().copied()) {
            if out.len() >= max {
                break;
            }
            if is_public_ipv6(ip) {
                let cand = format!("[{ip}]:{local_port}");
                if !out.contains(&cand) {
                    out.push(cand);
                }
            }
        }
    }
    out
}

fn extract_public_v4_endpoints(candidates: &[String]) -> Vec<SocketAddr> {
    let mut endpoints: Vec<SocketAddr> = parse_ipv4_candidates(candidates)
        .into_iter()
        .filter(|addr| matches!(addr.ip(), IpAddr::V4(v4) if is_public_ipv4(v4)))
        .collect();
    endpoints.sort_unstable();
    endpoints.dedup();
    endpoints
}

fn peer_public_ip_changed(
    existing_peer_endpoint: &str,
    candidates: &[String],
    ipv6_candidates: &[String],
) -> bool {
    let Some(existing_ip) = existing_peer_endpoint
        .parse::<SocketAddr>()
        .ok()
        .map(|a| a.ip())
    else {
        return false;
    };
    let parsed_v4 = parse_ipv4_candidates(candidates);
    let incoming_pub_v4: Vec<Ipv4Addr> = parsed_v4
        .iter()
        .filter_map(|addr| match addr.ip() {
            IpAddr::V4(v4) if is_public_ipv4(v4) => Some(v4),
            _ => None,
        })
        .collect();
    let incoming_pub_v6: Vec<std::net::Ipv6Addr> = extract_ipv6_ips(ipv6_candidates)
        .into_iter()
        .filter(|v6| is_public_ipv6(*v6))
        .collect();

    if incoming_pub_v4.is_empty() && incoming_pub_v6.is_empty() {
        return false;
    }

    match existing_ip {
        IpAddr::V4(cur_v4) => {
            if is_public_ipv4(cur_v4) {
                if !incoming_pub_v4.is_empty() {
                    !incoming_pub_v4.contains(&cur_v4)
                } else {
                    !incoming_pub_v6.is_empty()
                }
            } else {
                let still_has_cur_v4 = parsed_v4.iter().any(|a| a.ip() == IpAddr::V4(cur_v4));
                !still_has_cur_v4
            }
        }
        IpAddr::V6(cur_v6) => {
            if is_public_ipv6(cur_v6) {
                if !incoming_pub_v6.is_empty() {
                    !incoming_pub_v6.contains(&cur_v6)
                } else {
                    !incoming_pub_v4.is_empty()
                }
            } else {
                true
            }
        }
    }
}

fn should_evict_existing_session_on_offer(
    established: bool,
    session_age: Duration,
    rx_elapsed: Duration,
    peer_restarted: bool,
    peer_ip_changed: bool,
) -> bool {
    if !established || rx_elapsed >= HEALTHY_SESSION_OFFER_RX_STALE || peer_restarted {
        return true;
    }
    peer_ip_changed && session_age >= OFFER_GLARE_PROTECTION_WINDOW
}

fn extract_ipv6_ips(candidates: &[String]) -> BTreeSet<std::net::Ipv6Addr> {
    candidates
        .iter()
        .filter_map(|s| {
            let trimmed = s.trim();
            if let Ok(SocketAddr::V6(v6)) = trimmed.parse::<SocketAddr>() {
                Some(*v6.ip())
            } else {
                trimmed
                    .trim_start_matches('[')
                    .trim_end_matches(']')
                    .parse::<std::net::Ipv6Addr>()
                    .ok()
            }
        })
        .collect()
}

fn extract_public_ipv4_ips(candidates: &[String]) -> BTreeSet<Ipv4Addr> {
    candidates
        .iter()
        .filter_map(|s| {
            let trimmed = s.trim();
            if let Ok(SocketAddr::V4(v4)) = trimmed.parse::<SocketAddr>() {
                is_public_ipv4(*v4.ip()).then_some(*v4.ip())
            } else {
                trimmed
                    .parse::<Ipv4Addr>()
                    .ok()
                    .filter(|ip| is_public_ipv4(*ip))
            }
        })
        .collect()
}

type GuestUdpClientState = Arc<RwLock<HashMap<u16, (Arc<UdpSocket>, Option<SocketAddr>)>>>;
type HostUdpSockets = Arc<RwLock<HashMap<(String, u16), HostUdpSocketEntry>>>;
type PendingClientPorts = Arc<RwLock<HashMap<(String, u16), u16>>>;
type PendingOffers = Arc<RwLock<HashMap<String, PendingOffer>>>;
type InFlightPeers = Arc<RwLock<HashMap<String, InFlightPunchMeta>>>;
type Ipv6Cooldowns = Arc<RwLock<HashMap<String, Instant>>>;
type Ipv6FailureCounts = Arc<RwLock<HashMap<String, u32>>>;
type DualSymCooldowns = Arc<RwLock<HashMap<String, Instant>>>;
type DualSymFailureCounts = Arc<RwLock<HashMap<String, u32>>>;
type PeerPhases = Arc<RwLock<HashMap<String, PeerPunchPhase>>>;

fn is_transient_udp_error(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::ConnectionRefused
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::Interrupted
            | std::io::ErrorKind::WouldBlock
    ) || err.raw_os_error() == Some(10054)
}

fn is_bind_conflict_error(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::AddrInUse | std::io::ErrorKind::PermissionDenied
    ) || matches!(err.raw_os_error(), Some(10013 | 10048))
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FailedForwarderKey {
    rule_id: String,
    proto: MappingProto,
    listen_addr: String,
    target_addr: String,
    target_device_id: String,
    session_gen: u64,
}

/// Coordinates N concurrent encrypted `TunnelSession`s (Many-to-One and Mesh),
/// hot-reloadable port mappings, RPC stream serving, and optional TUN state.
pub struct SessionManager {
    config: AgentConfig,
    psk: [u8; 32],
    power_executor: Arc<dyn PowerExecutor>,
    sessions: Arc<RwLock<HashMap<String, Arc<PeerSessionEntry>>>>,
    network_config: Arc<RwLock<NetworkConfig>>,
    /// Map from `rule_idx` -> `PortMappingRule` for incoming host-side TCP/UDP streams.
    host_rule_map: Arc<RwLock<HashMap<u16, PortMappingRule>>>,
    /// Active host-side UDP forwarding sockets & receiver tasks keyed by `(peer_device_id, channel_id)`.
    host_udp_sockets: HostUdpSockets,
    /// Pending guest client ephemeral ports reported via `UDP_CLIENT_PORT_NOTIFY_CHANNEL`.
    pending_client_ports: PendingClientPorts,
    /// Active guest-side listener tasks keyed by `rule.id`.
    guest_forwarders: Arc<RwLock<HashMap<String, ActiveForwarder>>>,
    /// Forwarder bind conflicts (`AddrInUse` / `PermissionDenied` / Win32 10013 / 10048)
    /// already reported for the exact `(rule, session_gen)` so subsequent ConfigPush
    /// frames do not spam duplicate bind errors.
    failed_forwarder_binds: Arc<RwLock<HashMap<FailedForwarderKey, String>>>,
    /// Active guest-side UDP sockets & last local client address keyed by `channel_id`.
    guest_udp_clients: GuestUdpClientState,
    mesh_router: Arc<p2p_tun::MeshRouter>,
    tun_handle: Arc<RwLock<Option<ActiveTun>>>,
    tun_last_error: Arc<RwLock<Option<String>>>,
    tun_active: Arc<RwLock<bool>>,
    /// Optional outbound WS sender for signaling responses (`PunchAnswer` / `LinkReport`).
    ws_out_tx: Arc<RwLock<Option<mpsc::Sender<AgentToController>>>>,
    /// Initiator UDP sockets held open across `PunchOffer` -> `PunchAnswer`, keyed by `session_id`.
    pending_offers: PendingOffers,
    /// Peers currently undergoing a punch handshake (`(session_token, started_at)`).
    in_flight_peers: InFlightPeers,
    /// Per-peer IPv6 failure cooldown deadlines; during cooldown bypass IPv6 and punch IPv4.
    ipv6_failed_until: Ipv6Cooldowns,
    /// Per-peer consecutive IPv6 failure counts driving exponential backoff (`30s -> 120s -> 600s`).
    ipv6_failure_counts: Ipv6FailureCounts,
    /// Per-peer dual-symmetric (Mode 6/7/8/9) backoff deadlines.
    dual_sym_failed_until: DualSymCooldowns,
    /// Per-peer consecutive Mode 6/7/8/9 failure counts (`10s -> 30s -> 60s -> 120s` after 2 failures).
    dual_sym_failure_counts: DualSymFailureCounts,
    /// Live per-peer punch/handshake/failure phase state for `link_statuses()`.
    peer_phases: PeerPhases,
    /// Notifier waking `ws_client` whenever link state or punch phase changes.
    link_report_notify: Arc<Notify>,
    /// Notifier waking `ws_client` to send an immediate `Heartbeat` (e.g. on transport_pref change).
    heartbeat_notify: Arc<Notify>,
    /// Controller-hosted STUN address received from `Welcome { stun_addr }`.
    controller_stun_addr: Arc<RwLock<Option<String>>>,
    /// Monotonic generation counter assigned to each registered `PeerSessionEntry`.
    next_session_gen: AtomicU64,
    /// Cached IPv6 / IPv4-STUN candidate discovery metadata.
    discovered_cache: Arc<RwLock<Option<DiscoveredCandidates>>>,
    /// Guards background non-blocking candidate discovery refreshes.
    discovery_in_flight: Arc<AtomicBool>,
    /// Persistent pre-warmed IPv4 UDP socket pool for zero-STUN-wait offers/answers.
    warm_pool: WarmUdpPool,
    /// Last known `nat_type` label per remote peer ID for Cone-vs-Cone fast-path sizing.
    known_peer_nats: Arc<RwLock<HashMap<String, String>>>,
    /// Latest peer endpoint metadata pushed by the controller via `ConfigPush`.
    known_peers: Arc<RwLock<HashMap<String, PeerEndpointInfo>>>,
    /// Notifier waking deferred cold-start reconcile once `ConfigPush` populates `known_peers`.
    known_peers_notify: Arc<Notify>,
    /// Instant of the last observed `online` state transition (`true -> false` or `false -> true`).
    peer_reconnected_at: Arc<RwLock<HashMap<String, Instant>>>,
    /// Consecutive severely-degraded health samples per IPv6 session `(session_gen, count)`.
    ipv6_degraded_samples: Arc<RwLock<HashMap<String, (u64, u32)>>>,
    /// Single-flight mutex serializing manual coordinated force-repunch execution.
    repunch_lock: Arc<tokio::sync::Mutex<()>>,
    /// Timestamp when the most recent manual coordinated force-repunch began (debounce & pre-repunch session check).
    last_repunch_started: Arc<RwLock<Option<Instant>>>,
    /// Per-peer last timestamp of an accepted `force_repunch: true` eviction (anti-thrash).
    last_peer_force_evict: Arc<RwLock<HashMap<String, Instant>>>,
    /// Currently active controller base URL (updated by `ws_client` during active-standby failover).
    active_controller_url: Arc<std::sync::RwLock<String>>,
}

impl SessionManager {
    /// Create a new `SessionManager` using the real OS power executor.
    pub fn new(config: AgentConfig) -> Result<Self, AgentError> {
        Self::with_power_executor(config, Arc::new(OsPowerExecutor))
    }

    /// Create a new `SessionManager` with a custom `PowerExecutor` (useful for tests).
    pub fn with_power_executor(
        config: AgentConfig,
        power_executor: Arc<dyn PowerExecutor>,
    ) -> Result<Self, AgentError> {
        let psk = config.derive_psk_bytes().map_err(AgentError::Config)?;
        let warm_pool = WarmUdpPool::new(&config.controller_url, Vec::new());
        let initial_active_url = config
            .controller_urls()
            .into_iter()
            .next()
            .unwrap_or_else(|| config.controller_url.clone());
        Ok(Self {
            config,
            psk,
            power_executor,
            sessions: Arc::new(RwLock::new(HashMap::new())),
            network_config: Arc::new(RwLock::new(NetworkConfig::default())),
            host_rule_map: Arc::new(RwLock::new(HashMap::new())),
            host_udp_sockets: Arc::new(RwLock::new(HashMap::new())),
            pending_client_ports: Arc::new(RwLock::new(HashMap::new())),
            guest_forwarders: Arc::new(RwLock::new(HashMap::new())),
            failed_forwarder_binds: Arc::new(RwLock::new(HashMap::new())),
            guest_udp_clients: Arc::new(RwLock::new(HashMap::new())),
            mesh_router: Arc::new(p2p_tun::MeshRouter::new()),
            tun_handle: Arc::new(RwLock::new(None)),
            tun_last_error: Arc::new(RwLock::new(None)),
            tun_active: Arc::new(RwLock::new(false)),
            ws_out_tx: Arc::new(RwLock::new(None)),
            pending_offers: Arc::new(RwLock::new(HashMap::new())),
            in_flight_peers: Arc::new(RwLock::new(HashMap::new())),
            ipv6_failed_until: Arc::new(RwLock::new(HashMap::new())),
            ipv6_failure_counts: Arc::new(RwLock::new(HashMap::new())),
            dual_sym_failed_until: Arc::new(RwLock::new(HashMap::new())),
            dual_sym_failure_counts: Arc::new(RwLock::new(HashMap::new())),
            peer_phases: Arc::new(RwLock::new(HashMap::new())),
            link_report_notify: Arc::new(Notify::new()),
            heartbeat_notify: Arc::new(Notify::new()),
            controller_stun_addr: Arc::new(RwLock::new(None)),
            next_session_gen: AtomicU64::new(1),
            discovered_cache: Arc::new(RwLock::new(None)),
            discovery_in_flight: Arc::new(AtomicBool::new(false)),
            warm_pool,
            known_peer_nats: Arc::new(RwLock::new(HashMap::new())),
            known_peers: Arc::new(RwLock::new(HashMap::new())),
            known_peers_notify: Arc::new(Notify::new()),
            peer_reconnected_at: Arc::new(RwLock::new(HashMap::new())),
            ipv6_degraded_samples: Arc::new(RwLock::new(HashMap::new())),
            repunch_lock: Arc::new(tokio::sync::Mutex::new(())),
            last_repunch_started: Arc::new(RwLock::new(None)),
            last_peer_force_evict: Arc::new(RwLock::new(HashMap::new())),
            active_controller_url: Arc::new(std::sync::RwLock::new(initial_active_url)),
        })
    }

    /// Currently active controller base URL (reflects active-standby failover).
    pub fn active_controller_url(&self) -> String {
        self.active_controller_url
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Update the active controller base URL used by reverse proxy and OTA updater.
    pub fn set_active_controller_url(&self, url: String) {
        let trimmed = url.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            return;
        }
        let mut guard = self
            .active_controller_url
            .write()
            .unwrap_or_else(|e| e.into_inner());
        *guard = trimmed.to_string();
    }

    /// Shared handle to the active controller base URL.
    pub fn active_controller_url_handle(&self) -> Arc<std::sync::RwLock<String>> {
        Arc::clone(&self.active_controller_url)
    }

    /// Reference to the persistent pre-warmed IPv4 UDP socket pool.
    pub fn warm_pool(&self) -> &WarmUdpPool {
        &self.warm_pool
    }

    /// Flush stale pre-sleep NAT-mapped sockets from the warm pool and mark cached
    /// discovery stale after a WS read-liveness timeout (e.g., OS sleep/wake on same LAN).
    pub async fn reset_warm_pool_after_wake(&self) {
        info!("Flushing stale warm pool sockets after WS liveness timeout / wake");
        self.warm_pool.reset_for_network_change();
        mark_discovered_cache_stale(&self.discovered_cache).await;
    }

    /// Record a peer's known `nat_type` label (e.g. from `NetworkState` or prior signaling).
    pub async fn set_known_peer_nat(&self, peer_id: String, nat_type: String) {
        let trimmed = nat_type.trim();
        if !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("unknown") {
            self.known_peer_nats
                .write()
                .await
                .insert(peer_id, trimmed.to_string());
        }
    }

    /// Update known peer endpoint metadata pushed via `ConfigPush` without disrupting
    /// already-alive sessions, triggering `reconcile` only when disconnected target peers exist.
    pub async fn update_peer_endpoints(&self, peer_endpoints: Vec<PeerEndpointInfo>) {
        let mut pushed_ids: std::collections::HashSet<String> =
            std::collections::HashSet::with_capacity(peer_endpoints.len());
        let mut offline_ids: Vec<String> = Vec::new();
        let mut reconnected_ids: Vec<(String, Instant)> = Vec::new();
        let mut v6_changed_ids: Vec<String> = Vec::new();
        let mut pub_ip_changed_ids: Vec<String> = Vec::new();
        let transition_now = Instant::now();
        {
            let mut peers_guard = self.known_peers.write().await;
            let mut nats_guard = self.known_peer_nats.write().await;
            let mut reconnected_guard = self.peer_reconnected_at.write().await;
            for info in peer_endpoints {
                if info.device_id == self.config.device_id || info.device_id.trim().is_empty() {
                    continue;
                }
                let prev_online = peers_guard.get(&info.device_id).map(|p| p.online);
                let new_v6_ips = extract_ipv6_ips(&info.ipv6_candidates);
                if !new_v6_ips.is_empty() {
                    let prev_v6_ips = peers_guard
                        .get(&info.device_id)
                        .map(|p| extract_ipv6_ips(&p.ipv6_candidates))
                        .unwrap_or_default();
                    if new_v6_ips != prev_v6_ips {
                        v6_changed_ids.push(info.device_id.clone());
                        pub_ip_changed_ids.push(info.device_id.clone());
                    }
                }
                let new_pub_v4_ips = extract_public_ipv4_ips(&info.ipv4_candidates);
                if !new_pub_v4_ips.is_empty() {
                    let prev_pub_v4_ips = peers_guard
                        .get(&info.device_id)
                        .map(|p| extract_public_ipv4_ips(&p.ipv4_candidates))
                        .unwrap_or_default();
                    if new_pub_v4_ips != prev_pub_v4_ips {
                        pub_ip_changed_ids.push(info.device_id.clone());
                    }
                }
                let nat = info.nat_type.trim();
                if !nat.is_empty() && !nat.eq_ignore_ascii_case("unknown") {
                    nats_guard.insert(info.device_id.clone(), nat.to_string());
                }
                if prev_online == Some(true) && !info.online {
                    reconnected_guard.insert(info.device_id.clone(), transition_now);
                } else if prev_online == Some(false) && info.online {
                    reconnected_guard.insert(info.device_id.clone(), transition_now);
                    reconnected_ids.push((info.device_id.clone(), transition_now));
                }
                if !info.online {
                    offline_ids.push(info.device_id.clone());
                }
                pushed_ids.insert(info.device_id.clone());
                peers_guard.insert(info.device_id.clone(), info);
            }
            for (peer_id, info) in peers_guard.iter_mut() {
                if *peer_id == self.config.device_id || pushed_ids.contains(peer_id) {
                    continue;
                }
                if info.online {
                    reconnected_guard.insert(peer_id.clone(), transition_now);
                }
                info.online = false;
                offline_ids.push(peer_id.clone());
            }
            drop(reconnected_guard);
            drop(nats_guard);
        }
        if !v6_changed_ids.is_empty() {
            let mut cooldowns = self.ipv6_failed_until.write().await;
            let mut counts = self.ipv6_failure_counts.write().await;
            for peer_id in &v6_changed_ids {
                let cleared_cd = cooldowns.remove(peer_id).is_some();
                let cleared_cnt = counts.remove(peer_id).is_some();
                if cleared_cd || cleared_cnt {
                    info!(
                        peer = %peer_id,
                        "Peer IPv6 address set changed; cleared IPv6 failure cooldown"
                    );
                }
            }
        }
        if !pub_ip_changed_ids.is_empty() {
            let mut cooldowns = self.dual_sym_failed_until.write().await;
            let mut counts = self.dual_sym_failure_counts.write().await;
            for peer_id in &pub_ip_changed_ids {
                let cleared_cd = cooldowns.remove(peer_id).is_some();
                let cleared_cnt = counts.remove(peer_id).is_some();
                if cleared_cd || cleared_cnt {
                    info!(
                        peer = %peer_id,
                        "Peer public IP changed; cleared dual-symmetric punch backoff"
                    );
                }
            }
        }
        if !pushed_ids.is_empty() {
            self.known_peers_notify.notify_waiters();
        }
        offline_ids.sort();
        offline_ids.dedup();
        if !offline_ids.is_empty() {
            let offline_prefixes: Vec<String> = offline_ids
                .iter()
                .map(|peer_id| format!("{}-{}-", self.config.device_id, peer_id))
                .collect();
            {
                let mut in_flight = self.in_flight_peers.write().await;
                for peer_id in &offline_ids {
                    let preserve_recent_inbound = in_flight.get(peer_id).is_some_and(|meta| {
                        meta.is_inbound_responder
                            && meta.started_at.elapsed() < INBOUND_DUPLICATE_OFFER_DEDUP_WINDOW
                    });
                    if !preserve_recent_inbound {
                        in_flight.remove(peer_id);
                    }
                }
            }
            {
                let mut pending = self.pending_offers.write().await;
                pending.retain(|session_id, _| {
                    !offline_prefixes
                        .iter()
                        .any(|prefix| session_id.starts_with(prefix))
                });
            }
            let removed_phase = {
                let mut phases = self.peer_phases.write().await;
                let mut removed = false;
                for peer_id in &offline_ids {
                    removed |= phases.remove(peer_id).is_some();
                }
                removed
            };
            if removed_phase {
                self.link_report_notify.notify_one();
            }
        }

        // Immediately evict zombie sessions for peers that just transitioned offline -> online.
        for (peer_id, reconnected_at) in reconnected_ids {
            let candidate = self.sessions.read().await.get(&peer_id).cloned();
            if let Some(entry) = candidate {
                if entry.established_at < reconnected_at
                    || entry.session.last_rx_elapsed() >= ZOMBIE_SESSION_RX_STALE
                {
                    let _ = self
                        .evict_session_for_peer(&peer_id, entry.session_gen)
                        .await;
                }
            }
        }

        if self.ws_out_tx.read().await.is_some() {
            let net = self.network_config.read().await.clone();
            let sessions = self.sessions.read().await;
            let has_disconnected = net.members.iter().any(|m| {
                let id = m.device_id.trim();
                !id.is_empty()
                    && id != self.config.device_id
                    && !sessions.get(id).is_some_and(|e| e.is_alive())
            }) || net.port_mappings.iter().any(|r| {
                r.enabled
                    && [r.source_device_id.trim(), r.target_device_id.trim()]
                        .into_iter()
                        .any(|id| {
                            !id.is_empty()
                                && id != self.config.device_id
                                && !sessions.get(id).is_some_and(|e| e.is_alive())
                        })
            });
            drop(sessions);
            if has_disconnected {
                let ctx = self.reconcile_ctx();
                tokio::spawn(async move {
                    ctx.reconcile().await;
                });
            }
        }
    }

    pub fn config(&self) -> &AgentConfig {
        &self.config
    }

    pub fn power_executor(&self) -> Arc<dyn PowerExecutor> {
        Arc::clone(&self.power_executor)
    }

    pub fn device_id(&self) -> &str {
        &self.config.device_id
    }

    /// Notifier triggered whenever peer session/phase state changes so `ws_client` pushes `LinkReport`.
    pub fn link_report_notify(&self) -> Arc<Notify> {
        Arc::clone(&self.link_report_notify)
    }

    /// Notifier triggered when device transport/candidate state changes so `ws_client` pushes `Heartbeat`.
    pub fn heartbeat_notify(&self) -> Arc<Notify> {
        Arc::clone(&self.heartbeat_notify)
    }

    /// Store the controller-hosted STUN address received in `ControllerToAgent::Welcome`.
    pub async fn set_controller_stun_addr(&self, stun_addr: Option<String>) {
        let normalized = stun_addr
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        self.warm_pool.set_controller_stun_addr(normalized.clone());
        *self.controller_stun_addr.write().await = normalized;
    }

    /// Clear `in_flight_peers` for a specific peer (e.g. after `peer_offline` error).
    pub async fn clear_in_flight_peer(&self, peer_id: &str) {
        self.in_flight_peers.write().await.remove(peer_id);
    }

    /// Clear all `in_flight_peers`.
    pub async fn clear_all_in_flight_peers(&self) {
        self.in_flight_peers.write().await.clear();
    }

    /// Reset all volatile networking state after an OS network change (Wi-Fi/Ethernet
    /// switch, IPv4/IPv6 address change, NAT rebinding) and tear down sessions that
    /// were bound to the old interface so peers can reconnect within seconds.
    pub async fn handle_network_change(&self) {
        self.warm_pool.reset_for_network_change();
        *self.discovered_cache.write().await = None;
        self.pending_offers.write().await.clear();
        self.in_flight_peers.write().await.clear();
        self.ipv6_failed_until.write().await.clear();
        self.ipv6_failure_counts.write().await.clear();
        self.dual_sym_failed_until.write().await.clear();
        self.dual_sym_failure_counts.write().await.clear();
        self.peer_phases.write().await.clear();
        self.ipv6_degraded_samples.write().await.clear();
        // Preserve active host_udp_sockets, guest_forwarders, and guest_udp_clients
        // across network switches so local streaming ports stay bound while roaming.

        let old_sessions: Vec<Arc<PeerSessionEntry>> = {
            let mut sessions = self.sessions.write().await;
            sessions.drain().map(|(_, entry)| entry).collect()
        };
        for entry in old_sessions {
            info!(
                peer = %entry.peer_device_id,
                session_gen = entry.session_gen,
                "Closing peer session after network change"
            );
            entry.abort_tasks();
            entry.session.close().await;
        }

        self.link_report_notify.notify_one();
        self.heartbeat_notify.notify_one();
    }

    /// Best-effort control message send that always re-reads `ws_out_tx` so WS reconnects
    /// during slow discovery never leave us sending into a stale closed channel.
    async fn send_ws_best_effort(&self, msg: AgentToController) {
        let ws_tx = self.ws_out_tx.read().await.clone();
        if let Some(ctrl) = ws_tx {
            if let Err(e) = ctrl.try_send(msg) {
                debug!(error = %e, "Failed to send control message during coordinated repunch");
            }
        }
    }

    /// Internal Phase-1 teardown shared by manual force-repunch paths:
    /// clears stale punch/backoff state (including IPv6 cooldowns so IPv6 is retried immediately)
    /// and closes all existing peer sessions in parallel while preserving `warm_pool`.
    async fn teardown_for_force_repunch(&self) {
        self.in_flight_peers.write().await.clear();
        self.pending_offers.write().await.clear();
        self.ipv6_failed_until.write().await.clear();
        self.ipv6_failure_counts.write().await.clear();
        self.dual_sym_failed_until.write().await.clear();
        self.dual_sym_failure_counts.write().await.clear();
        self.peer_phases.write().await.clear();

        let old_sessions: Vec<Arc<PeerSessionEntry>> = {
            let mut sessions = self.sessions.write().await;
            sessions.drain().map(|(_, entry)| entry).collect()
        };
        for entry in &old_sessions {
            info!(
                peer = %entry.peer_device_id,
                session_gen = entry.session_gen,
                "Closing peer session for fast repunch"
            );
            entry.abort_tasks();
        }
        let close_futs = old_sessions.iter().map(|entry| entry.session.close());
        let _ = futures_util::future::join_all(close_futs).await;

        // Preserve hot warm_pool sockets; only nudge background refill if needed.
        self.warm_pool.set_all_peers_connected(false);
        self.warm_pool.trigger_refill();
        self.link_report_notify.notify_one();
    }

    /// Fast-reconnect path when the controller WebSocket is already freshly alive:
    /// clears stale punch state and gracefully closes existing peer sessions while
    /// keeping hot `warm_pool` sockets and the open WebSocket intact, then
    /// immediately triggers forced repunch reconciliation over the existing signaling channel.
    pub async fn force_repunch_peers(&self) {
        let _flight_guard = self.repunch_lock.lock().await;
        self.teardown_for_force_repunch().await;
        self.reconcile_peers_after_force_repunch().await;
    }

    /// Reconcile disconnected peers after a manual force-repunch:
    /// skips peers that already re-established or entered `in_flight` during Phase-2 discovery,
    /// bypasses initiator tie-breaking for remaining disconnected peers, and tags offers with
    /// `force_repunch: true` so single-device reconnects work even for largest-ID / Cone hosts.
    pub async fn reconcile_peers_after_force_repunch(&self) {
        self.reconcile_ctx().reconcile_inner(true).await;
    }

    /// Coordinated 3-phase manual force-repunch shared by `ControllerToAgent::ReconcileNow`
    /// and `POST /local-api/reconnect`:
    /// - Single-flight + `REPUNCH_DEBOUNCE` coalescing prevents double-click / broadcast storms.
    /// - Phase 1 tears down sessions & clears IPv6/symmetric cooldowns BEFORE discovery (<10ms)
    ///   so faster peers' offers are never dropped by a slower peer still in STUN discovery.
    /// - Phase 2 refreshes STUN/IPv6 candidates and pushes a fresh `Heartbeat`.
    /// - Phase 3 reconciles remaining disconnected peers WITHOUT clearing sessions a second time.
    /// Returns `true` if executed, or `false` if coalesced/debounced.
    pub async fn execute_coordinated_repunch(&self) -> bool {
        let Ok(_flight_guard) = self.repunch_lock.try_lock() else {
            debug!("Coalescing concurrent manual repunch request");
            return false;
        };
        {
            let mut last = self.last_repunch_started.write().await;
            let now = Instant::now();
            if last.is_some_and(|prev| now.saturating_duration_since(prev) < REPUNCH_DEBOUNCE) {
                debug!("Debouncing manual repunch within cooldown window");
                return false;
            }
            *last = Some(now);
        }

        // Phase 1: Teardown first so our session table is already empty before slow discovery.
        self.teardown_for_force_repunch().await;
        let links_down = self.link_statuses().await;
        self.send_ws_best_effort(AgentToController::LinkReport { links: links_down })
            .await;

        // Phase 2: Refresh STUN / IPv6 discovery and push fresh Heartbeat.
        let dev = self.refresh_discovery_now().await;
        self.send_ws_best_effort(AgentToController::Heartbeat { device: dev })
            .await;

        // Phase 3: Reconcile remaining disconnected peers without clearing Phase-2 handshakes.
        self.reconcile_peers_after_force_repunch().await;
        let links = self.link_statuses().await;
        self.send_ws_best_effort(AgentToController::LinkReport { links })
            .await;
        true
    }

    /// Attach or detach the controller WebSocket outbound channel.
    pub async fn set_ws_sender(&self, tx: Option<mpsc::Sender<AgentToController>>) {
        *self.ws_out_tx.write().await = tx;
    }

    #[doc(hidden)]
    pub async fn insert_pending_offer_for_test(
        &self,
        session_id: String,
        v6: Option<Arc<UdpSocket>>,
        v4: Option<Arc<UdpSocket>>,
    ) {
        let v4_sockets: Vec<Arc<UdpSocket>> = v4.into_iter().collect();
        self.pending_offers.write().await.insert(
            session_id,
            PendingOffer {
                created_at: Instant::now(),
                v6,
                v4_sockets,
                v4_advertised: Vec::new(),
                lan_socket: None,
            },
        );
    }

    #[doc(hidden)]
    pub async fn insert_pending_offer_with_lan_for_test(
        &self,
        session_id: String,
        v6: Option<Arc<UdpSocket>>,
        v4: Option<Arc<UdpSocket>>,
        lan: Option<Arc<UdpSocket>>,
    ) {
        let v4_sockets: Vec<Arc<UdpSocket>> = v4.into_iter().collect();
        self.pending_offers.write().await.insert(
            session_id,
            PendingOffer {
                created_at: Instant::now(),
                v6,
                v4_sockets,
                v4_advertised: Vec::new(),
                lan_socket: lan,
            },
        );
    }

    #[doc(hidden)]
    pub async fn backdate_session_established_for_test(&self, peer_id: &str, age_secs: u64) {
        let mut sessions = self.sessions.write().await;
        let Some(entry) = sessions.remove(peer_id) else {
            return;
        };
        match Arc::try_unwrap(entry) {
            Ok(mut entry) => {
                entry.established_at_unix = now_unix().saturating_sub(age_secs);
                sessions.insert(peer_id.to_string(), Arc::new(entry));
            }
            Err(entry) => {
                sessions.insert(peer_id.to_string(), entry);
            }
        };
    }

    #[doc(hidden)]
    pub async fn send_signaling_for_test(&self, msg: AgentToController) -> bool {
        let Some(tx) = self.ws_out_tx.read().await.clone() else {
            return false;
        };
        tx.send(msg).await.is_ok()
    }

    /// Test-only inspection hook for pending offer session IDs.
    #[doc(hidden)]
    pub async fn pending_offer_session_ids_for_test(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.pending_offers.read().await.keys().cloned().collect();
        ids.sort();
        ids
    }

    /// Test-only inspection hook for `(peer_id, session_id)` in-flight punch entries.
    #[doc(hidden)]
    pub async fn in_flight_session_ids_for_test(&self) -> Vec<(String, String)> {
        let mut entries: Vec<(String, String)> = self
            .in_flight_peers
            .read()
            .await
            .iter()
            .map(|(peer, meta)| (peer.clone(), meta.session_id.clone()))
            .collect();
        entries.sort();
        entries
    }

    /// Test-only inspection hook for active guest forwarder rule IDs.
    #[doc(hidden)]
    pub async fn guest_forwarder_rule_ids_for_test(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.guest_forwarders.read().await.keys().cloned().collect();
        ids.sort();
        ids
    }

    /// Test-only inspection hook for rule IDs suppressed after bind conflicts.
    #[doc(hidden)]
    pub async fn failed_forwarder_bind_rule_ids_for_test(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .failed_forwarder_binds
            .read()
            .await
            .keys()
            .map(|key| key.rule_id.clone())
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    /// Force-refresh candidate discovery (using `controller_stun_addr`) and return a `DeviceInfo`.
    pub async fn refresh_discovery_now(&self) -> DeviceInfo {
        let disable_ipv6 = self.config.disable_ipv6_discovery
            || self.network_config.read().await.transport_pref == TransportPreference::Ipv4Only;
        let mut cands = refresh_discovered_candidates(
            &self.config,
            &self.network_config,
            &self.discovered_cache,
            &self.controller_stun_addr,
            Some(&self.warm_pool),
            true,
        )
        .await;
        if disable_ipv6 {
            cands.ipv6_candidates.clear();
        }
        self.config.build_device_info_with_nat(
            cands.ipv4_candidates,
            cands.ipv6_candidates,
            cands.nat_type,
            cands.port_step,
            None,
        )
    }

    /// Build a `DeviceInfo` populated with cached IPv6/IPv4/NAT metadata without
    /// blocking the caller (e.g. WebSocket event loop) on external STUN queries.
    ///
    /// Loopback controllers resolve synchronously in <1ms; non-loopback refreshes
    /// run in a background task guarded by `discovery_in_flight`.
    pub async fn cached_device_info(&self, force_refresh: bool) -> DeviceInfo {
        let disable_ipv6 = self.config.disable_ipv6_discovery
            || self.network_config.read().await.transport_pref == TransportPreference::Ipv4Only;
        let mut cands = if is_loopback_controller(&self.config.controller_url) {
            refresh_discovered_candidates(
                &self.config,
                &self.network_config,
                &self.discovered_cache,
                &self.controller_stun_addr,
                Some(&self.warm_pool),
                force_refresh,
            )
            .await
        } else {
            let snapshot = self.discovered_cache.read().await.clone();
            let needs_refresh = force_refresh || snapshot.as_ref().is_none_or(is_cache_stale);
            if needs_refresh
                && self
                    .discovery_in_flight
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
            {
                let cfg = self.config.clone();
                let net_cfg = Arc::clone(&self.network_config);
                let cache = Arc::clone(&self.discovered_cache);
                let stun_addr = Arc::clone(&self.controller_stun_addr);
                let ws_tx = Arc::clone(&self.ws_out_tx);
                let flag = Arc::clone(&self.discovery_in_flight);
                let warm_pool = self.warm_pool.clone();
                let reconcile_ctx = self.reconcile_ctx();
                tokio::spawn(async move {
                    let mut fresh = refresh_discovered_candidates(
                        &cfg,
                        &net_cfg,
                        &cache,
                        &stun_addr,
                        Some(&warm_pool),
                        true,
                    )
                    .await;
                    flag.store(false, Ordering::Release);
                    if !is_inconclusive_nat(&fresh.nat_type) {
                        let disable_v6 = cfg.disable_ipv6_discovery
                            || net_cfg.read().await.transport_pref == TransportPreference::Ipv4Only;
                        if disable_v6 {
                            fresh.ipv6_candidates.clear();
                        }
                        if let Some(tx) = ws_tx.read().await.clone() {
                            let dev = cfg.build_device_info_with_nat(
                                fresh.ipv4_candidates,
                                fresh.ipv6_candidates,
                                fresh.nat_type,
                                fresh.port_step,
                                None,
                            );
                            let _ = tx.try_send(AgentToController::Heartbeat { device: dev });
                            tokio::spawn(async move {
                                reconcile_ctx.reconcile().await;
                            });
                        }
                    }
                });
            }
            snapshot.unwrap_or(DiscoveredCandidates {
                nat_type: "unknown".to_string(),
                port_step: 1,
                ipv4_candidates: Vec::new(),
                ipv6_candidates: Vec::new(),
                updated_at: Instant::now(),
            })
        };
        if disable_ipv6 {
            cands.ipv6_candidates.clear();
        } else if !is_loopback_controller(&self.config.controller_url)
            && cands.ipv6_candidates.is_empty()
        {
            if let Some(v6) = tokio::task::spawn_blocking(discovery::discover_global_ipv6)
                .await
                .ok()
                .flatten()
            {
                cands.ipv6_candidates = vec![format!("[{v6}]:0")];
            }
        }
        // Merge non-consuming warm pool STUN-mapped addresses so Register/Heartbeat
        // immediately advertise real warm IPv4 endpoints.
        for addr in self.warm_pool.peek_mapped_addrs() {
            if addr.is_ipv4() && addr.port() != 0 {
                let s = addr.to_string();
                if !cands.ipv4_candidates.contains(&s) {
                    cands.ipv4_candidates.push(s);
                }
            }
        }
        self.config.build_device_info_with_nat(
            cands.ipv4_candidates,
            cands.ipv6_candidates,
            cands.nat_type,
            cands.port_step,
            None,
        )
    }

    fn reconcile_ctx(&self) -> ReconcileCtx {
        ReconcileCtx {
            config: self.config.clone(),
            sessions: Arc::clone(&self.sessions),
            network_config: Arc::clone(&self.network_config),
            host_udp_sockets: Arc::clone(&self.host_udp_sockets),
            pending_client_ports: Arc::clone(&self.pending_client_ports),
            ws_out_tx: Arc::clone(&self.ws_out_tx),
            pending_offers: Arc::clone(&self.pending_offers),
            in_flight_peers: Arc::clone(&self.in_flight_peers),
            ipv6_failed_until: Arc::clone(&self.ipv6_failed_until),
            ipv6_failure_counts: Arc::clone(&self.ipv6_failure_counts),
            dual_sym_failed_until: Arc::clone(&self.dual_sym_failed_until),
            dual_sym_failure_counts: Arc::clone(&self.dual_sym_failure_counts),
            peer_phases: Arc::clone(&self.peer_phases),
            link_report_notify: Arc::clone(&self.link_report_notify),
            controller_stun_addr: Arc::clone(&self.controller_stun_addr),
            discovered_cache: Arc::clone(&self.discovered_cache),
            discovery_in_flight: Arc::clone(&self.discovery_in_flight),
            warm_pool: self.warm_pool.clone(),
            known_peer_nats: Arc::clone(&self.known_peer_nats),
            known_peers: Arc::clone(&self.known_peers),
            peer_reconnected_at: Arc::clone(&self.peer_reconnected_at),
            last_peer_force_evict: Arc::clone(&self.last_peer_force_evict),
        }
    }

    async fn evict_session_for_peer(&self, peer_id: &str, expected_gen: u64) -> bool {
        let evicted = {
            let mut guard = self.sessions.write().await;
            if guard
                .get(peer_id)
                .is_some_and(|e| e.session_gen == expected_gen)
            {
                guard.remove(peer_id)
            } else {
                None
            }
        };
        let Some(entry) = evicted else {
            return false;
        };
        info!(
            peer = %entry.peer_device_id,
            session_gen = entry.session_gen,
            "Evicted zombie peer session"
        );
        entry.abort_tasks();
        entry.session.close().await;
        self.warm_pool.set_all_peers_connected(false);
        self.peer_phases.write().await.remove(&entry.peer_device_id);
        self.link_report_notify.notify_one();
        true
    }

    async fn evict_dead_sessions(&self) {
        let any_v6_evicted = evict_dead_sessions_inner(&self.reconcile_ctx()).await;
        if any_v6_evicted && self.ws_out_tx.read().await.is_some() {
            let ctx = self.reconcile_ctx();
            tokio::spawn(async move {
                let jitter_ms = 150 + (rand::random::<u64>() % 100);
                tokio::time::sleep(Duration::from_millis(jitter_ms)).await;
                ctx.reconcile().await;
            });
        }
    }

    /// Reconcile desired peer topology from `network_config` and send `PunchOffer`
    /// for disconnected target peers where `self.device_id < peer_id`.
    pub async fn reconcile_peers(&self) {
        self.reconcile_ctx().reconcile().await;
    }

    /// Actively probe non-LAN active tunnel paths and trigger `reconcile_peers()`
    /// if any alive session has not received traffic for `>= 3s` or no alive sessions exist.
    pub async fn probe_active_paths(&self) {
        self.evict_dead_sessions().await;
        let entries: Vec<Arc<PeerSessionEntry>> = self
            .sessions
            .read()
            .await
            .values()
            .filter(|e| e.is_alive())
            .cloned()
            .collect();

        let mut needs_reconcile = entries.is_empty();
        for entry in &entries {
            if entry.path_kind != LinkPathKind::DirectLan {
                let _ = entry.session.probe_path().await;
            }
            if entry.session.last_rx_elapsed() >= Duration::from_secs(3) {
                needs_reconcile = true;
            }
        }

        if needs_reconcile {
            self.reconcile_peers().await;
        }
    }

    /// Current `NetworkConfig` pushed by the controller (or default).
    pub async fn network_config(&self) -> NetworkConfig {
        self.network_config.read().await.clone()
    }

    /// Whether the optional TUN overlay is currently active.
    /// Always `false` in `PortForward` mode or when `tun_enabled == false`.
    pub async fn tun_active(&self) -> bool {
        *self.tun_active.read().await
    }

    /// Snapshot of `(tun_active, virtual_ip_cidr, last_error)` for status endpoints.
    pub async fn tun_status(&self) -> (bool, Option<String>, Option<String>) {
        let active = *self.tun_active.read().await;
        let vip = self
            .tun_handle
            .read()
            .await
            .as_ref()
            .map(|h| format!("{}/{}", h.virtual_ip, h.prefix_len));
        let err = self.tun_last_error.read().await.clone();
        (active, vip, err)
    }

    /// Attach an externally created TUN device (such as Android `VpnService` detached fd
    /// or `p2p_tun::MemoryTun` in tests) and spawn its Layer-3 packet RX forwarding loop.
    pub async fn attach_external_tun(
        &self,
        dev: Arc<p2p_tun::TunDevice>,
        virtual_ip: Ipv4Addr,
        prefix_len: u8,
    ) {
        let mtu = dev.mtu();
        let rx_task = self.spawn_tun_rx_task(Arc::clone(&dev));
        let prev = self.tun_handle.write().await.replace(ActiveTun {
            device: dev,
            virtual_ip,
            prefix_len,
            mtu,
            external: true,
            rx_task,
        });
        if let Some(old) = prev {
            old.shutdown();
        }
        *self.tun_last_error.write().await = None;
        *self.tun_active.write().await = true;
    }

    /// Detach and cleanly stop any externally attached TUN device.
    pub async fn detach_external_tun(&self) {
        let removed = {
            let mut guard = self.tun_handle.write().await;
            if guard.as_ref().is_some_and(|h| h.external) {
                guard.take()
            } else {
                None
            }
        };
        if let Some(old) = removed {
            old.shutdown();
            *self.tun_active.write().await = false;
        }
    }

    fn spawn_tun_rx_task(&self, dev: Arc<p2p_tun::TunDevice>) -> JoinHandle<()> {
        let mesh_router = Arc::clone(&self.mesh_router);
        let sessions = Arc::clone(&self.sessions);
        let local_device_id = self.config.device_id.clone();
        tokio::spawn(async move {
            let mut cached_peer: Option<(String, Arc<PeerSessionEntry>)> = None;
            loop {
                match dev.read_packet_owned().await {
                    Ok(pkt) if pkt.is_empty() => continue,
                    Ok(pkt) => {
                        let Some(peer_id) = mesh_router.resolve_peer(&pkt) else {
                            continue;
                        };
                        if peer_id == local_device_id {
                            continue;
                        }
                        let entry = match &cached_peer {
                            Some((cached_id, cached_entry))
                                if cached_id == &peer_id && cached_entry.is_alive() =>
                            {
                                Arc::clone(cached_entry)
                            }
                            _ => {
                                let Some(fresh) = sessions.read().await.get(&peer_id).cloned()
                                else {
                                    cached_peer = None;
                                    continue;
                                };
                                if !fresh.is_alive() {
                                    cached_peer = None;
                                    continue;
                                }
                                cached_peer = Some((peer_id.clone(), Arc::clone(&fresh)));
                                fresh
                            }
                        };
                        let pkt_len = pkt.len();
                        if let Err(e) = entry.session.send_udp_owned(TUN_CHANNEL_ID, pkt).await {
                            cached_peer = None;
                            debug!(peer = %peer_id, len = pkt_len, error = %e, "TUN UDP forward send failed");
                        }
                    }
                    Err(e) => {
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::UnexpectedEof | std::io::ErrorKind::BrokenPipe
                        ) {
                            debug!(error = %e, "TUN RX loop exiting on closed device");
                            break;
                        }
                        debug!(error = %e, "TUN read_packet transient error");
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                }
            }
        })
    }

    /// List currently connected (and alive) peer device IDs, evicting any closed sessions.
    pub async fn connected_peers(&self) -> Vec<String> {
        self.evict_dead_sessions().await;
        let mut peers: Vec<String> = self.sessions.read().await.keys().cloned().collect();
        peers.sort();
        peers
    }

    /// Get a reference to an active, alive peer session entry (evicting closed entries).
    pub async fn get_peer(&self, peer_device_id: &str) -> Option<Arc<PeerSessionEntry>> {
        let entry = self.sessions.read().await.get(peer_device_id).cloned()?;
        if entry.is_alive() {
            return Some(entry);
        }
        self.evict_dead_sessions().await;
        None
    }

    /// Open a new encrypted RPC client stream (`CONTROL_RPC_RULE_IDX`) to `peer_device_id`.
    pub async fn open_rpc_client(&self, peer_device_id: &str) -> Result<RpcClient, AgentError> {
        let entry = self
            .get_peer(peer_device_id)
            .await
            .ok_or_else(|| AgentError::PeerNotConnected(peer_device_id.to_string()))?;
        let stream = entry.session.open_tcp(CONTROL_RPC_RULE_IDX).await?;
        Ok(RpcClient::new(stream))
    }

    /// Build a `TunnelConfig` honoring the current `NetworkConfig::udp_fec_k`
    /// and 5G-resilient keepalive/idle timings (`1000ms` / `15s`).
    pub async fn tunnel_config(&self) -> TunnelConfig {
        let net = self.network_config.read().await;
        TunnelConfig {
            psk: self.psk,
            heartbeat_interval: TUNNEL_HEARTBEAT_INTERVAL,
            idle_timeout: TUNNEL_IDLE_TIMEOUT,
            udp_fec_k: net.udp_fec_k,
            adaptive_udp_fec: true,
            ..TunnelConfig::default()
        }
    }

    /// Register an already-established `TunnelSession` under `peer_device_id`.
    /// Multiple distinct peers coexist simultaneously (Many-to-One & Mesh).
    pub async fn register_session(
        &self,
        peer_device_id: String,
        session: TunnelSession,
        events_rx: mpsc::Receiver<IncomingStreamEvent>,
        path_kind: LinkPathKind,
        peer_endpoint: String,
    ) -> Arc<PeerSessionEntry> {
        let session = Arc::new(session);

        // Fast path: a healthy alive session must never be replaced by a late or
        // duplicate handshake result. Check again atomically when inserting below.
        {
            let sessions = self.sessions.read().await;
            if let Some(existing) = sessions.get(&peer_device_id) {
                if existing.is_alive() {
                    let existing = Arc::clone(existing);
                    drop(sessions);
                    info!(
                        peer = %peer_device_id,
                        kept_gen = existing.session_gen,
                        "Refusing to replace alive peer session"
                    );
                    session.close().await;
                    return existing;
                }
            }
        }

        let attempt_count = {
            let phases = self.peer_phases.read().await;
            phases
                .get(&peer_device_id)
                .map(|p| p.attempt_count.max(1))
                .unwrap_or(1)
        };
        let phase_detail = format!("connected via {}", path_kind_label(path_kind));

        let (entry, previous) = {
            let mut sessions = self.sessions.write().await;
            if let Some(existing) = sessions.get(&peer_device_id) {
                if existing.is_alive() {
                    let existing = Arc::clone(existing);
                    drop(sessions);
                    info!(
                        peer = %peer_device_id,
                        kept_gen = existing.session_gen,
                        "Refusing to replace alive peer session"
                    );
                    session.close().await;
                    return existing;
                }
            }
            let session_gen = self.next_session_gen.fetch_add(1, Ordering::Relaxed);
            let event_task = self.spawn_event_loop(
                peer_device_id.clone(),
                Arc::clone(&session),
                session_gen,
                events_rx,
            );
            let entry = Arc::new(PeerSessionEntry {
                peer_device_id: peer_device_id.clone(),
                session,
                session_gen,
                path_kind,
                peer_endpoint: peer_endpoint.clone(),
                phase_detail: phase_detail.clone(),
                attempt_count,
                established_at_unix: now_unix(),
                established_at: Instant::now(),
                event_task,
            });
            let previous = sessions.insert(peer_device_id.clone(), Arc::clone(&entry));
            (entry, previous)
        };

        {
            let mut phases = self.peer_phases.write().await;
            phases.insert(
                peer_device_id.clone(),
                PeerPunchPhase {
                    state: "connected".to_string(),
                    path_kind,
                    peer_endpoint,
                    phase_detail,
                    attempt_count: entry.attempt_count,
                    updated_at_unix: now_unix(),
                    updated_instant: Instant::now(),
                },
            );
        }
        if let Some(prev) = previous {
            info!(peer = %peer_device_id, prev_gen = prev.session_gen, new_gen = entry.session_gen, "Replaced existing peer session");
            prev.abort_tasks();
            prev.session.close().await;
        }

        if path_kind == LinkPathKind::DirectIpv6 {
            self.ipv6_failure_counts
                .write()
                .await
                .remove(&peer_device_id);
            self.ipv6_failed_until.write().await.remove(&peer_device_id);
        }
        self.dual_sym_failure_counts
            .write()
            .await
            .remove(&peer_device_id);
        self.dual_sym_failed_until
            .write()
            .await
            .remove(&peer_device_id);

        // Reconcile guest forwarders so any rule targeting this newly connected peer
        // re-binds cleanly to the new session generation.
        let cfg = self.network_config.read().await.clone();
        self.reconcile_guest_forwarders(&cfg).await;
        self.link_report_notify.notify_one();

        entry
    }

    /// Initiate a direct UDP `TunnelSession` to `peer_addr` and register it.
    pub async fn add_direct_peer_session(
        &self,
        peer_device_id: String,
        bind_addr: SocketAddr,
        peer_addr: SocketAddr,
    ) -> Result<Arc<PeerSessionEntry>, AgentError> {
        let socket = UdpSocket::bind(bind_addr).await?;
        p2p_tunnel::tune_udp_socket_buffers(&socket);
        let transport: Arc<dyn TunnelTransport> =
            Arc::new(UdpTransport::single(Arc::new(socket), peer_addr));
        let tcfg = self.tunnel_config().await;
        let (session, events_rx) = TunnelSession::connect_initiator(transport, tcfg).await?;
        let path_kind = classify_established_path_kind(peer_addr, false);
        Ok(self
            .register_session(
                peer_device_id,
                session,
                events_rx,
                path_kind,
                peer_addr.to_string(),
            )
            .await)
    }

    /// Accept a direct UDP `TunnelSession` as responder on `bind_addr` expecting `peer_addr`.
    pub async fn accept_direct_host_session(
        &self,
        peer_device_id: String,
        bind_addr: SocketAddr,
        peer_addr: Option<SocketAddr>,
    ) -> Result<Arc<PeerSessionEntry>, AgentError> {
        let socket = bind_udp_socket(bind_addr).await?;
        p2p_tunnel::tune_udp_socket_buffers(&socket);
        let initial_peer = peer_addr.unwrap_or_else(|| {
            if bind_addr.is_ipv6() {
                "[::]:0".parse().expect("valid ipv6")
            } else {
                "0.0.0.0:0".parse().expect("valid ipv4")
            }
        });
        let transport: Arc<dyn TunnelTransport> =
            Arc::new(UdpTransport::single(Arc::new(socket), initial_peer));
        let tcfg = self.tunnel_config().await;
        let (session, events_rx) = TunnelSession::accept_responder(transport, tcfg).await?;
        let path_kind = match peer_addr {
            Some(addr) => classify_established_path_kind(addr, false),
            None => LinkPathKind::DirectIpv4,
        };
        let ep = peer_addr
            .map(|a| a.to_string())
            .unwrap_or_else(|| "direct".to_string());
        Ok(self
            .register_session(peer_device_id, session, events_rx, path_kind, ep)
            .await)
    }

    /// Accept a direct UDP `TunnelSession` using an already-bound `UdpSocket`.
    pub async fn accept_direct_host_on_socket(
        &self,
        peer_device_id: String,
        socket: UdpSocket,
        peer_addr: Option<SocketAddr>,
    ) -> Result<Arc<PeerSessionEntry>, AgentError> {
        let initial_peer = peer_addr.unwrap_or_else(|| {
            if socket.local_addr().is_ok_and(|a| a.is_ipv6()) {
                "[::]:0".parse().expect("valid ipv6")
            } else {
                "0.0.0.0:0".parse().expect("valid ipv4")
            }
        });
        let transport: Arc<dyn TunnelTransport> =
            Arc::new(UdpTransport::single(Arc::new(socket), initial_peer));
        let tcfg = self.tunnel_config().await;
        let (session, events_rx) = TunnelSession::accept_responder(transport, tcfg).await?;
        let path_kind = match peer_addr {
            Some(addr) => classify_established_path_kind(addr, false),
            None => LinkPathKind::DirectIpv4,
        };
        let ep = peer_addr
            .map(|a| a.to_string())
            .unwrap_or_else(|| "direct".to_string());
        Ok(self
            .register_session(peer_device_id, session, events_rx, path_kind, ep)
            .await)
    }

    /// Hot-reload `NetworkConfig` without tearing down healthy direct tunnels.
    pub async fn apply_network_config(&self, config: NetworkConfig) -> Result<(), AgentError> {
        self.apply_network_config_inner(config, false).await
    }

    /// Apply the initial `NetworkConfig` received in `ControllerToAgent::Welcome`.
    ///
    /// On non-loopback cold starts where `known_peers` is still empty, defers the
    /// initial `reconcile()` briefly so an imminent `ConfigPush { peer_endpoints }`
    /// can populate peer metadata first.
    pub async fn apply_welcome_network_config(
        &self,
        config: NetworkConfig,
    ) -> Result<(), AgentError> {
        self.apply_network_config_inner(config, true).await
    }

    async fn apply_network_config_inner(
        &self,
        config: NetworkConfig,
        defer_cold_reconcile: bool,
    ) -> Result<(), AgentError> {
        config
            .validate()
            .map_err(|e| AgentError::Proto(e.to_string()))?;

        self.mesh_router.update_routes(&config.members);

        let has_external_tun = self
            .tun_handle
            .read()
            .await
            .as_ref()
            .is_some_and(|h| h.external);
        let tun_should_be_active = (self.config.tun_enabled || has_external_tun)
            && config.mode != NetworkMode::PortForward;
        if !tun_should_be_active {
            if let Some(old) = self.tun_handle.write().await.take() {
                old.shutdown();
            }
            *self.tun_last_error.write().await = None;
            *self.tun_active.write().await = false;
            debug!("TUN overlay remains inactive (PortForward mode or tun_enabled=false)");
        } else if has_external_tun {
            info!(
                mode = ?config.mode,
                cidr = %config.virtual_cidr,
                "Preserving externally attached TUN overlay"
            );
            *self.tun_last_error.write().await = None;
            *self.tun_active.write().await = true;
        } else {
            info!(mode = ?config.mode, cidr = %config.virtual_cidr, "TUN overlay enabled by policy");
            match resolve_local_virtual_ip(&self.config.device_id, &config) {
                None => {
                    let msg = format!("无法解析虚拟网段 CIDR '{}'", config.virtual_cidr);
                    warn!("{msg}");
                    *self.tun_last_error.write().await = Some(msg);
                    *self.tun_active.write().await = false;
                }
                Some((local_ip, prefix_len)) => {
                    let _netmask = prefix_len_to_netmask(prefix_len);
                    let _mtu = p2p_tun::DEFAULT_TUN_MTU;

                    #[cfg(target_os = "linux")]
                    {
                        let existing_iface = {
                            let guard = self.tun_handle.read().await;
                            guard.as_ref().and_then(|h| {
                                if h.virtual_ip == local_ip && h.prefix_len == prefix_len {
                                    match h.device.as_ref() {
                                        p2p_tun::TunDevice::Linux(dev) => {
                                            Some(dev.name().to_string())
                                        }
                                        _ => Some(p2p_tun::DEFAULT_TUN_NAME.to_string()),
                                    }
                                } else {
                                    None
                                }
                            })
                        };
                        if let Some(iface) = existing_iface {
                            install_linux_shared_routes(&iface, &self.config.device_id, &config);
                            *self.tun_last_error.write().await = None;
                            *self.tun_active.write().await = true;
                        } else {
                            if let Some(old) = self.tun_handle.write().await.take() {
                                old.shutdown();
                            }
                            let tun_cfg = p2p_tun::TunConfig {
                                name: p2p_tun::DEFAULT_TUN_NAME.to_string(),
                                address: local_ip,
                                netmask: _netmask,
                                mtu: _mtu,
                            };
                            match p2p_tun::LinuxTun::create(&tun_cfg).and_then(|dev| {
                                let iface_name = dev.name().to_string();
                                p2p_tun::configure_linux_interface(
                                    &iface_name,
                                    local_ip,
                                    prefix_len,
                                    _mtu,
                                )
                                .map_err(p2p_tun::TunError::Io)?;
                                Ok((dev, iface_name))
                            }) {
                                Ok((dev, iface_name)) => {
                                    install_linux_shared_routes(
                                        &iface_name,
                                        &self.config.device_id,
                                        &config,
                                    );
                                    let wrapped = Arc::new(p2p_tun::TunDevice::Linux(dev));
                                    let rx_task = self.spawn_tun_rx_task(Arc::clone(&wrapped));
                                    *self.tun_handle.write().await = Some(ActiveTun {
                                        device: wrapped,
                                        virtual_ip: local_ip,
                                        prefix_len,
                                        mtu: _mtu,
                                        external: false,
                                        rx_task,
                                    });
                                    *self.tun_last_error.write().await = None;
                                    *self.tun_active.write().await = true;
                                }
                                Err(e) => {
                                    let msg = format!(
                                        "Linux 虚拟网卡启动失败（需要 root / CAP_NET_ADMIN 权限，端口映射仍可用）: {e}"
                                    );
                                    warn!("{msg}");
                                    *self.tun_last_error.write().await = Some(msg);
                                    *self.tun_active.write().await = false;
                                }
                            }
                        }
                    }

                    #[cfg(target_os = "windows")]
                    {
                        let existing_iface = {
                            let guard = self.tun_handle.read().await;
                            guard.as_ref().and_then(|h| {
                                if h.virtual_ip == local_ip && h.prefix_len == prefix_len {
                                    match h.device.as_ref() {
                                        p2p_tun::TunDevice::Windows(dev) => {
                                            Some(dev.name().to_string())
                                        }
                                        _ => Some(p2p_tun::DEFAULT_TUN_NAME.to_string()),
                                    }
                                } else {
                                    None
                                }
                            })
                        };
                        if let Some(iface) = existing_iface {
                            install_windows_shared_routes(&iface, &self.config.device_id, &config);
                            *self.tun_last_error.write().await = None;
                            *self.tun_active.write().await = true;
                        } else {
                            if let Some(old) = self.tun_handle.write().await.take() {
                                old.shutdown();
                            }
                            let tun_cfg = p2p_tun::TunConfig {
                                name: p2p_tun::DEFAULT_TUN_NAME.to_string(),
                                address: local_ip,
                                netmask: _netmask,
                                mtu: _mtu,
                            };
                            match p2p_tun::WindowsTun::create(&tun_cfg).and_then(|dev| {
                                let iface_name = dev.name().to_string();
                                p2p_tun::configure_windows_interface(
                                    &iface_name,
                                    local_ip,
                                    _netmask,
                                    _mtu,
                                )
                                .map_err(p2p_tun::TunError::Io)?;
                                Ok((dev, iface_name))
                            }) {
                                Ok((dev, iface_name)) => {
                                    install_windows_shared_routes(
                                        &iface_name,
                                        &self.config.device_id,
                                        &config,
                                    );
                                    let wrapped = Arc::new(p2p_tun::TunDevice::Windows(dev));
                                    let rx_task = self.spawn_tun_rx_task(Arc::clone(&wrapped));
                                    *self.tun_handle.write().await = Some(ActiveTun {
                                        device: wrapped,
                                        virtual_ip: local_ip,
                                        prefix_len,
                                        mtu: _mtu,
                                        external: false,
                                        rx_task,
                                    });
                                    *self.tun_last_error.write().await = None;
                                    *self.tun_active.write().await = true;
                                }
                                Err(e) => {
                                    let msg = format!(
                                        "Windows 虚拟网卡启动失败（请以管理员权限运行并确保 wintun.dll 可用，端口映射仍可用）: {e}"
                                    );
                                    warn!("{msg}");
                                    *self.tun_last_error.write().await = Some(msg);
                                    *self.tun_active.write().await = false;
                                }
                            }
                        }
                    }

                    #[cfg(target_os = "android")]
                    {
                        let has_ext = self
                            .tun_handle
                            .read()
                            .await
                            .as_ref()
                            .is_some_and(|h| h.external);
                        if has_ext {
                            *self.tun_last_error.write().await = None;
                            *self.tun_active.write().await = true;
                        } else {
                            *self.tun_last_error.write().await =
                                Some("等待 Android VPN 授权启动虚拟网卡".to_string());
                            *self.tun_active.write().await = false;
                        }
                    }

                    #[cfg(not(any(
                        target_os = "linux",
                        target_os = "windows",
                        target_os = "android"
                    )))]
                    {
                        let has_ext = self.tun_handle.read().await.is_some();
                        if has_ext {
                            *self.tun_last_error.write().await = None;
                            *self.tun_active.write().await = true;
                        } else {
                            *self.tun_last_error.write().await = Some(
                                "当前平台暂不支持原生虚拟网卡，端口映射仍可正常使用".to_string(),
                            );
                            *self.tun_active.write().await = false;
                        }
                    }
                }
            }
        }

        // Rebuild host-side rule lookup map (indices 0..0xFFFD) for rules targeting this device.
        let rule_indices = assign_rule_indices(&config.port_mappings);
        let mut new_host_map = HashMap::new();
        for rule in &config.port_mappings {
            if rule.enabled && rule.target_device_id == self.config.device_id {
                if let Some(&rule_idx) = rule_indices.get(&rule.id) {
                    new_host_map.insert(rule_idx, rule.clone());
                }
            }
        }
        // Prune and abort stale host UDP forward sockets for removed or changed rules.
        {
            let mut udp_sockets = self.host_udp_sockets.write().await;
            let stale: Vec<(String, u16)> = udp_sockets
                .iter()
                .filter(
                    |((_, channel_id), entry)| match new_host_map.get(channel_id) {
                        Some(rule) => {
                            rule.proto != MappingProto::Udp || rule.target_addr != entry.target
                        }
                        None => true,
                    },
                )
                .map(|(key, _)| key.clone())
                .collect();
            for key in stale {
                if let Some(entry) = udp_sockets.remove(&key) {
                    entry.rx_task.abort();
                }
            }
        }
        *self.host_rule_map.write().await = new_host_map;

        let prev_pref = self.network_config.read().await.transport_pref;
        *self.network_config.write().await = config.clone();

        if prev_pref != config.transport_pref {
            // Preserve valid cached nat_type / ipv4_candidates; only clear or update ipv6_candidates.
            if config.transport_pref == TransportPreference::Ipv4Only {
                if let Some(ref mut cached) = *self.discovered_cache.write().await {
                    cached.ipv6_candidates.clear();
                }
            } else if !is_loopback_controller(&self.config.controller_url)
                && !self.config.disable_ipv6_discovery
            {
                let v6_opt = tokio::task::spawn_blocking(discovery::discover_global_ipv6)
                    .await
                    .ok()
                    .flatten();
                if let Some(ref mut cached) = *self.discovered_cache.write().await {
                    if let Some(v6) = v6_opt {
                        cached.ipv6_candidates = vec![format!("[{v6}]:0")];
                    }
                }
            }
        }

        if config.transport_pref == TransportPreference::Ipv4Only {
            let v6_sessions: Vec<Arc<PeerSessionEntry>> = {
                let mut guard = self.sessions.write().await;
                let v6_ids: Vec<String> = guard
                    .iter()
                    .filter(|(_, e)| e.path_kind == LinkPathKind::DirectIpv6)
                    .map(|(id, _)| id.clone())
                    .collect();
                v6_ids
                    .into_iter()
                    .filter_map(|id| guard.remove(&id))
                    .collect()
            };
            if !v6_sessions.is_empty() {
                {
                    let mut phases = self.peer_phases.write().await;
                    for entry in &v6_sessions {
                        phases.remove(&entry.peer_device_id);
                    }
                }
                for entry in v6_sessions {
                    info!(
                        peer = %entry.peer_device_id,
                        session_gen = entry.session_gen,
                        "Closing IPv6 session due to Ipv4Only transport preference"
                    );
                    entry.abort_tasks();
                    entry.session.close().await;
                }
            } else {
                self.peer_phases
                    .write()
                    .await
                    .retain(|_, p| p.path_kind != LinkPathKind::DirectIpv6);
            }
        }

        self.reconcile_guest_forwarders(&config).await;

        if prev_pref != config.transport_pref {
            self.link_report_notify.notify_one();
            self.heartbeat_notify.notify_one();
        }

        if self.ws_out_tx.read().await.is_some() {
            let ctx = self.reconcile_ctx();
            let should_defer = defer_cold_reconcile
                && !is_loopback_controller(&self.config.controller_url)
                && self.known_peers.read().await.is_empty();
            if should_defer {
                let peers_notify = Arc::clone(&self.known_peers_notify);
                let known_peers = Arc::clone(&self.known_peers);
                tokio::spawn(async move {
                    let notified = peers_notify.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    if known_peers.read().await.is_empty() {
                        tokio::select! {
                            _ = &mut notified => {}
                            _ = tokio::time::sleep(Duration::from_millis(150)) => {}
                        }
                    }
                    ctx.reconcile().await;
                });
            } else {
                tokio::spawn(async move {
                    ctx.reconcile().await;
                });
            }
        }
        Ok(())
    }

    /// Handle incoming `PeerCandidates` signaling with IPv6-first / IPv4-CGNAT fallback.
    #[allow(clippy::too_many_arguments)]
    pub async fn handle_peer_candidates(
        &self,
        from_device_id: String,
        session_id: String,
        is_answer: bool,
        candidates: Vec<String>,
        ipv6_candidates: Vec<String>,
        nat_type: String,
        port_step: i32,
    ) {
        self.handle_peer_candidates_with_flags(
            from_device_id,
            session_id,
            is_answer,
            candidates,
            ipv6_candidates,
            nat_type,
            port_step,
            false,
        )
        .await;
    }

    /// Handle incoming `PeerCandidates` signaling, optionally honoring a peer's manual
    /// `force_repunch` request (rate-limited per peer) to evict an existing session.
    #[allow(clippy::too_many_arguments)]
    pub async fn handle_peer_candidates_with_flags(
        &self,
        from_device_id: String,
        session_id: String,
        is_answer: bool,
        candidates: Vec<String>,
        ipv6_candidates: Vec<String>,
        nat_type: String,
        port_step: i32,
        force_repunch: bool,
    ) {
        self.evict_dead_sessions().await;

        if is_answer {
            let has_alive = self
                .sessions
                .read()
                .await
                .get(&from_device_id)
                .is_some_and(|e| e.is_alive());
            if has_alive {
                debug!(peer = %from_device_id, session_id = %session_id, "Ignoring PunchAnswer for already-connected alive peer");
                return;
            }
        }

        if !is_answer {
            let existing = self.sessions.read().await.get(&from_device_id).cloned();
            if let Some(existing) = existing {
                if existing.is_alive() {
                    let reconnected_at = self
                        .peer_reconnected_at
                        .read()
                        .await
                        .get(&from_device_id)
                        .copied();
                    let stats = existing.session.stats().await;
                    let rx_elapsed = existing.session.last_rx_elapsed();
                    let session_age = existing.established_at.elapsed();
                    let peer_restarted =
                        reconnected_at.is_some_and(|t| t >= existing.established_at);
                    let peer_ip_changed = peer_public_ip_changed(
                        &existing.peer_endpoint,
                        &candidates,
                        &ipv6_candidates,
                    );
                    let now = Instant::now();
                    let last_repunch = *self.last_repunch_started.read().await;
                    let pre_repunch_session = last_repunch
                        .is_some_and(|started| existing.established_at <= started);
                    let normal_evict = should_evict_existing_session_on_offer(
                        stats.established,
                        session_age,
                        rx_elapsed,
                        peer_restarted,
                        peer_ip_changed,
                    ) || pre_repunch_session;

                    // When both peers execute `all/reconnect` concurrently and one already
                    // established a brand-new post-repunch session, break glare deterministically
                    // by `from_device_id < self.config.device_id` to prevent mutual eviction.
                    let post_repunch_glare_protected = last_repunch.is_some_and(|started| {
                        existing.established_at > started
                            && session_age < REPUNCH_DEBOUNCE
                            && from_device_id >= self.config.device_id
                    });

                    let force_evict_allowed = if normal_evict {
                        false
                    } else if force_repunch && !post_repunch_glare_protected {
                        let mut guard = self.last_peer_force_evict.write().await;
                        guard.retain(|_, prev| {
                            now.saturating_duration_since(*prev) < PEER_FORCE_EVICT_COOLDOWN
                        });
                        let allowed = !guard.contains_key(&from_device_id);
                        if allowed {
                            guard.insert(from_device_id.clone(), now);
                        }
                        allowed
                    } else {
                        false
                    };
                    if normal_evict || force_evict_allowed {
                        info!(
                            peer = %from_device_id,
                            session_id = %session_id,
                            session_gen = existing.session_gen,
                            established = stats.established,
                            session_age_ms = session_age.as_millis() as u64,
                            rx_elapsed_ms = rx_elapsed.as_millis() as u64,
                            peer_restarted,
                            peer_ip_changed,
                            pre_repunch_session,
                            force_repunch,
                            force_evict_allowed,
                            "Evicting existing session on fresh PunchOffer"
                        );
                        let _ = self
                            .evict_session_for_peer(&from_device_id, existing.session_gen)
                            .await;
                    } else {
                        info!(
                            peer = %from_device_id,
                            session_id = %session_id,
                            session_gen = existing.session_gen,
                            session_age_ms = session_age.as_millis() as u64,
                            rx_elapsed_ms = rx_elapsed.as_millis() as u64,
                            peer_ip_changed,
                            "Ignoring stale/glare PunchOffer for healthy established peer session"
                        );
                        return;
                    }
                }
            }

            let local_nat_label = self
                .discovered_cache
                .read()
                .await
                .as_ref()
                .map(|c| c.nat_type.clone())
                .unwrap_or_else(|| "unknown".to_string());
            let resolved_peer_nat_label = resolve_remote_nat_label(
                &nat_type,
                &from_device_id,
                &self.known_peer_nats,
                &self.known_peers,
            )
            .await;
            let incoming_v4_endpoints = extract_public_v4_endpoints(&candidates);
            let mut drop_pending_sid: Option<String> = None;
            let mut check_pending_sid: Option<String> = None;
            {
                let mut in_flight = self.in_flight_peers.write().await;
                in_flight.retain(|_, meta| meta.started_at.elapsed() < IN_FLIGHT_TTL);
                if let Some(active) = in_flight.get(&from_device_id).cloned() {
                    if active.is_inbound_responder {
                        let endpoints_unchanged = !incoming_v4_endpoints.is_empty()
                            && active.remote_v4_endpoints == incoming_v4_endpoints;
                        let elapsed = active.started_at.elapsed();
                        if endpoints_unchanged && elapsed < INBOUND_DUPLICATE_OFFER_DEDUP_WINDOW {
                            info!(
                                peer = %from_device_id,
                                active_session_id = %active.session_id,
                                incoming_session_id = %session_id,
                                elapsed_ms = elapsed.as_millis() as u64,
                                "Ignoring duplicate inbound PunchOffer while responder punch is already in flight"
                            );
                            return;
                        }
                        debug!(
                            peer = %from_device_id,
                            replaced_session_id = %active.session_id,
                            incoming_session_id = %session_id,
                            endpoints_unchanged,
                            elapsed_ms = elapsed.as_millis() as u64,
                            "Replacing in-flight inbound responder PunchOffer"
                        );
                        in_flight.insert(
                            from_device_id.clone(),
                            InFlightPunchMeta::inbound(
                                session_id.clone(),
                                Instant::now(),
                                incoming_v4_endpoints.clone(),
                            ),
                        );
                    } else if should_yield_glare(
                        &self.config.device_id,
                        &local_nat_label,
                        &from_device_id,
                        &resolved_peer_nat_label,
                    ) {
                        debug!(
                            peer = %from_device_id,
                            dropped_offer = %active.session_id,
                            incoming_offer = %session_id,
                            "Yielding outbound PunchOffer to resolve glare deterministically"
                        );
                        in_flight.insert(
                            from_device_id.clone(),
                            InFlightPunchMeta::inbound(
                                session_id.clone(),
                                Instant::now(),
                                incoming_v4_endpoints.clone(),
                            ),
                        );
                        drop_pending_sid = Some(active.session_id);
                    } else if active.started_at.elapsed() >= PENDING_OFFER_YIELD_AGE {
                        check_pending_sid = Some(active.session_id);
                    } else {
                        debug!(peer = %from_device_id, session_id = %session_id, "Ignoring duplicate responder PunchOffer while authoritative outbound punch is in flight");
                        return;
                    }
                } else {
                    in_flight.insert(
                        from_device_id.clone(),
                        InFlightPunchMeta::inbound(
                            session_id.clone(),
                            Instant::now(),
                            incoming_v4_endpoints.clone(),
                        ),
                    );
                }
            }
            if let Some(active_session_id) = check_pending_sid {
                // Never hold `in_flight_peers` while reading/writing `pending_offers`
                // to prevent AB-BA deadlocks with `ReconcileCtx::reconcile`.
                let has_pending_offer = self
                    .pending_offers
                    .read()
                    .await
                    .contains_key(&active_session_id);
                if !has_pending_offer {
                    debug!(peer = %from_device_id, session_id = %session_id, "Ignoring duplicate responder PunchOffer while authoritative outbound punch is in flight");
                    return;
                }
                let swapped = {
                    let mut in_flight = self.in_flight_peers.write().await;
                    if in_flight
                        .get(&from_device_id)
                        .is_some_and(|meta| meta.session_id == active_session_id)
                    {
                        in_flight.insert(
                            from_device_id.clone(),
                            InFlightPunchMeta::inbound(
                                session_id.clone(),
                                Instant::now(),
                                incoming_v4_endpoints,
                            ),
                        );
                        true
                    } else {
                        false
                    }
                };
                if swapped {
                    debug!(
                        peer = %from_device_id,
                        dropped_offer = %active_session_id,
                        incoming_offer = %session_id,
                        "Yielding stale outbound PunchOffer to resolve glare deterministically"
                    );
                    drop_pending_sid = Some(active_session_id);
                } else {
                    debug!(peer = %from_device_id, session_id = %session_id, "Ignoring duplicate responder PunchOffer after in-flight offer changed");
                    return;
                }
            }
            if let Some(active_session_id) = drop_pending_sid {
                self.pending_offers.write().await.remove(&active_session_id);
            }
        }

        self.handle_peer_candidates_inner(
            &from_device_id,
            session_id.clone(),
            is_answer,
            candidates,
            ipv6_candidates,
            nat_type,
            port_step,
        )
        .await;

        release_in_flight_if_matches(&self.in_flight_peers, &from_device_id, &session_id).await;
    }

    #[allow(clippy::too_many_arguments)]
    async fn handle_peer_candidates_inner(
        &self,
        from_device_id: &str,
        session_id: String,
        is_answer: bool,
        candidates: Vec<String>,
        ipv6_candidates: Vec<String>,
        nat_type: String,
        port_step: i32,
    ) {
        let net = self.network_config.read().await.clone();
        let ipv6_in_cooldown = is_ipv6_in_cooldown(&self.ipv6_failed_until, from_device_id).await;
        let ipv6_disabled = self.config.disable_ipv6_discovery
            || net.transport_pref == TransportPreference::Ipv4Only;
        let prefer_ipv6 = net.transport_pref == TransportPreference::Ipv6First
            && !ipv6_in_cooldown
            && !ipv6_disabled;
        let dense_window = net.dense_large_step_window;

        let controller_loopback = is_loopback_controller(&self.config.controller_url);
        let peer_known_without_ipv6 =
            known_peer_online_without_ipv6(&self.known_peers, from_device_id).await;
        let has_live_offered_v6 = ipv6_candidates.iter().any(|s| {
            s.parse::<SocketAddr>()
                .ok()
                .is_some_and(|a| a.is_ipv6() && a.port() != 0)
        });
        let offered_loopback_v6 = ipv6_candidates.iter().any(|s| {
            s.parse::<SocketAddr>()
                .ok()
                .is_some_and(|a| a.is_ipv6() && a.ip().is_loopback() && a.port() != 0)
        });
        let local_v6_available = controller_loopback
            || tokio::task::spawn_blocking(discovery::discover_global_ipv6)
                .await
                .ok()
                .flatten()
                .is_some();
        let skip_ipv6 = !ipv6_path_allowed(
            ipv6_in_cooldown,
            ipv6_disabled,
            peer_known_without_ipv6,
            local_v6_available,
            offered_loopback_v6,
            has_live_offered_v6,
        );
        let offered_v6_all: Vec<SocketAddr> = if skip_ipv6 {
            debug!(
                peer = %from_device_id,
                ipv6_in_cooldown,
                ipv6_disabled,
                peer_known_without_ipv6,
                local_v6_available,
                "Skipping IPv6 candidates"
            );
            Vec::new()
        } else {
            parse_ipv6_candidates_up_to(&ipv6_candidates, MAX_IPV6_CANDIDATES)
        };
        let offered_v6: Option<SocketAddr> = offered_v6_all.first().copied();

        let offered_v4_raw: Vec<SocketAddr> = parse_ipv4_candidates(&candidates);
        let local_wan_ips = cached_wan_ipv4s(&self.discovered_cache).await;
        let local_lan_ip = if controller_loopback {
            None
        } else {
            discovery::discover_local_ipv4()
        };
        let (offered_v4_all, same_lan_24) =
            prioritize_lan_candidates(offered_v4_raw, &local_wan_ips, local_lan_ip);
        let (lan_targets, wan_targets) =
            split_lan_wan_targets(offered_v4_all.clone(), &local_wan_ips, local_lan_ip);
        let offered_v4: Option<SocketAddr> = offered_v4_all.first().copied();

        if !is_inconclusive_nat(&nat_type) {
            self.known_peer_nats
                .write()
                .await
                .insert(from_device_id.to_string(), nat_type.trim().to_string());
        }
        let remote_nat_label = resolve_remote_nat_label(
            &nat_type,
            from_device_id,
            &self.known_peer_nats,
            &self.known_peers,
        )
        .await;

        if !is_answer {
            self.set_peer_phase(
                from_device_id,
                "discovering",
                LinkPathKind::Unknown,
                "",
                "preparing responder candidates",
                true,
            )
            .await;
        }

        let controller_stun = self.controller_stun_addr.read().await.clone();
        let can_use_v6 = if ipv6_disabled || ipv6_in_cooldown {
            false
        } else if offered_v6.is_some_and(|a| a.ip().is_loopback()) {
            true
        } else {
            local_v6_available
        };
        let race_both_v6_v4 =
            prefer_ipv6 && can_use_v6 && offered_v6.is_some() && offered_v4.is_some();

        let (
            race_v6_pair,
            lan_socket,
            v4_sockets,
            local_v4_advertised,
            target_addr,
            path_kind,
            is_loopback,
        ) = if is_answer {
            let pending = self.pending_offers.write().await.remove(&session_id);
            let matched = pending.and_then(|offer| {
                let v6_pair = if prefer_ipv6 && can_use_v6 {
                    offer.v6.zip(offered_v6)
                } else {
                    None
                };
                let lan_pair = offer.lan_socket.zip(lan_targets.first().copied());
                let wan_primary = wan_targets.first().copied().or_else(|| {
                    if lan_pair.is_none() {
                        offered_v4
                    } else {
                        None
                    }
                });
                let v4_pair = wan_primary.and_then(|addr| {
                    if !offer.v4_sockets.is_empty() {
                        Some((offer.v4_advertised, addr))
                    } else {
                        None
                    }
                });

                if v6_pair.is_none() && v4_pair.is_none() && lan_pair.is_none() {
                    warn!(
                        peer = %from_device_id,
                        session_id = %session_id,
                        has_offered_v6 = offered_v6.is_some(),
                        has_offered_v4 = offered_v4.is_some(),
                        "PunchAnswer did not match stored pending offer sockets; falling back"
                    );
                    return None;
                }

                let mut loopback = is_loopback_controller(&self.config.controller_url);
                if let Some((sock, addr)) = &v6_pair {
                    loopback |= addr.ip().is_loopback()
                        || sock.local_addr().is_ok_and(|a| a.ip().is_loopback());
                }
                if let Some((_, addr)) = &v4_pair {
                    loopback |= addr.ip().is_loopback()
                        || offer
                            .v4_sockets
                            .first()
                            .and_then(|s| s.local_addr().ok())
                            .is_some_and(|a| a.ip().is_loopback());
                }
                if let Some((sock, addr)) = &lan_pair {
                    loopback |= addr.ip().is_loopback()
                        || sock.local_addr().is_ok_and(|a| a.ip().is_loopback());
                }

                let (v4s, v4adv, target, kind) = if let Some((adv, addr)) = v4_pair {
                    (offer.v4_sockets, adv, addr, LinkPathKind::DirectIpv4)
                } else if let Some((_, addr)) = &lan_pair {
                    (Vec::new(), Vec::new(), *addr, LinkPathKind::DirectLan)
                } else if let Some((_, addr)) = &v6_pair {
                    (Vec::new(), Vec::new(), *addr, LinkPathKind::DirectIpv6)
                } else {
                    unreachable!("at least one path pair is present");
                };
                Some((
                    v6_pair,
                    lan_pair.map(|(sock, _)| sock),
                    v4s,
                    v4adv,
                    target,
                    kind,
                    loopback,
                ))
            });

            if let Some(selected) = matched {
                selected
            } else {
                let has_alive = self
                    .sessions
                    .read()
                    .await
                    .get(from_device_id)
                    .is_some_and(|e| e.is_alive());
                if has_alive {
                    debug!(
                        peer = %from_device_id,
                        session_id = %session_id,
                        "Ignoring PunchAnswer fallback because peer session is already alive"
                    );
                    return;
                }
                let Some((addr, bind, kind)) =
                    select_target_and_bind(prefer_ipv6, can_use_v6, offered_v6, offered_v4)
                else {
                    warn!(
                        peer = %from_device_id,
                        session_id = %session_id,
                        "PeerCandidates contained no usable endpoints"
                    );
                    self.set_peer_phase(
                        from_device_id,
                        "failed",
                        LinkPathKind::Unknown,
                        "",
                        "no usable peer endpoints",
                        false,
                    )
                    .await;
                    return;
                };
                let Ok(fresh) = bind_udp_socket(bind).await else {
                    warn!(%bind, "Failed to bind fallback initiator UDP socket");
                    self.set_peer_phase(
                        from_device_id,
                        "failed",
                        kind,
                        addr.to_string(),
                        "failed to bind initiator UDP socket",
                        false,
                    )
                    .await;
                    return;
                };
                p2p_tunnel::tune_udp_socket_buffers(&fresh);
                let loopback = addr.ip().is_loopback();
                let fresh = Arc::new(fresh);
                let is_lan_target = kind == LinkPathKind::DirectIpv4 && lan_targets.contains(&addr);
                let (lan_out, v4_out) = if is_lan_target {
                    (Some(Arc::clone(&fresh)), Vec::new())
                } else {
                    (None, vec![fresh])
                };
                (None, lan_out, v4_out, Vec::new(), addr, kind, loopback)
            }
        } else if race_both_v6_v4 {
            let v6_target = offered_v6.expect("checked Some");
            let v4_target = offered_v4.expect("checked Some");
            let v6_bind = if v6_target.ip().is_loopback() {
                SocketAddr::new(IpAddr::V6(std::net::Ipv6Addr::LOCALHOST), 0)
            } else {
                SocketAddr::new(IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED), 0)
            };
            let v4_bind = if v4_target.ip().is_loopback() {
                SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 0)
            } else {
                SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 0)
            };
            let v6_sock_opt = bind_udp_socket(v6_bind).await.ok().map(|s| {
                p2p_tunnel::tune_udp_socket_buffers(&s);
                Arc::new(s)
            });
            let is_v4_public = !v4_target.ip().is_loopback()
                && !is_loopback_controller(&self.config.controller_url);
            let want_wan_sockets = is_v4_public && (!same_lan_24 || !wan_targets.is_empty());
            let desired_sock_count = if want_wan_sockets {
                let local_nat_label = self
                    .discovered_cache
                    .read()
                    .await
                    .as_ref()
                    .map(|c| c.nat_type.clone())
                    .unwrap_or_else(|| "unknown".to_string());
                preferred_prebound_socket_count(&local_nat_label, Some(&remote_nat_label))
            } else {
                1
            };
            let mut bound_v4: Vec<Arc<UdpSocket>> = Vec::with_capacity(desired_sock_count);
            let mut mapped_v4: Vec<SocketAddr> = Vec::new();
            if want_wan_sockets {
                for entry in self.warm_pool.checkout(desired_sock_count) {
                    bound_v4.push(entry.socket);
                    mapped_v4.push(entry.mapped_addr);
                }
            }
            let deficit = desired_sock_count.saturating_sub(bound_v4.len());
            let mut fresh_v4 = Vec::with_capacity(deficit);
            for idx in 0..deficit {
                match UdpSocket::bind(v4_bind).await {
                    Ok(s) => {
                        p2p_tunnel::tune_udp_socket_buffers(&s);
                        fresh_v4.push(Arc::new(s));
                    }
                    Err(e) => {
                        if bound_v4.is_empty() && idx == 0 {
                            warn!(error = %e, %v4_bind, "Failed to bind responder IPv4 UDP socket for Happy-Eyeballs");
                            break;
                        }
                        debug!(error = %e, idx, wanted = desired_sock_count, "Additional responder IPv4 bind failed");
                        break;
                    }
                }
            }
            let loopback = v4_target.ip().is_loopback()
                || v6_target.ip().is_loopback()
                || is_loopback_controller(&self.config.controller_url);
            let mut lan_socket_opt: Option<Arc<UdpSocket>> = None;
            let mut lan_candidates: Vec<SocketAddr> = Vec::new();
            if !loopback {
                if let Some(ip) = local_lan_ip.filter(|ip| !ip.is_loopback()) {
                    if let Ok(s) = UdpSocket::bind("0.0.0.0:0").await {
                        p2p_tunnel::tune_udp_socket_buffers(&s);
                        if let Ok(local) = s.local_addr() {
                            lan_candidates.push(SocketAddr::new(IpAddr::V4(ip), local.port()));
                            lan_socket_opt = Some(Arc::new(s));
                        }
                    }
                }
            }
            let has_warm_v4 = !bound_v4.is_empty();
            if should_run_punch_answer_wan_stun(
                loopback,
                want_wan_sockets,
                has_warm_v4,
                !fresh_v4.is_empty(),
            ) {
                let mapped_list = resolve_sockets_stun_concurrent(
                    &fresh_v4,
                    controller_stun.as_deref(),
                    Some(FAST_STUN_TIMEOUT),
                )
                .await;
                mapped_v4.extend(mapped_list.into_iter().flatten());
                bound_v4.extend(fresh_v4);
            } else if !has_warm_v4 {
                bound_v4.extend(fresh_v4);
            }
            if bound_v4.is_empty() && v6_sock_opt.is_none() && lan_socket_opt.is_none() {
                self.set_peer_phase(
                    from_device_id,
                    "failed",
                    LinkPathKind::Unknown,
                    "",
                    "failed to bind responder UDP sockets",
                    false,
                )
                .await;
                return;
            }
            let ans_v6 = if let Some(ref s) = v6_sock_opt {
                if loopback {
                    s.local_addr()
                        .ok()
                        .map(|a| vec![a.to_string()])
                        .unwrap_or_default()
                } else {
                    let local_port = s.local_addr().map(|a| a.port()).unwrap_or(0);
                    let mapped_v6 = discovery::resolve_socket_public_addr_with_controller_stun(
                        s,
                        &[],
                        controller_stun.as_deref(),
                    )
                    .await;
                    let extra_v6 = tokio::task::spawn_blocking(|| {
                        discovery::discover_global_ipv6_candidates_up_to(MAX_IPV6_CANDIDATES)
                    })
                    .await
                    .unwrap_or_default();
                    collect_ipv6_offer_candidates(
                        mapped_v6,
                        None,
                        &extra_v6,
                        local_port,
                        MAX_IPV6_CANDIDATES,
                    )
                }
            } else {
                Vec::new()
            };
            let (ans_v4, local_adv, ans_nat, ans_step) = if bound_v4.is_empty() {
                (Vec::new(), Vec::new(), "none".to_string(), 0)
            } else if loopback {
                let local = bound_v4[0].local_addr().ok();
                let list = local.map(|a| vec![a.to_string()]).unwrap_or_default();
                let adv = local.into_iter().collect();
                (list, adv, "cone".to_string(), 1)
            } else {
                if should_run_fallback_controller_stun(
                    loopback,
                    want_wan_sockets,
                    mapped_v4.is_empty(),
                ) {
                    if let Some(fallback_addr) =
                        fallback_controller_stun_probe(&bound_v4[0], controller_stun.as_deref())
                            .await
                    {
                        mapped_v4.push(fallback_addr);
                    }
                }
                let list = collect_advertised_ipv4_candidates_multi(&mapped_v4, &lan_candidates);
                let adv = if !mapped_v4.is_empty() {
                    mapped_v4.clone()
                } else {
                    lan_candidates.clone()
                };
                let (nat, step) = if !mapped_v4.is_empty() {
                    let cached = peek_or_trigger_discovery(
                        &self.config,
                        &self.network_config,
                        &self.discovered_cache,
                        &self.controller_stun_addr,
                        &self.discovery_in_flight,
                        Some(&self.warm_pool),
                    )
                    .await;
                    (cached.nat_type, cached.port_step)
                } else if same_lan_24 {
                    ("cone".to_string(), 1)
                } else {
                    ("unknown".to_string(), 1)
                };
                (list, adv, nat, step)
            };
            if should_abort_wan_punch_answer(
                loopback,
                want_wan_sockets,
                same_lan_24,
                mapped_v4.is_empty(),
                ans_v6.is_empty(),
            ) {
                warn!(
                    peer = %from_device_id,
                    session_id = %session_id,
                    v4 = ?ans_v4,
                    "Aborting PunchAnswer: zero public IPv4/IPv6 candidates for WAN peer"
                );
                self.set_peer_phase(
                    from_device_id,
                    "failed",
                    LinkPathKind::DirectIpv4,
                    "",
                    "zero public IPv4/IPv6 candidates for WAN peer",
                    false,
                )
                .await;
                return;
            }
            if ans_v4.is_empty() && ans_v6.is_empty() {
                self.set_peer_phase(
                    from_device_id,
                    "failed",
                    LinkPathKind::Unknown,
                    "",
                    "failed to resolve responder IPv6 or IPv4 address",
                    false,
                )
                .await;
                return;
            }
            if let Some(tx) = self.ws_out_tx.read().await.clone() {
                let public_v4_count = count_public_ipv4_candidates(&ans_v4);
                info!(
                    peer = %from_device_id,
                    session_id = %session_id,
                    v4 = ?ans_v4,
                    v6 = ?ans_v6,
                    public_v4_count,
                    nat_type = %ans_nat,
                    port_step = ans_step,
                    "Sending PunchAnswer"
                );
                if tx
                    .send(AgentToController::PunchAnswer {
                        to_device_id: from_device_id.to_string(),
                        session_id: session_id.clone(),
                        candidates: ans_v4,
                        ipv6_candidates: ans_v6,
                        nat_type: ans_nat,
                        port_step: ans_step,
                    })
                    .await
                    .is_err()
                {
                    warn!(peer = %from_device_id, "Failed to send PunchAnswer over WS");
                    return;
                }
            }
            let v4_empty = bound_v4.is_empty();
            let target_out = if !v4_empty {
                v4_target
            } else if let Some(target) = lan_targets.first() {
                *target
            } else {
                v6_target
            };
            let kind_out = if !v4_empty {
                LinkPathKind::DirectIpv4
            } else if lan_socket_opt.is_some() {
                LinkPathKind::DirectLan
            } else {
                LinkPathKind::DirectIpv6
            };
            let local_adv_out = if v4_empty { Vec::new() } else { local_adv };
            (
                v6_sock_opt.map(|sock| (sock, v6_target)),
                lan_socket_opt,
                bound_v4,
                local_adv_out,
                target_out,
                kind_out,
                loopback,
            )
        } else {
            let Some((addr, bind, kind)) =
                select_target_and_bind(prefer_ipv6, can_use_v6, offered_v6, offered_v4)
            else {
                warn!(
                    peer = %from_device_id,
                    session_id = %session_id,
                    responder_can_use_ipv6 = can_use_v6,
                    "PeerCandidates contained no usable endpoints"
                );
                self.set_peer_phase(
                    from_device_id,
                    "failed",
                    LinkPathKind::Unknown,
                    "",
                    "no usable peer endpoints",
                    false,
                )
                .await;
                return;
            };
            let is_v4_public = kind == LinkPathKind::DirectIpv4
                && !addr.ip().is_loopback()
                && !is_loopback_controller(&self.config.controller_url);
            let want_wan_sockets = is_v4_public && (!same_lan_24 || !wan_targets.is_empty());
            let desired_sock_count = if want_wan_sockets {
                let local_nat_label = self
                    .discovered_cache
                    .read()
                    .await
                    .as_ref()
                    .map(|c| c.nat_type.clone())
                    .unwrap_or_else(|| "unknown".to_string());
                preferred_prebound_socket_count(&local_nat_label, Some(&remote_nat_label))
            } else {
                1
            };
            let mut bound_sockets = Vec::with_capacity(desired_sock_count);
            let mut pre_mapped_v4: Vec<SocketAddr> = Vec::new();
            if want_wan_sockets {
                for entry in self.warm_pool.checkout(desired_sock_count) {
                    bound_sockets.push(entry.socket);
                    pre_mapped_v4.push(entry.mapped_addr);
                }
            }
            let deficit = desired_sock_count.saturating_sub(bound_sockets.len());
            let mut fresh_sockets = Vec::with_capacity(deficit);
            for idx in 0..deficit {
                match bind_udp_socket(bind).await {
                    Ok(s) => {
                        p2p_tunnel::tune_udp_socket_buffers(&s);
                        fresh_sockets.push(Arc::new(s));
                    }
                    Err(e) => {
                        if bound_sockets.is_empty() && idx == 0 {
                            warn!(error = %e, %bind, "Failed to bind responder punch UDP socket");
                            self.set_peer_phase(
                                from_device_id,
                                "failed",
                                kind,
                                addr.to_string(),
                                "failed to bind responder UDP socket",
                                false,
                            )
                            .await;
                            return;
                        }
                        debug!(error = %e, idx, wanted = desired_sock_count, "Additional responder UDP socket bind failed");
                        break;
                    }
                }
            }
            bound_sockets.extend(fresh_sockets);
            let loopback = addr.ip().is_loopback()
                || is_loopback_controller(&self.config.controller_url)
                || bound_sockets[0]
                    .local_addr()
                    .is_ok_and(|a| a.ip().is_loopback());
            let mut lan_socket_opt: Option<Arc<UdpSocket>> = None;
            let mut lan_candidates: Vec<SocketAddr> = Vec::new();
            if !loopback && kind == LinkPathKind::DirectIpv4 {
                if let Some(ip) = local_lan_ip.filter(|ip| !ip.is_loopback()) {
                    if let Ok(s) = UdpSocket::bind("0.0.0.0:0").await {
                        p2p_tunnel::tune_udp_socket_buffers(&s);
                        if let Ok(local) = s.local_addr() {
                            lan_candidates.push(SocketAddr::new(IpAddr::V4(ip), local.port()));
                            lan_socket_opt = Some(Arc::new(s));
                        }
                    }
                }
            }

            let (ans_v4, ans_v6, ans_nat, ans_step, local_advertised) = if loopback {
                let Some(local) = bound_sockets[0].local_addr().ok() else {
                    return;
                };
                if local.is_ipv6() {
                    (
                        Vec::new(),
                        vec![local.to_string()],
                        "cone".to_string(),
                        1,
                        Vec::new(),
                    )
                } else {
                    (
                        vec![local.to_string()],
                        Vec::new(),
                        "cone".to_string(),
                        1,
                        vec![local],
                    )
                }
            } else if kind == LinkPathKind::DirectIpv6 {
                let local_port = bound_sockets[0]
                    .local_addr()
                    .map(|a| a.port())
                    .unwrap_or(0);
                let mapped_v6 = discovery::resolve_socket_public_addr_with_controller_stun(
                    &bound_sockets[0],
                    &[],
                    controller_stun.as_deref(),
                )
                .await;
                let extra_v6 = tokio::task::spawn_blocking(|| {
                    discovery::discover_global_ipv6_candidates_up_to(MAX_IPV6_CANDIDATES)
                })
                .await
                .unwrap_or_default();
                let ans_v6 = collect_ipv6_offer_candidates(
                    mapped_v6,
                    None,
                    &extra_v6,
                    local_port,
                    MAX_IPV6_CANDIDATES,
                );
                if ans_v6.is_empty() {
                    warn!(peer = %from_device_id, "Failed to resolve responder IPv6 address");
                    self.set_peer_phase(
                        from_device_id,
                        "failed",
                        LinkPathKind::DirectIpv6,
                        addr.to_string(),
                        "failed to resolve responder IPv6 address",
                        false,
                    )
                    .await;
                    return;
                }
                (Vec::new(), ans_v6, "none".to_string(), 0, Vec::new())
            } else {
                let mut mapped_addrs = pre_mapped_v4;
                let has_warm_v4 = !mapped_addrs.is_empty();
                let fresh_start = mapped_addrs.len();
                if should_run_punch_answer_wan_stun(
                    loopback,
                    want_wan_sockets,
                    has_warm_v4,
                    fresh_start < bound_sockets.len(),
                ) {
                    let mapped_list = resolve_sockets_stun_concurrent(
                        &bound_sockets[fresh_start..],
                        controller_stun.as_deref(),
                        Some(FAST_STUN_TIMEOUT),
                    )
                    .await;
                    mapped_addrs.extend(mapped_list.into_iter().flatten());
                }
                if should_run_fallback_controller_stun(
                    loopback,
                    want_wan_sockets,
                    mapped_addrs.is_empty(),
                ) {
                    if let Some(fallback_addr) = fallback_controller_stun_probe(
                        &bound_sockets[0],
                        controller_stun.as_deref(),
                    )
                    .await
                    {
                        mapped_addrs.push(fallback_addr);
                    }
                }
                let ans_v4 =
                    collect_advertised_ipv4_candidates_multi(&mapped_addrs, &lan_candidates);
                if should_abort_wan_punch_answer(
                    loopback,
                    want_wan_sockets,
                    same_lan_24,
                    mapped_addrs.is_empty(),
                    true,
                ) {
                    warn!(
                        peer = %from_device_id,
                        session_id = %session_id,
                        v4 = ?ans_v4,
                        "Aborting PunchAnswer: zero public IPv4/IPv6 candidates for WAN peer"
                    );
                    self.set_peer_phase(
                        from_device_id,
                        "failed",
                        LinkPathKind::DirectIpv4,
                        addr.to_string(),
                        "zero public IPv4/IPv6 candidates for WAN peer",
                        false,
                    )
                    .await;
                    return;
                }
                if ans_v4.is_empty() {
                    warn!(peer = %from_device_id, "Failed to resolve responder IPv4 STUN or LAN address");
                    self.set_peer_phase(
                        from_device_id,
                        "failed",
                        LinkPathKind::DirectIpv4,
                        addr.to_string(),
                        "failed to resolve responder IPv4 address",
                        false,
                    )
                    .await;
                    return;
                }
                let local_adv: Vec<SocketAddr> = if !mapped_addrs.is_empty() {
                    mapped_addrs.clone()
                } else {
                    lan_candidates.clone()
                };
                let (ans_nat, ans_step) = if !mapped_addrs.is_empty() {
                    let cached = peek_or_trigger_discovery(
                        &self.config,
                        &self.network_config,
                        &self.discovered_cache,
                        &self.controller_stun_addr,
                        &self.discovery_in_flight,
                        Some(&self.warm_pool),
                    )
                    .await;
                    (cached.nat_type, cached.port_step)
                } else if same_lan_24 {
                    ("cone".to_string(), 1)
                } else {
                    debug!(peer = %from_device_id, v4 = ?ans_v4, "STUN IPv4 unavailable; advertising responder LAN candidate");
                    ("unknown".to_string(), 1)
                };
                (ans_v4, Vec::new(), ans_nat, ans_step, local_adv)
            };

            if let Some(tx) = self.ws_out_tx.read().await.clone() {
                let public_v4_count = count_public_ipv4_candidates(&ans_v4);
                info!(
                    peer = %from_device_id,
                    session_id = %session_id,
                    v4 = ?ans_v4,
                    v6 = ?ans_v6,
                    public_v4_count,
                    nat_type = %ans_nat,
                    port_step = ans_step,
                    "Sending PunchAnswer"
                );
                if tx
                    .send(AgentToController::PunchAnswer {
                        to_device_id: from_device_id.to_string(),
                        session_id: session_id.clone(),
                        candidates: ans_v4,
                        ipv6_candidates: ans_v6,
                        nat_type: ans_nat,
                        port_step: ans_step,
                    })
                    .await
                    .is_err()
                {
                    warn!(peer = %from_device_id, "Failed to send PunchAnswer over WS");
                    return;
                }
            }

            (
                None,
                lan_socket_opt,
                bound_sockets,
                local_advertised,
                addr,
                kind,
                loopback,
            )
        };

        // True three-way race on physically disjoint sockets: 0ms LAN, 0ms IPv6
        // (or 40ms headstart for LAN when peers share a /24 subnet), and WAN
        // starting at 0ms (or after a headstart only when IPv6 is usable).
        let race_v6_enabled = race_v6_pair.is_some();
        let has_lan_path = lan_socket.is_some() && !lan_targets.is_empty();
        if race_v6_enabled || has_lan_path {
            let lan_target_opt = if has_lan_path {
                lan_targets.first().copied()
            } else {
                None
            };
            let v6_target_opt = race_v6_pair.as_ref().map(|(_, addr)| *addr);
            let v6_headstart = compute_v6_headstart(same_lan_24, has_lan_path);
            let wan_headstart = if race_v6_enabled {
                HAPPY_EYEBALLS_WAN_HEADSTART
            } else {
                Duration::ZERO
            };
            let target_is_lan = same_lan_24 && is_lan_ipv4(target_addr.ip());
            let prefer_lan_label = has_lan_path && !v6_headstart.is_zero();
            self.set_peer_phase(
                from_device_id,
                if race_v6_enabled && !prefer_lan_label {
                    "punching_ipv6"
                } else {
                    "punching_lan"
                },
                if race_v6_enabled && !prefer_lan_label {
                    LinkPathKind::DirectIpv6
                } else {
                    LinkPathKind::DirectLan
                },
                if prefer_lan_label {
                    lan_target_opt.or(v6_target_opt)
                } else {
                    v6_target_opt.or(lan_target_opt)
                }
                .unwrap_or(target_addr)
                .to_string(),
                format!(
                    "three-way race LAN={:?} IPv6={:?} WAN={} (v6_headstart={}ms wan_headstart={}ms)",
                    lan_target_opt,
                    v6_target_opt,
                    target_addr,
                    v6_headstart.as_millis(),
                    wan_headstart.as_millis()
                ),
                false,
            )
            .await;

            let psk = self.psk;
            let udp_fec_k = net.udp_fec_k;

            type RaceOutcome = (
                TunnelSession,
                mpsc::Receiver<IncomingStreamEvent>,
                LinkPathKind,
                SocketAddr,
            );
            type RaceFuture = std::pin::Pin<
                Box<dyn std::future::Future<Output = Result<RaceOutcome, TunnelError>> + Send>,
            >;

            let lan_fut: Option<RaceFuture> = if has_lan_path {
                let lan_targets_race = lan_targets.clone();
                lan_socket.map(|lan_sock| -> RaceFuture {
                    let lan_primary = lan_targets_race[0];
                    Box::pin(async move {
                        let transport: Arc<dyn TunnelTransport> = if lan_targets_race.len() > 1 {
                            let pairs = lan_targets_race
                                .into_iter()
                                .map(|addr| (Arc::clone(&lan_sock), addr))
                                .collect();
                            Arc::new(UdpTransport::new(pairs)?)
                        } else {
                            Arc::new(UdpTransport::single(lan_sock, lan_primary))
                        };
                        let tcfg = TunnelConfig {
                            psk,
                            handshake_timeout: Duration::from_secs(4),
                            heartbeat_interval: TUNNEL_HEARTBEAT_INTERVAL,
                            idle_timeout: TUNNEL_IDLE_TIMEOUT,
                            udp_fec_k,
                            adaptive_udp_fec: true,
                            ..TunnelConfig::default()
                        };
                        let res = if is_answer {
                            TunnelSession::connect_initiator(transport, tcfg).await
                        } else {
                            TunnelSession::accept_responder(transport, tcfg).await
                        };
                        res.map(|(sess, rx)| (sess, rx, LinkPathKind::DirectLan, lan_primary))
                    })
                })
            } else {
                None
            };

            let v6_fut: Option<RaceFuture> =
                race_v6_pair.map(|(v6_sock, v6_target)| -> RaceFuture {
                    let v6_targets: Vec<SocketAddr> = if offered_v6_all.is_empty() {
                        vec![v6_target]
                    } else {
                        offered_v6_all.clone()
                    };
                    Box::pin(async move {
                        if !v6_headstart.is_zero() {
                            tokio::time::sleep(v6_headstart).await;
                        }
                        let _warmup_guard = spawn_ipv6_simultaneous_open_warmup_multi(
                            Arc::clone(&v6_sock),
                            v6_targets.clone(),
                        );
                        let transport: Arc<dyn TunnelTransport> = if v6_targets.len() > 1 {
                            let pairs = v6_targets
                                .into_iter()
                                .map(|addr| (Arc::clone(&v6_sock), addr))
                                .collect();
                            Arc::new(UdpTransport::new(pairs)?)
                        } else {
                            Arc::new(UdpTransport::single(v6_sock, v6_target))
                        };
                        let tcfg = TunnelConfig {
                            psk,
                            handshake_timeout: IPV6_HANDSHAKE_TIMEOUT,
                            heartbeat_interval: TUNNEL_HEARTBEAT_INTERVAL,
                            idle_timeout: TUNNEL_IDLE_TIMEOUT,
                            udp_fec_k,
                            adaptive_udp_fec: true,
                            ..TunnelConfig::default()
                        };
                        let res = if is_answer {
                            TunnelSession::connect_initiator(transport, tcfg).await
                        } else {
                            TunnelSession::accept_responder(transport, tcfg).await
                        };
                        res.map(|(sess, rx)| (sess, rx, LinkPathKind::DirectIpv6, v6_target))
                    })
                });

            let (local_nat, remote_nat) = if (same_lan_24 && target_is_lan) || is_loopback {
                (NAT_CONE, NAT_CONE)
            } else {
                let local_cached = peek_or_trigger_discovery(
                    &self.config,
                    &self.network_config,
                    &self.discovered_cache,
                    &self.controller_stun_addr,
                    &self.discovery_in_flight,
                    Some(&self.warm_pool),
                )
                .await;
                (
                    effective_nat_for_punch(&local_cached.nat_type),
                    effective_nat_for_punch(&remote_nat_label),
                )
            };
            let v4_targets: Vec<SocketAddr> = if !wan_targets.is_empty() {
                wan_targets.clone()
            } else if !has_lan_path {
                if offered_v4_all.is_empty() {
                    vec![target_addr]
                } else {
                    offered_v4_all.clone()
                }
            } else {
                Vec::new()
            };
            let v4_fut: Option<RaceFuture> = if !v4_targets.is_empty() && !v4_sockets.is_empty() {
                let v4_primary = v4_targets[0];
                Some(Box::pin(async move {
                    if !wan_headstart.is_zero() {
                        tokio::time::sleep(wan_headstart).await;
                    }
                    let (final_pairs, punch_established) = if !is_loopback {
                        let res = run_ipv4_punch(
                            v4_sockets,
                            local_v4_advertised,
                            v4_targets,
                            is_answer,
                            local_nat,
                            remote_nat,
                            port_step,
                            dense_window,
                        )
                        .await;
                        if !res.1 && !target_is_lan && !same_lan_24 {
                            return Err(TunnelError::Io(std::io::Error::new(
                                std::io::ErrorKind::TimedOut,
                                "IPv4 hole punch failed",
                            )));
                        }
                        res
                    } else {
                        (vec![(Arc::clone(&v4_sockets[0]), v4_primary)], false)
                    };
                    let final_peer = final_pairs[0].1;
                    let established_kind =
                        classify_established_path_kind(final_peer, punch_established);
                    let tcfg = TunnelConfig {
                        psk,
                        handshake_timeout: IPV4_HANDSHAKE_TIMEOUT,
                        heartbeat_interval: TUNNEL_HEARTBEAT_INTERVAL,
                        idle_timeout: TUNNEL_IDLE_TIMEOUT,
                        udp_fec_k,
                        adaptive_udp_fec: true,
                        ..TunnelConfig::default()
                    };
                    let transport: Arc<dyn TunnelTransport> = if final_pairs.len() > 1 {
                        Arc::new(UdpTransport::new(final_pairs)?)
                    } else {
                        let (sock, peer) = final_pairs
                            .into_iter()
                            .next()
                            .expect("non-empty final_pairs");
                        Arc::new(UdpTransport::single(sock, peer))
                    };
                    let res = if is_answer {
                        TunnelSession::connect_initiator(transport, tcfg).await
                    } else {
                        TunnelSession::accept_responder(transport, tcfg).await
                    };
                    res.map(|(sess, rx)| (sess, rx, established_kind, final_peer))
                }))
            } else {
                None
            };

            let race_res = race_three_way(lan_fut, v6_fut, v4_fut).await;
            match race_res {
                Ok((session, events_rx, established_kind, final_peer, v6_failed_or_lost)) => {
                    if v6_failed_or_lost {
                        debug!(
                            peer = %from_device_id,
                            "IPv6 lost or missed parallel three-way race; keeping IPv6 eligible"
                        );
                    }
                    self.register_session(
                        from_device_id.to_string(),
                        session,
                        events_rx,
                        established_kind,
                        final_peer.to_string(),
                    )
                    .await;
                }
                Err(e) => {
                    self.set_peer_phase(
                        from_device_id,
                        "failed",
                        LinkPathKind::Unknown,
                        target_addr.to_string(),
                        format!("three-way race failed: {e}"),
                        false,
                    )
                    .await;
                    let race_punch_mode = p2p_core::modes::select_mode(local_nat, remote_nat);
                    warn!(
                        peer = %from_device_id,
                        punch_mode = race_punch_mode,
                        error = %e,
                        "three-way race failed"
                    );
                    mark_discovered_cache_stale(&self.discovered_cache).await;
                    self.warm_pool.trigger_refill();
                    if race_v6_enabled {
                        let both_symmetric =
                            is_symmetric_nat(local_nat) && is_symmetric_nat(remote_nat);
                        let _ = record_ipv6_failure(
                            &self.ipv6_failed_until,
                            &self.ipv6_failure_counts,
                            from_device_id,
                            both_symmetric,
                        )
                        .await;
                        release_in_flight_if_matches(
                            &self.in_flight_peers,
                            from_device_id,
                            &session_id,
                        )
                        .await;
                        let ctx = self.reconcile_ctx();
                        tokio::spawn(async move {
                            let jitter_ms = 150 + (rand::random::<u64>() % 100);
                            tokio::time::sleep(Duration::from_millis(jitter_ms)).await;
                            ctx.reconcile().await;
                        });
                    }
                }
            }
            return;
        }

        let target_is_lan = match (target_addr.ip(), local_lan_ip) {
            (IpAddr::V4(v4), Some(local)) if v4.is_private() || v4.is_link_local() => {
                same_rfc1918_block(v4, local) || (v4.is_link_local() && local.is_link_local())
            }
            _ => false,
        };
        let (punch_state, punch_kind, punch_detail) = if path_kind == LinkPathKind::DirectIpv6 {
            (
                "punching_ipv6",
                LinkPathKind::DirectIpv6,
                format!("probing IPv6 {target_addr}"),
            )
        } else if target_is_lan {
            (
                "punching_lan",
                LinkPathKind::DirectLan,
                format!("probing LAN {target_addr}"),
            )
        } else {
            (
                "punching_ipv4",
                LinkPathKind::PunchIpv4,
                format!("punching IPv4 ({} candidates)", offered_v4_all.len().max(1)),
            )
        };
        self.set_peer_phase(
            from_device_id,
            punch_state,
            punch_kind,
            target_addr.to_string(),
            &punch_detail,
            false,
        )
        .await;

        let (local_nat_code, remote_nat_code) = if !is_loopback
            && path_kind == LinkPathKind::DirectIpv4
        {
            if same_lan_24 && target_is_lan {
                (NAT_CONE, NAT_CONE)
            } else {
                let local_cached = peek_or_trigger_discovery(
                    &self.config,
                    &self.network_config,
                    &self.discovered_cache,
                    &self.controller_stun_addr,
                    &self.discovery_in_flight,
                    Some(&self.warm_pool),
                )
                .await;
                (
                    effective_nat_for_punch(&local_cached.nat_type),
                    effective_nat_for_punch(&remote_nat_label),
                )
            }
        } else {
            let local_nat_label = self
                .discovered_cache
                .read()
                .await
                .as_ref()
                .map(|c| c.nat_type.clone())
                .unwrap_or_else(|| "unknown".to_string());
            (
                effective_nat_for_punch(&local_nat_label),
                effective_nat_for_punch(&remote_nat_label),
            )
        };
        let punch_mode = p2p_core::modes::select_mode(local_nat_code, remote_nat_code);

        info!(
            peer = %from_device_id,
            session_id = %session_id,
            is_answer,
            ?path_kind,
            %target_addr,
            v4_candidate_count = offered_v4_all.len(),
            same_lan_24,
            is_loopback,
            %nat_type,
            port_step,
            dense_window,
            local_nat_code,
            remote_nat_code,
            punch_mode,
            "Attempting direct P2P punch from signaling candidates"
        );

        let (final_pairs, punch_established) = if !is_loopback
            && path_kind == LinkPathKind::DirectIpv4
        {
            let punch_targets = if offered_v4_all.is_empty() {
                vec![target_addr]
            } else {
                offered_v4_all.clone()
            };
            let res = run_ipv4_punch(
                v4_sockets,
                local_v4_advertised,
                punch_targets,
                is_answer,
                local_nat_code,
                remote_nat_code,
                port_step,
                dense_window,
            )
            .await;
            let primary_peer = res.0[0].1;
            if !res.1 && !target_is_lan && !same_lan_24 {
                mark_discovered_cache_stale(&self.discovered_cache).await;
                self.warm_pool.trigger_refill();
                let dual_sym_cooldown = if matches!(punch_mode, 6 | 7 | 8 | 9) {
                    record_dual_sym_failure(
                        &self.dual_sym_failed_until,
                        &self.dual_sym_failure_counts,
                        from_device_id,
                    )
                    .await
                } else {
                    None
                };
                self.set_peer_phase(
                    from_device_id,
                    "failed",
                    LinkPathKind::PunchIpv4,
                    primary_peer.to_string(),
                    "IPv4 hole punch failed (no bidirectional confirmation)",
                    false,
                )
                .await;
                warn!(
                    peer = %from_device_id,
                    target = %primary_peer,
                    punch_mode,
                    backoff_secs = dual_sym_cooldown.map(|d| d.as_secs()).unwrap_or(0),
                    "PunchEngine did not establish bidirectional IPv4 pinhole; failing immediately"
                );
                return;
            }
            res
        } else if path_kind == LinkPathKind::DirectIpv6 && offered_v6_all.len() > 1 {
            let pairs = offered_v6_all
                .iter()
                .copied()
                .map(|addr| (Arc::clone(&v4_sockets[0]), addr))
                .collect();
            (pairs, false)
        } else {
            (vec![(Arc::clone(&v4_sockets[0]), target_addr)], false)
        };

        let final_peer = final_pairs[0].1;
        let established_kind = classify_established_path_kind(final_peer, punch_established);
        self.set_peer_phase(
            from_device_id,
            "handshaking",
            established_kind,
            final_peer.to_string(),
            format!("X25519/AEAD handshake with {final_peer}"),
            false,
        )
        .await;

        let handshake_timeout = if established_kind == LinkPathKind::DirectIpv6 {
            IPV6_HANDSHAKE_TIMEOUT
        } else {
            IPV4_HANDSHAKE_TIMEOUT
        };
        let tcfg = TunnelConfig {
            psk: self.psk,
            handshake_timeout,
            heartbeat_interval: TUNNEL_HEARTBEAT_INTERVAL,
            idle_timeout: TUNNEL_IDLE_TIMEOUT,
            udp_fec_k: net.udp_fec_k,
            adaptive_udp_fec: true,
            ..TunnelConfig::default()
        };
        let _warmup_guard = if established_kind == LinkPathKind::DirectIpv6 {
            let warmup_targets: Vec<SocketAddr> = final_pairs.iter().map(|(_, a)| *a).collect();
            Some(spawn_ipv6_simultaneous_open_warmup_multi(
                Arc::clone(&final_pairs[0].0),
                warmup_targets,
            ))
        } else {
            None
        };
        let transport: Arc<dyn TunnelTransport> = if final_pairs.len() > 1 {
            match UdpTransport::new(final_pairs) {
                Ok(t) => Arc::new(t),
                Err(e) => {
                    warn!(peer = %from_device_id, error = %e, "Failed to build multi-pair UdpTransport");
                    return;
                }
            }
        } else {
            let (sock, peer) = final_pairs
                .into_iter()
                .next()
                .expect("non-empty final_pairs");
            Arc::new(UdpTransport::single(sock, peer))
        };

        let result = if is_answer {
            TunnelSession::connect_initiator(transport, tcfg).await
        } else {
            TunnelSession::accept_responder(transport, tcfg).await
        };
        drop(_warmup_guard);

        match result {
            Ok((session, events_rx)) => {
                self.register_session(
                    from_device_id.to_string(),
                    session,
                    events_rx,
                    established_kind,
                    final_peer.to_string(),
                )
                .await;
            }
            Err(e) => {
                self.set_peer_phase(
                    from_device_id,
                    "failed",
                    established_kind,
                    final_peer.to_string(),
                    format!("handshake failed: {e}"),
                    false,
                )
                .await;
                if established_kind == LinkPathKind::DirectIpv6 {
                    let both_symmetric =
                        is_symmetric_nat(local_nat_code) && is_symmetric_nat(remote_nat_code);
                    let cooldown = record_ipv6_failure(
                        &self.ipv6_failed_until,
                        &self.ipv6_failure_counts,
                        from_device_id,
                        both_symmetric,
                    )
                    .await;
                    warn!(
                        peer = %from_device_id,
                        cooldown_secs = cooldown.as_secs(),
                        punch_mode,
                        error = %e,
                        "Direct IPv6 punch failed; cooling down IPv6 and falling back to IPv4"
                    );
                    release_in_flight_if_matches(
                        &self.in_flight_peers,
                        from_device_id,
                        &session_id,
                    )
                    .await;
                    let ctx = self.reconcile_ctx();
                    tokio::spawn(async move {
                        let jitter_ms = 150 + (rand::random::<u64>() % 100);
                        tokio::time::sleep(Duration::from_millis(jitter_ms)).await;
                        ctx.reconcile().await;
                    });
                } else {
                    mark_discovered_cache_stale(&self.discovered_cache).await;
                    self.warm_pool.trigger_refill();
                    let dual_sym_cooldown = if matches!(punch_mode, 6 | 7 | 8 | 9) {
                        record_dual_sym_failure(
                            &self.dual_sym_failed_until,
                            &self.dual_sym_failure_counts,
                            from_device_id,
                        )
                        .await
                    } else {
                        None
                    };
                    warn!(
                        peer = %from_device_id,
                        punch_mode,
                        backoff_secs = dual_sym_cooldown.map(|d| d.as_secs()).unwrap_or(0),
                        error = %e,
                        "Direct P2P punch failed"
                    );
                }
            }
        }
    }

    async fn set_peer_phase(
        &self,
        peer_id: &str,
        state: &str,
        path_kind: LinkPathKind,
        peer_endpoint: impl Into<String>,
        phase_detail: impl AsRef<str>,
        increment_attempt: bool,
    ) {
        update_peer_phase(
            &self.peer_phases,
            &self.link_report_notify,
            peer_id,
            state,
            path_kind,
            peer_endpoint.into(),
            phase_detail.as_ref().to_string(),
            increment_attempt,
        )
        .await;
    }

    /// Collect live `LinkStatus` entries for every active alive peer session as well
    /// as in-progress or recently-failed (`<= 15s`) punch phases, evicting closed sessions first.
    pub async fn link_statuses(&self) -> Vec<LinkStatus> {
        self.evict_dead_sessions().await;
        let entries: Vec<Arc<PeerSessionEntry>> = self
            .sessions
            .read()
            .await
            .values()
            .filter(|e| e.is_alive())
            .cloned()
            .collect();
        let now = now_unix();
        let mut links = Vec::with_capacity(entries.len());
        let mut connected_peers = std::collections::HashSet::with_capacity(entries.len());
        let mut active_v6_peers = std::collections::HashSet::new();
        let mut degraded_v6_peers: Vec<(String, u64)> = Vec::new();
        let peers_with_ipv4: std::collections::HashSet<String> = self
            .known_peers
            .read()
            .await
            .iter()
            .filter(|(_, p)| p.online && !p.ipv4_candidates.is_empty())
            .map(|(id, _)| id.clone())
            .collect();
        let local_nat_label = self
            .discovered_cache
            .read()
            .await
            .as_ref()
            .map(|c| c.nat_type.clone())
            .unwrap_or_else(|| "unknown".to_string());
        for entry in entries {
            let stats = entry.session.stats().await;
            if !stats.established || entry.session.is_closed() {
                continue;
            }
            let total_tx = stats.tx_packets.max(1) as f64;
            let tcp_loss_pct = (stats.retransmits as f64 / total_tx * 100.0).clamp(0.0, 100.0);
            let loss_pct = tcp_loss_pct.max(stats.udp_loss_pct).clamp(0.0, 100.0);
            let rtt_ms = stats.rtt_ms.unwrap_or(0.0);
            if entry.path_kind == LinkPathKind::DirectIpv6 {
                active_v6_peers.insert(entry.peer_device_id.clone());
                let peer_nat_label = {
                    let from_known = self
                        .known_peers
                        .read()
                        .await
                        .get(&entry.peer_device_id)
                        .map(|p| p.nat_type.clone());
                    match from_known {
                        Some(n)
                            if !n.trim().is_empty()
                                && !n.trim().eq_ignore_ascii_case("unknown") =>
                        {
                            n
                        }
                        _ => self
                            .known_peer_nats
                            .read()
                            .await
                            .get(&entry.peer_device_id)
                            .cloned()
                            .unwrap_or_else(|| "unknown".to_string()),
                    }
                };
                let both_symmetric = is_symmetric_nat(discovery::parse_nat_type(&local_nat_label))
                    && is_symmetric_nat(discovery::parse_nat_type(&peer_nat_label));
                let age_secs = now.saturating_sub(entry.established_at_unix);
                let severe =
                    loss_pct >= IPV6_DEGRADATION_LOSS_PCT || rtt_ms >= IPV6_DEGRADATION_RTT_MS;
                let mut tracker = self.ipv6_degraded_samples.write().await;
                let prev = tracker
                    .get(&entry.peer_device_id)
                    .filter(|(gen, _)| *gen == entry.session_gen)
                    .map(|(_, count)| *count)
                    .unwrap_or(0);
                let count =
                    if !both_symmetric && severe && peers_with_ipv4.contains(&entry.peer_device_id)
                    {
                        let next = prev.saturating_add(1);
                        tracker.insert(entry.peer_device_id.clone(), (entry.session_gen, next));
                        next
                    } else {
                        tracker.remove(&entry.peer_device_id);
                        0
                    };
                let should_fallback = should_fallback_ipv6_degraded(
                    age_secs,
                    loss_pct,
                    rtt_ms,
                    count,
                    &local_nat_label,
                    &peer_nat_label,
                );
                if should_fallback {
                    tracker.remove(&entry.peer_device_id);
                }
                drop(tracker);
                if should_fallback {
                    degraded_v6_peers.push((entry.peer_device_id.clone(), entry.session_gen));
                    continue;
                }
            }
            connected_peers.insert(entry.peer_device_id.clone());
            links.push(LinkStatus {
                from_device_id: self.config.device_id.clone(),
                to_device_id: entry.peer_device_id.clone(),
                state: "connected".to_string(),
                path_kind: entry.path_kind,
                peer_endpoint: entry.peer_endpoint.clone(),
                rtt_ms,
                loss_pct,
                tx_bytes: stats.tx_bytes,
                rx_bytes: stats.rx_bytes,
                retransmits: stats.retransmits,
                udp_fec_sent: stats.udp_fec_sent,
                udp_fec_recovered: stats.udp_fec_recovered,
                updated_at_unix: now,
                phase_detail: entry.phase_detail.clone(),
                attempt_count: entry.attempt_count,
            });
        }
        {
            let mut tracker = self.ipv6_degraded_samples.write().await;
            tracker.retain(|peer, _| active_v6_peers.contains(peer));
        }

        for (peer_id, session_gen) in degraded_v6_peers {
            let removed = {
                let mut sessions = self.sessions.write().await;
                if sessions.get(&peer_id).is_some_and(|entry| {
                    entry.session_gen == session_gen && entry.path_kind == LinkPathKind::DirectIpv6
                }) {
                    sessions.remove(&peer_id)
                } else {
                    None
                }
            };
            let Some(entry) = removed else {
                continue;
            };
            info!(
                peer = %peer_id,
                session_gen,
                "Degraded DirectIpv6 session detected; cooling down IPv6 and switching back to IPv4"
            );
            let both_symmetric = is_pair_both_symmetric(
                &self.discovered_cache,
                &self.known_peers,
                &self.known_peer_nats,
                &peer_id,
            )
            .await;
            let _ = record_ipv6_failure(
                &self.ipv6_failed_until,
                &self.ipv6_failure_counts,
                &peer_id,
                both_symmetric,
            )
            .await;
            entry.abort_tasks();
            entry.session.close().await;
            self.peer_phases.write().await.remove(&peer_id);
            self.in_flight_peers.write().await.remove(&peer_id);
            let ctx = self.reconcile_ctx();
            tokio::spawn(async move {
                ctx.reconcile().await;
            });
            self.link_report_notify.notify_one();
        }

        {
            let mut phases = self.peer_phases.write().await;
            phases.retain(|_, p| {
                !(p.state == "failed" && p.updated_instant.elapsed() >= FAILED_PHASE_TTL)
            });
            for (peer_id, phase) in phases.iter() {
                if connected_peers.contains(peer_id) || phase.state == "connected" {
                    continue;
                }
                links.push(LinkStatus {
                    from_device_id: self.config.device_id.clone(),
                    to_device_id: peer_id.clone(),
                    state: phase.state.clone(),
                    path_kind: phase.path_kind,
                    peer_endpoint: phase.peer_endpoint.clone(),
                    rtt_ms: 0.0,
                    loss_pct: 0.0,
                    tx_bytes: 0,
                    rx_bytes: 0,
                    retransmits: 0,
                    udp_fec_sent: 0,
                    udp_fec_recovered: 0,
                    updated_at_unix: phase.updated_at_unix,
                    phase_detail: phase.phase_detail.clone(),
                    attempt_count: phase.attempt_count,
                });
            }
        }

        links.sort_by(|a, b| a.to_device_id.cmp(&b.to_device_id));
        links
    }

    /// Close all active peer sessions and abort background tasks.
    pub async fn shutdown(&self) {
        self.warm_pool.stop();
        if let Some(active_tun) = self.tun_handle.write().await.take() {
            active_tun.shutdown();
        }
        *self.tun_active.write().await = false;
        self.pending_offers.write().await.clear();
        self.in_flight_peers.write().await.clear();
        self.ipv6_failed_until.write().await.clear();
        self.ipv6_failure_counts.write().await.clear();
        self.dual_sym_failed_until.write().await.clear();
        self.dual_sym_failure_counts.write().await.clear();
        self.peer_phases.write().await.clear();
        self.ipv6_degraded_samples.write().await.clear();
        self.pending_client_ports.write().await.clear();

        {
            let mut host_udp = self.host_udp_sockets.write().await;
            for (_, entry) in host_udp.drain() {
                entry.rx_task.abort();
            }
        }

        let mut forwarders = self.guest_forwarders.write().await;
        for (_, fwd) in forwarders.drain() {
            fwd.task.abort();
        }
        drop(forwarders);
        self.guest_udp_clients.write().await.clear();

        let old_sessions: Vec<Arc<PeerSessionEntry>> = {
            let mut sessions = self.sessions.write().await;
            sessions.drain().map(|(_, entry)| entry).collect()
        };
        for entry in old_sessions {
            entry.abort_tasks();
            entry.session.close().await;
        }
    }

    fn spawn_event_loop(
        &self,
        peer_device_id: String,
        session: Arc<TunnelSession>,
        session_gen: u64,
        mut events_rx: mpsc::Receiver<IncomingStreamEvent>,
    ) -> JoinHandle<()> {
        let fs_policy = self.config.fs_policy();
        let power_policy = self.config.power_policy();
        let power_executor = Arc::clone(&self.power_executor);
        let sessions = Arc::clone(&self.sessions);
        let host_rule_map = Arc::clone(&self.host_rule_map);
        let host_udp_sockets = Arc::clone(&self.host_udp_sockets);
        let pending_client_ports = Arc::clone(&self.pending_client_ports);
        let guest_udp_clients = Arc::clone(&self.guest_udp_clients);
        let tun_handle = Arc::clone(&self.tun_handle);
        let ipv6_failed_until = Arc::clone(&self.ipv6_failed_until);
        let ipv6_failure_counts = Arc::clone(&self.ipv6_failure_counts);
        let peer_phases = Arc::clone(&self.peer_phases);
        let link_report_notify = Arc::clone(&self.link_report_notify);
        let reconcile_ctx = self.reconcile_ctx();

        tokio::spawn(async move {
            while let Some(ev) = events_rx.recv().await {
                match ev {
                    IncomingStreamEvent::TcpOpen {
                        stream_id,
                        rule_idx,
                        stream,
                    } => {
                        if rule_idx == CONTROL_RPC_RULE_IDX {
                            let fs = fs_policy.clone();
                            let pw = power_policy.clone();
                            let exec = Arc::clone(&power_executor);
                            let peer = peer_device_id.clone();
                            tokio::spawn(async move {
                                if let Err(e) = handle_rpc_stream(stream, fs, pw, exec).await {
                                    debug!(peer = %peer, stream_id, error = %e, "RPC stream ended");
                                }
                            });
                        } else {
                            let rule_opt = host_rule_map.read().await.get(&rule_idx).cloned();
                            if let Some(rule) = rule_opt {
                                let target = rule.target_addr.clone();
                                tokio::spawn(async move {
                                    if let Err(e) = proxy_tunnel_to_tcp(stream, &target).await {
                                        debug!(target = %target, rule_idx, error = %e, "TCP forward closed");
                                    }
                                });
                            } else {
                                debug!(peer = %peer_device_id, stream_id, rule_idx, "No host rule for incoming TCP stream");
                            }
                        }
                    }
                    IncomingStreamEvent::UdpData { channel_id, data } => {
                        if channel_id == TUN_CHANNEL_ID {
                            let dev_opt = tun_handle
                                .read()
                                .await
                                .as_ref()
                                .map(|h| Arc::clone(&h.device));
                            if let Some(dev) = dev_opt {
                                if let Err(e) = dev.write_packet(&data).await {
                                    debug!(peer = %peer_device_id, len = data.len(), error = %e, "Failed to write incoming TUN overlay packet");
                                }
                            }
                        } else if channel_id == UDP_CLIENT_PORT_NOTIFY_CHANNEL {
                            if data.len() >= 4 {
                                let target_channel = u16::from_be_bytes([data[0], data[1]]);
                                let client_port = u16::from_be_bytes([data[2], data[3]]);
                                let sock_key = (peer_device_id.clone(), target_channel);
                                pending_client_ports
                                    .write()
                                    .await
                                    .insert(sock_key.clone(), client_port);
                                let mut guard = host_udp_sockets.write().await;
                                if let Some(entry) = guard.get(&sock_key) {
                                    if entry.last_client_port.is_some_and(|p| p != client_port) {
                                        if let Some(removed) = guard.remove(&sock_key) {
                                            removed.rx_task.abort();
                                            debug!(
                                                channel_id = target_channel,
                                                old_port = ?removed.last_client_port,
                                                new_port = client_port,
                                                "Guest opened new ephemeral UDP port; rotating host UDP socket"
                                            );
                                        }
                                    }
                                }
                            }
                        } else if let Some(rule) =
                            host_rule_map.read().await.get(&channel_id).cloned()
                        {
                            if rule.proto == MappingProto::Udp {
                                let target = rule.target_addr.clone();
                                let sock_key = (peer_device_id.clone(), channel_id);
                                let pending_port =
                                    pending_client_ports.write().await.remove(&sock_key);
                                let sock_opt = {
                                    let mut guard = host_udp_sockets.write().await;
                                    let needs_rebind = match guard.get_mut(&sock_key) {
                                        Some(entry) => {
                                            let port_changed = pending_port.is_some_and(|np| {
                                                entry.last_client_port.is_some_and(|old| old != np)
                                            });
                                            if entry.target != target
                                                || entry.last_activity.elapsed()
                                                    >= HOST_UDP_IDLE_REBIND
                                                || port_changed
                                            {
                                                true
                                            } else {
                                                entry.last_activity = Instant::now();
                                                if entry.last_client_port.is_none() {
                                                    entry.last_client_port = pending_port;
                                                }
                                                false
                                            }
                                        }
                                        None => false,
                                    };
                                    if needs_rebind {
                                        if let Some(old) = guard.remove(&sock_key) {
                                            old.rx_task.abort();
                                        }
                                        None
                                    } else {
                                        guard.get(&sock_key).map(|e| Arc::clone(&e.socket))
                                    }
                                };
                                let sock = match sock_opt {
                                    Some(s) => Some(s),
                                    None => {
                                        let bind: SocketAddr = if target.starts_with('[') {
                                            "[::]:0".parse().expect("valid ipv6")
                                        } else {
                                            "0.0.0.0:0".parse().expect("valid ipv4")
                                        };
                                        match bind_udp_socket(bind).await {
                                            Ok(s) => {
                                                p2p_tunnel::tune_udp_socket_buffers(&s);
                                                let s = Arc::new(s);
                                                let rx_sock = Arc::clone(&s);
                                                let rx_sessions = Arc::clone(&sessions);
                                                let rx_peer_id = peer_device_id.clone();
                                                let rx_task = tokio::spawn(async move {
                                                    let mut buf = vec![0u8; 65_535];
                                                    loop {
                                                        match rx_sock.recv_from(&mut buf).await {
                                                            Ok((n, _)) => {
                                                                let current_sess = {
                                                                    let guard =
                                                                        rx_sessions.read().await;
                                                                    guard
                                                                        .get(&rx_peer_id)
                                                                        .filter(|e| e.is_alive())
                                                                        .map(|e| {
                                                                            Arc::clone(&e.session)
                                                                        })
                                                                };
                                                                let Some(sess) = current_sess
                                                                else {
                                                                    continue;
                                                                };
                                                                if sess
                                                                    .send_udp(channel_id, &buf[..n])
                                                                    .await
                                                                    .is_err()
                                                                {
                                                                    continue;
                                                                }
                                                            }
                                                            Err(e)
                                                                if is_transient_udp_error(&e) =>
                                                            {
                                                                debug!(channel_id, error = %e, "Ignoring transient host UDP recv error");
                                                                continue;
                                                            }
                                                            Err(e) => {
                                                                debug!(channel_id, error = %e, "Host UDP recv loop ended");
                                                                break;
                                                            }
                                                        }
                                                    }
                                                });
                                                if let Some(old_entry) =
                                                    host_udp_sockets.write().await.insert(
                                                        sock_key,
                                                        HostUdpSocketEntry {
                                                            target: target.clone(),
                                                            socket: Arc::clone(&s),
                                                            rx_task,
                                                            last_activity: Instant::now(),
                                                            last_client_port: pending_port,
                                                        },
                                                    )
                                                {
                                                    old_entry.rx_task.abort();
                                                }
                                                Some(s)
                                            }
                                            Err(e) => {
                                                warn!(channel_id, error = %e, "Failed to bind host UDP forward socket");
                                                None
                                            }
                                        }
                                    }
                                };
                                if let Some(s) = sock {
                                    if let Err(e) = s.send_to(&data, &target).await {
                                        if !is_transient_udp_error(&e) {
                                            debug!(peer = %peer_device_id, channel_id, target = %target, error = %e, "Host UDP forward send failed");
                                        }
                                    }
                                }
                            }
                        } else if let Some((sock, Some(client_addr))) =
                            guest_udp_clients.read().await.get(&channel_id).cloned()
                        {
                            if let Err(e) = sock.send_to(&data, client_addr).await {
                                if !is_transient_udp_error(&e) {
                                    debug!(peer = %peer_device_id, channel_id, client = %client_addr, error = %e, "Guest UDP reply send failed");
                                }
                            }
                        } else {
                            debug!(peer = %peer_device_id, channel_id, len = data.len(), "Received UDP datagram with no matching rule/client");
                        }
                    }
                }
            }
            debug!(peer = %peer_device_id, session_gen, "Peer event loop terminated");
            // Self-evict only if this exact session instance is still registered.
            let removed = {
                let mut guard = sessions.write().await;
                if guard.get(&peer_device_id).is_some_and(|e| {
                    e.session_gen == session_gen && Arc::ptr_eq(&e.session, &session)
                }) {
                    guard.remove(&peer_device_id)
                } else {
                    None
                }
            };
            if let Some(entry) = removed {
                reconcile_ctx.warm_pool.set_all_peers_connected(false);
                peer_phases.write().await.remove(&peer_device_id);
                if entry.path_kind == LinkPathKind::DirectIpv6 {
                    let stats = entry.session.stats().await;
                    let uptime = entry.established_at.elapsed();
                    if should_blacklist_ipv6_on_session_close(
                        stats.established,
                        stats.rx_packets,
                        uptime,
                    ) {
                        let both_symmetric = is_pair_both_symmetric(
                            &reconcile_ctx.discovered_cache,
                            &reconcile_ctx.known_peers,
                            &reconcile_ctx.known_peer_nats,
                            &peer_device_id,
                        )
                        .await;
                        let _ = record_ipv6_failure(
                            &ipv6_failed_until,
                            &ipv6_failure_counts,
                            &peer_device_id,
                            both_symmetric,
                        )
                        .await;
                    } else {
                        debug!(
                            peer = %peer_device_id,
                            session_gen,
                            rx_packets = stats.rx_packets,
                            uptime_secs = uptime.as_secs(),
                            "Established DirectIpv6 session closed (roam/network drop); skipping IPv6 cooldown blacklist"
                        );
                    }
                    link_report_notify.notify_one();
                    let ctx = reconcile_ctx.clone();
                    tokio::spawn(async move {
                        let jitter_ms = 150 + (rand::random::<u64>() % 100);
                        tokio::time::sleep(Duration::from_millis(jitter_ms)).await;
                        ctx.reconcile().await;
                    });
                } else {
                    link_report_notify.notify_one();
                }
            }
        })
    }

    async fn reconcile_guest_forwarders(&self, config: &NetworkConfig) {
        let rule_indices = assign_rule_indices(&config.port_mappings);
        let hosted_ports: Vec<(MappingProto, u16)> = {
            let host_map = self.host_rule_map.read().await;
            host_map
                .values()
                .filter(|r| r.enabled && r.target_device_id == self.config.device_id)
                .filter_map(|r| extract_port(&r.target_addr).map(|p| (r.proto, p)))
                .collect()
        };
        let mut desired: HashMap<String, (u16, PortMappingRule)> = HashMap::new();
        for rule in &config.port_mappings {
            if rule.enabled && rule.source_device_id == self.config.device_id {
                let listen_port = extract_port(&rule.listen_addr);
                if let Some(port) = listen_port {
                    if hosted_ports.contains(&(rule.proto, port)) {
                        warn!(
                            rule_id = %rule.id,
                            proto = ?rule.proto,
                            listen = %rule.listen_addr,
                            port,
                            "Skipping guest forwarder that conflicts with local hosted target port"
                        );
                        continue;
                    }
                }
                if let Some(&rule_idx) = rule_indices.get(&rule.id) {
                    desired.insert(rule.id.clone(), (rule_idx, rule.clone()));
                }
            }
        }

        // Snapshot alive sessions first so we can detect superseded sessions or finished tasks.
        let sessions_snapshot: HashMap<String, Arc<PeerSessionEntry>> = {
            let guard = self.sessions.read().await;
            guard
                .iter()
                .filter(|(_, e)| e.is_alive())
                .map(|(k, v)| (k.clone(), Arc::clone(v)))
                .collect()
        };

        let mut active = self.guest_forwarders.write().await;

        // Only remove stale, changed, or finished forwarders.
        // NEVER tear down an active forwarder just because session_gen rotated or the peer is roaming.
        let to_remove: Vec<String> = active
            .iter()
            .filter(|(id, fwd)| {
                let Some((idx, rule)) = desired.get(*id) else {
                    return true;
                };
                if *idx != fwd.rule_idx || rule != &fwd.rule {
                    return true;
                }
                fwd.task.is_finished()
            })
            .map(|(id, _)| id.clone())
            .collect();

        for id in to_remove {
            if let Some(fwd) = active.remove(&id) {
                fwd.task.abort();
                let _ = tokio::time::timeout(FORWARDER_STOP_TIMEOUT, fwd.task).await;
                self.guest_udp_clients.write().await.remove(&fwd.rule_idx);
                info!(rule_id = %id, old_gen = fwd.session_gen, "Stopped guest port forwarder");
            }
        }

        // Refresh metadata (session_gen/session) on preserved active forwarders when a newer
        // alive session is registered without restarting the listener socket.
        for (id, fwd) in active.iter_mut() {
            if let Some((_, rule)) = desired.get(id) {
                if let Some(peer_entry) = sessions_snapshot.get(&rule.target_device_id) {
                    if fwd.session_gen != peer_entry.session_gen
                        || !Arc::ptr_eq(&fwd.session, &peer_entry.session)
                    {
                        fwd.session_gen = peer_entry.session_gen;
                        fwd.session = Arc::clone(&peer_entry.session);
                    }
                }
            }
        }

        // Prune stale failed-bind suppressions whose rule changed/disappeared or session rotated.
        {
            let mut failed_binds = self.failed_forwarder_binds.write().await;
            failed_binds.retain(|key, _| match desired.get(&key.rule_id) {
                Some((_, rule)) => {
                    rule.proto == key.proto
                        && rule.listen_addr == key.listen_addr
                        && rule.target_addr == key.target_addr
                        && rule.target_device_id == key.target_device_id
                        && sessions_snapshot
                            .get(&rule.target_device_id)
                            .is_some_and(|e| e.session_gen == key.session_gen)
                }
                None => false,
            });
        }

        // Start newly added or re-bound rules if the target peer session is connected & alive.
        for (id, (rule_idx, rule)) in desired {
            if active.contains_key(&id) {
                continue;
            }
            let Some(peer_entry) = sessions_snapshot.get(&rule.target_device_id) else {
                continue;
            };
            let session_gen = peer_entry.session_gen;
            let fail_key = FailedForwarderKey {
                rule_id: id.clone(),
                proto: rule.proto,
                listen_addr: rule.listen_addr.clone(),
                target_addr: rule.target_addr.clone(),
                target_device_id: rule.target_device_id.clone(),
                session_gen,
            };
            if self
                .failed_forwarder_binds
                .read()
                .await
                .contains_key(&fail_key)
            {
                debug!(
                    rule_id = %id,
                    session_gen,
                    listen = %rule.listen_addr,
                    "Skipping guest forwarder after previous bind conflict for same rule/session"
                );
                continue;
            }
            let rule_clone = rule.clone();
            let failed_binds_ref = Arc::clone(&self.failed_forwarder_binds);
            let sessions_ref = Arc::clone(&self.sessions);
            let target_device_id = rule.target_device_id.clone();
            let task = match rule.proto {
                MappingProto::Tcp => tokio::spawn(async move {
                    if let Err(e) = run_guest_tcp_listener(
                        sessions_ref,
                        target_device_id,
                        rule_idx,
                        &rule_clone.listen_addr,
                    )
                    .await
                    {
                        if is_bind_conflict_error(&e) {
                            failed_binds_ref
                                .write()
                                .await
                                .insert(fail_key, e.to_string());
                        }
                        warn!(rule_id = %rule_clone.id, listen = %rule_clone.listen_addr, error = %e, "Guest TCP forwarder failed");
                    }
                }),
                MappingProto::Udp => {
                    let udp_clients = Arc::clone(&self.guest_udp_clients);
                    tokio::spawn(async move {
                        if let Err(e) = run_guest_udp_listener(
                            sessions_ref,
                            target_device_id,
                            rule_idx,
                            &rule_clone.listen_addr,
                            udp_clients,
                        )
                        .await
                        {
                            if is_bind_conflict_error(&e) {
                                failed_binds_ref
                                    .write()
                                    .await
                                    .insert(fail_key, e.to_string());
                            }
                            warn!(rule_id = %rule_clone.id, listen = %rule_clone.listen_addr, error = %e, "Guest UDP forwarder failed");
                        }
                    })
                }
            };
            info!(rule_id = %id, session_gen, listen = %rule.listen_addr, target = %rule.target_addr, "Started guest port forwarder");
            active.insert(
                id,
                ActiveForwarder {
                    rule,
                    rule_idx,
                    session_gen,
                    session: Arc::clone(&peer_entry.session),
                    task,
                },
            );
        }
    }
}

use crate::discovery::is_loopback_controller;

#[derive(Clone)]
struct ReconcileCtx {
    config: AgentConfig,
    sessions: Arc<RwLock<HashMap<String, Arc<PeerSessionEntry>>>>,
    network_config: Arc<RwLock<NetworkConfig>>,
    host_udp_sockets: HostUdpSockets,
    pending_client_ports: PendingClientPorts,
    ws_out_tx: Arc<RwLock<Option<mpsc::Sender<AgentToController>>>>,
    pending_offers: PendingOffers,
    in_flight_peers: InFlightPeers,
    ipv6_failed_until: Ipv6Cooldowns,
    ipv6_failure_counts: Ipv6FailureCounts,
    dual_sym_failed_until: DualSymCooldowns,
    dual_sym_failure_counts: DualSymFailureCounts,
    peer_phases: PeerPhases,
    link_report_notify: Arc<Notify>,
    controller_stun_addr: Arc<RwLock<Option<String>>>,
    discovered_cache: Arc<RwLock<Option<DiscoveredCandidates>>>,
    discovery_in_flight: Arc<AtomicBool>,
    warm_pool: WarmUdpPool,
    known_peer_nats: Arc<RwLock<HashMap<String, String>>>,
    known_peers: Arc<RwLock<HashMap<String, PeerEndpointInfo>>>,
    peer_reconnected_at: Arc<RwLock<HashMap<String, Instant>>>,
    last_peer_force_evict: Arc<RwLock<HashMap<String, Instant>>>,
}

impl ReconcileCtx {
    async fn reconcile(self) {
        self.reconcile_inner(false).await;
    }

    async fn prune_stale_state_with_ttl(
        &self,
        targets: &BTreeSet<String>,
        host_udp_idle_ttl: Duration,
        host_udp_disconnected_ttl: Duration,
        removed_peer_ttl: Duration,
    ) {
        let alive_peers: std::collections::HashSet<String> = {
            let guard = self.sessions.read().await;
            guard
                .iter()
                .filter(|(_, entry)| entry.is_alive())
                .map(|(id, _)| id.clone())
                .collect()
        };

        // 1. Clean up idle or orphaned host-side UDP forwarding sockets (aborting rx_tasks
        //    to free 64 KiB recv buffers + UDP FDs during 7x24 operation).
        {
            let mut host_udp = self.host_udp_sockets.write().await;
            let stale_keys: Vec<(String, u16)> = host_udp
                .iter()
                .filter(|((peer_id, _), entry)| {
                    let idle = entry.last_activity.elapsed();
                    idle >= host_udp_idle_ttl
                        || (!alive_peers.contains(peer_id) && idle >= host_udp_disconnected_ttl)
                })
                .map(|(k, _)| k.clone())
                .collect();
            for key in &stale_keys {
                if let Some(entry) = host_udp.remove(key) {
                    entry.rx_task.abort();
                }
            }
            drop(host_udp);
            if !stale_keys.is_empty() {
                let mut pending_ports = self.pending_client_ports.write().await;
                for key in &stale_keys {
                    pending_ports.remove(key);
                }
            }
        }

        // 2. Prune removed/long-offline peers no longer referenced by network_config or alive sessions.
        let now = Instant::now();
        let reconnected_snapshot: HashMap<String, Instant> =
            self.peer_reconnected_at.read().await.clone();
        let mut stale_removed_peers: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        {
            let mut known = self.known_peers.write().await;
            known.retain(|peer_id, info| {
                let keep = info.online
                    || targets.contains(peer_id)
                    || alive_peers.contains(peer_id)
                    || reconnected_snapshot
                        .get(peer_id)
                        .is_some_and(|ts| now.saturating_duration_since(*ts) < removed_peer_ttl);
                if !keep {
                    stale_removed_peers.insert(peer_id.clone());
                }
                keep
            });
        }
        let retained_known: std::collections::HashSet<String> =
            self.known_peers.read().await.keys().cloned().collect();
        let is_retained = |peer_id: &String| {
            !stale_removed_peers.contains(peer_id)
                && (retained_known.contains(peer_id)
                    || targets.contains(peer_id)
                    || alive_peers.contains(peer_id))
        };

        self.known_peer_nats
            .write()
            .await
            .retain(|peer_id, _| is_retained(peer_id));
        self.peer_reconnected_at
            .write()
            .await
            .retain(|peer_id, _| is_retained(peer_id));
        self.ipv6_failure_counts
            .write()
            .await
            .retain(|peer_id, _| is_retained(peer_id));
        self.dual_sym_failure_counts
            .write()
            .await
            .retain(|peer_id, _| is_retained(peer_id));
        self.last_peer_force_evict
            .write()
            .await
            .retain(|peer_id, _| is_retained(peer_id));
    }

    async fn reconcile_inner(self, force_repunch: bool) {
        let _ = evict_dead_sessions_inner(&self).await;

        let net = self.network_config.read().await.clone();

        let mut targets: BTreeSet<String> = BTreeSet::new();
        for member in &net.members {
            let id = member.device_id.trim();
            if !id.is_empty() && id != self.config.device_id {
                targets.insert(id.to_string());
            }
        }
        for rule in &net.port_mappings {
            if !rule.enabled {
                continue;
            }
            for id in [&rule.source_device_id, &rule.target_device_id] {
                let id = id.trim();
                if !id.is_empty() && id != self.config.device_id {
                    targets.insert(id.to_string());
                }
            }
        }

        // Periodic 7x24 memory/FD cleanup runs even if WS is temporarily offline.
        self.prune_stale_state_with_ttl(
            &targets,
            HOST_UDP_IDLE_PRUNE,
            HOST_UDP_DISCONNECTED_PRUNE,
            STALE_REMOVED_PEER_TTL,
        )
        .await;

        // Update warm-pool idle hint: skip periodic background STUN keepalives
        // once all known online target peers already have live P2P sessions.
        {
            let sessions_guard = self.sessions.read().await;
            let known_guard = self.known_peers.read().await;
            let all_online_connected = !targets.is_empty()
                && targets.iter().all(|peer_id| {
                    known_guard.get(peer_id).is_some_and(|info| !info.online)
                        || sessions_guard.get(peer_id).is_some_and(|e| e.is_alive())
                });
            self.warm_pool.set_all_peers_connected(all_online_connected);
        }

        let Some(tx) = self.ws_out_tx.read().await.clone() else {
            return;
        };

        // Prune stale in-flight entries, expired/unanswered pending offers, and expired IPv6 cooldowns.
        // Strictly drop `pending_offers` before acquiring `in_flight_peers` (no nested locks).
        let timed_out_sessions = {
            let mut pending = self.pending_offers.write().await;
            let mut timed_out_sessions = BTreeSet::new();
            pending.retain(|sid, entry| {
                let elapsed = entry.created_at.elapsed();
                if elapsed >= PENDING_OFFER_ANSWER_TIMEOUT {
                    timed_out_sessions.insert(sid.clone());
                    false
                } else {
                    elapsed < PENDING_OFFER_TTL
                }
            });
            timed_out_sessions
        };
        {
            let mut in_flight = self.in_flight_peers.write().await;
            in_flight.retain(|_, meta| {
                meta.started_at.elapsed() < IN_FLIGHT_TTL
                    && !timed_out_sessions.contains(&meta.session_id)
            });
        }
        {
            let now = Instant::now();
            self.ipv6_failed_until
                .write()
                .await
                .retain(|_, until| *until > now);
            self.dual_sym_failed_until
                .write()
                .await
                .retain(|_, until| *until > now);
        }

        let loopback = is_loopback_controller(&self.config.controller_url);
        let prefer_ipv6 = net.transport_pref == TransportPreference::Ipv6First;
        let ipv6_disabled = self.config.disable_ipv6_discovery
            || net.transport_pref == TransportPreference::Ipv4Only;
        let global_v6 = if !loopback && prefer_ipv6 && !ipv6_disabled {
            tokio::task::spawn_blocking(discovery::discover_global_ipv6)
                .await
                .ok()
                .flatten()
        } else {
            None
        };

        let local_nat_label = self
            .discovered_cache
            .read()
            .await
            .as_ref()
            .map(|c| c.nat_type.clone())
            .unwrap_or_else(|| "unknown".to_string());

        let mut offer_tasks = Vec::new();
        for peer_id in targets {
            let peer_offline = {
                let known = self.known_peers.read().await;
                known.get(&peer_id).is_some_and(|info| !info.online)
            };
            if peer_offline {
                let removed_discovering = {
                    let mut phases = self.peer_phases.write().await;
                    let stale = phases
                        .get(&peer_id)
                        .is_some_and(|phase| phase.state == "discovering");
                    if stale {
                        phases.remove(&peer_id);
                    }
                    stale
                };
                if removed_discovering {
                    self.link_report_notify.notify_one();
                }
                debug!(peer = %peer_id, "Skipping reconcile for offline known peer");
                continue;
            }
            // Smart NAT-aware initiator selection: Symmetric ALWAYS initiates to Cone;
            // equal or unknown NAT falls back deterministically to `local_id < peer_id`.
            let peer_nat_label = resolve_reconcile_peer_nat_label(
                &peer_id,
                &self.known_peers,
                &self.known_peer_nats,
            )
            .await;
            if !force_repunch
                && !should_initiate_punch(
                    &self.config.device_id,
                    &local_nat_label,
                    &peer_id,
                    &peer_nat_label,
                )
            {
                continue;
            }
            // Never tear down or re-punch an already alive session (even when IPv6 cooldown expires).
            if self
                .sessions
                .read()
                .await
                .get(&peer_id)
                .is_some_and(|e| e.is_alive())
            {
                continue;
            }
            if is_dual_sym_in_cooldown(&self.dual_sym_failed_until, &peer_id).await {
                debug!(peer = %peer_id, "Dual-symmetric backoff active; deferring PunchOffer");
                continue;
            }
            let mut rand_bytes = [0u8; 4];
            rand::thread_rng().fill_bytes(&mut rand_bytes);
            let session_id = format!(
                "{}-{}-{}",
                self.config.device_id,
                peer_id,
                hex::encode(rand_bytes)
            );
            {
                let mut in_flight = self.in_flight_peers.write().await;
                if in_flight.contains_key(&peer_id) {
                    continue;
                }
                in_flight.insert(
                    peer_id.clone(),
                    InFlightPunchMeta::outbound(session_id.clone(), Instant::now()),
                );
            }

            let peer_v6 = if is_ipv6_in_cooldown(&self.ipv6_failed_until, &peer_id).await {
                debug!(peer = %peer_id, "IPv6 cooldown active; offering IPv4 candidates only");
                None
            } else if known_peer_online_without_ipv6(&self.known_peers, &peer_id).await {
                debug!(
                    peer = %peer_id,
                    "Known online peer has no IPv6 candidates; skipping IPv6 socket bind/probe"
                );
                None
            } else {
                global_v6
            };

            let phase_detail = if peer_v6.is_some() {
                "resolving local STUN & IPv6 candidates"
            } else {
                "resolving local STUN & IPv4 candidates"
            };
            update_peer_phase(
                &self.peer_phases,
                &self.link_report_notify,
                &peer_id,
                "discovering",
                LinkPathKind::Unknown,
                String::new(),
                phase_detail.to_string(),
                true,
            )
            .await;

            let ctx = self.clone();
            let tx = tx.clone();
            offer_tasks.push(tokio::spawn(async move {
                let known_peer_nat = ctx.known_peer_nats.read().await.get(&peer_id).cloned();
                let offer_res = ctx
                    .prepare_offer(&peer_id, loopback, peer_v6, known_peer_nat.as_deref())
                    .await;
                let Some((pending_offer, candidates, ipv6_candidates, nat_type, port_step)) =
                    offer_res
                else {
                    update_peer_phase(
                        &ctx.peer_phases,
                        &ctx.link_report_notify,
                        &peer_id,
                        "failed",
                        LinkPathKind::Unknown,
                        String::new(),
                        "failed to prepare local offer candidates".to_string(),
                        false,
                    )
                    .await;
                    release_in_flight_if_matches(&ctx.in_flight_peers, &peer_id, &session_id).await;
                    return;
                };

                ctx.pending_offers
                    .write()
                    .await
                    .insert(session_id.clone(), pending_offer);

                info!(
                    peer = %peer_id,
                    session_id = %session_id,
                    v4 = ?candidates,
                    v6 = ?ipv6_candidates,
                    %nat_type,
                    port_step,
                    "Sending automatic PunchOffer"
                );

                let msg = AgentToController::PunchOffer {
                    to_device_id: peer_id.clone(),
                    session_id: session_id.clone(),
                    psk_hint: ctx.config.psk_hint(),
                    candidates,
                    ipv6_candidates,
                    nat_type,
                    port_step,
                    force_repunch,
                };
                if tx.send(msg).await.is_err() {
                    ctx.pending_offers.write().await.remove(&session_id);
                    release_in_flight_if_matches(&ctx.in_flight_peers, &peer_id, &session_id).await;
                }
            }));
        }
        let _ = futures_util::future::join_all(offer_tasks).await;
    }

    async fn prepare_offer(
        &self,
        peer_id: &str,
        loopback: bool,
        global_v6: Option<std::net::Ipv6Addr>,
        remote_nat_label: Option<&str>,
    ) -> Option<(PendingOffer, Vec<String>, Vec<String>, String, i32)> {
        if loopback {
            let sock = match UdpSocket::bind("127.0.0.1:0").await {
                Ok(s) => {
                    p2p_tunnel::tune_udp_socket_buffers(&s);
                    Arc::new(s)
                }
                Err(e) => {
                    warn!(peer = %peer_id, error = %e, "Failed to bind loopback offer socket");
                    return None;
                }
            };
            let local = sock.local_addr().ok()?;
            return Some((
                PendingOffer {
                    created_at: Instant::now(),
                    v6: None,
                    v4_sockets: vec![sock],
                    v4_advertised: vec![local],
                    lan_socket: None,
                },
                vec![local.to_string()],
                Vec::new(),
                "cone".to_string(),
                1,
            ));
        }

        let mut v6_sock = None;
        let mut ipv6_candidates = Vec::new();
        let peer_known_without_ipv6 =
            known_peer_online_without_ipv6(&self.known_peers, peer_id).await;
        let controller_stun = self.controller_stun_addr.read().await.clone();
        let extra_v6_addrs = if global_v6.is_some() && !peer_known_without_ipv6 {
            tokio::task::spawn_blocking(|| {
                discovery::discover_global_ipv6_candidates_up_to(MAX_IPV6_CANDIDATES)
            })
            .await
            .unwrap_or_default()
        } else {
            Vec::new()
        };
        let local_v6_available =
            global_v6.is_some() && !peer_known_without_ipv6 && !extra_v6_addrs.is_empty();
        if let Some(v6) = global_v6.filter(|_| !peer_known_without_ipv6 && local_v6_available) {
            let v6_bind: SocketAddr = "[::]:0".parse().expect("valid ipv6");
            match bind_udp_socket(v6_bind).await {
                Ok(s) => {
                    p2p_tunnel::tune_udp_socket_buffers(&s);
                    if let Ok(local) = s.local_addr() {
                        let mapped_v6 = discovery::resolve_socket_public_addr_with_controller_stun(
                            &s,
                            &[],
                            controller_stun.as_deref(),
                        )
                        .await;
                        ipv6_candidates = collect_ipv6_offer_candidates(
                            mapped_v6,
                            Some(v6),
                            &extra_v6_addrs,
                            local.port(),
                            MAX_IPV6_CANDIDATES,
                        );
                        if !ipv6_candidates.is_empty() {
                            v6_sock = Some(Arc::new(s));
                        }
                    }
                }
                Err(e) => {
                    debug!(peer = %peer_id, error = %e, "IPv6 offer bind failed; continuing with IPv4");
                }
            }
        }

        let mut v4_sockets = Vec::new();
        let mut v4_advertised = Vec::new();
        let mut candidates = Vec::new();
        let mut lan_socket: Option<Arc<UdpSocket>> = None;
        let mut lan_candidates: Vec<SocketAddr> = Vec::new();
        let cached_snapshot = self.discovered_cache.read().await.clone();
        let mut nat_type = cached_snapshot
            .as_ref()
            .map(|c| c.nat_type.clone())
            .unwrap_or_else(|| "unknown".to_string());
        let mut port_step = cached_snapshot.as_ref().map(|c| c.port_step).unwrap_or(1);

        let cached_nat_label = nat_type.clone();
        let desired_sock_count =
            preferred_prebound_socket_count(&cached_nat_label, remote_nat_label);
        let warm_entries = self.warm_pool.checkout(desired_sock_count);
        let mut bound_sockets: Vec<Arc<UdpSocket>> = Vec::with_capacity(desired_sock_count);
        let mut mapped_addrs: Vec<SocketAddr> = Vec::with_capacity(desired_sock_count);
        for entry in warm_entries {
            bound_sockets.push(entry.socket);
            mapped_addrs.push(entry.mapped_addr);
        }
        let has_warm_v4 = !bound_sockets.is_empty();
        // Bind fresh IPv4 sockets and run a fast concurrent STUN probe when warm_pool is empty,
        // so cold-start offers on IPv6-capable nodes still include IPv4 WAN candidates.
        if !has_warm_v4 {
            let deficit = desired_sock_count.saturating_sub(bound_sockets.len());
            let mut fresh_sockets = Vec::with_capacity(deficit);
            for idx in 0..deficit {
                match UdpSocket::bind("0.0.0.0:0").await {
                    Ok(s) => {
                        p2p_tunnel::tune_udp_socket_buffers(&s);
                        fresh_sockets.push(Arc::new(s));
                    }
                    Err(e) => {
                        if bound_sockets.is_empty() && idx == 0 {
                            warn!(peer = %peer_id, error = %e, "Failed to bind IPv4 offer socket");
                        } else {
                            debug!(peer = %peer_id, error = %e, idx, wanted = desired_sock_count, "Additional IPv4 offer socket bind failed");
                        }
                        break;
                    }
                }
            }
            if !fresh_sockets.is_empty() {
                let mapped_list = resolve_sockets_stun_concurrent(
                    &fresh_sockets,
                    controller_stun.as_deref(),
                    Some(FAST_STUN_TIMEOUT),
                )
                .await;
                mapped_addrs.extend(mapped_list.into_iter().flatten());
                bound_sockets.extend(fresh_sockets);
            }
        }
        if let Some(local_lan_ip) = discovery::discover_local_ipv4().filter(|ip| !ip.is_loopback())
        {
            match UdpSocket::bind("0.0.0.0:0").await {
                Ok(s) => {
                    p2p_tunnel::tune_udp_socket_buffers(&s);
                    if let Ok(local) = s.local_addr() {
                        lan_candidates
                            .push(SocketAddr::new(IpAddr::V4(local_lan_ip), local.port()));
                        lan_socket = Some(Arc::new(s));
                    }
                }
                Err(e) => {
                    debug!(peer = %peer_id, error = %e, "Failed to bind independent LAN offer socket");
                }
            }
        }
        if !bound_sockets.is_empty() {
            if should_run_fallback_controller_stun(loopback, true, mapped_addrs.is_empty()) {
                if let Some(fallback_addr) =
                    fallback_controller_stun_probe(&bound_sockets[0], controller_stun.as_deref())
                        .await
                {
                    mapped_addrs.push(fallback_addr);
                }
            }
            let advertised =
                collect_advertised_ipv4_candidates_multi(&mapped_addrs, &lan_candidates);
            if !advertised.is_empty() {
                v4_sockets = bound_sockets;
                if !mapped_addrs.is_empty() {
                    let cached = peek_or_trigger_discovery(
                        &self.config,
                        &self.network_config,
                        &self.discovered_cache,
                        &self.controller_stun_addr,
                        &self.discovery_in_flight,
                        Some(&self.warm_pool),
                    )
                    .await;
                    nat_type = cached.nat_type;
                    port_step = cached.port_step;
                    v4_advertised = mapped_addrs.clone();
                } else {
                    debug!(peer = %peer_id, v4 = ?advertised, "STUN IPv4 unavailable; advertising offer LAN candidate from independent LAN socket");
                }
                candidates = advertised;
            } else {
                debug!(peer = %peer_id, "Neither STUN nor LAN IPv4 candidate available for offer sockets");
            }
        } else if !lan_candidates.is_empty() {
            candidates = collect_advertised_ipv4_candidates_multi(&mapped_addrs, &lan_candidates);
            if !candidates.is_empty() && nat_type == "unknown" {
                nat_type = "cone".to_string();
                port_step = 1;
            }
        }

        let (peer_same_lan_24, peer_want_wan) = {
            let local_lan_ip = discovery::discover_local_ipv4().filter(|ip| !ip.is_loopback());
            let peers_guard = self.known_peers.read().await;
            if let Some(info) = peers_guard.get(peer_id) {
                let peer_pub_v4 = !extract_public_ipv4_ips(&info.ipv4_candidates).is_empty();
                let peer_lan_ips: Vec<Ipv4Addr> = info
                    .ipv4_candidates
                    .iter()
                    .filter_map(|s| {
                        let ip = s
                            .parse::<SocketAddr>()
                            .ok()
                            .and_then(|a| match a.ip() {
                                IpAddr::V4(v4) => Some(v4),
                                IpAddr::V6(_) => None,
                            })
                            .or_else(|| s.parse::<Ipv4Addr>().ok())?;
                        is_lan_ipv4(IpAddr::V4(ip)).then_some(ip)
                    })
                    .collect();
                let same_24 = local_lan_ip.is_some_and(|local| {
                    peer_lan_ips.iter().any(|peer_ip| {
                        let a = local.octets();
                        let b = peer_ip.octets();
                        a[0] == b[0] && a[1] == b[1] && a[2] == b[2]
                    })
                });
                let want_wan = peer_pub_v4 || !same_24;
                (same_24, want_wan)
            } else {
                (false, true)
            }
        };
        if should_abort_wan_punch_answer(
            loopback,
            peer_want_wan,
            peer_same_lan_24,
            mapped_addrs.is_empty(),
            ipv6_candidates.is_empty(),
        ) {
            warn!(
                peer = %peer_id,
                v4 = ?candidates,
                "Aborting PunchOffer: zero public IPv4/IPv6 candidates for WAN peer"
            );
            return None;
        }

        if candidates.is_empty() && ipv6_candidates.is_empty() {
            return None;
        }

        Some((
            PendingOffer {
                created_at: Instant::now(),
                v6: v6_sock,
                v4_sockets,
                v4_advertised,
                lan_socket,
            },
            candidates,
            ipv6_candidates,
            nat_type,
            port_step,
        ))
    }
}

fn is_inconclusive_nat(label: &str) -> bool {
    let trimmed = label.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("unknown")
        || trimmed.eq_ignore_ascii_case("unclassified")
}

fn is_cache_stale(c: &DiscoveredCandidates) -> bool {
    let ttl = if is_inconclusive_nat(&c.nat_type) {
        UNKNOWN_CANDIDATE_CACHE_TTL
    } else {
        CANDIDATE_CACHE_TTL
    };
    c.is_stale(ttl)
}

async fn mark_discovered_cache_stale(cache: &Arc<RwLock<Option<DiscoveredCandidates>>>) {
    let mut guard = cache.write().await;
    if let Some(ref mut entry) = *guard {
        if let Some(stale_at) = Instant::now()
            .checked_sub(CANDIDATE_CACHE_TTL)
            .or_else(|| entry.updated_at.checked_sub(CANDIDATE_CACHE_TTL))
        {
            entry.updated_at = stale_at;
        }
    }
}

async fn resolve_remote_nat_label(
    incoming_nat: &str,
    peer_id: &str,
    known_peer_nats: &Arc<RwLock<HashMap<String, String>>>,
    known_peers: &Arc<RwLock<HashMap<String, PeerEndpointInfo>>>,
) -> String {
    let trimmed = incoming_nat.trim();
    if !is_inconclusive_nat(trimmed) {
        return trimmed.to_string();
    }
    if let Some(known) = known_peer_nats.read().await.get(peer_id) {
        let known_trimmed = known.trim();
        if !is_inconclusive_nat(known_trimmed) {
            return known_trimmed.to_string();
        }
    }
    if let Some(info) = known_peers.read().await.get(peer_id) {
        let peer_trimmed = info.nat_type.trim();
        if !is_inconclusive_nat(peer_trimmed) {
            return peer_trimmed.to_string();
        }
    }
    trimmed.to_string()
}

async fn resolve_reconcile_peer_nat_label(
    peer_id: &str,
    known_peers: &Arc<RwLock<HashMap<String, PeerEndpointInfo>>>,
    known_peer_nats: &Arc<RwLock<HashMap<String, String>>>,
) -> String {
    if let Some(info) = known_peers.read().await.get(peer_id) {
        let trimmed = info.nat_type.trim();
        if !is_inconclusive_nat(trimmed) {
            return trimmed.to_string();
        }
    }
    if let Some(known) = known_peer_nats.read().await.get(peer_id) {
        let trimmed = known.trim();
        if !is_inconclusive_nat(trimmed) {
            return trimmed.to_string();
        }
    }
    "unknown".to_string()
}

fn is_lan_ipv4(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V4(v4) if v4.is_private() || v4.is_link_local())
}

fn same_rfc1918_block(a: Ipv4Addr, b: Ipv4Addr) -> bool {
    let ao = a.octets();
    let bo = b.octets();
    (ao[0] == 10 && bo[0] == 10)
        || (ao[0] == 172
            && (16..=31).contains(&ao[1])
            && bo[0] == 172
            && (16..=31).contains(&bo[1]))
        || (ao[0] == 192 && ao[1] == 168 && bo[0] == 192 && bo[1] == 168)
}

async fn fallback_controller_stun_probe(
    sock: &Arc<UdpSocket>,
    controller_stun: Option<&str>,
) -> Option<SocketAddr> {
    let fut =
        discovery::resolve_socket_public_addr_with_controller_stun(sock, &[], controller_stun);
    tokio::time::timeout(FALLBACK_CONTROLLER_STUN_TIMEOUT, fut)
        .await
        .ok()
        .flatten()
}

fn path_kind_label(kind: LinkPathKind) -> &'static str {
    match kind {
        LinkPathKind::DirectLan => "direct_lan",
        LinkPathKind::DirectIpv6 => "direct_ipv6",
        LinkPathKind::DirectIpv4 => "direct_ipv4",
        LinkPathKind::PunchIpv4 => "punch_ipv4",
        LinkPathKind::Unknown => "unknown",
    }
}

fn classify_established_path_kind(peer: SocketAddr, used_punch_engine: bool) -> LinkPathKind {
    if peer.ip().is_ipv6() {
        LinkPathKind::DirectIpv6
    } else if is_lan_ipv4(peer.ip()) {
        LinkPathKind::DirectLan
    } else if used_punch_engine {
        LinkPathKind::PunchIpv4
    } else {
        LinkPathKind::DirectIpv4
    }
}

fn is_symmetric_nat(nat: i32) -> bool {
    matches!(nat, NAT_LINEAR_SYMMETRIC | NAT_RANDOM_SYMMETRIC)
}

fn preferred_prebound_socket_count(local_nat_label: &str, remote_nat_label: Option<&str>) -> usize {
    let local = discovery::parse_nat_type(local_nat_label);
    let remote = remote_nat_label
        .map(discovery::parse_nat_type)
        .unwrap_or(NAT_CONE);
    if is_symmetric_nat(local) && is_symmetric_nat(remote) {
        PREBOUND_V4_SOCKETS_SYMMETRIC
    } else {
        PREBOUND_V4_SOCKETS_CONE
    }
}

async fn resolve_sockets_stun_concurrent(
    sockets: &[Arc<UdpSocket>],
    controller_stun: Option<&str>,
    per_socket_timeout: Option<Duration>,
) -> Vec<Option<SocketAddr>> {
    let futs = sockets.iter().map(|sock| {
        let sock = Arc::clone(sock);
        let stun = controller_stun.map(str::to_string);
        async move {
            let fut = discovery::resolve_socket_public_addr_with_controller_stun(
                &sock,
                &[],
                stun.as_deref(),
            );
            match per_socket_timeout {
                Some(limit) => tokio::time::timeout(limit, fut).await.ok().flatten(),
                None => fut.await,
            }
        }
    });
    futures_util::future::join_all(futs).await
}

fn effective_nat_for_punch(label: &str) -> i32 {
    let nat = discovery::parse_nat_type(label);
    if nat == NAT_UNCLASSIFIED {
        NAT_RANDOM_SYMMETRIC
    } else {
        nat
    }
}

async fn cached_wan_ipv4s(cache: &Arc<RwLock<Option<DiscoveredCandidates>>>) -> Vec<IpAddr> {
    let guard = cache.read().await;
    let Some(c) = guard.as_ref() else {
        return Vec::new();
    };
    c.ipv4_candidates
        .iter()
        .filter_map(|s| s.parse::<SocketAddr>().ok().map(|a| a.ip()))
        .filter(|ip| ip.is_ipv4() && !is_lan_ipv4(*ip) && !ip.is_loopback())
        .collect()
}

/// Prioritize private LAN IPv4 candidates when peers share a `/24` LAN subnet,
/// the same RFC1918 private block (e.g. campus `10.22.x.x` <-> `10.23.x.x`), or
/// public WAN IPv4. Mismatched-subnet private IPs (e.g. `192.168.1.2` seen from
/// `10.22.x.x`) are placed after public WAN candidates.
pub fn prioritize_lan_candidates(
    candidates: Vec<SocketAddr>,
    local_wan_ips: &[IpAddr],
    local_lan_ip: Option<Ipv4Addr>,
) -> (Vec<SocketAddr>, bool) {
    if candidates.is_empty() {
        return (candidates, false);
    }
    let shares_wan = candidates
        .iter()
        .any(|a| !is_lan_ipv4(a.ip()) && local_wan_ips.contains(&a.ip()));
    let same_24 = local_lan_ip.is_some_and(|local| {
        let lo = local.octets();
        candidates.iter().any(|a| match a.ip() {
            IpAddr::V4(v4) if v4.is_private() || v4.is_link_local() => {
                let ro = v4.octets();
                ro[0] == lo[0] && ro[1] == lo[1] && ro[2] == lo[2]
            }
            _ => false,
        })
    });
    let same_rfc1918 = local_lan_ip.is_some_and(|local| {
        candidates.iter().any(|a| match a.ip() {
            IpAddr::V4(v4) if v4.is_private() => same_rfc1918_block(v4, local),
            _ => false,
        })
    });

    if !(shares_wan || same_24 || same_rfc1918) {
        return (candidates, false);
    }

    let mut same_subnet = Vec::new();
    let mut same_private_block = Vec::new();
    let mut public_v4 = Vec::new();
    let mut other_private = Vec::new();
    for addr in candidates {
        match addr.ip() {
            IpAddr::V4(v4) if v4.is_private() || v4.is_link_local() => {
                if let Some(local) = local_lan_ip {
                    let lo = local.octets();
                    let ro = v4.octets();
                    if ro[0] == lo[0] && ro[1] == lo[1] && ro[2] == lo[2] {
                        same_subnet.push(addr);
                        continue;
                    }
                    if same_rfc1918_block(v4, local) {
                        same_private_block.push(addr);
                        continue;
                    }
                }
                other_private.push(addr);
            }
            _ => public_v4.push(addr),
        }
    }
    let same_lan = same_24 || (same_rfc1918 && shares_wan);
    let mut out = Vec::with_capacity(
        same_subnet.len() + same_private_block.len() + public_v4.len() + other_private.len(),
    );
    if same_lan {
        out.extend(same_subnet);
        out.extend(same_private_block);
        out.extend(public_v4);
        out.extend(other_private);
    } else {
        out.extend(same_subnet);
        out.extend(public_v4);
        out.extend(same_private_block);
        out.extend(other_private);
    }
    (out, same_lan)
}

/// Split IPv4 candidates into LAN targets (all private IPv4s in the same RFC1918
/// block or same `/24`, sorted `same_24 > same_16 > same_rfc1918`, regardless of
/// whether public WAN IPs match) and WAN targets (all public IPv4s first, then
/// non-matching private fallbacks) so campus multi-egress LAN and WAN race independently.
pub fn split_lan_wan_targets(
    candidates: Vec<SocketAddr>,
    _local_wan_ips: &[IpAddr],
    local_lan_ip: Option<Ipv4Addr>,
) -> (Vec<SocketAddr>, Vec<SocketAddr>) {
    if candidates.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let Some(local) = local_lan_ip else {
        return (Vec::new(), candidates);
    };
    let lo = local.octets();
    let mut same_24_list = Vec::new();
    let mut same_16_list = Vec::new();
    let mut same_block_list = Vec::new();
    let mut public_wan = Vec::new();
    let mut private_wan = Vec::new();
    for addr in candidates {
        match addr.ip() {
            IpAddr::V4(v4) if v4.is_private() || v4.is_link_local() => {
                let ro = v4.octets();
                if ro[0] == lo[0] && ro[1] == lo[1] && ro[2] == lo[2] {
                    same_24_list.push(addr);
                } else if same_rfc1918_block(v4, local) {
                    if ro[0] == lo[0] && ro[1] == lo[1] {
                        same_16_list.push(addr);
                    } else {
                        same_block_list.push(addr);
                    }
                } else {
                    private_wan.push(addr);
                }
            }
            _ => public_wan.push(addr),
        }
    }
    let mut lan =
        Vec::with_capacity(same_24_list.len() + same_16_list.len() + same_block_list.len());
    lan.extend(same_24_list);
    lan.extend(same_16_list);
    lan.extend(same_block_list);
    public_wan.extend(private_wan);
    (lan, public_wan)
}

async fn known_peer_online_without_ipv6(
    known_peers: &Arc<RwLock<HashMap<String, PeerEndpointInfo>>>,
    peer_id: &str,
) -> bool {
    known_peers.read().await.get(peer_id).is_some_and(|info| {
        let discovery_done = (!info.nat_type.trim().is_empty()
            && !info.nat_type.trim().eq_ignore_ascii_case("unknown"))
            || !info.ipv4_candidates.is_empty();
        info.online && info.ipv6_candidates.is_empty() && discovery_done
    })
}

fn ipv6_path_allowed(
    cooldown: bool,
    disabled: bool,
    peer_known_without_ipv6: bool,
    local_v6_available: bool,
    loopback_offered_v6: bool,
    has_live_offered_v6: bool,
) -> bool {
    if cooldown || disabled {
        return false;
    }
    if loopback_offered_v6 {
        return true;
    }
    if peer_known_without_ipv6 && !has_live_offered_v6 {
        return false;
    }
    local_v6_available
}

fn should_mark_ipv6_degraded(
    age_secs: u64,
    loss_pct: f64,
    rtt_ms: f64,
    consecutive_samples: u32,
) -> bool {
    age_secs >= IPV6_DEGRADATION_MIN_AGE_SECS
        && (loss_pct >= IPV6_DEGRADATION_LOSS_PCT || rtt_ms >= IPV6_DEGRADATION_RTT_MS)
        && consecutive_samples >= IPV6_DEGRADATION_SAMPLES
}

/// Suppresses IPv6 degradation fallback when both local and remote peers are
/// behind symmetric NAT, avoiding eviction of a working 5G IPv6 tunnel into a
/// double-symmetric IPv4 Mode 9 punch (dead IPv6 paths still expire via idle_timeout).
fn should_fallback_ipv6_degraded(
    age_secs: u64,
    loss_pct: f64,
    rtt_ms: f64,
    consecutive_samples: u32,
    local_nat_label: &str,
    peer_nat_label: &str,
) -> bool {
    if is_symmetric_nat(discovery::parse_nat_type(local_nat_label))
        && is_symmetric_nat(discovery::parse_nat_type(peer_nat_label))
    {
        return false;
    }
    should_mark_ipv6_degraded(age_secs, loss_pct, rtt_ms, consecutive_samples)
}

#[allow(clippy::too_many_arguments)]
async fn update_peer_phase(
    peer_phases: &PeerPhases,
    link_report_notify: &Arc<Notify>,
    peer_id: &str,
    state: &str,
    path_kind: LinkPathKind,
    peer_endpoint: String,
    phase_detail: String,
    increment_attempt: bool,
) {
    let mut guard = peer_phases.write().await;
    let prev_attempt = guard.get(peer_id).map(|p| p.attempt_count).unwrap_or(0);
    let attempt_count = if increment_attempt {
        prev_attempt.saturating_add(1)
    } else {
        prev_attempt.max(1)
    };
    guard.insert(
        peer_id.to_string(),
        PeerPunchPhase {
            state: state.to_string(),
            path_kind,
            peer_endpoint,
            phase_detail,
            attempt_count,
            updated_at_unix: now_unix(),
            updated_instant: Instant::now(),
        },
    );
    drop(guard);
    link_report_notify.notify_one();
}

fn parse_ipv4_candidates(candidates: &[String]) -> Vec<SocketAddr> {
    let mut out = Vec::new();
    for s in candidates {
        if let Ok(addr) = s.parse::<SocketAddr>() {
            if addr.is_ipv4() && addr.port() != 0 && !out.contains(&addr) {
                out.push(addr);
            }
        }
    }
    out
}

fn collect_advertised_ipv4_candidates_multi(
    mapped: &[SocketAddr],
    lan: &[SocketAddr],
) -> Vec<String> {
    let mut out = Vec::with_capacity(mapped.len() + lan.len());
    for m in mapped {
        if m.is_ipv4() && m.port() != 0 {
            let s = m.to_string();
            if !out.contains(&s) {
                out.push(s);
            }
        }
    }
    for l in lan {
        if l.is_ipv4() && l.port() != 0 {
            let s = l.to_string();
            if !out.contains(&s) {
                out.push(s);
            }
        }
    }
    out
}

#[cfg(test)]
fn collect_advertised_ipv4_candidates(
    mapped: Option<SocketAddr>,
    lan_candidate: Option<SocketAddr>,
) -> Vec<String> {
    let m: Vec<SocketAddr> = mapped.into_iter().collect();
    let l: Vec<SocketAddr> = lan_candidate.into_iter().collect();
    collect_advertised_ipv4_candidates_multi(&m, &l)
}

fn extract_port(addr: &str) -> Option<u16> {
    let trimmed = addr.trim();
    if let Ok(sock) = trimmed.parse::<SocketAddr>() {
        return Some(sock.port());
    }
    trimmed.rsplit_once(':')?.1.parse::<u16>().ok()
}

fn nat_initiator_rank(label: &str) -> u8 {
    match label.trim().to_ascii_lowercase().as_str() {
        "randomsymmeric" | "randomsymmetric" | "random_symmetric" | "symmetric_random"
        | "symmetric" => 3,
        "linearsymmeric" | "linearsymmetric" | "linear_symmetric" | "symmetric_linear" => 2,
        "cone" | "full_cone" | "restricted_cone" | "port_restricted" | "none" | "open" => 1,
        _ => 0,
    }
}

fn should_yield_glare(local_id: &str, local_nat: &str, peer_id: &str, incoming_nat: &str) -> bool {
    let local_sym = nat_initiator_rank(local_nat) >= 2;
    let incoming_sym = nat_initiator_rank(incoming_nat) >= 2;
    if local_sym != incoming_sym {
        return incoming_sym;
    }
    local_id > peer_id
}

/// Smart NAT-aware punch initiator selection.
///
/// Ranks: `RandomSymmetric (3) > LinearSymmetric (2) > Cone/None (1) > Unknown (0)`.
/// When both NAT types are known and distinct, the higher-ranked (more symmetric)
/// peer ALWAYS initiates to the less symmetric (Cone) peer. Otherwise falls back
/// deterministically to `local_id < peer_id`.
pub fn should_initiate_punch(
    local_id: &str,
    local_nat: &str,
    peer_id: &str,
    peer_nat: &str,
) -> bool {
    let local_rank = nat_initiator_rank(local_nat);
    let peer_rank = nat_initiator_rank(peer_nat);
    if local_rank == 0 && peer_rank >= 2 {
        return false;
    }
    if local_rank > 0 && peer_rank > 0 && local_rank != peer_rank {
        return local_rank > peer_rank;
    }
    local_id < peer_id
}

async fn peek_or_trigger_discovery(
    config: &AgentConfig,
    network_config: &Arc<RwLock<NetworkConfig>>,
    cache: &Arc<RwLock<Option<DiscoveredCandidates>>>,
    controller_stun_addr: &Arc<RwLock<Option<String>>>,
    discovery_in_flight: &Arc<AtomicBool>,
    warm_pool: Option<&WarmUdpPool>,
) -> DiscoveredCandidates {
    let disable_ipv6 = config.disable_ipv6_discovery
        || network_config.read().await.transport_pref == TransportPreference::Ipv4Only;
    if let Some(existing) = cache.read().await.as_ref() {
        let mut out = existing.clone();
        if disable_ipv6 {
            out.ipv6_candidates.clear();
        }
        // Stale-while-revalidate: always return existing snapshot in 0ms and refresh
        // in the background if stale.
        if is_cache_stale(existing)
            && discovery_in_flight
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            let cfg = config.clone();
            let net_cfg = Arc::clone(network_config);
            let cache_clone = Arc::clone(cache);
            let stun_clone = Arc::clone(controller_stun_addr);
            let flag = Arc::clone(discovery_in_flight);
            let pool_clone = warm_pool.cloned();
            tokio::spawn(async move {
                let _ = refresh_discovered_candidates(
                    &cfg,
                    &net_cfg,
                    &cache_clone,
                    &stun_clone,
                    pool_clone.as_ref(),
                    true,
                )
                .await;
                flag.store(false, Ordering::Release);
            });
        }
        return out;
    }
    if is_loopback_controller(&config.controller_url) {
        return refresh_discovered_candidates(
            config,
            network_config,
            cache,
            controller_stun_addr,
            warm_pool,
            false,
        )
        .await;
    }
    if discovery_in_flight
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        let cfg = config.clone();
        let net_cfg = Arc::clone(network_config);
        let cache_clone = Arc::clone(cache);
        let stun_clone = Arc::clone(controller_stun_addr);
        let flag = Arc::clone(discovery_in_flight);
        let pool_clone = warm_pool.cloned();
        tokio::spawn(async move {
            let _ = refresh_discovered_candidates(
                &cfg,
                &net_cfg,
                &cache_clone,
                &stun_clone,
                pool_clone.as_ref(),
                true,
            )
            .await;
            flag.store(false, Ordering::Release);
        });
    }
    DiscoveredCandidates {
        nat_type: "unknown".to_string(),
        port_step: 1,
        ipv4_candidates: Vec::new(),
        ipv6_candidates: Vec::new(),
        updated_at: Instant::now(),
    }
}

#[allow(dead_code)]
async fn get_warm_or_refresh_candidates(
    config: &AgentConfig,
    network_config: &Arc<RwLock<NetworkConfig>>,
    cache: &Arc<RwLock<Option<DiscoveredCandidates>>>,
    controller_stun_addr: &Arc<RwLock<Option<String>>>,
    discovery_in_flight: &Arc<AtomicBool>,
    warm_pool: Option<&WarmUdpPool>,
) -> DiscoveredCandidates {
    let disable_ipv6 = config.disable_ipv6_discovery
        || network_config.read().await.transport_pref == TransportPreference::Ipv4Only;
    if let Some(existing) = cache.read().await.as_ref() {
        let mut out = existing.clone();
        if disable_ipv6 {
            out.ipv6_candidates.clear();
        }
        // Stale-while-revalidate: always return existing snapshot in 0ms and refresh
        // in the background if stale.
        if is_cache_stale(existing)
            && discovery_in_flight
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
        {
            let cfg = config.clone();
            let net_cfg = Arc::clone(network_config);
            let cache_clone = Arc::clone(cache);
            let stun_clone = Arc::clone(controller_stun_addr);
            let flag = Arc::clone(discovery_in_flight);
            let pool_clone = warm_pool.cloned();
            tokio::spawn(async move {
                let _ = refresh_discovered_candidates(
                    &cfg,
                    &net_cfg,
                    &cache_clone,
                    &stun_clone,
                    pool_clone.as_ref(),
                    true,
                )
                .await;
                flag.store(false, Ordering::Release);
            });
        }
        return out;
    }
    refresh_discovered_candidates(
        config,
        network_config,
        cache,
        controller_stun_addr,
        warm_pool,
        false,
    )
    .await
}

async fn refresh_discovered_candidates(
    config: &AgentConfig,
    network_config: &Arc<RwLock<NetworkConfig>>,
    cache: &Arc<RwLock<Option<DiscoveredCandidates>>>,
    controller_stun_addr: &Arc<RwLock<Option<String>>>,
    warm_pool: Option<&WarmUdpPool>,
    force_refresh: bool,
) -> DiscoveredCandidates {
    let disable_ipv6 = config.disable_ipv6_discovery
        || network_config.read().await.transport_pref == TransportPreference::Ipv4Only;
    if !force_refresh {
        if let Some(existing) = cache.read().await.as_ref() {
            if !is_cache_stale(existing) {
                let mut out = existing.clone();
                if disable_ipv6 {
                    out.ipv6_candidates.clear();
                }
                return out;
            }
        }
    }
    let stun_addr = controller_stun_addr.read().await.clone();
    let fresh = discovery::discover_candidates_with_pool(
        &config.controller_url,
        &[],
        disable_ipv6,
        stun_addr.as_deref(),
        warm_pool,
    )
    .await;
    let mut guard = cache.write().await;
    if is_inconclusive_nat(&fresh.nat_type) {
        if let Some(prev) = guard.as_ref() {
            let prev_valid =
                !is_inconclusive_nat(&prev.nat_type) || !prev.ipv4_candidates.is_empty();
            if prev_valid && prev.updated_at.elapsed() < PRESERVE_STALE_CACHE_MAX_AGE {
                let mut preserved = prev.clone();
                if !fresh.ipv4_candidates.is_empty() {
                    preserved.ipv4_candidates = fresh.ipv4_candidates;
                }
                preserved.ipv6_candidates = if disable_ipv6 {
                    Vec::new()
                } else if !fresh.ipv6_candidates.is_empty() {
                    fresh.ipv6_candidates
                } else {
                    prev.ipv6_candidates.clone()
                };
                *guard = Some(preserved.clone());
                return preserved;
            }
        }
    }
    *guard = Some(fresh.clone());
    fresh
}

fn select_target_and_bind(
    prefer_ipv6: bool,
    can_use_v6: bool,
    offered_v6: Option<SocketAddr>,
    offered_v4: Option<SocketAddr>,
) -> Option<(SocketAddr, SocketAddr, LinkPathKind)> {
    // Only permit IPv6 selection/fallback when IPv6 is explicitly allowed & preferred.
    // When IPv4-only mode or IPv6 discovery suppression is active (`!prefer_ipv6 || !can_use_v6`),
    // never fall back to `offered_v6`.
    let allow_ipv6 = prefer_ipv6 && can_use_v6;
    if allow_ipv6 {
        if let Some(v6) = offered_v6 {
            let bind = if v6.ip().is_loopback() {
                SocketAddr::new(IpAddr::V6(std::net::Ipv6Addr::LOCALHOST), 0)
            } else {
                SocketAddr::new(IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED), 0)
            };
            return Some((v6, bind, LinkPathKind::DirectIpv6));
        }
    }

    if let Some(v4) = offered_v4 {
        let bind = if v4.ip().is_loopback() {
            SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST), 0)
        } else {
            SocketAddr::new(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), 0)
        };
        return Some((v4, bind, LinkPathKind::DirectIpv4));
    }

    None
}

fn adaptive_punch_timeout(local_nat: i32, remote_nat: i32) -> Duration {
    if is_symmetric_nat(local_nat) || is_symmetric_nat(remote_nat) {
        PUNCH_ENGINE_SYMMETRIC_TIMEOUT
    } else {
        PUNCH_ENGINE_FAST_TIMEOUT
    }
}

#[allow(clippy::too_many_arguments)]
fn build_ipv4_punch_config(
    local_candidates: Vec<SocketAddr>,
    advertised_candidates: Vec<SocketAddr>,
    remote_candidates: Vec<SocketAddr>,
    is_initiator: bool,
    local_nat: i32,
    remote_nat: i32,
    port_step: i32,
    dense_window: usize,
) -> PunchConfig {
    let advertised = if advertised_candidates.is_empty() {
        None
    } else {
        Some(advertised_candidates)
    };
    let clamped_dense = if dense_window == 0 {
        M13_DENSE_WINDOW_MIN
    } else {
        dense_window.clamp(M13_DENSE_WINDOW_MIN, M13_DENSE_WINDOW_MAX)
    };
    PunchConfig {
        role: if is_initiator {
            "controller"
        } else {
            "controlled"
        }
        .to_string(),
        local_candidates,
        advertised_candidates: advertised,
        remote_candidates,
        local_nat: Some(local_nat),
        remote_nat: Some(remote_nat),
        port_step,
        startup_delay_ms: 0,
        keep_established_sockets: true,
        stop_on_established: true,
        // Initiator waits for confirmed RESPONSE_MAGIC to prevent false one-way established.
        establish_on_request: !is_initiator,
        punch_all_candidates: true,
        learn_candidates: true,
        predict_window: M13_PREDICT_WINDOW,
        dense_large_step_window: clamped_dense,
        target_all_remote_candidates: true,
        ..PunchConfig::default()
    }
}

async fn race_three_way<FL, F6, FW>(
    lan_fut: Option<FL>,
    v6_fut: Option<F6>,
    wan_fut: Option<FW>,
) -> Result<
    (
        TunnelSession,
        mpsc::Receiver<IncomingStreamEvent>,
        LinkPathKind,
        SocketAddr,
        bool,
    ),
    TunnelError,
>
where
    FL: std::future::Future<
        Output = Result<
            (
                TunnelSession,
                mpsc::Receiver<IncomingStreamEvent>,
                LinkPathKind,
                SocketAddr,
            ),
            TunnelError,
        >,
    >,
    F6: std::future::Future<
        Output = Result<
            (
                TunnelSession,
                mpsc::Receiver<IncomingStreamEvent>,
                LinkPathKind,
                SocketAddr,
            ),
            TunnelError,
        >,
    >,
    FW: std::future::Future<
        Output = Result<
            (
                TunnelSession,
                mpsc::Receiver<IncomingStreamEvent>,
                LinkPathKind,
                SocketAddr,
            ),
            TunnelError,
        >,
    >,
{
    let mut lan_done = lan_fut.is_none();
    let mut v6_done = v6_fut.is_none();
    let mut wan_done = wan_fut.is_none();
    let v6_was_present = !v6_done;
    let mut v6_failed = false;

    let lan_pin = Box::pin(async move {
        match lan_fut {
            Some(f) => f.await,
            None => std::future::pending().await,
        }
    });
    let v6_pin = Box::pin(async move {
        match v6_fut {
            Some(f) => f.await,
            None => std::future::pending().await,
        }
    });
    let wan_pin = Box::pin(async move {
        match wan_fut {
            Some(f) => f.await,
            None => std::future::pending().await,
        }
    });
    tokio::pin!(lan_pin);
    tokio::pin!(v6_pin);
    tokio::pin!(wan_pin);

    let mut last_err: Option<TunnelError> = None;
    while !(lan_done && v6_done && wan_done) {
        tokio::select! {
            res = &mut lan_pin, if !lan_done => {
                lan_done = true;
                match res {
                    Ok((sess, rx, kind, peer)) => {
                        return Ok((sess, rx, kind, peer, v6_was_present && v6_failed));
                    }
                    Err(e) => {
                        last_err = Some(e);
                    }
                }
            }
            res = &mut v6_pin, if !v6_done => {
                v6_done = true;
                match res {
                    Ok((sess, rx, kind, peer)) => {
                        return Ok((sess, rx, kind, peer, false));
                    }
                    Err(e) => {
                        v6_failed = true;
                        last_err = Some(e);
                    }
                }
            }
            res = &mut wan_pin, if !wan_done => {
                wan_done = true;
                match res {
                    Ok((sess, rx, kind, peer)) => {
                        return Ok((sess, rx, kind, peer, v6_was_present));
                    }
                    Err(e) => {
                        last_err = Some(e);
                    }
                }
            }
        }
    }
    Err(last_err.unwrap_or(TunnelError::Closed))
}

fn merge_handoff_pairs(
    mut established: Vec<(Arc<UdpSocket>, SocketAddr)>,
    remaining_sockets: &[Arc<UdpSocket>],
    primary_peer: SocketAddr,
) -> Vec<(Arc<UdpSocket>, SocketAddr)> {
    let mut seen: Vec<(*const UdpSocket, SocketAddr)> = established
        .iter()
        .map(|(s, a)| (Arc::as_ptr(s), *a))
        .collect();
    for sock in remaining_sockets {
        if established.len() >= MAX_HANDOFF_UDP_PAIRS {
            break;
        }
        let key = (Arc::as_ptr(sock), primary_peer);
        if !seen.contains(&key) {
            seen.push(key);
            established.push((Arc::clone(sock), primary_peer));
        }
    }
    established.truncate(MAX_HANDOFF_UDP_PAIRS);
    established
}

/// Expand non-loopback public IPv4 candidates with lightweight `±2` neighborhood
/// ports (`[p-2, p-1, p+1, p+2]`, deduplicated and clamped to `1024..=65535`)
/// when both peers are `NAT_CONE`, covering small campus/double-NAT port drift.
fn expand_cone_neighbor_ports(
    remote_candidates: Vec<SocketAddr>,
    local_nat: i32,
    remote_nat: i32,
) -> Vec<SocketAddr> {
    if local_nat != NAT_CONE || remote_nat != NAT_CONE {
        return remote_candidates;
    }
    let mut seen: BTreeSet<SocketAddr> = BTreeSet::new();
    let mut out: Vec<SocketAddr> = Vec::with_capacity(remote_candidates.len() * 5);
    for addr in &remote_candidates {
        if seen.insert(*addr) {
            out.push(*addr);
        }
    }
    for addr in &remote_candidates {
        if !addr.is_ipv4() || addr.ip().is_loopback() || is_lan_ipv4(addr.ip()) {
            continue;
        }
        let port = addr.port() as i32;
        for delta in [-2_i32, -1, 1, 2] {
            let candidate_port = port + delta;
            if (1024..=65535).contains(&candidate_port) {
                let neighbor = SocketAddr::new(addr.ip(), candidate_port as u16);
                if seen.insert(neighbor) {
                    out.push(neighbor);
                }
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
async fn run_ipv4_punch(
    sockets: Vec<Arc<UdpSocket>>,
    advertised_candidates: Vec<SocketAddr>,
    remote_candidates: Vec<SocketAddr>,
    is_initiator: bool,
    local_nat: i32,
    remote_nat: i32,
    port_step: i32,
    dense_window: usize,
) -> (Vec<(Arc<UdpSocket>, SocketAddr)>, bool) {
    debug_assert!(
        !sockets.is_empty(),
        "run_ipv4_punch requires non-empty sockets"
    );
    debug_assert!(
        !remote_candidates.is_empty(),
        "run_ipv4_punch requires non-empty remote_candidates"
    );
    let all_sockets = sockets.clone();
    let primary_socket = Arc::clone(&sockets[0]);
    let primary_target = remote_candidates[0];
    let local_candidates: Vec<SocketAddr> =
        sockets.iter().filter_map(|s| s.local_addr().ok()).collect();
    if local_candidates.is_empty() {
        return (
            merge_handoff_pairs(Vec::new(), &all_sockets, primary_target),
            false,
        );
    }

    let remote_candidates = expand_cone_neighbor_ports(remote_candidates, local_nat, remote_nat);
    let timeout = adaptive_punch_timeout(local_nat, remote_nat);
    let mut engine = PunchEngine::new(build_ipv4_punch_config(
        local_candidates,
        advertised_candidates,
        remote_candidates,
        is_initiator,
        local_nat,
        remote_nat,
        port_step,
        dense_window,
    ))
    .with_prebound_sockets(sockets);

    match engine.run(timeout).await {
        Ok(res) if res.established => {
            let pairs = engine.detach_established_sockets();
            if !pairs.is_empty() {
                let punched_peer = pairs[0].1;
                let merged = merge_handoff_pairs(pairs, &all_sockets, punched_peer);
                info!(%punched_peer, pair_count = merged.len(), reason = %res.reason, timeout_s = timeout.as_secs(), "PunchEngine established IPv4 pinhole");
                return (merged, true);
            }
            let punched_peer = res.peer_addr.unwrap_or(primary_target);
            (
                merge_handoff_pairs(
                    vec![(primary_socket, punched_peer)],
                    &all_sockets,
                    punched_peer,
                ),
                true,
            )
        }
        Ok(res) => {
            debug!(%primary_target, reason = %res.reason, timeout_s = timeout.as_secs(), "PunchEngine finished without confirmation");
            (
                merge_handoff_pairs(
                    vec![(primary_socket, primary_target)],
                    &all_sockets,
                    primary_target,
                ),
                false,
            )
        }
        Err(e) => {
            warn!(%primary_target, error = %e, "PunchEngine error");
            (
                merge_handoff_pairs(
                    vec![(primary_socket, primary_target)],
                    &all_sockets,
                    primary_target,
                ),
                false,
            )
        }
    }
}

async fn release_in_flight_if_matches(
    in_flight_peers: &InFlightPeers,
    peer_id: &str,
    session_id: &str,
) {
    let mut guard = in_flight_peers.write().await;
    if guard
        .get(peer_id)
        .is_some_and(|meta| meta.session_id == session_id)
    {
        guard.remove(peer_id);
    }
}

async fn is_ipv6_in_cooldown(cooldowns: &Ipv6Cooldowns, peer_id: &str) -> bool {
    let guard = cooldowns.read().await;
    guard
        .get(peer_id)
        .is_some_and(|&until| Instant::now() < until)
}

async fn is_pair_both_symmetric(
    discovered_cache: &Arc<RwLock<Option<DiscoveredCandidates>>>,
    known_peers: &Arc<RwLock<HashMap<String, PeerEndpointInfo>>>,
    known_peer_nats: &Arc<RwLock<HashMap<String, String>>>,
    peer_id: &str,
) -> bool {
    let local_nat_label = discovered_cache
        .read()
        .await
        .as_ref()
        .map(|c| c.nat_type.clone())
        .unwrap_or_else(|| "unknown".to_string());
    let peer_nat_label =
        resolve_remote_nat_label("unknown", peer_id, known_peer_nats, known_peers).await;
    is_symmetric_nat(discovery::parse_nat_type(&local_nat_label))
        && is_symmetric_nat(discovery::parse_nat_type(&peer_nat_label))
}

async fn record_ipv6_failure(
    cooldowns: &Ipv6Cooldowns,
    failure_counts: &Ipv6FailureCounts,
    peer_id: &str,
    both_symmetric: bool,
) -> Duration {
    let failures = {
        let mut counts = failure_counts.write().await;
        let count = counts.entry(peer_id.to_string()).or_insert(0);
        *count = count.saturating_add(1);
        *count
    };
    let cooldown = ipv6_cooldown_for_pair(failures, both_symmetric);
    cooldowns
        .write()
        .await
        .insert(peer_id.to_string(), Instant::now() + cooldown);
    cooldown
}

async fn is_dual_sym_in_cooldown(cooldowns: &DualSymCooldowns, peer_id: &str) -> bool {
    let guard = cooldowns.read().await;
    guard
        .get(peer_id)
        .is_some_and(|&until| Instant::now() < until)
}

async fn record_dual_sym_failure(
    cooldowns: &DualSymCooldowns,
    failure_counts: &DualSymFailureCounts,
    peer_id: &str,
) -> Option<Duration> {
    let failures = {
        let mut counts = failure_counts.write().await;
        let count = counts.entry(peer_id.to_string()).or_insert(0);
        *count = count.saturating_add(1);
        *count
    };
    let cooldown = dual_sym_cooldown_for_failures(failures)?;
    cooldowns
        .write()
        .await
        .insert(peer_id.to_string(), Instant::now() + cooldown);
    Some(cooldown)
}

async fn evict_dead_sessions_inner(ctx: &ReconcileCtx) -> bool {
    let has_dead = {
        let guard = ctx.sessions.read().await;
        guard.values().any(|entry| !entry.is_alive())
    };
    if !has_dead {
        return false;
    }
    let dead: Vec<Arc<PeerSessionEntry>> = {
        let mut guard = ctx.sessions.write().await;
        let dead_ids: Vec<String> = guard
            .iter()
            .filter(|(_, entry)| !entry.is_alive())
            .map(|(id, _)| id.clone())
            .collect();
        dead_ids
            .into_iter()
            .filter_map(|id| guard.remove(&id))
            .collect()
    };
    if dead.is_empty() {
        return false;
    }
    let mut any_v6_evicted = false;
    for entry in dead {
        info!(peer = %entry.peer_device_id, session_gen = entry.session_gen, "Evicted closed peer session");
        entry.abort_tasks();
        ctx.peer_phases.write().await.remove(&entry.peer_device_id);
        if entry.path_kind == LinkPathKind::DirectIpv6 {
            any_v6_evicted = true;
            let stats = entry.session.stats().await;
            let uptime = entry.established_at.elapsed();
            if should_blacklist_ipv6_on_session_close(stats.established, stats.rx_packets, uptime) {
                let both_symmetric = is_pair_both_symmetric(
                    &ctx.discovered_cache,
                    &ctx.known_peers,
                    &ctx.known_peer_nats,
                    &entry.peer_device_id,
                )
                .await;
                let _ = record_ipv6_failure(
                    &ctx.ipv6_failed_until,
                    &ctx.ipv6_failure_counts,
                    &entry.peer_device_id,
                    both_symmetric,
                )
                .await;
            } else {
                debug!(
                    peer = %entry.peer_device_id,
                    session_gen = entry.session_gen,
                    rx_packets = stats.rx_packets,
                    uptime_secs = uptime.as_secs(),
                    "Evicted established DirectIpv6 session (roam/network drop); skipping IPv6 cooldown blacklist"
                );
            }
        }
    }
    ctx.link_report_notify.notify_one();
    any_v6_evicted
}

/// Deterministic rule index in `0..0xFFFD` derived from `rule_id` (FNV-1a hash),
/// avoiding reserved `CONTROL_RPC_RULE_IDX` / `TUN_CHANNEL_ID` and stable across reordering.
pub fn stable_rule_idx(_pos: usize, rule_id: &str) -> u16 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in rule_id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    (hash % u64::from(TUN_CHANNEL_ID)) as u16
}

/// Assign collision-free deterministic rule indices in `0..TUN_CHANNEL_ID` keyed by `rule.id`.
/// Sorting by `rule.id` before linear probing ensures rule reordering never shifts indices.
pub fn assign_rule_indices(rules: &[PortMappingRule]) -> HashMap<String, u16> {
    let mut ids: Vec<&str> = rules.iter().map(|r| r.id.as_str()).collect();
    ids.sort_unstable();
    ids.dedup();

    let modulus = u32::from(TUN_CHANNEL_ID);
    let mut used = std::collections::HashSet::with_capacity(ids.len());
    let mut out = HashMap::with_capacity(ids.len());
    for id in ids {
        let start = u32::from(stable_rule_idx(0, id));
        for offset in 0..modulus {
            let candidate = ((start + offset) % modulus) as u16;
            if used.insert(candidate) {
                out.insert(id.to_string(), candidate);
                break;
            }
        }
    }
    out
}

async fn proxy_tunnel_to_tcp(mut tstream: TunnelTcpStream, target: &str) -> std::io::Result<()> {
    let tcp = TcpStream::connect(target).await?;
    let _ = tcp.set_nodelay(true);
    let (mut tcp_rx, mut tcp_tx) = tcp.into_split();
    let mut buf = vec![0u8; 32 * 1024];
    let mut local_eof = false;
    let mut tunnel_eof = false;

    while !(local_eof && tunnel_eof) {
        tokio::select! {
            chunk = tstream.recv(), if !tunnel_eof => {
                match chunk {
                    Some(data) if !data.is_empty() => {
                        if tcp_tx.write_all(&data).await.is_err() {
                            local_eof = true;
                            tunnel_eof = true;
                        }
                    }
                    Some(_) => {}
                    None => {
                        tunnel_eof = true;
                        let _ = tcp_tx.shutdown().await;
                    }
                }
            }
            n = tcp_rx.read(&mut buf), if !local_eof => {
                match n {
                    Ok(0) => {
                        local_eof = true;
                        tstream.close().await;
                    }
                    Err(_) => {
                        local_eof = true;
                        tunnel_eof = true;
                        tstream.close().await;
                    }
                    Ok(n) => {
                        if tstream.send(&buf[..n]).await.is_err() {
                            local_eof = true;
                            tunnel_eof = true;
                        }
                    }
                }
            }
        }
    }
    let _ = tcp_tx.shutdown().await;
    tstream.close().await;
    Ok(())
}

async fn run_guest_tcp_listener(
    sessions: Arc<RwLock<HashMap<String, Arc<PeerSessionEntry>>>>,
    target_device_id: String,
    rule_idx: u16,
    listen_addr: &str,
) -> std::io::Result<()> {
    let listener = TcpListener::bind(listen_addr).await?;
    loop {
        let (tcp, _) = listener.accept().await?;
        let _ = tcp.set_nodelay(true);
        let sess_opt = {
            let guard = sessions.read().await;
            guard
                .get(&target_device_id)
                .filter(|e| e.is_alive())
                .map(|e| Arc::clone(&e.session))
        };
        let Some(sess) = sess_opt else {
            continue;
        };
        tokio::spawn(async move {
            let Ok(mut tstream) = sess.open_tcp(rule_idx).await else {
                return;
            };
            let (mut tcp_rx, mut tcp_tx) = tcp.into_split();
            let mut buf = vec![0u8; 32 * 1024];
            let mut local_eof = false;
            let mut tunnel_eof = false;
            while !(local_eof && tunnel_eof) {
                tokio::select! {
                    chunk = tstream.recv(), if !tunnel_eof => {
                        match chunk {
                            Some(data) if !data.is_empty() => {
                                if tcp_tx.write_all(&data).await.is_err() {
                                    local_eof = true;
                                    tunnel_eof = true;
                                }
                            }
                            Some(_) => {}
                            None => {
                                tunnel_eof = true;
                                let _ = tcp_tx.shutdown().await;
                            }
                        }
                    }
                    n = tcp_rx.read(&mut buf), if !local_eof => {
                        match n {
                            Ok(0) => {
                                local_eof = true;
                                tstream.close().await;
                            }
                            Err(_) => {
                                local_eof = true;
                                tunnel_eof = true;
                                tstream.close().await;
                            }
                            Ok(n) => {
                                if tstream.send(&buf[..n]).await.is_err() {
                                    local_eof = true;
                                    tunnel_eof = true;
                                }
                            }
                        }
                    }
                }
            }
            let _ = tcp_tx.shutdown().await;
            tstream.close().await;
        });
    }
}

async fn run_guest_udp_listener(
    sessions: Arc<RwLock<HashMap<String, Arc<PeerSessionEntry>>>>,
    target_device_id: String,
    channel_id: u16,
    listen_addr: &str,
    udp_clients: GuestUdpClientState,
) -> std::io::Result<()> {
    let raw_socket = UdpSocket::bind(listen_addr).await?;
    p2p_tunnel::tune_udp_socket_buffers(&raw_socket);
    let socket = Arc::new(raw_socket);
    udp_clients
        .write()
        .await
        .insert(channel_id, (Arc::clone(&socket), None));
    let mut buf = vec![0u8; 65_535];
    let mut last_client_port: Option<u16> = None;
    let mut last_notified_session_gen: Option<u64> = None;
    loop {
        let (n, src_addr) = match socket.recv_from(&mut buf).await {
            Ok(pair) => pair,
            Err(e) if is_transient_udp_error(&e) => {
                debug!(channel_id, error = %e, "Ignoring transient guest UDP recv error");
                continue;
            }
            Err(e) => return Err(e),
        };
        if let Some(entry) = udp_clients.write().await.get_mut(&channel_id) {
            entry.1 = Some(src_addr);
        }
        let current = {
            let guard = sessions.read().await;
            guard
                .get(&target_device_id)
                .filter(|e| e.is_alive())
                .map(|e| (e.session_gen, Arc::clone(&e.session)))
        };
        let Some((session_gen, session)) = current else {
            continue;
        };
        if last_client_port != Some(src_addr.port())
            || last_notified_session_gen != Some(session_gen)
        {
            last_client_port = Some(src_addr.port());
            last_notified_session_gen = Some(session_gen);
            let mut note = [0u8; 4];
            note[0..2].copy_from_slice(&channel_id.to_be_bytes());
            note[2..4].copy_from_slice(&src_addr.port().to_be_bytes());
            let _ = session
                .send_udp(UDP_CLIENT_PORT_NOTIFY_CHANNEL, &note)
                .await;
        }
        if session.send_udp(channel_id, &buf[..n]).await.is_err() {
            continue;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transient_udp_error_handles_win32_10054() {
        let err_10054 = std::io::Error::from_raw_os_error(10054);
        assert!(is_transient_udp_error(&err_10054));
        assert!(is_transient_udp_error(&std::io::Error::from(
            std::io::ErrorKind::ConnectionReset
        )));
        assert!(is_transient_udp_error(&std::io::Error::from(
            std::io::ErrorKind::ConnectionRefused
        )));
        assert!(is_transient_udp_error(&std::io::Error::from(
            std::io::ErrorKind::WouldBlock
        )));
        assert!(is_transient_udp_error(&std::io::Error::from(
            std::io::ErrorKind::Interrupted
        )));
        assert!(!is_transient_udp_error(&std::io::Error::from(
            std::io::ErrorKind::AddrInUse
        )));
    }

    #[tokio::test]
    async fn dead_session_is_evicted_and_forwarder_rebinds_on_reconnect() {
        let cfg = AgentConfig {
            device_id: "guest-1".to_string(),
            master_token: "tok".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();

        let tcp_rule = PortMappingRule {
            id: "r-tcp".to_string(),
            name: "test".to_string(),
            preset: None,
            source_device_id: "guest-1".to_string(),
            target_device_id: "host-1".to_string(),
            proto: MappingProto::Tcp,
            listen_addr: "127.0.0.1:0".to_string(),
            target_addr: "127.0.0.1:47989".to_string(),
            enabled: true,
        };
        let net = NetworkConfig {
            port_mappings: vec![tcp_rule],
            ..NetworkConfig::default()
        };
        mgr.apply_network_config(net).await.unwrap();

        let (a1, b1) = p2p_tunnel::in_memory_pair(
            p2p_tunnel::FaultConfig::default(),
            p2p_tunnel::FaultConfig::default(),
        );
        let tcfg = TunnelConfig {
            psk: mgr.psk,
            ..TunnelConfig::default()
        };
        let (r1, r2) = tokio::join!(
            TunnelSession::connect_initiator(Arc::new(a1), tcfg.clone()),
            TunnelSession::accept_responder(Arc::new(b1), tcfg.clone()),
        );
        let (s1, rx1) = r1.unwrap();
        let (peer1, _prx1) = r2.unwrap();
        let e1 = mgr
            .register_session(
                "host-1".to_string(),
                s1,
                rx1,
                LinkPathKind::DirectIpv4,
                "127.0.0.1:1".to_string(),
            )
            .await;
        assert_eq!(e1.session_gen, 1);
        assert!(mgr.get_peer("host-1").await.is_some());

        // Close session and confirm eviction across get_peer & link_statuses.
        e1.session.close().await;
        peer1.close().await;
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(mgr.get_peer("host-1").await.is_none());
        assert!(mgr.link_statuses().await.is_empty());

        // Reconnect with a fresh session -> higher generation and forwarder re-bound.
        let (a2, b2) = p2p_tunnel::in_memory_pair(
            p2p_tunnel::FaultConfig::default(),
            p2p_tunnel::FaultConfig::default(),
        );
        let (r3, r4) = tokio::join!(
            TunnelSession::connect_initiator(Arc::new(a2), tcfg.clone()),
            TunnelSession::accept_responder(Arc::new(b2), tcfg),
        );
        let (s2, rx2) = r3.unwrap();
        let (peer2, _prx2) = r4.unwrap();
        let e2 = mgr
            .register_session(
                "host-1".to_string(),
                s2,
                rx2,
                LinkPathKind::DirectIpv4,
                "127.0.0.1:2".to_string(),
            )
            .await;
        assert_eq!(e2.session_gen, 2);
        let fwd_gen = mgr
            .guest_forwarders
            .read()
            .await
            .get("r-tcp")
            .map(|f| f.session_gen);
        assert_eq!(fwd_gen, Some(2));

        peer2.close().await;
        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn udp_forwarder_survives_session_rotation_without_changing_host_port() {
        // Reserve a local ephemeral target UDP socket on the host (simulating Sunshine).
        let target_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let target_addr = target_sock.local_addr().unwrap();

        // Reserve a local ephemeral listen port on the guest.
        let guest_listen_probe = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let guest_listen_addr = guest_listen_probe.local_addr().unwrap();
        drop(guest_listen_probe);

        let udp_rule = PortMappingRule {
            id: "r-udp-roam".to_string(),
            name: "roam-udp".to_string(),
            preset: None,
            source_device_id: "guest-1".to_string(),
            target_device_id: "host-1".to_string(),
            proto: MappingProto::Udp,
            listen_addr: guest_listen_addr.to_string(),
            target_addr: target_addr.to_string(),
            enabled: true,
        };
        let rule_idx = *assign_rule_indices(&[udp_rule.clone()])
            .get("r-udp-roam")
            .unwrap();
        let net = NetworkConfig {
            port_mappings: vec![udp_rule],
            ..NetworkConfig::default()
        };

        let guest_cfg = AgentConfig {
            device_id: "guest-1".to_string(),
            master_token: "tok".to_string(),
            ..AgentConfig::default()
        };
        let host_cfg = AgentConfig {
            device_id: "host-1".to_string(),
            master_token: "tok".to_string(),
            ..AgentConfig::default()
        };
        let guest_mgr = SessionManager::new(guest_cfg).unwrap();
        let host_mgr = SessionManager::new(host_cfg).unwrap();
        guest_mgr.apply_network_config(net.clone()).await.unwrap();
        host_mgr.apply_network_config(net).await.unwrap();

        let tcfg = TunnelConfig {
            psk: guest_mgr.psk,
            ..TunnelConfig::default()
        };

        // Session generation 1.
        let (a1, b1) = p2p_tunnel::in_memory_pair(
            p2p_tunnel::FaultConfig::default(),
            p2p_tunnel::FaultConfig::default(),
        );
        let (r1, r2) = tokio::join!(
            TunnelSession::connect_initiator(Arc::new(a1), tcfg.clone()),
            TunnelSession::accept_responder(Arc::new(b1), tcfg.clone()),
        );
        let (gs1, grx1) = r1.unwrap();
        let (hs1, hrx1) = r2.unwrap();
        let ge1 = guest_mgr
            .register_session(
                "host-1".to_string(),
                gs1,
                grx1,
                LinkPathKind::DirectIpv4,
                "127.0.0.1:1".to_string(),
            )
            .await;
        let he1 = host_mgr
            .register_session(
                "guest-1".to_string(),
                hs1,
                hrx1,
                LinkPathKind::DirectIpv4,
                "127.0.0.1:1".to_string(),
            )
            .await;
        assert_eq!(ge1.session_gen, 1);
        assert_eq!(he1.session_gen, 1);

        // Give guest UDP listener a moment to bind.
        let guest_bound_addr = {
            let mut found = None;
            for _ in 0..40 {
                if let Some((sock, _)) = guest_mgr
                    .guest_udp_clients
                    .read()
                    .await
                    .get(&rule_idx)
                    .cloned()
                {
                    found = Some(sock.local_addr().unwrap());
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            found.expect("guest UDP listener should bind")
        };
        assert_eq!(guest_bound_addr, guest_listen_addr);

        let local_client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        local_client
            .send_to(b"ping-1", guest_bound_addr)
            .await
            .unwrap();

        let mut buf = [0u8; 64];
        let (n, host_src_1) =
            tokio::time::timeout(Duration::from_secs(2), target_sock.recv_from(&mut buf))
                .await
                .expect("host target should receive ping-1")
                .unwrap();
        assert_eq!(&buf[..n], b"ping-1");

        target_sock.send_to(b"pong-1", host_src_1).await.unwrap();
        let (n, _) = tokio::time::timeout(Duration::from_secs(2), local_client.recv_from(&mut buf))
            .await
            .expect("guest client should receive pong-1")
            .unwrap();
        assert_eq!(&buf[..n], b"pong-1");

        let host_sock_port_1 = host_mgr
            .host_udp_sockets
            .read()
            .await
            .get(&("guest-1".to_string(), rule_idx))
            .expect("host UDP socket should exist")
            .socket
            .local_addr()
            .unwrap()
            .port();
        assert_eq!(host_sock_port_1, host_src_1.port());

        // Close session 1 on both sides to simulate a network roam / drop.
        ge1.session.close().await;
        he1.session.close().await;
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(guest_mgr.get_peer("host-1").await.is_none());
        assert!(host_mgr.get_peer("guest-1").await.is_none());

        // Both guest and host UDP sockets must still be preserved with the exact same local ports.
        let guest_bound_after_drop = guest_mgr
            .guest_udp_clients
            .read()
            .await
            .get(&rule_idx)
            .expect("guest UDP socket must survive roam")
            .0
            .local_addr()
            .unwrap();
        assert_eq!(guest_bound_after_drop, guest_listen_addr);

        let host_sock_after_drop = host_mgr
            .host_udp_sockets
            .read()
            .await
            .get(&("guest-1".to_string(), rule_idx))
            .expect("host UDP socket must survive roam")
            .socket
            .local_addr()
            .unwrap()
            .port();
        assert_eq!(host_sock_after_drop, host_src_1.port());

        // Rotate to session generation 2.
        let (a2, b2) = p2p_tunnel::in_memory_pair(
            p2p_tunnel::FaultConfig::default(),
            p2p_tunnel::FaultConfig::default(),
        );
        let (r3, r4) = tokio::join!(
            TunnelSession::connect_initiator(Arc::new(a2), tcfg.clone()),
            TunnelSession::accept_responder(Arc::new(b2), tcfg),
        );
        let (gs2, grx2) = r3.unwrap();
        let (hs2, hrx2) = r4.unwrap();
        let ge2 = guest_mgr
            .register_session(
                "host-1".to_string(),
                gs2,
                grx2,
                LinkPathKind::DirectIpv4,
                "127.0.0.1:2".to_string(),
            )
            .await;
        let he2 = host_mgr
            .register_session(
                "guest-1".to_string(),
                hs2,
                hrx2,
                LinkPathKind::DirectIpv4,
                "127.0.0.1:2".to_string(),
            )
            .await;
        assert_eq!(ge2.session_gen, 2);
        assert_eq!(he2.session_gen, 2);

        // Bidirectional UDP forwarding must immediately resume over the EXACT same bound ports.
        local_client
            .send_to(b"ping-2", guest_bound_addr)
            .await
            .unwrap();
        let (n, host_src_2) =
            tokio::time::timeout(Duration::from_secs(2), target_sock.recv_from(&mut buf))
                .await
                .expect("host target should receive ping-2 after session rotation")
                .unwrap();
        assert_eq!(&buf[..n], b"ping-2");
        assert_eq!(host_src_2, host_src_1);

        target_sock.send_to(b"pong-2", host_src_2).await.unwrap();
        let (n, _) = tokio::time::timeout(Duration::from_secs(2), local_client.recv_from(&mut buf))
            .await
            .expect("guest client should receive pong-2 after session rotation")
            .unwrap();
        assert_eq!(&buf[..n], b"pong-2");

        guest_mgr.shutdown().await;
        host_mgr.shutdown().await;
    }

    #[tokio::test]
    async fn late_punch_answer_and_duplicate_register_keep_alive_session() {
        let cfg = AgentConfig {
            device_id: "guest-1".to_string(),
            master_token: "tok".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        let tcfg = TunnelConfig {
            psk: mgr.psk,
            ..TunnelConfig::default()
        };

        let (a1, b1) = p2p_tunnel::in_memory_pair(
            p2p_tunnel::FaultConfig::default(),
            p2p_tunnel::FaultConfig::default(),
        );
        let (r1, r2) = tokio::join!(
            TunnelSession::connect_initiator(Arc::new(a1), tcfg.clone()),
            TunnelSession::accept_responder(Arc::new(b1), tcfg.clone()),
        );
        let (s1, rx1) = r1.unwrap();
        let (peer1, _prx1) = r2.unwrap();
        let e1 = mgr
            .register_session(
                "host-1".to_string(),
                s1,
                rx1,
                LinkPathKind::DirectIpv4,
                "127.0.0.1:1".to_string(),
            )
            .await;
        assert_eq!(e1.session_gen, 1);

        // A late/duplicate PunchAnswer without a matching pending offer must be
        // ignored immediately instead of restarting the live session.
        tokio::time::timeout(
            Duration::from_millis(300),
            mgr.handle_peer_candidates(
                "host-1".to_string(),
                "stale-answer".to_string(),
                true,
                vec!["127.0.0.1:9".to_string()],
                Vec::new(),
                "Cone".to_string(),
                1,
            ),
        )
        .await
        .expect("late PunchAnswer must not wait for a fresh handshake");
        let after_answer = mgr.get_peer("host-1").await.unwrap();
        assert!(Arc::ptr_eq(&e1, &after_answer));
        assert_eq!(after_answer.session_gen, 1);
        assert!(e1.is_alive());
        assert_eq!(mgr.next_session_gen.load(Ordering::Relaxed), 2);

        // Even a direct duplicate register_session call must not replace it.
        let (a2, b2) = p2p_tunnel::in_memory_pair(
            p2p_tunnel::FaultConfig::default(),
            p2p_tunnel::FaultConfig::default(),
        );
        let (r3, r4) = tokio::join!(
            TunnelSession::connect_initiator(Arc::new(a2), tcfg.clone()),
            TunnelSession::accept_responder(Arc::new(b2), tcfg),
        );
        let (s2, rx2) = r3.unwrap();
        let (peer2, _prx2) = r4.unwrap();
        let duplicate = mgr
            .register_session(
                "host-1".to_string(),
                s2,
                rx2,
                LinkPathKind::DirectIpv4,
                "127.0.0.1:2".to_string(),
            )
            .await;
        assert!(Arc::ptr_eq(&e1, &duplicate));
        assert_eq!(duplicate.session_gen, 1);
        assert!(e1.is_alive());
        assert_eq!(mgr.next_session_gen.load(Ordering::Relaxed), 2);

        peer2.close().await;
        peer1.close().await;
        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn ipv6_cooldown_blocks_ipv6_for_peer() {
        let cooldowns: Ipv6Cooldowns = Arc::new(RwLock::new(HashMap::new()));
        assert!(!is_ipv6_in_cooldown(&cooldowns, "peer-a").await);
        cooldowns.write().await.insert(
            "peer-a".to_string(),
            Instant::now() + Duration::from_secs(60),
        );
        assert!(is_ipv6_in_cooldown(&cooldowns, "peer-a").await);
        assert!(!is_ipv6_in_cooldown(&cooldowns, "peer-b").await);
    }

    #[tokio::test]
    async fn ipv4_only_and_disable_ipv6_refuse_ipv6_candidates() {
        assert_eq!(IPV6_FAILURE_COOLDOWN, Duration::from_secs(30));
        let v6: SocketAddr = "[::1]:45000".parse().unwrap();
        let v4: SocketAddr = "127.0.0.1:45000".parse().unwrap();

        // select_target_and_bind must NEVER fall back to offered_v6 when !prefer_ipv6 or !can_use_v6.
        assert!(select_target_and_bind(false, true, Some(v6), None).is_none());
        assert!(select_target_and_bind(true, false, Some(v6), None).is_none());
        assert!(select_target_and_bind(false, false, Some(v6), None).is_none());
        assert_eq!(
            select_target_and_bind(false, true, Some(v6), Some(v4)).map(|(a, _, k)| (a, k)),
            Some((v4, LinkPathKind::DirectIpv4))
        );
        // Only when IPv6 is allowed/preferred and IPv4 is unavailable may it pick offered_v6.
        assert_eq!(
            select_target_and_bind(true, true, Some(v6), None).map(|(a, _, k)| (a, k)),
            Some((v6, LinkPathKind::DirectIpv6))
        );

        // End-to-end check: TransportPreference::Ipv4Only suppresses IPv6-only PunchOffer completely.
        let cfg = AgentConfig {
            device_id: "host-v4only".to_string(),
            master_token: "tok".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        let (ws_tx, mut ws_rx) = mpsc::channel(8);
        mgr.set_ws_sender(Some(ws_tx)).await;
        mgr.apply_network_config(NetworkConfig {
            transport_pref: TransportPreference::Ipv4Only,
            ..NetworkConfig::default()
        })
        .await
        .unwrap();

        mgr.handle_peer_candidates(
            "guest-1".to_string(),
            "sess-v4only".to_string(),
            false,
            Vec::new(),
            vec![v6.to_string()],
            "none".to_string(),
            0,
        )
        .await;
        assert!(
            ws_rx.try_recv().is_err(),
            "Ipv4Only must refuse IPv6-only PunchOffer without sending PunchAnswer"
        );
        assert!(mgr.connected_peers().await.is_empty());

        // Also check disable_ipv6_discovery=true refuses IPv6-only PunchOffer even under Ipv6First.
        let cfg_disabled = AgentConfig {
            device_id: "host-no-v6".to_string(),
            master_token: "tok".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            disable_ipv6_discovery: true,
            ..AgentConfig::default()
        };
        let mgr_disabled = SessionManager::new(cfg_disabled).unwrap();
        let (ws_tx2, mut ws_rx2) = mpsc::channel(8);
        mgr_disabled.set_ws_sender(Some(ws_tx2)).await;
        mgr_disabled
            .handle_peer_candidates(
                "guest-1".to_string(),
                "sess-no-v6".to_string(),
                false,
                Vec::new(),
                vec![v6.to_string()],
                "none".to_string(),
                0,
            )
            .await;
        assert!(
            ws_rx2.try_recv().is_err(),
            "disable_ipv6_discovery must refuse IPv6-only PunchOffer"
        );

        // refresh_discovered_candidates suppresses cached/discovered IPv6 when Ipv4Only is active.
        *mgr.discovered_cache.write().await = Some(DiscoveredCandidates {
            nat_type: "cone".to_string(),
            port_step: 1,
            ipv4_candidates: vec!["203.0.113.10:40000".to_string()],
            ipv6_candidates: vec!["[2001:db8::1]:0".to_string()],
            updated_at: Instant::now(),
        });
        let refreshed = refresh_discovered_candidates(
            &mgr.config,
            &mgr.network_config,
            &mgr.discovered_cache,
            &mgr.controller_stun_addr,
            Some(&mgr.warm_pool),
            false,
        )
        .await;
        assert!(refreshed.ipv6_candidates.is_empty());
        assert_eq!(refreshed.ipv4_candidates, vec!["203.0.113.10:40000"]);
    }

    #[test]
    fn multi_ipv4_candidate_parsing_preserves_wan_and_lan_into_punch_config() {
        let wan: SocketAddr = "203.0.113.5:30000".parse().unwrap();
        let lan: SocketAddr = "192.168.1.50:55000".parse().unwrap();
        let raw = vec![
            wan.to_string(),
            lan.to_string(),
            wan.to_string(),
            "[2001:db8::1]:40000".to_string(),
            "not-an-addr".to_string(),
            "192.168.1.50:0".to_string(),
        ];

        let parsed = parse_ipv4_candidates(&raw);
        assert_eq!(parsed, vec![wan, lan]);

        // Advertised helper includes both WAN and LAN, deduplicates identical entries,
        // and still keeps LAN when STUN mapped is None.
        assert_eq!(
            collect_advertised_ipv4_candidates(Some(wan), Some(lan)),
            vec![wan.to_string(), lan.to_string()]
        );
        assert_eq!(
            collect_advertised_ipv4_candidates(Some(lan), Some(lan)),
            vec![lan.to_string()]
        );
        assert_eq!(
            collect_advertised_ipv4_candidates(None, Some(lan)),
            vec![lan.to_string()]
        );

        let local: SocketAddr = "0.0.0.0:41234".parse().unwrap();
        let punch_cfg =
            build_ipv4_punch_config(vec![local], vec![wan], parsed.clone(), true, 1, 1, 1, 256);
        assert_eq!(punch_cfg.remote_candidates, vec![wan, lan]);
        assert!(punch_cfg.punch_all_candidates);
        assert!(punch_cfg.target_all_remote_candidates);
        assert!(punch_cfg.learn_candidates);
        assert!(!punch_cfg.establish_on_request);
        assert_eq!(punch_cfg.predict_window, M13_PREDICT_WINDOW);
        assert_eq!(M13_DENSE_WINDOW_MAX, 256);
        assert_eq!(punch_cfg.dense_large_step_window, 256);

        let resp_cfg = build_ipv4_punch_config(vec![local], vec![wan], parsed, false, 1, 3, 1, 32);
        assert!(resp_cfg.establish_on_request);
        assert_eq!(resp_cfg.dense_large_step_window, M13_DENSE_WINDOW_MIN);
        assert_eq!(
            preferred_prebound_socket_count("Cone", Some("Cone")),
            PREBOUND_V4_SOCKETS_CONE
        );
        assert_eq!(
            preferred_prebound_socket_count("Cone", Some("RandomSymmetric")),
            PREBOUND_V4_SOCKETS_CONE
        );
        assert_eq!(
            preferred_prebound_socket_count("LinearSymmetric", None),
            PREBOUND_V4_SOCKETS_CONE
        );
        assert_eq!(
            preferred_prebound_socket_count("RandomSymmetric", Some("LinearSymmetric")),
            PREBOUND_V4_SOCKETS_SYMMETRIC
        );
        assert_eq!(
            adaptive_punch_timeout(NAT_CONE, NAT_CONE),
            PUNCH_ENGINE_FAST_TIMEOUT
        );
        assert_eq!(
            adaptive_punch_timeout(NAT_CONE, NAT_RANDOM_SYMMETRIC),
            PUNCH_ENGINE_SYMMETRIC_TIMEOUT
        );
    }

    #[test]
    fn lan_prioritization_path_classification_and_unknown_nat_fallback() {
        let wan: SocketAddr = "203.0.113.5:30000".parse().unwrap();
        let lan: SocketAddr = "192.168.1.50:55000".parse().unwrap();
        let other_lan: SocketAddr = "10.0.0.9:45000".parse().unwrap();
        let loopback: SocketAddr = "127.0.0.1:40000".parse().unwrap();
        let v6: SocketAddr = "[2001:db8::1]:40000".parse().unwrap();

        // Same /24 subnet prioritizes matching LAN private IP first; mismatched private IP goes after WAN.
        let (reordered, same_24) = prioritize_lan_candidates(
            vec![wan, other_lan, lan],
            &[],
            Some("192.168.1.10".parse().unwrap()),
        );
        assert!(same_24);
        assert_eq!(reordered, vec![lan, wan, other_lan]);

        // Sharing public WAN IPv4 with mismatched RFC1918 still puts mismatched private IP after WAN.
        let (reordered_wan, same_24_wan) = prioritize_lan_candidates(
            vec![wan, other_lan],
            &["203.0.113.5".parse().unwrap()],
            Some("172.16.0.5".parse().unwrap()),
        );
        assert!(!same_24_wan);
        assert_eq!(reordered_wan, vec![wan, other_lan]);

        // Campus multi-subnet LAN with shared public WAN: 10.23.128.229 prioritizes
        // 10.22.200.185 ahead of WAN, puts mismatched 192.168.1.2 AFTER WAN, and returns
        // same_lan = true so campus LAN takes the 0ms fast path.
        let campus_peer: SocketAddr = "10.22.200.185:42000".parse().unwrap();
        let onecloud_lan: SocketAddr = "192.168.1.2:42000".parse().unwrap();
        let (reordered_campus, same_24_campus) = prioritize_lan_candidates(
            vec![onecloud_lan, wan, campus_peer],
            &["203.0.113.5".parse().unwrap()],
            Some("10.23.128.229".parse().unwrap()),
        );
        assert!(same_24_campus);
        assert_eq!(reordered_campus, vec![campus_peer, wan, onecloud_lan]);

        // Path classification.
        assert_eq!(
            classify_established_path_kind(lan, true),
            LinkPathKind::DirectLan
        );
        assert_eq!(
            classify_established_path_kind(v6, false),
            LinkPathKind::DirectIpv6
        );
        assert_eq!(
            classify_established_path_kind(wan, true),
            LinkPathKind::PunchIpv4
        );
        assert_eq!(
            classify_established_path_kind(wan, false),
            LinkPathKind::DirectIpv4
        );
        assert_eq!(
            classify_established_path_kind(loopback, false),
            LinkPathKind::DirectIpv4
        );

        // NAT_UNCLASSIFIED conservatively maps to NAT_RANDOM_SYMMETRIC so inconclusive NATs
        // always get birthday/spraying protection instead of non-spraying DirectConePunch.
        assert_eq!(effective_nat_for_punch("unknown"), NAT_RANDOM_SYMMETRIC);
        assert_eq!(effective_nat_for_punch("Cone"), NAT_CONE);
    }

    #[tokio::test]
    async fn ipv4_only_switch_closes_v6_sessions_preserves_nat_cache_and_emits_phases() {
        let cfg = AgentConfig {
            device_id: "guest-1".to_string(),
            master_token: "tok".to_string(),
            controller_url: "https://controller.invalid".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();

        *mgr.discovered_cache.write().await = Some(DiscoveredCandidates {
            nat_type: "LinearSymmeric".to_string(),
            port_step: 4,
            ipv4_candidates: vec!["203.0.113.10:40000".to_string()],
            ipv6_candidates: vec!["[2001:db8::1]:0".to_string()],
            updated_at: Instant::now(),
        });

        // Register a mock IPv6 session and an in-progress phase for another peer.
        let (a, b) = p2p_tunnel::in_memory_pair(
            p2p_tunnel::FaultConfig::default(),
            p2p_tunnel::FaultConfig::default(),
        );
        let tcfg = TunnelConfig {
            psk: mgr.psk,
            ..TunnelConfig::default()
        };
        let (r1, r2) = tokio::join!(
            TunnelSession::connect_initiator(Arc::new(a), tcfg.clone()),
            TunnelSession::accept_responder(Arc::new(b), tcfg),
        );
        let (s1, rx1) = r1.unwrap();
        let (peer1, _prx1) = r2.unwrap();
        mgr.register_session(
            "host-v6".to_string(),
            s1,
            rx1,
            LinkPathKind::DirectIpv6,
            "[2001:db8::2]:40000".to_string(),
        )
        .await;
        mgr.set_peer_phase(
            "host-v4",
            "punching_ipv4",
            LinkPathKind::PunchIpv4,
            "198.51.100.2:41000",
            "punching IPv4 (2 candidates)",
            true,
        )
        .await;

        let links_before = mgr.link_statuses().await;
        assert_eq!(links_before.len(), 2);
        assert_eq!(links_before[0].to_device_id, "host-v4");
        assert_eq!(links_before[0].state, "punching_ipv4");
        assert_eq!(links_before[0].attempt_count, 1);
        assert_eq!(links_before[1].to_device_id, "host-v6");
        assert_eq!(links_before[1].state, "connected");

        // Switch to Ipv4Only: IPv6 session must close immediately, nat_type must stay LinearSymmeric.
        mgr.apply_network_config(NetworkConfig {
            transport_pref: TransportPreference::Ipv4Only,
            ..NetworkConfig::default()
        })
        .await
        .unwrap();

        assert!(mgr.get_peer("host-v6").await.is_none());
        let cached = mgr.discovered_cache.read().await.clone().unwrap();
        assert_eq!(cached.nat_type, "LinearSymmeric");
        assert_eq!(cached.port_step, 4);
        assert!(cached.ipv6_candidates.is_empty());

        peer1.close().await;
        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn ghidra_timings_and_handoff_pair_merge() {
        assert_eq!(PREBOUND_V4_SOCKETS_CONE, 2);
        assert_eq!(PREBOUND_V4_SOCKETS_SYMMETRIC, 3);
        assert_eq!(PUNCH_ENGINE_SYMMETRIC_TIMEOUT, Duration::from_secs(16));
        assert_eq!(IPV4_HANDSHAKE_TIMEOUT, Duration::from_secs(6));
        assert_eq!(FAILED_PHASE_TTL, Duration::from_secs(2));

        let cfg = AgentConfig {
            device_id: "node-a".to_string(),
            master_token: "tok".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        let tcfg = mgr.tunnel_config().await;
        assert_eq!(tcfg.heartbeat_interval, Duration::from_millis(1000));
        assert_eq!(tcfg.idle_timeout, Duration::from_secs(15));
        assert!(tcfg.adaptive_udp_fec);

        let primary_peer: SocketAddr = "203.0.113.10:40000".parse().unwrap();
        let alt_peer: SocketAddr = "203.0.113.10:40001".parse().unwrap();
        let mut socks = Vec::new();
        for _ in 0..10 {
            socks.push(Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap()));
        }
        let established = vec![(Arc::clone(&socks[0]), alt_peer)];
        let merged = merge_handoff_pairs(established, &socks, primary_peer);
        assert_eq!(merged.len(), MAX_HANDOFF_UDP_PAIRS);
        assert_eq!(merged[0].1, alt_peer);
        assert_eq!(merged[1].1, primary_peer);
        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn happy_eyeballs_race_connects_via_ipv4_under_1s_when_ipv6_blackholes() {
        let cfg_init = AgentConfig {
            device_id: "guest-race".to_string(),
            master_token: "tok".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let cfg_resp = AgentConfig {
            device_id: "host-race".to_string(),
            master_token: "tok".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let init_mgr = Arc::new(SessionManager::new(cfg_init).unwrap());
        let resp_mgr = Arc::new(SessionManager::new(cfg_resp).unwrap());

        let resp_v4 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let resp_v4_addr = resp_v4.local_addr().unwrap();
        let init_v4 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let init_v4_addr = init_v4.local_addr().unwrap();

        // Blackholed IPv6 socket (no responder listening on it).
        let init_v6 = Arc::new(UdpSocket::bind("[::1]:0").await.unwrap());
        let dead_v6_sock = UdpSocket::bind("[::1]:0").await.unwrap();
        let blackhole_v6_addr = dead_v6_sock.local_addr().unwrap();
        drop(dead_v6_sock);

        let resp_mgr_task = Arc::clone(&resp_mgr);
        let resp_handle = tokio::spawn(async move {
            let transport: Arc<dyn TunnelTransport> =
                Arc::new(UdpTransport::single(resp_v4, init_v4_addr));
            let tcfg = resp_mgr_task.tunnel_config().await;
            let (sess, rx) = TunnelSession::accept_responder(transport, tcfg)
                .await
                .unwrap();
            resp_mgr_task
                .register_session(
                    "guest-race".to_string(),
                    sess,
                    rx,
                    LinkPathKind::DirectIpv4,
                    init_v4_addr.to_string(),
                )
                .await;
        });

        let session_id = "race-sess-1".to_string();
        init_mgr
            .insert_pending_offer_for_test(session_id.clone(), Some(init_v6), Some(init_v4))
            .await;

        let start = Instant::now();
        init_mgr
            .handle_peer_candidates(
                "host-race".to_string(),
                session_id,
                true,
                vec![resp_v4_addr.to_string()],
                vec![blackhole_v6_addr.to_string()],
                "cone".to_string(),
                1,
            )
            .await;
        let elapsed = start.elapsed();

        assert!(
            elapsed < Duration::from_secs(1),
            "Happy-Eyeballs race took too long: {elapsed:?}"
        );
        let entry = init_mgr
            .get_peer("host-race")
            .await
            .expect("should connect via IPv4 despite IPv6 blackhole");
        assert_eq!(entry.path_kind, LinkPathKind::DirectIpv4);
        assert!(
            !is_ipv6_in_cooldown(&init_mgr.ipv6_failed_until, "host-race").await,
            "parallel IPv6+IPv4 race must not ban IPv6 when IPv4 wins"
        );

        resp_handle.await.unwrap();
        init_mgr.shutdown().await;
        resp_mgr.shutdown().await;
    }

    #[test]
    fn wave19_should_initiate_punch_prefers_symmetric_over_cone() {
        assert_eq!(IN_FLIGHT_TTL, Duration::from_secs(30));
        // RandomSymmetric ALWAYS initiates to Cone regardless of alphabetical ID order.
        assert!(should_initiate_punch(
            "onecloud",
            "RandomSymmetric",
            "android-1aa16c3d",
            "Cone"
        ));
        assert!(!should_initiate_punch(
            "android-1aa16c3d",
            "Cone",
            "onecloud",
            "RandomSymmetric"
        ));
        assert!(should_initiate_punch(
            "onecloud",
            "RandomSymmeric",
            "win-home-host",
            "Cone"
        ));
        assert!(should_initiate_punch(
            "android-f3efc76a",
            "RandomSymmetric",
            "win-home-host",
            "Cone"
        ));
        // LinearSymmetric beats Cone; RandomSymmetric beats LinearSymmetric.
        assert!(should_initiate_punch(
            "z-peer",
            "LinearSymmetric",
            "a-peer",
            "Cone"
        ));
        assert!(should_initiate_punch(
            "z-peer",
            "RandomSymmetric",
            "a-peer",
            "LinearSymmetric"
        ));
        // Equal NAT falls back deterministically to alphabetical order, while unknown
        // local NAT defers against known Symmetric peers (avoiding cold-start backwards punch).
        assert!(should_initiate_punch("a-peer", "Cone", "z-peer", "Cone"));
        assert!(!should_initiate_punch("z-peer", "Cone", "a-peer", "Cone"));
        assert!(!should_initiate_punch(
            "a-peer",
            "unknown",
            "z-peer",
            "RandomSymmetric"
        ));
        assert!(should_initiate_punch("a-peer", "unknown", "z-peer", "Cone"));
    }

    #[tokio::test]
    async fn wave19_host_self_hijack_guard_blocks_conflicting_guest_udp_47999() {
        let cfg = AgentConfig {
            device_id: "win-home-host".to_string(),
            master_token: "tok".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();

        let self_rule = PortMappingRule {
            id: "moonlight-47999".to_string(),
            name: "Moonlight Control".to_string(),
            preset: None,
            source_device_id: "win-home-host".to_string(),
            target_device_id: "win-home-host".to_string(),
            proto: MappingProto::Udp,
            listen_addr: "127.0.0.1:47999".to_string(),
            target_addr: "127.0.0.1:47999".to_string(),
            enabled: true,
        };
        let net = NetworkConfig {
            port_mappings: vec![self_rule],
            ..NetworkConfig::default()
        };
        mgr.apply_network_config(net).await.unwrap();

        let (a, b) = p2p_tunnel::in_memory_pair(
            p2p_tunnel::FaultConfig::default(),
            p2p_tunnel::FaultConfig::default(),
        );
        let tcfg = TunnelConfig {
            psk: mgr.psk,
            ..TunnelConfig::default()
        };
        let (r1, r2) = tokio::join!(
            TunnelSession::connect_initiator(Arc::new(a), tcfg.clone()),
            TunnelSession::accept_responder(Arc::new(b), tcfg),
        );
        let (s1, rx1) = r1.unwrap();
        let (peer1, _prx1) = r2.unwrap();
        mgr.register_session(
            "win-home-host".to_string(),
            s1,
            rx1,
            LinkPathKind::DirectIpv4,
            "127.0.0.1:1".to_string(),
        )
        .await;

        assert!(
            !mgr.guest_forwarders
                .read()
                .await
                .contains_key("moonlight-47999"),
            "guest forwarder must NOT bind UDP 47999 when device hosts target UDP 47999"
        );
        peer1.close().await;
        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn wave19_three_way_race_connects_via_ipv4_under_200ms_when_ipv6_blackholes() {
        let cfg_init = AgentConfig {
            device_id: "guest-3way".to_string(),
            master_token: "tok".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let cfg_resp = AgentConfig {
            device_id: "host-3way".to_string(),
            master_token: "tok".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let init_mgr = Arc::new(SessionManager::new(cfg_init).unwrap());
        let resp_mgr = Arc::new(SessionManager::new(cfg_resp).unwrap());

        let resp_v4 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let resp_v4_addr = resp_v4.local_addr().unwrap();
        let init_v4 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let init_v4_addr = init_v4.local_addr().unwrap();

        let init_v6 = Arc::new(UdpSocket::bind("[::1]:0").await.unwrap());
        let dead_v6_sock = UdpSocket::bind("[::1]:0").await.unwrap();
        let blackhole_v6_addr = dead_v6_sock.local_addr().unwrap();
        drop(dead_v6_sock);

        let resp_mgr_task = Arc::clone(&resp_mgr);
        let resp_handle = tokio::spawn(async move {
            let transport: Arc<dyn TunnelTransport> =
                Arc::new(UdpTransport::single(resp_v4, init_v4_addr));
            let tcfg = resp_mgr_task.tunnel_config().await;
            let (sess, rx) = TunnelSession::accept_responder(transport, tcfg)
                .await
                .unwrap();
            resp_mgr_task
                .register_session(
                    "guest-3way".to_string(),
                    sess,
                    rx,
                    LinkPathKind::DirectIpv4,
                    init_v4_addr.to_string(),
                )
                .await;
        });

        let session_id = "race-3way-1".to_string();
        init_mgr
            .insert_pending_offer_for_test(session_id.clone(), Some(init_v6), Some(init_v4))
            .await;

        let start = Instant::now();
        init_mgr
            .handle_peer_candidates(
                "host-3way".to_string(),
                session_id,
                true,
                vec![resp_v4_addr.to_string()],
                vec![blackhole_v6_addr.to_string()],
                "cone".to_string(),
                1,
            )
            .await;
        let elapsed = start.elapsed();

        assert!(
            elapsed < Duration::from_millis(500),
            "3-way race took too long after 250ms IPv6 headstart: {elapsed:?}"
        );
        let entry = init_mgr
            .get_peer("host-3way")
            .await
            .expect("should connect via IPv4 despite IPv6 blackhole");
        assert_eq!(entry.path_kind, LinkPathKind::DirectIpv4);
        resp_handle.await.unwrap();
        init_mgr.shutdown().await;
        resp_mgr.shutdown().await;
    }

    #[test]
    fn wave20_direct_service_rule_ids_map_to_forwarder_indices_zero_and_one() {
        // scripts/ci/android_e2e_provision.py relies on these exact IDs so the
        // Android direct-service guest forwarders (rule_idx 0/1) match host_rule_map.
        let rules = vec![
            PortMappingRule {
                id: "wave20-direct-38259".to_string(),
                name: "wave20 background TCP probe".to_string(),
                preset: None,
                source_device_id: "ci-linux-host".to_string(),
                target_device_id: "ci-linux-host".to_string(),
                proto: MappingProto::Tcp,
                listen_addr: "127.0.0.1:47989".to_string(),
                target_addr: "127.0.0.1:47989".to_string(),
                enabled: true,
            },
            PortMappingRule {
                id: "wave20-direct-41399".to_string(),
                name: "wave20 background UDP probe".to_string(),
                preset: None,
                source_device_id: "ci-linux-host".to_string(),
                target_device_id: "ci-linux-host".to_string(),
                proto: MappingProto::Udp,
                listen_addr: "127.0.0.1:47999".to_string(),
                target_addr: "127.0.0.1:47999".to_string(),
                enabled: true,
            },
        ];
        let indices = assign_rule_indices(&rules);
        assert_eq!(indices.get("wave20-direct-38259"), Some(&0));
        assert_eq!(indices.get("wave20-direct-41399"), Some(&1));
    }

    #[test]
    fn wave20b_cgnat_5g_does_not_misclassify_as_campus_lan() {
        // 5G carrier CGNAT (10.2.71.203, WAN 14.31.160.35) vs Campus Wi-Fi
        // (10.23.128.229, WAN 203.0.113.5): different public WANs MUST NOT be treated
        // as same_lan, and public WAN 14.31.160.35 MUST come FIRST.
        let five_g_lan: SocketAddr = "10.2.71.203:45000".parse().unwrap();
        let five_g_wan: SocketAddr = "14.31.160.35:51000".parse().unwrap();
        let (ordered_5g, same_lan_5g) = prioritize_lan_candidates(
            vec![five_g_lan, five_g_wan],
            &["203.0.113.5".parse().unwrap()],
            Some("10.23.128.229".parse().unwrap()),
        );
        assert!(
            !same_lan_5g,
            "5G 10.2.x.x with different public WAN must not be classified as same_lan"
        );
        assert_eq!(ordered_5g, vec![five_g_wan, five_g_lan]);

        // Real campus multi-subnet LAN (10.22.200.185 vs 10.23.128.229) with SHARED
        // public WAN (203.0.113.5) MUST be classified as same_lan with LAN FIRST.
        let campus_peer: SocketAddr = "10.22.200.185:42000".parse().unwrap();
        let campus_wan: SocketAddr = "203.0.113.5:52000".parse().unwrap();
        let (ordered_campus, same_lan_campus) = prioritize_lan_candidates(
            vec![campus_wan, campus_peer],
            &["203.0.113.5".parse().unwrap()],
            Some("10.23.128.229".parse().unwrap()),
        );
        assert!(
            same_lan_campus,
            "campus 10.22.x.x <-> 10.23.x.x sharing public WAN must be same_lan"
        );
        assert_eq!(ordered_campus, vec![campus_peer, campus_wan]);
    }

    #[tokio::test]
    async fn wave21_reconcile_skips_offline_known_peer_without_consuming_warm_pool_or_offering() {
        let cfg = AgentConfig {
            device_id: "aaa-active".to_string(),
            master_token: "tok".to_string(),
            controller_url: "https://controller.invalid".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.warm_pool().stop();
        let warm_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let warm_addr = warm_sock.local_addr().unwrap();
        mgr.warm_pool()
            .insert_for_test(Arc::clone(&warm_sock), warm_addr);
        assert_eq!(mgr.warm_pool().len(), 1);

        let net = NetworkConfig {
            members: vec![p2p_proto::MemberConfig {
                device_id: "zzz-offline".to_string(),
                name: "offline-peer".to_string(),
                virtual_ip: None,
                shared_routes: Vec::new(),
                role_hint: None,
            }],
            ..NetworkConfig::default()
        };
        mgr.apply_network_config(net).await.unwrap();
        mgr.update_peer_endpoints(vec![PeerEndpointInfo {
            device_id: "zzz-offline".to_string(),
            nat_type: "Cone".to_string(),
            port_step: 1,
            ipv4_candidates: vec!["203.0.113.9:40000".to_string()],
            ipv6_candidates: Vec::new(),
            online: false,
        }])
        .await;
        assert!(should_initiate_punch(
            "aaa-active",
            "unknown",
            "zzz-offline",
            "Cone"
        ));
        mgr.set_peer_phase(
            "zzz-offline",
            "discovering",
            LinkPathKind::Unknown,
            "",
            "stale discovering phase",
            true,
        )
        .await;

        let (ws_tx, mut ws_rx) = mpsc::channel(8);
        mgr.set_ws_sender(Some(ws_tx)).await;
        mgr.reconcile_peers().await;

        assert!(
            ws_rx.try_recv().is_err(),
            "offline peer must not receive a PunchOffer"
        );
        assert_eq!(
            mgr.warm_pool().len(),
            1,
            "offline peer must not consume warm_pool sockets"
        );
        assert!(mgr.warm_pool().peek_mapped_addrs().contains(&warm_addr));
        assert!(
            mgr.peer_phases.read().await.get("zzz-offline").is_none(),
            "stale discovering phase must be removed for offline peer"
        );
        assert!(mgr.in_flight_session_ids_for_test().await.is_empty());
        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn wave21_reconcile_still_offers_peer_missing_from_known_peers() {
        let cfg = AgentConfig {
            device_id: "aaa-active".to_string(),
            master_token: "tok".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        let net = NetworkConfig {
            members: vec![p2p_proto::MemberConfig {
                device_id: "zzz-legacy".to_string(),
                name: "legacy-peer".to_string(),
                virtual_ip: None,
                shared_routes: Vec::new(),
                role_hint: None,
            }],
            ..NetworkConfig::default()
        };
        mgr.apply_network_config(net).await.unwrap();
        let (ws_tx, mut ws_rx) = mpsc::channel(8);
        mgr.set_ws_sender(Some(ws_tx)).await;

        mgr.reconcile_peers().await;

        match ws_rx.try_recv() {
            Ok(AgentToController::PunchOffer { to_device_id, .. }) => {
                assert_eq!(to_device_id, "zzz-legacy");
            }
            other => panic!("expected PunchOffer for legacy unknown peer, got {other:?}"),
        }
        mgr.shutdown().await;
    }

    #[test]
    fn wave22_ipv6_path_gate_skips_peer_without_ipv6_and_keeps_loopback_compat() {
        assert!(!ipv6_path_allowed(true, false, false, true, false, false));
        assert!(!ipv6_path_allowed(false, true, false, true, false, false));
        assert!(!ipv6_path_allowed(false, false, true, true, false, false));
        assert!(!ipv6_path_allowed(false, false, false, false, false, false));
        assert!(ipv6_path_allowed(false, false, false, true, false, false));
        assert!(ipv6_path_allowed(false, false, true, false, true, true));
        assert!(ipv6_path_allowed(false, false, false, false, true, true));
    }

    #[tokio::test]
    async fn wave22_reconcile_and_prepare_offer_skip_ipv6_when_known_peer_has_none() {
        let cfg = AgentConfig {
            device_id: "aaa-v6skip".to_string(),
            master_token: "tok".to_string(),
            controller_url: "https://controller.invalid".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.warm_pool().stop();
        *mgr.discovered_cache.write().await = Some(DiscoveredCandidates {
            nat_type: "cone".to_string(),
            port_step: 1,
            ipv4_candidates: vec!["203.0.113.10:40000".to_string()],
            ipv6_candidates: vec!["[2001:db8::1]:40000".to_string()],
            updated_at: Instant::now(),
        });
        for _ in 0..3 {
            let sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
            let addr = sock.local_addr().unwrap();
            mgr.warm_pool().insert_for_test(sock, addr);
        }
        mgr.update_peer_endpoints(vec![PeerEndpointInfo {
            device_id: "zzz-peer".to_string(),
            nat_type: "Cone".to_string(),
            port_step: 1,
            ipv4_candidates: vec!["203.0.113.20:40000".to_string()],
            ipv6_candidates: Vec::new(),
            online: true,
        }])
        .await;

        let start = Instant::now();
        let ctx = mgr.reconcile_ctx();
        let (offer, _candidates, ipv6_candidates, _nat, _step) = ctx
            .prepare_offer(
                "zzz-peer",
                false,
                Some("2001:db8::1".parse().unwrap()),
                Some("Cone"),
            )
            .await
            .expect("offer should be prepared");
        assert!(
            start.elapsed() < Duration::from_millis(300),
            "prepare_offer took {:?}",
            start.elapsed()
        );
        assert!(
            offer.v6.is_none() && ipv6_candidates.is_empty(),
            "known online peer without IPv6 candidates must skip IPv6 socket bind"
        );

        let net = NetworkConfig {
            members: vec![p2p_proto::MemberConfig {
                device_id: "zzz-peer".to_string(),
                name: "no-v6-peer".to_string(),
                virtual_ip: None,
                shared_routes: Vec::new(),
                role_hint: None,
            }],
            ..NetworkConfig::default()
        };
        mgr.apply_network_config(net).await.unwrap();
        let (ws_tx, mut ws_rx) = mpsc::channel(8);
        mgr.set_ws_sender(Some(ws_tx)).await;
        for _ in 0..3 {
            let sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
            let addr = sock.local_addr().unwrap();
            mgr.warm_pool().insert_for_test(sock, addr);
        }

        let start = Instant::now();
        mgr.reconcile_peers().await;
        assert!(
            start.elapsed() < Duration::from_millis(500),
            "reconcile with IPv6-incapable peer took {:?}",
            start.elapsed()
        );
        match ws_rx.try_recv() {
            Ok(AgentToController::PunchOffer {
                to_device_id,
                candidates,
                ipv6_candidates,
                ..
            }) => {
                assert_eq!(to_device_id, "zzz-peer");
                assert!(!candidates.is_empty());
                assert!(ipv6_candidates.is_empty());
            }
            other => panic!("expected IPv4-only PunchOffer, got {other:?}"),
        }
        let phases = mgr.peer_phases.read().await;
        let phase = phases.get("zzz-peer").expect("phase reported");
        assert_eq!(phase.state, "discovering");
        assert!(
            !phase.phase_detail.contains("IPv6"),
            "must not advertise an IPv6 phase for an IPv6-incapable peer: {}",
            phase.phase_detail
        );
        drop(phases);
        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn wave22_true_three_way_lan_race_wins_instantly_without_socket_sharing() {
        let Some(local_lan_ip) = discovery::discover_local_ipv4() else {
            eprintln!("skipping LAN race test: host has no non-loopback IPv4 interface");
            return;
        };
        let cfg = AgentConfig {
            device_id: "guest-lan-race".to_string(),
            master_token: "tok".to_string(),
            controller_url: "https://controller.invalid".to_string(),
            ..AgentConfig::default()
        };
        let mgr = Arc::new(SessionManager::new(cfg).unwrap());
        mgr.warm_pool().stop();
        mgr.apply_network_config(NetworkConfig {
            transport_pref: TransportPreference::Ipv6First,
            ..NetworkConfig::default()
        })
        .await
        .unwrap();

        let resp_sock = Arc::new(UdpSocket::bind("0.0.0.0:0").await.unwrap());
        let resp_lan_addr = SocketAddr::new(
            IpAddr::V4(local_lan_ip),
            resp_sock.local_addr().unwrap().port(),
        );
        let init_lan = Arc::new(UdpSocket::bind("0.0.0.0:0").await.unwrap());
        let init_lan_addr = SocketAddr::new(
            IpAddr::V4(local_lan_ip),
            init_lan.local_addr().unwrap().port(),
        );
        let init_v4 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let init_v6 = Arc::new(UdpSocket::bind("[::1]:0").await.unwrap());
        let dead_v6 = UdpSocket::bind("[::1]:0").await.unwrap();
        let blackhole_v6 = dead_v6.local_addr().unwrap();
        drop(dead_v6);

        let session_id = "three-way-lan-session".to_string();
        mgr.insert_pending_offer_with_lan_for_test(
            session_id.clone(),
            Some(Arc::clone(&init_v6)),
            Some(Arc::clone(&init_v4)),
            Some(Arc::clone(&init_lan)),
        )
        .await;
        {
            let guard = mgr.pending_offers.read().await;
            let offer = guard.get(&session_id).expect("pending offer");
            let lan = offer.lan_socket.as_ref().expect("independent LAN socket");
            let v4 = offer.v4_sockets.first().expect("WAN socket");
            let v6 = offer.v6.as_ref().expect("IPv6 socket");
            assert!(!Arc::ptr_eq(lan, v4));
            assert!(!Arc::ptr_eq(lan, v6));
            assert!(!Arc::ptr_eq(v4, v6));
            assert_ne!(
                lan.local_addr().unwrap().port(),
                v4.local_addr().unwrap().port()
            );
        }

        let psk = mgr.psk;
        let resp_task = tokio::spawn(async move {
            let transport: Arc<dyn TunnelTransport> =
                Arc::new(UdpTransport::single(resp_sock, init_lan_addr));
            let tcfg = TunnelConfig {
                psk,
                handshake_timeout: Duration::from_secs(5),
                ..TunnelConfig::default()
            };
            let (session, _rx) = TunnelSession::accept_responder(transport, tcfg)
                .await
                .expect("LAN responder handshake");
            session
        });

        let start = Instant::now();
        mgr.handle_peer_candidates(
            "host-lan-race".to_string(),
            session_id,
            true,
            vec![resp_lan_addr.to_string(), "203.0.113.10:40000".to_string()],
            vec![blackhole_v6.to_string()],
            "Cone".to_string(),
            1,
        )
        .await;
        let elapsed = start.elapsed();
        assert!(
            elapsed < Duration::from_millis(300),
            "LAN must win the three-way race quickly, took {elapsed:?}"
        );
        let entry = mgr
            .get_peer("host-lan-race")
            .await
            .expect("LAN session should establish");
        assert_eq!(entry.path_kind, LinkPathKind::DirectLan);
        assert_eq!(entry.peer_endpoint, resp_lan_addr.to_string());
        let _resp_session = tokio::time::timeout(Duration::from_secs(2), resp_task)
            .await
            .expect("LAN responder should complete")
            .expect("LAN responder task");
        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn wave22_handle_network_change_clears_caches_sessions_and_in_flight() {
        let cfg = AgentConfig {
            device_id: "guest-netchange".to_string(),
            master_token: "tok".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        let tcfg = TunnelConfig {
            psk: mgr.psk,
            ..TunnelConfig::default()
        };
        let (a, b) = p2p_tunnel::in_memory_pair(
            p2p_tunnel::FaultConfig::default(),
            p2p_tunnel::FaultConfig::default(),
        );
        let (r1, r2) = tokio::join!(
            TunnelSession::connect_initiator(Arc::new(a), tcfg.clone()),
            TunnelSession::accept_responder(Arc::new(b), tcfg),
        );
        let (s1, rx1) = r1.unwrap();
        let (peer1, _prx1) = r2.unwrap();
        mgr.register_session(
            "host-old".to_string(),
            s1,
            rx1,
            LinkPathKind::DirectIpv4,
            "127.0.0.1:1".to_string(),
        )
        .await;
        *mgr.discovered_cache.write().await = Some(DiscoveredCandidates {
            nat_type: "cone".to_string(),
            port_step: 1,
            ipv4_candidates: vec!["203.0.113.10:40000".to_string()],
            ipv6_candidates: vec!["[2001:db8::1]:0".to_string()],
            updated_at: Instant::now(),
        });
        mgr.in_flight_peers.write().await.insert(
            "host-old".to_string(),
            InFlightPunchMeta::outbound("old-session".to_string(), Instant::now()),
        );
        let old_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        mgr.insert_pending_offer_for_test(
            "guest-netchange-host-old-old".to_string(),
            None,
            Some(old_sock),
        )
        .await;
        mgr.ipv6_failed_until.write().await.insert(
            "host-old".to_string(),
            Instant::now() + Duration::from_secs(60),
        );
        mgr.set_peer_phase(
            "host-old",
            "discovering",
            LinkPathKind::Unknown,
            "",
            "stale phase before network change",
            true,
        )
        .await;
        let _ = tokio::time::timeout(
            Duration::from_millis(50),
            mgr.link_report_notify().notified(),
        )
        .await;

        mgr.handle_network_change().await;

        assert!(mgr.discovered_cache.read().await.is_none());
        assert!(mgr.pending_offer_session_ids_for_test().await.is_empty());
        assert!(mgr.in_flight_session_ids_for_test().await.is_empty());
        assert!(mgr.peer_phases.read().await.is_empty());
        assert!(!is_ipv6_in_cooldown(&mgr.ipv6_failed_until, "host-old").await);
        assert!(mgr.get_peer("host-old").await.is_none());
        assert!(mgr.connected_peers().await.is_empty());
        assert!(
            tokio::time::timeout(
                Duration::from_millis(100),
                mgr.link_report_notify().notified()
            )
            .await
            .is_ok(),
            "link_report_notify must be woken"
        );
        assert!(
            tokio::time::timeout(
                Duration::from_millis(100),
                mgr.heartbeat_notify().notified()
            )
            .await
            .is_ok(),
            "heartbeat_notify must be woken"
        );
        peer1.close().await;
        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn wave22_update_peer_endpoints_cleans_offline_phases_and_in_flight() {
        let cfg = AgentConfig {
            device_id: "guest-offline".to_string(),
            master_token: "tok".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.set_peer_phase(
            "zzz-offline",
            "discovering",
            LinkPathKind::Unknown,
            "",
            "stale discovering phase",
            true,
        )
        .await;
        mgr.in_flight_peers.write().await.insert(
            "zzz-offline".to_string(),
            InFlightPunchMeta::outbound(
                "guest-offline-zzz-offline-abcd".to_string(),
                Instant::now(),
            ),
        );
        let sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        mgr.insert_pending_offer_for_test(
            "guest-offline-zzz-offline-abcd".to_string(),
            None,
            Some(sock),
        )
        .await;
        mgr.update_peer_endpoints(vec![PeerEndpointInfo {
            device_id: "zzz-offline".to_string(),
            nat_type: "Cone".to_string(),
            port_step: 1,
            ipv4_candidates: vec!["203.0.113.9:40000".to_string()],
            ipv6_candidates: Vec::new(),
            online: false,
        }])
        .await;
        assert!(
            mgr.peer_phases.read().await.get("zzz-offline").is_none(),
            "offline push must clean stale discovering phase immediately"
        );
        assert!(mgr.in_flight_session_ids_for_test().await.is_empty());
        assert!(mgr.pending_offer_session_ids_for_test().await.is_empty());

        mgr.update_peer_endpoints(vec![PeerEndpointInfo {
            device_id: "yyy-peer".to_string(),
            nat_type: "Cone".to_string(),
            port_step: 1,
            ipv4_candidates: vec!["203.0.113.11:40000".to_string()],
            ipv6_candidates: Vec::new(),
            online: true,
        }])
        .await;
        assert!(mgr.known_peers.read().await.get("yyy-peer").unwrap().online);
        mgr.set_peer_phase(
            "yyy-peer",
            "discovering",
            LinkPathKind::Unknown,
            "",
            "stale discovering phase",
            true,
        )
        .await;
        mgr.in_flight_peers.write().await.insert(
            "yyy-peer".to_string(),
            InFlightPunchMeta::outbound(
                "guest-offline-yyy-peer-abcd".to_string(),
                Instant::now(),
            ),
        );
        mgr.update_peer_endpoints(Vec::new()).await;
        assert!(
            !mgr.known_peers.read().await.get("yyy-peer").unwrap().online,
            "peers missing from a full snapshot must be marked offline"
        );
        assert!(
            mgr.peer_phases.read().await.get("yyy-peer").is_none(),
            "full-sync offline peer must drop stale discovering phase"
        );
        assert!(mgr.in_flight_session_ids_for_test().await.is_empty());
        mgr.shutdown().await;
    }

    #[test]
    fn wave22_ipv6_degradation_requires_age_and_three_consecutive_bad_samples() {
        assert!(!should_mark_ipv6_degraded(9, 50.0, 900.0, 3));
        assert!(!should_mark_ipv6_degraded(10, 4.9, 179.0, 3));
        assert!(!should_mark_ipv6_degraded(10, 50.0, 900.0, 2));
        assert!(should_mark_ipv6_degraded(10, 5.0, 0.0, 3));
        assert!(should_mark_ipv6_degraded(10, 0.0, 180.0, 3));
        assert_eq!(TUNNEL_HEARTBEAT_INTERVAL, Duration::from_millis(1000));
        assert_eq!(TUNNEL_IDLE_TIMEOUT, Duration::from_secs(15));
        assert_eq!(ZOMBIE_SESSION_RX_STALE, Duration::from_millis(5000));
        assert_eq!(HAPPY_EYEBALLS_WAN_HEADSTART, Duration::from_millis(180));
    }

    #[test]
    fn wave31_ipv6_warmup_schedule_is_front_loaded_and_bounded() {
        let total_packets = IPV6_WARMUP_INTERVALS_MS.len() + 1;
        let total_span_ms: u64 = IPV6_WARMUP_INTERVALS_MS.iter().sum();
        assert_eq!(total_packets, 10);
        assert_eq!(total_span_ms, 900);
        assert!(IPV6_WARMUP_INTERVALS_MS[0] < *IPV6_WARMUP_INTERVALS_MS.last().unwrap());
    }

    #[tokio::test]
    async fn wave31_ipv6_warmup_guard_aborts_on_drop_without_leaking_packets() {
        let rx = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target = rx.local_addr().unwrap();
        let tx = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());

        let guard = spawn_ipv6_simultaneous_open_warmup(tx, target);
        let mut buf = [0u8; 32];
        let (n, _) = tokio::time::timeout(Duration::from_millis(300), rx.recv_from(&mut buf))
            .await
            .expect("first warmup packet should arrive")
            .unwrap();
        assert_eq!(&buf[..n], IPV6_WARMUP_MAGIC);

        // Dropping the guard must immediately abort the spawned warmup loop.
        drop(guard);
        // Drain any datagram already queued in the OS socket buffer before drop took effect.
        tokio::time::sleep(Duration::from_millis(15)).await;
        while rx.try_recv_from(&mut buf).is_ok() {}

        let mut extra = 0usize;
        let deadline = tokio::time::Instant::now() + Duration::from_millis(220);
        while let Ok(Ok(_)) = tokio::time::timeout_at(deadline, rx.recv_from(&mut buf)).await {
            extra += 1;
        }
        assert_eq!(
            extra, 0,
            "warmup guard should abort on drop without leaking remaining packets, got {extra} extra"
        );
    }

    #[test]
    fn wave24b_ipv6_degradation_suppressed_when_both_peers_symmetric_nat() {
        assert!(!should_fallback_ipv6_degraded(
            30,
            60.0,
            900.0,
            5,
            "random_symmetric",
            "random_symmetric"
        ));
        assert!(!should_fallback_ipv6_degraded(
            30,
            60.0,
            900.0,
            5,
            "linear_symmetric",
            "random_symmetric"
        ));
        assert!(should_fallback_ipv6_degraded(
            30,
            60.0,
            900.0,
            3,
            "random_symmetric",
            "cone"
        ));
        assert!(should_fallback_ipv6_degraded(
            30,
            60.0,
            900.0,
            3,
            "cone",
            "random_symmetric"
        ));
        assert!(should_fallback_ipv6_degraded(
            30,
            60.0,
            900.0,
            3,
            "unknown",
            "random_symmetric"
        ));
    }

    #[tokio::test]
    async fn fast_race02_dual_egress_campus_lan_splits_and_sorts_and_wins_three_way() {
        let local_ip = "10.23.128.229".parse::<Ipv4Addr>().unwrap();
        let local_wan = ["203.0.113.5".parse::<IpAddr>().unwrap()];
        let same_24: SocketAddr = "10.23.128.10:40001".parse().unwrap();
        let same_16: SocketAddr = "10.23.100.5:40002".parse().unwrap();
        let same_block: SocketAddr = "10.22.200.185:40003".parse().unwrap();
        let other_rfc1918: SocketAddr = "192.168.1.2:40004".parse().unwrap();
        let peer_wan: SocketAddr = "198.51.100.42:51000".parse().unwrap();

        let (lan, wan) = split_lan_wan_targets(
            vec![other_rfc1918, peer_wan, same_block, same_16, same_24],
            &local_wan,
            Some(local_ip),
        );
        assert_eq!(
            lan,
            vec![same_24, same_16, same_block],
            "all same-RFC1918 private IPs must enter lan_targets sorted same_24 > same_16 > same_rfc1918 even with different public WANs"
        );
        assert_eq!(
            wan,
            vec![peer_wan, other_rfc1918],
            "public IPv4 must stay first in wan_targets followed by non-matching private fallbacks"
        );

        // Verify three-way race lets LAN win immediately while IPv6 and WAN are blocked/pending.
        let init_lan = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let resp_lan = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let init_addr = init_lan.local_addr().unwrap();
        let resp_addr = resp_lan.local_addr().unwrap();
        let psk = [0x42u8; 32];

        let resp_task = tokio::spawn(async move {
            let t: Arc<dyn TunnelTransport> = Arc::new(UdpTransport::single(resp_lan, init_addr));
            TunnelSession::accept_responder(
                t,
                TunnelConfig {
                    psk,
                    handshake_timeout: Duration::from_secs(4),
                    ..TunnelConfig::default()
                },
            )
            .await
            .expect("LAN responder")
        });

        type TestRaceOut = Result<
            (
                TunnelSession,
                mpsc::Receiver<IncomingStreamEvent>,
                LinkPathKind,
                SocketAddr,
            ),
            TunnelError,
        >;
        type TestRaceFut = std::pin::Pin<Box<dyn std::future::Future<Output = TestRaceOut> + Send>>;

        let start = Instant::now();
        let lan_fut = Some(async move {
            let t: Arc<dyn TunnelTransport> = Arc::new(UdpTransport::single(init_lan, resp_addr));
            TunnelSession::connect_initiator(
                t,
                TunnelConfig {
                    psk,
                    handshake_timeout: Duration::from_secs(4),
                    ..TunnelConfig::default()
                },
            )
            .await
            .map(|(s, rx)| (s, rx, LinkPathKind::DirectLan, resp_addr))
        });
        let v6_fut: Option<TestRaceFut> = Some(Box::pin(async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            Err(TunnelError::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "simulated v6 blackhole",
            )))
        }));
        let wan_fut: Option<TestRaceFut> = Some(Box::pin(async {
            tokio::time::sleep(Duration::from_secs(5)).await;
            Err(TunnelError::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "simulated wan delay",
            )))
        }));

        let (_sess, _rx, kind, won_addr, _v6_lost) = race_three_way(lan_fut, v6_fut, wan_fut)
            .await
            .expect("LAN must win three-way race");
        let elapsed = start.elapsed();
        assert_eq!(kind, LinkPathKind::DirectLan);
        assert_eq!(won_addr, resp_addr);
        assert!(
            elapsed < Duration::from_millis(500),
            "LAN three-way race took {elapsed:?}, expected <500ms"
        );
        let _ = resp_task.await;
    }

    #[tokio::test]
    async fn fast_race02_5g_cgnat_lan_probe_does_not_block_wan_0ms_race() {
        // 5G CGNAT (10.2.71.203) vs Campus (10.23.128.229): split puts 10.2.x.x in lan_targets
        // and public WAN in wan_targets; when LAN stalls, WAN wins immediately with 0ms headstart.
        let (lan, wan) = split_lan_wan_targets(
            vec![
                "10.2.71.203:45000".parse().unwrap(),
                "198.51.100.77:52000".parse().unwrap(),
            ],
            &["203.0.113.5".parse().unwrap()],
            Some("10.23.128.229".parse().unwrap()),
        );
        assert_eq!(lan, vec!["10.2.71.203:45000".parse().unwrap()]);
        assert_eq!(wan, vec!["198.51.100.77:52000".parse().unwrap()]);

        let init_wan = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let resp_wan = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let init_addr = init_wan.local_addr().unwrap();
        let resp_addr = resp_wan.local_addr().unwrap();
        let psk = [0x55u8; 32];

        let resp_task = tokio::spawn(async move {
            let t: Arc<dyn TunnelTransport> = Arc::new(UdpTransport::single(resp_wan, init_addr));
            TunnelSession::accept_responder(
                t,
                TunnelConfig {
                    psk,
                    handshake_timeout: Duration::from_secs(4),
                    ..TunnelConfig::default()
                },
            )
            .await
            .expect("WAN responder")
        });

        type TestRaceOut = Result<
            (
                TunnelSession,
                mpsc::Receiver<IncomingStreamEvent>,
                LinkPathKind,
                SocketAddr,
            ),
            TunnelError,
        >;
        type TestRaceFut = std::pin::Pin<Box<dyn std::future::Future<Output = TestRaceOut> + Send>>;

        let start = Instant::now();
        let lan_fut: Option<TestRaceFut> = Some(Box::pin(async {
            tokio::time::sleep(Duration::from_secs(4)).await;
            Err(TunnelError::Io(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "5G CGNAT LAN unreachable",
            )))
        }));
        let v6_fut: Option<TestRaceFut> = None;
        let wan_fut = Some(async move {
            let t: Arc<dyn TunnelTransport> = Arc::new(UdpTransport::single(init_wan, resp_addr));
            TunnelSession::connect_initiator(
                t,
                TunnelConfig {
                    psk,
                    handshake_timeout: Duration::from_secs(4),
                    ..TunnelConfig::default()
                },
            )
            .await
            .map(|(s, rx)| (s, rx, LinkPathKind::DirectIpv4, resp_addr))
        });

        let (_sess, _rx, kind, won_addr, _v6_lost) = race_three_way(lan_fut, v6_fut, wan_fut)
            .await
            .expect("WAN must win without being blocked by LAN probe");
        let elapsed = start.elapsed();
        assert_eq!(kind, LinkPathKind::DirectIpv4);
        assert_eq!(won_addr, resp_addr);
        assert!(
            elapsed < Duration::from_millis(500),
            "WAN race blocked by LAN took {elapsed:?}, expected <500ms"
        );
        let _ = resp_task.await;
    }

    #[tokio::test]
    async fn fast_race02_prepare_offer_with_ipv6_and_empty_warm_pool_does_not_block_cold_stun() {
        let Some(global_v6) = discovery::discover_global_ipv6() else {
            eprintln!("skipping IPv6 offer latency test: host has no global IPv6 address");
            return;
        };
        let cfg = AgentConfig {
            device_id: "fast-init".to_string(),
            master_token: "tok".to_string(),
            controller_url: "https://controller.invalid".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.warm_pool().stop();
        assert_eq!(mgr.warm_pool().len(), 0);
        // Point controller STUN at a non-routable local blackhole port so cold STUN would stall.
        *mgr.controller_stun_addr.write().await = Some("192.0.2.1:3478".to_string());

        let ctx = mgr.reconcile_ctx();
        let start = Instant::now();
        let offer = ctx
            .prepare_offer("fast-peer", false, Some(global_v6), Some("cone"))
            .await
            .expect("offer must succeed with IPv6 even when warm_pool is empty");
        let elapsed = start.elapsed();
        assert!(!offer.2.is_empty(), "offer must include IPv6 candidate");
        assert!(
            elapsed < Duration::from_millis(1200),
            "prepare_offer with IPv6 and empty warm_pool stalled for {elapsed:?} (must not wait 2-4s cold STUN)"
        );
        mgr.shutdown().await;
    }

    #[test]
    fn fast_race02_cone_neighbor_ports_expand_public_v4_only() {
        let pub_addr: SocketAddr = "203.0.113.10:40000".parse().unwrap();
        let edge_low: SocketAddr = "203.0.113.11:1025".parse().unwrap();
        let edge_high: SocketAddr = "203.0.113.12:65534".parse().unwrap();
        let lan_addr: SocketAddr = "10.23.128.229:40000".parse().unwrap();
        let loop_addr: SocketAddr = "127.0.0.1:40000".parse().unwrap();
        let v6_addr: SocketAddr = "[2001:db8::1]:40000".parse().unwrap();

        let expanded = expand_cone_neighbor_ports(
            vec![
                pub_addr, pub_addr, edge_low, edge_high, lan_addr, loop_addr, v6_addr,
            ],
            NAT_CONE,
            NAT_CONE,
        );
        assert_eq!(expanded[0], pub_addr);
        for p in [39998u16, 39999, 40001, 40002] {
            assert!(expanded.contains(&SocketAddr::new(pub_addr.ip(), p)));
        }
        // Duplicate original removed.
        assert_eq!(expanded.iter().filter(|&&a| a == pub_addr).count(), 1);
        // Low boundary clamped to >= 1024.
        assert!(expanded.contains(&"203.0.113.11:1024".parse().unwrap()));
        assert!(!expanded.contains(&"203.0.113.11:1023".parse().unwrap()));
        assert!(expanded.contains(&"203.0.113.11:1026".parse().unwrap()));
        assert!(expanded.contains(&"203.0.113.11:1027".parse().unwrap()));
        // High boundary clamped to <= 65535.
        assert!(expanded.contains(&"203.0.113.12:65535".parse().unwrap()));
        assert!(expanded.contains(&"203.0.113.12:65533".parse().unwrap()));
        assert!(expanded.contains(&"203.0.113.12:65532".parse().unwrap()));
        // Non-public candidates NOT expanded.
        assert!(!expanded.contains(&"10.23.128.229:40001".parse().unwrap()));
        assert!(!expanded.contains(&"127.0.0.1:40001".parse().unwrap()));
        assert!(!expanded.contains(&"[2001:db8::1]:40001".parse().unwrap()));

        // Symmetric peer does NOT trigger Cone-Cone neighbor expansion.
        let sym_unchanged =
            expand_cone_neighbor_ports(vec![pub_addr], NAT_CONE, NAT_RANDOM_SYMMETRIC);
        assert_eq!(sym_unchanged, vec![pub_addr]);
    }

    #[tokio::test]
    async fn a1_known_peer_online_without_ipv6_requires_completed_discovery() {
        let known_peers: Arc<RwLock<HashMap<String, PeerEndpointInfo>>> =
            Arc::new(RwLock::new(HashMap::new()));
        // Unknown NAT + no IPv4 candidates => discovery hasn't finished, do NOT strip IPv6.
        known_peers.write().await.insert(
            "peer-cold".to_string(),
            PeerEndpointInfo {
                device_id: "peer-cold".to_string(),
                online: true,
                ipv4_candidates: Vec::new(),
                ipv6_candidates: Vec::new(),
                nat_type: "unknown".to_string(),
                port_step: 1,
            },
        );
        assert!(!known_peer_online_without_ipv6(&known_peers, "peer-cold").await);

        // Discovery completed via NAT type.
        known_peers.write().await.insert(
            "peer-nat".to_string(),
            PeerEndpointInfo {
                device_id: "peer-nat".to_string(),
                online: true,
                ipv4_candidates: Vec::new(),
                ipv6_candidates: Vec::new(),
                nat_type: "cone".to_string(),
                port_step: 1,
            },
        );
        assert!(known_peer_online_without_ipv6(&known_peers, "peer-nat").await);

        // Discovery completed via IPv4 candidates even if NAT is still unknown.
        known_peers.write().await.insert(
            "peer-v4".to_string(),
            PeerEndpointInfo {
                device_id: "peer-v4".to_string(),
                online: true,
                ipv4_candidates: vec!["203.0.113.5:12345".to_string()],
                ipv6_candidates: Vec::new(),
                nat_type: "unknown".to_string(),
                port_step: 1,
            },
        );
        assert!(known_peer_online_without_ipv6(&known_peers, "peer-v4").await);
    }

    #[tokio::test]
    async fn a2_reconcile_prunes_unanswered_pending_offer_and_in_flight_after_timeout() {
        assert_eq!(PENDING_OFFER_ANSWER_TIMEOUT, Duration::from_secs(6));
        assert_eq!(PENDING_OFFER_YIELD_AGE, Duration::from_secs(4));
        assert_eq!(FAST_STUN_TIMEOUT, Duration::from_millis(1_400));

        let cfg = AgentConfig {
            device_id: "init-a".to_string(),
            master_token: "tok".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        let (ws_tx, _ws_rx) = mpsc::channel(8);
        mgr.set_ws_sender(Some(ws_tx)).await;

        let stale_sid = "init-a-peer-b-stale".to_string();
        let sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        mgr.pending_offers.write().await.insert(
            stale_sid.clone(),
            PendingOffer {
                created_at: Instant::now() - Duration::from_secs(7),
                v6: None,
                v4_sockets: vec![sock],
                v4_advertised: Vec::new(),
                lan_socket: None,
            },
        );
        mgr.in_flight_peers.write().await.insert(
            "peer-b".to_string(),
            InFlightPunchMeta::outbound(stale_sid.clone(), Instant::now()),
        );

        // Fresh answered session (not in pending_offers) must survive reconcile pruning.
        let answered_sid = "init-a-peer-c-active".to_string();
        mgr.in_flight_peers.write().await.insert(
            "peer-c".to_string(),
            InFlightPunchMeta::outbound(answered_sid.clone(), Instant::now()),
        );

        mgr.reconcile_peers().await;

        assert!(!mgr.pending_offers.read().await.contains_key(&stale_sid));
        assert!(!mgr.in_flight_peers.read().await.contains_key("peer-b"));
        assert!(mgr.in_flight_peers.read().await.contains_key("peer-c"));
        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn a2_glare_resolution_is_antisymmetric_and_yields_stale_pending_offer() {
        let cfg = AgentConfig {
            device_id: "peer-z".to_string(),
            master_token: "tok".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        let old_sid = "peer-z-peer-a-old".to_string();
        let sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        mgr.pending_offers.write().await.insert(
            old_sid.clone(),
            PendingOffer {
                created_at: Instant::now(),
                v6: None,
                v4_sockets: vec![sock],
                v4_advertised: Vec::new(),
                lan_socket: None,
            },
        );
        mgr.in_flight_peers.write().await.insert(
            "peer-a".to_string(),
            InFlightPunchMeta::outbound(old_sid.clone(), Instant::now()),
        );

        // Because "peer-z" > "peer-a", glare MUST yield our pending offer immediately.
        mgr.handle_peer_candidates(
            "peer-a".to_string(),
            "peer-a-peer-z-new".to_string(),
            false,
            Vec::new(),
            Vec::new(),
            "cone".to_string(),
            1,
        )
        .await;
        assert!(!mgr.pending_offers.read().await.contains_key(&old_sid));
        mgr.shutdown().await;

        // Now test device_id < peer_id with a stale pending offer (> 4s): must yield.
        let cfg2 = AgentConfig {
            device_id: "peer-a".to_string(),
            master_token: "tok".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let mgr2 = SessionManager::new(cfg2).unwrap();
        let stale_sid = "peer-a-peer-z-stale".to_string();
        let sock2 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        mgr2.pending_offers.write().await.insert(
            stale_sid.clone(),
            PendingOffer {
                created_at: Instant::now() - Duration::from_secs(5),
                v6: None,
                v4_sockets: vec![sock2],
                v4_advertised: Vec::new(),
                lan_socket: None,
            },
        );
        mgr2.in_flight_peers.write().await.insert(
            "peer-z".to_string(),
            InFlightPunchMeta::outbound(stale_sid.clone(), Instant::now() - Duration::from_secs(5)),
        );
        mgr2.handle_peer_candidates(
            "peer-z".to_string(),
            "peer-z-peer-a-new".to_string(),
            false,
            Vec::new(),
            Vec::new(),
            "cone".to_string(),
            1,
        )
        .await;
        assert!(!mgr2.pending_offers.read().await.contains_key(&stale_sid));
        mgr2.shutdown().await;
    }

    #[tokio::test]
    async fn a2_a3_prepare_offer_does_not_fake_nat_none_and_peek_is_non_blocking() {
        let cfg = AgentConfig {
            device_id: "cold-node".to_string(),
            master_token: "tok".to_string(),
            controller_url: "https://controller.invalid".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.warm_pool().stop();
        *mgr.controller_stun_addr.write().await = Some("192.0.2.1:3478".to_string());

        let t0 = Instant::now();
        let peeked = peek_or_trigger_discovery(
            &mgr.config,
            &mgr.network_config,
            &mgr.discovered_cache,
            &mgr.controller_stun_addr,
            &mgr.discovery_in_flight,
            Some(mgr.warm_pool()),
        )
        .await;
        assert!(t0.elapsed() < Duration::from_millis(100));
        assert_eq!(peeked.nat_type, "unknown");
        assert_eq!(peeked.port_step, 1);

        if let Some(global_v6) = discovery::discover_global_ipv6() {
            let offer = mgr
                .reconcile_ctx()
                .prepare_offer("cold-peer", false, Some(global_v6), Some("cone"))
                .await
                .expect("offer must succeed");
            assert_ne!(
                offer.3, "none",
                "prepare_offer must not emit fake nat_type='none' just because v6_sock is bound"
            );
            assert_ne!(offer.4, 0, "prepare_offer must not emit fake port_step=0");
        }
        mgr.shutdown().await;
    }

    #[test]
    fn should_initiate_punch_skips_unknown_to_symmetric_cold_start() {
        assert!(!should_initiate_punch(
            "android",
            "unknown",
            "onecloud",
            "RandomSymmetric"
        ));
        assert!(!should_initiate_punch(
            "android",
            "unknown",
            "onecloud",
            "LinearSymmetric"
        ));
        assert!(should_initiate_punch(
            "android",
            "unknown",
            "win-home-host",
            "Cone"
        ));
    }

    #[tokio::test]
    async fn punch_offer_evicts_zombie_session_when_peer_reconnected() {
        let sock_a = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let sock_b = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let addr_a = sock_a.local_addr().unwrap();
        let addr_b = sock_b.local_addr().unwrap();
        let psk = [0x55u8; 32];
        let tr_a = Arc::new(p2p_tunnel::UdpTransport::single(sock_a, addr_b));
        let tr_b = Arc::new(p2p_tunnel::UdpTransport::single(sock_b, addr_a));
        let tcfg = TunnelConfig {
            psk,
            handshake_timeout: Duration::from_secs(3),
            heartbeat_interval: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(30),
            ..TunnelConfig::default()
        };
        let (ra, rb) = tokio::join!(
            TunnelSession::connect_initiator(tr_a, tcfg.clone()),
            TunnelSession::accept_responder(tr_b, tcfg),
        );
        let (sess_a, rx_a) = ra.unwrap();
        let (sess_b, _rx_b) = rb.unwrap();

        let cfg = AgentConfig {
            device_id: "node-a".to_string(),
            master_token: "tok".to_string(),
            controller_url: "http://127.0.0.1:9".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.warm_pool().stop();

        let entry = mgr
            .register_session(
                "peer-b".to_string(),
                sess_a,
                rx_a,
                LinkPathKind::DirectIpv4,
                addr_b.to_string(),
            )
            .await;

        // Simulate peer restart after session establishment.
        mgr.peer_reconnected_at
            .write()
            .await
            .insert("peer-b".to_string(), entry.established_at);

        mgr.handle_peer_candidates(
            "peer-b".to_string(),
            "peer-b-node-a-fresh".to_string(),
            false,
            Vec::new(),
            Vec::new(),
            "cone".to_string(),
            1,
        )
        .await;

        assert!(
            mgr.sessions.read().await.get("peer-b").is_none(),
            "zombie session must be evicted when peer_reconnected_at >= established_at"
        );
        sess_b.close().await;
        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn punch_offer_preserves_active_session_receiving_traffic() {
        let sock_a = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let sock_b = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let addr_a = sock_a.local_addr().unwrap();
        let addr_b = sock_b.local_addr().unwrap();
        let psk = [0x66u8; 32];
        let tr_a = Arc::new(p2p_tunnel::UdpTransport::single(sock_a, addr_b));
        let tr_b = Arc::new(p2p_tunnel::UdpTransport::single(sock_b, addr_a));
        let tcfg = TunnelConfig {
            psk,
            handshake_timeout: Duration::from_secs(3),
            heartbeat_interval: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(30),
            ..TunnelConfig::default()
        };
        let (ra, rb) = tokio::join!(
            TunnelSession::connect_initiator(tr_a, tcfg.clone()),
            TunnelSession::accept_responder(tr_b, tcfg),
        );
        let (sess_a, rx_a) = ra.unwrap();
        let (sess_b, _rx_b) = rb.unwrap();

        let cfg = AgentConfig {
            device_id: "node-a".to_string(),
            master_token: "tok".to_string(),
            controller_url: "http://127.0.0.1:9".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.warm_pool().stop();

        let entry = mgr
            .register_session(
                "peer-b".to_string(),
                sess_a,
                rx_a,
                LinkPathKind::DirectIpv4,
                addr_b.to_string(),
            )
            .await;

        assert!(entry.session.last_rx_elapsed() < ZOMBIE_SESSION_RX_STALE);

        mgr.handle_peer_candidates(
            "peer-b".to_string(),
            "peer-b-node-a-dup".to_string(),
            false,
            Vec::new(),
            Vec::new(),
            "cone".to_string(),
            1,
        )
        .await;

        let kept = mgr.sessions.read().await.get("peer-b").cloned();
        assert_eq!(
            kept.map(|e| e.session_gen),
            Some(entry.session_gen),
            "genuinely active session must be preserved on duplicate PunchOffer"
        );
        sess_b.close().await;
        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn punch_offer_evicts_established_session_past_glare_window() {
        let sock_a = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let sock_b = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let addr_a = sock_a.local_addr().unwrap();
        let addr_b = sock_b.local_addr().unwrap();
        let psk = [0x77u8; 32];
        let tr_a = Arc::new(p2p_tunnel::UdpTransport::single(sock_a, addr_b));
        let tr_b = Arc::new(p2p_tunnel::UdpTransport::single(sock_b, addr_a));
        let tcfg = TunnelConfig {
            psk,
            handshake_timeout: Duration::from_secs(3),
            heartbeat_interval: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(30),
            ..TunnelConfig::default()
        };
        let (ra, rb) = tokio::join!(
            TunnelSession::connect_initiator(tr_a, tcfg.clone()),
            TunnelSession::accept_responder(tr_b, tcfg),
        );
        let (sess_a, rx_a) = ra.unwrap();
        let (sess_b, _rx_b) = rb.unwrap();

        let cfg = AgentConfig {
            device_id: "node-a".to_string(),
            master_token: "tok".to_string(),
            controller_url: "http://127.0.0.1:9".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.warm_pool().stop();

        let entry = mgr
            .register_session(
                "peer-b".to_string(),
                sess_a,
                rx_a,
                LinkPathKind::DirectIpv4,
                addr_b.to_string(),
            )
            .await;

        let session_gen = entry.session_gen;
        assert!(entry.established_at.elapsed() < OFFER_GLARE_PROTECTION_WINDOW);
        assert!(entry.session.last_rx_elapsed() < ZOMBIE_SESSION_RX_STALE);

        // Fresh session (< 2s old) with recent RX must ignore a simultaneous-glare duplicate.
        mgr.handle_peer_candidates(
            "peer-b".to_string(),
            "peer-b-node-a-glare".to_string(),
            false,
            Vec::new(),
            Vec::new(),
            "cone".to_string(),
            1,
        )
        .await;
        assert_eq!(
            mgr.sessions.read().await.get("peer-b").map(|e| e.session_gen),
            Some(session_gen),
            "fresh session within OFFER_GLARE_PROTECTION_WINDOW must ignore glare duplicate"
        );

        // Drop our local Arc clone so we can unwrap and age `established_at` beyond the glare window.
        drop(entry);
        {
            let mut sessions = mgr.sessions.write().await;
            let removed = sessions.remove("peer-b").unwrap();
            let mut owned = match Arc::try_unwrap(removed) {
                Ok(entry) => entry,
                Err(_) => panic!("test should hold the only Arc to PeerSessionEntry"),
            };
            owned.established_at = Instant::now() - Duration::from_secs(3);
            assert!(owned.session.last_rx_elapsed() < ZOMBIE_SESSION_RX_STALE);
            sessions.insert("peer-b".to_string(), Arc::new(owned));
        }

        // Wave 28h: a healthy established session (rx_elapsed < 1.5s, same/unchanged IP)
        // is protected from stale/redelivered PunchOffers even past OFFER_GLARE_PROTECTION_WINDOW.
        mgr.handle_peer_candidates(
            "peer-b".to_string(),
            "peer-b-node-a-stale-same-ip".to_string(),
            false,
            Vec::new(),
            Vec::new(),
            "cone".to_string(),
            1,
        )
        .await;

        assert_eq!(
            mgr.sessions.read().await.get("peer-b").map(|e| e.session_gen),
            Some(session_gen),
            "healthy established session on unchanged IP must NOT be evicted by stale PunchOffer"
        );

        // When the peer roams to a different public IP past the glare window, evict immediately.
        mgr.handle_peer_candidates(
            "peer-b".to_string(),
            "peer-b-node-a-roam".to_string(),
            false,
            vec!["198.51.100.20:41000".to_string()],
            Vec::new(),
            "cone".to_string(),
            1,
        )
        .await;

        assert!(
            mgr.sessions.read().await.get("peer-b").is_none(),
            "established session past OFFER_GLARE_PROTECTION_WINDOW must be evicted when peer public IP changes"
        );
        sess_b.close().await;
        mgr.shutdown().await;
    }

    #[test]
    fn should_yield_glare_is_antisymmetric_and_prefers_symmetric() {
        let pairs = [
            ("RandomSymmetric", "unknown", false),
            ("RandomSymmetric", "Cone", false),
            ("Cone", "RandomSymmetric", true),
            ("unknown", "RandomSymmetric", true),
        ];
        for (local_nat, peer_nat, expected_local_yields) in pairs {
            assert_eq!(
                should_yield_glare("node-a", local_nat, "node-b", peer_nat),
                expected_local_yields,
                "local=({local_nat}) vs peer=({peer_nat})"
            );
            assert_eq!(
                should_yield_glare("node-z", local_nat, "node-a", peer_nat),
                expected_local_yields,
                "symmetric-wins must override lexicographic id order for {local_nat} vs {peer_nat}"
            );
            assert_eq!(
                should_yield_glare("node-a", local_nat, "node-b", peer_nat),
                !should_yield_glare("node-b", peer_nat, "node-a", local_nat),
                "antisymmetry violated for {local_nat} vs {peer_nat}"
            );
        }

        // Tie-breaker pairs: lexicographic device_id order, strictly antisymmetric.
        for (local_nat, peer_nat) in [("RandomSymmetric", "RandomSymmetric"), ("Cone", "Cone")] {
            assert!(!should_yield_glare("node-a", local_nat, "node-b", peer_nat));
            assert!(should_yield_glare("node-b", peer_nat, "node-a", local_nat));
        }
    }

    #[test]
    fn compute_v6_headstart_prefers_lan_only_on_same_subnet() {
        assert_eq!(compute_v6_headstart(true, true), LAN_OVER_IPV6_HEADSTART);
        assert_eq!(compute_v6_headstart(true, false), Duration::ZERO);
        assert_eq!(compute_v6_headstart(false, true), Duration::ZERO);
        assert_eq!(compute_v6_headstart(false, false), Duration::ZERO);
    }

    #[test]
    fn preferred_prebound_socket_count_two_for_cone_symmetric_three_for_sym_sym() {
        assert_eq!(
            preferred_prebound_socket_count("Cone", Some("RandomSymmetric")),
            2
        );
        assert_eq!(
            preferred_prebound_socket_count("RandomSymmetric", Some("Cone")),
            2
        );
        assert_eq!(preferred_prebound_socket_count("Cone", Some("Cone")), 2);
        assert_eq!(
            preferred_prebound_socket_count("RandomSymmetric", Some("RandomSymmetric")),
            3
        );
        assert_eq!(
            preferred_prebound_socket_count("LinearSymmetric", Some("RandomSymmetric")),
            3
        );
    }

    #[tokio::test]
    async fn apply_welcome_network_config_reconciles_immediately_on_loopback() {
        let cfg = AgentConfig {
            device_id: "node-a".to_string(),
            master_token: "tok".to_string(),
            controller_url: "http://127.0.0.1:9".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.warm_pool().stop();

        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        mgr.set_ws_sender(Some(tx)).await;
        mgr.update_peer_endpoints(vec![PeerEndpointInfo {
            device_id: "peer-b".to_string(),
            nat_type: "cone".to_string(),
            port_step: 1,
            ipv4_candidates: Vec::new(),
            ipv6_candidates: Vec::new(),
            online: true,
        }])
        .await;

        let net = NetworkConfig {
            mode: NetworkMode::PortForward,
            members: vec![p2p_proto::MemberConfig {
                device_id: "peer-b".to_string(),
                name: "peer-b".to_string(),
                virtual_ip: None,
                shared_routes: Vec::new(),
                role_hint: None,
            }],
            ..NetworkConfig::default()
        };
        mgr.apply_welcome_network_config(net.clone()).await.unwrap();
        assert_eq!(mgr.network_config.read().await.mode, net.mode);

        // Verify loopback welcome triggers immediate reconcile (well before the 400ms non-loopback defer).
        let msg = tokio::time::timeout(Duration::from_millis(200), rx.recv())
            .await
            .expect("loopback welcome should start reconcile immediately without 400ms delay")
            .expect("ws channel should remain open");
        match msg {
            AgentToController::PunchOffer { to_device_id, .. } => {
                assert_eq!(to_device_id, "peer-b");
            }
            other => panic!("expected PunchOffer from immediate reconcile, got {other:?}"),
        }
        mgr.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn wave25b_no_deadlock_between_glare_reconcile_and_config_push() {
        let cfg = AgentConfig {
            device_id: "onecloud-armv7".to_string(),
            controller_url: "http://127.0.0.1:9".to_string(),
            ..AgentConfig::default()
        };
        let mgr = Arc::new(SessionManager::new(cfg).unwrap());
        mgr.warm_pool().stop();
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        mgr.set_ws_sender(Some(tx)).await;
        let drain_task = tokio::spawn(async move { while rx.recv().await.is_some() {} });

        let net = NetworkConfig {
            mode: NetworkMode::PortForward,
            members: vec![p2p_proto::MemberConfig {
                device_id: "android-peer".to_string(),
                name: "android-peer".to_string(),
                virtual_ip: None,
                shared_routes: Vec::new(),
                role_hint: None,
            }],
            ..NetworkConfig::default()
        };
        mgr.apply_network_config(net).await.unwrap();

        let mgr_glare = Arc::clone(&mgr);
        let t_glare = tokio::spawn(async move {
            for i in 0..80 {
                let sid = format!("onecloud-armv7-android-peer-stale-{i}");
                mgr_glare.in_flight_peers.write().await.insert(
                    "android-peer".to_string(),
                    InFlightPunchMeta::outbound(sid.clone(), Instant::now()),
                );
                mgr_glare
                    .insert_pending_offer_for_test(sid, None, None)
                    .await;
                mgr_glare
                    .handle_peer_candidates(
                        "android-peer".to_string(),
                        format!("incoming-{i}"),
                        false,
                        Vec::new(),
                        Vec::new(),
                        "cone".to_string(),
                        1,
                    )
                    .await;
            }
        });

        let mgr_rec = Arc::clone(&mgr);
        let t_rec = tokio::spawn(async move {
            for _ in 0..120 {
                mgr_rec.reconcile_peers().await;
            }
        });

        let mgr_upd = Arc::clone(&mgr);
        let t_upd = tokio::spawn(async move {
            for i in 0..120 {
                mgr_upd
                    .update_peer_endpoints(vec![PeerEndpointInfo {
                        device_id: "android-peer".to_string(),
                        nat_type: "cone".to_string(),
                        port_step: 1,
                        ipv4_candidates: Vec::new(),
                        ipv6_candidates: Vec::new(),
                        online: i % 2 == 0,
                    }])
                    .await;
            }
        });

        let res = tokio::time::timeout(Duration::from_secs(5), async {
            let (r1, r2, r3) = tokio::join!(t_glare, t_rec, t_upd);
            r1.unwrap();
            r2.unwrap();
            r3.unwrap();
        })
        .await;
        assert!(
            res.is_ok(),
            "deadlock detected between glare handle_peer_candidates, reconcile_peers, and update_peer_endpoints"
        );

        mgr.shutdown().await;
        drain_task.abort();
    }

    #[test]
    fn wave26b_unclassified_nat_is_inconclusive_and_retries_fast() {
        assert!(is_inconclusive_nat(""));
        assert!(is_inconclusive_nat("unknown"));
        assert!(is_inconclusive_nat("unclassified"));
        assert!(is_inconclusive_nat(" UNCLASSIFIED "));
        assert!(!is_inconclusive_nat("Cone"));
        assert!(!is_inconclusive_nat("RandomSymmetric"));

        let now = Instant::now();
        let stale_unclassified = DiscoveredCandidates {
            nat_type: "unclassified".to_string(),
            port_step: 1,
            ipv4_candidates: vec!["203.0.113.10:4000".to_string()],
            ipv6_candidates: Vec::new(),
            updated_at: now - Duration::from_secs(12),
        };
        assert!(
            is_cache_stale(&stale_unclassified),
            "unclassified cache must expire after 10s fast retry TTL, not 60s"
        );

        let fresh_sym = DiscoveredCandidates {
            nat_type: "RandomSymmetric".to_string(),
            port_step: 1,
            ipv4_candidates: vec!["203.0.113.10:4000".to_string()],
            ipv6_candidates: Vec::new(),
            updated_at: now - Duration::from_secs(12),
        };
        assert!(!is_cache_stale(&fresh_sym));
    }

    #[test]
    fn wave27_resolve_local_virtual_ip_explicit_and_deterministic() {
        let net = NetworkConfig {
            mode: NetworkMode::TunMesh,
            virtual_cidr: "10.88.0.0/24".to_string(),
            members: vec![
                p2p_proto::MemberConfig {
                    device_id: "host-a".to_string(),
                    name: "host-a".to_string(),
                    virtual_ip: Some("10.88.0.10".to_string()),
                    shared_routes: Vec::new(),
                    role_hint: None,
                },
                p2p_proto::MemberConfig {
                    device_id: "guest-b".to_string(),
                    name: "guest-b".to_string(),
                    virtual_ip: None,
                    shared_routes: Vec::new(),
                    role_hint: None,
                },
            ],
            ..NetworkConfig::default()
        };

        assert_eq!(
            resolve_local_virtual_ip("host-a", &net),
            Some((Ipv4Addr::new(10, 88, 0, 10), 24))
        );

        let first = resolve_local_virtual_ip("guest-b", &net).expect("deterministic ip");
        let second = resolve_local_virtual_ip("guest-b", &net).expect("deterministic ip repeat");
        assert_eq!(first, second);
        assert_eq!(first.1, 24);
        assert_ne!(first.0, Ipv4Addr::new(10, 88, 0, 0));
        assert_ne!(first.0, Ipv4Addr::new(10, 88, 0, 255));
        assert_ne!(first.0, Ipv4Addr::new(10, 88, 0, 10));

        let bad = NetworkConfig {
            virtual_cidr: "not-a-cidr".to_string(),
            ..NetworkConfig::default()
        };
        assert_eq!(resolve_local_virtual_ip("host-a", &bad), None);
    }

    #[test]
    fn resolve_local_virtual_ip_remaps_stale_out_of_subnet_member_ip() {
        let net = NetworkConfig {
            mode: NetworkMode::TunMesh,
            virtual_cidr: "10.3.1.0/24".to_string(),
            members: vec![
                p2p_proto::MemberConfig {
                    device_id: "host-a".to_string(),
                    name: "host-a".to_string(),
                    virtual_ip: Some("10.3.2.1".to_string()),
                    shared_routes: Vec::new(),
                    role_hint: None,
                },
                p2p_proto::MemberConfig {
                    device_id: "guest-b".to_string(),
                    name: "guest-b".to_string(),
                    virtual_ip: Some("10.3.2.2".to_string()),
                    shared_routes: Vec::new(),
                    role_hint: None,
                },
            ],
            ..NetworkConfig::default()
        };

        assert_eq!(
            resolve_local_virtual_ip("host-a", &net),
            Some((Ipv4Addr::new(10, 3, 1, 1), 24))
        );
        assert_eq!(
            resolve_local_virtual_ip("guest-b", &net),
            Some((Ipv4Addr::new(10, 3, 1, 2), 24))
        );
    }

    #[tokio::test]
    async fn wave27_memory_tun_packet_forwarding_over_tun_channel() {
        let host_cfg = AgentConfig {
            device_id: "tun-host".to_string(),
            controller_url: "http://127.0.0.1:9".to_string(),
            master_token: "wave27-tun-secret".to_string(),
            tun_enabled: false,
            ..AgentConfig::default()
        };
        let guest_cfg = AgentConfig {
            device_id: "tun-guest".to_string(),
            controller_url: "http://127.0.0.1:9".to_string(),
            master_token: "wave27-tun-secret".to_string(),
            tun_enabled: false,
            ..AgentConfig::default()
        };
        let host = Arc::new(SessionManager::new(host_cfg).unwrap());
        let guest = Arc::new(SessionManager::new(guest_cfg).unwrap());
        host.warm_pool().stop();
        guest.warm_pool().stop();

        let host_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let host_addr = host_sock.local_addr().unwrap();
        let host_clone = Arc::clone(&host);
        let accept_task = tokio::spawn(async move {
            host_clone
                .accept_direct_host_on_socket("tun-guest".to_string(), host_sock, None)
                .await
                .unwrap()
        });
        let _guest_entry = guest
            .add_direct_peer_session(
                "tun-host".to_string(),
                "127.0.0.1:0".parse().unwrap(),
                host_addr,
            )
            .await
            .unwrap();
        let _host_entry = accept_task.await.unwrap();

        let net = NetworkConfig {
            mode: NetworkMode::PortForward,
            virtual_cidr: "10.88.0.0/24".to_string(),
            members: vec![
                p2p_proto::MemberConfig {
                    device_id: "tun-host".to_string(),
                    name: "tun-host".to_string(),
                    virtual_ip: Some("10.88.0.1".to_string()),
                    shared_routes: vec!["192.168.77.0/24".to_string()],
                    role_hint: None,
                },
                p2p_proto::MemberConfig {
                    device_id: "tun-guest".to_string(),
                    name: "tun-guest".to_string(),
                    virtual_ip: Some("10.88.0.2".to_string()),
                    shared_routes: Vec::new(),
                    role_hint: None,
                },
            ],
            ..NetworkConfig::default()
        };
        host.apply_network_config(net.clone()).await.unwrap();
        guest.apply_network_config(net).await.unwrap();

        assert_eq!(host.mesh_router.route_count(), 2);
        assert_eq!(guest.mesh_router.subnet_route_count(), 1);
        assert_eq!(
            guest.mesh_router.resolve_ip(Ipv4Addr::new(192, 168, 77, 5)),
            Some("tun-host".to_string())
        );

        let (host_mem, mut host_tun_handle) = p2p_tun::MemoryTun::pair(&p2p_tun::TunConfig {
            name: "mem0".to_string(),
            address: Ipv4Addr::new(10, 88, 0, 1),
            netmask: Ipv4Addr::new(255, 255, 255, 0),
            mtu: p2p_tun::DEFAULT_TUN_MTU,
        });
        let (guest_mem, mut guest_tun_handle) = p2p_tun::MemoryTun::pair(&p2p_tun::TunConfig {
            name: "mem1".to_string(),
            address: Ipv4Addr::new(10, 88, 0, 2),
            netmask: Ipv4Addr::new(255, 255, 255, 0),
            mtu: p2p_tun::DEFAULT_TUN_MTU,
        });

        host.attach_external_tun(
            Arc::new(p2p_tun::TunDevice::Memory(host_mem)),
            Ipv4Addr::new(10, 88, 0, 1),
            24,
        )
        .await;
        guest
            .attach_external_tun(
                Arc::new(p2p_tun::TunDevice::Memory(guest_mem)),
                Ipv4Addr::new(10, 88, 0, 2),
                24,
            )
            .await;

        assert_eq!(
            guest.tun_status().await,
            (true, Some("10.88.0.2/24".to_string()), None)
        );

        // Guest injects IPv4 packet addressed to host's virtual IP -> arrives at host TUN.
        let pkt_to_host = p2p_tun::build_ipv4_test_packet(
            Ipv4Addr::new(10, 88, 0, 2),
            Ipv4Addr::new(10, 88, 0, 1),
            b"wave27-ping-host",
        );
        guest_tun_handle
            .inject_inbound(pkt_to_host.clone())
            .await
            .unwrap();
        let recv_on_host =
            tokio::time::timeout(Duration::from_secs(3), host_tun_handle.recv_outbound())
                .await
                .expect("host should receive TUN packet")
                .expect("host tun channel open");
        assert_eq!(recv_on_host, pkt_to_host);

        // Host replies to guest's virtual IP -> arrives at guest TUN.
        let pkt_to_guest = p2p_tun::build_ipv4_test_packet(
            Ipv4Addr::new(10, 88, 0, 1),
            Ipv4Addr::new(10, 88, 0, 2),
            b"wave27-pong-guest",
        );
        host_tun_handle
            .inject_inbound(pkt_to_guest.clone())
            .await
            .unwrap();
        let recv_on_guest =
            tokio::time::timeout(Duration::from_secs(3), guest_tun_handle.recv_outbound())
                .await
                .expect("guest should receive TUN reply")
                .expect("guest tun channel open");
        assert_eq!(recv_on_guest, pkt_to_guest);

        guest.detach_external_tun().await;
        assert!(!guest.tun_active().await);
        host.shutdown().await;
        guest.shutdown().await;
    }

    #[tokio::test]
    async fn apply_network_config_preserves_external_tun_when_non_port_forward() {
        let cfg = AgentConfig {
            device_id: "android-ext-tun".to_string(),
            controller_url: "http://127.0.0.1:9".to_string(),
            master_token: "ext-tun-secret".to_string(),
            tun_enabled: false,
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.warm_pool().stop();

        let (mem_tun, _handle) = p2p_tun::MemoryTun::pair(&p2p_tun::TunConfig {
            name: "mem-ext".to_string(),
            address: Ipv4Addr::new(10, 88, 0, 2),
            netmask: Ipv4Addr::new(255, 255, 255, 0),
            mtu: p2p_tun::DEFAULT_TUN_MTU,
        });
        mgr.attach_external_tun(
            Arc::new(p2p_tun::TunDevice::Memory(mem_tun)),
            Ipv4Addr::new(10, 88, 0, 2),
            24,
        )
        .await;
        assert!(mgr.tun_active().await);

        let overlay_net = NetworkConfig {
            mode: NetworkMode::Hybrid,
            virtual_cidr: "10.88.0.0/24".to_string(),
            ..NetworkConfig::default()
        };
        mgr.apply_network_config(overlay_net).await.unwrap();
        assert_eq!(
            mgr.tun_status().await,
            (true, Some("10.88.0.2/24".to_string()), None)
        );

        let port_forward_net = NetworkConfig {
            mode: NetworkMode::PortForward,
            virtual_cidr: "10.88.0.0/24".to_string(),
            ..NetworkConfig::default()
        };
        mgr.apply_network_config(port_forward_net).await.unwrap();
        assert!(!mgr.tun_active().await);
        mgr.shutdown().await;
    }

    #[test]
    fn ipv6_cooldown_for_failures_exponential_backoff_and_cap() {
        assert_eq!(ipv6_cooldown_for_failures(0), Duration::from_secs(30));
        assert_eq!(ipv6_cooldown_for_failures(1), Duration::from_secs(30));
        assert_eq!(ipv6_cooldown_for_failures(2), Duration::from_secs(120));
        assert_eq!(ipv6_cooldown_for_failures(3), Duration::from_secs(600));
        assert_eq!(ipv6_cooldown_for_failures(10), Duration::from_secs(600));
    }

    #[tokio::test]
    async fn probe_active_paths_probes_non_lan_and_reconciles_when_empty() {
        let cfg = AgentConfig {
            device_id: "device-a".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            master_token: "probe-secret".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        let (ws_tx, mut ws_rx) = mpsc::channel(8);
        mgr.set_ws_sender(Some(ws_tx)).await;
        mgr.apply_network_config(NetworkConfig {
            mode: NetworkMode::PortForward,
            members: vec![
                p2p_proto::MemberConfig {
                    device_id: "device-a".to_string(),
                    name: "device-a".to_string(),
                    virtual_ip: None,
                    shared_routes: Vec::new(),
                    role_hint: Some("guest".to_string()),
                },
                p2p_proto::MemberConfig {
                    device_id: "device-b".to_string(),
                    name: "device-b".to_string(),
                    virtual_ip: None,
                    shared_routes: Vec::new(),
                    role_hint: Some("host".to_string()),
                },
            ],
            ..NetworkConfig::default()
        })
        .await
        .unwrap();

        // Drain any initial offer from apply_network_config and clear in-flight state.
        while ws_rx.try_recv().is_ok() {}
        mgr.clear_all_in_flight_peers().await;
        mgr.pending_offers.write().await.clear();

        // With no alive sessions, probe_active_paths() must trigger reconcile_peers()
        // and emit a fresh PunchOffer for device-b.
        mgr.probe_active_paths().await;
        let msg = tokio::time::timeout(Duration::from_secs(2), ws_rx.recv())
            .await
            .expect("probe_active_paths should trigger reconcile when no alive sessions")
            .expect("ws channel open");
        assert!(
            matches!(msg, AgentToController::PunchOffer { ref to_device_id, .. } if to_device_id == "device-b"),
            "expected PunchOffer for device-b, got {msg:?}"
        );

        // Now register an alive non-LAN session and verify probe_active_paths() probes it
        // cleanly without triggering a duplicate reconcile while fresh.
        let (t_a, t_b) = p2p_tunnel::in_memory_pair(
            p2p_tunnel::FaultConfig::default(),
            p2p_tunnel::FaultConfig::default(),
        );
        let tcfg = mgr.tunnel_config().await;
        let (init_res, resp_res) = tokio::join!(
            TunnelSession::connect_initiator(Arc::new(t_a), tcfg.clone()),
            TunnelSession::accept_responder(Arc::new(t_b), tcfg),
        );
        let (sess_a, events_a) = init_res.unwrap();
        let (sess_b, _events_b) = resp_res.unwrap();

        mgr.register_session(
            "device-b".to_string(),
            sess_a,
            events_a,
            LinkPathKind::DirectIpv4,
            "198.51.100.2:40000".to_string(),
        )
        .await;
        while ws_rx.try_recv().is_ok() {}

        mgr.probe_active_paths().await;
        assert!(
            ws_rx.try_recv().is_err(),
            "fresh alive session should not trigger unnecessary reconcile_peers"
        );

        sess_b.close().await;
        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn force_repunch_peers_clears_state_preserves_warm_pool_and_reconciles() {
        let cfg = AgentConfig {
            device_id: "device-a".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            master_token: "repunch-secret".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        let (ws_tx, mut ws_rx) = mpsc::channel(16);
        mgr.set_ws_sender(Some(ws_tx)).await;

        mgr.apply_network_config(NetworkConfig {
            mode: NetworkMode::PortForward,
            members: vec![
                p2p_proto::MemberConfig {
                    device_id: "device-a".to_string(),
                    name: "device-a".to_string(),
                    virtual_ip: None,
                    shared_routes: Vec::new(),
                    role_hint: Some("guest".to_string()),
                },
                p2p_proto::MemberConfig {
                    device_id: "device-b".to_string(),
                    name: "device-b".to_string(),
                    virtual_ip: None,
                    shared_routes: Vec::new(),
                    role_hint: Some("host".to_string()),
                },
            ],
            ..NetworkConfig::default()
        })
        .await
        .unwrap();

        // Drain initial reconcile offer.
        let _ = tokio::time::timeout(Duration::from_millis(200), ws_rx.recv()).await;
        while ws_rx.try_recv().is_ok() {}

        // Seed an active peer session, stale in_flight/pending_offers/peer_phases, and warm_pool socket.
        let (t_a, t_b) = p2p_tunnel::in_memory_pair(
            p2p_tunnel::FaultConfig::default(),
            p2p_tunnel::FaultConfig::default(),
        );
        let tcfg = mgr.tunnel_config().await;
        let (init_res, resp_res) = tokio::join!(
            TunnelSession::connect_initiator(Arc::new(t_a), tcfg.clone()),
            TunnelSession::accept_responder(Arc::new(t_b), tcfg),
        );
        let (sess_a, events_a) = init_res.unwrap();
        let (sess_b, _events_b) = resp_res.unwrap();

        let old_entry = mgr
            .register_session(
                "device-b".to_string(),
                sess_a,
                events_a,
                LinkPathKind::DirectIpv4,
                "198.51.100.2:40000".to_string(),
            )
            .await;
        mgr.in_flight_peers.write().await.insert(
            "stale-peer".to_string(),
            InFlightPunchMeta::outbound("stale-session-id".to_string(), Instant::now()),
        );
        mgr.insert_pending_offer_for_test("stale-offer-id".to_string(), None, None)
            .await;
        mgr.peer_phases.write().await.insert(
            "stale-peer".to_string(),
            PeerPunchPhase {
                state: "punching".to_string(),
                path_kind: LinkPathKind::DirectIpv4,
                peer_endpoint: String::new(),
                phase_detail: "stale".to_string(),
                attempt_count: 1,
                updated_at_unix: now_unix(),
                updated_instant: Instant::now(),
            },
        );
        let warm_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let warm_addr = warm_sock.local_addr().unwrap();
        mgr.warm_pool().insert_for_test(warm_sock, warm_addr);
        assert_eq!(mgr.warm_pool().len(), 1);

        // Execute fast repunch.
        mgr.force_repunch_peers().await;

        // Old session must be drained and closed, stale state cleared, warm_pool preserved.
        assert!(
            old_entry.session.is_closed(),
            "old peer session should be closed"
        );
        assert!(
            !mgr.in_flight_peers.read().await.contains_key("stale-peer"),
            "stale in_flight_peers entry should be cleared"
        );
        assert!(
            !mgr.pending_offers
                .read()
                .await
                .contains_key("stale-offer-id"),
            "stale pending_offers entry should be cleared"
        );
        assert!(
            !mgr.peer_phases.read().await.contains_key("stale-peer"),
            "stale peer_phases entry should be cleared"
        );
        assert_eq!(
            mgr.warm_pool().len(),
            1,
            "warm_pool hot sockets must remain intact during force_repunch_peers"
        );

        // Fresh PunchOffer must be emitted immediately over the already-open WS.
        let msg = tokio::time::timeout(Duration::from_secs(2), ws_rx.recv())
            .await
            .expect("force_repunch_peers should reconcile immediately")
            .expect("ws channel open");
        assert!(
            matches!(msg, AgentToController::PunchOffer { ref to_device_id, .. } if to_device_id == "device-b"),
            "expected PunchOffer for device-b, got {msg:?}"
        );

        sess_b.close().await;
        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn cold_welcome_reconcile_wakes_on_peer_endpoints_and_caps_at_150ms() {
        // Part 1: Event-driven wakeup when ConfigPush delivers peer_endpoints.
        let cfg = AgentConfig {
            device_id: "node-a".to_string(),
            controller_url: "https://controller.example.invalid:18080".to_string(),
            master_token: "cold-wake-secret".to_string(),
            disable_ipv6_discovery: true,
            ..AgentConfig::default()
        };
        let mgr = Arc::new(SessionManager::new(cfg).unwrap());
        mgr.warm_pool().stop();

        // Pre-seed discovery cache and a warm socket so reconcile never blocks on external STUN.
        *mgr.discovered_cache.write().await = Some(DiscoveredCandidates {
            ipv4_candidates: vec!["198.51.100.1:41000".to_string()],
            ipv6_candidates: Vec::new(),
            nat_type: "Cone".to_string(),
            port_step: 0,
            updated_at: Instant::now(),
        });
        for _ in 0..3 {
            let s = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
            let a = s.local_addr().unwrap();
            mgr.warm_pool().insert_for_test(s, a);
        }

        let (ws_tx, mut ws_rx) = mpsc::channel(16);
        mgr.set_ws_sender(Some(ws_tx)).await;

        let net = NetworkConfig {
            mode: NetworkMode::PortForward,
            members: vec![
                p2p_proto::MemberConfig {
                    device_id: "node-a".to_string(),
                    name: "node-a".to_string(),
                    virtual_ip: None,
                    shared_routes: Vec::new(),
                    role_hint: Some("guest".to_string()),
                },
                p2p_proto::MemberConfig {
                    device_id: "node-b".to_string(),
                    name: "node-b".to_string(),
                    virtual_ip: None,
                    shared_routes: Vec::new(),
                    role_hint: Some("host".to_string()),
                },
            ],
            ..NetworkConfig::default()
        };

        let start = Instant::now();
        mgr.apply_welcome_network_config(net.clone()).await.unwrap();

        // Push peer_endpoints shortly after Welcome to wake the deferred reconcile.
        tokio::time::sleep(Duration::from_millis(15)).await;
        mgr.update_peer_endpoints(vec![PeerEndpointInfo {
            device_id: "node-b".to_string(),
            online: true,
            nat_type: "Cone".to_string(),
            ipv4_candidates: vec!["198.51.100.2:42000".to_string()],
            ipv6_candidates: Vec::new(),
            port_step: 0,
        }])
        .await;

        let msg = tokio::time::timeout(Duration::from_millis(120), ws_rx.recv())
            .await
            .expect("deferred cold reconcile should wake promptly on update_peer_endpoints")
            .expect("ws channel open");
        assert!(
            matches!(msg, AgentToController::PunchOffer { ref to_device_id, .. } if to_device_id == "node-b"),
            "expected PunchOffer for node-b, got {msg:?}"
        );
        assert!(
            start.elapsed() < Duration::from_millis(140),
            "expected event-driven wakeup before 150ms fallback, elapsed={:?}",
            start.elapsed()
        );
        mgr.shutdown().await;

        // Part 2: Without ConfigPush, fallback cap fires around 150ms (well below legacy 400ms).
        let cfg2 = AgentConfig {
            device_id: "node-a".to_string(),
            controller_url: "https://controller.example.invalid:18080".to_string(),
            master_token: "cold-cap-secret".to_string(),
            disable_ipv6_discovery: true,
            ..AgentConfig::default()
        };
        let mgr2 = Arc::new(SessionManager::new(cfg2).unwrap());
        mgr2.warm_pool().stop();
        *mgr2.discovered_cache.write().await = Some(DiscoveredCandidates {
            ipv4_candidates: vec!["198.51.100.1:41000".to_string()],
            ipv6_candidates: Vec::new(),
            nat_type: "Cone".to_string(),
            port_step: 0,
            updated_at: Instant::now(),
        });
        for _ in 0..3 {
            let s = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
            let a = s.local_addr().unwrap();
            mgr2.warm_pool().insert_for_test(s, a);
        }
        let (ws_tx2, mut ws_rx2) = mpsc::channel(16);
        mgr2.set_ws_sender(Some(ws_tx2)).await;

        let cap_start = Instant::now();
        mgr2.apply_welcome_network_config(net).await.unwrap();
        let msg2 = tokio::time::timeout(Duration::from_millis(350), ws_rx2.recv())
            .await
            .expect("deferred cold reconcile should fire within 150ms fallback cap")
            .expect("ws channel open");
        assert!(
            matches!(msg2, AgentToController::PunchOffer { ref to_device_id, .. } if to_device_id == "node-b"),
            "expected PunchOffer for node-b, got {msg2:?}"
        );
        assert!(
            cap_start.elapsed() < Duration::from_millis(350),
            "expected fallback cap below legacy 400ms, elapsed={:?}",
            cap_start.elapsed()
        );
        mgr2.shutdown().await;
    }

    #[tokio::test]
    async fn wave28d_mark_discovered_cache_stale_preserves_nat_type_and_port_step() {
        let cache: Arc<RwLock<Option<DiscoveredCandidates>>> =
            Arc::new(RwLock::new(Some(DiscoveredCandidates {
                nat_type: "Cone".to_string(),
                port_step: 4,
                ipv4_candidates: vec!["198.51.100.10:41000".to_string()],
                ipv6_candidates: Vec::new(),
                updated_at: Instant::now(),
            })));

        assert!(
            !cache
                .read()
                .await
                .as_ref()
                .unwrap()
                .is_stale(CANDIDATE_CACHE_TTL)
        );

        mark_discovered_cache_stale(&cache).await;

        let guard = cache.read().await;
        let entry = guard
            .as_ref()
            .expect("cache entry must remain Some instead of wiping to None");
        assert!(
            entry.is_stale(CANDIDATE_CACHE_TTL),
            "marked cache entry must be stale against CANDIDATE_CACHE_TTL"
        );
        assert!(is_cache_stale(entry));
        assert_eq!(entry.nat_type, "Cone");
        assert_eq!(entry.port_step, 4);
        assert_eq!(entry.ipv4_candidates, vec!["198.51.100.10:41000".to_string()]);
        drop(guard);

        let empty_cache: Arc<RwLock<Option<DiscoveredCandidates>>> = Arc::new(RwLock::new(None));
        mark_discovered_cache_stale(&empty_cache).await;
        assert!(empty_cache.read().await.is_none());
    }

    #[tokio::test]
    async fn wave28d_resolve_remote_nat_label_falls_back_to_known_peer_nats_and_peers() {
        let known_peer_nats: Arc<RwLock<HashMap<String, String>>> =
            Arc::new(RwLock::new(HashMap::new()));
        let known_peers: Arc<RwLock<HashMap<String, PeerEndpointInfo>>> =
            Arc::new(RwLock::new(HashMap::new()));

        known_peer_nats
            .write()
            .await
            .insert("android-wifi".to_string(), "Cone".to_string());

        for incoming in ["unknown", "UNKNOWN", "unclassified", "  ", ""] {
            let resolved = resolve_remote_nat_label(
                incoming,
                "android-wifi",
                &known_peer_nats,
                &known_peers,
            )
            .await;
            assert_eq!(resolved, "Cone");
            assert_eq!(effective_nat_for_punch(&resolved), NAT_CONE);
        }

        // Fresh conclusive incoming NAT takes precedence over cached known_peer_nats.
        let fresh = resolve_remote_nat_label(
            "LinearSymmetric",
            "android-wifi",
            &known_peer_nats,
            &known_peers,
        )
        .await;
        assert_eq!(fresh, "LinearSymmetric");
        assert_eq!(effective_nat_for_punch(&fresh), NAT_LINEAR_SYMMETRIC);

        // Falls back to known_peers when known_peer_nats has no entry.
        known_peers.write().await.insert(
            "peer-from-config".to_string(),
            PeerEndpointInfo {
                device_id: "peer-from-config".to_string(),
                online: true,
                nat_type: "Cone".to_string(),
                ipv4_candidates: vec!["203.0.113.5:50000".to_string()],
                ipv6_candidates: Vec::new(),
                port_step: 0,
            },
        );
        let from_peers = resolve_remote_nat_label(
            "unknown",
            "peer-from-config",
            &known_peer_nats,
            &known_peers,
        )
        .await;
        assert_eq!(from_peers, "Cone");
        assert_eq!(effective_nat_for_punch(&from_peers), NAT_CONE);

        // Unknown peer with unknown incoming NAT stays unknown.
        let unknown = resolve_remote_nat_label(
            "unknown",
            "brand-new-peer",
            &known_peer_nats,
            &known_peers,
        )
        .await;
        assert_eq!(unknown, "unknown");
    }

    #[tokio::test]
    async fn wave28e_inbound_duplicate_punch_offer_deduplication() {
        // Local ID "onecloud-z" > peer ID "android-a" so `should_yield_glare` returns true
        // on equal/symmetric NAT. Duplicate inbound PunchOffer must still be ignored!
        let cfg = AgentConfig {
            device_id: "onecloud-z".to_string(),
            master_token: "wave28e-secret".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.warm_pool().stop();
        *mgr.discovered_cache.write().await = Some(DiscoveredCandidates {
            nat_type: "RandomSymmetric".to_string(),
            port_step: 0,
            ipv4_candidates: vec!["198.51.100.1:41000".to_string()],
            ipv6_candidates: Vec::new(),
            updated_at: Instant::now(),
        });

        let active_sid = "android-a-onecloud-z-first".to_string();
        let active_endpoints = extract_public_v4_endpoints(&[
            "203.0.113.10:40000".to_string(),
            "192.168.1.50:40000".to_string(),
        ]);
        mgr.in_flight_peers.write().await.insert(
            "android-a".to_string(),
            InFlightPunchMeta::inbound(active_sid.clone(), Instant::now(), active_endpoints.clone()),
        );

        // 1) Duplicate inbound PunchOffer within 6s with IDENTICAL public IPv4 IP AND port:
        //    MUST be ignored without replacing `active_sid`.
        mgr.handle_peer_candidates(
            "android-a".to_string(),
            "android-a-onecloud-z-dup".to_string(),
            false,
            vec![
                "203.0.113.10:40000".to_string(),
                "192.168.1.50:40005".to_string(),
            ],
            Vec::new(),
            "RandomSymmetric".to_string(),
            0,
        )
        .await;
        assert_eq!(
            mgr.in_flight_session_ids_for_test().await,
            vec![("android-a".to_string(), active_sid.clone())],
            "duplicate inbound PunchOffer with identical public IPv4 IP+port within 6s must be ignored"
        );

        // 2) Inbound PunchOffer with CHANGED public IPv4:
        //    MUST be allowed to proceed (replaces stale tracker and releases on completion).
        mgr.handle_peer_candidates(
            "android-a".to_string(),
            "android-a-onecloud-z-roamed".to_string(),
            false,
            Vec::new(),
            Vec::new(),
            "RandomSymmetric".to_string(),
            0,
        )
        .await;
        assert!(
            !mgr.in_flight_peers.read().await.contains_key("android-a"),
            "inbound PunchOffer with changed IPv4 set must replace active entry and run"
        );

        // 3) Stale inbound responder entry (>= 6s old) with identical IP+port:
        //    MUST be allowed to proceed.
        mgr.in_flight_peers.write().await.insert(
            "android-a".to_string(),
            InFlightPunchMeta::inbound(
                "android-a-onecloud-z-old".to_string(),
                Instant::now() - Duration::from_secs(7),
                active_endpoints,
            ),
        );
        mgr.handle_peer_candidates(
            "android-a".to_string(),
            "android-a-onecloud-z-fresh".to_string(),
            false,
            Vec::new(),
            Vec::new(),
            "RandomSymmetric".to_string(),
            0,
        )
        .await;
        assert!(
            !mgr.in_flight_peers.read().await.contains_key("android-a"),
            "stale inbound responder (>= 6s) must allow fresh offer to proceed"
        );

        // 4) True outbound glare (active entry is outbound + present in pending_offers):
        //    `should_yield_glare` still yields and removes the outbound pending offer.
        let outbound_sid = "onecloud-z-android-a-out".to_string();
        mgr.insert_pending_offer_for_test(outbound_sid.clone(), None, None)
            .await;
        mgr.in_flight_peers.write().await.insert(
            "android-a".to_string(),
            InFlightPunchMeta::outbound(outbound_sid.clone(), Instant::now()),
        );
        mgr.handle_peer_candidates(
            "android-a".to_string(),
            "android-a-onecloud-z-glare".to_string(),
            false,
            Vec::new(),
            Vec::new(),
            "RandomSymmetric".to_string(),
            0,
        )
        .await;
        assert!(
            !mgr.pending_offers.read().await.contains_key(&outbound_sid),
            "true outbound glare must still yield and drop pending_offers entry"
        );
        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn wave28e_established_direct_ipv6_roam_drop_does_not_blacklist_ipv6() {
        // Pure helper truth table.
        assert!(should_blacklist_ipv6_on_session_close(
            false,
            0,
            Duration::from_secs(0)
        ));
        assert!(should_blacklist_ipv6_on_session_close(
            true,
            0,
            Duration::from_secs(1)
        ));
        assert!(!should_blacklist_ipv6_on_session_close(
            true,
            1,
            Duration::from_secs(1)
        ));
        assert!(!should_blacklist_ipv6_on_session_close(
            true,
            0,
            Duration::from_secs(5)
        ));

        // End-to-end: established DirectIpv6 session with received traffic closes ->
        // eviction must NOT blacklist IPv6 or increment failure count.
        let cfg = AgentConfig {
            device_id: "node-v6-roam".to_string(),
            master_token: "wave28e-v6-secret".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.warm_pool().stop();

        let (t_a, t_b) = p2p_tunnel::in_memory_pair(
            p2p_tunnel::FaultConfig::default(),
            p2p_tunnel::FaultConfig::default(),
        );
        let tcfg = mgr.tunnel_config().await;
        let (init_res, resp_res) = tokio::join!(
            TunnelSession::connect_initiator(Arc::new(t_a), tcfg.clone()),
            TunnelSession::accept_responder(Arc::new(t_b), tcfg),
        );
        let (sess_a, events_a) = init_res.unwrap();
        let (sess_b, _events_b) = resp_res.unwrap();

        let entry = mgr
            .register_session(
                "peer-v6-phone".to_string(),
                sess_a,
                events_a,
                LinkPathKind::DirectIpv6,
                "[2409::1]:40000".to_string(),
            )
            .await;

        // Prove established traffic on the tunnel before roaming drop.
        sess_b.send_udp(1, b"keepalive").await.unwrap();
        for _ in 0..50 {
            if entry.session.stats().await.rx_packets > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            entry.session.stats().await.rx_packets > 0,
            "session should have received authenticated traffic before drop"
        );

        // Simulate roam/network drop closing the session.
        entry.session.close().await;
        sess_b.close().await;
        let _ = evict_dead_sessions_inner(&mgr.reconcile_ctx()).await;

        assert!(
            !is_ipv6_in_cooldown(&mgr.ipv6_failed_until, "peer-v6-phone").await,
            "established DirectIpv6 roam-disconnect must NOT blacklist IPv6"
        );
        assert!(
            mgr.ipv6_failure_counts
                .read()
                .await
                .get("peer-v6-phone")
                .is_none(),
            "established DirectIpv6 roam-disconnect must NOT increment ipv6_failure_counts"
        );
        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn wave28e_update_peer_endpoints_ipv6_change_clears_cooldown() {
        let cfg = AgentConfig {
            device_id: "node-v6-clear".to_string(),
            master_token: "wave28e-clear-secret".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.warm_pool().stop();

        // Seed initial known peer with IPv6 address A.
        mgr.update_peer_endpoints(vec![PeerEndpointInfo {
            device_id: "peer-roamer".to_string(),
            nat_type: "Cone".to_string(),
            port_step: 0,
            ipv4_candidates: vec!["203.0.113.10:40000".to_string()],
            ipv6_candidates: vec!["[240e::1]:40000".to_string()],
            online: true,
        }])
        .await;

        // Place peer into IPv6 cooldown.
        let _ = record_ipv6_failure(
            &mgr.ipv6_failed_until,
            &mgr.ipv6_failure_counts,
            "peer-roamer",
            false,
        )
        .await;
        assert!(is_ipv6_in_cooldown(&mgr.ipv6_failed_until, "peer-roamer").await);

        // Same IPv6 IP with only port changed -> cooldown MUST remain.
        mgr.update_peer_endpoints(vec![PeerEndpointInfo {
            device_id: "peer-roamer".to_string(),
            nat_type: "Cone".to_string(),
            port_step: 0,
            ipv4_candidates: vec!["203.0.113.10:40001".to_string()],
            ipv6_candidates: vec!["[240e::1]:40001".to_string()],
            online: true,
        }])
        .await;
        assert!(
            is_ipv6_in_cooldown(&mgr.ipv6_failed_until, "peer-roamer").await,
            "unchanged IPv6 IP (port-only change) must not clear cooldown"
        );

        // Changed non-empty IPv6 IP -> cooldown and failure count MUST clear immediately.
        mgr.update_peer_endpoints(vec![PeerEndpointInfo {
            device_id: "peer-roamer".to_string(),
            nat_type: "RandomSymmetric".to_string(),
            port_step: 0,
            ipv4_candidates: vec!["198.51.100.20:50000".to_string()],
            ipv6_candidates: vec!["[2409::2]:50000".to_string()],
            online: true,
        }])
        .await;
        assert!(
            !is_ipv6_in_cooldown(&mgr.ipv6_failed_until, "peer-roamer").await,
            "changed peer IPv6 address must clear ipv6_failed_until"
        );
        assert!(
            mgr.ipv6_failure_counts
                .read()
                .await
                .get("peer-roamer")
                .is_none(),
            "changed peer IPv6 address must clear ipv6_failure_counts"
        );
        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn wave28e_double_symmetric_nat_caps_ipv6_cooldown_to_5s() {
        // Pure helper checks.
        assert_eq!(ipv6_cooldown_for_pair(1, true), Duration::from_secs(5));
        assert_eq!(ipv6_cooldown_for_pair(2, true), Duration::from_secs(5));
        assert_eq!(ipv6_cooldown_for_pair(3, true), Duration::from_secs(5));
        assert_eq!(ipv6_cooldown_for_pair(10, true), Duration::from_secs(5));

        assert_eq!(ipv6_cooldown_for_pair(1, false), Duration::from_secs(30));
        assert_eq!(ipv6_cooldown_for_pair(2, false), Duration::from_secs(120));
        assert_eq!(ipv6_cooldown_for_pair(3, false), Duration::from_secs(600));

        // Verify `is_pair_both_symmetric` + `record_ipv6_failure` integration.
        let cache: Arc<RwLock<Option<DiscoveredCandidates>>> =
            Arc::new(RwLock::new(Some(DiscoveredCandidates {
                nat_type: "LinearSymmetric".to_string(),
                port_step: 1,
                ipv4_candidates: Vec::new(),
                ipv6_candidates: Vec::new(),
                updated_at: Instant::now(),
            })));
        let known_peers: Arc<RwLock<HashMap<String, PeerEndpointInfo>>> =
            Arc::new(RwLock::new(HashMap::new()));
        let known_peer_nats: Arc<RwLock<HashMap<String, String>>> =
            Arc::new(RwLock::new(HashMap::new()));
        known_peer_nats
            .write()
            .await
            .insert("peer-sym".to_string(), "RandomSymmetric".to_string());
        known_peer_nats
            .write()
            .await
            .insert("peer-cone".to_string(), "Cone".to_string());

        let cooldowns: Ipv6Cooldowns = Arc::new(RwLock::new(HashMap::new()));
        let counts: Ipv6FailureCounts = Arc::new(RwLock::new(HashMap::new()));

        let sym_both =
            is_pair_both_symmetric(&cache, &known_peers, &known_peer_nats, "peer-sym").await;
        assert!(sym_both);
        assert_eq!(
            record_ipv6_failure(&cooldowns, &counts, "peer-sym", sym_both).await,
            Duration::from_secs(5)
        );
        assert_eq!(
            record_ipv6_failure(&cooldowns, &counts, "peer-sym", sym_both).await,
            Duration::from_secs(5)
        );

        let cone_pair =
            is_pair_both_symmetric(&cache, &known_peers, &known_peer_nats, "peer-cone").await;
        assert!(!cone_pair);
        assert_eq!(
            record_ipv6_failure(&cooldowns, &counts, "peer-cone", cone_pair).await,
            Duration::from_secs(30)
        );
        assert_eq!(
            record_ipv6_failure(&cooldowns, &counts, "peer-cone", cone_pair).await,
            Duration::from_secs(120)
        );
        assert_eq!(
            record_ipv6_failure(&cooldowns, &counts, "peer-cone", cone_pair).await,
            Duration::from_secs(600)
        );
    }

    #[tokio::test]
    async fn wave28e_live_ipv6_candidates_override_stale_known_peer_without_ipv6() {
        // Without live offered v6, stale known_peer_without_ipv6 blocks IPv6.
        assert!(!ipv6_path_allowed(false, false, true, true, false, false));
        // With live non-empty offered v6, stale known_peer_without_ipv6 must NOT reject IPv6.
        assert!(ipv6_path_allowed(false, false, true, true, false, true));
        // Cooldown, disabled, and missing local v6 still gate IPv6.
        assert!(!ipv6_path_allowed(true, false, true, true, false, true));
        assert!(!ipv6_path_allowed(false, true, true, true, false, true));
        assert!(!ipv6_path_allowed(false, false, true, false, false, true));

        // Verify `known_peer_online_without_ipv6` returns true for stale ConfigPush
        // with empty IPv6, yet `ipv6_path_allowed` still allows live incoming IPv6.
        let known_peers: Arc<RwLock<HashMap<String, PeerEndpointInfo>>> =
            Arc::new(RwLock::new(HashMap::new()));
        known_peers.write().await.insert(
            "peer-stale-v6".to_string(),
            PeerEndpointInfo {
                device_id: "peer-stale-v6".to_string(),
                online: true,
                nat_type: "Cone".to_string(),
                ipv4_candidates: vec!["203.0.113.5:40000".to_string()],
                ipv6_candidates: Vec::new(),
                port_step: 0,
            },
        );
        let peer_known_without_ipv6 =
            known_peer_online_without_ipv6(&known_peers, "peer-stale-v6").await;
        assert!(peer_known_without_ipv6);
        let incoming_v6 = vec!["[2409:8a00::1]:45000".to_string()];
        let has_live_offered_v6 = incoming_v6.iter().any(|s| {
            s.parse::<SocketAddr>()
                .ok()
                .is_some_and(|a| a.is_ipv6() && a.port() != 0)
        });
        assert!(has_live_offered_v6);
        assert!(ipv6_path_allowed(
            false,
            false,
            peer_known_without_ipv6,
            true,
            false,
            has_live_offered_v6,
        ));
    }

    #[test]
    fn wave28f_fallback_controller_stun_triggers_despite_lan_candidates() {
        assert_eq!(FAST_STUN_TIMEOUT, Duration::from_millis(1_400));

        // Even when the host has non-empty LAN candidates (e.g. 192.168.1.2:40000)
        // and/or an IPv6 socket, fallback STUN MUST run whenever !loopback,
        // want_wan_sockets, and mapped_v4 is empty.
        let lan_candidates = vec!["192.168.1.2:40000".to_string()];
        assert_eq!(count_public_ipv4_candidates(&lan_candidates), 0);
        assert!(should_run_fallback_controller_stun(false, true, true));

        // Once mapped_v4 is populated, or for loopback / LAN-only, fallback STUN is skipped.
        assert!(!should_run_fallback_controller_stun(false, true, false));
        assert!(!should_run_fallback_controller_stun(true, true, true));
        assert!(!should_run_fallback_controller_stun(false, false, true));

        let mixed = vec![
            "203.0.113.10:51234".to_string(),
            "192.168.1.2:40000".to_string(),
            "198.51.100.20:51235".to_string(),
            "[240e::1]:51234".to_string(),
        ];
        assert_eq!(count_public_ipv4_candidates(&mixed), 2);
    }

    #[test]
    fn wave28f_same_lan_24_different_wan_still_runs_punch_answer_wan_stun() {
        // Peer A (home Wi-Fi 192.168.1.5, WAN 203.0.113.10) offers to
        // Peer B (different home Wi-Fi 192.168.1.2, WAN 198.51.100.20).
        let offered: Vec<SocketAddr> = vec![
            "203.0.113.10:41000".parse().unwrap(),
            "192.168.1.5:41001".parse().unwrap(),
        ];
        let local_wan_ips = vec![IpAddr::V4(Ipv4Addr::new(198, 51, 100, 20))];
        let local_lan_ip = Some(Ipv4Addr::new(192, 168, 1, 2));

        let (prioritized, same_lan_24) =
            prioritize_lan_candidates(offered, &local_wan_ips, local_lan_ip);
        let (lan_targets, wan_targets) =
            split_lan_wan_targets(prioritized, &local_wan_ips, local_lan_ip);

        assert!(
            same_lan_24,
            "coincidental 192.168.1.0/24 sets same_lan_24=true"
        );
        assert!(!lan_targets.is_empty());
        assert!(
            !wan_targets.is_empty(),
            "remote public WAN IP must remain in wan_targets"
        );

        let is_v4_public = true;
        let want_wan_sockets = is_v4_public && (!same_lan_24 || !wan_targets.is_empty());
        assert!(want_wan_sockets);
        assert!(
            should_run_punch_answer_wan_stun(false, want_wan_sockets, false, true),
            "same_lan_24 with different public WAN IP must NOT skip PunchAnswer WAN STUN"
        );
        assert!(
            should_run_fallback_controller_stun(false, want_wan_sockets, true),
            "same_lan_24 with different public WAN IP must allow fallback controller STUN"
        );
        // When warm pool already supplied mapped v4 sockets, skip fresh STUN.
        assert!(!should_run_punch_answer_wan_stun(
            false,
            want_wan_sockets,
            true,
            true
        ));

        // Genuine LAN-only offer (no public WAN target) skips WAN STUN.
        let lan_only: Vec<SocketAddr> = vec!["192.168.1.5:41001".parse().unwrap()];
        let (prioritized_lan, same_lan_only) =
            prioritize_lan_candidates(lan_only, &local_wan_ips, local_lan_ip);
        let (_lan_t, wan_t) =
            split_lan_wan_targets(prioritized_lan, &local_wan_ips, local_lan_ip);
        assert!(same_lan_only);
        assert!(wan_t.is_empty());
        let want_wan_lan_only = is_v4_public && (!same_lan_only || !wan_t.is_empty());
        assert!(!want_wan_lan_only);
        assert!(!should_run_punch_answer_wan_stun(
            false,
            want_wan_lan_only,
            false,
            true
        ));
    }

    #[tokio::test]
    async fn wave28f_update_peer_endpoints_preserves_recent_inbound_in_flight_on_offline_blip() {
        let cfg = AgentConfig {
            device_id: "node-responder".to_string(),
            master_token: "wave28f-blip-secret".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.warm_pool().stop();

        let now = Instant::now();
        {
            let mut in_flight = mgr.in_flight_peers.write().await;
            in_flight.insert(
                "peer-inbound-recent".to_string(),
                InFlightPunchMeta::inbound(
                    "sess-in-recent".to_string(),
                    now,
                    vec![SocketAddr::new(
                        IpAddr::V4(Ipv4Addr::new(203, 0, 113, 10)),
                        40000,
                    )],
                ),
            );
            in_flight.insert(
                "peer-inbound-stale".to_string(),
                InFlightPunchMeta::inbound(
                    "sess-in-stale".to_string(),
                    now.checked_sub(INBOUND_DUPLICATE_OFFER_DEDUP_WINDOW + Duration::from_secs(1))
                        .unwrap(),
                    vec![SocketAddr::new(
                        IpAddr::V4(Ipv4Addr::new(203, 0, 113, 11)),
                        40000,
                    )],
                ),
            );
            in_flight.insert(
                "peer-outbound-recent".to_string(),
                InFlightPunchMeta::outbound("sess-out-recent".to_string(), now),
            );
        }

        // Simulate a brief ConfigPush offline blip for all three peers.
        mgr.update_peer_endpoints(vec![
            PeerEndpointInfo {
                device_id: "peer-inbound-recent".to_string(),
                nat_type: "RandomSymmetric".to_string(),
                port_step: 0,
                ipv4_candidates: Vec::new(),
                ipv6_candidates: Vec::new(),
                online: false,
            },
            PeerEndpointInfo {
                device_id: "peer-inbound-stale".to_string(),
                nat_type: "RandomSymmetric".to_string(),
                port_step: 0,
                ipv4_candidates: Vec::new(),
                ipv6_candidates: Vec::new(),
                online: false,
            },
            PeerEndpointInfo {
                device_id: "peer-outbound-recent".to_string(),
                nat_type: "Cone".to_string(),
                port_step: 0,
                ipv4_candidates: Vec::new(),
                ipv6_candidates: Vec::new(),
                online: false,
            },
        ])
        .await;

        let in_flight = mgr.in_flight_peers.read().await;
        assert!(
            in_flight.contains_key("peer-inbound-recent"),
            "recent (<6s) inbound responder entry must survive brief offline blip"
        );
        assert!(
            !in_flight.contains_key("peer-inbound-stale"),
            "stale (>=6s) inbound responder entry must be cleared on offline"
        );
        assert!(
            !in_flight.contains_key("peer-outbound-recent"),
            "outbound entry must still be cleared on offline"
        );
        drop(in_flight);

        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn wave28h_inbound_dedup_allows_same_ip_with_new_port() {
        let cfg = AgentConfig {
            device_id: "onecloud-z".to_string(),
            master_token: "wave28h-dedup-secret".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.warm_pool().stop();

        let active_sid = "android-a-onecloud-z-port1".to_string();
        let active_endpoints = extract_public_v4_endpoints(&[
            "203.0.113.10:40000".to_string(),
            "192.168.1.50:40000".to_string(),
        ]);
        assert_eq!(
            active_endpoints,
            vec!["203.0.113.10:40000".parse::<SocketAddr>().unwrap()]
        );

        mgr.in_flight_peers.write().await.insert(
            "android-a".to_string(),
            InFlightPunchMeta::inbound(active_sid.clone(), Instant::now(), active_endpoints),
        );

        // Identical public IP + identical port within 6s -> deduplicated.
        mgr.handle_peer_candidates(
            "android-a".to_string(),
            "android-a-onecloud-z-dup-same-port".to_string(),
            false,
            vec!["203.0.113.10:40000".to_string()],
            Vec::new(),
            "Cone".to_string(),
            1,
        )
        .await;
        assert_eq!(
            mgr.in_flight_session_ids_for_test().await,
            vec![("android-a".to_string(), active_sid.clone())],
            "identical public IP+port within 6s must be deduplicated"
        );

        // Same public IP with NEW port within 6s (e.g. Wi-Fi reconnect) -> MUST NOT be deduplicated!
        mgr.handle_peer_candidates(
            "android-a".to_string(),
            "android-a-onecloud-z-fresh-port".to_string(),
            false,
            vec![
                "203.0.113.10:40005".to_string(),
                "192.168.1.50:40005".to_string(),
            ],
            Vec::new(),
            "Cone".to_string(),
            1,
        )
        .await;
        assert!(
            !mgr.in_flight_peers.read().await.contains_key("android-a"),
            "same public IP with a new port must NOT be deduplicated; fresh offer must proceed"
        );

        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn wave28h_healthy_session_protected_from_stale_offer_and_evicts_on_stale_rx_or_roam() {
        // Pure helper truth table for Wave 28h eviction policy.
        assert!(
            !should_evict_existing_session_on_offer(
                true,
                Duration::from_secs(30),
                Duration::from_millis(500),
                false,
                false,
            ),
            "healthy established session on same IP (rx < 1.5s) must NOT be evicted"
        );
        assert!(
            should_evict_existing_session_on_offer(
                false,
                Duration::from_millis(200),
                Duration::from_millis(100),
                false,
                false,
            ),
            "non-established session must be evicted"
        );
        assert!(
            should_evict_existing_session_on_offer(
                true,
                Duration::from_secs(30),
                Duration::from_millis(1_500),
                false,
                false,
            ),
            "session with rx_elapsed >= 1.5s must be evicted"
        );
        assert!(
            should_evict_existing_session_on_offer(
                true,
                Duration::from_millis(200),
                Duration::from_millis(100),
                true,
                false,
            ),
            "session whose peer restarted must be evicted"
        );
        assert!(
            should_evict_existing_session_on_offer(
                true,
                Duration::from_secs(3),
                Duration::from_millis(100),
                false,
                true,
            ),
            "session past glare window whose peer public IP changed (roam) must be evicted"
        );
        assert!(
            !should_evict_existing_session_on_offer(
                true,
                Duration::from_millis(500),
                Duration::from_millis(100),
                false,
                true,
            ),
            "fresh session within OFFER_GLARE_PROTECTION_WINDOW with healthy RX stays protected"
        );

        // peer_public_ip_changed cases:
        assert!(!peer_public_ip_changed(
            "203.0.113.10:40000",
            &["203.0.113.10:40005".to_string()],
            &[],
        ));
        assert!(peer_public_ip_changed(
            "203.0.113.10:40000",
            &["198.51.100.20:40005".to_string()],
            &[],
        ));
        assert!(!peer_public_ip_changed(
            "192.168.1.50:40000",
            &[
                "203.0.113.10:40005".to_string(),
                "192.168.1.50:40005".to_string(),
            ],
            &[],
        ));
        assert!(peer_public_ip_changed(
            "192.168.1.50:40000",
            &["198.51.100.20:40005".to_string()],
            &[],
        ));
        assert!(!peer_public_ip_changed(
            "[240e:1111::1]:40000",
            &[],
            &["[240e:1111::1]:40005".to_string()],
        ));
        assert!(peer_public_ip_changed(
            "[240e:1111::1]:40000",
            &[],
            &["[2409:2222::1]:40005".to_string()],
        ));

        // End-to-end SessionManager check with a real TunnelSession pair.
        let sock_a = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let sock_b = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let addr_a = sock_a.local_addr().unwrap();
        let addr_b = sock_b.local_addr().unwrap();
        let psk = [0x88u8; 32];
        let tr_a = Arc::new(p2p_tunnel::UdpTransport::single(sock_a, addr_b));
        let tr_b = Arc::new(p2p_tunnel::UdpTransport::single(sock_b, addr_a));
        let tcfg = TunnelConfig {
            psk,
            handshake_timeout: Duration::from_secs(3),
            heartbeat_interval: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(30),
            ..TunnelConfig::default()
        };
        let (ra, rb) = tokio::join!(
            TunnelSession::connect_initiator(tr_a, tcfg.clone()),
            TunnelSession::accept_responder(tr_b, tcfg),
        );
        let (sess_a, rx_a) = ra.unwrap();
        let (sess_b, _rx_b) = rb.unwrap();

        let cfg = AgentConfig {
            device_id: "node-a".to_string(),
            master_token: "tok".to_string(),
            controller_url: "http://127.0.0.1:9".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.warm_pool().stop();

        let entry = mgr
            .register_session(
                "peer-b".to_string(),
                sess_a,
                rx_a,
                LinkPathKind::DirectIpv4,
                "203.0.113.10:40000".to_string(),
            )
            .await;
        let session_gen = entry.session_gen;
        drop(entry);

        // Age session beyond OFFER_GLARE_PROTECTION_WINDOW while keeping rx_elapsed < 1.5s.
        {
            let mut sessions = mgr.sessions.write().await;
            let removed = sessions.remove("peer-b").unwrap();
            let mut owned = Arc::try_unwrap(removed).ok().expect("unique Arc in test");
            owned.established_at = Instant::now() - Duration::from_secs(10);
            sessions.insert("peer-b".to_string(), Arc::new(owned));
        }

        // Same public IP offer -> healthy session MUST be preserved.
        mgr.handle_peer_candidates(
            "peer-b".to_string(),
            "peer-b-same-ip-stale".to_string(),
            false,
            vec!["203.0.113.10:40099".to_string()],
            Vec::new(),
            "Cone".to_string(),
            1,
        )
        .await;
        assert_eq!(
            mgr.sessions.read().await.get("peer-b").map(|e| e.session_gen),
            Some(session_gen),
            "healthy session on 203.0.113.10 must ignore stale PunchOffer from same public IP"
        );

        // Different public IP offer (Wi-Fi -> 5G roam) -> MUST evict immediately.
        mgr.handle_peer_candidates(
            "peer-b".to_string(),
            "peer-b-5g-roam".to_string(),
            false,
            vec!["198.51.100.20:40099".to_string()],
            Vec::new(),
            "RandomSymmetric".to_string(),
            0,
        )
        .await;
        assert!(
            mgr.sessions.read().await.get("peer-b").is_none(),
            "session must be evicted immediately when incoming PunchOffer carries a new public IP"
        );

        sess_b.close().await;
        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn wave28h_unclassified_nat_resolved_for_glare_and_reconcile() {
        // Local ID "aaa-cone" < peer ID "zzz-sym": without NAT resolution, Cone would NOT yield
        // glare to an "unclassified" peer, and reconcile would falsely initiate Cone -> Symmetric.
        let cfg = AgentConfig {
            device_id: "aaa-cone".to_string(),
            master_token: "wave28h-nat-secret".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.warm_pool().stop();

        *mgr.discovered_cache.write().await = Some(DiscoveredCandidates {
            nat_type: "Cone".to_string(),
            port_step: 1,
            ipv4_candidates: vec!["198.51.100.1:41000".to_string()],
            ipv6_candidates: Vec::new(),
            updated_at: Instant::now(),
        });
        mgr.known_peer_nats
            .write()
            .await
            .insert("zzz-sym".to_string(), "RandomSymmetric".to_string());
        mgr.known_peers.write().await.insert(
            "zzz-sym".to_string(),
            PeerEndpointInfo {
                device_id: "zzz-sym".to_string(),
                nat_type: "unclassified".to_string(),
                port_step: 0,
                ipv4_candidates: Vec::new(),
                ipv6_candidates: Vec::new(),
                online: true,
            },
        );

        // 1) reconcile_peers NAT resolution ignores "unclassified" in known_peers and falls back
        //    to known_peer_nats ("RandomSymmetric"), so Cone does NOT initiate to Symmetric.
        let reconcile_nat = resolve_reconcile_peer_nat_label(
            "zzz-sym",
            &mgr.known_peers,
            &mgr.known_peer_nats,
        )
        .await;
        assert_eq!(reconcile_nat, "RandomSymmetric");
        assert!(
            !should_initiate_punch("aaa-cone", "Cone", "zzz-sym", &reconcile_nat),
            "Cone must NOT initiate to Symmetric when known_peers reports unclassified"
        );

        // 2) handle_peer_candidates glare resolution resolves incoming "unclassified" through
        //    resolve_remote_nat_label -> "RandomSymmetric", so Cone yields to Symmetric even
        //    though local_id ("aaa-cone") < peer_id ("zzz-sym").
        let outbound_sid = "aaa-cone-zzz-sym-out".to_string();
        mgr.insert_pending_offer_for_test(outbound_sid.clone(), None, None)
            .await;
        mgr.in_flight_peers.write().await.insert(
            "zzz-sym".to_string(),
            InFlightPunchMeta::outbound(outbound_sid.clone(), Instant::now()),
        );
        mgr.handle_peer_candidates(
            "zzz-sym".to_string(),
            "zzz-sym-aaa-cone-in".to_string(),
            false,
            Vec::new(),
            Vec::new(),
            "unclassified".to_string(),
            0,
        )
        .await;
        assert!(
            !mgr.pending_offers.read().await.contains_key(&outbound_sid),
            "Cone must yield outbound glare when incoming PunchOffer has unclassified NAT but peer is known Symmetric"
        );

        mgr.shutdown().await;
    }

    #[test]
    fn wave28h_wan_punch_answer_aborts_when_zero_public_candidates() {
        // True WAN peer (!loopback, want_wan_sockets, !same_lan_24) with zero mapped IPv4
        // and zero IPv6 MUST abort instead of sending a doomed LAN-only PunchAnswer.
        assert!(should_abort_wan_punch_answer(
            false, true, false, true, true
        ));

        // Any public IPv4 or IPv6 candidate, or same_lan_24, or LAN-only, or loopback -> do NOT abort.
        assert!(!should_abort_wan_punch_answer(
            false, true, false, false, true
        ));
        assert!(!should_abort_wan_punch_answer(
            false, true, false, true, false
        ));
        assert!(!should_abort_wan_punch_answer(
            false, true, true, true, true
        ));
        assert!(!should_abort_wan_punch_answer(
            false, false, false, true, true
        ));
        assert!(!should_abort_wan_punch_answer(
            true, true, false, true, true
        ));
    }

    #[tokio::test]
    async fn wave28i_dual_sym_backoff_schedule_and_reset_triggers() {
        assert_eq!(dual_sym_cooldown_for_failures(0), None);
        assert_eq!(dual_sym_cooldown_for_failures(1), None);
        assert_eq!(
            dual_sym_cooldown_for_failures(2),
            Some(Duration::from_secs(10))
        );
        assert_eq!(
            dual_sym_cooldown_for_failures(3),
            Some(Duration::from_secs(30))
        );
        assert_eq!(
            dual_sym_cooldown_for_failures(4),
            Some(Duration::from_secs(60))
        );
        assert_eq!(
            dual_sym_cooldown_for_failures(5),
            Some(Duration::from_secs(120))
        );
        assert_eq!(
            dual_sym_cooldown_for_failures(10),
            Some(Duration::from_secs(120))
        );

        let cfg = AgentConfig {
            device_id: "wave28i-local".to_string(),
            master_token: "wave28i-secret".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.warm_pool().stop();

        assert_eq!(
            record_dual_sym_failure(
                &mgr.dual_sym_failed_until,
                &mgr.dual_sym_failure_counts,
                "peer-sym"
            )
            .await,
            None
        );
        assert!(!is_dual_sym_in_cooldown(&mgr.dual_sym_failed_until, "peer-sym").await);
        assert_eq!(
            record_dual_sym_failure(
                &mgr.dual_sym_failed_until,
                &mgr.dual_sym_failure_counts,
                "peer-sym"
            )
            .await,
            Some(Duration::from_secs(10))
        );
        assert!(is_dual_sym_in_cooldown(&mgr.dual_sym_failed_until, "peer-sym").await);

        // Peer public IP change clears dual-symmetric backoff immediately.
        mgr.update_peer_endpoints(vec![PeerEndpointInfo {
            device_id: "peer-sym".to_string(),
            nat_type: "RandomSymmetric".to_string(),
            port_step: 0,
            ipv4_candidates: vec!["203.0.113.50:40000".to_string()],
            ipv6_candidates: Vec::new(),
            online: true,
        }])
        .await;
        assert!(!is_dual_sym_in_cooldown(&mgr.dual_sym_failed_until, "peer-sym").await);

        // Manual reconnect (force_repunch_peers) also clears dual-symmetric backoff.
        let _ = record_dual_sym_failure(
            &mgr.dual_sym_failed_until,
            &mgr.dual_sym_failure_counts,
            "peer-sym",
        )
        .await;
        let _ = record_dual_sym_failure(
            &mgr.dual_sym_failed_until,
            &mgr.dual_sym_failure_counts,
            "peer-sym",
        )
        .await;
        assert!(is_dual_sym_in_cooldown(&mgr.dual_sym_failed_until, "peer-sym").await);
        mgr.force_repunch_peers().await;
        assert!(!is_dual_sym_in_cooldown(&mgr.dual_sym_failed_until, "peer-sym").await);

        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn wave28i_evict_dead_sessions_skips_write_lock_when_none_dead() {
        let cfg = AgentConfig {
            device_id: "wave28i-evict".to_string(),
            master_token: "wave28i-secret".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.warm_pool().stop();

        // Hold an active read lock on sessions; evict_dead_sessions_inner must complete
        // immediately without blocking for a write lock when 0 dead sessions exist.
        let _read_guard = mgr.sessions.read().await;
        let ctx = mgr.reconcile_ctx();
        let evicted = tokio::time::timeout(
            Duration::from_millis(200),
            evict_dead_sessions_inner(&ctx),
        )
        .await
        .expect("evict_dead_sessions_inner must not wait for write lock when 0 dead sessions");
        assert!(!evicted);
        drop(_read_guard);

        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn wave32_coordinated_repunch_clears_ipv6_cooldown_bypasses_tiebreaker_and_debounces() {
        // Largest device_id ("win-home-host" > "android-peer") normally does NOT initiate offers.
        let cfg = AgentConfig {
            device_id: "win-home-host".to_string(),
            master_token: "wave32-secret".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.warm_pool().stop();

        let (ws_tx, mut ws_rx) = mpsc::channel(32);
        mgr.set_ws_sender(Some(ws_tx)).await;

        let mut net = NetworkConfig::default();
        net.members = vec![
            p2p_proto::MemberConfig {
                device_id: "win-home-host".to_string(),
                name: "win-home-host".to_string(),
                virtual_ip: Some("10.3.1.1".to_string()),
                shared_routes: Vec::new(),
                role_hint: Some("host".to_string()),
            },
            p2p_proto::MemberConfig {
                device_id: "android-peer".to_string(),
                name: "android-peer".to_string(),
                virtual_ip: Some("10.3.1.4".to_string()),
                shared_routes: Vec::new(),
                role_hint: Some("guest".to_string()),
            },
        ];
        mgr.apply_network_config(net).await.unwrap();

        // Populate an active IPv6 cooldown for android-peer.
        mgr.ipv6_failed_until
            .write()
            .await
            .insert("android-peer".to_string(), Instant::now() + Duration::from_secs(120));
        mgr.ipv6_failure_counts
            .write()
            .await
            .insert("android-peer".to_string(), 2);
        assert!(is_ipv6_in_cooldown(&mgr.ipv6_failed_until, "android-peer").await);

        // Drain any initial messages from apply_network_config.
        while ws_rx.try_recv().is_ok() {}

        // First coordinated repunch must execute, clear IPv6 cooldown, emit LinkReport + Heartbeat
        // + PunchOffer(force_repunch=true) even though "win-home-host" > "android-peer".
        assert!(mgr.execute_coordinated_repunch().await);
        assert!(!is_ipv6_in_cooldown(&mgr.ipv6_failed_until, "android-peer").await);
        assert!(mgr.ipv6_failure_counts.read().await.is_empty());

        let mut saw_heartbeat = false;
        let mut saw_forced_offer = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while let Ok(Some(msg)) = tokio::time::timeout_at(deadline, ws_rx.recv()).await {
            match msg {
                AgentToController::Heartbeat { .. } => saw_heartbeat = true,
                AgentToController::PunchOffer {
                    to_device_id,
                    force_repunch,
                    ..
                } if to_device_id == "android-peer" => {
                    assert!(force_repunch, "manual repunch must set force_repunch=true");
                    saw_forced_offer = true;
                    break;
                }
                _ => {}
            }
        }
        assert!(saw_heartbeat, "Phase 2 must send refreshed Heartbeat");
        assert!(
            saw_forced_offer,
            "Phase 3 must bypass device_id tiebreaker and emit force_repunch PunchOffer"
        );

        // Immediate second trigger within REPUNCH_DEBOUNCE (3s) must coalesce/debounce.
        assert!(
            !mgr.execute_coordinated_repunch().await,
            "second coordinated repunch within debounce window must return false"
        );

        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn wave32_force_repunch_offer_evicts_healthy_session_with_rate_limit() {
        let cfg = AgentConfig {
            device_id: "win-home-host".to_string(),
            master_token: "wave32-evict-secret".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let psk = cfg.derive_psk_bytes().unwrap();
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.warm_pool().stop();

        // Insert a healthy established session for peer-a on unchanged IP.
        let sock_a = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let sock_b = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let addr_a = sock_a.local_addr().unwrap();
        let addr_b = sock_b.local_addr().unwrap();
        let t_a: Arc<dyn TunnelTransport> = Arc::new(UdpTransport::single(sock_a, addr_b));
        let t_b: Arc<dyn TunnelTransport> = Arc::new(UdpTransport::single(sock_b, addr_a));
        let tcfg = TunnelConfig {
            psk,
            ..TunnelConfig::default()
        };
        let (res_a, res_b) = tokio::join!(
            TunnelSession::connect_initiator(t_a, tcfg.clone()),
            TunnelSession::accept_responder(t_b, tcfg.clone()),
        );
        let (sess_a, rx_a) = res_a.unwrap();
        let (sess_b, _rx_b) = res_b.unwrap();

        mgr.register_session(
            "peer-a".to_string(),
            sess_a,
            rx_a,
            LinkPathKind::PunchIpv4,
            addr_b.to_string(),
        )
        .await;
        assert!(mgr.get_peer("peer-a").await.is_some());

        // 1) Normal offer (force_repunch=false) on unchanged IP must NOT evict healthy session.
        mgr.handle_peer_candidates_with_flags(
            "peer-a".to_string(),
            "sess-normal".to_string(),
            false,
            vec![addr_b.to_string()],
            Vec::new(),
            "Cone".to_string(),
            0,
            false,
        )
        .await;
        assert!(
            mgr.get_peer("peer-a").await.is_some(),
            "normal offer on unchanged IP must preserve healthy session"
        );

        // 2) Forced offer (force_repunch=true) MUST evict the healthy session even on unchanged IP
        // (empty candidates avoids 6s responder handshake timeout so the 5s cooldown is still active in step 3).
        mgr.handle_peer_candidates_with_flags(
            "peer-a".to_string(),
            "sess-forced-1".to_string(),
            false,
            Vec::new(),
            Vec::new(),
            "Cone".to_string(),
            0,
            true,
        )
        .await;
        assert!(
            mgr.get_peer("peer-a").await.is_none(),
            "force_repunch=true offer must evict existing session on first trigger"
        );

        // 3) Re-register a fresh session and immediately send another force_repunch=true offer
        // within PEER_FORCE_EVICT_COOLDOWN (5s): anti-thrash guard must preserve it.
        let sock_c = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let sock_d = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let addr_c = sock_c.local_addr().unwrap();
        let addr_d = sock_d.local_addr().unwrap();
        let t_c: Arc<dyn TunnelTransport> = Arc::new(UdpTransport::single(sock_c, addr_d));
        let t_d: Arc<dyn TunnelTransport> = Arc::new(UdpTransport::single(sock_d, addr_c));
        let (res_c, res_d) = tokio::join!(
            TunnelSession::connect_initiator(t_c, tcfg.clone()),
            TunnelSession::accept_responder(t_d, tcfg),
        );
        let (sess_c, rx_c) = res_c.unwrap();
        let (sess_d, _rx_d) = res_d.unwrap();
        mgr.register_session(
            "peer-a".to_string(),
            sess_c,
            rx_c,
            LinkPathKind::DirectIpv6,
            addr_d.to_string(),
        )
        .await;

        mgr.handle_peer_candidates_with_flags(
            "peer-a".to_string(),
            "sess-forced-2".to_string(),
            false,
            Vec::new(),
            Vec::new(),
            "Cone".to_string(),
            0,
            true,
        )
        .await;
        assert!(
            mgr.get_peer("peer-a").await.is_some(),
            "second force_repunch=true within cooldown must be rate-limited"
        );

        sess_b.close().await;
        sess_d.close().await;
        mgr.shutdown().await;
    }

    #[tokio::test]
    async fn wave32_post_repunch_session_protected_from_stale_offer_and_glare() {
        let cfg = AgentConfig {
            device_id: "node-aaa".to_string(),
            master_token: "wave32-glare-secret".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let psk = cfg.derive_psk_bytes().unwrap();
        let mgr = SessionManager::new(cfg).unwrap();
        mgr.warm_pool().stop();

        // Simulate a coordinated repunch that just started, followed by a brand-new
        // post-repunch session established after `last_repunch_started`.
        *mgr.last_repunch_started.write().await = Some(Instant::now());
        tokio::time::sleep(Duration::from_millis(5)).await;

        let sock_a = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let sock_b = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let addr_a = sock_a.local_addr().unwrap();
        let addr_b = sock_b.local_addr().unwrap();
        let t_a: Arc<dyn TunnelTransport> = Arc::new(UdpTransport::single(sock_a, addr_b));
        let t_b: Arc<dyn TunnelTransport> = Arc::new(UdpTransport::single(sock_b, addr_a));
        let tcfg = TunnelConfig {
            psk,
            ..TunnelConfig::default()
        };
        let (res_a, res_b) = tokio::join!(
            TunnelSession::connect_initiator(t_a, tcfg.clone()),
            TunnelSession::accept_responder(t_b, tcfg),
        );
        let (sess_a, rx_a) = res_a.unwrap();
        let (sess_b, _rx_b) = res_b.unwrap();

        mgr.register_session(
            "node-zzz".to_string(),
            sess_a,
            rx_a,
            LinkPathKind::DirectIpv6,
            addr_b.to_string(),
        )
        .await;

        // 1) A normal offer (force_repunch=false) must NOT evict the brand-new post-repunch session.
        mgr.handle_peer_candidates_with_flags(
            "node-zzz".to_string(),
            "sess-stale-normal".to_string(),
            false,
            vec![addr_b.to_string()],
            Vec::new(),
            "Cone".to_string(),
            0,
            false,
        )
        .await;
        assert!(
            mgr.get_peer("node-zzz").await.is_some(),
            "normal offer must not evict a brand-new post-repunch session"
        );

        // 2) Dual-side glare: a simultaneous force_repunch=true offer from a higher device_id
        // ("node-zzz" > "node-aaa") within REPUNCH_DEBOUNCE must NOT evict the brand-new session.
        mgr.handle_peer_candidates_with_flags(
            "node-zzz".to_string(),
            "sess-glare-forced".to_string(),
            false,
            Vec::new(),
            Vec::new(),
            "Cone".to_string(),
            0,
            true,
        )
        .await;
        assert!(
            mgr.get_peer("node-zzz").await.is_some(),
            "post-repunch glare guard must protect fresh session from higher device_id force_repunch"
        );

        sess_b.close().await;
        mgr.shutdown().await;
    }

    #[test]
    fn wave_b_ipv6_candidate_parsing_filters_and_collects_up_to_three() {
        assert!(!is_public_ipv6("2001::1".parse().unwrap()));
        assert!(!is_public_ipv6("2002:c000:0201::1".parse().unwrap()));
        assert!(!is_public_ipv6("2001:db8::1".parse().unwrap()));
        assert!(!is_public_ipv6("::ffff:192.0.2.1".parse().unwrap()));
        assert!(is_public_ipv6("2408:8207::1".parse().unwrap()));

        let raw = vec![
            "[2001::1]:40000".to_string(),
            "[2001:db8::1]:40001".to_string(),
            "[2408:8207::1]:40002".to_string(),
            "[2408:8207::1]:40002".to_string(),
            "[2409:8a00::2]:40003".to_string(),
            "[2606:4700::3]:40004".to_string(),
            "[240e:1111::4]:40005".to_string(),
        ];
        let parsed = parse_ipv6_candidates_up_to(&raw, MAX_IPV6_CANDIDATES);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0], "[2408:8207::1]:40002".parse().unwrap());
        assert_eq!(parsed[1], "[2409:8a00::2]:40003".parse().unwrap());
        assert_eq!(parsed[2], "[2606:4700::3]:40004".parse().unwrap());

        let offered = collect_ipv6_offer_candidates(
            Some("[2408:8207::99]:51000".parse().unwrap()),
            Some("2409:8a00::2".parse().unwrap()),
            &[
                "2001::1".parse().unwrap(),
                "2606:4700::3".parse().unwrap(),
                "240e:1111::4".parse().unwrap(),
            ],
            51000,
            MAX_IPV6_CANDIDATES,
        );
        assert_eq!(
            offered,
            vec![
                "[2408:8207::99]:51000".to_string(),
                "[2409:8a00::2]:51000".to_string(),
                "[2606:4700::3]:51000".to_string(),
            ]
        );
    }

    #[tokio::test]
    async fn wave_b_prune_stale_state_frees_idle_host_udp_and_removed_peers() {
        let cfg = AgentConfig {
            device_id: "node-prune".to_string(),
            master_token: "tok".to_string(),
            controller_url: "http://127.0.0.1:18080".to_string(),
            ..AgentConfig::default()
        };
        let mgr = SessionManager::new(cfg).unwrap();

        let sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let rx_task = tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(60)).await;
        });
        let stale_ts = Instant::now() - Duration::from_secs(200);
        mgr.host_udp_sockets.write().await.insert(
            ("removed-peer".to_string(), 1),
            HostUdpSocketEntry {
                target: "127.0.0.1:47998".to_string(),
                socket: sock,
                rx_task,
                last_activity: stale_ts,
                last_client_port: Some(50000),
            },
        );
        mgr.pending_client_ports
            .write()
            .await
            .insert(("removed-peer".to_string(), 1), 50000);
        mgr.known_peers.write().await.insert(
            "removed-peer".to_string(),
            PeerEndpointInfo {
                device_id: "removed-peer".to_string(),
                nat_type: "Cone".to_string(),
                port_step: 1,
                ipv4_candidates: Vec::new(),
                ipv6_candidates: Vec::new(),
                online: false,
            },
        );
        mgr.known_peer_nats
            .write()
            .await
            .insert("removed-peer".to_string(), "Cone".to_string());
        mgr.peer_reconnected_at
            .write()
            .await
            .insert("removed-peer".to_string(), Instant::now() - Duration::from_secs(700));
        mgr.ipv6_failure_counts
            .write()
            .await
            .insert("removed-peer".to_string(), 2);
        mgr.dual_sym_failure_counts
            .write()
            .await
            .insert("removed-peer".to_string(), 3);

        let ctx = mgr.reconcile_ctx();
        let empty_targets = BTreeSet::new();
        ctx.prune_stale_state_with_ttl(
            &empty_targets,
            HOST_UDP_IDLE_PRUNE,
            HOST_UDP_DISCONNECTED_PRUNE,
            STALE_REMOVED_PEER_TTL,
        )
        .await;

        assert!(mgr.host_udp_sockets.read().await.is_empty());
        assert!(mgr.pending_client_ports.read().await.is_empty());
        assert!(mgr.known_peers.read().await.is_empty());
        assert!(mgr.known_peer_nats.read().await.is_empty());
        assert!(mgr.peer_reconnected_at.read().await.is_empty());
        assert!(mgr.ipv6_failure_counts.read().await.is_empty());
        assert!(mgr.dual_sym_failure_counts.read().await.is_empty());

        mgr.shutdown().await;
    }
}
