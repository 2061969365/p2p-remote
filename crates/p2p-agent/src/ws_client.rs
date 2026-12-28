//! Controller WebSocket signaling client with exponential backoff reconnect.
//!
//! Existing direct P2P `TunnelSession`s are deliberately independent of the
//! controller WebSocket connection and MUST survive controller disconnects.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use p2p_proto::{AgentToController, ControllerToAgent, RpcOp};
use tokio::sync::{mpsc, Notify, Semaphore};
use tokio::task::JoinHandle;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, info, warn};

use crate::session_manager::SessionManager;

const CTRL_CHANNEL_CAP: usize = 128;
const PROXY_CHANNEL_CAP: usize = 64;
const PONG_CHANNEL_CAP: usize = 16;
const MAX_CONCURRENT_FILE_PROXY: usize = 8;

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
    let request = match build_ws_request(ws_url, &manager.config().master_token) {
        Ok(req) => req,
        Err(e) => {
            warn!(error = %e, "Failed to construct controller WebSocket request");
            return SessionExit::Disconnected {
                was_connected: false,
            };
        }
    };

    let connect_fut = connect_async(request);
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
        };
    }

    let heartbeat_secs = manager.config().heartbeat_interval_secs.max(1);
    let link_report_secs = manager.config().link_report_interval_secs.max(1);
    let mut heartbeat_tick = tokio::time::interval(Duration::from_secs(heartbeat_secs));
    let mut link_tick = tokio::time::interval(Duration::from_secs(link_report_secs));
    let mut reconcile_tick = tokio::time::interval(Duration::from_secs(5));
    let link_notify = manager.link_report_notify();
    let hb_notify = manager.heartbeat_notify();
    let mut had_links = false;
    // Skip immediate first tick for heartbeat (we just sent Register) and reconcile
    // (Welcome triggers reconcile upon arrival).
    heartbeat_tick.tick().await;
    reconcile_tick.tick().await;

    let exit = loop {
        if writer_task.is_finished() {
            break SessionExit::Disconnected {
                was_connected: true,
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
                        break SessionExit::Disconnected { was_connected: true };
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
                        break SessionExit::Disconnected { was_connected: true };
                    }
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
                            break SessionExit::Disconnected { was_connected: true };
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
                            break SessionExit::Disconnected { was_connected: true };
                        }
                    }
                }
            }
            incoming = ws_rx.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        handle_server_message(manager, &ctrl_tx, &proxy_tx, &proxy_sem, &text).await;
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        let _ = pong_tx.try_send(payload);
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        break SessionExit::Disconnected { was_connected: true };
                    }
                    Some(Ok(_)) => {}
                    Some(Err(e)) => {
                        debug!(error = %e, "Controller WebSocket read error");
                        break SessionExit::Disconnected { was_connected: true };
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
            if let Err(e) = manager.apply_network_config(config).await {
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
            let ctrl = ctrl_tx.clone();
            tokio::spawn(async move {
                let dev = mgr.refresh_discovery_now().await;
                let _ = ctrl.try_send(AgentToController::Heartbeat { device: dev });
                mgr.reconcile_peers().await;
                let links = mgr.link_statuses().await;
                let _ = ctrl.try_send(AgentToController::LinkReport { links });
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
}
