use std::ffi::c_void;
use std::mem::size_of;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use shell_core::{ScreenRect, WindowId};
use windows::Win32::Foundation::{COLORREF, E_FAIL, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct3D::{
    D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_TEXTURE2D_DESC, D3D11_ASYNC_GETDATA_DONOTFLUSH, D3D11_BIND_CONSTANT_BUFFER, D3D11_BIND_INDEX_BUFFER,
    D3D11_BIND_VERTEX_BUFFER, D3D11_BLEND_DESC, D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_ONE,
    D3D11_BLEND_OP_ADD, D3D11_BUFFER_DESC, D3D11_COLOR_WRITE_ENABLE_ALL, D3D11_CULL_NONE,
    D3D11_FILL_SOLID, D3D11_FILTER_ANISOTROPIC, D3D11_FILTER_MIN_MAG_MIP_LINEAR,
    D3D11_INPUT_ELEMENT_DESC,
    D3D11_INPUT_PER_VERTEX_DATA, D3D11_QUERY_DESC, D3D11_QUERY_EVENT, D3D11_RASTERIZER_DESC,
    D3D11_RENDER_TARGET_BLEND_DESC, D3D11_SAMPLER_DESC, D3D11_SUBRESOURCE_DATA,
    D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_USAGE_DEFAULT, D3D11_USAGE_IMMUTABLE, D3D11_VIEWPORT,
    ID3D11BlendState, ID3D11Buffer, ID3D11Device, ID3D11DeviceContext, ID3D11InputLayout,
    ID3D11PixelShader, ID3D11Query, ID3D11RasterizerState, ID3D11RenderTargetView,
    ID3D11SamplerState, ID3D11VertexShader,
};
use windows::Win32::Graphics::Dwm::{
    DWMWA_TRANSITIONS_FORCEDISABLED, DwmFlush, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R16_UINT, DXGI_FORMAT_R32G32_FLOAT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HTTRANSPARENT, HWND_TOPMOST, IsIconic,
    IsWindow, IsWindowVisible, IsZoomed, LWA_ALPHA, RegisterClassW, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetWindowPos, ShowWindow, WM_NCHITTEST, WNDCLASSW,
    WS_DISABLED, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{PCWSTR, s, w};

use crate::dcomp::{DCompAlone, DCompWindowSurface};
use crate::dock_capture::{CaptureSource, intersection};
use crate::dock_glass::{blob_bytes, compile_source};
use crate::tracker::{RESTORE_SIGNAL_ABORTED, RESTORE_SIGNAL_READY};

use super::capture::{GpuTexture, extended_frame_bounds, is_window_cloaked};
use super::gaps::{self, Part};
use super::glass_feed::GlassFeed;
use super::{DockPlace, OnItsWay};

/// `Send`-safe cancellation token mirroring `ActivationContext::{latest, id}` (B2).
#[derive(Clone)]
pub(crate) struct ActivationToken {
    pub(crate) latest: Arc<AtomicU64>,
    pub(crate) id: u64,
}

const SHADER_HLSL: &str = include_str!("shader.hlsl");
/// 64×64 static immutable mesh (~33.8 KB VB + ~49 KB IB) for razor-smooth curved Genie silhouettes.
const GRID_DIVS: usize = 64;
const GRID_VERTS: usize = (GRID_DIVS + 1) * (GRID_DIVS + 1);
const GRID_INDICES: usize = GRID_DIVS * GRID_DIVS * 6;
/// Keep swapchain warm for 60 s of active desktop usage so `Alt+F4` / `Win+Down` / Electron
/// titlebars never hit cold-start flicker; disabling in Settings still frees VRAM immediately (B2).
pub(crate) const IDLE_SURFACE_RELEASE_DELAY: Duration = Duration::from_secs(60);
const MAX_CONCURRENT_ANIMS: usize = 4;

/// Restore the real window once the reversed genie is within ~25 ms of the full window
/// (`p = 0.05`: the sides are bent by a few px at most), so it never peeks out around the funnel.
/// The overlay then holds the final full-window frame until the app has painted.
const RESTORE_TRIGGER_PROGRESS: f32 = 0.95;
/// From when to when a minimizing window leaves the Dock's glass (a restoring one comes into it
/// the other way round). Its sides close in front of the Dock in that time, and only the funnel is
/// left there after it.
const GENIE_LEAVES_GLASS: (f32, f32) = (0.2, 0.45);
/// Time-based post-confirmation hold (after `SetForegroundWindow` + `WM_NULL` + `DwmFlush`) so
/// 60/120/240 Hz and async multi-process Chromium/Electron GPU surfaces never flash blank (B4).
const RESTORE_MIN_POST_CONFIRM_HOLD: Duration = Duration::from_millis(80);
const RESTORE_MIN_POST_CONFIRM_FRAMES: u8 = 3;
/// Once the restored window shows under the overlay it renders again, so a fresh frame of it is
/// captured and crossfaded in over this long: the genie used the frame from the minimize (with
/// the caption buttons still lit from the click), and the window would snap to its live look.
const RESTORE_LIVE_CROSSFADE: Duration = Duration::from_millis(110);
/// Crisp crossfade window for `ScaleMaximize`/`ScaleUnmaximize` when `LiveSecondary` arrives,
/// keeping double-exposure minimal while ensuring a seamless pixel-exact handoff at the end.
const SCALE_CROSSFADE: Duration = Duration::from_millis(60);
/// How long after it started a window that was maximized or restored is covered for its live
/// picture to come, which is taken once the app had time to draw itself.
const SCALE_LIVE_WAIT: Duration = Duration::from_millis(450);
/// Progress range over which `ScaleMaximize`/`ScaleUnmaximize` blends `old_tex` into `new_tex`:
/// launches cleanly as `old_tex`, blends during peak spring velocity, and lands 100% crisp `new_tex`.
const SCALE_CROSSFADE_MOTION_RANGE: (f32, f32) = (0.22, 0.72);
/// How long after the window shows the overlay waits for that fresh frame before handing off
/// without it.
const RESTORE_LIVE_WAIT: Duration = Duration::from_millis(140);
/// Hard safety cap after `progress >= 1.0` so a hung app can never freeze the overlay.
const RESTORE_HANDOFF_SAFETY_TIMEOUT: Duration = Duration::from_millis(360);
/// The same for a window that shows nothing of what it had drawn. Its picture stands for it until
/// it draws, which may take an app that was not used for long a while.
pub(super) const UNDRAWN_WAIT: Duration = Duration::from_millis(1200);
const GPU_EVENT_SYNC_TIMEOUT: Duration = Duration::from_millis(2);
/// After hiding the overlay, how long until DWM has surely composed a frame without it (a few
/// vblanks even at 48 Hz). A screen copy taken sooner waits for the compositor first.
const HIDE_COMPOSED_AFTER: Duration = Duration::from_millis(60);
pub(super) const MAX_OVERLAY_WIDTH: i32 = 7680;
pub(super) const MAX_OVERLAY_HEIGHT: i32 = 4320;

pub(super) fn union_screen_rects(a: ScreenRect, b: ScreenRect) -> ScreenRect {
    let x1 = a.x.min(b.x);
    let y1 = a.y.min(b.y);
    let x2 = a.right().max(b.right());
    let y2 = a.bottom().max(b.bottom());
    ScreenRect::new(x1, y1, (x2 - x1).max(1), (y2 - y1).max(1))
}

/// The Dock's glass to keep clear of screen copies. A copy is taken with the overlay off
/// screen, so it holds the Dock where it was then: while the overlay is up, the glass is kept
/// everywhere it has been since (a Dock sliding away, or magnifying, leaves no picture of
/// itself behind). With the overlay down it is just where it is now.
pub(super) fn held_glass(overlay_up: bool, held: ScreenRect, now: ScreenRect) -> ScreenRect {
    if !overlay_up || held.is_empty() {
        return now;
    }
    if now.is_empty() {
        return held;
    }
    union_screen_rects(held, now)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnimKind {
    GenieMinimize,
    GenieRestore,
    ScaleOpen,
    ScaleClose,
    ScaleMaximize,
    ScaleUnmaximize,
    /// A window behind others brought forward (Dock click; later Mako's own app switcher): over
    /// a copy of the screen where it is, taken before it comes forward, it grows from a little
    /// smaller (`dst_rect`, near its bottom) to its own bounds (`src_rect`) while it fades in.
    /// The real window is activated under the overlay once frame 0 is on screen.
    ScaleActivate,
}

impl AnimKind {
    /// Kinds that end by handing the screen back to a window activated under the overlay.
    pub(crate) const fn hands_off_to_window(self) -> bool {
        matches!(self, Self::GenieRestore | Self::ScaleActivate)
    }

    pub(crate) const fn shader_mode(self) -> f32 {
        match self {
            Self::GenieMinimize => 0.0,
            Self::GenieRestore => 1.0,
            Self::ScaleOpen => 2.0,
            Self::ScaleClose => 3.0,
            Self::ScaleMaximize | Self::ScaleUnmaximize => 4.0,
            Self::ScaleActivate => 5.0,
        }
    }

    pub(crate) const fn duration(self) -> Duration {
        match self {
            // The macOS Dock runs both directions of the genie on the same 500 ms linear clock.
            Self::GenieMinimize | Self::GenieRestore => Duration::from_millis(500),
            Self::ScaleOpen => Duration::from_millis(280),
            Self::ScaleClose => Duration::from_millis(200),
            Self::ScaleMaximize | Self::ScaleUnmaximize => Duration::from_millis(280),
            // As long as a close, whose fade it mirrors.
            Self::ScaleActivate => Duration::from_millis(200),
        }
    }

    /// Only the two Genie modes curve the mesh; every `Scale*` mode transforms a flat rectangle
    /// and draws identically with a 2-triangle strip and linear filtering.
    pub(crate) const fn uses_curved_mesh(self) -> bool {
        self.is_genie()
    }

    /// Kinds whose backdrop, when they have one, is a copy of the screen at `backdrop_rect` alone,
    /// taken before the window came up under the overlay: an activation, an app opening from the
    /// Dock, and a minimized window with no picture of it, restored under that copy.
    pub(crate) const fn backdrop_is_screen_copy(self) -> bool {
        matches!(self, Self::ScaleActivate | Self::GenieRestore)
    }

    /// Goes into the Dock, or comes out of it.
    pub(crate) const fn is_genie(self) -> bool {
        matches!(self, Self::GenieMinimize | Self::GenieRestore)
    }
}

/// How opaque the Dock's glass sees an animation at `progress`.
///
/// A Genie goes into the Dock itself (or comes out of it), and its funnel seen again in the glass
/// behind the icons reads as a glitch. But the glass has to change along with what is around it:
/// with the window kept out altogether it cuts in there when a restore hands off to it, and with
/// the window kept in, a minimize leaves the Dock showing a window that is gone from behind it. So
/// the glass sees the window as it is on screen, gone by the time only the funnel is left. Every
/// other animation is seen as it is, as anything on the desktop is.
pub(crate) fn dock_glass_opacity(kind: AnimKind, progress: f32) -> f32 {
    let (from, to) = GENIE_LEAVES_GLASS;
    match kind {
        AnimKind::GenieMinimize => 1.0 - smoothstep(from, to, progress),
        AnimKind::GenieRestore => 1.0 - smoothstep(from, to, 1.0 - progress),
        _ => 1.0,
    }
}

/// Whether Pass 2 (the window mesh) contributes any visible alpha at `progress`.
pub(crate) fn anim_mesh_visible(kind: AnimKind, progress: f32, hold: Option<HoldWatch>) -> bool {
    if hold == Some(HoldWatch::Launch) {
        return false;
    }
    let p = progress.clamp(0.0, 1.0);
    match kind {
        AnimKind::ScaleActivate | AnimKind::ScaleOpen | AnimKind::GenieRestore => p > 0.0,
        AnimKind::ScaleClose => p < 1.0,
        AnimKind::GenieMinimize | AnimKind::ScaleMaximize | AnimKind::ScaleUnmaximize => true,
    }
}

/// Conservative screen bounds of non-transparent pixels drawn by `anim` (4 px pad for edge AA).
fn anim_painted_bounds(anim: &ActiveAnimation) -> Option<ScreenRect> {
    let mut bounds: Option<ScreenRect> = None;
    let mut include = |r: ScreenRect, pad: i32| {
        if r.is_empty() {
            return;
        }
        let padded = ScreenRect::new(r.x - pad, r.y - pad, r.width + pad * 2, r.height + pad * 2);
        bounds = Some(match bounds {
            None => padded,
            Some(acc) => union_screen_rects(acc, padded),
        });
    };
    if anim.backdrop_tex.is_some() {
        include(anim.backdrop_rect, 2);
    }
    if anim.hold.map(|h| h.watch) != Some(HoldWatch::Launch) {
        include(anim.src_rect, 4);
        include(anim.dst_rect, 4);
    }
    bounds
}

/// What the Dock's glass saw behind itself before a window came forward (`ScaleActivate`), from
/// its own capture, so without the Dock: drawn in the screen copy's hole under the glass.
#[derive(Clone)]
pub(crate) struct GlassPatch {
    pub(crate) tex: GpuTexture,
    /// Where it covers, in screen pixels.
    pub(crate) rect: ScreenRect,
}

pub(crate) struct ActiveAnimation {
    pub(crate) hwnd: isize,
    pub(crate) kind: AnimKind,
    pub(crate) started: bool,
    pub(crate) started_at: Instant,
    pub(crate) duration: Duration,
    pub(crate) monitor_bounds: ScreenRect,
    pub(crate) src_rect: ScreenRect,
    pub(crate) dst_rect: ScreenRect,
    pub(crate) primary_tex: GpuTexture,
    pub(crate) secondary_tex: Option<GpuTexture>,
    pub(crate) secondary_attached_at: Option<Instant>,
    pub(crate) backdrop_tex: Option<GpuTexture>,
    pub(crate) backdrop_rect: ScreenRect,
    /// Fills the backdrop's hole under the Dock's glass (`hole_rect`); `None` leaves it clear.
    pub(crate) glass_patch: Option<GlassPatch>,
    /// Optional Genie Restore handoff state machine (B4).
    pub(crate) activation: Option<ActivationToken>,
    pub(crate) on_restore: Option<Box<dyn FnOnce() + Send>>,
    pub(crate) restore_fired: bool,
    pub(crate) restore_signal: Option<Arc<AtomicU8>>,
    pub(crate) restore_confirmed_at: Option<Instant>,
    pub(crate) restore_confirmed_frames: u8,
    pub(crate) restore_ended_at: Option<Instant>,
    /// Provisional `ScaleClose` window (`40 ms`) for immediate 0 ms `EVENT_OBJECT_HIDE` handling.
    pub(crate) provisional_close_until: Option<Instant>,
    /// `true` when `worker_main` still needs to finalize `registry`/`cache` on close completion.
    pub(crate) needs_close_cleanup: bool,
    /// Where `dst_rect` is on its way to the icon's place, once that has moved (a genie going in).
    pub(crate) glide: Option<Glide>,
    /// Started from a caption-button click or a shortcut, before the app has acted: frame 0
    /// (the window as it is) is held over the window until it minimizes or goes away.
    pub(crate) hold: Option<Hold>,
}

/// How fast a genie's end goes after an icon that moves: there within some 150 ms, about as fast as
/// the Dock moves it.
const GLIDE_RATE: f32 = 50.0;

/// The end of a genie going after its icon, which moves as the pointer comes to the Dock or leaves
/// it: critically damped, so that the funnel bends there and never jumps or swings past.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Glide {
    at: [f32; 4],
    speed: [f32; 4],
    last: Instant,
}

impl Glide {
    fn new(from: ScreenRect, now: Instant) -> Self {
        let at = [from.x, from.y, from.width, from.height].map(|v| v as f32);
        Self { at, speed: [0.0; 4], last: now }
    }

    /// Where it is at `now`, on its way to `to`.
    fn step(&mut self, to: ScreenRect, now: Instant) -> ScreenRect {
        let dt = now.saturating_duration_since(self.last).as_secs_f32();
        self.last = now;
        let left = (-GLIDE_RATE * dt).exp();
        let to = [to.x, to.y, to.width, to.height].map(|v| v as f32);
        for ((at, speed), to) in self.at.iter_mut().zip(&mut self.speed).zip(to) {
            let off = *at - to;
            let push = (*speed + GLIDE_RATE * off) * dt;
            *at = to + (off + push) * left;
            *speed = (*speed - GLIDE_RATE * push) * left;
        }
        let [x, y, width, height] = self.at.map(|v| v.round() as i32);
        ScreenRect::new(x, y, width.max(1), height.max(1))
    }
}

/// What a held animation waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HoldWatch {
    /// A minimize (the animation is the genie).
    Minimize,
    /// A close: the window hides, cloaks or is destroyed (the animation is `ScaleClose`).
    Close,
    /// Either; the animation starts as the genie and becomes `ScaleClose` if the window closes.
    Either,
    /// An app opened from the Dock: a copy of the screen covers where its window will show,
    /// until the worker swaps in the window growing in (or the deadline passes).
    Launch,
    /// The window is maximized or restored under its picture (`ScaleMaximize`,
    /// `ScaleUnmaximize`), which goes there once it is.
    Zoom,
}

/// Frame 0 held over a window until it acts (see [`ActiveAnimation::hold`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Hold {
    pub(crate) watch: HoldWatch,
    /// The window's frame when the hold began: if it moves or resizes (maximize, drag) the
    /// hold is dropped at once so it never covers a change.
    pub(crate) bounds: ScreenRect,
    /// Dropped here if the window has done nothing (the click was not a minimize or close).
    pub(crate) deadline: Instant,
    /// Whether the window took input when the hold began. One that stops taking it has a
    /// question up ("save the changes?"), which the held picture must not cover.
    pub(crate) enabled: bool,
}

/// What a held window did since the last frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HoldOutcome {
    Wait,
    Minimized,
    Closed,
    Drop,
}

/// Decides a held animation's fate from the window's state.
pub(crate) fn hold_outcome(
    hold: &Hold,
    now: Instant,
    iconic: bool,
    gone: bool,
    asks: bool,
    bounds: Option<ScreenRect>,
) -> HoldOutcome {
    if hold.watch == HoldWatch::Launch {
        // The window it waits for is not on screen yet: only time ends it.
        return if now >= hold.deadline {
            HoldOutcome::Drop
        } else {
            HoldOutcome::Wait
        };
    }
    if iconic && hold.watch != HoldWatch::Close {
        return HoldOutcome::Minimized;
    }
    if gone && !iconic && hold.watch != HoldWatch::Minimize {
        return HoldOutcome::Closed;
    }
    // The window did the other thing (it closed while a minimize was awaited, or the
    // reverse), moved or resized, asks something, or did nothing in time: let it go.
    let moved = bounds.is_some_and(|b| b != hold.bounds);
    if iconic || gone || moved || asks || now >= hold.deadline {
        return HoldOutcome::Drop;
    }
    HoldOutcome::Wait
}

