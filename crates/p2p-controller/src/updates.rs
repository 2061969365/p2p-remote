use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::path::Path;

use p2p_proto::{DeviceOs, ReleaseArtifact, UpdateStage};
use serde::{Deserialize, Serialize};

pub const LATEST_MANIFEST_FILE: &str = "latest.json";
pub const UPDATE_ACK_TIMEOUT_SECS: u64 = 15;
pub const UPDATE_RESTART_TIMEOUT_SECS: u64 = 150;
pub const UPDATE_DOWNLOAD_TIMEOUT_SECS: u64 = 300;
pub const MAX_UPDATE_HISTORY: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactEntry {
    pub filename: String,
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetRelease {
    pub version: String,
    #[serde(default)]
    pub version_code: Option<u32>,
    #[serde(default)]
    pub min_supported_version: Option<String>,
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub changelog: Option<String>,
    #[serde(default)]
    pub artifacts: BTreeMap<String, ArtifactEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnifiedReleaseManifest {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub generated_at: Option<String>,
    #[serde(default)]
    pub github_release_url: Option<String>,
    #[serde(default)]
    pub targets: BTreeMap<String, TargetRelease>,
}

fn default_schema_version() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateJob {
    pub job_id: String,
    pub device_id: String,
    pub target: String,
    pub from_version: String,
    pub target_version: String,
    pub stage: UpdateStage,
    #[serde(default)]
    pub progress_pct: Option<u8>,
    #[serde(default)]
    pub downloaded_bytes: Option<u64>,
    #[serde(default)]
    pub total_bytes: Option<u64>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    pub force: bool,
    pub created_at_unix: u64,
    pub updated_at_unix: u64,
}

impl UpdateJob {
    pub fn is_terminal(&self) -> bool {
        matches!(self.stage, UpdateStage::Completed | UpdateStage::Failed)
    }

    pub fn is_restarting(&self) -> bool {
        matches!(self.stage, UpdateStage::Installing | UpdateStage::Restarting)
    }
}

pub fn normalize_version(v: &str) -> &str {
    let trimmed = v.trim();
    trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed)
}

/// Strict semver comparison (`X.Y.Z` with optional leading `v` and optional `-prerelease`).
pub fn compare_semver(a: &str, b: &str) -> Option<Ordering> {
    let (a_core, a_pre) = parse_semver(a)?;
    let (b_core, b_pre) = parse_semver(b)?;
    match a_core.cmp(&b_core) {
        Ordering::Equal => match (a_pre, b_pre) {
            (None, None) => Some(Ordering::Equal),
            (Some(_), None) => Some(Ordering::Less),
            (None, Some(_)) => Some(Ordering::Greater),
            (Some(ap), Some(bp)) => Some(ap.cmp(bp)),
        },
        other => Some(other),
    }
}

fn parse_semver(raw: &str) -> Option<((u64, u64, u64), Option<&str>)> {
    let s = normalize_version(raw);
    if s.is_empty() {
        return None;
    }
    let s = s.split('+').next().unwrap_or(s);
    let (core, pre) = match s.split_once('-') {
        Some((c, p)) if !p.is_empty() => (c, Some(p)),
        Some(_) => return None,
        None => (s, None),
    };
    let mut parts = core.split('.');
    let major: u64 = parts.next()?.parse().ok()?;
    let minor: u64 = parts.next()?.parse().ok()?;
    let patch: u64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(((major, minor, patch), pre))
}

pub fn is_valid_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn is_safe_artifact_filename(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && !name.starts_with('.')
        && name.len() <= 160
}

pub fn canonical_target_key(os: DeviceOs, arch: &str) -> Option<&'static str> {
    let a = arch.trim().to_ascii_lowercase();
    match os {
        DeviceOs::Windows => match a.as_str() {
            "x86_64" | "amd64" | "x64" | "" => Some("windows-x86_64"),
            _ => None,
        },
        DeviceOs::Linux => match a.as_str() {
            "x86_64" | "amd64" | "x64" => Some("linux-x86_64"),
            "aarch64" | "arm64" => Some("linux-aarch64"),
            "arm" | "armv7" | "armv7l" | "armv7hf" | "armeabi-v7a" => Some("linux-armv7"),
            _ => None,
        },
        DeviceOs::Android => Some("android"),
        DeviceOs::MacOS => None,
    }
}

pub fn android_abi_for_arch(arch: &str) -> &'static str {
    match arch.trim().to_ascii_lowercase().as_str() {
        "aarch64" | "arm64" | "arm64-v8a" => "arm64-v8a",
        "arm" | "armv7" | "armv7l" | "armeabi-v7a" => "armeabi-v7a",
        "x86_64" | "amd64" => "x86_64",
        _ => "universal",
    }
}

