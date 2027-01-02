//! Encrypted multiplexed tunnel session with reliable ordered TCP streams,
//! zero-HoL UDP datagram channels, heartbeat RTT, idle timeout, and
//! authenticated peer address migration.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{Error, ErrorKind, Result as IoResult};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot, RwLock};
use tokio::task::JoinHandle;
use tracing::{debug, info};

use crate::crypto::{
    is_data_packet, is_handshake_packet, CryptoError, HandshakeState, SessionCipher,
};
use crate::frame::{decode_frame, encode_frame, Frame, MAX_STREAM_CHUNK};
use crate::transport::TunnelTransport;

const HANDSHAKE_EARLY_RETRY_INTERVAL: Duration = Duration::from_millis(50);
const HANDSHAKE_EARLY_RETRY_ROUNDS: u32 = 3;
const HANDSHAKE_RETRY_INTERVAL: Duration = Duration::from_millis(150);

fn handshake_retry_interval(attempt: u32) -> Duration {
    if attempt < HANDSHAKE_EARLY_RETRY_ROUNDS {
        HANDSHAKE_EARLY_RETRY_INTERVAL
    } else {
        HANDSHAKE_RETRY_INTERVAL
    }
}
const REQUEST_MAGIC: [u8; 4] = [0x05, 0x84, 0x95, 0x04];
const RESPONSE_MAGIC: [u8; 4] = [0xFE, 0x73, 0xA4, 0xC6];
const STREAM_RECV_CHANNEL_CAP: usize = 256;
const MAX_REORDER_CHUNKS: usize = 2048;
const EVENT_CHANNEL_CAP: usize = 2048;
const MAX_PENDING_TCP_EVENTS: usize = 256;
const TCP_EVENT_RESERVE: usize = 64;
const MAX_TCP_OPEN_RETRIES: u8 = 10;
const TCP_OPEN_TIMEOUT: Duration = Duration::from_secs(30);
const STREAM_UNACKED_STALL_TIMEOUT: Duration = Duration::from_secs(45);
/// Maximum UDP payload length routed through the dedicated high-priority
/// interactive queue (mouse/keyboard input, TCP ACKs, ICMP pings).
const INTERACTIVE_UDP_MAX_LEN: usize = 200;
const PRIO_CMD_CHANNEL_CAP: usize = 256;
const CMD_CHANNEL_CAP: usize = 512;
/// Maximum TCP stream/retransmit frames flushed per `SessionWorker` select turn
/// so bulk TCP bursts never stall interactive UDP/TUN datagrams or heartbeats.
const MAX_STREAM_FLUSH_PER_TURN: usize = 32;
const UDP_FEC_MAX_GROUPS: usize = 32;
const UDP_FEC_MAX_SEEN: usize = 1024;
const UDP_FEC_RX_PARITY_TTL: Duration = Duration::from_secs(30);
const IDLE_HEARTBEAT_AFTER: Duration = Duration::from_secs(15);
const IDLE_HEARTBEAT_MAX_INTERVAL: Duration = Duration::from_secs(5);

fn compute_heartbeat_interval(
    base_interval: Duration,
    idle_timeout: Duration,
    payload_idle_elapsed: Duration,
) -> Duration {
    let base = base_interval.max(Duration::from_millis(200));
    if payload_idle_elapsed < IDLE_HEARTBEAT_AFTER {
        return base;
    }
    // Relax heartbeat up to 5s when completely idle, while preserving >= 3
    // heartbeat opportunities before `idle_timeout` expires.
    let safe_max = (idle_timeout / 3).min(IDLE_HEARTBEAT_MAX_INTERVAL);
    base.max(safe_max)
}
const UDP_FRAG_THRESHOLD: usize = 1280;
const UDP_FRAG_CHUNK_SIZE: usize = 1240;
const UDP_FRAG_MAX_INFLIGHT: usize = 1024;
const UDP_FRAG_TTL: Duration = Duration::from_millis(500);
const UDP_FRAG_MAX_FRAGS: usize = 8;
const UDP_FRAG_COMPLETED_CAP: usize = 1024;
/// High bit of `UdpFec.group_id` marks a parity frame protecting a fragmented
/// UDP datagram (`msg_id` occupies the low 31 bits; `k` is the fragment count).
/// This reuses the existing `UdpFec` wire format without changing any frame layout.
const UDP_FRAG_FEC_TAG: u32 = 0x8000_0000;
const ZERO_WINDOW_PROBE_INTERVAL: Duration = Duration::from_millis(200);
const MAX_CONSECUTIVE_FATAL_SEND_ERRORS: u8 = 2;
const UDP_LOSS_WINDOW: Duration = Duration::from_secs(3);
/// Remote-reported UDP RX loss decays back to 0% if no fresh report arrives within 2x window.
const REMOTE_UDP_LOSS_TTL: Duration = Duration::from_secs(6);
/// Upper loss cutoff (%) for adaptive XOR FEC: >=15% indicates queue/bandwidth congestion
/// where adding +25% parity worsens bufferbloat instead of recovering bursts.
const ADAPTIVE_FEC_CONGESTION_CUTOFF_PCT: f64 = 15.0;

fn adaptive_fec_effective_k(base_k: u8, loss_pct: f64) -> Option<u8> {
    if base_k < 2 || loss_pct < 1.0 || loss_pct >= ADAPTIVE_FEC_CONGESTION_CUTOFF_PCT {
        None
    } else if loss_pct < 5.0 {
        Some(base_k.max(8))
    } else {
        Some(base_k)
    }
}

fn adaptive_frag2_fec_enabled(loss_pct: f64) -> bool {
    (2.0..ADAPTIVE_FEC_CONGESTION_CUTOFF_PCT).contains(&loss_pct)
}
const PATH_PROBE_IDLE_THRESHOLD: Duration = Duration::from_millis(1500);
const PATH_PROBE_MIN_INTERVAL: Duration = Duration::from_millis(400);
/// Minimum cooldown between stray-`TcpData` `TcpRst` replies for the same unknown `stream_id`.
const STRAY_RST_COOLDOWN: Duration = Duration::from_millis(50);
const STRAY_RST_TRACK_MAX: usize = 256;
const STRAY_RST_TTL: Duration = Duration::from_secs(10);

fn is_fatal_unreachable_error(err: &Error) -> bool {
    matches!(
        err.kind(),
        ErrorKind::NetworkUnreachable | ErrorKind::HostUnreachable | ErrorKind::AddrNotAvailable
    ) || matches!(err.raw_os_error(), Some(10051) | Some(10065))
}

struct UdpFragReassembly {
    frag_count: u8,
    frags: Vec<Option<Vec<u8>>>,
    received: usize,
    parity: Option<Vec<u8>>,
    recovered: bool,
    created_at: Instant,
}

impl UdpFragReassembly {
    fn new(frag_count: u8) -> Self {
        Self {
            frag_count,
            frags: vec![None; frag_count as usize],
            received: 0,
            parity: None,
            recovered: false,
            created_at: Instant::now(),
        }
    }

    fn insert(&mut self, frag_idx: u8, payload: Vec<u8>) -> bool {
        let idx = frag_idx as usize;
        if idx >= self.frags.len() {
            return false;
        }
        if self.frags[idx].is_none() {
            self.frags[idx] = Some(payload);
            self.received += 1;
        }
        self.try_recover_fragment();
        self.received == self.frag_count as usize
    }

    fn insert_parity(&mut self, parity: Vec<u8>) {
        if self.parity.is_none() {
            self.parity = Some(parity);
        }
        self.try_recover_fragment();
    }

    fn try_recover_fragment(&mut self) {
        if self.recovered || self.received + 1 != self.frag_count as usize {
            return;
        }
        let mut recovered = match self.parity.as_ref() {
            Some(parity) if parity.len() >= 2 => parity.clone(),
            _ => return,
        };
        let Some(missing_idx) = self.frags.iter().position(Option::is_none) else {
            return;
        };
        for frag in self.frags.iter().flatten() {
            xor_into(&mut recovered, frag);
        }
        if recovered.len() < 2 {
            return;
        }
        let orig_len = u16::from_be_bytes([recovered[0], recovered[1]]) as usize;
        if orig_len > UDP_FRAG_CHUNK_SIZE || orig_len > recovered.len() - 2 {
            return;
        }
        self.frags[missing_idx] = Some(recovered[2..2 + orig_len].to_vec());
        self.received += 1;
        self.recovered = true;
        self.parity = None;
    }

    fn assemble(self) -> Vec<u8> {
        let total: usize = self
            .frags
            .iter()
            .filter_map(|f| f.as_ref().map(Vec::len))
            .sum();
        let mut out = Vec::with_capacity(total);
        for chunk in self.frags.into_iter().flatten() {
            out.extend_from_slice(&chunk);
        }
        out
    }
}

fn xor_into(acc: &mut Vec<u8>, payload: &[u8]) {
    let len = payload.len().min(u16::MAX as usize) as u16;
    let encoded_len = 2 + len as usize;
    if acc.len() < encoded_len {
        acc.resize(encoded_len, 0);
    }
    let len_bytes = len.to_be_bytes();
    acc[0] ^= len_bytes[0];
    acc[1] ^= len_bytes[1];
    for (dst, &src) in acc[2..encoded_len].iter_mut().zip(&payload[..len as usize]) {
        *dst ^= src;
    }
}

struct UdpFecTxGroup {
    group_id: u32,
    k: u8,
    count: u8,
    parity: Vec<u8>,
}

/// 3-second sliding-window estimator of real wire UDP packet loss on the receive side.
#[derive(Debug, Default)]
struct UdpLossEstimator {
    channel_highest_seq: HashMap<u16, u32>,
    samples: VecDeque<(Instant, u64, u64)>,
    window_expected: u64,
    window_received: u64,
    fec_recoveries: VecDeque<Instant>,
}

impl UdpLossEstimator {
    fn prune(&mut self, now: Instant) {
        while let Some(&(ts, expected, received)) = self.samples.front() {
            if now.saturating_duration_since(ts) > UDP_LOSS_WINDOW {
                self.samples.pop_front();
                self.window_expected = self.window_expected.saturating_sub(expected);
                self.window_received = self.window_received.saturating_sub(received);
            } else {
                break;
            }
        }
        while let Some(&ts) = self.fec_recoveries.front() {
            if now.saturating_duration_since(ts) > UDP_LOSS_WINDOW {
                self.fec_recoveries.pop_front();
            } else {
                break;
            }
        }
    }

    fn record(&mut self, now: Instant, expected: u64, received: u64) {
        self.prune(now);
        if expected == 0 && received == 0 {
            return;
        }
        self.samples.push_back((now, expected, received));
        self.window_expected = self.window_expected.saturating_add(expected);
        self.window_received = self.window_received.saturating_add(received);
    }

    fn on_udp_data(&mut self, now: Instant, channel_id: u16, seq: u32) {
        match self.channel_highest_seq.get_mut(&channel_id) {
            None => {
                self.channel_highest_seq.insert(channel_id, seq);
                self.record(now, 1, 1);
            }
            Some(highest) => {
                let delta = seq.wrapping_sub(*highest) as i32;
                if delta > 0 {
                    *highest = seq;
                    let expected = (delta as u64).min(1024);
                    self.record(now, expected, 1);
                } else if delta < 0 {
                    // Out-of-order packet that was previously counted as a gap.
                    self.record(now, 0, 1);
                }
            }
        }
    }

    fn on_udp_frag_completed(&mut self, now: Instant, frag_count: u8, recovered: bool) {
        let count = (frag_count as u64).max(1);
        if recovered {
            self.record(now, count, count.saturating_sub(1));
            self.record_fec_recovery(now);
        } else {
            self.record(now, count, count);
        }
    }

    fn on_udp_frag_expired(&mut self, now: Instant, expired_count: u64) {
        if expired_count > 0 {
            self.record(now, expired_count, 0);
        }
    }

    fn record_fec_recovery(&mut self, now: Instant) {
        self.prune(now);
        self.fec_recoveries.push_back(now);
    }

    fn loss_pct(&mut self, now: Instant) -> f64 {
        self.prune(now);
        if self.window_expected == 0 {
            return 0.0;
        }
        let lost = self.window_expected.saturating_sub(self.window_received);
        ((lost as f64) * 100.0 / (self.window_expected as f64)).clamp(0.0, 100.0)
    }

    fn recent_fec_recoveries(&mut self, now: Instant) -> usize {
        self.prune(now);
        self.fec_recoveries.len()
    }
}

struct UdpFecRxGroup {
    k: u8,
    packets: HashMap<u8, Vec<u8>>,
    parity: Option<Vec<u8>>,
    recovered: bool,
}

impl UdpFecRxGroup {
    fn new(k: u8) -> Self {
        Self {
            k,
            packets: HashMap::new(),
            parity: None,
            recovered: false,
        }
    }

    fn try_recover(&mut self, group_id: u32) -> Option<(u32, Vec<u8>)> {
        if self.recovered || self.k < 2 {
            return None;
        }
        let k = self.k;
        if self.packets.len() != (k - 1) as usize {
            return None;
        }
        let parity = self.parity.as_ref()?;
        if parity.len() < 2 {
            return None;
        }
        let missing_slot = (0..k).find(|s| !self.packets.contains_key(s))?;
        let mut recovered = parity.clone();
        for pkt in self.packets.values() {
            xor_into(&mut recovered, pkt);
        }
        if recovered.len() < 2 {
            return None;
        }
        let orig_len = u16::from_be_bytes([recovered[0], recovered[1]]) as usize;
        if orig_len > recovered.len() - 2 {
            return None;
        }
        let missing_seq = group_id
            .wrapping_mul(k as u32)
            .wrapping_add(missing_slot as u32);
        self.recovered = true;
        Some((missing_seq, recovered[2..2 + orig_len].to_vec()))
    }
}

struct UdpFecRxChannel {
    k: Option<u8>,
    last_parity_rx: Option<Instant>,
    groups: BTreeMap<u32, UdpFecRxGroup>,
    delivered_set: HashSet<u32>,
    delivered_order: VecDeque<u32>,
}

impl UdpFecRxChannel {
    fn new(initial_k: Option<u8>) -> Self {
        Self {
            k: initial_k,
            last_parity_rx: None,
            groups: BTreeMap::new(),
            delivered_set: HashSet::new(),
            delivered_order: VecDeque::new(),
        }
    }

    fn is_buffering_active(&mut self, now: Instant, always_active: bool) -> bool {
        if always_active {
            return true;
        }
        match self.last_parity_rx {
            Some(ts) if now.saturating_duration_since(ts) <= UDP_FEC_RX_PARITY_TTL => true,
            Some(_) => {
                self.last_parity_rx = None;
                self.groups.clear();
                false
            }
            None => false,
        }
    }

    fn mark_delivered(&mut self, seq: u32) -> bool {
        if !self.delivered_set.insert(seq) {
            return false;
        }
        self.delivered_order.push_back(seq);
        while self.delivered_order.len() > UDP_FEC_MAX_SEEN {
            if let Some(old) = self.delivered_order.pop_front() {
                self.delivered_set.remove(&old);
            }
        }
        true
    }

    fn trim_groups(&mut self) {
        while self.groups.len() > UDP_FEC_MAX_GROUPS {
            self.groups.pop_first();
        }
    }

    fn on_data(
        &mut self,
        now: Instant,
        seq: u32,
        data: &[u8],
        always_active: bool,
    ) -> Option<(u32, Vec<u8>)> {
        if !self.is_buffering_active(now, always_active) {
            return None;
        }
        let k = self.k?;
        if k < 2 {
            return None;
        }
        let k_u32 = k as u32;
        let group_id = seq / k_u32;
        let slot = (seq % k_u32) as u8;
        let group = self
            .groups
            .entry(group_id)
            .or_insert_with(|| UdpFecRxGroup::new(k));
        if group.k != k {
            return None;
        }
        group.packets.entry(slot).or_insert_with(|| data.to_vec());
        let recovered = group.try_recover(group_id);
        self.trim_groups();
        recovered
    }

    fn on_parity(
        &mut self,
        now: Instant,
        group_id: u32,
        k: u8,
        parity: Vec<u8>,
    ) -> Option<(u32, Vec<u8>)> {
        if k < 2 {
            return None;
        }
        self.k = Some(k);
        self.last_parity_rx = Some(now);
        let group = self
            .groups
            .entry(group_id)
            .or_insert_with(|| UdpFecRxGroup::new(k));
        if group.k != k {
            return None;
        }
        if group.parity.is_none() {
            group.parity = Some(parity);
        }
        let recovered = group.try_recover(group_id);
        self.trim_groups();
        recovered
    }
}

/// Configuration for a `TunnelSession`.
#[derive(Debug, Clone)]
pub struct TunnelConfig {
    pub psk: [u8; 32],
    pub handshake_timeout: Duration,
    pub heartbeat_interval: Duration,
    pub idle_timeout: Duration,
    pub rto_ms: u64,
    pub min_rto_ms: u64,
    pub max_rto_ms: u64,
    pub send_window_bytes: usize,
    /// Per-channel XOR UDP FEC group size (`0` = disabled; `>= 2` emits 1 parity frame per `k` data frames).
    pub udp_fec_k: u8,
    /// Dynamically throttle or skip redundant UDP FEC parity based on real receive-side loss.
    pub adaptive_udp_fec: bool,
    /// Grace window before consecutive fatal unreachable send errors terminate the session.
    pub fatal_send_error_grace: Duration,
}

impl Default for TunnelConfig {
    fn default() -> Self {
        Self {
            psk: [0u8; 32],
            handshake_timeout: Duration::from_secs(10),
            heartbeat_interval: Duration::from_secs(2),
            idle_timeout: Duration::from_secs(8),
            rto_ms: 250,
            min_rto_ms: 50,
            max_rto_ms: 3000,
            send_window_bytes: 2 * 1024 * 1024,
            udp_fec_k: 0,
            adaptive_udp_fec: false,
            fatal_send_error_grace: Duration::from_secs(3),
        }
    }
}

