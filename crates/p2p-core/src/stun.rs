//! RFC 5389 STUN Binding client and same-socket multi-STUN NAT behavior probing.
//!
//! Pure packet encoding/decoding functions (`normalize_server`, `format_server`,
//! `build_binding_request`, `parse_mapped_address`) have no network I/O and are
//! verified against the golden vectors in `tests/golden/vectors.json`.
//!
//! Async probing functions (`discover_mapped`, `probe_socket_multi_stun`,
//! `probe_nat_behavior`) operate on caller-owned `tokio::net::UdpSocket`s and
//! never close them.

use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use rand::RngCore;
use serde::{Deserialize, Serialize};
use tokio::net::{lookup_host, UdpSocket};
use tokio::task::JoinSet;
use tokio::time::timeout_at;

use crate::constants::{
    DEFAULT_STUN_SERVERS, DOMESTIC_STUN_SERVERS, MULTI_STUN_SERVERS, NAT_NONE, NAT_UNCLASSIFIED,
};
use crate::nat::classify_nat_with_multi_stun;

pub const MAGIC_COOKIE: u32 = 0x2112_A442;
pub const BINDING_REQUEST: u16 = 0x0001;
pub const BINDING_SUCCESS_RESPONSE: u16 = 0x0101;
pub const BINDING_ERROR_RESPONSE: u16 = 0x0111;

pub const ATTR_MAPPED_ADDRESS: u16 = 0x0001;
pub const ATTR_XOR_MAPPED_ADDRESS: u16 = 0x0020;

const FAMILY_IPV4: u8 = 0x01;
const FAMILY_IPV6: u8 = 0x02;
const HEADER_LEN: usize = 20;
const TXID_LEN: usize = 12;
const MAX_LINEAR_STEP: i32 = 1024;
const DEFAULT_STUN_PORT: u16 = 3478;
const STUN_DNS_CACHE_TTL: Duration = Duration::from_secs(600);
const DISCOVER_MAPPED_CONCURRENT_RETRIES: usize = 3;
const MAX_CONCURRENT_RETRY_INTERVAL: Duration = Duration::from_millis(400);

type StunDnsCache = Mutex<HashMap<String, (Vec<SocketAddr>, Instant)>>;

fn stun_dns_cache() -> &'static StunDnsCache {
    static CACHE: OnceLock<StunDnsCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lookup_cached_or_literal_in(
    cache: &StunDnsCache,
    target: &str,
    now: Instant,
    ttl: Duration,
) -> Option<Vec<SocketAddr>> {
    if let Ok(addr) = target.parse::<SocketAddr>() {
        return Some(vec![addr]);
    }
    let key = target.to_ascii_lowercase();
    let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((addrs, inserted_at)) = guard.get(&key) {
        if !addrs.is_empty() && now.saturating_duration_since(*inserted_at) < ttl {
            return Some(addrs.clone());
        }
    }
    None
}

fn store_dns_cache_in(cache: &StunDnsCache, target: &str, addrs: &[SocketAddr], now: Instant) {
    if addrs.is_empty() {
        return;
    }
    let key = target.to_ascii_lowercase();
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    guard.insert(key, (addrs.to_vec(), now));
}

fn select_family_addr(
    addrs: &[SocketAddr],
    want_v6: bool,
    lookup_target: &str,
) -> Result<SocketAddr, String> {
    addrs
        .iter()
        .copied()
        .find(|addr| addr.is_ipv6() == want_v6)
        .ok_or_else(|| {
            let fam = if want_v6 { "IPv6" } else { "IPv4" };
            format!("resolve: no {fam} addresses for {lookup_target}")
        })
}

async fn resolve_stun_addrs(lookup_target: &str) -> Result<Vec<SocketAddr>, String> {
    if let Some(addrs) = lookup_cached_or_literal_in(
        stun_dns_cache(),
        lookup_target,
        Instant::now(),
        STUN_DNS_CACHE_TTL,
    ) {
        return Ok(addrs);
    }
    let addrs: Vec<SocketAddr> = lookup_host(lookup_target)
        .await
        .map_err(|e| format!("resolve: {e}"))?
        .collect();
    if !addrs.is_empty() {
        store_dns_cache_in(stun_dns_cache(), lookup_target, &addrs, Instant::now());
    }
    Ok(addrs)
}

/// Errors produced by STUN server normalization, packet parsing, or probe configuration.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StunError {
    #[error("invalid STUN server: {0}")]
    InvalidServer(String),
    #[error("invalid STUN packet: {0}")]
    InvalidPacket(String),
    #[error("invalid parameter: {0}")]
    InvalidParam(String),
    #[error("STUN Binding Error Response (0x0111)")]
    BindingErrorResponse,
    #[error("unexpected STUN message type: 0x{0:04x}")]
    UnexpectedMessageType(u16),
    #[error("magic cookie mismatch: 0x{0:08x}")]
    MagicCookieMismatch(u32),
    #[error("STUN message length mismatch: length={header}, actual={actual}")]
    LengthMismatch { header: usize, actual: usize },
    #[error("STUN transaction id mismatch")]
    TxidMismatch,
    #[error("STUN response missing XOR-MAPPED-ADDRESS / MAPPED-ADDRESS")]
    MissingAddress,
    #[error("unknown address family: 0x{0:02x}")]
    UnknownFamily(u8),
}

/// Record of a single STUN Binding attempt against one server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StunAttempt {
    pub server: String,
    pub attempt: usize,
    pub ok: bool,
    pub mapped: Option<SocketAddr>,
    pub elapsed_s: f64,
    pub error: Option<String>,
}

/// Result of `discover_mapped`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StunResult {
    pub mapped: Option<SocketAddr>,
    pub server: Option<String>,
    pub elapsed_s: f64,
    pub errors: Vec<String>,
    pub attempts: Vec<StunAttempt>,
}

impl StunResult {
    /// Returns `true` if a mapped address was discovered.
    pub fn ok(&self) -> bool {
        self.mapped.is_some()
    }
}

/// Mapping observation from one STUN server during a multi-STUN probe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StunServerMapping {
    pub server: String,
    pub resolved_ip: Option<IpAddr>,
    pub mapped: Option<SocketAddr>,
    pub elapsed_s: f64,
    pub error: Option<String>,
    pub attempts: Vec<StunAttempt>,
}

/// Aggregated same-socket multi-STUN probe result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MultiStunProbe {
    pub bind: Option<SocketAddr>,
    pub mappings: Vec<StunServerMapping>,
    pub distinct_ips: Vec<IpAddr>,
    pub distinct_ports: Vec<u16>,
    pub same_socket_deltas: Vec<i32>,
    pub primary_mapped: Option<SocketAddr>,
    pub primary_server: Option<String>,
    /// `"eim" | "edm_linear" | "edm_random" | "insufficient"`
    pub mapping_behavior: String,
    pub elapsed_s: f64,
}

/// Aggregated multi-socket / multi-STUN NAT behavior summary.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NatProbeSummary {
    pub probe_mode: String,
    pub probes: Vec<MultiStunProbe>,
    pub inferred_nat_type: i32,
    pub inferred_port_step: i32,
    pub same_socket_consistent: Option<bool>,
    pub same_socket_delta: Option<i32>,
    pub cross_socket_deltas: Vec<i32>,
    pub cross_socket_step: Option<i32>,
    pub external_ips: Vec<IpAddr>,
    pub highest_mapped_port: Option<u16>,
    pub classification_reason: String,
}

