use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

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
const ENDPOINT_BROADCAST_COOLDOWN: Duration = Duration::from_secs(3);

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

fn is_public_candidate_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            !(v4.is_private()
                || v4.is_loopback()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_multicast()
                || v4.is_broadcast())
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            // Require Global Unicast 2000::/3 (implicitly excludes loopback,
            // unspecified, multicast, link-local fe80::/10, ULA fc00::/7,
            // NAT64 64:ff9b::/96, and IPv4-mapped ::ffff:0:0/96).
            if (s[0] & 0xe000) != 0x2000 || v6.to_ipv4_mapped().is_some() {
                return false;
            }
            let is_nat64 = s[0] == 0x0064
                && s[1] == 0xff9b
                && s[2] == 0
                && s[3] == 0
                && s[4] == 0
                && s[5] == 0;
            let is_teredo = s[0] == 0x2001 && s[1] == 0x0000;
            let is_benchmarking = s[0] == 0x2001 && s[1] == 0x0002 && s[2] == 0x0000;
            let is_orchid = s[0] == 0x2001 && matches!(s[1] & 0xfff0, 0x0010 | 0x0020);
            let is_documentation = s[0] == 0x2001 && s[1] == 0x0db8;
            let is_6to4 = s[0] == 0x2002;
            !(is_nat64 || is_teredo || is_benchmarking || is_orchid || is_documentation || is_6to4)
        }
    }
}

/// Only the identity of a device's reachable endpoints matters for signaling.
/// Candidate order, ephemeral warm-pool ports, and `port_step` are intentionally
/// excluded so heartbeat churn does not amplify into ConfigPush broadcasts.
#[derive(Debug, Clone, PartialEq, Eq)]
struct EndpointFingerprint {
    nat_type: String,
    public_ips: Vec<IpAddr>,
    online: bool,
}

fn endpoint_fingerprint(device: &DeviceInfo) -> EndpointFingerprint {
    let mut ips = BTreeSet::new();
    for raw in device
        .ipv4_candidates
        .iter()
        .chain(device.ipv6_candidates.iter())
    {
        if let Ok(addr) = raw.trim().parse::<SocketAddr>() {
            if is_public_candidate_ip(addr.ip()) {
                ips.insert(addr.ip());
            }
        }
    }
    EndpointFingerprint {
        nat_type: device.nat_type.trim().to_string(),
        public_ips: ips.into_iter().collect(),
        online: device.online,
    }
}

