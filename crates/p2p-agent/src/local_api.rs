//! Local loopback-only management API (`127.0.0.1:18800`) for `p2p-agent`.
//!
//! Proxies zero-relay File Manager and Power Control operations directly over
//! each peer's encrypted `CONTROL_RPC_RULE_IDX` tunnel stream (or locally when
//! targeting the agent's own `device_id`).

use std::sync::Arc;

use axum::body::{to_bytes, Body, Bytes};
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use futures_util::stream;
use futures_util::StreamExt;
use p2p_proto::{LinkStatus, NetworkMode, PowerActionKind, RpcData, RpcOp};
use p2p_rpc::{
    fs_server::handle_fs_op, power_server::handle_power_action, FsPolicy, PowerExecutor,
    PowerPolicy, RpcClient, RpcError, DEFAULT_CHUNK_SIZE,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tower_http::cors::{AllowOrigin, Any, CorsLayer};

use crate::session_manager::SessionManager;
use crate::ws_client::ControllerHandle;

/// Maximum upload size accepted by `/local-api/fs/upload` (128 MiB).
pub const MAX_UPLOAD_BYTES: usize = 128 * 1024 * 1024;

/// Non-Range downloads at or below this threshold are buffered so `x-content-sha256`
/// can be returned for integrity-checking callers (such as `run-matrix-e2e.py`).
/// Range requests and files larger than this stream chunks directly without buffering.
const SHA256_BUFFER_LIMIT: u64 = 2 * 1024 * 1024;

const X_CONTENT_SHA256: HeaderName = HeaderName::from_static("x-content-sha256");

const USER_SHORTCUT_FOLDERS: &[(&str, &str, &str)] = &[
    ("Downloads", "Downloads", "downloads"),
    ("Desktop", "Desktop", "desktop"),
    ("Documents", "Documents", "documents"),
    ("Pictures", "Pictures", "pictures"),
    ("Videos", "Videos", "videos"),
    ("Music", "Music", "music"),
];

/// Shared Axum state for the loopback management API.
#[derive(Clone)]
pub struct LocalApiState {
    pub manager: Arc<SessionManager>,
    pub controller: Option<ControllerHandle>,
}

/// Build the Axum router for `/local-api/*`.
pub fn build_local_api_router(state: LocalApiState) -> Router {
    let allowed_controller_origin = extract_origin(&state.manager.config().controller_url);
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(
            move |origin: &HeaderValue, _parts: &Parts| {
                let Ok(raw) = origin.to_str() else {
                    return false;
                };
                is_allowed_origin(raw, allowed_controller_origin.as_deref())
            },
        ))
        .allow_methods(Any)
        .allow_headers(Any)
        .expose_headers([
            header::CONTENT_LENGTH,
            header::CONTENT_RANGE,
            header::ACCEPT_RANGES,
            header::CONTENT_DISPOSITION,
            header::ETAG,
            X_CONTENT_SHA256,
        ]);

    let upload_route = post(fs_upload).layer(DefaultBodyLimit::max(MAX_UPLOAD_BYTES));

    Router::new()
        .route("/local-api/status", get(get_status))
        .route("/local-api/reconnect", post(post_reconnect))
        .route("/local-api/fs/roots", get(fs_roots))
        .route("/local-api/fs/shortcuts", get(fs_shortcuts))
        .route("/local-api/fs/list", get(fs_list))
        .route("/local-api/fs/stat", get(fs_stat))
        .route(
            "/local-api/fs/download",
            get(fs_download).head(fs_download_head),
        )
        .route("/local-api/fs/upload", upload_route)
        .route("/local-api/fs/mkdir", post(fs_mkdir))
        .route("/local-api/fs/rename", post(fs_rename))
        .route("/local-api/fs/delete", post(fs_delete))
        .route("/local-api/power", post(post_power))
        .layer(cors)
        .with_state(state)
}

/// Extract normalized `scheme://host[:port]` origin from a URL string.
fn extract_origin(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let (scheme, rest) = trimmed.split_once("://")?;
    let scheme_lower = scheme.to_ascii_lowercase();
    if scheme_lower != "http" && scheme_lower != "https" {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?.trim();
    if authority.is_empty() {
        return None;
    }
    Some(format!(
        "{scheme_lower}://{}",
        authority.to_ascii_lowercase()
    ))
}

/// Return true if `origin` matches the configured controller origin or a loopback origin.
fn is_allowed_origin(origin: &str, controller_origin: Option<&str>) -> bool {
    let Some(normalized) = extract_origin(origin) else {
        return false;
    };
    if let Some(ctrl) = controller_origin {
        if normalized == ctrl {
            return true;
        }
    }
    is_loopback_origin(&normalized)
}

fn is_loopback_origin(normalized_origin: &str) -> bool {
    let Some((_, authority)) = normalized_origin.split_once("://") else {
        return false;
    };
    let host = if let Some(rest) = authority.strip_prefix('[') {
        let Some((v6_host, after_bracket)) = rest.split_once(']') else {
            return false;
        };
        if !after_bracket.is_empty() {
            let Some(port) = after_bracket.strip_prefix(':') else {
                return false;
            };
            if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
                return false;
            }
        }
        v6_host
    } else if let Some((h, port)) = authority.rsplit_once(':') {
        if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        h
    } else {
        authority
    };
    matches!(host, "127.0.0.1" | "localhost" | "::1")
}

