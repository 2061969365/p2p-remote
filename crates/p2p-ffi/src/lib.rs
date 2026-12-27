//! C/JNI FFI bindings for Android and embedded `p2p-remote` clients.
//!
//! Design invariant: **zero global mutable singletons**. Every [`P2pHandle`]
//! owns its own Tokio runtime, active encrypted [`TunnelSession`], optional
//! [`RpcClient`], optional TUN descriptor attachment, and redacted status
//! snapshot. Secrets (`psk_b64`, `master_token`) are never emitted in logs or
//! status JSON.

use std::ffi::{CStr, CString};
use std::future::Future;
use std::net::{Ipv4Addr, SocketAddr};
use std::os::raw::c_char;
use std::path::Path;
use std::pin::Pin;
use std::ptr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use p2p_agent::ws_client::{run_controller_client, ControllerHandle};
use p2p_agent::{AgentConfig, SessionManager};
use p2p_proto::{DeviceOs, FileEntry, PowerActionKind, CONTROL_RPC_RULE_IDX};
use p2p_rpc::{RpcClient, RpcError};
use p2p_tun::{TunConfig, DEFAULT_TUN_MTU, DEFAULT_TUN_NAME};
use p2p_tunnel::{
    decode_psk_base64, parse_forward_spec, run_guest_forwarder, ForwardRule, TunnelConfig,
    TunnelSession, TunnelStats, UdpTransport,
};
use serde::{Deserialize, Serialize};
use tokio::net::UdpSocket;
use tokio::sync::{watch, Mutex as AsyncMutex};

#[cfg(target_os = "android")]
mod jni_android;

/// NUL-terminated crate version string returned by [`p2p_version`].
const VERSION_CSTR: &[u8] = concat!(env!("CARGO_PKG_VERSION"), "\0").as_bytes();

/// Stable C-ABI error codes returned by `p2p_*` functions.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum P2pErrorCode {
    Ok = 0,
    NullPointer = 1,
    InvalidUtf8 = 2,
    InvalidConfig = 3,
    AlreadyStarted = 4,
    NotStarted = 5,
    RuntimeError = 6,
    ConnectFailed = 7,
    RpcError = 8,
    InvalidArgument = 9,
}

/// JSON configuration accepted by [`p2p_create`].
#[derive(Debug, Clone, Deserialize)]
pub struct FfiConfig {
    /// Base64-encoded 32-byte pre-shared key (redacted from status and logs).
    /// May be omitted or empty in controller-managed mode (derived from `master_token`).
    #[serde(default)]
    pub psk_b64: String,
    /// Optional direct remote peer socket address (IPv4 or IPv6, e.g. `127.0.0.1:40000` or `[::1]:40000`).
    #[serde(default)]
    pub peer_addr: Option<String>,
    /// Optional local UDP bind address (defaults to matching family ephemeral port).
    #[serde(default)]
    pub bind_addr: Option<String>,
    /// Handshake role: `"initiator"` (default) or `"responder"`.
    #[serde(default)]
    pub role: Option<String>,
    /// Optional signaling endpoint URL (informational/future hole-punch hook).
    #[serde(default)]
    pub signaling_url: Option<String>,
    /// Local device ID (optional).
    #[serde(default)]
    pub device_id: Option<String>,
    /// Remote peer device ID (optional).
    #[serde(default)]
    pub peer_device_id: Option<String>,
    /// Optional controller master token (NEVER logged or returned in status JSON).
    #[serde(default)]
    pub master_token: Option<String>,
    /// Optional TCP/UDP forwarding specs (`"tcp:47989=127.0.0.1:47989"`).
    #[serde(default)]
    pub forwards: Vec<String>,
    /// Optional per-channel XOR UDP FEC group size (`0` = disabled, `>= 2` enabled).
    #[serde(default)]
    pub udp_fec_k: u8,
    /// Handshake timeout in milliseconds (default: 10000).
    #[serde(default)]
    pub handshake_timeout_ms: Option<u64>,
    /// Heartbeat interval in milliseconds (default: 2000).
    #[serde(default)]
    pub heartbeat_interval_ms: Option<u64>,
    /// Idle timeout in milliseconds (default: 20000).
    #[serde(default)]
    pub idle_timeout_ms: Option<u64>,
    /// Whether relay fallback is allowed (always `false` in zero-relay mode).
    #[serde(default)]
    pub allow_relay: bool,
    /// Whether optional TUN/VPN mode is enabled.
    #[serde(default)]
    pub enable_tun: bool,
    /// Optional TUN MTU override.
    #[serde(default)]
    pub tun_mtu: Option<u16>,
    /// Optional TUN CIDR string (e.g. `"10.88.0.2/24"`).
    #[serde(default)]
    pub tun_cidr: Option<String>,
}

