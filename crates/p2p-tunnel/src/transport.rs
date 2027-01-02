//! Abstract tunnel transport with multi-socket UDP support and deterministic
//! fault-injecting in-memory transport for unit/integration testing.

use std::future::Future;
use std::io::{Error, ErrorKind, Result as IoResult};
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::task::{Context, Poll};
use std::time::Duration;

use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};
use tokio::io::ReadBuf;
use tokio::net::UdpSocket;
use tokio::sync::{mpsc, Mutex};

/// Boxed `Send` future used for dyn-compatible `TunnelTransport` methods
/// without requiring the `async-trait` proc macro crate.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Datagram payload paired with its optional source address and transport pair index.
pub type RecvPacketWithPair = (Vec<u8>, Option<SocketAddr>, Option<usize>);

/// Datagram transport backing a `TunnelSession`.
pub trait TunnelTransport: Send + Sync {
    /// Send a packet to the currently active peer address.
    fn send<'a>(&'a self, data: &'a [u8]) -> BoxFuture<'a, IoResult<()>>;

    /// Receive the next packet along with its source address (if available).
    fn recv<'a>(&'a self) -> BoxFuture<'a, IoResult<(Vec<u8>, Option<SocketAddr>)>>;

    /// Send a packet to an explicit destination address (defaults to `send`).
    fn send_to<'a>(&'a self, data: &'a [u8], _addr: SocketAddr) -> BoxFuture<'a, IoResult<()>> {
        self.send(data)
    }

    /// Send a packet across all underlying `(socket, peer)` pairs (defaults to `send`).
    fn send_all_pairs<'a>(&'a self, data: &'a [u8]) -> BoxFuture<'a, IoResult<()>> {
        self.send(data)
    }

    /// Receive the next packet along with its source address and receiving pair index.
    fn recv_with_pair<'a>(&'a self) -> BoxFuture<'a, IoResult<RecvPacketWithPair>> {
        Box::pin(async move {
            let (data, addr) = self.recv().await?;
            Ok((data, addr, None))
        })
    }

    /// Send a packet to `addr` via the specified pair index (if supported).
    fn send_to_pair<'a>(
        &'a self,
        data: &'a [u8],
        addr: SocketAddr,
        _pair_idx: Option<usize>,
    ) -> BoxFuture<'a, IoResult<()>> {
        self.send_to(data, addr)
    }

    /// Lock the active transport pair to `(pair_idx, addr)` after handshake confirmation.
    fn lock_pair(&self, _pair_idx: Option<usize>, addr: SocketAddr) {
        self.set_peer_addr(addr);
    }

    /// Return the currently active peer address, if known.
    fn peer_addr(&self) -> Option<SocketAddr> {
        None
    }

    /// Update the active peer address after authenticated address migration.
    fn set_peer_addr(&self, _addr: SocketAddr) {}
}

fn is_transient_udp_err(err: &Error) -> bool {
    matches!(
        err.kind(),
        ErrorKind::ConnectionReset
            | ErrorKind::ConnectionRefused
            | ErrorKind::ConnectionAborted
            | ErrorKind::TimedOut
            | ErrorKind::WouldBlock
            | ErrorKind::Interrupted
    ) || err.raw_os_error() == Some(10054)
}

/// Best-effort tuning of UDP socket receive and send buffer sizes.
/// Tries progressively smaller buffer sizes and stops on the first `Ok`,
/// never returning an error.
pub fn tune_udp_socket_buffers(sock: &UdpSocket) {
    let sock_ref = socket2::SockRef::from(sock);
    for &size in &[4 * 1024 * 1024, 2 * 1024 * 1024, 1024 * 1024] {
        if sock_ref.set_recv_buffer_size(size).is_ok() {
            break;
        }
    }
    // Keep SO_SNDBUF bounded (512 KiB -> 256 KiB -> 128 KiB) to prevent
    // multi-hundred-ms kernel TX bufferbloat during high-bitrate video bursts.
    for &size in &[512 * 1024, 256 * 1024, 128 * 1024] {
        if sock_ref.set_send_buffer_size(size).is_ok() {
            break;
        }
    }
}

/// UDP transport reusing punched `(socket, peer)` pairs with multi-socket receive
/// and authenticated peer address migration.
pub struct UdpTransport {
    pairs: Vec<(Arc<UdpSocket>, SocketAddr)>,
    active: RwLock<(usize, SocketAddr)>,
    recv_buf: Mutex<Vec<u8>>,
}

