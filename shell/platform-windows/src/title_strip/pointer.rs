//! What the pointer does on the strips: presses the lights, drags the window and reaches what
//! the app has in its bar.

use std::sync::mpsc::SendError;
use std::time::{Duration, Instant};

use mako_chrome::{ChromeAction, TrafficLightKind};
use shell_core::ScreenRect;
use shell_core::tiling::{TileAction, compute_tile_rect};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::SystemServices::{MK_LBUTTON, MK_MBUTTON, MK_RBUTTON};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_MOUSE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEINPUT,
    SendInput, VK_LBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, HTMENU, HTSYSMENU, HWND_TOPMOST, IsZoomed, PostMessageW, SC_CLOSE, SC_MAXIMIZE,
    SC_MINIMIZE, SC_RESTORE, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetCursorPos,
    SetForegroundWindow, SetWindowPos, WM_CAPTURECHANGED, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MBUTTONUP, WM_MOUSEMOVE, WM_NCLBUTTONDOWN, WM_RBUTTONUP, WM_SYSCOMMAND,
};

use super::along::Along;
use super::bare;
use super::items::{self, Ask, Dragged, Item, item_at};
use super::paint;
use super::probe::{drags, hangs_from_bar, hit, in_menu};
use super::strip::{Aside, Opened, Part, Reach, Strip, metrics};
use super::surface::{Kind, Pointer, Surface};
use super::{Strips, Task, TitleStripAction, Word, id_of, window};
use crate::dpi::{MonitorEntry, all_monitors_metrics};
use crate::tiling::{draw_tile_preview_frame, execute_tile_action};
use crate::window_query::{class_name, frame_rect, window_pid, window_rect};

/// How long an app may take to open a menu that was pressed.
const MENU_OPENS: Duration = Duration::from_millis(500);
/// Asks a window for its system menu, at a place of the screen.
const WM_POPUPSYSTEMMENU: u32 = 0x0313;
/// A press that goes further than this is a drag.
const DRAG_PX: i32 = 6;
/// How long the pointer rests before the name of what it is on shows, in milliseconds.
const TIP_AFTER_MS: u64 = 650;

/// What the pressed button of the mouse is doing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Held {
    Nothing,
    Light(HWND),
    /// On something of the app's, that may turn into a drag of it.
    Item(HWND, POINT),
    Window {
        strip: HWND,
        last: POINT,
        snap: Option<TileAction>,
    },
}

impl Strips {
    /// Has `surface` get all of the pointer, wherever it goes.
    fn capture(&mut self, surface: HWND) {
        if let Some(surface) = self.strips.iter().find_map(|strip| strip.surface_of(surface)) {
            surface.capture();
            self.captured = Some(surface.hwnd());
        }
    }

    fn release(&mut self) {
        let Some(captured) = self.captured.take() else {
            return;
        };
        if let Some(surface) = self.strips.iter().find_map(|strip| strip.surface_of(captured)) {
            surface.release();
        }
    }

    pub(super) fn pointer(&mut self, pointer: Pointer) {
        #[cfg(test)]
        if !matches!(pointer.message, WM_MOUSELEAVE | WM_CAPTURECHANGED) {
            POINTED.set(pointer.at);
        }
        if let Held::Window { strip, last, snap } = self.held {
            self.drag(strip, last, snap, pointer.message);
            return;
        }
        let under = self
            .strips
            .iter()
            .enumerate()
            .find_map(|(n, strip)| Some((n, strip.part(pointer.surface)?)));
        let Some((index, part)) = under else {
            return;
        };
        let hwnd = self.strips[index].target;
        match pointer.message {
            WM_MOUSELEAVE => return self.left(index, part),
            WM_CAPTURECHANGED => {
                if matches!(self.held, Held::Light(of) if of == hwnd) {
                    self.held = Held::Nothing;
                    self.strips[index].chrome.on_pointer_leave();
                    self.strips[index].retarget();
                }
                return;
            }
            _ => {}
        }
        if self.over != Some((hwnd, part)) {
            self.over = Some((hwnd, part));
            // What is there may have changed with nothing to tell of it.
            if part == Part::Moved {
                self.strips[index].items = None;
            }
            self.strips[index].surface(part).watch_leave();
        }
        match part {
            Part::Lights => self.on_lights(index, pointer),
            Part::Moved => self.on_moved(index, pointer),
            Part::Bar => self.on_bar(index, part, pointer),
        }
    }

