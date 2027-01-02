//! Automatic network candidate discovery (IPv6 global unicast + IPv4 STUN/NAT).
//!
//! Uses non-sending UDP routing probes for global IPv6 discovery and short-timeout
//! RFC 5389 STUN probes from `p2p-core` for IPv4 NAT behavior classification.
//! Loopback controller URLs (`127.0.0.1`, `localhost`, `[::1]`) cleanly bypass
//! external STUN queries so local/CI tests remain fast and deterministic.

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket as StdUdpSocket};
use std::sync::Arc;
use std::time::{Duration, Instant};

use p2p_core::constants::{
    nat_name, DOMESTIC_STUN_SERVERS, NAT_CONE, NAT_LINEAR_SYMMETRIC, NAT_NONE,
    NAT_RANDOM_SYMMETRIC, NAT_UNCLASSIFIED,
};
use p2p_core::stun::{discover_mapped_concurrent, normalize_server, probe_nat_behavior_concurrent};
use tokio::net::UdpSocket;
use tracing::{debug, trace};

use crate::warm_pool::{WarmUdpEntry, WarmUdpPool};

const IPV6_PROBE_TARGETS: &[&str] = &[
    "[2400:3200::1]:53",
    "[2402:4e00::]:53",
    "[2606:4700:4700::1111]:53",
];
const IPV6_MULTI_PROBE_TARGETS: &[&str] = &[
    "[2400:3200::1]:53",
    "[2402:4e00::]:53",
    "[2606:4700:4700::1111]:53",
];
const IPV4_PROBE_TARGETS: &[&str] = &["223.5.5.5:53", "1.1.1.1:53", "8.8.8.8:53"];
const STUN_PROBE_TOTAL_TIMEOUT: Duration = Duration::from_secs(3);
const STUN_SOCKET_RESOLVE_TIMEOUT: Duration = Duration::from_secs(3);
const IPV6_STUN_PROBE_TIMEOUT: Duration = Duration::from_millis(1200);
const IPV6_STUN_DNS_TIMEOUT: Duration = Duration::from_millis(400);
const OUTER_TIMEOUT_MARGIN: Duration = Duration::from_millis(1000);

fn build_effective_stun_servers(
    stun_servers: &[String],
    controller_stun_addr: Option<&str>,
) -> Vec<String> {
    let mut servers: Vec<String> = if stun_servers.is_empty() {
        DOMESTIC_STUN_SERVERS
            .iter()
            .map(|s| (*s).to_string())
            .collect()
    } else {
        stun_servers.to_vec()
    };

    if let Some(ctrl_stun) = controller_stun_addr
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        servers.retain(|s| !s.eq_ignore_ascii_case(ctrl_stun));
        servers.insert(0, ctrl_stun.to_string());
    }
    servers
}

/// Cached discovery snapshot advertised in `Register` / `Heartbeat` and punch offers.
#[derive(Debug, Clone)]
pub struct DiscoveredCandidates {
    pub nat_type: String,
    pub port_step: i32,
    pub ipv4_candidates: Vec<String>,
    pub ipv6_candidates: Vec<String>,
    pub updated_at: Instant,
}

impl DiscoveredCandidates {
    /// Returns `true` if the cached snapshot is older than `max_age`.
    pub fn is_stale(&self, max_age: Duration) -> bool {
        self.updated_at.elapsed() >= max_age
    }
}

