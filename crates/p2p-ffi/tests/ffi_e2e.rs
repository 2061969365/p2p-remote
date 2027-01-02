use std::ffi::{CStr, CString};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::raw::c_char;
use std::path::PathBuf;
use std::ptr;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use p2p_agent::ws_client::run_controller_client;
use p2p_agent::{AgentConfig, SessionManager};
use p2p_controller::ControllerHandle;
use p2p_ffi::{
    p2p_attach_tun_fd, p2p_create, p2p_destroy, p2p_fs_delete, p2p_fs_download, p2p_fs_list,
    p2p_fs_mkdir, p2p_fs_rename, p2p_fs_upload, p2p_power_action, p2p_start, p2p_status_json,
    p2p_stop, p2p_string_free, p2p_version, P2pErrorCode, P2pHandle,
};
use p2p_proto::{
    DeviceInfo, FileEntry, MappingProto, MemberConfig, NetworkConfig, PortMappingRule,
    PowerActionKind, PowerResult, CONTROL_RPC_RULE_IDX,
};
use p2p_rpc::{format_power_command, handle_rpc_stream, FsPolicy, OsPowerExecutor, PowerPolicy};
use p2p_tunnel::{
    decode_psk_base64, generate_psk_base64, IncomingStreamEvent, TunnelConfig, TunnelSession,
    UdpTransport,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};

fn read_and_free(ptr: *mut c_char) -> String {
    assert!(!ptr.is_null(), "expected non-null C string output");
    unsafe {
        let s = CStr::from_ptr(ptr).to_string_lossy().into_owned();
        p2p_string_free(ptr);
        s
    }
}

fn make_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "p2p_ffi_e2e_{label}_{}_{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn ffi_lifecycle_already_started_and_secret_redaction() {
    let version = unsafe { CStr::from_ptr(p2p_version()).to_string_lossy().into_owned() };
    assert!(!version.is_empty());

    let psk_b64 = generate_psk_base64();
    let master_token = "super-secret-master-token-987654321";

    let cfg = serde_json::json!({
        "psk_b64": psk_b64,
        "master_token": master_token,
        "signaling_url": "https://example.invalid/signal?token=hidden",
        "device_id": "android-test-01",
        "allow_relay": false,
        "enable_tun": false,
    });
    let c_cfg = CString::new(cfg.to_string()).unwrap();

    let mut handle: *mut P2pHandle = ptr::null_mut();
    let code = unsafe { p2p_create(c_cfg.as_ptr(), &mut handle) };
    assert_eq!(code, P2pErrorCode::Ok);
    assert!(!handle.is_null());

    // Start succeeds in config/signaling-ready mode.
    assert_eq!(unsafe { p2p_start(handle) }, P2pErrorCode::Ok);
    // Starting twice returns AlreadyStarted.
    assert_eq!(unsafe { p2p_start(handle) }, P2pErrorCode::AlreadyStarted);

    // Optional TUN fd validation and attachment.
    assert_eq!(
        unsafe { p2p_attach_tun_fd(handle, -1, 1400) },
        P2pErrorCode::InvalidArgument
    );
    assert_eq!(
        unsafe { p2p_attach_tun_fd(handle, 42, 100) },
        P2pErrorCode::InvalidArgument
    );
    assert_eq!(
        unsafe { p2p_attach_tun_fd(handle, 42, 1380) },
        P2pErrorCode::Ok
    );

    let mut status_ptr: *mut c_char = ptr::null_mut();
    assert_eq!(
        unsafe { p2p_status_json(handle, &mut status_ptr) },
        P2pErrorCode::Ok
    );
    let status_text = read_and_free(status_ptr);
    assert!(
        !status_text.contains(&psk_b64),
        "psk_b64 must never appear in status JSON"
    );
    assert!(
        !status_text.contains(master_token),
        "master_token must never appear in status JSON"
    );
    assert!(
        !status_text.contains("token=hidden"),
        "signaling_url must not leak query tokens in status JSON"
    );

    let status: Value = serde_json::from_str(&status_text).expect("valid status JSON");
    assert_eq!(status["has_psk"], true);
    assert_eq!(status["has_master_token"], true);
    assert_eq!(status["has_signaling_url"], true);
    assert_eq!(status["allow_relay"], false);
    assert_eq!(status["tun_attached"], true);
    assert_eq!(status["tun_mtu"], 1380);
    assert_eq!(status["device_id"], "android-test-01");

    assert_eq!(unsafe { p2p_stop(handle) }, P2pErrorCode::Ok);
    unsafe { p2p_destroy(handle) };
}