/// Normalize `host`, `host:port`, `[v6]:port`, or `stun[s]://host[:port]` into `(host, port)`.
pub fn normalize_server(server: &str, default_port: u16) -> Result<(String, u16), StunError> {
    let mut text = server.trim();
    if text.is_empty() {
        return Err(StunError::InvalidServer("server must not be empty".into()));
    }

    let lowered = text.to_ascii_lowercase();
    for prefix in ["stun://", "stuns://", "stun:", "stuns:"] {
        if lowered.starts_with(prefix) {
            text = &text[prefix.len()..];
            break;
        }
    }
    let text = text.trim();
    if text.is_empty() {
        return Err(StunError::InvalidServer(format!(
            "missing hostname in {server:?}"
        )));
    }

    let (host, port_text): (&str, Option<&str>) = if let Some(rest) = text.strip_prefix('[') {
        let Some(end) = rest.find(']') else {
            return Err(StunError::InvalidServer(format!(
                "unmatched '[' in IPv6 server {server:?}"
            )));
        };
        let host = &rest[..end];
        let after = &rest[end + 1..];
        if after.is_empty() {
            (host, None)
        } else if let Some(port_part) = after.strip_prefix(':') {
            (host, Some(port_part))
        } else {
            return Err(StunError::InvalidServer(format!(
                "invalid syntax after ']' in {server:?}"
            )));
        }
    } else if text.matches(':').count() == 1 {
        let (h, p) = text.rsplit_once(':').unwrap();
        (h, Some(p))
    } else {
        // Bare hostname or bare IPv6 literal (no port).
        (text, None)
    };

    let host = host.trim();
    if host.is_empty() {
        return Err(StunError::InvalidServer(format!(
            "missing hostname in {server:?}"
        )));
    }

    let port = match port_text {
        None => default_port,
        Some(raw_port) => {
            let trimmed = raw_port.trim();
            if trimmed.is_empty() {
                return Err(StunError::InvalidServer(format!(
                    "empty port in {server:?}"
                )));
            }
            trimmed
                .parse::<u16>()
                .map_err(|_| StunError::InvalidServer(format!("invalid port in {server:?}")))?
        }
    };

    if port == 0 {
        return Err(StunError::InvalidServer(format!(
            "port must be in 1..=65535, got {port}"
        )));
    }

    Ok((host.to_string(), port))
}

/// Format `(host, port)` as `host:port` (or `[host]:port` for IPv6 literals).
pub fn format_server(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// Build a 20-byte RFC 5389 Binding Request, returning `(packet, txid)`.
pub fn build_binding_request(txid: Option<[u8; TXID_LEN]>) -> ([u8; HEADER_LEN], [u8; TXID_LEN]) {
    let id = match txid {
        Some(provided) => provided,
        None => {
            let mut generated = [0u8; TXID_LEN];
            rand::thread_rng().fill_bytes(&mut generated);
            generated
        }
    };
    let mut packet = [0u8; HEADER_LEN];
    packet[0..2].copy_from_slice(&BINDING_REQUEST.to_be_bytes());
    packet[2..4].copy_from_slice(&0u16.to_be_bytes());
    packet[4..8].copy_from_slice(&MAGIC_COOKIE.to_be_bytes());
    packet[8..20].copy_from_slice(&id);
    (packet, id)
}

fn decode_address_value(
    value: &[u8],
    xor: bool,
    txid: &[u8; TXID_LEN],
) -> Result<SocketAddr, StunError> {
    if value.len() < 4 {
        return Err(StunError::InvalidPacket(format!(
            "address attribute too short: {} bytes",
            value.len()
        )));
    }
    let family = value[1];
    match family {
        FAMILY_IPV4 => {
            if value.len() < 8 {
                return Err(StunError::InvalidPacket(format!(
                    "IPv4 address attribute too short: {} bytes",
                    value.len()
                )));
            }
            let mut port = u16::from_be_bytes([value[2], value[3]]);
            let mut octets = [value[4], value[5], value[6], value[7]];
            if xor {
                let cookie_bytes = MAGIC_COOKIE.to_be_bytes();
                for (b, k) in octets.iter_mut().zip(cookie_bytes.iter()) {
                    *b ^= *k;
                }
                port ^= (MAGIC_COOKIE >> 16) as u16;
            }
            Ok(SocketAddr::new(IpAddr::V4(Ipv4Addr::from(octets)), port))
        }
        FAMILY_IPV6 => {
            if value.len() < 20 {
                return Err(StunError::InvalidPacket(format!(
                    "IPv6 address attribute too short: {} bytes",
                    value.len()
                )));
            }
            let mut port = u16::from_be_bytes([value[2], value[3]]);
            let mut octets = [0u8; 16];
            octets.copy_from_slice(&value[4..20]);
            if xor {
                let cookie_bytes = MAGIC_COOKIE.to_be_bytes();
                let mut key = [0u8; 16];
                key[0..4].copy_from_slice(&cookie_bytes);
                key[4..16].copy_from_slice(txid);
                for (b, k) in octets.iter_mut().zip(key.iter()) {
                    *b ^= *k;
                }
                port ^= (MAGIC_COOKIE >> 16) as u16;
            }
            Ok(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(octets)), port))
        }
        other => Err(StunError::UnknownFamily(other)),
    }
}

fn parse_attributes(data: &[u8]) -> Result<Vec<(u16, &[u8])>, StunError> {
    let mut attrs = Vec::new();
    let mut offset = HEADER_LEN;
    let end = data.len();
    while offset < end {
        if offset + 4 > end {
            return Err(StunError::InvalidPacket(
                "truncated STUN attribute header".into(),
            ));
        }
        let attr_type = u16::from_be_bytes([data[offset], data[offset + 1]]);
        let attr_len = u16::from_be_bytes([data[offset + 2], data[offset + 3]]) as usize;
        let value_start = offset + 4;
        let value_end = value_start
            .checked_add(attr_len)
            .ok_or_else(|| StunError::InvalidPacket("STUN attribute length overflow".into()))?;
        if value_end > end {
            return Err(StunError::InvalidPacket(format!(
                "STUN attribute 0x{attr_type:04x} length out of bounds"
            )));
        }
        attrs.push((attr_type, &data[value_start..value_end]));
        let pad = (4 - (attr_len % 4)) % 4;
        let next = value_end
            .checked_add(pad)
            .ok_or_else(|| StunError::InvalidPacket("STUN attribute padding overflow".into()))?;
        if next > end {
            return Err(StunError::InvalidPacket(
                "STUN attribute padding out of bounds".into(),
            ));
        }
        offset = next;
    }
    Ok(attrs)
}

/// Parse an RFC 5389 STUN Binding Success Response and extract the mapped `SocketAddr`.
///
/// Prefers `XOR-MAPPED-ADDRESS (0x0020)` over `MAPPED-ADDRESS (0x0001)` and supports
/// both IPv4 and IPv6.
pub fn parse_mapped_address(
    data: &[u8],
    expected_txid: Option<&[u8; TXID_LEN]>,
) -> Result<SocketAddr, StunError> {
    if data.len() < HEADER_LEN {
        return Err(StunError::InvalidPacket(format!(
            "STUN response too short: {} bytes (minimum {HEADER_LEN})",
            data.len()
        )));
    }
    let msg_type = u16::from_be_bytes([data[0], data[1]]);
    let msg_len = u16::from_be_bytes([data[2], data[3]]) as usize;
    let cookie = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
    let mut txid = [0u8; TXID_LEN];
    txid.copy_from_slice(&data[8..20]);

    if msg_type == BINDING_ERROR_RESPONSE {
        return Err(StunError::BindingErrorResponse);
    }
    if msg_type != BINDING_SUCCESS_RESPONSE {
        return Err(StunError::UnexpectedMessageType(msg_type));
    }
    if cookie != MAGIC_COOKIE {
        return Err(StunError::MagicCookieMismatch(cookie));
    }
    let actual_len = data.len() - HEADER_LEN;
    if msg_len != actual_len {
        return Err(StunError::LengthMismatch {
            header: msg_len,
            actual: actual_len,
        });
    }
    if let Some(expected) = expected_txid {
        if txid != *expected {
            return Err(StunError::TxidMismatch);
        }
    }

    let attrs = parse_attributes(data)?;
    let mut xor_value: Option<&[u8]> = None;
    let mut mapped_value: Option<&[u8]> = None;
    for (attr_type, value) in attrs {
        if attr_type == ATTR_XOR_MAPPED_ADDRESS && xor_value.is_none() {
            xor_value = Some(value);
        } else if attr_type == ATTR_MAPPED_ADDRESS && mapped_value.is_none() {
            mapped_value = Some(value);
        }
    }

    if let Some(val) = xor_value {
        return decode_address_value(val, true, &txid);
    }
    if let Some(val) = mapped_value {
        return decode_address_value(val, false, &txid);
    }
    Err(StunError::MissingAddress)
}

fn round_elapsed_s(duration: Duration) -> f64 {
    (duration.as_secs_f64() * 1_000_000.0).round() / 1_000_000.0
}

fn effective_servers(servers: &[String], defaults: &[&str]) -> Vec<String> {
    if servers.is_empty() {
        defaults.iter().map(|s| (*s).to_string()).collect()
    } else {
        servers.to_vec()
    }
}

