//! Mode selection, port prediction, and per-round plan builder ported from
//! `p2p-repro/punch/modes.py`.

use std::collections::{BTreeMap, HashSet};

use rand::rngs::StdRng;
use rand::{RngCore, SeedableRng};
use serde::{Deserialize, Serialize};

use crate::constants::{
    DEFAULT_CONE_TO_RANDOM_RETRY_MS, DEFAULT_RANDOM_TO_CONE_RETRY_MS, MODE2_FALLBACK_COUNT,
    MODE2_FALLBACK_MS, MODE2_FALLBACK_RETRY_MS, MODE3_FALLBACK_COUNT, MODE3_FALLBACK_MS,
    MODE3_FALLBACK_RETRY_MS, MODE4_RETRY_MS, MODE5_RETRY_MS, MODE6_FALLBACK_MS, MODE7_RETRY_MS,
    MODE_01_CONE_COUNT, MODE_1_LOCAL_SOCKETS, MODE_2_LINEAR_COUNT, MODE_4_RANDOM_COUNT,
    MODE_5_LOCAL_SOCKETS, MODE_6_LOCAL_SOCKETS, MODE_7_RANDOM_COUNT, NAT_LINEAR_SYMMETRIC,
    NAT_NONE, PRE_SLEEP_MS, RETRY_LONG_MS, RETRY_SHORT_MS,
};
use crate::nat::classify_candidates;

/// Source of 16-bit random ports for punch planning.
pub trait PortRng {
    fn next_u16(&mut self) -> u16;
}

/// Standard RNG implementation backed by `rand::rngs::StdRng`.
#[derive(Debug, Clone)]
pub struct StdPortRng {
    inner: StdRng,
}

impl StdPortRng {
    pub fn from_seed(seed: u64) -> Self {
        Self {
            inner: StdRng::seed_from_u64(seed),
        }
    }

    pub fn from_entropy() -> Self {
        Self {
            inner: StdRng::from_entropy(),
        }
    }
}

impl Default for StdPortRng {
    fn default() -> Self {
        Self::from_entropy()
    }
}

impl PortRng for StdPortRng {
    fn next_u16(&mut self) -> u16 {
        (self.inner.next_u32() >> 16) as u16
    }
}

/// Maps `(local_nat, remote_nat)` to punch mode `0..=10`.
pub fn select_mode(local_nat: i32, remote_nat: i32) -> i32 {
    if local_nat == NAT_NONE || remote_nat == NAT_NONE {
        return 0;
    }
    match (local_nat, remote_nat) {
        (1, 1) => 1,
        (1, 2) => 2,
        (2, 1) => 3,
        (1, 3) => 4,
        (3, 1) => 5,
        (2, 2) => 6,
        (2, 3) => 7,
        (3, 2) => 8,
        (3, 3) => 9,
        _ => 10,
    }
}

/// Linearly predicts a port: `(remote_port + port_step * count) & 0xFFFF`.
pub fn predict_port(remote_port: i32, port_step: i32, count: i32) -> u16 {
    let val = (remote_port as i64) + (port_step as i64) * (count as i64);
    (val & 0xFFFF) as u16
}

/// Generates `count` unique 16-bit random ports in generation order (does not filter `0`).
pub fn random_ports(count: usize, rng: &mut dyn PortRng) -> Vec<u16> {
    let clamped = count.min(0x10000);
    let mut ports = Vec::with_capacity(clamped);
    let mut seen = HashSet::with_capacity(clamped);
    while ports.len() < clamped {
        let port = rng.next_u16();
        if seen.insert(port) {
            ports.push(port);
        }
    }
    ports
}

/// Predicts a window of non-zero unique ports, either `"forward"` or spiral `"window"`.
pub fn predict_port_window(
    base_port: i32,
    port_step: i32,
    center_offset: i32,
    radius: usize,
    count: usize,
    direction: &str,
) -> Result<Vec<u16>, String> {
    let base = base_port as i64;
    let step = port_step as i64;
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    match direction {
        "forward" => {
            for i in 1..=(count as i64) {
                let port = ((base + i * step) & 0xFFFF) as u16;
                if port != 0 && seen.insert(port) {
                    out.push(port);
                }
            }
            Ok(out)
        }
        "window" => {
            let eff_step = if step != 0 {
                step
            } else if radius > 0 {
                1
            } else {
                0
            };
            let center = center_offset as i64;
            let mut offsets = Vec::with_capacity(1 + radius * 2);
            offsets.push(0i64);
            for d in 1..=(radius as i64) {
                offsets.push(d);
                offsets.push(-d);
            }
            for d in offsets {
                let port = ((base + (center + d) * eff_step) & 0xFFFF) as u16;
                if port != 0 && seen.insert(port) {
                    out.push(port);
                }
            }
            Ok(out)
        }
        other => Err(format!("unknown direction: {other:?}")),
    }
}

/// One round of hole-punching plan.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModePlan {
    pub mode: i32,
    pub handler: String,
    pub socket_count: usize,
    pub targets: Vec<(String, u16)>,
    pub random_ports: Vec<u16>,
    pub predicted_ports: Vec<u16>,
    pub repost_ms: u64,
    pub retry_ms: u64,
    #[serde(default)]
    pub rotate_ms: u64,
    pub sleep_before_ms: u64,
    pub fallback: Option<Box<ModePlan>>,
    pub fallback_mode: Option<i32>,
    pub fallback_after_ms: Option<u64>,
    pub remote_ips: Vec<String>,
    pub local_ip: String,
    pub local_nat: i32,
    pub remote_nat: i32,
    pub port_step: i32,
    pub epoch: i32,
    pub note: String,
    pub variants: Option<BTreeMap<i32, ModePlan>>,
}

/// Optional parameters for `build_mode_plan`.
#[derive(Debug, Clone, Default)]
pub struct PlanOptions {
    pub ice_role: Option<i32>,
    pub port_step: i32,
    pub predict_count: Option<usize>,
    pub predict_window: usize,
    pub extra_sockets: Option<usize>,
}

struct PlanBase {
    local_ip: String,
    local_nat: i32,
    remote_nat: i32,
    epoch: i32,
    remote_ips: Vec<String>,
}

fn unique_ips(candidates: &[(String, u16)]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (ip, _) in candidates {
        if seen.insert(ip.as_str()) {
            out.push(ip.clone());
        }
    }
    out
}

