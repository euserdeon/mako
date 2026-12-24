//! What the window does for the Reader: hearing whether a page can be read, saying so in the Smart
//! Search field, opening and closing it, the page's menu, and dressing the pages being read as
//! the person likes to read. The page's side is `reader.js`; how it looks is
//! [`shell_core::sonari::reader`].

use std::collections::HashMap;
use std::time::Instant;

use mako_ui::geom::RectF;
use shell_core::sonari::reader::{ReaderFont, ReaderPlace, ReaderSettings, ReaderTheme};
use shell_core::sonari::settings::site_key;

use super::menus::{self, Page, PageNow};
use super::web::{ReaderAsk, Reading};
use super::{Command, SonariApp, Surface, command_for};
use crate::app_window::{MakoAppWindow, WinModifiers, vk};

/// How long the field says that the page can be read, and how long the words take to come and to
/// go, in seconds, as in Safari.
const TOLD_FOR: f32 = 2.2;
const TOLD_FADE: f32 = 0.2;
/// A page that changed its address by itself is looked at once it has been still for this long, in
/// milliseconds: its new article comes after the address.
const SETTLES: u32 = 900;
/// A notch of the wheel.
const NOTCH: i32 = 120;

/// What the Smart Search field shows of it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Mark {
    #[default]
    None,
    /// The page can be read: how far these words are over the address.
    Told(f32),
    /// The page is being read.
    Open,
}

/// Whether the key is the Reader's in a page that stands so with it; the page keeps it otherwise.
pub(super) fn claims(reading: Reading, key: u16, mods: WinModifiers) -> bool {
    let command = command_for(key, mods);
    match reading {
        Reading::No => false,
        Reading::Can => command == Some(Command::Reader),
        Reading::Open => {
            leaves(key, mods) || matches!(command, Some(Command::Reader | Command::ZoomIn | Command::ZoomOut | Command::ActualSize))
        }
    }
}

/// Escape alone goes back to the page.
fn leaves(key: u16, mods: WinModifiers) -> bool {
    key == vk::ESCAPE && !mods.ctrl && !mods.alt && !mods.shift
}

/// Where the button of a page being read is: the start of the field, square where it meets the
/// rest.
pub(super) fn segment(field: RectF) -> RectF {
    RectF::new(field.x, field.y, (field.height * 29.0 / 34.0).round(), field.height)
}

/// How far the words are over the address `at` seconds after they began to come; none once gone.
fn told_at(at: f32) -> Option<f32> {
    (at < TOLD_FOR).then(|| {
        let t = (at / TOLD_FADE).min((TOLD_FOR - at) / TOLD_FADE).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    })
}

/// Whether two addresses are of the same page: a part of it, or what a script writes after its
/// "?", is not another article.
fn same_page(a: &str, b: &str) -> bool {
    let page = |url: &str| url.split(['?', '#']).next().unwrap_or_default().trim_end_matches('/').to_string();
    page(a) == page(b)
}

/// What a page being read was dressed with.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Dress {
    theme: ReaderTheme,
    font: ReaderFont,
    zoom: u16,
    page_zoom: f64,
    still: bool,
}

/// A page and the Reader.
#[derive(Clone, Debug, Default)]
pub(super) struct Met {
    can: bool,
    open: bool,
    /// It opened by itself, or did not, already: closed, it stays closed.
    tried: bool,
    /// Where the article was.
    url: String,
    dress: Option<Dress>,
}

/// The Reader in a window.
#[derive(Default)]
pub(super) struct Reader {
    met: HashMap<u64, Met>,
    /// The pages being read when they began to load again: they come back so.
    again: HashMap<u64, String>,
    /// The page the field speaks of, since when, and how far its words are.
    told: Option<(u64, Instant, f32)>,
    /// What the wheel turned since the last step of the zoom.
    turned: i32,
}

impl Reader {
    /// The field is saying that the page can be read.
    pub(super) fn telling(&self) -> bool {
        self.told.is_some()
    }

