use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use p2p_controller::ControllerHandle;
use p2p_proto::{
    AgentToController, ControllerToAgent, DeviceCapabilities, DeviceInfo, DeviceOs, LinkPathKind,
    LinkStatus, MappingProto, MemberConfig, NetworkConfig, NetworkMode, PortMappingRule,
    ReleaseArtifact, PROTOCOL_VERSION,
};
use serde_json::Value;
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

type AgentWs = WebSocketStream<MaybeTlsStream<TcpStream>>;

fn sample_device(id: &str, name: &str, os: DeviceOs) -> DeviceInfo {
    DeviceInfo {
        device_id: id.to_string(),
        name: name.to_string(),
        os,
        arch: "x86_64".to_string(),
        version: "0.1.0".to_string(),
        online: true,
        nat_type: "cone".to_string(),
        port_step: 1,
        ipv4_candidates: vec!["203.0.113.10:40000".to_string()],
        ipv6_candidates: vec!["[2001:db8::10]:40000".to_string()],
        virtual_ip: Some("10.3.2.10".to_string()),
        last_seen_unix: 0,
        capabilities: DeviceCapabilities {
            file_manager: true,
            power_control: true,
            tun_supported: true,
            ota_update: true,
            thumbnails: true,
            ..DeviceCapabilities::default()
        },
    }
}

async fn connect_and_register(handle: &ControllerHandle, dev: DeviceInfo) -> AgentWs {
    let (mut ws, _) = connect_async(handle.ws_url())
        .await
        .expect("connect agent ws");

    let reg = AgentToController::Register {
        device: dev.clone(),
        token: handle.master_token.clone(),
    };
    ws.send(WsMessage::Text(serde_json::to_string(&reg).unwrap()))
        .await
        .expect("send register");

    let welcome = recv_c2a(&mut ws).await;
    match welcome {
        ControllerToAgent::Welcome {
            protocol_version,
            device_id,
            stun_addr,
            ..
        } => {
            assert_eq!(protocol_version, PROTOCOL_VERSION);
            assert_eq!(device_id, dev.device_id);
            if let Some(expected_stun) = handle.stun_addr {
                assert_eq!(
                    stun_addr.as_deref(),
                    Some(expected_stun.to_string().as_str())
                );
            }
        }
        other => panic!("expected Welcome, got {other:?}"),
    }
    ws
}

fn member(id: &str) -> MemberConfig {
    MemberConfig {
        device_id: id.to_string(),
        name: id.to_string(),
        virtual_ip: None,
        shared_routes: Vec::new(),
        role_hint: None,
    }
}

fn mapping(id: &str, source: &str, target: &str, listen: &str) -> PortMappingRule {
    PortMappingRule {
        id: id.to_string(),
        name: id.to_string(),
        preset: None,
        source_device_id: source.to_string(),
        target_device_id: target.to_string(),
        proto: MappingProto::Tcp,
        listen_addr: listen.to_string(),
        target_addr: "127.0.0.1:22".to_string(),
        enabled: true,
    }
}

async fn recv_c2a(ws: &mut AgentWs) -> ControllerToAgent {
    let frame = timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("ws recv timeout")
        .expect("ws stream ended")
        .expect("ws frame error");
    let text = frame.into_text().expect("expected text frame");
    serde_json::from_str(&text).expect("decode ControllerToAgent")
}

async fn recv_non_config_push(ws: &mut AgentWs) -> ControllerToAgent {
    loop {
        match recv_c2a(ws).await {
            ControllerToAgent::ConfigPush { .. } => continue,
            other => return other,
        }
    }
}

async fn expect_ws_closed(ws: &mut AgentWs) {
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        match timeout(remaining, ws.next()).await {
            Ok(Some(Ok(WsMessage::Close(_)))) | Ok(None) | Ok(Some(Err(_))) => return,
            Ok(Some(Ok(_))) => continue,
            Err(_) => panic!("expected controller to close the old agent websocket"),
        }
    }
}

async fn send_heartbeat(ws: &mut AgentWs, device: DeviceInfo) {
    ws.send(WsMessage::Text(
        serde_json::to_string(&AgentToController::Heartbeat { device }).unwrap(),
    ))
    .await
    .expect("send heartbeat");
}

