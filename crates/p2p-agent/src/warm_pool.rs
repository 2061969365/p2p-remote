//! Persistent pre-warmed IPv4 UDP socket pool for zero-STUN-wait P2P offers/answers.
//!
//! Keeps up to [`WARM_POOL_CAPACITY`] pre-bound IPv4 UDP sockets with active STUN
//! mappings refreshed every [`WARM_POOL_KEEPALIVE_INTERVAL`] (`20s`). When the
//! controller URL is loopback, external STUN warming is skipped cleanly.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use tokio::net::UdpSocket;
use tokio::sync::Notify;
use tokio::task::AbortHandle;
use tracing::{debug, trace};

use crate::discovery;

/// Maximum number of pre-bound IPv4 sockets held in the warm pool.
///
/// Sized for 4 consecutive symmetric-NAT punch attempts (3 sockets each) on desktop/server,
/// and capped at 4 sockets on memory-constrained ARM / Android devices.
#[cfg(any(target_arch = "arm", target_os = "android"))]
pub const WARM_POOL_CAPACITY: usize = 4;
#[cfg(not(any(target_arch = "arm", target_os = "android")))]
pub const WARM_POOL_CAPACITY: usize = 12;

/// Background STUN keepalive/refresh cadence (`20s`).
pub const WARM_POOL_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(20);

/// Maximum number of concurrent STUN probes launched per refill batch so warming up to
/// [`WARM_POOL_CAPACITY`] sockets does not flood STUN servers in a single burst.
const WARM_POOL_REFILL_BATCH_SIZE: usize = 4;

/// Gentle pacing delay between consecutive refill batches.
const WARM_POOL_REFILL_BATCH_DELAY: Duration = Duration::from_millis(50);

/// Per-socket STUN timeout used during background warming and keepalive refreshes.
const WARM_STUN_TIMEOUT: Duration = Duration::from_secs(3);

/// A pre-bound IPv4 UDP socket paired with its last observed STUN-mapped address.
#[derive(Debug, Clone)]
pub struct WarmUdpEntry {
    pub socket: Arc<UdpSocket>,
    pub mapped_addr: SocketAddr,
    pub last_stun_at: Instant,
    /// Network epoch this socket was bound/refreshed for; stale epochs are dropped
    /// instead of re-entering the pool after a network change.
    #[doc(hidden)]
    pub network_epoch: u64,
}

impl WarmUdpEntry {
    pub fn as_tuple(&self) -> (Arc<UdpSocket>, SocketAddr, Instant) {
        (
            Arc::clone(&self.socket),
            self.mapped_addr,
            self.last_stun_at,
        )
    }
}

struct PoolState {
    entries: VecDeque<WarmUdpEntry>,
    controller_stun_addr: Option<String>,
    stun_servers: Vec<String>,
    network_epoch: u64,
}

struct WarmPoolInner {
    loopback: bool,
    capacity: usize,
    keepalive_interval: Duration,
    state: StdMutex<PoolState>,
    refill_notify: Notify,
    stopped: AtomicBool,
    all_peers_connected: AtomicBool,
    bg_abort: StdMutex<Option<AbortHandle>>,
}

impl Drop for WarmPoolInner {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Release);
        if let Ok(mut guard) = self.bg_abort.lock() {
            if let Some(handle) = guard.take() {
                handle.abort();
            }
        }
    }
}

/// Thread-safe handle to a persistent pre-warmed IPv4 UDP socket pool.
#[derive(Clone)]
pub struct WarmUdpPool {
    inner: Arc<WarmPoolInner>,
}

impl WarmUdpPool {
    /// Create a new warm pool for `controller_url` and default capacity/interval.
    ///
    /// When `controller_url` is loopback (`discovery::is_loopback_controller`), no
    /// background STUN warming task is spawned. Otherwise, if called inside a Tokio
    /// runtime, the background refill/keepalive task starts immediately.
    pub fn new(controller_url: &str, stun_servers: Vec<String>) -> Self {
        Self::with_options(
            controller_url,
            stun_servers,
            WARM_POOL_CAPACITY,
            WARM_POOL_KEEPALIVE_INTERVAL,
        )
    }