    fn left(&mut self, index: usize, part: Part) {
        let strip = &mut self.strips[index];
        let hwnd = strip.target;
        if self.over == Some((hwnd, part)) {
            self.over = None;
        }
        match part {
            Part::Lights => {
                if strip.chrome.pressed.is_none() && strip.chrome.on_pointer_leave() {
                    strip.retarget();
                }
            }
            Part::Moved => {
                if self.given.take() == Some(hwnd) {
                    post(hwnd, WM_MOUSELEAVE, 0, 0);
                }
                self.light(None);
            }
            Part::Bar => {}
        }
    }

    fn on_lights(&mut self, index: usize, pointer: Pointer) {
        let strip = &mut self.strips[index];
        let hwnd = strip.target;
        let x = (pointer.at.x - strip.frame.x) as f32;
        let y = (pointer.at.y - strip.frame.y) as f32;
        let layout = strip.layout;
        match pointer.message {
            WM_MOUSEMOVE => {
                let changed = strip.chrome.on_pointer_move(&layout, x, y);
                if changed {
                    strip.retarget();
                }
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                strip.chrome.on_pointer_down(&layout, x, y);
                if strip.chrome.pressed.is_none() {
                    if !layout.contains_group(x, y) {
                        self.on_bar(index, Part::Lights, pointer);
                    }
                    return;
                }
                strip.retarget();
                strip.pressed_at = Some(Instant::now());
                let zooms = strip.chrome.pressed == Some(TrafficLightKind::Maximize);
                strip.surface(Part::Lights).capture();
                self.captured = Some(strip.surface(Part::Lights).hwnd());
                self.held = Held::Light(hwnd);
                // A test leaves whoever is in front there.
                if zooms && !cfg!(test) {
                    // As a press on its own button does: only the window in front is animated.
                    // SAFETY: The user pressed on this app's bar.
                    let _ = unsafe { SetForegroundWindow(hwnd) };
                }
                self.announce(hwnd);
            }
            WM_LBUTTONUP => {
                let update = strip.chrome.on_pointer_up(&layout, x, y);
                strip.retarget();
                self.held = Held::Nothing;
                self.release();
                if let Some(action) = update.action {
                    self.act(hwnd, action);
                }
            }
            WM_RBUTTONUP => system_menu(hwnd),
            _ => {}
        }
    }

    /// Tells the animations that a window is about to change, as a press on its own buttons does.
    fn announce(&self, hwnd: HWND) {
        if self.actions.send(TitleStripAction::Press(id_of(hwnd))).is_ok() {
            self.dock.wake();
        }
    }

    /// Asks for a window to be maximized, or restored, with its animation.
    pub(super) fn zoom(&mut self, hwnd: HWND) {
        if self.actions.send(TitleStripAction::Zoom(id_of(hwnd))).is_ok() {
            self.dock.wake();
        } else {
            toggle_zoom(hwnd);
        }
    }

    fn act(&mut self, hwnd: HWND, action: ChromeAction) {
        let (ask, command) = match action {
            ChromeAction::ToggleMaximize => {
                let pressed = self.index(hwnd).and_then(|index| self.strips[index].pressed_at.take());
                if pressed.is_none() {
                    self.announce(hwnd);
                }
                return self.zoom(hwnd);
            }
            ChromeAction::Minimize => (TitleStripAction::Minimize(id_of(hwnd)), SC_MINIMIZE),
            ChromeAction::Close => (TitleStripAction::Close(id_of(hwnd)), SC_CLOSE),
        };
        if self.actions.send(ask).is_ok() {
            self.dock.wake();
        } else {
            post(hwnd, WM_SYSCOMMAND, command as usize, 0);
        }
    }

