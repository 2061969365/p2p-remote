//! Core TUN device configuration, backend metadata, and unified async handle.

use std::io;
use std::net::Ipv4Addr;

use thiserror::Error;

use crate::memory::MemoryTun;

/// Default virtual interface name.
pub const DEFAULT_TUN_NAME: &str = "p2p0";

/// Default TUN MTU aligned with `UDP_FRAG_THRESHOLD` (1280 B) so full-MTU
/// packets stay on the unfragmented `Frame::UdpData` path.
pub const DEFAULT_TUN_MTU: u16 = 1280;

/// Configuration for opening a virtual TUN interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TunConfig {
    pub name: String,
    pub address: Ipv4Addr,
    pub netmask: Ipv4Addr,
    pub mtu: u16,
}

impl Default for TunConfig {
    fn default() -> Self {
        Self {
            name: DEFAULT_TUN_NAME.to_string(),
            address: Ipv4Addr::new(10, 3, 2, 1),
            netmask: Ipv4Addr::new(255, 255, 255, 0),
            mtu: DEFAULT_TUN_MTU,
        }
    }
}

impl TunConfig {
    /// Converts the IPv4 netmask into a CIDR prefix length (e.g. `255.255.255.0` -> `24`).
    pub fn prefix_len(&self) -> u8 {
        u32::from(self.netmask).leading_ones() as u8
    }

    /// Validates that the netmask is contiguous and MTU is non-zero.
    pub fn validate(&self) -> Result<(), TunError> {
        if self.name.is_empty() {
            return Err(TunError::InvalidConfig(
                "interface name must not be empty".to_string(),
            ));
        }
        if self.mtu < 68 {
            return Err(TunError::InvalidConfig(format!(
                "mtu {} is below minimum IPv4 MTU (68)",
                self.mtu
            )));
        }
        let mask = u32::from(self.netmask);
        let inverted = !mask;
        if inverted & inverted.wrapping_add(1) != 0 {
            return Err(TunError::InvalidConfig(format!(
                "netmask {} is not contiguous",
                self.netmask
            )));
        }
        Ok(())
    }
}

/// Identifies the concrete backend powering a [`TunDevice`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TunBackend {
    Memory,
    LinuxDevNetTun,
    WindowsWintun,
    AndroidVpnFd,
}

/// Errors produced when creating, loading, or configuring a TUN backend.
#[derive(Debug, Error)]
pub enum TunError {
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),

    #[error("wintun.dll not found: {0}. Install Wintun or use PortForward mode")]
    WintunNotFound(String),

    #[error("wintun.dll is missing required symbol `{symbol}`: {detail}")]
    WintunSymbolMissing {
        symbol: &'static str,
        detail: String,
    },

    #[error("wintun operation failed: {0}")]
    WintunFailed(&'static str),

    #[error("TUN backend is not supported on platform `{0}`")]
    UnsupportedPlatform(&'static str),

    #[error("invalid TUN configuration: {0}")]
    InvalidConfig(String),
}

/// Unified async handle over all supported virtual-NIC backends.
pub enum TunDevice {
    Memory(MemoryTun),
    #[cfg(target_os = "linux")]
    Linux(crate::linux::LinuxTun),
    #[cfg(windows)]
    Windows(crate::windows::WindowsTun),
    #[cfg(target_os = "android")]
    Android(crate::android::AndroidTun),
}

impl TunDevice {
    /// Opens the default native TUN backend for the current operating system.
    ///
    /// On Android, use [`crate::android::AndroidTun::from_raw_fd`] with the detached
    /// `ParcelFileDescriptor` from `VpnService.Builder.establish().detachFd()`.
    pub fn open_native(config: &TunConfig) -> Result<Self, TunError> {
        config.validate()?;

        #[cfg(target_os = "linux")]
        {
            let dev = crate::linux::LinuxTun::create(config)?;
            Ok(Self::Linux(dev))
        }

        #[cfg(windows)]
        {
            let dev = crate::windows::WindowsTun::create(config)?;
            Ok(Self::Windows(dev))
        }

        #[cfg(not(any(target_os = "linux", windows)))]
        {
            Err(TunError::UnsupportedPlatform(std::env::consts::OS))
        }
    }

    /// Reads the next raw IPv4 packet from the virtual interface into `buf`.
    pub async fn read_packet(&self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Memory(dev) => dev.read_packet(buf).await,
            #[cfg(target_os = "linux")]
            Self::Linux(dev) => dev.read_packet(buf).await,
            #[cfg(windows)]
            Self::Windows(dev) => dev.read_packet(buf).await,
            #[cfg(target_os = "android")]
            Self::Android(dev) => dev.read_packet(buf).await,
        }
    }

    /// Reads the next raw IPv4 packet as an owned `Vec<u8>`, avoiding an extra
    /// copy on backends (like Windows Wintun) that already own the packet buffer.
    pub async fn read_packet_owned(&self) -> io::Result<Vec<u8>> {
        match self {
            #[cfg(windows)]
            Self::Windows(dev) => dev.read_packet_owned().await,
            _ => {
                let mut buf = vec![0u8; (self.mtu() as usize).max(1500) + 128];
                let n = self.read_packet(&mut buf).await?;
                buf.truncate(n);
                Ok(buf)
            }
        }
    }

    /// Writes a raw IPv4 packet into the virtual interface.
    pub async fn write_packet(&self, pkt: &[u8]) -> io::Result<()> {
        match self {
            Self::Memory(dev) => dev.write_packet(pkt).await,
            #[cfg(target_os = "linux")]
            Self::Linux(dev) => dev.write_packet(pkt).await,
            #[cfg(windows)]
            Self::Windows(dev) => dev.write_packet(pkt).await,
            #[cfg(target_os = "android")]
            Self::Android(dev) => dev.write_packet(pkt).await,
        }
    }

    /// Returns the configured MTU for this interface.
    pub fn mtu(&self) -> u16 {
        match self {
            Self::Memory(dev) => dev.mtu(),
            #[cfg(target_os = "linux")]
            Self::Linux(dev) => dev.mtu(),
            #[cfg(windows)]
            Self::Windows(dev) => dev.mtu(),
            #[cfg(target_os = "android")]
            Self::Android(dev) => dev.mtu(),
        }
    }

    /// Returns the backend implementation powering this device.
    pub fn backend(&self) -> TunBackend {
        match self {
            Self::Memory(_) => TunBackend::Memory,
            #[cfg(target_os = "linux")]
            Self::Linux(_) => TunBackend::LinuxDevNetTun,
            #[cfg(windows)]
            Self::Windows(_) => TunBackend::WindowsWintun,
            #[cfg(target_os = "android")]
            Self::Android(_) => TunBackend::AndroidVpnFd,
        }
    }
}
