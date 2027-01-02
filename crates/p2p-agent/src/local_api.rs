//! Local loopback-only management API (`127.0.0.1:18800`) for `p2p-agent`.
//!
//! Proxies zero-relay File Manager and Power Control operations directly over
//! each peer's encrypted `CONTROL_RPC_RULE_IDX` tunnel stream (or locally when
//! targeting the agent's own `device_id`).

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{to_bytes, Body, Bytes};
use axum::extract::{DefaultBodyLimit, Query, Request, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use futures_util::stream;
use futures_util::StreamExt;
use p2p_proto::{
    FileEntry, LinkStatus, NetworkMode, PowerActionKind, RpcData, RpcOp, CONTROL_RPC_RULE_IDX,
};
use p2p_rpc::{
    fs_server::{handle_fs_op, handle_read_chunk_raw, handle_thumbnail_raw},
    handle_power_action_async, FsPolicy, PowerExecutor, PowerPolicy, ReadChunkPayload, RpcClient,
    RpcError, ThumbnailPayload, DEFAULT_CHUNK_SIZE,
};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;
use tower_http::cors::{AllowOrigin, Any, CorsLayer};

use crate::session_manager::SessionManager;
use crate::ws_client::ControllerHandle;

/// Maximum upload size accepted by `/local-api/fs/upload` (128 MiB).
pub const MAX_UPLOAD_BYTES: usize = 128 * 1024 * 1024;

/// Maximum JSON/base64 upload body size (16 MiB) to avoid large base64 RAM spikes.
pub const MAX_JSON_UPLOAD_BYTES: usize = 16 * 1024 * 1024;

/// Timeout for individual RPC calls inside streaming downloads.
const RPC_OP_TIMEOUT: Duration = Duration::from_secs(30);

/// Non-Range downloads at or below this threshold are buffered so `x-content-sha256`
/// can be returned for integrity-checking callers (such as `run-matrix-e2e.py`).
/// Range requests and files larger than this stream chunks directly without buffering.
const SHA256_BUFFER_LIMIT: u64 = 2 * 1024 * 1024;

/// Chunk size and bounded read-ahead depth for streaming downloads (`4 MiB` buffer).
const STREAM_CHUNK_SIZE: usize = 1024 * 1024;
const STREAM_FIRST_CHUNK_SIZE: usize = 64 * 1024;
const STREAM_SECOND_CHUNK_SIZE: usize = 256 * 1024;
const STREAM_READ_AHEAD_CHUNKS: usize = 4;

/// Progressive chunk sizing: small first chunk for fast video first-frame TTFB and cheap
/// MP4 header probes, ramping smoothly to `STREAM_CHUNK_SIZE` for sustained throughput.
fn progressive_stream_chunk_size(chunk_index: usize) -> usize {
    match chunk_index {
        0 => STREAM_FIRST_CHUNK_SIZE,
        1 => STREAM_SECOND_CHUNK_SIZE,
        _ => STREAM_CHUNK_SIZE,
    }
}

/// Concurrent RPC pipeline depth for direct P2P video/file streaming (`1` for tiny single-chunk
/// probes, `2` immediately on chunk 0 for multi-chunk ranges, ramping to `3`).
const DIRECT_STREAM_PIPELINE_DEPTH: usize = 3;

fn direct_stream_pipeline_depth(completed_chunks: usize, remaining_bytes: u64) -> usize {
    if remaining_bytes <= STREAM_FIRST_CHUNK_SIZE as u64 {
        return 1;
    }
    match completed_chunks {
        0 => 2.min(DIRECT_STREAM_PIPELINE_DEPTH),
        _ => DIRECT_STREAM_PIPELINE_DEPTH,
    }
}

const DIRECT_STAT_CACHE_TTL: Duration = Duration::from_secs(5);
const DIRECT_STAT_CACHE_MAX: usize = 256;

fn direct_stat_cache() -> &'static std::sync::Mutex<
    std::collections::HashMap<(String, String), (std::time::Instant, FileEntry)>,
> {
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<
            std::collections::HashMap<(String, String), (std::time::Instant, FileEntry)>,
        >,
    > = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn direct_stat_cache_get(peer: &str, path: &str) -> Option<FileEntry> {
    let key = (peer.to_string(), path.to_string());
    let guard = direct_stat_cache().lock().ok()?;
    let (ts, entry) = guard.get(&key)?;
    if ts.elapsed() <= DIRECT_STAT_CACHE_TTL {
        Some(entry.clone())
    } else {
        None
    }
}

fn direct_stat_cache_put(peer: &str, path: &str, entry: &FileEntry) {
    if let Ok(mut guard) = direct_stat_cache().lock() {
        if guard.len() >= DIRECT_STAT_CACHE_MAX {
            let now = std::time::Instant::now();
            guard.retain(|_, (ts, _)| now.saturating_duration_since(*ts) <= DIRECT_STAT_CACHE_TTL);
            if guard.len() >= DIRECT_STAT_CACHE_MAX {
                guard.clear();
            }
        }
        guard.insert(
            (peer.to_string(), path.to_string()),
            (std::time::Instant::now(), entry.clone()),
        );
    }
}

fn direct_stat_cache_invalidate(peer: &str, path: &str) {
    if let Ok(mut guard) = direct_stat_cache().lock() {
        guard.remove(&(peer.to_string(), path.to_string()));
    }
}

#[cfg(target_arch = "arm")]
const DIRECT_THUMB_CACHE_MAX_BYTES: usize = 6 * 1024 * 1024;
#[cfg(not(target_arch = "arm"))]
const DIRECT_THUMB_CACHE_MAX_BYTES: usize = 16 * 1024 * 1024;

const THUMB_UNSUPPORTED_TTL: Duration = Duration::from_secs(60);
const THUMB_UNSUPPORTED_CACHE_MAX: usize = 256;
const FFMPEG_CACHE_TTL: Duration = Duration::from_secs(60);

type ThumbCacheKey = (String, String, u64, u64, u32);

#[derive(Clone)]
struct CachedThumb {
    mime: String,
    bytes: Bytes,
}

struct ThumbLruCache {
    max_bytes: usize,
    total_bytes: usize,
    seq: u64,
    map: std::collections::HashMap<ThumbCacheKey, (u64, CachedThumb)>,
    order: std::collections::BTreeMap<u64, ThumbCacheKey>,
}

impl ThumbLruCache {
    fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            total_bytes: 0,
            seq: 0,
            map: std::collections::HashMap::new(),
            order: std::collections::BTreeMap::new(),
        }
    }

    fn get(&mut self, key: &ThumbCacheKey) -> Option<CachedThumb> {
        let entry = self.map.get_mut(key)?;
        self.order.remove(&entry.0);
        self.seq = self.seq.wrapping_add(1);
        entry.0 = self.seq;
        self.order.insert(self.seq, key.clone());
        Some(entry.1.clone())
    }

    fn put(&mut self, key: ThumbCacheKey, value: CachedThumb) {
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

fn direct_thumb_cache() -> &'static std::sync::Mutex<ThumbLruCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<ThumbLruCache>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(ThumbLruCache::new(DIRECT_THUMB_CACHE_MAX_BYTES)))
}

fn direct_thumb_unsupported_cache(
) -> &'static std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>> {
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>,
    > = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn is_peer_thumb_unsupported(peer: &str) -> bool {
    let Ok(mut guard) = direct_thumb_unsupported_cache().lock() else {
        return false;
    };
    if let Some(&ts) = guard.get(peer) {
        if ts.elapsed() < THUMB_UNSUPPORTED_TTL {
            return true;
        }
        guard.remove(peer);
    }
    false
}

fn mark_peer_thumb_unsupported_in(
    map: &mut std::collections::HashMap<String, std::time::Instant>,
    peer: &str,
    now: std::time::Instant,
) {
    if map.len() >= THUMB_UNSUPPORTED_CACHE_MAX && !map.contains_key(peer) {
        map.retain(|_, ts| now.saturating_duration_since(*ts) < THUMB_UNSUPPORTED_TTL);
        while map.len() >= THUMB_UNSUPPORTED_CACHE_MAX {
            let oldest_key = map
                .iter()
                .min_by_key(|(_, ts)| **ts)
                .map(|(k, _)| k.clone());
            match oldest_key {
                Some(k) => {
                    map.remove(&k);
                }
                None => break,
            }
        }
    }
    map.insert(peer.to_string(), now);
}

fn mark_peer_thumb_unsupported(peer: &str) {
    if let Ok(mut guard) = direct_thumb_unsupported_cache().lock() {
        mark_peer_thumb_unsupported_in(&mut guard, peer, std::time::Instant::now());
    }
}

fn clamp_thumb_dim(raw: Option<u32>) -> u32 {
    let d = raw.unwrap_or(160);
    if d == 0 {
        160
    } else {
        d.clamp(64, 320)
    }
}

/// Chunk size for raw binary streaming uploads (`512 KiB`, within `p2p_rpc::MAX_WRITE_CHUNK_LEN`).
const UPLOAD_STREAM_CHUNK_SIZE: usize = 512 * 1024;

const X_CONTENT_SHA256: HeaderName = HeaderName::from_static("x-content-sha256");
const X_ACCEL_BUFFERING: HeaderName = HeaderName::from_static("x-accel-buffering");
const LAST_EVENT_ID: HeaderName = HeaderName::from_static("last-event-id");
const X_LOCAL_API_TOKEN: HeaderName = HeaderName::from_static("x-local-api-token");
const X_MASTER_TOKEN: HeaderName = HeaderName::from_static("x-master-token");
const AC_REQ_PRIVATE_NETWORK: HeaderName =
    HeaderName::from_static("access-control-request-private-network");
const AC_ALLOW_PRIVATE_NETWORK: HeaderName =
    HeaderName::from_static("access-control-allow-private-network");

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

/// Shared Axum state for the loopback management API.
#[derive(Clone)]
pub struct LocalApiState {
    pub manager: Arc<SessionManager>,
    pub controller: Option<ControllerHandle>,
    pub master_token: String,
}

#[derive(Clone)]
struct OriginGuardConfig {
    allowed_controller_origins: Arc<Vec<String>>,
}

#[derive(Clone)]
struct ProxyClientState {
    manager: Arc<SessionManager>,
    client: reqwest::Client,
}

fn normalize_controller_http_base(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    if let Some((scheme, rest)) = trimmed.split_once("://") {
        if scheme.eq_ignore_ascii_case("wss") {
            return format!("https://{rest}");
        }
        if scheme.eq_ignore_ascii_case("ws") {
            return format!("http://{rest}");
        }
    }
    trimmed.to_string()
}

fn is_safe_proxy_path(path: &str) -> bool {
    matches!(
        path,
        "/" | "/index.html"
            | "/app.js"
            | "/api.js"
            | "/qr.js"
            | "/styles.css"
            | "/favicon.ico"
            | "/vendor/mpegts.min.js"
    ) || path.starts_with("/api/")
        || path.starts_with("/install/")
}

async fn proxy_to_controller(proxy_state: ProxyClientState, req: Request) -> Response {
    let path = req.uri().path();
    if !is_safe_proxy_path(path) {
        return api_err(StatusCode::NOT_FOUND, "not found");
    }

    let method = match *req.method() {
        Method::GET => reqwest::Method::GET,
        Method::HEAD => reqwest::Method::HEAD,
        Method::POST => reqwest::Method::POST,
        Method::PUT => reqwest::Method::PUT,
        Method::DELETE => reqwest::Method::DELETE,
        Method::PATCH => reqwest::Method::PATCH,
        _ => return api_err(StatusCode::METHOD_NOT_ALLOWED, "method not allowed"),
    };

    let path_and_query = req
        .uri()
        .path_and_query()
        .map(|pq| pq.as_str())
        .unwrap_or("/");
    let active_base = normalize_controller_http_base(&proxy_state.manager.active_controller_url());
    let upstream_url = format!("{}{}", active_base.trim_end_matches('/'), path_and_query);

    let (parts, body) = req.into_parts();
    let mut upstream_req = proxy_state.client.request(method.clone(), &upstream_url);

    let safe_req_headers: [HeaderName; 8] = [
        header::AUTHORIZATION,
        header::CONTENT_TYPE,
        header::ACCEPT,
        header::RANGE,
        header::IF_RANGE,
        header::IF_NONE_MATCH,
        LAST_EVENT_ID,
        header::CONTENT_LENGTH,
    ];
    for name in &safe_req_headers {
        for value in parts.headers.get_all(name) {
            upstream_req = upstream_req.header(name.clone(), value.clone());
        }
    }

    if method != reqwest::Method::GET && method != reqwest::Method::HEAD {
        upstream_req = upstream_req.body(reqwest::Body::wrap_stream(body.into_data_stream()));
    }

    let upstream_resp = match upstream_req.send().await {
        Ok(resp) => resp,
        Err(e) => {
            return api_err(
                StatusCode::BAD_GATEWAY,
                format!("controller proxy error: {e}"),
            );
        }
    };

    let status = upstream_resp.status();
    let mut resp_headers = HeaderMap::new();
    let safe_resp_headers: [HeaderName; 10] = [
        header::CONTENT_TYPE,
        header::CONTENT_LENGTH,
        header::CONTENT_RANGE,
        header::ACCEPT_RANGES,
        header::CONTENT_DISPOSITION,
        header::ETAG,
        header::CACHE_CONTROL,
        header::X_CONTENT_TYPE_OPTIONS,
        X_CONTENT_SHA256,
        X_ACCEL_BUFFERING,
    ];
    for name in &safe_resp_headers {
        for value in upstream_resp.headers().get_all(name) {
            resp_headers.append(name.clone(), value.clone());
        }
    }

    let resp_body = if method == reqwest::Method::HEAD {
        Body::empty()
    } else {
        let byte_stream = stream::unfold(upstream_resp, |mut resp| async move {
            match resp.chunk().await {
                Ok(Some(chunk)) => Some((Ok::<Bytes, std::io::Error>(chunk), resp)),
                Ok(None) => None,
                Err(e) => Some((Err(std::io::Error::other(e.to_string())), resp)),
            }
        });
        Body::from_stream(byte_stream)
    };

    let mut builder = Response::builder().status(status);
    if let Some(h) = builder.headers_mut() {
        *h = resp_headers;
    }
    builder
        .body(resp_body)
        .unwrap_or_else(|_| api_err(StatusCode::BAD_GATEWAY, "failed to build proxy response"))
}

/// Build deduplicated normalized origins from all configured controller URLs
/// (`[controller_url, ...fallback_controller_urls]`).
fn collect_allowed_controller_origins(urls: &[String]) -> Vec<String> {
    let mut origins = Vec::new();
    for url in urls {
        if let Some(origin) = extract_origin(url) {
            if !origins.iter().any(|existing| existing == &origin) {
                origins.push(origin);
            }
        }
    }
    origins
}

/// Build the Axum router for `/local-api/*` and the same-origin loopback Web console proxy.
pub fn build_local_api_router(state: LocalApiState) -> Router {
    let allowed_controller_origins = Arc::new(collect_allowed_controller_origins(
        &state.manager.config().controller_urls(),
    ));
    let cors_origins = Arc::clone(&allowed_controller_origins);
    let origin_guard_cfg = OriginGuardConfig {
        allowed_controller_origins,
    };
    let proxy_state = ProxyClientState {
        manager: Arc::clone(&state.manager),
        client: reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("proxy client"),
    };

    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::predicate(
            move |origin: &HeaderValue, _parts: &Parts| {
                let Ok(raw) = origin.to_str() else {
                    return false;
                };
                is_allowed_origin(raw, cors_origins.as_slice())
            },
        ))
        .allow_methods(Any)
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            header::RANGE,
            header::IF_RANGE,
            header::IF_NONE_MATCH,
            header::ACCEPT,
            X_LOCAL_API_TOKEN,
            X_MASTER_TOKEN,
        ])
        .expose_headers([
            header::CONTENT_LENGTH,
            header::CONTENT_RANGE,
            header::ACCEPT_RANGES,
            header::CONTENT_DISPOSITION,
            header::ETAG,
            X_CONTENT_SHA256,
        ]);

    let upload_route = post(fs_upload).layer(DefaultBodyLimit::disable());

    Router::new()
        .route("/local-api/health", get(get_health))
        .route("/local-api/status", get(get_status))
        .route("/local-api/reconnect", post(post_reconnect))
        .route("/local-api/fs/roots", get(fs_roots))
        .route("/local-api/fs/shortcuts", get(fs_shortcuts))
        .route("/local-api/fs/list", get(fs_list))
        .route("/local-api/fs/stat", get(fs_stat))
        .route("/local-api/fs/thumb", get(fs_thumb))
        .route(
            "/local-api/fs/download",
            get(fs_download).head(fs_download_head),
        )
        .route("/local-api/fs/upload", upload_route)
        .route("/local-api/fs/mkdir", post(fs_mkdir))
        .route("/local-api/fs/rename", post(fs_rename))
        .route("/local-api/fs/delete", post(fs_delete))
        .route("/local-api/power", post(post_power))
        .fallback(move |req| proxy_to_controller(proxy_state.clone(), req))
        // Innermost: require master_token on non-health `/local-api/*` requests.
        .layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ))
        // Middle: respond to allowed OPTIONS preflights and attach CORS headers.
        .layer(cors)
        // Outermost: immediately reject disallowed Origin headers (incl. `mode: "no-cors"`)
        // and emit Private Network Access header on allowed preflights.
        .layer(middleware::from_fn_with_state(
            origin_guard_cfg,
            origin_guard_and_pna_middleware,
        ))
        .with_state(state)
}

