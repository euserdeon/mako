//! The settings in a window of their own, as Safari's: one for all the windows of Sonari, as wide on
//! every section and as tall as what the section has. It is a [`SonariApp`] as the others are, whose
//! only tab is the settings. Here is what it does otherwise: its place and its size, how it goes from
//! one section's to another's, what it writes, and what it leaves to the windows that browse.

use std::time::{Duration, Instant};

use mako_chrome::TrafficLightsLayout;
use shell_core::ScreenRect;
use shell_core::i18n::fill;
use shell_core::sonari::settings::{SonariSettings, TabLayout, site_key};
use shell_core::sonari::update::ReopenWindow;
use shell_core::sonari::{OwnPage, START_URL, SonariPreferences, internal_address, is_own_page, own_page};

use super::dialog::AskKind;
use super::prefs::{Pane, PrefHit};
use super::prefs_form::{self, TALL, WIDTH};
use super::prefs_places::Place;
use super::together::{Errand, Order, monitor_at};
use super::{Command, Damage, SonariApp, win_buttons, write_atomically};
use crate::app_window::MakoAppWindow;

/// How far in from the edge the window's buttons are, and how high the bar they are in the middle of.
const LIGHTS_IN: f32 = 9.0;
const LIGHTS_BAR: f32 = 32.0;
/// How long the window takes from one section's size to another's: this, and so much for each DIP
/// between the two.
const TURN: Duration = Duration::from_millis(90);
const TURN_A_DIP: f32 = 0.000_78;
/// The least room a question has over the settings, in DIPs.
pub(super) const SHEET_ROOM: f32 = 430.0;

/// What the window of the settings has besides.
pub(super) struct PrefsWindow {
    /// The section it has the name and the size of, while it goes to another's.
    was: Pane,
    turn: Option<Turn>,
    /// Its name as Windows has it.
    title: String,
    /// The scale it was last sized for; none before it is first seen.
    sized: Option<f32>,
}

impl PrefsWindow {
    pub(super) fn new(place: &Place) -> Self {
        Self { was: place.pane(), turn: None, title: String::new(), sized: None }
    }
}

/// The window going from one height to another, in pixels.
#[derive(Clone, Copy, Debug)]
struct Turn {
    from: i32,
    to: i32,
    /// The section it goes to.
    pane: Pane,
    began: Instant,
    lasts: Duration,
}

impl Turn {
    fn new(from: i32, to: i32, pane: Pane, s: f32, now: Instant) -> Self {
        let far = (to - from).unsigned_abs() as f32 / s.max(0.1);
        Self { from, to, pane, began: now, lasts: TURN + Duration::from_secs_f32(far * TURN_A_DIP) }
    }

    /// How tall the window is at `now`, and whether it is there.
    fn at(&self, now: Instant) -> (i32, bool) {
        let t = now.duration_since(self.began).as_secs_f32() / self.lasts.as_secs_f32();
        if t >= 1.0 {
            return (self.to, true);
        }
        let eased = t * t * (3.0 - 2.0 * t);
        (self.from + ((self.to - self.from) as f32 * eased).round() as i32, false)
    }
}

/// The place in the settings `url` asks for, when it is an address of theirs: none in it is where
/// they were last.
pub(super) fn settings_asked(url: &str) -> Option<Option<Place>> {
    let inside = internal_address(url);
    match own_page(inside.as_deref().unwrap_or(url))? {
        OwnPage::Settings(section) => Some(section.and_then(Place::parse)),
        _ => None,
    }
}

/// `window` comes back without the tabs the settings had before they had a window; before its own
/// there are `pinned` others.
pub(super) fn without_settings(window: &mut ReopenWindow, pinned: usize) {
    for n in (0..window.tabs.len()).rev() {
        if settings_asked(&window.tabs[n]).is_none() {
            continue;
        }
        window.tabs.remove(n);
        if n < window.stacks.len() {
            window.stacks.remove(n);
        }
        if window.front > pinned + n {
            window.front -= 1;
        }
    }
}

/// `rect` made `width` by `height`, its top left corner staying where it is unless `area` ends
/// before it does.
fn sized(rect: ScreenRect, width: i32, height: i32, area: ScreenRect) -> ScreenRect {
    let x = rect.x.min(area.x + area.width - width).max(area.x);
    let y = rect.y.min(area.y + area.height - height).max(area.y);
    // Partly off the display by the user's own hand: it stays so sideways.
    let x = if rect.width == width { rect.x } else { x };
    ScreenRect::new(x, y, width, height)
}