/// Build an RFC 5987 `Content-Disposition` header value with ASCII fallback and UTF-8 name.
fn build_content_disposition(raw_path: &str) -> String {
    let base = raw_path
        .rsplit(['/', '\\'])
        .find(|seg| !seg.is_empty())
        .unwrap_or("download");
    let ascii_fallback: String = base
        .chars()
        .map(|c| {
            if c.is_ascii()
                && !c.is_ascii_control()
                && c != '"'
                && c != '\\'
                && c != ';'
                && c != '\r'
                && c != '\n'
            {
                c
            } else {
                '_'
            }
        })
        .collect();
    let fallback = if ascii_fallback.trim().is_empty() {
        "download".to_string()
    } else {
        ascii_fallback
    };

    let mut encoded = String::with_capacity(base.len());
    for byte in base.bytes() {
        let is_attr_char = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'!' | b'#' | b'$' | b'&' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'
            );
        if is_attr_char {
            encoded.push(byte as char);
        } else {
            encoded.push('%');
            encoded.push_str(&format!("{byte:02X}"));
        }
    }

    format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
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

fn classify_rpc_message(msg: &str) -> StatusCode {
    let lower = msg.to_ascii_lowercase();
    if lower.contains("confirm_token")
        || lower.contains("truncate")
        || lower.contains("must not be empty")
        || lower.contains("invalid json")
        || lower.contains("invalid base64")
        || lower.contains("invalid request")
        || lower.contains("is a directory")
        || lower.contains("not a regular file")
    {
        StatusCode::BAD_REQUEST
    } else if lower.contains("not found")
        || lower.contains("no such file")
        || lower.contains("cannot find")
        || lower.contains("os error 2")
        || lower.contains("os error 3")
    {
        StatusCode::NOT_FOUND
    } else if lower.contains("access denied")
        || lower.contains("outside allowed roots")
        || lower.contains("path traversal")
        || lower.contains("read-only")
        || lower.contains("disabled by policy")
        || lower.contains("permission denied")
        || lower.contains("refusing to delete filesystem root")
    {
        StatusCode::FORBIDDEN
    } else {
        StatusCode::BAD_GATEWAY
    }
}

fn rpc_err_response(err: RpcError) -> Response {
    match err {
        RpcError::Remote(msg) => {
            let status = classify_rpc_message(&msg);
            api_err(status, msg)
        }
        other => api_err(StatusCode::BAD_GATEWAY, other.to_string()),
    }
}

enum RpcTarget {
    Local {
        fs_policy: FsPolicy,
        power_policy: PowerPolicy,
        power_executor: Arc<dyn PowerExecutor>,
    },
    Remote(RpcClient),
}

impl RpcTarget {
    async fn call(&mut self, op: RpcOp) -> Result<RpcData, RpcError> {
        match self {
            RpcTarget::Local {
                fs_policy,
                power_policy,
                power_executor,
            } => {
                let res = match op {
                    RpcOp::PowerAction {
                        action,
                        delay_secs,
                        confirm_token,
                    } => handle_power_action(
                        power_policy,
                        power_executor.as_ref(),
                        action,
                        delay_secs,
                        &confirm_token,
                    )
                    .map(|result| RpcData::Power { result }),
                    other => match handle_fs_op(fs_policy, other).await {
                        Some(r) => r,
                        None => Err("unsupported RPC operation".to_string()),
                    },
                };
                res.map_err(RpcError::Remote)
            }
            RpcTarget::Remote(client) => client.call(op).await,
        }
    }

    async fn close(self) {
        if let RpcTarget::Remote(mut client) = self {
            client.close().await;
        }
    }
}

