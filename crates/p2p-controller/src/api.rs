use std::collections::{BTreeMap, HashSet};
use std::convert::Infallible;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, StatusCode, Uri};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::Json;
use futures_util::stream;
use p2p_proto::{
    ControllerToAgent, DeviceInfo, DeviceOs, LinkPathKind, NetworkConfig, NetworkMode,
    PowerActionKind, PROTOCOL_VERSION,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncSeekExt, SeekFrom};
use tokio::sync::broadcast;

use crate::auth::is_authorized;
use crate::state::{unix_now, AppState, ProxyError};
use crate::updates::{
    android_abi_for_arch, canonical_target_key, compare_semver, is_safe_artifact_filename,
    manifest_to_release_artifacts, normalize_version,
};

#[derive(Debug, Default, Deserialize)]
pub struct TokenQuery {
    pub token: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct AndroidApkQuery {
    pub abi: Option<String>,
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

    let devices = match state.list_devices().await {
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
    let mut devices = state.list_devices().await.map_err(|e| e.to_string())?;
    for dev in &mut devices {
        dev.online = state
            .is_device_online(&dev.device_id, dev.online, dev.last_seen_unix)
            .await;
    }
    Ok(devices)
}

pub(crate) fn enrich_devices_virtual_ips(devices: &mut [DeviceInfo], config: &NetworkConfig) {
    if config.mode == NetworkMode::PortForward {
        for device in devices {
            device.virtual_ip = None;
        }
        return;
    }

    for device in devices {
        if let Some(vip) = config
            .members
            .iter()
            .find(|m| m.device_id == device.device_id)
            .and_then(|m| m.virtual_ip.as_deref())
            .map(str::trim)
            .filter(|vip| !vip.is_empty())
        {
            device.virtual_ip = Some(vip.to_string());
        }
    }
}

async fn build_sse_snapshot_json(state: &AppState) -> Result<String, String> {
    let mut devices = build_devices_snapshot(state).await?;
    let links = state.list_links().await;
    let network = state.cached_network_config().await;
    let updates = state.list_update_jobs().await;
    enrich_devices_virtual_ips(&mut devices, &network);
    Ok(json!({
        "devices": devices,
        "links": links,
        "network": network,
        "updates": updates,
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
        Ok(mut devices) => {
            let network = state.cached_network_config().await;
            enrich_devices_virtual_ips(&mut devices, &network);
            Json(devices).into_response()
        }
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

    match state.get_device(&device_id).await {
        Ok(Some(_)) => (
            StatusCode::CONFLICT,
            Json(json!({
                "ok": false,
                "error": "device_offline",
                "message": format!("device '{device_id}' is offline"),
            })),
        )
            .into_response(),
        Ok(None) => (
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

    let mut resp = Sse::new(event_stream)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("keepalive"),
        )
        .into_response();
    let resp_headers = resp.headers_mut();
    resp_headers.insert(
        header::HeaderName::from_static("x-accel-buffering"),
        header::HeaderValue::from_static("no"),
    );
    resp_headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-cache, no-transform"),
    );
    resp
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

/// Reconciles member `virtual_ip` assignments so every member has a unique,
/// valid host IP inside `config.virtual_cidr`.
///
/// - Members whose existing `virtual_ip` is already a valid, unused host inside
///   `config.virtual_cidr` keep their exact IP.
/// - Remaining members (empty, invalid, duplicate, or outside `config.virtual_cidr`)
///   first try preserving their previous host suffix in the new subnet, and
///   otherwise receive the lowest unused host IP.
pub(crate) fn reconcile_member_virtual_ips(config: &mut NetworkConfig) {
    let Some((addr_str, prefix_str)) = config.virtual_cidr.trim().split_once('/') else {
        return;
    };
    let Ok(base_ip) = addr_str.trim().parse::<Ipv4Addr>() else {
        return;
    };
    let Ok(prefix_len) = prefix_str.trim().parse::<u8>() else {
        return;
    };
    if prefix_len == 0 || prefix_len >= 31 {
        return;
    }

    let mask = u32::MAX << (32 - prefix_len);
    let network = u32::from(base_ip) & mask;
    let broadcast = network | !mask;
    let host_mask = !mask;
    let is_valid_host = |ip: u32| (ip & mask) == network && ip != network && ip != broadcast;

    let mut used: HashSet<u32> = HashSet::with_capacity(config.members.len());
    let mut kept = vec![false; config.members.len()];

    for (idx, member) in config.members.iter().enumerate() {
        if let Some(ref vip_str) = member.virtual_ip {
            if let Ok(ip) = vip_str.trim().parse::<Ipv4Addr>() {
                let ip_u32 = u32::from(ip);
                if is_valid_host(ip_u32) && used.insert(ip_u32) {
                    kept[idx] = true;
                }
            }
        }
    }

    let mut next_host = network + 1;
    for (idx, member) in config.members.iter_mut().enumerate() {
        if kept[idx] {
            continue;
        }

        let mut assigned = false;
        if let Some(ref vip_str) = member.virtual_ip {
            if let Ok(old_ip) = vip_str.trim().parse::<Ipv4Addr>() {
                let candidate = network | (u32::from(old_ip) & host_mask);
                if is_valid_host(candidate) && used.insert(candidate) {
                    member.virtual_ip = Some(Ipv4Addr::from(candidate).to_string());
                    assigned = true;
                }
            }
        }

        if !assigned {
            while next_host < broadcast {
                let candidate = next_host;
                next_host += 1;
                if used.insert(candidate) {
                    member.virtual_ip = Some(Ipv4Addr::from(candidate).to_string());
                    break;
                }
            }
        }
    }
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

    reconcile_member_virtual_ips(&mut config);
    config.updated_at_unix = unix_now();
    if let Err(err) = state.update_network_config(config.clone()).await {
        return internal_error(err.to_string());
    }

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

fn forwarded_proto_scheme(headers: &HeaderMap) -> Option<&'static str> {
    let raw = headers.get("x-forwarded-proto")?.to_str().ok()?;
    let first = raw.split(',').next()?.trim();
    if first.eq_ignore_ascii_case("https") {
        Some("https")
    } else if first.eq_ignore_ascii_case("http") {
        Some("http")
    } else {
        None
    }
}

fn public_url_scheme(fallback: &str, headers: &HeaderMap, trust_proxy_headers: bool) -> &'static str {
    if trust_proxy_headers {
        if let Some(proto) = forwarded_proto_scheme(headers) {
            return proto;
        }
    }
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
                return format!(
                    "{}://{authority}",
                    public_url_scheme(&state.public_url, headers, state.trust_proxy_headers)
                );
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
    let fallback_controller_url = state.fallback_public_url.as_deref();
    let token = state.master_token.as_str();
    if has_forbidden_install_char(&controller_url)
        || has_forbidden_install_char(token)
        || fallback_controller_url.is_some_and(has_forbidden_install_char)
    {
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

    let mut bind_uri = format!(
        "p2p-remote://bind?controller={}&token={}",
        percent_encode_query(&controller_url),
        percent_encode_query(token),
    );
    if let Some(fallback) = fallback_controller_url {
        bind_uri.push_str("&fallback=");
        bind_uri.push_str(&percent_encode_query(fallback));
    }

    let mut payload = match platform.to_ascii_lowercase().as_str() {
        "windows" => {
            let ps_ctrl = escape_ps_single_quoted(&controller_url);
            let ps_tok = escape_ps_single_quoted(token);
            let ps_script_url =
                escape_ps_single_quoted(&format!("{controller_url}/install/windows.ps1"));
            let command = format!(
                "$env:P2P_CONTROLLER='{ps_ctrl}'; $env:P2P_TOKEN='{ps_tok}'; irm '{ps_script_url}' | iex"
            );
            json!({
                "platform": "windows",
                "controller_url": controller_url,
                "token": token,
                "command": command,
                "bind_uri": bind_uri,
                "qr_payload": bind_uri,
            })
        }
        "linux" => {
            let sh_ctrl = escape_posix_single_quoted(&controller_url);
            let sh_tok = escape_posix_single_quoted(token);
            let sh_script_url =
                escape_posix_single_quoted(&format!("{controller_url}/install/linux.sh"));
            let command = format!(
                "curl -fsSL '{sh_script_url}' | bash -s -- --controller '{sh_ctrl}' --token '{sh_tok}'"
            );
            json!({
                "platform": "linux",
                "controller_url": controller_url,
                "token": token,
                "command": command,
                "bind_uri": bind_uri,
                "qr_payload": bind_uri,
            })
        }
        "android" => json!({
            "platform": "android",
            "controller_url": controller_url,
            "token": token,
            "command": bind_uri,
            "bind_uri": bind_uri,
            "qr_payload": bind_uri,
        }),
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({
                    "ok": false,
                    "error": "unsupported_platform",
                    "message": "supported platforms: windows, linux, android",
                })),
            )
                .into_response();
        }
    };

    if let Some(fallback) = fallback_controller_url {
        if let Some(obj) = payload.as_object_mut() {
            obj.insert("fallback_controller_url".to_string(), json!(fallback));
        }
    }

    Json(payload).into_response()
}

const DEFAULT_GITHUB_RELEASE_URL: &str = "https://github.com/2061969365/p2p-remote/releases/latest";
const DEFAULT_ANDROID_APK_URL: &str = "/api/v1/releases/android/latest.apk";
const ANDROID_LATEST_MANIFEST_FILE: &str = "android-latest.json";
const ANDROID_LATEST_APK_FILE: &str = "p2p-remote-android.apk";

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
struct AndroidLatestManifest {
    #[serde(default = "default_true")]
    available: bool,
    #[serde(default)]
    version_code: u64,
    #[serde(default)]
    version_name: String,
    #[serde(default)]
    changelog: String,
    #[serde(default)]
    download_url: String,
    #[serde(default)]
    github_release_url: String,
    #[serde(default)]
    sha256: String,
    #[serde(default)]
    file_size: u64,
    #[serde(default)]
    published_at: String,
    #[serde(default)]
    force: bool,
    #[serde(default)]
    abi_downloads: Option<BTreeMap<String, String>>,
    #[serde(default)]
    abi_sha256: Option<BTreeMap<String, String>>,
    #[serde(default)]
    abi_sizes: Option<BTreeMap<String, u64>>,
}

fn normalize_allowed_android_abi(raw: Option<&str>) -> Option<&'static str> {
    match raw.map(str::trim) {
        Some("arm64-v8a") => Some("arm64-v8a"),
        Some("armeabi-v7a") => Some("armeabi-v7a"),
        Some("x86_64") => Some("x86_64"),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ByteRangeParse {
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

fn parse_byte_range(raw: &str, total_size: u64) -> ByteRangeParse {
    let trimmed = raw.trim();
    if trimmed.len() < 6 || !trimmed[..6].eq_ignore_ascii_case("bytes=") {
        return ByteRangeParse::Ignore;
    }
    let spec = trimmed[6..].trim();
    if spec.contains(',') {
        return ByteRangeParse::Ignore;
    }
    let Some((start_str, end_str)) = spec.split_once('-') else {
        return ByteRangeParse::Ignore;
    };

    match (start_str.is_empty(), end_str.is_empty()) {
        (true, true) => ByteRangeParse::Ignore,
        (true, false) => {
            let Some(suffix) = parse_ascii_u64(end_str) else {
                return ByteRangeParse::Ignore;
            };
            if suffix == 0 || total_size == 0 {
                return ByteRangeParse::Unsatisfiable;
            }
            let start = total_size.saturating_sub(suffix);
            ByteRangeParse::Satisfiable(start, total_size - 1)
        }
        (false, true) => {
            let Some(start) = parse_ascii_u64(start_str) else {
                return ByteRangeParse::Ignore;
            };
            if total_size == 0 || start >= total_size {
                return ByteRangeParse::Unsatisfiable;
            }
            ByteRangeParse::Satisfiable(start, total_size - 1)
        }
        (false, false) => {
            let (Some(start), Some(end)) = (parse_ascii_u64(start_str), parse_ascii_u64(end_str))
            else {
                return ByteRangeParse::Ignore;
            };
            if start > end {
                return ByteRangeParse::Ignore;
            }
            if total_size == 0 || start >= total_size {
                return ByteRangeParse::Unsatisfiable;
            }
            ByteRangeParse::Satisfiable(start, end.min(total_size - 1))
        }
    }
}

/// `GET /api/v1/app/version` (public, fixed filename `android-latest.json`)
pub async fn get_app_version(State(state): State<AppState>) -> Response {
    let manifest_path = state.releases_dir.join(ANDROID_LATEST_MANIFEST_FILE);
    let raw = match tokio::fs::read_to_string(&manifest_path).await {
        Ok(content) => content,
        Err(_) => {
            return (
                StatusCode::OK,
                Json(json!({
                    "available": false,
                    "github_release_url": DEFAULT_GITHUB_RELEASE_URL,
                })),
            )
                .into_response();
        }
    };

    let manifest: AndroidLatestManifest = match serde_json::from_str(&raw) {
        Ok(m) => m,
        Err(_) => {
            return (
                StatusCode::OK,
                Json(json!({
                    "available": false,
                    "github_release_url": DEFAULT_GITHUB_RELEASE_URL,
                })),
            )
                .into_response();
        }
    };

    let download_url = if manifest.download_url.trim().is_empty() {
        DEFAULT_ANDROID_APK_URL.to_string()
    } else {
        manifest.download_url
    };
    let github_release_url = if manifest.github_release_url.trim().is_empty() {
        DEFAULT_GITHUB_RELEASE_URL.to_string()
    } else {
        manifest.github_release_url
    };

    let mut payload = json!({
        "available": manifest.available,
        "version_code": manifest.version_code,
        "version_name": manifest.version_name,
        "changelog": manifest.changelog,
        "download_url": download_url,
        "github_release_url": github_release_url,
        "sha256": manifest.sha256,
        "file_size": manifest.file_size,
        "published_at": manifest.published_at,
        "force": manifest.force,
    });
    if let Some(obj) = payload.as_object_mut() {
        if let Some(abi_downloads) = manifest.abi_downloads {
            obj.insert("abi_downloads".to_string(), json!(abi_downloads));
        }
        if let Some(abi_sha256) = manifest.abi_sha256 {
            obj.insert("abi_sha256".to_string(), json!(abi_sha256));
        }
        if let Some(abi_sizes) = manifest.abi_sizes {
            obj.insert("abi_sizes".to_string(), json!(abi_sizes));
        }
    }

    (StatusCode::OK, Json(payload)).into_response()
}

async fn serve_android_latest_apk(
    state: AppState,
    headers: HeaderMap,
    abi: Option<&str>,
    is_head: bool,
) -> Response {
    let (apk_path, filename) = match normalize_allowed_android_abi(abi) {
        Some(valid_abi) => {
            let abi_filename = format!("p2p-remote-android-{valid_abi}.apk");
            let abi_path = state.releases_dir.join(&abi_filename);
            if tokio::fs::metadata(&abi_path)
                .await
                .is_ok_and(|m| m.is_file())
            {
                (abi_path, abi_filename)
            } else {
                (
                    state.releases_dir.join(ANDROID_LATEST_APK_FILE),
                    ANDROID_LATEST_APK_FILE.to_string(),
                )
            }
        }
        None => (
            state.releases_dir.join(ANDROID_LATEST_APK_FILE),
            ANDROID_LATEST_APK_FILE.to_string(),
        ),
    };
    let mut file = match tokio::fs::File::open(&apk_path).await {
        Ok(f) => f,
        Err(_) => {
            if is_head {
                return Response::builder()
                    .status(StatusCode::NOT_FOUND)
                    .body(Body::empty())
                    .unwrap_or_else(|e| internal_error(e.to_string()));
            }
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": "not_found" })),
            )
                .into_response();
        }
    };

    let meta = match file.metadata().await {
        Ok(m) if m.is_file() => m,
        _ => {
            if is_head {
                return Response::builder()
                    .status(StatusCode::NOT_FOUND)
                    .body(Body::empty())
                    .unwrap_or_else(|e| internal_error(e.to_string()));
            }
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": "not_found" })),
            )
                .into_response();
        }
    };

    let total_size = meta.len();
    let range_res = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(|raw| parse_byte_range(raw, total_size))
        .unwrap_or(ByteRangeParse::Ignore);

    let (status, start, len, content_range) = match range_res {
        ByteRangeParse::Satisfiable(start, end) => (
            StatusCode::PARTIAL_CONTENT,
            start,
            end.saturating_sub(start).saturating_add(1),
            Some(format!("bytes {start}-{end}/{total_size}")),
        ),
        ByteRangeParse::Unsatisfiable => {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_RANGE, format!("bytes */{total_size}"))
                .header(header::CACHE_CONTROL, "no-store")
                .body(Body::empty())
                .unwrap_or_else(|e| internal_error(e.to_string()));
        }
        ByteRangeParse::Ignore => (StatusCode::OK, 0, total_size, None),
    };

    let content_disposition = format!("attachment; filename=\"{filename}\"");
    let mut builder = Response::builder()
        .status(status)
        .header(
            header::CONTENT_TYPE,
            "application/vnd.android.package-archive",
        )
        .header(header::CONTENT_DISPOSITION, content_disposition)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, len.to_string())
        .header(header::CACHE_CONTROL, "no-store");

    if let Some(cr) = content_range {
        builder = builder.header(header::CONTENT_RANGE, cr);
    }

    if is_head {
        return builder
            .body(Body::empty())
            .unwrap_or_else(|e| internal_error(e.to_string()));
    }

    if start > 0 {
        if let Err(err) = file.seek(SeekFrom::Start(start)).await {
            return internal_error(err.to_string());
        }
    }

    let byte_stream = stream::unfold((file, len), |(mut file, remaining)| async move {
        if remaining == 0 {
            return None;
        }
        let to_read = remaining.min(64 * 1024) as usize;
        let mut buf = vec![0u8; to_read];
        match file.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((
                    Ok::<Bytes, std::io::Error>(Bytes::from(buf)),
                    (file, remaining.saturating_sub(n as u64)),
                ))
            }
            Err(e) => Some((Err(e), (file, 0))),
        }
    });

    builder
        .body(Body::from_stream(byte_stream))
        .unwrap_or_else(|e| internal_error(e.to_string()))
}