/// Where the window opens: where it was left, or in the middle of the display `near` is on.
pub(super) fn opening_place(spot: Option<(i32, i32)>, near: Option<ScreenRect>, pointer: (i32, i32)) -> ScreenRect {
    let size = |area: ScreenRect, s: f32| {
        let width = ((WIDTH * s).round() as i32).min(area.width);
        (width, ((TALL * s).round() as i32).min(area.height))
    };
    // Enough of its bar has to be there to take it by.
    const HOLD: (i32, i32) = (80, 12);
    if let Some((x, y)) = spot
        && let Some((area, s)) = monitor_at((x + HOLD.0, y + HOLD.1)).filter(|(area, _)| y >= area.y)
    {
        let (width, height) = size(area, s);
        return ScreenRect::new(x, y.min(area.y + area.height - height).max(area.y), width, height);
    }
    let middle = near.map_or(pointer, |r| (r.x + r.width / 2, r.y + r.height / 2));
    let (area, s) = monitor_at(middle).or_else(|| monitor_at(pointer)).unwrap_or((ScreenRect::new(0, 0, 1280, 720), 1.0));
    let (width, height) = size(area, s);
    ScreenRect::new(area.x + (area.width - width) / 2, area.y + (area.height - height) / 3, width, height)
}

impl SonariApp {
    /// Whether this is the window of the settings.
    pub(super) fn is_settings(&self) -> bool {
        self.prefs_window.is_some()
    }

    /// Opens the settings at `place`, or where they were, in their window.
    pub(super) fn open_settings_at(&mut self, window: &MakoAppWindow, place: Option<Place>) {
        if !self.is_settings() {
            self.shared.order(Order::Settings { place, near: Some(window.window_rect()), profile: Some(self.profile.clone()) });
        } else if let Some(place) = place {
            self.go_to(place);
        }
    }

    /// Where the window's own buttons are: it is only closed, as Safari's.
    pub(super) fn prefs_lights(&self) -> TrafficLightsLayout {
        let bar = (LIGHTS_BAR * self.scale).round();
        win_buttons::place(self.prefs.settings.window_buttons, self.width as f32, bar, LIGHTS_IN, self.scale, true)
    }

    /// Whether `(x, y)` is where the window is taken by: over the sections, but for what is there.
    pub(super) fn on_prefs_bar(&self, x: f32, y: f32) -> bool {
        self.is_settings()
            && y < prefs_form::CHROME * self.scale
            && self.layout.lights.hit_button(x, y).is_none()
            && self.surfaces.prefs.as_ref().is_none_or(|(page, geom)| geom.hit_on(page, false, x, y).is_none())
    }

    /// The section the window still has the name of, and whether what it goes to is not there to be
    /// seen yet.
    pub(super) fn prefs_was(&self) -> (Pane, bool) {
        self.prefs_window.as_ref().map_or((self.pane(), false), |own| (own.was, own.turn.is_some() && own.was != self.pane()))
    }

    /// While the window goes to another section only the sections answer.
    pub(super) fn prefs_answer(&self, hit: &PrefHit) -> bool {
        matches!(hit, PrefHit::Pane(_)) || !self.prefs_was().1
    }

    pub(super) fn prefs_turning(&self) -> bool {
        self.prefs_window.as_ref().is_some_and(|own| own.turn.is_some())
    }

    /// Gives the window the size and the name of what it shows: at once the first time, on another
    /// display and with motion reduced, else going there.
    pub(super) fn fit_prefs(&mut self, window: &mut MakoAppWindow) {
        let Some(own) = &self.prefs_window else {
            return;
        };
        let (turn, now, pane) = (own.turn, Instant::now(), self.pane());
        if let Some(turn) = turn {
            let (height, there) = turn.at(now);
            self.make_tall(window, height);
            if there {
                self.end_turn();
            } else if turn.pane == pane {
                return;
            }
        }
        if self.damage != Damage::Full {
            return;
        }
        self.name_prefs(window);
        self.prefs_stale();
        let area = monitor_at(middle_of(window.window_rect())).map_or(window.window_rect(), |(area, _)| area);
        let (width, tall) = self.prefs_size(area);
        let first = self.prefs_window.as_ref().is_some_and(|own| own.sized != Some(self.scale));
        let at_once = first || self.reduced_motion() || width != self.width as i32;
        if tall == self.height as i32 && width == self.width as i32 {
            self.end_turn();
        } else if at_once {
            self.end_turn();
            self.make_tall(window, tall);
        } else if let Some(own) = self.prefs_window.as_mut() {
            own.turn = Some(Turn::new(self.height as i32, tall, pane, self.scale, now));
        }
        if let Some(own) = self.prefs_window.as_mut() {
            own.sized = Some(self.scale);
        }
    }