async fn resolve_for_socket(sock: &UdpSocket, host: &str, port: u16) -> Result<SocketAddr, String> {
    let want_v6 = sock.local_addr().map(|a| a.is_ipv6()).unwrap_or(false);
    let lookup_target = format_server(host, port);
    let addrs = resolve_stun_addrs(&lookup_target).await?;
    let mut fallback: Option<SocketAddr> = None;
    for addr in addrs {
        if addr.is_ipv6() == want_v6 {
            return Ok(addr);
        }
        if fallback.is_none() {
            fallback = Some(addr);
        }
    }
    fallback.ok_or_else(|| format!("resolve: no addresses for {lookup_target}"))
}

async fn send_and_wait_mapped(
    sock: &UdpSocket,
    target: SocketAddr,
    timeout: Duration,
) -> (Option<SocketAddr>, Option<String>, Duration) {
    let (request, txid) = build_binding_request(None);
    let started = Instant::now();
    if let Err(err) = sock.send_to(&request, target).await {
        return (None, Some(format!("send: {err}")), started.elapsed());
    }

    let deadline = tokio::time::Instant::now() + timeout;
    let mut buf = [0u8; 2048];
    loop {
        match timeout_at(deadline, sock.recv_from(&mut buf)).await {
            Err(_) => {
                return (
                    None,
                    Some(format!("timeout after {:.3}s", timeout.as_secs_f64())),
                    started.elapsed(),
                );
            }
            Ok(Err(err)) => {
                return (None, Some(format!("recv: {err}")), started.elapsed());
            }
            Ok(Ok((n, _from))) => {
                if let Ok(mapped) = parse_mapped_address(&buf[..n], Some(&txid)) {
                    return (Some(mapped), None, started.elapsed());
                }
                // Ignore stale or unrelated datagrams until deadline.
            }
        }
    }
}

/// Discover the NAT-mapped address of an already-bound `UdpSocket`.
///
/// Tries `servers` in order (falling back to `DEFAULT_STUN_SERVERS` when empty),
/// up to `retries.max(1)` attempts per server, returning immediately on first success.
pub async fn discover_mapped(
    sock: &UdpSocket,
    servers: &[String],
    timeout: Duration,
    retries: usize,
) -> StunResult {
    let started = Instant::now();
    let retries = retries.max(1);
    let server_list = effective_servers(servers, DEFAULT_STUN_SERVERS);
    let mut errors = Vec::new();
    let mut attempts = Vec::new();

    for raw in &server_list {
        let (host, port) = match normalize_server(raw, DEFAULT_STUN_PORT) {
            Ok(pair) => pair,
            Err(err) => {
                let message = format!("normalize: {err}");
                for attempt_no in 1..=retries {
                    attempts.push(StunAttempt {
                        server: raw.clone(),
                        attempt: attempt_no,
                        ok: false,
                        mapped: None,
                        elapsed_s: 0.0,
                        error: Some(message.clone()),
                    });
                }
                errors.push(format!("{raw}: {message}"));
                continue;
            }
        };
        let label = format_server(&host, port);
        let target = match resolve_for_socket(sock, &host, port).await {
            Ok(addr) => addr,
            Err(message) => {
                for attempt_no in 1..=retries {
                    attempts.push(StunAttempt {
                        server: label.clone(),
                        attempt: attempt_no,
                        ok: false,
                        mapped: None,
                        elapsed_s: 0.0,
                        error: Some(message.clone()),
                    });
                }
                errors.push(format!("{label}: {message}"));
                continue;
            }
        };

        for attempt_no in 1..=retries {
            let (mapped, error, elapsed) = send_and_wait_mapped(sock, target, timeout).await;
            attempts.push(StunAttempt {
                server: label.clone(),
                attempt: attempt_no,
                ok: mapped.is_some(),
                mapped,
                elapsed_s: round_elapsed_s(elapsed),
                error: error.clone(),
            });
            if mapped.is_some() {
                return StunResult {
                    mapped,
                    server: Some(label),
                    elapsed_s: round_elapsed_s(started.elapsed()),
                    errors,
                    attempts,
                };
            }
            if let Some(err) = error {
                errors.push(format!("{label} attempt {attempt_no}: {err}"));
            }
        }
    }

    StunResult {
        mapped: None,
        server: None,
        elapsed_s: round_elapsed_s(started.elapsed()),
        errors,
        attempts,
    }
}

fn push_unique<T: Eq + std::hash::Hash + Copy>(out: &mut Vec<T>, seen: &mut HashSet<T>, value: T) {
    if seen.insert(value) {
        out.push(value);
    }
}

fn unique_responsive_mappings(mappings: &[StunServerMapping]) -> Vec<&StunServerMapping> {
    let mut seen_endpoints: HashSet<(IpAddr, u16)> = HashSet::new();
    let mut unique = Vec::new();
    for mapping in mappings {
        if mapping.mapped.is_none() {
            continue;
        }
        let Some(resolved_ip) = mapping.resolved_ip else {
            continue;
        };
        let Ok((_host, port)) = normalize_server(&mapping.server, DEFAULT_STUN_PORT) else {
            continue;
        };
        if seen_endpoints.insert((resolved_ip, port)) {
            unique.push(mapping);
        }
    }
    unique
}

/// Returns responsive same-socket mappings sorted by mapped port so classification is
/// independent of DNS completion / response arrival order.
fn sorted_mapping_pairs(mappings: &[StunServerMapping]) -> Vec<(String, u16)> {
    let unique = unique_responsive_mappings(mappings);
    let mut pairs: Vec<(String, u16)> = unique
        .into_iter()
        .filter_map(|m| m.mapped.map(|addr| (addr.ip().to_string(), addr.port())))
        .collect();
    pairs.sort_by_key(|(_, port)| *port);
    pairs
}

/// Probe all STUN servers sequentially on the same bound `UdpSocket`.
///
/// Deduplicates responsive endpoints by `(resolved_ip, server_port)` so DNS aliases
/// pointing at the same IP:port cannot fabricate an EIM conclusion.
pub async fn probe_socket_multi_stun(
    sock: &UdpSocket,
    servers: &[String],
    timeout: Duration,
    retries: usize,
) -> MultiStunProbe {
    let started = Instant::now();
    let retries = retries.max(1);
    let bind = sock.local_addr().ok();
    let server_list = effective_servers(servers, MULTI_STUN_SERVERS);
    let mut mappings = Vec::with_capacity(server_list.len());

    for raw in &server_list {
        let server_started = Instant::now();
        let mut attempts = Vec::new();

        let (host, port) = match normalize_server(raw, DEFAULT_STUN_PORT) {
            Ok(pair) => pair,
            Err(err) => {
                let message = format!("normalize: {err}");
                for attempt_no in 1..=retries {
                    attempts.push(StunAttempt {
                        server: raw.clone(),
                        attempt: attempt_no,
                        ok: false,
                        mapped: None,
                        elapsed_s: 0.0,
                        error: Some(message.clone()),
                    });
                }
                mappings.push(StunServerMapping {
                    server: raw.clone(),
                    resolved_ip: None,
                    mapped: None,
                    elapsed_s: round_elapsed_s(server_started.elapsed()),
                    error: Some(message),
                    attempts,
                });
                continue;
            }
        };

        let label = format_server(&host, port);
        let target = match resolve_for_socket(sock, &host, port).await {
            Ok(addr) => addr,
            Err(message) => {
                for attempt_no in 1..=retries {
                    attempts.push(StunAttempt {
                        server: label.clone(),
                        attempt: attempt_no,
                        ok: false,
                        mapped: None,
                        elapsed_s: 0.0,
                        error: Some(message.clone()),
                    });
                }
                mappings.push(StunServerMapping {
                    server: label,
                    resolved_ip: None,
                    mapped: None,
                    elapsed_s: round_elapsed_s(server_started.elapsed()),
                    error: Some(message),
                    attempts,
                });
                continue;
            }
        };

        let resolved_ip = target.ip();
        let mut mapped = None;
        let mut last_error = None;
        for attempt_no in 1..=retries {
            let (obs, err, elapsed) = send_and_wait_mapped(sock, target, timeout).await;
            attempts.push(StunAttempt {
                server: label.clone(),
                attempt: attempt_no,
                ok: obs.is_some(),
                mapped: obs,
                elapsed_s: round_elapsed_s(elapsed),
                error: err.clone(),
            });
            if obs.is_some() {
                mapped = obs;
                last_error = None;
                break;
            }
            last_error = err;
        }

        mappings.push(StunServerMapping {
            server: label,
            resolved_ip: Some(resolved_ip),
            mapped,
            elapsed_s: round_elapsed_s(server_started.elapsed()),
            error: last_error,
            attempts,
        });
    }

    let unique = unique_responsive_mappings(&mappings);
    let mut distinct_ips = Vec::new();
    let mut seen_ips = HashSet::new();
    let mut distinct_ports = Vec::new();
    let mut seen_ports = HashSet::new();
    let mut resp_ports = Vec::new();

    for mapping in &unique {
        if let Some(addr) = mapping.mapped {
            push_unique(&mut distinct_ips, &mut seen_ips, addr.ip());
            push_unique(&mut distinct_ports, &mut seen_ports, addr.port());
            resp_ports.push(addr.port());
        }
    }

    // Classify on the port set, never on the observation order: concurrent probes and
    // DNS resolution can complete in any order for the same NAT allocation sequence.
    distinct_ports.sort_unstable();
    resp_ports.sort_unstable();
    let same_socket_deltas: Vec<i32> = resp_ports
        .windows(2)
        .map(|w| i32::from(w[1]) - i32::from(w[0]))
        .collect();

    let (primary_mapped, primary_server) = mappings
        .iter()
        .find_map(|m| m.mapped.map(|addr| (Some(addr), Some(m.server.clone()))))
        .unwrap_or((None, None));

    let mapping_behavior = if unique.len() < 2 {
        "insufficient"
    } else if distinct_ips.len() > 1 {
        "edm_random"
    } else if distinct_ports.len() == 1 {
        "eim"
    } else if !same_socket_deltas.is_empty()
        && same_socket_deltas
            .iter()
            .all(|&d| d == same_socket_deltas[0])
        && (1..=MAX_LINEAR_STEP).contains(&same_socket_deltas[0])
    {
        "edm_linear"
    } else {
        "edm_random"
    };

    MultiStunProbe {
        bind,
        mappings,
        distinct_ips,
        distinct_ports,
        same_socket_deltas,
        primary_mapped,
        primary_server,
        mapping_behavior: mapping_behavior.to_string(),
        elapsed_s: round_elapsed_s(started.elapsed()),
    }
}