async fn open_rpc_target(state: &LocalApiState, peer: &str) -> Result<RpcTarget, Response> {
    if peer == state.manager.device_id() {
        let cfg = state.manager.config();
        return Ok(RpcTarget::Local {
            fs_policy: cfg.fs_policy(),
            power_policy: cfg.power_policy(),
            power_executor: state.manager.power_executor(),
        });
    }
    match state.manager.open_rpc_client(peer).await {
        Ok(client) => Ok(RpcTarget::Remote(client)),
        Err(e) => Err(api_err(StatusCode::BAD_GATEWAY, e.to_string())),
    }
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
        api_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "controller client not active",
        )
    }
}

#[derive(Debug, Serialize)]
struct FsShortcut {
    label: String,
    path: String,
    kind: &'static str,
}

#[derive(Debug)]
struct DownloadPlan {
    status: StatusCode,
    start: u64,
    end: u64,
    len: u64,
    total_size: u64,
    is_range: bool,
    etag: String,
    disposition: String,
}

fn parse_ascii_u64(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u64>().ok()
}

/// Parse a single HTTP byte `Range` header (`bytes=<start>-<end>`, `bytes=<start>-`,
/// or `bytes=-<suffix>`) against `total_size`, returning inclusive `(start, end)`.
/// Multi-range, malformed, zero-suffix, empty-file, or out-of-bounds ranges return `None`.
fn parse_byte_range(raw: &str, total_size: u64) -> Option<(u64, u64)> {
    if total_size == 0 {
        return None;
    }
    let trimmed = raw.trim();
    if trimmed.len() < 6 || !trimmed[..6].eq_ignore_ascii_case("bytes=") {
        return None;
    }
    let spec = trimmed[6..].trim();
    if spec.contains(',') {
        return None;
    }
    let (start_str, end_str) = spec.split_once('-')?;

    match (start_str.is_empty(), end_str.is_empty()) {
        (true, true) => None,
        (true, false) => {
            let suffix = parse_ascii_u64(end_str)?;
            if suffix == 0 {
                return None;
            }
            let start = total_size.saturating_sub(suffix);
            Some((start, total_size - 1))
        }
        (false, true) => {
            let start = parse_ascii_u64(start_str)?;
            if start >= total_size {
                return None;
            }
            Some((start, total_size - 1))
        }
        (false, false) => {
            let start = parse_ascii_u64(start_str)?;
            let end = parse_ascii_u64(end_str)?;
            if start >= total_size || start > end {
                return None;
            }
            Some((start, end.min(total_size - 1)))
        }
    }
}

fn is_windows_drive_root(root: &str) -> bool {
    let bytes = root.as_bytes();
    matches!(bytes, [drive, b':'] | [drive, b':', b'\\'] | [drive, b':', b'/'] if drive.is_ascii_alphabetic())
}

fn join_windows_path(base: &str, child: &str) -> String {
    let trimmed = base.trim_end_matches(['\\', '/']);
    format!("{trimmed}\\{child}")
}