    /// Whether a place of the moved piece is the bar itself: it drags the window.
    fn is_bar(&self, index: usize, x: i32, y: i32) -> bool {
        let strip = &self.strips[index];
        let Some(shown) = &strip.shown else {
            return true;
        };
        match hit(strip.target, strip.frame.x + x, strip.frame.y + y) {
            None => true,
            Some(HTSYSMENU | HTMENU) => false,
            Some(_) if shown.standard => true,
            Some(what) if drags(what) => true,
            // It says nothing of its bar: what is empty and cannot be pressed is bar.
            Some(_) if strip.reach == Reach::Automation => {
                let pressed = strip.items.as_ref().and_then(|items| item_at(items, x, y));
                pressed.is_none() && shown.reading.is_plain(x)
            }
            Some(_) => false,
        }
    }

    fn on_moved(&mut self, index: usize, pointer: Pointer) {
        let strip = &self.strips[index];
        let (hwnd, reach) = (strip.target, strip.reach);
        if strip.menu.is_some() {
            return;
        }
        let x = pointer.at.x - strip.frame.x - strip.shift;
        let y = pointer.at.y - strip.frame.y;
        let app = POINT {
            x: strip.frame.x + x,
            y: pointer.at.y,
        };
        if pointer.message == WM_MOUSEMOVE {
            if let Held::Item(of, from) = self.held
                && of == hwnd
                && reach == Reach::Automation
                && (pointer.at.x - from.x).abs() + (pointer.at.y - from.y).abs() > DRAG_PX
            {
                return self.drag_item(index, from, pointer.surface);
            }
            // Over the bar itself an app is told of no pointer, and what it has under there stays
            // as it is. What was pressed follows the pointer anywhere.
            let buttons = (MK_LBUTTON | MK_RBUTTON | MK_MBUTTON).0 as usize;
            let free = self.held == Held::Nothing && pointer.held & buttons == 0;
            if free && (x < 0 || self.is_bar(index, x, y)) {
                if self.given.take() == Some(hwnd) {
                    post(hwnd, WM_MOUSELEAVE, 0, 0);
                }
                return self.light(None);
            }
            if reach == Reach::Messages {
                self.given = Some(hwnd);
                forward(hwnd, pointer, app);
            }
            return self.hover(index, x, y);
        }
        if x < 0 || self.is_bar(index, x, y) {
            return self.on_bar(index, Part::Moved, pointer);
        }
        self.hide_tip();
        if reach == Reach::Automation
            && matches!(pointer.message, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK)
            && hit(hwnd, app.x, app.y) == Some(HTMENU)
        {
            return self.open_menu(index, app);
        }
        if matches!(pointer.message, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK) {
            self.held = Held::Item(hwnd, pointer.at);
            // SAFETY: The user pressed on this app's bar.
            let _ = unsafe { SetForegroundWindow(hwnd) };
        }
        self.opened = Opened {
            at: Some(Instant::now()),
            strip: Some(hwnd),
            placed: Vec::new(),
        };
        if hit(hwnd, app.x, app.y) == Some(HTSYSMENU) {
            // The icon of a standard bar: its menu, and it closes the window when pressed twice.
            match pointer.message {
                WM_LBUTTONDBLCLK => post(hwnd, WM_SYSCOMMAND, SC_CLOSE as usize, 0),
                WM_LBUTTONUP | WM_RBUTTONUP => system_menu(hwnd),
                _ => return,
            }
            self.held = Held::Nothing;
            return;
        }
        match (reach, pointer.message) {
            (Reach::Messages, _) => forward(hwnd, pointer, app),
            (Reach::Automation, WM_LBUTTONUP) => {
                if matches!(self.held, Held::Item(of, _) if of == hwnd) {
                    self.press(index, x, y, pointer.at);
                }
            }
            (Reach::Automation, WM_RBUTTONUP) => self.give_click(hwnd, pointer.at, true),
            _ => {}
        }
        if matches!(pointer.message, WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP) {
            self.held = Held::Nothing;
            self.look_again(hwnd);
        }
    }

