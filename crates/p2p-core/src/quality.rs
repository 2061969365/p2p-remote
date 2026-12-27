//! Direct-UDP quality probe (`UUPQ`) with asymmetric roles and 60fps RS-FEC frame loss analysis.
//!
//! Ported from Python `p2p-repro/punch/quality.py` into async Tokio UDP for `p2p-core`.
//!
//! Wire format (big-endian, 28-byte header, padded to `packet_size >= 28`):
//! - `[0..4]`: `QUALITY_MAGIC` (`b"UUPQ"`)
//! - `[4..8]`: `seq: u32` (forward probe sequence; `0` on pure echo packets)
//! - `[8..16]`: `tx_ns: u64` (sender monotonic timestamp in ns; `> 0` identifies a forward probe)
//! - `[16..20]`: `echo_seq: u32` (echoed probe sequence)
//! - `[20..28]`: `echo_tx_ns: u64` (echoed sender timestamp in ns; `> 0` identifies an echo)

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::net::UdpSocket;
use tokio::time;

/// 4-byte protocol magic identifying quality probe packets.
pub const QUALITY_MAGIC: [u8; 4] = *b"UUPQ";

/// Fixed size of the `UUPQ` header in bytes (`4 + 4 + 8 + 4 + 8 = 28`).
pub const HEADER_SIZE: usize = 28;

/// Minimum allowed UDP packet size in bytes.
pub const MIN_PACKET_SIZE: usize = HEADER_SIZE;

/// Maximum allowed UDP packet size in bytes (avoids IPv4 fragmentation).
pub const MAX_PACKET_SIZE: usize = 1472;

/// Default video frame rate used for RS-FEC frame loss analysis.
pub const DEFAULT_FEC_FPS: u32 = 60;

/// Decoded `UUPQ` packet header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct QualityHeader {
    /// Forward probe sequence number (`0` for pure echo packets).
    pub seq: u32,
    /// Sender transmit timestamp in nanoseconds (`> 0` for forward probes).
    pub tx_ns: u64,
    /// Echoed sequence number from a received forward probe.
    pub echo_seq: u32,
    /// Echoed transmit timestamp in nanoseconds (`> 0` for echo packets).
    pub echo_tx_ns: u64,
}

/// Role assumed by this endpoint during a quality probe.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum QualityRole {
    /// Full-duplex: send paced forward probes and echo peer probes.
    #[default]
    Both,
    /// Transmit paced forward probes and measure RTT/loss from peer echoes.
    Sender,
    /// Echo incoming forward probes and measure one-way receive loss/goodput.
    Receiver,
}

/// Configuration for [`run_quality_probe`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QualityConfig {
    /// Target probe rate in packets per second.
    pub pps: f64,
    /// Total UDP payload size in bytes (must be in `[HEADER_SIZE, MAX_PACKET_SIZE]`).
    pub packet_size: usize,
    /// Active probe duration in seconds.
    pub duration_s: f64,
    /// Trailing drain window in seconds to collect in-flight packets/echoes.
    pub drain_s: f64,
    /// Probe role (`Both`, `Sender`, or `Receiver`).
    pub role: QualityRole,
    /// Reed-Solomon FEC overhead percentage used in 60fps frame loss analysis.
    pub fec_pct: u8,
}

impl Default for QualityConfig {
    fn default() -> Self {
        Self {
            pps: 100.0,
            packet_size: 1200,
            duration_s: 5.0,
            drain_s: 0.5,
            role: QualityRole::Both,
            fec_pct: 20,
        }
    }
}

/// Per-second stability summary bucket.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StabilityBucket {
    /// Zero-based second index from probe start.
    pub second: u32,
    /// Packets sent in this bucket (0 in `Receiver` role).
    pub sent: u64,
    /// Unique packets/echoes received corresponding to this bucket.
    pub received: u64,
    /// Packet loss percentage for this bucket.
    pub loss_pct: f64,
    /// Goodput in megabits per second for this bucket.
    pub goodput_mbps: f64,
    /// Mean RTT in milliseconds for echoed probes in this bucket, if any.
    pub avg_rtt_ms: Option<f64>,
}

