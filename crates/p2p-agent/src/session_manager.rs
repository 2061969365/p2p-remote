//! Multi-session P2P tunnel manager supporting Many-to-One, Mesh, hot-reloadable
//! port mapping, dedicated RPC streams (`CONTROL_RPC_RULE_IDX`), and optional TUN.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use p2p_proto::{
    AgentToController, LinkPathKind, LinkStatus, MappingProto, NetworkConfig, NetworkMode,
    PortMappingRule, TransportPreference, CONTROL_RPC_RULE_IDX, TUN_CHANNEL_ID,
};
use p2p_rpc::{handle_rpc_stream, OsPowerExecutor, PowerExecutor, RpcClient};
use p2p_tunnel::{
    IncomingStreamEvent, TunnelConfig, TunnelError, TunnelSession, TunnelTcpStream,
    TunnelTransport, UdpTransport,
};
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::{mpsc, RwLock};
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

use crate::config::{now_unix, AgentConfig};

/// Errors produced by `SessionManager` operations.
#[derive(Debug, Error)]
pub enum AgentError {
    #[error("configuration error: {0}")]
    Config(String),
    #[error("peer '{0}' is not connected")]
    PeerNotConnected(String),
    #[error("tunnel error: {0}")]
    Tunnel(#[from] TunnelError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("protocol error: {0}")]
    Proto(String),
}

/// Active encrypted session entry keyed by `peer_device_id`.
pub struct PeerSessionEntry {
    pub peer_device_id: String,
    pub session: Arc<TunnelSession>,
    pub path_kind: LinkPathKind,
    pub peer_endpoint: String,
    pub established_at_unix: u64,
    event_task: JoinHandle<()>,
}

impl PeerSessionEntry {
    pub fn abort_tasks(&self) {
        self.event_task.abort();
    }
}

struct ActiveForwarder {
    rule: PortMappingRule,
    rule_idx: u16,
    task: JoinHandle<()>,
}

type GuestUdpClientState = Arc<RwLock<HashMap<u16, (Arc<UdpSocket>, Option<SocketAddr>)>>>;
type HostUdpSockets = Arc<RwLock<HashMap<u16, (String, Arc<UdpSocket>)>>>;

/// Coordinates N concurrent encrypted `TunnelSession`s (Many-to-One and Mesh),
/// hot-reloadable port mappings, RPC stream serving, and optional TUN state.
pub struct SessionManager {
    config: AgentConfig,
    psk: [u8; 32],
    power_executor: Arc<dyn PowerExecutor>,
    sessions: Arc<RwLock<HashMap<String, Arc<PeerSessionEntry>>>>,
    network_config: Arc<RwLock<NetworkConfig>>,
    /// Map from `rule_idx` -> `PortMappingRule` for incoming host-side TCP/UDP streams.
    host_rule_map: Arc<RwLock<HashMap<u16, PortMappingRule>>>,
    /// Active guest-side listener tasks keyed by `rule.id`.
    guest_forwarders: Arc<RwLock<HashMap<String, ActiveForwarder>>>,
    /// Active guest-side UDP sockets & last local client address keyed by `channel_id`.
    guest_udp_clients: GuestUdpClientState,
    tun_active: Arc<RwLock<bool>>,
    /// Optional outbound WS sender for signaling responses (`PunchAnswer` / `LinkReport`).
    ws_out_tx: Arc<RwLock<Option<mpsc::Sender<AgentToController>>>>,
}

impl SessionManager {
    /// Create a new `SessionManager` using the real OS power executor.
    pub fn new(config: AgentConfig) -> Result<Self, AgentError> {
        Self::with_power_executor(config, Arc::new(OsPowerExecutor))
    }

    /// Create a new `SessionManager` with a custom `PowerExecutor` (useful for tests).
    pub fn with_power_executor(
        config: AgentConfig,
        power_executor: Arc<dyn PowerExecutor>,
    ) -> Result<Self, AgentError> {
        let psk = config.derive_psk_bytes().map_err(AgentError::Config)?;
        Ok(Self {
            config,
            psk,
            power_executor,
            sessions: Arc::new(RwLock::new(HashMap::new())),
            network_config: Arc::new(RwLock::new(NetworkConfig::default())),
            host_rule_map: Arc::new(RwLock::new(HashMap::new())),
            guest_forwarders: Arc::new(RwLock::new(HashMap::new())),
            guest_udp_clients: Arc::new(RwLock::new(HashMap::new())),
            tun_active: Arc::new(RwLock::new(false)),
            ws_out_tx: Arc::new(RwLock::new(None)),
        })
    }

