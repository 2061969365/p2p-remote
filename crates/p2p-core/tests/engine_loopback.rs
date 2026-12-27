use std::net::SocketAddr;
use std::time::Duration;

use p2p_core::{PunchConfig, PunchEngine};

async fn bind_loopback_v4() -> (std::sync::Arc<tokio::net::UdpSocket>, SocketAddr) {
    let addr: SocketAddr = "127.0.0.1:0".parse().unwrap();
    let sock = PunchEngine::bind_direct_socket(addr)
        .await
        .expect("bind IPv4 loopback socket");
    let local = sock.local_addr().expect("local_addr");
    (sock, local)
}

#[tokio::test]
async fn legacy_mode5_two_peer_loopback() {
    let (sock_a, addr_a) = bind_loopback_v4().await;
    let (sock_b, addr_b) = bind_loopback_v4().await;

    let cfg_a = PunchConfig {
        role: "controller".to_string(),
        local_candidates: vec![addr_a],
        remote_candidates: vec![addr_b],
        mode_override: Some(5),
        extra_sockets: Some(4),
        startup_delay_ms: 0,
        time_scale: 0.05,
        firewall_check: false,
        fidelity: false,
        stop_on_established: true,
        establish_on_request: true,
        ..PunchConfig::default()
    };
    let cfg_b = PunchConfig {
        role: "controlled".to_string(),
        local_candidates: vec![addr_b],
        remote_candidates: vec![addr_a],
        mode_override: Some(5),
        extra_sockets: Some(4),
        startup_delay_ms: 0,
        time_scale: 0.05,
        firewall_check: false,
        fidelity: false,
        stop_on_established: true,
        establish_on_request: true,
        ..PunchConfig::default()
    };

    let mut eng_a = PunchEngine::new(cfg_a).with_prebound_sockets(vec![sock_a]);
    let mut eng_b = PunchEngine::new(cfg_b).with_prebound_sockets(vec![sock_b]);

    let (res_a, res_b) = tokio::join!(
        eng_a.run(Duration::from_secs(5)),
        eng_b.run(Duration::from_secs(5)),
    );
    let res_a = res_a.expect("eng_a run");
    let res_b = res_b.expect("eng_b run");

    assert!(res_a.established, "peer A should establish: {:?}", res_a);
    assert!(res_b.established, "peer B should establish: {:?}", res_b);
    assert_eq!(res_a.mode, Some(5));
    assert_eq!(res_b.mode, Some(5));
    assert_eq!(res_a.reason, "established");
    assert_eq!(res_b.reason, "established");
    assert!(res_a.peer_addr.is_some());
    assert!(res_b.peer_addr.is_some());
}

#[tokio::test]
async fn fidelity_mode5_two_peer_loopback() {
    let (sock_a, addr_a) = bind_loopback_v4().await;
    let (sock_b, addr_b) = bind_loopback_v4().await;

    let cfg_a = PunchConfig {
        role: "controller".to_string(),
        local_candidates: vec![addr_a],
        remote_candidates: vec![addr_b],
        mode_override: Some(5),
        extra_sockets: Some(4),
        startup_delay_ms: 0,
        time_scale: 0.05,
        firewall_check: false,
        fidelity: true,
        finish_interval_ms: 10,
        stop_on_established: true,
        establish_on_request: true,
        ..PunchConfig::default()
    };
    let cfg_b = PunchConfig {
        role: "controlled".to_string(),
        local_candidates: vec![addr_b],
        remote_candidates: vec![addr_a],
        mode_override: Some(5),
        extra_sockets: Some(4),
        startup_delay_ms: 0,
        time_scale: 0.05,
        firewall_check: false,
        fidelity: true,
        finish_interval_ms: 10,
        stop_on_established: true,
        establish_on_request: true,
        ..PunchConfig::default()
    };

    let mut eng_a = PunchEngine::new(cfg_a).with_prebound_sockets(vec![sock_a]);
    let mut eng_b = PunchEngine::new(cfg_b).with_prebound_sockets(vec![sock_b]);

    let (res_a, res_b) = tokio::join!(
        eng_a.run(Duration::from_secs(5)),
        eng_b.run(Duration::from_secs(5)),
    );
    let res_a = res_a.expect("eng_a run");
    let res_b = res_b.expect("eng_b run");

    assert!(res_a.established, "peer A should establish: {:?}", res_a);
    assert!(res_b.established, "peer B should establish: {:?}", res_b);
    assert_eq!(res_a.mode, Some(5));
    assert_eq!(res_b.mode, Some(5));
    assert_eq!(res_a.reason, "established");
    assert_eq!(res_b.reason, "established");
}

