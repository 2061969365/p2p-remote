use std::collections::HashSet;
use std::sync::Arc;

use p2p_core::quality::{
    analyze_fec_frames, decode_quality_packet, encode_quality_packet, QualityHeader, HEADER_SIZE,
    QUALITY_MAGIC,
};
use p2p_core::{run_quality_probe, QualityConfig, QualityRole};
use tokio::net::UdpSocket;

#[test]
fn uupq_header_round_trip_and_rejection() {
    let hdr = QualityHeader {
        seq: 42,
        tx_ns: 1_234_567_890_123,
        echo_seq: 41,
        echo_tx_ns: 1_234_567_000_000,
    };

    let pkt = encode_quality_packet(&hdr, 128);
    assert_eq!(pkt.len(), 128);
    assert_eq!(&pkt[..4], &QUALITY_MAGIC);

    let decoded = decode_quality_packet(&pkt).expect("valid UUPQ packet should decode");
    assert_eq!(decoded, hdr);

    // Minimum-size packet clamps cleanly to HEADER_SIZE.
    let min_pkt = encode_quality_packet(&hdr, 8);
    assert_eq!(min_pkt.len(), HEADER_SIZE);
    assert_eq!(decode_quality_packet(&min_pkt), Some(hdr));

    // Truncated packet is rejected.
    assert_eq!(decode_quality_packet(&pkt[..HEADER_SIZE - 1]), None);
    assert_eq!(decode_quality_packet(&[]), None);

    // Invalid magic is rejected.
    let mut bad_magic = pkt.clone();
    bad_magic[0] = b'X';
    assert_eq!(decode_quality_packet(&bad_magic), None);
}

#[tokio::test]
async fn bidirectional_loopback_probe_zero_loss() {
    let sock_a = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let sock_b = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let addr_a = sock_a.local_addr().unwrap();
    let addr_b = sock_b.local_addr().unwrap();

    let cfg = QualityConfig {
        pps: 120.0,
        packet_size: 256,
        duration_s: 0.4,
        drain_s: 0.25,
        role: QualityRole::Both,
        fec_pct: 20,
    };

    let (res_a, res_b) = tokio::join!(
        run_quality_probe(sock_a, addr_b, cfg.clone()),
        run_quality_probe(sock_b, addr_a, cfg)
    );
    let res_a = res_a.unwrap();
    let res_b = res_b.unwrap();

    for res in [&res_a, &res_b] {
        assert_eq!(res.role, QualityRole::Both);
        assert!(res.sent >= 20, "expected >=20 sent, got {}", res.sent);
        assert_eq!(res.received, res.sent);
        assert_eq!(res.forward_loss_pct, 0.0);
        assert_eq!(res.reverse_loss_pct, 0.0);
        assert_eq!(res.max_burst_loss, 0);
        assert_eq!(res.ooo_count, 0);
        assert_eq!(res.dup_count, 0);
        assert!(res.goodput_mbps > 0.0);
        assert!(res.rtt_min_ms >= 0.0);
        assert!(res.rtt_max_ms >= res.rtt_p95_ms);
        assert!(res.rtt_p95_ms >= res.rtt_p50_ms);
        assert!(res.rtt_p50_ms >= res.rtt_min_ms);
        assert!(!res.buckets.is_empty());
        assert_eq!(res.fec_summary.unrecoverable_frames, 0);
        assert_eq!(res.fec_summary.frame_loss_pct, 0.0);
        assert!(res.elapsed_s >= 0.4);
    }
}

#[tokio::test]
async fn asymmetric_sender_receiver_loopback() {
    let sock_tx = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let sock_rx = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let addr_tx = sock_tx.local_addr().unwrap();
    let addr_rx = sock_rx.local_addr().unwrap();

    let tx_cfg = QualityConfig {
        pps: 100.0,
        packet_size: 512,
        duration_s: 0.35,
        drain_s: 0.25,
        role: QualityRole::Sender,
        fec_pct: 20,
    };
    let rx_cfg = QualityConfig {
        role: QualityRole::Receiver,
        ..tx_cfg.clone()
    };

    let (tx_res, rx_res) = tokio::join!(
        run_quality_probe(sock_tx, addr_rx, tx_cfg),
        run_quality_probe(sock_rx, addr_tx, rx_cfg)
    );
    let tx_res = tx_res.unwrap();
    let rx_res = rx_res.unwrap();

    assert_eq!(tx_res.role, QualityRole::Sender);
    assert!(tx_res.sent >= 15, "expected >=15 sent, got {}", tx_res.sent);
    assert_eq!(tx_res.received, tx_res.sent);
    assert_eq!(tx_res.forward_loss_pct, 0.0);
    assert!(tx_res.goodput_mbps > 0.0);
    assert!(!tx_res.buckets.is_empty());

    assert_eq!(rx_res.role, QualityRole::Receiver);
    assert_eq!(rx_res.sent, 0);
    assert_eq!(rx_res.received, tx_res.sent);
    assert_eq!(rx_res.forward_loss_pct, 0.0);
    assert_eq!(rx_res.max_burst_loss, 0);
    assert!(rx_res.goodput_mbps > 0.0);
    assert_eq!(rx_res.fec_summary.unrecoverable_frames, 0);
}

#[test]
fn fec_frame_loss_clean_recovered_and_unrecoverable() {
    // 600 pps @ 60 fps => 10 packets per frame.
    // With 20% FEC => ceil(10 * 20 / 120) = 2 parity shards per frame.
    let mut seen: HashSet<u32> = (0..50).collect();

    // Frame 0 (0..10): clean (0 lost).
    // Frame 1 (10..20): 2 lost => recovered by FEC (not clean, not unrecoverable).
    seen.remove(&12);
    seen.remove(&13);
    // Frame 2 (20..30): 4 lost => unrecoverable burst (> 2 parity shards).
    seen.remove(&21);
    seen.remove(&22);
    seen.remove(&23);
    seen.remove(&24);
    // Frame 3 (30..40): clean.
    // Frame 4 (40..50): clean.

    let summary = analyze_fec_frames(&seen, 50, 600.0, 60, 20);
    assert_eq!(summary.total_frames, 5);
    assert_eq!(summary.clean_frames, 3);
    assert_eq!(summary.unrecoverable_frames, 1);
    assert_eq!(summary.fec_pct, 20);
    assert!((summary.frame_loss_pct - 20.0).abs() < 1e-6);

    // Without FEC (0%), both frame 1 and frame 2 are unrecoverable.
    let no_fec = analyze_fec_frames(&seen, 50, 600.0, 60, 0);
    assert_eq!(no_fec.total_frames, 5);
    assert_eq!(no_fec.clean_frames, 3);
    assert_eq!(no_fec.unrecoverable_frames, 2);
    assert!((no_fec.frame_loss_pct - 40.0).abs() < 1e-6);
}
