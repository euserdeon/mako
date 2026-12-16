//! The traffic lights over one window, and all that goes with them.

use std::time::Instant;

use mako_chrome::{
    ChromeAnimation, TrafficLightRasterCache, TrafficLightsLayout, WindowCapabilities,
    WindowChromeState,
};
use shell_core::{MonitorMetrics, ScreenRect};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::{
    BeginDeferWindowPos, DeferWindowPos, EndDeferWindowPos, GA_ROOTOWNER, GW_HWNDFIRST,
    GW_HWNDNEXT, GW_HWNDPREV, GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetForegroundWindow, GetWindow,
    GetWindowLongW, HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, IsWindowArranged, IsWindowVisible,
    IsZoomed, SET_WINDOW_POS_FLAGS, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowPos, WS_EX_TOPMOST, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
};

use super::items::Item;
use super::paint::{self, ROOM, Side};
use super::probe::Probe;
use super::surface::{Kind, Mirror, Surface};
use crate::dpi::monitor_metrics_at;
use crate::window_query::{class_name, frame_rect, is_cloaked, window_rect};

/// How an app is told of a press on the piece that moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reach {
    /// It takes mouse messages for a place the pointer is not at.
    Messages,
    /// It only listens to the real pointer: pressed through UI Automation.
    Automation,
}

impl Reach {
    fn of(class: &str) -> Self {
        let takes = ["Chrome_WidgetWin", "Mozilla"];
        if takes.iter().any(|known| class.starts_with(known)) {
            Self::Messages
        } else {
            Self::Automation
        }
    }
}

/// Which of the strip's windows the pointer is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    Lights,
    /// The piece of the app's bar that moved.
    Moved,
    /// The bar itself, or where its own buttons were.
    Bar,
}

pub(super) struct Strip {
    pub target: HWND,
    pub pid: u32,
    pub reach: Reach,
    pub scale: f32,
    /// The room the lights take, in pixels.
    pub shift: i32,
    pub frame: ScreenRect,
    pub shown: Option<Probe>,
    /// The last reading, shown once another agrees: an app half way through drawing itself
    /// after a resize gives one that does not last.
    pub pending: Option<Probe>,
    pub tries: u8,
    pub reading: bool,
    pub items: Option<Vec<Item>>,
    pub listing: bool,
    /// Out of the way while a gesture is the app's own.
    pub aside: bool,
    pub hidden: bool,
    on_top: Option<bool>,
    pub chrome: WindowChromeState,
    pub anim: ChromeAnimation,
    pub layout: TrafficLightsLayout,
    dark: bool,
    squared: bool,
    ground: Surface,
    moved: Surface,
    patch: Surface,
    lights: Surface,
    mirror: Option<Mirror>,
}

fn metrics(frame: ScreenRect) -> MonitorMetrics {
    monitor_metrics_at(frame)
}

impl Strip {
    pub fn new(target: HWND, pid: u32) -> Option<Self> {
        let frame = frame_rect(target)?;
        let scale = metrics(frame).dpi_scale;
        // SAFETY: Plain read.
        let style = unsafe { GetWindowLongW(target, GWL_STYLE) } as u32;
        let chrome = WindowChromeState::new(WindowCapabilities {
            closable: true,
            minimizable: style & WS_MINIMIZEBOX.0 != 0,
            maximizable: style & WS_MAXIMIZEBOX.0 != 0,
            resizable: true,
        });
        let moved = Surface::new(Kind::Mirror)?;
        let mut strip = Self {
            target,
            pid,
            reach: Reach::of(&class_name(target)),
            scale,
            shift: (ROOM * scale).round() as i32,
            frame,
            shown: None,
            pending: None,
            tries: 0,
            reading: false,
            items: None,
            listing: false,
            aside: false,
            hidden: true,
            on_top: None,
            chrome,
            anim: ChromeAnimation::from_state(&chrome),
            layout: paint::lights_layout(16, scale),
            dark: true,
            squared: false,
            ground: Surface::new(Kind::Painted)?,
            patch: Surface::new(Kind::Painted)?,
            lights: Surface::new(Kind::Painted)?,
            mirror: None,
            moved,
        };
        strip.chrome.focused = strip.in_front();
        strip.anim = ChromeAnimation::from_state(&strip.chrome);
        Some(strip)
    }

