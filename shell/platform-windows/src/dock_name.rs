//! The bubble of Liquid Glass with the name of the Dock icon the pointer is on
//! (`shell_ui::NameBubble`).
//!
//! It has a thread and a window of its own, so the Dock spends nothing on it while it moves but
//! saying where its icon is. The window covers all of the part of the display such a bubble can come
//! up on and only what is drawn in it moves; it lets every click through, and is not there while
//! nothing is named. It is seen by screen captures, and left out of what the shell's own glass is
//! seen through. At rest nothing is drawn, and after a while with nothing to name its surfaces go.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use shell_core::{DockPosition, ScreenRect};
use shell_ui::{NAME_HEIGHT_DIP, NAME_MAX_TEXT_DIP, NAME_SHADOW_DIP, NAME_TEXT_DIP, NameBubble, NamePose, RectF};
use tidal_glass::math::Vec2;
use tidal_glass::tidal_glass::GlassShape;
use windows::Win32::Foundation::{COLORREF, HANDLE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::INFINITE;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, HWND_TOPMOST, IDC_ARROW,
    LWA_ALPHA, LoadCursorW, MA_NOACTIVATE, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx,
    PM_REMOVE, PeekMessageW, QS_ALLINPUT, RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetLayeredWindowAttributes, SetWindowPos, ShowWindow,
    WM_ERASEBKGND, WM_MOUSEACTIVATE, WM_PAINT, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

use crate::alerts::AlertLook;
use crate::comp_backdrop::HostBackdrop;
use crate::dcomp::DCompContext;
use crate::display_clock::display_period;
use crate::dock_capture::CaptureSource;
use crate::dwm_capture::WakeEvent;
use crate::glass_menu::HighResTimer;
use crate::glass_menu::gpu::{GlassText, MenuMaterial, MenuShader};
use crate::live_backdrop::WM_APP_LIVE_FRAME;
use crate::menu_bar_icons::sd_rounded_box;
use crate::menu_styler::MenuPalette;
use crate::tracker::ComStaGuard;
use crate::ui_text::{self, Align, TextStyle};

/// After so long with nothing named its window goes, with its surfaces and its place in the capture.
const RESTS_AFTER: Duration = Duration::from_secs(60);
/// The longest it waits, before it is shown, for what is behind it.
const FIRST_BACKDROP: Duration = Duration::from_millis(12);
/// So small a thing floats low: how much of a menu's shadow it casts.
const CAST: f32 = 0.45;
const PLAIN_BLUR: f32 = 8.0;

/// Where a Dock's names come up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NameStage {
    /// The part of the display they can be on (`shell_ui::name_stage`).
    pub rect: ScreenRect,
    pub display: ScreenRect,
    pub scale: f32,
    pub position: DockPosition,
}

/// An icon with its name shown.
#[derive(Clone, Debug, PartialEq)]
struct Named {
    name: Arc<str>,
    /// On the screen, where the bubble points at.
    at: (f32, f32),
    stage: NameStage,
}

#[derive(Default)]
struct Wanted {
    named: Option<Named>,
    capture: Option<CaptureSource>,
    look: Option<Box<AlertLook>>,
    quit: bool,
}

struct Shared {
    wanted: Mutex<Wanted>,
    /// There is something in it not looked at yet.
    fresh: AtomicBool,
    wake: WakeEvent,
}

impl Shared {
    fn tell(&self, change: impl FnOnce(&mut Wanted)) {
        if let Ok(mut wanted) = self.wanted.lock() {
            change(&mut wanted);
        }
        if !self.fresh.swap(true, Ordering::AcqRel) {
            self.wake.signal();
        }
    }
}

/// The names of one Dock's icons.
pub struct DockNameService {
    shared: Arc<Shared>,
    /// What it was told last.
    told: Option<Named>,
    thread: Option<JoinHandle<()>>,
}

impl DockNameService {
    pub fn start(look: AlertLook) -> Option<Self> {
        let shared = Arc::new(Shared {
            wanted: Mutex::default(),
            fresh: AtomicBool::new(false),
            wake: WakeEvent::new().ok()?,
        });
        let seen = Arc::clone(&shared);
        let thread = std::thread::Builder::new()
            .name("mako-dock-name".into())
            .spawn(move || run(&seen, look))
            .ok()?;
        Some(Self { shared, told: None, thread: Some(thread) })
    }

    /// Names the icon that ends at `at` on the screen. Its glass is seen through `capture`, the
    /// Dock's. Called with each of the Dock's frames: what is the same as before costs nothing.
    pub fn show(
        &mut self,
        name: &str,
        at: (f32, f32),
        stage: NameStage,
        capture: impl FnOnce() -> Option<CaptureSource>,
    ) {
        let name = match &self.told {
            Some(told) if *told.name == *name => {
                if (told.at, told.stage) == (at, stage) {
                    return;
                }
                Arc::clone(&told.name)
            }
            _ => Arc::from(name),
        };
        let new = self.told.is_none().then(capture);
        let named = Named { name, at, stage };
        self.told = Some(named.clone());
        self.shared.tell(|wanted| {
            wanted.named = Some(named);
            if let Some(capture) = new {
                wanted.capture = capture;
            }
        });
    }

