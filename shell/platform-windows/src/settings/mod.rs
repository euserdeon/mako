//! Dock preferences hosted by the Finder window and compositor.

mod glyphs;
mod layout;
mod scene;

use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use finder_render::primitives::Canvas;
use shell_core::{Appearance, GlassProfile, MonitorMetrics, ScreenRect};
use shell_ports::FontSourcePort;
use windows::Win32::UI::WindowsAndMessaging::{
    GUITHREADINFO, GetGUIThreadInfo, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
};

use crate::DockLaunchTrace;
use crate::finder_fonts::Win32FontSource;
use crate::finder_window::{
    FinderWakeHandle, FinderWindow, FinderWindowEvent, FinderWindowHandler, WinCursor, vk,
    windows_apps_use_dark_theme,
};
use crate::window::DockWakeHandle;

use self::layout::{Control, Layout, WindowButton};
use self::scene::{Scene, View};

const PRESENT_ATTEMPTS: u8 = 3;

struct Shared {
    appearance: Appearance,
    pending_preview: bool,
    wake: Option<FinderWakeHandle>,
    show_requested: bool,
    stop: bool,
}

impl Shared {
    fn preview(&mut self, update: impl FnOnce(&mut Appearance)) -> bool {
        if self.stop {
            return false;
        }
        let before = self.appearance;
        update(&mut self.appearance);
        self.appearance != before && !std::mem::replace(&mut self.pending_preview, true)
    }
}

/// Owner of the single Settings window and its coalesced live appearance preview.
pub struct SettingsWindow {
    shared: Arc<Mutex<Shared>>,
    thread: Option<JoinHandle<()>>,
}

impl SettingsWindow {
    pub fn new(appearance: Appearance) -> Self {
        Self {
            shared: Arc::new(Mutex::new(Shared {
                appearance,
                pending_preview: false,
                wake: None,
                show_requested: false,
                stop: false,
            })),
            thread: None,
        }
    }

    pub fn take_preview(&self) -> Option<Appearance> {
        let mut shared = self.shared.lock().unwrap();
        std::mem::take(&mut shared.pending_preview).then_some(shared.appearance)
    }