/// Returns `true` when `url` points to a loopback host (`127.0.0.0/8`, `localhost`, `::1`).
pub fn is_loopback_controller(url: &str) -> bool {
    let trimmed = url.trim();
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .or_else(|| trimmed.strip_prefix("wss://"))
        .or_else(|| trimmed.strip_prefix("ws://"))
        .unwrap_or(trimmed);

    let authority = without_scheme.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, rest)| rest);

    let host = if let Some(rest) = host_port.strip_prefix('[') {
        match rest.split_once(']') {
            Some((v6, _)) => v6,
            None => return false,
        }
    } else if host_port.matches(':').count() == 1 {
        host_port.rsplit_once(':').map_or(host_port, |(h, _)| h)
    } else {
        host_port
    };

    let host = host.trim().trim_end_matches('.');
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Returns `true` for globally routable unicast IPv6 addresses inside `2000::/3`,
/// explicitly filtering out unspecified (`::`), loopback (`::1`), link-local (`fe80::/10`),
/// ULA (`fc00::/7`), multicast (`ff00::/8`), IPv4-mapped (`::ffff:0:0/96`), NAT64
/// (`64:ff9b::/96`), Teredo (`2001::/32`), Benchmarking (`2001:2::/48`), ORCHID
/// (`2001:10::/28`, `2001:20::/28`), Documentation (`2001:db8::/32`), and 6to4 (`2002::/16`).
pub fn is_global_unicast_ipv6(addr: Ipv6Addr) -> bool {
    if addr.is_unspecified()
        || addr.is_loopback()
        || addr.is_multicast()
        || addr.to_ipv4_mapped().is_some()
    {
        return false;
    }
    let seg = addr.segments();
    let is_nat64 = seg[0] == 0x0064
        && seg[1] == 0xff9b
        && seg[2] == 0
        && seg[3] == 0
        && seg[4] == 0
        && seg[5] == 0;
    if is_nat64 {
        return false;
    }
    // Require IANA global unicast space (2000::/3).
    if (seg[0] & 0xe000) != 0x2000 {
        return false;
    }
    // Exclude non-routable / tunneled / special-purpose ranges within 2000::/3.
    let is_teredo = seg[0] == 0x2001 && seg[1] == 0x0000;
    let is_benchmarking = seg[0] == 0x2001 && seg[1] == 0x0002 && seg[2] == 0x0000;
    let is_orchid =
        seg[0] == 0x2001 && ((seg[1] & 0xfff0) == 0x0010 || (seg[1] & 0xfff0) == 0x0020);
    let is_documentation = seg[0] == 0x2001 && seg[1] == 0x0db8;
    let is_6to4 = seg[0] == 0x2002;
    !(is_teredo || is_benchmarking || is_orchid || is_documentation || is_6to4)
}

/// Probe the OS IPv6 routing table via a non-sending UDP `connect` and return the
/// preferred global unicast IPv6 address, if one is available.
pub fn discover_global_ipv6() -> Option<Ipv6Addr> {
    for target in IPV6_PROBE_TARGETS {
        let Ok(socket) = StdUdpSocket::bind("[::]:0") else {
            continue;
        };
        if socket.connect(target).is_err() {
            continue;
        }
        if let Ok(SocketAddr::V6(local)) = socket.local_addr() {
            let ip = *local.ip();
            if is_global_unicast_ipv6(ip) {
                return Some(ip);
            }
            trace!(%ip, target, "Ignoring non-global IPv6 route address");
        }
    }
    None
}

/// Probe the OS IPv6 routing table across multiple domestic and global targets
/// via non-sending UDP `connect` and return up to `max` deduplicated global unicast
/// IPv6 addresses.
pub fn discover_global_ipv6_candidates_up_to(max: usize) -> Vec<Ipv6Addr> {
    if max == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(max.min(IPV6_MULTI_PROBE_TARGETS.len()));
    for target in IPV6_MULTI_PROBE_TARGETS {
        if out.len() >= max {
            break;
        }
        let Ok(socket) = StdUdpSocket::bind("[::]:0") else {
            continue;
        };
        if socket.connect(target).is_err() {
            continue;
        }
        if let Ok(SocketAddr::V6(local)) = socket.local_addr() {
            let ip = *local.ip();
            if is_global_unicast_ipv6(ip) {
                if !out.contains(&ip) {
                    out.push(ip);
                }
            } else {
                trace!(%ip, target, "Ignoring non-global IPv6 route address");
            }
        }
    }
    out
}

/// Probe the OS IPv6 routing table across multiple domestic and global targets
/// via non-sending UDP `connect` and return up to 2 deduplicated global unicast
/// IPv6 addresses.
pub fn discover_global_ipv6_candidates() -> Vec<Ipv6Addr> {
    discover_global_ipv6_candidates_up_to(2)
}