    pub fn hide(&mut self) {
        if self.told.take().is_some() {
            self.shared.tell(|wanted| wanted.named = None);
        }
    }

    pub fn set_look(&self, look: AlertLook) {
        self.shared.tell(|wanted| wanted.look = Some(Box::new(look)));
    }
}

impl Drop for DockNameService {
    fn drop(&mut self) {
        self.shared.tell(|wanted| wanted.quit = true);
        if let Some(thread) = self.thread.take() {
            crate::msg_wait::join_answering_messages(thread, Instant::now() + Duration::from_secs(2));
        }
    }
}

thread_local! {
    /// What is behind changed.
    static LIVE_FRAME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            // SAFETY: This thread's own window, which draws through DirectComposition.
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            return LRESULT(0);
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_APP_LIVE_FRAME => {
            LIVE_FRAME.set(true);
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: Default processing of this thread's own window.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn make_window(r: ScreenRect) -> Option<HWND> {
    static CLASS_THERE: OnceLock<()> = OnceLock::new();
    // SAFETY: The class is registered once, and its windows belong to the thread that makes them.
    unsafe {
        let module = GetModuleHandleW(None).ok()?;
        CLASS_THERE.get_or_init(|| {
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(window_proc),
                hInstance: module.into(),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                lpszClassName: w!("MakoDockName"),
                ..Default::default()
            };
            RegisterClassExW(&class);
        });
        // Only with both of layered and transparent does the pointer go on to the icons below it:
        // with this window under it the Dock would take it for gone, and hide.
        let hwnd = CreateWindowExW(
            WS_EX_NOACTIVATE
                | WS_EX_LAYERED
                | WS_EX_TRANSPARENT
                | WS_EX_NOREDIRECTIONBITMAP
                | WS_EX_TOPMOST
                | WS_EX_TOOLWINDOW,
            w!("MakoDockName"),
            w!("Mako Dock Name"),
            WS_POPUP,
            r.x,
            r.y,
            r.width,
            r.height,
            None,
            None,
            Some(module.into()),
            None,
        )
        .ok()?;
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        Some(hwnd)
    }
}

struct OwnWindow(HWND);