/// `GET /api/v1/releases/android/latest.apk` (public, optional `?abi=...`, Range-capable)
pub async fn download_android_latest_apk(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<AndroidApkQuery>,
) -> Response {
    serve_android_latest_apk(state, headers, query.abi.as_deref(), false).await
}

/// `HEAD /api/v1/releases/android/latest.apk` (public, optional `?abi=...`)
pub async fn head_android_latest_apk(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<AndroidApkQuery>,
) -> Response {
    serve_android_latest_apk(state, headers, query.abi.as_deref(), true).await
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

    match state.store.list_releases_async().await {
        Ok(releases) if !releases.is_empty() => Json(releases).into_response(),
        Ok(_) => match state.load_or_refresh_manifest(false).await {
            Ok((_, manifest)) => Json(manifest_to_release_artifacts(&manifest)).into_response(),
            Err(_) => Json(Vec::<p2p_proto::ReleaseArtifact>::new()).into_response(),
        },
        Err(err) => internal_error(err.to_string()),
    }
}

/// `GET /api/v1/releases/manifest`
pub async fn get_release_manifest(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
) -> Response {
    if !is_authorized(&state, &headers, query.token.as_deref()) {
        return unauthorized();
    }

    match state.load_or_refresh_manifest(false).await {
        Ok((loaded_at_unix, manifest)) => Json(json!({
            "ok": true,
            "available": true,
            "loaded_at_unix": loaded_at_unix,
            "manifest": manifest,
        }))
        .into_response(),
        Err(err) => Json(json!({
            "ok": true,
            "available": false,
            "error": err,
            "manifest": null,
        }))
        .into_response(),
    }
}

