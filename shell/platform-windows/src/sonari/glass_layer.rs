//! What Sonari's panels lie on: the Dock's own glass, just as Mako's menus have it, whatever is
//! drawn over it.
//!
//! Glass bends and blurs what is behind it, and a panel in the window's own compositor would see
//! itself there. So each layer has a window of its own over Sonari's ([`Pane`]), left out of what
//! glass is seen through, as a menu has. It lets every click through: the pointer and the keys stay
//! Sonari's. Where there is no view of the desktop to be had, the panel is drawn in the window
//! instead, over the system's blur ([`TopLayer`]).
//!
//! At rest nothing is drawn; it draws itself while it comes, goes or changes tone, and when what is
//! behind it changes. A while after it is gone its window and its surfaces go too.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::tokens::ThemeTokens;
use shell_core::{DockTheme, DockThemeMode, ScreenRect};
use shell_ui::{CLOSE_FADE_DURATION, OPEN_FADE_DURATION, close_fade_alpha, open_fade_alpha};
use tidal_glass::math::Vec2;
use tidal_glass::tidal_glass::GlassShape;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, WAIT_OBJECT_0, WPARAM};
use windows::Win32::Graphics::Gdi::{ClientToScreen, ValidateRect};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GW_HWNDPREV, GWL_EXSTYLE, GetWindow, GetWindowLongW, HWND_TOP,
    IDC_ARROW, IsIconic, KillTimer, LWA_ALPHA, LoadCursorW, MA_NOACTIVATE, RegisterClassExW, SW_HIDE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SetLayeredWindowAttributes, SetTimer, SetWindowPos, ShowWindow, WM_DESTROY, WM_ERASEBKGND, WM_MOUSEACTIVATE,
    WM_PAINT, WM_TIMER, WM_WINDOWPOSCHANGED, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

use super::together::Shared;
use crate::app_window::{AppWakeHandle, MakoAppWindow};
use crate::comp_backdrop::{PanelGlass, TopLayer};
use crate::dcomp::DCompContext;
use crate::finder_window::wait_for_menu_capture;
use crate::glass_menu::FIRST_BACKDROP;
use crate::glass_menu::gpu::{GlassText, MenuMaterial, MenuShader};
use crate::live_backdrop::WM_APP_LIVE_FRAME;
use crate::menu_styler::MenuPalette;
use crate::window::DwmVsyncPacer;

/// A refresh of the display, while there is something moving.
const WM_APP_PANE_FRAME: u32 = 0x8000 + 0x5F;
/// Around the glass, for its shadow and what it reads there: a menu's.
const PAD: f32 = 32.0;
/// After so long with nothing to show, its window goes with its surfaces.
const RESTS_AFTER_MS: u32 = 60_000;
const REST: usize = 1;
/// Its window is made this much at a time, or a list that grows as one types would have a new one
/// with each letter.
const STEP: i32 = 128;
/// The glass that could not be made is not tried for again and again.
const ATTEMPTS: u8 = 3;

/// Which of the layers of a window lies over which, from the lowest up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Rank {
    /// AutoFill's list.
    Forms,
    /// Find on Page.
    Find,
    /// A tab's card.
    Card,
    /// The line and the shadow round an extension's popup.
    Popup,
    /// The popovers and the questions.
    Top,
    /// The balloons of a profile's symbol and colour, which come out of a question too.
    Picks,
    /// Signing in.
    Identity,
    /// What is dragged.
    Ghost,
    Tip,
}

impl Rank {
    /// So small a thing floats low: how much of a menu's shadow it casts (the Dock's names too).
    fn cast(self) -> f32 {
        match self {
            Self::Tip | Self::Ghost => 0.45,
            _ => 1.0,
        }
    }
}

/// What it has around its glass: a question dims the page.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Veil {
    area: ScreenRect,
    argb: u32,
}

/// A layer over the page, for a panel at a time.
pub(super) struct GlassLayer {
    /// In the window itself: what has no glass, and the panels where there is none to be had.
    plain: TopLayer,
    pane: Rc<RefCell<Pane>>,
    animated: bool,
    veil: Option<Veil>,
    mixed: Vec<u32>,
}

