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
            binary: false,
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
            binary: false,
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

#[tokio::test]
async fn binary_rpc_v2_read_chunk_and_thumbnail_wire_and_client() {
    use base64::engine::general_purpose::STANDARD as BASE64;
    use base64::Engine;
    use p2p_proto::{RpcData, RpcResponse};
    use p2p_rpc::{
        decode_frame, BinaryReadChunkMeta, BinaryThumbnailMeta, RawFrame, TunnelFrameStream,
    };

    let root = make_temp_dir("binary-rpc-v2");
    let _guard = TempDirGuard(root.clone());

    let bin_path = root.join("payload.bin");
    let raw_data: Vec<u8> = (0usize..(96 * 1024 + 13))
        .map(|i| (i.wrapping_mul(37).wrapping_add(11) & 0xFF) as u8)
        .collect();
    std::fs::write(&bin_path, &raw_data).expect("write payload.bin");

    let png_path = root.join("sample.png");
    let img = image::RgbImage::from_fn(240, 120, |x, y| {
        image::Rgb([(x % 256) as u8, (y % 256) as u8, 96])
    });
    img.save_with_format(&png_path, image::ImageFormat::Png)
        .expect("save sample.png");

    let fs_policy = FsPolicy {
        enabled: true,
        allowed_roots: vec![root.clone()],
        read_only: false,
    };
    let (init, resp, mut client, server_task) =
        setup_tunnel_pair(fs_policy, PowerPolicy::default(), Arc::new(OsPowerExecutor)).await;

    // 1. High-level RpcClient::read_chunk uses Binary RPC v2 and returns exact raw bytes.
    let chunk = client
        .read_chunk(&bin_path.to_string_lossy(), 1000, 32 * 1024)
        .await
        .expect("binary read_chunk");
    assert_eq!(chunk.offset, 1000);
    assert_eq!(chunk.total_size, raw_data.len() as u64);
    assert!(!chunk.eof);
    assert_eq!(chunk.bytes, &raw_data[1000..1000 + 32 * 1024]);

    // 2. High-level RpcClient::thumbnail uses Binary RPC v2 and returns raw JPEG bytes.
    let thumb = client
        .thumbnail(&png_path.to_string_lossy(), 160)
        .await
        .expect("binary thumbnail");
    assert_eq!(thumb.mime, "image/jpeg");
    assert_eq!(thumb.width, 160);
    assert_eq!(thumb.height, 80);
    assert!(
        thumb.bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        "expected raw JPEG header"
    );
    // Close first stream so `setup_tunnel_pair`'s sequential server loop accepts the next stream.
    client.close().await;

    // 3. Raw wire check: binary=true returns RawFrame::Binary (zero Base64),
    // while binary=false returns legacy RawFrame::Json with data_b64.
    let raw_stream = init
        .open_tcp(CONTROL_RPC_RULE_IDX)
        .await
        .expect("open raw stream");
    let mut framed = TunnelFrameStream::new(raw_stream);

    framed
        .send_request(&RpcRequest {
            id: 10,
            op: RpcOp::ReadChunk {
                path: bin_path.to_string_lossy().into_owned(),
                offset: 0,
                len: 4096,
                binary: true,
            },
        })
        .await
        .expect("send binary read_chunk");
    match framed
        .recv_frame_raw()
        .await
        .expect("recv raw")
        .expect("frame")
    {
        RawFrame::Binary { meta_json, payload } => {
            let meta: BinaryReadChunkMeta =
                serde_json::from_slice(&meta_json).expect("decode meta");
            assert_eq!(meta.id, 10);
            assert!(meta.ok);
            assert_eq!(meta.offset, 0);
            assert!(!meta.eof);
            assert_eq!(meta.total_size, raw_data.len() as u64);
            assert_eq!(payload, &raw_data[..4096]);
        }
        other => panic!("expected RawFrame::Binary for binary=true, got {other:?}"),
    }

    framed
        .send_request(&RpcRequest {
            id: 11,
            op: RpcOp::ReadChunk {
                path: bin_path.to_string_lossy().into_owned(),
                offset: 0,
                len: 4096,
                binary: false,
            },
        })
        .await
        .expect("send legacy json read_chunk");
    match framed
        .recv_frame_raw()
        .await
        .expect("recv raw")
        .expect("frame")
    {
        RawFrame::Json(json_bytes) => {
            let resp_msg: RpcResponse = decode_frame(&json_bytes).expect("decode json resp");
            assert_eq!(resp_msg.id, 11);
            assert!(resp_msg.ok);
            match resp_msg.data {
                Some(RpcData::ChunkData { data_b64, .. }) => {
                    assert_eq!(BASE64.decode(&data_b64).unwrap(), &raw_data[..4096]);
                }
                other => panic!("expected ChunkData, got {other:?}"),
            }
        }
        other => panic!("expected RawFrame::Json for binary=false, got {other:?}"),
    }

    framed
        .send_request(&RpcRequest {
            id: 12,
            op: RpcOp::Thumbnail {
                path: png_path.to_string_lossy().into_owned(),
                max_dim: 120,
                binary: true,
            },
        })
        .await
        .expect("send binary thumbnail");
    match framed
        .recv_frame_raw()
        .await
        .expect("recv raw")
        .expect("frame")
    {
        RawFrame::Binary { meta_json, payload } => {
            let meta: BinaryThumbnailMeta =
                serde_json::from_slice(&meta_json).expect("decode thumb meta");
            assert_eq!(meta.id, 12);
            assert!(meta.ok);
            assert_eq!(meta.mime, "image/jpeg");
            assert_eq!(meta.width, 120);
            assert_eq!(meta.height, 60);
            assert!(payload.starts_with(&[0xFF, 0xD8, 0xFF]));
        }
        other => panic!("expected RawFrame::Binary for binary=true thumb, got {other:?}"),
    }
    framed.close().await;

    // 4. Rename & Delete immediately after cached ReadChunk succeeds cleanly on Windows.
    let mut client2 = RpcClient::new(
        init.open_tcp(CONTROL_RPC_RULE_IDX)
            .await
            .expect("open second rpc stream"),
    );
    let renamed_path = root.join("payload_renamed.bin");
    client2
        .rename(&bin_path.to_string_lossy(), &renamed_path.to_string_lossy())
        .await
        .expect("rename immediately after ReadChunk");
    let _ = client2
        .read_chunk(&renamed_path.to_string_lossy(), 0, 1024)
        .await
        .expect("read renamed chunk");
    client2
        .delete(&renamed_path.to_string_lossy(), false)
        .await
        .expect("delete immediately after ReadChunk");
    assert!(!renamed_path.exists());

    client2.close().await;
    init.close().await;
    resp.close().await;
    let _ = tokio::time::timeout(Duration::from_secs(2), server_task).await;
}

