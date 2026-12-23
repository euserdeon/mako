//! Mako's own apps (Finder, Settings) opening with the same animation as a window brought
//! forward (`ScaleActivate`).
//!
//! Windows reports a new window only once it is on screen, so animating another app's window
//! from there would show it, hide it and grow it in (and apps that show their window late
//! would freeze the screen under a copy). Mako's apps cooperate instead (`opening.rs`): each
//! draws its first frame while hidden and asks for the cover before showing. A copy of the work
//! area goes on the overlay, the window shows *under* it, is captured, and grows in over it,
//! exactly as an activation does. Other apps open as they always do.
//!
//! The same cover lets any minimized window pour out of its Dock icon when there is no picture
//! of it to pour (Mako started after it was minimized, or it was minimized before Mako ever saw
//! it): the window is restored under the copy, captured, and the genie plays from that frame.

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::AtomicU8;
use std::time::{Duration, Instant};

use shell_core::ScreenRect;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetWindow, GetWindowLongPtrW,
    GetWindowThreadProcessId, IsWindow, IsWindowVisible, IsZoomed, WS_CAPTION, WS_CHILD,
    WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_THICKFRAME,
};

use super::capture::{
    GpuTexture, capture_screen_crop_gpu, monitor_bounds_for_hwnd, screen_crop_to_gpu,
    work_area_for_hwnd,
};
use super::renderer::{
    ActiveAnimation, AnimKind, GlassPatch, Hold, HoldWatch, LaunchCover, OverlayRenderer,
    activate_start_rect,
};
use crate::probe_dwm_visual::capture_log;

/// How long the screen copy may cover the work area waiting for the window to show. The app
/// shows it right after the cover is up, so this only guards against one that never does.
pub(super) const COVER_WAIT: Duration = Duration::from_millis(450);
/// How long the worker waits for the shown window's first drawn frame: the capture's start-up
/// and DWM taking the content in (the very first capture of a window that just showed can be
/// empty). The window is hidden under the cover meanwhile.
pub(super) const WINDOW_CAPTURE_WAIT: Duration = Duration::from_millis(160);
/// How long a covered window may take to show before the worker stops awaiting it.
const SHOW_TIMEOUT: Duration = Duration::from_secs(2);

/// A Mako app's window that asked to be covered and is about to show.
pub(super) struct PendingLaunch {
    pub(super) app_id: String,
    pub(super) hwnd: isize,
    pub(super) armed_at: Instant,
    pub(super) until: Instant,
}

impl PendingLaunch {
    pub(super) fn new(hwnd: isize, app_id: String, now: Instant) -> Self {
        Self {
            app_id,
            hwnd,
            armed_at: now,
            until: now + SHOW_TIMEOUT,
        }
    }

    pub(super) fn expired(&self, now: Instant) -> bool {
        now >= self.until
    }
}

/// Whether a window's styles make it an app's main frame (not a child, tool window, owned
/// dialog, IME or message window).
pub(super) const fn is_frame_style(style: u32, ex_style: u32, has_owner: bool) -> bool {
    let app_window = ex_style & WS_EX_APPWINDOW.0 != 0;
    if style & WS_CHILD.0 != 0 {
        return false;
    }
    if !app_window
        && (has_owner || ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) != 0)
    {
        return false;
    }
    app_window || style & (WS_CAPTION.0 | WS_THICKFRAME.0) != 0
}

/// A Mako app's hidden main window asking to be covered before it shows (`opening.rs`). Only
/// windows of Mako's own classes are: anything else asking is ignored.
pub(super) fn is_opening_mako_window(hwnd: HWND, shell_pid: u32) -> bool {
    // SAFETY: Read-only window queries on a window that may already be gone.
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() || IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let has_owner = GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid());
        if !is_frame_style(style, ex_style, has_owner) {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == shell_pid {
            return false;
        }
        let mut class = [0u16; 96];
        let len = GetClassNameW(hwnd, &mut class).max(0) as usize;
        is_mako_class(&String::from_utf16_lossy(&class[..len]))
    }
}

pub(super) fn is_mako_class(class: &str) -> bool {
    class.starts_with("Mako") && class.ends_with("Window")
}

/// How long `cover` waits for the GPU desktop snapshot before falling back to GDI `BitBlt`.
const GPU_COVER_WAIT: Duration = Duration::from_millis(24);