fn endpoint_broadcast_allowed(
    last_broadcast: Option<Instant>,
    now: Instant,
    cooldown: Duration,
) -> bool {
    match last_broadcast {
        None => true,
        Some(last) => now.saturating_duration_since(last) >= cooldown,
    }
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
    let (tx, mut control_rx, mut proxy_rx, mut revoke_rx) = AgentSender::channel_pair_with_revoke();
    let mut writer_revoke_rx = revoke_rx.clone();

    let mut writer = tokio::spawn(async move {
        let mut ping_interval = tokio::time::interval(WS_PING_INTERVAL);
        ping_interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        ping_interval.tick().await; // skip immediate first tick

        loop {
            let next_msg = tokio::select! {
                biased;
                res = writer_revoke_rx.changed() => {
                    if res.is_err() || *writer_revoke_rx.borrow() {
                        let _ = ws_tx.send(Message::Close(None)).await;
                        break;
                    }
                    continue;
                }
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
    let mut last_endpoint_fingerprint: Option<EndpointFingerprint> = None;
    let mut last_endpoint_broadcast_at: Option<Instant> = None;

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
            res = revoke_rx.changed() => {
                if res.is_err() || *revoke_rx.borrow() {
                    debug!(conn_id, "agent websocket revoked; closing");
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

        if let Some(registered_id) = device_id.as_deref() {
            if !state.is_active_conn(registered_id, conn_id).await {
                let _ = tx.try_send(ControllerToAgent::Error {
                    code: "session_revoked".to_string(),
                    message: "connection is no longer active for this device".to_string(),
                });
                debug!(
                    conn_id,
                    device_id = %registered_id,
                    "rejecting frame from a revoked agent websocket"
                );
                break;
            }
        }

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

                if let Err(err) = state
                    .register_agent_with_device(&device, conn_id, tx.clone())
                    .await
                {
                    warn!(device_id = %id, error = %err, "failed to persist device");
                    let _ = tx.try_send(ControllerToAgent::Error {
                        code: "store_error".to_string(),
                        message: "failed to persist device".to_string(),
                    });
                    continue;
                }

                let previous_device = device_id.replace(id.clone());
                if let Some(prev) = previous_device {
                    if prev != id && state.unregister_agent(&prev, conn_id).await {
                        state.emit_event("devices");
                        state.broadcast_peer_endpoints_except(Some(&id)).await;
                    }
                }

                let (config, network_changed) =
                    state.ensure_device_in_network_members(&device).await;
                let stun_addr = state.stun_public_addr.clone();
                last_endpoint_fingerprint = Some(endpoint_fingerprint(&device));
                last_endpoint_broadcast_at = None;
                state.on_device_registered_for_update(&device).await;
                last_device_snapshot = Some(device);
                state.emit_event("devices");

                info!(device_id = %id, conn_id, network_changed, "agent registered");
                let _ = tx.try_send(ControllerToAgent::Welcome {
                    protocol_version: PROTOCOL_VERSION,
                    device_id: id,
                    config: config.clone(),
                    stun_addr,
                });
                if network_changed {
                    state.emit_event("network");
                    let _ = state.broadcast_config(&config).await;
                }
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
                match state.heartbeat_device_if_owner(&device, conn_id).await {
                    Ok(true) => {}
                    Ok(false) => {
                        let _ = tx.try_send(ControllerToAgent::Error {
                            code: "session_revoked".to_string(),
                            message: "connection is no longer active for this device".to_string(),
                        });
                        debug!(
                            device_id = %id,
                            conn_id,
                            "heartbeat rejected from a revoked agent websocket"
                        );
                        break;
                    }
                    Err(err) => {
                        warn!(device_id = %id, error = %err, "failed to update device heartbeat");
                    }
                }
                let endpoint_now = endpoint_fingerprint(&device);
                if last_endpoint_fingerprint.as_ref() != Some(&endpoint_now) {
                    let now = Instant::now();
                    if endpoint_broadcast_allowed(
                        last_endpoint_broadcast_at,
                        now,
                        ENDPOINT_BROADCAST_COOLDOWN,
                    ) {
                        last_endpoint_fingerprint = Some(endpoint_now);
                        last_endpoint_broadcast_at = Some(now);
                        state.broadcast_peer_endpoints_except(Some(&id)).await;
                    } else {
                        debug!(
                            device_id = %id,
                            "suppressing endpoint broadcast during per-device cooldown"
                        );
                    }
                }
                if device_snapshot_changed(last_device_snapshot.as_ref(), &device) {
                    last_device_snapshot = Some(device);
                    state.emit_event("devices");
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
                force_repunch,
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
                            force_repunch,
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
                            force_repunch: false,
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

            AgentToController::UpdateProgress {
                job_id,
                stage,
                progress_pct,
                downloaded_bytes,
                total_bytes,
                message,
                error,
                ..
            } => {
                let Some(registered_id) = device_id.as_deref() else {
                    let _ = tx.try_send(ControllerToAgent::Error {
                        code: "not_registered".to_string(),
                        message: "send register before update_progress".to_string(),
                    });
                    continue;
                };
                state
                    .apply_update_progress(
                        registered_id,
                        &job_id,
                        stage,
                        progress_pct,
                        downloaded_bytes,
                        total_bytes,
                        message,
                        error,
                    )
                    .await;
            }

            AgentToController::PowerControlResponse {
                request_id,
                ok,
                result,
                error,
            } => {
                let Some(registered_id) = device_id.as_deref() else {
                    let _ = tx.try_send(ControllerToAgent::Error {
                        code: "not_registered".to_string(),
                        message: "send register before power_control_response".to_string(),
                    });
                    continue;
                };
                state.resolve_power_control_response_for_device(
                    registered_id,
                    conn_id,
                    &request_id,
                    crate::state::PowerControlReply { ok, result, error },
                );
            }
        }
    }

    if let Some(id) = device_id {
        if state.unregister_agent(&id, conn_id).await {
            state.on_agent_disconnected_for_update(&id).await;
            state.emit_event("devices");
            let notified = state.broadcast_peer_endpoints_except(Some(&id)).await;
            info!(
                device_id = %id,
                conn_id,
                notified,
                "agent disconnected; offline state broadcast"
            );
        }
    }

    drop(tx);
    if tokio::time::timeout(Duration::from_millis(250), &mut writer)
        .await
        .is_err()
    {
        writer.abort();
        let _ = writer.await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use p2p_proto::{DeviceCapabilities, DeviceOs};

    fn test_device(nat: &str, ipv4: &[&str], ipv6: &[&str]) -> DeviceInfo {
        DeviceInfo {
            device_id: "dev".to_string(),
            name: "dev".to_string(),
            os: DeviceOs::Linux,
            arch: "x86_64".to_string(),
            version: "1".to_string(),
            online: true,
            nat_type: nat.to_string(),
            port_step: 1,
            ipv4_candidates: ipv4.iter().map(|s| s.to_string()).collect(),
            ipv6_candidates: ipv6.iter().map(|s| s.to_string()).collect(),
            virtual_ip: None,
            last_seen_unix: 10,
            capabilities: DeviceCapabilities::default(),
        }
    }

    #[test]
    fn endpoint_fingerprint_ignores_port_order_and_warm_pool_jitter() {
        let base = test_device(
            "Cone",
            &["203.0.113.10:40000", "203.0.113.11:40000"],
            &["[2606:4700:4700::10]:40000"],
        );
        let mut jittered = test_device(
            "Cone",
            &["203.0.113.11:31000", "203.0.113.10:32000"],
            &["[2606:4700:4700::10]:45000"],
        );
        jittered.port_step = 9;
        jittered.last_seen_unix = 999;
        assert_eq!(endpoint_fingerprint(&base), endpoint_fingerprint(&jittered));

        let private_only_churn = test_device(
            "Cone",
            &[
                "203.0.113.10:40000",
                "203.0.113.11:40000",
                "192.168.1.20:12000",
                "127.0.0.1:12001",
            ],
            &[
                "[2606:4700:4700::10]:40000",
                "[fe80::1]:1",
                "[2001:db8::10]:40000",
            ],
        );
        assert_eq!(
            endpoint_fingerprint(&base),
            endpoint_fingerprint(&private_only_churn)
        );

        let different_nat = test_device(
            "Symmetric",
            &["203.0.113.10:40000", "203.0.113.11:40000"],
            &["[2606:4700:4700::10]:40000"],
        );
        assert_ne!(
            endpoint_fingerprint(&base),
            endpoint_fingerprint(&different_nat)
        );

        let different_public_ip = test_device(
            "Cone",
            &["203.0.113.10:40000", "203.0.113.12:40000"],
            &["[2606:4700:4700::10]:40000"],
        );
        assert_ne!(
            endpoint_fingerprint(&base),
            endpoint_fingerprint(&different_public_ip)
        );

        let mut offline = base.clone();
        offline.online = false;
        assert_ne!(endpoint_fingerprint(&base), endpoint_fingerprint(&offline));
    }

    #[test]
    fn ipv6_candidate_filter_requires_global_unicast_and_excludes_special_ranges() {
        let allowed = [
            "2001:4860:4860::8888",
            "240e:390:1234::1",
            "2606:4700:4700::1111",
            "2001:2:1::1",
            "2001:30::1",
            "3fff::1",
        ];
        for raw in allowed {
            let ip: IpAddr = raw.parse().unwrap();
            assert!(
                is_public_candidate_ip(ip),
                "expected GUA IPv6 {raw} to be allowed"
            );
        }

        let rejected = [
            "::",
            "::1",
            "fe80::1",
            "fc00::1",
            "fd12:3456::1",
            "ff02::1",
            "1000::1",
            "4000::1",
            // Teredo 2001::/32
            "2001::1",
            "2001:0:4136:e378:8000:63bf:3fff:fdd2",
            // 6to4 2002::/16
            "2002:cb00:7101::1",
            // Documentation 2001:db8::/32
            "2001:db8::1",
            "2001:db8:ffff::42",
            // NAT64 64:ff9b::/96
            "64:ff9b::192.0.2.1",
            // Benchmarking 2001:2::/48
            "2001:2::1",
            "2001:2:0:ffff::1",
            // ORCHID 2001:10::/28 and 2001:20::/28
            "2001:10::1",
            "2001:1f:ffff::1",
            "2001:20::1",
            "2001:2f:ffff::1",
            // IPv4-mapped ::ffff:0:0/96
            "::ffff:203.0.113.10",
            "::ffff:192.168.1.1",
        ];
        for raw in rejected {
            let ip: IpAddr = raw.parse().unwrap();
            assert!(
                !is_public_candidate_ip(ip),
                "expected special/non-GUA IPv6 {raw} to be rejected"
            );
        }
    }

    #[test]
    fn endpoint_broadcast_cooldown_enforces_three_seconds() {
        let t0 = Instant::now();
        assert!(endpoint_broadcast_allowed(
            None,
            t0,
            ENDPOINT_BROADCAST_COOLDOWN
        ));
        assert!(!endpoint_broadcast_allowed(
            Some(t0),
            t0 + Duration::from_millis(1500),
            ENDPOINT_BROADCAST_COOLDOWN
        ));
        assert!(endpoint_broadcast_allowed(
            Some(t0),
            t0 + Duration::from_secs(3),
            ENDPOINT_BROADCAST_COOLDOWN
        ));
    }
}
