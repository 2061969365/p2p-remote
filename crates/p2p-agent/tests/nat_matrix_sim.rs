//! Wave 20 Layer 1: deterministic multi-NAT and weak-network simulator.
//!
//! Every endpoint in this test uses a real loopback `tokio::net::UdpSocket`.
//! A symmetric NAT is modelled with an unadvertised "actual" mapping socket plus
//! one or more advertised STUN sockets that intentionally drop peer probes.  The
//! peer must discover the actual mapping through birthday-paradox spraying or
//! candidate learning, exactly as it does on a real CGNAT path.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use p2p_agent::session_manager::{prioritize_lan_candidates, should_initiate_punch};
use p2p_agent::{AgentConfig, SessionManager};
use p2p_core::constants::{
    NAT_CONE, NAT_LINEAR_SYMMETRIC, NAT_RANDOM_SYMMETRIC, REQUEST_MAGIC, RESPONSE_MAGIC,
};
use p2p_core::{select_mode, PunchConfig, PunchEngine, PunchResult};
use p2p_proto::{
    AgentToController, LinkPathKind, MemberConfig, NetworkConfig, PeerEndpointInfo,
    TransportPreference,
};
use p2p_tunnel::{
    in_memory_pair, FaultConfig, IncomingStreamEvent, TunnelConfig, TunnelSession, TunnelTransport,
    UdpTransport,
};
use sha2::{Digest, Sha256};
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, oneshot, Mutex};

static NEXT_PORT: AtomicU16 = AtomicU16::new(21000);
static NEXT_LOOPBACK_IP: AtomicU16 = AtomicU16::new(2);
static TEST_LOCK: Mutex<()> = Mutex::const_new(());

fn next_test_port() -> u16 {
    let port = NEXT_PORT.fetch_add(1, Ordering::Relaxed);
    if port > 30000 {
        NEXT_PORT.store(21000, Ordering::Relaxed);
        21000
    } else {
        port
    }
}

fn next_loopback_ip() -> Ipv4Addr {
    let n = NEXT_LOOPBACK_IP.fetch_add(1, Ordering::Relaxed);
    Ipv4Addr::new(127, 0, 0, 2 + (n % 250) as u8)
}

async fn bind_loopback_udp_in_test_range(ip: Ipv4Addr) -> (Arc<UdpSocket>, u16) {
    loop {
        let port = next_test_port();
        if let Ok(sock) = UdpSocket::bind((ip, port)).await {
            let bound = sock.local_addr().expect("bound UDP addr").port();
            return (Arc::new(sock), bound);
        }
    }
}

/// A real loopback UDP NAT endpoint.
///
/// `actual` is the mapping used for peer traffic.  `advertised` is what STUN
/// would report.  For a cone NAT they are the same socket; for a symmetric NAT
/// the advertised sockets are bound decoys that never forward peer traffic.
struct NatPeer {
    actual: Arc<UdpSocket>,
    advertised: Vec<SocketAddr>,
    _decoys: Vec<Arc<UdpSocket>>,
}

impl NatPeer {
    async fn cone() -> Self {
        let (actual, _port) = bind_loopback_udp_in_test_range(next_loopback_ip()).await;
        let advertised = vec![actual.local_addr().expect("actual addr")];
        Self {
            actual,
            advertised,
            _decoys: Vec::new(),
        }
    }

    /// Builds a symmetric NAT whose advertised STUN ports are offsets from the
    /// actual mapping port.  For example `[40, 44, 50, -30]` models the observed
    /// 5G CGNAT ports drifting in both directions around the peer mapping.
    async fn symmetric(offsets: &[i32]) -> Self {
        let ip = next_loopback_ip();
        loop {
            let (actual, actual_port) = bind_loopback_udp_in_test_range(ip).await;
            let mut decoys = Vec::with_capacity(offsets.len());
            let mut advertised = Vec::with_capacity(offsets.len());
            let mut ok = true;
            for offset in offsets {
                let port = i32::from(actual_port) + offset;
                if !(1024..=65535).contains(&port) {
                    ok = false;
                    break;
                }
                match UdpSocket::bind((ip, port as u16)).await {
                    Ok(sock) => {
                        let addr = sock.local_addr().expect("decoy addr");
                        decoys.push(Arc::new(sock));
                        advertised.push(addr);
                    }
                    Err(_) => {
                        ok = false;
                        break;
                    }
                }
            }
            if ok && !advertised.is_empty() {
                return Self {
                    actual,
                    advertised,
                    _decoys: decoys,
                };
            }
        }
    }

