//! Optional virtual-NIC (TUN) Layer-3 mesh transport for `p2p-remote`.
//!
//! Normal port-forward users never require a virtual NIC, driver, or Android VPN.
//! This crate is activated only when `NetworkMode::TunMesh` or `NetworkMode::Hybrid`
//! is selected.

pub mod device;
pub mod memory;
pub mod router;

#[cfg(target_os = "linux")]
pub mod linux;

#[cfg(windows)]
pub mod windows;

#[cfg(target_os = "android")]
pub mod android;

pub use device::{TunBackend, TunConfig, TunDevice, TunError, DEFAULT_TUN_MTU, DEFAULT_TUN_NAME};
pub use memory::{MemoryTun, MemoryTunHandle};
pub use router::{
    build_ipv4_test_packet, parse_ipv4_dst, parse_ipv4_src, Ipv4Cidr, MeshRouter,
    TUN_DATAGRAM_CHANNEL_ID,
};

#[cfg(target_os = "linux")]
pub use linux::{configure_linux_interface, LinuxTun};

#[cfg(windows)]
pub use windows::{configure_windows_interface, is_wintun_available, WindowsTun};

#[cfg(target_os = "android")]
pub use android::AndroidTun;
