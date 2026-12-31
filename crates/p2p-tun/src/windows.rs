//! Windows Wintun backend loaded dynamically at runtime via `libloading`.
//!
//! No link-time dependency on `wintun.dll` is required, so default port-forward
//! mode works cleanly with zero driver installed.

use std::ffi::c_void;
use std::io;
use std::net::Ipv4Addr;
use std::process::Command;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use libloading::{Library, Symbol};
use tokio::sync::{mpsc, Mutex as AsyncMutex};

use crate::device::{TunBackend, TunConfig, TunError};

/// Default Wintun ring buffer capacity (4 MiB, power of two).
const WINTUN_RING_CAPACITY: u32 = 0x0040_0000;
/// Bounded queue depth between the persistent Wintun reader thread and async callers.
const WINTUN_RX_CHANNEL_CAP: usize = 1024;
const ERROR_NO_MORE_ITEMS: u32 = 259;
const WAIT_TIMEOUT_MS: u32 = 50;
const WAIT_OBJECT_0: u32 = 0;
const WAIT_TIMEOUT: u32 = 258;

#[link(name = "kernel32")]
extern "system" {
    fn GetLastError() -> u32;
    fn WaitForSingleObject(handle: *mut c_void, dw_milliseconds: u32) -> u32;
}

type WintunCreateAdapterFn =
    unsafe extern "system" fn(*const u16, *const u16, *const [u8; 16]) -> *mut c_void;
type WintunCloseAdapterFn = unsafe extern "system" fn(*mut c_void);
type WintunStartSessionFn = unsafe extern "system" fn(*mut c_void, u32) -> *mut c_void;
type WintunEndSessionFn = unsafe extern "system" fn(*mut c_void);
type WintunReceivePacketFn = unsafe extern "system" fn(*mut c_void, *mut u32) -> *mut u8;
type WintunReleaseReceivePacketFn = unsafe extern "system" fn(*mut c_void, *const u8);
type WintunAllocateSendPacketFn = unsafe extern "system" fn(*mut c_void, u32) -> *mut u8;
type WintunSendPacketFn = unsafe extern "system" fn(*mut c_void, *const u8);
type WintunGetReadWaitEventFn = unsafe extern "system" fn(*mut c_void) -> *mut c_void;

struct WintunApi {
    _lib: Library,
    create_adapter: WintunCreateAdapterFn,
    close_adapter: WintunCloseAdapterFn,
    start_session: WintunStartSessionFn,
    end_session: WintunEndSessionFn,
    receive_packet: WintunReceivePacketFn,
    release_receive_packet: WintunReleaseReceivePacketFn,
    allocate_send_packet: WintunAllocateSendPacketFn,
    send_packet: WintunSendPacketFn,
    get_read_wait_event: WintunGetReadWaitEventFn,
}

impl WintunApi {
    fn load() -> Result<Self, TunError> {
        let lib = unsafe { Library::new("wintun.dll") }
            .map_err(|e| TunError::WintunNotFound(e.to_string()))?;

        macro_rules! load_sym {
            ($name:literal, $ty:ty) => {{
                let sym: Symbol<'_, $ty> =
                    unsafe { lib.get($name) }.map_err(|e| TunError::WintunSymbolMissing {
                        symbol: std::str::from_utf8($name).unwrap_or("unknown"),
                        detail: e.to_string(),
                    })?;
                *sym
            }};
        }

        let create_adapter = load_sym!(b"WintunCreateAdapter\0", WintunCreateAdapterFn);
        let close_adapter = load_sym!(b"WintunCloseAdapter\0", WintunCloseAdapterFn);
        let start_session = load_sym!(b"WintunStartSession\0", WintunStartSessionFn);
        let end_session = load_sym!(b"WintunEndSession\0", WintunEndSessionFn);
        let receive_packet = load_sym!(b"WintunReceivePacket\0", WintunReceivePacketFn);
        let release_receive_packet = load_sym!(
            b"WintunReleaseReceivePacket\0",
            WintunReleaseReceivePacketFn
        );
        let allocate_send_packet =
            load_sym!(b"WintunAllocateSendPacket\0", WintunAllocateSendPacketFn);
        let send_packet = load_sym!(b"WintunSendPacket\0", WintunSendPacketFn);
        let get_read_wait_event = load_sym!(b"WintunGetReadWaitEvent\0", WintunGetReadWaitEventFn);

        Ok(Self {
            _lib: lib,
            create_adapter,
            close_adapter,
            start_session,
            end_session,
            receive_packet,
            release_receive_packet,
            allocate_send_packet,
            send_packet,
            get_read_wait_event,
        })
    }
}

