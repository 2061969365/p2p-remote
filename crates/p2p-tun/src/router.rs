//! IPv4 packet helpers and thread-safe overlay mesh routing table.

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::RwLock;

use p2p_proto::MemberConfig;

/// Dedicated zero-HoL UDP datagram channel ID for optional TUN IPv4 overlay packets.
pub const TUN_DATAGRAM_CHANNEL_ID: u16 = p2p_proto::TUN_CHANNEL_ID;

const IPV4_MIN_HEADER_LEN: usize = 20;

/// Returns `true` if `pkt` begins with a minimally valid IPv4 header.
fn is_valid_ipv4_header(pkt: &[u8]) -> bool {
    if pkt.len() < IPV4_MIN_HEADER_LEN {
        return false;
    }
    let version = pkt[0] >> 4;
    let ihl = pkt[0] & 0x0F;
    version == 4 && ihl >= 5 && pkt.len() >= (ihl as usize) * 4
}

/// Extracts the destination IPv4 address from a raw IPv4 packet.
pub fn parse_ipv4_dst(pkt: &[u8]) -> Option<Ipv4Addr> {
    if !is_valid_ipv4_header(pkt) {
        return None;
    }
    Some(Ipv4Addr::new(pkt[16], pkt[17], pkt[18], pkt[19]))
}

/// Extracts the source IPv4 address from a raw IPv4 packet.
pub fn parse_ipv4_src(pkt: &[u8]) -> Option<Ipv4Addr> {
    if !is_valid_ipv4_header(pkt) {
        return None;
    }
    Some(Ipv4Addr::new(pkt[12], pkt[13], pkt[14], pkt[15]))
}

/// Computes the RFC 1071 ones'-complement IPv4 header checksum.
pub fn ipv4_header_checksum(header: &[u8]) -> u16 {
    let mut sum: u32 = 0;
    let (chunks, remainder) = header.as_chunks::<2>();
    for chunk in chunks {
        sum += u16::from_be_bytes(*chunk) as u32;
    }
    if let Some(&rem) = remainder.first() {
        sum += (rem as u32) << 8;
    }
    while (sum >> 16) != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

/// Builds a valid IPv4 packet with header checksum for deterministic tests.
pub fn build_ipv4_test_packet(src: Ipv4Addr, dst: Ipv4Addr, payload: &[u8]) -> Vec<u8> {
    let total_len = (IPV4_MIN_HEADER_LEN + payload.len()) as u16;
    let mut pkt = Vec::with_capacity(total_len as usize);

    pkt.push(0x45); // Version 4, IHL 5 (20 bytes)
    pkt.push(0x00); // DSCP / ECN
    pkt.extend_from_slice(&total_len.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes()); // Identification
    pkt.extend_from_slice(&0x4000u16.to_be_bytes()); // Flags (DF) + Fragment Offset
    pkt.push(64); // TTL
    pkt.push(17); // Protocol: UDP (arbitrary valid payload marker for testing)
    pkt.extend_from_slice(&0u16.to_be_bytes()); // Checksum placeholder
    pkt.extend_from_slice(&src.octets());
    pkt.extend_from_slice(&dst.octets());

    let checksum = ipv4_header_checksum(&pkt[..IPV4_MIN_HEADER_LEN]);
    pkt[10..12].copy_from_slice(&checksum.to_be_bytes());

    pkt.extend_from_slice(payload);
    pkt
}

/// Parsed IPv4 CIDR prefix used for shared subnet routing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ipv4Cidr {
    network: u32,
    prefix_len: u8,
    mask: u32,
}

impl Ipv4Cidr {
    /// Parses a CIDR string like `"192.168.10.0/24"`.
    pub fn parse(s: &str) -> Option<Self> {
        let (addr_str, prefix_str) = s.trim().split_once('/')?;
        let addr: Ipv4Addr = addr_str.parse().ok()?;
        let prefix_len: u8 = prefix_str.parse().ok()?;
        if prefix_len > 32 {
            return None;
        }
        let mask = if prefix_len == 0 {
            0
        } else {
            u32::MAX << (32 - prefix_len)
        };
        let network = u32::from(addr) & mask;
        Some(Self {
            network,
            prefix_len,
            mask,
        })
    }

    /// Returns `true` if `ip` falls inside this subnet prefix.
    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        (u32::from(ip) & self.mask) == self.network
    }

    /// Returns the CIDR prefix length (`0..=32`).
    pub fn prefix_len(&self) -> u8 {
        self.prefix_len
    }
}

/// Thread-safe Layer-3 overlay router mapping destination IPv4 addresses to peer IDs.
#[derive(Debug, Default)]
pub struct MeshRouter {
    routes: RwLock<HashMap<Ipv4Addr, String>>,
    subnet_routes: RwLock<Vec<(Ipv4Cidr, String)>>,
}

impl MeshRouter {
    /// Creates an empty router.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the routing table from the latest controller `MemberConfig` list.
    ///
    /// Exact `virtual_ip` entries always take precedence over `shared_routes` CIDR
    /// entries, which are matched using longest-prefix order.
    pub fn update_routes(&self, members: &[MemberConfig]) {
        let mut exact = HashMap::new();
        let mut subnets = Vec::new();

        for member in members {
            if let Some(ref vip_str) = member.virtual_ip {
                if let Ok(ip) = vip_str.trim().parse::<Ipv4Addr>() {
                    exact.insert(ip, member.device_id.clone());
                } else {
                    tracing::warn!(
                        device_id = %member.device_id,
                        virtual_ip = %vip_str,
                        "ignoring invalid virtual_ip in MemberConfig"
                    );
                }
            }
            for cidr_str in &member.shared_routes {
                if let Some(cidr) = Ipv4Cidr::parse(cidr_str) {
                    subnets.push((cidr, member.device_id.clone()));
                } else {
                    tracing::warn!(
                        device_id = %member.device_id,
                        route = %cidr_str,
                        "ignoring invalid shared_routes CIDR in MemberConfig"
                    );
                }
            }
        }

        // Longest-prefix match first.
        subnets.sort_by_key(|a| std::cmp::Reverse(a.0.prefix_len));

        if let Ok(mut guard) = self.routes.write() {
            *guard = exact;
        }
        if let Ok(mut guard) = self.subnet_routes.write() {
            *guard = subnets;
        }
    }

    /// Resolves the target `peer_id` for a raw IPv4 packet.
    ///
    /// Returns `None` if the packet is not valid IPv4 or has no matching route.
    pub fn resolve_peer(&self, pkt: &[u8]) -> Option<String> {
        let dst = parse_ipv4_dst(pkt)?;
        self.resolve_ip(dst)
    }

    /// Resolves the target `peer_id` for an IPv4 destination address.
    pub fn resolve_ip(&self, dst: Ipv4Addr) -> Option<String> {
        if let Ok(guard) = self.routes.read() {
            if let Some(peer) = guard.get(&dst) {
                return Some(peer.clone());
            }
        }
        if let Ok(guard) = self.subnet_routes.read() {
            for (cidr, peer) in guard.iter() {
                if cidr.contains(dst) {
                    return Some(peer.clone());
                }
            }
        }
        None
    }

    /// Number of exact host virtual-IP routes currently installed.
    pub fn route_count(&self) -> usize {
        self.routes.read().map(|g| g.len()).unwrap_or(0)
    }

    /// Number of shared subnet CIDR routes currently installed.
    pub fn subnet_route_count(&self) -> usize {
        self.subnet_routes.read().map(|g| g.len()).unwrap_or(0)
    }
}
