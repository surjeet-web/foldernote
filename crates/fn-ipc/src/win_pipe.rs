//! Real Windows Named Pipe transport for `fn-ipc`.
//! Used by `fn-agent` (server), `fn-shell-win` (100 ms capped client), and `fnote` CLI.
//!
//! Security: the server pipe is created with a protected DACL that grants
//! access only to `SYSTEM` and the current user's SID, and with
//! `PIPE_REJECT_REMOTE_CLIENTS` so no other local account or remote SMB client
//! can talk to the agent. The descriptor string is built at runtime from the
//! process token; nothing is hard-coded.

#![cfg(windows)]

use std::io::{self, Read, Write};
use std::os::windows::ffi::OsStrExt;
use std::ptr;
use std::time::Duration;

#[allow(non_camel_case_types, non_snake_case, dead_code)]
mod sys {
    pub type HANDLE = isize;
    pub type BOOL = i32;
    pub type DWORD = u32;
    pub type LPCWSTR = *const u16;
    pub type LPVOID = *mut core::ffi::c_void;

    pub const INVALID_HANDLE_VALUE: HANDLE = -1;
    pub const PIPE_ACCESS_DUPLEX: DWORD = 0x0000_0003;
    pub const PIPE_TYPE_BYTE: DWORD = 0x0000_0000;
    pub const PIPE_READMODE_BYTE: DWORD = 0x0000_0000;
    pub const PIPE_WAIT: DWORD = 0x0000_0000;
    pub const PIPE_UNLIMITED_INSTANCES: DWORD = 255;
    pub const ERROR_PIPE_CONNECTED: DWORD = 535;
    pub const PIPE_REJECT_REMOTE_CLIENTS: DWORD = 0x0000_0008;

    pub const GENERIC_READ: DWORD = 0x8000_0000;
    pub const GENERIC_WRITE: DWORD = 0x4000_0000;
    pub const OPEN_EXISTING: DWORD = 3;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        pub fn CreateNamedPipeW(
            lpName: LPCWSTR,
            dwOpenMode: DWORD,
            dwPipeMode: DWORD,
            nMaxInstances: DWORD,
            nOutBufferSize: DWORD,
            nInBufferSize: DWORD,
            nDefaultTimeOut: DWORD,
            lpSecurityAttributes: LPVOID,
        ) -> HANDLE;
        pub fn ConnectNamedPipe(hNamedPipe: HANDLE, lpOverlapped: LPVOID) -> BOOL;
        pub fn DisconnectNamedPipe(hNamedPipe: HANDLE) -> BOOL;
        pub fn WaitNamedPipeW(lpNamedPipeName: LPCWSTR, nTimeOut: DWORD) -> BOOL;
        pub fn CreateFileW(
            lpFileName: LPCWSTR,
            dwDesiredAccess: DWORD,
            dwShareMode: DWORD,
            lpSecurityAttributes: LPVOID,
            dwCreationDisposition: DWORD,
            dwFlagsAndAttributes: DWORD,
            hTemplateFile: HANDLE,
        ) -> HANDLE;
        pub fn ReadFile(
            hFile: HANDLE,
            lpBuffer: LPVOID,
            nNumberOfBytesToRead: DWORD,
            lpNumberOfBytesRead: *mut DWORD,
            lpOverlapped: LPVOID,
        ) -> BOOL;
        pub fn WriteFile(
            hFile: HANDLE,
            lpBuffer: *const core::ffi::c_void,
            nNumberOfBytesToWrite: DWORD,
            lpNumberOfBytesWritten: *mut DWORD,
            lpOverlapped: LPVOID,
        ) -> BOOL;
        pub fn CloseHandle(hObject: HANDLE) -> BOOL;
        pub fn GetLastError() -> DWORD;
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Owned Windows Named Pipe handle implementing `Read` + `Write`.
pub struct NamedPipeStream {
    handle: sys::HANDLE,
    is_server: bool,
}

unsafe impl Send for NamedPipeStream {}

impl NamedPipeStream {
    /// Connect as a client with an explicit wait timeout (e.g., 100 ms for Explorer shell ext).
    pub fn connect(pipe_name: &str, timeout: Duration) -> io::Result<Self> {
        let wide = to_wide(pipe_name);
        let timeout_ms = timeout.as_millis().min(u32::MAX as u128) as u32;
        let ready = unsafe { sys::WaitNamedPipeW(wide.as_ptr(), timeout_ms) };
        if ready == 0 {
            return Err(io::Error::from_raw_os_error(
                unsafe { sys::GetLastError() } as i32
            ));
        }
        let handle = unsafe {
            sys::CreateFileW(
                wide.as_ptr(),
                sys::GENERIC_READ | sys::GENERIC_WRITE,
                0,
                ptr::null_mut(),
                sys::OPEN_EXISTING,
                0,
                0,
            )
        };
        if handle == sys::INVALID_HANDLE_VALUE {
            return Err(io::Error::from_raw_os_error(
                unsafe { sys::GetLastError() } as i32
            ));
        }
        Ok(Self {
            handle,
            is_server: false,
        })
    }