    fn ask_items(&mut self, ask: Ask) -> Result<(), SendError<Ask>> {
        let line = &self.line;
        let asks = self.asks.get_or_insert_with(|| {
            let line = line.clone();
            items::start(move |answer| line.say(Word::Items(answer)))
        });
        asks.send(ask)
    }

    /// Presses something of an app that only listens to the real pointer.
    fn press(&mut self, index: usize, x: i32, y: i32, at: POINT) {
        let strip = &self.strips[index];
        let Some(piece) = strip.piece() else {
            return;
        };
        let raw = strip.target.0 as isize;
        let ask = Ask::Press(raw, piece, strip.scale, x, y);
        self.pressed_at = at;
        if self.ask_items(ask).is_err() {
            self.give_click(window(raw), at, false);
        }
    }

    fn on_bar(&mut self, index: usize, part: Part, pointer: Pointer) {
        let hwnd = self.strips[index].target;
        match pointer.message {
            WM_LBUTTONDOWN => {
                self.hide_tip();
                // SAFETY: The user pressed on this app's bar.
                let _ = unsafe { SetForegroundWindow(hwnd) };
                self.begin_drag(hwnd, pointer.surface);
            }
            WM_LBUTTONDBLCLK if self.strips[index].chrome.capabilities.maximizable => {
                self.act(hwnd, ChromeAction::ToggleMaximize);
            }
            WM_RBUTTONUP => system_menu(hwnd),
            WM_MOUSEMOVE if part == Part::Bar => self.light(None),
            _ => {}
        }
    }

    // ---- Dragging the window ------------------------------------------------------------

    /// The press on something of the app's went on as a drag.
    fn drag_item(&mut self, index: usize, from: POINT, surface: HWND) {
        let strip = &self.strips[index];
        let hwnd = strip.target;
        let (x, y) = (from.x - strip.frame.x - strip.shift, from.y - strip.frame.y);
        match items::dragged(strip.items.as_deref(), strip.tabs, x, y) {
            Dragged::Window => {
                self.begin_drag(hwnd, surface);
                if let Held::Window { last, .. } = &mut self.held {
                    *last = from;
                }
            }
            Dragged::Tab(tab) => self.give_drag(hwnd, from, tab),
            Dragged::Nothing => self.held = Held::Nothing,
        }
    }

    fn begin_drag(&mut self, hwnd: HWND, surface: HWND) {
        self.light(None);
        self.capture(surface);
        self.displays = all_monitors_metrics();
        self.held = Held::Window {
            strip: hwnd,
            last: cursor(),
            snap: None,
        };
    }

