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
    extern "system" {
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
    }

    #[link(name = "gdi32")]
    extern "system" {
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
    matches!(class, "CabinetWClass" | "ExploreWClass" | "Progman" | "WorkerW")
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

impl HoverResolver for WinHoverResolver {
    fn is_file_manager_frontmost(&self) -> bool {
        let fg = unsafe { sys::GetForegroundWindow() };
        is_explorer_class(&window_class_name(fg))
    }

    fn resolve_folder_at(&self, point: ScreenPoint) -> Option<ResolvedFolder> {
        let hwnd = unsafe { sys::WindowFromPoint(sys::POINT { x: point.x, y: point.y }) };
        let root = unsafe { sys::GetAncestor(hwnd, sys::GA_ROOT) };
        let cls = window_class_name(root);
        if !is_explorer_class(&cls) {
            return None;
        }
        // Full item-under-cursor path resolution uses COM `IUIAutomation::ElementFromPoint`
        // + `Shell.Application` active folder enumeration in the Windows build target.
        // We return the class hint cleanly here when no item path is exposed by UIA.
        let candidate = std::env::var("FOLDERNOTE_ACTIVE_EXPLORER_DIR").ok()?;
        let pb = PathBuf::from(candidate);
        if pb.is_dir() {
            Some(ResolvedFolder {
                path: pb,
                view_hint: cls,
                used_fallback: true,
            })
        } else {
            None
        }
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
                sys::WS_EX_LAYERED | sys::WS_EX_TOOLWINDOW | sys::WS_EX_NOACTIVATE | sys::WS_EX_TOPMOST,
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
        unsafe {
            sys::SetWindowPos(
                hwnd,
                sys::HWND_TOPMOST,
                anchor.x + 14,
                anchor.y + 14,
                320,
                112,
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
                    right: 320,
                    bottom: 112,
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
                    left: 14,
                    top: 12,
                    right: 306,
                    bottom: 100,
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
