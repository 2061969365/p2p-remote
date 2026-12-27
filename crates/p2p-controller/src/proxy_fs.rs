//! Opt-in emergency file-proxy REST endpoints (`/api/v1/proxy-fs/*`).
//!
//! Strictly gated behind `NetworkConfig::allow_file_proxy == true` (default `false`).
//! Streams `64 KiB` chunks strictly in memory over the agent control WebSocket with zero
//! controller disk writes. Power actions are unconditionally forbidden.

use std::collections::HashSet;
use std::time::Duration;

use axum::body::{to_bytes, Body, Bytes};
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use futures_util::{stream, StreamExt};
use p2p_proto::{RpcData, RpcOp};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::api::{internal_error, unauthorized, TokenQuery};
use crate::auth::is_authorized;
use crate::state::{AppState, ProxyError};

/// Chunk size used for in-memory streaming over the emergency file proxy (64 KiB).
pub const PROXY_CHUNK_SIZE: usize = 64 * 1024;

/// Maximum upload size accepted by `/api/v1/proxy-fs/upload` (128 MiB).
pub const MAX_UPLOAD_BYTES: usize = 128 * 1024 * 1024;

const PROXY_OP_TIMEOUT: Duration = Duration::from_secs(30);

const USER_SHORTCUT_FOLDERS: &[(&str, &str, &str)] = &[
    ("Downloads", "Downloads", "downloads"),
    ("Desktop", "Desktop", "desktop"),
    ("Documents", "Documents", "documents"),
    ("Pictures", "Pictures", "pictures"),
    ("Videos", "Videos", "videos"),
    ("Music", "Music", "music"),
];

#[derive(Debug, Deserialize)]
pub struct DeviceQuery {
    pub device: String,
    pub token: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct DevicePathQuery {
    pub device: String,
    pub path: String,
    pub token: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ProxyMkdirRequest {
    pub device: String,
    pub path: String,
}

#[derive(Debug, Deserialize)]
pub struct ProxyRenameRequest {
    pub device: String,
    pub from: String,
    pub to: String,
}

#[derive(Debug, Deserialize)]
pub struct ProxyDeleteRequest {
    pub device: String,
    pub path: String,
    #[serde(default)]
    pub recursive: bool,
}

#[derive(Debug, Deserialize)]
struct UploadJsonBody {
    data_b64: String,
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

fn api_err(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "ok": false, "error": msg.into() }))).into_response()
}

fn ensure_file_proxy_enabled(state: &AppState) -> Result<(), Response> {
    let cfg = match state.store.get_network_config() {
        Ok(cfg) => cfg,
        Err(err) => return Err(internal_error(err.to_string())),
    };
    if !cfg.allow_file_proxy {
        return Err((
            StatusCode::FORBIDDEN,
            Json(json!({
                "ok": false,
                "error": "file_proxy_disabled",
                "message": "应急文件代理默认关闭，请在「组网与映射」中手动开启",
            })),
        )
            .into_response());
    }
    Ok(())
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
        || lower.contains("disabled")
        || lower.contains("forbidden")
        || lower.contains("permission denied")
        || lower.contains("refusing to delete filesystem root")
    {
        StatusCode::FORBIDDEN
    } else {
        StatusCode::BAD_GATEWAY
    }
}

fn proxy_err_status_and_msg(err: ProxyError) -> (StatusCode, String) {
    match err {
        ProxyError::PowerActionForbidden => (StatusCode::FORBIDDEN, err.to_string()),
        ProxyError::Timeout => (StatusCode::GATEWAY_TIMEOUT, err.to_string()),
        ProxyError::AgentOffline(_) | ProxyError::Canceled => {
            (StatusCode::BAD_GATEWAY, err.to_string())
        }
        ProxyError::Remote(msg) => (classify_rpc_message(&msg), msg),
    }
}

fn proxy_err_response(err: ProxyError) -> Response {
    let (status, msg) = proxy_err_status_and_msg(err);
    api_err(status, msg)
}

fn head_error_response(resp: Response) -> Response {
    let (parts, _) = resp.into_parts();
    Response::from_parts(parts, Body::empty())
}

fn parse_ascii_u64(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u64>().ok()
}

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

