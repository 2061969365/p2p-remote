//! Integration, security, throughput, and fault-injection tests for `p2p-tunnel`.

use std::collections::{HashMap, HashSet};
use std::io::Result as IoResult;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use p2p_tunnel::crypto::{decode_psk_base64, generate_psk_base64, CryptoError, HandshakeState};
use p2p_tunnel::frame::MAX_STREAM_CHUNK;
use p2p_tunnel::{
    in_memory_pair, run_guest_forwarder, run_host_forwarder, FaultConfig, ForwardProto,
    ForwardRule, IncomingStreamEvent, TunnelConfig, TunnelSession, TunnelTransport, UdpTransport,
};
use rand::rngs::StdRng;
use rand::{RngCore, SeedableRng};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::{mpsc, watch};

fn test_psk(seed_byte: u8) -> [u8; 32] {
    [seed_byte; 32]
}

fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

fn random_bytes(len: usize, seed: u64) -> Vec<u8> {
    let mut rng = StdRng::seed_from_u64(seed);
    let mut buf = vec![0u8; len];
    rng.fill_bytes(&mut buf);
    buf
}

fn base_config(psk: [u8; 32]) -> TunnelConfig {
    TunnelConfig {
        psk,
        handshake_timeout: Duration::from_secs(5),
        heartbeat_interval: Duration::from_millis(80),
        idle_timeout: Duration::from_secs(10),
        rto_ms: 40,
        min_rto_ms: 20,
        max_rto_ms: 3000,
        send_window_bytes: 256 * 1024,
        udp_fec_k: 0,
        ..TunnelConfig::default()
    }
}

async fn establish_in_memory_pair(
    psk: [u8; 32],
    fault_ab: FaultConfig,
    fault_ba: FaultConfig,
) -> (
    Arc<TunnelSession>,
    mpsc::Receiver<IncomingStreamEvent>,
    Arc<TunnelSession>,
    mpsc::Receiver<IncomingStreamEvent>,
) {
    let (a, b) = in_memory_pair(fault_ab, fault_ba);
    let t_a: Arc<dyn TunnelTransport> = Arc::new(a);
    let t_b: Arc<dyn TunnelTransport> = Arc::new(b);
    let cfg_a = base_config(psk);
    let cfg_b = base_config(psk);

    let (init_res, resp_res) = tokio::join!(
        TunnelSession::connect_initiator(t_a, cfg_a),
        TunnelSession::accept_responder(t_b, cfg_b),
    );
    let (init_sess, init_rx) = init_res.expect("initiator handshake failed");
    let (resp_sess, resp_rx) = resp_res.expect("responder handshake failed");
    (Arc::new(init_sess), init_rx, Arc::new(resp_sess), resp_rx)
}

#[tokio::test]
async fn wrong_psk_rejected() {
    let psk_a = decode_psk_base64(&generate_psk_base64()).expect("decode psk a");
    let psk_b = decode_psk_base64(&generate_psk_base64()).expect("decode psk b");
    assert_ne!(psk_a, psk_b);

    let (a, b) = in_memory_pair(FaultConfig::default(), FaultConfig::default());
    let t_a: Arc<dyn TunnelTransport> = Arc::new(a);
    let t_b: Arc<dyn TunnelTransport> = Arc::new(b);

    let mut cfg_a = base_config(psk_a);
    let mut cfg_b = base_config(psk_b);
    cfg_a.handshake_timeout = Duration::from_millis(450);
    cfg_b.handshake_timeout = Duration::from_millis(450);

    let (init_res, resp_res) = tokio::join!(
        TunnelSession::connect_initiator(t_a, cfg_a),
        TunnelSession::accept_responder(t_b, cfg_b),
    );

    assert!(
        init_res.is_err(),
        "initiator must reject wrong PSK handshake"
    );
    assert!(
        resp_res.is_err(),
        "responder must reject wrong PSK handshake"
    );
}

#[test]
fn tampered_and_replayed_packet_rejected() {
    let psk = test_psk(0x5A);
    let init = HandshakeState::new_initiator(psk);
    let resp = HandshakeState::new_responder(psk);

    let init_pkt = init.build_init();
    let (resp_pkt, mut resp_cipher) = resp.handle_init(&init_pkt).expect("handle_init");
    let mut init_cipher = init.handle_resp(&resp_pkt).expect("handle_resp");

    let plaintext = b"hello sunshine control frame";
    let sealed = init_cipher.seal(plaintext).expect("seal");

    // Tampered ciphertext byte must fail AEAD verification.
    let mut tampered = sealed.clone();
    let last = tampered.len() - 1;
    tampered[last] ^= 0x01;
    assert!(matches!(
        resp_cipher.open(&tampered),
        Err(CryptoError::DecryptFailed)
    ));

    // Tampered header (AAD) byte must also fail AEAD verification.
    let mut tampered_aad = sealed.clone();
    tampered_aad[7] ^= 0xFF;
    assert!(resp_cipher.open(&tampered_aad).is_err());

    // Original untouched packet must still decrypt (replay window updated only on success).
    let (seq, opened) = resp_cipher.open(&sealed).expect("valid packet open");
    assert_eq!(seq, 1);
    assert_eq!(opened, plaintext);

    // Exact replay of the accepted packet must be rejected.
    assert!(matches!(
        resp_cipher.open(&sealed),
        Err(CryptoError::ReplayDetected)
    ));
}