#[tokio::test]
async fn binary_rpc_v2_client_falls_back_to_legacy_json_server() {
    use base64::engine::general_purpose::STANDARD as BASE64;
    use base64::Engine;
    use p2p_proto::{RpcData, RpcResponse};
    use p2p_rpc::TunnelFrameStream;

    let (t_a, t_b) = in_memory_pair(FaultConfig::default(), FaultConfig::default());
    let cfg = TunnelConfig {
        psk: [0x6Bu8; 32],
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

    let fake_chunk = b"legacy-v0.2.31-chunk-payload".to_vec();
    let fake_jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
    let chunk_for_srv = fake_chunk.clone();
    let jpeg_for_srv = fake_jpeg.clone();

    let server_task = tokio::spawn(async move {
        if let Some(IncomingStreamEvent::TcpOpen { stream, .. }) = resp_events.recv().await {
            let mut framed = TunnelFrameStream::new(stream);
            while let Some(req) = framed.recv_request().await.expect("recv req") {
                // Simulate an older v0.2.31 peer that always emits JSON RpcResponse with data_b64.
                let data = match req.op {
                    RpcOp::ReadChunk { offset, .. } => RpcData::ChunkData {
                        offset,
                        data_b64: BASE64.encode(&chunk_for_srv),
                        eof: true,
                        total_size: chunk_for_srv.len() as u64,
                    },
                    RpcOp::Thumbnail { .. } => RpcData::Thumbnail {
                        mime: "image/jpeg".to_string(),
                        data_b64: BASE64.encode(&jpeg_for_srv),
                        width: 160,
                        height: 90,
                    },
                    _ => RpcData::Unit,
                };
                framed
                    .send_response(&RpcResponse {
                        id: req.id,
                        ok: true,
                        error: None,
                        data: Some(data),
                    })
                    .await
                    .expect("send legacy json resp");
            }
        }
    });

    let stream = initiator
        .open_tcp(CONTROL_RPC_RULE_IDX)
        .await
        .expect("open control rpc stream");
    let mut client = RpcClient::new(stream);

    let got_chunk = client
        .read_chunk("/legacy.bin", 0, 1024)
        .await
        .expect("read_chunk fallback");
    assert_eq!(got_chunk.bytes, fake_chunk);
    assert!(got_chunk.eof);

    let got_thumb = client
        .thumbnail("/legacy.jpg", 160)
        .await
        .expect("thumbnail fallback");
    assert_eq!(got_thumb.mime, "image/jpeg");
    assert_eq!(got_thumb.bytes, fake_jpeg);
    assert_eq!(got_thumb.width, 160);
    assert_eq!(got_thumb.height, 90);

    client.close().await;
    initiator.close().await;
    responder.close().await;
    let _ = tokio::time::timeout(Duration::from_secs(2), server_task).await;
}