#[test]
fn ffi_loopback_encrypted_tunnel_fs_and_power_rpc() {
    let psk_b64 = generate_psk_base64();
    let psk = decode_psk_base64(&psk_b64).expect("decode psk");

    let remote_root = make_temp_dir("remote");
    let local_root = make_temp_dir("local");
    let local_src = local_root.join("payload.bin");
    let local_dst = local_root.join("downloaded.bin");
    let remote_dir = remote_root.join("sub");
    let remote_file = remote_dir.join("uploaded.bin");
    let remote_renamed = remote_dir.join("renamed.bin");

    // 192 KiB payload so upload/download exercise multiple 64 KiB chunks.
    let mut payload = vec![0u8; 192 * 1024 + 37];
    for (i, b) in payload.iter_mut().enumerate() {
        *b = (i.wrapping_mul(31).wrapping_add(7) & 0xFF) as u8;
    }
    std::fs::write(&local_src, &payload).expect("write local src");
    let expected_sha = hex::encode(Sha256::digest(&payload));

    // Pre-bind responder UDP socket on IPv4 loopback.
    let server_std = std::net::UdpSocket::bind("127.0.0.1:0").expect("bind responder");
    server_std.set_nonblocking(true).expect("nonblocking");
    let server_addr = server_std.local_addr().expect("responder addr");

    // Pre-bind initiator UDP socket so responder knows the peer immediately.
    let client_std = std::net::UdpSocket::bind("127.0.0.1:0").expect("bind initiator");
    let client_addr = client_std.local_addr().expect("initiator addr");
    drop(client_std);

    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let remote_root_for_server = remote_root.clone();
    let server_thread = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("server rt");
        rt.block_on(async move {
            let sock = Arc::new(UdpSocket::from_std(server_std).expect("tokio udp"));
            let transport = Arc::new(UdpTransport::single(sock, client_addr));
            let cfg = TunnelConfig {
                psk,
                handshake_timeout: Duration::from_secs(10),
                heartbeat_interval: Duration::from_secs(1),
                idle_timeout: Duration::from_secs(15),
                ..TunnelConfig::default()
            };
            let (_session, mut events) = TunnelSession::accept_responder(transport, cfg)
                .await
                .expect("responder accept");

            let fs_policy = FsPolicy {
                enabled: true,
                allowed_roots: vec![remote_root_for_server],
                read_only: false,
            };
            let power_policy = PowerPolicy {
                enabled: true,
                dry_run: true,
                min_delay_secs: 0,
                max_delay_secs: 3600,
            };
            let executor = Arc::new(OsPowerExecutor);

            let mut stop_rx = stop_rx;
            loop {
                tokio::select! {
                    _ = &mut stop_rx => break,
                    ev = events.recv() => {
                        let Some(ev) = ev else { break };
                        if let IncomingStreamEvent::TcpOpen {
                            rule_idx, stream, ..
                        } = ev
                        {
                            if rule_idx == CONTROL_RPC_RULE_IDX {
                                let fp = fs_policy.clone();
                                let pp = power_policy.clone();
                                let ex = Arc::clone(&executor);
                                tokio::spawn(async move {
                                    let _ = handle_rpc_stream(stream, fp, pp, ex).await;
                                });
                            }
                        }
                    }
                }
            }
        });
    });

    let cfg = serde_json::json!({
        "psk_b64": psk_b64,
        "peer_addr": server_addr.to_string(),
        "bind_addr": client_addr.to_string(),
        "role": "initiator",
        "allow_relay": false,
        "handshake_timeout_ms": 10000,
    });
    let c_cfg = CString::new(cfg.to_string()).unwrap();

    let mut handle: *mut P2pHandle = ptr::null_mut();
    assert_eq!(
        unsafe { p2p_create(c_cfg.as_ptr(), &mut handle) },
        P2pErrorCode::Ok
    );
    assert_eq!(unsafe { p2p_start(handle) }, P2pErrorCode::Ok);

    // 1. p2p_fs_mkdir
    let c_remote_dir = CString::new(remote_dir.to_string_lossy().as_ref()).unwrap();
    assert_eq!(
        unsafe { p2p_fs_mkdir(handle, c_remote_dir.as_ptr()) },
        P2pErrorCode::Ok
    );

    // 2. p2p_fs_upload
    let c_local_src = CString::new(local_src.to_string_lossy().as_ref()).unwrap();
    let c_remote_file = CString::new(remote_file.to_string_lossy().as_ref()).unwrap();
    let mut upload_out: *mut c_char = ptr::null_mut();
    assert_eq!(
        unsafe {
            p2p_fs_upload(
                handle,
                c_local_src.as_ptr(),
                c_remote_file.as_ptr(),
                &mut upload_out,
            )
        },
        P2pErrorCode::Ok
    );
    let upload_json: Value = serde_json::from_str(&read_and_free(upload_out)).unwrap();
    assert_eq!(upload_json["ok"], true);
    assert_eq!(upload_json["sha256"], expected_sha);

    // 3. p2p_fs_list
    let mut list_out: *mut c_char = ptr::null_mut();
    assert_eq!(
        unsafe { p2p_fs_list(handle, c_remote_dir.as_ptr(), &mut list_out) },
        P2pErrorCode::Ok
    );
    let entries: Vec<FileEntry> = serde_json::from_str(&read_and_free(list_out)).unwrap();
    assert!(entries.iter().any(|e| e.name == "uploaded.bin"));

    // 4. p2p_fs_rename
    let c_remote_renamed = CString::new(remote_renamed.to_string_lossy().as_ref()).unwrap();
    assert_eq!(
        unsafe { p2p_fs_rename(handle, c_remote_file.as_ptr(), c_remote_renamed.as_ptr()) },
        P2pErrorCode::Ok
    );

    // 5. p2p_fs_download + SHA-256 verification
    let c_local_dst = CString::new(local_dst.to_string_lossy().as_ref()).unwrap();
    let mut dl_out: *mut c_char = ptr::null_mut();
    assert_eq!(
        unsafe {
            p2p_fs_download(
                handle,
                c_remote_renamed.as_ptr(),
                c_local_dst.as_ptr(),
                &mut dl_out,
            )
        },
        P2pErrorCode::Ok
    );
    let dl_json: Value = serde_json::from_str(&read_and_free(dl_out)).unwrap();
    assert_eq!(dl_json["ok"], true);
    assert_eq!(dl_json["sha256"], expected_sha);
    let downloaded_bytes = std::fs::read(&local_dst).expect("read downloaded");
    assert_eq!(hex::encode(Sha256::digest(&downloaded_bytes)), expected_sha);

    // 6. p2p_fs_delete
    assert_eq!(
        unsafe { p2p_fs_delete(handle, c_remote_renamed.as_ptr(), false) },
        P2pErrorCode::Ok
    );

    // 7. p2p_power_action dry-run check
    let c_action = CString::new("reboot").unwrap();
    let c_token = CString::new("ok").unwrap();
    let mut power_out: *mut c_char = ptr::null_mut();
    assert_eq!(
        unsafe {
            p2p_power_action(
                handle,
                c_action.as_ptr(),
                5,
                c_token.as_ptr(),
                &mut power_out,
            )
        },
        P2pErrorCode::Ok
    );
    let power_res: PowerResult = serde_json::from_str(&read_and_free(power_out)).unwrap();
    assert!(power_res.accepted);
    assert!(power_res.dry_run);
    let expected_cmd = format_power_command(cfg!(windows), PowerActionKind::Reboot, 5).join(" ");
    assert_eq!(power_res.executed_command, expected_cmd);

    assert_eq!(unsafe { p2p_stop(handle) }, P2pErrorCode::Ok);
    unsafe { p2p_destroy(handle) };
    let _ = stop_tx.send(());
    let _ = server_thread.join();

    let _ = std::fs::remove_dir_all(&remote_root);
    let _ = std::fs::remove_dir_all(&local_root);
}