    /// Create a warm pool with custom capacity and keepalive interval.
    pub fn with_options(
        controller_url: &str,
        stun_servers: Vec<String>,
        capacity: usize,
        keepalive_interval: Duration,
    ) -> Self {
        let loopback = discovery::is_loopback_controller(controller_url);
        let pool = Self {
            inner: Arc::new(WarmPoolInner {
                loopback,
                capacity,
                keepalive_interval,
                state: StdMutex::new(PoolState {
                    entries: VecDeque::with_capacity(capacity),
                    controller_stun_addr: None,
                    stun_servers,
                    network_epoch: 0,
                }),
                refill_notify: Notify::new(),
                stopped: AtomicBool::new(false),
                all_peers_connected: AtomicBool::new(false),
                bg_abort: StdMutex::new(None),
            }),
        };
        if !loopback && capacity > 0 {
            pool.ensure_background_task();
        }
        pool
    }

    /// Returns `true` when external STUN warming is disabled due to a loopback controller.
    pub fn is_loopback(&self) -> bool {
        self.inner.loopback
    }

    /// Current number of ready warm entries in the pool.
    pub fn len(&self) -> usize {
        self.inner
            .state
            .lock()
            .map(|s| s.entries.len())
            .unwrap_or(0)
    }

    /// Returns `true` when the pool has no ready entries.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns `true` if the background task has been stopped.
    pub fn is_stopped(&self) -> bool {
        self.inner.stopped.load(Ordering::Acquire)
    }

    /// Hint whether all known online peers already have live P2P sessions so
    /// periodic background STUN keepalive refreshes can be skipped until needed.
    pub fn set_all_peers_connected(&self, all_connected: bool) {
        let prev = self
            .inner
            .all_peers_connected
            .swap(all_connected, Ordering::AcqRel);
        if prev && !all_connected && !self.inner.loopback && !self.is_stopped() {
            self.ensure_background_task();
            self.inner.refill_notify.notify_one();
        }
    }

    /// Returns `true` when periodic STUN keepalive refresh is currently paused
    /// because all known online peers already have live sessions.
    pub fn is_all_peers_connected(&self) -> bool {
        self.inner.all_peers_connected.load(Ordering::Acquire)
    }

    /// Update the controller-hosted STUN address used by warming/keepalive probes and
    /// wake the background task to refill if depleted.
    pub fn set_controller_stun_addr(&self, stun_addr: Option<String>) {
        let normalized = stun_addr
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        if let Ok(mut state) = self.inner.state.lock() {
            state.controller_stun_addr = normalized;
        }
        if !self.inner.loopback && !self.is_stopped() {
            self.ensure_background_task();
            self.inner.refill_notify.notify_one();
        }
    }

    /// Immediately check out up to `count` already-STUN-mapped warm IPv4 sockets (`0ms`).
    ///
    /// Never performs I/O or awaits STUN. Triggers a background refill when the pool
    /// drops below capacity.
    pub fn checkout(&self, count: usize) -> Vec<WarmUdpEntry> {
        if count == 0 {
            return Vec::new();
        }
        let mut taken = Vec::with_capacity(count);
        let needs_refill = if let Ok(mut state) = self.inner.state.lock() {
            let take_n = count.min(state.entries.len());
            for _ in 0..take_n {
                if let Some(entry) = state.entries.pop_front() {
                    taken.push(entry);
                }
            }
            state.entries.len() < self.inner.capacity
        } else {
            false
        };
        if needs_refill && !self.inner.loopback && !self.is_stopped() {
            self.inner.refill_notify.notify_one();
        }
        taken
    }

    /// Non-consuming, non-blocking snapshot of all currently warm STUN-mapped IPv4 addresses.
    pub fn peek_mapped_addrs(&self) -> Vec<SocketAddr> {
        self.inner
            .state
            .lock()
            .map(|state| state.entries.iter().map(|e| e.mapped_addr).collect())
            .unwrap_or_default()
    }

    /// Return warm entries back to the pool (e.g. after discovery reuses them without
    /// consuming them for a session), keeping at most `capacity` entries.
    pub fn return_entries(&self, entries: Vec<WarmUdpEntry>) {
        if entries.is_empty() {
            return;
        }
        if let Ok(mut state) = self.inner.state.lock() {
            for entry in entries {
                if entry.network_epoch != state.network_epoch {
                    debug!("WarmUdpPool dropped a socket bound for a previous network");
                    continue;
                }
                if state.entries.len() >= self.inner.capacity {
                    break;
                }
                state.entries.push_back(entry);
            }
        }
    }