/// `POST /api/v1/releases/refresh`
pub async fn refresh_release_manifest(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
) -> Response {
    if !is_authorized(&state, &headers, query.token.as_deref()) {
        return unauthorized();
    }

    match state.load_or_refresh_manifest(true).await {
        Ok((loaded_at_unix, manifest)) => {
            state.emit_event("releases");
            Json(json!({
                "ok": true,
                "available": true,
                "loaded_at_unix": loaded_at_unix,
                "targets": manifest.targets.len(),
                "manifest": manifest,
            }))
            .into_response()
        }
        Err(err) => (
            StatusCode::NOT_FOUND,
            Json(json!({
                "ok": false,
                "error": "manifest_unavailable",
                "message": err,
            })),
        )
            .into_response(),
    }
}

async fn serve_release_artifact_impl(
    state: AppState,
    headers: HeaderMap,
    target: String,
    component: String,
    is_head: bool,
) -> Response {
    let (_, manifest) = match state.load_or_refresh_manifest(false).await {
        Ok(m) => m,
        Err(_) => match state.load_or_refresh_manifest(true).await {
            Ok(m) => m,
            Err(_) => {
                return (
                    StatusCode::NOT_FOUND,
                    Json(json!({ "ok": false, "error": "manifest_not_found" })),
                )
                    .into_response();
            }
        },
    };

    let Some(target_rel) = manifest.targets.get(&target) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "target_not_found" })),
        )
            .into_response();
    };
    let Some(art) = target_rel.artifacts.get(&component) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "component_not_found" })),
        )
            .into_response();
    };
    if !is_safe_artifact_filename(&art.filename) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "invalid_filename" })),
        )
            .into_response();
    }

    let file_path = state.releases_dir.join(&art.filename);
    let mut file = match tokio::fs::File::open(&file_path).await {
        Ok(f) => f,
        Err(_) => {
            if is_head {
                return Response::builder()
                    .status(StatusCode::NOT_FOUND)
                    .body(Body::empty())
                    .unwrap_or_else(|e| internal_error(e.to_string()));
            }
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": "artifact_file_not_found" })),
            )
                .into_response();
        }
    };

    let meta = match file.metadata().await {
        Ok(m) if m.is_file() => m,
        _ => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "ok": false, "error": "artifact_file_not_found" })),
            )
                .into_response();
        }
    };

    let total_size = meta.len();
    let range_res = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(|raw| parse_byte_range(raw, total_size))
        .unwrap_or(ByteRangeParse::Ignore);

    let (status, start, len, content_range) = match range_res {
        ByteRangeParse::Satisfiable(start, end) => (
            StatusCode::PARTIAL_CONTENT,
            start,
            end.saturating_sub(start).saturating_add(1),
            Some(format!("bytes {start}-{end}/{total_size}")),
        ),
        ByteRangeParse::Unsatisfiable => {
            return Response::builder()
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_RANGE, format!("bytes */{total_size}"))
                .header(header::CACHE_CONTROL, "no-store")
                .body(Body::empty())
                .unwrap_or_else(|e| internal_error(e.to_string()));
        }
        ByteRangeParse::Ignore => (StatusCode::OK, 0, total_size, None),
    };

    let content_type = if art.filename.ends_with(".apk") {
        "application/vnd.android.package-archive"
    } else {
        "application/octet-stream"
    };
    let content_disposition = format!("attachment; filename=\"{}\"", art.filename);
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_DISPOSITION, content_disposition)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, len.to_string())
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-artifact-sha256", &art.sha256);

    if let Some(cr) = content_range {
        builder = builder.header(header::CONTENT_RANGE, cr);
    }

    if is_head {
        return builder
            .body(Body::empty())
            .unwrap_or_else(|e| internal_error(e.to_string()));
    }

    if start > 0 {
        if let Err(err) = file.seek(SeekFrom::Start(start)).await {
            return internal_error(err.to_string());
        }
    }

    let byte_stream = stream::unfold((file, len), |(mut file, remaining)| async move {
        if remaining == 0 {
            return None;
        }
        let to_read = remaining.min(64 * 1024) as usize;
        let mut buf = vec![0u8; to_read];
        match file.read(&mut buf).await {
            Ok(0) => None,
            Ok(n) => {
                buf.truncate(n);
                Some((
                    Ok::<Bytes, std::io::Error>(Bytes::from(buf)),
                    (file, remaining.saturating_sub(n as u64)),
                ))
            }
            Err(e) => Some((Err(e), (file, 0))),
        }
    });

    builder
        .body(Body::from_stream(byte_stream))
        .unwrap_or_else(|e| internal_error(e.to_string()))
}