fn build_download_response(plan: &DownloadPlan, sha256: Option<&str>, body: Body) -> Response {
    let content_len = plan.len;
    let mut builder = Response::builder()
        .status(plan.status)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, content_len.to_string())
        .header(header::ETAG, &plan.etag)
        .header(header::CONTENT_DISPOSITION, &plan.disposition);

    if plan.is_range {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {}-{}/{}", plan.start, plan.end, plan.total_size),
        );
    }
    if let Some(sha) = sha256 {
        builder = builder.header(X_CONTENT_SHA256, sha);
    }

    builder
        .body(body)
        .unwrap_or_else(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

fn range_not_satisfiable_response(total_size: u64, etag: &str, is_head: bool) -> Response {
    let builder = Response::builder()
        .status(StatusCode::RANGE_NOT_SATISFIABLE)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_RANGE, format!("bytes */{total_size}"))
        .header(header::ETAG, etag);

    if is_head {
        builder
            .body(Body::empty())
            .unwrap_or_else(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
    } else {
        let payload = serde_json::json!({
            "ok": false,
            "error": "range not satisfiable"
        })
        .to_string();
        builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(payload))
            .unwrap_or_else(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
    }
}

fn head_error_response(resp: Response) -> Response {
    let (parts, _) = resp.into_parts();
    Response::from_parts(parts, Body::empty())
}

async fn prepare_download(
    state: &LocalApiState,
    q: &PeerPathQuery,
    headers: &HeaderMap,
    is_head: bool,
) -> Result<(RpcTarget, DownloadPlan), Response> {
    let mut rpc = match open_rpc_target(state, &q.peer).await {
        Ok(c) => c,
        Err(resp) => {
            return Err(if is_head {
                head_error_response(resp)
            } else {
                resp
            })
        }
    };

    let entry = match rpc
        .call(RpcOp::Stat {
            path: q.path.clone(),
        })
        .await
    {
        Ok(RpcData::FileStat { entry }) => entry,
        Ok(_) => {
            rpc.close().await;
            let resp = api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response");
            return Err(if is_head {
                head_error_response(resp)
            } else {
                resp
            });
        }
        Err(e) => {
            rpc.close().await;
            let resp = rpc_err_response(e);
            return Err(if is_head {
                head_error_response(resp)
            } else {
                resp
            });
        }
    };

    if entry.is_dir {
        rpc.close().await;
        let resp = api_err(
            StatusCode::BAD_REQUEST,
            format!("'{}' is a directory", q.path),
        );
        return Err(if is_head {
            head_error_response(resp)
        } else {
            resp
        });
    }

    let total_size = entry.size;
    let etag = format!("\"{}-{}\"", entry.size, entry.modified_unix);
    let disposition = build_content_disposition(&q.path);

    let plan = if let Some(range_hv) = headers.get(header::RANGE) {
        let Some((start, end)) = range_hv
            .to_str()
            .ok()
            .and_then(|raw| parse_byte_range(raw, total_size))
        else {
            rpc.close().await;
            return Err(range_not_satisfiable_response(total_size, &etag, is_head));
        };
        DownloadPlan {
            status: StatusCode::PARTIAL_CONTENT,
            start,
            end,
            len: end.saturating_sub(start).saturating_add(1),
            total_size,
            is_range: true,
            etag,
            disposition,
        }
    } else {
        DownloadPlan {
            status: StatusCode::OK,
            start: 0,
            end: total_size.saturating_sub(1),
            len: total_size,
            total_size,
            is_range: false,
            etag,
            disposition,
        }
    };

    Ok((rpc, plan))
}

async fn probe_dir_shortcut(
    rpc: &mut RpcTarget,
    path: String,
    label: &str,
    kind: &'static str,
) -> Option<FsShortcut> {
    match rpc.call(RpcOp::Stat { path }).await {
        Ok(RpcData::FileStat { entry }) if entry.is_dir => Some(FsShortcut {
            label: label.to_string(),
            path: entry.path,
            kind,
        }),
        _ => None,
    }
}

fn push_unique_shortcut(
    shortcuts: &mut Vec<FsShortcut>,
    seen: &mut std::collections::HashSet<String>,
    sc: FsShortcut,
    case_insensitive: bool,
) {
    let key = if case_insensitive {
        sc.path.to_ascii_lowercase()
    } else {
        sc.path.clone()
    };
    if seen.insert(key) {
        shortcuts.push(sc);
    }
}

async fn probe_windows_home_shortcuts(
    rpc: &mut RpcTarget,
    home: &str,
    shortcuts: &mut Vec<FsShortcut>,
    seen: &mut std::collections::HashSet<String>,
) -> bool {
    let before = shortcuts.len();
    if let Some(sc) = probe_dir_shortcut(rpc, home.to_string(), "Home", "home").await {
        push_unique_shortcut(shortcuts, seen, sc, true);
    } else {
        return false;
    }
    for (folder, label, kind) in USER_SHORTCUT_FOLDERS {
        let candidate = join_windows_path(home, folder);
        if let Some(sc) = probe_dir_shortcut(rpc, candidate, label, kind).await {
            push_unique_shortcut(shortcuts, seen, sc, true);
        }
    }
    shortcuts.len() > before
}

async fn fs_shortcuts(State(state): State<LocalApiState>, Query(q): Query<PeerQuery>) -> Response {
    let is_local = q.peer == state.manager.device_id();
    let mut rpc = match open_rpc_target(&state, &q.peer).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };

    let roots = match rpc.call(RpcOp::ListRoots).await {
        Ok(RpcData::Roots { roots }) => roots,
        Ok(_) => {
            rpc.close().await;
            return api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response");
        }
        Err(e) => {
            rpc.close().await;
            return rpc_err_response(e);
        }
    };

    let mut shortcuts = Vec::new();
    let mut seen = std::collections::HashSet::new();

    if roots.iter().any(|r| is_windows_drive_root(r)) {
        let mut probed_profile = false;
        if is_local {
            if let Ok(profile) = std::env::var("USERPROFILE") {
                let profile = profile.trim();
                if !profile.is_empty() {
                    probed_profile =
                        probe_windows_home_shortcuts(&mut rpc, profile, &mut shortcuts, &mut seen)
                            .await;
                }
            }
        }

        if !probed_profile {
            let users_drive = roots
                .iter()
                .find(|r| {
                    r.as_bytes()
                        .first()
                        .is_some_and(|b| b.eq_ignore_ascii_case(&b'C'))
                        && is_windows_drive_root(r)
                })
                .or_else(|| roots.iter().find(|r| is_windows_drive_root(r)));

            if let Some(drive) = users_drive {
                let users_dir = join_windows_path(drive, "Users");
                if let Ok(RpcData::DirEntries { entries }) =
                    rpc.call(RpcOp::ListDir { path: users_dir }).await
                {
                    let mut probed_users = 0usize;
                    for entry in entries {
                        if !entry.is_dir {
                            continue;
                        }
                        let lower = entry.name.to_ascii_lowercase();
                        if matches!(
                            lower.as_str(),
                            "public" | "default" | "default user" | "all users" | "desktop.ini"
                        ) {
                            continue;
                        }
                        probed_users += 1;
                        let start_len = shortcuts.len();
                        let _ = probe_windows_home_shortcuts(
                            &mut rpc,
                            &entry.path,
                            &mut shortcuts,
                            &mut seen,
                        )
                        .await;
                        // Stop once we find a user profile with at least one standard folder,
                        // or after probing 3 candidate directories.
                        if shortcuts.len() > start_len + 1 || probed_users >= 3 {
                            break;
                        }
                    }
                }
            }
        }
    }

    if roots.iter().any(|r| r == "/") {
        if let Some(sc) = probe_dir_shortcut(&mut rpc, "/home".to_string(), "Home", "home").await {
            push_unique_shortcut(&mut shortcuts, &mut seen, sc, false);
            if let Ok(RpcData::DirEntries { entries }) = rpc
                .call(RpcOp::ListDir {
                    path: "/home".to_string(),
                })
                .await
            {
                if let Some(user_entry) = entries
                    .into_iter()
                    .find(|e| e.is_dir && !e.name.starts_with('.') && e.name != "lost+found")
                {
                    let user_home = user_entry.path.trim_end_matches('/').to_string();
                    push_unique_shortcut(
                        &mut shortcuts,
                        &mut seen,
                        FsShortcut {
                            label: user_entry.name,
                            path: user_home.clone(),
                            kind: "home",
                        },
                        false,
                    );
                    for (folder, label, kind) in USER_SHORTCUT_FOLDERS {
                        let candidate = format!("{user_home}/{folder}");
                        if let Some(sc) = probe_dir_shortcut(&mut rpc, candidate, label, kind).await
                        {
                            push_unique_shortcut(&mut shortcuts, &mut seen, sc, false);
                        }
                    }
                }
            }
        }
        if let Some(sc) = probe_dir_shortcut(&mut rpc, "/root".to_string(), "root", "home").await {
            push_unique_shortcut(&mut shortcuts, &mut seen, sc, false);
        }
        if let Some(sc) = probe_dir_shortcut(&mut rpc, "/tmp".to_string(), "tmp", "tmp").await {
            push_unique_shortcut(&mut shortcuts, &mut seen, sc, false);
        }
    }

    rpc.close().await;
    Json(serde_json::json!({
        "ok": true,
        "roots": roots,
        "shortcuts": shortcuts,
    }))
    .into_response()
}