    /// Explicitly stop the background keepalive/refill task and clear pooled sockets.
    pub fn stop(&self) {
        self.inner.stopped.store(true, Ordering::Release);
        if let Ok(mut guard) = self.inner.bg_abort.lock() {
            if let Some(handle) = guard.take() {
                handle.abort();
            }
        }
        if let Ok(mut state) = self.inner.state.lock() {
            state.entries.clear();
        }
    }

    /// Discard every socket cached for the previous network interface and wake the
    /// background task to immediately re-warm `capacity` fresh IPv4 STUN sockets in
    /// bounded batches. Safe no-op for loopback controllers and already-stopped pools.
    pub fn reset_for_network_change(&self) {
        self.inner
            .all_peers_connected
            .store(false, Ordering::Release);
        if let Ok(mut state) = self.inner.state.lock() {
            state.entries.clear();
            state.network_epoch = state.network_epoch.wrapping_add(1);
        }
        if self.inner.loopback || self.is_stopped() {
            return;
        }
        self.ensure_background_task();
        self.inner.refill_notify.notify_one();
    }

    /// Trigger an immediate background refill/refresh cycle if running.
    pub fn trigger_refill(&self) {
        if !self.inner.loopback && !self.is_stopped() {
            self.ensure_background_task();
            self.inner.refill_notify.notify_one();
        }
    }

    /// Insert a pre-built entry directly into the pool (for unit tests).
    #[doc(hidden)]
    pub fn insert_for_test(&self, socket: Arc<UdpSocket>, mapped_addr: SocketAddr) {
        if let Ok(mut state) = self.inner.state.lock() {
            let network_epoch = state.network_epoch;
            if state.entries.len() < self.inner.capacity {
                state.entries.push_back(WarmUdpEntry {
                    socket,
                    mapped_addr,
                    last_stun_at: Instant::now(),
                    network_epoch,
                });
            }
        }
    }