fn build_download_response(plan: &DownloadPlan, body: Body) -> Response {
    let mut builder = Response::builder()
        .status(plan.status)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, plan.len.to_string())
        .header(header::ETAG, &plan.etag)
        .header(header::CONTENT_DISPOSITION, &plan.disposition);

    if plan.is_range {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {}-{}/{}", plan.start, plan.end, plan.total_size),
        );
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
        let payload = json!({
            "ok": false,
            "error": "range not satisfiable",
        })
        .to_string();
        builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(payload))
            .unwrap_or_else(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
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

fn push_unique_shortcut(
    shortcuts: &mut Vec<FsShortcut>,
    seen: &mut HashSet<String>,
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

async fn probe_dir_shortcut(
    state: &AppState,
    device: &str,
    path: String,
    label: &str,
    kind: &'static str,
) -> Option<FsShortcut> {
    match state
        .send_file_proxy_request(device, RpcOp::Stat { path }, PROXY_OP_TIMEOUT)
        .await
    {
        Ok(RpcData::FileStat { entry }) if entry.is_dir => Some(FsShortcut {
            label: label.to_string(),
            path: entry.path,
            kind,
        }),
        _ => None,
    }
}

async fn probe_windows_home_shortcuts(
    state: &AppState,
    device: &str,
    home: &str,
    shortcuts: &mut Vec<FsShortcut>,
    seen: &mut HashSet<String>,
) -> bool {
    let before = shortcuts.len();
    if let Some(sc) = probe_dir_shortcut(state, device, home.to_string(), "Home", "home").await {
        push_unique_shortcut(shortcuts, seen, sc, true);
    } else {
        return false;
    }
    for (folder, label, kind) in USER_SHORTCUT_FOLDERS {
        let candidate = join_windows_path(home, folder);
        if let Some(sc) = probe_dir_shortcut(state, device, candidate, label, kind).await {
            push_unique_shortcut(shortcuts, seen, sc, true);
        }
    }
    shortcuts.len() > before
}

async fn prepare_download(
    state: &AppState,
    q: &DevicePathQuery,
    headers: &HeaderMap,
    is_head: bool,
) -> Result<DownloadPlan, Response> {
    let entry = match state
        .send_file_proxy_request(
            &q.device,
            RpcOp::Stat {
                path: q.path.clone(),
            },
            PROXY_OP_TIMEOUT,
        )
        .await
    {
        Ok(RpcData::FileStat { entry }) => entry,
        Ok(_) => {
            let resp = api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response");
            return Err(if is_head {
                head_error_response(resp)
            } else {
                resp
            });
        }
        Err(err) => {
            let resp = proxy_err_response(err);
            return Err(if is_head {
                head_error_response(resp)
            } else {
                resp
            });
        }
    };

    if entry.is_dir {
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

    if let Some(range_hv) = headers.get(header::RANGE) {
        let Some((start, end)) = range_hv
            .to_str()
            .ok()
            .and_then(|raw| parse_byte_range(raw, total_size))
        else {
            return Err(range_not_satisfiable_response(total_size, &etag, is_head));
        };
        Ok(DownloadPlan {
            status: StatusCode::PARTIAL_CONTENT,
            start,
            end,
            len: end.saturating_sub(start).saturating_add(1),
            total_size,
            is_range: true,
            etag,
            disposition,
        })
    } else {
        Ok(DownloadPlan {
            status: StatusCode::OK,
            start: 0,
            end: total_size.saturating_sub(1),
            len: total_size,
            total_size,
            is_range: false,
            etag,
            disposition,
        })
    }
}

/// `GET /api/v1/proxy-fs/roots?device=<id>`
pub async fn proxy_fs_roots(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<DeviceQuery>,
) -> Response {
    if !is_authorized(&state, &headers, q.token.as_deref()) {
        return unauthorized();
    }
    if let Err(resp) = ensure_file_proxy_enabled(&state) {
        return resp;
    }

    match state
        .send_file_proxy_request(&q.device, RpcOp::ListRoots, PROXY_OP_TIMEOUT)
        .await
    {
        Ok(RpcData::Roots { roots }) => Json(json!({ "ok": true, "roots": roots })).into_response(),
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(err) => proxy_err_response(err),
    }
}

/// `GET /api/v1/proxy-fs/shortcuts?device=<id>`
pub async fn proxy_fs_shortcuts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<DeviceQuery>,
) -> Response {
    if !is_authorized(&state, &headers, q.token.as_deref()) {
        return unauthorized();
    }
    if let Err(resp) = ensure_file_proxy_enabled(&state) {
        return resp;
    }

    let roots = match state
        .send_file_proxy_request(&q.device, RpcOp::ListRoots, PROXY_OP_TIMEOUT)
        .await
    {
        Ok(RpcData::Roots { roots }) => roots,
        Ok(_) => return api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(err) => return proxy_err_response(err),
    };

    let mut shortcuts = Vec::new();
    let mut seen = HashSet::new();

    if roots.iter().any(|r| is_windows_drive_root(r)) {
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
            if let Ok(RpcData::DirEntries { entries }) = state
                .send_file_proxy_request(
                    &q.device,
                    RpcOp::ListDir { path: users_dir },
                    PROXY_OP_TIMEOUT,
                )
                .await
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
                        &state,
                        &q.device,
                        &entry.path,
                        &mut shortcuts,
                        &mut seen,
                    )
                    .await;
                    if shortcuts.len() > start_len + 1 || probed_users >= 3 {
                        break;
                    }
                }
            }
        }
    }

    if roots.iter().any(|r| r == "/") {
        if let Some(sc) =
            probe_dir_shortcut(&state, &q.device, "/home".to_string(), "Home", "home").await
        {
            push_unique_shortcut(&mut shortcuts, &mut seen, sc, false);
            if let Ok(RpcData::DirEntries { entries }) = state
                .send_file_proxy_request(
                    &q.device,
                    RpcOp::ListDir {
                        path: "/home".to_string(),
                    },
                    PROXY_OP_TIMEOUT,
                )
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
                        if let Some(sc) =
                            probe_dir_shortcut(&state, &q.device, candidate, label, kind).await
                        {
                            push_unique_shortcut(&mut shortcuts, &mut seen, sc, false);
                        }
                    }
                }
            }
        }
        if let Some(sc) =
            probe_dir_shortcut(&state, &q.device, "/root".to_string(), "root", "home").await
        {
            push_unique_shortcut(&mut shortcuts, &mut seen, sc, false);
        }
        if let Some(sc) =
            probe_dir_shortcut(&state, &q.device, "/tmp".to_string(), "tmp", "tmp").await
        {
            push_unique_shortcut(&mut shortcuts, &mut seen, sc, false);
        }
    }

    Json(json!({
        "ok": true,
        "roots": roots,
        "shortcuts": shortcuts,
    }))
    .into_response()
}

