//! Async Tokio UDP hole-punching engine ported from `p2p-repro/punch/engine.py`.
//!
//! Zero global mutable singletons (FFI-friendly). No TURN/relay/WebSocket relay code.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};
use std::io::{self, ErrorKind};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;
use tokio::task::JoinHandle;
use tracing::{debug, trace};

use crate::constants::{
    role_to_ice_role, FIREWALL_DELAY_MS, FIREWALL_TARGETS, FIREWALL_TIMEOUT_MS,
    MODE2_FALLBACK_RETRY_MS, MODE3_FALLBACK_RETRY_MS, NAT_LINEAR_SYMMETRIC, NAT_RANDOM_SYMMETRIC,
    REQUEST_MAGIC, RESEND_MS, RESPONSE_MAGIC, RETRY_LONG_MS, RETRY_SHORT_MS, ROLE_CONTROLLER,
    ROUND_PERIOD_MS, START_DELAY_MS,
};
use crate::firewall::{run_firewall_probe, FirewallResult};
use crate::magic::{is_request, is_response};
use crate::modes::{
    apply_non_fidelity_mode789_role_tuning, apply_non_fidelity_tuning,
    build_mode9_responder_targets_with_step, build_mode_plan, extract_distinct_port_blocks,
    is_fast_direct_plan, port_block_center, select_mode, select_mode9_initiator_targets, ModePlan,
    PlanOptions, PortRng, StdPortRng, FAST_PROBE_EARLY_MS, FAST_PROBE_STEADY_MS,
    NON_FIDELITY_MODE9_INITIATOR_CLUSTER_RADIUS, NON_FIDELITY_MODE9_MAX_INITIATOR_TARGETS,
    NON_FIDELITY_MODE9_MAX_PORT_BLOCKS, NON_FIDELITY_MODE9_RESPONDER_CLUSTER_PORTS,
    NON_FIDELITY_MODE9_RESPONDER_SOCKETS,
};
use crate::nat::classify_candidates;

const SOCKET_BUF_BYTES: usize = 4 * 1024 * 1024; // 4 MiB best-effort SO_SNDBUF / SO_RCVBUF
const MAX_ESTABLISHED_PAIRS: usize = 16;
const MAX_DRAIN_PER_SOCKET: usize = 256;
const MAX_POLL_SLEEP: Duration = Duration::from_millis(2);
const PACE_BATCH_SIZE: usize = 8;
const PACE_INTERVAL_MS: u64 = 10;
const MAX_PACE_CATCHUP_BATCHES: usize = 2;
const MODE5_ROTATE_INTERVAL_MS: u64 = 2_000;
const ROTATE_CANDIDATE_GRACE_MS: u64 = 400;
const MODE5_PREPROBE_OFFSETS_MS: [u64; 3] = [0, 60, 120];
const MODE5_PREPROBE_MAX_TARGETS: usize = 2;
const MAX_MODE4_SPRAY_SOCKETS: usize = 2;
const MODE4_PER_SOCKET_RANDOM_PORTS: usize = 600;
const MAX_MODE5_PUBLIC_TARGETS: usize = 2;

/// A live established UDP socket paired with the remote peer address.
pub type EstablishedPair = (Arc<UdpSocket>, SocketAddr);

/// Runtime packet and lifecycle counters.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PunchStats {
    pub sent_requests: u64,
    pub sent_responses: u64,
    pub received_requests: u64,
    pub received_responses: u64,
    pub epoch: i32,
    pub established: bool,
    pub stopped_reason: Option<String>,
}

/// Snapshot returned when `PunchEngine::run` finishes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PunchResult {
    pub established: bool,
    pub peer_addr: Option<SocketAddr>,
    pub reason: String,
    pub stats: PunchStats,
    pub elapsed_s: f64,
    pub epoch: i32,
    pub mode: Option<i32>,
    pub local_nat: Option<i32>,
    pub remote_nat: Option<i32>,
    pub port_step: i32,
    pub learned_remote_candidates: Vec<SocketAddr>,
    pub learned_predicted_addresses: Vec<SocketAddr>,
}

/// Configuration for `PunchEngine`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PunchConfig {
    pub role: String,
    pub local_candidates: Vec<SocketAddr>,
    pub remote_candidates: Vec<SocketAddr>,
    pub advertised_candidates: Option<Vec<SocketAddr>>,
    pub local_nat: Option<i32>,
    pub remote_nat: Option<i32>,
    pub port_step: i32,
    pub mode_override: Option<i32>,
    pub single_nat_gate: bool,
    pub firewall_check: bool,
    pub time_scale: f64,
    pub startup_delay_ms: u64,
    pub fidelity: bool,
    pub finish_interval_ms: u64,
    pub establish_on_request: bool,
    pub stop_on_established: bool,
    pub keep_established_sockets: bool,
    pub punch_all_candidates: bool,
    pub learn_candidates: bool,
    pub learn_predict_count: usize,
    pub predict_count: Option<usize>,
    pub predict_window: usize,
    pub dense_large_step_window: usize,
    pub extra_sockets: Option<usize>,
    pub target_all_remote_candidates: bool,
    pub max_learned_candidates: usize,
    pub max_learned_sockets: usize,
    pub seed: Option<u64>,
}

impl Default for PunchConfig {
    fn default() -> Self {
        Self {
            role: "controller".to_string(),
            local_candidates: Vec::new(),
            remote_candidates: Vec::new(),
            advertised_candidates: None,
            local_nat: None,
            remote_nat: None,
            port_step: 0,
            mode_override: None,
            single_nat_gate: false,
            firewall_check: false,
            time_scale: 1.0,
            startup_delay_ms: START_DELAY_MS,
            fidelity: false,
            finish_interval_ms: RESEND_MS,
            establish_on_request: true,
            stop_on_established: true,
            keep_established_sockets: false,
            punch_all_candidates: false,
            learn_candidates: false,
            learn_predict_count: 3,
            predict_count: None,
            predict_window: 0,
            dense_large_step_window: 0,
            extra_sockets: None,
            target_all_remote_candidates: false,
            max_learned_candidates: 256,
            max_learned_sockets: 32,
            seed: None,
        }
    }
}

#[derive(Debug)]
enum FidKind {
    Round {
        round_index: usize,
        epoch: i32,
    },
    Handler {
        plan: Box<ModePlan>,
        epoch: i32,
        round_index: usize,
    },
    Retry {
        mode: i32,
        epoch: i32,
        round_index: usize,
        retry_ms: u64,
    },
    Fallback {
        from_mode: i32,
        to_mode: i32,
        epoch: i32,
        round_index: usize,
    },
    Epoch {
        epoch: i32,
        round_index: usize,
    },
    Firewall {
        epoch: i32,
    },
    Finish {
        epoch: i32,
    },
}

struct FidTask {
    due: Instant,
    priority: u8,
    seq: u64,
    kind: FidKind,
}

impl PartialEq for FidTask {
    fn eq(&self, other: &Self) -> bool {
        self.due == other.due && self.priority == other.priority && self.seq == other.seq
    }
}
impl Eq for FidTask {}
impl PartialOrd for FidTask {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for FidTask {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.due
            .cmp(&other.due)
            .then_with(|| self.priority.cmp(&other.priority))
            .then_with(|| self.seq.cmp(&other.seq))
    }
}

/// Async direct UDP hole-punching engine.
pub struct PunchEngine {
    config: PunchConfig,
    ice_role: i32,
    rng: StdPortRng,
    stats: PunchStats,
    epoch: i32,
    local_nat: Option<i32>,
    remote_nat: Option<i32>,
    port_step: i32,
    mode: Option<i32>,
    plan: Option<ModePlan>,
    established: bool,
    peer_addr: Option<SocketAddr>,
    local_ip: IpAddr,

    started: bool,
    stopped: bool,
    pending_stop: Option<String>,
    start_time: Option<Instant>,
    end_time: Option<Instant>,

    prebound_sockets: HashMap<u16, Arc<UdpSocket>>,
    candidate_sockets: Vec<Arc<UdpSocket>>,
    extras: Vec<Arc<UdpSocket>>,
    learned_sockets: Vec<Arc<UdpSocket>>,
    sockets: Vec<Arc<UdpSocket>>,
    primary: Option<Arc<UdpSocket>>,
    established_pairs: Vec<EstablishedPair>,
    kept_sockets: Vec<Arc<UdpSocket>>,

    pub learned_remote_candidates: Vec<SocketAddr>,
    pub learned_predicted_addresses: Vec<SocketAddr>,

    next_send_at: Option<Instant>,
    first_send_at: Option<Instant>,
    fallback_at: Option<Instant>,
    next_fw_at: Option<Instant>,
    next_pace_at: Option<Instant>,
    next_rotate_at: Option<Instant>,
    last_candidate_pair_at: Option<Instant>,
    pending_extra_sockets: Option<usize>,
    mode9_responder_initial_sent: bool,
    mode5_preprobe_times: VecDeque<Instant>,
    pace_queue: VecDeque<(Arc<UdpSocket>, SocketAddr)>,
    fw_handle: Option<JoinHandle<FirewallResult>>,

    // fidelity scheduler state
    fid_tasks: BinaryHeap<Reverse<FidTask>>,
    fid_seq: u64,
    fid_a18_ms: u64,
    fid_a_backup: Vec<SocketAddr>,
    fid_a_queue: VecDeque<SocketAddr>,
    fid_b_backup: Vec<(SocketAddr, Arc<UdpSocket>)>,
    fid_b_queue: VecDeque<(SocketAddr, Arc<UdpSocket>)>,
    fid_reload_at: Option<Instant>,
    fid_fw_pending_epoch: Option<i32>,
}