#[tokio::test]
async fn punch_all_learn_and_keep_established_sockets_exchange_datagrams() {
    let (sock_a1, addr_a1) = bind_loopback_v4().await;
    let (sock_a2, addr_a2) = bind_loopback_v4().await;
    let (sock_b1, addr_b1) = bind_loopback_v4().await;
    let (sock_b2, addr_b2) = bind_loopback_v4().await;

    let cfg_a = PunchConfig {
        role: "controller".to_string(),
        local_candidates: vec![addr_a1, addr_a2],
        remote_candidates: vec![addr_b1, addr_b2],
        mode_override: Some(5),
        extra_sockets: Some(2),
        startup_delay_ms: 0,
        time_scale: 0.05,
        firewall_check: false,
        punch_all_candidates: true,
        learn_candidates: true,
        learn_predict_count: 2,
        target_all_remote_candidates: true,
        keep_established_sockets: true,
        stop_on_established: true,
        establish_on_request: true,
        ..PunchConfig::default()
    };
    let cfg_b = PunchConfig {
        role: "controlled".to_string(),
        local_candidates: vec![addr_b1, addr_b2],
        remote_candidates: vec![addr_a1, addr_a2],
        mode_override: Some(5),
        extra_sockets: Some(2),
        startup_delay_ms: 0,
        time_scale: 0.05,
        firewall_check: false,
        punch_all_candidates: true,
        learn_candidates: true,
        learn_predict_count: 2,
        target_all_remote_candidates: true,
        keep_established_sockets: true,
        stop_on_established: true,
        establish_on_request: true,
        ..PunchConfig::default()
    };

    let mut eng_a = PunchEngine::new(cfg_a).with_prebound_sockets(vec![sock_a1, sock_a2]);
    let mut eng_b = PunchEngine::new(cfg_b).with_prebound_sockets(vec![sock_b1, sock_b2]);

    let (res_a, res_b) = tokio::join!(
        eng_a.run(Duration::from_secs(5)),
        eng_b.run(Duration::from_secs(5)),
    );
    let res_a = res_a.expect("eng_a run");
    let res_b = res_b.expect("eng_b run");

    assert!(res_a.established, "peer A should establish: {:?}", res_a);
    assert!(res_b.established, "peer B should establish: {:?}", res_b);
    assert!(!res_a.learned_remote_candidates.is_empty());
    assert!(!res_b.learned_remote_candidates.is_empty());
    assert!(!res_a.learned_predicted_addresses.is_empty());
    assert!(!res_b.learned_predicted_addresses.is_empty());

    let pairs_a = eng_a.detach_established_sockets();
    let pairs_b = eng_b.detach_established_sockets();
    assert!(!pairs_a.is_empty(), "peer A should retain live socket");
    assert!(!pairs_b.is_empty(), "peer B should retain live socket");
    assert!(eng_a.detach_established_sockets().is_empty());

    let (live_a, _peer_from_a) = &pairs_a[0];
    let (live_b, _peer_from_b) = &pairs_b[0];
    let live_a_addr = live_a.local_addr().unwrap();
    let live_b_addr = live_b.local_addr().unwrap();

    let payload = b"p2p-core-live-ping";
    live_a
        .send_to(payload, live_b_addr)
        .await
        .expect("send A->B");

    let mut buf = [0u8; 64];
    let (n, src) = recv_app_datagram(live_b, &mut buf).await;
    assert_eq!(&buf[..n], payload);
    assert_eq!(src, live_a_addr);

    let reply = b"p2p-core-live-pong";
    live_b.send_to(reply, src).await.expect("send B->A");
    let (n2, src2) = recv_app_datagram(live_a, &mut buf).await;
    assert_eq!(&buf[..n2], reply);
    assert_eq!(src2, live_b_addr);
}

#[tokio::test]
async fn timeout_returns_not_established_with_timeout_reason() {
    let (sock_a, addr_a) = bind_loopback_v4().await;
    // Bind a silent receiver so no ICMP errors interfere.
    let (_silent, silent_addr) = bind_loopback_v4().await;

    let cfg = PunchConfig {
        role: "controller".to_string(),
        local_candidates: vec![addr_a],
        remote_candidates: vec![silent_addr],
        mode_override: Some(5),
        extra_sockets: Some(1),
        startup_delay_ms: 0,
        time_scale: 0.05,
        firewall_check: false,
        ..PunchConfig::default()
    };

    let mut eng = PunchEngine::new(cfg).with_prebound_sockets(vec![sock_a]);
    let res = eng
        .run(Duration::from_millis(250))
        .await
        .expect("engine run should succeed");

    assert!(!res.established);
    assert!(
        res.reason == "timeout" || res.reason == "established",
        "unexpected reason: {}",
        res.reason
    );
    assert_eq!(res.stats.stopped_reason.as_deref(), Some("timeout"));
}