    fn end_turn(&mut self) {
        let pane = self.pane();
        if let Some(own) = self.prefs_window.as_mut() {
            if own.turn.take().is_some() || own.was != pane {
                self.damage.mark(Damage::Full);
            }
            own.was = pane;
        }
    }

    /// How big the window is for what it shows, on a display with `area` for windows.
    fn prefs_size(&mut self, area: ScreenRect) -> (i32, i32) {
        let page = self.prefs_page();
        let (s, t) = (self.scale, self.strings());
        let mut tall = prefs_form::wanted(&mut self.scene.text, &page, t, s);
        if let Some(n) = self.front_sheet() {
            tall = tall.max(match &self.sheets[n].ask.kind {
                AskKind::Profile(_) => super::profile_sheet::ROOM,
                _ => SHEET_ROOM,
            });
        }
        let px = |v: f32| (v * s).round() as i32;
        (px(WIDTH).min(area.width), px(tall).min(area.height))
    }

    fn make_tall(&mut self, window: &mut MakoAppWindow, height: i32) {
        let rect = window.window_rect();
        let (area, _) = monitor_at(middle_of(rect)).unwrap_or((rect, self.scale));
        let width = ((WIDTH * self.scale).round() as i32).min(area.width);
        let to = sized(rect, width, height, area);
        if to == rect {
            return;
        }
        window.move_to(to);
        let (width, height, _) = window.client_size_and_dpi();
        if (width, height) != (self.width, self.height) && width > 0 && height > 0 {
            (self.width, self.height) = (width, height);
            self.relayout();
        }
    }

    /// The window is called by the section it shows, in Windows' lists of windows.
    fn name_prefs(&mut self, window: &mut MakoAppWindow) {
        let t = self.strings();
        let title = fill(t.settings_window, &[&self.pane().label(t)]);
        if let Some(own) = self.prefs_window.as_mut().filter(|own| own.title != title) {
            window.set_title(&title);
            own.title = title;
        }
    }

    /// Writes the settings as they are here, and where the window is: nothing else in the file is
    /// this window's.
    pub(super) fn persist_prefs(&mut self, window: &MakoAppWindow) {
        let rect = window.window_rect();
        let spot = (!window.is_minimized()).then_some((rect.x, rect.y));
        let moved = spot.is_some() && self.shared.settings_spot.replace(spot) != spot;
        self.sync_pages();
        let changed = self.settings_known != self.prefs.settings;
        if moved || changed {
            let raw = std::fs::read_to_string(&self.prefs_path);
            let kept = raw.ok().and_then(|raw| SonariPreferences::from_json(&raw)).unwrap_or_else(|| self.prefs.clone());
            // The next window opens with the sidebar when the tabs were just put there.
            let aside = self.prefs.settings.tab_layout == TabLayout::Vertical && kept.settings.tab_layout != TabLayout::Vertical;
            let settings = SonariSettings { sidebar: kept.settings.sidebar || aside, ..self.prefs.settings.clone() };
            self.prefs.pinned.clone_from(&kept.pinned);
            let disk = SonariPreferences { settings, settings_spot: self.shared.settings_spot.get(), ..kept };
            if let Some(json) = disk.to_json_pretty() {
                write_atomically(&self.prefs_path, &json);
            }
            self.prefs_seen = super::file_stamp(&self.prefs_path);
            self.pages_seen.clone_from(&self.prefs.settings.start_pages);
        }
        if changed {
            self.settings_known = self.prefs.settings.clone();
            self.shared.order(Order::Follow {
                from: window.hwnd(),
                settings: Box::new(self.prefs.settings.clone()),
                pins: (self.prefs.pinned.clone(), self.prefs.other_pins.clone()),
            });
        }
        self.save_library();
    }

