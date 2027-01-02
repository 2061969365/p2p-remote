//! Lightweight RFC 5389 UDP STUN Binding responder (zero data relay).
//!
//! Only echoes the requester's observed UDP `SocketAddr` inside `XOR-MAPPED-ADDRESS`
//! (`0x0020`) in response to valid STUN Binding Requests (`0x0001`). All non-STUN
//! packets are silently dropped.

use std::net::{SocketAddr, SocketAddrV4, SocketAddrV6};
use std::time::{Duration, Instant};

use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;
use tokio::sync::oneshot;
use tracing::{debug, warn};

pub const STUN_MAGIC_COOKIE: u32 = 0x2112_A442;
pub const STUN_BINDING_REQUEST: u16 = 0x0001;
pub const STUN_BINDING_SUCCESS_RESPONSE: u16 = 0x0101;
pub const STUN_ATTR_XOR_MAPPED_ADDRESS: u16 = 0x0020;

const STUN_HEADER_LEN: usize = 20;
const FAMILY_IPV4: u8 = 0x01;
const FAMILY_IPV6: u8 = 0x02;
const MAX_UDP_PAYLOAD: usize = 65_536;
const RECV_WARN_INTERVAL: Duration = Duration::from_secs(1);

struct WarnThrottle {
    interval: Duration,
    last: Option<Instant>,
}

impl WarnThrottle {
    fn new(interval: Duration) -> Self {
        Self {
            interval,
            last: None,
        }
    }

    fn allow(&mut self, now: Instant) -> bool {
        match self.last {
            Some(last) if now.saturating_duration_since(last) < self.interval => false,
            _ => {
                self.last = Some(now);
                true
            }
        }
    }
}

/// Validates an incoming RFC 5389 Binding Request and writes a Binding Success Response
/// (`XOR-MAPPED-ADDRESS`) into `out`, returning the encoded byte length.
pub fn build_binding_response(req: &[u8], peer: SocketAddr, out: &mut [u8; 44]) -> Option<usize> {
    if req.len() < STUN_HEADER_LEN {
        return None;
    }
    let msg_type = u16::from_be_bytes([req[0], req[1]]);
    if msg_type != STUN_BINDING_REQUEST {
        return None;
    }
    let msg_len = u16::from_be_bytes([req[2], req[3]]) as usize;
    if !msg_len.is_multiple_of(4) || STUN_HEADER_LEN.saturating_add(msg_len) > req.len() {
        return None;
    }
    let cookie = u32::from_be_bytes([req[4], req[5], req[6], req[7]]);
    if cookie != STUN_MAGIC_COOKIE {
        return None;
    }

    let txid = &req[8..20];
    let normalized_peer = match peer {
        SocketAddr::V6(v6) => match v6.ip().to_ipv4_mapped() {
            Some(v4) => SocketAddr::V4(SocketAddrV4::new(v4, v6.port())),
            None => SocketAddr::V6(v6),
        },
        v4 => v4,
    };

    let cookie_bytes = STUN_MAGIC_COOKIE.to_be_bytes();
    let xport = (normalized_peer.port() ^ ((STUN_MAGIC_COOKIE >> 16) as u16)).to_be_bytes();

    out[0..2].copy_from_slice(&STUN_BINDING_SUCCESS_RESPONSE.to_be_bytes());
    out[4..8].copy_from_slice(&cookie_bytes);
    out[8..20].copy_from_slice(txid);
    out[20..22].copy_from_slice(&STUN_ATTR_XOR_MAPPED_ADDRESS.to_be_bytes());

    match normalized_peer {
        SocketAddr::V4(v4) => {
            out[2..4].copy_from_slice(&12u16.to_be_bytes());
            out[22..24].copy_from_slice(&8u16.to_be_bytes());
            out[24] = 0x00;
            out[25] = FAMILY_IPV4;
            out[26..28].copy_from_slice(&xport);
            let ip = v4.ip().octets();
            for i in 0..4 {
                out[28 + i] = ip[i] ^ cookie_bytes[i];
            }
            Some(32)
        }
        SocketAddr::V6(v6) => {
            out[2..4].copy_from_slice(&24u16.to_be_bytes());
            out[22..24].copy_from_slice(&20u16.to_be_bytes());
            out[24] = 0x00;
            out[25] = FAMILY_IPV6;
            out[26..28].copy_from_slice(&xport);
            let ip = v6.ip().octets();
            for i in 0..4 {
                out[28 + i] = ip[i] ^ cookie_bytes[i];
            }
            for i in 0..12 {
                out[32 + i] = ip[4 + i] ^ txid[i];
            }
            Some(44)
        }
    }
}

