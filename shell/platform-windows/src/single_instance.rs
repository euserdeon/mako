use shell_ports::PortError;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::w;

/// RAII single-instance named mutex guard preventing duplicate shell processes.
pub struct SingleInstanceGuard {
    handle: HANDLE,
}

impl SingleInstanceGuard {
    pub fn acquire() -> Result<Self, PortError> {
        // SAFETY: `w!` produces a valid NUL-terminated UTF-16 mutex name.
        let handle = unsafe { CreateMutexW(None, false, w!("Local\\MakoShell_SingleInstance_v1")) }
            .map_err(|e| PortError::OsError {
                op: "CreateMutexW",
                message: e.to_string(),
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