async fn fs_roots(State(state): State<LocalApiState>, Query(q): Query<PeerQuery>) -> Response {
    let mut rpc = match open_rpc_target(&state, &q.peer).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    let res = rpc.call(RpcOp::ListRoots).await;
    rpc.close().await;
    match res {
        Ok(RpcData::Roots { roots }) => {
            Json(serde_json::json!({ "ok": true, "roots": roots })).into_response()
        }
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(e) => rpc_err_response(e),
    }
}

async fn fs_list(State(state): State<LocalApiState>, Query(q): Query<PeerPathQuery>) -> Response {
    let mut rpc = match open_rpc_target(&state, &q.peer).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    let res = rpc.call(RpcOp::ListDir { path: q.path }).await;
    rpc.close().await;
    match res {
        Ok(RpcData::DirEntries { entries }) => {
            Json(serde_json::json!({ "ok": true, "entries": entries })).into_response()
        }
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(e) => rpc_err_response(e),
    }
}

async fn fs_stat(State(state): State<LocalApiState>, Query(q): Query<PeerPathQuery>) -> Response {
    let mut rpc = match open_rpc_target(&state, &q.peer).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    let res = rpc.call(RpcOp::Stat { path: q.path }).await;
    rpc.close().await;
    match res {
        Ok(RpcData::FileStat { entry }) => {
            Json(serde_json::json!({ "ok": true, "entry": entry })).into_response()
        }
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(e) => rpc_err_response(e),
    }
}

