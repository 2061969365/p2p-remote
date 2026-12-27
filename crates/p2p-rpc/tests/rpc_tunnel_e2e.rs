use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use p2p_proto::{PowerActionKind, RpcOp, RpcRequest, CONTROL_RPC_RULE_IDX};
use p2p_rpc::{
    format_power_command, handle_rpc_stream, recv_request, recv_response, send_request,
    send_response, FsPolicy, OsPowerExecutor, PowerExecutor, PowerPolicy, RpcClient, RpcError,
    MAX_FRAME_LEN,
};
use p2p_tunnel::{in_memory_pair, FaultConfig, IncomingStreamEvent, TunnelConfig, TunnelSession};
use sha2::{Digest, Sha256};

fn make_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "p2p-rpc-test-{label}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn setup_tunnel_pair(
    fs_policy: FsPolicy,
    power_policy: PowerPolicy,
    executor: Arc<dyn PowerExecutor>,
) -> (
    TunnelSession,
    TunnelSession,
    RpcClient,
    tokio::task::JoinHandle<()>,
) {
    let (t_a, t_b) = in_memory_pair(FaultConfig::default(), FaultConfig::default());
    let cfg = TunnelConfig {
        psk: [0x5Au8; 32],
        handshake_timeout: Duration::from_secs(5),
        heartbeat_interval: Duration::from_secs(1),
        idle_timeout: Duration::from_secs(10),
        ..TunnelConfig::default()
    };

    let (init_res, resp_res) = tokio::join!(
        TunnelSession::connect_initiator(Arc::new(t_a), cfg.clone()),
        TunnelSession::accept_responder(Arc::new(t_b), cfg),
    );
    let (initiator, _init_events) = init_res.expect("initiator connect");
    let (responder, mut resp_events) = resp_res.expect("responder accept");

    let server_task = tokio::spawn(async move {
        while let Some(ev) = resp_events.recv().await {
            if let IncomingStreamEvent::TcpOpen {
                rule_idx, stream, ..
            } = ev
            {
                assert_eq!(rule_idx, CONTROL_RPC_RULE_IDX);
                let res = handle_rpc_stream(
                    stream,
                    fs_policy.clone(),
                    power_policy.clone(),
                    executor.clone(),
                )
                .await;
                assert!(res.is_ok(), "rpc server error: {res:?}");
            }
        }
    });

    let stream = initiator
        .open_tcp(CONTROL_RPC_RULE_IDX)
        .await
        .expect("open control rpc stream");
    let client = RpcClient::new(stream);
    (initiator, responder, client, server_task)
}

#[test]
fn format_power_command_windows_and_unix() {
    assert_eq!(
        format_power_command(true, PowerActionKind::Reboot, 5),
        vec!["shutdown", "/r", "/t", "5"]
    );
    assert_eq!(
        format_power_command(true, PowerActionKind::Shutdown, 15),
        vec!["shutdown", "/s", "/t", "15"]
    );
    assert_eq!(
        format_power_command(true, PowerActionKind::Cancel, 99),
        vec!["shutdown", "/a"]
    );

    assert_eq!(
        format_power_command(false, PowerActionKind::Reboot, 0),
        vec!["shutdown", "-r", "now"]
    );
    assert_eq!(
        format_power_command(false, PowerActionKind::Reboot, 61),
        vec!["shutdown", "-r", "+2"]
    );
    assert_eq!(
        format_power_command(false, PowerActionKind::Shutdown, 0),
        vec!["shutdown", "-h", "now"]
    );
    assert_eq!(
        format_power_command(false, PowerActionKind::Cancel, 0),
        vec!["shutdown", "-c"]
    );
}

