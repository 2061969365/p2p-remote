//! Zero-relay direct P2P hole-punching core.
//!
//! Modules:
//! - `constants`: Protocol constants, NAT/mode enums, timeouts
//! - `magic`: 4-byte punch request/response magic helpers
//! - `nat`: NAT classification and multi-STUN mapping analysis
//! - `modes`: Hole-punching modes (0-10), port prediction, and plan building
//! - `firewall`: Optional TCP connect firewall probe (off by default)
//! - `stun`: STUN / multi-STUN probing and NAT mapping classification (EIM/EDM)
//! - `signaling`: HTTP signaling client (metadata/candidates only, zero data relay)
//! - `engine`: Async direct UDP hole-punching engine and candidate learning
//! - `quality`: `UUPQ` direct-UDP quality probe and 60fps RS-FEC frame loss analysis

/// Package version for diagnostics and FFI reporting.
pub const CRATE_VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod constants;
pub mod engine;
pub mod firewall;
pub mod magic;
pub mod modes;
pub mod nat;
pub mod quality;
pub mod signaling;
pub mod stun;

pub use engine::{EstablishedPair, PunchConfig, PunchEngine, PunchResult, PunchStats};
pub use modes::{build_mode_plan, select_mode, ModePlan, PlanOptions};
pub use nat::{classify_candidates, classify_nat_with_multi_stun};
pub use quality::{
    run_quality_probe, FecFrameSummary, QualityConfig, QualityResult, QualityRole, StabilityBucket,
};
pub use signaling::SignalingClient;
pub use stun::NatProbeSummary;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_non_empty() {
        assert!(!CRATE_VERSION.is_empty());
    }
}
