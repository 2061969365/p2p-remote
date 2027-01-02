use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use p2p_agent::{run_controller_client, AgentConfig, SessionManager};
use p2p_controller::ControllerHandle;
use p2p_proto::{
    AgentToController, DeviceInfo, LinkPathKind, LinkStatus, MappingProto, MemberConfig,
    NetworkConfig, NetworkMode, PortMappingRule, PowerActionKind,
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
        fallback_controller_urls: Vec::new(),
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
        disable_ipv6_discovery: false,
        os_override: None,
        self_update_enabled: true,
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
        master_token: String::new(),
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

    // 2. Raw binary 3 MiB upload (> old 2 MiB Axum limit) succeeds & streams back with exact SHA-256 + Range/Download headers.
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
    assert_eq!(
        dl_resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok()),
        Some("3145728")
    );
    assert_eq!(
        dl_resp
            .headers()
            .get("accept-ranges")
            .and_then(|v| v.to_str().ok()),
        Some("bytes")
    );
    assert!(
        dl_resp.headers().get("etag").is_some(),
        "expected ETag header on download"
    );
    assert!(
        dl_resp.headers().get("x-content-sha256").is_none(),
        "3 MiB streaming download must not buffer full file for x-content-sha256"
    );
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
    assert_eq!(hex::encode(Sha256::digest(&dl_bytes)), expected_sha);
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