/// Spawn the loopback management API on an ephemeral `127.0.0.1:0` port.
pub async fn spawn_ephemeral_local_api(
    state: LocalApiState,
) -> std::io::Result<(std::net::SocketAddr, tokio::task::JoinHandle<()>)> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let router = build_local_api_router(state);
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    Ok((addr, handle))
}

async fn get_health() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "ok": true }))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn percent_decode_query_value(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex_pair = &bytes[i + 1..i + 3];
                if let Ok(s) = std::str::from_utf8(hex_pair) {
                    if let Ok(val) = u8::from_str_radix(s, 16) {
                        out.push(val);
                        i += 3;
                        continue;
                    }
                }
                out.push(bytes[i]);
                i += 1;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn extract_query_token(query: Option<&str>) -> Option<String> {
    let raw_query = query?;
    for pair in raw_query.split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        if k == "token" {
            let decoded = percent_decode_query_value(v);
            let trimmed = decoded.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn extract_local_api_token(
    headers: &HeaderMap,
    method: &Method,
    path: &str,
    query: Option<&str>,
) -> Option<String> {
    if let Some(auth) = headers.get(header::AUTHORIZATION) {
        if let Ok(value) = auth.to_str() {
            let mut parts = value.split_whitespace();
            if let (Some(scheme), Some(tok), None) = (parts.next(), parts.next(), parts.next()) {
                if scheme.eq_ignore_ascii_case("bearer") && !tok.is_empty() {
                    return Some(tok.to_string());
                }
            }
        }
    }

    for header_name in [&X_LOCAL_API_TOKEN, &X_MASTER_TOKEN] {
        if let Some(val) = headers.get(header_name) {
            if let Ok(s) = val.to_str() {
                let tok = s.trim();
                if !tok.is_empty() {
                    return Some(tok.to_string());
                }
            }
        }
    }

    if (method == Method::GET || method == Method::HEAD)
        && (path == "/local-api/fs/download" || path == "/local-api/fs/thumb")
    {
        return extract_query_token(query);
    }

    None
}

async fn origin_guard_and_pna_middleware(
    State(cfg): State<OriginGuardConfig>,
    req: Request,
    next: Next,
) -> Response {
    let is_options = req.method() == Method::OPTIONS;
    let wants_pna = req
        .headers()
        .get(&AC_REQ_PRIVATE_NETWORK)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));

    let mut origin_allowed = false;
    if let Some(origin_hv) = req.headers().get(header::ORIGIN) {
        let allowed = origin_hv
            .to_str()
            .ok()
            .is_some_and(|raw| is_allowed_origin(raw, cfg.allowed_controller_origins.as_slice()));
        if !allowed {
            return api_err(StatusCode::FORBIDDEN, "origin not allowed");
        }
        origin_allowed = true;
    }

    let mut resp = next.run(req).await;
    if is_options && origin_allowed && wants_pna {
        resp.headers_mut()
            .insert(AC_ALLOW_PRIVATE_NETWORK, HeaderValue::from_static("true"));
    }
    resp
}

async fn auth_middleware(State(state): State<LocalApiState>, req: Request, next: Next) -> Response {
    if req.method() == Method::OPTIONS {
        return next.run(req).await;
    }
    let path = req.uri().path();
    if !path.starts_with("/local-api/") || path == "/local-api/health" {
        return next.run(req).await;
    }
    if !state.master_token.is_empty() {
        let candidate =
            extract_local_api_token(req.headers(), req.method(), path, req.uri().query());
        let ok = candidate
            .as_deref()
            .is_some_and(|tok| constant_time_eq(state.master_token.as_bytes(), tok.as_bytes()));
        if !ok {
            return api_err(StatusCode::UNAUTHORIZED, "unauthorized");
        }
    }
    next.run(req).await
}

fn normalize_authority(scheme_lower: &str, authority: &str) -> Option<String> {
    if authority.is_empty()
        || authority.contains('@')
        || authority
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'\\')
    {
        return None;
    }

    let default_port: u16 = if scheme_lower == "https" { 443 } else { 80 };

    if let Some(rest) = authority.strip_prefix('[') {
        let (v6_host, after_bracket) = rest.split_once(']')?;
        if v6_host.is_empty() {
            return None;
        }
        let host_lower = v6_host.to_ascii_lowercase();
        if after_bracket.is_empty() {
            Some(format!("{scheme_lower}://[{host_lower}]"))
        } else {
            let port_str = after_bracket.strip_prefix(':')?;
            if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let port: u16 = port_str.parse().ok()?;
            if port == default_port {
                Some(format!("{scheme_lower}://[{host_lower}]"))
            } else {
                Some(format!("{scheme_lower}://[{host_lower}]:{port}"))
            }
        }
    } else if let Some((h, port_str)) = authority.rsplit_once(':') {
        if h.is_empty() || h.contains(':') {
            return None;
        }
        if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let port: u16 = port_str.parse().ok()?;
        let host_lower = h.to_ascii_lowercase();
        if port == default_port {
            Some(format!("{scheme_lower}://{host_lower}"))
        } else {
            Some(format!("{scheme_lower}://{host_lower}:{port}"))
        }
    } else {
        Some(format!(
            "{scheme_lower}://{}",
            authority.to_ascii_lowercase()
        ))
    }
}

/// Extract normalized `scheme://host[:port]` origin from a controller URL string.
/// Maps `ws`/`wss` to `http`/`https`, strips default ports (`:80`, `:443`), and rejects userinfo.
fn extract_origin(url: &str) -> Option<String> {
    let trimmed = url.trim();
    let (scheme, rest) = trimmed.split_once("://")?;
    let scheme_lower = match scheme.to_ascii_lowercase().as_str() {
        "http" | "ws" => "http",
        "https" | "wss" => "https",
        _ => return None,
    };
    let authority = rest.split(['/', '?', '#']).next()?.trim();
    normalize_authority(scheme_lower, authority)
}

/// Parse a strict browser `Origin` header (`http`/`https` only, no userinfo, path, query, or fragment).
fn parse_origin_header(origin: &str) -> Option<String> {
    let trimmed = origin.trim();
    let (scheme, rest) = trimmed.split_once("://")?;
    let scheme_lower = match scheme.to_ascii_lowercase().as_str() {
        "http" => "http",
        "https" => "https",
        _ => return None,
    };
    if rest.contains(['/', '?', '#']) {
        return None;
    }
    normalize_authority(scheme_lower, rest)
}

/// Return true if `origin` matches any configured controller origin or a loopback origin.
fn is_allowed_origin(origin: &str, controller_origins: &[String]) -> bool {
    let Some(normalized) = parse_origin_header(origin) else {
        return false;
    };
    if controller_origins.iter().any(|ctrl| normalized == *ctrl) {
        return true;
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

fn is_inline_flag(raw: Option<&str>) -> bool {
    raw.map(str::trim)
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompatMode {
    Remux,
    Transcode,
}

fn parse_compat_mode(raw: Option<&str>) -> Option<CompatMode> {
    let val = raw?.trim();
    if val.eq_ignore_ascii_case("remux") {
        Some(CompatMode::Remux)
    } else if val == "1" || val.eq_ignore_ascii_case("true") {
        Some(CompatMode::Transcode)
    } else {
        None
    }
}

fn parse_start_seconds(raw: Option<&str>) -> Option<f64> {
    let secs = raw?.trim().parse::<f64>().ok()?;
    if secs.is_finite() && secs > 0.0 {
        Some(secs)
    } else {
        None
    }
}

fn find_ffmpeg_in_path() -> Option<PathBuf> {
    static FFMPEG_CACHE: std::sync::OnceLock<
        std::sync::Mutex<Option<(std::time::Instant, Option<PathBuf>)>>,
    > = std::sync::OnceLock::new();
    let cache = FFMPEG_CACHE.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some((checked_at, ref cached_path)) = *guard {
            if checked_at.elapsed() < FFMPEG_CACHE_TTL {
                return cached_path.clone();
            }
        }
    }
    let found = scan_ffmpeg_in_path();
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((std::time::Instant::now(), found.clone()));
    }
    found
}

fn scan_ffmpeg_in_path() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("P2P_FFMPEG_PATH") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }
    #[cfg(windows)]
    let names = ["ffmpeg.exe", "ffmpeg"];
    #[cfg(not(windows))]
    let names = ["ffmpeg"];

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
            #[cfg(windows)]
            if let Some(local_app_data) = dir.parent() {
                let winget_link = local_app_data
                    .join("Microsoft")
                    .join("WinGet")
                    .join("Links")
                    .join("ffmpeg.exe");
                if winget_link.is_file() {
                    return Some(winget_link);
                }
            }
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    #[cfg(windows)]
    {
        let mut extras: Vec<PathBuf> = Vec::new();
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            extras.push(
                PathBuf::from(local)
                    .join("Microsoft")
                    .join("WinGet")
                    .join("Links")
                    .join("ffmpeg.exe"),
            );
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            extras.push(
                PathBuf::from(profile)
                    .join("AppData")
                    .join("Local")
                    .join("Microsoft")
                    .join("WinGet")
                    .join("Links")
                    .join("ffmpeg.exe"),
            );
        }
        extras.push(PathBuf::from(r"C:\ProgramData\chocolatey\bin\ffmpeg.exe"));
        extras.push(PathBuf::from(r"C:\ffmpeg\bin\ffmpeg.exe"));
        for candidate in extras {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    None
}

fn is_ffmpeg_available() -> bool {
    find_ffmpeg_in_path().is_some()
}

fn percent_encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        let is_unreserved =
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if is_unreserved {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

fn resolve_loopback_port(headers: &HeaderMap, configured_listen: &str) -> u16 {
    if let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) {
        let trimmed = host.trim();
        let port_str = if let Some(rest) = trimmed.strip_prefix('[') {
            rest.split_once(']')
                .and_then(|(_, after)| after.strip_prefix(':'))
        } else {
            trimmed.rsplit_once(':').map(|(_, p)| p)
        };
        if let Some(port) = port_str.and_then(|p| p.parse::<u16>().ok()) {
            if port > 0 {
                return port;
            }
        }
    }
    configured_listen
        .trim()
        .parse::<SocketAddr>()
        .map(|addr| addr.port())
        .unwrap_or(18800)
}

struct KillOnDropChild(tokio::process::Child);

