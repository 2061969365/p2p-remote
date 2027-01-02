//! Controller WebSocket signaling client with exponential backoff reconnect.
//!
//! A 35-second server-read liveness watchdog drops half-open TCP connections
//! (the controller pings every 15 seconds), and a 2-second local routing-table
//! fingerprint monitor resets networking state after interface/IP changes.
//!
//! Existing direct P2P `TunnelSession`s are deliberately independent of the
//! controller WebSocket connection and MUST survive controller disconnects.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock as StdRwLock};
use std::time::{Duration, Instant};

use futures_util::{SinkExt, StreamExt};
use p2p_proto::{AgentToController, ControllerToAgent, RpcOp};
use tokio::sync::{mpsc, Notify, Semaphore};
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, info, warn};

use crate::discovery;
use crate::session_manager::SessionManager;

const CTRL_CHANNEL_CAP: usize = 128;
const PROXY_CHANNEL_CAP: usize = 64;
const PONG_CHANNEL_CAP: usize = 16;
const MAX_CONCURRENT_FILE_PROXY: usize = 8;

/// Maximum silence tolerated from the controller before the WebSocket is declared
/// half-open and torn down for a fresh reconnect. The controller pings every 15s
/// and sends periodic frames, so 35s means at least two missed liveness signals.
pub const WS_READ_LIVENESS_TIMEOUT: Duration = Duration::from_secs(35);

/// Cadence of the client-side read-liveness watchdog.
pub const WS_READ_LIVENESS_CHECK_INTERVAL: Duration = Duration::from_secs(10);

/// Cadence of the local routing-table network fingerprint monitor.
pub const LOCAL_NETWORK_MONITOR_INTERVAL: Duration = Duration::from_secs(2);

/// Maximum reconnect backoff cap (in seconds) between controller WebSocket attempts.
pub const WS_MAX_BACKOFF_SECS: u64 = 15;

/// Maximum time to wait for a controller WebSocket connect handshake before
/// aborting and retrying, preventing blackholed SYNs from stalling recovery.
pub const WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Number of consecutive failed connection attempts before rotating to the next
/// standby controller URL in active-standby failover.
pub const WS_FAILOVER_FAILURE_THRESHOLD: u32 = 2;

/// Active-standby controller URL selector (strictly single-connection; never dual-connected).
#[derive(Debug, Clone)]
struct ControllerFailoverState {
    candidates: Vec<String>,
    active_idx: usize,
    consecutive_failures: u32,
}

impl ControllerFailoverState {
    fn new(candidates: Vec<String>, fallback_single: String) -> Self {
        let mut normalized = Vec::new();
        for url in candidates {
            let trimmed = url.trim().trim_end_matches('/');
            if !trimmed.is_empty() && !normalized.iter().any(|u| u == trimmed) {
                normalized.push(trimmed.to_string());
            }
        }
        if normalized.is_empty() {
            let trimmed = fallback_single.trim().trim_end_matches('/');
            normalized.push(trimmed.to_string());
        }
        Self {
            candidates: normalized,
            active_idx: 0,
            consecutive_failures: 0,
        }
    }

    fn active_url(&self) -> &str {
        &self.candidates[self.active_idx]
    }

    /// Record a connection attempt outcome. Returns `true` if failover rotated
    /// to a different candidate controller URL.
    fn record_disconnect(&mut self, was_connected: bool) -> bool {
        if was_connected {
            self.consecutive_failures = 0;
            return false;
        }
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        if self.candidates.len() > 1 && self.consecutive_failures >= WS_FAILOVER_FAILURE_THRESHOLD {
            self.active_idx = (self.active_idx + 1) % self.candidates.len();
            self.consecutive_failures = 0;
            return true;
        }
        false
    }
}

/// Apply ±20% random jitter to a reconnect backoff interval (`1..=15s`) to avoid
/// thundering herd reconnect storms after controller restarts.
fn apply_backoff_jitter(backoff_secs: u64, unit_random: f64) -> Duration {
    let clamped_secs = backoff_secs.clamp(1, WS_MAX_BACKOFF_SECS);
    let r = unit_random.clamp(0.0, 1.0);
    let factor = 0.8 + 0.4 * r;
    let ms = ((clamped_secs as f64) * 1000.0 * factor).round() as u64;
    Duration::from_millis(ms.max(200))
}

fn jittered_backoff_duration(backoff_secs: u64) -> Duration {
    let unit_random = rand::random::<f64>();
    apply_backoff_jitter(backoff_secs, unit_random)
}

/// RAII single-flight guard ensuring overlapping `reconcile_tick` tasks never pile up.
struct ReconcileFlightGuard(Arc<AtomicBool>);

impl ReconcileFlightGuard {
    fn try_acquire(flag: &Arc<AtomicBool>) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self(Arc::clone(flag)))
    }
}

impl Drop for ReconcileFlightGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn ipv6_prefix64(addr: Ipv6Addr) -> [u16; 4] {
    let s = addr.segments();
    [s[0], s[1], s[2], s[3]]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct LocalNetworkFingerprint {
    ipv4: Option<Ipv4Addr>,
    ipv6: Option<[u16; 4]>,
}

impl LocalNetworkFingerprint {
    /// Probe the local routing table only (no packets are sent) off the async worker.
    async fn capture() -> Self {
        tokio::task::spawn_blocking(Self::capture_blocking)
            .await
            .unwrap_or_default()
    }

