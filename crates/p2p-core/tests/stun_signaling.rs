//! Offline golden-vector and loopback tests for `p2p_core::stun` and `p2p_core::signaling`.

use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use p2p_core::signaling::{SignalingClient, SignalingError};
use p2p_core::stun::{
    build_binding_request, discover_mapped, format_server, normalize_server, parse_mapped_address,
    probe_nat_behavior, probe_nat_behavior_concurrent, probe_socket_multi_stun,
    ATTR_XOR_MAPPED_ADDRESS, BINDING_SUCCESS_RESPONSE, MAGIC_COOKIE,
};
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};

#[derive(Deserialize)]
struct VectorsFile {
    stun: StunVectors,
}

#[derive(Deserialize)]
struct StunVectors {
    binding_request: BindingRequestVector,
    valid_responses: Vec<ValidResponseVector>,
    malformed_responses: Vec<MalformedResponseVector>,
}

#[derive(Deserialize)]
struct BindingRequestVector {
    txid_hex: String,
    packet_hex: String,
}

#[derive(Deserialize)]
struct ValidResponseVector {
    name: String,
    expected_txid_hex: String,
    response_hex: String,
    expected_ip: String,
    expected_port: u16,
}

#[derive(Deserialize)]
struct MalformedResponseVector {
    name: String,
    expected_txid_hex: String,
    response_hex: String,
}

fn decode_hex(s: &str) -> Vec<u8> {
    assert!(
        s.len().is_multiple_of(2),
        "hex string must have even length: {s}"
    );
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn to_txid(s: &str) -> [u8; 12] {
    let bytes = decode_hex(s);
    bytes.try_into().expect("txid must be 12 bytes")
}

fn build_xor_mapped_response_v4(txid: &[u8; 12], ip: Ipv4Addr, port: u16) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(32);
    pkt.extend_from_slice(&BINDING_SUCCESS_RESPONSE.to_be_bytes());
    pkt.extend_from_slice(&12u16.to_be_bytes());
    pkt.extend_from_slice(&MAGIC_COOKIE.to_be_bytes());
    pkt.extend_from_slice(txid);

    pkt.extend_from_slice(&ATTR_XOR_MAPPED_ADDRESS.to_be_bytes());
    pkt.extend_from_slice(&8u16.to_be_bytes());
    pkt.push(0);
    pkt.push(0x01); // IPv4
    let xport = port ^ (MAGIC_COOKIE >> 16) as u16;
    pkt.extend_from_slice(&xport.to_be_bytes());
    let cookie_bytes = MAGIC_COOKIE.to_be_bytes();
    for (o, c) in ip.octets().iter().zip(cookie_bytes.iter()) {
        pkt.push(*o ^ *c);
    }
    pkt
}

async fn spawn_mock_stun_server(mapped_ip: Ipv4Addr, base_port: u16, step: u16) -> String {
    let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = sock.local_addr().unwrap();
    tokio::spawn(async move {
        let mut buf = [0u8; 2048];
        let mut next_port = base_port;
        loop {
            let Ok((n, peer)) = sock.recv_from(&mut buf).await else {
                break;
            };
            if n < 20 {
                continue;
            }
            let txid: [u8; 12] = buf[8..20].try_into().unwrap();
            let resp = build_xor_mapped_response_v4(&txid, mapped_ip, next_port);
            let _ = sock.send_to(&resp, peer).await;
            next_port = next_port.saturating_add(step);
        }
    });
    format_server(&addr.ip().to_string(), addr.port())
}

async fn spawn_mock_http_server(responses: Vec<(u16, &'static str, &'static str)>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let queue = Arc::new(Mutex::new(VecDeque::from(responses)));
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _peer)) = listener.accept().await else {
                break;
            };
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).await;
            let (status, reason, body) = {
                let mut guard = queue.lock().unwrap();
                guard.pop_front().unwrap_or((200, "OK", r#"{"ok":true}"#))
            };
            let resp = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    });
    format!("http://{addr}")
}