    /// A maximized window that is dragged comes off the edge, under the pointer.
    fn come_off(&mut self, index: usize) {
        let strip = &self.strips[index];
        let (hwnd, full, at) = (strip.target, strip.frame, cursor());
        let along = (at.x - full.x) as f32 / full.width.max(1) as f32;
        post(hwnd, WM_SYSCOMMAND, SC_RESTORE as usize, 0);
        let until = Instant::now() + Duration::from_millis(400);
        // SAFETY: Plain read.
        while unsafe { IsZoomed(hwnd) }.as_bool() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(8));
        }
        let strip = &mut self.strips[index];
        if let Some(frame) = frame_rect(hwnd) {
            strip.frame = frame;
            let x = at.x - (frame.width as f32 * along) as i32;
            strip.move_by(x - frame.x, full.y - frame.y);
        }
        strip.place();
        strip.repaint();
        self.later(hwnd, Task::Read, 40);
    }

    fn drag(&mut self, hwnd: HWND, last: POINT, snap: Option<TileAction>, message: u32) {
        let Some(index) = self.index(hwnd) else {
            self.held = Held::Nothing;
            self.preview = None;
            return;
        };
        match message {
            WM_MOUSEMOVE => {
                let at = cursor();
                let (dx, dy) = (at.x - last.x, at.y - last.y);
                if (dx, dy) == (0, 0) {
                    return;
                }
                // SAFETY: Plain read.
                if unsafe { IsZoomed(hwnd) }.as_bool() {
                    if dx.abs() + dy.abs() <= DRAG_PX {
                        return;
                    }
                    self.come_off(index);
                } else {
                    self.strips[index].move_by(dx, dy);
                }
                let next = self.snap_for(index, at);
                if next != snap {
                    self.show_preview(hwnd, next, at);
                }
                self.held = Held::Window {
                    strip: hwnd,
                    last: at,
                    snap: next,
                };
            }
            WM_LBUTTONUP | WM_CAPTURECHANGED => {
                self.held = Held::Nothing;
                self.preview = None;
                self.release();
                if let Some(action) = snap.filter(|_| message == WM_LBUTTONUP) {
                    let pid = std::process::id();
                    execute_tile_action(action, &self.displays, &mut self.history, pid);
                }
                self.follow(hwnd);
                self.later(hwnd, Task::Still, 40);
                self.later(hwnd, Task::Read, 60);
            }
            _ => {}
        }
    }

    fn display_at(&self, at: POINT) -> Option<&MonitorEntry> {
        self.displays
            .iter()
            .find(|display| display.metrics.screen_rect.contains(at.x, at.y))
    }

    fn snap_for(&self, index: usize, at: POINT) -> Option<TileAction> {
        let display = self.display_at(at)?.metrics;
        self.strips[index]
            .chrome
            .capabilities
            .maximizable
            .then(|| paint::snap_at(display.screen_rect, display.work_area, at.x, at.y))?
    }

    fn show_preview(&mut self, hwnd: HWND, snap: Option<TileAction>, at: POINT) {
        let (Some(action), Some(display)) = (snap, self.display_at(at)) else {
            self.preview = None;
            return;
        };
        let metrics = display.metrics;
        let gap = (8.0 * metrics.dpi_scale.clamp(1.0, 2.5)).round() as i32;
        let now = frame_rect(hwnd).unwrap_or(metrics.work_area);
        let to = match action {
            TileAction::Maximize => metrics.work_area,
            _ => compute_tile_rect(action, metrics.work_area, now, gap),
        };
        let mut pixels = vec![0u32; (to.width * to.height).max(0) as usize];
        let size = (to.width as usize, to.height as usize);
        draw_tile_preview_frame(
            &mut pixels,
            size.0,
            size.1,
            metrics.dpi_scale,
            self.look.dark,
            self.look.accent,
        );
        if self.preview.is_none() {
            self.preview = Surface::new(Kind::Label);
        }
        if let Some(preview) = &self.preview {
            preview.paint(&pixels, to.width, to.height);
            show_at(preview, to.x, to.y);
        }
    }

    // ---- Giving the app the real pointer ------------------------------------------------

    /// Makes the press again on the tab where the app has it, and the drag goes on as the app's
    /// own. The pointer stays where it is if that is on the tab too.
    fn give_drag(&mut self, hwnd: HWND, from: POINT, tab: Option<ScreenRect>) {
        let Some(index) = self.index(hwnd) else {
            return;
        };
        self.held = Held::Nothing;
        self.light(None);
        let strip = &mut self.strips[index];
        let (left, shift) = (strip.frame.x, strip.shift);
        let hold = tab.and_then(|tab| items::hold_of(tab, shift, from.x - left, strip.scale));
        strip.stand(if hold.is_some() { Aside::Tabs } else { Aside::All });
        // The pointer of whoever runs the tests is theirs.
        if cfg!(test) {
            println!("would move the pointer: {hold:?}");
            return self.later(hwnd, Task::TakeBack, 1500);
        }
        let now = cursor();
        let (press, then) = match hold {
            Some(x) => (left + x, now.x),
            None => (from.x - shift, now.x - shift),
        };
        // SAFETY: The user's own press, made again where it belongs.
        unsafe {
            mouse(MOUSEEVENTF_LEFTUP);
            let _ = SetCursorPos(press, from.y);
            std::thread::sleep(Duration::from_millis(15));
            mouse(MOUSEEVENTF_LEFTDOWN);
            std::thread::sleep(Duration::from_millis(15));
            let _ = SetCursorPos(then, now.y);
        }
        self.later(hwnd, Task::TakeBack, 40);
    }

    /// A click where the app has what is at `at`, and the pointer back.
    pub(super) fn give_click(&mut self, hwnd: HWND, at: POINT, right: bool) {
        let Some(index) = self.index(hwnd) else {
            return;
        };
        let (down, up) = if right {
            (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP)
        } else {
            (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP)
        };
        // The pointer of whoever runs the tests is theirs.
        if cfg!(test) {
            println!("would move the pointer");
            return;
        }
        let shift = self.strips[index].shift;
        let now = cursor();
        self.strips[index].stand(Aside::All);
        // SAFETY: The user's own click, made again where it belongs.
        unsafe {
            let _ = SetCursorPos(at.x - shift, at.y);
            mouse(down);
            mouse(up);
            std::thread::sleep(Duration::from_millis(30));
            let _ = SetCursorPos(now.x, now.y);
        }
        self.later(hwnd, Task::TakeBack, 60);
    }

    /// Opens a menu of the app's bar, pressed at `at`, where the app has its name. It is put under
    /// the name as that is shown, and the pointer is where the app has it, as far as the app can
    /// tell. Where that cannot be, the bar goes back to where the app has it for as long as the
    /// menu is open, and the pointer with it.
    fn open_menu(&mut self, index: usize, at: POINT) {
        let hwnd = self.strips[index].target;
        self.held = Held::Nothing;
        // SAFETY: The user pressed on this app's bar.
        let _ = unsafe { SetForegroundWindow(hwnd) };
        self.stand_for_menu(index);
        post(hwnd, WM_NCLBUTTONDOWN, HTMENU as usize, packed(at));
    }

    /// The same for a menu that is open already, as by its key.
    pub(super) fn menu_came(&mut self, menu: HWND) {
        if class_name(menu) != "#32768" {
            return;
        }
        let (pid, rect) = (window_pid(menu), window_rect(menu));
        let of_bar = |strip: &Strip| {
            strip.pid == pid
                && !strip.hidden
                && strip.aside == Aside::No
                && strip.shown.as_ref().is_some_and(|shown| shown.menu)
                && strip.bar().zip(rect).is_some_and(|((height, _), rect)| {
                    hangs_from_bar(rect, strip.frame, height, strip.scale)
                })
        };
        let Some(index) = self.strips.iter().position(of_bar) else {
            return;
        };
        if self.strips[index].menu.is_none() {
            self.stand_for_menu(index);
        }
        if let Some(rect) = rect.filter(|_| self.strips[index].along.is_some()) {
            let strip = &self.strips[index];
            let most = metrics(strip.frame).screen_rect.right() - rect.width;
            let x = (rect.x + strip.shift).min(most.max(rect.x));
            let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
            // SAFETY: A menu that is up for a moment; only its place changes.
            let _ = unsafe { SetWindowPos(menu, None, x, rect.y, 0, 0, flags) };
        }
    }

    fn stand_for_menu(&mut self, index: usize) {
        self.light(None);
        let strip = &mut self.strips[index];
        let hwnd = strip.target;
        strip.menu = Some(Instant::now() + MENU_OPENS);
        // The arrow would be drawn in another size on a display that is scaled.
        let bar = strip.piece().filter(|_| (strip.scale - 1.0).abs() < 0.01);
        // Its menus reach a few pixels into the bar.
        let bar = bar.map(|bar| ScreenRect::new(bar.x, bar.y, bar.width, bar.height - 5));
        strip.along = bar.and_then(|bar| Along::start(bar, strip.shift));
        if strip.along.is_none() {
            self.take_pointer_along(index, -self.strips[index].shift);
            self.strips[index].stand(Aside::Menu);
        }
        self.later(hwnd, Task::TakeBack, 40);
    }

    /// Keeps the pointer on what it is on in the bar, as that moves.
    fn take_pointer_along(&self, index: usize, by: i32) {
        let strip = &self.strips[index];
        let (at, Some((height, cut))) = (cursor(), strip.bar()) else {
            return;
        };
        // Where the pieces that move are before they do.
        let from = strip.frame.x + (-by).max(0);
        if !(from..from + cut).contains(&at.x)
            || !(strip.frame.y..strip.frame.y + height).contains(&at.y)
        {
            return;
        }
        // The pointer of whoever runs the tests is theirs.
        if cfg!(test) {
            println!("would move the pointer by {by}");
            return;
        }
        // SAFETY: Along with what it is on.
        let _ = unsafe { SetCursorPos(at.x + by, at.y) };
    }

    /// Puts the strip back once no button is held and no menu is open.
    pub(super) fn take_back(&mut self, hwnd: HWND) {
        // SAFETY: Plain read.
        if unsafe { GetAsyncKeyState(i32::from(VK_LBUTTON.0)) } < 0 {
            return self.later(hwnd, Task::TakeBack, 40);
        }
        let Some(index) = self.index(hwnd) else {
            return;
        };
        if let Some(opens) = self.strips[index].menu {
            if Instant::now() < opens || in_menu(hwnd) {
                return self.later(hwnd, Task::TakeBack, 40);
            }
            self.strips[index].menu = None;
            if self.strips[index].along.take().is_some() {
                return self.look_again(hwnd);
            }
            self.take_pointer_along(index, self.strips[index].shift);
        }
        if self.strips[index].stand(Aside::No) {
            self.came_back(index);
        }
        self.look_again(hwnd);
    }

    // ---- What the pointer is on ---------------------------------------------------------

    fn hover(&mut self, index: usize, x: i32, y: i32) {
        let strip = &mut self.strips[index];
        let hwnd = strip.target;
        let Some(items) = &strip.items else {
            // Until it is known again what is there, only what the pointer is still on stays lit.
            let still = |(of, item): &(HWND, Item)| *of == hwnd && item.rect.contains(x, y);
            if !self.lit.as_ref().is_some_and(still) {
                self.light(None);
            }
            let strip = &mut self.strips[index];
            if strip.listing || !strip.at_rest() {
                return;
            }
            let Some(piece) = strip.piece() else {
                return;
            };
            strip.listing = true;
            let ask = Ask::List(hwnd.0 as isize, piece, strip.scale);
            if self.ask_items(ask).is_err() {
                self.strips[index].listing = false;
            }
            return;
        };
        let item = item_at(items, x, y).cloned();
        self.light(item.map(|item| (hwnd, item)));
    }

    /// Nothing of a window is lit any more: it moved, or what is in its bar did.
    pub(super) fn unlight(&mut self, hwnd: HWND) {
        if self.lit.as_ref().is_some_and(|(of, _)| *of == hwnd) {
            self.light(None);
        }
    }

    /// Lights up what the pointer is on: the app cannot, as for it the pointer is elsewhere.
    pub(super) fn light(&mut self, what: Option<(HWND, Item)>) {
        if what == self.lit {
            return;
        }
        self.lit = what;
        self.hide_tip();
        if let Some(glow) = &self.glow {
            glow.hide();
        }
        let Some((hwnd, item)) = self.lit.clone() else {
            return;
        };
        let Some(strip) = self.index(hwnd).map(|index| &self.strips[index]) else {
            return;
        };
        let Some((height, cut)) = strip.bar() else {
            return;
        };
        let (left, right) = (item.rect.x.max(0), item.rect.right().min(cut));
        let (top, bottom) = (item.rect.y.max(1), item.rect.bottom().min(height));
        if right - left < 4 || bottom - top < 4 {
            return;
        }
        let pixels = paint::glow(right - left, bottom - top, strip.is_dark(), strip.scale);
        let place = (strip.frame.x + strip.shift + left, strip.frame.y + top);
        if self.glow.is_none() {
            self.glow = Surface::new(Kind::Label);
        }
        if let Some(glow) = &self.glow {
            glow.paint(&pixels, right - left, bottom - top);
            show_at(glow, place.0, place.1);
        }
        self.later(hwnd, Task::Tip, TIP_AFTER_MS);
    }

    pub(super) fn show_tip(&mut self) {
        let Some((hwnd, item)) = &self.lit else {
            return;
        };
        let name = item.name.trim();
        let Some(strip) = self.index(*hwnd).map(|index| &self.strips[index]) else {
            return;
        };
        let Some((height, _)) = strip.bar().filter(|_| !name.is_empty() && !strip.hidden) else {
            return;
        };
        let (pixels, width, tall) = paint::tip(name, strip.is_dark(), strip.scale);
        let x = strip.frame.x + strip.shift + item.rect.x.max(0);
        let y = strip.frame.y + height + (6.0 * strip.scale) as i32;
        let x = self.display_at(POINT { x, y }).map_or(x, |display| {
            x.min(display.metrics.screen_rect.right() - width - 4)
        });
        if self.tip.is_none() {
            self.tip = Surface::new(Kind::Label);
        }
        if let Some(tip) = &self.tip {
            tip.paint(&pixels, width, tall);
            show_at(tip, x, y);
        }
    }

    fn hide_tip(&mut self) {
        if let Some(tip) = &self.tip {
            tip.hide();
        }
        self.due.retain(|(.., task)| *task != Task::Tip);
    }
}