impl PunchEngine {
    /// Creates a new `PunchEngine` from `config`. Zero global state is touched.
    pub fn new(config: PunchConfig) -> Self {
        let ice_role = role_to_ice_role(&config.role);
        let rng = match config.seed {
            Some(seed) => StdPortRng::from_seed(seed),
            None => StdPortRng::from_entropy(),
        };
        let local_ip = config
            .local_candidates
            .first()
            .map(|a| a.ip())
            .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));

        Self {
            config,
            ice_role,
            rng,
            stats: PunchStats::default(),
            epoch: 0,
            local_nat: None,
            remote_nat: None,
            port_step: 0,
            mode: None,
            plan: None,
            established: false,
            peer_addr: None,
            local_ip,
            started: false,
            stopped: false,
            pending_stop: None,
            start_time: None,
            end_time: None,
            prebound_sockets: HashMap::new(),
            candidate_sockets: Vec::new(),
            extras: Vec::new(),
            learned_sockets: Vec::new(),
            sockets: Vec::new(),
            primary: None,
            established_pairs: Vec::new(),
            kept_sockets: Vec::new(),
            learned_remote_candidates: Vec::new(),
            learned_predicted_addresses: Vec::new(),
            next_send_at: None,
            first_send_at: None,
            fallback_at: None,
            next_fw_at: None,
            next_pace_at: None,
            next_rotate_at: None,
            last_candidate_pair_at: None,
            pending_extra_sockets: None,
            mode9_responder_initial_sent: false,
            mode5_preprobe_times: VecDeque::new(),
            pace_queue: VecDeque::new(),
            fw_handle: None,
            fid_tasks: BinaryHeap::new(),
            fid_seq: 0,
            fid_a18_ms: RETRY_SHORT_MS,
            fid_a_backup: Vec::new(),
            fid_a_queue: VecDeque::new(),
            fid_b_backup: Vec::new(),
            fid_b_queue: VecDeque::new(),
            fid_reload_at: None,
            fid_fw_pending_epoch: None,
        }
    }

    /// Supplies pre-bound sockets (matched to `local_candidates` by bound port).
    pub fn with_prebound_sockets(mut self, sockets: Vec<Arc<UdpSocket>>) -> Self {
        for sock in sockets {
            if let Ok(addr) = sock.local_addr() {
                self.prebound_sockets.insert(addr.port(), sock);
            }
        }
        self
    }

    /// Binds a non-blocking tokio `UdpSocket` with best-effort 4 MiB send/recv buffers.
    pub async fn bind_direct_socket(bind_addr: SocketAddr) -> Result<Arc<UdpSocket>, io::Error> {
        let domain = Domain::for_address(bind_addr);
        let socket = Socket::new(domain, Type::DGRAM, Some(Protocol::UDP))?;
        // Best-effort buffer sizing; ignore OS caps.
        let _ = socket.set_send_buffer_size(SOCKET_BUF_BYTES);
        let _ = socket.set_recv_buffer_size(SOCKET_BUF_BYTES);
        socket.set_nonblocking(true)?;
        socket.bind(&bind_addr.into())?;
        let std_sock: std::net::UdpSocket = socket.into();
        let tokio_sock = UdpSocket::from_std(std_sock)?;
        Ok(Arc::new(tokio_sock))
    }

    /// Predicts linear subsequent ports from `remote` (skipping port 0, deduplicated, ordered).
    pub fn predict_punch_address(
        &self,
        remote: SocketAddr,
        count: usize,
        step: Option<i32>,
    ) -> Vec<SocketAddr> {
        if count == 0 {
            return Vec::new();
        }
        let eff_step = step.unwrap_or(if self.port_step != 0 {
            self.port_step
        } else {
            1
        });
        let ip = remote.ip();
        let base_port = remote.port() as i64;
        let mut out = Vec::with_capacity(count);
        let mut seen = HashSet::with_capacity(count);
        for i in 1..=(count as i64) {
            let p = ((base_port + i * (eff_step as i64)) & 0xFFFF) as u16;
            if p != 0 && seen.insert(p) {
                out.push(SocketAddr::new(ip, p));
            }
        }
        out
    }

    /// Transfers ownership of established live sockets to the caller (when `keep_established_sockets` is true).
    pub fn detach_established_sockets(&mut self) -> Vec<EstablishedPair> {
        self.kept_sockets.clear();
        std::mem::take(&mut self.established_pairs)
    }

    /// Runs the hole-punching engine until established (if `stop_on_established`), firewall stop, or timeout.
    pub async fn run(&mut self, duration: Duration) -> Result<PunchResult, io::Error> {
        if !self.config.time_scale.is_finite() || self.config.time_scale <= 0.0 {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "time_scale must be positive and finite",
            ));
        }

        if !self.started {
            self.start().await?;
        }
        if self.stopped {
            return Ok(self.snapshot());
        }

        let deadline = Instant::now() + duration;
        let mut recv_buf = vec![0u8; 2048];

        while !self.stopped {
            let now = Instant::now();
            if now >= deadline {
                break;
            }

            self.run_due_timers(now).await;
            if self.stopped {
                break;
            }
            self.poll_firewall(now);
            if self.stopped {
                break;
            }

            // Drain all currently readable packets across every socket.
            let sockets_snapshot = self.sockets.clone();
            let mut got_any = false;
            for sock in sockets_snapshot {
                if self.stopped {
                    break;
                }
                for _ in 0..MAX_DRAIN_PER_SOCKET {
                    if self.stopped {
                        break;
                    }
                    match sock.try_recv_from(&mut recv_buf) {
                        Ok((n, peer)) => {
                            got_any = true;
                            self.handle_packet(&sock, &recv_buf[..n], peer).await;
                        }
                        Err(ref e) if e.kind() == ErrorKind::WouldBlock => break,
                        Err(ref e)
                            if e.kind() == ErrorKind::ConnectionReset
                                || e.kind() == ErrorKind::ConnectionAborted =>
                        {
                            break;
                        }
                        Err(e) => {
                            trace!(error = %e, "udp recv error");
                            break;
                        }
                    }
                }
            }

            if let Some(reason) = self.pending_stop.take() {
                if !self.stopped {
                    self.shutdown(&reason, Instant::now());
                    break;
                }
            }

            let after = Instant::now();
            if !self.stopped {
                self.run_due_timers(after).await;
            }
            if !self.stopped {
                self.poll_firewall(after);
            }
            if self.stopped {
                break;
            }
            if after >= deadline {
                break;
            }

            if !got_any {
                let next_due = self.next_timer_deadline(deadline);
                let wait = next_due
                    .saturating_duration_since(after)
                    .min(MAX_POLL_SLEEP);
                if wait > Duration::ZERO {
                    tokio::time::sleep(wait).await;
                } else {
                    tokio::task::yield_now().await;
                }
            }
        }

        if !self.stopped {
            self.shutdown("timeout", Instant::now());
        }
        Ok(self.snapshot())
    }

    async fn start(&mut self) -> Result<(), io::Error> {
        self.start_time = Some(Instant::now());
        self.started = true;

        let advertised = self
            .config
            .advertised_candidates
            .as_deref()
            .unwrap_or(&self.config.local_candidates);
        let advertised_ports: Vec<i32> = advertised.iter().map(|a| a.port() as i32).collect();
        let remote_ports: Vec<i32> = self
            .config
            .remote_candidates
            .iter()
            .map(|a| a.port() as i32)
            .collect();

        let (auto_local_nat, local_step) =
            classify_candidates(&advertised_ports, self.config.single_nat_gate);
        let (auto_remote_nat, remote_step) =
            classify_candidates(&remote_ports, self.config.single_nat_gate);

        let local_nat = self.config.local_nat.unwrap_or(auto_local_nat);
        let remote_nat = self.config.remote_nat.unwrap_or(auto_remote_nat);
        self.local_nat = Some(local_nat);
        self.remote_nat = Some(remote_nat);

        self.port_step = if self.config.port_step != 0 {
            self.config.port_step
        } else if remote_nat == NAT_LINEAR_SYMMETRIC && remote_step != 0 {
            remote_step
        } else if local_nat == NAT_LINEAR_SYMMETRIC && local_step != 0 {
            local_step
        } else {
            0
        };

        let mode = self
            .config
            .mode_override
            .unwrap_or_else(|| select_mode(local_nat, remote_nat));
        self.mode = Some(mode);

        self.open_sockets().await?;
        self.stats.epoch = self.epoch;

        let now = Instant::now();
        debug!(
            role = %self.config.role,
            mode,
            local_nat,
            remote_nat,
            port_step = self.port_step,
            fidelity = self.config.fidelity,
            sockets = self.sockets.len(),
            "punch engine started"
        );

        if self.config.fidelity {
            self.fid_a18_ms = RETRY_SHORT_MS;
            let delay = self.scaled_ms(self.config.startup_delay_ms);
            self.fid_schedule(
                now + delay,
                1,
                FidKind::Round {
                    round_index: 0,
                    epoch: self.epoch,
                },
            );
            self.run_due_timers(now).await;
            return Ok(());
        }

        let plan = self.build_plan(mode, self.epoch, false);
        let startup_delay = self.config.startup_delay_ms;
        self.activate_plan(plan, now, startup_delay).await;
        if self.config.firewall_check {
            self.next_fw_at = Some(now + self.scaled_ms(startup_delay + FIREWALL_DELAY_MS));
        }
        Ok(())
    }

    async fn open_sockets(&mut self) -> Result<(), io::Error> {
        let mut candidates: Vec<SocketAddr> = Vec::new();
        let mut seen = HashSet::new();
        for &addr in &self.config.local_candidates {
            if seen.insert(addr) {
                candidates.push(addr);
            }
        }
        if candidates.is_empty() {
            let fallback_ip = self.local_ip;
            candidates.push(SocketAddr::new(fallback_ip, 0));
        }
        candidates.sort_by_key(|a| a.port());
        self.local_ip = candidates[0].ip();

        let mut consumed = HashSet::new();
        for (idx, addr) in candidates.into_iter().enumerate() {
            let port_key = addr.port();
            if let Some(pre) = self.prebound_sockets.remove(&port_key) {
                if !consumed.contains(&port_key) {
                    if let Ok(actual) = pre.local_addr() {
                        if actual.port() == port_key {
                            consumed.insert(port_key);
                            self.candidate_sockets.push(pre);
                            continue;
                        }
                    }
                }
            }
            match Self::bind_direct_socket(addr).await {
                Ok(sock) => {
                    self.candidate_sockets.push(sock);
                }
                Err(e) => {
                    if idx == 0 {
                        return Err(e);
                    }
                    debug!(%addr, error = %e, "candidate bind failed");
                }
            }
        }

        if self.candidate_sockets.is_empty() {
            return Err(io::Error::new(
                ErrorKind::AddrNotAvailable,
                "failed to bind any local candidate socket",
            ));
        }
        self.prebound_sockets.clear();
        self.primary = Some(Arc::clone(&self.candidate_sockets[0]));
        self.rebuild_socket_list();
        Ok(())
    }

    async fn ensure_extra_sockets(&mut self, count: usize, force: bool) {
        const EXTRA_SOCKET_YIELD_BATCH: usize = 8;

        if count == self.extras.len() && !force {
            return;
        }
        self.extras.clear();
        if !self.stopped && self.primary.is_some() {
            let bind_ip = self.local_ip;
            let bind_addr = match bind_ip {
                IpAddr::V4(_) => SocketAddr::new(bind_ip, 0),
                IpAddr::V6(_) => SocketAddr::new(bind_ip, 0),
            };
            for i in 0..count {
                match Self::bind_direct_socket(bind_addr).await {
                    Ok(sock) => self.extras.push(sock),
                    Err(e) => {
                        debug!(error = %e, bound = self.extras.len(), wanted = count, "extra socket bind failed");
                        break;
                    }
                }
                if !self.config.fidelity && (i + 1) % EXTRA_SOCKET_YIELD_BATCH == 0 {
                    tokio::task::yield_now().await;
                }
            }
        }
        self.rebuild_socket_list();
    }

    fn rebuild_socket_list(&mut self) {
        self.sockets.clear();
        self.sockets.extend(self.candidate_sockets.iter().cloned());
        self.sockets.extend(self.extras.iter().cloned());
        self.sockets.extend(self.learned_sockets.iter().cloned());
    }

    fn scaled_ms(&self, ms: u64) -> Duration {
        let secs = (ms as f64 / 1000.0) * self.config.time_scale;
        if secs <= 0.0 || !secs.is_finite() {
            Duration::ZERO
        } else {
            Duration::from_secs_f64(secs)
        }
    }

    fn remote_candidates_tuples(&self) -> Vec<(String, i32)> {
        self.config
            .remote_candidates
            .iter()
            .map(|a| (a.ip().to_string(), a.port() as i32))
            .collect()
    }

    fn parse_plan_targets(plan: &ModePlan) -> Vec<SocketAddr> {
        let mut out = Vec::with_capacity(plan.targets.len());
        for (ip, port) in &plan.targets {
            if *port == 0 {
                continue;
            }
            if let Ok(parsed) = ip.parse::<IpAddr>() {
                out.push(SocketAddr::new(parsed, *port));
            }
        }
        out
    }

    fn merge_target_all_remote(&self, plan: &mut ModePlan) {
        if !self.config.fidelity && plan.mode == 5 && plan.socket_count >= 50 {
            let mut seen = HashSet::new();
            let mut capped = Vec::with_capacity(MAX_MODE5_PUBLIC_TARGETS);
            let preferred: Vec<&SocketAddr> = self
                .config
                .remote_candidates
                .iter()
                .filter(|a| a.port() != 0 && a.is_ipv4() && is_preferred_spray_candidate(a))
                .collect();
            let source: Vec<&SocketAddr> = if !preferred.is_empty() {
                preferred
            } else {
                self.config
                    .remote_candidates
                    .iter()
                    .filter(|a| a.port() != 0)
                    .collect()
            };
            for addr in source {
                let key = (addr.ip().to_string(), addr.port());
                if seen.insert(key.clone()) {
                    capped.push(key);
                    if capped.len() >= MAX_MODE5_PUBLIC_TARGETS {
                        break;
                    }
                }
            }
            if !capped.is_empty() {
                plan.targets = capped;
            } else {
                plan.targets.truncate(MAX_MODE5_PUBLIC_TARGETS);
            }
            return;
        }
        if !self.config.fidelity && matches!(plan.mode, 6 | 7 | 8 | 9) && plan.socket_count >= 50 {
            let remote_u16: Vec<(String, u16)> = self
                .config
                .remote_candidates
                .iter()
                .map(|a| (a.ip().to_string(), a.port()))
                .collect();
            let capped = select_mode9_initiator_targets(&remote_u16);
            if !capped.is_empty() {
                plan.targets = capped;
            } else {
                plan.targets
                    .truncate(NON_FIDELITY_MODE9_MAX_INITIATOR_TARGETS);
            }
            return;
        }
        if !self.config.target_all_remote_candidates {
            return;
        }
        let mut seen: HashSet<(String, u16)> = plan.targets.iter().cloned().collect();
        for addr in &self.config.remote_candidates {
            if addr.port() == 0 {
                continue;
            }
            let key = (addr.ip().to_string(), addr.port());
            if seen.insert(key.clone()) {
                plan.targets.push(key);
            }
        }
    }

    fn merge_dense_large_step_targets(&self, plan: &mut ModePlan) {
        let window = self.config.dense_large_step_window;
        if window == 0 || plan.socket_count > 0 {
            return;
        }
        // Non-fidelity Mode 6/7/8/9 responder already incorporates its tiered clustered window
        // inside its 352-target budget via `build_mode9_responder_targets_with_step`.
        if !self.config.fidelity && matches!(plan.mode, 6 | 7 | 8 | 9) {
            return;
        }
        let remote_is_symmetric = matches!(
            self.remote_nat,
            Some(NAT_LINEAR_SYMMETRIC) | Some(NAT_RANDOM_SYMMETRIC)
        );
        if !remote_is_symmetric {
            return;
        }
        let max_remote = self
            .config
            .remote_candidates
            .iter()
            .filter(|a| a.port() != 0 && is_preferred_spray_candidate(a))
            .max_by_key(|a| a.port())
            .or_else(|| {
                self.config
                    .remote_candidates
                    .iter()
                    .filter(|a| a.port() != 0)
                    .max_by_key(|a| a.port())
            });
        let Some(max_remote) = max_remote else {
            return;
        };
        let ip = max_remote.ip().to_string();
        let base = max_remote.port();
        let back = (window / 2).min(64);
        let mut seen: HashSet<(String, u16)> = plan.targets.iter().cloned().collect();

        let down_start = base.saturating_sub(back.min(u16::MAX as usize) as u16);
        for port in down_start..base {
            if port == 0 {
                continue;
            }
            let key = (ip.clone(), port);
            if seen.insert(key.clone()) {
                plan.targets.push(key);
            }
        }

        let up_end = base.saturating_add(window.min(u16::MAX as usize) as u16);
        for port in base.saturating_add(1)..=up_end {
            if port == 0 || port == base {
                continue;
            }
            let key = (ip.clone(), port);
            if seen.insert(key.clone()) {
                plan.targets.push(key);
            }
        }
    }

    fn build_plan(&mut self, mode: i32, epoch: i32, for_fidelity: bool) -> ModePlan {
        let local_ip = self.local_ip.to_string();
        let remote = self.remote_candidates_tuples();
        let local_nat = self.local_nat.unwrap_or(0);
        let remote_nat = self.remote_nat.unwrap_or(0);
        let opts = PlanOptions {
            ice_role: Some(self.ice_role),
            port_step: self.port_step,
            predict_count: self.config.predict_count,
            predict_window: self.config.predict_window,
            extra_sockets: self.config.extra_sockets,
        };
        let mut plan = if for_fidelity && matches!(mode, 2 | 3 | 6) {
            let mut tmp_rng = StdPortRng::from_seed(0);
            let mut p = build_mode_plan(
                mode,
                &local_ip,
                &remote,
                local_nat,
                remote_nat,
                epoch,
                &mut tmp_rng,
                &opts,
            );
            p.fallback = None;
            p
        } else {
            build_mode_plan(
                mode,
                &local_ip,
                &remote,
                local_nat,
                remote_nat,
                epoch,
                &mut self.rng,
                &opts,
            )
        };
        self.merge_target_all_remote(&mut plan);
        self.merge_dense_large_step_targets(&mut plan);
        if !self.config.fidelity && !for_fidelity {
            let remote_u16: Vec<(String, u16)> = self
                .config
                .remote_candidates
                .iter()
                .map(|a| (a.ip().to_string(), a.port()))
                .collect();
            apply_non_fidelity_tuning(&mut plan, &remote_u16);
            apply_non_fidelity_mode789_role_tuning(
                &mut plan,
                &remote_u16,
                self.ice_role,
                &mut self.rng,
            );
            if matches!(plan.mode, 6 | 7 | 8 | 9)
                && self.ice_role != ROLE_CONTROLLER
                && self.config.dense_large_step_window > 0
            {
                let (targets, random_ports) = build_mode9_responder_targets_with_step(
                    &remote_u16,
                    self.config.dense_large_step_window,
                    plan.mode,
                    plan.port_step,
                    &mut self.rng,
                );
                plan.targets = targets;
                plan.random_ports = random_ports;
            }
            // Honor an explicit caller socket cap (used by deterministic NAT
            // simulators and resource-constrained hosts) while leaving the
            // production default at NON_FIDELITY_MODE9_INITIATOR_SOCKETS.
            if matches!(plan.mode, 6 | 7 | 8 | 9) {
                if let Some(cap) = self.config.extra_sockets {
                    plan.socket_count = plan.socket_count.min(cap);
                }
            }
            self.merge_target_all_remote(&mut plan);
            self.merge_dense_large_step_targets(&mut plan);
        }
        plan
    }

    fn ordered_senders(&self) -> Vec<Arc<UdpSocket>> {
        let mut out = Vec::new();
        if self.config.punch_all_candidates {
            out.extend(self.candidate_sockets.iter().rev().cloned());
        } else if let Some(ref primary) = self.primary {
            out.push(Arc::clone(primary));
        }
        out.extend(self.extras.iter().cloned());
        out.extend(self.learned_sockets.iter().cloned());
        out
    }

    fn fid_extra_pool(&self) -> Vec<Arc<UdpSocket>> {
        let mut out = Vec::new();
        if self.config.punch_all_candidates {
            let primary_ptr = self.primary.as_ref().map(Arc::as_ptr);
            let many = self.candidate_sockets.len() > 1;
            for sock in self.candidate_sockets.iter().rev() {
                if many && Some(Arc::as_ptr(sock)) == primary_ptr {
                    continue;
                }
                out.push(Arc::clone(sock));
            }
        }
        out.extend(self.extras.iter().cloned());
        out.extend(self.learned_sockets.iter().cloned());
        out
    }

    async fn activate_plan(&mut self, plan: ModePlan, now: Instant, extra_delay_ms: u64) {
        let mode = plan.mode;
        let socket_count = plan.socket_count;
        let rotate_ms = plan.rotate_ms;
        let delay_ms = plan.sleep_before_ms;
        let has_fallback = plan.fallback.is_some();
        let fallback_after_ms = plan.fallback_after_ms.unwrap_or(0);
        let has_targets = !plan.targets.is_empty();

        self.plan = Some(plan);
        self.fallback_at = None;
        self.next_send_at = None;
        self.first_send_at = None;
        self.next_pace_at = None;
        self.next_rotate_at = None;
        self.last_candidate_pair_at = None;
        self.pending_extra_sockets = None;
        self.mode9_responder_initial_sent = false;
        self.mode5_preprobe_times.clear();
        self.pace_queue.clear();

        let defer_mode5_spray = !self.config.fidelity && mode == 5 && delay_ms > 0;
        if defer_mode5_spray {
            self.ensure_extra_sockets(0, false).await;
            if socket_count > 0 {
                self.pending_extra_sockets = Some(socket_count);
            }
            if has_targets {
                for &offset_ms in &MODE5_PREPROBE_OFFSETS_MS {
                    if offset_ms < delay_ms {
                        self.mode5_preprobe_times.push_back(
                            now + self.scaled_ms(extra_delay_ms.saturating_add(offset_ms)),
                        );
                    }
                }
            }
        } else {
            self.ensure_extra_sockets(socket_count, false).await;
        }

        let total_lead = extra_delay_ms.saturating_add(delay_ms);
        let is_unified_sym = matches!(mode, 6 | 7 | 8 | 9);
        let effective_rotate_ms = if is_unified_sym && rotate_ms > 0 {
            rotate_ms
        } else {
            MODE5_ROTATE_INTERVAL_MS
        };
        if !self.config.fidelity
            && !self.established
            && (mode == 5 || is_unified_sym)
            && socket_count > 0
            && (!is_unified_sym || rotate_ms > 0)
        {
            self.next_rotate_at =
                Some(now + self.scaled_ms(total_lead.saturating_add(effective_rotate_ms)));
        }
        if has_fallback {
            self.fallback_at =
                Some(now + self.scaled_ms(total_lead.saturating_add(fallback_after_ms)));
        }
        if has_targets {
            if total_lead > 0 {
                self.next_send_at = Some(now + self.scaled_ms(total_lead));
            } else {
                self.do_send().await;
                self.schedule_next_send(now);
            }
        }
    }

    fn schedule_next_send(&mut self, now: Instant) {
        if self.stopped {
            self.next_send_at = None;
            return;
        }
        if let Some(ref plan) = self.plan {
            if !plan.targets.is_empty() {
                let repost_ms = if !self.config.fidelity && is_fast_direct_plan(plan) {
                    let first = *self.first_send_at.get_or_insert(now);
                    let elapsed = now.saturating_duration_since(first);
                    let early_window = self.scaled_ms(2_000);
                    if elapsed < early_window {
                        plan.repost_ms.min(FAST_PROBE_EARLY_MS)
                    } else {
                        FAST_PROBE_STEADY_MS
                    }
                } else {
                    plan.repost_ms
                };
                let interval = self.scaled_ms(repost_ms).max(Duration::from_nanos(1));
                self.next_send_at = Some(now + interval);
                return;
            }
        }
        self.next_send_at = None;
    }

    async fn do_send(&mut self) -> u64 {
        if self.stopped {
            return 0;
        }
        // Non-fidelity Mode 6/7/8/9 responder: preserve the initial tiered target list at t=0,
        // then regenerate fresh Tier 3 random target ports on each subsequent resend cycle
        // while keeping Tier 1 (observed STUN / small-step linear) and Tier 2 (centered cluster) intact.
        if !self.config.fidelity && self.ice_role != ROLE_CONTROLLER {
            let mode_and_step = self.plan.as_ref().and_then(|p| {
                if matches!(p.mode, 6 | 7 | 8 | 9) && p.rotate_ms == 0 {
                    Some((p.mode, p.port_step))
                } else {
                    None
                }
            });
            if let Some((plan_mode, plan_port_step)) = mode_and_step {
                if !self.mode9_responder_initial_sent {
                    self.mode9_responder_initial_sent = true;
                } else {
                    let remote_u16: Vec<(String, u16)> = self
                        .config
                        .remote_candidates
                        .iter()
                        .map(|a| (a.ip().to_string(), a.port()))
                        .collect();
                    let (fresh_targets, fresh_random_ports) =
                        build_mode9_responder_targets_with_step(
                            &remote_u16,
                            self.config.dense_large_step_window,
                            plan_mode,
                            plan_port_step,
                            &mut self.rng,
                        );
                    if !fresh_targets.is_empty() {
                        if let Some(ref mut plan) = self.plan {
                            plan.targets = fresh_targets;
                            plan.random_ports = fresh_random_ports;
                        }
                    }
                }
            }
        }
        let (targets, plan_socket_count, plan_mode, plan_remote_ips, is_fast) =
            match self.plan.as_ref() {
                Some(plan) if !plan.targets.is_empty() => (
                    Self::parse_plan_targets(plan),
                    plan.socket_count,
                    plan.mode,
                    plan.remote_ips.clone(),
                    is_fast_direct_plan(plan),
                ),
                _ => return 0,
            };
        if targets.is_empty() {
            return 0;
        }
        let senders = self.ordered_senders();
        if senders.is_empty() {
            return 0;
        }

        // Non-fidelity Mode 4: independent disjoint birthday punch per resend round.
        if !self.config.fidelity && plan_mode == 4 && plan_socket_count == 0 {
            let now = Instant::now();
            self.enqueue_mode4_disjoint_birthday(&plan_remote_ips, &senders, now);
            return self.drain_pace_queue(now).await;
        }

        // Non-fidelity Mode 6/7/8/9 initiator: direct STUN probes only from prebound candidate_sockets
        // (<= 6 pkts), then partition the 200 extra sockets evenly across distinct remote
        // port-block anchors in outward spiral order (0, +1, -1, +2, -2, ...).
        if !self.config.fidelity
            && matches!(plan_mode, 6 | 7 | 8 | 9)
            && self.ice_role == ROLE_CONTROLLER
            && plan_socket_count > 0
        {
            let now = Instant::now();
            self.enqueue_mode9_initiator_sends(&targets, &senders, now);
            return self.drain_pace_queue(now).await;
        }

        // Non-fidelity Mode 6/7/8/9 responder: send centered clustered prefix (Tier 1 + Tier 2,
        // <= 192 targets) across up to 4 persistent sockets interleaved target-first, plus
        // disjoint Tier 3 random tail (~160 ports) on 1 socket (~928 pkts/round <= 1.16s).
        if !self.config.fidelity
            && matches!(plan_mode, 6 | 7 | 8 | 9)
            && self.ice_role != ROLE_CONTROLLER
        {
            let now = Instant::now();
            let random_tail_len = self
                .plan
                .as_ref()
                .map(|p| p.random_ports.len())
                .unwrap_or(0);
            self.enqueue_mode9_responder_sends(&targets, random_tail_len, &senders, now);
            return self.drain_pace_queue(now).await;
        }

        // Fast direct plans keep immediate sends for < 50ms LAN/Cone connects.
        if is_fast || (targets.len() < 32 && senders.len() < 16) {
            let mut sent = 0u64;
            for sock in &senders {
                for &target in &targets {
                    match sock.try_send_to(&REQUEST_MAGIC, target) {
                        Ok(_) => sent += 1,
                        Err(ref e) if e.kind() == ErrorKind::WouldBlock => {
                            if sock.send_to(&REQUEST_MAGIC, target).await.is_ok() {
                                sent += 1;
                            }
                        }
                        Err(e) => {
                            trace!(%target, error = %e, "punch send error");
                        }
                    }
                }
            }
            self.stats.sent_requests += sent;
            return sent;
        }

        // Spraying/symmetric plans: enqueue into the non-blocking pace queue.
        let now = Instant::now();
        self.enqueue_spray_sends(plan_socket_count, &targets, &senders, now);
        self.drain_pace_queue(now).await
    }

    fn enqueue_spray_sends(
        &mut self,
        plan_socket_count: usize,
        targets: &[SocketAddr],
        senders: &[Arc<UdpSocket>],
        now: Instant,
    ) {
        if plan_socket_count == 0 && targets.len() >= 64 {
            // Mode 4 / high-target single-socket plans: spray the full target list ONLY on
            // up to 2 primary candidate sockets to eliminate 5x amplification.
            let primary_pool: Vec<Arc<UdpSocket>> = if !self.candidate_sockets.is_empty() {
                self.candidate_sockets
                    .iter()
                    .take(MAX_MODE4_SPRAY_SOCKETS)
                    .cloned()
                    .collect()
            } else {
                senders
                    .iter()
                    .take(MAX_MODE4_SPRAY_SOCKETS)
                    .cloned()
                    .collect()
            };
            let primary_ptrs: HashSet<*const UdpSocket> =
                primary_pool.iter().map(Arc::as_ptr).collect();

            for sock in &primary_pool {
                for &target in targets {
                    self.pace_queue.push_back((Arc::clone(sock), target));
                }
            }

            // Still enqueue the small known remote_candidates across ALL candidate_sockets.
            let target_set: HashSet<SocketAddr> = targets.iter().copied().collect();
            for sock in &self.candidate_sockets {
                let is_primary = primary_ptrs.contains(&Arc::as_ptr(sock));
                for &addr in &self.config.remote_candidates {
                    if addr.port() == 0 {
                        continue;
                    }
                    if is_primary && target_set.contains(&addr) {
                        continue;
                    }
                    self.pace_queue.push_back((Arc::clone(sock), addr));
                }
            }
        } else {
            for sock in senders {
                for &target in targets {
                    self.pace_queue.push_back((Arc::clone(sock), target));
                }
            }
        }

        if !self.pace_queue.is_empty() && self.next_pace_at.is_none() {
            self.next_pace_at = Some(now);
        }
    }

    fn build_spiral_cluster_ports(center_port: u16) -> Vec<u16> {
        let radius = NON_FIDELITY_MODE9_INITIATOR_CLUSTER_RADIUS;
        let mut ports = Vec::with_capacity((radius as usize) * 2 + 1);
        if center_port != 0 {
            ports.push(center_port);
        }
        for d in 1..=radius {
            if let Some(p) = center_port.checked_add(d) {
                if p != 0 {
                    ports.push(p);
                }
            }
            if let Some(p) = center_port.checked_sub(d) {
                if p != 0 {
                    ports.push(p);
                }
            }
        }
        ports
    }

    fn enqueue_mode9_initiator_sends(
        &mut self,
        targets: &[SocketAddr],
        senders: &[Arc<UdpSocket>],
        now: Instant,
    ) {
        if senders.is_empty() || targets.is_empty() {
            return;
        }

        // Separate prebound candidate sockets from the 200 extra sockets so we NEVER
        // burn +200 EDM ports sending Pass 0 to a single STUN target.
        let direct_sockets: Vec<Arc<UdpSocket>> = if !self.candidate_sockets.is_empty() {
            self.candidate_sockets.iter().take(3).cloned().collect()
        } else if let Some(ref primary) = self.primary {
            vec![Arc::clone(primary)]
        } else {
            senders.iter().take(1).cloned().collect()
        };

        let extra_sockets: Vec<Arc<UdpSocket>> = if !self.extras.is_empty() {
            self.extras
                .iter()
                .chain(self.learned_sockets.iter())
                .cloned()
                .collect()
        } else if senders.len() > direct_sockets.len() {
            senders[direct_sockets.len()..].to_vec()
        } else {
            senders.to_vec()
        };

        // Step 1: Direct observed STUN probes ONLY from prebound candidate_sockets
        // (<= 6 packets total, zero port burn on the 200 extra sockets).
        const MAX_DIRECT_STUN_PACKETS: usize = 6;
        let mut direct_sent = 0usize;
        'direct: for sock in &direct_sockets {
            for &target in targets {
                self.pace_queue.push_back((Arc::clone(sock), target));
                direct_sent += 1;
                if direct_sent >= MAX_DIRECT_STUN_PACKETS {
                    break 'direct;
                }
            }
        }

        // Step 2: Extract up to 3 distinct public port blocks (ip, min_port, max_port)
        // and compute each block's symmetric center = (min_port + max_port) / 2.
        let cand_tuples: Vec<(String, u16)> = if !self.config.remote_candidates.is_empty() {
            self.config
                .remote_candidates
                .iter()
                .map(|a| (a.ip().to_string(), a.port()))
                .collect()
        } else {
            targets
                .iter()
                .map(|a| (a.ip().to_string(), a.port()))
                .collect()
        };
        let mut centers: Vec<SocketAddr> =
            extract_distinct_port_blocks(&cand_tuples, NON_FIDELITY_MODE9_MAX_PORT_BLOCKS)
                .into_iter()
                .filter_map(|(ip, min_p, max_p)| {
                    let center = port_block_center(min_p, max_p);
                    ip.parse::<IpAddr>()
                        .ok()
                        .map(|a| SocketAddr::new(a, center))
                })
                .collect();
        if centers.is_empty() {
            centers.push(targets[0]);
        }

        let block_windows: Vec<(IpAddr, Vec<u16>)> = centers
            .iter()
            .map(|a| {
                let ports = if a.ip().is_loopback() {
                    if a.port() != 0 {
                        vec![a.port()]
                    } else {
                        Vec::new()
                    }
                } else {
                    Self::build_spiral_cluster_ports(a.port())
                };
                (a.ip(), ports)
            })
            .filter(|(_, ports)| !ports.is_empty())
            .collect();
        if block_windows.is_empty() || extra_sockets.is_empty() {
            if !self.pace_queue.is_empty() && self.next_pace_at.is_none() {
                self.next_pace_at = Some(now);
            }
            return;
        }

        // Partition extra sockets evenly across the distinct remote port blocks.
        let num_blocks = block_windows.len().min(extra_sockets.len());
        let mut groups: Vec<Vec<Arc<UdpSocket>>> = vec![Vec::new(); num_blocks];
        for (idx, sock) in extra_sockets.iter().enumerate() {
            groups[idx % num_blocks].push(Arc::clone(sock));
        }

        // Interleave blocks in symmetric outward spiral order (0, +1, -1, +2, -2, ...) around
        // each block's center so earliest packets probe closest to every observed block center:
        // Always send 3 centered spiral passes across the 200 extra sockets regardless of whether
        // there are 1, 2, or 3 distinct port blocks (~600-606 pkts per 3s rotation = ~0.75s drain
        // at 800 pps -> 3,000 effective grid cells across 5 rotations in 16s).
        let num_passes = 3;
        let max_group_len = groups.iter().map(Vec::len).max().unwrap_or(0);
        for pass in 0..num_passes {
            for slot in 0..max_group_len {
                for b in 0..num_blocks {
                    if slot >= groups[b].len() {
                        continue;
                    }
                    let (block_ip, ref ports) = block_windows[b];
                    let wlen = ports.len();
                    let port_idx = (pass * groups[b].len() + slot) % wlen;
                    let addr = SocketAddr::new(block_ip, ports[port_idx]);
                    self.pace_queue.push_back((Arc::clone(&groups[b][slot]), addr));
                }
            }
        }

        if !self.pace_queue.is_empty() && self.next_pace_at.is_none() {
            self.next_pace_at = Some(now);
        }
    }

    fn enqueue_mode9_responder_sends(
        &mut self,
        targets: &[SocketAddr],
        random_tail_len: usize,
        senders: &[Arc<UdpSocket>],
        now: Instant,
    ) {
        if senders.is_empty() || targets.is_empty() {
            return;
        }
        // Take up to 4 persistent sockets (prebound candidate_sockets first, then extras, deduplicated).
        let mut persistent_sockets: Vec<Arc<UdpSocket>> =
            Vec::with_capacity(NON_FIDELITY_MODE9_RESPONDER_SOCKETS);
        let mut seen_ptrs: HashSet<*const UdpSocket> =
            HashSet::with_capacity(NON_FIDELITY_MODE9_RESPONDER_SOCKETS);
        for sock in self
            .candidate_sockets
            .iter()
            .chain(self.extras.iter())
            .chain(self.sockets.iter())
            .chain(senders.iter())
        {
            if seen_ptrs.insert(Arc::as_ptr(sock)) {
                persistent_sockets.push(Arc::clone(sock));
                if persistent_sockets.len() >= NON_FIDELITY_MODE9_RESPONDER_SOCKETS {
                    break;
                }
            }
        }
        if persistent_sockets.is_empty() {
            return;
        }

        let clustered_len = targets.len().saturating_sub(random_tail_len);
        let (clustered_prefix, random_tail) = targets.split_at(clustered_len);

        // Interleave target-first across all persistent sockets so even the first 0.5s
        // covers the tight centered core across all 4 sockets (4 * <=192 = <=768 pkts).
        for &target in clustered_prefix
            .iter()
            .take(NON_FIDELITY_MODE9_RESPONDER_CLUSTER_PORTS)
        {
            for sock in &persistent_sockets {
                self.pace_queue.push_back((Arc::clone(sock), target));
            }
        }

        // Send disjoint Tier 3 random tail (capped at 160 ports) on 1 persistent socket
        // so total volume stays <= ~928 pkts/round (~1.16s at 800 pps < 3.0s repost_ms).
        const MAX_RANDOM_TAIL_SENDS: usize = 160;
        let tail_sock = persistent_sockets
            .last()
            .expect("persistent_sockets is non-empty");
        for &target in random_tail.iter().take(MAX_RANDOM_TAIL_SENDS) {
            self.pace_queue.push_back((Arc::clone(tail_sock), target));
        }

        if !self.pace_queue.is_empty() && self.next_pace_at.is_none() {
            self.next_pace_at = Some(now);
        }
    }

    fn enqueue_mode4_disjoint_birthday(
        &mut self,
        plan_remote_ips: &[String],
        senders: &[Arc<UdpSocket>],
        now: Instant,
    ) {
        let primary_pool: Vec<Arc<UdpSocket>> = if !self.candidate_sockets.is_empty() {
            self.candidate_sockets
                .iter()
                .take(MAX_MODE4_SPRAY_SOCKETS)
                .cloned()
                .collect()
        } else {
            senders
                .iter()
                .take(MAX_MODE4_SPRAY_SOCKETS)
                .cloned()
                .collect()
        };
        if primary_pool.is_empty() {
            return;
        }

        let mut spray_ips: Vec<IpAddr> = Vec::new();
        let mut seen_ips: HashSet<IpAddr> = HashSet::new();
        for addr in &self.config.remote_candidates {
            if addr.port() != 0 && addr.is_ipv4() && is_preferred_spray_candidate(addr) {
                if seen_ips.insert(addr.ip()) {
                    spray_ips.push(addr.ip());
                }
            }
        }
        if spray_ips.is_empty() {
            for ip_str in plan_remote_ips {
                if let Ok(ip) = ip_str.parse::<IpAddr>() {
                    if seen_ips.insert(ip) {
                        spray_ips.push(ip);
                    }
                }
            }
        }
        if spray_ips.is_empty() {
            for addr in &self.config.remote_candidates {
                if addr.port() != 0 && seen_ips.insert(addr.ip()) {
                    spray_ips.push(addr.ip());
                }
            }
        }
        if spray_ips.is_empty() {
            return;
        }

        let mut per_socket_targets: Vec<Vec<SocketAddr>> = vec![Vec::new(); primary_pool.len()];
        let mut used_ports: HashSet<u16> = HashSet::new();

        // Prepend known remote_candidates + up to 128 dense neighbor ports onto s0.
        let mut s0_seen: HashSet<SocketAddr> = HashSet::new();
        for &addr in &self.config.remote_candidates {
            if addr.port() != 0 && s0_seen.insert(addr) {
                per_socket_targets[0].push(addr);
                used_ports.insert(addr.port());
            }
        }
        let max_public = self
            .config
            .remote_candidates
            .iter()
            .filter(|a| a.port() != 0 && a.is_ipv4() && is_preferred_spray_candidate(a))
            .max_by_key(|a| a.port())
            .or_else(|| {
                self.config
                    .remote_candidates
                    .iter()
                    .filter(|a| a.port() != 0)
                    .max_by_key(|a| a.port())
            });
        if let Some(anchor) = max_public {
            let base = anchor.port();
            let ip = anchor.ip();
            let start = base.saturating_sub(32).max(1);
            let end = base.saturating_add(96);
            let mut added_dense = 0usize;
            for port in start..=end {
                if added_dense >= 128 {
                    break;
                }
                if port == 0 {
                    continue;
                }
                let addr = SocketAddr::new(ip, port);
                if s0_seen.insert(addr) {
                    per_socket_targets[0].push(addr);
                    used_ports.insert(port);
                    added_dense += 1;
                }
            }
        }

        // Generate fresh strictly disjoint random ports in 1024..=65535 per primary socket.
        const MIN_PORT: u32 = 1024;
        const PORT_SPAN: u32 = 65535 - MIN_PORT + 1;
        for targets in &mut per_socket_targets {
            let mut generated = 0usize;
            let mut attempts = 0usize;
            let max_attempts = MODE4_PER_SOCKET_RANDOM_PORTS * 16;
            while generated < MODE4_PER_SOCKET_RANDOM_PORTS && attempts < max_attempts {
                attempts += 1;
                let port = (MIN_PORT + (self.rng.next_u16() as u32 % PORT_SPAN)) as u16;
                if used_ports.insert(port) {
                    let ip = spray_ips[generated % spray_ips.len()];
                    targets.push(SocketAddr::new(ip, port));
                    generated += 1;
                }
            }
        }

        // Interleave (s0, t0), (s1, t'0), (s0, t1), (s1, t'1), ...
        let max_len = per_socket_targets.iter().map(Vec::len).max().unwrap_or(0);
        for i in 0..max_len {
            for (idx, sock) in primary_pool.iter().enumerate() {
                if let Some(&target) = per_socket_targets[idx].get(i) {
                    self.pace_queue.push_back((Arc::clone(sock), target));
                }
            }
        }

        // Still enqueue known remote_candidates onto non-primary candidate sockets.
        let primary_ptrs: HashSet<*const UdpSocket> =
            primary_pool.iter().map(Arc::as_ptr).collect();
        for sock in &self.candidate_sockets {
            if primary_ptrs.contains(&Arc::as_ptr(sock)) {
                continue;
            }
            for &addr in &self.config.remote_candidates {
                if addr.port() != 0 {
                    self.pace_queue.push_back((Arc::clone(sock), addr));
                }
            }
        }

        if !self.pace_queue.is_empty() && self.next_pace_at.is_none() {
            self.next_pace_at = Some(now);
        }
    }

    async fn drain_pace_queue(&mut self, now: Instant) -> u64 {
        if self.stopped || self.pace_queue.is_empty() {
            self.next_pace_at = None;
            return 0;
        }
        let mut sent = 0u64;
        for _ in 0..PACE_BATCH_SIZE {
            let Some((sock, target)) = self.pace_queue.pop_front() else {
                break;
            };
            match sock.try_send_to(&REQUEST_MAGIC, target) {
                Ok(_) => sent += 1,
                Err(ref e) if e.kind() == ErrorKind::WouldBlock => {
                    if sock.send_to(&REQUEST_MAGIC, target).await.is_ok() {
                        sent += 1;
                    }
                }
                Err(e) => {
                    trace!(%target, error = %e, "paced punch send error");
                }
            }
        }
        self.stats.sent_requests += sent;
        if self.pace_queue.is_empty() {
            self.next_pace_at = None;
        } else {
            let interval = self
                .scaled_ms(PACE_INTERVAL_MS)
                .max(Duration::from_nanos(1));
            self.next_pace_at = Some(now + interval);
        }
        sent
    }

    async fn rotate_mode5_sockets(&mut self, now: Instant) {
        if self.stopped || self.established {
            self.next_rotate_at = None;
            return;
        }
        let (socket_count, rotate_ms) = match self.plan.as_ref() {
            Some(plan)
                if (plan.mode == 5
                    || (matches!(plan.mode, 6 | 7 | 8 | 9)
                        && plan.rotate_ms > 0
                        && self.ice_role == ROLE_CONTROLLER))
                    && plan.socket_count > 0 =>
            {
                let rot = if matches!(plan.mode, 6 | 7 | 8 | 9) && plan.rotate_ms > 0 {
                    plan.rotate_ms
                } else {
                    MODE5_ROTATE_INTERVAL_MS
                };
                (plan.socket_count, rot)
            }
            _ => {
                self.next_rotate_at = None;
                return;
            }
        };
        // Give a freshly received REQUEST_MAGIC 400ms round-trip grace for confirming
        // RESPONSE_MAGIC before rotating extra sockets, without freezing permanently on
        // a stray one-way packet whose response was lost.
        if self
            .last_candidate_pair_at
            .map(|t| t.elapsed() < Duration::from_millis(ROTATE_CANDIDATE_GRACE_MS))
            .unwrap_or(false)
        {
            self.next_rotate_at = Some(now + self.scaled_ms(ROTATE_CANDIDATE_GRACE_MS));
            return;
        }
        self.last_candidate_pair_at = None;
        let old_extra_ptrs: HashSet<usize> = self
            .extras
            .iter()
            .map(|s| Arc::as_ptr(s) as usize)
            .collect();
        self.ensure_extra_sockets(socket_count, true).await;
        self.pace_queue
            .retain(|(sock, _)| !old_extra_ptrs.contains(&(Arc::as_ptr(sock) as usize)));
        self.do_send().await;
        if !self.stopped && !self.established {
            self.next_rotate_at = Some(now + self.scaled_ms(rotate_ms));
        }
    }

    async fn send_mode5_preprobe(&mut self) -> u64 {
        if self.stopped || self.established || self.config.fidelity {
            return 0;
        }
        let targets: Vec<SocketAddr> = match self.plan.as_ref() {
            Some(plan) if plan.mode == 5 && !plan.targets.is_empty() => {
                Self::parse_plan_targets(plan)
                    .into_iter()
                    .take(MODE5_PREPROBE_MAX_TARGETS)
                    .collect()
            }
            _ => return 0,
        };
        if targets.is_empty() || self.candidate_sockets.is_empty() {
            return 0;
        }
        let senders = self.candidate_sockets.clone();
        let mut sent = 0u64;
        for sock in &senders {
            for &target in &targets {
                match sock.try_send_to(&REQUEST_MAGIC, target) {
                    Ok(_) => sent += 1,
                    Err(ref e) if e.kind() == ErrorKind::WouldBlock => {
                        if sock.send_to(&REQUEST_MAGIC, target).await.is_ok() {
                            sent += 1;
                        }
                    }
                    Err(e) => {
                        trace!(%target, error = %e, "mode5 pre-probe send error");
                    }
                }
            }
        }
        self.stats.sent_requests += sent;
        sent
    }

    async fn run_due_timers(&mut self, now: Instant) {
        if self.stopped {
            return;
        }
        if self.config.fidelity {
            self.fid_run_tasks(now).await;
            return;
        }

        // 1) Firewall probe
        if self.config.firewall_check && self.fw_handle.is_none() {
            if let Some(due) = self.next_fw_at {
                if now >= due {
                    self.next_fw_at = None;
                    self.start_firewall_probe();
                }
            }
        }

        // 2) Fallback transition (before resend)
        if let Some(due) = self.fallback_at {
            if now >= due {
                self.fallback_at = None;
                let fallback = self
                    .plan
                    .as_mut()
                    .and_then(|p| p.fallback.take())
                    .map(|b| *b);
                if let Some(mut fb) = fallback {
                    if !self.config.fidelity {
                        let remote_u16: Vec<(String, u16)> = self
                            .config
                            .remote_candidates
                            .iter()
                            .map(|a| (a.ip().to_string(), a.port()))
                            .collect();
                        apply_non_fidelity_mode789_role_tuning(
                            &mut fb,
                            &remote_u16,
                            self.ice_role,
                            &mut self.rng,
                        );
                    }
                    self.merge_target_all_remote(&mut fb);
                    self.merge_dense_large_step_targets(&mut fb);
                    self.activate_plan(fb, now, 0).await;
                    if self.stopped {
                        return;
                    }
                }
            }
        }

        // 3) Mode 5 socket rotation
        if let Some(due) = self.next_rotate_at {
            if now >= due {
                self.next_rotate_at = None;
                self.rotate_mode5_sockets(now).await;
                if self.stopped {
                    return;
                }
            }
        }

        // 4) Non-blocking paced send queue drain
        if let Some(due) = self.next_pace_at {
            if now >= due {
                // Late OS timer wakeups (e.g. 15.6ms Windows granularity) must not stretch
                // the 400pps cadence. Catch up at most two batches per pass and rebase if
                // still behind, so stalls never turn into a large burst.
                let mut cursor = due;
                for _ in 0..MAX_PACE_CATCHUP_BATCHES {
                    self.drain_pace_queue(cursor).await;
                    if self.stopped || self.pace_queue.is_empty() {
                        break;
                    }
                    match self.next_pace_at {
                        Some(next) if next <= now && next > cursor => cursor = next,
                        _ => break,
                    }
                }
                if self.stopped {
                    return;
                }
                if let Some(next) = self.next_pace_at {
                    if !self.pace_queue.is_empty() && next <= now {
                        let interval = self
                            .scaled_ms(PACE_INTERVAL_MS)
                            .max(Duration::from_nanos(1));
                        self.next_pace_at = Some(now + interval);
                    }
                }
            }
        }

        // 4b) Non-fidelity Mode 5 lightweight pre-probes on existing candidate_sockets only.
        while !self.stopped && !self.established {
            let is_due = self
                .mode5_preprobe_times
                .front()
                .is_some_and(|&due| now >= due);
            if !is_due {
                break;
            }
            self.mode5_preprobe_times.pop_front();
            self.send_mode5_preprobe().await;
        }

        // 5) Periodic resend
        if let Some(due) = self.next_send_at {
            if now >= due {
                self.next_send_at = None;
                self.mode5_preprobe_times.clear();
                if let Some(pending_count) = self.pending_extra_sockets.take() {
                    self.ensure_extra_sockets(pending_count, false).await;
                }
                if self.pace_queue.is_empty() {
                    self.do_send().await;
                }
                self.schedule_next_send(now);
            }
        }
    }

    fn next_timer_deadline(&self, hard_deadline: Instant) -> Instant {
        let mut min_due = hard_deadline;
        for due in [
            self.next_send_at,
            self.fallback_at,
            self.next_fw_at,
            self.next_pace_at,
            self.next_rotate_at,
            self.mode5_preprobe_times.front().copied(),
        ]
        .into_iter()
        .flatten()
        {
            if due < min_due {
                min_due = due;
            }
        }
        if let Some(Reverse(top)) = self.fid_tasks.peek() {
            if top.due < min_due {
                min_due = top.due;
            }
        }
        if self.fw_handle.is_some() {
            min_due = min_due.min(Instant::now() + Duration::from_millis(5));
        }
        min_due
    }

    // ------------------------------------------------------------------ fidelity scheduler
    fn fid_schedule(&mut self, due: Instant, priority: u8, kind: FidKind) {
        let seq = self.fid_seq;
        self.fid_seq += 1;
        self.fid_tasks.push(Reverse(FidTask {
            due,
            priority,
            seq,
            kind,
        }));
    }

    async fn fid_run_tasks(&mut self, now: Instant) {
        while !self.stopped {
            let is_due = self
                .fid_tasks
                .peek()
                .map(|Reverse(t)| t.due <= now)
                .unwrap_or(false);
            if !is_due {
                break;
            }
            let Some(Reverse(task)) = self.fid_tasks.pop() else {
                break;
            };
            let due = task.due;
            match task.kind {
                FidKind::Round { round_index, epoch } => {
                    self.fid_begin_round(due, round_index, epoch);
                }
                FidKind::Handler {
                    plan,
                    epoch,
                    round_index,
                } => {
                    self.fid_handler_call(*plan, epoch, due, round_index, true)
                        .await;
                }
                FidKind::Retry {
                    mode,
                    epoch,
                    round_index,
                    retry_ms,
                } => {
                    self.fid_on_retry(due, mode, epoch, round_index, retry_ms)
                        .await;
                }
                FidKind::Fallback {
                    from_mode,
                    to_mode,
                    epoch,
                    round_index,
                } => {
                    self.fid_on_fallback(due, from_mode, to_mode, epoch, round_index)
                        .await;
                }
                FidKind::Epoch { epoch, round_index } => {
                    self.fid_on_epoch(due, epoch, round_index);
                }
                FidKind::Firewall { epoch } => {
                    self.fid_on_firewall(epoch);
                }
                FidKind::Finish { epoch } => {
                    self.fid_finish_tick(due, epoch).await;
                }
            }
        }
    }

    fn fid_begin_round(&mut self, round_start: Instant, round_index: usize, epoch: i32) {
        if self.stopped || epoch != self.epoch {
            return;
        }
        let mode = self.mode.unwrap_or(10);
        let plan = self.build_plan(mode, epoch, true);
        let handler_at = round_start + self.scaled_ms(plan.sleep_before_ms);
        self.plan = Some(plan.clone());
        self.fid_schedule(
            handler_at,
            1,
            FidKind::Handler {
                plan: Box::new(plan),
                epoch,
                round_index,
            },
        );
    }

    async fn fid_handler_call(
        &mut self,
        plan: ModePlan,
        epoch: i32,
        when: Instant,
        round_index: usize,
        is_round: bool,
    ) {
        if self.stopped {
            return;
        }
        self.fid_a18_ms = plan.repost_ms;
        if epoch != self.epoch {
            return;
        }
        let handler_is_none = plan.handler == "None";
        let is_mode3_noop = plan.handler == "LinearSymmericPunchToCone"
            && plan.targets.is_empty()
            && plan.socket_count == 0;
        let retry_ms = plan.retry_ms;
        let mode = plan.mode;
        let socket_count = plan.socket_count;
        let fb_mode = plan.fallback_mode;
        let fb_after = plan.fallback_after_ms;
        let repost_ms = plan.repost_ms;

        self.plan = Some(plan);

        if handler_is_none {
            self.fid_a_backup.clear();
            self.fid_b_backup.clear();
            self.fid_a_queue.clear();
            self.fid_b_queue.clear();
            self.fid_reload_at = if repost_ms > 0 {
                Some(when + self.scaled_ms(repost_ms))
            } else {
                None
            };
        } else if !is_mode3_noop {
            self.ensure_extra_sockets(socket_count, true).await;
            self.fid_reset_queues(when);
        }

        if retry_ms > 0 {
            self.fid_schedule(
                when + self.scaled_ms(retry_ms),
                0,
                FidKind::Retry {
                    mode,
                    epoch,
                    round_index,
                    retry_ms,
                },
            );
        }
        if let (Some(to_mode), Some(after_ms)) = (fb_mode, fb_after) {
            self.fid_schedule(
                when + self.scaled_ms(after_ms),
                0,
                FidKind::Fallback {
                    from_mode: mode,
                    to_mode,
                    epoch,
                    round_index,
                },
            );
        }
        if is_round {
            self.fid_schedule(
                when + self.scaled_ms(ROUND_PERIOD_MS),
                1,
                FidKind::Epoch { epoch, round_index },
            );
            if self.config.firewall_check {
                self.fid_schedule(
                    when + self.scaled_ms(FIREWALL_DELAY_MS),
                    1,
                    FidKind::Firewall { epoch },
                );
            }
            self.fid_schedule(when, 1, FidKind::Finish { epoch });
        }
    }

    fn fid_reset_queues(&mut self, when: Instant) {
        let Some(ref plan) = self.plan else {
            self.fid_a_backup.clear();
            self.fid_b_backup.clear();
            self.fid_a_queue.clear();
            self.fid_b_queue.clear();
            self.fid_reload_at = None;
            return;
        };
        if plan.handler == "None" {
            self.fid_a_backup.clear();
            self.fid_b_backup.clear();
        } else {
            let targets = Self::parse_plan_targets(plan);
            let extra_pool = self.fid_extra_pool();
            self.fid_a_backup = targets.clone();
            self.fid_b_backup = Vec::with_capacity(extra_pool.len() * targets.len());
            for sock in extra_pool {
                for &t in &targets {
                    self.fid_b_backup.push((t, Arc::clone(&sock)));
                }
            }
        }
        self.fid_a_queue.clear();
        self.fid_b_queue.clear();
        self.fid_reload_at = if plan.repost_ms > 0 {
            Some(when + self.scaled_ms(plan.repost_ms))
        } else {
            None
        };
    }

    async fn fid_on_retry(
        &mut self,
        when: Instant,
        mode: i32,
        epoch: i32,
        round_index: usize,
        retry_ms: u64,
    ) {
        if self.stopped {
            return;
        }
        self.fid_a18_ms = if matches!(mode, 7..=9) {
            RETRY_LONG_MS
        } else {
            RETRY_SHORT_MS
        };
        if epoch != self.epoch {
            return;
        }
        let mut plan = self.build_plan(mode, epoch, true);
        plan.retry_ms = retry_ms;
        plan.sleep_before_ms = 0;
        self.fid_handler_call(plan, epoch, when, round_index, false)
            .await;
    }

    async fn fid_on_fallback(
        &mut self,
        when: Instant,
        from_mode: i32,
        to_mode: i32,
        epoch: i32,
        round_index: usize,
    ) {
        if self.stopped {
            return;
        }
        self.fid_a18_ms = if matches!(to_mode, 7..=9) {
            RETRY_LONG_MS
        } else {
            RETRY_SHORT_MS
        };
        if epoch != self.epoch {
            return;
        }
        let mut plan = self.build_plan(to_mode, epoch, true);
        if from_mode == 2 && to_mode == 4 {
            plan.retry_ms = MODE2_FALLBACK_RETRY_MS;
        } else if from_mode == 3 && to_mode == 5 {
            plan.retry_ms = MODE3_FALLBACK_RETRY_MS;
        }
        plan.sleep_before_ms = 0;
        self.fid_handler_call(plan, epoch, when, round_index, false)
            .await;
    }

    fn fid_on_epoch(&mut self, when: Instant, epoch: i32, round_index: usize) {
        if self.stopped || epoch != self.epoch {
            return;
        }
        self.epoch = epoch + 1;
        self.stats.epoch = self.epoch;
        let next_round_at = when + self.scaled_ms(self.fid_a18_ms);
        self.fid_schedule(
            next_round_at,
            1,
            FidKind::Round {
                round_index: round_index + 1,
                epoch: self.epoch,
            },
        );
    }

    fn fid_on_firewall(&mut self, epoch: i32) {
        if self.stopped || epoch != self.epoch {
            return;
        }
        if self.fw_handle.is_some() {
            self.fid_fw_pending_epoch = Some(epoch);
            return;
        }
        self.start_firewall_probe();
    }

    async fn fid_finish_tick(&mut self, when: Instant, epoch: i32) {
        if self.stopped || epoch != self.epoch {
            return;
        }

        if let Some(reload_at) = self.fid_reload_at {
            if when >= reload_at {
                if let Some(ref plan) = self.plan {
                    let is_noop = plan.handler == "None"
                        || (plan.handler == "LinearSymmericPunchToCone"
                            && plan.targets.is_empty()
                            && plan.socket_count == 0);
                    if !is_noop {
                        let targets = Self::parse_plan_targets(plan);
                        let extra_pool = self.fid_extra_pool();
                        self.fid_a_backup = targets.clone();
                        self.fid_b_backup = Vec::with_capacity(extra_pool.len() * targets.len());
                        for sock in extra_pool {
                            for &t in &targets {
                                self.fid_b_backup.push((t, Arc::clone(&sock)));
                            }
                        }
                    }
                    let repost_ms = if plan.repost_ms > 0 {
                        plan.repost_ms
                    } else {
                        RETRY_SHORT_MS
                    };
                    self.fid_reload_at = Some(when + self.scaled_ms(repost_ms));
                }
            }
        }

        let mut sent = 0u64;
        if self.fid_a_queue.is_empty() && !self.fid_a_backup.is_empty() {
            self.fid_a_queue.extend(self.fid_a_backup.iter().copied());
        }
        if let Some(target) = self.fid_a_queue.pop_front() {
            if let Some(ref primary) = self.primary {
                if primary.try_send_to(&REQUEST_MAGIC, target).is_ok() {
                    sent += 1;
                }
            }
        }

        if self.fid_b_queue.is_empty() && !self.fid_b_backup.is_empty() {
            self.fid_b_queue.extend(self.fid_b_backup.iter().cloned());
        }
        if let Some((target, sock)) = self.fid_b_queue.pop_front() {
            if sock.try_send_to(&REQUEST_MAGIC, target).is_ok() {
                sent += 1;
            }
        }

        self.stats.sent_requests += sent;
        let interval = self.scaled_ms(self.config.finish_interval_ms.max(1));
        self.fid_schedule(when + interval, 1, FidKind::Finish { epoch });
    }

    // ------------------------------------------------------------------ candidate learning
    fn inject_learned_target(&mut self, addr: SocketAddr) {
        let key = (addr.ip().to_string(), addr.port());
        if let Some(ref mut plan) = self.plan {
            if !plan.targets.contains(&key) {
                plan.targets.insert(0, key);
            }
        }
        if self.config.fidelity {
            if !self.fid_a_backup.contains(&addr) {
                self.fid_a_backup.push(addr);
            }
            self.fid_a_queue.push_front(addr);
            let extra_pool = self.fid_extra_pool();
            for sock in extra_pool {
                let ptr = Arc::as_ptr(&sock);
                let exists = self
                    .fid_b_backup
                    .iter()
                    .any(|(t, s)| *t == addr && Arc::as_ptr(s) == ptr);
                if !exists {
                    self.fid_b_backup.push((addr, sock));
                }
            }
        } else {
            let senders = self.ordered_senders();
            for sock in senders {
                let ptr = Arc::as_ptr(&sock);
                let exists = self
                    .pace_queue
                    .iter()
                    .any(|(s, t)| Arc::as_ptr(s) == ptr && *t == addr);
                if !exists {
                    self.pace_queue.push_front((sock, addr));
                }
            }
            if !self.pace_queue.is_empty() && self.next_pace_at.is_none() {
                self.next_pace_at = Some(Instant::now());
            }
        }
    }

    async fn add_learned_remote_candidate(
        &mut self,
        peer: SocketAddr,
        local_sock: Option<&Arc<UdpSocket>>,
    ) {
        if peer.port() == 0 {
            return;
        }
        if !self.learned_remote_candidates.contains(&peer)
            && self.learned_remote_candidates.len() < self.config.max_learned_candidates
        {
            self.learned_remote_candidates.push(peer);
            self.inject_learned_target(peer);
        }

        let predict_count = self.config.learn_predict_count;
        if predict_count > 0 {
            let predicted = self.predict_punch_address(peer, predict_count, None);
            for paddr in predicted {
                if !self.learned_predicted_addresses.contains(&paddr)
                    && self.learned_predicted_addresses.len() < self.config.max_learned_candidates
                {
                    self.learned_predicted_addresses.push(paddr);
                    self.inject_learned_target(paddr);
                }
            }
        }

        if let Some(sock) = local_sock {
            if !self.stopped && sock.try_send_to(&REQUEST_MAGIC, peer).is_ok() {
                self.stats.sent_requests += 1;
            }
        }
    }

    // ------------------------------------------------------------------ packet handling
    async fn send_response_burst(&mut self, sock: &Arc<UdpSocket>, peer: SocketAddr) {
        let burst_count = if self.config.fidelity { 1 } else { 3 };
        for i in 0..burst_count {
            if i > 0 {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            match sock.try_send_to(&RESPONSE_MAGIC, peer) {
                Ok(_) => self.stats.sent_responses += 1,
                Err(ref e) if e.kind() == ErrorKind::WouldBlock => {
                    if sock.send_to(&RESPONSE_MAGIC, peer).await.is_ok() {
                        self.stats.sent_responses += 1;
                    }
                }
                Err(e) => {
                    trace!(%peer, error = %e, "response send error");
                }
            }
        }
    }

    async fn handle_packet(&mut self, sock: &Arc<UdpSocket>, data: &[u8], peer: SocketAddr) {
        if is_request(data) {
            self.stats.received_requests += 1;
            self.record_established_pair(sock, peer);
            self.send_response_burst(sock, peer).await;
            if self.config.learn_candidates {
                self.add_learned_remote_candidate(peer, Some(sock)).await;
            }
            if self.config.establish_on_request && !self.established {
                self.set_established(peer);
            }
            if self.established && self.config.stop_on_established {
                self.request_stop("established");
            }
            return;
        }
        if is_response(data) {
            self.stats.received_responses += 1;
            self.promote_established_pair(sock, peer);
            self.peer_addr = Some(peer);
            let newly_established = !self.established;
            if self.config.learn_candidates {
                self.add_learned_remote_candidate(peer, Some(sock)).await;
            }
            if !self.established {
                self.set_established(peer);
            }
            // The passive side can win the asymmetric race by receiving the
            // initiator's RESPONSE first.  In that case it has not yet answered
            // the initiator's REQUEST, so echo a RESPONSE back before stopping;
            // otherwise the initiator can time out after the passive side is
            // already gone (observed with Mode 7/8/9 birthday-paradox).
            if newly_established && self.config.establish_on_request {
                self.send_response_burst(sock, peer).await;
            }
            if self.config.stop_on_established {
                self.request_stop("established");
            }
        }
    }

    fn record_established_pair(&mut self, sock: &Arc<UdpSocket>, peer: SocketAddr) {
        if peer.port() == 0 || self.established_pairs.len() >= MAX_ESTABLISHED_PAIRS {
            return;
        }
        let ptr = Arc::as_ptr(sock);
        let exists = self
            .established_pairs
            .iter()
            .any(|(s, p)| Arc::as_ptr(s) == ptr && *p == peer);
        if !exists {
            self.established_pairs.push((Arc::clone(sock), peer));
            self.last_candidate_pair_at = Some(Instant::now());
        }
    }

    fn promote_established_pair(&mut self, sock: &Arc<UdpSocket>, peer: SocketAddr) {
        if peer.port() == 0 {
            return;
        }
        let ptr = Arc::as_ptr(sock);
        self.established_pairs
            .retain(|(s, p)| !(Arc::as_ptr(s) == ptr && *p == peer));
        self.established_pairs.insert(0, (Arc::clone(sock), peer));
        if self.established_pairs.len() > MAX_ESTABLISHED_PAIRS {
            self.established_pairs.truncate(MAX_ESTABLISHED_PAIRS);
        }
    }

    fn set_established(&mut self, peer: SocketAddr) {
        self.established = true;
        if self.peer_addr.is_none() {
            self.peer_addr = Some(peer);
        }
        self.stats.established = true;
        self.next_rotate_at = None;
        self.mode5_preprobe_times.clear();
    }

    fn request_stop(&mut self, reason: &str) {
        if !self.stopped {
            self.pending_stop = Some(reason.to_string());
        }
    }

    // ------------------------------------------------------------------ optional firewall probe
    fn start_firewall_probe(&mut self) {
        if self.stopped || self.fw_handle.is_some() {
            return;
        }
        let timeout = self
            .scaled_ms(FIREWALL_TIMEOUT_MS)
            .max(Duration::from_millis(1));
        let targets: Vec<(&'static str, u16)> = FIREWALL_TARGETS.to_vec();
        self.fw_handle = Some(tokio::task::spawn_blocking(move || {
            run_firewall_probe(&targets, timeout)
        }));
    }

    fn poll_firewall(&mut self, now: Instant) {
        if !self.config.firewall_check {
            return;
        }
        let finished = self
            .fw_handle
            .as_ref()
            .map(|h| h.is_finished())
            .unwrap_or(false);
        if !finished {
            return;
        }
        let Some(handle) = self.fw_handle.take() else {
            return;
        };
        let pending_epoch = self.fid_fw_pending_epoch.take();
        // We cannot synchronously await a JoinHandle here, so use a tiny non-blocking check via futures?
        // Actually in tokio, when is_finished() is true, block_in_place or futures::now_or_never isn't needed;
        // we can abort? No, we need the result. Since spawn_blocking is already finished, try polling with a no-op waker.
        let result = poll_finished_join_handle(handle);
        match result {
            Some(Ok(fw)) if fw.found => {
                self.shutdown("firewall", now);
            }
            _ => {
                if self.config.fidelity {
                    if let Some(ep) = pending_epoch {
                        if ep == self.epoch {
                            self.start_firewall_probe();
                        }
                    }
                } else {
                    self.next_fw_at = Some(now + self.scaled_ms(FIREWALL_DELAY_MS));
                }
            }
        }
    }

    // ------------------------------------------------------------------ shutdown & snapshot
    fn shutdown(&mut self, reason: &str, now: Instant) {
        if self.stopped {
            return;
        }
        self.stopped = true;
        self.pending_stop = None;
        self.end_time = Some(now);
        self.epoch += 1;
        self.stats.epoch = self.epoch;
        self.stats.established = self.established;
        self.stats.stopped_reason = Some(reason.to_string());
        self.next_send_at = None;
        self.fallback_at = None;
        self.next_fw_at = None;
        self.next_pace_at = None;
        self.next_rotate_at = None;
        self.last_candidate_pair_at = None;
        self.pending_extra_sockets = None;
        self.mode9_responder_initial_sent = false;
        self.mode5_preprobe_times.clear();
        self.pace_queue.clear();
        self.fid_tasks.clear();
        self.fid_a_backup.clear();
        self.fid_a_queue.clear();
        self.fid_b_backup.clear();
        self.fid_b_queue.clear();
        self.fid_reload_at = None;
        self.fid_fw_pending_epoch = None;

        if self.config.keep_established_sockets
            && self.established
            && !self.established_pairs.is_empty()
        {
            let mut seen_ptrs = HashSet::new();
            self.kept_sockets.clear();
            for (sock, _) in &self.established_pairs {
                if seen_ptrs.insert(Arc::as_ptr(sock)) {
                    self.kept_sockets.push(Arc::clone(sock));
                }
            }
        } else {
            self.kept_sockets.clear();
            self.established_pairs.clear();
        }

        self.sockets.clear();
        self.candidate_sockets.clear();
        self.extras.clear();
        self.learned_sockets.clear();
        self.primary = None;
        self.prebound_sockets.clear();

        if let Some(handle) = self.fw_handle.take() {
            handle.abort();
        }
    }

    fn snapshot(&self) -> PunchResult {
        let reason = self.stats.stopped_reason.clone().unwrap_or_else(|| {
            if self.established {
                "established".to_string()
            } else if self.started {
                "running".to_string()
            } else {
                "not_started".to_string()
            }
        });
        let elapsed_s = match (self.start_time, self.end_time) {
            (Some(s), Some(e)) => e.saturating_duration_since(s).as_secs_f64(),
            (Some(s), None) => Instant::now().saturating_duration_since(s).as_secs_f64(),
            _ => 0.0,
        };
        PunchResult {
            established: self.established,
            peer_addr: self.peer_addr,
            reason,
            stats: self.stats.clone(),
            elapsed_s,
            epoch: self.epoch,
            mode: self.mode,
            local_nat: self.local_nat,
            remote_nat: self.remote_nat,
            port_step: self.port_step,
            learned_remote_candidates: self.learned_remote_candidates.clone(),
            learned_predicted_addresses: self.learned_predicted_addresses.clone(),
        }
    }
}

fn poll_finished_join_handle<T>(
    mut handle: JoinHandle<T>,
) -> Option<Result<T, tokio::task::JoinError>> {
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

    fn noop_clone(_: *const ()) -> RawWaker {
        RawWaker::new(std::ptr::null(), &VTABLE)
    }
    fn noop(_: *const ()) {}
    static VTABLE: RawWakerVTable = RawWakerVTable::new(noop_clone, noop, noop, noop);

    let raw = RawWaker::new(std::ptr::null(), &VTABLE);
    let waker = unsafe { Waker::from_raw(raw) };
    let mut cx = Context::from_waker(&waker);
    match Pin::new(&mut handle).poll(&mut cx) {
        Poll::Ready(res) => Some(res),
        Poll::Pending => None,
    }
}

fn is_preferred_spray_candidate(addr: &SocketAddr) -> bool {
    match addr.ip() {
        IpAddr::V4(ip) => {
            !ip.is_private()
                && !ip.is_link_local()
                && !ip.is_loopback()
                && !ip.is_unspecified()
                && !ip.is_broadcast()
                && !ip.is_multicast()
        }
        IpAddr::V6(ip) => !ip.is_loopback() && !ip.is_unspecified() && !ip.is_multicast(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::magic::response_for;
    use crate::modes::build_mode9_responder_targets_with_window;

    fn empty_mode_plan() -> ModePlan {
        ModePlan {
            mode: 2,
            handler: "test".to_string(),
            socket_count: 0,
            targets: Vec::new(),
            random_ports: Vec::new(),
            predicted_ports: Vec::new(),
            repost_ms: RETRY_SHORT_MS,
            retry_ms: RETRY_SHORT_MS,
            rotate_ms: 0,
            sleep_before_ms: 0,
            fallback: None,
            fallback_mode: None,
            fallback_after_ms: None,
            remote_ips: Vec::new(),
            local_ip: "0.0.0.0".to_string(),
            local_nat: crate::constants::NAT_CONE,
            remote_nat: NAT_LINEAR_SYMMETRIC,
            port_step: 4,
            epoch: 0,
            note: String::new(),
            variants: None,
        }
    }

    #[test]
    fn dense_large_step_targets_prioritizes_public_wan_over_higher_port_lan() {
        let wan: SocketAddr = "203.0.113.5:30000".parse().unwrap();
        let lan: SocketAddr = "192.168.1.50:60000".parse().unwrap();
        let mut engine = PunchEngine::new(PunchConfig {
            role: "controller".to_string(),
            local_candidates: vec!["0.0.0.0:40000".parse().unwrap()],
            remote_candidates: vec![wan, lan],
            local_nat: Some(crate::constants::NAT_CONE),
            remote_nat: Some(NAT_LINEAR_SYMMETRIC),
            port_step: 4,
            dense_large_step_window: 32,
            target_all_remote_candidates: true,
            ..PunchConfig::default()
        });
        engine.local_nat = Some(crate::constants::NAT_CONE);
        engine.remote_nat = Some(NAT_LINEAR_SYMMETRIC);
        engine.port_step = 4;

        let mut plan = empty_mode_plan();
        engine.merge_target_all_remote(&mut plan);
        engine.merge_dense_large_step_targets(&mut plan);

        // Dense spray must target ports around the public WAN candidate (203.0.113.5:30000).
        assert!(plan.targets.contains(&("203.0.113.5".to_string(), 30001)));
        assert!(plan.targets.contains(&("203.0.113.5".to_string(), 30032)));
        assert!(plan.targets.contains(&("203.0.113.5".to_string(), 29999)));

        // Direct LAN candidate is preserved for same-LAN racing, but NOT sprayed around 60000.
        assert!(plan.targets.contains(&("192.168.1.50".to_string(), 60000)));
        assert!(!plan.targets.contains(&("192.168.1.50".to_string(), 60001)));
        assert!(!plan.targets.contains(&("192.168.1.50".to_string(), 59999)));
    }

    #[test]
    fn dense_large_step_targets_falls_back_to_private_when_all_private() {
        let lan1: SocketAddr = "192.168.1.50:30000".parse().unwrap();
        let lan2: SocketAddr = "10.0.0.5:40000".parse().unwrap();
        let mut engine = PunchEngine::new(PunchConfig {
            role: "controller".to_string(),
            local_candidates: vec!["0.0.0.0:40000".parse().unwrap()],
            remote_candidates: vec![lan1, lan2],
            local_nat: Some(crate::constants::NAT_CONE),
            remote_nat: Some(NAT_LINEAR_SYMMETRIC),
            port_step: 4,
            dense_large_step_window: 16,
            target_all_remote_candidates: true,
            ..PunchConfig::default()
        });
        engine.local_nat = Some(crate::constants::NAT_CONE);
        engine.remote_nat = Some(NAT_LINEAR_SYMMETRIC);
        engine.port_step = 4;

        let mut plan = empty_mode_plan();
        engine.merge_dense_large_step_targets(&mut plan);

        assert!(plan.targets.contains(&("10.0.0.5".to_string(), 40001)));
        assert!(plan.targets.contains(&("10.0.0.5".to_string(), 40016)));
    }

    #[tokio::test]
    async fn response_magic_promotes_confirmed_pair_to_index_zero() {
        let sock_unconfirmed = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let sock_confirmed = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let peer_a: SocketAddr = "127.0.0.1:41001".parse().unwrap();
        let peer_b: SocketAddr = "127.0.0.1:41002".parse().unwrap();

        let mut engine = PunchEngine::new(PunchConfig {
            role: "controller".to_string(),
            local_candidates: vec![sock_unconfirmed.local_addr().unwrap()],
            remote_candidates: vec![peer_a, peer_b],
            establish_on_request: false,
            stop_on_established: false,
            ..PunchConfig::default()
        });

        // Earlier unconfirmed REQUEST_MAGIC arrives on sock_unconfirmed.
        engine
            .handle_packet(&sock_unconfirmed, &REQUEST_MAGIC, peer_a)
            .await;
        assert_eq!(engine.established_pairs.len(), 1);
        assert_eq!(engine.established_pairs[0].1, peer_a);
        assert_eq!(engine.peer_addr, None);

        // Confirmed RESPONSE_MAGIC arrives on sock_confirmed -> must jump to index 0.
        let resp_magic = response_for(&REQUEST_MAGIC).unwrap();
        engine
            .handle_packet(&sock_confirmed, &resp_magic, peer_b)
            .await;
        assert_eq!(engine.established_pairs.len(), 2);
        assert_eq!(engine.established_pairs[0].1, peer_b);
        assert!(Arc::ptr_eq(&engine.established_pairs[0].0, &sock_confirmed));
        assert_eq!(engine.established_pairs[1].1, peer_a);
        assert_eq!(engine.peer_addr, Some(peer_b));
        assert!(engine.established);

        // Re-confirming peer_a promotes it cleanly without duplicating.
        engine
            .handle_packet(&sock_unconfirmed, &resp_magic, peer_a)
            .await;
        assert_eq!(engine.established_pairs.len(), 2);
        assert_eq!(engine.established_pairs[0].1, peer_a);
        assert_eq!(engine.established_pairs[1].1, peer_b);
        assert_eq!(engine.peer_addr, Some(peer_a));
    }

    #[test]
    fn mode5_never_merges_dense_and_caps_targets_at_five() {
        let remotes: Vec<SocketAddr> = vec![
            "192.168.1.10:50001".parse().unwrap(),
            "192.168.1.11:50002".parse().unwrap(),
            "192.168.1.12:50003".parse().unwrap(),
            "203.0.113.10:30001".parse().unwrap(),
            "203.0.113.11:30002".parse().unwrap(),
            "203.0.113.12:30003".parse().unwrap(),
            "198.51.100.20:40001".parse().unwrap(),
        ];
        let mut engine = PunchEngine::new(PunchConfig {
            role: "responder".to_string(),
            local_candidates: vec!["0.0.0.0:40000".parse().unwrap()],
            remote_candidates: remotes,
            local_nat: Some(NAT_RANDOM_SYMMETRIC),
            remote_nat: Some(crate::constants::NAT_CONE),
            port_step: 4,
            dense_large_step_window: 64,
            target_all_remote_candidates: true,
            fidelity: false,
            ..PunchConfig::default()
        });
        engine.local_nat = Some(NAT_RANDOM_SYMMETRIC);
        engine.remote_nat = Some(crate::constants::NAT_CONE);
        engine.port_step = 4;

        let mut plan = empty_mode_plan();
        plan.mode = 5;
        plan.socket_count = 150;
        plan.remote_nat = crate::constants::NAT_CONE;
        plan.targets = vec![("203.0.113.10".to_string(), 30001)];

        engine.merge_target_all_remote(&mut plan);
        engine.merge_dense_large_step_targets(&mut plan);

        assert!(
            plan.targets.len() <= MAX_MODE5_PUBLIC_TARGETS,
            "got {} targets",
            plan.targets.len()
        );
        assert_eq!(plan.targets.len(), MAX_MODE5_PUBLIC_TARGETS);
        // Public/WAN candidates must be preferred before private LAN candidates.
        assert_eq!(plan.targets[0], ("203.0.113.10".to_string(), 30001));
        assert_eq!(plan.targets[1], ("203.0.113.11".to_string(), 30002));
        // Must NOT contain any dense neighbor ports.
        assert!(!plan.targets.contains(&("203.0.113.10".to_string(), 30002)));
        assert!(!plan.targets.contains(&("198.51.100.20".to_string(), 40002)));

        // Also verify socket_count > 0 blocks dense expansion even when remote is Symmetric.
        engine.remote_nat = Some(NAT_LINEAR_SYMMETRIC);
        plan.remote_nat = NAT_LINEAR_SYMMETRIC;
        let before = plan.targets.clone();
        engine.merge_dense_large_step_targets(&mut plan);
        assert_eq!(plan.targets, before);
    }

    #[tokio::test]
    async fn mode4_spray_uses_at_most_two_primary_sockets_for_full_target_list() {
        let mut candidate_sockets = Vec::new();
        let mut local_candidates = Vec::new();
        for _ in 0..5 {
            let s = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
                .await
                .unwrap();
            local_candidates.push(s.local_addr().unwrap());
            candidate_sockets.push(s);
        }
        let known_remote: SocketAddr = "127.0.0.1:45000".parse().unwrap();
        let mut engine = PunchEngine::new(PunchConfig {
            role: "controller".to_string(),
            local_candidates,
            remote_candidates: vec![known_remote],
            punch_all_candidates: true,
            ..PunchConfig::default()
        });
        engine.candidate_sockets = candidate_sockets.clone();
        engine.primary = Some(Arc::clone(&candidate_sockets[0]));
        engine.rebuild_socket_list();

        let targets: Vec<SocketAddr> = (50_000u16..50_500u16)
            .map(|p| SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), p))
            .collect();
        let senders = engine.ordered_senders();
        let now = Instant::now();
        engine.enqueue_spray_sends(0, &targets, &senders, now);

        // Expect 2 * 500 = 1000 spray entries on primary 2 sockets + 5 known remote entries on all 5 sockets.
        assert_eq!(engine.pace_queue.len(), 2 * 500 + 5);
        assert!(engine.next_pace_at.is_some());

        let mut per_sock_counts: HashMap<*const UdpSocket, usize> = HashMap::new();
        for (sock, _) in &engine.pace_queue {
            *per_sock_counts.entry(Arc::as_ptr(sock)).or_default() += 1;
        }
        assert_eq!(per_sock_counts[&Arc::as_ptr(&candidate_sockets[0])], 501);
        assert_eq!(per_sock_counts[&Arc::as_ptr(&candidate_sockets[1])], 501);
        for s in &candidate_sockets[2..] {
            assert_eq!(per_sock_counts[&Arc::as_ptr(s)], 1);
        }
    }

    #[tokio::test]
    async fn pace_queue_drains_four_packets_per_tick() {
        let sender = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let receiver = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let recv_addr = receiver.local_addr().unwrap();

        let mut engine = PunchEngine::new(PunchConfig {
            role: "controller".to_string(),
            local_candidates: vec![sender.local_addr().unwrap()],
            remote_candidates: vec![recv_addr],
            time_scale: 1.0,
            ..PunchConfig::default()
        });
        for _ in 0..10 {
            engine
                .pace_queue
                .push_back((Arc::clone(&sender), recv_addr));
        }

        let t0 = Instant::now();
        let sent1 = engine.drain_pace_queue(t0).await;
        assert_eq!(sent1, 8);
        assert_eq!(engine.pace_queue.len(), 2);
        assert!(engine.next_pace_at.unwrap() >= t0 + Duration::from_millis(10));

        let t1 = t0 + Duration::from_millis(10);
        let sent2 = engine.drain_pace_queue(t1).await;
        assert_eq!(sent2, 2);
        assert!(engine.pace_queue.is_empty());
        assert!(engine.next_pace_at.is_none());
        assert_eq!(engine.stats.sent_requests, 10);
    }

    #[tokio::test]
    async fn mode5_rotates_extra_sockets_after_scaled_6s() {
        let cand = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let remote: SocketAddr = "127.0.0.1:46000".parse().unwrap();

        let mut engine = PunchEngine::new(PunchConfig {
            role: "responder".to_string(),
            local_candidates: vec![cand.local_addr().unwrap()],
            remote_candidates: vec![remote],
            time_scale: 0.005, // 6000ms -> 30ms
            fidelity: false,
            ..PunchConfig::default()
        });
        engine.candidate_sockets = vec![Arc::clone(&cand)];
        engine.primary = Some(Arc::clone(&cand));
        engine.rebuild_socket_list();

        let mut plan = empty_mode_plan();
        plan.mode = 5;
        plan.socket_count = 4;
        plan.targets = vec![("127.0.0.1".to_string(), 46000)];
        plan.repost_ms = 60_000;

        let t0 = Instant::now();
        engine.activate_plan(plan, t0, 0).await;
        assert_eq!(engine.extras.len(), 4);
        assert!(engine.next_rotate_at.is_some());
        let old_extra_ptrs: HashSet<*const UdpSocket> =
            engine.extras.iter().map(Arc::as_ptr).collect();

        // Seed a stale queued send on an old extra socket.
        let stale_sock = Arc::clone(&engine.extras[0]);
        engine.pace_queue.push_back((stale_sock, remote));

        // Fire rotation timer.
        let t_rotate = engine.next_rotate_at.unwrap();
        engine.run_due_timers(t_rotate).await;

        assert_eq!(engine.extras.len(), 4);
        assert!(engine
            .extras
            .iter()
            .all(|s| !old_extra_ptrs.contains(&Arc::as_ptr(s))));
        assert!(engine
            .pace_queue
            .iter()
            .all(|(s, _)| !old_extra_ptrs.contains(&Arc::as_ptr(s))));
        // Candidate socket must remain intact.
        assert_eq!(engine.candidate_sockets.len(), 1);
        assert!(Arc::ptr_eq(&engine.candidate_sockets[0], &cand));
        assert!(engine.next_rotate_at.is_some());
    }

    #[tokio::test]
    async fn learned_target_inserted_at_front_of_targets_and_pace_queue() {
        let sock = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let existing: SocketAddr = "127.0.0.1:47000".parse().unwrap();
        let learned: SocketAddr = "127.0.0.1:47001".parse().unwrap();

        let mut engine = PunchEngine::new(PunchConfig {
            role: "controller".to_string(),
            local_candidates: vec![sock.local_addr().unwrap()],
            remote_candidates: vec![existing],
            fidelity: false,
            ..PunchConfig::default()
        });
        engine.candidate_sockets = vec![Arc::clone(&sock)];
        engine.primary = Some(Arc::clone(&sock));
        engine.rebuild_socket_list();

        let mut plan = empty_mode_plan();
        plan.targets = vec![("127.0.0.1".to_string(), 47000)];
        engine.plan = Some(plan);
        engine.pace_queue.push_back((Arc::clone(&sock), existing));

        engine.inject_learned_target(learned);
        assert_eq!(
            engine.plan.as_ref().unwrap().targets[0],
            ("127.0.0.1".to_string(), 47001)
        );
        assert_eq!(engine.pace_queue.front().unwrap().1, learned);
        assert_eq!(engine.pace_queue.len(), 2);
        assert!(engine.next_pace_at.is_some());

        // Injecting again must not duplicate.
        engine.inject_learned_target(learned);
        assert_eq!(engine.plan.as_ref().unwrap().targets.len(), 2);
        assert_eq!(engine.pace_queue.len(), 2);
    }

    #[tokio::test]
    async fn mode9_non_fidelity_initiator_uses_150_sockets_focused_targets_and_6s_rotation() {
        let cand = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let remotes: Vec<SocketAddr> = vec![
            "192.168.1.20:50001".parse().unwrap(),
            "203.0.113.10:58886".parse().unwrap(),
            "203.0.113.10:58890".parse().unwrap(),
            "203.0.113.10:58907".parse().unwrap(),
            "203.0.113.11:58910".parse().unwrap(),
            "203.0.113.12:58915".parse().unwrap(),
            "198.51.100.5:40000".parse().unwrap(),
        ];

        let mut engine = PunchEngine::new(PunchConfig {
            role: "controller".to_string(),
            local_candidates: vec![cand.local_addr().unwrap()],
            remote_candidates: remotes,
            local_nat: Some(NAT_RANDOM_SYMMETRIC),
            remote_nat: Some(NAT_RANDOM_SYMMETRIC),
            dense_large_step_window: 128,
            target_all_remote_candidates: true,
            time_scale: 0.005, // 6000ms -> 30ms
            fidelity: false,
            seed: Some(42),
            ..PunchConfig::default()
        });
        engine.local_nat = Some(NAT_RANDOM_SYMMETRIC);
        engine.remote_nat = Some(NAT_RANDOM_SYMMETRIC);
        engine.candidate_sockets = vec![Arc::clone(&cand)];
        engine.primary = Some(Arc::clone(&cand));
        engine.rebuild_socket_list();

        let plan = engine.build_plan(9, 0, false);
        assert_eq!(plan.socket_count, 200);
        assert_eq!(plan.rotate_ms, 3_000);
        assert_eq!(plan.targets.len(), NON_FIDELITY_MODE9_MAX_INITIATOR_TARGETS);
        // Public WAN candidates preferred (distinct blocks preserved); never dense-expanded.
        assert!(!plan.targets.iter().any(|(ip, _)| ip == "192.168.1.20"));
        assert!(!plan.targets.contains(&("203.0.113.10".to_string(), 58887)));

        // Activate a scaled-down rotation test plan verifying Mode 9 actually rotates extras.
        let mut rot_plan = plan;
        rot_plan.socket_count = 4;
        rot_plan.repost_ms = 60_000;
        let t0 = Instant::now();
        engine.activate_plan(rot_plan, t0, 0).await;
        assert!(engine.next_rotate_at.is_some());
        let old_extra_ptrs: HashSet<usize> = engine
            .extras
            .iter()
            .map(|s| Arc::as_ptr(s) as usize)
            .collect();

        let t_rotate = engine.next_rotate_at.unwrap();
        engine.run_due_timers(t_rotate).await;
        assert!(engine
            .extras
            .iter()
            .all(|s| !old_extra_ptrs.contains(&(Arc::as_ptr(s) as usize))));
        assert!(engine.next_rotate_at.is_some());
    }

    #[tokio::test]
    async fn mode9_non_fidelity_initiator_covers_responder_cluster_window_with_bounded_volume() {
        let base_port: u16 = 47050;
        let remotes: Vec<SocketAddr> = vec![
            format!("203.0.113.10:{}", base_port - 10).parse().unwrap(),
            format!("203.0.113.10:{base_port}").parse().unwrap(),
        ];

        let mut engine = PunchEngine::new(PunchConfig {
            role: "controller".to_string(),
            local_candidates: vec!["127.0.0.1:0".parse().unwrap()],
            remote_candidates: remotes,
            local_nat: Some(NAT_RANDOM_SYMMETRIC),
            remote_nat: Some(NAT_RANDOM_SYMMETRIC),
            fidelity: false,
            seed: Some(123),
            ..PunchConfig::default()
        });
        engine.local_nat = Some(NAT_RANDOM_SYMMETRIC);
        engine.remote_nat = Some(NAT_RANDOM_SYMMETRIC);

        let plan = engine.build_plan(9, 0, false);
        assert_eq!(plan.socket_count, 200);
        assert_eq!(plan.rotate_ms, 3_000);

        // Simulate 201 sockets (1 primary + 200 extras) without binding 200 OS sockets in unit test.
        let dummy_sock = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let senders: Vec<Arc<UdpSocket>> = (0..201).map(|_| Arc::clone(&dummy_sock)).collect();
        let targets = PunchEngine::parse_plan_targets(&plan);

        let now = Instant::now();
        engine.enqueue_mode9_initiator_sends(&targets, &senders, now);

        // Total per-cycle packet count: 3 passes across 200 sockets + <= 6 direct STUN probes (~602-606).
        assert!(
            engine.pace_queue.len() <= 650,
            "Mode 9 initiator packet volume too high: {}",
            engine.pace_queue.len()
        );
        assert!(
            engine.pace_queue.len() >= 600,
            "Mode 9 initiator packet volume unexpectedly low (expected 3 passes = ~600-606): {}",
            engine.pace_queue.len()
        );

        let sent_ports: HashSet<u16> = engine
            .pace_queue
            .iter()
            .map(|(_, addr)| addr.port())
            .collect();
        // Both observed STUN ports are covered.
        assert!(sent_ports.contains(&(base_port - 10)));
        assert!(sent_ports.contains(&base_port));
        // Entire centered symmetric window [center - 128 ..= center + 128] is covered across 200 sockets.
        let center = port_block_center(base_port - 10, base_port);
        for port in (center - 128)..=(center + 128) {
            assert!(
                sent_ports.contains(&port),
                "Mode 9 initiator missed centered clustered port {port} (center={center})"
            );
        }
    }

    #[tokio::test]
    async fn mode9_non_fidelity_initiator_distributes_across_two_distant_port_blocks_without_pass0_burn() {
        let remotes: Vec<SocketAddr> = vec![
            "203.0.113.10:15363".parse().unwrap(),
            "203.0.113.10:15558".parse().unwrap(),
            "203.0.113.10:60400".parse().unwrap(),
            "203.0.113.10:60608".parse().unwrap(),
        ];

        let cand0 = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let cand1 = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let mut engine = PunchEngine::new(PunchConfig {
            role: "controller".to_string(),
            local_candidates: vec![cand0.local_addr().unwrap(), cand1.local_addr().unwrap()],
            remote_candidates: remotes,
            local_nat: Some(NAT_RANDOM_SYMMETRIC),
            remote_nat: Some(NAT_RANDOM_SYMMETRIC),
            fidelity: false,
            seed: Some(321),
            ..PunchConfig::default()
        });
        engine.local_nat = Some(NAT_RANDOM_SYMMETRIC);
        engine.remote_nat = Some(NAT_RANDOM_SYMMETRIC);
        engine.candidate_sockets = vec![Arc::clone(&cand0), Arc::clone(&cand1)];
        engine.primary = Some(Arc::clone(&cand0));

        let plan = engine.build_plan(9, 0, false);
        assert_eq!(plan.socket_count, 200);
        assert_eq!(plan.rotate_ms, 3_000);
        // Both distant port blocks must be preserved in initiator targets.
        assert!(plan.targets.contains(&("203.0.113.10".to_string(), 15558)));
        assert!(plan.targets.contains(&("203.0.113.10".to_string(), 60608)));

        let extra_dummy = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        engine.extras = (0..200).map(|_| Arc::clone(&extra_dummy)).collect();
        let senders = engine.ordered_senders();
        let targets = PunchEngine::parse_plan_targets(&plan);

        let now = Instant::now();
        engine.enqueue_mode9_initiator_sends(&targets, &senders, now);

        // Bounded per-cycle volume (<= 650 packets; ~606 expected for 2 blocks).
        assert!(
            engine.pace_queue.len() <= 650,
            "Mode 9 multi-block initiator packet volume too high: {}",
            engine.pace_queue.len()
        );

        // Must NOT burn 200 packets on a single STUN target in Pass 0:
        // count how many packets go to the top STUN target 60608.
        let hits_to_60608 = engine
            .pace_queue
            .iter()
            .filter(|(_, addr)| addr.port() == 60608)
            .count();
        assert!(
            hits_to_60608 <= 10,
            "Mode 9 initiator burned too many packets on single STUN target 60608: {hits_to_60608}"
        );

        // Earliest packets after the <= 6 direct STUN probes must hit both blocks near their centers.
        let center_lo = port_block_center(15363, 15558); // 15460
        let center_hi = port_block_center(60400, 60608); // 60504
        let early_ports: HashSet<u16> = engine
            .pace_queue
            .iter()
            .take(16)
            .map(|(_, addr)| addr.port())
            .collect();
        assert!(early_ports.contains(&center_hi));
        assert!(early_ports.contains(&center_lo));
        assert!(early_ports.contains(&(center_hi + 1)) || early_ports.contains(&(center_hi - 1)));
        assert!(early_ports.contains(&(center_lo + 1)) || early_ports.contains(&(center_lo - 1)));

        // Full [center - 128 ..= center + 128] window covered for BOTH distant blocks.
        let sent_ports: HashSet<u16> = engine
            .pace_queue
            .iter()
            .map(|(_, addr)| addr.port())
            .collect();
        for center in [center_lo, center_hi] {
            for port in (center - 128)..=(center + 128) {
                assert!(
                    sent_ports.contains(&port),
                    "Mode 9 multi-block initiator missed port {port} around center {center}"
                );
            }
        }
    }

    #[tokio::test]
    async fn mode9_responder_uses_4_persistent_sockets_within_repost_budget() {
        let mut prebound = Vec::new();
        let mut local_candidates = Vec::new();
        for _ in 0..2 {
            let s = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
                .await
                .unwrap();
            local_candidates.push(s.local_addr().unwrap());
            prebound.push(s);
        }
        let remotes: Vec<SocketAddr> = vec![
            "203.0.113.10:47007".parse().unwrap(),
            "203.0.113.10:47059".parse().unwrap(),
            "203.0.113.10:47111".parse().unwrap(),
        ];

        let mut engine = PunchEngine::new(PunchConfig {
            role: "controlled".to_string(),
            local_candidates,
            remote_candidates: remotes,
            local_nat: Some(NAT_RANDOM_SYMMETRIC),
            remote_nat: Some(NAT_RANDOM_SYMMETRIC),
            fidelity: false,
            seed: Some(404),
            ..PunchConfig::default()
        });
        engine.local_nat = Some(NAT_RANDOM_SYMMETRIC);
        engine.remote_nat = Some(NAT_RANDOM_SYMMETRIC);
        engine.candidate_sockets = prebound.clone();
        engine.primary = Some(Arc::clone(&prebound[0]));
        engine.ensure_extra_sockets(NON_FIDELITY_MODE9_RESPONDER_SOCKETS, true)
            .await;

        let plan = engine.build_plan(9, 0, false);
        assert_eq!(plan.socket_count, NON_FIDELITY_MODE9_RESPONDER_SOCKETS);
        assert_eq!(plan.rotate_ms, 0);
        assert_eq!(
            plan.targets.len(),
            crate::modes::NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT
        );

        let random_len = plan.random_ports.len();
        let targets = PunchEngine::parse_plan_targets(&plan);
        let senders = engine.ordered_senders();

        let now = Instant::now();
        engine.enqueue_mode9_responder_sends(&targets, random_len, &senders, now);

        // Total packets per round: 4 * 192 clustered + 160 random = 928 <= 1,900 (~1.16s at 800 pps).
        assert!(
            engine.pace_queue.len() <= 1_900,
            "Mode 9 responder volume exceeded 1,900 pkts/round: {}",
            engine.pace_queue.len()
        );
        assert_eq!(
            engine.pace_queue.len(),
            4 * NON_FIDELITY_MODE9_RESPONDER_CLUSTER_PORTS + random_len
        );

        // Exactly 4 distinct persistent sockets used, starting with prebound candidate_sockets.
        let mut distinct_socks = HashSet::new();
        for (sock, _) in &engine.pace_queue {
            distinct_socks.insert(Arc::as_ptr(sock));
        }
        assert_eq!(distinct_socks.len(), 4);
        assert!(distinct_socks.contains(&Arc::as_ptr(&prebound[0])));
        assert!(distinct_socks.contains(&Arc::as_ptr(&prebound[1])));

        // Target-first interleaving: the first 4 packets all probe targets[0] across 4 distinct sockets.
        let first_target = targets[0];
        let first4_socks: HashSet<*const UdpSocket> = engine
            .pace_queue
            .iter()
            .take(4)
            .map(|(s, t)| {
                assert_eq!(*t, first_target, "expected target-first interleaving");
                Arc::as_ptr(s)
            })
            .collect();
        assert_eq!(first4_socks.len(), 4);

        // Tier 3 random tail is sent on 1 socket only (last persistent socket).
        let tail_socks: HashSet<*const UdpSocket> = engine
            .pace_queue
            .iter()
            .skip(4 * NON_FIDELITY_MODE9_RESPONDER_CLUSTER_PORTS)
            .map(|(s, _)| Arc::as_ptr(s))
            .collect();
        assert_eq!(tail_socks.len(), 1);
    }

    #[tokio::test]
    async fn mode9_centered_windows_cover_tight_block_without_upper_overshoot() {
        // 1) Responder Tier 2: Android 5G tight block 47007..47111 -> center 47059 -> 100% coverage.
        let mut rng = StdPortRng::from_seed(2028);
        let android_block = vec![
            ("203.0.113.20".to_string(), 47007u16),
            ("203.0.113.20".to_string(), 47052u16),
            ("203.0.113.20".to_string(), 47111u16),
        ];
        let (resp_targets, resp_random) =
            build_mode9_responder_targets_with_window(&android_block, 0, &mut rng);
        let clustered_len = resp_targets.len() - resp_random.len();
        let clustered_ports: HashSet<u16> = resp_targets[..clustered_len]
            .iter()
            .map(|(_, p)| *p)
            .collect();
        assert_eq!(clustered_len, NON_FIDELITY_MODE9_RESPONDER_CLUSTER_PORTS);
        for port in 47007u16..=47111u16 {
            assert!(
                clustered_ports.contains(&port),
                "responder Tier 2 missed port {port} in tight block 47007..=47111"
            );
        }
        // Symmetric around center 47059: should NOT overshoot wildly upward (> 47160).
        let max_clustered = *clustered_ports.iter().max().unwrap();
        let min_clustered = *clustered_ports.iter().min().unwrap();
        assert!(
            max_clustered <= 47160 && min_clustered <= 46970,
            "responder Tier 2 window not centered: min={min_clustered} max={max_clustered}"
        );

        // 2) Initiator: port 60500 near upper edge gets balanced downward coverage [60372..=60628].
        let remotes: Vec<SocketAddr> = vec!["203.0.113.30:60500".parse().unwrap()];
        let mut engine = PunchEngine::new(PunchConfig {
            role: "controller".to_string(),
            local_candidates: vec!["127.0.0.1:0".parse().unwrap()],
            remote_candidates: remotes,
            local_nat: Some(NAT_RANDOM_SYMMETRIC),
            remote_nat: Some(NAT_RANDOM_SYMMETRIC),
            fidelity: false,
            seed: Some(909),
            ..PunchConfig::default()
        });
        engine.local_nat = Some(NAT_RANDOM_SYMMETRIC);
        engine.remote_nat = Some(NAT_RANDOM_SYMMETRIC);
        let plan = engine.build_plan(9, 0, false);
        let dummy_sock = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let senders: Vec<Arc<UdpSocket>> = (0..201).map(|_| Arc::clone(&dummy_sock)).collect();
        let targets = PunchEngine::parse_plan_targets(&plan);

        engine.enqueue_mode9_initiator_sends(&targets, &senders, Instant::now());
        assert!(engine.pace_queue.len() <= 650);

        let init_ports: HashSet<u16> = engine.pace_queue.iter().map(|(_, a)| a.port()).collect();
        let below = init_ports.iter().filter(|&&p| p < 60500).count();
        let above = init_ports.iter().filter(|&&p| p > 60500).count();
        assert_eq!(below, 128, "initiator must probe 128 ports below 60500");
        assert_eq!(above, 128, "initiator must probe 128 ports above 60500");
        assert!(init_ports.contains(&(60500 - 128)));
        assert!(init_ports.contains(&(60500 + 128)));
    }

    #[tokio::test]
    async fn mode9_rotation_skips_clearing_extras_when_established_pairs_non_empty() {
        let cand = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let remote: SocketAddr = "127.0.0.1:46100".parse().unwrap();

        let mut engine = PunchEngine::new(PunchConfig {
            role: "controller".to_string(),
            local_candidates: vec![cand.local_addr().unwrap()],
            remote_candidates: vec![remote],
            local_nat: Some(NAT_RANDOM_SYMMETRIC),
            remote_nat: Some(NAT_RANDOM_SYMMETRIC),
            time_scale: 0.005,
            fidelity: false,
            ..PunchConfig::default()
        });
        engine.local_nat = Some(NAT_RANDOM_SYMMETRIC);
        engine.remote_nat = Some(NAT_RANDOM_SYMMETRIC);
        engine.candidate_sockets = vec![Arc::clone(&cand)];
        engine.primary = Some(Arc::clone(&cand));
        engine.rebuild_socket_list();

        let mut plan = engine.build_plan(9, 0, false);
        plan.socket_count = 4;
        plan.repost_ms = 60_000;

        let t0 = Instant::now();
        engine.activate_plan(plan, t0, 0).await;
        assert_eq!(engine.extras.len(), 4);
        assert!(engine.next_rotate_at.is_some());

        // Simulate receiving REQUEST_MAGIC on extras[1] (recorded candidate pair, not yet confirmed).
        let hit_sock = Arc::clone(&engine.extras[1]);
        let old_extra_ptrs: Vec<*const UdpSocket> = engine.extras.iter().map(Arc::as_ptr).collect();
        engine.record_established_pair(&hit_sock, remote);
        assert!(!engine.established_pairs.is_empty());
        assert!(!engine.established);

        // Fire rotation timer while candidate pair is < 400ms old: extras MUST NOT be destroyed!
        let t_rotate = engine.next_rotate_at.unwrap();
        engine.run_due_timers(t_rotate).await;

        let mid_extra_ptrs: Vec<*const UdpSocket> = engine.extras.iter().map(Arc::as_ptr).collect();
        assert_eq!(
            mid_extra_ptrs, old_extra_ptrs,
            "rotation must defer while last_candidate_pair_at is < 400ms ago"
        );
        assert!(engine.next_rotate_at.is_some());

        // Once >= 400ms has elapsed without completing bidirectional establishment,
        // rotation MUST resume normally instead of freezing permanently!
        engine.last_candidate_pair_at =
            Some(Instant::now() - Duration::from_millis(ROTATE_CANDIDATE_GRACE_MS + 50));
        let t_rotate2 = engine.next_rotate_at.unwrap();
        engine.run_due_timers(t_rotate2).await;

        let new_extra_ptrs: Vec<*const UdpSocket> = engine.extras.iter().map(Arc::as_ptr).collect();
        assert!(
            new_extra_ptrs
                .iter()
                .all(|ptr| !old_extra_ptrs.contains(ptr)),
            "rotation must resume once >= 400ms has elapsed since last_candidate_pair_at"
        );
        assert!(engine.next_rotate_at.is_some());
    }

    #[tokio::test]
    async fn mode3_non_fidelity_falls_back_to_mode5_at_1500ms_and_binds_immediately() {
        let cand = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let remote: SocketAddr = "127.0.0.1:46200".parse().unwrap();

        let mut engine = PunchEngine::new(PunchConfig {
            role: "controller".to_string(),
            local_candidates: vec![cand.local_addr().unwrap()],
            remote_candidates: vec![remote],
            local_nat: Some(NAT_LINEAR_SYMMETRIC),
            remote_nat: Some(crate::constants::NAT_CONE),
            time_scale: 0.005, // 1500ms -> 7.5ms
            fidelity: false,
            seed: Some(55),
            ..PunchConfig::default()
        });
        engine.local_nat = Some(NAT_LINEAR_SYMMETRIC);
        engine.remote_nat = Some(crate::constants::NAT_CONE);
        engine.candidate_sockets = vec![Arc::clone(&cand)];
        engine.primary = Some(Arc::clone(&cand));
        engine.rebuild_socket_list();

        let mut plan = engine.build_plan(3, 0, false);
        assert_eq!(plan.mode, 3);
        assert_eq!(plan.fallback_after_ms, Some(1_500));
        assert_eq!(plan.sleep_before_ms, 0);
        let fb = plan.fallback.as_mut().expect("mode 3 fallback to mode 5");
        assert_eq!(fb.mode, 5);
        assert_eq!(fb.socket_count, crate::constants::MODE_5_LOCAL_SOCKETS);
        assert_eq!(fb.sleep_before_ms, 0);
        // Scale down socket_count in unit test so we don't bind 150 OS sockets here.
        fb.socket_count = 6;

        let t0 = Instant::now();
        engine.activate_plan(plan, t0, 0).await;
        assert!(engine.extras.is_empty());
        assert_eq!(engine.fallback_at, Some(t0 + engine.scaled_ms(1_500)));

        // Fire fallback timer at t = 1.5s: Mode 5 activates, binds extra sockets, and sends immediately.
        let t_fb = engine.fallback_at.unwrap();
        engine.run_due_timers(t_fb).await;
        assert_eq!(engine.plan.as_ref().map(|p| p.mode), Some(5));
        assert_eq!(engine.extras.len(), 6);
        assert!(engine.pending_extra_sockets.is_none());
        assert!(engine.stats.sent_requests > 0);
        assert!(engine.next_rotate_at.is_some());
    }

    #[tokio::test]
    async fn mode678_non_fidelity_engine_uses_unified_200x8_and_600pkt_initiator_passes() {
        let remotes: Vec<SocketAddr> = vec![
            "203.0.113.10:47000".parse().unwrap(),
            "203.0.113.10:47004".parse().unwrap(),
            "203.0.113.10:47008".parse().unwrap(),
        ];
        let dummy_sock = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let senders: Vec<Arc<UdpSocket>> = (0..201).map(|_| Arc::clone(&dummy_sock)).collect();

        for mode in [6, 7, 8] {
            let mut init_engine = PunchEngine::new(PunchConfig {
                role: "controller".to_string(),
                local_candidates: vec!["127.0.0.1:0".parse().unwrap()],
                remote_candidates: remotes.clone(),
                local_nat: Some(NAT_LINEAR_SYMMETRIC),
                remote_nat: Some(NAT_LINEAR_SYMMETRIC),
                port_step: 4,
                fidelity: false,
                seed: Some(777),
                ..PunchConfig::default()
            });
            init_engine.local_nat = Some(NAT_LINEAR_SYMMETRIC);
            init_engine.remote_nat = Some(NAT_LINEAR_SYMMETRIC);
            init_engine.port_step = 4;

            let plan = init_engine.build_plan(mode, 0, false);
            assert_eq!(plan.socket_count, 200, "mode={mode}");
            assert_eq!(plan.rotate_ms, 3_000, "mode={mode}");
            if mode == 6 {
                assert!(plan.fallback.is_none());
                assert!(plan.fallback_after_ms.is_none());
            }

            let targets = PunchEngine::parse_plan_targets(&plan);
            init_engine.enqueue_mode9_initiator_sends(&targets, &senders, Instant::now());
            assert!(
                (600..=610).contains(&init_engine.pace_queue.len()),
                "mode={mode} expected ~600-606 pkts/round, got {}",
                init_engine.pace_queue.len()
            );

            // Responder check
            let mut resp_engine = PunchEngine::new(PunchConfig {
                role: "controlled".to_string(),
                local_candidates: vec!["127.0.0.1:0".parse().unwrap()],
                remote_candidates: remotes.clone(),
                local_nat: Some(NAT_LINEAR_SYMMETRIC),
                remote_nat: Some(NAT_LINEAR_SYMMETRIC),
                port_step: 4,
                dense_large_step_window: 256,
                fidelity: false,
                seed: Some(888),
                ..PunchConfig::default()
            });
            resp_engine.local_nat = Some(NAT_LINEAR_SYMMETRIC);
            resp_engine.remote_nat = Some(NAT_LINEAR_SYMMETRIC);
            resp_engine.port_step = 4;

            let resp_plan = resp_engine.build_plan(mode, 0, false);
            assert_eq!(
                resp_plan.socket_count,
                NON_FIDELITY_MODE9_RESPONDER_SOCKETS,
                "mode={mode}"
            );
            assert_eq!(resp_plan.rotate_ms, 0, "mode={mode}");
            assert_eq!(
                resp_plan.targets.len(),
                crate::modes::NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT,
                "mode={mode}"
            );
            if matches!(mode, 6 | 8) {
                assert_eq!(
                    resp_plan.targets[0],
                    ("203.0.113.10".to_string(), 47012),
                    "mode={mode} small step=4 must prepend linear prediction 47008 + 4"
                );
            }
        }
    }

    #[test]
    fn mode9_non_fidelity_responder_uses_8_sockets_and_centered_tiered_targets() {
        let base_port: u16 = 58890;
        let remote: SocketAddr = format!("203.0.113.10:{base_port}").parse().unwrap();

        let mut engine = PunchEngine::new(PunchConfig {
            role: "controlled".to_string(),
            local_candidates: vec!["0.0.0.0:40000".parse().unwrap()],
            remote_candidates: vec![remote],
            local_nat: Some(NAT_RANDOM_SYMMETRIC),
            remote_nat: Some(NAT_RANDOM_SYMMETRIC),
            dense_large_step_window: 256,
            fidelity: false,
            seed: Some(99),
            ..PunchConfig::default()
        });
        engine.local_nat = Some(NAT_RANDOM_SYMMETRIC);
        engine.remote_nat = Some(NAT_RANDOM_SYMMETRIC);

        let plan = engine.build_plan(9, 0, false);
        assert_eq!(plan.socket_count, NON_FIDELITY_MODE9_RESPONDER_SOCKETS);
        assert_eq!(plan.rotate_ms, 0);
        assert_eq!(
            plan.targets.len(),
            crate::modes::NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT
        );

        let unique: HashSet<(String, u16)> = plan.targets.iter().cloned().collect();
        assert_eq!(
            unique.len(),
            crate::modes::NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT
        );
        // Tier 1: Observed STUN port is always preserved first.
        assert_eq!(plan.targets[0], ("203.0.113.10".to_string(), base_port));
        // Tier 2: Centered symmetric clustered window [base - 95 ..= base + 95] is covered.
        for port in (base_port - 95)..=(base_port + 95) {
            assert!(
                unique.contains(&("203.0.113.10".to_string(), port)),
                "missing centered clustered port {port}"
            );
        }
        // Tier 3: Remaining 160 slots are random ports in [1024..=65535].
        assert_eq!(plan.random_ports.len(), 160);
        assert!(plan.random_ports.iter().all(|&p| p >= 1024));
    }

    #[tokio::test]
    async fn mode9_non_fidelity_responder_preserves_cluster_at_t0_and_refreshes_random_on_resend() {
        let cand = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let base_port: u16 = 58890;
        let remote: SocketAddr = format!("203.0.113.10:{base_port}").parse().unwrap();

        let mut engine = PunchEngine::new(PunchConfig {
            role: "controlled".to_string(),
            local_candidates: vec![cand.local_addr().unwrap()],
            remote_candidates: vec![remote],
            local_nat: Some(NAT_RANDOM_SYMMETRIC),
            remote_nat: Some(NAT_RANDOM_SYMMETRIC),
            dense_large_step_window: 256,
            fidelity: false,
            seed: Some(77),
            ..PunchConfig::default()
        });
        engine.local_nat = Some(NAT_RANDOM_SYMMETRIC);
        engine.remote_nat = Some(NAT_RANDOM_SYMMETRIC);
        engine.candidate_sockets = vec![Arc::clone(&cand)];
        engine.primary = Some(Arc::clone(&cand));
        engine.rebuild_socket_list();

        let plan = engine.build_plan(9, 0, false);
        let initial_targets = plan.targets.clone();
        engine.plan = Some(plan);

        // First do_send (t=0): must preserve the initial tiered target list verbatim.
        let _ = engine.do_send().await;
        assert_eq!(engine.plan.as_ref().unwrap().targets, initial_targets);
        let round1_ports: HashSet<u16> = engine
            .plan
            .as_ref()
            .unwrap()
            .random_ports
            .iter()
            .copied()
            .collect();
        assert_eq!(round1_ports.len(), 160);
        engine.pace_queue.clear();

        // Second do_send (repost_ms): keeps Tier 1 + Tier 2 intact, refreshes Tier 3 random ports.
        let _ = engine.do_send().await;
        let round2_targets = engine.plan.as_ref().unwrap().targets.clone();
        let round2_unique: HashSet<(String, u16)> = round2_targets.iter().cloned().collect();
        let round2_ports: HashSet<u16> = engine
            .plan
            .as_ref()
            .unwrap()
            .random_ports
            .iter()
            .copied()
            .collect();
        assert_eq!(
            round2_targets.len(),
            crate::modes::NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT
        );
        assert_eq!(
            round2_unique.len(),
            crate::modes::NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT
        );
        assert!(round2_unique.contains(&("203.0.113.10".to_string(), base_port)));
        for port in (base_port - 95)..=(base_port + 95) {
            assert!(
                round2_unique.contains(&("203.0.113.10".to_string(), port)),
                "round 2 missing centered clustered port {port}"
            );
        }
        assert_eq!(round2_ports.len(), round1_ports.len());
        assert_ne!(
            round1_ports, round2_ports,
            "Mode 9 responder must refresh Tier 3 random target ports on each resend cycle"
        );
    }

    #[test]
    fn mode9_fidelity_build_plan_is_unaffected_by_non_fidelity_enhancements() {
        let remote: SocketAddr = "203.0.113.10:58890".parse().unwrap();
        for role in ["controller", "controlled"] {
            let mut engine = PunchEngine::new(PunchConfig {
                role: role.to_string(),
                local_candidates: vec!["0.0.0.0:40000".parse().unwrap()],
                remote_candidates: vec![remote],
                local_nat: Some(NAT_RANDOM_SYMMETRIC),
                remote_nat: Some(NAT_RANDOM_SYMMETRIC),
                dense_large_step_window: 0,
                fidelity: true,
                seed: Some(42),
                ..PunchConfig::default()
            });
            engine.local_nat = Some(NAT_RANDOM_SYMMETRIC);
            engine.remote_nat = Some(NAT_RANDOM_SYMMETRIC);
            let plan = engine.build_plan(9, 0, true);
            assert_eq!(plan.mode, 9);
            assert_eq!(plan.socket_count, 0);
            assert_eq!(plan.rotate_ms, 0);
            assert_eq!(plan.repost_ms, RETRY_LONG_MS);
            assert_eq!(plan.targets.len(), crate::constants::MODE_7_RANDOM_COUNT);
        }
    }

    #[tokio::test]
    async fn mode9_non_fidelity_responder_resends_multiple_scans_within_16s_budget() {
        let mut prebound = Vec::new();
        let mut local_candidates = Vec::new();
        for idx in 2..5 {
            let addr: SocketAddr = format!("127.0.0.{idx}:0").parse().unwrap();
            let s = PunchEngine::bind_direct_socket(addr).await.unwrap();
            local_candidates.push(s.local_addr().unwrap());
            prebound.push(s);
        }
        // Use fixed non-ephemeral loopback ports far from the OS ephemeral range so
        // Mode 9's clustered scan cannot collide with parallel tests' 0.0.0.0 sockets.
        let remote_candidates: Vec<SocketAddr> = vec![
            "127.0.0.5:19001".parse().unwrap(),
            "127.0.0.5:19002".parse().unwrap(),
            "127.0.0.5:19003".parse().unwrap(),
        ];

        let cfg = PunchConfig {
            role: "controlled".to_string(),
            local_candidates,
            remote_candidates,
            local_nat: Some(NAT_RANDOM_SYMMETRIC),
            remote_nat: Some(NAT_RANDOM_SYMMETRIC),
            mode_override: Some(9),
            startup_delay_ms: 0,
            time_scale: 1.0,
            firewall_check: false,
            punch_all_candidates: true,
            fidelity: false,
            stop_on_established: true,
            establish_on_request: true,
            seed: Some(7),
            ..PunchConfig::default()
        };

        let mut engine = PunchEngine::new(cfg).with_prebound_sockets(prebound);
        let res = engine
            .run(Duration::from_secs(7))
            .await
            .expect("engine run");
        assert!(!res.established);
        assert!(
            res.stats.sent_requests >= 2_500,
            "Mode 9 8-socket responder must resend multiple full scans (~1,696 pkts/scan), sent={}",
            res.stats.sent_requests
        );
        assert!(
            res.stats.sent_requests < 5_500,
            "Mode 9 8-socket responder cadence must stay bounded within 3s repost budget, sent={}",
            res.stats.sent_requests
        );
    }

    #[test]
    fn dense_large_step_targets_covers_downward_40_ports() {
        let wan: SocketAddr = "203.0.113.5:58907".parse().unwrap();
        let mut engine = PunchEngine::new(PunchConfig {
            role: "controller".to_string(),
            local_candidates: vec!["0.0.0.0:40000".parse().unwrap()],
            remote_candidates: vec![wan],
            local_nat: Some(crate::constants::NAT_CONE),
            remote_nat: Some(NAT_RANDOM_SYMMETRIC),
            port_step: 4,
            dense_large_step_window: 128,
            target_all_remote_candidates: true,
            ..PunchConfig::default()
        });
        engine.local_nat = Some(crate::constants::NAT_CONE);
        engine.remote_nat = Some(NAT_RANDOM_SYMMETRIC);
        engine.port_step = 4;

        let mut plan = empty_mode_plan();
        plan.socket_count = 0;
        engine.merge_dense_large_step_targets(&mut plan);

        // back = (128 / 2).min(64) = 64 -> covers base - 40 and base - 64.
        assert!(plan
            .targets
            .contains(&("203.0.113.5".to_string(), 58907 - 40)));
        assert!(plan
            .targets
            .contains(&("203.0.113.5".to_string(), 58907 - 64)));
        assert!(plan
            .targets
            .contains(&("203.0.113.5".to_string(), 58907 + 128)));

        // Guard skipping socket_count > 0 must stay intact.
        let mut plan_multi = empty_mode_plan();
        plan_multi.socket_count = 150;
        engine.merge_dense_large_step_targets(&mut plan_multi);
        assert!(plan_multi.targets.is_empty());
    }

    #[test]
    fn mode5_caps_public_targets_to_two_and_excludes_private_lan() {
        let pub1: SocketAddr = "203.0.113.10:30001".parse().unwrap();
        let pub2: SocketAddr = "203.0.113.11:30002".parse().unwrap();
        let pub3: SocketAddr = "203.0.113.12:30003".parse().unwrap();
        let lan1: SocketAddr = "192.168.1.10:40001".parse().unwrap();
        let lan2: SocketAddr = "10.0.0.20:40002".parse().unwrap();

        let engine_many = PunchEngine::new(PunchConfig {
            role: "controller".to_string(),
            local_candidates: vec!["0.0.0.0:40000".parse().unwrap()],
            remote_candidates: vec![lan1, pub1, lan2, pub2, pub3],
            fidelity: false,
            target_all_remote_candidates: true,
            ..PunchConfig::default()
        });
        let mut plan = empty_mode_plan();
        plan.mode = 5;
        plan.socket_count = 100;
        engine_many.merge_target_all_remote(&mut plan);
        assert_eq!(
            plan.targets,
            vec![
                ("203.0.113.10".to_string(), 30001),
                ("203.0.113.11".to_string(), 30002),
            ]
        );

        // With only 1 public IPv4 candidate, private LAN candidates must be excluded.
        let engine_one_pub = PunchEngine::new(PunchConfig {
            role: "controller".to_string(),
            local_candidates: vec!["0.0.0.0:40000".parse().unwrap()],
            remote_candidates: vec![lan1, pub1, lan2],
            fidelity: false,
            target_all_remote_candidates: true,
            ..PunchConfig::default()
        });
        let mut plan_one = empty_mode_plan();
        plan_one.mode = 5;
        plan_one.socket_count = 100;
        engine_one_pub.merge_target_all_remote(&mut plan_one);
        assert_eq!(plan_one.targets, vec![("203.0.113.10".to_string(), 30001)]);

        // When no public candidates exist, fall back to others capped at 2.
        let engine_lan_only = PunchEngine::new(PunchConfig {
            role: "controller".to_string(),
            local_candidates: vec!["0.0.0.0:40000".parse().unwrap()],
            remote_candidates: vec![lan1, lan2, "172.16.0.5:40003".parse().unwrap()],
            fidelity: false,
            target_all_remote_candidates: true,
            ..PunchConfig::default()
        });
        let mut plan_lan = empty_mode_plan();
        plan_lan.mode = 5;
        plan_lan.socket_count = 100;
        engine_lan_only.merge_target_all_remote(&mut plan_lan);
        assert_eq!(
            plan_lan.targets,
            vec![
                ("192.168.1.10".to_string(), 40001),
                ("10.0.0.20".to_string(), 40002),
            ]
        );
    }

    #[tokio::test]
    async fn mode4_non_fidelity_generates_disjoint_interleaved_random_ports_and_rotates() {
        let s0 = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let s1 = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let s0_ptr = Arc::as_ptr(&s0) as usize;
        let s1_ptr = Arc::as_ptr(&s1) as usize;

        let remote_pub: SocketAddr = "203.0.113.42:35000".parse().unwrap();
        let mut engine = PunchEngine::new(PunchConfig {
            role: "controller".to_string(),
            local_candidates: vec![s0.local_addr().unwrap(), s1.local_addr().unwrap()],
            remote_candidates: vec![remote_pub],
            local_nat: Some(crate::constants::NAT_CONE),
            remote_nat: Some(NAT_RANDOM_SYMMETRIC),
            fidelity: false,
            seed: Some(12345),
            ..PunchConfig::default()
        });
        engine.candidate_sockets = vec![Arc::clone(&s0), Arc::clone(&s1)];
        let senders = vec![Arc::clone(&s0), Arc::clone(&s1)];
        let plan_remote_ips = vec!["203.0.113.42".to_string()];

        // Round 1
        let now = Instant::now();
        engine.enqueue_mode4_disjoint_birthday(&plan_remote_ips, &senders, now);
        let round1: Vec<(usize, SocketAddr)> = engine
            .pace_queue
            .drain(..)
            .map(|(s, a)| (Arc::as_ptr(&s) as usize, a))
            .collect();

        // First 4 entries must interleave s0, s1, s0, s1.
        assert_eq!(round1[0].0, s0_ptr);
        assert_eq!(round1[1].0, s1_ptr);
        assert_eq!(round1[2].0, s0_ptr);
        assert_eq!(round1[3].0, s1_ptr);

        let r1_s0_ports: HashSet<u16> = round1
            .iter()
            .filter(|(p, _)| *p == s0_ptr)
            .map(|(_, a)| a.port())
            .collect();
        let r1_s1_ports: HashSet<u16> = round1
            .iter()
            .filter(|(p, _)| *p == s1_ptr)
            .map(|(_, a)| a.port())
            .collect();

        // Strictly disjoint across primary sockets.
        assert!(r1_s0_ports.is_disjoint(&r1_s1_ports));
        assert_eq!(r1_s1_ports.len(), MODE4_PER_SOCKET_RANDOM_PORTS);
        assert!(r1_s1_ports.iter().all(|&p| p >= 1024));
        // s0 includes remote candidate + 128 dense neighbors + 600 random ports.
        assert!(r1_s0_ports.contains(&35000));
        assert!(r1_s0_ports.contains(&(35000 - 32)));
        assert!(r1_s0_ports.contains(&(35000 + 96)));
        assert_eq!(r1_s0_ports.len(), 1 + 128 + MODE4_PER_SOCKET_RANDOM_PORTS);

        // Round 2: fresh random ports across resends, still strictly disjoint.
        engine.enqueue_mode4_disjoint_birthday(&plan_remote_ips, &senders, now);
        let round2: Vec<(usize, SocketAddr)> = engine
            .pace_queue
            .drain(..)
            .map(|(s, a)| (Arc::as_ptr(&s) as usize, a))
            .collect();
        let r2_s0_ports: HashSet<u16> = round2
            .iter()
            .filter(|(p, _)| *p == s0_ptr)
            .map(|(_, a)| a.port())
            .collect();
        let r2_s1_ports: HashSet<u16> = round2
            .iter()
            .filter(|(p, _)| *p == s1_ptr)
            .map(|(_, a)| a.port())
            .collect();
        assert!(r2_s0_ports.is_disjoint(&r2_s1_ports));
        assert_ne!(r1_s1_ports, r2_s1_ports);
        assert_ne!(r1_s0_ports, r2_s0_ports);
    }

    #[tokio::test]
    async fn mode5_non_fidelity_sends_early_preprobes_without_binding_extras_early() {
        let cand = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let recv1 = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let recv2 = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let recv3 = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let r1 = recv1.local_addr().unwrap();
        let r2 = recv2.local_addr().unwrap();
        let r3 = recv3.local_addr().unwrap();

        let mut engine = PunchEngine::new(PunchConfig {
            role: "responder".to_string(),
            local_candidates: vec![cand.local_addr().unwrap()],
            remote_candidates: vec![r1, r2, r3],
            local_nat: Some(NAT_RANDOM_SYMMETRIC),
            remote_nat: Some(crate::constants::NAT_CONE),
            time_scale: 1.0,
            fidelity: false,
            ..PunchConfig::default()
        });
        engine.candidate_sockets = vec![Arc::clone(&cand)];
        engine.primary = Some(Arc::clone(&cand));
        engine.rebuild_socket_list();

        let mut plan = empty_mode_plan();
        plan.mode = 5;
        plan.socket_count = 4;
        plan.sleep_before_ms = 300;
        plan.repost_ms = 60_000;
        plan.targets = vec![
            (r1.ip().to_string(), r1.port()),
            (r2.ip().to_string(), r2.port()),
            (r3.ip().to_string(), r3.port()),
        ];

        let t0 = Instant::now();
        engine.activate_plan(plan, t0, 0).await;

        // Extra spray sockets must NOT be bound early during sleep_before_ms.
        assert!(engine.extras.is_empty());
        assert_eq!(engine.pending_extra_sockets, Some(4));
        assert_eq!(engine.mode5_preprobe_times.len(), 3);
        assert_eq!(engine.next_send_at, Some(t0 + Duration::from_millis(300)));

        // t = 0ms: 1st pre-probe on candidate_sockets only toward up to 2 targets.
        engine.run_due_timers(t0).await;
        assert!(engine.extras.is_empty());
        assert_eq!(engine.stats.sent_requests, 2);

        // t = 60ms: 2nd pre-probe.
        engine.run_due_timers(t0 + Duration::from_millis(60)).await;
        assert!(engine.extras.is_empty());
        assert_eq!(engine.stats.sent_requests, 4);

        // t = 120ms: 3rd pre-probe.
        engine.run_due_timers(t0 + Duration::from_millis(120)).await;
        assert!(engine.extras.is_empty());
        assert_eq!(engine.stats.sent_requests, 6);

        // Target 3 must NOT have received any pre-probe.
        let mut buf = [0u8; 64];
        assert!(recv3.try_recv_from(&mut buf).is_err());

        // t = 300ms: sleep_before_ms elapses -> extra sockets bind and normal spray runs.
        engine.run_due_timers(t0 + Duration::from_millis(300)).await;
        assert_eq!(engine.extras.len(), 4);
        assert_eq!(engine.pending_extra_sockets, None);
    }

    #[tokio::test]
    async fn mode5_non_fidelity_establishes_quickly_on_preprobe_before_sleep() {
        let cand = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let cand_addr = cand.local_addr().unwrap();
        let cone = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let cone_addr = cone.local_addr().unwrap();

        let cone_task = tokio::spawn(async move {
            let mut buf = [0u8; 128];
            let (n, from) = tokio::time::timeout(Duration::from_secs(1), cone.recv_from(&mut buf))
                .await
                .expect("cone should receive pre-probe")
                .expect("recv_from ok");
            assert!(is_request(&buf[..n]));
            cone.send_to(&RESPONSE_MAGIC, from).await.unwrap();
            from
        });

        let cfg = PunchConfig {
            role: "responder".to_string(),
            local_candidates: vec![cand_addr],
            remote_candidates: vec![cone_addr],
            local_nat: Some(NAT_RANDOM_SYMMETRIC),
            remote_nat: Some(crate::constants::NAT_CONE),
            mode_override: Some(5),
            startup_delay_ms: 0,
            time_scale: 1.0,
            firewall_check: false,
            fidelity: false,
            stop_on_established: true,
            establish_on_request: true,
            ..PunchConfig::default()
        };

        let mut engine = PunchEngine::new(cfg).with_prebound_sockets(vec![cand]);
        let res = engine.run(Duration::from_secs(2)).await.unwrap();
        let seen_from = cone_task.await.unwrap();

        assert!(res.established);
        assert_eq!(seen_from, cand_addr);
        assert!(
            res.elapsed_s < 0.25,
            "expected establishment before 300ms Mode 5 sleep_before_ms, got {:.3}s",
            res.elapsed_s
        );
    }

    #[tokio::test]
    async fn mode5_fidelity_does_not_send_early_preprobes_before_pre_sleep() {
        let cand = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let cand_addr = cand.local_addr().unwrap();
        let remote = PunchEngine::bind_direct_socket("127.0.0.1:0".parse().unwrap())
            .await
            .unwrap();
        let remote_addr = remote.local_addr().unwrap();

        let cfg = PunchConfig {
            role: "responder".to_string(),
            local_candidates: vec![cand_addr],
            remote_candidates: vec![remote_addr],
            local_nat: Some(NAT_RANDOM_SYMMETRIC),
            remote_nat: Some(crate::constants::NAT_CONE),
            mode_override: Some(5),
            startup_delay_ms: 0,
            time_scale: 1.0,
            firewall_check: false,
            fidelity: true,
            stop_on_established: true,
            establish_on_request: true,
            ..PunchConfig::default()
        };

        let mut engine = PunchEngine::new(cfg).with_prebound_sockets(vec![cand]);
        // Run for 180ms (< 300ms PRE_SLEEP_MS, > 0/60/120ms pre-probe offsets).
        let res = engine.run(Duration::from_millis(180)).await.unwrap();

        assert!(!res.established);
        assert_eq!(
            res.stats.sent_requests, 0,
            "fidelity Mode 5 must not send early pre-probes before PRE_SLEEP_MS"
        );
        let mut buf = [0u8; 64];
        assert!(remote.try_recv_from(&mut buf).is_err());
    }
}