    pub fn config(&self) -> &AgentConfig {
        &self.config
    }

    pub fn device_id(&self) -> &str {
        &self.config.device_id
    }

    /// Attach or detach the controller WebSocket outbound channel.
    pub async fn set_ws_sender(&self, tx: Option<mpsc::Sender<AgentToController>>) {
        *self.ws_out_tx.write().await = tx;
    }

    /// Current `NetworkConfig` pushed by the controller (or default).
    pub async fn network_config(&self) -> NetworkConfig {
        self.network_config.read().await.clone()
    }

    /// Whether the optional TUN overlay is currently active.
    /// Always `false` in `PortForward` mode or when `tun_enabled == false`.
    pub async fn tun_active(&self) -> bool {
        *self.tun_active.read().await
    }

    /// List currently connected peer device IDs.
    pub async fn connected_peers(&self) -> Vec<String> {
        let mut peers: Vec<String> = self.sessions.read().await.keys().cloned().collect();
        peers.sort();
        peers
    }

    /// Get a reference to an active peer session entry.
    pub async fn get_peer(&self, peer_device_id: &str) -> Option<Arc<PeerSessionEntry>> {
        self.sessions.read().await.get(peer_device_id).cloned()
    }

    /// Open a new encrypted RPC client stream (`CONTROL_RPC_RULE_IDX`) to `peer_device_id`.
    pub async fn open_rpc_client(&self, peer_device_id: &str) -> Result<RpcClient, AgentError> {
        let entry = self
            .get_peer(peer_device_id)
            .await
            .ok_or_else(|| AgentError::PeerNotConnected(peer_device_id.to_string()))?;
        let stream = entry.session.open_tcp(CONTROL_RPC_RULE_IDX).await?;
        Ok(RpcClient::new(stream))
    }

    /// Build a `TunnelConfig` honoring the current `NetworkConfig::udp_fec_k`.
    pub async fn tunnel_config(&self) -> TunnelConfig {
        let net = self.network_config.read().await;
        TunnelConfig {
            psk: self.psk,
            udp_fec_k: net.udp_fec_k,
            ..TunnelConfig::default()
        }
    }

    /// Register an already-established `TunnelSession` under `peer_device_id`.
    /// Multiple distinct peers coexist simultaneously (Many-to-One & Mesh).
    pub async fn register_session(
        &self,
        peer_device_id: String,
        session: TunnelSession,
        events_rx: mpsc::Receiver<IncomingStreamEvent>,
        path_kind: LinkPathKind,
        peer_endpoint: String,
    ) -> Arc<PeerSessionEntry> {
        let session = Arc::new(session);
        let event_task =
            self.spawn_event_loop(peer_device_id.clone(), Arc::clone(&session), events_rx);

        let entry = Arc::new(PeerSessionEntry {
            peer_device_id: peer_device_id.clone(),
            session,
            path_kind,
            peer_endpoint,
            established_at_unix: now_unix(),
            event_task,
        });

        let previous = self
            .sessions
            .write()
            .await
            .insert(peer_device_id.clone(), Arc::clone(&entry));
        if let Some(prev) = previous {
            info!(peer = %peer_device_id, "Replaced existing peer session");
            prev.abort_tasks();
            prev.session.close().await;
        }

        // Reconcile guest forwarders so any rule targeting this newly connected peer activates.
        let cfg = self.network_config.read().await.clone();
        self.reconcile_guest_forwarders(&cfg).await;

        entry
    }

