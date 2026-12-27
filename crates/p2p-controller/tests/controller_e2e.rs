use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use p2p_controller::ControllerHandle;
use p2p_proto::{
    AgentToController, ControllerToAgent, DeviceCapabilities, DeviceInfo, DeviceOs, LinkPathKind,
    LinkStatus, NetworkConfig, NetworkMode, ReleaseArtifact, PROTOCOL_VERSION,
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
            ..
        } => {
            assert_eq!(protocol_version, PROTOCOL_VERSION);
            assert_eq!(device_id, dev.device_id);
        }
        other => panic!("expected Welcome, got {other:?}"),
    }
    ws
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
        match recv_c2a(ws).await {
            ControllerToAgent::ConfigPush { config } => {
                assert_eq!(config.mode, NetworkMode::Hybrid);
                assert_eq!(config.udp_fec_k, 6);
                assert_eq!(config.dense_large_step_window, 512);
                assert!(!config.allow_relay);
            }
            other => panic!("expected ConfigPush, got {other:?}"),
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
    };
    ws_a.send(WsMessage::Text(serde_json::to_string(&offer).unwrap()))
        .await
        .unwrap();

    match recv_c2a(&mut ws_b).await {
        ControllerToAgent::PeerCandidates {
            from_device_id,
            session_id,
            is_answer,
            psk_hint,
            candidates,
            ipv6_candidates,
            nat_type,
            port_step,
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

    match recv_c2a(&mut ws_a).await {
        ControllerToAgent::PeerCandidates {
            from_device_id,
            session_id,
            is_answer,
            psk_hint,
            candidates,
            ipv6_candidates,
            nat_type,
            port_step,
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
    let _ws_b =
        connect_and_register(&handle, sample_device("dev-2", "Node 2", DeviceOs::Linux)).await;

    let report = AgentToController::LinkReport {
        links: vec![
            LinkStatus {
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
            },
            LinkStatus {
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
            },
        ],
    };
    ws_a.send(WsMessage::Text(serde_json::to_string(&report).unwrap()))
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

    let bad_plat = client
        .get(format!("{base}/api/v1/install/plan9"))
        .bearer_auth(&handle.master_token)
        .send()
        .await
        .unwrap();
    assert_eq!(bad_plat.status(), 400);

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

    // Fallback HTML served when web/dist is missing.
    let index_resp = client.get(format!("{base}/")).send().await.unwrap();
    assert_eq!(index_resp.status(), 200);
    let body = index_resp.text().await.unwrap();
    assert!(body.contains("p2p-controller"));

    handle.shutdown().await;
}
