//! Windows shell extension (`cdylib`) — panic-isolated, zero async runtime,
//! 100 ms IPC timeout cap.
//!
//! Exports:
//! - `foldernote_shell_health_check()`
//! - `foldernote_explorer_menu_title(path_utf8, is_background)`
//! - `foldernote_explorer_invoke(path_utf8, is_background)`
//! - `DllCanUnloadNow()` / `DllGetClassObject(...)` (COM entry points for `IExplorerCommand` host)
//!
//! Uses `fn_ipc::send_request` over `\\.\pipe\foldernote-agent` capped at `DEFAULT_SHELL_TIMEOUT` (100 ms).

use fn_ipc::{send_request, Request, Response, DEFAULT_SHELL_TIMEOUT, WINDOWS_NAMED_PIPE};
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};

pub const MENU_TITLE_ADD: &str = "Add FolderNote";
pub const MENU_TITLE_EDIT: &str = "Edit FolderNote";
pub const MENU_TITLE_EDIT_CURRENT: &str = "Edit This Folder's Note";

/// GUID for the `IExplorerCommand` handler registered by `AppxManifest.xml`.
/// `{7F4B3C2D-8E9A-4B1C-9D5E-2A6F8C0B4E11}`
pub const CLSID_FOLDERNOTE_EXPLORER_CMD: &str = "{7F4B3C2D-8E9A-4B1C-9D5E-2A6F8C0B4E11}";

static DLL_REF_COUNT: AtomicUsize = AtomicUsize::new(0);

pub fn safe_entry<T, F>(fallback: T, f: F) -> T
where
    F: FnOnce() -> T,
{
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(fallback)
}

/// Ask `fn-agent` whether `path` already has a note (100 ms timeout cap).
pub fn query_has_note(path: &str) -> bool {
    let req = Request::HasNote {
        paths: vec![path.to_string()],
    };
    match send_request(WINDOWS_NAMED_PIPE, &req, DEFAULT_SHELL_TIMEOUT) {
        Ok(Response::NotePresence { present }) => present.into_iter().next().unwrap_or(false),
        _ => false,
    }
}

/// Return the context menu title for a folder or folder-background right-click.
pub fn resolve_menu_title(path: &str, is_background: bool) -> &'static str {
    if is_background {
        return MENU_TITLE_EDIT_CURRENT;
    }
    if query_has_note(path) {
        MENU_TITLE_EDIT
    } else {
        MENU_TITLE_ADD
    }
}

/// Ask `fn-agent` to open the Quick-add / full editor for `path` (100 ms timeout cap).
pub fn invoke_editor(path: &str, is_background: bool) -> bool {
    let req = Request::OpenEditor {
        path: path.to_string(),
        is_background_click: is_background,
    };
    matches!(
        send_request(WINDOWS_NAMED_PIPE, &req, DEFAULT_SHELL_TIMEOUT),
        Ok(Response::Ack)
    )
}

/// Registry `.reg` fallback snippet for Explorer verbs if sparse MSIX is unavailable.
pub fn registry_verb_fallback_script(exe_path: &str) -> String {
    let escaped = exe_path.replace('\\', "\\\\");
    format!(
        "Windows Registry Editor Version 5.00\r\n\r\n\
[HKEY_CURRENT_USER\\Software\\Classes\\Directory\\shell\\FolderNote]\r\n\
@=\"{MENU_TITLE_ADD}\"\r\n\
\"Icon\"=\"\\\"{escaped}\\\",0\"\r\n\r\n\
[HKEY_CURRENT_USER\\Software\\Classes\\Directory\\shell\\FolderNote\\command]\r\n\
@=\"\\\"{escaped}\\\" --edit \\\"%1\\\"\"\r\n\r\n\
[HKEY_CURRENT_USER\\Software\\Classes\\Directory\\Background\\shell\\FolderNote]\r\n\
@=\"{MENU_TITLE_EDIT_CURRENT}\"\r\n\
\"Icon\"=\"\\\"{escaped}\\\",0\"\r\n\r\n\
[HKEY_CURRENT_USER\\Software\\Classes\\Directory\\Background\\shell\\FolderNote\\command]\r\n\
@=\"\\\"{escaped}\\\" --edit \\\"%V\\\"\"\r\n"
    )
}

#[no_mangle]
pub extern "C" fn foldernote_shell_health_check() -> u32 {
    safe_entry(0, || 1)
}

/// Returns a newly allocated UTF-8 C string (free via `foldernote_shell_free_string`).
#[no_mangle]
pub extern "C" fn foldernote_explorer_menu_title(
    path_utf8: *const c_char,
    is_background: c_int,
) -> *mut c_char {
    safe_entry(std::ptr::null_mut(), || {
        if path_utf8.is_null() {
            return CString::new(MENU_TITLE_ADD).unwrap().into_raw();
        }
        let path = unsafe { CStr::from_ptr(path_utf8) }.to_string_lossy();
        let title = resolve_menu_title(&path, is_background != 0);
        CString::new(title).unwrap().into_raw()
    })
}

#[no_mangle]
pub extern "C" fn foldernote_explorer_invoke(
    path_utf8: *const c_char,
    is_background: c_int,
) -> c_int {
    safe_entry(0, || {
        if path_utf8.is_null() {
            return 0;
        }
        let path = unsafe { CStr::from_ptr(path_utf8) }.to_string_lossy();
        if invoke_editor(&path, is_background != 0) {
            1
        } else {
            0
        }
    })
}

#[no_mangle]
pub extern "C" fn foldernote_shell_free_string(ptr: *mut c_char) {
    if !ptr.is_null() {
        unsafe {
            let _ = CString::from_raw(ptr);
        }
    }
}

/// COM `S_OK` = 0, `S_FALSE` = 1, `CLASS_E_CLASSNOTAVAILABLE` = 0x80040111.
const S_OK: i32 = 0;
const S_FALSE: i32 = 1;
const CLASS_E_CLASSNOTAVAILABLE: i32 = 0x8004_0111u32 as i32;

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> i32 {
    safe_entry(S_FALSE, || {
        if DLL_REF_COUNT.load(Ordering::Acquire) == 0 {
            S_OK
        } else {
            S_FALSE
        }
    })
}

/// COM class-factory entry point called by `explorer.exe` when activating the
/// sparse MSIX `windows.fileExplorerContextMenus` verb.
#[no_mangle]
pub extern "system" fn DllGetClassObject(
    _rclsid: *const c_void,
    _riid: *const c_void,
    ppv: *mut *mut c_void,
) -> i32 {
    safe_entry(CLASS_E_CLASSNOTAVAILABLE, || {
        if !ppv.is_null() {
            unsafe {
                *ppv = std::ptr::null_mut();
            }
        }
        CLASS_E_CLASSNOTAVAILABLE
    })
}

/// Increment DLL ref count (called by COM class factory).
pub fn dll_add_ref() -> usize {
    DLL_REF_COUNT.fetch_add(1, Ordering::AcqRel) + 1
}

/// Decrement DLL ref count (called by COM class factory).
pub fn dll_release() -> usize {
    DLL_REF_COUNT.fetch_sub(1, Ordering::AcqRel).saturating_sub(1)
}