#[tokio::test]
async fn wire_framing_roundtrip_and_limits() {
    let (mut client, mut server) = tokio::io::duplex(4096);
    let req = RpcRequest {
        id: 42,
        op: RpcOp::ListRoots,
    };
    send_request(&mut client, &req).await.expect("send req");
    let got = recv_request(&mut server)
        .await
        .expect("recv req")
        .expect("some req");
    assert_eq!(got, req);

    let resp = p2p_proto::RpcResponse {
        id: 42,
        ok: true,
        error: None,
        data: Some(p2p_proto::RpcData::Unit),
    };
    send_response(&mut server, &resp).await.expect("send resp");
    let got_resp = recv_response(&mut client)
        .await
        .expect("recv resp")
        .expect("some resp");
    assert_eq!(got_resp, resp);

    drop(client);
    assert!(recv_request(&mut server).await.expect("eof").is_none());

    // Oversized frame header must be rejected.
    let (mut bad_tx, mut bad_rx) = tokio::io::duplex(64);
    tokio::io::AsyncWriteExt::write_all(&mut bad_tx, &((MAX_FRAME_LEN as u32) + 1).to_be_bytes())
        .await
        .unwrap();
    let err = recv_request(&mut bad_rx).await.unwrap_err();
    assert!(matches!(err, RpcError::FrameTooLarge { .. }));
}

#[tokio::test]
async fn rpc_tunnel_e2e_file_transfer_and_ops() {
    let root = make_temp_dir("e2e");
    let _guard = TempDirGuard(root.clone());
    let local_dir = make_temp_dir("local");
    let _local_guard = TempDirGuard(local_dir.clone());

    let fs_policy = FsPolicy {
        enabled: true,
        allowed_roots: vec![root.clone()],
        read_only: false,
    };
    let power_policy = PowerPolicy {
        enabled: true,
        dry_run: true,
        min_delay_secs: 5,
        max_delay_secs: 60,
    };
    let (init, resp, mut client, server_task) =
        setup_tunnel_pair(fs_policy, power_policy, Arc::new(OsPowerExecutor)).await;

    // list_roots returns allowed root
    let roots = client.list_roots().await.expect("list_roots");
    assert_eq!(roots, vec![root.to_string_lossy().into_owned()]);

    // mkdir + list_dir
    let sub_dir = root.join("nested").join("sub");
    client
        .mkdir(&sub_dir.to_string_lossy())
        .await
        .expect("mkdir");
    let entries = client
        .list_dir(&root.to_string_lossy())
        .await
        .expect("list_dir");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "nested");
    assert!(entries[0].is_dir);

    // 1 MiB chunked upload with progress + SHA-256 verification
    let payload: Vec<u8> = (0..(1024 * 1024)).map(|i| (i % 251) as u8).collect();
    let expected_sha = hex::encode(Sha256::digest(&payload));
    let src_file = local_dir.join("upload.bin");
    std::fs::write(&src_file, &payload).expect("write src");

    let remote_file = sub_dir.join("remote.bin");
    let mut upload_ticks = Vec::new();
    let mut upload_cb = |done: u64, total: u64| upload_ticks.push((done, total));
    let uploaded_sha = client
        .upload_file(
            &src_file,
            &remote_file.to_string_lossy(),
            Some(&mut upload_cb),
        )
        .await
        .expect("upload_file");
    assert_eq!(uploaded_sha, expected_sha);
    assert!(upload_ticks.len() >= 16);
    assert_eq!(
        upload_ticks.last().copied(),
        Some((1024 * 1024, 1024 * 1024))
    );

    // stat
    let st = client
        .stat(&remote_file.to_string_lossy())
        .await
        .expect("stat");
    assert_eq!(st.size, 1024 * 1024);
    assert!(!st.is_dir);

    // 1 MiB chunked download with progress + SHA-256 verification
    let dst_file = local_dir.join("download.bin");
    let mut download_ticks = Vec::new();
    let mut download_cb = |done: u64, total: u64| download_ticks.push((done, total));
    let downloaded_sha = client
        .download_file(
            &remote_file.to_string_lossy(),
            &dst_file,
            Some(&mut download_cb),
        )
        .await
        .expect("download_file");
    assert_eq!(downloaded_sha, expected_sha);
    assert!(download_ticks.len() >= 16);
    assert_eq!(std::fs::read(&dst_file).expect("read dst"), payload);

    // rename + delete
    let renamed = sub_dir.join("renamed.bin");
    client
        .rename(&remote_file.to_string_lossy(), &renamed.to_string_lossy())
        .await
        .expect("rename");
    assert!(renamed.exists());
    client
        .delete(&sub_dir.to_string_lossy(), true)
        .await
        .expect("delete recursive");
    assert!(!sub_dir.exists());

    // traversal rejection (`..`) and outside-root rejection
    let traversal = format!("{}\\..\\escape.txt", root.to_string_lossy());
    let err = client.stat(&traversal).await.unwrap_err();
    assert!(matches!(err, RpcError::Remote(_)));

    let outside = local_dir.join("outside.txt");
    std::fs::write(&outside, b"secret").unwrap();
    let err = client.stat(&outside.to_string_lossy()).await.unwrap_err();
    assert!(matches!(err, RpcError::Remote(_)));

    client.close().await;
    init.close().await;
    resp.close().await;
    let _ = tokio::time::timeout(Duration::from_secs(2), server_task).await;
}