/// Summary of 60fps Reed-Solomon FEC frame recoverability analysis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FecFrameSummary {
    /// Total frames evaluated.
    pub total_frames: u64,
    /// Frames with zero packet loss.
    pub clean_frames: u64,
    /// Frames whose loss exceeded the available FEC parity shards.
    pub unrecoverable_frames: u64,
    /// Percentage of evaluated frames that were unrecoverable.
    pub frame_loss_pct: f64,
    /// FEC overhead percentage used for the analysis.
    pub fec_pct: u8,
}

/// Aggregated result of a [`run_quality_probe`] run.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QualityResult {
    /// Role used during the probe.
    pub role: QualityRole,
    /// Forward probes transmitted (0 in `Receiver` role).
    pub sent: u64,
    /// Unique responses (for `Both`/`Sender`) or forward probes (for `Receiver`) received.
    pub received: u64,
    /// Estimated forward-path packet loss percentage.
    pub forward_loss_pct: f64,
    /// Estimated reverse-path packet loss percentage.
    pub reverse_loss_pct: f64,
    /// Longest contiguous run of missing sequence numbers.
    pub max_burst_loss: u64,
    /// Count of out-of-order unique packets received.
    pub ooo_count: u64,
    /// Count of duplicate packets received.
    pub dup_count: u64,
    /// Measured goodput in megabits per second.
    pub goodput_mbps: f64,
    /// Minimum observed RTT in milliseconds.
    pub rtt_min_ms: f64,
    /// Arithmetic mean RTT in milliseconds.
    pub rtt_avg_ms: f64,
    /// Median (p50) RTT in milliseconds.
    pub rtt_p50_ms: f64,
    /// 95th percentile RTT in milliseconds.
    pub rtt_p95_ms: f64,
    /// 99th percentile RTT in milliseconds.
    pub rtt_p99_ms: f64,
    /// Maximum observed RTT in milliseconds.
    pub rtt_max_ms: f64,
    /// RFC 3550 smoothed inter-packet RTT jitter in milliseconds.
    pub jitter_ms: f64,
    /// Per-second stability buckets.
    pub buckets: Vec<StabilityBucket>,
    /// 60fps RS-FEC frame recoverability summary.
    pub fec_summary: FecFrameSummary,
    /// Total elapsed wall-clock time including drain, in seconds.
    pub elapsed_s: f64,
}

/// Encode a `UUPQ` header and deterministically pad the packet to `packet_size`.
///
/// `packet_size` is clamped to `[MIN_PACKET_SIZE, MAX_PACKET_SIZE]`.
pub fn encode_quality_packet(header: &QualityHeader, packet_size: usize) -> Vec<u8> {
    let size = packet_size.clamp(MIN_PACKET_SIZE, MAX_PACKET_SIZE);
    let mut buf = Vec::with_capacity(size);
    buf.extend_from_slice(&QUALITY_MAGIC);
    buf.extend_from_slice(&header.seq.to_be_bytes());
    buf.extend_from_slice(&header.tx_ns.to_be_bytes());
    buf.extend_from_slice(&header.echo_seq.to_be_bytes());
    buf.extend_from_slice(&header.echo_tx_ns.to_be_bytes());
    for i in HEADER_SIZE..size {
        buf.push(((i.wrapping_mul(37)).wrapping_add(17) & 0xFF) as u8);
    }
    buf
}

/// Decode a `UUPQ` header from the front of `buf`.
///
/// Returns `None` if `buf` is shorter than [`HEADER_SIZE`] or does not start
/// with [`QUALITY_MAGIC`].
pub fn decode_quality_packet(buf: &[u8]) -> Option<QualityHeader> {
    if buf.len() < HEADER_SIZE {
        return None;
    }
    if buf[0..4] != QUALITY_MAGIC {
        return None;
    }
    let seq = u32::from_be_bytes(buf[4..8].try_into().ok()?);
    let tx_ns = u64::from_be_bytes(buf[8..16].try_into().ok()?);
    let echo_seq = u32::from_be_bytes(buf[16..20].try_into().ok()?);
    let echo_tx_ns = u64::from_be_bytes(buf[20..28].try_into().ok()?);
    Some(QualityHeader {
        seq,
        tx_ns,
        echo_seq,
        echo_tx_ns,
    })
}