#[tokio::test]
async fn loopback_tcp_echo_and_1mib_sha256() {
    let (client_sess, _client_rx, server_sess, mut server_rx) = establish_in_memory_pair(
        test_psk(0x11),
        FaultConfig::default(),
        FaultConfig::default(),
    )
    .await;

    // Server accepts any number of incoming streams and echoes them back verbatim.
    let echo_task = tokio::spawn(async move {
        while let Some(event) = server_rx.recv().await {
            if let IncomingStreamEvent::TcpOpen { mut stream, .. } = event {
                tokio::spawn(async move {
                    while let Some(chunk) = stream.recv().await {
                        if stream.send(&chunk).await.is_err() {
                            break;
                        }
                    }
                    stream.close().await;
                });
            }
        }
    });

    // 1 MiB random payload on stream 0.
    let payload = random_bytes(1024 * 1024, 0xCAFE_BABE);
    let expected_hash = sha256_hex(&payload);

    let big_client = client_sess.clone();
    let big_payload = payload.clone();
    let big_task = tokio::spawn(async move {
        let mut s = big_client.open_tcp(0).await.expect("open 1MiB stream");
        let send_data = big_payload.clone();
        // Send and receive concurrently to avoid backpressure deadlock on full window.
        let mut received = Vec::with_capacity(send_data.len());
        let mut offset = 0usize;
        // Keep send/recv roughly balanced so a finite receive window does not
        // deadlock a single-stream echo application.
        let step = MAX_STREAM_CHUNK;
        let mut closed = false;
        loop {
            if !closed && offset < send_data.len() {
                let end = (offset + step).min(send_data.len());
                s.send(&send_data[offset..end]).await.expect("send chunk");
                offset = end;
                if offset == send_data.len() {
                    s.close().await;
                    closed = true;
                }
            }
            if received.len() == send_data.len() {
                break;
            }
            let wait_ms = if closed { 5000 } else { 5 };
            match tokio::time::timeout(Duration::from_millis(wait_ms), s.recv()).await {
                Ok(Some(chunk)) => received.extend_from_slice(&chunk),
                Ok(None) => break,
                Err(_) if !closed => continue,
                Err(_) => panic!(
                    "timed out waiting for echoed bytes ({}/{})",
                    received.len(),
                    send_data.len()
                ),
            }
        }
        assert_eq!(received.len(), send_data.len());
        assert_eq!(sha256_hex(&received), expected_hash);
    });

    // Concurrent smaller streams exercising multiplexing.
    let mut small_tasks = Vec::new();
    for i in 0..4u64 {
        let c = client_sess.clone();
        small_tasks.push(tokio::spawn(async move {
            let mut s = c.open_tcp(0).await.expect("open small stream");
            let msg = random_bytes(48 * 1024, 100 + i);
            let want = sha256_hex(&msg);
            s.send(&msg).await.expect("send small");
            s.close().await;
            let mut got = Vec::with_capacity(msg.len());
            while let Some(chunk) = s.recv().await {
                got.extend_from_slice(&chunk);
            }
            assert_eq!(got.len(), msg.len());
            assert_eq!(sha256_hex(&got), want);
        }));
    }

    tokio::time::timeout(Duration::from_secs(20), big_task)
        .await
        .expect("1MiB test timed out")
        .expect("1MiB task panicked");
    for t in small_tasks {
        tokio::time::timeout(Duration::from_secs(10), t)
            .await
            .expect("small stream timed out")
            .expect("small stream panicked");
    }

    client_sess.close().await;
    server_sess.close().await;
    echo_task.abort();
}

#[tokio::test]
async fn tcp_zero_window_backpressure_blocks_sender_until_app_consumes() {
    let psk = test_psk(0x12);
    let (a, b) = in_memory_pair(FaultConfig::default(), FaultConfig::default());
    let t_a: Arc<dyn TunnelTransport> = Arc::new(a);
    let t_b: Arc<dyn TunnelTransport> = Arc::new(b);

    const WINDOW_CHUNKS: usize = 4;
    const TOTAL_CHUNKS: usize = 16;
    let window = MAX_STREAM_CHUNK * WINDOW_CHUNKS;
    let cfg = TunnelConfig {
        psk,
        handshake_timeout: Duration::from_secs(5),
        heartbeat_interval: Duration::from_secs(60),
        idle_timeout: Duration::from_secs(30),
        rto_ms: 40,
        min_rto_ms: 20,
        max_rto_ms: 3000,
        send_window_bytes: window,
        udp_fec_k: 0,
        ..TunnelConfig::default()
    };
    let (init_res, resp_res) = tokio::join!(
        TunnelSession::connect_initiator(t_a, cfg.clone()),
        TunnelSession::accept_responder(t_b, cfg),
    );
    let (client_sess, _client_rx) = init_res.expect("initiator handshake failed");
    let (server_sess, mut server_rx) = resp_res.expect("responder handshake failed");

    let payload: Vec<u8> = (0..MAX_STREAM_CHUNK * TOTAL_CHUNKS)
        .map(|i| ((i * 13 + 7) % 251) as u8)
        .collect();

    let mut client_stream = client_sess.open_tcp(0).await.expect("open tcp stream");
    let mut server_stream = match server_rx.recv().await {
        Some(IncomingStreamEvent::TcpOpen { stream, .. }) => stream,
        _ => panic!("expected TcpOpen event"),
    };

    let sent_chunks = Arc::new(AtomicUsize::new(0));
    let sender_sent_chunks = sent_chunks.clone();
    let sender_payload = payload.clone();
    let sender = tokio::spawn(async move {
        for (idx, chunk) in sender_payload.chunks(MAX_STREAM_CHUNK).enumerate() {
            client_stream
                .send(chunk)
                .await
                .expect("send chunk over tunnel");
            sender_sent_chunks.store(idx + 1, Ordering::SeqCst);
        }
        client_stream.close().await;
        client_stream
    });

    let fill_deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while sent_chunks.load(Ordering::SeqCst) < WINDOW_CHUNKS
        && tokio::time::Instant::now() < fill_deadline
    {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        sent_chunks.load(Ordering::SeqCst),
        WINDOW_CHUNKS,
        "sender should fill exactly the advertised receive window"
    );
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(
        sent_chunks.load(Ordering::SeqCst),
        WINDOW_CHUNKS,
        "sender must stay blocked while receiver app consumes nothing"
    );
    assert!(
        !sender.is_finished(),
        "send task must not complete while zero-window backpressure holds"
    );

    let mut received = Vec::with_capacity(payload.len());
    let drain_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while received.len() < payload.len() {
        match tokio::time::timeout_at(drain_deadline, server_stream.recv()).await {
            Ok(Some(chunk)) => received.extend_from_slice(&chunk),
            Ok(None) => panic!(
                "unexpected EOF after {} of {} bytes",
                received.len(),
                payload.len()
            ),
            Err(_) => panic!(
                "timed out draining stream after {} of {} bytes",
                received.len(),
                payload.len()
            ),
        }
    }
    assert_eq!(received, payload, "backpressured payload must be intact");
    let eof = tokio::time::timeout(Duration::from_secs(2), server_stream.recv())
        .await
        .expect("timed out waiting for EOF");
    assert!(eof.is_none(), "expected EOF after FIN");

    let _sender_stream = sender.await.expect("sender task panicked");
    client_sess.close().await;
    server_sess.close().await;
}