    fn actual_addr(&self) -> SocketAddr {
        self.actual.local_addr().expect("actual addr")
    }
}

fn nat_label(nat: i32) -> &'static str {
    match nat {
        NAT_CONE => "Cone",
        NAT_LINEAR_SYMMETRIC => "LinearSymmetric",
        NAT_RANDOM_SYMMETRIC => "RandomSymmetric",
        _ => "unknown",
    }
}

struct PairOutcome {
    a: PunchResult,
    b: PunchResult,
    elapsed: Duration,
    a_pairs: Vec<(Arc<UdpSocket>, SocketAddr)>,
    b_pairs: Vec<(Arc<UdpSocket>, SocketAddr)>,
}

#[allow(clippy::too_many_arguments)]
async fn run_punch_pair(
    a: &NatPeer,
    b: &NatPeer,
    a_nat: i32,
    b_nat: i32,
    a_id: &str,
    b_id: &str,
    mode_override: Option<i32>,
    time_scale: f64,
) -> PairOutcome {
    let a_initiates = should_initiate_punch(a_id, nat_label(a_nat), b_id, nat_label(b_nat));
    let a_role = if a_initiates {
        "controller"
    } else {
        "controlled"
    };
    let b_role = if a_initiates {
        "controlled"
    } else {
        "controller"
    };

    let a_cfg = PunchConfig {
        role: a_role.to_string(),
        local_candidates: vec![a.actual_addr()],
        advertised_candidates: Some(a.advertised.clone()),
        remote_candidates: b.advertised.clone(),
        local_nat: Some(a_nat),
        remote_nat: Some(b_nat),
        startup_delay_ms: 0,
        time_scale,
        fidelity: false,
        stop_on_established: true,
        establish_on_request: !a_initiates,
        keep_established_sockets: true,
        punch_all_candidates: true,
        learn_candidates: true,
        learn_predict_count: 3,
        predict_window: 20,
        dense_large_step_window: 128,
        target_all_remote_candidates: true,
        mode_override,
        extra_sockets: if matches!(mode_override, Some(7..=9)) {
            Some(24)
        } else {
            None
        },
        seed: Some(42),
        ..PunchConfig::default()
    };
    let b_cfg = PunchConfig {
        role: b_role.to_string(),
        local_candidates: vec![b.actual_addr()],
        advertised_candidates: Some(b.advertised.clone()),
        remote_candidates: a.advertised.clone(),
        local_nat: Some(b_nat),
        remote_nat: Some(a_nat),
        startup_delay_ms: 0,
        time_scale,
        fidelity: false,
        stop_on_established: true,
        establish_on_request: a_initiates,
        keep_established_sockets: true,
        punch_all_candidates: true,
        learn_candidates: true,
        learn_predict_count: 3,
        predict_window: 20,
        dense_large_step_window: 128,
        target_all_remote_candidates: true,
        mode_override,
        extra_sockets: if matches!(mode_override, Some(7..=9)) {
            Some(24)
        } else {
            None
        },
        seed: Some(43),
        ..PunchConfig::default()
    };

    let mut eng_a = PunchEngine::new(a_cfg).with_prebound_sockets(vec![Arc::clone(&a.actual)]);
    let mut eng_b = PunchEngine::new(b_cfg).with_prebound_sockets(vec![Arc::clone(&b.actual)]);

    let start = Instant::now();
    let (ra, rb) = tokio::join!(
        eng_a.run(Duration::from_secs(2)),
        eng_b.run(Duration::from_secs(2)),
    );
    let elapsed = start.elapsed();
    let a = ra.expect("punch engine A run");
    let b = rb.expect("punch engine B run");
    let a_pairs = eng_a.detach_established_sockets();
    let b_pairs = eng_b.detach_established_sockets();

    PairOutcome {
        a,
        b,
        elapsed,
        a_pairs,
        b_pairs,
    }
}

async fn recv_app_datagram(sock: &UdpSocket) -> (Vec<u8>, SocketAddr) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let mut buf = [0u8; 2048];
        let (n, src) = match tokio::time::timeout(remaining, sock.recv_from(&mut buf)).await {
            Ok(Ok(pair)) => pair,
            Ok(Err(err))
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ) =>
            {
                continue;
            }
            Ok(Err(err)) => panic!("UDP recv failed: {err:?}"),
            Err(_) => panic!("timed out waiting for application datagram"),
        };
        if n == 4 && (buf[..4] == REQUEST_MAGIC || buf[..4] == RESPONSE_MAGIC) {
            continue;
        }
        return (buf[..n].to_vec(), src);
    }
}

