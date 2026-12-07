//! Mako Settings: its own process (`mako-settings.exe`) hosted by its own window and
//! compositor. Edits stream live to the Dock over `\\.\pipe\mako-dock-<user>`; the Dock
//! applies and persists them. When the Dock is not running, Settings saves `dock.json`.

mod glyphs;
mod layout;
mod scene;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use finder_render::primitives::Canvas;
use mako_chrome::{ChromeAction, ChromeAnimation};
use shell_core::{Appearance, DockConfig, GlassParameter, GlassProfile, ScreenRect};
use shell_ipc::{
    FinderMessage, IpcError, SettingsMessage, default_dock_pipe_name, send_finder_message,
};
use shell_ports::{BackdropProvider, FontSourcePort, PortError};

use crate::finder_fonts::Win32FontSource;
use crate::finder_ipc::SettingsIpcServer;
use crate::app_window::vk;
use crate::settings_window::SettingsWakeHandle;
use crate::app_window::windows_apps_use_dark_theme;
use crate::settings_window::{
    SettingsWindow, SettingsWindowEvent, SettingsWindowHandler, WinCursor,
};
use crate::primary_monitor_metrics;
use crate::wallpaper::Win32WallpaperBackdrop;

use self::layout::{Control, Layout, WindowButton};
use self::scene::{Lights, Scene, SliderMotion, View};

const PRESENT_ATTEMPTS: u8 = 3;
/// Writes to `dock.json` happen this long after the last edit when Settings saves itself.
const SAVE_DEBOUNCE: Duration = Duration::from_millis(400);
/// The Dock pipe briefly has no listening instance between two connections.
const SEND_RETRIES: u32 = 25;
const SEND_RETRY_DELAY: Duration = Duration::from_millis(4);

/// `%APPDATA%\MakoShell\dock.json`, the file the Dock reads and writes.
pub fn default_dock_config_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("MakoShell").join("dock.json")
}

#[derive(Default)]
struct PreviewState {
    latest: Option<Appearance>,
    stop: bool,
}

