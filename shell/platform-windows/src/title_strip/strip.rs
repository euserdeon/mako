//! The traffic lights over one window, and all that goes with them.

use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mako_chrome::{
    ChromeAnimation, TrafficLightRasterCache, TrafficLightsLayout, WindowCapabilities,
    WindowChromeState,
};
use shell_core::{MonitorMetrics, ScreenRect};
use windows::Win32::Foundation::{HWND, LPARAM, POINT};
use windows::Win32::Graphics::Dwm::{DWMWA_VISIBLE_FRAME_BORDER_THICKNESS, DwmFlush, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::{
    ShowCursor,
    BeginDeferWindowPos, DeferWindowPos, EndDeferWindowPos, EnumChildWindows, GA_PARENT,
    GA_ROOTOWNER, GUI_INMOVESIZE,
    GUITHREADINFO, GW_HWNDFIRST, GW_HWNDNEXT, GW_HWNDPREV, GWL_EXSTYLE, GWL_STYLE, GetAncestor,
    GetForegroundWindow, GetGUIThreadInfo, GetWindow, GetWindowLongW, GetWindowThreadProcessId,
    HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, IsWindowArranged, IsWindowVisible, IsZoomed,
    SET_WINDOW_POS_FLAGS, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOCOPYBITS, SWP_NOMOVE,
    SWP_NOOWNERZORDER, SWP_NOREDRAW, SWP_NOSENDCHANGING, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SetWindowPos, WS_EX_TOPMOST, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
};

use windows::core::BOOL;

use super::along::Along;
use super::bare;
use super::items::Item;
use super::dress::{self, Dress};
use super::paint::{self, Outline, ROOM};
use super::probe::{Answers, Probe, answers};
use super::read::{Reading, Room, lets_through};
use super::under::{self, Under};
use super::home::Home;
use super::surface::{Backdrop, Kind, Mirror, Sink, Surface};
use crate::app_kit::input::system_prefers_reduced_motion;
use crate::comp_backdrop::{Frost, FrostSteps, Frosts};
use crate::dpi::monitor_metrics_at;
use crate::window_query::{alive, class_name, frame_rect, is_cloaked, window_rect};

/// How long a new window may take to draw its bar, and one in use to change it.
pub(super) const NEW_WINDOW: Duration = Duration::from_secs(8);
pub(super) const A_CHANGE: Duration = Duration::from_millis(2500);

/// How long after something happened in a bar it counts as at rest.
const AT_REST: Duration = Duration::from_millis(900);

/// How long after its size last changed a window may still show what it drew for the one before.
pub(super) const CATCHES_UP: Duration = Duration::from_millis(260);

/// How much of the free bar before its buttons is covered while an edge of a window is dragged, in
/// points: how far a slow app may be behind.
const DRAGGED_OVER: f32 = 160.0;

/// How much wider a window may get between two looks at it while an edge is dragged, in points.
const GROWS: f32 = 1200.0;

/// How many live pieces are in the window of the moved one; the others are over the buttons.
const IN_MOVED: usize = 3;

/// How the blurred band comes over the bar of an app with something in place of it: as the bar itself
/// from end to end, under which the pieces of ours go, and then clear.
const BAND_COMES: FrostSteps = FrostSteps {
    plain: Duration::from_millis(130),
    held: Duration::from_millis(210),
    clear: Duration::from_millis(430),
};

/// When it is one plain colour, a few frames to either side.
const BAND_COVERS: Duration = Duration::from_millis(170);

/// How long it takes to go.
const BAND_GOES: Duration = Duration::from_millis(220);

/// How much of the colour of the bar there is in it.
const BAND_TINT: f32 = 0.45;

/// Whether that band is over the bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Band {
    No,
    /// On its way, with the pieces of ours still under it.
    Comes,
    Yes,
    /// They are there again, and it fades off them.
    Goes,
    /// Windows does not draw it here.
    Never,
}

impl Band {
    /// What it does next, if anything, with the bar `gone` from end to end or not.
    fn next(self, gone: bool) -> Option<Self> {
        match (self, gone) {
            (Self::No | Self::Goes, true) => Some(Self::Comes),
            (Self::Comes | Self::Yes, false) => Some(Self::Goes),
            _ => None,
        }
    }

    /// Once it had the time for what it did.
    fn done(self) -> Self {
        match self {
            Self::Comes => Self::Yes,
            Self::Goes => Self::No,
            other => other,
        }
    }

    /// At which ends the pieces of ours are to go, where the bar is `gone`: with a band to cover all of
    /// it not before that is there.
    fn clears(self, gone: [bool; 2]) -> [bool; 2] {
        if gone == [true; 2] && !matches!(self, Self::Yes | Self::Never) { [false; 2] } else { gone }
    }

    fn is_seen(self) -> bool {
        !matches!(self, Self::No | Self::Never)
    }
}

/// How an app is told of a press on the piece that moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reach {
    /// It takes mouse messages for a place the pointer is not at.
    Messages,
    /// It only listens to the real pointer: pressed through UI Automation.
    Automation,
}

impl Reach {
    pub fn of(class: &str) -> Self {
        let takes = ["Chrome_WidgetWin", "Mozilla"];
        if takes.iter().any(|known| class.starts_with(known)) {
            Self::Messages
        } else {
            Self::Automation
        }
    }
}

/// A piece of the app's window, and where in the strip it is shown. `whole` counts it from the
/// corner of the window with its frame, rather than from its contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Reflected {
    from: ScreenRect,
    to: ScreenRect,
    whole: bool,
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

/// The places along the bar, in pixels from its left end.
#[derive(Debug, Clone, Copy)]
struct Shape {
    height: i32,
    width: i32,
    cut: i32,
    /// Where the lights and what moved after them end.
    solid: i32,
    /// How wide the patch over the window's own buttons is, at the right end.
    own: i32,
}

/// How far a strip is out of the way of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Aside {
    No,
    /// The app moves a tab: its tabs are seen where it has them, between the lights and what
    /// covers its own buttons.
    Tabs,
    /// A menu of the app's bar is open: all of the bar is seen where the app has it, but for its
    /// own buttons.
    Menu,
    All,
}

pub(super) struct Strip {
    pub target: HWND,
    /// The window the pointer is passed on to: the app's, or the web view in it that draws its bar.
    pub input: HWND,
    pub pid: u32,
    pub reach: Reach,
    pub scale: f32,
    /// The room the lights take, in pixels.
    pub shift: i32,
    pub frame: ScreenRect,
    pub shown: Option<Probe>,
    /// What is shown is how the last window like this one was: this one was not looked at yet.
    pub guessed: bool,
    /// The app may not have drawn its window yet: it was just opened, or came back. One that was
    /// there before Mako has.
    pub draws_late: bool,
    /// What the bar looked like the last time with the window behind others, and in front.
    pub looks: [Option<Reading>; 2],
    /// Where something of the app's that lies over the bar starts: the strip ends there.
    pub over: Option<i32>,
    /// How many looks in a row found the same over it.
    pub covered_looks: u32,
    /// How many looks in a row found no room for the marbles in the bar.
    pub no_room: u8,
    /// Whether the app's text cursor is in the bar, and when it was last asked for, with the
    /// window inside the app that has it.
    pub typing_in_bar: bool,
    pub caret: Option<(HWND, Instant)>,
    /// The last reading, shown once another agrees: an app half way through drawing itself
    /// after a resize gives one that does not last.
    pub pending: Option<Probe>,
    pub tries: u8,
    /// When the app was last clicked, and how many clicks came one soon after the other with its bar
    /// staying as it is.
    pub clicked: Option<Instant>,
    pub clicks: u8,
    /// When its bar was last looked at.
    pub looked_at: Instant,
    pub reading: bool,
    /// When something last happened that may change the bar, and until when it is looked at for
    /// that: apps draw in their own time, and nothing tells when they have.
    pub stirred: Instant,
    /// When one of its lights was pressed, until what it does is done.
    pub pressed_at: Option<Instant>,
    pub watched_until: Instant,
    pub items: Option<Vec<Item>>,
    pub listing: bool,
    /// Out of the way while a gesture is the app's own.
    pub aside: Aside,
    /// Out of the way for a menu of the app's, until it closes; it may be about to open until then.
    pub menu: Option<Instant>,
    /// Takes the pointer to where the app has what it is on, while that menu is open.
    pub along: Option<Along>,
    /// How many tabs there were when last counted.
    pub tabs: usize,
    pub hidden: bool,
    /// Windows let it go nowhere but over the windows in front of its own: it is not to be seen.
    stuck: bool,
    /// What the mirror shows, and where.
    mirrored: Vec<Option<Reflected>>,
    /// How wide the patch over the window's own buttons was painted.
    patched: i32,
    on_top: Option<bool>,
    pub chrome: WindowChromeState,
    pub anim: ChromeAnimation,
    pub layout: TrafficLightsLayout,
    dark: bool,
    squared: bool,
    outline: Outline,
    /// The width of the window all this was painted for.
    painted: i32,
    /// The least width it had while its size kept changing, when that last did, and by how much.
    narrowest: (i32, Option<Instant>, i32),
    /// When it last was elsewhere than before, and how often while it kept moving.
    went: (Option<Instant>, u32),
    /// The app said once where its buttons are.
    pub has_told: bool,
    /// How far down it said that they go.
    pub answers: Answers,
    /// Its windows belong to the app's: Windows keeps them over it.
    pub owned: bool,
    ground: Surface,
    moved: Surface,
    patch: Surface,
    /// The same, live: over the patch, which is seen where the bar has no one colour to show.
    cover: Surface,
    /// What covers the buttons from inside of the window, while that is dragged.
    under: Option<Under>,
    /// The window came off the edge as it was dragged: its buttons are covered from outside until
    /// it comes to rest. An app whose size just changed may still be putting its own windows over
    /// anything inside of it.
    pub came_off: bool,
    /// What stands in for the window while it is dragged: the strip stays over it as it would
    /// over the window, and leaves the window as it is, unseen, until it is there again.
    pub stood_in: Option<HWND>,
    /// The app put its own windows over what covered its buttons from inside of it: they are
    /// covered from outside from then on.
    overrun: bool,
    /// What Windows draws behind the app's bar, and behind ours.
    backdrop: Option<Backdrop>,
    /// Over all of the bar and under the lights, while the app has something in place of it.
    veil: Surface,
    frost: Option<Frost>,
    /// The size and the corners it was last given.
    frosted: (i32, i32, i32),
    band: Band,
    lights: Surface,
    /// Inside of the app's window, it has the pointer over the bar of an app that is told where it
    /// is: see [`Kind::Catcher`]. What is over it lets the pointer through.
    catcher: Option<Surface>,
    /// Where it was put, and whether it shows.
    caught: Option<(ScreenRect, bool)>,
    /// The app moves something of its bar with the real pointer, which went where the app has it.
    pub carries: bool,
    /// Those in the moved piece, then those in the cover.
    mirrors: Vec<Option<Mirror>>,
}