    /// Whether `url` is opened in another window: the settings in theirs, and all else, asked for in
    /// theirs, in one that browses.
    pub(super) fn opens_elsewhere(&mut self, window: &MakoAppWindow, url: &str) -> bool {
        match settings_asked(url) {
            Some(place) => self.open_settings_at(window, place),
            None if self.is_settings() => self.send(Errand::Page(url.to_string())),
            None => return false,
        }
        true
    }

    /// Tab `id` comes to the front with the settings in it, from when they had a tab: they open, and
    /// it is a Start Page.
    pub(super) fn settle_settings_tab(&mut self, window: &MakoAppWindow, id: u64) {
        if self.is_settings() {
            return;
        }
        let Some(place) = self.tabs.get(id).and_then(|tab| settings_asked(&tab.url)) else {
            return;
        };
        if let Some(tab) = self.tabs.get_mut(id) {
            tab.url = START_URL.to_string();
        }
        self.name_own_page(id, None);
        self.open_settings_at(window, place);
    }

    /// Does here what the settings asked for; `opened`, in a window made for it, which shows it already.
    pub(super) fn run_errand(&mut self, window: &mut MakoAppWindow, errand: Errand, opened: bool) {
        match errand {
            Errand::Page(_) | Errand::Run(Command::NewTab) | Errand::NewApp if opened => {}
            Errand::Page(url) => {
                self.open_tab(window, &url, true);
                self.after_switch(window);
            }
            Errand::Run(command) => self.run(window, command),
            Errand::Group(id) => self.show_set(window, Some(id), true),
            Errand::PrivacyReport => self.open_report(window),
            Errand::Welcome => self.open_welcome(window, super::welcome_ui::Greet::Again),
            Errand::News => self.open_welcome(window, super::welcome_ui::Greet::NewsAgain),
            Errand::NewApp => self.ask_for_app(window),
        }
    }

    /// The history was cleared in another window, all of it or from `since` on: what this one knew
    /// of it would come back with what it writes.
    pub(super) fn hear_forgotten(&mut self, since: Option<i64>) {
        match since {
            Some(since) => self.library.remove_since(since),
            None => self.library.clear_history(),
        }
        self.history_selected.clear();
        self.sync_library();
        self.clear_privacy(since);
        self.damage.mark(Damage::Full);
    }

    /// The pages of `site` open here start again.
    pub(super) fn reload_site(&self, site: &str) {
        for tab in self.tabs.all().iter().filter(|tab| site_key(&tab.url).as_deref() == Some(site)) {
            self.web.reload(tab.id);
        }
    }

    /// What was answered this time by a page about its site gives way to what was chosen for it since
    /// `before`.
    pub(super) fn forget_answers(&mut self, before: &SonariSettings) {
        for tab in self.tabs.all() {
            let (Some(told), Some(site)) = (self.told.get_mut(&tab.id), site_key(&tab.url)) else {
                continue;
            };
            let own = |set: &SonariSettings, kind| set.sites.get(&site).and_then(|own| own.permission(kind));
            told.retain(|&(kind, _)| own(before, kind) == own(&self.prefs.settings, kind));
        }
    }

    /// Has a window that browses do `errand`, a new one when there is none.
    pub(super) fn send(&self, errand: Errand) {
        self.shared.order(Order::Elsewhere(errand));
    }

    /// What a key asks of the settings' window: what is about pages is done in one that has them.
    pub(super) fn run_in_prefs(&mut self, window: &mut MakoAppWindow, command: Command) {
        self.commit_field(window);
        match command {
            Command::CloseTab => self.leave(window),
            Command::NextTab | Command::PreviousTab => self.next_pane(command == Command::NextTab),
            Command::Back | Command::Forward => drop(self.prefs_step(command == Command::Forward)),
            Command::Find => self.search_own_page(window),
            Command::NewWindow => self.open_window(false),
            Command::NewPrivateWindow => self.open_window(true),
            Command::NewTab | Command::ReopenTab | Command::ShowFavorites | Command::ShowHistory | Command::ShowDownloads | Command::OpenHistory => self.send(Errand::Run(command)),
            _ => {}
        }
    }

    fn next_pane(&mut self, on: bool) {
        let at = Pane::ALL.iter().position(|&pane| pane == self.pane()).unwrap_or(0);
        let to = if on { at + 1 } else { at + Pane::ALL.len() - 1 } % Pane::ALL.len();
        self.set_pane(Pane::ALL[to]);
    }

