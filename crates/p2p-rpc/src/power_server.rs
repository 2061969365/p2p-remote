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

/// Optional server-side confirmation-token requirement layered on top of [`PowerPolicy`].
///
/// Kept separate from `PowerPolicy` so existing downstream struct literals remain
/// source-compatible while deployments can opt into strict confirmation matching.
#[derive(Debug, Clone, Default)]
pub struct PowerConfirmPolicy {
    pub expected_confirm_token: Option<String>,
}

impl PowerConfirmPolicy {
    /// Create a policy with no server-side expected confirmation token.
    pub fn none() -> Self {
        Self {
            expected_confirm_token: None,
        }
    }

    /// Require `confirm_token` to exactly match `token` (non-empty values only).
    pub fn require(token: impl Into<String>) -> Self {
        Self {
            expected_confirm_token: Some(token.into()),
        }
    }

    fn expected_token(&self) -> Option<&str> {
        self.expected_confirm_token
            .as_deref()
            .filter(|token| !token.trim().is_empty())
    }
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&a, &b) in left.iter().zip(right) {
        diff |= a ^ b;
    }
    diff == 0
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
    handle_power_action_with_confirmation(
        policy,
        &PowerConfirmPolicy::none(),
        executor,
        action,
        delay_secs,
        confirm_token,
    )
}

/// Validate policy, optional expected confirmation token, and execute (or dry-run).
pub fn handle_power_action_with_confirmation(
    policy: &PowerPolicy,
    confirmation: &PowerConfirmPolicy,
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
    if let Some(expected) = confirmation.expected_token() {
        if !constant_time_eq(confirm_token.as_bytes(), expected.as_bytes()) {
            return Err("confirm_token does not match expected token".to_string());
        }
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
            message: "dry_run: power action simulated; command not executed".to_string(),
        });
    }

    let mut result = executor.execute(action, effective_delay)?;
    if !result.message.contains("real") {
        result.message = format!("real: {}", result.message);
    }
    Ok(result)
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
    handle_power_action_async_with_confirmation(
        policy,
        PowerConfirmPolicy::none(),
        executor,
        action,
        delay_secs,
        confirm_token,
    )
    .await
}

/// Async wrapper around [`handle_power_action_with_confirmation`].
pub async fn handle_power_action_async_with_confirmation(
    policy: PowerPolicy,
    confirmation: PowerConfirmPolicy,
    executor: std::sync::Arc<dyn PowerExecutor>,
    action: PowerActionKind,
    delay_secs: u32,
    confirm_token: String,
) -> Result<PowerResult, String> {
    tokio::task::spawn_blocking(move || {
        handle_power_action_with_confirmation(
            &policy,
            &confirmation,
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
        assert!(res.message.contains("dry_run"));
        assert_eq!(
            res.executed_command,
            format_power_command(cfg!(windows), PowerActionKind::Reboot, 30).join(" ")
        );
    }

    #[test]
    fn handle_power_action_enforces_expected_confirm_token_and_labels_mode() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        struct RecordingExecutor {
            calls: Arc<AtomicUsize>,
        }

        impl PowerExecutor for RecordingExecutor {
            fn execute(
                &self,
                action: PowerActionKind,
                delay_secs: u32,
            ) -> Result<PowerResult, String> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(PowerResult {
                    accepted: true,
                    dry_run: false,
                    executed_command: format!("mock {action:?} {delay_secs}"),
                    message: "executed".to_string(),
                })
            }
        }

        let calls = Arc::new(AtomicUsize::new(0));
        let executor = RecordingExecutor {
            calls: calls.clone(),
        };
        let dry_policy = PowerPolicy {
            enabled: true,
            dry_run: true,
            min_delay_secs: 0,
            max_delay_secs: 3600,
        };
        let confirmation = PowerConfirmPolicy::require("expected-confirm-token");

        let err = handle_power_action_with_confirmation(
            &dry_policy,
            &confirmation,
            &executor,
            PowerActionKind::Reboot,
            10,
            "wrong-token",
        )
        .expect_err("wrong confirm token must be rejected");
        assert!(err.contains("confirm_token"));

        let err = handle_power_action_with_confirmation(
            &dry_policy,
            &confirmation,
            &executor,
            PowerActionKind::Reboot,
            10,
            "   ",
        )
        .expect_err("empty confirm token must be rejected");
        assert!(err.contains("confirm_token"));
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        let dry = handle_power_action_with_confirmation(
            &dry_policy,
            &confirmation,
            &executor,
            PowerActionKind::Reboot,
            10,
            "expected-confirm-token",
        )
        .expect("matching confirm token must pass");
        assert!(dry.dry_run);
        assert!(dry.message.contains("dry_run"));
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        let real_policy = PowerPolicy {
            dry_run: false,
            ..dry_policy
        };
        let real = handle_power_action_with_confirmation(
            &real_policy,
            &confirmation,
            &executor,
            PowerActionKind::Shutdown,
            10,
            "expected-confirm-token",
        )
        .expect("matching confirm token must pass in real mode");
        assert!(!real.dry_run);
        assert!(real.message.contains("real"));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
