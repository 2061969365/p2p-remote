//! Controller WebSocket signaling client with exponential backoff reconnect.
//!
//! Existing direct P2P `TunnelSession`s are deliberately independent of the
//! controller WebSocket connection and MUST survive controller disconnects.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use p2p_proto::{AgentToController, ControllerToAgent, RpcOp};
use tokio::sync::{mpsc, Notify};
use tokio::task::JoinHandle;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, info, warn};

use crate::session_manager::SessionManager;

/// Control handle for a running controller WebSocket client loop.
#[derive(Clone)]
pub struct ControllerHandle {
    connected: Arc<AtomicBool>,
    reconnect_notify: Arc<Notify>,
    shutdown_notify: Arc<Notify>,
}

impl ControllerHandle {
    /// Whether the WebSocket signaling channel is currently connected.
    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }

    /// Wake the client loop to immediately attempt a fresh reconnect cycle.
    pub fn trigger_reconnect(&self) {
        self.reconnect_notify.notify_one();
    }

    /// Request graceful stop of the WebSocket client loop (does NOT close P2P tunnels).
    pub fn shutdown(&self) {
        self.shutdown_notify.notify_waiters();
    }
}

/// Spawn the background controller WebSocket client loop and return its handle + task.
pub fn run_controller_client(manager: Arc<SessionManager>) -> (ControllerHandle, JoinHandle<()>) {
    let connected = Arc::new(AtomicBool::new(false));
    let reconnect_notify = Arc::new(Notify::new());
    let shutdown_notify = Arc::new(Notify::new());

    let handle = ControllerHandle {
        connected: Arc::clone(&connected),
        reconnect_notify: Arc::clone(&reconnect_notify),
        shutdown_notify: Arc::clone(&shutdown_notify),
    };

    let task = tokio::spawn(async move {
        let mut backoff = Duration::from_secs(1);
        let max_backoff = Duration::from_secs(30);

        loop {
            let ws_url = manager.config().controller_ws_url();
            debug!(device_id = %manager.device_id(), "Connecting to controller WebSocket");

            match connect_once(
                &manager,
                &ws_url,
                &connected,
                &reconnect_notify,
                &shutdown_notify,
            )
            .await
            {
                SessionExit::Shutdown => {
                    connected.store(false, Ordering::Relaxed);
                    manager.set_ws_sender(None).await;
                    info!("Controller WebSocket loop shutting down (direct tunnels preserved)");
                    break;
                }
                SessionExit::ReconnectRequested => {
                    connected.store(false, Ordering::Relaxed);
                    manager.set_ws_sender(None).await;
                    backoff = Duration::from_secs(1);
                    info!("Immediate controller reconnect requested");
                    continue;
                }
                SessionExit::Disconnected { was_connected } => {
                    connected.store(false, Ordering::Relaxed);
                    manager.set_ws_sender(None).await;
                    if was_connected {
                        backoff = Duration::from_secs(1);
                    }
                    info!(
                        backoff_secs = backoff.as_secs(),
                        "Controller WebSocket disconnected; existing direct tunnels remain alive"
                    );
                }
            }

            tokio::select! {
                _ = shutdown_notify.notified() => {
                    info!("Controller WebSocket loop shutting down during backoff");
                    break;
                }
                _ = reconnect_notify.notified() => {
                    backoff = Duration::from_secs(1);
                }
                _ = tokio::time::sleep(backoff) => {
                    backoff = (backoff * 2).min(max_backoff);
                }
            }
        }
    });

    (handle, task)
}

enum SessionExit {
    Shutdown,
    ReconnectRequested,
    Disconnected { was_connected: bool },
}