/// RFC 6298 adaptive SRTT / RTTVAR retransmission timeout estimator.
#[derive(Debug, Clone)]
struct RttEstimator {
    srtt_ms: Option<f64>,
    rttvar_ms: f64,
    rto_ms: f64,
    min_rto_ms: f64,
    max_rto_ms: f64,
}

impl RttEstimator {
    fn new(config: &TunnelConfig) -> Self {
        let min_rto_ms = config.min_rto_ms.max(10) as f64;
        let max_rto_ms = (config.max_rto_ms as f64).max(min_rto_ms);
        let rto_ms = config.rto_ms.max(10) as f64;
        Self {
            srtt_ms: None,
            rttvar_ms: 0.0,
            rto_ms,
            min_rto_ms,
            max_rto_ms,
        }
    }

    fn update(&mut self, r_ms: f64) {
        if !r_ms.is_finite() || r_ms < 0.0 {
            return;
        }
        match self.srtt_ms {
            None => {
                let srtt = r_ms;
                let rttvar = r_ms / 2.0;
                self.srtt_ms = Some(srtt);
                self.rttvar_ms = rttvar;
                self.rto_ms =
                    (srtt + (4.0 * rttvar).max(25.0)).clamp(self.min_rto_ms, self.max_rto_ms);
            }
            Some(prev_srtt) => {
                let rttvar = 0.75 * self.rttvar_ms + 0.25 * (prev_srtt - r_ms).abs();
                let srtt = 0.875 * prev_srtt + 0.125 * r_ms;
                self.srtt_ms = Some(srtt);
                self.rttvar_ms = rttvar;
                self.rto_ms =
                    (srtt + (4.0 * rttvar).max(25.0)).clamp(self.min_rto_ms, self.max_rto_ms);
            }
        }
    }

    fn rto_for_retry(&self, retries: u8) -> Duration {
        let scale = (1u32 << retries.min(4)) as f64;
        let ms = (self.rto_ms * scale).min(self.max_rto_ms);
        Duration::from_secs_f64(ms / 1000.0)
    }
}

/// Runtime tunnel telemetry snapshot.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TunnelStats {
    pub established: bool,
    pub rtt_ms: Option<f64>,
    pub current_rto_ms: Option<f64>,
    pub tx_packets: u64,
    pub rx_packets: u64,
    pub tx_bytes: u64,
    pub rx_bytes: u64,
    pub retransmits: u64,
    pub replay_drops: u64,
    pub decrypt_drops: u64,
    pub peer_migrations: u64,
    pub udp_fec_sent: u64,
    pub udp_fec_recovered: u64,
    #[serde(default)]
    pub udp_loss_pct: f64,
}

#[derive(Default)]
struct AtomicCounters {
    tx_packets: AtomicU64,
    rx_packets: AtomicU64,
    tx_bytes: AtomicU64,
    rx_bytes: AtomicU64,
    retransmits: AtomicU64,
    replay_drops: AtomicU64,
    decrypt_drops: AtomicU64,
    peer_migrations: AtomicU64,
    udp_fec_sent: AtomicU64,
    udp_fec_recovered: AtomicU64,
    udp_loss_pct_bits: AtomicU64,
}

#[derive(Debug, Clone, Default)]
struct StatsMeta {
    established: bool,
    rtt_ms: Option<f64>,
    current_rto_ms: Option<f64>,
}

/// Errors returned by `TunnelSession` operations.
#[derive(Debug, thiserror::Error)]
pub enum TunnelError {
    #[error("crypto error: {0}")]
    Crypto(#[from] CryptoError),
    #[error("transport I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("handshake timed out")]
    HandshakeTimeout,
    #[error("tunnel session is closed")]
    Closed,
    #[error("remote rejected TCP stream open for stream {0}")]
    StreamOpenFailed(u32),
}

/// Events delivered from the tunnel session to the caller.
pub enum IncomingStreamEvent {
    TcpOpen {
        stream_id: u32,
        rule_idx: u16,
        stream: TunnelTcpStream,
    },
    UdpData {
        channel_id: u16,
        data: Vec<u8>,
    },
}

/// Reliable ordered multiplexed TCP byte stream over the encrypted tunnel.
pub struct TunnelTcpStream {
    stream_id: u32,
    rx: Option<mpsc::Receiver<Vec<u8>>>,
    cmd_tx: mpsc::Sender<SessionCmd>,
    app_tx_bytes: Arc<AtomicUsize>,
    window_update_pending: Arc<AtomicBool>,
    closed: Arc<AtomicBool>,
}

async fn recv_stream_chunk(
    rx: &mut mpsc::Receiver<Vec<u8>>,
    app_tx_bytes: &AtomicUsize,
    window_update_pending: &AtomicBool,
    cmd_tx: &mpsc::Sender<SessionCmd>,
    stream_id: u32,
) -> Option<Vec<u8>> {
    let chunk = rx.recv().await?;
    if !chunk.is_empty() {
        let len = chunk.len();
        let _ = app_tx_bytes.try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
            Some(current.saturating_sub(len))
        });
        if !window_update_pending.swap(true, Ordering::AcqRel) {
            let _ = cmd_tx.try_send(SessionCmd::StreamWindowUpdate { stream_id });
        }
    }
    Some(chunk)
}

async fn send_stream_chunks(
    cmd_tx: &mpsc::Sender<SessionCmd>,
    stream_id: u32,
    data: &[u8],
) -> IoResult<()> {
    for chunk in data.chunks(MAX_STREAM_CHUNK) {
        let (ack_tx, ack_rx) = oneshot::channel();
        cmd_tx
            .send(SessionCmd::StreamSend {
                stream_id,
                data: chunk.to_vec(),
                queued: ack_tx,
            })
            .await
            .map_err(|_| Error::new(ErrorKind::BrokenPipe, "tunnel session closed"))?;
        ack_rx
            .await
            .map_err(|_| Error::new(ErrorKind::BrokenPipe, "tunnel session closed"))??;
    }
    Ok(())
}

impl TunnelTcpStream {
    /// Return this stream's multiplexed identifier.
    pub fn stream_id(&self) -> u32 {
        self.stream_id
    }

    /// Receive the next ordered chunk, or `None` on EOF/reset.
    pub async fn recv(&mut self) -> Option<Vec<u8>> {
        recv_stream_chunk(
            self.rx.as_mut()?,
            &self.app_tx_bytes,
            &self.window_update_pending,
            &self.cmd_tx,
            self.stream_id,
        )
        .await
    }

    /// Reliably send `data` over this stream, chunked to `MAX_STREAM_CHUNK`.
    pub async fn send(&mut self, data: &[u8]) -> IoResult<()> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Error::new(ErrorKind::NotConnected, "stream closed"));
        }
        if data.is_empty() {
            return Ok(());
        }
        send_stream_chunks(&self.cmd_tx, self.stream_id, data).await
    }

    /// Half-close the sending side of this stream by sending a reliable FIN.
    pub async fn close(&mut self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = self
            .cmd_tx
            .send(SessionCmd::StreamFin {
                stream_id: self.stream_id,
            })
            .await;
    }

    /// Split into independent read and write halves for full-duplex pumping.
    pub fn split(mut self) -> (TunnelTcpReadHalf, TunnelTcpWriteHalf) {
        let rx = self.rx.take().expect("tunnel stream already split");
        let read = TunnelTcpReadHalf {
            stream_id: self.stream_id,
            rx,
            cmd_tx: self.cmd_tx.clone(),
            app_tx_bytes: Arc::clone(&self.app_tx_bytes),
            window_update_pending: Arc::clone(&self.window_update_pending),
        };
        let write = TunnelTcpWriteHalf {
            stream_id: self.stream_id,
            cmd_tx: self.cmd_tx.clone(),
            closed: Arc::clone(&self.closed),
        };
        // Prevent the consumed stream's Drop from aborting the split stream.
        self.closed = Arc::new(AtomicBool::new(true));
        (read, write)
    }
}

impl Drop for TunnelTcpStream {
    fn drop(&mut self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            let _ = self.cmd_tx.try_send(SessionCmd::StreamAbort {
                stream_id: self.stream_id,
            });
        }
    }
}

/// Read half of a split [`TunnelTcpStream`].
pub struct TunnelTcpReadHalf {
    stream_id: u32,
    rx: mpsc::Receiver<Vec<u8>>,
    cmd_tx: mpsc::Sender<SessionCmd>,
    app_tx_bytes: Arc<AtomicUsize>,
    window_update_pending: Arc<AtomicBool>,
}

impl TunnelTcpReadHalf {
    /// Return this stream's multiplexed identifier.
    pub fn stream_id(&self) -> u32 {
        self.stream_id
    }

    /// Receive the next ordered chunk, or `None` on EOF/reset.
    pub async fn recv(&mut self) -> Option<Vec<u8>> {
        recv_stream_chunk(
            &mut self.rx,
            &self.app_tx_bytes,
            &self.window_update_pending,
            &self.cmd_tx,
            self.stream_id,
        )
        .await
    }
}

/// Write half of a split [`TunnelTcpStream`].
pub struct TunnelTcpWriteHalf {
    stream_id: u32,
    cmd_tx: mpsc::Sender<SessionCmd>,
    closed: Arc<AtomicBool>,
}

impl TunnelTcpWriteHalf {
    /// Return this stream's multiplexed identifier.
    pub fn stream_id(&self) -> u32 {
        self.stream_id
    }

    /// Reliably send `data` over this stream, chunked to `MAX_STREAM_CHUNK`.
    pub async fn send(&mut self, data: &[u8]) -> IoResult<()> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Error::new(ErrorKind::NotConnected, "stream closed"));
        }
        if data.is_empty() {
            return Ok(());
        }
        send_stream_chunks(&self.cmd_tx, self.stream_id, data).await
    }

    /// Half-close the sending side of this stream by sending a reliable FIN.
    pub async fn close(&mut self) {
        if self.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = self
            .cmd_tx
            .send(SessionCmd::StreamFin {
                stream_id: self.stream_id,
            })
            .await;
    }
}

impl Drop for TunnelTcpWriteHalf {
    fn drop(&mut self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            let _ = self.cmd_tx.try_send(SessionCmd::StreamAbort {
                stream_id: self.stream_id,
            });
        }
    }
}

enum SessionCmd {
    OpenTcp {
        rule_idx: u16,
        reply: oneshot::Sender<Result<TunnelTcpStream, TunnelError>>,
    },
    StreamSend {
        stream_id: u32,
        data: Vec<u8>,
        queued: oneshot::Sender<IoResult<()>>,
    },
    StreamFin {
        stream_id: u32,
    },
    StreamAbort {
        stream_id: u32,
    },
    StreamWindowUpdate {
        stream_id: u32,
    },
    SendUdp {
        channel_id: u16,
        data: Vec<u8>,
    },
    ProbePath,
    Close,
}

enum UnackedPayload {
    Data(Vec<u8>),
    Fin,
}

struct UnackedItem {
    payload: UnackedPayload,
    first_sent_at: Instant,
    sent_at: Instant,
    retransmitted: bool,
    retransmit_count: u8,
}

struct PendingOpen {
    rule_idx: u16,
    created_at: Instant,
    sent_at: Instant,
    retransmit_count: u8,
    reply: oneshot::Sender<Result<TunnelTcpStream, TunnelError>>,
}

struct StreamState {
    // Sender state
    next_tx_seq: u32,
    peer_window: usize,
    in_flight_bytes: usize,
    unacked: BTreeMap<u32, UnackedItem>,
    pending_writes: VecDeque<(Vec<u8>, oneshot::Sender<IoResult<()>>)>,
    pending_fin: bool,
    fin_sent: bool,
    last_zero_window_probe_at: Option<Instant>,

    // Receiver state
    next_rx_seq: u32,
    reorder_buf: BTreeMap<u32, Vec<u8>>,
    reorder_bytes: usize,
    deliver_queue: VecDeque<Vec<u8>>,
    deliver_bytes: usize,
    recv_window_bytes: usize,
    app_tx_bytes: Arc<AtomicUsize>,
    window_update_pending: Arc<AtomicBool>,
    last_advertised_window: u32,
    fin_seq: Option<u32>,
    fin_delivered: bool,
    app_tx: Option<mpsc::Sender<Vec<u8>>>,
}

impl StreamState {
    fn new(
        app_tx: mpsc::Sender<Vec<u8>>,
        recv_window_bytes: usize,
        app_tx_bytes: Arc<AtomicUsize>,
        window_update_pending: Arc<AtomicBool>,
    ) -> Self {
        let recv_window_bytes = recv_window_bytes.max(MAX_STREAM_CHUNK);
        Self {
            next_tx_seq: 0,
            peer_window: 0,
            in_flight_bytes: 0,
            unacked: BTreeMap::new(),
            pending_writes: VecDeque::new(),
            pending_fin: false,
            fin_sent: false,
            last_zero_window_probe_at: None,
            next_rx_seq: 0,
            reorder_buf: BTreeMap::new(),
            reorder_bytes: 0,
            deliver_queue: VecDeque::new(),
            deliver_bytes: 0,
            recv_window_bytes,
            app_tx_bytes,
            window_update_pending,
            last_advertised_window: recv_window_bytes.min(u32::MAX as usize) as u32,
            fin_seq: None,
            fin_delivered: false,
            app_tx: Some(app_tx),
        }
    }

    fn buffered_bytes(&self) -> usize {
        self.deliver_bytes
            .saturating_add(self.reorder_bytes)
            .saturating_add(self.app_tx_bytes.load(Ordering::Acquire))
    }

    fn advertised_window(&self) -> u32 {
        self.recv_window_bytes
            .saturating_sub(self.buffered_bytes())
            .min(u32::MAX as usize) as u32
    }

    fn ack_frame(&mut self, stream_id: u32) -> Frame {
        let window = self.advertised_window();
        self.last_advertised_window = window;
        Frame::TcpAck {
            stream_id,
            ack_seq: self.next_rx_seq,
            window,
        }
    }

    fn window_update_frame(&mut self, stream_id: u32) -> Option<Frame> {
        let window = self.advertised_window();
        if window <= self.last_advertised_window {
            return None;
        }
        let threshold = (self.recv_window_bytes / 8).max(MAX_STREAM_CHUNK) as u32;
        if self.last_advertised_window >= MAX_STREAM_CHUNK as u32
            && window.saturating_sub(self.last_advertised_window) < threshold
        {
            return None;
        }
        self.last_advertised_window = window;
        Some(Frame::TcpAck {
            stream_id,
            ack_seq: self.next_rx_seq,
            window,
        })
    }

    fn can_queue_rx(&self, len: usize) -> bool {
        self.buffered_bytes().saturating_add(len) <= self.recv_window_bytes
    }

    fn push_deliver(&mut self, data: Vec<u8>) {
        self.deliver_bytes = self.deliver_bytes.saturating_add(data.len());
        self.deliver_queue.push_back(data);
    }

    fn flush_deliver_queue(&mut self) {
        let Some(tx) = self.app_tx.as_ref() else {
            self.deliver_queue.clear();
            self.deliver_bytes = 0;
            return;
        };
        while let Some(front) = self.deliver_queue.pop_front() {
            let len = front.len();
            self.deliver_bytes = self.deliver_bytes.saturating_sub(len);
            match tx.try_send(front) {
                Ok(()) => {
                    self.app_tx_bytes.fetch_add(len, Ordering::AcqRel);
                }
                Err(mpsc::error::TrySendError::Full(item)) => {
                    self.deliver_bytes = self.deliver_bytes.saturating_add(len);
                    self.deliver_queue.push_front(item);
                    break;
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    self.app_tx = None;
                    self.deliver_queue.clear();
                    self.deliver_bytes = 0;
                    return;
                }
            }
        }
    }

    fn try_finish_rx(&mut self) {
        if self.fin_delivered {
            return;
        }
        if let Some(fin_seq) = self.fin_seq {
            if self.next_rx_seq == fin_seq && self.deliver_queue.is_empty() {
                // Advance past FIN sequence so the cumulative ACK covers the FIN frame.
                self.next_rx_seq = fin_seq.wrapping_add(1);
                self.fin_delivered = true;
                self.app_tx = None;
            }
        }
    }

    fn reset(&mut self) {
        self.app_tx = None;
        self.deliver_queue.clear();
        self.deliver_bytes = 0;
        self.reorder_buf.clear();
        self.reorder_bytes = 0;
        while let Some((_, tx)) = self.pending_writes.pop_front() {
            let _ = tx.send(Err(Error::new(ErrorKind::ConnectionReset, "stream reset")));
        }
        self.unacked.clear();
        self.in_flight_bytes = 0;
    }

    fn is_done(&self) -> bool {
        self.fin_delivered
            && self.fin_sent
            && self.unacked.is_empty()
            && self.pending_writes.is_empty()
    }
}

/// Active encrypted multiplexed tunnel session.
pub struct TunnelSession {
    cmd_tx: mpsc::Sender<SessionCmd>,
    prio_cmd_tx: mpsc::Sender<SessionCmd>,
    stats_meta: Arc<RwLock<StatsMeta>>,
    counters: Arc<AtomicCounters>,
    closed: Arc<AtomicBool>,
    start_instant: Instant,
    last_rx_ms: Arc<AtomicU64>,
    task: JoinHandle<()>,
}

