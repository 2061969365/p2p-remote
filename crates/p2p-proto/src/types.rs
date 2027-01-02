use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddr};

use serde::{Deserialize, Serialize};

use crate::ProtoError;

pub const DEFAULT_VIRTUAL_CIDR: &str = "10.3.2.0/24";
pub const DEFAULT_UDP_FEC_K: u8 = 4;
pub const DEFAULT_DENSE_LARGE_STEP_WINDOW: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceOs {
    Windows,
    Linux,
    Android,
    #[serde(rename = "macos")]
    MacOS,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceCapabilities {
    pub file_manager: bool,
    pub power_control: bool,
    pub tun_supported: bool,
    #[serde(default)]
    pub ota_update: bool,
    #[serde(default)]
    pub thumbnails: bool,
    #[serde(default)]
    pub binary_rpc: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStage {
    Queued,
    Downloading,
    Verifying,
    Installing,
    Restarting,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub device_id: String,
    pub name: String,
    pub os: DeviceOs,
    pub arch: String,
    pub version: String,
    pub online: bool,
    pub nat_type: String,
    pub port_step: i32,
    pub ipv4_candidates: Vec<String>,
    pub ipv6_candidates: Vec<String>,
    pub virtual_ip: Option<String>,
    pub last_seen_unix: u64,
    pub capabilities: DeviceCapabilities,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkMode {
    #[default]
    PortForward,
    TunMesh,
    Hybrid,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransportPreference {
    #[default]
    Ipv6First,
    Ipv4Only,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberConfig {
    pub device_id: String,
    pub name: String,
    pub virtual_ip: Option<String>,
    pub shared_routes: Vec<String>,
    pub role_hint: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MappingProto {
    Tcp,
    Udp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortMappingRule {
    pub id: String,
    pub name: String,
    pub preset: Option<String>,
    pub source_device_id: String,
    pub target_device_id: String,
    pub proto: MappingProto,
    pub listen_addr: String,
    pub target_addr: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkConfig {
    pub mode: NetworkMode,
    pub virtual_cidr: String,
    pub transport_pref: TransportPreference,
    pub udp_fec_k: u8,
    pub dense_large_step_window: usize,
    pub allow_relay: bool,
    #[serde(default)]
    pub allow_file_proxy: bool,
    pub members: Vec<MemberConfig>,
    pub port_mappings: Vec<PortMappingRule>,
    pub updated_at_unix: u64,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            mode: NetworkMode::default(),
            virtual_cidr: DEFAULT_VIRTUAL_CIDR.to_string(),
            transport_pref: TransportPreference::default(),
            udp_fec_k: DEFAULT_UDP_FEC_K,
            dense_large_step_window: DEFAULT_DENSE_LARGE_STEP_WINDOW,
            allow_relay: false,
            allow_file_proxy: false,
            members: Vec::new(),
            port_mappings: Vec::new(),
            updated_at_unix: 0,
        }
    }
}

impl NetworkConfig {
    /// Validates protocol invariants on the network configuration.
    ///
    /// Relay traffic is strictly forbidden in this zero-relay P2P architecture.
    pub fn validate(&self) -> Result<(), ProtoError> {
        if self.allow_relay {
            return Err(ProtoError::RelayForbidden);
        }

        if !is_valid_ipv4_cidr(&self.virtual_cidr) {
            return Err(ProtoError::InvalidConfig(format!(
                "invalid IPv4 virtual_cidr '{}'",
                self.virtual_cidr
            )));
        }

        if !(1..=64).contains(&self.udp_fec_k) {
            return Err(ProtoError::InvalidConfig(format!(
                "udp_fec_k must be in 1..=64, got {}",
                self.udp_fec_k
            )));
        }

        if !(1..=4096).contains(&self.dense_large_step_window) {
            return Err(ProtoError::InvalidConfig(format!(
                "dense_large_step_window must be in 1..=4096, got {}",
                self.dense_large_step_window
            )));
        }

        let mut seen_virtual_ips = HashSet::new();
        for member in &self.members {
            if let Some(raw_ip) = member.virtual_ip.as_deref() {
                let ip: Ipv4Addr = raw_ip.trim().parse().map_err(|_| {
                    ProtoError::InvalidConfig(format!(
                        "member '{}' has invalid virtual_ip '{}'",
                        member.device_id, raw_ip
                    ))
                })?;
                if !seen_virtual_ips.insert(ip) {
                    return Err(ProtoError::InvalidConfig(format!(
                        "duplicate member virtual_ip '{}'",
                        ip
                    )));
                }
            }
        }

        let mut seen_listeners = HashSet::new();
        for rule in &self.port_mappings {
            let listen_addr: SocketAddr = rule.listen_addr.trim().parse().map_err(|_| {
                ProtoError::InvalidConfig(format!(
                    "port mapping '{}' has invalid listen_addr '{}'",
                    rule.id, rule.listen_addr
                ))
            })?;
            let _target_addr: SocketAddr = rule.target_addr.trim().parse().map_err(|_| {
                ProtoError::InvalidConfig(format!(
                    "port mapping '{}' has invalid target_addr '{}'",
                    rule.id, rule.target_addr
                ))
            })?;
            let key = (rule.source_device_id.as_str(), rule.proto, listen_addr);
            if !seen_listeners.insert(key) {
                return Err(ProtoError::InvalidConfig(format!(
                    "duplicate port mapping listener ({}, {:?}, {})",
                    rule.source_device_id, rule.proto, listen_addr
                )));
            }
        }

        Ok(())
    }
}

fn is_valid_ipv4_cidr(cidr: &str) -> bool {
    let Some((ip_str, prefix_str)) = cidr.trim().split_once('/') else {
        return false;
    };
    if ip_str.parse::<Ipv4Addr>().is_err() {
        return false;
    }
    if prefix_str.is_empty() || !prefix_str.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    matches!(prefix_str.parse::<u8>(), Ok(prefix) if prefix <= 32)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkPathKind {
    DirectLan,
    DirectIpv6,
    DirectIpv4,
    PunchIpv4,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LinkStatus {
    pub from_device_id: String,
    pub to_device_id: String,
    pub state: String,
    pub path_kind: LinkPathKind,
    pub peer_endpoint: String,
    pub rtt_ms: f64,
    pub loss_pct: f64,
    pub tx_bytes: u64,
    pub rx_bytes: u64,
    pub retransmits: u64,
    pub udp_fec_sent: u64,
    pub udp_fec_recovered: u64,
    pub updated_at_unix: u64,
    #[serde(default)]
    pub phase_detail: String,
    #[serde(default)]
    pub attempt_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseArtifact {
    pub platform: String,
    pub arch: String,
    pub version: String,
    pub filename: String,
    pub size_bytes: u64,
    pub sha256: String,
    pub download_url: String,
}

/// Returns the 9 Sunshine/Moonlight streaming preset port mapping rules:
/// TCP 47984, 47989, 47990, 48010 and UDP 47998, 47999, 48000, 48002, 48010.
pub fn sunshine_preset_rules(
    source_device_id: &str,
    target_device_id: &str,
) -> Vec<PortMappingRule> {
    let entries: &[(MappingProto, u16, &str)] = &[
        (MappingProto::Tcp, 47984, "Sunshine HTTPS"),
        (MappingProto::Tcp, 47989, "Sunshine HTTP"),
        (MappingProto::Tcp, 47990, "Sunshine Web UI"),
        (MappingProto::Tcp, 48010, "Sunshine RTSP"),
        (MappingProto::Udp, 47998, "Sunshine Video"),
        (MappingProto::Udp, 47999, "Sunshine Control"),
        (MappingProto::Udp, 48000, "Sunshine Audio"),
        (MappingProto::Udp, 48002, "Sunshine Mic"),
        (MappingProto::Udp, 48010, "Sunshine RTSP UDP"),
    ];

    entries
        .iter()
        .map(|(proto, port, label)| {
            let proto_str = match proto {
                MappingProto::Tcp => "tcp",
                MappingProto::Udp => "udp",
            };
            let addr = format!("127.0.0.1:{port}");
            PortMappingRule {
                id: format!("sunshine-{source_device_id}-{proto_str}-{port}"),
                name: (*label).to_string(),
                preset: Some("sunshine".to_string()),
                source_device_id: source_device_id.to_string(),
                target_device_id: target_device_id.to_string(),
                proto: *proto,
                listen_addr: addr.clone(),
                target_addr: addr,
                enabled: true,
            }
        })
        .collect()
}
