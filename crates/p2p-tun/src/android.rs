//! Android `VpnService` detached file-descriptor backend.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::unix::io::{AsRawFd, FromRawFd, RawFd};

use tokio::io::unix::AsyncFd;

use crate::device::TunBackend;

/// Async handle wrapping a detached `ParcelFileDescriptor` obtained from
/// Kotlin `VpnService.Builder.establish().detachFd()`.
pub struct AndroidTun {
    mtu: u16,
    inner: AsyncFd<File>,
}

impl AndroidTun {
    /// Takes ownership of a detached Android `VpnService` file descriptor.
    ///
    /// # Safety
    ///
    /// `fd` must be a valid, open, uniquely owned file descriptor that will not
    /// be closed elsewhere.
    pub unsafe fn from_raw_fd(fd: RawFd, mtu: u16) -> io::Result<Self> {
        let file = File::from_raw_fd(fd);
        let raw_fd = file.as_raw_fd();
        let flags = libc::fcntl(raw_fd, libc::F_GETFL);
        if flags < 0 {
            return Err(io::Error::last_os_error());
        }
        if libc::fcntl(raw_fd, libc::F_SETFL, flags | libc::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }

        let inner = AsyncFd::new(file)?;
        tracing::info!(fd = raw_fd, mtu, "attached Android VpnService TUN descriptor");

        Ok(Self { mtu, inner })
    }

    /// Returns the backend variant (`TunBackend::AndroidVpnFd`).
    pub fn backend(&self) -> TunBackend {
        TunBackend::AndroidVpnFd
    }

    /// Returns the configured MTU.
    pub fn mtu(&self) -> u16 {
        self.mtu
    }

    /// Reads the next raw IPv4 packet from the Android VPN descriptor.
    pub async fn read_packet(&self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let mut guard = self.inner.readable().await?;
            match guard.try_io(|inner| (&*inner.get_ref()).read(buf)) {
                Ok(result) => return result,
                Err(_would_block) => continue,
            }
        }
    }

    /// Writes a raw IPv4 packet to the Android VPN descriptor.
    pub async fn write_packet(&self, pkt: &[u8]) -> io::Result<()> {
        loop {
            let mut guard = self.inner.writable().await?;
            match guard.try_io(|inner| (&*inner.get_ref()).write(pkt)) {
                Ok(Ok(_)) => return Ok(()),
                Ok(Err(e)) => return Err(e),
                Err(_would_block) => continue,
            }
        }
    }
}
