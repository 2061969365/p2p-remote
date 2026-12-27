use std::path::{Component, Path, PathBuf};

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Response};
use axum::Json;
use p2p_proto::{LinkPathKind, NetworkConfig, PROTOCOL_VERSION};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::auth::is_authorized;
use crate::state::{unix_now, AppState};

#[derive(Debug, Default, Deserialize)]
pub struct TokenQuery {
    pub token: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct HealthResponse {
    pub ok: bool,
    pub relay_enabled: bool,
    pub protocol_version: u32,
}

#[derive(Debug, Serialize)]
pub struct OverviewResponse {
    pub online_devices: usize,
    pub total_devices: usize,
    pub active_direct_links: usize,
    pub ipv6_links: usize,
    pub ipv4_links: usize,
    pub avg_rtt_ms: f64,
    pub relay_enabled: bool,
    pub protocol_version: u32,
}

#[derive(Debug, Serialize)]
pub struct NetworkUpdateResponse {
    pub config: NetworkConfig,
    pub pushed_to: usize,
}

pub(crate) fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({ "ok": false, "error": "unauthorized" })),
    )
        .into_response()
}

pub(crate) fn internal_error(message: impl Into<String>) -> Response {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({ "ok": false, "error": "internal_error", "message": message.into() })),
    )
        .into_response()
}

fn percent_encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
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

const EMBEDDED_WINDOWS_INSTALL_PS1: &str = include_str!("../../../scripts/windows/install.ps1");
const EMBEDDED_LINUX_INSTALL_SH: &str = include_str!("../../../scripts/linux/install.sh");

/// `GET /install/windows.ps1` (public)
pub async fn install_windows_script() -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        EMBEDDED_WINDOWS_INSTALL_PS1,
    )
        .into_response()
}

/// `GET /install/linux.sh` (public)
pub async fn install_linux_script() -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        EMBEDDED_LINUX_INSTALL_SH,
    )
        .into_response()
}

/// `GET /api/v1/health` (public)
pub async fn health() -> Json<HealthResponse> {
    Json(HealthResponse {
        ok: true,
        relay_enabled: false,
        protocol_version: PROTOCOL_VERSION,
    })
}

/// `POST /api/v1/auth/verify`
pub async fn verify_auth(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
) -> Response {
    if is_authorized(&state, &headers, query.token.as_deref()) {
        (StatusCode::OK, Json(json!({ "ok": true }))).into_response()
    } else {
        unauthorized()
    }
}

/// `GET /api/v1/overview`
pub async fn get_overview(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
) -> Response {
    if !is_authorized(&state, &headers, query.token.as_deref()) {
        return unauthorized();
    }

    let devices = match state.store.list_devices() {
        Ok(list) => list,
        Err(err) => return internal_error(err.to_string()),
    };

    let total_devices = devices.len();
    let mut online_devices = 0usize;
    for dev in &devices {
        if state
            .is_device_online(&dev.device_id, dev.online, dev.last_seen_unix)
            .await
        {
            online_devices += 1;
        }
    }

    let links = state.list_links().await;
    let active_links: Vec<_> = links
        .iter()
        .filter(|l| l.state.eq_ignore_ascii_case("connected"))
        .collect();
    let active_direct_links = active_links.len();

    let mut ipv6_links = 0usize;
    let mut ipv4_links = 0usize;
    let mut rtt_sum = 0.0f64;
    let mut rtt_count = 0usize;

    for link in &active_links {
        match link.path_kind {
            LinkPathKind::DirectIpv6 => ipv6_links += 1,
            LinkPathKind::DirectIpv4 => ipv4_links += 1,
        }
        if link.rtt_ms.is_finite() && link.rtt_ms > 0.0 {
            rtt_sum += link.rtt_ms;
            rtt_count += 1;
        }
    }

    let avg_rtt_ms = if rtt_count > 0 {
        rtt_sum / rtt_count as f64
    } else {
        0.0
    };

    Json(OverviewResponse {
        online_devices,
        total_devices,
        active_direct_links,
        ipv6_links,
        ipv4_links,
        avg_rtt_ms,
        relay_enabled: false,
        protocol_version: PROTOCOL_VERSION,
    })
    .into_response()
}