/// Probe NAT behavior across one or more bound `UdpSocket`s.
///
/// `probe_mode` must be `"multi-first"` (full multi-STUN on the first socket, single
/// mapped discovery on the rest) or `"multi-all"` (full multi-STUN on every socket).
pub async fn probe_nat_behavior(
    sockets: &[Arc<UdpSocket>],
    servers: &[String],
    timeout: Duration,
    retries: usize,
    probe_mode: &str,
) -> Result<NatProbeSummary, StunError> {
    if probe_mode != "multi-first" && probe_mode != "multi-all" {
        return Err(StunError::InvalidParam(format!(
            "unsupported probe_mode {probe_mode:?} (expected 'multi-first' or 'multi-all')"
        )));
    }

    if sockets.is_empty() {
        return Ok(NatProbeSummary {
            probe_mode: probe_mode.to_string(),
            probes: Vec::new(),
            inferred_nat_type: NAT_NONE,
            inferred_port_step: 0,
            same_socket_consistent: None,
            same_socket_delta: None,
            cross_socket_deltas: Vec::new(),
            cross_socket_step: None,
            external_ips: Vec::new(),
            highest_mapped_port: None,
            classification_reason: "no_sockets".to_string(),
        });
    }

    let server_list = effective_servers(servers, MULTI_STUN_SERVERS);
    let mut probes = Vec::with_capacity(sockets.len());

    if probe_mode == "multi-all" {
        for sock in sockets {
            probes.push(probe_socket_multi_stun(sock, &server_list, timeout, retries).await);
        }
    } else {
        probes.push(probe_socket_multi_stun(&sockets[0], &server_list, timeout, retries).await);
        for sock in &sockets[1..] {
            let res = discover_mapped(sock, &server_list, timeout, retries).await;
            let bind = sock.local_addr().ok();
            let (mapping, distinct_ips, distinct_ports) = match (res.mapped, res.server.clone()) {
                (Some(addr), Some(server)) => {
                    let resolved_ip = match normalize_server(&server, DEFAULT_STUN_PORT) {
                        Ok((host, port)) => resolve_for_socket(sock, &host, port)
                            .await
                            .ok()
                            .map(|a| a.ip()),
                        Err(_) => None,
                    };
                    (
                        StunServerMapping {
                            server,
                            resolved_ip,
                            mapped: Some(addr),
                            elapsed_s: res.elapsed_s,
                            error: None,
                            attempts: res.attempts,
                        },
                        vec![addr.ip()],
                        vec![addr.port()],
                    )
                }
                _ => {
                    let fallback_label = server_list.first().cloned().unwrap_or_default();
                    let err_msg = res
                        .errors
                        .last()
                        .cloned()
                        .unwrap_or_else(|| "failed".to_string());
                    (
                        StunServerMapping {
                            server: res.server.clone().unwrap_or(fallback_label),
                            resolved_ip: None,
                            mapped: None,
                            elapsed_s: res.elapsed_s,
                            error: Some(err_msg),
                            attempts: res.attempts,
                        },
                        Vec::new(),
                        Vec::new(),
                    )
                }
            };

            probes.push(MultiStunProbe {
                bind,
                mappings: vec![mapping],
                distinct_ips,
                distinct_ports,
                same_socket_deltas: Vec::new(),
                primary_mapped: res.mapped,
                primary_server: res.server,
                mapping_behavior: "insufficient".to_string(),
                elapsed_s: res.elapsed_s,
            });
        }
    }

    let primary_ports: Vec<u16> = probes
        .iter()
        .filter_map(|p| p.primary_mapped.map(|m| m.port()))
        .collect();

    let mut external_ips = Vec::new();
    let mut seen_ips = HashSet::new();
    let mut highest_mapped_port: Option<u16> = None;
    for probe in &probes {
        for &ip in &probe.distinct_ips {
            push_unique(&mut external_ips, &mut seen_ips, ip);
        }
        for &port in &probe.distinct_ports {
            highest_mapped_port = Some(highest_mapped_port.map_or(port, |cur| cur.max(port)));
        }
    }

    let mut sorted_primary_ports = primary_ports.clone();
    sorted_primary_ports.sort_unstable();
    let cross_socket_deltas: Vec<i32> = sorted_primary_ports
        .windows(2)
        .map(|w| i32::from(w[1]) - i32::from(w[0]))
        .collect();
    let cross_socket_step = if !cross_socket_deltas.is_empty()
        && cross_socket_deltas
            .iter()
            .all(|&d| d == cross_socket_deltas[0])
    {
        Some(cross_socket_deltas[0])
    } else {
        None
    };

    let best_probe = probes.iter().find(|p| p.mapping_behavior != "insufficient");

    let (same_socket_mappings, same_socket_consistent, same_socket_delta) = match best_probe {
        Some(probe) => {
            let pairs = sorted_mapping_pairs(&probe.mappings);
            let (consistent, delta) = match probe.mapping_behavior.as_str() {
                "eim" => (Some(true), Some(0)),
                "edm_linear" => (Some(false), probe.same_socket_deltas.first().copied()),
                _ => (Some(false), None),
            };
            (Some(pairs), consistent, delta)
        }
        None => (None, None, None),
    };

    let primary_ports_i32: Vec<i32> = primary_ports.iter().map(|&p| i32::from(p)).collect();
    let same_socket_i32: Option<Vec<(String, i32)>> = same_socket_mappings.as_ref().map(|pairs| {
        pairs
            .iter()
            .map(|(ip, port)| (ip.clone(), i32::from(*port)))
            .collect()
    });
    let (inferred_nat_type, inferred_port_step, classification_reason) =
        classify_nat_with_multi_stun(&primary_ports_i32, same_socket_i32.as_deref(), false);

    Ok(NatProbeSummary {
        probe_mode: probe_mode.to_string(),
        probes,
        inferred_nat_type,
        inferred_port_step,
        same_socket_consistent,
        same_socket_delta,
        cross_socket_deltas,
        cross_socket_step,
        external_ips,
        highest_mapped_port,
        classification_reason: classification_reason.to_string(),
    })
}