    fn capture_blocking() -> Self {
        Self {
            ipv4: discovery::discover_local_ipv4(),
            ipv6: discovery::discover_global_ipv6().map(ipv6_prefix64),
        }
    }
}

/// Evaluate whether a local network fingerprint transition should trigger a reset.
///
/// - Any new `Some(...)` address (Wi-Fi <-> 5G switch, new IPv4, new IPv6 `/64`, or
///   `None -> Some`) triggers immediately.
/// - A pure dropout (`Some -> None` with no new address appearing) requires two
///   consecutive matching ticks (`4s`) to avoid radio-sleep / route-refresh glitches.
fn evaluate_network_transition(
    last: LocalNetworkFingerprint,
    current: LocalNetworkFingerprint,
    pending_dropout: &mut Option<LocalNetworkFingerprint>,
) -> bool {
    if current == last {
        *pending_dropout = None;
        return false;
    }
    let has_new_addr = (current.ipv4.is_some() && current.ipv4 != last.ipv4)
        || (current.ipv6.is_some() && current.ipv6 != last.ipv6);
    if has_new_addr {
        *pending_dropout = None;
        return true;
    }
    if *pending_dropout == Some(current) {
        *pending_dropout = None;
        true
    } else {
        *pending_dropout = Some(current);
        false
    }
}

fn network_monitor_enabled(ws_url: &str) -> bool {
    // On Android, ConnectivityManager.NetworkCallback already notifies Rust via
    // `nativeNetworkChanged`, so periodic 2s route-table polling is redundant.
    if cfg!(target_os = "android") {
        return false;
    }
    !discovery::is_loopback_controller(ws_url)
}

fn next_reconnect_backoff_secs(current_secs: u64) -> u64 {
    current_secs.max(1).saturating_mul(2).min(WS_MAX_BACKOFF_SECS)
}

/// Decide whether a local network fingerprint change observed during WebSocket
/// disconnect backoff should immediately interrupt the backoff wait and trigger
/// a fresh reconnect.
fn should_interrupt_backoff_for_fingerprint(
    prev: LocalNetworkFingerprint,
    curr: LocalNetworkFingerprint,
) -> bool {
    curr != prev && (curr.ipv4.is_some() || curr.ipv6.is_some())
}

fn read_liveness_expired(last_server_rx: Instant, now: Instant) -> bool {
    now.saturating_duration_since(last_server_rx) >= WS_READ_LIVENESS_TIMEOUT
}

/// Control handle for a running controller WebSocket client loop.
#[derive(Clone)]
pub struct ControllerHandle {
    connected: Arc<AtomicBool>,
    start_instant: Instant,
    last_server_rx_ms: Arc<AtomicU64>,
    active_controller_url: Arc<StdRwLock<String>>,
    reconnect_notify: Arc<Notify>,
    shutdown_notify: Arc<Notify>,
}

impl ControllerHandle {
    /// Whether the WebSocket signaling channel is currently connected.
    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    /// Currently active controller HTTP/HTTPS base URL selected by active-standby failover.
    pub fn active_controller_url(&self) -> String {
        self.active_controller_url
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Whether the WebSocket is currently connected and received a server frame
    /// (message or Pong) strictly within `max_age`.
    pub fn is_freshly_alive(&self, max_age: Duration) -> bool {
        if !self.is_connected() {
            return false;
        }
        let last_ms = self.last_server_rx_ms.load(Ordering::Acquire);
        let now_ms = self.start_instant.elapsed().as_millis() as u64;
        Duration::from_millis(now_ms.saturating_sub(last_ms)) < max_age
    }

    /// Wake the client loop to immediately attempt a fresh reconnect cycle.
    pub fn trigger_reconnect(&self) {
        self.reconnect_notify.notify_one();
    }

    /// Request graceful stop of the WebSocket client loop (does NOT close P2P tunnels).
    pub fn shutdown(&self) {
        self.shutdown_notify.notify_waiters();
    }

    /// Construct a `ControllerHandle` with synthetic liveness state for unit tests.
    #[cfg(test)]
    pub(crate) fn new_for_test(
        connected: bool,
        last_rx_age: Duration,
    ) -> (Self, Arc<Notify>) {
        let now = Instant::now();
        let start_instant = now.checked_sub(last_rx_age).unwrap_or(now);
        let reconnect_notify = Arc::new(Notify::new());
        let handle = Self {
            connected: Arc::new(AtomicBool::new(connected)),
            start_instant,
            last_server_rx_ms: Arc::new(AtomicU64::new(0)),
            active_controller_url: Arc::new(StdRwLock::new("http://127.0.0.1:18080".to_string())),
            reconnect_notify: Arc::clone(&reconnect_notify),
            shutdown_notify: Arc::new(Notify::new()),
        };
        (handle, reconnect_notify)
    }
}

/// Strip the `token` query parameter from a WS URL so secrets are sent via
/// `Authorization: Bearer` header instead of URL query strings.
fn strip_token_query(url: &str) -> String {
    let (base, fragment) = match url.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (url, None),
    };
    let Some((path, query)) = base.split_once('?') else {
        return url.to_string();
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| !pair.is_empty() && !pair.starts_with("token="))
        .collect();
    let mut out = if kept.is_empty() {
        path.to_string()
    } else {
        format!("{path}?{}", kept.join("&"))
    };
    if let Some(frag) = fragment {
        out.push('#');
        out.push_str(frag);
    }
    out
}

fn build_ws_request(
    ws_url: &str,
    master_token: &str,
) -> Result<tokio_tungstenite::tungstenite::http::Request<()>, String> {
    let clean_url = strip_token_query(ws_url);
    let mut req = clean_url
        .into_client_request()
        .map_err(|e| format!("invalid websocket request URL: {e}"))?;
    if !master_token.trim().is_empty() {
        let header_val = HeaderValue::from_str(&format!("Bearer {}", master_token.trim()))
            .map_err(|e| format!("invalid Authorization header value: {e}"))?;
        req.headers_mut().insert(AUTHORIZATION, header_val);
    }
    Ok(req)
}

/// Spawn the background controller WebSocket client loop and return its handle + task.
pub fn run_controller_client(manager: Arc<SessionManager>) -> (ControllerHandle, JoinHandle<()>) {
    let connected = Arc::new(AtomicBool::new(false));
    let start_instant = Instant::now();
    let last_server_rx_ms = Arc::new(AtomicU64::new(0));
    let active_controller_url = manager.active_controller_url_handle();
    let reconnect_notify = Arc::new(Notify::new());
    let shutdown_notify = Arc::new(Notify::new());

    let handle = ControllerHandle {
        connected: Arc::clone(&connected),
        start_instant,
        last_server_rx_ms: Arc::clone(&last_server_rx_ms),
        active_controller_url,
        reconnect_notify: Arc::clone(&reconnect_notify),
        shutdown_notify: Arc::clone(&shutdown_notify),
    };

    let task = tokio::spawn(async move {
        let mut failover = ControllerFailoverState::new(
            manager.config().controller_urls(),
            manager.config().controller_url.clone(),
        );
        let mut backoff_secs: u64 = 1;
        let mut last_backoff_network: Option<LocalNetworkFingerprint> = None;

        'outer: loop {
            let active_base = failover.active_url().to_string();
            manager.set_active_controller_url(active_base.clone());
            let ws_url = manager.config().controller_ws_url_for(&active_base);
            let monitor_network = network_monitor_enabled(&ws_url);
            debug!(
                device_id = %manager.device_id(),
                controller = %active_base,
                "Connecting to controller WebSocket"
            );

            match connect_once(
                &manager,
                &ws_url,
                &connected,
                start_instant,
                &last_server_rx_ms,
                &reconnect_notify,
                &shutdown_notify,
            )
            .await
            {
                SessionExit::Shutdown => {
                    connected.store(false, Ordering::Release);
                    manager.set_ws_sender(None).await;
                    info!("Controller WebSocket loop shutting down (direct tunnels preserved)");
                    break;
                }
                SessionExit::ReconnectRequested => {
                    connected.store(false, Ordering::Release);
                    manager.set_ws_sender(None).await;
                    backoff_secs = 1;
                    last_backoff_network = None;
                    info!("Immediate controller reconnect requested");
                    continue;
                }
                SessionExit::Disconnected {
                    was_connected,
                    liveness_timed_out,
                } => {
                    connected.store(false, Ordering::Release);
                    manager.set_ws_sender(None).await;
                    if liveness_timed_out {
                        manager.reset_warm_pool_after_wake().await;
                    }
                    let rotated = failover.record_disconnect(was_connected);
                    if rotated {
                        let next_base = failover.active_url().to_string();
                        manager.set_active_controller_url(next_base.clone());
                        backoff_secs = 1;
                        warn!(
                            previous = %active_base,
                            next = %next_base,
                            "Controller WebSocket failed consecutively; rotating active-standby controller URL"
                        );
                        continue;
                    }
                    if was_connected {
                        backoff_secs = 1;
                        last_backoff_network = if monitor_network {
                            Some(LocalNetworkFingerprint::capture().await)
                        } else {
                            None
                        };
                    } else if monitor_network && last_backoff_network.is_none() {
                        last_backoff_network = Some(LocalNetworkFingerprint::capture().await);
                    }
                    info!(
                        backoff_secs,
                        controller = %active_base,
                        "Controller WebSocket disconnected; existing direct tunnels remain alive"
                    );
                }
            }

            let sleep = tokio::time::sleep(jittered_backoff_duration(backoff_secs));
            tokio::pin!(sleep);
            let mut network_tick = tokio::time::interval(LOCAL_NETWORK_MONITOR_INTERVAL);
            network_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
            network_tick.tick().await;

            loop {
                tokio::select! {
                    _ = shutdown_notify.notified() => {
                        info!("Controller WebSocket loop shutting down during backoff");
                        break 'outer;
                    }
                    _ = reconnect_notify.notified() => {
                        backoff_secs = 1;
                        break;
                    }
                    _ = &mut sleep => {
                        backoff_secs = next_reconnect_backoff_secs(backoff_secs);
                        break;
                    }
                    _ = network_tick.tick(), if monitor_network => {
                        let curr = LocalNetworkFingerprint::capture().await;
                        let prev = last_backoff_network.replace(curr);
                        if let Some(prev) = prev {
                            if should_interrupt_backoff_for_fingerprint(prev, curr) {
                                info!(
                                    ipv4_changed = prev.ipv4 != curr.ipv4,
                                    ipv6_changed = prev.ipv6 != curr.ipv6,
                                    "Local network recovered/changed during WS backoff; reconnecting immediately"
                                );
                                manager.handle_network_change().await;
                                let mgr = Arc::clone(&manager);
                                tokio::spawn(async move {
                                    let _ = mgr.refresh_discovery_now().await;
                                    mgr.heartbeat_notify().notify_one();
                                });
                                backoff_secs = 1;
                                break;
                            }
                        }
                    }
                }
            }
        }
    });

