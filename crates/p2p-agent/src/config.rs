//! Configuration loading for `p2p-agent` (TOML file + CLI flags + env vars).

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine;
use p2p_proto::{DeviceCapabilities, DeviceInfo, DeviceOs};
use p2p_rpc::{FsPolicy, PowerPolicy};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

fn default_true() -> bool {
    true
}

/// Full runtime configuration for a `p2p-agent` instance.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentConfig {
    pub controller_url: String,
    /// Optional ordered standby controller URLs for active-standby failover
    /// (e.g., direct VPS fallback behind a Cloudflare primary URL).
    #[serde(default)]
    pub fallback_controller_urls: Vec<String>,
    pub master_token: String,
    /// Explicit device ID. Defaults to `""` during TOML deserialization so callers
    /// can detect omission and reuse/persist `<config_dir>/device_id`; `AgentConfig::default()`
    /// still populates a valid generated `node-<12hex>` ID for tests and direct mode.
    #[serde(default)]
    pub device_id: String,
    pub device_name: String,
    /// `auto` | `host` | `guest`
    pub role: String,
    pub local_api_listen: String,
    pub power_dry_run: bool,
    pub fs_enabled: bool,
    pub fs_read_only: bool,
    pub fs_allowed_roots: Vec<PathBuf>,
    pub power_enabled: bool,
    pub tun_enabled: bool,
    /// Optional base64-encoded 32-byte shared mesh PSK.
    /// When omitted, a deterministic PSK is derived from `master_token` so
    /// same-owner self-hosted nodes form a zero-config encrypted mesh.
    /// Never log this value.
    pub psk_base64: Option<String>,
    /// Disable global IPv6 candidate discovery and IPv6 offer/answer selection.
    /// Useful for deterministic IPv4-fallback testing and IPv4-only environments.
    #[serde(default)]
    pub disable_ipv6_discovery: bool,
    /// Optional OS label override reported in `DeviceInfo::os` (e.g. `DeviceOs::Android`
    /// when embedded via `p2p-ffi` where compile-time `cfg!(target_os)` may differ).
    #[serde(default)]
    pub os_override: Option<DeviceOs>,
    /// Whether remote OTA self-update commands from `p2p-controller` are enabled.
    #[serde(default = "default_true")]
    pub self_update_enabled: bool,
    pub heartbeat_interval_secs: u64,
    pub link_report_interval_secs: u64,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            controller_url: "http://127.0.0.1:18080".to_string(),
            fallback_controller_urls: Vec::new(),
            master_token: String::new(),
            device_id: generate_device_id(),
            device_name: default_hostname(),
            role: "auto".to_string(),
            local_api_listen: "127.0.0.1:18800".to_string(),
            power_dry_run: false,
            fs_enabled: true,
            fs_read_only: false,
            fs_allowed_roots: Vec::new(),
            power_enabled: true,
            tun_enabled: true,
            psk_base64: None,
            disable_ipv6_discovery: false,
            os_override: None,
            self_update_enabled: true,
            heartbeat_interval_secs: 15,
            link_report_interval_secs: 2,
        }
    }
}

impl AgentConfig {
    /// Load configuration from a TOML file on disk.
    pub fn from_toml_file(path: &Path) -> Result<Self, String> {
        let raw = std::fs::read_to_string(path)
            .map_err(|e| format!("failed to read config '{}': {e}", path.display()))?;
        toml::from_str(&raw)
            .map_err(|e| format!("failed to parse TOML config '{}': {e}", path.display()))
    }