impl GlassLayer {
    /// One of `window`, seen through what the menus of `shared` are. `None` while the window has no
    /// compositor.
    pub(super) fn new(window: &mut MakoAppWindow, shared: &Rc<Shared>, rank: Rank) -> Option<Self> {
        let plain = window.top_layer()?;
        let number = Rc::new(Cell::new(0));
        let pane = Rc::new(RefCell::new(Pane {
            owner: window.hwnd(),
            wake: window.wake_handle(),
            rank,
            ctx: window.ensure_dcomp_ctx(),
            shared: Rc::clone(shared),
            theme: DockTheme::default(),
            scale: 1.0,
            body: RectF::default(),
            radius: 0.0,
            fade: Fade::default(),
            light: None,
            turned: false,
            drawn: None,
            number: Rc::clone(&number),
            failed: 0,
            waited: false,
        }));
        PANES.with_borrow_mut(|panes| {
            panes.retain(|known| known.pane.strong_count() > 0);
            panes.push(Known { owner: window.hwnd(), rank, number, pane: Rc::downgrade(&pane) });
        });
        Some(Self { plain, pane, animated: true, veil: None, mixed: Vec::new() })
    }

    /// The layer in the window, for what goes under it there.
    pub(super) fn plain(&self) -> &TopLayer {
        &self.plain
    }

    /// The device it was drawn with is gone, and what was on it: from now on it is with `ctx`. It
    /// shows again what it is given next.
    pub(super) fn renew(&mut self, ctx: Option<Arc<DCompContext>>) {
        self.veil = None;
        let mut pane = self.pane.borrow_mut();
        pane.let_go();
        pane.ctx = ctx;
        // What failed did for want of a device.
        (pane.failed, pane.waited) = (0, false);
    }

    /// Opening and closing move (off for reduced motion).
    pub(super) fn set_animated(&mut self, animated: bool) {
        self.animated = animated;
        self.plain.set_animated(animated);
    }

    /// What its glass is as: the menus' (`menus::theme`), at the window's scale.
    pub(super) fn dress(&mut self, theme: &DockTheme, scale: f32) {
        let mut pane = self.pane.borrow_mut();
        if pane.theme != *theme || pane.scale != scale {
            pane.theme = theme.clone();
            pane.scale = scale;
            pane.light = None;
            pane.frame(None);
        }
    }

    /// Whether the text over it is to be light, once that is known: on glass set clear it is what is
    /// behind that says so.
    pub(super) fn light(&self) -> Option<bool> {
        self.pane.borrow().light
    }

    /// Whether that changed since it was asked last: what is on it is to be drawn again.
    pub(super) fn turned(&self) -> bool {
        std::mem::take(&mut self.pane.borrow_mut().turned)
    }

    /// Shows premultiplied-BGRA `pixels` (`width` × `height`) at `(x, y)` of the window, with no
    /// glass.
    pub(super) fn show(&mut self, x: i32, y: i32, width: u32, height: u32, pixels: &[u32]) -> windows::core::Result<()> {
        self.pane.borrow_mut().leave(self.animated);
        self.veil = None;
        self.plain.set_grows(true);
        self.plain.show(x, y, width, height, pixels)
    }

    /// Shows what `pixels` has over `panel`, on the glass there. Nothing else of them is seen.
    pub(super) fn show_panel(
        &mut self,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
        pixels: &[u32],
        panel: Option<PanelGlass>,
    ) -> windows::core::Result<()> {
        let Some(panel) = panel else {
            return self.show(x, y, width, height, pixels);
        };
        let place = Place { x, y, width, height };
        let shown = self.pane.borrow_mut().show(place, pixels, panel, self.animated);
        self.veil = None;
        if shown {
            self.plain.hide();
            return Ok(());
        }
        self.pane.borrow_mut().leave(false);
        self.mix(place, pixels, panel, 0);
        self.plain.set_grows(true);
        self.plain.show_panel(x, y, width, height, &self.mixed, Some(panel))
    }

    /// Shows a panel as [`show_panel`](Self::show_panel) does, with all of the rest under `veil`.
    pub(super) fn show_veiled(&mut self, area: ScreenRect, veil: u32, pixels: &[u32], panel: PanelGlass) -> windows::core::Result<()> {
        let (width, height) = (area.width.max(1) as u32, area.height.max(1) as u32);
        let place = Place { x: area.x, y: area.y, width, height };
        self.plain.set_grows(false);
        if self.pane.borrow_mut().show(place, pixels, panel, self.animated) {
            let veil = Veil { area, argb: veil };
            if self.veil == Some(veil) {
                return Ok(());
            }
            self.mixed.clear();
            self.mixed.resize(width as usize * height as usize, mako_ui::color::straight_to_premul(veil.argb));
            self.plain.show(area.x, area.y, width, height, &self.mixed)?;
            self.veil = Some(veil);
            return Ok(());
        }
        self.pane.borrow_mut().leave(false);
        self.veil = None;
        self.mix(place, pixels, panel, veil);
        self.plain.show_panel(area.x, area.y, width, height, &self.mixed, Some(panel))
    }

