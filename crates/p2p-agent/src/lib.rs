//! Multi-session headless node agent for `p2p-remote`.

pub mod config;
pub mod discovery;
pub mod local_api;
pub mod session_manager;
pub mod updater;
pub mod warm_pool;
pub mod ws_client;

pub use config::AgentConfig;
pub use discovery::{
    discover_candidates, discover_candidates_with_options, discover_global_ipv6, discover_ipv4_nat,
    is_loopback_controller, resolve_socket_public_addr, DiscoveredCandidates,
};
pub use local_api::{build_local_api_router, LocalApiState};
pub use session_manager::{AgentError, PeerSessionEntry, SessionManager};
pub use warm_pool::{WarmUdpEntry, WarmUdpPool, WARM_POOL_CAPACITY, WARM_POOL_KEEPALIVE_INTERVAL};
pub use ws_client::{run_controller_client, ControllerHandle};