impl Drop for OwnWindow {
    fn drop(&mut self) {
        // SAFETY: This thread's own window.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

enum Glass {
    Shader(Box<MenuShader>),
    /// With no view of the desktop to be had: the system's blur, cut out by a mask, and the
    /// letters as they are on it.
    Plain(Box<HostBackdrop>, Vec<u32>, Vec<u32>),
}

/// The window the bubble is drawn in.
struct Drawn {
    // Lets go of the window before it goes.
    glass: Glass,
    rect: ScreenRect,
    ink: Ink,
    shown: bool,
    hwnd: OwnWindow,
}

/// A name as it is written.
#[derive(Clone, PartialEq)]
struct Letters {
    name: Arc<str>,
    at: (i32, i32),
    light: bool,
}

/// The name's letters, as large as the window.
struct Ink {
    size: (usize, usize),
    pixels: Vec<u32>,
    /// Where on it there are any, and which.
    drawn: Option<(ScreenRect, Letters)>,
}

impl Ink {
    fn new(size: (usize, usize)) -> Self {
        Self { size, pixels: vec![0; size.0 * size.1], drawn: None }
    }

    /// Writes `name` in the middle of `body`, `text_width` pixels long, and says what of it to
    /// upload. It goes by whole pixels: letters between two would shimmer as it moves.
    fn write(
        &mut self,
        name: &Arc<str>,
        body: RectF,
        text_width: f32,
        scale: f32,
        light: bool,
    ) -> Option<ScreenRect> {
        let tall = (NAME_HEIGHT_DIP * scale).ceil();
        let at = (
            (body.center_x() - text_width * 0.5).round() as i32,
            (body.center_y() - tall * 0.5).round() as i32,
        );
        let letters = Letters { name: Arc::clone(name), at, light };
        if self.drawn.as_ref().is_some_and(|(_, drawn)| *drawn == letters) {
            return None;
        }
        // Letters may lean out of their line a little.
        let lean = (2.0 * scale).ceil() as i32;
        let covers = ScreenRect::new(
            at.0 - lean,
            at.1,
            text_width.ceil() as i32 + 2 * lean,
            tall as i32,
        );
        let before = self.drawn.take().map(|(before, _)| before);
        if let Some(before) = before {
            self.clear(before);
        }
        self.clear(covers);
        let (color, alpha) = if light { ((255, 255, 255), 0.96) } else { ((0, 0, 0), 0.86) };
        ui_text::draw_line(
            &mut self.pixels,
            self.size,
            name,
            RectF::new(at.0 as f32, at.1 as f32, text_width, tall),
            text_style(scale),
            Align::Left,
            ui_text::argb(color, alpha),
        );
        self.drawn = Some((covers, letters));
        Some(before.map_or(covers, |before| around(before, covers)))
    }

    fn clear(&mut self, part: ScreenRect) {
        let (w, h) = (self.size.0 as i32, self.size.1 as i32);
        let (x0, x1) = (part.x.clamp(0, w) as usize, part.right().clamp(0, w) as usize);
        for y in part.y.clamp(0, h)..part.bottom().clamp(0, h) {
            let row = y as usize * self.size.0;
            self.pixels[row + x0..row + x1.max(x0)].fill(0);
        }
    }
}

fn around(a: ScreenRect, b: ScreenRect) -> ScreenRect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    ScreenRect::new(x, y, a.right().max(b.right()) - x, a.bottom().max(b.bottom()) - y)
}

fn text_style(scale: f32) -> TextStyle {
    TextStyle::new(false, NAME_TEXT_DIP, scale)
}

/// How long `name` is, cut where it is too long for a bubble.
fn text_width(name: &str, scale: f32) -> f32 {
    ui_text::measure(name, text_style(scale)).min(NAME_MAX_TEXT_DIP * scale).ceil()
}

/// `pose` in a window with its top left corner at (`x`, `y`).
fn in_window(mut pose: NamePose, x: i32, y: i32) -> NamePose {
    let (x, y) = (x as f32, y as f32);
    pose.body.x -= x;
    pose.body.y -= y;
    pose.drop[0] -= x;
    pose.drop[1] -= y;
    pose
}

/// The Dock's glass as the bubble `pose`.
fn material(pose: &NamePose, scale: f32, text: GlassText, look: &AlertLook) -> MenuMaterial {
    let body = pose.body;
    let shape = GlassShape::rounded(
        Vec2::new(body.center_x(), body.center_y()),
        Vec2::new(body.width * 0.5, body.height * 0.5),
        pose.radius,
        4.0,
    );
    MenuMaterial::new(
        shape,
        [0.0, 0.0, 0.0, pose.join],
        // As every popup of the Dock is, not a menu's paper-like frost.
        [pose.shown.max(0.001), 1.0, 0.0, 0.0],
        [pose.drop[0], pose.drop[1], pose.drop[2], 1.0],
        [0.0; 4],
        [0.0, 0.0],
        scale,
        &look.theme,
        &MenuPalette::for_dock_theme(&look.theme),
    )
    .with_text(text, &look.theme)
    .with_cast(CAST)
}

/// The pixels of a window of `size` that `part` is on.
fn pixels_of(part: RectF, size: (i32, i32)) -> ScreenRect {
    let (x0, y0) = (part.x.floor().max(0.0) as i32, part.y.floor().max(0.0) as i32);
    let (x1, y1) = (
        (part.right().ceil() as i32).min(size.0),
        (part.bottom().ceil() as i32).min(size.1),
    );
    ScreenRect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
}

impl Drawn {
    fn new(
        ctx: Option<&DCompContext>,
        rect: ScreenRect,
        capture: Option<&CaptureSource>,
        look: &AlertLook,
    ) -> Option<Self> {
        let hwnd = OwnWindow(make_window(rect)?);
        crate::glass_popup::configure_capture_visible(hwnd.0);
        let size = (rect.width.max(1) as usize, rect.height.max(1) as usize);
        let glass = match crate::glass_popup::try_create_dwm_shader(ctx, hwnd.0, rect, capture, "dock name") {
            Some(shader) => Glass::Shader(shader),
            None => {
                let theme = &look.theme;
                let tint = if theme.mode.is_dark() {
                    [0.105, 0.112, 0.132, 0.52]
                } else {
                    [0.97, 0.982, 0.996, 0.62]
                };
                let plain = crate::glass_popup::create_plain_glass_backdrop(
                    ctx, hwnd.0, rect, theme, tint, PLAIN_BLUR, "dock name",
                )?;
                Glass::Plain(Box::new(plain), vec![0; size.0 * size.1], vec![0; size.0 * size.1])
            }
        };
        Some(Self { glass, rect, ink: Ink::new(size), shown: false, hwnd })
    }

    /// Has what is behind it from its first frame, or it would change tone as it comes.
    fn wake(&mut self) {
        if !self.shown
            && let Glass::Shader(shader) = &mut self.glass
        {
            shader.set_seen(true);
            shader.wait_for_backdrop(FIRST_BACKDROP);
        }
    }

    fn show(&mut self) {
        if !self.shown {
            self.shown = true;
            // SAFETY: This thread's own window, shown over the rest without taking the focus.
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd.0,
                    Some(HWND_TOPMOST),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
                let _ = ShowWindow(self.hwnd.0, SW_SHOWNOACTIVATE);
            }
        }
    }

    fn hide(&mut self) {
        if self.shown {
            self.shown = false;
            // SAFETY: This thread's own window.
            let _ = unsafe { ShowWindow(self.hwnd.0, SW_HIDE) };
            if let Glass::Shader(shader) = &mut self.glass {
                shader.set_seen(false);
            }
        }
    }