impl Drop for KillOnDropChild {
    fn drop(&mut self) {
        let _ = self.0.start_kill();
    }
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

/// Build an RFC 5987 `Content-Disposition` header value with ASCII fallback and UTF-8 name.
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

#[derive(Debug, Serialize)]
struct StatusSnapshot {
    device_id: String,
    device_name: String,
    version: String,
    controller_connected: bool,
    active_mode: NetworkMode,
    tun_active: bool,
    tun_ip: Option<String>,
    tun_error: Option<String>,
    ffmpeg_available: bool,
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
    #[serde(default)]
    inline: Option<String>,
    #[serde(default)]
    compat: Option<String>,
    #[serde(default)]
    start: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PeerThumbQuery {
    peer: String,
    path: String,
    #[serde(default)]
    w: Option<u32>,
    #[serde(default, rename = "v")]
    _v: Option<String>,
    #[serde(default, rename = "token")]
    _token: Option<String>,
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
        || lower.contains("access is denied")
        || lower.contains("os error 5")
        || lower.contains("outside allowed roots")
        || lower.contains("path traversal")
        || lower.contains("read-only")
        || lower.contains("disabled by policy")
        || lower.contains("permission denied")
        || lower.contains("refusing to delete filesystem root")
    {
        StatusCode::FORBIDDEN
    } else if lower.contains("os error 32")
        || lower.contains("being used by another process")
        || lower.contains("sharing violation")
    {
        StatusCode::CONFLICT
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

const RPC_POOL_MAX_IDLE_PER_PEER: usize = 2;
const RPC_POOL_IDLE_TTL: Duration = Duration::from_secs(30);
const RPC_POOL_MAX_PEERS: usize = 16;

struct PooledRpcClient {
    client: RpcClient,
    session: std::sync::Weak<p2p_tunnel::TunnelSession>,
    returned_at: std::time::Instant,
}

struct RpcPoolBucket {
    owner: std::sync::Weak<SessionManager>,
    last_used_seq: u64,
    clients: Vec<PooledRpcClient>,
}

struct RpcClientPool {
    seq: u64,
    buckets: std::collections::HashMap<(usize, String), RpcPoolBucket>,
}

impl RpcClientPool {
    fn new() -> Self {
        Self {
            seq: 0,
            buckets: std::collections::HashMap::new(),
        }
    }

    fn prune_stale(&mut self, now: std::time::Instant, to_close: &mut Vec<RpcClient>) {
        self.buckets.retain(|_, bucket| {
            if bucket.owner.upgrade().is_none() {
                for entry in bucket.clients.drain(..) {
                    to_close.push(entry.client);
                }
                return false;
            }
            let mut i = 0;
            while i < bucket.clients.len() {
                let expired = now.saturating_duration_since(bucket.clients[i].returned_at)
                    > RPC_POOL_IDLE_TTL;
                let dead_sess = bucket.clients[i].session.upgrade().is_none();
                if expired || dead_sess {
                    let removed = bucket.clients.swap_remove(i);
                    to_close.push(removed.client);
                } else {
                    i += 1;
                }
            }
            !bucket.clients.is_empty()
        });
    }

    fn checkout(
        &mut self,
        manager: &Arc<SessionManager>,
        peer: &str,
        active_session: &Arc<p2p_tunnel::TunnelSession>,
    ) -> (Option<RpcClient>, Vec<RpcClient>) {
        let now = std::time::Instant::now();
        let mut to_close = Vec::new();
        self.prune_stale(now, &mut to_close);

        let key = (Arc::as_ptr(manager) as usize, peer.to_string());
        let mut found = None;
        let mut remove_empty = false;
        if let Some(bucket) = self.buckets.get_mut(&key) {
            if bucket
                .owner
                .upgrade()
                .is_some_and(|m| Arc::ptr_eq(&m, manager))
            {
                while let Some(entry) = bucket.clients.pop() {
                    let alive = now.saturating_duration_since(entry.returned_at)
                        <= RPC_POOL_IDLE_TTL
                        && entry
                            .session
                            .upgrade()
                            .is_some_and(|s| Arc::ptr_eq(&s, active_session));
                    if alive {
                        self.seq = self.seq.wrapping_add(1);
                        bucket.last_used_seq = self.seq;
                        found = Some(entry.client);
                        break;
                    } else {
                        to_close.push(entry.client);
                    }
                }
            } else {
                for entry in bucket.clients.drain(..) {
                    to_close.push(entry.client);
                }
            }
            remove_empty = bucket.clients.is_empty();
        }
        if remove_empty {
            self.buckets.remove(&key);
        }
        (found, to_close)
    }

    fn checkin(
        &mut self,
        manager: &Arc<SessionManager>,
        peer: &str,
        session: std::sync::Weak<p2p_tunnel::TunnelSession>,
        client: RpcClient,
    ) -> Vec<RpcClient> {
        let now = std::time::Instant::now();
        let mut to_close = Vec::new();
        if session.upgrade().is_none() {
            to_close.push(client);
            return to_close;
        }
        self.prune_stale(now, &mut to_close);

        let key = (Arc::as_ptr(manager) as usize, peer.to_string());
        if !self.buckets.contains_key(&key) && self.buckets.len() >= RPC_POOL_MAX_PEERS {
            if let Some(oldest_key) = self
                .buckets
                .iter()
                .min_by_key(|(_, b)| b.last_used_seq)
                .map(|(k, _)| k.clone())
            {
                if let Some(evicted) = self.buckets.remove(&oldest_key) {
                    for entry in evicted.clients {
                        to_close.push(entry.client);
                    }
                }
            }
        }

        self.seq = self.seq.wrapping_add(1);
        let seq = self.seq;
        let bucket = self.buckets.entry(key).or_insert_with(|| RpcPoolBucket {
            owner: Arc::downgrade(manager),
            last_used_seq: seq,
            clients: Vec::with_capacity(RPC_POOL_MAX_IDLE_PER_PEER),
        });
        bucket.owner = Arc::downgrade(manager);
        bucket.last_used_seq = seq;

        if bucket.clients.len() < RPC_POOL_MAX_IDLE_PER_PEER {
            bucket.clients.push(PooledRpcClient {
                client,
                session,
                returned_at: now,
            });
        } else {
            to_close.push(client);
        }
        to_close
    }
}

fn rpc_client_pool() -> &'static std::sync::Mutex<RpcClientPool> {
    static POOL: std::sync::OnceLock<std::sync::Mutex<RpcClientPool>> =
        std::sync::OnceLock::new();
    POOL.get_or_init(|| std::sync::Mutex::new(RpcClientPool::new()))
}

fn spawn_close_rpc_clients(clients: Vec<RpcClient>) {
    if clients.is_empty() {
        return;
    }
    tokio::spawn(async move {
        for mut c in clients {
            c.close().await;
        }
    });
}

fn rpc_pool_checkout(
    manager: &Arc<SessionManager>,
    peer: &str,
    active_session: &Arc<p2p_tunnel::TunnelSession>,
) -> Option<RpcClient> {
    let (found, to_close) = match rpc_client_pool().lock() {
        Ok(mut guard) => guard.checkout(manager, peer, active_session),
        Err(_) => return None,
    };
    spawn_close_rpc_clients(to_close);
    found
}

fn rpc_pool_checkin(
    manager: &Arc<SessionManager>,
    peer: &str,
    session: std::sync::Weak<p2p_tunnel::TunnelSession>,
    client: RpcClient,
) {
    let to_close = match rpc_client_pool().lock() {
        Ok(mut guard) => guard.checkin(manager, peer, session, client),
        Err(_) => vec![client],
    };
    spawn_close_rpc_clients(to_close);
}

fn is_rpc_transport_error(err: &RpcError) -> bool {
    match err {
        RpcError::UnexpectedEof => true,
        RpcError::Io(io_err) => matches!(
            io_err.kind(),
            std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::NotConnected
                | std::io::ErrorKind::UnexpectedEof
                | std::io::ErrorKind::TimedOut
        ),
        _ => false,
    }
}

fn is_rpc_stream_reusable_error(err: &RpcError) -> bool {
    matches!(err, RpcError::Remote(_))
}

enum RpcTarget {
    Local {
        fs_policy: FsPolicy,
        power_policy: PowerPolicy,
        power_executor: Arc<dyn PowerExecutor>,
    },
    Remote {
        client: RpcClient,
        manager: Arc<SessionManager>,
        peer: String,
        session: std::sync::Weak<p2p_tunnel::TunnelSession>,
        from_pool: bool,
    },
}

impl RpcTarget {
    fn is_from_pool(&self) -> bool {
        matches!(self, RpcTarget::Remote { from_pool: true, .. })
    }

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
                    } => handle_power_action_async(
                        power_policy.clone(),
                        Arc::clone(power_executor),
                        action,
                        delay_secs,
                        confirm_token,
                    )
                    .await
                    .map(|result| RpcData::Power { result }),
                    other => match handle_fs_op(fs_policy, other).await {
                        Some(r) => r,
                        None => Err("unsupported RPC operation".to_string()),
                    },
                };
                res.map_err(RpcError::Remote)
            }
            RpcTarget::Remote { client, .. } => client.call(op).await,
        }
    }

    async fn read_chunk(
        &mut self,
        path: &str,
        offset: u64,
        len: u32,
    ) -> Result<ReadChunkPayload, RpcError> {
        match self {
            RpcTarget::Local { fs_policy, .. } => {
                let raw = handle_read_chunk_raw(fs_policy, path, offset, len)
                    .await
                    .map_err(RpcError::Remote)?;
                Ok(ReadChunkPayload {
                    offset: raw.offset,
                    bytes: raw.bytes,
                    eof: raw.eof,
                    total_size: raw.total_size,
                })
            }
            RpcTarget::Remote { client, .. } => client.read_chunk(path, offset, len).await,
        }
    }

    async fn thumbnail(&mut self, path: &str, max_dim: u32) -> Result<ThumbnailPayload, RpcError> {
        match self {
            RpcTarget::Local { fs_policy, .. } => {
                let raw = handle_thumbnail_raw(fs_policy, path, max_dim)
                    .await
                    .map_err(RpcError::Remote)?;
                Ok(ThumbnailPayload {
                    mime: raw.mime,
                    bytes: raw.bytes,
                    width: raw.width,
                    height: raw.height,
                })
            }
            RpcTarget::Remote { client, .. } => client.thumbnail(path, max_dim).await,
        }
    }

    /// Return a healthy remote `RpcClient` back to the per-peer idle pool.
    fn release(self) {
        if let RpcTarget::Remote {
            client,
            manager,
            peer,
            session,
            ..
        } = self
        {
            rpc_pool_checkin(&manager, &peer, session, client);
        }
    }

    /// Discard and close a broken/unsynchronized remote `RpcClient`.
    async fn close(self) {
        if let RpcTarget::Remote { mut client, .. } = self {
            client.close().await;
        }
    }
}

async fn open_rpc_target_inner(
    state: &LocalApiState,
    peer: &str,
    allow_pool: bool,
) -> Result<RpcTarget, Response> {
    if peer == state.manager.device_id() {
        let cfg = state.manager.config();
        return Ok(RpcTarget::Local {
            fs_policy: cfg.fs_policy(),
            power_policy: cfg.power_policy(),
            power_executor: state.manager.power_executor(),
        });
    }
    let Some(entry) = state.manager.get_peer(peer).await else {
        return Err(api_err(
            StatusCode::BAD_GATEWAY,
            format!("peer '{peer}' is not connected"),
        ));
    };
    if allow_pool {
        if let Some(client) = rpc_pool_checkout(&state.manager, peer, &entry.session) {
            return Ok(RpcTarget::Remote {
                client,
                manager: Arc::clone(&state.manager),
                peer: peer.to_string(),
                session: Arc::downgrade(&entry.session),
                from_pool: true,
            });
        }
    }
    match entry.session.open_tcp(CONTROL_RPC_RULE_IDX).await {
        Ok(stream) => Ok(RpcTarget::Remote {
            client: RpcClient::new(stream),
            manager: Arc::clone(&state.manager),
            peer: peer.to_string(),
            session: Arc::downgrade(&entry.session),
            from_pool: false,
        }),
        Err(e) => Err(api_err(StatusCode::BAD_GATEWAY, e.to_string())),
    }
}

async fn open_rpc_target(state: &LocalApiState, peer: &str) -> Result<RpcTarget, Response> {
    open_rpc_target_inner(state, peer, true).await
}

async fn open_fresh_rpc_target(state: &LocalApiState, peer: &str) -> Result<RpcTarget, Response> {
    open_rpc_target_inner(state, peer, false).await
}

async fn with_pooled_rpc_raw<T, F>(
    state: &LocalApiState,
    peer: &str,
    mut f: F,
) -> Result<Result<T, RpcError>, Response>
where
    F: for<'a> FnMut(
        &'a mut RpcTarget,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<T, RpcError>> + Send + 'a>,
    >,
{
    let mut rpc = open_rpc_target(state, peer).await?;
    let was_pooled = rpc.is_from_pool();
    match f(&mut rpc).await {
        Ok(val) => {
            rpc.release();
            Ok(Ok(val))
        }
        Err(err) if was_pooled && is_rpc_transport_error(&err) => {
            rpc.close().await;
            let mut fresh = open_fresh_rpc_target(state, peer).await?;
            match f(&mut fresh).await {
                Ok(val) => {
                    fresh.release();
                    Ok(Ok(val))
                }
                Err(err2) => {
                    if is_rpc_stream_reusable_error(&err2) {
                        fresh.release();
                    } else {
                        fresh.close().await;
                    }
                    Ok(Err(err2))
                }
            }
        }
        Err(err) => {
            if is_rpc_stream_reusable_error(&err) {
                rpc.release();
            } else {
                rpc.close().await;
            }
            Ok(Err(err))
        }
    }
}

async fn with_pooled_rpc<T, F>(state: &LocalApiState, peer: &str, f: F) -> Result<T, Response>
where
    F: for<'a> FnMut(
        &'a mut RpcTarget,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<T, RpcError>> + Send + 'a>,
    >,
{
    match with_pooled_rpc_raw(state, peer, f).await? {
        Ok(val) => Ok(val),
        Err(err) => Err(rpc_err_response(err)),
    }
}