/// Lifecycle side-effects emitted by `OverlayRenderer::render_frame` back to `worker_main` (B4).
#[derive(Default)]
pub(crate) struct RenderFrameReport {
    pub(crate) fired_restores: Vec<isize>,
    /// Restored windows that just showed under the overlay: capture a fresh frame of each.
    pub(crate) confirmed_restores: Vec<isize>,
    pub(crate) completed_closes: Vec<isize>,
    /// Windows just maximized or restored under their picture.
    pub(crate) zoomed: Vec<isize>,
    /// The windows going into their Dock icons or coming out of them now.
    pub(crate) dock_icons: Vec<OnItsWay>,
}

/// Whether the fresh frame of a restored window has finished fading in, or waiting for it has
/// run out: `attached_at` is when it arrived. One that is `undrawn` has only its background to show
/// so far, and is waited for until the safety deadline.
fn restore_live_frame_settled(
    now: Instant,
    confirmed_at: Option<Instant>,
    attached_at: Option<Instant>,
    undrawn: bool,
) -> bool {
    match (confirmed_at, attached_at) {
        (_, Some(at)) => now.saturating_duration_since(at) >= RESTORE_LIVE_CROSSFADE,
        (Some(_), None) if undrawn => false,
        (Some(at), None) => now.saturating_duration_since(at) >= RESTORE_LIVE_WAIT,
        // Not shown yet: only the safety deadline can end it.
        (None, None) => true,
    }
}

/// Outcome of checking the live window during an active `ScaleMaximize` or `ScaleUnmaximize`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LiveScaleTarget {
    /// Keep animating toward `(dst, backdrop)` on the current monitor.
    Follow { dst: ScreenRect, backdrop: ScreenRect },
    /// The window disappeared, reversed its maximize state, or moved onto another monitor.
    Retire,
}

/// Computes the live target & backdrop rects for an in-flight `ScaleMaximize`/`ScaleUnmaximize`
/// so dragging a freshly unmaximized window retargets continuously instead of teleporting at end.
pub(crate) fn live_scale_transition_target(
    kind: AnimKind,
    monitor: ScreenRect,
    alive_visible: bool,
    zoomed: bool,
    live_bounds: Option<ScreenRect>,
) -> LiveScaleTarget {
    let expected_zoomed = kind == AnimKind::ScaleMaximize;
    if !alive_visible || zoomed != expected_zoomed {
        return LiveScaleTarget::Retire;
    }
    let Some(rc) = live_bounds.filter(|r| !r.is_empty()) else {
        return LiveScaleTarget::Retire;
    };
    let cx = rc.x + rc.width / 2;
    let cy = rc.y + rc.height / 2;
    if !monitor.contains(cx, cy) {
        return LiveScaleTarget::Retire;
    }
    let backdrop = intersection(rc, monitor);
    LiveScaleTarget::Follow { dst: rc, backdrop }
}

/// Computes the `[0, 1]` texture blend between `primary_tex` and `secondary_tex`.
/// For `ScaleMaximize`/`ScaleUnmaximize`, delays blending past the launch phase and caps the
/// transition to a brisk `SCALE_CROSSFADE` window so mismatched layouts do not ghost across the
/// full animation while still landing 100% crisp `secondary_tex`.
fn compute_crossfade_mix(
    kind: AnimKind,
    progress: f32,
    has_secondary: bool,
    attached_at: Option<Instant>,
    now: Instant,
) -> f32 {
    if !has_secondary {
        return 0.0;
    }
    if matches!(kind, AnimKind::ScaleMaximize | AnimKind::ScaleUnmaximize) {
        let motion_mix = smoothstep(
            SCALE_CROSSFADE_MOTION_RANGE.0,
            SCALE_CROSSFADE_MOTION_RANGE.1,
            progress,
        );
        return match attached_at {
            Some(at) => {
                let dt = now.saturating_duration_since(at).as_secs_f32();
                smoothstep(0.0, SCALE_CROSSFADE.as_secs_f32(), dt).min(motion_mix)
            }
            None => motion_mix,
        };
    }
    match attached_at {
        Some(at) => {
            let dt = now.saturating_duration_since(at).as_secs_f32();
            smoothstep(0.0, RESTORE_LIVE_CROSSFADE.as_secs_f32(), dt)
        }
        None => smoothstep(0.15, 0.85, progress),
    }
}

/// Whether a finished (`progress >= 1.0`) `ScaleMaximize`/`ScaleUnmaximize` can retire without
/// popping: if `LiveSecondary` arrived near the end, holds up to `SCALE_CROSSFADE` so the blend
/// reaches 1.0 before the overlay hides; never stalls if no secondary texture arrived.
fn should_retire_scale_transition(
    progress: f32,
    started_at: Instant,
    secondary_attached_at: Option<Instant>,
    now: Instant,
) -> bool {
    if progress < 1.0 {
        return false;
    }
    match secondary_attached_at {
        Some(at) => now.saturating_duration_since(at) >= SCALE_CROSSFADE,
        // The app may still be drawing itself at its new size under the picture.
        None => now.saturating_duration_since(started_at) >= SCALE_LIVE_WAIT,
    }
}

/// Pure decision helper for Genie Restore handoff completion (unit-tested deterministically).
fn should_retire_genie_restore(
    now: Instant,
    confirmed_at: Option<Instant>,
    confirmed_frames: u8,
    deadline: Instant,
) -> bool {
    if let Some(at) = confirmed_at {
        now.saturating_duration_since(at) >= RESTORE_MIN_POST_CONFIRM_HOLD
            && confirmed_frames >= RESTORE_MIN_POST_CONFIRM_FRAMES
    } else {
        now >= deadline
    }
}

#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct AnimParamsCb {
    viewport: [f32; 4],
    src_rect: [f32; 4],
    dst_rect: [f32; 4],
    uv_bounds: [f32; 4],
    params0: [f32; 4],
    params1: [f32; 4],
    backdrop_rect: [f32; 4],
    extra: [f32; 4],
    /// x, y, w, h (screen px) where the backdrop is not drawn; w = 0: nowhere.
    hole_rect: [f32; 4],
    /// x, y, w, h (screen px) the glass patch covers inside the hole; w = 0: none.
    patch_rect: [f32; 4],
    /// u_min, v_min, u_max, v_max of `tex_backdrop` covered by `backdrop_rect`.
    backdrop_uv: [f32; 4],
}

const _: () = assert!(size_of::<AnimParamsCb>() == 176);

/// Maps `backdrop_rect` into `tex_backdrop`'s normalized UV space:
/// - `ScaleActivate` (including `HoldWatch::Launch`) and `GenieRestore` (a screen copy, see
///   [`AnimKind::backdrop_is_screen_copy`]): `tex_backdrop` covers `backdrop_rect` alone.
/// - `ScaleOpen` / `ScaleMaximize`: `tex_backdrop` covers `monitor_bounds`, so normalizing against
///   `monitor_bounds` keeps the backdrop pixel-locked even when `overlay_bounds` spans two monitors.
fn backdrop_uv_bounds(
    kind: AnimKind,
    backdrop_rect: ScreenRect,
    monitor_bounds: ScreenRect,
) -> [f32; 4] {
    if kind.backdrop_is_screen_copy() || monitor_bounds.width <= 0 || monitor_bounds.height <= 0 {
        return [0.0, 0.0, 1.0, 1.0];
    }
    let mw = monitor_bounds.width as f32;
    let mh = monitor_bounds.height as f32;
    let u0 = ((backdrop_rect.x - monitor_bounds.x) as f32 / mw).clamp(0.0, 1.0);
    let v0 = ((backdrop_rect.y - monitor_bounds.y) as f32 / mh).clamp(0.0, 1.0);
    let u1 = ((backdrop_rect.right() - monitor_bounds.x) as f32 / mw).clamp(0.0, 1.0);
    let v1 = ((backdrop_rect.bottom() - monitor_bounds.y) as f32 / mh).clamp(0.0, 1.0);
    [u0, v0, u1, v1]
}

/// Margin kept clear of a screen copy around the Dock's glass (its edge and shadow).
const SHELL_GLASS_MARGIN: i32 = 6;

/// The part of a screen copy left out under a Dock's glass: the glass and its margin.
fn glass_hole(glass: ScreenRect) -> Option<ScreenRect> {
    (!glass.is_empty()).then(|| {
        ScreenRect::new(
            glass.x - SHELL_GLASS_MARGIN,
            glass.y - SHELL_GLASS_MARGIN,
            glass.width + 2 * SHELL_GLASS_MARGIN,
            glass.height + 2 * SHELL_GLASS_MARGIN,
        )
    })
}

/// Which of the Docks' glasses a screen copy at `copy` has in it (the most of), and the part of
/// the copy to leave out under it.
pub(crate) fn hole_in_copy(
    glasses: impl IntoIterator<Item = ScreenRect>,
    copy: ScreenRect,
) -> Option<(usize, ScreenRect)> {
    let shared = |hole: ScreenRect| {
        let part = intersection(hole, copy);
        i64::from(part.width.max(0)) * i64::from(part.height.max(0))
    };
    glasses
        .into_iter()
        .enumerate()
        .filter_map(|(at, glass)| Some((at, glass_hole(glass)?)))
        .filter(|&(_, hole)| shared(hole) > 0)
        .max_by_key(|&(_, hole)| shared(hole))
}

/// Scale an activation starts from: a maximized window moves less, as on macOS.
const ACTIVATE_START_SCALE: f32 = 0.935;
const ACTIVATE_START_SCALE_MAXIMIZED: f32 = 0.955;
/// Where the activation's scale is anchored, from the top: near the bottom edge, so the window
/// rises a little as it grows.
const ACTIVATE_ANCHOR_Y: f32 = 0.88;
/// Ease-out exponent of the activation (as in shader mode 5).
#[cfg(test)]
const ACTIVATE_EASE_POW: f32 = 3.4;

/// The rect an activation starts from (frame 0): the window scaled down about its bottom.
pub(crate) fn activate_start_rect(window: ScreenRect, maximized: bool) -> ScreenRect {
    let s0 = if maximized {
        ACTIVATE_START_SCALE_MAXIMIZED
    } else {
        ACTIVATE_START_SCALE
    };
    let (w, h) = (window.width as f32, window.height as f32);
    let side = (w * (1.0 - s0) * 0.5).round() as i32;
    ScreenRect::new(
        window.x + side,
        window.y + (h * (1.0 - s0) * ACTIVATE_ANCHOR_Y).round() as i32,
        window.width - 2 * side,
        (h * s0).round() as i32,
    )
}

/// Mirror of `scale_spring` in `shader.hlsl` (mode 4): critically-damped spring (`omega = 6.2`)
/// normalized to `[0, 1]`.
#[cfg(test)]
fn scale_spring(progress: f32) -> f32 {
    let p = progress.clamp(0.0, 1.0);
    const W: f32 = 6.2;
    let norm = 1.0 - (1.0 + W) * (-W).exp();
    (1.0 - (1.0 + W * p) * (-W * p).exp()) / norm
}

/// What shader mode 5 draws at `progress`: the window's rect (x, y, w, h) and its opacity.
#[cfg(test)]
fn activate_frame(progress: f32, start: ScreenRect, end: ScreenRect) -> ([f32; 4], f32) {
    let p = progress.clamp(0.0, 1.0);
    let e = 1.0 - (1.0 - p).powf(ACTIVATE_EASE_POW);
    let lerp = |a: i32, b: i32| a as f32 + (b - a) as f32 * e;
    (
        [
            lerp(start.x, end.x),
            lerp(start.y, end.y),
            lerp(start.width, end.width),
            lerp(start.height, end.height),
        ],
        // Turns solid early, easing out by `ACTIVATE_SOLID_AT` of the way.
        {
            let solid = 1.0 - (p / ACTIVATE_SOLID_AT).min(1.0);
            1.0 - solid * solid
        },
    )
}

/// Mirror of `ACTIVATE_SOLID_AT` in `shader.hlsl`.
#[cfg(test)]
const ACTIVATE_SOLID_AT: f32 = 0.35;

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Writes a genie diagnostic line to `capture.log` (never from unit tests).
/// How a motion that ended went, for the log and for `mako-ctl status`.
fn log_frames(line: &str) {
    crate::control::note_window_frames(line);
    genie_log(line);
}

fn genie_log(line: &str) {
    // Tests print it instead of writing to the user's log.
    if cfg!(test) {
        eprintln!("{line}");
    } else {
        crate::probe_dwm_visual::capture_log(line);
    }
}

/// Where the Dock genie lands, the way the macOS Dock places it: a square tile as tall as the
/// icon slot, centred on it, holding a thumbnail of the window at the window's own aspect ratio
/// in a 120/128 box, pulled in by a 1–3 px inset. Returns `[x, y, w, h]`.
pub(crate) fn mac_genie_target(icon: ScreenRect, window: ScreenRect) -> [f32; 4] {
    let side = icon.height.max(1) as f32;
    let tile_x = icon.x as f32 + (icon.width.max(1) as f32 - side) * 0.5;
    let tile_y = icon.y as f32;
    let inset = if side > 127.0 {
        3.0
    } else if side > 47.0 {
        2.0
    } else {
        1.0
    };
    let (ww, wh) = (window.width.max(1) as f32, window.height.max(1) as f32);
    let (bx0, by0, bx1, by1) = if ww >= wh {
        let hh = 120.0 * wh / ww;
        (4.0, 64.0 - hh * 0.5, 124.0, 64.0 + hh * 0.5)
    } else {
        let bw = 120.0 * ww / wh;
        (64.0 - bw * 0.5, 4.0, 64.0 + bw * 0.5, 124.0)
    };
    let k = side / 128.0;
    let x0 = tile_x + bx0 * k + inset;
    let y0 = tile_y + by0 * k - inset;
    let x1 = tile_x + bx1 * k - inset;
    let y1 = tile_y + by1 * k + inset;
    [x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0)]
}

/// Computes the exact Dock icon spout entry Y coordinate for the 2-stage Apple Genie funnel.
pub(crate) fn compute_genie_entry_y(dst: ScreenRect) -> f32 {
    dst.y as f32 + dst.height.max(1) as f32 * 0.25
}

/// GPU pipeline shared by both on-screen overlay rendering and headless unit tests.
pub(crate) struct GpuAnimPipeline {
    backdrop_vs: ID3D11VertexShader,
    backdrop_ps: ID3D11PixelShader,
    mesh_vs: ID3D11VertexShader,
    mesh_ps: ID3D11PixelShader,
    input_layout: ID3D11InputLayout,
    mesh_vb: ID3D11Buffer,
    mesh_ib: ID3D11Buffer,
    quad_vb: ID3D11Buffer,
    cb: ID3D11Buffer,
    blend_premul: ID3D11BlendState,
    sampler: ID3D11SamplerState,
    sampler_linear: ID3D11SamplerState,
    rasterizer: ID3D11RasterizerState,
    /// Each Dock's glass on screen, kept clear of screen copies (`hole_rect`).
    pub(crate) shell_glass: Vec<ScreenRect>,
}

impl GpuAnimPipeline {
    pub(crate) fn new(device: &ID3D11Device) -> windows::core::Result<Self> {
        let bvs_blob = compile_source(SHADER_HLSL, s!("win_anim.hlsl"), s!("backdrop_vs"), s!("vs_4_0"))?;
        let bps_blob = compile_source(SHADER_HLSL, s!("win_anim.hlsl"), s!("backdrop_ps"), s!("ps_4_0"))?;
        let mvs_blob = compile_source(SHADER_HLSL, s!("win_anim.hlsl"), s!("mesh_vs"), s!("vs_4_0"))?;
        let mps_blob = compile_source(SHADER_HLSL, s!("win_anim.hlsl"), s!("mesh_ps"), s!("ps_4_0"))?;

        let (mut backdrop_vs, mut backdrop_ps, mut mesh_vs, mut mesh_ps) = (None, None, None, None);
        let mut input_layout = None;
        let layout_desc = [D3D11_INPUT_ELEMENT_DESC {
            SemanticName: s!("TEXCOORD"),
            SemanticIndex: 0,
            Format: DXGI_FORMAT_R32G32_FLOAT,
            InputSlot: 0,
            AlignedByteOffset: 0,
            InputSlotClass: D3D11_INPUT_PER_VERTEX_DATA,
            InstanceDataStepRate: 0,
        }];

        // Static 64x64 grid allocated once in VRAM (`D3D11_USAGE_IMMUTABLE`).
        let mut verts = Vec::with_capacity(GRID_VERTS);
        for iy in 0..=GRID_DIVS {
            let v = iy as f32 / GRID_DIVS as f32;
            for ix in 0..=GRID_DIVS {
                let u = ix as f32 / GRID_DIVS as f32;
                verts.push([u, v]);
            }
        }
        let mut indices = Vec::with_capacity(GRID_INDICES);
        let stride = (GRID_DIVS + 1) as u16;
        for iy in 0..GRID_DIVS as u16 {
            for ix in 0..GRID_DIVS as u16 {
                let i0 = iy * stride + ix;
                let i1 = i0 + 1;
                let i2 = i0 + stride;
                let i3 = i2 + 1;
                indices.extend_from_slice(&[i0, i1, i2, i2, i1, i3]);
            }
        }

        // 4-vertex strip for flat `Scale*` animations (2 triangles instead of 8,192).
        let quad_verts: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];

        let (mut mesh_vb, mut mesh_ib, mut quad_vb, mut cb) = (None, None, None, None);
        let (mut blend_premul, mut sampler, mut sampler_linear, mut rasterizer) =
            (None, None, None, None);