    /// `pixels` over a panel of their own, for the system's blur: what the glass would be.
    fn mix(&mut self, place: Place, pixels: &[u32], panel: PanelGlass, veil: u32) {
        let (w, h) = (place.width as usize, place.height as usize);
        let (dark, s) = {
            let pane = self.pane.borrow();
            (pane.theme.mode.is_dark(), pane.scale)
        };
        self.mixed.clear();
        self.mixed.resize(w * h, mako_ui::color::straight_to_premul(veil));
        let mut canvas = Canvas::new(&mut self.mixed, w, h);
        super::glass::panel_body(&mut canvas, RectF::new(panel.x, panel.y, panel.width, panel.height), panel.radius, dark, s);
        for (under, &over) in self.mixed.iter_mut().zip(pixels) {
            *under = laid_over(over, *under);
        }
    }

    /// Hides the layer: it fades out, then shows nothing.
    pub(super) fn hide(&mut self) {
        self.veil = None;
        self.plain.hide();
        self.pane.borrow_mut().leave(self.animated);
    }

    /// Hides the layer at once to the eye, as what turns from it comes over it.
    pub(super) fn give_way(&mut self) {
        self.veil = None;
        self.plain.give_way();
        self.pane.borrow_mut().leave(false);
    }
}

/// `palette` with the inks a menu has on its glass: greys made for a plain sheet are lost over what
/// shows through.
pub(super) fn inks(mut palette: ThemeTokens) -> ThemeTokens {
    let text = MenuPalette::for_theme(if palette.dark { DockThemeMode::Dark } else { DockThemeMode::Light }).text;
    let [r, g, b] = [text.r, text.g, text.b].map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u32);
    let ink = 0xFF00_0000 | r << 16 | g << 8 | b;
    palette.primary = with_alpha(ink, 0.95);
    palette.secondary = with_alpha(ink, 0.68);
    palette.separator = with_alpha(ink, 0.16);
    palette
}

/// Premultiplied `over` on premultiplied `under`.
fn laid_over(over: u32, under: u32) -> u32 {
    let keep = 255 - (over >> 24);
    if keep == 0 {
        return over;
    }
    [24u32, 16, 8, 0].iter().fold(0, |all, &shift| {
        let (a, b) = ((over >> shift) & 0xFF, (under >> shift) & 0xFF);
        all | ((a + (b * keep + 127) / 255).min(255) << shift)
    })
}

/// Where pixels go in the window.
#[derive(Clone, Copy, Debug)]
struct Place {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

/// How much of it there is, on its way in or out: a menu's.
#[derive(Clone, Copy, Debug, Default)]
struct Fade {
    comes: bool,
    /// How far into it, in seconds.
    at: f32,
    since: Option<Instant>,
}

impl Fade {
    fn shown(&self) -> f32 {
        if self.comes { open_fade_alpha(self.at) } else if self.since.is_none() { 0.0 } else { close_fade_alpha(self.at) }
    }

    fn moves(&self) -> bool {
        self.since.is_some()
    }

    /// From now on it comes, or goes, from as much of it as there is.
    fn turn(&mut self, comes: bool, animated: bool, now: Instant) {
        if comes == self.comes {
            if !animated {
                self.end();
            }
            return;
        }
        let shown = self.shown().clamp(0.0, 1.0);
        self.comes = comes;
        self.at = if comes {
            // The S-curve of `open_fade_alpha`, backwards.
            (0.5 - ((1.0 - 2.0 * shown).asin() / 3.0).sin()) * OPEN_FADE_DURATION
        } else {
            (1.0 - shown.cbrt()) * CLOSE_FADE_DURATION
        };
        self.since = Some(now);
        if !animated {
            self.end();
        }
    }

    fn end(&mut self) {
        self.at = if self.comes { OPEN_FADE_DURATION } else { CLOSE_FADE_DURATION };
        self.since = None;
    }