/// Latest-wins delivery of live edits to the Dock on a background thread, so a slow or
/// missing Dock never stalls the Settings UI.
struct PreviewSender {
    state: Arc<(Mutex<PreviewState>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl PreviewSender {
    fn start(config_path: PathBuf) -> Self {
        let state = Arc::new((Mutex::new(PreviewState::default()), Condvar::new()));
        let worker = state.clone();
        let thread = thread::Builder::new()
            .name("mako-settings-preview".into())
            .spawn(move || run_preview_sender(&worker, &config_path, &default_dock_pipe_name()))
            .ok();
        Self { state, thread }
    }

    fn send(&self, appearance: Appearance) {
        let (lock, wake) = &*self.state;
        lock.lock().unwrap().latest = Some(appearance);
        wake.notify_one();
    }
}

impl Drop for PreviewSender {
    fn drop(&mut self) {
        let (lock, wake) = &*self.state;
        lock.lock().unwrap().stop = true;
        wake.notify_one();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run_preview_sender(state: &(Mutex<PreviewState>, Condvar), config_path: &Path, pipe: &str) {
    let (lock, wake) = state;
    let mut unsaved: Option<(Appearance, Instant)> = None;
    loop {
        let (next, stop) = {
            let mut guard = lock.lock().unwrap();
            loop {
                if guard.stop || guard.latest.is_some() {
                    break;
                }
                match unsaved {
                    Some((_, due)) => {
                        let now = Instant::now();
                        if now >= due {
                            break;
                        }
                        guard = wake.wait_timeout(guard, due - now).unwrap().0;
                    }
                    None => guard = wake.wait(guard).unwrap(),
                }
            }
            (guard.latest.take(), guard.stop)
        };
        if let Some(appearance) = next {
            if deliver_to_dock(pipe, appearance) {
                unsaved = None;
            } else {
                unsaved = Some((appearance, Instant::now() + SAVE_DEBOUNCE));
            }
        }
        if let Some((appearance, due)) = unsaved
            && (stop || Instant::now() >= due)
        {
            save_appearance(config_path, appearance);
            unsaved = None;
        }
        if stop {
            return;
        }
    }
}

fn deliver_to_dock(pipe: &str, appearance: Appearance) -> bool {
    let message = FinderMessage::AppearancePreview { appearance };
    for _ in 0..SEND_RETRIES {
        match send_finder_message(pipe, &message) {
            Ok(()) => return true,
            // 2 = no listening instance right now, 231 = all instances busy.
            Err(IpcError::Io { source, .. })
                if matches!(source.raw_os_error(), Some(2) | Some(231)) =>
            {
                thread::sleep(SEND_RETRY_DELAY);
            }
            Err(_) => return false,
        }
    }
    false
}

/// Persists `appearance` into `dock.json` for when the Dock is not running.
fn save_appearance(config_path: &Path, appearance: Appearance) {
    let result = DockConfig::load_or_create(config_path).and_then(|mut config| {
        let mode = appearance.glass_mode(windows_apps_use_dark_theme());
        config.set_appearance(appearance, mode);
        config.save(config_path)
    });
    if let Err(err) = result {
        eprintln!("saving Mako Settings: {err}");
    }
}

/// The decoded desktop wallpaper, loaded off the UI thread, so the sidebar material can
/// follow how bright the wallpaper is behind it (the host backdrop itself is opaque to us).
#[derive(Clone, Default)]
struct WallpaperProbe(Arc<Mutex<Option<Win32WallpaperBackdrop>>>);

impl WallpaperProbe {
    fn load(&self, wake: SettingsWakeHandle) {
        let slot = self.0.clone();
        let _ = thread::Builder::new()
            .name("mako-settings-wallpaper".into())
            .spawn(move || {
                let mut backdrop = Win32WallpaperBackdrop::new();
                if backdrop.refresh(primary_monitor_metrics()).is_ok() {
                    *slot.lock().unwrap() = Some(backdrop);
                    wake.wake();
                }
            });
    }

    /// Mean relative luminance (0..=1) of the wallpaper under `rect` (physical screen pixels).
    fn luminance(&self, rect: ScreenRect) -> Option<f32> {
        let guard = self.0.lock().ok()?;
        let backdrop = guard.as_ref()?;
        if rect.width <= 0 || rect.height <= 0 {
            return None;
        }
        let mut pixels = vec![0u32; (rect.width * rect.height) as usize];
        backdrop.sample_rect(rect, &mut pixels);
        let step = (pixels.len() / 4096).max(1);
        let (mut sum, mut count) = (0.0f32, 0u32);
        for px in pixels.iter().step_by(step) {
            let channel = |shift: u32| ((px >> shift) & 0xFF) as f32 / 255.0;
            sum += 0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0);
            count += 1;
        }
        (count > 0).then(|| sum / count as f32)
    }
}

/// Runs the Settings app on the calling thread until its window closes.
pub fn run_settings_app() -> Result<(), PortError> {
    let config_path = default_dock_config_path();
    let appearance = DockConfig::load_or_create(&config_path)
        .map(|config| config.appearance())
        .unwrap_or_default();
    let monitor = primary_monitor_metrics();
    let area = monitor.work_area;
    let scale = monitor.dpi_scale;
    let width = ((782.0 * scale).round() as i32).min(area.width - 20);
    let height = ((720.0 * scale).round() as i32).min(area.height - 20);
    let rect = ScreenRect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    let os_dark = windows_apps_use_dark_theme();
    let mut window = SettingsWindow::create_settings(rect, appearance.interface.dark(os_dark), true)?;
    let (tx, rx) = mpsc::channel();
    let size = window.client_size_and_dpi();
    let mut app = SettingsApp {
        preview: PreviewSender::start(config_path),
        inbox: rx,
        size,
        scene: Scene::new(&Win32FontSource.load_ui_fonts()),
        layout: Layout::new(size.0, size.1, size.2, 0.0),
        view: View {
            appearance,
            os_dark,
            dock_has_optics: true,
            ..View::default()
        },
        frame: Vec::new(),
        damage: Damage::Full,
        present_failures: 0,
        scroll_goal: 0.0,
        drag: None,
        pressed: None,
        lights_anim: ChromeAnimation::from_state(&Lights::default().state),
        lights_tick: None,
        host_dark: appearance.interface.dark(os_dark),
        closing: false,
        knob: KnobPhysics::default(),
        wallpaper: WallpaperProbe::default(),
    };
    app.wallpaper.load(window.wake_handle());
    loop {
        let server = SettingsIpcServer::start(tx.clone(), window.wake_handle());
        window.focus_and_restore();
        app.set_focused(window.is_active());
        app.paint(&mut window);
        window.run_event_loop(&mut app);
        drop(server);
        if app.closing || !window.has_glass_backdrop() || app.present_failures < PRESENT_ATTEMPTS {
            return Ok(());
        }
        // A lost compositor surface needs a new HWND to restore the normal redirection bitmap.
        let rect = window.window_rect();
        drop(window);
        window = SettingsWindow::create_settings(rect, app.host_dark, false)?;
        app.present_failures = 0;
        app.damage = Damage::Full;
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Damage {
    #[default]
    Clean,
    Pane,
    Lights,
    Full,
}

impl Damage {
    fn mark(&mut self, next: Self) {
        if *self == Self::Clean {
            *self = next;
        } else if *self != next {
            *self = Self::Full;
        }
    }

    fn needs_frame(self, scroll: f32, target: f32) -> bool {
        self != Self::Clean || scroll != target
    }
}

/// Damped springs behind the liquid slider knob: it swells with an overshoot when pressed,
/// stretches with drag speed and wobbles back, then pops back to a solid knob on release.
#[derive(Default)]
struct KnobPhysics {
    parameter: Option<GlassParameter>,
    morph: f32,
    morph_velocity: f32,
    stretch: f32,
    stretch_velocity: f32,
    pointer: Option<(Instant, f32)>,
    pointer_velocity: f32,
    last_step: Option<Instant>,
}

impl KnobPhysics {
    const SETTLE: f32 = 0.002;

    fn track_pointer(&mut self, now: Instant, x: f32) {
        if let Some((then, last_x)) = self.pointer {
            let dt = now.duration_since(then).as_secs_f32();
            if dt > 0.0005 {
                let velocity = (x - last_x) / dt;
                self.pointer_velocity += (velocity - self.pointer_velocity) * 0.5;
            }
        }
        self.pointer = Some((now, x));
    }

    fn target(&self) -> f32 {
        if self.pointer.is_some() { 1.0 } else { 0.0 }
    }

    fn is_moving(&self) -> bool {
        self.parameter.is_some()
            && (self.morph_velocity.abs() > 0.01
                || self.stretch.abs() > Self::SETTLE
                || self.stretch_velocity.abs() > 0.01
                || (self.morph - self.target()).abs() > Self::SETTLE
                || self.pointer_velocity.abs() > 1.0)
    }

    /// Integrates to `now`. Returns whether the knob changed shape.
    fn step(&mut self, now: Instant, dragging: Option<GlassParameter>, scale: f32) -> bool {
        let dt = self
            .last_step
            .map_or(1.0 / 120.0, |then| now.duration_since(then).as_secs_f32())
            .min(1.0 / 30.0);
        self.last_step = Some(now);
        match dragging {
            Some(parameter) => {
                self.parameter = Some(parameter);
                if self.pointer.is_none() {
                    self.pointer = Some((now, f32::NAN));
                }
            }
            None => self.pointer = None,
        }
        if self.parameter.is_none() {
            self.last_step = None;
            return false;
        }
        let before = (self.morph, self.stretch);
        // Speed of the drag, decaying once the pointer rests.
        self.pointer_velocity *= (-dt * 9.0).exp();
        if !self.pointer_velocity.is_finite() {
            self.pointer_velocity = 0.0;
        }
        let stretch_goal = if dragging.is_some() {
            (self.pointer_velocity.abs() / (900.0 * scale)).min(1.0) * 0.22
        } else {
            0.0
        };
        let target = self.target();
        let mut left = dt;
        while left > 0.0 {
            let h = left.min(1.0 / 240.0);
            left -= h;
            // Swell: snappy with one small overshoot. Stretch: nearly critically damped, so
            // it leans into the drag and settles without jiggling.
            spring(
                &mut self.morph,
                &mut self.morph_velocity,
                target,
                420.0,
                0.62,
                h,
            );
            spring(
                &mut self.stretch,
                &mut self.stretch_velocity,
                stretch_goal,
                320.0,
                0.8,
                h,
            );
        }
        if !self.is_moving() {
            self.morph = target;
            self.morph_velocity = 0.0;
            self.stretch = 0.0;
            self.stretch_velocity = 0.0;
            if target == 0.0 {
                self.parameter = None;
                self.last_step = None;
                return true;
            }
        }
        (self.morph, self.stretch) != before
    }

    fn motion(&self) -> Option<SliderMotion> {
        self.parameter.map(|parameter| SliderMotion {
            parameter,
            morph: self.morph,
            stretch: self.stretch,
        })
    }
}

/// One semi-implicit Euler step of a damped spring (`zeta` < 1 overshoots).
fn spring(x: &mut f32, v: &mut f32, target: f32, stiffness: f32, zeta: f32, dt: f32) {
    let damping = 2.0 * zeta * stiffness.sqrt();
    *v += (stiffness * (target - *x) - damping * *v) * dt;
    *x += *v * dt;
}

struct SettingsApp {
    preview: PreviewSender,
    inbox: Receiver<SettingsMessage>,
    scene: Scene,
    view: View,
    layout: Layout,
    size: (u32, u32, f32),
    frame: Vec<u32>,
    damage: Damage,
    present_failures: u8,
    scroll_goal: f32,
    drag: Option<Control>,
    pressed: Option<Control>,
    /// Springs behind the traffic lights (the Finder's hover, press and focus motion).
    lights_anim: ChromeAnimation,
    /// When the traffic light springs last stepped, while they move.
    lights_tick: Option<Instant>,
    host_dark: bool,
    closing: bool,
    /// Spring physics of the liquid slider knob.
    knob: KnobPhysics,
    wallpaper: WallpaperProbe,
}

impl SettingsApp {
    fn set_appearance(&mut self, appearance: Appearance) {
        if self.view.appearance != appearance {
            let chrome = self.view.appearance.accent != appearance.accent
                || self.view.appearance.interface != appearance.interface;
            self.view.appearance = appearance;
            self.damage
                .mark(if chrome { Damage::Full } else { Damage::Pane });
        }
    }

    fn change(&mut self, update: impl FnOnce(&mut Appearance)) {
        let mut appearance = self.view.appearance;
        update(&mut appearance);
        if appearance != self.view.appearance {
            self.preview.send(appearance);
            self.set_appearance(appearance);
        }
    }

    /// Re-reads how bright the wallpaper is behind the sidebar.
    fn sample_wallpaper(&mut self, window: &SettingsWindow) {
        let frame = window.window_rect();
        let column = ScreenRect::new(
            frame.x,
            frame.y,
            (self.layout.pane.x as i32).min(frame.width),
            frame.height,
        );
        let luma = self.wallpaper.luminance(column);
        if luma.is_some() && luma != self.view.backdrop_luma {
            self.view.backdrop_luma = luma;
            self.damage = Damage::Full;
        }
    }

    fn handle_inbox(&mut self, window: &SettingsWindow) {
        self.sample_wallpaper(window);
        while let Ok(message) = self.inbox.try_recv() {
            match message {
                SettingsMessage::Focus => {
                    window.focus_and_restore();
                    self.set_focused(window.is_active());
                    self.present_failures = 0;
                    self.damage = Damage::Full;
                }
                SettingsMessage::AppearanceChanged { appearance } => {
                    self.set_appearance(appearance);
                }
            }
        }
    }

    fn activate(&mut self, control: Control) {
        self.change(|appearance| match control {
            Control::Interface(value) => appearance.interface = value,
            Control::Accent(value) => appearance.accent = value,
            Control::Mode(value) => appearance.glass.style = value,
            Control::Tint(value) => appearance.glass.tint_color = value,
            Control::Preset(value) => appearance.glass = value.apply(appearance.glass),
            Control::Reset => appearance.glass = GlassProfile::default(),
            Control::Slider(_) => {}
            Control::ToggleAnimations => {
                appearance.animations.enabled = !appearance.animations.enabled;
            }
            Control::ToggleGenie => {
                appearance.animations.genie_minimize = !appearance.animations.genie_minimize;
            }
            Control::ToggleTopScale => {
                appearance.animations.top_scale_transitions =
                    !appearance.animations.top_scale_transitions;
            }
        });
    }

    fn drag_to(&mut self, control: Control, x: f32) {
        if let Control::Slider(parameter) = control
            && let Some(&(_, row)) = self.layout.controls.iter().find(|(id, _)| *id == control)
        {
            let track = self.layout.slider_track(row);
            self.knob.track_pointer(Instant::now(), x);
            self.change(|a| parameter.set_fraction(&mut a.glass, (x - track.x) / track.width));
        }
    }

    fn scroll_by(&mut self, amount: f32) {
        self.scroll_goal = (self.scroll_goal + amount).clamp(0.0, self.layout.max_scroll);
    }

    fn update_layout(&mut self, scroll: f32) {
        let (w, h, dpi) = self.size;
        self.layout = Layout::new(w, h, dpi, scroll);
        self.scroll_goal = self.scroll_goal.min(self.layout.max_scroll);
    }

    fn set_focused(&mut self, focused: bool) {
        self.view.focused = focused;
        let changed = self.view.lights.state.on_focus_changed(focused);
        self.lights_changed(changed);
    }

    /// Retargets the traffic light springs after their state changed.
    fn lights_changed(&mut self, changed: bool) {
        if changed {
            self.lights_anim.sync_targets(&self.view.lights.state);
            self.view.lights.anim = self.lights_anim.snapshot();
            self.damage.mark(Damage::Lights);
        }
    }

    /// Advances the knob's springs to now; marks the pane dirty while anything moves.
    fn step_motion(&mut self) {
        let now = Instant::now();
        let dt = self
            .lights_tick
            .map_or(0.0, |last| now.duration_since(last).as_secs_f32().min(0.05));
        if self.lights_anim.step(dt) {
            self.view.lights.anim = self.lights_anim.snapshot();
            self.damage.mark(Damage::Lights);
        }
        self.lights_tick = self.lights_anim.is_animating().then_some(now);
        let dragging = match self.drag {
            Some(Control::Slider(parameter)) => Some(parameter),
            _ => None,
        };
        if self.knob.step(Instant::now(), dragging, self.layout.scale) {
            self.damage.mark(Damage::Pane);
        }
        self.view.slider_motion = self.knob.motion();
    }

    fn needs_frame(&self, minimized: bool) -> bool {
        !self.closing
            && !minimized
            && (self.knob.is_moving() || self.lights_anim.is_animating() || self.needs_paint())
    }

    fn needs_paint(&self) -> bool {
        self.present_failures < PRESENT_ATTEMPTS
            && self
                .damage
                .needs_frame(self.layout.scroll, self.scroll_goal)
    }

    fn select_next_control(&mut self, reverse: bool) {
        let n = self.layout.controls.len();
        let current = self.view.keyboard_focus.and_then(|id| {
            self.layout
                .controls
                .iter()
                .position(|(control, _)| *control == id)
        });
        let index = match current {
            Some(i) if reverse => (i + n - 1) % n,
            Some(i) => (i + 1) % n,
            None if reverse => n - 1,
            None => 0,
        };
        let (id, rect) = self.layout.controls[index];
        self.view.keyboard_focus = Some(id);
        let viewport = self.layout.viewport;
        let shift = if rect.y < viewport.y {
            rect.y - viewport.y - 4.0
        } else if rect.bottom() > viewport.bottom() {
            rect.bottom() - viewport.bottom() + 4.0
        } else {
            0.0
        };
        self.scroll_goal = self.layout.scroll;
        self.scroll_by(shift / self.layout.scale);
        self.damage.mark(Damage::Pane);
    }

    fn close(&mut self, window: &SettingsWindow) {
        self.closing = true;
        self.drag = None;
        self.pressed = None;
        window.request_close();
    }

    fn paint(&mut self, window: &mut SettingsWindow) {
        let size = window.client_size_and_dpi();
        if self.size != size {
            self.size = size;
            self.update_layout(self.layout.scroll);
            self.damage = Damage::Full;
        }
        if self.closing || window.is_minimized() {
            return;
        }
        self.step_motion();
        if self.scroll_goal != self.layout.scroll {
            let delta = self.scroll_goal - self.layout.scroll;
            let next = if delta.abs() < 0.8 {
                self.scroll_goal
            } else {
                self.layout.scroll + delta * 0.32
            };
            self.update_layout(next);
            self.damage.mark(Damage::Pane);
        }
        let (w, h, _) = self.size;
        let (w, h) = (w as usize, h as usize);
        let rect = match std::mem::take(&mut self.damage) {
            Damage::Clean => return,
            Damage::Pane => ScreenRect::new(
                self.layout.pane.x as i32,
                0,
                w as i32 - self.layout.pane.x as i32,
                h as i32,
            ),
            Damage::Lights => {
                let r = self.layout.lights.group_rect;
                ScreenRect::new(
                    r.x.floor() as i32,
                    r.y.floor() as i32,
                    r.right().ceil() as i32 - r.x.floor() as i32,
                    r.bottom().ceil() as i32 - r.y.floor() as i32,
                )
            }
            Damage::Full => ScreenRect::new(0, 0, w as i32, h as i32),
        };
        let dark = self.view.appearance.interface.dark(self.view.os_dark);
        if self.host_dark != dark {
            window.set_dark_mode(dark);
            self.host_dark = dark;
        }
        self.frame.resize(w * h, 0);
        self.scene.draw(
            &mut Canvas::new(&mut self.frame, w, h),
            &self.layout,
            &self.view,
            window.has_glass_backdrop(),
            rect,
        );
        match window.present_rects(w as u32, h as u32, &self.frame, &[rect]) {
            Ok(()) => self.present_failures = 0,
            Err(err) => {
                self.damage = Damage::Full;
                self.present_failures += 1;
                if self.present_failures == PRESENT_ATTEMPTS {
                    eprintln!("presenting Mako Settings: {err}");
                    if window.has_glass_backdrop() {
                        window.request_close();
                    }
                }
            }
        }
    }
}

impl SettingsWindowHandler for SettingsApp {
    fn is_drag_area(&self, x: f32, y: f32) -> bool {
        x >= self.layout.sidebar.right()
            && y < self.layout.viewport.y
            && !self.layout.nav_pill.contains(x, y)
    }

    fn window_button_at(&self, x: f32, y: f32) -> Option<crate::WindowButtonKind> {
        self.layout.window_button(x, y).map(|button| match button {
            WindowButton::Close => crate::WindowButtonKind::Close,
            WindowButton::Minimize => crate::WindowButtonKind::Minimize,
            WindowButton::Maximize => crate::WindowButtonKind::Maximize,
        })
    }

    fn cursor_shape(&self) -> WinCursor {
        WinCursor::Arrow
    }

    fn on_event(&mut self, window: &mut SettingsWindow, event: SettingsWindowEvent) {
        match event {
            SettingsWindowEvent::MouseMove { x, y, mods } => {
                let hover = self.layout.hit(x, y);
                if self.view.hovered != hover {
                    self.view.hovered = hover;
                    self.damage.mark(Damage::Pane);
                }
                let lights = &mut self.view.lights.state;
                let changed =
                    lights.on_pointer_move(&self.layout.lights, x, y) | lights.on_alt_changed(mods.alt);
                self.lights_changed(changed);
                if let Some(drag) = self.drag {
                    self.drag_to(drag, x);
                }
            }
            SettingsWindowEvent::MouseLeave => {
                if self.view.hovered.take().is_some() {
                    self.damage.mark(Damage::Pane);
                }
                let changed = self.view.lights.state.on_pointer_leave();
                self.lights_changed(changed);
            }
            SettingsWindowEvent::MouseDown {
                x, y, button: 0, ..
            } => {
                self.pressed = self.layout.hit(x, y);
                let changed = self.view.lights.state.on_pointer_down(&self.layout.lights, x, y);
                self.lights_changed(changed);
                if self.view.keyboard_focus.take().is_some() {
                    self.damage.mark(Damage::Pane);
                }
                if let Some(control @ Control::Slider(_)) = self.pressed {
                    let row = self
                        .layout
                        .controls
                        .iter()
                        .find(|(id, _)| *id == control)
                        .unwrap()
                        .1;
                    let rail = self.layout.slider_track(row);
                    if x >= rail.x - 7.0 * self.layout.scale
                        && x <= rail.right() + 7.0 * self.layout.scale
                    {
                        self.scroll_goal = self.layout.scroll;
                        self.drag = Some(control);
                        window.capture_pointer();
                        self.drag_to(control, x);
                    }
                }
            }
            SettingsWindowEvent::MouseUp {
                x, y, button: 0, ..
            } => {
                if let Some(drag) = self.drag.take() {
                    self.drag_to(drag, x);
                } else if let Some(control) = self.pressed
                    && self.layout.hit(x, y) == Some(control)
                {
                    self.activate(control);
                } else if self.view.lights.state.is_capturing() {
                    let update = self.view.lights.state.on_pointer_up(&self.layout.lights, x, y);
                    self.lights_changed(update.dirty);
                    match update.action {
                        Some(ChromeAction::Close) => self.close(window),
                        Some(ChromeAction::Minimize) => window.minimize(),
                        Some(ChromeAction::ToggleMaximize) => {
                            window.toggle_maximize();
                            self.damage = Damage::Full;
                        }
                        _ => {}
                    }
                }
                self.pressed = None;
            }
            SettingsWindowEvent::CaptureLost => {
                self.drag = None;
                self.pressed = None;
                let changed = self.view.lights.state.on_pointer_leave();
                self.lights_changed(changed);
            }
            SettingsWindowEvent::Wheel { x, y, delta_y, .. }
                if self.layout.viewport.contains(x, y) && self.drag.is_none() =>
            {
                self.scroll_by(-delta_y * 54.0);
            }
            SettingsWindowEvent::KeyDown { vk, mods } => match vk {
                vk::TAB => self.select_next_control(mods.shift),
                vk::PAGE_UP => {
                    self.scroll_by(-self.layout.viewport.height / self.layout.scale * 0.85)
                }
                vk::PAGE_DOWN => {
                    self.scroll_by(self.layout.viewport.height / self.layout.scale * 0.85)
                }
                vk::ENTER | vk::SPACE => {
                    if let Some(control) = self.view.keyboard_focus {
                        self.activate(control);
                    }
                }
                vk::LEFT | vk::RIGHT => {
                    if let Some(Control::Slider(parameter)) = self.view.keyboard_focus {
                        let dark = self.view.os_dark;
                        let step = if vk == vk::LEFT { -0.025 } else { 0.025 };
                        self.change(|a| {
                            let fraction = parameter.fraction(a.glass, a.glass_mode(dark));
                            parameter.set_fraction(&mut a.glass, fraction + step);
                        });
                    }
                }
                _ => {}
            },
            SettingsWindowEvent::SystemThemeChanged(dark) => {
                self.view.os_dark = dark;
                self.damage = Damage::Full;
            }
            SettingsWindowEvent::MoveFinished => self.sample_wallpaper(window),
            SettingsWindowEvent::WallpaperChanged => self.wallpaper.load(window.wake_handle()),
            SettingsWindowEvent::FocusChanged(focused) => {
                if !focused {
                    window.release_pointer();
                    self.drag = None;
                    self.pressed = None;
                }
                self.set_focused(focused);
                if self.view.keyboard_focus.is_some() {
                    self.damage = Damage::Full;
                }
            }
            SettingsWindowEvent::PaintRequested => {
                self.damage = Damage::Full;
            }
            SettingsWindowEvent::Resized { .. } => {
                if !window.has_glass_backdrop() {
                    self.present_failures = 0;
                }
                self.damage = Damage::Full;
            }
            SettingsWindowEvent::AnimationTick => self.paint(window),
            SettingsWindowEvent::WorkerWake => self.handle_inbox(window),
            SettingsWindowEvent::CloseRequested => self.close(window),
            _ => {}
        }
        window.set_animating(self.needs_frame(window.is_minimized()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn liquid_knob_pops_stretches_with_speed_and_settles_solid() {
        let parameter = GlassParameter::Blur;
        let mut knob = KnobPhysics::default();
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        knob.track_pointer(at(0), 100.0);
        let mut peak: f32 = 0.0;
        let mut t = 0;
        for _ in 0..60 {
            t += 8;
            knob.step(at(t), Some(parameter), 1.0);
            peak = peak.max(knob.morph);
        }
        assert!(peak > 1.03, "the swell overshoots like liquid: {peak}");
        assert!((knob.morph - 1.0).abs() < 0.02);
        // A fast drag stretches the knob along the motion.
        let mut widest: f32 = 0.0;
        for i in 1..=12 {
            t += 8;
            knob.track_pointer(at(t), 100.0 + 12.0 * i as f32);
            knob.step(at(t), Some(parameter), 1.0);
            widest = widest.max(knob.stretch);
        }
        assert!(
            (0.1..=0.25).contains(&widest),
            "drag speed stretches the knob, gently: {widest}"
        );
        // Released: it wobbles back to a solid knob and stops animating.
        let mut steps = 0;
        while knob.motion().is_some() && steps < 400 {
            t += 8;
            knob.step(at(t), None, 1.0);
            steps += 1;
        }
        assert!(knob.motion().is_none(), "settles within {steps} frames");
        assert!(!knob.is_moving());
    }

    /// Renders Settings offscreen to PNGs for visual review (no window is created):
    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows settings_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNG snapshots for manual review"]
    fn settings_snapshot() {
        let Some(dir) = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(PathBuf::from) else {
            return;
        };
        std::fs::create_dir_all(&dir).unwrap();
        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        for (name, interface, scale, scroll, sliding) in [
            (
                "dark",
                shell_core::InterfaceTheme::Dark,
                1.0f32,
                0.0f32,
                false,
            ),
            ("light", shell_core::InterfaceTheme::Light, 1.0, 0.0, false),
            ("dark-2x", shell_core::InterfaceTheme::Dark, 2.0, 0.0, false),
            (
                "dark-scrolled",
                shell_core::InterfaceTheme::Dark,
                1.0,
                400.0,
                false,
            ),
            (
                "dark-sliding-2x",
                shell_core::InterfaceTheme::Dark,
                2.0,
                400.0,
                true,
            ),
            (
                "light-sliding-2x",
                shell_core::InterfaceTheme::Light,
                2.0,
                400.0,
                true,
            ),
        ] {
            let (w, h) = ((782.0 * scale) as u32, (720.0 * scale) as u32);
            let mut layout = Layout::new(w, h, scale, 0.0);
            layout = Layout::new(w, h, scale, scroll.min(layout.max_scroll));
            let appearance = Appearance {
                interface,
                ..Appearance::default()
            };
            let view = View {
                appearance,
                dock_has_optics: true,
                focused: true,
                slider_motion: sliding.then_some(SliderMotion {
                    parameter: layout.sliders[1].parameter,
                    morph: 1.0,
                    stretch: 0.25,
                }),
                ..View::default()
            };
            let mut frame = vec![0u32; (w * h) as usize];
            scene.draw(
                &mut Canvas::new(&mut frame, w as usize, h as usize),
                &layout,
                &view,
                true,
                ScreenRect::new(0, 0, w as i32, h as i32),
            );
            let backdrop = |x: u32, y: u32| -> [f32; 3] {
                // Stand-in for the blurred desktop seen through the host backdrop.
                let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
                let base: f32 = if interface == shell_core::InterfaceTheme::Dark {
                    34.0
                } else {
                    226.0
                };
                [base + 30.0 * u, base + 10.0 * v, base + 30.0 * (1.0 - u)]
            };
            let mut rgb = Vec::with_capacity((w * h * 3) as usize);
            for y in 0..h {
                for x in 0..w {
                    let px = frame[(y * w + x) as usize];
                    let a = (px >> 24) as f32 / 255.0;
                    let bg = backdrop(x, y);
                    for (i, shift) in [16u32, 8, 0].into_iter().enumerate() {
                        let c = ((px >> shift) & 0xFF) as f32 + bg[i].min(255.0) * (1.0 - a);
                        rgb.push(c.round().clamp(0.0, 255.0) as u8);
                    }
                }
            }
            std::fs::write(
                dir.join(format!("settings-{name}.png")),
                encode_png(w, h, &rgb),
            )
            .unwrap();
        }
    }

    fn encode_png(w: u32, h: u32, rgb: &[u8]) -> Vec<u8> {
        fn crc32(bytes: &[u8]) -> u32 {
            let mut crc = !0u32;
            for &b in bytes {
                crc ^= u32::from(b);
                for _ in 0..8 {
                    crc = if crc & 1 != 0 {
                        (crc >> 1) ^ 0xEDB8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            !crc
        }
        fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            let mut body = kind.to_vec();
            body.extend_from_slice(data);
            out.extend_from_slice(&body);
            out.extend_from_slice(&crc32(&body).to_be_bytes());
        }
        let mut raw = Vec::with_capacity(rgb.len() + h as usize);
        for row in rgb.chunks((w * 3) as usize) {
            raw.push(0);
            raw.extend_from_slice(row);
        }
        let mut z = vec![0x78, 0x01];
        let blocks: Vec<&[u8]> = raw.chunks(65_535).collect();
        for (i, block) in blocks.iter().enumerate() {
            z.push(u8::from(i + 1 == blocks.len()));
            let len = block.len() as u16;
            z.extend_from_slice(&len.to_le_bytes());
            z.extend_from_slice(&(!len).to_le_bytes());
            z.extend_from_slice(block);
        }
        let (mut a, mut b) = (1u32, 0u32);
        for &byte in &raw {
            a = (a + u32::from(byte)) % 65_521;
            b = (b + a) % 65_521;
        }
        z.extend_from_slice(&((b << 16) | a).to_be_bytes());
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
        chunk(&mut out, b"IHDR", &ihdr);
        chunk(&mut out, b"IDAT", &z);
        chunk(&mut out, b"IEND", &[]);
        out
    }

    #[test]
    fn settled_settings_does_not_request_another_frame() {
        let mut damage = Damage::Clean;
        assert!(!damage.needs_frame(17.0, 17.0));
        assert!(damage.needs_frame(17.0, 30.0));
        damage.mark(Damage::Pane);
        assert!(damage.needs_frame(30.0, 30.0));
        let _ = std::mem::take(&mut damage);
        assert!(!damage.needs_frame(30.0, 30.0));
    }

    #[test]
    fn edits_without_a_dock_are_saved_once_with_the_last_value() {
        let dir = std::env::temp_dir().join(format!("mako-settings-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("dock.json");
        let pipe = format!(r"\.\pipe\mako-settings-test-missing-{}", std::process::id());
        let state = Arc::new((Mutex::new(PreviewState::default()), Condvar::new()));
        let worker = {
            let (state, path) = (state.clone(), path.clone());
            thread::spawn(move || run_preview_sender(&state, &path, &pipe))
        };
        for level in [0.28, 0.35] {
            let mut appearance = Appearance::default();
            appearance.glass.tint_level = Some(level);
            state.0.lock().unwrap().latest = Some(appearance);
            state.1.notify_one();
        }
        state.0.lock().unwrap().stop = true;
        state.1.notify_one();
        worker.join().unwrap();
        let saved = DockConfig::load_or_create(&path).unwrap().appearance();
        assert_eq!(saved.glass.tint_level, Some(0.35));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