/// `GET /api/v1/releases/download/:target/:component` (public, strict allowlist from `latest.json`)
pub async fn download_release_artifact(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath((target, component)): AxumPath<(String, String)>,
) -> Response {
    serve_release_artifact_impl(state, headers, target, component, false).await
}

/// `HEAD /api/v1/releases/download/:target/:component` (public, strict allowlist from `latest.json`)
pub async fn head_release_artifact(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath((target, component)): AxumPath<(String, String)>,
) -> Response {
    serve_release_artifact_impl(state, headers, target, component, true).await
}

#[derive(Debug, Default, Deserialize)]
pub struct TriggerUpdateRequest {
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub component: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct TriggerUpdateAllRequest {
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub target_filter: Option<String>,
    #[serde(default)]
    pub platforms: Vec<String>,
}

fn matches_update_all_filter(req: &TriggerUpdateAllRequest, os: DeviceOs, arch: &str) -> bool {
    let target_key = canonical_target_key(os, arch);
    if let Some(filter) = req
        .target_filter
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !target_key.is_some_and(|k| k.eq_ignore_ascii_case(filter)) {
            return false;
        }
    }
    let normalized_platforms: Vec<&str> = req
        .platforms
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if !normalized_platforms.is_empty() {
        let os_str = match os {
            DeviceOs::Windows => "windows",
            DeviceOs::Linux => "linux",
            DeviceOs::MacOS => "macos",
            DeviceOs::Android => "android",
        };
        let matched = normalized_platforms.iter().any(|p| {
            target_key.is_some_and(|k| k.eq_ignore_ascii_case(p)) || os_str.eq_ignore_ascii_case(p)
        });
        if !matched {
            return false;
        }
    }
    true
}

#[derive(Debug, Deserialize)]
pub struct TriggerPowerRequest {
    pub action: PowerActionKind,
    #[serde(default = "default_power_delay_secs")]
    pub delay_secs: u32,
    #[serde(default)]
    pub confirm_token: String,
}

fn default_power_delay_secs() -> u32 {
    5
}

fn resolve_artifact_url(public_base: &str, raw_url: &str) -> String {
    let trimmed = raw_url.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else if trimmed.starts_with('/') {
        format!("{}{}", public_base.trim_end_matches('/'), trimmed)
    } else {
        format!("{}/{}", public_base.trim_end_matches('/'), trimmed)
    }
}

async fn dispatch_update_for_device(
    state: &AppState,
    public_base: &str,
    device: &DeviceInfo,
    manifest: &crate::updates::UnifiedReleaseManifest,
    force: bool,
    requested_component: Option<&str>,
) -> Result<crate::updates::UpdateJob, (StatusCode, &'static str, String)> {
    if !state
        .is_device_online(&device.device_id, device.online, device.last_seen_unix)
        .await
    {
        return Err((
            StatusCode::CONFLICT,
            "device_offline",
            format!("device '{}' is currently offline", device.device_id),
        ));
    }

    if !device.capabilities.ota_update && !force {
        return Err((
            StatusCode::CONFLICT,
            "ota_unsupported",
            format!(
                "device '{}' (v{}) does not advertise OTA self-update capability; upgrade once manually or pass force=true",
                device.device_id, device.version
            ),
        ));
    }

    if state.has_active_update_job(&device.device_id).await {
        return Err((
            StatusCode::CONFLICT,
            "update_in_progress",
            format!("device '{}' already has an active update job", device.device_id),
        ));
    }

    let Some(target_key) = canonical_target_key(device.os, &device.arch) else {
        return Err((
            StatusCode::BAD_REQUEST,
            "unsupported_platform",
            format!("unsupported platform {:?}/{}", device.os, device.arch),
        ));
    };

    let Some(target_rel) = manifest.targets.get(target_key) else {
        return Err((
            StatusCode::NOT_FOUND,
            "target_release_not_found",
            format!("no release entry for target '{target_key}' in latest.json"),
        ));
    };

    if !force {
        if let Some(ord) = compare_semver(&device.version, &target_rel.version) {
            if ord == std::cmp::Ordering::Equal {
                return Err((
                    StatusCode::CONFLICT,
                    "already_up_to_date",
                    format!(
                        "device '{}' is already at v{}",
                        device.device_id,
                        normalize_version(&target_rel.version)
                    ),
                ));
            }
            if ord == std::cmp::Ordering::Greater {
                return Err((
                    StatusCode::CONFLICT,
                    "downgrade_blocked",
                    format!(
                        "device '{}' is running newer version v{} > v{} (pass force=true to downgrade)",
                        device.device_id,
                        normalize_version(&device.version),
                        normalize_version(&target_rel.version)
                    ),
                ));
            }
        }
    }

    let component_key = if let Some(c) = requested_component.map(str::trim).filter(|s| !s.is_empty())
    {
        c.to_string()
    } else if device.os == DeviceOs::Android {
        let abi = android_abi_for_arch(&device.arch);
        if target_rel.artifacts.contains_key(abi) {
            abi.to_string()
        } else {
            "universal".to_string()
        }
    } else {
        "agent".to_string()
    };

    let Some(art) = target_rel.artifacts.get(&component_key) else {
        return Err((
            StatusCode::NOT_FOUND,
            "artifact_not_found",
            format!("component '{component_key}' missing for target '{target_key}'"),
        ));
    };

    let download_url = resolve_artifact_url(public_base, &art.url);
    let (tray_download_url, tray_sha256) = if device.os == DeviceOs::Windows && component_key == "agent"
    {
        match target_rel.artifacts.get("tray") {
            Some(tray) => (
                Some(resolve_artifact_url(public_base, &tray.url)),
                Some(tray.sha256.clone()),
            ),
            None => (None, None),
        }
    } else {
        (None, None)
    };

    let job = state
        .create_update_job(
            &device.device_id,
            target_key,
            &device.version,
            &target_rel.version,
            Some(art.size_bytes),
            force,
        )
        .await;

    let cmd = ControllerToAgent::UpdateCommand {
        job_id: job.job_id.clone(),
        target_version: target_rel.version.clone(),
        download_url,
        sha256: art.sha256.clone(),
        size_bytes: art.size_bytes,
        force,
        component: Some(component_key),
        tray_download_url,
        tray_sha256,
    };

    if !state.send_to_device(&device.device_id, cmd).await {
        let _ = state
            .fail_update_job(&job.job_id, "failed to push update command over WebSocket".to_string())
            .await;
        return Err((
            StatusCode::CONFLICT,
            "device_offline",
            format!("device '{}' disconnected before dispatch", device.device_id),
        ));
    }

    Ok(job)
}

