//! Tooltips, a Mac's in place of the engine's: over a page's elements that have one, and over
//! Sonari's own buttons, tabs and marks.
//!
//! The engine still decides when a page has a tooltip and when it is over ([`engine`] hides its
//! window and tells); the words are read from the page then ([`page`]). When it shows, for how long
//! and what ends it is the same for both, and here. One layer over the window draws it ([`look`]):
//! nothing takes the mouse or the keyboard, and between two of them there is nothing to do. The
//! only clock is a timer of Windows' set for the next thing due, and none while nothing is.

mod engine;
mod look;
mod page;
mod shaped;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use shell_core::i18n::fill;
use shell_core::sonari::display_address;
use shell_core::sonari::settings::TabLayout;
use shell_ui::RectF;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

use self::engine::{Hearing, Told};
use self::page::Says;
use super::SonariApp;
use super::glass_layer::GlassLayer;
use super::layout::Hit;
use crate::app_window::{AppWakeHandle, MakoAppWindow};

/// How long the mouse rests on a thing before its tooltip shows: 1.5 s, as measured by others on
/// macOS 26.
const DELAY: Duration = Duration::from_millis(1500);
/// The same soon after another one went, and what is soon (estimates, not measured on a Mac yet).
/// A page's comes half a second after the mouse stops at the earliest: the engine waits that long.
const NEXT: Duration = Duration::from_millis(100);
const WARM: Duration = Duration::from_millis(500);
/// How long one stays while the mouse does not leave (an estimate too).
const LASTS: Duration = Duration::from_secs(10);
/// The window's timer for what is due next.
const TIMER: usize = 0x5071;

/// A part of Sonari's own window with a tooltip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    Control(Hit),
    /// In the address field: about the site, what it asked for, the star, and the "+".
    Site,
    Permit(usize),
    Star,
    Keep,
    /// Around a page in Responsive Design Mode.
    Viewport(super::responsive::Part),
}