    /// The words come and go. True when the field is to be drawn again.
    pub(super) fn step(&mut self, now: Instant) -> bool {
        let Some((_, since, shown)) = self.told.as_mut() else {
            return false;
        };
        match told_at(now.duration_since(*since).as_secs_f32()) {
            Some(over) => std::mem::replace(shown, over) != over,
            None => {
                self.told = None;
                true
            }
        }
    }

    pub(super) fn forget_tab(&mut self, id: u64) {
        self.met.remove(&id);
        self.again.remove(&id);
        self.told.take_if(|told| told.0 == id);
    }

    /// Tab `id` goes to another window.
    pub(super) fn lift(&mut self, id: u64) -> Option<Met> {
        let met = self.met.remove(&id);
        self.forget_tab(id);
        met
    }

    pub(super) fn take_in(&mut self, id: u64, met: Met) {
        self.met.insert(id, met);
    }

    /// Every page went with the engine: those being read come back so.
    pub(super) fn engine_lost(&mut self) {
        let read = self.met.drain().filter(|(_, met)| met.open).map(|(id, met)| (id, met.url));
        self.again.extend(read);
        self.told = None;
    }

    fn is_open(&self, id: u64) -> bool {
        self.met.get(&id).is_some_and(|m| m.open)
    }
}

impl SonariApp {
    /// The tab whose page is in front, and not one of Sonari's own.
    pub(super) fn page_in_front(&self) -> Option<u64> {
        self.tabs.active_id().filter(|_| self.surface() == Surface::Web)
    }

    fn reading_now(&self) -> Option<u64> {
        self.page_in_front().filter(|&id| self.reader.is_open(id))
    }

    // ----- What the page says -----

    /// Asks page `id` whether there is an article in it, once it has been still for `after`
    /// milliseconds.
    pub(super) fn look_for_article(&self, id: u64, after: u32) {
        let there = self.tabs.get(id).is_some_and(|t| t.url.starts_with("http") || t.url.starts_with("file:"));
        if there && !self.errors.contains_key(&id) {
            self.web.reader(id, &ReaderAsk::Look(after));
        }
    }

    /// Page `id` gave its place to another, or to itself anew.
    pub(super) fn reader_page_began(&mut self, id: u64) {
        let was = self.reader.met.remove(&id).filter(|m| m.open).map(|m| m.url);
        self.reader.forget_tab(id);
        if let Some(url) = was {
            self.reader.again.insert(id, url);
        }
        self.web.set_reading(id, Reading::No);
        self.mark_chrome();
    }

    /// Page `id` is at `url` now, which it went to with nothing loaded: another article may be in it.
    pub(super) fn reader_page_moved(&mut self, id: u64, url: &str) {
        let Some(met) = self.reader.met.get_mut(&id).filter(|m| !same_page(&m.url, url)) else {
            return;
        };
        met.tried = false;
        if met.open {
            // What is being read is not what is there any more.
            self.web.reader(id, &ReaderAsk::Close { still: true });
        }
        self.look_for_article(id, SETTLES);
    }

    /// What page `id` answered.
    pub(super) fn reader_said(&mut self, id: u64, can: bool, open: bool) {
        let Some(url) = self.tabs.get(id).map(|t| t.url.clone()) else {
            return;
        };
        let met = self.reader.met.entry(id).or_default();
        let before = std::mem::replace(met, Met { can, open, tried: met.tried, url: url.clone(), dress: met.dress.filter(|_| open) });
        self.web.set_reading(id, if open { Reading::Open } else if can { Reading::Can } else { Reading::No });
        if before.open != open || before.can != can {
            self.mark_chrome();
        }
        if !can || open || before.tried {
            return;
        }
        if let Some(met) = self.reader.met.get_mut(&id) {
            met.tried = true;
        }
        let again = self.reader.again.remove(&id).is_some_and(|was| same_page(&was, &url));
        if again || self.settings().reader_for(&url) {
            self.open_reader(id, true);
        } else if self.page_in_front() == Some(id) && !self.field_focused {
            self.reader.told = Some((id, Instant::now(), 0.0));
            self.mark_chrome();
        }
    }

