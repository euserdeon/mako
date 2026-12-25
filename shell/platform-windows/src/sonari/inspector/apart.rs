//! The window an inspector is in when it is not beside its page: Mako's frame and a title, as
//! Safari gives it, and the inspector's page below.

use std::cell::RefCell;
use std::time::Instant;

use mako_chrome::{ChromeAction, ChromeAnimation, ChromeHitTarget, TrafficLightRasterCache, TrafficLightsLayout, WindowCapabilities, WindowChromeState};
use mako_ui::canvas::Canvas;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::widgets::chrome::{Lights, draw_traffic_lights};
use shell_core::i18n::{Language, sonari_strings_in};
use shell_core::sonari::settings::WindowButtons;
use shell_core::{Appearance, ScreenRect};
use shell_ports::FontSourcePort;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use windows::UI::Composition::ContainerVisual;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_NONE};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, PostMessageW};
use windows_core_wv::Interface;
use windows_wv::Win32::Foundation::{POINT as WvPoint, RECT as WvRect};

use crate::app_window::hosted::Hosted;
use crate::app_window::{AppWindowConfig, AppWindowEvent, AppWindowHandler, MakoAppWindow, WinCursor, WinModifiers, standard_chrome_hit_test};
use crate::finder_fonts::Win32FontSource;
use crate::sonari::web::{hand_drag, track_leave};
use crate::sonari::{tokens, win_buttons};
use crate::window_drop::{Phase, Step, DRAGGED_OVER, answer_step, take_step};

/// The bar with the title, in DIPs: that of a window with no toolbar on macOS.
const BAR: f32 = 32.0;
const LIGHTS_INSET: f32 = 10.0;
const TITLE: f32 = 13.0;
/// The size WebKit opens it with, and the least it takes.
const SIZE: (i32, i32) = (1000, 650);
const LEAST: (i32, i32) = (500, 400);

/// How the window is dressed: as Sonari's own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::sonari) struct Look {
    pub appearance: Appearance,
    pub dark: bool,
    pub buttons: WindowButtons,
    /// What it speaks.
    pub lang: Language,
    /// What is chosen in it is in this colour.
    pub accent: u32,
}

impl Look {
    pub(in crate::sonari) fn name(&self) -> &'static str {
        sonari_strings_in(self.lang).inspector_name
    }

    /// Its accent as a page writes it.
    pub(in crate::sonari) fn accent(&self) -> String {
        format!("#{:06x}", self.accent & 0x00FF_FFFF)
    }
}

/// What the window tells Sonari.
#[derive(Clone, Copy, Debug)]
pub(in crate::sonari) enum Told {
    Close,
    /// Where the user left it: left, top, width and height.
    Moved([i32; 4]),
    Key { vk: u16, mods: WinModifiers },
    /// The mouse moved over the page while the cursor is hidden: it may be shown by now.
    Unseen,
}

type Tell = Box<dyn Fn(Told)>;

/// Where a window goes that has no place yet: over the middle of `near`, inside `screen`.
fn first_place(near: ScreenRect, screen: ScreenRect, s: f32) -> ScreenRect {
    let (w, h) = (((SIZE.0 as f32 * s) as i32).min(screen.width), ((SIZE.1 as f32 * s) as i32).min(screen.height));
    let x = (near.x + (near.width - w) / 2).clamp(screen.x, screen.x + screen.width - w);
    let y = (near.y + (near.height - h) / 2).clamp(screen.y, screen.y + screen.height - h);
    ScreenRect::new(x, y, w, h)
}

/// The window of one inspector.
pub(in crate::sonari) struct Apart {
    /// `None` only as it goes.
    hosted: Option<Hosted<Frame>>,
}

thread_local! {
    /// Windows let go of while a message of theirs was being answered: they go at the next chance.
    static LEFT: RefCell<Vec<Hosted<Frame>>> = const { RefCell::new(Vec::new()) };
}