/// Maximizes the window, or restores it, at once.
pub(super) fn toggle_zoom(hwnd: HWND) {
    // SAFETY: Plain read.
    let zoomed = unsafe { IsZoomed(hwnd) }.as_bool();
    let command = if zoomed { SC_RESTORE } else { SC_MAXIMIZE };
    post(hwnd, WM_SYSCOMMAND, command as usize, 0);
}

#[cfg(test)]
thread_local! {
    /// Tests drag with messages, and leave the real pointer alone.
    static POINTED: std::cell::Cell<POINT> = std::cell::Cell::default();
}

fn cursor() -> POINT {
    let mut at = POINT::default();
    // SAFETY: Plain read.
    let _ = unsafe { GetCursorPos(&mut at) };
    #[cfg(test)]
    {
        at = POINTED.get();
    }
    at
}

fn post(hwnd: HWND, message: u32, wparam: usize, lparam: isize) {
    // SAFETY: No pointers; the app takes it when it gets to it.
    let _ = unsafe { PostMessageW(Some(hwnd), message, WPARAM(wparam), LPARAM(lparam)) };
}

fn packed(at: POINT) -> isize {
    (((at.y as u32 & 0xFFFF) << 16) | (at.x as u32 & 0xFFFF)) as i32 as isize
}