async fn fs_download_head(
    State(state): State<LocalApiState>,
    Query(q): Query<PeerPathQuery>,
    headers: HeaderMap,
) -> Response {
    let (rpc, plan) = match prepare_download(&state, &q, &headers, true).await {
        Ok(res) => res,
        Err(resp) => return resp,
    };
    rpc.close().await;
    build_download_response(&plan, None, Body::empty())
}

async fn fs_download(
    State(state): State<LocalApiState>,
    Query(q): Query<PeerPathQuery>,
    headers: HeaderMap,
) -> Response {
    let (mut rpc, mut plan) = match prepare_download(&state, &q, &headers, false).await {
        Ok(res) => res,
        Err(resp) => return resp,
    };

    // Preserve `x-content-sha256` on small non-Range downloads (<= 2 MiB) for compatibility.
    if !plan.is_range && plan.total_size <= SHA256_BUFFER_LIMIT {
        if plan.total_size == 0 {
            rpc.close().await;
            let sha = hex::encode(Sha256::digest([]));
            return build_download_response(&plan, Some(&sha), Body::empty());
        }

        let mut content = Vec::with_capacity(plan.total_size as usize);
        let mut offset = 0u64;
        let err: Option<(StatusCode, String)> = loop {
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
                        Err(e) => {
                            break Some((
                                StatusCode::BAD_GATEWAY,
                                format!("invalid base64 chunk: {e}"),
                            ));
                        }
                    }
                    if eof {
                        break None;
                    }
                }
                Ok(_) => {
                    break Some((
                        StatusCode::BAD_GATEWAY,
                        "unexpected RPC response".to_string(),
                    ));
                }
                Err(RpcError::Remote(msg)) => {
                    let status = classify_rpc_message(&msg);
                    break Some((status, msg));
                }
                Err(e) => break Some((StatusCode::BAD_GATEWAY, e.to_string())),
            }
        };
        rpc.close().await;

        if let Some((status, msg)) = err {
            return api_err(status, msg);
        }

        plan.len = content.len() as u64;
        let sha = hex::encode(Sha256::digest(&content));
        return build_download_response(&plan, Some(&sha), Body::from(content));
    }

    // Stream Range requests and files > 2 MiB chunk-by-chunk with bounded memory.
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(8);
    let path = q.path.clone();
    let start = plan.start;
    let remaining_init = plan.len;

    tokio::spawn(async move {
        let mut offset = start;
        let mut remaining = remaining_init;
        while remaining > 0 {
            if tx.is_closed() {
                break;
            }
            let want = remaining.min(DEFAULT_CHUNK_SIZE as u64) as u32;
            match rpc
                .call(RpcOp::ReadChunk {
                    path: path.clone(),
                    offset,
                    len: want,
                })
                .await
            {
                Ok(RpcData::ChunkData { data_b64, eof, .. }) => {
                    let chunk = match BASE64.decode(&data_b64) {
                        Ok(bytes) => bytes,
                        Err(e) => {
                            let _ = tx
                                .send(Err(std::io::Error::new(
                                    std::io::ErrorKind::InvalidData,
                                    format!("invalid base64 chunk: {e}"),
                                )))
                                .await;
                            break;
                        }
                    };
                    if chunk.is_empty() {
                        let _ = tx
                            .send(Err(std::io::Error::new(
                                std::io::ErrorKind::UnexpectedEof,
                                "file shrunk during streaming download",
                            )))
                            .await;
                        break;
                    }
                    let take = (chunk.len() as u64).min(remaining) as usize;
                    offset = offset.saturating_add(take as u64);
                    remaining = remaining.saturating_sub(take as u64);
                    let payload = if take == chunk.len() {
                        Bytes::from(chunk)
                    } else {
                        Bytes::copy_from_slice(&chunk[..take])
                    };
                    if tx.send(Ok(payload)).await.is_err() {
                        break;
                    }
                    if eof && remaining > 0 {
                        let _ = tx
                            .send(Err(std::io::Error::new(
                                std::io::ErrorKind::UnexpectedEof,
                                "unexpected EOF during streaming download",
                            )))
                            .await;
                        break;
                    }
                }
                Ok(_) => {
                    let _ = tx
                        .send(Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            "unexpected RPC response",
                        )))
                        .await;
                    break;
                }
                Err(e) => {
                    let _ = tx.send(Err(std::io::Error::other(e.to_string()))).await;
                    break;
                }
            }
        }
        rpc.close().await;
    });

    let body_stream = stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    build_download_response(&plan, None, Body::from_stream(body_stream))
}