async fn get_status(State(state): State<LocalApiState>) -> Json<StatusSnapshot> {
    let cfg = state.manager.network_config().await;
    let (tun_active, tun_ip, tun_error) = state.manager.tun_status().await;
    let links = state.manager.link_statuses().await;
    let controller_connected = state
        .controller
        .as_ref()
        .is_some_and(ControllerHandle::is_connected);

    Json(StatusSnapshot {
        device_id: state.manager.device_id().to_string(),
        device_name: state.manager.config().device_name.clone(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        controller_connected,
        active_mode: cfg.mode,
        tun_active,
        tun_ip,
        tun_error,
        ffmpeg_available: is_ffmpeg_available(),
        links,
    })
}

async fn post_reconnect(State(state): State<LocalApiState>) -> Response {
    if let Some(ctrl) = &state.controller {
        if ctrl.is_freshly_alive(Duration::from_secs(30)) {
            let manager = Arc::clone(&state.manager);
            tokio::spawn(async move {
                let _ = manager.execute_coordinated_repunch().await;
            });
            Json(serde_json::json!({
                "ok": true,
                "reconnecting": true,
                "mode": "fast_repunch",
            }))
            .into_response()
        } else {
            ctrl.trigger_reconnect();
            Json(serde_json::json!({
                "ok": true,
                "reconnecting": true,
                "mode": "ws_reconnect",
            }))
            .into_response()
        }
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
    modified_unix: u64,
    is_range: bool,
    inline: bool,
    etag: String,
    content_type: &'static str,
    disposition: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RangeParse {
    Satisfiable(u64, u64),
    Unsatisfiable,
    Ignore,
}

fn parse_ascii_u64(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u64>().ok()
}

/// Parse a single HTTP byte `Range` header (`bytes=<start>-<end>`, `bytes=<start>-`,
/// or `bytes=-<suffix>`) against `total_size`.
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

async fn cleanup_temp_file(rpc: &mut RpcTarget, temp_path: &str) {
    let _ = tokio::time::timeout(
        RPC_OP_TIMEOUT,
        rpc.call(RpcOp::Delete {
            path: temp_path.to_string(),
            recursive: false,
        }),
    )
    .await;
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
        .header(X_ACCEL_BUFFERING, "no");
    if plan.content_type == "image/svg+xml" || plan.content_type.starts_with("text/html") {
        builder = builder.header(header::CONTENT_SECURITY_POLICY, "sandbox");
    }
    builder
        .body(body)
        .unwrap_or_else(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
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
        .header(header::CONTENT_LENGTH, content_len.to_string())
        .header(header::ETAG, &plan.etag)
        .header(header::CONTENT_DISPOSITION, &plan.disposition)
        .header(header::CACHE_CONTROL, cache_control)
        .header(X_ACCEL_BUFFERING, "no");

    if plan.content_type == "image/svg+xml" || plan.content_type.starts_with("text/html") {
        builder = builder.header(header::CONTENT_SECURITY_POLICY, "sandbox");
    }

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
) -> Result<(Option<RpcTarget>, DownloadPlan), Response> {
    let (rpc_opt, entry) = if let Some(cached) = direct_stat_cache_get(&q.peer, &q.path) {
        (None, cached)
    } else {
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

        let was_pooled = rpc.is_from_pool();
        let mut stat_res = rpc
            .call(RpcOp::Stat {
                path: q.path.clone(),
            })
            .await;
        if let Err(ref e) = stat_res {
            if was_pooled && is_rpc_transport_error(e) {
                rpc.close().await;
                rpc = match open_fresh_rpc_target(state, &q.peer).await {
                    Ok(c) => c,
                    Err(resp) => {
                        return Err(if is_head {
                            head_error_response(resp)
                        } else {
                            resp
                        })
                    }
                };
                stat_res = rpc
                    .call(RpcOp::Stat {
                        path: q.path.clone(),
                    })
                    .await;
            }
        }

        let entry = match stat_res {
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
                if is_rpc_stream_reusable_error(&e) {
                    rpc.release();
                } else {
                    rpc.close().await;
                }
                let resp = rpc_err_response(e);
                return Err(if is_head {
                    head_error_response(resp)
                } else {
                    resp
                });
            }
        };
        if !entry.is_dir && entry.size > 0 {
            direct_stat_cache_put(&q.peer, &q.path, &entry);
        }
        (Some(rpc), entry)
    };

    if entry.is_dir {
        if let Some(rpc) = rpc_opt {
            rpc.release();
        }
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
    let modified_unix = entry.modified_unix;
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

    let plan = if if_range_allows {
        if let Some(range_hv) = headers.get(header::RANGE) {
            match range_hv
                .to_str()
                .ok()
                .map(|raw| parse_byte_range(raw, total_size))
                .unwrap_or(RangeParse::Ignore)
            {
                RangeParse::Satisfiable(start, end) => DownloadPlan {
                    status: StatusCode::PARTIAL_CONTENT,
                    start,
                    end,
                    len: end.saturating_sub(start).saturating_add(1),
                    total_size,
                    modified_unix,
                    is_range: true,
                    inline,
                    etag,
                    content_type,
                    disposition,
                },
                RangeParse::Unsatisfiable => {
                    if let Some(rpc) = rpc_opt {
                        rpc.release();
                    }
                    return Err(range_not_satisfiable_response(total_size, &etag, is_head));
                }
                RangeParse::Ignore => DownloadPlan {
                    status: StatusCode::OK,
                    start: 0,
                    end: total_size.saturating_sub(1),
                    len: total_size,
                    total_size,
                    modified_unix,
                    is_range: false,
                    inline,
                    etag,
                    content_type,
                    disposition,
                },
            }
        } else {
            DownloadPlan {
                status: StatusCode::OK,
                start: 0,
                end: total_size.saturating_sub(1),
                len: total_size,
                total_size,
                modified_unix,
                is_range: false,
                inline,
                etag,
                content_type,
                disposition,
            }
        }
    } else {
        DownloadPlan {
            status: StatusCode::OK,
            start: 0,
            end: total_size.saturating_sub(1),
            len: total_size,
            total_size,
            modified_unix,
            is_range: false,
            inline,
            etag,
            content_type,
            disposition,
        }
    };

    Ok((rpc_opt, plan))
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
    rpc: &mut RpcTarget,
    home: &str,
    case_insensitive: bool,
) -> Option<Vec<FsShortcut>> {
    let entries = match rpc
        .call(RpcOp::ListDir {
            path: home.to_string(),
        })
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

async fn fs_shortcuts(State(state): State<LocalApiState>, Query(q): Query<PeerQuery>) -> Response {
    let is_local = q.peer == state.manager.device_id();
    let mut rpc = match open_rpc_target(&state, &q.peer).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };

    let was_pooled = rpc.is_from_pool();
    let mut roots_res = rpc.call(RpcOp::ListRoots).await;
    if let Err(ref e) = roots_res {
        if was_pooled && is_rpc_transport_error(e) {
            rpc.close().await;
            rpc = match open_fresh_rpc_target(&state, &q.peer).await {
                Ok(c) => c,
                Err(resp) => return resp,
            };
            roots_res = rpc.call(RpcOp::ListRoots).await;
        }
    }
    let roots = match roots_res {
        Ok(RpcData::Roots { roots }) => roots,
        Ok(_) => {
            rpc.close().await;
            return api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response");
        }
        Err(e) => {
            if is_rpc_stream_reusable_error(&e) {
                rpc.release();
            } else {
                rpc.close().await;
            }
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
                    if let Some(found) = list_dir_home_shortcuts(&mut rpc, profile, true).await {
                        push_unique_shortcut(
                            &mut shortcuts,
                            &mut seen,
                            FsShortcut {
                                label: "Home".to_string(),
                                path: profile.to_string(),
                                kind: "home",
                            },
                            true,
                        );
                        for sc in found {
                            push_unique_shortcut(&mut shortcuts, &mut seen, sc, true);
                        }
                        probed_profile = true;
                    }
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
                    let mut candidates: Vec<_> = entries
                        .into_iter()
                        .filter(|entry| {
                            entry.is_dir
                                && !matches!(
                                    entry.name.to_ascii_lowercase().as_str(),
                                    "public"
                                        | "default"
                                        | "default user"
                                        | "all users"
                                        | "desktop.ini"
                                )
                        })
                        .collect();
                    // Prefer non-Administrator profiles first so an empty built-in profile does not win.
                    candidates.sort_by_key(|e| e.name.eq_ignore_ascii_case("administrator"));

                    let mut fallback: Option<(String, Vec<FsShortcut>)> = None;
                    let mut chosen: Option<(String, Vec<FsShortcut>)> = None;
                    for entry in candidates.into_iter().take(6) {
                        if let Some(found) =
                            list_dir_home_shortcuts(&mut rpc, &entry.path, true).await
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
                let mut fallback: Option<(String, String, Vec<FsShortcut>)> = None;
                let mut chosen: Option<(String, String, Vec<FsShortcut>)> = None;
                for user_entry in entries
                    .into_iter()
                    .filter(|e| e.is_dir && !e.name.starts_with('.') && e.name != "lost+found")
                    .take(6)
                {
                    let user_home = user_entry.path.trim_end_matches('/').to_string();
                    if let Some(found) = list_dir_home_shortcuts(&mut rpc, &user_home, false).await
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
        if let Some(sc) = probe_dir_shortcut(&mut rpc, "/root".to_string(), "root", "home").await {
            push_unique_shortcut(&mut shortcuts, &mut seen, sc, false);
        }
        if let Some(sc) = probe_dir_shortcut(&mut rpc, "/tmp".to_string(), "tmp", "tmp").await {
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
        if let Ok(RpcData::DirEntries { entries }) = rpc
            .call(RpcOp::ListDir {
                path: android_root.clone(),
            })
            .await
        {
            for sc in match_shortcut_entries(&entries, ANDROID_SHORTCUT_FOLDERS, true) {
                push_unique_shortcut(&mut shortcuts, &mut seen, sc, false);
            }
        }
    }

    rpc.release();
    Json(serde_json::json!({
        "ok": true,
        "roots": roots,
        "shortcuts": shortcuts,
    }))
    .into_response()
}

async fn fs_roots(State(state): State<LocalApiState>, Query(q): Query<PeerQuery>) -> Response {
    match with_pooled_rpc(&state, &q.peer, |rpc| {
        Box::pin(async move { rpc.call(RpcOp::ListRoots).await })
    })
    .await
    {
        Ok(RpcData::Roots { roots }) => {
            Json(serde_json::json!({ "ok": true, "roots": roots })).into_response()
        }
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(resp) => resp,
    }
}

async fn fs_list(State(state): State<LocalApiState>, Query(q): Query<PeerPathQuery>) -> Response {
    let path = q.path;
    match with_pooled_rpc(&state, &q.peer, |rpc| {
        let path = path.clone();
        Box::pin(async move { rpc.call(RpcOp::ListDir { path }).await })
    })
    .await
    {
        Ok(RpcData::DirEntries { entries }) => {
            Json(serde_json::json!({ "ok": true, "entries": entries })).into_response()
        }
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(resp) => resp,
    }
}

async fn fs_stat(State(state): State<LocalApiState>, Query(q): Query<PeerPathQuery>) -> Response {
    let path = q.path;
    match with_pooled_rpc(&state, &q.peer, |rpc| {
        let path = path.clone();
        Box::pin(async move { rpc.call(RpcOp::Stat { path }).await })
    })
    .await
    {
        Ok(RpcData::FileStat { entry }) => {
            Json(serde_json::json!({ "ok": true, "entry": entry })).into_response()
        }
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(resp) => resp,
    }
}

fn build_thumb_ok_response(mime: &str, etag: &str, bytes: Bytes) -> Response {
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

fn build_thumb_not_modified_response(etag: &str) -> Response {
    Response::builder()
        .status(StatusCode::NOT_MODIFIED)
        .header(header::CACHE_CONTROL, "private, max-age=3600")
        .header(header::ETAG, etag)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::empty())
        .unwrap_or_else(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

fn is_unknown_op_error_msg(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("unknown variant")
        || lower.contains("unknown op")
        || lower.contains("unsupported rpc")
        || lower.contains("unsupported file proxy operation")
}

fn classify_thumb_rpc_err(peer: &str, err: RpcError) -> Response {
    match err {
        RpcError::UnexpectedEof => {
            mark_peer_thumb_unsupported(peer);
            api_err(
                StatusCode::NOT_IMPLEMENTED,
                "remote peer does not support thumbnails",
            )
        }
        RpcError::Remote(msg) => {
            let lower = msg.to_ascii_lowercase();
            if is_unknown_op_error_msg(&lower) {
                mark_peer_thumb_unsupported(peer);
                api_err(StatusCode::NOT_IMPLEMENTED, msg)
            } else if lower.contains("thumbnail busy") {
                api_err(StatusCode::SERVICE_UNAVAILABLE, msg)
            } else if lower.contains("thumbnail unsupported") {
                api_err(StatusCode::UNSUPPORTED_MEDIA_TYPE, msg)
            } else {
                api_err(classify_rpc_message(&msg), msg)
            }
        }
        other => api_err(StatusCode::BAD_GATEWAY, other.to_string()),
    }
}

async fn fs_thumb(
    State(state): State<LocalApiState>,
    Query(q): Query<PeerThumbQuery>,
    headers: HeaderMap,
) -> Response {
    if is_peer_thumb_unsupported(&q.peer) {
        return api_err(
            StatusCode::NOT_IMPLEMENTED,
            "remote peer does not support thumbnails",
        );
    }

    let max_dim = clamp_thumb_dim(q.w);

    let entry = if let Some(cached) = direct_stat_cache_get(&q.peer, &q.path) {
        cached
    } else {
        let stat_path = q.path.clone();
        let entry = match with_pooled_rpc(&state, &q.peer, |rpc| {
            let path = stat_path.clone();
            Box::pin(async move { rpc.call(RpcOp::Stat { path }).await })
        })
        .await
        {
            Ok(RpcData::FileStat { entry }) => entry,
            Ok(_) => return api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
            Err(resp) => return resp,
        };
        if !entry.is_dir && entry.size > 0 {
            direct_stat_cache_put(&q.peer, &q.path, &entry);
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
        return build_thumb_not_modified_response(&etag);
    }

    let cache_key: ThumbCacheKey = (
        q.peer.clone(),
        q.path.clone(),
        entry.size,
        entry.modified_unix,
        max_dim,
    );
    let cached_hit = direct_thumb_cache()
        .lock()
        .ok()
        .and_then(|mut guard| guard.get(&cache_key));
    if let Some(hit) = cached_hit {
        return build_thumb_ok_response(&hit.mime, &etag, hit.bytes);
    }

    let thumb_path = q.path.clone();
    let res = match with_pooled_rpc_raw(&state, &q.peer, |rpc| {
        let path = thumb_path.clone();
        Box::pin(async move { rpc.thumbnail(&path, max_dim).await })
    })
    .await
    {
        Ok(res) => res,
        Err(resp) => return resp,
    };

    match res {
        Ok(thumb) => {
            let bytes = Bytes::from(thumb.bytes);
            let content_type = if thumb.mime.trim().is_empty() {
                "image/jpeg".to_string()
            } else {
                thumb.mime
            };
            if let Ok(mut guard) = direct_thumb_cache().lock() {
                guard.put(
                    cache_key,
                    CachedThumb {
                        mime: content_type.clone(),
                        bytes: bytes.clone(),
                    },
                );
            }
            build_thumb_ok_response(&content_type, &etag, bytes)
        }
        Err(e) => classify_thumb_rpc_err(&q.peer, e),
    }
}

async fn fs_download_head(
    State(state): State<LocalApiState>,
    Query(q): Query<PeerPathQuery>,
    headers: HeaderMap,
) -> Response {
    if parse_compat_mode(q.compat.as_deref()).is_some() {
        if find_ffmpeg_in_path().is_none() {
            return head_error_response(api_err(
                StatusCode::NOT_IMPLEMENTED,
                "本机未安装 ffmpeg，请复制直链使用 VLC / PotPlayer 播放",
            ));
        }
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "video/mp4")
            .header(header::CONTENT_DISPOSITION, "inline")
            .header(header::CACHE_CONTROL, "no-store")
            .body(Body::empty())
            .unwrap_or_else(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()));
    }
    let (rpc_opt, plan) = match prepare_download(&state, &q, &headers, true).await {
        Ok(res) => res,
        Err(resp) => return resp,
    };
    if let Some(rpc) = rpc_opt {
        rpc.release();
    }
    build_download_response(&plan, None, Body::empty())
}

async fn fs_download_compat(
    state: &LocalApiState,
    q: &PeerPathQuery,
    headers: &HeaderMap,
    mode: CompatMode,
) -> Response {
    let Some(ffmpeg_path) = find_ffmpeg_in_path() else {
        return api_err(
            StatusCode::NOT_IMPLEMENTED,
            "本机未安装 ffmpeg，请复制直链使用 VLC / PotPlayer 播放",
        );
    };

    let port = resolve_loopback_port(headers, &state.manager.config().local_api_listen);
    let self_url = format!(
        "http://127.0.0.1:{port}/local-api/fs/download?peer={}&path={}&inline=1",
        percent_encode_query_component(&q.peer),
        percent_encode_query_component(&q.path),
    );

    let mut cmd = tokio::process::Command::new(&ffmpeg_path);
    cmd.arg("-hide_banner").arg("-loglevel").arg("error").args([
        "-fflags",
        "+genpts+discardcorrupt",
        "-err_detect",
        "ignore_err",
        "-analyzeduration",
        "2M",
        "-probesize",
        "2M",
    ]);
    if !state.master_token.is_empty() {
        cmd.arg("-headers")
            .arg(format!("Authorization: Bearer {}\r\n", state.master_token));
    }
    if let Some(start_secs) = parse_start_seconds(q.start.as_deref()) {
        cmd.arg("-ss").arg(format!("{start_secs:.3}"));
    }
    cmd.arg("-i").arg(&self_url);
    match mode {
        CompatMode::Remux => {
            cmd.args([
                "-map",
                "0:v:0?",
                "-map",
                "0:a:0?",
                "-sn",
                "-dn",
                "-c:v",
                "copy",
                "-c:a",
                "aac",
                "-ac",
                "2",
                "-b:a",
                "192k",
                "-movflags",
                "frag_keyframe+empty_moov+default_base_moof",
                "-flush_packets",
                "1",
                "-f",
                "mp4",
                "pipe:1",
            ]);
        }
        CompatMode::Transcode => {
            cmd.args([
                "-map",
                "0:v:0?",
                "-map",
                "0:a:0?",
                "-sn",
                "-dn",
                "-threads",
                "0",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-tune",
                "zerolatency",
                "-crf",
                "23",
                "-maxrate",
                "12M",
                "-bufsize",
                "24M",
                "-g",
                "60",
                "-pix_fmt",
                "yuv420p",
                "-vf",
                "scale='min(1920,iw)':-2",
                "-c:a",
                "aac",
                "-ac",
                "2",
                "-b:a",
                "192k",
                "-movflags",
                "frag_keyframe+empty_moov+default_base_moof",
                "-flush_packets",
                "1",
                "-f",
                "mp4",
                "pipe:1",
            ]);
        }
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);

    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return api_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("failed to start ffmpeg: {e}"),
            );
        }
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.start_kill();
        return api_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "failed to capture ffmpeg stdout",
        );
    };

    let byte_stream = stream::unfold(
        (KillOnDropChild(child), stdout),
        |(mut child_guard, mut stdout)| async move {
            let mut buf = vec![0u8; 64 * 1024];
            match stdout.read(&mut buf).await {
                Ok(0) => {
                    let _ = child_guard.0.wait().await;
                    None
                }
                Ok(n) => {
                    buf.truncate(n);
                    Some((
                        Ok::<Bytes, std::io::Error>(Bytes::from(buf)),
                        (child_guard, stdout),
                    ))
                }
                Err(e) => {
                    let _ = child_guard.0.start_kill();
                    Some((Err(e), (child_guard, stdout)))
                }
            }
        },
    );

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "video/mp4")
        .header(header::CONTENT_DISPOSITION, "inline")
        .header(header::CACHE_CONTROL, "no-store, no-transform")
        .header(X_ACCEL_BUFFERING, "no")
        .body(Body::from_stream(byte_stream))
        .unwrap_or_else(|e| api_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

async fn fs_download(
    State(state): State<LocalApiState>,
    Query(q): Query<PeerPathQuery>,
    headers: HeaderMap,
) -> Response {
    if let Some(mode) = parse_compat_mode(q.compat.as_deref()) {
        return fs_download_compat(&state, &q, &headers, mode).await;
    }

    let (rpc_opt, mut plan) = match prepare_download(&state, &q, &headers, false).await {
        Ok(res) => res,
        Err(resp) => return resp,
    };
    let mut rpc = match rpc_opt {
        Some(c) => c,
        None => match open_rpc_target(&state, &q.peer).await {
            Ok(c) => c,
            Err(resp) => return resp,
        },
    };

    // Preserve `x-content-sha256` on small non-Range attachment downloads (<= 2 MiB) for compatibility.
    // Inline previews (`inline=1`) stream immediately without waiting to buffer the whole file.
    let inline = is_inline_flag(q.inline.as_deref());
    if !plan.is_range && !inline && plan.total_size <= SHA256_BUFFER_LIMIT {
        if plan.total_size == 0 {
            // Probe once so virtual files (`/proc/*`, `/sys/*`) reporting size 0 still stream.
            let was_pooled = rpc.is_from_pool();
            let mut probe = tokio::time::timeout(
                RPC_OP_TIMEOUT,
                rpc.read_chunk(&q.path, 0, DEFAULT_CHUNK_SIZE as u32),
            )
            .await;
            if let Ok(Err(ref e)) = probe {
                if was_pooled && is_rpc_transport_error(e) {
                    rpc.close().await;
                    rpc = match open_fresh_rpc_target(&state, &q.peer).await {
                        Ok(c) => c,
                        Err(resp) => return resp,
                    };
                    probe = tokio::time::timeout(
                        RPC_OP_TIMEOUT,
                        rpc.read_chunk(&q.path, 0, DEFAULT_CHUNK_SIZE as u32),
                    )
                    .await;
                }
            }
            let (first_chunk, first_eof) = match probe {
                Ok(Ok(chunk)) => (chunk.bytes, chunk.eof),
                Ok(Err(e)) => {
                    if is_rpc_stream_reusable_error(&e) {
                        rpc.release();
                    } else {
                        rpc.close().await;
                    }
                    return rpc_err_response(e);
                }
                Err(_) => {
                    rpc.close().await;
                    return api_err(StatusCode::GATEWAY_TIMEOUT, "read chunk timed out");
                }
            };

            if first_chunk.is_empty() {
                rpc.release();
                let sha = hex::encode(Sha256::digest([]));
                return build_download_response(&plan, Some(&sha), Body::empty());
            }

            let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(8);
            let path = q.path.clone();
            tokio::spawn(async move {
                let mut offset = first_chunk.len() as u64;
                if tx.send(Ok(Bytes::from(first_chunk))).await.is_err() || first_eof {
                    rpc.release();
                    return;
                }
                let mut clean_done = false;
                loop {
                    let read_res = tokio::select! {
                        _ = tx.closed() => {
                            rpc.close().await;
                            return;
                        }
                        res = tokio::time::timeout(
                            RPC_OP_TIMEOUT,
                            rpc.read_chunk(&path, offset, DEFAULT_CHUNK_SIZE as u32),
                        ) => res,
                    };
                    match read_res {
                        Ok(Ok(chunk)) => {
                            if chunk.bytes.is_empty() {
                                clean_done = true;
                                break;
                            }
                            offset = offset.saturating_add(chunk.bytes.len() as u64);
                            if tx.send(Ok(Bytes::from(chunk.bytes))).await.is_err() {
                                clean_done = true;
                                break;
                            }
                            if chunk.eof {
                                clean_done = true;
                                break;
                            }
                        }
                        Ok(Err(e)) => {
                            let _ = tx.send(Err(std::io::Error::other(e.to_string()))).await;
                            break;
                        }
                        Err(_) => {
                            let _ = tx
                                .send(Err(std::io::Error::new(
                                    std::io::ErrorKind::TimedOut,
                                    "read chunk timed out",
                                )))
                                .await;
                            break;
                        }
                    }
                }
                if clean_done {
                    rpc.release();
                } else {
                    rpc.close().await;
                }
            });
            let body_stream = stream::unfold(rx, |mut rx| async move {
                rx.recv().await.map(|item| (item, rx))
            });
            return build_virtual_download_response(&plan, Body::from_stream(body_stream));
        }

        let mut content = Vec::with_capacity(plan.total_size as usize);
        let mut offset = 0u64;
        let mut retried_first = false;
        let mut stream_healthy = true;
        let err: Option<(StatusCode, String)> = loop {
            let was_pooled = offset == 0 && !retried_first && rpc.is_from_pool();
            let read_res = tokio::time::timeout(
                RPC_OP_TIMEOUT,
                rpc.read_chunk(&q.path, offset, STREAM_CHUNK_SIZE as u32),
            )
            .await;
            match read_res {
                Ok(Ok(chunk)) => {
                    if (content.len() as u64).saturating_add(chunk.bytes.len() as u64)
                        > SHA256_BUFFER_LIMIT
                    {
                        break Some((
                            StatusCode::BAD_GATEWAY,
                            "file grew beyond small-file buffer limit during download".to_string(),
                        ));
                    }
                    offset = offset.saturating_add(chunk.bytes.len() as u64);
                    content.extend_from_slice(&chunk.bytes);
                    if chunk.eof {
                        break None;
                    }
                }
                Ok(Err(e)) if was_pooled && is_rpc_transport_error(&e) => {
                    retried_first = true;
                    rpc.close().await;
                    match open_fresh_rpc_target(&state, &q.peer).await {
                        Ok(fresh) => {
                            rpc = fresh;
                            continue;
                        }
                        Err(_) => {
                            return api_err(
                                StatusCode::BAD_GATEWAY,
                                format!("peer '{}' reconnect failed", q.peer),
                            );
                        }
                    }
                }
                Ok(Err(RpcError::Remote(msg))) => {
                    let status = classify_rpc_message(&msg);
                    break Some((status, msg));
                }
                Ok(Err(e)) => {
                    stream_healthy = false;
                    break Some((StatusCode::BAD_GATEWAY, e.to_string()));
                }
                Err(_) => {
                    stream_healthy = false;
                    break Some((
                        StatusCode::GATEWAY_TIMEOUT,
                        "read chunk timed out".to_string(),
                    ));
                }
            }
        };
        if stream_healthy {
            rpc.release();
        } else {
            rpc.close().await;
        }

        if let Some((status, msg)) = err {
            return api_err(status, msg);
        }

        if content.len() as u64 != plan.total_size {
            plan.etag = format!("\"{}-{}\"", content.len(), plan.modified_unix);
        }
        plan.len = content.len() as u64;
        let sha = hex::encode(Sha256::digest(&content));
        return build_download_response(&plan, Some(&sha), Body::from(content));
    }

    // Stream Range requests and files > 2 MiB with concurrent pipelined RPC workers
    // so video first-frame probes and sustained reads never stall on serial 1-RTT-per-chunk I/O.
    let (tx, rx) =
        tokio::sync::mpsc::channel::<Result<Bytes, std::io::Error>>(STREAM_READ_AHEAD_CHUNKS);
    let state_bg = state.clone();
    let peer = q.peer.clone();
    let path = q.path.clone();
    let start = plan.start;
    let remaining_init = plan.len;

    tokio::spawn(async move {
        let rpc_pool: Arc<tokio::sync::Mutex<Vec<RpcTarget>>> =
            Arc::new(tokio::sync::Mutex::new(vec![rpc]));
        let mut next_offset = start;
        let mut scheduled_remaining = remaining_init;
        let mut scheduled_chunks: usize = 0;
        let mut completed_chunks: usize = 0;
        let mut inflight: std::collections::VecDeque<(
            u32,
            tokio::task::JoinHandle<Result<ReadChunkPayload, std::io::Error>>,
        )> = std::collections::VecDeque::with_capacity(DIRECT_STREAM_PIPELINE_DEPTH);

        let spawn_next = |target_depth: usize,
                          next_offset: &mut u64,
                          scheduled_remaining: &mut u64,
                          scheduled_chunks: &mut usize,
                          inflight: &mut std::collections::VecDeque<(
            u32,
            tokio::task::JoinHandle<Result<ReadChunkPayload, std::io::Error>>,
        )>| {
            while inflight.len() < target_depth && *scheduled_remaining > 0 {
                let chunk_cap = progressive_stream_chunk_size(*scheduled_chunks) as u64;
                *scheduled_chunks = scheduled_chunks.saturating_add(1);
                let want = (*scheduled_remaining).min(chunk_cap) as u32;
                let req_offset = *next_offset;
                *next_offset = next_offset.saturating_add(want as u64);
                *scheduled_remaining = scheduled_remaining.saturating_sub(want as u64);

                let pool = Arc::clone(&rpc_pool);
                let st = state_bg.clone();
                let pr = peer.clone();
                let p = path.clone();
                let handle = tokio::spawn(async move {
                    let mut worker_rpc = {
                        let mut guard = pool.lock().await;
                        guard.pop()
                    };
                    if worker_rpc.is_none() {
                        match open_rpc_target(&st, &pr).await {
                            Ok(c) => worker_rpc = Some(c),
                            Err(_) => {
                                return Err(std::io::Error::other(
                                    "failed to open peer RPC stream for chunk",
                                ));
                            }
                        }
                    }
                    let mut conn = worker_rpc.unwrap();
                    let was_pooled = conn.is_from_pool();
                    let mut res = tokio::time::timeout(
                        RPC_OP_TIMEOUT,
                        conn.read_chunk(&p, req_offset, want),
                    )
                    .await;
                    if let Ok(Err(ref e)) = res {
                        if was_pooled && is_rpc_transport_error(e) {
                            conn.close().await;
                            conn = match open_fresh_rpc_target(&st, &pr).await {
                                Ok(c) => c,
                                Err(_) => {
                                    return Err(std::io::Error::other(
                                        "failed to reopen peer RPC stream for chunk",
                                    ));
                                }
                            };
                            res = tokio::time::timeout(
                                RPC_OP_TIMEOUT,
                                conn.read_chunk(&p, req_offset, want),
                            )
                            .await;
                        }
                    }
                    match res {
                        Ok(Ok(data)) => {
                            let mut guard = pool.lock().await;
                            if guard.len() < DIRECT_STREAM_PIPELINE_DEPTH {
                                guard.push(conn);
                            } else {
                                drop(guard);
                                conn.release();
                            }
                            Ok(data)
                        }
                        Ok(Err(e)) => {
                            if is_rpc_stream_reusable_error(&e) {
                                conn.release();
                            } else {
                                conn.close().await;
                            }
                            Err(std::io::Error::other(e.to_string()))
                        }
                        Err(_) => {
                            conn.close().await;
                            Err(std::io::Error::new(
                                std::io::ErrorKind::TimedOut,
                                "read chunk timed out",
                            ))
                        }
                    }
                });
                inflight.push_back((want, handle));
            }
        };

        spawn_next(
            direct_stream_pipeline_depth(completed_chunks, remaining_init),
            &mut next_offset,
            &mut scheduled_remaining,
            &mut scheduled_chunks,
            &mut inflight,
        );
        let mut remaining = remaining_init;

        while let Some((expected_len, mut handle)) = inflight.pop_front() {
            if completed_chunks > 0 {
                spawn_next(
                    direct_stream_pipeline_depth(completed_chunks, remaining),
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
                            "direct stream chunk task failed: {e}"
                        ))))
                        .await;
                    break;
                }
            };
            match read_res {
                Ok(chunk_payload) => {
                    let chunk = chunk_payload.bytes;
                    let eof = chunk_payload.eof;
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
                    remaining = remaining.saturating_sub(take as u64);
                    completed_chunks = completed_chunks.saturating_add(1);
                    let payload = if take == chunk.len() {
                        Bytes::from(chunk)
                    } else {
                        Bytes::copy_from_slice(&chunk[..take])
                    };
                    if tx.send(Ok(payload)).await.is_err() {
                        break;
                    }
                    if (eof || (take as u32) < expected_len) && remaining > 0 {
                        let _ = tx
                            .send(Err(std::io::Error::new(
                                std::io::ErrorKind::UnexpectedEof,
                                "unexpected EOF during streaming download",
                            )))
                            .await;
                        break;
                    }
                    spawn_next(
                        direct_stream_pipeline_depth(completed_chunks, remaining),
                        &mut next_offset,
                        &mut scheduled_remaining,
                        &mut scheduled_chunks,
                        &mut inflight,
                    );
                }
                Err(e) => {
                    let _ = tx.send(Err(e)).await;
                    break;
                }
            }
        }
        while let Some((_, h)) = inflight.pop_front() {
            h.abort();
        }
        let leftover = {
            let mut guard = rpc_pool.lock().await;
            std::mem::take(&mut *guard)
        };
        for conn in leftover {
            conn.release();
        }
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
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("application/json"));

    if is_json {
        if let Some(cl) = parse_content_length_header(&headers) {
            if cl > MAX_JSON_UPLOAD_BYTES as u64 {
                return api_err(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    format!(
                        "upload Content-Length ({cl}) exceeds maximum allowed JSON size ({MAX_JSON_UPLOAD_BYTES} bytes)"
                    ),
                );
            }
        }
    }

    direct_stat_cache_invalidate(&q.peer, &q.path);
    let temp_path = match build_upload_temp_path(&q.path) {
        Ok(p) => p,
        Err((status, msg)) => return api_err(status, msg),
    };

    let mut rpc = match open_rpc_target(&state, &q.peer).await {
        Ok(c) => c,
        Err(resp) => return resp,
    };

    if is_json {
        let bytes = match to_bytes(body, MAX_JSON_UPLOAD_BYTES).await {
            Ok(b) => b,
            Err(e) => {
                rpc.close().await;
                return api_err(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    format!(
                        "JSON upload body exceeded limit ({MAX_JSON_UPLOAD_BYTES} bytes) or failed: {e}"
                    ),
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
            write_single_chunk(
                &mut rpc,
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
                let end = (offset + DEFAULT_CHUNK_SIZE).min(payload.len());
                let is_first = offset == 0;
                let is_last = end == payload.len();
                res = write_single_chunk(
                    &mut rpc,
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
            cleanup_temp_file(&mut rpc, &temp_path).await;
            rpc.close().await;
            return api_err(status, msg);
        }

        let rename_res = rpc
            .call(RpcOp::Rename {
                from: temp_path.clone(),
                to: q.path,
            })
            .await;
        if matches!(rename_res, Ok(RpcData::Unit)) {
            rpc.release();
        } else {
            cleanup_temp_file(&mut rpc, &temp_path).await;
            rpc.close().await;
        }

        return match rename_res {
            Ok(RpcData::Unit) => Json(serde_json::json!({
                "ok": true,
                "bytes_written": payload.len(),
                "sha256": expected_sha,
            }))
            .into_response(),
            Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
            Err(e) => rpc_err_response(e),
        };
    }

    // Raw binary streaming upload: forward 512 KiB chunks incrementally with zero full-file RAM buffering.
    let mut stream = body.into_data_stream();
    let mut hasher = Sha256::new();
    let mut pending = Vec::with_capacity(UPLOAD_STREAM_CHUNK_SIZE);
    let mut offset = 0u64;
    let mut total_bytes = 0u64;
    let mut write_err: Option<(StatusCode, String)> = None;
    let mut wrote_any = false;

    while let Some(frame_res) = stream.next().await {
        let frame = match frame_res {
            Ok(f) => f,
            Err(e) => {
                write_err = Some((StatusCode::BAD_REQUEST, format!("stream read error: {e}")));
                break;
            }
        };
        total_bytes = total_bytes.saturating_add(frame.len() as u64);
        hasher.update(&frame);

        let mut slice = &frame[..];
        while !slice.is_empty() {
            let space = UPLOAD_STREAM_CHUNK_SIZE.saturating_sub(pending.len());
            if space == 0 {
                // Buffer full AND more bytes remain, so this chunk is definitely not the last.
                wrote_any = true;
                if let Err(e) =
                    write_single_chunk(&mut rpc, &temp_path, offset, &pending, offset == 0, None)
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
            cleanup_temp_file(&mut rpc, &temp_path).await;
        }
        rpc.close().await;
        return api_err(status, msg);
    }

    let expected_sha = hex::encode(hasher.finalize());
    if let Err((status, msg)) = write_single_chunk(
        &mut rpc,
        &temp_path,
        offset,
        &pending,
        offset == 0,
        Some(expected_sha.clone()),
    )
    .await
    {
        cleanup_temp_file(&mut rpc, &temp_path).await;
        rpc.close().await;
        return api_err(status, msg);
    }

    let rename_res = rpc
        .call(RpcOp::Rename {
            from: temp_path.clone(),
            to: q.path,
        })
        .await;
    if matches!(rename_res, Ok(RpcData::Unit)) {
        rpc.release();
    } else {
        cleanup_temp_file(&mut rpc, &temp_path).await;
        rpc.close().await;
    }

    match rename_res {
        Ok(RpcData::Unit) => Json(serde_json::json!({
            "ok": true,
            "bytes_written": total_bytes,
            "sha256": expected_sha,
        }))
        .into_response(),
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(e) => rpc_err_response(e),
    }
}

async fn fs_mkdir(State(state): State<LocalApiState>, Json(req): Json<MkdirRequest>) -> Response {
    direct_stat_cache_invalidate(&req.peer, &req.path);
    let path = req.path;
    match with_pooled_rpc(&state, &req.peer, |rpc| {
        let path = path.clone();
        Box::pin(async move { rpc.call(RpcOp::Mkdir { path }).await })
    })
    .await
    {
        Ok(RpcData::Unit) => Json(serde_json::json!({ "ok": true })).into_response(),
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(resp) => resp,
    }
}

async fn fs_rename(State(state): State<LocalApiState>, Json(req): Json<RenameRequest>) -> Response {
    direct_stat_cache_invalidate(&req.peer, &req.from);
    direct_stat_cache_invalidate(&req.peer, &req.to);
    let from = req.from;
    let to = req.to;
    match with_pooled_rpc(&state, &req.peer, |rpc| {
        let from = from.clone();
        let to = to.clone();
        Box::pin(async move { rpc.call(RpcOp::Rename { from, to }).await })
    })
    .await
    {
        Ok(RpcData::Unit) => Json(serde_json::json!({ "ok": true })).into_response(),
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(resp) => resp,
    }
}

async fn fs_delete(State(state): State<LocalApiState>, Json(req): Json<DeleteRequest>) -> Response {
    direct_stat_cache_invalidate(&req.peer, &req.path);
    let path = req.path;
    let recursive = req.recursive;
    match with_pooled_rpc(&state, &req.peer, |rpc| {
        let path = path.clone();
        Box::pin(async move { rpc.call(RpcOp::Delete { path, recursive }).await })
    })
    .await
    {
        Ok(RpcData::Unit) => Json(serde_json::json!({ "ok": true })).into_response(),
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(resp) => resp,
    }
}

async fn post_power(State(state): State<LocalApiState>, Json(req): Json<PowerRequest>) -> Response {
    let action = req.action;
    let delay_secs = req.delay_secs;
    let confirm_token = req.confirm_token;
    match with_pooled_rpc(&state, &req.peer, |rpc| {
        let confirm_token = confirm_token.clone();
        Box::pin(async move {
            rpc.call(RpcOp::PowerAction {
                action,
                delay_secs,
                confirm_token,
            })
            .await
        })
    })
    .await
    {
        Ok(RpcData::Power { result }) => {
            Json(serde_json::json!({ "ok": true, "result": result })).into_response()
        }
        Ok(_) => api_err(StatusCode::BAD_GATEWAY, "unexpected RPC response"),
        Err(resp) => resp,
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
            parse_byte_range("bytes=65536-131071", 131_072),
            RangeParse::Satisfiable(65536, 131_071)
        );
        assert_eq!(
            parse_byte_range("bytes=0-999999", 100),
            RangeParse::Satisfiable(0, 99)
        );
        assert_eq!(
            parse_byte_range("bytes=50-", 100),
            RangeParse::Satisfiable(50, 99)
        );
        assert_eq!(
            parse_byte_range("bytes=-128", 1000),
            RangeParse::Satisfiable(872, 999)
        );
        assert_eq!(
            parse_byte_range("bytes=-128", 50),
            RangeParse::Satisfiable(0, 49)
        );
        assert_eq!(
            parse_byte_range("Bytes=0-0", 1),
            RangeParse::Satisfiable(0, 0)
        );

        assert_eq!(parse_byte_range("bytes=0-0", 0), RangeParse::Unsatisfiable);
        assert_eq!(parse_byte_range("bytes=-10", 0), RangeParse::Unsatisfiable);
        assert_eq!(parse_byte_range("bytes=-0", 100), RangeParse::Unsatisfiable);
        assert_eq!(
            parse_byte_range("bytes=100-", 100),
            RangeParse::Unsatisfiable
        );
        assert_eq!(
            parse_byte_range("bytes=100-200", 100),
            RangeParse::Unsatisfiable
        );
        assert_eq!(parse_byte_range("bytes=20-10", 100), RangeParse::Ignore);
        assert_eq!(parse_byte_range("bytes=-", 100), RangeParse::Ignore);
        assert_eq!(parse_byte_range("bytes=0-1,2-3", 100), RangeParse::Ignore);
        assert_eq!(parse_byte_range("bytes=+0-10", 100), RangeParse::Ignore);
        assert_eq!(parse_byte_range("items=0-10", 100), RangeParse::Ignore);
    }

    #[test]
    fn origin_normalization_and_token_extraction() {
        assert_eq!(
            extract_origin("http://panel.example:80/api"),
            Some("http://panel.example".to_string())
        );
        assert_eq!(
            extract_origin("https://panel.example:443/"),
            Some("https://panel.example".to_string())
        );
        assert_eq!(
            extract_origin("wss://panel.example:443/ws/agent"),
            Some("https://panel.example".to_string())
        );
        assert_eq!(
            extract_origin("ws://127.0.0.1:80/ws"),
            Some("http://127.0.0.1".to_string())
        );
        assert_eq!(extract_origin("https://user:pass@panel.example"), None);

        assert_eq!(parse_origin_header("https://panel.example/path"), None);
        assert_eq!(parse_origin_header("https://user@panel.example"), None);
        assert_eq!(parse_origin_header("ws://panel.example"), None);
        let multi_origins = collect_allowed_controller_origins(&[
            "https://panel.example:443/".to_string(),
            "https://direct.example:18080/ws".to_string(),
            "https://panel.example".to_string(),
        ]);
        assert_eq!(
            multi_origins,
            vec![
                "https://panel.example".to_string(),
                "https://direct.example:18080".to_string(),
            ]
        );
        assert!(is_allowed_origin(
            "https://panel.example:443",
            &multi_origins
        ));
        assert!(is_allowed_origin(
            "https://direct.example:18080",
            &multi_origins
        ));
        assert!(is_allowed_origin("http://localhost:5173", &[]));
        assert!(!is_allowed_origin("https://evil.example", &multi_origins));

        // direct_thumb_unsupported_cache stays capped at 256 entries.
        let mut unsupported_map = std::collections::HashMap::new();
        let base_t = std::time::Instant::now();
        for i in 0..300usize {
            mark_peer_thumb_unsupported_in(
                &mut unsupported_map,
                &format!("peer-{i}"),
                base_t + Duration::from_millis(i as u64),
            );
        }
        assert_eq!(unsupported_map.len(), THUMB_UNSUPPORTED_CACHE_MAX);
        assert!(unsupported_map.contains_key("peer-299"));
        assert!(!unsupported_map.contains_key("peer-0"));

        let mut h = HeaderMap::new();
        h.insert(header::AUTHORIZATION, "bEaReR  sec%201".parse().unwrap());
        assert_eq!(
            extract_local_api_token(&h, &Method::GET, "/local-api/status", None).as_deref(),
            Some("sec%201")
        );

        let mut h2 = HeaderMap::new();
        h2.insert(X_LOCAL_API_TOKEN, "hdr-tok".parse().unwrap());
        assert_eq!(
            extract_local_api_token(&h2, &Method::POST, "/local-api/fs/mkdir", None).as_deref(),
            Some("hdr-tok")
        );

        let mut h3 = HeaderMap::new();
        h3.insert(X_MASTER_TOKEN, "master-hdr-tok".parse().unwrap());
        assert_eq!(
            extract_local_api_token(&h3, &Method::GET, "/local-api/status", None).as_deref(),
            Some("master-hdr-tok")
        );

        let empty = HeaderMap::new();
        assert_eq!(
            extract_local_api_token(
                &empty,
                &Method::GET,
                "/local-api/fs/download",
                Some("peer=a&token=q%2Btok")
            )
            .as_deref(),
            Some("q+tok")
        );
        assert_eq!(
            extract_local_api_token(
                &empty,
                &Method::HEAD,
                "/local-api/fs/download",
                Some("token=h-tok")
            )
            .as_deref(),
            Some("h-tok")
        );
        assert_eq!(
            extract_local_api_token(
                &empty,
                &Method::GET,
                "/local-api/status",
                Some("token=q-tok")
            ),
            None
        );
        assert_eq!(
            extract_local_api_token(
                &empty,
                &Method::POST,
                "/local-api/fs/download",
                Some("token=q-tok")
            ),
            None
        );
    }

    #[test]
    fn if_range_matches_weak_and_strong_etags() {
        assert!(if_range_matches_etag("\"42-100\"", "\"42-100\""));
        assert!(if_range_matches_etag("W/\"42-100\"", "\"42-100\""));
        assert!(!if_range_matches_etag("\"43-100\"", "\"42-100\""));
        assert!(!if_range_matches_etag(
            "Wed, 21 Oct 2015 07:28:00 GMT",
            "\"42-100\""
        ));
    }

    #[test]
    fn windows_drive_root_detection() {
        assert!(is_windows_drive_root("C:\\"));
        assert!(is_windows_drive_root("d:/"));
        assert!(is_windows_drive_root("E:"));
        assert!(!is_windows_drive_root("/"));
        assert!(!is_windows_drive_root("C:\\Users"));
    }

    #[tokio::test]
    async fn loopback_proxy_forwards_web_and_api_while_keeping_local_api_protected() {
        use axum::http::header::AUTHORIZATION;
        use axum::response::Html;
        use tokio::net::TcpListener;

        let upstream = Router::new()
            .route("/", get(|| async { Html("<h1>mock console</h1>") }))
            .route(
                "/api/v1/devices",
                get(|headers: HeaderMap| async move {
                    let auth = headers
                        .get(AUTHORIZATION)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    Json(serde_json::json!({ "ok": true, "auth": auth }))
                }),
            );

        let upstream_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let upstream_addr = upstream_listener.local_addr().unwrap();
        let upstream_handle = tokio::spawn(async move {
            axum::serve(upstream_listener, upstream).await.unwrap();
        });

        let cfg = crate::config::AgentConfig {
            device_id: "proxy-test-node".to_string(),
            controller_url: format!("ws://{upstream_addr}"),
            master_token: "test-local-token".to_string(),
            ..crate::config::AgentConfig::default()
        };
        let manager = Arc::new(SessionManager::new(cfg).unwrap());
        let state = LocalApiState {
            manager,
            controller: None,
            master_token: "test-local-token".to_string(),
        };

        let proxy_app = build_local_api_router(state);
        let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = proxy_listener.local_addr().unwrap();
        let proxy_handle = tokio::spawn(async move {
            axum::serve(proxy_listener, proxy_app).await.unwrap();
        });

        let client = reqwest::Client::new();

        // 1. GET / bypasses local-api auth and proxies controller HTML.
        let root_resp = client
            .get(format!("http://{proxy_addr}/"))
            .send()
            .await
            .unwrap();
        assert_eq!(root_resp.status(), StatusCode::OK);
        let root_text = root_resp.text().await.unwrap();
        assert!(root_text.contains("mock console"));

        // 2. GET /api/v1/devices forwards Authorization header unchanged.
        let api_resp = client
            .get(format!("http://{proxy_addr}/api/v1/devices"))
            .header(AUTHORIZATION, "Bearer browser-token-123")
            .send()
            .await
            .unwrap();
        assert_eq!(api_resp.status(), StatusCode::OK);
        let api_json: serde_json::Value = api_resp.json().await.unwrap();
        assert_eq!(api_json["ok"], true);
        assert_eq!(api_json["auth"], "Bearer browser-token-123");

        // 3. Disallowed path returns 404.
        let denied_resp = client
            .get(format!("http://{proxy_addr}/secret.txt"))
            .send()
            .await
            .unwrap();
        assert_eq!(denied_resp.status(), StatusCode::NOT_FOUND);

        // 4. /local-api/status remains protected by master_token auth_middleware.
        let unauth_resp = client
            .get(format!("http://{proxy_addr}/local-api/status"))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

        let auth_resp = client
            .get(format!("http://{proxy_addr}/local-api/status"))
            .header(AUTHORIZATION, "Bearer test-local-token")
            .send()
            .await
            .unwrap();
        assert_eq!(auth_resp.status(), StatusCode::OK);

        proxy_handle.abort();
        upstream_handle.abort();
    }

    #[tokio::test]
    async fn inline_video_download_and_range_206_streaming() {
        let tmp_dir =
            std::env::temp_dir().join(format!("p2p-local-api-inline-test-{}", std::process::id()));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let video_path = tmp_dir.join("sample.mp4");
        let payload = b"0123456789abcdef_video_payload_bytes".to_vec();
        std::fs::write(&video_path, &payload).unwrap();

        let cfg = crate::config::AgentConfig {
            device_id: "inline-test-node".to_string(),
            master_token: "inline-secret".to_string(),
            fs_enabled: true,
            fs_allowed_roots: vec![tmp_dir.clone()],
            ..crate::config::AgentConfig::default()
        };
        let manager = Arc::new(SessionManager::new(cfg).unwrap());
        let state = LocalApiState {
            manager,
            controller: None,
            master_token: "inline-secret".to_string(),
        };
        let (addr, handle) = spawn_ephemeral_local_api(state).await.unwrap();
        let client = reqwest::Client::new();

        // 1. ?inline=1 returns video/mp4 + inline Content-Disposition.
        let resp = client
            .get(format!("http://{addr}/local-api/fs/download"))
            .query(&[
                ("peer", "inline-test-node"),
                ("path", video_path.to_str().unwrap()),
                ("inline", "1"),
                ("token", "inline-secret"),
            ])
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("video/mp4")
        );
        let disp = resp
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(disp.starts_with("inline; filename=\"sample.mp4\""));
        assert_eq!(resp.bytes().await.unwrap().as_ref(), payload.as_slice());

        // 2. Range request with ?inline=1 returns 206 Partial Content with video/mp4.
        let range_resp = client
            .get(format!("http://{addr}/local-api/fs/download"))
            .query(&[
                ("peer", "inline-test-node"),
                ("path", video_path.to_str().unwrap()),
                ("inline", "true"),
                ("token", "inline-secret"),
            ])
            .header(header::RANGE, "bytes=10-15")
            .send()
            .await
            .unwrap();
        assert_eq!(range_resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            range_resp
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("video/mp4")
        );
        assert_eq!(
            range_resp
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok()),
            Some("bytes 10-15/36")
        );
        assert_eq!(range_resp.bytes().await.unwrap().as_ref(), b"abcdef");

        handle.abort();
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn infer_mime_type_supports_extra_audio_variants() {
        assert_eq!(infer_mime_type("voice.opus"), "audio/ogg");
        assert_eq!(infer_mime_type("track.WMA"), "audio/x-ms-wma");
        assert_eq!(infer_mime_type("memo.amr"), "audio/amr");
        assert_eq!(infer_mime_type("studio.aiff"), "audio/aiff");
        assert_eq!(infer_mime_type("studio.aif"), "audio/aiff");
        assert_eq!(infer_mime_type("lossless.ape"), "audio/x-ape");
    }

    #[test]
    fn parse_compat_mode_and_start_seconds() {
        assert_eq!(parse_compat_mode(Some("remux")), Some(CompatMode::Remux));
        assert_eq!(parse_compat_mode(Some(" REMUX ")), Some(CompatMode::Remux));
        assert_eq!(parse_compat_mode(Some("1")), Some(CompatMode::Transcode));
        assert_eq!(parse_compat_mode(Some("true")), Some(CompatMode::Transcode));
        assert_eq!(parse_compat_mode(Some("0")), None);
        assert_eq!(parse_compat_mode(None), None);

        assert_eq!(parse_start_seconds(Some("12.5")), Some(12.5));
        assert_eq!(parse_start_seconds(Some("0")), None);
        assert_eq!(parse_start_seconds(Some("-3")), None);
        assert_eq!(parse_start_seconds(Some("NaN")), None);
    }

    #[tokio::test]
    async fn status_exposes_ffmpeg_available_and_octet_stream_upload_works() {
        let tmp_dir =
            std::env::temp_dir().join(format!("p2p-local-api-upload-test-{}", std::process::id()));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let dest_path = tmp_dir.join("uploaded.bin");
        let payload = b"hello_android_octet_stream_upload_payload".to_vec();

        let cfg = crate::config::AgentConfig {
            device_id: "upload-test-node".to_string(),
            master_token: "upload-secret".to_string(),
            fs_enabled: true,
            fs_allowed_roots: vec![tmp_dir.clone()],
            ..crate::config::AgentConfig::default()
        };
        let manager = Arc::new(SessionManager::new(cfg).unwrap());
        let state = LocalApiState {
            manager,
            controller: None,
            master_token: "upload-secret".to_string(),
        };
        let (addr, handle) = spawn_ephemeral_local_api(state).await.unwrap();
        let client = reqwest::Client::new();

        // 1. /local-api/status exposes boolean ffmpeg_available and TUN status fields.
        let status_resp = client
            .get(format!("http://{addr}/local-api/status"))
            .header(header::AUTHORIZATION, "Bearer upload-secret")
            .send()
            .await
            .unwrap();
        assert_eq!(status_resp.status(), StatusCode::OK);
        let status_json: serde_json::Value = status_resp.json().await.unwrap();
        assert!(status_json["ffmpeg_available"].is_boolean());
        assert_eq!(status_json["tun_active"], false);
        assert!(status_json["tun_ip"].is_null());
        assert!(status_json["tun_error"].is_null());

        // 2. /local-api/fs/upload accepts streaming application/octet-stream with Bearer auth.
        let upload_resp = client
            .post(format!("http://{addr}/local-api/fs/upload"))
            .query(&[
                ("peer", "upload-test-node"),
                ("path", dest_path.to_str().unwrap()),
            ])
            .header(header::AUTHORIZATION, "Bearer upload-secret")
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .body(payload.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(upload_resp.status(), StatusCode::OK);
        let upload_json: serde_json::Value = upload_resp.json().await.unwrap();
        assert_eq!(upload_json["ok"], true);
        assert_eq!(upload_json["bytes_written"], payload.len());
        assert_eq!(std::fs::read(&dest_path).unwrap(), payload);

        handle.abort();
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[tokio::test]
    async fn post_reconnect_uses_fast_repunch_when_fresh_and_ws_reconnect_when_stale() {
        let client = reqwest::Client::new();

        // Case 1: Freshly alive WS (<30s) -> fast_repunch, WS reconnect_notify NOT triggered.
        let cfg_fresh = crate::config::AgentConfig {
            device_id: "reconnect-fresh".to_string(),
            controller_url: "http://127.0.0.1:9".to_string(),
            master_token: "reconnect-secret".to_string(),
            ..crate::config::AgentConfig::default()
        };
        let mgr_fresh = Arc::new(SessionManager::new(cfg_fresh).unwrap());
        let (ctrl_fresh, reconnect_notify_fresh) =
            ControllerHandle::new_for_test(true, Duration::from_secs(20));
        let state_fresh = LocalApiState {
            manager: mgr_fresh,
            controller: Some(ctrl_fresh),
            master_token: "reconnect-secret".to_string(),
        };
        let (addr_fresh, handle_fresh) = spawn_ephemeral_local_api(state_fresh).await.unwrap();

        let resp = client
            .post(format!("http://{addr_fresh}/local-api/reconnect"))
            .header(header::AUTHORIZATION, "Bearer reconnect-secret")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body: serde_json::Value = resp.json().await.unwrap();
        assert_eq!(body["ok"], true);
        assert_eq!(body["reconnecting"], true);
        assert_eq!(body["mode"], "fast_repunch");
        assert!(
            tokio::time::timeout(Duration::from_millis(50), reconnect_notify_fresh.notified())
                .await
                .is_err(),
            "fast_repunch must preserve healthy WS and not trigger reconnect_notify"
        );
        handle_fresh.abort();

        // Case 2: Stale WS (>=30s) -> ws_reconnect, reconnect_notify triggered.
        let cfg_stale = crate::config::AgentConfig {
            device_id: "reconnect-stale".to_string(),
            controller_url: "http://127.0.0.1:9".to_string(),
            master_token: "reconnect-secret".to_string(),
            ..crate::config::AgentConfig::default()
        };
        let mgr_stale = Arc::new(SessionManager::new(cfg_stale).unwrap());
        let (ctrl_stale, reconnect_notify_stale) =
            ControllerHandle::new_for_test(true, Duration::from_secs(35));
        let state_stale = LocalApiState {
            manager: mgr_stale,
            controller: Some(ctrl_stale),
            master_token: "reconnect-secret".to_string(),
        };
        let (addr_stale, handle_stale) = spawn_ephemeral_local_api(state_stale).await.unwrap();

        let resp_stale = client
            .post(format!("http://{addr_stale}/local-api/reconnect"))
            .header(header::AUTHORIZATION, "Bearer reconnect-secret")
            .send()
            .await
            .unwrap();
        assert_eq!(resp_stale.status(), StatusCode::OK);
        let body_stale: serde_json::Value = resp_stale.json().await.unwrap();
        assert_eq!(body_stale["ok"], true);
        assert_eq!(body_stale["reconnecting"], true);
        assert_eq!(body_stale["mode"], "ws_reconnect");
        tokio::time::timeout(Duration::from_millis(200), reconnect_notify_stale.notified())
            .await
            .expect("stale WS should trigger reconnect_notify");
        handle_stale.abort();
    }

    #[test]
    fn tdd_v0229_direct_stat_cache_hits_and_invalidates() {
        let entry = FileEntry {
            name: "sample.mp4".to_string(),
            path: "/videos/sample.mp4".to_string(),
            is_dir: false,
            size: 123_456_789,
            modified_unix: 1_700_000_000,
            readonly: false,
        };
        direct_stat_cache_put("peer-tdd-1", "/videos/sample.mp4", &entry);
        let hit = direct_stat_cache_get("peer-tdd-1", "/videos/sample.mp4");
        assert!(hit.is_some(), "stat cache should hit immediately after put");
        assert_eq!(hit.unwrap().size, 123_456_789);
        direct_stat_cache_invalidate("peer-tdd-1", "/videos/sample.mp4");
        assert!(
            direct_stat_cache_get("peer-tdd-1", "/videos/sample.mp4").is_none(),
            "stat cache should miss after invalidation"
        );
    }

    #[test]
    fn tdd_v0229_direct_pipeline_depth_overlaps_first_two_chunks() {
        assert_eq!(direct_stream_pipeline_depth(0, 32 * 1024), 1);
        assert!(
            direct_stream_pipeline_depth(0, 10 * 1024 * 1024) >= 2,
            "large direct video range must pipeline chunk 0 and chunk 1 concurrently"
        );
        assert_eq!(direct_stream_pipeline_depth(1, 10 * 1024 * 1024), 3);
    }

    #[test]
    fn inline_document_preview_sets_no_store_and_security_headers() {
        let pdf_inline = DownloadPlan {
            status: StatusCode::OK,
            start: 0,
            end: 9,
            len: 10,
            total_size: 10,
            modified_unix: 1,
            is_range: false,
            inline: true,
            etag: "\"10-1\"".to_string(),
            content_type: infer_mime_type("/docs/report.pdf"),
            disposition: build_content_disposition_with_mode("/docs/report.pdf", true),
        };
        let resp = build_download_response(&pdf_inline, None, Body::empty());
        assert_eq!(
            resp.headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store, no-transform")
        );
        assert_eq!(
            resp.headers()
                .get(header::X_CONTENT_TYPE_OPTIONS)
                .and_then(|v| v.to_str().ok()),
            Some("nosniff")
        );

        let docx_inline = DownloadPlan {
            inline: true,
            content_type: infer_mime_type("/docs/spec.docx"),
            ..pdf_inline
        };
        let resp_docx = build_download_response(&docx_inline, None, Body::empty());
        assert_eq!(
            resp_docx
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store, no-transform")
        );

        // Media inline keeps no-transform (allows browser range buffering)
        let video_inline = DownloadPlan {
            inline: true,
            content_type: infer_mime_type("/videos/clip.mp4"),
            ..docx_inline
        };
        let resp_video = build_download_response(&video_inline, None, Body::empty());
        assert_eq!(
            resp_video
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-transform")
        );

        // SVG inline gets sandbox CSP + nosniff
        let svg_inline = DownloadPlan {
            inline: true,
            content_type: infer_mime_type("/icons/logo.svg"),
            ..video_inline
        };
        let resp_svg = build_download_response(&svg_inline, None, Body::empty());
        assert_eq!(
            resp_svg
                .headers()
                .get(header::CONTENT_SECURITY_POLICY)
                .and_then(|v| v.to_str().ok()),
            Some("sandbox")
        );
        assert_eq!(
            resp_svg
                .headers()
                .get(header::X_CONTENT_TYPE_OPTIONS)
                .and_then(|v| v.to_str().ok()),
            Some("nosniff")
        );
    }

    #[tokio::test]
    async fn local_api_thumb_auth_whitelist_etag_304_and_lru_cache() {
        let empty = HeaderMap::new();
        assert_eq!(
            extract_local_api_token(
                &empty,
                &Method::GET,
                "/local-api/fs/thumb",
                Some("peer=a&token=thumb-tok")
            )
            .as_deref(),
            Some("thumb-tok")
        );
        assert_eq!(
            extract_local_api_token(
                &empty,
                &Method::POST,
                "/local-api/fs/thumb",
                Some("token=thumb-tok")
            ),
            None
        );

        let tmp_dir = std::env::temp_dir().join(format!(
            "p2p-local-api-thumb-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let img_path = tmp_dir.join("pic.bmp");
        // Build a minimal valid 2x2 24-bit uncompressed BMP in memory (no extra crate dep needed in p2p-agent).
        let mut bmp = Vec::with_capacity(54 + 16);
        bmp.extend_from_slice(b"BM");
        bmp.extend_from_slice(&(70u32).to_le_bytes()); // file size
        bmp.extend_from_slice(&0u32.to_le_bytes()); // reserved
        bmp.extend_from_slice(&54u32.to_le_bytes()); // pixel offset
        bmp.extend_from_slice(&40u32.to_le_bytes()); // DIB header size
        bmp.extend_from_slice(&2i32.to_le_bytes()); // width
        bmp.extend_from_slice(&2i32.to_le_bytes()); // height
        bmp.extend_from_slice(&1u16.to_le_bytes()); // planes
        bmp.extend_from_slice(&24u16.to_le_bytes()); // bpp
        bmp.extend_from_slice(&[0u8; 24]); // compression/etc
        bmp.extend_from_slice(&[255, 0, 0, 0, 255, 0, 0, 0]); // row 0 (padded to 8)
        bmp.extend_from_slice(&[0, 0, 255, 255, 255, 0, 0, 0]); // row 1 (padded to 8)
        std::fs::write(&img_path, &bmp).unwrap();

        let txt_path = tmp_dir.join("note.txt");
        std::fs::write(&txt_path, b"not an image").unwrap();

        let cfg = crate::config::AgentConfig {
            device_id: "thumb-test-node".to_string(),
            master_token: "thumb-secret".to_string(),
            fs_enabled: true,
            fs_allowed_roots: vec![tmp_dir.clone()],
            ..crate::config::AgentConfig::default()
        };
        let manager = Arc::new(SessionManager::new(cfg).unwrap());
        let state = LocalApiState {
            manager,
            controller: None,
            master_token: "thumb-secret".to_string(),
        };
        let (addr, handle) = spawn_ephemeral_local_api(state).await.unwrap();
        let client = reqwest::Client::new();

        // 1. Missing token -> 401
        let unauth = client
            .get(format!("http://{addr}/local-api/fs/thumb"))
            .query(&[
                ("peer", "thumb-test-node"),
                ("path", img_path.to_str().unwrap()),
            ])
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // 2. Valid ?token= -> 200 JPEG with ETag + Cache-Control + nosniff
        let ok_resp = client
            .get(format!("http://{addr}/local-api/fs/thumb"))
            .query(&[
                ("peer", "thumb-test-node"),
                ("path", img_path.to_str().unwrap()),
                ("w", "160"),
                ("token", "thumb-secret"),
            ])
            .send()
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), StatusCode::OK);
        assert_eq!(
            ok_resp
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("image/jpeg")
        );
        assert_eq!(
            ok_resp
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("private, max-age=3600")
        );
        assert_eq!(
            ok_resp
                .headers()
                .get(header::X_CONTENT_TYPE_OPTIONS)
                .and_then(|v| v.to_str().ok()),
            Some("nosniff")
        );
        let etag = ok_resp
            .headers()
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok())
            .expect("ETag header")
            .to_string();
        assert!(etag.starts_with("\"thumb-"));
        let body = ok_resp.bytes().await.unwrap();
        assert!(body.starts_with(&[0xFF, 0xD8, 0xFF]));

        // 3. Conditional If-None-Match -> 304 Not Modified
        let resp_304 = client
            .get(format!("http://{addr}/local-api/fs/thumb"))
            .query(&[
                ("peer", "thumb-test-node"),
                ("path", img_path.to_str().unwrap()),
                ("w", "160"),
                ("token", "thumb-secret"),
            ])
            .header(header::IF_NONE_MATCH, &etag)
            .send()
            .await
            .unwrap();
        assert_eq!(resp_304.status(), StatusCode::NOT_MODIFIED);

        // 4. Unsupported file (.txt) -> 415 Unsupported Media Type
        let resp_415 = client
            .get(format!("http://{addr}/local-api/fs/thumb"))
            .query(&[
                ("peer", "thumb-test-node"),
                ("path", txt_path.to_str().unwrap()),
                ("token", "thumb-secret"),
            ])
            .send()
            .await
            .unwrap();
        assert_eq!(resp_415.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

        handle.abort();
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[tokio::test]
    async fn rpc_client_pool_enforces_idle_cap_session_match_and_peer_eviction() {
        use p2p_tunnel::{in_memory_pair, FaultConfig, TunnelConfig, TunnelSession};

        let cfg = crate::config::AgentConfig {
            device_id: "pool-test-node".to_string(),
            master_token: "pool-secret".to_string(),
            ..crate::config::AgentConfig::default()
        };
        let manager = Arc::new(SessionManager::new(cfg).unwrap());

        let tcfg = TunnelConfig {
            psk: [0x7Eu8; 32],
            handshake_timeout: Duration::from_secs(5),
            ..TunnelConfig::default()
        };
        let (ta1, tb1) = in_memory_pair(FaultConfig::default(), FaultConfig::default());
        let (r1, r2) = tokio::join!(
            TunnelSession::connect_initiator(Arc::new(ta1), tcfg.clone()),
            TunnelSession::accept_responder(Arc::new(tb1), tcfg.clone()),
        );
        let (sess1, _ev1) = r1.unwrap();
        let (peer_sess1, _pev1) = r2.unwrap();
        let sess1 = Arc::new(sess1);

        let (ta2, tb2) = in_memory_pair(FaultConfig::default(), FaultConfig::default());
        let (r3, r4) = tokio::join!(
            TunnelSession::connect_initiator(Arc::new(ta2), tcfg.clone()),
            TunnelSession::accept_responder(Arc::new(tb2), tcfg),
        );
        let (sess2, _ev2) = r3.unwrap();
        let (peer_sess2, _pev2) = r4.unwrap();
        let sess2 = Arc::new(sess2);

        let mut pool = RpcClientPool::new();

        // 1. Checkin up to RPC_POOL_MAX_IDLE_PER_PEER (2); 3rd is evicted/closed.
        let c1 = RpcClient::new(sess1.open_tcp(CONTROL_RPC_RULE_IDX).await.unwrap());
        let c2 = RpcClient::new(sess1.open_tcp(CONTROL_RPC_RULE_IDX).await.unwrap());
        let c3 = RpcClient::new(sess1.open_tcp(CONTROL_RPC_RULE_IDX).await.unwrap());
        assert!(pool
            .checkin(&manager, "peer-a", Arc::downgrade(&sess1), c1)
            .is_empty());
        assert!(pool
            .checkin(&manager, "peer-a", Arc::downgrade(&sess1), c2)
            .is_empty());
        let overflow = pool.checkin(&manager, "peer-a", Arc::downgrade(&sess1), c3);
        assert_eq!(overflow.len(), 1);
        for mut c in overflow {
            c.close().await;
        }

        // 2. Checkout returns cached client for matching session; mismatched session evicts it.
        let (got, closed) = pool.checkout(&manager, "peer-a", &sess1);
        assert!(got.is_some());
        assert!(closed.is_empty());
        got.unwrap().close().await;

        let (mismatch, closed2) = pool.checkout(&manager, "peer-a", &sess2);
        assert!(mismatch.is_none());
        assert_eq!(closed2.len(), 1);
        for mut c in closed2 {
            c.close().await;
        }

        // 3. Peer bucket cap (RPC_POOL_MAX_PEERS = 16) evicts oldest peer on 17th peer.
        for i in 0..=RPC_POOL_MAX_PEERS {
            let c = RpcClient::new(sess1.open_tcp(CONTROL_RPC_RULE_IDX).await.unwrap());
            let evicted = pool.checkin(&manager, &format!("peer-{i}"), Arc::downgrade(&sess1), c);
            if i == RPC_POOL_MAX_PEERS {
                assert_eq!(evicted.len(), 1);
            } else {
                assert!(evicted.is_empty());
            }
            for mut ev in evicted {
                ev.close().await;
            }
        }
        assert_eq!(pool.buckets.len(), RPC_POOL_MAX_PEERS);

        // Clean up remaining pooled clients.
        for (_, bucket) in pool.buckets.drain() {
            for mut entry in bucket.clients {
                entry.client.close().await;
            }
        }
        sess1.close().await;
        peer_sess1.close().await;
        sess2.close().await;
        peer_sess2.close().await;
    }
}
