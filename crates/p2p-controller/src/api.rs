use std::convert::Infallible;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::Json;
use futures_util::stream;
use p2p_proto::{ControllerToAgent, DeviceInfo, LinkPathKind, NetworkConfig, PROTOCOL_VERSION};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::broadcast;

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
            LinkPathKind::DirectIpv4 | LinkPathKind::PunchIpv4 | LinkPathKind::DirectLan => {
                ipv4_links += 1
            }
            LinkPathKind::Unknown => {}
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

async fn build_devices_snapshot(state: &AppState) -> Result<Vec<DeviceInfo>, String> {
    let mut devices = state.store.list_devices().map_err(|e| e.to_string())?;
    for dev in &mut devices {
        dev.online = state
            .is_device_online(&dev.device_id, dev.online, dev.last_seen_unix)
            .await;
    }
    Ok(devices)
}

async fn build_sse_snapshot_json(state: &AppState) -> Result<String, String> {
    let devices = build_devices_snapshot(state).await?;
    let links = state.list_links().await;
    let network = state.cached_network_config().await;
    Ok(json!({
        "devices": devices,
        "links": links,
        "network": network,
    })
    .to_string())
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

    match build_devices_snapshot(&state).await {
        Ok(devices) => Json(devices).into_response(),
        Err(err) => internal_error(err),
    }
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

    match state.delete_device_and_revoke(&device_id).await {
        Ok(true) => {
            state.emit_event("devices");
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

/// `POST /api/v1/devices/prune-offline`
pub async fn prune_offline_devices(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
) -> Response {
    if !is_authorized(&state, &headers, query.token.as_deref()) {
        return unauthorized();
    }

    match state.prune_offline_devices().await {
        Ok(deleted) => {
            let deleted_count = deleted.len();
            (
                StatusCode::OK,
                Json(json!({
                    "ok": true,
                    "deleted": deleted,
                    "deleted_count": deleted_count,
                })),
            )
                .into_response()
        }
        Err(err) => internal_error(err.to_string()),
    }
}

/// `POST /api/v1/devices/:id/reconnect`
pub async fn reconnect_device(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    AxumPath(device_id): AxumPath<String>,
) -> Response {
    if !is_authorized(&state, &headers, query.token.as_deref()) {
        return unauthorized();
    }

    if device_id == "all" {
        let pushed_to = state.broadcast_reconcile().await;
        return (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "target": "all",
                "pushed_to": pushed_to,
            })),
        )
            .into_response();
    }

    if state
        .send_to_device(&device_id, ControllerToAgent::ReconcileNow)
        .await
    {
        return (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "device_id": device_id,
                "pushed_to": 1,
            })),
        )
            .into_response();
    }

    match state.store.list_devices() {
        Ok(devices) if devices.iter().any(|d| d.device_id == device_id) => (
            StatusCode::CONFLICT,
            Json(json!({
                "ok": false,
                "error": "device_offline",
                "message": format!("device '{device_id}' is offline"),
            })),
        )
            .into_response(),
        Ok(_) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "device_not_found" })),
        )
            .into_response(),
        Err(err) => internal_error(err.to_string()),
    }
}

/// `GET /api/v1/events` (SSE stream)
pub async fn sse_events(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
) -> Response {
    if !is_authorized(&state, &headers, query.token.as_deref()) {
        return unauthorized();
    }

    let rx = state.subscribe_events();
    let shutdown_rx = state.subscribe_shutdown();
    let initial_snapshot = match build_sse_snapshot_json(&state).await {
        Ok(json) => json,
        Err(err) => return internal_error(err),
    };

    let event_stream = stream::unfold(
        (Some(initial_snapshot), state, rx, shutdown_rx),
        |(pending_snapshot, state, mut rx, mut shutdown_rx)| async move {
            if *shutdown_rx.borrow() {
                return None;
            }
            if let Some(snapshot) = pending_snapshot {
                let evt = Event::default().event("snapshot").data(snapshot);
                return Some((Ok::<Event, Infallible>(evt), (None, state, rx, shutdown_rx)));
            }

            loop {
                tokio::select! {
                    biased;
                    changed = shutdown_rx.changed() => {
                        if changed.is_err() || *shutdown_rx.borrow() {
                            return None;
                        }
                    }
                    msg = rx.recv() => match msg {
                        Ok(payload) => {
                            let evt = Event::default().data(payload);
                            return Some((Ok(evt), (None, state, rx, shutdown_rx)));
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            if let Ok(snapshot) = build_sse_snapshot_json(&state).await {
                                let evt = Event::default().event("snapshot").data(snapshot);
                                return Some((Ok(evt), (None, state, rx, shutdown_rx)));
                            }
                        }
                        Err(broadcast::error::RecvError::Closed) => return None,
                    }
                }
            }
        },
    );

    Sse::new(event_stream)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("keepalive"),
        )
        .into_response()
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
    state.emit_event("network");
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