/// Redacted runtime status snapshot serialized by [`p2p_status_json`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct P2pStatusSnapshot {
    pub version: String,
    pub state: String,
    pub role: String,
    pub peer_addr: Option<String>,
    pub local_addr: Option<String>,
    pub device_id: Option<String>,
    pub peer_device_id: Option<String>,
    pub has_signaling_url: bool,
    pub has_psk: bool,
    pub has_master_token: bool,
    pub allow_relay: bool,
    pub enable_tun: bool,
    pub tun_attached: bool,
    pub tun_mtu: Option<u16>,
    pub controller_connected: bool,
    pub connected_peers: Vec<String>,
    pub rpc_connected: bool,
    pub forwards_count: usize,
    pub udp_fec_k: u8,
    pub tunnel_stats: Option<TunnelStats>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TransferAck {
    ok: bool,
    local_path: String,
    remote_path: String,
    sha256: String,
}

struct HandleInner {
    started: bool,
    state: String,
    session: Option<Arc<TunnelSession>>,
    rpc_client: Option<Arc<AsyncMutex<RpcClient>>>,
    forward_shutdown: Option<watch::Sender<bool>>,
    agent_manager: Option<Arc<SessionManager>>,
    agent_controller: Option<ControllerHandle>,
    agent_ws_task: Option<tokio::task::JoinHandle<()>>,
    local_addr: Option<String>,
    tun_config: Option<TunConfig>,
    attached_tun: Option<(i32, u16)>,
    last_error: Option<String>,
}

/// Self-contained P2P client handle with zero global mutable state.
pub struct P2pHandle {
    runtime: tokio::runtime::Runtime,
    config: FfiConfig,
    psk: Option<[u8; 32]>,
    parsed_forwards: Vec<ForwardRule>,
    is_initiator: bool,
    inner: Mutex<HandleInner>,
}

fn parse_tun_cidr_config(cidr_str: &str, mtu: u16) -> Result<TunConfig, String> {
    let (addr_str, prefix_str) = cidr_str
        .trim()
        .split_once('/')
        .ok_or_else(|| format!("invalid tun_cidr '{cidr_str}': expected ip/prefix"))?;
    let address: Ipv4Addr = addr_str
        .parse()
        .map_err(|e| format!("invalid tun_cidr address '{addr_str}': {e}"))?;
    let prefix_len: u8 = prefix_str
        .parse()
        .map_err(|e| format!("invalid tun_cidr prefix '{prefix_str}': {e}"))?;
    if prefix_len > 32 {
        return Err(format!("invalid tun_cidr prefix length {prefix_len}"));
    }
    let mask = if prefix_len == 0 {
        0
    } else {
        u32::MAX << (32 - prefix_len)
    };
    let netmask = Ipv4Addr::from(mask);
    let cfg = TunConfig {
        name: DEFAULT_TUN_NAME.to_string(),
        address,
        netmask,
        mtu,
    };
    cfg.validate().map_err(|e| e.to_string())?;
    Ok(cfg)
}

impl P2pHandle {
    fn from_config_json(config_json: &str) -> Result<Self, (P2pErrorCode, String)> {
        let config: FfiConfig = serde_json::from_str(config_json)
            .map_err(|e| (P2pErrorCode::InvalidConfig, format!("invalid JSON: {e}")))?;

        let has_peer_addr = config
            .peer_addr
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let has_controller = config
            .signaling_url
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
            && config
                .master_token
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty());

        let trimmed_psk = config.psk_b64.trim();
        let psk = if !trimmed_psk.is_empty() {
            Some(
                decode_psk_base64(trimmed_psk)
                    .map_err(|e| (P2pErrorCode::InvalidConfig, format!("invalid psk_b64: {e}")))?,
            )
        } else if has_peer_addr || !has_controller {
            return Err((
                P2pErrorCode::InvalidConfig,
                "psk_b64 is required unless signaling_url and master_token are both set"
                    .to_string(),
            ));
        } else {
            None
        };

        let is_initiator = match config.role.as_deref().unwrap_or("initiator") {
            "initiator" | "guest" | "client" => true,
            "responder" | "host" | "server" => false,
            other => {
                return Err((
                    P2pErrorCode::InvalidConfig,
                    format!("invalid role '{other}'"),
                ));
            }
        };

        if let Some(peer) = config.peer_addr.as_deref() {
            if !peer.trim().is_empty() {
                peer.parse::<SocketAddr>().map_err(|e| {
                    (
                        P2pErrorCode::InvalidConfig,
                        format!("invalid peer_addr: {e}"),
                    )
                })?;
            }
        }

        if let Some(bind) = config.bind_addr.as_deref() {
            if !bind.trim().is_empty() {
                bind.parse::<SocketAddr>().map_err(|e| {
                    (
                        P2pErrorCode::InvalidConfig,
                        format!("invalid bind_addr: {e}"),
                    )
                })?;
            }
        }