#[tokio::test]
async fn tcp_and_udp_under_15pct_loss_reorder_dup() {
    let fault_ab = FaultConfig {
        loss_rate: 0.15,
        reorder_rate: 0.10,
        dup_rate: 0.10,
        delay_ms: 2,
        jitter_ms: 0,
        seed: 42,
    };
    let fault_ba = FaultConfig {
        loss_rate: 0.15,
        reorder_rate: 0.10,
        dup_rate: 0.10,
        delay_ms: 2,
        jitter_ms: 0,
        seed: 99,
    };

    let (client_sess, _client_rx, server_sess, mut server_rx) =
        establish_in_memory_pair(test_psk(0x22), fault_ab, fault_ba).await;

    let tcp_payload = random_bytes(128 * 1024, 0xDEAD_BEEF);
    let expected_hash = sha256_hex(&tcp_payload);
    let expected_len = tcp_payload.len();

    let (tcp_done_tx, tcp_done_rx) = tokio::sync::oneshot::channel();
    let (udp_tx, mut udp_rx) = mpsc::channel::<Vec<u8>>(200);

    let recv_task = tokio::spawn(async move {
        let mut tcp_done_tx = Some(tcp_done_tx);
        while let Some(event) = server_rx.recv().await {
            match event {
                IncomingStreamEvent::TcpOpen { mut stream, .. } => {
                    let done = tcp_done_tx.take();
                    tokio::spawn(async move {
                        let mut got = Vec::with_capacity(expected_len);
                        while let Some(chunk) = stream.recv().await {
                            got.extend_from_slice(&chunk);
                        }
                        if let Some(tx) = done {
                            let _ = tx.send(got);
                        }
                    });
                }
                IncomingStreamEvent::UdpData { channel_id, data } => {
                    assert_eq!(channel_id, 7);
                    let _ = udp_tx.send(data).await;
                }
            }
        }
    });

    // Send reliable TCP stream AND unordered UDP datagrams concurrently under heavy loss/reorder/dup.
    let udp_client = client_sess.clone();
    let udp_sender = tokio::spawn(async move {
        for seq in 0u32..100 {
            let mut pkt = seq.to_be_bytes().to_vec();
            pkt.extend_from_slice(b"video-frame-payload");
            udp_client.send_udp(7, &pkt).await.expect("send udp");
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    });

    let mut stream = client_sess.open_tcp(0).await.expect("open tcp under loss");
    stream
        .send(&tcp_payload)
        .await
        .expect("send tcp under loss");
    stream.close().await;

    let received_tcp = tokio::time::timeout(Duration::from_secs(20), tcp_done_rx)
        .await
        .expect("reliable TCP timed out under 15% loss")
        .expect("tcp recv channel dropped");

    assert_eq!(received_tcp.len(), expected_len);
    assert_eq!(sha256_hex(&received_tcp), expected_hash);

    udp_sender.await.expect("udp sender panicked");

    let mut seen_udp = HashSet::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while let Ok(Some(pkt)) = tokio::time::timeout_at(deadline, udp_rx.recv()).await {
        assert!(pkt.len() >= 4);
        let seq = u32::from_be_bytes(pkt[..4].try_into().unwrap());
        assert!(seq < 100);
        seen_udp.insert(seq);
    }

    // With 15% loss and 10% dup, the vast majority of datagrams must arrive cleanly without blocking TCP.
    assert!(
        seen_udp.len() >= 50,
        "expected >=50 unique UDP datagrams, got {}",
        seen_udp.len()
    );

    let stats = client_sess.stats().await;
    assert!(
        stats.retransmits > 0,
        "expected TCP retransmissions under 15% loss"
    );

    client_sess.close().await;
    server_sess.close().await;
    recv_task.abort();
}

#[tokio::test]
async fn real_udp_loopback_forwarders_tcp_and_udp() {
    let psk = test_psk(0x33);

    // Local TCP echo server (simulates Sunshine TCP port).
    let tcp_target_listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind tcp echo");
    let tcp_target_addr = tcp_target_listener.local_addr().expect("tcp echo addr");
    let tcp_echo_task = tokio::spawn(async move {
        while let Ok((mut sock, _)) = tcp_target_listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                while let Ok(n) = sock.read(&mut buf).await {
                    if n == 0 || sock.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
            });
        }
    });

    // Local UDP echo server (simulates Sunshine UDP port).
    let udp_target_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.expect("bind udp echo"));
    let udp_target_addr = udp_target_sock.local_addr().expect("udp echo addr");
    let udp_echo_sock = udp_target_sock.clone();
    let udp_echo_task = tokio::spawn(async move {
        let mut buf = [0u8; 4096];
        while let Ok((n, src)) = udp_echo_sock.recv_from(&mut buf).await {
            let _ = udp_echo_sock.send_to(&buf[..n], src).await;
        }
    });

    // Real loopback UDP sockets for the encrypted tunnel.
    let guest_udp = Arc::new(
        UdpSocket::bind("127.0.0.1:0")
            .await
            .expect("bind guest udp"),
    );
    let host_udp = Arc::new(UdpSocket::bind("127.0.0.1:0").await.expect("bind host udp"));
    let guest_udp_addr = guest_udp.local_addr().expect("guest udp addr");
    let host_udp_addr = host_udp.local_addr().expect("host udp addr");

    let guest_transport: Arc<dyn TunnelTransport> =
        Arc::new(UdpTransport::single(guest_udp, host_udp_addr));
    let host_transport: Arc<dyn TunnelTransport> =
        Arc::new(UdpTransport::single(host_udp, guest_udp_addr));

    let (guest_res, host_res) = tokio::join!(
        TunnelSession::connect_initiator(guest_transport, base_config(psk)),
        TunnelSession::accept_responder(host_transport, base_config(psk)),
    );
    let (guest_sess, guest_rx) = guest_res.expect("guest session failed");
    let (host_sess, host_rx) = host_res.expect("host session failed");
    let guest_sess = Arc::new(guest_sess);
    let host_sess = Arc::new(host_sess);

    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let host_rules = vec![
        ForwardRule {
            proto: ForwardProto::Tcp,
            listen: "127.0.0.1:0".to_string(),
            target: tcp_target_addr.to_string(),
            rule_idx: 0,
        },
        ForwardRule {
            proto: ForwardProto::Udp,
            listen: "127.0.0.1:0".to_string(),
            target: udp_target_addr.to_string(),
            rule_idx: 1,
        },
    ];
    let guest_rules = vec![
        ForwardRule {
            proto: ForwardProto::Tcp,
            listen: "127.0.0.1:0".to_string(),
            target: tcp_target_addr.to_string(),
            rule_idx: 0,
        },
        ForwardRule {
            proto: ForwardProto::Udp,
            listen: "127.0.0.1:0".to_string(),
            target: udp_target_addr.to_string(),
            rule_idx: 1,
        },
    ];

    let host_fwd_task = tokio::spawn(run_host_forwarder(
        host_sess.clone(),
        host_rx,
        host_rules,
        shutdown_rx.clone(),
    ));
    let bound_addrs = run_guest_forwarder(guest_sess.clone(), guest_rx, guest_rules, shutdown_rx)
        .await
        .expect("guest forwarder bind failed");
    let guest_tcp_listen = bound_addrs[0];
    let guest_udp_listen = bound_addrs[1];

    // Exercise forwarded TCP echo.
    let mut client_tcp = tokio::net::TcpStream::connect(guest_tcp_listen)
        .await
        .expect("connect guest tcp forwarder");
    let tcp_msg = b"GET /serverinfo HTTP/1.1\r\nHost: sunshine\r\n\r\n";
    client_tcp
        .write_all(tcp_msg)
        .await
        .expect("write guest tcp");
    let mut tcp_reply = vec![0u8; tcp_msg.len()];
    tokio::time::timeout(
        Duration::from_secs(5),
        client_tcp.read_exact(&mut tcp_reply),
    )
    .await
    .expect("tcp echo timed out")
    .expect("read guest tcp");
    assert_eq!(tcp_reply.as_slice(), tcp_msg);

    // Exercise forwarded UDP echo.
    let client_udp = UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("bind client udp");
    let udp_msg = b"moonlight-rtp-ping-packet";
    client_udp
        .send_to(udp_msg, guest_udp_listen)
        .await
        .expect("send guest udp");
    let mut udp_buf = [0u8; 2048];
    let (n, _) = tokio::time::timeout(Duration::from_secs(5), client_udp.recv_from(&mut udp_buf))
        .await
        .expect("udp echo timed out")
        .expect("recv guest udp");
    assert_eq!(&udp_buf[..n], udp_msg);

    let _ = shutdown_tx.send(true);
    let _ = tokio::time::timeout(Duration::from_secs(2), host_fwd_task).await;
    guest_sess.close().await;
    host_sess.close().await;
    tcp_echo_task.abort();
    udp_echo_task.abort();
}

