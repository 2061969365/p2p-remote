use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures_util::future::join_all;
use p2p_proto::{
    ControllerToAgent, DeviceInfo, LinkStatus, MemberConfig, NetworkConfig, NetworkMode,
    PeerEndpointInfo, PowerActionKind, PowerResult, RpcData, RpcOp, UpdateStage,
};
use sha2::Sha256;
use thiserror::Error;
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{broadcast, mpsc, oneshot, watch, RwLock};
use tracing::warn;

use crate::auth::MasterToken;
use crate::store::{Store, StoreError};
use crate::updates::{
    load_unified_manifest, normalize_version, UnifiedReleaseManifest, UpdateJob,
    MAX_UPDATE_HISTORY, UPDATE_ACK_TIMEOUT_SECS, UPDATE_DOWNLOAD_TIMEOUT_SECS,
    UPDATE_RESTART_TIMEOUT_SECS,
};

/// Window in seconds after the last heartbeat during which a device is considered online
/// if its control WebSocket is not currently tracked and it has not cleanly disconnected.
pub const HEARTBEAT_ONLINE_SECS: u64 = 45;

/// Minimum interval in seconds between SQLite writes for unchanged device heartbeats.
pub const HEARTBEAT_PERSIST_INTERVAL_SECS: i64 = 300;

/// Maximum age in seconds of a reported link before it is pruned as stale.
pub const LINK_STALE_SECS: u64 = 15;

/// Capacity of the real-time SSE broadcast event channel.
pub const EVENTS_CHANNEL_CAP: usize = 128;

/// Bounded per-agent channel capacity for control/signaling frames.
pub const AGENT_CONTROL_QUEUE_CAP: usize = 64;

/// Bounded per-agent channel capacity for file-proxy frames.
pub const AGENT_PROXY_QUEUE_CAP: usize = 64;

/// Maximum number of concurrent active chunked emergency proxy upload sessions.
pub const CHUNKED_PROXY_UPLOAD_MAX_SESSIONS: usize = 32;

/// Idle TTL before an abandoned chunked emergency proxy upload session is reaped (15 minutes).
pub const CHUNKED_PROXY_UPLOAD_IDLE_TTL: Duration = Duration::from_secs(15 * 60);

/// In-memory state for an active multi-request chunked emergency proxy upload session.
pub struct ChunkedUploadSession {
    pub upload_id: String,
    pub device: String,
    pub target_path: String,
    pub temp_path: String,
    pub total_size: Option<u64>,
    pub overwrite: bool,
    pub received_bytes: u64,
    pub wrote_any: bool,
    pub hasher: Sha256,
    pub last_activity: Instant,
    pub closed: bool,
}

type ProxyUploadSessionMap = HashMap<String, Arc<tokio::sync::Mutex<ChunkedUploadSession>>>;

/// Prioritized, bounded outbound channels to a connected agent WebSocket.
#[derive(Clone)]
pub struct AgentSender {
    pub control_tx: mpsc::Sender<ControllerToAgent>,
    pub proxy_tx: mpsc::Sender<ControllerToAgent>,
    revoke_tx: watch::Sender<bool>,
}

/// Lightweight send failure returned by [`AgentSender::try_send`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentSendError {
    Full,
    Closed,
}

impl AgentSender {
    pub fn channel_pair() -> (
        Self,
        mpsc::Receiver<ControllerToAgent>,
        mpsc::Receiver<ControllerToAgent>,
    ) {
        let (sender, control_rx, proxy_rx, _revoke_rx) = Self::channel_pair_with_revoke();
        (sender, control_rx, proxy_rx)
    }

    pub fn channel_pair_with_revoke() -> (
        Self,
        mpsc::Receiver<ControllerToAgent>,
        mpsc::Receiver<ControllerToAgent>,
        watch::Receiver<bool>,
    ) {
        let (control_tx, control_rx) = mpsc::channel(AGENT_CONTROL_QUEUE_CAP);
        let (proxy_tx, proxy_rx) = mpsc::channel(AGENT_PROXY_QUEUE_CAP);
        let (revoke_tx, revoke_rx) = watch::channel(false);
        (
            Self {
                control_tx,
                proxy_tx,
                revoke_tx,
            },
            control_rx,
            proxy_rx,
            revoke_rx,
        )
    }

    /// Signals the WebSocket tasks that own this sender to close immediately.
    pub fn revoke(&self) {
        let _ = self.revoke_tx.send_replace(true);
    }

    pub fn try_send(&self, msg: ControllerToAgent) -> Result<(), AgentSendError> {
        let res = match msg {
            ControllerToAgent::FileProxyRequest { .. } => self.proxy_tx.try_send(msg),
            other => self.control_tx.try_send(other),
        };
        res.map_err(|err| match err {
            TrySendError::Full(_) => AgentSendError::Full,
            TrySendError::Closed(_) => AgentSendError::Closed,
        })
    }
}

/// Reply payload returned by an agent for a `FileProxyRequest`.
#[derive(Debug, Clone)]
pub struct FileProxyReply {
    pub ok: bool,
    pub error: Option<String>,
    pub data: Option<RpcData>,
}

/// Errors produced when dispatching an opt-in emergency file-proxy request.
#[derive(Debug, Error)]
pub enum ProxyError {
    #[error("power actions are forbidden over file proxy")]
    PowerActionForbidden,
    #[error("target device '{0}' is offline")]
    AgentOffline(String),
    #[error("target device '{0}' control queue is full (backpressure)")]
    Backpressure(String),
    #[error("file proxy request timed out")]
    Timeout,
    #[error("file proxy request canceled (agent disconnected)")]
    Canceled,
    #[error("{0}")]
    Remote(String),
}

type PendingProxyMap = HashMap<String, (String, u64, oneshot::Sender<FileProxyReply>)>;

struct PendingProxyGuard {
    map: Arc<Mutex<PendingProxyMap>>,
    request_id: String,
    active: bool,
}

impl PendingProxyGuard {
    fn disarm(&mut self) {
        self.active = false;
    }
}

impl Drop for PendingProxyGuard {
    fn drop(&mut self) {
        if self.active {
            if let Ok(mut pending) = self.map.lock() {
                pending.remove(&self.request_id);
            }
        }
    }
}

#[derive(Clone)]
struct ConnectedAgent {
    conn_id: u64,
    tx: AgentSender,
}

#[derive(Clone)]
struct PersistedDeviceMeta {
    persisted_at_unix: i64,
    snapshot: DeviceInfo,
}

fn device_metadata_changed(prev: &DeviceInfo, current: &DeviceInfo) -> bool {
    prev.device_id != current.device_id
        || prev.name != current.name
        || prev.os != current.os
        || prev.arch != current.arch
        || prev.version != current.version
        || prev.online != current.online
        || prev.nat_type != current.nat_type
        || prev.port_step != current.port_step
        || prev.ipv4_candidates != current.ipv4_candidates
        || prev.ipv6_candidates != current.ipv6_candidates
        || prev.virtual_ip != current.virtual_ip
        || prev.capabilities != current.capabilities
}

fn peer_endpoint_online(device: &DeviceInfo, live_ids: &HashSet<String>, now: u64) -> bool {
    live_ids.contains(&device.device_id)
        || (device.online
            && device.last_seen_unix > 0
            && now.saturating_sub(device.last_seen_unix) <= HEARTBEAT_ONLINE_SECS)
}

fn peer_endpoint_from_device(device: DeviceInfo, online: bool) -> PeerEndpointInfo {
    PeerEndpointInfo {
        device_id: device.device_id,
        nat_type: device.nat_type,
        port_step: device.port_step,
        ipv4_candidates: device.ipv4_candidates,
        ipv6_candidates: device.ipv6_candidates,
        online,
    }
}

fn device_is_online(online_flag: bool, last_seen_unix: u64, has_live_ws: bool, now: u64) -> bool {
    has_live_ws
        || (online_flag
            && last_seen_unix > 0
            && now.saturating_sub(last_seen_unix) <= HEARTBEAT_ONLINE_SECS)
}

fn prune_removed_devices_from_network(
    config: &mut NetworkConfig,
    removed_ids: &HashSet<String>,
) -> bool {
    let members_before = config.members.len();
    let mappings_before = config.port_mappings.len();
    config
        .members
        .retain(|member| !removed_ids.contains(&member.device_id));
    config.port_mappings.retain(|rule| {
        !removed_ids.contains(&rule.source_device_id)
            && !removed_ids.contains(&rule.target_device_id)
    });
    config.members.len() != members_before || config.port_mappings.len() != mappings_before
}

/// Reply payload from an agent for a controller-mediated power control request.
#[derive(Debug)]
pub struct PowerControlReply {
    pub ok: bool,
    pub result: Option<PowerResult>,
    pub error: Option<String>,
}

type PendingPowerMap = HashMap<String, (String, u64, oneshot::Sender<PowerControlReply>)>;

struct PendingPowerGuard {
    map: Arc<Mutex<PendingPowerMap>>,
    request_id: String,
    active: bool,
}

impl Drop for PendingPowerGuard {
    fn drop(&mut self) {
        if self.active {
            if let Ok(mut pending) = self.map.lock() {
                pending.remove(&self.request_id);
            }
        }
    }
}

/// Shared control-plane state. Holds metadata, signaling channels, and transient in-memory
/// request/response waiters for the opt-in emergency file proxy (zero disk writes).
#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    pub master_token: MasterToken,
    pub public_url: String,
    pub fallback_public_url: Option<String>,
    pub trust_proxy_headers: bool,
    public_url_dynamic: bool,
    pub web_dir: PathBuf,
    pub releases_dir: PathBuf,
    pub stun_public_addr: Option<String>,
    pub events_tx: broadcast::Sender<String>,
    shutdown_tx: watch::Sender<bool>,
    next_conn_id: Arc<AtomicU64>,
    next_proxy_req_id: Arc<AtomicU64>,
    next_update_job_id: Arc<AtomicU64>,
    delete_epoch: Arc<AtomicU64>,
    online_agents: Arc<RwLock<HashMap<String, ConnectedAgent>>>,
    last_seen_mem: Arc<RwLock<HashMap<String, i64>>>,
    last_persisted_devices: Arc<RwLock<HashMap<String, PersistedDeviceMeta>>>,
    links: Arc<RwLock<HashMap<(String, String), LinkStatus>>>,
    pending_file_proxy: Arc<Mutex<PendingProxyMap>>,
    pending_power_control: Arc<Mutex<PendingPowerMap>>,
    proxy_upload_sessions: Arc<Mutex<ProxyUploadSessionMap>>,
    update_jobs: Arc<RwLock<HashMap<String, UpdateJob>>>,
    manifest_cache: Arc<RwLock<Option<(u64, UnifiedReleaseManifest)>>>,
    cached_config: Arc<RwLock<NetworkConfig>>,
    network_config_write_lock: Arc<tokio::sync::Mutex<()>>,
    allow_file_proxy_cached: Arc<AtomicBool>,
}

