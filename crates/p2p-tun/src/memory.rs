//! In-memory virtual TUN device backed by bounded `tokio::sync::mpsc` channels.

use std::io;

use tokio::sync::{mpsc, Mutex};

use crate::device::{TunBackend, TunConfig};

/// Default bounded channel depth for [`MemoryTun`].
pub const DEFAULT_MEMORY_CHANNEL_CAPACITY: usize = 256;

/// Virtual TUN endpoint used by the mesh data plane or unit/integration tests.
pub struct MemoryTun {
    name: String,
    mtu: u16,
    inbound_rx: Mutex<mpsc::Receiver<Vec<u8>>>,
    outbound_tx: mpsc::Sender<Vec<u8>>,
}

/// Opposite side of a [`MemoryTun`] pair used to inject inbound packets and
/// receive outbound packets emitted by the interface.
pub struct MemoryTunHandle {
    inbound_tx: mpsc::Sender<Vec<u8>>,
    outbound_rx: mpsc::Receiver<Vec<u8>>,
}

impl MemoryTun {
    /// Creates a connected `(MemoryTun, MemoryTunHandle)` pair with default capacity.
    pub fn pair(cfg: &TunConfig) -> (Self, MemoryTunHandle) {
        Self::pair_with_capacity(cfg, DEFAULT_MEMORY_CHANNEL_CAPACITY)
    }

    /// Creates a connected `(MemoryTun, MemoryTunHandle)` pair with explicit channel depth.
    pub fn pair_with_capacity(cfg: &TunConfig, capacity: usize) -> (Self, MemoryTunHandle) {
        let cap = capacity.max(1);
        let (inbound_tx, inbound_rx) = mpsc::channel(cap);
        let (outbound_tx, outbound_rx) = mpsc::channel(cap);

        let dev = Self {
            name: cfg.name.clone(),
            mtu: cfg.mtu,
            inbound_rx: Mutex::new(inbound_rx),
            outbound_tx,
        };
        let handle = MemoryTunHandle {
            inbound_tx,
            outbound_rx,
        };
        (dev, handle)
    }

    /// Interface name configured on this virtual device.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the backend variant (`TunBackend::Memory`).
    pub fn backend(&self) -> TunBackend {
        TunBackend::Memory
    }

    /// Returns the configured MTU.
    pub fn mtu(&self) -> u16 {
        self.mtu
    }

    /// Reads the next packet injected via [`MemoryTunHandle::inject_inbound`].
    pub async fn read_packet(&self, buf: &mut [u8]) -> io::Result<usize> {
        let mut rx = self.inbound_rx.lock().await;
        match rx.recv().await {
            Some(pkt) => {
                if pkt.len() > buf.len() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!(
                            "buffer too small for packet: buf={}, pkt={}",
                            buf.len(),
                            pkt.len()
                        ),
                    ));
                }
                buf[..pkt.len()].copy_from_slice(&pkt);
                Ok(pkt.len())
            }
            None => Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "memory TUN inbound channel closed",
            )),
        }
    }

    /// Writes a packet out toward the peer side ([`MemoryTunHandle::recv_outbound`]).
    pub async fn write_packet(&self, pkt: &[u8]) -> io::Result<()> {
        if pkt.len() > self.mtu as usize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("packet exceeds MTU: pkt={}, mtu={}", pkt.len(), self.mtu),
            ));
        }
        self.outbound_tx.send(pkt.to_vec()).await.map_err(|_| {
            io::Error::new(
                io::ErrorKind::BrokenPipe,
                "memory TUN outbound channel closed",
            )
        })
    }
}

impl MemoryTunHandle {
    /// Injects a packet as if the local OS network stack transmitted it into the TUN.
    pub async fn inject_inbound(&self, pkt: Vec<u8>) -> io::Result<()> {
        self.inbound_tx.send(pkt).await.map_err(|_| {
            io::Error::new(
                io::ErrorKind::BrokenPipe,
                "memory TUN inbound channel closed",
            )
        })
    }

    /// Receives the next packet delivered to the local OS via [`MemoryTun::write_packet`].
    pub async fn recv_outbound(&mut self) -> Option<Vec<u8>> {
        self.outbound_rx.recv().await
    }
}
