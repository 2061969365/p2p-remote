use std::path::{Path, PathBuf};

use p2p_proto::{LinkPathKind, LinkStatus, NetworkMode};
use serde::{Deserialize, Serialize};

/// Status snapshot returned by `GET http://127.0.0.1:18800/local-api/status`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentStatusSnapshot {
    pub device_id: String,
    pub controller_connected: bool,
    pub active_mode: NetworkMode,
    pub tun_active: bool,
    #[serde(default)]
    pub links: Vec<LinkStatus>,
}

/// High-level health state displayed by the tray icon dot indicator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrayHealth {
    /// Controller connected and at least one direct P2P link is active.
    Green,
    /// Agent is reachable, but controller is disconnected/reconnecting or no active direct link yet.
    Yellow,
    /// Local agent API is unreachable or returned an error.
    Red,
}

/// Structured status summary printed by `--once` mode (suitable for CI smoke tests).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OnceReport {
    pub health: TrayHealth,
    pub tooltip: String,
    pub agent_api: String,
    pub console_url: String,
    pub moonlight_found: bool,
    pub moonlight_path: Option<String>,
    pub snapshot: Option<AgentStatusSnapshot>,
    pub error: Option<String>,
}

fn is_active_link(link: &LinkStatus) -> bool {
    matches!(
        link.state.to_ascii_lowercase().as_str(),
        "connected" | "active" | "direct" | "up" | "ok"
    )
}

/// Classifies the tray health indicator from the latest agent status snapshot.
pub fn classify_health(snapshot: Option<&AgentStatusSnapshot>) -> TrayHealth {
    let Some(s) = snapshot else {
        return TrayHealth::Red;
    };

    if s.controller_connected && s.links.iter().any(is_active_link) {
        TrayHealth::Green
    } else {
        TrayHealth::Yellow
    }
}

/// Formats a concise human-friendly tray tooltip and menu header summarizing state,
/// IPv6/IPv4/LAN badge, active peer count, and RTT.
pub fn summarize_tooltip(snapshot: Option<&AgentStatusSnapshot>) -> String {
    let Some(s) = snapshot else {
        return "P2P Remote · 后台服务未运行".to_string();
    };

    if !s.controller_connected {
        return "P2P Remote · 正在重连控制端...".to_string();
    }

    let active_links: Vec<&LinkStatus> = s.links.iter().filter(|l| is_active_link(l)).collect();
    if active_links.is_empty() {
        return "P2P Remote · 正在连接...".to_string();
    }

    let has_v6 = active_links
        .iter()
        .any(|l| l.path_kind == LinkPathKind::DirectIpv6);
    let has_v4 = active_links
        .iter()
        .any(|l| matches!(l.path_kind, LinkPathKind::DirectIpv4 | LinkPathKind::PunchIpv4));
    let has_lan = active_links
        .iter()
        .any(|l| l.path_kind == LinkPathKind::DirectLan);

    let badge = match (has_v6, has_v4) {
        (true, true) => "IPv6+IPv4",
        (true, false) => "IPv6",
        (false, true) => "IPv4",
        (false, false) => {
            if has_lan {
                "局域网"
            } else {
                "直连"
            }
        }
    };

    let peer_count = active_links.len();

    let valid_rtts: Vec<f64> = active_links
        .iter()
        .map(|l| l.rtt_ms)
        .filter(|r| r.is_finite() && *r >= 0.0)
        .collect();

    if valid_rtts.is_empty() {
        format!("P2P Remote · 已直连 {peer_count} 台 ({badge})")
    } else {
        let min_rtt = valid_rtts.iter().copied().fold(f64::INFINITY, f64::min);
        let max_rtt = valid_rtts.iter().copied().fold(0.0_f64, f64::max);
        let min_ms = min_rtt.round() as u64;
        let max_ms = max_rtt.round() as u64;
        if peer_count == 1 || min_ms == max_ms {
            format!("P2P Remote · 已直连 {peer_count} 台 ({badge} · {min_ms} ms)")
        } else {
            format!("P2P Remote · 已直连 {peer_count} 台 ({badge} · {min_ms}~{max_ms} ms)")
        }
    }
}