        // SAFETY: All descriptors and static vertex/index buffers are valid for device creation.
        unsafe {
            device.CreateVertexShader(blob_bytes(&bvs_blob), None, Some(&mut backdrop_vs))?;
            device.CreatePixelShader(blob_bytes(&bps_blob), None, Some(&mut backdrop_ps))?;
            device.CreateVertexShader(blob_bytes(&mvs_blob), None, Some(&mut mesh_vs))?;
            device.CreatePixelShader(blob_bytes(&mps_blob), None, Some(&mut mesh_ps))?;
            device.CreateInputLayout(&layout_desc, blob_bytes(&mvs_blob), Some(&mut input_layout))?;

            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: (verts.len() * size_of::<[f32; 2]>()) as u32,
                    Usage: D3D11_USAGE_IMMUTABLE,
                    BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
                    ..Default::default()
                },
                Some(&D3D11_SUBRESOURCE_DATA {
                    pSysMem: verts.as_ptr().cast(),
                    ..Default::default()
                }),
                Some(&mut mesh_vb),
            )?;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: (indices.len() * size_of::<u16>()) as u32,
                    Usage: D3D11_USAGE_IMMUTABLE,
                    BindFlags: D3D11_BIND_INDEX_BUFFER.0 as u32,
                    ..Default::default()
                },
                Some(&D3D11_SUBRESOURCE_DATA {
                    pSysMem: indices.as_ptr().cast(),
                    ..Default::default()
                }),
                Some(&mut mesh_ib),
            )?;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: (quad_verts.len() * size_of::<[f32; 2]>()) as u32,
                    Usage: D3D11_USAGE_IMMUTABLE,
                    BindFlags: D3D11_BIND_VERTEX_BUFFER.0 as u32,
                    ..Default::default()
                },
                Some(&D3D11_SUBRESOURCE_DATA {
                    pSysMem: quad_verts.as_ptr().cast(),
                    ..Default::default()
                }),
                Some(&mut quad_vb),
            )?;
            device.CreateBuffer(
                &D3D11_BUFFER_DESC {
                    ByteWidth: size_of::<AnimParamsCb>() as u32,
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut cb),
            )?;

            // Premultiplied alpha blend state matching `DXGI_ALPHA_MODE_PREMULTIPLIED` (B5).
            let mut blend_desc = D3D11_BLEND_DESC::default();
            blend_desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
                BlendEnable: true.into(),
                SrcBlend: D3D11_BLEND_ONE,
                DestBlend: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOp: D3D11_BLEND_OP_ADD,
                SrcBlendAlpha: D3D11_BLEND_ONE,
                DestBlendAlpha: D3D11_BLEND_INV_SRC_ALPHA,
                BlendOpAlpha: D3D11_BLEND_OP_ADD,
                RenderTargetWriteMask: D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8,
            };
            device.CreateBlendState(&blend_desc, Some(&mut blend_premul))?;

            // 8x Anisotropic trilinear mipmap sampler eliminates text shimmer in pinched Genie neck.
            let samp_desc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_ANISOTROPIC,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MaxAnisotropy: 8,
                MinLOD: 0.0,
                MaxLOD: f32::MAX,
                ..Default::default()
            };
            device.CreateSamplerState(&samp_desc, Some(&mut sampler))?;

            // Lightweight linear sampler for flat `Scale*` quads and backdrops.
            let linear_desc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MaxAnisotropy: 1,
                MinLOD: 0.0,
                MaxLOD: f32::MAX,
                ..Default::default()
            };
            device.CreateSamplerState(&linear_desc, Some(&mut sampler_linear))?;

            let rast_desc = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                DepthClipEnable: true.into(),
                ..Default::default()
            };
            device.CreateRasterizerState(&rast_desc, Some(&mut rasterizer))?;
        }

        Ok(Self {
            backdrop_vs: backdrop_vs.ok_or(E_FAIL)?,
            backdrop_ps: backdrop_ps.ok_or(E_FAIL)?,
            mesh_vs: mesh_vs.ok_or(E_FAIL)?,
            mesh_ps: mesh_ps.ok_or(E_FAIL)?,
            input_layout: input_layout.ok_or(E_FAIL)?,
            mesh_vb: mesh_vb.ok_or(E_FAIL)?,
            mesh_ib: mesh_ib.ok_or(E_FAIL)?,
            quad_vb: quad_vb.ok_or(E_FAIL)?,
            cb: cb.ok_or(E_FAIL)?,
            blend_premul: blend_premul.ok_or(E_FAIL)?,
            sampler: sampler.ok_or(E_FAIL)?,
            sampler_linear: sampler_linear.ok_or(E_FAIL)?,
            rasterizer: rasterizer.ok_or(E_FAIL)?,
            shell_glass: Vec::new(),
        })
    }

    /// Draws `anim` as it is on screen at `progress`.
    pub(crate) fn draw_animation(
        &self,
        context: &ID3D11DeviceContext,
        rtv: &ID3D11RenderTargetView,
        overlay_bounds: ScreenRect,
        anim: &ActiveAnimation,
        progress: f32,
        now: Instant,
    ) {
        self.draw(context, rtv, overlay_bounds, anim, (progress, 1.0), now);
    }

    /// Draws `anim` as the Dock's glass sees it at `progress` (`dock_glass_opacity`).
    pub(crate) fn draw_for_dock_glass(
        &self,
        context: &ID3D11DeviceContext,
        rtv: &ID3D11RenderTargetView,
        overlay_bounds: ScreenRect,
        anim: &ActiveAnimation,
        progress: f32,
        now: Instant,
    ) {
        let opacity = dock_glass_opacity(anim.kind, progress);
        if opacity > 0.0 {
            self.draw(context, rtv, overlay_bounds, anim, (progress, opacity), now);
        }
    }

    fn draw(
        &self,
        context: &ID3D11DeviceContext,
        rtv: &ID3D11RenderTargetView,
        overlay_bounds: ScreenRect,
        anim: &ActiveAnimation,
        (progress, opacity): (f32, f32),
        now: Instant,
    ) {
        let draw_backdrop = anim.backdrop_tex.is_some() && !anim.backdrop_rect.is_empty();
        let draw_mesh = anim_mesh_visible(anim.kind, progress, anim.hold.map(|h| h.watch));
        if !draw_backdrop && !draw_mesh {
            return;
        }

        let w = overlay_bounds.width.max(1) as f32;
        let h = overlay_bounds.height.max(1) as f32;
        let entry_y = compute_genie_entry_y(anim.dst_rect);

        // When the backdrop was taken from DWM's Dock-free capture (`CaptureSource::snapshot_rect`),
        // `glass_patch` points at the same texture over `backdrop_rect`: skip punching a hole.
        let backdrop_already_dock_free = anim.glass_patch.as_ref().is_some_and(|p| {
            p.rect == anim.backdrop_rect
                && anim.backdrop_tex.as_ref().is_some_and(|bg| bg.srv == p.tex.srv)
        });

        // The mesh spans the whole texture, edge to edge. Pulling the UVs in by half a texel
        // (as a clamp guard) shifts every sample by up to half a texel toward the centre, which
        // blurs a window drawn at its own size more and more toward its edges; the sampler
        // already clamps, so the edges need no guard.
        let crossfade_mix = compute_crossfade_mix(
            anim.kind,
            progress,
            anim.secondary_tex.is_some(),
            anim.secondary_attached_at,
            now,
        );

        let cb_data = AnimParamsCb {
            viewport: [overlay_bounds.x as f32, overlay_bounds.y as f32, w, h],
            src_rect: [
                anim.src_rect.x as f32,
                anim.src_rect.y as f32,
                anim.src_rect.width.max(1) as f32,
                anim.src_rect.height.max(1) as f32,
            ],
            dst_rect: if anim.kind.is_genie() {
                mac_genie_target(anim.dst_rect, anim.src_rect)
            } else {
                [
                    anim.dst_rect.x as f32,
                    anim.dst_rect.y as f32,
                    anim.dst_rect.width.max(1) as f32,
                    anim.dst_rect.height.max(1) as f32,
                ]
            },
            uv_bounds: [0.0, 0.0, 1.0, 1.0],
            params0: [progress.clamp(0.0, 1.0), anim.kind.shader_mode(), opacity, entry_y],
            params1: [
                crossfade_mix,
                if anim.secondary_tex.is_some() { 1.0 } else { 0.0 },
                0.0,
                0.0,
            ],
            backdrop_rect: [
                anim.backdrop_rect.x as f32,
                anim.backdrop_rect.y as f32,
                anim.backdrop_rect.width.max(0) as f32,
                anim.backdrop_rect.height.max(0) as f32,
            ],
            extra: [1.0 / w, 1.0 / h, 0.0, 0.0],
            // A screen copy has the Dock in it, which sits above the overlay: drawn there, the
            // Dock's glass (which sees the overlay) would show a copy of the Dock behind itself.
            // Left out, it sees what is really behind it.
            hole_rect: if backdrop_already_dock_free {
                [0.0; 4]
            } else {
                match hole_in_copy(self.shell_glass.iter().copied(), anim.backdrop_rect) {
                    Some((_, h)) if anim.kind.backdrop_is_screen_copy() => {
                        [h.x as f32, h.y as f32, h.width as f32, h.height as f32]
                    }
                    _ => [0.0; 4],
                }
            },
            // The hole shows what the glass saw there before, when it was copied in time.
            patch_rect: if backdrop_already_dock_free {
                [0.0; 4]
            } else {
                match &anim.glass_patch {
                    Some(p) if anim.kind.backdrop_is_screen_copy() && !p.rect.is_empty() => [
                        p.rect.x as f32,
                        p.rect.y as f32,
                        p.rect.width as f32,
                        p.rect.height as f32,
                    ],
                    _ => [0.0; 4],
                }
            },
            backdrop_uv: backdrop_uv_bounds(anim.kind, anim.backdrop_rect, anim.monitor_bounds),
        };

        let vp = D3D11_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: w,
            Height: h,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };

        // SAFETY: Single-threaded D3D11 context owned by `mako-win-anim`; zero heap allocations.
        unsafe {
            context.UpdateSubresource(
                &self.cb,
                0,
                None,
                (&raw const cb_data).cast::<c_void>(),
                0,
                0,
            );
            context.RSSetViewports(Some(&[vp]));
            context.RSSetState(&self.rasterizer);
            context.OMSetRenderTargets(Some(&[Some(rtv.clone())]), None);
            context.OMSetBlendState(&self.blend_premul, None, 0xFFFF_FFFF);

            // Pass 1 (Open / Maximize / Activate): opaque backdrop patch behind the animating window.
            if let Some(bg) = &anim.backdrop_tex
                && !anim.backdrop_rect.is_empty()
            {
                context.PSSetSamplers(0, Some(&[Some(self.sampler_linear.clone())]));
                context.IASetInputLayout(None);
                context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
                context.VSSetShader(&self.backdrop_vs, None);
                context.PSSetShader(&self.backdrop_ps, None);
                context.VSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
                // The pixel shader reads `hole_rect`.
                context.PSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
                context.PSSetShaderResources(
                    2,
                    Some(&[
                        Some(bg.srv.clone()),
                        (!backdrop_already_dock_free)
                            .then(|| anim.glass_patch.as_ref().map(|p| p.tex.srv.clone()))
                            .flatten(),
                    ]),
                );
                context.Draw(4, 0);
            }

            // Pass 2: 64x64 curved mesh for Genie, or a 2-triangle quad with linear filtering for
            // flat `Scale*` animations (skipped completely when alpha == 0, e.g. `HoldWatch::Launch`).
            if draw_mesh {
                let stride = size_of::<[f32; 2]>() as u32;
                let offset = 0u32;
                let curved = anim.kind.uses_curved_mesh();
                context.IASetInputLayout(&self.input_layout);
                context.VSSetShader(&self.mesh_vs, None);
                context.PSSetShader(&self.mesh_ps, None);
                context.VSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
                context.PSSetConstantBuffers(0, Some(&[Some(self.cb.clone())]));
                context.PSSetShaderResources(
                    0,
                    Some(&[
                        Some(anim.primary_tex.srv.clone()),
                        anim.secondary_tex.as_ref().map(|t| t.srv.clone()),
                    ]),
                );
                if curved {
                    context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
                    context.IASetVertexBuffers(
                        0,
                        1,
                        Some(&Some(self.mesh_vb.clone())),
                        Some(&stride),
                        Some(&offset),
                    );
                    context.IASetIndexBuffer(&self.mesh_ib, DXGI_FORMAT_R16_UINT, 0);
                    context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
                    context.DrawIndexed(GRID_INDICES as u32, 0, 0);
                } else {
                    context.PSSetSamplers(0, Some(&[Some(self.sampler_linear.clone())]));
                    context.IASetVertexBuffers(
                        0,
                        1,
                        Some(&Some(self.quad_vb.clone())),
                        Some(&stride),
                        Some(&offset),
                    );
                    context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
                    context.Draw(4, 0);
                }
            }

            context.PSSetShaderResources(0, Some(&[None, None, None, None]));
            context.OMSetRenderTargets(None, None);
        }
    }
}

/// How long the glass is shown a window still: past the rebuild of its capture's visual, which the
/// switch asks for and takes some 120 ms; the feed's end waits for that where it takes longer.
const STILL_FOR: Duration = Duration::from_millis(160);

/// Manages the dedicated click-through DirectComposition overlay window and active animations.
pub(crate) struct OverlayRenderer {
    dcomp: DCompAlone,
    pipeline: GpuAnimPipeline,
    gpu_event_query: Option<ID3D11Query>,
    overlay_hwnd: HWND,
    /// The Docks on screen, in the order of the pipeline's `shell_glass`.
    docks: Vec<DockPlace>,
    surface: Option<DCompWindowSurface>,
    /// Cached RTV for `surface`'s backbuffer (dropped before `ResizeBuffers` / surface release).
    surface_rtv: Option<ID3D11RenderTargetView>,
    surface_bounds: ScreenRect,
    visible: bool,
    /// `true` when the last presented frame contained only static holds (`anim.hold.is_some()`)
    /// and nothing affecting its appearance has changed since.
    last_present_static: bool,
    /// When it was last hidden: a screen copy taken right after could still have it in.
    hidden_at: Option<Instant>,
    idle_since: Option<Instant>,
    anims: [Option<ActiveAnimation>; MAX_CONCURRENT_ANIMS],
    /// The captures behind the shell's glass (`GlassCaptures`). The overlay stays out of them
    /// (`set_glass_captures`).
    glass_captures: Vec<CaptureSource>,
    /// Hands each frame to that capture instead, as it is drawn.
    glass_feed: GlassFeed,
    /// Until when the glass is shown a still window instead (`show_still_to_glass`).
    still_until: Option<Instant>,
    /// The window last seen back on screen with nothing drawn in it (`wait_until_drawn`).
    undrawn: Option<isize>,
    /// The close drawn ahead for a window that may be about to go by itself (`arm_close`). While
    /// there is one the overlay is on screen with no opacity, and no animation is on.
    armed: Option<ActiveAnimation>,
}

/// The screen copy held for an app opening from the Dock (`take_launch_cover`).
pub(crate) struct LaunchCover {
    pub(crate) screen: GpuTexture,
    /// Where it covers.
    pub(crate) rect: ScreenRect,
    /// The overlay's monitor.
    pub(crate) monitor: ScreenRect,
    /// What the Dock's glass saw under itself before (`GlassPatch`).
    pub(crate) glass_patch: Option<GlassPatch>,
}

impl OverlayRenderer {
    pub(crate) fn new() -> Option<Self> {
        let dcomp = DCompAlone::new()?;
        let pipeline = GpuAnimPipeline::new(dcomp.device()).ok()?;
        let overlay_hwnd = create_overlay_window()?;
        let mut query = None;
        let qdesc = D3D11_QUERY_DESC {
            Query: D3D11_QUERY_EVENT,
            MiscFlags: 0,
        };
        // SAFETY: Allocates one reusable GPU completion event query for `present_frame_zero_and_flush`.
        let _ = unsafe { dcomp.device().CreateQuery(&qdesc, Some(&mut query)) };
        Some(Self {
            dcomp,
            pipeline,
            gpu_event_query: query,
            overlay_hwnd,
            docks: Vec::new(),
            surface: None,
            surface_rtv: None,
            surface_bounds: ScreenRect::default(),
            visible: false,
            last_present_static: false,
            armed: None,
            hidden_at: None,
            idle_since: None,
            anims: std::array::from_fn(|_| None),
            glass_captures: Vec::new(),
            glass_feed: GlassFeed::new(),
            still_until: None,
            undrawn: None,
        })
    }

    /// The captures behind the shell's glass, on every display. The overlay is left out of them
    /// for good (DWM's shared visual would take it in only when rebuilt, each rebuild stalling
    /// the glass): its frames reach the glass through `glass_feed` as they are drawn.
    pub(crate) fn set_glass_captures(&mut self, sources: Vec<CaptureSource>) {
        let changed = sources.len() != self.glass_captures.len()
            || sources
                .iter()
                .zip(&self.glass_captures)
                .any(|(a, b)| !a.same_as(b));
        for source in &sources {
            if !self.glass_captures.iter().any(|known| known.same_as(source)) {
                source.set_transient_excluded(&[self.overlay_hwnd.0 as isize], Duration::ZERO);
            }
        }
        self.glass_feed.keep_only(&sources);
        self.glass_captures = sources;
        if changed {
            self.last_present_static = false;
        }
    }

    /// Active desktop glass captures (used to take GPU-only snapshots without GDI `BitBlt`).
    pub(crate) fn glass_captures(&self) -> &[CaptureSource] {
        &self.glass_captures
    }

    /// Where the overlay's surface is on screen.
    pub(crate) fn surface_bounds(&self) -> ScreenRect {
        self.surface_bounds
    }

    /// Where a screen copy at `copy` is left out under a Dock's glass now (`hole_rect`), if
    /// anywhere, and the capture that glass is drawn from.
    pub(crate) fn shell_glass_hole(
        &self,
        copy: ScreenRect,
    ) -> Option<(ScreenRect, Option<&CaptureSource>)> {
        let (at, hole) = hole_in_copy(self.pipeline.shell_glass.iter().copied(), copy)?;
        Some((hole, self.docks.get(at)?.capture.as_ref()))
    }

    pub(crate) fn dcomp(&self) -> &DCompAlone {
        &self.dcomp
    }

    pub(crate) fn overlay_hwnd(&self) -> HWND {
        self.overlay_hwnd
    }

    /// Where each Dock and its glass are now (see `hole_rect`). While the overlay is up it also
    /// keeps every place a glass has been since (`held_glass`).
    pub(crate) fn set_docks(&mut self, docks: Vec<DockPlace>) {
        let glasses: Vec<ScreenRect> = docks
            .iter()
            .map(|dock| {
                let held = self
                    .docks
                    .iter()
                    .position(|known| known.hwnd == dock.hwnd && known.display == dock.display)
                    .and_then(|at| self.pipeline.shell_glass.get(at).copied())
                    .unwrap_or_default();
                held_glass(self.visible, held, dock.glass)
            })
            .collect();
        if self.pipeline.shell_glass != glasses {
            self.last_present_static = false;
        }
        self.pipeline.shell_glass = glasses;
        self.docks = docks;
    }

    pub(crate) fn has_active(&self) -> bool {
        self.anims.iter().any(Option::is_some)
    }

    pub(crate) fn has_active_for(&self, hwnd: isize) -> bool {
        self.anims.iter().flatten().any(|a| a.hwnd == hwnd)
    }

    /// Swaps in a newer picture of what is behind an animating window.
    pub(crate) fn set_backdrop_for(&mut self, hwnd: isize, kind: AnimKind, tex: GpuTexture) {
        for anim in self.anims.iter_mut().flatten() {
            if anim.hwnd == hwnd && anim.kind == kind {
                anim.backdrop_tex = Some(tex.clone());
                self.last_present_static = false;
            }
        }
    }