/// What the mouse is over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Over {
    Spot(Spot),
    /// Something of the page's, by the engine's own tooltip for it.
    Page(isize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Stage {
    /// Over nothing that has a tooltip.
    Resting,
    /// Over something since then.
    Waiting(Instant),
    Shown(Instant),
    /// It was shown, or something ended it: none again before the mouse goes to another thing.
    Spent,
}

/// When a tooltip shows and goes. It is told the time and has no clock.
#[derive(Debug)]
struct Timing {
    over: Option<Over>,
    stage: Stage,
    /// When the mouse last moved.
    moved: Instant,
    /// When the mouse left the last one that showed.
    left: Option<Instant>,
}

impl Timing {
    fn new(now: Instant) -> Self {
        Self { over: None, stage: Stage::Resting, moved: now, left: None }
    }

    fn is_shown(&self) -> bool {
        matches!(self.stage, Stage::Shown(_))
    }

    fn moved(&mut self, now: Instant) {
        self.moved = now;
    }

    /// The mouse is over `over` now.
    fn over(&mut self, over: Option<Over>, now: Instant) {
        if over == self.over {
            return;
        }
        if self.is_shown() {
            self.left = Some(now);
        }
        self.over = over;
        self.stage = match over {
            None => Stage::Resting,
            // The engine has already waited for the mouse to rest.
            Some(Over::Page(_)) => Stage::Waiting(self.moved),
            Some(Over::Spot(_)) => Stage::Waiting(now),
        };
    }

    /// A button, a key, the wheel or something coming over the window ends it.
    fn spend(&mut self) {
        if self.stage != Stage::Resting {
            self.stage = Stage::Spent;
        }
        self.left = None;
    }

    /// When there is something to do next.
    fn due(&self) -> Option<Instant> {
        match self.stage {
            Stage::Waiting(from) => {
                let still = from.max(self.moved);
                let soon = self.left.is_some_and(|left| still.saturating_duration_since(left) < WARM);
                Some(still + if soon { NEXT } else { DELAY })
            }
            Stage::Shown(since) => Some(since + LASTS),
            Stage::Resting | Stage::Spent => None,
        }
    }

    /// Does what is due at `now`.
    fn tick(&mut self, now: Instant) {
        if self.due().is_some_and(|due| due <= now) {
            self.stage = if self.is_shown() { Stage::Spent } else { Stage::Shown(now) };
        }
    }
}

/// The window as it was when the tooltip was drawn: any other ends it.
type Drawn = (u32, u32, u32, bool, Option<u64>);

/// What a page answered about the engine's tooltip of that window.
type Answers = Rc<RefCell<Vec<(isize, Option<Says>)>>>;

/// One window's tooltips.
pub(super) struct Tooltips {
    /// Above everything else of the window. Without one the engine shows its own.
    layer: Option<GlassLayer>,
    wake: AppWakeHandle,
    hearing: Option<Hearing>,
    /// The engine Windows gave no hook for.
    deaf: Option<u32>,
    /// The engine's tooltip there is now, and what it says once the page has answered.
    page: Option<(isize, Option<Says>)>,
    answers: Answers,
    timing: Timing,
    /// Where the mouse is, in the window's pixels.
    pointer: (f32, f32),
    /// The mouse or the wheel moved since the engine's last tooltip.
    fresh: bool,
    drawn: Option<Drawn>,
    pixels: Vec<u32>,
    /// When the window's timer rings.
    rings: Option<Instant>,
}

impl Tooltips {
    /// `layer` is made after the window's others, or it would be under them.
    pub(super) fn new(layer: Option<GlassLayer>, wake: AppWakeHandle) -> Self {
        Self {
            layer,
            wake,
            hearing: None,
            deaf: None,
            page: None,
            answers: Answers::default(),
            timing: Timing::new(Instant::now()),
            pointer: (-1.0, -1.0),
            fresh: false,
            drawn: None,
            pixels: Vec::new(),
            rings: None,
        }
    }

    /// What is on it is to be drawn with other colours.
    pub(super) fn draw_again(&mut self) {
        self.drawn = None;
    }

    pub(super) fn layer_mut(&mut self) -> Option<&mut GlassLayer> {
        self.layer.as_mut()
    }

    /// The window's surface is lost, or the engine: what was made for it goes.
    pub(super) fn lose_layer(&mut self) {
        self.layer = None;
        self.drawn = None;
        self.rings = None;
        self.lose_engine();
    }

    pub(super) fn lose_engine(&mut self) {
        self.hearing = None;
        self.deaf = None;
        self.page = None;
    }

    /// Hears of the tooltips of the engine that is `process`.
    fn listen(&mut self, process: u32) {
        if self.deaf == Some(process) {
            return;
        }
        self.hearing = Hearing::new(process, self.wake);
        self.deaf = self.hearing.is_none().then_some(process);
    }

    /// Has the window's timer ring when something is due. A mouse that goes on moving only puts it
    /// off: the timer rings when it was to, and is set for the rest.
    fn set_timer(&mut self, hwnd: HWND, now: Instant) {
        let due = self.timing.due();
        if due.is_none() && self.rings.take().is_some() {
            // SAFETY: This thread's own window and timer.
            let _ = unsafe { KillTimer(Some(hwnd), TIMER) };
        }
        if let Some(due) = due.filter(|due| self.rings.is_none_or(|rings| *due < rings)) {
            let wait = due.saturating_duration_since(now).as_millis() as u32 + 1;
            // SAFETY: As above; the window's procedure gets the message.
            if unsafe { SetTimer(Some(hwnd), TIMER, wait, None) } != 0 {
                self.rings = Some(due);
            }
        }
    }
}

/// Whether `msg` ends a tooltip: a button going down, in the window or on its frame, the wheel, a
/// key.
fn ends(msg: u32) -> bool {
    matches!(msg, 0x0201 | 0x0203 | 0x0204 | 0x0206 | 0x0207 | 0x0209 | 0x020B | 0x020D | 0x020A | 0x020E | 0x00A1 | 0x00A4 | 0x00A7 | 0x0100 | 0x0104)
}

impl SonariApp {
    /// Hears the window's messages first. Whether `msg` was the tooltips' own.
    pub(super) fn tooltip_message(&mut self, window: &MakoAppWindow, msg: u32, wparam: usize, lparam: isize) -> bool {
        const WM_TIMER: u32 = 0x0113;
        const WM_MOUSEMOVE: u32 = 0x0200;
        const WM_MOUSEWHEEL: u32 = 0x020A;
        const WM_MOUSEHWHEEL: u32 = 0x020E;
        match msg {
            WM_TIMER if wparam == TIMER => {
                self.tips.rings = None;
                // SAFETY: This thread's own window and timer, which would ring again.
                let _ = unsafe { KillTimer(Some(window.hwnd()), TIMER) };
                self.settle_tooltip(window);
                true
            }
            WM_MOUSEMOVE => {
                let at = (f32::from((lparam & 0xFFFF) as u16 as i16), f32::from(((lparam >> 16) & 0xFFFF) as u16 as i16));
                // Windows also tells of a mouse that did not move, when a window comes or goes.
                if at != self.tips.pointer {
                    self.tips.pointer = at;
                    self.tips.fresh = true;
                    self.tips.timing.moved(Instant::now());
                }
                false
            }
            _ if ends(msg) => {
                self.tips.fresh |= matches!(msg, WM_MOUSEWHEEL | WM_MOUSEHWHEEL);
                self.tips.timing.spend();
                self.settle_tooltip(window);
                false
            }
            _ => false,
        }
    }

    /// Hears what the engine and the page told since.
    pub(super) fn tooltips_told(&mut self) {
        let told = self.tips.hearing.as_ref().map(Hearing::take).unwrap_or_default();
        for what in told {
            match what {
                Told::Came(tip) => self.ask_tooltip(tip),
                Told::Gone(tip) => {
                    if self.tips.page.as_ref().is_some_and(|(now, _)| *now == tip) {
                        self.tips.page = None;
                    }
                }
            }
        }
        let answers = std::mem::take(&mut *self.tips.answers.borrow_mut());
        for (tip, says) in answers {
            // One gone since, or another came.
            if self.tips.page.as_ref().is_none_or(|(now, _)| *now != tip) {
                continue;
            }
            if says.is_none()
                && !self.tooltips_held()
                && let Some(hearing) = &self.tips.hearing
            {
                // Better the engine's own than none (a closed tree inside a frame, a viewer).
                hearing.let_be(tip);
            }
            self.tips.page = Some((tip, says));
        }
    }

    /// The engine has a tooltip, its window `tip`: asks the page under the mouse what it says.
    /// Every window of Sonari's hears of it; the one the mouse is on asks. The engine has them for
    /// what the keyboard goes to as well, which a Mac has not: with the mouse still since the last
    /// one, it is one of those.
    fn ask_tooltip(&mut self, tip: isize) {
        self.tips.page = None;
        if !self.active || !self.web.has_mouse() || !std::mem::take(&mut self.tips.fresh) {
            return;
        }
        let Some((view, frames)) = self.web.under_mouse(self.tips.pointer) else {
            return;
        };
        self.tips.page = Some((tip, None));
        let (answers, wake) = (Rc::downgrade(&self.tips.answers), self.tips.wake);
        page::ask(&view, frames, move |says| {
            if let Some(answers) = answers.upgrade() {
                answers.borrow_mut().push((tip, says));
                wake.wake();
            }
        });
    }

    /// Shows, moves on or hides the tooltip as what the mouse is over now has it. After every event.
    pub(super) fn settle_tooltip(&mut self, window: &MakoAppWindow) {
        if self.tips.layer.is_none() {
            return;
        }
        let now = Instant::now();
        let on_page = self.web.has_mouse();
        if on_page
            && self.tips.hearing.is_none()
            && let Some(process) = self.web.engine_process()
        {
            self.tips.listen(process);
        }
        let over = if on_page {
            self.tips.page.as_ref().filter(|(_, says)| says.as_ref().is_some_and(|says| *says != Says::Nothing)).map(|(tip, _)| Over::Page(*tip))
        } else {
            self.tooltip_spot().map(Over::Spot)
        };
        self.tips.timing.over(over, now);
        if self.tooltips_held() || self.tips.drawn.is_some_and(|drawn| drawn != self.tooltip_ground()) {
            self.tips.timing.spend();
        }
        self.tips.timing.tick(now);
        match (self.tips.timing.is_shown(), self.tips.drawn.is_some()) {
            (true, false) if !self.show_tooltip(window) => self.tips.timing.spend(),
            (false, true) => {
                self.tips.drawn = None;
                if let Some(layer) = &mut self.tips.layer {
                    layer.hide();
                }
            }
            _ => {}
        }
        self.tips.set_timer(window.hwnd(), now);
    }

    fn tooltip_ground(&self) -> Drawn {
        (self.width, self.height, self.scale.to_bits(), self.dark(), self.tabs.active_id())
    }

    /// Whether nothing under the mouse has a tooltip now: the window is behind another, a button is
    /// held or something dragged, or something hangs over the window.
    fn tooltips_held(&self) -> bool {
        let held = self.pressed.is_some()
            || self.page_pressed.is_some()
            || self.drag.is_some()
            || self.fav_held.is_some()
            || self.ext_buttons.holds()
            || self.groups.held.is_some()
            || self.carry.holds()
            || self.adder.is_held()
            || self.chrome_state.is_capturing();
        let hangs = self.popover_panel.is_some()
            || self.downloads_open
            || self.site_panel.is_some()
            || self.web.overlay().is_some()
            || self.fav_menu.is_some()
            || self.privacy.panel_open()
            || self.privacy.report_open()
            || self.welcome.open()
            || self.arranging()
            || self.front_sheet().is_some()
            || self.pending_menu.is_some()
            || self.page_menu.is_some()
            || self.select_menu.is_some()
            || self.groups.menu.is_some()
            || self.groups.menu_line.is_some()
            || self.groups.naming.is_some()
            || self.card.is_some()
            || self.forms.panel_at(self.tips.pointer.0, self.tips.pointer.1)
            || self.identity.geom.as_ref().is_some_and(|g| g.panel.contains(self.tips.pointer.0, self.tips.pointer.1));
        !self.active || self.minimized || held || hangs
    }

    /// The part of the window with a tooltip under the mouse: what is lit there.
    fn tooltip_spot(&self) -> Option<Spot> {
        if self.adder_shown().over {
            Some(Spot::Keep)
        } else if self.scene.star_hover {
            Some(Spot::Star)
        } else if let Some(n) = self.scene.permit_hover {
            Some(Spot::Permit(n))
        } else if self.scene.site_chip_hover {
            Some(Spot::Site)
        } else if let Some(part) = self.responsive_over() {
            Some(Spot::Viewport(part))
        } else {
            self.hovered.filter(|hit| *hit != Hit::Address).map(Spot::Control)
        }
    }

    fn spot_words(&self, spot: Spot) -> Option<String> {
        let t = self.strings();
        let words = match spot {
            Spot::Site => t.site_info,
            Spot::Permit(n) => super::site_panel::kind_label(t, self.permits_here().get(n)?.0),
            Spot::Star if self.library.is_favorite(&self.tabs.active()?.url) => t.fav_is_one,
            Spot::Star => t.tip_star_add,
            Spot::Keep if self.adder_shown().kept => t.sidebar_reading_list,
            Spot::Keep => t.menu_add_reading_list,
            Spot::Viewport(part) => self.responsive_words(part),
            Spot::Control(hit) => match hit {
                Hit::Address => return None,
                // In the other layouts a card comes by the tab, with the page's picture and its name.
                Hit::Tab(_) | Hit::TabClose(_) | Hit::TabAudio(_) if self.settings().tab_layout != TabLayout::Compact => return None,
                Hit::Sidebar if self.settings().sidebar => t.tip_sidebar_hide,
                Hit::Sidebar => t.tip_sidebar_show,
                // With a group in front the capsule has its name, and this is where the profile's is.
                Hit::TabGroups => match self.profile_told() {
                    Some(name) => return Some(fill(t.tip_profile, &[&name])),
                    None => t.groups_title,
                },
                Hit::AddGroup => t.groups_add,
                Hit::Back => t.tip_back,
                Hit::Forward => t.tip_forward,
                Hit::Home => t.tip_home,
                Hit::PageMenu => t.tip_page_menu,
                Hit::AppMenu => t.tip_app_menu,
                Hit::Reload if self.tabs.active().is_some_and(|tab| tab.loading) => t.tip_stop,
                Hit::Reload => t.tip_reload,
                Hit::Share => t.tip_share,
                Hit::Downloads => t.tip_downloads,
                Hit::Extension(n) => return self.extension_tip(n),
                Hit::MoreExtensions => t.tip_extensions,
                Hit::NewTab => t.tip_new_tab,
                Hit::Overview | Hit::MoreTabs => t.tip_overview,
                Hit::Favorites => t.tip_favorites,
                Hit::FavoritesMore => t.tip_more_favorites,
                Hit::Privacy => t.tip_privacy,
                Hit::TabClose(_) => t.tip_close_tab,
                Hit::TabAudio(n) if self.tabs.all().get(n)?.muted => t.tip_unmute,
                Hit::Sound if self.tabs.active()?.muted => t.tip_unmute,
                Hit::TabAudio(_) | Hit::Sound => t.tip_mute,
                Hit::Translate => return self.translate_tip(),
                Hit::Tab(n) => return Some(self.tabs.all().get(n)?.label(t.new_tab).into_owned()),
                Hit::Favorite(n) => {
                    let favorite = self.library.favorites.get(n)?;
                    let (label, address) = (favorite.label(), display_address(&favorite.url));
                    let alone = favorite.is_folder() || address == label;
                    return Some(if alone { label } else { format!("{label}\n{address}") });
                }
            },
        };
        Some(words.to_string())
    }

    /// Draws the tooltip of what the mouse is over. Whether there is one.
    fn show_tooltip(&mut self, window: &MakoAppWindow) -> bool {
        let words = match self.tips.timing.over {
            Some(Over::Spot(spot)) => self.spot_words(spot).as_deref().and_then(page::clean),
            Some(Over::Page(_)) => match self.tips.page.as_ref().and_then(|(_, says)| says.as_ref()) {
                Some(Says::Words(words)) => Some(words.clone()),
                Some(Says::NoFile) => Some(self.strings().tip_no_file.to_string()),
                Some(Says::Nothing) | None => None,
            },
            None => None,
        };
        let Some(words) = words else {
            return false;
        };
        let pointer = self.tips.pointer;
        let (left, top) = window.client_to_screen(0.0, 0.0);
        let under = (left + pointer.0 as i32, top + pointer.1 as i32);
        let monitor = super::together::monitor_at(under).map(|(area, _)| {
            RectF::new((area.x - left) as f32, (area.y - top) as f32, area.width as f32, area.height as f32)
        });
        let room = room(RectF::new(0.0, 0.0, self.width as f32, self.height as f32), monitor, pointer);
        let (palette, still, ground) = (self.tokens_on(self.tips.layer.as_ref()), self.reduced_motion(), self.tooltip_ground());
        let placed = look::draw(&mut self.scene.text, &words, pointer, room, &palette, self.scale, &mut self.tips.pixels);
        let Some(layer) = &mut self.tips.layer else {
            return false;
        };
        layer.set_animated(!still);
        let at = placed.layer;
        let shown = layer.show_panel(at.x as i32, at.y as i32, at.width as u32, at.height as u32, &self.tips.pixels, Some(placed.glass()));
        self.tips.drawn = shown.is_ok().then_some(ground);
        shown.is_ok()
    }
}

/// Where a tooltip may be: in the window, as far as the monitor the mouse is on shows it.
fn room(window: RectF, monitor: Option<RectF>, pointer: (f32, f32)) -> RectF {
    // The mouse can be past the work area: on a page that fills the display, or beside the taskbar.
    let Some(monitor) = monitor.filter(|m| m.contains(pointer.0, pointer.1)) else {
        return window;
    };
    let (x, y) = (window.x.max(monitor.x), window.y.max(monitor.y));
    let (right, bottom) = (window.right().min(monitor.right()), window.bottom().min(monitor.bottom()));
    RectF::new(x, y, (right - x).max(0.0), (bottom - y).max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RELOAD: Option<Over> = Some(Over::Spot(Spot::Control(Hit::Reload)));
    const SHARE: Option<Over> = Some(Over::Spot(Spot::Control(Hit::Share)));

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Over the reload button since `t`, its tooltip showing.
    fn shown(t: Instant) -> Timing {
        let mut timing = Timing::new(t);
        timing.over(RELOAD, t);
        timing.tick(t + DELAY);
        assert!(timing.is_shown());
        timing
    }

    #[test]
    fn it_shows_once_the_mouse_has_rested_and_not_before() {
        let t = Instant::now();
        let mut timing = Timing::new(t);
        timing.over(RELOAD, t);
        timing.tick(t + DELAY - ms(1));
        assert!(!timing.is_shown());
        // It moves within the button: the wait begins again.
        timing.moved(t + ms(1000));
        timing.over(RELOAD, t + ms(1000));
        timing.tick(t + DELAY);
        assert!(!timing.is_shown());
        assert_eq!(timing.due(), Some(t + ms(1000) + DELAY));
        timing.tick(t + ms(1000) + DELAY);
        assert!(timing.is_shown());
        // Once it shows, moving within the button leaves it there.
        timing.moved(t + ms(3000));
        timing.over(RELOAD, t + ms(3000));
        assert!(timing.is_shown());
    }

    #[test]
    fn the_next_one_comes_sooner_right_after() {
        let t = Instant::now();
        let mut timing = shown(t);
        let left = t + ms(2000);
        timing.moved(left);
        timing.over(SHARE, left);
        assert!(!timing.is_shown(), "one at a time");
        assert_eq!(timing.due(), Some(left + NEXT));
        // Over nothing for a while, the next one waits again.
        let mut timing = shown(t);
        timing.over(None, left);
        assert_eq!(timing.due(), None);
        let back = left + WARM;
        timing.moved(back);
        timing.over(SHARE, back);
        assert_eq!(timing.due(), Some(back + DELAY));
    }

    #[test]
    fn a_press_ends_it_until_the_mouse_goes_elsewhere() {
        let t = Instant::now();
        let mut timing = shown(t);
        timing.spend();
        assert!(!timing.is_shown());
        timing.moved(t + ms(2000));
        timing.over(RELOAD, t + ms(2000));
        timing.tick(t + ms(9000));
        assert!(!timing.is_shown() && timing.due().is_none());
        // And the next is not a quick one: the press was no reading of tooltips.
        timing.over(SHARE, t + ms(9000));
        assert_eq!(timing.due(), Some(t + ms(9000) + DELAY));
        // A press before it showed keeps it from showing.
        let mut early = Timing::new(t);
        early.over(RELOAD, t);
        early.spend();
        assert_eq!(early.due(), None);
    }

    #[test]
    fn it_goes_by_itself_and_then_nothing_is_due() {
        let t = Instant::now();
        let mut timing = shown(t);
        assert_eq!(timing.due(), Some(t + DELAY + LASTS));
        timing.tick(t + DELAY + LASTS);
        assert!(!timing.is_shown());
        assert_eq!(timing.due(), None, "at rest there is no timer");
        assert_eq!(Timing::new(t).due(), None);
    }

    #[test]
    fn a_pages_counts_from_when_the_mouse_stopped() {
        let t = Instant::now();
        let mut timing = Timing::new(t);
        timing.moved(t + ms(100));
        // The engine's came half a second after, and the page took a while to answer.
        timing.over(Some(Over::Page(7)), t + ms(630));
        assert_eq!(timing.due(), Some(t + ms(100) + DELAY));
        timing.tick(t + ms(100) + DELAY);
        assert!(timing.is_shown());
        // Its next one is late by the engine's wait already: it shows as it comes.
        let left = t + ms(3000);
        timing.moved(left);
        timing.over(None, left);
        timing.moved(left + ms(80));
        timing.over(Some(Over::Page(9)), left + ms(600));
        timing.tick(left + ms(600));
        assert!(timing.is_shown());
    }

    #[test]
    fn presses_keys_and_the_wheel_end_it_and_moving_or_letting_go_do_not() {
        for msg in [0x0201, 0x0204, 0x0207, 0x020B, 0x020A, 0x020E, 0x00A1, 0x0100, 0x0104] {
            assert!(ends(msg), "{msg:#x}");
        }
        for msg in [0x0200, 0x0202, 0x0205, 0x02A3, 0x0113, 0x000F] {
            assert!(!ends(msg), "{msg:#x}");
        }
    }

    #[test]
    fn it_stays_where_both_the_window_and_the_monitor_are() {
        let window = RectF::new(0.0, 0.0, 1200.0, 800.0);
        assert_eq!(room(window, None, (5.0, 5.0)), window);
        // The monitor ends 700 pixels into the window.
        let monitor = RectF::new(-100.0, -40.0, 800.0, 600.0);
        assert_eq!(room(window, Some(monitor), (5.0, 5.0)), RectF::new(0.0, 0.0, 700.0, 560.0));
        // The mouse is on the other one, or over where the taskbar would be.
        assert_eq!(room(window, Some(monitor), (900.0, 5.0)), window);
    }
}