fn summarize_multi_stun_probe(
    bind: Option<SocketAddr>,
    mappings: Vec<StunServerMapping>,
    elapsed: Duration,
) -> MultiStunProbe {
    let unique = unique_responsive_mappings(&mappings);
    let mut distinct_ips = Vec::new();
    let mut seen_ips = HashSet::new();
    let mut distinct_ports = Vec::new();
    let mut seen_ports = HashSet::new();
    let mut resp_ports = Vec::new();

    for mapping in &unique {
        if let Some(addr) = mapping.mapped {
            push_unique(&mut distinct_ips, &mut seen_ips, addr.ip());
            push_unique(&mut distinct_ports, &mut seen_ports, addr.port());
            resp_ports.push(addr.port());
        }
    }

    distinct_ports.sort_unstable();
    resp_ports.sort_unstable();
    let same_socket_deltas: Vec<i32> = resp_ports
        .windows(2)
        .map(|w| i32::from(w[1]) - i32::from(w[0]))
        .collect();

    let (primary_mapped, primary_server) = mappings
        .iter()
        .find_map(|m| m.mapped.map(|addr| (Some(addr), Some(m.server.clone()))))
        .unwrap_or((None, None));

    let mapping_behavior = if unique.len() < 2 {
        "insufficient"
    } else if distinct_ips.len() > 1 {
        "edm_random"
    } else if distinct_ports.len() == 1 {
        "eim"
    } else if !same_socket_deltas.is_empty()
        && same_socket_deltas
            .iter()
            .all(|&d| d == same_socket_deltas[0])
        && (1..=MAX_LINEAR_STEP).contains(&same_socket_deltas[0])
    {
        "edm_linear"
    } else {
        "edm_random"
    };

    MultiStunProbe {
        bind,
        mappings,
        distinct_ips,
        distinct_ports,
        same_socket_deltas,
        primary_mapped,
        primary_server,
        mapping_behavior: mapping_behavior.to_string(),
        elapsed_s: round_elapsed_s(elapsed),
    }
}

const CONCURRENT_MULTI_STUN_GRACE: Duration = Duration::from_millis(150);

fn is_ignorable_udp_recv_err(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::ConnectionReset
            | std::io::ErrorKind::ConnectionRefused
            | std::io::ErrorKind::ConnectionAborted
            | std::io::ErrorKind::Interrupted
            | std::io::ErrorKind::WouldBlock
    ) || err.raw_os_error() == Some(10054)
}

#[allow(clippy::too_many_arguments)]
async fn send_concurrent_attempt(
    sock: &UdpSocket,
    idx: usize,
    target: SocketAddr,
    attempt_no: usize,
    mappings: &mut [StunServerMapping],
    pending_txids: &mut HashMap<[u8; TXID_LEN], (usize, usize, Instant)>,
    attempts_sent: &mut [usize],
    last_sent_at: &mut [Option<tokio::time::Instant>],
    send_failed: &mut [bool],
) {
    let (request, txid) = build_binding_request(None);
    let sent_at = Instant::now();
    attempts_sent[idx] = attempt_no;
    last_sent_at[idx] = Some(tokio::time::Instant::now());
    match sock.send_to(&request, target).await {
        Ok(_) => {
            pending_txids.insert(txid, (idx, attempt_no, sent_at));
        }
        Err(err) => {
            let msg = format!("send: {err}");
            let server_name = mappings[idx].server.clone();
            mappings[idx].attempts.push(StunAttempt {
                server: server_name,
                attempt: attempt_no,
                ok: false,
                mapped: None,
                elapsed_s: round_elapsed_s(sent_at.elapsed()),
                error: Some(msg.clone()),
            });
            mappings[idx].error = Some(msg);
            send_failed[idx] = true;
        }
    }
}

/// Probe all STUN servers concurrently on the same bound `UdpSocket` within `total_timeout`.
///
/// Defaults to `DOMESTIC_STUN_SERVERS` when `servers` is empty.
/// DNS resolution runs concurrently with immediate per-server UDP sends inside a single
/// `tokio::select!` loop (no DNS-all-before-send barrier), strictly matching `want_v6`.
pub async fn probe_socket_multi_stun_concurrent(
    sock: &UdpSocket,
    servers: &[String],
    total_timeout: Duration,
    retries: usize,
) -> MultiStunProbe {
    probe_socket_multi_stun_concurrent_with_target(sock, servers, total_timeout, retries, None)
        .await
}

