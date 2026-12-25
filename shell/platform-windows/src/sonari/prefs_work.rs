//! The settings at work: going from a place to another and back, what the lists' lines and buttons
//! do, taking entries away and putting them back, and the keyboard over all of the page.
//! What each place has is in `prefs_lists.rs`; how a page looks is in `prefs_form.rs`, a list in
//! `prefs_list.rs`; what a click on a control does is in `prefs_press.rs`.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use mako_ui::widgets::text_field::TextField;
use shell_ui::WebIcon;
use shell_core::i18n::{counted, fill};
use shell_core::sonari::profiles;
use shell_core::SonariStrings;
use shell_core::sonari::autofill::{Entry as Typed, Login};
use shell_core::sonari::library::Library;
use shell_core::sonari::settings::{CustomEngine, QuickSite, SiteSettings};
use shell_core::sonari::site_list::{Topic, typed_site, visits_by_site};
use tidal_glass::math::{Spring1D, SpringParams};

use super::dialog::{Answer, Ask, AskKind};
use super::glide::Scrolls;
use super::menus::{Action, Builder, PendingMenu};
use super::prefs::{self, AppKey, Control, Key, Pane, PrefHit};
use super::prefs_form::{self, PrefsGeom, Shape};
use super::prefs_list::{ListHit, ListState, Mark, Opens};
use super::prefs_lists::{self, AllData, Facts, Page, SiteData};
use super::prefs_places::{Kept, Left, Place, Step, Steps};
use super::site_data::SiteAsk;
use super::together::{Errand, Order};
use super::{Damage, OwnPage, SonariApp, Surface, is_own_page, own_page};
use crate::app_window::{MakoAppWindow, WinModifiers, vk};

/// How far beside its place a page comes in from, in DIPs.
const SLIDE: f32 = 36.0;
const SLIDE_SPRING: SpringParams = SpringParams { stiffness: 480.0, damping: 44.0 };
/// How far the arrows scroll a page with nothing to go along, in DIPs.
const LINE_SCROLL: f32 = 60.0;

/// What can be put back as it was, until another change or another page.
enum Undo {
    /// Sites, with all they had of their own.
    Sites(Vec<(String, SiteSettings)>),
    Engines(Vec<CustomEngine>, Option<usize>),
    Quick(Vec<QuickSite>),
    Kept { logins: Vec<Login>, entries: Vec<Typed>, never: Vec<String> },
}

/// Where the settings are and what is being done there.
pub(super) struct PrefsNav {
    pub place: Place,
    pub steps: Steps,
    pub state: ListState,
    /// What the keyboard goes on from, and whether it was used to get there: only then has it a
    /// ring.
    focus: Option<PrefHit>,
    ring: bool,
    /// What the button went down on: only there does letting go of it do something. And whether it
    /// was the second click there.
    pub pressed: Option<PrefHit>,
    pub double: bool,
    page: Option<Rc<Page>>,
    visits: HashMap<String, (u32, i64)>,
    data: SiteData,
    all_data: AllData,
    /// How many sites are still to say that what they kept is gone.
    emptying: usize,
    undo: Option<Undo>,
    said: Option<String>,
    slide: Spring1D,
    /// The page listed beside the one shown is to be seen there, once there is room for it.
    side_due: bool,
    /// The profile the settings are about, while the extensions of another one are shown.
    home: Option<String>,
}

impl Default for PrefsNav {
    fn default() -> Self {
        Self {
            place: Place::default(),
            steps: Steps::default(),
            state: ListState::default(),
            focus: None,
            ring: false,
            pressed: None,
            double: false,
            page: None,
            visits: HashMap::new(),
            data: SiteData::Unknown,
            all_data: AllData::Unknown,
            emptying: 0,
            undo: None,
            said: None,
            slide: Spring1D::new(0.0),
            side_due: true,
            home: None,
        }
    }
}

impl PrefsNav {
    pub(super) fn moving(&self) -> bool {
        !self.slide.is_settled() || self.state.moving()
    }

    pub(super) fn focus(&self) -> Option<PrefHit> {
        self.focus.filter(|_| self.ring)
    }

    pub(super) fn said(&self) -> Option<&str> {
        self.said.as_deref()
    }

    /// How much of the page coming in is still covered.
    pub(super) fn veil(&self) -> f32 {
        (self.slide.value.abs() / SLIDE).min(1.0) * 0.85
    }

    /// Nothing of the page has the keyboard any longer.
    pub(super) fn leave_fields(&mut self) {
        self.state.search_focused = false;
        self.state.add_focused = false;
    }

    fn put(&mut self, focus: PrefHit) {
        self.focus = Some(focus);
        self.ring = true;
        self.state.search_focused = focus == PrefHit::List(ListHit::Search);
        self.state.add_focused = focus == PrefHit::List(ListHit::AddField);
    }

    /// The keyboard goes on from `focus`, where a click was: it has no ring.
    pub(super) fn rest_on(&mut self, focus: PrefHit) {
        (self.focus, self.ring) = (Some(focus), false);
    }

    /// How the place shown is being looked at, for it to be found the same coming back.
    fn left(&self) -> Left {
        let entries = self.page.as_ref().and_then(|page| page.list.as_ref()).map(|list| &list.entries);
        let (focus, line) = match self.focus {
            Some(PrefHit::List(ListHit::Line(n))) => (None, entries.and_then(|entries| entries.get(n)).map(|entry| entry.id.clone())),
            Some(on @ (PrefHit::Page(_) | PrefHit::Control(_))) => (Some(on), None),
            _ => (None, None),
        };
        Left { search: self.state.search.text().to_string(), order: self.state.order, show: self.state.show, focus, line }
    }

    /// The change just made is the last word: what was taken away before it stays away.
    fn settle(&mut self) {
        self.undo = None;
        self.said = None;
    }
}

/// Whether to remove what cannot be put back as it was.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RemoveAsk {
    pub what: Gone,
    pub ids: Vec<String>,
    /// The first one's name.
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Gone {
    /// Extensions, with what they keep.
    Extensions,
    /// All that sites keep on this PC.
    Data,
    /// A profile, with all that is its own; and the last one there is beside the first, with which
    /// profiles are over.
    Profile,
    LastProfile,
    /// An app, and what it keeps on this PC; whether its login is its `own` and goes with it.
    App { own: bool },
    AppData { own: bool },
}

impl RemoveAsk {
    /// Its title, its message and its main button.
    pub(super) fn words(&self, t: &SonariStrings) -> (String, String, &'static str) {
        let one = self.ids.len() == 1;
        let named = |one_is: &str, many: &str| if one { fill(one_is, &[&self.name]) } else { fill(many, &[&self.ids.len()]) };
        match self.what {
            Gone::Extensions => (named(t.ext_remove_title, t.ext_remove_many), t.ext_remove_message.to_string(), t.ext_remove),
            Gone::Data => (named(t.data_remove_title, t.data_remove_many), t.data_remove_message.to_string(), t.menu_remove),
            Gone::Profile => (fill(t.profile_delete_title, &[&self.name]), t.profile_delete_message.to_string(), t.profile_delete),
            Gone::LastProfile => (fill(t.profile_delete_title, &[&self.name]), format!("{} {}", t.profile_delete_message, t.profile_delete_last), t.profile_delete_stop),
            Gone::App { own } => (fill(t.apps_remove_ask, &[&self.name]), if own { t.apps_remove_own } else { t.apps_remove_shared }.to_string(), t.apps_remove_button),
            Gone::AppData { own } => (fill(t.apps_clear_ask, &[&self.name]), if own { t.apps_clear_own } else { t.apps_clear_shared }.to_string(), t.apps_clear_button),
        }
    }
}

/// What the menu of a line does to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LineAct {
    Open,
    Choose,
    Remove,
}

/// The address of `site`; one on this PC or named by its number has no certificate, as a rule.
fn site_url(site: &str) -> String {
    let host = site.rsplit_once(':').map_or(site, |(host, _)| host);
    let plain = host == "localhost" || host.ends_with(".localhost") || host.starts_with('[') || host.parse::<std::net::Ipv4Addr>().is_ok();
    format!("{}://{site}/", if plain { "http" } else { "https" })
}

/// The line after (or before) `now` among `lines`, or the first when it is none of them.
fn beside(lines: &[usize], now: Option<usize>, by: isize) -> Option<usize> {
    let last = lines.len().checked_sub(1)?;
    let at = now.and_then(|n| lines.iter().position(|&line| line == n));
    let to = at.map_or(0, |at| at.saturating_add_signed(by).min(last));
    lines.get(to).copied()
}

// Where it is.
impl SonariApp {
    pub(super) fn pane(&self) -> Pane {
        self.prefs_nav.place.pane()
    }

    fn step_now(&self) -> Step {
        Step { place: self.prefs_nav.place.clone(), scroll: self.prefs_scroll, query: self.prefs_search.text().to_string(), left: self.prefs_nav.left() }
    }

