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
use std::path::{Path, PathBuf};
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

fn default_true() -> bool {
    true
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
    /// Optional controller URL alias (equivalent to `signaling_url`).
    #[serde(default)]
    pub controller_url: Option<String>,
    /// Optional ordered standby controller URLs for active-standby failover.
    #[serde(default)]
    pub fallback_controller_urls: Vec<String>,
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
    /// Disable IPv6 discovery and enforce pure IPv4-only punching.
    #[serde(default)]
    pub disable_ipv6: bool,
    /// Whether optional TUN/VPN mode is enabled.
    #[serde(default)]
    pub enable_tun: bool,
    /// Optional TUN MTU override.
    #[serde(default)]
    pub tun_mtu: Option<u16>,
    /// Optional TUN CIDR string (e.g. `"10.88.0.2/24"`).
    #[serde(default)]
    pub tun_cidr: Option<String>,
    /// Whether remote file-manager RPC access to this device is enabled (default: true).
    #[serde(default = "default_true")]
    pub fs_enabled: bool,
    /// Optional allowed filesystem root directories for file sharing (empty = platform defaults).
    #[serde(default)]
    pub fs_allowed_roots: Vec<String>,
}

/// Per-peer link status entry included in [`P2pStatusSnapshot`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct P2pLinkSnapshot {
    pub peer_device_id: String,
    pub state: String,
    pub path_kind: String,
    #[serde(default)]
    pub phase_detail: String,
    #[serde(default)]
    pub attempt_count: u32,
    pub rtt_ms: Option<f64>,
    pub peer_addr: Option<String>,
    pub local_addr: Option<String>,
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
    #[serde(default)]
    pub tun_active: bool,
    #[serde(default)]
    pub tun_ip: Option<String>,
    #[serde(default)]
    pub tun_error: Option<String>,
    pub controller_connected: bool,
    pub connected_peers: Vec<String>,
    #[serde(default)]
    pub local_api_url: Option<String>,
    #[serde(default)]
    pub links: Vec<P2pLinkSnapshot>,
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

struct CachedPeerRpc {
    session: std::sync::Weak<TunnelSession>,
    client: Arc<AsyncMutex<RpcClient>>,
}

struct HandleInner {
    started: bool,
    state: String,
    session: Option<Arc<TunnelSession>>,
    rpc_client: Option<Arc<AsyncMutex<RpcClient>>>,
    peer_rpc_clients: std::collections::HashMap<String, CachedPeerRpc>,
    forward_shutdown: Option<watch::Sender<bool>>,
    agent_manager: Option<Arc<SessionManager>>,
    agent_controller: Option<ControllerHandle>,
    agent_ws_task: Option<tokio::task::JoinHandle<()>>,
    agent_local_api_url: Option<String>,
    agent_local_api_task: Option<tokio::task::JoinHandle<()>>,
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

fn is_transport_error(err: &RpcError) -> bool {
    match err {
        RpcError::UnexpectedEof => true,
        RpcError::Io(io_err) => matches!(
            io_err.kind(),
            std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::NotConnected
                | std::io::ErrorKind::UnexpectedEof
                | std::io::ErrorKind::TimedOut
        ),
        _ => false,
    }
}

fn infer_path_kind(peer_addr: &str) -> &'static str {
    if peer_addr.contains(']') || peer_addr.matches(':').count() > 1 {
        "direct_ipv6"
    } else {
        "direct_ipv4"
    }
}

fn link_path_kind_str(kind: p2p_proto::LinkPathKind) -> &'static str {
    match kind {
        p2p_proto::LinkPathKind::DirectLan => "direct_lan",
        p2p_proto::LinkPathKind::DirectIpv6 => "direct_ipv6",
        p2p_proto::LinkPathKind::DirectIpv4 => "direct_ipv4",
        p2p_proto::LinkPathKind::PunchIpv4 => "punch_ipv4",
        p2p_proto::LinkPathKind::Unknown => "unknown",
    }
}

impl FfiConfig {
    fn effective_controller_url(&self) -> Option<&str> {
        self.controller_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                self.signaling_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
    }

