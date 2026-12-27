use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use p2p_proto::{ControllerToAgent, LinkStatus, NetworkConfig, RpcData, RpcOp};
use thiserror::Error;
use tokio::sync::{mpsc, oneshot, RwLock};

use crate::auth::MasterToken;
use crate::store::Store;

/// Window in seconds after the last heartbeat during which a device is considered online
/// if its control WebSocket is not currently tracked.
pub const HEARTBEAT_ONLINE_SECS: u64 = 90;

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
    #[error("file proxy request timed out")]
    Timeout,
    #[error("file proxy request canceled (agent disconnected)")]
    Canceled,
    #[error("{0}")]
    Remote(String),
}

type PendingProxyMap = HashMap<String, (String, oneshot::Sender<FileProxyReply>)>;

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
    tx: mpsc::UnboundedSender<ControllerToAgent>,
}

/// Shared control-plane state. Holds metadata, signaling channels, and transient in-memory
/// request/response waiters for the opt-in emergency file proxy (zero disk writes).
#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    pub master_token: MasterToken,
    pub public_url: String,
    pub web_dir: PathBuf,
    next_conn_id: Arc<AtomicU64>,
    next_proxy_req_id: Arc<AtomicU64>,
    online_agents: Arc<RwLock<HashMap<String, ConnectedAgent>>>,
    links: Arc<RwLock<HashMap<(String, String), LinkStatus>>>,
    pending_file_proxy: Arc<Mutex<PendingProxyMap>>,
}

impl AppState {
    pub fn new(
        store: Store,
        master_token: MasterToken,
        public_url: String,
        web_dir: PathBuf,
    ) -> Self {
        Self {
            store,
            master_token,
            public_url: public_url.trim_end_matches('/').to_string(),
            web_dir,
            next_conn_id: Arc::new(AtomicU64::new(1)),
            next_proxy_req_id: Arc::new(AtomicU64::new(1)),
            online_agents: Arc::new(RwLock::new(HashMap::new())),
            links: Arc::new(RwLock::new(HashMap::new())),
            pending_file_proxy: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn alloc_conn_id(&self) -> u64 {
        self.next_conn_id.fetch_add(1, Ordering::Relaxed)
    }

    pub async fn register_agent(
        &self,
        device_id: String,
        conn_id: u64,
        tx: mpsc::UnboundedSender<ControllerToAgent>,
    ) {
        let mut agents = self.online_agents.write().await;
        agents.insert(device_id, ConnectedAgent { conn_id, tx });
    }

    /// Removes the live WS entry (and its outgoing link entries + pending file-proxy waiters)
    /// only if it still belongs to `conn_id`. Returns `true` if the device is now offline.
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
            {
                let mut links = self.links.write().await;
                links.retain(|(from, _), _| from != device_id);
            }
            self.cancel_pending_file_proxy(device_id);
        }
        removed
    }

    fn cancel_pending_file_proxy(&self, device_id: &str) {
        if let Ok(mut pending) = self.pending_file_proxy.lock() {
            pending.retain(|_, (owner, _)| owner != device_id);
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

        let seq = self.next_proxy_req_id.fetch_add(1, Ordering::Relaxed);
        let request_id = format!("fp-{seq}");
        let (tx, rx) = oneshot::channel::<FileProxyReply>();

        {
            let mut pending = self
                .pending_file_proxy
                .lock()
                .map_err(|_| ProxyError::Canceled)?;
            pending.insert(request_id.clone(), (device_id.to_string(), tx));
        }

        let mut guard = PendingProxyGuard {
            map: Arc::clone(&self.pending_file_proxy),
            request_id: request_id.clone(),
            active: true,
        };

        let sent = self
            .send_to_device(
                device_id,
                ControllerToAgent::FileProxyRequest { request_id, op },
            )
            .await;
        if !sent {
            return Err(ProxyError::AgentOffline(device_id.to_string()));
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
        if let Some((_, tx)) = entry {
            let _ = tx.send(reply);
        }
    }

    /// Resolve a pending file-proxy waiter only if it belongs to `device_id`.
    pub fn resolve_file_proxy_response_for_device(
        &self,
        device_id: &str,
        request_id: &str,
        reply: FileProxyReply,
    ) {
        let entry = self.pending_file_proxy.lock().ok().and_then(|mut pending| {
            let matches_owner = pending
                .get(request_id)
                .is_some_and(|(owner, _)| owner == device_id);
            if matches_owner {
                pending.remove(request_id)
            } else {
                None
            }
        });
        if let Some((_, tx)) = entry {
            let _ = tx.send(reply);
        }
    }

    pub async fn has_live_ws(&self, device_id: &str) -> bool {
        let agents = self.online_agents.read().await;
        agents.contains_key(device_id)
    }

    pub async fn is_device_online(&self, device_id: &str, last_seen_unix: u64) -> bool {
        if self.has_live_ws(device_id).await {
            return true;
        }
        let now = unix_now();
        last_seen_unix > 0 && now.saturating_sub(last_seen_unix) <= HEARTBEAT_ONLINE_SECS
    }

    pub async fn send_to_device(&self, device_id: &str, msg: ControllerToAgent) -> bool {
        let tx = {
            let agents = self.online_agents.read().await;
            agents.get(device_id).map(|a| a.tx.clone())
        };
        match tx {
            Some(sender) => sender.send(msg).is_ok(),
            None => false,
        }
    }

    pub async fn broadcast_config(&self, config: &NetworkConfig) -> usize {
        let senders: Vec<mpsc::UnboundedSender<ControllerToAgent>> = {
            let agents = self.online_agents.read().await;
            agents.values().map(|a| a.tx.clone()).collect()
        };
        let mut delivered = 0usize;
        for tx in senders {
            if tx
                .send(ControllerToAgent::ConfigPush {
                    config: config.clone(),
                })
                .is_ok()
            {
                delivered += 1;
            }
        }
        delivered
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
        let map = self.links.read().await;
        let mut out: Vec<LinkStatus> = map.values().cloned().collect();
        out.sort_by(|a, b| {
            a.from_device_id
                .cmp(&b.from_device_id)
                .then_with(|| a.to_device_id.cmp(&b.to_device_id))
        });
        out
    }

    pub async fn remove_device_runtime(&self, device_id: &str) {
        {
            let mut agents = self.online_agents.write().await;
            agents.remove(device_id);
        }
        {
            let mut links = self.links.write().await;
            links.retain(|(from, to), _| from != device_id && to != device_id);
        }
        self.cancel_pending_file_proxy(device_id);
    }
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