/// `POST /api/v1/devices/:id/update`
pub async fn trigger_device_update(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    AxumPath(device_id): AxumPath<String>,
    body: Option<Json<TriggerUpdateRequest>>,
) -> Response {
    if !is_authorized(&state, &headers, query.token.as_deref()) {
        return unauthorized();
    }

    let req = body.map(|Json(v)| v).unwrap_or_default();
    let (_, manifest) = match state.load_or_refresh_manifest(false).await {
        Ok(m) => m,
        Err(_) => match state.load_or_refresh_manifest(true).await {
            Ok(m) => m,
            Err(err) => {
                return (
                    StatusCode::NOT_FOUND,
                    Json(json!({
                        "ok": false,
                        "error": "manifest_unavailable",
                        "message": err,
                    })),
                )
                    .into_response();
            }
        },
    };

    let devices = match build_devices_snapshot(&state).await {
        Ok(d) => d,
        Err(err) => return internal_error(err),
    };
    let Some(device) = devices.into_iter().find(|d| d.device_id == device_id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "error": "device_not_found" })),
        )
            .into_response();
    };

    let public_base = resolve_controller_url(&state, &headers);
    match dispatch_update_for_device(
        &state,
        &public_base,
        &device,
        &manifest,
        req.force,
        req.component.as_deref(),
    )
    .await
    {
        Ok(job) => (
            StatusCode::ACCEPTED,
            Json(json!({ "ok": true, "job": job })),
        )
            .into_response(),
        Err((status, code, message)) => (
            status,
            Json(json!({ "ok": false, "error": code, "message": message })),
        )
            .into_response(),
    }
}

/// `POST /api/v1/devices/update-all`
pub async fn trigger_update_all(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    body: Option<Json<TriggerUpdateAllRequest>>,
) -> Response {
    if !is_authorized(&state, &headers, query.token.as_deref()) {
        return unauthorized();
    }

    let req = body.map(|Json(v)| v).unwrap_or_default();
    let (_, manifest) = match state.load_or_refresh_manifest(false).await {
        Ok(m) => m,
        Err(_) => match state.load_or_refresh_manifest(true).await {
            Ok(m) => m,
            Err(err) => {
                return (
                    StatusCode::NOT_FOUND,
                    Json(json!({
                        "ok": false,
                        "error": "manifest_unavailable",
                        "message": err,
                    })),
                )
                    .into_response();
            }
        },
    };

    let devices = match build_devices_snapshot(&state).await {
        Ok(d) => d,
        Err(err) => return internal_error(err),
    };
    let public_base = resolve_controller_url(&state, &headers);
    let mut queued = Vec::new();
    let mut skipped = Vec::new();

    for dev in devices {
        if !dev.online {
            continue;
        }
        if !matches_update_all_filter(&req, dev.os, &dev.arch) {
            continue;
        }
        match dispatch_update_for_device(&state, &public_base, &dev, &manifest, req.force, None)
            .await
        {
            Ok(job) => queued.push(job),
            Err((_, code, message)) => skipped.push(json!({
                "device_id": dev.device_id,
                "reason": code,
                "message": message,
            })),
        }
    }

    (
        StatusCode::ACCEPTED,
        Json(json!({
            "ok": true,
            "queued_count": queued.len(),
            "queued": queued,
            "skipped": skipped,
        })),
    )
        .into_response()
}

/// `GET /api/v1/updates`
pub async fn list_update_jobs(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
) -> Response {
    if !is_authorized(&state, &headers, query.token.as_deref()) {
        return unauthorized();
    }
    Json(json!({
        "ok": true,
        "updates": state.list_update_jobs().await,
    }))
    .into_response()
}