/// Checks standard Moonlight installation paths and returns the first executable that exists.
pub fn find_moonlight_exe() -> Option<PathBuf> {
    let mut candidates = vec![
        PathBuf::from(r"C:\Program Files\Moonlight Game Streaming\Moonlight.exe"),
        PathBuf::from(r"C:\Program Files (x86)\Moonlight Game Streaming\Moonlight.exe"),
    ];

    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
        let path = Path::new(&local_app_data)
            .join("Programs")
            .join("Moonlight Game Streaming")
            .join("Moonlight.exe");
        candidates.push(path);
    }

    find_moonlight_exe_in(&candidates)
}

fn find_moonlight_exe_in(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|p| p.is_file()).cloned()
}

#[allow(dead_code)]
fn escape_toml_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str(r"\\"),
            '"' => out.push_str(r#"\""#),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            '\t' => out.push_str(r"\t"),
            c => out.push(c),
        }
    }
    out
}

/// Minimal parsed subset of `agent.toml` used by `p2p-tray`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrayConfig {
    pub device_id: Option<String>,
    pub master_token: Option<String>,
    pub local_api_listen: Option<String>,
}

fn parse_toml_string_value(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = rest.chars();
        while let Some(ch) = chars.next() {
            match ch {
                '"' => return Some(out),
                '\\' => match chars.next()? {
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    'b' => out.push('\u{0008}'),
                    'f' => out.push('\u{000c}'),
                    'u' => {
                        let hex: String = chars.by_ref().take(4).collect();
                        if hex.len() != 4 {
                            return None;
                        }
                        let code = u32::from_str_radix(&hex, 16).ok()?;
                        out.push(char::from_u32(code)?);
                    }
                    other => out.push(other),
                },
                other => out.push(other),
            }
        }
        None
    } else if let Some(rest) = trimmed.strip_prefix('\'') {
        let end = rest.find('\'')?;
        Some(rest[..end].to_string())
    } else {
        None
    }
}

/// Parses `device_id`, `master_token`, and `local_api_listen` from `agent.toml` (stripping UTF-8 BOM if present).
/// Falls back to legacy `token` / `local_api_addr` keys only when the new keys are absent.
pub fn parse_agent_toml_config(raw: &str) -> TrayConfig {
    let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let mut device_id: Option<String> = None;
    let mut master_token: Option<String> = None;
    let mut legacy_token: Option<String> = None;
    let mut local_api_listen: Option<String> = None;
    let mut legacy_local_api: Option<String> = None;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        // Stop reading top-level keys once a TOML table header starts.
        if trimmed.starts_with('[') {
            break;
        }
        let Some((key, val)) = trimmed.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let Some(parsed) = parse_toml_string_value(val) else {
            continue;
        };
        if parsed.trim().is_empty() {
            continue;
        }
        match key {
            "device_id" => device_id = Some(parsed),
            "master_token" => master_token = Some(parsed),
            "token" => legacy_token = Some(parsed),
            "local_api_listen" => local_api_listen = Some(parsed),
            "local_api_addr" => legacy_local_api = Some(parsed),
            _ => {}
        }
    }

    TrayConfig {
        device_id,
        master_token: master_token.or(legacy_token),
        local_api_listen: local_api_listen.or(legacy_local_api),
    }
}

/// Attempts to locate and parse `agent.toml` from an explicit path or standard install locations.
pub fn load_tray_config(explicit_path: Option<&Path>) -> TrayConfig {
    let mut candidates = Vec::new();
    if let Some(p) = explicit_path {
        candidates.push(p.to_path_buf());
    } else {
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                candidates.push(dir.join("agent.toml"));
            }
        }
        #[cfg(windows)]
        {
            if let Ok(pf) = std::env::var("ProgramFiles") {
                candidates.push(Path::new(&pf).join("P2PRemote").join("agent.toml"));
            }
        }
        #[cfg(not(windows))]
        {
            candidates.push(PathBuf::from("/etc/p2p-remote/agent.toml"));
        }
    }

    for path in candidates {
        if let Ok(raw) = std::fs::read_to_string(&path) {
            tracing::debug!(config_path = %path.display(), "loaded agent config for tray");
            return parse_agent_toml_config(&raw);
        }
    }

    TrayConfig::default()
}