/// Lets go of the windows that could not go at once.
pub(in crate::sonari) fn sweep() {
    let idle: Vec<Hosted<Frame>> = LEFT.with_borrow_mut(|left| left.extract_if(.., |window| window.with(|_, _| ()).is_some()).collect());
    drop(idle);
}

impl Apart {
    /// Makes the window, not shown yet, at `place` or by the one at `near`. `None` when Windows
    /// draws no page inside a window (no compositor).
    pub(in crate::sonari) fn new(place: Option<[i32; 4]>, near: &NearWindow, look: Look, title: &str, tell: Tell) -> Option<Self> {
        let rect = match place {
            Some([x, y, w, h]) if near.screens.iter().any(|screen| overlaps(*screen, ScreenRect::new(x, y, w, h))) => ScreenRect::new(x, y, w, h),
            _ => first_place(near.rect, near.screen, near.scale),
        };
        let config = AppWindowConfig {
            class_name: "MakoSonariInspector".to_string(),
            title: title.to_string(),
            initial_rect: rect,
            min_size: LEAST,
            dark_mode: look.dark,
            enable_glass_backdrop: true,
            golden_gate_frame: true,
            accept_drops: true,
            auto_capture_on_lbutton: false,
            capabilities: WindowCapabilities::STANDARD,
        };
        let mut window = MakoAppWindow::create(&config).ok()?;
        // Nothing of it lets what is behind through.
        window.set_glass_width(0.0);
        let host = window.content_visual()?;
        let (width, height, scale) = window.client_size_and_dpi();
        let state = WindowChromeState::new(WindowCapabilities::STANDARD);
        let frame = Frame {
            look,
            title: title.to_string(),
            size: (width, height),
            scale,
            state,
            anim: ChromeAnimation::from_state(&state),
            before: Instant::now(),
            text: TextEngine::from_system_fonts(&Win32FontSource.load_ui_fonts()),
            cache: TrafficLightRasterCache::default(),
            pixels: Vec::new(),
            dirty: true,
            host,
            pane: None,
            menu: false,
            tell,
        };
        Some(Self { hosted: Some(Hosted::new(window, frame)) })
    }

    fn with<T>(&self, work: impl FnOnce(&mut MakoAppWindow, &mut Frame) -> T) -> Option<T> {
        self.hosted.as_ref()?.with(work)
    }

    pub(in crate::sonari) fn hwnd(&self) -> HWND {
        self.hosted.as_ref().map(Hosted::hwnd).unwrap_or_default()
    }

    /// Shows it, or brings it to the front.
    pub(in crate::sonari) fn open(&self) {
        if let Some(hosted) = &self.hosted {
            hosted.open();
        }
    }

    /// The visual that pages in it hang from.
    pub(in crate::sonari) fn host(&self) -> Option<ContainerVisual> {
        self.with(|_, frame| frame.host.clone())
    }

    /// Gives it the page it shows, already hung from [`Apart::host`] as `visual`.
    pub(in crate::sonari) fn give(&self, controller: ICoreWebView2Controller, composition: ICoreWebView2CompositionController, visual: ContainerVisual) {
        self.with(|_, frame| {
            frame.pane = Some(Pane { controller, composition, visual, inside: false, held: false, dragged: false, cursor: WinCursor::Arrow });
            frame.scale_page();
            frame.place(true);
        });
    }

    /// It has a page no longer: that goes elsewhere.
    pub(in crate::sonari) fn take(&self) {
        self.with(|_, frame| frame.pane = None);
    }

    pub(in crate::sonari) fn set_title(&self, title: &str) {
        self.with(|window, frame| {
            if frame.title != title {
                frame.title = title.to_string();
                window.set_title(title);
                frame.dirty = true;
                frame.paint(window);
            }
        });
    }

    pub(in crate::sonari) fn dress(&self, look: Look) {
        self.with(|window, frame| {
            if frame.look != look {
                window.set_dark_mode(look.dark);
                frame.look = look;
                frame.dirty = true;
                frame.paint(window);
            }
        });
    }