    fn ensure_background_task(&self) {
        if self.inner.loopback || self.is_stopped() {
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let Ok(mut abort_guard) = self.inner.bg_abort.lock() else {
            return;
        };
        if abort_guard.is_some() {
            return;
        }
        let weak = Arc::downgrade(&self.inner);
        let join = handle.spawn(async move {
            let Some(initial) = weak.upgrade() else {
                return;
            };
            let keepalive = initial.keepalive_interval;
            let wait_for_controller_stun = initial
                .state
                .lock()
                .ok()
                .is_some_and(|s| s.controller_stun_addr.is_none());
            if wait_for_controller_stun && !initial.stopped.load(Ordering::Acquire) {
                tokio::select! {
                    _ = initial.refill_notify.notified() => {
                        trace!("WarmUdpPool woken early by controller STUN addr");
                    }
                    _ = tokio::time::sleep(Duration::from_millis(300)) => {
                        trace!("WarmUdpPool initial controller STUN wait elapsed");
                    }
                }
            }
            drop(initial);

            loop {
                let Some(inner) = weak.upgrade() else {
                    break;
                };
                if inner.stopped.load(Ordering::Acquire) {
                    break;
                }
                if !inner.all_peers_connected.load(Ordering::Acquire) {
                    refresh_and_refill(&inner).await;
                } else {
                    trace!(
                        "WarmUdpPool skipping periodic STUN refresh (all known online peers already connected)"
                    );
                }
                let notify_fut = inner.refill_notify.notified();
                tokio::pin!(notify_fut);
                let sleep_fut = tokio::time::sleep(keepalive);
                tokio::pin!(sleep_fut);
                tokio::select! {
                    _ = &mut notify_fut => {
                        trace!("WarmUdpPool woken for immediate refill");
                    }
                    _ = &mut sleep_fut => {
                        trace!("WarmUdpPool keepalive tick");
                    }
                }
            }
        });
        *abort_guard = Some(join.abort_handle());
    }
}

async fn refresh_and_refill(inner: &Arc<WarmPoolInner>) {
    if inner.stopped.load(Ordering::Acquire) || inner.loopback {
        return;
    }

    let cycle_start = Instant::now();
    let epoch = {
        let Ok(state) = inner.state.lock() else {
            return;
        };
        state.network_epoch
    };

    // Phase 1: Refresh stale entries in concurrent bounded batches of at most
    // `WARM_POOL_REFILL_BATCH_SIZE`, keeping fresh entries and remaining unpopped
    // entries in `state.entries` so `checkout()` never sees an emptied pool.
    loop {
        if inner.stopped.load(Ordering::Acquire) {
            return;
        }

        let (stale_batch, stun_servers, controller_stun) = {
            let Ok(mut state) = inner.state.lock() else {
                return;
            };
            if state.network_epoch != epoch {
                debug!("WarmUdpPool aborted refresh for a previous network");
                return;
            }
            let mut batch = Vec::with_capacity(WARM_POOL_REFILL_BATCH_SIZE);
            let mut idx = 0;
            while idx < state.entries.len() && batch.len() < WARM_POOL_REFILL_BATCH_SIZE {
                if state.entries[idx].network_epoch != epoch {
                    state.entries.remove(idx);
                    continue;
                }
                let is_stale = state.entries[idx].last_stun_at < cycle_start
                    && state.entries[idx].last_stun_at.elapsed() >= inner.keepalive_interval;
                if is_stale {
                    if let Some(entry) = state.entries.remove(idx) {
                        batch.push(entry);
                    }
                } else {
                    idx += 1;
                }
            }
            (
                batch,
                state.stun_servers.clone(),
                state.controller_stun_addr.clone(),
            )
        };

        if stale_batch.is_empty() {
            break;
        }

        let futs = stale_batch.into_iter().map(|entry| {
            let stun_servers = stun_servers.clone();
            let controller_stun = controller_stun.clone();
            async move {
                match tokio::time::timeout(
                    WARM_STUN_TIMEOUT,
                    discovery::resolve_socket_public_addr_with_controller_stun(
                        &entry.socket,
                        &stun_servers,
                        controller_stun.as_deref(),
                    ),
                )
                .await
                {
                    Ok(Some(mapped)) if mapped.is_ipv4() => Some(WarmUdpEntry {
                        socket: entry.socket,
                        mapped_addr: mapped,
                        last_stun_at: Instant::now(),
                        network_epoch: epoch,
                    }),
                    _ => {
                        debug!("WarmUdpPool dropped stale socket after STUN refresh failure");
                        None
                    }
                }
            }
        });
        let refreshed_batch: Vec<WarmUdpEntry> = futures_util::future::join_all(futs)
            .await
            .into_iter()
            .flatten()
            .collect();

        if inner.stopped.load(Ordering::Acquire) {
            return;
        }

        if !refreshed_batch.is_empty() {
            if let Ok(mut state) = inner.state.lock() {
                if state.network_epoch != epoch {
                    debug!("WarmUdpPool discarded sockets refreshed for a previous network");
                    return;
                }
                for entry in refreshed_batch {
                    if state.entries.len() >= inner.capacity {
                        break;
                    }
                    state.entries.push_back(entry);
                }
            }
        }
    }

    // Phase 2: Refill any remaining deficit up to `inner.capacity` in bounded batches.
    let mut remaining = {
        let Ok(state) = inner.state.lock() else {
            return;
        };
        if state.network_epoch != epoch {
            debug!("WarmUdpPool aborted refill for a previous network");
            return;
        }
        inner.capacity.saturating_sub(state.entries.len())
    };

    while remaining > 0 && !inner.stopped.load(Ordering::Acquire) {
        let (current_epoch, current_len, stun_servers, controller_stun) = {
            let Ok(state) = inner.state.lock() else {
                return;
            };
            (
                state.network_epoch,
                state.entries.len(),
                state.stun_servers.clone(),
                state.controller_stun_addr.clone(),
            )
        };
        if current_epoch != epoch {
            debug!("WarmUdpPool aborted refill for a previous network");
            return;
        }
        let current_deficit = inner.capacity.saturating_sub(current_len);
        if current_deficit == 0 {
            break;
        }

        let batch_size = remaining
            .min(current_deficit)
            .min(WARM_POOL_REFILL_BATCH_SIZE);
        remaining -= batch_size;

        let futs = (0..batch_size).map(|_| {
            let stun_servers = stun_servers.clone();
            let controller_stun = controller_stun.clone();
            async move {
                let raw_sock = UdpSocket::bind("0.0.0.0:0").await.ok()?;
                p2p_tunnel::tune_udp_socket_buffers(&raw_sock);
                let sock = Arc::new(raw_sock);
                let mapped = tokio::time::timeout(
                    WARM_STUN_TIMEOUT,
                    discovery::resolve_socket_public_addr_with_controller_stun(
                        &sock,
                        &stun_servers,
                        controller_stun.as_deref(),
                    ),
                )
                .await
                .ok()
                .flatten()?;
                if !mapped.is_ipv4() {
                    return None;
                }
                Some(WarmUdpEntry {
                    socket: sock,
                    mapped_addr: mapped,
                    last_stun_at: Instant::now(),
                    network_epoch: epoch,
                })
            }
        });
        let newly_warmed: Vec<WarmUdpEntry> = futures_util::future::join_all(futs)
            .await
            .into_iter()
            .flatten()
            .collect();

        if inner.stopped.load(Ordering::Acquire) {
            return;
        }
        if newly_warmed.is_empty() {
            debug!(
                "WarmUdpPool refill batch yielded no sockets; deferring remaining refill until next cycle"
            );
            break;
        }

        if let Ok(mut state) = inner.state.lock() {
            if state.network_epoch != epoch {
                debug!("WarmUdpPool discarded sockets warmed for a previous network");
                return;
            }
            for entry in newly_warmed {
                if state.entries.len() >= inner.capacity {
                    break;
                }
                state.entries.push_back(entry);
            }
        }

        if remaining > 0 && !inner.stopped.load(Ordering::Acquire) {
            tokio::time::sleep(WARM_POOL_REFILL_BATCH_DELAY).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn warm_pool_loopback_skips_warming_and_stops_cleanly() {
        let pool = WarmUdpPool::new("http://127.0.0.1:18080", Vec::new());
        assert!(pool.is_loopback());
        assert!(pool.is_empty());
        assert!(pool.checkout(2).is_empty());
        pool.set_controller_stun_addr(Some("127.0.0.1:3478".to_string()));
        pool.trigger_refill();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(pool.is_empty());
        pool.stop();
        assert!(pool.is_stopped());
    }

    #[tokio::test]
    async fn warm_pool_instant_checkout_and_return() {
        assert_eq!(WARM_POOL_KEEPALIVE_INTERVAL, Duration::from_secs(20));
        let pool = WarmUdpPool::new("http://127.0.0.1:18080", Vec::new());
        let s1 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let s2 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let a1 = s1.local_addr().unwrap();
        let a2 = s2.local_addr().unwrap();

        pool.insert_for_test(Arc::clone(&s1), a1);
        pool.insert_for_test(Arc::clone(&s2), a2);
        assert_eq!(pool.len(), 2);
        assert_eq!(pool.peek_mapped_addrs(), vec![a1, a2]);
        assert_eq!(pool.len(), 2);

        let start = Instant::now();
        let out = pool.checkout(3);
        let elapsed = start.elapsed();
        assert!(elapsed < Duration::from_millis(50));
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].mapped_addr, a1);
        assert_eq!(out[1].mapped_addr, a2);
        assert!(pool.is_empty());

        pool.return_entries(out);
        assert_eq!(pool.len(), 2);
        pool.stop();
        assert!(pool.is_empty());
    }

    #[tokio::test]
    async fn warm_pool_drop_aborts_background_task() {
        let pool = WarmUdpPool::with_options(
            "https://controller.invalid",
            vec!["127.0.0.1:1".to_string()],
            2,
            Duration::from_secs(25),
        );
        assert!(!pool.is_loopback());
        pool.stop();
        assert!(pool.is_stopped());
    }

    #[tokio::test]
    async fn reset_for_network_change_clears_old_entries_when_loopback_or_stopped() {
        let pool = WarmUdpPool::new("http://127.0.0.1:18080", Vec::new());
        let s1 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let s2 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let a1 = s1.local_addr().unwrap();
        let a2 = s2.local_addr().unwrap();
        pool.insert_for_test(Arc::clone(&s1), a1);
        pool.insert_for_test(Arc::clone(&s2), a2);
        assert_eq!(pool.len(), 2);

        pool.reset_for_network_change();
        assert!(pool.is_empty(), "old network sockets must be cleared");
        assert!(pool.checkout(3).is_empty());
        pool.reset_for_network_change();
        assert!(pool.is_empty());

        let s3 = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let a3 = s3.local_addr().unwrap();
        pool.insert_for_test(Arc::clone(&s3), a3);
        let checked_out = pool.checkout(1);
        assert_eq!(checked_out.len(), 1);
        pool.insert_for_test(Arc::clone(&s1), a1);
        pool.reset_for_network_change();
        assert!(pool.is_empty());
        pool.return_entries(checked_out);
        assert!(
            pool.is_empty(),
            "sockets checked out before the network change must not return"
        );

        let stopped = WarmUdpPool::with_options(
            "https://controller.invalid",
            vec!["127.0.0.1:1".to_string()],
            2,
            Duration::from_secs(25),
        );
        stopped.stop();
        stopped.reset_for_network_change();
        assert!(stopped.is_stopped());
        assert!(stopped.is_empty());
    }

    #[tokio::test]
    async fn warm_pool_waits_for_controller_stun_addr_on_startup() {
        let pool = WarmUdpPool::with_options(
            "https://controller.invalid",
            vec!["192.0.2.1:3478".to_string()],
            2,
            Duration::from_secs(20),
        );
        assert!(!pool.is_loopback());
        // Calling set_controller_stun_addr immediately wakes the initial wait cleanly.
        pool.set_controller_stun_addr(Some("127.0.0.1:1".to_string()));
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(!pool.is_stopped());
        pool.stop();
        assert!(pool.is_stopped());
    }

    #[cfg(not(any(target_arch = "arm", target_os = "android")))]
    #[tokio::test]
    async fn warm_pool_capacity_12_sustains_four_consecutive_checkouts_of_three() {
        assert_eq!(WARM_POOL_CAPACITY, 12);
        assert!(WARM_POOL_REFILL_BATCH_SIZE <= 4);

        let pool = WarmUdpPool::new("http://127.0.0.1:18080", Vec::new());
        for _ in 0..(WARM_POOL_CAPACITY + 2) {
            let sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
            let addr = sock.local_addr().unwrap();
            pool.insert_for_test(sock, addr);
        }
        assert_eq!(pool.len(), 12);

        let mut seen = std::collections::HashSet::new();
        for round in 1..=4 {
            let batch = pool.checkout(3);
            assert_eq!(batch.len(), 3, "round {round} should check out 3 sockets");
            for entry in batch {
                assert!(
                    seen.insert(entry.mapped_addr),
                    "checked-out socket address must be unique"
                );
            }
            assert_eq!(pool.len(), 12 - round * 3);
        }

        assert_eq!(seen.len(), 12);
        assert!(pool.is_empty());
        assert!(pool.checkout(3).is_empty());
    }

    fn build_stun_binding_response(
        req: &[u8],
        mapped_ip: std::net::Ipv4Addr,
        mapped_port: u16,
    ) -> Option<[u8; 32]> {
        if req.len() < 20 {
            return None;
        }
        let mut resp = [0u8; 32];
        // Binding Success Response (0x0101), length 12 bytes, RFC 5389 magic cookie
        resp[0] = 0x01;
        resp[1] = 0x01;
        resp[2] = 0x00;
        resp[3] = 0x0c;
        resp[4..8].copy_from_slice(&0x2112_A442u32.to_be_bytes());
        resp[8..20].copy_from_slice(&req[8..20]);
        // XOR-MAPPED-ADDRESS (0x0020), length 8 bytes, IPv4 family (0x01)
        resp[20] = 0x00;
        resp[21] = 0x20;
        resp[22] = 0x00;
        resp[23] = 0x08;
        resp[24] = 0x00;
        resp[25] = 0x01;
        resp[26..28].copy_from_slice(&(mapped_port ^ 0x2112).to_be_bytes());
        resp[28..32].copy_from_slice(&(u32::from(mapped_ip) ^ 0x2112_A442).to_be_bytes());
        Some(resp)
    }

    async fn spawn_gated_mock_stun_server() -> (
        SocketAddr,
        tokio::sync::watch::Sender<bool>,
        tokio::sync::watch::Receiver<usize>,
        tokio::task::JoinHandle<()>,
    ) {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = server.local_addr().unwrap();
        let (gate_tx, mut gate_rx) = tokio::sync::watch::channel(false);
        let (seen_tx, seen_rx) = tokio::sync::watch::channel(0usize);
        let mapped_ip = std::net::Ipv4Addr::new(203, 0, 113, 10);

        let handle = tokio::spawn(async move {
            let mut buf = [0u8; 512];
            let mut seen_peers = std::collections::HashSet::new();
            let mut pending: Vec<(Vec<u8>, SocketAddr)> = Vec::new();
            loop {
                tokio::select! {
                    recv = server.recv_from(&mut buf) => {
                        let Ok((n, peer)) = recv else {
                            break;
                        };
                        if seen_peers.insert(peer) {
                            let _ = seen_tx.send(seen_peers.len());
                        }
                        if *gate_rx.borrow() {
                            if let Some(resp) =
                                build_stun_binding_response(&buf[..n], mapped_ip, peer.port())
                            {
                                let _ = server.send_to(&resp, peer).await;
                            }
                        } else {
                            pending.push((buf[..n].to_vec(), peer));
                        }
                    }
                    changed = gate_rx.changed(), if !*gate_rx.borrow() => {
                        if changed.is_err() {
                            break;
                        }
                        if *gate_rx.borrow() {
                            for (req, peer) in pending.drain(..) {
                                if let Some(resp) =
                                    build_stun_binding_response(&req, mapped_ip, peer.port())
                                {
                                    let _ = server.send_to(&resp, peer).await;
                                }
                            }
                        }
                    }
                }
            }
        });

        (addr, gate_tx, seen_rx, handle)
    }

    #[tokio::test]
    async fn warm_pool_refresh_keeps_fresh_and_unpopped_entries_available_for_checkout() {
        let (stun_addr, gate_tx, mut seen_rx, server_task) = spawn_gated_mock_stun_server().await;

        let inner = Arc::new(WarmPoolInner {
            loopback: false,
            capacity: WARM_POOL_CAPACITY,
            keepalive_interval: WARM_POOL_KEEPALIVE_INTERVAL,
            state: StdMutex::new(PoolState {
                entries: VecDeque::with_capacity(WARM_POOL_CAPACITY),
                controller_stun_addr: None,
                stun_servers: vec![stun_addr.to_string()],
                network_epoch: 0,
            }),
            refill_notify: Notify::new(),
            stopped: AtomicBool::new(false),
            all_peers_connected: AtomicBool::new(false),
            bg_abort: StdMutex::new(None),
        });
        let pool = WarmUdpPool {
            inner: Arc::clone(&inner),
        };

        let stale_ts = Instant::now() - (WARM_POOL_KEEPALIVE_INTERVAL + Duration::from_secs(10));
        let fresh_ts = Instant::now();
        let mut fresh_addrs = Vec::new();

        let mut initial_entries = Vec::with_capacity(WARM_POOL_CAPACITY);
        for i in 0..WARM_POOL_CAPACITY {
            let sock = Arc::new(UdpSocket::bind("0.0.0.0:0").await.unwrap());
            let mapped = SocketAddr::from(([198, 51, 100, 1], 40000 + i as u16));
            let is_fresh = i >= 8;
            if is_fresh {
                fresh_addrs.push(mapped);
            }
            initial_entries.push(WarmUdpEntry {
                socket: sock,
                mapped_addr: mapped,
                last_stun_at: if is_fresh { fresh_ts } else { stale_ts },
                network_epoch: 0,
            });
        }
        {
            let mut state = inner.state.lock().unwrap();
            state.entries.extend(initial_entries);
        }
        assert_eq!(pool.len(), WARM_POOL_CAPACITY);

        let inner_for_refresh = Arc::clone(&inner);
        let refresh_task = tokio::spawn(async move {
            refresh_and_refill(&inner_for_refresh).await;
        });

        // Wait until the first bounded stale batch (4 sockets) is actively refreshing.
        tokio::time::timeout(Duration::from_secs(2), async {
            while *seen_rx.borrow() < WARM_POOL_REFILL_BATCH_SIZE {
                seen_rx.changed().await.unwrap();
            }
        })
        .await
        .expect("first stale batch should issue STUN probes");
        tokio::task::yield_now().await;

        // While batch 1 (4 stale entries) is in-flight, the remaining 8 entries (4 fresh +
        // 4 unpopped stale) MUST remain in state.entries for immediate 0ms checkout.
        assert_eq!(
            *seen_rx.borrow(),
            WARM_POOL_REFILL_BATCH_SIZE,
            "refresh must be bounded to WARM_POOL_REFILL_BATCH_SIZE concurrent probes"
        );
        assert_eq!(
            pool.len(),
            WARM_POOL_CAPACITY - WARM_POOL_REFILL_BATCH_SIZE,
            "pool must never drain to 0 during refresh"
        );
        let available = pool.peek_mapped_addrs();
        for fresh_addr in &fresh_addrs {
            assert!(
                available.contains(fresh_addr),
                "fresh entry {fresh_addr} must remain untouched in pool during refresh"
            );
        }

        let start = Instant::now();
        let checked_out = pool.checkout(3);
        assert!(start.elapsed() < Duration::from_millis(50));
        assert_eq!(checked_out.len(), 3);
        assert_eq!(
            pool.len(),
            WARM_POOL_CAPACITY - WARM_POOL_REFILL_BATCH_SIZE - 3
        );
        pool.return_entries(checked_out);

        // Release STUN replies so batch 1 and batch 2 complete cleanly.
        let _ = gate_tx.send(true);
        tokio::time::timeout(Duration::from_secs(5), refresh_task)
            .await
            .expect("refresh_and_refill should complete")
            .expect("refresh_and_refill task panicked");

        assert_eq!(pool.len(), WARM_POOL_CAPACITY);
        assert_eq!(
            *seen_rx.borrow(),
            8,
            "only the 8 stale entries should have been STUN-refreshed; 4 fresh entries stay untouched"
        );
        let all_fresh = inner
            .state
            .lock()
            .unwrap()
            .entries
            .iter()
            .all(|e| e.last_stun_at.elapsed() < WARM_POOL_KEEPALIVE_INTERVAL);
        assert!(all_fresh, "all pooled entries should be fresh after refresh");

        server_task.abort();
    }

    #[tokio::test]
    async fn warm_pool_refresh_all_stale_entries_never_drains_pool_to_zero() {
        let (stun_addr, gate_tx, mut seen_rx, server_task) = spawn_gated_mock_stun_server().await;

        let inner = Arc::new(WarmPoolInner {
            loopback: false,
            capacity: WARM_POOL_CAPACITY,
            keepalive_interval: WARM_POOL_KEEPALIVE_INTERVAL,
            state: StdMutex::new(PoolState {
                entries: VecDeque::with_capacity(WARM_POOL_CAPACITY),
                controller_stun_addr: None,
                stun_servers: vec![stun_addr.to_string()],
                network_epoch: 0,
            }),
            refill_notify: Notify::new(),
            stopped: AtomicBool::new(false),
            all_peers_connected: AtomicBool::new(false),
            bg_abort: StdMutex::new(None),
        });
        let pool = WarmUdpPool {
            inner: Arc::clone(&inner),
        };

        let stale_ts = Instant::now() - (WARM_POOL_KEEPALIVE_INTERVAL + Duration::from_secs(10));
        let mut initial_entries = Vec::with_capacity(WARM_POOL_CAPACITY);
        for i in 0..WARM_POOL_CAPACITY {
            let sock = Arc::new(UdpSocket::bind("0.0.0.0:0").await.unwrap());
            let mapped = SocketAddr::from(([198, 51, 100, 2], 41000 + i as u16));
            initial_entries.push(WarmUdpEntry {
                socket: sock,
                mapped_addr: mapped,
                last_stun_at: stale_ts,
                network_epoch: 0,
            });
        }
        {
            let mut state = inner.state.lock().unwrap();
            state.entries.extend(initial_entries);
        }

        let inner_for_refresh = Arc::clone(&inner);
        let refresh_task = tokio::spawn(async move {
            refresh_and_refill(&inner_for_refresh).await;
        });

        tokio::time::timeout(Duration::from_secs(2), async {
            while *seen_rx.borrow() < WARM_POOL_REFILL_BATCH_SIZE {
                seen_rx.changed().await.unwrap();
            }
        })
        .await
        .expect("first stale batch should issue STUN probes");
        tokio::task::yield_now().await;

        // Even when all 12 entries are stale, 8 stay in the pool while 4 refresh concurrently.
        assert_eq!(*seen_rx.borrow(), WARM_POOL_REFILL_BATCH_SIZE);
        assert_eq!(
            pool.len(),
            WARM_POOL_CAPACITY - WARM_POOL_REFILL_BATCH_SIZE
        );
        let checked_out = pool.checkout(3);
        assert_eq!(checked_out.len(), 3);
        pool.return_entries(checked_out);

        let _ = gate_tx.send(true);
        tokio::time::timeout(Duration::from_secs(5), refresh_task)
            .await
            .expect("refresh_and_refill should complete")
            .expect("refresh_and_refill task panicked");

        assert_eq!(pool.len(), WARM_POOL_CAPACITY);
        assert_eq!(*seen_rx.borrow(), WARM_POOL_CAPACITY);
        let all_fresh = inner
            .state
            .lock()
            .unwrap()
            .entries
            .iter()
            .all(|e| e.last_stun_at.elapsed() < Duration::from_secs(5));
        assert!(all_fresh, "all 12 stale entries should now be freshly stamped");

        server_task.abort();
    }
}