/// Whether the windows of a kind take a pointer that is on a window inside of them to be still on
/// them: those built on Chrome do not tell their page it left, for the windows of plugins and of
/// their own pages. Others, such as Firefox, take it for gone at once.
fn keeps_pointer_inside(class: &str) -> bool {
    class.starts_with("Chrome_WidgetWin")
}

/// The window built on Chrome that draws the bar of `target` at `at`: the window itself, or, in an
/// app made of a page in a web view, the deepest one inside of it that holds that place.
fn drawing_chrome(target: HWND, at: POINT) -> Option<HWND> {
    if keeps_pointer_inside(&class_name(target)) {
        return Some(target);
    }
    unsafe extern "system" fn add(child: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the vector below, alive for the whole enumeration.
        unsafe { (*(found.0 as *mut Vec<HWND>)).push(child) };
        true.into()
    }
    let mut inside: Vec<HWND> = Vec::new();
    // SAFETY: See `add`.
    let _ = unsafe { EnumChildWindows(Some(target), Some(add), LPARAM(&raw mut inside as isize)) };
    let candidates: Vec<(HWND, u32, ScreenRect)> = inside
        .into_iter()
        // SAFETY: Plain read.
        .filter(|child| unsafe { IsWindowVisible(*child) }.as_bool())
        .filter(|child| keeps_pointer_inside(&class_name(*child)))
        .filter_map(|child| Some((child, depth_in(target, child)?, window_rect(child)?)))
        .collect();
    deepest_at(&candidates, at)
}

/// How many windows down `child` is in `target`.
fn depth_in(target: HWND, child: HWND) -> Option<u32> {
    let mut at = child;
    for depth in 1..32 {
        // SAFETY: Plain read.
        let parent = unsafe { GetAncestor(at, GA_PARENT) };
        if parent == target {
            return Some(depth);
        }
        if parent.is_invalid() {
            return None;
        }
        at = parent;
    }
    None
}

/// Of windows with how deep each is and where, the deepest that holds `at`.
fn deepest_at<T: Copy>(candidates: &[(T, u32, ScreenRect)], at: POINT) -> Option<T> {
    candidates
        .iter()
        .filter(|(_, _, rect)| rect.contains(at.x, at.y))
        .max_by_key(|(_, depth, _)| *depth)
        .map(|(window, ..)| *window)
}

/// The thread the windows of a strip live on, when they belong to the app's.
fn home_of(surfaces: Option<&[Option<Surface>; 6]>) -> Option<Arc<Home>> {
    surfaces?.iter().flatten().find_map(Surface::home)
}

pub(super) fn metrics(frame: ScreenRect) -> MonitorMetrics {
    monitor_metrics_at(frame)
}

impl Strip {
    pub fn new(target: HWND, pid: u32, sink: &Sink) -> Option<Self> {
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
        let kinds = [
            Kind::Painted,
            Kind::Mirror,
            Kind::Painted,
            Kind::Mirror,
            Kind::Veil,
            Kind::Painted,
        ];
        // Where the app does not take windows of ours, they go after it on their own.
        let its_own = Home::start(sink.clone()).map(Arc::new).and_then(|home| {
            // One that does not take the first, or does not answer, is not asked for the others.
            let mut takes = true;
            let made = kinds.map(|kind| {
                let one = takes.then(|| Surface::of(target, &home, kind)).flatten();
                takes = one.is_some();
                one
            });
            takes.then_some(made)
        });
        let owned = its_own.is_some();
        // An app told where the pointer is lights what it is on itself, if only it takes the
        // pointer to be on its window: the window that draws the bar, which may be a web view
        // inside of the app's.
        let near_top = POINT { x: frame.x + frame.width / 2, y: frame.y + (8.0 * scale) as i32 };
        let drawing = drawing_chrome(target, near_top);
        let catcher = home_of(its_own.as_ref())
            .zip(drawing)
            .and_then(|(home, drawing)| Surface::inside(drawing, &home));
        let input = drawing.filter(|_| catcher.is_some()).unwrap_or(target);
        let reach = if catcher.is_some() { Reach::Messages } else { Reach::of(&class_name(target)) };
        let [ground, moved, patch, cover, veil, lights] =
            its_own.unwrap_or_else(|| kinds.map(Surface::new));
        if catcher.is_some()
            && let (Some(ground), Some(moved)) = (&ground, &moved)
        {
            ground.let_through();
            moved.let_through();
        }
        let mut strip = Self {
            target,
            input,
            pid,
            reach,
            scale,
            shift: (ROOM * scale).round() as i32,
            frame,
            shown: None,
            guessed: false,
            draws_late: true,
            looks: [None, None],
            over: None,
            covered_looks: 0,
            no_room: 0,
            typing_in_bar: false,
            caret: None,
            pending: None,
            tries: 0,
            clicked: None,
            clicks: 0,
            looked_at: Instant::now(),
            reading: false,
            stirred: Instant::now(),
            pressed_at: None,
            watched_until: Instant::now(),
            items: None,
            listing: false,
            aside: Aside::No,
            menu: None,
            along: None,
            tabs: 0,
            hidden: true,
            stuck: false,
            patched: 1,
            mirrored: Vec::new(),
            on_top: None,
            chrome,
            anim: ChromeAnimation::from_state(&chrome),
            layout: paint::lights_layout(16, scale),
            dark: true,
            squared: false,
            outline: Outline::new(0, false, 1.0),
            painted: 0,
            narrowest: (0, None, 0),
            went: (None, 0),
            has_told: false,
            answers: Answers::default(),
            owned,
            ground: ground?,
            patch: patch?,
            cover: cover?,
            under: None,
            came_off: false,
            stood_in: None,
            overrun: false,
            backdrop: None,
            veil: veil?,
            frost: None,
            frosted: (0, 0, 0),
            band: Band::No,
            lights: lights?,
            catcher,
            caught: None,
            carries: false,
            mirrors: Vec::new(),
            moved: moved?,
        };
        strip.chrome.focused = strip.in_front();
        strip.anim = ChromeAnimation::from_state(&strip.chrome);
        Some(strip)
    }

    /// Something happened that may change the bar, from now on and for a while.
    pub fn stir(&mut self, watch: Duration) {
        let now = Instant::now();
        self.stirred = now;
        self.watched_until = self.watched_until.max(now + watch);
    }

    /// How long until the bar is to be looked at again: soon after it was stirred, then ever less
    /// often, and no more once it had time to settle.
    pub fn next_look(&self) -> Option<Duration> {
        let now = Instant::now();
        // All of a bar with tabs is moved whatever happens in it: only its colours can change.
        let tabs = self.shown.as_ref().is_some_and(|shown| shown.reading.tabs);
        if tabs && now < self.watched_until {
            return Some(self.watched_until - now);
        }
        (now < self.watched_until).then(|| look_after(now - self.stirred))
    }

    /// Whether nothing has happened to the bar for a while: an app that is asked what is in it stops
    /// drawing to answer.
    pub fn at_rest(&self) -> bool {
        self.stirred.elapsed() > AT_REST
    }

    /// Whether the bar had time to become what it is going to be.
    pub fn settled(&self) -> bool {
        Instant::now() >= self.watched_until
    }