impl UdpTransport {
    /// Wrap one or more `(UdpSocket, peer_addr)` pairs produced by hole punching.
    pub fn new(pairs: Vec<(Arc<UdpSocket>, SocketAddr)>) -> IoResult<Self> {
        let Some((_, first_peer)) = pairs.first() else {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "UdpTransport requires at least one socket pair",
            ));
        };
        for (sock, _) in &pairs {
            tune_udp_socket_buffers(sock);
        }
        let active = (0, *first_peer);
        Ok(Self {
            pairs,
            active: RwLock::new(active),
            recv_buf: Mutex::new(vec![0u8; 65536]),
        })
    }

    /// Convenience constructor for a single `(socket, peer)` pair.
    pub fn single(sock: Arc<UdpSocket>, peer: SocketAddr) -> Self {
        tune_udp_socket_buffers(&sock);
        Self {
            pairs: vec![(sock, peer)],
            active: RwLock::new((0, peer)),
            recv_buf: Mutex::new(vec![0u8; 65536]),
        }
    }

    /// Number of underlying UDP sockets.
    pub fn socket_count(&self) -> usize {
        self.pairs.len()
    }

    fn poll_recv_any(
        &self,
        cx: &mut Context<'_>,
        buf: &mut [u8],
    ) -> Poll<IoResult<(usize, SocketAddr, usize)>> {
        for (idx, (sock, _)) in self.pairs.iter().enumerate() {
            loop {
                let mut read_buf = ReadBuf::new(buf);
                match sock.poll_recv_from(cx, &mut read_buf) {
                    Poll::Ready(Ok(addr)) => {
                        let n = read_buf.filled().len();
                        return Poll::Ready(Ok((n, addr, idx)));
                    }
                    Poll::Ready(Err(e)) if is_transient_udp_err(&e) => continue,
                    Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                    Poll::Pending => break,
                }
            }
        }
        Poll::Pending
    }
}

impl TunnelTransport for UdpTransport {
    fn send<'a>(&'a self, data: &'a [u8]) -> BoxFuture<'a, IoResult<()>> {
        Box::pin(async move {
            let (idx, addr) = *self.active.read().expect("active lock poisoned");
            let sock = &self.pairs[idx].0;
            sock.send_to(data, addr).await?;
            Ok(())
        })
    }

    fn recv<'a>(&'a self) -> BoxFuture<'a, IoResult<(Vec<u8>, Option<SocketAddr>)>> {
        Box::pin(async move {
            let mut buf = self.recv_buf.lock().await;
            loop {
                match std::future::poll_fn(|cx| self.poll_recv_any(cx, &mut buf)).await {
                    Ok((n, addr, _idx)) => {
                        return Ok((buf[..n].to_vec(), Some(addr)));
                    }
                    Err(e) if is_transient_udp_err(&e) => continue,
                    Err(e) => return Err(e),
                }
            }
        })
    }

    fn recv_with_pair<'a>(&'a self) -> BoxFuture<'a, IoResult<RecvPacketWithPair>> {
        Box::pin(async move {
            let mut buf = self.recv_buf.lock().await;
            loop {
                match std::future::poll_fn(|cx| self.poll_recv_any(cx, &mut buf)).await {
                    Ok((n, addr, idx)) => {
                        return Ok((buf[..n].to_vec(), Some(addr), Some(idx)));
                    }
                    Err(e) if is_transient_udp_err(&e) => continue,
                    Err(e) => return Err(e),
                }
            }
        })
    }

    fn send_to<'a>(&'a self, data: &'a [u8], addr: SocketAddr) -> BoxFuture<'a, IoResult<()>> {
        Box::pin(async move {
            let (idx, _) = *self.active.read().expect("active lock poisoned");
            let sock = &self.pairs[idx].0;
            sock.send_to(data, addr).await?;
            Ok(())
        })
    }

    fn send_all_pairs<'a>(&'a self, data: &'a [u8]) -> BoxFuture<'a, IoResult<()>> {
        Box::pin(async move {
            let mut sent_any = false;
            let mut last_err = None;
            for (sock, peer) in &self.pairs {
                match sock.send_to(data, *peer).await {
                    Ok(_) => sent_any = true,
                    Err(e) => last_err = Some(e),
                }
            }
            if sent_any {
                Ok(())
            } else if let Some(err) = last_err {
                Err(err)
            } else {
                Ok(())
            }
        })
    }

    fn send_to_pair<'a>(
        &'a self,
        data: &'a [u8],
        addr: SocketAddr,
        pair_idx: Option<usize>,
    ) -> BoxFuture<'a, IoResult<()>> {
        Box::pin(async move {
            let idx = match pair_idx {
                Some(i) if i < self.pairs.len() => i,
                _ => self.active.read().expect("active lock poisoned").0,
            };
            let sock = &self.pairs[idx].0;
            sock.send_to(data, addr).await?;
            Ok(())
        })
    }

    fn lock_pair(&self, pair_idx: Option<usize>, addr: SocketAddr) {
        let mut guard = self.active.write().expect("active lock poisoned");
        if let Some(i) = pair_idx {
            if i < self.pairs.len() {
                guard.0 = i;
            }
        }
        guard.1 = addr;
    }

    fn peer_addr(&self) -> Option<SocketAddr> {
        Some(self.active.read().expect("active lock poisoned").1)
    }

    fn set_peer_addr(&self, addr: SocketAddr) {
        let mut guard = self.active.write().expect("active lock poisoned");
        guard.1 = addr;
    }
}

/// Deterministic fault-injection parameters for `InMemoryTransport`.
#[derive(Debug, Clone, Default)]
pub struct FaultConfig {
    pub loss_rate: f64,
    pub reorder_rate: f64,
    pub dup_rate: f64,
    pub delay_ms: u64,
    /// Additional per-send delay in `0..=jitter_ms` (milliseconds).
    pub jitter_ms: u64,
    pub seed: u64,
}

