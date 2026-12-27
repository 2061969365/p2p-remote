use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use p2p_agent::{run_controller_client, AgentConfig, SessionManager};
use p2p_controller::ControllerHandle;
use p2p_proto::{
    DeviceInfo, LinkStatus, MappingProto, MemberConfig, NetworkConfig, NetworkMode,
    PortMappingRule, PowerActionKind,
};
use p2p_rpc::format_power_command;
use rand::RngCore;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};

fn make_temp_dir(label: &str) -> PathBuf {
    let mut rand_bytes = [0u8; 4];
    rand::thread_rng().fill_bytes(&mut rand_bytes);
    let dir = std::env::temp_dir().join(format!(
        "p2p-agent-test-{label}-{}",
        hex::encode(rand_bytes)
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn make_config(
    controller_url: &str,
    master_token: &str,
    device_id: &str,
    allowed_roots: Vec<PathBuf>,
    power_dry_run: bool,
) -> AgentConfig {
    AgentConfig {
        controller_url: controller_url.to_string(),
        master_token: master_token.to_string(),
        device_id: device_id.to_string(),
        device_name: device_id.to_string(),
        role: "auto".to_string(),
        local_api_listen: "127.0.0.1:0".to_string(),
        power_dry_run,
        fs_enabled: true,
        fs_read_only: false,
        fs_allowed_roots: allowed_roots,
        power_enabled: true,
        tun_enabled: false,
        psk_base64: None,
        heartbeat_interval_secs: 5,
        link_report_interval_secs: 1,
    }
}

async fn establish_direct_udp_pair(
    host: &SessionManager,
    host_peer_label: &str,
    guest: &SessionManager,
    guest_peer_label: &str,
) {
    let host_sock = UdpSocket::bind("127.0.0.1:0").await.expect("bind host udp");
    let guest_sock = UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("bind guest udp");
    let host_addr = host_sock.local_addr().expect("host addr");
    let guest_addr = guest_sock.local_addr().expect("guest addr");
    drop(guest_sock);

    let host_peer = host_peer_label.to_string();
    let host_accept = host.accept_direct_host_on_socket(host_peer, host_sock, Some(guest_addr));
    let guest_connect =
        guest.add_direct_peer_session(guest_peer_label.to_string(), guest_addr, host_addr);

    let (h_res, g_res) = tokio::join!(host_accept, guest_connect);
    h_res.expect("host accept direct session");
    g_res.expect("guest connect direct session");
}

async fn spawn_tcp_echo_server() -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind echo");
    let addr = listener.local_addr().expect("echo addr");
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                loop {
                    match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if stream.write_all(&buf[..n]).await.is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
    });
    (addr, task)
}

async fn pick_free_tcp_addr() -> String {
    let l = TcpListener::bind("127.0.0.1:0").await.expect("pick port");
    let addr = l.local_addr().expect("local addr");
    drop(l);
    addr.to_string()
}

#[tokio::test]
async fn three_guests_connect_to_one_host_concurrently() {
    let controller = ControllerHandle::spawn_ephemeral(None)
        .await
        .expect("spawn controller");
    let ctrl_url = controller.url();
    let token = controller.master_token.clone();

    let host_root = make_temp_dir("host-root");
    let guest_dir = make_temp_dir("guest-files");

    let host = Arc::new(
        SessionManager::new(make_config(
            &ctrl_url,
            &token,
            "host-01",
            vec![host_root.clone()],
            true,
        ))
        .expect("host manager"),
    );

    let mut guests = Vec::new();
    for i in 1..=3 {
        let g = Arc::new(
            SessionManager::new(make_config(
                &ctrl_url,
                &token,
                &format!("guest-0{i}"),
                Vec::new(),
                true,
            ))
            .expect("guest manager"),
        );
        guests.push(g);
    }

    // Establish 3 simultaneous direct UDP tunnels to the single Host (Many-to-One!).
    for (idx, g) in guests.iter().enumerate() {
        let gid = format!("guest-0{}", idx + 1);
        establish_direct_udp_pair(&host, &gid, g, "host-01").await;
    }

    // Verify all 3 guests are registered concurrently without evicting one another.
    assert_eq!(
        host.connected_peers().await,
        vec!["guest-01", "guest-02", "guest-03"]
    );

    // Connect all 4 nodes to the embedded controller WS signaling plane.
    let (h_ctrl, _h_ws) = run_controller_client(Arc::clone(&host));
    let mut g_ctrls = Vec::new();
    for g in &guests {
        let (gc, _gw) = run_controller_client(Arc::clone(g));
        g_ctrls.push(gc);
    }

    // Concurrent 512 KiB upload + download SHA-256 verification from all 3 Guests!
    let mut transfer_tasks = Vec::new();
    for (idx, g) in guests.iter().enumerate() {
        let g = Arc::clone(g);
        let host_root = host_root.clone();
        let guest_dir = guest_dir.clone();
        transfer_tasks.push(tokio::spawn(async move {
            let mut payload = vec![0u8; 512 * 1024];
            rand::thread_rng().fill_bytes(&mut payload);
            let expected_sha = hex::encode(Sha256::digest(&payload));

            let local_src = guest_dir.join(format!("upload-g{}.bin", idx + 1));
            let local_dst = guest_dir.join(format!("download-g{}.bin", idx + 1));
            let remote_path = host_root
                .join(format!("from-guest-{}.bin", idx + 1))
                .to_string_lossy()
                .to_string();
            tokio::fs::write(&local_src, &payload)
                .await
                .expect("write local src");

            let mut rpc = g.open_rpc_client("host-01").await.expect("open rpc");
            let up_sha = rpc
                .upload_file(&local_src, &remote_path, None)
                .await
                .expect("upload 512 KiB");
            assert_eq!(up_sha, expected_sha);

            let down_sha = rpc
                .download_file(&remote_path, &local_dst, None)
                .await
                .expect("download 512 KiB");
            assert_eq!(down_sha, expected_sha);

            let downloaded = tokio::fs::read(&local_dst).await.expect("read downloaded");
            assert_eq!(downloaded, payload);

            // Power dry-run verification (Reboot, Shutdown, Cancel).
            for (action, delay) in [
                (PowerActionKind::Reboot, 30),
                (PowerActionKind::Shutdown, 60),
                (PowerActionKind::Cancel, 0),
            ] {
                let res = rpc
                    .power_action(action, delay, "confirm-ci")
                    .await
                    .expect("power dry-run");
                assert!(res.accepted);
                assert!(res.dry_run);
                let expected_cmd = format_power_command(cfg!(windows), action, delay).join(" ");
                assert_eq!(res.executed_command, expected_cmd);
            }

            rpc.close().await;
        }));
    }

    for t in transfer_tasks {
        t.await.expect("concurrent guest task succeeded");
    }

    // Verify TCP port forwarding works concurrently across the tunnel.
    let (echo_addr, echo_task) = spawn_tcp_echo_server().await;
    let guest_listen = pick_free_tcp_addr().await;
    let net_cfg = NetworkConfig {
        mode: NetworkMode::PortForward,
        port_mappings: vec![PortMappingRule {
            id: "echo-rule".to_string(),
            name: "Echo".to_string(),
            preset: None,
            source_device_id: "guest-01".to_string(),
            target_device_id: "host-01".to_string(),
            proto: MappingProto::Tcp,
            listen_addr: guest_listen.clone(),
            target_addr: echo_addr.to_string(),
            enabled: true,
        }],
        ..NetworkConfig::default()
    };
    host.apply_network_config(net_cfg.clone())
        .await
        .expect("host apply net cfg");
    guests[0]
        .apply_network_config(net_cfg)
        .await
        .expect("guest apply net cfg");
    assert!(!host.tun_active().await);
    assert!(!guests[0].tun_active().await);

    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut tcp = tokio::net::TcpStream::connect(&guest_listen)
        .await
        .expect("connect forwarded tcp");
    let msg = b"hello-many-to-one-p2p-tunnel";
    tcp.write_all(msg).await.expect("write echo");
    let mut echo_buf = vec![0u8; msg.len()];
    tcp.read_exact(&mut echo_buf).await.expect("read echo");
    assert_eq!(&echo_buf, msg);
    drop(tcp);
    echo_task.abort();

    // Verify all 3 links are reported live to p2p-controller's /api/v1/links.
    let http = reqwest::Client::new();
    let mut saw_all_three = false;
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let resp = http
            .get(format!("{ctrl_url}/api/v1/links"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .await;
        if let Ok(r) = resp {
            if let Ok(links) = r.json::<Vec<LinkStatus>>().await {
                let from_host: Vec<&str> = links
                    .iter()
                    .filter(|l| l.from_device_id == "host-01" && l.state == "connected")
                    .map(|l| l.to_device_id.as_str())
                    .collect();
                if from_host.contains(&"guest-01")
                    && from_host.contains(&"guest-02")
                    && from_host.contains(&"guest-03")
                {
                    saw_all_three = true;
                    break;
                }
            }
        }
    }
    assert!(
        saw_all_three,
        "expected controller /api/v1/links to report all 3 connected guests"
    );

    h_ctrl.shutdown();
    for gc in g_ctrls {
        gc.shutdown();
    }
    for g in &guests {
        g.shutdown().await;
    }
    host.shutdown().await;
    controller.shutdown().await;
    let _ = std::fs::remove_dir_all(&host_root);
    let _ = std::fs::remove_dir_all(&guest_dir);
}

#[tokio::test]
async fn controller_disconnect_keeps_direct_tunnel_alive() {
    let controller = ControllerHandle::spawn_ephemeral(None)
        .await
        .expect("spawn controller");
    let ctrl_url = controller.url();
    let token = controller.master_token.clone();

    let host = Arc::new(
        SessionManager::new(make_config(&ctrl_url, &token, "host-dc", Vec::new(), true))
            .expect("host"),
    );
    let guest = Arc::new(
        SessionManager::new(make_config(&ctrl_url, &token, "guest-dc", Vec::new(), true))
            .expect("guest"),
    );

    establish_direct_udp_pair(&host, "guest-dc", &guest, "host-dc").await;

    let (h_ctrl, _h_ws) = run_controller_client(Arc::clone(&host));
    let (g_ctrl, _g_ws) = run_controller_client(Arc::clone(&guest));

    // Wait until both agents have connected to the controller WS.
    for _ in 0..20 {
        if h_ctrl.is_connected() && g_ctrl.is_connected() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(h_ctrl.is_connected());
    assert!(g_ctrl.is_connected());

    // Shut down the controller completely!
    controller.shutdown().await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    // Direct encrypted P2P tunnel RPC MUST continue working seamlessly.
    let mut rpc = guest
        .open_rpc_client("host-dc")
        .await
        .expect("open rpc after controller shutdown");
    let roots = rpc
        .list_roots()
        .await
        .expect("list_roots after controller shutdown");
    assert!(!roots.is_empty());

    let res = rpc
        .power_action(PowerActionKind::Reboot, 15, "confirm-offline-ctrl")
        .await
        .expect("power dry-run after controller shutdown");
    assert!(res.accepted);
    assert!(res.dry_run);
    rpc.close().await;

    h_ctrl.shutdown();
    g_ctrl.shutdown();
    guest.shutdown().await;
    host.shutdown().await;
}

#[tokio::test]
async fn controller_driven_auto_connect_and_rpc() {
    let controller = ControllerHandle::spawn_ephemeral(None)
        .await
        .expect("spawn controller");
    let ctrl_url = controller.url();
    let token = controller.master_token.clone();

    let agent_b_root = make_temp_dir("auto-b-root");
    let agent_a = Arc::new(
        SessionManager::new(make_config(&ctrl_url, &token, "agent-a", Vec::new(), true))
            .expect("agent-a"),
    );
    let agent_b = Arc::new(
        SessionManager::new(make_config(
            &ctrl_url,
            &token,
            "agent-b",
            vec![agent_b_root.clone()],
            true,
        ))
        .expect("agent-b"),
    );

    // Connect both agents ONLY via controller WS signaling (no --direct-peer!).
    let (a_ctrl, _a_ws) = run_controller_client(Arc::clone(&agent_a));
    let (b_ctrl, _b_ws) = run_controller_client(Arc::clone(&agent_b));

    let http = reqwest::Client::new();
    let mut both_registered = false;
    for _ in 0..50 {
        if a_ctrl.is_connected() && b_ctrl.is_connected() {
            if let Ok(resp) = http
                .get(format!("{ctrl_url}/api/v1/devices"))
                .header("Authorization", format!("Bearer {token}"))
                .send()
                .await
            {
                if let Ok(devices) = resp.json::<Vec<DeviceInfo>>().await {
                    let online_a = devices.iter().any(|d| d.device_id == "agent-a" && d.online);
                    let online_b = devices.iter().any(|d| d.device_id == "agent-b" && d.online);
                    if online_a && online_b {
                        both_registered = true;
                        break;
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        both_registered,
        "expected both agent-a and agent-b to register online on controller"
    );

    let (echo_addr, echo_task) = spawn_tcp_echo_server().await;
    let a_listen = pick_free_tcp_addr().await;

    let net_cfg = NetworkConfig {
        mode: NetworkMode::PortForward,
        members: vec![
            MemberConfig {
                device_id: "agent-a".to_string(),
                name: "Agent A".to_string(),
                virtual_ip: None,
                shared_routes: Vec::new(),
                role_hint: None,
            },
            MemberConfig {
                device_id: "agent-b".to_string(),
                name: "Agent B".to_string(),
                virtual_ip: None,
                shared_routes: Vec::new(),
                role_hint: None,
            },
        ],
        port_mappings: vec![PortMappingRule {
            id: "auto-echo".to_string(),
            name: "Auto Echo".to_string(),
            preset: None,
            source_device_id: "agent-a".to_string(),
            target_device_id: "agent-b".to_string(),
            proto: MappingProto::Tcp,
            listen_addr: a_listen.clone(),
            target_addr: echo_addr.to_string(),
            enabled: true,
        }],
        ..NetworkConfig::default()
    };

    let put_resp = http
        .put(format!("{ctrl_url}/api/v1/network"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&net_cfg)
        .send()
        .await
        .expect("PUT /api/v1/network");
    assert!(
        put_resp.status().is_success(),
        "PUT /api/v1/network failed: {}",
        put_resp.status()
    );

    // Wait up to 10s for automatic PunchOffer/PunchAnswer -> direct encrypted tunnel.
    let mut connected = false;
    for _ in 0..100 {
        let a_peers = agent_a.connected_peers().await;
        let b_peers = agent_b.connected_peers().await;
        if a_peers.iter().any(|p| p == "agent-b") && b_peers.iter().any(|p| p == "agent-a") {
            connected = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        connected,
        "expected agent-a and agent-b to auto-connect via controller signaling"
    );

    // Verify TCP echo through the hot-reloaded port mapping succeeds end-to-end.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut tcp = tokio::net::TcpStream::connect(&a_listen)
        .await
        .expect("connect auto-forwarded tcp");
    let payload = b"zero-config-controller-auto-punch-echo";
    tcp.write_all(payload).await.expect("write echo");
    let mut reply = vec![0u8; payload.len()];
    tcp.read_exact(&mut reply).await.expect("read echo");
    assert_eq!(&reply, payload);
    drop(tcp);
    echo_task.abort();

    // Verify encrypted RPC (list_roots + power dry-run) works over the auto-connected tunnel.
    let mut rpc = agent_a
        .open_rpc_client("agent-b")
        .await
        .expect("open rpc agent-a -> agent-b");
    let roots = rpc.list_roots().await.expect("list_roots");
    assert!(!roots.is_empty());

    let res = rpc
        .power_action(PowerActionKind::Reboot, 5, "ok")
        .await
        .expect("power_action dry-run");
    assert!(res.accepted);
    assert!(res.dry_run);
    rpc.close().await;

    a_ctrl.shutdown();
    b_ctrl.shutdown();
    agent_a.shutdown().await;
    agent_b.shutdown().await;
    controller.shutdown().await;
    let _ = std::fs::remove_dir_all(&agent_b_root);
}

#[tokio::test]
async fn local_api_self_device_streaming_upload_disposition_status_and_cors() {
    use p2p_agent::{build_local_api_router, LocalApiState};

    let root = make_temp_dir("local-api-self");
    let ctrl_origin = "https://panel.example.test:8443";
    let mgr = Arc::new(
        SessionManager::new(make_config(
            ctrl_origin,
            "tok-local-test",
            "self-node-01",
            vec![root.clone()],
            true,
        ))
        .expect("session manager"),
    );

    let router = build_local_api_router(LocalApiState {
        manager: Arc::clone(&mgr),
        controller: None,
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind api");
    let addr = listener.local_addr().expect("api addr");
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let base = format!("http://{addr}");
    let client = reqwest::Client::new();

    // 1. Self-device GET /local-api/fs/roots?peer=<self> returns 200 with roots.
    let roots_resp = client
        .get(format!("{base}/local-api/fs/roots?peer=self-node-01"))
        .send()
        .await
        .expect("roots request");
    assert_eq!(roots_resp.status(), reqwest::StatusCode::OK);
    let roots_json: serde_json::Value = roots_resp.json().await.expect("roots json");
    assert_eq!(roots_json["ok"], true);
    let roots_arr = roots_json["roots"].as_array().expect("roots array");
    assert_eq!(roots_arr.len(), 1);

    // 2. Raw binary 3 MiB upload (> old 2 MiB Axum limit) succeeds & downloads back with SHA-256 + RFC 5987 Content-Disposition.
    let payload: Vec<u8> = (0..(3 * 1024 * 1024))
        .map(|i| ((i * 31) % 251) as u8)
        .collect();
    let expected_sha = hex::encode(Sha256::digest(&payload));
    let remote_file = root.join("测试 file.bin");

    let up_resp = client
        .post(format!("{base}/local-api/fs/upload"))
        .query(&[
            ("peer", "self-node-01"),
            ("path", remote_file.to_str().unwrap()),
        ])
        .header("content-type", "application/octet-stream")
        .body(payload.clone())
        .send()
        .await
        .expect("3 MiB upload");
    assert_eq!(up_resp.status(), reqwest::StatusCode::OK);
    let up_json: serde_json::Value = up_resp.json().await.expect("upload json");
    assert_eq!(up_json["ok"], true);
    assert_eq!(up_json["bytes_written"], 3 * 1024 * 1024);
    assert_eq!(up_json["sha256"], expected_sha);

    let dl_resp = client
        .get(format!("{base}/local-api/fs/download"))
        .query(&[
            ("peer", "self-node-01"),
            ("path", remote_file.to_str().unwrap()),
        ])
        .send()
        .await
        .expect("download");
    assert_eq!(dl_resp.status(), reqwest::StatusCode::OK);
    let got_sha = dl_resp
        .headers()
        .get("x-content-sha256")
        .and_then(|v| v.to_str().ok())
        .expect("x-content-sha256 header")
        .to_string();
    assert_eq!(got_sha, expected_sha);
    let disposition = dl_resp
        .headers()
        .get("content-disposition")
        .and_then(|v| v.to_str().ok())
        .expect("content-disposition header")
        .to_string();
    assert!(
        disposition.starts_with("attachment; filename=")
            && disposition.contains("filename*=UTF-8''%E6%B5%8B%E8%AF%95%20file.bin"),
        "unexpected Content-Disposition: {disposition}"
    );
    let dl_bytes = dl_resp.bytes().await.expect("download bytes");
    assert_eq!(dl_bytes.as_ref(), payload.as_slice());

    // 3. POST /local-api/power with empty confirm_token returns 400.
    let pwr_resp = client
        .post(format!("{base}/local-api/power"))
        .json(&serde_json::json!({
            "peer": "self-node-01",
            "action": "reboot",
            "delay_secs": 10,
            "confirm_token": "   "
        }))
        .send()
        .await
        .expect("power request");
    assert_eq!(pwr_resp.status(), reqwest::StatusCode::BAD_REQUEST);

    // 4. POST /local-api/reconnect without active controller returns 503.
    let rec_resp = client
        .post(format!("{base}/local-api/reconnect"))
        .send()
        .await
        .expect("reconnect request");
    assert_eq!(rec_resp.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);

    // 5. CORS preflight allows configured controller origin and loopback, rejects evil.example.
    let allowed_ctrl = client
        .request(reqwest::Method::OPTIONS, format!("{base}/local-api/status"))
        .header("Origin", ctrl_origin)
        .header("Access-Control-Request-Method", "GET")
        .send()
        .await
        .expect("cors allowed controller");
    assert_eq!(
        allowed_ctrl
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some(ctrl_origin)
    );

    let allowed_loopback = client
        .request(reqwest::Method::OPTIONS, format!("{base}/local-api/status"))
        .header("Origin", "http://127.0.0.1:5173")
        .header("Access-Control-Request-Method", "GET")
        .send()
        .await
        .expect("cors allowed loopback");
    assert_eq!(
        allowed_loopback
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("http://127.0.0.1:5173")
    );

    let denied_evil = client
        .request(reqwest::Method::OPTIONS, format!("{base}/local-api/status"))
        .header("Origin", "https://evil.example")
        .header("Access-Control-Request-Method", "GET")
        .send()
        .await
        .expect("cors denied evil");
    assert!(
        denied_evil
            .headers()
            .get("access-control-allow-origin")
            .is_none(),
        "evil.example must not receive access-control-allow-origin"
    );

    // 6. Rule index stability across reordering.
    let rule_a = PortMappingRule {
        id: "rule-alpha".to_string(),
        name: "A".to_string(),
        preset: None,
        source_device_id: "g".to_string(),
        target_device_id: "h".to_string(),
        proto: MappingProto::Tcp,
        listen_addr: "127.0.0.1:1001".to_string(),
        target_addr: "127.0.0.1:2001".to_string(),
        enabled: true,
    };
    let rule_b = PortMappingRule {
        id: "rule-beta".to_string(),
        name: "B".to_string(),
        preset: None,
        source_device_id: "g".to_string(),
        target_device_id: "h".to_string(),
        proto: MappingProto::Tcp,
        listen_addr: "127.0.0.1:1002".to_string(),
        target_addr: "127.0.0.1:2002".to_string(),
        enabled: true,
    };
    let map1 = p2p_agent::session_manager::assign_rule_indices(&[rule_a.clone(), rule_b.clone()]);
    let map2 = p2p_agent::session_manager::assign_rule_indices(&[rule_b, rule_a]);
    assert_eq!(map1, map2);
    assert_ne!(map1["rule-alpha"], map1["rule-beta"]);

    server.abort();
    mgr.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);
}