fn drain_pending_datagrams(sock: &UdpSocket) {
    let mut buf = [0u8; 2048];
    loop {
        match sock.try_recv_from(&mut buf) {
            Ok(_) => continue,
            Err(err)
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ) =>
            {
                continue;
            }
            Err(_) => break,
        }
    }
}

async fn assert_bidirectional_ping(
    a_pairs: &[(Arc<UdpSocket>, SocketAddr)],
    b_pairs: &[(Arc<UdpSocket>, SocketAddr)],
) {
    let (sock_a, _) = a_pairs.first().expect("A retained a live socket pair");
    let (sock_b, _) = b_pairs.first().expect("B retained a live socket pair");
    let a_addr = sock_a.local_addr().expect("A local addr");
    let b_addr = sock_b.local_addr().expect("B local addr");

    // Clear stale hole-punch magic datagrams so Linux SO_RCVBUF doesn't drop the test ping.
    drain_pending_datagrams(sock_a);
    drain_pending_datagrams(sock_b);

    let ping = b"wave20-nat-sim-a-to-b";
    sock_a
        .send_to(ping, b_addr)
        .await
        .expect("send A -> B ping");
    let (got, src) = recv_app_datagram(sock_b).await;
    assert_eq!(got, ping);
    assert_eq!(src, a_addr);

    let pong = b"wave20-nat-sim-b-to-a";
    sock_b
        .send_to(pong, a_addr)
        .await
        .expect("send B -> A pong");
    let (got, src) = recv_app_datagram(sock_a).await;
    assert_eq!(got, pong);
    assert_eq!(src, b_addr);
}

fn test_config(device_id: &str, controller_url: &str) -> AgentConfig {
    AgentConfig {
        controller_url: controller_url.to_string(),
        fallback_controller_urls: Vec::new(),
        master_token: "wave20-local-test".to_string(),
        device_id: device_id.to_string(),
        device_name: device_id.to_string(),
        role: "auto".to_string(),
        local_api_listen: "127.0.0.1:0".to_string(),
        power_dry_run: true,
        fs_enabled: false,
        fs_read_only: true,
        fs_allowed_roots: Vec::new(),
        power_enabled: false,
        tun_enabled: false,
        psk_base64: None,
        disable_ipv6_discovery: false,
        os_override: None,
        self_update_enabled: true,
        heartbeat_interval_secs: 15,
        link_report_interval_secs: 2,
    }
}

fn member(device_id: &str) -> MemberConfig {
    MemberConfig {
        device_id: device_id.to_string(),
        name: device_id.to_string(),
        virtual_ip: None,
        shared_routes: Vec::new(),
        role_hint: None,
    }
}

struct LoopbackRace {
    init: Arc<SessionManager>,
    resp: Arc<SessionManager>,
    elapsed: Duration,
    _init_v4: Arc<UdpSocket>,
    _resp_v4: Arc<UdpSocket>,
    _init_v6: Option<Arc<UdpSocket>>,
    _blackhole_v6: Option<Arc<UdpSocket>>,
}

