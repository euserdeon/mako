//! Ultra-optimized GPU-first window animation engine for Mako2 (v3 anti-flicker):
//! - **Authentic 2-Stage Apple Genie ("Magic Lamp")** for Dock minimize & restore.
//! - **Apple Top-to-Bottom Proportional Scale** for closing and maximizing/unmaximizing.
//!
//! Architectural guarantees:
//! - 0 threads, 0 hooks, 0 VRAM, and untouched `SPI_SETANIMATION` when disabled in `Settings -> Appearance`.
//! - 0.00% CPU & ~0 MB overlay VRAM at rest (overlay `SW_HIDE` + swapchain dropped after 60 s idle).
//! - Exact display-refresh lock (120/144/240 Hz) via `HighResTimer` + `MsgWaitForMultipleObjectsEx`
//!   (decoupled from Win32 message wakeups -> zero premature double-presents and zero 24 ms stalls).
//! - Dedicated `mako-win-anim` STA thread owning its own `DCompContext` + `WGC` + `SetWinEventHook`.

#[cfg(test)]
mod blink_tests;
mod ahead;
mod caption;
mod watchdog;
#[cfg(test)]
mod genie_geometry;
mod capture;
pub(crate) mod gaps;
mod glass_feed;
mod hooks;
mod launch;
pub(crate) mod opening;
mod renderer;
mod tile_store;

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use shell_core::{
    IconBitmap, MINIMIZED_PICTURE_SIDE, ScreenRect, WindowAnimationSettings, WindowId,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmFlush, DwmGetCompositionTimingInfo};
use windows::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    GetCurrentThread, INFINITE, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
    WaitForSingleObject,
};
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::{
    ANIMATIONINFO, DispatchMessageW, GW_HWNDPREV, GWL_EXSTYLE, GetForegroundWindow, GetWindow,
    GetWindowLongPtrW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, IsZoomed,
    MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, QS_ALLINPUT, SPI_GETANIMATION, SPI_SETANIMATION, SPIF_SENDCHANGE,
    SystemParametersInfoW, TranslateMessage, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};
use windows::core::PCWSTR;

use crate::window_moves::{WindowMove, WindowMoves};
use crate::DockLaunchTrace;
use crate::display_clock::DisplayClock;
use crate::dock_capture::{CaptureSource, GlassCaptures};
use crate::dwm_capture::{DispatcherGuard, RoGuard, WakeEvent};
use crate::glass_menu::HighResTimer;
use crate::probe_dwm_visual::capture_log;
use crate::taskbar::update_recovery_min_animate;
use crate::tracker::{RESTORE_SIGNAL_ABORTED, RESTORE_SIGNAL_PENDING, Win32WindowTracker};
use crate::window::DockWakeHandle;

pub use ahead::NextForward;
use ahead::{Ahead, Seen};
use capture::{
    Elsewhere,
    BackdropCapturer, CachedSnapshot, CoverageProbe, GpuTexture, LiveWindowCapture,
    PendingWgcSession, PictureReadback, SnapshotCache, capture_screen_crop_gpu, copy_window_frame_to_gpu,
    create_winrt_d3d_device, extended_frame_bounds, glass_crop_to_gpu, is_fullscreen_or_game,
    is_window_cloaked, monitor_bounds_for_hwnd, monitor_bounds_for_rect, raw_window_rect,
    rects_on_screen, screen_crop_to_gpu, shows_nothing_of,
};
use hooks::{
    AnimWinEventHooks, HookEvent, KnownWindowRegistry, drain_hook_events, foreground_drag_change,
    foreground_maximize_change, push_hook_event,
};
use gaps::Part;
use renderer::{
    ActivationToken, ActiveAnimation, AnimKind, GlassPatch, Hold, HoldWatch, MAX_OVERLAY_HEIGHT,
    MAX_OVERLAY_WIDTH, OverlayRenderer, UNDRAWN_WAIT, activate_start_rect, union_screen_rects,
};

const FOREGROUND_SETTLE_DELAY: Duration = Duration::from_millis(120);
/// Keep a pre-warmed excluded-window backdrop valid across multi-second titlebar drags to Snap.
const PREWARM_BACKDROP_MAX_AGE: Duration = Duration::from_secs(4);
const DRAG_UNMAXIMIZE_DURATION: Duration = Duration::from_millis(200);
const DOCK_MINIMIZE_CAPTURE_TIMEOUT: Duration = Duration::from_millis(120);
/// How long an app may take to be maximized or restored under its picture.
const ZOOM_ANSWER: Duration = Duration::from_millis(400);
/// How long after it was maximized or restored an app is taken for having drawn itself: Explorer
/// shows its parts at their old places and black between them until then. The picture it fades into
/// is from after that.
const NEW_SIZE_SETTLE: Duration = Duration::from_millis(230);
/// How long the capture of a window that is in front again has for a new frame of it.
const LIVE_FRAME_WAIT: Duration = Duration::from_millis(160);
/// How long a window waits to be maximized for what its animation needs, which is asked for as
/// the button goes down: a click takes most of it.
const ZOOM_WAIT: Duration = Duration::from_millis(220);

const DOCK_MINIMIZE_DEDUP_TTL: Duration = Duration::from_millis(550);
const RESTORE_MAXIMIZE_SUPPRESS_TTL: Duration = Duration::from_millis(900);
const PROVISIONAL_CLOSE_WINDOW: Duration = Duration::from_millis(40);
/// How long a caption-button genie waits on frame 0 for the window to actually minimize.
const CAPTION_MINIMIZE_HOLD: Duration = Duration::from_millis(400);
/// How long a caption-button close waits on frame 0 for the window to go away.
const CAPTION_CLOSE_HOLD: Duration = Duration::from_millis(350);
/// How long a click in the buttons corner of an app that draws its own waits on frame 0: the
/// click may have been on another of its buttons, and the window is frozen meanwhile.
const CAPTION_GUESS_HOLD: Duration = Duration::from_millis(150);
/// Longest a shortcut waits for the foreground window's capture (there was no press to start
/// it early).
const KEY_CAPTURE_WAIT: Duration = Duration::from_millis(45);

#[derive(Default)]
struct IconTargetMap {
    by_window: HashMap<WindowId, ScreenRect>,
    by_app: HashMap<String, ScreenRect>,
    pill_center: ScreenRect,
    /// Every Dock on screen: the overlay goes behind them, and a screen copy on it is left out
    /// under their glass.
    on_screen: Vec<DockPlace>,
    /// The captures behind the shell's glass, which get the overlay's frames from it (`GlassFeed`).
    glass_captures: GlassCaptures,
    /// The Docks on the other displays (with a Dock on every display): a window on one of
    /// them goes into that Dock's icon.
    others: Vec<OtherDockTargets>,
    /// The windows going into their icons or coming out of them now.
    busy: Vec<OnItsWay>,
    /// Where those going in land, as their Dock is now (`set_landing`).
    landings: Vec<(WindowId, ScreenRect)>,
    /// The Docks to wake when `busy` changes.
    docks: Vec<DockWakeHandle>,
    /// Where the next minimized window's tile of the main Dock will be, once the Dock has
    /// opened for it; `None` while windows minimize into their app's icon.
    next_tile: Option<ScreenRect>,
    /// The pictures of minimized windows for their tiles, read back once as they minimized
    /// (or found on disk, kept by the shell before this one).
    thumbnails: HashMap<WindowId, WindowThumbnail>,
    /// Counts the pictures published, so a Dock tells a new one of a window from the last.
    thumbnail_generation: u64,
    /// Windows going into the Dock whose pictures are on their way: their tiles wait unseen.
    pictures_coming: HashSet<WindowId>,
}

/// A window going into its icon in a Dock, or coming out of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OnItsWay {
    pub(crate) window: WindowId,
    pub(crate) icon: ScreenRect,
    pub(crate) into: bool,
}

impl OnItsWay {
    /// Whether that Dock is the one on `display`.
    fn is_on(&self, display: ScreenRect) -> bool {
        let icon = self.icon;
        display.contains(icon.x + icon.width / 2, icon.y + icon.height / 2)
    }
}

/// The picture of a minimized window for its tile in the Dock.
#[derive(Clone)]
pub struct WindowThumbnail {
    /// Grows with each picture published.
    pub generation: u64,
    pub picture: Arc<IconBitmap>,
}

/// A Dock on screen, the main one or another display's.
#[derive(Clone)]
pub struct DockPlace {
    /// The window that Dock is drawn on.
    pub hwnd: isize,
    /// The display it is on.
    pub display: ScreenRect,
    /// Where it draws now: its glass, and its icons where they rise above it (magnified,
    /// bouncing). It moves with hover, magnification and the slide.
    pub glass: ScreenRect,
    /// What its glass is drawn from.
    pub capture: Option<CaptureSource>,
}

/// Where the icons of a Dock on another display are.
struct OtherDockTargets {
    /// The display that Dock is on.
    display: ScreenRect,
    by_window: HashMap<WindowId, ScreenRect>,
    by_app: HashMap<String, ScreenRect>,
    pill_center: ScreenRect,
    /// As `IconTargetMap::next_tile`, for that Dock.
    next_tile: Option<ScreenRect>,
}

/// The icon for `win_id` (or its app, or the middle of the Dock) in one Dock's icons.
fn icon_in(
    by_window: &HashMap<WindowId, ScreenRect>,
    by_app: &HashMap<String, ScreenRect>,
    pill_center: ScreenRect,
    win_id: WindowId,
    app_id: Option<&str>,
) -> Option<ScreenRect> {
    if let Some(&rc) = by_window.get(&win_id)
        && !rc.is_empty()
    {
        return Some(rc);
    }
    if let Some(id) = app_id
        && let Some(&rc) = by_app.get(&id.to_ascii_lowercase())
        && !rc.is_empty()
    {
        return Some(rc);
    }
    (!pill_center.is_empty()).then_some(pill_center)
}

/// Thread-safe map from live windows / app IDs to physical screen rects of their Dock icons.
#[derive(Clone, Default)]
pub struct DockIconTargets(Arc<RwLock<IconTargetMap>>);

impl DockIconTargets {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update(
        &self,
        by_window: HashMap<WindowId, ScreenRect>,
        by_app: HashMap<String, ScreenRect>,
        pill_center: ScreenRect,
    ) {
        if let Ok(mut map) = self.0.write() {
            map.by_window = by_window;
            map.by_app = by_app;
            map.pill_center = pill_center;
        }
    }

    /// Where a Dock is now, for the window animations on its display.
    pub fn place_dock(&self, place: DockPlace) {
        if let Ok(mut map) = self.0.write() {
            match map.on_screen.iter_mut().find(|dock| dock.hwnd == place.hwnd) {
                Some(dock) => *dock = place,
                None => map.on_screen.push(place),
            }
        }
    }

    /// The Dock drawn on `hwnd` went away.
    pub fn forget_dock(&self, hwnd: isize) {
        if let Ok(mut map) = self.0.write() {
            map.on_screen.retain(|dock| dock.hwnd != hwnd);
        }
    }

    pub(crate) fn docks(&self) -> Vec<DockPlace> {
        self.0
            .read()
            .map(|map| map.on_screen.clone())
            .unwrap_or_default()
    }

    /// The captures the shell's glass is drawn from. The overlay is left out of them and hands
    /// them its frames instead, without a Genie's funnel going into the Dock.
    pub fn set_glass_captures(&self, captures: GlassCaptures) {
        if let Ok(mut map) = self.0.write() {
            map.glass_captures = captures;
        }
    }

    pub(crate) fn glass_captures(&self) -> Vec<CaptureSource> {
        self.0
            .read()
            .map(|map| map.glass_captures.all())
            .unwrap_or_default()
    }

    /// Where the icons of the Dock on another display (`display`) are now.
    pub fn update_other(
        &self,
        display: ScreenRect,
        by_window: HashMap<WindowId, ScreenRect>,
        by_app: HashMap<String, ScreenRect>,
        pill_center: ScreenRect,
    ) {
        if let Ok(mut map) = self.0.write() {
            match map.others.iter_mut().find(|dock| dock.display == display) {
                Some(dock) => {
                    dock.by_window = by_window;
                    dock.by_app = by_app;
                    dock.pill_center = pill_center;
                }
                None => map.others.push(OtherDockTargets {
                    display,
                    by_window,
                    by_app,
                    pill_center,
                    next_tile: None,
                }),
            }
        }
    }

    /// The Dock on `display` went away: its windows go into the main Dock again.
    pub fn remove_other(&self, display: ScreenRect) {
        if let Ok(mut map) = self.0.write() {
            map.others.retain(|dock| dock.display != display);
        }
    }

    /// Wakes `dock` whenever a window starts going into a Dock or coming out of one, and when
    /// it is done (`receiving`).
    pub fn watch(&self, dock: DockWakeHandle) {
        let pictures = match self.0.write() {
            Ok(mut map) if !map.docks.contains(&dock) => {
                map.docks.push(dock);
                !map.thumbnails.is_empty()
            }
            _ => false,
        };
        // Pictures came before the Dock (found on disk as the shell started): it looks again.
        if pictures {
            dock.wake();
        }
    }

    pub fn unwatch(&self, dock: DockWakeHandle) {
        if let Ok(mut map) = self.0.write() {
            map.docks.retain(|other| *other != dock);
        }
    }

    /// Whether a window is going into the Dock on `display` or coming out of it.
    pub fn receiving(&self, display: ScreenRect) -> bool {
        self.0
            .read()
            .is_ok_and(|map| map.busy.iter().any(|window| window.is_on(display)))
    }

    /// The windows going into the Dock on `display` now.
    pub fn going_into(&self, display: ScreenRect) -> Vec<WindowId> {
        let Ok(map) = self.0.read() else { return Vec::new() };
        let going = map.busy.iter().filter(|window| window.into && window.is_on(display));
        going.map(|window| window.window).collect()
    }

    /// Where `win_id`, on its way into a Dock, lands as that Dock is now: it changes as the
    /// pointer comes or goes, and the genie follows (`landing`).
    pub fn set_landing(&self, win_id: WindowId, landing: ScreenRect) {
        if let Ok(mut map) = self.0.write()
            && map.busy.iter().any(|window| window.into && window.window == win_id)
        {
            match map.landings.iter_mut().find(|(window, _)| *window == win_id) {
                Some((_, known)) => *known = landing,
                None => map.landings.push((win_id, landing)),
            }
        }
    }

    pub(crate) fn landing(&self, win_id: WindowId) -> Option<ScreenRect> {
        let map = self.0.read().ok()?;
        map.landings.iter().find(|(window, _)| *window == win_id).map(|(_, landing)| *landing)
    }

    /// The Docks are woken as a window sets off or is in, not as the icon it goes to moves.
    fn set_busy(&self, windows: Vec<OnItsWay>) {
        let docks = match self.0.write() {
            Ok(mut map) if map.busy != windows => {
                let who = |w: &OnItsWay| (w.window, w.into);
                let same = map.busy.iter().map(who).eq(windows.iter().map(who));
                map.landings.retain(|(window, _)| {
                    windows.iter().any(|w| w.into && w.window == *window)
                });
                map.busy = windows;
                if same {
                    return;
                }
                map.docks.clone()
            }
            _ => return,
        };
        for dock in docks {
            dock.wake();
        }
    }

    /// Where the next window minimized into the Dock on `display` (`None`: the main Dock) will
    /// have its tile, or `None` while windows minimize into their app's icon.
    pub fn set_next_tile(&self, display: Option<ScreenRect>, tile: Option<ScreenRect>) {
        if let Ok(mut map) = self.0.write() {
            match display {
                None => map.next_tile = tile,
                Some(display) => {
                    if let Some(dock) = map.others.iter_mut().find(|dock| dock.display == display)
                    {
                        dock.next_tile = tile;
                    }
                }
            }
        }
    }

    /// Where a window being minimized goes: the tile it is about to have in the Dock it is in,
    /// or its app's icon while windows minimize into it (`rect_for_window`).
    pub fn minimize_target(&self, win_id: WindowId, app_id: Option<&str>) -> Option<ScreenRect> {
        let tile = self.0.read().ok().and_then(|map| {
            if !map.others.is_empty()
                && let Some(display) = crate::dpi::display_rect_of_window(win_id)
                && let Some(dock) = map.others.iter().find(|dock| dock.display == display)
                && icon_in(&dock.by_window, &dock.by_app, dock.pill_center, win_id, app_id)
                    .is_some()
            {
                return dock.next_tile.filter(|_| dock.by_window.contains_key(&win_id));
            }
            map.next_tile.filter(|_| map.by_window.contains_key(&win_id))
        });
        tile.or_else(|| self.rect_for_window(win_id, app_id))
    }

    /// Keeps the picture of a window just minimized for its tile, and wakes the Docks to show it.
    pub fn publish_thumbnail(&self, win_id: WindowId, picture: Arc<IconBitmap>) {
        let docks = match self.0.write() {
            Ok(mut map) => {
                map.thumbnail_generation += 1;
                let generation = map.thumbnail_generation;
                map.thumbnails.insert(
                    win_id,
                    WindowThumbnail {
                        generation,
                        picture,
                    },
                );
                map.docks.clone()
            }
            Err(_) => return,
        };
        for dock in docks {
            dock.wake();
        }
    }

    /// Whether the picture of minimized window `win_id` is on its way (it is going into the
    /// Dock): its tile waits for it unseen.
    pub fn picture_coming(&self, win_id: WindowId) -> bool {
        self.0
            .read()
            .is_ok_and(|map| map.pictures_coming.contains(&win_id))
    }

    /// Says whether the picture of `win_id` is on its way, and wakes the Docks when that changes.
    fn set_picture_coming(&self, win_id: WindowId, coming: bool) {
        let docks = match self.0.write() {
            Ok(mut map) => {
                let changed = if coming {
                    map.pictures_coming.insert(win_id)
                } else {
                    map.pictures_coming.remove(&win_id)
                };
                if !changed {
                    return;
                }
                map.docks.clone()
            }
            Err(_) => return,
        };
        for dock in docks {
            dock.wake();
        }
    }

    /// The picture of minimized window `win_id`, when one was kept.
    pub fn thumbnail(&self, win_id: WindowId) -> Option<WindowThumbnail> {
        self.0.read().ok()?.thumbnails.get(&win_id).cloned()
    }

    /// Lets go of the pictures of every window but `keep` (those still in tiles), and says
    /// which went.
    pub fn retain_thumbnails(&self, keep: impl Fn(WindowId) -> bool) -> Vec<WindowId> {
        let mut gone = Vec::new();
        if let Ok(mut map) = self.0.write() {
            map.thumbnails.retain(|win, _| {
                let kept = keep(*win);
                if !kept {
                    gone.push(*win);
                }
                kept
            });
        }
        gone
    }

    /// The icon a window goes into: in the Dock on the window's own display when that display
    /// has one, else in the main Dock.
    pub fn rect_for_window(&self, win_id: WindowId, app_id: Option<&str>) -> Option<ScreenRect> {
        let map = self.0.read().ok()?;
        if !map.others.is_empty()
            && let Some(display) = crate::dpi::display_rect_of_window(win_id)
            && let Some(dock) = map.others.iter().find(|dock| dock.display == display)
            && let Some(rc) =
                icon_in(&dock.by_window, &dock.by_app, dock.pill_center, win_id, app_id)
        {
            return Some(rc);
        }
        icon_in(&map.by_window, &map.by_app, map.pill_center, win_id, app_id)
    }
}

/// Computes the overlay surface bounds and exact target icon rect for a Genie animation.
/// When the window lives on a different monitor than the Dock (e.g. secondary display at `x = -1920`
/// and Dock on primary display at `x = 0..1920`), spans the bounding box of BOTH monitors so the
/// Genie funnel physically glides across the bezel straight into the real Dock icon!
/// Falls back to clamping only if the combined virtual span exceeds GPU overlay safety limits
/// (`7680x4320`).
fn compute_genie_surface_and_target(
    src_rect: ScreenRect,
    raw_dst: ScreenRect,
) -> (ScreenRect, ScreenRect) {
    let src_mon = monitor_bounds_for_rect(src_rect);
    let dst_mon = monitor_bounds_for_rect(raw_dst);
    resolve_genie_bounds_for_monitors(src_mon, dst_mon, raw_dst)
}

fn resolve_genie_bounds_for_monitors(
    src_mon: ScreenRect,
    dst_mon: ScreenRect,
    raw_dst: ScreenRect,
) -> (ScreenRect, ScreenRect) {
    if src_mon == dst_mon {
        return (src_mon, raw_dst);
    }
    let combined = union_screen_rects(src_mon, dst_mon);
    if combined.width <= MAX_OVERLAY_WIDTH && combined.height <= MAX_OVERLAY_HEIGHT {
        (combined, raw_dst)
    } else {
        (src_mon, project_target_onto_monitor(raw_dst, src_mon))
    }
}

/// Fallback projection onto the window's monitor only when a multi-monitor virtual desktop exceeds
/// `MAX_OVERLAY_WIDTH x MAX_OVERLAY_HEIGHT`.
fn project_target_onto_monitor(target: ScreenRect, monitor: ScreenRect) -> ScreenRect {
    let cx = target.x + target.width / 2;
    let cy = target.y + target.height / 2;
    if monitor.contains(cx, cy) {
        return target;
    }
    let w = target.width.clamp(32, 96);
    let h = target.height.clamp(32, 96);
    let x = (cx - w / 2).clamp(monitor.x, (monitor.right() - w).max(monitor.x));
    let y = (cy - h / 2).clamp(monitor.y, (monitor.bottom() - h).max(monitor.y));
    ScreenRect::new(x, y, w, h)
}

/// RAII guard suppressing native Windows minimize/maximize/restore animations (`iMinAnimate = 0`)
/// while Mako window animations are active, restoring the user's exact original value on disable,
/// normal shutdown, or crash via `shell-recovery.exe --restore-min-animate <orig>` (B8).
struct SystemAnimationGuard {
    active: bool,
    original_min_animate: Option<i32>,
}

impl SystemAnimationGuard {
    const fn new() -> Self {
        Self {
            active: false,
            original_min_animate: None,
        }
    }

    fn enable(&mut self) {
        if self.active {
            return;
        }
        // A previous run that died without restoring left `iMinAnimate = 0` behind; its saved
        // original is the user's real preference, not the 0 we read now.
        let live = query_min_animate().unwrap_or(1);
        let orig = read_saved_min_animate().unwrap_or(live);
        self.original_min_animate = Some(orig);
        if orig != 0 {
            save_min_animate(orig);
            if live != 0 {
                let _ = set_min_animate(0);
            }
            update_recovery_min_animate(Some(orig));
        }
        self.active = true;
    }

    fn restore(&mut self) {
        if !self.active {
            return;
        }
        self.active = false;
        if let Some(orig) = self.original_min_animate.take()
            && orig != 0
        {
            let _ = set_min_animate(orig);
        }
        clear_saved_min_animate();
        update_recovery_min_animate(None);
    }
}

fn saved_min_animate_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(std::path::Path::new(&base).join("MakoShell").join("min-animate-original"))
}

fn read_saved_min_animate() -> Option<i32> {
    let text = std::fs::read_to_string(saved_min_animate_path()?).ok()?;
    text.trim().parse().ok().filter(|v| *v != 0)
}

fn save_min_animate(value: i32) {
    if let Some(path) = saved_min_animate_path() {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, value.to_string());
    }
}

fn clear_saved_min_animate() {
    if let Some(path) = saved_min_animate_path() {
        let _ = std::fs::remove_file(path);
    }
}

impl Drop for SystemAnimationGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