#[test]
fn stun_golden_vectors_parity() {
    let raw = std::fs::read_to_string("../../tests/golden/vectors.json")
        .expect("read golden vectors.json");
    let vectors: VectorsFile = serde_json::from_str(&raw).expect("parse vectors.json");

    let txid = to_txid(&vectors.stun.binding_request.txid_hex);
    let (built, returned_txid) = build_binding_request(Some(txid));
    assert_eq!(returned_txid, txid);
    assert_eq!(
        built.as_slice(),
        decode_hex(&vectors.stun.binding_request.packet_hex).as_slice()
    );

    for case in &vectors.stun.valid_responses {
        let expected_txid = to_txid(&case.expected_txid_hex);
        let resp_bytes = decode_hex(&case.response_hex);
        let parsed = parse_mapped_address(&resp_bytes, Some(&expected_txid))
            .unwrap_or_else(|e| panic!("valid case '{}' failed: {e}", case.name));
        let expected_ip: IpAddr = case.expected_ip.parse().unwrap();
        assert_eq!(
            parsed,
            SocketAddr::new(expected_ip, case.expected_port),
            "case {}",
            case.name
        );
    }

    for case in &vectors.stun.malformed_responses {
        let expected_txid = to_txid(&case.expected_txid_hex);
        let resp_bytes = decode_hex(&case.response_hex);
        let err = parse_mapped_address(&resp_bytes, Some(&expected_txid));
        assert!(
            err.is_err(),
            "malformed case '{}' unexpectedly succeeded",
            case.name
        );
    }
}

#[test]
fn stun_normalize_and_format_server() {
    assert_eq!(
        normalize_server("stun.example.com", 3478).unwrap(),
        ("stun.example.com".to_string(), 3478)
    );
    assert_eq!(
        normalize_server("stun://stun.example.com:19302", 3478).unwrap(),
        ("stun.example.com".to_string(), 19302)
    );
    assert_eq!(
        normalize_server("[2001:db8::1]:3478", 19302).unwrap(),
        ("2001:db8::1".to_string(), 3478)
    );
    assert_eq!(
        normalize_server("2001:db8::1", 3478).unwrap(),
        ("2001:db8::1".to_string(), 3478)
    );
    assert!(normalize_server("", 3478).is_err());
    assert!(normalize_server("host:0", 3478).is_err());
    assert!(normalize_server("[2001:db8::1", 3478).is_err());

    assert_eq!(format_server("1.2.3.4", 3478), "1.2.3.4:3478");
    assert_eq!(format_server("2001:db8::1", 3478), "[2001:db8::1]:3478");
}

#[tokio::test]
async fn stun_discover_mapped_loopback() {
    let s1 = spawn_mock_stun_server(Ipv4Addr::new(203, 0, 113, 10), 42000, 0).await;
    let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let res = discover_mapped(
        &sock,
        std::slice::from_ref(&s1),
        Duration::from_millis(500),
        1,
    )
    .await;
    assert!(res.ok());
    assert_eq!(res.server.as_deref(), Some(s1.as_str()));
    assert_eq!(res.mapped, Some("203.0.113.10:42000".parse().unwrap()));
}

#[tokio::test]
async fn stun_multi_probe_eim_and_dedup() {
    let s1 = spawn_mock_stun_server(Ipv4Addr::new(198, 51, 100, 1), 41234, 0).await;
    let s2 = spawn_mock_stun_server(Ipv4Addr::new(198, 51, 100, 1), 41234, 0).await;
    let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();

    // Two distinct endpoints returning the same mapped IP:port => EIM.
    let probe =
        probe_socket_multi_stun(&sock, &[s1.clone(), s2], Duration::from_millis(500), 1).await;
    assert_eq!(probe.mapping_behavior, "eim");
    assert_eq!(probe.distinct_ports, vec![41234]);

    // Duplicate same endpoint twice => insufficient after deduplication.
    let dedup =
        probe_socket_multi_stun(&sock, &[s1.clone(), s1], Duration::from_millis(500), 1).await;
    assert_eq!(dedup.mapping_behavior, "insufficient");
}

#[tokio::test]
async fn stun_probe_nat_behavior_multi_modes() {
    let s1 = spawn_mock_stun_server(Ipv4Addr::new(198, 51, 100, 2), 41000, 0).await;
    let s2 = spawn_mock_stun_server(Ipv4Addr::new(198, 51, 100, 2), 41002, 0).await;
    let s3 = spawn_mock_stun_server(Ipv4Addr::new(198, 51, 100, 2), 41004, 0).await;

    let sock0 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let sock1 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let sockets = vec![sock0, sock1];
    let servers = vec![s1, s2, s3];

    let summary_first = probe_nat_behavior(
        &sockets,
        &servers,
        Duration::from_millis(500),
        1,
        "multi-first",
    )
    .await
    .unwrap();
    assert_eq!(summary_first.probe_mode, "multi-first");
    assert_eq!(summary_first.probes.len(), 2);
    assert_eq!(summary_first.probes[0].mapping_behavior, "edm_linear");
    assert_eq!(summary_first.probes[1].mapping_behavior, "insufficient");
    assert_eq!(summary_first.inferred_nat_type, 2); // NAT_LINEAR_SYMMETRIC
    assert_eq!(summary_first.inferred_port_step, 2);

    let summary_all = probe_nat_behavior(
        &sockets,
        &servers,
        Duration::from_millis(500),
        1,
        "multi-all",
    )
    .await
    .unwrap();
    assert_eq!(summary_all.probes[1].mapping_behavior, "edm_linear");

    let bad_mode =
        probe_nat_behavior(&sockets, &servers, Duration::from_millis(500), 1, "bogus").await;
    assert!(bad_mode.is_err());
}