/// Probe the OS IPv4 routing table via a non-sending UDP `connect` and return the
/// preferred local IPv4 interface address, if it is non-loopback and non-unspecified.
pub fn discover_local_ipv4() -> Option<Ipv4Addr> {
    for target in IPV4_PROBE_TARGETS {
        let Ok(socket) = StdUdpSocket::bind("0.0.0.0:0") else {
            continue;
        };
        if socket.connect(target).is_err() {
            continue;
        }
        if let Ok(SocketAddr::V4(local)) = socket.local_addr() {
            let ip = *local.ip();
            if !ip.is_loopback() && !ip.is_unspecified() {
                return Some(ip);
            }
            trace!(%ip, target, "Ignoring non-usable local IPv4 route address");
        }
    }
    None
}

/// Probe IPv4 NAT behavior concurrently via `p2p_core::stun::probe_nat_behavior_concurrent`
/// within a 3-second budget so offline, filtered, or domestic networks never stall.
///
/// Defaults to `DOMESTIC_STUN_SERVERS` when `stun_servers` is empty, and falls back to
/// `"Cone"` when only a single STUN endpoint responds (port delta unmeasurable).
/// Returns `(nat_type_name, port_step, ipv4_candidates)`.
pub async fn discover_ipv4_nat(stun_servers: &[String]) -> (String, i32, Vec<String>) {
    discover_ipv4_nat_with_controller_stun(stun_servers, None).await
}

/// Normalize display spelling of NAT type labels returned by `p2p-core` without
/// changing golden-parity constants in `p2p-core`.
pub fn normalize_nat_display(label: &str) -> &str {
    match label {
        "LinearSymmeric" => "LinearSymmetric",
        "RandomSymmeric" => "RandomSymmetric",
        other => other,
    }
}

/// Same as `discover_ipv4_nat`, prepending `controller_stun_addr` (when provided) as the #1
/// STUN server and guaranteeing the inner STUN probe finishes before the outer safety timeout.
pub async fn discover_ipv4_nat_with_controller_stun(
    stun_servers: &[String],
    controller_stun_addr: Option<&str>,
) -> (String, i32, Vec<String>) {
    discover_ipv4_nat_with_pool(stun_servers, controller_stun_addr, None).await
}

/// Same as `discover_ipv4_nat_with_controller_stun`, reusing up to 2 sockets from
/// `warm_pool` when available (and returning them back to the pool afterwards) so
/// startup/periodic discovery does not burn and discard throwaway sockets.
pub async fn discover_ipv4_nat_with_pool(
    stun_servers: &[String],
    controller_stun_addr: Option<&str>,
    warm_pool: Option<&WarmUdpPool>,
) -> (String, i32, Vec<String>) {
    let checked_out: Vec<WarmUdpEntry> = warm_pool.map(|p| p.checkout(2)).unwrap_or_default();
    let mut sockets: Vec<Arc<UdpSocket>> = checked_out
        .iter()
        .map(|entry| Arc::clone(&entry.socket))
        .collect();
    while sockets.len() < 2 {
        match UdpSocket::bind("0.0.0.0:0").await {
            Ok(sock) => sockets.push(Arc::new(sock)),
            Err(_) if !sockets.is_empty() => break,
            Err(_) => {
                if let Some(pool) = warm_pool {
                    pool.return_entries(checked_out);
                }
                return ("unknown".to_string(), 1, Vec::new());
            }
        }
    }

    let effective_servers = build_effective_stun_servers(stun_servers, controller_stun_addr);

    let probe_fut = probe_nat_behavior_concurrent(
        &sockets,
        &effective_servers,
        STUN_PROBE_TOTAL_TIMEOUT,
        1,
        "multi-first",
    );

    let summary_res =
        tokio::time::timeout(STUN_PROBE_TOTAL_TIMEOUT + OUTER_TIMEOUT_MARGIN, probe_fut).await;

    if let Some(pool) = warm_pool {
        if !checked_out.is_empty() {
            pool.return_entries(checked_out);
        }
    }

    let summary = match summary_res {
        Ok(Ok(summary)) => summary,
        Ok(Err(e)) => {
            debug!(error = %e, "IPv4 STUN NAT probe failed");
            return ("unknown".to_string(), 1, Vec::new());
        }
        Err(_) => {
            debug!("IPv4 STUN NAT probe timed out");
            return ("unknown".to_string(), 1, Vec::new());
        }
    };

    let mut seen = HashSet::new();
    let mut candidates = Vec::new();
    for probe in &summary.probes {
        if let Some(mapped) = probe.primary_mapped {
            if mapped.is_ipv4() {
                let s = mapped.to_string();
                if seen.insert(s.clone()) {
                    candidates.push(s);
                }
            }
        }
    }

    let nat_label = if candidates.is_empty() && summary.inferred_nat_type == NAT_NONE {
        "unknown".to_string()
    } else {
        normalize_nat_display(nat_name(summary.inferred_nat_type)).to_string()
    };
    let port_step = if summary.inferred_port_step != 0 {
        summary.inferred_port_step
    } else {
        1
    };

    (nat_label, port_step, candidates)
}