struct WintunInner {
    api: WintunApi,
    adapter: *mut c_void,
    session: *mut c_void,
    read_event: *mut c_void,
    rx_lock: Mutex<()>,
    tx_lock: Mutex<()>,
    shutdown: AtomicBool,
}

// Wintun session handles are safe to share across threads when receive/send
// paths are serialized separately.
unsafe impl Send for WintunInner {}
unsafe impl Sync for WintunInner {}

impl Drop for WintunInner {
    fn drop(&mut self) {
        unsafe {
            if !self.session.is_null() {
                (self.api.end_session)(self.session);
            }
            if !self.adapter.is_null() {
                (self.api.close_adapter)(self.adapter);
            }
        }
    }
}

/// Async handle to a Windows Wintun virtual adapter.
pub struct WindowsTun {
    name: String,
    mtu: u16,
    inner: Arc<WintunInner>,
    rx_rx: AsyncMutex<mpsc::Receiver<io::Result<Vec<u8>>>>,
    rx_thread: Option<JoinHandle<()>>,
}

impl Drop for WindowsTun {
    fn drop(&mut self) {
        self.inner.shutdown.store(true, Ordering::Release);
        if let Some(handle) = self.rx_thread.take() {
            let _ = handle.join();
        }
    }
}

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Returns `true` if `wintun.dll` can be loaded dynamically in the current process.
pub fn is_wintun_available() -> bool {
    WintunApi::load().is_ok()
}

impl WindowsTun {
    /// Dynamically loads `wintun.dll`, creates a Wintun adapter, and starts a session.
    pub fn create(config: &TunConfig) -> Result<Self, TunError> {
        config.validate()?;
        let api = WintunApi::load()?;

        let name_wide = to_wide_null(&config.name);
        let tunnel_type = to_wide_null("p2p-remote");

        let adapter =
            unsafe { (api.create_adapter)(name_wide.as_ptr(), tunnel_type.as_ptr(), ptr::null()) };
        if adapter.is_null() {
            let os_err = std::io::Error::last_os_error();
            tracing::error!(
                iface = %config.name,
                os_error = %os_err,
                "WintunCreateAdapter returned null (run as Administrator and verify wintun.dll)"
            );
            return Err(TunError::WintunFailed("WintunCreateAdapter returned null"));
        }

        let session = unsafe { (api.start_session)(adapter, WINTUN_RING_CAPACITY) };
        if session.is_null() {
            let os_err = std::io::Error::last_os_error();
            tracing::error!(
                iface = %config.name,
                os_error = %os_err,
                "WintunStartSession returned null"
            );
            unsafe { (api.close_adapter)(adapter) };
            return Err(TunError::WintunFailed("WintunStartSession returned null"));
        }

        let read_event = unsafe { (api.get_read_wait_event)(session) };

        tracing::info!(iface = %config.name, mtu = config.mtu, "opened Windows Wintun device");

        let inner = Arc::new(WintunInner {
            api,
            adapter,
            session,
            read_event,
            rx_lock: Mutex::new(()),
            tx_lock: Mutex::new(()),
            shutdown: AtomicBool::new(false),
        });
        let (rx_tx, rx_rx) = mpsc::channel(WINTUN_RX_CHANNEL_CAP);
        let thread_inner = Arc::clone(&inner);
        let rx_thread = std::thread::Builder::new()
            .name("wintun-rx".to_string())
            .spawn(move || Self::rx_reader_loop(thread_inner, rx_tx))
            .map_err(|e| {
                tracing::error!(error = %e, "failed to spawn wintun reader thread");
                TunError::WintunFailed("failed to spawn wintun reader thread")
            })?;

        Ok(Self {
            name: config.name.clone(),
            mtu: config.mtu,
            inner,
            rx_rx: AsyncMutex::new(rx_rx),
            rx_thread: Some(rx_thread),
        })
    }