/// `GET /api/v1/proxy-fs/list?device=<id>&path=<p>`
pub async fn proxy_fs_list(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<DevicePathQuery>,
) -> Response {
    if !is_authorized(&state, &headers, q.token.as_deref()) {
        return unauthorized();
    }
    if let Err(resp) = ensure_file_proxy_enabled(&state) {
        return resp;
    }

    match state
        .send_file_proxy_request(&q.device, RpcOp::ListDir { path: q.path }, PROXY_OP_TIMEOUT)
        .await
    {
        Ok(RpcData::DirEntries { entries }) => {
            Json(json!({ "ok": true, "entries": entries })).into_response()
        }
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(err) => proxy_err_response(err),
    }
}

/// `GET /api/v1/proxy-fs/stat?device=<id>&path=<p>`
pub async fn proxy_fs_stat(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<DevicePathQuery>,
) -> Response {
    if !is_authorized(&state, &headers, q.token.as_deref()) {
        return unauthorized();
    }
    if let Err(resp) = ensure_file_proxy_enabled(&state) {
        return resp;
    }

    match state
        .send_file_proxy_request(&q.device, RpcOp::Stat { path: q.path }, PROXY_OP_TIMEOUT)
        .await
    {
        Ok(RpcData::FileStat { entry }) => {
            Json(json!({ "ok": true, "entry": entry })).into_response()
        }
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(err) => proxy_err_response(err),
    }
}

/// `HEAD /api/v1/proxy-fs/download?device=<id>&path=<p>`
pub async fn proxy_fs_download_head(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<DevicePathQuery>,
) -> Response {
    if !is_authorized(&state, &headers, q.token.as_deref()) {
        return head_error_response(unauthorized());
    }
    if let Err(resp) = ensure_file_proxy_enabled(&state) {
        return head_error_response(resp);
    }

    let plan = match prepare_download(&state, &q, &headers, true).await {
        Ok(plan) => plan,
        Err(resp) => return resp,
    };
    build_download_response(&plan, Body::empty())
}