    /// `place`, or what there is instead of it: the section of the profiles has a page for each once
    /// there are several, and one may be gone.
    pub(super) fn settled(&self, place: Place) -> Place {
        let all = &self.prefs.settings.profiles;
        let first = || Place::Profile(profiles::FIRST.to_string());
        let place = match place {
            Place::App(id) if self.shared.common.apps.get(&id).is_none() => Place::Pane(Pane::Apps),
            other => other,
        };
        match place {
            Place::Pane(Pane::Apps) => self.shared.common.apps.all().first().map_or(place, |app| Place::App(app.id.clone())),
            Place::Profile(_) | Place::ProfileExtensions(_) if !all.several() => Place::Pane(Pane::Profiles),
            Place::Pane(Pane::Profiles) if all.several() => first(),
            Place::Profile(id) | Place::ProfileExtensions(id) if all.get(&id).is_none() => first(),
            other => other,
        }
    }

    /// Goes to `place`, chosen on the page: Back returns to where it was.
    pub(super) fn go_to(&mut self, place: Place) {
        let place = self.settled(place);
        let query = self.prefs_search.text().to_string();
        if query.is_empty() && place == self.prefs_nav.place {
            return;
        }
        let step = self.step_now();
        self.prefs_nav.steps.on_tab(self.tabs.active_id());
        self.prefs_nav.steps.leave(step);
        // From one beside the page to another, the list of them stays where it is.
        let beside = place.pane() == self.pane() && self.prefs_nav.place.up().is_none() && place.up().is_none();
        self.prefs_search = TextField::new("", 200);
        self.prefs_search_focused = false;
        let inside = if place.up().is_some() { 1.0 } else { 0.0 };
        self.enter(place, 0.0, inside);
        self.prefs_nav.side_due = !beside;
        // From the search of the settings to a list with some of it: it goes on there.
        if !query.is_empty() && inside > 0.0 {
            self.prefs_nav.state.search = TextField::new(&query, 200);
            self.prefs_nav.page = None;
            if self.prefs_page().list.as_ref().is_none_or(|list| list.lines().next().is_none()) {
                self.prefs_nav.state.search = TextField::new("", 200);
                self.prefs_nav.page = None;
            }
        }
    }

    /// Shows `place`, and says so in the address. It comes in from the side `from` tells: from the
    /// right going in or on, from the left coming back.
    pub(super) fn enter(&mut self, place: Place, scroll: f32, from: f32) {
        self.stop_calls();
        let place = self.settled(place);
        let other = place.pane() != self.pane();
        let nav = &mut self.prefs_nav;
        nav.place = place;
        nav.state = ListState::default();
        (nav.focus, nav.pressed, nav.page) = (None, None, None);
        nav.settle();
        self.pref_field = None;
        self.pref_hover = None;
        self.glide.stop();
        self.prefs_scroll = scroll;
        if other {
            self.prefs_side_scroll = 0.0;
        }
        self.prefs_nav.side_due = true;
        let slide = if self.reduced_motion() { 0.0 } else { from * SLIDE };
        self.prefs_nav.slide = Spring1D::new(slide);
        self.prefs_nav.slide.set_target(0.0);
        self.turn_to_place();
        if other {
            self.entered_pane(self.pane());
        }
        self.read_place();
        let address = self.prefs_nav.place.address();
        if let Some(id) = self.tabs.active_id()
            && let Some(tab) = self.tabs.get_mut(id)
            && matches!(own_page(&tab.url), Some(OwnPage::Settings(_)))
        {
            tab.url = address;
        }
        self.mark_chrome();
        self.damage.mark(Damage::Full);
    }

    /// The extensions of a profile are those the engine has for it: the window is about that one while
    /// they are shown, and the page of one of them, and then about the one it was about before. Nothing
    /// else that is done here ever goes to a profile that was only looked at.
    fn turn_to_place(&mut self) {
        match self.prefs_nav.place.clone() {
            Place::ProfileExtensions(id) => {
                let was = self.profile.clone();
                self.prefs_nav.home.get_or_insert(was);
                self.turn_to_profile(&id);
            }
            Place::Extension(_) => {}
            _ => {
                if let Some(home) = self.prefs_nav.home.take() {
                    self.turn_to_profile(&home);
                }
            }
        }
    }

    /// The settings were asked for from a window of `profile`: they are about that one.
    pub(super) fn settings_of(&mut self, profile: &str) {
        match &mut self.prefs_nav.home {
            Some(home) => *home = profile.to_string(),
            None => self.turn_to_profile(profile),
        }
    }

    /// Reads what the place shows that is not in the settings.
    fn read_place(&mut self) {
        self.prefs_nav.data = SiteData::Unknown;
        match &self.prefs_nav.place {
            Place::Sites | Place::Topic(_) => self.prefs_nav.visits = visits_by_site(&self.library.history),
            Place::Pane(Pane::AutoFill) | Place::Kept(_) => self.forms.refresh(),
            Place::Data => self.ask_all_data(),
            Place::Profile(_) => {
                self.about.first_folders = if self.profile == profiles::FIRST {
                    folder_names(&self.library)
                } else {
                    super::profile_work::first_library().as_ref().map(folder_names).unwrap_or_default()
                };
            }
            Place::Site(site) => {
                let site = site.clone();
                self.ask_site_keeps(&site);
            }
            _ => {}
        }
    }

    /// Shows settings section `pane`, and says so in the address.
    pub(super) fn set_pane(&mut self, pane: Pane) {
        self.go_to(Place::of(pane));
    }

    /// The place an address of the settings names.
    pub(super) fn sync_pane_from_url(&mut self) {
        let Some(OwnPage::Settings(section)) = self.tabs.active().and_then(|t| own_page(&t.url)) else {
            return;
        };
        let place = self.settled(section.and_then(Place::parse).unwrap_or_else(|| self.prefs_nav.place.clone()));
        let same = self.prefs_nav.steps.on_tab(self.tabs.active_id());
        if place != self.prefs_nav.place {
            let step = self.step_now();
            if same {
                self.prefs_nav.steps.leave(step);
            }
            self.enter(place, 0.0, 0.0);
        } else {
            self.read_place();
        }
    }

    /// Out of a page, to the section or the list it is part of; how far down that was comes back
    /// when it is where the page was opened from.
    pub(super) fn prefs_up(&mut self) {
        let Some(up) = self.prefs_nav.place.up() else {
            return;
        };
        if self.prefs_nav.steps.is_out_of(&self.prefs_nav.place) {
            self.prefs_step(false);
        } else {
            let step = self.step_now();
            self.prefs_nav.steps.leave(step);
            self.enter(up, 0.0, -1.0);
        }
    }

    /// Back or Forward among the places seen in the settings. False when there is none.
    pub(super) fn prefs_step(&mut self, forward: bool) -> bool {
        if self.surface() != Surface::Settings {
            return false;
        }
        self.prefs_nav.steps.on_tab(self.tabs.active_id());
        let now = self.step_now();
        let (extensions, profiles, apps) = (&self.about.extensions, &self.prefs.settings.profiles, &self.shared.common.apps);
        let there = |place: &Place| match place {
            Place::Extension(id) => extensions.iter().any(|ext| ext.id == *id),
            Place::Profile(id) | Place::ProfileExtensions(id) => profiles.several() && profiles.get(id).is_some(),
            Place::App(id) => apps.get(id).is_some(),
            _ => true,
        };
        let Some(step) = self.prefs_nav.steps.step(now, forward, there) else {
            return false;
        };
        self.prefs_search = TextField::new(&step.query, 200);
        self.prefs_search_focused = false;
        self.enter(step.place, step.scroll, if forward { 1.0 } else { -1.0 });
        let state = &mut self.prefs_nav.state;
        state.search = TextField::new(&step.left.search, 200);
        (state.order, state.show) = (step.left.order, step.left.show);
        self.prefs_nav.page = None;
        // The keyboard goes on from where it was, when that is still there.
        let page = self.prefs_page();
        let line = step.left.line.and_then(|id| page.list.as_ref()?.listed(&id)).map(|n| PrefHit::List(ListHit::Line(n)));
        self.prefs_nav.focus = line.or(step.left.focus);
        true
    }
}

// What it shows.
impl SonariApp {
    /// The page as it is now, made again only once something changed.
    pub(super) fn prefs_page(&mut self) -> Rc<Page> {
        if let Some(page) = &self.prefs_nav.page {
            return Rc::clone(page);
        }
        // A profile that shares the first one's Favorites chooses among the folders of those.
        let profile = self.prefs.settings.profiles.get(&self.profile);
        let theirs = profile.filter(|profile| profile.shares_favorites && profile.id != profiles::FIRST).and_then(|_| super::profile_work::first_library());
        self.about.folders = folder_names(theirs.as_ref().unwrap_or(&self.library));
        self.about.start_folder = profile.map_or(0, |profile| profile.start_folder);
        self.about.reader = self.reader();
        self.about.packs = self.web.packs().known();
        let open = self.shared.open_sites.borrow().iter().cloned().collect();
        self.read_apps();
        let facts = Facts {
            set: &self.prefs.settings,
            t: self.strings(),
            about: &self.about,
            kept: &self.forms.store,
            visits: &self.prefs_nav.visits,
            open: &open,
            data: self.prefs_nav.data,
            all_data: &self.prefs_nav.all_data,
            restored: matches!(self.prefs_nav.undo, Some(Undo::Sites(_))),
            whose: self.whose(),
        };
        let mut page = match self.prefs_search.text() {
            query if !query.trim().is_empty() => prefs_lists::found(query, &facts),
            _ => prefs_lists::page(&self.prefs_nav.place, &facts),
        };
        if let Some(list) = &mut page.list {
            list.arrange(&self.prefs_nav.state);
        }
        if let Some(PrefHit::Control(key)) = self.prefs_nav.focus
            && let Some(next) = page.instead_of(key)
        {
            self.prefs_nav.focus = Some(PrefHit::Control(next));
        }
        let page = Rc::new(page);
        self.prefs_nav.page = Some(Rc::clone(&page));
        page
    }

