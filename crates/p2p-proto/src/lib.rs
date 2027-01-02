//! Shared, versioned `serde` protocol contract crate for `p2p-remote-public`.

pub mod rpc;
pub mod types;
pub mod ws;

use thiserror::Error;

/// Current control-plane protocol version.
pub const PROTOCOL_VERSION: u32 = 1;

/// Dedicated encrypted TCP mux stream index for File Manager + Power Control RPC.
pub const CONTROL_RPC_RULE_IDX: u16 = 0xFFFE;

/// Dedicated zero-HoL UDP datagram channel ID for optional TUN IPv4 overlay packets.
pub const TUN_CHANNEL_ID: u16 = 0xFFFD;

/// Errors raised when validating protocol structures.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProtoError {
    #[error("relay mode is forbidden: allow_relay must be false")]
    RelayForbidden,
    #[error("invalid network configuration: {0}")]
    InvalidConfig(String),
}

pub use rpc::{FileEntry, PowerActionKind, PowerResult, RpcData, RpcOp, RpcRequest, RpcResponse};
pub use types::{
    sunshine_preset_rules, DeviceCapabilities, DeviceInfo, DeviceOs, LinkPathKind, LinkStatus,
    MappingProto, MemberConfig, NetworkConfig, NetworkMode, PortMappingRule, ReleaseArtifact,
    TransportPreference, UpdateStage,
};
pub use ws::{AgentToController, ControllerToAgent, PeerEndpointInfo};

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::DeserializeOwned;
    use serde::Serialize;

    fn roundtrip<T>(value: &T) -> T
    where
        T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug,
    {
        let json = serde_json::to_string(value).expect("serialize");
        let decoded: T = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(&decoded, value);
        decoded
    }

    fn sample_device() -> DeviceInfo {
        DeviceInfo {
            device_id: "dev-01".to_string(),
            name: "Workstation".to_string(),
            os: DeviceOs::Windows,
            arch: "x86_64".to_string(),
            version: "0.1.0".to_string(),
            online: true,
            nat_type: "symmetric".to_string(),
            port_step: 4,
            ipv4_candidates: vec!["1.2.3.4:40000".to_string()],
            ipv6_candidates: vec!["[2001:db8::1]:40000".to_string()],
            virtual_ip: Some("10.3.2.10".to_string()),
            last_seen_unix: 1_700_000_000,
            capabilities: DeviceCapabilities {
                file_manager: true,
                power_control: true,
                tun_supported: true,
                ota_update: true,
                thumbnails: true,
                binary_rpc: true,
            },
        }
    }

    #[test]
    fn constants_match_spec() {
        assert_eq!(PROTOCOL_VERSION, 1);
        assert_eq!(CONTROL_RPC_RULE_IDX, 0xFFFE);
        assert_eq!(TUN_CHANNEL_ID, 0xFFFD);
    }

    #[test]
    fn network_config_defaults_and_validation() {
        let mut cfg = NetworkConfig::default();
        assert_eq!(cfg.mode, NetworkMode::PortForward);
        assert_eq!(cfg.virtual_cidr, "10.3.2.0/24");
        assert_eq!(cfg.transport_pref, TransportPreference::Ipv6First);
        assert_eq!(cfg.udp_fec_k, 4);
        assert_eq!(cfg.dense_large_step_window, 256);
        assert!(!cfg.allow_relay);
        assert!(!cfg.allow_file_proxy);
        assert!(cfg.validate().is_ok());

        cfg.allow_file_proxy = true;
        assert!(cfg.validate().is_ok());

        cfg.allow_relay = true;
        assert_eq!(cfg.validate(), Err(ProtoError::RelayForbidden));
    }

    #[test]
    fn network_config_validate_rejects_invalid_fields() {
        let mut cfg = NetworkConfig {
            virtual_cidr: "not-a-cidr".to_string(),
            ..NetworkConfig::default()
        };
        assert!(matches!(cfg.validate(), Err(ProtoError::InvalidConfig(_))));

        cfg = NetworkConfig {
            virtual_cidr: "10.3.2.0/33".to_string(),
            ..NetworkConfig::default()
        };
        assert!(matches!(cfg.validate(), Err(ProtoError::InvalidConfig(_))));

        cfg = NetworkConfig {
            udp_fec_k: 0,
            ..NetworkConfig::default()
        };
        assert!(matches!(cfg.validate(), Err(ProtoError::InvalidConfig(_))));

        cfg = NetworkConfig {
            udp_fec_k: 65,
            ..NetworkConfig::default()
        };
        assert!(matches!(cfg.validate(), Err(ProtoError::InvalidConfig(_))));

        cfg = NetworkConfig {
            dense_large_step_window: 0,
            ..NetworkConfig::default()
        };
        assert!(matches!(cfg.validate(), Err(ProtoError::InvalidConfig(_))));

        cfg = NetworkConfig {
            dense_large_step_window: 4097,
            ..NetworkConfig::default()
        };
        assert!(matches!(cfg.validate(), Err(ProtoError::InvalidConfig(_))));

        cfg = NetworkConfig {
            members: vec![
                MemberConfig {
                    device_id: "a".to_string(),
                    name: "A".to_string(),
                    virtual_ip: Some("10.3.2.10".to_string()),
                    shared_routes: vec![],
                    role_hint: None,
                },
                MemberConfig {
                    device_id: "b".to_string(),
                    name: "B".to_string(),
                    virtual_ip: Some("10.3.2.10".to_string()),
                    shared_routes: vec![],
                    role_hint: None,
                },
            ],
            ..NetworkConfig::default()
        };
        assert!(matches!(cfg.validate(), Err(ProtoError::InvalidConfig(_))));

        cfg = NetworkConfig {
            members: vec![MemberConfig {
                device_id: "a".to_string(),
                name: "A".to_string(),
                virtual_ip: Some("not-an-ip".to_string()),
                shared_routes: vec![],
                role_hint: None,
            }],
            ..NetworkConfig::default()
        };
        assert!(matches!(cfg.validate(), Err(ProtoError::InvalidConfig(_))));

        let rules = sunshine_preset_rules("src", "dst");
        let mut dup_rules = vec![rules[0].clone(), rules[0].clone()];
        dup_rules[1].id = "dup".to_string();
        cfg = NetworkConfig {
            port_mappings: dup_rules,
            ..NetworkConfig::default()
        };
        assert!(matches!(cfg.validate(), Err(ProtoError::InvalidConfig(_))));

        let mut bad_addr_rule = rules[0].clone();
        bad_addr_rule.listen_addr = "bad-addr".to_string();
        cfg = NetworkConfig {
            port_mappings: vec![bad_addr_rule],
            ..NetworkConfig::default()
        };
        assert!(matches!(cfg.validate(), Err(ProtoError::InvalidConfig(_))));

        let mut bad_target_rule = rules[0].clone();
        bad_target_rule.target_addr = "999.999.999.999:1".to_string();
        cfg = NetworkConfig {
            port_mappings: vec![bad_target_rule],
            ..NetworkConfig::default()
        };
        assert!(matches!(cfg.validate(), Err(ProtoError::InvalidConfig(_))));
    }

    #[test]
    fn network_config_allow_file_proxy_backwards_compat_and_validation() {
        let legacy_json = r#"{
            "mode": "port_forward",
            "virtual_cidr": "10.3.2.0/24",
            "transport_pref": "ipv6_first",
            "udp_fec_k": 4,
            "dense_large_step_window": 256,
            "allow_relay": false,
            "members": [],
            "port_mappings": [],
            "updated_at_unix": 0
        }"#;
        let decoded: NetworkConfig =
            serde_json::from_str(legacy_json).expect("deserialize legacy NetworkConfig");
        assert!(!decoded.allow_file_proxy);
        assert!(decoded.validate().is_ok());

        let enabled_json = r#"{
            "mode": "port_forward",
            "virtual_cidr": "10.3.2.0/24",
            "transport_pref": "ipv6_first",
            "udp_fec_k": 4,
            "dense_large_step_window": 256,
            "allow_relay": false,
            "allow_file_proxy": true,
            "members": [],
            "port_mappings": [],
            "updated_at_unix": 0
        }"#;
        let enabled: NetworkConfig =
            serde_json::from_str(enabled_json).expect("deserialize NetworkConfig with file proxy");
        assert!(enabled.allow_file_proxy);
        assert!(!enabled.allow_relay);
        assert!(enabled.validate().is_ok());
    }

    #[test]
    fn sunshine_preset_rules_returns_nine_expected_rules() {
        let rules = sunshine_preset_rules("client-a", "host-b");
        assert_eq!(rules.len(), 9);

        let tcp_ports: Vec<&str> = rules
            .iter()
            .filter(|r| r.proto == MappingProto::Tcp)
            .map(|r| r.listen_addr.as_str())
            .collect();
        assert_eq!(
            tcp_ports,
            vec![
                "127.0.0.1:47984",
                "127.0.0.1:47989",
                "127.0.0.1:47990",
                "127.0.0.1:48010",
            ]
        );

        let udp_ports: Vec<&str> = rules
            .iter()
            .filter(|r| r.proto == MappingProto::Udp)
            .map(|r| r.listen_addr.as_str())
            .collect();
        assert_eq!(
            udp_ports,
            vec![
                "127.0.0.1:47998",
                "127.0.0.1:47999",
                "127.0.0.1:48000",
                "127.0.0.1:48002",
                "127.0.0.1:48010",
            ]
        );

        for rule in &rules {
            let proto_str = match rule.proto {
                MappingProto::Tcp => "tcp",
                MappingProto::Udp => "udp",
            };
            let port = rule.listen_addr.split(':').nth(1).unwrap();
            assert_eq!(rule.id, format!("sunshine-client-a-{proto_str}-{port}"));
            assert_eq!(rule.preset.as_deref(), Some("sunshine"));
            assert_eq!(rule.source_device_id, "client-a");
            assert_eq!(rule.target_device_id, "host-b");
            assert!(rule.enabled);
        }

        // Different clients produce distinct rule IDs without collision.
        let rules_b = sunshine_preset_rules("client-b", "host-b");
        assert_ne!(rules[0].id, rules_b[0].id);
    }

    #[test]
    fn core_types_json_roundtrip() {
        let dev = sample_device();
        roundtrip(&dev);
        roundtrip(&DeviceOs::MacOS);
        assert_eq!(
            serde_json::to_string(&DeviceOs::MacOS).unwrap(),
            "\"macos\""
        );

        let cfg = NetworkConfig {
            mode: NetworkMode::Hybrid,
            members: vec![MemberConfig {
                device_id: "dev-01".to_string(),
                name: "Workstation".to_string(),
                virtual_ip: Some("10.3.2.10".to_string()),
                shared_routes: vec!["192.168.10.0/24".to_string()],
                role_hint: Some("host".to_string()),
            }],
            port_mappings: sunshine_preset_rules("dev-02", "dev-01"),
            updated_at_unix: 1_700_000_010,
            ..NetworkConfig::default()
        };
        roundtrip(&cfg);

        let link = LinkStatus {
            from_device_id: "dev-01".to_string(),
            to_device_id: "dev-02".to_string(),
            state: "connected".to_string(),
            path_kind: LinkPathKind::DirectIpv6,
            peer_endpoint: "[2001:db8::2]:40001".to_string(),
            rtt_ms: 12.5,
            loss_pct: 0.1,
            tx_bytes: 1024,
            rx_bytes: 2048,
            retransmits: 1,
            udp_fec_sent: 100,
            udp_fec_recovered: 2,
            updated_at_unix: 1_700_000_020,
            phase_detail: "ipv6_direct".to_string(),
            attempt_count: 1,
        };
        roundtrip(&link);

        for kind in [
            LinkPathKind::DirectLan,
            LinkPathKind::DirectIpv6,
            LinkPathKind::DirectIpv4,
            LinkPathKind::PunchIpv4,
            LinkPathKind::Unknown,
        ] {
            roundtrip(&kind);
        }

        // Legacy LinkStatus JSON without phase_detail / attempt_count deserializes cleanly.
        let legacy_link_json = r#"{
            "from_device_id": "a",
            "to_device_id": "b",
            "state": "connected",
            "path_kind": "punch_ipv4",
            "peer_endpoint": "1.2.3.4:5000",
            "rtt_ms": 10.0,
            "loss_pct": 0.0,
            "tx_bytes": 0,
            "rx_bytes": 0,
            "retransmits": 0,
            "udp_fec_sent": 0,
            "udp_fec_recovered": 0,
            "updated_at_unix": 1
        }"#;
        let decoded_link: LinkStatus =
            serde_json::from_str(legacy_link_json).expect("deserialize legacy LinkStatus");
        assert_eq!(decoded_link.path_kind, LinkPathKind::PunchIpv4);
        assert_eq!(decoded_link.phase_detail, "");
        assert_eq!(decoded_link.attempt_count, 0);

        let artifact = ReleaseArtifact {
            platform: "windows".to_string(),
            arch: "x86_64".to_string(),
            version: "0.1.0".to_string(),
            filename: "p2p-agent-windows-x86_64.zip".to_string(),
            size_bytes: 4_200_000,
            sha256: "deadbeef".to_string(),
            download_url: "https://example.invalid/p2p-agent.zip".to_string(),
        };
        roundtrip(&artifact);
    }

    #[test]
    fn ws_envelopes_json_roundtrip() {
        let dev = sample_device();
        let a2c = vec![
            AgentToController::Register {
                device: dev.clone(),
                token: "tok-123".to_string(),
            },
            AgentToController::Heartbeat { device: dev },
            AgentToController::PunchOffer {
                to_device_id: "dev-02".to_string(),
                session_id: "sess-1".to_string(),
                psk_hint: "hint-1".to_string(),
                candidates: vec!["1.2.3.4:5000".to_string()],
                ipv6_candidates: vec!["[2001:db8::1]:5000".to_string()],
                nat_type: "cone".to_string(),
                port_step: 1,
                force_repunch: false,
            },
            AgentToController::PunchAnswer {
                to_device_id: "dev-01".to_string(),
                session_id: "sess-1".to_string(),
                candidates: vec!["5.6.7.8:6000".to_string()],
                ipv6_candidates: vec![],
                nat_type: "symmetric".to_string(),
                port_step: 2,
            },
            AgentToController::LinkReport {
                links: vec![LinkStatus {
                    from_device_id: "dev-01".to_string(),
                    to_device_id: "dev-02".to_string(),
                    state: "connected".to_string(),
                    path_kind: LinkPathKind::DirectIpv4,
                    peer_endpoint: "5.6.7.8:6000".to_string(),
                    rtt_ms: 20.0,
                    loss_pct: 0.0,
                    tx_bytes: 10,
                    rx_bytes: 20,
                    retransmits: 0,
                    udp_fec_sent: 4,
                    udp_fec_recovered: 0,
                    updated_at_unix: 1_700_000_030,
                    phase_detail: String::new(),
                    attempt_count: 0,
                }],
            },
            AgentToController::FileProxyResponse {
                request_id: "req-1".to_string(),
                ok: true,
                error: None,
                data: Some(RpcData::Roots {
                    roots: vec!["C:\\".to_string()],
                }),
            },
            AgentToController::FileProxyResponse {
                request_id: "req-2".to_string(),
                ok: false,
                error: Some("denied".to_string()),
                data: None,
            },
        ];
        for msg in &a2c {
            roundtrip(msg);
        }

        let reg_json = serde_json::to_value(&a2c[0]).unwrap();
        assert_eq!(reg_json["type"], "register");

        // Backward-compat: `force_repunch: false` must be omitted from wire JSON.
        let offer_json = serde_json::to_value(&a2c[2]).unwrap();
        assert!(
            offer_json.get("force_repunch").is_none(),
            "default force_repunch=false must be omitted on the wire"
        );
        let forced_offer = AgentToController::PunchOffer {
            to_device_id: "dev-02".to_string(),
            session_id: "sess-force".to_string(),
            psk_hint: "hint-1".to_string(),
            candidates: vec!["1.2.3.4:5000".to_string()],
            ipv6_candidates: vec![],
            nat_type: "cone".to_string(),
            port_step: 1,
            force_repunch: true,
        };
        let forced_json = serde_json::to_value(&forced_offer).unwrap();
        assert_eq!(forced_json["force_repunch"], true);
        roundtrip(&forced_offer);

        let c2a = vec![
            ControllerToAgent::Welcome {
                protocol_version: PROTOCOL_VERSION,
                device_id: "dev-01".to_string(),
                config: NetworkConfig::default(),
                stun_addr: Some("203.0.113.10:18080".to_string()),
            },
            ControllerToAgent::ConfigPush {
                config: NetworkConfig::default(),
                peer_endpoints: vec![PeerEndpointInfo {
                    device_id: "dev-02".to_string(),
                    nat_type: "cone".to_string(),
                    port_step: 1,
                    ipv4_candidates: vec!["198.51.100.2:40000".to_string()],
                    ipv6_candidates: vec!["[2001:db8::2]:40000".to_string()],
                    online: true,
                }],
            },
            ControllerToAgent::ReconcileNow,
            ControllerToAgent::PeerCandidates {
                from_device_id: "dev-02".to_string(),
                session_id: "sess-1".to_string(),
                is_answer: true,
                psk_hint: None,
                candidates: vec!["5.6.7.8:6000".to_string()],
                ipv6_candidates: vec![],
                nat_type: "symmetric".to_string(),
                port_step: 2,
                force_repunch: false,
            },
            ControllerToAgent::TriggerTransferTask {
                task_id: "task-1".to_string(),
                target_device_id: "dev-02".to_string(),
            },
            ControllerToAgent::TriggerPowerCheck {
                task_id: "task-2".to_string(),
                target_device_id: "dev-02".to_string(),
            },
            ControllerToAgent::FileProxyRequest {
                request_id: "req-1".to_string(),
                op: RpcOp::ListDir {
                    path: "C:\\".to_string(),
                },
            },
            ControllerToAgent::Error {
                code: "relay_forbidden".to_string(),
                message: "allow_relay must be false".to_string(),
            },
        ];
        for msg in &c2a {
            roundtrip(msg);
        }

        let err_json = serde_json::to_value(&c2a[7]).unwrap();
        assert_eq!(err_json["type"], "error");
        let reconcile_json = serde_json::to_value(&c2a[2]).unwrap();
        assert_eq!(reconcile_json["type"], "reconcile_now");
        let proxy_req_json = serde_json::to_value(&c2a[6]).unwrap();
        assert_eq!(proxy_req_json["type"], "file_proxy_request");
        let minimal_proxy_resp: AgentToController = serde_json::from_str(
            r#"{"type":"file_proxy_response","request_id":"req-3","ok":true}"#,
        )
        .expect("deserialize minimal FileProxyResponse");
        assert_eq!(
            minimal_proxy_resp,
            AgentToController::FileProxyResponse {
                request_id: "req-3".to_string(),
                ok: true,
                error: None,
                data: None,
            }
        );
    }

    #[test]
    fn rpc_envelopes_json_roundtrip() {
        let requests = vec![
            RpcRequest {
                id: 1,
                op: RpcOp::ListRoots,
            },
            RpcRequest {
                id: 2,
                op: RpcOp::ListDir {
                    path: "C:\\".to_string(),
                },
            },
            RpcRequest {
                id: 3,
                op: RpcOp::Stat {
                    path: "C:\\test.bin".to_string(),
                },
            },
            RpcRequest {
                id: 4,
                op: RpcOp::ReadChunk {
                    path: "C:\\test.bin".to_string(),
                    offset: 0,
                    len: 65536,
                    binary: false,
                },
            },
            RpcRequest {
                id: 5,
                op: RpcOp::WriteChunk {
                    path: "C:\\test.bin".to_string(),
                    offset: 0,
                    data_b64: "aGVsbG8=".to_string(),
                    truncate: true,
                    sha256_final: Some("2cf24dba".to_string()),
                },
            },
            RpcRequest {
                id: 6,
                op: RpcOp::Mkdir {
                    path: "C:\\dir".to_string(),
                },
            },
            RpcRequest {
                id: 7,
                op: RpcOp::Rename {
                    from: "C:\\a".to_string(),
                    to: "C:\\b".to_string(),
                },
            },
            RpcRequest {
                id: 8,
                op: RpcOp::Delete {
                    path: "C:\\b".to_string(),
                    recursive: true,
                },
            },
            RpcRequest {
                id: 9,
                op: RpcOp::PowerAction {
                    action: PowerActionKind::Reboot,
                    delay_secs: 30,
                    confirm_token: "confirm-me".to_string(),
                },
            },
        ];
        for req in &requests {
            roundtrip(req);
        }

        let op_json = serde_json::to_value(&requests[4].op).unwrap();
        assert_eq!(op_json["op"], "write_chunk");

        let entry = FileEntry {
            name: "test.bin".to_string(),
            path: "C:\\test.bin".to_string(),
            is_dir: false,
            size: 128,
            modified_unix: 1_700_000_040,
            readonly: false,
        };
        let responses = vec![
            RpcResponse {
                id: 1,
                ok: true,
                error: None,
                data: Some(RpcData::Roots {
                    roots: vec!["C:\\".to_string(), "D:\\".to_string()],
                }),
            },
            RpcResponse {
                id: 2,
                ok: true,
                error: None,
                data: Some(RpcData::DirEntries {
                    entries: vec![entry.clone()],
                }),
            },
            RpcResponse {
                id: 3,
                ok: true,
                error: None,
                data: Some(RpcData::FileStat { entry }),
            },
            RpcResponse {
                id: 4,
                ok: true,
                error: None,
                data: Some(RpcData::ChunkData {
                    offset: 0,
                    data_b64: "aGVsbG8=".to_string(),
                    eof: true,
                    total_size: 5,
                }),
            },
            RpcResponse {
                id: 5,
                ok: true,
                error: None,
                data: Some(RpcData::WriteAck {
                    offset: 0,
                    bytes_written: 5,
                    sha256_verified: Some(true),
                }),
            },
            RpcResponse {
                id: 6,
                ok: true,
                error: None,
                data: Some(RpcData::Unit),
            },
            RpcResponse {
                id: 9,
                ok: true,
                error: None,
                data: Some(RpcData::Power {
                    result: PowerResult {
                        accepted: true,
                        dry_run: true,
                        executed_command: "shutdown /r /t 30".to_string(),
                        message: "dry run".to_string(),
                    },
                }),
            },
        ];
        for resp in &responses {
            roundtrip(resp);
        }

        let data_json = serde_json::to_value(responses[6].data.as_ref().unwrap()).unwrap();
        assert_eq!(data_json["kind"], "power");
    }

    #[test]
    fn config_push_peer_endpoints_backwards_compat_and_roundtrip() {
        let legacy_json = serde_json::json!({
            "type": "config_push",
            "config": NetworkConfig::default(),
        });
        let decoded: ControllerToAgent =
            serde_json::from_value(legacy_json).expect("deserialize legacy ConfigPush");
        assert_eq!(
            decoded,
            ControllerToAgent::ConfigPush {
                config: NetworkConfig::default(),
                peer_endpoints: vec![],
            }
        );

        let with_peers = ControllerToAgent::ConfigPush {
            config: NetworkConfig::default(),
            peer_endpoints: vec![PeerEndpointInfo {
                device_id: "peer-1".to_string(),
                nat_type: "symmetric".to_string(),
                port_step: 4,
                ipv4_candidates: vec!["203.0.113.5:50000".to_string()],
                ipv6_candidates: vec!["[2001:db8::5]:50000".to_string()],
                online: true,
            }],
        };
        roundtrip(&with_peers);
    }

    #[test]
    fn ota_update_and_power_control_ws_roundtrip_and_compat() {
        let legacy_caps: DeviceCapabilities = serde_json::from_value(serde_json::json!({
            "file_manager": true,
            "power_control": false,
            "tun_supported": true
        }))
        .expect("legacy DeviceCapabilities");
        assert!(!legacy_caps.ota_update);
        assert!(!legacy_caps.thumbnails);
        assert!(!legacy_caps.binary_rpc);

        // Legacy ReadChunk / Thumbnail without `binary` field deserialize with binary=false,
        // and binary=false omits the field on the wire for strict v0.2.31 compatibility.
        let legacy_read: RpcRequest = serde_json::from_value(serde_json::json!({
            "id": 97,
            "op": { "op": "read_chunk", "path": "/data.bin", "offset": 0, "len": 4096 }
        }))
        .expect("legacy ReadChunk");
        assert_eq!(
            legacy_read.op,
            RpcOp::ReadChunk {
                path: "/data.bin".to_string(),
                offset: 0,
                len: 4096,
                binary: false,
            }
        );
        let legacy_read_json = serde_json::to_value(&legacy_read.op).unwrap();
        assert!(legacy_read_json.get("binary").is_none());

        let binary_read = RpcRequest {
            id: 98,
            op: RpcOp::ReadChunk {
                path: "/data.bin".to_string(),
                offset: 128,
                len: 65536,
                binary: true,
            },
        };
        let binary_read_json = serde_json::to_value(&binary_read.op).unwrap();
        assert_eq!(binary_read_json["binary"], true);
        roundtrip(&binary_read);

        let legacy_thumb: RpcRequest = serde_json::from_value(serde_json::json!({
            "id": 99,
            "op": { "op": "thumbnail", "path": "/photos/pic.jpg", "max_dim": 160 }
        }))
        .expect("legacy Thumbnail");
        assert_eq!(
            legacy_thumb.op,
            RpcOp::Thumbnail {
                path: "/photos/pic.jpg".to_string(),
                max_dim: 160,
                binary: false,
            }
        );

        roundtrip(&RpcRequest {
            id: 99,
            op: RpcOp::Thumbnail {
                path: "/photos/pic.jpg".to_string(),
                max_dim: 160,
                binary: true,
            },
        });
        roundtrip(&RpcResponse {
            id: 99,
            ok: true,
            error: None,
            data: Some(RpcData::Thumbnail {
                mime: "image/jpeg".to_string(),
                data_b64: "AAAA".to_string(),
                width: 160,
                height: 90,
            }),
        });

        let cmd = ControllerToAgent::UpdateCommand {
            job_id: "upd-42".to_string(),
            target_version: "0.2.20".to_string(),
            download_url: "/api/v1/releases/download/windows-x86_64/agent".to_string(),
            sha256: "a".repeat(64),
            size_bytes: 12_345_678,
            force: false,
            component: Some("agent".to_string()),
            tray_download_url: Some("/api/v1/releases/download/windows-x86_64/tray".to_string()),
            tray_sha256: Some("b".repeat(64)),
        };
        roundtrip(&cmd);

        let prog = AgentToController::UpdateProgress {
            job_id: "upd-42".to_string(),
            stage: UpdateStage::Downloading,
            progress_pct: Some(55),
            downloaded_bytes: Some(6_790_000),
            total_bytes: Some(12_345_678),
            current_version: Some("0.2.19".to_string()),
            target_version: Some("0.2.20".to_string()),
            message: None,
            error: None,
        };
        roundtrip(&prog);

        let pwr_req = ControllerToAgent::PowerControlRequest {
            request_id: "pwr-1".to_string(),
            action: PowerActionKind::Reboot,
            delay_secs: 5,
            confirm_token: "REBOOT".to_string(),
        };
        roundtrip(&pwr_req);

        let pwr_resp = AgentToController::PowerControlResponse {
            request_id: "pwr-1".to_string(),
            ok: true,
            result: Some(PowerResult {
                accepted: true,
                dry_run: true,
                executed_command: "shutdown /r /t 5".to_string(),
                message: "dry run".to_string(),
            }),
            error: None,
        };
        roundtrip(&pwr_resp);
    }
}