fn query_min_animate() -> Option<i32> {
    let mut info = ANIMATIONINFO {
        cbSize: std::mem::size_of::<ANIMATIONINFO>() as u32,
        iMinAnimate: 0,
    };
    // SAFETY: `info.cbSize` matches `ANIMATIONINFO` for `SPI_GETANIMATION`.
    unsafe {
        SystemParametersInfoW(
            SPI_GETANIMATION,
            info.cbSize,
            Some((&mut info as *mut ANIMATIONINFO).cast::<c_void>()),
            windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .ok()?;
    Some(info.iMinAnimate)
}

fn set_min_animate(value: i32) -> bool {
    let mut info = ANIMATIONINFO {
        cbSize: std::mem::size_of::<ANIMATIONINFO>() as u32,
        iMinAnimate: value,
    };
    // SAFETY: `info.cbSize` matches `ANIMATIONINFO` for `SPI_SETANIMATION`.
    unsafe {
        SystemParametersInfoW(
            SPI_SETANIMATION,
            info.cbSize,
            Some((&mut info as *mut ANIMATIONINFO).cast::<c_void>()),
            SPIF_SENDCHANGE,
        )
    }
    .is_ok()
}

/// The next display refresh (vblank) after `now` on the compositor's clock, from DWM's own
/// timing. Frames are stamped with the time they will actually be on screen and rendered once
/// per refresh, so the motion advances by exactly the same step every frame.
fn next_vblank(now: Instant, fallback_period: Duration) -> Instant {
    let mut info = DWM_TIMING_INFO {
        cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    let mut qpc_now = 0i64;
    let mut freq = 0i64;
    // SAFETY: Read-only DWM timing and performance counter queries into owned locals.
    let ok = unsafe {
        DwmGetCompositionTimingInfo(HWND::default(), &mut info).is_ok()
            && QueryPerformanceCounter(&mut qpc_now).is_ok()
            && QueryPerformanceFrequency(&mut freq).is_ok()
    };
    let period = info.qpcRefreshPeriod as i64;
    if !ok || freq <= 0 || period <= 0 || info.qpcVBlank == 0 {
        return now + fallback_period;
    }
    // DWM's vblank stamp can lie a few refreshes behind or ahead of now (it reports the one
    // it composes for); only its phase matters: the first vblank after now.
    let vblank = info.qpcVBlank as i64;
    let mut ahead = (vblank - qpc_now).rem_euclid(period);
    // Too close to make it: that frame goes out on the refresh after.
    if ahead < freq / 666 {
        ahead += period;
    }
    let nanos = (ahead as i128 * 1_000_000_000 / freq as i128).clamp(0, 50_000_000) as u64;
    now + Duration::from_nanos(nanos)
}

fn primary_vsync_period() -> Duration {
    let mut mode = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    // SAFETY: Read-only primary display refresh rate query.
    let hz = if unsafe { EnumDisplaySettingsW(PCWSTR::null(), ENUM_CURRENT_SETTINGS, &mut mode) }
        .as_bool()
        && mode.dmDisplayFrequency >= 30
        && mode.dmDisplayFrequency <= 500
    {
        mode.dmDisplayFrequency as u64
    } else {
        120
    };
    Duration::from_nanos(1_000_000_000 / hz)
}

enum WorkerCmd {
    UpdateSettings(WindowAnimationSettings),
    /// The displays or their wallpapers may have changed.
    RefreshWallpapers,
    DockMinimize {
        hwnd: isize,
        icon_rect: ScreenRect,
        on_minimize: Box<dyn FnOnce() + Send>,
    },
    DockRestore {
        hwnd: isize,
        icon_rect: ScreenRect,
        activation: Option<ActivationToken>,
        restore_signal: Arc<AtomicU8>,
        on_restore: Box<dyn FnOnce() + Send>,
    },
    DockPreCaptureClose {
        hwnd: isize,
        on_close: Box<dyn FnOnce() + Send>,
    },
    /// Bring a window that sits behind others forward with `ScaleActivate`: `on_activate`
    /// activates it (reporting through `restore_signal`), under the overlay when the animation
    /// runs, or right away when it does not apply.
    Activate {
        hwnd: isize,
        restore_signal: Arc<AtomicU8>,
        on_activate: Box<dyn FnOnce() + Send>,
    },
    /// The mouse went down near a window's caption buttons: refresh its snapshot.
    CaptionArm {
        hwnd: isize,
        hit: isize,
        button: Option<caption::CaptionButton>,
    },
    /// The mouse came up on that minimize or close button (`None`: somewhere in the buttons
    /// corner of an app that draws its own): show the animation's first frame now, before the
    /// app acts, and hold it there until the window minimizes or goes away.
    CaptionRelease {
        hwnd: isize,
        button: Option<caption::CaptionButton>,
        ack: caption::Ack,
    },
    /// Alt+F4 (`Close`) or Win+Down (`Minimize`) on the foreground window: the same, with the
    /// capture taken right now.
    KeyShortcut {
        hwnd: isize,
        button: caption::CaptionButton,
        ack: caption::Ack,
    },
    /// What closes a tab of the foreground window, and the window with its last (Ctrl+W, a click
    /// on something of the app's own in its bar): its close is drawn ahead, unseen, for the app
    /// may well keep it open (see `arm_close`).
    MayClose { hwnd: isize },
    /// Maximize or restore a window, whichever it is not: `on_zoom` does it, under the picture of
    /// the window as it is, or right away when there is nothing to animate.
    Zoom {
        hwnd: isize,
        on_zoom: Box<dyn FnOnce() + Send>,
    },
    /// What another thread heard of a window, taken with the hook events of the same cycle.
    Heard(HookEvent),
    Shutdown,
}

struct WorkerHandle {
    queue: Arc<Mutex<VecDeque<WorkerCmd>>>,
    wake: Arc<WakeEvent>,
    cached_hwnds: Arc<RwLock<HashSet<isize>>>,
    /// Set by the watchdog while the worker does not come back from something.
    stuck: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl WorkerHandle {
    fn send(&self, cmd: WorkerCmd) {
        if let Ok(mut q) = self.queue.lock() {
            q.push_back(cmd);
        }
        self.wake.signal();
    }

    /// Stops the worker, waiting two seconds at most. Called on the Dock's thread: it keeps
    /// answering what other threads send the Dock meanwhile, or both could wait on each other.
    fn shutdown(&mut self) {
        self.send(WorkerCmd::Shutdown);
        if let Some(handle) = self.thread.take() {
            let deadline = Instant::now() + WORKER_STOP_WAIT;
            let _ = crate::msg_wait::join_answering_messages(handle, deadline);
        }
    }
}

/// How long stopping the worker waits for it before leaving it to end on its own.
const WORKER_STOP_WAIT: Duration = Duration::from_secs(2);

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Top-level facade owned by `DockApp` coordinating GPU Genie + Top-to-Bottom Scale animations.
pub struct WindowAnimator {
    targets: DockIconTargets,
    settings: WindowAnimationSettings,
    sys_anim_guard: SystemAnimationGuard,
    /// The window the switcher would bring forward.
    next: NextForward,
    worker: Option<WorkerHandle>,
}

impl WindowAnimator {
    pub fn new(targets: DockIconTargets) -> Self {
        Self {
            targets,
            settings: WindowAnimationSettings {
                enabled: false,
                genie_minimize: false,
                top_scale_transitions: false,
            },
            sys_anim_guard: SystemAnimationGuard::new(),
            next: NextForward::default(),
            worker: None,
        }
    }

    /// Where the switcher says which window it would bring forward, for its picture to be there.
    pub fn next_forward(&self) -> NextForward {
        self.next.clone()
    }

    /// Applies updated `Settings -> Appearance` animation preferences in real time.
    /// Spawns the `mako-win-anim` thread lazily only when enabled; tears everything down
    /// cleanly (0 threads, 0 hooks, 0 VRAM, `SPI_SETANIMATION` restored) when disabled.
    pub fn apply_settings(&mut self, next: WindowAnimationSettings) {
        if self.settings == next && (next.any_active() == self.worker.is_some()) {
            return;
        }
        self.settings = next;
        if next.any_active() {
            self.sys_anim_guard.enable();
            if let Some(worker) = &self.worker {
                worker.send(WorkerCmd::UpdateSettings(next));
            } else {
                self.worker = spawn_worker(self.targets.clone(), next, self.next.clone());
            }
        } else {
            if let Some(mut worker) = self.worker.take() {
                worker.shutdown();
            }
            self.sys_anim_guard.restore();
        }
    }

    /// The worker, if it answers. While it is stuck, what is asked of windows is done with no
    /// animation: a click in the Dock always does what it is for.
    fn awake(&self) -> Option<&WorkerHandle> {
        self.worker.as_ref().filter(|worker| !worker.stuck.load(Ordering::Acquire))
    }

    /// Maximizes a window, or restores it, with its animation: `on_zoom` is what does it.
    pub fn start_zoom(&self, win_id: WindowId, on_zoom: Box<dyn FnOnce() + Send>) {
        match self.awake() {
            Some(worker) => worker.send(WorkerCmd::Zoom {
                hwnd: win_id.0 as isize,
                on_zoom,
            }),
            None => on_zoom(),
        }
    }

    /// The mouse went down on a button Mako put on a window: as on a button of its own, what an
    /// animation needs is made ready.
    pub fn window_pressed(&self, win_id: WindowId) {
        if let Some(worker) = &self.worker {
            worker.send(WorkerCmd::CaptionArm {
                hwnd: win_id.0 as isize,
                hit: 0,
                button: None,
            });
        }
    }

    /// The displays or their wallpapers may have changed: what animations show behind a window
    /// must follow.
    pub fn refresh_wallpapers(&self) {
        if let Some(worker) = &self.worker {
            worker.send(WorkerCmd::RefreshWallpapers);
        }
    }

    /// Returns `true` if Genie animations are currently active and the worker is running.
    pub fn genie_enabled(&self) -> bool {
        self.settings.genie_active() && self.worker.is_some()
    }

    /// Coordinates minimizing a window from the Dock: pre-captures a crisp GPU snapshot BEFORE
    /// `on_minimize()` executes `SW_MINIMIZE`, then plays Genie Minimize to `icon_rect`.
    /// Returns `true` if the animator took ownership of invoking `on_minimize`.
    pub fn start_dock_minimize(
        &self,
        win_id: WindowId,
        icon_rect: ScreenRect,
        on_minimize: Box<dyn FnOnce() + Send>,
    ) -> bool {
        if !self.settings.genie_active() {
            on_minimize();
            return false;
        }
        let Some(worker) = self.awake() else {
            on_minimize();
            return false;
        };
        worker.send(WorkerCmd::DockMinimize {
            hwnd: win_id.0 as isize,
            icon_rect,
            on_minimize,
        });
        true
    }

    /// Attempts to restore a minimized window from the Dock using Genie Reverse BEFORE revealing
    /// the real window (`t >= 0.85`), holding the overlay until the window is confirmed visible
    /// and honoring `ActivationContext` cancellation (B2/B4). A window with no picture of it
    /// (minimized before Mako started, or before Mako ever saw it) is restored under a copy of
    /// the screen and pours out in its first frame instead (`launch::RestorePlan::Cover`).
    /// Returns `true` if Genie Reverse took ownership (caller must extend `activation_deadline`!).
    pub fn try_start_dock_restore(
        &self,
        win_id: WindowId,
        icon_rect: ScreenRect,
        trace: DockLaunchTrace,
    ) -> bool {
        if !self.settings.genie_active() {
            return false;
        }
        let Some(worker) = self.awake() else {
            return false;
        };
        let raw = win_id.0 as isize;
        let has_cached = worker
            .cached_hwnds
            .read()
            .ok()
            .is_some_and(|set| set.contains(&raw));
        trace.record(format_args!(
            "restore: {}",
            if has_cached { "out of its picture" } else { "no picture: under a cover" }
        ));
        let restore_signal = Arc::new(AtomicU8::new(RESTORE_SIGNAL_PENDING));
        let restore_signal_cb = Arc::clone(&restore_signal);
        let on_restore: Box<dyn FnOnce() + Send> = Box::new(move || {
            Win32WindowTracker.focus_from_dock_with_signal(win_id, trace, restore_signal_cb);
        });
        worker.send(WorkerCmd::DockRestore {
            hwnd: raw,
            icon_rect,
            activation: None,
            restore_signal,
            on_restore,
        });
        true
    }

    /// Closes a window from a marble or the Dock: its picture goes over it before `on_close`, held
    /// until it is gone (and let go of at once if the app asks whether to save).
    pub fn notify_dock_close(&self, win_id: WindowId, on_close: Box<dyn FnOnce() + Send>) {
        if self.settings.top_scale_active()
            && let Some(worker) = self.awake()
        {
            worker.send(WorkerCmd::DockPreCaptureClose {
                hwnd: win_id.0 as isize,
                on_close,
            });
            return;
        }
        on_close();
    }

    /// Dock click on a running app whose window is neither minimized nor active. When the window
    /// is not maximized and other apps cover part of it, it comes forward with `ScaleActivate`;
    /// otherwise it is activated as usual. Returns `true` if the animator took the activation.
    ///
    /// Mako's own app switcher can bring windows forward through the same `WorkerCmd::Activate`.
    pub fn try_start_dock_activate(&self, win_id: WindowId, trace: DockLaunchTrace) -> bool {
        if !self.settings.top_scale_active() {
            return false;
        }
        let Some(worker) = self.awake() else {
            return false;
        };
        let restore_signal = Arc::new(AtomicU8::new(RESTORE_SIGNAL_PENDING));
        let signal = Arc::clone(&restore_signal);
        worker.send(WorkerCmd::Activate {
            hwnd: win_id.0 as isize,
            restore_signal,
            on_activate: Box::new(move || {
                Win32WindowTracker.focus_from_dock_with_signal(win_id, trace, signal);
            }),
        });
        true
    }

    /// Synchronously shuts down the worker and restores `SPI_SETANIMATION` before process exit.
    pub fn shutdown(&mut self) {
        if let Some(mut worker) = self.worker.take() {
            worker.shutdown();
        }
        self.sys_anim_guard.restore();
    }
}

impl Drop for WindowAnimator {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn spawn_worker(
    targets: DockIconTargets,
    initial_settings: WindowAnimationSettings,
    next: NextForward,
) -> Option<WorkerHandle> {
    let wake = Arc::new(WakeEvent::new().ok()?);
    let queue = Arc::new(Mutex::new(VecDeque::new()));
    let cached_hwnds = Arc::new(RwLock::new(HashSet::new()));

    let wake_t = Arc::clone(&wake);
    let queue_t = Arc::clone(&queue);
    let cached_t = Arc::clone(&cached_hwnds);
    let stuck = Arc::new(AtomicBool::new(false));
    let stuck_t = Arc::clone(&stuck);

    let thread = thread::Builder::new()
        .name("mako-win-anim".into())
        .spawn(move || {
            let told = Arc::clone(&wake_t);
            next.wakes(Arc::clone(&told));
            worker_main(targets, initial_settings, &next, wake_t, queue_t, cached_t, stuck_t);
            next.wakes_no_more(&told);
        })
        .ok()?;

    Some(WorkerHandle {
        queue,
        wake,
        cached_hwnds,
        stuck,
        thread: Some(thread),
    })
}

enum CapturePurpose {
    CacheRefresh {
        hwnd: isize,
        win_rc: ScreenRect,
        ext_rc: ScreenRect,
    },
    /// Captures the new post-maximize/unmaximize window texture asynchronously while the morph
    /// is ALREADY playing at 0 ms delay using `old_tex`, then hot-swaps it for smooth cross-fade.
    LiveSecondary {
        hwnd: isize,
        win_rc: ScreenRect,
        ext_rc: ScreenRect,
        /// How long the app has to draw itself at its new size before it is taken.
        settle: Duration,
        deadline: Instant,
    },
    /// The capture a window's picture was taken from as it was brought forward, kept running under
    /// the animation: what the window shows once it is in front is judged as a `LiveSecondary`.
    ActivateLive {
        hwnd: isize,
        win_rc: ScreenRect,
        ext_rc: ScreenRect,
    },
    DockMinimize {
        hwnd: isize,
        win_rc: ScreenRect,
        ext_rc: ScreenRect,
        icon_rect: ScreenRect,
        on_minimize: Option<Box<dyn FnOnce() + Send>>,
    },
    DockClose {
        hwnd: isize,
        win_rc: ScreenRect,
        ext_rc: ScreenRect,
        on_close: Option<Box<dyn FnOnce() + Send>>,
    },
    BackdropOnly {
        monitor_bounds: ScreenRect,
        excluded_hwnd: Option<isize>,
        deadline: Instant,
    },
    /// A new app window just appeared: waits for what is behind it (the screen without it), so
    /// the window can be hidden behind that and grown in with `ScaleOpen`.
    OpenAwaitBackdrop {
        hwnd: isize,
        ext_rc: ScreenRect,
        monitor_bounds: ScreenRect,
        shown_at: Instant,
        deadline: Instant,
    },
    /// The same capture kept running while the window opens, so what is behind it stays live
    /// (a video, an app redrawing) instead of freezing under the growing window.
    OpenLiveBackdrop {
        hwnd: isize,
        monitor_bounds: ScreenRect,
        until: Instant,
    },
}

struct InFlightCapture {
    win_session: Option<PendingWgcSession>,
    /// The session, while it is made elsewhere (`PendingWgcSession::start_apart`).
    starting: Option<Receiver<Option<Elsewhere<PendingWgcSession>>>>,
    purpose: CapturePurpose,
}

fn worker_main(
    targets: DockIconTargets,
    mut settings: WindowAnimationSettings,
    next: &NextForward,
    wake: Arc<WakeEvent>,
    queue: Arc<Mutex<VecDeque<WorkerCmd>>>,
    cached_hwnds: Arc<RwLock<HashSet<isize>>>,
    stuck: Arc<AtomicBool>,
) {
    // STRICT LIFO DROP ORDER (B4): `_ro` and `_dq` are declared FIRST so every D3D11/WinRT/DComp
    // object is dropped cleanly BEFORE `DispatcherQueue` shutdown and `RoUninitialize`.
    let Ok(_ro) = RoGuard::new() else {
        return;
    };
    let Ok(_dq) = DispatcherGuard::new() else {
        return;
    };

    // Slightly elevate animation thread priority (same as `glass_menu.rs`) for jitter-free 120 Hz.
    // SAFETY: Raises only this dedicated worker thread's priority; 0% CPU when blocked in kernel wait.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) };

    let Some(mut renderer) = OverlayRenderer::new() else {
        capture_log("genie: worker exit: overlay renderer unavailable");
        return;
    };
    let watchdog = watchdog::Watchdog::start(renderer.overlay_hwnd(), stuck);
    let Ok(dxgi_dev) = renderer.dcomp().dxgi_device() else {
        capture_log("genie: worker exit: no DXGI device");
        return;
    };
    let Ok(winrt_device) = create_winrt_d3d_device(&dxgi_dev) else {
        capture_log("genie: worker exit: no WinRT D3D device");
        return;
    };
    let mut backdrop_cap = BackdropCapturer::try_new(
        renderer.dcomp().device(),
        &dxgi_dev,
        Arc::clone(&wake),
    );
    let mut hooks = AnimWinEventHooks::install();
    let _caption = caption::CaptionWatch::start(Arc::clone(&queue), Arc::clone(&wake));
    let _moves = WindowMoves::watch({
        let (queue, wake) = (Arc::clone(&queue), Arc::clone(&wake));
        move |what| {
            let change = match what {
                WindowMove::Moved(hwnd) => foreground_maximize_change(hwnd),
                WindowMove::DragStarted(hwnd) => foreground_drag_change(hwnd, true),
                WindowMove::DragEnded(hwnd) => foreground_drag_change(hwnd, false),
                WindowMove::Caret(_) => None,
            };
            if let Some(change) = change {
                caption::push(&queue, &wake, WorkerCmd::Heard(change));
            }
        }
    });
    capture_log("genie: worker ready");
    let mut registry = KnownWindowRegistry::new(std::process::id());
    let mut cache = SnapshotCache::default();
    let mut coverage_probe = CoverageProbe::default();
    let pace_timer = HighResTimer::new();
    let frame_period = primary_vsync_period();
    // The clock of the display the overlay is on, if that is not DWM's, and where it was then.
    let mut own_clock: (ScreenRect, Option<DisplayClock>) = (ScreenRect::default(), None);

    let mut hook_events: Vec<HookEvent> = Vec::with_capacity(64);
    let mut batch_hides: Vec<isize> = Vec::with_capacity(8);
    let mut in_flight: Vec<InFlightCapture> = Vec::with_capacity(6);
    let mut deferred_fg_capture: Option<(isize, Instant)> = None;
    let mut live: Option<LiveWindowCapture> = None;
    let mut ahead: Ahead<PendingWgcSession> = Ahead::default();
    let mut zooming: Option<Zooming> = None;
    let mut recently_dock_minimized: HashMap<isize, Instant> = HashMap::new();
    let mut recently_restored: HashMap<isize, Instant> = HashMap::new();
    let mut active_fg_hwnd: isize = 0;
    let mut pending_launch: Option<launch::PendingLaunch> = None;
    let mut pending_restore: Option<launch::PendingRestore> = None;
    let mut next_frame_at: Option<Instant> = None;
    // The Dock icons the last frame had windows going into, and those the Docks were told of.
    let (mut dock_icons, mut called_icons) = (Vec::new(), Vec::new());
    // The windows on their way into the Dock, whose pictures their tiles get once they are in.
    let mut going_in: Vec<isize> = Vec::new();
    // Their pictures for their tiles, asked for as they start going in.
    let mut tile_pictures = TilePictures::default();
    restore_saved_tiles(targets.clone());
    let mut force_immediate_frame = false;
    let mut last_stale_evict = Instant::now();
    let mut running = true;

    // Seed initial foreground window tracking, capture its snapshot, and pre-warm overlay surface (B2).
    // SAFETY: Read-only foreground HWND lookup.
    let initial_fg = unsafe { GetForegroundWindow() };
    if !initial_fg.is_invalid() && registry.refresh_if_eligible(initial_fg).is_some() {
        hooks.track_foreground(initial_fg);
        active_fg_hwnd = initial_fg.0 as isize;
        renderer.prewarm_surface(monitor_bounds_for_hwnd(initial_fg));
        schedule_cache_refresh(active_fg_hwnd, &winrt_device, &wake, &mut registry, &mut in_flight);
    } else {
        renderer.prewarm_surface(crate::dpi::primary_monitor_metrics().screen_rect);
    }

    while running {
        gaps::spent(Part::Wait);
        watchdog.busy();
        if watchdog.take_fired() {
            // The worker was stuck and its overlay was hidden: whatever it was showing is stale.
            capture_log("genie: worker resumed after a stall, animations cleared");
            renderer.cancel_all();
            next_frame_at = None;
            force_immediate_frame = false;
        }

        // 1. Pump Win32 messages (delivers `SetWinEventHook` callbacks & overlay messages).
        pump_messages();

        // 2. Poll async wallpaper decode if ready.
        if let Some(bc) = &mut backdrop_cap {
            bc.poll_wallpaper(renderer.dcomp().device());
        }

        // 3. Process commands from `DockApp`.
        let mut cmds = Vec::new();
        if let Ok(mut q) = queue.lock() {
            while let Some(c) = q.pop_front() {
                cmds.push(c);
            }
        }
        for cmd in cmds {
            if let Some(cap) = &live
                && reads_snapshot_of(&cmd) == Some(cap.hwnd)
            {
                save_live_look(cap, &mut cache, &cached_hwnds, &renderer);
            }
            match cmd {
                WorkerCmd::Shutdown => {
                    running = false;
                    break;
                }
                WorkerCmd::Heard(event) => push_hook_event(event),
                WorkerCmd::RefreshWallpapers => {
                    if let Some(bc) = &mut backdrop_cap {
                        bc.refresh_wallpapers();
                    }
                }
                WorkerCmd::UpdateSettings(next) => {
                    settings = next;
                    if !settings.any_active() {
                        renderer.cancel_all();
                        in_flight.clear();
                        cache.clear();
                        sync_cached_hwnd_set(&cached_hwnds, &cache);
                        next_frame_at = None;
                        force_immediate_frame = false;
                    }
                }
                WorkerCmd::DockMinimize {
                    hwnd: raw,
                    icon_rect,
                    on_minimize,
                } => {
                    recently_dock_minimized.insert(raw, Instant::now());
                    handle_dock_minimize(
                        raw,
                        icon_rect,
                        on_minimize,
                        frame_period,
                        &winrt_device,
                        &wake,
                        &mut registry,
                        &mut cache,
                        &cached_hwnds,
                        &mut recently_dock_minimized,
                        &mut renderer,
                        &mut in_flight,
                        &mut next_frame_at,
                        &mut force_immediate_frame,
                    );
                }
                WorkerCmd::DockRestore {
                    hwnd: raw,
                    icon_rect,
                    activation,
                    restore_signal,
                    on_restore,
                } => {
                    recently_dock_minimized.remove(&raw);
                    recently_restored.insert(raw, Instant::now());
                    if let Some(at) = handle_dock_restore(
                        raw,
                        icon_rect,
                        activation,
                        restore_signal,
                        on_restore,
                        &mut registry,
                        &mut cache,
                        &mut renderer,
                        &mut pending_restore,
                        &mut force_immediate_frame,
                    ) {
                        next_frame_at = Some(at + frame_period);
                        force_immediate_frame = false;
                    }
                }
                WorkerCmd::CaptionArm {
                    hwnd: raw,
                    hit,
                    button,
                } => {
                    capture_log(&format!(
                        "genie: caption press hwnd={raw:#x} hit={hit} button={button:?}"
                    ));
                    // A new window may not have been one to follow as it came to the front.
                    let hwnd = HWND(raw as *mut c_void);
                    // SAFETY: Plain read.
                    if unsafe { GetForegroundWindow() } == hwnd {
                        hooks.track_foreground(hwnd);
                    }
                    if (settings.genie_active() || settings.top_scale_active())
                        && registry
                            .refresh_if_eligible(HWND(raw as *mut c_void))
                            .is_some()
                    {
                        if live_look(live.as_ref()) != Some(raw) {
                            schedule_cache_refresh(raw, &winrt_device, &wake, &mut registry, &mut in_flight);
                        } else if let Some(cap) = &live {
                            // As it is before anything happens to it: once it is maximized the
                            // only look there is would be of another size.
                            save_live_look(cap, &mut cache, &cached_hwnds, &renderer);
                        }
                        if let Some(button) = button {
                            prewarm_caption(raw, button, settings, &targets, &registry, &mut renderer);
                        } else if let Some(ext_rc) =
                            extended_frame_bounds(HWND(raw as *mut c_void))
                        {
                            let monitor = monitor_bounds_for_rect(ext_rc);
                            if !is_fullscreen_or_game(HWND(raw as *mut c_void), ext_rc, monitor) {
                                renderer.prewarm_surface(monitor);
                                prewarm_maximize_backdrop(
                                    raw,
                                    monitor,
                                    settings,
                                    &mut backdrop_cap,
                                    &winrt_device,
                                    &wake,
                                    &renderer,
                                    &mut in_flight,
                                );
                            }
                        }
                    }
                }
                WorkerCmd::Zoom { hwnd: raw, on_zoom } => {
                    if let Some(cap) = live.as_ref().filter(|cap| cap.hwnd == raw) {
                        save_live_look(cap, &mut cache, &cached_hwnds, &renderer);
                    }
                    // One asked for before is not left out.
                    let until = Instant::now() + ZOOM_WAIT;
                    if let Some(before) = zooming.replace(Zooming { raw, on_zoom, until }) {
                        (before.on_zoom)();
                    }
                }
                WorkerCmd::CaptionRelease {
                    hwnd: raw,
                    button,
                    ack,
                } => {
                    if caption_hold(
                        raw,
                        button,
                        CAPTION_CAPTURE_WAIT,
                        settings,
                        &targets,
                        &winrt_device,
                        &wake,
                        &mut registry,
                        &mut cache,
                        &cached_hwnds,
                        &mut in_flight,
                        live.as_ref().filter(|cap| cap.hwnd == raw),
                        &mut renderer,
                    ) {
                        next_frame_at = Some(Instant::now() + frame_period);
                        force_immediate_frame = false;
                    }
                    caption::signal(&ack);
                }
                WorkerCmd::KeyShortcut {
                    hwnd: raw,
                    button,
                    ack,
                } => {
                    if caption_hold(
                        raw,
                        Some(button),
                        KEY_CAPTURE_WAIT,
                        settings,
                        &targets,
                        &winrt_device,
                        &wake,
                        &mut registry,
                        &mut cache,
                        &cached_hwnds,
                        &mut in_flight,
                        live.as_ref().filter(|cap| cap.hwnd == raw),
                        &mut renderer,
                    ) {
                        next_frame_at = Some(Instant::now() + frame_period);
                        force_immediate_frame = false;
                    }
                    caption::signal(&ack);
                }
                WorkerCmd::MayClose { hwnd: raw } => {
                    if let Some(cap) = live.as_ref().filter(|cap| cap.hwnd == raw) {
                        arm_close(raw, settings, cap, &mut registry, &mut cache, &cached_hwnds, &mut renderer);
                    }
                }
                WorkerCmd::Activate {
                    hwnd: raw,
                    restore_signal,
                    on_activate,
                } => {
                    if let Some(at) = activate_window(
                        raw,
                        restore_signal,
                        on_activate,
                        ahead.take(raw),
                        &winrt_device,
                        &wake,
                        &mut registry,
                        &mut in_flight,
                        &mut cache,
                        &cached_hwnds,
                        &mut renderer,
                    ) {
                        next_frame_at = Some(at + frame_period);
                        force_immediate_frame = false;
                    }
                }
                WorkerCmd::DockPreCaptureClose {
                    hwnd: raw,
                    on_close,
                } => {
                    // As on a close button of the window's own: its picture is over it before it
                    // is told to close, and it is never seen gone with nothing in its place.
                    if can_close_under_picture(raw, &mut registry)
                        && caption_hold(
                            raw,
                            Some(caption::CaptionButton::Close),
                            KEY_CAPTURE_WAIT,
                            settings,
                            &targets,
                            &winrt_device,
                            &wake,
                            &mut registry,
                            &mut cache,
                            &cached_hwnds,
                            &mut in_flight,
                            live.as_ref().filter(|cap| cap.hwnd == raw),
                            &mut renderer,
                        )
                    {
                        on_close();
                        next_frame_at = Some(Instant::now() + frame_period);
                        force_immediate_frame = false;
                    } else {
                        handle_dock_close(
                            raw,
                            on_close,
                            &winrt_device,
                            &wake,
                            &mut registry,
                            &mut cache,
                            &mut renderer,
                            &mut in_flight,
                        );
                    }
                }
            }
        }
        if !running {
            break;
        }

        // A Dock's glass must never see a copy of itself on the overlay (`shell_glass`); it
        // gets the overlay's frames from its capture (`GlassFeed`).
        renderer.set_docks(targets.docks());
        renderer.set_glass_captures(targets.glass_captures());

        // 3b. The window the switcher would bring forward now is looked at meanwhile.
        ahead.tend(next.chosen().filter(|_| settings.top_scale_active()), |raw| {
            let hwnd = HWND(raw as *mut c_void);
            activation_target(hwnd, &mut registry).ok()?;
            Some(PendingWgcSession::start_apart(&winrt_device, hwnd, &wake))
        });
        if let Some(session) = ahead.session() {
            session.keep_newest();
        }

        // 4. Drain WinEvent hooks delivered during `pump_messages()`.
        //    Defer `HookEvent::Hide` to after the batch so same-batch `MinimizeStart`, `Cloaked`,
        //    `Show`, `Uncloaked`, or `Destroy` update state first.
        hook_events.clear();
        batch_hides.clear();
        drain_hook_events(&mut hook_events);
        // A window whose close was drawn ahead went: before anything else, as every frame until
        // then is one without it.
        if let Some(raw) = renderer.armed().filter(|_| renderer.armed_window_went(Instant::now())) {
            if registry.get(raw).is_some_and(|meta| !meta.covered) {
                renderer.reveal_close(None, PROVISIONAL_CLOSE_WINDOW);
                capture_log(&format!("genie: close of hwnd={raw:#x} was drawn ahead"));
                force_immediate_frame = true;
            } else {
                renderer.disarm();
            }
        }
        // 4a. A Mako app's window about to show asks for the cover itself (`opening.rs`):
        //     put it up now, then let the app show the window. One about to close asks for its
        //     picture over it, and lets go of what it draws under that.
        for (raw, ask) in opening::drain_requests() {
            let covered = match ask {
                opening::Ask::Opening => {
                    cover_opening_mako_window(raw, &settings, &mut pending_launch, &mut renderer)
                }
                opening::Ask::Closing => cover_closing_mako_window(
                    raw,
                    settings,
                    &targets,
                    &winrt_device,
                    &wake,
                    &mut registry,
                    &mut cache,
                    &cached_hwnds,
                    &mut in_flight,
                    live.as_ref().filter(|cap| cap.hwnd == raw),
                    &mut renderer,
                ),
            };
            if ask == opening::Ask::Opening {
                // Last, right before it shows: what it is given does not outlast a key.
                crate::front_pass::give_to_opening(raw);
            }
            opening::reply(raw, covered);
            if covered {
                next_frame_at = Some(Instant::now() + frame_period);
                force_immediate_frame = false;
            }
        }
        // 4b. That window shows under the cover: grow it in over the cover (see `launch.rs`).
        if let Some(pending) = pending_launch.as_ref() {
            let shown = hook_events.iter().position(|ev| {
                matches!(*ev, HookEvent::Show(raw) if launched_window_shown(raw, pending, &mut registry))
            });
            if let Some(i) = shown {
                let HookEvent::Show(raw) = hook_events.remove(i) else {
                    unreachable!("matched a Show above");
                };
                if show_launched_window(
                    raw,
                    pending,
                    &winrt_device,
                    &wake,
                    &mut registry,
                    &mut in_flight,
                    &mut cache,
                    &cached_hwnds,
                    &mut coverage_probe,
                    &mut renderer,
                ) {
                    next_frame_at = Some(Instant::now() + frame_period);
                    force_immediate_frame = false;
                }
                pending_launch = None;
            } else if pending.expired(Instant::now()) {
                capture_log(&format!(
                    "launch: gave up awaiting app={} hwnd={:#x} (it did not show)",
                    pending.app_id, pending.hwnd
                ));
                if renderer.take_launch_cover(pending.hwnd).is_some() {
                    renderer.hide_if_idle();
                }
                pending_launch = None;
            }
        }
        // An app minimizing, hiding, closing or maximizing its window on its own: save what the
        // live capture last saw of it before anything reads the snapshot.
        if let Some(cap) = &live
            && hook_events.iter().any(|ev| needs_last_look(ev, cap.hwnd))
        {
            save_live_look(cap, &mut cache, &cached_hwnds, &renderer);
        }
        // Anything that may have put one window over another, or is about a window known of.
        let mut order_changed = hook_events.iter().any(|ev| match *ev {
            HookEvent::CaptureStart(_) | HookEvent::MoveSizeStart(_) => false,
            HookEvent::Show(raw)
            | HookEvent::Hide(raw)
            | HookEvent::Cloaked(raw)
            | HookEvent::Uncloaked(raw)
            | HookEvent::Destroy(raw) => registry.contains(raw),
            _ => true,
        });
        for ev in hook_events.drain(..) {
            let shown = match ev {
                HookEvent::Show(raw) | HookEvent::Uncloaked(raw) => Some(raw),
                _ => None,
            };
            handle_hook_event(
                ev,
                settings,
                &targets,
                &winrt_device,
                &wake,
                &mut hooks,
                &mut registry,
                live.as_ref(),
                &mut cache,
                &cached_hwnds,
                &mut backdrop_cap,
                &mut renderer,
                &mut in_flight,
                &mut deferred_fg_capture,
                &mut recently_dock_minimized,
                &mut recently_restored,
                &mut active_fg_hwnd,
                &mut batch_hides,
                &mut force_immediate_frame,
                &mut tile_pictures,
            );
            order_changed |= shown.is_some_and(|raw| registry.contains(raw));
        }
        // 4c. A minimized window with no picture of it, restored under the cover: once it is
        //     back, it pours out of its icon in its first frame (see `launch.rs`).
        if let Some(pending) = pending_restore.as_ref() {
            let hwnd = HWND(pending.hwnd as *mut c_void);
            // SAFETY: Read-only window state queries on a window that may be gone.
            let back = unsafe {
                IsWindow(Some(hwnd)).as_bool()
                    && !IsIconic(hwnd).as_bool()
                    && IsWindowVisible(hwnd).as_bool()
            } && !is_window_cloaked(hwnd);
            let aborted =
                pending.restore_signal.load(Ordering::Acquire) == RESTORE_SIGNAL_ABORTED;
            match launch::restore_wait(back, aborted, pending.expired(Instant::now())) {
                launch::RestoreWait::Wait => {}
                launch::RestoreWait::Back => {
                    if pour_out_restored(
                        pending,
                        &winrt_device,
                        &wake,
                        &mut registry,
                        &mut in_flight,
                        &mut cache,
                        &cached_hwnds,
                        &mut coverage_probe,
                        &mut renderer,
                    ) {
                        next_frame_at = Some(Instant::now() + frame_period);
                        force_immediate_frame = false;
                    }
                    pending_restore = None;
                }
                launch::RestoreWait::GiveUp(why) => {
                    capture_log(&format!(
                        "genie: restore hwnd={:#x} under the cover given up: {why}",
                        pending.hwnd
                    ));
                    if renderer.take_launch_cover(pending.hwnd).is_some() {
                        renderer.hide_if_idle();
                    }
                    pending_restore = None;
                }
            }
        }

        let now = Instant::now();

        // 4b. Process deferred `HookEvent::Hide` at 0 ms as provisional `ScaleClose` (B5).
        //     `WindowMeta` & `SnapshotCache` stay intact during the 40 ms provisional window so
        //     false-positive hides (re-show/cloak/virtual desktop) cancel cleanly without losing state.
        for raw in batch_hides.drain(..) {
            if !settings.top_scale_active()
                || renderer.has_active_for(raw)
                || recently_dock_minimized
                    .get(&raw)
                    .is_some_and(|at| at.elapsed() < DOCK_MINIMIZE_DEDUP_TTL)
            {
                continue;
            }
            let Some(meta) = registry.check_hide_for_provisional_close(raw, now) else {
                continue;
            };
            // Closed behind other windows: its picture would come out over them.
            if meta.covered {
                continue;
            }
            let Some(snap) = cache.get(raw) else {
                continue;
            };
            let bounds = if !meta.extended_bounds.is_empty() {
                meta.extended_bounds
            } else {
                snap.extended_bounds
            };
            if bounds.is_empty() {
                continue;
            }
            let monitor = monitor_bounds_for_rect(bounds);
            renderer.push_animation(ActiveAnimation {
                hwnd: raw,
                kind: AnimKind::ScaleClose,
                started: false,
                started_at: now,
                duration: AnimKind::ScaleClose.duration(),
                monitor_bounds: monitor,
                src_rect: bounds,
                dst_rect: bounds,
                primary_tex: snap.texture,
                secondary_tex: None,
                secondary_attached_at: None,
                backdrop_tex: None,
                backdrop_rect: ScreenRect::default(),
                glass_patch: None,
                activation: None,
                on_restore: None,
                restore_fired: false,
                restore_signal: None,
                restore_confirmed_at: None,
                restore_confirmed_frames: 0,
                restore_ended_at: None,
                provisional_close_until: Some(now + PROVISIONAL_CLOSE_WINDOW),
                glide: None,
                needs_close_cleanup: true,
                hold: None,
            });
            force_immediate_frame = true;
        }

        // 4c. Only now: the windows that went above were judged by what was over them until then.
        if order_changed {
            registry.look_at_order();
        }

        // 5. Process deferred foreground snapshot settle (120 ms after focus change).
        //    Starting a capture session costs this thread tens of milliseconds: never while the
        //    overlay is animating (bringing a window forward changes the foreground mid-way).
        if let Some((raw, due)) = deferred_fg_capture
            && now >= due
            && !renderer.has_active()
        {
            deferred_fg_capture = None;
            if live_look(live.as_ref()) != Some(raw) {
                schedule_cache_refresh(
                    raw,
                    &winrt_device,
                    &wake,
                    &mut registry,
                    &mut in_flight,
                );
            }
        }

        // 5b. Keep the live capture on the foreground window and its snapshot fresh (it follows
        //     a foreground change once the overlay is done, for the same reason).
        tend_live_capture(
            &mut live,
            active_fg_hwnd,
            settings,
            &winrt_device,
            &wake,
            &mut registry,
            &mut cache,
            &cached_hwnds,
            &renderer,
        );

        // 6. Complete any ready or timed-out one-shot WGC captures.
        gaps::spent(Part::Asked);
        poll_in_flight_captures(
            now,
            frame_period,
            &winrt_device,
            &wake,
            live.as_ref(),
            &mut in_flight,
            &mut backdrop_cap,
            &mut cache,
            &cached_hwnds,
            &mut registry,
            &mut recently_dock_minimized,
            &mut renderer,
            &mut next_frame_at,
            &mut force_immediate_frame,
        );

        // 6b. A window to be maximized or restored, as soon as there is what to show over it.
        if let Some(Zooming { raw, on_zoom, until }) = zooming.take() {
            let ready = zoom_under_picture(raw, settings, &mut cache, &mut backdrop_cap, &mut renderer);
            match ready {
                ZoomPicture::Shown(at) => {
                    on_zoom();
                    next_frame_at = Some(at + frame_period);
                    force_immediate_frame = false;
                }
                ZoomPicture::Waits if Instant::now() < until => {
                    zooming = Some(Zooming { raw, on_zoom, until });
                }
                ZoomPicture::Waits | ZoomPicture::Never => {
                    capture_log(&format!("genie: zoom of hwnd={raw:#x} not animated"));
                    on_zoom();
                }
            }
        }

        gaps::spent(Part::Pictures);

        // 7. Render active animations strictly locked to `frame_period` (120.0 / 144.0 Hz),
        //    with immediate Frame 0 kickoff whenever a new animation starts.
        if renderer.has_active() {
            let render_now = Instant::now();
            let due = force_immediate_frame || next_frame_at.is_none_or(|t| render_now >= t);
            if due {
                force_immediate_frame = false;
                // Draw the frame as it should look when it reaches the screen (the coming
                // vblank), then wake just after that vblank for the following one.
                let bounds = renderer.surface_bounds();
                if own_clock.0 != bounds {
                    own_clock = (bounds, DisplayClock::of(bounds));
                }
                let own_refresh = own_clock.1.as_ref().and_then(|clock| {
                    clock.arm();
                    clock.next_after(render_now)
                });
                let shown_at =
                    own_refresh.unwrap_or_else(|| next_vblank(render_now, frame_period));
                renderer.follow_landings(shown_at, |raw, window| {
                    let icon = targets.landing(WindowId(raw as u64))?;
                    Some(compute_genie_surface_and_target(window, icon).1)
                });
                let report = renderer.render_frame(shown_at);
                dock_icons = report.dock_icons;
                for raw in report.fired_restores {
                    recently_restored.insert(raw, render_now);
                }
                // The restored window renders again under the overlay: fetch its live look to
                // fade in before the handoff (the genie showed the frame from the minimize).
                for raw in report.confirmed_restores {
                    if let Some(ext) = extended_frame_bounds(HWND(raw as *mut c_void)) {
                        schedule_live_secondary_capture(raw, ext, Duration::ZERO, &winrt_device, &wake, &mut in_flight);
                    }
                }
                for raw in report.zoomed {
                    if let Some(ext) = extended_frame_bounds(HWND(raw as *mut c_void)) {
                        if let Some(meta) = registry.get_mut(raw) {
                            meta.extended_bounds = ext;
                            // SAFETY: Read-only window state query.
                            meta.is_maximized =
                                unsafe { IsZoomed(HWND(raw as *mut c_void)) }.as_bool();
                        }
                        if let Some(cap) = live.as_ref().filter(|cap| cap.hwnd == raw) {
                            cap.discard_look_of_other_size(ext);
                        }
                        schedule_live_secondary_capture(raw, ext, NEW_SIZE_SETTLE, &winrt_device, &wake, &mut in_flight);
                    }
                }
                for raw in report.completed_closes {
                    registry.finalize_closed(raw, render_now);
                    let _ = cache.remove(raw);
                    sync_cached_hwnd_set(&cached_hwnds, &cache);
                }
                if renderer.has_active() {
                    next_frame_at = Some(shown_at + VBLANK_WAKE_MARGIN);
                } else {
                    next_frame_at = None;
                }
            }
        } else {
            next_frame_at = None;
            force_immediate_frame = false;
            // Asked for anew by the next animation: the display may change its rate by then.
            own_clock = (ScreenRect::default(), None);
            dock_icons.clear();
            renderer.maybe_release_idle_surface(now);
            if now.duration_since(last_stale_evict) >= Duration::from_secs(5) {
                cache.evict_stale(now, active_fg_hwnd);
                sync_cached_hwnd_set(&cached_hwnds, &cache);
                recently_dock_minimized
                    .retain(|_, at| now.duration_since(*at) < DOCK_MINIMIZE_DEDUP_TTL);
                recently_restored
                    .retain(|_, at| now.duration_since(*at) < RESTORE_MAXIMIZE_SUPPRESS_TTL);
                if let Some(bc) = &mut backdrop_cap {
                    bc.clear_cached_backdrop();
                }
                // A picture goes once its window is back on screen or closed; one minimized,
                // or hidden by its app from there, keeps it.
                // SAFETY: Only asks about a window (or what was one).
                let gone = targets.retain_thumbnails(|win| unsafe {
                    let hwnd = HWND(win.0 as isize as *mut c_void);
                    IsWindow(Some(hwnd)).as_bool()
                        && (IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool())
                });
                for win in gone {
                    capture_log(&format!("tile: picture of hwnd={:#x} let go", win.0));
                    tile_store::forget(win);
                }
                last_stale_evict = now;
            }
        }

        renderer.end_still(Instant::now());

        // 7a. A window going into the Dock leaves its picture for its tile there: asked for as
        // its genie starts, so it is in the tile as the genie lands. One that went in without
        // its picture (no minimize seen for it) gets it as it lands.
        going_in.retain(|&raw| {
            let still = renderer.has_active_kind_for(raw, AnimKind::GenieMinimize);
            if !still
                && !tile_pictures.knows(raw)
                && targets.thumbnail(WindowId(raw as u64)).is_none()
            {
                tile_pictures.ask(raw, &cache, &renderer, &targets);
            }
            still
        });
        tile_pictures.advance(&cache, &renderer, &targets, &in_flight);
        for raw in renderer.hwnds_of_kind(AnimKind::GenieMinimize) {
            if !going_in.contains(&raw) {
                going_in.push(raw);
            }
        }

        // 7b. A hidden Dock comes for a window on its way to it, and goes once it is in.
        if dock_icons != called_icons {
            called_icons.clone_from(&dock_icons);
            targets.set_busy(dock_icons.clone());
        }

        // 8. Exact kernel wait waking immediately on messages/WGC/commands OR exact `HighResTimer` tick.
        watchdog.idle();
        gaps::spent(Part::Rest);
        wait_next_cycle(
            &wake,
            pace_timer.as_ref(),
            next_frame_at,
            &renderer,
            &in_flight,
            deferred_fg_capture,
            if zooming.is_some() {
                Some(Instant::now() + Duration::from_millis(8))
            } else if !tile_pictures.is_idle() {
                // A tile's picture on its way back: looked for again shortly.
                Some(Instant::now() + TILE_READBACK_POLL)
            } else {
                live.as_ref().and_then(LiveWindowCapture::due)
            },
        );
    }
    drop(live);
    targets.set_busy(Vec::new());

    // Drain any pending callbacks on shutdown so windows aren't left un-restored/un-minimized.
    for mut cap in in_flight.drain(..) {
        match &mut cap.purpose {
            CapturePurpose::DockMinimize { on_minimize, .. } => {
                if let Some(cb) = on_minimize.take() {
                    cb();
                }
            }
            CapturePurpose::DockClose { on_close, .. } => {
                if let Some(cb) = on_close.take() {
                    cb();
                }
            }
            _ => {}
        }
    }
    renderer.cancel_all();
    cache.clear();
    sync_cached_hwnd_set(&cached_hwnds, &cache);
}

/// How long after a vblank the worker wakes to draw the next frame: past the vblank, with
/// most of the refresh left for the GPU and DWM.
/// Whether other apps' windows get the open animation (see `HookEvent::Show`).
const ANIMATE_FOREIGN_OPEN: bool = false;

/// How long a window that just appeared waits for the screen behind it before it is left alone.
const OPEN_BACKDROP_TIMEOUT: Duration = Duration::from_millis(200);
/// A desktop capture's first frames after its window list changes show bare wallpaper where
/// windows are; the full frame follows within about this long (see `dwm_capture.rs`).
const BACKDROP_SETTLE: Duration = Duration::from_millis(70);
/// How long the worker waits for a just-appeared window's own first frame.
const OPEN_WINDOW_CAPTURE_WAIT: Duration = Duration::from_millis(40);

const VBLANK_WAKE_MARGIN: Duration = Duration::from_micros(700);

/// Pumps this thread's messages, delivering the `SetWinEventHook` callbacks and the overlay's
/// messages, for at most `msg_wait::FRAME_PUMP_BUDGET`: a queue that never empties must not
/// stall the animation. What is left comes on the next cycle.
fn pump_messages() {
    // No quit is posted to this worker (one would be posted again for the next pump).
    let _ = crate::msg_wait::pump_for_frame(|msg| {
        // SAFETY: Standard Win32 STA dispatch of this thread's own message.
        unsafe {
            let _ = TranslateMessage(msg);
            DispatchMessageW(msg);
        }
        true
    });
}

/// Next wakeup for a desktop backdrop capture waiting for `BACKDROP_SETTLE`.
fn settled_capture_wakeup(started_at: Option<Instant>, now: Instant, deadline: Instant) -> Instant {
    match started_at.map(|at| at + BACKDROP_SETTLE) {
        Some(at) if at > now => at.min(deadline),
        _ => deadline,
    }
}

fn wait_next_cycle(
    wake: &WakeEvent,
    pace_timer: Option<&HighResTimer>,
    next_frame_at: Option<Instant>,
    renderer: &OverlayRenderer,
    in_flight: &[InFlightCapture],
    deferred_fg: Option<(isize, Instant)>,
    live_due: Option<Instant>,
) {
    let mut handles = [HANDLE::default(); 2];
    let mut count = 0usize;
    handles[count] = wake.handle();
    count += 1;

    let now = Instant::now();
    let timeout_ms: u32 = if let Some(frame_due) = next_frame_at {
        let remaining = frame_due.saturating_duration_since(now);
        if remaining.is_zero() {
            return;
        }
        if let Some(timer) = pace_timer
            && let Some(th) = timer.arm(remaining)
        {
            handles[count] = th;
            count += 1;
            // Timer wakes us with sub-millisecond precision; fallback timeout is safety cap only.
            (remaining.as_millis() as u32).saturating_add(4)
        } else {
            (remaining.as_millis() as u32).max(1)
        }
    } else {
        let mut next_due = [renderer.idle_release_deadline(), renderer.still_deadline(), renderer.armed_deadline()]
            .into_iter()
            .flatten()
            .min();
        if let Some((_, fg_due)) = deferred_fg {
            next_due = Some(next_due.map_or(fg_due, |a| a.min(fg_due)));
        }
        if let Some(due) = live_due {
            next_due = Some(next_due.map_or(due, |a| a.min(due)));
        }
        for cap in in_flight {
            let due = match &cap.purpose {
                CapturePurpose::BackdropOnly { deadline, .. }
                | CapturePurpose::OpenAwaitBackdrop { deadline, .. } => {
                    // Wake when the capture has settled, to take the frame it holds.
                    settled_capture_wakeup(cap.win_session.as_ref().map(|s| s.started_at), now, *deadline)
                }
                CapturePurpose::LiveSecondary { settle, deadline, .. } => cap
                    .win_session
                    .as_ref()
                    .map(|session| session.started_at + *settle)
                    .filter(|at| *at > now)
                    .unwrap_or(*deadline),
                CapturePurpose::OpenLiveBackdrop { until: deadline, .. } => *deadline,
                CapturePurpose::DockMinimize { .. } | CapturePurpose::DockClose { .. } => {
                    now + Duration::from_millis(8)
                }
                CapturePurpose::CacheRefresh { .. } | CapturePurpose::ActivateLive { .. } => {
                    now + Duration::from_millis(30)
                }
            };
            next_due = Some(next_due.map_or(due, |a| a.min(due)));
        }
        match next_due {
            Some(due) => due.saturating_duration_since(now).as_millis().min(60_000) as u32,
            None => INFINITE,
        }
    };

    // SAFETY: Kernel-level wait waking immediately on WinEvent messages, WGC frames, Dock commands, or HighResTimer.
    unsafe {
        let _ = MsgWaitForMultipleObjectsEx(
            Some(&handles[..count]),
            timeout_ms,
            QS_ALLINPUT,
            MWMO_INPUTAVAILABLE,
        );
    }
}

/// Shows the picture of a window as it is, in its place, for it to be maximized or restored under.
fn zoom_under_picture(
    raw: isize,
    settings: WindowAnimationSettings,
    cache: &mut SnapshotCache,
    backdrop_cap: &mut Option<BackdropCapturer>,
    renderer: &mut OverlayRenderer,
) -> ZoomPicture {
    let hwnd = HWND(raw as *mut c_void);
    // SAFETY: Read-only state queries.
    let (there, zoomed) = unsafe {
        let there = IsWindow(Some(hwnd)).as_bool() && !IsIconic(hwnd).as_bool();
        // One that is always on top would be over its own picture.
        let on_top = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
        (there && !on_top, IsZoomed(hwnd).as_bool())
    };
    if !there || !settings.top_scale_active() || renderer.has_active_for(raw) {
        return ZoomPicture::Never;
    }
    let Some(now_at) = extended_frame_bounds(hwnd) else {
        return ZoomPicture::Never;
    };
    let monitor = monitor_bounds_for_hwnd(hwnd);
    let picture = cache.get(raw).filter(|snap| {
        let was = snap.extended_bounds;
        (was.width, was.height) == (now_at.width, now_at.height)
    });
    // What is behind the window has to be there for it to grow over: it is maximized already then.
    let backdrop = backdrop_cap
        .as_mut()
        .and_then(|bc| bc.take_recent_backdrop(monitor, Some(raw), PREWARM_BACKDROP_MAX_AGE));
    let Some(picture) = picture.filter(|_| backdrop.is_some()) else {
        return ZoomPicture::Waits;
    };
    let kind = if zoomed {
        AnimKind::ScaleUnmaximize
    } else {
        AnimKind::ScaleMaximize
    };
    let now = Instant::now();
    let shown = renderer.present_frame_zero_and_flush(ActiveAnimation {
        hwnd: raw,
        kind,
        started: false,
        started_at: now,
        duration: kind.duration(),
        monitor_bounds: monitor,
        src_rect: now_at,
        dst_rect: now_at,
        primary_tex: picture.texture,
        secondary_tex: None,
        secondary_attached_at: None,
        backdrop_rect: if backdrop.is_some() { monitor } else { ScreenRect::default() },
        backdrop_tex: backdrop,
        glass_patch: None,
        activation: None,
        on_restore: None,
        restore_fired: false,
        restore_signal: None,
        restore_confirmed_at: None,
        restore_confirmed_frames: 0,
        restore_ended_at: None,
        provisional_close_until: None,
        glide: None,
        needs_close_cleanup: false,
        hold: Some(Hold {
            watch: HoldWatch::Zoom,
            bounds: now_at,
            deadline: now + ZOOM_ANSWER,
            enabled: true,
        }),
    });
    shown.map_or(ZoomPicture::Never, ZoomPicture::Shown)
}

/// A window to be maximized or restored, waiting for what its animation needs.
struct Zooming {
    raw: isize,
    on_zoom: Box<dyn FnOnce() + Send>,
    until: Instant,
}

/// What came of covering a window with its picture.
enum ZoomPicture {
    Shown(Instant),
    /// The picture, or what is behind the window, is not here yet.
    Waits,
    /// There is nothing to animate.
    Never,
}

/// Unified atomic Dock Minimize launch (B7): presents Frame 0, waits for GPU + `DwmFlush()`,
/// and ONLY THEN invokes `on_minimize()` so the real window never disappears before the overlay
/// is composited on screen.
#[allow(clippy::too_many_arguments)]
fn launch_dock_minimize(
    raw: isize,
    ext_rc: ScreenRect,
    icon_rect: ScreenRect,
    tex: GpuTexture,
    insert_fresh_snapshot: bool,
    on_minimize: Box<dyn FnOnce() + Send>,
    now: Instant,
    frame_period: Duration,
    registry: &mut KnownWindowRegistry,
    cache: &mut SnapshotCache,
    cached_hwnds: &Arc<RwLock<HashSet<isize>>>,
    recently_dock_minimized: &mut HashMap<isize, Instant>,
    renderer: &mut OverlayRenderer,
    next_frame_at: &mut Option<Instant>,
    force_immediate_frame: &mut bool,
) {
    if insert_fresh_snapshot {
        cache.insert(
            raw,
            CachedSnapshot {
                texture: tex.clone(),
                extended_bounds: ext_rc,
                is_minimized: true,
                captured_at: now,
                last_used_at: now,
            },
        );
    } else {
        cache.mark_minimized(raw, true);
    }
    registry.mark_minimized(raw, true);
    sync_cached_hwnd_set(cached_hwnds, cache);
    recently_dock_minimized.insert(raw, Instant::now());

    let (overlay_bounds, dst) = compute_genie_surface_and_target(ext_rc, icon_rect);
    let started_at = renderer.present_frame_zero_and_flush(ActiveAnimation {
        hwnd: raw,
        kind: AnimKind::GenieMinimize,
        started: false,
        started_at: now,
        duration: AnimKind::GenieMinimize.duration(),
        monitor_bounds: overlay_bounds,
        src_rect: ext_rc,
        dst_rect: dst,
        primary_tex: tex,
        secondary_tex: None,
        secondary_attached_at: None,
        backdrop_tex: None,
        backdrop_rect: ScreenRect::default(),
        glass_patch: None,
        activation: None,
        on_restore: None,
        restore_fired: false,
        restore_signal: None,
        restore_confirmed_at: None,
        restore_confirmed_frames: 0,
        restore_ended_at: None,
        provisional_close_until: None,
        glide: None,
        needs_close_cleanup: false,
        hold: None,
    });
    capture_log(&format!(
        "genie: minimize hwnd={raw:#x} frame zero {}",
        if started_at.is_some() { "presented" } else { "NOT presented" }
    ));
    on_minimize();
    if let Some(at) = started_at {
        *next_frame_at = Some(at + frame_period);
        *force_immediate_frame = false;
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_dock_minimize(
    raw: isize,
    icon_rect: ScreenRect,
    on_minimize: Box<dyn FnOnce() + Send>,
    frame_period: Duration,
    winrt_device: &IDirect3DDevice,
    wake: &Arc<WakeEvent>,
    registry: &mut KnownWindowRegistry,
    cache: &mut SnapshotCache,
    cached_hwnds: &Arc<RwLock<HashSet<isize>>>,
    recently_dock_minimized: &mut HashMap<isize, Instant>,
    renderer: &mut OverlayRenderer,
    in_flight: &mut Vec<InFlightCapture>,
    next_frame_at: &mut Option<Instant>,
    force_immediate_frame: &mut bool,
) {
    let hwnd = HWND(raw as *mut c_void);
    let Some(ext_rc) = extended_frame_bounds(hwnd) else {
        capture_log(&format!("genie: minimize hwnd={raw:#x} skipped: no frame bounds"));
        on_minimize();
        return;
    };
    let monitor = monitor_bounds_for_hwnd(hwnd);
    if is_fullscreen_or_game(hwnd, ext_rc, monitor) {
        capture_log(&format!("genie: minimize hwnd={raw:#x} skipped: fullscreen"));
        on_minimize();
        return;
    }
    capture_log(&format!(
        "genie: minimize hwnd={raw:#x} window={ext_rc:?} icon={icon_rect:?}"
    ));
    let (overlay_bounds, _) = compute_genie_surface_and_target(ext_rc, icon_rect);
    renderer.prewarm_surface(overlay_bounds);
    let _ = registry.refresh_if_eligible(hwnd);

    // If we already have a crisp snapshot matching the exact bounds (<= 600 ms), start with 0 ms delay!
    if let Some(snap) = cache.peek(raw).cloned()
        && snap.captured_at.elapsed() <= Duration::from_millis(600)
        && snap.extended_bounds == ext_rc
    {
        launch_dock_minimize(
            raw,
            ext_rc,
            icon_rect,
            snap.texture,
            false,
            on_minimize,
            Instant::now(),
            frame_period,
            registry,
            cache,
            cached_hwnds,
            recently_dock_minimized,
            renderer,
            next_frame_at,
            force_immediate_frame,
        );
        return;
    }

    let win_rc = raw_window_rect(hwnd).unwrap_or(ext_rc);
    let session = PendingWgcSession::start_for_window(winrt_device, hwnd, wake);
    if let Err(err) = &session {
        capture_log(&format!("genie: minimize hwnd={raw:#x} capture failed: {err:?}"));
    }
    if let Ok(session) = session {
        in_flight.push(InFlightCapture {
            win_session: Some(session),
            starting: None,
            purpose: CapturePurpose::DockMinimize {
                hwnd: raw,
                win_rc,
                ext_rc,
                icon_rect,
                on_minimize: Some(on_minimize),
            },
        });
    } else if let Some(snap) = cache.get(raw) {
        // Fallback to cached snapshot if WGC creation failed transiently.
        launch_dock_minimize(
            raw,
            ext_rc,
            icon_rect,
            snap.texture,
            false,
            on_minimize,
            Instant::now(),
            frame_period,
            registry,
            cache,
            cached_hwnds,
            recently_dock_minimized,
            renderer,
            next_frame_at,
            force_immediate_frame,
        );
    } else {
        capture_log(&format!("genie: minimize hwnd={raw:#x} skipped: no snapshot"));
        on_minimize();
    }
}

/// How often a tile's picture on its way back from the GPU is looked for.
const TILE_READBACK_POLL: Duration = Duration::from_millis(2);

/// Longest a minimized window's picture waits for its genie to start (its capture), before it
/// is read from the snapshot there is.
const TILE_WAITS_FOR_GENIE: Duration = Duration::from_millis(600);
/// A window just minimized is given this long for its genie to be started, before it is taken
/// to have none.
const TILE_GENIE_GRACE: Duration = Duration::from_millis(60);

/// A window minimized whose picture its tile waits for.
struct ComingTile {
    raw: isize,
    since: Instant,
    /// Its picture was asked of the GPU (or could not be).
    asked: bool,
}

/// The pictures of the windows going into the Dock, for their tiles: asked for of the GPU as
/// their genies start, taken without waiting for it, and given to the Docks, which keep the
/// tiles unseen until then.
#[derive(Default)]
struct TilePictures {
    coming: Vec<ComingTile>,
    /// On their way back from the GPU.
    readbacks: Vec<(isize, PictureReadback)>,
}

impl TilePictures {
    /// Nothing on its way: no need to look again.
    fn is_idle(&self) -> bool {
        self.coming.is_empty() && self.readbacks.is_empty()
    }

    /// Whether the picture of `raw` is awaited or on its way.
    fn knows(&self, raw: isize) -> bool {
        self.coming.iter().any(|c| c.raw == raw) || self.readbacks.iter().any(|(r, _)| *r == raw)
    }

    /// `raw` was minimized: its tile waits for its picture, when there is one to read.
    fn expect(&mut self, raw: isize, cache: &SnapshotCache, targets: &DockIconTargets) {
        if cache.peek(raw).is_none() {
            return;
        }
        self.coming.retain(|c| c.raw != raw);
        self.readbacks.retain(|(r, _)| *r != raw);
        self.coming.push(ComingTile {
            raw,
            since: Instant::now(),
            asked: false,
        });
        targets.set_picture_coming(WindowId(raw as u64), true);
    }

    /// Asks the GPU for a small copy of the picture of `raw`, minimized, for its tile: the
    /// level of its mip chain just larger than the tile draws it. Once, as it goes in (nothing
    /// is read while it stays there), and without waiting: [`Self::advance`] takes it.
    fn ask(
        &mut self,
        raw: isize,
        cache: &SnapshotCache,
        renderer: &OverlayRenderer,
        targets: &DockIconTargets,
    ) {
        if let Some(coming) = self.coming.iter_mut().find(|c| c.raw == raw) {
            coming.asked = true;
        }
        // SAFETY: Only asks whether the window is minimized.
        let minimized = unsafe { IsIconic(HWND(raw as *mut c_void)) }.as_bool();
        let dcomp = renderer.dcomp();
        let readback = cache.peek(raw).filter(|_| minimized).and_then(|snap| {
            PictureReadback::ask(
                dcomp.device(),
                dcomp.immediate_context(),
                &snap.texture,
                MINIMIZED_PICTURE_SIDE,
            )
        });
        self.readbacks.retain(|(r, _)| *r != raw);
        match readback {
            Some(readback) => self.readbacks.push((raw, readback)),
            None => {
                self.coming.retain(|c| c.raw != raw);
                targets.set_picture_coming(WindowId(raw as u64), false);
            }
        }
    }

    /// Takes the pictures the GPU has made and gives them to the tiles; asks for those whose
    /// genies have started (or that will have none).
    fn advance(
        &mut self,
        cache: &SnapshotCache,
        renderer: &OverlayRenderer,
        targets: &DockIconTargets,
        in_flight: &[InFlightCapture],
    ) {
        if !self.readbacks.is_empty() {
            let context = renderer.dcomp().immediate_context();
            for (raw, readback) in std::mem::take(&mut self.readbacks) {
                match readback.take(context) {
                    Ok(picture) => publish_tile_picture(raw, picture, targets),
                    Err(readback) => self.readbacks.push((raw, readback)),
                }
            }
        }
        let mut to_ask = Vec::new();
        let readbacks = &self.readbacks;
        self.coming.retain(|c| {
            if readbacks.iter().any(|(r, _)| *r == c.raw) {
                return true;
            }
            if c.asked {
                // Its picture is in (or could not be had): the tile shows.
                targets.set_picture_coming(WindowId(c.raw as u64), false);
                return false;
            }
            let flying = renderer.has_active_kind_for(c.raw, AnimKind::GenieMinimize);
            let starting = c.since.elapsed() < TILE_GENIE_GRACE
                || in_flight.iter().any(|cap| {
                    matches!(cap.purpose, CapturePurpose::DockMinimize { hwnd, .. } if hwnd == c.raw)
                });
            if flying || !starting || c.since.elapsed() >= TILE_WAITS_FOR_GENIE {
                to_ask.push(c.raw);
            }
            true
        });
        for raw in to_ask {
            self.ask(raw, cache, renderer, targets);
        }
    }
}

/// Gives the tile of `raw` its picture back from the GPU, made the size the largest tile draws
/// it, and keeps it on disk for a shell started again.
fn publish_tile_picture(raw: isize, picture: Option<IconBitmap>, targets: &DockIconTargets) {
    let hwnd = HWND(raw as *mut c_void);
    // SAFETY: Only asks whether the window is minimized.
    if !unsafe { IsIconic(hwnd) }.as_bool() {
        // Back on screen before its picture came: its tile is gone.
        return;
    }
    let Some(picture) = picture.filter(IconBitmap::is_valid) else {
        capture_log(&format!("tile: picture of hwnd={raw:#x} did not come back"));
        return;
    };
    let picture = Arc::new(picture.fit_within(MINIMIZED_PICTURE_SIDE));
    let mut pid = 0u32;
    // SAFETY: Reads the process of a window, into a local.
    let _ = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    capture_log(&format!(
        "tile: picture of hwnd={raw:#x} {}x{}",
        picture.width, picture.height
    ));
    let win = WindowId(raw as u64);
    targets.publish_thumbnail(win, Arc::clone(&picture));
    tile_store::save(win, pid, picture);
}

/// Gives the tiles of windows still minimized the pictures the shell before this one kept of
/// them (an update or a restart in between), and deletes those of windows since restored or
/// closed. Read off this thread: the files are small, but a disk may be slow to wake.
fn restore_saved_tiles(targets: DockIconTargets) {
    let _ = thread::Builder::new()
        .name("mako-tile-restore".into())
        .spawn(move || {
            let Some(folder) = tile_store::folder() else {
                return;
            };
            for saved in tile_store::load_all(&folder) {
                let hwnd = HWND(saved.window.0 as isize as *mut c_void);
                let mut pid = 0u32;
                // SAFETY: Only asks about a window (or what was one), into a local.
                let same = unsafe {
                    IsWindow(Some(hwnd)).as_bool()
                        && (IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool())
                        && GetWindowThreadProcessId(hwnd, Some(&mut pid)) != 0
                } && pid == saved.pid;
                if !same {
                    tile_store::forget(saved.window);
                } else if targets.thumbnail(saved.window).is_none() {
                    capture_log(&format!(
                        "tile: picture of hwnd={:#x} found on disk",
                        saved.window.0
                    ));
                    targets.publish_thumbnail(saved.window, Arc::new(saved.picture));
                }
            }
        });
}

/// A snapshot this recent still shows the window as it is when its minimize button is clicked.
const CAPTION_SNAPSHOT_FRESH: Duration = Duration::from_millis(250);
/// Longest the caption minimize waits for the window's capture to arrive.
const CAPTION_CAPTURE_WAIT: Duration = Duration::from_millis(35);

/// The minimize or close button of `raw` was pressed: gets the surface its animation will need
/// ready now, so that none is made while the release is held back.
fn prewarm_caption(
    raw: isize,
    button: caption::CaptionButton,
    settings: WindowAnimationSettings,
    targets: &DockIconTargets,
    registry: &KnownWindowRegistry,
    renderer: &mut OverlayRenderer,
) {
    let Some(src) = extended_frame_bounds(HWND(raw as *mut c_void)).filter(|r| !r.is_empty())
    else {
        return;
    };
    let bounds = match button {
        caption::CaptionButton::Close if settings.top_scale_active() => {
            Some(monitor_bounds_for_rect(src))
        }
        caption::CaptionButton::Minimize if settings.genie_active() => {
            let app_id = registry.get(raw).map(|m| m.app_id.clone());
            targets
                .minimize_target(WindowId(raw as u64), app_id.as_deref())
                .map(|icon| compute_genie_surface_and_target(src, icon).0)
        }
        _ => None,
    };
    if let Some(bounds) = bounds {
        renderer.prewarm_surface(bounds);
    }
}

/// Waits for a capture's next frame, or anything else for the worker, until `deadline`.
fn wait_for_frame(wake: &WakeEvent, deadline: Instant) {
    let left = deadline.saturating_duration_since(Instant::now());
    // SAFETY: A bounded wait on the worker's own event.
    unsafe { WaitForSingleObject(wake.handle(), (left.as_millis() as u32).clamp(1, 8)) };
}

/// Completes the pending snapshot capture of `raw` right now, waiting up to `wait` for its
/// frame (the capture's frame pool is free-threaded, so it arrives without the message loop).
fn finish_cache_refresh_now(
    raw: isize,
    wait: Duration,
    wake: &WakeEvent,
    in_flight: &mut Vec<InFlightCapture>,
    cache: &mut SnapshotCache,
    cached_hwnds: &Arc<RwLock<HashSet<isize>>>,
    renderer: &OverlayRenderer,
) {
    let Some(idx) = in_flight
        .iter()
        .position(|c| matches!(c.purpose, CapturePurpose::CacheRefresh { hwnd, .. } if hwnd == raw))
    else {
        return;
    };
    let CapturePurpose::CacheRefresh { win_rc, ext_rc, .. } = in_flight[idx].purpose else {
        return;
    };
    let Some(session) = in_flight[idx].win_session.as_ref() else {
        return;
    };
    let deadline = Instant::now() + wait;
    let frame = loop {
        if let Some(frame) = session.try_take_frame() {
            break Some(frame);
        }
        if Instant::now() >= deadline {
            break None;
        }
        wait_for_frame(wake, deadline);
    };
    // What woke these waits may have been meant for the worker's loop: it looks again.
    wake.signal();
    let Some(frame) = frame else {
        capture_log(&format!("genie: caption hwnd={raw:#x} capture not ready"));
        return;
    };
    let device = renderer.dcomp().device().clone();
    let context = renderer.dcomp().immediate_context().clone();
    let copied = copy_window_frame_to_gpu(&device, &context, raw, &frame, win_rc, ext_rc);
    // Close the WGC frame before `swap_remove` tears down its session/pool.
    let _ = frame.Close();
    if let Ok(tex) = copied {
        let now = Instant::now();
        cache.insert(
            raw,
            CachedSnapshot {
                texture: tex,
                extended_bounds: ext_rc,
                is_minimized: false,
                captured_at: now,
                last_used_at: now,
            },
        );
        sync_cached_hwnd_set(cached_hwnds, cache);
    }
    in_flight.swap_remove(idx);
}

/// A window's first drawn frame after it showed (see [`capture_shown_window`]).
struct ShownWindowFrame {
    texture: Option<GpuTexture>,
    /// Frames that came before it with nothing drawn in their middle.
    empty_frames: u32,
    /// How much of the middle of the last frame looked at is drawn, 0 to 1.
    coverage: f32,
}

/// Below this share of drawn pixels in its middle a window frame counts as not drawn yet.
const DRAWN_COVERAGE: f32 = 0.02;

/// Like [`finish_cache_refresh_now`] for a window that just showed: its first capture can come
/// before DWM has its content (fully transparent), so frames are taken until one has something
/// drawn, or `wait` runs out. The drawn frame goes into the cache.
#[allow(clippy::too_many_arguments)]
fn capture_shown_window(
    raw: isize,
    wait: Duration,
    wake: &WakeEvent,
    in_flight: &mut Vec<InFlightCapture>,
    cache: &mut SnapshotCache,
    cached_hwnds: &Arc<RwLock<HashSet<isize>>>,
    coverage_probe: &mut CoverageProbe,
    renderer: &OverlayRenderer,
) -> ShownWindowFrame {
    let mut out = ShownWindowFrame {
        texture: None,
        empty_frames: 0,
        coverage: 0.0,
    };
    let Some(idx) = in_flight
        .iter()
        .position(|c| matches!(c.purpose, CapturePurpose::CacheRefresh { hwnd, .. } if hwnd == raw))
    else {
        return out;
    };
    let CapturePurpose::CacheRefresh { win_rc, ext_rc, .. } = in_flight[idx].purpose else {
        return out;
    };
    let device = renderer.dcomp().device().clone();
    let context = renderer.dcomp().immediate_context().clone();
    let deadline = Instant::now() + wait;
    if let Some(session) = in_flight[idx].win_session.as_ref() {
        while Instant::now() < deadline {
            let Some(frame) = session.try_take_frame() else {
                wait_for_frame(wake, deadline);
                continue;
            };
            // Probe the WGC surface directly using the cached 16x16 staging texture so empty
            // frames never allocate a full mipmapped copy or run `GenerateMips`.
            out.coverage = coverage_probe
                .wgc_frame_coverage(&device, &context, &frame, win_rc, ext_rc)
                .unwrap_or(1.0);
            if out.coverage < DRAWN_COVERAGE {
                out.empty_frames += 1;
                let _ = frame.Close();
                continue;
            }
            let Ok(tex) = copy_window_frame_to_gpu(&device, &context, raw, &frame, win_rc, ext_rc) else {
                let _ = frame.Close();
                continue;
            };
            let _ = frame.Close();
            let now = Instant::now();
            cache.insert(
                raw,
                CachedSnapshot {
                    texture: tex.clone(),
                    extended_bounds: ext_rc,
                    is_minimized: false,
                    captured_at: now,
                    last_used_at: now,
                },
            );
            sync_cached_hwnd_set(cached_hwnds, cache);
            out.texture = Some(tex);
            break;
        }
        // As in `finish_cache_refresh_now`.
        wake.signal();
    }
    in_flight.swap_remove(idx);
    out
}

/// A caption click or shortcut is about to minimize or close `raw`: makes sure its snapshot
/// shows it as it is now (finishing the capture started on the press, or taking one, waiting
/// at most `capture_wait`), then holds the animation's first frame over it. `None` is a click
/// in the buttons corner of an app that draws its own: either may follow, or nothing.
#[allow(clippy::too_many_arguments)]
fn caption_hold(
    raw: isize,
    button: Option<caption::CaptionButton>,
    capture_wait: Duration,
    settings: WindowAnimationSettings,
    targets: &DockIconTargets,
    winrt_device: &IDirect3DDevice,
    wake: &Arc<WakeEvent>,
    registry: &mut KnownWindowRegistry,
    cache: &mut SnapshotCache,
    cached_hwnds: &Arc<RwLock<HashSet<isize>>>,
    in_flight: &mut Vec<InFlightCapture>,
    live: Option<&LiveWindowCapture>,
    renderer: &mut OverlayRenderer,
) -> bool {
    use caption::CaptionButton;
    let minimize = settings.genie_active() && button != Some(CaptionButton::Close);
    let close = settings.top_scale_active() && button != Some(CaptionButton::Minimize);
    if !minimize && !close {
        return false;
    }
    // A live capture already holds the window's newest frame (it gets one on every change).
    let fresh = live_look(live).is_some()
        || cache
            .peek(raw)
            .is_some_and(|s| s.captured_at.elapsed() <= CAPTION_SNAPSHOT_FRESH);
    if !fresh {
        schedule_cache_refresh(raw, winrt_device, wake, registry, in_flight);
    }
    finish_cache_refresh_now(raw, capture_wait, wake, in_flight, cache, cached_hwnds, renderer);
    if let Some(cap) = live {
        if let Some((win_rc, ext_rc)) = rects_on_screen(HWND(raw as *mut c_void)) {
            cap.moved(win_rc, ext_rc);
        }
        save_live_look(cap, cache, cached_hwnds, renderer);
    }
    let (watch, hold_for) = match button {
        Some(CaptionButton::Minimize) => (HoldWatch::Minimize, CAPTION_MINIMIZE_HOLD),
        Some(CaptionButton::Close) => (HoldWatch::Close, CAPTION_CLOSE_HOLD),
        None => (HoldWatch::Either, CAPTION_GUESS_HOLD),
    };
    start_caption_hold(raw, watch, hold_for, minimize, close, targets, registry, cache, renderer)
}

/// How long the close of a window is kept drawn ahead: past what an app takes from the key to its
/// window going (0.2 to 0.6 s for a browser's last tab), and soon off the screen when it stays.
const ARMED_CLOSE: Duration = Duration::from_millis(1500);

/// `raw`, in front and seen by `live`, may be about to close by itself, or to stay with one tab
/// less: draws the first frame of its close now, with nothing of it showing (see
/// `OverlayRenderer::arm_close`).
fn arm_close(
    raw: isize,
    settings: WindowAnimationSettings,
    live: &LiveWindowCapture,
    registry: &mut KnownWindowRegistry,
    cache: &mut SnapshotCache,
    cached_hwnds: &Arc<RwLock<HashSet<isize>>>,
    renderer: &mut OverlayRenderer,
) {
    if !settings.top_scale_active() || renderer.has_active() || !can_close_under_picture(raw, registry) {
        return;
    }
    let deadline = Instant::now() + ARMED_CLOSE;
    // A key held down asks again before the window has changed: it is drawn already.
    if !live.is_unsaved() && renderer.keep_armed(raw, deadline) {
        return;
    }
    let hwnd = HWND(raw as *mut c_void);
    if let Some((win_rc, ext_rc)) = rects_on_screen(hwnd) {
        live.moved(win_rc, ext_rc);
    }
    if !live.has_look() {
        return;
    }
    save_live_look(live, cache, cached_hwnds, renderer);
    let (Some(snap), Some(bounds)) = (cache.get(raw), extended_frame_bounds(hwnd)) else {
        return;
    };
    if bounds.is_empty() || snap.extended_bounds != bounds {
        return;
    }
    renderer.arm_close(ActiveAnimation {
        hwnd: raw,
        kind: AnimKind::ScaleClose,
        started: false,
        started_at: Instant::now(),
        duration: AnimKind::ScaleClose.duration(),
        monitor_bounds: monitor_bounds_for_rect(bounds),
        src_rect: bounds,
        dst_rect: bounds,
        primary_tex: snap.texture,
        secondary_tex: None,
        secondary_attached_at: None,
        backdrop_tex: None,
        backdrop_rect: ScreenRect::default(),
        glass_patch: None,
        activation: None,
        on_restore: None,
        restore_fired: false,
        restore_signal: None,
        restore_confirmed_at: None,
        restore_confirmed_frames: 0,
        restore_ended_at: None,
        provisional_close_until: None,
        glide: None,
        needs_close_cleanup: true,
        hold: Some(close_hold(hwnd, bounds, deadline)),
    });
}

fn close_hold(hwnd: HWND, bounds: ScreenRect, deadline: Instant) -> Hold {
    Hold {
        watch: HoldWatch::Close,
        bounds,
        deadline,
        // SAFETY: Read-only state query.
        enabled: unsafe { IsWindowEnabled(hwnd) }.as_bool(),
    }
}

/// A Mako app is about to close its window `raw` and asks for its picture over it first: what was
/// drawn ahead when there is one, as the app may have emptied its window since.
#[allow(clippy::too_many_arguments)]
fn cover_closing_mako_window(
    raw: isize,
    settings: WindowAnimationSettings,
    targets: &DockIconTargets,
    winrt_device: &IDirect3DDevice,
    wake: &Arc<WakeEvent>,
    registry: &mut KnownWindowRegistry,
    cache: &mut SnapshotCache,
    cached_hwnds: &Arc<RwLock<HashSet<isize>>>,
    in_flight: &mut Vec<InFlightCapture>,
    live: Option<&LiveWindowCapture>,
    renderer: &mut OverlayRenderer,
) -> bool {
    // Closed by its marble, a key or the Dock: its picture is over it already.
    if renderer.has_active_for(raw) {
        return true;
    }
    if !can_close_under_picture(raw, registry) {
        return false;
    }
    let hwnd = HWND(raw as *mut c_void);
    if renderer.armed() == Some(raw)
        && let Some(bounds) = extended_frame_bounds(hwnd)
        && !renderer.armed_window_went(Instant::now())
        && renderer.armed() == Some(raw)
    {
        let hold = close_hold(hwnd, bounds, Instant::now() + CAPTION_CLOSE_HOLD);
        let shown = renderer.reveal_close(Some(hold), PROVISIONAL_CLOSE_WINDOW);
        // SAFETY: Waits for the frame with the picture in it, as `present_frame_zero_and_flush`.
        let _ = unsafe { DwmFlush() };
        return shown;
    }
    caption_hold(
        raw,
        Some(caption::CaptionButton::Close),
        KEY_CAPTURE_WAIT,
        settings,
        targets,
        winrt_device,
        wake,
        registry,
        cache,
        cached_hwnds,
        in_flight,
        live,
        renderer,
    )
}

/// Puts the first frame of the minimize (genie) or close animation over `raw`, held at
/// progress 0 until the window minimizes or goes away (see `renderer::Hold`).
#[allow(clippy::too_many_arguments)]
fn start_caption_hold(
    raw: isize,
    watch: HoldWatch,
    hold_for: Duration,
    minimize: bool,
    close: bool,
    targets: &DockIconTargets,
    registry: &mut KnownWindowRegistry,
    cache: &mut SnapshotCache,
    renderer: &mut OverlayRenderer,
) -> bool {
    let hwnd = HWND(raw as *mut c_void);
    let _ = registry.refresh_if_eligible(hwnd);
    if renderer.has_active_for(raw) {
        return false;
    }
    let Some(snap) = cache.get(raw) else {
        capture_log(&format!("genie: caption hold hwnd={raw:#x} skipped: no snapshot"));
        return false;
    };
    let Some(src) = extended_frame_bounds(hwnd).filter(|r| !r.is_empty()) else {
        return false;
    };
    if src != snap.extended_bounds
        || snap.captured_at.elapsed() > CAPTION_SNAPSHOT_FRESH + KEY_CAPTURE_WAIT
    {
        capture_log(&format!("genie: caption hold hwnd={raw:#x} skipped: stale snapshot"));
        return false;
    }
    // The genie needs the app's Dock icon; without one only a close can be animated.
    let app_id = registry.get(raw).map(|m| m.app_id.clone());
    let genie = if minimize && watch != HoldWatch::Close {
        targets
            .minimize_target(WindowId(raw as u64), app_id.as_deref())
            .map(|icon| compute_genie_surface_and_target(src, icon))
    } else {
        None
    };
    let (kind, watch, overlay_bounds, dst) = match genie {
        Some((overlay, dst)) => (AnimKind::GenieMinimize, watch, overlay, dst),
        None if close && watch != HoldWatch::Minimize => (
            AnimKind::ScaleClose,
            HoldWatch::Close,
            monitor_bounds_for_rect(src),
            src,
        ),
        None => return false,
    };
    let now = Instant::now();
    let presented = renderer.present_frame_zero_and_flush(ActiveAnimation {
        hwnd: raw,
        kind,
        started: false,
        started_at: now,
        duration: kind.duration(),
        monitor_bounds: overlay_bounds,
        src_rect: src,
        dst_rect: dst,
        primary_tex: snap.texture,
        secondary_tex: None,
        secondary_attached_at: None,
        backdrop_tex: None,
        backdrop_rect: ScreenRect::default(),
        glass_patch: None,
        activation: None,
        on_restore: None,
        restore_fired: false,
        restore_signal: None,
        restore_confirmed_at: None,
        restore_confirmed_frames: 0,
        restore_ended_at: None,
        provisional_close_until: None,
        glide: None,
        needs_close_cleanup: kind == AnimKind::ScaleClose,
        hold: Some(Hold { watch, ..close_hold(hwnd, src, now + hold_for) }),
    });
    capture_log(&format!(
        "genie: caption hold hwnd={raw:#x} watch={watch:?} frame zero {}",
        if presented.is_some() { "presented" } else { "NOT presented" }
    ));
    presented.is_some()
}

#[allow(clippy::too_many_arguments)]
fn handle_dock_restore(
    raw: isize,
    icon_rect: ScreenRect,
    activation: Option<ActivationToken>,
    restore_signal: Arc<AtomicU8>,
    on_restore: Box<dyn FnOnce() + Send>,
    registry: &mut KnownWindowRegistry,
    cache: &mut SnapshotCache,
    renderer: &mut OverlayRenderer,
    pending_restore: &mut Option<launch::PendingRestore>,
    force_immediate_frame: &mut bool,
) -> Option<Instant> {
    let snap = cache.get(raw).filter(|snap| !snap.extended_bounds.is_empty());
    // SAFETY: Read-only state query.
    let still_minimized = unsafe { IsIconic(HWND(raw as *mut c_void)) }.as_bool();
    let plan = launch::plan_restore(snap.is_some(), still_minimized, renderer.has_active());
    let snap = match (plan, snap) {
        (launch::RestorePlan::Genie, Some(snap)) => snap,
        (launch::RestorePlan::Cover, _) => {
            return restore_under_cover(raw, icon_rect, restore_signal, on_restore, renderer, pending_restore);
        }
        (plan, _) => {
            let why = match plan {
                launch::RestorePlan::Plain(why) => why,
                _ => "no picture of it",
            };
            capture_log(&format!("genie: restore hwnd={raw:#x} plain: {why}"));
            on_restore();
            return None;
        }
    };
    capture_log(&format!(
        "genie: restore hwnd={raw:#x} window={:?} icon={icon_rect:?} still_minimized={still_minimized}",
        snap.extended_bounds
    ));
    cache.mark_minimized(raw, false);
    registry.mark_minimized(raw, false);
    let (overlay_bounds, dst) = compute_genie_surface_and_target(snap.extended_bounds, icon_rect);
    renderer.push_animation(ActiveAnimation {
        hwnd: raw,
        kind: AnimKind::GenieRestore,
        started: false,
        started_at: Instant::now(),
        duration: AnimKind::GenieRestore.duration(),
        monitor_bounds: overlay_bounds,
        src_rect: snap.extended_bounds,
        dst_rect: dst,
        primary_tex: snap.texture,
        secondary_tex: None,
        secondary_attached_at: None,
        backdrop_tex: None,
        backdrop_rect: ScreenRect::default(),
        glass_patch: None,
        activation,
        on_restore: Some(on_restore),
        restore_fired: false,
        restore_signal: Some(restore_signal),
        restore_confirmed_at: None,
        restore_confirmed_frames: 0,
        restore_ended_at: None,
        provisional_close_until: None,
        glide: None,
        needs_close_cleanup: false,
        hold: None,
    });
    *force_immediate_frame = true;
    None
}

/// A minimized window with no picture of it: a copy of the screen covers where it will be, and it
/// is restored and activated under the copy (`on_restore`). The worker pours it out of its icon
/// once it is back (`pour_out_restored`). Returns when the cover reached the screen; otherwise the
/// window is simply restored.
fn restore_under_cover(
    raw: isize,
    icon_rect: ScreenRect,
    restore_signal: Arc<AtomicU8>,
    on_restore: Box<dyn FnOnce() + Send>,
    renderer: &mut OverlayRenderer,
    pending_restore: &mut Option<launch::PendingRestore>,
) -> Option<Instant> {
    let why = match launch::put_cover(raw, renderer) {
        Ok(true) => None,
        Ok(false) => {
            if renderer.take_launch_cover(raw).is_some() {
                renderer.hide_if_idle();
            }
            Some("the cover did not reach the screen")
        }
        Err(why) => Some(why),
    };
    if let Some(why) = why {
        capture_log(&format!("genie: restore hwnd={raw:#x} plain: no picture of it, and {why}"));
        on_restore();
        return None;
    }
    let now = Instant::now();
    *pending_restore = Some(launch::PendingRestore::new(raw, icon_rect, restore_signal, now));
    on_restore();
    capture_log(&format!(
        "genie: restore hwnd={raw:#x} has no picture: covered, restoring it under the cover"
    ));
    Some(now)
}

/// The window restored under the cover (`restore_under_cover`) is back: capture its first frame
/// and pour it out of its icon over the cover, or let it be. Returns whether it animates.
#[allow(clippy::too_many_arguments)]
fn pour_out_restored(
    pending: &launch::PendingRestore,
    winrt_device: &IDirect3DDevice,
    wake: &Arc<WakeEvent>,
    registry: &mut KnownWindowRegistry,
    in_flight: &mut Vec<InFlightCapture>,
    cache: &mut SnapshotCache,
    cached_hwnds: &Arc<RwLock<HashSet<isize>>>,
    coverage_probe: &mut CoverageProbe,
    renderer: &mut OverlayRenderer,
) -> bool {
    let raw = pending.hwnd;
    let hwnd = HWND(raw as *mut c_void);
    let back_at = Instant::now();
    let cover = renderer.take_launch_cover(raw);
    let window = extended_frame_bounds(hwnd);
    let plan = match window {
        Some(window)
            if !is_fullscreen_or_game(hwnd, window, monitor_bounds_for_hwnd(hwnd)) =>
        {
            launch::plan_show(cover.as_ref().map(|c| c.rect), window)
        }
        _ => launch::ShowPlan::Plain("fullscreen or no frame bounds"),
    };
    let (launch::ShowPlan::Animate, Some(window), Some(cover)) = (&plan, window, cover) else {
        if let launch::ShowPlan::Plain(reason) = plan {
            capture_log(&format!("genie: restore hwnd={raw:#x} under the cover, shown plain: {reason}"));
        }
        renderer.hide_if_idle();
        return false;
    };
    schedule_cache_refresh(raw, winrt_device, wake, registry, in_flight);
    let first = capture_shown_window(
        raw,
        launch::WINDOW_CAPTURE_WAIT,
        wake,
        in_flight,
        cache,
        cached_hwnds,
        coverage_probe,
        renderer,
    );
    let frame = first
        .texture
        .filter(|_| extended_frame_bounds(hwnd) == Some(window));
    let animated = frame.is_some_and(|tex| {
        launch::pour_out(
            raw,
            window,
            tex,
            pending.icon_rect,
            cover,
            Arc::clone(&pending.restore_signal),
            renderer,
        )
    });
    capture_log(&format!(
        "genie: restore hwnd={raw:#x} back {} ms after the click, {} (first frame after {} ms, {} empty before it, {:.0}% drawn)",
        pending.armed_at.elapsed().as_millis(),
        if animated { "pouring out of its icon" } else { "shown plain: no drawn frame in time" },
        back_at.elapsed().as_millis(),
        first.empty_frames,
        first.coverage * 100.0,
    ));
    if !animated {
        renderer.hide_if_idle();
    }
    animated
}

/// Whether a window told to close from outside it (a marble, the Dock) may have its picture put
/// over it first: it is on screen with nothing over it, which the picture would hide.
fn can_close_under_picture(raw: isize, registry: &mut KnownWindowRegistry) -> bool {
    let hwnd = HWND(raw as *mut c_void);
    // SAFETY: Read-only window state queries.
    let shown = unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() };
    shown
        && registry.refresh_if_eligible(hwnd).is_some()
        && extended_frame_bounds(hwnd).is_some_and(|rect| {
            !is_fullscreen_or_game(hwnd, rect, monitor_bounds_for_hwnd(hwnd))
                && !covered_by_app_window(hwnd, rect, registry)
        })
}

#[allow(clippy::too_many_arguments)]
fn handle_dock_close(
    raw: isize,
    on_close: Box<dyn FnOnce() + Send>,
    winrt_device: &IDirect3DDevice,
    wake: &Arc<WakeEvent>,
    registry: &mut KnownWindowRegistry,
    cache: &mut SnapshotCache,
    renderer: &mut OverlayRenderer,
    in_flight: &mut Vec<InFlightCapture>,
) {
    let hwnd = HWND(raw as *mut c_void);
    let Some(ext_rc) = extended_frame_bounds(hwnd) else {
        on_close();
        return;
    };
    renderer.prewarm_surface(monitor_bounds_for_hwnd(hwnd));
    let _ = registry.refresh_if_eligible(hwnd);
    if let Some(snap) = cache.peek(raw)
        && snap.captured_at.elapsed() <= Duration::from_millis(600)
        && snap.extended_bounds == ext_rc
    {
        on_close();
        return;
    }
    let win_rc = raw_window_rect(hwnd).unwrap_or(ext_rc);
    if let Ok(session) = PendingWgcSession::start_for_window(winrt_device, hwnd, wake) {
        in_flight.push(InFlightCapture {
            win_session: Some(session),
            starting: None,
            purpose: CapturePurpose::DockClose {
                hwnd: raw,
                win_rc,
                ext_rc,
                on_close: Some(on_close),
            },
        });
    } else {
        on_close();
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_hook_event(
    ev: HookEvent,
    settings: WindowAnimationSettings,
    targets: &DockIconTargets,
    winrt_device: &IDirect3DDevice,
    wake: &Arc<WakeEvent>,
    hooks: &mut AnimWinEventHooks,
    registry: &mut KnownWindowRegistry,
    live: Option<&LiveWindowCapture>,
    cache: &mut SnapshotCache,
    cached_hwnds: &Arc<RwLock<HashSet<isize>>>,
    backdrop_cap: &mut Option<BackdropCapturer>,
    renderer: &mut OverlayRenderer,
    in_flight: &mut Vec<InFlightCapture>,
    deferred_fg_capture: &mut Option<(isize, Instant)>,
    recently_dock_minimized: &mut HashMap<isize, Instant>,
    recently_restored: &mut HashMap<isize, Instant>,
    active_fg_hwnd: &mut isize,
    batch_hides: &mut Vec<isize>,
    force_immediate_frame: &mut bool,
    tile_pictures: &mut TilePictures,
) {
    if crate::trial::aside(crate::trial::Part::Animations) {
        return;
    }
    match ev {
        // Handled (or dropped) with the Dock launch it belongs to, before this runs.
        HookEvent::Foreground(raw) => {
            let hwnd = HWND(raw as *mut c_void);
            if registry.refresh_if_eligible(hwnd).is_some() {
                hooks.track_foreground(hwnd);
                let before = std::mem::replace(active_fg_hwnd, raw);
                if before != raw
                    && let Some(ext_rc) = extended_frame_bounds(hwnd)
                    && was_behind(HWND(before as *mut c_void), ext_rc)
                    && let Some(snap) = cache.peek(raw).filter(|snap| snap.extended_bounds == ext_rc)
                {
                    renderer.show_still_to_glass(&snap.texture, ext_rc);
                }
                renderer.prewarm_surface(monitor_bounds_for_hwnd(hwnd));
                *deferred_fg_capture = Some((raw, Instant::now() + FOREGROUND_SETTLE_DELAY));
            } else {
                hooks.clear_foreground();
            }
        }
        HookEvent::CaptureStart(raw) => {
            // NB2: O(1) geometric titlebar filter + 300 ms cooldown — body clicks cost ~0 ns.
            let hwnd = HWND(raw as *mut c_void);
            if !registry.should_prewarm_on_capture_start(hwnd) {
                return;
            }
            let Some(ext_rc) = extended_frame_bounds(hwnd) else {
                return;
            };
            let monitor = monitor_bounds_for_hwnd(hwnd);
            if is_fullscreen_or_game(hwnd, ext_rc, monitor) {
                return;
            }
            renderer.prewarm_surface(monitor);
            let needs_win = live_look(live) != Some(raw)
                && cache
                    .peek(raw)
                    .is_none_or(|s| s.captured_at.elapsed() > Duration::from_millis(350));
            if needs_win {
                schedule_cache_refresh(raw, winrt_device, wake, registry, in_flight);
            }
            // Pre-warm excluded-window backdrop for 0 ms zero-flash Maximize/Unmaximize.
            prewarm_maximize_backdrop(
                raw,
                monitor,
                settings,
                backdrop_cap,
                winrt_device,
                wake,
                renderer,
                in_flight,
            );
        }
        HookEvent::MoveSizeStart(raw) => {
            let hwnd = HWND(raw as *mut c_void);
            let Some(ext_rc) = extended_frame_bounds(hwnd) else {
                return;
            };
            let monitor = monitor_bounds_for_hwnd(hwnd);
            if is_fullscreen_or_game(hwnd, ext_rc, monitor) {
                return;
            }
            renderer.prewarm_surface(monitor);
            prewarm_maximize_backdrop(
                raw,
                monitor,
                settings,
                backdrop_cap,
                winrt_device,
                wake,
                renderer,
                in_flight,
            );
        }
        HookEvent::MoveSizeEnd(raw) => {
            let hwnd = HWND(raw as *mut c_void);
            if let Some(meta) = registry.refresh_if_eligible(hwnd).cloned() {
                cache.update_bounds_if_same_size(raw, meta.extended_bounds);
                if let Some(cap) = live.filter(|c| c.hwnd == raw)
                    && let Some((win_rc, ext_rc)) = rects_on_screen(hwnd)
                {
                    cap.moved(win_rc, ext_rc);
                }
                if live_look(live) != Some(raw) {
                    schedule_cache_refresh(raw, winrt_device, wake, registry, in_flight);
                }
            }
        }
        HookEvent::MinimizeStart(raw) => {
            registry.mark_minimized(raw, true);
            cache.mark_minimized(raw, true);
            // Its tile waits unseen for its picture, read once its genie starts (now, with no
            // genie to wait for: turned off, or a window put away for another app).
            tile_pictures.expect(raw, cache, targets);
            if !settings.genie_active() || crate::window_rules::leaves_quietly(raw) {
                tile_pictures.ask(raw, cache, renderer, targets);
                return;
            }
            // Deduplicate against Dock-initiated Genie Minimize (in-flight, active, or just fired).
            // B6: Only suppress if a `GenieMinimize` is already active for `raw`, NOT if a
            // `ScaleMaximize`/`ScaleUnmaximize` was still finishing.
            let already_dock_min = renderer.has_active_kind_for(raw, AnimKind::GenieMinimize)
                || recently_dock_minimized
                    .get(&raw)
                    .is_some_and(|at| at.elapsed() < DOCK_MINIMIZE_DEDUP_TTL)
                || in_flight.iter().any(|c| {
                    matches!(c.purpose, CapturePurpose::DockMinimize { hwnd, .. } if hwnd == raw)
                });
            if already_dock_min {
                return;
            }
            let Some(snap) = cache.get(raw) else {
                return;
            };
            let src = registry
                .get(raw)
                .map(|m| m.extended_bounds)
                .filter(|r| !r.is_empty())
                .unwrap_or(snap.extended_bounds);
            if src.is_empty() {
                return;
            }
            let app_id = registry.get(raw).map(|m| m.app_id.as_str());
            let Some(raw_dst) = targets.minimize_target(WindowId(raw as u64), app_id) else {
                return;
            };
            let (overlay_bounds, dst) = compute_genie_surface_and_target(src, raw_dst);
            renderer.push_animation(ActiveAnimation {
                hwnd: raw,
                kind: AnimKind::GenieMinimize,
                started: false,
                started_at: Instant::now(),
                duration: AnimKind::GenieMinimize.duration(),
                monitor_bounds: overlay_bounds,
                src_rect: src,
                dst_rect: dst,
                primary_tex: snap.texture,
                secondary_tex: None,
                secondary_attached_at: None,
                backdrop_tex: None,
                backdrop_rect: ScreenRect::default(),
                glass_patch: None,
                activation: None,
                on_restore: None,
                restore_fired: false,
                restore_signal: None,
                restore_confirmed_at: None,
                restore_confirmed_frames: 0,
                restore_ended_at: None,
                provisional_close_until: None,
                glide: None,
                needs_close_cleanup: false,
                hold: None,
            });
            *force_immediate_frame = true;
        }
        HookEvent::MinimizeEnd(raw) => {
            crate::window_rules::came_back(raw);
            recently_dock_minimized.remove(&raw);
            recently_restored.insert(raw, Instant::now());
            registry.mark_minimized(raw, false);
            cache.mark_minimized(raw, false);
            let hwnd = HWND(raw as *mut c_void);
            if registry.refresh_if_eligible(hwnd).is_some() {
                *deferred_fg_capture = Some((raw, Instant::now() + FOREGROUND_SETTLE_DELAY));
            }
        }
        HookEvent::Show(raw) => {
            // B8: Cancel any provisional hide-close immediately if the window reappears.
            let _ = renderer.cancel_provisional_close(raw);
            let hwnd = HWND(raw as *mut c_void);
            let was_known = registry.contains(raw);
            let Some(meta) = registry.refresh_if_eligible(hwnd).cloned() else {
                return;
            };
            if was_known || meta.is_minimized {
                return;
            }
            let monitor = monitor_bounds_for_hwnd(hwnd);
            if is_fullscreen_or_game(hwnd, meta.extended_bounds, monitor) {
                return;
            }
            schedule_cache_refresh(raw, winrt_device, wake, registry, in_flight);
            // Windows reports a new window only once it is on screen, so an open animation from
            // here shows the window, hides it, then grows it in. Off until it can be done without
            // that flash (only from inside the app, which Mako does not do to other apps).
            if ANIMATE_FOREIGN_OPEN
                && settings.top_scale_active()
                && let Some(bc) = backdrop_cap.as_mut()
            {
                let excluded = [hwnd, renderer.overlay_hwnd()];
                if let Some(session) = bc.start_capture(winrt_device, monitor, &excluded, wake) {
                    renderer.prewarm_surface(monitor);
                    let now = Instant::now();
                    in_flight.push(InFlightCapture {
                        win_session: Some(session),
                        starting: None,
                        purpose: CapturePurpose::OpenAwaitBackdrop {
                            hwnd: raw,
                            ext_rc: meta.extended_bounds,
                            monitor_bounds: monitor,
                            shown_at: now,
                            deadline: now + OPEN_BACKDROP_TIMEOUT,
                        },
                    });
                }
            }
        }
        HookEvent::Cloaked(raw) => {
            let _ = renderer.cancel_provisional_close(raw);
            registry.mark_cloaked(raw);
        }
        HookEvent::Uncloaked(raw) => {
            let _ = renderer.cancel_provisional_close(raw);
            let hwnd = HWND(raw as *mut c_void);
            let _ = registry.refresh_if_eligible(hwnd);
        }
        HookEvent::Hide(raw) => {
            batch_hides.push(raw);
        }
        HookEvent::Destroy(raw) => {
            recently_dock_minimized.remove(&raw);
            // B5: If provisional `ScaleClose` already started at 0 ms on `Hide`, promote it to
            // permanent and immediately clean up registry/cache without restarting the animation.
            if renderer.promote_provisional_close(raw) {
                let _ = registry.take_for_destroy(raw);
                let _ = cache.remove(raw);
                sync_cached_hwnd_set(cached_hwnds, cache);
                return;
            }
            let Some(meta) = registry.take_for_destroy(raw) else {
                let _ = cache.remove(raw);
                sync_cached_hwnd_set(cached_hwnds, cache);
                return;
            };
            let Some(snap) = cache.remove(raw) else {
                return;
            };
            sync_cached_hwnd_set(cached_hwnds, cache);
            if !settings.top_scale_active() || meta.covered {
                return;
            }
            let bounds = if !meta.extended_bounds.is_empty() {
                meta.extended_bounds
            } else {
                snap.extended_bounds
            };
            if bounds.is_empty() {
                return;
            }
            let monitor = monitor_bounds_for_rect(bounds);
            renderer.push_animation(ActiveAnimation {
                hwnd: raw,
                kind: AnimKind::ScaleClose,
                started: false,
                started_at: Instant::now(),
                duration: AnimKind::ScaleClose.duration(),
                monitor_bounds: monitor,
                src_rect: bounds,
                dst_rect: bounds,
                primary_tex: snap.texture,
                secondary_tex: None,
                secondary_attached_at: None,
                backdrop_tex: None,
                backdrop_rect: ScreenRect::default(),
                glass_patch: None,
                activation: None,
                on_restore: None,
                restore_fired: false,
                restore_signal: None,
                restore_confirmed_at: None,
                restore_confirmed_frames: 0,
                restore_ended_at: None,
                provisional_close_until: None,
                glide: None,
                needs_close_cleanup: false,
                hold: None,
            });
            *force_immediate_frame = true;
        }
        HookEvent::MaximizeChanged {
            hwnd: raw,
            maximized,
            prev_bounds,
            dragging,
        } => {
            if !settings.top_scale_active() {
                return;
            }
            // Allow rapid maximize <-> unmaximize reversal to replace the opposite animation
            // while still suppressing spurious maximize flips during GenieRestore.
            let opposite = if maximized {
                AnimKind::ScaleUnmaximize
            } else {
                AnimKind::ScaleMaximize
            };
            let _ = renderer.cancel_kind_for(raw, opposite);
            // Suppress spurious maximize transition right after restoring a maximized window from Genie.
            if renderer.has_active_for(raw)
                || recently_restored
                    .get(&raw)
                    .is_some_and(|at| at.elapsed() < RESTORE_MAXIMIZE_SUPPRESS_TTL)
            {
                return;
            }
            let hwnd = HWND(raw as *mut c_void);
            // SAFETY: Verify HWND is still alive and not minimized.
            if !unsafe { IsWindow(Some(hwnd)) }.as_bool() || unsafe { IsIconic(hwnd) }.as_bool() {
                return;
            }
            let Some(new_rc) = extended_frame_bounds(hwnd) else {
                return;
            };
            let monitor = monitor_bounds_for_hwnd(hwnd);
            if is_fullscreen_or_game(hwnd, new_rc, monitor) {
                return;
            }
            let Some(old_snap) = cache.get(raw) else {
                capture_log(&format!(
                    "genie: hwnd={raw:#x} maximized={maximized} not animated: no picture of it yet"
                ));
                schedule_cache_refresh(raw, winrt_device, wake, registry, in_flight);
                return;
            };
            if let Some(cap) = live.filter(|c| c.hwnd == raw) {
                cap.discard_look_of_other_size(new_rc);
            }
            let old_rc = resolve_maximize_src_rect(old_snap.extended_bounds, prev_bounds, new_rc);
            if let Some(meta) = registry.get_mut(raw) {
                meta.extended_bounds = new_rc;
                meta.is_maximized = maximized;
            }
            if old_rc == new_rc || old_rc.is_empty() {
                capture_log(&format!(
                    "genie: hwnd={raw:#x} maximized={maximized} not animated: {old_rc:?} to {new_rc:?}"
                ));
                return;
            }

            let now = Instant::now();
            if !maximized {
                // UNMAXIMIZE: Start on Frame 0 (0 ms delay) and mask the real window underneath
                // with the excluded-window backdrop so translucent windows (Liquid Glass) and fast
                // drag tear-offs never show a duplicate window while `dst_rect` follows the pointer.
                let prewarmed = backdrop_cap
                    .as_mut()
                    .and_then(|bc| bc.take_recent_backdrop(monitor, Some(raw), PREWARM_BACKDROP_MAX_AGE));
                let had_backdrop = prewarmed.is_some();
                renderer.push_animation(ActiveAnimation {
                    hwnd: raw,
                    kind: AnimKind::ScaleUnmaximize,
                    started: false,
                    started_at: now,
                    duration: unmaximize_duration(dragging),
                    monitor_bounds: monitor,
                    src_rect: old_rc,
                    dst_rect: new_rc,
                    primary_tex: old_snap.texture,
                    secondary_tex: None,
                    secondary_attached_at: None,
                    backdrop_tex: prewarmed,
                    backdrop_rect: crate::dock_capture::intersection(new_rc, monitor),
                    glass_patch: None,
                    activation: None,
                    on_restore: None,
                    restore_fired: false,
                    restore_signal: None,
                    restore_confirmed_at: None,
                    restore_confirmed_frames: 0,
                    restore_ended_at: None,
                    provisional_close_until: None,
                    glide: None,
                    needs_close_cleanup: false,
                    hold: None,
                });
                *force_immediate_frame = true;
                schedule_live_secondary_capture(raw, new_rc, NEW_SIZE_SETTLE, winrt_device, wake, in_flight);
                if !had_backdrop {
                    prewarm_maximize_backdrop(
                        raw,
                        monitor,
                        settings,
                        backdrop_cap,
                        winrt_device,
                        wake,
                        renderer,
                        in_flight,
                    );
                }
                return;
            }

            // MAXIMIZE: Needs excluded-window backdrop patch.
            let Some(bc) = backdrop_cap.as_mut() else {
                schedule_cache_refresh(raw, winrt_device, wake, registry, in_flight);
                return;
            };
            if let Some(prewarmed) =
                bc.take_recent_backdrop(monitor, Some(raw), PREWARM_BACKDROP_MAX_AGE)
            {
                // Zero-delay Maximize morph using pre-warmed backdrop from titlebar click!
                renderer.push_animation(ActiveAnimation {
                    hwnd: raw,
                    kind: AnimKind::ScaleMaximize,
                    started: false,
                    started_at: now,
                    duration: AnimKind::ScaleMaximize.duration(),
                    monitor_bounds: monitor,
                    src_rect: old_rc,
                    dst_rect: new_rc,
                    primary_tex: old_snap.texture,
                    secondary_tex: None,
                    secondary_attached_at: None,
                    backdrop_tex: Some(prewarmed),
                    backdrop_rect: new_rc,
                    glass_patch: None,
                    activation: None,
                    on_restore: None,
                    restore_fired: false,
                    restore_signal: None,
                    restore_confirmed_at: None,
                    restore_confirmed_frames: 0,
                    restore_ended_at: None,
                    provisional_close_until: None,
                    glide: None,
                    needs_close_cleanup: false,
                    hold: None,
                });
                *force_immediate_frame = true;
                schedule_live_secondary_capture(raw, new_rc, NEW_SIZE_SETTLE, winrt_device, wake, in_flight);
            } else {
                // Taken unawares (a shortcut, another program): what is behind the window takes
                // until long after it was seen maximized to be had, and to go back then to how it
                // was only to grow again is worse than no animation.
                capture_log(&format!("genie: hwnd={raw:#x} maximized unawares: not animated"));
                schedule_cache_refresh(raw, winrt_device, wake, registry, in_flight);
            }
        }
    }
}

/// Starts a single deduplicated excluded-window backdrop capture for `raw` on `monitor` so
/// imminent Maximize/Unmaximize transitions (button click, drag tear-off, or Snap) start at 0 ms.
#[allow(clippy::too_many_arguments)]
fn prewarm_maximize_backdrop(
    raw: isize,
    monitor: ScreenRect,
    settings: WindowAnimationSettings,
    backdrop_cap: &mut Option<BackdropCapturer>,
    winrt_device: &IDirect3DDevice,
    wake: &Arc<WakeEvent>,
    renderer: &OverlayRenderer,
    in_flight: &mut Vec<InFlightCapture>,
) {
    if !settings.top_scale_active() {
        return;
    }
    let already_in_flight = in_flight.iter().any(|cap| {
        matches!(
            cap.purpose,
            CapturePurpose::BackdropOnly {
                monitor_bounds,
                excluded_hwnd: Some(hwnd),
                ..
            } if monitor_bounds == monitor && hwnd == raw
        )
    });
    if already_in_flight {
        return;
    }
    let Some(bc) = backdrop_cap.as_mut() else {
        return;
    };
    if bc
        .take_recent_backdrop(monitor, Some(raw), Duration::from_millis(350))
        .is_some()
    {
        return;
    }
    let excluded = [HWND(raw as *mut c_void), renderer.overlay_hwnd()];
    if let Some(session) = bc.start_capture(winrt_device, monitor, &excluded, wake) {
        in_flight.push(InFlightCapture {
            win_session: Some(session),
            starting: None,
            purpose: CapturePurpose::BackdropOnly {
                monitor_bounds: monitor,
                excluded_hwnd: Some(raw),
                deadline: Instant::now() + BACKDROP_SETTLE + Duration::from_millis(100),
            },
        });
    }
}

/// Active pointer tear-off (`dragging == true`) settles faster so the shrinking window catches
/// up tightly to the cursor without feeling floaty under the user's hand.
const fn unmaximize_duration(dragging: bool) -> Duration {
    if dragging {
        DRAG_UNMAXIMIZE_DURATION
    } else {
        AnimKind::ScaleUnmaximize.duration()
    }
}

/// Picks the starting rect for a maximize/unmaximize morph: prefers the last live bounds observed
/// right before `WS_MAXIMIZE` flipped (so dragging a window before snapping animates from the drop
/// spot instead of the pre-drag snapshot position), falling back to the cached snapshot bounds.
fn resolve_maximize_src_rect(
    cached_bounds: ScreenRect,
    prev_bounds: Option<ScreenRect>,
    new_rc: ScreenRect,
) -> ScreenRect {
    match prev_bounds {
        Some(pb) if !pb.is_empty() && pb != new_rc => pb,
        _ => cached_bounds,
    }
}

fn schedule_live_secondary_capture(
    raw: isize,
    ext_rc: ScreenRect,
    settle: Duration,
    winrt_device: &IDirect3DDevice,
    wake: &Arc<WakeEvent>,
    in_flight: &mut Vec<InFlightCapture>,
) {
    let hwnd = HWND(raw as *mut c_void);
    let win_rc = raw_window_rect(hwnd).unwrap_or(ext_rc);
    in_flight.push(InFlightCapture {
        win_session: None,
        starting: Some(PendingWgcSession::start_apart(winrt_device, hwnd, wake)),
        purpose: CapturePurpose::LiveSecondary {
            hwnd: raw,
            win_rc,
            ext_rc,
            settle,
            deadline: Instant::now() + settle.max(Duration::from_millis(100)) + Duration::from_millis(60),
        },
    });
}

/// Whether `ev` needs the window `raw` as it was just before: it left the screen (minimized,
/// hidden or destroyed) and its live capture gets no more frames, or it is of another size now.
fn needs_last_look(ev: &HookEvent, raw: isize) -> bool {
    matches!(
        *ev,
        HookEvent::MinimizeStart(h)
            | HookEvent::Hide(h)
            | HookEvent::Cloaked(h)
            | HookEvent::Destroy(h)
            | HookEvent::MaximizeChanged { hwnd: h, .. }
            if h == raw
    )
}

/// The window the live capture holds a frame of: it needs no other capture.
fn live_look(live: Option<&LiveWindowCapture>) -> Option<isize> {
    live.filter(|cap| cap.has_look()).map(|cap| cap.hwnd)
}

/// The window whose snapshot `cmd` is about to read, if any.
fn reads_snapshot_of(cmd: &WorkerCmd) -> Option<isize> {
    match cmd {
        WorkerCmd::DockMinimize { hwnd, .. } | WorkerCmd::DockPreCaptureClose { hwnd, .. } => {
            Some(*hwnd)
        }
        _ => None,
    }
}

/// Points the live capture at the foreground window (or stops it when there is none worth
/// watching), and follows the window when it is moved or resized.
#[allow(clippy::too_many_arguments)]
fn tend_live_capture(
    live: &mut Option<LiveWindowCapture>,
    active_fg_hwnd: isize,
    settings: WindowAnimationSettings,
    winrt_device: &IDirect3DDevice,
    wake: &Arc<WakeEvent>,
    registry: &mut KnownWindowRegistry,
    cache: &mut SnapshotCache,
    cached_hwnds: &Arc<RwLock<HashSet<isize>>>,
    renderer: &OverlayRenderer,
) {
    // Closing and opening capture sessions stalls this thread for tens of milliseconds: an
    // animation on screen would drop frames (an activation always moves the foreground).
    if renderer.has_active() {
        return;
    }
    let wanted = (settings.genie_active() || settings.top_scale_active())
        && active_fg_hwnd != 0
        && !crate::trial::aside(crate::trial::Part::Pictures);
    let fg = HWND(active_fg_hwnd as *mut c_void);
    // SAFETY: Read-only window state queries.
    let on_screen = wanted
        && unsafe { IsWindow(Some(fg)) }.as_bool()
        && !unsafe { IsIconic(fg) }.as_bool()
        && !is_window_cloaked(fg);
    if let Some(cap) = live.take_if(|cap| !on_screen || cap.hwnd != active_fg_hwnd)
        // Not a window already closed: what it looked like was used, and nothing else will.
        && registry.contains(cap.hwnd)
        && cap.is_unsaved()
        && wanted
    {
        save_live_look(&cap, cache, cached_hwnds, renderer);
    }
    if !on_screen {
        return;
    }
    if live.is_none() {
        let Some(meta) = registry.refresh_if_eligible(fg).cloned() else {
            return;
        };
        if meta.is_minimized || is_fullscreen_or_game(fg, meta.extended_bounds, monitor_bounds_for_hwnd(fg)) {
            return;
        }
        match LiveWindowCapture::start(winrt_device, fg, wake, None) {
            Ok(cap) => *live = Some(cap),
            Err(_) => return,
        }
    }
    let Some(cap) = live.as_ref() else {
        return;
    };
    if let Some((win_rc, ext_rc)) = rects_on_screen(fg) {
        cap.moved(win_rc, ext_rc);
    }
    if cap.due().is_none_or(|due| Instant::now() < due) {
        return;
    }
    let resized = cap.look_again();
    // A window that went fullscreen (a game, a video) is not worth capturing.
    if extended_frame_bounds(fg)
        .is_some_and(|ext_rc| is_fullscreen_or_game(fg, ext_rc, monitor_bounds_for_hwnd(fg)))
    {
        *live = None;
        return;
    }
    if resized.is_some() {
        // Its maximize may be told of only after this.
        if cap.is_unsaved() {
            save_live_look(cap, cache, cached_hwnds, renderer);
        }
        *live = LiveWindowCapture::start(winrt_device, fg, wake, resized).ok();
    }
}

/// Copies what the live capture last saw of its window into the snapshot cache, unless that is
/// there already.
fn save_live_look(
    cap: &LiveWindowCapture,
    cache: &mut SnapshotCache,
    cached_hwnds: &Arc<RwLock<HashSet<isize>>>,
    renderer: &OverlayRenderer,
) {
    let dcomp = renderer.dcomp();
    if cap.save_look(dcomp.device(), dcomp.immediate_context(), cache) {
        sync_cached_hwnd_set(cached_hwnds, cache);
    }
}

fn schedule_cache_refresh(
    raw: isize,
    winrt_device: &IDirect3DDevice,
    wake: &Arc<WakeEvent>,
    registry: &mut KnownWindowRegistry,
    in_flight: &mut Vec<InFlightCapture>,
) {
    if crate::trial::aside(crate::trial::Part::Pictures) {
        return;
    }
    if in_flight
        .iter()
        .any(|c| matches!(c.purpose, CapturePurpose::CacheRefresh { hwnd, .. } if hwnd == raw))
    {
        return;
    }
    let hwnd = HWND(raw as *mut c_void);
    let Some(meta) = registry.refresh_if_eligible(hwnd).cloned() else {
        return;
    };
    if meta.is_minimized {
        return;
    }
    let monitor = monitor_bounds_for_hwnd(hwnd);
    if is_fullscreen_or_game(hwnd, meta.extended_bounds, monitor) {
        return;
    }
    let win_rc = raw_window_rect(hwnd).unwrap_or(meta.extended_bounds);
    if let Ok(session) = PendingWgcSession::start_for_window(winrt_device, hwnd, wake) {
        in_flight.push(InFlightCapture {
            win_session: Some(session),
            starting: None,
            purpose: CapturePurpose::CacheRefresh {
                hwnd: raw,
                win_rc,
                ext_rc: meta.extended_bounds,
            },
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn poll_in_flight_captures(
    now: Instant,
    frame_period: Duration,
    winrt_device: &IDirect3DDevice,
    wake: &Arc<WakeEvent>,
    live: Option<&LiveWindowCapture>,
    in_flight: &mut Vec<InFlightCapture>,
    backdrop_cap: &mut Option<BackdropCapturer>,
    cache: &mut SnapshotCache,
    cached_hwnds: &Arc<RwLock<HashSet<isize>>>,
    registry: &mut KnownWindowRegistry,
    recently_dock_minimized: &mut HashMap<isize, Instant>,
    renderer: &mut OverlayRenderer,
    next_frame_at: &mut Option<Instant>,
    force_immediate_frame: &mut bool,
) {
    let device = renderer.dcomp().device().clone();
    let context = renderer.dcomp().immediate_context().clone();
    let mut deferred_open: Vec<(isize, ScreenRect, ScreenRect, GpuTexture, Instant)> = Vec::new();

    let mut idx = 0;
    while idx < in_flight.len() {
        let mut done = false;
        let mut becomes: Option<CapturePurpose> = None;
        let cap = &mut in_flight[idx];
        if let Some(starting) = cap.starting.take() {
            match starting.try_recv() {
                Ok(session) => cap.win_session = session.map(Elsewhere::here),
                Err(TryRecvError::Disconnected) => {}
                Err(TryRecvError::Empty) => {
                    cap.starting = Some(starting);
                    let late = matches!(cap.purpose, CapturePurpose::LiveSecondary { deadline, .. } if now >= deadline);
                    if late {
                        in_flight.swap_remove(idx);
                    } else {
                        idx += 1;
                    }
                    continue;
                }
            }
        }

        match &mut cap.purpose {
            CapturePurpose::BackdropOnly {
                monitor_bounds,
                excluded_hwnd,
                deadline,
            } => {
                if let Some(session) = &cap.win_session
                    && let Some(frame) = session.take_settled_frame(BACKDROP_SETTLE)
                {
                    if let Some(bc) = backdrop_cap.as_mut()
                        && let Some(btex) = bc.finish_capture(
                            &device,
                            &context,
                            &frame,
                            *monitor_bounds,
                            *excluded_hwnd,
                        )
                        && let Some(hwnd) = *excluded_hwnd
                    {
                        renderer.set_backdrop_for(hwnd, AnimKind::ScaleUnmaximize, btex);
                    }
                    done = true;
                } else if now >= *deadline {
                    done = true;
                }
            }
            CapturePurpose::CacheRefresh {
                hwnd,
                win_rc,
                ext_rc,
            } => {
                if let Some(session) = &cap.win_session {
                    if let Some(frame) = session.try_take_frame() {
                        let copied =
                            copy_window_frame_to_gpu(&device, &context, *hwnd, &frame, *win_rc, *ext_rc);
                        let _ = frame.Close();
                        if let Ok(tex) = copied {
                            cache.insert(
                                *hwnd,
                                CachedSnapshot {
                                    texture: tex,
                                    extended_bounds: *ext_rc,
                                    is_minimized: false,
                                    captured_at: now,
                                    last_used_at: now,
                                },
                            );
                            if let Some(live_cap) = live.filter(|c| c.hwnd == *hwnd) {
                                live_cap.discard_look_of_other_size(*ext_rc);
                            }
                            sync_cached_hwnd_set(cached_hwnds, cache);
                        }
                        done = true;
                    } else if now.duration_since(session.started_at) >= Duration::from_millis(180) {
                        done = true;
                    }
                } else {
                    done = true;
                }
            }
            CapturePurpose::ActivateLive { hwnd, win_rc, ext_rc } => {
                // Only the newest frame counts, and only once the window is in front.
                if let Some(session) = &cap.win_session
                    && let Some(frame) = session.take_settled_frame(Duration::MAX)
                {
                    let _ = frame.Close();
                }
                match renderer.activation_confirmed(*hwnd) {
                    None => done = true,
                    Some(false) => {}
                    Some(true) => {
                        let wait = if renderer.is_undrawn(*hwnd) { UNDRAWN_WAIT } else { LIVE_FRAME_WAIT };
                        becomes = Some(CapturePurpose::LiveSecondary {
                            hwnd: *hwnd,
                            win_rc: *win_rc,
                            ext_rc: *ext_rc,
                            settle: Duration::ZERO,
                            deadline: now + wait,
                        });
                    }
                }
            }
            CapturePurpose::LiveSecondary {
                hwnd,
                win_rc,
                ext_rc,
                settle,
                deadline,
            } => {
                if let Some(session) = &cap.win_session {
                    if let Some(frame) = session.take_settled_frame(*settle) {
                        let tex =
                            copy_window_frame_to_gpu(&device, &context, *hwnd, &frame, *win_rc, *ext_rc)
                                .ok();
                        // An app that just came back may show nothing but its background until it
                        // has drawn itself: the picture stays over it, and is not replaced by that.
                        let blank = tex.as_ref().is_some_and(|tex| {
                            renderer
                                .picture_of(*hwnd)
                                .or_else(|| cache.peek(*hwnd).map(|before| &before.texture))
                                .is_some_and(|before| shows_nothing_of(&device, &context, tex, before))
                        });
                        if blank {
                            if renderer.wait_until_drawn(*hwnd) {
                                capture_log(&format!("genie: hwnd={hwnd:#x} has not drawn itself yet"));
                                *deadline = now + UNDRAWN_WAIT;
                            }
                            done = now >= *deadline;
                        } else {
                            done = true;
                        }
                        if let Some(tex) = tex.filter(|_| !blank) {
                            let cached_rc = extended_frame_bounds(HWND(*hwnd as *mut c_void))
                                .filter(|r| (r.width, r.height) == (ext_rc.width, ext_rc.height))
                                .unwrap_or(*ext_rc);
                            renderer.attach_secondary_tex(*hwnd, tex.clone(), now);
                            cache.insert(
                                *hwnd,
                                CachedSnapshot {
                                    texture: tex,
                                    extended_bounds: cached_rc,
                                    is_minimized: false,
                                    captured_at: now,
                                    last_used_at: now,
                                },
                            );
                            if let Some(live_cap) = live.filter(|c| c.hwnd == *hwnd) {
                                live_cap.discard_look_of_other_size(cached_rc);
                            }
                            sync_cached_hwnd_set(cached_hwnds, cache);
                        }
                    } else if now >= *deadline {
                        done = true;
                    }
                } else {
                    done = true;
                }
            }
            CapturePurpose::DockMinimize {
                hwnd,
                win_rc,
                ext_rc,
                icon_rect,
                on_minimize,
            } => {
                if let Some(session) = &cap.win_session {
                    if let Some(frame) = session.try_take_frame() {
                        let fresh =
                            copy_window_frame_to_gpu(&device, &context, *hwnd, &frame, *win_rc, *ext_rc)
                                .ok();
                        let _ = frame.Close();
                        let (tex_opt, is_fresh) = match fresh {
                            Some(t) => (Some(t), true),
                            None => (cache.peek(*hwnd).map(|s| s.texture.clone()), false),
                        };
                        if let Some(tex) = tex_opt
                            && let Some(cb) = on_minimize.take()
                        {
                            launch_dock_minimize(
                                *hwnd,
                                *ext_rc,
                                *icon_rect,
                                tex,
                                is_fresh,
                                cb,
                                now,
                                frame_period,
                                registry,
                                cache,
                                cached_hwnds,
                                recently_dock_minimized,
                                renderer,
                                next_frame_at,
                                force_immediate_frame,
                            );
                        } else if let Some(cb) = on_minimize.take() {
                            cb();
                        }
                        done = true;
                    } else if now.duration_since(session.started_at) >= DOCK_MINIMIZE_CAPTURE_TIMEOUT
                    {
                        capture_log(&format!("genie: minimize hwnd={hwnd:#x} capture timed out"));
                        // Timeout fallback: reuse cached texture if available so Genie still plays!
                        if let Some(snap) = cache.get(*hwnd)
                            && let Some(cb) = on_minimize.take()
                        {
                            launch_dock_minimize(
                                *hwnd,
                                *ext_rc,
                                *icon_rect,
                                snap.texture,
                                false,
                                cb,
                                now,
                                frame_period,
                                registry,
                                cache,
                                cached_hwnds,
                                recently_dock_minimized,
                                renderer,
                                next_frame_at,
                                force_immediate_frame,
                            );
                        } else if let Some(cb) = on_minimize.take() {
                            cb();
                        }
                        done = true;
                    }
                } else {
                    if let Some(cb) = on_minimize.take() {
                        cb();
                    }
                    done = true;
                }
            }
            CapturePurpose::DockClose {
                hwnd,
                win_rc,
                ext_rc,
                on_close,
            } => {
                if let Some(session) = &cap.win_session {
                    if let Some(frame) = session.try_take_frame() {
                        let copied =
                            copy_window_frame_to_gpu(&device, &context, *hwnd, &frame, *win_rc, *ext_rc);
                        let _ = frame.Close();
                        if let Ok(tex) = copied {
                            cache.insert(
                                *hwnd,
                                CachedSnapshot {
                                    texture: tex,
                                    extended_bounds: *ext_rc,
                                    is_minimized: false,
                                    captured_at: now,
                                    last_used_at: now,
                                },
                            );
                            if let Some(live_cap) = live.filter(|c| c.hwnd == *hwnd) {
                                live_cap.discard_look_of_other_size(*ext_rc);
                            }
                            sync_cached_hwnd_set(cached_hwnds, cache);
                        }
                        if let Some(cb) = on_close.take() {
                            cb();
                        }
                        done = true;
                    } else if now.duration_since(session.started_at) >= DOCK_MINIMIZE_CAPTURE_TIMEOUT
                    {
                        if let Some(cb) = on_close.take() {
                            cb();
                        }
                        done = true;
                    }
                } else {
                    if let Some(cb) = on_close.take() {
                        cb();
                    }
                    done = true;
                }
            }
            CapturePurpose::OpenAwaitBackdrop {
                hwnd,
                ext_rc,
                monitor_bounds,
                shown_at,
                deadline,
            } => {
                if let Some(session) = &cap.win_session
                    && let Some(frame) = session.take_settled_frame(BACKDROP_SETTLE)
                {
                    let btex = backdrop_cap.as_mut().and_then(|bc| {
                        bc.finish_capture(&device, &context, &frame, *monitor_bounds, Some(*hwnd))
                    });
                    let _ = frame.Close();
                    if let Some(btex) = btex {
                        deferred_open.push((*hwnd, *ext_rc, *monitor_bounds, btex, *shown_at));
                        becomes = Some(CapturePurpose::OpenLiveBackdrop {
                            hwnd: *hwnd,
                            monitor_bounds: *monitor_bounds,
                            until: now + AnimKind::ScaleOpen.duration() + OPEN_BACKDROP_TIMEOUT,
                        });
                    } else {
                        done = true;
                    }
                } else if now >= *deadline {
                    capture_log(&format!("genie: open hwnd={:#x} skipped: no backdrop in time", *hwnd));
                    done = true;
                }
            }
            CapturePurpose::OpenLiveBackdrop {
                hwnd,
                monitor_bounds,
                until,
            } => {
                let opening = renderer.has_active_kind_for(*hwnd, AnimKind::ScaleOpen);
                if !opening || now >= *until {
                    done = true;
                } else if let Some(session) = &cap.win_session
                    && let Some(frame) = session.try_take_frame()
                {
                    let btex = backdrop_cap.as_mut().and_then(|bc| {
                        bc.finish_capture(&device, &context, &frame, *monitor_bounds, Some(*hwnd))
                    });
                    let _ = frame.Close();
                    if let Some(btex) = btex {
                        renderer.set_backdrop_for(*hwnd, AnimKind::ScaleOpen, btex);
                    }
                }
            }
        }

        if let Some(purpose) = becomes {
            cap.purpose = purpose;
            idx += 1;
        } else if done {
            in_flight.swap_remove(idx);
        } else {
            idx += 1;
        }
    }

    for (raw, ext_rc, monitor, btex, shown_at) in deferred_open {
        if start_open_animation(raw, ext_rc, monitor, btex, shown_at, wake, in_flight, cache, cached_hwnds, renderer) {
            *force_immediate_frame = true;
            schedule_live_secondary_capture(raw, ext_rc, Duration::ZERO, winrt_device, wake, in_flight);
        } else {
            in_flight.retain(
                |c| !matches!(c.purpose, CapturePurpose::OpenLiveBackdrop { hwnd, .. } if hwnd == raw),
            );
        }
    }
}

/// Covers a window that just appeared with what is behind it and grows it in from there (the
/// macOS open). Needs the window's own first frame, captured since it appeared, at the size it
/// still has; otherwise the window is left as it is.
#[allow(clippy::too_many_arguments)]
fn start_open_animation(
    raw: isize,
    ext_rc: ScreenRect,
    monitor: ScreenRect,
    backdrop: GpuTexture,
    shown_at: Instant,
    wake: &WakeEvent,
    in_flight: &mut Vec<InFlightCapture>,
    cache: &mut SnapshotCache,
    cached_hwnds: &Arc<RwLock<HashSet<isize>>>,
    renderer: &mut OverlayRenderer,
) -> bool {
    finish_cache_refresh_now(raw, OPEN_WINDOW_CAPTURE_WAIT, wake, in_flight, cache, cached_hwnds, renderer);
    let hwnd = HWND(raw as *mut c_void);
    // SAFETY: Read-only window state queries.
    let on_screen = unsafe { IsWindow(Some(hwnd)) }.as_bool()
        && unsafe { IsWindowVisible(hwnd) }.as_bool()
        && !unsafe { IsIconic(hwnd) }.as_bool()
        && !is_window_cloaked(hwnd);
    let still = extended_frame_bounds(hwnd) == Some(ext_rc);
    let snap = cache
        .peek(raw)
        .filter(|s| s.captured_at >= shown_at && s.extended_bounds == ext_rc);
    let (Some(snap), true, true) = (snap, on_screen, still) else {
        capture_log(&format!(
            "genie: open hwnd={raw:#x} skipped: on_screen={on_screen} still={still}"
        ));
        return false;
    };
    let texture = snap.texture.clone();
    renderer.push_animation(ActiveAnimation {
        hwnd: raw,
        kind: AnimKind::ScaleOpen,
        started: false,
        started_at: Instant::now(),
        duration: AnimKind::ScaleOpen.duration(),
        monitor_bounds: monitor,
        src_rect: ext_rc,
        dst_rect: ext_rc,
        primary_tex: texture,
        secondary_tex: None,
        secondary_attached_at: None,
        backdrop_tex: Some(backdrop),
        backdrop_rect: ext_rc,
        glass_patch: None,
        activation: None,
        on_restore: None,
        restore_fired: false,
        restore_signal: None,
        restore_confirmed_at: None,
        restore_confirmed_frames: 0,
        restore_ended_at: None,
        provisional_close_until: None,
        glide: None,
        needs_close_cleanup: false,
        hold: None,
    });
    capture_log(&format!(
        "genie: open hwnd={raw:#x} covered {} ms after it appeared",
        shown_at.elapsed().as_millis()
    ));
    true
}

/// A Mako app asked for the cover before showing `raw` (see `opening.rs`). Puts it up and
/// awaits that window. Returns whether the cover is up.
fn cover_opening_mako_window(
    raw: isize,
    settings: &WindowAnimationSettings,
    pending_launch: &mut Option<launch::PendingLaunch>,
    renderer: &mut OverlayRenderer,
) -> bool {
    let hwnd = HWND(raw as *mut c_void);
    let refuse = |why: &str| {
        capture_log(&format!("launch: hwnd={raw:#x} asked for a cover, not covered: {why}"));
        false
    };
    if !settings.top_scale_active() {
        return refuse("window animations are off");
    }
    if !launch::is_opening_mako_window(hwnd, std::process::id()) {
        return refuse("not a hidden Mako app window");
    }
    if renderer.has_launch_cover() {
        return refuse("another window is being covered");
    }
    let pending = launch::PendingLaunch::new(raw, hooks::resolve_window_app_id(hwnd), Instant::now());
    if !launch::cover(raw, &pending, renderer) {
        return false;
    }
    *pending_launch = Some(pending);
    true
}

/// The app `hwnd` is of, as the Dock names it: `mako-finder`.
pub(crate) fn app_of_window(hwnd: HWND) -> String {
    hooks::resolve_window_app_id(hwnd)
}

/// Whether `raw`, just shown, is the covered window (and is now known).
fn launched_window_shown(
    raw: isize,
    pending: &launch::PendingLaunch,
    registry: &mut KnownWindowRegistry,
) -> bool {
    let hwnd = HWND(raw as *mut c_void);
    // Matched by its process before anything is recorded about it, so other apps' windows
    // go on to the usual `Show` handling untouched.
    if raw != pending.hwnd || !hooks::is_eligible_anim_window(hwnd, std::process::id()) {
        return false;
    }
    registry
        .refresh_if_eligible(hwnd)
        .is_some_and(|meta| !meta.is_minimized)
}

/// The covered window is on screen (under the cover, if it is still up): capture
/// its first frame and grow it in over the cover, or let it be. Returns whether it animates.
#[allow(clippy::too_many_arguments)]
fn show_launched_window(
    raw: isize,
    pending: &launch::PendingLaunch,
    winrt_device: &IDirect3DDevice,
    wake: &Arc<WakeEvent>,
    registry: &mut KnownWindowRegistry,
    in_flight: &mut Vec<InFlightCapture>,
    cache: &mut SnapshotCache,
    cached_hwnds: &Arc<RwLock<HashSet<isize>>>,
    coverage_probe: &mut CoverageProbe,
    renderer: &mut OverlayRenderer,
) -> bool {
    let hwnd = HWND(raw as *mut c_void);
    let shown_at = Instant::now();
    let cover = renderer.take_launch_cover(raw);
    let window = extended_frame_bounds(hwnd);
    let plan = match window {
        Some(window)
            if !is_fullscreen_or_game(hwnd, window, monitor_bounds_for_hwnd(hwnd)) =>
        {
            launch::plan_show(cover.as_ref().map(|c| c.rect), window)
        }
        _ => launch::ShowPlan::Plain("fullscreen or no frame bounds"),
    };
    schedule_cache_refresh(raw, winrt_device, wake, registry, in_flight);
    let (launch::ShowPlan::Animate, Some(window), Some(cover)) = (&plan, window, cover) else {
        if let launch::ShowPlan::Plain(reason) = plan {
            capture_log(&format!(
                "launch: app={} hwnd={raw:#x} opened plain: {reason}",
                pending.app_id
            ));
        }
        renderer.hide_if_idle();
        return false;
    };
    let first = capture_shown_window(
        raw,
        launch::WINDOW_CAPTURE_WAIT,
        wake,
        in_flight,
        cache,
        cached_hwnds,
        coverage_probe,
        renderer,
    );
    let frame = first
        .texture
        .filter(|_| extended_frame_bounds(hwnd) == Some(window));
    let animated = frame.is_some_and(|tex| launch::animate(raw, window, tex, cover, renderer));
    capture_log(&format!(
        "launch: app={} hwnd={raw:#x} showed {} ms after its ask, {}          (first frame after {} ms, {} empty before it, {:.0}% drawn)",
        pending.app_id,
        pending.armed_at.elapsed().as_millis(),
        if animated { "growing in" } else { "opened plain: no drawn frame in time" },
        shown_at.elapsed().as_millis(),
        first.empty_frames,
        first.coverage * 100.0,
    ));
    if !animated {
        renderer.hide_if_idle();
    }
    animated
}

/// How long an activation waits for the window's own fresh frame.
const ACTIVATE_WINDOW_CAPTURE_WAIT: Duration = Duration::from_millis(50);
/// Smallest window that animates when brought forward.
const ACTIVATE_MIN_SIZE: (i32, i32) = (120, 80);

/// A window that comes forward with `ScaleActivate`.
struct ActivationTarget {
    ext_rc: ScreenRect,
    monitor: ScreenRect,
    maximized: bool,
}

/// Brings a window that sits behind others forward, as the WacOS `focar` did: a fresh frame of
/// the window and a copy of the screen where it is (taken before it moves) go on the overlay,
/// frame 0 (just the screen copy) is put on screen, and only then is the window activated under
/// it; the window then grows in over the copy. When the animation does not apply, the window is
/// simply activated. Returns when frame 0 was presented.
#[allow(clippy::too_many_arguments)]
fn activate_window(
    raw: isize,
    restore_signal: Arc<AtomicU8>,
    on_activate: Box<dyn FnOnce() + Send>,
    seen: Option<Seen<PendingWgcSession>>,
    winrt_device: &IDirect3DDevice,
    wake: &Arc<WakeEvent>,
    registry: &mut KnownWindowRegistry,
    in_flight: &mut Vec<InFlightCapture>,
    cache: &mut SnapshotCache,
    cached_hwnds: &Arc<RwLock<HashSet<isize>>>,
    renderer: &mut OverlayRenderer,
) -> Option<Instant> {
    let requested_at = Instant::now();
    let hwnd = HWND(raw as *mut c_void);
    let target = match activation_target(hwnd, registry) {
        Ok(target) => target,
        Err(reason) => {
            capture_log(&format!("genie: activate hwnd={raw:#x} plain: {reason}"));
            on_activate();
            return None;
        }
    };
    // A window still coming forward is already in front: drop its animation before copying
    // the screen. Something else animating (a minimize) would be frozen into the copy.
    renderer.cancel_activations();
    if renderer.has_active() {
        capture_log(&format!("genie: activate hwnd={raw:#x} plain: another animation is on screen"));
        on_activate();
        return None;
    }
    renderer.prewarm_surface(target.monitor);
    // One asked for before would put its frame, of whatever the window shows by then, in the cache.
    in_flight.retain(|c| !matches!(c.purpose, CapturePurpose::CacheRefresh { hwnd, .. } if hwnd == raw));
    let look =
        look_before_activation(raw, target.ext_rc, seen, winrt_device, wake, cache, cached_hwnds, renderer);
    let seen_at = Instant::now();

    // SAFETY: Read-only window state queries.
    let unchanged = unsafe {
        IsWindow(Some(hwnd)).as_bool()
            && IsWindowVisible(hwnd).as_bool()
            && !IsIconic(hwnd).as_bool()
            && GetForegroundWindow() != hwnd
    } && extended_frame_bounds(hwnd) == Some(target.ext_rc);
    // An app long behind others may have gone to sleep and not draw in time: it comes forward in
    // the last picture there is of it, which the window itself takes over from at the end.
    let snap = cache.peek(raw).filter(|s| s.extended_bounds == target.ext_rc).map(|s| {
        if s.captured_at < requested_at {
            let age = requested_at.duration_since(s.captured_at).as_secs();
            capture_log(&format!("genie: activate hwnd={raw:#x} with its picture of {age} s ago"));
        }
        s.texture.clone()
    });
    let (Some(window_tex), true) = (snap, unchanged) else {
        let reason = if unchanged { "no picture of it" } else { "the window changed" };
        capture_log(&format!("genie: activate hwnd={raw:#x} plain: {reason}"));
        on_activate();
        return None;
    };
    // Prefer a pure-GPU snapshot from the live DWM capture (zero GDI `BitBlt`, zero `DwmFlush`,
    // already excludes the Dock, menu bar, and overlay). Fall back to GDI when unavailable.
    let (screen_tex, glass_patch) = if let Some(gpu_tex) = capture_screen_crop_gpu(
        renderer.dcomp().device(),
        renderer.dcomp().immediate_context(),
        renderer.glass_captures(),
        target.ext_rc,
        ACTIVATE_GLASS_PATCH_WAIT,
    ) {
        let patch = GlassPatch {
            tex: gpu_tex.clone(),
            rect: target.ext_rc,
        };
        (gpu_tex, Some(patch))
    } else {
        if !renderer.ready_for_screen_copy() {
            capture_log(&format!(
                "genie: activate hwnd={raw:#x} plain: another animation is on screen"
            ));
            on_activate();
            return None;
        }
        // The screen as it is where the window is, before it moves. What sits above the overlay
        // (the Dock) is in it too, drawn again at the same place under itself; leaving it out would
        // show the real window there before it has repainted (occluded apps drop their content).
        let Some(screen_tex) = screen_crop_to_gpu(renderer.dcomp().device(), target.ext_rc) else {
            capture_log(&format!("genie: activate hwnd={raw:#x} plain: no screen copy"));
            on_activate();
            return None;
        };
        // Under the Dock's glass the copy is left out (it has the Dock in it), and there the glass
        // would see the real window, already in front under the overlay, at its final size: no
        // animation in the glass. What the glass saw there before fills that part instead.
        let glass_patch = activation_glass_patch(renderer, target.ext_rc);
        (screen_tex, glass_patch)
    };

    let copied_at = Instant::now();

    let started_at = renderer.present_frame_zero_and_flush(ActiveAnimation {
        hwnd: raw,
        kind: AnimKind::ScaleActivate,
        started: false,
        started_at: requested_at,
        duration: AnimKind::ScaleActivate.duration(),
        monitor_bounds: target.monitor,
        src_rect: target.ext_rc,
        dst_rect: activate_start_rect(target.ext_rc, target.maximized),
        primary_tex: window_tex,
        secondary_tex: None,
        secondary_attached_at: None,
        backdrop_tex: Some(screen_tex),
        backdrop_rect: target.ext_rc,
        glass_patch,
        activation: None,
        on_restore: None,
        // Activated right below, once frame 0 is on screen; the overlay then waits for it.
        restore_fired: true,
        restore_signal: Some(restore_signal),
        restore_confirmed_at: None,
        restore_confirmed_frames: 0,
        restore_ended_at: None,
        provisional_close_until: None,
        glide: None,
        needs_close_cleanup: false,
        hold: None,
    });
    follow_activation(raw, target.ext_rc, look, in_flight, renderer);
    on_activate();
    capture_log(&format!(
        "genie: activate hwnd={raw:#x} covered {} ms after the click (window seen in {}, screen \
         copied in {}, frame zero {})",
        requested_at.elapsed().as_millis(),
        (seen_at - requested_at).as_millis(),
        (copied_at - seen_at).as_millis(),
        if started_at.is_some() { "presented" } else { "NOT presented" }
    ));
    started_at
}

/// What was seen of a window about to be brought forward: the capture it was seen with, which goes
/// on, and whether the window had nothing drawn.
struct ActivationLook {
    session: Option<PendingWgcSession>,
    undrawn: bool,
}

/// Puts a fresh picture of `raw` in the cache, unless an app long behind others let go of what it
/// had drawn: then the picture from before stays, which is what it looks like once it draws again.
/// `seen` is its capture, where it was begun before the window was asked for (`ahead.rs`).
#[allow(clippy::too_many_arguments)]
fn look_before_activation(
    raw: isize,
    ext_rc: ScreenRect,
    seen: Option<Seen<PendingWgcSession>>,
    winrt_device: &IDirect3DDevice,
    wake: &Arc<WakeEvent>,
    cache: &mut SnapshotCache,
    cached_hwnds: &Arc<RwLock<HashSet<isize>>>,
    renderer: &OverlayRenderer,
) -> ActivationLook {
    let hwnd = HWND(raw as *mut c_void);
    let win_rc = raw_window_rect(hwnd).unwrap_or(ext_rc);
    let deadline = Instant::now() + ACTIVATE_WINDOW_CAPTURE_WAIT;
    let begun = match seen {
        Some(Seen::There(session)) => Some(session),
        Some(Seen::Starting(starting)) => {
            starting.recv_timeout(ACTIVATE_WINDOW_CAPTURE_WAIT).ok().flatten().map(Elsewhere::here)
        }
        None => None,
    };
    let Some(session) = begun
        .or_else(|| PendingWgcSession::start_for_settling_window(winrt_device, hwnd, wake).ok())
    else {
        return ActivationLook { session: None, undrawn: false };
    };
    let (device, context) = (renderer.dcomp().device(), renderer.dcomp().immediate_context());
    let frame = loop {
        let frame = session.take_settled_frame(Duration::ZERO);
        if frame.is_some() || Instant::now() >= deadline {
            break frame;
        }
        wait_for_frame(wake, deadline);
    };
    // As in `finish_cache_refresh_now`.
    wake.signal();
    let mut undrawn = false;
    if let Some(frame) = frame {
        if let Ok(texture) = copy_window_frame_to_gpu(device, context, raw, &frame, win_rc, ext_rc) {
            undrawn = cache
                .peek(raw)
                .filter(|before| before.extended_bounds == ext_rc)
                .is_some_and(|before| shows_nothing_of(device, context, &texture, &before.texture));
            if !undrawn {
                let now = Instant::now();
                cache.insert(
                    raw,
                    CachedSnapshot {
                        texture,
                        extended_bounds: ext_rc,
                        is_minimized: false,
                        captured_at: now,
                        last_used_at: now,
                    },
                );
                sync_cached_hwnd_set(cached_hwnds, cache);
            }
        }
        let _ = frame.Close();
    }
    ActivationLook { session: Some(session), undrawn }
}

/// With the first frame of the animation of `raw` up: what the window shows under it is followed
/// from here on, for the overlay not to leave one that has nothing drawn.
fn follow_activation(
    raw: isize,
    ext_rc: ScreenRect,
    look: ActivationLook,
    in_flight: &mut Vec<InFlightCapture>,
    renderer: &mut OverlayRenderer,
) {
    if look.undrawn && renderer.wait_until_drawn(raw) {
        capture_log(&format!("genie: hwnd={raw:#x} has not drawn itself yet"));
    }
    if look.session.is_some() {
        let win_rc = raw_window_rect(HWND(raw as *mut c_void)).unwrap_or(ext_rc);
        in_flight.push(InFlightCapture {
            win_session: look.session,
            starting: None,
            purpose: CapturePurpose::ActivateLive { hwnd: raw, win_rc, ext_rc },
        });
    }
}

/// How long an activation waits for the Dock's glass capture to hand over what it sees.
const ACTIVATE_GLASS_PATCH_WAIT: Duration = Duration::from_millis(24);

/// What the Dock's glass sees behind itself where a window coming forward (or an app opening)
/// overlaps it (`GlassPatch`), or `None` when they do not meet or it does not arrive in time.
fn activation_glass_patch(renderer: &OverlayRenderer, window: ScreenRect) -> Option<GlassPatch> {
    let (hole, source) = renderer.shell_glass_hole(window)?;
    let source = source?;
    let dcomp = renderer.dcomp();
    let (tex, rect) = glass_crop_to_gpu(
        dcomp.device(),
        dcomp.immediate_context(),
        source,
        renderer.overlay_hwnd(),
        hole,
        ACTIVATE_GLASS_PATCH_WAIT,
    )?;
    Some(GlassPatch { tex, rect })
}

/// The window's bounds and monitor when bringing it forward should animate: an app window that
/// is on screen, not already in front, and partly covered by another app.
fn activation_target(
    hwnd: HWND,
    registry: &mut KnownWindowRegistry,
) -> Result<ActivationTarget, &'static str> {
    if registry.refresh_if_eligible(hwnd).is_none() {
        return Err("not an app's window");
    }
    // SAFETY: Read-only window state queries.
    let (shown, ex_style, maximized) = unsafe {
        (
            IsWindowVisible(hwnd).as_bool()
                && !IsIconic(hwnd).as_bool()
                && GetForegroundWindow() != hwnd,
            GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32,
            IsZoomed(hwnd).as_bool(),
        )
    };
    if !shown {
        return Err("in front already, or not shown");
    }
    if ex_style & (WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0) != 0 || is_window_cloaked(hwnd) {
        return Err("always on top, a tool or cloaked");
    }
    let ext_rc = extended_frame_bounds(hwnd).ok_or("no frame bounds")?;
    if ext_rc.width < ACTIVATE_MIN_SIZE.0 || ext_rc.height < ACTIVATE_MIN_SIZE.1 {
        return Err("too small");
    }
    let monitor = monitor_bounds_for_hwnd(hwnd);
    if is_fullscreen_or_game(hwnd, ext_rc, monitor) {
        return Err("full screen or a game");
    }
    if !covered_by_app_window(hwnd, ext_rc, registry) {
        return Err("nothing covers it");
    }
    Ok(ActivationTarget {
        ext_rc,
        monitor,
        maximized,
    })
}

/// Whether an app window stacked above `hwnd` (always-on-top ones aside) covers a noticeable
/// part of it.
fn covered_by_app_window(hwnd: HWND, ext_rc: ScreenRect, registry: &mut KnownWindowRegistry) -> bool {
    // SAFETY: Read-only z-order walk.
    let mut above = unsafe { GetWindow(hwnd, GW_HWNDPREV) }.ok();
    for _ in 0..512 {
        let Some(other) = above.filter(|w| !w.is_invalid()) else {
            return false;
        };
        // SAFETY: Read-only window state queries.
        let candidate = unsafe {
            IsWindowVisible(other).as_bool()
                && !IsIconic(other).as_bool()
                && (GetWindowLongPtrW(other, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0) == 0
        } && !is_window_cloaked(other);
        if candidate
            && registry.refresh_if_eligible(other).is_some()
            && let Some(rc) = extended_frame_bounds(other)
            && hooks::covers(rc, ext_rc)
        {
            return true;
        }
        // SAFETY: Read-only z-order walk.
        above = unsafe { GetWindow(other, GW_HWNDPREV) }.ok();
    }
    false
}

/// Whether a window at `ext_rc` that has just come forward was behind `before`, the one in front
/// until then: it is still there, over a noticeable part of it. Two side by side are not.
fn was_behind(before: HWND, ext_rc: ScreenRect) -> bool {
    // SAFETY: Read-only state queries; a window that is gone answers no.
    let there = unsafe { IsWindowVisible(before).as_bool() && !IsIconic(before).as_bool() };
    there
        && !is_window_cloaked(before)
        && extended_frame_bounds(before).is_some_and(|rc| hooks::covers(rc, ext_rc))
}

fn overlap_area(a: ScreenRect, b: ScreenRect) -> i64 {
    let w = a.right().min(b.right()) - a.x.max(b.x);
    let h = a.bottom().min(b.bottom()) - a.y.max(b.y);
    if w <= 0 || h <= 0 {
        0
    } else {
        i64::from(w) * i64::from(h)
    }
}

fn sync_cached_hwnd_set(cached_hwnds: &Arc<RwLock<HashSet<isize>>>, cache: &SnapshotCache) {
    if let Ok(mut set) = cached_hwnds.write() {
        set.clear();
        cache.copy_keys_into(&mut set);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_dock_asks_is_done_while_the_worker_is_stuck() {
        let stuck = Arc::new(AtomicBool::new(false));
        let queue = Arc::new(Mutex::new(VecDeque::new()));
        let mut animator = WindowAnimator::new(DockIconTargets::default());
        animator.settings = WindowAnimationSettings::default();
        animator.worker = Some(WorkerHandle {
            queue: Arc::clone(&queue),
            wake: Arc::new(WakeEvent::new().unwrap()),
            cached_hwnds: Arc::default(),
            stuck: Arc::clone(&stuck),
            thread: None,
        });
        let (done, told) = std::sync::mpsc::channel();
        let ask = |animator: &WindowAnimator| {
            let [close, zoom, minimize] = std::array::from_fn(|_| done.clone());
            let id = WindowId(0x10);
            animator.notify_dock_close(id, Box::new(move || close.send("close").unwrap()));
            animator.start_zoom(id, Box::new(move || zoom.send("zoom").unwrap()));
            let to = ScreenRect::new(0, 0, 10, 10);
            animator.start_dock_minimize(id, to, Box::new(move || minimize.send("minimize").unwrap()));
            animator.try_start_dock_activate(id, DockLaunchTrace::begin())
        };
        assert!(ask(&animator), "the worker takes it");
        assert!(told.try_recv().is_err(), "and does it in its own time");
        assert_eq!(queue.lock().unwrap().len(), 4);

        stuck.store(true, Ordering::Release);
        assert!(!ask(&animator), "left to the Dock");
        assert_eq!(told.try_iter().collect::<Vec<_>>(), ["close", "zoom", "minimize"]);
        assert_eq!(queue.lock().unwrap().len(), 4, "nothing more for a worker that is not there");
    }

    #[test]
    fn a_window_goes_into_its_own_icon_then_its_apps_then_the_dock() {
        let own = ScreenRect::new(10, 900, 48, 48);
        let app = ScreenRect::new(70, 900, 48, 48);
        let middle = ScreenRect::new(500, 900, 48, 48);
        let by_window = HashMap::from([(WindowId(1), own)]);
        let by_app = HashMap::from([("code".to_string(), app)]);
        let icon = |win, app_id| icon_in(&by_window, &by_app, middle, WindowId(win), app_id);
        assert_eq!(icon(1, Some("code")), Some(own));
        assert_eq!(icon(2, Some("Code")), Some(app), "app ids match in any case");
        assert_eq!(icon(2, None), Some(middle));
        assert_eq!(
            icon_in(&by_window, &by_app, ScreenRect::default(), WindowId(2), None),
            None,
            "a Dock not laid out yet has nowhere to go"
        );
    }

    #[test]
    fn each_dock_has_one_place_until_it_goes() {
        let targets = DockIconTargets::new();
        let place = |hwnd, x| DockPlace {
            hwnd,
            display: ScreenRect::new(x, 0, 1920, 1080),
            glass: ScreenRect::new(x + 400, 1000, 1100, 70),
            capture: None,
        };
        targets.place_dock(place(1, 0));
        targets.place_dock(place(2, -1920));
        // The second one's display moved.
        targets.place_dock(place(2, 1920));
        let at: Vec<_> = targets.docks().iter().map(|dock| (dock.hwnd, dock.display.x)).collect();
        assert_eq!(at, [(1, 0), (2, 1920)]);
        targets.forget_dock(2);
        assert_eq!(targets.docks().len(), 1);
    }

    #[test]
    fn the_docks_on_other_displays_come_and_go() {
        let targets = DockIconTargets::new();
        let second = ScreenRect::new(1920, 0, 2560, 1440);
        let icon = ScreenRect::new(2000, 1380, 48, 48);
        targets.update_other(second, HashMap::new(), HashMap::new(), icon);
        targets.update_other(second, HashMap::new(), HashMap::new(), icon);
        assert_eq!(targets.0.read().unwrap().others.len(), 1, "one entry per display");
        targets.remove_other(second);
        assert!(targets.0.read().unwrap().others.is_empty());
    }

    #[test]
    fn only_the_dock_a_window_goes_into_is_called_and_only_until_it_is_in() {
        let targets = DockIconTargets::new();
        let first = ScreenRect::new(0, 0, 1920, 1080);
        let second = ScreenRect::new(1920, 0, 2560, 1440);
        let calls = |targets: &DockIconTargets| (targets.receiving(first), targets.receiving(second));
        assert_eq!(calls(&targets), (false, false));
        let on_its_way = |window, x, y, into| OnItsWay {
            window: WindowId(window),
            icon: ScreenRect::new(x, y, 48, 48),
            into,
        };
        targets.set_busy(vec![on_its_way(1, 2000, 1380, true)]);
        assert_eq!(calls(&targets), (false, true));
        targets.set_busy(vec![on_its_way(1, 2000, 1380, true), on_its_way(2, 900, 1000, false)]);
        assert_eq!(calls(&targets), (true, true));

        // Only one going in is told where it lands, by the Dock it goes into, and while it does.
        assert_eq!(targets.going_into(second), [WindowId(1)]);
        assert!(targets.going_into(first).is_empty(), "that one is coming out");
        let landing = ScreenRect::new(2093, 1380, 48, 48);
        for window in [1, 2, 3] {
            targets.set_landing(WindowId(window), landing);
        }
        let landings = |targets: &DockIconTargets| [1, 2, 3].map(|w| targets.landing(WindowId(w)));
        assert_eq!(landings(&targets), [Some(landing), None, None]);
        // Its icon moved: it is still on its way there.
        targets.set_busy(vec![on_its_way(1, 2050, 1380, true)]);
        assert_eq!(landings(&targets), [Some(landing), None, None]);
        targets.set_busy(Vec::new());
        assert_eq!(calls(&targets), (false, false));
        assert_eq!(landings(&targets), [None; 3]);
    }

    #[test]
    fn a_window_counts_as_covered_only_by_a_real_overlap() {
        let window = ScreenRect::new(100, 100, 800, 600);
        // Side by side, touching: nothing covers it.
        assert_eq!(overlap_area(window, ScreenRect::new(900, 100, 400, 600)), 0);
        // Another app over its right half.
        assert_eq!(overlap_area(window, ScreenRect::new(500, 0, 800, 1000)), 400 * 600);
        // A window entirely inside it.
        assert_eq!(overlap_area(window, ScreenRect::new(200, 200, 50, 40)), 50 * 40);
        // Symmetric.
        let other = ScreenRect::new(-50, 650, 300, 300);
        assert_eq!(overlap_area(window, other), overlap_area(other, window));
    }

    #[test]
    fn multi_monitor_genie_spans_both_monitors_into_real_dock_icon() {
        let primary_dock_mon = ScreenRect::new(0, 0, 1920, 1080);
        let left_secondary_mon = ScreenRect::new(-1920, 94, 1920, 1080);
        let dock_icon = ScreenRect::new(920, 1008, 60, 60);

        // Cross-monitor window -> Dock: overlay spans union (-1920, 0, 3840x1174) and keeps exact Dock icon!
        let (bounds, dst) =
            resolve_genie_bounds_for_monitors(left_secondary_mon, primary_dock_mon, dock_icon);
        assert_eq!(bounds, ScreenRect::new(-1920, 0, 3840, 1174));
        assert_eq!(dst, dock_icon);

        // Same-monitor window -> Dock: keeps tight single-monitor swapchain.
        let (same_bounds, same_dst) =
            resolve_genie_bounds_for_monitors(primary_dock_mon, primary_dock_mon, dock_icon);
        assert_eq!(same_bounds, primary_dock_mon);
        assert_eq!(same_dst, dock_icon);

        // Extreme virtual span (> 7680 px wide) falls back safely to monitor edge projection.
        let far_mon = ScreenRect::new(10_000, 0, 1920, 1080);
        let (fallback_bounds, fallback_dst) =
            resolve_genie_bounds_for_monitors(far_mon, primary_dock_mon, dock_icon);
        assert_eq!(fallback_bounds, far_mon);
        assert!(far_mon.contains(
            fallback_dst.x + fallback_dst.width / 2,
            fallback_dst.y + fallback_dst.height / 2,
        ));
    }

    #[test]
    fn maximize_src_rect_prefers_dragged_bounds_over_stale_snapshot_position() {
        let stale = ScreenRect::new(100, 200, 900, 700);
        let dragged = ScreenRect::new(520, 12, 900, 700);
        let maximized = ScreenRect::new(0, 0, 1920, 1040);

        assert_eq!(resolve_maximize_src_rect(stale, Some(dragged), maximized), dragged);
        // If `prev_bounds` already equals `new_rc` or is missing, fall back to cached bounds.
        assert_eq!(resolve_maximize_src_rect(stale, Some(maximized), maximized), stale);
        assert_eq!(resolve_maximize_src_rect(stale, None, maximized), stale);
        assert_eq!(resolve_maximize_src_rect(stale, Some(ScreenRect::default()), maximized), stale);
    }

    #[test]
    fn a_backdrop_is_waited_for_until_it_settles_and_then_until_its_deadline() {
        let t0 = Instant::now();
        let deadline = t0 + BACKDROP_SETTLE * 2;
        // Before settle completes, wake exactly when `BACKDROP_SETTLE` elapses.
        assert_eq!(
            settled_capture_wakeup(Some(t0), t0 + Duration::from_millis(20), deadline),
            t0 + BACKDROP_SETTLE
        );
        // Once settled, fall back to the hard deadline.
        assert_eq!(
            settled_capture_wakeup(Some(t0), t0 + BACKDROP_SETTLE, deadline),
            deadline
        );
    }

    #[test]
    fn drag_unmaximize_settles_faster_than_button_unmaximize() {
        assert!(unmaximize_duration(true) < unmaximize_duration(false));
        assert_eq!(unmaximize_duration(false), AnimKind::ScaleUnmaximize.duration());
    }
}

/// Manual end-to-end check of the Dock genie on a throwaway window:
/// `cargo test -p platform-windows --lib genie_smoke -- --ignored --nocapture`.
/// It briefly shows a small test window and plays the genie into a fake icon.
#[cfg(test)]
mod smoke {
    use super::*;
    use std::sync::mpsc;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GetMessageW, MSG, PostThreadMessageW, SW_MINIMIZE,
        ShowWindowAsync, WINDOW_EX_STYLE, WM_QUIT, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
    };
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::core::w;

    #[test]
    #[ignore = "shows a window on screen"]
    fn genie_smoke() {
        let (tx, rx) = mpsc::channel();
        let ui = thread::spawn(move || {
            // SAFETY: Plain top-level STATIC window owned by this thread, pumped below.
            let hwnd = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    w!("Mako genie smoke"),
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                    500,
                    200,
                    700,
                    480,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .expect("test window");
            tx.send((hwnd.0 as isize, unsafe { GetCurrentThreadId() })).unwrap();
            let mut msg = MSG::default();
            // SAFETY: Standard message loop for the test window's thread.
            unsafe {
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                let _ = DestroyWindow(hwnd);
            }
        });
        let (raw, tid) = rx.recv().unwrap();
        thread::sleep(Duration::from_millis(400));

        let mut animator = WindowAnimator::new(DockIconTargets::new());
        animator.apply_settings(WindowAnimationSettings::default());
        thread::sleep(Duration::from_millis(600));
        eprintln!("genie enabled: {}", animator.genie_enabled());
        let icon = ScreenRect::new(930, 1000, 60, 60);
        let took = animator.start_dock_minimize(
            WindowId(raw as u64),
            icon,
            Box::new(move || {
                // SAFETY: Async minimize of the test window.
                let _ = unsafe { ShowWindowAsync(HWND(raw as *mut c_void), SW_MINIMIZE) };
            }),
        );
        eprintln!("animator took minimize: {took}");
        if let Some(dir) = std::env::var_os("MAKO_GENIE_SHOTS") {
            let t0 = Instant::now();
            for i in 0..8 {
                thread::sleep(Duration::from_millis(60));
                let ms = t0.elapsed().as_millis();
                let path = std::path::Path::new(&dir).join(format!("shot_{i}_{ms}ms.bmp"));
                screen_to_bmp(&path);
            }
        }
        thread::sleep(Duration::from_millis(1500));
        // SAFETY: Read-only state query.
        eprintln!("minimized: {}", unsafe { IsIconic(HWND(raw as *mut c_void)) }.as_bool());
        animator.shutdown();
        // SAFETY: Ends the test window's message loop.
        let _ = unsafe { PostThreadMessageW(tid, WM_QUIT, Default::default(), Default::default()) };
        let _ = ui.join();
    }

    fn screen_to_bmp(path: &std::path::Path) {
        use windows::Win32::Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap,
            CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits,
            ReleaseDC, SRCCOPY, SelectObject,
        };
        let (w, h) = (1920i32, 1080i32);
        // SAFETY: Screen DC copy into a private bitmap, all handles released below.
        unsafe {
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(Some(screen));
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(mem, bmp.into());
            let _ = BitBlt(mem, 0, 0, w, h, Some(screen), 0, 0, SRCCOPY | CAPTUREBLT);
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut px = vec![0u8; (w * h * 4) as usize];
            GetDIBits(mem, bmp, 0, h as u32, Some(px.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
            SelectObject(mem, old);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            let mut file = Vec::with_capacity(px.len() + 54);
            let size = (54 + px.len()) as u32;
            file.extend_from_slice(b"BM");
            file.extend_from_slice(&size.to_le_bytes());
            file.extend_from_slice(&[0; 4]);
            file.extend_from_slice(&54u32.to_le_bytes());
            file.extend_from_slice(&40u32.to_le_bytes());
            file.extend_from_slice(&w.to_le_bytes());
            file.extend_from_slice(&(-h).to_le_bytes());
            file.extend_from_slice(&1u16.to_le_bytes());
            file.extend_from_slice(&32u16.to_le_bytes());
            file.extend_from_slice(&[0; 24]);
            file.extend_from_slice(&px);
            let _ = std::fs::write(path, file);
        }
    }
}

#[cfg(test)]
mod vblank_tests {
    use super::*;

    #[test]
    fn next_vblank_steps_one_refresh_at_a_time() {
        let period = primary_vsync_period();
        let mut last = next_vblank(Instant::now(), period);
        for _ in 0..5 {
            std::thread::sleep(last.saturating_duration_since(Instant::now()) + VBLANK_WAKE_MARGIN);
            let next = next_vblank(Instant::now(), period);
            let step = next - last;
            // One refresh later (sleep overshoot may cost one more on a busy machine).
            assert!(step >= period / 2 && step <= period * 5 / 2, "step {step:?}, period {period:?}");
            last = next;
        }
    }
}
