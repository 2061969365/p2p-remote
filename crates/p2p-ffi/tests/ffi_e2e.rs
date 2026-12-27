use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::path::PathBuf;
use std::ptr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use p2p_ffi::{
    p2p_attach_tun_fd, p2p_create, p2p_destroy, p2p_fs_delete, p2p_fs_download, p2p_fs_list,
    p2p_fs_mkdir, p2p_fs_rename, p2p_fs_upload, p2p_power_action, p2p_start, p2p_status_json,
    p2p_stop, p2p_string_free, p2p_version, P2pErrorCode, P2pHandle,
};
use p2p_proto::{FileEntry, PowerActionKind, PowerResult, CONTROL_RPC_RULE_IDX};
use p2p_rpc::{format_power_command, handle_rpc_stream, FsPolicy, OsPowerExecutor, PowerPolicy};
use p2p_tunnel::{
    decode_psk_base64, generate_psk_base64, IncomingStreamEvent, TunnelConfig, TunnelSession,
    UdpTransport,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::net::UdpSocket;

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