#[allow(dead_code)]
fn generate_tray_device_id() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::time::{SystemTime, UNIX_EPOCH};

    let mut hasher = RandomState::new().build_hasher();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    hasher.write_u128(nanos);
    hasher.write_u32(std::process::id());
    let h = hasher.finish();
    format!("node-{:012x}", h & 0xFFFF_FFFF_FFFF)
}

/// Generates an `agent.toml` configuration file for `p2p-agent`, preserving an existing
/// `device_id` when supplied or generating a stable `node-<12hex>` ID on fresh creation.
#[allow(dead_code)]
pub fn generate_agent_toml_with_device_id(
    controller_url: &str,
    token: &str,
    existing_device_id: Option<&str>,
    device_name: &str,
    enable_tun: bool,
    power_dry_run: bool,
) -> String {
    let device_id = existing_device_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(generate_tray_device_id);
    format!(
        "controller_url = \"{controller_url}\"\n\
master_token = \"{token}\"\n\
device_id = \"{device_id}\"\n\
device_name = \"{device_name}\"\n\
local_api_listen = \"127.0.0.1:18800\"\n\
tun_enabled = {enable_tun}\n\
power_dry_run = {power_dry_run}\n",
        controller_url = escape_toml_string(controller_url),
        token = escape_toml_string(token),
        device_id = escape_toml_string(&device_id),
        device_name = escape_toml_string(device_name),
    )
}

/// Generates an `agent.toml` configuration file for `p2p-agent` with a generated `device_id`.
#[allow(dead_code)]
pub fn generate_agent_toml(
    controller_url: &str,
    token: &str,
    device_name: &str,
    enable_tun: bool,
    power_dry_run: bool,
) -> String {
    generate_agent_toml_with_device_id(
        controller_url,
        token,
        None,
        device_name,
        enable_tun,
        power_dry_run,
    )
}