    /// Initiate a direct UDP `TunnelSession` to `peer_addr` and register it.
    pub async fn add_direct_peer_session(
        &self,
        peer_device_id: String,
        bind_addr: SocketAddr,
        peer_addr: SocketAddr,
    ) -> Result<Arc<PeerSessionEntry>, AgentError> {
        let socket = UdpSocket::bind(bind_addr).await?;
        let transport: Arc<dyn TunnelTransport> =
            Arc::new(UdpTransport::single(Arc::new(socket), peer_addr));
        let tcfg = self.tunnel_config().await;
        let (session, events_rx) = TunnelSession::connect_initiator(transport, tcfg).await?;
        let path_kind = if peer_addr.is_ipv6() {
            LinkPathKind::DirectIpv6
        } else {
            LinkPathKind::DirectIpv4
        };
        Ok(self
            .register_session(
                peer_device_id,
                session,
                events_rx,
                path_kind,
                peer_addr.to_string(),
            )
            .await)
    }

    /// Accept a direct UDP `TunnelSession` as responder on `bind_addr` expecting `peer_addr`.
    pub async fn accept_direct_host_session(
        &self,
        peer_device_id: String,
        bind_addr: SocketAddr,
        peer_addr: Option<SocketAddr>,
    ) -> Result<Arc<PeerSessionEntry>, AgentError> {
        let socket = UdpSocket::bind(bind_addr).await?;
        let initial_peer = peer_addr.unwrap_or_else(|| {
            if bind_addr.is_ipv6() {
                "[::]:0".parse().expect("valid ipv6")
            } else {
                "0.0.0.0:0".parse().expect("valid ipv4")
            }
        });
        let transport: Arc<dyn TunnelTransport> =
            Arc::new(UdpTransport::single(Arc::new(socket), initial_peer));
        let tcfg = self.tunnel_config().await;
        let (session, events_rx) = TunnelSession::accept_responder(transport, tcfg).await?;
        let path_kind = match peer_addr {
            Some(addr) if addr.is_ipv6() => LinkPathKind::DirectIpv6,
            _ => LinkPathKind::DirectIpv4,
        };
        let ep = peer_addr
            .map(|a| a.to_string())
            .unwrap_or_else(|| "direct".to_string());
        Ok(self
            .register_session(peer_device_id, session, events_rx, path_kind, ep)
            .await)
    }

    /// Accept a direct UDP `TunnelSession` using an already-bound `UdpSocket`.
    pub async fn accept_direct_host_on_socket(
        &self,
        peer_device_id: String,
        socket: UdpSocket,
        peer_addr: Option<SocketAddr>,
    ) -> Result<Arc<PeerSessionEntry>, AgentError> {
        let initial_peer = peer_addr.unwrap_or_else(|| {
            if socket.local_addr().is_ok_and(|a| a.is_ipv6()) {
                "[::]:0".parse().expect("valid ipv6")
            } else {
                "0.0.0.0:0".parse().expect("valid ipv4")
            }
        });
        let transport: Arc<dyn TunnelTransport> =
            Arc::new(UdpTransport::single(Arc::new(socket), initial_peer));
        let tcfg = self.tunnel_config().await;
        let (session, events_rx) = TunnelSession::accept_responder(transport, tcfg).await?;
        let path_kind = match peer_addr {
            Some(addr) if addr.is_ipv6() => LinkPathKind::DirectIpv6,
            _ => LinkPathKind::DirectIpv4,
        };
        let ep = peer_addr
            .map(|a| a.to_string())
            .unwrap_or_else(|| "direct".to_string());
        Ok(self
            .register_session(peer_device_id, session, events_rx, path_kind, ep)
            .await)
    }

    /// Hot-reload `NetworkConfig` without tearing down healthy direct tunnels.
    pub async fn apply_network_config(&self, config: NetworkConfig) -> Result<(), AgentError> {
        config
            .validate()
            .map_err(|e| AgentError::Proto(e.to_string()))?;

        let tun_should_be_active =
            self.config.tun_enabled && config.mode != NetworkMode::PortForward;
        *self.tun_active.write().await = tun_should_be_active;
        if !tun_should_be_active {
            debug!("TUN overlay remains inactive (PortForward mode or tun_enabled=false)");
        } else {
            info!(mode = ?config.mode, cidr = %config.virtual_cidr, "TUN overlay enabled by policy");
        }

        // Rebuild host-side rule lookup map (indices 0..0xFFFD) for rules targeting this device.
        let mut new_host_map = HashMap::new();
        for (idx, rule) in config.port_mappings.iter().enumerate() {
            if rule.enabled && rule.target_device_id == self.config.device_id {
                let rule_idx = stable_rule_idx(idx, &rule.id);
                new_host_map.insert(rule_idx, rule.clone());
            }
        }
        *self.host_rule_map.write().await = new_host_map;

        *self.network_config.write().await = config.clone();
        self.reconcile_guest_forwarders(&config).await;
        Ok(())
    }