    /// The settings were changed here: the page is made again when it is next looked at.
    pub(super) fn prefs_changed(&mut self) {
        self.prefs_nav.page = None;
    }

    /// Something the page shows may have changed: it is made again.
    pub(super) fn prefs_stale(&mut self) {
        let Some(old) = self.prefs_nav.page.take() else {
            return;
        };
        // What is held or open goes by its line's place in the list: it must not become another's.
        let page = self.prefs_page();
        let known = |page: &Page, n: usize| page.list.as_ref().and_then(|list| list.entries.get(n)).map(|entry| entry.id.clone());
        let moved = |hit: Option<PrefHit>| match hit {
            Some(PrefHit::Control(Key::Line(n)) | PrefHit::List(ListHit::Line(n) | ListHit::Check(n) | ListHit::Drop(n) | ListHit::Open(n))) => known(&old, n) != known(&page, n),
            _ => false,
        };
        if moved(self.prefs_nav.pressed) {
            self.prefs_nav.pressed = None;
        }
        if moved(self.prefs_nav.focus) {
            self.prefs_nav.focus = None;
        }
        if moved(self.pref_hover) {
            self.pref_hover = None;
        }
    }

    pub(super) fn prefs_geom(&mut self, page: &Page) -> PrefsGeom {
        let s = self.scale;
        let t = self.strings();
        let nav = &self.prefs_nav;
        let looks = !self.prefs_search.is_empty();
        let shape = Shape {
            scroll: self.prefs_scroll,
            side_scroll: self.prefs_side_scroll,
            inside: !looks && nav.place.up().is_some(),
            searching: looks || self.prefs_search_focused,
            state: &nav.state,
            undo: nav.undo.is_some(),
            end: super::win_buttons::room(self.prefs.settings.window_buttons, true),
        };
        let mut geom = prefs_form::lay_out(&mut self.scene.text, self.layout.page, s, page, &shape, t);
        let slide = self.prefs_nav.slide.value;
        if slide != 0.0 {
            geom.slide((slide * s).round());
        }
        geom
    }

    /// The page and its places for a repaint, with the icons of the sites it shows. While things
    /// only move (`moved`), what they show is the same.
    pub(super) fn prefs_surface(&mut self, moved: bool) -> (Rc<Page>, PrefsGeom) {
        if !moved {
            self.prefs_stale();
        }
        let page = self.prefs_page();
        self.ask_own_icon(&page.groups);
        let mut geom = self.prefs_geom(&page);
        // What went from it left it shorter than how far down it was.
        let mut beside = self.prefs_side_scroll;
        if self.prefs_nav.side_due && !self.prefs_was().1 {
            self.prefs_nav.side_due = false;
            if let Some(n) = page.side.as_ref().and_then(|side| side.chosen) {
                beside += geom.side_reveal(n);
            }
        }
        let now = (self.prefs_scroll.min(geom.most()), beside.clamp(0.0, geom.side_most()));
        if now != (self.prefs_scroll, self.prefs_side_scroll) {
            (self.prefs_scroll, self.prefs_side_scroll) = now;
            geom = self.prefs_geom(&page);
        }
        let shown = geom.list.iter().flat_map(|g| &g.lines).filter_map(|(n, _)| page.list.as_ref()?.entries.get(*n));
        let marks = shown.map(|entry| &entry.mark).chain(&page.mark);
        for mark in marks {
            if let Mark::Site(site) = mark {
                self.seek_icon(&site_url(site));
            }
        }
        (page, geom)
    }

    pub(super) fn step_prefs(&mut self, dt: f32) {
        if self.surface() != Surface::Settings {
            self.prefs_nav.slide = Spring1D::new(0.0);
            self.prefs_nav.state.rest();
            return;
        }
        self.prefs_nav.slide.step(dt, SLIDE_SPRING);
        self.prefs_nav.state.step(dt);
        self.damage.mark(if self.prefs_nav.moving() { Damage::Slide } else { Damage::Full });
    }

    /// The pages open now follow the zoom their sites were given, in every window.
    pub(super) fn follow_zooms(&self) {
        for tab in self.tabs.all().iter().filter(|tab| !is_own_page(&tab.url)) {
            self.web.set_zoom(tab.id, self.prefs.settings.zoom_for(&tab.url));
        }
    }

    /// Asks what `site` keeps on this PC.
    fn ask_site_keeps(&mut self, site: &str) {
        if self.web.ask_site(SiteAsk::Count(site.to_string())) {
            self.prefs_nav.data = SiteData::Counting;
        }
    }

    /// What `site` keeps was counted.
    pub(super) fn site_keeps(&mut self, site: &str, cookies: usize, bytes: u64) {
        if self.prefs_nav.place == Place::Site(site.to_string()) {
            self.prefs_nav.data = SiteData::Known { cookies, bytes };
            self.damage.mark(Damage::Full);
        }
    }

    /// What `site` kept is gone: its pages, open in the other windows, start again without it.
    pub(super) fn site_emptied(&mut self, site: &str) {
        self.shared.order(Order::Emptied { profile: self.profile.clone(), site: site.to_string() });
        self.prefs_nav.emptying = self.prefs_nav.emptying.saturating_sub(1);
        // Counted again, for what could not go to be told too.
        if self.prefs_nav.place == Place::Site(site.to_string()) {
            self.ask_site_keeps(site);
            self.damage.mark(Damage::Full);
        } else if self.prefs_nav.place == Place::Data && self.prefs_nav.emptying == 0 {
            self.ask_all_data();
        }
    }

    /// Asks which sites keep something on this PC. What was known of it shows until they are told.
    /// What the sites kept is asked for again, in another profile.
    pub(super) fn forget_all_data(&mut self) {
        self.prefs_nav.all_data = AllData::Unknown;
        if matches!(self.prefs_nav.place, Place::Data) {
            self.ask_all_data();
        }
    }

    fn ask_all_data(&mut self) {
        if self.web.ask_site(SiteAsk::Every) && self.prefs_nav.all_data == AllData::Unknown {
            self.prefs_nav.all_data = AllData::Counting;
        }
    }

    /// The sites that keep something on this PC, each with how many cookies.
    pub(super) fn every_site_keeps(&mut self, mut sites: Vec<(String, usize)>) {
        sites.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        self.prefs_nav.all_data = AllData::Known(sites);
        if self.prefs_nav.place == Place::Data {
            self.damage.mark(Damage::Full);
        }
    }

    /// Clears what `sites` keep on this PC.
    fn empty_sites(&mut self, sites: &[String]) {
        for site in sites {
            if self.web.ask_site(SiteAsk::Empty(site.clone())) {
                self.prefs_nav.emptying += 1;
            }
        }
        if let AllData::Known(known) = &mut self.prefs_nav.all_data {
            known.retain(|(site, _)| !sites.contains(site));
        }
        self.damage.mark(Damage::Full);
    }
}

// What is done there.
impl SonariApp {
    /// Changes `site`'s settings, as it was chosen here.
    fn change_site(&mut self, site: &str, change: impl FnOnce(&mut SiteSettings)) {
        self.prefs_nav.settle();
        self.prefs.settings.edit_site(&site_url(site), change);
    }

    /// Takes choice `index` of `key`. True when it changed the settings, and
    /// not only how a list is shown.
    pub(super) fn choose_pref(&mut self, key: Key, index: usize) -> bool {
        let page = self.prefs_page();
        let list = page.list.as_ref();
        match key {
            Key::ListOrder | Key::ListShow => {
                if let Some(list) = list {
                    if let Some(&order) = list.orders.get(index).filter(|_| key == Key::ListOrder) {
                        self.prefs_nav.state.order = order;
                    }
                    if let Some((show, _)) = list.shows.get(index).filter(|_| key == Key::ListShow) {
                        self.prefs_nav.state.show = *show;
                    }
                }
                self.damage.mark(Damage::Full);
                return false;
            }
            Key::Line(n) => {
                let (Some(entry), Place::Topic(topic)) = (list.and_then(|list| list.entries.get(n)), self.prefs_nav.place.clone()) else {
                    return false;
                };
                let all = self.prefs.settings.profiles.clone();
                self.change_site(&entry.id, |own| prefs_lists::choose(own, topic, Some(index), &all));
            }
            Key::Own(topic) => {
                let Place::Site(site) = self.prefs_nav.place.clone() else {
                    return false;
                };
                let all = self.prefs.settings.profiles.clone();
                // What a site with none of its own does is one of the choices of these, and not before them.
                let index = if matches!(topic, Topic::Profile | Topic::Translation) { Some(index) } else { index.checked_sub(1) };
                self.change_site(&site, |own| prefs_lists::choose(own, topic, index, &all));
            }
            Key::ProfileSymbol | Key::ProfileTint | Key::ProfileFavorites | Key::ProfileWindows | Key::ProfileTabs => {
                let Some(profile) = self.profile_shown().and_then(|id| self.prefs.settings.profiles.get_mut(&id)) else {
                    return false;
                };
                match key {
                    Key::ProfileSymbol => profile.symbol = profiles::Symbol::ALL.get(index).copied().unwrap_or(profile.symbol),
                    Key::ProfileTint => profile.tint = profiles::Tint::ALL.get(index).copied().unwrap_or(profile.tint),
                    Key::ProfileFavorites => prefs_lists::choose_favorites(profile, index, &self.about.first_folders),
                    // The first choice is what is said in General.
                    _ => {
                        let page = index.checked_sub(1).and_then(|n| prefs::NEW_PAGES.get(n)).copied();
                        if key == Key::ProfileTabs { profile.new_tabs = page } else { profile.new_windows = page }
                    }
                }
            }
            Key::StartFolder => {
                let folder = index.checked_sub(1).and_then(|n| self.about.folders.get(n)).map_or(0, |(id, _)| *id);
                let Some(profile) = self.prefs.settings.profiles.get_mut(&self.profile) else {
                    return false;
                };
                profile.start_folder = folder;
            }
            Key::TranslateInto => self.choose_target(index),
            _ => prefs::set_choice(&mut self.prefs.settings, key, index),
        }
        self.prefs_changed();
        true
    }