fn valid_host_port(raw: &str) -> bool {
    !raw.is_empty()
        && raw.bytes().all(|b| b.is_ascii_digit())
        && raw.parse::<u16>().is_ok_and(|port| port > 0)
}

fn valid_dns_hostname(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    host.split('.').all(|label| {
        let bytes = label.as_bytes();
        !bytes.is_empty()
            && bytes.len() <= 63
            && bytes[0].is_ascii_alphanumeric()
            && bytes[bytes.len() - 1].is_ascii_alphanumeric()
            && bytes
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
    })
}

/// Accepts only a bare `host[:port]` authority that can safely be embedded in
/// install commands and binding URIs. Userinfo, paths, control characters, and
/// unusable wildcard addresses are rejected.
fn sanitize_host_authority(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 262 {
        return None;
    }
    if raw
        .bytes()
        .any(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']')))
    {
        return None;
    }
    if let Some(rest) = raw.strip_prefix('[') {
        let end = rest.find(']')?;
        let inner = &rest[..end];
        let ip: Ipv6Addr = inner.parse().ok()?;
        if ip.is_unspecified() || ip.is_multicast() {
            return None;
        }
        let suffix = &rest[end + 1..];
        if !suffix.is_empty() {
            let port = suffix.strip_prefix(':')?;
            if !valid_host_port(port) {
                return None;
            }
        }
        return Some(raw.to_string());
    }

    let (host, port) = match raw.split_once(':') {
        Some((host, port)) => {
            if port.contains(':') || !valid_host_port(port) {
                return None;
            }
            (host, Some(port))
        }
        None => (raw, None),
    };
    if let Ok(v4) = host.parse::<Ipv4Addr>() {
        if v4.is_unspecified() || v4.is_multicast() || v4.is_broadcast() {
            return None;
        }
    } else if !valid_dns_hostname(host) {
        return None;
    }
    Some(match port {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    })
}

fn public_url_scheme(fallback: &str) -> &str {
    match fallback.split_once("://") {
        Some((scheme, _)) if scheme.eq_ignore_ascii_case("https") => "https",
        _ => "http",
    }
}