    /// Whether the app is the one in use: its window or one it opened.
    pub fn in_front(&self) -> bool {
        // SAFETY: Plain reads.
        unsafe {
            let front = GetForegroundWindow();
            front == self.target || GetAncestor(front, GA_ROOTOWNER) == self.target
        }
    }

    pub fn part(&self, surface: HWND) -> Option<Part> {
        if surface == self.lights.hwnd() {
            Some(Part::Lights)
        } else if surface == self.moved.hwnd() {
            Some(Part::Moved)
        } else if surface == self.ground.hwnd() || surface == self.patch.hwnd() {
            Some(Part::Bar)
        } else {
            None
        }
    }

    pub fn surface(&self, part: Part) -> &Surface {
        match part {
            Part::Lights => &self.lights,
            Part::Moved => &self.moved,
            Part::Bar => &self.ground,
        }
    }

    pub fn is_dark(&self) -> bool {
        self.dark
    }

    /// How tall the bar is, and how much of it moved.
    pub fn bar(&self) -> Option<(i32, i32)> {
        let reading = &self.shown.as_ref()?.reading;
        Some((reading.height, reading.cut()))
    }

    /// The moved piece as the app has it, on the screen.
    pub fn piece(&self) -> Option<ScreenRect> {
        let (height, cut) = self.bar()?;
        (cut > 0).then(|| ScreenRect::new(self.frame.x, self.frame.y, cut, height))
    }

    /// Shows a new reading.
    pub fn adopt(&mut self, probe: Probe) {
        let old = self.shown.replace(probe);
        self.pending = None;
        self.items = None;
        self.tries = 0;
        let first = old.is_none();
        self.repaint();
        self.place();
        self.reflect(first);
    }

    /// Takes the colours and places of a reading with the same shape.
    pub fn refresh(&mut self, probe: Probe) {
        self.pending = None;
        self.tries = 0;
        let same = self.shown.as_ref().is_some_and(|shown| {
            shown.reading.left_ink == probe.reading.left_ink
                && shown.reading.right_ink == probe.reading.right_ink
                && shown.grips == probe.grips
                && shown.reading.plain() == probe.reading.plain()
        });
        if !same {
            self.items = None;
            self.shown = Some(probe);
            self.repaint();
        }
    }

    pub fn repaint(&mut self) {
        let Some(shown) = &self.shown else {
            return;
        };
        let reading = &shown.reading;
        let (height, cut) = (reading.height, reading.cut());
        // SAFETY: Plain reads.
        self.squared =
            unsafe { IsZoomed(self.target).as_bool() || IsWindowArranged(self.target).as_bool() };
        let solid = (cut + self.shift).min(reading.width);
        let wide = reading.buttons.max(solid).min(reading.width);
        let ground = paint::ground(
            &reading.left_ink,
            wide,
            solid,
            &shown.grips,
            !self.squared,
            self.scale,
        );
        self.ground.paint(&ground, wide, height);
        let patch = (reading.width - wide).max(1);
        let corner = (!self.squared).then_some(Side::Right);
        self.patch.paint(
            &paint::band(&reading.right_ink, patch, corner, self.scale),
            patch,
            height,
        );
        self.dark = paint::is_dark(&reading.left_ink);
        self.layout = paint::lights_layout(reading.middle, self.scale);
        self.paint_lights(&mut TrafficLightRasterCache::new());
    }

    pub fn paint_lights(&self, cache: &mut TrafficLightRasterCache) {
        let Some((height, _)) = self.bar() else {
            return;
        };
        let size = (self.shift, height);
        let pixels = paint::lights(
            size,
            &self.layout,
            &self.chrome,
            &self.anim.snapshot(),
            self.dark,
            cache,
        );
        self.lights.paint(&pixels, size.0, size.1);
    }

    /// Draws the piece of the app's bar where it moved to.
    pub fn reflect(&mut self, anew: bool) {
        let Some(shown) = &self.shown else {
            return;
        };
        let (cut, height) = (shown.reading.cut(), shown.reading.height);
        if cut <= 0 {
            self.mirror = None;
            return;
        }
        let corner = if shown.standard {
            window_rect(self.target).map(|rect| (rect.x, rect.y))
        } else {
            let mut client = POINT::default();
            // SAFETY: Plain read.
            unsafe { ClientToScreen(self.target, &mut client) }
                .as_bool()
                .then_some((client.x, client.y))
        };
        let Some((x, y)) = corner else {
            return;
        };
        // The first pixels are the edge of the window.
        let edge = (2.0 * self.scale).round() as i32;
        let from = ScreenRect::new(
            self.frame.x - x + edge,
            self.frame.y - y,
            cut - edge,
            height,
        );
        let to = ScreenRect::new(self.shift + edge, 0, cut - edge, height);
        let whole = shown.standard;
        match &mut self.mirror {
            Some(mirror) if anew => mirror.renew(from, to, whole),
            Some(mirror) => mirror.show(from, to, whole),
            None => {
                self.mirror = Mirror::new(self.moved.hwnd(), self.target);
                if let Some(mirror) = &mut self.mirror {
                    mirror.show(from, to, whole);
                }
            }
        }
    }