    /// Turns a switch that belongs to a list or to a site's page. False when it is another.
    pub(super) fn turn_line(&mut self, key: Key, on: bool) -> bool {
        match key {
            Key::ExtEnabled(n) => self.set_extension_enabled(n, on),
            Key::ExtShown(n) => {
                if let Some(id) = self.engine_extensions.get(n).map(|ext| ext.id.clone()) {
                    self.prefs.settings.extension_bar.show(&id, on);
                    self.prefs_changed();
                }
            }
            Key::App(which) => self.turn_app(which, on),
            Key::Own(topic) => {
                if let Place::Site(site) = self.prefs_nav.place.clone() {
                    let all = self.prefs.settings.profiles.clone();
                    self.change_site(&site, |own| if on { prefs_lists::choose(own, topic, Some(0), &all) } else { own.forget(topic) });
                }
            }
            // The extensions of a profile, each with its box.
            Key::Line(n) if matches!(self.prefs_nav.place, Place::ProfileExtensions(_)) => {
                let page = self.prefs_page();
                let id = page.list.as_ref().and_then(|list| list.entries.get(n)).map(|entry| entry.id.as_str());
                if let Some(at) = self.about.extensions.iter().position(|ext| Some(ext.id.as_str()) == id) {
                    self.set_extension_enabled(at, on);
                }
            }
            _ => return false,
        }
        self.prefs_changed();
        true
    }

    /// The button `key` of a site's page or of a line. False when it is another.
    pub(super) fn press_line_button(&mut self, window: &mut MakoAppWindow, key: Key) -> bool {
        match key {
            Key::Line(n) => match self.prefs_nav.place {
                Place::Offers => self.add_from_elsewhere(n),
                Place::Translation => self.press_language(n),
                Place::Engines => {
                    self.prefs_nav.settle();
                    self.prefs.settings.custom_engine = (n < self.prefs.settings.custom_engines.len()).then_some(n);
                    self.settings_changed(window);
                }
                _ => {}
            },
            Key::AppRemove(_) | Key::SiteClear | Key::SiteOpen | Key::SiteRestore | Key::SiteUndo => {
                let Place::Site(site) = self.prefs_nav.place.clone() else {
                    return true;
                };
                match key {
                    Key::AppRemove(n) => {
                        self.change_site(&site, |own| {
                            if n < own.apps.len() {
                                own.apps.remove(n);
                            }
                        });
                        self.settings_changed(window);
                    }
                    Key::SiteClear => {
                        if self.web.ask_site(SiteAsk::Empty(site)) {
                            self.prefs_nav.data = SiteData::Counting;
                        }
                    }
                    Key::SiteOpen => self.send(Errand::Page(site_url(&site))),
                    Key::SiteRestore => {
                        if let Some(own) = self.prefs.settings.sites.remove(&site) {
                            self.prefs_nav.undo = Some(Undo::Sites(vec![(site.clone(), own)]));
                            self.settings_changed(window);
                        }
                    }
                    _ => self.undo_removal(window),
                }
            }
            _ => return false,
        }
        self.damage.mark(Damage::Full);
        true
    }

    /// Opens the page the `n`th row leads to.
    pub(super) fn open_row(&mut self, n: usize) {
        if let Some(place) = self.prefs_page().leads(n).cloned() {
            self.go_to(place);
        }
    }

    /// A click, or the keyboard, on something of the list.
    pub(super) fn act_on_list(&mut self, window: &mut MakoAppWindow, hit: ListHit, mods: WinModifiers) {
        let page = self.prefs_page();
        let Some(list) = &page.list else {
            return;
        };
        let still = self.reduced_motion();
        let nav = &mut self.prefs_nav;
        let id_of = |n: usize| list.entries.get(n).map(|entry| entry.id.clone());
        match hit {
            ListHit::Search | ListHit::AddField => {}
            ListHit::Add if nav.place == Place::Engines => self.ask_engine(window, None),
            ListHit::Add => {
                nav.state.adding = Some(TextField::new("", 200));
                nav.state.wrong = false;
                nav.put(PrefHit::List(ListHit::AddField));
            }
            ListHit::AddOk => self.add_typed(window),
            ListHit::AddCancel => self.stop_adding(),
            ListHit::Choose => nav.state.choose(true, still),
            ListHit::ChooseAll => nav.state.pick_all(list),
            ListHit::Cancel => nav.state.choose(false, still),
            ListHit::Remove => {
                let ids = nav.state.going(list);
                self.remove_lines(window, ids);
            }
            ListHit::RemoveAll => {
                let ids = list.lines().filter(|&n| list.entries[n].goes).filter_map(id_of).collect();
                self.remove_lines(window, ids);
            }
            ListHit::Undo => self.undo_removal(window),
            ListHit::Drop(n) => self.remove_lines(window, id_of(n).into_iter().collect()),
            ListHit::Check(n) => nav.state.pick(list, n, mods.shift),
            ListHit::Open(n) => {
                nav.focus = Some(PrefHit::List(ListHit::Line(n)));
                self.open_line_of_list(window, n);
            }
            ListHit::Line(n) if list.boxed => {
                nav.focus = Some(PrefHit::List(hit));
                if std::mem::take(&mut nav.double) && !mods.ctrl && !mods.shift {
                    self.open_line_of_list(window, n);
                } else {
                    nav.state.select(list, n, mods.ctrl, mods.shift);
                }
            }
            ListHit::Line(n) => {
                nav.focus = Some(PrefHit::List(hit));
                if mods.ctrl || mods.shift || nav.state.choosing {
                    if list.entries.get(n).is_some_and(|entry| entry.goes) {
                        nav.state.choose(true, still);
                        nav.state.pick(list, n, mods.shift);
                    }
                } else {
                    self.open_line_of_list(window, n);
                }
            }
        }
        self.damage.mark(Damage::Full);
    }

    fn open_line_of_list(&mut self, window: &mut MakoAppWindow, n: usize) {
        let page = self.prefs_page();
        match page.list.as_ref().and_then(|list| list.entries.get(n)).map(|entry| &entry.opens) {
            Some(Opens::Place(place)) => self.go_to(place.clone()),
            Some(Opens::Edit) => self.ask_engine(window, Some(n)),
            _ => {}
        }
    }

    fn stop_adding(&mut self) {
        self.prefs_nav.state.adding = None;
        self.prefs_nav.state.add_focused = false;
        self.prefs_nav.state.wrong = false;
        self.prefs_nav.focus = Some(PrefHit::List(ListHit::Add));
    }

    /// The site typed is added to the list: on that of all sites its page opens, to set it there;
    /// on that of one kind of setting it gets a choice of it, to change in its line.
    fn add_typed(&mut self, window: &mut MakoAppWindow) {
        let typed = self.prefs_nav.state.adding.as_ref().map(|field| field.text().to_string()).unwrap_or_default();
        let Some(site) = typed_site(&typed) else {
            self.prefs_nav.state.wrong = true;
            self.prefs_nav.put(PrefHit::List(ListHit::AddField));
            return;
        };
        self.stop_adding();
        let Place::Topic(topic) = self.prefs_nav.place else {
            return self.go_to(Place::Site(site));
        };
        if self.prefs.settings.sites.get(&site).is_none_or(|own| !own.has(topic)) {
            let first = prefs_lists::first_choice(&self.prefs.settings, topic);
            let all = self.prefs.settings.profiles.clone();
            self.change_site(&site, |own| prefs_lists::choose(own, topic, Some(first), &all));
            self.settings_changed(window);
        }
        // Where it is now, whatever was being looked for.
        self.prefs_nav.state.search = TextField::new("", 200);
        self.prefs_nav.page = None;
        let page = self.prefs_page();
        if let Some((list, n)) = page.list.as_ref().and_then(|list| Some((list, list.find(&site)?))) {
            if list.boxed {
                self.prefs_nav.state.select(list, n, false, false);
            }
            self.prefs_nav.put(PrefHit::List(ListHit::Line(n)));
            self.reveal_focus();
        }
    }

