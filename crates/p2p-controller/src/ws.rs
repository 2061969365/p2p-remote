use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use p2p_proto::{AgentToController, ControllerToAgent, DeviceInfo, PROTOCOL_VERSION};
use serde::Deserialize;
use tokio::time::MissedTickBehavior;
use tracing::{debug, info, warn};

use crate::auth::is_authorized;
use crate::state::{unix_now, AgentSender, AppState, FileProxyReply};

const WS_PING_INTERVAL: Duration = Duration::from_secs(15);
const WS_IDLE_TIMEOUT: Duration = Duration::from_secs(45);

fn device_snapshot_changed(prev: Option<&DeviceInfo>, current: &DeviceInfo) -> bool {
    let Some(prev) = prev else {
        return true;
    };
    let mut a = prev.clone();
    let mut b = current.clone();
    a.last_seen_unix = 0;
    b.last_seen_unix = 0;
    a != b
}

fn endpoint_snapshot_changed(prev: Option<&DeviceInfo>, current: &DeviceInfo) -> bool {
    let Some(prev) = prev else {
        return true;
    };
    prev.nat_type != current.nat_type
        || prev.port_step != current.port_step
        || prev.ipv4_candidates != current.ipv4_candidates
        || prev.ipv6_candidates != current.ipv6_candidates
        || prev.online != current.online
}

#[derive(Debug, Default, Deserialize)]
pub struct WsAuthQuery {
    pub token: Option<String>,
}

/// WebSocket control endpoint: `GET /ws/agent?token=<master_token>`
///
/// Strictly metadata/signaling only — zero data-plane payloads are accepted or relayed.
pub async fn ws_agent_handler(
    ws: WebSocketUpgrade,
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<WsAuthQuery>,
) -> Response {
    if !is_authorized(&state, &headers, query.token.as_deref()) {
        return (StatusCode::UNAUTHORIZED, "invalid or missing master token").into_response();
    }

    ws.on_upgrade(move |socket| handle_agent_socket(socket, state))
}

