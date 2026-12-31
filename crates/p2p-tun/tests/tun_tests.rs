use std::collections::HashMap;
use std::net::Ipv4Addr;

use p2p_proto::MemberConfig;
use p2p_tun::router::{
    build_ipv4_test_packet, ipv4_header_checksum, parse_ipv4_dst, parse_ipv4_src, Ipv4Cidr,
    MeshRouter, TUN_DATAGRAM_CHANNEL_ID,
};
use p2p_tun::{MemoryTun, TunBackend, TunConfig, TunDevice, DEFAULT_TUN_MTU, DEFAULT_TUN_NAME};

#[test]
fn defaults_and_constants_match_spec() {
    let cfg = TunConfig::default();
    assert_eq!(cfg.name, DEFAULT_TUN_NAME);
    assert_eq!(cfg.name, "p2p0");
    assert_eq!(cfg.mtu, DEFAULT_TUN_MTU);
    assert_eq!(cfg.mtu, 1280);
    assert_eq!(cfg.prefix_len(), 24);
    assert!(cfg.validate().is_ok());

    assert_eq!(TUN_DATAGRAM_CHANNEL_ID, p2p_proto::TUN_CHANNEL_ID);
    assert_eq!(TUN_DATAGRAM_CHANNEL_ID, 0xFFFD);

    let bad_mask = TunConfig {
        netmask: Ipv4Addr::new(255, 0, 255, 0),
        ..TunConfig::default()
    };
    assert!(bad_mask.validate().is_err());

    let bad_mtu = TunConfig {
        mtu: 40,
        ..TunConfig::default()
    };
    assert!(bad_mtu.validate().is_err());
}

#[test]
fn ipv4_builder_and_parser_roundtrip() {
    let src = Ipv4Addr::new(10, 3, 2, 1);
    let dst = Ipv4Addr::new(10, 3, 2, 2);
    let payload = b"hello-mesh";

    let pkt = build_ipv4_test_packet(src, dst, payload);
    assert_eq!(pkt.len(), 20 + payload.len());
    assert_eq!(parse_ipv4_src(&pkt), Some(src));
    assert_eq!(parse_ipv4_dst(&pkt), Some(dst));
    assert_eq!(&pkt[20..], payload);

    // Verifying RFC 1071 checksum over a valid header including checksum field yields 0.
    assert_eq!(ipv4_header_checksum(&pkt[..20]), 0);

    // Short packet rejected.
    assert_eq!(parse_ipv4_dst(&pkt[..10]), None);
    assert_eq!(parse_ipv4_src(&pkt[..10]), None);

    // IPv6 version nibble rejected.
    let mut ipv6 = pkt.clone();
    ipv6[0] = 0x60;
    assert_eq!(parse_ipv4_dst(&ipv6), None);
    assert_eq!(parse_ipv4_src(&ipv6), None);

    // Invalid IHL (< 5) rejected.
    let mut bad_ihl = pkt.clone();
    bad_ihl[0] = 0x44;
    assert_eq!(parse_ipv4_dst(&bad_ihl), None);
}

#[test]
fn cidr_parsing_and_matching() {
    let cidr = Ipv4Cidr::parse("192.168.10.0/24").expect("valid CIDR");
    assert_eq!(cidr.prefix_len(), 24);
    assert!(cidr.contains(Ipv4Addr::new(192, 168, 10, 1)));
    assert!(cidr.contains(Ipv4Addr::new(192, 168, 10, 254)));
    assert!(!cidr.contains(Ipv4Addr::new(192, 168, 11, 1)));

    assert!(Ipv4Cidr::parse("10.0.0.0/33").is_none());
    assert!(Ipv4Cidr::parse("not-a-cidr").is_none());
}

fn three_node_members() -> Vec<MemberConfig> {
    vec![
        MemberConfig {
            device_id: "node-a".to_string(),
            name: "Node A".to_string(),
            virtual_ip: Some("10.3.2.1".to_string()),
            shared_routes: vec!["192.168.0.0/16".to_string()],
            role_hint: Some("host".to_string()),
        },
        MemberConfig {
            device_id: "node-b".to_string(),
            name: "Node B".to_string(),
            virtual_ip: Some("10.3.2.2".to_string()),
            shared_routes: vec!["192.168.10.0/24".to_string()],
            role_hint: None,
        },
        MemberConfig {
            device_id: "node-c".to_string(),
            name: "Node C".to_string(),
            virtual_ip: Some("10.3.2.3".to_string()),
            shared_routes: vec!["172.16.5.0/24".to_string()],
            role_hint: None,
        },
    ]
}