        let mut parsed_forwards = Vec::with_capacity(config.forwards.len());
        for (idx, spec) in config.forwards.iter().enumerate() {
            let rule_idx = u16::try_from(idx).map_err(|_| {
                (
                    P2pErrorCode::InvalidConfig,
                    "too many forward rules".to_string(),
                )
            })?;
            let rule = parse_forward_spec(spec, rule_idx).map_err(|e| {
                (
                    P2pErrorCode::InvalidConfig,
                    format!("invalid forward spec: {e}"),
                )
            })?;
            parsed_forwards.push(rule);
        }

        let tun_config = if config.enable_tun {
            let cidr = config.tun_cidr.as_deref().unwrap_or("10.88.0.2/24");
            let cfg = parse_tun_cidr_config(cidr, config.tun_mtu.unwrap_or(DEFAULT_TUN_MTU))
                .map_err(|e| (P2pErrorCode::InvalidConfig, e))?;
            Some(cfg)
        } else {
            None
        };

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .thread_name("p2p-ffi-rt")
            .build()
            .map_err(|e| (P2pErrorCode::RuntimeError, format!("runtime init: {e}")))?;

        Ok(Self {
            runtime,
            config,
            psk,
            parsed_forwards,
            is_initiator,
            inner: Mutex::new(HandleInner {
                started: false,
                state: "created".to_string(),
                session: None,
                rpc_client: None,
                forward_shutdown: None,
                agent_manager: None,
                agent_controller: None,
                agent_ws_task: None,
                local_addr: None,
                tun_config,
                attached_tun: None,
                last_error: None,
            }),
        })
    }

    fn tunnel_config(&self, psk: [u8; 32]) -> TunnelConfig {
        TunnelConfig {
            psk,
            handshake_timeout: Duration::from_millis(
                self.config.handshake_timeout_ms.unwrap_or(10_000).max(500),
            ),
            heartbeat_interval: Duration::from_millis(
                self.config.heartbeat_interval_ms.unwrap_or(2_000).max(200),
            ),
            idle_timeout: Duration::from_millis(
                self.config.idle_timeout_ms.unwrap_or(20_000).max(1_000),
            ),
            udp_fec_k: self.config.udp_fec_k,
            ..TunnelConfig::default()
        }
    }

    fn start(&self) -> P2pErrorCode {
        {
            let mut inner = match self.inner.lock() {
                Ok(g) => g,
                Err(_) => return P2pErrorCode::RuntimeError,
            };
            if inner.started {
                return P2pErrorCode::AlreadyStarted;
            }
            inner.state = "connecting".to_string();
            inner.last_error = None;
        }

        let peer_addr_str = self
            .config
            .peer_addr
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let Some(peer_str) = peer_addr_str else {
            let signaling_url = self
                .config
                .signaling_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let master_token = self
                .config
                .master_token
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());

            // Case 2: Controller-managed mode (zero-config WS signaling + dual-stack IPv6→IPv4).
            if let (Some(url), Some(token)) = (signaling_url, master_token) {
                let device_id = self
                    .config
                    .device_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("ffi-{}", p2p_agent::config::generate_device_id()));
                let device_name = self
                    .config
                    .device_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| "Android".to_string());
                let psk_base64 = {
                    let trimmed = self.config.psk_b64.trim();
                    if trimmed.is_empty() {
                        None
                    } else {
                        Some(trimmed.to_string())
                    }
                };
                let os_override = if cfg!(target_os = "android") {
                    Some(DeviceOs::Android)
                } else {
                    None
                };

                let agent_cfg = AgentConfig {
                    controller_url: url.to_string(),
                    master_token: token.to_string(),
                    device_id,
                    device_name,
                    role: "guest".to_string(),
                    os_override,
                    fs_enabled: false,
                    power_enabled: false,
                    tun_enabled: self.config.enable_tun,
                    psk_base64,
                    disable_ipv6_discovery: false,
                    ..AgentConfig::default()
                };

                let manager = match SessionManager::new(agent_cfg) {
                    Ok(m) => Arc::new(m),
                    Err(e) => {
                        self.set_error(format!("agent init failed: {e}"));
                        return P2pErrorCode::InvalidConfig;
                    }
                };

                let (ctrl, ws_task) = self
                    .runtime
                    .block_on(async { run_controller_client(Arc::clone(&manager)) });

                if let Ok(mut inner) = self.inner.lock() {
                    inner.started = true;
                    inner.state = "connecting".to_string();
                    inner.agent_manager = Some(manager);
                    inner.agent_controller = Some(ctrl);
                    inner.agent_ws_task = Some(ws_task);
                    inner.last_error = None;
                }
                return P2pErrorCode::Ok;
            }

            // Case 3: Signaling-only or config-validated handle without an immediate direct peer.
            if let Ok(mut inner) = self.inner.lock() {
                inner.started = true;
                inner.state = if signaling_url.is_some() {
                    "awaiting_signaling".to_string()
                } else {
                    "ready".to_string()
                };
            }
            return P2pErrorCode::Ok;
        };

        let Some(psk) = self.psk else {
            self.set_error("psk_b64 is required for direct peer mode".to_string());
            return P2pErrorCode::InvalidConfig;
        };

        let peer_addr: SocketAddr = match peer_str.parse() {
            Ok(a) => a,
            Err(e) => {
                self.set_error(format!("invalid peer_addr: {e}"));
                return P2pErrorCode::InvalidConfig;
            }
        };

        let bind_addr: SocketAddr = match self
            .config
            .bind_addr
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(s) => match s.parse() {
                Ok(a) => a,
                Err(e) => {
                    self.set_error(format!("invalid bind_addr: {e}"));
                    return P2pErrorCode::InvalidConfig;
                }
            },
            None => match peer_addr {
                SocketAddr::V4(_) => "0.0.0.0:0".parse().expect("valid v4 bind"),
                SocketAddr::V6(_) => "[::]:0".parse().expect("valid v6 bind"),
            },
        };

        let tunnel_cfg = self.tunnel_config(psk);
        let is_initiator = self.is_initiator;
        let forwards = self.parsed_forwards.clone();

        let connect_result = self.runtime.block_on(async move {
            let sock = Arc::new(UdpSocket::bind(bind_addr).await?);
            let local_addr = sock.local_addr()?.to_string();
            let transport = Arc::new(UdpTransport::single(sock, peer_addr));

            let (session, events) = if is_initiator {
                TunnelSession::connect_initiator(transport, tunnel_cfg).await
            } else {
                TunnelSession::accept_responder(transport, tunnel_cfg).await
            }
            .map_err(|e| std::io::Error::other(e.to_string()))?;

            let session = Arc::new(session);
            let (shutdown_tx, shutdown_rx) = watch::channel(false);

            if !forwards.is_empty() {
                let fwd_session = Arc::clone(&session);
                tokio::spawn(async move {
                    let _ = run_guest_forwarder(fwd_session, events, forwards, shutdown_rx).await;
                });
            } else {
                tokio::spawn(async move {
                    let mut events = events;
                    let mut shutdown_rx = shutdown_rx;
                    loop {
                        tokio::select! {
                            _ = shutdown_rx.changed() => {
                                if *shutdown_rx.borrow() {
                                    break;
                                }
                            }
                            ev = events.recv() => {
                                if ev.is_none() {
                                    break;
                                }
                            }
                        }
                    }
                });
            }

            Ok::<_, std::io::Error>((session, shutdown_tx, local_addr))
        });

        match connect_result {
            Ok((session, shutdown_tx, local_addr)) => {
                if let Ok(mut inner) = self.inner.lock() {
                    inner.started = true;
                    inner.state = "connected".to_string();
                    inner.session = Some(session);
                    inner.forward_shutdown = Some(shutdown_tx);
                    inner.local_addr = Some(local_addr);
                    inner.last_error = None;
                }
                P2pErrorCode::Ok
            }
            Err(e) => {
                self.set_error(format!("connect failed: {e}"));
                P2pErrorCode::ConnectFailed
            }
        }
    }

    fn stop(&self) -> P2pErrorCode {
        let (session, rpc_client, shutdown_tx, agent_manager, agent_controller, agent_ws_task) = {
            let mut inner = match self.inner.lock() {
                Ok(g) => g,
                Err(_) => return P2pErrorCode::RuntimeError,
            };
            inner.started = false;
            inner.state = "stopped".to_string();
            (
                inner.session.take(),
                inner.rpc_client.take(),
                inner.forward_shutdown.take(),
                inner.agent_manager.take(),
                inner.agent_controller.take(),
                inner.agent_ws_task.take(),
            )
        };

        if let Some(tx) = shutdown_tx {
            let _ = tx.send(true);
        }
        if let Some(ctrl) = agent_controller {
            ctrl.shutdown();
        }

        self.runtime.block_on(async move {
            if let Some(mut ws_task) = agent_ws_task {
                if tokio::time::timeout(Duration::from_secs(2), &mut ws_task)
                    .await
                    .is_err()
                {
                    ws_task.abort();
                    let _ = ws_task.await;
                }
            }
            if let Some(manager) = agent_manager {
                manager.shutdown().await;
            }
            if let Some(rpc) = rpc_client {
                let mut client = rpc.lock().await;
                client.close().await;
            }
            if let Some(sess) = session {
                sess.close().await;
            }
        });

        P2pErrorCode::Ok
    }

    fn status_snapshot(&self) -> P2pStatusSnapshot {
        let (
            state,
            local_addr,
            tun_attached,
            tun_mtu,
            rpc_connected,
            last_error,
            session_opt,
            agent_opt,
        ) = match self.inner.lock() {
            Ok(inner) => (
                inner.state.clone(),
                inner.local_addr.clone(),
                inner.attached_tun.is_some(),
                inner
                    .attached_tun
                    .map(|(_, mtu)| mtu)
                    .or_else(|| inner.tun_config.as_ref().map(|c| c.mtu)),
                inner.rpc_client.is_some(),
                inner.last_error.clone(),
                inner.session.clone(),
                inner
                    .agent_manager
                    .clone()
                    .map(|mgr| (mgr, inner.agent_controller.clone())),
            ),
            Err(_) => (
                "error".to_string(),
                None,
                false,
                None,
                false,
                Some("handle mutex poisoned".to_string()),
                None,
                None,
            ),
        };

        let (state, controller_connected, connected_peers, rpc_connected, tunnel_stats) =
            if let Some((manager, controller_opt)) = agent_opt {
                let controller_connected =
                    controller_opt.as_ref().is_some_and(|c| c.is_connected());
                let preferred_peer = self
                    .config
                    .peer_device_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let (connected_peers, stats) = self.runtime.block_on(async move {
                    let connected_peers = manager.connected_peers().await;
                    let _links = manager.link_statuses().await;
                    let target_peer = preferred_peer
                        .as_deref()
                        .filter(|p| connected_peers.iter().any(|c| c == *p))
                        .or_else(|| connected_peers.first().map(String::as_str));
                    let stats = match target_peer {
                        Some(peer) => match manager.get_peer(peer).await {
                            Some(entry) => Some(entry.session.stats().await),
                            None => None,
                        },
                        None => None,
                    };
                    (connected_peers, stats)
                });
                let state = if !connected_peers.is_empty() {
                    "connected".to_string()
                } else if controller_connected {
                    "awaiting_peer".to_string()
                } else {
                    "connecting".to_string()
                };
                let rpc_connected = !connected_peers.is_empty();
                (
                    state,
                    controller_connected,
                    connected_peers,
                    rpc_connected,
                    stats,
                )
            } else {
                let tunnel_stats = session_opt.map(|sess| self.runtime.block_on(sess.stats()));
                (state, false, Vec::new(), rpc_connected, tunnel_stats)
            };

        P2pStatusSnapshot {
            version: env!("CARGO_PKG_VERSION").to_string(),
            state,
            role: if self.is_initiator {
                "initiator".to_string()
            } else {
                "responder".to_string()
            },
            peer_addr: self.config.peer_addr.clone(),
            local_addr,
            device_id: self.config.device_id.clone(),
            peer_device_id: self.config.peer_device_id.clone(),
            has_signaling_url: self
                .config
                .signaling_url
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
            has_psk: self.psk.is_some(),
            has_master_token: self
                .config
                .master_token
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty()),
            allow_relay: self.config.allow_relay,
            enable_tun: self.config.enable_tun,
            tun_attached,
            tun_mtu,
            controller_connected,
            connected_peers,
            rpc_connected,
            forwards_count: self.parsed_forwards.len(),
            udp_fec_k: self.config.udp_fec_k,
            tunnel_stats,
            last_error,
        }
    }

    fn attach_tun_fd(&self, fd: i32, mtu: u16) -> P2pErrorCode {
        if fd < 0 || mtu < 576 {
            return P2pErrorCode::InvalidArgument;
        }
        let mut inner = match self.inner.lock() {
            Ok(g) => g,
            Err(_) => return P2pErrorCode::RuntimeError,
        };
        inner.attached_tun = Some((fd, mtu));
        if let Some(cfg) = inner.tun_config.as_mut() {
            cfg.mtu = mtu;
        } else if let Ok(cfg) = parse_tun_cidr_config("10.88.0.2/24", mtu) {
            inner.tun_config = Some(cfg);
        }
        P2pErrorCode::Ok
    }

    fn ensure_rpc_client(&self) -> Result<Arc<AsyncMutex<RpcClient>>, P2pErrorCode> {
        let (existing, session) = {
            let inner = self.inner.lock().map_err(|_| P2pErrorCode::RuntimeError)?;
            if !inner.started {
                return Err(P2pErrorCode::NotStarted);
            }
            (inner.rpc_client.clone(), inner.session.clone())
        };

        if let Some(client) = existing {
            return Ok(client);
        }

        let Some(sess) = session else {
            return Err(P2pErrorCode::NotStarted);
        };

        let stream = self
            .runtime
            .block_on(sess.open_tcp(CONTROL_RPC_RULE_IDX))
            .map_err(|e| {
                self.set_error(format!("open RPC stream failed: {e}"));
                P2pErrorCode::RpcError
            })?;

        let client = Arc::new(AsyncMutex::new(RpcClient::new(stream)));
        if let Ok(mut inner) = self.inner.lock() {
            inner.rpc_client = Some(Arc::clone(&client));
        }
        Ok(client)
    }

    fn with_rpc_client<T, F>(&self, op_name: &str, f: F) -> Result<T, P2pErrorCode>
    where
        F: for<'a> FnOnce(
            &'a mut RpcClient,
        ) -> Pin<Box<dyn Future<Output = Result<T, RpcError>> + 'a>>,
    {
        let agent_manager = {
            let inner = self.inner.lock().map_err(|_| P2pErrorCode::RuntimeError)?;
            if !inner.started {
                return Err(P2pErrorCode::NotStarted);
            }
            inner.agent_manager.clone()
        };

        if let Some(manager) = agent_manager {
            let preferred_peer = self
                .config
                .peer_device_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            let res = self.runtime.block_on(async move {
                let connected = manager.connected_peers().await;
                let target_peer = preferred_peer
                    .as_deref()
                    .filter(|p| connected.iter().any(|c| c == *p))
                    .or_else(|| connected.first().map(String::as_str))
                    .map(str::to_string)
                    .ok_or_else(|| "no connected peer available".to_string())?;
                let mut rpc = manager
                    .open_rpc_client(&target_peer)
                    .await
                    .map_err(|e| e.to_string())?;
                let out = f(&mut rpc).await.map_err(|e| e.to_string());
                rpc.close().await;
                out
            });

            return res.map_err(|msg| {
                self.set_error(format!("{op_name} failed: {msg}"));
                P2pErrorCode::RpcError
            });
        }

        let client = self.ensure_rpc_client()?;
        let res = self.runtime.block_on(async move {
            let mut guard = client.lock().await;
            f(&mut guard).await
        });

        res.map_err(|e| {
            self.set_error(format!("{op_name} failed: {e}"));
            P2pErrorCode::RpcError
        })
    }

    fn set_error(&self, msg: String) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.state = "error".to_string();
            inner.last_error = Some(msg);
        }
    }
}

