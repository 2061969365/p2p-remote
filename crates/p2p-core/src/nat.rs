//! NAT classification ported from `p2p-repro/punch/nat.py`.

use std::collections::HashSet;

use crate::constants::{NAT_CONE, NAT_LINEAR_SYMMETRIC, NAT_NONE, NAT_RANDOM_SYMMETRIC};

/// Classifies a candidate port group, returning `(nat_type, port_step)`.
///
/// Rules:
/// - 0 ports -> `(NAT_NONE, 0)`
/// - 1 port  -> `(NAT_CONE, 0)` if `single_nat_gate`, else `(NAT_RANDOM_SYMMETRIC, 0)`
/// - 2 ports -> `(NAT_RANDOM_SYMMETRIC, 0)`
/// - >2 ports -> mask with `& 0xFFFF`, sort ascending (no dedup), check constant integer delta.
pub fn classify_candidates(ports: &[i32], single_nat_gate: bool) -> (i32, i32) {
    match ports.len() {
        0 => (NAT_NONE, 0),
        1 => {
            if single_nat_gate {
                (NAT_CONE, 0)
            } else {
                (NAT_RANDOM_SYMMETRIC, 0)
            }
        }
        2 => (NAT_RANDOM_SYMMETRIC, 0),
        _ => {
            let mut ordered: Vec<i32> = ports.iter().map(|&p| p & 0xFFFF).collect();
            ordered.sort_unstable();
            let step = ordered[1] - ordered[0];
            for win in ordered.windows(2) {
                if win[1] - win[0] != step {
                    return (NAT_RANDOM_SYMMETRIC, 0);
                }
            }
            (NAT_LINEAR_SYMMETRIC, step)
        }
    }
}

/// Classifies NAT using same-socket multi-STUN mappings with fallback to `classify_candidates`.
///
/// Returns `(nat_type, port_step, reason)`.
pub fn classify_nat_with_multi_stun(
    primary_ports: &[i32],
    same_socket_mappings: Option<&[(String, i32)]>,
    single_nat_gate: bool,
) -> (i32, i32, &'static str) {
    let mut mappings: Vec<(&str, i32)> = Vec::new();
    if let Some(raw) = same_socket_mappings {
        for (ip, port) in raw {
            let trimmed = ip.trim();
            if trimmed.is_empty() {
                continue;
            }
            mappings.push((trimmed, *port & 0xFFFF));
        }
    }

    if mappings.len() >= 2 {
        let distinct_ips: HashSet<&str> = mappings.iter().map(|(ip, _)| *ip).collect();
        if distinct_ips.len() > 1 {
            return (NAT_RANDOM_SYMMETRIC, 0, "edm_multi_public_ip");
        }

        let ports: Vec<i32> = mappings.iter().map(|(_, p)| *p).collect();
        let distinct_ports: HashSet<i32> = ports.iter().copied().collect();
        if distinct_ports.len() == 1 {
            return (NAT_CONE, 0, "eim_same_port_across_servers");
        }

        let first_delta = ports[1] - ports[0];
        let all_equal = ports.windows(2).all(|w| w[1] - w[0] == first_delta);
        if all_equal && (1..=1024).contains(&first_delta) {
            return (NAT_LINEAR_SYMMETRIC, first_delta, "edm_linear_same_socket");
        }
        return (NAT_RANDOM_SYMMETRIC, 0, "edm_random_same_socket");
    }

    let (nat_type, step) = classify_candidates(primary_ports, single_nat_gate);
    (nat_type, step, "fallback_candidate_ports")
}