    fn step(&mut self, now: Instant) {
        let Some(since) = self.since.replace(now) else {
            self.since = None;
            return;
        };
        // What held the thread meanwhile is no part of it: it would come in one jump.
        self.at += now.duration_since(since).as_secs_f32().min(0.025);
        if self.at >= if self.comes { OPEN_FADE_DURATION } else { CLOSE_FADE_DURATION } {
            self.end();
        }
    }
}

/// A piece of the Dock's glass over Sonari's window, with something drawn on it.
struct Pane {
    owner: HWND,
    wake: AppWakeHandle,
    rank: Rank,
    ctx: Option<Arc<DCompContext>>,
    shared: Rc<Shared>,
    theme: DockTheme,
    scale: f32,
    /// The glass, in the window it is over.
    body: RectF,
    radius: f32,
    fade: Fade,
    light: Option<bool>,
    turned: bool,
    drawn: Option<Drawn>,
    /// Its window, for what is told that window.
    number: Rc<Cell<isize>>,
    failed: u8,
    /// Whether the view of the desktop was waited for already.
    waited: bool,
}

/// The window it is drawn in.
struct Drawn {
    // Lets go of the window before it goes.
    shader: Box<MenuShader>,
    pacer: DwmVsyncPacer,
    /// What is on the glass, as large as the window.
    ink: Vec<u32>,
    /// Where on it there is any.
    inked: ScreenRect,
    size: (i32, i32),
    /// Its corner, in the window it is over.
    at: (i32, i32),
    shown: bool,
    /// Gone with the window it is over, which was minimized.
    away: bool,
    hwnd: OwnWindow,
}

struct OwnWindow(HWND);

impl Drop for OwnWindow {
    fn drop(&mut self) {
        // SAFETY: This thread's own window; one that went with its owner is only refused.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// Why there is no glass for a panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Why {
    /// The view of the desktop is still starting: it takes a second the first time a new program
    /// runs.
    Late,
    NoCompositor,
    NoCapture,
    NoWindow,
    NoShader,
}

/// How large a window is made for a surface of `size`.
fn room_for(size: (i32, i32)) -> (i32, i32) {
    let up = |n: i32| (n.max(1) + STEP - 1) / STEP * STEP;
    (up(size.0), up(size.1))
}

/// The whole pixels `part` is on, of a surface of `size`.
fn pixels_of(part: RectF, size: (i32, i32)) -> ScreenRect {
    let (x0, y0) = (part.x.floor().max(0.0) as i32, part.y.floor().max(0.0) as i32);
    let (x1, y1) = ((part.right().ceil() as i32).min(size.0), (part.bottom().ceil() as i32).min(size.1));
    ScreenRect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0))
}

fn around(a: ScreenRect, b: ScreenRect) -> ScreenRect {
    if a.is_empty() || b.is_empty() {
        return if a.is_empty() { b } else { a };
    }
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    ScreenRect::new(x, y, a.right().max(b.right()) - x, a.bottom().max(b.bottom()) - y)
}

impl Drawn {
    /// Takes what `pixels` have over `body` (both as `place` has them in the window), and says what
    /// of its own changed.
    fn take(&mut self, place: Place, pixels: &[u32], body: RectF) -> ScreenRect {
        let was = std::mem::take(&mut self.inked);
        let row = self.size.0 as usize;
        for y in was.y..was.bottom() {
            let from = y as usize * row;
            self.ink[from + was.x as usize..from + was.right() as usize].fill(0);
        }
        let on = RectF::new(body.x - self.at.0 as f32, body.y - self.at.1 as f32, body.width, body.height);
        let mut part = pixels_of(on, self.size);
        // From its own pixels to those given.
        let (dx, dy) = (self.at.0 - place.x, self.at.1 - place.y);
        let (x0, y0) = (part.x.max(-dx), part.y.max(-dy));
        let (x1, y1) = (part.right().min(place.width as i32 - dx), part.bottom().min(place.height as i32 - dy));
        part = ScreenRect::new(x0, y0, (x1 - x0).max(0), (y1 - y0).max(0));
        if !part.is_empty() {
            for y in part.y..part.bottom() {
                let (to, from) = (y as usize * row + part.x as usize, (y + dy) as usize * place.width as usize + (part.x + dx) as usize);
                let long = part.width as usize;
                self.ink[to..to + long].copy_from_slice(&pixels[from..from + long]);
            }
            self.inked = part;
        }
        around(was, part)
    }
}

