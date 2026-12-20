//! Native Windows Explorer hover resolver & layered non-activating Peek Card renderer.
//!
//! Uses `GetCursorPos` (top-left virtual screen origin), `WindowFromPoint`,
//! `GetClassNameW` (`CabinetWClass` / `ExploreWClass` / `Progman` / `WorkerW`),
//! and a lightweight `WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST`
//! popup window so no WebView stays warm in memory.

#![cfg(target_os = "windows")]

use crate::{HoverResolver, NativePeekRenderer, PeekCardPayload, ResolvedFolder, ScreenPoint};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::ptr;

#[allow(non_camel_case_types, non_snake_case, dead_code)]
mod sys {
    pub type HWND = isize;
    pub type HDC = isize;
    pub type HINSTANCE = isize;
    pub type HMENU = isize;
    pub type HFONT = isize;
    pub type HBRUSH = isize;
    pub type BOOL = i32;
    pub type DWORD = u32;
    pub type UINT = u32;
    pub type ATOM = u16;
    pub type COLORREF = u32;
    pub type LPCWSTR = *const u16;
    pub type LPVOID = *mut core::ffi::c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct POINT {
        pub x: i32,
        pub y: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct RECT {
        pub left: i32,
        pub top: i32,
        pub right: i32,
        pub bottom: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct MONITORINFO {
        pub cbSize: DWORD,
        pub rcMonitor: RECT,
        pub rcWork: RECT,
        pub dwFlags: DWORD,
    }

    pub type HMONITOR = isize;
    pub type DPI_AWARENESS_CONTEXT = isize;
    pub const MONITOR_DEFAULTTONEAREST: DWORD = 2;
    pub const DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2: DPI_AWARENESS_CONTEXT = -4;
    pub const VK_ESCAPE: i32 = 0x1B;

    pub const GA_ROOT: UINT = 2;
    pub const WS_POPUP: DWORD = 0x8000_0000;
    pub const WS_EX_TOPMOST: DWORD = 0x0000_0008;
    pub const WS_EX_TOOLWINDOW: DWORD = 0x0000_0080;
    pub const WS_EX_LAYERED: DWORD = 0x0008_0000;
    pub const WS_EX_NOACTIVATE: DWORD = 0x0800_0000;
    pub const LWA_ALPHA: DWORD = 0x0000_0002;
    pub const SW_SHOWNOACTIVATE: i32 = 4;
    pub const SW_HIDE: i32 = 0;
    pub const SWP_NOACTIVATE: UINT = 0x0010;
    pub const SWP_SHOWWINDOW: UINT = 0x0040;
    pub const HWND_TOPMOST: HWND = -1;
    pub const TRANSPARENT_BK: i32 = 1;
    pub const DT_LEFT: UINT = 0x0000_0000;
    pub const DT_WORDBREAK: UINT = 0x0000_0010;

    #[link(name = "user32")]
    unsafe extern "system" {
        pub fn GetCursorPos(lpPoint: *mut POINT) -> BOOL;
        pub fn WindowFromPoint(point: POINT) -> HWND;
        pub fn GetAncestor(hwnd: HWND, gaFlags: UINT) -> HWND;
        pub fn GetForegroundWindow() -> HWND;
        pub fn GetClassNameW(hWnd: HWND, lpClassName: *mut u16, nMaxCount: i32) -> i32;
        pub fn CreateWindowExW(
            dwExStyle: DWORD,
            lpClassName: LPCWSTR,
            lpWindowName: LPCWSTR,
            dwStyle: DWORD,
            X: i32,
            Y: i32,
            nWidth: i32,
            nHeight: i32,
            hWndParent: HWND,
            hMenu: HMENU,
            hInstance: HINSTANCE,
            lpParam: LPVOID,
        ) -> HWND;
        pub fn SetLayeredWindowAttributes(
            hwnd: HWND,
            crKey: COLORREF,
            bAlpha: u8,
            dwFlags: DWORD,
        ) -> BOOL;
        pub fn SetWindowPos(
            hWnd: HWND,
            hWndInsertAfter: HWND,
            X: i32,
            Y: i32,
            cx: i32,
            cy: i32,
            uFlags: UINT,
        ) -> BOOL;
        pub fn ShowWindow(hWnd: HWND, nCmdShow: i32) -> BOOL;
        pub fn GetDC(hWnd: HWND) -> HDC;
        pub fn ReleaseDC(hWnd: HWND, hDC: HDC) -> i32;
        pub fn FillRect(hDC: HDC, lprc: *const RECT, hbr: HBRUSH) -> i32;
        pub fn DrawTextW(
            hdc: HDC,
            lpchText: LPCWSTR,
            cchText: i32,
            lprc: *mut RECT,
            format: UINT,
        ) -> i32;
        pub fn MonitorFromPoint(pt: POINT, dwFlags: DWORD) -> HMONITOR;
        pub fn GetMonitorInfoW(hMonitor: HMONITOR, lpmi: *mut MONITORINFO) -> BOOL;
        pub fn GetDpiForWindow(hwnd: HWND) -> UINT;
        pub fn SetProcessDpiAwarenessContext(value: DPI_AWARENESS_CONTEXT) -> BOOL;
        pub fn GetAsyncKeyState(vKey: i32) -> i16;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        pub fn CreateSolidBrush(color: COLORREF) -> HBRUSH;
        pub fn DeleteObject(ho: isize) -> BOOL;
        pub fn SetBkMode(hdc: HDC, mode: i32) -> i32;
        pub fn SetTextColor(hdc: HDC, color: COLORREF) -> COLORREF;
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn window_class_name(hwnd: sys::HWND) -> String {
    if hwnd == 0 {
        return String::new();
    }
    let mut buf = [0u16; 128];
    let len = unsafe { sys::GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

fn is_explorer_class(class: &str) -> bool {
    matches!(
        class,
        "CabinetWClass" | "ExploreWClass" | "Progman" | "WorkerW"
    )
}

/// Returns current global pointer position (top-left virtual screen origin).
pub fn current_cursor_top_left() -> Option<ScreenPoint> {
    let mut pt = sys::POINT { x: 0, y: 0 };
    if unsafe { sys::GetCursorPos(&mut pt) } != 0 {
        Some(ScreenPoint { x: pt.x, y: pt.y })
    } else {
        None
    }
}

/// Opts this process into Per-Monitor-V2 DPI awareness so the layered Peek Card
/// and pointer hit-testing use physical pixels on mixed-DPI multi-monitor setups.
/// Must run once, before any window is created. Returns false on Windows < 10 1703
/// (the caller then keeps the system's DPI virtualisation).
pub fn enable_per_monitor_dpi_awareness() -> bool {
    unsafe {
        sys::SetProcessDpiAwarenessContext(sys::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) != 0
    }
}

/// True while the physical Escape key is down; the agent loop polls this to
/// dismiss the Peek Card without activating its window.
pub fn escape_pressed() -> bool {
    (unsafe { sys::GetAsyncKeyState(sys::VK_ESCAPE) } as u16 & 0x8000) != 0
}

/// Computes the scaled card rectangle next to `anchor`, flipped/clamped so it
/// stays inside the work area of the monitor that contains the pointer.
fn place_card(anchor: ScreenPoint, dpi: u32) -> (i32, i32, i32, i32) {
    let scale = |v: i32| -> i32 { (i64::from(v) * i64::from(dpi) / 96) as i32 };
    let width = scale(320).max(160);
    let height = scale(112).max(56);
    let gap = scale(14);
    let mut x = anchor.x + gap;
    let mut y = anchor.y + gap;

    let hmon = unsafe {
        sys::MonitorFromPoint(
            sys::POINT {
                x: anchor.x,
                y: anchor.y,
            },
            sys::MONITOR_DEFAULTTONEAREST,
        )
    };
    let mut info: sys::MONITORINFO = unsafe { std::mem::zeroed() };
    info.cbSize = std::mem::size_of::<sys::MONITORINFO>() as u32;
    if hmon != 0 && unsafe { sys::GetMonitorInfoW(hmon, &mut info) } != 0 {
        let work = info.rcWork;
        // Prefer below-right; flip above/left when the card would clip the edge.
        if x + width > work.right {
            x = anchor.x - width - gap;
        }
        if y + height > work.bottom {
            y = anchor.y - height - gap;
        }
        x = x.clamp(work.left, (work.right - width).max(work.left));
        y = y.clamp(work.top, (work.bottom - height).max(work.top));
    }
    (x, y, width, height)
}

pub struct WinHoverResolver;

impl WinHoverResolver {
    pub fn new() -> Self {
        Self
    }
}

impl Default for WinHoverResolver {
    fn default() -> Self {
        Self::new()
    }
}

/// `CLSID_ShellWindows` — the registered Shell windows collection.
const SHELL_WINDOWS_CLSID: windows::core::GUID =
    windows::core::GUID::from_u128(0x9ba0_5972_f6a8_11cf_a442_00a0_c90a_8f39);

/// Converts an Explorer `LocationURL` (`file:///C:/Users/...`) into a filesystem path.
fn file_url_to_path(url: &str) -> Option<PathBuf> {
    let raw = url.strip_prefix("file://")?;
    let decoded = percent_decode(raw);
    if decoded.is_empty() {
        return None;
    }
    if let Some(local) = decoded.strip_prefix('/') {
        // file:///C:/Users/... -> C:\Users\...
        Some(PathBuf::from(local.replace('/', "\\")))
    } else {
        // file://server/share -> \\server\share
        let unc = decoded.replace('/', "\\");
        Some(PathBuf::from(format!("\\\\{unc}")))
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (hi, lo) {
                out.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Returns the folder currently open in the Explorer window `root_hwnd`, using
/// the Shell's `IShellWindows` collection and the browser's `LocationURL`.
fn active_explorer_folder(root_hwnd: sys::HWND) -> Option<PathBuf> {
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Shell::{IShellWindows, IWebBrowser2, SWC_BROWSER, SWFO_NEEDDISPATCH};
    use windows::core::Interface;
    unsafe {
        // Returns S_FALSE or RPC_E_CHANGED_MODE if COM is already initialised on
        // this thread; both are harmless for the calls below.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let shell_windows: IShellWindows =
            CoCreateInstance(&SHELL_WINDOWS_CLSID, None, CLSCTX_ALL).ok()?;
        let loc = VARIANT::default();
        let root = VARIANT::default();
        let mut out_hwnd = 0i32;
        let disp = shell_windows
            .FindWindowSW(&loc, &root, SWC_BROWSER, &mut out_hwnd, SWFO_NEEDDISPATCH)
            .ok()?;
        let browser: IWebBrowser2 = disp.cast().ok()?;
        // Only use the browser if it is the Explorer window under the cursor.
        let browser_hwnd = browser.HWND().map(|h| h.0).unwrap_or(0);
        if browser_hwnd != 0 && browser_hwnd != root_hwnd && out_hwnd as isize != root_hwnd {
            return None;
        }
        let url = String::try_from(browser.LocationURL().ok()?).ok()?;
        file_url_to_path(&url)
    }
}

/// Best-effort name of the shell item under the pointer via UI Automation.
fn ui_automation_item_name(point: ScreenPoint) -> Option<String> {
    use windows::Win32::System::Com::{
        CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation};
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let automation: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL).ok()?;
        let element = automation
            .ElementFromPoint(windows::Win32::Foundation::POINT {
                x: point.x,
                y: point.y,
            })
            .ok()?;
        let name = String::try_from(element.CurrentName().ok()?).ok()?;
        let trimmed = name.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    }
}

impl HoverResolver for WinHoverResolver {
    fn is_file_manager_frontmost(&self) -> bool {
        let fg = unsafe { sys::GetForegroundWindow() };
        is_explorer_class(&window_class_name(fg))
    }

    fn resolve_folder_at(&self, point: ScreenPoint) -> Option<ResolvedFolder> {
        let hwnd = unsafe {
            sys::WindowFromPoint(sys::POINT {
                x: point.x,
                y: point.y,
            })
        };
        let root = unsafe { sys::GetAncestor(hwnd, sys::GA_ROOT) };
        let cls = window_class_name(root);
        if !is_explorer_class(&cls) {
            return None;
        }

        // 1. Active Explorer tab folder comes from the real Shell COM API.
        let mut folder = active_explorer_folder(root).filter(|p| p.is_dir())?;
        let mut used_fallback = false;

        // 2. If UI Automation reports the label of a child folder under the
        //    pointer (e.g. `Client Assets`), resolve that subfolder instead.
        if cls == "CabinetWClass" || cls == "ExploreWClass" {
            if let Some(name) = ui_automation_item_name(point) {
                if !name.contains(['/', '\\']) {
                    let child = folder.join(&name);
                    if child.is_dir() {
                        folder = child;
                    } else {
                        used_fallback = true;
                    }
                } else {
                    used_fallback = true;
                }
            } else {
                used_fallback = true;
            }
        }

        Some(ResolvedFolder {
            path: folder,
            view_hint: cls,
            used_fallback,
        })
    }
}

/// Lightweight layered popup window Peek Card renderer (`WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`).
pub struct WinLayeredPeekRenderer {
    hwnd: std::sync::Mutex<sys::HWND>,
}

impl WinLayeredPeekRenderer {
    pub fn new() -> Self {
        Self {
            hwnd: std::sync::Mutex::new(0),
        }
    }

    fn ensure_window(&self) -> sys::HWND {
        let mut guard = self.hwnd.lock().unwrap();
        if *guard != 0 {
            return *guard;
        }
        let cls = to_wide("STATIC");
        let title = to_wide("FolderNotePeek");
        let hwnd = unsafe {
            sys::CreateWindowExW(
                sys::WS_EX_LAYERED
                    | sys::WS_EX_TOOLWINDOW
                    | sys::WS_EX_NOACTIVATE
                    | sys::WS_EX_TOPMOST,
                cls.as_ptr(),
                title.as_ptr(),
                sys::WS_POPUP,
                0,
                0,
                320,
                112,
                0,
                0,
                0,
                ptr::null_mut(),
            )
        };
        if hwnd != 0 {
            unsafe {
                sys::SetLayeredWindowAttributes(hwnd, 0, 245, sys::LWA_ALPHA);
            }
            *guard = hwnd;
        }
        hwnd
    }
}

impl Default for WinLayeredPeekRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl NativePeekRenderer for WinLayeredPeekRenderer {
    fn show(&self, payload: &PeekCardPayload, anchor: ScreenPoint) {
        let hwnd = self.ensure_window();
        if hwnd == 0 {
            return;
        }
        let dpi = unsafe {
            let d = sys::GetDpiForWindow(hwnd);
            if d == 0 { 96 } else { d }
        };
        let (x, y, width, height) = place_card(anchor, dpi);
        let pad_x = (14 * dpi / 96).max(6) as i32;
        let pad_y = (12 * dpi / 96).max(6) as i32;
        unsafe {
            sys::SetWindowPos(
                hwnd,
                sys::HWND_TOPMOST,
                x,
                y,
                width,
                height,
                sys::SWP_NOACTIVATE | sys::SWP_SHOWWINDOW,
            );
            sys::ShowWindow(hwnd, sys::SW_SHOWNOACTIVATE);

            let hdc = sys::GetDC(hwnd);
            if hdc != 0 {
                // Warm stone surface #F0F0EE (BGR: 0x00EEF0F0)
                let bg = sys::CreateSolidBrush(0x00EE_F0F0);
                let rect = sys::RECT {
                    left: 0,
                    top: 0,
                    right: width,
                    bottom: height,
                };
                sys::FillRect(hdc, &rect, bg);
                sys::DeleteObject(bg);

                sys::SetBkMode(hdc, sys::TRANSPARENT_BK);
                // Charcoal ink #171716 (BGR: 0x00161717)
                sys::SetTextColor(hdc, 0x0016_1717);
                let text = format!(
                    "{}\n{}\n{}",
                    payload.title,
                    payload.summary,
                    payload.stats_line.as_deref().unwrap_or("")
                );
                let wide = to_wide(&text);
                let mut text_rect = sys::RECT {
                    left: pad_x,
                    top: pad_y,
                    right: width - pad_x,
                    bottom: height - pad_y,
                };
                sys::DrawTextW(
                    hdc,
                    wide.as_ptr(),
                    -1,
                    &mut text_rect,
                    sys::DT_LEFT | sys::DT_WORDBREAK,
                );
                sys::ReleaseDC(hwnd, hdc);
            }
        }
    }

    fn hide(&self) {
        let hwnd = *self.hwnd.lock().unwrap();
        if hwnd != 0 {
            unsafe {
                sys::ShowWindow(hwnd, sys::SW_HIDE);
            }
        }
    }
}