    /// Whether the app is the one in use: its window or one it opened.
    pub fn in_front(&self) -> bool {
        // SAFETY: Plain reads.
        unsafe {
            let front = GetForegroundWindow();
            front == self.target || GetAncestor(front, GA_ROOTOWNER) == self.target
        }
    }

    /// Which part the pointer is on, at `at` of the screen.
    pub fn part(&self, surface: HWND, at: POINT) -> Option<Part> {
        if self.catcher.as_ref().is_some_and(|catcher| catcher.hwnd() == surface) {
            // Before the moved piece is the bar behind the lights, and after it the bar itself.
            let x = at.x - self.frame.x;
            let solid = self.shape().map_or(0, |shape| shape.solid);
            return Some(if (self.shift..solid).contains(&x) { Part::Moved } else { Part::Bar });
        }
        if surface == self.lights.hwnd() {
            Some(Part::Lights)
        } else if surface == self.moved.hwnd() {
            Some(Part::Moved)
        } else if [&self.ground, &self.patch, &self.cover]
            .iter()
            .any(|bar| surface == bar.hwnd())
        {
            Some(Part::Bar)
        } else {
            None
        }
    }

    /// That of its windows which is `hwnd`.
    pub fn surface_of(&self, hwnd: HWND) -> Option<&Surface> {
        [&self.lights, &self.cover, &self.patch, &self.moved, &self.ground]
            .into_iter()
            .chain(&self.catcher)
            .find(|surface| surface.hwnd() == hwnd)
    }

    pub fn surface(&self, part: Part) -> &Surface {
        match (part, &self.catcher) {
            (Part::Lights, _) => &self.lights,
            (_, Some(catcher)) => catcher,
            (Part::Moved, None) => &self.moved,
            (Part::Bar, None) => &self.ground,
        }
    }

    /// Whether the app is told where the pointer is over its bar, and takes it to be on its window.
    pub fn is_caught(&self, surface: HWND) -> bool {
        self.catcher.as_ref().is_some_and(|catcher| catcher.hwnd() == surface)
    }

    /// Whether the app takes the pointer over its bar to be on its own window.
    pub fn catches(&self) -> bool {
        self.catcher.is_some()
    }

    /// Whether free `WM_MOUSEMOVE` messages to `self.input` must carry `MK_XBUTTON1` so Chromium's
    /// `HWNDMessageHandler` skips `TrackMouseEvent(TME_LEAVE)` while Blink still updates `:hover`
    /// and `WM_SETCURSOR`.
    ///
    /// Needed for embedded child `Chrome_WidgetWin` web views (`input != target`, such as CEF /
    /// Steam on Chromium <= 127, WebView2, Tauri) that lack Chromium 128+'s `IsChild` guard on
    /// `WM_MOUSELEAVE`. Top-level Chromium windows (`input == target`, such as Chrome/Edge/Brave)
    /// are excluded so their Views `TabStrip` keeps receiving `ET_MOUSE_MOVED` hover events.
    pub fn keeps_hover_with_button(&self) -> bool {
        self.catches() && self.input != self.target
    }

    /// Whether the bar currently shows browser tabs that can be dragged with [`Strips::carry`].
    pub fn has_tabs(&self) -> bool {
        self.shown.as_ref().is_some_and(|shown| shown.reading.tabs)
    }

    /// Attaches (or re-attaches) the child catcher when an embedded `Chrome_WidgetWin` web view
    /// appears after `Strip::new` (e.g. a CEF/WebView2 app that creates its top-level frame before
    /// its child renderer window) or is recreated. Returns `true` when a catcher was newly attached.
    pub fn ensure_catcher(&mut self) -> bool {
        if self.catcher.is_some() && self.input != self.target {
            let dead = !alive(self.input)
                || self.catcher.as_ref().is_some_and(|catcher| !alive(catcher.hwnd()));
            if !dead {
                return false;
            }
            self.catcher = None;
            self.caught = None;
            self.input = self.target;
            self.reach = Reach::of(&class_name(self.target));
        }
        if self.catcher.is_some() || !self.owned {
            return false;
        }
        let Some(home) = self.ground.home() else {
            return false;
        };
        let near_top = POINT {
            x: self.frame.x + self.frame.width / 2,
            y: self.frame.y + (8.0 * self.scale) as i32,
        };
        let Some(drawing) = drawing_chrome(self.target, near_top) else {
            return false;
        };
        let Some(catcher) = Surface::inside(drawing, &home) else {
            return false;
        };
        self.ground.let_through();
        self.moved.let_through();
        self.input = drawing;
        self.reach = Reach::Messages;
        self.catcher = Some(catcher);
        self.caught = None;
        true
    }

    pub fn is_dark(&self) -> bool {
        self.dark
    }

    /// How tall the bar is, and how much of it moved.
    pub fn bar(&self) -> Option<(i32, i32)> {
        let shape = self.shape()?;
        Some((shape.height, shape.cut))
    }

    /// The window is dragged, or about to be: its buttons are covered from inside of it, which goes
    /// with it to the pixel. Where an app does not take that, the strip goes after it as always.
    pub fn lift(&mut self) {
        // SAFETY: Plain read.
        let zoomed = unsafe { IsZoomed(self.target) }.as_bool();
        // A tab the app drags may take its window along, whose buttons are to stay covered then.
        let aside = matches!(self.aside, Aside::Menu | Aside::All);
        // What a window built on Chrome draws goes over a window put inside of it, as with a tab
        // dragged out of a browser, which Windows moves: what covers its buttons from outside goes
        // along with it instead.
        let draws_over = self.catcher.is_some();
        let outside = zoomed || self.came_off || self.overrun;
        if self.under.is_some() || self.hidden || outside || aside || draws_over {
            return;
        }
        let (Some(shown), Some(shape)) = (&self.shown, self.shape()) else {
            return;
        };
        // What Windows draws is not inside of the window, and what is gone need not be covered.
        if shown.standard || shown.bare || shown.reading.gone[1] {
            return;
        }
        let reading = &shown.reading;
        let buttons = self.frame.width - (reading.width - reading.buttons);
        let over = reading.free_before_buttons().min((DRAGGED_OVER * self.scale).round() as i32);
        let own = shape.own.max(self.frame.width - (buttons - over).max(shape.solid));
        let width = self.frame.width + (GROWS * self.scale).round() as i32;
        let last = reading.tint.last().copied().unwrap_or_default();
        let tint: Vec<u32> = (0..width as usize)
            .map(|x| reading.tint.get(x).copied().unwrap_or(last))
            .collect();
        let outline = Outline::new(0, false, self.scale);
        let tint = (&tint[..], reading.middle);
        self.under = Under::put(self.target, under::Shape {
            pixels: paint::band(&reading.right_ink, tint, width, outline),
            width,
            height: shape.height,
            corner: POINT { x: self.frame.x, y: self.frame.y },
            from: self.frame.width - own,
        });
    }

    /// Whether its own buttons are gone.
    pub fn is_bare(&self) -> bool {
        self.shown.as_ref().is_some_and(|shown| shown.bare)
    }

    /// Whether the app shows something in place of its bar, at the left end or over its buttons.
    pub fn is_gone(&self) -> bool {
        self.shown.as_ref().is_some_and(|shown| shown.reading.gone.contains(&true))
    }

    /// At which ends nothing of ours stands for the bar.
    fn cleared(&self) -> [bool; 2] {
        self.band.clears(self.shown.as_ref().map_or([false; 2], |shown| shown.reading.gone))
    }

    /// Has the blurred band come over a bar that is gone from end to end, or go again: how long until
    /// [`band_done`](Self::band_done) is due, if it does.
    pub fn band_over(&mut self, frosts: impl FnOnce() -> Option<Rc<Frosts>>) -> Option<Duration> {
        let gone = self.shown.as_ref().is_some_and(|shown| shown.reading.gone == [true; 2]);
        let next = self.band.next(gone)?;
        if next == Band::Comes && self.frost.is_none() {
            self.frost = frosts().and_then(|frosts| Frost::new(&frosts, self.veil.hwnd()).ok());
            self.frosted = (0, 0, 0);
        }
        let Some(frost) = &self.frost else {
            self.band = Band::Never;
            self.clear();
            return None;
        };
        let colour = self.shown.as_ref().map_or(0, |shown| paint::mean(&shown.reading.left_ink));
        let moves = !system_prefers_reduced_motion();
        let (drawn, wait) = if next == Band::Comes {
            (frost.come(colour, BAND_TINT, moves.then_some(BAND_COMES)), BAND_COVERS)
        } else {
            (frost.go(moves.then_some(BAND_GOES)), BAND_GOES + CATCHES_UP / 4)
        };
        if drawn.is_err() {
            self.frost = None;
            self.band = if next == Band::Comes { Band::Never } else { Band::No };
            self.clear();
            return None;
        }
        self.band = next;
        self.place();
        if !moves {
            self.band_done();
            return None;
        }
        Some(wait)
    }

    /// It covers the bar by now, and the pieces under it go; or it is gone itself.
    pub fn band_done(&mut self) {
        let done = self.band.done();
        if done != self.band {
            self.band = done;
            self.clear();
        }
    }

