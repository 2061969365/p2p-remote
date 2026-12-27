//! Async HTTP/HTTPS signaling client for candidate exchange (zero data relay).
//!
//! Server contract:
//!   `GET  {base_url}/health` -> 2xx when healthy
//!   `POST {base_url}/join`   `{"room", "role", "candidates": [[ip, port], ...]}`
//!     - `200`: `{"room", "role", "peer_candidates": [[ip, port], ...]}`
//!     - `202`: `{"room", "role", "pending": true}` (retryable)
//!     - `408, 425, 429, 500, 502, 503, 504`: retryable until overall timeout
//!     - other `4xx`: fail immediately without retrying
//!
//! Room names are redacted in all log messages and timeout details to avoid leaking
//! pairing secrets into diagnostics.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::time::{sleep, Instant};
use tracing::{debug, warn};

pub const DEFAULT_SIGNAL_URL: &str = "http://127.0.0.1:18080";
const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const MIN_REQUEST_TIMEOUT: Duration = Duration::from_millis(50);
const ERROR_BODY_LIMIT: usize = 300;
const USER_AGENT: &str = "p2p-remote-signaling-client/0.1";

/// Errors returned by [`SignalingClient`].
#[derive(Debug, Clone, thiserror::Error)]
pub enum SignalingError {
    #[error("invalid signaling input: {0}")]
    BadInput(String),
    #[error("signaling HTTP {status}: {body}")]
    Http { status: u16, body: String },
    #[error("timed out after {0:?} waiting for signaling peer: {1}")]
    Timeout(Duration, String),
    #[error("signaling network error: {0}")]
    Network(String),
}

#[derive(Serialize)]
struct JoinRequest<'a> {
    room: &'a str,
    role: &'a str,
    candidates: Vec<(&'a str, u16)>,
}

#[derive(Deserialize)]
struct JoinResponse {
    peer_candidates: Option<Vec<serde_json::Value>>,
}

/// Async HTTP/HTTPS client for metadata-only P2P candidate exchange.
#[derive(Debug, Clone)]
pub struct SignalingClient {
    client: reqwest::Client,
    base_url: String,
}

fn is_retryable_status(status: u16) -> bool {
    matches!(status, 408 | 425 | 429 | 500 | 502 | 503 | 504)
}

fn truncate_body(body: &str) -> String {
    if body.len() <= ERROR_BODY_LIMIT {
        body.to_string()
    } else {
        let mut end = ERROR_BODY_LIMIT;
        while !body.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}...", &body[..end])
    }
}

fn redact_room(room: &str) -> String {
    format!("<redacted len={}>", room.len())
}

fn parse_peer_candidates(raw: &[u8]) -> Result<Vec<(String, u16)>, SignalingError> {
    let resp: JoinResponse = serde_json::from_slice(raw).map_err(|e| {
        SignalingError::BadInput(format!("invalid JSON from signaling server: {e}"))
    })?;
    let Some(entries) = resp.peer_candidates else {
        return Err(SignalingError::BadInput(
            "signaling response missing peer_candidates list".into(),
        ));
    };
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries {
        let Some(arr) = entry.as_array() else {
            return Err(SignalingError::BadInput(format!(
                "bad peer candidate entry: {entry}"
            )));
        };
        if arr.len() != 2 {
            return Err(SignalingError::BadInput(format!(
                "bad peer candidate entry length: {entry}"
            )));
        }
        let Some(ip) = arr[0].as_str() else {
            return Err(SignalingError::BadInput(format!(
                "bad peer candidate ip: {entry}"
            )));
        };
        let Some(port_u64) = arr[1].as_u64() else {
            return Err(SignalingError::BadInput(format!(
                "bad peer candidate port: {entry}"
            )));
        };
        let port = u16::try_from(port_u64).map_err(|_| {
            SignalingError::BadInput(format!("peer candidate port out of range: {entry}"))
        })?;
        out.push((ip.to_string(), port));
    }
    Ok(out)
}

async fn sleep_within(deadline: Instant, interval: Duration) {
    let now = Instant::now();
    if deadline > now {
        let remaining = deadline - now;
        sleep(interval.min(remaining)).await;
    }
}