/// `GET /api/v1/devices`
pub async fn list_devices(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
) -> Response {
    if !is_authorized(&state, &headers, query.token.as_deref()) {
        return unauthorized();
    }

    let mut devices = match state.store.list_devices() {
        Ok(list) => list,
        Err(err) => return internal_error(err.to_string()),
    };

    for dev in &mut devices {
        dev.online = state
            .is_device_online(&dev.device_id, dev.online, dev.last_seen_unix)
            .await;
    }

    Json(devices).into_response()
}

/// `DELETE /api/v1/devices/:id`
pub async fn delete_device(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    AxumPath(device_id): AxumPath<String>,
) -> Response {
    if !is_authorized(&state, &headers, query.token.as_deref()) {
        return unauthorized();
    }

    match state.store.delete_device(&device_id) {
        Ok(true) => {
            state.remove_device_runtime(&device_id).await;
            (
                StatusCode::OK,
                Json(json!({ "ok": true, "deleted": device_id })),
            )
                .into_response()
        }
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "device_not_found" })),
        )
            .into_response(),
        Err(err) => internal_error(err.to_string()),
    }
}

/// `GET /api/v1/network`
pub async fn get_network(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
) -> Response {
    if !is_authorized(&state, &headers, query.token.as_deref()) {
        return unauthorized();
    }

    Json(state.cached_network_config().await).into_response()
}

/// `PUT /api/v1/network`
pub async fn put_network(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    Json(mut config): Json<NetworkConfig>,
) -> Response {
    if !is_authorized(&state, &headers, query.token.as_deref()) {
        return unauthorized();
    }

    if let Err(err) = config.validate() {
        let msg = err.to_string();
        let code = if msg.to_ascii_lowercase().contains("relay") {
            "relay_forbidden"
        } else {
            "invalid_network_config"
        };
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": code,
                "message": msg,
            })),
        )
            .into_response();
    }

    config.updated_at_unix = unix_now();
    if let Err(err) = state.store.set_network_config(&config) {
        return internal_error(err.to_string());
    }

    state.set_cached_network_config(config.clone()).await;
    let pushed_to = state.broadcast_config(&config).await;
    Json(NetworkUpdateResponse { config, pushed_to }).into_response()
}

/// `GET /api/v1/links`
pub async fn list_links(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
) -> Response {
    if !is_authorized(&state, &headers, query.token.as_deref()) {
        return unauthorized();
    }

    let links = state.list_links().await;
    Json(links).into_response()
}

fn has_forbidden_install_char(value: &str) -> bool {
    value
        .chars()
        .any(|c| c.is_control() || matches!(c, '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}'))
}

fn escape_posix_single_quoted(value: &str) -> String {
    value.replace('\'', "'\\''")
}

fn escape_ps_single_quoted(value: &str) -> String {
    value.replace('\'', "''")
}

/// `GET /api/v1/install/:platform` (`windows`, `linux`, `android`)
pub async fn get_install_payload(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    AxumPath(platform): AxumPath<String>,
) -> Response {
    if !is_authorized(&state, &headers, query.token.as_deref()) {
        return unauthorized();
    }

    let controller_url = state.public_url.clone();
    let token = state.master_token.as_str();
    if has_forbidden_install_char(&controller_url) || has_forbidden_install_char(token) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": "invalid_install_parameter",
                "message": "controller_url and token must not contain control characters or Unicode quotes",
            })),
        )
            .into_response();
    }

    let bind_uri = format!(
        "p2p-remote://bind?controller={}&token={}",
        percent_encode_query(&controller_url),
        percent_encode_query(token),
    );

    match platform.to_ascii_lowercase().as_str() {
        "windows" => {
            let ps_ctrl = escape_ps_single_quoted(&controller_url);
            let ps_tok = escape_ps_single_quoted(token);
            let ps_script_url =
                escape_ps_single_quoted(&format!("{controller_url}/install/windows.ps1"));
            let command = format!(
                "$env:P2P_CONTROLLER='{ps_ctrl}'; $env:P2P_TOKEN='{ps_tok}'; irm '{ps_script_url}' | iex"
            );
            Json(json!({
                "platform": "windows",
                "controller_url": controller_url,
                "token": token,
                "command": command,
                "bind_uri": bind_uri,
                "qr_payload": bind_uri,
            }))
            .into_response()
        }
        "linux" => {
            let sh_ctrl = escape_posix_single_quoted(&controller_url);
            let sh_tok = escape_posix_single_quoted(token);
            let sh_script_url =
                escape_posix_single_quoted(&format!("{controller_url}/install/linux.sh"));
            let command = format!(
                "curl -fsSL '{sh_script_url}' | bash -s -- --controller '{sh_ctrl}' --token '{sh_tok}'"
            );
            Json(json!({
                "platform": "linux",
                "controller_url": controller_url,
                "token": token,
                "command": command,
                "bind_uri": bind_uri,
                "qr_payload": bind_uri,
            }))
            .into_response()
        }
        "android" => Json(json!({
            "platform": "android",
            "controller_url": controller_url,
            "token": token,
            "command": bind_uri,
            "bind_uri": bind_uri,
            "qr_payload": bind_uri,
        }))
        .into_response(),
        _ => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": "unsupported_platform",
                "message": "supported platforms: windows, linux, android",
            })),
        )
            .into_response(),
    }
}