    /// Handle incoming `PeerCandidates` signaling with IPv6-first / IPv4-CGNAT fallback.
    #[allow(clippy::too_many_arguments)]
    pub async fn handle_peer_candidates(
        &self,
        from_device_id: String,
        session_id: String,
        is_answer: bool,
        candidates: Vec<String>,
        ipv6_candidates: Vec<String>,
        nat_type: String,
        port_step: i32,
    ) {
        let net = self.network_config.read().await.clone();
        let prefer_ipv6 = net.transport_pref == TransportPreference::Ipv6First;
        let dense_window = net.dense_large_step_window;

        let chosen_v6: Option<SocketAddr> = if prefer_ipv6 {
            ipv6_candidates
                .iter()
                .find_map(|s| s.parse::<SocketAddr>().ok())
                .filter(|a| a.is_ipv6())
        } else {
            None
        };

        let chosen_v4: Option<SocketAddr> = candidates
            .iter()
            .find_map(|s| s.parse::<SocketAddr>().ok())
            .filter(|a| a.is_ipv4());

        let (target_addr, bind_addr, path_kind) = if let Some(v6) = chosen_v6 {
            let bind: SocketAddr = "[::]:0".parse().expect("valid ipv6 unspecified");
            (v6, bind, LinkPathKind::DirectIpv6)
        } else if let Some(v4) = chosen_v4 {
            let bind: SocketAddr = "0.0.0.0:0".parse().expect("valid ipv4 unspecified");
            (v4, bind, LinkPathKind::DirectIpv4)
        } else {
            warn!(
                peer = %from_device_id,
                session_id = %session_id,
                "PeerCandidates contained no parseable endpoints"
            );
            return;
        };

        info!(
            peer = %from_device_id,
            session_id = %session_id,
            is_answer,
            ?path_kind,
            %target_addr,
            %nat_type,
            port_step,
            dense_window,
            "Attempting direct P2P punch from signaling candidates"
        );

        let socket = match UdpSocket::bind(bind_addr).await {
            Ok(s) => s,
            Err(e) => {
                warn!(error = %e, "Failed to bind punch UDP socket");
                return;
            }
        };

        let local_addr = socket.local_addr().ok();
        if !is_answer {
            if let Some(tx) = self.ws_out_tx.read().await.clone() {
                let mut v4_cands = Vec::new();
                let mut v6_cands = Vec::new();
                if let Some(addr) = local_addr {
                    if addr.is_ipv6() {
                        v6_cands.push(addr.to_string());
                    } else {
                        v4_cands.push(addr.to_string());
                    }
                }
                let _ = tx
                    .send(AgentToController::PunchAnswer {
                        to_device_id: from_device_id.clone(),
                        session_id,
                        candidates: v4_cands,
                        ipv6_candidates: v6_cands,
                        nat_type: "cone".to_string(),
                        port_step: 1,
                    })
                    .await;
            }
        }

        // For IPv4 symmetric/CGNAT, pre-warm a pinhole probe toward the candidate window.
        if path_kind == LinkPathKind::DirectIpv4 && port_step.abs() > 1 {
            let probe = [0x05u8, 0x84, 0x95, 0x04];
            let base_port = target_addr.port();
            let step = port_step.clamp(-128, 128);
            let count = dense_window.min(32) as i32;
            for i in 1..=count {
                let candidate_port = (base_port as i32 + i * step).clamp(1, 65535) as u16;
                let addr = SocketAddr::new(target_addr.ip(), candidate_port);
                let _ = socket.send_to(&probe, addr).await;
            }
        }

        let tcfg = TunnelConfig {
            psk: self.psk,
            handshake_timeout: Duration::from_secs(12),
            udp_fec_k: net.udp_fec_k,
            ..TunnelConfig::default()
        };
        let transport: Arc<dyn TunnelTransport> =
            Arc::new(UdpTransport::single(Arc::new(socket), target_addr));

        let result = if is_answer {
            TunnelSession::connect_initiator(transport, tcfg).await
        } else {
            TunnelSession::accept_responder(transport, tcfg).await
        };

        match result {
            Ok((session, events_rx)) => {
                self.register_session(
                    from_device_id,
                    session,
                    events_rx,
                    path_kind,
                    target_addr.to_string(),
                )
                .await;
            }
            Err(e) => {
                warn!(peer = %from_device_id, error = %e, "Direct P2P punch failed");
            }
        }
    }