impl Pane {
    /// Puts a panel up, or changes the one there. False when there is no glass for it.
    fn show(&mut self, place: Place, pixels: &[u32], panel: PanelGlass, animated: bool) -> bool {
        if self.failed >= ATTEMPTS || pixels.len() < place.width as usize * place.height as usize {
            return false;
        }
        let now = Instant::now();
        self.body = RectF::new(place.x as f32 + panel.x, place.y as f32 + panel.y, panel.width, panel.height);
        self.radius = panel.radius;
        let pad = (PAD * self.scale).ceil() as i32;
        let at = (self.body.x.floor() as i32 - pad, self.body.y.floor() as i32 - pad);
        let needs = (self.body.right().ceil() as i32 + pad - at.0, self.body.bottom().ceil() as i32 + pad - at.1);
        // What it had is there until the new one is.
        let mut old = None;
        if self.drawn.as_ref().is_none_or(|d| d.size.0 < needs.0 || d.size.1 < needs.1) {
            let had = self.drawn.as_ref().map_or((0, 0), |d| d.size);
            let size = room_for((needs.0.max(had.0), needs.1.max(had.1)));
            let new = match self.make(at, size) {
                Ok(new) => new,
                Err(why) => {
                    // What is only late is there the next time, and is not waited for again now.
                    let late = why == Why::Late;
                    if !late || !self.waited {
                        crate::shell_diag(&format!("sonari panel: {why:?}: drawn over the system's blur"));
                    }
                    self.waited |= late;
                    self.failed += u8::from(!late);
                    self.let_go();
                    return false;
                }
            };
            old = self.drawn.replace(new);
        }
        self.fade.turn(true, animated, now);
        let Some(drawn) = &mut self.drawn else {
            return false;
        };
        drawn.at = at;
        self.follow();
        let Some(drawn) = &mut self.drawn else {
            return false;
        };
        if !drawn.shown {
            // SAFETY: A timer of this thread's own window.
            let _ = unsafe { KillTimer(Some(drawn.hwnd.0), REST) };
            drawn.shader.set_seen(true);
            drawn.shader.wait_for_backdrop(FIRST_BACKDROP);
            // The time that took is no part of its coming.
            if let Some(since) = &mut self.fade.since {
                *since = Instant::now();
            }
        }
        let changed = drawn.take(place, pixels, self.body);
        if !self.frame(Some(changed)) {
            return false;
        }
        self.raise();
        drop(old);
        self.failed = 0;
        true
    }

    /// It goes, from as much of it as there is.
    fn leave(&mut self, animated: bool) {
        if self.fade.comes {
            self.fade.turn(false, animated, Instant::now());
            self.frame(None);
        }
    }

    /// Its window and surfaces are given up.
    fn let_go(&mut self) {
        self.number.set(0);
        self.drawn = None;
        self.light = None;
        self.fade = Fade::default();
    }

    fn make(&self, at: (i32, i32), size: (i32, i32)) -> Result<Drawn, Why> {
        let ctx = self.ctx.as_deref().ok_or(Why::NoCompositor)?;
        let started = self.shared.menu_glass(Some(ctx)).ok_or(Why::NoCapture)?;
        if !self.waited {
            wait_for_menu_capture(&started);
        }
        let capture = started.get().ok_or(Why::Late)?.clone().ok_or(Why::NoCapture)?;
        let corner = on_screen(self.owner, at);
        let rect = ScreenRect::new(corner.0, corner.1, size.0, size.1);
        let hwnd = OwnWindow(make_window(self.owner, rect).ok_or(Why::NoWindow)?);
        crate::glass_popup::configure_capture_visible(hwnd.0);
        let shader = crate::glass_popup::try_create_dwm_shader(Some(ctx), hwnd.0, rect, Some(&capture), "sonari_panel").ok_or(Why::NoShader)?;
        self.number.set(hwnd.0.0 as isize);
        Ok(Drawn {
            shader,
            pacer: DwmVsyncPacer::new(hwnd.0, WM_APP_PANE_FRAME, 0, None),
            ink: vec![0; size.0 as usize * size.1 as usize],
            inked: ScreenRect::default(),
            size,
            at,
            shown: false,
            away: false,
            hwnd,
        })
    }

    /// Goes where the window it is over went.
    fn follow(&mut self) {
        let Some(drawn) = &mut self.drawn else {
            return;
        };
        // SAFETY: Reads the state of this thread's own window.
        let away = unsafe { IsIconic(self.owner) }.as_bool();
        if away != drawn.away {
            // Windows hides it with its owner: it needs nothing of what is behind it meanwhile.
            drawn.away = away;
            if drawn.shown {
                drawn.shader.set_seen(!away);
            }
        }
        if away {
            return;
        }
        let (x, y) = on_screen(self.owner, drawn.at);
        drawn.shader.move_to(x, y);
        // SAFETY: This thread's own window, moved with neither the focus nor its order changed.
        let _ = unsafe {
            SetWindowPos(drawn.hwnd.0, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_NOACTIVATE)
        };
    }