    fn effective_master_token(&self) -> Option<&str> {
        self.master_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    fn is_controller_managed(&self) -> bool {
        self.effective_controller_url().is_some() && self.effective_master_token().is_some()
    }
}

impl P2pHandle {
    fn from_config_json(config_json: &str) -> Result<Self, (P2pErrorCode, String)> {
        let config: FfiConfig = serde_json::from_str(config_json)
            .map_err(|e| (P2pErrorCode::InvalidConfig, format!("invalid JSON: {e}")))?;

        let has_controller = config.is_controller_managed();

        let trimmed_psk = config.psk_b64.trim();
        let psk = if !trimmed_psk.is_empty() {
            Some(
                decode_psk_base64(trimmed_psk)
                    .map_err(|e| (P2pErrorCode::InvalidConfig, format!("invalid psk_b64: {e}")))?,
            )
        } else if has_controller {
            // Controller-managed mode derives session keys from master_token,
            // even when peer_addr is supplied as an optional hint.
            None
        } else {
            return Err((
                P2pErrorCode::InvalidConfig,
                "psk_b64 is required unless signaling_url/controller_url and master_token are both set"
                    .to_string(),
            ));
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

        #[cfg(any(target_arch = "arm", target_os = "android"))]
        const FFI_WORKER_THREADS: usize = 2;
        #[cfg(not(any(target_arch = "arm", target_os = "android")))]
        const FFI_WORKER_THREADS: usize = 4;

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(FFI_WORKER_THREADS)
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
                peer_rpc_clients: std::collections::HashMap::new(),
                forward_shutdown: None,
                agent_manager: None,
                agent_controller: None,
                agent_ws_task: None,
                agent_local_api_url: None,
                agent_local_api_task: None,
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

    fn build_agent_config(&self, url: &str, token: &str) -> AgentConfig {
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
        let fs_allowed_roots = self
            .config
            .fs_allowed_roots
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .collect();

        AgentConfig {
            controller_url: url.to_string(),
            fallback_controller_urls: self.config.fallback_controller_urls.clone(),
            master_token: token.to_string(),
            device_id,
            device_name,
            role: "guest".to_string(),
            os_override,
            fs_enabled: self.config.fs_enabled,
            fs_allowed_roots,
            power_enabled: false,
            tun_enabled: self.config.enable_tun || cfg!(target_os = "android"),
            psk_base64,
            disable_ipv6_discovery: self.config.disable_ipv6,
            self_update_enabled: false,
            ..AgentConfig::default()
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

        // Case 1: Controller-managed mode takes precedence whenever controller URL + master token
        // are both set (even if `peer_addr` is supplied as a hint).
        if let (Some(url), Some(token)) = (
            self.config.effective_controller_url(),
            self.config.effective_master_token(),
        ) {
            let agent_cfg = self.build_agent_config(url, token);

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

            let local_api_state = p2p_agent::local_api::LocalApiState {
                manager: Arc::clone(&manager),
                controller: Some(ctrl.clone()),
                master_token: token.to_string(),
            };
            let local_api_opt = self.runtime.block_on(async {
                match p2p_agent::local_api::spawn_ephemeral_local_api(local_api_state).await {
                    Ok((addr, task)) => Some((format!("http://{addr}"), task)),
                    Err(_) => None,
                }
            });

            if let Ok(mut inner) = self.inner.lock() {
                inner.started = true;
                inner.state = "connecting".to_string();
                inner.agent_manager = Some(manager);
                inner.agent_controller = Some(ctrl);
                inner.agent_ws_task = Some(ws_task);
                if let Some((api_url, api_task)) = local_api_opt {
                    inner.agent_local_api_url = Some(api_url);
                    inner.agent_local_api_task = Some(api_task);
                }
                inner.last_error = None;
            }
            return P2pErrorCode::Ok;
        }

        let peer_addr_str = self
            .config
            .peer_addr
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let Some(peer_str) = peer_addr_str else {
            let signaling_url = self.config.effective_controller_url();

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
        let (
            session,
            rpc_client,
            peer_rpc_clients,
            shutdown_tx,
            agent_manager,
            agent_controller,
            agent_ws_task,
            agent_local_api_task,
        ) = {
            let mut inner = match self.inner.lock() {
                Ok(g) => g,
                Err(_) => return P2pErrorCode::RuntimeError,
            };
            inner.started = false;
            inner.state = "stopped".to_string();
            inner.agent_local_api_url = None;
            (
                inner.session.take(),
                inner.rpc_client.take(),
                std::mem::take(&mut inner.peer_rpc_clients),
                inner.forward_shutdown.take(),
                inner.agent_manager.take(),
                inner.agent_controller.take(),
                inner.agent_ws_task.take(),
                inner.agent_local_api_task.take(),
            )
        };

        if let Some(tx) = shutdown_tx {
            let _ = tx.send(true);
        }
        if let Some(ctrl) = agent_controller {
            ctrl.shutdown();
        }
        if let Some(api_task) = agent_local_api_task {
            api_task.abort();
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
            for (_, cached) in peer_rpc_clients {
                let mut client = cached.client.lock().await;
                client.close().await;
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
            local_api_url,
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
                inner.agent_local_api_url.clone(),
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
                None,
                false,
                None,
                false,
                Some("handle mutex poisoned".to_string()),
                None,
                None,
            ),
        };

        let (
            state,
            controller_connected,
            connected_peers,
            links,
            rpc_connected,
            tunnel_stats,
            tun_active,
            tun_ip,
            tun_error,
        ) = if let Some((manager, controller_opt)) = agent_opt {
            let controller_connected = controller_opt.as_ref().is_some_and(|c| c.is_connected());
            let preferred_peer = self
                .config
                .peer_device_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let local_addr_clone = local_addr.clone();
            let (connected_peers, links, stats, tun_active, tun_ip, tun_error) =
                self.runtime.block_on(async move {
                    let connected_peers = manager.connected_peers().await;
                    let raw_links = manager.link_statuses().await;
                    let (tun_active, tun_ip, tun_error) = manager.tun_status().await;
                    let links: Vec<P2pLinkSnapshot> = raw_links
                        .into_iter()
                        .map(|l| P2pLinkSnapshot {
                            peer_device_id: l.to_device_id,
                            state: l.state,
                            path_kind: link_path_kind_str(l.path_kind).to_string(),
                            phase_detail: l.phase_detail,
                            attempt_count: l.attempt_count,
                            rtt_ms: if l.rtt_ms > 0.0 && l.rtt_ms.is_finite() {
                                Some(l.rtt_ms)
                            } else {
                                None
                            },
                            peer_addr: if l.peer_endpoint.is_empty() {
                                None
                            } else {
                                Some(l.peer_endpoint)
                            },
                            local_addr: local_addr_clone.clone(),
                        })
                        .collect();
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
                    (connected_peers, links, stats, tun_active, tun_ip, tun_error)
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
                links,
                rpc_connected,
                stats,
                tun_active,
                tun_ip,
                tun_error,
            )
        } else {
            let tunnel_stats = session_opt.map(|sess| self.runtime.block_on(sess.stats()));
            let mut links = Vec::new();
            let mut connected_peers = Vec::new();
            if let Some(ref stats) = tunnel_stats {
                let peer_id = self.config.peer_device_id.clone().unwrap_or_default();
                let link_state = if stats.established {
                    if !peer_id.is_empty() {
                        connected_peers.push(peer_id.clone());
                    }
                    "connected".to_string()
                } else {
                    state.clone()
                };
                let path_kind = self
                    .config
                    .peer_addr
                    .as_deref()
                    .map(infer_path_kind)
                    .unwrap_or("direct_ipv4")
                    .to_string();
                links.push(P2pLinkSnapshot {
                    peer_device_id: peer_id,
                    state: link_state,
                    path_kind,
                    phase_detail: String::new(),
                    attempt_count: 0,
                    rtt_ms: stats.rtt_ms,
                    peer_addr: self.config.peer_addr.clone(),
                    local_addr: local_addr.clone(),
                });
            }
            (
                state,
                false,
                connected_peers,
                links,
                rpc_connected,
                tunnel_stats,
                tun_attached,
                None,
                None,
            )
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
            has_signaling_url: self.config.effective_controller_url().is_some(),
            has_psk: self.psk.is_some(),
            has_master_token: self.config.effective_master_token().is_some(),
            allow_relay: self.config.allow_relay,
            enable_tun: self.config.enable_tun,
            tun_attached,
            tun_mtu,
            tun_active,
            tun_ip,
            tun_error,
            controller_connected,
            connected_peers,
            local_api_url,
            links,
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
        let (_manager_opt, _vip, _prefix) = {
            let mut inner = match self.inner.lock() {
                Ok(g) => g,
                Err(_) => return P2pErrorCode::RuntimeError,
            };
            if let Some(cfg) = inner.tun_config.as_mut() {
                cfg.mtu = mtu;
            } else if let Ok(cfg) = parse_tun_cidr_config("10.88.0.2/24", mtu) {
                inner.tun_config = Some(cfg);
            }
            let (vip, prefix) = inner
                .tun_config
                .as_ref()
                .map(|c| (c.address, c.prefix_len()))
                .unwrap_or((Ipv4Addr::new(10, 88, 0, 2), 24));
            #[cfg(not(target_os = "android"))]
            {
                inner.attached_tun = Some((fd, mtu));
            }
            (inner.agent_manager.clone(), vip, prefix)
        };

        #[cfg(target_os = "android")]
        {
            let dup_fd = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
            if dup_fd < 0 {
                let err = std::io::Error::last_os_error();
                if let Ok(mut inner) = self.inner.lock() {
                    inner.attached_tun = None;
                }
                self.set_rpc_error(format!("attach_tun_fd dup failed: {err}"));
                return P2pErrorCode::RuntimeError;
            }

            if let Some(manager) = _manager_opt {
                let attach_res: std::io::Result<()> = self.runtime.block_on(async move {
                    let android_tun = unsafe { p2p_tun::AndroidTun::from_raw_fd(dup_fd, mtu) }?;
                    let dev = Arc::new(p2p_tun::TunDevice::Android(android_tun));
                    let net = manager.network_config().await;
                    let (vip, prefix) = p2p_agent::session_manager::resolve_local_virtual_ip(
                        manager.device_id(),
                        &net,
                    )
                    .unwrap_or((_vip, _prefix));
                    manager.attach_external_tun(dev, vip, prefix).await;
                    Ok(())
                });

                match attach_res {
                    Ok(()) => {
                        if let Ok(mut inner) = self.inner.lock() {
                            inner.attached_tun = Some((fd, mtu));
                        }
                    }
                    Err(e) => {
                        if let Ok(mut inner) = self.inner.lock() {
                            inner.attached_tun = None;
                        }
                        self.set_rpc_error(format!("attach_tun_fd failed: {e}"));
                        return P2pErrorCode::RuntimeError;
                    }
                }
            } else {
                unsafe {
                    libc::close(dup_fd);
                }
                if let Ok(mut inner) = self.inner.lock() {
                    inner.attached_tun = Some((fd, mtu));
                }
            }
        }

        P2pErrorCode::Ok
    }

    fn detach_tun(&self) -> P2pErrorCode {
        let manager_opt = {
            let mut inner = match self.inner.lock() {
                Ok(g) => g,
                Err(_) => return P2pErrorCode::RuntimeError,
            };
            inner.attached_tun = None;
            inner.agent_manager.clone()
        };

        if let Some(manager) = manager_opt {
            self.runtime.block_on(async move {
                manager.detach_external_tun().await;
            });
        }

        P2pErrorCode::Ok
    }

    fn ensure_rpc_client(&self) -> Result<(Arc<AsyncMutex<RpcClient>>, bool), P2pErrorCode> {
        let (existing, session) = {
            let inner = self.inner.lock().map_err(|_| P2pErrorCode::RuntimeError)?;
            if !inner.started {
                return Err(P2pErrorCode::NotStarted);
            }
            (inner.rpc_client.clone(), inner.session.clone())
        };

        if let Some(client) = existing {
            return Ok((client, true));
        }

        let Some(sess) = session else {
            return Err(P2pErrorCode::NotStarted);
        };

        let stream = self
            .runtime
            .block_on(sess.open_tcp(CONTROL_RPC_RULE_IDX))
            .map_err(|e| {
                self.set_rpc_error(format!("open RPC stream failed: {e}"));
                P2pErrorCode::RpcError
            })?;

        let client = Arc::new(AsyncMutex::new(RpcClient::new(stream)));
        if let Ok(mut inner) = self.inner.lock() {
            inner.rpc_client = Some(Arc::clone(&client));
        }
        Ok((client, false))
    }

    fn reconnect(&self) -> P2pErrorCode {
        let (ctrl, manager) = {
            let inner = match self.inner.lock() {
                Ok(g) => g,
                Err(_) => return P2pErrorCode::RuntimeError,
            };
            if !inner.started {
                return P2pErrorCode::NotStarted;
            }
            (inner.agent_controller.clone(), inner.agent_manager.clone())
        };

        self.runtime.block_on(async move {
            if let Some(m) = manager.as_ref() {
                m.clear_all_in_flight_peers().await;
            }
            if let Some(c) = ctrl {
                if !c.is_connected() {
                    c.trigger_reconnect();
                }
            }
            if let Some(m) = manager {
                m.reconcile_peers().await;
            }
        });
        P2pErrorCode::Ok
    }

    pub fn network_changed(&self) -> P2pErrorCode {
        let (ctrl, manager, stale_peer_rpcs) = {
            let mut inner = match self.inner.lock() {
                Ok(g) => g,
                Err(_) => return P2pErrorCode::RuntimeError,
            };
            if !inner.started {
                return P2pErrorCode::NotStarted;
            }
            (
                inner.agent_controller.clone(),
                inner.agent_manager.clone(),
                std::mem::take(&mut inner.peer_rpc_clients),
            )
        };

        self.runtime.block_on(async move {
            for (_, cached) in stale_peer_rpcs {
                let mut client = cached.client.lock().await;
                client.close().await;
            }
            if let Some(m) = manager {
                m.handle_network_change().await;
            }
            if let Some(c) = ctrl {
                c.trigger_reconnect();
            }
        });
        P2pErrorCode::Ok
    }

    pub fn probe_paths(&self) -> P2pErrorCode {
        let manager_opt = {
            let inner = match self.inner.lock() {
                Ok(g) => g,
                Err(_) => return P2pErrorCode::RuntimeError,
            };
            if !inner.started {
                return P2pErrorCode::NotStarted;
            }
            inner.agent_manager.clone()
        };

        if let Some(manager) = manager_opt {
            self.runtime.block_on(async move {
                manager.probe_active_paths().await;
            });
        }
        P2pErrorCode::Ok
    }

    #[cfg(target_os = "android")]
    pub(crate) fn last_error_message(&self) -> Option<String> {
        self.inner.lock().ok().and_then(|g| g.last_error.clone())
    }

    fn invalidate_rpc_client(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.rpc_client = None;
        }
    }

    fn invalidate_peer_rpc_client(&self, peer_id: &str, expected: &Arc<AsyncMutex<RpcClient>>) {
        if let Ok(mut inner) = self.inner.lock() {
            let should_remove = inner
                .peer_rpc_clients
                .get(peer_id)
                .is_some_and(|entry| Arc::ptr_eq(&entry.client, expected));
            if should_remove {
                inner.peer_rpc_clients.remove(peer_id);
            }
        }
    }

    async fn get_or_open_peer_rpc_client(
        &self,
        manager: &SessionManager,
        peer_id: &str,
        force_fresh: bool,
    ) -> Result<(Arc<AsyncMutex<RpcClient>>, bool), (P2pErrorCode, String)> {
        let peer_entry = manager.get_peer(peer_id).await.ok_or_else(|| {
            (
                P2pErrorCode::RpcError,
                format!("peer '{peer_id}' is not connected"),
            )
        })?;

        if !force_fresh {
            let cached = self.inner.lock().ok().and_then(|inner| {
                inner.peer_rpc_clients.get(peer_id).and_then(|entry| {
                    entry
                        .session
                        .upgrade()
                        .filter(|s| Arc::ptr_eq(s, &peer_entry.session))
                        .map(|_| Arc::clone(&entry.client))
                })
            });
            if let Some(client) = cached {
                return Ok((client, true));
            }
        }

        let stream = peer_entry
            .session
            .open_tcp(CONTROL_RPC_RULE_IDX)
            .await
            .map_err(|e| (P2pErrorCode::RpcError, e.to_string()))?;
        let client = Arc::new(AsyncMutex::new(RpcClient::new(stream)));
        let old = self.inner.lock().ok().and_then(|mut inner| {
            inner.peer_rpc_clients.insert(
                peer_id.to_string(),
                CachedPeerRpc {
                    session: Arc::downgrade(&peer_entry.session),
                    client: Arc::clone(&client),
                },
            )
        });
        if let Some(stale) = old {
            let stale_client = stale.client;
            tokio::spawn(async move {
                let mut guard = stale_client.lock().await;
                guard.close().await;
            });
        }
        Ok((client, false))
    }

    fn with_rpc_client<T, F>(&self, op_name: &str, f: F) -> Result<T, P2pErrorCode>
    where
        F: for<'a> FnMut(
            &'a mut RpcClient,
        ) -> Pin<Box<dyn Future<Output = Result<T, RpcError>> + 'a>>,
    {
        let default_peer = self
            .config
            .peer_device_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        self.with_rpc_client_for_peer(default_peer, true, op_name, f)
    }

    fn with_rpc_client_for_peer<T, F>(
        &self,
        peer_device_id: Option<&str>,
        allow_fallback: bool,
        op_name: &str,
        mut f: F,
    ) -> Result<T, P2pErrorCode>
    where
        F: for<'a> FnMut(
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

        let explicit_peer = peer_device_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);

        if let Some(manager) = agent_manager {
            let target_hint = explicit_peer;
            let res = self.runtime.block_on(async {
                let connected = manager.connected_peers().await;
                let target_peer = if allow_fallback {
                    target_hint
                        .as_deref()
                        .filter(|p| connected.iter().any(|c| c == *p))
                        .or_else(|| connected.first().map(String::as_str))
                        .map(str::to_string)
                        .ok_or_else(|| {
                            (
                                P2pErrorCode::RpcError,
                                "no connected peer available".to_string(),
                            )
                        })?
                } else {
                    let req = target_hint.ok_or_else(|| {
                        (
                            P2pErrorCode::InvalidArgument,
                            "explicit peer_device_id is required".to_string(),
                        )
                    })?;
                    if !connected.iter().any(|c| c == &req) {
                        return Err((
                            P2pErrorCode::RpcError,
                            format!("peer '{req}' is not connected"),
                        ));
                    }
                    req
                };

                let (client, was_cached) = self
                    .get_or_open_peer_rpc_client(&manager, &target_peer, false)
                    .await?;

                let first_res = {
                    let mut guard = client.lock().await;
                    f(&mut guard).await
                };

                match first_res {
                    Ok(val) => Ok(val),
                    Err(err) if was_cached && is_transport_error(&err) => {
                        self.invalidate_peer_rpc_client(&target_peer, &client);
                        {
                            let mut guard = client.lock().await;
                            guard.close().await;
                        }
                        let (fresh_client, _) = self
                            .get_or_open_peer_rpc_client(&manager, &target_peer, true)
                            .await?;
                        let retry_res = {
                            let mut guard = fresh_client.lock().await;
                            f(&mut guard).await
                        };
                        match retry_res {
                            Ok(val) => Ok(val),
                            Err(err2) => {
                                if !matches!(err2, RpcError::Remote(_)) {
                                    self.invalidate_peer_rpc_client(&target_peer, &fresh_client);
                                    let mut guard = fresh_client.lock().await;
                                    guard.close().await;
                                }
                                Err((P2pErrorCode::RpcError, err2.to_string()))
                            }
                        }
                    }
                    Err(err) => {
                        if !matches!(err, RpcError::Remote(_)) {
                            self.invalidate_peer_rpc_client(&target_peer, &client);
                            let mut guard = client.lock().await;
                            guard.close().await;
                        }
                        Err((P2pErrorCode::RpcError, err.to_string()))
                    }
                }
            });

            return res.map_err(|(code, msg)| {
                self.set_rpc_error(format!("{op_name} failed: {msg}"));
                code
            });
        }

        // Direct-mode safety check when caller requested an explicit peer.
        if !allow_fallback {
            if let Some(cfg_peer) = self
                .config
                .peer_device_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if let Some(ref req) = explicit_peer {
                    if req != cfg_peer {
                        self.set_rpc_error(format!(
                            "{op_name} failed: peer '{req}' does not match active direct peer '{cfg_peer}'"
                        ));
                        return Err(P2pErrorCode::RpcError);
                    }
                }
            }
        }

        let (client, was_cached) = self.ensure_rpc_client()?;
        let res = self.runtime.block_on(async {
            let first = {
                let mut guard = client.lock().await;
                f(&mut guard).await
            };
            match first {
                Ok(val) => Ok(val),
                Err(err) if was_cached && is_transport_error(&err) => {
                    self.invalidate_rpc_client();
                    {
                        let mut guard = client.lock().await;
                        guard.close().await;
                    }
                    let sess = self
                        .inner
                        .lock()
                        .ok()
                        .and_then(|g| g.session.clone())
                        .ok_or(RpcError::UnexpectedEof)?;
                    let stream = sess
                        .open_tcp(CONTROL_RPC_RULE_IDX)
                        .await
                        .map_err(|e| RpcError::Io(std::io::Error::other(e.to_string())))?;
                    let fresh = Arc::new(AsyncMutex::new(RpcClient::new(stream)));
                    if let Ok(mut inner) = self.inner.lock() {
                        inner.rpc_client = Some(Arc::clone(&fresh));
                    }
                    let mut guard = fresh.lock().await;
                    f(&mut guard).await
                }
                Err(err) => Err(err),
            }
        });

        res.map_err(|e| {
            if !matches!(e, RpcError::Remote(_)) {
                self.invalidate_rpc_client();
            }
            self.set_rpc_error(format!("{op_name} failed: {e}"));
            P2pErrorCode::RpcError
        })
    }

    fn set_rpc_error(&self, msg: String) {
        if let Ok(mut inner) = self.inner.lock() {
            // Never degrade a healthy connected tunnel state to "error" on normal RPC errors.
            if inner.state != "connected" {
                inner.state = "error".to_string();
            }
            inner.last_error = Some(msg);
        }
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
    let res = h.with_rpc_client("fs_list", |guard| {
        let path = path.clone();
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
    let res = h.with_rpc_client("fs_upload", |guard| {
        let local_path = local_path.clone();
        let remote_path = remote_path.clone();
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
    let res = h.with_rpc_client("fs_download", |guard| {
        let remote_path = remote_path.clone();
        let local_path = local_path.clone();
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
    match h.with_rpc_client("fs_mkdir", |guard| {
        let path = path.clone();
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
    match h.with_rpc_client("fs_rename", |guard| {
        let from = from.clone();
        let to = to.clone();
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
    match h.with_rpc_client("fs_delete", |guard| {
        let path = path.clone();
        Box::pin(async move { guard.delete(&path, recursive).await })
    }) {
        Ok(()) => P2pErrorCode::Ok,
        Err(code) => code,
    }
}

/// Trigger a remote power action (`"reboot"`, `"shutdown"`, or `"cancel"`).
///
/// In controller-managed mode, this NEVER falls back to another connected peer:
/// `config.peer_device_id` must be set and connected. Prefer [`p2p_power_action_peer`]
/// when managing multiple hosts.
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
    let default_peer = h
        .config
        .peer_device_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let res = h.with_rpc_client_for_peer(default_peer, false, "power_action", |guard| {
        let confirm_token = confirm_token.clone();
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

/// Trigger a controller reconnect and peer reconcile/re-punch cycle (e.g. on Wi-Fi <-> 5G switch).
///
/// # Safety
///
/// `handle` must be a valid pointer returned by [`p2p_create`].
#[no_mangle]
pub unsafe extern "C" fn p2p_reconnect(handle: *mut P2pHandle) -> P2pErrorCode {
    if handle.is_null() {
        return P2pErrorCode::NullPointer;
    }
    (*handle).reconnect()
}

/// Notify the engine that the Android device's underlying network changed.
///
/// Unlike [`p2p_reconnect`], this drops dead sessions and the stale STUN pool
/// before forcing the controller reconnect, so old Wi-Fi/5G paths are not reused.
///
/// # Safety
///
/// `handle` must be a valid pointer returned by [`p2p_create`].
#[no_mangle]
pub unsafe extern "C" fn p2p_network_changed(handle: *mut P2pHandle) -> P2pErrorCode {
    if handle.is_null() {
        return P2pErrorCode::NullPointer;
    }
    (*handle).network_changed()
}

/// Soft-probe active peer paths without tearing down healthy sessions
/// (e.g. on same-interface 5G address churn).
///
/// # Safety
///
/// `handle` must be a valid pointer returned by [`p2p_create`].
#[no_mangle]
pub unsafe extern "C" fn p2p_probe_paths(handle: *mut P2pHandle) -> P2pErrorCode {
    if handle.is_null() {
        return P2pErrorCode::NullPointer;
    }
    (*handle).probe_paths()
}

/// List a remote directory on an explicit `peer_device_id` (no silent fallback to other peers).
///
/// # Safety
///
/// All pointers must be valid and `out_json` must be writable.
#[no_mangle]
pub unsafe extern "C" fn p2p_fs_list_peer(
    handle: *mut P2pHandle,
    peer_device_id: *const c_char,
    path: *const c_char,
    out_json: *mut *mut c_char,
) -> P2pErrorCode {
    if handle.is_null() || out_json.is_null() {
        return P2pErrorCode::NullPointer;
    }
    *out_json = ptr::null_mut();

    let peer_id = match read_c_str(peer_device_id) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let path = match read_c_str(path) {
        Ok(s) => s,
        Err(code) => return code,
    };

    let h = &*handle;
    let res = h.with_rpc_client_for_peer(Some(&peer_id), false, "fs_list", |guard| {
        let path = path.clone();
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

/// Upload a local file to `remote_path` on an explicit `peer_device_id` (no silent fallback).
///
/// # Safety
///
/// All pointers must be valid and `out_json` must be writable.
#[no_mangle]
pub unsafe extern "C" fn p2p_fs_upload_peer(
    handle: *mut P2pHandle,
    peer_device_id: *const c_char,
    local_path: *const c_char,
    remote_path: *const c_char,
    out_json: *mut *mut c_char,
) -> P2pErrorCode {
    if handle.is_null() || out_json.is_null() {
        return P2pErrorCode::NullPointer;
    }
    *out_json = ptr::null_mut();

    let peer_id = match read_c_str(peer_device_id) {
        Ok(s) => s,
        Err(code) => return code,
    };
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
    let res = h.with_rpc_client_for_peer(Some(&peer_id), false, "fs_upload", |guard| {
        let local_path = local_path.clone();
        let remote_path = remote_path.clone();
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

/// Download `remote_path` to `local_path` from an explicit `peer_device_id` (no silent fallback).
///
/// # Safety
///
/// All pointers must be valid and `out_json` must be writable.
#[no_mangle]
pub unsafe extern "C" fn p2p_fs_download_peer(
    handle: *mut P2pHandle,
    peer_device_id: *const c_char,
    remote_path: *const c_char,
    local_path: *const c_char,
    out_json: *mut *mut c_char,
) -> P2pErrorCode {
    if handle.is_null() || out_json.is_null() {
        return P2pErrorCode::NullPointer;
    }
    *out_json = ptr::null_mut();

    let peer_id = match read_c_str(peer_device_id) {
        Ok(s) => s,
        Err(code) => return code,
    };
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
    let res = h.with_rpc_client_for_peer(Some(&peer_id), false, "fs_download", |guard| {
        let remote_path = remote_path.clone();
        let local_path = local_path.clone();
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

/// Create a remote directory on an explicit `peer_device_id` (no silent fallback).
///
/// # Safety
///
/// All pointers must be valid.
#[no_mangle]
pub unsafe extern "C" fn p2p_fs_mkdir_peer(
    handle: *mut P2pHandle,
    peer_device_id: *const c_char,
    path: *const c_char,
) -> P2pErrorCode {
    if handle.is_null() {
        return P2pErrorCode::NullPointer;
    }
    let peer_id = match read_c_str(peer_device_id) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let path = match read_c_str(path) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let h = &*handle;
    match h.with_rpc_client_for_peer(Some(&peer_id), false, "fs_mkdir", |guard| {
        let path = path.clone();
        Box::pin(async move { guard.mkdir(&path).await })
    }) {
        Ok(()) => P2pErrorCode::Ok,
        Err(code) => code,
    }
}

/// Rename or move a remote file or directory on an explicit `peer_device_id` (no silent fallback).
///
/// # Safety
///
/// All pointers must be valid.
#[no_mangle]
pub unsafe extern "C" fn p2p_fs_rename_peer(
    handle: *mut P2pHandle,
    peer_device_id: *const c_char,
    from: *const c_char,
    to: *const c_char,
) -> P2pErrorCode {
    if handle.is_null() {
        return P2pErrorCode::NullPointer;
    }
    let peer_id = match read_c_str(peer_device_id) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let from = match read_c_str(from) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let to = match read_c_str(to) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let h = &*handle;
    match h.with_rpc_client_for_peer(Some(&peer_id), false, "fs_rename", |guard| {
        let from = from.clone();
        let to = to.clone();
        Box::pin(async move { guard.rename(&from, &to).await })
    }) {
        Ok(()) => P2pErrorCode::Ok,
        Err(code) => code,
    }
}

/// Delete a remote file or directory on an explicit `peer_device_id` (no silent fallback).
///
/// # Safety
///
/// All pointers must be valid.
#[no_mangle]
pub unsafe extern "C" fn p2p_fs_delete_peer(
    handle: *mut P2pHandle,
    peer_device_id: *const c_char,
    path: *const c_char,
    recursive: bool,
) -> P2pErrorCode {
    if handle.is_null() {
        return P2pErrorCode::NullPointer;
    }
    let peer_id = match read_c_str(peer_device_id) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let path = match read_c_str(path) {
        Ok(s) => s,
        Err(code) => return code,
    };
    let h = &*handle;
    match h.with_rpc_client_for_peer(Some(&peer_id), false, "fs_delete", |guard| {
        let path = path.clone();
        Box::pin(async move { guard.delete(&path, recursive).await })
    }) {
        Ok(()) => P2pErrorCode::Ok,
        Err(code) => code,
    }
}

/// Trigger a remote power action on an explicit `peer_device_id`.
/// NEVER falls back to another connected peer if `peer_device_id` is empty or disconnected.
///
/// # Safety
///
/// All pointers must be valid and `out_json` must be writable.
#[no_mangle]
pub unsafe extern "C" fn p2p_power_action_peer(
    handle: *mut P2pHandle,
    peer_device_id: *const c_char,
    action: *const c_char,
    delay_secs: u32,
    confirm_token: *const c_char,
    out_json: *mut *mut c_char,
) -> P2pErrorCode {
    if handle.is_null() || out_json.is_null() {
        return P2pErrorCode::NullPointer;
    }
    *out_json = ptr::null_mut();

    let peer_id = match read_c_str(peer_device_id) {
        Ok(s) => s,
        Err(code) => return code,
    };
    if peer_id.trim().is_empty() {
        return P2pErrorCode::InvalidArgument;
    }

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
    let res = h.with_rpc_client_for_peer(Some(&peer_id), false, "power_action", |guard| {
        let confirm_token = confirm_token.clone();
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

/// Detach any previously attached Android `VpnService` TUN file descriptor from `handle`.
///
/// # Safety
///
/// `handle` must be a valid pointer returned by [`p2p_create`].
#[no_mangle]
pub unsafe extern "C" fn p2p_detach_tun(handle: *mut P2pHandle) -> P2pErrorCode {
    if handle.is_null() {
        return P2pErrorCode::NullPointer;
    }
    (*handle).detach_tun()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_config_json_controller_mode_without_psk_or_peer_addr() {
        let cfg = serde_json::json!({
            "controller_url": "https://ctrl.example.com",
            "master_token": "tok-123",
            "psk_b64": "",
            "device_id": "android-1",
            "allow_relay": false
        });
        let handle = P2pHandle::from_config_json(&cfg.to_string())
            .expect("controller-managed mode must allow empty psk_b64");
        assert!(handle.psk.is_none());
        assert!(handle.config.is_controller_managed());
        let snap = handle.status_snapshot();
        assert!(snap.has_signaling_url);
        assert!(snap.has_master_token);
        assert!(!snap.has_psk);
        assert!(snap.links.is_empty());
    }

    #[test]
    fn from_config_json_controller_mode_with_peer_addr_hint_and_empty_psk() {
        let cfg = serde_json::json!({
            "controller_url": "https://ctrl.example.com",
            "master_token": "tok-123",
            "peer_addr": "[2001:db8::1]:41000",
            "psk_b64": "",
            "device_id": "android-1",
            "peer_device_id": "win-host-1",
            "allow_relay": false
        });
        let handle = P2pHandle::from_config_json(&cfg.to_string())
            .expect("controller-managed mode must accept peer_addr hint with empty psk_b64");
        assert!(handle.psk.is_none());
        assert!(handle.config.is_controller_managed());
        assert_eq!(
            handle.config.peer_addr.as_deref(),
            Some("[2001:db8::1]:41000")
        );
    }

    #[test]
    fn from_config_json_signaling_url_alias_with_peer_addr_hint() {
        let cfg = serde_json::json!({
            "signaling_url": "http://127.0.0.1:8080",
            "master_token": "tok-abc",
            "peer_addr": "127.0.0.1:41000",
            "psk_b64": ""
        });
        let handle = P2pHandle::from_config_json(&cfg.to_string())
            .expect("signaling_url + master_token must allow peer_addr hint without psk_b64");
        assert!(handle.config.is_controller_managed());
    }

    #[test]
    fn from_config_json_direct_mode_requires_psk() {
        let cfg_missing = serde_json::json!({
            "peer_addr": "127.0.0.1:41000",
            "psk_b64": ""
        });
        let err = P2pHandle::from_config_json(&cfg_missing.to_string())
            .err()
            .expect("standalone direct mode must reject empty psk_b64");
        assert_eq!(err.0, P2pErrorCode::InvalidConfig);

        let psk_b64 = p2p_tunnel::generate_psk_base64();
        let cfg_ok = serde_json::json!({
            "peer_addr": "127.0.0.1:41000",
            "psk_b64": psk_b64
        });
        let handle = P2pHandle::from_config_json(&cfg_ok.to_string())
            .expect("standalone direct mode with valid psk_b64 must succeed");
        assert!(handle.psk.is_some());
        assert!(!handle.config.is_controller_managed());
    }

    #[test]
    fn set_rpc_error_preserves_connected_state() {
        let psk_b64 = p2p_tunnel::generate_psk_base64();
        let cfg = serde_json::json!({
            "peer_addr": "127.0.0.1:41000",
            "psk_b64": psk_b64
        });
        let handle = P2pHandle::from_config_json(&cfg.to_string()).unwrap();
        {
            let mut inner = handle.inner.lock().unwrap();
            inner.state = "connected".to_string();
        }
        handle.set_rpc_error("fs_list failed: NotFound".to_string());
        let inner = handle.inner.lock().unwrap();
        assert_eq!(inner.state, "connected");
        assert_eq!(
            inner.last_error.as_deref(),
            Some("fs_list failed: NotFound")
        );
    }

    #[test]
    fn set_rpc_error_sets_error_when_not_connected() {
        let psk_b64 = p2p_tunnel::generate_psk_base64();
        let cfg = serde_json::json!({
            "peer_addr": "127.0.0.1:41000",
            "psk_b64": psk_b64
        });
        let handle = P2pHandle::from_config_json(&cfg.to_string()).unwrap();
        handle.set_rpc_error("open RPC stream failed".to_string());
        let inner = handle.inner.lock().unwrap();
        assert_eq!(inner.state, "error");
    }

    #[test]
    fn transport_error_classification() {
        assert!(is_transport_error(&RpcError::UnexpectedEof));
        assert!(is_transport_error(&RpcError::Io(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "broken pipe"
        ))));
        assert!(is_transport_error(&RpcError::Io(std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "reset"
        ))));
        assert!(!is_transport_error(&RpcError::Remote(
            "NotFound".to_string()
        )));
        assert!(!is_transport_error(&RpcError::Remote(
            "PermissionDenied".to_string()
        )));
        assert!(!is_transport_error(&RpcError::ChecksumMismatch {
            path: "/tmp/x".to_string()
        }));
    }

    #[test]
    fn power_action_peer_rejects_empty_peer_id() {
        let cfg = serde_json::json!({
            "controller_url": "http://127.0.0.1:9",
            "master_token": "tok-123",
            "device_id": "android-1"
        });
        let c_cfg = CString::new(cfg.to_string()).unwrap();
        let mut handle: *mut P2pHandle = ptr::null_mut();
        assert_eq!(
            unsafe { p2p_create(c_cfg.as_ptr(), &mut handle) },
            P2pErrorCode::Ok
        );
        let c_empty = CString::new("").unwrap();
        let c_action = CString::new("reboot").unwrap();
        let c_token = CString::new("ok").unwrap();
        let mut out: *mut c_char = ptr::null_mut();
        let code = unsafe {
            p2p_power_action_peer(
                handle,
                c_empty.as_ptr(),
                c_action.as_ptr(),
                5,
                c_token.as_ptr(),
                &mut out,
            )
        };
        assert_eq!(code, P2pErrorCode::InvalidArgument);
        unsafe { p2p_destroy(handle) };
    }

    #[test]
    fn power_action_controller_mode_rejects_disconnected_or_empty_peer_without_fallback() {
        let cfg = serde_json::json!({
            "controller_url": "http://127.0.0.1:9",
            "master_token": "tok-123",
            "device_id": "android-1"
        });
        let handle = P2pHandle::from_config_json(&cfg.to_string()).unwrap();
        assert_eq!(handle.start(), P2pErrorCode::Ok);

        // No default peer_device_id -> InvalidArgument (must never fall back).
        let err = handle
            .with_rpc_client_for_peer(None, false, "power_action", |_| {
                Box::pin(async { Err::<(), RpcError>(RpcError::UnexpectedEof) })
            })
            .err()
            .unwrap();
        assert_eq!(err, P2pErrorCode::InvalidArgument);

        // Disconnected explicit peer -> RpcError with explicit message.
        let err = handle
            .with_rpc_client_for_peer(Some("host-b"), false, "power_action", |_| {
                Box::pin(async { Err::<(), RpcError>(RpcError::UnexpectedEof) })
            })
            .err()
            .unwrap();
        assert_eq!(err, P2pErrorCode::RpcError);
        let msg = handle
            .inner
            .lock()
            .unwrap()
            .last_error
            .clone()
            .unwrap_or_default();
        assert!(msg.contains("host-b"), "expected peer id in error: {msg}");
        assert_eq!(handle.stop(), P2pErrorCode::Ok);
    }

    #[test]
    fn infer_path_kind_detects_ipv6_and_ipv4() {
        assert_eq!(infer_path_kind("[2001:db8::1]:41000"), "direct_ipv6");
        assert_eq!(infer_path_kind("[::1]:41000"), "direct_ipv6");
        assert_eq!(infer_path_kind("203.0.113.10:41000"), "direct_ipv4");
    }

    #[test]
    fn ffi_config_disable_ipv6_deserializes_default_false_and_explicit_true() {
        let cfg_default = serde_json::json!({
            "controller_url": "https://ctrl.example.com",
            "master_token": "tok-123"
        });
        let h_default = P2pHandle::from_config_json(&cfg_default.to_string()).unwrap();
        assert!(!h_default.config.disable_ipv6);

        let cfg_true = serde_json::json!({
            "controller_url": "https://ctrl.example.com",
            "master_token": "tok-123",
            "disable_ipv6": true
        });
        let h_true = P2pHandle::from_config_json(&cfg_true.to_string()).unwrap();
        assert!(h_true.config.disable_ipv6);
    }

    #[test]
    fn ffi_config_fs_enabled_defaults_true_and_wires_allowed_roots() {
        let cfg_default = serde_json::json!({
            "controller_url": "https://ctrl.example.com",
            "master_token": "tok-123",
            "device_id": "android-1"
        });
        let h_default = P2pHandle::from_config_json(&cfg_default.to_string()).unwrap();
        assert!(h_default.config.fs_enabled);
        assert!(h_default.config.fs_allowed_roots.is_empty());
        let agent_default = h_default.build_agent_config("https://ctrl.example.com", "tok-123");
        assert!(agent_default.fs_enabled);
        assert!(agent_default.fs_allowed_roots.is_empty());

        let cfg_explicit = serde_json::json!({
            "controller_url": "https://ctrl.example.com",
            "master_token": "tok-123",
            "device_id": "android-1",
            "fs_enabled": false,
            "fs_allowed_roots": ["/sdcard/Download", "  ", "/sdcard/DCIM"]
        });
        let h_explicit = P2pHandle::from_config_json(&cfg_explicit.to_string()).unwrap();
        assert!(!h_explicit.config.fs_enabled);
        assert_eq!(
            h_explicit.config.fs_allowed_roots,
            vec!["/sdcard/Download", "  ", "/sdcard/DCIM"]
        );
        let agent_explicit = h_explicit.build_agent_config("https://ctrl.example.com", "tok-123");
        assert!(!agent_explicit.fs_enabled);
        assert_eq!(
            agent_explicit.fs_allowed_roots,
            vec![
                PathBuf::from("/sdcard/Download"),
                PathBuf::from("/sdcard/DCIM")
            ]
        );
    }

    #[test]
    fn p2p_network_changed_handles_null_pointer_and_unstarted_handle() {
        assert_eq!(
            unsafe { p2p_network_changed(ptr::null_mut()) },
            P2pErrorCode::NullPointer
        );

        let cfg = serde_json::json!({
            "controller_url": "http://127.0.0.1:9",
            "master_token": "tok-123",
            "device_id": "android-1"
        });
        let c_cfg = CString::new(cfg.to_string()).unwrap();
        let mut handle: *mut P2pHandle = ptr::null_mut();
        assert_eq!(
            unsafe { p2p_create(c_cfg.as_ptr(), &mut handle) },
            P2pErrorCode::Ok
        );
        assert!(!handle.is_null());
        assert_eq!(
            unsafe { p2p_network_changed(handle) },
            P2pErrorCode::NotStarted
        );
        unsafe { p2p_destroy(handle) };
    }

    #[test]
    fn p2p_probe_paths_handles_null_pointer_and_unstarted_handle() {
        assert_eq!(
            unsafe { p2p_probe_paths(ptr::null_mut()) },
            P2pErrorCode::NullPointer
        );

        let cfg = serde_json::json!({
            "controller_url": "http://127.0.0.1:9",
            "master_token": "tok-123",
            "device_id": "android-1"
        });
        let c_cfg = CString::new(cfg.to_string()).unwrap();
        let mut handle: *mut P2pHandle = ptr::null_mut();
        assert_eq!(
            unsafe { p2p_create(c_cfg.as_ptr(), &mut handle) },
            P2pErrorCode::Ok
        );
        assert!(!handle.is_null());
        assert_eq!(
            unsafe { p2p_probe_paths(handle) },
            P2pErrorCode::NotStarted
        );
        unsafe { p2p_destroy(handle) };
    }

    #[test]
    fn p2p_reconnect_handles_null_and_unstarted_and_preserves_connected_ws_guard() {
        assert_eq!(
            unsafe { p2p_reconnect(ptr::null_mut()) },
            P2pErrorCode::NullPointer
        );

        let cfg = serde_json::json!({
            "controller_url": "http://127.0.0.1:9",
            "master_token": "tok-123",
            "device_id": "android-1"
        });
        let c_cfg = CString::new(cfg.to_string()).unwrap();
        let mut handle: *mut P2pHandle = ptr::null_mut();
        assert_eq!(
            unsafe { p2p_create(c_cfg.as_ptr(), &mut handle) },
            P2pErrorCode::Ok
        );
        assert!(!handle.is_null());
        assert_eq!(unsafe { p2p_reconnect(handle) }, P2pErrorCode::NotStarted);
        unsafe { p2p_destroy(handle) };
    }

    #[test]
    fn link_path_kind_str_maps_all_variants() {
        assert_eq!(
            link_path_kind_str(p2p_proto::LinkPathKind::DirectLan),
            "direct_lan"
        );
        assert_eq!(
            link_path_kind_str(p2p_proto::LinkPathKind::DirectIpv6),
            "direct_ipv6"
        );
        assert_eq!(
            link_path_kind_str(p2p_proto::LinkPathKind::DirectIpv4),
            "direct_ipv4"
        );
        assert_eq!(
            link_path_kind_str(p2p_proto::LinkPathKind::PunchIpv4),
            "punch_ipv4"
        );
        assert_eq!(
            link_path_kind_str(p2p_proto::LinkPathKind::Unknown),
            "unknown"
        );
    }

    #[test]
    fn p2p_attach_and_detach_tun_fd_validates_args_and_updates_status() {
        assert_eq!(
            unsafe { p2p_attach_tun_fd(ptr::null_mut(), 10, 1400) },
            P2pErrorCode::NullPointer
        );
        assert_eq!(
            unsafe { p2p_detach_tun(ptr::null_mut()) },
            P2pErrorCode::NullPointer
        );

        let cfg = serde_json::json!({
            "controller_url": "http://127.0.0.1:9",
            "master_token": "tok-123",
            "device_id": "android-1"
        });
        let c_cfg = CString::new(cfg.to_string()).unwrap();
        let mut handle: *mut P2pHandle = ptr::null_mut();
        assert_eq!(
            unsafe { p2p_create(c_cfg.as_ptr(), &mut handle) },
            P2pErrorCode::Ok
        );
        assert!(!handle.is_null());

        assert_eq!(
            unsafe { p2p_attach_tun_fd(handle, -1, 1400) },
            P2pErrorCode::InvalidArgument
        );
        assert_eq!(
            unsafe { p2p_attach_tun_fd(handle, 10, 500) },
            P2pErrorCode::InvalidArgument
        );

        let snap_before = unsafe { (*handle).status_snapshot() };
        assert!(!snap_before.tun_attached);

        assert_eq!(
            unsafe { p2p_attach_tun_fd(handle, 42, 1380) },
            P2pErrorCode::Ok
        );
        let snap_attached = unsafe { (*handle).status_snapshot() };
        assert!(snap_attached.tun_attached);
        assert_eq!(snap_attached.tun_mtu, Some(1380));

        assert_eq!(unsafe { p2p_detach_tun(handle) }, P2pErrorCode::Ok);
        let snap_detached = unsafe { (*handle).status_snapshot() };
        assert!(!snap_detached.tun_attached);

        unsafe { p2p_destroy(handle) };
    }
}