    // ----- Reading -----

    fn dress(&self, id: u64) -> Dress {
        let set = &self.settings().reader;
        let url = self.tabs.get(id).map_or("", |t| t.url.as_str());
        Dress {
            theme: set.theme(self.dark()),
            font: set.font,
            zoom: set.zoom,
            page_zoom: self.settings().zoom_for(url),
            still: self.reduced_motion(),
        }
    }

    fn reader_look(&self, dress: Dress, still: bool) -> String {
        let place = ReaderPlace { window: self.height as f32 / self.scale.max(0.1), page_zoom: dress.page_zoom, still };
        self.settings().reader.look(self.dark(), place)
    }

    fn open_reader(&mut self, id: u64, still: bool) {
        let dress = self.dress(id);
        self.web.reader(id, &ReaderAsk::Open(self.reader_look(dress, still || dress.still)));
        self.reader.told = None;
        if let Some(met) = self.reader.met.get_mut(&id) {
            met.dress = Some(dress);
        }
        self.mark_chrome();
    }

    /// Shows the page in front in the Reader, or goes back to it. False when it cannot be read.
    pub(super) fn toggle_reader(&mut self) -> bool {
        let Some(id) = self.page_in_front() else {
            return false;
        };
        if self.close_reader() {
            return true;
        }
        if !self.reader.met.get(&id).is_some_and(|m| m.can) {
            return false;
        }
        self.open_reader(id, false);
        true
    }

    /// Goes back from the Reader to the page in front. False when it is not being read.
    pub(super) fn close_reader(&mut self) -> bool {
        let Some(id) = self.reading_now() else {
            return false;
        };
        self.web.reader(id, &ReaderAsk::Close { still: self.reduced_motion() });
        true
    }

    /// The keys that are the Reader's alone. True when it was one.
    pub(super) fn reader_key(&mut self, key: u16, mods: WinModifiers) -> bool {
        leaves(key, mods) && self.close_reader()
    }

    /// The pages being read are dressed as the person reads now, whatever changed it: these
    /// settings, in any window, the appearance, or the page's zoom, which the Reader does not take.
    pub(super) fn sync_reader(&mut self) {
        let open: Vec<u64> = self.reader.met.iter().filter(|(_, m)| m.open).map(|(id, _)| *id).collect();
        for id in open {
            let dress = self.dress(id);
            if self.reader.met.get(&id).is_some_and(|m| m.dress != Some(dress)) {
                self.web.reader(id, &ReaderAsk::Dress(self.reader_look(dress, dress.still)));
                if let Some(met) = self.reader.met.get_mut(&id) {
                    met.dress = Some(dress);
                }
                self.mark_chrome();
            }
        }
    }

    /// The Reader's zoom goes a step up or down, or back to 100%. False when the page in front is
    /// not being read: the zoom is the page's then.
    pub(super) fn reader_zoom(&mut self, window: &mut MakoAppWindow, how: Option<bool>) -> bool {
        if self.reading_now().is_none() {
            return false;
        }
        let mut set = self.settings().reader;
        match how {
            Some(up) => set.zoom_step(up),
            None => set.zoom = 100,
        }
        self.read_with(window, set);
        true
    }

    /// Ctrl and the wheel over a page being read. False when it is the page's.
    pub(super) fn reader_turned(&mut self, window: &mut MakoAppWindow, by: i16) -> bool {
        if self.reading_now().is_none() {
            return false;
        }
        self.reader.turned += i32::from(by);
        while self.reader.turned.abs() >= NOTCH {
            let up = self.reader.turned > 0;
            self.reader.turned -= if up { NOTCH } else { -NOTCH };
            self.reader_zoom(window, Some(up));
        }
        true
    }

