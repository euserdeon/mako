use shell_core::{DockPosition, MonitorMetrics, ScreenRect};
use shell_ports::{AppBarHost, PortError};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::Shell::{
    ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS,
    ABN_FULLSCREENAPP, ABN_POSCHANGED, ABN_STATECHANGE, ABN_WINDOWARRANGE, APPBARDATA,
    SHAppBarMessage,
};

/// The screen edge an appbar sits on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppBarEdge {
    Top,
    Bottom,
    Left,
    Right,
}

impl From<DockPosition> for AppBarEdge {
    fn from(pos: DockPosition) -> Self {
        match pos {
            DockPosition::Bottom => Self::Bottom,
            DockPosition::Left => Self::Left,
            DockPosition::Right => Self::Right,
        }
    }
}

/// Custom callback message id for AppBar notifications.
pub const WM_APP_APPBAR_CALLBACK: u32 = 0x8000 + 20;

/// What Windows tells an appbar through `WM_APP_APPBAR_CALLBACK`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppBarNotice {
    /// Another appbar or the taskbar moved, or the work area changed: ask for the strip again.
    PosChanged,
    /// The taskbar's "automatically hide" / "always on top" changed.
    StateChanged,
    /// A full-screen window opened (`true`) or the last one closed (`false`). Not tied to a
    /// monitor: the foreground window's monitor is the one.
    FullScreen(bool),
    /// Windows is about to arrange (`true`, e.g. Win+D, cascade) or has arranged windows.
    WindowArrange(bool),
    Other,
}

impl AppBarNotice {
    /// Decodes the callback's `wParam` (the notice) and `lParam` (its argument).
    ///
    /// Microsoft's own sample reads `ABN_FULLSCREENAPP`'s argument wrong and falls through into
    /// `ABN_POSCHANGED`; this does neither.
    pub fn decode(wparam: WPARAM, lparam: LPARAM) -> Self {
        match wparam.0 as u32 {
            ABN_POSCHANGED => Self::PosChanged,
            ABN_STATECHANGE => Self::StateChanged,
            ABN_FULLSCREENAPP => Self::FullScreen(lparam.0 != 0),
            ABN_WINDOWARRANGE => Self::WindowArrange(lparam.0 != 0),
            _ => Self::Other,
        }
    }
}

/// The strip an appbar on `edge` asks for: full edge span with `thickness` pixels deep.
pub(crate) fn edge_strip(monitor: ScreenRect, edge: AppBarEdge, thickness: i32) -> ScreenRect {
    match edge {
        AppBarEdge::Top => {
            let h = thickness.clamp(1, monitor.height.max(1));
            ScreenRect::new(monitor.x, monitor.y, monitor.width, h)
        }
        AppBarEdge::Bottom => {
            let h = thickness.clamp(1, monitor.height.max(1));
            ScreenRect::new(monitor.x, monitor.bottom() - h, monitor.width, h)
        }
        AppBarEdge::Left => {
            let w = thickness.clamp(1, monitor.width.max(1));
            ScreenRect::new(monitor.x, monitor.y, w, monitor.height)
        }
        AppBarEdge::Right => {
            let w = thickness.clamp(1, monitor.width.max(1));
            ScreenRect::new(monitor.right() - w, monitor.y, w, monitor.height)
        }
    }
}

/// Windows' answer to `ABM_QUERYPOS` may move the strip's edge-side (another appbar nearer the
/// edge); the far side is fixed up to keep `thickness`, as the documentation asks.
pub(crate) fn fix_strip(queried: ScreenRect, edge: AppBarEdge, thickness: i32) -> ScreenRect {
    match edge {
        AppBarEdge::Top => ScreenRect::new(queried.x, queried.y, queried.width, thickness),
        AppBarEdge::Bottom => {
            ScreenRect::new(queried.x, queried.bottom() - thickness, queried.width, thickness)
        }
        AppBarEdge::Left => ScreenRect::new(queried.x, queried.y, thickness, queried.height),
        AppBarEdge::Right => {
            ScreenRect::new(queried.right() - thickness, queried.y, thickness, queried.height)
        }
    }
}

