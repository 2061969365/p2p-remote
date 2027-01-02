//! Cross-platform atomic self-updater for `p2p-agent` (Windows & Linux, zero-RAM streaming).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use p2p_proto::{AgentToController, UpdateStage};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, Notify};
use tracing::{info, warn};

use crate::session_manager::SessionManager;

static UPDATE_IN_PROGRESS: AtomicBool = AtomicBool::new(false);
static UPDATE_SHUTDOWN_NOTIFY: OnceLock<Arc<Notify>> = OnceLock::new();

pub fn update_shutdown_notify() -> Arc<Notify> {
    Arc::clone(UPDATE_SHUTDOWN_NOTIFY.get_or_init(|| Arc::new(Notify::new())))
}

pub fn request_update_shutdown() {
    update_shutdown_notify().notify_waiters();
}

struct SingleFlightGuard;

impl SingleFlightGuard {
    fn acquire() -> Option<Self> {
        UPDATE_IN_PROGRESS
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .ok()
            .map(|_| Self)
    }
}

impl Drop for SingleFlightGuard {
    fn drop(&mut self) {
        UPDATE_IN_PROGRESS.store(false, Ordering::SeqCst);
    }
}

pub fn normalize_version(v: &str) -> &str {
    let trimmed = v.trim();
    trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed)
}

/// Best-effort cleanup of `.old` / `.update.tmp.*` files left behind after a self-update.
pub fn cleanup_old_binaries() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let old_path = append_ext(&exe, "old");
    if old_path.exists() {
        let _ = std::fs::remove_file(&old_path);
    }
    if let Some(dir) = exe.parent() {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if name_str.contains(".update.tmp.") {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
    }
}

fn append_ext(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(".");
    os.push(suffix);
    PathBuf::from(os)
}

fn resolve_download_url(controller_url: &str, raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_string()
    } else if trimmed.starts_with('/') {
        format!("{}{}", controller_url.trim_end_matches('/'), trimmed)
    } else {
        format!("{}/{}", controller_url.trim_end_matches('/'), trimmed)
    }
}

#[allow(clippy::too_many_arguments)]
async fn send_progress(
    ctrl_tx: &mpsc::Sender<AgentToController>,
    job_id: &str,
    stage: UpdateStage,
    progress_pct: Option<u8>,
    downloaded_bytes: Option<u64>,
    total_bytes: Option<u64>,
    target_version: &str,
    message: Option<String>,
    error: Option<String>,
) {
    let _ = ctrl_tx
        .send(AgentToController::UpdateProgress {
            job_id: job_id.to_string(),
            stage,
            progress_pct,
            downloaded_bytes,
            total_bytes,
            current_version: Some(env!("CARGO_PKG_VERSION").to_string()),
            target_version: Some(target_version.to_string()),
            message,
            error,
        })
        .await;
}

/// Stream-download `url` to `dest_path` while computing SHA-256 incrementally (low-RAM safe).
pub async fn stream_download_and_hash(
    client: &reqwest::Client,
    url: &str,
    dest_path: &Path,
    expected_total: u64,
    mut on_progress: impl FnMut(u64, u64, u8),
) -> Result<(u64, String), String> {
    let mut resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("download request failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("download returned HTTP {}", resp.status()));
    }
    let total = resp.content_length().unwrap_or(expected_total);
    let mut file = tokio::fs::File::create(dest_path)
        .await
        .map_err(|e| format!("failed to create temp file '{}': {e}", dest_path.display()))?;
    let mut hasher = Sha256::new();
    let mut downloaded: u64 = 0;
    let mut last_pct: u8 = 0;
    let mut last_emit = Instant::now();

    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("download stream error: {e}"))?
    {
        file.write_all(&chunk)
            .await
            .map_err(|e| format!("disk write error: {e}"))?;
        hasher.update(&chunk);
        downloaded = downloaded.saturating_add(chunk.len() as u64);
        let pct = if total > 0 {
            ((downloaded.saturating_mul(100)) / total).min(100) as u8
        } else {
            0
        };
        if pct >= last_pct.saturating_add(5) || last_emit.elapsed() >= Duration::from_millis(500) {
            last_pct = pct;
            last_emit = Instant::now();
            on_progress(downloaded, total, pct);
        }
    }

    file.flush()
        .await
        .map_err(|e| format!("disk flush error: {e}"))?;
    let _ = file.sync_all().await;
    drop(file);

    let digest = hex::encode(hasher.finalize());
    Ok((downloaded, digest))
}