/// Fetches the current status snapshot from the local `p2p-agent` HTTP API.
pub async fn fetch_status(
    client: &reqwest::Client,
    agent_api: &str,
    master_token: Option<&str>,
) -> Result<AgentStatusSnapshot, String> {
    let url = format!("{}/local-api/status", agent_api.trim_end_matches('/'));
    let mut req = client.get(&url);
    if let Some(token) = master_token.map(str::trim).filter(|t| !t.is_empty()) {
        req = req.bearer_auth(token);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("request to {url} failed: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("agent API returned HTTP {}", resp.status()));
    }

    resp.json::<AgentStatusSnapshot>()
        .await
        .map_err(|e| format!("failed to parse status JSON: {e}"))
}

/// Triggers an immediate reconnect on the local `p2p-agent` HTTP API.
#[cfg_attr(not(windows), allow(dead_code))]
pub async fn trigger_reconnect(
    client: &reqwest::Client,
    agent_api: &str,
    master_token: Option<&str>,
) -> Result<(), String> {
    let url = format!("{}/local-api/reconnect", agent_api.trim_end_matches('/'));
    let mut req = client.post(&url);
    if let Some(token) = master_token.map(str::trim).filter(|t| !t.is_empty()) {
        req = req.bearer_auth(token);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("reconnect request to {url} failed: {e}"))?;

    if !resp.status().is_success() {
        return Err(format!("reconnect API returned HTTP {}", resp.status()));
    }

    Ok(())
}

/// Builds a `OnceReport` for CLI `--once` output.
pub async fn collect_once_report(
    client: &reqwest::Client,
    agent_api: &str,
    console_url: &str,
    master_token: Option<&str>,
) -> OnceReport {
    let moonlight = find_moonlight_exe();
    match fetch_status(client, agent_api, master_token).await {
        Ok(snapshot) => {
            let health = classify_health(Some(&snapshot));
            let tooltip = summarize_tooltip(Some(&snapshot));
            OnceReport {
                health,
                tooltip,
                agent_api: agent_api.to_string(),
                console_url: console_url.to_string(),
                moonlight_found: moonlight.is_some(),
                moonlight_path: moonlight.map(|p| p.display().to_string()),
                snapshot: Some(snapshot),
                error: None,
            }
        }
        Err(err) => OnceReport {
            health: classify_health(None),
            tooltip: summarize_tooltip(None),
            agent_api: agent_api.to_string(),
            console_url: console_url.to_string(),
            moonlight_found: moonlight.is_some(),
            moonlight_path: moonlight.map(|p| p.display().to_string()),
            snapshot: None,
            error: Some(err),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_link(path_kind: LinkPathKind, state: &str, rtt_ms: f64) -> LinkStatus {
        LinkStatus {
            from_device_id: "dev-a".to_string(),
            to_device_id: "dev-b".to_string(),
            state: state.to_string(),
            path_kind,
            peer_endpoint: "[2001:db8::1]:51820".to_string(),
            rtt_ms,
            loss_pct: 0.0,
            tx_bytes: 1024,
            rx_bytes: 2048,
            retransmits: 0,
            udp_fec_sent: 4,
            udp_fec_recovered: 0,
            updated_at_unix: 1_700_000_000,
            phase_detail: String::new(),
            attempt_count: 0,
        }
    }

    #[test]
    fn classify_health_states() {
        assert_eq!(classify_health(None), TrayHealth::Red);

        let disconnected = AgentStatusSnapshot {
            device_id: "dev-a".to_string(),
            controller_connected: false,
            active_mode: NetworkMode::PortForward,
            tun_active: false,
            links: vec![sample_link(LinkPathKind::DirectIpv6, "connected", 10.0)],
        };
        assert_eq!(classify_health(Some(&disconnected)), TrayHealth::Yellow);

        let no_active_links = AgentStatusSnapshot {
            device_id: "dev-a".to_string(),
            controller_connected: true,
            active_mode: NetworkMode::PortForward,
            tun_active: false,
            links: vec![sample_link(LinkPathKind::DirectIpv4, "connecting", 12.0)],
        };
        assert_eq!(classify_health(Some(&no_active_links)), TrayHealth::Yellow);

        let healthy = AgentStatusSnapshot {
            device_id: "dev-a".to_string(),
            controller_connected: true,
            active_mode: NetworkMode::Hybrid,
            tun_active: true,
            links: vec![sample_link(LinkPathKind::DirectIpv6, "connected", 8.5)],
        };
        assert_eq!(classify_health(Some(&healthy)), TrayHealth::Green);
    }

    #[test]
    fn summarize_tooltip_formats_badges_and_rtt() {
        assert_eq!(summarize_tooltip(None), "P2P Remote · 后台服务未运行");

        let offline = AgentStatusSnapshot {
            device_id: "dev-a".to_string(),
            controller_connected: false,
            active_mode: NetworkMode::PortForward,
            tun_active: false,
            links: vec![],
        };
        assert_eq!(
            summarize_tooltip(Some(&offline)),
            "P2P Remote · 正在重连控制端..."
        );

        let connecting = AgentStatusSnapshot {
            device_id: "dev-a".to_string(),
            controller_connected: true,
            active_mode: NetworkMode::PortForward,
            tun_active: false,
            links: vec![],
        };
        assert_eq!(
            summarize_tooltip(Some(&connecting)),
            "P2P Remote · 正在连接..."
        );

        let v6_only = AgentStatusSnapshot {
            device_id: "dev-a".to_string(),
            controller_connected: true,
            active_mode: NetworkMode::PortForward,
            tun_active: false,
            links: vec![sample_link(LinkPathKind::DirectIpv6, "connected", 7.2)],
        };
        assert_eq!(
            summarize_tooltip(Some(&v6_only)),
            "P2P Remote · 已直连 1 台 (IPv6 · 7 ms)"
        );

        let dual = AgentStatusSnapshot {
            device_id: "dev-a".to_string(),
            controller_connected: true,
            active_mode: NetworkMode::Hybrid,
            tun_active: true,
            links: vec![
                sample_link(LinkPathKind::DirectIpv6, "connected", 6.0),
                sample_link(LinkPathKind::DirectIpv4, "active", 14.0),
            ],
        };
        assert_eq!(
            summarize_tooltip(Some(&dual)),
            "P2P Remote · 已直连 2 台 (IPv6+IPv4 · 6~14 ms)"
        );
    }

    #[test]
    fn generate_agent_toml_defaults_and_escaping() {
        let toml_text = generate_agent_toml(
            "https://controller.example.com",
            "tok_test_value",
            "desk\"pc\\1",
            false,
            true,
        );
        assert!(toml_text.contains(r#"controller_url = "https://controller.example.com""#));
        assert!(toml_text.contains(r#"master_token = "tok_test_value""#));
        assert!(toml_text.contains(r#"device_id = "node-"#));
        assert!(toml_text.contains(r#"device_name = "desk\"pc\\1""#));
        assert!(toml_text.contains("tun_enabled = false"));
        assert!(toml_text.contains("power_dry_run = true"));
        assert!(toml_text.contains(r#"local_api_listen = "127.0.0.1:18800""#));

        let preserved = generate_agent_toml_with_device_id(
            "https://controller.example.com",
            "tok_test_value",
            Some("node-fixed001122"),
            "desk-pc",
            true,
            false,
        );
        assert!(preserved.contains(r#"device_id = "node-fixed001122""#));
        let parsed = parse_agent_toml_config(&preserved);
        assert_eq!(parsed.device_id.as_deref(), Some("node-fixed001122"));
    }

    #[test]
    fn parse_agent_toml_prefers_new_keys_and_falls_back_to_legacy() {
        let new_cfg = "\u{feff}# comment\n\
controller_url = \"https://example.com\"\n\
token = \"old_tok\"\n\
master_token = \"new\\\"tok\\\\val\"\n\
local_api_addr = \"127.0.0.1:19999\"\n\
local_api_listen = \"127.0.0.1:18801\"\n\
[nested]\n\
master_token = \"ignored\"\n";
        let parsed = parse_agent_toml_config(new_cfg);
        assert_eq!(parsed.master_token.as_deref(), Some("new\"tok\\val"));
        assert_eq!(parsed.local_api_listen.as_deref(), Some("127.0.0.1:18801"));

        let legacy_cfg = "token = 'legacy_tok'\nlocal_api_addr = \"127.0.0.1:18802\"\n";
        let parsed_legacy = parse_agent_toml_config(legacy_cfg);
        assert_eq!(parsed_legacy.master_token.as_deref(), Some("legacy_tok"));
        assert_eq!(
            parsed_legacy.local_api_listen.as_deref(),
            Some("127.0.0.1:18802")
        );
    }

    #[test]
    fn deserializes_agent_status_json() {
        let raw = r#"{
            "device_id": "win-desk-01",
            "controller_connected": true,
            "active_mode": "port_forward",
            "tun_active": false,
            "links": [
                {
                    "from_device_id": "win-desk-01",
                    "to_device_id": "linux-nas-01",
                    "state": "connected",
                    "path_kind": "direct_ipv4",
                    "peer_endpoint": "198.51.100.10:51820",
                    "rtt_ms": 11.4,
                    "loss_pct": 0.1,
                    "tx_bytes": 1000,
                    "rx_bytes": 2000,
                    "retransmits": 1,
                    "udp_fec_sent": 16,
                    "udp_fec_recovered": 2,
                    "updated_at_unix": 1700000001
                }
            ]
        }"#;

        let parsed: AgentStatusSnapshot =
            serde_json::from_str(raw).expect("valid AgentStatusSnapshot JSON");
        assert_eq!(parsed.device_id, "win-desk-01");
        assert!(parsed.controller_connected);
        assert_eq!(parsed.active_mode, NetworkMode::PortForward);
        assert!(!parsed.tun_active);
        assert_eq!(parsed.links.len(), 1);
        assert_eq!(parsed.links[0].path_kind, LinkPathKind::DirectIpv4);
        assert_eq!(classify_health(Some(&parsed)), TrayHealth::Green);
    }

    #[test]
    fn find_moonlight_exe_in_returns_first_existing_file() {
        let dir = std::env::temp_dir().join("p2p_tray_moonlight_test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let missing = dir.join("Missing.exe");
        let present = dir.join("Moonlight.exe");
        std::fs::write(&present, b"stub").expect("write stub file");

        let found = find_moonlight_exe_in(&[missing, present.clone()]);
        assert_eq!(found, Some(present));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