    /// The windows with an animation of `kind` on now.
    pub(crate) fn hwnds_of_kind(&self, kind: AnimKind) -> impl Iterator<Item = isize> + '_ {
        self.anims.iter().flatten().filter(move |a| a.kind == kind).map(|a| a.hwnd)
    }

    pub(crate) fn has_active_kind_for(&self, hwnd: isize, kind: AnimKind) -> bool {
        self.anims
            .iter()
            .flatten()
            .any(|a| a.hwnd == hwnd && a.kind == kind)
    }

    /// Cancels any active animation of `kind` for `hwnd` (e.g. an in-flight `ScaleUnmaximize` when
    /// the user snaps the window right back to maximized).
    pub(crate) fn cancel_kind_for(&mut self, hwnd: isize, kind: AnimKind) -> bool {
        let mut cancelled = false;
        for slot in &mut self.anims {
            if slot.as_ref().is_some_and(|a| a.hwnd == hwnd && a.kind == kind) {
                *slot = None;
                cancelled = true;
            }
        }
        if cancelled {
            self.last_present_static = false;
        }
        // Nothing may come after it (the window is minimized by then, or full screen).
        if cancelled && !self.has_active() {
            self.hide_overlay();
        }
        cancelled
    }

    /// B5: Promotes an already-running provisional `ScaleClose` when `EVENT_OBJECT_DESTROY` arrives,
    /// marking `needs_close_cleanup = false` so `Destroy` cleans `registry`/`cache` once with zero double-pop.
    pub(crate) fn promote_provisional_close(&mut self, hwnd: isize) -> bool {
        for anim in self.anims.iter_mut().flatten() {
            if anim.hwnd == hwnd && anim.kind == AnimKind::ScaleClose {
                anim.provisional_close_until = None;
                anim.needs_close_cleanup = false;
                return true;
            }
        }
        false
    }

    /// B8: Cancels a provisional `ScaleClose` (e.g. Virtual Desktop `Cloaked` or re-`Show`)
    /// and IMMEDIATELY hides the overlay if no other animations remain so no ghost frame freezes.
    pub(crate) fn cancel_provisional_close(&mut self, hwnd: isize) -> bool {
        let mut cancelled = false;
        for slot in &mut self.anims {
            if slot.as_ref().is_some_and(|a| {
                a.hwnd == hwnd
                    && a.kind == AnimKind::ScaleClose
                    && a.provisional_close_until.is_some()
            }) {
                *slot = None;
                cancelled = true;
            }
        }
        if cancelled {
            self.last_present_static = false;
        }
        if cancelled && !self.has_active() {
            self.hide_overlay();
        }
        cancelled
    }

    /// Takes the screen copy held over where `raw` is to show (an app opening from the Dock, a
    /// minimized window restored under it), leaving the overlay up so the caller can put its
    /// animation in its place without a gap. Another window's cover stays.
    pub(crate) fn take_launch_cover(&mut self, raw: isize) -> Option<LaunchCover> {
        let slot = self.anims.iter_mut().find(|slot| {
            slot.as_ref().is_some_and(|a| {
                a.hwnd == raw && a.hold.is_some_and(|h| h.watch == HoldWatch::Launch)
            })
        })?;
        let anim = slot.take()?;
        self.last_present_static = false;
        Some(LaunchCover {
            screen: anim.backdrop_tex?,
            rect: anim.backdrop_rect,
            monitor: anim.monitor_bounds,
            glass_patch: anim.glass_patch,
        })
    }

    /// Whether a launch cover is up.
    pub(crate) fn has_launch_cover(&self) -> bool {
        self.anims
            .iter()
            .flatten()
            .any(|a| a.hold.is_some_and(|h| h.watch == HoldWatch::Launch))
    }

    /// Hides the overlay if nothing is left on it.
    pub(crate) fn hide_if_idle(&mut self) {
        if !self.has_active() {
            self.hide_overlay();
        }
    }

    /// Takes the overlay off screen before a GDI copy of the screen, which would otherwise have
    /// it in. Returns `false`, leaving it up, while an animation is still on it.
    pub(crate) fn ready_for_screen_copy(&mut self) -> bool {
        if self.has_active() {
            return false;
        }
        self.hide_overlay();
        if self.hidden_at.take().is_some_and(|at| at.elapsed() < HIDE_COMPOSED_AFTER) {
            // SAFETY: Waits for DWM to compose a frame without the overlay.
            let _ = unsafe { DwmFlush() };
        }
        true
    }

    /// Drops every `ScaleActivate` in progress (a newer activation replaces it; its window was
    /// already activated). Returns whether any was dropped.
    pub(crate) fn cancel_activations(&mut self) -> bool {
        let mut cancelled = false;
        for slot in &mut self.anims {
            if slot.as_ref().is_some_and(|a| a.kind == AnimKind::ScaleActivate) {
                *slot = None;
                cancelled = true;
            }
        }
        if cancelled {
            self.last_present_static = false;
        }
        if cancelled && !self.has_active() {
            self.hide_overlay();
        }
        cancelled
    }

    /// B2: Pre-warms the swapchain offscreen while `SW_HIDE` so `Alt+F4` / `Win+Down` / Electron
    /// titlebar actions incur zero cold-start latency. Guarded against mutating active surfaces.
    pub(crate) fn prewarm_surface(&mut self, bounds: ScreenRect) {
        if self.has_active() || self.visible || bounds.is_empty() {
            return;
        }
        if self.ensure_surface(bounds) {
            self.idle_since = Some(Instant::now());
        }
    }

    /// Hot-swaps `secondary_tex` onto an in-flight Maximize/Unmaximize morph so Frame 0 can
    /// start with 0 ms delay using `old_tex` and cross-fade seamlessly when `new_tex` arrives.
    pub(crate) fn attach_secondary_tex(&mut self, hwnd: isize, tex: GpuTexture, now: Instant) {
        for anim in self.anims.iter_mut().flatten() {
            if anim.hwnd == hwnd
                && matches!(
                    anim.kind,
                    AnimKind::ScaleMaximize
                        | AnimKind::ScaleUnmaximize
                        | AnimKind::GenieRestore
                        | AnimKind::ScaleActivate
                )
                && anim.secondary_tex.is_none()
            {
                anim.secondary_tex = Some(tex);
                anim.secondary_attached_at = Some(now);
                self.last_present_static = false;
                return;
            }
        }
    }

    /// Keeps the picture over `hwnd` until a drawn frame of it comes, within the safety deadline.
    /// `false`: it was waited for already.
    pub(crate) fn wait_until_drawn(&mut self, hwnd: isize) -> bool {
        self.undrawn.replace(hwnd) != Some(hwnd)
    }

    /// Whether `hwnd` was last seen with nothing drawn.
    pub(crate) fn is_undrawn(&self, hwnd: isize) -> bool {
        self.undrawn == Some(hwnd)
    }

    /// The picture that stands for `hwnd` on the overlay.
    pub(crate) fn picture_of(&self, hwnd: isize) -> Option<&GpuTexture> {
        self.anims.iter().flatten().find(|a| a.hwnd == hwnd).map(|a| &a.primary_tex)
    }

    /// Whether `hwnd` is in front already, under the animation that brings it there. `None`: there
    /// is no such animation.
    pub(crate) fn activation_confirmed(&self, hwnd: isize) -> Option<bool> {
        self.anims
            .iter()
            .flatten()
            .find(|a| a.hwnd == hwnd && a.kind == AnimKind::ScaleActivate)
            .map(|a| a.restore_confirmed_at.is_some())
    }

    pub(crate) fn idle_release_deadline(&self) -> Option<Instant> {
        if !self.has_active() && self.surface.is_some() {
            self.idle_since.map(|at| at + IDLE_SURFACE_RELEASE_DELAY)
        } else {
            None
        }
    }

    /// Draws the first frame of `anim`, the close of a window that may be about to go by itself
    /// (Ctrl+W on a browser's last tab), and leaves it on the overlay with no opacity. The window
    /// may well stay, with one tab less: nothing of this shows and nothing waits for it. If it
    /// goes, `reveal_close` has its picture in its place with a single call, where copying,
    /// drawing and presenting one only then leaves the screen without it for some frames.
    pub(crate) fn arm_close(&mut self, anim: ActiveAnimation) -> bool {
        if self.has_active() || anim.hold.is_none() {
            return false;
        }
        let bounds = anim.monitor_bounds;
        let up = self.armed.take().is_some() && self.visible && self.surface_bounds == bounds;
        if !up {
            self.hide_overlay();
        }
        let rtv = if self.ensure_surface(bounds) { self.surface_rtv.clone() } else { None };
        let Some(rtv) = rtv else {
            self.recover_from_surface_error();
            self.set_opacity(u8::MAX);
            return false;
        };
        // Not copied for the Dock's glass, which sees what shows.
        self.anims[0] = Some(anim);
        self.draw_anims(&rtv, &[0.0; MAX_CONCURRENT_ANIMS], Instant::now(), false);
        let anim = self.anims[0].take();
        drop(rtv);
        self.last_present_static = false;
        if self.surface.as_ref().is_none_or(|surface| surface.present_gpu().is_err()) {
            self.recover_from_surface_error();
            self.set_opacity(u8::MAX);
            return false;
        }
        self.idle_since = None;
        if !up {
            self.set_opacity(0);
            self.show_overlay_in_z_order(bounds);
            crate::title_strip::set_animation_over(None);
        }
        self.armed = anim;
        true
    }

    /// The window whose close is drawn ahead.
    pub(crate) fn armed(&self) -> Option<isize> {
        self.armed.as_ref().map(|anim| anim.hwnd)
    }

    /// Until when the close drawn ahead is kept.
    pub(crate) fn armed_deadline(&self) -> Option<Instant> {
        self.armed.as_ref()?.hold.map(|hold| hold.deadline)
    }

    /// Keeps the close drawn ahead for `hwnd` until `deadline`. `false`: there is none.
    pub(crate) fn keep_armed(&mut self, hwnd: isize, deadline: Instant) -> bool {
        match self.armed.as_mut().filter(|anim| anim.hwnd == hwnd).and_then(|anim| anim.hold.as_mut()) {
            Some(hold) => {
                hold.deadline = deadline;
                true
            }
            None => false,
        }
    }

    /// Looks at the window whose close is drawn ahead: `true` once it is gone from the screen. One
    /// that stayed, moved, was minimized or asks something is let go of.
    pub(crate) fn armed_window_went(&mut self, now: Instant) -> bool {
        let Some((raw, hold)) = self.armed.as_ref().and_then(|anim| Some((anim.hwnd, anim.hold?))) else {
            return false;
        };
        let hwnd = HWND(raw as *mut c_void);
        // SAFETY: Read-only state queries on a window that may be gone.
        let (alive, shown, iconic, enabled) = unsafe {
            (
                IsWindow(Some(hwnd)).as_bool(),
                IsWindowVisible(hwnd).as_bool(),
                IsIconic(hwnd).as_bool(),
                IsWindowEnabled(hwnd).as_bool(),
            )
        };
        let gone = !alive || !shown;
        // Only cloaked: it is on another virtual desktop, or its close is told of otherwise.
        if !gone && is_window_cloaked(hwnd) {
            self.disarm();
            return false;
        }
        let bounds = if gone { None } else { extended_frame_bounds(hwnd) };
        match hold_outcome(&hold, now, iconic, gone, hold.enabled && !gone && !enabled, bounds) {
            HoldOutcome::Closed => true,
            HoldOutcome::Wait => false,
            HoldOutcome::Minimized | HoldOutcome::Drop => {
                self.disarm();
                false
            }
        }
    }

    /// Lets go of the close drawn ahead.
    pub(crate) fn disarm(&mut self) {
        if self.armed.is_some() {
            self.hide_overlay();
        }
    }

    /// Shows the close drawn ahead, from its first frame. With `hold` it stays on that frame until
    /// the window goes; without, it went already, and unless it is back within `provisional` its
    /// close runs from here.
    pub(crate) fn reveal_close(&mut self, hold: Option<Hold>, provisional: Duration) -> bool {
        let Some(mut anim) = self.armed.take() else {
            return false;
        };
        // The marbles may have come over it meanwhile, and stay a moment longer than the window.
        // With no opacity yet, it is never seen over the Dock.
        crate::z_order::raise(self.overlay_hwnd);
        crate::z_order::put_behind(self.overlay_hwnd, &self.docks_on(anim.monitor_bounds));
        self.set_opacity(u8::MAX);
        crate::title_strip::set_animation_over(Some(self.overlay_hwnd));
        let now = Instant::now();
        anim.started = true;
        anim.started_at = now;
        anim.provisional_close_until = hold.is_none().then(|| now + provisional);
        anim.hold = hold;
        gaps::start();
        gaps::presented();
        self.push_animation(anim);
        true
    }

    /// How much of the overlay shows, with all that is on it.
    fn set_opacity(&self, alpha: u8) {
        // SAFETY: Our own layered window.
        let _ = unsafe { SetLayeredWindowAttributes(self.overlay_hwnd, COLORREF(0), alpha, LWA_ALPHA) };
    }

    pub(crate) fn push_animation(&mut self, anim: ActiveAnimation) {
        self.disarm();
        self.last_present_static = false;
        self.undrawn.take_if(|hwnd| *hwnd == anim.hwnd);
        for slot in &mut self.anims {
            if slot.as_ref().is_some_and(|a| a.hwnd == anim.hwnd) {
                *slot = Some(anim);
                self.idle_since = None;
                return;
            }
        }
        if let Some(slot) = self.anims.iter_mut().find(|s| s.is_none()) {
            *slot = Some(anim);
            self.idle_since = None;
            return;
        }
        if let Some(oldest) = self
            .anims
            .iter_mut()
            .min_by_key(|s| s.as_ref().map_or(Instant::now(), |a| a.started_at))
        {
            *oldest = Some(anim);
            self.idle_since = None;
        }
    }

    fn active_overlay_bounds(&self) -> Option<ScreenRect> {
        let mut combined: Option<ScreenRect> = None;
        for anim in self.anims.iter().flatten() {
            combined = Some(match combined {
                None => anim.monitor_bounds,
                Some(acc) => {
                    let merged = union_screen_rects(acc, anim.monitor_bounds);
                    if merged.width <= MAX_OVERLAY_WIDTH && merged.height <= MAX_OVERLAY_HEIGHT {
                        merged
                    } else {
                        acc
                    }
                }
            });
        }
        combined
    }

    fn all_active_held(&self) -> bool {
        self.has_active() && self.anims.iter().flatten().all(|a| a.hold.is_some())
    }

    /// Draws the active animations on the back buffer, each at its slot's `progresses`, and copies
    /// what the Dock's glass sees of them. Call before `Present`, and `glass_feed.publish` after.
    /// `false`: there is no surface to draw on.
    fn draw_frame(
        &mut self,
        rtv: &ID3D11RenderTargetView,
        progresses: &[f32; MAX_CONCURRENT_ANIMS],
        now: Instant,
    ) -> bool {
        let (mut as_on_screen, mut painted) = (true, None);
        for (slot, &progress) in self.anims.iter().zip(progresses) {
            let Some(anim) = slot else {
                continue;
            };
            let opacity = dock_glass_opacity(anim.kind, progress);
            as_on_screen &= opacity >= 1.0;
            if opacity > 0.0
                && let Some(rect) = anim_painted_bounds(anim)
            {
                painted = Some(painted.map_or(rect, |acc| union_screen_rects(acc, rect)));
            }
        }
        if as_on_screen {
            self.draw_anims(rtv, progresses, now, false);
            return self.copy_to_glass(painted, true);
        }
        // The glass sees a Genie otherwise than the screen does: its frame is drawn and copied
        // first, then the screen's over it.
        if painted.is_some() {
            self.draw_anims(rtv, progresses, now, true);
        }
        if !self.copy_to_glass(painted, painted.is_some()) {
            return false;
        }
        self.draw_anims(rtv, progresses, now, false);
        true
    }

    /// Clears the back buffer and draws every active animation on it, as the Dock's glass sees
    /// them (`for_glass`) or as the screen does.
    fn draw_anims(
        &self,
        rtv: &ID3D11RenderTargetView,
        progresses: &[f32; MAX_CONCURRENT_ANIMS],
        now: Instant,
        for_glass: bool,
    ) {
        let context = self.dcomp.immediate_context();
        // SAFETY: Clears the back buffer to transparent premultiplied black.
        unsafe { context.ClearRenderTargetView(rtv, &[0.0, 0.0, 0.0, 0.0]) };
        for (slot, &progress) in self.anims.iter().zip(progresses) {
            let Some(anim) = slot else {
                continue;
            };
            let bounds = self.surface_bounds;
            if for_glass {
                self.pipeline.draw_for_dock_glass(context, rtv, bounds, anim, progress, now);
            } else {
                self.pipeline.draw_animation(context, rtv, bounds, anim, progress, now);
            }
        }
    }

    /// A window came forward with no animation, which the glass's own capture takes in only some
    /// frames later: until then the glass sees `picture` of it, where it is (`rect`).
    pub(crate) fn show_still_to_glass(&mut self, picture: &GpuTexture, rect: ScreenRect) {
        if self.has_active() {
            return;
        }
        let texture = &picture._texture;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: Plain query of a live texture.
        unsafe { texture.GetDesc(&raw mut desc) };
        if (desc.Width, desc.Height) != (rect.width as u32, rect.height as u32) {
            return;
        }
        self.glass_feed.copy(
            (self.dcomp.device(), self.dcomp.immediate_context()),
            || Some(texture.clone()),
            rect,
            None,
            &self.glass_captures,
            true,
        );
        self.glass_feed.publish();
        self.still_until = Some(Instant::now() + STILL_FOR);
    }

    /// When the still window leaves the glass; asked for again after `end_still`.
    pub(crate) fn still_deadline(&self) -> Option<Instant> {
        self.still_until
    }

    /// Takes the still window off the glass when its time is over.
    pub(crate) fn end_still(&mut self, now: Instant) {
        if self.still_until.is_some_and(|until| now >= until) {
            self.still_until = None;
            if !self.has_active() {
                self.glass_feed.end();
            }
        }
    }

    /// Copies what is on the back buffer, inside `painted`, for the Dock's glass (`GlassFeed`).
    fn copy_to_glass(&mut self, painted: Option<ScreenRect>, shown: bool) -> bool {
        // The overlay's frames take over from a window shown still, and end by themselves.
        self.still_until = None;
        let Some(surface) = &self.surface else {
            return false;
        };
        self.glass_feed.copy(
            (self.dcomp.device(), self.dcomp.immediate_context()),
            || surface.backbuffer().ok(),
            self.surface_bounds,
            painted,
            &self.glass_captures,
            shown,
        );
        true
    }

    /// B7: Renders Frame 0 (`progress = 0.0`), waits for GPU completion (`D3D11_QUERY_EVENT`),
    /// shows the overlay (`if need_show`), and calls `DwmFlush()` so the overlay is guaranteed
    /// on screen BEFORE `on_minimize()` hides the real window (mathematically 0 invisible frames).
    pub(crate) fn present_frame_zero_and_flush(&mut self, mut anim: ActiveAnimation) -> Option<Instant> {
        let target_hwnd = anim.hwnd;
        let now = Instant::now();
        anim.started = true;
        anim.started_at = now;
        self.push_animation(anim);
        let bounds = self.active_overlay_bounds()?;
        let need_show = !self.visible || self.surface_bounds != bounds;

        if !self.ensure_surface(bounds) {
            self.recover_from_surface_error();
            return None;
        }
        let Some(rtv) = self.surface_rtv.clone() else {
            self.recover_from_surface_error();
            return None;
        };

        let mut progresses = [0.0f32; MAX_CONCURRENT_ANIMS];
        for (slot, progress) in self.anims.iter_mut().zip(&mut progresses) {
            let Some(a) = slot.as_mut() else {
                continue;
            };
            if !a.started {
                a.started = true;
                a.started_at = now;
            }
            if a.hwnd != target_hwnd {
                *progress = (now.saturating_duration_since(a.started_at).as_secs_f32()
                    / a.duration.as_secs_f32().max(0.001))
                .clamp(0.0, 1.0);
            }
        }
        let drawn = self.draw_frame(&rtv, &progresses, now);
        drop(rtv);
        let Some(surface) = self.surface.as_ref().filter(|_| drawn) else {
            self.recover_from_surface_error();
            return None;
        };

        // Signal GPU event BEFORE `Present`, then wait up to 2 ms for GPU command completion.
        if let Some(q) = &self.gpu_event_query {
            // SAFETY: Ends the reusable D3D11 event query on the owning immediate context.
            unsafe {
                self.dcomp.immediate_context().End(q);
            }
        }
        if surface.present_gpu().is_err() {
            self.recover_from_surface_error();
            return None;
        }
        self.glass_feed.publish();
        self.last_present_static = self.all_active_held();
        // Frame 0 starts the count: the gap to the first moving frame is part of the motion.
        gaps::start();
        gaps::presented();
        if let Some(q) = &self.gpu_event_query {
            let sync_deadline = Instant::now() + GPU_EVENT_SYNC_TIMEOUT;
            let mut gpu_done: u32 = 0;
            while Instant::now() < sync_deadline {
                // SAFETY: `D3D11_QUERY_EVENT` writes `BOOL(1)` into `gpu_done` ONLY on `S_OK`
                // (leaving `gpu_done == 0` on `S_FALSE`, which `windows-rs` also maps to `Ok(())`).
                let res = unsafe {
                    self.dcomp.immediate_context().GetData(
                        q,
                        Some((&raw mut gpu_done).cast()),
                        size_of::<u32>() as u32,
                        D3D11_ASYNC_GETDATA_DONOTFLUSH.0 as u32,
                    )
                };
                if res.is_err() || gpu_done != 0 {
                    break;
                }
                std::thread::yield_now();
            }
        }

        if need_show {
            self.show_overlay_in_z_order(bounds);
        }
        // SAFETY: Wait for DWM to latch Frame 0 onto the compositor before caller hides real window.
        let _ = unsafe { DwmFlush() };

        let started_at = Instant::now();
        for a in self.anims.iter_mut().flatten() {
            if a.hwnd == target_hwnd {
                a.started = true;
                a.started_at = started_at;
            }
        }
        Some(started_at)
    }

    pub(crate) fn cancel_all(&mut self) {
        for slot in &mut self.anims {
            if let Some(mut a) = slot.take()
                && let Some(cb) = a.on_restore.take()
            {
                cb();
            }
        }
        self.hide_overlay();
        self.release_surface();
    }

    /// Turns the genies going into the Dock towards where they land now: `landing` has it for a
    /// window and its frame, `None` while its Dock has not said.
    pub(crate) fn follow_landings(
        &mut self,
        now: Instant,
        landing: impl Fn(isize, ScreenRect) -> Option<ScreenRect>,
    ) {
        for anim in self.anims.iter_mut().flatten() {
            if anim.kind != AnimKind::GenieMinimize || anim.hold.is_some() {
                continue;
            }
            let Some(to) = landing(anim.hwnd, anim.src_rect) else { continue };
            if anim.glide.is_some() || to != anim.dst_rect {
                let glide = anim.glide.get_or_insert_with(|| Glide::new(anim.dst_rect, now));
                anim.dst_rect = glide.step(to, now);
            }
        }
    }

    /// 2-pass display-refresh render:
    ///   Pass 1 evaluates lifecycle/handoff/provisional close and retires finished slots BEFORE draw
    ///          (preventing redundant draw+Present right before `hide_overlay`).
    ///   Pass 2 draws remaining slots and presents cleanly.
    pub(crate) fn render_frame(&mut self, now: Instant) -> RenderFrameReport {
        let mut report = RenderFrameReport::default();
        let mut progresses = [0.0f32; MAX_CONCURRENT_ANIMS];
        let mut state_changed = false;

        // Pass 1: Lifecycle evaluation & pre-draw retirement.
        for (idx, slot) in self.anims.iter_mut().enumerate() {
            let Some(anim) = slot.as_mut() else {
                continue;
            };

            // 1a. Check cancellation on Genie Restore activations or ABORTED signal (B2/B4).
            let superseded = anim
                .activation
                .as_ref()
                .is_some_and(|act| act.latest.load(Ordering::Acquire) != act.id);
            let aborted = anim
                .restore_signal
                .as_ref()
                .is_some_and(|sig| sig.load(Ordering::Acquire) == RESTORE_SIGNAL_ABORTED);
            if superseded || aborted {
                *slot = None;
                state_changed = true;
                continue;
            }

            // 1b. Check provisional `ScaleClose` validity during its 40 ms window.
            if let Some(until) = anim.provisional_close_until {
                if now < until {
                    let hwnd = HWND(anim.hwnd as *mut c_void);
                    // SAFETY: Read-only visibility/cloaked check during provisional close window.
                    // Only a window that is visible again cancels the close: apps that cloak
                    // while closing are still going away.
                    let reappeared = unsafe { IsWindow(Some(hwnd)) }.as_bool()
                        && unsafe { IsWindowVisible(hwnd) }.as_bool()
                        && !is_window_cloaked(hwnd);
                    if reappeared {
                        *slot = None;
                        state_changed = true;
                        continue;
                    }
                } else {
                    anim.provisional_close_until = None;
                }
            }

            // 1b. A window zoomed under its picture: nothing moves until the app has done it.
            if let Some(hold) = anim.hold.filter(|hold| hold.watch == HoldWatch::Zoom) {
                let hwnd = HWND(anim.hwnd as *mut c_void);
                // SAFETY: Read-only state queries.
                let (there, zoomed) = unsafe {
                    let there = IsWindow(Some(hwnd)).as_bool()
                        && IsWindowVisible(hwnd).as_bool()
                        && !IsIconic(hwnd).as_bool();
                    (there, IsZoomed(hwnd).as_bool())
                };
                if there && zoomed == (anim.kind == AnimKind::ScaleMaximize) {
                    anim.hold = None;
                    state_changed = true;
                    report.zoomed.push(anim.hwnd);
                } else if !there || now >= hold.deadline {
                    genie_log(&format!("genie: zoom of hwnd={:#x} dropped: it stayed", anim.hwnd));
                    *slot = None;
                    state_changed = true;
                    continue;
                }
                anim.started = true;
                anim.started_at = now;
            }

            // 1b'. A caption-button animation waits on frame 0 until the window really goes.
            if let Some(hold) = anim.hold.filter(|hold| hold.watch != HoldWatch::Zoom) {
                let hwnd = HWND(anim.hwnd as *mut c_void);
                // SAFETY: Read-only state queries.
                let alive = unsafe { IsWindow(Some(hwnd)) }.as_bool();
                let iconic = alive && unsafe { IsIconic(hwnd) }.as_bool();
                let gone = !alive
                    || !unsafe { IsWindowVisible(hwnd) }.as_bool()
                    || is_window_cloaked(hwnd);
                let bounds = if alive { extended_frame_bounds(hwnd) } else { None };
                // SAFETY: Read-only state query.
                let asks = hold.enabled && alive && !unsafe { IsWindowEnabled(hwnd) }.as_bool();
                let outcome = hold_outcome(&hold, now, iconic, gone, asks, bounds);
                match outcome {
                    HoldOutcome::Wait => {}
                    HoldOutcome::Drop => {
                        genie_log(&if hold.watch == HoldWatch::Launch {
                            format!(
                                "launch: cover for hwnd={:#x} dropped: no window showed in time",
                                anim.hwnd
                            )
                        } else {
                            format!(
                                "genie: caption hold hwnd={:#x} dropped: the window stayed",
                                anim.hwnd
                            )
                        });
                        *slot = None;
                        state_changed = true;
                        continue;
                    }
                    HoldOutcome::Minimized | HoldOutcome::Closed => {
                        if outcome == HoldOutcome::Closed && anim.kind != AnimKind::ScaleClose {
                            anim.kind = AnimKind::ScaleClose;
                            anim.duration = AnimKind::ScaleClose.duration();
                            anim.dst_rect = anim.src_rect;
                            anim.needs_close_cleanup = true;
                        }
                        genie_log(&format!(
                            "genie: caption hold hwnd={:#x} -> {:?}",
                            anim.hwnd, anim.kind
                        ));
                        anim.hold = None;
                        state_changed = true;
                    }
                }
                anim.started = true;
                anim.started_at = now;
            }

            // 1b''. Retarget `ScaleMaximize`/`ScaleUnmaximize` live to the real window's current
            // bounds so dragging a freshly unmaximized window follows the pointer with zero teleport.
            if matches!(anim.kind, AnimKind::ScaleMaximize | AnimKind::ScaleUnmaximize)
                && anim.hold.is_none()
            {
                let hwnd = HWND(anim.hwnd as *mut c_void);
                // SAFETY: Read-only live state queries on the animating HWND.
                let alive_visible = unsafe {
                    IsWindow(Some(hwnd)).as_bool()
                        && IsWindowVisible(hwnd).as_bool()
                        && !IsIconic(hwnd).as_bool()
                } && !is_window_cloaked(hwnd);
                // SAFETY: Read-only maximized state query when window is alive.
                let zoomed = alive_visible && unsafe { IsZoomed(hwnd) }.as_bool();
                let live_bounds = if alive_visible {
                    extended_frame_bounds(hwnd)
                } else {
                    None
                };
                match live_scale_transition_target(
                    anim.kind,
                    anim.monitor_bounds,
                    alive_visible,
                    zoomed,
                    live_bounds,
                ) {
                    LiveScaleTarget::Follow { dst, backdrop } => {
                        if anim.dst_rect != dst || anim.backdrop_rect != backdrop {
                            anim.dst_rect = dst;
                            anim.backdrop_rect = backdrop;
                            state_changed = true;
                        }
                    }
                    LiveScaleTarget::Retire => {
                        *slot = None;
                        state_changed = true;
                        continue;
                    }
                }
            }

            // 1c. Anchor `started_at = now` on the very first actually drawn frame (Frame 0 = 0.0).
            if !anim.started {
                anim.started = true;
                anim.started_at = now;
            }
            let elapsed = now.saturating_duration_since(anim.started_at);
            let progress =
                (elapsed.as_secs_f32() / anim.duration.as_secs_f32().max(0.001)).clamp(0.0, 1.0);
            progresses[idx] = progress;

            // 1d. Genie Restore / activation handoff state machine (B4).
            if anim.kind.hands_off_to_window() {
                if !anim.restore_fired && progress >= RESTORE_TRIGGER_PROGRESS {
                    anim.restore_fired = true;
                    if let Some(cb) = anim.on_restore.take() {
                        cb();
                    }
                    if anim.kind == AnimKind::GenieRestore {
                        report.fired_restores.push(anim.hwnd);
                    }
                }

                // Poll `RestoreSignal` on EVERY frame once `restore_fired` (already during 0.85..1.0!).
                if anim.restore_fired && anim.restore_confirmed_at.is_none() {
                    let ready = anim
                        .restore_signal
                        .as_ref()
                        .is_none_or(|sig| sig.load(Ordering::Acquire) == RESTORE_SIGNAL_READY);
                    if ready {
                        let hwnd = HWND(anim.hwnd as *mut c_void);
                        // SAFETY: Read-only visibility & placement confirmation of the restored window.
                        let live_visible = unsafe { IsWindow(Some(hwnd)) }.as_bool()
                            && unsafe { !IsIconic(hwnd).as_bool() && IsWindowVisible(hwnd).as_bool() }
                            && !is_window_cloaked(hwnd)
                            && extended_frame_bounds(hwnd).is_some();
                        if live_visible {
                            anim.restore_confirmed_at = Some(now);
                            if anim.kind == AnimKind::GenieRestore {
                                report.confirmed_restores.push(anim.hwnd);
                            }
                        }
                    }
                }

                if progress >= 1.0 {
                    let undrawn = self.undrawn == Some(anim.hwnd);
                    let ended = *anim.restore_ended_at.get_or_insert(now);
                    let deadline =
                        ended + if undrawn { UNDRAWN_WAIT } else { RESTORE_HANDOFF_SAFETY_TIMEOUT };
                    let live_settled = restore_live_frame_settled(
                        now,
                        anim.restore_confirmed_at,
                        anim.secondary_attached_at,
                        undrawn,
                    );
                    if should_retire_genie_restore(
                        now,
                        anim.restore_confirmed_at,
                        anim.restore_confirmed_frames,
                        deadline,
                    ) && (live_settled || now >= deadline)
                    {
                        if let Some(cb) = anim.on_restore.take() {
                            cb();
                        }
                        log_frames(&format!(
                            "genie: {:?} hwnd={:#x} done after {} (confirmed={})",
                            anim.kind,
                            anim.hwnd,
                            gaps::take(),
                            anim.restore_confirmed_at.is_some()
                        ));
                        *slot = None;
                        continue;
                    }
                }
            } else if matches!(anim.kind, AnimKind::ScaleMaximize | AnimKind::ScaleUnmaximize) {
                let (started, attached) = (anim.started_at, anim.secondary_attached_at);
                if should_retire_scale_transition(progress, started, attached, now) {
                    log_frames(&format!(
                        "genie: {:?} hwnd={:#x} done after {}",
                        anim.kind,
                        anim.hwnd,
                        gaps::take()
                    ));
                    *slot = None;
                    continue;
                }
            } else if progress >= 1.0 {
                log_frames(&format!(
                    "genie: {:?} hwnd={:#x} done after {}",
                    anim.kind,
                    anim.hwnd,
                    gaps::take()
                ));
                if anim.kind == AnimKind::ScaleClose && anim.needs_close_cleanup {
                    report.completed_closes.push(anim.hwnd);
                }
                *slot = None;
                continue;
            }
        }

        // One held on its first frame may never go: the Dock is not called for it yet.
        report.dock_icons.extend(
            self.anims
                .iter()
                .flatten()
                .filter(|anim| anim.hold.is_none() && anim.kind.is_genie())
                .map(|anim| OnItsWay {
                    window: WindowId(anim.hwnd as u64),
                    icon: anim.dst_rect,
                    into: anim.kind == AnimKind::GenieMinimize,
                }),
        );

        let Some(bounds) = self.active_overlay_bounds() else {
            self.hide_overlay();
            return report;
        };

        // Pass 2: Draw & present active slots.
        let need_show = !self.visible || self.surface_bounds != bounds;
        if self.last_present_static && !state_changed && !need_show && self.all_active_held() {
            // Static hold frame is already on screen and fed to glass; skip redundant draw/Present.
            return report;
        }
        if !self.ensure_surface(bounds) {
            self.recover_from_surface_error();
            return report;
        }
        let Some(rtv) = self.surface_rtv.clone() else {
            self.recover_from_surface_error();
            return report;
        };

        let drawn = self.draw_frame(&rtv, &progresses, now);
        gaps::spent(Part::Draw);
        drop(rtv);
        for anim in self.anims.iter_mut().flatten() {
            if anim.kind.hands_off_to_window() && anim.restore_confirmed_at.is_some() {
                anim.restore_confirmed_frames = anim.restore_confirmed_frames.saturating_add(1);
            }
        }
        let Some(surface) = self.surface.as_ref().filter(|_| drawn) else {
            self.recover_from_surface_error();
            return report;
        };

        if surface.present_gpu().is_err() {
            genie_log("genie: present failed");
            self.recover_from_surface_error();
            return report;
        }
        gaps::spent(Part::Present);
        self.glass_feed.publish();
        self.last_present_static = self.all_active_held();
        gaps::presented();

        if need_show {
            self.show_overlay_in_z_order(bounds);
        }

        report
    }

    pub(crate) fn maybe_release_idle_surface(&mut self, now: Instant) {
        if !self.has_active()
            && self.surface.is_some()
            && let Some(since) = self.idle_since
            && now.duration_since(since) >= IDLE_SURFACE_RELEASE_DELAY
        {
            self.release_surface();
        }
    }

    fn recover_from_surface_error(&mut self) {
        for slot in &mut self.anims {
            if let Some(mut a) = slot.take()
                && let Some(cb) = a.on_restore.take()
            {
                cb();
            }
        }
        self.hide_overlay();
        self.release_surface();
    }

    fn ensure_surface(&mut self, bounds: ScreenRect) -> bool {
        let w = bounds.width.clamp(1, 7680) as u32;
        let h = bounds.height.clamp(1, 4320) as u32;
        if let Some(surface) = &mut self.surface
            && surface.size() != (w, h)
        {
            // Release cached RTV before `ResizeBuffers` so no backbuffer references remain.
            self.surface_rtv = None;
            if !surface.resize_if_needed(w, h) {
                self.surface = None;
            }
        }
        if self.surface.is_none() {
            self.surface_rtv = None;
            self.surface = self.dcomp.create_surface(self.overlay_hwnd, w, h, false);
        }
        let Some(surface) = &self.surface else {
            return false;
        };
        if self.surface_rtv.is_none() {
            let Ok(backbuffer) = surface.backbuffer() else {
                self.surface = None;
                return false;
            };
            let mut rtv = None;
            // SAFETY: Creates one reusable RTV bound to the flip-model backbuffer until resize/drop.
            let ok = unsafe {
                self.dcomp
                    .device()
                    .CreateRenderTargetView(&backbuffer, None, Some(&mut rtv))
            }
            .is_ok();
            drop(backbuffer);
            if !ok || rtv.is_none() {
                self.surface = None;
                return false;
            }
            self.surface_rtv = rtv;
        }
        self.surface_bounds = bounds;
        true
    }

    /// The Docks on the displays that `bounds` is on.
    fn docks_on(&self, bounds: ScreenRect) -> Vec<HWND> {
        self.docks
            .iter()
            .filter(|dock| !intersection(dock.display, bounds).is_empty())
            .map(|dock| HWND(dock.hwnd as *mut c_void))
            .collect()
    }

    /// Shows the overlay always on top, over the app windows and right behind the Docks that show
    /// on its displays. It takes its place before it shows: a frame composed with it over the Dock
    /// would have the Dock gone from the screen.
    fn show_overlay_in_z_order(&mut self, bounds: ScreenRect) {
        crate::title_strip::set_animation_over(Some(self.overlay_hwnd));
        let docks = self.docks_on(bounds);
        if !self.visible {
            // SAFETY: Restacks our own window, hidden still, without activating it.
            let _ = unsafe {
                SetWindowPos(
                    self.overlay_hwnd,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                )
            };
        }
        crate::z_order::put_behind(self.overlay_hwnd, &docks);
        // SAFETY: Places and shows our click-through overlay where it is in the z-order.
        let _ = unsafe {
            SetWindowPos(
                self.overlay_hwnd,
                None,
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
            )
        };
        self.visible = true;
        self.hidden_at = None;
    }

    fn hide_overlay(&mut self) {
        self.last_present_static = false;
        // The glass keeps the last frame until its capture has the desktop as it is after it.
        self.glass_feed.end();
        self.still_until = None;
        if self.visible {
            if let (Some(surface), Some(rtv)) = (&self.surface, &self.surface_rtv) {
                let clear = [0.0f32, 0.0, 0.0, 0.0];
                // SAFETY: Presents 1 fully transparent frame before hiding so DWM holds no stale pixels.
                unsafe {
                    self.dcomp
                        .immediate_context()
                        .ClearRenderTargetView(rtv, &clear);
                }
                let _ = surface.present_gpu();
            }
            // SAFETY: Hides overlay so MPO and DWM bypass it with 0% overhead at rest.
            let _ = unsafe { ShowWindow(self.overlay_hwnd, SW_HIDE) };
            crate::title_strip::set_animation_over(None);
            self.visible = false;
            self.hidden_at = Some(Instant::now());
        }
        if self.armed.take().is_some() {
            self.set_opacity(u8::MAX);
        }
        if self.idle_since.is_none() {
            self.idle_since = Some(Instant::now());
        }
    }

    fn release_surface(&mut self) {
        self.last_present_static = false;
        self.surface_rtv = None;
        self.surface = None;
        self.glass_feed.release();
        self.idle_since = None;
    }
}