impl SignalingClient {
    /// Construct a new signaling client targeting `base_url` (`http://` or `https://`).
    pub fn new(base_url: &str) -> Result<Self, SignalingError> {
        let trimmed = base_url.trim();
        let lowered = trimmed.to_ascii_lowercase();
        if !lowered.starts_with("http://") && !lowered.starts_with("https://") {
            return Err(SignalingError::BadInput(format!(
                "base_url must be http:// or https://, got {base_url:?}"
            )));
        }
        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .build()
            .map_err(|e| SignalingError::Network(format!("failed to build HTTP client: {e}")))?;
        Ok(Self {
            client,
            base_url: trimmed.trim_end_matches('/').to_string(),
        })
    }

    /// Check signaling server health via `GET {base_url}/health`.
    pub async fn health(&self, timeout: Duration) -> Result<bool, SignalingError> {
        let url = format!("{}/health", self.base_url);
        let resp = self
            .client
            .get(&url)
            .timeout(timeout)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    SignalingError::Timeout(timeout, format!("GET /health failed: {e}"))
                } else {
                    SignalingError::Network(format!("GET /health failed: {e}"))
                }
            })?;
        Ok(resp.status().is_success())
    }

    /// Join a signaling room via `POST {base_url}/join` and wait for peer candidates.
    ///
    /// Retries on HTTP `202`, retryable statuses (`408/425/429/5xx`), network errors,
    /// and per-request timeouts until `timeout` elapses. Fails immediately on any
    /// other `4xx` response.
    pub async fn join_room(
        &self,
        room: &str,
        role: &str,
        candidates: &[(String, u16)],
        timeout: Duration,
        poll_interval: Duration,
    ) -> Result<Vec<(String, u16)>, SignalingError> {
        if room.is_empty() || role.is_empty() {
            return Err(SignalingError::BadInput(
                "room and role must be non-empty strings".into(),
            ));
        }

        let url = format!("{}/join", self.base_url);
        let payload = JoinRequest {
            room,
            role,
            candidates: candidates
                .iter()
                .map(|(ip, port)| (ip.as_str(), *port))
                .collect(),
        };
        let room_label = redact_room(room);
        let deadline = Instant::now() + timeout;
        let mut last_error: Option<String> = None;

        loop {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let remaining = deadline - now;
            let req_timeout = remaining
                .min(DEFAULT_REQUEST_TIMEOUT)
                .max(MIN_REQUEST_TIMEOUT);

            let send_res = self
                .client
                .post(&url)
                .header("Accept", "application/json")
                .timeout(req_timeout)
                .json(&payload)
                .send()
                .await;

            let resp = match send_res {
                Ok(r) => r,
                Err(err) => {
                    warn!(room = %room_label, role = %role, error = %err, "signaling join request error; retrying");
                    last_error = Some(err.to_string());
                    sleep_within(deadline, poll_interval).await;
                    continue;
                }
            };

            let status = resp.status().as_u16();
            match status {
                200 => {
                    let bytes = resp.bytes().await.map_err(|e| {
                        SignalingError::Network(format!("failed to read signaling response: {e}"))
                    })?;
                    return parse_peer_candidates(&bytes);
                }
                202 => {
                    debug!(room = %room_label, role = %role, "signaling join pending (202); polling");
                    last_error = None;
                    sleep_within(deadline, poll_interval).await;
                }
                code if is_retryable_status(code) => {
                    let body = resp.text().await.unwrap_or_default();
                    let snippet = truncate_body(&body);
                    warn!(room = %room_label, role = %role, status = code, "retryable signaling HTTP error");
                    last_error = Some(format!("HTTP {code}: {snippet}"));
                    sleep_within(deadline, poll_interval).await;
                }
                code if (400..500).contains(&code) => {
                    let body = resp.text().await.unwrap_or_default();
                    return Err(SignalingError::Http {
                        status: code,
                        body: truncate_body(&body),
                    });
                }
                code => {
                    let body = resp.text().await.unwrap_or_default();
                    let snippet = truncate_body(&body);
                    warn!(room = %room_label, role = %role, status = code, "unexpected signaling HTTP status; retrying");
                    last_error = Some(format!("unexpected HTTP {code}: {snippet}"));
                    sleep_within(deadline, poll_interval).await;
                }
            }
        }

        let detail = match last_error {
            Some(err) => format!("room={room_label}, role={role} (last error: {err})"),
            None => format!("room={room_label}, role={role}"),
        };
        Err(SignalingError::Timeout(timeout, detail))
    }
}