    /// Derive the 32-byte pre-shared key used for X25519/ChaCha20-Poly1305 tunnel auth.
    ///
    /// Uses `psk_base64` verbatim when provided; otherwise computes
    /// `SHA-256("p2p-remote-mesh-psk-v1:" || master_token)`.
    pub fn derive_psk_bytes(&self) -> Result<[u8; 32], String> {
        if let Some(ref b64) = self.psk_base64 {
            let trimmed = b64.trim();
            if !trimmed.is_empty() {
                let bytes = BASE64
                    .decode(trimmed)
                    .map_err(|e| format!("invalid base64 in psk_base64: {e}"))?;
                if bytes.len() != 32 {
                    return Err(format!(
                        "psk_base64 must decode to exactly 32 bytes, got {}",
                        bytes.len()
                    ));
                }
                let mut out = [0u8; 32];
                out.copy_from_slice(&bytes);
                return Ok(out);
            }
        }
        let mut hasher = Sha256::new();
        hasher.update(b"p2p-remote-mesh-psk-v1:");
        hasher.update(self.master_token.as_bytes());
        let digest = hasher.finalize();
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest);
        Ok(out)
    }

    /// Short non-secret hint identifying the active PSK during signaling.
    pub fn psk_hint(&self) -> String {
        let Ok(psk) = self.derive_psk_bytes() else {
            return "invalid".to_string();
        };
        let mut hasher = Sha256::new();
        hasher.update(b"p2p-remote-psk-hint:");
        hasher.update(psk);
        hex::encode(&hasher.finalize()[..4])
    }

    /// Build the `FsPolicy` enforced on incoming RPC streams.
    pub fn fs_policy(&self) -> FsPolicy {
        FsPolicy {
            enabled: self.fs_enabled,
            allowed_roots: self.fs_allowed_roots.clone(),
            read_only: self.fs_read_only,
        }
    }

    /// Build the `PowerPolicy` enforced on incoming RPC streams.
    pub fn power_policy(&self) -> PowerPolicy {
        PowerPolicy {
            enabled: self.power_enabled,
            dry_run: self.power_dry_run,
            min_delay_secs: 0,
            max_delay_secs: 3600,
        }
    }

    /// Build the `DeviceInfo` snapshot advertised to `p2p-controller`.
    pub fn build_device_info(
        &self,
        ipv4_candidates: Vec<String>,
        ipv6_candidates: Vec<String>,
        virtual_ip: Option<String>,
    ) -> DeviceInfo {
        self.build_device_info_with_nat(
            ipv4_candidates,
            ipv6_candidates,
            "unknown".to_string(),
            1,
            virtual_ip,
        )
    }

    /// Build the `DeviceInfo` snapshot with explicit NAT classification metadata.
    pub fn build_device_info_with_nat(
        &self,
        ipv4_candidates: Vec<String>,
        ipv6_candidates: Vec<String>,
        nat_type: String,
        port_step: i32,
        virtual_ip: Option<String>,
    ) -> DeviceInfo {
        DeviceInfo {
            device_id: self.device_id.clone(),
            name: self.device_name.clone(),
            os: self.os_override.unwrap_or_else(current_device_os),
            arch: std::env::consts::ARCH.to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            online: true,
            nat_type,
            port_step,
            ipv4_candidates,
            ipv6_candidates,
            virtual_ip,
            last_seen_unix: now_unix(),
            capabilities: DeviceCapabilities {
                file_manager: self.fs_enabled,
                power_control: self.power_enabled,
                tun_supported: cfg!(any(target_os = "linux", windows, target_os = "android")),
                ota_update: self.self_update_enabled,
                thumbnails: true,
                binary_rpc: true,
            },
        }
    }

    /// Return the deduplicated, ordered list of candidate controller URLs:
    /// `[controller_url, ...fallback_controller_urls]`.
    pub fn controller_urls(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for raw in std::iter::once(&self.controller_url).chain(self.fallback_controller_urls.iter())
        {
            let trimmed = raw.trim().trim_end_matches('/');
            if trimmed.is_empty() {
                continue;
            }
            if !out.iter().any(|existing| existing == trimmed) {
                out.push(trimmed.to_string());
            }
        }
        out
    }

    /// Convert a controller HTTP/HTTPS/WS base URL to the WebSocket agent endpoint.
    pub fn controller_ws_url_for(&self, base_url: &str) -> String {
        let base = base_url.trim().trim_end_matches('/');
        let ws_base = if let Some(rest) = base.strip_prefix("https://") {
            format!("wss://{rest}")
        } else if let Some(rest) = base.strip_prefix("http://") {
            format!("ws://{rest}")
        } else if base.starts_with("ws://") || base.starts_with("wss://") {
            base.to_string()
        } else {
            format!("ws://{base}")
        };
        format!("{ws_base}/ws/agent?token={}", self.master_token)
    }

    /// Convert `controller_url` (`http://` or `https://`) to the WebSocket agent endpoint.
    pub fn controller_ws_url(&self) -> String {
        self.controller_ws_url_for(&self.controller_url)
    }
}

/// Detect the current operating system as a `DeviceOs`.
pub fn current_device_os() -> DeviceOs {
    if cfg!(target_os = "windows") {
        DeviceOs::Windows
    } else if cfg!(target_os = "macos") {
        DeviceOs::MacOS
    } else if cfg!(target_os = "android") {
        DeviceOs::Android
    } else {
        DeviceOs::Linux
    }
}

/// Best-effort system hostname for default `device_name`.
pub fn default_hostname() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "p2p-node".to_string())
}

/// Generate a stable-looking random device ID (`node-<12 hex chars>`).
pub fn generate_device_id() -> String {
    let mut bytes = [0u8; 6];
    rand::thread_rng().fill_bytes(&mut bytes);
    format!("node-{}", hex::encode(bytes))
}

fn companion_device_id_path(config_path: &Path) -> PathBuf {
    if config_path.is_dir() {
        return config_path.join("device_id");
    }
    match config_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join("device_id"),
        _ => PathBuf::from("device_id"),
    }
}