    pub fn trace_dock_input(&self, trace: DockLaunchTrace) {
        let Some(wake) = self.shared.try_lock().ok().and_then(|state| state.wake) else {
            trace.record(format_args!("settings=unavailable blocked=false"));
            return;
        };
        let hwnd = wake.hwnd();
        let mut info = GUITHREADINFO {
            cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: These query the Settings thread without sending it messages or taking its lock.
        let (visible, minimized, captured) = unsafe {
            let thread = GetWindowThreadProcessId(hwnd, None);
            let captured = (thread != 0 && GetGUIThreadInfo(thread, &mut info).is_ok())
                .then_some(info.hwndCapture == hwnd);
            (
                IsWindowVisible(hwnd).as_bool(),
                IsIconic(hwnd).as_bool(),
                captured,
            )
        };
        // A left-button message reached Dock, so this click was not blocked by Settings.
        trace.record(format_args!(
            "settings_hwnd={hwnd:?} visible={visible} minimized={minimized} captured={captured:?} blocked=false"
        ));
    }

    pub fn stop_and_take_preview(&self) -> Option<Appearance> {
        let mut shared = self.shared.lock().unwrap();
        if !std::mem::replace(&mut shared.stop, true)
            && let Some(wake) = shared.wake
        {
            wake.wake();
        }
        std::mem::take(&mut shared.pending_preview).then_some(shared.appearance)
    }

    pub fn update(&self, update: impl FnOnce(&mut Appearance)) -> Appearance {
        let mut shared = self.shared.lock().unwrap();
        update(&mut shared.appearance);
        if let Some(wake) = shared.wake {
            wake.wake();
        }
        shared.appearance
    }

    pub fn show(
        &mut self,
        monitor: MonitorMetrics,
        dock_wake: DockWakeHandle,
        dock_has_optics: bool,
    ) -> std::io::Result<()> {
        {
            let mut shared = self.shared.lock().unwrap();
            shared.show_requested = true;
            if let Some(wake) = shared.wake {
                wake.wake();
                return Ok(());
            }
        }
        if self
            .thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
        {
            return Ok(());
        }
        let shared = self.shared.clone();
        self.thread = Some(thread::Builder::new().name("mako-settings".into()).spawn(
            move || {
                if let Err(err) = run_window(shared, monitor, dock_wake, dock_has_optics) {
                    eprintln!("opening Mako Settings: {err}");
                }
            },
        )?);
        Ok(())
    }
}

impl Drop for SettingsWindow {
    fn drop(&mut self) {
        self.stop_and_take_preview();
    }
}

fn run_window(
    shared: Arc<Mutex<Shared>>,
    monitor: MonitorMetrics,
    dock_wake: DockWakeHandle,
    dock_has_optics: bool,
) -> Result<(), shell_ports::PortError> {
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
    let appearance = shared.lock().unwrap().appearance;
    let os_dark = windows_apps_use_dark_theme();
    let mut window = FinderWindow::create_settings(rect, appearance.interface.dark(os_dark), true)?;
    let size = window.client_size_and_dpi();
    let mut app = SettingsApp {
        shared: shared.clone(),
        dock_wake,
        size,
        scene: Scene::new(&Win32FontSource.load_ui_fonts()),
        layout: Layout::new(size.0, size.1, size.2, 0.0),
        view: View {
            appearance,
            os_dark,
            dock_has_optics,
            ..View::default()
        },
        frame: Vec::new(),
        damage: Damage::Full,
        present_failures: 0,
        scroll_goal: 0.0,
        drag: None,
        pressed: None,
        pressed_window_button: None,
        visible: true,
        host_dark: appearance.interface.dark(os_dark),
    };
    loop {
        {
            let mut state = shared.lock().unwrap();
            if state.stop {
                return Ok(());
            }
            state.show_requested = false;
            state.wake = Some(window.wake_handle());
            app.set_appearance(state.appearance);
        }
        app.paint(&mut window);
        window.run_event_loop(&mut app);
        {
            let mut state = shared.lock().unwrap();
            state.wake = None;
            if state.stop || !window.has_glass_backdrop() || app.present_failures < PRESENT_ATTEMPTS
            {
                return Ok(());
            }
        }
        // A lost compositor surface needs a new HWND to restore the normal redirection bitmap.
        let rect = window.window_rect();
        drop(window);
        window = FinderWindow::create_settings(rect, app.host_dark, false)?;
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

struct SettingsApp {
    shared: Arc<Mutex<Shared>>,
    dock_wake: DockWakeHandle,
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
    pressed_window_button: Option<WindowButton>,
    visible: bool,
    host_dark: bool,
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
        let (appearance, wake) = {
            let mut state = self.shared.lock().unwrap();
            let wake = state.preview(update);
            (state.appearance, wake)
        };
        if wake {
            self.dock_wake.wake();
        }
        self.set_appearance(appearance);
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

    fn needs_frame(&self, minimized: bool) -> bool {
        self.visible
            && !minimized
            && self.present_failures < PRESENT_ATTEMPTS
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

    fn hide(&mut self, window: &FinderWindow) {
        self.visible = false;
        self.drag = None;
        self.pressed = None;
        self.pressed_window_button = None;
        self.view.hovered = None;
        self.view.lights_hovered = false;
        window.hide();
    }

    fn paint(&mut self, window: &mut FinderWindow) {
        let size = window.client_size_and_dpi();
        if self.size != size {
            self.size = size;
            self.update_layout(self.layout.scroll);
            self.damage = Damage::Full;
        }
        if !self.visible || window.is_minimized() {
            return;
        }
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

impl FinderWindowHandler for SettingsApp {
    fn is_drag_area(&self, x: f32, y: f32) -> bool {
        x >= self.layout.sidebar.right()
            && y < self.layout.viewport.y
            && !self.layout.nav_pill.contains(x, y)
    }

    fn cursor_shape(&self) -> WinCursor {
        WinCursor::Arrow
    }

    fn on_event(&mut self, window: &mut FinderWindow, event: FinderWindowEvent) {
        match event {
            FinderWindowEvent::MouseMove { x, y, .. } => {
                let hover = self.layout.hit(x, y);
                if self.view.hovered != hover {
                    self.view.hovered = hover;
                    self.damage.mark(Damage::Pane);
                }
                let lights_hovered = self.layout.lights.group_rect.contains(x, y);
                if self.view.lights_hovered != lights_hovered {
                    self.view.lights_hovered = lights_hovered;
                    self.damage.mark(Damage::Lights);
                }
                if let Some(drag) = self.drag {
                    self.drag_to(drag, x);
                }
            }
            FinderWindowEvent::MouseLeave => {
                if self.view.hovered.take().is_some() {
                    self.damage.mark(Damage::Pane);
                }
                if std::mem::take(&mut self.view.lights_hovered) {
                    self.damage.mark(Damage::Lights);
                }
            }
            FinderWindowEvent::MouseDown {
                x, y, button: 0, ..
            } => {
                self.pressed = self.layout.hit(x, y);
                self.pressed_window_button = self.layout.window_button(x, y);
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
            FinderWindowEvent::MouseUp {
                x, y, button: 0, ..
            } => {
                if let Some(drag) = self.drag.take() {
                    self.drag_to(drag, x);
                } else if let Some(control) = self.pressed
                    && self.layout.hit(x, y) == Some(control)
                {
                    self.activate(control);
                } else if let Some(button) = self.pressed_window_button
                    && self.layout.window_button(x, y) == Some(button)
                {
                    match button {
                        WindowButton::Close => self.hide(window),
                        WindowButton::Minimize => window.minimize(),
                        WindowButton::Maximize => {
                            window.toggle_maximize();
                            self.damage = Damage::Full;
                        }
                    }
                }
                self.pressed = None;
                self.pressed_window_button = None;
            }
            FinderWindowEvent::CaptureLost => {
                self.drag = None;
                self.pressed = None;
                self.pressed_window_button = None;
            }
            FinderWindowEvent::Wheel { x, y, delta_y, .. }
                if self.layout.viewport.contains(x, y) && self.drag.is_none() =>
            {
                self.scroll_by(-delta_y * 54.0);
            }
            FinderWindowEvent::KeyDown { vk, mods } => match vk {
                vk::ESCAPE => self.hide(window),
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
            FinderWindowEvent::SystemThemeChanged(dark) => {
                self.view.os_dark = dark;
                self.damage = Damage::Full;
            }
            FinderWindowEvent::FocusChanged(focused) => {
                if !focused {
                    window.release_pointer();
                    self.drag = None;
                    self.pressed = None;
                    self.pressed_window_button = None;
                }
                self.view.focused = focused;
                self.damage.mark(if self.view.keyboard_focus.is_some() {
                    Damage::Full
                } else {
                    Damage::Lights
                });
            }
            FinderWindowEvent::PaintRequested => {
                self.damage = Damage::Full;
            }
            FinderWindowEvent::Resized { .. } => {
                if !window.has_glass_backdrop() {
                    self.present_failures = 0;
                }
                self.damage = Damage::Full;
            }
            FinderWindowEvent::AnimationTick => self.paint(window),
            FinderWindowEvent::WorkerWake => {
                let (appearance, show, stop) = {
                    let mut state = self.shared.lock().unwrap();
                    (
                        state.appearance,
                        std::mem::take(&mut state.show_requested),
                        state.stop,
                    )
                };
                if stop {
                    window.request_close();
                    return;
                }
                self.set_appearance(appearance);
                if show {
                    self.visible = true;
                    window.focus_and_restore();
                    self.view.focused = window.is_active();
                    self.present_failures = 0;
                    self.damage = Damage::Full;
                }
            }
            FinderWindowEvent::CloseRequested => self.hide(window),
            _ => {}
        }
        window.set_animating(self.needs_frame(window.is_minimized()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn settings_coalesces_edits_and_flushes_the_last_preview_on_shutdown() {
        let settings = SettingsWindow::new(Appearance::default());
        {
            let mut state = settings.shared.lock().unwrap();
            assert!(state.preview(|a| a.glass.tint_level = Some(0.28)));
            assert!(!state.preview(|a| a.glass.tint_level = Some(0.35)));
        }
        let last = settings.stop_and_take_preview().unwrap();
        assert_eq!(last.glass.tint_level, Some(0.35));
        assert!(settings.take_preview().is_none());
    }
}