fn all_ip_targets(ips: &[String], ports: &[u16]) -> Vec<(String, u16)> {
    let mut out = Vec::with_capacity(ips.len() * ports.len());
    for &port in ports {
        for ip in ips {
            out.push((ip.clone(), port));
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn make_plan(
    mode: i32,
    handler: &str,
    base: &PlanBase,
    step: i32,
    socket_count: usize,
    targets: Vec<(String, u16)>,
    random_ports_list: Vec<u16>,
    predicted_ports: Vec<u16>,
    repost_ms: u64,
    retry_ms: u64,
    sleep_before_ms: u64,
    fallback: Option<ModePlan>,
    fallback_after_ms: Option<u64>,
    note: &str,
) -> ModePlan {
    let resolved_note = if note.is_empty() && base.remote_ips.is_empty() && handler != "None" {
        "no_remote_candidates".to_string()
    } else {
        note.to_string()
    };
    let fallback_mode = fallback.as_ref().map(|f| f.mode);
    ModePlan {
        mode,
        handler: handler.to_string(),
        socket_count,
        targets,
        random_ports: random_ports_list,
        predicted_ports,
        repost_ms,
        retry_ms,
        rotate_ms: 0,
        sleep_before_ms,
        fallback: fallback.map(Box::new),
        fallback_mode,
        fallback_after_ms,
        remote_ips: base.remote_ips.clone(),
        local_ip: base.local_ip.clone(),
        local_nat: base.local_nat,
        remote_nat: base.remote_nat,
        port_step: step,
        epoch: base.epoch,
        note: resolved_note,
        variants: None,
    }
}

fn cone_to_random(
    mode: i32,
    count: usize,
    base: &PlanBase,
    step: i32,
    rng: &mut dyn PortRng,
    repost_ms: u64,
    retry_ms: u64,
) -> ModePlan {
    let ports = random_ports(count, rng);
    let targets = all_ip_targets(&base.remote_ips, &ports);
    make_plan(
        mode,
        "ConePunchToRandomSymmeric",
        base,
        step,
        0,
        targets,
        ports,
        Vec::new(),
        repost_ms,
        retry_ms,
        0,
        None,
        None,
        "",
    )
}

#[allow(clippy::too_many_arguments)]
fn random_to_cone(
    mode: i32,
    count: usize,
    base: &PlanBase,
    step: i32,
    last: Option<&(String, u16)>,
    repost_ms: u64,
    retry_ms: u64,
    sleep_before_ms: u64,
) -> ModePlan {
    let targets = match last {
        Some((ip, port)) => vec![(ip.clone(), *port)],
        None => Vec::new(),
    };
    make_plan(
        mode,
        "RandomSymmericPunchToCone",
        base,
        step,
        count,
        targets,
        Vec::new(),
        Vec::new(),
        repost_ms,
        retry_ms,
        sleep_before_ms,
        None,
        None,
        "",
    )
}

fn default_branch_plan(
    ice_role: i32,
    mode: i32,
    base: &PlanBase,
    step: i32,
    last: Option<&(String, u16)>,
    rng: &mut dyn PortRng,
) -> ModePlan {
    let bit = base.epoch.div_euclid(5) & 1;
    if ((ice_role ^ bit) & 1) == 1 {
        cone_to_random(
            mode,
            MODE_01_CONE_COUNT,
            base,
            step,
            rng,
            RETRY_SHORT_MS,
            DEFAULT_CONE_TO_RANDOM_RETRY_MS,
        )
    } else {
        random_to_cone(
            mode,
            MODE_1_LOCAL_SOCKETS,
            base,
            step,
            last,
            RETRY_SHORT_MS,
            DEFAULT_RANDOM_TO_CONE_RETRY_MS,
            0,
        )
    }
}

/// Builds a `ModePlan` matching `p2p-repro/punch/modes.py::build_mode_plan`.
#[allow(clippy::too_many_arguments)]
pub fn build_mode_plan(
    mode: i32,
    local_ip: &str,
    remote_candidates: &[(String, i32)],
    local_nat: i32,
    remote_nat: i32,
    epoch: i32,
    rng: &mut dyn PortRng,
    opts: &PlanOptions,
) -> ModePlan {
    let mut remote: Vec<(String, u16)> = remote_candidates
        .iter()
        .map(|(ip, port)| (ip.clone(), (*port & 0xFFFF) as u16))
        .collect();
    remote.sort_by_key(|(_, port)| *port);
    let ips = unique_ips(&remote);
    let last = remote.last();

    let step = if opts.port_step != 0 {
        opts.port_step
    } else {
        let ports: Vec<i32> = remote.iter().map(|(_, p)| *p as i32).collect();
        let (auto_nat, derived_step) = classify_candidates(&ports, false);
        if auto_nat == NAT_LINEAR_SYMMETRIC {
            derived_step
        } else {
            0
        }
    };

    let base = PlanBase {
        local_ip: local_ip.to_string(),
        local_nat,
        remote_nat,
        epoch,
        remote_ips: ips,
    };

    if mode == 0 || mode == 1 {
        return match opts.ice_role {
            None => {
                let v0 = default_branch_plan(0, mode, &base, step, last, rng);
                let v1 = default_branch_plan(1, mode, &base, step, last, rng);
                let mut top = v1.clone();
                let mut variants = BTreeMap::new();
                variants.insert(0, v0);
                variants.insert(1, v1);
                top.variants = Some(variants);
                top
            }
            Some(role) if role == 0 || role == 1 => {
                default_branch_plan(role, mode, &base, step, last, rng)
            }
            Some(_) => make_plan(
                mode,
                "None",
                &base,
                step,
                0,
                Vec::new(),
                Vec::new(),
                Vec::new(),
                RETRY_SHORT_MS,
                0,
                0,
                None,
                None,
                "unknown_ice_role",
            ),
        };
    }

    let win = opts.predict_window;

    match mode {
        2 => {
            let fallback = cone_to_random(
                4,
                MODE2_FALLBACK_COUNT,
                &base,
                step,
                rng,
                RETRY_SHORT_MS,
                MODE2_FALLBACK_RETRY_MS,
            );
            let eff_count = opts.predict_count.unwrap_or(MODE_2_LINEAR_COUNT);
            let sc = opts.extra_sockets.unwrap_or(0);
            let mut predicted = Vec::new();
            let mut targets = Vec::new();
            if let Some((last_ip, last_port)) = last {
                let mut seen = HashSet::new();
                if win > 0 {
                    let eff_step = if step != 0 { step } else { 1 };
                    let base_port = *last_port as i32;
                    if *last_port != 0 && seen.insert(*last_port) {
                        predicted.push(*last_port);
                    }
                    if let Ok(fwd) =
                        predict_port_window(base_port, eff_step, 0, 0, eff_count, "forward")
                    {
                        for p in fwd {
                            if seen.insert(p) {
                                predicted.push(p);
                            }
                        }
                    }
                    if let Ok(w0) = predict_port_window(base_port, eff_step, 0, win, 50, "window") {
                        for p in w0 {
                            if seen.insert(p) {
                                predicted.push(p);
                            }
                        }
                    }
                    if let Ok(w1) = predict_port_window(
                        base_port,
                        eff_step,
                        eff_count as i32,
                        win,
                        50,
                        "window",
                    ) {
                        for p in w1 {
                            if seen.insert(p) {
                                predicted.push(p);
                            }
                        }
                    }
                } else {
                    let mut port = *last_port as i32;
                    for _ in 0..eff_count {
                        port = (port + step) & 0xFFFF;
                        let p = port as u16;
                        if p != 0 && seen.insert(p) {
                            predicted.push(p);
                        }
                    }
                }
                targets = predicted.iter().map(|&p| (last_ip.clone(), p)).collect();
            }
            make_plan(
                2,
                "ConePunchToLinearSymmeric",
                &base,
                step,
                sc,
                targets,
                Vec::new(),
                predicted,
                RETRY_SHORT_MS,
                0,
                0,
                Some(fallback),
                Some(MODE2_FALLBACK_MS),
                "",
            )
        }
        3 => {
            let fallback = random_to_cone(
                5,
                MODE3_FALLBACK_COUNT,
                &base,
                step,
                last,
                RETRY_SHORT_MS,
                MODE3_FALLBACK_RETRY_MS,
                0,
            );
            let (sc, targets, sleep_ms) = if win > 0 || opts.extra_sockets.is_some() {
                let sc = opts.extra_sockets.unwrap_or(0);
                let targets = match last {
                    Some((ip, port)) => vec![(ip.clone(), *port)],
                    None => Vec::new(),
                };
                (sc, targets, 0)
            } else {
                (0, Vec::new(), PRE_SLEEP_MS)
            };
            make_plan(
                3,
                "LinearSymmericPunchToCone",
                &base,
                step,
                sc,
                targets,
                Vec::new(),
                Vec::new(),
                RETRY_SHORT_MS,
                0,
                sleep_ms,
                Some(fallback),
                Some(MODE3_FALLBACK_MS),
                "",
            )
        }
        4 => {
            let ports = random_ports(MODE_4_RANDOM_COUNT, rng);
            let sc = opts.extra_sockets.unwrap_or(0);
            let targets = all_ip_targets(&base.remote_ips, &ports);
            make_plan(
                4,
                "ConePunchToRandomSymmeric",
                &base,
                step,
                sc,
                targets,
                ports,
                Vec::new(),
                RETRY_SHORT_MS,
                MODE4_RETRY_MS,
                0,
                None,
                None,
                "",
            )
        }
        5 => {
            let sc = opts.extra_sockets.unwrap_or(MODE_5_LOCAL_SOCKETS);
            random_to_cone(
                5,
                sc,
                &base,
                step,
                last,
                RETRY_SHORT_MS,
                MODE5_RETRY_MS,
                PRE_SLEEP_MS,
            )
        }
        6 => {
            let sc = opts.extra_sockets.unwrap_or(MODE_6_LOCAL_SOCKETS);
            let mut predicted = Vec::new();
            let mut targets = Vec::new();
            if let Some((last_ip, last_port)) = last {
                if win > 0 {
                    let eff_step = if step != 0 { step } else { 1 };
                    let mut seen = HashSet::new();
                    if let Ok(w0) = predict_port_window(
                        *last_port as i32,
                        eff_step,
                        sc as i32,
                        win,
                        50,
                        "window",
                    ) {
                        for p in w0 {
                            if seen.insert(p) {
                                predicted.push(p);
                            }
                        }
                    }
                    if let Ok(w1) = predict_port_window(
                        *last_port as i32,
                        eff_step,
                        0,
                        sc.min(win),
                        50,
                        "window",
                    ) {
                        for p in w1 {
                            if seen.insert(p) {
                                predicted.push(p);
                            }
                        }
                    }
                    targets = predicted.iter().map(|&p| (last_ip.clone(), p)).collect();
                } else {
                    let mut pred = ((*last_port as i64
                        + (step as i64) * (MODE_6_LOCAL_SOCKETS as i64))
                        & 0xFFFF) as u16;
                    if pred == 0 {
                        pred = (step & 0xFFFF) as u16;
                    }
                    predicted.push(pred);
                    targets.push((last_ip.clone(), pred));
                }
            }
            let fb_ports = random_ports(MODE_7_RANDOM_COUNT, rng);
            let fb_targets = all_ip_targets(&base.remote_ips, &fb_ports);
            let fallback = make_plan(
                7,
                "LinearSymmericPunchToRandomSymmeric",
                &base,
                step,
                0,
                fb_targets,
                fb_ports,
                Vec::new(),
                RETRY_LONG_MS,
                MODE7_RETRY_MS,
                0,
                None,
                None,
                "",
            );
            make_plan(
                6,
                "BothLinearSymmericPunch",
                &base,
                step,
                sc,
                targets,
                Vec::new(),
                predicted,
                RETRY_SHORT_MS,
                0,
                0,
                Some(fallback),
                Some(MODE6_FALLBACK_MS),
                "",
            )
        }
        7 => {
            let ports = random_ports(MODE_7_RANDOM_COUNT, rng);
            let sc = opts.extra_sockets.unwrap_or(0);
            let targets = all_ip_targets(&base.remote_ips, &ports);
            make_plan(
                7,
                "LinearSymmericPunchToRandomSymmeric",
                &base,
                step,
                sc,
                targets,
                ports,
                Vec::new(),
                RETRY_LONG_MS,
                MODE7_RETRY_MS,
                0,
                None,
                None,
                "",
            )
        }
        8 => {
            let ports = random_ports(MODE_7_RANDOM_COUNT, rng);
            let sc = opts.extra_sockets.unwrap_or(0);
            let targets = match last {
                Some((ip, _)) => ports.iter().map(|&p| (ip.clone(), p)).collect(),
                None => Vec::new(),
            };
            make_plan(
                8,
                "RandomSymmericPunchToLinearSymmeric",
                &base,
                step,
                sc,
                targets,
                ports,
                Vec::new(),
                RETRY_LONG_MS,
                MODE7_RETRY_MS,
                0,
                None,
                None,
                "",
            )
        }
        9 => {
            let ports = random_ports(MODE_7_RANDOM_COUNT, rng);
            let sc = opts.extra_sockets.unwrap_or(0);
            let targets = all_ip_targets(&base.remote_ips, &ports);
            make_plan(
                9,
                "BothRandomSymmericPunch",
                &base,
                step,
                sc,
                targets,
                ports,
                Vec::new(),
                RETRY_LONG_MS,
                MODE7_RETRY_MS,
                0,
                None,
                None,
                "",
            )
        }
        _ => make_plan(
            mode,
            "None",
            &base,
            step,
            0,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            RETRY_SHORT_MS,
            0,
            0,
            None,
            None,
            "",
        ),
    }
}

/// Fast non-fidelity probe interval used during the initial phase of product punching.
pub const FAST_PROBE_EARLY_MS: u64 = 150;
/// Steady-state non-fidelity probe interval after the initial burst.
pub const FAST_PROBE_STEADY_MS: u64 = 500;
/// Maximum fallback delay in non-fidelity product mode.
pub const FAST_FALLBACK_AFTER_MAX_MS: u64 = 2_000;
/// Fast fallback delay for non-fidelity Mode 2 / Mode 3 (`Cone <-> LinearSymmetric`).
pub const FAST_MODE23_FALLBACK_MS: u64 = 1_500;
/// Minimum safe probe interval for linear/hybrid spraying modes (Mode 2/3/6).
pub const SAFE_SPRAY_MODE_236_REPOST_MS: u64 = 2_000;
/// Minimum safe probe interval for heavy random spraying modes (Mode 4/5/7+).
pub const SAFE_SPRAY_MODE_457_REPOST_MS: u64 = 3_000;
/// Safe pre-send delay for Mode 5 responder so Initiator receives `PunchAnswer` first.
pub const SAFE_MODE5_SLEEP_BEFORE_MS: u64 = 300;
/// Non-fidelity Mode 5 socket rotation interval (ms).
pub const NON_FIDELITY_MODE5_ROTATE_MS: u64 = 2_000;
/// Maximum target count considered a "direct low-target" mode for fast 150ms/500ms probing.
pub const FAST_PROBE_MAX_TARGETS: usize = 8;
/// Non-fidelity Mode 7/8/9 controller ephemeral socket count for clustered symmetric NAT.
pub const NON_FIDELITY_MODE789_INITIATOR_SOCKETS: usize = 150;
/// Max focused targets kept for Mode 7/8/9 controller (never dense-expanded across 150 sockets).
pub const NON_FIDELITY_MODE789_MAX_INITIATOR_TARGETS: usize = 5;
/// Total unique target budget for Mode 7/8/9 responder.
pub const NON_FIDELITY_MODE789_RESPONDER_TARGET_COUNT: usize = 500;
/// Non-fidelity Mode 6/7/8/9 controller ephemeral socket count for symmetric NAT.
pub const NON_FIDELITY_MODE9_INITIATOR_SOCKETS: usize = 200;
/// Non-fidelity Mode 6/7/8/9 responder persistent socket count (reduced from 8 -> 4 for ONT conntrack safety).
pub const NON_FIDELITY_MODE9_RESPONDER_SOCKETS: usize = 4;
/// Max focused public targets kept for Mode 6/7/8/9 controller (preserves distinct port blocks).
pub const NON_FIDELITY_MODE9_MAX_INITIATOR_TARGETS: usize = 4;
/// Maximum port distance within the same clustered CGNAT port block.
pub const NON_FIDELITY_MODE9_PORT_BLOCK_GAP: u16 = 256;
/// Maximum distinct remote port-block anchors tracked by Mode 6/7/8/9.
pub const NON_FIDELITY_MODE9_MAX_PORT_BLOCKS: usize = 3;
/// Non-fidelity Mode 6/7/8/9 controller socket rotation interval (ms).
pub const NON_FIDELITY_MODE9_ROTATE_MS: u64 = 3_000;
/// Maximum absolute port step considered a genuine small linear step for Mode 6/8 Tier-1 probes.
pub const NON_FIDELITY_MODE68_MAX_LINEAR_STEP: i32 = 8;
/// Number of deduplicated linear predicted ports prepended at Tier 1 for small-step Mode 6/8.
pub const NON_FIDELITY_MODE68_LINEAR_PROBES: usize = 8;
/// Maximum Tier 1 + Tier 2 centered clustered ports in Mode 9 responder's target budget.
pub const NON_FIDELITY_MODE9_RESPONDER_CLUSTER_PORTS: usize = 192;
/// Total unique target budget per scan cycle for Mode 9 responder (192 clustered + 160 random).
pub const NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT: usize = 352;
/// Symmetric radius around each remote port-block center for Mode 9 initiator fanout (`center ± 128`).
pub const NON_FIDELITY_MODE9_INITIATOR_CLUSTER_RADIUS: u16 = 128;
/// Downward neighbor radius around observed STUN ports for Mode 7/8 responder.
pub const NON_FIDELITY_MODE789_CLUSTER_BACK: u16 = 64;
/// Upward neighbor radius around observed STUN ports for Mode 7/8 responder.
pub const NON_FIDELITY_MODE789_CLUSTER_FORWARD: u16 = 192;

/// Returns `true` when `plan` is a direct low-target Cone/none plan safe for fast probing.
pub fn is_fast_direct_plan(plan: &ModePlan) -> bool {
    matches!(plan.mode, 0 | 1) && plan.targets.len() <= FAST_PROBE_MAX_TARGETS
}

fn tune_plan_non_fidelity_recursive(plan: &mut ModePlan) {
    if is_fast_direct_plan(plan) {
        plan.sleep_before_ms = 0;
        if let Some(ref mut after_ms) = plan.fallback_after_ms {
            *after_ms = (*after_ms).min(FAST_FALLBACK_AFTER_MAX_MS);
        }
        if plan.repost_ms >= RETRY_SHORT_MS {
            plan.repost_ms = FAST_PROBE_EARLY_MS;
        }
        if plan.retry_ms >= RETRY_SHORT_MS {
            plan.retry_ms = FAST_PROBE_STEADY_MS;
        }
    } else {
        // Spraying / symmetric modes (2..=9): NEVER apply 150ms bursts to hundreds of targets.
        let min_repost_ms = if matches!(plan.mode, 2 | 3 | 6) {
            SAFE_SPRAY_MODE_236_REPOST_MS
        } else {
            SAFE_SPRAY_MODE_457_REPOST_MS
        };
        if matches!(plan.mode, 7..=9) {
            // Legacy Mode 7/8/9 plans carry RETRY_LONG_MS (120s) as the repost interval.
            // Real punch attempts only have a ~16s budget and responder plans
            // (socket_count == 0) have no socket-rotation timer, so clamp to the safe
            // 3s spray cadence to guarantee multiple scans inside the window.
            plan.repost_ms = SAFE_SPRAY_MODE_457_REPOST_MS;
        } else {
            plan.repost_ms = plan.repost_ms.max(min_repost_ms);
        }
        if plan.retry_ms > 0 && plan.retry_ms < min_repost_ms {
            plan.retry_ms = min_repost_ms;
        }
        if plan.mode == 5 {
            plan.sleep_before_ms = SAFE_MODE5_SLEEP_BEFORE_MS;
        } else {
            plan.sleep_before_ms = 0;
        }
        let max_fallback_ms = if matches!(plan.mode, 2 | 3) {
            FAST_MODE23_FALLBACK_MS
        } else {
            FAST_FALLBACK_AFTER_MAX_MS
        };
        if let Some(ref mut after_ms) = plan.fallback_after_ms {
            *after_ms = (*after_ms).min(max_fallback_ms);
        }
    }
    if let Some(ref mut fb) = plan.fallback {
        tune_plan_non_fidelity_recursive(fb);
    }
}

fn build_non_fidelity_mode23_fallback(
    plan: &ModePlan,
    remote_candidates: &[(String, u16)],
) -> Option<ModePlan> {
    let mut seen = HashSet::new();
    let mut targets = Vec::new();
    for (ip, port) in remote_candidates {
        if *port != 0 && seen.insert((ip.clone(), *port)) {
            targets.push((ip.clone(), *port));
        }
    }
    if targets.is_empty() {
        for (ip, port) in &plan.targets {
            if *port != 0 && seen.insert((ip.clone(), *port)) {
                targets.push((ip.clone(), *port));
            }
        }
    }
    let remote_ips = if !plan.remote_ips.is_empty() {
        plan.remote_ips.clone()
    } else {
        unique_ips(&targets)
    };
    let base = PlanBase {
        local_ip: plan.local_ip.clone(),
        local_nat: plan.local_nat,
        remote_nat: plan.remote_nat,
        epoch: plan.epoch,
        remote_ips,
    };
    match plan.mode {
        2 => Some(make_plan(
            4,
            "ConePunchToRandomSymmeric",
            &base,
            plan.port_step,
            0,
            targets,
            Vec::new(),
            Vec::new(),
            SAFE_SPRAY_MODE_457_REPOST_MS,
            MODE2_FALLBACK_RETRY_MS,
            0,
            None,
            None,
            "",
        )),
        3 => {
            let mut fb = make_plan(
                5,
                "RandomSymmericPunchToCone",
                &base,
                plan.port_step,
                MODE_5_LOCAL_SOCKETS,
                targets,
                Vec::new(),
                Vec::new(),
                SAFE_SPRAY_MODE_457_REPOST_MS,
                MODE3_FALLBACK_RETRY_MS,
                0,
                None,
                None,
                "",
            );
            fb.rotate_ms = NON_FIDELITY_MODE5_ROTATE_MS;
            Some(fb)
        }
        _ => None,
    }
}

/// Tune a `ModePlan` for non-fidelity product mode (`fidelity == false`):
/// - For Cone<->Cone / direct modes (`mode 0 | 1`), avoid spawning 300 extra sockets
///   and send directly to the peer's candidate addresses so Initiator and Responder
///   never race on a closed ephemeral `extra_k` socket.
/// - Lower `5s`/`120s` resend intervals to fast probes (`150ms` early, `500ms` steady)
///   ONLY for direct low-target modes (`mode 0 | 1` with `<= 8` targets).
/// - Preserve sane M13-grade pacing for spraying/symmetric modes (`>= 2_000ms` for Mode 2/3/6,
///   `>= 3_000ms` for Mode 4/5/7+) and keep standalone Mode 5 `sleep_before_ms = 300ms`.
/// - For Mode 2 / Mode 3 (`Cone <-> LinearSymmetric`), attach a 1.5s fast fallback to
///   Mode 4 / Mode 5 so misclassified `LinearSymmetric` peers seamlessly escalate to
///   disjoint birthday punching (`150` sockets on Mode 5, immediate send on activation).
///
/// Legacy `build_mode_plan` remains untouched so golden-vector / fidelity tests stay exact.
pub fn apply_non_fidelity_tuning(plan: &mut ModePlan, remote_candidates: &[(String, u16)]) {
    if matches!(plan.mode, 0 | 1) {
        plan.socket_count = 0;
        plan.random_ports.clear();
        plan.handler = "DirectConePunch".to_string();
        let mut seen = HashSet::new();
        let mut direct_targets = Vec::new();
        for (ip, port) in remote_candidates {
            if *port != 0 && seen.insert((ip.clone(), *port)) {
                direct_targets.push((ip.clone(), *port));
            }
        }
        plan.targets = direct_targets;
    } else if matches!(plan.mode, 2 | 3) {
        if plan.fallback.is_none() {
            if let Some(fb) = build_non_fidelity_mode23_fallback(plan, remote_candidates) {
                plan.fallback_mode = Some(fb.mode);
                plan.fallback = Some(Box::new(fb));
            }
        }
        if plan.fallback.is_some() {
            plan.fallback_after_ms = Some(
                plan.fallback_after_ms
                    .map_or(FAST_MODE23_FALLBACK_MS, |ms| ms.min(FAST_MODE23_FALLBACK_MS)),
            );
        }
    }

    tune_plan_non_fidelity_recursive(plan);

    // Mode 3's Mode 5 fallback activates after already waiting 1.5s in Mode 3, so bind
    // all 150 extra sockets and send immediately without another pre-sleep delay.
    if plan.mode == 3 {
        if let Some(ref mut fb) = plan.fallback {
            if fb.mode == 5 {
                fb.socket_count = fb.socket_count.max(MODE_5_LOCAL_SOCKETS);
                fb.rotate_ms = NON_FIDELITY_MODE5_ROTATE_MS;
                fb.sleep_before_ms = 0;
            }
        }
    }
}

fn is_public_ip_str(ip: &str) -> bool {
    match ip.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(v4)) => {
            !v4.is_private()
                && !v4.is_link_local()
                && !v4.is_loopback()
                && !v4.is_unspecified()
                && !v4.is_broadcast()
                && !v4.is_multicast()
        }
        Ok(std::net::IpAddr::V6(v6)) => {
            !v6.is_loopback() && !v6.is_unspecified() && !v6.is_multicast()
        }
        Err(_) => false,
    }
}

fn is_public_ipv4_str(ip: &str) -> bool {
    match ip.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(v4)) => {
            !v4.is_private()
                && !v4.is_link_local()
                && !v4.is_loopback()
                && !v4.is_unspecified()
                && !v4.is_broadcast()
                && !v4.is_multicast()
        }
        _ => false,
    }
}