    /// Has it on the screen: over the window it belongs to and the panes that go under it, and
    /// under all else that is over that window.
    fn raise(&mut self) {
        let Some(drawn) = self.drawn.as_mut().filter(|d| !d.shown) else {
            return;
        };
        drawn.shown = true;
        let mut under = self.owner;
        let after = loop {
            // SAFETY: Reads the order of the windows.
            let Ok(next) = (unsafe { GetWindow(under, GW_HWNDPREV) }) else {
                break HWND_TOP;
            };
            if next != drawn.hwnd.0 && rank_of(next, self.owner).is_none_or(|rank| rank > self.rank) {
                // SAFETY: Reads a window's style. After one that is always on top it would be too.
                let topmost = unsafe { GetWindowLongW(next, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST.0 != 0;
                break if topmost { HWND_TOP } else { next };
            }
            under = next;
        };
        // SAFETY: This thread's own window, shown without taking the focus.
        let _ = unsafe {
            SetWindowPos(
                drawn.hwnd.0,
                Some(after),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        };
    }

    /// Draws a frame, with what is on the glass anew where it is `changed`. False when it could not
    /// be drawn: there is nothing of it then.
    fn frame(&mut self, changed: Option<ScreenRect>) -> bool {
        let Some(drawn) = &mut self.drawn else {
            return false;
        };
        if drawn.away && changed.is_none() {
            drawn.pacer.set_active(false);
            return true;
        }
        self.fade.step(Instant::now());
        let shown = self.fade.shown();
        if !self.fade.comes && !self.fade.moves() {
            self.put_away();
            return true;
        }
        // SAFETY: The live swap chain's own event.
        let ready = drawn.shader.waitable_handle().is_none_or(|turn| unsafe { WaitForSingleObject(turn, 0) } == WAIT_OBJECT_0);
        if !ready && changed.is_none() {
            // The last one is still on its way to the screen.
            drawn.pacer.set_active(true);
            return true;
        }
        let s = self.scale;
        let body = RectF::new(self.body.x - drawn.at.0 as f32, self.body.y - drawn.at.1 as f32, self.body.width, self.body.height);
        let half = [body.width * 0.5, body.height * 0.5];
        let text = drawn.shader.text_over([body.center_x(), body.center_y(), half[0], half[1]], &self.theme);
        let material = material(body, self.radius, shown, s, &self.theme, text).with_cast(self.rank.cast());
        let grown = |by: f32| RectF::new(body.x - by, body.y - by, body.width + by * 2.0, body.height + by * 2.0);
        drawn.shader.draw_only_on(pixels_of(grown((PAD * s).ceil()), drawn.size));
        drawn.shader.watch_only(pixels_of(grown(material.reads_around(s)), drawn.size));
        let ink = changed.filter(|part| !part.is_empty()).map(|part| (&drawn.ink[..], Some(part)));
        let Ok(done) = drawn.shader.present_region(ink, material, false) else {
            crate::shell_diag("sonari panel: not presented");
            self.failed += 1;
            self.let_go();
            return false;
        };
        drawn.pacer.set_active(self.fade.moves() || text.moving || !done);
        if self.light != Some(text.light) {
            let told = self.light.replace(text.light);
            if told.unwrap_or(self.theme.mode.is_dark()) != text.light {
                self.turned = true;
                self.wake.wake();
            }
        }
        true
    }

    /// It is gone: nothing of it is seen or drawn until the next time.
    fn put_away(&mut self) {
        let Some(drawn) = &mut self.drawn else {
            return;
        };
        drawn.pacer.set_active(false);
        self.light = None;
        if std::mem::take(&mut drawn.shown) {
            // It would come up the next time with the last it showed.
            let _ = drawn.shader.present_nothing();
            // SAFETY: This thread's own window, and a timer of it.
            unsafe {
                let _ = ShowWindow(drawn.hwnd.0, SW_HIDE);
                SetTimer(Some(drawn.hwnd.0), REST, RESTS_AFTER_MS, None);
            }
            drawn.shader.set_seen(false);
        }
    }

    /// What its window is told.
    fn told(&mut self, msg: u32) {
        match msg {
            WM_APP_PANE_FRAME => {
                if let Some(drawn) = &self.drawn {
                    drawn.pacer.clear_pending();
                }
                self.frame(None);
            }
            WM_APP_LIVE_FRAME if self.fade.comes => {
                self.frame(None);
            }
            WM_TIMER if self.drawn.as_ref().is_some_and(|d| !d.shown) => self.let_go(),
            _ => {}
        }
    }
}

/// The glass of a menu, as `body`, so much of it `shown`.
fn material(body: RectF, radius: f32, shown: f32, s: f32, theme: &DockTheme, text: GlassText) -> MenuMaterial {
    let shape = GlassShape::rounded(
        Vec2::new(body.center_x(), body.center_y()),
        Vec2::new(body.width * 0.5, body.height * 0.5),
        radius,
        4.0,
    );
    MenuMaterial::new(
        shape,
        [0.0; 4],
        [shown.clamp(0.001, 1.0), 1.0, 0.0, 0.0],
        [0.0; 4],
        [0.0; 4],
        [0.0; 2],
        s,
        theme,
        &MenuPalette::for_dock_theme(theme),
    )
    .with_text(text, theme)
}

/// `at` in the window `owner`, on the screen.
fn on_screen(owner: HWND, at: (i32, i32)) -> (i32, i32) {
    let mut point = POINT { x: at.0, y: at.1 };
    // SAFETY: Turns a point of this thread's own window into one of the screen.
    let _ = unsafe { ClientToScreen(owner, &mut point) };
    (point.x, point.y)
}

struct Known {
    owner: HWND,
    rank: Rank,
    number: Rc<Cell<isize>>,
    pane: Weak<RefCell<Pane>>,
}

thread_local! {
    /// The panes of this thread's windows.
    static PANES: RefCell<Vec<Known>> = const { RefCell::new(Vec::new()) };
}

/// The rank of the pane `hwnd` is the window of, when it is one over `owner`.
fn rank_of(hwnd: HWND, owner: HWND) -> Option<Rank> {
    PANES.with_borrow(|panes| panes.iter().find(|p| p.owner == owner && p.number.get() == hwnd.0 as isize).map(|p| p.rank))
}

/// Called with every message of a Mako window, before it does anything: the panes over it stay where
/// they are on it. It borrows nothing of that window's.
pub(crate) fn observe(owner: HWND, msg: u32) {
    if !matches!(msg, WM_WINDOWPOSCHANGED | WM_DESTROY) {
        return;
    }
    let over: Vec<Rc<RefCell<Pane>>> = PANES
        .try_with(|panes| {
            let Ok(panes) = panes.try_borrow() else {
                return Vec::new();
            };
            panes.iter().filter(|p| p.owner == owner).filter_map(|p| p.pane.upgrade()).collect()
        })
        .unwrap_or_default();
    for pane in over {
        // One that is being put in its place needs no telling.
        if let Ok(mut pane) = pane.try_borrow_mut() {
            if msg == WM_DESTROY { pane.let_go() } else { pane.follow() }
        }
    }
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
        WM_APP_LIVE_FRAME | WM_APP_PANE_FRAME | WM_TIMER => {
            let pane = PANES.with_borrow(|panes| {
                panes.iter().find(|p| p.number.get() == hwnd.0 as isize).and_then(|p| p.pane.upgrade())
            });
            if let Some(pane) = pane
                && let Ok(mut pane) = pane.try_borrow_mut()
            {
                pane.told(msg);
            }
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: Default processing of this thread's own window.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn make_window(owner: HWND, r: ScreenRect) -> Option<HWND> {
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
                lpszClassName: w!("MakoSonariPanel"),
                ..Default::default()
            };
            RegisterClassExW(&class);
        });
        // Only with both of layered and transparent does the pointer go on to the window below it.
        let hwnd = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW,
            w!("MakoSonariPanel"),
            w!("Sonari Panel"),
            WS_POPUP,
            r.x,
            r.y,
            r.width,
            r.height,
            Some(owner),
            None,
            Some(module.into()),
            None,
        )
        .ok()?;
        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        Some(hwnd)
    }
}