/// Binds an IPv6-only (`IPV6_V6ONLY = true`) UDP socket so an IPv6 STUN listener
/// can coexist cleanly alongside an IPv4 STUN listener on the same port.
pub fn bind_ipv6_only_udp(addr: SocketAddrV6) -> std::io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_only_v6(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&SocketAddr::V6(addr).into())?;
    let std_sock: std::net::UdpSocket = socket.into();
    UdpSocket::from_std(std_sock)
}

/// Runs the zero-relay UDP STUN Binding responder until `shutdown` fires.
pub async fn serve_stun(socket: UdpSocket, mut shutdown: oneshot::Receiver<()>) {
    // Full UDP payload capacity avoids Windows WSAEMSGSIZE/truncation errors on
    // oversized garbage datagrams; log throttling below is a second safety net.
    let mut buf = vec![0u8; MAX_UDP_PAYLOAD];
    let mut resp = [0u8; 44];
    let mut recv_warn = WarnThrottle::new(RECV_WARN_INTERVAL);

    loop {
        tokio::select! {
            biased;
            _ = &mut shutdown => break,
            recv = socket.recv_from(&mut buf) => match recv {
                Ok((n, peer)) => {
                    if let Some(len) = build_binding_response(&buf[..n], peer, &mut resp) {
                        if let Err(err) = socket.send_to(&resp[..len], peer).await {
                            debug!(%peer, error = %err, "stun send_to failed");
                        }
                    }
                }
                Err(err) => {
                    // Windows can emit WSAECONNRESET on UDP recv_from; keep serving.
                    if recv_warn.allow(Instant::now()) {
                        warn!(error = %err, "stun recv_from error");
                    } else {
                        debug!(error = %err, "stun recv_from error (throttled)");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use std::time::Duration;

    use super::*;

    fn decode_xor_mapped_response(pkt: &[u8], expected_txid: &[u8; 12]) -> Option<SocketAddr> {
        if pkt.len() < STUN_HEADER_LEN {
            return None;
        }
        if u16::from_be_bytes([pkt[0], pkt[1]]) != STUN_BINDING_SUCCESS_RESPONSE {
            return None;
        }
        if u32::from_be_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]) != STUN_MAGIC_COOKIE {
            return None;
        }
        if &pkt[8..20] != expected_txid {
            return None;
        }
        let msg_len = u16::from_be_bytes([pkt[2], pkt[3]]) as usize;
        if pkt.len() < STUN_HEADER_LEN + msg_len || msg_len < 12 {
            return None;
        }
        let attr_type = u16::from_be_bytes([pkt[20], pkt[21]]);
        let attr_len = u16::from_be_bytes([pkt[22], pkt[23]]) as usize;
        if attr_type != STUN_ATTR_XOR_MAPPED_ADDRESS || pkt.len() < 24 + attr_len {
            return None;
        }
        let cookie_bytes = STUN_MAGIC_COOKIE.to_be_bytes();
        let port = u16::from_be_bytes([pkt[26], pkt[27]]) ^ ((STUN_MAGIC_COOKIE >> 16) as u16);
        match pkt[25] {
            FAMILY_IPV4 if attr_len == 8 => {
                let mut octets = [0u8; 4];
                for i in 0..4 {
                    octets[i] = pkt[28 + i] ^ cookie_bytes[i];
                }
                Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::from(octets)), port))
            }
            FAMILY_IPV6 if attr_len == 20 => {
                let mut octets = [0u8; 16];
                for i in 0..4 {
                    octets[i] = pkt[28 + i] ^ cookie_bytes[i];
                }
                for i in 0..12 {
                    octets[4 + i] = pkt[32 + i] ^ expected_txid[i];
                }
                Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(octets)), port))
            }
            _ => None,
        }
    }

    fn build_binding_request(txid: &[u8; 12]) -> [u8; 20] {
        let mut req = [0u8; 20];
        req[0..2].copy_from_slice(&STUN_BINDING_REQUEST.to_be_bytes());
        req[2..4].copy_from_slice(&0u16.to_be_bytes());
        req[4..8].copy_from_slice(&STUN_MAGIC_COOKIE.to_be_bytes());
        req[8..20].copy_from_slice(txid);
        req
    }

    #[tokio::test]
    async fn stun_loopback_udp_echoes_exact_mapped_socket_addr() {
        let server_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server_sock.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let server_task = tokio::spawn(serve_stun(server_sock, shutdown_rx));

        let client_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let client_addr = client_sock.local_addr().unwrap();
        let txid = [
            0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC,
        ];
        let req = build_binding_request(&txid);

        // Non-STUN garbage must be ignored without crashing or echoing.
        client_sock
            .send_to(b"hello-not-stun", server_addr)
            .await
            .unwrap();
        client_sock.send_to(&req, server_addr).await.unwrap();

        let mut buf = [0u8; 128];
        let (n, from) =
            tokio::time::timeout(Duration::from_secs(2), client_sock.recv_from(&mut buf))
                .await
                .expect("stun timeout")
                .expect("recv_from");
        assert_eq!(from, server_addr);
        let mapped = decode_xor_mapped_response(&buf[..n], &txid).expect("valid STUN response");
        assert_eq!(mapped, client_addr);

        let _ = shutdown_tx.send(());
        let _ = server_task.await;
    }

    #[test]
    fn build_binding_response_supports_ipv6_and_rejects_invalid() {
        let txid = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12];
        let req = build_binding_request(&txid);
        let peer: SocketAddr = "[2001:db8::42]:54321".parse().unwrap();
        let mut out = [0u8; 44];
        let len = build_binding_response(&req, peer, &mut out).unwrap();
        assert_eq!(len, 44);
        assert_eq!(decode_xor_mapped_response(&out[..len], &txid), Some(peer));

        // Wrong magic cookie rejected.
        let mut bad = req;
        bad[4] = 0x00;
        assert!(build_binding_response(&bad, peer, &mut out).is_none());

        // Short packet rejected.
        assert!(build_binding_response(&req[..19], peer, &mut out).is_none());
    }

    #[test]
    fn recv_warn_throttle_limits_bursts_to_one_per_second() {
        let mut throttle = WarnThrottle::new(RECV_WARN_INTERVAL);
        let start = Instant::now();
        let emitted = (0..300).filter(|_| throttle.allow(start)).count();
        assert_eq!(emitted, 1);
        assert!(!throttle.allow(start + Duration::from_millis(999)));
        assert!(throttle.allow(start + Duration::from_secs(1)));
        assert!(!throttle.allow(start + Duration::from_millis(1500)));
    }

    #[tokio::test]
    async fn oversized_garbage_does_not_break_stun_loop() {
        let server_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let server_addr = server_sock.local_addr().unwrap();
        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let server_task = tokio::spawn(serve_stun(server_sock, shutdown_rx));

        let client_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let garbage = vec![0xA5u8; 60_000];
        client_sock.send_to(&garbage, server_addr).await.unwrap();

        let txid = [9u8; 12];
        let req = build_binding_request(&txid);
        client_sock.send_to(&req, server_addr).await.unwrap();
        let mut buf = [0u8; 128];
        let (n, from) =
            tokio::time::timeout(Duration::from_secs(2), client_sock.recv_from(&mut buf))
                .await
                .expect("stun timeout after garbage")
                .expect("recv_from");
        assert_eq!(from, server_addr);
        assert!(decode_xor_mapped_response(&buf[..n], &txid).is_some());

        let _ = shutdown_tx.send(());
        let _ = server_task.await;
    }

    #[tokio::test]
    async fn ipv6_only_udp_bind_serves_stun_binding_response() {
        let bind_addr: SocketAddrV6 = "[::1]:0".parse().unwrap();
        let Ok(server_sock) = bind_ipv6_only_udp(bind_addr) else {
            // Skip cleanly on hosts without IPv6 loopback enabled.
            return;
        };
        let server_addr = server_sock.local_addr().unwrap();
        assert!(server_addr.is_ipv6());

        let (shutdown_tx, shutdown_rx) = oneshot::channel();
        let server_task = tokio::spawn(serve_stun(server_sock, shutdown_rx));

        let client_sock = bind_ipv6_only_udp(bind_addr).expect("bind ipv6 client");
        let client_addr = client_sock.local_addr().unwrap();
        let txid = [0x42u8; 12];
        let req = build_binding_request(&txid);
        client_sock.send_to(&req, server_addr).await.unwrap();

        let mut buf = [0u8; 128];
        let (n, from) =
            tokio::time::timeout(Duration::from_secs(2), client_sock.recv_from(&mut buf))
                .await
                .expect("ipv6 stun timeout")
                .expect("recv_from");
        assert_eq!(from, server_addr);
        assert_eq!(
            decode_xor_mapped_response(&buf[..n], &txid),
            Some(client_addr)
        );

        let _ = shutdown_tx.send(());
        let _ = server_task.await;
    }
}
