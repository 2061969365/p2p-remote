use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt, StreamExt};
use p2p_proto::{AgentToController, ControllerToAgent, PROTOCOL_VERSION};
use serde::Deserialize;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use crate::auth::is_authorized;
use crate::state::{unix_now, AppState, FileProxyReply};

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
    let conn_id = state.alloc_conn_id();
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<ControllerToAgent>();

    let writer = tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            match serde_json::to_string(&msg) {
                Ok(text) => {
                    if ws_tx.send(Message::Text(text)).await.is_err() {
                        break;
                    }
                }
                Err(err) => {
                    warn!(error = %err, "failed to serialize controller ws message");
                }
            }
        }
    });

    let mut device_id: Option<String> = None;

    while let Some(frame) = ws_rx.next().await {
        let text = match frame {
            Ok(Message::Text(text)) => text,
            Ok(Message::Close(_)) => break,
            Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => continue,
            Ok(Message::Binary(_)) => {
                // Zero-relay red line: reject binary payloads on the control channel.
                let _ = tx.send(ControllerToAgent::Error {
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
                let _ = tx.send(ControllerToAgent::Error {
                    code: "invalid_message".to_string(),
                    message: format!("invalid JSON envelope: {err}"),
                });
                continue;
            }
        };

        match envelope {
            AgentToController::Register { mut device, token } => {
                if !state.master_token.verify(&token) {
                    let _ = tx.send(ControllerToAgent::Error {
                        code: "unauthorized".to_string(),
                        message: "invalid master token".to_string(),
                    });
                    break;
                }

                let id = device.device_id.clone();
                if id.trim().is_empty() {
                    let _ = tx.send(ControllerToAgent::Error {
                        code: "invalid_device_id".to_string(),
                        message: "device_id must not be empty".to_string(),
                    });
                    continue;
                }

                device.online = true;
                device.last_seen_unix = unix_now();

                if let Err(err) = state.store.upsert_device(&device) {
                    warn!(device_id = %id, error = %err, "failed to persist device");
                    let _ = tx.send(ControllerToAgent::Error {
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

                let config = match state.store.get_network_config() {
                    Ok(cfg) => cfg,
                    Err(err) => {
                        warn!(error = %err, "failed to load network config for welcome");
                        let _ = tx.send(ControllerToAgent::Error {
                            code: "store_error".to_string(),
                            message: "failed to load network config".to_string(),
                        });
                        continue;
                    }
                };

                info!(device_id = %id, conn_id, "agent registered");
                let _ = tx.send(ControllerToAgent::Welcome {
                    protocol_version: PROTOCOL_VERSION,
                    device_id: id,
                    config,
                });
            }

            AgentToController::Heartbeat { mut device } => {
                let Some(registered_id) = device_id.as_deref() else {
                    let _ = tx.send(ControllerToAgent::Error {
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
                    let _ = tx.send(ControllerToAgent::Error {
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
                    let _ = tx.send(ControllerToAgent::Error {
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

                if !delivered {
                    let _ = tx.send(ControllerToAgent::Error {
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
                    let _ = tx.send(ControllerToAgent::Error {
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

                if !delivered {
                    let _ = tx.send(ControllerToAgent::Error {
                        code: "peer_offline".to_string(),
                        message: format!("target device '{to_device_id}' is offline"),
                    });
                }
            }

            AgentToController::LinkReport { links } => {
                state.upsert_links(links).await;
            }

            AgentToController::FileProxyResponse {
                request_id,
                ok,
                error,
                data,
            } => {
                let Some(registered_id) = device_id.as_deref() else {
                    let _ = tx.send(ControllerToAgent::Error {
                        code: "not_registered".to_string(),
                        message: "send register before file_proxy_response".to_string(),
                    });
                    continue;
                };
                state.resolve_file_proxy_response_for_device(
                    registered_id,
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
            info!(device_id = %id, conn_id, "agent disconnected");
        }
    }

    drop(tx);
    let _ = writer.await;
}
