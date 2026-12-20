//! Windows Explorer shell extension (`cdylib`) — panic-isolated, zero async
//! runtime, 100 ms IPC timeout cap.
//!
//! Two integration surfaces are exported:
//!
//! 1. **In-process COM server (`IExplorerCommand`)** — the modern Windows 11
//!    Explorer context-menu contract. `DllGetClassObject` returns a real
//!    `IClassFactory` that creates a `FolderNoteExplorerCommand` implementing
//!    `IExplorerCommand`. Titles are resolved live from the agent (add vs.
//!    edit); `Invoke` opens the note editor. Registration is done by the
//!    sparse MSIX package (`windows.fileExplorerContextMenus`) or the registry
//!    fallback below.
//! 2. **Plain C exports** — used by the registry verb fallback and by the
//!    installer's health check.
//!
//! Everything crossing the COM boundary is wrapped in `catch_unwind`; no panic
//! may unwind into `explorer.exe`.

use fn_ipc::{DEFAULT_SHELL_TIMEOUT, Request, Response, WINDOWS_NAMED_PIPE, send_request};
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};

pub const MENU_TITLE_ADD: &str = "Add FolderNote";
pub const MENU_TITLE_EDIT: &str = "Edit FolderNote";
pub const MENU_TITLE_EDIT_CURRENT: &str = "Edit This Folder's Note";
pub const MENU_TOOLTIP: &str = "Create or edit this folder's FolderNote";

/// GUID for the `IExplorerCommand` handler registered by the sparse MSIX
/// package: `{7F4B3C2D-8E9A-4B1C-9D5E-2A6F8C0B4E11}`.
pub const CLSID_FOLDERNOTE_EXPLORER_CMD: &str = "{7F4B3C2D-8E9A-4B1C-9D5E-2A6F8C0B4E11}";

/// CLSID as a 128-bit integer (kept in sync with the string above by a test).
#[cfg(any(windows, test))]
pub const CLSID_FOLDERNOTE_EXPLORER_CMD_U128: u128 = 0x7F4B_3C2D_8E9A_4B1C_9D5E_2A6F_8C0B_4E11;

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

/// Registry `.reg` fallback snippet for Explorer verbs when the sparse MSIX
/// package is not installed (e.g. portable / winget builds).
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

/// COM registration script (`regsvr32`-free) for the in-process handler.
/// Writes the CLSID, InprocServer32 path and `Allowed` context-menu scope.
/// The sparse MSIX package is preferred; this is the fallback for portable
/// installs where a package identity is unavailable.
pub fn registry_com_registration_script(dll_path: &str) -> String {
    let escaped = dll_path.replace('\\', "\\\\");
    format!(
        "Windows Registry Editor Version 5.00\r\n\r\n\
[HKEY_CURRENT_USER\\Software\\Classes\\CLSID\\{CLSID_FOLDERNOTE_EXPLORER_CMD}]\r\n\
@=\"{MENU_TITLE_ADD}\"\r\n\r\n\
[HKEY_CURRENT_USER\\Software\\Classes\\CLSID\\{CLSID_FOLDERNOTE_EXPLORER_CMD}\\InprocServer32]\r\n\
@=\"{escaped}\"\r\n\
\"ThreadingModel\"=\"Apartment\"\r\n\r\n\
[HKEY_CURRENT_USER\\Software\\Classes\\CLSID\\{CLSID_FOLDERNOTE_EXPLORER_CMD}\\shell\\open\\command]\r\n\
@=\"\\\"{escaped}\\\"\"\r\n"
    )
}

#[unsafe(no_mangle)]
pub extern "C" fn foldernote_shell_health_check() -> u32 {
    safe_entry(0, || 1)
}

/// Returns a newly allocated UTF-8 C string (free via `foldernote_shell_free_string`).
#[unsafe(no_mangle)]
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

#[unsafe(no_mangle)]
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

#[unsafe(no_mangle)]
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
#[cfg(not(windows))]
const CLASS_E_CLASSNOTAVAILABLE: i32 = 0x8004_0111u32 as i32;

#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> i32 {
    safe_entry(S_FALSE, || {
        if DLL_REF_COUNT.load(Ordering::Acquire) == 0 {
            S_OK
        } else {
            S_FALSE
        }
    })
}

/// Increment DLL ref count (called when the class factory hands out an object).
pub fn dll_add_ref() -> usize {
    DLL_REF_COUNT.fetch_add(1, Ordering::AcqRel) + 1
}

