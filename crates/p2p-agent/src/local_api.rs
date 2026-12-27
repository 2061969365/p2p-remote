//! Local loopback-only management API (`127.0.0.1:18800`) for `p2p-agent`.
//!
//! Proxies zero-relay File Manager and Power Control operations directly over
//! each peer's encrypted `CONTROL_RPC_RULE_IDX` tunnel stream.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use p2p_proto::{LinkStatus, NetworkMode, PowerActionKind, RpcData, RpcOp};
use p2p_rpc::DEFAULT_CHUNK_SIZE;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tower_http::cors::{Any, CorsLayer};

use crate::session_manager::SessionManager;
use crate::ws_client::ControllerHandle;

/// Shared Axum state for the loopback management API.
#[derive(Clone)]
pub struct LocalApiState {
    pub manager: Arc<SessionManager>,
    pub controller: Option<ControllerHandle>,
}

/// Build the Axum router for `/local-api/*`.
pub fn build_local_api_router(state: LocalApiState) -> Router {
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods(Any)
        .allow_headers(Any);

    Router::new()
        .route("/local-api/status", get(get_status))
        .route("/local-api/reconnect", post(post_reconnect))
        .route("/local-api/fs/roots", get(fs_roots))
        .route("/local-api/fs/list", get(fs_list))
        .route("/local-api/fs/stat", get(fs_stat))
        .route("/local-api/fs/download", get(fs_download))
        .route("/local-api/fs/upload", post(fs_upload))
        .route("/local-api/fs/mkdir", post(fs_mkdir))
        .route("/local-api/fs/rename", post(fs_rename))
        .route("/local-api/fs/delete", post(fs_delete))
        .route("/local-api/power", post(post_power))
        .layer(cors)
        .with_state(state)
}

#[derive(Debug, Serialize)]
struct StatusSnapshot {
    device_id: String,
    device_name: String,
    controller_connected: bool,
    active_mode: NetworkMode,
    tun_active: bool,
    links: Vec<LinkStatus>,
}

#[derive(Debug, Deserialize)]
struct PeerQuery {
    peer: String,
}

#[derive(Debug, Deserialize)]
struct PeerPathQuery {
    peer: String,
    path: String,
}

#[derive(Debug, Deserialize)]
struct MkdirRequest {
    peer: String,
    path: String,
}

#[derive(Debug, Deserialize)]
struct RenameRequest {
    peer: String,
    from: String,
    to: String,
}

#[derive(Debug, Deserialize)]
struct DeleteRequest {
    peer: String,
    path: String,
    #[serde(default)]
    recursive: bool,
}

#[derive(Debug, Deserialize)]
struct PowerRequest {
    peer: String,
    action: PowerActionKind,
    #[serde(default)]
    delay_secs: u32,
    confirm_token: String,
}

#[derive(Debug, Deserialize)]
struct UploadJsonBody {
    data_b64: String,
}

fn api_err(status: StatusCode, msg: impl Into<String>) -> Response {
    (
        status,
        Json(serde_json::json!({ "ok": false, "error": msg.into() })),
    )
        .into_response()
}

async fn get_status(State(state): State<LocalApiState>) -> Json<StatusSnapshot> {
    let cfg = state.manager.network_config().await;
    let tun_active = state.manager.tun_active().await;
    let links = state.manager.link_statuses().await;
    let controller_connected = state
        .controller
        .as_ref()
        .is_some_and(ControllerHandle::is_connected);

    Json(StatusSnapshot {
        device_id: state.manager.device_id().to_string(),
        device_name: state.manager.config().device_name.clone(),
        controller_connected,
        active_mode: cfg.mode,
        tun_active,
        links,
    })
}

async fn post_reconnect(State(state): State<LocalApiState>) -> Response {
    if let Some(ctrl) = &state.controller {
        ctrl.trigger_reconnect();
        Json(serde_json::json!({ "ok": true, "reconnecting": true })).into_response()
    } else {
        Json(serde_json::json!({ "ok": false, "error": "controller client not active" }))
            .into_response()
    }
}

