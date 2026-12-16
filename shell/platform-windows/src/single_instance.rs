use shell_ports::PortError;
use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::PCWSTR;

use crate::tracker::to_wide_null;

/// RAII single-instance named mutex guard preventing duplicate shell processes.
pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl SingleInstanceGuard {
    /// Acquires the default Mako Dock single-instance mutex.
    pub fn acquire() -> Result<Self, PortError> {
        Self::acquire_named("Local\\MakoShell_SingleInstance_v1")
    }

    /// Acquires a single-instance mutex with a custom Win32 kernel object name.
    pub fn acquire_named(mutex_name: &str) -> Result<Self, PortError> {
        let wide = to_wide_null(mutex_name);
        // SAFETY: `wide` is a valid NUL-terminated UTF-16 mutex name.
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) }.map_err(|e| {
            // It is there, of a Mako that runs as administrator.
            if e.code() == ERROR_ACCESS_DENIED.to_hresult() {
                return PortError::AlreadyRunning;
            }
            PortError::OsError {
                op: "CreateMutexW",
                message: e.to_string(),
            }
        })?;

        // SAFETY: `GetLastError` immediately inspects whether the mutex already existed.
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            // SAFETY: `handle` is a valid owned mutex handle from `CreateMutexW`.
            let _ = unsafe { CloseHandle(handle) };
            return Err(PortError::AlreadyRunning);
        }

        Ok(Self { handle })
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            // SAFETY: `self.handle` is owned exclusively by this guard.
            let _ = unsafe { CloseHandle(self.handle) };
        }
    }
}