    /// Puts what stands for the bar where it is to be by now, or takes it away.
    fn clear(&mut self) {
        self.repaint();
        self.place();
        self.reflect(false);
    }

    /// Whether something of ours is inside of the window, and would be in a picture of it.
    pub fn is_lifted(&self) -> bool {
        self.under.is_some()
    }

    /// Whether the buttons are covered from inside of the window alone. What lets the wallpaper
    /// through has that over it all the same: no picture of it is right everywhere.
    fn is_covered_inside(&self) -> bool {
        self.backdrop.is_none() && self.under.as_ref().is_some_and(Under::is_up)
    }

    /// Gives up what covers the buttons from inside once the app has put its own windows over it.
    /// `true` when it did: what covers them from outside is to be put back.
    fn give_up_inside(&mut self) -> bool {
        if !self.under.as_ref().is_some_and(Under::is_overrun) {
            return false;
        }
        self.under = None;
        self.overrun = true;
        true
    }

    /// The colour of the bar in its last `own` columns, counted from its left end: that is where an
    /// app that is behind with a new width still has it. What is further than it was is as its last.
    fn tint_of(&self, reading: &Reading, own: i32) -> Vec<u32> {
        let last = reading.tint.last().copied();
        (self.frame.width - own..self.frame.width)
            .filter_map(|x| reading.tint.get(x.max(0) as usize).copied().or(last))
            .collect()
    }

    /// The app had time to draw itself at the size its window has now. `false` when not yet.
    pub fn came_to_rest(&mut self) -> bool {
        if self.is_sized() || is_held(self.target) {
            return false;
        }
        let sized = self.narrowest.1.take().is_some();
        let under = self.under.take();
        self.came_off = false;
        self.went = (None, 0);
        if sized || under.is_some() {
            self.repaint();
            self.place();
            self.reflect(false);
        }
        if under.is_some() {
            // The strip is there again before that goes.
            // SAFETY: Waits for the next frame.
            let _ = unsafe { DwmFlush() };
        }
        true
    }

    /// The window is to be `width` wide.
    fn resized(&mut self, width: i32) {
        if width == self.frame.width {
            return;
        }
        let least = if self.is_sized() { self.narrowest.0 } else { i32::MAX };
        let step = (width - self.frame.width).abs();
        self.narrowest = (least.min(self.frame.width), Some(Instant::now()), step);
    }

    fn is_away_from_rest(&self) -> bool {
        self.went.0.is_some_and(|at| at.elapsed() < CATCHES_UP)
    }

    /// Whether it, or an edge of it, is being dragged: one that is maximized has one new place, not
    /// many. It is followed frame by frame then, as Windows tells of it late.
    pub fn is_dragged(&self) -> bool {
        self.went.1 > 2 && self.is_away_from_rest()
    }

    /// Whether it went on since the strip was last put over it.
    pub fn is_elsewhere(&self) -> bool {
        frame_rect(self.target).is_some_and(|frame| frame != self.frame)
    }

    /// Whether the size of the window is changing, or just did: the app may be behind.
    pub fn is_sized(&self) -> bool {
        self.narrowest.1.is_some_and(|at| at.elapsed() < CATCHES_UP)
    }

    /// How much further to the left than now its buttons may still be seen. Only where the bar has
    /// nothing in it: covering that hides nothing of the app's.
    fn trail(&self, reading: &Reading) -> i32 {
        if !self.is_sized() {
            return 0;
        }
        // One width for all of a drag: what is over the buttons is then only moved, not painted at
        // every step, and that is what keeps it with the window.
        if self.is_dragged() {
            return reading.free_before_buttons().min((DRAGGED_OVER * self.scale).round() as i32);
        }
        // The strip itself may be a frame or two behind as well.
        let behind = (self.frame.width - self.narrowest.0).max(0) + 3 * self.narrowest.2;
        behind.min(reading.free_before_buttons())
    }

    /// What was read of the bar, at the width the window has by now.
    fn shape(&self) -> Option<Shape> {
        let reading = &self.shown.as_ref()?.reading;
        let width = self.frame.width;
        let buttons = (width - (reading.width - reading.buttons)).max(0);
        let cut = match reading.room {
            // What is there is no piece of the bar: it stays where the app has it.
            _ if self.cleared()[0] => 0,
            Room::Free => 0,
            Room::Piece(cut) => cut.min(buttons),
            Room::Whole => buttons,
        };
        let solid = (cut + self.shift).min(width);
        let (covered, solid) = if matches!(self.aside, Aside::Tabs | Aside::Menu) {
            (0, self.shift.min(width))
        } else {
            let over = |over: i32| solid.min(over.max(self.shift));
            (solid, self.over.map_or(solid, over))
        };
        Some(Shape {
            height: reading.height,
            width,
            cut,
            own: (width - (buttons - self.trail(reading)).max(covered)).max(1),
            solid,
        })
    }

    /// The moved piece as the app has it, on the screen.
    pub fn piece(&self) -> Option<ScreenRect> {
        let (height, cut) = self.bar()?;
        (cut > 0).then(|| ScreenRect::new(self.frame.x, self.frame.y, cut, height))
    }

    /// Shows a new reading.
    pub fn adopt(&mut self, mut probe: Probe) {
        self.has_told |= probe.told;
        if let Some(shown) = &self.shown {
            probe.reading.recall(&shown.reading);
        }
        let old = self.shown.replace(probe);
        self.pending = None;
        self.guessed = false;
        self.over = None;
        self.items = None;
        self.tries = 0;
        self.clicks = 0;
        self.ensure_catcher();
        let first = old.is_none();
        self.repaint();
        self.place();
        self.reflect(first);
    }

    /// Takes the colours and places of a reading with the same shape.
    pub fn refresh(&mut self, mut probe: Probe) {
        if let Some(shown) = &self.shown {
            probe.reading.recall(&shown.reading);
        }
        self.pending = None;
        self.guessed = false;
        self.tries = 0;
        let attached = self.ensure_catcher();
        let same = self.shown.as_ref().is_some_and(|shown| {
            shown.reading.left_ink == probe.reading.left_ink
                && shown.reading.is_of_the_tint_of(&probe.reading)
                && shown.reading.right_ink == probe.reading.right_ink
                && shown.grips == probe.grips
                && shown.menu == probe.menu
                && shown.pressed == probe.pressed
                && shown.bare == probe.bare
                && shown.reading.plain() == probe.reading.plain()
                && shown.reading.across == probe.reading.across
                && shown.reading.under_lights == probe.reading.under_lights
                && shown.reading.frosted == probe.reading.frosted
        });
        let gone = self.shown.as_ref().is_some_and(|shown| shown.reading.gone != probe.reading.gone);
        let bare = self.is_bare() != probe.bare;
        if self.over.take().is_some() || bare || attached || gone {
            // What lay over the bar is gone, or the buttons that were covered, or the bar itself.
            self.shown = Some(probe);
            self.items = None;
            self.repaint();
            self.place();
        } else if !same {
            self.items = None;
            self.shown = Some(probe);
            self.repaint();
        } else if let Some(shown) = &mut self.shown {
            shown.reading.live = probe.reading.live;
        }
    }

    /// Has the same behind it as the app's window, in front or behind others as that is.
    pub fn back(&mut self) -> bool {
        let [behind, front] = &self.looks;
        let backdrop = lets_through(behind.as_ref(), front.as_ref())
            .then(|| Backdrop::of(self.target, self.chrome.focused, self.outline.corner > 0))
            .flatten();
        if self.backdrop == backdrop {
            return false;
        }
        self.backdrop = backdrop;
        self.moved.back(backdrop);
        self.cover.back(backdrop);
        true
    }

    pub fn repaint(&mut self) {
        let Some(shown) = &self.shown else {
            return;
        };
        let Some(shape) = self.shape() else {
            return;
        };
        // SAFETY: Plain reads.
        let zoomed = unsafe { IsZoomed(self.target) }.as_bool();
        // SAFETY: As above.
        self.squared = zoomed || unsafe { IsWindowArranged(self.target) }.as_bool();
        let rim = if zoomed { 0 } else { border_of(self.target) };
        self.outline = Outline::new(rim, !self.squared, self.scale);
        self.outline.pressed = shown.pressed;
        self.back();
        let Some(shown) = &self.shown else {
            return;
        };
        let reading = &shown.reading;
        self.painted = shape.width;
        let own_place = matches!(self.aside, Aside::Tabs | Aside::Menu);
        let (wide, grips) = if self.over.is_some() || own_place {
            (shape.solid, &[][..])
        } else {
            ((shape.width - shape.own).max(shape.solid), &shown.grips[..])
        };
        let tint = (&reading.tint[..], self.shift + self.moved_from());
        let mut ground =
            paint::ground(&reading.left_ink, tint, wide, shape.solid, grips, self.outline);
        // The app's own rim is seen through, as it is all down its window.
        let rim = self.own_rim().min(wide).max(0) as usize;
        for row in ground.chunks_mut(wide.max(1) as usize) {
            let rim = rim.min(row.len());
            row[..rim].fill(0);
        }
        self.ground.paint(&ground, wide, shape.height);
        let tint = self.tint_of(reading, shape.own);
        let tint = (&tint[..], reading.middle);
        let patch = paint::band(&reading.right_ink, tint, shape.own, self.outline);
        // It is held by the right end of the window: wider, it starts elsewhere.
        let at = POINT { x: self.frame.right() - shape.own, y: self.frame.y };
        self.patch.paint_at(Some(at), &patch, shape.own, shape.height);
        self.patched = shape.own;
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
        self.wear(pixels);
    }