/// Concurrent STUN probe with an optional `early_stop_distinct_ips` target:
/// - `Some(1)`: returns immediately upon receiving the first valid STUN response.
/// - `Some(k)` (`k >= 2`): starts a 150ms grace window once `k` distinct `(resolved_ip, port)`
///   STUN endpoints have responded, then returns early with all collected mappings.
pub async fn probe_socket_multi_stun_concurrent_with_target(
    sock: &UdpSocket,
    servers: &[String],
    total_timeout: Duration,
    retries: usize,
    early_stop_distinct_ips: Option<usize>,
) -> MultiStunProbe {
    let started = Instant::now();
    let deadline = tokio::time::Instant::now() + total_timeout;
    let retries = retries.max(1);
    let bind = sock.local_addr().ok();
    let want_v6 = bind.map(|a| a.is_ipv6()).unwrap_or(false);
    let server_list = effective_servers(servers, DOMESTIC_STUN_SERVERS);

    let mut mappings: Vec<StunServerMapping> = server_list
        .iter()
        .map(|raw| StunServerMapping {
            server: raw.clone(),
            resolved_ip: None,
            mapped: None,
            elapsed_s: 0.0,
            error: None,
            attempts: Vec::new(),
        })
        .collect();

    let mut resolve_set = JoinSet::new();
    let mut resolve_done = vec![false; server_list.len()];
    let mut server_ports = vec![DEFAULT_STUN_PORT; server_list.len()];
    let mut targets: Vec<Option<SocketAddr>> = vec![None; server_list.len()];
    let mut attempts_sent: Vec<usize> = vec![0; server_list.len()];
    let mut last_sent_at: Vec<Option<tokio::time::Instant>> = vec![None; server_list.len()];
    let mut send_failed: Vec<bool> = vec![false; server_list.len()];
    let mut answered: Vec<bool> = vec![false; server_list.len()];
    let mut pending_txids: HashMap<[u8; TXID_LEN], (usize, usize, Instant)> = HashMap::new();
    let mut unique_responsive_endpoints: HashSet<(IpAddr, u16)> = HashSet::new();
    let mut grace_deadline: Option<tokio::time::Instant> = None;

    for (idx, raw) in server_list.iter().enumerate() {
        let (host, port) = match normalize_server(raw, DEFAULT_STUN_PORT) {
            Ok(pair) => pair,
            Err(err) => {
                mappings[idx].error = Some(format!("normalize: {err}"));
                resolve_done[idx] = true;
                continue;
            }
        };
        let label = format_server(&host, port);
        mappings[idx].server = label.clone();
        server_ports[idx] = port;

        // Fast paths: IP literal or fresh DNS cache hit send immediately with zero DNS threads.
        if let Some(addrs) = lookup_cached_or_literal_in(
            stun_dns_cache(),
            &label,
            Instant::now(),
            STUN_DNS_CACHE_TTL,
        ) {
            resolve_done[idx] = true;
            match select_family_addr(&addrs, want_v6, &label) {
                Ok(addr) => {
                    mappings[idx].resolved_ip = Some(addr.ip());
                    targets[idx] = Some(addr);
                    send_concurrent_attempt(
                        sock,
                        idx,
                        addr,
                        1,
                        &mut mappings,
                        &mut pending_txids,
                        &mut attempts_sent,
                        &mut last_sent_at,
                        &mut send_failed,
                    )
                    .await;
                }
                Err(msg) => {
                    mappings[idx].error = Some(msg);
                }
            }
            continue;
        }

        resolve_set.spawn(async move {
            let res = resolve_stun_addrs(&label)
                .await
                .and_then(|addrs| select_family_addr(&addrs, want_v6, &label));
            (idx, res)
        });
    }

    let retry_interval = if retries > 1 {
        (total_timeout / retries as u32)
            .clamp(Duration::from_millis(50), MAX_CONCURRENT_RETRY_INTERVAL)
    } else {
        total_timeout
    };

    let mut buf = [0u8; 2048];
    loop {
        let now = tokio::time::Instant::now();
        let effective_deadline = match grace_deadline {
            Some(g) => g.min(deadline),
            None => deadline,
        };
        if now >= effective_deadline {
            break;
        }

        let all_resolved_done = resolve_set.is_empty()
            && (0..server_list.len()).all(|idx| {
                resolve_done[idx]
                    && (targets[idx].is_none()
                        || answered[idx]
                        || send_failed[idx]
                        || attempts_sent[idx] >= retries)
            });
        // If all servers have sent all retries and none are left resolving, we still wait
        // up to effective_deadline for in-flight UDP replies unless every server already answered/failed.
        let all_settled = resolve_set.is_empty()
            && (0..server_list.len()).all(|idx| {
                resolve_done[idx] && (targets[idx].is_none() || answered[idx] || send_failed[idx])
            });
        if all_settled {
            break;
        }

        let next_retry_at = if retries > 1 && !all_resolved_done {
            (0..server_list.len())
                .filter_map(|idx| {
                    if answered[idx]
                        || send_failed[idx]
                        || targets[idx].is_none()
                        || attempts_sent[idx] == 0
                        || attempts_sent[idx] >= retries
                    {
                        return None;
                    }
                    last_sent_at[idx].map(|t| t + retry_interval)
                })
                .min()
        } else {
            None
        };

        let wait_until = match next_retry_at {
            Some(r) if r < effective_deadline => r,
            _ => effective_deadline,
        };

        tokio::select! {
            _ = tokio::time::sleep_until(wait_until) => {
                let now = tokio::time::Instant::now();
                if now >= effective_deadline {
                    break;
                }
                if retries > 1 {
                    for idx in 0..server_list.len() {
                        if answered[idx] || send_failed[idx] || attempts_sent[idx] >= retries {
                            continue;
                        }
                        let Some(target) = targets[idx] else {
                            continue;
                        };
                        let due = last_sent_at[idx]
                            .is_some_and(|t| now.saturating_duration_since(t) >= retry_interval);
                        if due {
                            let next_attempt = attempts_sent[idx] + 1;
                            send_concurrent_attempt(
                                sock,
                                idx,
                                target,
                                next_attempt,
                                &mut mappings,
                                &mut pending_txids,
                                &mut attempts_sent,
                                &mut last_sent_at,
                                &mut send_failed,
                            )
                            .await;
                        }
                    }
                }
            }
            joined = resolve_set.join_next(), if !resolve_set.is_empty() => {
                if let Some(Ok((idx, res))) = joined {
                    resolve_done[idx] = true;
                    match res {
                        Ok(addr) => {
                            mappings[idx].resolved_ip = Some(addr.ip());
                            targets[idx] = Some(addr);
                            send_concurrent_attempt(
                                sock,
                                idx,
                                addr,
                                1,
                                &mut mappings,
                                &mut pending_txids,
                                &mut attempts_sent,
                                &mut last_sent_at,
                                &mut send_failed,
                            )
                            .await;
                        }
                        Err(msg) => {
                            mappings[idx].error = Some(msg);
                        }
                    }
                }
            }
            recv_res = sock.recv_from(&mut buf) => {
                match recv_res {
                    Ok((n, _from)) => {
                        if n < HEADER_LEN {
                            continue;
                        }
                        let Ok(txid) = <[u8; TXID_LEN]>::try_from(&buf[8..20]) else {
                            continue;
                        };
                        let Some((idx, att_no, sent_at)) = pending_txids.get(&txid).copied() else {
                            continue;
                        };
                        if answered[idx] {
                            continue;
                        }
                        if let Ok(mapped) = parse_mapped_address(&buf[..n], Some(&txid)) {
                            let elapsed = sent_at.elapsed();
                            answered[idx] = true;
                            mappings[idx].mapped = Some(mapped);
                            mappings[idx].elapsed_s = round_elapsed_s(elapsed);
                            mappings[idx].error = None;
                            let server_name = mappings[idx].server.clone();
                            mappings[idx].attempts.push(StunAttempt {
                                server: server_name,
                                attempt: att_no,
                                ok: true,
                                mapped: Some(mapped),
                                elapsed_s: round_elapsed_s(elapsed),
                                error: None,
                            });

                            if let Some(resolved_ip) = mappings[idx].resolved_ip {
                                unique_responsive_endpoints.insert((resolved_ip, server_ports[idx]));
                            }
                            if let Some(target_count) = early_stop_distinct_ips {
                                if target_count <= 1 && !unique_responsive_endpoints.is_empty() {
                                    break;
                                }
                                if unique_responsive_endpoints.len() >= target_count
                                    && grace_deadline.is_none()
                                {
                                    grace_deadline = Some(
                                        (tokio::time::Instant::now() + CONCURRENT_MULTI_STUN_GRACE)
                                            .min(deadline),
                                    );
                                }
                            }
                        }
                    }
                    Err(err) if is_ignorable_udp_recv_err(&err) => continue,
                    Err(_) => break,
                }
            }
        }
    }
    resolve_set.abort_all();

    for idx in 0..server_list.len() {
        if !resolve_done[idx] && mappings[idx].error.is_none() {
            mappings[idx].error = Some("resolve: timed out".to_string());
        } else if targets[idx].is_some() && !answered[idx] && mappings[idx].error.is_none() {
            mappings[idx].error =
                Some(format!("timeout after {:.3}s", total_timeout.as_secs_f64()));
        }
    }

    summarize_multi_stun_probe(bind, mappings, started.elapsed())
}

/// Concurrent variant of `discover_mapped`: queries all servers in parallel on `sock`
/// (with up to 3 UDP attempts per server within `total_timeout`) and returns immediately
/// on the first valid Binding Success Response.
pub async fn discover_mapped_concurrent(
    sock: &UdpSocket,
    servers: &[String],
    total_timeout: Duration,
) -> StunResult {
    let started = Instant::now();
    let probe = probe_socket_multi_stun_concurrent_with_target(
        sock,
        servers,
        total_timeout,
        DISCOVER_MAPPED_CONCURRENT_RETRIES,
        Some(1),
    )
    .await;
    let errors = probe
        .mappings
        .iter()
        .filter_map(|m| m.error.as_ref().map(|e| format!("{}: {e}", m.server)))
        .collect();
    let attempts = probe
        .mappings
        .into_iter()
        .flat_map(|m| m.attempts)
        .collect();
    StunResult {
        mapped: probe.primary_mapped,
        server: probe.primary_server,
        elapsed_s: round_elapsed_s(started.elapsed()),
        errors,
        attempts,
    }
}