    /// Takes the entries `ids` out of the list of the page, for `Undo` to put back; what sites keep,
    /// which cannot be put back, is asked about first when it is of several.
    fn remove_lines(&mut self, window: &mut MakoAppWindow, ids: HashSet<String>) {
        let page = self.prefs_page();
        let Some(list) = page.list.as_ref().filter(|_| !ids.is_empty()) else {
            return;
        };
        let undo = match self.prefs_nav.place.clone() {
            Place::Data => {
                let mut ids: Vec<String> = ids.into_iter().collect();
                ids.sort_unstable();
                if ids.len() == 1 {
                    return self.empty_sites(&ids);
                }
                return self.ask_remove(window, RemoveAsk { what: Gone::Data, name: ids[0].clone(), ids });
            }
            Place::Quick => {
                let sites = &mut self.prefs.settings.quick_sites;
                let undo = Undo::Quick(sites.clone());
                sites.retain(|quick| !ids.contains(&quick.site));
                undo
            }
            Place::Engines => {
                let set = &mut self.prefs.settings;
                let undo = Undo::Engines(set.custom_engines.clone(), set.custom_engine);
                for n in (0..set.custom_engines.len()).rev() {
                    if ids.contains(&prefs_lists::engine_id(&set.custom_engines[n])) {
                        set.remove_custom_engine(n);
                    }
                }
                undo
            }
            Place::Kept(_) => {
                self.forms.refresh();
                let store = &mut self.forms.store;
                let undo = Undo::Kept {
                    logins: store.logins.extract_if(.., |login| ids.contains(&prefs_lists::login_id(login))).collect(),
                    entries: store.entries.extract_if(.., |typed| ids.contains(&prefs_lists::typed_id(typed))).collect(),
                    never: store.never.extract_if(.., |origin| ids.contains(origin)).collect(),
                };
                self.forms.save();
                self.refresh_offers();
                undo
            }
            place => {
                let sites = &mut self.prefs.settings.sites;
                let before: Vec<(String, SiteSettings)> = ids.iter().filter_map(|site| Some((site.clone(), sites.get(site)?.clone()))).collect();
                sites.retain(|site, own| {
                    if !ids.contains(site) {
                        return true;
                    }
                    let Place::Topic(topic) = place else {
                        return false;
                    };
                    own.forget(topic);
                    !own.is_empty()
                });
                Undo::Sites(before)
            }
        };
        let (still, t) = (self.reduced_motion(), self.strings());
        // One open now stays in the list, as every other site.
        let gone: HashSet<String> = ids.iter().filter(|id| list.find(id).is_some_and(|n| !list.entries[n].open_now)).cloned().collect();
        let lines: Vec<usize> = list.lines().collect();
        let first = lines.iter().position(|&n| ids.contains(&list.entries[n].id)).unwrap_or(0);
        let nav = &mut self.prefs_nav;
        nav.state.close_up(list, &gone, still);
        nav.state.choose(false, still);
        nav.said = Some(counted(ids.len(), t.list_removed_one, t.list_removed));
        nav.undo = Some(undo);
        let on_line = matches!(nav.focus, Some(PrefHit::List(ListHit::Line(_))));
        self.settings_changed(window);
        // The keyboard goes on from the line that took its place.
        self.prefs_nav.page = None;
        let page = self.prefs_page();
        let next = page.list.as_ref().and_then(|list| list.lines().nth(first).or_else(|| list.lines().next_back()));
        self.prefs_nav.focus = next.filter(|_| on_line).map(|n| PrefHit::List(ListHit::Line(n)));
        if let (Some(PrefHit::List(ListHit::Line(n))), Some(list)) = (self.prefs_nav.focus, page.list.as_ref().filter(|list| list.boxed)) {
            self.prefs_nav.state.select(list, n, false, false);
        }
        self.pref_hover = None;
        self.damage.mark(Damage::Full);
    }

    /// What was last taken away comes back as it was.
    pub(super) fn undo_removal(&mut self, window: &mut MakoAppWindow) {
        match self.prefs_nav.undo.take() {
            Some(Undo::Sites(before)) => self.prefs.settings.sites.extend(before),
            Some(Undo::Engines(engines, chosen)) => {
                self.prefs.settings.custom_engines = engines;
                self.prefs.settings.custom_engine = chosen;
            }
            Some(Undo::Quick(sites)) => self.prefs.settings.quick_sites = sites,
            Some(Undo::Kept { logins, entries, never }) => {
                self.forms.refresh();
                let store = &mut self.forms.store;
                // One saved again since is not doubled.
                store.logins.extend(logins.into_iter().filter(|login| true_new(&store.logins, |known| prefs_lists::login_id(known) == prefs_lists::login_id(login))).collect::<Vec<_>>());
                store.entries.extend(entries.into_iter().filter(|typed| true_new(&store.entries, |known| prefs_lists::typed_id(known) == prefs_lists::typed_id(typed))).collect::<Vec<_>>());
                store.never.extend(never.into_iter().filter(|origin| !store.never.contains(origin)).collect::<Vec<_>>());
                self.forms.save();
                self.refresh_offers();
            }
            None => return,
        }
        self.prefs_nav.settle();
        self.settings_changed(window);
        self.damage.mark(Damage::Full);
    }

    pub(super) fn ask_remove(&mut self, window: &mut MakoAppWindow, what: RemoveAsk) {
        let Some(tab) = self.tabs.active_id() else {
            return;
        };
        self.sheets.retain(|sheet| !matches!(sheet.ask.kind, AskKind::Remove(_)));
        self.ask(window, Ask { request: 0, tab, url: String::new(), origin: String::new(), kind: AskKind::Remove(what), message: String::new() });
        // The window may have to grow for it.
        self.damage.mark(Damage::Full);
    }

    /// Asks whether to delete the profile shown.
    pub(super) fn ask_delete_profile(&mut self, window: &mut MakoAppWindow) {
        let Some(id) = self.profile_shown().filter(|id| id != profiles::FIRST) else {
            return;
        };
        let name = self.prefs.settings.profiles.get(&id).map(|profile| prefs_lists::profile_name(profile, self.strings()).to_string());
        if let Some(name) = name {
            let what = if self.prefs.settings.profiles.others.len() > 1 { Gone::Profile } else { Gone::LastProfile };
            self.ask_remove(window, RemoveAsk { what, ids: vec![id], name });
        }
    }

    /// The profile whose page is shown.
    pub(super) fn profile_shown(&self) -> Option<String> {
        match &self.prefs_nav.place {
            Place::Profile(id) | Place::ProfileExtensions(id) => Some(id.clone()),
            _ => None,
        }
    }

    /// Asks whether to remove the extension listed `n`th.
    pub(super) fn ask_remove_extension(&mut self, window: &mut MakoAppWindow, n: usize) {
        if let Some(ext) = self.about.extensions.get(n) {
            let what = RemoveAsk { what: Gone::Extensions, ids: vec![ext.id.clone()], name: ext.title.clone() };
            self.ask_remove(window, what);
        }
    }

    pub(super) fn remove_answered(&mut self, window: &mut MakoAppWindow, asked: &RemoveAsk, answer: &Answer) {
        self.damage.mark(Damage::Full);
        if *answer != Answer::Allow {
            return;
        }
        match asked.what {
            Gone::Extensions => {
                for id in &asked.ids {
                    if let Some(n) = self.about.extensions.iter().position(|ext| ext.id == *id) {
                        self.remove_extension(n);
                    }
                }
                self.settings_changed(window);
                // The page of one that is gone has nothing to show.
                if matches!(&self.prefs_nav.place, Place::Extension(id) if asked.ids.contains(id)) {
                    self.enter(Place::Pane(Pane::Extensions), 0.0, 0.0);
                }
            }
            Gone::Data => {
                let still = self.reduced_motion();
                self.prefs_nav.state.choose(false, still);
                self.empty_sites(&asked.ids);
            }
            Gone::Profile | Gone::LastProfile => {
                // First out of its extensions, which the window is about while they are shown.
                self.enter(Place::Profile(profiles::FIRST.to_string()), 0.0, 0.0);
                for id in &asked.ids {
                    self.delete_profile(window, id);
                }
                // With the last one gone, the section has no profiles to show.
                self.enter(Place::Profile(profiles::FIRST.to_string()), 0.0, 0.0);
            }
            Gone::App { .. } => asked.ids.iter().for_each(|id| self.shared.order(Order::AppGone(id.clone()))),
            Gone::AppData { .. } => asked.ids.iter().for_each(|id| self.shared.order(Order::AppEmpty(id.clone()))),
        }
    }
}

// The mouse.
impl SonariApp {
    /// The button went down on `hit` of the settings, or beside them all: a field there gets the
    /// keyboard, and the keyboard goes on from there. What it does waits for the button to go up on
    /// the same.
    pub(super) fn press_pref(&mut self, hit: Option<PrefHit>) {
        self.prefs_search_focused = hit == Some(PrefHit::Search);
        if hit != Some(PrefHit::Control(Key::App(AppKey::Calls))) {
            self.stop_calls();
        }
        let nav = &mut self.prefs_nav;
        nav.pressed = hit;
        nav.ring = false;
        nav.leave_fields();
        let Some(hit) = hit else {
            // Beside the lines, none of them is chosen any longer.
            if !nav.state.choosing && !nav.state.chosen.is_empty() {
                nav.state.choose(false, true);
                self.damage.mark(Damage::Full);
            }
            return;
        };
        // The box and the "−" of a line are on the line.
        let on = match hit {
            PrefHit::List(ListHit::Check(n) | ListHit::Drop(n) | ListHit::Open(n)) | PrefHit::Control(Key::Line(n)) => PrefHit::List(ListHit::Line(n)),
            other => other,
        };
        nav.focus = Some(on);
        nav.state.search_focused = on == PrefHit::List(ListHit::Search);
        nav.state.add_focused = on == PrefHit::List(ListHit::AddField);
    }