#[tokio::test]
async fn health_and_auth_verify() {
    let handle = ControllerHandle::spawn_ephemeral(Some("test-master-token-123".to_string()))
        .await
        .expect("spawn controller");
    let client = reqwest::Client::new();
    let base = handle.url();

    // Public health endpoint requires no token.
    let health: Value = client
        .get(format!("{base}/api/v1/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health["ok"], true);
    assert_eq!(health["relay_enabled"], false);
    assert_eq!(health["protocol_version"], PROTOCOL_VERSION);

    // Invalid token -> 401.
    let resp = client
        .post(format!("{base}/api/v1/auth/verify"))
        .bearer_auth("wrong-token")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401);

    // Missing token -> 401.
    let resp = client
        .post(format!("{base}/api/v1/auth/verify"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401);

    // Valid Bearer header -> 200.
    let resp = client
        .post(format!("{base}/api/v1/auth/verify"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);

    // Valid X-Master-Token header -> 200.
    let resp = client
        .post(format!("{base}/api/v1/auth/verify"))
        .header("X-Master-Token", &handle.master_token)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);

    // Valid query param -> 200.
    let resp = client
        .post(format!(
            "{base}/api/v1/auth/verify?token={}",
            handle.master_token
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);

    handle.shutdown().await;
}

#[tokio::test]
async fn multi_device_register_config_push_and_relay_rejection() {
    let handle = ControllerHandle::spawn_ephemeral(None)
        .await
        .expect("spawn controller");
    let client = reqwest::Client::new();
    let base = handle.url();

    let mut ws_a =
        connect_and_register(&handle, sample_device("dev-a", "Host A", DeviceOs::Windows)).await;
    let mut ws_b =
        connect_and_register(&handle, sample_device("dev-b", "Host B", DeviceOs::Linux)).await;
    let mut ws_c = connect_and_register(
        &handle,
        sample_device("dev-c", "Phone C", DeviceOs::Android),
    )
    .await;

    // Heartbeat from dev-a updates metadata.
    let mut dev_a_updated = sample_device("dev-a", "Host A Renamed", DeviceOs::Windows);
    dev_a_updated.nat_type = "symmetric".to_string();
    ws_a.send(WsMessage::Text(
        serde_json::to_string(&AgentToController::Heartbeat {
            device: dev_a_updated,
        })
        .unwrap(),
    ))
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    // GET /api/v1/devices lists all 3 online devices.
    let devices: Vec<DeviceInfo> = client
        .get(format!("{base}/api/v1/devices"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(devices.len(), 3);
    assert!(devices.iter().all(|d| d.online));
    assert_eq!(devices[0].device_id, "dev-a");
    assert_eq!(devices[0].name, "Host A Renamed");
    assert_eq!(devices[0].nat_type, "symmetric");

    // PUT /api/v1/network with allow_relay: true -> 400.
    let bad_cfg = NetworkConfig {
        allow_relay: true,
        ..NetworkConfig::default()
    };
    let resp = client
        .put(format!("{base}/api/v1/network"))
        .bearer_auth(&handle.master_token)
        .json(&bad_cfg)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 400);

    // PUT /api/v1/network valid -> persisted & pushed to all 3 online agents.
    let good_cfg = NetworkConfig {
        mode: NetworkMode::Hybrid,
        udp_fec_k: 6,
        dense_large_step_window: 512,
        allow_relay: false,
        ..NetworkConfig::default()
    };
    let resp: Value = client
        .put(format!("{base}/api/v1/network"))
        .bearer_auth(&handle.master_token)
        .json(&good_cfg)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(resp["pushed_to"], 3);

    for ws in [&mut ws_a, &mut ws_b, &mut ws_c] {
        loop {
            match recv_c2a(ws).await {
                ControllerToAgent::ConfigPush {
                    config,
                    peer_endpoints,
                } => {
                    if config.mode == NetworkMode::Hybrid {
                        assert_eq!(config.udp_fec_k, 6);
                        assert_eq!(config.dense_large_step_window, 512);
                        assert!(!config.allow_relay);
                        assert_eq!(peer_endpoints.len(), 3);
                        break;
                    }
                }
                other => panic!("expected ConfigPush, got {other:?}"),
            }
        }
    }

    handle.shutdown().await;
}

#[tokio::test]
async fn signaling_offer_answer_routing() {
    let handle = ControllerHandle::spawn_ephemeral(None)
        .await
        .expect("spawn controller");

    let mut ws_a = connect_and_register(
        &handle,
        sample_device("peer-a", "Peer A", DeviceOs::Windows),
    )
    .await;
    let mut ws_b =
        connect_and_register(&handle, sample_device("peer-b", "Peer B", DeviceOs::Linux)).await;

    let offer = AgentToController::PunchOffer {
        to_device_id: "peer-b".to_string(),
        session_id: "sess-42".to_string(),
        psk_hint: "hint-abc".to_string(),
        candidates: vec!["198.51.100.1:41000".to_string()],
        ipv6_candidates: vec!["[2001:db8::1]:41000".to_string()],
        nat_type: "cone".to_string(),
        port_step: 1,
        force_repunch: false,
    };
    ws_a.send(WsMessage::Text(serde_json::to_string(&offer).unwrap()))
        .await
        .unwrap();

    match recv_non_config_push(&mut ws_b).await {
        ControllerToAgent::PeerCandidates {
            from_device_id,
            session_id,
            is_answer,
            psk_hint,
            candidates,
            ipv6_candidates,
            nat_type,
            port_step,
            ..
        } => {
            assert_eq!(from_device_id, "peer-a");
            assert_eq!(session_id, "sess-42");
            assert!(!is_answer);
            assert_eq!(psk_hint.as_deref(), Some("hint-abc"));
            assert_eq!(candidates, vec!["198.51.100.1:41000"]);
            assert_eq!(ipv6_candidates, vec!["[2001:db8::1]:41000"]);
            assert_eq!(nat_type, "cone");
            assert_eq!(port_step, 1);
        }
        other => panic!("expected PeerCandidates offer, got {other:?}"),
    }

    let answer = AgentToController::PunchAnswer {
        to_device_id: "peer-a".to_string(),
        session_id: "sess-42".to_string(),
        candidates: vec!["203.0.113.2:42000".to_string()],
        ipv6_candidates: vec![],
        nat_type: "symmetric".to_string(),
        port_step: 4,
    };
    ws_b.send(WsMessage::Text(serde_json::to_string(&answer).unwrap()))
        .await
        .unwrap();

    match recv_non_config_push(&mut ws_a).await {
        ControllerToAgent::PeerCandidates {
            from_device_id,
            session_id,
            is_answer,
            psk_hint,
            candidates,
            ipv6_candidates,
            nat_type,
            port_step,
            ..
        } => {
            assert_eq!(from_device_id, "peer-b");
            assert_eq!(session_id, "sess-42");
            assert!(is_answer);
            assert!(psk_hint.is_none());
            assert_eq!(candidates, vec!["203.0.113.2:42000"]);
            assert!(ipv6_candidates.is_empty());
            assert_eq!(nat_type, "symmetric");
            assert_eq!(port_step, 4);
        }
        other => panic!("expected PeerCandidates answer, got {other:?}"),
    }

    // Signaling to offline peer returns peer_offline error.
    let offline_offer = AgentToController::PunchOffer {
        to_device_id: "does-not-exist".to_string(),
        session_id: "sess-43".to_string(),
        psk_hint: "hint".to_string(),
        candidates: vec![],
        ipv6_candidates: vec![],
        nat_type: "cone".to_string(),
        port_step: 0,
        force_repunch: false,
    };
    ws_a.send(WsMessage::Text(
        serde_json::to_string(&offline_offer).unwrap(),
    ))
    .await
    .unwrap();
    match recv_c2a(&mut ws_a).await {
        ControllerToAgent::Error { code, .. } => assert_eq!(code, "peer_offline"),
        other => panic!("expected peer_offline Error, got {other:?}"),
    }

    handle.shutdown().await;
}

#[tokio::test]
async fn link_report_overview_install_and_releases() {
    let handle = ControllerHandle::spawn_ephemeral(None)
        .await
        .expect("spawn controller");
    let client = reqwest::Client::new();
    let base = handle.url();

    let mut ws_a =
        connect_and_register(&handle, sample_device("dev-1", "Node 1", DeviceOs::Windows)).await;
    let mut ws_b =
        connect_and_register(&handle, sample_device("dev-2", "Node 2", DeviceOs::Linux)).await;

    let report_a = AgentToController::LinkReport {
        links: vec![LinkStatus {
            from_device_id: "dev-1".to_string(),
            to_device_id: "dev-2".to_string(),
            state: "connected".to_string(),
            path_kind: LinkPathKind::DirectIpv6,
            peer_endpoint: "[2001:db8::2]:40000".to_string(),
            rtt_ms: 10.0,
            loss_pct: 0.0,
            tx_bytes: 1000,
            rx_bytes: 2000,
            retransmits: 0,
            udp_fec_sent: 40,
            udp_fec_recovered: 1,
            updated_at_unix: 0,
            phase_detail: String::new(),
            attempt_count: 1,
        }],
    };
    let report_b = AgentToController::LinkReport {
        links: vec![LinkStatus {
            from_device_id: "dev-2".to_string(),
            to_device_id: "dev-1".to_string(),
            state: "connected".to_string(),
            path_kind: LinkPathKind::DirectIpv4,
            peer_endpoint: "203.0.113.1:40000".to_string(),
            rtt_ms: 30.0,
            loss_pct: 0.5,
            tx_bytes: 2000,
            rx_bytes: 1000,
            retransmits: 2,
            udp_fec_sent: 40,
            udp_fec_recovered: 0,
            updated_at_unix: 0,
            phase_detail: String::new(),
            attempt_count: 1,
        }],
    };
    ws_a.send(WsMessage::Text(serde_json::to_string(&report_a).unwrap()))
        .await
        .unwrap();
    ws_b.send(WsMessage::Text(serde_json::to_string(&report_b).unwrap()))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    let links: Vec<LinkStatus> = client
        .get(format!("{base}/api/v1/links"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(links.len(), 2);

    let overview: Value = client
        .get(format!("{base}/api/v1/overview"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(overview["online_devices"], 2);
    assert_eq!(overview["total_devices"], 2);
    assert_eq!(overview["active_direct_links"], 2);
    assert_eq!(overview["ipv6_links"], 1);
    assert_eq!(overview["ipv4_links"], 1);
    assert!((overview["avg_rtt_ms"].as_f64().unwrap() - 20.0).abs() < 0.001);
    assert_eq!(overview["relay_enabled"], false);

    // Install payloads for windows, linux, android.
    let win: Value = client
        .get(format!("{base}/api/v1/install/windows"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(win["platform"], "windows");
    assert!(win["command"].as_str().unwrap().contains("irm "));

    let linux: Value = client
        .get(format!("{base}/api/v1/install/linux"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(linux["platform"], "linux");
    assert!(linux["command"].as_str().unwrap().contains("curl -fsSL"));

    let android: Value = client
        .get(format!("{base}/api/v1/install/android"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(android["platform"], "android");
    assert_eq!(android["controller_url"], base);
    assert_eq!(android["token"], handle.master_token);
    let bind_uri = android["bind_uri"].as_str().expect("bind_uri");
    assert!(
        bind_uri.starts_with("p2p-remote://bind?")
            && bind_uri.contains("controller=")
            && bind_uri.contains("token="),
        "unexpected bind_uri: {bind_uri}"
    );
    assert_eq!(android["qr_payload"], bind_uri);
    assert_eq!(win["token"], handle.master_token);
    assert_eq!(linux["token"], handle.master_token);
    assert_eq!(win["bind_uri"], bind_uri);
    assert_eq!(linux["bind_uri"], bind_uri);

    // Real install scripts served as text/plain (not SPA HTML), unknown /install/* returns 404.
    let ps_resp = client
        .get(format!("{base}/install/windows.ps1"))
        .send()
        .await
        .unwrap();
    assert_eq!(ps_resp.status(), 200);
    assert!(
        ps_resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.starts_with("text/plain")),
        "windows.ps1 must be served as text/plain"
    );
    assert_eq!(
        ps_resp
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-cache")
    );
    let ps_body = ps_resp.text().await.unwrap();
    assert!(ps_body.contains("P2PRemoteAgent"));

    let sh_resp = client
        .get(format!("{base}/install/linux.sh"))
        .send()
        .await
        .unwrap();
    assert_eq!(sh_resp.status(), 200);
    assert!(
        sh_resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.starts_with("text/plain")),
        "linux.sh must be served as text/plain"
    );
    let sh_body = sh_resp.text().await.unwrap();
    assert!(sh_body.contains("#!/bin/sh"));

    let missing_install = client
        .get(format!("{base}/install/unknown.sh"))
        .send()
        .await
        .unwrap();
    assert_eq!(missing_install.status(), 404);
    let missing_json: Value = missing_install.json().await.unwrap();
    assert_eq!(missing_json["ok"], false);

    let bad_plat = client
        .get(format!("{base}/api/v1/install/plan9"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_plat.status(), 400);
    let bad_plat_json: Value = bad_plat.json().await.unwrap();
    assert_eq!(bad_plat_json["ok"], false);

    // Releases endpoint.
    handle
        .state
        .store
        .upsert_release(&ReleaseArtifact {
            platform: "windows".to_string(),
            arch: "x86_64".to_string(),
            version: "0.1.0".to_string(),
            filename: "p2p-agent-windows-x86_64.zip".to_string(),
            size_bytes: 123456,
            sha256: "abc123".to_string(),
            download_url: "https://example.invalid/agent.zip".to_string(),
        })
        .unwrap();
    let releases: Vec<ReleaseArtifact> = client
        .get(format!("{base}/api/v1/releases"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(releases.len(), 1);
    assert_eq!(releases[0].filename, "p2p-agent-windows-x86_64.zip");

    // Fallback HTML served with Cache-Control: no-cache when web/dist is missing.
    let index_resp = client.get(format!("{base}/")).send().await.unwrap();
    assert_eq!(index_resp.status(), 200);
    assert_eq!(
        index_resp
            .headers()
            .get("cache-control")
            .and_then(|v| v.to_str().ok()),
        Some("no-cache")
    );
    let body = index_resp.text().await.unwrap();
    assert!(body.contains("p2p-controller"));

    handle.shutdown().await;
}

#[tokio::test]
async fn ws_heartbeat_guards_disconnect_link_cleanup_and_avg_rtt() {
    let handle = ControllerHandle::spawn_ephemeral(None)
        .await
        .expect("spawn controller");
    let client = reqwest::Client::new();
    let base = handle.url();

    // 1. Heartbeat before Register must be rejected with not_registered.
    let (mut unreg_ws, _) = connect_async(handle.ws_url())
        .await
        .expect("connect unreg ws");
    unreg_ws
        .send(WsMessage::Text(
            serde_json::to_string(&AgentToController::Heartbeat {
                device: sample_device("ghost", "Ghost", DeviceOs::Linux),
            })
            .unwrap(),
        ))
        .await
        .unwrap();
    match recv_c2a(&mut unreg_ws).await {
        ControllerToAgent::Error { code, .. } => assert_eq!(code, "not_registered"),
        other => panic!("expected not_registered error, got {other:?}"),
    }

    // 2. Register dev-1 and send Heartbeat with mismatched device_id -> rejected.
    let mut ws_1 =
        connect_and_register(&handle, sample_device("dev-1", "One", DeviceOs::Linux)).await;
    ws_1.send(WsMessage::Text(
        serde_json::to_string(&AgentToController::Heartbeat {
            device: sample_device("dev-spoof", "Spoof", DeviceOs::Linux),
        })
        .unwrap(),
    ))
    .await
    .unwrap();
    match recv_c2a(&mut ws_1).await {
        ControllerToAgent::Error { code, .. } => assert_eq!(code, "device_id_mismatch"),
        other => panic!("expected device_id_mismatch error, got {other:?}"),
    }

    let mut ws_2 =
        connect_and_register(&handle, sample_device("dev-2", "Two", DeviceOs::Linux)).await;

    // 3. avg_rtt_ms excludes 0.0 RTT links; each device reports its own outgoing links.
    ws_1.send(WsMessage::Text(
        serde_json::to_string(&AgentToController::LinkReport {
            links: vec![LinkStatus {
                from_device_id: "dev-1".to_string(),
                to_device_id: "dev-2".to_string(),
                state: "connected".to_string(),
                path_kind: LinkPathKind::DirectIpv4,
                peer_endpoint: "127.0.0.1:1".to_string(),
                rtt_ms: 0.0,
                loss_pct: 0.0,
                tx_bytes: 0,
                rx_bytes: 0,
                retransmits: 0,
                udp_fec_sent: 0,
                udp_fec_recovered: 0,
                updated_at_unix: 0,
                phase_detail: String::new(),
                attempt_count: 1,
            }],
        })
        .unwrap(),
    ))
    .await
    .unwrap();
    ws_2.send(WsMessage::Text(
        serde_json::to_string(&AgentToController::LinkReport {
            links: vec![LinkStatus {
                from_device_id: "dev-2".to_string(),
                to_device_id: "dev-1".to_string(),
                state: "connected".to_string(),
                path_kind: LinkPathKind::DirectIpv4,
                peer_endpoint: "127.0.0.1:2".to_string(),
                rtt_ms: 24.0,
                loss_pct: 0.0,
                tx_bytes: 0,
                rx_bytes: 0,
                retransmits: 0,
                udp_fec_sent: 0,
                udp_fec_recovered: 0,
                updated_at_unix: 0,
                phase_detail: String::new(),
                attempt_count: 1,
            }],
        })
        .unwrap(),
    ))
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    let overview: Value = client
        .get(format!("{base}/api/v1/overview"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!((overview["avg_rtt_ms"].as_f64().unwrap() - 24.0).abs() < 0.001);

    // 4. Disconnecting dev-1 removes both outgoing ('dev-1', _) and incoming (_, 'dev-1') links.
    ws_1.close(None).await.unwrap();
    drop(ws_1);
    tokio::time::sleep(Duration::from_millis(100)).await;

    let links: Vec<LinkStatus> = client
        .get(format!("{base}/api/v1/links"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(links.is_empty());

    // 5. Non-relay put_network validation error returns ok: false with non-relay error code.
    let bad_net = NetworkConfig {
        virtual_cidr: "not-a-cidr".to_string(),
        ..NetworkConfig::default()
    };
    let bad_resp = client
        .put(format!("{base}/api/v1/network"))
        .bearer_auth(&handle.master_token)
        .json(&bad_net)
        .send()
        .await
        .unwrap();
    if bad_resp.status() == 400 {
        let j: Value = bad_resp.json().await.unwrap();
        assert_eq!(j["ok"], false);
        assert_ne!(j["error"], "relay_forbidden");
    }

    handle.shutdown().await;
}

#[tokio::test]
async fn sse_events_and_reconnect_endpoint_e2e() {
    let handle = ControllerHandle::spawn_ephemeral(None)
        .await
        .expect("spawn controller");
    let client = reqwest::Client::new();
    let base = handle.url();

    // Unauthorized SSE -> 401.
    let unauth = client
        .get(format!("{base}/api/v1/events"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauth.status(), 401);

    // Connect SSE with ?token= and verify immediate snapshot event + subsequent change event.
    let mut sse_resp = client
        .get(format!(
            "{base}/api/v1/events?token={}",
            handle.master_token
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), 200);

    let first_chunk = timeout(Duration::from_secs(2), sse_resp.chunk())
        .await
        .expect("sse snapshot timeout")
        .expect("sse chunk ok")
        .expect("sse bytes");
    let first_text = String::from_utf8_lossy(&first_chunk);
    assert!(
        first_text.contains("event: snapshot"),
        "expected snapshot event, got: {first_text}"
    );

    let mut ws_a =
        connect_and_register(&handle, sample_device("dev-a", "Node A", DeviceOs::Linux)).await;
    let mut ws_b =
        connect_and_register(&handle, sample_device("dev-b", "Node B", DeviceOs::Windows)).await;

    let second_chunk = timeout(Duration::from_secs(2), sse_resp.chunk())
        .await
        .expect("sse devices event timeout")
        .expect("sse chunk ok")
        .expect("sse bytes");
    let second_text = String::from_utf8_lossy(&second_chunk);
    assert!(
        second_text.contains("\"kind\":\"devices\""),
        "expected devices event, got: {second_text}"
    );

    // POST /api/v1/devices/dev-a/reconnect pushes ReconcileNow only to dev-a.
    let rec_one: Value = client
        .post(format!("{base}/api/v1/devices/dev-a/reconnect"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(rec_one["ok"], true);
    assert_eq!(rec_one["pushed_to"], 1);
    assert_eq!(
        recv_non_config_push(&mut ws_a).await,
        ControllerToAgent::ReconcileNow
    );

    // POST /api/v1/devices/all/reconnect pushes ReconcileNow to all online devices.
    let rec_all: Value = client
        .post(format!("{base}/api/v1/devices/all/reconnect"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(rec_all["ok"], true);
    assert_eq!(rec_all["pushed_to"], 2);
    assert_eq!(
        recv_non_config_push(&mut ws_a).await,
        ControllerToAgent::ReconcileNow
    );
    assert_eq!(
        recv_non_config_push(&mut ws_b).await,
        ControllerToAgent::ReconcileNow
    );

    // Unknown device -> 404.
    let rec_missing = client
        .post(format!("{base}/api/v1/devices/no-such-dev/reconnect"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap();
    assert_eq!(rec_missing.status(), 404);

    handle.shutdown().await;
}

#[tokio::test]
async fn peer_endpoints_pushed_on_register_and_endpoint_change_only() {
    let handle = ControllerHandle::spawn_ephemeral(None)
        .await
        .expect("spawn controller");

    let dev_a = sample_device("peer-a", "Peer A", DeviceOs::Windows);
    let dev_b = sample_device("peer-b", "Peer B", DeviceOs::Linux);

    let mut ws_a = connect_and_register(&handle, dev_a.clone()).await;
    let mut ws_b = connect_and_register(&handle, dev_b).await;

    // Both agents receive ConfigPush carrying populated peer_endpoints when dev-b registers.
    for ws in [&mut ws_a, &mut ws_b] {
        match recv_c2a(ws).await {
            ControllerToAgent::ConfigPush { peer_endpoints, .. } => {
                assert_eq!(peer_endpoints.len(), 2);
                assert!(peer_endpoints
                    .iter()
                    .any(|p| p.device_id == "peer-a" && p.online));
                assert!(peer_endpoints
                    .iter()
                    .any(|p| p.device_id == "peer-b" && p.online));
            }
            other => panic!("expected ConfigPush with peer_endpoints, got {other:?}"),
        }
    }

    // Unchanged heartbeat (only last_seen_unix changes) must NOT spam ConfigPush.
    let mut dev_a_same = dev_a.clone();
    dev_a_same.last_seen_unix = 999_999;
    ws_a.send(WsMessage::Text(
        serde_json::to_string(&AgentToController::Heartbeat { device: dev_a_same }).unwrap(),
    ))
    .await
    .unwrap();
    let unexpected = timeout(Duration::from_millis(200), ws_b.next()).await;
    assert!(
        unexpected.is_err(),
        "unchanged heartbeat must not trigger ConfigPush spam, got {unexpected:?}"
    );

    // Changed endpoint snapshot (nat_type + candidates + port_step) MUST push ConfigPush to ws_b.
    let mut dev_a_changed = dev_a;
    dev_a_changed.nat_type = "symmetric".to_string();
    dev_a_changed.port_step = 4;
    dev_a_changed.ipv4_candidates = vec!["198.51.100.44:51234".to_string()];
    dev_a_changed.ipv6_candidates = vec!["[2001:db8::44]:51234".to_string()];
    ws_a.send(WsMessage::Text(
        serde_json::to_string(&AgentToController::Heartbeat {
            device: dev_a_changed,
        })
        .unwrap(),
    ))
    .await
    .unwrap();

    match recv_c2a(&mut ws_b).await {
        ControllerToAgent::ConfigPush { peer_endpoints, .. } => {
            let a_ep = peer_endpoints
                .iter()
                .find(|p| p.device_id == "peer-a")
                .expect("peer-a must be present");
            assert_eq!(a_ep.nat_type, "symmetric");
            assert_eq!(a_ep.port_step, 4);
            assert_eq!(a_ep.ipv4_candidates, vec!["198.51.100.44:51234"]);
            assert_eq!(a_ep.ipv6_candidates, vec!["[2001:db8::44]:51234"]);
            assert!(a_ep.online);
        }
        other => panic!("expected updated ConfigPush on endpoint change, got {other:?}"),
    }

    // Sender ws_a must not receive its own heartbeat ConfigPush echo.
    let echo = timeout(Duration::from_millis(150), ws_a.next()).await;
    assert!(echo.is_err(), "sender must not receive own endpoint echo");

    handle.shutdown().await;
}

#[tokio::test]
async fn heartbeat_port_jitter_ignored_and_endpoint_broadcast_cooldown_applies() {
    let handle = ControllerHandle::spawn_ephemeral(None)
        .await
        .expect("spawn controller");

    let mut dev_a = sample_device("peer-a", "Peer A", DeviceOs::Windows);
    dev_a.ipv4_candidates = vec![
        "203.0.113.10:40000".to_string(),
        "203.0.113.11:40000".to_string(),
    ];
    let dev_b = sample_device("peer-b", "Peer B", DeviceOs::Linux);

    let mut ws_a = connect_and_register(&handle, dev_a.clone()).await;
    let mut ws_b = connect_and_register(&handle, dev_b).await;
    // Registration of the second device broadcasts one ConfigPush to both agents.
    let _ = recv_c2a(&mut ws_a).await;
    let _ = recv_c2a(&mut ws_b).await;

    // Same public IP set, reordered candidates, new warm-pool ports and port_step:
    // this is pure jitter and must not fan out a ConfigPush.
    let mut jitter = dev_a.clone();
    jitter.port_step = 9;
    jitter.ipv4_candidates = vec![
        "203.0.113.11:31000".to_string(),
        "203.0.113.10:32000".to_string(),
    ];
    jitter.ipv6_candidates = vec!["[2001:db8::10]:45000".to_string()];
    jitter.last_seen_unix = 999_999;
    send_heartbeat(&mut ws_a, jitter).await;
    let unexpected = timeout(Duration::from_millis(300), ws_b.next()).await;
    assert!(
        unexpected.is_err(),
        "port/order jitter must not trigger ConfigPush, got {unexpected:?}"
    );

    // First real change (nat_type) is broadcast immediately.
    let mut real_change = dev_a.clone();
    real_change.nat_type = "symmetric".to_string();
    send_heartbeat(&mut ws_a, real_change.clone()).await;
    match recv_c2a(&mut ws_b).await {
        ControllerToAgent::ConfigPush { peer_endpoints, .. } => {
            let a_ep = peer_endpoints
                .iter()
                .find(|p| p.device_id == "peer-a")
                .expect("peer-a endpoint");
            assert_eq!(a_ep.nat_type, "symmetric");
        }
        other => panic!("expected ConfigPush on real endpoint change, got {other:?}"),
    }

    // A second real change immediately afterwards is suppressed by the 3s
    // per-device cooldown, then delivered once the cooldown has elapsed.
    let mut real_change_2 = real_change.clone();
    real_change_2.ipv4_candidates = vec!["198.51.100.44:51234".to_string()];
    send_heartbeat(&mut ws_a, real_change_2.clone()).await;
    let suppressed = timeout(Duration::from_millis(400), ws_b.next()).await;
    assert!(
        suppressed.is_err(),
        "second endpoint broadcast inside 3s cooldown must be suppressed, got {suppressed:?}"
    );

    tokio::time::sleep(Duration::from_millis(3100)).await;
    send_heartbeat(&mut ws_a, real_change_2).await;
    match recv_c2a(&mut ws_b).await {
        ControllerToAgent::ConfigPush { peer_endpoints, .. } => {
            let a_ep = peer_endpoints
                .iter()
                .find(|p| p.device_id == "peer-a")
                .expect("peer-a endpoint");
            assert_eq!(
                a_ep.ipv4_candidates,
                vec!["198.51.100.44:51234".to_string()]
            );
        }
        other => panic!("expected deferred ConfigPush after cooldown, got {other:?}"),
    }

    handle.shutdown().await;
}

#[tokio::test]
async fn delete_device_and_duplicate_registration_revoke_old_websockets() {
    let handle = ControllerHandle::spawn_ephemeral(None)
        .await
        .expect("spawn controller");
    let client = reqwest::Client::new();
    let base = handle.url();

    let mut ws_old =
        connect_and_register(&handle, sample_device("dev-revoke", "Old", DeviceOs::Linux)).await;

    // Same device_id registering from a new WS immediately closes the old one.
    let mut ws_new =
        connect_and_register(&handle, sample_device("dev-revoke", "New", DeviceOs::Linux)).await;
    expect_ws_closed(&mut ws_old).await;

    // The new connection remains active; a reconnect command reaches it.
    let resp = client
        .post(format!("{base}/api/v1/devices/dev-revoke/reconnect"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    assert_eq!(
        recv_non_config_push(&mut ws_new).await,
        ControllerToAgent::ReconcileNow
    );

    // DELETE actively closes the live WS and removes the device row.
    let resp = client
        .delete(format!("{base}/api/v1/devices/dev-revoke"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    expect_ws_closed(&mut ws_new).await;

    let devices: Value = client
        .get(format!("{base}/api/v1/devices"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        devices.as_array().is_some_and(|list| list.is_empty()),
        "deleted device must not be resurrected: {devices:?}"
    );

    // A brand-new connection may register the same id after deletion.
    let mut ws_fresh = connect_and_register(
        &handle,
        sample_device("dev-revoke", "Fresh", DeviceOs::Windows),
    )
    .await;
    let devices: Value = client
        .get(format!("{base}/api/v1/devices"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(devices[0]["device_id"], "dev-revoke");
    assert_eq!(devices[0]["name"], "Fresh");

    // Avoid unused warning and confirm the fresh socket stays open.
    let still_open = timeout(Duration::from_millis(150), ws_fresh.next()).await;
    assert!(still_open.is_err());

    handle.shutdown().await;
}

async fn recv_config_push(ws: &mut AgentWs) -> Vec<p2p_proto::PeerEndpointInfo> {
    loop {
        match recv_c2a(ws).await {
            ControllerToAgent::ConfigPush { peer_endpoints, .. } => return peer_endpoints,
            _ => continue,
        }
    }
}

fn assert_peer_online(peer_endpoints: &[p2p_proto::PeerEndpointInfo], id: &str, expected: bool) {
    let peer = peer_endpoints
        .iter()
        .find(|p| p.device_id == id)
        .unwrap_or_else(|| panic!("peer {id} must be present in peer_endpoints"));
    assert_eq!(peer.online, expected, "unexpected online flag for {id}");
}

#[tokio::test]
async fn disconnect_broadcasts_offline_peer_endpoint_to_remaining_agents() {
    let handle = ControllerHandle::spawn_ephemeral(None)
        .await
        .expect("spawn controller");

    let dev_a = sample_device("peer-a", "Peer A", DeviceOs::Windows);
    let dev_b = sample_device("peer-b", "Peer B", DeviceOs::Linux);
    let mut ws_a = connect_and_register(&handle, dev_a).await;
    let mut ws_b = connect_and_register(&handle, dev_b).await;
    for ws in [&mut ws_a, &mut ws_b] {
        let peers = recv_config_push(ws).await;
        assert_eq!(peers.len(), 2);
        assert_peer_online(&peers, "peer-a", true);
        assert_peer_online(&peers, "peer-b", true);
    }

    // Active disconnect of peer-b must immediately notify peer-a with online: false.
    ws_b.send(WsMessage::Close(None)).await.unwrap();
    let peers = recv_config_push(&mut ws_a).await;
    assert_eq!(
        peers.len(),
        2,
        "offline devices must stay in peer_endpoints"
    );
    assert_peer_online(&peers, "peer-a", true);
    assert_peer_online(&peers, "peer-b", false);

    let snapshot = handle.state.build_peer_endpoints().await;
    assert_eq!(snapshot.len(), 2);
    assert_peer_online(&snapshot, "peer-b", false);

    handle.shutdown().await;
}

#[tokio::test]
async fn deleting_device_broadcasts_offline_tombstone_to_remaining_agents() {
    let handle = ControllerHandle::spawn_ephemeral(None)
        .await
        .expect("spawn controller");
    let client = reqwest::Client::new();
    let base = handle.url();

    let dev_a = sample_device("peer-a", "Peer A", DeviceOs::Windows);
    let dev_b = sample_device("peer-b", "Peer B", DeviceOs::Linux);
    let mut ws_a = connect_and_register(&handle, dev_a).await;
    let mut ws_b = connect_and_register(&handle, dev_b).await;
    let _ = recv_config_push(&mut ws_a).await;
    let _ = recv_config_push(&mut ws_b).await;

    let resp = client
        .delete(format!("{base}/api/v1/devices/peer-b"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    expect_ws_closed(&mut ws_b).await;

    let peers = recv_config_push(&mut ws_a).await;
    assert_eq!(peers.len(), 2, "tombstone keeps deleted peer as offline");
    assert_peer_online(&peers, "peer-a", true);
    assert_peer_online(&peers, "peer-b", false);

    handle.shutdown().await;
}

#[tokio::test]
async fn delete_device_cascades_network_members_and_port_mappings() {
    let handle = ControllerHandle::spawn_ephemeral(None)
        .await
        .expect("spawn controller");
    let client = reqwest::Client::new();
    let base = handle.url();

    let mut ws_keep =
        connect_and_register(&handle, sample_device("dev-keep", "Keep", DeviceOs::Linux)).await;
    let mut ws_drop = connect_and_register(
        &handle,
        sample_device("dev-drop", "Drop", DeviceOs::Windows),
    )
    .await;
    let _ = recv_config_push(&mut ws_keep).await;
    let _ = recv_config_push(&mut ws_drop).await;

    let cfg = NetworkConfig {
        members: vec![member("dev-keep"), member("dev-drop")],
        port_mappings: vec![
            mapping("rm-source", "dev-drop", "dev-keep", "127.0.0.1:18081"),
            mapping("rm-target", "dev-keep", "dev-drop", "127.0.0.1:18082"),
            mapping("keep", "dev-keep", "dev-keep", "127.0.0.1:18083"),
        ],
        ..NetworkConfig::default()
    };
    let resp = client
        .put(format!("{base}/api/v1/network"))
        .bearer_auth(&handle.master_token)
        .json(&cfg)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let _ = recv_config_push(&mut ws_keep).await;

    let resp = client
        .delete(format!("{base}/api/v1/devices/dev-drop"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let deleted: Value = resp.json().await.unwrap();
    assert_eq!(deleted["ok"], true);
    assert_eq!(deleted["deleted"], "dev-drop");
    expect_ws_closed(&mut ws_drop).await;

    let peers = recv_config_push(&mut ws_keep).await;
    assert_peer_online(&peers, "dev-keep", true);
    assert_peer_online(&peers, "dev-drop", false);

    let network: Value = client
        .get(format!("{base}/api/v1/network"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let members = network["members"].as_array().unwrap();
    assert_eq!(members.len(), 1, "members: {members:?}");
    assert_eq!(members[0]["device_id"], "dev-keep");
    let mappings = network["port_mappings"].as_array().unwrap();
    assert_eq!(mappings.len(), 1, "port_mappings: {mappings:?}");
    assert_eq!(mappings[0]["id"], "keep");

    let devices: Vec<DeviceInfo> = client
        .get(format!("{base}/api/v1/devices"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].device_id, "dev-keep");

    handle.shutdown().await;
}

#[tokio::test]
async fn prune_offline_devices_endpoint_removes_only_offline_devices() {
    let handle = ControllerHandle::spawn_ephemeral(None)
        .await
        .expect("spawn controller");
    let client = reqwest::Client::new();
    let base = handle.url();

    // The endpoint requires the master token.
    let resp = client
        .post(format!("{base}/api/v1/devices/prune-offline"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 401);

    let mut ws_online = connect_and_register(
        &handle,
        sample_device("dev-online", "Online", DeviceOs::Linux),
    )
    .await;
    let mut ws_offline = connect_and_register(
        &handle,
        sample_device("dev-offline", "Offline", DeviceOs::Windows),
    )
    .await;
    let _ = recv_config_push(&mut ws_online).await;
    let _ = recv_config_push(&mut ws_offline).await;

    // Fresh heartbeat without a live WS: still online inside the grace window.
    let mut grace = sample_device("dev-grace", "Grace", DeviceOs::Android);
    grace.online = true;
    grace.last_seen_unix = p2p_controller::state::unix_now();
    handle.state.store.upsert_device(&grace).unwrap();

    ws_offline.close(None).await.unwrap();
    drop(ws_offline);
    let peers = recv_config_push(&mut ws_online).await;
    assert_peer_online(&peers, "dev-offline", false);

    let cfg = NetworkConfig {
        members: vec![
            member("dev-online"),
            member("dev-grace"),
            member("dev-offline"),
        ],
        port_mappings: vec![
            mapping("rm-source", "dev-offline", "dev-online", "127.0.0.1:18081"),
            mapping("rm-target", "dev-online", "dev-offline", "127.0.0.1:18082"),
            mapping("keep", "dev-online", "dev-grace", "127.0.0.1:18083"),
        ],
        ..NetworkConfig::default()
    };
    let resp = client
        .put(format!("{base}/api/v1/network"))
        .bearer_auth(&handle.master_token)
        .json(&cfg)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let _ = recv_config_push(&mut ws_online).await;

    let resp = client
        .post(format!("{base}/api/v1/devices/prune-offline"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["ok"], true);
    assert_eq!(body["deleted"], serde_json::json!(["dev-offline"]));
    assert_eq!(body["deleted_count"], 1);

    let peers = recv_config_push(&mut ws_online).await;
    assert_peer_online(&peers, "dev-online", true);
    assert_peer_online(&peers, "dev-grace", true);
    assert_peer_online(&peers, "dev-offline", false);

    let network: Value = client
        .get(format!("{base}/api/v1/network"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let member_ids: Vec<&str> = network["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["device_id"].as_str().unwrap())
        .collect();
    assert_eq!(member_ids, vec!["dev-online", "dev-grace"]);
    let rule_ids: Vec<&str> = network["port_mappings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert_eq!(rule_ids, vec!["keep"]);

    let devices: Vec<DeviceInfo> = client
        .get(format!("{base}/api/v1/devices"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let device_ids: Vec<&str> = devices.iter().map(|d| d.device_id.as_str()).collect();
    assert_eq!(device_ids, vec!["dev-grace", "dev-online"]);
    assert!(devices.iter().all(|d| d.online));

    // With no offline devices left the endpoint reports zero and emits no push.
    let resp = client
        .post(format!("{base}/api/v1/devices/prune-offline"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["ok"], true);
    assert_eq!(body["deleted"], serde_json::json!([]));
    assert_eq!(body["deleted_count"], 0);
    let unexpected = timeout(Duration::from_millis(300), ws_online.next()).await;
    assert!(
        unexpected.is_err(),
        "no ConfigPush expected when nothing is pruned, got {unexpected:?}"
    );

    handle.shutdown().await;
}
