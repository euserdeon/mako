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
    GetAsyncKeyState, GetDoubleClickTime, INPUT, INPUT_0, INPUT_MOUSE, MOUSE_EVENT_FLAGS,
    MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEINPUT,
    SendInput, VK_LBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, HTCLIENT, HTMENU, HTSYSMENU, HWND_TOPMOST, IsChild, IsZoomed, PostMessageW,
    SC_CLOSE, WM_NCMOUSEMOVE, WindowFromPoint,
    SC_MINIMIZE, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetCursorPos,
    SetForegroundWindow, SetWindowPos, WM_CAPTURECHANGED, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MBUTTONDBLCLK, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE, WM_NCLBUTTONDOWN,
    WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSCOMMAND,
};

use super::along::Along;
use super::bare;
use super::ghost::Ghost;
use super::items::{self, Ask, Dragged, Item, item_at};
use super::paint;
use super::probe::{drags, hangs_from_bar, hit, in_menu};
use super::strip::{Aside, Opened, Part, Reach, Strip, metrics};
use super::surface::{Kind, Pointer, Surface};
use super::{Strips, Task, TitleStripAction, Word, id_of, window};
use crate::dpi::{MonitorEntry, all_monitors_metrics};
use crate::foreign_window::{self, Ask as WindowAsk};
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
        if self.ghost.is_some() {
            match while_carried(&pointer) {
                Carried::AsUsual => {}
                Carried::Nothing => return,
                Carried::LetGo => return self.let_the_pointer_be(),
            }
        }
        if let Held::Window { strip, last, snap } = self.held {
            self.drag(strip, last, snap, pointer.message);
            return;
        }
        let under = self
            .strips
            .iter()
            .enumerate()
            .find_map(|(n, strip)| Some((n, strip.part(pointer.surface, pointer.at)?)));
        let Some((index, part)) = under else {
            return;
        };
        let hwnd = self.strips[index].target;
        match pointer.message {
            // What is inside of the app's window has both parts, and a leave tells of neither.
            WM_MOUSELEAVE if self.strips[index].is_caught(pointer.surface) => {
                self.over.take_if(|(of, _)| *of == hwnd);
                return self.left(index, Part::Moved);
            }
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
                let (catches, input) = (strip.catches(), strip.input);
                // A press kept as it leaves is a drag of what was pressed, which the app goes on
                // with: it gets the real pointer from then on.
                if let Some(kept) = self.kept.take_if(|kept| kept.hwnd == hwnd) {
                    let (message, at, held) = (kept.message, kept.at, kept.held);
                    let surface = HWND::default();
                    forward(input, Pointer { surface, message, at, held }, kept.app);
                    self.given = None;
                }
                if self.given.take() == Some(hwnd) {
                    let at = cursor();
                    if catches && is_on(input, at) {
                        // It takes a pointer that went on to its own window for one that never
                        // left, and would no more watch for it to leave: told where it is, it does.
                        post(input, WM_NCMOUSEMOVE, HTCLIENT as usize, packed(at));
                    } else {
                        post(input, WM_MOUSELEAVE, 0, 0);
                    }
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
                if zooms {
                    // As a press on its own button does: only the window in front is animated.
                    bring_forward(hwnd);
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
            // An app that takes the pointer to be on its own window is told all of where it goes,
            // and lights what it is on itself, in its own way, as it does with no marbles. What it
            // opens meanwhile, as the card of a tab, goes where what it is for is shown.
            if self.strips[index].catches() {
                self.hide_tip();
                if self.opened.strip != Some(hwnd) {
                    self.opened = Opened { at: None, strip: Some(hwnd), placed: Vec::new() };
                }
                self.opened.at = Some(Instant::now());
                return self.pass_on(hwnd, pointer, app);
            }
            // Over the bar itself an app is told of no pointer, and what it has under there stays
            // as it is. What was pressed follows the pointer anywhere.
            let buttons = (MK_LBUTTON | MK_RBUTTON | MK_MBUTTON).0 as usize;
            let free = self.held == Held::Nothing && pointer.held & buttons == 0;
            if free && (x < 0 || self.is_bar(index, x, y)) {
                if self.given.take() == Some(hwnd) {
                    post(self.strips[index].input, WM_MOUSELEAVE, 0, 0);
                }
                return self.light(None);
            }
            if reach == Reach::Messages {
                self.pass_on(hwnd, pointer, app);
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
            bring_forward(hwnd);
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
            (Reach::Messages, _) => self.pass_on(hwnd, pointer, app),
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

    /// Passes the pointer on to an app that takes mouse messages, with a press kept until it is a
    /// click or a drag: see `pass_on`.
    fn pass_on(&mut self, hwnd: HWND, pointer: Pointer, app: POINT) {
        let Some(index) = self.index(hwnd) else {
            return;
        };
        let kept = self.kept.filter(|kept| kept.hwnd == hwnd);
        let (catches, input) = (self.strips[index].catches(), self.strips[index].input);
        let (passed, now) = pass_on(kept, catches, hwnd, pointer, app);
        self.kept = now;
        for &(message, held, at) in &passed {
            self.given = Some(hwnd);
            forward(input, Pointer { message, held, ..pointer }, at);
        }
        let dragged = kept.is_some() && now.is_none() && pointer.message == WM_MOUSEMOVE;
        if dragged && catches {
            self.carry(index);
        }
    }

    /// The app drags what was pressed in its bar, and from now on has the real pointer, which it
    /// takes to be where it has its bar: so until it lets go the bar is where the app has it, and
    /// the pointer goes along with what it is on.
    fn carry(&mut self, index: usize) {
        self.light(None);
        let strip = &mut self.strips[index];
        let (hwnd, shift) = (strip.target, strip.shift);
        strip.carries = true;
        // The app follows the real pointer from here on, and has it where its bar is: the real
        // one goes there, hidden over the app, and the one seen stays over what is dragged, by the
        // marbles where the strip shows it.
        if self.take_pointer_along(index, -shift) && self.strips[index].hide_pointer(true) {
            self.ghost = Ghost::show(shift).map(|ghost| (hwnd, shift, ghost));
            if self.ghost.is_none() {
                self.strips[index].hide_pointer(false);
            }
        }
        if self.ghost.is_none() {
            self.strips[index].stand(Aside::Tabs);
        }
        self.later(hwnd, Task::TakeBack, 40);
    }

    /// The pointer seen is the real one again, where it was seen. When what was dragged was let go,
    /// or came off the app into a window of its own, which follows the real pointer from where it is.
    pub(super) fn let_the_pointer_be(&mut self) {
        let Some((hwnd, shift, ghost)) = self.ghost.take() else {
            return;
        };
        drop(ghost);
        let at = cursor();
        if super::may_move_pointer() {
            // SAFETY: Back by as much as it was taken.
            let _ = unsafe { SetCursorPos(at.x + shift, at.y) };
        }
        if let Some(index) = self.index(hwnd) {
            let strip = &mut self.strips[index];
            strip.carries = false;
            let _ = strip.hide_pointer(false);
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
                bring_forward(hwnd);
                self.begin_drag(hwnd, pointer.surface);
            }
            WM_LBUTTONDBLCLK if self.strips[index].chrome.capabilities.maximizable => {
                // SAFETY: Plain reads.
                let (zoomed, double) = unsafe { (IsZoomed(hwnd).as_bool(), GetDoubleClickTime()) };
                let window = Duration::from_millis(u64::from(double));
                if zooms_on_second_press(self.coming_off, hwnd, zoomed, window) {
                    self.act(hwnd, ChromeAction::ToggleMaximize);
                }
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
        self.coming_off = None;
        self.capture(surface);
        self.displays = all_monitors_metrics();
        self.held = Held::Window {
            strip: hwnd,
            last: cursor(),
            snap: None,
        };
    }

    /// A maximized window that is dragged comes off the edge, under the pointer.
    /// Asks a maximized window that is dragged to come off the edge, once. It is not waited for:
    /// an app may take its time, or only do it once the button is let go, and the pointer over every
    /// bar would stand still meanwhile.
    fn ask_to_come_off(&mut self, index: usize, at: POINT) {
        let strip = &self.strips[index];
        let (hwnd, full) = (strip.target, strip.frame);
        let along = (at.x - full.x) as f32 / full.width.max(1) as f32;
        ask_window(hwnd, WindowAsk::Restore);
        let asked = Instant::now();
        self.coming_off = Some(ComingOff { hwnd, asked, along, top: full.y, placed: false });
    }

    /// The window came off the edge: it goes under the pointer, as far along as it was held.
    fn came_off(&mut self, index: usize, at: POINT, off: ComingOff) {
        let strip = &mut self.strips[index];
        let hwnd = strip.target;
        strip.came_off = true;
        if let Some(frame) = frame_rect(hwnd) {
            strip.frame = frame;
            let x = at.x - (frame.width as f32 * off.along) as i32;
            strip.move_by(x - frame.x, off.top - frame.y);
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
                let asked = self.coming_off.filter(|off| off.hwnd == hwnd);
                // SAFETY: Plain read.
                if unsafe { IsZoomed(hwnd) }.as_bool() {
                    if asked.is_none() && dx.abs() + dy.abs() > DRAG_PX {
                        self.ask_to_come_off(index, at);
                    }
                    // Nothing moves until it has come off.
                    return;
                }
                match asked {
                    Some(off) if !off.placed => {
                        self.coming_off = Some(ComingOff { placed: true, ..off });
                        self.came_off(index, at, off);
                    }
                    _ => self.strips[index].move_by(dx, dy),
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
        // The pointer of whoever runs the tests is theirs, but in a run over real apps they asked for.
        if !super::may_move_pointer() {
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
        // The pointer of whoever runs the tests is theirs, but in a run over real apps they asked for.
        if !super::may_move_pointer() {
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
        bring_forward(hwnd);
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
    /// Whether it was taken.
    fn take_pointer_along(&self, index: usize, by: i32) -> bool {
        let strip = &self.strips[index];
        let (at, Some((height, cut))) = (cursor(), strip.bar()) else {
            return false;
        };
        // Where the pieces that move are before they do.
        let from = strip.frame.x + (-by).max(0);
        if !(from..from + cut).contains(&at.x)
            || !(strip.frame.y..strip.frame.y + height).contains(&at.y)
        {
            return false;
        }
        // The pointer of whoever runs the tests is theirs, but in a run over real apps they asked for.
        if !super::may_move_pointer() {
            println!("would move the pointer by {by}");
            return false;
        }
        // SAFETY: Along with what it is on.
        unsafe { SetCursorPos(at.x + by, at.y) }.is_ok()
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
        if self.ghost.as_ref().is_some_and(|(of, ..)| *of == hwnd) {
            self.let_the_pointer_be();
        } else if std::mem::take(&mut self.strips[index].carries) {
            self.take_pointer_along(index, self.strips[index].shift);
        }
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
        // One that lights what the pointer is on itself is not asked what is in its bar.
        if strip.catches() {
            return self.light(None);
        }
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
    ask_window(hwnd, zoom_ask(zoomed));
}

/// What a press that zooms a window asks of it.
fn zoom_ask(zoomed: bool) -> WindowAsk {
    if zoomed {
        WindowAsk::Restore
    } else {
        WindowAsk::Maximize
    }
}

/// Asks a window to come off the edge or to fill its display. Not with `WM_SYSCOMMAND`, but where
/// Windows refuses anything else: an app made with WinUI 3 drops `SC_RESTORE` while the button is
/// held, as it still is on a drag or the second press of a double click, and the window stays.
fn ask_window(hwnd: HWND, ask: WindowAsk) {
    let _ = foreign_window::ask_window(id_of(hwnd), ask);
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
    // In a run over real apps that may move the pointer, it is the real one.
    #[cfg(test)]
    if !super::may_move_pointer() {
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

/// A maximized window asked to come off the edge as it was dragged: when, and where it was held.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ComingOff {
    pub hwnd: HWND,
    pub asked: Instant,
    /// How far along the bar it was held, and the top of the bar then.
    pub along: f32,
    pub top: i32,
    /// It came off and was put under the pointer.
    pub placed: bool,
}

/// Whether the second press of a double click on the bar maximizes or restores the window. The
/// first may have moved the pointer as far as a drag, which already had a maximized window come off
/// the edge: maximized again, the double click would have done nothing.
fn zooms_on_second_press(
    off: Option<ComingOff>,
    hwnd: HWND,
    zoomed: bool,
    double: Duration,
) -> bool {
    let came_off = off.is_some_and(|off| off.hwnd == hwnd && off.asked.elapsed() <= double);
    !(came_off && !zoomed)
}

/// What a pointer message on the strips is while what is dragged goes along with the pointer seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Carried {
    /// It tells of nothing being lit, and goes on as ever.
    AsUsual,
    /// The real pointer is hidden away from the one seen: what it is on, the user does not point
    /// at, and it lights nothing.
    Nothing,
    /// The app let go of what was dragged, and of the pointer: it is the user's again, where it is
    /// seen.
    LetGo,
}

fn while_carried(pointer: &Pointer) -> Carried {
    let buttons = (MK_LBUTTON | MK_RBUTTON | MK_MBUTTON).0 as usize;
    if matches!(pointer.message, WM_MOUSELEAVE | WM_CAPTURECHANGED) {
        Carried::AsUsual
    } else if pointer.held & buttons == 0 {
        Carried::LetGo
    } else {
        Carried::Nothing
    }
}

/// A press on the moved piece of an app that takes mouse messages, not passed on yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Kept {
    pub hwnd: HWND,
    pub message: u32,
    pub held: usize,
    /// Where it was on the screen, and where the app has that.
    pub at: POINT,
    pub app: POINT,
}

fn is_press(message: u32) -> bool {
    matches!(
        message,
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_RBUTTONDBLCLK | WM_MBUTTONDOWN
            | WM_MBUTTONDBLCLK
    )
}

fn is_release(message: u32) -> bool {
    matches!(message, WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP)
}

/// What of the pointer goes on to an app that takes mouse messages, as `(message, held, where the
/// app has it)`, and the press kept after.
///
/// The pointer is not where the app has what it is on, and Windows tells the app so:
/// - Such an app takes hold of the pointer as it is pressed, and from then on gets the real one.
///   A button that acts as it is let go, as the one that opens a tab, would never be let go on. So
///   a press goes on only with its release, or as soon as it turns into a drag, then the app's.
/// - It asks to be told when the pointer leaves, and is told at once, unless the pointer is on its
///   own window: what it lit goes out again, as the cross of a tab that only shows under the
///   pointer, many times a second. So the pointer going by is passed on only where the app
///   `catches` it, taking it to be on its window.
pub(super) fn pass_on(
    kept: Option<Kept>,
    catches: bool,
    hwnd: HWND,
    pointer: Pointer,
    app: POINT,
) -> (Vec<(u32, usize, POINT)>, Option<Kept>) {
    let mut passed = Vec::with_capacity(2);
    let message = pointer.message;
    if is_press(message) {
        // Another button with one kept: that one was not a click alone.
        if let Some(kept) = kept {
            passed.push((kept.message, kept.held, kept.app));
        }
        let kept = Kept { hwnd, message, held: pointer.held, at: pointer.at, app };
        return (passed, Some(kept));
    }
    if let Some(kept) = kept {
        let far = (pointer.at.x - kept.at.x).abs() + (pointer.at.y - kept.at.y).abs() > DRAG_PX;
        match message {
            WM_MOUSEMOVE if !far => return (passed, Some(kept)),
            WM_MOUSEMOVE => passed.push((kept.message, kept.held, kept.app)),
            _ if is_release(message) => passed.push((kept.message, kept.held, kept.app)),
            _ => {}
        }
    }
    // The pointer going by with nothing pressed.
    let buttons = (MK_LBUTTON | MK_RBUTTON | MK_MBUTTON).0 as usize;
    if message == WM_MOUSEMOVE && passed.is_empty() && pointer.held & buttons == 0 && !catches {
        return (passed, None);
    }
    passed.push((message, pointer.held, app));
    (passed, None)
}

/// Whether the pointer at `at` is on the window of `hwnd`, or on one inside of it.
fn is_on(hwnd: HWND, at: POINT) -> bool {
    // SAFETY: Plain reads.
    unsafe {
        let there = WindowFromPoint(at);
        there == hwnd || IsChild(hwnd, there).as_bool()
    }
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
    // The menu needs its window in front to close when the user clicks elsewhere.
    bring_forward(hwnd);
    post(hwnd, WM_POPUPSYSTEMMENU, 0, packed(cursor()));
}

/// Brings the window the user pressed on to the front. A test leaves whoever is in front there,
/// but not a run over real apps that was given the pointer.
fn bring_forward(hwnd: HWND) {
    if !super::may_move_pointer() {
        return;
    }
    // SAFETY: The user pressed on this app's bar.
    let _ = unsafe { SetForegroundWindow(hwnd) };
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

    fn at(x: i32, y: i32) -> POINT {
        POINT { x, y }
    }

    fn pointer(message: u32, x: i32, held: usize) -> Pointer {
        Pointer { surface: HWND::default(), message, at: at(x, 20), held }
    }

    /// Plays messages on the moved piece, which is 70 pixels right of where the app has it.
    fn play(messages: &[(u32, i32, usize)]) -> (Vec<(u32, usize, POINT)>, Option<Kept>) {
        play_caught(false, messages)
    }

    fn play_caught(
        catches: bool,
        messages: &[(u32, i32, usize)],
    ) -> (Vec<(u32, usize, POINT)>, Option<Kept>) {
        let app = HWND(std::ptr::without_provenance_mut(0x1234));
        let (mut kept, mut all) = (None, Vec::new());
        for &(message, x, held) in messages {
            let pointer = pointer(message, x, held);
            let (passed, now) = pass_on(kept, catches, app, pointer, at(x - 70, 20));
            all.extend(passed);
            kept = now;
        }
        (all, kept)
    }

    #[test]
    fn a_click_reaches_the_app_with_its_release_where_it_has_what_was_pressed() {
        let left = MK_LBUTTON.0 as usize;
        // As the "+" of a browser that opens a tab: it acts as it is let go, on itself.
        let (passed, kept) = play(&[
            (WM_LBUTTONDOWN, 400, left),
            (WM_MOUSEMOVE, 402, left),
            (WM_LBUTTONUP, 403, 0),
        ]);
        assert_eq!(
            passed,
            vec![(WM_LBUTTONDOWN, left, at(330, 20)), (WM_LBUTTONUP, 0, at(333, 20))],
            "nothing goes on until it is let go, and then both"
        );
        assert!(kept.is_none());
        let double = play(&[(WM_LBUTTONDBLCLK, 400, left), (WM_LBUTTONUP, 400, 0)]).0;
        assert_eq!(double[0].0, WM_LBUTTONDBLCLK);
        let right = MK_RBUTTON.0 as usize;
        let menu = play(&[(WM_RBUTTONDOWN, 400, right), (WM_RBUTTONUP, 400, 0)]).0;
        assert_eq!(menu.iter().map(|m| m.0).collect::<Vec<_>>(), [WM_RBUTTONDOWN, WM_RBUTTONUP]);
    }

    #[test]
    fn a_press_that_moves_on_is_a_drag_of_the_apps_own() {
        let left = MK_LBUTTON.0 as usize;
        let (passed, kept) = play(&[
            (WM_LBUTTONDOWN, 400, left),
            (WM_MOUSEMOVE, 400 + DRAG_PX + 1, left),
            (WM_MOUSEMOVE, 430, left),
        ]);
        let messages: Vec<u32> = passed.iter().map(|m| m.0).collect();
        assert_eq!(messages, [WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEMOVE]);
        assert_eq!(passed[0].2, at(330, 20), "pressed where it was pressed");
        assert!(kept.is_none());
    }

    #[test]
    fn the_pointer_going_by_is_not_passed_on() {
        // The app would light what it is on and be told at once that the pointer left.
        let (passed, kept) = play(&[(WM_MOUSEMOVE, 400, 0), (WM_MOUSEMOVE, 401, 0)]);
        assert!(passed.is_empty(), "{passed:?}");
        assert!(kept.is_none());
        // A drag that goes on with the button still down is the app's, wherever the pointer goes.
        let left = MK_LBUTTON.0 as usize;
        assert_eq!(play(&[(WM_MOUSEMOVE, 400, left)]).0, vec![(WM_MOUSEMOVE, left, at(330, 20))]);
        assert_eq!(play(&[(WM_LBUTTONUP, 400, 0)]).0, vec![(WM_LBUTTONUP, 0, at(330, 20))]);
        // An app that takes the pointer to be on its window is told of it, and lights what is there.
        let (passed, _) = play_caught(true, &[(WM_MOUSEMOVE, 400, 0), (WM_MOUSEMOVE, 401, 0)]);
        assert_eq!(passed, vec![(WM_MOUSEMOVE, 0, at(330, 20)), (WM_MOUSEMOVE, 0, at(331, 20))]);
        // A press there is still kept until it is let go, or dragged.
        let left_down = MK_LBUTTON.0 as usize;
        let pressed = [(WM_LBUTTONDOWN, 400, left_down), (WM_MOUSEMOVE, 401, left_down)];
        let (passed, _) = play_caught(true, &pressed);
        assert!(passed.is_empty(), "{passed:?}");
    }

    #[test]
    fn a_double_click_whose_first_press_had_the_window_come_off_does_not_maximize_it_again() {
        let (hwnd, other) = (HWND(std::ptr::without_provenance_mut(0x10)), HWND::default());
        let double = Duration::from_millis(500);
        let off = |hwnd| ComingOff { hwnd, asked: Instant::now(), along: 0.5, top: 0, placed: false };
        // The first press moved far enough to drag: the window came off the edge.
        assert!(!zooms_on_second_press(Some(off(hwnd)), hwnd, false, double));
        // It was asked to, but is maximized still: the double click restores it.
        assert!(zooms_on_second_press(Some(off(hwnd)), hwnd, true, double));
        // Nothing came off, or another window did.
        assert!(zooms_on_second_press(None, hwnd, false, double));
        assert!(zooms_on_second_press(Some(off(other)), hwnd, false, double));
        // Long ago: a double click of its own.
        let old = ComingOff { asked: Instant::now() - Duration::from_secs(5), ..off(hwnd) };
        assert!(zooms_on_second_press(Some(old), hwnd, false, double));
    }

    #[test]
    fn a_zoom_asks_a_maximized_window_to_come_back_and_any_other_to_fill_its_display() {
        // Asked as the Dock asks: an app made with WinUI 3 drops `SC_RESTORE` while the button is
        // held, as it is on the second press of a double click or on a drag off the edge.
        assert_eq!(zoom_ask(true), WindowAsk::Restore);
        assert_eq!(zoom_ask(false), WindowAsk::Maximize);
    }

    #[test]
    fn while_a_tab_goes_along_the_hidden_pointer_lights_nothing_until_it_is_let_go() {
        let left = MK_LBUTTON.0 as usize;
        // The app has the pointer while the button is held; what comes here is from where it hides.
        assert_eq!(while_carried(&pointer(WM_MOUSEMOVE, 40, left)), Carried::Nothing);
        assert_eq!(while_carried(&pointer(WM_LBUTTONDOWN, 40, left)), Carried::Nothing);
        // Let go, the app no longer has it: as it shows up on the marbles, it is given back.
        assert_eq!(while_carried(&pointer(WM_MOUSEMOVE, 40, 0)), Carried::LetGo);
        assert_eq!(while_carried(&pointer(WM_LBUTTONUP, 40, 0)), Carried::LetGo);
        // That it left lights nothing, and what was lit before goes out as ever.
        assert_eq!(while_carried(&pointer(WM_MOUSELEAVE, 0, 0)), Carried::AsUsual);
        assert_eq!(while_carried(&pointer(WM_CAPTURECHANGED, 0, 0)), Carried::AsUsual);
    }

    #[test]
    fn a_place_left_of_the_main_display_survives_the_message() {
        let there = packed(POINT { x: -1850, y: 120 });
        assert_eq!(there as u16 as i16, -1850);
        assert_eq!((there >> 16) as u16 as i16, 120);
    }
}