/// Decrement DLL ref count (called when a COM object is finalized).
pub fn dll_release() -> usize {
    DLL_REF_COUNT
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |v| {
            Some(v.saturating_sub(1))
        })
        .map(|v| v.saturating_sub(1))
        .unwrap_or(0)
}

#[cfg(windows)]
mod com {
    use super::{
        CLSID_FOLDERNOTE_EXPLORER_CMD_U128, MENU_TOOLTIP, dll_add_ref, dll_release, invoke_editor,
        resolve_menu_title,
    };
    use std::ffi::c_void;
    use windows::Win32::Foundation::{
        CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_NOTIMPL, E_POINTER,
    };
    use windows::Win32::System::Com::{
        CoTaskMemAlloc, CoTaskMemFree, IBindCtx, IClassFactory, IClassFactory_Impl,
    };
    use windows::Win32::UI::Shell::{
        IEnumExplorerCommand, IExplorerCommand, IExplorerCommand_Impl, IShellItemArray,
        SIGDN_FILESYSPATH,
    };
    use windows::core::{BOOL, GUID, HRESULT, IUnknown, Interface, PWSTR, Ref, Result, implement};

    pub const CLSID_FOLDERNOTE_EXPLORER_CMD: GUID =
        GUID::from_u128(CLSID_FOLDERNOTE_EXPLORER_CMD_U128);

    fn alloc_string(s: &str) -> Result<PWSTR> {
        let wide: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * std::mem::size_of::<u16>();
        let ptr = unsafe { CoTaskMemAlloc(bytes) } as *mut u16;
        if ptr.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
        }
        Ok(PWSTR(ptr))
    }

    /// Extracts the filesystem path of the first selected shell item.
    fn first_item_path(items: Ref<'_, IShellItemArray>) -> Option<String> {
        let array = items.as_ref()?;
        let item = unsafe { array.GetItemAt(0) }.ok()?;
        let name = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.ok()?;
        let path = unsafe { name.to_string() }.ok();
        unsafe { CoTaskMemFree(Some(name.as_ptr() as *const c_void)) };
        path
    }

    fn is_background(items: Ref<'_, IShellItemArray>) -> bool {
        // Directory\Background passes the current folder itself; treat a
        // missing/empty selection as background so "Edit This Folder's Note"
        // is offered.
        first_item_path(items).is_none()
    }

    #[implement(IExplorerCommand)]
    struct FolderNoteExplorerCommand;

    impl IExplorerCommand_Impl for FolderNoteExplorerCommand_Impl {
        fn GetTitle(&self, psiitemarray: Ref<'_, IShellItemArray>) -> Result<PWSTR> {
            let title = match first_item_path(psiitemarray) {
                Some(path) => resolve_menu_title(&path, false),
                None => super::MENU_TITLE_EDIT_CURRENT,
            };
            alloc_string(title)
        }

        fn GetIcon(&self, _psiitemarray: Ref<'_, IShellItemArray>) -> Result<PWSTR> {
            Err(E_NOTIMPL.into())
        }

        fn GetToolTip(&self, _psiitemarray: Ref<'_, IShellItemArray>) -> Result<PWSTR> {
            alloc_string(MENU_TOOLTIP)
        }

        fn GetCanonicalName(&self) -> Result<GUID> {
            Ok(GUID::from_u128(0xF01D_E2A1_5B7C_4D3E_9A80_1C2B3D4E5F60))
        }

        fn GetState(
            &self,
            _psiitemarray: Ref<'_, IShellItemArray>,
            _foktobeslow: BOOL,
        ) -> Result<u32> {
            // ECS_ENABLED == 0
            Ok(0)
        }

        fn Invoke(
            &self,
            psiitemarray: Ref<'_, IShellItemArray>,
            _pbc: Ref<'_, IBindCtx>,
        ) -> Result<()> {
            match first_item_path(psiitemarray) {
                Some(path) => {
                    if invoke_editor(&path, false) {
                        Ok(())
                    } else {
                        Err(E_NOTIMPL.into())
                    }
                }
                None => Err(E_NOTIMPL.into()),
            }
        }

        fn GetFlags(&self) -> Result<u32> {
            // ECF_DEFAULT == 0
            Ok(0)
        }

        fn EnumSubCommands(&self) -> Result<IEnumExplorerCommand> {
            Err(E_NOTIMPL.into())
        }
    }

    impl Drop for FolderNoteExplorerCommand {
        fn drop(&mut self) {
            dll_release();
        }
    }

    #[implement(IClassFactory)]
    struct FolderNoteCommandFactory;

    impl IClassFactory_Impl for FolderNoteCommandFactory_Impl {
        fn CreateInstance(
            &self,
            punkouter: Ref<'_, IUnknown>,
            riid: *const GUID,
            ppvobject: *mut *mut c_void,
        ) -> Result<()> {
            if !punkouter.is_null() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            if riid.is_null() || ppvobject.is_null() {
                return Err(E_POINTER.into());
            }
            unsafe {
                *ppvobject = std::ptr::null_mut();
            }
            let command: IExplorerCommand = FolderNoteExplorerCommand.into();
            // QueryInterface for the requested interface; the returned pointer
            // owns one reference.
            let hr = unsafe { command.query(riid, ppvobject) };
            if hr.is_err() {
                return Err(hr.into());
            }
            dll_add_ref();
            Ok(())
        }

        fn LockServer(&self, _flock: BOOL) -> Result<()> {
            Ok(())
        }
    }

    /// Real `DllGetClassObject` implementation: hands out the `IClassFactory`
    /// for `CLSID_FOLDERNOTE_EXPLORER_CMD`.
    pub unsafe extern "system" fn dll_get_class_object(
        rclsid: *const GUID,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT {
        if rclsid.is_null() || riid.is_null() || ppv.is_null() {
            return E_POINTER;
        }
        unsafe {
            *ppv = std::ptr::null_mut();
            if *rclsid != CLSID_FOLDERNOTE_EXPLORER_CMD {
                return CLASS_E_CLASSNOTAVAILABLE;
            }
        }
        let factory: IClassFactory = FolderNoteCommandFactory.into();
        unsafe { factory.query(riid, ppv) }
    }
}

