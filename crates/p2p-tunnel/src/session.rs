//! Encrypted multiplexed tunnel session with reliable ordered TCP streams,
//! zero-HoL UDP datagram channels, heartbeat RTT, idle timeout, and
//! authenticated peer address migration.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{Error, ErrorKind, Result as IoResult};
use std::sync::atomic::{AtomicBool, Ordering};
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

const HANDSHAKE_RETRY_INTERVAL: Duration = Duration::from_millis(150);
const STREAM_RECV_CHANNEL_CAP: usize = 256;
const MAX_REORDER_CHUNKS: usize = 1024;
const EVENT_CHANNEL_CAP: usize = 512;
const TCP_EVENT_RESERVE: usize = 64;
const CMD_CHANNEL_CAP: usize = 512;
const UDP_FEC_MAX_GROUPS: usize = 32;
const UDP_FEC_MAX_SEEN: usize = 1024;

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
    parity: Vec<u8>,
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
    groups: BTreeMap<u32, UdpFecRxGroup>,
    delivered_set: HashSet<u32>,
    delivered_order: VecDeque<u32>,
}

impl UdpFecRxChannel {
    fn new(initial_k: Option<u8>) -> Self {
        Self {
            k: initial_k,
            groups: BTreeMap::new(),
            delivered_set: HashSet::new(),
            delivered_order: VecDeque::new(),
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

    fn on_data(&mut self, seq: u32, data: &[u8]) -> Option<(u32, Vec<u8>)> {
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

    fn on_parity(&mut self, group_id: u32, k: u8, parity: Vec<u8>) -> Option<(u32, Vec<u8>)> {
        if k < 2 {
            return None;
        }
        self.k = Some(k);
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
}

impl Default for TunnelConfig {
    fn default() -> Self {
        Self {
            psk: [0u8; 32],
            handshake_timeout: Duration::from_secs(10),
            heartbeat_interval: Duration::from_secs(2),
            idle_timeout: Duration::from_secs(20),
            rto_ms: 250,
            min_rto_ms: 50,
            max_rto_ms: 3000,
            send_window_bytes: 256 * 1024,
            udp_fec_k: 0,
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
    rx: mpsc::Receiver<Vec<u8>>,
    cmd_tx: mpsc::Sender<SessionCmd>,
    closed: bool,
}

impl TunnelTcpStream {
    /// Return this stream's multiplexed identifier.
    pub fn stream_id(&self) -> u32 {
        self.stream_id
    }

    /// Receive the next ordered chunk, or `None` on EOF/reset.
    pub async fn recv(&mut self) -> Option<Vec<u8>> {
        self.rx.recv().await
    }

    /// Reliably send `data` over this stream, chunked to `MAX_STREAM_CHUNK`.
    pub async fn send(&mut self, data: &[u8]) -> IoResult<()> {
        if self.closed {
            return Err(Error::new(ErrorKind::NotConnected, "stream closed"));
        }
        if data.is_empty() {
            return Ok(());
        }
        for chunk in data.chunks(MAX_STREAM_CHUNK) {
            let (ack_tx, ack_rx) = oneshot::channel();
            self.cmd_tx
                .send(SessionCmd::StreamSend {
                    stream_id: self.stream_id,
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

    /// Half-close the sending side of this stream by sending a reliable FIN.
    pub async fn close(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        let _ = self
            .cmd_tx
            .send(SessionCmd::StreamFin {
                stream_id: self.stream_id,
            })
            .await;
    }
}

impl Drop for TunnelTcpStream {
    fn drop(&mut self) {
        if !self.closed {
            self.closed = true;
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
    SendUdp {
        channel_id: u16,
        data: Vec<u8>,
    },
    Close,
}

enum UnackedPayload {
    Data(Vec<u8>),
    Fin,
}

struct UnackedItem {
    payload: UnackedPayload,
    sent_at: Instant,
    retransmitted: bool,
    retransmit_count: u8,
}

struct PendingOpen {
    rule_idx: u16,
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

    // Receiver state
    next_rx_seq: u32,
    reorder_buf: BTreeMap<u32, Vec<u8>>,
    deliver_queue: VecDeque<Vec<u8>>,
    fin_seq: Option<u32>,
    fin_delivered: bool,
    app_tx: Option<mpsc::Sender<Vec<u8>>>,
}

impl StreamState {
    fn new(app_tx: mpsc::Sender<Vec<u8>>, initial_window: usize) -> Self {
        Self {
            next_tx_seq: 0,
            peer_window: initial_window.max(MAX_STREAM_CHUNK),
            in_flight_bytes: 0,
            unacked: BTreeMap::new(),
            pending_writes: VecDeque::new(),
            pending_fin: false,
            fin_sent: false,
            next_rx_seq: 0,
            reorder_buf: BTreeMap::new(),
            deliver_queue: VecDeque::new(),
            fin_seq: None,
            fin_delivered: false,
            app_tx: Some(app_tx),
        }
    }

    fn advertised_window(&self, max_window: usize) -> u32 {
        let buffered_bytes: usize = self.deliver_queue.iter().map(|c| c.len()).sum::<usize>()
            + self.reorder_buf.values().map(|c| c.len()).sum::<usize>();
        max_window.saturating_sub(buffered_bytes) as u32
    }

    fn flush_deliver_queue(&mut self) {
        let Some(tx) = self.app_tx.as_ref() else {
            self.deliver_queue.clear();
            return;
        };
        while let Some(front) = self.deliver_queue.pop_front() {
            match tx.try_send(front) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(item)) => {
                    self.deliver_queue.push_front(item);
                    break;
                }
                Err(mpsc::error::TrySendError::Closed(_)) => {
                    self.app_tx = None;
                    self.deliver_queue.clear();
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
        self.reorder_buf.clear();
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
    stats: Arc<RwLock<TunnelStats>>,
    closed: Arc<AtomicBool>,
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

        let cipher = loop {
            if Instant::now() >= deadline {
                return Err(TunnelError::HandshakeTimeout);
            }
            let _ = transport.send(&init_pkt).await;

            let remaining = deadline.saturating_duration_since(Instant::now());
            let wait = remaining.min(HANDSHAKE_RETRY_INTERVAL);
            let recv_res = tokio::time::timeout(wait, transport.recv()).await;
            match recv_res {
                Ok(Ok((pkt, addr))) => {
                    if !is_handshake_packet(&pkt) {
                        continue;
                    }
                    match hs.handle_resp(&pkt) {
                        Ok(cipher) => {
                            if let Some(a) = addr {
                                transport.set_peer_addr(a);
                            }
                            break cipher;
                        }
                        Err(e) => {
                            debug!(error = %e, "Ignoring invalid handshake response");
                        }
                    }
                }
                Ok(Err(e)) => return Err(TunnelError::Io(e)),
                Err(_) => continue,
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

        const RESPONDER_PINHOLE_PROBE: [u8; 4] = [0x05, 0x84, 0x95, 0x04];

        let (cipher, cached_init_resp) = loop {
            if Instant::now() >= deadline {
                return Err(TunnelError::HandshakeTimeout);
            }
            let _ = transport.send(&RESPONDER_PINHOLE_PROBE).await;

            let remaining = deadline.saturating_duration_since(Instant::now());
            let wait = remaining.min(HANDSHAKE_RETRY_INTERVAL);
            match tokio::time::timeout(wait, transport.recv()).await {
                Ok(Ok((pkt, addr))) => {
                    if !is_handshake_packet(&pkt) {
                        continue;
                    }
                    match hs.handle_init(&pkt) {
                        Ok((resp, cipher)) => {
                            if let Some(a) = addr {
                                transport.set_peer_addr(a);
                                transport.send_to(&resp, a).await?;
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
                Err(_) => continue,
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
        let (event_tx, event_rx) = mpsc::channel(EVENT_CHANNEL_CAP);
        let rtt = RttEstimator::new(&config);
        let closed = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(RwLock::new(TunnelStats {
            established: true,
            current_rto_ms: Some(rtt.rto_ms),
            ..TunnelStats::default()
        }));

        let worker = SessionWorker {
            transport,
            cipher,
            config,
            rtt,
            stats: stats.clone(),
            closed: closed.clone(),
            cmd_tx: cmd_tx.clone(),
            cmd_rx,
            event_tx,
            pending_tcp_events: VecDeque::new(),
            next_stream_id: if is_initiator { 1 } else { 2 },
            streams: HashMap::new(),
            pending_opens: HashMap::new(),
            udp_tx_seq: HashMap::new(),
            udp_fec_tx: HashMap::new(),
            udp_fec_rx: HashMap::new(),
            start_instant: Instant::now(),
            last_rx_at: Instant::now(),
            cached_init_resp,
        };

        let task = tokio::spawn(worker.run());
        (
            Self {
                cmd_tx,
                stats,
                closed,
                task,
            },
            event_rx,
        )
    }

    /// Returns `true` if the session worker has terminated or the command channel is closed.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire) || self.cmd_tx.is_closed() || self.task.is_finished()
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

    /// Send an unordered zero-HoL UDP datagram on `channel_id`.
    pub async fn send_udp(&self, channel_id: u16, data: &[u8]) -> Result<(), TunnelError> {
        self.cmd_tx
            .send(SessionCmd::SendUdp {
                channel_id,
                data: data.to_vec(),
            })
            .await
            .map_err(|_| TunnelError::Closed)
    }

    /// Snapshot current session statistics.
    pub async fn stats(&self) -> TunnelStats {
        self.stats.read().await.clone()
    }

    /// Gracefully close the tunnel session and send a `Close` frame.
    pub async fn close(&self) {
        let _ = self.cmd_tx.send(SessionCmd::Close).await;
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
    stats: Arc<RwLock<TunnelStats>>,
    closed: Arc<AtomicBool>,
    cmd_tx: mpsc::Sender<SessionCmd>,
    cmd_rx: mpsc::Receiver<SessionCmd>,
    event_tx: mpsc::Sender<IncomingStreamEvent>,
    pending_tcp_events: VecDeque<IncomingStreamEvent>,
    next_stream_id: u32,
    streams: HashMap<u32, StreamState>,
    pending_opens: HashMap<u32, PendingOpen>,
    udp_tx_seq: HashMap<u16, u32>,
    udp_fec_tx: HashMap<u16, UdpFecTxGroup>,
    udp_fec_rx: HashMap<u16, UdpFecRxChannel>,
    start_instant: Instant,
    last_rx_at: Instant,
    cached_init_resp: Option<(Vec<u8>, Vec<u8>)>,
}

impl SessionWorker {
    async fn run(mut self) {
        let initial_rto = Duration::from_millis(self.config.rto_ms.max(10));
        let tick_dur =
            (initial_rto / 2).clamp(Duration::from_millis(10), Duration::from_millis(25));
        let mut rto_tick = tokio::time::interval(tick_dur);
        rto_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        let mut hb_tick = tokio::time::interval(
            self.config
                .heartbeat_interval
                .max(Duration::from_millis(200)),
        );
        hb_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Consume the immediate first tick and send an immediate probe heartbeat
        // so SRTT/RTO converge within 1 RTT.
        hb_tick.tick().await;
        let initial_ts_us = self.start_instant.elapsed().as_micros() as u64;
        let _ = self
            .send_frame(&Frame::Heartbeat {
                ts_us: initial_ts_us,
            })
            .await;

        loop {
            tokio::select! {
                recv_res = self.transport.recv() => {
                    match recv_res {
                        Ok((pkt, addr)) => {
                            if !self.handle_packet(pkt, addr).await {
                                break;
                            }
                        }
                        Err(e) => {
                            debug!(error = %e, "Tunnel transport recv ended");
                            break;
                        }
                    }
                }
                cmd = self.cmd_rx.recv() => {
                    match cmd {
                        Some(SessionCmd::OpenTcp { rule_idx, reply }) => {
                            let stream_id = self.next_stream_id;
                            self.next_stream_id = self.next_stream_id.wrapping_add(2);
                            let _ = self.send_frame(&Frame::TcpOpen { stream_id, rule_idx }).await;
                            self.pending_opens.insert(
                                stream_id,
                                PendingOpen {
                                    rule_idx,
                                    sent_at: Instant::now(),
                                    retransmit_count: 0,
                                    reply,
                                },
                            );
                        }
                        Some(SessionCmd::StreamSend { stream_id, data, queued }) => {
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
                        Some(SessionCmd::SendUdp { channel_id, data }) => {
                            let seq = {
                                let entry = self.udp_tx_seq.entry(channel_id).or_insert(0);
                                let s = *entry;
                                *entry = entry.wrapping_add(1);
                                s
                            };
                            let fec_frame = if self.config.udp_fec_k >= 2 {
                                let k = self.config.udp_fec_k;
                                let k_u32 = k as u32;
                                let group_id = seq / k_u32;
                                let slot = seq % k_u32;
                                let grp = self
                                    .udp_fec_tx
                                    .entry(channel_id)
                                    .or_insert_with(|| UdpFecTxGroup {
                                        group_id,
                                        parity: Vec::new(),
                                    });
                                if grp.group_id != group_id {
                                    grp.group_id = group_id;
                                    grp.parity.clear();
                                }
                                xor_into(&mut grp.parity, &data);
                                if slot == k_u32 - 1 {
                                    let parity = std::mem::take(&mut grp.parity);
                                    grp.group_id = group_id.wrapping_add(1);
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
                                self.stats.write().await.udp_fec_sent += 1;
                                if !self.send_frame(&fec).await {
                                    let mut stats = self.stats.write().await;
                                    stats.udp_fec_sent = stats.udp_fec_sent.saturating_sub(1);
                                }
                            }
                        }
                        Some(SessionCmd::Close) | None => {
                            let _ = self.send_frame(&Frame::Close).await;
                            break;
                        }
                    }
                }
                _ = rto_tick.tick() => {
                    if self.last_rx_at.elapsed() >= self.config.idle_timeout {
                        debug!("Tunnel session idle timeout");
                        break;
                    }
                    self.flush_pending_tcp_events();
                    self.run_retransmits().await;
                }
                _ = hb_tick.tick() => {
                    let ts_us = self.start_instant.elapsed().as_micros() as u64;
                    let _ = self.send_frame(&Frame::Heartbeat { ts_us }).await;
                }
            }
        }

        // Mark closed and wake any waiting stream opens/writes.
        self.closed.store(true, Ordering::Release);
        self.stats.write().await.established = false;
        self.pending_tcp_events.clear();
        for (_, pending) in self.pending_opens.drain() {
            let _ = pending.reply.send(Err(TunnelError::Closed));
        }
        for (_, mut st) in self.streams.drain() {
            st.reset();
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
        } else {
            self.pending_tcp_events.push_back(event);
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

    /// Emit a UDP datagram without starving `TcpOpen` events: always preserve
    /// `TCP_EVENT_RESERVE` slots inside `event_tx` for control/TCP stream opens.
    fn emit_udp_event(&mut self, channel_id: u16, data: Vec<u8>) {
        self.flush_pending_tcp_events();
        if !self.pending_tcp_events.is_empty() || self.event_tx.capacity() <= TCP_EVENT_RESERVE {
            return;
        }
        let _ = self
            .event_tx
            .try_send(IncomingStreamEvent::UdpData { channel_id, data });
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
        if self.transport.send(&sealed).await.is_ok() {
            let mut stats = self.stats.write().await;
            stats.tx_packets += 1;
            stats.tx_bytes += len;
            true
        } else {
            false
        }
    }

    async fn handle_packet(&mut self, pkt: Vec<u8>, src: Option<std::net::SocketAddr>) -> bool {
        // If our responder RESP was dropped on the wire, re-send it on exact INIT retry.
        if is_handshake_packet(&pkt) {
            if let Some((ref expected_init, ref cached_resp)) = self.cached_init_resp {
                if &pkt == expected_init {
                    let resp = cached_resp.clone();
                    if let Some(a) = src {
                        let _ = self.transport.send_to(&resp, a).await;
                    } else {
                        let _ = self.transport.send(&resp).await;
                    }
                }
            }
            return true;
        }

        if !is_data_packet(&pkt) {
            self.stats.write().await.decrypt_drops += 1;
            return true;
        }

        let pkt_len = pkt.len() as u64;
        let (_seq, plaintext) = match self.cipher.open(&pkt) {
            Ok(v) => v,
            Err(CryptoError::ReplayDetected) => {
                self.stats.write().await.replay_drops += 1;
                return true;
            }
            Err(_) => {
                self.stats.write().await.decrypt_drops += 1;
                return true;
            }
        };

        self.last_rx_at = Instant::now();
        {
            let mut stats = self.stats.write().await;
            stats.rx_packets += 1;
            stats.rx_bytes += pkt_len;
        }

        // Authenticated peer address migration.
        if let Some(addr) = src {
            if self.transport.peer_addr() != Some(addr) {
                self.transport.set_peer_addr(addr);
                self.stats.write().await.peer_migrations += 1;
                info!(peer = %addr, "Authenticated peer address migration");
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

    async fn handle_frame(&mut self, frame: Frame) -> bool {
        match frame {
            Frame::TcpOpen {
                stream_id,
                rule_idx,
            } => {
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
                let (app_tx, app_rx) = mpsc::channel(STREAM_RECV_CHANNEL_CAP);
                let st = StreamState::new(app_tx, self.config.send_window_bytes);
                self.streams.insert(stream_id, st);
                let stream = TunnelTcpStream {
                    stream_id,
                    rx: app_rx,
                    cmd_tx: self.cmd_tx.clone(),
                    closed: false,
                };
                let _ = self
                    .send_frame(&Frame::TcpOpenOk {
                        stream_id,
                        ok: true,
                    })
                    .await;
                self.emit_tcp_event(IncomingStreamEvent::TcpOpen {
                    stream_id,
                    rule_idx,
                    stream,
                });
            }
            Frame::TcpOpenOk { stream_id, ok } => {
                if let Some(pending) = self.pending_opens.remove(&stream_id) {
                    if ok {
                        let (app_tx, app_rx) = mpsc::channel(STREAM_RECV_CHANNEL_CAP);
                        self.streams.insert(
                            stream_id,
                            StreamState::new(app_tx, self.config.send_window_bytes),
                        );
                        let stream = TunnelTcpStream {
                            stream_id,
                            rx: app_rx,
                            cmd_tx: self.cmd_tx.clone(),
                            closed: false,
                        };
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
                let ack = if let Some(st) = self.streams.get_mut(&stream_id) {
                    st.flush_deliver_queue();
                    if seq == st.next_rx_seq {
                        st.deliver_queue.push_back(data);
                        st.next_rx_seq = st.next_rx_seq.wrapping_add(1);
                        while let Some(next_data) = st.reorder_buf.remove(&st.next_rx_seq) {
                            st.deliver_queue.push_back(next_data);
                            st.next_rx_seq = st.next_rx_seq.wrapping_add(1);
                        }
                        st.flush_deliver_queue();
                        st.try_finish_rx();
                    } else if seq > st.next_rx_seq
                        && st.reorder_buf.len() < MAX_REORDER_CHUNKS
                        && !st.reorder_buf.contains_key(&seq)
                    {
                        st.reorder_buf.insert(seq, data);
                    }
                    Some(Frame::TcpAck {
                        stream_id,
                        ack_seq: st.next_rx_seq,
                        window: st.advertised_window(self.config.send_window_bytes),
                    })
                } else {
                    None
                };
                if let Some(ack_frame) = ack {
                    let _ = self.send_frame(&ack_frame).await;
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
                    let mut stats = self.stats.write().await;
                    stats.rtt_ms = Some(sample_ms);
                    stats.current_rto_ms = Some(self.rtt.rto_ms);
                }
                self.flush_stream_tx(stream_id).await;
                self.gc_stream(stream_id);
            }
            Frame::TcpFin { stream_id, seq } => {
                let ack = if let Some(st) = self.streams.get_mut(&stream_id) {
                    if !st.fin_delivered {
                        st.fin_seq = Some(seq);
                        st.flush_deliver_queue();
                        st.try_finish_rx();
                    }
                    Some(Frame::TcpAck {
                        stream_id,
                        ack_seq: st.next_rx_seq,
                        window: st.advertised_window(self.config.send_window_bytes),
                    })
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
                let initial_k = (self.config.udp_fec_k >= 2).then_some(self.config.udp_fec_k);
                let (is_new, recovered) = {
                    let ch = self
                        .udp_fec_rx
                        .entry(channel_id)
                        .or_insert_with(|| UdpFecRxChannel::new(initial_k));
                    let is_new = ch.mark_delivered(seq);
                    let recovered = if is_new { ch.on_data(seq, &data) } else { None };
                    (is_new, recovered)
                };
                if is_new {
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
                        self.stats.write().await.udp_fec_recovered += 1;
                    }
                }
            }
            Frame::UdpFec {
                channel_id,
                group_id,
                k,
                parity,
            } => {
                if k >= 2 {
                    let recovered = {
                        let ch = self
                            .udp_fec_rx
                            .entry(channel_id)
                            .or_insert_with(|| UdpFecRxChannel::new(Some(k)));
                        ch.on_parity(group_id, k, parity)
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
                            self.stats.write().await.udp_fec_recovered += 1;
                        }
                    }
                }
            }
            Frame::Heartbeat { ts_us } => {
                let _ = self.send_frame(&Frame::HeartbeatAck { ts_us }).await;
            }
            Frame::HeartbeatAck { ts_us } => {
                let now_us = self.start_instant.elapsed().as_micros() as u64;
                let rtt_ms = now_us.saturating_sub(ts_us) as f64 / 1000.0;
                self.rtt.update(rtt_ms);
                let mut stats = self.stats.write().await;
                stats.rtt_ms = Some(rtt_ms);
                stats.current_rto_ms = Some(self.rtt.rto_ms);
            }
            Frame::Close => {
                return false;
            }
        }
        true
    }

    async fn flush_stream_tx(&mut self, stream_id: u32) {
        let mut to_send = Vec::new();
        if let Some(st) = self.streams.get_mut(&stream_id) {
            let max_flight = st.peer_window.max(MAX_STREAM_CHUNK);
            while let Some((chunk, queued_tx)) = st.pending_writes.pop_front() {
                if st.in_flight_bytes + chunk.len() > max_flight && st.in_flight_bytes > 0 {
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
                        sent_at: Instant::now(),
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
                        sent_at: Instant::now(),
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

        for (&stream_id, pending) in &mut self.pending_opens {
            let effective_rto = self.rtt.rto_for_retry(pending.retransmit_count);
            if now.duration_since(pending.sent_at) >= effective_rto {
                pending.sent_at = now;
                pending.retransmit_count = pending.retransmit_count.saturating_add(1);
                resend_frames.push(Frame::TcpOpen {
                    stream_id,
                    rule_idx: pending.rule_idx,
                });
            }
        }

        for (&stream_id, st) in &mut self.streams {
            st.flush_deliver_queue();
            st.try_finish_rx();
            for (&seq, item) in &mut st.unacked {
                let effective_rto = self.rtt.rto_for_retry(item.retransmit_count);
                if now.duration_since(item.sent_at) >= effective_rto {
                    item.sent_at = now;
                    item.retransmitted = true;
                    item.retransmit_count = item.retransmit_count.saturating_add(1);
                    match &item.payload {
                        UnackedPayload::Data(d) => resend_frames.push(Frame::TcpData {
                            stream_id,
                            seq,
                            data: d.clone(),
                        }),
                        UnackedPayload::Fin => resend_frames.push(Frame::TcpFin { stream_id, seq }),
                    }
                }
            }
        }

        if !resend_frames.is_empty() {
            let count = resend_frames.len() as u64;
            for frame in resend_frames {
                let _ = self.send_frame(&frame).await;
            }
            self.stats.write().await.retransmits += count;
        }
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
    use crate::transport::{in_memory_pair, FaultConfig};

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
}