    fn read_with(&mut self, window: &mut MakoAppWindow, set: ReaderSettings) {
        if set != self.prefs.settings.reader {
            self.prefs.settings.reader = set;
            self.settings_changed(window);
            self.sync_reader();
        }
    }

    /// The Reader's paper, for the appearance there is now, and its letters.
    pub(super) fn read_on(&mut self, window: &mut MakoAppWindow, theme: ReaderTheme) {
        let mut set = self.settings().reader;
        set.set_theme(self.dark(), theme);
        self.read_with(window, set);
    }

    pub(super) fn read_in(&mut self, window: &mut MakoAppWindow, font: ReaderFont) {
        let set = ReaderSettings { font, ..self.settings().reader };
        self.read_with(window, set);
    }

    /// The zoom chosen in the page's menu, in hundredths: the Reader's in it, else the page's.
    pub(super) fn zoom_to(&mut self, window: &mut MakoAppWindow, percent: u16) {
        if self.reading_now().is_some() {
            let set = ReaderSettings { zoom: percent, ..self.settings().reader };
            return self.read_with(window, set);
        }
        if let Some((id, url)) = self.page_in_front().and_then(|id| Some((id, self.tabs.get(id)?.url.clone()))) {
            let zoom = f64::from(percent) / 100.0;
            self.store_zoom(&url, zoom);
            self.web.set_zoom(id, zoom);
            self.persist(window);
        }
    }

    // ----- The Smart Search field -----

    pub(super) fn reader_mark(&self) -> Mark {
        let Some(id) = self.page_in_front() else {
            return Mark::None;
        };
        if self.reader.is_open(id) {
            return Mark::Open;
        }
        match self.reader.told {
            Some((told, _, over)) if told == id && self.notice.is_none() && !self.field_focused => Mark::Told(over),
            _ => Mark::None,
        }
    }

    /// The colour beside the sheet being read, which the toolbar takes as it does a page's.
    pub(super) fn reader_back(&self) -> Option<u32> {
        self.reading_now().filter(|_| self.settings().color_in_tab_bar).map(|_| {
            let [r, g, b] = self.settings().reader.theme(self.dark()).back();
            0xFF00_0000 | u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
        })
    }

    /// The button at the start of the field was pressed: the Reader straight away while the field
    /// says that there is one, else the page's menu.
    pub(super) fn press_page_button(&mut self, window: &mut MakoAppWindow) {
        if !matches!(self.reader_mark(), Mark::Told(_)) || !self.toggle_reader() {
            self.open_page_options(window);
        }
    }

    // ----- The page's menu -----

    /// All that can be done to the page, hung from the button at the start of the field.
    pub(super) fn open_page_options(&mut self, window: &mut MakoAppWindow) {
        let Some(tab) = self.tabs.active_id() else {
            return;
        };
        self.close_popovers();
        self.blur_address();
        self.options_asked(window, tab);
    }

    /// The same, once the page said what `film` it has.
    pub(super) fn show_page_options(&mut self, film: Option<&super::media_menu::Subject>) {
        let now = self.page_now();
        let button = if now.page == Page::Open { segment(self.layout.address) } else { self.layout.page_menu };
        self.menu_below(button, menus::page_menu(self.strings(), &now, film));
    }