impl Drop for OverlayRenderer {
    fn drop(&mut self) {
        self.cancel_all();
        if !self.overlay_hwnd.is_invalid() {
            // SAFETY: Destroys overlay HWND owned by the `mako-win-anim` STA thread.
            let _ = unsafe { DestroyWindow(self.overlay_hwnd) };
        }
    }
}

unsafe extern "system" fn overlay_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCHITTEST {
        return LRESULT(HTTRANSPARENT as isize);
    }
    if super::opening::take_overlay_message(msg, wparam, lparam) {
        return LRESULT(0);
    }
    // SAFETY: Standard Win32 default window procedure.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Creates a truly click-through DirectComposition overlay window with native DWM transitions
/// explicitly disabled (`DWMWA_TRANSITIONS_FORCEDISABLED = 1`, B1).
fn create_overlay_window() -> Option<HWND> {
    let class_name = super::opening::OVERLAY_CLASS;
    // SAFETY: Standard module handle and idempotent window class registration.
    let hinst = unsafe { GetModuleHandleW(PCWSTR::null()) }.ok()?;
    let wc = WNDCLASSW {
        lpfnWndProc: Some(overlay_wndproc),
        hInstance: hinst.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    let _ = unsafe { RegisterClassW(&wc) };

    let ex_style = WS_EX_NOREDIRECTIONBITMAP
        | WS_EX_LAYERED
        | WS_EX_TRANSPARENT
        | WS_EX_NOACTIVATE
        | WS_EX_TOOLWINDOW
        | WS_EX_TOPMOST;
    // SAFETY: Creates hidden, disabled, click-through topmost DirectComposition overlay window.
    let hwnd = unsafe {
        CreateWindowExW(
            ex_style,
            class_name,
            w!(""),
            WS_POPUP | WS_DISABLED,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinst.into()),
            None,
        )
    }
    .ok()?;

    // SAFETY: Pairing `WS_EX_LAYERED` + `WS_EX_TRANSPARENT` + `SetLayeredWindowAttributes`
    // is mandatory on Windows 11 for click-through on `WS_EX_NOREDIRECTIONBITMAP` windows (NB1).
    let _ = unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA) };
    // Not excluded from capture: the Dock's and menus' glass must see a window animating behind
    // them, or it jumps when the animation hands off to the real window. The worker keeps the
    // overlay out of its own copies instead: `BackdropCapturer` lists it in `phwndsExclude`,
    // and a GDI screen copy is taken only with the overlay off screen (`ready_for_screen_copy`).
    // B1: Disable native DWM show/hide fade transitions on the overlay HWND itself!
    let disable_transitions: i32 = 1;
    // SAFETY: Valid owned top-level HWND and stack pointer matching `DWMWA_TRANSITIONS_FORCEDISABLED`.
    let _ = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_TRANSITIONS_FORCEDISABLED,
            (&raw const disable_transitions).cast::<c_void>(),
            size_of::<i32>() as u32,
        )
    };
    Some(hwnd)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Dock's glass must end a Genie seeing what it sees after it, or it cuts.
    /// The Dock closes as the pointer leaves it halfway: the end of the genie goes along, without
    /// a jump, and is on the icon well before the genie is in.
    #[test]
    fn the_end_of_a_genie_follows_its_icon_without_a_jump() {
        let (open, closed) = (ScreenRect::new(1333, 1010, 52, 52), ScreenRect::new(1240, 1010, 52, 52));
        for rate in [60.0, 120.0, 240.0f32] {
            let start = Instant::now();
            let at = |frame: u32| start + Duration::from_secs_f32(frame as f32 / rate);
            let mut glide = Glide::new(open, start);
            assert_eq!(glide.step(open, at(0)), open, "stays while the icon does");
            let mut before = open;
            let mut there = None;
            for frame in 1..=(rate * 0.3) as u32 {
                let now = glide.step(closed, at(frame));
                assert!((closed.x..=before.x).contains(&now.x), "never back or past it: {now:?}");
                let most = 93.0 * GLIDE_RATE / 2.0 / rate;
                assert!((before.x - now.x) as f32 <= most, "{rate} Hz: jumped {} px", before.x - now.x);
                assert_eq!((now.y, now.width, now.height), (1010, 52, 52));
                there = there.or((now == closed).then_some(frame as f32 / rate));
                before = now;
            }
            let there = there.expect("gets there");
            assert!(there < 0.2, "{rate} Hz: {there} s");
        }
    }

    #[test]
    fn a_genie_brings_the_window_into_the_docks_glass_before_handing_off() {
        let restore = |p: f32| dock_glass_opacity(AnimKind::GenieRestore, p);
        assert_eq!(restore(0.0), 0.0, "still in its icon");
        for p in [RESTORE_TRIGGER_PROGRESS, 1.0] {
            assert_eq!(restore(p), 1.0, "whole while the real window comes back under the overlay");
        }
        let minimize = |p: f32| dock_glass_opacity(AnimKind::GenieMinimize, p);
        assert_eq!(minimize(0.0), 1.0, "the glass still sees the window");
        assert_eq!(minimize(0.5), 0.0, "long gone when the Genie ends");
    }

    #[test]
    fn the_docks_glass_never_jumps_during_a_genie() {
        for kind in [AnimKind::GenieMinimize, AnimKind::GenieRestore] {
            // 60 Hz: the fewest frames a Genie gets.
            let frames = (kind.duration().as_secs_f32() * 60.0) as i32;
            let mut prev = dock_glass_opacity(kind, 0.0);
            for i in 1..=frames {
                let opacity = dock_glass_opacity(kind, i as f32 / frames as f32);
                let step = opacity - prev;
                assert!(step.abs() < 0.22, "{kind:?}: the glass jumped by {step} at frame {i}");
                let way = if kind == AnimKind::GenieRestore { step } else { -step };
                assert!(way >= 0.0, "{kind:?}: it turned back at frame {i}");
                prev = opacity;
            }
        }
        // Every other animation is seen as it is on screen.
        for kind in [
            AnimKind::ScaleActivate,
            AnimKind::ScaleOpen,
            AnimKind::ScaleClose,
            AnimKind::ScaleMaximize,
            AnimKind::ScaleUnmaximize,
        ] {
            assert_eq!(dock_glass_opacity(kind, 0.3), 1.0);
        }
    }

    #[test]
    fn a_screen_copy_leaves_out_the_dock_of_its_own_display() {
        let first = ScreenRect::new(400, 1000, 1100, 70);
        let second = ScreenRect::new(-1500, 1090, 700, 70);
        let at = |copy| hole_in_copy([first, second], copy).map(|(at, _)| at);
        assert_eq!(at(ScreenRect::new(0, 0, 1920, 1080)), Some(0));
        assert_eq!(at(ScreenRect::new(-1920, 94, 1920, 1080)), Some(1));
        assert_eq!(at(ScreenRect::new(-1920, 94, 1920, 500)), None, "clear of both");
        // Across both displays: the one it has the most of.
        assert_eq!(at(ScreenRect::new(-1000, 94, 1600, 1080)), Some(1));
        assert_eq!(hole_in_copy([ScreenRect::default()], second), None, "not laid out yet");
    }

    #[test]
    fn a_dock_sliding_away_under_a_screen_copy_leaves_no_picture_of_itself() {
        let rest = ScreenRect::new(400, 1000, 1100, 70);
        let lower = ScreenRect::new(400, 1060, 1100, 70);
        // Overlay down: just where it is.
        assert_eq!(held_glass(false, rest, lower), lower);
        // Overlay up (a copy holds it at rest): where it was and where it is.
        let held = held_glass(true, rest, lower);
        assert_eq!(held, ScreenRect::new(400, 1000, 1100, 130));
        // Slid off: still kept where the copy has it.
        assert_eq!(held_glass(true, held, ScreenRect::default()), held);
        // No Dock known yet: whatever it is now.
        assert_eq!(held_glass(true, ScreenRect::default(), rest), rest);
    }

    #[test]
    fn an_activation_is_short_and_hands_off_to_the_window() {
        let kind = AnimKind::ScaleActivate;
        assert!(kind.hands_off_to_window());
        assert!(AnimKind::GenieRestore.hands_off_to_window());
        assert!(!AnimKind::ScaleOpen.hands_off_to_window());
        // Same length as a close, whose fade it mirrors.
        assert_eq!(kind.duration(), AnimKind::ScaleClose.duration());
        assert_eq!(kind.shader_mode(), 5.0);
    }

    #[test]
    fn an_activation_grows_from_near_its_bottom_into_the_window() {
        let window = ScreenRect::new(200, 100, 1000, 800);
        let start = activate_start_rect(window, false);
        assert!(start.width < window.width && start.height < window.height);
        // Centered across, anchored near the bottom: it rises less at the bottom than it drops
        // at the top.
        assert_eq!(start.x - window.x, window.right() - start.right());
        let top_gap = start.y - window.y;
        let bottom_gap = window.bottom() - start.bottom();
        assert!(top_gap > 4 * bottom_gap, "top {top_gap} bottom {bottom_gap}");

        // Frame 0 shows only the screen copy; the last frame is the window exactly.
        let (rect0, alpha0) = activate_frame(0.0, start, window);
        assert_eq!(alpha0, 0.0);
        assert_eq!(rect0, [start.x as f32, start.y as f32, start.width as f32, start.height as f32]);
        let (rect1, alpha1) = activate_frame(1.0, start, window);
        assert_eq!(alpha1, 1.0);
        assert_eq!(
            rect1,
            [window.x as f32, window.y as f32, window.width as f32, window.height as f32]
        );
        // The window turns solid in the first third and stays so: its glass is not left
        // showing the screen through it for half the animation. At 60 Hz (200 ms, 12 frames)
        // the second frame is past two thirds opaque and the fourth all but solid.
        let alpha = |frame: f32| activate_frame(frame / 12.0, start, window).1;
        assert!(alpha(2.0) > 0.65, "{}", alpha(2.0));
        assert!(alpha(4.0) > 0.97, "{}", alpha(4.0));
        assert_eq!(activate_frame(0.5, start, window).1, 1.0);
        let steps: Vec<f32> = (0..=12).map(|f| alpha(f as f32)).collect();
        assert!(steps.windows(2).all(|w| w[1] >= w[0]), "never fades back: {steps:?}");
        // Most of the growth happens early (ease-out).
        let (mid, _) = activate_frame(0.3, start, window);
        let grown = (mid[2] - start.width as f32) / (window.width - start.width) as f32;
        assert!(grown > 0.6, "{grown}");

        // A maximized window moves less.
        let maxed = activate_start_rect(window, true);
        assert!(maxed.width > start.width);
    }

    #[test]
    fn live_scale_transition_retargets_on_same_monitor_and_retires_on_state_or_monitor_change() {
        let monitor = ScreenRect::new(0, 0, 1920, 1080);
        let dragged = ScreenRect::new(900, 120, 800, 600);
        let edge_drag = ScreenRect::new(1400, 120, 800, 600);
        let other_monitor = ScreenRect::new(1980, 120, 800, 600);

        // Dragged within the monitor: follows exact bounds and clips backdrop to monitor.
        assert_eq!(
            live_scale_transition_target(AnimKind::ScaleUnmaximize, monitor, true, false, Some(dragged)),
            LiveScaleTarget::Follow {
                dst: dragged,
                backdrop: dragged,
            }
        );
        // Dragged partially past the right edge (center still on monitor): follows and clips backdrop.
        assert_eq!(
            live_scale_transition_target(AnimKind::ScaleUnmaximize, monitor, true, false, Some(edge_drag)),
            LiveScaleTarget::Follow {
                dst: edge_drag,
                backdrop: ScreenRect::new(1400, 120, 520, 600),
            }
        );
        // Dragged onto another monitor: retires cleanly instead of clipping across displays.
        assert_eq!(
            live_scale_transition_target(AnimKind::ScaleUnmaximize, monitor, true, false, Some(other_monitor)),
            LiveScaleTarget::Retire
        );
        // Re-maximized mid-unmaximize: retires immediately.
        assert_eq!(
            live_scale_transition_target(AnimKind::ScaleUnmaximize, monitor, true, true, Some(monitor)),
            LiveScaleTarget::Retire
        );
        // Unmaximized mid-maximize or hidden/minimized: retires immediately.
        assert_eq!(
            live_scale_transition_target(AnimKind::ScaleMaximize, monitor, true, false, Some(dragged)),
            LiveScaleTarget::Retire
        );
        assert_eq!(
            live_scale_transition_target(AnimKind::ScaleUnmaximize, monitor, false, false, Some(dragged)),
            LiveScaleTarget::Retire
        );
    }

    #[test]
    fn scale_maximize_spring_launches_smoothly_without_overshoot_or_jumps() {
        assert_eq!(scale_spring(0.0), 0.0);
        assert!((scale_spring(1.0) - 1.0).abs() < 1e-6);
        // Smooth initial acceleration (zero velocity at t=0, no abrupt ease-out slam).
        assert!(scale_spring(0.10) < 0.20, "launch too abrupt: {}", scale_spring(0.10));
        // Soft landing into final bounds.
        assert!(scale_spring(0.90) > 0.98, "landing too abrupt: {}", scale_spring(0.90));

        // Strictly monotonic with bounded step size at 60 Hz (~17 frames over 280 ms).
        let frames = 17;
        let mut prev = 0.0f32;
        for i in 1..=frames {
            let v = scale_spring(i as f32 / frames as f32);
            let step = v - prev;
            assert!(step > 0.0, "must advance monotonically at frame {i}");
            assert!(v <= 1.0001, "must not overshoot monitor bounds: {v}");
            assert!(step < 0.16, "frame step too harsh at frame {i}: {step}");
            prev = v;
        }
    }

    #[test]
    fn scale_crossfade_avoids_early_ghosting_and_holds_briefly_for_late_secondary() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;

        // Early secondary attach: stays pure `primary_tex` during launch (p <= 0.22),
        // blends during peak velocity, and lands 100% crisp `secondary_tex` by p >= 0.72.
        let early = Some(t0 + ms(20));
        assert_eq!(
            compute_crossfade_mix(AnimKind::ScaleMaximize, 0.15, true, early, t0 + ms(45)),
            0.0
        );
        let mid = compute_crossfade_mix(AnimKind::ScaleMaximize, 0.47, true, early, t0 + ms(130));
        assert!(mid > 0.4 && mid < 0.6, "expected mid-blend at peak velocity, got {mid}");
        assert_eq!(
            compute_crossfade_mix(AnimKind::ScaleMaximize, 0.75, true, early, t0 + ms(210)),
            1.0
        );
        // Settled long before p = 1.0 -> retires immediately with zero extra hold.
        assert!(should_retire_scale_transition(1.0, t0, early, t0 + ms(280)));

        // Late secondary attach (at 250 ms): starts smoothly at 0.0 (no snap), holds at p = 1.0
        // until the 60 ms crossfade completes, then retires cleanly.
        let late = Some(t0 + ms(250));
        assert_eq!(
            compute_crossfade_mix(AnimKind::ScaleUnmaximize, 0.90, true, late, t0 + ms(250)),
            0.0
        );
        assert!(!should_retire_scale_transition(1.0, t0, late, t0 + ms(280)));
        assert!(should_retire_scale_transition(1.0, t0, late, t0 + ms(310)));
        assert_eq!(
            compute_crossfade_mix(AnimKind::ScaleUnmaximize, 1.0, true, late, t0 + ms(310)),
            1.0
        );

        // Missing secondary texture: retires immediately at p = 1.0 (never stalls / 0% idle GPU).
        assert!(!should_retire_scale_transition(1.0, t0, None, t0 + ms(280)), "its live picture may come");
        assert!(should_retire_scale_transition(1.0, t0, None, t0 + ms(450)));

        // GenieRestore keeps its own 110 ms crossfade unaffected.
        let restore_mid = compute_crossfade_mix(
            AnimKind::GenieRestore,
            1.0,
            true,
            Some(t0),
            t0 + ms(55),
        );
        assert!((restore_mid - 0.5).abs() < 0.05, "restore mid={restore_mid}");
    }

    #[test]
    fn win_anim_shaders_compile_headless() {
        for (entry, profile) in [
            (s!("backdrop_vs"), s!("vs_4_0")),
            (s!("backdrop_ps"), s!("ps_4_0")),
            (s!("mesh_vs"), s!("vs_4_0")),
            (s!("mesh_ps"), s!("ps_4_0")),
        ] {
            let blob = compile_source(SHADER_HLSL, s!("win_anim.hlsl"), entry, profile)
                .expect("HLSL compile");
            assert!(!blob_bytes(&blob).is_empty());
        }
    }

    #[test]
    fn genie_entry_y_aligns_with_upper_lip_of_dock_icon() {
        let dock_icon = ScreenRect::new(920, 1008, 60, 60);
        let entry_y = compute_genie_entry_y(dock_icon);
        assert!((entry_y - 1023.0).abs() < 1e-3);
    }

    #[test]
    fn gpu_anim_pipeline_initializes_headless() {
        let Some(dcomp) = DCompAlone::new() else {
            return;
        };
        let pipeline = GpuAnimPipeline::new(dcomp.device());
        assert!(pipeline.is_ok(), "pipeline failed: {:?}", pipeline.err());
    }

    #[test]
    fn a_restore_waits_for_the_fresh_frame_to_fade_in_but_not_forever() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        // Not shown yet: the live frame does not hold anything up.
        assert!(restore_live_frame_settled(t0, None, None, false));
        // Shown, no fresh frame yet: wait, then give up.
        assert!(!restore_live_frame_settled(t0 + ms(60), Some(t0), None, false));
        assert!(restore_live_frame_settled(t0 + RESTORE_LIVE_WAIT, Some(t0), None, false));
        // One came with nothing drawn: the picture stays, and the safety deadline ends it.
        assert!(!restore_live_frame_settled(t0 + RESTORE_LIVE_WAIT, Some(t0), None, true));
        // A fresh frame arrived: hold until its crossfade is done, even past the wait.
        let at = t0 + ms(130);
        assert!(!restore_live_frame_settled(t0 + ms(180), Some(t0), Some(at), false));
        assert!(restore_live_frame_settled(at + RESTORE_LIVE_CROSSFADE, Some(t0), Some(at), true));
    }

    #[test]
    fn genie_restore_handoff_respects_time_frames_and_safety_timeout() {
        let t0 = Instant::now();
        let deadline = t0 + RESTORE_HANDOFF_SAFETY_TIMEOUT;

        // Unconfirmed before deadline -> keep holding overlay.
        assert!(!should_retire_genie_restore(t0 + Duration::from_millis(50), None, 0, deadline));
        // Unconfirmed at deadline -> safety timeout retires cleanly.
        assert!(should_retire_genie_restore(deadline, None, 0, deadline));

        // Confirmed early (e.g. t0 - 100ms) -> still requires at least 3 frames.
        let early_confirm = t0.checked_sub(Duration::from_millis(100)).unwrap_or(t0);
        assert!(!should_retire_genie_restore(t0, Some(early_confirm), 2, deadline));
        if t0.saturating_duration_since(early_confirm) >= RESTORE_MIN_POST_CONFIRM_HOLD {
            assert!(should_retire_genie_restore(t0, Some(early_confirm), 3, deadline));
        }

        // Confirmed late (at t0) -> holds until BOTH 80 ms AND >= 3 frames (safe at 240 Hz!).
        assert!(!should_retire_genie_restore(t0 + Duration::from_millis(50), Some(t0), 6, deadline));
        assert!(should_retire_genie_restore(t0 + Duration::from_millis(82), Some(t0), 3, deadline));
    }

    /// How much of the overlay shows, of 255.
    fn opacity(renderer: &OverlayRenderer) -> u8 {
        let mut alpha = 1;
        // SAFETY: Plain read of the test's own window.
        unsafe {
            windows::Win32::UI::WindowsAndMessaging::GetLayeredWindowAttributes(
                renderer.overlay_hwnd,
                None,
                Some(&raw mut alpha),
                None,
            )
        }
        .expect("layered");
        alpha
    }

    /// Ctrl+W may close a window or one of its tabs: nothing shows until the window goes, and then
    /// its picture is there without a frame being drawn.
    #[test]
    fn a_close_drawn_ahead_is_unseen_until_its_window_goes() {
        use crate::dwm_capture::create_immutable_bgra_srv;
        use windows::Win32::UI::WindowsAndMessaging::GetDesktopWindow;
        use windows::core::Interface;

        let Some(mut renderer) = OverlayRenderer::new() else {
            return;
        };
        let wp = create_immutable_bgra_srv(renderer.dcomp().device(), 8, 8, &[0xFFFF_FFFF; 64]).unwrap();
        // SAFETY: Valid SRV created above from a 2D texture.
        let texture = unsafe { wp.srv.GetResource() }.unwrap().cast().unwrap();
        let picture = GpuTexture { _texture: texture, srv: wp.srv, bytes: 256 };
        // On no display.
        let at = ScreenRect::new(-30_000, -30_000, 32, 24);
        let close = |hwnd: isize, until: Instant| ActiveAnimation {
            hwnd,
            kind: AnimKind::ScaleClose,
            started: false,
            started_at: Instant::now(),
            duration: AnimKind::ScaleClose.duration(),
            monitor_bounds: at,
            src_rect: at,
            dst_rect: at,
            primary_tex: picture.clone(),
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
            hold: Some(Hold { watch: HoldWatch::Close, bounds: at, deadline: until, enabled: false }),
        };
        let (now, soon) = (Instant::now(), Instant::now() + Duration::from_secs(60));

        // One that stays: unseen, no frame asked for, and let go of in time.
        // SAFETY: Plain read.
        let stays = unsafe { GetDesktopWindow() }.0 as isize;
        let mut staying = close(stays, soon);
        staying.hold = staying.hold.map(|hold| Hold {
            bounds: extended_frame_bounds(HWND(stays as *mut c_void)).unwrap_or_default(),
            ..hold
        });
        assert!(renderer.arm_close(staying));
        assert_eq!((renderer.armed(), renderer.has_active(), opacity(&renderer)), (Some(stays), false, 0));
        assert_eq!(renderer.armed_deadline(), Some(soon));
        assert!(!renderer.armed_window_went(now));
        assert_eq!(renderer.armed(), Some(stays));
        assert!(!renderer.armed_window_went(soon));
        assert_eq!((renderer.armed(), renderer.visible, opacity(&renderer)), (None, false, 255));
        assert!(!renderer.reveal_close(None, Duration::ZERO));

        // One that goes (there is no such window): its close is on, and the overlay seen.
        let gone = 0x5678;
        assert!(renderer.arm_close(close(gone, soon)));
        assert!(renderer.keep_armed(gone, soon) && !renderer.keep_armed(stays, soon));
        assert!(renderer.armed_window_went(now));
        assert!(renderer.reveal_close(None, Duration::from_millis(40)));
        assert_eq!((renderer.armed(), renderer.visible, opacity(&renderer)), (None, true, 255));
        assert!(renderer.has_active_kind_for(gone, AnimKind::ScaleClose));
        assert!(!renderer.arm_close(close(gone, soon)), "over an animation");
        renderer.cancel_all();

        // A Mako app that asks as it closes: its picture stays over it until its window goes.
        let asked = close(gone, soon);
        let hold = asked.hold;
        assert!(renderer.arm_close(asked));
        assert!(renderer.reveal_close(hold, Duration::ZERO) && renderer.all_active_held());
        let _ = renderer.render_frame(Instant::now());
        assert!(renderer.has_active() && !renderer.all_active_held());
        renderer.cancel_all();

        // Another animation takes the overlay over, whole.
        assert!(renderer.arm_close(close(gone, soon)));
        renderer.push_animation(close(0x9ABC, soon));
        assert_eq!((renderer.armed(), opacity(&renderer)), (None, 255));
        renderer.cancel_all();
    }

    #[test]
    fn overlay_prewarm_frame_zero_flush_and_provisional_close_lifecycle() {
        use crate::dwm_capture::create_immutable_bgra_srv;
        use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
        use windows::core::Interface;

        let Some(mut renderer) = OverlayRenderer::new() else {
            return;
        };
        assert!(renderer.gpu_event_query.is_some());

        let bounds = ScreenRect::new(0, 0, 320, 240);
        renderer.prewarm_surface(bounds);
        assert!(renderer.surface.is_some());
        assert!(!renderer.visible);
        assert!(!renderer.has_active());

        let bgra = vec![0xFFFF_FFFFu32; 64 * 64];
        let wp = create_immutable_bgra_srv(renderer.dcomp().device(), 64, 64, &bgra)
            .expect("immutable test texture");
        // SAFETY: Valid SRV created above from a 2D texture.
        let tex: ID3D11Texture2D = unsafe { wp.srv.GetResource() }
            .expect("srv resource")
            .cast()
            .expect("texture2d cast");
        let gpu_tex = GpuTexture {
            _texture: tex,
            srv: wp.srv,
            bytes: 64 * 64 * 4,
        };

        let t0 = Instant::now();
        let anim = ActiveAnimation {
            hwnd: 0x1234,
            kind: AnimKind::GenieMinimize,
            started: false,
            started_at: t0,
            duration: AnimKind::GenieMinimize.duration(),
            monitor_bounds: bounds,
            src_rect: ScreenRect::new(40, 40, 200, 140),
            dst_rect: ScreenRect::new(130, 210, 40, 30),
            primary_tex: gpu_tex.clone(),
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
        };
        let started_at = renderer.present_frame_zero_and_flush(anim);
        let flush_ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert!(started_at.is_some());
        assert!(renderer.visible);
        assert!(renderer.has_active_kind_for(0x1234, AnimKind::GenieMinimize));
        assert!(!renderer.has_active_kind_for(0x1234, AnimKind::ScaleMaximize));
        assert!(flush_ms < 200.0, "Frame 0 flush took too long: {flush_ms:.2} ms");
        eprintln!("present_frame_zero_and_flush elapsed={flush_ms:.2}ms");

        // Cancel clears active slots and hides overlay cleanly.
        renderer.cancel_all();
        assert!(!renderer.visible);
        assert!(!renderer.has_active());

        // Provisional ScaleClose cancel hides overlay immediately (B8: zero ghost frame).
        let now = Instant::now();
        renderer.push_animation(ActiveAnimation {
            hwnd: 0x5678,
            kind: AnimKind::ScaleClose,
            started: false,
            started_at: now,
            duration: AnimKind::ScaleClose.duration(),
            monitor_bounds: bounds,
            src_rect: ScreenRect::new(20, 20, 160, 120),
            dst_rect: ScreenRect::new(20, 20, 160, 120),
            primary_tex: gpu_tex.clone(),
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
            provisional_close_until: Some(now + Duration::from_millis(40)),
            glide: None,
            needs_close_cleanup: true,
            hold: None,
        });
        let _ = renderer.render_frame(now);
        assert!(renderer.visible);
        assert!(renderer.cancel_provisional_close(0x5678));
        assert!(!renderer.has_active());
        assert!(!renderer.visible);

        // Provisional ScaleClose promotion keeps animation running and clears `needs_close_cleanup` (B5).
        renderer.push_animation(ActiveAnimation {
            hwnd: 0x9ABC,
            kind: AnimKind::ScaleClose,
            started: false,
            started_at: now,
            duration: AnimKind::ScaleClose.duration(),
            monitor_bounds: bounds,
            src_rect: ScreenRect::new(20, 20, 160, 120),
            dst_rect: ScreenRect::new(20, 20, 160, 120),
            primary_tex: gpu_tex.clone(),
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
            provisional_close_until: Some(now + Duration::from_millis(40)),
            glide: None,
            needs_close_cleanup: true,
            hold: None,
        });
        assert!(renderer.promote_provisional_close(0x9ABC));
        // Frame 0 anchors `started_at = now`; subsequent frame at `now + 500ms` retires it.
        let _ = renderer.render_frame(now);
        assert!(renderer.has_active());
        let report = renderer.render_frame(now + Duration::from_millis(500));
        assert!(report.completed_closes.is_empty());
        assert!(!renderer.has_active());
        assert!(!renderer.visible);

        // Unpromoted hide-to-tray provisional ScaleClose emits `completed_closes` on completion.
        renderer.push_animation(ActiveAnimation {
            hwnd: 0xBEEF,
            kind: AnimKind::ScaleClose,
            started: false,
            started_at: now,
            duration: AnimKind::ScaleClose.duration(),
            monitor_bounds: bounds,
            src_rect: ScreenRect::new(20, 20, 160, 120),
            dst_rect: ScreenRect::new(20, 20, 160, 120),
            primary_tex: gpu_tex,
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
            provisional_close_until: Some(now + Duration::from_millis(40)),
            glide: None,
            needs_close_cleanup: true,
            hold: None,
        });
        let _ = renderer.render_frame(now);
        let report = renderer.render_frame(now + Duration::from_millis(500));
        assert_eq!(report.completed_closes, vec![0xBEEF]);
        assert!(!renderer.has_active());
        assert!(!renderer.visible);
    }

    fn test_texture(device: &ID3D11Device, w: u32, h: u32, pixels: &[u32]) -> GpuTexture {
        use crate::dwm_capture::create_immutable_bgra_srv;
        use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
        use windows::core::Interface;
        let wp = create_immutable_bgra_srv(device, w, h, pixels).expect("test texture");
        // SAFETY: Valid SRV created above from a 2D texture.
        let tex: ID3D11Texture2D = unsafe { wp.srv.GetResource() }
            .expect("srv resource")
            .cast()
            .expect("texture2d cast");
        GpuTexture {
            _texture: tex,
            srv: wp.srv,
            bytes: (w * h * 4) as usize,
        }
    }

    /// Draws `anim` at `progress` on a cleared offscreen target the size of `overlay` and reads
    /// it back, row by row (BGRA as `u32`).
    fn draw_offscreen(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        pipeline: &GpuAnimPipeline,
        overlay: ScreenRect,
        anim: &ActiveAnimation,
        progress: f32,
        now: Instant,
    ) -> Vec<u32> {
        read_back(device, context, overlay, |rtv| {
            pipeline.draw_animation(context, rtv, overlay, anim, progress, now);
        })
    }

    fn read_back(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        overlay: ScreenRect,
        draw: impl FnOnce(&ID3D11RenderTargetView),
    ) -> Vec<u32> {
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_BIND_RENDER_TARGET, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ,
            D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
        };
        use windows::Win32::Graphics::Dxgi::Common::{
            DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
        };

        let target_desc = D3D11_TEXTURE2D_DESC {
            Width: overlay.width as u32,
            Height: overlay.height as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let staging_desc = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..target_desc
        };
        // SAFETY: Test-owned textures on a live device; the mapped rows are read within bounds.
        unsafe {
            let mut target = None;
            device
                .CreateTexture2D(&target_desc, None, Some(&mut target))
                .expect("target");
            let target = target.unwrap();
            let mut rtv = None;
            device
                .CreateRenderTargetView(&target, None, Some(&mut rtv))
                .expect("rtv");
            let rtv = rtv.unwrap();
            context.ClearRenderTargetView(&rtv, &[0.0, 0.0, 0.0, 0.0]);
            draw(&rtv);

            let mut staging = None;
            device
                .CreateTexture2D(&staging_desc, None, Some(&mut staging))
                .expect("staging");
            let staging = staging.unwrap();
            context.CopyResource(&staging, &target);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .expect("map");
            let mut out = vec![0u32; (overlay.width * overlay.height) as usize];
            for y in 0..overlay.height as usize {
                let row = mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize);
                std::ptr::copy_nonoverlapping(
                    row.cast::<u32>(),
                    out.as_mut_ptr().add(y * overlay.width as usize),
                    overlay.width as usize,
                );
            }
            context.Unmap(&staging, 0);
            out
        }
    }

    #[test]
    fn a_screen_copy_is_left_out_under_the_docks_glass() {
        let Some(dcomp) = DCompAlone::new() else {
            return;
        };
        let device = dcomp.device();
        // SAFETY: Immediate context of a live device, used only on this test thread.
        let context = unsafe { device.GetImmediateContext() }.expect("immediate context");
        let mut pipeline = GpuAnimPipeline::new(device).expect("pipeline");

        let overlay = ScreenRect::new(100, 200, 96, 96);
        let screen = test_texture(device, 96, 96, &vec![0xFF40_6080; 96 * 96]);
        let window = test_texture(device, 8, 8, &[0xFFFF_FFFF; 64]);
        let now = Instant::now();
        let anim = ActiveAnimation {
            hwnd: 0x1234,
            kind: AnimKind::ScaleActivate,
            started: true,
            started_at: now,
            duration: AnimKind::ScaleActivate.duration(),
            monitor_bounds: overlay,
            src_rect: ScreenRect::new(110, 210, 8, 8),
            dst_rect: ScreenRect::new(110, 210, 8, 8),
            primary_tex: window,
            secondary_tex: None,
            secondary_attached_at: None,
            backdrop_tex: Some(screen),
            backdrop_rect: overlay,
            glass_patch: None,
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
            hold: None,
        };
        // The Docks' glass, in screen pixels: the main one's on another display, and the one
        // along the bottom of the overlay.
        pipeline.shell_glass = vec![
            ScreenRect::new(2130, 270, 40, 16),
            ScreenRect::new(130, 270, 40, 16),
        ];
        // Frame 0: the window is not drawn yet, only the screen copy.
        let pixels = draw_offscreen(device, &context, &pipeline, overlay, &anim, 0.0, now);
        let at = |x: i32, y: i32| pixels[((y - overlay.y) * overlay.width + (x - overlay.x)) as usize];

        assert_eq!(at(150, 278), 0, "under the glass the real screen shows");
        assert_eq!(at(130 - SHELL_GLASS_MARGIN, 270 - SHELL_GLASS_MARGIN), 0, "and around its edge");
        assert_eq!(at(150, 240), 0xFF40_6080, "the copy everywhere else");
        assert_eq!(at(130 - SHELL_GLASS_MARGIN - 1, 278), 0xFF40_6080, "just outside the margin");

        pipeline.shell_glass = Vec::new();
        let pixels = draw_offscreen(device, &context, &pipeline, overlay, &anim, 0.0, now);
        assert_eq!(
            pixels[((278 - overlay.y) * overlay.width + (150 - overlay.x)) as usize],
            0xFF40_6080,
            "with no Dock known the copy is whole"
        );
    }

    #[test]
    fn the_docks_glass_keeps_what_it_saw_while_a_window_comes_forward() {
        let Some(dcomp) = DCompAlone::new() else {
            return;
        };
        let device = dcomp.device();
        // SAFETY: Immediate context of a live device, used only on this test thread.
        let context = unsafe { device.GetImmediateContext() }.expect("immediate context");
        let mut pipeline = GpuAnimPipeline::new(device).expect("pipeline");

        let overlay = ScreenRect::new(100, 200, 96, 96);
        let now = Instant::now();
        // The glass saw green behind it before the click; the screen copy has the Dock in it.
        let patch_rect = ScreenRect::new(124, 264, 52, 28);
        let mut anim = ActiveAnimation {
            hwnd: 0x1234,
            kind: AnimKind::ScaleActivate,
            started: true,
            started_at: now,
            duration: AnimKind::ScaleActivate.duration(),
            monitor_bounds: overlay,
            src_rect: ScreenRect::new(110, 210, 8, 8),
            dst_rect: ScreenRect::new(110, 210, 8, 8),
            primary_tex: test_texture(device, 8, 8, &[0xFFFF_FFFF; 64]),
            secondary_tex: None,
            secondary_attached_at: None,
            backdrop_tex: Some(test_texture(device, 96, 96, &vec![0xFF40_6080; 96 * 96])),
            backdrop_rect: overlay,
            glass_patch: Some(GlassPatch {
                tex: test_texture(device, 52, 28, &vec![0xFF00_C000; 52 * 28]),
                rect: patch_rect,
            }),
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
            hold: None,
        };
        pipeline.shell_glass = vec![ScreenRect::new(130, 270, 40, 16)];
        let pixels = draw_offscreen(device, &context, &pipeline, overlay, &anim, 0.0, now);
        let at =
            |x: i32, y: i32| pixels[((y - overlay.y) * overlay.width + (x - overlay.x)) as usize];

        assert_eq!(
            at(150, 278),
            0xFF00_C000,
            "under the glass: what it saw before"
        );
        assert_eq!(at(124, 264), 0xFF00_C000, "across the whole hole");
        assert_eq!(at(150, 240), 0xFF40_6080, "the screen copy everywhere else");

        // The Dock's glass has moved since (sliding away): beyond the patch the hole stays clear.
        pipeline.shell_glass = vec![ScreenRect::new(130, 270, 60, 16)];
        let pixels = draw_offscreen(device, &context, &pipeline, overlay, &anim, 0.0, now);
        let at =
            |x: i32, y: i32| pixels[((y - overlay.y) * overlay.width + (x - overlay.x)) as usize];
        assert_eq!(at(150, 278), 0xFF00_C000);
        assert_eq!(at(185, 278), 0, "past the patch the real screen shows");

        // Without a patch the hole is clear, as before.
        anim.glass_patch = None;
        let pixels = draw_offscreen(device, &context, &pipeline, overlay, &anim, 0.0, now);
        assert_eq!(
            pixels[((278 - overlay.y) * overlay.width + (150 - overlay.x)) as usize],
            0
        );
    }

    /// What reaches the glass: the window as it is on screen, fainter as it turns into the
    /// funnel, and nothing of it after that.
    #[test]
    fn the_docks_glass_sees_a_genie_as_the_screen_does_until_it_is_a_funnel() {
        let Some(dcomp) = DCompAlone::new() else {
            return;
        };
        let device = dcomp.device();
        // SAFETY: Immediate context of a live device, used only on this test thread.
        let context = unsafe { device.GetImmediateContext() }.expect("immediate context");
        let pipeline = GpuAnimPipeline::new(device).expect("pipeline");

        let overlay = ScreenRect::new(0, 0, 96, 96);
        let window = ScreenRect::new(16, 12, 64, 40);
        let icon = ScreenRect::new(36, 76, 16, 16);
        let now = Instant::now();
        let mut anim = ActiveAnimation {
            hwnd: 0x1234,
            kind: AnimKind::GenieRestore,
            started: true,
            started_at: now,
            duration: AnimKind::GenieRestore.duration(),
            monitor_bounds: overlay,
            src_rect: window,
            dst_rect: icon,
            primary_tex: test_texture(device, 64, 40, &[0xFFFF_FFFF; 64 * 40]),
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
        };
        for kind in [AnimKind::GenieRestore, AnimKind::GenieMinimize] {
            anim.kind = kind;
            for step in 0..=20 {
                let progress = step as f32 / 20.0;
                let screen = draw_offscreen(device, &context, &pipeline, overlay, &anim, progress, now);
                let glass = read_back(device, &context, overlay, |rtv| {
                    pipeline.draw_for_dock_glass(&context, rtv, overlay, &anim, progress, now);
                });
                let opacity = dock_glass_opacity(kind, progress);
                for (i, (seen, shown)) in glass.iter().zip(&screen).enumerate() {
                    let seen = (seen >> 24) as f32;
                    let want = if opacity > 0.0 { (shown >> 24) as f32 * opacity } else { 0.0 };
                    let (x, y) = (i as i32 % overlay.width, i as i32 / overlay.width);
                    assert!(
                        (seen - want).abs() <= 2.0,
                        "{kind:?} at {progress}: alpha {seen} at ({x},{y}), not {want}"
                    );
                }
            }
        }
    }

    /// The last restore frame sits exactly on the real window, so it must be the capture pixel
    /// for pixel: any resampling or edge fade shows as a soft frame the moment the window
    /// takes over.
    #[test]
    fn the_last_restore_frame_is_the_capture_pixel_for_pixel() {
        let Some(dcomp) = DCompAlone::new() else {
            return;
        };
        let device = dcomp.device();
        // SAFETY: Immediate context of a live device, used only on this test thread.
        let context = unsafe { device.GetImmediateContext() }.expect("immediate context");
        let pipeline = GpuAnimPipeline::new(device).expect("pipeline");

        // A one-pixel checkerboard: any sub-pixel resampling turns it grey.
        let (tw, th) = (64u32, 40u32);
        let pattern: Vec<u32> = (0..tw * th)
            .map(|i| {
                if (i % tw + i / tw) % 2 == 0 {
                    0xFFFF_FFFF
                } else {
                    0xFF10_2030
                }
            })
            .collect();
        let primary = test_texture(device, tw, th, &pattern);

        let overlay = ScreenRect::new(0, 0, 96, 96);
        let window = ScreenRect::new(16, 12, tw as i32, th as i32);
        let now = Instant::now();
        let anim = ActiveAnimation {
            hwnd: 0x1234,
            kind: AnimKind::GenieRestore,
            started: true,
            started_at: now,
            duration: AnimKind::GenieRestore.duration(),
            monitor_bounds: overlay,
            src_rect: window,
            dst_rect: ScreenRect::new(36, 80, 16, 16),
            primary_tex: primary,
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
        };

        let pixels = draw_offscreen(device, &context, &pipeline, overlay, &anim, 1.0, now);

        let mut wrong = Vec::new();
        for y in 0..th as i32 {
            for x in 0..tw as i32 {
                let got = pixels[((window.y + y) * overlay.width + window.x + x) as usize];
                let want = pattern[(y as u32 * tw + x as u32) as usize];
                if got != want {
                    wrong.push((x, y, format!("{got:08X}"), format!("{want:08X}")));
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{} of {} pixels differ from the capture, first: {:?}",
            wrong.len(),
            tw * th,
            &wrong[..wrong.len().min(6)]
        );
    }

    #[test]
    fn scale_quad_matches_capture_pixel_for_pixel_and_skips_zero_alpha_pass() {
        let Some(dcomp) = DCompAlone::new() else {
            return;
        };
        let device = dcomp.device();
        // SAFETY: Immediate context of a live device, used only on this test thread.
        let context = unsafe { device.GetImmediateContext() }.expect("immediate context");
        let mut pipeline = GpuAnimPipeline::new(device).expect("pipeline");

        assert!(!anim_mesh_visible(AnimKind::ScaleActivate, 0.5, Some(HoldWatch::Launch)));
        assert!(!anim_mesh_visible(AnimKind::ScaleActivate, 0.0, None));
        assert!(anim_mesh_visible(AnimKind::ScaleActivate, 0.25, None));
        assert!(!anim_mesh_visible(AnimKind::ScaleOpen, 0.0, None));
        assert!(!anim_mesh_visible(AnimKind::ScaleClose, 1.0, None));
        assert!(anim_mesh_visible(AnimKind::ScaleClose, 0.0, None));
        assert!(!anim_mesh_visible(AnimKind::GenieRestore, 0.0, None));
        assert!(anim_mesh_visible(AnimKind::GenieMinimize, 0.0, None));
        assert!(AnimKind::GenieMinimize.uses_curved_mesh());
        assert!(AnimKind::GenieRestore.uses_curved_mesh());
        assert!(!AnimKind::ScaleActivate.uses_curved_mesh());
        assert!(!AnimKind::ScaleClose.uses_curved_mesh());

        let (tw, th) = (48u32, 32u32);
        let pattern: Vec<u32> = (0..tw * th)
            .map(|i| if (i % tw + i / tw) % 2 == 0 { 0xFFFF_FFFF } else { 0xFF18_3048 })
            .collect();
        let primary = test_texture(device, tw, th, &pattern);
        let backdrop = test_texture(device, 96, 96, &vec![0xFF20_5080; 96 * 96]);
        let overlay = ScreenRect::new(0, 0, 96, 96);
        let window = ScreenRect::new(24, 24, tw as i32, th as i32);
        let now = Instant::now();

        // 1. ScaleActivate at progress = 1.0 using 2-triangle quad + linear sampler is pixel-exact.
        let mut anim = ActiveAnimation {
            hwnd: 0x42,
            kind: AnimKind::ScaleActivate,
            started: true,
            started_at: now,
            duration: AnimKind::ScaleActivate.duration(),
            monitor_bounds: overlay,
            src_rect: window,
            dst_rect: activate_start_rect(window, false),
            primary_tex: primary,
            secondary_tex: None,
            secondary_attached_at: None,
            backdrop_tex: Some(backdrop.clone()),
            backdrop_rect: overlay,
            glass_patch: Some(GlassPatch {
                tex: backdrop.clone(),
                rect: overlay,
            }),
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
            hold: None,
        };
        // Even with a Dock glass rect present, a Dock-free GPU backdrop (same SRV over backdrop_rect)
        // must draw continuously with no transparent hole punched through it.
        pipeline.shell_glass = vec![ScreenRect::new(10, 70, 70, 20)];
        let pixels = draw_offscreen(device, &context, &pipeline, overlay, &anim, 1.0, now);
        for y in 0..th as i32 {
            for x in 0..tw as i32 {
                let got = pixels[((window.y + y) * overlay.width + window.x + x) as usize];
                let want = pattern[(y as u32 * tw + x as u32) as usize];
                assert_eq!(got, want, "Scale quad mismatch at ({x}, {y})");
            }
        }
        assert_eq!(
            pixels[(80 * overlay.width + 40) as usize],
            0xFF20_5080,
            "Dock-free GPU backdrop must stay opaque under shell_glass"
        );

        // 2. HoldWatch::Launch skips Pass 2 even if progress > 0, drawing only the backdrop.
        anim.hold = Some(Hold {
            watch: HoldWatch::Launch,
            bounds: overlay,
            deadline: now + Duration::from_secs(1),
            enabled: true,
        });
        let pixels_hold = draw_offscreen(device, &context, &pipeline, overlay, &anim, 0.5, now);
        assert!(
            pixels_hold.iter().all(|&px| px == 0xFF20_5080),
            "HoldWatch::Launch must skip Pass 2 and draw only the backdrop"
        );
    }

    #[test]
    fn scale_unmaximize_masks_real_window_with_excluded_backdrop() {
        let Some(dcomp) = DCompAlone::new() else {
            return;
        };
        let device = dcomp.device();
        let context = dcomp.immediate_context().clone();
        let pipeline = GpuAnimPipeline::new(device).expect("pipeline");

        let overlay = ScreenRect::new(0, 0, 120, 100);
        let src = overlay;
        let dst = ScreenRect::new(50, 30, 50, 40);
        // Premultiplied ~50% translucent window (e.g. Liquid Glass) over opaque green backdrop.
        let win_tex = test_texture(device, 50, 40, &[0x8040_2010; 50 * 40]);
        let bg_tex = test_texture(device, 120, 100, &[0xFF10_9020; 120 * 100]);
        let now = Instant::now();
        let anim = ActiveAnimation {
            hwnd: 0x2222,
            kind: AnimKind::ScaleUnmaximize,
            started: true,
            started_at: now,
            duration: AnimKind::ScaleUnmaximize.duration(),
            monitor_bounds: overlay,
            src_rect: src,
            dst_rect: dst,
            primary_tex: win_tex,
            secondary_tex: None,
            secondary_attached_at: None,
            backdrop_tex: Some(bg_tex),
            backdrop_rect: dst,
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
        };
        let pixels = draw_offscreen(device, &context, &pipeline, overlay, &anim, 1.0, now);
        // Inside `dst`/`backdrop_rect`, alpha must be fully opaque (0xFF) so the real window
        // underneath can never bleed through a translucent window quad.
        let inside = pixels[(50 * overlay.width + 75) as usize];
        assert_eq!(inside >> 24, 0xFF, "backdrop must keep real window fully masked: {inside:#010x}");
        // Outside both `cur_rect` and `backdrop_rect`, overlay remains transparent.
        let outside = pixels[(10 * overlay.width + 10) as usize];
        assert_eq!(outside, 0x0000_0000, "area outside animation must stay transparent");
    }

    #[test]
    fn cached_rtv_survives_presents_and_resizes_cleanly() {
        let Some(mut renderer) = OverlayRenderer::new() else {
            return;
        };
        let bounds_a = ScreenRect::new(0, 0, 240, 180);
        let bounds_b = ScreenRect::new(0, 0, 320, 200);
        let tex = test_texture(renderer.dcomp().device(), 32, 32, &[0xFF33_6699; 32 * 32]);
        let now = Instant::now();

        let make_hold = |bounds: ScreenRect| ActiveAnimation {
            hwnd: 0x7777,
            kind: AnimKind::ScaleActivate,
            started: false,
            started_at: now,
            duration: AnimKind::ScaleActivate.duration(),
            monitor_bounds: bounds,
            src_rect: bounds,
            dst_rect: bounds,
            primary_tex: tex.clone(),
            secondary_tex: None,
            secondary_attached_at: None,
            backdrop_tex: Some(tex.clone()),
            backdrop_rect: bounds,
            glass_patch: None,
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
                bounds,
                deadline: now + Duration::from_secs(1),
                enabled: true,
            }),
        };

        assert!(renderer.present_frame_zero_and_flush(make_hold(bounds_a)).is_some());
        assert!(renderer.surface_rtv.is_some());
        assert!(renderer.last_present_static);
        // Subsequent tick while static hold is unchanged skips draw/Present cleanly.
        let _ = renderer.render_frame(now + Duration::from_millis(8));
        assert!(renderer.last_present_static);

        // Resizing drops old RTV before ResizeBuffers and recreates it cleanly.
        assert!(renderer.present_frame_zero_and_flush(make_hold(bounds_b)).is_some());
        assert_eq!(renderer.surface_bounds, bounds_b);
        assert!(renderer.surface_rtv.is_some());

        renderer.cancel_all();
        assert!(renderer.surface_rtv.is_none());
        assert!(renderer.surface.is_none());
    }

    #[test]
    fn a_restore_with_no_picture_draws_its_screen_copy_where_it_was_taken() {
        // The copy covers the work area alone, while the genie's overlay spans from the window's
        // display to the Dock's: sampled against the overlay it would slide off its place.
        let work = ScreenRect::new(-1366, 28, 1366, 740);
        let overlay = ScreenRect::new(-1366, 0, 3286, 1080);
        assert_eq!(
            backdrop_uv_bounds(AnimKind::GenieRestore, work, overlay),
            [0.0, 0.0, 1.0, 1.0]
        );
        assert!(AnimKind::GenieRestore.backdrop_is_screen_copy());
        assert!(AnimKind::ScaleActivate.backdrop_is_screen_copy());
        assert!(!AnimKind::ScaleOpen.backdrop_is_screen_copy(), "a full-display backdrop");
        assert!(!AnimKind::ScaleMaximize.backdrop_is_screen_copy(), "a full-display backdrop");
    }

    #[test]
    fn monitor_backdrop_uvs_stay_pixel_locked_when_overlay_spans_multiple_monitors() {
        let mon_left = ScreenRect::new(-64, 0, 64, 48);
        let mon_right = ScreenRect::new(0, 0, 64, 48);
        let overlay = union_screen_rects(mon_left, mon_right);
        let patch = ScreenRect::new(8, 12, 48, 28);

        assert_eq!(
            backdrop_uv_bounds(AnimKind::ScaleActivate, patch, mon_right),
            [0.0, 0.0, 1.0, 1.0]
        );
        let uvs = backdrop_uv_bounds(AnimKind::ScaleMaximize, patch, mon_right);
        assert!((uvs[0] - 8.0 / 64.0).abs() < 1e-6);
        assert!((uvs[1] - 12.0 / 48.0).abs() < 1e-6);
        assert!((uvs[2] - 56.0 / 64.0).abs() < 1e-6);
        assert!((uvs[3] - 40.0 / 48.0).abs() < 1e-6);

        let Some((device, context)) = crate::dcomp::DCompContext::create_hardware(None) else {
            return;
        };
        let pipeline = GpuAnimPipeline::new(&device).expect("pipeline");
        // Paint `mon_right`'s backdrop with a distinct left/right/top/bottom quadrant pattern so
        // stretching across `overlay` would sample the wrong quadrant immediately.
        let mut bg_px = vec![0u32; 64 * 48];
        for y in 0..48usize {
            for x in 0..64usize {
                bg_px[y * 64 + x] = match (x < 32, y < 24) {
                    (true, true) => 0xFFFF_0000,   // top-left: red
                    (false, true) => 0xFF00_FF00,  // top-right: green
                    (true, false) => 0xFF00_00FF,  // bottom-left: blue
                    (false, false) => 0xFFFF_FF00, // bottom-right: yellow
                };
            }
        }
        let backdrop = test_texture(&device, 64, 48, &bg_px);
        let empty_win = test_texture(&device, 8, 8, &[0x0000_0000; 64]);
        let now = Instant::now();
        let anim = ActiveAnimation {
            hwnd: 0x8888,
            kind: AnimKind::ScaleMaximize,
            started: true,
            started_at: now,
            duration: AnimKind::ScaleMaximize.duration(),
            monitor_bounds: mon_right,
            src_rect: ScreenRect::new(0, 0, 1, 1),
            dst_rect: ScreenRect::new(0, 0, 1, 1),
            primary_tex: empty_win,
            secondary_tex: None,
            secondary_attached_at: None,
            backdrop_tex: Some(backdrop),
            backdrop_rect: patch,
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
        };
        let pixels = draw_offscreen(&device, &context, &pipeline, overlay, &anim, 0.5, now);
        let sample = |world_x: i32, world_y: i32| -> u32 {
            let ox = (world_x - overlay.x) as usize;
            let oy = (world_y - overlay.y) as usize;
            pixels[oy * overlay.width as usize + ox]
        };
        assert_eq!(sample(16, 16), 0xFFFF_0000, "top-left quadrant on right monitor");
        assert_eq!(sample(48, 16), 0xFF00_FF00, "top-right quadrant on right monitor");
        assert_eq!(sample(16, 32), 0xFF00_00FF, "bottom-left quadrant on right monitor");
        assert_eq!(sample(48, 32), 0xFFFF_FF00, "bottom-right quadrant on right monitor");
    }
}