impl TunnelSession {
    /// Establish a session as the handshake initiator.
    pub async fn connect_initiator(
        transport: Arc<dyn TunnelTransport>,
        config: TunnelConfig,
    ) -> Result<(Self, mpsc::Receiver<IncomingStreamEvent>), TunnelError> {
        let hs = HandshakeState::new_initiator(config.psk);
        let init_pkt = hs.build_init();
        let deadline = Instant::now() + config.handshake_timeout;
        let mut attempt: u32 = 0;

        let cipher = loop {
            if Instant::now() >= deadline {
                return Err(TunnelError::HandshakeTimeout);
            }
            let _ = transport.send_all_pairs(&init_pkt).await;

            let remaining = deadline.saturating_duration_since(Instant::now());
            let wait = remaining.min(handshake_retry_interval(attempt));
            let recv_res = tokio::time::timeout(wait, transport.recv_with_pair()).await;
            match recv_res {
                Ok(Ok((pkt, addr, pair_idx))) => {
                    if pkt == REQUEST_MAGIC {
                        if let Some(a) = addr {
                            let _ = transport.send_to_pair(&RESPONSE_MAGIC, a, pair_idx).await;
                            let _ = transport.send_to_pair(&init_pkt, a, pair_idx).await;
                        } else {
                            let _ = transport.send(&RESPONSE_MAGIC).await;
                            let _ = transport.send(&init_pkt).await;
                        }
                        continue;
                    }
                    if pkt == RESPONSE_MAGIC {
                        if let Some(a) = addr {
                            let _ = transport.send_to_pair(&init_pkt, a, pair_idx).await;
                        } else {
                            let _ = transport.send(&init_pkt).await;
                        }
                        continue;
                    }
                    if !is_handshake_packet(&pkt) {
                        continue;
                    }
                    match hs.handle_resp(&pkt) {
                        Ok(cipher) => {
                            if let Some(a) = addr {
                                transport.lock_pair(pair_idx, a);
                            }
                            break cipher;
                        }
                        Err(e) => {
                            debug!(error = %e, "Ignoring invalid handshake response");
                        }
                    }
                }
                Ok(Err(e)) => return Err(TunnelError::Io(e)),
                Err(_) => {
                    attempt = attempt.saturating_add(1);
                    continue;
                }
            }
        };

        Ok(Self::spawn_session(transport, cipher, config, true, None))
    }

    /// Establish a session as the handshake responder.
    pub async fn accept_responder(
        transport: Arc<dyn TunnelTransport>,
        config: TunnelConfig,
    ) -> Result<(Self, mpsc::Receiver<IncomingStreamEvent>), TunnelError> {
        let hs = HandshakeState::new_responder(config.psk);
        let deadline = Instant::now() + config.handshake_timeout;
        let mut attempt: u32 = 0;

        let (cipher, cached_init_resp) = loop {
            if Instant::now() >= deadline {
                return Err(TunnelError::HandshakeTimeout);
            }
            let _ = transport.send_all_pairs(&RESPONSE_MAGIC).await;

            let remaining = deadline.saturating_duration_since(Instant::now());
            let wait = remaining.min(handshake_retry_interval(attempt));
            match tokio::time::timeout(wait, transport.recv_with_pair()).await {
                Ok(Ok((pkt, addr, pair_idx))) => {
                    if pkt == REQUEST_MAGIC {
                        if let Some(a) = addr {
                            let _ = transport.send_to_pair(&RESPONSE_MAGIC, a, pair_idx).await;
                        } else {
                            let _ = transport.send(&RESPONSE_MAGIC).await;
                        }
                        continue;
                    }
                    if !is_handshake_packet(&pkt) {
                        continue;
                    }
                    match hs.handle_init(&pkt) {
                        Ok((resp, cipher)) => {
                            if let Some(a) = addr {
                                transport.lock_pair(pair_idx, a);
                                transport.send_to_pair(&resp, a, pair_idx).await?;
                            } else {
                                transport.send(&resp).await?;
                            }
                            break (cipher, Some((pkt, resp)));
                        }
                        Err(e) => {
                            debug!(error = %e, "Ignoring invalid handshake init");
                        }
                    }
                }
                Ok(Err(e)) => return Err(TunnelError::Io(e)),
                Err(_) => {
                    attempt = attempt.saturating_add(1);
                    continue;
                }
            }
        };

        Ok(Self::spawn_session(
            transport,
            cipher,
            config,
            false,
            cached_init_resp,
        ))
    }

    fn spawn_session(
        transport: Arc<dyn TunnelTransport>,
        cipher: SessionCipher,
        config: TunnelConfig,
        is_initiator: bool,
        cached_init_resp: Option<(Vec<u8>, Vec<u8>)>,
    ) -> (Self, mpsc::Receiver<IncomingStreamEvent>) {
        let (cmd_tx, cmd_rx) = mpsc::channel(CMD_CHANNEL_CAP);
        let (prio_cmd_tx, prio_cmd_rx) = mpsc::channel(PRIO_CMD_CHANNEL_CAP);
        let (event_tx, event_rx) = mpsc::channel(EVENT_CHANNEL_CAP);
        let rtt = RttEstimator::new(&config);
        let closed = Arc::new(AtomicBool::new(false));
        let start_instant = Instant::now();
        let last_rx_ms = Arc::new(AtomicU64::new(0));
        let stats_meta = Arc::new(RwLock::new(StatsMeta {
            established: true,
            rtt_ms: None,
            current_rto_ms: Some(rtt.rto_ms),
        }));
        let counters = Arc::new(AtomicCounters::default());

        let worker = SessionWorker {
            transport,
            cipher,
            config,
            rtt,
            stats_meta: stats_meta.clone(),
            counters: counters.clone(),
            closed: closed.clone(),
            cmd_tx: cmd_tx.clone(),
            cmd_rx,
            prio_cmd_rx,
            event_tx,
            pending_tcp_events: VecDeque::new(),
            next_stream_id: if is_initiator { 1 } else { 2 },
            streams: HashMap::new(),
            pending_opens: HashMap::new(),
            stray_rst_sent: HashMap::new(),
            udp_tx_seq: HashMap::new(),
            udp_fec_tx: HashMap::new(),
            udp_fec_rx: HashMap::new(),
            udp_frag_next_msg_id: 0,
            udp_frag_rx: HashMap::new(),
            udp_frag_completed_set: HashSet::new(),
            udp_frag_completed_order: VecDeque::new(),
            udp_loss: UdpLossEstimator::default(),
            cached_effective_loss_pct: 0.0,
            remote_udp_loss_bps: 0,
            remote_udp_loss_at: None,
            last_reported_loss_bps: 0,
            consecutive_fatal_send_errs: 0,
            first_fatal_send_err_at: None,
            start_instant,
            last_rx_at: start_instant,
            last_payload_activity: start_instant,
            last_path_probe_at: start_instant,
            last_rx_ms: last_rx_ms.clone(),
            cached_init_resp,
        };

        let task = tokio::spawn(worker.run());
        (
            Self {
                cmd_tx,
                prio_cmd_tx,
                stats_meta,
                counters,
                closed,
                start_instant,
                last_rx_ms,
                task,
            },
            event_rx,
        )
    }

    /// Returns `true` if the session worker has terminated or the command channel is closed.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire) || self.cmd_tx.is_closed() || self.task.is_finished()
    }

    /// Elapsed duration since the last authenticated packet was received by this session.
    pub fn last_rx_elapsed(&self) -> Duration {
        self.start_instant
            .elapsed()
            .saturating_sub(Duration::from_millis(
                self.last_rx_ms.load(Ordering::Acquire),
            ))
    }

    /// Open a new reliable multiplexed TCP stream for `rule_idx`.
    pub async fn open_tcp(&self, rule_idx: u16) -> Result<TunnelTcpStream, TunnelError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.cmd_tx
            .send(SessionCmd::OpenTcp {
                rule_idx,
                reply: reply_tx,
            })
            .await
            .map_err(|_| TunnelError::Closed)?;
        reply_rx.await.map_err(|_| TunnelError::Closed)?
    }

    /// Send an unordered zero-HoL UDP datagram on `channel_id`, taking ownership
    /// of `data` to avoid an extra copy. Small interactive packets (`<= 200 B`)
    /// are routed through the high-priority command queue ahead of bulk frames.
    pub async fn send_udp_owned(
        &self,
        channel_id: u16,
        data: Vec<u8>,
    ) -> Result<(), TunnelError> {
        let tx = if data.len() <= INTERACTIVE_UDP_MAX_LEN {
            &self.prio_cmd_tx
        } else {
            &self.cmd_tx
        };
        tx.send(SessionCmd::SendUdp { channel_id, data })
            .await
            .map_err(|_| TunnelError::Closed)
    }

    /// Send an unordered zero-HoL UDP datagram on `channel_id`.
    pub async fn send_udp(&self, channel_id: u16, data: &[u8]) -> Result<(), TunnelError> {
        self.send_udp_owned(channel_id, data.to_vec()).await
    }

    /// Trigger an immediate authenticated heartbeat probe across all transport pairs
    /// so multi-pair paths can migrate with zero signaling.
    pub async fn probe_path(&self) {
        let _ = self.cmd_tx.send(SessionCmd::ProbePath).await;
    }

    /// Snapshot current session statistics.
    pub async fn stats(&self) -> TunnelStats {
        let meta = self.stats_meta.read().await;
        TunnelStats {
            established: meta.established,
            rtt_ms: meta.rtt_ms,
            current_rto_ms: meta.current_rto_ms,
            tx_packets: self.counters.tx_packets.load(Ordering::Relaxed),
            rx_packets: self.counters.rx_packets.load(Ordering::Relaxed),
            tx_bytes: self.counters.tx_bytes.load(Ordering::Relaxed),
            rx_bytes: self.counters.rx_bytes.load(Ordering::Relaxed),
            retransmits: self.counters.retransmits.load(Ordering::Relaxed),
            replay_drops: self.counters.replay_drops.load(Ordering::Relaxed),
            decrypt_drops: self.counters.decrypt_drops.load(Ordering::Relaxed),
            peer_migrations: self.counters.peer_migrations.load(Ordering::Relaxed),
            udp_fec_sent: self.counters.udp_fec_sent.load(Ordering::Relaxed),
            udp_fec_recovered: self.counters.udp_fec_recovered.load(Ordering::Relaxed),
            udp_loss_pct: f64::from_bits(self.counters.udp_loss_pct_bits.load(Ordering::Relaxed)),
        }
    }

    /// Gracefully close the tunnel session and send a `Close` frame.
    /// Bounded so a stalled worker can never deadlock a caller holding session cleanup state.
    pub async fn close(&self) {
        self.closed.store(true, Ordering::Release);
        let send_res = tokio::time::timeout(
            Duration::from_millis(200),
            self.cmd_tx.send(SessionCmd::Close),
        )
        .await;
        if !matches!(send_res, Ok(Ok(()))) {
            self.task.abort();
        }
    }
}

impl Drop for TunnelSession {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct SessionWorker {
    transport: Arc<dyn TunnelTransport>,
    cipher: SessionCipher,
    config: TunnelConfig,
    rtt: RttEstimator,
    stats_meta: Arc<RwLock<StatsMeta>>,
    counters: Arc<AtomicCounters>,
    closed: Arc<AtomicBool>,
    cmd_tx: mpsc::Sender<SessionCmd>,
    cmd_rx: mpsc::Receiver<SessionCmd>,
    prio_cmd_rx: mpsc::Receiver<SessionCmd>,
    event_tx: mpsc::Sender<IncomingStreamEvent>,
    pending_tcp_events: VecDeque<IncomingStreamEvent>,
    next_stream_id: u32,
    streams: HashMap<u32, StreamState>,
    pending_opens: HashMap<u32, PendingOpen>,
    stray_rst_sent: HashMap<u32, Instant>,
    udp_tx_seq: HashMap<u16, u32>,
    udp_fec_tx: HashMap<u16, UdpFecTxGroup>,
    udp_fec_rx: HashMap<u16, UdpFecRxChannel>,
    udp_frag_next_msg_id: u32,
    udp_frag_rx: HashMap<(u16, u32), UdpFragReassembly>,
    udp_frag_completed_set: HashSet<(u16, u32)>,
    udp_frag_completed_order: VecDeque<(u16, u32)>,
    udp_loss: UdpLossEstimator,
    cached_effective_loss_pct: f64,
    remote_udp_loss_bps: u16,
    remote_udp_loss_at: Option<Instant>,
    last_reported_loss_bps: u16,
    consecutive_fatal_send_errs: u8,
    first_fatal_send_err_at: Option<Instant>,
    start_instant: Instant,
    last_rx_at: Instant,
    last_payload_activity: Instant,
    last_path_probe_at: Instant,
    last_rx_ms: Arc<AtomicU64>,
    cached_init_resp: Option<(Vec<u8>, Vec<u8>)>,
}

impl SessionWorker {
    fn base_heartbeat_interval(&self) -> Duration {
        self.config
            .heartbeat_interval
            .max(Duration::from_millis(200))
    }

    fn effective_heartbeat_interval(&self, now: Instant) -> Duration {
        compute_heartbeat_interval(
            self.config.heartbeat_interval,
            self.config.idle_timeout,
            now.saturating_duration_since(self.last_payload_activity),
        )
    }

    async fn run(mut self) {
        let initial_rto = Duration::from_millis(self.config.rto_ms.max(10));
        let tick_dur =
            (initial_rto / 2).clamp(Duration::from_millis(10), Duration::from_millis(25));
        let mut rto_tick = tokio::time::interval(tick_dur);
        rto_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        // Send an immediate probe heartbeat so SRTT/RTO converge within 1 RTT.
        let initial_ts_us = self.start_instant.elapsed().as_micros() as u64;
        let _ = self
            .send_frame(&Frame::Heartbeat {
                ts_us: initial_ts_us,
            })
            .await;

        let hb_sleep = tokio::time::sleep(self.effective_heartbeat_interval(Instant::now()));
        tokio::pin!(hb_sleep);
        let mut hb_relaxed = false;

        let idle_sleep = tokio::time::sleep(self.config.idle_timeout);
        tokio::pin!(idle_sleep);

        loop {
            tokio::select! {
                biased;
                Some(SessionCmd::SendUdp { channel_id, data }) = self.prio_cmd_rx.recv() => {
                    self.handle_send_udp(channel_id, data).await;
                }
                recv_res = self.transport.recv_with_pair() => {
                    match recv_res {
                        Ok((pkt, addr, pair_idx)) => {
                            if !self.handle_packet(pkt, addr, pair_idx).await {
                                break;
                            }
                        }
                        Err(e) => {
                            debug!(error = %e, "Tunnel transport recv ended");
                            break;
                        }
                    }
                }
                _ = &mut hb_sleep => {
                    let now = Instant::now();
                    if now.saturating_duration_since(self.last_rx_at) >= self.config.idle_timeout {
                        debug!("Tunnel session idle timeout");
                        break;
                    }
                    self.prune_expired_udp_frags();
                    self.cached_effective_loss_pct = self.effective_udp_loss_pct(now);
                    self.flush_pending_tcp_events();
                    let next_hb = self.effective_heartbeat_interval(now);
                    hb_relaxed = next_hb > self.base_heartbeat_interval();
                    let ts_us = self.start_instant.elapsed().as_micros() as u64;
                    let probe_threshold =
                        PATH_PROBE_IDLE_THRESHOLD.max(next_hb + Duration::from_millis(500));
                    if now.saturating_duration_since(self.last_rx_at) >= probe_threshold
                        && now.saturating_duration_since(self.last_path_probe_at)
                            >= PATH_PROBE_MIN_INTERVAL
                    {
                        self.last_path_probe_at = now;
                        let _ = self
                            .send_frame_all_pairs(&Frame::Heartbeat { ts_us })
                            .await;
                    } else {
                        let _ = self.send_frame(&Frame::Heartbeat { ts_us }).await;
                    }
                    hb_sleep.as_mut().reset(tokio::time::Instant::now() + next_hb);
                }
                _ = &mut idle_sleep => {
                    let now = Instant::now();
                    let elapsed = now.saturating_duration_since(self.last_rx_at);
                    if elapsed >= self.config.idle_timeout {
                        debug!("Tunnel session idle timeout");
                        break;
                    }
                    let remaining = self.config.idle_timeout.saturating_sub(elapsed);
                    idle_sleep
                        .as_mut()
                        .reset(tokio::time::Instant::now() + remaining);
                }
                cmd = self.cmd_rx.recv() => {
                    match cmd {
                        Some(SessionCmd::OpenTcp { rule_idx, reply }) => {
                            let now = Instant::now();
                            self.last_payload_activity = now;
                            let stream_id = self.next_stream_id;
                            self.next_stream_id = self.next_stream_id.wrapping_add(2);
                            let _ = self.send_frame(&Frame::TcpOpen { stream_id, rule_idx }).await;
                            self.pending_opens.insert(
                                stream_id,
                                PendingOpen {
                                    rule_idx,
                                    created_at: now,
                                    sent_at: now,
                                    retransmit_count: 0,
                                    reply,
                                },
                            );
                        }
                        Some(SessionCmd::StreamSend { stream_id, data, queued }) => {
                            self.last_payload_activity = Instant::now();
                            if let Some(st) = self.streams.get_mut(&stream_id) {
                                st.pending_writes.push_back((data, queued));
                                self.flush_stream_tx(stream_id).await;
                            } else {
                                let _ = queued.send(Err(Error::new(
                                    ErrorKind::NotConnected,
                                    "stream not found",
                                )));
                            }
                        }
                        Some(SessionCmd::StreamFin { stream_id }) => {
                            self.last_payload_activity = Instant::now();
                            if let Some(st) = self.streams.get_mut(&stream_id) {
                                st.pending_fin = true;
                                self.flush_stream_tx(stream_id).await;
                            }
                        }
                        Some(SessionCmd::StreamAbort { stream_id }) => {
                            if let Some(mut st) = self.streams.remove(&stream_id) {
                                let should_rst = !st.fin_sent;
                                st.reset();
                                if should_rst {
                                    let _ = self.send_frame(&Frame::TcpRst { stream_id }).await;
                                }
                            }
                        }
                        Some(SessionCmd::StreamWindowUpdate { stream_id }) => {
                            if let Some(st) = self.streams.get_mut(&stream_id) {
                                st.window_update_pending.store(false, Ordering::Release);
                                if let Some(ack) = st.window_update_frame(stream_id) {
                                    let _ = self.send_frame(&ack).await;
                                }
                            }
                        }
                        Some(SessionCmd::SendUdp { channel_id, data }) => {
                            self.handle_send_udp(channel_id, data).await;
                        }
                        Some(SessionCmd::ProbePath) => {
                            self.last_path_probe_at = Instant::now();
                            let ts_us = self.start_instant.elapsed().as_micros() as u64;
                            let _ = self
                                .send_frame_all_pairs(&Frame::Heartbeat { ts_us })
                                .await;
                        }
                        Some(SessionCmd::Close) => {
                            let _ = self.send_frame(&Frame::Close).await;
                            tokio::time::sleep(Duration::from_millis(10)).await;
                            let _ = self.send_frame(&Frame::Close).await;
                            break;
                        }
                        None => {
                            let _ = self.send_frame(&Frame::Close).await;
                            break;
                        }
                    }
                }
                _ = rto_tick.tick(), if !self.streams.is_empty() || !self.pending_opens.is_empty() => {
                    if self.last_rx_at.elapsed() >= self.config.idle_timeout {
                        debug!("Tunnel session idle timeout");
                        break;
                    }
                    self.prune_expired_udp_frags();
                    let now = Instant::now();
                    self.cached_effective_loss_pct = self.effective_udp_loss_pct(now);
                    let probe_threshold = PATH_PROBE_IDLE_THRESHOLD
                        .max(self.effective_heartbeat_interval(now) + Duration::from_millis(500));
                    if self.last_rx_at.elapsed() >= probe_threshold
                        && self.last_path_probe_at.elapsed() >= PATH_PROBE_MIN_INTERVAL
                    {
                        self.last_path_probe_at = now;
                        let ts_us = self.start_instant.elapsed().as_micros() as u64;
                        let _ = self
                            .send_frame_all_pairs(&Frame::Heartbeat { ts_us })
                            .await;
                    }
                    self.flush_pending_tcp_events();
                    self.run_retransmits().await;
                }
            }

            if hb_relaxed && self.last_payload_activity.elapsed() < IDLE_HEARTBEAT_AFTER {
                hb_relaxed = false;
                hb_sleep
                    .as_mut()
                    .reset(tokio::time::Instant::now() + self.base_heartbeat_interval());
            }

            if self.should_terminate_on_fatal_send_err() {
                debug!(
                    count = self.consecutive_fatal_send_errs,
                    "Terminating tunnel session after consecutive fatal send errors"
                );
                break;
            }
        }

        // Mark closed and wake any waiting stream opens/writes.
        self.closed.store(true, Ordering::Release);
        self.stats_meta.write().await.established = false;
        self.pending_tcp_events.clear();
        for (_, pending) in self.pending_opens.drain() {
            let _ = pending.reply.send(Err(TunnelError::Closed));
        }
        for (_, mut st) in self.streams.drain() {
            st.reset();
        }
    }