/// A page to look at glass over: lines of words, and a picture from side to side.
#[cfg(test)]
fn page((w, h): (usize, usize), dark: bool, s: f32) -> Vec<u32> {
    let (ground, ink) = if dark { (0xFF_1B1B1D, 0xFF_B8B8BE) } else { (0xFF_FFFFFF, 0xFF_3A3A3E) };
    (0..w * h)
        .map(|n| {
            let (x, y) = ((n % w) as f32 / s, (n / w) as f32 / s);
            if (90.0..170.0).contains(&y) {
                let t = x / (w as f32 / s);
                let (r, g, b) = (230.0 - 200.0 * t, 90.0 + 90.0 * t, 60.0 + 180.0 * t);
                return 0xFF00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32;
            }
            let word = (x * 0.13 + (y / 20.0).floor() * 2.7).sin() > -0.55 && (x * 0.9).sin() > -0.5;
            if y % 20.0 > 7.0 && y % 20.0 < 15.0 && word { ink } else { ground }
        })
        .collect()
}

/// `pixels` of a layer at `at`, in a picture of `size`.
#[cfg(test)]
pub(super) fn set_in(pixels: &[u32], at: RectF, (w, h): (usize, usize)) -> Vec<u32> {
    let mut out = vec![0; w * h];
    let wide = at.width as usize;
    for (n, &p) in pixels.iter().enumerate() {
        let (x, y) = (at.x as i32 + (n % wide) as i32, at.y as i32 + (n / wide) as i32);
        if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
            out[y as usize * w + x as usize] = p;
        }
    }
    out
}