    /// Create a server pipe instance with a per-user DACL and block until a
    /// client connects.
    pub fn accept(pipe_name: &str) -> io::Result<Self> {
        let wide = to_wide(pipe_name);
        let mut sa = security::security_attributes()?;
        let handle = unsafe {
            sys::CreateNamedPipeW(
                wide.as_ptr(),
                sys::PIPE_ACCESS_DUPLEX | sys::PIPE_REJECT_REMOTE_CLIENTS,
                sys::PIPE_TYPE_BYTE | sys::PIPE_READMODE_BYTE | sys::PIPE_WAIT,
                sys::PIPE_UNLIMITED_INSTANCES,
                64 * 1024,
                64 * 1024,
                100,
                sa.as_ptr(),
            )
        };
        // SAFETY: descriptor and SID string are freed after CreateNamedPipeW
        // has copied the DACL into the kernel object.
        unsafe { sa.release() };
        if handle == sys::INVALID_HANDLE_VALUE {
            return Err(io::Error::from_raw_os_error(
                unsafe { sys::GetLastError() } as i32
            ));
        }
        let ok = unsafe { sys::ConnectNamedPipe(handle, ptr::null_mut()) };
        if ok == 0 {
            let err = unsafe { sys::GetLastError() };
            if err != sys::ERROR_PIPE_CONNECTED {
                unsafe { sys::CloseHandle(handle) };
                return Err(io::Error::from_raw_os_error(err as i32));
            }
        }
        Ok(Self {
            handle,
            is_server: true,
        })
    }
}

/// Builds a `SECURITY_ATTRIBUTES` whose DACL allows only `SYSTEM` and the
/// current user. Falls back to a `NULL` descriptor only if the token APIs
/// fail (never silently widens access beyond the default DACL).
mod security {
    use std::ffi::c_void;
    use std::ptr;
    use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows::Win32::Security::{
        GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::core::{PCWSTR, PWSTR};

    pub struct SecurityAttributes {
        sa: SECURITY_ATTRIBUTES,
        sd: Option<PSECURITY_DESCRIPTOR>,
    }

    impl SecurityAttributes {
        pub fn as_ptr(&self) -> *mut c_void {
            &self.sa as *const SECURITY_ATTRIBUTES as *mut c_void
        }

        /// # Safety
        /// Must be called once, after the last API that borrows `as_ptr()`.
        pub unsafe fn release(&mut self) {
            if let Some(sd) = self.sd.take() {
                let _ = unsafe { LocalFree(Some(HLOCAL(sd.0))) };
            }
        }
    }

    impl Drop for SecurityAttributes {
        fn drop(&mut self) {
            if let Some(sd) = self.sd.take() {
                let _ = unsafe { LocalFree(Some(HLOCAL(sd.0))) };
            }
        }
    }

    fn current_user_sid_string() -> Option<String> {
        unsafe {
            let mut token = HANDLE::default();
            OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
            let mut needed = 0u32;
            let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
            if needed == 0 {
                let _ = CloseHandle(token);
                return None;
            }
            let mut buf = vec![0u8; needed as usize];
            let ok = GetTokenInformation(
                token,
                TokenUser,
                Some(buf.as_mut_ptr() as *mut c_void),
                needed,
                &mut needed,
            );
            let _ = CloseHandle(token);
            ok.ok()?;
            let user = &*(buf.as_ptr() as *const TOKEN_USER);
            let mut sid_str = PWSTR::null();
            ConvertSidToStringSidW(user.User.Sid, &mut sid_str).ok()?;
            let s = sid_str.to_string().ok();
            let _ = LocalFree(Some(HLOCAL(sid_str.as_ptr() as *mut c_void)));
            s
        }
    }

    pub fn security_attributes() -> std::io::Result<SecurityAttributes> {
        let mut attrs = SecurityAttributes {
            sa: SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: ptr::null_mut(),
                bInheritHandle: false.into(),
            },
            sd: None,
        };
        // SDDL: protected DACL, generic-all for SYSTEM and the current user.
        // If the SID cannot be resolved we return an error instead of creating
        // a pipe with a permissive or default descriptor.
        let sid = current_user_sid_string().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "could not resolve current user SID for named pipe DACL",
            )
        })?;
        let sddl = format!("D:P(A;;GA;;;SY)(A;;GA;;;{sid})");
        let wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
        let mut sd = PSECURITY_DESCRIPTOR::default();
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(wide.as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::PermissionDenied, e.message()))?;
        }
        attrs.sa.lpSecurityDescriptor = sd.0;
        attrs.sd = Some(sd);
        Ok(attrs)
    }
}

impl Read for NamedPipeStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut read: sys::DWORD = 0;
        let ok = unsafe {
            sys::ReadFile(
                self.handle,
                buf.as_mut_ptr() as sys::LPVOID,
                buf.len().min(u32::MAX as usize) as sys::DWORD,
                &mut read,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::from_raw_os_error(
                unsafe { sys::GetLastError() } as i32
            ));
        }
        Ok(read as usize)
    }
}

impl Write for NamedPipeStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut written: sys::DWORD = 0;
        let ok = unsafe {
            sys::WriteFile(
                self.handle,
                buf.as_ptr() as *const core::ffi::c_void,
                buf.len().min(u32::MAX as usize) as sys::DWORD,
                &mut written,
                ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::from_raw_os_error(
                unsafe { sys::GetLastError() } as i32
            ));
        }
        Ok(written as usize)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for NamedPipeStream {
    fn drop(&mut self) {
        unsafe {
            if self.is_server {
                sys::DisconnectNamedPipe(self.handle);
            }
            sys::CloseHandle(self.handle);
        }
    }
}
