//! Remote power control server handler with policy and dry-run support.

use std::process::Command;

use p2p_proto::{PowerActionKind, PowerResult};

/// Security policy governing remote power actions.
#[derive(Debug, Clone)]
pub struct PowerPolicy {
    pub enabled: bool,
    pub dry_run: bool,
    pub min_delay_secs: u32,
    pub max_delay_secs: u32,
}

impl Default for PowerPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            dry_run: false,
            min_delay_secs: 0,
            max_delay_secs: 3600,
        }
    }
}

/// Format the platform command arguments for a power action.
/// Exposed as a pure helper so Windows and Unix formatting can be tested on any OS.
pub fn format_power_command(
    os_windows: bool,
    action: PowerActionKind,
    delay_secs: u32,
) -> Vec<String> {
    if os_windows {
        match action {
            PowerActionKind::Reboot => vec![
                "shutdown".to_string(),
                "/r".to_string(),
                "/t".to_string(),
                delay_secs.to_string(),
            ],
            PowerActionKind::Shutdown => vec![
                "shutdown".to_string(),
                "/s".to_string(),
                "/t".to_string(),
                delay_secs.to_string(),
            ],
            PowerActionKind::Cancel => vec!["shutdown".to_string(), "/a".to_string()],
        }
    } else {
        let mins = delay_secs.div_ceil(60);
        match action {
            PowerActionKind::Reboot => {
                let when = if delay_secs == 0 {
                    "now".to_string()
                } else {
                    format!("+{mins}")
                };
                vec!["shutdown".to_string(), "-r".to_string(), when]
            }
            PowerActionKind::Shutdown => {
                let when = if delay_secs == 0 {
                    "now".to_string()
                } else {
                    format!("+{mins}")
                };
                vec!["shutdown".to_string(), "-h".to_string(), when]
            }
            PowerActionKind::Cancel => vec!["shutdown".to_string(), "-c".to_string()],
        }
    }
}

/// Abstraction for executing OS power actions (allows mocking in tests).
pub trait PowerExecutor: Send + Sync {
    fn execute(&self, action: PowerActionKind, delay_secs: u32) -> Result<PowerResult, String>;
}

/// Real OS power executor invoking the platform `shutdown` binary.
#[derive(Debug, Default)]
pub struct OsPowerExecutor;

impl PowerExecutor for OsPowerExecutor {
    fn execute(&self, action: PowerActionKind, delay_secs: u32) -> Result<PowerResult, String> {
        let cmd_parts = format_power_command(cfg!(windows), action, delay_secs);
        let Some((program, args)) = cmd_parts.split_first() else {
            return Err("empty power command".to_string());
        };
        let output = Command::new(program)
            .args(args)
            .output()
            .map_err(|e| format!("failed to spawn '{}': {e}", cmd_parts.join(" ")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(format!(
                "command '{}' exited with {}: {}",
                cmd_parts.join(" "),
                output.status,
                stderr
            ));
        }
        Ok(PowerResult {
            accepted: true,
            dry_run: false,
            executed_command: cmd_parts.join(" "),
            message: "executed".to_string(),
        })
    }
}

/// Validate policy and execute (or dry-run) a remote power action.
pub fn handle_power_action(
    policy: &PowerPolicy,
    executor: &dyn PowerExecutor,
    action: PowerActionKind,
    delay_secs: u32,
    confirm_token: &str,
) -> Result<PowerResult, String> {
    if !policy.enabled {
        return Err("power control is disabled by policy".to_string());
    }
    if confirm_token.trim().is_empty() {
        return Err("confirm_token must not be empty".to_string());
    }
    let effective_delay = if matches!(action, PowerActionKind::Cancel) {
        0
    } else {
        let (min_d, max_d) = if policy.min_delay_secs <= policy.max_delay_secs {
            (policy.min_delay_secs, policy.max_delay_secs)
        } else {
            (policy.max_delay_secs, policy.min_delay_secs)
        };
        delay_secs.clamp(min_d, max_d)
    };

    if policy.dry_run {
        let cmd = format_power_command(cfg!(windows), action, effective_delay).join(" ");
        return Ok(PowerResult {
            accepted: true,
            dry_run: true,
            executed_command: cmd,
            message: "dry-run only".to_string(),
        });
    }

    executor.execute(action, effective_delay)
}

/// Async wrapper around [`handle_power_action`] that offloads blocking subprocess
/// execution onto Tokio's blocking thread pool.
pub async fn handle_power_action_async(
    policy: PowerPolicy,
    executor: std::sync::Arc<dyn PowerExecutor>,
    action: PowerActionKind,
    delay_secs: u32,
    confirm_token: String,
) -> Result<PowerResult, String> {
    tokio::task::spawn_blocking(move || {
        handle_power_action(
            &policy,
            executor.as_ref(),
            action,
            delay_secs,
            &confirm_token,
        )
    })
    .await
    .map_err(|e| format!("power task panicked: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handle_power_action_guards_inverted_delay_bounds() {
        let policy = PowerPolicy {
            enabled: true,
            dry_run: true,
            min_delay_secs: 60,
            max_delay_secs: 10,
        };
        let res = handle_power_action(
            &policy,
            &OsPowerExecutor,
            PowerActionKind::Reboot,
            30,
            "confirm",
        )
        .expect("should not panic on inverted min/max");
        assert!(res.dry_run);
        assert_eq!(
            res.executed_command,
            format_power_command(cfg!(windows), PowerActionKind::Reboot, 30).join(" ")
        );
    }
}