    (handle, task)
}

enum SessionExit {
    Shutdown,
    ReconnectRequested,
    Disconnected {
        was_connected: bool,
        liveness_timed_out: bool,
    },
}

async fn connect_once(
    manager: &Arc<SessionManager>,
    ws_url: &str,
    connected: &Arc<AtomicBool>,
    start_instant: Instant,
    last_server_rx_ms: &Arc<AtomicU64>,
    reconnect_notify: &Arc<Notify>,
    shutdown_notify: &Arc<Notify>,
) -> SessionExit {
    let request = match build_ws_request(ws_url, &manager.config().master_token) {
        Ok(req) => req,
        Err(e) => {
            warn!(error = %e, "Failed to construct controller WebSocket request");
            return SessionExit::Disconnected {
                was_connected: false,
                liveness_timed_out: false,
            };
        }
    };

    let connect_fut = tokio::time::timeout(WS_CONNECT_TIMEOUT, connect_async(request));
    let ws_stream = tokio::select! {
        res = connect_fut => match res {
            Ok(Ok((stream, _))) => stream,
            Ok(Err(e)) => {
                debug!(error = %e, "Failed to connect to controller WebSocket");
                return SessionExit::Disconnected {
                    was_connected: false,
                    liveness_timed_out: false,
                };
            }
            Err(_) => {
                warn!(
                    timeout_secs = WS_CONNECT_TIMEOUT.as_secs(),
                    "Timed out connecting to controller WebSocket"
                );
                return SessionExit::Disconnected {
                    was_connected: false,
                    liveness_timed_out: false,
                };
            }
        },
        _ = shutdown_notify.notified() => return SessionExit::Shutdown,
        _ = reconnect_notify.notified() => return SessionExit::ReconnectRequested,
    };

    last_server_rx_ms.store(
        start_instant.elapsed().as_millis() as u64,
        Ordering::Release,
    );
    connected.store(true, Ordering::Release);
    info!(device_id = %manager.device_id(), "Connected to controller WebSocket");

    let (mut ws_tx, mut ws_rx) = ws_stream.split();
    let (ctrl_tx, mut ctrl_rx) = mpsc::channel::<AgentToController>(CTRL_CHANNEL_CAP);
    let (proxy_tx, mut proxy_rx) = mpsc::channel::<AgentToController>(PROXY_CHANNEL_CAP);
    let (pong_tx, mut pong_rx) = mpsc::channel::<Vec<u8>>(PONG_CHANNEL_CAP);
    let proxy_sem = Arc::new(Semaphore::new(MAX_CONCURRENT_FILE_PROXY));

    manager.set_ws_sender(Some(ctrl_tx.clone())).await;

    // Dedicated writer task prioritizing pong & control signaling over file proxy responses
    // so large FileProxyResponse bursts can never stall signaling or deadlock the reader loop.
    let writer_task = tokio::spawn(async move {
        loop {
            let msg = tokio::select! {
                biased;
                maybe_pong = pong_rx.recv() => match maybe_pong {
                    Some(payload) => Message::Pong(payload),
                    None => break,
                },
                maybe_ctrl = ctrl_rx.recv() => match maybe_ctrl {
                    Some(outbound) => match serde_json::to_string(&outbound) {
                        Ok(json) => Message::Text(json),
                        Err(_) => continue,
                    },
                    None => break,
                },
                maybe_proxy = proxy_rx.recv() => match maybe_proxy {
                    Some(outbound) => match serde_json::to_string(&outbound) {
                        Ok(json) => Message::Text(json),
                        Err(_) => continue,
                    },
                    None => break,
                },
            };
            if ws_tx.send(msg).await.is_err() {
                break;
            }
        }
    });

    // Immediately register device metadata + capabilities without blocking on STUN.
    let device = manager.cached_device_info(false).await;
    let reg = AgentToController::Register {
        device,
        token: manager.config().master_token.clone(),
    };
    if ctrl_tx.send(reg).await.is_err() {
        writer_task.abort();
        return SessionExit::Disconnected {
            was_connected: true,
            liveness_timed_out: false,
        };
    }

    let heartbeat_secs = manager.config().heartbeat_interval_secs.max(1);
    let link_report_secs = manager.config().link_report_interval_secs.max(1);
    let mut heartbeat_tick = tokio::time::interval(Duration::from_secs(heartbeat_secs));
    let mut link_tick = tokio::time::interval(Duration::from_secs(link_report_secs));
    let mut reconcile_tick = tokio::time::interval(Duration::from_secs(3));
    let mut liveness_tick = tokio::time::interval(WS_READ_LIVENESS_CHECK_INTERVAL);
    let mut network_tick = tokio::time::interval(LOCAL_NETWORK_MONITOR_INTERVAL);
    liveness_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    network_tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let link_notify = manager.link_report_notify();
    let hb_notify = manager.heartbeat_notify();
    let reconcile_in_flight = Arc::new(AtomicBool::new(false));
    let mut had_links = false;
    // Skip immediate first tick for heartbeat (we just sent Register) and reconcile
    // (Welcome triggers reconcile upon arrival).
    heartbeat_tick.tick().await;
    reconcile_tick.tick().await;
    liveness_tick.tick().await;
    network_tick.tick().await;

    let mut last_server_rx = Instant::now();
    let monitor_network = network_monitor_enabled(ws_url);
    let mut last_network = if monitor_network {
        Some(LocalNetworkFingerprint::capture().await)
    } else {
        None
    };
    let mut pending_dropout: Option<LocalNetworkFingerprint> = None;

    let exit = loop {
        if writer_task.is_finished() {
            break SessionExit::Disconnected {
                was_connected: true,
                liveness_timed_out: false,
            };
        }

        tokio::select! {
            _ = shutdown_notify.notified() => {
                break SessionExit::Shutdown;
            }
            _ = reconnect_notify.notified() => {
                break SessionExit::ReconnectRequested;
            }
            _ = heartbeat_tick.tick() => {
                let dev = manager.cached_device_info(false).await;
                match ctrl_tx.try_send(AgentToController::Heartbeat { device: dev }) {
                    Ok(()) => {}
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        debug!("Control WS channel full; skipping periodic Heartbeat");
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => {
                        break SessionExit::Disconnected {
                            was_connected: true,
                            liveness_timed_out: false,
                        };
                    }
                }
            }
            _ = hb_notify.notified() => {
                let dev = manager.cached_device_info(false).await;
                match ctrl_tx.try_send(AgentToController::Heartbeat { device: dev }) {
                    Ok(()) => {}
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        debug!("Control WS channel full; skipping notified Heartbeat");
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => {
                        break SessionExit::Disconnected {
                            was_connected: true,
                            liveness_timed_out: false,
                        };
                    }
                }
            }
            _ = reconcile_tick.tick() => {
                if let Some(flight_guard) = ReconcileFlightGuard::try_acquire(&reconcile_in_flight) {
                    let mgr = Arc::clone(manager);
                    tokio::spawn(async move {
                        let _guard = flight_guard;
                        mgr.reconcile_peers().await;
                    });
                } else {
                    debug!("Skipping overlapping reconcile_tick while previous reconcile_peers is in flight");
                }
            }
            _ = link_tick.tick() => {
                let links = manager.link_statuses().await;
                let is_non_empty = !links.is_empty();
                if is_non_empty || had_links {
                    match ctrl_tx.try_send(AgentToController::LinkReport { links }) {
                        Ok(()) => {
                            had_links = is_non_empty;
                        }
                        Err(mpsc::error::TrySendError::Full(_)) => {
                            debug!("Control WS channel full; skipping periodic LinkReport");
                        }
                        Err(mpsc::error::TrySendError::Closed(_)) => {
                            break SessionExit::Disconnected {
                                was_connected: true,
                                liveness_timed_out: false,
                            };
                        }
                    }
                }
            }
            _ = link_notify.notified() => {
                let links = manager.link_statuses().await;
                let is_non_empty = !links.is_empty();
                if is_non_empty || had_links {
                    match ctrl_tx.try_send(AgentToController::LinkReport { links }) {
                        Ok(()) => {
                            had_links = is_non_empty;
                        }
                        Err(mpsc::error::TrySendError::Full(_)) => {
                            debug!("Control WS channel full; skipping notified LinkReport");
                        }
                        Err(mpsc::error::TrySendError::Closed(_)) => {
                            break SessionExit::Disconnected {
                                was_connected: true,
                                liveness_timed_out: false,
                            };
                        }
                    }
                }
            }
            _ = liveness_tick.tick() => {
                let now = Instant::now();
                if read_liveness_expired(last_server_rx, now) {
                    warn!(
                        idle_secs = now.saturating_duration_since(last_server_rx).as_secs(),
                        "Controller WebSocket read liveness timeout; dropping half-open connection"
                    );
                    break SessionExit::Disconnected {
                        was_connected: true,
                        liveness_timed_out: true,
                    };
                }
            }
            _ = network_tick.tick(), if monitor_network => {
                let current = LocalNetworkFingerprint::capture().await;
                let should_fire = match last_network {
                    Some(prev) => evaluate_network_transition(prev, current, &mut pending_dropout),
                    None => false,
                };
                if should_fire {
                    let previous = last_network.replace(current);
                    info!(
                        ipv4_changed = previous.and_then(|p| p.ipv4) != current.ipv4,
                        ipv6_changed = previous.and_then(|p| p.ipv6) != current.ipv6,
                        "Local network fingerprint changed; resetting sessions and reporting fresh heartbeat"
                    );
                    manager.handle_network_change().await;
                    let mgr = Arc::clone(manager);
                    let ctrl = ctrl_tx.clone();
                    tokio::spawn(async move {
                        let dev = mgr.refresh_discovery_now().await;
                        let _ = ctrl.try_send(AgentToController::Heartbeat { device: dev });
                        // Wake whichever WS loop is active once fresh candidates land, so a
                        // reconnect triggered by the network change still reports them.
                        mgr.heartbeat_notify().notify_one();
                    });
                    // Force a fresh WebSocket over the new interface immediately so a TCP
                    // connection bound to the old source address cannot linger half-open.
                    reconnect_notify.notify_one();
                }
            }
            incoming = ws_rx.next() => {
                match incoming {
                    Some(Ok(message)) => {
                        last_server_rx = Instant::now();
                        last_server_rx_ms.store(
                            start_instant.elapsed().as_millis() as u64,
                            Ordering::Release,
                        );
                        match message {
                            Message::Text(text) => {
                                handle_server_message(
                                    manager,
                                    &ctrl_tx,
                                    &proxy_tx,
                                    &proxy_sem,
                                    &text,
                                )
                                .await;
                            }
                            Message::Ping(payload) => {
                                let _ = pong_tx.try_send(payload);
                            }
                            Message::Close(_) => {
                                break SessionExit::Disconnected {
                                    was_connected: true,
                                    liveness_timed_out: false,
                                };
                            }
                            _ => {}
                        }
                    }
                    None => {
                        break SessionExit::Disconnected {
                            was_connected: true,
                            liveness_timed_out: false,
                        };
                    }
                    Some(Err(e)) => {
                        debug!(error = %e, "Controller WebSocket read error");
                        break SessionExit::Disconnected {
                            was_connected: true,
                            liveness_timed_out: false,
                        };
                    }
                }
            }
        }
    };

    writer_task.abort();
    exit
}