impl Drop for P2pHandle {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

unsafe fn read_c_str(ptr: *const c_char) -> Result<String, P2pErrorCode> {
    if ptr.is_null() {
        return Err(P2pErrorCode::NullPointer);
    }
    CStr::from_ptr(ptr)
        .to_str()
        .map(str::to_string)
        .map_err(|_| P2pErrorCode::InvalidUtf8)
}

unsafe fn write_c_string_out(out_ptr: *mut *mut c_char, value: String) -> Result<(), P2pErrorCode> {
    if out_ptr.is_null() {
        return Err(P2pErrorCode::NullPointer);
    }
    let cstr = CString::new(value).map_err(|_| P2pErrorCode::RuntimeError)?;
    *out_ptr = cstr.into_raw();
    Ok(())
}

/// Return a static NUL-terminated version string for `p2p-ffi`.
#[no_mangle]
pub extern "C" fn p2p_version() -> *const c_char {
    VERSION_CSTR.as_ptr() as *const c_char
}

/// Free a string previously returned by `p2p_*` APIs.
///
/// # Safety
///
/// `ptr` must either be null or a pointer returned by a `p2p_*` function in this library.
#[no_mangle]
pub unsafe extern "C" fn p2p_string_free(ptr: *mut c_char) {
    if !ptr.is_null() {
        drop(CString::from_raw(ptr));
    }
}

/// Create a new self-contained [`P2pHandle`] from a JSON configuration string.
///
/// # Safety
///
/// `config_json` must be a valid NUL-terminated UTF-8 string and `out_handle` must be writable.
#[no_mangle]
pub unsafe extern "C" fn p2p_create(
    config_json: *const c_char,
    out_handle: *mut *mut P2pHandle,
) -> P2pErrorCode {
    if out_handle.is_null() {
        return P2pErrorCode::NullPointer;
    }
    *out_handle = ptr::null_mut();

    let json = match read_c_str(config_json) {
        Ok(s) => s,
        Err(code) => return code,
    };

    match P2pHandle::from_config_json(&json) {
        Ok(handle) => {
            *out_handle = Box::into_raw(Box::new(handle));
            P2pErrorCode::Ok
        }
        Err((code, _msg)) => code,
    }
}

/// Start the P2P tunnel handle (connects direct peer if `peer_addr` is configured).
///
/// # Safety
///
/// `handle` must be a valid pointer returned by [`p2p_create`].
#[no_mangle]
pub unsafe extern "C" fn p2p_start(handle: *mut P2pHandle) -> P2pErrorCode {
    if handle.is_null() {
        return P2pErrorCode::NullPointer;
    }
    (*handle).start()
}

/// Stop the active tunnel session and forwarders on `handle`.
///
/// # Safety
///
/// `handle` must be a valid pointer returned by [`p2p_create`].
#[no_mangle]
pub unsafe extern "C" fn p2p_stop(handle: *mut P2pHandle) -> P2pErrorCode {
    if handle.is_null() {
        return P2pErrorCode::NullPointer;
    }
    (*handle).stop()
}

/// Stop and free a [`P2pHandle`].
///
/// # Safety
///
/// `handle` must either be null or a valid pointer returned by [`p2p_create`], freed at most once.
#[no_mangle]
pub unsafe extern "C" fn p2p_destroy(handle: *mut P2pHandle) {
    if !handle.is_null() {
        drop(Box::from_raw(handle));
    }
}

/// Serialize a redacted [`P2pStatusSnapshot`] JSON object for `handle`.
///
/// # Safety
///
/// `handle` must be valid and `out_json` must be writable. Free the returned string with [`p2p_string_free`].
#[no_mangle]
pub unsafe extern "C" fn p2p_status_json(
    handle: *mut P2pHandle,
    out_json: *mut *mut c_char,
) -> P2pErrorCode {
    if handle.is_null() || out_json.is_null() {
        return P2pErrorCode::NullPointer;
    }
    *out_json = ptr::null_mut();

    let snapshot = (*handle).status_snapshot();
    match serde_json::to_string(&snapshot) {
        Ok(json) => write_c_string_out(out_json, json)
            .err()
            .unwrap_or(P2pErrorCode::Ok),
        Err(_) => P2pErrorCode::RuntimeError,
    }
}

/// List a remote directory over the encrypted `CONTROL_RPC_RULE_IDX` stream.
/// Passing an empty `path` returns the remote peer's filesystem roots as directory entries.
///
/// # Safety
///
/// `handle` must be valid, `path` must be a valid UTF-8 C string, and `out_json` must be writable.
#[no_mangle]
pub unsafe extern "C" fn p2p_fs_list(
    handle: *mut P2pHandle,
    path: *const c_char,
    out_json: *mut *mut c_char,
) -> P2pErrorCode {
    if handle.is_null() || out_json.is_null() {
        return P2pErrorCode::NullPointer;
    }
    *out_json = ptr::null_mut();

    let path = match read_c_str(path) {
        Ok(s) => s,
        Err(code) => return code,
    };

    let h = &*handle;
    let res = h.with_rpc_client("fs_list", move |guard| {
        Box::pin(async move {
            if path.trim().is_empty() {
                let roots = guard.list_roots().await?;
                Ok::<Vec<FileEntry>, RpcError>(
                    roots
                        .into_iter()
                        .map(|r| FileEntry {
                            name: r.clone(),
                            path: r,
                            is_dir: true,
                            size: 0,
                            modified_unix: 0,
                            readonly: true,
                        })
                        .collect(),
                )
            } else {
                guard.list_dir(&path).await
            }
        })
    });

    match res {
        Ok(entries) => match serde_json::to_string(&entries) {
            Ok(json) => write_c_string_out(out_json, json)
                .err()
                .unwrap_or(P2pErrorCode::Ok),
            Err(_) => P2pErrorCode::RuntimeError,
        },
        Err(code) => code,
    }
}

/// Upload a local file to `remote_path` with chunked SHA-256 verification.
///
/// # Safety
///
/// Pointers must be valid and `out_json` must be writable.
#[no_mangle]
pub unsafe extern "C" fn p2p_fs_upload(
    handle: *mut P2pHandle,
    local_path: *const c_char,
    remote_path: *const c_char,
    out_json: *mut *mut c_char,
) -> P2pErrorCode {
    if handle.is_null() || out_json.is_null() {
        return P2pErrorCode::NullPointer;
    }
    *out_json = ptr::null_mut();

    let local_path = match read_c_str(local_path) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let remote_path = match read_c_str(remote_path) {
        Ok(s) => s,
        Err(code) => return code,
    };

    let h = &*handle;
    let local_for_ack = local_path.clone();
    let remote_for_ack = remote_path.clone();
    let res = h.with_rpc_client("fs_upload", move |guard| {
        Box::pin(async move {
            guard
                .upload_file(Path::new(&local_path), &remote_path, None)
                .await
        })
    });

    match res {
        Ok(sha256) => {
            let ack = TransferAck {
                ok: true,
                local_path: local_for_ack,
                remote_path: remote_for_ack,
                sha256,
            };
            match serde_json::to_string(&ack) {
                Ok(json) => write_c_string_out(out_json, json)
                    .err()
                    .unwrap_or(P2pErrorCode::Ok),
                Err(_) => P2pErrorCode::RuntimeError,
            }
        }
        Err(code) => code,
    }
}

/// Download `remote_path` to `local_path` and return its hex SHA-256 digest in JSON.
///
/// # Safety
///
/// Pointers must be valid and `out_json` must be writable.
#[no_mangle]
pub unsafe extern "C" fn p2p_fs_download(
    handle: *mut P2pHandle,
    remote_path: *const c_char,
    local_path: *const c_char,
    out_json: *mut *mut c_char,
) -> P2pErrorCode {
    if handle.is_null() || out_json.is_null() {
        return P2pErrorCode::NullPointer;
    }
    *out_json = ptr::null_mut();

    let remote_path = match read_c_str(remote_path) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let local_path = match read_c_str(local_path) {
        Ok(s) => s,
        Err(code) => return code,
    };

    let h = &*handle;
    let remote_for_ack = remote_path.clone();
    let local_for_ack = local_path.clone();
    let res = h.with_rpc_client("fs_download", move |guard| {
        Box::pin(async move {
            guard
                .download_file(&remote_path, Path::new(&local_path), None)
                .await
        })
    });

    match res {
        Ok(sha256) => {
            let ack = TransferAck {
                ok: true,
                local_path: local_for_ack,
                remote_path: remote_for_ack,
                sha256,
            };
            match serde_json::to_string(&ack) {
                Ok(json) => write_c_string_out(out_json, json)
                    .err()
                    .unwrap_or(P2pErrorCode::Ok),
                Err(_) => P2pErrorCode::RuntimeError,
            }
        }
        Err(code) => code,
    }
}

/// Create a remote directory (including parent directories).
///
/// # Safety
///
/// `handle` and `path` must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn p2p_fs_mkdir(handle: *mut P2pHandle, path: *const c_char) -> P2pErrorCode {
    if handle.is_null() {
        return P2pErrorCode::NullPointer;
    }
    let path = match read_c_str(path) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let h = &*handle;
    match h.with_rpc_client("fs_mkdir", move |guard| {
        Box::pin(async move { guard.mkdir(&path).await })
    }) {
        Ok(()) => P2pErrorCode::Ok,
        Err(code) => code,
    }
}