    /// Find, in the settings: the list's own search where there is one, else that of them all, which
    /// a second time asks for too.
    pub(super) fn search_settings(&mut self) {
        let page = self.prefs_page();
        let geom = self.prefs_geom(&page);
        let there = self.prefs_search.is_empty() && !self.prefs_nav.state.search_focused;
        let own = there && geom.list.as_ref().is_some_and(|at| at.stops().contains(&ListHit::Search));
        self.focus_pref(if own { PrefHit::List(ListHit::Search) } else { PrefHit::Search });
        // A field shows that it is typed in by its caret.
        self.prefs_nav.ring = false;
    }
}

// The menu of a line.
impl SonariApp {
    /// The menu of what is at `(x, y)` in the list, when there is something: shown next.
    pub(super) fn list_menu_at(&mut self, x: f32, y: f32) -> bool {
        let (_, Some(PrefHit::List(ListHit::Line(n) | ListHit::Check(n) | ListHit::Drop(n) | ListHit::Open(n)) | PrefHit::Control(Key::Line(n)))) = self.page_hit_at(x, y) else {
            return false;
        };
        let menu = self.line_menu(n).map(|menu| menu.pending((x, y), shell_ui::AnchorPlacement::Cursor));
        self.show_line_menu(n, menu)
    }

    fn show_line_menu(&mut self, n: usize, menu: Option<PendingMenu>) -> bool {
        let some = menu.is_some();
        if some {
            // It is of what is chosen, or of the line alone when that is another.
            let page = self.prefs_page();
            if let Some(list) = page.list.as_ref().filter(|list| list.boxed)
                && !self.prefs_nav.state.chosen.contains(&list.entries[n].id)
            {
                self.prefs_nav.state.select(list, n, false, false);
            }
            self.prefs_nav.focus = Some(PrefHit::List(ListHit::Line(n)));
            self.pending_menu = menu;
            self.damage.mark(Damage::Full);
        }
        some
    }

    /// What can be done with line `n`; none for one with nothing to do.
    fn line_menu(&mut self, n: usize) -> Option<Builder> {
        let page = self.prefs_page();
        let entry = page.list.as_ref()?.entries.get(n)?;
        let t = self.strings();
        let act = |act: LineAct| Action::Line(act, entry.id.clone());
        let mut b = Builder::default();
        match &entry.opens {
            Opens::Place(_) => drop(b.item(t.list_open, WebIcon::Gear, None, act(LineAct::Open))),
            Opens::Edit => drop(b.item(t.list_edit, WebIcon::Pencil, None, act(LineAct::Open))),
            Opens::Nothing => {}
        }
        if let Mark::Site(site) = &entry.mark
            && self.prefs_nav.place != Place::Engines
            && !site.is_empty()
        {
            b.item(t.site_visit, WebIcon::NewTab, None, Action::Open { url: site_url(site), new_tab: true });
        }
        match self.prefs_nav.place {
            Place::Kept(Kept::Passwords) if entry.id.split_once('\n').is_some_and(|(_, user)| !user.is_empty()) => {
                b.item(t.list_copy_user, WebIcon::Copy, None, Action::CopyText(entry.detail.clone()));
            }
            Place::Kept(Kept::Entries) => drop(b.item(t.ctx_copy, WebIcon::Copy, None, Action::CopyText(entry.title.clone()))),
            _ => {}
        }
        if entry.goes {
            b.separator();
            if !self.prefs_nav.state.choosing && !page.list.as_ref().is_some_and(|list| list.boxed) {
                b.item(t.list_choose, WebIcon::Check, None, act(LineAct::Choose));
            }
            b.item(t.menu_remove, WebIcon::Trash, None, act(LineAct::Remove));
        }
        (!b.is_empty()).then_some(b)
    }

    /// What was chosen in the menu of the line known by `id`.
    pub(super) fn act_on_line(&mut self, window: &mut MakoAppWindow, act: LineAct, id: &str) {
        let page = self.prefs_page();
        let Some((list, n)) = page.list.as_ref().and_then(|list| Some((list, list.find(id)?))) else {
            return;
        };
        match act {
            LineAct::Open => self.open_line_of_list(window, n),
            LineAct::Remove if list.boxed && self.prefs_nav.state.chosen.contains(id) => {
                let ids = self.prefs_nav.state.going(list);
                self.remove_lines(window, ids);
            }
            LineAct::Remove => self.remove_lines(window, HashSet::from([id.to_string()])),
            LineAct::Choose => {
                let still = self.reduced_motion();
                self.prefs_nav.state.choose(true, still);
                self.prefs_nav.state.pick(list, n, false);
            }
        }
        self.damage.mark(Damage::Full);
    }
}

// The keyboard.
impl SonariApp {
    /// What Tab goes through on the page, in order.
    fn prefs_stops(&mut self, page: &Page, geom: &PrefsGeom) -> Vec<PrefHit> {
        let mut stops = vec![PrefHit::Search, PrefHit::Pane(self.pane())];
        if let Some(side) = &page.side {
            // The pages beside it are one stop, as the lines of a list.
            stops.extend((!side.items.is_empty()).then(|| PrefHit::Side(side.chosen.unwrap_or(0))));
            stops.extend(side.adds.then_some(PrefHit::SideAdd));
            stops.extend(side.removes.then_some(PrefHit::SideRemove));
        }
        stops.extend(geom.up.map(|_| PrefHit::Up));
        // The halves are one stop too, the one shown.
        stops.extend((!page.halves.is_empty()).then_some(PrefHit::Half(page.half)));
        let before = stops.len();
        for (n, row) in page.groups.iter().flat_map(|g| &g.rows).enumerate() {
            match row.control {
                // What is typed over the row of a box takes its place.
                _ if row.off || row.key == Key::Info || geom.rows.len() <= n => {}
                // Of several pictures, the chosen one.
                Control::Pictures(_, chosen) => stops.push(PrefHit::Picture(row.key, chosen)),
                // Then the button for the rest of them.
                Control::Symbols(symbol) => stops.extend([PrefHit::Picture(row.key, prefs::index_of(&profiles::Symbol::ALL, symbol)), PrefHit::Control(row.key)]),
                _ => stops.push(PrefHit::Control(row.key)),
            }
            if row.page.is_some() {
                stops.push(PrefHit::Page(n));
            }
        }
        if let (Some(list), Some(at)) = (&page.list, &geom.list) {
            // Under a box, what every other site gets is at the end.
            let under = if at.boxed { stops.split_off(before) } else { Vec::new() };
            let mut of_list = at.stops();
            if of_list.first() == Some(&ListHit::Search) {
                stops.push(PrefHit::List(of_list.remove(0)));
            }
            let own = [Key::ListShow, Key::ListOrder].into_iter().filter(|key| at.controls.iter().any(|(k, _, _)| k == key));
            stops.extend(own.map(PrefHit::Control));
            let after = if at.boxed { of_list.split_off(usize::from(of_list.first() == Some(&ListHit::Undo))) } else { Vec::new() };
            stops.extend(of_list.into_iter().map(PrefHit::List));
            // The lines are one stop: the one the keyboard was on, or the first.
            let was = self.prefs_nav.focus.and_then(|focus| match focus {
                PrefHit::List(ListHit::Line(n)) => list.lines().find(|&line| line == n),
                _ => None,
            });
            stops.extend(was.or_else(|| list.lines().next()).map(|n| PrefHit::List(ListHit::Line(n))));
            stops.extend(after.into_iter().map(PrefHit::List).chain(under));
        }
        stops.extend(geom.help.map(|_| PrefHit::Help));
        stops
    }

    fn tab_along(&mut self, back: bool) {
        let page = self.prefs_page();
        let geom = self.prefs_geom(&page);
        let stops = self.prefs_stops(&page, &geom);
        let now = if self.prefs_search_focused { Some(PrefHit::Search) } else { self.prefs_nav.focus };
        let at = now.and_then(|now| stops.iter().position(|&stop| stop == now));
        let to = match at {
            Some(at) if back => (at + stops.len() - 1) % stops.len(),
            Some(at) => (at + 1) % stops.len(),
            None if back => stops.len() - 1,
            None => 0,
        };
        self.focus_pref(stops[to]);
    }

    pub(super) fn focus_pref(&mut self, to: PrefHit) {
        self.prefs_nav.put(to);
        self.prefs_search_focused = to == PrefHit::Search;
        if to == PrefHit::Search {
            self.prefs_search.select_all();
        }
        if to == PrefHit::List(ListHit::Search) {
            self.prefs_nav.state.search.select_all();
        }
        self.reveal_focus();
        self.damage.mark(Damage::Full);
    }

