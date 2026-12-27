//! Protocol constants ported verbatim from `p2p-repro/punch/constants.py`.

// --- 4-byte UDP hole-punch packet magic ---
pub const REQUEST_MAGIC: [u8; 4] = [0x05, 0x84, 0x95, 0x04];
pub const RESPONSE_MAGIC: [u8; 4] = [0xFE, 0x73, 0xA4, 0xC6];
pub const MAGIC_LEN: usize = 4;

// --- NAT classification enum values ---
pub const NAT_NONE: i32 = 0;
pub const NAT_CONE: i32 = 1;
pub const NAT_LINEAR_SYMMETRIC: i32 = 2;
pub const NAT_RANDOM_SYMMETRIC: i32 = 3;
pub const NAT_UNCLASSIFIED: i32 = 4;

/// Human-readable NAT name matching `vectors.json["constants"]["nat_types"]`.
pub fn nat_name(nat: i32) -> &'static str {
    match nat {
        NAT_NONE => "none",
        NAT_CONE => "Cone",
        NAT_LINEAR_SYMMETRIC => "LinearSymmeric",
        NAT_RANDOM_SYMMETRIC => "RandomSymmeric",
        NAT_UNCLASSIFIED => "unclassified",
        _ => "unknown",
    }
}

// --- Role mapping ---
pub const ROLE_CONTROLLER: i32 = 1;
pub const ROLE_CONTROLLED: i32 = 0;

/// Maps role string (`"controller"` -> `1`, anything else -> `0`).
pub fn role_to_ice_role(role: &str) -> i32 {
    if role == "controller" {
        ROLE_CONTROLLER
    } else {
        ROLE_CONTROLLED
    }
}

// --- Firewall probe targets & error codes ---
pub const FIREWALL_TARGETS: &[(&str, u16)] = &[("119.29.29.29", 53), ("223.5.5.5", 53)];
pub const FIREWALL_ERRNOS_WIN32: &[i32] = &[10054, 10060, 10061];
pub const FIREWALL_ERRNOS_POSIX: &[i32] = &[104, 110, 111];

// --- STUN servers ---
pub const DEFAULT_STUN_SERVERS: &[&str] = &[
    "stun.cloudflare.com:3478",
    "stun1.cloudflare.com:3478",
    "stun.l.google.com:19302",
    "stun1.l.google.com:19302",
];

pub const MULTI_STUN_SERVERS: &[&str] = &[
    "stun.cloudflare.com:3478",
    "stun.l.google.com:19302",
    "stun1.l.google.com:19302",
    "stun2.l.google.com:19302",
    "stun3.l.google.com:19302",
];

/// Domestic China-reachable STUN servers prioritized for concurrent IPv4 discovery.
/// `DEFAULT_STUN_SERVERS` and `MULTI_STUN_SERVERS` above remain unchanged for golden-vector parity.
pub const DOMESTIC_STUN_SERVERS: &[&str] = &[
    "stun.miwifi.com:3478",
    "stun.qq.com:3478",
    "stun.chat.bilibili.com:3478",
    "stun.cloudflare.com:3478",
    "stun.hot-chilli.net:3478",
];

// --- Timing constants (milliseconds) ---
pub const START_DELAY_MS: u64 = 5_000;
pub const ROUND_PERIOD_MS: u64 = 20_000;
pub const FIREWALL_DELAY_MS: u64 = 10_000;
pub const FIREWALL_TIMEOUT_MS: u64 = 5_000;
pub const RETRY_SHORT_MS: u64 = 5_000;
pub const RETRY_LONG_MS: u64 = 120_000;
pub const RETRY_INITIAL_MS: u64 = 5_000;
pub const RESEND_MS: u64 = 10;
pub const PRE_SLEEP_MS: u64 = 2_000;
pub const MODE2_FALLBACK_MS: u64 = 5_000;
pub const MODE2_FALLBACK_COUNT: usize = 500;
pub const MODE2_FALLBACK_RETRY_MS: u64 = 180_000;
pub const MODE3_FALLBACK_MS: u64 = 5_000;
pub const MODE3_FALLBACK_COUNT: usize = 150;
pub const MODE3_FALLBACK_RETRY_MS: u64 = 15_000;
pub const MODE4_RETRY_MS: u64 = 60_000;
pub const MODE5_RETRY_MS: u64 = 6_000;
pub const MODE6_FALLBACK_MS: u64 = 5_000;
pub const MODE7_RETRY_MS: u64 = 60_000;
pub const DEFAULT_CONE_TO_RANDOM_RETRY_MS: u64 = 10_000;
pub const DEFAULT_RANDOM_TO_CONE_RETRY_MS: u64 = 20_000;

// --- Mode socket / port counts ---
pub const MODE_01_CONE_COUNT: usize = 250;
pub const MODE_1_LOCAL_SOCKETS: usize = 300;
pub const MODE_2_LINEAR_COUNT: usize = 50;
pub const MODE_4_RANDOM_COUNT: usize = 500;
pub const MODE_5_LOCAL_SOCKETS: usize = 150;
pub const MODE_6_LOCAL_SOCKETS: usize = 30;
pub const MODE_7_RANDOM_COUNT: usize = 100;

/// Looks up a timeout or count value by its exact key in `vectors.json["constants"]["timeouts_ms"]`.
pub fn timeout_ms(key: &str) -> Option<u64> {
    match key {
        "round_period" => Some(ROUND_PERIOD_MS),
        "firewall_delay" => Some(FIREWALL_DELAY_MS),
        "firewall_timeout" => Some(FIREWALL_TIMEOUT_MS),
        "retry_short" => Some(RETRY_SHORT_MS),
        "retry_long" => Some(RETRY_LONG_MS),
        "retry_initial" => Some(RETRY_INITIAL_MS),
        "resend" => Some(RESEND_MS),
        "start_delay" => Some(START_DELAY_MS),
        "pre_sleep" => Some(PRE_SLEEP_MS),
        "mode2_fallback" => Some(MODE2_FALLBACK_MS),
        "mode2_fallback_count" => Some(MODE2_FALLBACK_COUNT as u64),
        "mode2_fallback_retry" => Some(MODE2_FALLBACK_RETRY_MS),
        "mode3_fallback" => Some(MODE3_FALLBACK_MS),
        "mode3_fallback_count" => Some(MODE3_FALLBACK_COUNT as u64),
        "mode3_fallback_retry" => Some(MODE3_FALLBACK_RETRY_MS),
        "mode4_retry" => Some(MODE4_RETRY_MS),
        "mode5_retry" => Some(MODE5_RETRY_MS),
        "mode6_fallback" => Some(MODE6_FALLBACK_MS),
        "mode7_retry" => Some(MODE7_RETRY_MS),
        "default_cone_to_random_retry" => Some(DEFAULT_CONE_TO_RANDOM_RETRY_MS),
        "default_random_to_cone_retry" => Some(DEFAULT_RANDOM_TO_CONE_RETRY_MS),
        "mode_2_linear_count" => Some(MODE_2_LINEAR_COUNT as u64),
        "mode_01_cone_count" => Some(MODE_01_CONE_COUNT as u64),
        "mode_1_local_sockets" => Some(MODE_1_LOCAL_SOCKETS as u64),
        "mode_4_random_count" => Some(MODE_4_RANDOM_COUNT as u64),
        "mode_5_local_sockets" => Some(MODE_5_LOCAL_SOCKETS as u64),
        "mode_6_local_sockets" => Some(MODE_6_LOCAL_SOCKETS as u64),
        "mode_7_random_count" => Some(MODE_7_RANDOM_COUNT as u64),
        _ => None,
    }
}