/// `POST /api/v1/devices/:id/power` (controller-mediated remote power control over `/ws/agent`)
pub async fn trigger_device_power(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<TokenQuery>,
    AxumPath(device_id): AxumPath<String>,
    Json(req): Json<TriggerPowerRequest>,
) -> Response {
    if !is_authorized(&state, &headers, query.token.as_deref()) {
        return unauthorized();
    }

    match state
        .send_power_control_request(
            &device_id,
            req.action,
            req.delay_secs,
            req.confirm_token,
            Duration::from_secs(15),
        )
        .await
    {
        Ok(result) => Json(json!({
            "ok": true,
            "peer": device_id,
            "result": result,
        }))
        .into_response(),
        Err(ProxyError::AgentOffline(_)) => (
            StatusCode::CONFLICT,
            Json(json!({
                "ok": false,
                "error": "device_offline",
                "message": "target device is offline",
            })),
        )
            .into_response(),
        Err(ProxyError::Timeout) => (
            StatusCode::GATEWAY_TIMEOUT,
            Json(json!({
                "ok": false,
                "error": "power_timeout",
                "message": "device did not respond to power control request (may be running older agent)",
            })),
        )
            .into_response(),
        Err(ProxyError::Remote(msg)) => (
            StatusCode::BAD_REQUEST,
            Json(json!({
                "ok": false,
                "error": "power_rejected",
                "message": msg,
            })),
        )
            .into_response(),
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(json!({
                "ok": false,
                "error": "power_failed",
                "message": err.to_string(),
            })),
        )
            .into_response(),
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

    #[tokio::test]
    async fn app_version_and_android_apk_release_endpoints() {
        use crate::auth::MasterToken;
        use crate::store::Store;

        let tmp_dir = std::env::temp_dir().join(format!(
            "p2p-controller-releases-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let state = AppState::new(
            Store::open_in_memory().unwrap(),
            MasterToken::new("tok"),
            "http://127.0.0.1:18080".to_string(),
            PathBuf::from("web/dist"),
        )
        .with_releases_dir(tmp_dir.clone());

        // 1. Missing manifest -> 200 with available=false and GitHub fallback URL.
        let resp = get_app_version(State(state.clone())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["available"], false);
        assert_eq!(
            v["github_release_url"],
            "https://github.com/2061969365/p2p-remote/releases/latest"
        );

        // 2. Missing APK -> 404 Not Found.
        let resp = download_android_latest_apk(
            State(state.clone()),
            HeaderMap::new(),
            Query(AndroidApkQuery::default()),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);

        // 3. Present manifest with empty download_url -> defaults to /api/v1/releases/android/latest.apk.
        let manifest_json = json!({
            "available": true,
            "version_code": 25,
            "version_name": "0.25.0",
            "changelog": "Wave 25 release",
            "download_url": "",
            "github_release_url": "",
            "sha256": "deadbeef",
            "file_size": 26,
            "published_at": "2026-12-29T00:00:00Z",
            "force": false
        });
        std::fs::write(
            tmp_dir.join(ANDROID_LATEST_MANIFEST_FILE),
            serde_json::to_vec(&manifest_json).unwrap(),
        )
        .unwrap();

        let resp = get_app_version(State(state.clone())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["available"], true);
        assert_eq!(v["version_code"], 25);
        assert_eq!(v["version_name"], "0.25.0");
        assert_eq!(v["download_url"], "/api/v1/releases/android/latest.apk");
        assert_eq!(
            v["github_release_url"],
            "https://github.com/2061969365/p2p-remote/releases/latest"
        );
        assert_eq!(v["sha256"], "deadbeef");
        assert_eq!(v["file_size"], 26);
        assert_eq!(v["force"], false);

        // 4. Present APK -> full download (200) and Range (206) and invalid Range (416).
        let apk_bytes = b"abcdefghijklmnopqrstuvwxyz".to_vec();
        std::fs::write(tmp_dir.join(ANDROID_LATEST_APK_FILE), &apk_bytes).unwrap();

        let full_resp = download_android_latest_apk(
            State(state.clone()),
            HeaderMap::new(),
            Query(AndroidApkQuery::default()),
        )
        .await;
        assert_eq!(full_resp.status(), StatusCode::OK);
        assert_eq!(
            full_resp
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("application/vnd.android.package-archive")
        );
        assert_eq!(
            full_resp
                .headers()
                .get(header::CONTENT_DISPOSITION)
                .and_then(|v| v.to_str().ok()),
            Some("attachment; filename=\"p2p-remote-android.apk\"")
        );
        assert_eq!(
            full_resp
                .headers()
                .get(header::ACCEPT_RANGES)
                .and_then(|v| v.to_str().ok()),
            Some("bytes")
        );
        assert_eq!(
            full_resp
                .headers()
                .get(header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()),
            Some("26")
        );
        let full_body = axum::body::to_bytes(full_resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        assert_eq!(full_body.as_ref(), apk_bytes.as_slice());

        let mut range_headers = HeaderMap::new();
        range_headers.insert(header::RANGE, "bytes=4-9".parse().unwrap());
        let range_resp = download_android_latest_apk(
            State(state.clone()),
            range_headers,
            Query(AndroidApkQuery::default()),
        )
        .await;
        assert_eq!(range_resp.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            range_resp
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok()),
            Some("bytes 4-9/26")
        );
        assert_eq!(
            range_resp
                .headers()
                .get(header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok()),
            Some("6")
        );
        let range_body = axum::body::to_bytes(range_resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        assert_eq!(range_body.as_ref(), b"efghij");

        let mut bad_range = HeaderMap::new();
        bad_range.insert(header::RANGE, "bytes=100-200".parse().unwrap());
        let bad_resp =
            download_android_latest_apk(State(state), bad_range, Query(AndroidApkQuery::default()))
                .await;
        assert_eq!(bad_resp.status(), StatusCode::RANGE_NOT_SATISFIABLE);

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[tokio::test]
    async fn android_abi_apk_and_version_manifest_passthrough() {
        use crate::auth::MasterToken;
        use crate::store::Store;

        let tmp_dir = std::env::temp_dir().join(format!(
            "p2p-controller-abi-releases-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let state = AppState::new(
            Store::open_in_memory().unwrap(),
            MasterToken::new("tok"),
            "http://127.0.0.1:18080".to_string(),
            PathBuf::from("web/dist"),
        )
        .with_releases_dir(tmp_dir.clone());

        let manifest_json = json!({
            "available": true,
            "version_code": 27,
            "version_name": "0.2.7",
            "changelog": "Wave 26 split APKs",
            "download_url": "/api/v1/releases/android/latest.apk",
            "sha256": "fallbackhash",
            "file_size": 12,
            "published_at": "2026-12-30T00:00:00Z",
            "force": false,
            "abi_downloads": {
                "arm64-v8a": "/api/v1/releases/android/latest.apk?abi=arm64-v8a",
                "armeabi-v7a": "/api/v1/releases/android/latest.apk?abi=armeabi-v7a"
            },
            "abi_sha256": {
                "arm64-v8a": "hash64",
                "armeabi-v7a": "hash32"
            },
            "abi_sizes": {
                "arm64-v8a": 100,
                "armeabi-v7a": 90
            }
        });
        std::fs::write(
            tmp_dir.join(ANDROID_LATEST_MANIFEST_FILE),
            serde_json::to_vec(&manifest_json).unwrap(),
        )
        .unwrap();

        // 1. /api/v1/app/version passes through optional ABI maps.
        let version_resp = get_app_version(State(state.clone())).await;
        assert_eq!(version_resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(version_resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            v["abi_downloads"]["armeabi-v7a"],
            "/api/v1/releases/android/latest.apk?abi=armeabi-v7a"
        );
        assert_eq!(v["abi_sha256"]["arm64-v8a"], "hash64");
        assert_eq!(v["abi_sizes"]["armeabi-v7a"], 90);

        // 2. Write fallback APK and armeabi-v7a APK.
        let fallback_bytes = b"FALLBACK-APK".to_vec();
        let armv7_bytes = b"ARMV7-SPLIT-APK-DATA".to_vec();
        std::fs::write(tmp_dir.join(ANDROID_LATEST_APK_FILE), &fallback_bytes).unwrap();
        std::fs::write(
            tmp_dir.join("p2p-remote-android-armeabi-v7a.apk"),
            &armv7_bytes,
        )
        .unwrap();

        // 3. ?abi=armeabi-v7a serves the ABI-specific file.
        let abi_resp = download_android_latest_apk(
            State(state.clone()),
            HeaderMap::new(),
            Query(AndroidApkQuery {
                abi: Some("armeabi-v7a".to_string()),
            }),
        )
        .await;
        assert_eq!(abi_resp.status(), StatusCode::OK);
        assert_eq!(
            abi_resp
                .headers()
                .get(header::CONTENT_DISPOSITION)
                .and_then(|h| h.to_str().ok()),
            Some("attachment; filename=\"p2p-remote-android-armeabi-v7a.apk\"")
        );
        let abi_body = axum::body::to_bytes(abi_resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        assert_eq!(abi_body.as_ref(), armv7_bytes.as_slice());

        // 4. HEAD ?abi=armeabi-v7a reports exact ABI file length.
        let head_resp = head_android_latest_apk(
            State(state.clone()),
            HeaderMap::new(),
            Query(AndroidApkQuery {
                abi: Some("armeabi-v7a".to_string()),
            }),
        )
        .await;
        assert_eq!(head_resp.status(), StatusCode::OK);
        assert_eq!(
            head_resp
                .headers()
                .get(header::CONTENT_LENGTH)
                .and_then(|h| h.to_str().ok()),
            Some("20")
        );

        // 5. Missing ABI file (?abi=arm64-v8a) falls back cleanly to universal APK.
        let missing_abi_resp = download_android_latest_apk(
            State(state.clone()),
            HeaderMap::new(),
            Query(AndroidApkQuery {
                abi: Some("arm64-v8a".to_string()),
            }),
        )
        .await;
        assert_eq!(missing_abi_resp.status(), StatusCode::OK);
        let missing_body = axum::body::to_bytes(missing_abi_resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        assert_eq!(missing_body.as_ref(), fallback_bytes.as_slice());

        // 6. Path traversal attempt (?abi=../etc) is rejected by allowlist and falls back safely.
        let traversal_resp = download_android_latest_apk(
            State(state),
            HeaderMap::new(),
            Query(AndroidApkQuery {
                abi: Some("../etc".to_string()),
            }),
        )
        .await;
        assert_eq!(traversal_resp.status(), StatusCode::OK);
        assert_eq!(
            traversal_resp
                .headers()
                .get(header::CONTENT_DISPOSITION)
                .and_then(|h| h.to_str().ok()),
            Some("attachment; filename=\"p2p-remote-android.apk\"")
        );
        let traversal_body = axum::body::to_bytes(traversal_resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        assert_eq!(traversal_body.as_ref(), fallback_bytes.as_slice());

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn reconcile_member_virtual_ips_remaps_cidr_preserving_host_suffix() {
        let mut config = NetworkConfig {
            virtual_cidr: "10.3.1.0/24".to_string(),
            members: vec![
                p2p_proto::MemberConfig {
                    device_id: "dev-a".to_string(),
                    name: "dev-a".to_string(),
                    virtual_ip: Some("10.3.2.1".to_string()),
                    shared_routes: Vec::new(),
                    role_hint: None,
                },
                p2p_proto::MemberConfig {
                    device_id: "dev-b".to_string(),
                    name: "dev-b".to_string(),
                    virtual_ip: Some("10.3.2.2".to_string()),
                    shared_routes: Vec::new(),
                    role_hint: None,
                },
                p2p_proto::MemberConfig {
                    device_id: "dev-c".to_string(),
                    name: "dev-c".to_string(),
                    virtual_ip: Some("10.3.2.4".to_string()),
                    shared_routes: Vec::new(),
                    role_hint: None,
                },
            ],
            ..NetworkConfig::default()
        };

        reconcile_member_virtual_ips(&mut config);

        assert_eq!(config.members[0].virtual_ip.as_deref(), Some("10.3.1.1"));
        assert_eq!(config.members[1].virtual_ip.as_deref(), Some("10.3.1.2"));
        assert_eq!(config.members[2].virtual_ip.as_deref(), Some("10.3.1.4"));
    }

    #[test]
    fn reconcile_member_virtual_ips_keeps_valid_in_subnet_ips() {
        let mut config = NetworkConfig {
            virtual_cidr: "10.3.1.0/24".to_string(),
            members: vec![
                p2p_proto::MemberConfig {
                    device_id: "dev-a".to_string(),
                    name: "dev-a".to_string(),
                    virtual_ip: Some("10.3.1.42".to_string()),
                    shared_routes: Vec::new(),
                    role_hint: None,
                },
                p2p_proto::MemberConfig {
                    device_id: "dev-b".to_string(),
                    name: "dev-b".to_string(),
                    virtual_ip: Some("10.3.1.7".to_string()),
                    shared_routes: Vec::new(),
                    role_hint: None,
                },
            ],
            ..NetworkConfig::default()
        };

        reconcile_member_virtual_ips(&mut config);

        assert_eq!(config.members[0].virtual_ip.as_deref(), Some("10.3.1.42"));
        assert_eq!(config.members[1].virtual_ip.as_deref(), Some("10.3.1.7"));
    }

    #[test]
    fn reconcile_member_virtual_ips_handles_duplicates_and_out_of_range_suffixes() {
        let mut config = NetworkConfig {
            virtual_cidr: "10.3.1.0/26".to_string(), // valid hosts: 10.3.1.1..=10.3.1.62
            members: vec![
                p2p_proto::MemberConfig {
                    device_id: "dev-kept".to_string(),
                    name: "dev-kept".to_string(),
                    virtual_ip: Some("10.3.1.1".to_string()),
                    shared_routes: Vec::new(),
                    role_hint: None,
                },
                p2p_proto::MemberConfig {
                    device_id: "dev-dup-in-subnet".to_string(),
                    name: "dev-dup-in-subnet".to_string(),
                    virtual_ip: Some("10.3.1.1".to_string()),
                    shared_routes: Vec::new(),
                    role_hint: None,
                },
                p2p_proto::MemberConfig {
                    device_id: "dev-dup-suffix".to_string(),
                    name: "dev-dup-suffix".to_string(),
                    virtual_ip: Some("10.3.2.1".to_string()),
                    shared_routes: Vec::new(),
                    role_hint: None,
                },
                p2p_proto::MemberConfig {
                    device_id: "dev-broadcast-suffix".to_string(),
                    name: "dev-broadcast-suffix".to_string(),
                    virtual_ip: Some("10.3.2.63".to_string()), // host bits all 1s -> broadcast in /26
                    shared_routes: Vec::new(),
                    role_hint: None,
                },
                p2p_proto::MemberConfig {
                    device_id: "dev-network-suffix".to_string(),
                    name: "dev-network-suffix".to_string(),
                    virtual_ip: Some("10.3.2.64".to_string()), // host bits all 0s -> network in /26
                    shared_routes: Vec::new(),
                    role_hint: None,
                },
            ],
            ..NetworkConfig::default()
        };

        reconcile_member_virtual_ips(&mut config);

        assert_eq!(config.members[0].virtual_ip.as_deref(), Some("10.3.1.1"));
        assert_eq!(config.members[1].virtual_ip.as_deref(), Some("10.3.1.2"));
        assert_eq!(config.members[2].virtual_ip.as_deref(), Some("10.3.1.3"));
        assert_eq!(config.members[3].virtual_ip.as_deref(), Some("10.3.1.4"));
        assert_eq!(config.members[4].virtual_ip.as_deref(), Some("10.3.1.5"));
    }

    #[test]
    fn enrich_devices_virtual_ips_populates_in_tun_modes_and_clears_in_port_forward() {
        let make_devices = || {
            vec![
                DeviceInfo {
                    device_id: "dev-a".to_string(),
                    name: "dev-a".to_string(),
                    os: p2p_proto::DeviceOs::Windows,
                    arch: "x86_64".to_string(),
                    version: "0.1.0".to_string(),
                    capabilities: p2p_proto::DeviceCapabilities::default(),
                    nat_type: "cone".to_string(),
                    port_step: 0,
                    ipv4_candidates: Vec::new(),
                    ipv6_candidates: Vec::new(),
                    virtual_ip: None,
                    online: true,
                    last_seen_unix: 0,
                },
                DeviceInfo {
                    device_id: "dev-b".to_string(),
                    name: "dev-b".to_string(),
                    os: p2p_proto::DeviceOs::Android,
                    arch: "aarch64".to_string(),
                    version: "0.1.0".to_string(),
                    capabilities: p2p_proto::DeviceCapabilities::default(),
                    nat_type: "cone".to_string(),
                    port_step: 0,
                    ipv4_candidates: Vec::new(),
                    ipv6_candidates: Vec::new(),
                    virtual_ip: None,
                    online: true,
                    last_seen_unix: 0,
                },
            ]
        };

        let members = vec![
            p2p_proto::MemberConfig {
                device_id: "dev-a".to_string(),
                name: "dev-a".to_string(),
                virtual_ip: Some(" 10.3.1.1 ".to_string()),
                shared_routes: Vec::new(),
                role_hint: None,
            },
            p2p_proto::MemberConfig {
                device_id: "dev-b".to_string(),
                name: "dev-b".to_string(),
                virtual_ip: Some("10.3.1.2".to_string()),
                shared_routes: Vec::new(),
                role_hint: None,
            },
        ];

        // tun_mesh mode populates virtual_ip from config.members.
        let mut tun_devices = make_devices();
        let tun_cfg = NetworkConfig {
            mode: NetworkMode::TunMesh,
            virtual_cidr: "10.3.1.0/24".to_string(),
            members: members.clone(),
            ..NetworkConfig::default()
        };
        enrich_devices_virtual_ips(&mut tun_devices, &tun_cfg);
        assert_eq!(tun_devices[0].virtual_ip.as_deref(), Some("10.3.1.1"));
        assert_eq!(tun_devices[1].virtual_ip.as_deref(), Some("10.3.1.2"));

        // hybrid mode also populates virtual_ip from config.members.
        let mut hybrid_devices = make_devices();
        let hybrid_cfg = NetworkConfig {
            mode: NetworkMode::Hybrid,
            virtual_cidr: "10.3.1.0/24".to_string(),
            members: members.clone(),
            ..NetworkConfig::default()
        };
        enrich_devices_virtual_ips(&mut hybrid_devices, &hybrid_cfg);
        assert_eq!(hybrid_devices[0].virtual_ip.as_deref(), Some("10.3.1.1"));
        assert_eq!(hybrid_devices[1].virtual_ip.as_deref(), Some("10.3.1.2"));

        // port_forward mode clears virtual_ip to None even if previously set.
        let pf_cfg = NetworkConfig {
            mode: NetworkMode::PortForward,
            virtual_cidr: "10.3.1.0/24".to_string(),
            members,
            ..NetworkConfig::default()
        };
        enrich_devices_virtual_ips(&mut tun_devices, &pf_cfg);
        assert_eq!(tun_devices[0].virtual_ip, None);
        assert_eq!(tun_devices[1].virtual_ip, None);
    }

    #[test]
    fn wave33_trigger_update_all_request_matches_platforms_filter() {
        let req: TriggerUpdateAllRequest = serde_json::from_str(
            r#"{"force":false,"platforms":["windows-x86_64","linux-armv7"]}"#,
        )
        .expect("deserialize TriggerUpdateAllRequest");
        assert!(
            matches_update_all_filter(&req, p2p_proto::DeviceOs::Windows, "x86_64"),
            "windows-x86_64 must match platforms filter"
        );
        assert!(
            !matches_update_all_filter(&req, p2p_proto::DeviceOs::Linux, "x86_64"),
            "linux-x86_64 must NOT match windows-x86_64/linux-armv7 platforms filter"
        );
    }

    #[tokio::test]
    async fn sse_events_sets_anti_buffering_and_no_transform_headers() {
        use crate::auth::MasterToken;
        use crate::store::Store;

        let state = AppState::new(
            Store::open_in_memory().unwrap(),
            MasterToken::new("tok"),
            "http://127.0.0.1:18080".to_string(),
            PathBuf::from("web/dist"),
        );

        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, "Bearer tok".parse().unwrap());
        let resp = sse_events(State(state), headers, Query(TokenQuery::default())).await;
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get("x-accel-buffering")
                .and_then(|v| v.to_str().ok()),
            Some("no")
        );
        assert_eq!(
            resp.headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-cache, no-transform")
        );
    }

    #[tokio::test]
    async fn release_apk_and_artifact_downloads_include_cache_control_no_store() {
        use crate::auth::MasterToken;
        use crate::store::Store;

        let tmp_dir = std::env::temp_dir().join(format!(
            "p2p-controller-no-store-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();

        std::fs::write(tmp_dir.join(ANDROID_LATEST_APK_FILE), b"APK-BYTES").unwrap();
        std::fs::write(tmp_dir.join("p2p-agent-linux-x86_64"), b"AGENT-BYTES").unwrap();
        let unified_manifest = json!({
            "schema_version": 1,
            "version": "0.2.31",
            "published_at": "2027-01-01T00:00:00Z",
            "targets": {
                "linux-x86_64": {
                    "version": "0.2.31",
                    "artifacts": {
                        "agent": {
                            "filename": "p2p-agent-linux-x86_64",
                            "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
                            "size_bytes": 11,
                            "url": "/api/v1/releases/download/linux-x86_64/agent"
                        }
                    }
                }
            }
        });
        std::fs::write(
            tmp_dir.join("latest.json"),
            serde_json::to_vec(&unified_manifest).unwrap(),
        )
        .unwrap();

        let state = AppState::new(
            Store::open_in_memory().unwrap(),
            MasterToken::new("tok"),
            "http://127.0.0.1:18080".to_string(),
            PathBuf::from("web/dist"),
        )
        .with_releases_dir(tmp_dir.clone());

        let apk_resp = download_android_latest_apk(
            State(state.clone()),
            HeaderMap::new(),
            Query(AndroidApkQuery::default()),
        )
        .await;
        assert_eq!(apk_resp.status(), StatusCode::OK);
        assert_eq!(
            apk_resp
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );

        let apk_head = head_android_latest_apk(
            State(state.clone()),
            HeaderMap::new(),
            Query(AndroidApkQuery::default()),
        )
        .await;
        assert_eq!(apk_head.status(), StatusCode::OK);
        assert_eq!(
            apk_head
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );

        let art_resp = download_release_artifact(
            State(state.clone()),
            HeaderMap::new(),
            AxumPath(("linux-x86_64".to_string(), "agent".to_string())),
        )
        .await;
        assert_eq!(art_resp.status(), StatusCode::OK);
        assert_eq!(
            art_resp
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );

        let art_head = head_release_artifact(
            State(state),
            HeaderMap::new(),
            AxumPath(("linux-x86_64".to_string(), "agent".to_string())),
        )
        .await;
        assert_eq!(art_head.status(), StatusCode::OK);
        assert_eq!(
            art_head
                .headers()
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[tokio::test]
    async fn x_forwarded_proto_trusted_proxy_and_fallback_public_url() {
        use crate::auth::MasterToken;
        use crate::store::Store;

        // Trusted proxy enabled: X-Forwarded-Proto: https upgrades dynamically derived URL.
        let trusted_state = AppState::new(
            Store::open_in_memory().unwrap(),
            MasterToken::new("tok"),
            "http://127.0.0.1:18080".to_string(),
            PathBuf::from("web/dist"),
        )
        .with_dynamic_public_url(true)
        .with_trust_proxy_headers(true)
        .with_fallback_public_url(Some("https://direct.example.com:18443/".to_string()));

        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, "Bearer tok".parse().unwrap());
        headers.insert(header::HOST, "ctrl.example.com".parse().unwrap());
        headers.insert("x-forwarded-proto", "https, http".parse().unwrap());

        let resp = get_install_payload(
            State(trusted_state.clone()),
            headers.clone(),
            Query(TokenQuery::default()),
            AxumPath("android".to_string()),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(v["controller_url"], "https://ctrl.example.com");
        assert_eq!(
            v["fallback_controller_url"],
            "https://direct.example.com:18443"
        );
        assert!(v["bind_uri"]
            .as_str()
            .unwrap()
            .contains("controller=https%3A%2F%2Fctrl.example.com"));
        assert!(v["bind_uri"]
            .as_str()
            .unwrap()
            .contains("&fallback=https%3A%2F%2Fdirect.example.com%3A18443"));

        // Trusted proxy disabled: X-Forwarded-Proto is ignored; unset fallback omits field.
        let untrusted_state = AppState::new(
            Store::open_in_memory().unwrap(),
            MasterToken::new("tok"),
            "http://127.0.0.1:18080".to_string(),
            PathBuf::from("web/dist"),
        )
        .with_dynamic_public_url(true)
        .with_trust_proxy_headers(false);

        let resp = get_install_payload(
            State(untrusted_state),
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
        assert_eq!(v["controller_url"], "http://ctrl.example.com");
        assert!(v.get("fallback_controller_url").is_none());
        assert!(!v["bind_uri"].as_str().unwrap().contains("&fallback="));
    }
}