fn extract_quoted_device_id(message: &str) -> Option<&str> {
    let (_, rest) = message.split_once('\'')?;
    let (id, _) = rest.split_once('\'')?;
    (!id.trim().is_empty()).then_some(id.trim())
}

async fn handle_server_message(
    manager: &Arc<SessionManager>,
    ctrl_tx: &mpsc::Sender<AgentToController>,
    proxy_tx: &mpsc::Sender<AgentToController>,
    proxy_sem: &Arc<Semaphore>,
    text: &str,
) {
    let msg: ControllerToAgent = match serde_json::from_str(text) {
        Ok(m) => m,
        Err(e) => {
            warn!(error = %e, "Ignoring malformed controller message");
            return;
        }
    };

    match msg {
        ControllerToAgent::Welcome {
            protocol_version,
            device_id,
            config,
            stun_addr,
        } => {
            info!(protocol_version, %device_id, has_stun = stun_addr.is_some(), "Received controller Welcome");
            manager.set_controller_stun_addr(stun_addr).await;
            if let Err(e) = manager.apply_welcome_network_config(config).await {
                warn!(error = %e, "Rejected Welcome network config");
            }
        }
        ControllerToAgent::ConfigPush {
            config,
            peer_endpoints,
        } => {
            info!(
                mode = ?config.mode,
                rules = config.port_mappings.len(),
                peers = peer_endpoints.len(),
                "Received hot-reload ConfigPush"
            );
            manager.update_peer_endpoints(peer_endpoints).await;
            if let Err(e) = manager.apply_network_config(config).await {
                warn!(error = %e, "Rejected pushed network config");
            }
        }
        ControllerToAgent::ReconcileNow => {
            info!("Received controller ReconcileNow");
            let mgr = Arc::clone(manager);
            tokio::spawn(async move {
                let _ = mgr.execute_coordinated_repunch().await;
            });
        }
        ControllerToAgent::PeerCandidates {
            from_device_id,
            session_id,
            is_answer,
            psk_hint: _,
            candidates,
            ipv6_candidates,
            nat_type,
            port_step,
            force_repunch,
        } => {
            let mgr = Arc::clone(manager);
            tokio::spawn(async move {
                mgr.handle_peer_candidates_with_flags(
                    from_device_id,
                    session_id,
                    is_answer,
                    candidates,
                    ipv6_candidates,
                    nat_type,
                    port_step,
                    force_repunch,
                )
                .await;
            });
        }
        ControllerToAgent::TriggerTransferTask {
            task_id,
            target_device_id,
        } => {
            info!(%task_id, %target_device_id, "Received TriggerTransferTask");
        }
        ControllerToAgent::TriggerPowerCheck {
            task_id,
            target_device_id,
        } => {
            info!(%task_id, %target_device_id, "Received TriggerPowerCheck");
        }
        ControllerToAgent::FileProxyRequest { request_id, op } => {
            let permit = match Arc::clone(proxy_sem).try_acquire_owned() {
                Ok(p) => p,
                Err(_) => {
                    let _ = proxy_tx.try_send(AgentToController::FileProxyResponse {
                        request_id,
                        ok: false,
                        error: Some(
                            "file proxy busy (max concurrent requests reached)".to_string(),
                        ),
                        data: None,
                    });
                    return;
                }
            };
            let mgr = Arc::clone(manager);
            let tx = proxy_tx.clone();
            tokio::spawn(async move {
                let _permit = permit;
                let (ok, error, data) = if !mgr.network_config().await.allow_file_proxy {
                    (false, Some("file proxy is disabled".to_string()), None)
                } else if matches!(op, RpcOp::PowerAction { .. }) {
                    (
                        false,
                        Some("power actions are forbidden over file proxy".to_string()),
                        None,
                    )
                } else {
                    match p2p_rpc::fs_server::handle_fs_op(&mgr.config().fs_policy(), op).await {
                        Some(Ok(data)) => (true, None, Some(data)),
                        Some(Err(err)) => (false, Some(err), None),
                        None => (
                            false,
                            Some("unsupported file proxy operation".to_string()),
                            None,
                        ),
                    }
                };

                let _ = tx
                    .send(AgentToController::FileProxyResponse {
                        request_id,
                        ok,
                        error,
                        data,
                    })
                    .await;
            });
        }
        ControllerToAgent::UpdateCommand {
            job_id,
            target_version,
            download_url,
            sha256,
            size_bytes,
            force,
            component: _,
            tray_download_url,
            tray_sha256,
        } => {
            info!(
                %job_id,
                %target_version,
                size_bytes,
                force,
                "Received controller UpdateCommand"
            );
            let mgr = Arc::clone(manager);
            let tx = ctrl_tx.clone();
            tokio::spawn(async move {
                crate::updater::handle_update_command(
                    mgr,
                    tx,
                    job_id,
                    target_version,
                    download_url,
                    sha256,
                    size_bytes,
                    force,
                    tray_download_url,
                    tray_sha256,
                )
                .await;
            });
        }
        ControllerToAgent::PowerControlRequest {
            request_id,
            action,
            delay_secs,
            confirm_token,
        } => {
            info!(%request_id, ?action, delay_secs, "Received controller PowerControlRequest");
            let mgr = Arc::clone(manager);
            let tx = ctrl_tx.clone();
            tokio::spawn(async move {
                let policy = mgr.config().power_policy();
                let res = p2p_rpc::handle_power_action_async(
                    policy,
                    Arc::new(p2p_rpc::OsPowerExecutor),
                    action,
                    delay_secs,
                    confirm_token,
                )
                .await;
                let (ok, result, error) = match res {
                    Ok(power_res) => (true, Some(power_res), None),
                    Err(err) => (false, None, Some(err)),
                };
                let _ = tx
                    .send(AgentToController::PowerControlResponse {
                        request_id,
                        ok,
                        result,
                        error,
                    })
                    .await;
            });
        }
        ControllerToAgent::Error { code, message } => {
            warn!(%code, %message, "Controller reported error");
            if code == "peer_offline" {
                if let Some(peer_id) = extract_quoted_device_id(&message) {
                    manager.clear_in_flight_peer(peer_id).await;
                } else {
                    manager.clear_all_in_flight_peers().await;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_token_query_removes_only_token() {
        assert_eq!(
            strip_token_query("ws://127.0.0.1:18080/ws/agent?token=secret123"),
            "ws://127.0.0.1:18080/ws/agent"
        );
        assert_eq!(
            strip_token_query("wss://example.com/ws/agent?foo=1&token=secret&bar=2#frag"),
            "wss://example.com/ws/agent?foo=1&bar=2#frag"
        );
        assert_eq!(
            strip_token_query("ws://127.0.0.1:18080/ws/agent"),
            "ws://127.0.0.1:18080/ws/agent"
        );
    }

    #[test]
    fn build_ws_request_uses_bearer_header_without_query_token() {
        let req = build_ws_request("ws://127.0.0.1:18080/ws/agent?token=my-secret", "my-secret")
            .expect("build request");
        assert_eq!(req.uri().to_string(), "ws://127.0.0.1:18080/ws/agent");
        assert_eq!(
            req.headers()
                .get(AUTHORIZATION)
                .and_then(|v| v.to_str().ok()),
            Some("Bearer my-secret")
        );
    }

    #[test]
    fn read_liveness_timeout_constants_and_boundary() {
        assert_eq!(WS_READ_LIVENESS_TIMEOUT, Duration::from_secs(35));
        assert_eq!(WS_READ_LIVENESS_CHECK_INTERVAL, Duration::from_secs(10));
        assert_eq!(LOCAL_NETWORK_MONITOR_INTERVAL, Duration::from_secs(2));

        let t0 = Instant::now();
        assert!(!read_liveness_expired(t0, t0));
        assert!(!read_liveness_expired(
            t0,
            t0 + Duration::from_millis(34_999)
        ));
        assert!(read_liveness_expired(t0, t0 + Duration::from_secs(35)));
        assert!(read_liveness_expired(t0, t0 + Duration::from_secs(45)));

        let refreshed = t0 + Duration::from_secs(10);
        assert!(!read_liveness_expired(
            refreshed,
            refreshed + Duration::from_secs(34)
        ));
        assert!(read_liveness_expired(
            refreshed,
            refreshed + Duration::from_secs(35)
        ));
    }

    #[test]
    fn network_monitor_only_runs_for_non_loopback_controllers() {
        assert!(!network_monitor_enabled("ws://127.0.0.1:18080/ws/agent"));
        assert!(!network_monitor_enabled("ws://[::1]:18080/ws/agent"));
        assert!(!network_monitor_enabled(
            "ws://localhost:18080/ws/agent?token=secret"
        ));
        assert!(network_monitor_enabled(
            "wss://controller.example.com/ws/agent"
        ));
        assert!(network_monitor_enabled("ws://192.0.2.10:18080/ws/agent"));
    }

    #[test]
    fn network_fingerprint_detects_ipv4_and_ipv6_prefix64_changes() {
        let base = LocalNetworkFingerprint::default();
        assert_ne!(
            base,
            LocalNetworkFingerprint {
                ipv4: Some(Ipv4Addr::new(192, 0, 2, 10)),
                ipv6: None,
            }
        );
        let v4_only = LocalNetworkFingerprint {
            ipv4: Some(Ipv4Addr::new(192, 0, 2, 10)),
            ipv6: None,
        };
        let dual_stack = LocalNetworkFingerprint {
            ipv4: Some(Ipv4Addr::new(192, 0, 2, 10)),
            ipv6: Some(ipv6_prefix64("2001:db8:abcd:0001::10".parse().unwrap())),
        };
        assert_ne!(v4_only, dual_stack);
        // RFC 4941 privacy address rotation inside the same /64 must match identically.
        assert_eq!(
            dual_stack,
            LocalNetworkFingerprint {
                ipv4: Some(Ipv4Addr::new(192, 0, 2, 10)),
                ipv6: Some(ipv6_prefix64(
                    "2001:db8:abcd:0001::feed:beef".parse().unwrap()
                )),
            }
        );
        // Different /64 prefix must differ.
        assert_ne!(
            dual_stack,
            LocalNetworkFingerprint {
                ipv4: Some(Ipv4Addr::new(192, 0, 2, 10)),
                ipv6: Some(ipv6_prefix64("2001:db8:abcd:0002::10".parse().unwrap())),
            }
        );
    }

    #[test]
    fn evaluate_network_transition_debounces_dropout_only() {
        let wifi = LocalNetworkFingerprint {
            ipv4: Some(Ipv4Addr::new(192, 168, 1, 10)),
            ipv6: Some(ipv6_prefix64("2001:db8:1:2::1".parse().unwrap())),
        };
        let cellular = LocalNetworkFingerprint {
            ipv4: Some(Ipv4Addr::new(100, 64, 1, 20)),
            ipv6: Some(ipv6_prefix64("2409:8a00:1:2::99".parse().unwrap())),
        };
        let dropped_v6 = LocalNetworkFingerprint {
            ipv4: wifi.ipv4,
            ipv6: None,
        };
        let dropped_all = LocalNetworkFingerprint::default();
        let mut pending = None;

        // Identical tick never fires.
        assert!(!evaluate_network_transition(wifi, wifi, &mut pending));
        assert!(pending.is_none());

        // Single-tick Some -> None dropout is debounced.
        assert!(!evaluate_network_transition(wifi, dropped_v6, &mut pending));
        assert_eq!(pending, Some(dropped_v6));

        // Recovery on next tick clears pending dropout without firing.
        assert!(!evaluate_network_transition(wifi, wifi, &mut pending));
        assert!(pending.is_none());

        // Two consecutive matching dropout ticks fire.
        assert!(!evaluate_network_transition(
            wifi,
            dropped_all,
            &mut pending
        ));
        assert!(evaluate_network_transition(wifi, dropped_all, &mut pending));
        assert!(pending.is_none());

        // Real switch with new Some(...) fires immediately (even if a dropout was pending).
        assert!(!evaluate_network_transition(wifi, dropped_v6, &mut pending));
        assert!(evaluate_network_transition(wifi, cellular, &mut pending));
        assert!(pending.is_none());

        // None -> Some fires immediately.
        assert!(evaluate_network_transition(dropped_all, wifi, &mut pending));
        assert!(pending.is_none());
    }

    #[test]
    fn controller_handle_is_freshly_alive_checks_connection_and_age() {
        let (fresh, _) = ControllerHandle::new_for_test(true, Duration::from_secs(2));
        assert!(fresh.is_freshly_alive(Duration::from_secs(10)));

        let (stale, _) = ControllerHandle::new_for_test(true, Duration::from_secs(12));
        assert!(!stale.is_freshly_alive(Duration::from_secs(10)));

        let (disconnected, _) = ControllerHandle::new_for_test(false, Duration::from_secs(0));
        assert!(!disconnected.is_freshly_alive(Duration::from_secs(10)));
    }

    #[test]
    fn reconnect_backoff_progresses_and_caps_at_15s() {
        assert_eq!(WS_MAX_BACKOFF_SECS, 15);
        assert_eq!(WS_CONNECT_TIMEOUT, Duration::from_secs(10));

        assert_eq!(next_reconnect_backoff_secs(0), 2);
        assert_eq!(next_reconnect_backoff_secs(1), 2);
        assert_eq!(next_reconnect_backoff_secs(2), 4);
        assert_eq!(next_reconnect_backoff_secs(4), 8);
        assert_eq!(next_reconnect_backoff_secs(8), 15);
        assert_eq!(next_reconnect_backoff_secs(15), 15);
        assert_eq!(next_reconnect_backoff_secs(30), 15);
    }

    #[test]
    fn should_interrupt_backoff_for_fingerprint_detects_recovery_and_changes() {
        let offline = LocalNetworkFingerprint::default();
        let v4_a = LocalNetworkFingerprint {
            ipv4: Some(Ipv4Addr::new(192, 168, 1, 10)),
            ipv6: None,
        };
        let v4_b = LocalNetworkFingerprint {
            ipv4: Some(Ipv4Addr::new(100, 64, 1, 20)),
            ipv6: None,
        };
        let v6_only = LocalNetworkFingerprint {
            ipv4: None,
            ipv6: Some(ipv6_prefix64("2001:db8:1:2::1".parse().unwrap())),
        };
        let dual_a = LocalNetworkFingerprint {
            ipv4: v4_a.ipv4,
            ipv6: v6_only.ipv6,
        };
        let dual_b = LocalNetworkFingerprint {
            ipv4: v4_a.ipv4,
            ipv6: Some(ipv6_prefix64("2001:db8:1:3::1".parse().unwrap())),
        };

        // Still offline or unchanged: do not interrupt backoff.
        assert!(!should_interrupt_backoff_for_fingerprint(offline, offline));
        assert!(!should_interrupt_backoff_for_fingerprint(v4_a, v4_a));
        assert!(!should_interrupt_backoff_for_fingerprint(dual_a, dual_a));
        // Dropped to completely offline: no usable address to reconnect over.
        assert!(!should_interrupt_backoff_for_fingerprint(v4_a, offline));
        assert!(!should_interrupt_backoff_for_fingerprint(dual_a, offline));

        // Offline -> usable IPv4 or IPv6 triggers immediate reconnect.
        assert!(should_interrupt_backoff_for_fingerprint(offline, v4_a));
        assert!(should_interrupt_backoff_for_fingerprint(offline, v6_only));
        assert!(should_interrupt_backoff_for_fingerprint(offline, dual_a));

        // IPv4 or IPv6 prefix change to a usable address triggers immediate reconnect.
        assert!(should_interrupt_backoff_for_fingerprint(v4_a, v4_b));
        assert!(should_interrupt_backoff_for_fingerprint(dual_a, dual_b));
        assert!(should_interrupt_backoff_for_fingerprint(v4_a, dual_a));
    }

    #[test]
    fn active_standby_failover_rotates_after_two_failures_and_stays_stable() {
        let mut failover = ControllerFailoverState::new(
            vec![
                "https://panel.example.com/".to_string(),
                "https://direct.example.com:18080".to_string(),
                "https://panel.example.com".to_string(),
            ],
            "https://panel.example.com".to_string(),
        );
        assert_eq!(failover.active_url(), "https://panel.example.com");

        // Healthy disconnect stays on primary without flapping.
        assert!(!failover.record_disconnect(true));
        assert_eq!(failover.active_url(), "https://panel.example.com");

        // First failed attempt does not rotate yet.
        assert!(!failover.record_disconnect(false));
        assert_eq!(failover.active_url(), "https://panel.example.com");

        // Second consecutive failed attempt rotates to standby.
        assert!(failover.record_disconnect(false));
        assert_eq!(failover.active_url(), "https://direct.example.com:18080");

        // Once healthy on standby, stays stable without flapping back.
        assert!(!failover.record_disconnect(true));
        assert_eq!(failover.active_url(), "https://direct.example.com:18080");

        // Only rotates back if standby fails twice consecutively too.
        assert!(!failover.record_disconnect(false));
        assert!(failover.record_disconnect(false));
        assert_eq!(failover.active_url(), "https://panel.example.com");
    }

    #[test]
    fn backoff_jitter_stays_within_plus_minus_twenty_percent() {
        assert_eq!(apply_backoff_jitter(1, 0.0), Duration::from_millis(800));
        assert_eq!(apply_backoff_jitter(1, 0.5), Duration::from_millis(1000));
        assert_eq!(apply_backoff_jitter(1, 1.0), Duration::from_millis(1200));
        assert_eq!(apply_backoff_jitter(15, 0.0), Duration::from_millis(12_000));
        assert_eq!(apply_backoff_jitter(15, 0.5), Duration::from_millis(15_000));
        assert_eq!(apply_backoff_jitter(15, 1.0), Duration::from_millis(18_000));
        // Values above WS_MAX_BACKOFF_SECS are clamped to 15s before jitter.
        assert_eq!(apply_backoff_jitter(99, 1.0), Duration::from_millis(18_000));
    }

    #[test]
    fn reconcile_single_flight_guard_skips_overlapping_ticks() {
        let flag = Arc::new(AtomicBool::new(false));
        let g1 = ReconcileFlightGuard::try_acquire(&flag).expect("first acquire");
        assert!(ReconcileFlightGuard::try_acquire(&flag).is_none());
        drop(g1);
        let g2 = ReconcileFlightGuard::try_acquire(&flag).expect("acquire after drop");
        drop(g2);
    }
}