#[test]
fn mesh_router_three_node_and_subnet_matching() {
    let router = MeshRouter::new();
    router.update_routes(&three_node_members());
    assert_eq!(router.route_count(), 3);
    assert_eq!(router.subnet_route_count(), 3);

    let a = Ipv4Addr::new(10, 3, 2, 1);
    let b = Ipv4Addr::new(10, 3, 2, 2);
    let c = Ipv4Addr::new(10, 3, 2, 3);

    // Direct 3-node mesh routes.
    assert_eq!(
        router.resolve_peer(&build_ipv4_test_packet(a, b, b"a->b")),
        Some("node-b".to_string())
    );
    assert_eq!(
        router.resolve_peer(&build_ipv4_test_packet(b, c, b"b->c")),
        Some("node-c".to_string())
    );
    assert_eq!(
        router.resolve_peer(&build_ipv4_test_packet(c, a, b"c->a")),
        Some("node-a".to_string())
    );

    // Longest-prefix subnet match: /24 on node-b beats /16 on node-a.
    assert_eq!(
        router.resolve_peer(&build_ipv4_test_packet(
            c,
            Ipv4Addr::new(192, 168, 10, 42),
            b"lan"
        )),
        Some("node-b".to_string())
    );
    assert_eq!(
        router.resolve_peer(&build_ipv4_test_packet(
            c,
            Ipv4Addr::new(192, 168, 20, 42),
            b"lan"
        )),
        Some("node-a".to_string())
    );
    assert_eq!(
        router.resolve_peer(&build_ipv4_test_packet(
            a,
            Ipv4Addr::new(172, 16, 5, 9),
            b"lab"
        )),
        Some("node-c".to_string())
    );

    // Unknown destination is dropped (returns None).
    assert_eq!(
        router.resolve_peer(&build_ipv4_test_packet(
            a,
            Ipv4Addr::new(8, 8, 8, 8),
            b"drop"
        )),
        None
    );

    // Invalid packet is dropped.
    assert_eq!(router.resolve_peer(b"junk"), None);
}

