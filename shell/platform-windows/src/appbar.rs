use shell_core::MonitorMetrics;
use shell_ports::{AppBarHost, PortError};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Shell::{
    ABE_BOTTOM, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA, SHAppBarMessage,
};

/// Custom callback message id for AppBar notifications.
pub const WM_APP_APPBAR_CALLBACK: u32 = 0x8000 + 20;

/// Optional Win32 AppBar reservation (`--reserve-appbar`), automatically released on `Drop`.
pub struct Win32AppBarHost {
    hwnd: HWND,
    registered: bool,
}

impl Win32AppBarHost {
    pub fn new(hwnd: HWND) -> Self {
        Self {
            hwnd,
            registered: false,
        }
    }

    fn base_data(&self) -> APPBARDATA {
        APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            uCallbackMessage: WM_APP_APPBAR_CALLBACK,
            uEdge: ABE_BOTTOM,
            ..Default::default()
        }
    }
}

impl AppBarHost for Win32AppBarHost {
    fn reserve_bottom(&mut self, height_px: i32, monitor: MonitorMetrics) -> Result<(), PortError> {
        let mut abd = self.base_data();
        if !self.registered {
            // SAFETY: `abd.cbSize` is initialized and `self.hwnd` is valid.
            let ok = unsafe { SHAppBarMessage(ABM_NEW, &mut abd) };
            if ok == 0 {
                return Err(PortError::OsError {
                    op: "SHAppBarMessage(ABM_NEW)",
                    message: "failed to register desktop AppBar".to_string(),
                });
            }
            self.registered = true;
        }

        let sr = monitor.screen_rect;
        abd.rc = RECT {
            left: sr.x,
            top: sr.bottom() - height_px.max(40),
            right: sr.right(),
            bottom: sr.bottom(),
        };
        // SAFETY: Valid `APPBARDATA` struct for `ABM_QUERYPOS` and `ABM_SETPOS`.
        unsafe {
            SHAppBarMessage(ABM_QUERYPOS, &mut abd);
            abd.rc.top = abd.rc.bottom - height_px.max(40);
            SHAppBarMessage(ABM_SETPOS, &mut abd);
        }
        Ok(())
    }

    fn release(&mut self) {
        if self.registered {
            let mut abd = self.base_data();
            // SAFETY: Unregisters the previously registered AppBar handle.
            unsafe {
                SHAppBarMessage(ABM_REMOVE, &mut abd);
            }
            self.registered = false;
        }
    }
}

impl Drop for Win32AppBarHost {
    fn drop(&mut self) {
        self.release();
    }
}