#[tokio::test]
async fn heartbeat_updates_rtt_and_clean_close() {
    let mut cfg = base_config(test_psk(0x44));
    cfg.heartbeat_interval = Duration::from_millis(50);

    let (a, b) = in_memory_pair(
        FaultConfig {
            delay_ms: 5,
            ..FaultConfig::default()
        },
        FaultConfig {
            delay_ms: 5,
            ..FaultConfig::default()
        },
    );
    let t_a: Arc<dyn TunnelTransport> = Arc::new(a);
    let t_b: Arc<dyn TunnelTransport> = Arc::new(b);

    let (init_res, resp_res) = tokio::join!(
        TunnelSession::connect_initiator(t_a, cfg.clone()),
        TunnelSession::accept_responder(t_b, cfg),
    );
    let (init_sess, _init_rx) = init_res.expect("init session");
    let (resp_sess, _resp_rx) = resp_res.expect("resp session");

    let mut rtt_observed = false;
    for _ in 0..40 {
        let stats = init_sess.stats().await;
        if stats.rtt_ms.is_some() {
            rtt_observed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(rtt_observed, "expected heartbeat to populate stats.rtt_ms");

    init_sess.close().await;
    resp_sess.close().await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!init_sess.stats().await.established);
}

async fn establish_170ms_pair(
    psk: [u8; 32],
    loss_rate: f64,
    seed_ab: u64,
    seed_ba: u64,
) -> (
    Arc<TunnelSession>,
    mpsc::Receiver<IncomingStreamEvent>,
    Arc<TunnelSession>,
    mpsc::Receiver<IncomingStreamEvent>,
) {
    let fault_ab = FaultConfig {
        delay_ms: 85,
        loss_rate,
        seed: seed_ab,
        ..FaultConfig::default()
    };
    let fault_ba = FaultConfig {
        delay_ms: 85,
        loss_rate,
        seed: seed_ba,
        ..FaultConfig::default()
    };
    let (a, b) = in_memory_pair(fault_ab, fault_ba);
    let t_a: Arc<dyn TunnelTransport> = Arc::new(a);
    let t_b: Arc<dyn TunnelTransport> = Arc::new(b);
    let cfg_a = TunnelConfig {
        psk,
        ..TunnelConfig::default()
    };
    let cfg_b = TunnelConfig {
        psk,
        ..TunnelConfig::default()
    };

    let (init_res, resp_res) = tokio::join!(
        TunnelSession::connect_initiator(t_a, cfg_a),
        TunnelSession::accept_responder(t_b, cfg_b),
    );
    let (init_sess, init_rx) = init_res.expect("initiator 170ms handshake failed");
    let (resp_sess, resp_rx) = resp_res.expect("responder 170ms handshake failed");
    (Arc::new(init_sess), init_rx, Arc::new(resp_sess), resp_rx)
}

#[tokio::test]
async fn adaptive_rto_avoids_spurious_retransmits_on_170ms_link() {
    let (client_sess, _client_rx, server_sess, mut server_rx) =
        establish_170ms_pair(test_psk(0x66), 0.0, 1, 2).await;

    let payload = random_bytes(128 * 1024, 0x1700_0001);
    let expected_hash = sha256_hex(&payload);
    let expected_len = payload.len();

    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    let recv_task = tokio::spawn(async move {
        if let Some(IncomingStreamEvent::TcpOpen { mut stream, .. }) = server_rx.recv().await {
            let mut got = Vec::with_capacity(expected_len);
            while let Some(chunk) = stream.recv().await {
                got.extend_from_slice(&chunk);
            }
            let _ = done_tx.send(got);
        }
    });

    let mut stream = client_sess.open_tcp(0).await.expect("open tcp on 170ms");
    stream.send(&payload).await.expect("send 128KiB on 170ms");
    stream.close().await;

    let received = tokio::time::timeout(Duration::from_secs(20), done_rx)
        .await
        .expect("170ms zero-loss transfer timed out")
        .expect("recv channel dropped");

    assert_eq!(received.len(), expected_len);
    assert_eq!(sha256_hex(&received), expected_hash);

    let stats = client_sess.stats().await;
    let current_rto_ms = stats
        .current_rto_ms
        .expect("current_rto_ms should be populated");
    println!(
        "170ms zero-loss: retransmits={}, rtt_ms={:?}, current_rto_ms={:.2}",
        stats.retransmits, stats.rtt_ms, current_rto_ms
    );
    assert!(
        stats.retransmits <= 2,
        "expected <= 2 retransmits on 170ms zero-loss link, got {}",
        stats.retransmits
    );
    assert!(
        current_rto_ms >= 170.0,
        "expected current_rto_ms >= 170.0 on 170ms link, got {current_rto_ms}"
    );

    client_sess.close().await;
    server_sess.close().await;
    recv_task.abort();
}

#[tokio::test]
async fn adaptive_rto_recovers_under_15pct_loss_at_170ms_rtt() {
    let (client_sess, _client_rx, server_sess, mut server_rx) =
        establish_170ms_pair(test_psk(0x77), 0.15, 17, 29).await;

    let payload = random_bytes(64 * 1024, 0x1700_0015);
    let expected_hash = sha256_hex(&payload);
    let expected_len = payload.len();

    let (done_tx, done_rx) = tokio::sync::oneshot::channel();
    let recv_task = tokio::spawn(async move {
        if let Some(IncomingStreamEvent::TcpOpen { mut stream, .. }) = server_rx.recv().await {
            let mut got = Vec::with_capacity(expected_len);
            while let Some(chunk) = stream.recv().await {
                got.extend_from_slice(&chunk);
            }
            let _ = done_tx.send(got);
        }
    });

    let mut stream = client_sess
        .open_tcp(0)
        .await
        .expect("open tcp on 170ms 15% loss");
    stream
        .send(&payload)
        .await
        .expect("send 64KiB on 170ms 15% loss");
    stream.close().await;

    let received = tokio::time::timeout(Duration::from_secs(30), done_rx)
        .await
        .expect("170ms 15% loss transfer timed out")
        .expect("recv channel dropped");

    assert_eq!(received.len(), expected_len);
    assert_eq!(sha256_hex(&received), expected_hash);

    let stats = client_sess.stats().await;
    println!(
        "170ms 15% loss: retransmits={}, rtt_ms={:?}, current_rto_ms={:?}",
        stats.retransmits, stats.rtt_ms, stats.current_rto_ms
    );
    assert!(
        stats.retransmits > 0,
        "expected retransmits > 0 under 15% loss at 170ms RTT"
    );

    client_sess.close().await;
    server_sess.close().await;
    recv_task.abort();
}

struct DropOnePerGroupTransport {
    inner: Arc<dyn TunnelTransport>,
    enabled: Arc<AtomicBool>,
    counter: AtomicUsize,
}

impl TunnelTransport for DropOnePerGroupTransport {
    fn send<'a>(&'a self, data: &'a [u8]) -> p2p_tunnel::transport::BoxFuture<'a, IoResult<()>> {
        Box::pin(async move {
            if self.enabled.load(Ordering::SeqCst) {
                let idx = self.counter.fetch_add(1, Ordering::SeqCst);
                let group = idx / 5;
                let pos = idx % 5;
                // Drop exactly one of the 4 UdpData frames per group (varying slot 0..4),
                // never dropping the 5th frame (UdpFec parity).
                if pos == group % 4 {
                    return Ok(());
                }
            }
            self.inner.send(data).await
        })
    }

    fn send_to<'a>(
        &'a self,
        data: &'a [u8],
        addr: SocketAddr,
    ) -> p2p_tunnel::transport::BoxFuture<'a, IoResult<()>> {
        self.inner.send_to(data, addr)
    }

    fn recv<'a>(
        &'a self,
    ) -> p2p_tunnel::transport::BoxFuture<'a, IoResult<(Vec<u8>, Option<SocketAddr>)>> {
        self.inner.recv()
    }

    fn peer_addr(&self) -> Option<SocketAddr> {
        self.inner.peer_addr()
    }

    fn set_peer_addr(&self, addr: SocketAddr) {
        self.inner.set_peer_addr(addr);
    }
}