/// What a panel looks like over `behind`, on the true glass: the RGB of a picture.
#[cfg(test)]
pub(super) fn picture_over(behind: &[u32], pixels: &[u32], (w, h): (usize, usize), panel: PanelGlass, dark: bool, s: f32) -> Vec<u8> {
    use crate::glass_menu::gpu::tests::HeadlessMenuGpu;
    let theme = super::menus::theme(shell_core::Appearance::default(), dark);
    let text = GlassText { busy: 0.8, ..GlassText::of_theme(&theme) };
    let body = RectF::new(panel.x, panel.y, panel.width, panel.height);
    let glass = material(body, panel.radius, 1.0, s, &theme, text);
    let gpu = HeadlessMenuGpu::new().expect("a D3D11 device");
    let out = gpu.render((w as u32, h as u32), behind, pixels, glass).expect("a picture");
    out.iter().zip(behind).flat_map(|(&over, &under)| {
        let p = laid_over(over, under);
        [(p >> 16) as u8, (p >> 8) as u8, p as u8]
    }).collect()
}

/// The same over a page.
#[cfg(test)]
pub(super) fn picture(pixels: &[u32], size: (usize, usize), panel: PanelGlass, dark: bool, s: f32) -> Vec<u8> {
    picture_over(&page(size, dark, s), pixels, size, panel, dark, s)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn its_greys_are_the_menus_not_a_sheets() {
        for dark in [false, true] {
            let plain = ThemeTokens::new(dark);
            let on = inks(plain);
            assert_eq!(on.secondary >> 24, 173, "a menu's shortcuts");
            assert_eq!(on.primary & 0xFF > 128, dark);
            assert_eq!((on.secondary & 0xFF_FFFF, on.separator & 0xFF_FFFF), (on.primary & 0xFF_FFFF, on.primary & 0xFF_FFFF));
            assert_eq!((on.blue, on.destructive), (plain.blue, plain.destructive), "colours stay");
        }
    }

    #[test]
    fn it_turns_from_as_much_of_it_as_there_is() {
        let start = Instant::now();
        let mut fade = Fade::default();
        assert_eq!((fade.shown(), fade.moves()), (0.0, false));
        fade.turn(true, true, start);
        assert!(fade.shown() < 0.001 && fade.moves());
        let mut now = start;
        for _ in 0..12 {
            now += Duration::from_millis(8);
            fade.step(now);
        }
        let half = fade.shown();
        assert!(half > 0.2 && half < 0.8, "{half}");
        fade.turn(false, true, now);
        assert!((fade.shown() - half).abs() < 0.01, "no jump as it turns back");
        now += Duration::from_millis(8);
        fade.step(now);
        let less = fade.shown();
        assert!(less < half);
        fade.turn(true, true, now);
        assert!((fade.shown() - less).abs() < 0.01, "nor as it comes again");
        for _ in 0..60 {
            now += Duration::from_millis(8);
            fade.step(now);
        }
        assert_eq!((fade.shown(), fade.moves()), (1.0, false), "it settles: nothing to draw at rest");
        fade.turn(false, false, now);
        assert_eq!((fade.shown(), fade.moves()), (0.0, false), "reduced motion: it is simply gone");
    }

    #[test]
    fn a_thread_that_was_held_does_not_bring_it_in_one_jump() {
        let start = Instant::now();
        let mut fade = Fade::default();
        fade.turn(true, true, start);
        fade.step(start + Duration::from_secs(1));
        assert!(fade.moves() && fade.shown() < 0.1);
    }

    #[test]
    fn a_list_that_grows_a_line_keeps_its_window() {
        assert_eq!(room_for((300, 200)), room_for((300, 230)));
        let (w, h) = room_for((300, 260));
        assert!(w >= 300 && h >= 260 && w % STEP == 0 && h % STEP == 0);
        assert_eq!(room_for((0, 0)), (STEP, STEP));
    }

    #[test]
    fn what_is_drawn_lies_over_the_panel() {
        assert_eq!(laid_over(0, 0x80_102030), 0x80_102030);
        assert_eq!(laid_over(0xFF_405060, 0x80_102030), 0xFF_405060);
        let half = laid_over(0x80_404040, 0xFF_808080);
        assert_eq!(half >> 24, 0xFF);
        assert!(((half & 0xFF) as i32 - 0x80).abs() <= 1, "{half:08X}");
    }

    #[test]
    fn tooltips_lie_over_all_and_what_is_dragged_over_the_popovers() {
        assert!(Rank::Tip > Rank::Ghost && Rank::Ghost > Rank::Top && Rank::Top > Rank::Find && Rank::Find > Rank::Forms);
    }

    #[test]
    fn two_parts_are_drawn_as_the_one_round_them() {
        let (a, b) = (ScreenRect::new(2, 3, 4, 5), ScreenRect::new(10, 1, 2, 2));
        assert_eq!(around(a, b), ScreenRect::new(2, 1, 10, 7));
        assert_eq!(around(a, ScreenRect::default()), a);
        assert_eq!(around(ScreenRect::default(), b), b);
    }
}