async fn run_loopback_race(
    init_id: &str,
    resp_id: &str,
    with_blackholed_ipv6: bool,
) -> LoopbackRace {
    let init = Arc::new(
        SessionManager::new(test_config(init_id, "http://127.0.0.1:18080")).expect("init manager"),
    );
    let resp = Arc::new(
        SessionManager::new(test_config(resp_id, "http://127.0.0.1:18080")).expect("resp manager"),
    );

    let resp_v4 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.expect("resp v4"));
    let init_v4 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.expect("init v4"));
    let init_v6 = if with_blackholed_ipv6 {
        Some(Arc::new(UdpSocket::bind("[::1]:0").await.expect("init v6")))
    } else {
        None
    };
    let blackhole_v6 = if with_blackholed_ipv6 {
        Some(Arc::new(
            UdpSocket::bind("[::1]:0").await.expect("blackhole v6"),
        ))
    } else {
        None
    };

    let resp_v4_addr = resp_v4.local_addr().expect("resp v4 addr");
    let init_v4_addr = init_v4.local_addr().expect("init v4 addr");
    let resp_for_task = Arc::clone(&resp);
    let resp_v4_for_task = Arc::clone(&resp_v4);
    let init_id_owned = init_id.to_string();
    let resp_handle = tokio::spawn(async move {
        let transport: Arc<dyn TunnelTransport> =
            Arc::new(UdpTransport::single(resp_v4_for_task, init_v4_addr));
        let tcfg = resp_for_task.tunnel_config().await;
        let (session, events_rx) = TunnelSession::accept_responder(transport, tcfg)
            .await
            .expect("responder tunnel handshake");
        resp_for_task
            .register_session(
                init_id_owned,
                session,
                events_rx,
                LinkPathKind::DirectIpv4,
                init_v4_addr.to_string(),
            )
            .await;
    });

    let session_id = format!("{init_id}-{resp_id}-loopback");
    init.insert_pending_offer_for_test(session_id.clone(), init_v6.clone(), Some(init_v4.clone()))
        .await;

    let mut ipv6_candidates = Vec::new();
    if let Some(ref blackhole) = blackhole_v6 {
        ipv6_candidates.push(blackhole.local_addr().expect("blackhole addr").to_string());
    }

    let start = Instant::now();
    init.handle_peer_candidates(
        resp_id.to_string(),
        session_id,
        true,
        vec![resp_v4_addr.to_string()],
        ipv6_candidates,
        "cone".to_string(),
        1,
    )
    .await;
    let elapsed = start.elapsed();
    resp_handle.await.expect("responder task");

    LoopbackRace {
        init,
        resp,
        elapsed,
        _init_v4: init_v4,
        _resp_v4: resp_v4,
        _init_v6: init_v6,
        _blackhole_v6: blackhole_v6,
    }
}

#[tokio::test]
async fn cone_to_cone_connects_fast_and_exchanges_bidirectional_data() {
    let _serial = TEST_LOCK.lock().await;
    let a = NatPeer::cone().await;
    let b = NatPeer::cone().await;

    let outcome = run_punch_pair(&a, &b, NAT_CONE, NAT_CONE, "a-cone", "z-cone", None, 1.0).await;

    assert!(
        outcome.elapsed < Duration::from_millis(500),
        "Cone <-> Cone took {:?}, expected <500ms",
        outcome.elapsed
    );
    assert!(outcome.a.established, "A should establish: {:?}", outcome.a);
    assert!(outcome.b.established, "B should establish: {:?}", outcome.b);
    assert_eq!(outcome.a.mode, Some(1));
    assert_eq!(outcome.b.mode, Some(1));
    assert_bidirectional_ping(&outcome.a_pairs, &outcome.b_pairs).await;
}