    /// The address of the page in front, for the windows that browse, and a mark of all their
    /// addresses: another one says that they changed.
    pub(super) fn pages_mark(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.tabs.active_id().hash(&mut hasher);
        for tab in self.tabs.all() {
            tab.url.hash(&mut hasher);
        }
        hasher.finish()
    }

    /// The sites of its tabs, and the address of the page in front when the homepage can be it.
    pub(super) fn pages_open(&self) -> (Vec<String>, Option<String>) {
        let front = self.tabs.active().map(|tab| &tab.url).filter(|url| !is_own_page(url) && url.starts_with("http"));
        (self.tabs.all().iter().filter_map(|tab| site_key(&tab.url)).collect(), front.cloned())
    }

    /// The pages open in the other windows are others now.
    pub(super) fn pages_changed(&mut self) {
        self.about.page_open = self.shared.front_page.borrow().is_some();
        self.prefs_changed();
        self.damage.mark(Damage::Full);
    }
}

fn middle_of(rect: ScreenRect) -> (i32, i32) {
    (rect.x + rect.width / 2, rect.y + rect.height / 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_goes_to_the_other_height_and_is_still() {
        let began = Instant::now();
        let turn = Turn::new(509, 232, Pane::Passwords, 1.0, began);
        assert_eq!(turn.at(began), (509, false));
        // As measured on the Mac: 90 ms, and 0.78 ms for each point.
        assert!((turn.lasts.as_secs_f32() - 0.306).abs() < 0.001, "{:?}", turn.lasts);
        let half = turn.at(began + turn.lasts / 2).0;
        assert!((half - 370).abs() <= 1, "{half}");
        assert_eq!(turn.at(began + turn.lasts), (232, true));
        assert_eq!(turn.at(began + Duration::from_secs(9)), (232, true));
        // Twice as many pixels for the same size take as long.
        let twice = Turn::new(1018, 464, Pane::Passwords, 2.0, began);
        assert_eq!(twice.lasts, turn.lasts);
    }

    #[test]
    fn it_grows_down_from_its_corner_and_stays_on_the_display() {
        let area = ScreenRect::new(0, 0, 1920, 1040);
        let at = ScreenRect::new(400, 300, 973, 343);
        assert_eq!(sized(at, 973, 600, area), ScreenRect::new(400, 300, 973, 600));
        let low = ScreenRect::new(400, 700, 973, 237);
        assert_eq!(sized(low, 973, 600, area), ScreenRect::new(400, 440, 973, 600), "up, when there is no room under it");
        let aside = ScreenRect::new(1500, 300, 973, 343);
        assert_eq!(sized(aside, 973, 600, area).x, 1500, "where the user left it");
        assert_eq!(sized(at, 1946, 1040, area), ScreenRect::new(0, 0, 1946, 1040));
    }

    #[test]
    fn a_window_comes_back_without_the_settings_it_had_in_tabs() {
        use shell_core::sonari::drops::StackMark;
        let tabs = ["https://a.test/", "mako://settings", "https://b.test/", "mako://settings/tabs"];
        let kept = |front| {
            let mut window = ReopenWindow { tabs: tabs.map(String::from).to_vec(), stacks: vec![StackMark::Auto; 4], front, ..ReopenWindow::default() };
            without_settings(&mut window, 1);
            assert_eq!(window.tabs, ["https://a.test/", "https://b.test/"]);
            assert_eq!(window.stacks.len(), 2);
            window.front
        };
        assert_eq!(kept(0), 0, "the pinned one");
        assert_eq!(kept(1), 1);
        assert_eq!(kept(3), 2, "the second page, after one that went");
    }

    #[test]
    fn only_the_settings_addresses_open_them() {
        assert_eq!(settings_asked("mako://settings"), Some(None));
        assert_eq!(settings_asked("chrome://settings"), Some(None));
        assert_eq!(settings_asked("mako://settings/privacy"), Some(Some(Place::Pane(Pane::Privacy))));
        assert_eq!(settings_asked("chrome://extensions"), Some(Some(Place::Pane(Pane::Extensions))));
        assert_eq!(settings_asked("https://example.com/settings"), None);
        assert_eq!(settings_asked("mako://history"), None);
    }
}