/// Resolve the externally reachable `SocketAddr` for an already-bound UDP socket.
///
/// - Loopback sockets return `local_addr()` immediately with no external STUN traffic.
/// - Global unicast IPv6 sockets return `local_addr()`, and unspecified `[::]:port`
///   sockets combine `discover_global_ipv6()` with the bound port.
/// - Non-loopback IPv4 sockets query STUN concurrently (defaulting to `DOMESTIC_STUN_SERVERS`).
pub async fn resolve_socket_public_addr(
    socket: &UdpSocket,
    stun_servers: &[String],
) -> Option<SocketAddr> {
    resolve_socket_public_addr_with_controller_stun(socket, stun_servers, None).await
}

/// Collect explicit STUN servers that can actually be reached over IPv6
/// (IPv6 literals directly, or hostnames resolving an AAAA record within a short DNS budget).
/// IPv4 literals are skipped immediately with zero DNS/network overhead.
async fn collect_ipv6_stun_servers(
    stun_servers: &[String],
    controller_stun_addr: Option<&str>,
) -> Vec<String> {
    let mut raw_candidates: Vec<&str> = Vec::new();
    if let Some(ctrl) = controller_stun_addr
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        raw_candidates.push(ctrl);
    }
    for s in stun_servers {
        let trimmed = s.trim();
        if !trimmed.is_empty() && !raw_candidates.iter().any(|e| e.eq_ignore_ascii_case(trimmed)) {
            raw_candidates.push(trimmed);
        }
    }

    let mut v6_servers = Vec::new();
    for server in raw_candidates {
        let Ok((host, port)) = normalize_server(server, 3478) else {
            continue;
        };
        if host.parse::<Ipv4Addr>().is_ok() {
            continue;
        }
        if let Ok(v6_ip) = host.parse::<Ipv6Addr>() {
            v6_servers.push(SocketAddr::new(IpAddr::V6(v6_ip), port).to_string());
            continue;
        }
        let lookup = tokio::time::timeout(
            IPV6_STUN_DNS_TIMEOUT,
            tokio::net::lookup_host((host, port)),
        )
        .await;
        if let Ok(Ok(addrs)) = lookup {
            if let Some(v6_addr) = addrs.into_iter().find(|a| a.is_ipv6()) {
                v6_servers.push(v6_addr.to_string());
            }
        }
    }
    v6_servers
}

/// Same as `resolve_socket_public_addr`, prepending `controller_stun_addr` (when provided)
/// as the #1 STUN server.
///
/// For IPv6 sockets, runs a fast IPv6 STUN probe (~1.2s) whenever `controller_stun_addr`
/// or an explicit STUN server resolves an IPv6 address (detecting NAT66/NPTv6 and proving
/// outbound IPv6 liveness), gracefully falling back to local `discover_global_ipv6()` when
/// controller STUN is IPv4-only or unreachable.
pub async fn resolve_socket_public_addr_with_controller_stun(
    socket: &UdpSocket,
    stun_servers: &[String],
    controller_stun_addr: Option<&str>,
) -> Option<SocketAddr> {
    let local = socket.local_addr().ok()?;
    if local.ip().is_loopback() {
        return Some(local);
    }

    if let IpAddr::V6(v6) = local.ip() {
        if v6.is_unspecified() || is_global_unicast_ipv6(v6) {
            let v6_stun_servers =
                collect_ipv6_stun_servers(stun_servers, controller_stun_addr).await;
            if !v6_stun_servers.is_empty() {
                let stun_fut =
                    discover_mapped_concurrent(socket, &v6_stun_servers, IPV6_STUN_PROBE_TIMEOUT);
                if let Ok(res) = tokio::time::timeout(
                    IPV6_STUN_PROBE_TIMEOUT + Duration::from_millis(300),
                    stun_fut,
                )
                .await
                {
                    if let Some(SocketAddr::V6(mapped_v6)) = res.mapped {
                        if is_global_unicast_ipv6(*mapped_v6.ip()) {
                            return Some(SocketAddr::V6(mapped_v6));
                        }
                    }
                }
            }
        }
        if is_global_unicast_ipv6(v6) {
            return Some(local);
        }
        if v6.is_unspecified() {
            let port = local.port();
            return tokio::task::spawn_blocking(discover_global_ipv6)
                .await
                .ok()
                .flatten()
                .map(|ip| SocketAddr::new(IpAddr::V6(ip), port));
        }
    }

    let effective_servers = build_effective_stun_servers(stun_servers, controller_stun_addr);

    let stun_fut =
        discover_mapped_concurrent(socket, &effective_servers, STUN_SOCKET_RESOLVE_TIMEOUT);
    match tokio::time::timeout(STUN_SOCKET_RESOLVE_TIMEOUT + OUTER_TIMEOUT_MARGIN, stun_fut).await {
        Ok(res) => res.mapped,
        Err(_) => {
            debug!(%local, "STUN mapped address lookup timed out");
            None
        }
    }
}