    /// Collect live `LinkStatus` entries for every active peer session.
    pub async fn link_statuses(&self) -> Vec<LinkStatus> {
        let entries: Vec<Arc<PeerSessionEntry>> =
            self.sessions.read().await.values().cloned().collect();
        let now = now_unix();
        let mut links = Vec::with_capacity(entries.len());
        for entry in entries {
            let stats = entry.session.stats().await;
            let total_tx = stats.tx_packets.max(1) as f64;
            let loss_pct = (stats.retransmits as f64 / total_tx * 100.0).clamp(0.0, 100.0);
            links.push(LinkStatus {
                from_device_id: self.config.device_id.clone(),
                to_device_id: entry.peer_device_id.clone(),
                state: if stats.established {
                    "connected".to_string()
                } else {
                    "connecting".to_string()
                },
                path_kind: entry.path_kind,
                peer_endpoint: entry.peer_endpoint.clone(),
                rtt_ms: stats.rtt_ms.unwrap_or(0.0),
                loss_pct,
                tx_bytes: stats.tx_bytes,
                rx_bytes: stats.rx_bytes,
                retransmits: stats.retransmits,
                udp_fec_sent: stats.udp_fec_sent,
                udp_fec_recovered: stats.udp_fec_recovered,
                updated_at_unix: now,
            });
        }
        links.sort_by(|a, b| a.to_device_id.cmp(&b.to_device_id));
        links
    }

    /// Close all active peer sessions and abort background tasks.
    pub async fn shutdown(&self) {
        let mut forwarders = self.guest_forwarders.write().await;
        for (_, fwd) in forwarders.drain() {
            fwd.task.abort();
        }
        drop(forwarders);

        let mut sessions = self.sessions.write().await;
        for (_, entry) in sessions.drain() {
            entry.abort_tasks();
            entry.session.close().await;
        }
    }

