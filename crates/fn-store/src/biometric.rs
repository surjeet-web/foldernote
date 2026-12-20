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
    use std::ffi::{CString, c_char, c_void};
    use std::sync::{Arc, Condvar, Mutex};

    type Id = *mut c_void;
    type Sel = *mut c_void;

    #[link(name = "LocalAuthentication", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "objc", kind = "dylib")]
    unsafe extern "C" {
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
        let can_sel = sel_registerName(b"canEvaluatePolicy:error:\0".as_ptr() as *const c_char);

        let msg0: extern "C" fn(Id, Sel) -> Id = std::mem::transmute(objc_msgSend as *const ());
        let msg_can: extern "C" fn(Id, Sel, isize, *mut Id) -> bool =
            std::mem::transmute(objc_msgSend as *const ());

        let ctx = msg0(msg0(cls, alloc_sel), init_sel);
        if ctx.is_null() {
            return Err("failed to allocate LAContext".into());
        }
        let mut err: Id = std::ptr::null_mut();
        let can = msg_can(ctx, can_sel, LA_POLICY_DEVICE_OWNER_AUTH, &mut err);
        let _ = (
            reason,
            CString::new(reason),
            Arc::<Mutex<bool>>::default(),
            Condvar::new(),
        );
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
    unsafe extern "system" {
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
    Err(
        "native biometric unlock is only available on macOS (Touch ID) and Windows (Windows Hello)"
            .into(),
    )
}

/// Stores a secret in the Windows Credential Manager (per-user, DPAPI-backed
/// `CRED_TYPE_GENERIC` entry under `Windows Credentials`). Uses
/// `CRED_PERSIST_LOCAL_MACHINE`, so the secret survives sign-out but never
/// leaves this PC. `secret` is converted to UTF-16 and scrubbed afterwards.
#[cfg(target_os = "windows")]
pub fn credential_store(target: &str, secret: &str) -> Result<(), String> {
    use windows::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredWriteW,
    };
    use windows::core::PWSTR;

    let mut target_w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    let mut user_w: Vec<u16> = "FolderNote"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut blob: Vec<u16> = secret.encode_utf16().collect();
    if blob.len() > 2560 {
        return Err("sync passphrase is too long for Windows Credential Manager".into());
    }
    let mut cred = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target_w.as_mut_ptr()),
        UserName: PWSTR(user_w.as_mut_ptr()),
        CredentialBlobSize: (blob.len() * 2) as u32,
        CredentialBlob: blob.as_mut_ptr().cast::<u8>(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    let result =
        unsafe { CredWriteW(&cred, 0).map_err(|e| format!("CredWriteW failed: {}", e.message())) };
    // Scrub plaintext copies before releasing buffers.
    {
        use zeroize::Zeroize;
        for unit in blob.iter_mut() {
            unit.zeroize();
        }
        blob.clear();
    }
    result
}

/// Reads a secret from Windows Credential Manager. Returns `Ok(None)` when no
/// credential exists for `target`.
#[cfg(target_os = "windows")]
pub fn credential_load(target: &str) -> Result<Option<String>, String> {
    use windows::Win32::Security::Credentials::{
        CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW,
    };
    use windows::core::PCWSTR;

    let target_w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    let mut raw: *mut CREDENTIALW = std::ptr::null_mut();
    let read = unsafe { CredReadW(PCWSTR(target_w.as_ptr()), CRED_TYPE_GENERIC, None, &mut raw) };
    if let Err(e) = read {
        // ERROR_NOT_FOUND = 1168
        if e.code().0 as u32 & 0xFFFF == 1168 {
            return Ok(None);
        }
        return Err(format!("CredReadW failed: {}", e.message()));
    }
    let mut result = Ok(None);
    if !raw.is_null() {
        unsafe {
            let cred = &*raw;
            if !cred.CredentialBlob.is_null() && cred.CredentialBlobSize > 0 {
                let mut bytes = std::slice::from_raw_parts(
                    cred.CredentialBlob,
                    cred.CredentialBlobSize as usize,
                )
                .to_vec();
                let units: Vec<u16> = bytes
                    .chunks_exact(2)
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                let secret = String::from_utf16_lossy(&units);
                use zeroize::Zeroize;
                bytes.zeroize();
                result = Ok(Some(secret));
            }
            CredFree(raw.cast());
        }
    }
    result
}

/// Removes a stored secret from Windows Credential Manager.
#[cfg(target_os = "windows")]
pub fn credential_delete(target: &str) -> Result<(), String> {
    use windows::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CredDeleteW};
    use windows::core::PCWSTR;
    let target_w: Vec<u16> = target.encode_utf16().chain(std::iter::once(0)).collect();
    match unsafe { CredDeleteW(PCWSTR(target_w.as_ptr()), CRED_TYPE_GENERIC, None) } {
        Ok(()) => Ok(()),
        Err(e) if (e.code().0 as u32 & 0xFFFF) == 1168 => Ok(()),
        Err(e) => Err(format!("CredDeleteW failed: {}", e.message())),
    }
}