async fn recv_app_datagram(sock: &tokio::net::UdpSocket, buf: &mut [u8]) -> (usize, SocketAddr) {
    loop {
        match tokio::time::timeout(Duration::from_secs(2), sock.recv_from(buf)).await {
            Ok(Ok((n, src))) => {
                if n == 4
                    && (buf[..4] == p2p_core::constants::REQUEST_MAGIC
                        || buf[..4] == p2p_core::constants::RESPONSE_MAGIC)
                {
                    continue;
                }
                return (n, src);
            }
            Ok(Err(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ) =>
            {
                continue;
            }
            Ok(Err(e)) => panic!("recv error: {e:?}"),
            Err(_) => panic!("recv timeout"),
        }
    }
}

#[tokio::test]
async fn bind_direct_socket_ipv4_and_optional_ipv6_loopback() {
    let v4 = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
        .await
        .expect("IPv4 loopback bind");
    let v4_addr = v4.local_addr().expect("v4 local_addr");
    assert!(v4_addr.is_ipv4());
    assert!(v4_addr.port() > 0);

    // Optional IPv6 loopback check (skip cleanly if host lacks IPv6 loopback).
    if let Ok(v6) = PunchEngine::bind_direct_socket("[::1]:0".parse().unwrap()).await {
        let v6_addr = v6.local_addr().expect("v6 local_addr");
        assert!(v6_addr.is_ipv6());
        assert!(v6_addr.port() > 0);
    }
}

#[tokio::test]
async fn advertised_public_candidates_reuse_prebound_local_sockets() {
    let mut prebound = Vec::new();
    let mut local_addrs = Vec::new();
    for _ in 0..3 {
        let s = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .expect("loopback bind");
        local_addrs.push(s.local_addr().expect("local_addr"));
        prebound.push(s);
    }
    let advertised = vec![
        "203.0.113.10:40001".parse().unwrap(),
        "203.0.113.10:40002".parse().unwrap(),
        "203.0.113.10:40003".parse().unwrap(),
    ];
    let peer = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
        .await
        .expect("peer bind");
    let peer_addr = peer.local_addr().unwrap();

    let cfg = PunchConfig {
        role: "controller".to_string(),
        local_candidates: local_addrs.clone(),
        remote_candidates: vec![peer_addr],
        advertised_candidates: Some(advertised),
        local_nat: Some(2),
        remote_nat: Some(1),
        port_step: 1,
        mode_override: Some(6),
        firewall_check: false,
        time_scale: 0.05,
        startup_delay_ms: 10,
        keep_established_sockets: true,
        punch_all_candidates: true,
        target_all_remote_candidates: true,
        ..PunchConfig::default()
    };

    // Must NOT fail with AddrNotAvailable (os error 10049) trying to bind 203.0.113.10.
    let mut eng = PunchEngine::new(cfg).with_prebound_sockets(prebound);
    let res = eng
        .run(Duration::from_millis(250))
        .await
        .expect("engine run must reuse prebound sockets and never bind advertised public IP");
    assert_eq!(res.local_nat, Some(2));
    assert_eq!(res.remote_nat, Some(1));
    assert!(
        res.reason == "timeout" || res.reason == "established",
        "unexpected reason: {}",
        res.reason
    );
}

#[tokio::test]
async fn dense_large_step_sweep_hits_drifted_cgnat_port() {
    let (sock_a, addr_a) = bind_loopback_v4().await;
    let (_dummy, dummy_addr) = bind_loopback_v4().await;

    // Pick a port well outside the OS ephemeral range (49152..=65535) and > 1024 so
    // actual_port - 14 cannot underflow and the dense sweep cannot cross-talk with
    // concurrent loopback tests running in the same process.
    let (sock_b, addr_b) = {
        let mut chosen = None;
        for port in 31000u16..31100u16 {
            let candidate: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
            if let Ok(s) = PunchEngine::bind_direct_socket(candidate).await {
                if let Ok(a) = s.local_addr() {
                    chosen = Some((s, a));
                    break;
                }
            }
        }
        chosen.expect("bind loopback port in 31000..31100 for Peer B")
    };
    let actual_port = addr_b.port();
    let drifted_port = actual_port - 14;
    let drifted_addr = SocketAddr::new(addr_b.ip(), drifted_port);

    // Peer A only sees drifted_port (simulating drifted China Mobile CGNAT with port_step = 11)
    // and sweeps densely around it with dense_large_step_window = 64.
    let cfg_a = PunchConfig {
        role: "controller".to_string(),
        local_candidates: vec![addr_a],
        remote_candidates: vec![drifted_addr],
        port_step: 11,
        dense_large_step_window: 64,
        mode_override: Some(5),
        extra_sockets: Some(0),
        startup_delay_ms: 0,
        time_scale: 0.05,
        firewall_check: false,
        fidelity: false,
        stop_on_established: true,
        establish_on_request: true,
        ..PunchConfig::default()
    };

    // Peer B probes a silent dummy port so Peer A can only establish if its dense sweep
    // actually reaches actual_port and receives Peer B's response.
    let cfg_b = PunchConfig {
        role: "controlled".to_string(),
        local_candidates: vec![addr_b],
        remote_candidates: vec![dummy_addr],
        mode_override: Some(5),
        extra_sockets: Some(0),
        startup_delay_ms: 0,
        time_scale: 0.05,
        firewall_check: false,
        fidelity: false,
        stop_on_established: true,
        establish_on_request: true,
        ..PunchConfig::default()
    };

    let mut eng_a = PunchEngine::new(cfg_a).with_prebound_sockets(vec![sock_a]);
    let mut eng_b = PunchEngine::new(cfg_b).with_prebound_sockets(vec![sock_b]);

    let (res_a, res_b) = tokio::join!(
        eng_a.run(Duration::from_secs(5)),
        eng_b.run(Duration::from_secs(5)),
    );
    let res_a = res_a.expect("eng_a run");
    let res_b = res_b.expect("eng_b run");

    assert!(
        res_a.established,
        "peer A should establish via dense large-step sweep (actual={actual_port}, drifted={drifted_port}): {:?}",
        res_a
    );
    assert!(res_b.established, "peer B should establish: {:?}", res_b);
    assert_eq!(res_a.peer_addr, Some(addr_b));
}

#[tokio::test]
async fn dense_sweep_triggers_for_random_symmetric_cgnat_jitter() {
    let (sock_a, addr_a) = bind_loopback_v4().await;
    let (_dummy, dummy_addr) = bind_loopback_v4().await;

    let (sock_b, addr_b) = {
        let mut chosen = None;
        for port in 31100u16..31200u16 {
            let candidate: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
            if let Ok(s) = PunchEngine::bind_direct_socket(candidate).await {
                if let Ok(a) = s.local_addr() {
                    chosen = Some((s, a));
                    break;
                }
            }
        }
        chosen.expect("bind loopback port in 31100..31200 for Peer B")
    };
    let actual_port = addr_b.port();
    let drifted_port = actual_port - 37;
    let drifted_addr = SocketAddr::new(addr_b.ip(), drifted_port);

    let cfg_a = PunchConfig {
        role: "controller".to_string(),
        local_candidates: vec![addr_a],
        remote_candidates: vec![drifted_addr],
        remote_nat: Some(p2p_core::constants::NAT_RANDOM_SYMMETRIC),
        port_step: 1,
        dense_large_step_window: 64,
        mode_override: Some(5),
        extra_sockets: Some(0),
        startup_delay_ms: 0,
        time_scale: 0.05,
        firewall_check: false,
        fidelity: false,
        stop_on_established: true,
        establish_on_request: true,
        ..PunchConfig::default()
    };

    let cfg_b = PunchConfig {
        role: "controlled".to_string(),
        local_candidates: vec![addr_b],
        remote_candidates: vec![dummy_addr],
        mode_override: Some(5),
        extra_sockets: Some(0),
        startup_delay_ms: 0,
        time_scale: 0.05,
        firewall_check: false,
        fidelity: false,
        stop_on_established: true,
        establish_on_request: true,
        ..PunchConfig::default()
    };

    let mut eng_a = PunchEngine::new(cfg_a).with_prebound_sockets(vec![sock_a]);
    let mut eng_b = PunchEngine::new(cfg_b).with_prebound_sockets(vec![sock_b]);

    let (res_a, res_b) = tokio::join!(
        eng_a.run(Duration::from_secs(5)),
        eng_b.run(Duration::from_secs(5)),
    );
    let res_a = res_a.expect("eng_a run");
    let res_b = res_b.expect("eng_b run");

    assert!(
        res_a.established,
        "peer A should establish via dense sweep for NAT_RANDOM_SYMMETRIC (actual={actual_port}, drifted={drifted_port}): {:?}",
        res_a
    );
    assert!(res_b.established, "peer B should establish: {:?}", res_b);
    assert_eq!(res_a.peer_addr, Some(addr_b));
}