#[tokio::test]
async fn udp_fec_recovers_single_drop_per_group_with_exact_payload() {
    let psk = test_psk(0x88);
    let (a, b) = in_memory_pair(FaultConfig::default(), FaultConfig::default());
    let drop_enabled = Arc::new(AtomicBool::new(false));
    let t_a: Arc<dyn TunnelTransport> = Arc::new(DropOnePerGroupTransport {
        inner: Arc::new(a),
        enabled: drop_enabled.clone(),
        counter: AtomicUsize::new(0),
    });
    let t_b: Arc<dyn TunnelTransport> = Arc::new(b);

    let mut cfg_a = base_config(psk);
    cfg_a.heartbeat_interval = Duration::from_secs(60);
    cfg_a.udp_fec_k = 4;
    let mut cfg_b = base_config(psk);
    cfg_b.heartbeat_interval = Duration::from_secs(60);
    cfg_b.udp_fec_k = 4;

    let (init_res, resp_res) = tokio::join!(
        TunnelSession::connect_initiator(t_a, cfg_a),
        TunnelSession::accept_responder(t_b, cfg_b),
    );
    let (client_sess, _client_rx) = init_res.expect("initiator handshake failed");
    let (server_sess, mut server_rx) = resp_res.expect("responder handshake failed");

    // Wait for initial heartbeat RTT probe to finish so only UDP frames pass through the dropper.
    let mut rtt_ready = false;
    for _ in 0..40 {
        if client_sess.stats().await.rtt_ms.is_some() {
            rtt_ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert!(rtt_ready, "initial heartbeat RTT should complete");

    const TOTAL_PACKETS: usize = 40;
    const CHANNEL_ID: u16 = 42;
    let mut expected: HashMap<u32, Vec<u8>> = HashMap::new();
    for i in 0..TOTAL_PACKETS {
        let len = match i % 5 {
            0 => 17,
            1 => 253,
            2 => 640,
            3 => 1200,
            _ => 4,
        };
        let mut payload = random_bytes(len, 0xFEC0_0000 + i as u64);
        payload[..4].copy_from_slice(&(i as u32).to_be_bytes());
        expected.insert(i as u32, payload);
    }

    let (udp_tx, mut udp_rx) = mpsc::channel::<Vec<u8>>(128);
    let recv_task = tokio::spawn(async move {
        while let Some(event) = server_rx.recv().await {
            if let IncomingStreamEvent::UdpData { channel_id, data } = event {
                assert_eq!(channel_id, CHANNEL_ID);
                let _ = udp_tx.send(data).await;
            }
        }
    });

    drop_enabled.store(true, Ordering::SeqCst);
    for i in 0..TOTAL_PACKETS {
        let payload = &expected[&(i as u32)];
        client_sess
            .send_udp(CHANNEL_ID, payload)
            .await
            .expect("send udp");
    }

    let mut received: HashMap<u32, Vec<u8>> = HashMap::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while received.len() < TOTAL_PACKETS {
        match tokio::time::timeout_at(deadline, udp_rx.recv()).await {
            Ok(Some(pkt)) => {
                assert!(pkt.len() >= 4, "received truncated UDP payload");
                let idx = u32::from_be_bytes(pkt[..4].try_into().unwrap());
                assert!(
                    received.insert(idx, pkt).is_none(),
                    "duplicate UDP packet delivered for seq {idx}"
                );
            }
            Ok(None) => break,
            Err(_) => break,
        }
    }
    drop_enabled.store(false, Ordering::SeqCst);

    let tx_stats = client_sess.stats().await;
    let rx_stats = server_sess.stats().await;
    println!(
        "udp_fec_recovers_single_drop_per_group: received={}/{TOTAL_PACKETS}, udp_fec_sent={}, udp_fec_recovered={}",
        received.len(),
        tx_stats.udp_fec_sent,
        rx_stats.udp_fec_recovered
    );

    assert_eq!(
        received.len(),
        TOTAL_PACKETS,
        "expected 40/40 unique UDP payloads recovered"
    );
    for (idx, want) in &expected {
        let got = received.get(idx).expect("missing packet");
        assert_eq!(got, want, "payload mismatch for seq {idx}");
    }
    assert!(
        tx_stats.udp_fec_sent >= 10,
        "expected udp_fec_sent >= 10, got {}",
        tx_stats.udp_fec_sent
    );
    assert_eq!(
        rx_stats.udp_fec_recovered, 10,
        "expected udp_fec_recovered == 10, got {}",
        rx_stats.udp_fec_recovered
    );

    client_sess.close().await;
    server_sess.close().await;
    recv_task.abort();
}

#[tokio::test]
async fn udp_fec_improves_delivery_under_15pct_loss() {
    let psk = test_psk(0x99);
    let fault_ab = FaultConfig {
        loss_rate: 0.15,
        delay_ms: 1,
        seed: 2026,
        ..FaultConfig::default()
    };
    let fault_ba = FaultConfig {
        loss_rate: 0.0,
        delay_ms: 1,
        seed: 2027,
        ..FaultConfig::default()
    };
    let (a, b) = in_memory_pair(fault_ab, fault_ba);
    let t_a: Arc<dyn TunnelTransport> = Arc::new(a);
    let t_b: Arc<dyn TunnelTransport> = Arc::new(b);

    let mut cfg_a = base_config(psk);
    cfg_a.udp_fec_k = 4;
    let mut cfg_b = base_config(psk);
    cfg_b.udp_fec_k = 4;

    let (init_res, resp_res) = tokio::join!(
        TunnelSession::connect_initiator(t_a, cfg_a),
        TunnelSession::accept_responder(t_b, cfg_b),
    );
    let (client_sess, _client_rx) = init_res.expect("initiator handshake failed");
    let (server_sess, mut server_rx) = resp_res.expect("responder handshake failed");

    const TOTAL_PACKETS: usize = 200;
    const PACKET_LEN: usize = 1200;
    const CHANNEL_ID: u16 = 9;

    let (udp_tx, mut udp_rx) = mpsc::channel::<Vec<u8>>(256);
    let recv_task = tokio::spawn(async move {
        while let Some(event) = server_rx.recv().await {
            if let IncomingStreamEvent::UdpData { channel_id, data } = event {
                assert_eq!(channel_id, CHANNEL_ID);
                let _ = udp_tx.send(data).await;
            }
        }
    });

    let mut expected: HashMap<u32, Vec<u8>> = HashMap::new();
    for i in 0..TOTAL_PACKETS {
        let mut payload = vec![(i & 0xFF) as u8; PACKET_LEN];
        payload[..4].copy_from_slice(&(i as u32).to_be_bytes());
        client_sess
            .send_udp(CHANNEL_ID, &payload)
            .await
            .expect("send udp");
        expected.insert(i as u32, payload);
        tokio::time::sleep(Duration::from_millis(1)).await;
    }

    let mut seen: HashSet<u32> = HashSet::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while let Ok(Some(pkt)) = tokio::time::timeout_at(deadline, udp_rx.recv()).await {
        assert_eq!(pkt.len(), PACKET_LEN);
        let idx = u32::from_be_bytes(pkt[..4].try_into().unwrap());
        assert_eq!(&pkt, &expected[&idx], "corrupted UDP payload for seq {idx}");
        assert!(
            seen.insert(idx),
            "duplicate UDP packet delivered for seq {idx}"
        );
    }

    let tx_stats = client_sess.stats().await;
    let rx_stats = server_sess.stats().await;
    println!(
        "udp_fec_improves_delivery_under_15pct_loss: delivered={}/{TOTAL_PACKETS}, udp_fec_sent={}, udp_fec_recovered={}",
        seen.len(),
        tx_stats.udp_fec_sent,
        rx_stats.udp_fec_recovered
    );

    assert!(
        rx_stats.udp_fec_recovered > 0,
        "expected udp_fec_recovered > 0 under 15% loss"
    );
    assert!(
        seen.len() >= 176,
        "expected >= 176/200 unique UDP packets (>= 88%), got {}",
        seen.len()
    );

    client_sess.close().await;
    server_sess.close().await;
    recv_task.abort();
}

#[tokio::test]
async fn udp_fec_recovers_1392b_fragments_under_5pct_loss() {
    let psk = test_psk(0x9A);
    let fault_ab = FaultConfig {
        loss_rate: 0.05,
        seed: 2028,
        ..FaultConfig::default()
    };
    let (a, b) = in_memory_pair(fault_ab, FaultConfig::default());
    let t_a: Arc<dyn TunnelTransport> = Arc::new(a);
    let t_b: Arc<dyn TunnelTransport> = Arc::new(b);

    let mut cfg_a = base_config(psk);
    cfg_a.heartbeat_interval = Duration::from_secs(60);
    cfg_a.udp_fec_k = 4;
    let mut cfg_b = base_config(psk);
    cfg_b.heartbeat_interval = Duration::from_secs(60);
    cfg_b.udp_fec_k = 4;

    let (init_res, resp_res) = tokio::join!(
        TunnelSession::connect_initiator(t_a, cfg_a),
        TunnelSession::accept_responder(t_b, cfg_b),
    );
    let (client_sess, _client_rx) = init_res.expect("initiator handshake failed");
    let (server_sess, mut server_rx) = resp_res.expect("responder handshake failed");

    const TOTAL_PACKETS: usize = 320;
    const PACKET_LEN: usize = 1392;
    const CHANNEL_ID: u16 = 11;

    let (udp_tx, mut udp_rx) = mpsc::channel::<Vec<u8>>(512);
    let recv_task = tokio::spawn(async move {
        while let Some(event) = server_rx.recv().await {
            if let IncomingStreamEvent::UdpData { channel_id, data } = event {
                assert_eq!(channel_id, CHANNEL_ID);
                let _ = udp_tx.send(data).await;
            }
        }
    });

    for i in 0..TOTAL_PACKETS {
        let mut payload: Vec<u8> = (0..PACKET_LEN).map(|j| ((i * 7 + j) % 251) as u8).collect();
        payload[..4].copy_from_slice(&(i as u32).to_be_bytes());
        client_sess
            .send_udp(CHANNEL_ID, &payload)
            .await
            .expect("send fragmented udp");
        if i % 4 == 3 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }

    let mut seen: HashSet<u32> = HashSet::new();
    let mut deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while seen.len() < TOTAL_PACKETS {
        match tokio::time::timeout_at(deadline, udp_rx.recv()).await {
            Ok(Some(pkt)) => {
                assert_eq!(pkt.len(), PACKET_LEN, "corrupted 1392B datagram length");
                let idx = u32::from_be_bytes(pkt[..4].try_into().unwrap()) as usize;
                assert!(idx < TOTAL_PACKETS, "unexpected datagram index {idx}");
                let mut expected: Vec<u8> = (0..PACKET_LEN)
                    .map(|j| ((idx * 7 + j) % 251) as u8)
                    .collect();
                expected[..4].copy_from_slice(&(idx as u32).to_be_bytes());
                assert_eq!(pkt, expected, "payload mismatch for seq {idx}");
                assert!(seen.insert(idx as u32), "duplicate datagram seq {idx}");
                deadline = tokio::time::Instant::now() + Duration::from_millis(400);
            }
            _ => break,
        }
    }

    let tx_stats = client_sess.stats().await;
    let rx_stats = server_sess.stats().await;
    println!(
        "udp_fec_recovers_1392b_fragments_under_5pct_loss: delivered={}/{TOTAL_PACKETS}, udp_fec_sent={}, udp_fec_recovered={}",
        seen.len(),
        tx_stats.udp_fec_sent,
        rx_stats.udp_fec_recovered
    );
    assert!(
        tx_stats.udp_fec_sent >= TOTAL_PACKETS as u64,
        "expected one fragment parity frame per 1392B datagram"
    );
    assert!(
        rx_stats.udp_fec_recovered > 0,
        "expected fragment FEC to recover lost fragments under 5% loss"
    );
    assert!(
        seen.len() >= 304,
        "expected >= 304/320 (95%) 1392B datagrams with fragment FEC, got {}",
        seen.len()
    );

    client_sess.close().await;
    server_sess.close().await;
    recv_task.abort();
}

#[tokio::test]
async fn udp_forwarder_survives_unbound_target_before_server_binds() {
    // Pick an ephemeral unused localhost UDP port, then drop the socket so it is unbound.
    let temp_sock = UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("bind temp udp port");
    let target_addr = temp_sock.local_addr().expect("temp udp local_addr");
    drop(temp_sock);

    let (guest_sess, guest_rx, host_sess, host_rx) = establish_in_memory_pair(
        test_psk(0xAB),
        FaultConfig::default(),
        FaultConfig::default(),
    )
    .await;

    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let rules = vec![ForwardRule {
        proto: ForwardProto::Udp,
        listen: "127.0.0.1:0".to_string(),
        target: target_addr.to_string(),
        rule_idx: 0,
    }];

    let host_fwd_task = tokio::spawn(run_host_forwarder(
        host_sess.clone(),
        host_rx,
        rules.clone(),
        shutdown_rx.clone(),
    ));
    let bound_addrs = run_guest_forwarder(guest_sess.clone(), guest_rx, rules, shutdown_rx)
        .await
        .expect("guest forwarder bind failed");
    let guest_udp_listen = bound_addrs[0];

    let client_udp = UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("bind client udp");

    // Send 1 datagram while target is unbound (triggers WSAECONNRESET / 10054 on Windows).
    client_udp
        .send_to(b"early-before-bind", guest_udp_listen)
        .await
        .expect("send early udp datagram");
    tokio::time::sleep(Duration::from_millis(150)).await;

    // Now bind the real UDP echo server on that exact target port.
    let echo_sock = Arc::new(
        UdpSocket::bind(target_addr)
            .await
            .expect("bind udp echo server on target_addr"),
    );
    let echo_reader = echo_sock.clone();
    let echo_task = tokio::spawn(async move {
        let mut buf = [0u8; 2048];
        while let Ok((n, src)) = echo_reader.recv_from(&mut buf).await {
            let _ = echo_reader.send_to(&buf[..n], src).await;
        }
    });

    // Send 5 more datagrams and verify all 5 echo back with exact payload match.
    let mut recv_buf = [0u8; 2048];
    for i in 0..5u32 {
        let payload = format!("udp-after-bind-payload-{i}");
        client_udp
            .send_to(payload.as_bytes(), guest_udp_listen)
            .await
            .expect("send udp after bind");
        let (n, _) =
            tokio::time::timeout(Duration::from_secs(5), client_udp.recv_from(&mut recv_buf))
                .await
                .unwrap_or_else(|_| panic!("timed out waiting for echo #{i}"))
                .expect("recv echoed udp");
        assert_eq!(
            &recv_buf[..n],
            payload.as_bytes(),
            "payload mismatch on echo #{i}"
        );
    }

    let _ = shutdown_tx.send(true);
    let _ = tokio::time::timeout(Duration::from_secs(2), host_fwd_task).await;
    guest_sess.close().await;
    host_sess.close().await;
    echo_task.abort();
}

/// Simulates a stateful IPv6/IPv4 firewall in front of the responder:
/// drops all initiator→responder packets until the responder sends at least
/// one outbound packet to prime the pinhole.
struct StatefulFirewallTransport {
    inner: Arc<dyn TunnelTransport>,
    is_responder: bool,
    pinhole_open: Arc<AtomicBool>,
    dropped_inbound: Arc<AtomicUsize>,
}

impl TunnelTransport for StatefulFirewallTransport {
    fn send<'a>(&'a self, data: &'a [u8]) -> p2p_tunnel::transport::BoxFuture<'a, IoResult<()>> {
        Box::pin(async move {
            if self.is_responder {
                self.pinhole_open.store(true, Ordering::SeqCst);
            } else if !self.pinhole_open.load(Ordering::SeqCst) {
                self.dropped_inbound.fetch_add(1, Ordering::SeqCst);
                return Ok(());
            }
            self.inner.send(data).await
        })
    }

    fn send_to<'a>(
        &'a self,
        data: &'a [u8],
        addr: SocketAddr,
    ) -> p2p_tunnel::transport::BoxFuture<'a, IoResult<()>> {
        Box::pin(async move {
            if self.is_responder {
                self.pinhole_open.store(true, Ordering::SeqCst);
            } else if !self.pinhole_open.load(Ordering::SeqCst) {
                self.dropped_inbound.fetch_add(1, Ordering::SeqCst);
                return Ok(());
            }
            self.inner.send_to(data, addr).await
        })
    }

    fn recv<'a>(
        &'a self,
    ) -> p2p_tunnel::transport::BoxFuture<'a, IoResult<(Vec<u8>, Option<SocketAddr>)>> {
        self.inner.recv()
    }

    fn peer_addr(&self) -> Option<SocketAddr> {
        self.inner.peer_addr()
    }

    fn set_peer_addr(&self, addr: SocketAddr) {
        self.inner.set_peer_addr(addr);
    }
}