/// Perform full candidate discovery for registering/advertising this agent.
///
/// When `controller_url` is a loopback URL, external STUN probes are skipped so
/// local and CI environments stay fast and deterministic.
pub async fn discover_candidates(
    controller_url: &str,
    stun_servers: &[String],
) -> DiscoveredCandidates {
    discover_candidates_with_options(controller_url, stun_servers, false).await
}

/// Perform candidate discovery with optional IPv6 suppression.
///
/// When `disable_ipv6` is `true`, `ipv6_candidates` is left empty while IPv4
/// STUN/NAT discovery still executes (unless `controller_url` is loopback).
pub async fn discover_candidates_with_options(
    controller_url: &str,
    stun_servers: &[String],
    disable_ipv6: bool,
) -> DiscoveredCandidates {
    discover_candidates_with_controller_stun(controller_url, stun_servers, disable_ipv6, None).await
}

/// Perform candidate discovery with optional IPv6 suppression and controller-hosted STUN
/// address prepended as the #1 STUN server, running IPv4 STUN and global IPv6 discovery
/// concurrently.
pub async fn discover_candidates_with_controller_stun(
    controller_url: &str,
    stun_servers: &[String],
    disable_ipv6: bool,
    controller_stun_addr: Option<&str>,
) -> DiscoveredCandidates {
    discover_candidates_with_pool(
        controller_url,
        stun_servers,
        disable_ipv6,
        controller_stun_addr,
        None,
    )
    .await
}

/// Same as `discover_candidates_with_controller_stun`, reusing warm sockets from
/// `warm_pool` when available.
pub async fn discover_candidates_with_pool(
    controller_url: &str,
    stun_servers: &[String],
    disable_ipv6: bool,
    controller_stun_addr: Option<&str>,
    warm_pool: Option<&WarmUdpPool>,
) -> DiscoveredCandidates {
    if is_loopback_controller(controller_url) {
        return DiscoveredCandidates {
            nat_type: "cone".to_string(),
            port_step: 1,
            ipv4_candidates: Vec::new(),
            ipv6_candidates: Vec::new(),
            updated_at: Instant::now(),
        };
    }

    let v6_fut = async {
        if disable_ipv6 {
            Vec::new()
        } else {
            tokio::task::spawn_blocking(discover_global_ipv6_candidates)
                .await
                .unwrap_or_default()
        }
    };
    let v4_fut = discover_ipv4_nat_with_pool(stun_servers, controller_stun_addr, warm_pool);
    let (v6_addrs, (nat_type, port_step, ipv4_candidates)) = tokio::join!(v6_fut, v4_fut);
    let ipv6_candidates = v6_addrs
        .into_iter()
        .take(2)
        .map(|v6| format!("[{v6}]:0"))
        .collect();

    DiscoveredCandidates {
        nat_type,
        port_step,
        ipv4_candidates,
        ipv6_candidates,
        updated_at: Instant::now(),
    }
}