fn to_rect(r: ScreenRect) -> RECT {
    RECT {
        left: r.x,
        top: r.y,
        right: r.right(),
        bottom: r.bottom(),
    }
}

fn from_rect(r: RECT) -> ScreenRect {
    ScreenRect::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
}

/// A Win32 appbar reserving a strip along one edge of a monitor (the Dock's at the bottom), so
/// maximized windows stop at it. Windows keeps the reservation and resizes maximized windows
/// itself; Mako never writes the work area. Released on `Drop`.
pub struct Win32AppBarHost {
    hwnd: HWND,
    edge: AppBarEdge,
    registered: bool,
    /// The strip Windows last granted (`ABM_SETPOS`).
    granted: Option<ScreenRect>,
}

impl Win32AppBarHost {
    /// An appbar on the bottom edge (the Dock's).
    pub fn new(hwnd: HWND) -> Self {
        Self::on_edge(hwnd, AppBarEdge::Bottom)
    }

    pub fn on_edge(hwnd: HWND, edge: AppBarEdge) -> Self {
        Self {
            hwnd,
            edge,
            registered: false,
            granted: None,
        }
    }

    fn base_data(&self) -> APPBARDATA {
        APPBARDATA {
            cbSize: std::mem::size_of::<APPBARDATA>() as u32,
            hWnd: self.hwnd,
            uCallbackMessage: WM_APP_APPBAR_CALLBACK,
            uEdge: match self.edge {
                AppBarEdge::Top => ABE_TOP,
                AppBarEdge::Bottom => ABE_BOTTOM,
                AppBarEdge::Left => ABE_LEFT,
                AppBarEdge::Right => ABE_RIGHT,
            },
            ..Default::default()
        }
    }

    /// Switches which screen edge this appbar reserves (releasing any existing reservation first).
    pub fn set_edge(&mut self, edge: AppBarEdge) {
        if self.edge != edge {
            self.release();
            self.edge = edge;
        }
    }

    /// The strip reserved now, if any.
    pub fn reserved(&self) -> Option<ScreenRect> {
        self.granted.filter(|_| self.registered)
    }

    /// Explorer restarted (`TaskbarCreated`): its list of appbars is gone, so the next
    /// reservation registers again.
    pub fn forget_registration(&mut self) {
        self.registered = false;
        self.granted = None;
    }
}

impl Win32AppBarHost {
    /// Reserves a strip `height_px` tall along this appbar's edge of `monitor` (its full bounds).
    pub fn reserve(&mut self, height_px: i32, monitor: ScreenRect) -> Result<(), PortError> {
        let mut abd = self.base_data();
        if !self.registered {
            // SAFETY: `abd.cbSize` is initialized and `self.hwnd` is valid.
            let ok = crate::system_tray::with_tray_proxy_lowered(|| unsafe {
                SHAppBarMessage(ABM_NEW, &mut abd)
            });
            if ok == 0 {
                return Err(PortError::OsError {
                    op: "SHAppBarMessage(ABM_NEW)",
                    message: "failed to register desktop AppBar".to_string(),
                });
            }
            self.registered = true;
            self.granted = None;
        }

        let height = height_px.max(1);
        abd.rc = to_rect(edge_strip(monitor, self.edge, height));
        // SAFETY: Valid `APPBARDATA` struct for `ABM_QUERYPOS`.
        crate::system_tray::with_tray_proxy_lowered(|| unsafe {
            SHAppBarMessage(ABM_QUERYPOS, &mut abd);
        });
        let wanted = fix_strip(from_rect(abd.rc), self.edge, height);
        // Setting the same strip again makes Windows notify every appbar, which answer by asking
        // again: two bars on one edge would bounce forever (RetroBar #1423).
        if self.granted == Some(wanted) {
            return Ok(());
        }
        abd.rc = to_rect(wanted);
        // SAFETY: Valid `APPBARDATA` struct for `ABM_SETPOS`.
        crate::system_tray::with_tray_proxy_lowered(|| unsafe {
            SHAppBarMessage(ABM_SETPOS, &mut abd);
        });
        self.granted = Some(from_rect(abd.rc));
        Ok(())
    }
}