#[test]
fn ffi_controller_managed_mode_auto_connects_and_runs_rpc() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("test runtime");

    let host_root = make_temp_dir("ctrl_host");
    std::fs::write(host_root.join("hello.txt"), b"controller-backed ffi ok")
        .expect("write sample file");

    let (
        controller,
        ctrl_url,
        token,
        echo_addr,
        echo_task,
        fwd_listen_addr,
        host_mgr,
        host_ctrl,
        host_ws,
    ) = rt.block_on(async {
        let controller = ControllerHandle::spawn_ephemeral(None)
            .await
            .expect("spawn controller");
        let ctrl_url = controller.url();
        let token = controller.master_token.clone();

        let echo_listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind echo server");
        let echo_addr: SocketAddr = echo_listener.local_addr().expect("echo addr");
        let echo_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = echo_listener.accept().await else {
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

        let probe = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("pick free forward port");
        let fwd_listen_addr = probe.local_addr().expect("forward addr").to_string();
        drop(probe);

        let host_cfg = AgentConfig {
            controller_url: ctrl_url.clone(),
            fallback_controller_urls: Vec::new(),
            master_token: token.clone(),
            device_id: "host-pc".to_string(),
            device_name: "Host PC".to_string(),
            role: "host".to_string(),
            local_api_listen: "127.0.0.1:0".to_string(),
            power_dry_run: true,
            fs_enabled: true,
            fs_read_only: false,
            fs_allowed_roots: vec![host_root.clone()],
            power_enabled: true,
            tun_enabled: false,
            psk_base64: None,
            disable_ipv6_discovery: false,
            os_override: None,
            self_update_enabled: true,
            heartbeat_interval_secs: 5,
            link_report_interval_secs: 1,
        };
        let host_mgr = Arc::new(SessionManager::new(host_cfg).expect("host manager"));
        let (host_ctrl, host_ws) = run_controller_client(Arc::clone(&host_mgr));

        (
            controller,
            ctrl_url,
            token,
            echo_addr,
            echo_task,
            fwd_listen_addr,
            host_mgr,
            host_ctrl,
            host_ws,
        )
    });

    // Controller-managed config: empty psk_b64, NO peer_addr.
    let cfg = serde_json::json!({
        "psk_b64": "",
        "signaling_url": ctrl_url,
        "master_token": token,
        "device_id": "ffi-phone",
        "peer_device_id": "host-pc",
        "allow_relay": false,
        "enable_tun": false,
    });
    let c_cfg = CString::new(cfg.to_string()).unwrap();

    let mut handle: *mut P2pHandle = ptr::null_mut();
    assert_eq!(
        unsafe { p2p_create(c_cfg.as_ptr(), &mut handle) },
        P2pErrorCode::Ok
    );
    assert!(!handle.is_null());
    assert_eq!(unsafe { p2p_start(handle) }, P2pErrorCode::Ok);

    // Wait until both host-pc and ffi-phone register online, then push network config.
    let http = reqwest::Client::new();
    let both_online = rt.block_on(async {
        for _ in 0..60 {
            if let Ok(resp) = http
                .get(format!("{ctrl_url}/api/v1/devices"))
                .header("Authorization", format!("Bearer {token}"))
                .send()
                .await
            {
                if let Ok(devices) = resp.json::<Vec<DeviceInfo>>().await {
                    let has_host = devices.iter().any(|d| d.device_id == "host-pc" && d.online);
                    let has_phone = devices
                        .iter()
                        .any(|d| d.device_id == "ffi-phone" && d.online);
                    if has_host && has_phone {
                        return true;
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        false
    });
    assert!(
        both_online,
        "both host-pc and ffi-phone must register online"
    );

    let net_cfg = NetworkConfig {
        members: vec![
            MemberConfig {
                device_id: "ffi-phone".to_string(),
                name: "FFI Phone".to_string(),
                virtual_ip: None,
                shared_routes: Vec::new(),
                role_hint: Some("guest".to_string()),
            },
            MemberConfig {
                device_id: "host-pc".to_string(),
                name: "Host PC".to_string(),
                virtual_ip: None,
                shared_routes: Vec::new(),
                role_hint: Some("host".to_string()),
            },
        ],
        port_mappings: vec![PortMappingRule {
            id: "rule-echo-1".to_string(),
            name: "TCP Echo".to_string(),
            preset: None,
            source_device_id: "ffi-phone".to_string(),
            target_device_id: "host-pc".to_string(),
            proto: MappingProto::Tcp,
            listen_addr: fwd_listen_addr.clone(),
            target_addr: echo_addr.to_string(),
            enabled: true,
        }],
        ..NetworkConfig::default()
    };

    rt.block_on(async {
        let resp = http
            .put(format!("{ctrl_url}/api/v1/network"))
            .header("Authorization", format!("Bearer {token}"))
            .json(&net_cfg)
            .send()
            .await
            .expect("PUT /api/v1/network");
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
    });

    // Poll p2p_status_json (up to 12s) until state == "connected" and host-pc is present.
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut connected_status: Option<Value> = None;
    let mut last_status_text = String::new();
    while Instant::now() < deadline {
        let mut status_ptr: *mut c_char = ptr::null_mut();
        assert_eq!(
            unsafe { p2p_status_json(handle, &mut status_ptr) },
            P2pErrorCode::Ok
        );
        let status_text = read_and_free(status_ptr);
        assert!(
            !status_text.contains(&token),
            "status JSON must never leak master_token"
        );
        let status: Value = serde_json::from_str(&status_text).expect("valid status JSON");
        let peers_has_host = status["connected_peers"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|v| v == "host-pc"));
        if status["state"] == "connected" && peers_has_host {
            connected_status = Some(status);
            break;
        }
        last_status_text = status_text;
        std::thread::sleep(Duration::from_millis(100));
    }

    let status = connected_status.unwrap_or_else(|| {
        panic!("timed out waiting for auto-connected peer; last status: {last_status_text}")
    });
    assert_eq!(status["controller_connected"], true);
    assert_eq!(status["rpc_connected"], true);
    assert_eq!(status["has_master_token"], true);
    assert_eq!(status["has_psk"], false);
    assert!(status["tunnel_stats"].is_object());

    // 1. p2p_fs_list over the auto-established encrypted tunnel.
    let c_host_root = CString::new(host_root.to_string_lossy().as_ref()).unwrap();
    let mut list_out: *mut c_char = ptr::null_mut();
    assert_eq!(
        unsafe { p2p_fs_list(handle, c_host_root.as_ptr(), &mut list_out) },
        P2pErrorCode::Ok
    );
    let entries: Vec<FileEntry> = serde_json::from_str(&read_and_free(list_out)).unwrap();
    assert!(
        entries.iter().any(|e| e.name == "hello.txt"),
        "expected hello.txt in directory listing: {entries:?}"
    );

    // 2. p2p_power_action dry-run over the auto-established encrypted tunnel.
    let c_action = CString::new("reboot").unwrap();
    let c_token = CString::new("ok").unwrap();
    let mut power_out: *mut c_char = ptr::null_mut();
    assert_eq!(
        unsafe {
            p2p_power_action(
                handle,
                c_action.as_ptr(),
                5,
                c_token.as_ptr(),
                &mut power_out,
            )
        },
        P2pErrorCode::Ok
    );
    let power_res: PowerResult = serde_json::from_str(&read_and_free(power_out)).unwrap();
    assert!(power_res.accepted);
    assert!(power_res.dry_run);
    let expected_cmd = format_power_command(cfg!(windows), PowerActionKind::Reboot, 5).join(" ");
    assert_eq!(power_res.executed_command, expected_cmd);

    // 3. TCP port forwarding through the pushed rule works end-to-end.
    let fwd_addr: SocketAddr = fwd_listen_addr.parse().expect("parse forward addr");
    let payload = b"hello-over-controller-managed-ffi-tunnel";
    let mut echoed = None;
    for _ in 0..30 {
        if let Ok(mut stream) = TcpStream::connect_timeout(&fwd_addr, Duration::from_secs(2)) {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
            let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
            if stream.write_all(payload).is_ok() {
                let mut buf = vec![0u8; payload.len()];
                if stream.read_exact(&mut buf).is_ok() {
                    echoed = Some(buf);
                    break;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(
        echoed.as_deref(),
        Some(payload.as_slice()),
        "expected TCP echo payload through forwarded port {fwd_listen_addr}"
    );

    // 4. Clean shutdown.
    eprintln!("[ffi_e2e] step 4: stopping FFI handle");
    assert_eq!(
        unsafe { p2p_stop(handle) },
        P2pErrorCode::Ok,
        "p2p_stop must succeed"
    );
    unsafe { p2p_destroy(handle) };

    eprintln!("[ffi_e2e] step 5: dropping HTTP client and shutting down host & controller");
    drop(http);
    let mut host_ws = host_ws;
    rt.block_on(async {
        host_ctrl.shutdown();
        if tokio::time::timeout(Duration::from_secs(3), &mut host_ws)
            .await
            .is_err()
        {
            host_ws.abort();
            let _ = host_ws.await;
        }
        host_mgr.shutdown().await;
        echo_task.abort();
        controller.shutdown().await;
    });
    eprintln!("[ffi_e2e] step 6: cleanup complete");
    let _ = std::fs::remove_dir_all(&host_root);
}