async fn handle_agent_socket(socket: WebSocket, state: AppState) {
    let mut shutdown_rx = state.subscribe_shutdown();
    if *shutdown_rx.borrow() {
        return;
    }

    let conn_id = state.alloc_conn_id();
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (tx, mut control_rx, mut proxy_rx) = AgentSender::channel_pair();

    let writer = tokio::spawn(async move {
        let mut ping_interval = tokio::time::interval(WS_PING_INTERVAL);
        ping_interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        ping_interval.tick().await; // skip immediate first tick

        loop {
            let next_msg = tokio::select! {
                biased;
                msg = control_rx.recv() => match msg {
                    Some(m) => Some(m),
                    None => break,
                },
                msg = proxy_rx.recv() => match msg {
                    Some(m) => Some(m),
                    None => break,
                },
                _ = ping_interval.tick() => None,
            };

            match next_msg {
                Some(msg) => match serde_json::to_string(&msg) {
                    Ok(text) => {
                        if ws_tx.send(Message::Text(text)).await.is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        warn!(error = %err, "failed to serialize controller ws message");
                    }
                },
                None => {
                    if ws_tx.send(Message::Ping(Vec::new())).await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    let mut device_id: Option<String> = None;
    let mut last_device_snapshot: Option<DeviceInfo> = None;

    loop {
        let frame = tokio::select! {
            biased;
            res = shutdown_rx.changed() => {
                if res.is_err() || *shutdown_rx.borrow() {
                    debug!(conn_id, "controller shutting down; closing agent websocket");
                    break;
                }
                continue;
            }
            res = tokio::time::timeout(WS_IDLE_TIMEOUT, ws_rx.next()) => {
                match res {
                    Ok(Some(frame)) => frame,
                    Ok(None) => break,
                    Err(_) => {
                        warn!(
                            conn_id,
                            "agent websocket idle timeout exceeded; dropping socket"
                        );
                        break;
                    }
                }
            }
        };

        let text = match frame {
            Ok(Message::Text(text)) => text,
            Ok(Message::Close(_)) => break,
            Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => continue,
            Ok(Message::Binary(_)) => {
                // Zero-relay red line: reject binary payloads on the control channel.
                let _ = tx.try_send(ControllerToAgent::Error {
                    code: "binary_forbidden".to_string(),
                    message: "control plane accepts JSON signaling metadata only".to_string(),
                });
                continue;
            }
            Err(err) => {
                debug!(conn_id, error = %err, "agent websocket read error");
                break;
            }
        };

        let envelope: AgentToController = match serde_json::from_str(&text) {
            Ok(msg) => msg,
            Err(err) => {
                let _ = tx.try_send(ControllerToAgent::Error {
                    code: "invalid_message".to_string(),
                    message: format!("invalid JSON envelope: {err}"),
                });
                continue;
            }
        };

        match envelope {
            AgentToController::Register { mut device, token } => {
                if !state.master_token.verify(&token) {
                    let _ = tx.try_send(ControllerToAgent::Error {
                        code: "unauthorized".to_string(),
                        message: "invalid master token".to_string(),
                    });
                    break;
                }

                let id = device.device_id.clone();
                if id.trim().is_empty() {
                    let _ = tx.try_send(ControllerToAgent::Error {
                        code: "invalid_device_id".to_string(),
                        message: "device_id must not be empty".to_string(),
                    });
                    continue;
                }

                device.online = true;
                device.last_seen_unix = unix_now();

                if let Err(err) = state.store.upsert_device(&device) {
                    warn!(device_id = %id, error = %err, "failed to persist device");
                    let _ = tx.try_send(ControllerToAgent::Error {
                        code: "store_error".to_string(),
                        message: "failed to persist device".to_string(),
                    });
                    continue;
                }

                if let Some(prev) = device_id.replace(id.clone()) {
                    if prev != id {
                        state.unregister_agent(&prev, conn_id).await;
                    }
                }
                state.register_agent(id.clone(), conn_id, tx.clone()).await;

                let config = state.cached_network_config().await;
                let stun_addr = state.stun_public_addr.clone();
                last_device_snapshot = Some(device);
                state.emit_event("devices");

                info!(device_id = %id, conn_id, "agent registered");
                let _ = tx.try_send(ControllerToAgent::Welcome {
                    protocol_version: PROTOCOL_VERSION,
                    device_id: id,
                    config,
                    stun_addr,
                });
                let peer_endpoints = state.build_peer_endpoints().await;
                if peer_endpoints.len() > 1 {
                    state.broadcast_peer_endpoints_except(None).await;
                }
            }

            AgentToController::Heartbeat { mut device } => {
                let Some(registered_id) = device_id.as_deref() else {
                    let _ = tx.try_send(ControllerToAgent::Error {
                        code: "not_registered".to_string(),
                        message: "send register before heartbeat".to_string(),
                    });
                    continue;
                };
                let id = device.device_id.clone();
                if id.trim().is_empty() {
                    continue;
                }
                if id != registered_id {
                    let _ = tx.try_send(ControllerToAgent::Error {
                        code: "device_id_mismatch".to_string(),
                        message: format!(
                            "heartbeat device_id '{id}' does not match registered '{registered_id}'"
                        ),
                    });
                    continue;
                }
                device.online = true;
                device.last_seen_unix = unix_now();
                if let Err(err) = state.store.upsert_device(&device) {
                    warn!(device_id = %id, error = %err, "failed to update device heartbeat");
                }
                let ep_changed = endpoint_snapshot_changed(last_device_snapshot.as_ref(), &device);
                if device_snapshot_changed(last_device_snapshot.as_ref(), &device) {
                    last_device_snapshot = Some(device);
                    state.emit_event("devices");
                }
                if ep_changed {
                    state.broadcast_peer_endpoints_except(Some(&id)).await;
                }
            }

            AgentToController::PunchOffer {
                to_device_id,
                session_id,
                psk_hint,
                candidates,
                ipv6_candidates,
                nat_type,
                port_step,
            } => {
                let Some(from_id) = device_id.clone() else {
                    let _ = tx.try_send(ControllerToAgent::Error {
                        code: "not_registered".to_string(),
                        message: "send register before punch_offer".to_string(),
                    });
                    continue;
                };

                let delivered = state
                    .send_to_device(
                        &to_device_id,
                        ControllerToAgent::PeerCandidates {
                            from_device_id: from_id,
                            session_id,
                            is_answer: false,
                            psk_hint: Some(psk_hint),
                            candidates,
                            ipv6_candidates,
                            nat_type,
                            port_step,
                        },
                    )
                    .await;

                if delivered {
                    state.emit_event("punch");
                } else {
                    let _ = tx.try_send(ControllerToAgent::Error {
                        code: "peer_offline".to_string(),
                        message: format!("target device '{to_device_id}' is offline"),
                    });
                }
            }

            AgentToController::PunchAnswer {
                to_device_id,
                session_id,
                candidates,
                ipv6_candidates,
                nat_type,
                port_step,
            } => {
                let Some(from_id) = device_id.clone() else {
                    let _ = tx.try_send(ControllerToAgent::Error {
                        code: "not_registered".to_string(),
                        message: "send register before punch_answer".to_string(),
                    });
                    continue;
                };

                let delivered = state
                    .send_to_device(
                        &to_device_id,
                        ControllerToAgent::PeerCandidates {
                            from_device_id: from_id,
                            session_id,
                            is_answer: true,
                            psk_hint: None,
                            candidates,
                            ipv6_candidates,
                            nat_type,
                            port_step,
                        },
                    )
                    .await;

                if delivered {
                    state.emit_event("punch");
                } else {
                    let _ = tx.try_send(ControllerToAgent::Error {
                        code: "peer_offline".to_string(),
                        message: format!("target device '{to_device_id}' is offline"),
                    });
                }
            }

            AgentToController::LinkReport { links } => {
                let Some(registered_id) = device_id.as_deref() else {
                    let _ = tx.try_send(ControllerToAgent::Error {
                        code: "not_registered".to_string(),
                        message: "send register before link_report".to_string(),
                    });
                    continue;
                };
                if let Some(bad) = links.iter().find(|l| l.from_device_id != registered_id) {
                    let _ = tx.try_send(ControllerToAgent::Error {
                        code: "device_id_mismatch".to_string(),
                        message: format!(
                            "link_report from_device_id '{}' does not match registered '{registered_id}'",
                            bad.from_device_id
                        ),
                    });
                    continue;
                }
                state.replace_links_for_device(registered_id, links).await;
                state.emit_event("links");
            }

            AgentToController::FileProxyResponse {
                request_id,
                ok,
                error,
                data,
            } => {
                let Some(registered_id) = device_id.as_deref() else {
                    let _ = tx.try_send(ControllerToAgent::Error {
                        code: "not_registered".to_string(),
                        message: "send register before file_proxy_response".to_string(),
                    });
                    continue;
                };
                state.resolve_file_proxy_response_for_device(
                    registered_id,
                    conn_id,
                    &request_id,
                    FileProxyReply { ok, error, data },
                );
            }
        }
    }

    if let Some(id) = device_id {
        if state.unregister_agent(&id, conn_id).await {
            if let Err(err) = state.store.set_device_online(&id, false) {
                warn!(device_id = %id, error = %err, "failed to mark device offline");
            }
            state.emit_event("devices");
            info!(device_id = %id, conn_id, "agent disconnected");
        }
    }

    drop(tx);
    writer.abort();
    let _ = writer.await;
}
