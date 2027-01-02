//! Wave 20 Layer 2: real controller + three agents + mock 9-port Sunshine data plane.
//!
//! The test uses dynamic loopback ports (never the fixed Sunshine ports) so it can
//! run next to a real Sunshine installation.  All tunnel traffic still goes through
//! the real zero-relay encrypted `p2p-agent` data plane.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use p2p_agent::session_manager::assign_rule_indices;
use p2p_agent::{
    build_local_api_router, run_controller_client, AgentConfig, LocalApiState, SessionManager,
};
use p2p_controller::{ControllerHandle, ProxyError};
use p2p_proto::{
    DeviceInfo, MappingProto, MemberConfig, NetworkConfig, NetworkMode, PortMappingRule,
    PowerActionKind, RpcOp, TransportPreference,
};
use p2p_rpc::format_power_command;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

static TEST_LOCK: Mutex<()> = Mutex::const_new(());

fn make_temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "p2p-wave20-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn make_config(
    controller_url: &str,
    master_token: &str,
    device_id: &str,
    fs_root: Option<PathBuf>,
) -> AgentConfig {
    AgentConfig {
        controller_url: controller_url.to_string(),
        fallback_controller_urls: Vec::new(),
        master_token: master_token.to_string(),
        device_id: device_id.to_string(),
        device_name: device_id.to_string(),
        role: "auto".to_string(),
        local_api_listen: "127.0.0.1:0".to_string(),
        power_dry_run: true,
        fs_enabled: fs_root.is_some(),
        fs_read_only: false,
        fs_allowed_roots: fs_root.into_iter().collect(),
        power_enabled: true,
        tun_enabled: false,
        psk_base64: None,
        disable_ipv6_discovery: true,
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

    let host_accept =
        host.accept_direct_host_on_socket(host_peer_label.to_string(), host_sock, Some(guest_addr));
    let guest_connect =
        guest.add_direct_peer_session(guest_peer_label.to_string(), guest_addr, host_addr);
    let (host_res, guest_res) = tokio::join!(host_accept, guest_connect);
    host_res.expect("host direct session");
    guest_res.expect("guest direct session");
}

async fn wait_agents_registered(
    http: &reqwest::Client,
    ctrl_url: &str,
    token: &str,
    expected: &[&str],
) {
    for _ in 0..120 {
        if let Ok(resp) = http
            .get(format!("{ctrl_url}/api/v1/devices"))
            .header("Authorization", format!("Bearer {token}"))
            .send()
            .await
        {
            if let Ok(devices) = resp.json::<Vec<DeviceInfo>>().await {
                if expected
                    .iter()
                    .all(|id| devices.iter().any(|d| d.device_id == *id && d.online))
                {
                    return;
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("agents {expected:?} did not register online");
}

async fn put_network(http: &reqwest::Client, ctrl_url: &str, token: &str, config: &NetworkConfig) {
    let resp = http
        .put(format!("{ctrl_url}/api/v1/network"))
        .header("Authorization", format!("Bearer {token}"))
        .json(config)
        .send()
        .await
        .expect("PUT /api/v1/network");
    assert!(
        resp.status().is_success(),
        "PUT /api/v1/network failed: {}",
        resp.status()
    );
}

async fn wait_for_rules(manager: &SessionManager, expected: usize) {
    for _ in 0..80 {
        if manager.network_config().await.port_mappings.len() == expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!(
        "agent {} did not receive {expected} rules",
        manager.device_id()
    );
}

async fn wait_for_forwarders(manager: &SessionManager, expected: usize) {
    for _ in 0..80 {
        if manager.guest_forwarder_rule_ids_for_test().await.len() == expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!(
        "agent {} did not start {expected} guest forwarders: {:?}",
        manager.device_id(),
        manager.guest_forwarder_rule_ids_for_test().await
    );
}

async fn spawn_tcp_echo_server() -> (SocketAddr, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind tcp echo");
    let addr = listener.local_addr().expect("tcp echo addr");
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 4096];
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

async fn spawn_udp_echo_server() -> (SocketAddr, JoinHandle<()>) {
    let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.expect("bind udp echo"));
    let addr = socket.local_addr().expect("udp echo addr");
    let task = tokio::spawn(async move {
        let mut buf = vec![0u8; 65_535];
        loop {
            match socket.recv_from(&mut buf).await {
                Ok((n, src)) => {
                    let _ = socket.send_to(&buf[..n], src).await;
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                    ) =>
                {
                    continue;
                }
                Err(_) => break,
            }
        }
    });
    (addr, task)
}

async fn pick_free_tcp_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("pick tcp port");
    let port = listener.local_addr().expect("tcp port").port();
    drop(listener);
    port
}

async fn pick_free_udp_port() -> u16 {
    let socket = UdpSocket::bind("127.0.0.1:0").await.expect("pick udp port");
    let port = socket.local_addr().expect("udp port").port();
    drop(socket);
    port
}

async fn tcp_echo_probe(addr: SocketAddr, payload: &[u8]) -> bool {
    for _ in 0..30 {
        if let Ok(Ok(mut stream)) =
            tokio::time::timeout(Duration::from_millis(500), TcpStream::connect(addr)).await
        {
            if stream.write_all(payload).await.is_ok() {
                let mut reply = vec![0u8; payload.len()];
                if stream.read_exact(&mut reply).await.is_ok() && reply == payload {
                    return true;
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

fn udp_payload(seq: u32, len: usize) -> Vec<u8> {
    let mut payload = vec![0u8; len];
    payload[..4].copy_from_slice(&seq.to_be_bytes());
    for (idx, byte) in payload.iter_mut().enumerate().skip(4) {
        *byte = ((seq as usize)
            .wrapping_mul(31)
            .wrapping_add(idx.wrapping_mul(17))) as u8;
    }
    payload
}

/// Sends `count` 1392-byte datagrams (which trigger `Frame::UdpFrag`) and returns
/// how many echoes were received byte-for-byte.  `interval` is the send spacing.
async fn udp_1392_roundtrip(
    sock: &UdpSocket,
    dest: SocketAddr,
    count: usize,
    interval: Duration,
) -> usize {
    let mut expected = HashMap::new();
    for seq in 0..count {
        let payload = udp_payload(seq as u32, 1392);
        expected.insert(seq as u32, payload.clone());
        sock.send_to(&payload, dest).await.expect("send UDP 1392");
        tokio::time::sleep(interval).await;
    }

    let mut received = HashSet::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut buf = vec![0u8; 65_535];
    while received.len() < count && Instant::now() < deadline {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match tokio::time::timeout(
            remaining.min(Duration::from_millis(200)),
            sock.recv_from(&mut buf),
        )
        .await
        {
            Ok(Ok((n, _))) => {
                if n < 4 {
                    continue;
                }
                let seq = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]);
                if let Some(expected_payload) = expected.get(&seq) {
                    assert_eq!(
                        &buf[..n],
                        expected_payload.as_slice(),
                        "UDP 1392-byte datagram corrupted for seq {seq}"
                    );
                    received.insert(seq);
                }
            }
            Ok(Err(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ) =>
            {
                continue;
            }
            Ok(Err(e)) => panic!("UDP recv failed: {e:?}"),
            Err(_) => {}
        }
    }
    received.len()
}

/// Interleaves 1392-byte sends with echo collection so ConfigPush can be applied
/// while the control stream is genuinely in flight.
async fn udp_1392_stream(
    sock: UdpSocket,
    dest: SocketAddr,
    count: usize,
    interval: Duration,
) -> (usize, usize) {
    let mut expected = HashMap::new();
    let mut received = HashSet::new();
    let mut sent = 0usize;
    let mut next_send = Instant::now();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut buf = vec![0u8; 65_535];

    while received.len() < count && Instant::now() < deadline {
        if sent < count && Instant::now() >= next_send {
            let payload = udp_payload(sent as u32, 1392);
            expected.insert(sent as u32, payload.clone());
            sock.send_to(&payload, dest)
                .await
                .expect("send streamed UDP 1392");
            sent += 1;
            next_send = Instant::now() + interval;
        }

        let wait = if sent < count {
            next_send
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(50))
        } else {
            Duration::from_millis(50)
        };
        match tokio::time::timeout(wait, sock.recv_from(&mut buf)).await {
            Ok(Ok((n, _))) => {
                if n < 4 {
                    continue;
                }
                let seq = u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]);
                if let Some(expected_payload) = expected.get(&seq) {
                    assert_eq!(
                        &buf[..n],
                        expected_payload.as_slice(),
                        "streamed UDP 1392-byte datagram corrupted for seq {seq}"
                    );
                    received.insert(seq);
                }
            }
            Ok(Err(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::ConnectionAborted
                ) =>
            {
                continue;
            }
            Ok(Err(e)) => panic!("streamed UDP recv failed: {e:?}"),
            Err(_) => {}
        }
    }
    (sent, received.len())
}

struct SunshineRule {
    id: String,
    proto: MappingProto,
    listen_addr: String,
    target_addr: String,
    listen_socket: SocketAddr,
}

fn make_sunshine_rules(
    guest_id: &str,
    host_id: &str,
    tcp_listens: &[u16],
    tcp_targets: &[SocketAddr],
    udp_listens: &[u16],
    udp_targets: &[SocketAddr],
) -> Vec<SunshineRule> {
    let mut rules = Vec::with_capacity(9);
    for (idx, (&listen_port, &target)) in tcp_listens.iter().zip(tcp_targets).enumerate() {
        rules.push(SunshineRule {
            id: format!("sunshine-{guest_id}-tcp-{idx}"),
            proto: MappingProto::Tcp,
            listen_addr: format!("127.0.0.1:{listen_port}"),
            target_addr: target.to_string(),
            listen_socket: SocketAddr::from(([127, 0, 0, 1], listen_port)),
        });
    }
    for (idx, (&listen_port, &target)) in udp_listens.iter().zip(udp_targets).enumerate() {
        rules.push(SunshineRule {
            id: format!("sunshine-{guest_id}-udp-{idx}"),
            proto: MappingProto::Udp,
            listen_addr: format!("127.0.0.1:{listen_port}"),
            target_addr: target.to_string(),
            listen_socket: SocketAddr::from(([127, 0, 0, 1], listen_port)),
        });
    }
    let _ = host_id;
    rules
}

fn to_port_mappings(rules: &[SunshineRule], guest_id: &str, host_id: &str) -> Vec<PortMappingRule> {
    rules
        .iter()
        .map(|rule| PortMappingRule {
            id: rule.id.clone(),
            name: rule.id.clone(),
            preset: Some("sunshine".to_string()),
            source_device_id: guest_id.to_string(),
            target_device_id: host_id.to_string(),
            proto: rule.proto,
            listen_addr: rule.listen_addr.clone(),
            target_addr: rule.target_addr.clone(),
            enabled: true,
        })
        .collect()
}

#[tokio::test]
async fn sunshine_9port_dirty_rule_and_configpush_hot_reload() {
    let _serial = TEST_LOCK.lock().await;
    let controller = ControllerHandle::spawn_ephemeral(None)
        .await
        .expect("spawn controller");
    let ctrl_url = controller.url();
    let token = controller.master_token.clone();
    let host_root = make_temp_dir("host-sunshine");
    let guest_root = make_temp_dir("guest-sunshine");
    let observer_root = make_temp_dir("observer-sunshine");

    let host = Arc::new(
        SessionManager::new(make_config(
            &ctrl_url,
            &token,
            "host",
            Some(host_root.clone()),
        ))
        .expect("host"),
    );
    let guest = Arc::new(
        SessionManager::new(make_config(
            &ctrl_url,
            &token,
            "guest-android",
            Some(guest_root.clone()),
        ))
        .expect("guest"),
    );
    let observer = Arc::new(
        SessionManager::new(make_config(
            &ctrl_url,
            &token,
            "observer",
            Some(observer_root.clone()),
        ))
        .expect("observer"),
    );

    establish_direct_udp_pair(&host, "guest-android", &guest, "host").await;
    establish_direct_udp_pair(&host, "observer", &observer, "host").await;

    let (host_ctrl, _host_ws) = run_controller_client(Arc::clone(&host));
    let (guest_ctrl, _guest_ws) = run_controller_client(Arc::clone(&guest));
    let (observer_ctrl, _observer_ws) = run_controller_client(Arc::clone(&observer));
    let http = reqwest::Client::new();
    wait_agents_registered(
        &http,
        &ctrl_url,
        &token,
        &["host", "guest-android", "observer"],
    )
    .await;

    let mut servers: Vec<JoinHandle<()>> = Vec::new();
    let mut tcp_targets = Vec::new();
    for _ in 0..4 {
        let (addr, task) = spawn_tcp_echo_server().await;
        tcp_targets.push(addr);
        servers.push(task);
    }
    let mut udp_targets = Vec::new();
    for _ in 0..5 {
        let (addr, task) = spawn_udp_echo_server().await;
        udp_targets.push(addr);
        servers.push(task);
    }
    let (observer_target, observer_task) = spawn_udp_echo_server().await;
    servers.push(observer_task);

    let mut tcp_listens = Vec::new();
    for _ in 0..4 {
        tcp_listens.push(pick_free_tcp_port().await);
    }
    let mut udp_listens = Vec::new();
    for _ in 0..5 {
        udp_listens.push(pick_free_udp_port().await);
    }
    let sunshine_rules = make_sunshine_rules(
        "guest-android",
        "host",
        &tcp_listens,
        &tcp_targets,
        &udp_listens,
        &udp_targets,
    );
    assert_eq!(sunshine_rules.len(), 9);
    assert_eq!(
        sunshine_rules
            .iter()
            .filter(|r| r.proto == MappingProto::Tcp)
            .count(),
        4
    );
    assert_eq!(
        sunshine_rules
            .iter()
            .filter(|r| r.proto == MappingProto::Udp)
            .count(),
        5
    );

    let port_mappings = to_port_mappings(&sunshine_rules, "guest-android", "host");
    let base_config = NetworkConfig {
        mode: NetworkMode::PortForward,
        transport_pref: TransportPreference::Ipv4Only,
        allow_relay: false,
        allow_file_proxy: false,
        members: vec![member("host"), member("guest-android")],
        port_mappings: port_mappings.clone(),
        ..NetworkConfig::default()
    };
    put_network(&http, &ctrl_url, &token, &base_config).await;
    wait_for_rules(&host, 9).await;
    wait_for_rules(&guest, 9).await;
    wait_for_rules(&observer, 9).await;
    wait_for_forwarders(&guest, 9).await;
    assert!(
        guest
            .failed_forwarder_bind_rule_ids_for_test()
            .await
            .is_empty(),
        "initial 9 Sunshine forwarders must bind cleanly"
    );
    assert!(!host.network_config().await.allow_relay);
    assert!(!guest.network_config().await.allow_relay);

    // 1) All 4 TCP rules forward bidirectionally (echo) through the encrypted tunnel.
    for (idx, rule) in sunshine_rules
        .iter()
        .filter(|r| r.proto == MappingProto::Tcp)
        .enumerate()
    {
        let payload = format!("wave20-tcp-sunshine-{idx}").into_bytes();
        assert!(
            tcp_echo_probe(rule.listen_socket, &payload).await,
            "TCP rule {} did not echo",
            rule.id
        );
    }

    // 2) All 5 UDP rules forward real 1392-byte datagrams (Frame::UdpFrag).
    //    Keep the control-channel client socket for the hot-reload traffic phase.
    let control_rule_id = "sunshine-guest-android-udp-4";
    let mut control_sock = None;
    let mut control_dest = None;
    for rule in sunshine_rules
        .iter()
        .filter(|r| r.proto == MappingProto::Udp)
    {
        let sock = UdpSocket::bind("127.0.0.1:0")
            .await
            .expect("bind UDP test client");
        let received =
            udp_1392_roundtrip(&sock, rule.listen_socket, 10, Duration::from_millis(2)).await;
        assert!(
            received >= 9,
            "UDP rule {} lost too many 1392-byte datagrams: {received}/10",
            rule.id
        );
        if rule.id == control_rule_id {
            control_sock = Some(sock);
            control_dest = Some(rule.listen_socket);
        }
    }
    let control_sock = control_sock.expect("control UDP client socket");
    let control_dest = control_dest.expect("control UDP destination");

    // 3) Dirty conflicting rule host -> observer on the exact UDP control port that
    //    host already hosts for Sunshine.  Host must skip the guest forwarder, not
    //    fail a bind, and keep serving guest-android's control stream.
    let dirty_rule_id = "dirty-host-to-observer-udp-control".to_string();
    let dirty_rule = PortMappingRule {
        id: dirty_rule_id.clone(),
        name: "Dirty conflicting host->observer UDP control".to_string(),
        preset: None,
        source_device_id: "host".to_string(),
        target_device_id: "observer".to_string(),
        proto: MappingProto::Udp,
        listen_addr: format!("127.0.0.1:{}", udp_targets[4].port()),
        target_addr: observer_target.to_string(),
        enabled: true,
    };
    let mut dirty_config = base_config.clone();
    dirty_config.port_mappings.push(dirty_rule);

    let host_generation = host
        .get_peer("guest-android")
        .await
        .expect("host has guest session")
        .session_gen;
    let guest_generation = guest
        .get_peer("host")
        .await
        .expect("guest has host session")
        .session_gen;

    // 4) Live ConfigPush hot reload while 1392-byte control UDP packets are flowing.
    let stream_task = tokio::spawn(udp_1392_stream(
        control_sock,
        control_dest,
        60,
        Duration::from_millis(20),
    ));
    tokio::time::sleep(Duration::from_millis(120)).await;
    for _ in 0..3 {
        put_network(&http, &ctrl_url, &token, &base_config).await;
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    for _ in 0..2 {
        put_network(&http, &ctrl_url, &token, &dirty_config).await;
        tokio::time::sleep(Duration::from_millis(40)).await;
    }

    // Wait for the dirty ConfigPush to land on host while the control stream is
    // still running, then collect the in-flight traffic result.
    for _ in 0..80 {
        if host
            .network_config()
            .await
            .port_mappings
            .iter()
            .any(|r| r.id == dirty_rule_id)
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        !stream_task.is_finished(),
        "dirty ConfigPush must apply while the control UDP stream is still in flight"
    );

    let (sent, received) = tokio::time::timeout(Duration::from_secs(10), stream_task)
        .await
        .expect("stream task timeout")
        .expect("stream task panicked");
    assert_eq!(sent, 60);
    assert_eq!(
        received, sent,
        "ConfigPush hot reload disrupted the control UDP stream ({received}/{sent})"
    );

    assert!(
        host.network_config()
            .await
            .port_mappings
            .iter()
            .any(|r| r.id == dirty_rule_id),
        "host did not receive dirty ConfigPush"
    );
    tokio::time::sleep(Duration::from_millis(150)).await;

    assert!(
        !host
            .guest_forwarder_rule_ids_for_test()
            .await
            .contains(&dirty_rule_id),
        "host must NOT start a guest forwarder on its own hosted UDP control port"
    );
    assert!(
        host.guest_forwarder_rule_ids_for_test().await.is_empty(),
        "host should have no guest forwarders for guest-sourced Sunshine rules"
    );
    assert!(
        !host
            .failed_forwarder_bind_rule_ids_for_test()
            .await
            .contains(&dirty_rule_id),
        "host must skip the conflicting rule, not attempt a bind and fail"
    );
    assert_eq!(
        guest.guest_forwarder_rule_ids_for_test().await.len(),
        9,
        "guest Sunshine forwarders must stay bound after dirty rule push"
    );
    assert_eq!(
        host.get_peer("guest-android")
            .await
            .expect("host guest session alive")
            .session_gen,
        host_generation,
        "ConfigPush must not replace the host<->guest session"
    );
    assert_eq!(
        guest
            .get_peer("host")
            .await
            .expect("guest host session alive")
            .session_gen,
        guest_generation,
        "ConfigPush must not replace the guest<->host session"
    );
    assert!(host
        .connected_peers()
        .await
        .contains(&"guest-android".to_string()));
    assert!(guest.connected_peers().await.contains(&"host".to_string()));

    // Confirm the control stream still works after the dirty ConfigPush too.
    let post_dirty_sock = UdpSocket::bind("127.0.0.1:0")
        .await
        .expect("bind post-dirty UDP client");
    let post_dirty =
        udp_1392_roundtrip(&post_dirty_sock, control_dest, 10, Duration::from_millis(2)).await;
    assert!(
        post_dirty >= 9,
        "control UDP stream did not recover after dirty ConfigPush: {post_dirty}/10"
    );

    // Observer must receive the dirty rule in its ConfigPush but must not be its source.
    assert!(observer
        .network_config()
        .await
        .port_mappings
        .iter()
        .any(|r| r.id == dirty_rule_id));
    assert!(observer
        .guest_forwarder_rule_ids_for_test()
        .await
        .is_empty());

    for task in servers {
        task.abort();
    }
    host_ctrl.shutdown();
    guest_ctrl.shutdown();
    observer_ctrl.shutdown();
    host.shutdown().await;
    guest.shutdown().await;
    observer.shutdown().await;
    controller.shutdown().await;
    let _ = std::fs::remove_dir_all(&host_root);
    let _ = std::fs::remove_dir_all(&guest_root);
    let _ = std::fs::remove_dir_all(&observer_root);
}

#[tokio::test]
async fn direct_fs_proxy_range_and_power_safety() {
    let _serial = TEST_LOCK.lock().await;
    let controller = ControllerHandle::spawn_ephemeral(None)
        .await
        .expect("spawn controller");
    let ctrl_url = controller.url();
    let token = controller.master_token.clone();
    let host_root = make_temp_dir("host-fs");
    let guest_root = make_temp_dir("guest-fs");

    let host = Arc::new(
        SessionManager::new(make_config(
            &ctrl_url,
            &token,
            "host",
            Some(host_root.clone()),
        ))
        .expect("host"),
    );
    let guest = Arc::new(
        SessionManager::new(make_config(
            &ctrl_url,
            &token,
            "guest-android",
            Some(guest_root.clone()),
        ))
        .expect("guest"),
    );
    establish_direct_udp_pair(&host, "guest-android", &guest, "host").await;

    let (host_ctrl, _host_ws) = run_controller_client(Arc::clone(&host));
    let (guest_ctrl, _guest_ws) = run_controller_client(Arc::clone(&guest));
    let http = reqwest::Client::new();
    wait_agents_registered(&http, &ctrl_url, &token, &["host", "guest-android"]).await;

    // Guest local API: opens the real encrypted CONTROL_RPC_RULE_IDX stream to host.
    let router = build_local_api_router(LocalApiState {
        manager: Arc::clone(&guest),
        controller: None,
        master_token: String::new(),
    });
    let api_listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind guest local api");
    let api_addr = api_listener.local_addr().expect("guest local api addr");
    let api_task = tokio::spawn(async move {
        let _ = axum::serve(api_listener, router).await;
    });
    let api_base = format!("http://{api_addr}");

    // Direct FS upload/download SHA-256 + Range 206 through the encrypted tunnel.
    let payload: Vec<u8> = (0..256 * 1024)
        .map(|i| ((i * 29 + 11) % 251) as u8)
        .collect();
    let expected_sha = hex::encode(Sha256::digest(&payload));
    let remote_file = host_root.join("wave20-direct.bin");
    let remote_path = remote_file.to_str().expect("utf8 path").to_string();

    let upload = http
        .post(format!("{api_base}/local-api/fs/upload"))
        .query(&[("peer", "host"), ("path", remote_path.as_str())])
        .header("content-type", "application/octet-stream")
        .body(payload.clone())
        .send()
        .await
        .expect("direct fs upload");
    assert_eq!(upload.status(), reqwest::StatusCode::OK);
    let upload_json: serde_json::Value = upload.json().await.expect("upload json");
    assert_eq!(upload_json["ok"], true);
    assert_eq!(upload_json["sha256"], expected_sha);

    let download = http
        .get(format!("{api_base}/local-api/fs/download"))
        .query(&[("peer", "host"), ("path", remote_path.as_str())])
        .send()
        .await
        .expect("direct fs download");
    assert_eq!(download.status(), reqwest::StatusCode::OK);
    let download_sha = download
        .headers()
        .get("x-content-sha256")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let download_bytes = download.bytes().await.expect("download bytes");
    assert_eq!(hex::encode(Sha256::digest(&download_bytes)), expected_sha);
    assert_eq!(download_sha.as_deref(), Some(expected_sha.as_str()));
    assert_eq!(download_bytes.as_ref(), payload.as_slice());

    let range = http
        .get(format!("{api_base}/local-api/fs/download"))
        .query(&[("peer", "host"), ("path", remote_path.as_str())])
        .header("Range", "bytes=0-65535")
        .send()
        .await
        .expect("direct fs range");
    assert_eq!(range.status(), reqwest::StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        range
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some("bytes 0-65535/262144")
    );
    assert_eq!(
        range.bytes().await.expect("range bytes").as_ref(),
        &payload[0..65536]
    );

    // Direct RPC power action must honor the host's dry-run policy.
    let mut rpc = guest
        .open_rpc_client("host")
        .await
        .expect("open direct rpc");
    let power = rpc
        .power_action(PowerActionKind::Reboot, 5, "wave20-direct")
        .await
        .expect("power dry-run");
    assert!(power.accepted);
    assert!(power.dry_run);
    assert_eq!(
        power.executed_command,
        format_power_command(cfg!(windows), PowerActionKind::Reboot, 5).join(" ")
    );
    rpc.close().await;

    // Emergency File Proxy is opt-in and still forbidden for power actions.
    let disabled_roots = http
        .get(format!("{ctrl_url}/api/v1/proxy-fs/roots?device=host"))
        .header("Authorization", format!("Bearer {token}"))
        .send()
        .await
        .expect("proxy roots disabled");
    assert_eq!(disabled_roots.status(), reqwest::StatusCode::FORBIDDEN);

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

    let proxy_cfg = NetworkConfig {
        allow_relay: false,
        allow_file_proxy: true,
        members: vec![member("host"), member("guest-android")],
        transport_pref: TransportPreference::Ipv4Only,
        ..NetworkConfig::default()
    };
    put_network(&http, &ctrl_url, &token, &proxy_cfg).await;
    for _ in 0..80 {
        if host.network_config().await.allow_file_proxy {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(host.network_config().await.allow_file_proxy);
    assert!(!host.network_config().await.allow_relay);

    let proxy_file = host_root.join("wave20-proxy.bin");
    let proxy_path = proxy_file.to_str().expect("utf8 proxy path").to_string();
    let proxy_upload = http
        .post(format!("{ctrl_url}/api/v1/proxy-fs/upload"))
        .header("Authorization", format!("Bearer {token}"))
        .header("content-type", "application/octet-stream")
        .query(&[("device", "host"), ("path", proxy_path.as_str())])
        .body(payload.clone())
        .send()
        .await
        .expect("proxy upload");
    assert_eq!(proxy_upload.status(), reqwest::StatusCode::OK);
    let proxy_json: serde_json::Value = proxy_upload.json().await.expect("proxy upload json");
    assert_eq!(proxy_json["ok"], true);
    assert_eq!(proxy_json["sha256"], expected_sha);

    let proxy_range = http
        .get(format!("{ctrl_url}/api/v1/proxy-fs/download"))
        .header("Authorization", format!("Bearer {token}"))
        .header("Range", "bytes=0-65535")
        .query(&[("device", "host"), ("path", proxy_path.as_str())])
        .send()
        .await
        .expect("proxy range download");
    assert_eq!(proxy_range.status(), reqwest::StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        proxy_range
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some("bytes 0-65535/262144")
    );
    assert_eq!(
        proxy_range
            .bytes()
            .await
            .expect("proxy range bytes")
            .as_ref(),
        &payload[0..65536]
    );

    let proxy_power = controller
        .state
        .send_file_proxy_request(
            "host",
            RpcOp::PowerAction {
                action: PowerActionKind::Shutdown,
                delay_secs: 30,
                confirm_token: "wave20-proxy".to_string(),
            },
            Duration::from_secs(5),
        )
        .await;
    assert!(
        matches!(proxy_power, Err(ProxyError::PowerActionForbidden)),
        "power action over file proxy must be forbidden, got {proxy_power:?}"
    );

    // Rule indices remain stable across the 9 Sunshine rules (used by both TCP/UDP paths).
    let indices = assign_rule_indices(&port_mappings_for_index_test());
    assert_eq!(indices.len(), 9);
    let mut ids: Vec<&String> = indices.keys().collect();
    ids.sort();
    assert_eq!(ids.len(), 9);

    api_task.abort();
    host_ctrl.shutdown();
    guest_ctrl.shutdown();
    host.shutdown().await;
    guest.shutdown().await;
    controller.shutdown().await;
    let _ = std::fs::remove_dir_all(&host_root);
    let _ = std::fs::remove_dir_all(&guest_root);
}

fn port_mappings_for_index_test() -> Vec<PortMappingRule> {
    (0..9)
        .map(|idx| PortMappingRule {
            id: format!("sunshine-index-{idx}"),
            name: format!("rule-{idx}"),
            preset: Some("sunshine".to_string()),
            source_device_id: "guest-android".to_string(),
            target_device_id: "host".to_string(),
            proto: if idx < 4 {
                MappingProto::Tcp
            } else {
                MappingProto::Udp
            },
            listen_addr: format!("127.0.0.1:{}", 47000 + idx),
            target_addr: format!("127.0.0.1:{}", 48000 + idx),
            enabled: true,
        })
        .collect()
}