    /// Draws it, and says whether its glass is still on its way to another tone; `None` if it could
    /// not be drawn.
    fn draw(
        &mut self,
        pose: &NamePose,
        name: &Arc<str>,
        text_width: f32,
        scale: f32,
        look: &AlertLook,
        moving: bool,
    ) -> Option<bool> {
        let size = (self.rect.width, self.rect.height);
        let body = pose.body;
        match &mut self.glass {
            Glass::Shader(shader) => {
                let half = [body.width * 0.5, body.height * 0.5];
                let text = shader.text_over([body.center_x(), body.center_y(), half[0], half[1]], &look.theme);
                let upload = self.ink.write(name, body, text_width, scale, text.light);
                let material = material(pose, scale, text, look);
                shader.draw_only_on(pixels_of(pose.bounds(scale), size));
                let shadow = NAME_SHADOW_DIP * scale;
                let reach = material.reads_around(scale) - shadow;
                let b = pose.bounds(scale);
                let reads = RectF::new(b.x - reach, b.y - reach, b.width + reach * 2.0, b.height + reach * 2.0);
                shader.watch_only(pixels_of(reads, size));
                let pixels = upload.map(|part| (&self.ink.pixels[..], Some(part)));
                shader.present_region(pixels, material, moving).ok()?;
                Some(text.moving)
            }
            Glass::Plain(plain, mask, ink) => {
                // Nothing of it fades the letters: they come and go with the glass.
                let light = look.theme.mode.is_dark();
                self.ink.write(name, body, text_width, scale, light);
                cut_out(mask, self.ink.size, pose, light);
                faded(&self.ink.pixels, mask, pose.shown, ink);
                plain.present(self.rect, mask, ink).ok()?;
                Some(false)
            }
        }
    }
}

/// The mask of the bubble for the system's blur, tinted light or dark.
fn cut_out(mask: &mut [u32], (w, h): (usize, usize), pose: &NamePose, dark: bool) {
    let (rgb, opacity) = if dark { ([28.0, 32.0, 42.0], 0.72) } else { ([246.0, 248.0, 252.0], 0.82) };
    let body = pose.body;
    let (hw, hh) = (body.width * 0.5, body.height * 0.5);
    mask.fill(0);
    let on = pixels_of(pose.bounds(0.0), (w as i32, h as i32));
    for y in on.y..on.bottom() {
        for x in on.x..on.right() {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let d = sd_rounded_box(px - body.center_x(), py - body.center_y(), hw, hh, pose.radius);
            let tip = (px - pose.drop[0]).hypot(py - pose.drop[1]) - pose.drop[2];
            // One liquid with it, as in the shader.
            let k = pose.join.max(0.001);
            let t = (0.5 + 0.5 * (tip - d) / k).clamp(0.0, 1.0);
            let d = tip + (d - tip) * t - k * t * (1.0 - t);
            let a = (0.5 - d).clamp(0.0, 1.0) * opacity * pose.shown;
            if a > 0.004 {
                let c = rgb.map(|c| (c * a).round() as u32);
                mask[y as usize * w + x as usize] =
                    (((a * 255.0).round() as u32) << 24) | (c[0] << 16) | (c[1] << 8) | c[2];
            }
        }
    }
}

/// `ink` into `out` where `mask` has glass, as much as is `shown`.
fn faded(ink: &[u32], mask: &[u32], shown: f32, out: &mut [u32]) {
    let much = (shown.clamp(0.0, 1.0) * 256.0) as u32;
    for ((out, &px), &glass) in out.iter_mut().zip(ink).zip(mask) {
        *out = if px == 0 || glass == 0 {
            0
        } else {
            [24u32, 16, 8, 0].iter().fold(0, |all, s| all | ((((px >> s) & 0xFF) * much) >> 8) << s)
        };
    }
}

struct Runtime {
    look: AlertLook,
    capture: Option<CaptureSource>,
    named: Option<Named>,
    /// The name as drawn last, still there while it goes.
    name: Arc<str>,
    text_width: f32,
    stage: Option<NameStage>,
    bubble: NameBubble,
    ctx: Option<DCompContext>,
    drawn: Option<Drawn>,
    /// Since when there was nothing to draw.
    idle: Option<Instant>,
    dirty: bool,
}

impl Runtime {
    fn take(&mut self, wanted: Wanted) {
        if let Some(look) = wanted.look {
            self.look = *look;
            // The plain glass is made for its theme.
            if self.drawn.as_ref().is_some_and(|drawn| matches!(drawn.glass, Glass::Plain(..))) {
                self.drawn = None;
            }
            self.dirty |= self.bubble.is_visible();
        }
        if let Some(capture) = wanted.capture
            && !self.capture.as_ref().is_some_and(|known| known.same_as(&capture))
        {
            (self.capture, self.drawn) = (Some(capture), None);
        }
        if wanted.named == self.named {
            return;
        }
        if let Some(named) = &wanted.named {
            if self.stage != Some(named.stage) {
                if self.stage.is_none_or(|stage| stage.rect != named.stage.rect) {
                    self.drawn = None;
                }
                let s = named.stage;
                let d = s.display;
                let display = RectF::new(d.x as f32, d.y as f32, d.width as f32, d.height as f32);
                self.bubble = NameBubble::new(s.position, s.scale, display);
                self.stage = Some(s);
                self.name = Arc::from("");
            }
            if self.name != named.name {
                self.name = Arc::clone(&named.name);
                self.text_width = text_width(&named.name, named.stage.scale);
            }
            self.bubble.name(named.at, self.text_width);
        } else {
            self.bubble.hide();
        }
        self.named = wanted.named;
        self.dirty = true;
    }

    fn moves(&self) -> bool {
        self.dirty || self.bubble.is_moving()
    }