/// Computes the symmetric center port of a port block `[min_port..=max_port]`.
pub fn port_block_center(min_port: u16, max_port: u16) -> u16 {
    ((min_port as u32 + max_port as u32) / 2) as u16
}

/// Extracts up to `max_blocks` distinct remote port-block descriptors `(ip, min_port, max_port)`
/// from `candidates`.
///
/// Prefers public IPv4 candidates (falling back to any public IP, then any non-zero candidate).
/// Candidates on the same IP within `NON_FIDELITY_MODE9_PORT_BLOCK_GAP` (`<= 256`) ports of a
/// block's highest port belong to the same block; different IPs are always distinct blocks.
pub fn extract_distinct_port_blocks(
    candidates: &[(String, u16)],
    max_blocks: usize,
) -> Vec<(String, u16, u16)> {
    if max_blocks == 0 {
        return Vec::new();
    }
    let has_public_v4 = candidates
        .iter()
        .any(|(ip, port)| *port != 0 && is_public_ipv4_str(ip));
    let has_public = has_public_v4
        || candidates
            .iter()
            .any(|(ip, port)| *port != 0 && is_public_ip_str(ip));

    let mut filtered: Vec<(String, u16)> = Vec::new();
    let mut seen: HashSet<(String, u16)> = HashSet::new();
    for (ip, port) in candidates {
        if *port == 0 {
            continue;
        }
        if has_public_v4 {
            if !is_public_ipv4_str(ip) {
                continue;
            }
        } else if has_public && !is_public_ip_str(ip) {
            continue;
        }
        let key = (ip.clone(), *port);
        if seen.insert(key.clone()) {
            filtered.push(key);
        }
    }

    // Highest observed STUN port in each block anchors the block's upper bound.
    filtered.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let mut blocks: Vec<(String, u16, u16)> = Vec::with_capacity(max_blocks);
    for (ip, port) in filtered {
        if let Some(block) = blocks.iter_mut().find(|(b_ip, _, b_max)| {
            b_ip == &ip && b_max.abs_diff(port) <= NON_FIDELITY_MODE9_PORT_BLOCK_GAP
        }) {
            block.1 = block.1.min(port);
        } else if blocks.len() < max_blocks {
            blocks.push((ip, port, port));
        }
    }
    blocks
}