#[tokio::test]
async fn local_api_range_head_streaming_small_sha_and_shortcuts() {
    use p2p_agent::{build_local_api_router, LocalApiState};

    let root = make_temp_dir("local-api-range");
    let mgr = Arc::new(
        SessionManager::new(make_config(
            "http://127.0.0.1:9000",
            "tok-range-test",
            "range-node-01",
            vec![root.clone()],
            true,
        ))
        .expect("session manager"),
    );

    let router = build_local_api_router(LocalApiState {
        manager: Arc::clone(&mgr),
        controller: None,
        master_token: String::new(),
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind api");
    let addr = listener.local_addr().expect("api addr");
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let base = format!("http://{addr}");
    let client = reqwest::Client::new();

    // Prepare 3 MiB file and 128 KiB file and 0-byte file.
    let big_payload: Vec<u8> = (0..(3 * 1024 * 1024))
        .map(|i| ((i * 17 + 3) % 253) as u8)
        .collect();
    let big_sha = hex::encode(Sha256::digest(&big_payload));
    let big_file = root.join("movie.bin");
    tokio::fs::write(&big_file, &big_payload)
        .await
        .expect("write 3 MiB file");

    let small_payload: Vec<u8> = (0..(128 * 1024))
        .map(|i| ((i * 13 + 7) % 251) as u8)
        .collect();
    let small_sha = hex::encode(Sha256::digest(&small_payload));
    let small_file = root.join("small.bin");
    tokio::fs::write(&small_file, &small_payload)
        .await
        .expect("write small file");

    let empty_file = root.join("empty.bin");
    tokio::fs::write(&empty_file, b"")
        .await
        .expect("write empty file");

    // 1. HEAD /local-api/fs/download returns 200 with required headers and empty body.
    let head_resp = client
        .head(format!("{base}/local-api/fs/download"))
        .query(&[
            ("peer", "range-node-01"),
            ("path", big_file.to_str().unwrap()),
        ])
        .send()
        .await
        .expect("HEAD download");
    assert_eq!(head_resp.status(), reqwest::StatusCode::OK);
    assert_eq!(
        head_resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok()),
        Some("3145728")
    );
    assert_eq!(
        head_resp
            .headers()
            .get("accept-ranges")
            .and_then(|v| v.to_str().ok()),
        Some("bytes")
    );
    let head_etag = head_resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .expect("HEAD ETag")
        .to_string();
    assert!(head_etag.starts_with("\"3145728-"));
    let head_disp = head_resp
        .headers()
        .get("content-disposition")
        .and_then(|v| v.to_str().ok())
        .expect("HEAD Content-Disposition");
    assert!(head_disp.contains("movie.bin"));
    assert!(head_resp.bytes().await.expect("HEAD body").is_empty());

    // 2. Range: bytes=0-65535 and bytes=65536-131071 return 206 with exact slices.
    let r1 = client
        .get(format!("{base}/local-api/fs/download"))
        .query(&[
            ("peer", "range-node-01"),
            ("path", big_file.to_str().unwrap()),
        ])
        .header("Range", "bytes=0-65535")
        .send()
        .await
        .expect("range 1");
    assert_eq!(r1.status(), reqwest::StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        r1.headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some("bytes 0-65535/3145728")
    );
    assert_eq!(
        r1.headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok()),
        Some("65536")
    );
    assert_eq!(
        r1.headers().get("etag").and_then(|v| v.to_str().ok()),
        Some(head_etag.as_str())
    );
    assert_eq!(
        r1.bytes().await.expect("range 1 bytes").as_ref(),
        &big_payload[0..65536]
    );

    let r2 = client
        .get(format!("{base}/local-api/fs/download"))
        .query(&[
            ("peer", "range-node-01"),
            ("path", big_file.to_str().unwrap()),
        ])
        .header("Range", "bytes=65536-131071")
        .send()
        .await
        .expect("range 2");
    assert_eq!(r2.status(), reqwest::StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        r2.headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some("bytes 65536-131071/3145728")
    );
    assert_eq!(
        r2.bytes().await.expect("range 2 bytes").as_ref(),
        &big_payload[65536..131072]
    );

    // 3. Suffix range bytes=-128 returns last 128 bytes.
    let rs = client
        .get(format!("{base}/local-api/fs/download"))
        .query(&[
            ("peer", "range-node-01"),
            ("path", big_file.to_str().unwrap()),
        ])
        .header("Range", "bytes=-128")
        .send()
        .await
        .expect("suffix range");
    assert_eq!(rs.status(), reqwest::StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        rs.headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some("bytes 3145600-3145727/3145728")
    );
    assert_eq!(
        rs.bytes().await.expect("suffix range bytes").as_ref(),
        &big_payload[big_payload.len() - 128..]
    );

    // 4. Out-of-bounds range returns 416 with Content-Range: bytes */<size>.
    let roob = client
        .get(format!("{base}/local-api/fs/download"))
        .query(&[
            ("peer", "range-node-01"),
            ("path", big_file.to_str().unwrap()),
        ])
        .header("Range", "bytes=9999999-10000000")
        .send()
        .await
        .expect("oob range");
    assert_eq!(roob.status(), reqwest::StatusCode::RANGE_NOT_SATISFIABLE);
    assert_eq!(
        roob.headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some("bytes */3145728")
    );

    // 5. Empty file: non-Range -> 200 Content-Length: 0; Range -> 416 bytes */0.
    let empty_ok = client
        .get(format!("{base}/local-api/fs/download"))
        .query(&[
            ("peer", "range-node-01"),
            ("path", empty_file.to_str().unwrap()),
        ])
        .send()
        .await
        .expect("empty download");
    assert_eq!(empty_ok.status(), reqwest::StatusCode::OK);
    assert_eq!(
        empty_ok
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok()),
        Some("0")
    );
    assert!(empty_ok.bytes().await.expect("empty body").is_empty());

    let empty_416 = client
        .get(format!("{base}/local-api/fs/download"))
        .query(&[
            ("peer", "range-node-01"),
            ("path", empty_file.to_str().unwrap()),
        ])
        .header("Range", "bytes=0-0")
        .send()
        .await
        .expect("empty range");
    assert_eq!(
        empty_416.status(),
        reqwest::StatusCode::RANGE_NOT_SATISFIABLE
    );
    assert_eq!(
        empty_416
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some("bytes */0")
    );

    // 6. Full streaming download of 3 MiB file returns exact Content-Length, Accept-Ranges, SHA-256.
    let full = client
        .get(format!("{base}/local-api/fs/download"))
        .query(&[
            ("peer", "range-node-01"),
            ("path", big_file.to_str().unwrap()),
        ])
        .send()
        .await
        .expect("full 3 MiB stream");
    assert_eq!(full.status(), reqwest::StatusCode::OK);
    assert_eq!(
        full.headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok()),
        Some("3145728")
    );
    assert_eq!(
        full.headers()
            .get("accept-ranges")
            .and_then(|v| v.to_str().ok()),
        Some("bytes")
    );
    let full_bytes = full.bytes().await.expect("full bytes");
    assert_eq!(hex::encode(Sha256::digest(&full_bytes)), big_sha);

    // 7. Small non-Range download (<= 2 MiB) still includes x-content-sha256.
    let small_resp = client
        .get(format!("{base}/local-api/fs/download"))
        .query(&[
            ("peer", "range-node-01"),
            ("path", small_file.to_str().unwrap()),
        ])
        .send()
        .await
        .expect("small download");
    assert_eq!(small_resp.status(), reqwest::StatusCode::OK);
    assert_eq!(
        small_resp
            .headers()
            .get("x-content-sha256")
            .and_then(|v| v.to_str().ok()),
        Some(small_sha.as_str())
    );
    assert_eq!(
        small_resp
            .headers()
            .get("accept-ranges")
            .and_then(|v| v.to_str().ok()),
        Some("bytes")
    );
    assert_eq!(
        small_resp.bytes().await.expect("small bytes").as_ref(),
        small_payload.as_slice()
    );

    // 8. Directory download returns 400.
    let dir_resp = client
        .get(format!("{base}/local-api/fs/download"))
        .query(&[("peer", "range-node-01"), ("path", root.to_str().unwrap())])
        .send()
        .await
        .expect("dir download");
    assert_eq!(dir_resp.status(), reqwest::StatusCode::BAD_REQUEST);

    // 9. GET /local-api/fs/shortcuts?peer=<self> returns 200 with ok: true, roots, shortcuts.
    let sc_resp = client
        .get(format!("{base}/local-api/fs/shortcuts?peer=range-node-01"))
        .send()
        .await
        .expect("shortcuts request");
    assert_eq!(sc_resp.status(), reqwest::StatusCode::OK);
    let sc_json: serde_json::Value = sc_resp.json().await.expect("shortcuts json");
    assert_eq!(sc_json["ok"], true);
    assert!(sc_json["roots"].is_array());
    assert!(sc_json["shortcuts"].is_array());

    // 10. CORS exposes download/Range headers.
    let cors_resp = client
        .request(
            reqwest::Method::OPTIONS,
            format!("{base}/local-api/fs/download"),
        )
        .header("Origin", "http://127.0.0.1:5173")
        .header("Access-Control-Request-Method", "GET")
        .send()
        .await
        .expect("cors options");
    assert_eq!(cors_resp.status(), reqwest::StatusCode::OK);
    let get_resp = client
        .get(format!("{base}/local-api/fs/download"))
        .header("Origin", "http://127.0.0.1:5173")
        .query(&[
            ("peer", "range-node-01"),
            ("path", small_file.to_str().unwrap()),
        ])
        .send()
        .await
        .expect("cors get");
    let expose = get_resp
        .headers()
        .get("access-control-expose-headers")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    for expected in [
        "content-length",
        "content-range",
        "accept-ranges",
        "content-disposition",
        "etag",
        "x-content-sha256",
    ] {
        assert!(
            expose.contains(expected),
            "missing '{expected}' in access-control-expose-headers: {expose}"
        );
    }

    server.abort();
    mgr.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn controller_opt_in_file_proxy_range_upload_download_and_power_block() {
    let controller = ControllerHandle::spawn_ephemeral(None)
        .await
        .expect("spawn controller");
    let ctrl_url = controller.url();
    let token = controller.master_token.clone();

    let agent_root = make_temp_dir("proxy-fs-agent-a");
    let agent = Arc::new(
        SessionManager::new(make_config(
            &ctrl_url,
            &token,
            "agent-a",
            vec![agent_root.clone()],
            true,
        ))
        .expect("agent-a manager"),
    );
    let (a_ctrl, _a_ws) = run_controller_client(Arc::clone(&agent));

    let http = reqwest::Client::new();
    let mut registered = false;
    for _ in 0..50 {
        if a_ctrl.is_connected() {
            if let Ok(resp) = http
                .get(format!("{ctrl_url}/api/v1/devices"))
                .header("Authorization", format!("Bearer {token}"))
                .send()
                .await
            {
                if let Ok(devices) = resp.json::<Vec<DeviceInfo>>().await {
                    if devices.iter().any(|d| d.device_id == "agent-a" && d.online) {
                        registered = true;
                        break;
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(registered, "expected agent-a to register online");

    // 1. Unauthenticated request returns 401.
    let unauth_resp = http
        .get(format!("{ctrl_url}/api/v1/proxy-fs/roots?device=agent-a"))
        .send()
        .await
        .expect("unauth proxy-fs roots");
    assert_eq!(unauth_resp.status(), reqwest::StatusCode::UNAUTHORIZED);

    // 2. Default allow_file_proxy=false returns 403 file_proxy_disabled.
    let disabled_resp = http
        .get(format!("{ctrl_url}/api/v1/proxy-fs/roots?device=agent-a"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
        .expect("disabled proxy-fs roots");
    assert_eq!(disabled_resp.status(), reqwest::StatusCode::FORBIDDEN);
    let disabled_json: serde_json::Value = disabled_resp.json().await.expect("disabled json");
    assert_eq!(disabled_json["ok"], false);
    assert_eq!(disabled_json["error"], "file_proxy_disabled");

    // 3. Zero-relay invariant remains enforced: allow_relay=true is rejected.
    let relay_cfg = NetworkConfig {
        allow_relay: true,
        allow_file_proxy: true,
        ..NetworkConfig::default()
    };
    let relay_resp = http
        .put(format!("{ctrl_url}/api/v1/network"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&relay_cfg)
        .send()
        .await
        .expect("PUT allow_relay=true");
    assert_eq!(relay_resp.status(), reqwest::StatusCode::BAD_REQUEST);

    // 4. Enable opt-in allow_file_proxy=true while keeping allow_relay=false.
    let enabled_cfg = NetworkConfig {
        allow_relay: false,
        allow_file_proxy: true,
        ..NetworkConfig::default()
    };
    let put_resp = http
        .put(format!("{ctrl_url}/api/v1/network"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&enabled_cfg)
        .send()
        .await
        .expect("PUT allow_file_proxy=true");
    assert_eq!(put_resp.status(), reqwest::StatusCode::OK);

    // Wait briefly for ConfigPush to reach agent-a (in-order WS delivery also guarantees ordering).
    for _ in 0..30 {
        if agent.network_config().await.allow_file_proxy {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(agent.network_config().await.allow_file_proxy);
    assert!(!agent.network_config().await.allow_relay);

    // 5. Controller strictly blocks RpcOp::PowerAction over file proxy.
    let pwr_err = controller
        .state
        .send_file_proxy_request(
            "agent-a",
            p2p_proto::RpcOp::PowerAction {
                action: PowerActionKind::Reboot,
                delay_secs: 10,
                confirm_token: "ok".to_string(),
            },
            Duration::from_secs(5),
        )
        .await;
    assert!(matches!(
        pwr_err,
        Err(p2p_controller::ProxyError::PowerActionForbidden)
    ));

    // 6. roots, shortcuts, list work.
    let roots_resp = http
        .get(format!("{ctrl_url}/api/v1/proxy-fs/roots?device=agent-a"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
        .expect("roots");
    assert_eq!(roots_resp.status(), reqwest::StatusCode::OK);
    let roots_json: serde_json::Value = roots_resp.json().await.expect("roots json");
    assert_eq!(roots_json["ok"], true);
    assert_eq!(
        roots_json["roots"].as_array().expect("roots array").len(),
        1
    );

    let sc_resp = http
        .get(format!(
            "{ctrl_url}/api/v1/proxy-fs/shortcuts?device=agent-a"
        ))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
        .expect("shortcuts");
    assert_eq!(sc_resp.status(), reqwest::StatusCode::OK);
    let sc_json: serde_json::Value = sc_resp.json().await.expect("shortcuts json");
    assert_eq!(sc_json["ok"], true);
    assert!(sc_json["roots"].is_array());
    assert!(sc_json["shortcuts"].is_array());

    // 7. POST upload (256 KiB raw binary) with SHA-256 verification.
    let mut payload = vec![0u8; 256 * 1024];
    rand::thread_rng().fill_bytes(&mut payload);
    let expected_sha = hex::encode(Sha256::digest(&payload));
    let remote_file = agent_root.join("proxy-测试.bin");
    let remote_path = remote_file.to_str().expect("utf8 path");

    let up_resp = http
        .post(format!("{ctrl_url}/api/v1/proxy-fs/upload"))
        .header("Authorization", format!("Bearer {token}"))
        .header("content-type", "application/octet-stream")
        .query(&[("device", "agent-a"), ("path", remote_path)])
        .body(payload.clone())
        .send()
        .await
        .expect("upload 256 KiB");
    assert_eq!(up_resp.status(), reqwest::StatusCode::OK);
    let up_json: serde_json::Value = up_resp.json().await.expect("upload json");
    assert_eq!(up_json["ok"], true);
    assert_eq!(up_json["bytes_written"], 256 * 1024);
    assert_eq!(up_json["sha256"], expected_sha);

    let list_resp = http
        .get(format!("{ctrl_url}/api/v1/proxy-fs/list"))
        .header("Authorization", format!("Bearer {token}"))
        .query(&[
            ("device", "agent-a"),
            ("path", agent_root.to_str().unwrap()),
        ])
        .send()
        .await
        .expect("list");
    assert_eq!(list_resp.status(), reqwest::StatusCode::OK);
    let list_json: serde_json::Value = list_resp.json().await.expect("list json");
    assert_eq!(list_json["ok"], true);
    assert!(list_json["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .any(|e| e["name"] == "proxy-测试.bin"));

    // 8. HEAD download returns 200 with Accept-Ranges, Content-Length, ETag, RFC 5987 Content-Disposition.
    let head_resp = http
        .head(format!("{ctrl_url}/api/v1/proxy-fs/download"))
        .header("Authorization", format!("Bearer {token}"))
        .query(&[("device", "agent-a"), ("path", remote_path)])
        .send()
        .await
        .expect("HEAD download");
    assert_eq!(head_resp.status(), reqwest::StatusCode::OK);
    assert_eq!(
        head_resp
            .headers()
            .get("accept-ranges")
            .and_then(|v| v.to_str().ok()),
        Some("bytes")
    );
    assert_eq!(
        head_resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok()),
        Some("262144")
    );
    assert!(head_resp.headers().get("etag").is_some());
    let disp = head_resp
        .headers()
        .get("content-disposition")
        .and_then(|v| v.to_str().ok())
        .expect("content-disposition");
    assert!(
        disp.starts_with("attachment; filename=")
            && disp.contains("filename*=UTF-8''proxy-%E6%B5%8B%E8%AF%95.bin"),
        "unexpected Content-Disposition: {disp}"
    );
    assert!(head_resp.bytes().await.expect("head body").is_empty());

    // 9. GET download with Range: bytes=0-65535 returns 206 Partial Content and exact slice.
    let range_resp = http
        .get(format!("{ctrl_url}/api/v1/proxy-fs/download"))
        .header("Authorization", format!("Bearer {token}"))
        .header("Range", "bytes=0-65535")
        .query(&[("device", "agent-a"), ("path", remote_path)])
        .send()
        .await
        .expect("range download");
    assert_eq!(range_resp.status(), reqwest::StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        range_resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some("bytes 0-65535/262144")
    );
    assert_eq!(
        range_resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok()),
        Some("65536")
    );
    assert_eq!(
        range_resp.bytes().await.expect("range bytes").as_ref(),
        &payload[0..65536]
    );

    // Out-of-bounds range returns 416.
    let oob_resp = http
        .get(format!("{ctrl_url}/api/v1/proxy-fs/download"))
        .header("Authorization", format!("Bearer {token}"))
        .header("Range", "bytes=999999-1000000")
        .query(&[("device", "agent-a"), ("path", remote_path)])
        .send()
        .await
        .expect("oob range");
    assert_eq!(
        oob_resp.status(),
        reqwest::StatusCode::RANGE_NOT_SATISFIABLE
    );
    assert_eq!(
        oob_resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some("bytes */262144")
    );

    // 10. Full GET download using ?token=<master_token> without Authorization header (IDM / <a download>).
    let full_resp = http
        .get(format!("{ctrl_url}/api/v1/proxy-fs/download"))
        .header("Origin", "http://127.0.0.1:5173")
        .query(&[
            ("device", "agent-a"),
            ("path", remote_path),
            ("token", token.as_str()),
        ])
        .send()
        .await
        .expect("full token download");
    assert_eq!(full_resp.status(), reqwest::StatusCode::OK);
    let expose = full_resp
        .headers()
        .get("access-control-expose-headers")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    for expected in [
        "content-length",
        "content-range",
        "accept-ranges",
        "content-disposition",
        "etag",
    ] {
        assert!(
            expose.contains(expected),
            "missing '{expected}' in access-control-expose-headers: {expose}"
        );
    }
    let full_bytes = full_resp.bytes().await.expect("full bytes");
    assert_eq!(hex::encode(Sha256::digest(&full_bytes)), expected_sha);
    assert_eq!(full_bytes.as_ref(), payload.as_slice());

    // 11. mkdir, rename, delete.
    let sub_dir = agent_root.join("sub");
    let mkdir_resp = http
        .post(format!("{ctrl_url}/api/v1/proxy-fs/mkdir"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "device": "agent-a",
            "path": sub_dir.to_str().unwrap(),
        }))
        .send()
        .await
        .expect("mkdir");
    assert_eq!(mkdir_resp.status(), reqwest::StatusCode::OK);

    let renamed = sub_dir.join("renamed.bin");
    let rename_resp = http
        .post(format!("{ctrl_url}/api/v1/proxy-fs/rename"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "device": "agent-a",
            "from": remote_path,
            "to": renamed.to_str().unwrap(),
        }))
        .send()
        .await
        .expect("rename");
    assert_eq!(rename_resp.status(), reqwest::StatusCode::OK);

    let del_resp = http
        .post(format!("{ctrl_url}/api/v1/proxy-fs/delete"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&serde_json::json!({
            "device": "agent-a",
            "path": renamed.to_str().unwrap(),
            "recursive": false,
        }))
        .send()
        .await
        .expect("delete");
    assert_eq!(del_resp.status(), reqwest::StatusCode::OK);
    assert!(!renamed.exists());

    // Verify agent-side also refuses FileProxyRequest when allow_file_proxy=false.
    let disabled_cfg = NetworkConfig {
        allow_relay: false,
        allow_file_proxy: false,
        ..NetworkConfig::default()
    };
    let _ = http
        .put(format!("{ctrl_url}/api/v1/network"))
        .header("Authorization", format!("Bearer {token}"))
        .json(&disabled_cfg)
        .send()
        .await
        .expect("disable file proxy");
    for _ in 0..30 {
        if !agent.network_config().await.allow_file_proxy {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let agent_refused = controller
        .state
        .send_file_proxy_request(
            "agent-a",
            p2p_proto::RpcOp::ListRoots,
            Duration::from_secs(5),
        )
        .await;
    assert!(
        matches!(agent_refused, Err(p2p_controller::ProxyError::Remote(ref msg)) if msg.contains("disabled")),
        "expected agent to refuse when allow_file_proxy=false, got {agent_refused:?}"
    );

    a_ctrl.shutdown();
    agent.shutdown().await;
    controller.shutdown().await;
    let _ = std::fs::remove_dir_all(&agent_root);
}

#[tokio::test]
async fn dual_stack_offer_falls_back_to_ipv4_for_ipv4_only_peer() {
    let controller = ControllerHandle::spawn_ephemeral(None)
        .await
        .expect("spawn controller");
    let ctrl_url = controller.url();
    let token = controller.master_token.clone();

    let agent_b_root = make_temp_dir("dual-stack-b-root");
    let agent_a = Arc::new(
        SessionManager::new(make_config(&ctrl_url, &token, "agent-a", Vec::new(), true))
            .expect("agent-a"),
    );

    let mut cfg_b = make_config(
        &ctrl_url,
        &token,
        "agent-b",
        vec![agent_b_root.clone()],
        true,
    );
    cfg_b.disable_ipv6_discovery = true;
    let agent_b = Arc::new(SessionManager::new(cfg_b).expect("agent-b"));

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

    // Prepare dual-stack initiator offer carrying a fake non-loopback IPv6 candidate
    // alongside a real loopback IPv4 socket stored in PendingOffer { v6: None, v4: Some(...) }.
    let v4_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.expect("bind v4"));
    let v4_addr = v4_sock.local_addr().expect("v4 local addr");
    let session_id = "dual-stack-fallback-01".to_string();

    agent_a
        .insert_pending_offer_for_test(session_id.clone(), None, Some(Arc::clone(&v4_sock)))
        .await;

    let sent = agent_a
        .send_signaling_for_test(AgentToController::PunchOffer {
            to_device_id: "agent-b".to_string(),
            session_id,
            psk_hint: agent_a.config().psk_hint(),
            candidates: vec![v4_addr.to_string()],
            ipv6_candidates: vec!["[2001:db8::1]:40000".to_string()],
            nat_type: "cone".to_string(),
            port_step: 1,
            force_repunch: false,
        })
        .await;
    assert!(sent, "expected agent-a PunchOffer to be sent");

    // Wait for IPv4-only answer and encrypted DirectIpv4 tunnel establishment on both peers.
    let mut established = None;
    for _ in 0..100 {
        if let (Some(a_entry), Some(b_entry)) = (
            agent_a.get_peer("agent-b").await,
            agent_b.get_peer("agent-a").await,
        ) {
            established = Some((a_entry, b_entry));
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let (a_entry, b_entry) =
        established.expect("expected dual-stack offer to establish IPv4 tunnel");

    assert_eq!(a_entry.path_kind, LinkPathKind::DirectIpv4);
    assert_eq!(b_entry.path_kind, LinkPathKind::DirectIpv4);
    assert_eq!(
        b_entry.peer_endpoint,
        v4_addr.to_string(),
        "expected agent-a to reuse its stored IPv4 PendingOffer socket port"
    );
    assert!(
        Arc::strong_count(&v4_sock) >= 2,
        "expected agent-a transport to retain the exact stored IPv4 PendingOffer Arc<UdpSocket>"
    );

    let mut rpc = agent_a
        .open_rpc_client("agent-b")
        .await
        .expect("open rpc over fallback DirectIpv4 tunnel");
    let roots = rpc.list_roots().await.expect("list_roots over DirectIpv4");
    assert!(!roots.is_empty());
    rpc.close().await;

    a_ctrl.shutdown();
    b_ctrl.shutdown();
    agent_a.shutdown().await;
    agent_b.shutdown().await;
    controller.shutdown().await;
    let _ = std::fs::remove_dir_all(&agent_b_root);
}

#[tokio::test]
async fn local_api_requires_bearer_token_when_configured() {
    use p2p_agent::{build_local_api_router, LocalApiState};

    let root = make_temp_dir("local-api-auth");
    let mgr = Arc::new(
        SessionManager::new(make_config(
            "http://127.0.0.1:9000",
            "unit-test-local-token",
            "auth-node-01",
            vec![root.clone()],
            true,
        ))
        .expect("session manager"),
    );

    let router = build_local_api_router(LocalApiState {
        manager: Arc::clone(&mgr),
        controller: None,
        master_token: "unit-test-local-token".to_string(),
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind api");
    let addr = listener.local_addr().expect("api addr");
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });

    let base = format!("http://{addr}");
    let client = reqwest::Client::new();

    let health = client
        .get(format!("{base}/local-api/health"))
        .send()
        .await
        .expect("health");
    assert_eq!(health.status(), reqwest::StatusCode::OK);

    let missing = client
        .get(format!("{base}/local-api/status"))
        .send()
        .await
        .expect("status missing token");
    assert_eq!(missing.status(), reqwest::StatusCode::UNAUTHORIZED);

    let wrong = client
        .get(format!("{base}/local-api/status"))
        .bearer_auth("wrong-token")
        .send()
        .await
        .expect("status wrong token");
    assert_eq!(wrong.status(), reqwest::StatusCode::UNAUTHORIZED);

    let ok = client
        .get(format!("{base}/local-api/status"))
        .bearer_auth("unit-test-local-token")
        .send()
        .await
        .expect("status valid token");
    assert_eq!(ok.status(), reqwest::StatusCode::OK);

    server.abort();
    mgr.shutdown().await;
    let _ = std::fs::remove_dir_all(&root);
}
