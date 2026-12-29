use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, COLORREF, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT,
    POINT, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Shell::{
    ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, PostMessageW,
    PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetForegroundWindow, TrackPopupMenu,
    TranslateMessage, HICON, ICONINFO, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, SW_SHOWNORMAL,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RIGHTBUTTON, WM_APP, WM_COMMAND, WM_DESTROY, WM_LBUTTONUP,
    WM_NULL, WM_RBUTTONUP, WNDCLASSW,
};

use crate::status::{
    classify_health, fetch_status, find_moonlight_exe, summarize_tooltip, trigger_reconnect,
    TrayHealth,
};

const WM_TRAY_ICON: u32 = WM_APP + 1;
const WM_STATUS_UPDATE: u32 = WM_APP + 2;

const IDM_STATUS: usize = 1001;
const IDM_OPEN_CONSOLE: usize = 1002;
const IDM_OPEN_FILES: usize = 1003;
const IDM_RECONNECT: usize = 1004;
const IDM_MOONLIGHT: usize = 1005;
const IDM_EXIT: usize = 1006;

const POLL_INTERVAL: Duration = Duration::from_secs(3);
const SINGLETON_MUTEX_NAME: &str = "Local\\P2PRemoteTraySingleton";
const TRAY_ADD_MAX_ATTEMPTS: usize = 10;
const TRAY_ADD_RETRY_DELAY: Duration = Duration::from_millis(300);

struct SingletonMutexGuard(HANDLE);

impl Drop for SingletonMutexGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

#[derive(Clone)]
struct SharedTrayState {
    health: TrayHealth,
    tooltip: String,
    agent_api: String,
    console_url: String,
    master_token: Option<String>,
}

struct TrayContext {
    state: Arc<Mutex<SharedTrayState>>,
    icon_green: HICON,
    icon_yellow: HICON,
    icon_red: HICON,
    nid: NOTIFYICONDATAW,
}

impl TrayContext {
    fn icon_for(&self, health: TrayHealth) -> HICON {
        match health {
            TrayHealth::Green => self.icon_green,
            TrayHealth::Yellow => self.icon_yellow,
            TrayHealth::Red => self.icon_red,
        }
    }
}

static TRAY_CTX: Mutex<Option<usize>> = Mutex::new(None);
static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn copy_tip(buf: &mut [u16; 128], text: &str) {
    buf.fill(0);
    let wide: Vec<u16> = OsStr::new(text).encode_wide().collect();
    let max_len = buf.len().saturating_sub(1);
    let n = wide.len().min(max_len);
    buf[..n].copy_from_slice(&wide[..n]);
}