struct FaultInjector {
    config: FaultConfig,
    rng: StdRng,
    held_packet: Option<Vec<u8>>,
}

impl FaultInjector {
    fn new(config: FaultConfig) -> Self {
        let rng = StdRng::seed_from_u64(config.seed);
        Self {
            config,
            rng,
            held_packet: None,
        }
    }

    fn next_delay_ms(&mut self) -> u64 {
        let jitter = if self.config.jitter_ms > 0 {
            self.rng.gen_range(0..=self.config.jitter_ms)
        } else {
            0
        };
        self.config.delay_ms.saturating_add(jitter)
    }

    fn apply(&mut self, data: &[u8]) -> Vec<Vec<u8>> {
        if self.config.loss_rate > 0.0 && self.rng.gen::<f64>() < self.config.loss_rate {
            return Vec::new();
        }

        let mut packets = Vec::with_capacity(2);
        packets.push(data.to_vec());
        if self.config.dup_rate > 0.0 && self.rng.gen::<f64>() < self.config.dup_rate {
            packets.push(data.to_vec());
        }

        if self.config.reorder_rate > 0.0 {
            if let Some(held) = self.held_packet.take() {
                // Release current packet(s) before previously held packet.
                packets.push(held);
                return packets;
            }
            if self.rng.gen::<f64>() < self.config.reorder_rate {
                self.held_packet = packets.pop();
            }
        }

        packets
    }
}

/// In-memory transport backed by `tokio::sync::mpsc` with seeded fault injection.
pub struct InMemoryTransport {
    tx: mpsc::UnboundedSender<Vec<u8>>,
    rx: Mutex<mpsc::UnboundedReceiver<Vec<u8>>>,
    fault: std::sync::Mutex<FaultInjector>,
    peer: RwLock<Option<SocketAddr>>,
}

impl TunnelTransport for InMemoryTransport {
    fn send<'a>(&'a self, data: &'a [u8]) -> BoxFuture<'a, IoResult<()>> {
        let (to_send, delay_ms) = {
            let mut injector = self.fault.lock().expect("fault lock poisoned");
            let to_send = injector.apply(data);
            let delay_ms = injector.next_delay_ms();
            (to_send, delay_ms)
        };

        Box::pin(async move {
            if delay_ms > 0 {
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    for pkt in to_send {
                        let _ = tx.send(pkt);
                    }
                });
                return Ok(());
            }

            for pkt in to_send {
                self.tx
                    .send(pkt)
                    .map_err(|_| Error::new(ErrorKind::BrokenPipe, "peer transport closed"))?;
            }
            Ok(())
        })
    }

    fn recv<'a>(&'a self) -> BoxFuture<'a, IoResult<(Vec<u8>, Option<SocketAddr>)>> {
        Box::pin(async move {
            let mut rx = self.rx.lock().await;
            match rx.recv().await {
                Some(data) => Ok((data, self.peer_addr())),
                None => Err(Error::new(
                    ErrorKind::UnexpectedEof,
                    "peer transport closed",
                )),
            }
        })
    }

    fn peer_addr(&self) -> Option<SocketAddr> {
        *self.peer.read().expect("peer lock poisoned")
    }

    fn set_peer_addr(&self, addr: SocketAddr) {
        *self.peer.write().expect("peer lock poisoned") = Some(addr);
    }
}

/// Create a connected pair of in-memory transports with directional fault configs.
pub fn in_memory_pair(
    fault_a_to_b: FaultConfig,
    fault_b_to_a: FaultConfig,
) -> (InMemoryTransport, InMemoryTransport) {
    let (tx_ab, rx_ab) = mpsc::unbounded_channel();
    let (tx_ba, rx_ba) = mpsc::unbounded_channel();

    let a = InMemoryTransport {
        tx: tx_ab,
        rx: Mutex::new(rx_ba),
        fault: std::sync::Mutex::new(FaultInjector::new(fault_a_to_b)),
        peer: RwLock::new(None),
    };
    let b = InMemoryTransport {
        tx: tx_ba,
        rx: Mutex::new(rx_ab),
        fault: std::sync::Mutex::new(FaultInjector::new(fault_b_to_a)),
        peer: RwLock::new(None),
    };
    (a, b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transient_udp_err_accepts_connection_refused_and_wsa_10054() {
        assert!(is_transient_udp_err(&Error::new(
            ErrorKind::ConnectionRefused,
            "ICMPv6 port unreachable"
        )));
        assert!(is_transient_udp_err(&Error::new(
            ErrorKind::ConnectionReset,
            "ICMP port unreachable"
        )));
        assert!(is_transient_udp_err(&Error::from_raw_os_error(10054)));
        assert!(!is_transient_udp_err(&Error::new(
            ErrorKind::InvalidInput,
            "invalid argument"
        )));
        assert!(!is_transient_udp_err(&Error::new(
            ErrorKind::PermissionDenied,
            "permission denied"
        )));
    }
}