async fn write_single_chunk(
    rpc: &mut RpcTarget,
    path: &str,
    offset: u64,
    bytes: &[u8],
    truncate: bool,
    sha256_final: Option<String>,
) -> Result<(), (StatusCode, String)> {
    let expect_verify = sha256_final.is_some();
    match rpc
        .call(RpcOp::WriteChunk {
            path: path.to_string(),
            offset,
            data_b64: BASE64.encode(bytes),
            truncate,
            sha256_final,
        })
        .await
    {
        Ok(RpcData::WriteAck {
            sha256_verified, ..
        }) => {
            if expect_verify && sha256_verified != Some(true) {
                Err((
                    StatusCode::BAD_GATEWAY,
                    "SHA-256 verification failed".to_string(),
                ))
            } else {
                Ok(())
            }
        }
        Ok(_) => Err((
            StatusCode::BAD_GATEWAY,
            "unexpected RPC response".to_string(),
        )),
        Err(RpcError::Remote(msg)) => Err((classify_rpc_message(&msg), msg)),
        Err(e) => Err((StatusCode::BAD_GATEWAY, e.to_string())),
    }
}

async fn fs_upload(
    State(state): State<LocalApiState>,
    Query(q): Query<PeerPathQuery>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let is_json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("application/json"));

    let mut rpc = match open_rpc_target(&state, &q.peer).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };

    if is_json {
        let bytes = match to_bytes(body, MAX_UPLOAD_BYTES).await {
            Ok(b) => b,
            Err(e) => {
                rpc.close().await;
                return api_err(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    format!("upload body exceeded limit or failed: {e}"),
                );
            }
        };
        let parsed: UploadJsonBody = match serde_json::from_slice(&bytes) {
            Ok(p) => p,
            Err(e) => {
                rpc.close().await;
                return api_err(StatusCode::BAD_REQUEST, format!("invalid JSON body: {e}"));
            }
        };
        let payload = match BASE64.decode(parsed.data_b64.trim()) {
            Ok(b) => b,
            Err(e) => {
                rpc.close().await;
                return api_err(StatusCode::BAD_REQUEST, format!("invalid base64: {e}"));
            }
        };

        let expected_sha = hex::encode(Sha256::digest(&payload));
        let write_res = if payload.is_empty() {
            write_single_chunk(&mut rpc, &q.path, 0, &[], true, Some(expected_sha.clone())).await
        } else {
            let mut offset = 0usize;
            let mut res = Ok(());
            while offset < payload.len() {
                let end = (offset + DEFAULT_CHUNK_SIZE).min(payload.len());
                let is_first = offset == 0;
                let is_last = end == payload.len();
                res = write_single_chunk(
                    &mut rpc,
                    &q.path,
                    offset as u64,
                    &payload[offset..end],
                    is_first,
                    if is_last {
                        Some(expected_sha.clone())
                    } else {
                        None
                    },
                )
                .await;
                if res.is_err() {
                    break;
                }
                offset = end;
            }
            res
        };
        rpc.close().await;

        return match write_res {
            Ok(()) => Json(serde_json::json!({
                "ok": true,
                "bytes_written": payload.len(),
                "sha256": expected_sha,
            }))
            .into_response(),
            Err((status, msg)) => api_err(status, msg),
        };
    }

    // Raw binary streaming upload: keep only ~64 KiB buffered in RAM at a time.
    let mut stream = body.into_data_stream();
    let mut hasher = Sha256::new();
    let mut pending = Vec::with_capacity(DEFAULT_CHUNK_SIZE);
    let mut offset = 0u64;
    let mut total_bytes = 0usize;
    let mut write_err: Option<(StatusCode, String)> = None;

    while let Some(frame_res) = stream.next().await {
        let frame = match frame_res {
            Ok(f) => f,
            Err(e) => {
                write_err = Some((StatusCode::BAD_REQUEST, format!("stream read error: {e}")));
                break;
            }
        };
        if total_bytes.saturating_add(frame.len()) > MAX_UPLOAD_BYTES {
            write_err = Some((
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("upload exceeds maximum allowed size ({MAX_UPLOAD_BYTES} bytes)"),
            ));
            break;
        }
        total_bytes += frame.len();
        hasher.update(&frame);

        let mut slice = &frame[..];
        while !slice.is_empty() {
            let space = DEFAULT_CHUNK_SIZE.saturating_sub(pending.len());
            if space == 0 {
                // Buffer full AND more bytes remain, so this chunk is definitely not the last.
                if let Err(e) =
                    write_single_chunk(&mut rpc, &q.path, offset, &pending, offset == 0, None).await
                {
                    write_err = Some(e);
                    break;
                }
                offset = offset.saturating_add(pending.len() as u64);
                pending.clear();
                continue;
            }
            let take = space.min(slice.len());
            pending.extend_from_slice(&slice[..take]);
            slice = &slice[take..];
        }
        if write_err.is_some() {
            break;
        }
    }

    if let Some((status, msg)) = write_err {
        rpc.close().await;
        return api_err(status, msg);
    }

    let expected_sha = hex::encode(hasher.finalize());
    let final_res = write_single_chunk(
        &mut rpc,
        &q.path,
        offset,
        &pending,
        offset == 0,
        Some(expected_sha.clone()),
    )
    .await;
    rpc.close().await;

    match final_res {
        Ok(()) => Json(serde_json::json!({
            "ok": true,
            "bytes_written": total_bytes,
            "sha256": expected_sha,
        }))
        .into_response(),
        Err((status, msg)) => api_err(status, msg),
    }
}