    /// Handles an outbound UDP datagram (from either the high-priority interactive
    /// queue or the bulk queue), using the `rto_tick`-cached loss estimate for adaptive FEC.
    async fn handle_send_udp(&mut self, channel_id: u16, data: Vec<u8>) {
        self.last_payload_activity = Instant::now();
        if data.len() > UDP_FRAG_THRESHOLD {
            let frag_count = data.len().div_ceil(UDP_FRAG_CHUNK_SIZE);
            if frag_count > UDP_FRAG_MAX_FRAGS {
                debug!(
                    channel_id,
                    len = data.len(),
                    frag_count,
                    "Dropping oversized UDP datagram exceeding max fragment count"
                );
            } else {
                let msg_id = self.udp_frag_next_msg_id & !UDP_FRAG_FEC_TAG;
                self.udp_frag_next_msg_id = msg_id.wrapping_add(1) & !UDP_FRAG_FEC_TAG;
                let frag_count_u8 = frag_count as u8;
                let emit_frag_fec = if self.config.udp_fec_k >= 2 && frag_count >= 2 {
                    if self.config.adaptive_udp_fec && frag_count == 2 {
                        adaptive_frag2_fec_enabled(self.cached_effective_loss_pct)
                    } else {
                        true
                    }
                } else {
                    false
                };
                let mut frag_parity = emit_frag_fec.then(Vec::new);
                for (idx, chunk) in data.chunks(UDP_FRAG_CHUNK_SIZE).enumerate() {
                    if let Some(parity) = frag_parity.as_mut() {
                        xor_into(parity, chunk);
                    }
                    let _ = self
                        .send_frame(&Frame::UdpFrag {
                            channel_id,
                            msg_id,
                            frag_idx: idx as u8,
                            frag_count: frag_count_u8,
                            payload: chunk.to_vec(),
                        })
                        .await;
                    if self.should_terminate_on_fatal_send_err() {
                        break;
                    }
                }
                if let Some(parity) = frag_parity {
                    if !self.should_terminate_on_fatal_send_err() {
                        let fec = Frame::UdpFec {
                            channel_id,
                            group_id: UDP_FRAG_FEC_TAG | msg_id,
                            k: frag_count_u8,
                            parity,
                        };
                        if self.send_frame(&fec).await {
                            self.counters.udp_fec_sent.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
            }
        } else {
            let seq = {
                let entry = self.udp_tx_seq.entry(channel_id).or_insert(0);
                let s = *entry;
                *entry = entry.wrapping_add(1);
                s
            };
            let effective_k = if self.config.udp_fec_k < 2 {
                None
            } else if !self.config.adaptive_udp_fec {
                Some(self.config.udp_fec_k)
            } else {
                adaptive_fec_effective_k(self.config.udp_fec_k, self.cached_effective_loss_pct)
            };
            let fec_frame = if let Some(k) = effective_k {
                let k_u32 = k as u32;
                let group_id = seq / k_u32;
                let slot = seq % k_u32;
                let grp = self
                    .udp_fec_tx
                    .entry(channel_id)
                    .or_insert_with(|| UdpFecTxGroup {
                        group_id,
                        k,
                        count: 0,
                        parity: Vec::new(),
                    });
                if grp.group_id != group_id || grp.k != k {
                    grp.group_id = group_id;
                    grp.k = k;
                    grp.count = 0;
                    grp.parity.clear();
                }
                if slot == grp.count as u32 {
                    xor_into(&mut grp.parity, &data);
                    grp.count = grp.count.saturating_add(1);
                }
                if slot == k_u32 - 1 && grp.count == k {
                    let parity = std::mem::take(&mut grp.parity);
                    grp.group_id = group_id.wrapping_add(1);
                    grp.count = 0;
                    Some(Frame::UdpFec {
                        channel_id,
                        group_id,
                        k,
                        parity,
                    })
                } else {
                    None
                }
            } else {
                None
            };
            let _ = self
                .send_frame(&Frame::UdpData {
                    channel_id,
                    seq,
                    data,
                })
                .await;
            if let Some(fec) = fec_frame {
                if !self.should_terminate_on_fatal_send_err() && self.send_frame(&fec).await {
                    self.counters.udp_fec_sent.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }

    fn emit_tcp_event(&mut self, event: IncomingStreamEvent) {
        self.flush_pending_tcp_events();
        if self.pending_tcp_events.is_empty() {
            match self.event_tx.try_send(event) {
                Ok(()) => (),
                Err(mpsc::error::TrySendError::Full(ev)) => {
                    self.pending_tcp_events.push_back(ev);
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {}
            }
        } else if self.pending_tcp_events.len() < MAX_PENDING_TCP_EVENTS {
            self.pending_tcp_events.push_back(event);
        } else {
            debug!(
                cap = MAX_PENDING_TCP_EVENTS,
                "Dropping incoming TCP event because pending_tcp_events queue is full"
            );
            if let IncomingStreamEvent::TcpOpen { stream_id, .. } = event {
                if let Some(mut st) = self.streams.remove(&stream_id) {
                    st.reset();
                }
            }
        }
    }

    fn flush_pending_tcp_events(&mut self) {
        while let Some(ev) = self.pending_tcp_events.pop_front() {
            match self.event_tx.try_send(ev) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(ev)) => {
                    self.pending_tcp_events.push_front(ev);
                    break;
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    self.pending_tcp_events.clear();
                    break;
                }
            }
        }
    }

    /// Emit a UDP datagram without starving `TcpOpen` events: preserve
    /// `TCP_EVENT_RESERVE` slots for bulk datagrams, while allowing small
    /// interactive packets (`<= 200 B`: mouse/keyboard/ACK/ICMP) through as
    /// long as at least 2 slots remain.
    fn emit_udp_event(&mut self, channel_id: u16, data: Vec<u8>) {
        self.flush_pending_tcp_events();
        let is_interactive = data.len() <= INTERACTIVE_UDP_MAX_LEN;
        if is_interactive {
            if self.event_tx.capacity() <= 1 {
                return;
            }
        } else if !self.pending_tcp_events.is_empty()
            || self.event_tx.capacity() <= TCP_EVENT_RESERVE
        {
            return;
        }
        let _ = self
            .event_tx
            .try_send(IncomingStreamEvent::UdpData { channel_id, data });
    }

    fn should_terminate_on_fatal_send_err(&self) -> bool {
        self.consecutive_fatal_send_errs >= MAX_CONSECUTIVE_FATAL_SEND_ERRORS
            && self
                .first_fatal_send_err_at
                .is_some_and(|t| t.elapsed() >= self.config.fatal_send_error_grace)
    }

    fn update_udp_loss_metric(&mut self, now: Instant) {
        self.cached_effective_loss_pct = self.effective_udp_loss_pct(now);
    }

    fn local_effective_udp_loss_pct(&mut self, now: Instant) -> f64 {
        let loss_pct = self.udp_loss.loss_pct(now);
        self.counters
            .udp_loss_pct_bits
            .store(loss_pct.to_bits(), Ordering::Relaxed);
        let recent_rec = self.udp_loss.recent_fec_recoveries(now);
        if loss_pct == 0.0 && recent_rec > 0 {
            2.0
        } else {
            loss_pct
        }
    }

    fn effective_udp_loss_pct(&mut self, now: Instant) -> f64 {
        let local_loss = self.local_effective_udp_loss_pct(now);
        let remote_loss = match self.remote_udp_loss_at {
            Some(ts) if now.saturating_duration_since(ts) <= REMOTE_UDP_LOSS_TTL => {
                (self.remote_udp_loss_bps.min(10_000) as f64) / 100.0
            }
            _ => {
                self.remote_udp_loss_bps = 0;
                self.remote_udp_loss_at = None;
                0.0
            }
        };
        local_loss.max(remote_loss)
    }

    fn prune_expired_udp_frags(&mut self) {
        let before = self.udp_frag_rx.len();
        self.udp_frag_rx
            .retain(|_, entry| entry.created_at.elapsed() < UDP_FRAG_TTL);
        let expired = before.saturating_sub(self.udp_frag_rx.len()) as u64;
        if expired > 0 {
            let now = Instant::now();
            self.udp_loss.on_udp_frag_expired(now, expired);
            self.update_udp_loss_metric(now);
        }
    }

    fn udp_frag_entry(
        &mut self,
        key: (u16, u32),
        frag_count: u8,
    ) -> Option<&mut UdpFragReassembly> {
        self.prune_expired_udp_frags();
        if !self.udp_frag_rx.contains_key(&key) && self.udp_frag_rx.len() >= UDP_FRAG_MAX_INFLIGHT {
            if let Some(oldest_key) = self
                .udp_frag_rx
                .iter()
                .min_by_key(|(_, v)| v.created_at)
                .map(|(&k, _)| k)
            {
                self.udp_frag_rx.remove(&oldest_key);
            }
        }
        let entry = self
            .udp_frag_rx
            .entry(key)
            .or_insert_with(|| UdpFragReassembly::new(frag_count));
        if entry.frag_count != frag_count {
            return None;
        }
        Some(entry)
    }

    fn take_completed_udp_frag(&mut self, key: (u16, u32)) -> Option<(Vec<u8>, u8, bool)> {
        let complete = self
            .udp_frag_rx
            .get(&key)
            .is_some_and(|entry| entry.received == entry.frag_count as usize);
        if !complete {
            return None;
        }
        let entry = self.udp_frag_rx.remove(&key)?;
        let frag_count = entry.frag_count;
        let recovered = entry.recovered;
        self.mark_udp_frag_completed(key);
        Some((entry.assemble(), frag_count, recovered))
    }

    fn mark_udp_frag_completed(&mut self, key: (u16, u32)) {
        if self.udp_frag_completed_set.insert(key) {
            self.udp_frag_completed_order.push_back(key);
            while self.udp_frag_completed_order.len() > UDP_FRAG_COMPLETED_CAP {
                if let Some(old) = self.udp_frag_completed_order.pop_front() {
                    self.udp_frag_completed_set.remove(&old);
                }
            }
        }
    }

    async fn send_frame(&mut self, frame: &Frame) -> bool {
        let encoded = encode_frame(frame);
        let sealed = match self.cipher.seal(&encoded) {
            Ok(s) => s,
            Err(e) => {
                debug!(error = %e, "Failed to seal tunnel frame");
                return false;
            }
        };
        let len = sealed.len() as u64;
        match self.transport.send(&sealed).await {
            Ok(()) => {
                self.consecutive_fatal_send_errs = 0;
                self.first_fatal_send_err_at = None;
                self.counters.tx_packets.fetch_add(1, Ordering::Relaxed);
                self.counters.tx_bytes.fetch_add(len, Ordering::Relaxed);
                true
            }
            Err(err) => {
                if is_fatal_unreachable_error(&err) {
                    if self.first_fatal_send_err_at.is_none() {
                        self.first_fatal_send_err_at = Some(Instant::now());
                    }
                    self.consecutive_fatal_send_errs =
                        self.consecutive_fatal_send_errs.saturating_add(1);
                    debug!(
                        error = %err,
                        consecutive = self.consecutive_fatal_send_errs,
                        "Fatal unreachable tunnel send error"
                    );
                }
                false
            }
        }
    }

    async fn send_frame_all_pairs(&mut self, frame: &Frame) -> bool {
        let encoded = encode_frame(frame);
        let sealed = match self.cipher.seal(&encoded) {
            Ok(s) => s,
            Err(e) => {
                debug!(error = %e, "Failed to seal tunnel probe frame");
                return false;
            }
        };
        let len = sealed.len() as u64;
        match self.transport.send_all_pairs(&sealed).await {
            Ok(()) => {
                self.consecutive_fatal_send_errs = 0;
                self.first_fatal_send_err_at = None;
                self.counters.tx_packets.fetch_add(1, Ordering::Relaxed);
                self.counters.tx_bytes.fetch_add(len, Ordering::Relaxed);
                true
            }
            Err(err) => {
                if is_fatal_unreachable_error(&err) {
                    if self.first_fatal_send_err_at.is_none() {
                        self.first_fatal_send_err_at = Some(Instant::now());
                    }
                    self.consecutive_fatal_send_errs =
                        self.consecutive_fatal_send_errs.saturating_add(1);
                    debug!(
                        error = %err,
                        consecutive = self.consecutive_fatal_send_errs,
                        "Fatal unreachable tunnel probe send error"
                    );
                }
                false
            }
        }
    }

    async fn handle_packet(
        &mut self,
        pkt: Vec<u8>,
        src: Option<std::net::SocketAddr>,
        pair_idx: Option<usize>,
    ) -> bool {
        // If our responder RESP was dropped on the wire, re-send it on exact INIT retry.
        if is_handshake_packet(&pkt) {
            if let Some((ref expected_init, ref cached_resp)) = self.cached_init_resp {
                if &pkt == expected_init {
                    let resp = cached_resp.clone();
                    if let Some(a) = src {
                        let _ = self.transport.send_to_pair(&resp, a, pair_idx).await;
                    } else {
                        let _ = self.transport.send(&resp).await;
                    }
                }
            }
            return true;
        }

        if !is_data_packet(&pkt) {
            self.counters.decrypt_drops.fetch_add(1, Ordering::Relaxed);
            return true;
        }

        let pkt_len = pkt.len() as u64;
        let (_seq, plaintext) = match self.cipher.open(&pkt) {
            Ok(v) => v,
            Err(CryptoError::ReplayDetected) => {
                self.counters.replay_drops.fetch_add(1, Ordering::Relaxed);
                return true;
            }
            Err(_) => {
                self.counters.decrypt_drops.fetch_add(1, Ordering::Relaxed);
                return true;
            }
        };

        self.last_rx_at = Instant::now();
        self.last_rx_ms.store(
            self.start_instant.elapsed().as_millis() as u64,
            Ordering::Release,
        );
        self.counters.rx_packets.fetch_add(1, Ordering::Relaxed);
        self.counters.rx_bytes.fetch_add(pkt_len, Ordering::Relaxed);

        // Authenticated peer address migration.
        if let Some(addr) = src {
            if self.transport.peer_addr() != Some(addr) {
                self.transport.lock_pair(pair_idx, addr);
                self.counters
                    .peer_migrations
                    .fetch_add(1, Ordering::Relaxed);
                info!(peer = %addr, ?pair_idx, "Authenticated peer address migration");
            }
        }

        let frame = match decode_frame(&plaintext) {
            Ok(f) => f,
            Err(e) => {
                debug!(error = %e, "Ignoring malformed tunnel frame");
                return true;
            }
        };

        self.handle_frame(frame).await
    }

    fn should_send_stray_rst(&mut self, stream_id: u32, now: Instant) -> bool {
        if let Some(&last) = self.stray_rst_sent.get(&stream_id) {
            if now.saturating_duration_since(last) < STRAY_RST_COOLDOWN {
                return false;
            }
        }
        if self.stray_rst_sent.len() >= STRAY_RST_TRACK_MAX {
            self.stray_rst_sent
                .retain(|_, ts| now.saturating_duration_since(*ts) < STRAY_RST_TTL);
            if self.stray_rst_sent.len() >= STRAY_RST_TRACK_MAX {
                self.stray_rst_sent.clear();
            }
        }
        self.stray_rst_sent.insert(stream_id, now);
        true
    }

    async fn handle_frame(&mut self, frame: Frame) -> bool {
        match frame {
            Frame::TcpOpen {
                stream_id,
                rule_idx,
            } => {
                self.last_payload_activity = Instant::now();
                if self.streams.contains_key(&stream_id) {
                    // Duplicate TcpOpen due to retransmit; re-ACK without emitting twice.
                    let _ = self
                        .send_frame(&Frame::TcpOpenOk {
                            stream_id,
                            ok: true,
                        })
                        .await;
                    return true;
                }
                self.flush_pending_tcp_events();
                if self.pending_tcp_events.len() >= MAX_PENDING_TCP_EVENTS {
                    debug!(
                        stream_id,
                        cap = MAX_PENDING_TCP_EVENTS,
                        "Rejecting TcpOpen because pending_tcp_events queue is full"
                    );
                    let _ = self
                        .send_frame(&Frame::TcpOpenOk {
                            stream_id,
                            ok: false,
                        })
                        .await;
                    return true;
                }
                let (app_tx, app_rx) = mpsc::channel(STREAM_RECV_CHANNEL_CAP);
                let app_tx_bytes = Arc::new(AtomicUsize::new(0));
                let window_update_pending = Arc::new(AtomicBool::new(false));
                let st = StreamState::new(
                    app_tx,
                    self.config.send_window_bytes,
                    app_tx_bytes.clone(),
                    window_update_pending.clone(),
                );
                self.streams.insert(stream_id, st);
                let initial_ack = self
                    .streams
                    .get_mut(&stream_id)
                    .map(|st| st.ack_frame(stream_id));
                let stream = TunnelTcpStream {
                    stream_id,
                    rx: Some(app_rx),
                    cmd_tx: self.cmd_tx.clone(),
                    app_tx_bytes,
                    window_update_pending,
                    closed: Arc::new(AtomicBool::new(false)),
                };
                let _ = self
                    .send_frame(&Frame::TcpOpenOk {
                        stream_id,
                        ok: true,
                    })
                    .await;
                if let Some(ack) = initial_ack {
                    let _ = self.send_frame(&ack).await;
                }
                self.emit_tcp_event(IncomingStreamEvent::TcpOpen {
                    stream_id,
                    rule_idx,
                    stream,
                });
            }
            Frame::TcpOpenOk { stream_id, ok } => {
                self.last_payload_activity = Instant::now();
                if let Some(pending) = self.pending_opens.remove(&stream_id) {
                    if ok {
                        let (app_tx, app_rx) = mpsc::channel(STREAM_RECV_CHANNEL_CAP);
                        let app_tx_bytes = Arc::new(AtomicUsize::new(0));
                        let window_update_pending = Arc::new(AtomicBool::new(false));
                        self.streams.insert(
                            stream_id,
                            StreamState::new(
                                app_tx,
                                self.config.send_window_bytes,
                                app_tx_bytes.clone(),
                                window_update_pending.clone(),
                            ),
                        );
                        let initial_ack = self
                            .streams
                            .get_mut(&stream_id)
                            .map(|st| st.ack_frame(stream_id));
                        let stream = TunnelTcpStream {
                            stream_id,
                            rx: Some(app_rx),
                            cmd_tx: self.cmd_tx.clone(),
                            app_tx_bytes,
                            window_update_pending,
                            closed: Arc::new(AtomicBool::new(false)),
                        };
                        if let Some(ack) = initial_ack {
                            let _ = self.send_frame(&ack).await;
                        }
                        let _ = pending.reply.send(Ok(stream));
                    } else {
                        let _ = pending
                            .reply
                            .send(Err(TunnelError::StreamOpenFailed(stream_id)));
                    }
                }
            }
            Frame::TcpData {
                stream_id,
                seq,
                data,
            } => {
                self.last_payload_activity = Instant::now();
                let ack = if let Some(st) = self.streams.get_mut(&stream_id) {
                    st.flush_deliver_queue();
                    if data.is_empty() {
                        // Zero-window probe: elicit a fresh window ACK without consuming
                        // sequence space or receive-window credit.
                    } else if seq == st.next_rx_seq {
                        if st.can_queue_rx(data.len()) {
                            st.push_deliver(data);
                            st.next_rx_seq = st.next_rx_seq.wrapping_add(1);
                            while let Some(next_data) = st.reorder_buf.remove(&st.next_rx_seq) {
                                st.reorder_bytes = st.reorder_bytes.saturating_sub(next_data.len());
                                st.push_deliver(next_data);
                                st.next_rx_seq = st.next_rx_seq.wrapping_add(1);
                            }
                            st.flush_deliver_queue();
                            st.try_finish_rx();
                        }
                    } else if seq > st.next_rx_seq
                        && st.reorder_buf.len() < MAX_REORDER_CHUNKS
                        && !st.reorder_buf.contains_key(&seq)
                        && st.can_queue_rx(data.len())
                    {
                        st.reorder_bytes = st.reorder_bytes.saturating_add(data.len());
                        st.reorder_buf.insert(seq, data);
                    }
                    Some(st.ack_frame(stream_id))
                } else {
                    None
                };
                if let Some(ack_frame) = ack {
                    let _ = self.send_frame(&ack_frame).await;
                } else if !self.pending_opens.contains_key(&stream_id)
                    && self.should_send_stray_rst(stream_id, Instant::now())
                {
                    let _ = self.send_frame(&Frame::TcpRst { stream_id }).await;
                }
                self.gc_stream(stream_id);
            }
            Frame::TcpAck {
                stream_id,
                ack_seq,
                window,
            } => {
                let now = Instant::now();
                let mut latest_rtt_ms = None;
                if let Some(st) = self.streams.get_mut(&stream_id) {
                    st.peer_window = window as usize;
                    let acked_seqs: Vec<u32> = st
                        .unacked
                        .keys()
                        .copied()
                        .filter(|&s| s < ack_seq)
                        .collect();
                    for s in acked_seqs {
                        if let Some(item) = st.unacked.remove(&s) {
                            // Karn's algorithm: ignore RTT samples from retransmitted segments.
                            if let UnackedPayload::Data(d) = item.payload {
                                st.in_flight_bytes = st.in_flight_bytes.saturating_sub(d.len());
                                if !item.retransmitted {
                                    let sample_ms =
                                        now.duration_since(item.sent_at).as_secs_f64() * 1000.0;
                                    self.rtt.update(sample_ms);
                                    latest_rtt_ms = Some(sample_ms);
                                }
                            }
                        }
                    }
                }
                if let Some(sample_ms) = latest_rtt_ms {
                    let mut stats = self.stats_meta.write().await;
                    stats.rtt_ms = Some(sample_ms);
                    stats.current_rto_ms = Some(self.rtt.rto_ms);
                }
                self.flush_stream_tx(stream_id).await;
                self.gc_stream(stream_id);
            }
            Frame::TcpFin { stream_id, seq } => {
                self.last_payload_activity = Instant::now();
                let ack = if let Some(st) = self.streams.get_mut(&stream_id) {
                    if !st.fin_delivered {
                        st.fin_seq = Some(seq);
                        st.flush_deliver_queue();
                        st.try_finish_rx();
                    }
                    Some(st.ack_frame(stream_id))
                } else {
                    None
                };
                if let Some(ack_frame) = ack {
                    let _ = self.send_frame(&ack_frame).await;
                }
                self.gc_stream(stream_id);
            }
            Frame::TcpRst { stream_id } => {
                if let Some(mut st) = self.streams.remove(&stream_id) {
                    st.reset();
                }
            }
            Frame::UdpData {
                channel_id,
                seq,
                data,
            } => {
                // Zero-HoL: deliver immediately regardless of ordering/drops,
                // deduplicating already-delivered or FEC-recovered sequence numbers.
                let now = Instant::now();
                self.last_payload_activity = now;
                let always_active = !self.config.adaptive_udp_fec && self.config.udp_fec_k >= 2;
                let initial_k = always_active.then_some(self.config.udp_fec_k);
                let (is_new, recovered) = {
                    let ch = self
                        .udp_fec_rx
                        .entry(channel_id)
                        .or_insert_with(|| UdpFecRxChannel::new(initial_k));
                    let is_new = ch.mark_delivered(seq);
                    let recovered = if is_new {
                        ch.on_data(now, seq, &data, always_active)
                    } else {
                        None
                    };
                    (is_new, recovered)
                };
                if is_new {
                    self.udp_loss.on_udp_data(now, channel_id, seq);
                    self.update_udp_loss_metric(now);
                    self.emit_udp_event(channel_id, data);
                }
                if let Some((rec_seq, rec_data)) = recovered {
                    let deliver = {
                        let ch = self
                            .udp_fec_rx
                            .entry(channel_id)
                            .or_insert_with(|| UdpFecRxChannel::new(initial_k));
                        ch.mark_delivered(rec_seq)
                    };
                    if deliver {
                        self.emit_udp_event(channel_id, rec_data);
                        self.counters
                            .udp_fec_recovered
                            .fetch_add(1, Ordering::Relaxed);
                        self.udp_loss.record_fec_recovery(now);
                    }
                }
            }
            Frame::UdpFec {
                channel_id,
                group_id,
                k,
                parity,
            } => {
                let now = Instant::now();
                self.last_payload_activity = now;
                if group_id & UDP_FRAG_FEC_TAG != 0 {
                    let msg_id = group_id & !UDP_FRAG_FEC_TAG;
                    let frag_count = k;
                    if frag_count < 2
                        || (frag_count as usize) > UDP_FRAG_MAX_FRAGS
                        || parity.len() < 2
                        || parity.len() > 2 + UDP_FRAG_CHUNK_SIZE
                    {
                        return true;
                    }
                    let key = (channel_id, msg_id);
                    if self.udp_frag_completed_set.contains(&key) {
                        return true;
                    }
                    let inserted = self.udp_frag_entry(key, frag_count).is_some_and(|entry| {
                        entry.insert_parity(parity);
                        true
                    });
                    if inserted {
                        if let Some((assembled, fc, recovered)) =
                            self.take_completed_udp_frag(key)
                        {
                            self.udp_loss.on_udp_frag_completed(now, fc, recovered);
                            self.update_udp_loss_metric(now);
                            if recovered {
                                self.counters
                                    .udp_fec_recovered
                                    .fetch_add(1, Ordering::Relaxed);
                            }
                            self.emit_udp_event(channel_id, assembled);
                        }
                    }
                } else if k >= 2 {
                    let recovered = {
                        let ch = self
                            .udp_fec_rx
                            .entry(channel_id)
                            .or_insert_with(|| UdpFecRxChannel::new(Some(k)));
                        ch.on_parity(now, group_id, k, parity)
                    };
                    if let Some((rec_seq, rec_data)) = recovered {
                        let deliver = {
                            let ch = self
                                .udp_fec_rx
                                .entry(channel_id)
                                .or_insert_with(|| UdpFecRxChannel::new(Some(k)));
                            ch.mark_delivered(rec_seq)
                        };
                        if deliver {
                            self.emit_udp_event(channel_id, rec_data);
                            self.counters
                                .udp_fec_recovered
                                .fetch_add(1, Ordering::Relaxed);
                            self.udp_loss.record_fec_recovery(now);
                        }
                    }
                }
            }
            Frame::UdpFrag {
                channel_id,
                msg_id,
                frag_idx,
                frag_count,
                payload,
            } => {
                self.last_payload_activity = Instant::now();
                if frag_count == 0
                    || (frag_count as usize) > UDP_FRAG_MAX_FRAGS
                    || frag_idx >= frag_count
                {
                    debug!(
                        channel_id,
                        msg_id, frag_idx, frag_count, "Ignoring invalid UdpFrag header"
                    );
                    return true;
                }
                let key = (channel_id, msg_id);
                if self.udp_frag_completed_set.contains(&key) {
                    return true;
                }
                let inserted = self.udp_frag_entry(key, frag_count).is_some_and(|entry| {
                    entry.insert(frag_idx, payload);
                    true
                });
                if inserted {
                    if let Some((assembled, fc, recovered)) = self.take_completed_udp_frag(key) {
                        let now = Instant::now();
                        self.udp_loss.on_udp_frag_completed(now, fc, recovered);
                        self.update_udp_loss_metric(now);
                        if recovered {
                            self.counters
                                .udp_fec_recovered
                                .fetch_add(1, Ordering::Relaxed);
                        }
                        self.emit_udp_event(channel_id, assembled);
                    }
                }
            }
            Frame::Heartbeat { ts_us } => {
                let _ = self.send_frame(&Frame::HeartbeatAck { ts_us }).await;
                let now = Instant::now();
                let loss_bps = (self.local_effective_udp_loss_pct(now).clamp(0.0, 100.0) * 100.0)
                    .round() as u16;
                if loss_bps > 0 || self.last_reported_loss_bps > 0 {
                    self.last_reported_loss_bps = loss_bps;
                    let _ = self.send_frame(&Frame::UdpLossReport { loss_bps }).await;
                }
            }
            Frame::HeartbeatAck { ts_us } => {
                let now_us = self.start_instant.elapsed().as_micros() as u64;
                let rtt_ms = now_us.saturating_sub(ts_us) as f64 / 1000.0;
                self.rtt.update(rtt_ms);
                let mut stats = self.stats_meta.write().await;
                stats.rtt_ms = Some(rtt_ms);
                stats.current_rto_ms = Some(self.rtt.rto_ms);
            }
            Frame::UdpLossReport { loss_bps } => {
                let now = Instant::now();
                let clamped = loss_bps.min(10_000);
                if clamped == 0 {
                    self.remote_udp_loss_bps = 0;
                    self.remote_udp_loss_at = None;
                } else {
                    self.remote_udp_loss_bps = clamped;
                    self.remote_udp_loss_at = Some(now);
                }
                self.cached_effective_loss_pct = self.effective_udp_loss_pct(now);
            }
            Frame::Close => {
                return false;
            }
        }
        true
    }

    async fn flush_stream_tx(&mut self, stream_id: u32) {
        let mut to_send = Vec::new();
        let now = Instant::now();
        if let Some(st) = self.streams.get_mut(&stream_id) {
            while to_send.len() < MAX_STREAM_FLUSH_PER_TURN {
                let Some((chunk, queued_tx)) = st.pending_writes.pop_front() else {
                    break;
                };
                let fits = st
                    .in_flight_bytes
                    .checked_add(chunk.len())
                    .is_some_and(|total| total <= st.peer_window);
                if !fits {
                    st.pending_writes.push_front((chunk, queued_tx));
                    break;
                }
                let seq = st.next_tx_seq;
                st.next_tx_seq = st.next_tx_seq.wrapping_add(1);
                st.in_flight_bytes += chunk.len();
                st.unacked.insert(
                    seq,
                    UnackedItem {
                        payload: UnackedPayload::Data(chunk.clone()),
                        first_sent_at: now,
                        sent_at: now,
                        retransmitted: false,
                        retransmit_count: 0,
                    },
                );
                let _ = queued_tx.send(Ok(()));
                to_send.push(Frame::TcpData {
                    stream_id,
                    seq,
                    data: chunk,
                });
            }

            if st.pending_fin && !st.fin_sent && st.pending_writes.is_empty() {
                let seq = st.next_tx_seq;
                st.fin_sent = true;
                st.unacked.insert(
                    seq,
                    UnackedItem {
                        payload: UnackedPayload::Fin,
                        first_sent_at: now,
                        sent_at: now,
                        retransmitted: false,
                        retransmit_count: 0,
                    },
                );
                to_send.push(Frame::TcpFin { stream_id, seq });
            }
        }

        for frame in to_send {
            let _ = self.send_frame(&frame).await;
        }
    }

    async fn run_retransmits(&mut self) {
        let now = Instant::now();
        let mut resend_frames = Vec::new();
        let mut window_updates = Vec::new();
        let mut probe_frames = Vec::new();
        let mut expired_opens = Vec::new();
        let mut stalled_streams = Vec::new();

        for (&stream_id, pending) in &mut self.pending_opens {
            if pending.reply.is_closed()
                || now.saturating_duration_since(pending.created_at) >= TCP_OPEN_TIMEOUT
            {
                expired_opens.push(stream_id);
                continue;
            }
            let effective_rto = self.rtt.rto_for_retry(pending.retransmit_count);
            if now.duration_since(pending.sent_at) >= effective_rto {
                if pending.retransmit_count >= MAX_TCP_OPEN_RETRIES {
                    expired_opens.push(stream_id);
                    continue;
                }
                pending.sent_at = now;
                pending.retransmit_count = pending.retransmit_count.saturating_add(1);
                resend_frames.push(Frame::TcpOpen {
                    stream_id,
                    rule_idx: pending.rule_idx,
                });
            }
        }

        for stream_id in expired_opens {
            if let Some(pending) = self.pending_opens.remove(&stream_id) {
                debug!(
                    stream_id,
                    retries = pending.retransmit_count,
                    "Evicting timed-out pending TcpOpen"
                );
                let _ = pending.reply.send(Err(TunnelError::Io(Error::new(
                    ErrorKind::TimedOut,
                    format!("TCP stream {stream_id} open timed out"),
                ))));
            }
        }

        for (&stream_id, st) in &mut self.streams {
            let is_stalled = [st.unacked.values().next(), st.unacked.values().next_back()]
                .into_iter()
                .flatten()
                .any(|item| {
                    now.saturating_duration_since(item.first_sent_at)
                        >= STREAM_UNACKED_STALL_TIMEOUT
                });
            if is_stalled {
                stalled_streams.push(stream_id);
                continue;
            }
            st.flush_deliver_queue();
            st.try_finish_rx();
            let _ = st.window_update_pending.swap(false, Ordering::AcqRel);
            if let Some(update) = st.window_update_frame(stream_id) {
                window_updates.push(update);
            }
            for (&seq, item) in &mut st.unacked {
                if resend_frames.len() >= MAX_STREAM_FLUSH_PER_TURN {
                    break;
                }
                let effective_rto = self.rtt.rto_for_retry(item.retransmit_count);
                if now.duration_since(item.sent_at) >= effective_rto {
                    match &item.payload {
                        UnackedPayload::Data(d) => {
                            if d.len() > st.peer_window {
                                continue;
                            }
                            item.sent_at = now;
                            item.retransmitted = true;
                            item.retransmit_count = item.retransmit_count.saturating_add(1);
                            resend_frames.push(Frame::TcpData {
                                stream_id,
                                seq,
                                data: d.clone(),
                            });
                        }
                        UnackedPayload::Fin => {
                            item.sent_at = now;
                            item.retransmitted = true;
                            item.retransmit_count = item.retransmit_count.saturating_add(1);
                            resend_frames.push(Frame::TcpFin { stream_id, seq });
                        }
                    }
                }
            }
            if Self::stream_window_blocked(st)
                && st
                    .last_zero_window_probe_at
                    .is_none_or(|at| now.duration_since(at) >= ZERO_WINDOW_PROBE_INTERVAL)
            {
                st.last_zero_window_probe_at = Some(now);
                probe_frames.push(Frame::TcpData {
                    stream_id,
                    seq: st.next_tx_seq,
                    data: Vec::new(),
                });
            }
        }

        for stream_id in stalled_streams {
            if let Some(mut st) = self.streams.remove(&stream_id) {
                debug!(
                    stream_id,
                    "Aborting wedged TCP stream after unacked stall timeout"
                );
                st.reset();
                let _ = self.send_frame(&Frame::TcpRst { stream_id }).await;
            }
        }

        for frame in window_updates {
            let _ = self.send_frame(&frame).await;
        }
        if !resend_frames.is_empty() {
            let count = resend_frames.len() as u64;
            for frame in resend_frames {
                let _ = self.send_frame(&frame).await;
            }
            self.counters
                .retransmits
                .fetch_add(count, Ordering::Relaxed);
        }
        for frame in probe_frames {
            let _ = self.send_frame(&frame).await;
        }
    }

    fn stream_window_blocked(st: &StreamState) -> bool {
        let pending_blocked = st.pending_writes.front().is_some_and(|(chunk, _)| {
            st.in_flight_bytes
                .checked_add(chunk.len())
                .is_none_or(|total| total > st.peer_window)
        });
        let retransmit_blocked = st.unacked.values().any(|item| match &item.payload {
            UnackedPayload::Data(d) => d.len() > st.peer_window,
            UnackedPayload::Fin => false,
        });
        pending_blocked || retransmit_blocked
    }

    fn gc_stream(&mut self, stream_id: u32) {
        if self
            .streams
            .get(&stream_id)
            .is_some_and(StreamState::is_done)
        {
            self.streams.remove(&stream_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{in_memory_pair, FaultConfig, InMemoryTransport};

    #[tokio::test]
    async fn udp_burst_does_not_drop_tcp_open_event() {
        let psk = [0x42u8; 32];
        let (a, b) = in_memory_pair(FaultConfig::default(), FaultConfig::default());
        let cfg = TunnelConfig {
            psk,
            handshake_timeout: Duration::from_secs(5),
            ..TunnelConfig::default()
        };
        let (init_res, resp_res) = tokio::join!(
            TunnelSession::connect_initiator(Arc::new(a), cfg.clone()),
            TunnelSession::accept_responder(Arc::new(b), cfg),
        );
        let (client, _client_rx) = init_res.unwrap();
        let (server, mut server_rx) = resp_res.unwrap();

        // Blast far more UDP datagrams than EVENT_CHANNEL_CAP without reading server_rx.
        for i in 0..800u32 {
            client.send_udp(7, &i.to_be_bytes()).await.unwrap();
        }
        let open_task = tokio::spawn(async move {
            let s = client.open_tcp(3).await.unwrap();
            (client, s)
        });

        let mut saw_tcp_open = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(Duration::from_millis(500), server_rx.recv()).await {
                Ok(Some(IncomingStreamEvent::TcpOpen { rule_idx, .. })) => {
                    assert_eq!(rule_idx, 3);
                    saw_tcp_open = true;
                    break;
                }
                Ok(Some(IncomingStreamEvent::UdpData { .. })) => continue,
                _ => break,
            }
        }
        assert!(saw_tcp_open, "TcpOpen must survive a large UDP burst");

        let (client, stream) = open_task.await.unwrap();
        drop(stream); // Exercise Drop -> StreamAbort without panicking.
        assert!(!client.is_closed());
        client.close().await;
        server.close().await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(client.is_closed());
    }

    #[tokio::test]
    async fn udp_frag_1392b_and_4096b_in_order_and_out_of_order() {
        for reorder_rate in [0.0, 1.0] {
            let psk = [0x66u8; 32];
            let (a, b) = in_memory_pair(
                FaultConfig {
                    reorder_rate,
                    seed: 7,
                    ..FaultConfig::default()
                },
                FaultConfig::default(),
            );
            let cfg = TunnelConfig {
                psk,
                handshake_timeout: Duration::from_secs(5),
                ..TunnelConfig::default()
            };
            let (init_res, resp_res) = tokio::join!(
                TunnelSession::connect_initiator(Arc::new(a), cfg.clone()),
                TunnelSession::accept_responder(Arc::new(b), cfg),
            );
            let (client, _client_rx) = init_res.unwrap();
            let (server, mut server_rx) = resp_res.unwrap();

            let p1392: Vec<u8> = (0..1392).map(|i| (i % 251) as u8).collect();
            let p4096: Vec<u8> = (0..4096).map(|i| ((i * 7 + 3) % 253) as u8).collect();

            client.send_udp(5, &p1392).await.unwrap();
            client.send_udp(5, &p4096).await.unwrap();
            // Flush any final fragment held by FaultInjector when reorder_rate == 1.0.
            client.send_udp(99, b"flush").await.unwrap();

            let mut received = Vec::new();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            while received.len() < 2 && tokio::time::Instant::now() < deadline {
                match tokio::time::timeout(Duration::from_millis(500), server_rx.recv()).await {
                    Ok(Some(IncomingStreamEvent::UdpData { channel_id, data })) => {
                        if channel_id == 5 {
                            received.push(data);
                        }
                    }
                    _ => break,
                }
            }

            assert!(
                received.contains(&p1392),
                "missing 1392B UDP datagram (reorder_rate={reorder_rate})"
            );
            assert!(
                received.contains(&p4096),
                "missing 4096B UDP datagram (reorder_rate={reorder_rate})"
            );

            client.close().await;
            server.close().await;
        }
    }

    #[tokio::test]
    async fn fatal_send_errors_terminate_session_after_two_failures() {
        use std::sync::atomic::AtomicUsize;

        struct FatalSendTransport {
            inner: InMemoryTransport,
            fail_sends: Arc<AtomicBool>,
            send_attempts: Arc<AtomicUsize>,
        }

        impl TunnelTransport for FatalSendTransport {
            fn send<'a>(&'a self, data: &'a [u8]) -> crate::transport::BoxFuture<'a, IoResult<()>> {
                Box::pin(async move {
                    if self.fail_sends.load(Ordering::Acquire) {
                        self.send_attempts.fetch_add(1, Ordering::AcqRel);
                        return Err(Error::new(
                            ErrorKind::NetworkUnreachable,
                            "simulated network unreachable",
                        ));
                    }
                    self.inner.send(data).await
                })
            }

            fn recv<'a>(
                &'a self,
            ) -> crate::transport::BoxFuture<'a, IoResult<(Vec<u8>, Option<std::net::SocketAddr>)>>
            {
                self.inner.recv()
            }

            fn peer_addr(&self) -> Option<std::net::SocketAddr> {
                self.inner.peer_addr()
            }

            fn set_peer_addr(&self, addr: std::net::SocketAddr) {
                self.inner.set_peer_addr(addr);
            }
        }

        let psk = [0x99u8; 32];
        let (a, b) = in_memory_pair(FaultConfig::default(), FaultConfig::default());
        let fail_sends = Arc::new(AtomicBool::new(false));
        let send_attempts = Arc::new(AtomicUsize::new(0));
        let ta = Arc::new(FatalSendTransport {
            inner: a,
            fail_sends: Arc::clone(&fail_sends),
            send_attempts: Arc::clone(&send_attempts),
        });
        let tb = Arc::new(b);
        let cfg = TunnelConfig {
            psk,
            handshake_timeout: Duration::from_secs(5),
            heartbeat_interval: Duration::from_millis(200),
            idle_timeout: Duration::from_secs(8),
            fatal_send_error_grace: Duration::ZERO,
            ..TunnelConfig::default()
        };
        assert_eq!(TunnelConfig::default().idle_timeout, Duration::from_secs(8));

        let (init_res, resp_res) = tokio::join!(
            TunnelSession::connect_initiator(ta, cfg.clone()),
            TunnelSession::accept_responder(tb, cfg),
        );
        let (client, _client_rx) = init_res.unwrap();
        let (server, _server_rx) = resp_res.unwrap();

        fail_sends.store(true, Ordering::Release);
        client.send_udp(1, b"pkt-1").await.unwrap();
        client.send_udp(1, b"pkt-2").await.unwrap();

        for _ in 0..40 {
            if client.is_closed() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            client.is_closed(),
            "session must terminate immediately after 2 consecutive fatal send errors"
        );
        assert_eq!(send_attempts.load(Ordering::Acquire), 2);
        server.close().await;
    }

    #[tokio::test]
    async fn responder_echoes_request_magic_and_completes_multi_pair_udp_handshake() {
        use crate::transport::UdpTransport;
        use tokio::net::UdpSocket;

        // Initiator binds 2 sockets: pair 0 targets a dead port, pair 1 targets responder's active socket.
        let init_s0 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let init_s1 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let init_s1_addr = init_s1.local_addr().unwrap();

        // Responder binds 2 sockets: pair 0 targets a dead port, pair 1 targets init_s1.
        let resp_s0 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let resp_s1 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let resp_s1_addr = resp_s1.local_addr().unwrap();

        let dead_sink = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let dead_addr = dead_sink.local_addr().unwrap();

        let init_transport = Arc::new(
            UdpTransport::new(vec![
                (Arc::clone(&init_s0), dead_addr),
                (Arc::clone(&init_s1), resp_s1_addr),
            ])
            .unwrap(),
        );
        let resp_transport = Arc::new(
            UdpTransport::new(vec![
                (Arc::clone(&resp_s0), dead_addr),
                (Arc::clone(&resp_s1), init_s1_addr),
            ])
            .unwrap(),
        );

        let cfg = TunnelConfig {
            psk: [0x77u8; 32],
            handshake_timeout: Duration::from_secs(3),
            ..TunnelConfig::default()
        };

        let resp_cfg = cfg.clone();
        let resp_task =
            tokio::spawn(
                async move { TunnelSession::accept_responder(resp_transport, resp_cfg).await },
            );

        // Give responder a moment to enter accept_responder loop, then send REQUEST_MAGIC from init_s1.
        tokio::time::sleep(Duration::from_millis(20)).await;
        init_s1.send_to(&REQUEST_MAGIC, resp_s1_addr).await.unwrap();

        // Verify responder immediately echoes RESPONSE_MAGIC back to init_s1.
        let mut buf = [0u8; 64];
        let mut saw_echo = false;
        let echo_deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        while tokio::time::Instant::now() < echo_deadline {
            match tokio::time::timeout(Duration::from_millis(200), init_s1.recv_from(&mut buf))
                .await
            {
                Ok(Ok((n, from))) if from == resp_s1_addr && buf[..n] == RESPONSE_MAGIC => {
                    saw_echo = true;
                    break;
                }
                Ok(Ok(_)) => continue,
                _ => break,
            }
        }
        assert!(
            saw_echo,
            "responder must echo RESPONSE_MAGIC for REQUEST_MAGIC"
        );

        // Now complete the multi-pair handshake (pair 0 is dead; pair 1 must win and lock!).
        let (init_sess, _init_rx) = TunnelSession::connect_initiator(init_transport.clone(), cfg)
            .await
            .expect("multi-pair initiator handshake should succeed");
        let (resp_sess, _resp_rx) = resp_task
            .await
            .unwrap()
            .expect("multi-pair responder handshake should succeed");

        assert_eq!(init_transport.peer_addr(), Some(resp_s1_addr));
        init_sess.close().await;
        resp_sess.close().await;
    }

    #[tokio::test]
    async fn initiator_replies_response_magic_and_handshakes_on_request_magic_pair() {
        use crate::transport::UdpTransport;
        use tokio::net::UdpSocket;

        // Initiator binds 2 sockets both initially targeting a dead sink so only
        // the incoming REQUEST_MAGIC source on pair 1 can trigger the handshake.
        let init_s0 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let init_s1 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let init_s1_addr = init_s1.local_addr().unwrap();
        let dead_sink = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let dead_addr = dead_sink.local_addr().unwrap();

        let resp_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let resp_addr = resp_sock.local_addr().unwrap();

        let init_transport = Arc::new(
            UdpTransport::new(vec![
                (Arc::clone(&init_s0), dead_addr),
                (Arc::clone(&init_s1), dead_addr),
            ])
            .unwrap(),
        );

        let psk = [0x88u8; 32];
        let cfg = TunnelConfig {
            psk,
            handshake_timeout: Duration::from_secs(3),
            ..TunnelConfig::default()
        };

        let init_transport_task = Arc::clone(&init_transport);
        let init_task = tokio::spawn(async move {
            TunnelSession::connect_initiator(init_transport_task, cfg).await
        });

        tokio::time::sleep(Duration::from_millis(20)).await;
        resp_sock
            .send_to(&REQUEST_MAGIC, init_s1_addr)
            .await
            .unwrap();

        let mut buf = [0u8; 2048];
        let mut saw_resp_magic = false;
        let mut init_pkt = None;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        while (!saw_resp_magic || init_pkt.is_none()) && tokio::time::Instant::now() < deadline {
            match tokio::time::timeout(Duration::from_millis(250), resp_sock.recv_from(&mut buf))
                .await
            {
                Ok(Ok((n, from))) if from == init_s1_addr => {
                    let pkt = &buf[..n];
                    if pkt == RESPONSE_MAGIC {
                        saw_resp_magic = true;
                    } else if is_handshake_packet(pkt) {
                        init_pkt = Some(pkt.to_vec());
                    }
                }
                Ok(Ok(_)) => continue,
                _ => break,
            }
        }

        assert!(
            saw_resp_magic,
            "initiator must reply RESPONSE_MAGIC to incoming REQUEST_MAGIC"
        );
        let init_pkt = init_pkt.expect("initiator must immediately send init_pkt to magic sender");

        let resp_hs = HandshakeState::new_responder(psk);
        let (resp_pkt, _resp_cipher) = resp_hs
            .handle_init(&init_pkt)
            .expect("responder should accept init_pkt sent on REQUEST_MAGIC pair");
        resp_sock.send_to(&resp_pkt, init_s1_addr).await.unwrap();

        let (init_sess, _init_rx) = init_task
            .await
            .unwrap()
            .expect("initiator handshake must complete on exact (pair_idx, addr)");
        assert_eq!(init_transport.peer_addr(), Some(resp_addr));
        init_sess.close().await;
    }

    #[tokio::test]
    async fn responder_emits_response_magic_periodically_and_accepts_prflx_initiator() {
        use crate::transport::UdpTransport;
        use tokio::net::UdpSocket;

        let resp_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let resp_addr = resp_sock.local_addr().unwrap();

        // Initiator's primary socket receives periodic RESPONSE_MAGIC probes from responder.
        let init_primary = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let init_primary_addr = init_primary.local_addr().unwrap();
        // Initiator's alternate (prflx) socket completes the X25519 handshake.
        let init_prflx = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let init_prflx_addr = init_prflx.local_addr().unwrap();

        let resp_transport = Arc::new(UdpTransport::single(resp_sock, init_primary_addr));

        let psk = [0xABu8; 32];
        let cfg = TunnelConfig {
            psk,
            handshake_timeout: Duration::from_secs(3),
            ..TunnelConfig::default()
        };

        let resp_transport_task = Arc::clone(&resp_transport);
        let resp_task =
            tokio::spawn(
                async move { TunnelSession::accept_responder(resp_transport_task, cfg).await },
            );

        let mut buf = [0u8; 2048];
        let mut resp_magic_count = 0usize;
        let probe_deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        while resp_magic_count < 2 && tokio::time::Instant::now() < probe_deadline {
            match tokio::time::timeout(Duration::from_millis(300), init_primary.recv_from(&mut buf))
                .await
            {
                Ok(Ok((n, from))) if from == resp_addr && buf[..n] == RESPONSE_MAGIC => {
                    resp_magic_count += 1;
                }
                Ok(Ok(_)) => continue,
                _ => break,
            }
        }
        assert!(
            resp_magic_count >= 2,
            "responder must periodically emit RESPONSE_MAGIC (saw {resp_magic_count})"
        );

        let init_hs = HandshakeState::new_initiator(psk);
        let init_pkt = init_hs.build_init();
        init_prflx.send_to(&init_pkt, resp_addr).await.unwrap();

        let (n, from) =
            tokio::time::timeout(Duration::from_secs(1), init_prflx.recv_from(&mut buf))
                .await
                .expect("responder should reply to prflx init_pkt")
                .unwrap();
        assert_eq!(from, resp_addr);
        let _init_cipher = init_hs
            .handle_resp(&buf[..n])
            .expect("prflx initiator must accept handshake response");

        let (resp_sess, _resp_rx) = resp_task
            .await
            .unwrap()
            .expect("responder handshake must succeed from prflx address");
        assert_eq!(resp_transport.peer_addr(), Some(init_prflx_addr));
        resp_sess.close().await;
    }

    #[tokio::test]
    async fn last_rx_elapsed_starts_near_zero_advances_idle_and_resets_on_rx() {
        use crate::transport::UdpTransport;
        use tokio::net::UdpSocket;

        let sock_a = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let sock_b = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let addr_a = sock_a.local_addr().unwrap();
        let addr_b = sock_b.local_addr().unwrap();

        let tr_a = Arc::new(UdpTransport::single(sock_a, addr_b));
        let tr_b = Arc::new(UdpTransport::single(sock_b, addr_a));

        let psk = [0x42u8; 32];
        let cfg = TunnelConfig {
            psk,
            handshake_timeout: Duration::from_secs(3),
            heartbeat_interval: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(30),
            ..TunnelConfig::default()
        };
        let cfg_b = cfg.clone();

        let (res_a, res_b) = tokio::join!(
            TunnelSession::connect_initiator(tr_a, cfg),
            TunnelSession::accept_responder(tr_b, cfg_b),
        );
        let (sess_a, _rx_a) = res_a.unwrap();
        let (sess_b, mut rx_b) = res_b.unwrap();

        assert!(sess_b.last_rx_elapsed() < Duration::from_millis(100));

        tokio::time::sleep(Duration::from_millis(120)).await;
        let idle_elapsed = sess_b.last_rx_elapsed();
        assert!(
            idle_elapsed >= Duration::from_millis(100),
            "expected idle_elapsed >= 100ms, got {idle_elapsed:?}"
        );

        sess_a.send_udp(7, b"ping").await.unwrap();
        let ev = tokio::time::timeout(Duration::from_secs(1), rx_b.recv())
            .await
            .expect("should receive UDP packet")
            .expect("channel open");
        assert!(matches!(
            ev,
            IncomingStreamEvent::UdpData { channel_id: 7, .. }
        ));

        let after_rx = sess_b.last_rx_elapsed();
        assert!(
            after_rx < Duration::from_millis(80),
            "expected after_rx < 80ms after receiving packet, got {after_rx:?}"
        );

        sess_a.close().await;
        sess_b.close().await;
    }

    #[tokio::test]
    async fn transient_fatal_send_errors_within_grace_do_not_kill_session() {
        use std::sync::atomic::AtomicUsize;

        struct TransientFatalTransport {
            inner: InMemoryTransport,
            fail_sends: Arc<AtomicBool>,
            fail_count: Arc<AtomicUsize>,
        }

        impl TunnelTransport for TransientFatalTransport {
            fn send<'a>(&'a self, data: &'a [u8]) -> crate::transport::BoxFuture<'a, IoResult<()>> {
                Box::pin(async move {
                    if self.fail_sends.load(Ordering::Acquire) {
                        self.fail_count.fetch_add(1, Ordering::AcqRel);
                        return Err(Error::new(
                            ErrorKind::NetworkUnreachable,
                            "transient 5g handover unreachable",
                        ));
                    }
                    self.inner.send(data).await
                })
            }

            fn recv<'a>(
                &'a self,
            ) -> crate::transport::BoxFuture<'a, IoResult<(Vec<u8>, Option<std::net::SocketAddr>)>>
            {
                self.inner.recv()
            }

            fn peer_addr(&self) -> Option<std::net::SocketAddr> {
                self.inner.peer_addr()
            }

            fn set_peer_addr(&self, addr: std::net::SocketAddr) {
                self.inner.set_peer_addr(addr);
            }
        }

        let psk = [0x9Au8; 32];
        let (a, b) = in_memory_pair(FaultConfig::default(), FaultConfig::default());
        let fail_sends = Arc::new(AtomicBool::new(false));
        let fail_count = Arc::new(AtomicUsize::new(0));
        let ta = Arc::new(TransientFatalTransport {
            inner: a,
            fail_sends: Arc::clone(&fail_sends),
            fail_count: Arc::clone(&fail_count),
        });
        let tb = Arc::new(b);
        let cfg = TunnelConfig {
            psk,
            handshake_timeout: Duration::from_secs(5),
            heartbeat_interval: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(10),
            fatal_send_error_grace: Duration::from_secs(3),
            ..TunnelConfig::default()
        };
        assert_eq!(
            TunnelConfig::default().fatal_send_error_grace,
            Duration::from_secs(3)
        );

        let (init_res, resp_res) = tokio::join!(
            TunnelSession::connect_initiator(ta, cfg.clone()),
            TunnelSession::accept_responder(tb, cfg),
        );
        let (client, _client_rx) = init_res.unwrap();
        let (server, mut server_rx) = resp_res.unwrap();

        // Trigger 2 consecutive fatal send errors well within the 3s grace window.
        fail_sends.store(true, Ordering::Release);
        client.send_udp(1, b"drop-1").await.unwrap();
        client.send_udp(1, b"drop-2").await.unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;

        assert!(
            fail_count.load(Ordering::Acquire) >= 2,
            "expected at least 2 failed sends"
        );
        assert!(
            !client.is_closed(),
            "session must survive 2 transient fatal send errors within grace window"
        );

        // Network recovers: subsequent packet must succeed and reset error state.
        fail_sends.store(false, Ordering::Release);
        client.send_udp(1, b"recovered").await.unwrap();
        let ev = tokio::time::timeout(Duration::from_secs(1), server_rx.recv())
            .await
            .expect("should receive UDP packet after recovery")
            .expect("server event channel open");
        assert!(matches!(
            ev,
            IncomingStreamEvent::UdpData {
                channel_id: 1,
                ref data
            } if data == b"recovered"
        ));
        assert!(!client.is_closed());

        client.close().await;
        server.close().await;
    }

    #[test]
    fn udp_loss_estimator_tracks_seq_gaps_reorders_and_frag_expiry() {
        let mut est = UdpLossEstimator::default();
        let t0 = Instant::now();

        // In-order packets: 0% loss.
        for seq in 0..10u32 {
            est.on_udp_data(t0, 1, seq);
        }
        assert_eq!(est.loss_pct(t0), 0.0);

        // Skip seq 10 (gap of 1), receive seq 11 -> expected=12, received=11 -> ~8.33% loss.
        est.on_udp_data(t0, 1, 11);
        let loss_with_gap = est.loss_pct(t0);
        assert!(
            (loss_with_gap - (100.0 / 12.0)).abs() < 0.01,
            "expected ~8.33% loss, got {loss_with_gap}"
        );

        // Late out-of-order arrival of seq 10 closes the gap -> back to 0% loss.
        est.on_udp_data(t0, 1, 10);
        assert_eq!(est.loss_pct(t0), 0.0);

        // Expired incomplete UdpFrag adds real loss.
        est.on_udp_frag_expired(t0 + Duration::from_millis(500), 2);
        let loss_after_frag_exp = est.loss_pct(t0 + Duration::from_millis(500));
        assert!(
            loss_after_frag_exp > 10.0,
            "expected >10% loss after 2 expired frags, got {loss_after_frag_exp}"
        );

        // After the 3s sliding window expires, loss decays back to 0%.
        assert_eq!(est.loss_pct(t0 + Duration::from_secs(4)), 0.0);
    }

    #[tokio::test]
    async fn adaptive_udp_fec_skips_2frag_parity_on_low_loss_and_enables_on_high_loss() {
        let psk = [0x55u8; 32];
        // Clean client->server path, 8% loss on server->client path (random wireless loss band).
        let (a, b) = in_memory_pair(
            FaultConfig::default(),
            FaultConfig {
                loss_rate: 0.08,
                seed: 42,
                ..FaultConfig::default()
            },
        );
        let client_cfg = TunnelConfig {
            psk,
            handshake_timeout: Duration::from_secs(5),
            udp_fec_k: 4,
            adaptive_udp_fec: true,
            ..TunnelConfig::default()
        };
        let server_cfg = TunnelConfig {
            psk,
            handshake_timeout: Duration::from_secs(5),
            udp_fec_k: 0,
            ..TunnelConfig::default()
        };

        let (init_res, resp_res) = tokio::join!(
            TunnelSession::connect_initiator(Arc::new(a), client_cfg),
            TunnelSession::accept_responder(Arc::new(b), server_cfg),
        );
        let (client, mut client_rx) = init_res.unwrap();
        let (server, mut server_rx) = resp_res.unwrap();

        // Phase 1: 0% observed loss on client -> adaptive FEC skips 2-frag (1392B) & UdpData parity.
        let payload_1392 = vec![0xABu8; 1392];
        for _ in 0..6 {
            client.send_udp(10, &payload_1392).await.unwrap();
            client.send_udp(11, b"small-udp").await.unwrap();
        }
        // Drain server_rx so we know client processed all sends.
        let mut received_1392 = 0usize;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while received_1392 < 6 && tokio::time::Instant::now() < deadline {
            if let Ok(Some(IncomingStreamEvent::UdpData { channel_id: 10, .. })) =
                tokio::time::timeout(Duration::from_millis(200), server_rx.recv()).await
            {
                received_1392 += 1;
            }
        }
        assert_eq!(received_1392, 6);
        let low_loss_stats = client.stats().await;
        assert_eq!(
            low_loss_stats.udp_fec_sent, 0,
            "adaptive FEC must skip 2-frag and UdpData parity at 0% loss"
        );

        // Phase 2: Server sends 80 small UDP packets over the 8%-loss path to client.
        for i in 0..80u32 {
            server.send_udp(20, &i.to_be_bytes()).await.unwrap();
        }
        // Drain some received packets on client so loss estimator observes real sequence gaps.
        let drain_deadline = tokio::time::Instant::now() + Duration::from_millis(500);
        while tokio::time::Instant::now() < drain_deadline {
            match tokio::time::timeout(Duration::from_millis(50), client_rx.recv()).await {
                Ok(Some(_)) => continue,
                _ => break,
            }
        }
        let observed_loss = client.stats().await.udp_loss_pct;
        assert!(
            observed_loss >= 2.0,
            "expected client to observe >= 2% UDP loss, got {observed_loss}"
        );

        // Now send 1392B (2-frag) packets from client -> adaptive FEC must enable 2-frag parity.
        for _ in 0..4 {
            client.send_udp(10, &payload_1392).await.unwrap();
        }
        tokio::time::sleep(Duration::from_millis(80)).await;
        let high_loss_stats = client.stats().await;
        assert!(
            high_loss_stats.udp_fec_sent >= 4,
            "adaptive FEC must emit 2-frag parity when loss >= 2%, got {}",
            high_loss_stats.udp_fec_sent
        );

        client.close().await;
        server.close().await;
    }

    #[test]
    fn adaptive_fec_congestion_circuit_breaker_disables_fec_at_15pct_and_above() {
        assert_eq!(adaptive_fec_effective_k(4, 0.5), None);
        assert_eq!(adaptive_fec_effective_k(4, 2.5), Some(8));
        assert_eq!(adaptive_fec_effective_k(4, 8.0), Some(4));
        assert_eq!(adaptive_fec_effective_k(4, 14.9), Some(4));
        assert_eq!(adaptive_fec_effective_k(4, 15.0), None);
        assert_eq!(adaptive_fec_effective_k(4, 43.0), None);

        assert!(!adaptive_frag2_fec_enabled(1.9));
        assert!(adaptive_frag2_fec_enabled(2.0));
        assert!(adaptive_frag2_fec_enabled(14.9));
        assert!(!adaptive_frag2_fec_enabled(15.0));
        assert!(!adaptive_frag2_fec_enabled(43.0));
    }

    #[tokio::test]
    async fn probe_path_sends_heartbeat_on_all_pairs_for_zero_signaling_migration() {
        use crate::transport::UdpTransport;
        use tokio::net::UdpSocket;

        // Wrapper that allows blackholing pair 0 after handshake while pair 1 stays alive,
        // simulating a 5G/Wi-Fi handover where probe_path() triggers zero-signaling migration.
        struct HandoverTransport {
            pair0: (Arc<UdpSocket>, std::net::SocketAddr),
            pair1: (Arc<UdpSocket>, std::net::SocketAddr),
            inner: UdpTransport,
            pair0_blackholed: Arc<AtomicBool>,
        }

        impl TunnelTransport for HandoverTransport {
            fn send<'a>(&'a self, data: &'a [u8]) -> crate::transport::BoxFuture<'a, IoResult<()>> {
                Box::pin(async move {
                    if self.pair0_blackholed.load(Ordering::Acquire) {
                        return Ok(());
                    }
                    self.inner.send(data).await
                })
            }

            fn recv<'a>(
                &'a self,
            ) -> crate::transport::BoxFuture<'a, IoResult<(Vec<u8>, Option<std::net::SocketAddr>)>>
            {
                self.inner.recv()
            }

            fn recv_with_pair<'a>(
                &'a self,
            ) -> crate::transport::BoxFuture<'a, IoResult<crate::transport::RecvPacketWithPair>>
            {
                self.inner.recv_with_pair()
            }

            fn send_all_pairs<'a>(
                &'a self,
                data: &'a [u8],
            ) -> crate::transport::BoxFuture<'a, IoResult<()>> {
                Box::pin(async move {
                    if !self.pair0_blackholed.load(Ordering::Acquire) {
                        let _ = self.pair0.0.send_to(data, self.pair0.1).await;
                    }
                    self.pair1.0.send_to(data, self.pair1.1).await?;
                    Ok(())
                })
            }

            fn send_to_pair<'a>(
                &'a self,
                data: &'a [u8],
                addr: std::net::SocketAddr,
                pair_idx: Option<usize>,
            ) -> crate::transport::BoxFuture<'a, IoResult<()>> {
                self.inner.send_to_pair(data, addr, pair_idx)
            }

            fn lock_pair(&self, pair_idx: Option<usize>, addr: std::net::SocketAddr) {
                self.inner.lock_pair(pair_idx, addr);
            }

            fn peer_addr(&self) -> Option<std::net::SocketAddr> {
                self.inner.peer_addr()
            }

            fn set_peer_addr(&self, addr: std::net::SocketAddr) {
                self.inner.set_peer_addr(addr);
            }
        }

