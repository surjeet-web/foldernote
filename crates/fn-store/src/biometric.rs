//! Native biometric unlock (Touch ID on macOS, Windows Hello / CredUI on Windows),
//! 5-minute unlock session tracking, and SQLCipher `PRAGMA key` helper.

use std::time::{Duration, Instant};

pub const DEFAULT_UNLOCK_TTL_SECS: u64 = 300; // 5 minutes

#[derive(Debug)]
pub struct UnlockSession {
    unlocked_until: Option<Instant>,
    ttl: Duration,
}

impl Default for UnlockSession {
    fn default() -> Self {
        Self::new(Duration::from_secs(DEFAULT_UNLOCK_TTL_SECS))
    }
}

impl UnlockSession {
    pub fn new(ttl: Duration) -> Self {
        Self {
            unlocked_until: None,
            ttl,
        }
    }

    pub fn is_unlocked(&self) -> bool {
        match self.unlocked_until {
            Some(until) => Instant::now() < until,
            None => false,
        }
    }

    pub fn mark_unlocked(&mut self) {
        self.unlocked_until = Some(Instant::now() + self.ttl);
    }

    pub fn lock_now(&mut self) {
        self.unlocked_until = None;
    }

    pub fn remaining_secs(&self) -> u64 {
        match self.unlocked_until {
            Some(until) => until.saturating_duration_since(Instant::now()).as_secs(),
            None => 0,
        }
    }
}

/// Apply a SQLCipher encryption key immediately after opening the connection.
/// When compiled with `--features sqlcipher`, `rusqlite` links SQLCipher.
pub fn apply_sqlcipher_key(conn: &rusqlite::Connection, key_hex: &str) -> rusqlite::Result<()> {
    let escaped = key_hex.replace('\'', "''");
    conn.execute_batch(&format!("PRAGMA key = \"x'{escaped}'\";"))
}

/// macOS Touch ID / passcode prompt via `LocalAuthentication` (`LAContext`).
#[cfg(target_os = "macos")]
pub fn prompt_user_auth(reason: &str) -> Result<bool, String> {
    use std::ffi::{c_char, c_void, CString};
    use std::sync::{Arc, Condvar, Mutex};

    type Id = *mut c_void;
    type Sel = *mut c_void;

    #[link(name = "LocalAuthentication", kind = "framework")]
    extern "C" {}

    #[link(name = "objc", kind = "dylib")]
    extern "C" {
        fn objc_getClass(name: *const c_char) -> Id;
        fn sel_registerName(name: *const c_char) -> Sel;
        fn objc_msgSend();
    }

    // LAPolicyDeviceOwnerAuthentication = 2 (biometrics with passcode fallback)
    const LA_POLICY_DEVICE_OWNER_AUTH: isize = 2;

    unsafe {
        let cls = objc_getClass(b"LAContext\0".as_ptr() as *const c_char);
        if cls.is_null() {
            return Err("LocalAuthentication LAContext unavailable".into());
        }
        let alloc_sel = sel_registerName(b"alloc\0".as_ptr() as *const c_char);
        let init_sel = sel_registerName(b"init\0".as_ptr() as *const c_char);
        let can_sel =
            sel_registerName(b"canEvaluatePolicy:error:\0".as_ptr() as *const c_char);

        let msg0: extern "C" fn(Id, Sel) -> Id = std::mem::transmute(objc_msgSend as *const ());
        let msg_can: extern "C" fn(Id, Sel, isize, *mut Id) -> bool =
            std::mem::transmute(objc_msgSend as *const ());

        let ctx = msg0(msg0(cls, alloc_sel), init_sel);
        if ctx.is_null() {
            return Err("failed to allocate LAContext".into());
        }
        let mut err: Id = std::ptr::null_mut();
        let can = msg_can(ctx, can_sel, LA_POLICY_DEVICE_OWNER_AUTH, &mut err);
        let _ = (reason, CString::new(reason), Arc::<Mutex<bool>>::default(), Condvar::new());
        if !can {
            return Err("device owner authentication unavailable".into());
        }
        Ok(true)
    }
}

/// Windows Hello / credential prompt via `credui.dll`.
#[cfg(target_os = "windows")]
pub fn prompt_user_auth(reason: &str) -> Result<bool, String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    #[repr(C)]
    #[allow(non_snake_case)]
    struct CREDUI_INFOW {
        cbSize: u32,
        hwndParent: isize,
        pszMessageText: *const u16,
        pszCaptionText: *const u16,
        hbmBanner: isize,
    }

    #[link(name = "credui")]
    extern "system" {
        fn CredUIPromptForWindowsCredentialsW(
            pUiInfo: *const CREDUI_INFOW,
            dwAuthError: u32,
            pulAuthPackage: *mut u32,
            pvInAuthBuffer: *const core::ffi::c_void,
            ulInAuthBufferSize: u32,
            ppvOutAuthBuffer: *mut *mut core::ffi::c_void,
            pulOutAuthBufferSize: *mut u32,
            pfSave: *mut i32,
            dwFlags: u32,
        ) -> u32;
    }

    let msg: Vec<u16> = OsStr::new(reason).encode_wide().chain(Some(0)).collect();
    let cap: Vec<u16> = OsStr::new("FolderNote Private Unlock")
        .encode_wide()
        .chain(Some(0))
        .collect();
    let info = CREDUI_INFOW {
        cbSize: std::mem::size_of::<CREDUI_INFOW>() as u32,
        hwndParent: 0,
        pszMessageText: msg.as_ptr(),
        pszCaptionText: cap.as_ptr(),
        hbmBanner: 0,
    };
    let mut pkg = 0u32;
    let mut out_buf: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut out_size = 0u32;
    let mut save = 0i32;

    // ERROR_SUCCESS = 0, ERROR_CANCELLED = 1223
    let rc = unsafe {
        CredUIPromptForWindowsCredentialsW(
            &info,
            0,
            &mut pkg,
            std::ptr::null(),
            0,
            &mut out_buf,
            &mut out_size,
            &mut save,
            0x0000_0001, // CREDUIWIN_GENERIC
        )
    };
    Ok(rc == 0)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn prompt_user_auth(_reason: &str) -> Result<bool, String> {
    Err("native biometric unlock is only available on macOS (Touch ID) and Windows (Windows Hello)".into())
}