impl AppBarHost for Win32AppBarHost {
    fn reserve_bottom(&mut self, height_px: i32, monitor: MonitorMetrics) -> Result<(), PortError> {
        self.reserve(height_px, monitor.screen_rect)
    }

    fn release(&mut self) {
        if self.registered {
            let mut abd = self.base_data();
            // SAFETY: Unregisters the previously registered AppBar handle.
            crate::system_tray::with_tray_proxy_lowered(|| unsafe {
                SHAppBarMessage(ABM_REMOVE, &mut abd);
            });
            self.registered = false;
            self.granted = None;
        }
    }
}

impl Drop for Win32AppBarHost {
    fn drop(&mut self) {
        self.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_strip_spans_its_edge_of_the_monitor() {
        let monitor = ScreenRect::new(-1920, 0, 1920, 1080);
        let bottom = AppBarEdge::Bottom;
        assert_eq!(
            edge_strip(monitor, bottom, 80),
            ScreenRect::new(-1920, 1000, 1920, 80)
        );
        assert_eq!(
            edge_strip(monitor, bottom, 0),
            ScreenRect::new(-1920, 1079, 1920, 1),
            "never empty"
        );
        assert_eq!(
            edge_strip(monitor, bottom, 5000),
            monitor,
            "never past the monitor"
        );
        assert_eq!(
            edge_strip(monitor, AppBarEdge::Top, 24),
            ScreenRect::new(-1920, 0, 1920, 24)
        );
        assert_eq!(
            edge_strip(monitor, AppBarEdge::Left, 76),
            ScreenRect::new(-1920, 0, 76, 1080)
        );
        assert_eq!(
            edge_strip(monitor, AppBarEdge::Right, 76),
            ScreenRect::new(-76, 0, 76, 1080)
        );
    }

    #[test]
    fn a_strip_moved_by_windows_keeps_its_height() {
        // Another appbar sits below: Windows moved the bottom edge up to 1040.
        let queried = ScreenRect::new(0, 1000, 1920, 40);
        assert_eq!(
            fix_strip(queried, AppBarEdge::Bottom, 80),
            ScreenRect::new(0, 960, 1920, 80)
        );
        // Another appbar sits above: Windows moved the top edge down to 30.
        let queried = ScreenRect::new(0, 30, 1920, 10);
        assert_eq!(
            fix_strip(queried, AppBarEdge::Top, 24),
            ScreenRect::new(0, 30, 1920, 24)
        );
        assert_eq!(
            fix_strip(ScreenRect::new(0, 30, 40, 1050), AppBarEdge::Left, 76),
            ScreenRect::new(0, 30, 76, 1050)
        );
        assert_eq!(
            fix_strip(ScreenRect::new(1860, 30, 60, 1050), AppBarEdge::Right, 76),
            ScreenRect::new(1844, 30, 76, 1050)
        );
    }

    #[test]
    fn appbar_notices_are_decoded_with_their_argument() {
        let n = |w: u32, l: isize| AppBarNotice::decode(WPARAM(w as usize), LPARAM(l));
        assert_eq!(n(ABN_POSCHANGED, 0), AppBarNotice::PosChanged);
        assert_eq!(n(ABN_STATECHANGE, 0), AppBarNotice::StateChanged);
        assert_eq!(n(ABN_FULLSCREENAPP, 1), AppBarNotice::FullScreen(true));
        assert_eq!(n(ABN_FULLSCREENAPP, 0), AppBarNotice::FullScreen(false));
        assert_eq!(n(ABN_WINDOWARRANGE, 1), AppBarNotice::WindowArrange(true));
        assert_eq!(n(99, 0), AppBarNotice::Other);
    }
}