#[tokio::test]
async fn memory_tun_three_node_mesh_forwarding_zero_loss() {
    let members = three_node_members();
    let router = MeshRouter::new();
    router.update_routes(&members);

    let (tun_a, mut handle_a) = MemoryTun::pair(&TunConfig {
        name: "p2p-a".to_string(),
        address: Ipv4Addr::new(10, 3, 2, 1),
        ..TunConfig::default()
    });
    let (tun_b, mut handle_b) = MemoryTun::pair(&TunConfig {
        name: "p2p-b".to_string(),
        address: Ipv4Addr::new(10, 3, 2, 2),
        ..TunConfig::default()
    });
    let (tun_c, mut handle_c) = MemoryTun::pair(&TunConfig {
        name: "p2p-c".to_string(),
        address: Ipv4Addr::new(10, 3, 2, 3),
        ..TunConfig::default()
    });

    let dev_a = TunDevice::Memory(tun_a);
    let dev_b = TunDevice::Memory(tun_b);
    let dev_c = TunDevice::Memory(tun_c);
    assert_eq!(dev_a.backend(), TunBackend::Memory);
    assert_eq!(dev_a.mtu(), DEFAULT_TUN_MTU);

    let mut nodes: HashMap<&str, &TunDevice> = HashMap::new();
    nodes.insert("node-a", &dev_a);
    nodes.insert("node-b", &dev_b);
    nodes.insert("node-c", &dev_c);

    // Inject packets for all ordered pairs (10.3.2.1 <-> 10.3.2.2 <-> 10.3.2.3).
    let flows = [
        (
            "node-a",
            Ipv4Addr::new(10, 3, 2, 1),
            Ipv4Addr::new(10, 3, 2, 2),
            "msg-a-to-b",
        ),
        (
            "node-a",
            Ipv4Addr::new(10, 3, 2, 1),
            Ipv4Addr::new(10, 3, 2, 3),
            "msg-a-to-c",
        ),
        (
            "node-b",
            Ipv4Addr::new(10, 3, 2, 2),
            Ipv4Addr::new(10, 3, 2, 1),
            "msg-b-to-a",
        ),
        (
            "node-b",
            Ipv4Addr::new(10, 3, 2, 2),
            Ipv4Addr::new(10, 3, 2, 3),
            "msg-b-to-c",
        ),
        (
            "node-c",
            Ipv4Addr::new(10, 3, 2, 3),
            Ipv4Addr::new(10, 3, 2, 1),
            "msg-c-to-a",
        ),
        (
            "node-c",
            Ipv4Addr::new(10, 3, 2, 3),
            Ipv4Addr::new(10, 3, 2, 2),
            "msg-c-to-b",
        ),
    ];

    for (src_id, src_ip, dst_ip, tag) in flows {
        let pkt = build_ipv4_test_packet(src_ip, dst_ip, tag.as_bytes());
        match src_id {
            "node-a" => handle_a.inject_inbound(pkt).await.expect("inject a"),
            "node-b" => handle_b.inject_inbound(pkt).await.expect("inject b"),
            "node-c" => handle_c.inject_inbound(pkt).await.expect("inject c"),
            _ => unreachable!(),
        }
    }

    // Forward 2 packets out of each node via MeshRouter.
    let mut forwarded = 0usize;
    let mut dropped = 0usize;
    let mut buf = [0u8; 2048];

    for src_id in ["node-a", "node-b", "node-c"] {
        let src_dev = nodes[src_id];
        for _ in 0..2 {
            let n = src_dev.read_packet(&mut buf).await.expect("read pkt");
            let pkt = &buf[..n];
            if let Some(peer_id) = router.resolve_peer(pkt) {
                nodes[peer_id.as_str()]
                    .write_packet(pkt)
                    .await
                    .expect("forward pkt");
                forwarded += 1;
            } else {
                dropped += 1;
            }
        }
    }

    assert_eq!(forwarded, 6);
    assert_eq!(dropped, 0);

    // Verify each node received exactly its 2 expected packets intact.
    for (handle, expected_tags) in [
        (&mut handle_a, vec!["msg-b-to-a", "msg-c-to-a"]),
        (&mut handle_b, vec!["msg-a-to-b", "msg-c-to-b"]),
        (&mut handle_c, vec!["msg-a-to-c", "msg-b-to-c"]),
    ] {
        let mut received = Vec::new();
        for _ in 0..2 {
            let pkt = handle.recv_outbound().await.expect("outbound pkt");
            assert!(parse_ipv4_dst(&pkt).is_some());
            received.push(String::from_utf8(pkt[20..].to_vec()).expect("utf8"));
        }
        received.sort();
        let mut expected: Vec<String> = expected_tags.into_iter().map(str::to_string).collect();
        expected.sort();
        assert_eq!(received, expected);
    }

    // Packets exceeding MTU are rejected on write.
    let oversized = vec![0u8; (DEFAULT_TUN_MTU as usize) + 1];
    assert!(dev_a.write_packet(&oversized).await.is_err());
}

#[cfg(target_os = "linux")]
#[tokio::test]
#[ignore = "requires root/CAP_NET_ADMIN and P2P_RUN_TUN_TESTS=1"]
async fn linux_dev_net_tun_create_and_ip_assign() {
    if std::env::var("P2P_RUN_TUN_TESTS").as_deref() != Ok("1") {
        eprintln!("skipping linux TUN test: set P2P_RUN_TUN_TESTS=1");
        return;
    }

    let cfg = TunConfig {
        name: "p2p-test0".to_string(),
        address: Ipv4Addr::new(10, 200, 0, 1),
        netmask: Ipv4Addr::new(255, 255, 255, 0),
        mtu: DEFAULT_TUN_MTU,
    };
    let tun = p2p_tun::LinuxTun::create(&cfg).expect("create linux TUN");
    p2p_tun::configure_linux_interface(tun.name(), cfg.address, cfg.prefix_len(), cfg.mtu)
        .expect("configure linux TUN interface");
    assert_eq!(tun.backend(), TunBackend::LinuxDevNetTun);
    assert_eq!(tun.mtu(), DEFAULT_TUN_MTU);
}

#[cfg(windows)]
#[test]
fn windows_wintun_availability_probe_does_not_panic() {
    let available = p2p_tun::is_wintun_available();
    if !available {
        let err = p2p_tun::WindowsTun::create(&TunConfig::default()).err();
        assert!(matches!(err, Some(p2p_tun::TunError::WintunNotFound(_))));
    }
}