impl AppState {
    pub fn new(
        store: Store,
        master_token: MasterToken,
        public_url: String,
        web_dir: PathBuf,
    ) -> Self {
        let initial_config = store.get_network_config().unwrap_or_default();
        let initial_proxy = initial_config.allow_file_proxy;
        let (events_tx, _) = broadcast::channel(EVENTS_CHANNEL_CAP);
        let (shutdown_tx, _) = watch::channel(false);
        Self {
            store,
            master_token,
            public_url: public_url.trim_end_matches('/').to_string(),
            fallback_public_url: None,
            trust_proxy_headers: false,
            public_url_dynamic: false,
            web_dir,
            releases_dir: PathBuf::from("releases"),
            stun_public_addr: None,
            events_tx,
            shutdown_tx,
            next_conn_id: Arc::new(AtomicU64::new(1)),
            next_proxy_req_id: Arc::new(AtomicU64::new(1)),
            next_update_job_id: Arc::new(AtomicU64::new(1)),
            delete_epoch: Arc::new(AtomicU64::new(0)),
            online_agents: Arc::new(RwLock::new(HashMap::new())),
            last_seen_mem: Arc::new(RwLock::new(HashMap::new())),
            last_persisted_devices: Arc::new(RwLock::new(HashMap::new())),
            links: Arc::new(RwLock::new(HashMap::new())),
            pending_file_proxy: Arc::new(Mutex::new(HashMap::new())),
            pending_power_control: Arc::new(Mutex::new(HashMap::new())),
            proxy_upload_sessions: Arc::new(Mutex::new(HashMap::new())),
            update_jobs: Arc::new(RwLock::new(HashMap::new())),
            manifest_cache: Arc::new(RwLock::new(None)),
            cached_config: Arc::new(RwLock::new(initial_config)),
            network_config_write_lock: Arc::new(tokio::sync::Mutex::new(())),
            allow_file_proxy_cached: Arc::new(AtomicBool::new(initial_proxy)),
        }
    }

    pub fn with_stun_public_addr(mut self, stun_public_addr: Option<String>) -> Self {
        self.stun_public_addr = stun_public_addr;
        self
    }