    /// The page asks for this cursor.
    pub(in crate::sonari) fn set_cursor(&self, cursor: WinCursor) {
        self.with(|window, frame| {
            if let Some(pane) = frame.pane.as_mut().filter(|pane| pane.cursor != cursor) {
                pane.cursor = cursor;
                if pane.inside {
                    window.show_cursor(cursor);
                }
            }
        });
    }

    /// A menu is `open` over it: the front that went to the menu is still its own.
    pub(in crate::sonari) fn menu_is(&self, open: bool) {
        self.with(|window, frame| {
            frame.menu = open;
            if !open {
                let changed = frame.state.on_focus_changed(window.is_active());
                frame.lights_changed(changed);
                frame.paint(window);
            }
        });
    }

    /// Where the page's point `at` is on the screen.
    pub(in crate::sonari) fn to_screen(&self, at: (f32, f32)) -> Option<(i32, i32)> {
        self.with(|window, frame| window.client_to_screen(at.0, at.1 + frame.bar()))
    }

    /// The button pressed on the page's bar drags the window.
    pub(in crate::sonari) fn drag(&self) {
        self.with(|_, frame| {
            if let Some(pane) = &mut frame.pane {
                pane.held = false;
            }
        });
        const WM_NCLBUTTONDOWN: u32 = 0x00A1;
        const HTCAPTION: usize = 2;
        let mut at = POINT::default();
        // SAFETY: Reads where the mouse is; then this thread's window is moved by Windows itself, as
        // by its title bar.
        unsafe {
            let _ = GetCursorPos(&mut at);
            let _ = ReleaseCapture();
            let point = ((at.y as u16 as u32) << 16 | at.x as u16 as u32) as isize;
            let _ = PostMessageW(Some(self.hwnd()), WM_NCLBUTTONDOWN, WPARAM(HTCAPTION), LPARAM(point));
        }
    }

    pub(in crate::sonari) fn is_active(&self) -> bool {
        self.with(|window, _| window.is_active()).unwrap_or(false)
    }
}

impl Drop for Apart {
    fn drop(&mut self) {
        let Some(hosted) = self.hosted.take() else {
            return;
        };
        // It cannot go under a message it is answering.
        if hosted.with(|_, _| ()).is_none() {
            LEFT.with_borrow_mut(|left| left.push(hosted));
        }
    }
}

/// The window of the page inspected, to open by.
pub(in crate::sonari) struct NearWindow {
    pub rect: ScreenRect,
    /// The display it is on, and all of them.
    pub screen: ScreenRect,
    pub screens: Vec<ScreenRect>,
    pub scale: f32,
}

/// Whether enough of `rect` is on `screen` for its bar to be reached.
fn overlaps(screen: ScreenRect, rect: ScreenRect) -> bool {
    let across = (rect.x + rect.width).min(screen.x + screen.width) - rect.x.max(screen.x);
    across >= 80 && rect.y >= screen.y - 8 && rect.y < screen.y + screen.height - 24
}

/// The page in the window.
struct Pane {
    controller: ICoreWebView2Controller,
    composition: ICoreWebView2CompositionController,
    visual: ContainerVisual,
    inside: bool,
    /// A button pressed on it is still down.
    held: bool,
    /// Something is dragged over it.
    dragged: bool,
    cursor: WinCursor,
}

impl Pane {
    fn send(&self, kind: u32, keys: usize, data: u32, x: i32, y: i32) {
        // SAFETY: Hands this thread's page a mouse event at a point in its own pixels.
        let _ = unsafe {
            self.composition.SendMouseInput(
                COREWEBVIEW2_MOUSE_EVENT_KIND(kind as i32),
                COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS((keys & 0xFFFF) as i32),
                data,
                WvPoint { x, y },
            )
        };
    }