    fn frame(&mut self, dt: f32) {
        #[cfg(test)]
        tests::FRAMES.fetch_add(1, Ordering::Relaxed);
        self.dirty = false;
        if self.look.appearance.reduce_motion || crate::app_kit::input::system_prefers_reduced_motion() {
            self.bubble.land();
        } else {
            self.bubble.step(dt);
        }
        let Some(stage) = self.stage else {
            return;
        };
        if !self.bubble.is_visible() {
            if let Some(drawn) = &mut self.drawn {
                drawn.hide();
            }
            self.idle.get_or_insert_with(Instant::now);
            return;
        }
        self.idle = None;
        if self.drawn.is_none() {
            if self.ctx.is_none() {
                self.ctx = DCompContext::new();
            }
            self.drawn = Drawn::new(self.ctx.as_ref(), stage.rect, self.capture.as_ref(), &self.look);
        }
        let Some(drawn) = &mut self.drawn else {
            return;
        };
        drawn.wake();
        let pose = in_window(self.bubble.pose(), stage.rect.x, stage.rect.y);
        let moving = self.bubble.is_moving();
        match drawn.draw(&pose, &self.name, self.text_width, stage.scale, &self.look, moving) {
            Some(turning) => {
                drawn.show();
                self.dirty = turning;
            }
            None => {
                crate::shell_diag("dock name: not presented");
                (self.drawn, self.ctx) = (None, None);
            }
        }
    }

    /// How long it may sleep with nothing to draw.
    fn rest(&mut self) -> u32 {
        let Some(idle) = self.idle.filter(|_| self.ctx.is_some() || self.drawn.is_some()) else {
            return INFINITE;
        };
        let left = RESTS_AFTER.saturating_sub(idle.elapsed());
        if left.is_zero() {
            (self.drawn, self.ctx) = (None, None);
            return INFINITE;
        }
        left.as_millis() as u32 + 1
    }
}