        let resp_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let resp_addr = resp_sock.local_addr().unwrap();

        let init_s0 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let init_s1 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let init_s0_addr = init_s0.local_addr().unwrap();
        let init_s1_addr = init_s1.local_addr().unwrap();

        let pair0_blackholed = Arc::new(AtomicBool::new(false));
        let init_tr: Arc<dyn TunnelTransport> = Arc::new(HandoverTransport {
            pair0: (Arc::clone(&init_s0), resp_addr),
            pair1: (Arc::clone(&init_s1), resp_addr),
            inner: UdpTransport::new(vec![
                (Arc::clone(&init_s0), resp_addr),
                (Arc::clone(&init_s1), resp_addr),
            ])
            .unwrap(),
            pair0_blackholed: Arc::clone(&pair0_blackholed),
        });
        let resp_udp = Arc::new(UdpTransport::single(resp_sock, init_s0_addr));
        let resp_tr: Arc<dyn TunnelTransport> = resp_udp.clone();

        let cfg = TunnelConfig {
            psk: [0xC3u8; 32],
            handshake_timeout: Duration::from_secs(3),
            heartbeat_interval: Duration::from_secs(30),
            idle_timeout: Duration::from_secs(30),
            ..TunnelConfig::default()
        };

        let (init_res, resp_res) = tokio::join!(
            TunnelSession::connect_initiator(init_tr, cfg.clone()),
            TunnelSession::accept_responder(resp_tr, cfg),
        );
        let (init_sess, _init_rx) = init_res.unwrap();
        let (resp_sess, _resp_rx) = resp_res.unwrap();