    fn focus(&self) {
        // SAFETY: Gives this thread's page the keyboard.
        let _ = unsafe { self.controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) };
    }

    /// Hands it a step of a drag at `at`, or tells it that the drag left when that is `None`.
    /// Returns what letting go there would do.
    fn drag(&mut self, step: &Step, at: Option<(i32, i32)>) -> DROPEFFECT {
        let Ok(target) = self.composition.cast::<ICoreWebView2CompositionController3>() else {
            return DROPEFFECT_NONE;
        };
        if let (Some(at), Some(data)) = (at, &step.data) {
            let effect = hand_drag(&target, data, step, at, self.dragged);
            self.dragged = step.phase != Phase::Drop;
            return effect;
        }
        if std::mem::take(&mut self.dragged) {
            // SAFETY: The page was entered, and is left once.
            let _ = unsafe { target.DragLeave() };
        }
        DROPEFFECT_NONE
    }
}

struct Frame {
    look: Look,
    title: String,
    size: (u32, u32),
    scale: f32,
    state: WindowChromeState,
    anim: ChromeAnimation,
    /// When it was last animated.
    before: Instant,
    text: TextEngine,
    cache: TrafficLightRasterCache,
    pixels: Vec<u32>,
    dirty: bool,
    host: ContainerVisual,
    pane: Option<Pane>,
    /// A menu is open over it.
    menu: bool,
    tell: Tell,
}

impl Frame {
    /// The bar's height, in pixels.
    fn bar(&self) -> f32 {
        (BAR * self.scale).round()
    }

    fn lights(&self) -> TrafficLightsLayout {
        win_buttons::place(self.look.buttons, self.size.0 as f32, self.bar(), LIGHTS_INSET, self.scale, false)
    }

    /// The page's part of the window.
    fn page(&self) -> WvRect {
        WvRect { left: 0, top: self.bar() as i32, right: self.size.0 as i32, bottom: (self.size.1 as i32).max(self.bar() as i32) }
    }

    fn place(&self, seen: bool) {
        let Some(pane) = &self.pane else {
            return;
        };
        let page = self.page();
        let (w, h) = ((page.right - page.left) as f32, (page.bottom - page.top) as f32);
        let _ = pane.visual.SetOffset(windows_numerics::Vector3::new(page.left as f32, page.top as f32, 0.0));
        let _ = pane.visual.SetSize(windows_numerics::Vector2::new(w, h));
        let _ = pane.visual.SetIsVisible(seen);
        self.round(&pane.visual, w, h);
        // SAFETY: Sizes and shows this thread's page.
        unsafe {
            let _ = pane.controller.SetBounds(page);
            let _ = pane.controller.SetIsVisible(seen);
        }
    }

    /// The page's lower corners follow the window's; none of a window that fills its display.
    fn round(&self, visual: &ContainerVisual, w: f32, h: f32) {
        let r = if self.state.maximized { 0.0 } else { mako_ui::CornerRadius::WINDOW * self.scale };
        let clip = (|| {
            let compositor = visual.Compositor().ok()?;
            let shape = compositor.CreateRoundedRectangleGeometry().ok()?;
            shape.SetOffset(windows_numerics::Vector2::new(0.0, -r)).ok()?;
            shape.SetSize(windows_numerics::Vector2::new(w, h + r)).ok()?;
            shape.SetCornerRadius(windows_numerics::Vector2::new(r, r)).ok()?;
            compositor.CreateGeometricClipWithGeometry(&shape).ok()
        })();
        if let Some(clip) = clip {
            let _ = visual.SetClip(&clip);
        }
    }

    fn scale_page(&self) {
        if let Some(scaled) = self.pane.as_ref().and_then(|pane| pane.controller.cast::<ICoreWebView2Controller3>().ok()) {
            // SAFETY: Tells this thread's page its window's scale.
            unsafe {
                let _ = scaled.SetShouldDetectMonitorScaleChanges(false);
                let _ = scaled.SetRasterizationScale(f64::from(self.scale));
            }
        }
    }

    /// The Marbles changed: they are drawn again, moving if they are to.
    fn lights_changed(&mut self, changed: bool) {
        if changed {
            self.anim.sync_targets(&self.state);
            self.before = Instant::now();
            self.dirty = true;
        }
    }