/// Puts a copy of the work area on the overlay, held until the window shows. Returns whether
/// it is on screen.
pub(super) fn cover(raw: isize, launch: &PendingLaunch, renderer: &mut OverlayRenderer) -> bool {
    let presented = match put_cover(raw, renderer) {
        Ok(presented) => presented,
        Err(why) => {
            capture_log(&format!("launch: hwnd={raw:#x} not covered: {why}"));
            return false;
        }
    };
    // SAFETY: Read-only visibility query.
    let late = unsafe { IsWindowVisible(HWND(raw as *mut c_void)) }.as_bool();
    capture_log(&format!(
        "launch: app={} hwnd={raw:#x} asked before showing, covered{}{}",
        launch.app_id,
        if presented { "" } else { " NOT (frame zero failed)" },
        if late { " (it was already showing)" } else { "" },
    ));
    presented
}

/// Puts a copy of the work area of `raw`'s display (the one it shows on, minimized or not) on
/// the overlay, held until the window is up under it. `Ok` says whether it reached the screen;
/// `Err`, why there is none.
pub(super) fn put_cover(raw: isize, renderer: &mut OverlayRenderer) -> Result<bool, &'static str> {
    let hwnd = HWND(raw as *mut c_void);
    let monitor = monitor_bounds_for_hwnd(hwnd);
    let work = work_area_for_hwnd(hwnd);
    if renderer.has_active() {
        return Err("another animation is on screen");
    }
    // Prefer a pure-GPU desktop snapshot from DWM's live capture (zero GDI `BitBlt` stall,
    // zero CPU pixel loop, and already excludes the Dock, menu bar, and overlay).
    let (screen, glass_patch) = if let Some(gpu_screen) = capture_screen_crop_gpu(
        renderer.dcomp().device(),
        renderer.dcomp().immediate_context(),
        renderer.glass_captures(),
        work,
        GPU_COVER_WAIT,
    ) {
        let patch = GlassPatch {
            tex: gpu_screen.clone(),
            rect: work,
        };
        (gpu_screen, Some(patch))
    } else {
        // Fallback: a GDI screen copy would have the overlay in, so take it off screen first.
        if !renderer.ready_for_screen_copy() {
            return Err("another animation is on screen");
        }
        let Some(screen) = screen_crop_to_gpu(renderer.dcomp().device(), work) else {
            return Err("no screen copy");
        };
        // Under the Dock's glass the copy is left out (it has the Dock in it), and there the glass
        // would see the window at its final size, shown under the cover: what the glass saw there
        // before fills that part, as when a window comes forward.
        let glass_patch = super::activation_glass_patch(renderer, work);
        (screen, glass_patch)
    };
    let now = Instant::now();
    let presented = renderer.present_frame_zero_and_flush(ActiveAnimation {
        hwnd: raw,
        kind: AnimKind::ScaleActivate,
        started: false,
        started_at: now,
        duration: AnimKind::ScaleActivate.duration(),
        monitor_bounds: monitor,
        src_rect: work,
        dst_rect: work,
        // Not drawn while held (frame 0 of `ScaleActivate` is the backdrop alone).
        primary_tex: screen.clone(),
        secondary_tex: None,
        secondary_attached_at: None,
        backdrop_tex: Some(screen),
        backdrop_rect: work,
        glass_patch,
        activation: None,
        on_restore: None,
        restore_fired: true,
        restore_signal: None,
        restore_confirmed_at: None,
        restore_confirmed_frames: 0,
        restore_ended_at: None,
        provisional_close_until: None,
        glide: None,
        needs_close_cleanup: false,
        hold: Some(Hold {
            watch: HoldWatch::Launch,
            bounds: work,
            deadline: now + COVER_WAIT,
            enabled: true,
        }),
    });
    Ok(presented.is_some())
}