    fn page_now(&self) -> PageNow {
        let set = self.settings();
        let front = self.page_in_front();
        let page = match front.map(|id| self.reader.met.get(&id)) {
            None => Page::Own,
            Some(Some(m)) if m.open => Page::Open,
            Some(Some(m)) if m.can => Page::Can,
            Some(_) => Page::Plain,
        };
        let url = self.tabs.active().map_or("", |t| t.url.as_str());
        let guarded = (set.block_trackers || set.block_ads) && self.privacy.guarding && site_key(url).is_some();
        PageNow {
            page,
            paper: set.reader.theme(self.dark()),
            letters: set.reader.font,
            zoom: if page == Page::Open { i32::from(set.reader.zoom) } else { (set.zoom_for(url) * 100.0).round() as i32 },
            favorite: self.library.is_favorite(url),
            kept: self.library.in_reading_list(url),
            block: guarded.then(|| (super::privacy_ui::here(self.strings(), set), !self.trackers_let(url))),
            sidebar: set.sidebar,
            favorites_bar: set.favorites_bar,
            status_bar: set.status_bar,
            develop: set.show_develop,
            update: self.shared.updates.is_ready(),
            today: self.today(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: WinModifiers = WinModifiers { ctrl: false, shift: false, alt: false };
    const CTRL: WinModifiers = WinModifiers { ctrl: true, ..NONE };
    const BOTH: WinModifiers = WinModifiers { ctrl: true, shift: true, alt: false };
    const R: u16 = 0x52;

    #[test]
    fn a_page_keeps_its_keys_but_those_of_the_reader_where_there_is_one() {
        // Ctrl+Shift+R loads the page anew where there is nothing to read.
        assert!(!claims(Reading::No, R, BOTH));
        assert!(claims(Reading::Can, R, BOTH) && claims(Reading::Open, R, BOTH));
        for (key, mods) in [(vk::ESCAPE, NONE), (vk::OEM_PLUS, CTRL), (vk::OEM_MINUS, CTRL), (0x30, CTRL)] {
            assert!(!claims(Reading::Can, key, mods) && claims(Reading::Open, key, mods));
        }
        // What is typed goes to the page, and Escape with another key is not the Reader's.
        assert!(!claims(Reading::Open, R, NONE) && !claims(Reading::Open, vk::ESCAPE, BOTH));
    }

    #[test]
    fn the_words_come_stay_and_go() {
        assert_eq!(told_at(0.0), Some(0.0));
        assert!(told_at(0.1).is_some_and(|t| t > 0.3 && t < 0.7));
        assert_eq!(told_at(1.0), Some(1.0));
        assert!(told_at(TOLD_FOR - 0.1).is_some_and(|t| t > 0.3 && t < 0.7));
        assert_eq!(told_at(TOLD_FOR), None);
    }

    #[test]
    fn telling_ends_and_asks_for_no_more_frames() {
        let start = Instant::now();
        let mut reader = Reader { told: Some((7, start, 0.0)), ..Default::default() };
        assert!(reader.step(start + std::time::Duration::from_millis(100)));
        assert!(reader.step(start + std::time::Duration::from_millis(500)));
        // Still words are not drawn again.
        assert!(!reader.step(start + std::time::Duration::from_millis(900)));
        assert!(reader.step(start + std::time::Duration::from_secs(3)) && !reader.telling());
        assert!(!reader.step(start + std::time::Duration::from_secs(4)));
    }

    #[test]
    fn a_part_of_a_page_is_the_same_page() {
        assert!(same_page("https://a.com/x#two", "https://a.com/x"));
        assert!(same_page("https://a.com/x/?from=feed", "https://a.com/x"));
        assert!(!same_page("https://a.com/x", "https://a.com/y"));
    }

    #[test]
    fn a_tab_that_goes_takes_what_is_known_of_it() {
        let mut reader = Reader { told: Some((7, Instant::now(), 0.0)), ..Default::default() };
        reader.met.insert(7, Met { can: true, open: true, ..Default::default() });
        let met = reader.lift(7).expect("known");
        assert!(!reader.is_open(7) && !reader.telling());
        let mut other = Reader::default();
        other.take_in(7, met);
        assert!(other.is_open(7));
        other.forget_tab(7);
        assert!(!other.is_open(7));
    }

    #[test]
    fn the_button_of_a_page_being_read_is_as_wide_as_safaris() {
        let field = RectF::new(100.0, 9.0, 600.0, 34.0);
        assert_eq!(segment(field), RectF::new(100.0, 9.0, 29.0, 34.0));
    }
}