#[tokio::test]
async fn rpc_tunnel_read_only_and_power_policies() {
    let root = make_temp_dir("ro");
    let _guard = TempDirGuard(root.clone());

    let fs_policy = FsPolicy {
        enabled: true,
        allowed_roots: vec![root.clone()],
        read_only: true,
    };
    let power_policy = PowerPolicy {
        enabled: true,
        dry_run: true,
        min_delay_secs: 5,
        max_delay_secs: 30,
    };
    let (init, resp, mut client, server_task) =
        setup_tunnel_pair(fs_policy, power_policy, Arc::new(OsPowerExecutor)).await;

    // read_only blocks mutations
    let err = client
        .mkdir(&root.join("blocked").to_string_lossy())
        .await
        .unwrap_err();
    assert!(matches!(err, RpcError::Remote(msg) if msg.contains("read-only")));

    // Power dry-run returns exact platform command and clamps delay_secs
    let reboot = client
        .power_action(PowerActionKind::Reboot, 0, "confirm-reboot")
        .await
        .expect("reboot dry-run");
    assert!(reboot.accepted);
    assert!(reboot.dry_run);
    assert_eq!(
        reboot.executed_command,
        format_power_command(cfg!(windows), PowerActionKind::Reboot, 5).join(" ")
    );

    let shutdown = client
        .power_action(PowerActionKind::Shutdown, 999, "confirm-shutdown")
        .await
        .expect("shutdown dry-run");
    assert!(shutdown.accepted);
    assert!(shutdown.dry_run);
    assert_eq!(
        shutdown.executed_command,
        format_power_command(cfg!(windows), PowerActionKind::Shutdown, 30).join(" ")
    );

    let cancel = client
        .power_action(PowerActionKind::Cancel, 10, "confirm-cancel")
        .await
        .expect("cancel dry-run");
    assert!(cancel.accepted);
    assert!(cancel.dry_run);
    assert_eq!(
        cancel.executed_command,
        format_power_command(cfg!(windows), PowerActionKind::Cancel, 0).join(" ")
    );

    // empty confirm_token rejected
    let err = client
        .power_action(PowerActionKind::Reboot, 10, "   ")
        .await
        .unwrap_err();
    assert!(matches!(err, RpcError::Remote(msg) if msg.contains("confirm_token")));

    client.close().await;
    init.close().await;
    resp.close().await;
    let _ = tokio::time::timeout(Duration::from_secs(2), server_task).await;

    // enabled = false rejected
    let (init2, resp2, mut client2, server_task2) = setup_tunnel_pair(
        FsPolicy {
            enabled: false,
            ..FsPolicy::default()
        },
        PowerPolicy {
            enabled: false,
            dry_run: true,
            ..PowerPolicy::default()
        },
        Arc::new(OsPowerExecutor),
    )
    .await;

    let fs_err = client2.list_roots().await.unwrap_err();
    assert!(matches!(fs_err, RpcError::Remote(msg) if msg.contains("disabled")));
    let pwr_err = client2
        .power_action(PowerActionKind::Reboot, 10, "ok")
        .await
        .unwrap_err();
    assert!(matches!(pwr_err, RpcError::Remote(msg) if msg.contains("disabled")));

    client2.close().await;
    init2.close().await;
    resp2.close().await;
    let _ = tokio::time::timeout(Duration::from_secs(2), server_task2).await;
}