/// Extracts up to `max_blocks` distinct remote port-block anchors `(ip, max_port)` from `candidates`.
///
/// Prefers public IPv4 candidates (falling back to any public IP, then any non-zero candidate).
/// Candidates on the same IP within `NON_FIDELITY_MODE9_PORT_BLOCK_GAP` (`<= 256`) ports of an
/// existing anchor belong to the same block; the highest observed port in each block is chosen
/// as that block's anchor.
pub fn extract_distinct_port_block_anchors(
    candidates: &[(String, u16)],
    max_blocks: usize,
) -> Vec<(String, u16)> {
    extract_distinct_port_blocks(candidates, max_blocks)
        .into_iter()
        .map(|(ip, _, max_port)| (ip, max_port))
        .collect()
}

/// Selects focused public targets for non-fidelity Mode 9 initiator without truncating away
/// distinct public port blocks (up to `NON_FIDELITY_MODE9_MAX_PORT_BLOCKS` distinct anchors,
/// padded with additional observed candidates up to `NON_FIDELITY_MODE9_MAX_INITIATOR_TARGETS`).
pub fn select_mode9_initiator_targets(remote_candidates: &[(String, u16)]) -> Vec<(String, u16)> {
    let mut selected = Vec::with_capacity(NON_FIDELITY_MODE9_MAX_INITIATOR_TARGETS);
    let mut seen = HashSet::with_capacity(NON_FIDELITY_MODE9_MAX_INITIATOR_TARGETS);

    for anchor in
        extract_distinct_port_block_anchors(remote_candidates, NON_FIDELITY_MODE9_MAX_PORT_BLOCKS)
    {
        if seen.insert(anchor.clone()) {
            selected.push(anchor);
            if selected.len() >= NON_FIDELITY_MODE9_MAX_INITIATOR_TARGETS {
                return selected;
            }
        }
    }

    let preferred = remote_candidates
        .iter()
        .filter(|(ip, port)| *port != 0 && is_public_ip_str(ip));
    let others = remote_candidates
        .iter()
        .filter(|(ip, port)| *port != 0 && !is_public_ip_str(ip));
    for (ip, port) in preferred.chain(others) {
        let key = (ip.clone(), *port);
        if seen.insert(key.clone()) {
            selected.push(key);
            if selected.len() >= NON_FIDELITY_MODE9_MAX_INITIATOR_TARGETS {
                break;
            }
        }
    }
    selected
}