    fn paint(&mut self, window: &mut MakoAppWindow) {
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        window.set_animating(self.anim.is_animating());
        if !self.dirty || w == 0 || h == 0 || window.is_minimized() {
            return;
        }
        self.dirty = false;
        let ink = tokens(&self.look.appearance, self.look.dark);
        let paper = ink.background | 0xFF00_0000;
        let (at, bar) = (self.lights(), self.bar());
        let whole = self.pixels.len() != w * h;
        if whole {
            self.pixels = vec![paper; w * h];
        }
        let mut canvas = Canvas::new(&mut self.pixels, w, h);
        canvas.fill_rect(RectF::new(0.0, 0.0, w as f32, bar), paper);
        if win_buttons::are_windows(&at) {
            win_buttons::draw(&mut canvas, &at, &self.state, &ink);
        } else {
            let lights = Lights { state: self.state, anim: self.anim.snapshot() };
            draw_traffic_lights(&mut canvas, &at, &lights, &ink, &mut self.cache);
        }
        let size = TITLE * self.scale;
        let wide = self.text.measure_width(&self.title, FontFace::Semibold, size);
        let place = title_place(w as f32, bar, &at, wide, self.scale);
        let words = if self.state.focused { ink.primary } else { ink.secondary };
        self.text.draw_text_in_rect(&mut canvas, &self.title, place, FontFace::Semibold, size, words);
        let band = if whole { h as i32 } else { bar as i32 };
        let _ = window.present_rects(w as u32, h as u32, &self.pixels, &[ScreenRect::new(0, 0, w as i32, band)]);
    }

    /// Hands a mouse message over the page to it. Returns the message's answer when it took it.
    fn mouse(&mut self, hwnd: HWND, msg: u32, wparam: usize, lparam: isize) -> Option<isize> {
        const MOVE: u32 = 0x0200;
        const WHEELS: [u32; 2] = [0x020A, 0x020E];
        const DOWNS: [u32; 4] = [0x0201, 0x0204, 0x0207, 0x020B];
        const UPS: [u32; 4] = [0x0202, 0x0205, 0x0208, 0x020C];
        const X_BUTTONS: [u32; 3] = [0x020B, 0x020C, 0x020D];
        const LEAVE: u32 = 0x02A3;
        const CAPTURE_CHANGED: u32 = 0x0215;
        let page = self.page();
        // The Marbles held keep the mouse.
        if self.state.is_capturing() {
            return None;
        }
        let pane = self.pane.as_mut()?;
        let mut at = POINT { x: i32::from(lparam as i16), y: i32::from((lparam >> 16) as i16) };
        if WHEELS.contains(&msg) {
            // The wheel's point is on the screen.
            // SAFETY: Maps a screen point into this thread's window.
            let _ = unsafe { ScreenToClient(hwnd, &mut at) };
        }
        match msg {
            LEAVE if pane.inside && !pane.held => {
                pane.inside = false;
                pane.send(LEAVE, 0, 0, 0, 0);
                None
            }
            CAPTURE_CHANGED => {
                pane.held = false;
                None
            }
            MOVE..=0x020E => {
                let inside = at.x >= page.left && at.x < page.right && at.y >= page.top && at.y < page.bottom;
                if !inside && !pane.held {
                    if pane.inside {
                        pane.inside = false;
                        pane.send(LEAVE, 0, 0, 0, 0);
                    }
                    return None;
                }
                if inside && !pane.inside {
                    pane.inside = true;
                    track_leave(hwnd);
                }
                if DOWNS.contains(&msg) {
                    pane.held = true;
                    // SAFETY: Keeps the mouse while a button pressed on the page is held.
                    unsafe { SetCapture(hwnd) };
                }
                let data = if WHEELS.contains(&msg) || X_BUTTONS.contains(&msg) { (wparam >> 16) as u32 & 0xFFFF } else { 0 };
                pane.send(msg, wparam, data, at.x - page.left, at.y - page.top);
                if msg == MOVE && pane.cursor == WinCursor::Hidden {
                    (self.tell)(Told::Unseen);
                }
                if UPS.contains(&msg) && wparam & 0x73 == 0 {
                    pane.held = false;
                    // SAFETY: Lets the mouse go, only when this window has it.
                    unsafe {
                        if GetCapture() == hwnd {
                            let _ = ReleaseCapture();
                        }
                    }
                    if inside {
                        track_leave(hwnd);
                    } else {
                        pane.inside = false;
                        pane.send(LEAVE, 0, 0, 0, 0);
                    }
                }
                if DOWNS.contains(&msg) {
                    pane.focus();
                }
                Some(isize::from(X_BUTTONS.contains(&msg)))
            }
            _ => None,
        }
    }
}