    /// Tells the animations what the window looks like with this over it.
    fn wear(&self, mut lights: Vec<u32>) {
        let (Some(shown), Some(shape)) = (&self.shown, self.shape()) else {
            return;
        };
        let reading = &shown.reading;
        let band = if self.band == Band::Yes { &reading.frosted[..] } else { &[] };
        let tint = paint::mean(&reading.left_ink);
        let band: Vec<u32> = band.iter().map(|ink| paint::mix(*ink, tint, BAND_TINT)).collect();
        for (n, pixel) in lights.iter_mut().enumerate() {
            let behind = band.get(n % self.shift as usize).copied();
            let ink = behind.or_else(|| reading.under_lights.get(n).copied());
            let ink = ink.unwrap_or(reading.left_ink[n / self.shift as usize]);
            *pixel = paint::over(*pixel, ink);
        }
        let dress = Dress {
            height: shape.height,
            shift: self.shift,
            cut: shape.cut,
            edge: self.moved_from(),
            buttons: if shown.bare || self.cleared()[1] { 0 } else { shape.own },
            outline: self.outline,
            lights,
            ink: reading.right_ink.clone(),
            band,
        };
        dress::wear(self.target.0 as isize, dress);
    }

    /// The first pixels of the bar are the edge of the window: they do not move.
    fn edge(&self) -> i32 {
        (2.0 * self.scale).round() as i32
    }

    /// How wide a rim the app draws along the left of its window, wider than the edge that is
    /// always left of it, as Steam's: it stays the app's own, seen beside the marbles as all down
    /// the window, and what moves starts after it. 0 for most, which draw none.
    fn own_rim(&self) -> i32 {
        let edge = self.shown.as_ref().and_then(|shown| shown.reading.edge);
        edge.filter(|edge| *edge > self.edge()).unwrap_or(0)
    }

    /// Where what moved starts in the bar, past the window's edge.
    fn moved_from(&self) -> i32 {
        self.edge().max(self.own_rim())
    }

    /// Draws the piece of the app's bar where it moved to, and the bar itself behind the lights
    /// and over the window's own buttons: Windows does, with every frame of the app's, so nothing
    /// trails it as it fades.
    ///
    /// `anew` as Windows at times stops drawing one after its window was resized. The old ones go
    /// once the new ones are up, so nothing blinks.
    pub fn reflect(&mut self, anew: bool) {
        let now = self.reflected();
        let over = |all: &[Option<Reflected>]| all.get(IN_MOVED).is_some_and(Option::is_some);
        let covered = over(&now) != over(&self.mirrored);
        self.mirrored.clone_from(&now);
        // What is no more shown goes with the rest of the old ones.
        let mut old = self.mirrors.split_off(now.len().min(self.mirrors.len()));
        self.mirrors.resize_with(now.len(), || None);
        for (n, now) in now.into_iter().enumerate() {
            let Some(Reflected { from, to, whole }) = now else {
                self.mirrors[n] = None;
                continue;
            };
            if anew || self.mirrors[n].is_none() {
                let host = if n < IN_MOVED { &self.moved } else { &self.cover };
                if let Some(fresh) = Mirror::new(host.hwnd(), self.target) {
                    old.push(self.mirrors[n].replace(fresh));
                }
            }
            if let Some(mirror) = &mut self.mirrors[n] {
                mirror.show(from, to, whole);
            }
        }
        if old.iter().any(Option::is_some) {
            // SAFETY: Waits for the next frame.
            let _ = unsafe { DwmFlush() };
        }
        drop(old);
        if covered && !self.hidden {
            self.place();
        }
    }

    /// The same when the app's contents are elsewhere in its window by now, as when it took the
    /// place of the bar Windows drew for it: the window is of the same size, and nothing tells.
    pub fn keep_reflected(&mut self) {
        if self.reflected() != self.mirrored {
            self.reflect(false);
        }
    }

    /// What goes over the window's own buttons, live.
    fn covered(&self) -> Option<(i32, i32)> {
        let reading = &self.shown.as_ref()?.reading;
        let [left, right] = reading.live;
        if self.backdrop.is_some() || self.cleared()[1] {
            return None;
        }
        if reading.even && left.is_some() {
            return left;
        }
        // It is as far from the right end as it was, but for an app that is behind: what is there
        // then may be anything, and what was painted is right.
        right.filter(|_| self.frame.width == reading.width && !self.is_sized())
    }

    /// What is drawn of the window: the piece that moved, the bar behind the lights, without the
    /// round corner and then beside that, and the bar over the buttons.
    fn reflected(&self) -> Vec<Option<Reflected>> {
        self.all_reflected().unwrap_or_default()
    }