async fn connect_once(
    manager: &Arc<SessionManager>,
    ws_url: &str,
    connected: &Arc<AtomicBool>,
    reconnect_notify: &Arc<Notify>,
    shutdown_notify: &Arc<Notify>,
) -> SessionExit {
    let connect_fut = connect_async(ws_url);
    let ws_stream = tokio::select! {
        res = connect_fut => match res {
            Ok((stream, _)) => stream,
            Err(e) => {
                debug!(error = %e, "Failed to connect to controller WebSocket");
                return SessionExit::Disconnected { was_connected: false };
            }
        },
        _ = shutdown_notify.notified() => return SessionExit::Shutdown,
        _ = reconnect_notify.notified() => return SessionExit::ReconnectRequested,
    };

    connected.store(true, Ordering::Relaxed);
    info!(device_id = %manager.device_id(), "Connected to controller WebSocket");

    let (mut ws_tx, mut ws_rx) = ws_stream.split();
    let (out_tx, mut out_rx) = mpsc::channel::<AgentToController>(128);
    manager.set_ws_sender(Some(out_tx.clone())).await;

    // Immediately register device metadata + capabilities (with discovered candidates/NAT).
    let device = manager.cached_device_info(false).await;
    let reg = AgentToController::Register {
        device,
        token: manager.config().master_token.clone(),
    };
    if out_tx.send(reg).await.is_err() {
        return SessionExit::Disconnected {
            was_connected: true,
        };
    }

    let heartbeat_secs = manager.config().heartbeat_interval_secs.max(1);
    let link_report_secs = manager.config().link_report_interval_secs.max(1);
    let mut heartbeat_tick = tokio::time::interval(Duration::from_secs(heartbeat_secs));
    let mut link_tick = tokio::time::interval(Duration::from_secs(link_report_secs));
    let mut reconcile_tick = tokio::time::interval(Duration::from_secs(15));
    // Skip immediate first tick for heartbeat (we just sent Register) and reconcile
    // (Welcome triggers reconcile upon arrival).
    heartbeat_tick.tick().await;
    reconcile_tick.tick().await;

    loop {
        tokio::select! {
            _ = shutdown_notify.notified() => {
                return SessionExit::Shutdown;
            }
            _ = reconnect_notify.notified() => {
                return SessionExit::ReconnectRequested;
            }
            Some(outbound) = out_rx.recv() => {
                let Ok(json) = serde_json::to_string(&outbound) else {
                    continue;
                };
                if ws_tx.send(Message::Text(json)).await.is_err() {
                    return SessionExit::Disconnected { was_connected: true };
                }
            }
            _ = heartbeat_tick.tick() => {
                let dev = manager.cached_device_info(false).await;
                if out_tx.send(AgentToController::Heartbeat { device: dev }).await.is_err() {
                    return SessionExit::Disconnected { was_connected: true };
                }
            }
            _ = reconcile_tick.tick() => {
                let mgr = Arc::clone(manager);
                tokio::spawn(async move {
                    mgr.reconcile_peers().await;
                });
            }
            _ = link_tick.tick() => {
                let links = manager.link_statuses().await;
                if !links.is_empty()
                    && out_tx.send(AgentToController::LinkReport { links }).await.is_err()
                {
                    return SessionExit::Disconnected { was_connected: true };
                }
            }
            incoming = ws_rx.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        handle_server_message(manager, &out_tx, &text).await;
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        let _ = ws_tx.send(Message::Pong(payload)).await;
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        return SessionExit::Disconnected { was_connected: true };
                    }
                    Some(Ok(_)) => {}
                    Some(Err(e)) => {
                        debug!(error = %e, "Controller WebSocket read error");
                        return SessionExit::Disconnected { was_connected: true };
                    }
                }
            }
        }
    }
}

async fn handle_server_message(
    manager: &Arc<SessionManager>,
    out_tx: &mpsc::Sender<AgentToController>,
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
        } => {
            info!(protocol_version, %device_id, "Received controller Welcome");
            if let Err(e) = manager.apply_network_config(config).await {
                warn!(error = %e, "Rejected Welcome network config");
            }
        }
        ControllerToAgent::ConfigPush { config } => {
            info!(
                mode = ?config.mode,
                rules = config.port_mappings.len(),
                "Received hot-reload ConfigPush"
            );
            if let Err(e) = manager.apply_network_config(config).await {
                warn!(error = %e, "Rejected pushed network config");
            }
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
        } => {
            let mgr = Arc::clone(manager);
            tokio::spawn(async move {
                mgr.handle_peer_candidates(
                    from_device_id,
                    session_id,
                    is_answer,
                    candidates,
                    ipv6_candidates,
                    nat_type,
                    port_step,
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
            let mgr = Arc::clone(manager);
            let tx = out_tx.clone();
            tokio::spawn(async move {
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
        ControllerToAgent::Error { code, message } => {
            warn!(%code, %message, "Controller reported error");
        }
    }
}