#[tokio::test]
async fn fs_server_sorting_safety_and_symlink_regressions() {
    use base64::engine::general_purpose::STANDARD as BASE64;
    use base64::Engine;
    use p2p_proto::RpcData;
    use p2p_rpc::MAX_READ_CHUNK_LEN;

    let root = make_temp_dir("fs-regressions");
    let _guard = TempDirGuard(root.clone());

    // Create directories and files with mixed casing to verify dirs-first case-insensitive sort.
    std::fs::create_dir(root.join("zeta_dir")).expect("mkdir zeta");
    std::fs::create_dir(root.join("Alpha_dir")).expect("mkdir alpha");
    std::fs::write(root.join("beta.txt"), b"hello").expect("write beta");
    std::fs::write(root.join("apple.txt"), b"world").expect("write apple");

    // Large file > MAX_READ_CHUNK_LEN to confirm ReadChunk caps `len` to 1 MiB.
    let big_file = root.join("big.bin");
    std::fs::write(
        &big_file,
        vec![0x42u8; (MAX_READ_CHUNK_LEN as usize) + 64 * 1024],
    )
    .expect("write big.bin");

    // Symlink-to-dir (Unix test always runs; Windows attempts symlink_dir when privilege allows).
    #[cfg(unix)]
    let dir_link_path = {
        let target_dir = root.join("real_target_dir");
        std::fs::create_dir(&target_dir).expect("mkdir target");
        std::fs::write(target_dir.join("keep.txt"), b"precious").expect("write keep.txt");
        let link = root.join("DirLink");
        std::os::unix::fs::symlink(&target_dir, &link).expect("symlink dir");
        Some((link, target_dir))
    };

    #[cfg(not(unix))]
    let dir_link_path: Option<(PathBuf, PathBuf)> = None;

    let fs_policy = FsPolicy {
        enabled: true,
        allowed_roots: vec![root.clone()],
        read_only: false,
    };
    let (init, resp, mut client, server_task) =
        setup_tunnel_pair(fs_policy, PowerPolicy::default(), Arc::new(OsPowerExecutor)).await;

    // 1. Dirs-first case-insensitive sorting (and symlink-to-dir reports is_dir: true on Unix).
    let entries = client
        .list_dir(&root.to_string_lossy())
        .await
        .expect("list_dir");
    let names: Vec<String> = entries.iter().map(|e| e.name.clone()).collect();
    #[cfg(unix)]
    {
        assert_eq!(
            names,
            vec![
                "Alpha_dir",
                "DirLink",
                "real_target_dir",
                "zeta_dir",
                "apple.txt",
                "beta.txt",
                "big.bin",
            ]
        );
        let sym_entry = entries.iter().find(|e| e.name == "DirLink").unwrap();
        assert!(sym_entry.is_dir, "symlink-to-dir must report is_dir: true");
    }
    #[cfg(not(unix))]
    {
        assert_eq!(
            names,
            vec!["Alpha_dir", "zeta_dir", "apple.txt", "beta.txt", "big.bin"]
        );
    }

    // 2. ReadChunk on directory rejected cleanly.
    let err = client
        .call(RpcOp::ReadChunk {
            path: root.join("Alpha_dir").to_string_lossy().into_owned(),
            offset: 0,
            len: 64,
        })
        .await
        .unwrap_err();
    assert!(
        matches!(err, RpcError::Remote(msg) if msg.contains("is a directory")),
        "expected directory rejection"
    );

    // 3. ReadChunk caps `len` to MAX_READ_CHUNK_LEN (1 MiB) even when huge len is requested.
    let chunk = client
        .call(RpcOp::ReadChunk {
            path: big_file.to_string_lossy().into_owned(),
            offset: 0,
            len: u32::MAX,
        })
        .await
        .expect("capped ReadChunk");
    match chunk {
        RpcData::ChunkData { data_b64, eof, .. } => {
            let decoded = BASE64.decode(&data_b64).expect("decode chunk");
            assert_eq!(decoded.len(), MAX_READ_CHUNK_LEN as usize);
            assert!(!eof);
        }
        other => panic!("expected ChunkData, got {other:?}"),
    }

    // 4. WriteChunk rejects truncate && offset > 0.
    let err = client
        .call(RpcOp::WriteChunk {
            path: root.join("bad_write.bin").to_string_lossy().into_owned(),
            offset: 10,
            data_b64: BASE64.encode(b"abc"),
            truncate: true,
            sha256_final: None,
        })
        .await
        .unwrap_err();
    assert!(
        matches!(err, RpcError::Remote(msg) if msg.contains("truncate") && msg.contains("offset")),
        "expected truncate+offset rejection"
    );

    // 5. Deleting a symlink-to-dir removes only the symlink and preserves target directory.
    if let Some((link, target_dir)) = dir_link_path {
        client
            .delete(&link.to_string_lossy(), true)
            .await
            .expect("delete symlink-to-dir");
        assert!(
            std::fs::symlink_metadata(&link).is_err(),
            "symlink itself should be removed"
        );
        assert!(
            target_dir.join("keep.txt").exists(),
            "target directory contents must be preserved"
        );
    }

    // 6. Deleting filesystem root (`/`, and `C:\` on Windows) is rejected.
    let fs_root = if cfg!(windows) { "C:\\" } else { "/" };
    let err = client.delete(fs_root, true).await.unwrap_err();
    assert!(
        matches!(err, RpcError::Remote(msg) if msg.contains("filesystem root")),
        "expected filesystem root deletion rejection"
    );
    let err = client.delete("/", true).await.unwrap_err();
    assert!(
        matches!(err, RpcError::Remote(msg) if msg.contains("filesystem root")),
        "expected '/' deletion rejection"
    );

    client.close().await;
    init.close().await;
    resp.close().await;
    let _ = tokio::time::timeout(Duration::from_secs(2), server_task).await;
}