/// Convert a signaling `nat_type` string into `p2p_core`'s numeric NAT enum.
pub fn parse_nat_type(label: &str) -> i32 {
    match label.trim().to_ascii_lowercase().as_str() {
        "none" | "open" => NAT_NONE,
        "cone" | "full_cone" | "restricted_cone" | "port_restricted" => NAT_CONE,
        "linearsymmeric" | "linearsymmetric" | "linear_symmetric" | "symmetric_linear" => {
            NAT_LINEAR_SYMMETRIC
        }
        "randomsymmeric" | "randomsymmetric" | "random_symmetric" | "symmetric_random"
        | "symmetric" => NAT_RANDOM_SYMMETRIC,
        _ => NAT_UNCLASSIFIED,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_controller_detection() {
        assert!(is_loopback_controller("http://127.0.0.1:18080"));
        assert!(is_loopback_controller(
            "ws://127.0.0.1:18080/ws/agent?token=abc"
        ));
        assert!(is_loopback_controller("http://localhost:8080/api"));
        assert!(is_loopback_controller("https://LOCALHOST:8443"));
        assert!(is_loopback_controller("http://[::1]:18080"));
        assert!(is_loopback_controller("ws://[::1]:18080/ws/agent"));
        assert!(is_loopback_controller("127.0.0.2:9000"));

        assert!(!is_loopback_controller("https://controller.example.com"));
        assert!(!is_loopback_controller("http://192.0.2.10:18080"));
        assert!(!is_loopback_controller("http://[2001:db8::1]:18080"));
    }

    #[test]
    fn global_unicast_ipv6_filtering() {
        assert!(!is_global_unicast_ipv6("::".parse().unwrap()));
        assert!(!is_global_unicast_ipv6("::1".parse().unwrap()));
        assert!(!is_global_unicast_ipv6("fe80::1".parse().unwrap()));
        assert!(!is_global_unicast_ipv6("febf::1234".parse().unwrap()));
        assert!(!is_global_unicast_ipv6("fc00::1".parse().unwrap()));
        assert!(!is_global_unicast_ipv6(
            "fd12:3456:789a::1".parse().unwrap()
        ));
        assert!(!is_global_unicast_ipv6("ff02::1".parse().unwrap()));
        assert!(!is_global_unicast_ipv6("::ffff:192.0.2.1".parse().unwrap()));
        // Special-purpose / tunneled prefixes must be rejected:
        assert!(!is_global_unicast_ipv6("2001::1".parse().unwrap())); // Teredo
        assert!(!is_global_unicast_ipv6(
            "2001:0:4136:e378:8000:63bf:3fff:fdd2".parse().unwrap()
        )); // Teredo
        assert!(!is_global_unicast_ipv6("2002:c000:0201::1".parse().unwrap())); // 6to4
        assert!(!is_global_unicast_ipv6("2001:db8::1".parse().unwrap())); // Documentation
        assert!(!is_global_unicast_ipv6("2001:2::1".parse().unwrap())); // Benchmarking
        assert!(!is_global_unicast_ipv6("2001:10::1".parse().unwrap())); // ORCHID
        assert!(!is_global_unicast_ipv6("2001:20::1".parse().unwrap())); // ORCHIDv2
        assert!(!is_global_unicast_ipv6("64:ff9b::192.0.2.1".parse().unwrap())); // NAT64
        assert!(!is_global_unicast_ipv6("4000::1".parse().unwrap())); // Outside 2000::/3

        assert!(is_global_unicast_ipv6(
            "2408:8207:1234:5678::1".parse().unwrap()
        ));
        assert!(is_global_unicast_ipv6(
            "2606:4700:4700::1111".parse().unwrap()
        ));
    }

    #[tokio::test]
    async fn ipv6_stun_server_collector_skips_ipv4_literals_and_keeps_ipv6_literals() {
        let out = collect_ipv6_stun_servers(
            &[
                "203.0.113.1:3478".to_string(),
                "[2408:8207::1]:3478".to_string(),
            ],
            Some("198.51.100.1:3478"),
        )
        .await;
        assert_eq!(out, vec!["[2408:8207::1]:3478".to_string()]);

        let only_v4 = collect_ipv6_stun_servers(&[], Some("198.51.100.1:3478")).await;
        assert!(only_v4.is_empty());
    }

    #[test]
    fn parse_nat_type_variants() {
        assert_eq!(parse_nat_type("none"), NAT_NONE);
        assert_eq!(parse_nat_type("Cone"), NAT_CONE);
        assert_eq!(parse_nat_type("LinearSymmeric"), NAT_LINEAR_SYMMETRIC);
        assert_eq!(parse_nat_type("LinearSymmetric"), NAT_LINEAR_SYMMETRIC);
        assert_eq!(parse_nat_type("linear_symmetric"), NAT_LINEAR_SYMMETRIC);
        assert_eq!(parse_nat_type("RandomSymmeric"), NAT_RANDOM_SYMMETRIC);
        assert_eq!(parse_nat_type("RandomSymmetric"), NAT_RANDOM_SYMMETRIC);
        assert_eq!(parse_nat_type("symmetric"), NAT_RANDOM_SYMMETRIC);
        assert_eq!(parse_nat_type("unknown"), NAT_UNCLASSIFIED);
    }

    #[test]
    fn normalize_nat_display_fixes_symmetric_spelling() {
        assert_eq!(normalize_nat_display("LinearSymmeric"), "LinearSymmetric");
        assert_eq!(normalize_nat_display("RandomSymmeric"), "RandomSymmetric");
        assert_eq!(normalize_nat_display("LinearSymmetric"), "LinearSymmetric");
        assert_eq!(normalize_nat_display("RandomSymmetric"), "RandomSymmetric");
        assert_eq!(normalize_nat_display("Cone"), "Cone");
        assert_eq!(normalize_nat_display("None"), "None");
    }

    #[tokio::test]
    async fn resolve_socket_public_addr_returns_loopback_immediately() {
        let sock = UdpSocket::bind("127.0.0.1:0").await.expect("bind");
        let expected = sock.local_addr().expect("local_addr");
        let resolved = resolve_socket_public_addr(&sock, &[]).await;
        assert_eq!(resolved, Some(expected));
    }

    #[tokio::test]
    async fn discover_candidates_loopback_skips_stun() {
        let start = Instant::now();
        let cands = discover_candidates("http://127.0.0.1:18080", &[]).await;
        assert!(start.elapsed() < Duration::from_secs(1));
        assert_eq!(cands.nat_type, "cone");
        assert_eq!(cands.port_step, 1);
        assert!(cands.ipv6_candidates.is_empty());

        let no_v6 = discover_candidates_with_options("http://127.0.0.1:18080", &[], true).await;
        assert!(no_v6.ipv6_candidates.is_empty());
        assert_eq!(no_v6.nat_type, "cone");
    }

    #[tokio::test]
    async fn discover_candidates_disable_ipv6_clears_ipv6_list() {
        let cands = discover_candidates_with_options("https://controller.invalid", &[], true).await;
        assert!(cands.ipv6_candidates.is_empty());
    }

    #[test]
    fn discover_local_ipv4_never_returns_loopback_or_unspecified() {
        if let Some(ip) = discover_local_ipv4() {
            assert!(!ip.is_loopback(), "local IPv4 must not be loopback: {ip}");
            assert!(
                !ip.is_unspecified(),
                "local IPv4 must not be unspecified: {ip}"
            );
        }
    }

    #[test]
    fn discover_global_ipv6_candidates_returns_at_most_two_unique_global_addrs() {
        let addrs = discover_global_ipv6_candidates();
        assert!(
            addrs.len() <= 2,
            "expected at most 2 IPv6 candidates, got {}",
            addrs.len()
        );
        let mut seen = HashSet::new();
        for addr in addrs {
            assert!(
                is_global_unicast_ipv6(addr),
                "expected global unicast IPv6, got {addr}"
            );
            assert!(
                seen.insert(addr),
                "duplicate IPv6 candidate returned: {addr}"
            );
        }
    }

    #[test]
    fn controller_stun_addr_is_prepended_without_duplicates() {
        let out = build_effective_stun_servers(
            &["stun.qq.com:3478".to_string(), "1.2.3.4:3478".to_string()],
            Some(" 1.2.3.4:3478 "),
        );
        assert_eq!(out, vec!["1.2.3.4:3478", "stun.qq.com:3478"]);

        let defaults_with_ctrl = build_effective_stun_servers(&[], Some("198.51.100.1:3478"));
        assert_eq!(defaults_with_ctrl[0], "198.51.100.1:3478");
        assert!(defaults_with_ctrl.len() > 1);
    }
}