        // Simulate primary path (pair 0) dying; call probe_path() to send Heartbeat on pair 1.
        pair0_blackholed.store(true, Ordering::Release);
        init_sess.probe_path().await;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        let mut migrated = false;
        while tokio::time::Instant::now() < deadline {
            if resp_udp.peer_addr() == Some(init_s1_addr)
                && resp_sess.stats().await.peer_migrations >= 1
            {
                migrated = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            migrated,
            "probe_path must send authenticated Heartbeat across all pairs and trigger peer migration"
        );

        init_sess.close().await;
        resp_sess.close().await;
    }

    #[test]
    fn handshake_retry_interval_uses_fast_early_rounds_then_steady_interval() {
        assert_eq!(handshake_retry_interval(0), Duration::from_millis(50));
        assert_eq!(handshake_retry_interval(1), Duration::from_millis(50));
        assert_eq!(handshake_retry_interval(2), Duration::from_millis(50));
        assert_eq!(handshake_retry_interval(3), Duration::from_millis(150));
        assert_eq!(handshake_retry_interval(10), Duration::from_millis(150));
    }

    #[tokio::test]
    async fn handshake_recovers_fast_when_first_init_packet_is_dropped() {
        struct DropFirstHandshakeTransport {
            inner: InMemoryTransport,
            dropped_first: AtomicBool,
        }

        impl TunnelTransport for DropFirstHandshakeTransport {
            fn send<'a>(&'a self, data: &'a [u8]) -> crate::transport::BoxFuture<'a, IoResult<()>> {
                Box::pin(async move {
                    if is_handshake_packet(data)
                        && !self.dropped_first.swap(true, Ordering::AcqRel)
                    {
                        return Ok(());
                    }
                    self.inner.send(data).await
                })
            }

            fn recv<'a>(
                &'a self,
            ) -> crate::transport::BoxFuture<'a, IoResult<(Vec<u8>, Option<std::net::SocketAddr>)>>
            {
                self.inner.recv()
            }

            fn peer_addr(&self) -> Option<std::net::SocketAddr> {
                self.inner.peer_addr()
            }

            fn set_peer_addr(&self, addr: std::net::SocketAddr) {
                self.inner.set_peer_addr(addr);
            }
        }