/// Atomically replace `target_exe` with `staged_tmp`.
/// On Unix uses POSIX `rename(2)` over the running inode; on Windows renames running `.exe` -> `.exe.old` first.
pub fn atomic_replace_binary(target_exe: &Path, staged_tmp: &Path) -> Result<PathBuf, String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(staged_tmp, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("chmod 0755 failed: {e}"))?;
        let bak_path = append_ext(target_exe, "bak");
        let _ = std::fs::copy(target_exe, &bak_path);
        std::fs::rename(staged_tmp, target_exe)
            .map_err(|e| format!("atomic rename failed: {e}"))?;
        Ok(bak_path)
    }

    #[cfg(windows)]
    {
        let old_path = append_ext(target_exe, "old");
        if old_path.exists() {
            let _ = std::fs::remove_file(&old_path);
        }
        std::fs::rename(target_exe, &old_path)
            .map_err(|e| format!("failed to rename running binary to .old: {e}"))?;
        if let Err(err) = std::fs::rename(staged_tmp, target_exe) {
            // Roll back immediately so the system is never left without the executable.
            let _ = std::fs::rename(&old_path, target_exe);
            return Err(format!("failed to move staged binary into place: {err}"));
        }
        Ok(old_path)
    }
}

async fn preflight_version_check(staged_tmp: &Path) -> Result<String, String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(staged_tmp, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("chmod 0755 before preflight failed: {e}"))?;
    }
    let output = tokio::time::timeout(
        Duration::from_secs(8),
        tokio::process::Command::new(staged_tmp)
            .arg("--version")
            .output(),
    )
    .await
    .map_err(|_| "preflight --version timed out".to_string())?
    .map_err(|e| format!("preflight --version spawn failed: {e}"))?;

    if !output.status.success() {
        return Err(format!(
            "preflight --version exited with status {}",
            output.status
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[cfg(unix)]
pub fn is_running_under_systemd() -> bool {
    std::env::var_os("INVOCATION_ID").is_some() || std::env::var_os("NOTIFY_SOCKET").is_some()
}

#[cfg(windows)]
fn spawn_windows_restart_watchdog(
    exe_path: &Path,
    old_path: &Path,
    updated_tray_path: Option<&Path>,
) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

    let pid = std::process::id();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let exe_escaped = exe_path.display().to_string().replace('\'', "''");
    let old_escaped = old_path.display().to_string().replace('\'', "''");
    let workdir_escaped = std::env::current_dir()
        .ok()
        .or_else(|| exe_path.parent().map(Path::to_path_buf))
        .map(|p| p.display().to_string().replace('\'', "''"))
        .unwrap_or_default();
    let tray_escaped = updated_tray_path
        .map(|p| p.display().to_string().replace('\'', "''"))
        .unwrap_or_default();
    let tray_dir_escaped = updated_tray_path
        .and_then(|p| p.parent())
        .map(|p| p.display().to_string().replace('\'', "''"))
        .unwrap_or_default();
    let args_ps = if args.is_empty() {
        "@()".to_string()
    } else {
        let quoted: Vec<String> = args
            .iter()
            .map(|a| format!("'{}'", a.replace('\'', "''")))
            .collect();
        format!("@({})", quoted.join(","))
    };

    // Wait for current PID to exit cleanly (releasing Wintun & local API port),
    // start the new binary (preserving current working directory and avoiding empty
    // -ArgumentList which fails in PowerShell), optionally gently restart companion
    // p2p-tray in the same interactive session (best-effort, non-fatal), then verify
    // the new agent stays alive for 8s; if it crashes, automatically roll back to `.old`.
    let script = format!(
        "$oldPid={pid}; \
         for ($i=0; $i -lt 40; $i++) {{ if (-not (Get-Process -Id $oldPid -ErrorAction SilentlyContinue)) {{ break }}; Start-Sleep -Milliseconds 250 }}; \
         Start-Sleep -Milliseconds 400; \
         $exe='{exe_escaped}'; $old='{old_escaped}'; $wd='{workdir_escaped}'; $argList={args_ps}; \
         $sp = @{{ FilePath = $exe; WindowStyle = 'Hidden'; PassThru = $true }}; \
         if ($wd -ne '') {{ $sp['WorkingDirectory'] = $wd }}; \
         if ($argList.Count -gt 0) {{ $sp['ArgumentList'] = $argList }}; \
         $p = Start-Process @sp; \
         $trayExe='{tray_escaped}'; $trayDir='{tray_dir_escaped}'; \
         if ($trayExe -ne '' -and (Test-Path $trayExe)) {{ \
           try {{ \
             $mySid = (Get-Process -Id $PID -ErrorAction SilentlyContinue).SessionId; \
             $runningTrays = @(Get-Process -Name 'p2p-tray','p2p-tray-windows-x86_64' -ErrorAction SilentlyContinue | Where-Object {{ $_.SessionId -eq $mySid }}); \
             if ($runningTrays.Count -gt 0) {{ \
               foreach ($tp in $runningTrays) {{ $null = $tp.CloseMainWindow() }}; \
               Start-Sleep -Milliseconds 500; \
               foreach ($tp in $runningTrays) {{ if (-not $tp.HasExited) {{ Stop-Process -Id $tp.Id -Force -ErrorAction SilentlyContinue }} }}; \
               Start-Sleep -Milliseconds 250; \
               $tsp = @{{ FilePath = $trayExe; WindowStyle = 'Hidden' }}; \
               if ($trayDir -ne '') {{ $tsp['WorkingDirectory'] = $trayDir }}; \
               Start-Process @tsp | Out-Null; \
             }} \
           }} catch {{}} \
         }}; \
         Start-Sleep -Seconds 8; \
         if (-not $p -or -not (Get-Process -Id $p.Id -ErrorAction SilentlyContinue)) {{ \
           if (Test-Path $old) {{ \
             Move-Item -Force $exe ($exe + '.bad') -ErrorAction SilentlyContinue; \
             Move-Item -Force $old $exe -ErrorAction SilentlyContinue; \
             Start-Process @sp | Out-Null; \
           }} \
         }}"
    );

    let spawn_with_flags = |flags: u32| {
        std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &script,
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(flags)
            .spawn()
    };

    spawn_with_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB)
        .or_else(|_| spawn_with_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP))
        .map_err(|e| format!("failed to spawn Windows restart watchdog: {e}"))?;
    Ok(())
}