    fn all_reflected(&self) -> Option<Vec<Option<Reflected>>> {
        let shown = self.shown.as_ref()?;
        let Shape { cut, height, .. } = self.shape()?;
        let corner = if shown.standard {
            window_rect(self.target).map(|rect| (rect.x, rect.y))
        } else {
            let mut client = POINT::default();
            // SAFETY: Plain read.
            unsafe { ClientToScreen(self.target, &mut client) }
                .as_bool()
                .then_some((client.x, client.y))
        };
        let (x, y) = corner?;
        let (edge, rim) = (self.moved_from(), self.outline.rim);
        // Up to the end of the app's own rim the window is seen as it is.
        let own_rim = self.own_rim().max(rim);
        let (x, y) = (self.frame.x - x, self.frame.y - y);
        // So much of the window from a place in it, as tall as what it goes to.
        let piece = |(left, wide): (i32, i32), top: i32, to: ScreenRect| {
            (wide > 0 && to.width > 0 && to.height > 0).then_some(Reflected {
                from: ScreenRect::new(x + left, y + top, wide, to.height),
                to,
                whole: shown.standard,
            })
        };
        // What lets the wallpaper through has the same behind ours, and nothing to show of it.
        let left = shown.reading.live[0].filter(|_| self.backdrop.is_none());
        let round = self.outline.corner.max(rim).min(height);
        // All of it up to what moved, which starts a little after the lights.
        let end = self.shift + if cut > 0 { edge } else { 0 };
        let bar = |from: i32, top: i32, bottom: i32| {
            piece(left?, top, ScreenRect::new(from - rim, top - rim, end - from, bottom - top))
        };
        // Windows cuts what it shows live at no round corner: it goes around it, in rows.
        let over_buttons = self.covered().map(|source| {
            let rows = self.outline.rows(height).into_iter();
            rows.map(move |(from, to, inset)| {
                piece(source, from, ScreenRect::new(0, from - rim, self.patched - inset, to - from))
            })
        });
        let in_moved = [
            piece(
                (edge, cut - edge),
                rim,
                ScreenRect::new(self.shift + edge - rim, 0, cut - edge, height - rim),
            ),
            bar(own_rim, round, height),
            bar(round.max(own_rim), rim, round),
        ];
        Some(in_moved.into_iter().chain(over_buttons.into_iter().flatten()).collect())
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
        self.give_up_inside();
        if let Some(frame) = frame_rect(self.target) {
            self.resized(frame.width);
            if frame != self.frame {
                let times = if self.is_away_from_rest() { self.went.1 } else { 0 };
                self.went = (Some(Instant::now()), times + 1);
            }
            self.frame = frame;
        }
        // SAFETY: Plain reads.
        let seen =
            unsafe { IsWindowVisible(self.target).as_bool() && !IsIconic(self.target).as_bool() };
        let show = seen
            && self.aside != Aside::All
            && !self.stuck
            && self.shown.is_some()
            && !is_cloaked(self.target)
            && !self.fills_the_screen();
        let came_back = self.hidden && show;
        self.hidden = !show;
        if self.fills_the_screen() || self.shown.is_none() {
            dress::take_off(self.target.0 as isize);
        }
        // Of another width than it was painted for, it would end short of the window or past it.
        // While it is dragged that waits, but for what is over the buttons.
        let outdated = if self.is_dragged() {
            self.shape().is_some_and(|shape| shape.own != self.patched)
        } else {
            self.painted != self.frame.width
        };
        if show && outdated {
            self.repaint();
            self.reflect(false);
        } else if came_back && self.mirrors.is_empty() {
            self.reflect(false);
        }
        let Some(Shape {
            height,
            solid,
            ..
        }) = self.shape()
        else {
            return false;
        };
        let (x, y) = (self.frame.x, self.frame.y);
        let common = SWP_NOZORDER | SWP_NOACTIVATE;
        // Nothing of one that is seen already is to be drawn again for it: that is time the window
        // is ahead.
        let moved_only = SWP_NOREDRAW | SWP_NOCOPYBITS | SWP_NOSENDCHANGING;
        if !show {
            self.under = None;
            self.mirrors.clear();
            self.mirrored.clear();
        }
        let inside = self.is_covered_inside();
        // With no buttons there is nothing to cover.
        let covers = !self.is_bare() && !inside;
        let live = self.covered().is_some() || self.backdrop.is_some();
        let gone = self.shown.as_ref().is_some_and(|shown| shown.reading.gone[0]);
        let pieces = pieces(self.aside != Aside::Menu, covers, live, gone, self.cleared(), self.band);
        let across = (self.frame.width - 2 * self.outline.rim).max(1);
        let filled = (across, height - self.outline.rim, (self.outline.corner - self.outline.rim).max(0));
        if let Some(frost) = self.frost.as_ref().filter(|_| self.frosted != filled)
            && frost.fill(filled.0, filled.1, filled.2).is_ok()
        {
            self.frosted = filled;
        }
        let (rim, wide) = (self.outline.rim, (self.patched - self.outline.rim).max(1));
        let sized = SET_WINDOW_POS_FLAGS(0);
        let right = self.frame.right() - self.patched;
        let mut moves = Vec::with_capacity(6);
        for ((window, (left, top), flags, (width, height)), there) in [
            (self.ground.hwnd(), (x, y), SWP_NOSIZE, (0, 0)),
            (self.moved.hwnd(), (x + rim, y + rim), sized, (solid - rim, height - rim)),
            (self.patch.hwnd(), (right, y), SWP_NOSIZE, (0, 0)),
            (self.cover.hwnd(), (right, y + rim), sized, (wide, height - rim)),
            (self.veil.hwnd(), (x + rim, y + rim), sized, (across, height - rim)),
            (self.lights.hwnd(), (x, y), SWP_NOSIZE, (0, 0)),
        ]
        .into_iter()
        .zip(pieces)
        {
            let show = if show && there { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
            // SAFETY: Plain read.
            let seen = unsafe { IsWindowVisible(window) }.as_bool();
            // One that is where it is to be would only hold up the others.
            let there = window_rect(window).is_some_and(|now| {
                let size = flags == SWP_NOSIZE || (now.width, now.height) == (width, height);
                (now.x, now.y) == (left, top) && size
            });
            match (seen, show == SWP_SHOWWINDOW) {
                (false, false) => continue,
                (true, true) if there => continue,
                (true, true) => moves.push((window, left, top, width, height, flags | moved_only)),
                _ => moves.push((window, left, top, width, height, flags | show)),
            }
        }
        // SAFETY: Our own windows, moved in one step.
        let together = unsafe {
            BeginDeferWindowPos(moves.len() as i32)
                .and_then(|batch| {
                    moves.iter().try_fold(batch, |batch, &(window, x, y, w, h, flags)| {
                        DeferWindowPos(batch, window, None, x, y, w, h, common | flags)
                    })
                })
                .and_then(|batch| EndDeferWindowPos(batch))
                .is_ok()
        };
        if !together {
            for (window, x, y, w, h, flags) in moves {
                // SAFETY: As above, one by one: none may stay behind.
                let _ = unsafe { SetWindowPos(window, None, x, y, w, h, common | flags) };
            }
        }
        if let Some(catcher) = &self.catcher {
            // Where the bar of ours is, up to the end of the moved piece: past that the app has its
            // own where it shows it. It goes with the window by itself, so it is only put again
            // when the bar changes.
            let over = ScreenRect::new(x + rim, y + rim, solid - rim, height - rim);
            let there = show && self.aside == Aside::No && !gone;
            if self.caught != Some((over, there)) {
                self.caught = Some((over, there));
                catcher.put_inside(self.input, over, there);
            }
        }
        came_back
    }

    /// The app may have put a window of its own over ours inside of it, the one that takes the
    /// pointer over the bar, as one that draws a page that opened: then the pointer went through
    /// to the app where it really is, which lit what is that much to the right of what it is on as
    /// shown. Ours goes over it again.
    pub fn keep_catching(&self) {
        let (Some(catcher), Some((over, true))) = (&self.catcher, self.caught) else {
            return;
        };
        // SAFETY: Plain read.
        if unsafe { GetWindow(catcher.hwnd(), GW_HWNDPREV) }.is_ok() {
            catcher.put_inside(self.input, over, true);
        }
    }

    /// Moves the window and the strip as one, so neither trails the other.
    pub fn move_by(&mut self, dx: i32, dy: i32) {
        if self.give_up_inside() {
            self.place();
        }
        self.lift();
        // SAFETY: Plain read.
        if self.is_covered_inside() && unsafe { IsWindowVisible(self.patch.hwnd()) }.as_bool() {
            self.place();
        }
        let Some(outer) = window_rect(self.target) else {
            return;
        };
        let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        // SAFETY: The app's window goes where the user drags it; the rest are ours.
        unsafe {
            let Ok(mut batch) = BeginDeferWindowPos(7) else {
                return;
            };
            let ours = self
                .back_to_front()
                .into_iter()
                .filter_map(|surface| Some((surface, window_rect(surface)?)));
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

    /// The window's frame is at `at` from now, as what stands in for it shows it. Its own windows
    /// stay where they are meanwhile, shown in that, and are put over the window when it goes.
    pub fn frame_to(&mut self, at: POINT) {
        self.frame = ScreenRect::new(at.x, at.y, self.frame.width, self.frame.height);
    }

    /// Its windows, from the back to the front.
    pub fn back_to_front(&self) -> [HWND; 6] {
        [&self.ground, &self.moved, &self.patch, &self.cover, &self.veil, &self.lights]
            .map(Surface::hwnd)
    }

    /// The lowest of its windows: what stands in for the window goes right under it.
    pub fn lowest(&self) -> HWND {
        self.ground.hwnd()
    }

    /// From the front to the back.
    fn layers(&self) -> [HWND; 6] {
        let mut layers = self.back_to_front();
        layers.reverse();
        layers
    }

    /// Whether `rect` overlaps the strip's title bar area.
    pub fn overlaps_bar_rect(&self, rect: ScreenRect) -> bool {
        self.bar()
            .is_some_and(|(height, _)| rect_overlaps_bar(rect, self.frame, height))
    }

    fn overlaps_bar(&self, hwnd: HWND) -> bool {
        window_rect(hwnd).is_some_and(|rect| self.overlaps_bar_rect(rect))
    }

    /// Whether `upper` sits above `lower` in the z-order.
    fn is_above(upper: HWND, lower: HWND) -> bool {
        // SAFETY: Plain z-order walk, bounded against transient races.
        let mut at = unsafe { GetWindow(upper, GW_HWNDNEXT) };
        for _ in 0..1024 {
            let Ok(window) = at else {
                return false;
            };
            if window == lower {
                return true;
            }
            // SAFETY: Plain read.
            at = unsafe { GetWindow(window, GW_HWNDNEXT) };
        }
        false
    }

    /// Whether the strip is right over the window, with nothing of others in between.
    fn is_over(&self, top: bool) -> bool {
        let layers = self.layers();
        let mut next = 0;
        // SAFETY: Reads of the z-order, bounded by it.
        unsafe {
            let mut at = GetWindow(self.target, GW_HWNDFIRST);
            while let Ok(window) = at {
                if next < layers.len() && window == layers[next] {
                    next += 1;
                } else if Some(window) == self.stood_in {
                    // Of the window itself, as it is seen.
                } else if layers.contains(&window) {
                    return false;
                } else if window == self.target {
                    return next == layers.len();
                } else if next > 0 && !top && IsWindowVisible(window).as_bool() {
                    // An owned popup of this same window that sits completely below the title bar
                    // (e.g. a dropdown menu) neither covers the strip nor is covered by it: leave
                    // the z-order alone instead of restacking on every menu switch.
                    let owned_below = GetAncestor(window, GA_ROOTOWNER) == self.target
                        && !self.overlaps_bar(window);
                    if !owned_below {
                        return false;
                    }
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
        if self.hidden && !self.stuck || self.stood_in.is_some() {
            return;
        }
        // SAFETY: Plain read.
        let pinned =
            unsafe { GetWindowLongW(self.target, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST.0 != 0;
        // With a dialog of the app's in front, the strip stays under it, with its window.
        // SAFETY: Plain read.
        let top = pinned || !self.owned && unsafe { GetForegroundWindow() } == self.target;
        if !force && !self.stuck && self.on_top == Some(top) && self.is_over(top) {
            return;
        }
        self.on_top = Some(top);
        let mut refused = false;
        for _ in 0..3 {
            if top {
                self.raise();
            } else {
                refused = !self.settle_behind();
            }
            if self.is_over(top) {
                refused = false;
                break;
            }
        }
        if refused != self.stuck {
            self.stuck = refused;
            if refused {
                self.step_out();
            } else if self.place() {
                self.reflect(true);
            }
        }
    }

    /// `false` when Windows does not let it: `after` is a window of an app that runs as
    /// administrator.
    fn restack(window: HWND, after: HWND) -> bool {
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        // SAFETY: Only the order of our own windows changes.
        unsafe { SetWindowPos(window, Some(after), 0, 0, 0, 0, flags) }.is_ok()
    }

    /// Puts the strip among the windows that are always on top, under all but one of them: over
    /// its own window whatever comes forward, and under the Dock or a video that floats.
    fn raise(&self) {
        let layers = self.layers();
        let mut on_top = Vec::new();
        let mut over_target = None;
        // SAFETY: Reads of the z-order, which those windows come first in.
        let mut at = unsafe { GetWindow(self.target, GW_HWNDFIRST) };
        while let Ok(window) = at
            && is_top(window)
        {
            // An app's window that is always on top: right above it.
            if window == self.target {
                over_target = Some(on_top.last().copied());
                break;
            }
            // One out of sight does not count, as what stood in for a window in a drag, kept for the
            // next: right under the strip, taken for where the strip goes, it would take the strip
            // down under it one window at a time, and each in its turn would be a frame under the
            // ones behind it, the marbles under the bar.
            // SAFETY: Plain read.
            if !layers.contains(&window) && unsafe { IsWindowVisible(window) }.as_bool() {
                on_top.push(window);
            }
            // SAFETY: As above.
            at = unsafe { GetWindow(window, GW_HWNDNEXT) };
        }
        let anchor =
            over_target.unwrap_or_else(|| anchor(&on_top, super::animation_over()));
        // Windows takes one that is put after the last of them out of their number, and the place
        // it gives to one that asks to be on top depends on who is in front: so it goes between two.
        let mut above = match anchor {
            Some(anchor) => anchor,
            None => {
                // Only one that is not on top: asked to leave and come back, it is under its
                // window for as long as that takes, and may be missing from a frame.
                for window in [layers[layers.len() - 1], layers[0]] {
                    if !is_top(window) {
                        Self::ask_for_top(window);
                    }
                }
                layers[0]
            }
        };
        for window in layers {
            if window == above {
                continue;
            }
            Self::restack(window, above);
            if is_top(above) && !is_top(window) {
                Self::ask_for_top(window);
                Self::restack(window, above);
            }
            above = window;
        }
    }

    /// One that Windows took from the top of its own accord does not go back when asked to, until
    /// it was asked to leave.
    fn ask_for_top(window: HWND) {
        Self::restack(window, HWND_NOTOPMOST);
        Self::restack(window, HWND_TOPMOST);
    }

    /// Puts the strip right over its window, with that behind others. `false` when it could not be.
    fn settle_behind(&self) -> bool {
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
                return Self::follow_each_other(window, layers) || self.settle_from_below();
            }
            // SAFETY: As above.
            above = unsafe { GetWindow(window, GW_HWNDPREV) };
        }
        true
    }

    fn follow_each_other(after: HWND, layers: [HWND; 6]) -> bool {
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        // SAFETY: All six layers are top-level windows of this strip. Inserting back-to-front
        // directly after `after` in one `DeferWindowPos` batch commits the whole stack atomically
        // in a single DWM frame so `lights` never drops behind `ground` or `moved`.
        let batched = unsafe {
            BeginDeferWindowPos(layers.len() as i32)
                .and_then(|batch| {
                    layers.into_iter().rev().try_fold(batch, |batch, layer| {
                        DeferWindowPos(batch, layer, Some(after), 0, 0, 0, 0, flags)
                    })
                })
                .and_then(|batch| EndDeferWindowPos(batch))
                .is_ok()
        };
        if batched {
            return true;
        }
        layers.into_iter().rev().all(|layer| Self::restack(layer, after))
    }

    /// The same without a word of the window in front: the strip goes right under its window, and
    /// the window under the strip.
    fn settle_from_below(&self) -> bool {
        let layers = self.layers();
        // One that does not answer would hold this thread up.
        if !answers(self.target)
            || !Self::follow_each_other(self.target, layers)
        {
            return false;
        }
        let flags = SWP_NOMOVE
            | SWP_NOSIZE
            | SWP_NOACTIVATE
            | SWP_NOOWNERZORDER
            | SWP_NOSENDCHANGING;
        // SAFETY: The window stays where it is, between the same windows of others.
        unsafe { SetWindowPos(self.target, Some(layers[layers.len() - 1]), 0, 0, 0, 0, flags) }.is_ok()
    }

    /// Puts the strip under a menu the app opened, atomically so the lights and bar do not blink.
    pub fn go_under(&self, popup: HWND) {
        // SAFETY: Plain read.
        if !unsafe { IsWindowVisible(popup) }.as_bool() || !Self::is_above(popup, self.target) {
            return;
        }
        if self.is_over(false) && Self::is_above(popup, self.lights.hwnd()) {
            return;
        }
        let _ = Self::follow_each_other(popup, self.layers());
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
        self.over = None;
        self.mirrors.clear();
        self.mirrored.clear();
        self.hide();
        true
    }

    pub fn hide(&mut self) {
        self.hidden = true;
        dress::take_off(self.target.0 as isize);
        self.mirrors.clear();
        self.mirrored.clear();
        self.hide_all();
        // What is shown next is of another look at the app.
        if self.band.is_seen() {
            self.band = Band::No;
            if let Some(frost) = &self.frost {
                let _ = frost.go(None);
            }
        }
    }

    fn hide_all(&mut self) {
        for surface in
            [&self.ground, &self.moved, &self.patch, &self.cover, &self.veil, &self.lights]
        {
            surface.hide();
        }
        if let Some(catcher) = &self.catcher {
            catcher.put_inside(self.input, ScreenRect::new(0, 0, 0, 0), false);
            self.caught = None;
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

impl Strip {
    /// Keeps how the bar looks now, for the next time the window is in front, or behind, as it is.
    pub fn keep_look(&mut self) {
        let now = self.shown.as_ref().map(|shown| shown.reading.clone());
        self.looks[usize::from(self.chrome.focused)] = now;
        // Both looks are known by now, and what they tell of the bar.
        if self.back() {
            self.place();
            self.reflect(false);
        }
    }

    /// The window came to the front, or went behind others: its bar has the colours it had then,
    /// at once, as the app draws it so before it can be looked at.
    pub fn show_kept_look(&mut self) {
        let kept = &self.looks[usize::from(self.chrome.focused)];
        if let (Some(shown), Some(kept)) = (&mut self.shown, kept)
            && shown.reading.take_colours_of(kept)
        {
            self.repaint();
        }
    }

    /// Goes out of the way of the app, or comes back.
    pub fn stand(&mut self, aside: Aside) -> bool {
        let was = std::mem::replace(&mut self.aside, aside);
        if matches!(was, Aside::Tabs | Aside::Menu) && aside == Aside::No {
            // Its picture is there before what was around it closes over the app's.
            self.place();
            self.reflect(true);
            // SAFETY: Waits for the next frame.
            let _ = unsafe { DwmFlush() };
        }
        if was != aside {
            self.repaint();
        }
        self.place()
    }

    /// Hides the pointer over the app, or shows it again. The thread of the window inside of the
    /// app's shares its input, and with it whether the pointer shows.
    pub fn hide_pointer(&self, hide: bool) -> bool {
        let Some(home) = self.catcher.as_ref().and_then(Surface::home) else {
            return false;
        };
        // SAFETY: Counts once each way: hidden, then shown again.
        home.tell(move || {
            unsafe { ShowCursor(!hide) };
        });
        true
    }

    /// Not to be seen until the window has changed its place.
    pub fn step_out(&mut self) {
        self.under = None;
        self.hide_all();
        self.hidden = true;
    }

    /// Something of the app's came over the bar, or moved there: the strip makes way for it.
    /// Whether it was not there, or elsewhere, until now.
    pub fn make_way(&mut self, from: i32, ink: Option<Vec<u32>>) -> bool {
        self.tries = 0;
        let mut other = self.over != Some(from);
        if let (Some(shown), Some(ink)) = (&mut self.shown, ink)
            && shown.reading.left_ink != ink
        {
            shown.reading.left_ink = ink;
            other = true;
        }
        // It is over the bar, which is there then.
        if let Some(shown) = self.shown.as_mut().filter(|shown| shown.reading.gone != [false; 2]) {
            shown.reading.gone = [false; 2];
            shown.reading.under_lights.clear();
            shown.reading.frosted.clear();
            other = true;
        }
        if other {
            self.over = Some(from);
            self.items = None;
            self.repaint();
            self.place();
        }
        other
    }
}

impl Drop for Strip {
    fn drop(&mut self) {
        dress::take_off(self.target.0 as isize);
        bare::dress(self.target);
    }
}

/// Which of the windows of a strip are seen: the ground, the moved piece, what is painted over the app's
/// buttons, what is live there, the blurred band, and the lights. `all` but what is over the buttons goes
/// while the app has its menu open, that `covers` them unless they went or are covered from inside, and
/// `live` is whether there is something to show so. Where the bar is `cleared`, at its left end or over
/// the buttons, nothing stands for it. Where the bar is `gone` with the `band` still to cover that, the
/// piece that moved is one of what the app has there by now, and goes at once.
fn pieces(
    all: bool,
    covers: bool,
    live: bool,
    gone: bool,
    cleared: [bool; 2],
    band: Band,
) -> [bool; 6] {
    let (start, end) = (all && !cleared[0], covers && !cleared[1]);
    [start, start && !gone, end, end && live, band.is_seen(), all]
}

fn is_top(window: HWND) -> bool {
    // SAFETY: Plain read.
    unsafe { GetWindowLongW(window, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 }
}

/// Which of the windows always `on_top`, the first one over the rest, a strip goes right after: the
/// last but one. While a window is animated its picture is on `overlay`: never over that, as the
/// strip lies where the window comes to rest, and is seen once the picture goes.
fn anchor(on_top: &[HWND], overlay: HWND) -> Option<HWND> {
    match on_top {
        [.., last] if *last == overlay => Some(*last),
        [.., before, _] => Some(*before),
        _ => None,
    }
}

/// The wait before the next look at a bar that was stirred `ago`.
fn look_after(ago: Duration) -> Duration {
    ago.clamp(Duration::from_millis(40), Duration::from_millis(1500))
}

/// Whether the user has hold of the window, or of an edge of it, even if it does not move.
fn is_held(hwnd: HWND) -> bool {
    let mut about = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: Plain reads into a structure of the size it says.
    let read = unsafe { GetGUIThreadInfo(GetWindowThreadProcessId(hwnd, None), &mut about) };
    read.is_ok() && about.flags.contains(GUI_INMOVESIZE) && about.hwndMoveSize == hwnd
}

/// How thick the line Windows draws around a window is, in pixels.
fn border_of(hwnd: HWND) -> i32 {
    let mut thick = 0u32;
    // SAFETY: Reads one number about the window.
    let read = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_VISIBLE_FRAME_BORDER_THICKNESS,
            (&raw mut thick).cast(),
            size_of::<u32>() as u32,
        )
    };
    if read.is_ok() { thick.min(4) as i32 } else { 1 }
}

/// Whether `rect` intersects a window's title bar `[frame.x..frame.right(), frame.y..frame.y + height)`.
fn rect_overlaps_bar(rect: ScreenRect, frame: ScreenRect, height: i32) -> bool {
    rect.x < frame.right()
        && rect.right() > frame.x
        && rect.y < frame.y + height
        && rect.bottom() > frame.y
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

    /// With a photo open over all of an app, a piece of its bar was seen at each end of that.
    #[test]
    fn nothing_of_the_bar_is_seen_where_it_is_gone() {
        let (yes, no) = (true, false);
        let seen = |all, covers, live, cleared: [bool; 2]| {
            pieces(all, covers, live, cleared[0], cleared, Band::No)
        };
        assert_eq!(seen(yes, yes, yes, [no; 2]), [yes, yes, yes, yes, no, yes]);
        assert_eq!(seen(yes, yes, yes, [no, yes]), [yes, yes, no, no, no, yes]);
        // Its own buttons are covered while the app has its menu open, which is where the rest is.
        assert_eq!(seen(no, yes, yes, [no; 2]), [no, no, yes, yes, no, no]);
        // They went, or are covered from inside of the window.
        assert_eq!(seen(yes, no, yes, [no; 2]), [yes, yes, no, no, no, yes]);
        assert_eq!(seen(yes, yes, no, [no; 2]), [yes, yes, yes, no, no, yes]);
        // With all of it gone there is the band and the lights on it, or the lights alone.
        assert_eq!(pieces(yes, yes, yes, yes, [yes; 2], Band::Yes), [no, no, no, no, yes, yes]);
        assert_eq!(pieces(yes, yes, yes, yes, [yes; 2], Band::Never), [no, no, no, no, no, yes]);
        // Until the band is there what is painted stays, and nothing of the picture is moved aside.
        for band in [Band::No, Band::Comes] {
            let seen = pieces(yes, yes, no, yes, [no; 2], band);
            assert_eq!(seen, [yes, no, yes, no, band == Band::Comes, yes]);
        }
    }

    /// The pieces went and came all at once, on the picture itself.
    #[test]
    fn the_pieces_of_the_bar_only_go_and_come_under_the_band() {
        let gone = [true; 2];
        let mut band = Band::No;
        for step in 0..3 {
            assert_eq!(band.clears(gone), [false; 2], "nothing covers them yet: {step}");
            band = band.next(true).unwrap();
            assert_eq!((band, band.clears(gone)), (Band::Comes, [false; 2]));
            assert!(band.is_seen() && band.next(true).is_none(), "it is on its way");
            if step == 1 {
                // The picture closes before the band is there.
                band = band.next(false).unwrap();
                assert_eq!(band, Band::Goes);
                continue;
            }
            band = band.done();
            assert_eq!((band, band.clears(gone)), (Band::Yes, gone));
            assert_eq!(band.next(true), None);
            // They are there again before it fades.
            assert_eq!(band.clears([false; 2]), [false; 2]);
            band = band.next(false).unwrap();
            assert!(band.is_seen());
            if step == 2 {
                band = band.done();
            }
        }
        assert_eq!(band, Band::No);
        assert!(!band.is_seen() && band.next(false).is_none() && band.done() == Band::No);
        // With the bar gone at one end alone there is no band, nor where Windows does not draw one.
        assert_eq!(Band::No.clears([false, true]), [false, true]);
        assert_eq!((Band::Never.clears(gone), Band::Never.next(true)), (gone, None));
        assert!(BAND_COMES.plain < BAND_COVERS && BAND_COVERS < BAND_COMES.held);
    }

    #[test]
    fn a_strip_goes_between_two_windows_on_top_and_never_over_an_animation() {
        let window = |n: isize| HWND(n as *mut _);
        let none = HWND::default();
        let tops = [window(1), window(2), window(3)];
        assert_eq!(anchor(&tops, none), Some(window(2)));
        assert_eq!(anchor(&tops, window(2)), Some(window(2)), "right under the picture");
        assert_eq!(anchor(&tops, window(3)), Some(window(3)));
        assert_eq!(anchor(&tops, window(1)), Some(window(2)));
        assert_eq!(anchor(&tops[..1], none), None);
        assert_eq!(anchor(&[], none), None);
    }

    #[test]
    fn a_stirred_bar_is_looked_at_often_at_first_and_then_seldom() {
        let mut at = Duration::ZERO;
        let mut looks = Vec::new();
        while at < NEW_WINDOW {
            at += look_after(at);
            looks.push(at);
        }
        // Each look has the app's window drawn once more.
        assert!(looks.len() <= 12, "{}", looks.len());
        let within = |ms| looks.iter().filter(|at| at.as_millis() <= ms).count();
        assert!(within(200) >= 3 && within(1000) >= 5, "{looks:?}");
        // What is drawn at any moment is seen before long.
        assert!(looks.windows(2).all(|two| two[1] - two[0] <= Duration::from_millis(1500)));
    }

    #[test]
    fn the_web_view_that_draws_the_bar_is_the_deepest_window_there() {
        let at = POINT { x: 500, y: 10 };
        let rect = |x, y, w, h| ScreenRect::new(x, y, w, h);
        // The host of a web view, the web view in it, and a frame of the page lower down.
        let windows = [
            ("host", 1, rect(0, 0, 1000, 700)),
            ("view", 2, rect(0, 0, 1000, 700)),
            ("frame", 3, rect(0, 300, 1000, 400)),
        ];
        assert_eq!(deepest_at(&windows, at), Some("view"));
        // A web view under a bar of the app's own has nothing to do with the bar.
        assert_eq!(deepest_at(&[("view", 2, rect(0, 40, 1000, 660))], at), None);
        assert_eq!(deepest_at::<&str>(&[], at), None);
    }

    #[test]
    fn only_windows_built_on_chrome_have_the_pointer_from_inside() {
        assert!(keeps_pointer_inside("Chrome_WidgetWin_1"));
        assert!(!keeps_pointer_inside("MozillaWindowClass"), "Firefox takes it for gone");
        assert!(!keeps_pointer_inside("CabinetWClass"));
    }

    #[test]
    fn only_apps_known_to_take_messages_get_them() {
        assert_eq!(Reach::of("Chrome_WidgetWin_1"), Reach::Messages);
        assert_eq!(Reach::of("MozillaWindowClass"), Reach::Messages);
        for other in ["CabinetWClass", "ApplicationFrameWindow", "Notepad"] {
            assert_eq!(Reach::of(other), Reach::Automation, "{other}");
        }
    }

    #[test]
    fn dropdown_menus_below_the_bar_do_not_overlap_it_while_bubbles_touching_it_do() {
        let frame = ScreenRect::new(-1366, 0, 1366, 720);
        // Dropdown menu opened below a 32px bar (e.g. Steam Steam/Exibir/Amigos lists).
        assert!(!rect_overlaps_bar(ScreenRect::new(-1285, 34, 210, 399), frame, 32));
        assert!(!rect_overlaps_bar(ScreenRect::new(-1285, 32, 210, 200), frame, 32));
        // A menu or bubble that reaches into the title bar overlaps it and must sit above the strip.
        assert!(rect_overlaps_bar(ScreenRect::new(-1285, 28, 210, 200), frame, 32));
        // Something on another monitor to the right does not overlap this bar.
        assert!(!rect_overlaps_bar(ScreenRect::new(100, 10, 200, 200), frame, 32));
    }
}