/// Builds a tiered hybrid set of Mode 6/7/8/9 responder targets
/// (`NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT`, deduplicated, capped at 352):
/// - Tier 1: Optional up to `8` small-step linear predicted ports (`last_port + k * port_step`,
///   `k = 1..=8`) prepended ONLY when `matches!(mode, 6 | 8)` and `(1..=8).contains(&port_step.abs())`,
///   followed by direct observed STUN candidate ports from remote (public preferred first).
/// - Tier 2: Centered symmetric clustered window around distinct remote port blocks
///   `(ip, min_port, max_port)` with `center = (min_port + max_port) / 2`, spiraling
///   outward symmetrically (`center, +1, -1, +2, -2, ...`) up to
///   `NON_FIDELITY_MODE9_RESPONDER_CLUSTER_PORTS` (192) total clustered targets:
///   - Single block: covers `[min_port.saturating_sub(64)..=max_port.saturating_add(64)]`
///     (minimum symmetric half-span 96) spiraling outward from `center`.
///   - Multiple blocks (2–3 distinct blocks): distributes the 192 clustered budget fairly
///     across all blocks via round-robin centered outward spirals.
/// - Tier 3: Remaining slots up to 352 (~160 ports) filled with uniform random ports
///   in `[1024..=65535]`.
pub fn build_mode9_responder_targets_with_step(
    remote_candidates: &[(String, u16)],
    _dense_window: usize,
    mode: i32,
    port_step: i32,
    rng: &mut dyn PortRng,
) -> (Vec<(String, u16)>, Vec<u16>) {
    let mut targets = Vec::with_capacity(NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT);
    let mut random_ports = Vec::with_capacity(NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT);
    let mut seen = HashSet::with_capacity(NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT);

    let blocks =
        extract_distinct_port_blocks(remote_candidates, NON_FIDELITY_MODE9_MAX_PORT_BLOCKS);

    // Tier 1a: Preserve genuine small-step linear hits for Mode 6/8 without letting spurious
    // large steps (17, 33, 61, ...) skew the centered symmetric cluster.
    if matches!(mode, 6 | 8)
        && (1..=NON_FIDELITY_MODE68_MAX_LINEAR_STEP).contains(&port_step.abs())
    {
        if let Some((anchor_ip, _, last_port)) = blocks.first() {
            for k in 1..=(NON_FIDELITY_MODE68_LINEAR_PROBES as i32) {
                if targets.len() >= NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT {
                    break;
                }
                let pred = predict_port(*last_port as i32, port_step, k);
                if pred != 0 {
                    let key = (anchor_ip.clone(), pred);
                    if seen.insert(key.clone()) {
                        targets.push(key);
                    }
                }
            }
        }
    }

    // Tier 1b: Direct observed STUN candidate ports (public candidates first).
    let preferred = remote_candidates
        .iter()
        .filter(|(ip, port)| *port != 0 && is_public_ip_str(ip));
    let others = remote_candidates
        .iter()
        .filter(|(ip, port)| *port != 0 && !is_public_ip_str(ip));
    for (ip, port) in preferred.chain(others) {
        let key = (ip.clone(), *port);
        if seen.insert(key.clone()) {
            targets.push(key);
            if targets.len() >= NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT {
                break;
            }
        }
    }

    // Tier 2: Centered symmetric clustered window around distinct remote port blocks.
    let cluster_cap = NON_FIDELITY_MODE9_RESPONDER_CLUSTER_PORTS
        .min(NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT);

    if blocks.len() == 1 {
        let (ref primary_ip, min_port, max_port) = blocks[0];
        let center = port_block_center(min_port, max_port);
        let half_span = (((max_port as u32 - min_port as u32) / 2) + 64).max(96) as u16;
        // Include center first if not already in Tier 1.
        if center != 0 && targets.len() < cluster_cap {
            let key = (primary_ip.clone(), center);
            if seen.insert(key.clone()) {
                targets.push(key);
            }
        }
        for d in 1..=half_span {
            if targets.len() >= cluster_cap {
                break;
            }
            if let Some(port) = center.checked_add(d) {
                if port != 0 {
                    let key = (primary_ip.clone(), port);
                    if seen.insert(key.clone()) {
                        targets.push(key);
                    }
                }
            }
            if targets.len() >= cluster_cap {
                break;
            }
            if let Some(port) = center.checked_sub(d) {
                if port != 0 {
                    let key = (primary_ip.clone(), port);
                    if seen.insert(key.clone()) {
                        targets.push(key);
                    }
                }
            }
        }
    } else if blocks.len() >= 2 {
        // Fair round-robin centered outward spiral across all distinct port blocks
        // (center, +1, -1, +2, -2, ...) so every block gets an equal symmetric slice.
        let centers: Vec<(&str, u16)> = blocks
            .iter()
            .map(|(ip, min_p, max_p)| (ip.as_str(), port_block_center(*min_p, *max_p)))
            .collect();
        for &(block_ip, center) in &centers {
            if targets.len() >= cluster_cap {
                break;
            }
            if center != 0 {
                let key = (block_ip.to_string(), center);
                if seen.insert(key.clone()) {
                    targets.push(key);
                }
            }
        }
        let max_radius: u16 = 128;
        'outer: for d in 1..=max_radius {
            for &(block_ip, center) in &centers {
                if targets.len() >= cluster_cap {
                    break 'outer;
                }
                if let Some(port) = center.checked_add(d) {
                    if port != 0 {
                        let key = (block_ip.to_string(), port);
                        if seen.insert(key.clone()) {
                            targets.push(key);
                        }
                    }
                }
                if targets.len() >= cluster_cap {
                    break 'outer;
                }
                if let Some(port) = center.checked_sub(d) {
                    if port != 0 {
                        let key = (block_ip.to_string(), port);
                        if seen.insert(key.clone()) {
                            targets.push(key);
                        }
                    }
                }
            }
        }
    }

    // Tier 3: Uniform random fill in [1024..=65535] up to NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT.
    let fill_ip = blocks
        .first()
        .map(|(ip, _, _)| ip.clone())
        .or_else(|| {
            remote_candidates
                .iter()
                .find(|(_, p)| *p != 0)
                .map(|(ip, _)| ip.clone())
        });

    if let Some(ip) = fill_ip {
        const RANDOM_MIN: u32 = 1024;
        const RANDOM_SPAN: u32 = (u16::MAX as u32) - RANDOM_MIN + 1; // 64512
        let mut attempts = 0usize;
        while targets.len() < NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT && attempts < 10_000 {
            attempts += 1;
            let port = (RANDOM_MIN + (rng.next_u16() as u32 % RANDOM_SPAN)) as u16;
            let key = (ip.clone(), port);
            if seen.insert(key.clone()) {
                random_ports.push(port);
                targets.push(key);
            }
        }
    }

    (targets, random_ports)
}

