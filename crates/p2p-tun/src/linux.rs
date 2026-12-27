//! Linux `/dev/net/tun` backend using `ioctl(TUNSETIFF)` and `tokio::io::unix::AsyncFd`.

use std::ffi::CString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::net::Ipv4Addr;
use std::os::unix::io::FromRawFd;
use std::process::Command;

use tokio::io::unix::AsyncFd;

use crate::device::{TunBackend, TunConfig, TunError};

const IFF_TUN: libc::c_short = 0x0001;
const IFF_NO_PI: libc::c_short = 0x1000;
const TUNSETIFF: u64 = 0x4004_54ca;

#[repr(C)]
struct IfReq {
    ifr_name: [u8; libc::IFNAMSIZ],
    ifr_flags: libc::c_short,
    _pad: [u8; 22],
}

/// Async handle to a Linux kernel `/dev/net/tun` Layer-3 interface.
pub struct LinuxTun {
    name: String,
    mtu: u16,
    inner: AsyncFd<File>,
}

impl LinuxTun {
    /// Creates a new `IFF_TUN | IFF_NO_PI` interface and wraps its fd in `AsyncFd`.
    pub fn create(config: &TunConfig) -> Result<Self, TunError> {
        config.validate()?;
        if config.name.len() >= libc::IFNAMSIZ {
            return Err(TunError::InvalidConfig(format!(
                "interface name `{}` exceeds {} bytes",
                config.name,
                libc::IFNAMSIZ - 1
            )));
        }

        let dev_path = CString::new("/dev/net/tun")
            .map_err(|e| TunError::InvalidConfig(format!("invalid path: {e}")))?;

        let fd = unsafe { libc::open(dev_path.as_ptr(), libc::O_RDWR | libc::O_NONBLOCK) };
        if fd < 0 {
            return Err(TunError::Io(io::Error::last_os_error()));
        }

        // Wrap immediately so any subsequent error closes the fd cleanly.
        let file = unsafe { File::from_raw_fd(fd) };

        let mut req = IfReq {
            ifr_name: [0u8; libc::IFNAMSIZ],
            ifr_flags: IFF_TUN | IFF_NO_PI,
            _pad: [0u8; 22],
        };
        let name_bytes = config.name.as_bytes();
        req.ifr_name[..name_bytes.len()].copy_from_slice(name_bytes);

        let ret = unsafe { libc::ioctl(fd, TUNSETIFF as _, &mut req) };
        if ret < 0 {
            return Err(TunError::Io(io::Error::last_os_error()));
        }

        let actual_len = req
            .ifr_name
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(req.ifr_name.len());
        let actual_name = String::from_utf8_lossy(&req.ifr_name[..actual_len]).into_owned();

        // SAFETY: `file` uniquely owns the opened `/dev/net/tun` descriptor and is
        // not duplicated or closed externally while wrapped in `AsyncFd`.
        let inner = unsafe { AsyncFd::register(file) }.map_err(|e| TunError::Io(e.into()))?;
        tracing::info!(iface = %actual_name, mtu = config.mtu, "opened Linux TUN device");

        Ok(Self {
            name: actual_name,
            mtu: config.mtu,
            inner,
        })
    }

    /// Returns the kernel-assigned interface name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the backend variant (`TunBackend::LinuxDevNetTun`).
    pub fn backend(&self) -> TunBackend {
        TunBackend::LinuxDevNetTun
    }

    /// Returns the configured MTU.
    pub fn mtu(&self) -> u16 {
        self.mtu
    }

    /// Reads the next raw IPv4 packet from `/dev/net/tun`.
    pub async fn read_packet(&self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            let mut guard = self.inner.readable().await?;
            match guard.try_io(|inner| inner.get_ref().read(buf)) {
                Ok(result) => return result,
                Err(_would_block) => continue,
            }
        }
    }

    /// Writes a raw IPv4 packet to `/dev/net/tun`.
    pub async fn write_packet(&self, pkt: &[u8]) -> io::Result<()> {
        loop {
            let mut guard = self.inner.writable().await?;
            match guard.try_io(|inner| inner.get_ref().write(pkt)) {
                Ok(Ok(_)) => return Ok(()),
                Ok(Err(e)) => return Err(e),
                Err(_would_block) => continue,
            }
        }
    }
}

/// Assigns an IPv4 address/prefix and MTU to a Linux TUN interface and brings it up.
pub fn configure_linux_interface(
    name: &str,
    addr: Ipv4Addr,
    prefix_len: u8,
    mtu: u16,
) -> io::Result<()> {
    let cidr = format!("{addr}/{prefix_len}");
    let status = Command::new("ip")
        .args(["addr", "replace", &cidr, "dev", name])
        .status()?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "`ip addr replace {cidr} dev {name}` failed with status {status}"
        )));
    }

    let mtu_str = mtu.to_string();
    let status = Command::new("ip")
        .args(["link", "set", "dev", name, "mtu", &mtu_str, "up"])
        .status()?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "`ip link set dev {name} mtu {mtu_str} up` failed with status {status}"
        )));
    }

    Ok(())
}
