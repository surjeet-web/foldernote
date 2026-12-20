//! Real Windows Named Pipe transport for `fn-ipc`.
//! Used by `fn-agent` (server), `fn-shell-win` (100 ms capped client), and `fnote` CLI.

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

    pub const GENERIC_READ: DWORD = 0x8000_0000;
    pub const GENERIC_WRITE: DWORD = 0x4000_0000;
    pub const OPEN_EXISTING: DWORD = 3;

    #[link(name = "kernel32")]
    extern "system" {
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
            return Err(io::Error::from_raw_os_error(unsafe { sys::GetLastError() } as i32));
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
            return Err(io::Error::from_raw_os_error(unsafe { sys::GetLastError() } as i32));
        }
        Ok(Self {
            handle,
            is_server: false,
        })
    }

    /// Create a server pipe instance and block until a client connects.
    pub fn accept(pipe_name: &str) -> io::Result<Self> {
        let wide = to_wide(pipe_name);
        let handle = unsafe {
            sys::CreateNamedPipeW(
                wide.as_ptr(),
                sys::PIPE_ACCESS_DUPLEX,
                sys::PIPE_TYPE_BYTE | sys::PIPE_READMODE_BYTE | sys::PIPE_WAIT,
                sys::PIPE_UNLIMITED_INSTANCES,
                64 * 1024,
                64 * 1024,
                100,
                ptr::null_mut(),
            )
        };
        if handle == sys::INVALID_HANDLE_VALUE {
            return Err(io::Error::from_raw_os_error(unsafe { sys::GetLastError() } as i32));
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
            return Err(io::Error::from_raw_os_error(unsafe { sys::GetLastError() } as i32));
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
            return Err(io::Error::from_raw_os_error(unsafe { sys::GetLastError() } as i32));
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