        let (a, b) = in_memory_pair(FaultConfig::default(), FaultConfig::default());
        let ta = Arc::new(DropFirstHandshakeTransport {
            inner: a,
            dropped_first: AtomicBool::new(false),
        });
        let tb = Arc::new(b);
        let cfg = TunnelConfig {
            psk: [0x77u8; 32],
            handshake_timeout: Duration::from_secs(3),
            ..TunnelConfig::default()
        };

        let start = Instant::now();
        let (init_res, resp_res) = tokio::join!(
            TunnelSession::connect_initiator(ta.clone(), cfg.clone()),
            TunnelSession::accept_responder(tb, cfg),
        );
        let elapsed = start.elapsed();

        assert!(ta.dropped_first.load(Ordering::Acquire));
        let (init_sess, _init_rx) = init_res.expect("initiator should recover from dropped init");
        let (resp_sess, _resp_rx) = resp_res.expect("responder should complete handshake");
        assert!(
            elapsed < Duration::from_millis(135),
            "expected fast 50ms early retry recovery (<135ms), got {elapsed:?}"
        );

        init_sess.close().await;
        resp_sess.close().await;
    }

    #[tokio::test]
    async fn interactive_small_udp_packets_bypass_video_burst_queue() {
        /// Wraps a transport with a realistic ~25 Mbps per-packet serialization delay
        /// (~400 us for a 1280 B video frame, ~20 us for a 64 B mouse packet) so we can
        /// observe real queueing latency under an I-frame burst.
        struct PacedTransport {
            inner: InMemoryTransport,
        }
        impl TunnelTransport for PacedTransport {
            fn send<'a>(&'a self, data: &'a [u8]) -> crate::transport::BoxFuture<'a, IoResult<()>> {
                Box::pin(async move {
                    let wire_delay = if data.len() > INTERACTIVE_UDP_MAX_LEN + 64 {
                        Duration::from_micros(400)
                    } else {
                        Duration::from_micros(20)
                    };
                    tokio::time::sleep(wire_delay).await;
                    self.inner.send(data).await
                })
            }

            fn recv<'a>(
                &'a self,
            ) -> crate::transport::BoxFuture<'a, IoResult<(Vec<u8>, Option<std::net::SocketAddr>)>>
            {
                self.inner.recv()
            }

            fn peer_addr(&self) -> Option<std::net::SocketAddr> {
                self.inner.peer_addr()
            }

            fn set_peer_addr(&self, addr: std::net::SocketAddr) {
                self.inner.set_peer_addr(addr);
            }
        }