#[tokio::test]
async fn stun_descending_stun_order_still_classifies_linear_symmetric() {
    let ip = Ipv4Addr::new(198, 51, 100, 9);
    let high = spawn_mock_stun_server(ip, 45008, 0).await;
    let mid = spawn_mock_stun_server(ip, 45004, 0).await;
    let low = spawn_mock_stun_server(ip, 45000, 0).await;

    let sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let sockets = vec![Arc::clone(&sock)];
    let servers = vec![high, mid, low];

    let summary = probe_nat_behavior(
        &sockets,
        &servers,
        Duration::from_millis(500),
        1,
        "multi-first",
    )
    .await
    .unwrap();
    assert_eq!(summary.probes[0].mapping_behavior, "edm_linear");
    assert_eq!(summary.probes[0].same_socket_deltas, vec![4, 4]);
    assert_eq!(summary.inferred_nat_type, 2);
    assert_eq!(summary.inferred_port_step, 4);
    assert_eq!(summary.classification_reason, "edm_linear_same_socket");

    let concurrent = probe_nat_behavior_concurrent(
        &sockets,
        &servers,
        Duration::from_millis(800),
        1,
        "multi-first",
    )
    .await
    .unwrap();
    assert_eq!(concurrent.probes[0].mapping_behavior, "edm_linear");
    assert_eq!(concurrent.inferred_nat_type, 2);
    assert_eq!(concurrent.inferred_port_step, 4);
    assert_eq!(concurrent.same_socket_delta, Some(4));
    assert_eq!(concurrent.classification_reason, "edm_linear_same_socket");
}

#[tokio::test]
async fn signaling_health_and_join_retry_202_to_200() {
    let base_url = spawn_mock_http_server(vec![
        (200, "OK", r#"{"ok":true}"#),
        (
            202,
            "Accepted",
            r#"{"room":"secret","role":"controller","pending":true}"#,
        ),
        (
            200,
            "OK",
            r#"{"room":"secret","role":"controller","peer_candidates":[["198.51.100.9",45678]]}"#,
        ),
    ])
    .await;

    let client = SignalingClient::new(&base_url).unwrap();
    assert!(client.health(Duration::from_secs(2)).await.unwrap());

    let peers = client
        .join_room(
            "secret-room",
            "controller",
            &[("203.0.113.1".to_string(), 40000)],
            Duration::from_secs(3),
            Duration::from_millis(20),
        )
        .await
        .unwrap();
    assert_eq!(peers, vec![("198.51.100.9".to_string(), 45678)]);
}

#[tokio::test]
async fn signaling_immediate_4xx_errors() {
    for (status, reason) in [(400, "Bad Request"), (409, "Conflict")] {
        let base_url = spawn_mock_http_server(vec![(status, reason, r#"{"error":"nope"}"#)]).await;
        let client = SignalingClient::new(&base_url).unwrap();
        let err = client
            .join_room(
                "room-4xx",
                "controlled",
                &[("203.0.113.2".to_string(), 40001)],
                Duration::from_secs(2),
                Duration::from_millis(20),
            )
            .await
            .unwrap_err();
        match err {
            SignalingError::Http { status: got, .. } => assert_eq!(got, status),
            other => panic!("expected SignalingError::Http({status}), got {other:?}"),
        }
    }
}

#[tokio::test]
async fn signaling_timeout_on_persistent_202() {
    let base_url = spawn_mock_http_server(vec![
        (202, "Accepted", r#"{"pending":true}"#),
        (202, "Accepted", r#"{"pending":true}"#),
        (202, "Accepted", r#"{"pending":true}"#),
        (202, "Accepted", r#"{"pending":true}"#),
    ])
    .await;
    let client = SignalingClient::new(&base_url).unwrap();
    let err = client
        .join_room(
            "very-secret-room-name",
            "controller",
            &[("203.0.113.3".to_string(), 40002)],
            Duration::from_millis(120),
            Duration::from_millis(30),
        )
        .await
        .unwrap_err();
    match err {
        SignalingError::Timeout(_, detail) => {
            assert!(
                !detail.contains("very-secret-room-name"),
                "room name must be redacted"
            );
        }
        other => panic!("expected SignalingError::Timeout, got {other:?}"),
    }
}