/// Compute 60fps (or custom `fps`) Reed-Solomon FEC frame recoverability summary.
pub fn analyze_fec_frames(
    seen_seqs: &HashSet<u32>,
    total_expected: u64,
    pps: f64,
    fps: u32,
    fec_pct: u8,
) -> FecFrameSummary {
    if total_expected == 0 || fps == 0 {
        return FecFrameSummary {
            total_frames: 0,
            clean_frames: 0,
            unrecoverable_frames: 0,
            frame_loss_pct: 0.0,
            fec_pct,
        };
    }

    let pkts_per_frame = (pps / f64::from(fps)).round().max(1.0) as u64;
    let fec_shards = if fec_pct == 0 || pkts_per_frame <= 1 {
        0
    } else {
        let pct = f64::from(fec_pct);
        let raw = (pkts_per_frame as f64 * pct / (100.0 + pct) + 0.999_999).floor() as u64;
        raw.max(1).min(pkts_per_frame - 1)
    };

    let mut clean_frames = 0u64;
    let mut recovered_frames = 0u64;
    let mut unrecoverable_frames = 0u64;
    let min_partial = pkts_per_frame / 2;

    let mut start = 0u64;
    while start < total_expected {
        let end = (start + pkts_per_frame).min(total_expected);
        let frame_len = end - start;
        if frame_len < pkts_per_frame && frame_len < min_partial {
            break;
        }
        let mut lost = 0u64;
        for seq in start..end {
            if let Ok(s) = u32::try_from(seq) {
                if !seen_seqs.contains(&s) {
                    lost += 1;
                }
            }
        }
        if lost == 0 {
            clean_frames += 1;
        } else if lost <= fec_shards {
            recovered_frames += 1;
        } else {
            unrecoverable_frames += 1;
        }
        start = end;
    }

    let total_frames = clean_frames + recovered_frames + unrecoverable_frames;
    let frame_loss_pct = if total_frames > 0 {
        100.0 * unrecoverable_frames as f64 / total_frames as f64
    } else {
        0.0
    };

    FecFrameSummary {
        total_frames,
        clean_frames,
        unrecoverable_frames,
        frame_loss_pct,
        fec_pct,
    }
}

fn percentile(sorted: &[f64], pct: f64) -> f64 {
    let n = sorted.len();
    if n == 0 {
        return 0.0;
    }
    if n == 1 {
        return sorted[0];
    }
    let pos = (pct / 100.0) * (n - 1) as f64;
    let lo = pos.floor() as usize;
    let hi = (lo + 1).min(n - 1);
    let frac = pos - lo as f64;
    sorted[lo] + frac * (sorted[hi] - sorted[lo])
}

fn max_loss_burst(total_expected: u64, seen: &HashSet<u32>) -> u64 {
    let mut best = 0u64;
    let mut cur = 0u64;
    for seq in 0..total_expected {
        let present = u32::try_from(seq).is_ok_and(|s| seen.contains(&s));
        if present {
            cur = 0;
        } else {
            cur += 1;
            if cur > best {
                best = cur;
            }
        }
    }
    best
}

fn is_soft_udp_error(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::WouldBlock
            | io::ErrorKind::Interrupted
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
    )
}

fn validate_config(cfg: &QualityConfig) -> io::Result<()> {
    if !cfg.pps.is_finite() || cfg.pps <= 0.0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("pps must be finite and > 0, got {}", cfg.pps),
        ));
    }
    if cfg.packet_size < MIN_PACKET_SIZE || cfg.packet_size > MAX_PACKET_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "packet_size must be in [{MIN_PACKET_SIZE}, {MAX_PACKET_SIZE}], got {}",
                cfg.packet_size
            ),
        ));
    }
    if !cfg.duration_s.is_finite() || cfg.duration_s <= 0.0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("duration_s must be finite and > 0, got {}", cfg.duration_s),
        ));
    }
    if !cfg.drain_s.is_finite() || cfg.drain_s < 0.0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("drain_s must be finite and >= 0, got {}", cfg.drain_s),
        ));
    }
    Ok(())
}