        let (a, b) = in_memory_pair(FaultConfig::default(), FaultConfig::default());
        let ta = Arc::new(PacedTransport { inner: a });
        let tb = Arc::new(b);
        let cfg = TunnelConfig {
            psk: [0x88u8; 32],
            handshake_timeout: Duration::from_secs(3),
            ..TunnelConfig::default()
        };

        let (init_res, resp_res) = tokio::join!(
            TunnelSession::connect_initiator(ta, cfg.clone()),
            TunnelSession::accept_responder(tb, cfg),
        );
        let (init_sess, _init_rx) = init_res.expect("initiator handshake ok");
        let (resp_sess, mut resp_rx) = resp_res.expect("responder handshake ok");

        // Enqueue a 120-packet 1280 B video I-frame burst (~48 ms of paced wire backlog).
        let video_count: usize = 120;
        let mouse_count: usize = 5;
        let video_pkt = vec![0xABu8; 1280];
        for _ in 0..video_count {
            init_sess
                .send_udp_owned(1, video_pkt.clone())
                .await
                .expect("queue video pkt");
        }

        // Immediately inject 5 small 64 B interactive mouse packets AFTER the video burst.
        let mouse_sent_at = Instant::now();
        for idx in 0..mouse_count {
            let mut pkt = vec![0x55u8; 64];
            pkt[0] = idx as u8;
            init_sess
                .send_udp_owned(1, pkt)
                .await
                .expect("queue mouse pkt");
        }

        let mut video_before_last_mouse = 0usize;
        let mut mouse_seen = 0usize;
        let mut mouse_latencies_ms = Vec::new();
        let mut total_received = 0usize;

        let deadline = tokio::time::sleep(Duration::from_secs(5));
        tokio::pin!(deadline);
        while total_received < video_count + mouse_count {
            tokio::select! {
                _ = &mut deadline => panic!(
                    "timed out waiting for packets: received={total_received}, mouse_seen={mouse_seen}"
                ),
                ev = resp_rx.recv() => {
                    let Some(IncomingStreamEvent::UdpData { data, .. }) = ev else {
                        continue;
                    };
                    total_received += 1;
                    if data.len() == 64 {
                        mouse_seen += 1;
                        mouse_latencies_ms.push(mouse_sent_at.elapsed().as_secs_f64() * 1000.0);
                    } else if mouse_seen < mouse_count {
                        video_before_last_mouse += 1;
                    }
                }
            }
        }

        eprintln!(
            "SIM_RESULT mouse_seen={mouse_seen}/{mouse_count} video_before_last_mouse={video_before_last_mouse}/{video_count} mouse_latencies_ms={mouse_latencies_ms:?}"
        );
        assert_eq!(mouse_seen, mouse_count, "all interactive packets must arrive");
        assert!(
            video_before_last_mouse < video_count / 2,
            "interactive packets should jump ahead of queued video burst (video_before_last_mouse={video_before_last_mouse}/{video_count})"
        );

        init_sess.close().await;
        resp_sess.close().await;
    }

    #[tokio::test]
    async fn stray_tcp_data_replies_with_rst_to_stop_orphaned_retransmits() {
        /// Drops the very first outgoing encrypted `TcpRst` packet from the receiver
        /// (simulating a lost 1-shot RST during UDP congestion on video seek) while
        /// letting subsequent stray-data RSTs pass through.
        struct DropFirstRstTransport {
            inner: InMemoryTransport,
            rst_drop_armed: AtomicBool,
            dropped_once: AtomicBool,
        }

        impl TunnelTransport for DropFirstRstTransport {
            fn send<'a>(&'a self, data: &'a [u8]) -> crate::transport::BoxFuture<'a, IoResult<()>> {
                Box::pin(async move {
                    // Encrypted TcpRst frame is very small (header + 5-byte TcpRst + 16-byte AEAD tag).
                    // Armed only right before stream abort so we drop the 1-shot abort RST.
                    if self.rst_drop_armed.load(Ordering::Acquire)
                        && data.len() <= 40
                        && !self.dropped_once.swap(true, Ordering::AcqRel)
                    {
                        return Ok(());
                    }
                    self.inner.send(data).await
                })
            }

            fn recv<'a>(
                &'a self,
            ) -> crate::transport::BoxFuture<'a, IoResult<(Vec<u8>, Option<std::net::SocketAddr>)>>
            {
                self.inner.recv()
            }

            fn peer_addr(&self) -> Option<std::net::SocketAddr> {
                self.inner.peer_addr()
            }

            fn set_peer_addr(&self, addr: std::net::SocketAddr) {
                self.inner.set_peer_addr(addr);
            }
        }

        let (a, b) = in_memory_pair(FaultConfig::default(), FaultConfig::default());
        let ta = Arc::new(a);
        let tb = Arc::new(DropFirstRstTransport {
            inner: b,
            rst_drop_armed: AtomicBool::new(false),
            dropped_once: AtomicBool::new(false),
        });
        let cfg = TunnelConfig {
            psk: [0x99u8; 32],
            handshake_timeout: Duration::from_secs(3),
            rto_ms: 40,
            min_rto_ms: 25,
            ..TunnelConfig::default()
        };

        let (init_res, resp_res) = tokio::join!(
            TunnelSession::connect_initiator(ta, cfg.clone()),
            TunnelSession::accept_responder(tb.clone(), cfg),
        );
        let (init_sess, _init_rx) = init_res.expect("initiator handshake ok");
        let (resp_sess, mut resp_rx) = resp_res.expect("responder handshake ok");

        let mut client_stream = init_sess.open_tcp(1).await.expect("open tcp");
        let server_stream = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Some(IncomingStreamEvent::TcpOpen { stream, .. }) = resp_rx.recv().await {
                    break stream;
                }
            }
        })
        .await
        .expect("server received TcpOpen");

        // Arm the drop for the 1-shot RST when the receiver aborts the stream (video seek abort).
        tb.rst_drop_armed.store(true, Ordering::Release);
        drop(server_stream);
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(
            tb.dropped_once.load(Ordering::Acquire),
            "expected the initial 1-shot TcpRst to be dropped"
        );

        // Sender sends a stray TcpData chunk for the already-aborted stream;
        // receiver must reply with a fresh TcpRst so sender observes EOF/reset promptly.
        let _ = client_stream.send(&vec![0xABu8; 512]).await;
        let closed_promptly = tokio::time::timeout(Duration::from_secs(2), client_stream.recv())
            .await
            .expect("sender stream must be reset promptly by stray-TcpData RST");
        assert!(
            closed_promptly.is_none(),
            "sender stream should close with None after stray-TcpData TcpRst"
        );

        init_sess.close().await;
        resp_sess.close().await;
    }

    #[test]
    fn udp_fec_rx_channel_skips_cloning_without_parity_and_activates_on_parity() {
        let t0 = Instant::now();
        let mut ch = UdpFecRxChannel::new(None);

        // Adaptive / 0%-loss mode: without any recent parity packet, on_data must not
        // clone payloads or allocate FEC groups.
        for seq in 0..4u32 {
            assert!(ch.on_data(t0, seq, b"zero-loss-payload", false).is_none());
        }
        assert!(
            ch.groups.is_empty(),
            "0%-loss adaptive receiver must not buffer/clone UDP payloads"
        );

        // Receiving a parity frame activates buffering for subsequent packets.
        let mut dummy_parity = Vec::new();
        xor_into(&mut dummy_parity, b"seed");
        let _ = ch.on_parity(t0, 0, 4, dummy_parity);
        assert!(ch.last_parity_rx.is_some());

        // Group 1 (seq 4..8): drop seq 6, deliver seq 4, 5, 7, then parity -> recovers seq 6.
        let pkts: [&[u8]; 4] = [b"pkt-4", b"pkt-55", b"pkt-666", b"pkt-7777"];
        let mut g1_parity = Vec::new();
        for p in &pkts {
            xor_into(&mut g1_parity, p);
        }
        let t1 = t0 + Duration::from_millis(10);
        assert!(ch.on_data(t1, 4, pkts[0], false).is_none());
        assert!(ch.on_data(t1, 5, pkts[1], false).is_none());
        assert!(ch.on_data(t1, 7, pkts[3], false).is_none());
        assert!(!ch.groups.is_empty());

        let recovered = ch
            .on_parity(t1 + Duration::from_millis(5), 1, 4, g1_parity)
            .expect("should recover missing seq 6 after parity activation");
        assert_eq!(recovered, (6, pkts[2].to_vec()));

        // After UDP_FEC_RX_PARITY_TTL without parity, buffering deactivates and clears groups.
        let t_expired = t1 + UDP_FEC_RX_PARITY_TTL + Duration::from_secs(1);
        assert!(ch.on_data(t_expired, 100, b"after-ttl", false).is_none());
        assert!(ch.groups.is_empty());
        assert!(ch.last_parity_rx.is_none());

        // Static FEC mode (always_active = true) buffers from group 0 and recovers group 0.
        let mut static_ch = UdpFecRxChannel::new(Some(4));
        let mut g0_parity = Vec::new();
        for p in &pkts {
            xor_into(&mut g0_parity, p);
        }
        assert!(static_ch.on_data(t0, 1, pkts[1], true).is_none());
        assert!(static_ch.on_data(t0, 2, pkts[2], true).is_none());
        assert!(static_ch.on_data(t0, 3, pkts[3], true).is_none());
        let rec0 = static_ch
            .on_parity(t0, 0, 4, g0_parity)
            .expect("static FEC must recover group 0 immediately");
        assert_eq!(rec0, (0, pkts[0].to_vec()));
    }

    #[test]
    fn compute_heartbeat_interval_relaxes_when_idle_and_respects_idle_timeout() {
        // Active payload traffic (< 15s) keeps configured base heartbeat interval.
        assert_eq!(
            compute_heartbeat_interval(
                Duration::from_secs(1),
                Duration::from_secs(15),
                Duration::from_secs(0),
            ),
            Duration::from_secs(1)
        );
        assert_eq!(
            compute_heartbeat_interval(
                Duration::from_secs(1),
                Duration::from_secs(15),
                Duration::from_secs(14),
            ),
            Duration::from_secs(1)
        );
        assert_eq!(
            compute_heartbeat_interval(
                Duration::from_millis(50),
                Duration::from_secs(10),
                Duration::from_secs(5),
            ),
            Duration::from_millis(200)
        );

        // Idle (>= 15s without TCP/UDP/TUN payload) relaxes smoothly up to 5s while
        // keeping at least 3 heartbeats per idle_timeout.
        assert_eq!(
            compute_heartbeat_interval(
                Duration::from_secs(1),
                Duration::from_secs(15),
                Duration::from_secs(15),
            ),
            Duration::from_secs(5)
        );
        assert_eq!(
            compute_heartbeat_interval(
                Duration::from_secs(2),
                Duration::from_secs(20),
                Duration::from_secs(30),
            ),
            Duration::from_secs(5)
        );
        assert_eq!(
            compute_heartbeat_interval(
                Duration::from_secs(2),
                Duration::from_secs(8),
                Duration::from_secs(20),
            ),
            Duration::from_secs(8) / 3
        );
        assert_eq!(
            compute_heartbeat_interval(
                Duration::from_secs(60),
                Duration::from_secs(30),
                Duration::from_secs(20),
            ),
            Duration::from_secs(60)
        );
    }

    #[tokio::test]
    async fn pending_open_evicts_and_times_out_after_max_retries() {
        use crate::crypto::{AEAD_TAG_LEN, DATA_HEADER_LEN};

        const TCP_OPEN_WIRE_LEN: usize = DATA_HEADER_LEN + 7 + AEAD_TAG_LEN;

        struct DropTcpOpenTransport {
            inner: InMemoryTransport,
            armed: AtomicBool,
            dropped_opens: AtomicUsize,
        }

        impl TunnelTransport for DropTcpOpenTransport {
            fn send<'a>(&'a self, data: &'a [u8]) -> crate::transport::BoxFuture<'a, IoResult<()>> {
                Box::pin(async move {
                    if self.armed.load(Ordering::Acquire)
                        && is_data_packet(data)
                        && data.len() == TCP_OPEN_WIRE_LEN
                    {
                        self.dropped_opens.fetch_add(1, Ordering::AcqRel);
                        return Ok(());
                    }
                    self.inner.send(data).await
                })
            }

            fn recv<'a>(
                &'a self,
            ) -> crate::transport::BoxFuture<'a, IoResult<(Vec<u8>, Option<std::net::SocketAddr>)>>
            {
                self.inner.recv()
            }

            fn peer_addr(&self) -> Option<std::net::SocketAddr> {
                self.inner.peer_addr()
            }

            fn set_peer_addr(&self, addr: std::net::SocketAddr) {
                self.inner.set_peer_addr(addr);
            }
        }

        let (a, b) = in_memory_pair(FaultConfig::default(), FaultConfig::default());
        let ta = Arc::new(DropTcpOpenTransport {
            inner: a,
            armed: AtomicBool::new(false),
            dropped_opens: AtomicUsize::new(0),
        });
        let tb = Arc::new(b);
        let cfg = TunnelConfig {
            psk: [0xA5u8; 32],
            handshake_timeout: Duration::from_secs(3),
            heartbeat_interval: Duration::from_millis(200),
            idle_timeout: Duration::from_secs(5),
            rto_ms: 10,
            min_rto_ms: 10,
            max_rto_ms: 20,
            ..TunnelConfig::default()
        };

        let (init_res, resp_res) = tokio::join!(
            TunnelSession::connect_initiator(ta.clone(), cfg.clone()),
            TunnelSession::accept_responder(tb, cfg),
        );
        let (client, _client_rx) = init_res.expect("initiator handshake ok");
        let (server, _server_rx) = resp_res.expect("responder handshake ok");

        ta.armed.store(true, Ordering::Release);
        let open_res = tokio::time::timeout(Duration::from_secs(3), client.open_tcp(9))
            .await
            .expect("open_tcp must time out and evict instead of hanging forever");
        match open_res {
            Err(TunnelError::Io(err)) => assert_eq!(err.kind(), ErrorKind::TimedOut),
            Err(other) => panic!("expected TimedOut error, got {other:?}"),
            Ok(_) => panic!("expected open_tcp to fail when all TcpOpen packets are dropped"),
        }

        let expected_attempts = (MAX_TCP_OPEN_RETRIES as usize) + 1;
        assert_eq!(ta.dropped_opens.load(Ordering::Acquire), expected_attempts);
        assert!(
            !client.is_closed(),
            "evicting a timed-out pending_open must not kill the healthy session"
        );

        // Confirm no further TcpOpen retransmits occur after eviction.
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(ta.dropped_opens.load(Ordering::Acquire), expected_attempts);

        client.close().await;
        server.close().await;
    }

    #[tokio::test]
    async fn idle_tunnel_gates_rto_tick_and_enforces_idle_timeout() {
        let (a, b) = in_memory_pair(FaultConfig::default(), FaultConfig::default());
        let cfg = TunnelConfig {
            psk: [0xB4u8; 32],
            handshake_timeout: Duration::from_secs(3),
            heartbeat_interval: Duration::from_secs(10),
            idle_timeout: Duration::from_millis(300),
            ..TunnelConfig::default()
        };

        let (init_res, resp_res) = tokio::join!(
            TunnelSession::connect_initiator(Arc::new(a), cfg.clone()),
            TunnelSession::accept_responder(Arc::new(b), cfg),
        );
        let (client, _client_rx) = init_res.expect("initiator handshake ok");
        let (server, _server_rx) = resp_res.expect("responder handshake ok");

        // Let the initial handshake + probe heartbeat finish while idle with 0 open streams.
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!client.is_closed());

        // With heartbeat_interval=10s and 0 open streams (rto_tick gated off),
        // idle_sleep must still cleanly close the session once idle_timeout=300ms elapses.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while !client.is_closed() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(
            client.is_closed(),
            "idle session with gated rto_tick must still terminate on idle_timeout"
        );

        server.close().await;
    }
}