    fn rx_reader_loop(
        inner: Arc<WintunInner>,
        tx: mpsc::Sender<io::Result<Vec<u8>>>,
    ) {
        while !inner.shutdown.load(Ordering::Acquire) {
            let pkt = {
                let _guard = match inner.rx_lock.lock() {
                    Ok(g) => g,
                    Err(_) => {
                        let _ = tx.try_send(Err(io::Error::other("wintun rx lock poisoned")));
                        return;
                    }
                };

                let mut packet_size: u32 = 0;
                let ptr = unsafe { (inner.api.receive_packet)(inner.session, &mut packet_size) };
                if !ptr.is_null() {
                    let slice = unsafe { std::slice::from_raw_parts(ptr, packet_size as usize) };
                    let copy = slice.to_vec();
                    unsafe { (inner.api.release_receive_packet)(inner.session, ptr) };
                    Some(Ok(copy))
                } else {
                    let err = unsafe { GetLastError() };
                    drop(_guard);

                    if err != ERROR_NO_MORE_ITEMS {
                        Some(Err(io::Error::from_raw_os_error(err as i32)))
                    } else if !inner.read_event.is_null() {
                        let wait_res =
                            unsafe { WaitForSingleObject(inner.read_event, WAIT_TIMEOUT_MS) };
                        if wait_res != WAIT_OBJECT_0 && wait_res != WAIT_TIMEOUT {
                            Some(Err(io::Error::last_os_error()))
                        } else {
                            None
                        }
                    } else {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                        None
                    }
                }
            };

            if let Some(item) = pkt {
                let is_err = item.is_err();
                match tx.try_send(item) {
                    Ok(()) => {}
                    Err(mpsc::error::TrySendError::Full(_)) => {
                        // Drop newest packet under backpressure so Wintun ring stays drained
                        // and shutdown never deadlocks.
                    }
                    Err(mpsc::error::TrySendError::Closed(_)) => return,
                }
                if is_err {
                    return;
                }
            }
        }
    }

    /// Returns the configured adapter name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the backend variant (`TunBackend::WindowsWintun`).
    pub fn backend(&self) -> TunBackend {
        TunBackend::WindowsWintun
    }

    /// Returns the configured MTU.
    pub fn mtu(&self) -> u16 {
        self.mtu
    }

    /// Receives the next raw IPv4 packet from the Wintun ring buffer.
    pub async fn read_packet(&self, buf: &mut [u8]) -> io::Result<usize> {
        if self.inner.shutdown.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "wintun device closed",
            ));
        }
        let pkt = self
            .rx_rx
            .lock()
            .await
            .recv()
            .await
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "wintun reader closed"))??;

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

    /// Sends a raw IPv4 packet into the Wintun ring buffer.
    pub async fn write_packet(&self, pkt: &[u8]) -> io::Result<()> {
        if pkt.len() > self.mtu as usize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("packet exceeds MTU: pkt={}, mtu={}", pkt.len(), self.mtu),
            ));
        }

        let _guard = self
            .inner
            .tx_lock
            .lock()
            .map_err(|_| io::Error::other("wintun tx lock poisoned"))?;

        let ptr =
            unsafe { (self.inner.api.allocate_send_packet)(self.inner.session, pkt.len() as u32) };
        if ptr.is_null() {
            return Err(io::Error::last_os_error());
        }

        unsafe {
            ptr::copy_nonoverlapping(pkt.as_ptr(), ptr, pkt.len());
            (self.inner.api.send_packet)(self.inner.session, ptr);
        }
        Ok(())
    }
}

/// Assigns a static IPv4 address, netmask, and MTU to a Windows Wintun adapter using `netsh`.
pub fn configure_windows_interface(
    name: &str,
    addr: Ipv4Addr,
    netmask: Ipv4Addr,
    mtu: u16,
) -> io::Result<()> {
    let name_arg = format!("name={name}");
    let addr_str = addr.to_string();
    let mask_str = netmask.to_string();

    let status = Command::new("netsh")
        .args([
            "interface",
            "ip",
            "set",
            "address",
            &name_arg,
            "static",
            &addr_str,
            &mask_str,
        ])
        .status()?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "`netsh interface ip set address` failed for `{name}` with status {status}"
        )));
    }

    let mtu_arg = format!("mtu={mtu}");
    let status = Command::new("netsh")
        .args([
            "interface",
            "ipv4",
            "set",
            "subinterface",
            name,
            &mtu_arg,
            "store=active",
        ])
        .status()?;
    if !status.success() {
        return Err(io::Error::other(format!(
            "`netsh interface ipv4 set subinterface` failed for `{name}` with status {status}"
        )));
    }

    Ok(())
}