#[tokio::test]
async fn responder_primes_stateful_firewall_before_init() {
    let psk = test_psk(0xC5);
    let (a, b) = in_memory_pair(FaultConfig::default(), FaultConfig::default());
    let pinhole_open = Arc::new(AtomicBool::new(false));
    let dropped_inbound = Arc::new(AtomicUsize::new(0));

    let init_transport: Arc<dyn TunnelTransport> = Arc::new(StatefulFirewallTransport {
        inner: Arc::new(a),
        is_responder: false,
        pinhole_open: pinhole_open.clone(),
        dropped_inbound: dropped_inbound.clone(),
    });
    let resp_transport: Arc<dyn TunnelTransport> = Arc::new(StatefulFirewallTransport {
        inner: Arc::new(b),
        is_responder: true,
        pinhole_open: pinhole_open.clone(),
        dropped_inbound: dropped_inbound.clone(),
    });

    let init_cfg = base_config(psk);
    let resp_cfg = base_config(psk);

    let init_task = tokio::spawn(TunnelSession::connect_initiator(init_transport, init_cfg));
    // Give the initiator a head start so its first HandshakeInit hits the closed firewall.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let resp_task = tokio::spawn(TunnelSession::accept_responder(resp_transport, resp_cfg));

    let (init_sess, _init_rx) = tokio::time::timeout(Duration::from_secs(5), init_task)
        .await
        .expect("initiator handshake timed out")
        .expect("initiator task panicked")
        .expect("initiator handshake failed");
    let (resp_sess, mut resp_rx) = tokio::time::timeout(Duration::from_secs(5), resp_task)
        .await
        .expect("responder handshake timed out")
        .expect("responder task panicked")
        .expect("responder handshake failed");

    assert!(
        pinhole_open.load(Ordering::SeqCst),
        "responder must have sent at least one outbound packet to prime the firewall"
    );
    assert!(
        dropped_inbound.load(Ordering::SeqCst) >= 1,
        "expected firewall to drop unsolicited initiator packet before responder primed"
    );

    let echo_task = tokio::spawn(async move {
        if let Some(IncomingStreamEvent::TcpOpen { mut stream, .. }) = resp_rx.recv().await {
            while let Some(chunk) = stream.recv().await {
                if stream.send(&chunk).await.is_err() {
                    break;
                }
            }
            stream.close().await;
        }
    });

    let payload = b"stateful-firewall-pinhole-echo-check";
    let mut stream = init_sess.open_tcp(0).await.expect("open tcp stream");
    stream.send(payload).await.expect("send echo payload");
    stream.close().await;

    let mut received = Vec::with_capacity(payload.len());
    while let Some(chunk) = tokio::time::timeout(Duration::from_secs(5), stream.recv())
        .await
        .expect("timed out waiting for echo")
    {
        received.extend_from_slice(&chunk);
    }
    assert_eq!(received.as_slice(), payload);

    let init_stats = init_sess.stats().await;
    let resp_stats = resp_sess.stats().await;
    assert_eq!(
        init_stats.replay_drops, 0,
        "initiator replay_drops must be 0"
    );
    assert_eq!(
        init_stats.decrypt_drops, 0,
        "initiator decrypt_drops must be 0"
    );
    assert_eq!(
        resp_stats.replay_drops, 0,
        "responder replay_drops must be 0"
    );
    assert_eq!(
        resp_stats.decrypt_drops, 0,
        "responder decrypt_drops must be 0"
    );

    init_sess.close().await;
    resp_sess.close().await;
    echo_task.abort();
}
