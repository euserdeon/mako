use shell_ports::{HotkeyHost, PortError};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey, VK_F11,
};

/// Win32 hotkey identifier for `Ctrl+Alt+Shift+F11` emergency shell exit.
pub const EMERGENCY_HOTKEY_ID: i32 = 0x4D4B;

/// RAII guard for the global `Ctrl+Alt+Shift+F11` emergency exit hotkey.
pub struct EmergencyHotkeyGuard {
    hwnd: HWND,
    registered: bool,
}

impl EmergencyHotkeyGuard {
    pub fn register(hwnd: HWND) -> Result<Self, PortError> {
        let mods = MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_NOREPEAT;
        // SAFETY: `hwnd` is a valid top-level window owned by the current thread.
        unsafe { RegisterHotKey(Some(hwnd), EMERGENCY_HOTKEY_ID, mods, u32::from(VK_F11.0)) }
            .map_err(|e| PortError::OsError {
                op: "RegisterHotKey(Ctrl+Alt+Shift+F11)",
                message: e.to_string(),
            })?;
        Ok(Self {
            hwnd,
            registered: true,
        })
    }
}

impl HotkeyHost for EmergencyHotkeyGuard {
    fn is_registered(&self) -> bool {
        self.registered
    }
}

impl Drop for EmergencyHotkeyGuard {
    fn drop(&mut self) {
        if self.registered {
            // SAFETY: Unregisters the exact hotkey id registered on `self.hwnd`.
            let _ = unsafe { UnregisterHotKey(Some(self.hwnd), EMERGENCY_HOTKEY_ID) };
            self.registered = false;
        }
    }
}