    /// Scrolls the page for what the keyboard is on to be seen whole.
    fn reveal_focus(&mut self) {
        let page = self.prefs_page();
        let geom = self.prefs_geom(&page);
        // Only its lines scroll in a box: the rest is always seen.
        let boxed = geom.list.as_ref().is_some_and(|at| at.boxed);
        let rect = match self.prefs_nav.focus {
            Some(PrefHit::Control(_)) if boxed => None,
            Some(PrefHit::List(hit)) if boxed && !hit.is_in_line() => None,
            Some(PrefHit::List(ListHit::Line(n))) if boxed && page.list.as_ref().is_some_and(|list| list.lines().next() == Some(n)) => {
                // With the heading over it.
                self.prefs_scroll = 0.0;
                None
            }
            Some(PrefHit::List(hit)) => geom.list.as_ref().zip(page.list.as_ref()).and_then(|(at, list)| at.rect_of(list, hit)),
            Some(PrefHit::Control(key) | PrefHit::Picture(key, _)) => geom.rows.iter().find(|row| row.key == key).map(|row| row.rect),
            Some(PrefHit::Page(n)) => geom.rows.get(n).map(|row| row.rect),
            Some(PrefHit::Side(n)) => {
                self.prefs_side_scroll = (self.prefs_side_scroll + geom.side_reveal(n)).clamp(0.0, geom.side_most());
                None
            }
            Some(PrefHit::Up) => geom.up,
            _ => None,
        };
        let Some(rect) = rect else {
            return;
        };
        let margin = if boxed { 4.0 } else { 14.0 } * self.scale;
        let (top, bottom) = (geom.content.y + margin, geom.content.bottom() - margin);
        let by = if rect.y < top { rect.y - top } else { (rect.bottom() - bottom).max(0.0) };
        self.scroll_prefs_to(self.prefs_scroll + by, geom.most());
    }

    fn scroll_prefs(&mut self, by: f32) {
        let page = self.prefs_page();
        let geom = self.prefs_geom(&page);
        let from = self.glide.end(Scrolls::Settings, self.prefs_scroll);
        self.scroll_prefs_to(from + by, geom.most());
    }

    /// Scrolls the page to `to`, of the `most` it can be. One just come to is there at once.
    fn scroll_prefs_to(&mut self, to: f32, most: f32) {
        if !self.prefs_nav.slide.is_settled() {
            self.prefs_scroll = to.clamp(0.0, most);
            self.damage.mark(Damage::Full);
        } else {
            self.glide_in(Scrolls::Settings, to, (self.prefs_scroll, most));
        }
    }

    /// Escape gives up the last thing begun: what is being added, the lines chosen, what is looked
    /// for; then it leaves the page. False when there is nothing to give up.
    fn prefs_escape(&mut self) -> bool {
        let still = self.reduced_motion();
        let state = &mut self.prefs_nav.state;
        if state.adding.is_some() {
            self.stop_adding();
        } else if self.prefs_search_focused || !self.prefs_search.is_empty() {
            self.prefs_search = TextField::new("", 200);
            self.prefs_search_focused = false;
            self.prefs_scroll = 0.0;
            // It was on what was found, which is not of the page there again.
            self.prefs_nav.focus = None;
        } else if state.choosing || !state.chosen.is_empty() {
            state.choose(false, still);
        } else if state.search_focused || !state.search.is_empty() {
            state.search = TextField::new("", 200);
            state.search_focused = false;
        } else if self.prefs_nav.place.up().is_some() {
            self.prefs_up();
        } else {
            return false;
        }
        self.damage.mark(Damage::Full);
        true
    }

    /// A key on the settings page. False when it is not the page's (or is for the field typed in).
    pub(super) fn prefs_key(&mut self, window: &mut MakoAppWindow, key: u16, mods: WinModifiers) -> bool {
        const A: u16 = b'A' as u16;
        const Z: u16 = b'Z' as u16;
        const F10: u16 = 0x79;
        // A field typed in has its own keys, but for the one that goes on from it.
        let writing = self.pref_field.as_ref().map(|(key, _)| *key);
        if mods.alt || (writing.is_some() && key != vk::TAB) {
            return false;
        }
        match key {
            vk::TAB if !mods.ctrl => {
                if let Some(written) = writing {
                    self.commit_field(window);
                    self.prefs_nav.focus = Some(PrefHit::Control(written));
                }
                self.tab_along(mods.shift);
                return true;
            }
            vk::ESCAPE => {
                if !self.prefs_escape() {
                    self.leave(window);
                }
                return true;
            }
            _ => {}
        }
        let page = self.prefs_page();
        let lines: Vec<usize> = page.list.as_ref().map(|list| list.lines().collect()).unwrap_or_default();
        let typing = self.prefs_search_focused || self.prefs_nav.state.typing();
        if typing {
            // Down, or Return, leaves the search for what it found; the rest is the field's.
            return match key {
                vk::ENTER if self.prefs_nav.state.add_focused => {
                    self.add_typed(window);
                    self.damage.mark(Damage::Full);
                    true
                }
                vk::ENTER | vk::DOWN if self.prefs_search_focused => {
                    let geom = self.prefs_geom(&page);
                    let first = self.prefs_stops(&page, &geom).into_iter().find(|stop| matches!(stop, PrefHit::Page(_) | PrefHit::Control(_) | PrefHit::Picture(..) | PrefHit::List(_)));
                    if let Some(first) = first.filter(|_| key == vk::DOWN || !self.prefs_search.is_empty()) {
                        self.focus_pref(first);
                    }
                    true
                }
                vk::ENTER | vk::DOWN if self.prefs_nav.state.search_focused => {
                    if let Some(&first) = lines.first() {
                        self.focus_pref(PrefHit::List(ListHit::Line(first)));
                    }
                    true
                }
                _ => false,
            };
        }
        let line = match self.prefs_nav.focus {
            Some(PrefHit::List(ListHit::Line(n))) => Some(n),
            _ => None,
        };
        let room = self.prefs_geom(&page).content.height;
        let entry = |n: usize| page.list.as_ref().and_then(|list| list.entries.get(n));
        let boxed = page.list.as_ref().is_some_and(|list| list.boxed);
        let some_go = lines.iter().any(|&n| boxed || entry(n).is_some_and(|entry| entry.goes));
        self.page_mods = mods;
        match key {
            A if mods.ctrl && some_go => {
                if !boxed {
                    let still = self.reduced_motion();
                    self.prefs_nav.state.choose(true, still);
                }
                if let Some(list) = &page.list {
                    self.prefs_nav.state.pick_all(list);
                }
            }
            Z if mods.ctrl && self.prefs_nav.undo.is_some() => self.undo_removal(window),
            _ if mods.ctrl => return false,
            vk::BACKSPACE => {
                if self.prefs_nav.place.up().is_none() || !self.prefs_search.is_empty() {
                    return false;
                }
                self.prefs_up();
            }
            vk::UP | vk::DOWN => return self.arrow_along(key == vk::DOWN, line, &lines, mods),
            vk::LEFT | vk::RIGHT => {
                let by = if key == vk::RIGHT { 1 } else { -1 };
                match self.prefs_nav.focus {
                    Some(PrefHit::Pane(pane)) => {
                        let at = Pane::ALL.iter().position(|&p| p == pane).unwrap_or(0);
                        let to = Pane::ALL[at.saturating_add_signed(by).min(Pane::ALL.len() - 1)];
                        self.set_pane(to);
                        self.focus_pref(PrefHit::Pane(to));
                    }
                    Some(PrefHit::Picture(of, n)) => self.pick_beside(window, of, n, by),
                    Some(PrefHit::Half(n)) => {
                        let to = n.saturating_add_signed(by);
                        if let Some((_, place)) = page.halves.get(to) {
                            self.go_to(place.clone());
                            self.focus_pref(PrefHit::Half(to));
                        }
                    }
                    _ => return false,
                }
            }
            vk::HOME | vk::END | vk::PAGE_UP | vk::PAGE_DOWN => {
                let down = matches!(key, vk::END | vk::PAGE_DOWN);
                let whole = matches!(key, vk::HOME | vk::END);
                match line {
                    Some(now) => {
                        let tall = page.list.as_ref().map_or(1.0, |list| list.line_h()) * self.scale;
                        let by = if whole { lines.len() } else { (room / tall) as usize }.max(2) as isize - 1;
                        if let Some(to) = beside(&lines, Some(now), if down { by } else { -by }) {
                            self.go_to_line(to, mods);
                        }
                    }
                    None => self.scroll_prefs(if whole { f32::MAX } else { room * 0.85 } * if down { 1.0 } else { -1.0 }),
                }
            }
            vk::DELETE => {
                let state = &self.prefs_nav.state;
                let ids: HashSet<String> = match &page.list {
                    Some(list) if !state.chosen.is_empty() => state.going(list),
                    _ => line.and_then(entry).filter(|entry| entry.goes).map(|entry| entry.id.clone()).into_iter().collect(),
                };
                if ids.is_empty() {
                    return false;
                }
                self.remove_lines(window, ids);
            }
            vk::APPS | F10 if key == vk::APPS || mods.shift => {
                let Some(n) = line else {
                    return false;
                };
                let geom = self.prefs_geom(&page);
                let rect = geom.list.as_ref().zip(page.list.as_ref()).and_then(|(at, list)| at.rect_of(list, ListHit::Line(n)));
                let menu = rect.and_then(|rect| Some(self.line_menu(n)?.pending((rect.x + 40.0 * self.scale, rect.bottom()), shell_ui::AnchorPlacement::BelowLeft)));
                return self.show_line_menu(n, menu);
            }
            vk::ENTER | vk::SPACE => {
                let Some(focus) = self.prefs_nav.focus else {
                    return false;
                };
                self.prefs_nav.ring = true;
                match focus {
                    PrefHit::List(ListHit::Line(n)) if boxed => {
                        if key == vk::SPACE && entry(n).is_some_and(|entry| entry.control.is_some()) {
                            self.use_control(window, Key::Line(n));
                        } else {
                            self.open_line_of_list(window, n);
                        }
                    }
                    PrefHit::List(ListHit::Line(n)) if key == vk::SPACE || self.prefs_nav.state.choosing => {
                        let has = entry(n).is_some_and(|entry| matches!(entry.control, Some(Control::Toggle(_) | Control::Choice(..) | Control::Button(_))));
                        if has && !self.prefs_nav.state.choosing {
                            self.use_control(window, Key::Line(n));
                        } else if entry(n).is_some_and(|entry| entry.goes) {
                            let still = self.reduced_motion();
                            self.prefs_nav.state.choose(true, still);
                            if let Some(list) = &page.list {
                                self.prefs_nav.state.pick(list, n, mods.shift);
                            }
                        }
                    }
                    PrefHit::List(ListHit::Line(n)) if entry(n).is_some_and(|entry| entry.opens == Opens::Nothing && entry.control.is_some()) => self.use_control(window, Key::Line(n)),
                    PrefHit::Control(key) => self.use_control(window, key),
                    PrefHit::Pane(_) | PrefHit::Search => {}
                    other => self.activate_pref(window, other),
                }
            }
            _ => return false,
        }
        self.damage.mark(Damage::Full);
        true
    }