#[tokio::test]
async fn cone_to_random_symmetric_uses_symmetric_initiator_in_both_id_orders() {
    let _serial = TEST_LOCK.lock().await;
    assert!(!should_initiate_punch(
        "a-cone",
        "Cone",
        "z-sym",
        "RandomSymmetric"
    ));
    assert!(should_initiate_punch(
        "z-sym",
        "RandomSymmetric",
        "a-cone",
        "Cone"
    ));
    assert!(!should_initiate_punch(
        "z-cone",
        "Cone",
        "a-sym",
        "RandomSymmetric"
    ));
    assert!(should_initiate_punch(
        "a-sym",
        "RandomSymmetric",
        "z-cone",
        "Cone"
    ));

    for (cone_id, sym_id) in [("a-cone", "z-sym"), ("z-cone", "a-sym")] {
        let cone = NatPeer::cone().await;
        let sym = NatPeer::symmetric(&[40]).await;

        let outcome = run_punch_pair(
            &cone,
            &sym,
            NAT_CONE,
            NAT_RANDOM_SYMMETRIC,
            cone_id,
            sym_id,
            None,
            0.5,
        )
        .await;

        assert!(
            outcome.a.established && outcome.b.established,
            "order {cone_id} <-> {sym_id} failed: a={:?} b={:?}",
            outcome.a,
            outcome.b
        );
        assert_bidirectional_ping(&outcome.a_pairs, &outcome.b_pairs).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clustered_bidirectional_drift_cgnat_connects_with_modes_7_8_9() {
    let _serial = TEST_LOCK.lock().await;
    // 5G CGNAT observed ports drift both down and up around the actual mapping.
    let drift_offsets = [40, 44, 50, -30];

    assert_eq!(select_mode(NAT_LINEAR_SYMMETRIC, NAT_RANDOM_SYMMETRIC), 7);
    assert_eq!(select_mode(NAT_RANDOM_SYMMETRIC, NAT_LINEAR_SYMMETRIC), 8);
    assert_eq!(select_mode(NAT_RANDOM_SYMMETRIC, NAT_RANDOM_SYMMETRIC), 9);

    // Bind the three 150-socket initiators in parallel so the test stays well
    // under the Layer 1 <20s budget on Windows.
    let a7 = NatPeer::symmetric(&drift_offsets).await;
    let b7 = NatPeer::symmetric(&drift_offsets).await;
    let a8 = NatPeer::symmetric(&drift_offsets).await;
    let b8 = NatPeer::symmetric(&drift_offsets).await;
    let a9 = NatPeer::symmetric(&drift_offsets).await;
    let b9 = NatPeer::symmetric(&drift_offsets).await;

    let (o7, o8, o9) = tokio::join!(
        run_punch_pair(
            &a7,
            &b7,
            NAT_LINEAR_SYMMETRIC,
            NAT_RANDOM_SYMMETRIC,
            "a-5g-linear",
            "z-random",
            Some(7),
            0.25,
        ),
        run_punch_pair(
            &a8,
            &b8,
            NAT_RANDOM_SYMMETRIC,
            NAT_LINEAR_SYMMETRIC,
            "a-5g-random",
            "z-linear",
            Some(8),
            0.25,
        ),
        run_punch_pair(
            &a9,
            &b9,
            NAT_RANDOM_SYMMETRIC,
            NAT_RANDOM_SYMMETRIC,
            "a-5g",
            "z-sym",
            Some(9),
            0.25,
        ),
    );

    for (mode, outcome) in [(7, o7), (8, o8), (9, o9)] {
        assert!(
            outcome.a.established && outcome.b.established,
            "mode {mode} failed: a={:?} b={:?}",
            outcome.a,
            outcome.b
        );
        assert_eq!(outcome.a.mode, Some(mode));
        assert_eq!(outcome.b.mode, Some(mode));
        assert_bidirectional_ping(&outcome.a_pairs, &outcome.b_pairs).await;
    }
}

#[tokio::test]
async fn campus_rfc1918_prioritization_and_fast_loopback_connect() {
    let _serial = TEST_LOCK.lock().await;
    let wan: SocketAddr = "203.0.113.5:30000".parse().unwrap();
    let campus_peer: SocketAddr = "10.22.200.185:42000".parse().unwrap();
    let unrelated_lan: SocketAddr = "192.168.1.2:42000".parse().unwrap();

    let (ordered, same_lan) = prioritize_lan_candidates(
        vec![unrelated_lan, wan, campus_peer],
        &["203.0.113.5".parse().unwrap()],
        Some("10.23.128.229".parse().unwrap()),
    );
    assert!(
        same_lan,
        "10.22.x.x <-> 10.23.x.x sharing public WAN must share the campus LAN path"
    );
    assert_eq!(ordered, vec![campus_peer, wan, unrelated_lan]);

    // 5G CGNAT (10.2.71.203, WAN 14.31.160.35) vs campus (10.23.128.229, WAN 203.0.113.5)
    let five_g_lan: SocketAddr = "10.2.71.203:45000".parse().unwrap();
    let five_g_wan: SocketAddr = "14.31.160.35:51000".parse().unwrap();
    let (ordered_5g, same_lan_5g) = prioritize_lan_candidates(
        vec![five_g_lan, five_g_wan],
        &["203.0.113.5".parse().unwrap()],
        Some("10.23.128.229".parse().unwrap()),
    );
    assert!(
        !same_lan_5g,
        "5G 10.2.x.x with different public WAN must NOT be classified as campus LAN"
    );
    assert_eq!(ordered_5g, vec![five_g_wan, five_g_lan]);

    let race = run_loopback_race("campus-guest", "campus-host", false).await;
    assert!(
        race.elapsed < Duration::from_millis(500),
        "campus loopback connect took {:?}, expected <500ms",
        race.elapsed
    );
    assert!(
        race.init.get_peer("campus-host").await.is_some(),
        "campus guest must connect to host without waiting for STUN timeout"
    );

    race.init.shutdown().await;
    race.resp.shutdown().await;
}

#[tokio::test]
async fn ipv6_blackhole_race_connects_ipv4_under_one_second() {
    let _serial = TEST_LOCK.lock().await;
    let race = run_loopback_race("guest-v6-blackhole", "host-v6-healthy", true).await;

    assert!(
        race.elapsed < Duration::from_secs(1),
        "IPv6 blackhole race took {:?}, expected <1s",
        race.elapsed
    );
    let entry = race
        .init
        .get_peer("host-v6-healthy")
        .await
        .expect("IPv4 fallback must establish a session");
    assert_eq!(entry.path_kind, LinkPathKind::DirectIpv4);

    race.init.shutdown().await;
    race.resp.shutdown().await;
}

#[tokio::test]
async fn weak_network_loss_rtt_jitter_soak_keeps_tunnel_alive() {
    let _serial = TEST_LOCK.lock().await;
    let psk = [0x5Au8; 32];
    let fault_ab = FaultConfig {
        loss_rate: 0.05,
        reorder_rate: 0.0,
        dup_rate: 0.0,
        delay_ms: 75, // 150ms RTT across both directions
        jitter_ms: 25,
        seed: 2026,
    };
    let fault_ba = FaultConfig {
        loss_rate: 0.05,
        reorder_rate: 0.0,
        dup_rate: 0.0,
        delay_ms: 75,
        jitter_ms: 25,
        seed: 2027,
    };
    let (a, b) = in_memory_pair(fault_ab, fault_ba);
    let t_a: Arc<dyn TunnelTransport> = Arc::new(a);
    let t_b: Arc<dyn TunnelTransport> = Arc::new(b);
    let cfg = TunnelConfig {
        psk,
        handshake_timeout: Duration::from_secs(15),
        heartbeat_interval: Duration::from_millis(250),
        idle_timeout: Duration::from_secs(5),
        ..TunnelConfig::default()
    };

    let (init_res, resp_res) = tokio::join!(
        TunnelSession::connect_initiator(t_a, cfg.clone()),
        TunnelSession::accept_responder(t_b, cfg),
    );
    let (client, _client_rx) = init_res.expect("initiator handshake under weak network");
    let (server, mut server_rx) = resp_res.expect("responder handshake under weak network");

    let (tcp_done_tx, tcp_done_rx) = oneshot::channel();
    let (udp_tx, mut udp_rx) = mpsc::channel::<Vec<u8>>(256);
    let recv_task = tokio::spawn(async move {
        let mut tcp_done_tx = Some(tcp_done_tx);
        while let Some(event) = server_rx.recv().await {
            match event {
                IncomingStreamEvent::TcpOpen { mut stream, .. } => {
                    let done = tcp_done_tx.take();
                    tokio::spawn(async move {
                        let mut received = Vec::new();
                        while let Some(chunk) = stream.recv().await {
                            received.extend_from_slice(&chunk);
                        }
                        if let Some(tx) = done {
                            let _ = tx.send(received);
                        }
                    });
                }
                IncomingStreamEvent::UdpData { data, .. } => {
                    let _ = udp_tx.send(data).await;
                }
            }
        }
    });

    // Unreliable UDP traffic with 5% loss: enough datagrams must survive to prove
    // the session remains healthy, while fragmentation/keepalive paths are exercised.
    for seq in 0u32..60 {
        let mut payload = vec![0u8; 256];
        payload[..4].copy_from_slice(&seq.to_be_bytes());
        payload[4..].fill((seq % 251) as u8);
        client
            .send_udp(7, &payload)
            .await
            .expect("send UDP under weak network");
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    // Reliable TCP stream must still complete byte-for-byte under the same loss/jitter.
    let tcp_payload: Vec<u8> = (0..32 * 1024).map(|i| ((i * 31 + 7) % 251) as u8).collect();
    let expected_sha = hex::encode(Sha256::digest(&tcp_payload));
    let mut stream = client
        .open_tcp(0)
        .await
        .expect("open TCP under weak network");
    stream
        .send(&tcp_payload)
        .await
        .expect("send TCP under weak network");
    stream.close().await;

    let received_tcp = tokio::time::timeout(Duration::from_secs(15), tcp_done_rx)
        .await
        .expect("reliable TCP timed out under 5% loss / 150ms RTT")
        .expect("TCP completion channel dropped");
    assert_eq!(received_tcp.len(), tcp_payload.len());
    assert_eq!(hex::encode(Sha256::digest(&received_tcp)), expected_sha);

    // Brief stability soak: keep the session alive across several heartbeat intervals.
    let soak_start = Instant::now();
    while soak_start.elapsed() < Duration::from_millis(1200) {
        client
            .send_udp(8, b"wave20-weak-network-soak")
            .await
            .expect("soak UDP send");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(!client.is_closed(), "client session closed during soak");
    assert!(!server.is_closed(), "server session closed during soak");
    assert!(client.stats().await.established);

    let mut udp_received = 0usize;
    while let Ok(Some(payload)) =
        tokio::time::timeout(Duration::from_millis(50), udp_rx.recv()).await
    {
        if payload.len() == 256 {
            udp_received += 1;
        }
    }
    assert!(
        udp_received >= 45,
        "expected low UDP loss, received only {udp_received}/60 datagrams"
    );

    recv_task.abort();
    client.close().await;
    server.close().await;
}

#[tokio::test]
async fn overlapping_offers_do_not_stomp_pending_or_flap_an_alive_session() {
    let _serial = TEST_LOCK.lock().await;
    let manager =
        SessionManager::new(test_config("a-node", "http://127.0.0.1:18080")).expect("manager");
    let (tx, mut rx) = mpsc::channel(16);
    manager.set_ws_sender(Some(tx)).await;
    manager
        .set_known_peer_nat("z-peer".to_string(), "cone".to_string())
        .await;
    manager
        .apply_network_config(NetworkConfig {
            transport_pref: TransportPreference::Ipv4Only,
            members: vec![member("z-peer")],
            ..NetworkConfig::default()
        })
        .await
        .expect("apply network config");

    manager.reconcile_peers().await;
    let pending = manager.pending_offer_session_ids_for_test().await;
    assert_eq!(pending.len(), 1, "one outbound offer should be pending");
    let original_session = pending[0].clone();
    assert_eq!(
        manager.in_flight_session_ids_for_test().await,
        vec![("z-peer".to_string(), original_session.clone())]
    );

    let first = tokio::time::timeout(Duration::from_secs(1), rx.recv())
        .await
        .expect("PunchOffer should be emitted")
        .expect("WS channel open");
    assert!(
        matches!(first, AgentToController::PunchOffer { ref to_device_id, .. } if to_device_id == "z-peer"),
        "expected PunchOffer to z-peer"
    );

    // A second reconcile within IN_FLIGHT_TTL must not create a second offer.
    manager.reconcile_peers().await;
    assert!(
        tokio::time::timeout(Duration::from_millis(200), rx.recv())
            .await
            .is_err(),
        "overlapping reconcile must not stomp the in-flight offer"
    );
    assert_eq!(
        manager.pending_offer_session_ids_for_test().await,
        vec![original_session.clone()]
    );

    // A duplicate incoming offer from the lower-priority peer must not delete the
    // authoritative outbound pending offer or replace its session ID.
    manager
        .handle_peer_candidates(
            "z-peer".to_string(),
            "duplicate-offer".to_string(),
            false,
            vec!["127.0.0.1:9".to_string()],
            Vec::new(),
            "cone".to_string(),
            1,
        )
        .await;
    assert_eq!(
        manager.pending_offer_session_ids_for_test().await,
        vec![original_session.clone()]
    );
    assert_eq!(
        manager.in_flight_session_ids_for_test().await,
        vec![("z-peer".to_string(), original_session)]
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(200), rx.recv())
            .await
            .is_err(),
        "ignored duplicate offer must not emit a PunchAnswer"
    );
    manager.shutdown().await;

    // Now verify an already-alive session is never replaced by reconcile or by a
    // duplicate PunchOffer (zero spurious flapping).
    let host =
        SessionManager::new(test_config("a-host", "http://127.0.0.1:18080")).expect("host manager");
    let guest = SessionManager::new(test_config("z-guest", "http://127.0.0.1:18080"))
        .expect("guest manager");
    let host_sock = UdpSocket::bind("127.0.0.1:0").await.expect("host socket");
    let guest_sock = UdpSocket::bind("127.0.0.1:0").await.expect("guest socket");
    let host_addr = host_sock.local_addr().expect("host addr");
    let guest_addr = guest_sock.local_addr().expect("guest addr");
    drop(guest_sock);

    let host_accept =
        host.accept_direct_host_on_socket("z-guest".to_string(), host_sock, Some(guest_addr));
    let guest_connect = guest.add_direct_peer_session("a-host".to_string(), guest_addr, host_addr);
    let (host_res, guest_res) = tokio::join!(host_accept, guest_connect);
    host_res.expect("host direct session");
    guest_res.expect("guest direct session");

    let generation_before = host
        .get_peer("z-guest")
        .await
        .expect("alive peer")
        .session_gen;
    let (host_tx, mut host_rx) = mpsc::channel(8);
    host.set_ws_sender(Some(host_tx)).await;
    host.set_known_peer_nat("z-guest".to_string(), "cone".to_string())
        .await;
    host.apply_network_config(NetworkConfig {
        transport_pref: TransportPreference::Ipv4Only,
        members: vec![member("z-guest")],
        ..NetworkConfig::default()
    })
    .await
    .expect("host network config");

    for _ in 0..5 {
        host.reconcile_peers().await;
    }
    host.handle_peer_candidates(
        "z-guest".to_string(),
        "duplicate-while-alive".to_string(),
        false,
        vec!["127.0.0.1:9".to_string()],
        Vec::new(),
        "cone".to_string(),
        1,
    )
    .await;

    assert_eq!(
        host.get_peer("z-guest")
            .await
            .expect("peer must stay alive")
            .session_gen,
        generation_before,
        "alive session generation must not change"
    );
    assert_eq!(host.connected_peers().await, vec!["z-guest".to_string()]);
    assert!(
        tokio::time::timeout(Duration::from_millis(200), host_rx.recv())
            .await
            .is_err(),
        "alive peer must not trigger new punch signaling"
    );

    host.shutdown().await;
    guest.shutdown().await;
}

#[tokio::test]
async fn wave22_network_change_and_offline_push_clear_inflight_and_pending_offers() {
    let _serial = TEST_LOCK.lock().await;
    let manager =
        SessionManager::new(test_config("a-netchange", "http://127.0.0.1:18080")).expect("manager");
    let (tx, mut rx) = mpsc::channel(8);
    manager.set_ws_sender(Some(tx)).await;
    manager
        .set_known_peer_nat("z-peer".to_string(), "cone".to_string())
        .await;
    manager
        .apply_network_config(NetworkConfig {
            transport_pref: TransportPreference::Ipv4Only,
            members: vec![member("z-peer")],
            ..NetworkConfig::default()
        })
        .await
        .expect("apply network config");

    manager.reconcile_peers().await;
    assert_eq!(manager.pending_offer_session_ids_for_test().await.len(), 1);
    assert_eq!(manager.in_flight_session_ids_for_test().await.len(), 1);
    let first = tokio::time::timeout(Duration::from_secs(1), rx.recv())
        .await
        .expect("first PunchOffer emitted")
        .expect("WS channel open");
    assert!(matches!(first, AgentToController::PunchOffer { .. }));

    manager.handle_network_change().await;
    assert!(
        manager
            .pending_offer_session_ids_for_test()
            .await
            .is_empty(),
        "network change must drop stale pending offers"
    );
    assert!(
        manager.in_flight_session_ids_for_test().await.is_empty(),
        "network change must clear in-flight peers"
    );

    manager.reconcile_peers().await;
    assert_eq!(
        manager.pending_offer_session_ids_for_test().await.len(),
        1,
        "fresh offer must be possible immediately after network reset"
    );
    let second = tokio::time::timeout(Duration::from_secs(1), rx.recv())
        .await
        .expect("second PunchOffer emitted after reset")
        .expect("WS channel open");
    assert!(matches!(second, AgentToController::PunchOffer { .. }));

    manager
        .update_peer_endpoints(vec![PeerEndpointInfo {
            device_id: "z-peer".to_string(),
            nat_type: "Cone".to_string(),
            port_step: 1,
            ipv4_candidates: vec!["203.0.113.9:40000".to_string()],
            ipv6_candidates: Vec::new(),
            online: false,
        }])
        .await;
    assert!(
        manager
            .pending_offer_session_ids_for_test()
            .await
            .is_empty(),
        "offline push must drop pending offers for that peer"
    );
    assert!(
        manager.in_flight_session_ids_for_test().await.is_empty(),
        "offline push must clear in-flight peer state"
    );
    manager.reconcile_peers().await;
    assert!(
        tokio::time::timeout(Duration::from_millis(200), rx.recv())
            .await
            .is_err(),
        "offline peer must not be re-offered after network reset"
    );
    manager.shutdown().await;
}