/// Run a `UUPQ` direct-UDP quality probe against `peer` over `sock`.
///
/// Handles `Both` (full-duplex), `Sender` (probe-only), and `Receiver` (echo-only)
/// roles cleanly, drains in-flight packets after `cfg.duration_s`, and ignores
/// transient Windows/POSIX UDP soft errors (`ConnectionReset`, `ConnectionAborted`).
pub async fn run_quality_probe(
    sock: Arc<UdpSocket>,
    peer: SocketAddr,
    cfg: QualityConfig,
) -> io::Result<QualityResult> {
    validate_config(&cfg)?;

    let start = Instant::now();
    let probe_dur = Duration::from_secs_f64(cfg.duration_s);
    let drain_dur = Duration::from_secs_f64(cfg.drain_s);
    let probe_end = start + probe_dur;
    let drain_end = probe_end + drain_dur;
    let send_interval = Duration::from_secs_f64(1.0 / cfg.pps);
    let can_send = matches!(cfg.role, QualityRole::Both | QualityRole::Sender);
    let can_echo = matches!(cfg.role, QualityRole::Both | QualityRole::Receiver);

    // Outgoing forward probe / incoming echo tracking.
    let mut sent: u64 = 0;
    let mut next_seq: u32 = 0;
    let mut sent_times_ns: HashMap<u32, u64> = HashMap::new();
    let mut sent_bucket: HashMap<u32, u32> = HashMap::new();
    let mut seen_echoes: HashSet<u32> = HashSet::new();
    let mut echo_dups: u64 = 0;
    let mut echo_ooo: u64 = 0;
    let mut max_echo_seq: Option<u32> = None;

    // RTT and RFC 3550 jitter tracking.
    let mut rtts_ms: Vec<f64> = Vec::new();
    let mut prev_rtt_ms: Option<f64> = None;
    let mut jitter_ms: f64 = 0.0;

    // Incoming forward probe tracking (used for Receiver role and forward loss in Both).
    let mut seen_rx_probes: HashSet<u32> = HashSet::new();
    let mut rx_probe_dups: u64 = 0;
    let mut rx_probe_ooo: u64 = 0;
    let mut max_rx_probe_seq: Option<u32> = None;
    let mut rx_probe_bytes: u64 = 0;

    // Per-second stability buckets.
    let mut bucket_sent: BTreeMap<u32, u64> = BTreeMap::new();
    let mut bucket_recv: BTreeMap<u32, u64> = BTreeMap::new();
    let mut bucket_bytes: BTreeMap<u32, u64> = BTreeMap::new();
    let mut bucket_rtts: BTreeMap<u32, Vec<f64>> = BTreeMap::new();

    let mut recv_buf = vec![0u8; MAX_PACKET_SIZE + 64];

    loop {
        let now = Instant::now();
        if now >= drain_end {
            break;
        }

        // Send paced forward probes during the active window.
        let mut next_send_at = probe_end;
        if can_send && now < probe_end {
            let mut burst = 0usize;
            while burst < 64 {
                let tick = Instant::now();
                if tick >= probe_end {
                    break;
                }
                let scheduled = start + send_interval.mul_f64(sent as f64);
                if tick < scheduled {
                    next_send_at = scheduled.min(probe_end);
                    break;
                }
                let tx_ns = (tick.duration_since(start).as_nanos() as u64).max(1);
                let seq = next_seq;
                let pkt = encode_quality_packet(
                    &QualityHeader {
                        seq,
                        tx_ns,
                        echo_seq: 0,
                        echo_tx_ns: 0,
                    },
                    cfg.packet_size,
                );
                let b_idx = tick.duration_since(start).as_secs() as u32;
                match sock.send_to(&pkt, peer).await {
                    Ok(_) => {
                        sent_times_ns.insert(seq, tx_ns);
                        sent_bucket.insert(seq, b_idx);
                        *bucket_sent.entry(b_idx).or_insert(0) += 1;
                        sent += 1;
                        next_seq = next_seq.wrapping_add(1);
                    }
                    Err(e) if is_soft_udp_error(&e) => {
                        next_send_at = (tick + Duration::from_millis(1)).min(probe_end);
                        break;
                    }
                    Err(e) => return Err(e),
                }
                burst += 1;
                next_send_at = (start + send_interval.mul_f64(sent as f64)).min(probe_end);
            }
        }

        let wake_at = if now < probe_end {
            next_send_at.min(probe_end)
        } else {
            drain_end
        };
        let sleep_dur = wake_at
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(20));

        tokio::select! {
            recv = sock.recv_from(&mut recv_buf) => {
                match recv {
                    Ok((len, src)) => {
                        let Some(hdr) = decode_quality_packet(&recv_buf[..len]) else {
                            continue;
                        };
                        let recv_now = Instant::now();
                        let recv_ns = (recv_now.duration_since(start).as_nanos() as u64).max(1);

                        // Forward probe packet.
                        if hdr.tx_ns > 0 {
                            let b_idx = recv_now.duration_since(start).as_secs() as u32;
                            if seen_rx_probes.contains(&hdr.seq) {
                                rx_probe_dups += 1;
                            } else {
                                seen_rx_probes.insert(hdr.seq);
                                rx_probe_bytes += len as u64;
                                if let Some(prev_max) = max_rx_probe_seq {
                                    if hdr.seq < prev_max {
                                        rx_probe_ooo += 1;
                                    } else {
                                        max_rx_probe_seq = Some(hdr.seq);
                                    }
                                } else {
                                    max_rx_probe_seq = Some(hdr.seq);
                                }
                                if cfg.role == QualityRole::Receiver {
                                    *bucket_recv.entry(b_idx).or_insert(0) += 1;
                                    *bucket_bytes.entry(b_idx).or_insert(0) += len as u64;
                                }
                            }

                            if can_echo {
                                let echo = encode_quality_packet(
                                    &QualityHeader {
                                        seq: 0,
                                        tx_ns: 0,
                                        echo_seq: hdr.seq,
                                        echo_tx_ns: hdr.tx_ns,
                                    },
                                    len.clamp(MIN_PACKET_SIZE, MAX_PACKET_SIZE),
                                );
                                match sock.send_to(&echo, src).await {
                                    Ok(_) => {}
                                    Err(e) if is_soft_udp_error(&e) => {}
                                    Err(e) => return Err(e),
                                }
                            }
                        }

                        // Echo response packet.
                        if hdr.echo_tx_ns > 0 && can_send {
                            if seen_echoes.contains(&hdr.echo_seq) {
                                echo_dups += 1;
                            } else if let Some(&orig_tx_ns) = sent_times_ns.get(&hdr.echo_seq) {
                                seen_echoes.insert(hdr.echo_seq);
                                if let Some(prev_max) = max_echo_seq {
                                    if hdr.echo_seq < prev_max {
                                        echo_ooo += 1;
                                    } else {
                                        max_echo_seq = Some(hdr.echo_seq);
                                    }
                                } else {
                                    max_echo_seq = Some(hdr.echo_seq);
                                }

                                let rtt_ms = recv_ns.saturating_sub(orig_tx_ns) as f64 / 1_000_000.0;
                                rtts_ms.push(rtt_ms);
                                if let Some(prev) = prev_rtt_ms {
                                    let d = (rtt_ms - prev).abs();
                                    jitter_ms += (d - jitter_ms) / 16.0;
                                }
                                prev_rtt_ms = Some(rtt_ms);

                                let b_idx = sent_bucket.get(&hdr.echo_seq).copied().unwrap_or(0);
                                *bucket_recv.entry(b_idx).or_insert(0) += 1;
                                *bucket_bytes.entry(b_idx).or_insert(0) += len as u64;
                                bucket_rtts.entry(b_idx).or_default().push(rtt_ms);
                            }
                        }
                    }
                    Err(e) if is_soft_udp_error(&e) => {}
                    Err(e) => return Err(e),
                }
            }
            _ = time::sleep(sleep_dur) => {}
        }
    }

    let elapsed_s = start.elapsed().as_secs_f64().max(1e-6);
    let active_s = cfg.duration_s.max(1e-6);

    let (
        received,
        forward_loss_pct,
        reverse_loss_pct,
        burst,
        ooo_count,
        dup_count,
        goodput_mbps,
        fec_summary,
    ) = match cfg.role {
        QualityRole::Receiver => {
            let unique_rx = seen_rx_probes.len() as u64;
            let expected = max_rx_probe_seq.map_or(0, |m| u64::from(m) + 1);
            let fwd_loss = if expected > 0 {
                (100.0 * expected.saturating_sub(unique_rx) as f64 / expected as f64)
                    .clamp(0.0, 100.0)
            } else {
                0.0
            };
            let goodput = (rx_probe_bytes as f64 * 8.0) / (active_s * 1_000_000.0);
            let fec = analyze_fec_frames(
                &seen_rx_probes,
                expected,
                cfg.pps,
                DEFAULT_FEC_FPS,
                cfg.fec_pct,
            );
            (
                unique_rx,
                fwd_loss,
                0.0,
                max_loss_burst(expected, &seen_rx_probes),
                rx_probe_ooo,
                rx_probe_dups,
                goodput,
                fec,
            )
        }
        QualityRole::Sender => {
            let unique_echo = seen_echoes.len() as u64;
            let echo_loss = if sent > 0 {
                (100.0 * sent.saturating_sub(unique_echo) as f64 / sent as f64).clamp(0.0, 100.0)
            } else {
                0.0
            };
            let goodput =
                (unique_echo as f64 * cfg.packet_size as f64 * 8.0) / (active_s * 1_000_000.0);
            let fec = analyze_fec_frames(&seen_echoes, sent, cfg.pps, DEFAULT_FEC_FPS, cfg.fec_pct);
            (
                unique_echo,
                echo_loss,
                0.0,
                max_loss_burst(sent, &seen_echoes),
                echo_ooo,
                echo_dups,
                goodput,
                fec,
            )
        }
        QualityRole::Both => {
            let unique_echo = seen_echoes.len() as u64;
            let rev_loss = if sent > 0 {
                (100.0 * sent.saturating_sub(unique_echo) as f64 / sent as f64).clamp(0.0, 100.0)
            } else {
                0.0
            };
            let rx_expected = max_rx_probe_seq.map_or(0, |m| u64::from(m) + 1);
            let fwd_loss = if rx_expected > 0 {
                let unique_rx = seen_rx_probes.len() as u64;
                (100.0 * rx_expected.saturating_sub(unique_rx) as f64 / rx_expected as f64)
                    .clamp(0.0, 100.0)
            } else {
                rev_loss
            };
            let goodput =
                (unique_echo as f64 * cfg.packet_size as f64 * 8.0) / (active_s * 1_000_000.0);
            let fec = analyze_fec_frames(&seen_echoes, sent, cfg.pps, DEFAULT_FEC_FPS, cfg.fec_pct);
            (
                unique_echo,
                fwd_loss,
                rev_loss,
                max_loss_burst(sent, &seen_echoes),
                echo_ooo,
                echo_dups,
                goodput,
                fec,
            )
        }
    };

    let (rtt_min_ms, rtt_avg_ms, rtt_p50_ms, rtt_p95_ms, rtt_p99_ms, rtt_max_ms) =
        if rtts_ms.is_empty() {
            (0.0, 0.0, 0.0, 0.0, 0.0, 0.0)
        } else {
            let mut sorted = rtts_ms;
            sorted.sort_by(|a, b| a.total_cmp(b));
            let sum: f64 = sorted.iter().sum();
            (
                sorted[0],
                sum / sorted.len() as f64,
                percentile(&sorted, 50.0),
                percentile(&sorted, 95.0),
                percentile(&sorted, 99.0),
                sorted[sorted.len() - 1],
            )
        };

    let max_bucket = bucket_sent.keys().chain(bucket_recv.keys()).copied().max();
    let mut buckets = Vec::new();
    if let Some(max_b) = max_bucket {
        for sec in 0..=max_b {
            let b_sent = bucket_sent.get(&sec).copied().unwrap_or(0);
            let b_recv = bucket_recv.get(&sec).copied().unwrap_or(0);
            let b_bytes = bucket_bytes.get(&sec).copied().unwrap_or(0);
            let loss_pct = if b_sent > 0 {
                (100.0 * b_sent.saturating_sub(b_recv) as f64 / b_sent as f64).clamp(0.0, 100.0)
            } else {
                0.0
            };
            let goodput_mbps = (b_bytes as f64 * 8.0) / 1_000_000.0;
            let avg_rtt_ms = bucket_rtts.get(&sec).and_then(|v| {
                if v.is_empty() {
                    None
                } else {
                    Some(v.iter().sum::<f64>() / v.len() as f64)
                }
            });
            buckets.push(StabilityBucket {
                second: sec,
                sent: b_sent,
                received: b_recv,
                loss_pct,
                goodput_mbps,
                avg_rtt_ms,
            });
        }
    }

    Ok(QualityResult {
        role: cfg.role,
        sent,
        received,
        forward_loss_pct,
        reverse_loss_pct,
        max_burst_loss: burst,
        ooo_count,
        dup_count,
        goodput_mbps,
        rtt_min_ms,
        rtt_avg_ms,
        rtt_p50_ms,
        rtt_p95_ms,
        rtt_p99_ms,
        rtt_max_ms,
        jitter_ms,
        buckets,
        fec_summary,
        elapsed_s,
    })
}