/// Builds a tiered hybrid set of Mode 9 responder targets using the centered clustered window.
pub fn build_mode9_responder_targets_with_window(
    remote_candidates: &[(String, u16)],
    dense_window: usize,
    rng: &mut dyn PortRng,
) -> (Vec<(String, u16)>, Vec<u16>) {
    build_mode9_responder_targets_with_step(remote_candidates, dense_window, 9, 0, rng)
}

/// Builds a tiered hybrid set of Mode 9 responder targets using the default clustered window.
pub fn build_mode9_responder_targets(
    remote_candidates: &[(String, u16)],
    rng: &mut dyn PortRng,
) -> (Vec<(String, u16)>, Vec<u16>) {
    build_mode9_responder_targets_with_window(remote_candidates, 0, rng)
}

/// Applies unified role-aware non-fidelity (`fidelity == false`) tuning for Modes 6, 7, 8, and 9
/// (`BothLinearSymmetric`, `Linear<->Random`, `Random<->Linear`, `BothRandomSymmetric`):
/// - Controller (`ice_role == 1`): `200` ephemeral sockets, focused public port-block targets,
///   `rotate_ms = 3000`.
/// - Controlled (`ice_role == 0`): `4` persistent sockets (`rotate_ms = 0`) with `352` centered
///   tiered targets (optional small-step linear Tier-1 probes for Mode 6/8 when `|port_step| in 1..=8`,
///   observed STUN ports, centered symmetric cluster up to `192`, plus `160` random ports in
///   `[1024..=65535]`), refreshed on each resend cycle.
/// - Mode 6 clears `plan.fallback` and `plan.fallback_after_ms` so it does not churn sockets at `t = 2s`.
/// - Both roles use a `3000ms` repost interval so the 16s punch budget gets multiple scans.
///
/// Legacy `build_mode_plan` and `fidelity == true` behavior are never altered.
pub fn apply_non_fidelity_mode789_role_tuning(
    plan: &mut ModePlan,
    remote_candidates: &[(String, u16)],
    ice_role: i32,
    rng: &mut dyn PortRng,
) {
    if matches!(plan.mode, 6 | 7 | 8 | 9) {
        if plan.mode == 6 {
            plan.fallback = None;
            plan.fallback_mode = None;
            plan.fallback_after_ms = None;
        }
        if ice_role == crate::constants::ROLE_CONTROLLER {
            plan.socket_count = NON_FIDELITY_MODE9_INITIATOR_SOCKETS;
            plan.rotate_ms = NON_FIDELITY_MODE9_ROTATE_MS;
            plan.random_ports.clear();
            plan.predicted_ports.clear();

            let capped = select_mode9_initiator_targets(remote_candidates);
            if !capped.is_empty() {
                plan.targets = capped;
            } else {
                plan.targets
                    .truncate(NON_FIDELITY_MODE9_MAX_INITIATOR_TARGETS);
            }
        } else {
            plan.socket_count = NON_FIDELITY_MODE9_RESPONDER_SOCKETS;
            plan.rotate_ms = 0;
            plan.predicted_ports.clear();
            let (targets, random_ports) = build_mode9_responder_targets_with_step(
                remote_candidates,
                0,
                plan.mode,
                plan.port_step,
                rng,
            );
            plan.targets = targets;
            plan.random_ports = random_ports;
        }
        plan.repost_ms = SAFE_SPRAY_MODE_457_REPOST_MS;
        if plan.retry_ms > 0 && plan.retry_ms < SAFE_SPRAY_MODE_457_REPOST_MS {
            plan.retry_ms = SAFE_SPRAY_MODE_457_REPOST_MS;
        }
    }

    if let Some(ref mut fb) = plan.fallback {
        apply_non_fidelity_mode789_role_tuning(fb, remote_candidates, ice_role, rng);
    }
}

#[cfg(test)]
mod non_fidelity_tests {
    use super::*;

    #[test]
    fn mode1_non_fidelity_disables_300_sockets_and_uses_fast_probes() {
        let mut rng = StdPortRng::from_seed(42);
        let opts = PlanOptions {
            ice_role: Some(0),
            ..PlanOptions::default()
        };
        let mut plan = build_mode_plan(
            1,
            "192.0.2.1",
            &[("198.51.100.2".to_string(), 40000)],
            1,
            1,
            0,
            &mut rng,
            &opts,
        );
        // Legacy plan retains 300 sockets and 5s repost interval for golden parity.
        assert_eq!(plan.socket_count, MODE_1_LOCAL_SOCKETS);
        assert_eq!(plan.repost_ms, RETRY_SHORT_MS);

        apply_non_fidelity_tuning(&mut plan, &[("198.51.100.2".to_string(), 40000)]);
        assert_eq!(plan.socket_count, 0);
        assert_eq!(plan.targets, vec![("198.51.100.2".to_string(), 40000)]);
        assert_eq!(plan.repost_ms, FAST_PROBE_EARLY_MS);
        assert_eq!(plan.retry_ms, FAST_PROBE_STEADY_MS);
        assert_eq!(plan.sleep_before_ms, 0);
    }