/// Rename or move a remote file or directory.
///
/// # Safety
///
/// `handle`, `from`, and `to` must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn p2p_fs_rename(
    handle: *mut P2pHandle,
    from: *const c_char,
    to: *const c_char,
) -> P2pErrorCode {
    if handle.is_null() {
        return P2pErrorCode::NullPointer;
    }
    let from = match read_c_str(from) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let to = match read_c_str(to) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let h = &*handle;
    match h.with_rpc_client("fs_rename", move |guard| {
        Box::pin(async move { guard.rename(&from, &to).await })
    }) {
        Ok(()) => P2pErrorCode::Ok,
        Err(code) => code,
    }
}

/// Delete a remote file or directory.
///
/// # Safety
///
/// `handle` and `path` must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn p2p_fs_delete(
    handle: *mut P2pHandle,
    path: *const c_char,
    recursive: bool,
) -> P2pErrorCode {
    if handle.is_null() {
        return P2pErrorCode::NullPointer;
    }
    let path = match read_c_str(path) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let h = &*handle;
    match h.with_rpc_client("fs_delete", move |guard| {
        Box::pin(async move { guard.delete(&path, recursive).await })
    }) {
        Ok(()) => P2pErrorCode::Ok,
        Err(code) => code,
    }
}

/// Trigger a remote power action (`"reboot"`, `"shutdown"`, or `"cancel"`).
///
/// # Safety
///
/// All pointers must be valid and `out_json` must be writable.
#[no_mangle]
pub unsafe extern "C" fn p2p_power_action(
    handle: *mut P2pHandle,
    action: *const c_char,
    delay_secs: u32,
    confirm_token: *const c_char,
    out_json: *mut *mut c_char,
) -> P2pErrorCode {
    if handle.is_null() || out_json.is_null() {
        return P2pErrorCode::NullPointer;
    }
    *out_json = ptr::null_mut();

    let action_str = match read_c_str(action) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let confirm_token = match read_c_str(confirm_token) {
        Ok(s) => s,
        Err(code) => return code,
    };

    let kind = match action_str.trim().to_ascii_lowercase().as_str() {
        "reboot" | "restart" => PowerActionKind::Reboot,
        "shutdown" | "poweroff" => PowerActionKind::Shutdown,
        "cancel" | "abort" => PowerActionKind::Cancel,
        _ => return P2pErrorCode::InvalidArgument,
    };

    let h = &*handle;
    let res = h.with_rpc_client("power_action", move |guard| {
        Box::pin(async move { guard.power_action(kind, delay_secs, &confirm_token).await })
    });

    match res {
        Ok(result) => match serde_json::to_string(&result) {
            Ok(json) => write_c_string_out(out_json, json)
                .err()
                .unwrap_or(P2pErrorCode::Ok),
            Err(_) => P2pErrorCode::RuntimeError,
        },
        Err(code) => code,
    }
}

/// Attach an optional detached Android `VpnService` TUN file descriptor to `handle`.
///
/// Unused in default No-VPN mode so existing proxy/VPN apps keep working untouched.
///
/// # Safety
///
/// `handle` must be a valid pointer returned by [`p2p_create`].
#[no_mangle]
pub unsafe extern "C" fn p2p_attach_tun_fd(
    handle: *mut P2pHandle,
    fd: i32,
    mtu: u16,
) -> P2pErrorCode {
    if handle.is_null() {
        return P2pErrorCode::NullPointer;
    }
    (*handle).attach_tun_fd(fd, mtu)
}