    pub fn with_fallback_public_url(mut self, fallback_public_url: Option<String>) -> Self {
        self.fallback_public_url = fallback_public_url
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|s| !s.is_empty());
        self
    }

    pub fn with_trust_proxy_headers(mut self, enabled: bool) -> Self {
        self.trust_proxy_headers = enabled;
        self
    }

    pub fn with_releases_dir(mut self, releases_dir: PathBuf) -> Self {
        self.releases_dir = releases_dir;
        self
    }

    /// When enabled, request-scoped endpoint URLs derive from a validated `Host`
    /// header and fall back to `public_url` only if the header is missing/invalid.
    pub fn with_dynamic_public_url(mut self, enabled: bool) -> Self {
        self.public_url_dynamic = enabled;
        self
    }

    pub fn derives_public_url_from_host(&self) -> bool {
        self.public_url_dynamic
    }

    /// Publishes a lightweight SSE notification (`{"kind":..., "ts":...}`).
    pub fn emit_event(&self, kind: &str) {
        let payload = serde_json::json!({
            "kind": kind,
            "ts": unix_now(),
        })
        .to_string();
        let _ = self.events_tx.send(payload);
    }

    /// Publishes a structured JSON SSE payload directly on `events_tx`.
    pub fn emit_event_payload(&self, payload: serde_json::Value) {
        let _ = self.events_tx.send(payload.to_string());
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<String> {
        self.events_tx.subscribe()
    }

    pub fn subscribe_shutdown(&self) -> watch::Receiver<bool> {
        self.shutdown_tx.subscribe()
    }

    pub fn notify_shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }

    pub async fn cached_network_config(&self) -> NetworkConfig {
        self.cached_config.read().await.clone()
    }

    pub async fn set_cached_network_config(&self, config: NetworkConfig) {
        self.allow_file_proxy_cached
            .store(config.allow_file_proxy, Ordering::Release);
        *self.cached_config.write().await = config;
    }

    /// Persists `config` to SQLite via `spawn_blocking` without holding `cached_config`
    /// across I/O, then updates the in-memory cache.
    pub async fn update_network_config(&self, config: NetworkConfig) -> Result<(), StoreError> {
        let _write_guard = self.network_config_write_lock.lock().await;
        self.store.set_network_config_async(config.clone()).await?;
        self.set_cached_network_config(config).await;
        Ok(())
    }

    /// Returns all devices from SQLite merged with real-time in-memory `last_seen_unix`.
    pub async fn list_devices(&self) -> Result<Vec<DeviceInfo>, StoreError> {
        let mut devices = self.store.list_devices_async().await?;
        let mem = self.last_seen_mem.read().await;
        for dev in &mut devices {
            if let Some(&ts) = mem.get(&dev.device_id) {
                if ts > 0 {
                    dev.last_seen_unix = dev.last_seen_unix.max(ts as u64);
                }
            }
        }
        Ok(devices)
    }

    /// Returns a single device from SQLite merged with real-time in-memory `last_seen_unix`.
    pub async fn get_device(&self, device_id: &str) -> Result<Option<DeviceInfo>, StoreError> {
        let mut device = self.store.get_device_async(device_id.to_string()).await?;
        if let Some(ref mut dev) = device {
            let mem = self.last_seen_mem.read().await;
            if let Some(&ts) = mem.get(&dev.device_id) {
                if ts > 0 {
                    dev.last_seen_unix = dev.last_seen_unix.max(ts as u64);
                }
            }
        }
        Ok(device)
    }

    pub fn is_file_proxy_enabled(&self) -> bool {
        self.allow_file_proxy_cached.load(Ordering::Acquire)
    }

    pub fn alloc_conn_id(&self) -> u64 {
        self.next_conn_id.fetch_add(1, Ordering::Relaxed)
    }

    pub async fn register_agent(&self, device_id: String, conn_id: u64, tx: AgentSender) {
        let replaced = {
            let mut agents = self.online_agents.write().await;
            agents.insert(device_id.clone(), ConnectedAgent { conn_id, tx })
        };
        if let Some(prev) = replaced {
            if prev.conn_id != conn_id {
                prev.tx.revoke();
                self.cancel_pending_file_proxy_conn(&device_id, prev.conn_id);
                self.cancel_pending_power_control_conn(&device_id, prev.conn_id);
            }
        }
    }

    /// Registers a live agent and persists its device record via `spawn_blocking`
    /// without holding `online_agents` across SQLite I/O. Replaced connections are
    /// revoked, and a concurrent delete race cannot resurrect a deleted row.
    pub async fn register_agent_with_device(
        &self,
        device: &DeviceInfo,
        conn_id: u64,
        tx: AgentSender,
    ) -> Result<(), StoreError> {
        let device_id = device.device_id.clone();
        let reg_ts = if device.last_seen_unix > 0 {
            device.last_seen_unix as i64
        } else {
            unix_now() as i64
        };
        let previous = {
            let mut agents = self.online_agents.write().await;
            agents.insert(device_id.clone(), ConnectedAgent { conn_id, tx })
        };
        if let Some(prev) = previous {
            if prev.conn_id != conn_id {
                prev.tx.revoke();
                self.cancel_pending_file_proxy_conn(&device_id, prev.conn_id);
                self.cancel_pending_power_control_conn(&device_id, prev.conn_id);
            }
        }

        let epoch_before = self.delete_epoch.load(Ordering::Acquire);
        if let Err(err) = self.store.upsert_device_async(device.clone()).await {
            let mut agents = self.online_agents.write().await;
            if agents
                .get(&device_id)
                .is_some_and(|current| current.conn_id == conn_id)
            {
                agents.remove(&device_id);
            }
            return Err(err);
        }

        let active_conn = {
            let agents = self.online_agents.read().await;
            agents.get(&device_id).map(|a| a.conn_id)
        };
        match active_conn {
            Some(id) if id == conn_id => {
                {
                    let mut mem = self.last_seen_mem.write().await;
                    let entry = mem.entry(device_id.clone()).or_insert(reg_ts);
                    if reg_ts > *entry {
                        *entry = reg_ts;
                    }
                }
                self.last_persisted_devices.write().await.insert(
                    device_id,
                    PersistedDeviceMeta {
                        persisted_at_unix: reg_ts,
                        snapshot: device.clone(),
                    },
                );
            }
            None if self.delete_epoch.load(Ordering::Acquire) != epoch_before => {
                let _ = self.store.delete_device_async(device_id.clone()).await;
                self.last_seen_mem.write().await.remove(&device_id);
                self.last_persisted_devices.write().await.remove(&device_id);
            }
            _ => {}
        }
        Ok(())
    }

    /// Ensures a newly registered device is included in `network_config.members`
    /// with a unique `virtual_ip` when running in TUN/mesh modes (`mode != PortForward`).
    /// Returns `(current_config, changed)` so callers can broadcast updates when modified.
    /// Never holds `cached_config` across SQLite I/O.
    pub async fn ensure_device_in_network_members(
        &self,
        device: &DeviceInfo,
    ) -> (NetworkConfig, bool) {
        let _write_guard = self.network_config_write_lock.lock().await;
        let cfg = self.cached_config.read().await.clone();
        if cfg.mode == NetworkMode::PortForward {
            return (cfg, false);
        }

        let mut next = cfg.clone();
        let mut needs_save = false;
        match next
            .members
            .iter()
            .find(|m| m.device_id == device.device_id)
        {
            Some(existing) => {
                if existing
                    .virtual_ip
                    .as_deref()
                    .is_none_or(|ip| ip.trim().is_empty())
                {
                    needs_save = true;
                }
            }
            None => {
                next.members.push(MemberConfig {
                    device_id: device.device_id.clone(),
                    name: device.name.clone(),
                    virtual_ip: None,
                    shared_routes: Vec::new(),
                    role_hint: None,
                });
                needs_save = true;
            }
        }

        if !needs_save {
            return (cfg, false);
        }

        crate::api::reconcile_member_virtual_ips(&mut next);
        next.updated_at_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        if let Err(err) = self.store.set_network_config_async(next.clone()).await {
            warn!(
                device_id = %device.device_id,
                error = %err,
                "failed to persist auto-added network member"
            );
            return (cfg, false);
        }

        self.set_cached_network_config(next.clone()).await;
        (next, true)
    }

    pub async fn is_active_conn(&self, device_id: &str, conn_id: u64) -> bool {
        self.online_agents
            .read()
            .await
            .get(device_id)
            .is_some_and(|agent| agent.conn_id == conn_id)
    }

    /// Updates in-memory `last_seen_unix` immediately when `conn_id` owns `device.device_id`,
    /// coalescing SQLite writes so unchanged heartbeats only persist at most once per
    /// `HEARTBEAT_PERSIST_INTERVAL_SECS` (5 minutes) while metadata changes persist immediately.
    /// Never holds `online_agents` across SQLite I/O.
    pub async fn heartbeat_device_if_owner(
        &self,
        device: &DeviceInfo,
        conn_id: u64,
    ) -> Result<bool, StoreError> {
        let owns = {
            let agents = self.online_agents.read().await;
            agents
                .get(&device.device_id)
                .is_some_and(|agent| agent.conn_id == conn_id)
        };
        if !owns {
            return Ok(false);
        }

        let hb_ts = if device.last_seen_unix > 0 {
            device.last_seen_unix as i64
        } else {
            unix_now() as i64
        };

        {
            let mut mem = self.last_seen_mem.write().await;
            let entry = mem.entry(device.device_id.clone()).or_insert(hb_ts);
            if hb_ts > *entry {
                *entry = hb_ts;
            }
        }

        let should_persist = {
            let persisted = self.last_persisted_devices.read().await;
            match persisted.get(&device.device_id) {
                None => true,
                Some(prev) => {
                    device_metadata_changed(&prev.snapshot, device)
                        || hb_ts.saturating_sub(prev.persisted_at_unix)
                            >= HEARTBEAT_PERSIST_INTERVAL_SECS
                }
            }
        };

        if !should_persist {
            return Ok(true);
        }

        let epoch_before = self.delete_epoch.load(Ordering::Acquire);
        self.store.upsert_device_async(device.clone()).await?;

        if self.is_active_conn(&device.device_id, conn_id).await {
            self.last_persisted_devices.write().await.insert(
                device.device_id.clone(),
                PersistedDeviceMeta {
                    persisted_at_unix: hb_ts,
                    snapshot: device.clone(),
                },
            );
            Ok(true)
        } else {
            if !self.has_live_ws(&device.device_id).await
                && self.delete_epoch.load(Ordering::Acquire) != epoch_before
            {
                let _ = self
                    .store
                    .delete_device_async(device.device_id.clone())
                    .await;
                self.last_seen_mem.write().await.remove(&device.device_id);
                self.last_persisted_devices
                    .write()
                    .await
                    .remove(&device.device_id);
            }
            Ok(false)
        }
    }

    /// Deletes a device from the store and revokes its live connection without holding
    /// `online_agents` across SQLite I/O. Links, network members, and port mappings that
    /// reference the device are cascaded away as well.
    pub async fn delete_device_and_revoke(&self, device_id: &str) -> Result<bool, StoreError> {
        self.delete_epoch.fetch_add(1, Ordering::AcqRel);
        let removed = {
            let mut agents = self.online_agents.write().await;
            agents.remove(device_id)
        };
        if let Some(prev) = removed {
            prev.tx.revoke();
            self.cancel_pending_file_proxy_conn(device_id, prev.conn_id);
            self.cancel_pending_power_control_conn(device_id, prev.conn_id);
        }
        self.last_seen_mem.write().await.remove(device_id);
        self.last_persisted_devices.write().await.remove(device_id);

        let tombstone = self
            .store
            .get_device_async(device_id.to_string())
            .await
            .ok()
            .flatten();
        let deleted = self.store.delete_device_async(device_id.to_string()).await?;
        if !deleted {
            return Ok(false);
        }

        let links_changed = {
            let mut links = self.links.write().await;
            let before = links.len();
            links.retain(|(from, to), _| from != device_id && to != device_id);
            links.len() != before
        };
        self.cancel_pending_file_proxy(device_id);
        self.cancel_pending_power_control(device_id);
        if links_changed {
            self.emit_event("links");
        }

        let mut removed_ids = HashSet::new();
        removed_ids.insert(device_id.to_string());
        let network_result = self.prune_network_config_for_devices(&removed_ids).await;
        if matches!(&network_result, Ok(true)) {
            self.emit_event("network");
        }

        let extra_offline: Vec<PeerEndpointInfo> = tombstone
            .into_iter()
            .map(|device| peer_endpoint_from_device(device, false))
            .collect();
        self.broadcast_peer_endpoints_except_with_extra(None, &extra_offline)
            .await;
        network_result?;
        Ok(true)
    }

    async fn prune_network_config_for_devices(
        &self,
        removed_ids: &HashSet<String>,
    ) -> Result<bool, StoreError> {
        if removed_ids.is_empty() {
            return Ok(false);
        }
        let _write_guard = self.network_config_write_lock.lock().await;
        let mut config = self.store.get_network_config_async().await?;
        if !prune_removed_devices_from_network(&mut config, removed_ids) {
            return Ok(false);
        }
        config.updated_at_unix = unix_now();
        self.store.set_network_config_async(config.clone()).await?;
        self.set_cached_network_config(config).await;
        Ok(true)
    }

    /// Deletes every genuinely offline device (no live WS and outside the heartbeat
    /// grace window), cascading through links, network members, and port mappings.
    /// Returns the IDs of the devices that were actually removed.
    /// Never holds `online_agents` across SQLite I/O.
    pub async fn prune_offline_devices(&self) -> Result<Vec<String>, StoreError> {
        let snapshot = self.list_devices().await?;
        let to_delete: Vec<DeviceInfo> = {
            let agents = self.online_agents.read().await;
            let mem = self.last_seen_mem.read().await;
            let now = unix_now();
            snapshot
                .into_iter()
                .filter(|device| {
                    let last_seen = mem
                        .get(&device.device_id)
                        .copied()
                        .filter(|&ts| ts > 0)
                        .map(|ts| device.last_seen_unix.max(ts as u64))
                        .unwrap_or(device.last_seen_unix);
                    !device_is_online(
                        device.online,
                        last_seen,
                        agents.contains_key(&device.device_id),
                        now,
                    )
                })
                .collect()
        };
        if to_delete.is_empty() {
            return Ok(Vec::new());
        }

        self.delete_epoch.fetch_add(1, Ordering::AcqRel);
        let mut deleted = Vec::new();
        let mut tombstones = Vec::new();
        for device in to_delete {
            if self.has_live_ws(&device.device_id).await {
                continue;
            }
            if self
                .store
                .delete_device_async(device.device_id.clone())
                .await?
            {
                deleted.push(device.device_id.clone());
                tombstones.push(device);
            }
        }
        if deleted.is_empty() {
            return Ok(deleted);
        }

        {
            let mut mem = self.last_seen_mem.write().await;
            let mut persisted = self.last_persisted_devices.write().await;
            for device_id in &deleted {
                mem.remove(device_id);
                persisted.remove(device_id);
            }
        }
        for device_id in &deleted {
            self.cancel_pending_file_proxy(device_id);
            self.cancel_pending_power_control(device_id);
        }

        let removed_ids: HashSet<String> = deleted.iter().cloned().collect();
        let links_changed = {
            let mut links = self.links.write().await;
            let before = links.len();
            links.retain(|(from, to), _| !removed_ids.contains(from) && !removed_ids.contains(to));
            links.len() != before
        };
        if links_changed {
            self.emit_event("links");
        }

        let network_result = self.prune_network_config_for_devices(&removed_ids).await;
        if matches!(&network_result, Ok(true)) {
            self.emit_event("network");
        }

        self.emit_event("devices");
        let extra_offline: Vec<PeerEndpointInfo> = tombstones
            .into_iter()
            .map(|device| peer_endpoint_from_device(device, false))
            .collect();
        self.broadcast_peer_endpoints_except_with_extra(None, &extra_offline)
            .await;
        network_result?;
        Ok(deleted)
    }

    /// Removes the live WS entry (and both outgoing and incoming link entries + pending
    /// file-proxy & power-control waiters) only if it still belongs to `conn_id`.
    /// Returns `true` if the device is now offline.
    pub async fn unregister_agent(&self, device_id: &str, conn_id: u64) -> bool {
        let removed = {
            let mut agents = self.online_agents.write().await;
            if let Some(existing) = agents.get(device_id) {
                if existing.conn_id == conn_id {
                    agents.remove(device_id);
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        if removed {
            self.last_persisted_devices.write().await.remove(device_id);
            if let Err(err) = self
                .store
                .set_device_online_async(device_id.to_string(), false)
                .await
            {
                warn!(device_id = %device_id, error = %err, "failed to mark device offline");
            }
            let links_changed = {
                let mut links = self.links.write().await;
                let before = links.len();
                links.retain(|(from, to), _| from != device_id && to != device_id);
                links.len() != before
            };
            self.cancel_pending_file_proxy_conn(device_id, conn_id);
            self.cancel_pending_power_control_conn(device_id, conn_id);
            if links_changed {
                self.emit_event("links");
            }
        }
        removed
    }

    fn cancel_pending_file_proxy(&self, device_id: &str) {
        if let Ok(mut pending) = self.pending_file_proxy.lock() {
            pending.retain(|_, (owner, _, _)| owner != device_id);
        }
    }

    fn cancel_pending_file_proxy_conn(&self, device_id: &str, conn_id: u64) {
        if let Ok(mut pending) = self.pending_file_proxy.lock() {
            pending.retain(|_, (owner, owner_conn, _)| {
                !(owner == device_id && *owner_conn == conn_id)
            });
        }
    }

    /// Dispatch a single file-proxy `RpcOp` to an online agent and await its reply in memory.
    /// Explicitly rejects `RpcOp::PowerAction`.
    pub async fn send_file_proxy_request(
        &self,
        device_id: &str,
        op: RpcOp,
        timeout: Duration,
    ) -> Result<RpcData, ProxyError> {
        if matches!(op, RpcOp::PowerAction { .. }) {
            return Err(ProxyError::PowerActionForbidden);
        }

        let Some(agent) = ({
            let agents = self.online_agents.read().await;
            agents.get(device_id).cloned()
        }) else {
            return Err(ProxyError::AgentOffline(device_id.to_string()));
        };

        let seq = self.next_proxy_req_id.fetch_add(1, Ordering::Relaxed);
        let request_id = format!("fp-{seq}");
        let (tx, rx) = oneshot::channel::<FileProxyReply>();

        {
            let mut pending = self
                .pending_file_proxy
                .lock()
                .map_err(|_| ProxyError::Canceled)?;
            pending.insert(
                request_id.clone(),
                (device_id.to_string(), agent.conn_id, tx),
            );
        }

        let mut guard = PendingProxyGuard {
            map: Arc::clone(&self.pending_file_proxy),
            request_id: request_id.clone(),
            active: true,
        };

        match agent
            .tx
            .try_send(ControllerToAgent::FileProxyRequest { request_id, op })
        {
            Ok(()) => {}
            Err(AgentSendError::Full) => {
                return Err(ProxyError::Backpressure(device_id.to_string()));
            }
            Err(AgentSendError::Closed) => {
                return Err(ProxyError::AgentOffline(device_id.to_string()));
            }
        }

        let reply = match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(reply)) => {
                guard.disarm();
                reply
            }
            Ok(Err(_)) => {
                guard.disarm();
                return Err(ProxyError::Canceled);
            }
            Err(_) => {
                return Err(ProxyError::Timeout);
            }
        };

        if reply.ok {
            Ok(reply.data.unwrap_or(RpcData::Unit))
        } else {
            Err(ProxyError::Remote(reply.error.unwrap_or_else(|| {
                "file proxy operation failed".to_string()
            })))
        }
    }

    /// Resolve a pending file-proxy waiter by `request_id`.
    pub fn resolve_file_proxy_response(&self, request_id: &str, reply: FileProxyReply) {
        let entry = self
            .pending_file_proxy
            .lock()
            .ok()
            .and_then(|mut pending| pending.remove(request_id));
        if let Some((_, _, tx)) = entry {
            let _ = tx.send(reply);
        }
    }

    /// Resolve a pending file-proxy waiter only if it belongs to `(device_id, conn_id)`.
    pub fn resolve_file_proxy_response_for_device(
        &self,
        device_id: &str,
        conn_id: u64,
        request_id: &str,
        reply: FileProxyReply,
    ) {
        let entry = self.pending_file_proxy.lock().ok().and_then(|mut pending| {
            let matches_owner = pending
                .get(request_id)
                .is_some_and(|(owner, owner_conn, _)| owner == device_id && *owner_conn == conn_id);
            if matches_owner {
                pending.remove(request_id)
            } else {
                None
            }
        });
        if let Some((_, _, tx)) = entry {
            let _ = tx.send(reply);
        }
    }

    pub async fn has_live_ws(&self, device_id: &str) -> bool {
        let agents = self.online_agents.read().await;
        agents.contains_key(device_id)
    }

    pub async fn is_device_online(
        &self,
        device_id: &str,
        online_flag: bool,
        last_seen_unix: u64,
    ) -> bool {
        let has_live_ws = self.has_live_ws(device_id).await;
        let effective_last_seen = {
            let mem = self.last_seen_mem.read().await;
            match mem.get(device_id).copied() {
                Some(ts) if ts > 0 => last_seen_unix.max(ts as u64),
                _ => last_seen_unix,
            }
        };
        device_is_online(online_flag, effective_last_seen, has_live_ws, unix_now())
    }

    pub async fn send_to_device(&self, device_id: &str, msg: ControllerToAgent) -> bool {
        let tx = {
            let agents = self.online_agents.read().await;
            agents.get(device_id).map(|a| a.tx.clone())
        };
        match tx {
            Some(sender) => sender.try_send(msg).is_ok(),
            None => false,
        }
    }

    /// Snapshot endpoint profiles for every registered device, including offline
    /// devices with `online: false`, so agents stop punching at peers that went
    /// offline instead of relying on stale positive state.
    pub async fn build_peer_endpoints(&self) -> Vec<PeerEndpointInfo> {
        let live_ids: HashSet<String> = {
            let agents = self.online_agents.read().await;
            agents.keys().cloned().collect()
        };
        let Ok(devices) = self.list_devices().await else {
            return Vec::new();
        };
        let now = unix_now();
        devices
            .into_iter()
            .map(|d| {
                let online = peer_endpoint_online(&d, &live_ids, now);
                peer_endpoint_from_device(d, online)
            })
            .collect()
    }

    pub async fn broadcast_config(&self, config: &NetworkConfig) -> usize {
        let peer_endpoints = self.build_peer_endpoints().await;
        let senders: Vec<AgentSender> = {
            let agents = self.online_agents.read().await;
            agents.values().map(|a| a.tx.clone()).collect()
        };
        let mut delivered = 0usize;
        for tx in senders {
            if tx
                .try_send(ControllerToAgent::ConfigPush {
                    config: config.clone(),
                    peer_endpoints: peer_endpoints.clone(),
                })
                .is_ok()
            {
                delivered += 1;
            }
        }
        delivered
    }

    /// Push refreshed `peer_endpoints` inside a `ConfigPush` to connected agents
    /// (optionally excluding the device that triggered the update).
    pub async fn broadcast_peer_endpoints_except(&self, exclude_device_id: Option<&str>) -> usize {
        self.broadcast_peer_endpoints_except_with_extra(exclude_device_id, &[])
            .await
    }

    async fn broadcast_peer_endpoints_except_with_extra(
        &self,
        exclude_device_id: Option<&str>,
        extra_offline: &[PeerEndpointInfo],
    ) -> usize {
        let config = self.cached_network_config().await;
        let mut peer_endpoints = self.build_peer_endpoints().await;
        for extra in extra_offline {
            if let Some(existing) = peer_endpoints
                .iter_mut()
                .find(|endpoint| endpoint.device_id == extra.device_id)
            {
                existing.online = false;
            } else {
                peer_endpoints.push(extra.clone());
            }
        }
        let senders: Vec<AgentSender> = {
            let agents = self.online_agents.read().await;
            agents
                .iter()
                .filter(|(id, _)| exclude_device_id != Some(id.as_str()))
                .map(|(_, a)| a.tx.clone())
                .collect()
        };
        let mut delivered = 0usize;
        for tx in senders {
            if tx
                .try_send(ControllerToAgent::ConfigPush {
                    config: config.clone(),
                    peer_endpoints: peer_endpoints.clone(),
                })
                .is_ok()
            {
                delivered += 1;
            }
        }
        delivered
    }

    pub async fn broadcast_reconcile(&self) -> usize {
        let senders: Vec<AgentSender> = {
            let agents = self.online_agents.read().await;
            agents.values().map(|a| a.tx.clone()).collect()
        };
        let mut delivered = 0usize;
        for tx in senders {
            if tx.try_send(ControllerToAgent::ReconcileNow).is_ok() {
                delivered += 1;
            }
        }
        delivered
    }

    /// Atomically replace all link entries owned by `from_device_id`.
    pub async fn replace_links_for_device(&self, from_device_id: &str, report: Vec<LinkStatus>) {
        let mut map = self.links.write().await;
        let now = unix_now();
        map.retain(|(from, _), _| from != from_device_id);
        for mut link in report {
            if link.updated_at_unix == 0 {
                link.updated_at_unix = now;
            }
            let key = (link.from_device_id.clone(), link.to_device_id.clone());
            map.insert(key, link);
        }
    }

    pub async fn upsert_links(&self, report: Vec<LinkStatus>) {
        let mut map = self.links.write().await;
        let now = unix_now();
        for mut link in report {
            if link.updated_at_unix == 0 {
                link.updated_at_unix = now;
            }
            let key = (link.from_device_id.clone(), link.to_device_id.clone());
            map.insert(key, link);
        }
    }

    pub async fn list_links(&self) -> Vec<LinkStatus> {
        let now = unix_now();
        let agents = self.online_agents.read().await;
        let mut map = self.links.write().await;
        map.retain(|(from, _), link| {
            agents.contains_key(from) && now.saturating_sub(link.updated_at_unix) <= LINK_STALE_SECS
        });
        let mut out: Vec<LinkStatus> = map.values().cloned().collect();
        out.sort_by(|a, b| {
            a.from_device_id
                .cmp(&b.from_device_id)
                .then_with(|| a.to_device_id.cmp(&b.to_device_id))
        });
        out
    }

    pub async fn remove_device_runtime(&self, device_id: &str) {
        let removed = {
            let mut agents = self.online_agents.write().await;
            agents.remove(device_id)
        };
        if let Some(prev) = removed {
            prev.tx.revoke();
            self.cancel_pending_file_proxy_conn(device_id, prev.conn_id);
            self.cancel_pending_power_control_conn(device_id, prev.conn_id);
            self.last_persisted_devices.write().await.remove(device_id);
            if let Err(err) = self
                .store
                .set_device_online_async(device_id.to_string(), false)
                .await
            {
                warn!(device_id = %device_id, error = %err, "failed to mark device offline");
            }
            self.emit_event("devices");
            self.broadcast_peer_endpoints_except(Some(device_id)).await;
        }
        let links_changed = {
            let mut links = self.links.write().await;
            let before = links.len();
            links.retain(|(from, to), _| from != device_id && to != device_id);
            links.len() != before
        };
        self.cancel_pending_file_proxy(device_id);
        self.cancel_pending_power_control(device_id);
        if links_changed {
            self.emit_event("links");
        }
    }

    fn cancel_pending_power_control(&self, device_id: &str) {
        if let Ok(mut pending) = self.pending_power_control.lock() {
            pending.retain(|_, (owner, _, _)| owner != device_id);
        }
    }

    fn cancel_pending_power_control_conn(&self, device_id: &str, conn_id: u64) {
        if let Ok(mut pending) = self.pending_power_control.lock() {
            pending.retain(|_, (owner, owner_conn, _)| {
                !(owner == device_id && *owner_conn == conn_id)
            });
        }
    }

    pub async fn send_power_control_request(
        &self,
        device_id: &str,
        action: PowerActionKind,
        delay_secs: u32,
        confirm_token: String,
        timeout: Duration,
    ) -> Result<PowerResult, ProxyError> {
        let Some(agent) = ({
            let agents = self.online_agents.read().await;
            agents.get(device_id).cloned()
        }) else {
            return Err(ProxyError::AgentOffline(device_id.to_string()));
        };

        let seq = self.next_proxy_req_id.fetch_add(1, Ordering::Relaxed);
        let request_id = format!("pwr-{seq}");
        let (tx, rx) = oneshot::channel::<PowerControlReply>();

        {
            let mut pending = self
                .pending_power_control
                .lock()
                .map_err(|_| ProxyError::Canceled)?;
            pending.insert(
                request_id.clone(),
                (device_id.to_string(), agent.conn_id, tx),
            );
        }

        let mut guard = PendingPowerGuard {
            map: Arc::clone(&self.pending_power_control),
            request_id: request_id.clone(),
            active: true,
        };

        match agent.tx.try_send(ControllerToAgent::PowerControlRequest {
            request_id,
            action,
            delay_secs,
            confirm_token,
        }) {
            Ok(()) => {}
            Err(AgentSendError::Full) => {
                return Err(ProxyError::Backpressure(device_id.to_string()));
            }
            Err(AgentSendError::Closed) => {
                return Err(ProxyError::AgentOffline(device_id.to_string()));
            }
        }

        let reply = match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(reply)) => {
                guard.active = false;
                reply
            }
            Ok(Err(_)) => return Err(ProxyError::Canceled),
            Err(_) => return Err(ProxyError::Timeout),
        };

        if reply.ok {
            reply
                .result
                .ok_or_else(|| ProxyError::Remote("empty power result".to_string()))
        } else {
            Err(ProxyError::Remote(
                reply
                    .error
                    .unwrap_or_else(|| "power control rejected".to_string()),
            ))
        }
    }

    pub fn resolve_power_control_response_for_device(
        &self,
        device_id: &str,
        conn_id: u64,
        request_id: &str,
        reply: PowerControlReply,
    ) {
        let waiter = if let Ok(mut pending) = self.pending_power_control.lock() {
            match pending.get(request_id) {
                Some((owner, owner_conn, _)) if owner == device_id && *owner_conn == conn_id => {
                    pending.remove(request_id).map(|(_, _, tx)| tx)
                }
                _ => None,
            }
        } else {
            None
        };
        if let Some(tx) = waiter {
            let _ = tx.send(reply);
        }
    }

    pub async fn load_or_refresh_manifest(
        &self,
        force_reload: bool,
    ) -> Result<(u64, UnifiedReleaseManifest), String> {
        if !force_reload {
            if let Some(cached) = self.manifest_cache.read().await.clone() {
                return Ok(cached);
            }
        }
        let dir = self.releases_dir.clone();
        let manifest = tokio::task::spawn_blocking(move || load_unified_manifest(&dir))
            .await
            .map_err(|e| format!("manifest loader failed: {e}"))??;
        let ts = unix_now();
        *self.manifest_cache.write().await = Some((ts, manifest.clone()));
        Ok((ts, manifest))
    }

    pub async fn list_update_jobs(&self) -> Vec<UpdateJob> {
        let jobs = self.update_jobs.read().await;
        let mut out: Vec<UpdateJob> = jobs.values().cloned().collect();
        out.sort_by(|a, b| {
            b.updated_at_unix
                .cmp(&a.updated_at_unix)
                .then_with(|| b.job_id.cmp(&a.job_id))
        });
        out
    }

    pub async fn has_active_update_job(&self, device_id: &str) -> bool {
        let jobs = self.update_jobs.read().await;
        jobs.values()
            .any(|j| j.device_id == device_id && !j.is_terminal())
    }

    pub async fn create_update_job(
        &self,
        device_id: &str,
        target: &str,
        from_version: &str,
        target_version: &str,
        total_bytes: Option<u64>,
        force: bool,
    ) -> UpdateJob {
        let seq = self.next_update_job_id.fetch_add(1, Ordering::Relaxed);
        let now = unix_now();
        let job = UpdateJob {
            job_id: format!("upd-{seq}"),
            device_id: device_id.to_string(),
            target: target.to_string(),
            from_version: from_version.to_string(),
            target_version: target_version.to_string(),
            stage: UpdateStage::Queued,
            progress_pct: Some(0),
            downloaded_bytes: Some(0),
            total_bytes,
            message: Some("queued".to_string()),
            error: None,
            force,
            created_at_unix: now,
            updated_at_unix: now,
        };
        {
            let mut jobs = self.update_jobs.write().await;
            jobs.insert(job.job_id.clone(), job.clone());
            if jobs.len() > MAX_UPDATE_HISTORY {
                let mut completed_keys: Vec<(u64, String)> = jobs
                    .iter()
                    .filter(|(_, j)| j.is_terminal())
                    .map(|(k, j)| (j.updated_at_unix, k.clone()))
                    .collect();
                completed_keys.sort_by_key(|(ts, _)| *ts);
                let excess = jobs.len().saturating_sub(MAX_UPDATE_HISTORY);
                for (_, key) in completed_keys.into_iter().take(excess) {
                    jobs.remove(&key);
                }
            }
        }
        self.emit_update_progress_event(&job);
        job
    }

    pub async fn fail_update_job(&self, job_id: &str, error: String) -> Option<UpdateJob> {
        let updated = {
            let mut jobs = self.update_jobs.write().await;
            let job = jobs.get_mut(job_id)?;
            job.stage = UpdateStage::Failed;
            job.error = Some(error);
            job.updated_at_unix = unix_now();
            job.clone()
        };
        self.emit_update_progress_event(&updated);
        Some(updated)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn apply_update_progress(
        &self,
        device_id: &str,
        job_id: &str,
        stage: UpdateStage,
        progress_pct: Option<u8>,
        downloaded_bytes: Option<u64>,
        total_bytes: Option<u64>,
        message: Option<String>,
        error: Option<String>,
    ) -> Option<UpdateJob> {
        let updated = {
            let mut jobs = self.update_jobs.write().await;
            let job = jobs.get_mut(job_id)?;
            if job.device_id != device_id || job.is_terminal() {
                return None;
            }
            job.stage = stage;
            if let Some(pct) = progress_pct {
                job.progress_pct = Some(pct.min(100));
            } else if stage == UpdateStage::Completed {
                job.progress_pct = Some(100);
            }
            if downloaded_bytes.is_some() {
                job.downloaded_bytes = downloaded_bytes;
            }
            if total_bytes.is_some() {
                job.total_bytes = total_bytes;
            }
            if message.is_some() {
                job.message = message;
            }
            if error.is_some() {
                job.error = error;
            }
            job.updated_at_unix = unix_now();
            job.clone()
        };
        self.emit_update_progress_event(&updated);
        Some(updated)
    }

    pub async fn on_device_registered_for_update(&self, device: &DeviceInfo) {
        let finished: Vec<UpdateJob> = {
            let mut jobs = self.update_jobs.write().await;
            let now = unix_now();
            let mut changed = Vec::new();
            for job in jobs.values_mut() {
                if job.device_id != device.device_id || job.is_terminal() {
                    continue;
                }
                if normalize_version(&device.version) == normalize_version(&job.target_version) {
                    job.stage = UpdateStage::Completed;
                    job.progress_pct = Some(100);
                    job.message = Some(format!("updated to v{}", normalize_version(&device.version)));
                    job.error = None;
                    job.updated_at_unix = now;
                    changed.push(job.clone());
                } else if job.is_restarting() {
                    job.stage = UpdateStage::Failed;
                    job.error = Some(format!(
                        "reconnected with version {} instead of {}",
                        device.version, job.target_version
                    ));
                    job.updated_at_unix = now;
                    changed.push(job.clone());
                }
            }
            changed
        };
        for job in finished {
            self.emit_update_progress_event(&job);
        }
    }

    pub async fn on_agent_disconnected_for_update(&self, device_id: &str) {
        let changed: Vec<UpdateJob> = {
            let mut jobs = self.update_jobs.write().await;
            let now = unix_now();
            let mut out = Vec::new();
            for job in jobs.values_mut() {
                if job.device_id != device_id || job.is_terminal() {
                    continue;
                }
                if job.is_restarting() {
                    // Expected disconnect while swapping binary and restarting.
                    job.stage = UpdateStage::Restarting;
                    job.message = Some("restarting and waiting for reconnect".to_string());
                    job.updated_at_unix = now;
                    out.push(job.clone());
                } else {
                    job.stage = UpdateStage::Failed;
                    job.error = Some("agent disconnected before install".to_string());
                    job.updated_at_unix = now;
                    out.push(job.clone());
                }
            }
            out
        };
        for job in changed {
            self.emit_update_progress_event(&job);
        }
    }

    pub async fn reap_stale_update_jobs(&self) {
        let now = unix_now();
        let expired: Vec<UpdateJob> = {
            let mut jobs = self.update_jobs.write().await;
            let mut out = Vec::new();
            for job in jobs.values_mut() {
                if job.is_terminal() {
                    continue;
                }
                let elapsed = now.saturating_sub(job.updated_at_unix);
                let reason = match job.stage {
                    UpdateStage::Queued if elapsed >= UPDATE_ACK_TIMEOUT_SECS => Some(
                        "agent did not acknowledge update command (likely older agent version)"
                            .to_string(),
                    ),
                    UpdateStage::Downloading | UpdateStage::Verifying
                        if elapsed >= UPDATE_DOWNLOAD_TIMEOUT_SECS =>
                    {
                        Some("update download/verify timed out".to_string())
                    }
                    UpdateStage::Installing | UpdateStage::Restarting
                        if elapsed >= UPDATE_RESTART_TIMEOUT_SECS =>
                    {
                        Some("reconnect timeout after restart".to_string())
                    }
                    _ => None,
                };
                if let Some(err) = reason {
                    job.stage = UpdateStage::Failed;
                    job.error = Some(err);
                    job.updated_at_unix = now;
                    out.push(job.clone());
                }
            }
            out
        };
        for job in expired {
            self.emit_update_progress_event(&job);
        }
    }

    fn emit_update_progress_event(&self, job: &UpdateJob) {
        self.emit_event_payload(serde_json::json!({
            "kind": "update_progress",
            "ts": unix_now(),
            "job": job,
        }));
    }

    /// Registers a new chunked proxy upload session if under [`CHUNKED_PROXY_UPLOAD_MAX_SESSIONS`].
    pub fn insert_proxy_upload_session(
        &self,
        session: ChunkedUploadSession,
    ) -> Result<(), usize> {
        let mut map = self
            .proxy_upload_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if map.len() >= CHUNKED_PROXY_UPLOAD_MAX_SESSIONS {
            return Err(CHUNKED_PROXY_UPLOAD_MAX_SESSIONS);
        }
        let id = session.upload_id.clone();
        map.insert(id, Arc::new(tokio::sync::Mutex::new(session)));
        Ok(())
    }

    /// Looks up an active chunked proxy upload session by `upload_id`.
    pub fn get_proxy_upload_session(
        &self,
        upload_id: &str,
    ) -> Option<Arc<tokio::sync::Mutex<ChunkedUploadSession>>> {
        self.proxy_upload_sessions
            .lock()
            .ok()
            .and_then(|map| map.get(upload_id).cloned())
    }

    /// Removes a chunked proxy upload session from the registry.
    pub fn remove_proxy_upload_session(
        &self,
        upload_id: &str,
    ) -> Option<Arc<tokio::sync::Mutex<ChunkedUploadSession>>> {
        self.proxy_upload_sessions
            .lock()
            .ok()
            .and_then(|mut map| map.remove(upload_id))
    }

    /// Returns the number of currently registered chunked proxy upload sessions.
    pub fn active_proxy_upload_session_count(&self) -> usize {
        self.proxy_upload_sessions
            .lock()
            .map(|map| map.len())
            .unwrap_or(0)
    }

    /// Reaps idle/expired chunked proxy upload sessions (`>= 15 min` idle TTL) and issues
    /// best-effort `RpcOp::Delete` cleanup for abandoned temp files when the target device is online.
    pub async fn reap_expired_proxy_uploads(&self) -> usize {
        self.reap_expired_proxy_uploads_with_ttl(CHUNKED_PROXY_UPLOAD_IDLE_TTL)
            .await
    }

    pub(crate) async fn reap_expired_proxy_uploads_with_ttl(&self, idle_ttl: Duration) -> usize {
        let (removed_count, to_cleanup): (usize, Vec<(String, String)>) = {
            let Ok(mut map) = self.proxy_upload_sessions.lock() else {
                return 0;
            };
            let mut to_remove = Vec::new();
            for (id, session_arc) in map.iter() {
                if let Ok(mut session) = session_arc.try_lock() {
                    if session.closed || session.last_activity.elapsed() >= idle_ttl {
                        let was_closed = session.closed;
                        session.closed = true;
                        to_remove.push((
                            id.clone(),
                            if !was_closed && session.wrote_any {
                                Some((session.device.clone(), session.temp_path.clone()))
                            } else {
                                None
                            },
                        ));
                    }
                }
            }
            let removed_count = to_remove.len();
            let mut cleanup = Vec::new();
            for (id, maybe_pair) in to_remove {
                map.remove(&id);
                if let Some(pair) = maybe_pair {
                    cleanup.push(pair);
                }
            }
            (removed_count, cleanup)
        };

        if !to_cleanup.is_empty() {
            let tasks = to_cleanup.into_iter().map(|(device, temp_path)| async move {
                if self.has_live_ws(&device).await {
                    let _ = self
                        .send_file_proxy_request(
                            &device,
                            RpcOp::Delete {
                                path: temp_path,
                                recursive: false,
                            },
                            Duration::from_secs(5),
                        )
                        .await;
                }
            });
            join_all(tasks).await;
        }
        removed_count
    }
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use p2p_proto::{
        DeviceCapabilities, DeviceOs, LinkPathKind, MappingProto, MemberConfig, PortMappingRule,
    };

    fn test_state() -> AppState {
        let store = Store::open_in_memory().expect("in-memory store");
        AppState::new(
            store,
            MasterToken::new("tok"),
            "http://127.0.0.1:18080".to_string(),
            PathBuf::from("web/dist"),
        )
    }

    fn test_device(id: &str) -> DeviceInfo {
        DeviceInfo {
            device_id: id.to_string(),
            name: "Test Device".to_string(),
            os: DeviceOs::Linux,
            arch: "x86_64".to_string(),
            version: "0.1.0".to_string(),
            online: true,
            nat_type: "cone".to_string(),
            port_step: 1,
            ipv4_candidates: vec!["203.0.113.10:40000".to_string()],
            ipv6_candidates: vec![],
            virtual_ip: None,
            last_seen_unix: 0,
            capabilities: DeviceCapabilities::default(),
        }
    }

    fn test_member(id: &str) -> MemberConfig {
        MemberConfig {
            device_id: id.to_string(),
            name: id.to_string(),
            virtual_ip: None,
            shared_routes: Vec::new(),
            role_hint: None,
        }
    }

    fn test_mapping(id: &str, source: &str, target: &str, listen: &str) -> PortMappingRule {
        PortMappingRule {
            id: id.to_string(),
            name: id.to_string(),
            preset: None,
            source_device_id: source.to_string(),
            target_device_id: target.to_string(),
            proto: MappingProto::Tcp,
            listen_addr: listen.to_string(),
            target_addr: "127.0.0.1:22".to_string(),
            enabled: true,
        }
    }

    fn test_link(from: &str, to: &str) -> LinkStatus {
        LinkStatus {
            from_device_id: from.to_string(),
            to_device_id: to.to_string(),
            state: "connected".to_string(),
            path_kind: LinkPathKind::DirectLan,
            peer_endpoint: "127.0.0.1:1".to_string(),
            rtt_ms: 1.0,
            loss_pct: 0.0,
            tx_bytes: 0,
            rx_bytes: 0,
            retransmits: 0,
            udp_fec_sent: 0,
            udp_fec_recovered: 0,
            updated_at_unix: 0,
            phase_detail: String::new(),
            attempt_count: 1,
        }
    }

    #[tokio::test]
    async fn delete_revokes_old_conn_and_stale_heartbeat_cannot_resurrect() {
        let state = test_state();
        let (tx, _c, _p, revoke_rx) = AgentSender::channel_pair_with_revoke();
        let _keep_sender = tx.clone();
        let mut dev = test_device("dev-del");
        state.register_agent_with_device(&dev, 7, tx).await.unwrap();
        assert_eq!(state.store.list_devices().unwrap().len(), 1);

        assert!(state.delete_device_and_revoke("dev-del").await.unwrap());
        assert!(revoke_rx.has_changed().unwrap());
        assert!(*revoke_rx.borrow());
        assert!(state.store.list_devices().unwrap().is_empty());

        // A heartbeat arriving on the revoked connection must neither recreate
        // the row nor claim ownership.
        dev.name = "resurrected".to_string();
        assert!(!state.heartbeat_device_if_owner(&dev, 7).await.unwrap());
        assert!(state.store.list_devices().unwrap().is_empty());
        assert!(!state.is_active_conn("dev-del", 7).await);

        // A fresh connection may re-register after deletion; the old conn still loses.
        let (tx2, _c2, _p2, _revoke_rx2) = AgentSender::channel_pair_with_revoke();
        let mut fresh = test_device("dev-del");
        fresh.name = "fresh".to_string();
        state
            .register_agent_with_device(&fresh, 8, tx2)
            .await
            .unwrap();
        assert!(!state.heartbeat_device_if_owner(&dev, 7).await.unwrap());
        assert!(state.heartbeat_device_if_owner(&fresh, 8).await.unwrap());
        let devices = state.store.list_devices().unwrap();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].name, "fresh");
    }

    #[tokio::test]
    async fn replacing_same_device_id_revokes_previous_ws_sender() {
        let state = test_state();
        let (tx1, _c1, _p1, revoke_rx1) = AgentSender::channel_pair_with_revoke();
        let (tx2, _c2, _p2, revoke_rx2) = AgentSender::channel_pair_with_revoke();
        let _keep_sender1 = tx1.clone();
        let mut dev = test_device("dev-same");
        state
            .register_agent_with_device(&dev, 1, tx1)
            .await
            .unwrap();
        dev.name = "Replacement".to_string();
        state
            .register_agent_with_device(&dev, 2, tx2)
            .await
            .unwrap();
        assert!(revoke_rx1.has_changed().unwrap());
        assert!(*revoke_rx1.borrow());
        assert!(!revoke_rx2.has_changed().unwrap());
        assert!(!*revoke_rx2.borrow());
        assert!(!state.heartbeat_device_if_owner(&dev, 1).await.unwrap());
        assert!(state.heartbeat_device_if_owner(&dev, 2).await.unwrap());
    }

    #[tokio::test]
    async fn register_agent_cancels_old_conn_pending_proxy_and_checks_conn_id() {
        let state = test_state();
        let (tx1, _c1, _p1) = AgentSender::channel_pair();
        state.register_agent("dev-a".to_string(), 1, tx1).await;

        let (reply_tx, mut reply_rx) = oneshot::channel();
        state
            .pending_file_proxy
            .lock()
            .unwrap()
            .insert("fp-old".to_string(), ("dev-a".to_string(), 1, reply_tx));

        // Stale conn_id response must not resolve newer conn_id waiter.
        let (reply_tx2, mut reply_rx2) = oneshot::channel();
        state
            .pending_file_proxy
            .lock()
            .unwrap()
            .insert("fp-new".to_string(), ("dev-a".to_string(), 2, reply_tx2));
        state.resolve_file_proxy_response_for_device(
            "dev-a",
            1,
            "fp-new",
            FileProxyReply {
                ok: true,
                error: None,
                data: Some(RpcData::Unit),
            },
        );
        assert!(reply_rx2.try_recv().is_err());

        // Replacing conn_id 1 with conn_id 2 cancels fp-old but preserves fp-new.
        let (tx2, _c2, _p2) = AgentSender::channel_pair();
        state.register_agent("dev-a".to_string(), 2, tx2).await;
        assert!(reply_rx.try_recv().is_err());
        assert!(state
            .pending_file_proxy
            .lock()
            .unwrap()
            .get("fp-old")
            .is_none());
        assert!(state
            .pending_file_proxy
            .lock()
            .unwrap()
            .get("fp-new")
            .is_some());

        // Matching conn_id 2 resolves fp-new.
        state.resolve_file_proxy_response_for_device(
            "dev-a",
            2,
            "fp-new",
            FileProxyReply {
                ok: true,
                error: None,
                data: Some(RpcData::Unit),
            },
        );
        assert!(reply_rx2.try_recv().expect("resolved").ok);
    }

    #[tokio::test]
    async fn is_device_online_respects_clean_disconnect() {
        let state = test_state();
        let now = unix_now();
        assert!(!state.is_device_online("dev-off", false, now).await);
        assert!(state.is_device_online("dev-hb", true, now).await);
        assert!(
            !state
                .is_device_online(
                    "dev-stale",
                    true,
                    now.saturating_sub(HEARTBEAT_ONLINE_SECS + 1)
                )
                .await
        );
    }

    #[tokio::test]
    async fn replace_links_for_device_replaces_only_own_entries() {
        let state = test_state();
        let (tx_a, _ca, _pa) = AgentSender::channel_pair();
        let (tx_b, _cb, _pb) = AgentSender::channel_pair();
        state.register_agent("a".to_string(), 1, tx_a).await;
        state.register_agent("b".to_string(), 2, tx_b).await;

        let make_link = |from: &str, to: &str| LinkStatus {
            from_device_id: from.to_string(),
            to_device_id: to.to_string(),
            state: "connected".to_string(),
            path_kind: LinkPathKind::DirectIpv4,
            peer_endpoint: "127.0.0.1:1".to_string(),
            rtt_ms: 1.0,
            loss_pct: 0.0,
            tx_bytes: 0,
            rx_bytes: 0,
            retransmits: 0,
            udp_fec_sent: 0,
            udp_fec_recovered: 0,
            updated_at_unix: 0,
            phase_detail: String::new(),
            attempt_count: 0,
        };
        state
            .replace_links_for_device("a", vec![make_link("a", "b"), make_link("a", "c")])
            .await;
        state
            .replace_links_for_device("b", vec![make_link("b", "a")])
            .await;
        state
            .replace_links_for_device("a", vec![make_link("a", "d")])
            .await;
        let links = state.list_links().await;
        let pairs: Vec<(&str, &str)> = links
            .iter()
            .map(|l| (l.from_device_id.as_str(), l.to_device_id.as_str()))
            .collect();
        assert_eq!(pairs, vec![("a", "d"), ("b", "a")]);
    }

    #[tokio::test]
    async fn unregister_and_list_links_prune_stale_and_disconnected_links() {
        let state = test_state();
        let (tx_a, _ca, _pa) = AgentSender::channel_pair();
        let (tx_b, _cb, _pb) = AgentSender::channel_pair();
        let (tx_c, _cc, _pc) = AgentSender::channel_pair();
        state.register_agent("a".to_string(), 1, tx_a).await;
        state.register_agent("b".to_string(), 2, tx_b).await;
        state.register_agent("c".to_string(), 3, tx_c).await;

        let now = unix_now();
        let make_link = |from: &str, to: &str, ts: u64| LinkStatus {
            from_device_id: from.to_string(),
            to_device_id: to.to_string(),
            state: "connected".to_string(),
            path_kind: LinkPathKind::DirectLan,
            peer_endpoint: "192.168.1.2:40000".to_string(),
            rtt_ms: 1.0,
            loss_pct: 0.0,
            tx_bytes: 0,
            rx_bytes: 0,
            retransmits: 0,
            udp_fec_sent: 0,
            udp_fec_recovered: 0,
            updated_at_unix: ts,
            phase_detail: "lan".to_string(),
            attempt_count: 1,
        };

        // Stale link (older than LINK_STALE_SECS) must be pruned by list_links().
        state
            .replace_links_for_device(
                "a",
                vec![
                    make_link("a", "b", now),
                    make_link("a", "c", now.saturating_sub(LINK_STALE_SECS + 5)),
                ],
            )
            .await;
        state
            .replace_links_for_device(
                "b",
                vec![make_link("b", "a", now), make_link("b", "c", now)],
            )
            .await;
        state
            .replace_links_for_device("c", vec![make_link("c", "b", now)])
            .await;

        let links = state.list_links().await;
        let pairs: Vec<(&str, &str)> = links
            .iter()
            .map(|l| (l.from_device_id.as_str(), l.to_device_id.as_str()))
            .collect();
        assert_eq!(pairs, vec![("a", "b"), ("b", "a"), ("b", "c"), ("c", "b")]);

        // Unregistering 'a' removes BOTH ('a', 'b') and ('b', 'a').
        assert!(state.unregister_agent("a", 1).await);
        let after_unreg = state.list_links().await;
        let after_pairs: Vec<(&str, &str)> = after_unreg
            .iter()
            .map(|l| (l.from_device_id.as_str(), l.to_device_id.as_str()))
            .collect();
        assert_eq!(after_pairs, vec![("b", "c"), ("c", "b")]);
    }

    #[tokio::test]
    async fn build_peer_endpoints_keeps_offline_devices_with_real_online_flag() {
        let state = test_state();
        let (tx_a, _ca, _pa) = AgentSender::channel_pair();
        let (tx_b, _cb, _pb) = AgentSender::channel_pair();
        let dev_a = test_device("dev-a");
        let mut dev_b = test_device("dev-b");
        dev_b.nat_type = "symmetric".to_string();
        dev_b.ipv4_candidates = vec!["203.0.113.20:41000".to_string()];
        state
            .register_agent_with_device(&dev_a, 1, tx_a)
            .await
            .unwrap();
        state
            .register_agent_with_device(&dev_b, 2, tx_b)
            .await
            .unwrap();

        assert!(state.unregister_agent("dev-b", 2).await);

        let endpoints = state.build_peer_endpoints().await;
        assert_eq!(
            endpoints.len(),
            2,
            "offline devices must not be filtered out"
        );
        let a = endpoints
            .iter()
            .find(|p| p.device_id == "dev-a")
            .expect("dev-a endpoint");
        assert!(a.online);
        let b = endpoints
            .iter()
            .find(|p| p.device_id == "dev-b")
            .expect("offline dev-b endpoint");
        assert!(!b.online);
        assert_eq!(b.nat_type, "symmetric");
        assert_eq!(b.ipv4_candidates, vec!["203.0.113.20:41000"]);
    }

    #[tokio::test]
    async fn broadcast_after_unregister_reports_offline_peer_to_remaining_agents() {
        let state = test_state();
        let (tx_a, mut rx_a, _pa) = AgentSender::channel_pair();
        let (tx_b, mut rx_b, _pb) = AgentSender::channel_pair();
        let dev_a = test_device("dev-a");
        let dev_b = test_device("dev-b");
        state
            .register_agent_with_device(&dev_a, 1, tx_a)
            .await
            .unwrap();
        state
            .register_agent_with_device(&dev_b, 2, tx_b)
            .await
            .unwrap();

        assert!(state.unregister_agent("dev-b", 2).await);
        let delivered = state.broadcast_peer_endpoints_except(Some("dev-b")).await;
        assert_eq!(delivered, 1);

        let msg = rx_a
            .try_recv()
            .expect("remaining agent receives ConfigPush");
        match msg {
            ControllerToAgent::ConfigPush { peer_endpoints, .. } => {
                let b = peer_endpoints
                    .iter()
                    .find(|p| p.device_id == "dev-b")
                    .expect("offline peer must be included");
                assert!(!b.online);
                let a = peer_endpoints
                    .iter()
                    .find(|p| p.device_id == "dev-a")
                    .expect("online peer must be included");
                assert!(a.online);
            }
            other => panic!("expected ConfigPush, got {other:?}"),
        }
        assert!(
            rx_b.try_recv().is_err(),
            "disconnected agent must be excluded from broadcast"
        );
    }

    fn collect_event_kinds(events: &mut broadcast::Receiver<String>) -> Vec<String> {
        let mut kinds = Vec::new();
        while let Ok(payload) = events.try_recv() {
            let value: serde_json::Value = serde_json::from_str(&payload).unwrap();
            kinds.push(value["kind"].as_str().unwrap().to_string());
        }
        kinds
    }

    #[tokio::test]
    async fn delete_device_cascades_network_members_and_port_mappings() {
        let state = test_state();
        let (tx_a, _rx_a, _pa) = AgentSender::channel_pair();
        let (tx_b, mut rx_b, _pb) = AgentSender::channel_pair();
        let (tx_c, _rx_c, _pc) = AgentSender::channel_pair();
        state
            .register_agent_with_device(&test_device("dev-a"), 1, tx_a)
            .await
            .unwrap();
        state
            .register_agent_with_device(&test_device("dev-b"), 2, tx_b)
            .await
            .unwrap();
        state
            .register_agent_with_device(&test_device("dev-c"), 3, tx_c)
            .await
            .unwrap();

        let config = NetworkConfig {
            members: vec![
                test_member("dev-a"),
                test_member("dev-b"),
                test_member("dev-c"),
            ],
            port_mappings: vec![
                test_mapping("rule-a-b", "dev-a", "dev-b", "127.0.0.1:18081"),
                test_mapping("rule-b-a", "dev-b", "dev-a", "127.0.0.1:18082"),
                test_mapping("rule-b-c", "dev-b", "dev-c", "127.0.0.1:18083"),
            ],
            ..NetworkConfig::default()
        };
        state.store.set_network_config(&config).unwrap();
        state.set_cached_network_config(config).await;

        state
            .replace_links_for_device("dev-a", vec![test_link("dev-a", "dev-b")])
            .await;
        state
            .replace_links_for_device(
                "dev-b",
                vec![test_link("dev-b", "dev-a"), test_link("dev-b", "dev-c")],
            )
            .await;

        let mut events = state.subscribe_events();
        assert!(state.delete_device_and_revoke("dev-a").await.unwrap());

        let stored = state.store.get_network_config().unwrap();
        let member_ids: Vec<&str> = stored
            .members
            .iter()
            .map(|m| m.device_id.as_str())
            .collect();
        assert_eq!(member_ids, vec!["dev-b", "dev-c"]);
        let rule_ids: Vec<&str> = stored.port_mappings.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(rule_ids, vec!["rule-b-c"]);
        let cached = state.cached_network_config().await;
        assert_eq!(cached.members, stored.members);
        assert_eq!(cached.port_mappings, stored.port_mappings);

        let links = state.list_links().await;
        let pairs: Vec<(&str, &str)> = links
            .iter()
            .map(|l| (l.from_device_id.as_str(), l.to_device_id.as_str()))
            .collect();
        assert_eq!(pairs, vec![("dev-b", "dev-c")]);

        let kinds = collect_event_kinds(&mut events);
        assert!(
            kinds.iter().any(|k| k == "network"),
            "expected network event, got {kinds:?}"
        );
        assert!(
            kinds.iter().any(|k| k == "links"),
            "expected links event, got {kinds:?}"
        );

        match rx_b
            .try_recv()
            .expect("remaining agent receives ConfigPush")
        {
            ControllerToAgent::ConfigPush {
                config,
                peer_endpoints,
            } => {
                assert_eq!(config.members, stored.members);
                assert_eq!(config.port_mappings, stored.port_mappings);
                let tombstone = peer_endpoints
                    .iter()
                    .find(|p| p.device_id == "dev-a")
                    .expect("deleted device tombstone");
                assert!(!tombstone.online);
            }
            other => panic!("expected ConfigPush, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn prune_offline_devices_only_removes_offline_and_cleans_zombie_config() {
        let state = test_state();
        let (tx_online, mut rx_online, _p_online) = AgentSender::channel_pair();
        state
            .register_agent_with_device(&test_device("dev-online"), 1, tx_online)
            .await
            .unwrap();

        // Recently reported heartbeat without a live WS is still inside the grace
        // window and must be treated as online.
        let mut grace = test_device("dev-grace");
        grace.last_seen_unix = unix_now();
        state.store.upsert_device(&grace).unwrap();

        // Cleanly disconnected device.
        let (tx_offline, _rx_offline, _p_offline) = AgentSender::channel_pair();
        state
            .register_agent_with_device(&test_device("dev-offline"), 2, tx_offline)
            .await
            .unwrap();
        assert!(state.unregister_agent("dev-offline", 2).await);

        // Stale heartbeat that still claims `online: true`.
        let mut stale = test_device("dev-stale");
        stale.online = true;
        stale.last_seen_unix = unix_now().saturating_sub(HEARTBEAT_ONLINE_SECS + 1);
        state.store.upsert_device(&stale).unwrap();

        let config = NetworkConfig {
            members: vec![
                test_member("dev-online"),
                test_member("dev-grace"),
                test_member("dev-offline"),
                test_member("dev-stale"),
            ],
            port_mappings: vec![
                test_mapping(
                    "rule-off-online",
                    "dev-offline",
                    "dev-online",
                    "127.0.0.1:18081",
                ),
                test_mapping(
                    "rule-online-off",
                    "dev-online",
                    "dev-offline",
                    "127.0.0.1:18082",
                ),
                test_mapping(
                    "rule-stale-online",
                    "dev-stale",
                    "dev-online",
                    "127.0.0.1:18083",
                ),
                test_mapping(
                    "rule-online-grace",
                    "dev-online",
                    "dev-grace",
                    "127.0.0.1:18084",
                ),
                test_mapping(
                    "rule-grace-online",
                    "dev-grace",
                    "dev-online",
                    "127.0.0.1:18085",
                ),
            ],
            ..NetworkConfig::default()
        };
        state.store.set_network_config(&config).unwrap();
        state.set_cached_network_config(config).await;

        state
            .replace_links_for_device(
                "dev-online",
                vec![
                    test_link("dev-online", "dev-offline"),
                    test_link("dev-online", "dev-stale"),
                    test_link("dev-online", "dev-grace"),
                ],
            )
            .await;

        let mut events = state.subscribe_events();
        let deleted = state.prune_offline_devices().await.unwrap();
        assert_eq!(deleted, vec!["dev-offline", "dev-stale"]);

        let remaining: Vec<String> = state
            .store
            .list_devices()
            .unwrap()
            .into_iter()
            .map(|d| d.device_id)
            .collect();
        assert_eq!(remaining, vec!["dev-grace", "dev-online"]);

        let stored = state.store.get_network_config().unwrap();
        let member_ids: Vec<&str> = stored
            .members
            .iter()
            .map(|m| m.device_id.as_str())
            .collect();
        assert_eq!(member_ids, vec!["dev-online", "dev-grace"]);
        let rule_ids: Vec<&str> = stored.port_mappings.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(rule_ids, vec!["rule-online-grace", "rule-grace-online"]);
        let cached = state.cached_network_config().await;
        assert_eq!(cached.members, stored.members);
        assert_eq!(cached.port_mappings, stored.port_mappings);

        let links = state.list_links().await;
        let pairs: Vec<(&str, &str)> = links
            .iter()
            .map(|l| (l.from_device_id.as_str(), l.to_device_id.as_str()))
            .collect();
        assert_eq!(pairs, vec![("dev-online", "dev-grace")]);

        let kinds = collect_event_kinds(&mut events);
        for expected in ["devices", "links", "network"] {
            assert!(
                kinds.iter().any(|k| k == expected),
                "expected {expected} event, got {kinds:?}"
            );
        }

        match rx_online
            .try_recv()
            .expect("online agent receives ConfigPush")
        {
            ControllerToAgent::ConfigPush {
                config,
                peer_endpoints,
            } => {
                assert_eq!(config.members, stored.members);
                assert_eq!(config.port_mappings, stored.port_mappings);
                let online = peer_endpoints
                    .iter()
                    .find(|p| p.device_id == "dev-online")
                    .expect("online peer");
                assert!(online.online);
                let grace = peer_endpoints
                    .iter()
                    .find(|p| p.device_id == "dev-grace")
                    .expect("grace peer");
                assert!(grace.online);
                for removed in ["dev-offline", "dev-stale"] {
                    let tombstone = peer_endpoints
                        .iter()
                        .find(|p| p.device_id == removed)
                        .expect("removed device tombstone");
                    assert!(!tombstone.online);
                }
            }
            other => panic!("expected ConfigPush, got {other:?}"),
        }

        // Nothing left to prune: no further events or broadcasts.
        assert!(state.prune_offline_devices().await.unwrap().is_empty());
        assert!(collect_event_kinds(&mut events).is_empty());
        assert!(rx_online.try_recv().is_err());
    }

    #[tokio::test]
    async fn heartbeat_write_coalescing_updates_memory_and_persists_on_change_or_interval() {
        let state = test_state();
        let (tx, _c, _p) = AgentSender::channel_pair();
        let mut dev = test_device("dev-coalesce");
        dev.last_seen_unix = 1_000;
        state
            .register_agent_with_device(&dev, 1, tx)
            .await
            .unwrap();

        assert_eq!(
            state
                .store
                .get_device("dev-coalesce")
                .unwrap()
                .unwrap()
                .last_seen_unix,
            1_000
        );

        // Unchanged heartbeat +15s: in-memory last_seen_unix advances, SQLite is NOT written.
        let mut hb1 = dev.clone();
        hb1.last_seen_unix = 1_015;
        assert!(state.heartbeat_device_if_owner(&hb1, 1).await.unwrap());
        assert_eq!(
            state
                .store
                .get_device("dev-coalesce")
                .unwrap()
                .unwrap()
                .last_seen_unix,
            1_000,
            "unchanged heartbeat within 300s must not write to SQLite"
        );
        assert_eq!(
            state
                .get_device("dev-coalesce")
                .await
                .unwrap()
                .unwrap()
                .last_seen_unix,
            1_015,
            "get_device must merge real-time last_seen_mem"
        );
        let listed = state.list_devices().await.unwrap();
        assert_eq!(listed[0].last_seen_unix, 1_015);

        // Another unchanged heartbeat +30s: still coalesced in memory.
        let mut hb2 = dev.clone();
        hb2.last_seen_unix = 1_030;
        assert!(state.heartbeat_device_if_owner(&hb2, 1).await.unwrap());
        assert_eq!(
            state
                .store
                .get_device("dev-coalesce")
                .unwrap()
                .unwrap()
                .last_seen_unix,
            1_000
        );
        assert_eq!(
            state
                .get_device("dev-coalesce")
                .await
                .unwrap()
                .unwrap()
                .last_seen_unix,
            1_030
        );

        // Metadata change (nat_type / version) immediately persists to SQLite.
        let mut hb_changed = dev.clone();
        hb_changed.nat_type = "symmetric".to_string();
        hb_changed.version = "0.2.0".to_string();
        hb_changed.last_seen_unix = 1_045;
        assert!(state
            .heartbeat_device_if_owner(&hb_changed, 1)
            .await
            .unwrap());
        let stored_after_change = state.store.get_device("dev-coalesce").unwrap().unwrap();
        assert_eq!(stored_after_change.nat_type, "symmetric");
        assert_eq!(stored_after_change.version, "0.2.0");
        assert_eq!(stored_after_change.last_seen_unix, 1_045);

        // Unchanged heartbeat after >= 300s triggers periodic SQLite persistence.
        let mut hb_periodic = hb_changed.clone();
        hb_periodic.last_seen_unix = 1_045 + HEARTBEAT_PERSIST_INTERVAL_SECS as u64;
        assert!(state
            .heartbeat_device_if_owner(&hb_periodic, 1)
            .await
            .unwrap());
        assert_eq!(
            state
                .store
                .get_device("dev-coalesce")
                .unwrap()
                .unwrap()
                .last_seen_unix,
            1_045 + HEARTBEAT_PERSIST_INTERVAL_SECS as u64
        );
    }

    #[tokio::test]
    async fn unregister_and_delete_cancel_pending_power_control() {
        let state = test_state();
        let (tx1, _c1, _p1) = AgentSender::channel_pair();
        state
            .register_agent_with_device(&test_device("dev-pwr"), 1, tx1)
            .await
            .unwrap();

        let (reply_tx1, mut reply_rx1) = oneshot::channel();
        state
            .pending_power_control
            .lock()
            .unwrap()
            .insert("pwr-1".to_string(), ("dev-pwr".to_string(), 1, reply_tx1));

        assert!(state.unregister_agent("dev-pwr", 1).await);
        assert!(matches!(
            reply_rx1.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));
        assert!(state
            .pending_power_control
            .lock()
            .unwrap()
            .get("pwr-1")
            .is_none());

        let (tx2, _c2, _p2) = AgentSender::channel_pair();
        state
            .register_agent_with_device(&test_device("dev-pwr"), 2, tx2)
            .await
            .unwrap();
        let (reply_tx2, mut reply_rx2) = oneshot::channel();
        state
            .pending_power_control
            .lock()
            .unwrap()
            .insert("pwr-2".to_string(), ("dev-pwr".to_string(), 2, reply_tx2));

        assert!(state.delete_device_and_revoke("dev-pwr").await.unwrap());
        assert!(matches!(
            reply_rx2.try_recv(),
            Err(oneshot::error::TryRecvError::Closed)
        ));
        assert!(state
            .pending_power_control
            .lock()
            .unwrap()
            .get("pwr-2")
            .is_none());
    }
}