    fn spawn_event_loop(
        &self,
        peer_device_id: String,
        session: Arc<TunnelSession>,
        mut events_rx: mpsc::Receiver<IncomingStreamEvent>,
    ) -> JoinHandle<()> {
        let fs_policy = self.config.fs_policy();
        let power_policy = self.config.power_policy();
        let power_executor = Arc::clone(&self.power_executor);
        let host_rule_map = Arc::clone(&self.host_rule_map);
        let guest_udp_clients = Arc::clone(&self.guest_udp_clients);
        let tun_active = Arc::clone(&self.tun_active);

        tokio::spawn(async move {
            let host_udp_sockets: HostUdpSockets = Arc::new(RwLock::new(HashMap::new()));
            while let Some(ev) = events_rx.recv().await {
                match ev {
                    IncomingStreamEvent::TcpOpen {
                        stream_id,
                        rule_idx,
                        stream,
                    } => {
                        if rule_idx == CONTROL_RPC_RULE_IDX {
                            let fs = fs_policy.clone();
                            let pw = power_policy.clone();
                            let exec = Arc::clone(&power_executor);
                            let peer = peer_device_id.clone();
                            tokio::spawn(async move {
                                if let Err(e) = handle_rpc_stream(stream, fs, pw, exec).await {
                                    debug!(peer = %peer, stream_id, error = %e, "RPC stream ended");
                                }
                            });
                        } else {
                            let rule_opt = host_rule_map.read().await.get(&rule_idx).cloned();
                            if let Some(rule) = rule_opt {
                                let target = rule.target_addr.clone();
                                tokio::spawn(async move {
                                    if let Err(e) = proxy_tunnel_to_tcp(stream, &target).await {
                                        debug!(target = %target, rule_idx, error = %e, "TCP forward closed");
                                    }
                                });
                            } else {
                                debug!(peer = %peer_device_id, stream_id, rule_idx, "No host rule for incoming TCP stream");
                            }
                        }
                    }
                    IncomingStreamEvent::UdpData { channel_id, data } => {
                        if channel_id == TUN_CHANNEL_ID {
                            if *tun_active.read().await {
                                debug!(peer = %peer_device_id, len = data.len(), "Received TUN overlay packet");
                            }
                        } else if let Some(rule) =
                            host_rule_map.read().await.get(&channel_id).cloned()
                        {
                            if rule.proto == MappingProto::Udp {
                                let target = rule.target_addr.clone();
                                let sock_opt = {
                                    let guard = host_udp_sockets.read().await;
                                    guard
                                        .get(&channel_id)
                                        .filter(|(t, _)| t == &target)
                                        .map(|(_, s)| Arc::clone(s))
                                };
                                let sock = match sock_opt {
                                    Some(s) => Some(s),
                                    None => {
                                        let bind = if target.starts_with('[') {
                                            "[::]:0"
                                        } else {
                                            "0.0.0.0:0"
                                        };
                                        match UdpSocket::bind(bind).await {
                                            Ok(s) => {
                                                let s = Arc::new(s);
                                                host_udp_sockets.write().await.insert(
                                                    channel_id,
                                                    (target.clone(), Arc::clone(&s)),
                                                );
                                                let rx_sock = Arc::clone(&s);
                                                let sess = Arc::clone(&session);
                                                tokio::spawn(async move {
                                                    let mut buf = vec![0u8; 65_535];
                                                    while let Ok((n, _)) =
                                                        rx_sock.recv_from(&mut buf).await
                                                    {
                                                        if sess
                                                            .send_udp(channel_id, &buf[..n])
                                                            .await
                                                            .is_err()
                                                        {
                                                            break;
                                                        }
                                                    }
                                                });
                                                Some(s)
                                            }
                                            Err(e) => {
                                                warn!(channel_id, error = %e, "Failed to bind host UDP forward socket");
                                                None
                                            }
                                        }
                                    }
                                };
                                if let Some(s) = sock {
                                    if let Err(e) = s.send_to(&data, &target).await {
                                        debug!(peer = %peer_device_id, channel_id, target = %target, error = %e, "Host UDP forward send failed");
                                    }
                                }
                            }
                        } else if let Some((sock, Some(client_addr))) =
                            guest_udp_clients.read().await.get(&channel_id).cloned()
                        {
                            if let Err(e) = sock.send_to(&data, client_addr).await {
                                debug!(peer = %peer_device_id, channel_id, client = %client_addr, error = %e, "Guest UDP reply send failed");
                            }
                        } else {
                            debug!(peer = %peer_device_id, channel_id, len = data.len(), "Received UDP datagram with no matching rule/client");
                        }
                    }
                }
            }
            debug!(peer = %peer_device_id, "Peer event loop terminated");
        })
    }