async fn fs_mkdir(State(state): State<LocalApiState>, Json(req): Json<MkdirRequest>) -> Response {
    let mut rpc = match open_rpc_target(&state, &req.peer).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    let res = rpc.call(RpcOp::Mkdir { path: req.path }).await;
    rpc.close().await;
    match res {
        Ok(RpcData::Unit) => Json(serde_json::json!({ "ok": true })).into_response(),
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(e) => rpc_err_response(e),
    }
}

async fn fs_rename(State(state): State<LocalApiState>, Json(req): Json<RenameRequest>) -> Response {
    let mut rpc = match open_rpc_target(&state, &req.peer).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    let res = rpc
        .call(RpcOp::Rename {
            from: req.from,
            to: req.to,
        })
        .await;
    rpc.close().await;
    match res {
        Ok(RpcData::Unit) => Json(serde_json::json!({ "ok": true })).into_response(),
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(e) => rpc_err_response(e),
    }
}

async fn fs_delete(State(state): State<LocalApiState>, Json(req): Json<DeleteRequest>) -> Response {
    let mut rpc = match open_rpc_target(&state, &req.peer).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    let res = rpc
        .call(RpcOp::Delete {
            path: req.path,
            recursive: req.recursive,
        })
        .await;
    rpc.close().await;
    match res {
        Ok(RpcData::Unit) => Json(serde_json::json!({ "ok": true })).into_response(),
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(e) => rpc_err_response(e),
    }
}

async fn post_power(State(state): State<LocalApiState>, Json(req): Json<PowerRequest>) -> Response {
    let mut rpc = match open_rpc_target(&state, &req.peer).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };
    let res = rpc
        .call(RpcOp::PowerAction {
            action: req.action,
            delay_secs: req.delay_secs,
            confirm_token: req.confirm_token,
        })
        .await;
    rpc.close().await;
    match res {
        Ok(RpcData::Power { result }) => {
            Json(serde_json::json!({ "ok": true, "result": result })).into_response()
        }
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(e) => rpc_err_response(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_byte_range_handles_valid_and_invalid_inputs() {
        assert_eq!(parse_byte_range("bytes=0-65535", 100_000), Some((0, 65535)));
        assert_eq!(
            parse_byte_range("bytes=65536-131071", 131_072),
            Some((65536, 131_071))
        );
        assert_eq!(parse_byte_range("bytes=0-999999", 100), Some((0, 99)));
        assert_eq!(parse_byte_range("bytes=50-", 100), Some((50, 99)));
        assert_eq!(parse_byte_range("bytes=-128", 1000), Some((872, 999)));
        assert_eq!(parse_byte_range("bytes=-128", 50), Some((0, 49)));
        assert_eq!(parse_byte_range("Bytes=0-0", 1), Some((0, 0)));

        assert_eq!(parse_byte_range("bytes=0-0", 0), None);
        assert_eq!(parse_byte_range("bytes=-10", 0), None);
        assert_eq!(parse_byte_range("bytes=-0", 100), None);
        assert_eq!(parse_byte_range("bytes=100-", 100), None);
        assert_eq!(parse_byte_range("bytes=100-200", 100), None);
        assert_eq!(parse_byte_range("bytes=20-10", 100), None);
        assert_eq!(parse_byte_range("bytes=-", 100), None);
        assert_eq!(parse_byte_range("bytes=0-1,2-3", 100), None);
        assert_eq!(parse_byte_range("bytes=+0-10", 100), None);
        assert_eq!(parse_byte_range("items=0-10", 100), None);
    }

    #[test]
    fn windows_drive_root_detection() {
        assert!(is_windows_drive_root("C:\\"));
        assert!(is_windows_drive_root("d:/"));
        assert!(is_windows_drive_root("E:"));
        assert!(!is_windows_drive_root("/"));
        assert!(!is_windows_drive_root("C:\\Users"));
    }
}