/// `GET /api/v1/proxy-fs/download?device=<id>&path=<p>`
///
/// Streams `64 KiB` chunks strictly in memory with zero controller disk writes.
pub async fn proxy_fs_download(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<DevicePathQuery>,
) -> Response {
    if !is_authorized(&state, &headers, q.token.as_deref()) {
        return unauthorized();
    }
    if let Err(resp) = ensure_file_proxy_enabled(&state) {
        return resp;
    }

    let plan = match prepare_download(&state, &q, &headers, false).await {
        Ok(plan) => plan,
        Err(resp) => return resp,
    };

    if plan.len == 0 {
        return build_download_response(&plan, Body::empty());
    }

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(8);
    let device = q.device;
    let path = q.path;
    let start = plan.start;
    let remaining_init = plan.len;

    tokio::spawn(async move {
        let mut offset = start;
        let mut remaining = remaining_init;
        while remaining > 0 {
            if tx.is_closed() {
                break;
            }
            let want = remaining.min(PROXY_CHUNK_SIZE as u64) as u32;
            match state
                .send_file_proxy_request(
                    &device,
                    RpcOp::ReadChunk {
                        path: path.clone(),
                        offset,
                        len: want,
                    },
                    PROXY_OP_TIMEOUT,
                )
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
                Err(err) => {
                    let _ = tx.send(Err(std::io::Error::other(err.to_string()))).await;
                    break;
                }
            }
        }
    });

    let body_stream = stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|item| (item, rx))
    });
    build_download_response(&plan, Body::from_stream(body_stream))
}

async fn write_single_chunk(
    state: &AppState,
    device: &str,
    path: &str,
    offset: u64,
    bytes: &[u8],
    truncate: bool,
    sha256_final: Option<String>,
) -> Result<(), (StatusCode, String)> {
    let expect_verify = sha256_final.is_some();
    match state
        .send_file_proxy_request(
            device,
            RpcOp::WriteChunk {
                path: path.to_string(),
                offset,
                data_b64: BASE64.encode(bytes),
                truncate,
                sha256_final,
            },
            PROXY_OP_TIMEOUT,
        )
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
        Err(err) => Err(proxy_err_status_and_msg(err)),
    }
}