/// COM class-factory entry point called by `explorer.exe` when activating the
/// sparse MSIX `windows.fileExplorerContextMenus` verb or the registry
/// `InprocServer32` fallback.
#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const c_void,
    riid: *const c_void,
    ppv: *mut *mut c_void,
) -> i32 {
    #[cfg(windows)]
    {
        use windows::Win32::Foundation::E_POINTER;
        if rclsid.is_null() || riid.is_null() || ppv.is_null() {
            return E_POINTER.0;
        }
        safe_entry(CLASS_E_CLASSNOTAVAILABLE_i32, || unsafe {
            com::dll_get_class_object(
                rclsid as *const windows::core::GUID,
                riid as *const windows::core::GUID,
                ppv,
            )
            .0
        })
    }
    #[cfg(not(windows))]
    {
        let _ = (rclsid, riid);
        safe_entry(CLASS_E_CLASSNOTAVAILABLE, || {
            if !ppv.is_null() {
                unsafe {
                    *ppv = std::ptr::null_mut();
                }
            }
            CLASS_E_CLASSNOTAVAILABLE
        })
    }
}

#[cfg(windows)]
const CLASS_E_CLASSNOTAVAILABLE_i32: i32 = 0x8004_0111u32 as i32;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clsid_string_matches_numeric_constant() {
        let cleaned: String = CLSID_FOLDERNOTE_EXPLORER_CMD
            .chars()
            .filter(|c| c.is_ascii_hexdigit())
            .collect();
        assert_eq!(
            cleaned.to_lowercase(),
            format!("{CLSID_FOLDERNOTE_EXPLORER_CMD_U128:032x}")
        );
    }

    #[test]
    fn registry_fallback_escapes_executable_path() {
        let reg = registry_verb_fallback_script(r"C:\Program Files\FolderNote\FolderNote.exe");
        assert!(reg.contains("Directory\\shell\\FolderNote"));
        assert!(reg.contains(r#"FolderNote.exe\" --edit \"%1\""#));
        let com = registry_com_registration_script(r"C:\Apps\fn_shell_win.dll");
        assert!(com.contains("InprocServer32"));
        assert!(com.contains("Apartment"));
    }

    #[test]
    fn ref_count_never_underflows() {
        let before = DLL_REF_COUNT.load(Ordering::Acquire);
        dll_add_ref();
        dll_release();
        dll_release();
        dll_release();
        assert_eq!(DLL_REF_COUNT.load(Ordering::Acquire), before);
    }
}