/// `GET /api/v1/releases`
pub async fn list_releases(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
) -> Response {
    if !is_authorized(&state, &headers, query.token.as_deref()) {
        return unauthorized();
    }

    match state.store.list_releases() {
        Ok(releases) => Json(releases).into_response(),
        Err(err) => internal_error(err.to_string()),
    }
}

/// Serves static files from `state.web_dir` with SPA fallback to `index.html`,
/// or a clean built-in HTML status page if `web/dist` has not been built yet.
pub async fn static_fallback(State(state): State<AppState>, uri: Uri) -> Response {
    let raw_path = uri.path();
    if raw_path.starts_with("/api/") || raw_path.starts_with("/install/") {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "not_found", "path": raw_path })),
        )
            .into_response();
    }

    if let Some(rel_path) = sanitize_relative_path(raw_path) {
        let candidate = state.web_dir.join(&rel_path);
        if candidate.is_file() {
            return serve_file(&candidate).await;
        }
    }

    let index_path = state.web_dir.join("index.html");
    if index_path.is_file() {
        return serve_file(&index_path).await;
    }

    ([(header::CACHE_CONTROL, "no-cache")], Html(FALLBACK_HTML)).into_response()
}

fn sanitize_relative_path(uri_path: &str) -> Option<PathBuf> {
    let trimmed = uri_path.trim_start_matches('/');
    if trimmed.is_empty() {
        return Some(PathBuf::from("index.html"));
    }

    let mut clean = PathBuf::new();
    for component in Path::new(trimmed).components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }

    if clean.as_os_str().is_empty() {
        Some(PathBuf::from("index.html"))
    } else {
        Some(clean)
    }
}

async fn serve_file(path: &Path) -> Response {
    match tokio::fs::read(path).await {
        Ok(bytes) => {
            let content_type = mime_for_path(path);
            (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, content_type),
                    (header::CACHE_CONTROL, "no-cache"),
                ],
                bytes,
            )
                .into_response()
        }
        Err(_) => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

fn mime_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("html") | Some("htm") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") | Some("mjs") => "application/javascript; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("ico") => "image/x-icon",
        Some("wasm") => "application/wasm",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

const FALLBACK_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>p2p-controller</title>
  <style>
    body { font-family: system-ui, sans-serif; background: #0f172a; color: #e2e8f0; margin: 0; padding: 3rem 1.5rem; }
    main { max-width: 640px; margin: 0 auto; background: #1e293b; border: 1px solid #334155; border-radius: 12px; padding: 2rem; }
    h1 { margin-top: 0; font-size: 1.5rem; }
    .badge { display: inline-block; padding: 0.2rem 0.6rem; border-radius: 999px; background: #065f46; color: #a7f3d0; font-size: 0.85rem; }
    code { background: #0f172a; padding: 0.15rem 0.4rem; border-radius: 4px; }
  </style>
</head>
<body>
  <main>
    <h1>p2p-controller <span class="badge">Zero-Relay</span></h1>
    <p>Control plane is online. Signaling and inventory metadata only — no data-plane relay.</p>
    <p>Web console assets (<code>web/dist</code>) are not present yet. API endpoints are available under <code>/api/v1/*</code> and WebSocket signaling at <code>/ws/agent</code>.</p>
  </main>
</body>
</html>
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_escaping_and_validation() {
        assert!(!has_forbidden_install_char("https://a.example/tok'1"));
        assert!(has_forbidden_install_char("https://a.example\nrm -rf /"));
        assert!(has_forbidden_install_char("tok\0bad"));
        assert!(has_forbidden_install_char("tok\u{2019}bad"));
        assert_eq!(escape_posix_single_quoted("a'b'c"), "a'\\''b'\\''c");
        assert_eq!(escape_ps_single_quoted("a'b'c"), "a''b''c");
    }
}
