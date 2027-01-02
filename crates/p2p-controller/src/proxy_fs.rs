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
use p2p_proto::{FileEntry, RpcData, RpcOp};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::api::{unauthorized, TokenQuery};
use crate::auth::is_authorized;
use crate::state::{AppState, ProxyError};

/// Chunk size used for in-memory streaming uploads/default ops over the emergency file proxy (64 KiB).
pub const PROXY_CHUNK_SIZE: usize = 64 * 1024;

/// Chunk size and bounded read-ahead depth for streaming downloads (`4 MiB` lookahead).
const PROXY_STREAM_CHUNK_SIZE: usize = 512 * 1024;
const PROXY_STREAM_FIRST_CHUNK_SIZE: usize = 64 * 1024;
const PROXY_STREAM_SECOND_CHUNK_SIZE: usize = 256 * 1024;
const PROXY_STREAM_READ_AHEAD_CHUNKS: usize = 8;

fn progressive_proxy_chunk_size(chunk_index: usize) -> usize {
    match chunk_index {
        0 => PROXY_STREAM_FIRST_CHUNK_SIZE,
        1 => PROXY_STREAM_SECOND_CHUNK_SIZE,
        _ => PROXY_STREAM_CHUNK_SIZE,
    }
}

fn progressive_proxy_pipeline_depth(completed_chunks: usize, max_depth: usize) -> usize {
    match completed_chunks {
        0 => 2.min(max_depth),
        1 => 3.min(max_depth),
        _ => max_depth,
    }
}

const PROXY_STAT_CACHE_TTL: Duration = Duration::from_secs(5);
const PROXY_STAT_CACHE_MAX: usize = 256;

fn proxy_stat_cache() -> &'static std::sync::Mutex<
    std::collections::HashMap<(String, String), (std::time::Instant, FileEntry)>,
> {
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<
            std::collections::HashMap<(String, String), (std::time::Instant, FileEntry)>,
        >,
    > = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn proxy_stat_cache_get(device: &str, path: &str) -> Option<FileEntry> {
    let key = (device.to_string(), path.to_string());
    let guard = proxy_stat_cache().lock().ok()?;
    let (ts, entry) = guard.get(&key)?;
    if ts.elapsed() <= PROXY_STAT_CACHE_TTL {
        Some(entry.clone())
    } else {
        None
    }
}

fn proxy_stat_cache_put(device: &str, path: &str, entry: &FileEntry) {
    if let Ok(mut guard) = proxy_stat_cache().lock() {
        if guard.len() >= PROXY_STAT_CACHE_MAX {
            let now = std::time::Instant::now();
            guard.retain(|_, (ts, _)| now.saturating_duration_since(*ts) <= PROXY_STAT_CACHE_TTL);
            if guard.len() >= PROXY_STAT_CACHE_MAX {
                guard.clear();
            }
        }
        guard.insert(
            (device.to_string(), path.to_string()),
            (std::time::Instant::now(), entry.clone()),
        );
    }
}

fn proxy_stat_cache_invalidate(device: &str, path: &str) {
    if let Ok(mut guard) = proxy_stat_cache().lock() {
        guard.remove(&(device.to_string(), path.to_string()));
    }
}

const PROXY_THUMB_CACHE_MAX_BYTES: usize = 16 * 1024 * 1024;

type ProxyThumbCacheKey = (String, String, u64, u64, u32);

#[derive(Clone)]
struct CachedProxyThumb {
    mime: String,
    bytes: Bytes,
}

struct ProxyThumbLruCache {
    max_bytes: usize,
    total_bytes: usize,
    seq: u64,
    map: std::collections::HashMap<ProxyThumbCacheKey, (u64, CachedProxyThumb)>,
    order: std::collections::BTreeMap<u64, ProxyThumbCacheKey>,
}

impl ProxyThumbLruCache {
    fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            total_bytes: 0,
            seq: 0,
            map: std::collections::HashMap::new(),
            order: std::collections::BTreeMap::new(),
        }
    }

    fn get(&mut self, key: &ProxyThumbCacheKey) -> Option<CachedProxyThumb> {
        let entry = self.map.get_mut(key)?;
        self.order.remove(&entry.0);
        self.seq = self.seq.wrapping_add(1);
        entry.0 = self.seq;
        self.order.insert(self.seq, key.clone());
        Some(entry.1.clone())
    }

    fn put(&mut self, key: ProxyThumbCacheKey, value: CachedProxyThumb) {
        let len = value.bytes.len();
        if len > self.max_bytes {
            return;
        }
        if let Some((old_seq, old_val)) = self.map.remove(&key) {
            self.order.remove(&old_seq);
            self.total_bytes = self.total_bytes.saturating_sub(old_val.bytes.len());
        }
        while self.total_bytes.saturating_add(len) > self.max_bytes {
            let Some((_, oldest_key)) = self.order.pop_first() else {
                break;
            };
            if let Some((_, evicted)) = self.map.remove(&oldest_key) {
                self.total_bytes = self.total_bytes.saturating_sub(evicted.bytes.len());
            }
        }
        self.seq = self.seq.wrapping_add(1);
        self.order.insert(self.seq, key.clone());
        self.map.insert(key, (self.seq, value));
        self.total_bytes = self.total_bytes.saturating_add(len);
    }
}

fn proxy_thumb_cache() -> &'static std::sync::Mutex<ProxyThumbLruCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<ProxyThumbLruCache>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(ProxyThumbLruCache::new(PROXY_THUMB_CACHE_MAX_BYTES)))
}

fn proxy_thumb_semaphore() -> &'static tokio::sync::Semaphore {
    static SEM: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    SEM.get_or_init(|| tokio::sync::Semaphore::new(2))
}

fn clamp_thumb_dim(raw: Option<u32>) -> u32 {
    let d = raw.unwrap_or(160);
    if d == 0 {
        160
    } else {
        d.clamp(64, 320)
    }
}

/// Maximum upload size accepted by `/api/v1/proxy-fs/upload` (128 MiB).
pub const MAX_UPLOAD_BYTES: usize = 128 * 1024 * 1024;

/// Maximum JSON/base64 upload body size (16 MiB) to avoid large base64 RAM spikes.
pub const MAX_JSON_UPLOAD_BYTES: usize = 16 * 1024 * 1024;

const PROXY_OP_TIMEOUT: Duration = Duration::from_secs(30);

const USER_SHORTCUT_FOLDERS: &[(&str, &str, &str)] = &[
    ("Downloads", "Downloads", "downloads"),
    ("Desktop", "Desktop", "desktop"),
    ("Documents", "Documents", "documents"),
    ("Pictures", "Pictures", "pictures"),
    ("Videos", "Videos", "videos"),
    ("Music", "Music", "music"),
];