fn resolve_controller_url(state: &AppState, headers: &HeaderMap) -> String {
    if state.derives_public_url_from_host() {
        if let Some(host) = headers
            .get(header::HOST)
            .and_then(|value| value.to_str().ok())
        {
            if let Some(authority) = sanitize_host_authority(host) {
                return format!("{}://{authority}", public_url_scheme(&state.public_url));
            }
        }
    }
    state.public_url.clone()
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

    let controller_url = resolve_controller_url(&state, &headers);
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

    #[test]
    fn host_header_validation_rejects_injection_and_unusable_addresses() {
        assert_eq!(
            sanitize_host_authority("ctrl.example.com:8443").as_deref(),
            Some("ctrl.example.com:8443")
        );
        assert_eq!(
            sanitize_host_authority("192.168.1.5:18080").as_deref(),
            Some("192.168.1.5:18080")
        );
        assert_eq!(
            sanitize_host_authority("[2001:db8::1]:8443").as_deref(),
            Some("[2001:db8::1]:8443")
        );
        assert!(sanitize_host_authority("127.0.0.1:0").is_none());
        assert!(sanitize_host_authority("ctrl.example.com/path").is_none());
        assert!(sanitize_host_authority("ctrl.example.com:abc").is_none());
        assert!(sanitize_host_authority("u@ctrl.example.com").is_none());
        assert!(sanitize_host_authority("ctrl.example.com;sh").is_none());
        assert!(sanitize_host_authority("ctrl..example.com").is_none());
        assert!(sanitize_host_authority("[::]:80").is_none());
        assert!(sanitize_host_authority("0.0.0.0:80").is_none());
    }

    #[tokio::test]
    async fn install_payload_prefers_valid_host_when_public_url_is_not_explicit() {
        use crate::auth::MasterToken;
        use crate::store::Store;

        let state = AppState::new(
            Store::open_in_memory().unwrap(),
            MasterToken::new("tok"),
            "http://127.0.0.1:18080".to_string(),
            PathBuf::from("web/dist"),
        )
        .with_dynamic_public_url(true);

        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, "Bearer tok".parse().unwrap());
        headers.insert(header::HOST, "ctrl.example.com:8443".parse().unwrap());
        let resp = get_install_payload(
            State(state.clone()),
            headers,
            Query(TokenQuery::default()),
            AxumPath("linux".to_string()),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["controller_url"], "http://ctrl.example.com:8443");
        assert!(v["command"]
            .as_str()
            .unwrap()
            .contains("http://ctrl.example.com:8443/install/linux.sh"));
        assert!(v["bind_uri"]
            .as_str()
            .unwrap()
            .contains("controller=http%3A%2F%2Fctrl.example.com%3A8443"));

        // Invalid Host header falls back to the configured public URL instead of
        // reflecting attacker-controlled text into the install command.
        let mut bad_headers = HeaderMap::new();
        bad_headers.insert(header::AUTHORIZATION, "Bearer tok".parse().unwrap());
        bad_headers.insert(header::HOST, "ctrl.example.com/evil".parse().unwrap());
        let resp = get_install_payload(
            State(state.clone()),
            bad_headers,
            Query(TokenQuery::default()),
            AxumPath("android".to_string()),
        )
        .await;
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["controller_url"], "http://127.0.0.1:18080");

        // Explicit/public-URL mode never trusts the Host header.
        let fixed = state.clone().with_dynamic_public_url(false);
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, "Bearer tok".parse().unwrap());
        headers.insert(header::HOST, "ctrl.example.com:8443".parse().unwrap());
        let resp = get_install_payload(
            State(fixed),
            headers,
            Query(TokenQuery::default()),
            AxumPath("linux".to_string()),
        )
        .await;
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["controller_url"], "http://127.0.0.1:18080");
    }

    #[tokio::test]
    async fn overview_counts_connected_ipv6_and_ipv4_variants() {
        use crate::auth::MasterToken;
        use crate::state::AgentSender;
        use crate::store::Store;
        use p2p_proto::LinkStatus;
        use std::path::PathBuf;

        let store = Store::open_in_memory().unwrap();
        let state = AppState::new(
            store,
            MasterToken::new("tok"),
            "http://127.0.0.1:18080".to_string(),
            PathBuf::from("web/dist"),
        );
        let (tx, _c, _p) = AgentSender::channel_pair();
        state.register_agent("a".to_string(), 1, tx).await;

        let now = unix_now();
        let mk = |to: &str, st: &str, kind: LinkPathKind| LinkStatus {
            from_device_id: "a".to_string(),
            to_device_id: to.to_string(),
            state: st.to_string(),
            path_kind: kind,
            peer_endpoint: "1.2.3.4:1000".to_string(),
            rtt_ms: 10.0,
            loss_pct: 0.0,
            tx_bytes: 0,
            rx_bytes: 0,
            retransmits: 0,
            udp_fec_sent: 0,
            udp_fec_recovered: 0,
            updated_at_unix: now,
            phase_detail: String::new(),
            attempt_count: 1,
        };
        state
            .replace_links_for_device(
                "a",
                vec![
                    mk("b", "connected", LinkPathKind::DirectIpv6),
                    mk("c", "connected", LinkPathKind::DirectLan),
                    mk("d", "connected", LinkPathKind::PunchIpv4),
                    mk("e", "connected", LinkPathKind::DirectIpv4),
                    mk("f", "connected", LinkPathKind::Unknown),
                    mk("g", "probing", LinkPathKind::DirectIpv4),
                ],
            )
            .await;

        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, "Bearer tok".parse().unwrap());
        let resp = get_overview(State(state), headers, Query(TokenQuery::default())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["active_direct_links"], 5);
        assert_eq!(v["ipv6_links"], 1);
        assert_eq!(v["ipv4_links"], 3);
    }
}