#[cfg(unix)]
fn spawn_unix_restart_helper(exe_path: &Path) -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut cmd = std::process::Command::new("sh");
    cmd.arg("-c")
        .arg("sleep 2; exec \"$@\"")
        .arg("p2p-restart")
        .arg(exe_path);
    for a in &args {
        cmd.arg(a);
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to spawn Unix restart helper: {e}"))?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn handle_update_command(
    manager: Arc<SessionManager>,
    ctrl_tx: mpsc::Sender<AgentToController>,
    job_id: String,
    target_version: String,
    download_url: String,
    sha256: String,
    size_bytes: u64,
    force: bool,
    tray_download_url: Option<String>,
    tray_sha256: Option<String>,
) {
    if cfg!(target_os = "android") || !manager.config().self_update_enabled {
        send_progress(
            &ctrl_tx,
            &job_id,
            UpdateStage::Installing,
            Some(100),
            None,
            Some(size_bytes),
            &target_version,
            Some("android_prompt_required: please confirm update in app".to_string()),
            None,
        )
        .await;
        return;
    }

    let Some(_guard) = SingleFlightGuard::acquire() else {
        send_progress(
            &ctrl_tx,
            &job_id,
            UpdateStage::Failed,
            None,
            None,
            None,
            &target_version,
            None,
            Some("another update is already in progress".to_string()),
        )
        .await;
        return;
    };

    if !force && normalize_version(&target_version) == normalize_version(env!("CARGO_PKG_VERSION"))
    {
        send_progress(
            &ctrl_tx,
            &job_id,
            UpdateStage::Completed,
            Some(100),
            Some(size_bytes),
            Some(size_bytes),
            &target_version,
            Some("already running target version".to_string()),
            None,
        )
        .await;
        return;
    }

    let expected_sha = sha256.trim().to_ascii_lowercase();
    if expected_sha.len() != 64 || !expected_sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        send_progress(
            &ctrl_tx,
            &job_id,
            UpdateStage::Failed,
            None,
            None,
            None,
            &target_version,
            None,
            Some("invalid expected sha256 in update command".to_string()),
        )
        .await;
        return;
    }

    let current_exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            send_progress(
                &ctrl_tx,
                &job_id,
                UpdateStage::Failed,
                None,
                None,
                None,
                &target_version,
                None,
                Some(format!("failed to resolve current_exe: {e}")),
            )
            .await;
            return;
        }
    };

    let Some(parent_dir) = current_exe.parent() else {
        send_progress(
            &ctrl_tx,
            &job_id,
            UpdateStage::Failed,
            None,
            None,
            None,
            &target_version,
            None,
            Some("current_exe has no parent directory".to_string()),
        )
        .await;
        return;
    };

    let active_controller_url = manager.active_controller_url();
    let resolved_url = resolve_download_url(&active_controller_url, &download_url);
    let tmp_path = parent_dir.join(format!(".p2p-agent.update.tmp.{}", std::process::id()));

    send_progress(
        &ctrl_tx,
        &job_id,
        UpdateStage::Downloading,
        Some(0),
        Some(0),
        Some(size_bytes),
        &target_version,
        Some("downloading update binary".to_string()),
        None,
    )
    .await;

    let client = match reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(240))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            send_progress(
                &ctrl_tx,
                &job_id,
                UpdateStage::Failed,
                None,
                None,
                None,
                &target_version,
                None,
                Some(format!("failed to build HTTP client: {e}")),
            )
            .await;
            return;
        }
    };

    let (prog_tx, mut prog_rx) = mpsc::channel::<(u64, u64, u8)>(16);
    let ctrl_tx_prog = ctrl_tx.clone();
    let job_id_prog = job_id.clone();
    let ver_prog = target_version.clone();
    let prog_task = tokio::spawn(async move {
        while let Some((dl, tot, pct)) = prog_rx.recv().await {
            send_progress(
                &ctrl_tx_prog,
                &job_id_prog,
                UpdateStage::Downloading,
                Some(pct),
                Some(dl),
                Some(tot),
                &ver_prog,
                None,
                None,
            )
            .await;
        }
    });

    let dl_res = stream_download_and_hash(&client, &resolved_url, &tmp_path, size_bytes, |dl, tot, pct| {
        let _ = prog_tx.try_send((dl, tot, pct));
    })
    .await;
    drop(prog_tx);
    let _ = prog_task.await;

    let (downloaded, actual_sha) = match dl_res {
        Ok(v) => v,
        Err(err) => {
            let _ = std::fs::remove_file(&tmp_path);
            send_progress(
                &ctrl_tx,
                &job_id,
                UpdateStage::Failed,
                None,
                None,
                None,
                &target_version,
                None,
                Some(err),
            )
            .await;
            return;
        }
    };

    send_progress(
        &ctrl_tx,
        &job_id,
        UpdateStage::Verifying,
        Some(100),
        Some(downloaded),
        Some(downloaded),
        &target_version,
        Some("verifying SHA-256 and binary self-check".to_string()),
        None,
    )
    .await;

    if actual_sha != expected_sha {
        let _ = std::fs::remove_file(&tmp_path);
        send_progress(
            &ctrl_tx,
            &job_id,
            UpdateStage::Failed,
            None,
            None,
            None,
            &target_version,
            None,
            Some(format!(
                "SHA-256 mismatch: expected {}, got {}",
                &expected_sha[..12],
                &actual_sha[..12]
            )),
        )
        .await;
        return;
    }

    if let Err(err) = preflight_version_check(&tmp_path).await {
        let _ = std::fs::remove_file(&tmp_path);
        send_progress(
            &ctrl_tx,
            &job_id,
            UpdateStage::Failed,
            None,
            None,
            None,
            &target_version,
            None,
            Some(err),
        )
        .await;
        return;
    }

    send_progress(
        &ctrl_tx,
        &job_id,
        UpdateStage::Installing,
        Some(100),
        Some(downloaded),
        Some(downloaded),
        &target_version,
        Some("swapping executable atomically".to_string()),
        None,
    )
    .await;

    // Best-effort companion tray update on Windows when present alongside agent.
    #[cfg(windows)]
    let mut updated_tray_path: Option<PathBuf> = None;
    #[cfg(windows)]
    if let (Some(t_url), Some(t_sha)) = (tray_download_url.as_deref(), tray_sha256.as_deref()) {
        for tray_name in ["p2p-tray.exe", "p2p-tray-windows-x86_64.exe"] {
            let tray_path = parent_dir.join(tray_name);
            if tray_path.is_file() {
                let tray_tmp = parent_dir.join(format!(".p2p-tray.update.tmp.{}", std::process::id()));
                let resolved_tray = resolve_download_url(&active_controller_url, t_url);
                match stream_download_and_hash(&client, &resolved_tray, &tray_tmp, 0, |_, _, _| {}).await {
                    Ok((_, sha)) if sha == t_sha.trim().to_ascii_lowercase() => {
                        if let Err(e) = atomic_replace_binary(&tray_path, &tray_tmp) {
                            warn!(error = %e, "Optional companion tray swap failed");
                            let _ = std::fs::remove_file(&tray_tmp);
                        } else {
                            info!(tray = %tray_path.display(), "Companion tray binary updated");
                            updated_tray_path = Some(tray_path);
                        }
                    }
                    Ok(_) | Err(_) => {
                        let _ = std::fs::remove_file(&tray_tmp);
                    }
                }
                break;
            }
        }
    }
    #[cfg(not(windows))]
    let _ = (&tray_download_url, &tray_sha256);

    let backup_path = match atomic_replace_binary(&current_exe, &tmp_path) {
        Ok(b) => b,
        Err(err) => {
            let _ = std::fs::remove_file(&tmp_path);
            send_progress(
                &ctrl_tx,
                &job_id,
                UpdateStage::Failed,
                None,
                None,
                None,
                &target_version,
                None,
                Some(err),
            )
            .await;
            return;
        }
    };

    send_progress(
        &ctrl_tx,
        &job_id,
        UpdateStage::Restarting,
        Some(100),
        Some(downloaded),
        Some(downloaded),
        &target_version,
        Some("restarting into new version".to_string()),
        None,
    )
    .await;

    // Allow WS writer task to flush the `restarting` frame to controller before shutting down.
    tokio::time::sleep(Duration::from_millis(350)).await;

    #[cfg(windows)]
    {
        if let Err(err) = spawn_windows_restart_watchdog(
            &current_exe,
            &backup_path,
            updated_tray_path.as_deref(),
        ) {
            warn!(error = %err, "Failed to spawn Windows restart helper");
            send_progress(
                &ctrl_tx,
                &job_id,
                UpdateStage::Failed,
                None,
                None,
                None,
                &target_version,
                None,
                Some(err),
            )
            .await;
            return;
        }
    }

    #[cfg(unix)]
    {
        let _ = backup_path;
        if !is_running_under_systemd() {
            if let Err(err) = spawn_unix_restart_helper(&current_exe) {
                warn!(error = %err, "Failed to spawn Unix restart helper");
                send_progress(
                    &ctrl_tx,
                    &job_id,
                    UpdateStage::Failed,
                    None,
                    None,
                    None,
                    &target_version,
                    None,
                    Some(err),
                )
                .await;
                return;
            }
        }
    }

    info!(
        job_id = %job_id,
        target_version = %target_version,
        "Self-update staged; requesting graceful shutdown for restart"
    );
    request_update_shutdown();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_flight_guard_blocks_concurrent_update() {
        let g1 = SingleFlightGuard::acquire().expect("first acquire");
        assert!(SingleFlightGuard::acquire().is_none());
        drop(g1);
        let g2 = SingleFlightGuard::acquire().expect("re-acquire after drop");
        drop(g2);
    }

    #[test]
    fn atomic_replace_binary_swaps_and_preserves_backup() {
        let dir = std::env::temp_dir().join(format!("p2p-updater-swap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("p2p-agent.bin");
        let tmp = dir.join(".p2p-agent.update.tmp.1");
        std::fs::write(&exe, b"old-binary").unwrap();
        std::fs::write(&tmp, b"new-binary").unwrap();

        let backup = atomic_replace_binary(&exe, &tmp).expect("atomic swap");
        assert_eq!(std::fs::read(&exe).unwrap(), b"new-binary");
        assert_eq!(std::fs::read(&backup).unwrap(), b"old-binary");
        assert!(!tmp.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_download_url_handles_relative_and_absolute() {
        assert_eq!(
            resolve_download_url("https://vps.example.com/", "/api/v1/releases/download/linux-armv7/agent"),
            "https://vps.example.com/api/v1/releases/download/linux-armv7/agent"
        );
        assert_eq!(
            resolve_download_url("https://vps.example.com", "https://cdn.example.com/a.bin"),
            "https://cdn.example.com/a.bin"
        );
    }
}