const ANDROID_SHORTCUT_FOLDERS: &[(&str, &str, &str)] = &[
    ("Download", "Download", "downloads"),
    ("DCIM", "DCIM", "pictures"),
    ("Pictures", "Pictures", "pictures"),
    ("Documents", "Documents", "documents"),
    ("Movies", "Movies", "videos"),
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
    #[serde(default)]
    pub inline: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct DeviceThumbQuery {
    pub device: String,
    pub path: String,
    #[serde(default)]
    pub w: Option<u32>,
    #[serde(default, rename = "v")]
    pub _v: Option<String>,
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
    inline: bool,
    etag: String,
    content_type: &'static str,
    disposition: String,
}

fn api_err(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "ok": false, "error": msg.into() }))).into_response()
}

fn ensure_file_proxy_enabled(state: &AppState) -> Result<(), Response> {
    if !state.is_file_proxy_enabled() {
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
        ProxyError::Backpressure(_) => (StatusCode::SERVICE_UNAVAILABLE, err.to_string()),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RangeParse {
    Satisfiable(u64, u64),
    Unsatisfiable,
    Ignore,
}

fn parse_byte_range(raw: &str, total_size: u64) -> RangeParse {
    let trimmed = raw.trim();
    if trimmed.len() < 6 || !trimmed[..6].eq_ignore_ascii_case("bytes=") {
        return RangeParse::Ignore;
    }
    let spec = trimmed[6..].trim();
    if spec.contains(',') {
        return RangeParse::Ignore;
    }
    let Some((start_str, end_str)) = spec.split_once('-') else {
        return RangeParse::Ignore;
    };

    match (start_str.is_empty(), end_str.is_empty()) {
        (true, true) => RangeParse::Ignore,
        (true, false) => {
            let Some(suffix) = parse_ascii_u64(end_str) else {
                return RangeParse::Ignore;
            };
            if suffix == 0 || total_size == 0 {
                return RangeParse::Unsatisfiable;
            }
            let start = total_size.saturating_sub(suffix);
            RangeParse::Satisfiable(start, total_size - 1)
        }
        (false, true) => {
            let Some(start) = parse_ascii_u64(start_str) else {
                return RangeParse::Ignore;
            };
            if total_size == 0 || start >= total_size {
                return RangeParse::Unsatisfiable;
            }
            RangeParse::Satisfiable(start, total_size - 1)
        }
        (false, false) => {
            let (Some(start), Some(end)) = (parse_ascii_u64(start_str), parse_ascii_u64(end_str))
            else {
                return RangeParse::Ignore;
            };
            if start > end {
                return RangeParse::Ignore;
            }
            if total_size == 0 || start >= total_size {
                return RangeParse::Unsatisfiable;
            }
            RangeParse::Satisfiable(start, end.min(total_size - 1))
        }
    }
}

fn strip_weak_etag_prefix(tag: &str) -> &str {
    let t = tag.trim();
    t.strip_prefix("W/")
        .or_else(|| t.strip_prefix("w/"))
        .unwrap_or(t)
        .trim()
}

fn if_range_matches_etag(if_range_raw: &str, current_etag: &str) -> bool {
    let candidate = strip_weak_etag_prefix(if_range_raw);
    let current = strip_weak_etag_prefix(current_etag);
    candidate.starts_with('"') && candidate.ends_with('"') && candidate == current
}

fn if_none_match_matches(headers: &HeaderMap, current_etag: &str) -> bool {
    let current = strip_weak_etag_prefix(current_etag);
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|raw| {
            raw.split(',').any(|part| {
                let trimmed = part.trim();
                trimmed == "*" || strip_weak_etag_prefix(trimmed) == current
            })
        })
}

fn is_document_or_text_mime(mime: &str) -> bool {
    let base = mime.split(';').next().unwrap_or(mime).trim();
    base.starts_with("text/")
        || matches!(
            base,
            "application/pdf"
                | "application/json"
                | "application/xml"
                | "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
                | "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
                | "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        )
}

fn parse_content_length_header(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
}

fn build_upload_temp_path(target_path: &str) -> Result<String, (StatusCode, String)> {
    let trimmed = target_path.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() || trimmed.len() != target_path.len() {
        return Err((
            StatusCode::BAD_REQUEST,
            "upload path must refer to a file, not a directory".to_string(),
        ));
    }
    let Some(sep_idx) = target_path.rfind(['/', '\\']) else {
        return Err((
            StatusCode::BAD_REQUEST,
            "upload path must be an absolute path".to_string(),
        ));
    };
    let sep = &target_path[sep_idx..=sep_idx];
    let dir = &target_path[..sep_idx];
    let mut rnd = [0u8; 8];
    rand::thread_rng().fill_bytes(&mut rnd);
    let suffix = hex::encode(rnd);
    if dir.is_empty() {
        Ok(format!("{sep}.p2p-upload-{suffix}.tmp"))
    } else {
        Ok(format!("{dir}{sep}.p2p-upload-{suffix}.tmp"))
    }
}

fn is_inline_flag(raw: Option<&str>) -> bool {
    raw.map(str::trim)
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

fn infer_mime_type(path: &str) -> &'static str {
    let file_name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let ext = file_name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "ogv" => "video/ogg",
        "ts" | "m2ts" | "mts" => "video/mp2t",
        "flv" | "f4v" => "video/x-flv",
        "wmv" => "video/x-ms-wmv",
        "asf" => "video/x-ms-asf",
        "rmvb" | "rm" => "application/vnd.rn-realmedia-vbr",
        "vob" | "mpg" | "mpeg" => "video/mpeg",
        "3gp" => "video/3gpp",
        "3g2" => "video/3gpp2",
        "mxf" => "application/mxf",
        "mp3" => "audio/mpeg",
        "m4a" => "audio/mp4",
        "aac" => "audio/aac",
        "ogg" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "wma" => "audio/x-ms-wma",
        "amr" => "audio/amr",
        "aiff" | "aif" => "audio/aiff",
        "ape" => "audio/x-ape",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "heic" | "heif" => "image/heic",
        "pdf" => "application/pdf",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "txt" | "md" | "json" | "log" | "toml" | "yaml" | "yml" | "csv" | "xml" | "js" | "mjs"
        | "rs" | "kt" | "py" | "css" | "html" | "sh" | "ps1" | "ini" | "conf" => {
            "text/plain; charset=utf-8"
        }
        _ => "application/octet-stream",
    }
}

fn build_content_disposition_with_mode(raw_path: &str, inline: bool) -> String {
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

    let kind = if inline { "inline" } else { "attachment" };
    format!("{kind}; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
}

#[cfg(test)]
fn build_content_disposition(raw_path: &str) -> String {
    build_content_disposition_with_mode(raw_path, false)
}

fn build_download_response(plan: &DownloadPlan, body: Body) -> Response {
    let cache_control = if plan.inline && is_document_or_text_mime(plan.content_type) {
        "no-store, no-transform"
    } else {
        "no-transform"
    };
    let mut builder = Response::builder()
        .status(plan.status)
        .header(header::CONTENT_TYPE, plan.content_type)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, plan.len.to_string())
        .header(header::ETAG, &plan.etag)
        .header(header::CONTENT_DISPOSITION, &plan.disposition)
        .header(header::CACHE_CONTROL, cache_control)
        .header("x-accel-buffering", "no");

    if plan.content_type == "image/svg+xml" || plan.content_type.starts_with("text/html") {
        builder = builder.header(header::CONTENT_SECURITY_POLICY, "sandbox");
    }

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

fn match_shortcut_entries(
    entries: &[FileEntry],
    folders: &[(&str, &str, &'static str)],
    case_insensitive: bool,
) -> Vec<FsShortcut> {
    let mut matched = Vec::new();
    for (folder, label, kind) in folders {
        if let Some(entry) = entries.iter().find(|e| {
            e.is_dir
                && if case_insensitive {
                    e.name.eq_ignore_ascii_case(folder)
                } else {
                    e.name == *folder
                }
        }) {
            matched.push(FsShortcut {
                label: (*label).to_string(),
                path: entry.path.clone(),
                kind,
            });
        }
    }
    matched
}

async fn list_dir_home_shortcuts(
    state: &AppState,
    device: &str,
    home: &str,
    case_insensitive: bool,
) -> Option<Vec<FsShortcut>> {
    let entries = match state
        .send_file_proxy_request(
            device,
            RpcOp::ListDir {
                path: home.to_string(),
            },
            PROXY_OP_TIMEOUT,
        )
        .await
    {
        Ok(RpcData::DirEntries { entries }) => entries,
        _ => return None,
    };

    Some(match_shortcut_entries(
        &entries,
        USER_SHORTCUT_FOLDERS,
        case_insensitive,
    ))
}

async fn prepare_download(
    state: &AppState,
    q: &DevicePathQuery,
    headers: &HeaderMap,
    is_head: bool,
) -> Result<DownloadPlan, Response> {
    let entry = if let Some(cached) = proxy_stat_cache_get(&q.device, &q.path) {
        cached
    } else {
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
        if !entry.is_dir && entry.size > 0 {
            proxy_stat_cache_put(&q.device, &q.path, &entry);
        }
        entry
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
    let inline = is_inline_flag(q.inline.as_deref());
    let content_type = if inline {
        infer_mime_type(&q.path)
    } else {
        "application/octet-stream"
    };
    let disposition = build_content_disposition_with_mode(&q.path, inline);

    let if_range_allows = headers
        .get(header::IF_RANGE)
        .and_then(|v| v.to_str().ok())
        .is_none_or(|raw| if_range_matches_etag(raw, &etag));

    if if_range_allows {
        if let Some(range_hv) = headers.get(header::RANGE) {
            match range_hv
                .to_str()
                .ok()
                .map(|raw| parse_byte_range(raw, total_size))
                .unwrap_or(RangeParse::Ignore)
            {
                RangeParse::Satisfiable(start, end) => {
                    return Ok(DownloadPlan {
                        status: StatusCode::PARTIAL_CONTENT,
                        start,
                        end,
                        len: end.saturating_sub(start).saturating_add(1),
                        total_size,
                        is_range: true,
                        inline,
                        etag,
                        content_type,
                        disposition,
                    });
                }
                RangeParse::Unsatisfiable => {
                    return Err(range_not_satisfiable_response(total_size, &etag, is_head));
                }
                RangeParse::Ignore => {}
            }
        }
    }

    Ok(DownloadPlan {
        status: StatusCode::OK,
        start: 0,
        end: total_size.saturating_sub(1),
        len: total_size,
        total_size,
        is_range: false,
        inline,
        etag,
        content_type,
        disposition,
    })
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
                let mut candidates: Vec<_> = entries
                    .into_iter()
                    .filter(|entry| {
                        entry.is_dir
                            && !matches!(
                                entry.name.to_ascii_lowercase().as_str(),
                                "public" | "default" | "default user" | "all users" | "desktop.ini"
                            )
                    })
                    .collect();
                // Prefer non-Administrator profiles first so an empty built-in profile does not win.
                candidates.sort_by_key(|e| e.name.eq_ignore_ascii_case("administrator"));

                let mut fallback: Option<(String, Vec<FsShortcut>)> = None;
                let mut chosen: Option<(String, Vec<FsShortcut>)> = None;
                for entry in candidates.into_iter().take(6) {
                    if let Some(found) =
                        list_dir_home_shortcuts(&state, &q.device, &entry.path, true).await
                    {
                        if !found.is_empty() {
                            chosen = Some((entry.path, found));
                            break;
                        }
                        if fallback.is_none() {
                            fallback = Some((entry.path, found));
                        }
                    }
                }
                if let Some((home_path, found)) = chosen.or(fallback) {
                    push_unique_shortcut(
                        &mut shortcuts,
                        &mut seen,
                        FsShortcut {
                            label: "Home".to_string(),
                            path: home_path,
                            kind: "home",
                        },
                        true,
                    );
                    for sc in found {
                        push_unique_shortcut(&mut shortcuts, &mut seen, sc, true);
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
                let mut fallback: Option<(String, String, Vec<FsShortcut>)> = None;
                let mut chosen: Option<(String, String, Vec<FsShortcut>)> = None;
                for user_entry in entries
                    .into_iter()
                    .filter(|e| e.is_dir && !e.name.starts_with('.') && e.name != "lost+found")
                    .take(6)
                {
                    let user_home = user_entry.path.trim_end_matches('/').to_string();
                    if let Some(found) =
                        list_dir_home_shortcuts(&state, &q.device, &user_home, false).await
                    {
                        if !found.is_empty() {
                            chosen = Some((user_entry.name, user_home, found));
                            break;
                        }
                        if fallback.is_none() {
                            fallback = Some((user_entry.name, user_home, found));
                        }
                    }
                }
                if let Some((label, user_home, found)) = chosen.or(fallback) {
                    push_unique_shortcut(
                        &mut shortcuts,
                        &mut seen,
                        FsShortcut {
                            label,
                            path: user_home,
                            kind: "home",
                        },
                        false,
                    );
                    for sc in found {
                        push_unique_shortcut(&mut shortcuts, &mut seen, sc, false);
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

    if let Some(android_root) = roots
        .iter()
        .find(|r| r.as_str() == "/storage/emulated/0")
        .or_else(|| roots.iter().find(|r| r.as_str() == "/sdcard"))
    {
        push_unique_shortcut(
            &mut shortcuts,
            &mut seen,
            FsShortcut {
                label: "Storage".to_string(),
                path: android_root.clone(),
                kind: "home",
            },
            false,
        );
        if let Ok(RpcData::DirEntries { entries }) = state
            .send_file_proxy_request(
                &q.device,
                RpcOp::ListDir {
                    path: android_root.clone(),
                },
                PROXY_OP_TIMEOUT,
            )
            .await
        {
            for sc in match_shortcut_entries(&entries, ANDROID_SHORTCUT_FOLDERS, true) {
                push_unique_shortcut(&mut shortcuts, &mut seen, sc, false);
            }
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

fn build_proxy_thumb_ok_response(mime: &str, etag: &str, bytes: Bytes) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CONTENT_LENGTH, bytes.len().to_string())
        .header(header::CACHE_CONTROL, "private, max-age=3600")
        .header(header::ETAG, etag)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::from(bytes))
        .unwrap_or_else(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

fn build_proxy_thumb_not_modified_response(etag: &str) -> Response {
    Response::builder()
        .status(StatusCode::NOT_MODIFIED)
        .header(header::CACHE_CONTROL, "private, max-age=3600")
        .header(header::ETAG, etag)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::empty())
        .unwrap_or_else(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

fn classify_proxy_thumb_err(err: ProxyError) -> Response {
    match err {
        ProxyError::Remote(msg) => {
            let lower = msg.to_ascii_lowercase();
            if lower.contains("thumbnail busy") {
                api_err(StatusCode::SERVICE_UNAVAILABLE, msg)
            } else if lower.contains("thumbnail unsupported") {
                api_err(StatusCode::UNSUPPORTED_MEDIA_TYPE, msg)
            } else if lower.contains("unknown variant")
                || lower.contains("unknown op")
                || lower.contains("unsupported rpc")
                || lower.contains("unsupported file proxy operation")
            {
                api_err(StatusCode::NOT_IMPLEMENTED, msg)
            } else {
                api_err(classify_rpc_message(&msg), msg)
            }
        }
        other => proxy_err_response(other),
    }
}

/// `GET /api/v1/proxy-fs/thumb?device=<id>&path=<p>&w=<dim>`
pub async fn proxy_fs_thumb(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<DeviceThumbQuery>,
) -> Response {
    if !is_authorized(&state, &headers, q.token.as_deref()) {
        return unauthorized();
    }
    if let Err(resp) = ensure_file_proxy_enabled(&state) {
        return resp;
    }

    // Critical backward-compat gate: never send RpcOp::Thumbnail over WebSocket to older agents
    // that do not advertise `capabilities.thumbnails == true` (prevents 30s WS timeouts).
    match state.store.get_device(&q.device) {
        Ok(Some(dev)) => {
            if !dev.capabilities.thumbnails {
                return api_err(
                    StatusCode::NOT_IMPLEMENTED,
                    "remote device does not support thumbnails",
                );
            }
        }
        Ok(None) => {
            if !state.has_live_ws(&q.device).await {
                return api_err(
                    StatusCode::BAD_GATEWAY,
                    format!("target device '{}' is offline", q.device),
                );
            }
            return api_err(
                StatusCode::NOT_IMPLEMENTED,
                "remote device does not support thumbnails",
            );
        }
        Err(e) => {
            return api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string());
        }
    }

    let max_dim = clamp_thumb_dim(q.w);

    // Fast path: stat cache hit -> check 304 / LRU cache before touching WS or semaphore.
    if let Some(entry) = proxy_stat_cache_get(&q.device, &q.path) {
        if entry.is_dir {
            return api_err(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "thumbnail unsupported: path is a directory",
            );
        }
        let etag = format!("\"thumb-{}-{}-{}\"", entry.size, entry.modified_unix, max_dim);
        if if_none_match_matches(&headers, &etag) {
            return build_proxy_thumb_not_modified_response(&etag);
        }
        let cache_key: ProxyThumbCacheKey = (
            q.device.clone(),
            q.path.clone(),
            entry.size,
            entry.modified_unix,
            max_dim,
        );
        if let Ok(mut guard) = proxy_thumb_cache().lock() {
            if let Some(hit) = guard.get(&cache_key) {
                return build_proxy_thumb_ok_response(&hit.mime, &etag, hit.bytes);
            }
        }
    }

    // Dedicated controller-side concurrency cap so thumbnails can never starve ListDir/ReadChunk.
    let Ok(_permit) = proxy_thumb_semaphore().try_acquire() else {
        return api_err(StatusCode::SERVICE_UNAVAILABLE, "thumbnail busy");
    };

    let entry = if let Some(cached) = proxy_stat_cache_get(&q.device, &q.path) {
        cached
    } else {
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
            Ok(_) => return api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
            Err(err) => return proxy_err_response(err),
        };
        if !entry.is_dir && entry.size > 0 {
            proxy_stat_cache_put(&q.device, &q.path, &entry);
        }
        entry
    };

    if entry.is_dir {
        return api_err(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "thumbnail unsupported: path is a directory",
        );
    }

    let etag = format!("\"thumb-{}-{}-{}\"", entry.size, entry.modified_unix, max_dim);
    if if_none_match_matches(&headers, &etag) {
        return build_proxy_thumb_not_modified_response(&etag);
    }

    let cache_key: ProxyThumbCacheKey = (
        q.device.clone(),
        q.path.clone(),
        entry.size,
        entry.modified_unix,
        max_dim,
    );
    if let Ok(mut guard) = proxy_thumb_cache().lock() {
        if let Some(hit) = guard.get(&cache_key) {
            return build_proxy_thumb_ok_response(&hit.mime, &etag, hit.bytes);
        }
    }

    match state
        .send_file_proxy_request(
            &q.device,
            RpcOp::Thumbnail {
                path: q.path.clone(),
                max_dim,
            },
            PROXY_OP_TIMEOUT,
        )
        .await
    {
        Ok(RpcData::Thumbnail { mime, data_b64, .. }) => {
            let bytes = match BASE64.decode(&data_b64) {
                Ok(b) => Bytes::from(b),
                Err(e) => {
                    return api_err(
                        StatusCode::BAD_GATEWAY,
                        format!("invalid base64 thumbnail: {e}"),
                    );
                }
            };
            let content_type = if mime.trim().is_empty() {
                "image/jpeg".to_string()
            } else {
                mime
            };
            if let Ok(mut guard) = proxy_thumb_cache().lock() {
                guard.put(
                    cache_key,
                    CachedProxyThumb {
                        mime: content_type.clone(),
                        bytes: bytes.clone(),
                    },
                );
            }
            build_proxy_thumb_ok_response(&content_type, &etag, bytes)
        }
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(err) => classify_proxy_thumb_err(err),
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

fn build_virtual_download_response(plan: &DownloadPlan, body: Body) -> Response {
    let cache_control = if plan.inline && is_document_or_text_mime(plan.content_type) {
        "no-store, no-transform"
    } else {
        "no-transform"
    };
    let mut builder = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, plan.content_type)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::ACCEPT_RANGES, "none")
        .header(header::CONTENT_DISPOSITION, &plan.disposition)
        .header(header::CACHE_CONTROL, cache_control)
        .header("x-accel-buffering", "no");
    if plan.content_type == "image/svg+xml" || plan.content_type.starts_with("text/html") {
        builder = builder.header(header::CONTENT_SECURITY_POLICY, "sandbox");
    }
    builder
        .body(body)
        .unwrap_or_else(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn cleanup_temp_file(state: &AppState, device: &str, temp_path: &str) {
    let _ = state
        .send_file_proxy_request(
            device,
            RpcOp::Delete {
                path: temp_path.to_string(),
                recursive: false,
            },
            PROXY_OP_TIMEOUT,
        )
        .await;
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

    // Probe zero-size files so Linux virtual files (`/proc/*`, `/sys/*`) stream chunked
    // without a bogus `Content-Length: 0`.
    if !plan.is_range && plan.total_size == 0 {
        let (first_chunk, first_eof) = match state
            .send_file_proxy_request(
                &q.device,
                RpcOp::ReadChunk {
                    path: q.path.clone(),
                    offset: 0,
                    len: PROXY_CHUNK_SIZE as u32,
                },
                PROXY_OP_TIMEOUT,
            )
            .await
        {
            Ok(RpcData::ChunkData { data_b64, eof, .. }) => match BASE64.decode(&data_b64) {
                Ok(bytes) => (bytes, eof),
                Err(e) => {
                    return api_err(
                        StatusCode::BAD_GATEWAY,
                        format!("invalid base64 chunk: {e}"),
                    )
                }
            },
            Ok(_) => return api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
            Err(err) => return proxy_err_response(err),
        };

        if first_chunk.is_empty() {
            return build_download_response(&plan, Body::empty());
        }

        let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(8);
        let device = q.device;
        let path = q.path;
        tokio::spawn(async move {
            let mut offset = first_chunk.len() as u64;
            if tx.send(Ok(Bytes::from(first_chunk))).await.is_err() || first_eof {
                return;
            }
            loop {
                let read_res = tokio::select! {
                    _ = tx.closed() => break,
                    res = state.send_file_proxy_request(
                        &device,
                        RpcOp::ReadChunk {
                            path: path.clone(),
                            offset,
                            len: PROXY_CHUNK_SIZE as u32,
                        },
                        PROXY_OP_TIMEOUT,
                    ) => res,
                };
                match read_res {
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
                            break;
                        }
                        offset = offset.saturating_add(chunk.len() as u64);
                        if tx.send(Ok(Bytes::from(chunk))).await.is_err() || eof {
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
        return build_virtual_download_response(&plan, Body::from_stream(body_stream));
    }

    if plan.len == 0 {
        return build_download_response(&plan, Body::empty());
    }

    let (tx, rx) =
        tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(PROXY_STREAM_READ_AHEAD_CHUNKS);
    let device = q.device;
    let path = q.path;
    let start = plan.start;
    let remaining_init = plan.len;

    tokio::spawn(async move {
        // Progressive pipeline: start with 1x 64 KiB ReadChunk for instant first-frame TTFB
        // and cheap MP4 header probes, then ramp 1 -> 2 -> 4 concurrent 512 KiB RPCs.
        const PIPELINE_DEPTH: usize = 4;
        let mut next_offset = start;
        let mut scheduled_remaining = remaining_init;
        let mut scheduled_chunks: usize = 0;
        let mut completed_chunks: usize = 0;
        let mut inflight: std::collections::VecDeque<(
            u32,
            tokio::task::JoinHandle<Result<RpcData, crate::state::ProxyError>>,
        )> = std::collections::VecDeque::with_capacity(PIPELINE_DEPTH);

        let spawn_next = |target_depth: usize,
                          next_offset: &mut u64,
                          scheduled_remaining: &mut u64,
                          scheduled_chunks: &mut usize,
                          inflight: &mut std::collections::VecDeque<(
            u32,
            tokio::task::JoinHandle<Result<RpcData, crate::state::ProxyError>>,
        )>| {
            while inflight.len() < target_depth && *scheduled_remaining > 0 {
                let chunk_cap = progressive_proxy_chunk_size(*scheduled_chunks) as u64;
                *scheduled_chunks = scheduled_chunks.saturating_add(1);
                let want = (*scheduled_remaining).min(chunk_cap) as u32;
                let req_offset = *next_offset;
                *next_offset = next_offset.saturating_add(want as u64);
                *scheduled_remaining = scheduled_remaining.saturating_sub(want as u64);

                let st = state.clone();
                let dev = device.clone();
                let p = path.clone();
                let handle = tokio::spawn(async move {
                    st.send_file_proxy_request(
                        &dev,
                        RpcOp::ReadChunk {
                            path: p,
                            offset: req_offset,
                            len: want,
                        },
                        PROXY_OP_TIMEOUT,
                    )
                    .await
                });
                inflight.push_back((want, handle));
            }
        };

        spawn_next(
            progressive_proxy_pipeline_depth(completed_chunks, PIPELINE_DEPTH),
            &mut next_offset,
            &mut scheduled_remaining,
            &mut scheduled_chunks,
            &mut inflight,
        );
        let mut remaining = remaining_init;

        while let Some((expected_len, mut handle)) = inflight.pop_front() {
            if completed_chunks > 0 {
                spawn_next(
                    progressive_proxy_pipeline_depth(completed_chunks, PIPELINE_DEPTH),
                    &mut next_offset,
                    &mut scheduled_remaining,
                    &mut scheduled_chunks,
                    &mut inflight,
                );
            }
            let join_res = tokio::select! {
                _ = tx.closed() => {
                    handle.abort();
                    break;
                }
                res = &mut handle => res,
            };
            let read_res = match join_res {
                Ok(res) => res,
                Err(e) => {
                    let _ = tx
                        .send(Err(std::io::Error::other(format!(
                            "chunk task failed: {e}"
                        ))))
                        .await;
                    break;
                }
            };
            match read_res {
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
                    let is_short_chunk = (take as u32) < expected_len && remaining > take as u64;
                    remaining = remaining.saturating_sub(take as u64);
                    let payload = if take == chunk.len() {
                        Bytes::from(chunk)
                    } else {
                        Bytes::copy_from_slice(&chunk[..take])
                    };
                    if tx.send(Ok(payload)).await.is_err() {
                        break;
                    }
                    if (eof || is_short_chunk) && remaining > 0 {
                        let _ = tx
                            .send(Err(std::io::Error::new(
                                std::io::ErrorKind::UnexpectedEof,
                                "unexpected EOF during streaming download",
                            )))
                            .await;
                        break;
                    }
                    completed_chunks = completed_chunks.saturating_add(1);
                    spawn_next(
                        progressive_proxy_pipeline_depth(completed_chunks, PIPELINE_DEPTH),
                        &mut next_offset,
                        &mut scheduled_remaining,
                        &mut scheduled_chunks,
                        &mut inflight,
                    );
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
        for (_, h) in inflight {
            h.abort();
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
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("application/json"));

    if let Some(cl) = parse_content_length_header(&headers) {
        let limit = if is_json {
            MAX_JSON_UPLOAD_BYTES as u64
        } else {
            MAX_UPLOAD_BYTES as u64
        };
        if cl > limit {
            return api_err(
                StatusCode::PAYLOAD_TOO_LARGE,
                format!(
                    "upload Content-Length ({cl}) exceeds maximum allowed size ({limit} bytes)"
                ),
            );
        }
    }

    proxy_stat_cache_invalidate(&q.device, &q.path);
    let temp_path = match build_upload_temp_path(&q.path) {
        Ok(p) => p,
        Err((status, msg)) => return api_err(status, msg),
    };

    if is_json {
        let bytes = match to_bytes(body, MAX_JSON_UPLOAD_BYTES).await {
            Ok(b) => b,
            Err(e) => {
                return api_err(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    format!("JSON upload body exceeded limit ({MAX_JSON_UPLOAD_BYTES} bytes) or failed: {e}"),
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
                &temp_path,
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
                    &temp_path,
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

        if let Err((status, msg)) = write_res {
            cleanup_temp_file(&state, &q.device, &temp_path).await;
            return api_err(status, msg);
        }

        return match state
            .send_file_proxy_request(
                &q.device,
                RpcOp::Rename {
                    from: temp_path.clone(),
                    to: q.path,
                },
                PROXY_OP_TIMEOUT,
            )
            .await
        {
            Ok(RpcData::Unit) => Json(json!({
                "ok": true,
                "bytes_written": payload.len(),
                "sha256": expected_sha,
            }))
            .into_response(),
            Ok(_) => {
                cleanup_temp_file(&state, &q.device, &temp_path).await;
                api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response")
            }
            Err(err) => {
                cleanup_temp_file(&state, &q.device, &temp_path).await;
                proxy_err_response(err)
            }
        };
    }

    // Raw binary streaming upload: keep only ~64 KiB buffered in RAM at a time.
    let mut data_stream = body.into_data_stream();
    let mut hasher = Sha256::new();
    let mut pending = Vec::with_capacity(PROXY_CHUNK_SIZE);
    let mut offset = 0u64;
    let mut total_bytes = 0usize;
    let mut write_err: Option<(StatusCode, String)> = None;
    let mut wrote_any = false;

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
                wrote_any = true;
                if let Err(e) = write_single_chunk(
                    &state,
                    &q.device,
                    &temp_path,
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
        if wrote_any {
            cleanup_temp_file(&state, &q.device, &temp_path).await;
        }
        return api_err(status, msg);
    }

    let expected_sha = hex::encode(hasher.finalize());
    if let Err((status, msg)) = write_single_chunk(
        &state,
        &q.device,
        &temp_path,
        offset,
        &pending,
        offset == 0,
        Some(expected_sha.clone()),
    )
    .await
    {
        cleanup_temp_file(&state, &q.device, &temp_path).await;
        return api_err(status, msg);
    }

    match state
        .send_file_proxy_request(
            &q.device,
            RpcOp::Rename {
                from: temp_path.clone(),
                to: q.path,
            },
            PROXY_OP_TIMEOUT,
        )
        .await
    {
        Ok(RpcData::Unit) => Json(json!({
            "ok": true,
            "bytes_written": total_bytes,
            "sha256": expected_sha,
        }))
        .into_response(),
        Ok(_) => {
            cleanup_temp_file(&state, &q.device, &temp_path).await;
            api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response")
        }
        Err(err) => {
            cleanup_temp_file(&state, &q.device, &temp_path).await;
            proxy_err_response(err)
        }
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

    proxy_stat_cache_invalidate(&req.device, &req.path);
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

    proxy_stat_cache_invalidate(&req.device, &req.from);
    proxy_stat_cache_invalidate(&req.device, &req.to);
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

    proxy_stat_cache_invalidate(&req.device, &req.path);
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
        assert_eq!(
            parse_byte_range("bytes=0-65535", 100_000),
            RangeParse::Satisfiable(0, 65535)
        );
        assert_eq!(
            parse_byte_range("bytes=50-", 100),
            RangeParse::Satisfiable(50, 99)
        );
        assert_eq!(
            parse_byte_range("bytes=-128", 1000),
            RangeParse::Satisfiable(872, 999)
        );
        assert_eq!(parse_byte_range("bytes=0-0", 0), RangeParse::Unsatisfiable);
        assert_eq!(
            parse_byte_range("bytes=100-", 100),
            RangeParse::Unsatisfiable
        );
        assert_eq!(parse_byte_range("bytes=-0", 100), RangeParse::Unsatisfiable);
        assert_eq!(parse_byte_range("bytes=20-10", 100), RangeParse::Ignore);
        assert_eq!(parse_byte_range("bytes=0-1,2-3", 100), RangeParse::Ignore);
        assert_eq!(parse_byte_range("items=0-10", 100), RangeParse::Ignore);
    }

    #[test]
    fn if_range_and_temp_path_helpers() {
        assert!(if_range_matches_etag("\"10-123\"", "\"10-123\""));
        assert!(if_range_matches_etag("W/\"10-123\"", "\"10-123\""));
        assert!(if_range_matches_etag("\"10-123\"", "W/\"10-123\""));
        assert!(!if_range_matches_etag("\"10-999\"", "\"10-123\""));
        assert!(!if_range_matches_etag(
            "Wed, 21 Oct 2015 07:28:00 GMT",
            "\"10-123\""
        ));

        let unix_tmp = build_upload_temp_path("/tmp/sub/file.bin").unwrap();
        assert!(unix_tmp.starts_with("/tmp/sub/.p2p-upload-"));
        assert!(unix_tmp.ends_with(".tmp"));

        let win_tmp = build_upload_temp_path(r"C:\Users\demo\file.bin").unwrap();
        assert!(win_tmp.starts_with(r"C:\Users\demo\.p2p-upload-"));
        assert!(win_tmp.ends_with(".tmp"));
        assert!(build_upload_temp_path("relative.bin").is_err());
    }

    #[test]
    fn content_disposition_encodes_utf8_filename() {
        let disp = build_content_disposition("/tmp/测试 file.bin");
        assert!(disp.starts_with("attachment; filename="));
        assert!(disp.contains("filename*=UTF-8''%E6%B5%8B%E8%AF%95%20file.bin"));
    }

    #[test]
    fn android_shortcut_matching_emits_expected_folders() {
        let entries = vec![
            FileEntry {
                name: "Download".to_string(),
                path: "/storage/emulated/0/Download".to_string(),
                is_dir: true,
                size: 0,
                modified_unix: 0,
                readonly: false,
            },
            FileEntry {
                name: "DCIM".to_string(),
                path: "/storage/emulated/0/DCIM".to_string(),
                is_dir: true,
                size: 0,
                modified_unix: 0,
                readonly: false,
            },
            FileEntry {
                name: "Pictures".to_string(),
                path: "/storage/emulated/0/Pictures".to_string(),
                is_dir: true,
                size: 0,
                modified_unix: 0,
                readonly: false,
            },
            FileEntry {
                name: "Documents".to_string(),
                path: "/storage/emulated/0/Documents".to_string(),
                is_dir: true,
                size: 0,
                modified_unix: 0,
                readonly: false,
            },
            FileEntry {
                name: "Movies".to_string(),
                path: "/storage/emulated/0/Movies".to_string(),
                is_dir: true,
                size: 0,
                modified_unix: 0,
                readonly: false,
            },
            FileEntry {
                name: "Music".to_string(),
                path: "/storage/emulated/0/Music".to_string(),
                is_dir: true,
                size: 0,
                modified_unix: 0,
                readonly: false,
            },
            FileEntry {
                name: "Android".to_string(),
                path: "/storage/emulated/0/Android".to_string(),
                is_dir: true,
                size: 0,
                modified_unix: 0,
                readonly: false,
            },
        ];
        let matched = match_shortcut_entries(&entries, ANDROID_SHORTCUT_FOLDERS, true);
        let labels: Vec<&str> = matched.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(
            labels,
            vec![
                "Download",
                "DCIM",
                "Pictures",
                "Documents",
                "Movies",
                "Music"
            ]
        );
    }

    #[test]
    fn infer_mime_type_and_inline_headers() {
        assert_eq!(infer_mime_type("/movies/clip.MP4"), "video/mp4");
        assert_eq!(infer_mime_type("a/b/demo.webm"), "video/webm");
        assert_eq!(infer_mime_type("song.flac"), "audio/flac");
        assert_eq!(infer_mime_type("voice.opus"), "audio/ogg");
        assert_eq!(infer_mime_type("track.wma"), "audio/x-ms-wma");
        assert_eq!(infer_mime_type("memo.amr"), "audio/amr");
        assert_eq!(infer_mime_type("studio.aiff"), "audio/aiff");
        assert_eq!(infer_mime_type("studio.aif"), "audio/aiff");
        assert_eq!(infer_mime_type("lossless.ape"), "audio/x-ape");
        assert_eq!(infer_mime_type("pic.webp"), "image/webp");
        assert_eq!(infer_mime_type("doc.pdf"), "application/pdf");
        assert_eq!(infer_mime_type("main.rs"), "text/plain; charset=utf-8");
        assert_eq!(infer_mime_type("stream.ts"), "video/mp2t");
        assert_eq!(infer_mime_type("clip.m2ts"), "video/mp2t");
        assert_eq!(infer_mime_type("cam.mts"), "video/mp2t");
        assert_eq!(infer_mime_type("live.flv"), "video/x-flv");
        assert_eq!(
            infer_mime_type("doc.docx"),
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        );
        assert_eq!(
            infer_mime_type("sheet.xlsx"),
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        );
        assert_eq!(
            infer_mime_type("slides.pptx"),
            "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        );
        assert_eq!(infer_mime_type("archive.bin"), "application/octet-stream");

        assert!(is_inline_flag(Some("1")));
        assert!(is_inline_flag(Some("true")));
        assert!(is_inline_flag(Some(" TRUE ")));
        assert!(!is_inline_flag(Some("0")));
        assert!(!is_inline_flag(None));

        let inline_disp = build_content_disposition_with_mode("/movies/clip.mp4", true);
        assert!(inline_disp.starts_with("inline; filename=\"clip.mp4\""));

        let attach_disp = build_content_disposition_with_mode("/movies/clip.mp4", false);
        assert!(attach_disp.starts_with("attachment; filename=\"clip.mp4\""));

        let plan = DownloadPlan {
            status: StatusCode::OK,
            start: 0,
            end: 9,
            len: 10,
            total_size: 10,
            is_range: false,
            inline: true,
            etag: "\"10-1\"".to_string(),
            content_type: infer_mime_type("/movies/clip.mp4"),
            disposition: inline_disp,
        };
        let resp = build_download_response(&plan, Body::empty());
        assert_eq!(
            resp.headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("video/mp4")
        );
        assert_eq!(
            resp.headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-transform")
        );
        assert!(resp
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .starts_with("inline;"));
    }

    #[test]
    fn wave33_download_response_sets_nosniff_and_sandboxes_inline_svg() {
        let plan = DownloadPlan {
            status: StatusCode::OK,
            start: 0,
            end: 15,
            len: 16,
            total_size: 16,
            is_range: false,
            inline: true,
            etag: "\"16-1\"".to_string(),
            content_type: infer_mime_type("/icons/logo.svg"),
            disposition: build_content_disposition_with_mode("/icons/logo.svg", true),
        };
        let resp = build_download_response(&plan, Body::empty());
        assert_eq!(
            resp.headers()
                .get(header::X_CONTENT_TYPE_OPTIONS)
                .and_then(|v| v.to_str().ok()),
            Some("nosniff"),
            "download responses must set X-Content-Type-Options: nosniff"
        );
        let csp = resp
            .headers()
            .get(header::CONTENT_SECURITY_POLICY)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(
            csp.contains("sandbox"),
            "inline active/SVG responses must set Content-Security-Policy: sandbox, got: {csp}"
        );
    }
    #[test]
    fn tdd_v0229_proxy_pipeline_starts_with_two_chunks_for_large_range() {
        assert!(
            progressive_proxy_pipeline_depth(0, 4) >= 2,
            "Chunk 0 must overlap with Chunk 1 (depth >= 2) to eliminate a full RTT stall before playback buffer fills"
        );
    }

    #[test]
    fn inline_document_preview_sets_no_store_cache_control() {
        let pdf_plan = DownloadPlan {
            status: StatusCode::OK,
            start: 0,
            end: 9,
            len: 10,
            total_size: 10,
            is_range: false,
            inline: true,
            etag: "\"10-1\"".to_string(),
            content_type: infer_mime_type("/docs/manual.pdf"),
            disposition: build_content_disposition_with_mode("/docs/manual.pdf", true),
        };
        let resp_pdf = build_download_response(&pdf_plan, Body::empty());
        assert_eq!(
            resp_pdf
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store, no-transform")
        );

        let txt_plan = DownloadPlan {
            content_type: infer_mime_type("/docs/notes.txt"),
            ..pdf_plan
        };
        let resp_txt = build_download_response(&txt_plan, Body::empty());
        assert_eq!(
            resp_txt
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store, no-transform")
        );

        let attach_plan = DownloadPlan {
            inline: false,
            ..txt_plan
        };
        let resp_attach = build_download_response(&attach_plan, Body::empty());
        assert_eq!(
            resp_attach
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-transform")
        );
    }

    #[tokio::test]
    async fn proxy_thumb_capability_gate_returns_501_without_ws_hang_and_serves_new_nodes() {
        use crate::state::{AgentSender, FileProxyReply};
        use p2p_proto::{ControllerToAgent, DeviceCapabilities, DeviceInfo, DeviceOs, NetworkConfig};

        let store = crate::Store::open_in_memory().unwrap();
        let mut net_cfg = NetworkConfig::default();
        net_cfg.allow_file_proxy = true;
        store.set_network_config(&net_cfg).unwrap();
        let state = AppState::new(
            store,
            crate::MasterToken::new("proxy-thumb-tok".to_string()),
            "http://127.0.0.1".to_string(),
            std::path::PathBuf::from("web/dist"),
        );

        // 1. Register an older agent (`capabilities.thumbnails = false`) with a live channel.
        let legacy_dev = DeviceInfo {
            device_id: "legacy-node".to_string(),
            name: "Legacy".to_string(),
            os: DeviceOs::Linux,
            arch: "armv7".to_string(),
            version: "0.2.29".to_string(),
            online: true,
            nat_type: "cone".to_string(),
            port_step: 1,
            ipv4_candidates: Vec::new(),
            ipv6_candidates: Vec::new(),
            virtual_ip: None,
            last_seen_unix: 1_700_000_000,
            capabilities: DeviceCapabilities {
                file_manager: true,
                power_control: false,
                tun_supported: true,
                ota_update: true,
                thumbnails: false,
            },
        };
        let (legacy_tx, _ctrl_rx, mut legacy_proxy_rx) = AgentSender::channel_pair();
        state
            .register_agent_with_device(&legacy_dev, 1, legacy_tx)
            .await
            .unwrap();

        let resp_501 = tokio::time::timeout(
            Duration::from_secs(1),
            proxy_fs_thumb(
                State(state.clone()),
                HeaderMap::new(),
                Query(DeviceThumbQuery {
                    device: "legacy-node".to_string(),
                    path: "/photos/old.jpg".to_string(),
                    w: Some(160),
                    _v: None,
                    token: Some("proxy-thumb-tok".to_string()),
                }),
            ),
        )
        .await
        .expect("501 capability gate must return immediately without waiting on WS");
        assert_eq!(resp_501.status(), StatusCode::NOT_IMPLEMENTED);
        assert!(
            legacy_proxy_rx.try_recv().is_err(),
            "must NOT send any FileProxyRequest over WS to legacy node"
        );

        // 2. Register a modern agent (`capabilities.thumbnails = true`) and verify 200 + ETag + 304.
        let modern_dev = DeviceInfo {
            device_id: "modern-node".to_string(),
            capabilities: DeviceCapabilities {
                thumbnails: true,
                ..legacy_dev.capabilities.clone()
            },
            ..legacy_dev
        };
        let (modern_tx, _m_ctrl_rx, mut modern_proxy_rx) = AgentSender::channel_pair();
        state
            .register_agent_with_device(&modern_dev, 2, modern_tx)
            .await
            .unwrap();

        let state_responder = state.clone();
        let responder = tokio::spawn(async move {
            let fake_jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
            while let Some(ControllerToAgent::FileProxyRequest { request_id, op }) =
                modern_proxy_rx.recv().await
            {
                let reply = match op {
                    RpcOp::Stat { path } => FileProxyReply {
                        ok: true,
                        error: None,
                        data: Some(RpcData::FileStat {
                            entry: FileEntry {
                                name: "pic.jpg".to_string(),
                                path,
                                is_dir: false,
                                size: 4096,
                                modified_unix: 1_700_000_123,
                                readonly: false,
                            },
                        }),
                    },
                    RpcOp::Thumbnail { .. } => FileProxyReply {
                        ok: true,
                        error: None,
                        data: Some(RpcData::Thumbnail {
                            mime: "image/jpeg".to_string(),
                            data_b64: BASE64.encode(&fake_jpeg),
                            width: 160,
                            height: 120,
                        }),
                    },
                    _ => FileProxyReply {
                        ok: false,
                        error: Some("unexpected".to_string()),
                        data: None,
                    },
                };
                state_responder.resolve_file_proxy_response(&request_id, reply);
            }
        });

        let resp_200 = proxy_fs_thumb(
            State(state.clone()),
            HeaderMap::new(),
            Query(DeviceThumbQuery {
                device: "modern-node".to_string(),
                path: "/photos/pic.jpg".to_string(),
                w: Some(160),
                _v: None,
                token: Some("proxy-thumb-tok".to_string()),
            }),
        )
        .await;
        assert_eq!(resp_200.status(), StatusCode::OK);
        assert_eq!(
            resp_200
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("image/jpeg")
        );
        assert_eq!(
            resp_200
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("private, max-age=3600")
        );
        let etag = resp_200
            .headers()
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok())
            .expect("ETag header")
            .to_string();
        assert_eq!(etag, "\"thumb-4096-1700000123-160\"");

        // Conditional If-None-Match -> 304 Not Modified
        let mut cond_headers = HeaderMap::new();
        cond_headers.insert(header::IF_NONE_MATCH, etag.parse().unwrap());
        let resp_304 = proxy_fs_thumb(
            State(state.clone()),
            cond_headers,
            Query(DeviceThumbQuery {
                device: "modern-node".to_string(),
                path: "/photos/pic.jpg".to_string(),
                w: Some(160),
                _v: None,
                token: Some("proxy-thumb-tok".to_string()),
            }),
        )
        .await;
        assert_eq!(resp_304.status(), StatusCode::NOT_MODIFIED);

        responder.abort();
    }

}