/// Concurrent variant of `probe_nat_behavior` optimized for real-world/domestic STUN networks.
///
/// - Defaults to `DOMESTIC_STUN_SERVERS` when `servers` is empty.
/// - Probes STUN servers concurrently within `total_timeout`, stopping early once 2 distinct
///   responsive STUN endpoints have answered (plus a 150ms grace window for a 3rd).
/// - When fewer than 2 distinct STUN endpoints respond on the same socket (port delta
///   unmeasurable), returns `NAT_UNCLASSIFIED` so callers can apply conservative mode
///   selection instead of treating the network as a full random symmetric NAT.
pub async fn probe_nat_behavior_concurrent(
    sockets: &[Arc<UdpSocket>],
    servers: &[String],
    total_timeout: Duration,
    retries: usize,
    probe_mode: &str,
) -> Result<NatProbeSummary, StunError> {
    if probe_mode != "multi-first" && probe_mode != "multi-all" {
        return Err(StunError::InvalidParam(format!(
            "unsupported probe_mode {probe_mode:?} (expected 'multi-first' or 'multi-all')"
        )));
    }

    if sockets.is_empty() {
        return Ok(NatProbeSummary {
            probe_mode: probe_mode.to_string(),
            probes: Vec::new(),
            inferred_nat_type: NAT_NONE,
            inferred_port_step: 0,
            same_socket_consistent: None,
            same_socket_delta: None,
            cross_socket_deltas: Vec::new(),
            cross_socket_step: None,
            external_ips: Vec::new(),
            highest_mapped_port: None,
            classification_reason: "no_sockets".to_string(),
        });
    }

    let server_list = effective_servers(servers, DOMESTIC_STUN_SERVERS);
    let mut join_set = JoinSet::new();
    for (idx, sock) in sockets.iter().enumerate() {
        let sock = Arc::clone(sock);
        let list = server_list.clone();
        let full_multi = probe_mode == "multi-all" || idx == 0;
        join_set.spawn(async move {
            let probe = if full_multi {
                probe_socket_multi_stun_concurrent_with_target(
                    &sock,
                    &list,
                    total_timeout,
                    retries,
                    Some(2),
                )
                .await
            } else {
                let res = discover_mapped_concurrent(&sock, &list, total_timeout).await;
                let bind = sock.local_addr().ok();
                let (mapping, distinct_ips, distinct_ports) = match (res.mapped, res.server.clone())
                {
                    (Some(addr), Some(server)) => (
                        StunServerMapping {
                            server,
                            resolved_ip: None,
                            mapped: Some(addr),
                            elapsed_s: res.elapsed_s,
                            error: None,
                            attempts: res.attempts,
                        },
                        vec![addr.ip()],
                        vec![addr.port()],
                    ),
                    _ => (
                        StunServerMapping {
                            server: res
                                .server
                                .clone()
                                .unwrap_or_else(|| list.first().cloned().unwrap_or_default()),
                            resolved_ip: None,
                            mapped: None,
                            elapsed_s: res.elapsed_s,
                            error: res.errors.last().cloned(),
                            attempts: res.attempts,
                        },
                        Vec::new(),
                        Vec::new(),
                    ),
                };
                MultiStunProbe {
                    bind,
                    mappings: vec![mapping],
                    distinct_ips,
                    distinct_ports,
                    same_socket_deltas: Vec::new(),
                    primary_mapped: res.mapped,
                    primary_server: res.server,
                    mapping_behavior: "insufficient".to_string(),
                    elapsed_s: res.elapsed_s,
                }
            };
            (idx, probe)
        });
    }

    let mut ordered: Vec<Option<MultiStunProbe>> = vec![None; sockets.len()];
    while let Some(joined) = join_set.join_next().await {
        if let Ok((idx, probe)) = joined {
            ordered[idx] = Some(probe);
        }
    }
    let probes: Vec<MultiStunProbe> = ordered.into_iter().flatten().collect();

    let primary_ports: Vec<u16> = probes
        .iter()
        .filter_map(|p| p.primary_mapped.map(|m| m.port()))
        .collect();

    let mut external_ips = Vec::new();
    let mut seen_ips = HashSet::new();
    let mut highest_mapped_port: Option<u16> = None;
    for probe in &probes {
        for &ip in &probe.distinct_ips {
            push_unique(&mut external_ips, &mut seen_ips, ip);
        }
        for &port in &probe.distinct_ports {
            highest_mapped_port = Some(highest_mapped_port.map_or(port, |cur| cur.max(port)));
        }
    }

    let mut sorted_primary_ports = primary_ports.clone();
    sorted_primary_ports.sort_unstable();
    let cross_socket_deltas: Vec<i32> = sorted_primary_ports
        .windows(2)
        .map(|w| i32::from(w[1]) - i32::from(w[0]))
        .collect();
    let cross_socket_step = if !cross_socket_deltas.is_empty()
        && cross_socket_deltas
            .iter()
            .all(|&d| d == cross_socket_deltas[0])
    {
        Some(cross_socket_deltas[0])
    } else {
        None
    };

    let best_probe = probes.iter().find(|p| p.mapping_behavior != "insufficient");
    let (same_socket_mappings, same_socket_consistent, same_socket_delta) = match best_probe {
        Some(probe) => {
            let pairs = sorted_mapping_pairs(&probe.mappings);
            let (consistent, delta) = match probe.mapping_behavior.as_str() {
                "eim" => (Some(true), Some(0)),
                "edm_linear" => (Some(false), probe.same_socket_deltas.first().copied()),
                _ => (Some(false), None),
            };
            (Some(pairs), consistent, delta)
        }
        None => (None, None, None),
    };

    let (inferred_nat_type, inferred_port_step, classification_reason) =
        if let Some(ref pairs) = same_socket_mappings {
            let primary_ports_i32: Vec<i32> = primary_ports.iter().map(|&p| i32::from(p)).collect();
            let same_socket_i32: Vec<(String, i32)> = pairs
                .iter()
                .map(|(ip, port)| (ip.clone(), i32::from(*port)))
                .collect();
            classify_nat_with_multi_stun(&primary_ports_i32, Some(&same_socket_i32), true)
        } else if !primary_ports.is_empty() {
            // Fewer than 2 distinct STUN servers answered on the same socket, so port delta
            // cannot be measured reliably; return NAT_UNCLASSIFIED so callers treat it
            // conservatively (e.g. Symmetric spraying protection instead of Cone-only).
            (NAT_UNCLASSIFIED, 0, "insufficient_stun_unclassified")
        } else {
            (NAT_NONE, 0, "no_stun_responses")
        };

    Ok(NatProbeSummary {
        probe_mode: probe_mode.to_string(),
        probes,
        inferred_nat_type,
        inferred_port_step,
        same_socket_consistent,
        same_socket_delta,
        cross_socket_deltas,
        cross_socket_step,
        external_ips,
        highest_mapped_port,
        classification_reason: classification_reason.to_string(),
    })
}

#[cfg(test)]
mod concurrent_tests {
    use super::*;

    fn build_xor_v4_resp(txid: &[u8; 12], ip: Ipv4Addr, port: u16) -> Vec<u8> {
        let mut pkt = Vec::with_capacity(32);
        pkt.extend_from_slice(&BINDING_SUCCESS_RESPONSE.to_be_bytes());
        pkt.extend_from_slice(&12u16.to_be_bytes());
        pkt.extend_from_slice(&MAGIC_COOKIE.to_be_bytes());
        pkt.extend_from_slice(txid);
        pkt.extend_from_slice(&ATTR_XOR_MAPPED_ADDRESS.to_be_bytes());
        pkt.extend_from_slice(&8u16.to_be_bytes());
        pkt.push(0);
        pkt.push(FAMILY_IPV4);
        pkt.extend_from_slice(&(port ^ (MAGIC_COOKIE >> 16) as u16).to_be_bytes());
        for (o, c) in ip.octets().iter().zip(MAGIC_COOKIE.to_be_bytes().iter()) {
            pkt.push(*o ^ c);
        }
        pkt
    }