/// Passes a mouse message on, for a place of the screen the app has it at.
fn forward(hwnd: HWND, pointer: Pointer, at: POINT) {
    let mut inside = at;
    // SAFETY: Plain conversion.
    let _ = unsafe { ScreenToClient(hwnd, &mut inside) };
    post(hwnd, pointer.message, pointer.held, packed(inside));
}

fn system_menu(hwnd: HWND) {
    if bare::is(hwnd) {
        return bare::menu(hwnd);
    }
    // SAFETY: The menu needs its window in front to close when the user clicks elsewhere.
    let _ = unsafe { SetForegroundWindow(hwnd) };
    post(hwnd, WM_POPUPSYSTEMMENU, 0, packed(cursor()));
}

/// # Safety
///
/// Sends the user's own button again: the caller put the pointer where it goes.
unsafe fn mouse(flags: MOUSE_EVENT_FLAGS) {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    // SAFETY: One well-formed event.
    unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
}

fn show_at(surface: &Surface, x: i32, y: i32) {
    let flags = SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
    // SAFETY: Our own window.
    let _ = unsafe { SetWindowPos(surface.hwnd(), Some(HWND_TOPMOST), x, y, 0, 0, flags) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_left_of_the_main_display_survives_the_message() {
        let there = packed(POINT { x: -1850, y: 120 });
        assert_eq!(there as u16 as i16, -1850);
        assert_eq!((there >> 16) as u16 as i16, 120);
    }
}
