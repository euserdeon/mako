//! Turns off Windows' drop shadow under app windows while Mako Shell runs.
//!
//! This flips the user's own "Show shadows under windows" preference (`SPI_SETDROPSHADOW`) for
//! the current session only: it is never written to the profile, so a logoff restores it on
//! its own. The guard turns it back on when the shell exits, and a `shell-recovery.exe
//! --watch-pid <pid> --restore-shadows` watchdog does the same if the shell crashes or is
//! killed. Nothing is injected into other processes. `MAKO_KEEP_WINDOW_SHADOWS=1` opts out.

use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::process::Command;

use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETDROPSHADOW, SPI_SETDROPSHADOW, SPIF_SENDCHANGE, SystemParametersInfoW,
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Restores Windows' window shadows on drop if it was the one that turned them off.
pub struct WindowShadowGuard {
    restore: bool,
}

impl WindowShadowGuard {
    /// Turns window shadows off for this session if they are on, unless opted out.
    pub fn suppress() -> Self {
        if std::env::var_os("MAKO_KEEP_WINDOW_SHADOWS").is_some() || !shadows_enabled() {
            return Self { restore: false };
        }
        if !set_shadows(false) {
            return Self { restore: false };
        }
        spawn_restore_watcher();
        Self { restore: true }
    }

    pub fn is_suppressing(&self) -> bool {
        self.restore
    }
}

impl Drop for WindowShadowGuard {
    fn drop(&mut self) {
        if self.restore {
            set_shadows(true);
        }
    }
}

fn shadows_enabled() -> bool {
    let mut enabled = windows::core::BOOL(0);
    // SAFETY: `SPI_GETDROPSHADOW` writes one BOOL to the pointer we pass.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETDROPSHADOW,
            0,
            Some((&mut enabled as *mut windows::core::BOOL).cast::<c_void>()),
            Default::default(),
        )
    };
    ok.is_ok() && enabled.as_bool()
}

/// Session-only change (no `SPIF_UPDATEINIFILE`), broadcast so open windows pick it up.
fn set_shadows(on: bool) -> bool {
    // `SPI_SETDROPSHADOW` takes the BOOL itself in `pvParam`.
    let value = on.then(|| std::ptr::without_provenance_mut::<c_void>(1));
    // SAFETY: No memory is read through `pvParam` for this action.
    unsafe { SystemParametersInfoW(SPI_SETDROPSHADOW, 0, value, SPIF_SENDCHANGE) }.is_ok()
}

/// A 0%-CPU sibling that waits on this process and turns shadows back on however it ends.
fn spawn_restore_watcher() {
    let Some(recovery) = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("shell-recovery.exe")))
        .filter(|path| path.exists())
    else {
        return;
    };
    let _ = Command::new(recovery)
        .arg("--watch-pid")
        .arg(std::process::id().to_string())
        .arg("--restore-shadows")
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}
