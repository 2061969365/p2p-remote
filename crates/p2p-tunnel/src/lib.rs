//! Encrypted multiplexed UDP tunnel for zero-relay direct forwarding.
//!
//! Modules:
//! - `crypto`: PSK-authenticated X25519 + HKDF + ChaCha20-Poly1305 AEAD and anti-replay
//! - `frame`: Wire framing for handshake, reliable TCP mux streams, UDP datagrams, and heartbeats
//! - `transport`: `TunnelTransport` trait, `UdpTransport`, and fault-injecting `InMemoryTransport`
//! - `session`: Encrypted session state machine, reliable TCP mux, zero-HoL UDP, keepalive & rebind
//! - `forward`: Transparent host and guest local TCP/UDP port forwarders

/// Package version for diagnostics and FFI reporting.
pub const CRATE_VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod crypto;
pub mod forward;
pub mod frame;
pub mod session;
pub mod transport;

pub use crypto::{decode_psk_base64, generate_psk_base64};
pub use forward::{
    parse_forward_spec, run_guest_forwarder, run_host_forwarder, ForwardProto, ForwardRule,
};
pub use session::{
    IncomingStreamEvent, TunnelConfig, TunnelError, TunnelSession, TunnelStats, TunnelTcpReadHalf,
    TunnelTcpStream, TunnelTcpWriteHalf,
};
pub use transport::{
    in_memory_pair, tune_udp_socket_buffers, FaultConfig, InMemoryTransport, TunnelTransport,
    UdpTransport,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_non_empty() {
        assert!(!CRATE_VERSION.is_empty());
    }
}
