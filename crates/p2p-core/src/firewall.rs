//! Firewall probe and errno normalization ported from `p2p-repro/punch/firewall.py`.

use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::constants::FIREWALL_ERRNOS_WIN32;

/// Normalizes POSIX errno codes (`104`/`110`/`111`) to Windows WSA equivalents
/// (`10054`/`10060`/`10061`). Other integer values are returned unchanged.
pub fn normalize_firewall_errno(code: i32) -> Option<i32> {
    match code {
        104 => Some(10054),
        110 => Some(10060),
        111 => Some(10061),
        other => Some(other),
    }
}

/// Returns `true` iff `normalize_firewall_errno(code)` is in `{10054, 10060, 10061}`.
pub fn is_firewall_errno(code: i32) -> bool {
    match normalize_firewall_errno(code) {
        Some(n) => FIREWALL_ERRNOS_WIN32.contains(&n),
        None => false,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FirewallDetail {
    pub target: String,
    pub connected: bool,
    pub errno: Option<i32>,
    pub firewall_likely: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FirewallResult {
    pub found: bool,
    pub details: Vec<FirewallDetail>,
}

fn timeout_errno() -> i32 {
    if cfg!(windows) {
        10060
    } else {
        110
    }
}

/// Performs a single TCP connect probe against `target`. Fail-open on non-firewall errors.
pub fn probe_tcp_connect(target: (&str, u16), timeout: Duration) -> FirewallDetail {
    let (host, port) = target;
    let name = format!("{host}:{port}");
    let effective_timeout = timeout.max(Duration::from_millis(1));

    let addr = match (host, port).to_socket_addrs() {
        Ok(mut addrs) => match addrs.next() {
            Some(a) => a,
            None => {
                return FirewallDetail {
                    target: name,
                    connected: true,
                    errno: None,
                    firewall_likely: false,
                };
            }
        },
        Err(_) => {
            return FirewallDetail {
                target: name,
                connected: true,
                errno: None,
                firewall_likely: false,
            };
        }
    };

    match TcpStream::connect_timeout(&addr, effective_timeout) {
        Ok(stream) => {
            drop(stream);
            FirewallDetail {
                target: name,
                connected: true,
                errno: Some(0),
                firewall_likely: false,
            }
        }
        Err(err) => {
            let code = if err.kind() == ErrorKind::TimedOut {
                Some(timeout_errno())
            } else {
                err.raw_os_error()
            };
            let firewall_likely = code.map(is_firewall_errno).unwrap_or(false);
            FirewallDetail {
                target: name,
                connected: !firewall_likely,
                errno: code,
                firewall_likely,
            }
        }
    }
}

/// Runs concurrent TCP connect probes against all `targets` within `timeout`.
/// `found` is `true` iff every target failed with a firewall-likely error or timed out.
pub fn run_firewall_probe(targets: &[(&str, u16)], timeout: Duration) -> FirewallResult {
    if targets.is_empty() {
        return FirewallResult {
            found: false,
            details: Vec::new(),
        };
    }

    let deadline = Instant::now() + timeout;
    let (tx, rx) = mpsc::channel::<(usize, FirewallDetail)>();
    let mut names = Vec::with_capacity(targets.len());

    for (idx, &(host, port)) in targets.iter().enumerate() {
        let host_owned = host.to_string();
        names.push(format!("{host}:{port}"));
        let tx_clone = tx.clone();
        let _ = thread::Builder::new()
            .name(format!("fw-probe-{idx}"))
            .spawn(move || {
                let detail = probe_tcp_connect((&host_owned, port), timeout);
                let _ = tx_clone.send((idx, detail));
            });
    }
    drop(tx);

    let mut results: Vec<Option<FirewallDetail>> = vec![None; targets.len()];
    let mut received = 0usize;
    while received < targets.len() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(remaining) {
            Ok((idx, detail)) => {
                if results[idx].is_none() {
                    results[idx] = Some(detail);
                    received += 1;
                }
            }
            Err(_) => break,
        }
    }

    let details: Vec<FirewallDetail> = results
        .into_iter()
        .enumerate()
        .map(|(idx, slot)| {
            slot.unwrap_or_else(|| FirewallDetail {
                target: names[idx].clone(),
                connected: false,
                errno: Some(timeout_errno()),
                firewall_likely: true,
            })
        })
        .collect();

    let found = details.iter().all(|d| d.firewall_likely);
    FirewallResult { found, details }
}