    async fn mock_stun(ip: Ipv4Addr, port: u16) -> String {
        let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = sock.local_addr().unwrap();
        tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            while let Ok((n, peer)) = sock.recv_from(&mut buf).await {
                if n >= HEADER_LEN {
                    let txid: [u8; 12] = buf[8..20].try_into().unwrap();
                    let resp = build_xor_v4_resp(&txid, ip, port);
                    let _ = sock.send_to(&resp, peer).await;
                }
            }
        });
        format_server(&addr.ip().to_string(), addr.port())
    }

    #[tokio::test]
    async fn concurrent_probe_succeeds_even_with_blackhole_server() {
        let blackhole = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let bh_addr = blackhole.local_addr().unwrap();
        let bh_str = format_server(&bh_addr.ip().to_string(), bh_addr.port());
        let s1 = mock_stun(Ipv4Addr::new(198, 51, 100, 10), 45000).await;
        let s2 = mock_stun(Ipv4Addr::new(198, 51, 100, 10), 45000).await;

        let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let start = Instant::now();
        let probe = probe_socket_multi_stun_concurrent(
            &sock,
            &[bh_str, s1, s2],
            Duration::from_millis(600),
            1,
        )
        .await;
        assert!(start.elapsed() < Duration::from_secs(2));
        assert_eq!(probe.mapping_behavior, "eim");
        assert_eq!(probe.distinct_ports, vec![45000]);
    }

    #[tokio::test]
    async fn concurrent_single_stun_response_returns_unclassified() {
        let s1 = mock_stun(Ipv4Addr::new(203, 0, 113, 55), 51234).await;
        let s_dead = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let dead_str = format_server(
            &s_dead.local_addr().unwrap().ip().to_string(),
            s_dead.local_addr().unwrap().port(),
        );

        let sock0 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let sock1 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());

        let summary = probe_nat_behavior_concurrent(
            &[sock0, sock1],
            &[s1, dead_str],
            Duration::from_millis(400),
            1,
            "multi-first",
        )
        .await
        .unwrap();

        assert_eq!(summary.inferred_nat_type, NAT_UNCLASSIFIED);
        assert_eq!(
            summary.classification_reason,
            "insufficient_stun_unclassified"
        );
    }

    #[tokio::test]
    async fn discover_mapped_concurrent_early_stops_on_first_response() {
        let blackhole = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let bh_addr = blackhole.local_addr().unwrap();
        let bh_str = format_server(&bh_addr.ip().to_string(), bh_addr.port());
        let s1 = mock_stun(Ipv4Addr::new(198, 51, 100, 42), 54321).await;

        let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let start = Instant::now();
        let res = discover_mapped_concurrent(&sock, &[bh_str, s1], Duration::from_secs(3)).await;
        assert!(res.ok());
        assert_eq!(res.mapped, Some("198.51.100.42:54321".parse().unwrap()));
        assert!(
            start.elapsed() < Duration::from_millis(500),
            "discover_mapped_concurrent should stop on first valid response, took {:?}",
            start.elapsed()
        );
    }

    #[tokio::test]
    async fn probe_nat_behavior_concurrent_early_stops_on_two_responses() {
        let blackhole = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let bh_addr = blackhole.local_addr().unwrap();
        let bh_str = format_server(&bh_addr.ip().to_string(), bh_addr.port());
        let s1 = mock_stun(Ipv4Addr::new(198, 51, 100, 10), 45000).await;
        let s2 = mock_stun(Ipv4Addr::new(198, 51, 100, 10), 45000).await;

        let sock0 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let sock1 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());

        let start = Instant::now();
        let summary = probe_nat_behavior_concurrent(
            &[sock0, sock1],
            &[bh_str, s1, s2],
            Duration::from_secs(3),
            1,
            "multi-first",
        )
        .await
        .unwrap();

        assert_eq!(summary.inferred_nat_type, crate::constants::NAT_CONE);
        assert!(
            start.elapsed() < Duration::from_millis(800),
            "probe_nat_behavior_concurrent should early-stop after 2 responses + grace, took {:?}",
            start.elapsed()
        );
    }

    #[tokio::test]
    async fn concurrent_probe_strictly_filters_address_family() {
        // IPv4 socket given only an IPv6 literal STUN server must fail family filtering
        // instead of falling back cross-family to ::1.
        let v6_sock = UdpSocket::bind("[::1]:0").await;
        let Ok(v6_server) = v6_sock else {
            return; // Skip if IPv6 loopback is unavailable on test host.
        };
        let v6_addr = v6_server.local_addr().unwrap();
        let v6_str = format_server(&v6_addr.ip().to_string(), v6_addr.port());

        let v4_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let probe =
            probe_socket_multi_stun_concurrent(&v4_sock, &[v6_str], Duration::from_millis(300), 1)
                .await;
        assert!(probe.primary_mapped.is_none());
        let err = probe.mappings[0].error.as_deref().unwrap_or("");
        assert!(
            err.contains("no IPv4 addresses"),
            "expected strict IPv4 family rejection, got {err:?}"
        );
    }

    fn linear_mapping(server: &str, port: u16) -> StunServerMapping {
        let ip = IpAddr::V4(Ipv4Addr::new(198, 51, 100, 1));
        StunServerMapping {
            server: server.to_string(),
            resolved_ip: Some(ip),
            mapped: Some(SocketAddr::new(ip, port)),
            elapsed_s: 0.0,
            error: None,
            attempts: Vec::new(),
        }
    }

    #[test]
    fn summarize_multi_stun_is_order_insensitive_for_linear_ports() {
        let permutations: [[u16; 3]; 6] = [
            [45000, 45004, 45008],
            [45000, 45008, 45004],
            [45004, 45000, 45008],
            [45004, 45008, 45000],
            [45008, 45000, 45004],
            [45008, 45004, 45000],
        ];
        for ports in permutations {
            let mappings = vec![
                linear_mapping("198.51.100.1:3478", ports[0]),
                linear_mapping("198.51.100.1:3479", ports[1]),
                linear_mapping("198.51.100.1:3480", ports[2]),
            ];
            let probe = summarize_multi_stun_probe(None, mappings, Duration::ZERO);
            assert_eq!(probe.mapping_behavior, "edm_linear", "ports={ports:?}");
            assert_eq!(probe.same_socket_deltas, vec![4, 4], "ports={ports:?}");
            assert_eq!(probe.distinct_ports, vec![45000, 45004, 45008]);
        }
    }

    #[test]
    fn domestic_stun_servers_excludes_dead_qq_server() {
        assert!(
            !DOMESTIC_STUN_SERVERS
                .iter()
                .any(|s| s.eq_ignore_ascii_case("stun.qq.com:3478")),
            "dead stun.qq.com:3478 must not be in DOMESTIC_STUN_SERVERS"
        );
        assert_eq!(
            DOMESTIC_STUN_SERVERS,
            &[
                "stun.miwifi.com:3478",
                "stun.chat.bilibili.com:3478",
                "stun.cloudflare.com:3478",
                "stun.hot-chilli.net:3478",
            ]
        );
    }

    #[test]
    fn stun_dns_cache_ip_literal_fast_path_and_ttl_expiry() {
        let cache: StunDnsCache = Mutex::new(HashMap::new());
        let base = Instant::now();

        // Fast path 1: IPv4 & IPv6 literals resolve directly without touching the cache.
        let v4 = lookup_cached_or_literal_in(&cache, "198.51.100.36:18080", base, STUN_DNS_CACHE_TTL);
        assert_eq!(v4, Some(vec!["198.51.100.36:18080".parse().unwrap()]));
        let v6 = lookup_cached_or_literal_in(&cache, "[::1]:3478", base, STUN_DNS_CACHE_TTL);
        assert_eq!(v6, Some(vec!["[::1]:3478".parse().unwrap()]));
        assert!(cache.lock().unwrap().is_empty());

        // Cache miss on uncached hostname.
        assert_eq!(
            lookup_cached_or_literal_in(&cache, "stun.example.test:3478", base, STUN_DNS_CACHE_TTL),
            None
        );

        // Empty results must not be cached.
        store_dns_cache_in(&cache, "stun.empty.test:3478", &[], base);
        assert!(cache.lock().unwrap().is_empty());

        // Cache hit before TTL expiry (case-insensitive hostname key).
        let resolved = vec![
            "203.0.113.10:3478".parse().unwrap(),
            "[2001:db8::1]:3478".parse().unwrap(),
        ];
        store_dns_cache_in(&cache, "stun.example.test:3478", &resolved, base);
        let hit = lookup_cached_or_literal_in(
            &cache,
            "STUN.EXAMPLE.TEST:3478",
            base + Duration::from_secs(599),
            STUN_DNS_CACHE_TTL,
        );
        assert_eq!(hit, Some(resolved));

        // Cache miss at/after 10-minute TTL expiry.
        let expired = lookup_cached_or_literal_in(
            &cache,
            "stun.example.test:3478",
            base + STUN_DNS_CACHE_TTL,
            STUN_DNS_CACHE_TTL,
        );
        assert_eq!(expired, None);
    }

    async fn mock_stun_drop_first(
        ip: Ipv4Addr,
        port: u16,
        drop_count: usize,
    ) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = sock.local_addr().unwrap();
        let received = Arc::new(AtomicUsize::new(0));
        let received_bg = Arc::clone(&received);
        tokio::spawn(async move {
            let mut buf = [0u8; 2048];
            while let Ok((n, peer)) = sock.recv_from(&mut buf).await {
                if n >= HEADER_LEN {
                    let count = received_bg.fetch_add(1, Ordering::SeqCst) + 1;
                    if count <= drop_count {
                        continue;
                    }
                    let txid: [u8; 12] = buf[8..20].try_into().unwrap();
                    let resp = build_xor_v4_resp(&txid, ip, port);
                    let _ = sock.send_to(&resp, peer).await;
                }
            }
        });
        (format_server(&addr.ip().to_string(), addr.port()), received)
    }

    #[tokio::test]
    async fn discover_mapped_concurrent_retries_and_recovers_after_drops() {
        use std::sync::atomic::Ordering;

        // Drop first 1 packet -> succeeds on attempt 2 and early-stops before attempt 3.
        let (s_drop1, seen1) =
            mock_stun_drop_first(Ipv4Addr::new(198, 51, 100, 71), 41001, 1).await;
        let sock1 = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let res1 = discover_mapped_concurrent(&sock1, &[s_drop1], Duration::from_millis(900)).await;
        assert!(res1.ok(), "expected recovery after 1 drop: {res1:?}");
        assert_eq!(res1.mapped, Some("198.51.100.71:41001".parse().unwrap()));
        assert_eq!(seen1.load(Ordering::SeqCst), 2);
        assert!(res1.attempts.iter().any(|a| a.ok && a.attempt == 2));

        // Drop first 2 packets -> succeeds on attempt 3 within total_timeout.
        let (s_drop2, seen2) =
            mock_stun_drop_first(Ipv4Addr::new(198, 51, 100, 72), 41002, 2).await;
        let sock2 = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let res2 =
            discover_mapped_concurrent(&sock2, &[s_drop2], Duration::from_millis(1200)).await;
        assert!(res2.ok(), "expected recovery after 2 drops: {res2:?}");
        assert_eq!(res2.mapped, Some("198.51.100.72:41002".parse().unwrap()));
        assert_eq!(seen2.load(Ordering::SeqCst), 3);
        assert!(res2.attempts.iter().any(|a| a.ok && a.attempt == 3));
    }
}