/// Where a title `wide` pixels wide goes: in the middle of a bar `w` by `bar`, or as near it as the
/// buttons let it, and no longer than what they leave.
fn title_place(w: f32, bar: f32, lights: &TrafficLightsLayout, wide: f32, s: f32) -> RectF {
    let room = 12.0 * s;
    let taken = lights.group_rect;
    let (left, right) = if win_buttons::are_windows(lights) { (room, taken.x - room) } else { (taken.x + taken.width + room, w - room) };
    let wide = wide.ceil().min((right - left).max(0.0));
    let x = ((w - wide) * 0.5).round().clamp(left, (right - wide).max(left));
    RectF::new(x, 0.0, wide, bar)
}

impl AppWindowHandler for Frame {
    fn chrome_hit_test(&self, x: f32, y: f32) -> ChromeHitTarget {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        standard_chrome_hit_test(w, h, self.scale, true, self.state.maximized, x, y, self.lights().hit_button(x, y), y < self.bar())
    }

    fn cursor_shape(&self) -> WinCursor {
        self.pane.as_ref().filter(|pane| pane.inside).map_or(WinCursor::Arrow, |pane| pane.cursor)
    }

    fn raw_message(&mut self, window: &mut MakoAppWindow, msg: u32, wparam: usize, lparam: isize) -> Option<isize> {
        const WM_MOVE: u32 = 0x0003;
        if msg == WM_MOVE {
            if let Some(pane) = &self.pane {
                // SAFETY: Tells this thread's page that its window moved, for its own pop-ups.
                let _ = unsafe { pane.controller.NotifyParentWindowPositionChanged() };
            }
            return None;
        }
        if msg == DRAGGED_OVER {
            let mut step = take_step()?;
            let page = self.page();
            let ((x, y), over) = (step.at, step.phase != Phase::Leave);
            let at = (over && x >= page.left && x < page.right && y >= page.top && y < page.bottom).then_some((x - page.left, y - page.top));
            step.effect = self.pane.as_mut().map_or(DROPEFFECT_NONE, |pane| pane.drag(&step, at));
            answer_step(step);
            return Some(1);
        }
        self.mouse(window.hwnd(), msg, wparam, lparam)
    }