/// What to do with a window of the awaited app that just showed, given the cover (if any).
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ShowPlan {
    /// No cover was up: it opens as usual.
    Plain(&'static str),
    /// Grow it in over the cover.
    Animate,
}

pub(super) fn plan_show(cover: Option<ScreenRect>, window: ScreenRect) -> ShowPlan {
    let Some(cover) = cover else {
        return ShowPlan::Plain("no cover (it showed after the cover was given up)");
    };
    let inside = window.x >= cover.x
        && window.y >= cover.y
        && window.right() <= cover.right()
        && window.bottom() <= cover.bottom();
    // A window reaching past the copy would show uncovered where it overflows.
    if !inside {
        return ShowPlan::Plain("window outside the covered work area");
    }
    ShowPlan::Animate
}

/// Grows the shown window in over the cover. `window_tex` is its first frame.
pub(super) fn animate(
    raw: isize,
    window: ScreenRect,
    window_tex: GpuTexture,
    cover: LaunchCover,
    renderer: &mut OverlayRenderer,
) -> bool {
    let hwnd = HWND(raw as *mut c_void);
    // SAFETY: Read-only maximized query.
    let maximized = unsafe { IsZoomed(hwnd) }.as_bool();
    let now = Instant::now();
    renderer
        .present_frame_zero_and_flush(ActiveAnimation {
            hwnd: raw,
            kind: AnimKind::ScaleActivate,
            started: false,
            started_at: now,
            duration: AnimKind::ScaleActivate.duration(),
            monitor_bounds: cover.monitor,
            src_rect: window,
            dst_rect: activate_start_rect(window, maximized),
            primary_tex: window_tex,
            secondary_tex: None,
            secondary_attached_at: None,
            backdrop_tex: Some(cover.screen),
            backdrop_rect: cover.rect,
            glass_patch: cover.glass_patch,
            activation: None,
            on_restore: None,
            // The window is already up under the overlay: the handoff only confirms it.
            restore_fired: true,
            restore_signal: None,
            restore_confirmed_at: None,
            restore_confirmed_frames: 0,
            restore_ended_at: None,
            provisional_close_until: None,
            glide: None,
            needs_close_cleanup: false,
            hold: None,
        })
        .is_some()
}

/// How a minimized window clicked in the Dock comes back.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum RestorePlan {
    /// Out of its icon, in the picture taken of it as it minimized.
    Genie,
    /// There is no picture of it: a copy of the screen covers where it will be, it is restored
    /// under the copy, and it pours out of its icon in its first frame.
    Cover,
    /// Brought back as it is.
    Plain(&'static str),
}

/// Decides [`RestorePlan`]. A window with no picture of it still pours out of its icon: what it
/// looks like is taken once it is back, under a copy of the screen.
pub(super) const fn plan_restore(
    has_picture: bool,
    minimized: bool,
    overlay_busy: bool,
) -> RestorePlan {
    if has_picture {
        return RestorePlan::Genie;
    }
    if !minimized {
        return RestorePlan::Plain("no picture of it, and it is back on screen already");
    }
    if overlay_busy {
        return RestorePlan::Plain("no picture of it, and another animation is on screen");
    }
    RestorePlan::Cover
}

/// A minimized window being restored under the cover, awaited back on screen.
pub(super) struct PendingRestore {
    pub(super) hwnd: isize,
    /// Its Dock icon (or tile), where it pours out of.
    pub(super) icon_rect: ScreenRect,
    /// Set once the restore and activation are done (`RESTORE_SIGNAL_*`).
    pub(super) restore_signal: Arc<AtomicU8>,
    pub(super) armed_at: Instant,
    until: Instant,
}

impl PendingRestore {
    pub(super) fn new(
        hwnd: isize,
        icon_rect: ScreenRect,
        restore_signal: Arc<AtomicU8>,
        now: Instant,
    ) -> Self {
        Self {
            hwnd,
            icon_rect,
            restore_signal,
            armed_at: now,
            // The cover is given up then anyway.
            until: now + COVER_WAIT,
        }
    }

    pub(super) fn expired(&self, now: Instant) -> bool {
        now >= self.until
    }
}

/// Where a window restored under the cover stands.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum RestoreWait {
    /// Not back on screen yet.
    Wait,
    /// Back on screen, under the cover: it pours out now.
    Back,
    /// It will not come back under this cover.
    GiveUp(&'static str),
}

/// Decides [`RestoreWait`] from what the window and its restore did: `back`, it is on screen
/// and not minimized; `aborted`, it could not be restored or activated.
pub(super) const fn restore_wait(back: bool, aborted: bool, expired: bool) -> RestoreWait {
    if back {
        RestoreWait::Back
    } else if aborted {
        RestoreWait::GiveUp("it could not be restored")
    } else if expired {
        RestoreWait::GiveUp("it did not come back in time")
    } else {
        RestoreWait::Wait
    }
}

/// Pours a window restored under the cover out of `icon`, in its first frame (`window_tex`),
/// over the cover. The window is up under the overlay already: the handoff only waits for its
/// activation to finish (`restore_signal`).
pub(super) fn pour_out(
    raw: isize,
    window: ScreenRect,
    window_tex: GpuTexture,
    icon: ScreenRect,
    cover: LaunchCover,
    restore_signal: Arc<AtomicU8>,
    renderer: &mut OverlayRenderer,
) -> bool {
    let (overlay_bounds, dst) = super::compute_genie_surface_and_target(window, icon);
    renderer
        .present_frame_zero_and_flush(ActiveAnimation {
            hwnd: raw,
            kind: AnimKind::GenieRestore,
            started: false,
            started_at: Instant::now(),
            duration: AnimKind::GenieRestore.duration(),
            monitor_bounds: overlay_bounds,
            src_rect: window,
            dst_rect: dst,
            primary_tex: window_tex,
            secondary_tex: None,
            secondary_attached_at: None,
            backdrop_tex: Some(cover.screen),
            backdrop_rect: cover.rect,
            glass_patch: cover.glass_patch,
            activation: None,
            on_restore: None,
            restore_fired: true,
            restore_signal: Some(restore_signal),
            restore_confirmed_at: None,
            restore_confirmed_frames: 0,
            restore_ended_at: None,
            provisional_close_until: None,
            glide: None,
            needs_close_cleanup: false,
            hold: None,
        })
        .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{WS_OVERLAPPEDWINDOW, WS_POPUP, WS_SYSMENU};

    #[test]
    fn only_main_frames_may_ask_for_a_cover() {
        let frame = WS_OVERLAPPEDWINDOW.0;
        assert!(is_frame_style(frame, 0, false), "a normal app window");
        assert!(
            is_frame_style(WS_POPUP.0 | WS_THICKFRAME.0, 0, false),
            "a frameless resizable app (Electron, WinUI)"
        );
        assert!(!is_frame_style(WS_CHILD.0 | frame, 0, false), "a child control");
        assert!(!is_frame_style(frame, 0, true), "an owned dialog");
        assert!(!is_frame_style(frame, WS_EX_TOOLWINDOW.0, false), "a tool window");
        assert!(!is_frame_style(WS_POPUP.0 | WS_SYSMENU.0, 0, false), "a bare popup (IME, menu)");
        assert!(
            is_frame_style(WS_POPUP.0, WS_EX_APPWINDOW.0 | WS_EX_TOOLWINDOW.0, true),
            "an app window by its own say-so"
        );
    }

    #[test]
    fn a_window_animates_only_inside_the_cover() {
        let work = ScreenRect::new(0, 0, 1920, 1032);
        assert_eq!(
            plan_show(Some(work), ScreenRect::new(200, 100, 900, 700)),
            ShowPlan::Animate
        );
        assert_eq!(plan_show(Some(work), work), ShowPlan::Animate, "maximized");
        assert!(matches!(
            plan_show(Some(work), ScreenRect::new(1500, 100, 900, 700)),
            ShowPlan::Plain(_)
        ));
        assert!(matches!(
            plan_show(None, ScreenRect::new(200, 100, 900, 700)),
            ShowPlan::Plain(_)
        ));
    }

    #[test]
    fn only_mako_window_classes_may_ask_for_a_cover() {
        assert!(is_mako_class("MakoFinderWindow"));
        assert!(is_mako_class("MakoSettingsWindow"));
        assert!(is_mako_class("MakoCalendarWindow"));
        assert!(!is_mako_class("MakoWinAnimOverlay"));
        assert!(!is_mako_class("Chrome_WidgetWin_1"));
        assert!(!is_mako_class("makofinderwindow"));
    }

    #[test]
    fn a_minimized_window_with_no_picture_still_pours_out_of_its_icon() {
        assert_eq!(plan_restore(true, true, false), RestorePlan::Genie);
        assert_eq!(
            plan_restore(true, true, true),
            RestorePlan::Genie,
            "its genie waits its turn as before"
        );
        assert_eq!(
            plan_restore(false, true, false),
            RestorePlan::Cover,
            "Mako started after it was minimized, or never saw it before"
        );
        assert!(matches!(plan_restore(false, true, true), RestorePlan::Plain(_)));
        assert!(matches!(plan_restore(false, false, false), RestorePlan::Plain(_)));
    }

    #[test]
    fn a_window_restored_under_the_cover_is_awaited_only_as_long_as_the_cover() {
        let now = Instant::now();
        let signal = Arc::new(AtomicU8::new(0));
        let pending = PendingRestore::new(0x42, ScreenRect::new(900, 1000, 64, 64), signal, now);
        assert!(!pending.expired(now + COVER_WAIT - Duration::from_millis(1)));
        assert!(pending.expired(now + COVER_WAIT));
    }

    #[test]
    fn a_window_restored_under_the_cover_pours_out_once_it_is_back() {
        assert_eq!(restore_wait(false, false, false), RestoreWait::Wait);
        assert_eq!(restore_wait(true, false, false), RestoreWait::Back);
        assert_eq!(
            restore_wait(true, false, true),
            RestoreWait::Back,
            "back just as the wait ran out"
        );
        assert!(matches!(restore_wait(false, true, false), RestoreWait::GiveUp(_)));
        assert!(matches!(restore_wait(false, false, true), RestoreWait::GiveUp(_)));
    }

    #[test]
    fn a_covered_window_is_awaited_only_so_long() {
        let now = Instant::now();
        let pending = PendingLaunch::new(0x42, "mako-finder".into(), now);
        assert!(!pending.expired(now + SHOW_TIMEOUT - Duration::from_millis(1)));
        assert!(pending.expired(now + SHOW_TIMEOUT));
    }
}