    #[test]
    fn mode4_and_mode5_non_fidelity_preserve_safe_spray_pacing() {
        let mut rng = StdPortRng::from_seed(7);
        let opts = PlanOptions {
            ice_role: Some(1),
            predict_window: 16,
            ..PlanOptions::default()
        };
        // Mode 4 has 500 random targets; must NOT drop to 150ms fast probes.
        let mut m4 = build_mode_plan(
            4,
            "192.0.2.1",
            &[("198.51.100.2".to_string(), 40000)],
            1,
            3,
            0,
            &mut rng,
            &opts,
        );
        apply_non_fidelity_tuning(&mut m4, &[("198.51.100.2".to_string(), 40000)]);
        assert!(
            m4.repost_ms >= SAFE_SPRAY_MODE_457_REPOST_MS,
            "mode 4 repost_ms {} must be >= {}",
            m4.repost_ms,
            SAFE_SPRAY_MODE_457_REPOST_MS
        );
        assert!(m4.retry_ms >= SAFE_SPRAY_MODE_457_REPOST_MS);

        // Mode 5 has PRE_SLEEP_MS (2000ms) by default; non-fidelity keeps 300ms lead
        // and safe >= 3000ms repost interval.
        let mut m5 = build_mode_plan(
            5,
            "192.0.2.1",
            &[("198.51.100.2".to_string(), 40000)],
            3,
            1,
            0,
            &mut rng,
            &opts,
        );
        assert_eq!(m5.sleep_before_ms, crate::constants::PRE_SLEEP_MS);
        apply_non_fidelity_tuning(&mut m5, &[("198.51.100.2".to_string(), 40000)]);
        assert_eq!(m5.sleep_before_ms, SAFE_MODE5_SLEEP_BEFORE_MS);
        assert!(
            m5.repost_ms >= SAFE_SPRAY_MODE_457_REPOST_MS,
            "mode 5 repost_ms {} must be >= {}",
            m5.repost_ms,
            SAFE_SPRAY_MODE_457_REPOST_MS
        );

        // Mode 2 has MODE2_FALLBACK_MS (5000ms) by default and falls back to Mode 4.
        let mut m2 = build_mode_plan(
            2,
            "192.0.2.1",
            &[
                ("198.51.100.2".to_string(), 40000),
                ("198.51.100.2".to_string(), 40002),
            ],
            1,
            2,
            0,
            &mut rng,
            &opts,
        );
        assert_eq!(
            m2.fallback_after_ms,
            Some(crate::constants::MODE2_FALLBACK_MS)
        );
        apply_non_fidelity_tuning(&mut m2, &[("198.51.100.2".to_string(), 40000)]);
        assert_eq!(m2.sleep_before_ms, 0);
        assert!(m2.repost_ms >= SAFE_SPRAY_MODE_236_REPOST_MS);
        assert_eq!(m2.fallback_after_ms, Some(FAST_MODE23_FALLBACK_MS));
        let fb = m2.fallback.as_ref().unwrap();
        assert_eq!(fb.mode, 4);
        assert_eq!(fb.sleep_before_ms, 0);
        assert!(fb.repost_ms >= SAFE_SPRAY_MODE_457_REPOST_MS);
    }

    #[test]
    fn mode2_and_mode3_non_fidelity_fast_fallback_at_1500ms() {
        let mut rng = StdPortRng::from_seed(28);
        let remote = vec![
            ("203.0.113.10".to_string(), 40000u16),
            ("203.0.113.10".to_string(), 40004u16),
        ];
        let remote_i32: Vec<(String, i32)> =
            remote.iter().map(|(ip, p)| (ip.clone(), *p as i32)).collect();
        let opts = PlanOptions {
            ice_role: Some(1),
            ..PlanOptions::default()
        };

        // Mode 2 -> Mode 4 at 1500ms (both with existing fallback and when fallback starts None).
        let mut m2 = build_mode_plan(2, "192.0.2.1", &remote_i32, 1, 2, 0, &mut rng, &opts);
        apply_non_fidelity_tuning(&mut m2, &remote);
        assert_eq!(m2.fallback_after_ms, Some(1_500));
        assert_eq!(m2.fallback.as_ref().map(|f| f.mode), Some(4));

        let mut m2_no_fb = build_mode_plan(2, "192.0.2.1", &remote_i32, 1, 2, 0, &mut rng, &opts);
        m2_no_fb.fallback = None;
        m2_no_fb.fallback_mode = None;
        m2_no_fb.fallback_after_ms = None;
        apply_non_fidelity_tuning(&mut m2_no_fb, &remote);
        assert_eq!(m2_no_fb.fallback_after_ms, Some(1_500));
        assert_eq!(m2_no_fb.fallback.as_ref().map(|f| f.mode), Some(4));

        // Mode 3 -> Mode 5 (150 sockets, immediate send sleep_before_ms == 0) at 1500ms.
        let mut m3 = build_mode_plan(3, "192.0.2.1", &remote_i32, 2, 1, 0, &mut rng, &opts);
        assert_eq!(m3.sleep_before_ms, PRE_SLEEP_MS);
        apply_non_fidelity_tuning(&mut m3, &remote);
        assert_eq!(m3.sleep_before_ms, 0);
        assert_eq!(m3.fallback_after_ms, Some(1_500));
        let fb5 = m3.fallback.as_ref().expect("mode 3 fallback to mode 5");
        assert_eq!(fb5.mode, 5);
        assert_eq!(fb5.socket_count, MODE_5_LOCAL_SOCKETS);
        assert_eq!(fb5.rotate_ms, NON_FIDELITY_MODE5_ROTATE_MS);
        assert_eq!(fb5.sleep_before_ms, 0);
        assert!(fb5.repost_ms >= SAFE_SPRAY_MODE_457_REPOST_MS);

        // Also when Mode 3 starts with fallback == None.
        let mut m3_no_fb = build_mode_plan(3, "192.0.2.1", &remote_i32, 2, 1, 0, &mut rng, &opts);
        m3_no_fb.fallback = None;
        m3_no_fb.fallback_mode = None;
        m3_no_fb.fallback_after_ms = None;
        apply_non_fidelity_tuning(&mut m3_no_fb, &remote);
        assert_eq!(m3_no_fb.fallback_after_ms, Some(1_500));
        let fb5_b = m3_no_fb.fallback.as_ref().expect("mode 3 synthesized fallback");
        assert_eq!(fb5_b.mode, 5);
        assert_eq!(fb5_b.socket_count, MODE_5_LOCAL_SOCKETS);
        assert_eq!(fb5_b.sleep_before_ms, 0);
    }

    #[test]
    fn mode789_non_fidelity_plans_use_safe_3s_repost_for_both_roles_and_mode6_fallback() {
        let remote = [("198.51.100.2".to_string(), 40000)];
        for mode in 7..=9 {
            for ice_role in [0, 1] {
                let mut rng = StdPortRng::from_seed(1234);
                let opts = PlanOptions {
                    ice_role: Some(ice_role),
                    ..PlanOptions::default()
                };
                let mut plan = build_mode_plan(
                    mode,
                    "192.0.2.1",
                    &[
                        ("198.51.100.2".to_string(), 40000),
                        ("198.51.100.2".to_string(), 40004),
                        ("198.51.100.2".to_string(), 40008),
                    ],
                    3,
                    3,
                    0,
                    &mut rng,
                    &opts,
                );
                assert_eq!(plan.repost_ms, RETRY_LONG_MS);
                apply_non_fidelity_tuning(&mut plan, &remote);
                apply_non_fidelity_mode789_role_tuning(&mut plan, &remote, ice_role, &mut rng);
                assert_eq!(
                    plan.repost_ms, SAFE_SPRAY_MODE_457_REPOST_MS,
                    "mode={mode} role={ice_role}"
                );
                assert!(plan.repost_ms <= 4_000);
            }
        }

        // Mode 6 in non-fidelity is unified onto the 200x8 centered engine with fallback cleared
        // so it never churns sockets at t=2s, while legacy build_mode_plan keeps its Mode 7 fallback.
        let mut rng = StdPortRng::from_seed(99);
        let opts = PlanOptions {
            ice_role: Some(0),
            ..PlanOptions::default()
        };
        let mut m6 = build_mode_plan(
            6,
            "192.0.2.1",
            &[
                ("198.51.100.2".to_string(), 40000),
                ("198.51.100.2".to_string(), 40004),
                ("198.51.100.2".to_string(), 40008),
            ],
            2,
            2,
            0,
            &mut rng,
            &opts,
        );
        let fb = m6.fallback.as_ref().expect("legacy mode 6 fallback");
        assert_eq!(fb.mode, 7);
        assert_eq!(fb.repost_ms, RETRY_LONG_MS);
        apply_non_fidelity_tuning(&mut m6, &remote);
        apply_non_fidelity_mode789_role_tuning(&mut m6, &remote, 0, &mut rng);
        assert!(m6.fallback.is_none());
        assert!(m6.fallback_after_ms.is_none());
        assert_eq!(m6.repost_ms, SAFE_SPRAY_MODE_457_REPOST_MS);
        assert_eq!(m6.socket_count, NON_FIDELITY_MODE9_RESPONDER_SOCKETS);
        assert_eq!(m6.rotate_ms, 0);
    }