    /// Up and Down: along the lines, along the sections, or the page itself.
    fn arrow_along(&mut self, down: bool, line: Option<usize>, lines: &[usize], mods: WinModifiers) -> bool {
        let by = if down { 1 } else { -1 };
        match self.prefs_nav.focus {
            Some(PrefHit::List(ListHit::Line(_))) => {
                if !down && line.is_some() && line == lines.first().copied() {
                    // Up from the first goes back to what is over the lines.
                    self.tab_along(true);
                } else if let Some(to) = beside(lines, line, by) {
                    self.go_to_line(to, mods);
                }
            }
            Some(PrefHit::Side(n)) => {
                let page = self.prefs_page();
                let items = page.side.as_ref().map_or(&[][..], |side| &side.items);
                let to = n.saturating_add_signed(by).min(items.len().saturating_sub(1));
                if let Some(item) = items.get(to).filter(|_| to != n) {
                    self.go_to(item.place.clone());
                    self.focus_pref(PrefHit::Side(to));
                }
            }
            // The way on from the sections is down, and there is none up.
            Some(PrefHit::Pane(_)) if !down => {}
            Some(_) => self.tab_along(!down),
            None if down && !lines.is_empty() && self.prefs_nav.place.up().is_some() => self.focus_pref(PrefHit::List(ListHit::Line(lines[0]))),
            None => self.scroll_prefs(by as f32 * LINE_SCROLL * self.scale),
        }
        self.damage.mark(Damage::Full);
        true
    }

    /// The keyboard goes to line `n`: with it goes what is chosen, in a box, or with Shift what lies
    /// between while lines are chosen.
    fn go_to_line(&mut self, n: usize, mods: WinModifiers) {
        self.focus_pref(PrefHit::List(ListHit::Line(n)));
        let page = self.prefs_page();
        let state = &mut self.prefs_nav.state;
        match &page.list {
            Some(list) if list.boxed => state.select(list, n, false, mods.shift),
            Some(list) if mods.shift && state.choosing => state.pick(list, n, true),
            _ => {}
        }
    }

    /// Return or the space bar on a control: what a click there does.
    fn use_control(&mut self, window: &mut MakoAppWindow, key: Key) {
        if !self.open_choice(key) {
            self.activate_pref(window, PrefHit::Control(key));
        }
    }

    /// The picture after (or before) the `n`th of `key` is chosen, as the arrows do.
    fn pick_beside(&mut self, window: &mut MakoAppWindow, key: Key, n: usize, by: isize) {
        let page = self.prefs_page();
        let to = match page.row(key, self.strings()).map(|row| row.control) {
            Some(Control::Pictures(all, _)) => n.checked_add_signed(by).filter(|&to| to < all.len()),
            // Along those that are seen.
            Some(Control::Symbols(chosen)) => super::profile_picks::beside_on_line(chosen, n, by),
            _ => None,
        };
        if let Some(to) = to {
            self.pick_pref(window, key, to);
            self.focus_pref(PrefHit::Picture(key, to));
        }
    }
}

/// The folders of Favorites there are, by their ids: their names are set in by how deep they are.
pub(super) fn folder_names(library: &Library) -> Vec<(u64, String)> {
    let mut folders = Vec::new();
    super::widgets::editing::folders(&library.favorites, 0, &mut folders);
    folders.into_iter().map(|(folder, deep)| (folder.id, format!("{}{}", "\u{2003}".repeat(deep), folder.label()))).collect()
}

/// Whether nothing of `known` is `same`.
fn true_new<T>(known: &[T], same: impl Fn(&T) -> bool) -> bool {
    !known.iter().any(same)
}

#[cfg(test)]
mod tests {
    use super::super::prefs_list::{Order, Show};
    use super::*;

    #[test]
    fn the_keyboard_goes_along_the_lines_and_stops_at_their_ends() {
        let lines = [4, 0, 9];
        assert_eq!(beside(&lines, None, 1), Some(4), "from nowhere, the first");
        assert_eq!(beside(&lines, Some(4), 1), Some(0), "in the order they are listed");
        assert_eq!(beside(&lines, Some(9), 1), Some(9));
        assert_eq!(beside(&lines, Some(4), -1), Some(4));
        assert_eq!(beside(&lines, Some(0), 40), Some(9));
        assert_eq!(beside(&lines, Some(7), 1), Some(4), "one that went starts over");
        assert_eq!(beside(&[], Some(1), 1), None);
    }

    #[test]
    fn a_page_comes_in_and_is_still() {
        let mut nav = PrefsNav::default();
        assert!(!nav.moving() && nav.veil() == 0.0, "at rest nothing asks for frames");
        nav.slide = Spring1D::new(SLIDE);
        nav.slide.set_target(0.0);
        assert!(nav.moving() && nav.veil() > 0.5);
        let mut frames = 0;
        while nav.moving() {
            nav.slide.step(1.0 / 60.0, SLIDE_SPRING);
            frames += 1;
            assert!(frames < 60, "it never settles");
        }
        assert_eq!(nav.slide.value, 0.0);
        assert_eq!(nav.veil(), 0.0);
    }

    #[test]
    fn a_place_is_left_as_it_was_looked_at() {
        let sample = super::prefs_lists::tests::Sample::with_sites(9);
        let mut nav = PrefsNav::default();
        nav.state.search = TextField::new("loja", 200);
        (nav.state.order, nav.state.show) = (Order::Uses, Show::OpenNow);
        let page = prefs_lists::page(&Place::Sites, &sample.facts(shell_core::i18n::sonari_strings_in(shell_core::Language::EnUs)));
        let third = page.list.as_ref().unwrap().entries[2].id.clone();
        nav.page = Some(Rc::new(page));
        nav.put(PrefHit::List(ListHit::Line(2)));
        let left = nav.left();
        assert_eq!((left.search.as_str(), left.order, left.show), ("loja", Order::Uses, Show::OpenNow));
        assert_eq!((left.line, left.focus), (Some(third), None), "a line goes by its name");
        nav.put(PrefHit::Page(3));
        assert_eq!((nav.left().line, nav.left().focus), (None, Some(PrefHit::Page(3))));
        nav.put(PrefHit::Up);
        assert_eq!(nav.left().focus, None, "the way back is of the page inside");
    }

    #[test]
    fn the_ring_is_only_the_keyboards() {
        let mut nav = PrefsNav { focus: Some(PrefHit::Up), ..PrefsNav::default() };
        assert_eq!(nav.focus(), None, "a click leaves none");
        nav.put(PrefHit::List(ListHit::Search));
        assert!(nav.focus().is_some() && nav.state.search_focused);
        nav.put(PrefHit::List(ListHit::Line(0)));
        assert!(!nav.state.search_focused, "one thing has the keyboard at a time");
    }

    #[test]
    fn removing_says_which_or_how_many() {
        let t = shell_core::i18n::sonari_strings_in(shell_core::Language::EnUs);
        for what in [Gone::Extensions, Gone::Data] {
            let one = RemoveAsk { what, ids: vec!["a".into()], name: "Tradutor".into() }.words(t);
            assert!(one.0.contains("Tradutor"));
            let many = RemoveAsk { what, ids: vec!["a".into(), "b".into(), "c".into()], name: "Tradutor".into() }.words(t);
            assert!(many.0.contains('3') && !many.0.contains("Tradutor"));
        }
    }
}