fn persist_device_id_atomic(path: &Path, device_id: &str) {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let tmp_name = format!(
        ".device_id.tmp.{}.{}",
        std::process::id(),
        now_unix()
    );
    let tmp_path = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    };
    let payload = format!("{device_id}\n");
    if std::fs::write(&tmp_path, &payload).is_ok() {
        if std::fs::rename(&tmp_path, path).is_ok() {
            return;
        }
        let _ = std::fs::remove_file(&tmp_path);
    }
    if let Err(err) = std::fs::write(path, payload) {
        tracing::warn!(
            path = %path.display(),
            error = %err,
            "Failed to persist generated device_id companion file"
        );
    }
}

/// Resolve a stable `device_id`, keeping any explicitly configured value or
/// loading/atomically persisting a companion `<config_dir>/device_id` file so
/// OTA updates, crash restarts, and reboots preserve the exact device identity.
pub fn load_or_persist_device_id(config_path: Option<&Path>, configured_id: &str) -> String {
    let trimmed = configured_id.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }

    if let Some(cfg_path) = config_path {
        let id_path = companion_device_id_path(cfg_path);
        if let Ok(raw) = std::fs::read_to_string(&id_path) {
            if let Some(existing) = raw
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty() && !line.bytes().any(|b| b.is_ascii_control()))
            {
                return existing.to_string();
            }
        }
        let generated = generate_device_id();
        persist_device_id_atomic(&id_path, &generated);
        return generated;
    }

    generate_device_id()
}

/// Current Unix timestamp in seconds.
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_override_and_disable_ipv6_defaults() {
        let cfg: AgentConfig = toml::from_str("").expect("default from empty toml");
        assert!(!cfg.disable_ipv6_discovery);
        assert_eq!(cfg.os_override, None);

        let default_info =
            cfg.build_device_info_with_nat(Vec::new(), Vec::new(), "cone".to_string(), 1, None);
        assert_eq!(default_info.os, current_device_os());

        let mut overridden = cfg;
        overridden.os_override = Some(DeviceOs::Android);
        overridden.disable_ipv6_discovery = true;
        let info = overridden.build_device_info_with_nat(
            Vec::new(),
            Vec::new(),
            "cone".to_string(),
            1,
            None,
        );
        assert_eq!(info.os, DeviceOs::Android);
    }

    #[test]
    fn device_id_omitted_in_toml_is_empty_while_default_is_non_empty() {
        let default_cfg = AgentConfig::default();
        assert!(default_cfg.device_id.starts_with("node-"));
        assert_eq!(default_cfg.device_id.len(), 17);

        let parsed_empty: AgentConfig = toml::from_str("").expect("empty toml");
        assert!(
            parsed_empty.device_id.is_empty(),
            "omitted device_id in TOML must deserialize empty so caller can persist stable ID"
        );

        let parsed_explicit: AgentConfig =
            toml::from_str(r#"device_id = "node-fixed123456""#).expect("explicit toml");
        assert_eq!(parsed_explicit.device_id, "node-fixed123456");
    }

    #[test]
    fn load_or_persist_device_id_preserves_explicit_and_persists_companion() {
        let dir = std::env::temp_dir().join(format!(
            "p2p-agent-devid-test-{}-{}",
            std::process::id(),
            now_unix()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let cfg_path = dir.join("agent.toml");
        let companion = dir.join("device_id");

        // Explicit configured ID is returned verbatim and does not create companion file.
        let explicit = load_or_persist_device_id(Some(&cfg_path), "  my-node-01  ");
        assert_eq!(explicit, "my-node-01");
        assert!(!companion.exists());

        // Omitted ID generates, atomically persists, and stays identical across restarts.
        let first = load_or_persist_device_id(Some(&cfg_path), "");
        assert!(first.starts_with("node-"));
        assert_eq!(first.len(), 17);
        assert!(companion.is_file());

        let second = load_or_persist_device_id(Some(&cfg_path), "");
        assert_eq!(second, first);

        // Pre-existing companion file is reused directly.
        std::fs::write(&companion, "node-abcdef012345\n").expect("write companion");
        let reused = load_or_persist_device_id(Some(&cfg_path), "");
        assert_eq!(reused, "node-abcdef012345");

        // Without config path and without explicit ID, returns a fresh valid ID.
        let ephemeral = load_or_persist_device_id(None, "");
        assert!(ephemeral.starts_with("node-"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn controller_urls_deduplicates_preserving_order() {
        let cfg = AgentConfig {
            controller_url: "https://panel.example.com/".to_string(),
            fallback_controller_urls: vec![
                "https://panel.example.com".to_string(),
                "  https://direct.example.com:18080/ ".to_string(),
                "".to_string(),
                "https://direct.example.com:18080".to_string(),
            ],
            master_token: "tok".to_string(),
            ..AgentConfig::default()
        };
        assert_eq!(
            cfg.controller_urls(),
            vec![
                "https://panel.example.com".to_string(),
                "https://direct.example.com:18080".to_string(),
            ]
        );
        assert_eq!(
            cfg.controller_ws_url_for("https://direct.example.com:18080/"),
            "wss://direct.example.com:18080/ws/agent?token=tok"
        );
    }
}