    async fn reconcile_guest_forwarders(&self, config: &NetworkConfig) {
        let mut desired: HashMap<String, (u16, PortMappingRule)> = HashMap::new();
        for (idx, rule) in config.port_mappings.iter().enumerate() {
            if rule.enabled && rule.source_device_id == self.config.device_id {
                let rule_idx = stable_rule_idx(idx, &rule.id);
                desired.insert(rule.id.clone(), (rule_idx, rule.clone()));
            }
        }

        let mut active = self.guest_forwarders.write().await;

        // Remove stale or changed forwarders.
        let to_remove: Vec<String> = active
            .iter()
            .filter(|(id, fwd)| match desired.get(*id) {
                Some((idx, rule)) => *idx != fwd.rule_idx || rule != &fwd.rule,
                None => true,
            })
            .map(|(id, _)| id.clone())
            .collect();

        for id in to_remove {
            if let Some(fwd) = active.remove(&id) {
                fwd.task.abort();
                self.guest_udp_clients.write().await.remove(&fwd.rule_idx);
                info!(rule_id = %id, "Stopped guest port forwarder");
            }
        }

        // Start newly added rules if the target peer session is connected.
        let sessions = self.sessions.read().await;
        for (id, (rule_idx, rule)) in desired {
            if active.contains_key(&id) {
                continue;
            }
            let Some(peer_entry) = sessions.get(&rule.target_device_id) else {
                continue;
            };
            let session = Arc::clone(&peer_entry.session);
            let rule_clone = rule.clone();
            let task = match rule.proto {
                MappingProto::Tcp => tokio::spawn(async move {
                    if let Err(e) =
                        run_guest_tcp_listener(session, rule_idx, &rule_clone.listen_addr).await
                    {
                        warn!(rule_id = %rule_clone.id, listen = %rule_clone.listen_addr, error = %e, "Guest TCP forwarder failed");
                    }
                }),
                MappingProto::Udp => {
                    let udp_clients = Arc::clone(&self.guest_udp_clients);
                    tokio::spawn(async move {
                        if let Err(e) = run_guest_udp_listener(
                            session,
                            rule_idx,
                            &rule_clone.listen_addr,
                            udp_clients,
                        )
                        .await
                        {
                            warn!(rule_id = %rule_clone.id, listen = %rule_clone.listen_addr, error = %e, "Guest UDP forwarder failed");
                        }
                    })
                }
            };
            info!(rule_id = %id, listen = %rule.listen_addr, target = %rule.target_addr, "Started guest port forwarder");
            active.insert(
                id,
                ActiveForwarder {
                    rule,
                    rule_idx,
                    task,
                },
            );
        }
    }
}

/// Deterministic rule index in `0..0xFFFD` avoiding reserved `CONTROL_RPC_RULE_IDX` / `TUN_CHANNEL_ID`.
pub fn stable_rule_idx(pos: usize, _rule_id: &str) -> u16 {
    (pos % (TUN_CHANNEL_ID as usize)) as u16
}

async fn proxy_tunnel_to_tcp(mut tstream: TunnelTcpStream, target: &str) -> std::io::Result<()> {
    let tcp = TcpStream::connect(target).await?;
    let (mut tcp_rx, mut tcp_tx) = tcp.into_split();
    let mut buf = vec![0u8; 32 * 1024];

    loop {
        tokio::select! {
            chunk = tstream.recv() => {
                match chunk {
                    Some(data) if !data.is_empty() => {
                        tcp_tx.write_all(&data).await?;
                    }
                    _ => break,
                }
            }
            n = tcp_rx.read(&mut buf) => {
                match n {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if tstream.send(&buf[..n]).await.is_err() {
                            break;
                        }
                    }
                }
            }
        }
    }
    let _ = tcp_tx.shutdown().await;
    tstream.close().await;
    Ok(())
}

async fn run_guest_tcp_listener(
    session: Arc<TunnelSession>,
    rule_idx: u16,
    listen_addr: &str,
) -> std::io::Result<()> {
    let listener = TcpListener::bind(listen_addr).await?;
    loop {
        let (tcp, _) = listener.accept().await?;
        let sess = Arc::clone(&session);
        tokio::spawn(async move {
            let Ok(mut tstream) = sess.open_tcp(rule_idx).await else {
                return;
            };
            let (mut tcp_rx, mut tcp_tx) = tcp.into_split();
            let mut buf = vec![0u8; 32 * 1024];
            loop {
                tokio::select! {
                    chunk = tstream.recv() => {
                        match chunk {
                            Some(data) if !data.is_empty() => {
                                if tcp_tx.write_all(&data).await.is_err() {
                                    break;
                                }
                            }
                            _ => break,
                        }
                    }
                    n = tcp_rx.read(&mut buf) => {
                        match n {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                if tstream.send(&buf[..n]).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            let _ = tcp_tx.shutdown().await;
            tstream.close().await;
        });
    }
}

async fn run_guest_udp_listener(
    session: Arc<TunnelSession>,
    channel_id: u16,
    listen_addr: &str,
    udp_clients: GuestUdpClientState,
) -> std::io::Result<()> {
    let socket = Arc::new(UdpSocket::bind(listen_addr).await?);
    udp_clients
        .write()
        .await
        .insert(channel_id, (Arc::clone(&socket), None));
    let mut buf = vec![0u8; 65_535];
    loop {
        let (n, src_addr) = socket.recv_from(&mut buf).await?;
        if let Some(entry) = udp_clients.write().await.get_mut(&channel_id) {
            entry.1 = Some(src_addr);
        }
        if session.send_udp(channel_id, &buf[..n]).await.is_err() {
            break;
        }
    }
    Ok(())
}