pub fn load_unified_manifest(releases_dir: &Path) -> Result<UnifiedReleaseManifest, String> {
    let path = releases_dir.join(LATEST_MANIFEST_FILE);
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
    let mut manifest: UnifiedReleaseManifest = serde_json::from_str(&raw)
        .map_err(|e| format!("invalid {}: {e}", path.display()))?;

    for (target_key, target) in &mut manifest.targets {
        if normalize_version(&target.version).is_empty() {
            return Err(format!("target '{target_key}' has empty version"));
        }
        for (comp_key, art) in &mut target.artifacts {
            if !is_safe_artifact_filename(&art.filename) {
                return Err(format!(
                    "target '{target_key}/{comp_key}' has unsafe filename '{}'",
                    art.filename
                ));
            }
            art.sha256 = art.sha256.trim().to_ascii_lowercase();
            if !is_valid_sha256(&art.sha256) {
                return Err(format!(
                    "target '{target_key}/{comp_key}' has invalid sha256"
                ));
            }
        }
    }
    Ok(manifest)
}

pub fn manifest_to_release_artifacts(manifest: &UnifiedReleaseManifest) -> Vec<ReleaseArtifact> {
    let mut out = Vec::new();
    for (target_key, target) in &manifest.targets {
        let (platform, default_arch) = match target_key.split_once('-') {
            Some((p, a)) => (p.to_string(), a.to_string()),
            None => (target_key.clone(), "universal".to_string()),
        };
        for (comp_key, art) in &target.artifacts {
            let arch = if target_key == "android" {
                comp_key.clone()
            } else if comp_key == "agent" {
                default_arch.clone()
            } else {
                format!("{default_arch} ({comp_key})")
            };
            out.push(ReleaseArtifact {
                platform: platform.clone(),
                arch,
                version: target.version.clone(),
                filename: art.filename.clone(),
                size_bytes: art.size_bytes,
                sha256: art.sha256.clone(),
                download_url: art.url.clone(),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_compare_handles_v_prefix_and_prerelease() {
        assert_eq!(compare_semver("0.2.19", "0.2.20"), Some(Ordering::Less));
        assert_eq!(compare_semver("v0.2.20", "0.2.20"), Some(Ordering::Equal));
        assert_eq!(compare_semver("0.2.21", "0.2.20"), Some(Ordering::Greater));
        assert_eq!(
            compare_semver("0.2.20-rc1", "0.2.20"),
            Some(Ordering::Less)
        );
        assert_eq!(compare_semver("invalid", "0.2.20"), None);
    }

    #[test]
    fn canonical_target_key_maps_aliases() {
        assert_eq!(
            canonical_target_key(DeviceOs::Windows, "x86_64"),
            Some("windows-x86_64")
        );
        assert_eq!(
            canonical_target_key(DeviceOs::Linux, "amd64"),
            Some("linux-x86_64")
        );
        assert_eq!(
            canonical_target_key(DeviceOs::Linux, "arm64"),
            Some("linux-aarch64")
        );
        assert_eq!(
            canonical_target_key(DeviceOs::Linux, "armv7l"),
            Some("linux-armv7")
        );
        assert_eq!(
            canonical_target_key(DeviceOs::Linux, "arm"),
            Some("linux-armv7")
        );
        assert_eq!(
            canonical_target_key(DeviceOs::Android, "aarch64"),
            Some("android")
        );
    }

    #[test]
    fn load_manifest_validates_sha256_and_filenames() {
        let dir = std::env::temp_dir().join(format!(
            "p2p-manifest-test-{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let good = serde_json::json!({
            "schema_version": 1,
            "targets": {
                "windows-x86_64": {
                    "version": "0.2.20",
                    "artifacts": {
                        "agent": {
                            "filename": "p2p-agent-windows-x86_64.exe",
                            "url": "/api/v1/releases/download/windows-x86_64/agent",
                            "sha256": "A".repeat(64),
                            "size_bytes": 1234
                        }
                    }
                }
            }
        });
        std::fs::write(dir.join(LATEST_MANIFEST_FILE), good.to_string()).unwrap();
        let parsed = load_unified_manifest(&dir).expect("valid manifest");
        assert_eq!(
            parsed.targets["windows-x86_64"].artifacts["agent"].sha256,
            "a".repeat(64)
        );
        assert_eq!(manifest_to_release_artifacts(&parsed).len(), 1);

        let bad_path = serde_json::json!({
            "schema_version": 1,
            "targets": {
                "linux-x86_64": {
                    "version": "0.2.20",
                    "artifacts": {
                        "agent": {
                            "filename": "../etc/passwd",
                            "url": "/api/v1/releases/download/linux-x86_64/agent",
                            "sha256": "a".repeat(64),
                            "size_bytes": 1234
                        }
                    }
                }
            }
        });
        std::fs::write(dir.join(LATEST_MANIFEST_FILE), bad_path.to_string()).unwrap();
        assert!(load_unified_manifest(&dir).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