/// `POST /api/v1/proxy-fs/upload?device=<id>&path=<p>`
///
/// Streams raw binary (`application/octet-stream`) or JSON `{ data_b64 }` in `64 KiB`
/// `WriteChunk` frames with final SHA-256 verification and zero controller disk writes.
pub async fn proxy_fs_upload(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<DevicePathQuery>,
    body: Body,
) -> Response {
    if !is_authorized(&state, &headers, q.token.as_deref()) {
        return unauthorized();
    }
    if let Err(resp) = ensure_file_proxy_enabled(&state) {
        return resp;
    }

    let is_json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.contains("application/json"));

    if is_json {
        let bytes = match to_bytes(body, MAX_UPLOAD_BYTES).await {
            Ok(b) => b,
            Err(e) => {
                return api_err(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    format!("upload body exceeded limit or failed: {e}"),
                );
            }
        };
        let parsed: UploadJsonBody = match serde_json::from_slice(&bytes) {
            Ok(p) => p,
            Err(e) => return api_err(StatusCode::BAD_REQUEST, format!("invalid JSON body: {e}")),
        };
        let payload = match BASE64.decode(parsed.data_b64.trim()) {
            Ok(b) => b,
            Err(e) => return api_err(StatusCode::BAD_REQUEST, format!("invalid base64: {e}")),
        };

        let expected_sha = hex::encode(Sha256::digest(&payload));
        let write_res = if payload.is_empty() {
            write_single_chunk(
                &state,
                &q.device,
                &q.path,
                0,
                &[],
                true,
                Some(expected_sha.clone()),
            )
            .await
        } else {
            let mut offset = 0usize;
            let mut res = Ok(());
            while offset < payload.len() {
                let end = (offset + PROXY_CHUNK_SIZE).min(payload.len());
                let is_first = offset == 0;
                let is_last = end == payload.len();
                res = write_single_chunk(
                    &state,
                    &q.device,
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

        return match write_res {
            Ok(()) => Json(json!({
                "ok": true,
                "bytes_written": payload.len(),
                "sha256": expected_sha,
            }))
            .into_response(),
            Err((status, msg)) => api_err(status, msg),
        };
    }

    // Raw binary streaming upload: keep only ~64 KiB buffered in RAM at a time.
    let mut data_stream = body.into_data_stream();
    let mut hasher = Sha256::new();
    let mut pending = Vec::with_capacity(PROXY_CHUNK_SIZE);
    let mut offset = 0u64;
    let mut total_bytes = 0usize;
    let mut write_err: Option<(StatusCode, String)> = None;

    while let Some(frame_res) = data_stream.next().await {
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
            let space = PROXY_CHUNK_SIZE.saturating_sub(pending.len());
            if space == 0 {
                if let Err(e) = write_single_chunk(
                    &state,
                    &q.device,
                    &q.path,
                    offset,
                    &pending,
                    offset == 0,
                    None,
                )
                .await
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
        return api_err(status, msg);
    }

    let expected_sha = hex::encode(hasher.finalize());
    match write_single_chunk(
        &state,
        &q.device,
        &q.path,
        offset,
        &pending,
        offset == 0,
        Some(expected_sha.clone()),
    )
    .await
    {
        Ok(()) => Json(json!({
            "ok": true,
            "bytes_written": total_bytes,
            "sha256": expected_sha,
        }))
        .into_response(),
        Err((status, msg)) => api_err(status, msg),
    }
}

/// `POST /api/v1/proxy-fs/mkdir`
pub async fn proxy_fs_mkdir(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    Json(req): Json<ProxyMkdirRequest>,
) -> Response {
    if !is_authorized(&state, &headers, query.token.as_deref()) {
        return unauthorized();
    }
    if let Err(resp) = ensure_file_proxy_enabled(&state) {
        return resp;
    }

    match state
        .send_file_proxy_request(
            &req.device,
            RpcOp::Mkdir { path: req.path },
            PROXY_OP_TIMEOUT,
        )
        .await
    {
        Ok(RpcData::Unit) => Json(json!({ "ok": true })).into_response(),
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(err) => proxy_err_response(err),
    }
}

/// `POST /api/v1/proxy-fs/rename`
pub async fn proxy_fs_rename(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    Json(req): Json<ProxyRenameRequest>,
) -> Response {
    if !is_authorized(&state, &headers, query.token.as_deref()) {
        return unauthorized();
    }
    if let Err(resp) = ensure_file_proxy_enabled(&state) {
        return resp;
    }

    match state
        .send_file_proxy_request(
            &req.device,
            RpcOp::Rename {
                from: req.from,
                to: req.to,
            },
            PROXY_OP_TIMEOUT,
        )
        .await
    {
        Ok(RpcData::Unit) => Json(json!({ "ok": true })).into_response(),
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(err) => proxy_err_response(err),
    }
}

/// `POST /api/v1/proxy-fs/delete`
pub async fn proxy_fs_delete(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    Json(req): Json<ProxyDeleteRequest>,
) -> Response {
    if !is_authorized(&state, &headers, query.token.as_deref()) {
        return unauthorized();
    }
    if let Err(resp) = ensure_file_proxy_enabled(&state) {
        return resp;
    }

    match state
        .send_file_proxy_request(
            &req.device,
            RpcOp::Delete {
                path: req.path,
                recursive: req.recursive,
            },
            PROXY_OP_TIMEOUT,
        )
        .await
    {
        Ok(RpcData::Unit) => Json(json!({ "ok": true })).into_response(),
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(err) => proxy_err_response(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_byte_range_handles_valid_and_invalid_inputs() {
        assert_eq!(parse_byte_range("bytes=0-65535", 100_000), Some((0, 65535)));
        assert_eq!(parse_byte_range("bytes=50-", 100), Some((50, 99)));
        assert_eq!(parse_byte_range("bytes=-128", 1000), Some((872, 999)));
        assert_eq!(parse_byte_range("bytes=0-0", 0), None);
        assert_eq!(parse_byte_range("bytes=100-", 100), None);
        assert_eq!(parse_byte_range("bytes=20-10", 100), None);
        assert_eq!(parse_byte_range("bytes=0-1,2-3", 100), None);
    }

    #[test]
    fn content_disposition_encodes_utf8_filename() {
        let disp = build_content_disposition("/tmp/测试 file.bin");
        assert!(disp.starts_with("attachment; filename="));
        assert!(disp.contains("filename*=UTF-8''%E6%B5%8B%E8%AF%95%20file.bin"));
    }
}