    fn on_event(&mut self, window: &mut MakoAppWindow, event: AppWindowEvent) {
        let lights = self.lights();
        match event {
            AppWindowEvent::MouseMove { x, y, .. } => {
                let changed = self.state.on_pointer_move(&lights, x, y);
                self.lights_changed(changed);
            }
            AppWindowEvent::MouseLeave => {
                let changed = self.state.on_pointer_leave();
                self.lights_changed(changed);
            }
            AppWindowEvent::MouseDown { x, y, button: 0, .. } => {
                let changed = self.state.on_pointer_down(&lights, x, y);
                self.lights_changed(changed);
                if self.state.is_capturing() {
                    window.capture_pointer();
                }
            }
            AppWindowEvent::MouseUp { x, y, button: 0, .. } if self.state.is_capturing() => {
                let update = self.state.on_pointer_up(&lights, x, y);
                self.lights_changed(true);
                window.release_pointer();
                match update.action {
                    Some(ChromeAction::Close) => (self.tell)(Told::Close),
                    Some(ChromeAction::Minimize) => window.minimize(),
                    Some(ChromeAction::ToggleMaximize) => window.toggle_maximize(),
                    None => {}
                }
            }
            AppWindowEvent::CaptureLost if self.state.is_capturing() => {
                self.state.pressed = None;
                self.lights_changed(true);
            }
            AppWindowEvent::KeyDown { vk, mods } => (self.tell)(Told::Key { vk, mods }),
            AppWindowEvent::Resized { width, height, dpi_scale, maximized } => {
                self.size = (width, height);
                self.state.on_maximized_changed(maximized);
                self.anim.sync_targets(&self.state);
                if self.scale != dpi_scale {
                    self.scale = dpi_scale;
                    self.scale_page();
                }
                self.place(true);
                self.dirty = true;
            }
            AppWindowEvent::Minimized => {
                self.pixels = Vec::new();
                self.place(false);
            }
            AppWindowEvent::MoveFinished if !window.is_maximized() && !window.is_minimized() => {
                let rect = window.window_rect();
                (self.tell)(Told::Moved([rect.x, rect.y, rect.width, rect.height]));
            }
            AppWindowEvent::FocusChanged(active) => {
                let changed = self.state.on_focus_changed(active || self.menu);
                self.lights_changed(changed);
                if let Some(pane) = self.pane.as_ref().filter(|_| active) {
                    pane.focus();
                }
            }
            AppWindowEvent::AnimationTick => {
                let now = Instant::now();
                self.anim.step(now.duration_since(self.before).as_secs_f32().min(0.05));
                self.before = now;
                self.dirty = true;
            }
            AppWindowEvent::PaintRequested => self.dirty = true,
            AppWindowEvent::CloseRequested => (self.tell)(Told::Close),
            _ => {}
        }
        self.paint(window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_opens_over_its_page_and_in_the_display() {
        let screen = ScreenRect::new(0, 0, 1920, 1040);
        assert_eq!(first_place(ScreenRect::new(100, 100, 1600, 850), screen, 1.0), ScreenRect::new(400, 200, 1000, 650));
        // By a window at the edge, and on a display smaller than it.
        assert_eq!(first_place(ScreenRect::new(1500, 700, 400, 300), screen, 1.0), ScreenRect::new(920, 390, 1000, 650));
        assert_eq!(first_place(screen, ScreenRect::new(-800, 0, 800, 600), 1.5), ScreenRect::new(-800, 0, 800, 600));
    }

    #[test]
    fn a_place_no_display_shows_is_not_kept() {
        let screen = ScreenRect::new(0, 0, 1920, 1040);
        assert!(overlaps(screen, ScreenRect::new(1800, 900, 1000, 650)));
        assert!(!overlaps(screen, ScreenRect::new(1900, 900, 1000, 650)), "its bar would be out of reach");
        assert!(!overlaps(screen, ScreenRect::new(200, 1100, 1000, 650)));
        assert!(!overlaps(screen, ScreenRect::new(200, -400, 1000, 650)));
    }

    #[test]
    fn the_title_keeps_off_the_buttons() {
        let marbles = win_buttons::place(WindowButtons::Marbles, 1000.0, 32.0, LIGHTS_INSET, 1.0, false);
        let short = title_place(1000.0, 32.0, &marbles, 200.0, 1.0);
        assert_eq!((short.x, short.width), (400.0, 200.0));
        let long = title_place(1000.0, 32.0, &marbles, 5000.0, 1.0);
        assert!(long.x >= marbles.group_rect.x + marbles.group_rect.width + 12.0 && long.right() <= 988.0);
        let windows = win_buttons::place(WindowButtons::Windows, 500.0, 32.0, 0.0, 1.0, false);
        let long = title_place(500.0, 32.0, &windows, 5000.0, 1.0);
        assert!(long.x >= 12.0 && long.right() <= windows.group_rect.x - 12.0);
    }
}