fn run(shared: &Shared, look: AlertLook) {
    let _com = ComStaGuard::init();
    let mut runtime = Runtime {
        look,
        capture: None,
        named: None,
        name: Arc::from(""),
        text_width: 0.0,
        stage: None,
        bubble: NameBubble::new(DockPosition::Bottom, 1.0, RectF::default()),
        ctx: None,
        drawn: None,
        idle: None,
        dirty: false,
    };
    let frames = HighResTimer::new();
    let mut period = Duration::from_millis(8);
    let mut last: Option<Instant> = None;
    loop {
        let moves = runtime.moves();
        // One frame a refresh, whatever the Dock says in between; the first one at once.
        let due = last.map_or(Duration::ZERO, |last| (last + period).saturating_duration_since(Instant::now()));
        let tick = (moves && !due.is_zero())
            .then(|| frames.as_ref().and_then(|timer| timer.arm(due)))
            .flatten();
        let handles: [HANDLE; 2] = [shared.wake.handle(), tick.unwrap_or_default()];
        let handles = &handles[..1 + usize::from(tick.is_some())];
        let timeout = match (moves, tick) {
            (true, Some(_)) => INFINITE,
            (true, None) => due.as_millis() as u32,
            _ => runtime.rest(),
        };
        // SAFETY: Sleeps until a frame is due, something is said, or what is behind changed.
        unsafe { MsgWaitForMultipleObjectsEx(Some(handles), timeout, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
        let mut msg = MSG::default();
        // SAFETY: This thread's own queue.
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            // SAFETY: As above.
            unsafe { DispatchMessageW(&msg) };
        }
        if shared.fresh.swap(false, Ordering::AcqRel) {
            let Ok(mut wanted) = shared.wanted.lock() else {
                return;
            };
            if wanted.quit {
                return;
            }
            let taken = Wanted {
                named: wanted.named.clone(),
                capture: wanted.capture.take(),
                look: wanted.look.take(),
                quit: false,
            };
            drop(wanted);
            let stage = runtime.stage;
            runtime.take(taken);
            if let Some(now) = runtime.stage.filter(|now| stage != Some(*now)) {
                period = display_period(now.display);
            }
        }
        // Over what moves behind it the glass moves too, and its letters may have to turn.
        if LIVE_FRAME.take() && runtime.bubble.is_visible() {
            runtime.dirty = true;
        }
        if !runtime.moves() {
            // What comes after a rest starts from now.
            last = None;
            continue;
        }
        let now = Instant::now();
        // Most of a refresh is one: a timer goes off a little before its time or after.
        if last.is_some_and(|last| now.duration_since(last) < period.mul_f32(0.7)) {
            continue;
        }
        let dt = last.map_or(period, |last| now.duration_since(last)).as_secs_f32().min(0.05);
        last = Some(now);
        runtime.frame(dt);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::glass_menu::gpu::tests::HeadlessMenuGpu;
    use crate::launcher::snapshots::{behind_in, desktop, over, write_png};
    use shell_core::DockTheme;

    fn ink(size: (usize, usize)) -> Ink {
        Ink::new(size)
    }

    fn marks(ink: &Ink) -> Option<ScreenRect> {
        let on = |x: usize, y: usize| ink.pixels[y * ink.size.0 + x] != 0;
        let (w, h) = ink.size;
        let xs: Vec<usize> = (0..w).filter(|&x| (0..h).any(|y| on(x, y))).collect();
        let ys: Vec<usize> = (0..h).filter(|&y| (0..w).any(|x| on(x, y))).collect();
        let (x0, x1, y0, y1) = (*xs.first()?, *xs.last()?, *ys.first()?, *ys.last()?);
        Some(ScreenRect::new(x0 as i32, y0 as i32, (x1 - x0) as i32 + 1, (y1 - y0) as i32 + 1))
    }

    fn holds(outer: ScreenRect, inner: ScreenRect) -> bool {
        inner.x >= outer.x
            && inner.y >= outer.y
            && inner.right() <= outer.right()
            && inner.bottom() <= outer.bottom()
    }

    #[test]
    fn its_name_is_written_once_and_taken_along() {
        for scale in [1.0, 1.5, 2.0] {
            let mut ink = ink((400, 120));
            let name: Arc<str> = Arc::from("Safari");
            let width = text_width(&name, scale);
            let body = RectF::new(20.0, 20.0, width + 24.0 * scale, NAME_HEIGHT_DIP * scale);
            let first = ink.write(&name, body, width, scale, false).expect("written");
            let letters = marks(&ink).expect("letters");
            assert!(holds(first, letters), "{letters:?} in {first:?}");
            assert!((letters.y - 20) as f32 > 3.0 * scale, "in the middle of the bubble");
            // Within the same pixel there is nothing to draw anew.
            let near = RectF::new(20.2, body.y, body.width, body.height);
            assert_eq!(ink.write(&name, near, width, scale, false), None);
            // Taken along, none of it stays behind and all of both places is uploaded.
            let along = RectF::new(90.0, 24.0, body.width, body.height);
            let part = ink.write(&name, along, width, scale, false).expect("moved");
            let moved = marks(&ink).expect("letters");
            assert_eq!((moved.x - letters.x, moved.y - letters.y), (70, 4));
            assert_eq!((moved.width, moved.height), (letters.width, letters.height));
            assert!(holds(part, letters) && holds(part, moved));
            // On other glass it is written in the other shade.
            assert!(ink.write(&name, along, width, scale, true).is_some());
        }
    }

    #[test]
    fn a_long_name_is_cut_and_one_off_the_window_does_no_harm() {
        let name: Arc<str> = Arc::from("A document with a title nobody could read in passing.txt - Editor");
        assert_eq!(text_width(&name, 1.0), NAME_MAX_TEXT_DIP);
        let mut ink = ink((100, 30));
        for x in [-300.0, -20.0, 60.0, 400.0] {
            ink.write(&name, RectF::new(x, -8.0, 304.0, 25.0), 280.0, 1.0, false);
            ink.write(&name, RectF::new(x, 28.0, 304.0, 25.0), 280.0, 1.0, false);
        }
        ink.write(&Arc::from("a"), RectF::new(300.0, 0.0, 30.0, 25.0), 8.0, 1.0, false);
        assert_eq!(marks(&ink), None, "what was there is gone");
    }

    fn pose_at(scale: f32, at: (f32, f32), name: &str) -> NamePose {
        let mut bubble = NameBubble::new(DockPosition::Bottom, scale, RectF::new(0.0, 0.0, 4000.0, 4000.0));
        bubble.name(at, text_width(name, scale));
        bubble.pose()
    }

    #[test]
    fn with_no_glass_to_be_had_it_is_cut_out_in_the_same_shape() {
        let (w, h) = (300usize, 90usize);
        let pose = pose_at(1.0, (150.0, 80.0), "Safari");
        let mut mask = vec![0; w * h];
        cut_out(&mut mask, (w, h), &pose, true);
        let at = |x: f32, y: f32| mask[y as usize * w + x as usize] >> 24;
        let body = pose.body;
        assert!(at(150.0, body.center_y()) > 150);
        assert!(at(150.0, pose.drop[1]) > 150, "its tip");
        assert_eq!(at(body.x + 0.5, body.y + 0.5), 0, "round corners");
        assert_eq!(at(150.0, pose.drop[1] + pose.drop[2] + 2.0), 0);
        let ink = vec![0xFFFF_FFFF; w * h];
        let mut half = vec![1; w * h];
        faded(&ink, &mask, 0.5, &mut half);
        assert_eq!(half[0], 0, "no letters off the glass");
        assert_eq!(half[body.center_y() as usize * w + 150] >> 24, 127);
    }

    /// How many frames the bubble has worked on.
    pub(super) static FRAMES: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    /// Hills with a row of icons on them, in place of a Dock.
    unsafe extern "system" fn stand_in(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        use windows::Win32::Foundation::{COLORREF, RECT};
        use windows::Win32::Graphics::Gdi::{
            BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, HGDIOBJ, PAINTSTRUCT,
        };
        if msg != WM_PAINT {
            // SAFETY: Default handling.
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        // SAFETY: Paints this test's own window.
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let fill = |r: RECT, rgb: [u32; 3]| {
                let brush = CreateSolidBrush(COLORREF(rgb[0] | (rgb[1] << 8) | (rgb[2] << 16)));
                FillRect(dc, &r, brush);
                let _ = DeleteObject(HGDIOBJ(brush.0));
            };
            for y in 0..30 {
                for x in 0..70 {
                    let (l, t) = (x * 10, y * 10);
                    let hill = y as f32 > 14.0 + (x as f32 * 0.16).sin() * 6.0;
                    let c = if hill { [40, 110 + x as u32, 60] } else { [120 + 2 * x as u32, 170, 250 - y as u32 * 3] };
                    fill(RECT { left: l, top: t, right: l + 10, bottom: t + 10 }, c);
                }
            }
            for i in 0..6 {
                let l = 60 + i * 100;
                fill(RECT { left: l, top: 200, right: l + 64, bottom: 264 }, [240, 90 + 25 * i as u32, 60]);
            }
            let _ = EndPaint(hwnd, &ps);
        }
        LRESULT(0)
    }

    /// The service at work on the display left of the main one, over a window of its own: names
    /// come, follow an icon as it is magnified and go. It takes no focus, stays on its
    /// display and does nothing while nothing changes. Film it with
    /// `ffmpeg -f lavfi -i ddagrab=output_idx=1`.
    #[test]
    #[ignore = "shows windows on the second display"]
    fn names_come_and_go_live() {
        use windows::Win32::UI::WindowsAndMessaging::{
            FindWindowExW, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId,
            IsWindowVisible, WNDCLASSEXW,
        };
        let displays = crate::dpi::all_monitors_metrics();
        let Some(second) = displays.iter().map(|m| m.metrics).find(|m| m.screen_rect.x < 0) else {
            eprintln!("no display left of the main one");
            return;
        };
        let _com = ComStaGuard::init();
        let r = second.screen_rect;
        let (x, y) = (r.x + (r.width - 700) / 2, r.y + 200);
        // SAFETY: A class and a window of this test's own.
        let back = unsafe {
            let module = GetModuleHandleW(None).unwrap();
            RegisterClassExW(&WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(stand_in),
                hInstance: module.into(),
                lpszClassName: w!("MakoDockNameStandIn"),
                ..Default::default()
            });
            let style = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
            let class = w!("MakoDockNameStandIn");
            let hwnd = CreateWindowExW(style, class, w!(""), WS_POPUP, x, y, 700, 300, None, None, Some(module.into()), None);
            let hwnd = hwnd.unwrap();
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            hwnd
        };
        let wait = |ms: u64| {
            let until = Instant::now() + Duration::from_millis(ms);
            while Instant::now() < until {
                let mut msg = MSG::default();
                // SAFETY: This test thread's own messages.
                while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                    // SAFETY: As above.
                    unsafe { DispatchMessageW(&msg) };
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        // Whatever the user has in front, it is none of these.
        let in_front = |hwnd: HWND| {
            // SAFETY: Only asks.
            unsafe { GetForegroundWindow() == hwnd }
        };
        let ctx = DCompContext::new().unwrap();
        let capture = CaptureSource::start(&ctx).unwrap();
        wait(500);

        let stage = NameStage {
            rect: ScreenRect::new(x - 100, y + 60, 900, 180),
            display: r,
            scale: 1.0,
            position: DockPosition::Bottom,
        };
        let mut rests = Vec::new();
        for theme in [DockTheme::dark(), DockTheme::light()] {
            let look = AlertLook { appearance: shell_core::Appearance::default(), theme };
            let mut service = DockNameService::start(look).unwrap();
            let at = |i: usize| ((x + 92 + i as i32 * 100) as f32, (y + 200) as f32);
            let names = ["Finder", "Configurações", "Loja", "Documento sem título.txt - Editor", "Safari", "Lixeira"];
            let show = |service: &mut DockNameService, i: usize, up: f32| {
                let (px, py) = at(i);
                service.show(names[i], (px, py - up), stage, || Some(capture.clone()));
            };
            // The bubble's window that is up: this test's, not one of a Mako the user has running.
            let bubble = || {
                let mut last = None;
                // SAFETY: Only asks about windows.
                unsafe {
                    while let Ok(hwnd) = FindWindowExW(None, last, w!("MakoDockName"), None) {
                        let mut process = 0;
                        GetWindowThreadProcessId(hwnd, Some(&mut process));
                        if process == std::process::id() && IsWindowVisible(hwnd).as_bool() {
                            return Some(hwnd);
                        }
                        last = Some(hwnd);
                    }
                }
                None
            };
            let up = || bubble().is_some();
            for round in 0..3 {
                let asked = Instant::now();
                show(&mut service, 0, 0.0);
                while !up() && asked.elapsed() < Duration::from_secs(5) {
                    std::thread::sleep(Duration::from_micros(200));
                }
                eprintln!("shown after {:.1} ms (round {round})", asked.elapsed().as_secs_f64() * 1e3);
                assert!(up());
                wait(300);
                service.hide();
                wait(300);
            }
            for i in 0..names.len() {
                show(&mut service, i, 0.0);
                wait(450);
            }
            // The pointer goes through it to the icon below: with the bubble's window under it the
            // Dock would take it for gone, and hide.
            {
                use windows::Win32::Foundation::POINT;
                use windows::Win32::UI::WindowsAndMessaging::WindowFromPoint;
                let (px, py) = at(5);
                for (dx, dy) in [(0, 10), (0, -20), (-20, 2), (30, 30)] {
                    let point = POINT { x: px as i32 + dx, y: py as i32 + dy };
                    // SAFETY: Only asks what is there.
                    let there = unsafe { WindowFromPoint(point) };
                    assert_eq!(there, back, "the bubble's window is in the way at {point:?}");
                }
            }
            // The icon grows under the pointer and its name goes up with it.
            for step in 0..60 {
                show(&mut service, 5, (step as f32 / 60.0 * std::f32::consts::PI).sin() * 36.0);
                wait(8);
            }
            show(&mut service, 5, 0.0);
            wait(700);
            // SAFETY: Only asks about this test's windows.
            unsafe {
                let bubble = bubble().expect("it stays while its icon is named");
                assert!(!in_front(bubble) && !in_front(back), "it took the focus");
                let mut on = windows::Win32::Foundation::RECT::default();
                GetWindowRect(bubble, &mut on).unwrap();
                assert!(on.left >= r.x && on.right <= r.right(), "{on:?}");
            }
            let resting = FRAMES.load(Ordering::Relaxed);
            wait(1000);
            rests.push(FRAMES.load(Ordering::Relaxed) - resting);
            service.hide();
            wait(500);
            assert!(!up(), "it is gone");
            let resting = FRAMES.load(Ordering::Relaxed);
            wait(500);
            rests.push(FRAMES.load(Ordering::Relaxed) - resting);
        }
        // SAFETY: This test's own window.
        let _ = unsafe { DestroyWindow(back) };
        eprintln!("frames at rest: {rests:?}");
        assert!(rests.iter().all(|&n| n <= 2), "{rests:?}");
    }

    /// The bubble over what there may be behind it, light and dark, and as it goes, through
    /// the real glass (headless, no window), as `name-*.png`:
    /// `MAKO_LAUNCHER_SNAPSHOT_DIR=<dir> cargo test -p platform-windows dock_name_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn dock_name_snapshot() {
        let Some(dir) = crate::launcher::snapshots::snapshot_dir() else {
            return;
        };
        let gpu = HeadlessMenuGpu::new().expect("headless D3D11 device");
        let draw = |pose: &NamePose, name: &str, scale: f32, dark: bool, behind: &[u32], (w, h): (u32, u32)| {
            let theme = if dark { DockTheme::dark() } else { DockTheme::light() };
            let look = AlertLook { appearance: shell_core::Appearance::default(), theme };
            let body = pose.body;
            let area = [body.x, body.y, body.width, body.height];
            let (shade, seen) = behind_in(behind, (w, h), area, &look.theme, crate::glass_ink::MENU);
            let text = GlassText {
                light: shade.light_text,
                shade: f32::from(u8::from(shade.light_text)),
                busy: seen.busy(),
                moving: false,
            };
            let mut ink = ink((w as usize, h as usize));
            ink.write(&Arc::from(name), body, text_width(name, scale), scale, text.light);
            let material = material(pose, scale, text, &look);
            over(behind, &gpu.render((w, h), behind, &ink.pixels, material).unwrap())
        };
        for scale in [1.0f32, 1.5, 2.0] {
            let size = ((420.0 * scale) as u32, (80.0 * scale) as u32);
            for dark in [false, true] {
                for kind in 0..4 {
                    let mut picture = desktop(kind, size);
                    for (x, name) in [(70.0, "Safari"), (200.0, "Configurações"), (345.0, "Lixeira")] {
                        let pose = pose_at(scale, (x * scale, 66.0 * scale), name);
                        picture = draw(&pose, name, scale, dark, &picture, size);
                    }
                    let theme = if dark { "dark" } else { "light" };
                    write_png(&dir.join(format!("name-{theme}-{kind}-{scale}.png")), size, &picture);
                }
            }
        }
        // Beside a Dock at the side, and at the edge of the display.
        for (dark, position, x) in [(false, DockPosition::Left, 20.0), (true, DockPosition::Right, 280.0)] {
            let size = (300, 80);
            let mut bubble = NameBubble::new(position, 1.0, RectF::new(0.0, 0.0, 300.0, 80.0));
            bubble.name((x, 40.0), text_width("Configurações", 1.0));
            let picture = draw(&bubble.pose(), "Configurações", 1.0, dark, &desktop(0, size), size);
            write_png(&dir.join(format!("side-{x}.png")), size, &picture);
        }
        let size = (300, 80);
        let mut picture = desktop(0, size);
        for x in [14.0, 285.0] {
            let mut bubble = NameBubble::new(DockPosition::Bottom, 1.0, RectF::new(0.0, 0.0, 300.0, 80.0));
            bubble.name((x, 66.0), text_width("Configurações", 1.0));
            picture = draw(&bubble.pose(), "Configurações", 1.0, true, &picture, size);
        }
        write_png(&dir.join("side-edge.png"), size, &picture);
        // Going, every other frame at 120 Hz.
        let behind = desktop(0, size);
        let mut bubble = NameBubble::new(DockPosition::Bottom, 1.0, RectF::new(0.0, 0.0, 300.0, 80.0));
        bubble.name((150.0, 66.0), text_width("Safari", 1.0));
        bubble.hide();
        let mut frame = 0;
        while bubble.is_visible() {
            let picture = draw(&bubble.pose(), "Safari", 1.0, true, &behind, size);
            write_png(&dir.join(format!("go-{frame:03}.png")), size, &picture);
            bubble.step(2.0 / 120.0);
            frame += 2;
        }
    }
}