    fn fills_the_screen(&self) -> bool {
        let screen = metrics(self.frame).screen_rect;
        let frame = self.frame;
        frame.x <= screen.x
            && frame.y <= screen.y
            && frame.right() >= screen.right()
            && frame.bottom() >= screen.bottom()
    }

    /// Puts everything where the window is, or hides it with the window. `true` when it came
    /// back into view.
    pub fn place(&mut self) -> bool {
        if let Some(frame) = frame_rect(self.target) {
            self.frame = frame;
        }
        // SAFETY: Plain reads.
        let seen =
            unsafe { IsWindowVisible(self.target).as_bool() && !IsIconic(self.target).as_bool() };
        let show = seen
            && !self.aside
            && self.shown.is_some()
            && !is_cloaked(self.target)
            && !self.fills_the_screen();
        let came_back = self.hidden && show;
        self.hidden = !show;
        let Some((height, cut)) = self.bar() else {
            return false;
        };
        let reading = &self.shown.as_ref().expect("has a bar").reading;
        let solid = (cut + self.shift).min(self.frame.width);
        let patch = (reading.width - reading.buttons.max(solid)).max(1);
        let (x, y) = (self.frame.x, self.frame.y);
        let common =
            SWP_NOZORDER | SWP_NOACTIVATE | if show { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
        // SAFETY: Our own windows, moved in one step.
        unsafe {
            let Ok(mut batch) = BeginDeferWindowPos(4) else {
                return came_back;
            };
            let places = [
                (self.ground.hwnd(), x, SWP_NOSIZE, 0),
                (self.moved.hwnd(), x, SET_WINDOW_POS_FLAGS(0), solid),
                (self.patch.hwnd(), self.frame.right() - patch, SWP_NOSIZE, 0),
                (self.lights.hwnd(), x, SWP_NOSIZE, 0),
            ];
            for (window, left, flags, width) in places {
                match DeferWindowPos(batch, window, None, left, y, width, height, common | flags) {
                    Ok(next) => batch = next,
                    Err(_) => return came_back,
                }
            }
            let _ = EndDeferWindowPos(batch);
        }
        came_back
    }

    /// Moves the window and the strip as one, so neither trails the other.
    pub fn move_by(&mut self, dx: i32, dy: i32) {
        let Some(outer) = window_rect(self.target) else {
            return;
        };
        let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        // SAFETY: The app's window goes where the user drags it; the rest are ours.
        unsafe {
            let Ok(mut batch) = BeginDeferWindowPos(5) else {
                return;
            };
            let ours = [&self.ground, &self.moved, &self.patch, &self.lights]
                .into_iter()
                .filter_map(|surface| Some((surface.hwnd(), window_rect(surface.hwnd())?)));
            for (window, rect) in std::iter::once((self.target, outer)).chain(ours) {
                match DeferWindowPos(batch, window, None, rect.x + dx, rect.y + dy, 0, 0, flags) {
                    Ok(next) => batch = next,
                    Err(_) => return,
                }
            }
            let _ = EndDeferWindowPos(batch);
        }
        self.frame = ScreenRect::new(
            self.frame.x + dx,
            self.frame.y + dy,
            self.frame.width,
            self.frame.height,
        );
    }

    /// From the front to the back.
    fn layers(&self) -> [HWND; 4] {
        [&self.lights, &self.patch, &self.moved, &self.ground].map(Surface::hwnd)
    }

    /// Whether the strip is right over the window, with nothing of others in between.
    fn is_over(&self, top: bool) -> bool {
        let layers = self.layers();
        let mut next = 0;
        // SAFETY: Reads of the z-order, bounded by it.
        unsafe {
            let mut at = GetWindow(self.target, GW_HWNDFIRST);
            while let Ok(window) = at {
                if next < 4 && window == layers[next] {
                    next += 1;
                } else if layers.contains(&window) {
                    return false;
                } else if window == self.target {
                    return next == 4;
                } else if next > 0 && !top && IsWindowVisible(window).as_bool() {
                    return false;
                }
                at = GetWindow(window, GW_HWNDNEXT);
            }
        }
        false
    }

    /// Keeps the strip over its window. While the app is in use it is above every window, as
    /// a press on the app brings the app to the front and nothing tells; behind others it is
    /// right above its own.
    pub fn stack(&mut self, force: bool) {
        if self.hidden {
            return;
        }
        // SAFETY: Plain read.
        let pinned =
            unsafe { GetWindowLongW(self.target, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST.0 != 0;
        let top = pinned || self.in_front();
        if !force && self.on_top == Some(top) && self.is_over(top) {
            return;
        }
        self.on_top = Some(top);
        for _ in 0..3 {
            if top {
                self.raise();
            } else {
                self.settle_behind();
            }
            if self.is_over(top) {
                return;
            }
        }
    }

    fn restack(window: HWND, after: HWND) {
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        // SAFETY: Only the order of our own windows changes.
        let _ = unsafe { SetWindowPos(window, Some(after), 0, 0, 0, 0, flags) };
    }

    fn raise(&self) {
        let [lights, patch, moved, ground] = self.layers();
        // Windows may put the first window it is asked to raise at the bottom of those always
        // on top, and the next ones at the top. So one goes first that is placed again below.
        for window in [ground, lights] {
            Self::restack(window, HWND_NOTOPMOST);
            Self::restack(window, HWND_TOPMOST);
        }
        let mut above = lights;
        for window in [patch, moved, ground] {
            Self::restack(window, above);
            above = window;
        }
    }

    fn settle_behind(&self) {
        let layers = self.layers();
        for window in layers {
            // SAFETY: Plain read.
            let ex = unsafe { GetWindowLongW(window, GWL_EXSTYLE) } as u32;
            if ex & WS_EX_TOPMOST.0 != 0 {
                Self::restack(window, HWND_NOTOPMOST);
            }
        }
        // SAFETY: Reads of the z-order.
        let mut above = unsafe { GetWindow(self.target, GW_HWNDPREV) };
        while let Ok(window) = above {
            if !layers.contains(&window) {
                let mut after = window;
                for layer in layers {
                    Self::restack(layer, after);
                    after = layer;
                }
                return;
            }
            // SAFETY: As above.
            above = unsafe { GetWindow(window, GW_HWNDPREV) };
        }
    }

    /// Puts the strip under a menu the app opened.
    pub fn go_under(&self, popup: HWND) {
        let mut above = popup;
        for layer in self.layers() {
            Self::restack(layer, above);
            above = layer;
        }
    }

    /// Follows the window to a display of another scale. `true` when it has to be read again.
    pub fn rescale(&mut self) -> bool {
        let scale = metrics(self.frame).dpi_scale;
        if (scale - self.scale).abs() < 0.01 {
            return false;
        }
        self.scale = scale;
        self.shift = (ROOM * scale).round() as i32;
        self.shown = None;
        self.mirror = None;
        self.hide();
        true
    }

    pub fn hide(&mut self) {
        self.hidden = true;
        for surface in [&self.ground, &self.moved, &self.patch, &self.lights] {
            surface.hide();
        }
    }

    /// Square corners came or went.
    pub fn corners_changed(&self) -> bool {
        // SAFETY: Plain reads.
        let squared =
            unsafe { IsZoomed(self.target).as_bool() || IsWindowArranged(self.target).as_bool() };
        self.shown.is_some() && squared != self.squared
    }

    /// The state of the lights changed: they get there in motion.
    pub fn retarget(&mut self) {
        self.anim.sync_targets(&self.chrome);
    }
}

/// When the last forwarded press was, and where the menus it opened were put.
#[derive(Default)]
pub(super) struct Opened {
    pub at: Option<Instant>,
    pub strip: Option<HWND>,
    pub placed: Vec<(HWND, i32)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_apps_known_to_take_messages_get_them() {
        assert_eq!(Reach::of("Chrome_WidgetWin_1"), Reach::Messages);
        assert_eq!(Reach::of("MozillaWindowClass"), Reach::Messages);
        for other in ["CabinetWClass", "ApplicationFrameWindow", "Notepad"] {
            assert_eq!(Reach::of(other), Reach::Automation, "{other}");
        }
    }
}