#[tokio::test]
async fn fs_server_rejects_dangling_symlink_outside_root() {
    let root = make_temp_dir("dangle-root");
    let _guard = TempDirGuard(root.clone());

    #[cfg(unix)]
    {
        let outside = make_temp_dir("dangle-outside");
        let _outside_guard = TempDirGuard(outside.clone());
        let link = root.join("escape_dangle");
        std::os::unix::fs::symlink(outside.join("nonexistent.txt"), &link).expect("create symlink");
        let policy = FsPolicy {
            enabled: true,
            allowed_roots: vec![root.clone()],
            read_only: false,
        };
        let res = p2p_rpc::fs_server::handle_fs_op(
            &policy,
            RpcOp::WriteChunk {
                path: link.to_string_lossy().into_owned(),
                offset: 0,
                data_b64: String::new(),
                truncate: true,
                sha256_final: None,
            },
        )
        .await
        .expect("fs op");
        assert!(res.is_err(), "dangling symlink outside root must be denied");
    }

    // Also verify invalid/nonexistent allowed_root does NOT silently fall back.
    let bad_root = root.join("does-not-exist-root");
    let policy = FsPolicy {
        enabled: true,
        allowed_roots: vec![bad_root.clone()],
        read_only: false,
    };
    let res = p2p_rpc::fs_server::handle_fs_op(
        &policy,
        RpcOp::Stat {
            path: bad_root.join("file.txt").to_string_lossy().into_owned(),
        },
    )
    .await
    .expect("fs op");
    assert!(
        res.is_err(),
        "uncanonicalizable allowed root must fail explicitly"
    );
}