async fn fs_roots(State(state): State<LocalApiState>, Query(q): Query<PeerQuery>) -> Response {
    let mut rpc = match state.manager.open_rpc_client(&q.peer).await {
        Ok(c) => c,
        Err(e) => return api_err(StatusCode::BAD_GATEWAY, e.to_string()),
    };
    let res = rpc.list_roots().await;
    rpc.close().await;
    match res {
        Ok(roots) => Json(serde_json::json!({ "ok": true, "roots": roots })).into_response(),
        Err(e) => api_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

async fn fs_list(State(state): State<LocalApiState>, Query(q): Query<PeerPathQuery>) -> Response {
    let mut rpc = match state.manager.open_rpc_client(&q.peer).await {
        Ok(c) => c,
        Err(e) => return api_err(StatusCode::BAD_GATEWAY, e.to_string()),
    };
    let res = rpc.list_dir(&q.path).await;
    rpc.close().await;
    match res {
        Ok(entries) => Json(serde_json::json!({ "ok": true, "entries": entries })).into_response(),
        Err(e) => api_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

async fn fs_stat(State(state): State<LocalApiState>, Query(q): Query<PeerPathQuery>) -> Response {
    let mut rpc = match state.manager.open_rpc_client(&q.peer).await {
        Ok(c) => c,
        Err(e) => return api_err(StatusCode::BAD_GATEWAY, e.to_string()),
    };
    let res = rpc.stat(&q.path).await;
    rpc.close().await;
    match res {
        Ok(entry) => Json(serde_json::json!({ "ok": true, "entry": entry })).into_response(),
        Err(e) => api_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

async fn fs_download(
    State(state): State<LocalApiState>,
    Query(q): Query<PeerPathQuery>,
) -> Response {
    let mut rpc = match state.manager.open_rpc_client(&q.peer).await {
        Ok(c) => c,
        Err(e) => return api_err(StatusCode::BAD_GATEWAY, e.to_string()),
    };

    let mut content = Vec::new();
    let mut offset = 0u64;
    let err = loop {
        match rpc
            .call(RpcOp::ReadChunk {
                path: q.path.clone(),
                offset,
                len: DEFAULT_CHUNK_SIZE as u32,
            })
            .await
        {
            Ok(RpcData::ChunkData { data_b64, eof, .. }) => {
                match BASE64.decode(&data_b64) {
                    Ok(chunk) => {
                        offset = offset.saturating_add(chunk.len() as u64);
                        content.extend_from_slice(&chunk);
                    }
                    Err(e) => break Some(format!("invalid base64 chunk: {e}")),
                }
                if eof {
                    break None;
                }
            }
            Ok(_) => break Some("unexpected RPC response".to_string()),
            Err(e) => break Some(e.to_string()),
        }
    };
    rpc.close().await;

    if let Some(msg) = err {
        return api_err(StatusCode::BAD_GATEWAY, msg);
    }

    let sha = hex::encode(Sha256::digest(&content));
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            ("x-content-sha256".parse().unwrap(), sha),
        ],
        content,
    )
        .into_response()
}

async fn fs_upload(
    State(state): State<LocalApiState>,
    Query(q): Query<PeerPathQuery>,
    headers: axum::http::HeaderMap,
    body: Bytes,
) -> Response {
    let is_json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("application/json"));

    let payload: Vec<u8> = if is_json {
        let parsed: UploadJsonBody = match serde_json::from_slice(&body) {
            Ok(p) => p,
            Err(e) => return api_err(StatusCode::BAD_REQUEST, format!("invalid JSON body: {e}")),
        };
        match BASE64.decode(parsed.data_b64.trim()) {
            Ok(bytes) => bytes,
            Err(e) => return api_err(StatusCode::BAD_REQUEST, format!("invalid base64: {e}")),
        }
    } else {
        body.to_vec()
    };

    let mut rpc = match state.manager.open_rpc_client(&q.peer).await {
        Ok(c) => c,
        Err(e) => return api_err(StatusCode::BAD_GATEWAY, e.to_string()),
    };

    let expected_sha = hex::encode(Sha256::digest(&payload));
    let mut offset = 0usize;
    let err = if payload.is_empty() {
        match rpc
            .call(RpcOp::WriteChunk {
                path: q.path.clone(),
                offset: 0,
                data_b64: String::new(),
                truncate: true,
                sha256_final: Some(expected_sha.clone()),
            })
            .await
        {
            Ok(RpcData::WriteAck {
                sha256_verified: Some(true),
                ..
            }) => None,
            Ok(_) => Some("SHA-256 verification failed".to_string()),
            Err(e) => Some(e.to_string()),
        }
    } else {
        let mut out = None;
        while offset < payload.len() {
            let end = (offset + DEFAULT_CHUNK_SIZE).min(payload.len());
            let chunk = &payload[offset..end];
            let is_first = offset == 0;
            let is_last = end == payload.len();
            match rpc
                .call(RpcOp::WriteChunk {
                    path: q.path.clone(),
                    offset: offset as u64,
                    data_b64: BASE64.encode(chunk),
                    truncate: is_first,
                    sha256_final: if is_last {
                        Some(expected_sha.clone())
                    } else {
                        None
                    },
                })
                .await
            {
                Ok(RpcData::WriteAck {
                    sha256_verified, ..
                }) => {
                    if is_last && sha256_verified != Some(true) {
                        out = Some("SHA-256 verification failed".to_string());
                        break;
                    }
                }
                Ok(_) => {
                    out = Some("unexpected RPC response".to_string());
                    break;
                }
                Err(e) => {
                    out = Some(e.to_string());
                    break;
                }
            }
            offset = end;
        }
        out
    };
    rpc.close().await;

    if let Some(msg) = err {
        return api_err(StatusCode::BAD_GATEWAY, msg);
    }
    Json(serde_json::json!({
        "ok": true,
        "bytes_written": payload.len(),
        "sha256": expected_sha,
    }))
    .into_response()
}

async fn fs_mkdir(State(state): State<LocalApiState>, Json(req): Json<MkdirRequest>) -> Response {
    let mut rpc = match state.manager.open_rpc_client(&req.peer).await {
        Ok(c) => c,
        Err(e) => return api_err(StatusCode::BAD_GATEWAY, e.to_string()),
    };
    let res = rpc.mkdir(&req.path).await;
    rpc.close().await;
    match res {
        Ok(()) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(e) => api_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

async fn fs_rename(State(state): State<LocalApiState>, Json(req): Json<RenameRequest>) -> Response {
    let mut rpc = match state.manager.open_rpc_client(&req.peer).await {
        Ok(c) => c,
        Err(e) => return api_err(StatusCode::BAD_GATEWAY, e.to_string()),
    };
    let res = rpc.rename(&req.from, &req.to).await;
    rpc.close().await;
    match res {
        Ok(()) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(e) => api_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

async fn fs_delete(State(state): State<LocalApiState>, Json(req): Json<DeleteRequest>) -> Response {
    let mut rpc = match state.manager.open_rpc_client(&req.peer).await {
        Ok(c) => c,
        Err(e) => return api_err(StatusCode::BAD_GATEWAY, e.to_string()),
    };
    let res = rpc.delete(&req.path, req.recursive).await;
    rpc.close().await;
    match res {
        Ok(()) => Json(serde_json::json!({ "ok": true })).into_response(),
        Err(e) => api_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}

async fn post_power(State(state): State<LocalApiState>, Json(req): Json<PowerRequest>) -> Response {
    let mut rpc = match state.manager.open_rpc_client(&req.peer).await {
        Ok(c) => c,
        Err(e) => return api_err(StatusCode::BAD_GATEWAY, e.to_string()),
    };
    let res = rpc
        .power_action(req.action, req.delay_secs, &req.confirm_token)
        .await;
    rpc.close().await;
    match res {
        Ok(result) => Json(serde_json::json!({ "ok": true, "result": result })).into_response(),
        Err(e) => api_err(StatusCode::BAD_GATEWAY, e.to_string()),
    }
}