fn sdf_rounded_box(px: f32, py: f32, hx: f32, hy: f32, r: f32) -> f32 {
    let qx = px.abs() - (hx - r);
    let qy = py.abs() - (hy - r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

fn blend_rgba(dst: [f32; 4], src_r: f32, src_g: f32, src_b: f32, src_a: f32) -> [f32; 4] {
    let sa = src_a.clamp(0.0, 1.0);
    if sa <= 0.0 {
        return dst;
    }
    let da = dst[3].clamp(0.0, 1.0);
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 1e-6 {
        return [0.0, 0.0, 0.0, 0.0];
    }
    let out_r = (src_r * sa + dst[0] * da * (1.0 - sa)) / out_a;
    let out_g = (src_g * sa + dst[1] * da * (1.0 - sa)) / out_a;
    let out_b = (src_b * sa + dst[2] * da * (1.0 - sa)) / out_a;
    [out_r, out_g, out_b, out_a]
}

/// Creates a crisp 32x32 ARGB rounded-square Cobalt blue (#0071E3) badge icon
/// with a white link glyph and bottom-right status dot without external `.ico` assets.
unsafe fn create_badge_icon(dot_r: u8, dot_g: u8, dot_b: u8) -> HICON {
    let size: i32 = 32;
    let mut bmi: BITMAPINFO = std::mem::zeroed();
    bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bmi.bmiHeader.biWidth = size;
    bmi.bmiHeader.biHeight = -size; // top-down
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;

    let hdc = CreateCompatibleDC(std::ptr::null_mut());
    let mut bits_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
    let color_bmp = CreateDIBSection(
        hdc,
        &bmi,
        DIB_RGB_COLORS,
        &mut bits_ptr,
        std::ptr::null_mut(),
        0,
    );
    let mask_bmp = CreateDIBSection(
        hdc,
        &bmi,
        DIB_RGB_COLORS,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        0,
    );

    if !bits_ptr.is_null() {
        let pixels = std::slice::from_raw_parts_mut(bits_ptr as *mut u32, (size * size) as usize);
        let badge_center = 15.5_f32;
        let glyph_center = 14.5_f32;
        let dot_cx = 24.8_f32;
        let dot_cy = 24.8_f32;
        let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;

        for y in 0..size {
            for x in 0..size {
                let fx = x as f32;
                let fy = y as f32;

                let mut rgba = [0.0_f32; 4];

                // 1. Rounded-square Cobalt blue (#0071E3) badge.
                let d_badge =
                    sdf_rounded_box(fx - badge_center, fy - badge_center, 14.2, 14.2, 6.8);
                let badge_a = (0.5 - d_badge).clamp(0.0, 1.0);
                if badge_a > 0.0 {
                    let t = (fy / 31.0).clamp(0.0, 1.0);
                    let r = 0x0A as f32 * (1.0 - t) + 0x00 as f32 * t;
                    let g = 0x7A as f32 * (1.0 - t) + 0x68 as f32 * t;
                    let b = 0xEE as f32 * (1.0 - t) + 0xD6 as f32 * t;
                    rgba = blend_rgba(rgba, r, g, b, badge_a);
                }

                // 2. White interlocking link glyph rotated 45 degrees.
                let dx = fx - glyph_center;
                let dy = fy - glyph_center;
                let u = (dx + dy) * inv_sqrt2;
                let v = (-dx + dy) * inv_sqrt2;
                let d_left = sdf_rounded_box(u + 3.4, v, 4.4, 2.7, 2.7).abs() - 0.95;
                let d_right = sdf_rounded_box(u - 3.4, v, 4.4, 2.7, 2.7).abs() - 0.95;
                let d_link = d_left.min(d_right);
                let link_a = (0.55 - d_link).clamp(0.0, 1.0) * badge_a;
                if link_a > 0.0 {
                    rgba = blend_rgba(rgba, 255.0, 255.0, 255.0, link_a);
                }

                // 3. Bottom-right status dot with crisp white halo.
                let dist_dot = (fx - dot_cx).hypot(fy - dot_cy);
                let halo_a = (6.0 - dist_dot).clamp(0.0, 1.0);
                if halo_a > 0.0 {
                    rgba = blend_rgba(rgba, 255.0, 255.0, 255.0, halo_a);
                }
                let dot_a = (4.5 - dist_dot).clamp(0.0, 1.0);
                if dot_a > 0.0 {
                    rgba = blend_rgba(rgba, dot_r as f32, dot_g as f32, dot_b as f32, dot_a);
                }

                let a = (rgba[3].clamp(0.0, 1.0) * 255.0).round() as u32;
                let r = rgba[0].clamp(0.0, 255.0).round() as u32;
                let g = rgba[1].clamp(0.0, 255.0).round() as u32;
                let b = rgba[2].clamp(0.0, 255.0).round() as u32;
                pixels[(y * size + x) as usize] = (a << 24) | (r << 16) | (g << 8) | b;
            }
        }
    }

    let info = ICONINFO {
        fIcon: 1,
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask_bmp,
        hbmColor: color_bmp,
    };
    let hicon = CreateIconIndirect(&info);

    let _ = COLORREF::from(0u32);
    if !color_bmp.is_null() {
        DeleteObject(color_bmp as _);
    }
    if !mask_bmp.is_null() {
        DeleteObject(mask_bmp as _);
    }
    if !hdc.is_null() {
        DeleteDC(hdc);
    }
    hicon
}

unsafe fn open_url(url: &str) {
    let op = to_wide("open");
    let target = to_wide(url);
    ShellExecuteW(
        std::ptr::null_mut(),
        op.as_ptr(),
        target.as_ptr(),
        std::ptr::null(),
        std::ptr::null(),
        SW_SHOWNORMAL,
    );
}

unsafe fn update_tray_icon(ctx_ptr: *mut TrayContext) {
    let (health, tooltip) = {
        let guard = (*ctx_ptr).state.lock().expect("tray state poisoned");
        (guard.health, guard.tooltip.clone())
    };
    // Prepare a local NOTIFYICONDATAW copy and drop all references to TrayContext
    // before invoking Shell_NotifyIconW (which can dispatch messages re-entrantly).
    let nid_copy = {
        let ctx = &mut *ctx_ptr;
        ctx.nid.hIcon = ctx.icon_for(health);
        copy_tip(&mut ctx.nid.szTip, &tooltip);
        ctx.nid.uFlags = NIF_ICON | NIF_TIP;
        ctx.nid
    };
    Shell_NotifyIconW(NIM_MODIFY, &nid_copy);
}

unsafe fn re_add_tray_icon(ctx_ptr: *mut TrayContext) {
    let (health, tooltip) = {
        let guard = (*ctx_ptr).state.lock().expect("tray state poisoned");
        (guard.health, guard.tooltip.clone())
    };
    let nid_copy = {
        let ctx = &mut *ctx_ptr;
        ctx.nid.hIcon = ctx.icon_for(health);
        copy_tip(&mut ctx.nid.szTip, &tooltip);
        ctx.nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        ctx.nid
    };
    Shell_NotifyIconW(NIM_ADD, &nid_copy);
}

unsafe fn show_context_menu(hwnd: HWND, tooltip: &str) {
    let hmenu = CreatePopupMenu();
    if hmenu.is_null() {
        return;
    }

    let header = to_wide(tooltip);
    AppendMenuW(hmenu, MF_STRING | MF_GRAYED, IDM_STATUS, header.as_ptr());
    AppendMenuW(hmenu, MF_SEPARATOR, 0, std::ptr::null());

    let open_console = to_wide("打开 Web 控制台");
    AppendMenuW(hmenu, MF_STRING, IDM_OPEN_CONSOLE, open_console.as_ptr());

    let open_files = to_wide("打开文件管理");
    AppendMenuW(hmenu, MF_STRING, IDM_OPEN_FILES, open_files.as_ptr());

    let reconnect = to_wide("立即重连");
    AppendMenuW(hmenu, MF_STRING, IDM_RECONNECT, reconnect.as_ptr());

    let moonlight_available = find_moonlight_exe().is_some();
    let moonlight_label = if moonlight_available {
        to_wide("启动 Moonlight")
    } else {
        to_wide("启动 Moonlight（未检测到）")
    };
    let moonlight_flags = if moonlight_available {
        MF_STRING
    } else {
        MF_STRING | MF_GRAYED
    };
    AppendMenuW(
        hmenu,
        moonlight_flags,
        IDM_MOONLIGHT,
        moonlight_label.as_ptr(),
    );

    AppendMenuW(hmenu, MF_SEPARATOR, 0, std::ptr::null());

    let exit_label = to_wide("退出托盘（后台服务保持运行）");
    AppendMenuW(hmenu, MF_STRING, IDM_EXIT, exit_label.as_ptr());

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    TrackPopupMenu(
        hmenu,
        TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON,
        pt.x,
        pt.y,
        0,
        hwnd,
        std::ptr::null(),
    );
    // Required by Win32 so the popup menu dismisses cleanly on outside clicks.
    PostMessageW(hwnd, WM_NULL, 0, 0);
    DestroyMenu(hmenu);
}

unsafe fn handle_menu_command(
    hwnd: HWND,
    cmd: usize,
    agent_api: String,
    console_url: String,
    master_token: Option<String>,
) {
    match cmd {
        IDM_OPEN_CONSOLE => open_url(&console_url),
        IDM_OPEN_FILES => {
            let files_url = format!("{}/#files", console_url.trim_end_matches('/'));
            open_url(&files_url);
        }
        IDM_RECONNECT => {
            std::thread::spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        tracing::error!("failed to build tokio runtime for reconnect: {e}");
                        return;
                    }
                };
                let client = match reqwest::Client::builder()
                    .timeout(Duration::from_secs(5))
                    .build()
                {
                    Ok(c) => c,
                    Err(e) => {
                        tracing::error!("failed to build HTTP client for reconnect: {e}");
                        return;
                    }
                };
                if let Err(e) = rt.block_on(trigger_reconnect(
                    &client,
                    &agent_api,
                    master_token.as_deref(),
                )) {
                    tracing::warn!("manual reconnect failed: {e}");
                } else {
                    tracing::info!("manual reconnect triggered");
                }
            });
        }
        IDM_MOONLIGHT => {
            if let Some(exe) = find_moonlight_exe() {
                if let Err(e) = Command::new(&exe).spawn() {
                    tracing::error!("failed to launch Moonlight at {}: {e}", exe.display());
                }
            } else {
                tracing::warn!("Moonlight.exe not found in standard install paths");
            }
        }
        IDM_EXIT => {
            DestroyWindow(hwnd);
        }
        _ => {}
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ctx_ptr = {
        let guard = TRAY_CTX.lock().expect("tray ctx mutex poisoned");
        *guard
    };

    let taskbar_created = TASKBAR_CREATED_MSG.load(Ordering::Relaxed);
    if taskbar_created != 0 && msg == taskbar_created {
        if let Some(ptr) = ctx_ptr {
            re_add_tray_icon(ptr as *mut TrayContext);
        }
        return 0;
    }

    match msg {
        WM_TRAY_ICON => {
            let event = lparam as u32;
            if event == WM_RBUTTONUP || event == WM_LBUTTONUP {
                // Copy tooltip and drop all TrayContext borrows BEFORE TrackPopupMenu
                // runs its nested message loop (prevents & / &mut aliasing UB).
                let tooltip = ctx_ptr.map(|ptr| {
                    let ctx = ptr as *const TrayContext;
                    let guard = (*ctx).state.lock().expect("tray state poisoned");
                    guard.tooltip.clone()
                });
                if let Some(tip) = tooltip {
                    show_context_menu(hwnd, &tip);
                }
            }
            0
        }
        WM_STATUS_UPDATE => {
            if let Some(ptr) = ctx_ptr {
                update_tray_icon(ptr as *mut TrayContext);
            }
            0
        }
        WM_COMMAND => {
            let cmd = wparam & 0xFFFF;
            let params = ctx_ptr.map(|ptr| {
                let ctx = ptr as *const TrayContext;
                let guard = (*ctx).state.lock().expect("tray state poisoned");
                (
                    guard.agent_api.clone(),
                    guard.console_url.clone(),
                    guard.master_token.clone(),
                )
            });
            if let Some((agent_api, console_url, master_token)) = params {
                handle_menu_command(hwnd, cmd, agent_api, console_url, master_token);
            }
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn spawn_poller(
    hwnd_val: usize,
    state: Arc<Mutex<SharedTrayState>>,
    agent_api: String,
    master_token: Option<String>,
) {
    std::thread::spawn(move || {
        let rt = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(e) => {
                tracing::error!("failed to start poller runtime: {e}");
                return;
            }
        };

        let client = match reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
        {
            Ok(c) => c,
            Err(e) => {
                tracing::error!("failed to build poller HTTP client: {e}");
                return;
            }
        };

        loop {
            let result = rt.block_on(fetch_status(&client, &agent_api, master_token.as_deref()));
            let (health, tooltip) = match result {
                Ok(snapshot) => (
                    classify_health(Some(&snapshot)),
                    summarize_tooltip(Some(&snapshot)),
                ),
                Err(err) => {
                    tracing::debug!("agent status poll failed: {err}");
                    (classify_health(None), summarize_tooltip(None))
                }
            };

            let changed = {
                let mut guard = state.lock().expect("tray state poisoned");
                if guard.health != health || guard.tooltip != tooltip {
                    guard.health = health;
                    guard.tooltip = tooltip;
                    true
                } else {
                    false
                }
            };

            if changed {
                unsafe {
                    PostMessageW(hwnd_val as HWND, WM_STATUS_UPDATE, 0, 0);
                }
            }

            std::thread::sleep(POLL_INTERVAL);
        }
    });
}

/// Runs the Windows system tray icon loop until the user chooses Exit.
pub fn run_tray(
    agent_api: String,
    console_url: String,
    master_token: Option<String>,
) -> Result<(), String> {
    unsafe {
        let mutex_name = to_wide(SINGLETON_MUTEX_NAME);
        let mutex_handle = CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr());
        if mutex_handle.is_null() {
            return Err("CreateMutexW failed for tray singleton".to_string());
        }
        let _singleton_guard = SingletonMutexGuard(mutex_handle);
        if GetLastError() == ERROR_ALREADY_EXISTS {
            tracing::info!("p2p-tray instance already running; exiting cleanly");
            return Ok(());
        }

        let taskbar_created = RegisterWindowMessageW(to_wide("TaskbarCreated").as_ptr());
        TASKBAR_CREATED_MSG.store(taskbar_created, Ordering::Relaxed);

        let hinstance = GetModuleHandleW(std::ptr::null());
        let class_name = to_wide("P2PRemoteTrayWindow");

        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            class_name.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinstance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return Err("CreateWindowExW failed for tray window".to_string());
        }

        let icon_green = create_badge_icon(0x22, 0xC5, 0x5E);
        let icon_yellow = create_badge_icon(0xF5, 0x9E, 0x0B);
        let icon_red = create_badge_icon(0xEF, 0x44, 0x44);

        let initial_tooltip = summarize_tooltip(None);
        let state = Arc::new(Mutex::new(SharedTrayState {
            health: TrayHealth::Red,
            tooltip: initial_tooltip.clone(),
            agent_api: agent_api.clone(),
            console_url,
            master_token: master_token.clone(),
        }));

        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY_ICON;
        nid.hIcon = icon_red;
        copy_tip(&mut nid.szTip, &initial_tooltip);

        let mut added = false;
        for attempt in 0..TRAY_ADD_MAX_ATTEMPTS {
            if Shell_NotifyIconW(NIM_ADD, &nid) != 0 {
                added = true;
                break;
            }
            if attempt + 1 < TRAY_ADD_MAX_ATTEMPTS {
                std::thread::sleep(TRAY_ADD_RETRY_DELAY);
            }
        }
        if !added {
            DestroyIcon(icon_green);
            DestroyIcon(icon_yellow);
            DestroyIcon(icon_red);
            DestroyWindow(hwnd);
            return Err("Shell_NotifyIconW(NIM_ADD) failed".to_string());
        }

        let mut ctx = Box::new(TrayContext {
            state: Arc::clone(&state),
            icon_green,
            icon_yellow,
            icon_red,
            nid,
        });
        let ctx_ptr = ctx.as_mut() as *mut TrayContext as usize;
        *TRAY_CTX.lock().expect("tray ctx mutex poisoned") = Some(ctx_ptr);

        spawn_poller(hwnd as usize, state, agent_api, master_token);

        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        Shell_NotifyIconW(NIM_DELETE, &ctx.nid);
        *TRAY_CTX.lock().expect("tray ctx mutex poisoned") = None;
        DestroyIcon(ctx.icon_green);
        DestroyIcon(ctx.icon_yellow);
        DestroyIcon(ctx.icon_red);
    }

    Ok(())
}