    #[test]
    fn mode678_non_fidelity_unified_200x8_and_small_step_linear_probes() {
        let remote = vec![
            ("203.0.113.10".to_string(), 40000u16),
            ("203.0.113.10".to_string(), 40004u16),
            ("203.0.113.10".to_string(), 40008u16),
        ];
        let remote_i32: Vec<(String, i32)> =
            remote.iter().map(|(ip, p)| (ip.clone(), *p as i32)).collect();

        for mode in [6, 7, 8, 9] {
            // Initiator (controller)
            let mut rng = StdPortRng::from_seed(77);
            let opts = PlanOptions {
                ice_role: Some(1),
                ..PlanOptions::default()
            };
            let mut init_plan =
                build_mode_plan(mode, "192.0.2.1", &remote_i32, 2, 2, 0, &mut rng, &opts);
            apply_non_fidelity_tuning(&mut init_plan, &remote);
            apply_non_fidelity_mode789_role_tuning(&mut init_plan, &remote, 1, &mut rng);
            assert_eq!(init_plan.socket_count, NON_FIDELITY_MODE9_INITIATOR_SOCKETS);
            assert_eq!(init_plan.rotate_ms, 3_000);
            assert_eq!(init_plan.repost_ms, SAFE_SPRAY_MODE_457_REPOST_MS);
            if mode == 6 {
                assert!(init_plan.fallback.is_none());
                assert!(init_plan.fallback_after_ms.is_none());
            }

            // Responder (controlled)
            let mut rng_r = StdPortRng::from_seed(88);
            let opts_r = PlanOptions {
                ice_role: Some(0),
                ..PlanOptions::default()
            };
            let mut resp_plan =
                build_mode_plan(mode, "192.0.2.1", &remote_i32, 2, 2, 0, &mut rng_r, &opts_r);
            apply_non_fidelity_tuning(&mut resp_plan, &remote);
            apply_non_fidelity_mode789_role_tuning(&mut resp_plan, &remote, 0, &mut rng_r);
            assert_eq!(resp_plan.socket_count, NON_FIDELITY_MODE9_RESPONDER_SOCKETS);
            assert_eq!(resp_plan.rotate_ms, 0);
            assert_eq!(
                resp_plan.targets.len(),
                NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT
            );
            if mode == 6 {
                assert!(resp_plan.fallback.is_none());
                assert!(resp_plan.fallback_after_ms.is_none());
            }
        }

        // Small port_step (1..=8) on Mode 6 and Mode 8 prepends 8 linear Tier-1 probes.
        for mode in [6, 8] {
            let mut rng = StdPortRng::from_seed(101);
            let (targets, random_ports) =
                build_mode9_responder_targets_with_step(&remote, 0, mode, 4, &mut rng);
            assert_eq!(targets.len(), NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT);
            assert_eq!(
                random_ports.len(),
                NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT
                    - NON_FIDELITY_MODE9_RESPONDER_CLUSTER_PORTS
            );
            let expected_linear: Vec<(String, u16)> = (1..=8u16)
                .map(|k| ("203.0.113.10".to_string(), 40008 + k * 4))
                .collect();
            assert_eq!(
                &targets[..8],
                expected_linear.as_slice(),
                "mode={mode} small step=4 must prepend 8 linear probes at front of Tier 1"
            );
        }

        // Spurious large port_step = 33 must NOT prepend linear probes or skew centered window.
        let mut rng_spurious = StdPortRng::from_seed(202);
        let mut rng_base = StdPortRng::from_seed(202);
        let (spurious_targets, spurious_rand) =
            build_mode9_responder_targets_with_step(&remote, 0, 6, 33, &mut rng_spurious);
        let (base_targets, base_rand) =
            build_mode9_responder_targets_with_step(&remote, 0, 9, 0, &mut rng_base);
        assert_eq!(spurious_targets, base_targets);
        assert_eq!(spurious_rand, base_rand);
    }

    #[test]
    fn mode9_responder_tiered_targets_cover_stun_cluster_secondary_and_random_headroom() {
        let mut rng = StdPortRng::from_seed(2026);
        let remote = vec![
            ("203.0.113.10".to_string(), 15363u16),
            ("203.0.113.10".to_string(), 15558u16),
            ("203.0.113.10".to_string(), 60400u16),
            ("203.0.113.10".to_string(), 60608u16),
        ];
        let (targets, random_ports) = build_mode9_responder_targets_with_window(&remote, 256, &mut rng);
        assert_eq!(targets.len(), NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT);

        let unique: HashSet<(String, u16)> = targets.iter().cloned().collect();
        assert_eq!(unique.len(), NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT);

        // Tier 1: All observed STUN ports preserved.
        for &p in &[15363u16, 15558, 60400, 60608] {
            assert!(unique.contains(&("203.0.113.10".to_string(), p)));
        }

        // Tier 2 (2 distinct blocks: 15363..15558 center 15460, 60400..60608 center 60504):
        // budget 192 split fairly (~94 each), covering centered symmetric [center - 44 ..= center + 44]
        // on BOTH distant blocks.
        for center in [15460u16, 60504u16] {
            for port in (center - 44)..=(center + 44) {
                assert!(
                    unique.contains(&("203.0.113.10".to_string(), port)),
                    "missing multi-block centered clustered port {port} around center {center}"
                );
            }
        }

        // Tier 3: clustered prefix capped at 192 leaves 160 pure random ports in [1024..=65535].
        let non_random = targets.len() - random_ports.len();
        assert_eq!(non_random, NON_FIDELITY_MODE9_RESPONDER_CLUSTER_PORTS);
        assert_eq!(
            random_ports.len(),
            NON_FIDELITY_MODE9_RESPONDER_TARGET_COUNT - NON_FIDELITY_MODE9_RESPONDER_CLUSTER_PORTS
        );
        assert!(random_ports.iter().all(|&p| p >= 1024));
    }

    #[test]
    fn mode9_extract_distinct_port_block_anchors_groups_nearby_ports_and_preserves_distant_blocks() {
        let remote = vec![
            ("192.168.1.20".to_string(), 50001u16),
            ("203.0.113.10".to_string(), 15363u16),
            ("203.0.113.10".to_string(), 15450u16),
            ("203.0.113.10".to_string(), 15558u16),
            ("203.0.113.10".to_string(), 60400u16),
            ("203.0.113.10".to_string(), 60608u16),
        ];
        let blocks =
            extract_distinct_port_blocks(&remote, NON_FIDELITY_MODE9_MAX_PORT_BLOCKS);
        assert_eq!(
            blocks,
            vec![
                ("203.0.113.10".to_string(), 60400u16, 60608u16),
                ("203.0.113.10".to_string(), 15363u16, 15558u16),
            ]
        );
        let anchors =
            extract_distinct_port_block_anchors(&remote, NON_FIDELITY_MODE9_MAX_PORT_BLOCKS);
        assert_eq!(
            anchors,
            vec![
                ("203.0.113.10".to_string(), 60608u16),
                ("203.0.113.10".to_string(), 15558u16),
            ]
        );

        let selected = select_mode9_initiator_targets(&remote);
        assert_eq!(selected.len(), NON_FIDELITY_MODE9_MAX_INITIATOR_TARGETS);
        assert!(selected.contains(&("203.0.113.10".to_string(), 60608)));
        assert!(selected.contains(&("203.0.113.10".to_string(), 15558)));
        assert!(!selected.iter().any(|(ip, _)| ip == "192.168.1.20"));
    }

    #[test]
    fn mode9_fidelity_plan_remains_unchanged() {
        let mut rng = StdPortRng::from_seed(55);
        let opts = PlanOptions {
            ice_role: Some(1),
            ..PlanOptions::default()
        };
        let plan = build_mode_plan(
            9,
            "192.0.2.1",
            &[("203.0.113.10".to_string(), 58890)],
            3,
            3,
            0,
            &mut rng,
            &opts,
        );
        assert_eq!(plan.mode, 9);
        assert_eq!(plan.socket_count, 0);
        assert_eq!(plan.rotate_ms, 0);
        assert_eq!(plan.repost_ms, RETRY_LONG_MS);
        assert_eq!(plan.targets.len(), MODE_7_RANDOM_COUNT);
    }
}