#[cfg(test)]
mod hold_tests {
    use super::*;

    fn hold(watch: HoldWatch, now: Instant) -> Hold {
        Hold {
            watch,
            bounds: ScreenRect::new(10, 20, 800, 600),
            deadline: now + Duration::from_millis(150),
            enabled: true,
        }
    }

    #[test]
    fn a_launch_cover_waits_for_its_hidden_window_until_the_deadline() {
        let now = Instant::now();
        let cover = hold(HoldWatch::Launch, now);
        // The window it waits for is hidden ("gone"), elsewhere, or not even known: it waits.
        assert_eq!(hold_outcome(&cover, now, false, true, false, None), HoldOutcome::Wait);
        assert_eq!(
            hold_outcome(&cover, now, false, true, false, Some(ScreenRect::new(0, 0, 50, 50))),
            HoldOutcome::Wait
        );
        assert_eq!(hold_outcome(&cover, now, true, false, false, None), HoldOutcome::Wait);
        assert_eq!(
            hold_outcome(&cover, cover.deadline, false, true, false, None),
            HoldOutcome::Drop
        );
    }

    #[test]
    fn a_held_frame_follows_what_the_window_does() {
        let now = Instant::now();
        let b = Some(ScreenRect::new(10, 20, 800, 600));
        let either = hold(HoldWatch::Either, now);
        assert_eq!(hold_outcome(&either, now, false, false, false, b), HoldOutcome::Wait);
        assert_eq!(hold_outcome(&either, now, true, false, false, b), HoldOutcome::Minimized);
        assert_eq!(hold_outcome(&either, now, false, true, false, None), HoldOutcome::Closed);
        // Maximized or dragged: let go at once, the window is changing under the frame.
        let moved = Some(ScreenRect::new(0, 0, 1920, 1032));
        assert_eq!(hold_outcome(&either, now, false, false, false, moved), HoldOutcome::Drop);
        // Nothing happened: let go at the deadline.
        let late = now + Duration::from_millis(151);
        assert_eq!(hold_outcome(&either, late, false, false, false, b), HoldOutcome::Drop);
    }

    #[test]
    fn a_known_button_only_waits_for_its_own_action() {
        let now = Instant::now();
        let min = hold(HoldWatch::Minimize, now);
        assert_eq!(hold_outcome(&min, now, false, true, false, None), HoldOutcome::Drop);
        let close = hold(HoldWatch::Close, now);
        // It asks something first: the question is not to be covered. Gone is gone all the same.
        let there = Some(close.bounds);
        assert_eq!(hold_outcome(&close, now, false, false, true, there), HoldOutcome::Drop);
        assert_eq!(hold_outcome(&close, now, false, true, true, None), HoldOutcome::Closed);
        assert_eq!(hold_outcome(&close, now, true, false, false, None), HoldOutcome::Drop);
        assert_eq!(hold_outcome(&close, now, false, true, false, None), HoldOutcome::Closed);
    }
}
