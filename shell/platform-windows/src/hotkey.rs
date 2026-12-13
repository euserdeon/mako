use shell_core::SpotlightHotkey;
use shell_ports::{HotkeyHost, PortError};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey, VK_F11,
    VK_S, VK_SPACE,
};

/// Win32 hotkey identifier for `Ctrl+Alt+Shift+F11` emergency shell exit.
pub const EMERGENCY_HOTKEY_ID: i32 = 0x4D4B;

/// Win32 hotkey identifier for `Alt+Space` Mako Universal Search (Spotlight).
pub const SPOTLIGHT_HOTKEY_ID: i32 = 0x4D4C;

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

/// RAII guard for the global `Alt+Space` Universal Search (Spotlight) hotkey.
pub struct SpotlightHotkeyGuard {
    hwnd: HWND,
    registered: bool,
}

impl SpotlightHotkeyGuard {
    pub fn register(hwnd: HWND) -> Result<Self, PortError> {
        Self::register_hotkey(hwnd, SpotlightHotkey::AltSpace)
    }

    pub fn register_hotkey(hwnd: HWND, hotkey: SpotlightHotkey) -> Result<Self, PortError> {
        let (mods, vk) = match hotkey {
            SpotlightHotkey::AltSpace => (MOD_ALT | MOD_NOREPEAT, VK_SPACE),
            SpotlightHotkey::CtrlSpace => (MOD_CONTROL | MOD_NOREPEAT, VK_SPACE),
            SpotlightHotkey::CtrlAltSpace => (MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, VK_SPACE),
            SpotlightHotkey::AltS => (MOD_ALT | MOD_NOREPEAT, VK_S),
        };
        // SAFETY: `hwnd` is a valid top-level window owned by the current thread.
        unsafe { RegisterHotKey(Some(hwnd), SPOTLIGHT_HOTKEY_ID, mods, u32::from(vk.0)) }
            .map_err(|e| PortError::OsError {
                op: "RegisterHotKey(Spotlight)",
                message: e.to_string(),
            })?;
        Ok(Self {
            hwnd,
            registered: true,
        })
    }
}

impl Drop for SpotlightHotkeyGuard {
    fn drop(&mut self) {
        if self.registered {
            // SAFETY: Unregisters the exact hotkey id registered on `self.hwnd`.
            let _ = unsafe { UnregisterHotKey(Some(self.hwnd), SPOTLIGHT_HOTKEY_ID) };
            self.registered = false;
        }
    }
}
