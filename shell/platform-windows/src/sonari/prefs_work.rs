//! The settings at work: going from a place to another and back, what the lists' lines and buttons
//! do, taking entries away and putting them back, and the keyboard over all of the page.
//! What each place has is in `prefs_lists.rs`; how a list looks is in `prefs_list.rs`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use mako_ui::widgets::text_field::TextField;
use shell_ui::WebIcon;
use shell_core::i18n::{counted, fill};
use shell_core::SonariStrings;
use shell_core::sonari::autofill::{Entry as Typed, Login};
use shell_core::sonari::settings::{CustomEngine, PermissionKind, SiteSettings, site_key};
use shell_core::sonari::site_list::{typed_site, visits_by_site};
use tidal_glass::math::{Spring1D, SpringParams};

use super::dialog::{Answer, Ask, AskKind};
use super::menus::{Action, Builder, PendingMenu};
use super::prefs::{self, Control, Key, Pane, PrefHit, PrefsGeom, Shape};
use super::prefs_list::{ListHit, ListState, Mark, Opens};
use super::prefs_lists::{self, Facts, Page, SiteData};
use super::prefs_places::{Kept, Left, Place, Step, Steps};
use super::site_data::SiteAsk;
use super::{Damage, SonariApp, Surface, is_own_page, own_page, OwnPage};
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
    /// What the button went down on: only there does letting go of it do something.
    pub pressed: Option<PrefHit>,
    page: Option<Rc<Page>>,
    visits: HashMap<String, (u32, i64)>,
    data: SiteData,
    undo: Option<Undo>,
    said: Option<String>,
    slide: Spring1D,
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
            page: None,
            visits: HashMap::new(),
            data: SiteData::Unknown,
            undo: None,
            said: None,
            slide: Spring1D::new(0.0),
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

/// Whether to remove extensions: they go with what they keep, for good.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct RemoveAsk {
    pub ids: Vec<String>,
    /// The first one's name.
    pub name: String,
}

impl RemoveAsk {
    /// Its title, its message and its main button.
    pub(super) fn words(&self, t: &SonariStrings) -> (String, String, &'static str) {
        let title = if self.ids.len() == 1 { fill(t.ext_remove_title, &[&self.name]) } else { fill(t.ext_remove_many, &[&self.ids.len()]) };
        (title, t.ext_remove_message.to_string(), t.ext_remove)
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

    /// Goes to `place`, chosen on the page: Back returns to where it was.
    pub(super) fn go_to(&mut self, place: Place) {
        let query = self.prefs_search.text().to_string();
        if query.is_empty() && place == self.prefs_nav.place {
            return;
        }
        let step = self.step_now();
        self.prefs_nav.steps.on_tab(self.tabs.active_id());
        self.prefs_nav.steps.leave(step);
        self.prefs_search = TextField::new("", 200);
        self.prefs_search_focused = false;
        let inside = if place.up().is_some() { 1.0 } else { 0.0 };
        self.enter(place, 0.0, inside);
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
    fn enter(&mut self, place: Place, scroll: f32, from: f32) {
        self.controls.reset();
        let other = place.pane() != self.pane();
        let nav = &mut self.prefs_nav;
        nav.place = place;
        nav.state = ListState::default();
        (nav.focus, nav.pressed, nav.page) = (None, None, None);
        nav.settle();
        self.pref_field = None;
        self.pref_hover = None;
        self.prefs_scroll = scroll;
        let slide = if self.reduced_motion() { 0.0 } else { from * SLIDE };
        self.prefs_nav.slide = Spring1D::new(slide);
        self.prefs_nav.slide.set_target(0.0);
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

    /// Reads what the place shows that is not in the settings.
    fn read_place(&mut self) {
        self.prefs_nav.data = SiteData::Unknown;
        match &self.prefs_nav.place {
            Place::Sites | Place::Topic(_) => self.prefs_nav.visits = visits_by_site(&self.library.history),
            Place::Pane(Pane::AutoFill) | Place::Kept(_) => self.forms.refresh(),
            Place::Site(site) => {
                let site = site.clone();
                self.ask_site_keeps(&site);
            }
            _ => {}
        }
    }

    /// The settings open at `place`, in the tab that shows them or in a new one.
    pub(super) fn open_settings_at(&mut self, window: &mut MakoAppWindow, place: Place) {
        let settings = |page: OwnPage<'_>| matches!(page, OwnPage::Settings(_));
        if self.tabs.all().iter().any(|tab| own_page(&tab.url).is_some_and(settings)) {
            self.open_own(window, &self.prefs_nav.place.address(), settings);
            return self.go_to(place);
        }
        self.open_own(window, &place.address(), settings);
        self.prefs_nav.steps.on_tab(self.tabs.active_id());
        if place != self.prefs_nav.place {
            self.enter(place, 0.0, 0.0);
        }
    }

    /// Shows settings section `pane`, and says so in the address.
    pub(super) fn set_pane(&mut self, pane: Pane) {
        self.go_to(Place::Pane(pane));
    }

    /// The place an address of the settings names.
    pub(super) fn sync_pane_from_url(&mut self) {
        let Some(OwnPage::Settings(section)) = self.tabs.active().and_then(|t| own_page(&t.url)) else {
            return;
        };
        let place = section.and_then(Place::parse).unwrap_or_else(|| self.prefs_nav.place.clone());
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
        let extensions = &self.about.extensions;
        let there = |place: &Place| match place {
            Place::Extension(id) => extensions.iter().any(|ext| ext.id == *id),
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
        let open: BTreeSet<String> = self.tabs.all().iter().filter_map(|tab| site_key(&tab.url)).collect();
        let facts = Facts {
            set: &self.prefs.settings,
            t: self.strings(),
            about: &self.about,
            kept: &self.forms.store,
            visits: &self.prefs_nav.visits,
            open: &open,
            data: self.prefs_nav.data,
            restored: matches!(self.prefs_nav.undo, Some(Undo::Sites(_))),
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
            Some(PrefHit::Control(Key::Line(n)) | PrefHit::List(ListHit::Line(n) | ListHit::Check(n) | ListHit::Drop(n))) => known(&old, n) != known(&page, n),
            _ => false,
        };
        if self.controls.of_line().is_some_and(|n| known(&old, n) != known(&page, n)) {
            self.controls.reset();
        }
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
        let shape = Shape { scroll: self.prefs_scroll, inside: self.prefs_search.is_empty() && nav.place.up().is_some(), state: &nav.state, undo: nav.undo.is_some() };
        let mut geom = prefs::lay_out(&mut self.scene.text, self.layout.page, s, page, &shape, t);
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
        let most = (geom.height - geom.content.height).max(0.0);
        if self.prefs_scroll > most {
            self.prefs_scroll = most;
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

    /// What `site` kept is gone: its pages open here start again without it.
    pub(super) fn site_emptied(&mut self, site: &str) {
        let pages: Vec<u64> = self.tabs.all().iter().filter(|tab| site_key(&tab.url).as_deref() == Some(site)).map(|tab| tab.id).collect();
        for id in pages {
            self.web.reload(id);
        }
        // Counted again, for what could not go to be told too.
        if self.prefs_nav.place == Place::Site(site.to_string()) {
            self.ask_site_keeps(site);
            self.damage.mark(Damage::Full);
        }
    }
}

// What is done there.
impl SonariApp {
    /// Changes `site`'s settings, as it was chosen here.
    fn change_site(&mut self, site: &str, change: impl FnOnce(&mut SiteSettings)) {
        self.prefs_nav.settle();
        self.prefs.settings.edit_site(&site_url(site), change);
    }

    /// What was answered this time by a page of `site` gives way to what is chosen here.
    fn forget_told(&mut self, site: &str, kind: Option<PermissionKind>) {
        let pages: Vec<u64> = self.tabs.all().iter().filter(|tab| site_key(&tab.url).as_deref() == Some(site)).map(|tab| tab.id).collect();
        for id in pages {
            if let Some(told) = self.told.get_mut(&id) {
                told.retain(|(k, _)| kind.is_some_and(|kind| kind != *k));
            }
        }
    }

    /// Takes choice `index` of the pop-up or slider `key`. True when it changed the settings, and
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
                self.change_site(&entry.id, |own| prefs_lists::choose(own, topic, Some(index)));
                self.forget_told(&entry.id, prefs_lists::permission_of(topic));
            }
            Key::Own(topic) => {
                let Place::Site(site) = self.prefs_nav.place.clone() else {
                    return false;
                };
                self.change_site(&site, |own| prefs_lists::choose(own, topic, index.checked_sub(1)));
                self.forget_told(&site, prefs_lists::permission_of(topic));
            }
            _ => prefs::set_choice(&mut self.prefs.settings, key, index),
        }
        self.prefs_changed();
        true
    }

    /// Turns a switch that belongs to a list or to a site's page. False when it is another.
    pub(super) fn turn_line(&mut self, key: Key, on: bool) -> bool {
        match key {
            Key::ExtEnabled(n) => self.set_extension_enabled(n, on),
            Key::Line(n) if self.pane() == Pane::Extensions => self.set_extension_enabled(n, on),
            Key::Own(topic) => {
                if let Place::Site(site) = self.prefs_nav.place.clone() {
                    self.change_site(&site, |own| if on { prefs_lists::choose(own, topic, Some(0)) } else { own.forget(topic) });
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
                Place::Pane(Pane::Search) => {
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
                    Key::SiteOpen => {
                        self.open_tab(window, &site_url(&site), true);
                        self.after_switch(window);
                    }
                    Key::SiteRestore => {
                        if let Some(own) = self.prefs.settings.sites.remove(&site) {
                            self.prefs_nav.undo = Some(Undo::Sites(vec![(site.clone(), own)]));
                            self.forget_told(&site, None);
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
            ListHit::Add if nav.place.pane() == Pane::Search => self.ask_engine(window, None),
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
                let ids = nav.state.chosen.clone();
                self.remove_lines(window, ids);
            }
            ListHit::RemoveAll => {
                let ids = list.lines().filter(|&n| list.entries[n].goes).filter_map(id_of).collect();
                self.remove_lines(window, ids);
            }
            ListHit::Undo => self.undo_removal(window),
            ListHit::Drop(n) => self.remove_lines(window, id_of(n).into_iter().collect()),
            ListHit::Check(n) => nav.state.pick(list, n, mods.shift),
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
            self.change_site(&site, |own| prefs_lists::choose(own, topic, Some(first)));
            self.forget_told(&site, prefs_lists::permission_of(topic));
            self.settings_changed(window);
        }
        // Where it is now, whatever was being looked for.
        self.prefs_nav.state.search = TextField::new("", 200);
        self.prefs_nav.page = None;
        let page = self.prefs_page();
        if let Some(n) = page.list.as_ref().and_then(|list| list.find(&site)) {
            self.prefs_nav.put(PrefHit::List(ListHit::Line(n)));
            self.reveal_focus();
        }
    }

    /// Takes the entries `ids` out of the list of the page, for `Undo` to put back; extensions,
    /// which cannot be put back as they were, are asked about first.
    fn remove_lines(&mut self, window: &mut MakoAppWindow, ids: HashSet<String>) {
        let page = self.prefs_page();
        let Some(list) = page.list.as_ref().filter(|_| !ids.is_empty()) else {
            return;
        };
        let undo = match self.prefs_nav.place.clone() {
            Place::Pane(Pane::Extensions) => {
                let mut ids: Vec<String> = ids.into_iter().collect();
                ids.sort_unstable();
                return self.ask_remove_extensions(window, ids);
            }
            Place::Pane(Pane::Search) => {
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
                for (site, _) in &before {
                    self.forget_told(site, None);
                }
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

    fn ask_remove_extensions(&mut self, window: &mut MakoAppWindow, ids: Vec<String>) {
        let (Some(tab), Some(first)) = (self.tabs.active_id(), self.about.extensions.iter().find(|ext| ids.contains(&ext.id))) else {
            return;
        };
        let kind = AskKind::Remove(RemoveAsk { name: first.title.clone(), ids });
        self.sheets.retain(|sheet| !matches!(sheet.ask.kind, AskKind::Remove(_)));
        self.ask(window, Ask { request: 0, tab, url: String::new(), origin: String::new(), kind, message: String::new() });
    }

    /// Asks whether to remove the extension listed `n`th.
    pub(super) fn ask_remove_extension(&mut self, window: &mut MakoAppWindow, n: usize) {
        if let Some(ext) = self.about.extensions.get(n) {
            let ids = vec![ext.id.clone()];
            self.ask_remove_extensions(window, ids);
        }
    }

    pub(super) fn remove_answered(&mut self, asked: &RemoveAsk, answer: &Answer) {
        if *answer != Answer::Allow {
            return;
        }
        for id in &asked.ids {
            if let Some(n) = self.about.extensions.iter().position(|ext| ext.id == *id) {
                self.remove_extension(n);
            }
        }
        let still = self.reduced_motion();
        self.prefs_nav.state.choose(false, still);
        // The page of one that is gone has nothing to show.
        if matches!(&self.prefs_nav.place, Place::Extension(id) if asked.ids.contains(id)) {
            self.prefs_up();
        }
        self.damage.mark(Damage::Full);
    }
}

// The mouse.
impl SonariApp {
    /// The button went down on `hit` of the settings, or beside them all: a field there gets the
    /// keyboard, and the keyboard goes on from there. What it does waits for the button to go up on
    /// the same.
    pub(super) fn press_pref(&mut self, hit: Option<PrefHit>) {
        self.prefs_search_focused = hit == Some(PrefHit::Search);
        let nav = &mut self.prefs_nav;
        nav.pressed = hit;
        nav.ring = false;
        nav.leave_fields();
        let Some(hit) = hit else {
            return;
        };
        // The box and the "−" of a line are on the line.
        let on = match hit {
            PrefHit::List(ListHit::Check(n) | ListHit::Drop(n)) | PrefHit::Control(Key::Line(n)) => PrefHit::List(ListHit::Line(n)),
            other => other,
        };
        nav.focus = Some(on);
        nav.state.search_focused = on == PrefHit::List(ListHit::Search);
        nav.state.add_focused = on == PrefHit::List(ListHit::AddField);
    }

    /// Find, in the settings: the list's own search where there is one, else that of them all.
    pub(super) fn search_settings(&mut self) {
        let page = self.prefs_page();
        let geom = self.prefs_geom(&page);
        let own = self.prefs_nav.place.up().is_some() && geom.list.as_ref().is_some_and(|at| at.stops().contains(&ListHit::Search));
        self.focus_pref(if own { PrefHit::List(ListHit::Search) } else { PrefHit::Search });
        // A field shows that it is typed in by its caret.
        self.prefs_nav.ring = false;
    }
}

// The menu of a line.
impl SonariApp {
    /// The menu of what is at `(x, y)` in the list, when there is something: shown next.
    pub(super) fn list_menu_at(&mut self, x: f32, y: f32) -> bool {
        let (_, Some(PrefHit::List(ListHit::Line(n) | ListHit::Check(n) | ListHit::Drop(n)) | PrefHit::Control(Key::Line(n)))) = self.page_hit_at(x, y) else {
            return false;
        };
        let menu = self.line_menu(n).map(|menu| menu.pending((x, y), shell_ui::AnchorPlacement::Cursor));
        self.show_line_menu(n, menu)
    }

    fn show_line_menu(&mut self, n: usize, menu: Option<PendingMenu>) -> bool {
        let some = menu.is_some();
        if some {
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
            && !matches!(self.prefs_nav.place, Place::Pane(_))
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
            if !self.prefs_nav.state.choosing {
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
        stops.extend(geom.up.map(|_| PrefHit::Up));
        for (n, row) in page.groups.iter().flat_map(|g| &g.rows).enumerate() {
            if row.key != Key::Info {
                stops.push(PrefHit::Control(row.key));
            }
            if row.page.is_some() {
                stops.push(PrefHit::Page(n));
            }
        }
        if let (Some(list), Some(at)) = (&page.list, &geom.list) {
            let mut of_list = at.stops();
            if of_list.first() == Some(&ListHit::Search) {
                stops.push(PrefHit::List(of_list.remove(0)));
            }
            let own = [Key::ListShow, Key::ListOrder].into_iter().filter(|key| at.controls.iter().any(|(k, _, _)| k == key));
            stops.extend(own.map(PrefHit::Control));
            stops.extend(of_list.into_iter().map(PrefHit::List));
            // The lines are one stop: the one the keyboard was on, or the first.
            let was = self.prefs_nav.focus.and_then(|focus| match focus {
                PrefHit::List(ListHit::Line(n)) => list.lines().find(|&line| line == n),
                _ => None,
            });
            stops.extend(was.or_else(|| list.lines().next()).map(|n| PrefHit::List(ListHit::Line(n))));
        }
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

    fn focus_pref(&mut self, to: PrefHit) {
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
        let rect = match self.prefs_nav.focus {
            Some(PrefHit::List(hit)) => geom.list.as_ref().zip(page.list.as_ref()).and_then(|(at, list)| at.rect_of(list, hit)),
            Some(PrefHit::Control(key)) => geom.rows.iter().find(|(k, _, _)| *k == key).map(|(_, row, _)| *row),
            Some(PrefHit::Page(n)) => geom.rows.get(n).map(|(_, row, _)| *row),
            Some(PrefHit::Up) => geom.up,
            _ => None,
        };
        let Some(rect) = rect else {
            return;
        };
        let margin = 14.0 * self.scale;
        let (top, bottom) = (geom.content.y + margin, geom.content.bottom() - margin);
        if rect.y < top {
            self.prefs_scroll -= top - rect.y;
        } else if rect.bottom() > bottom {
            self.prefs_scroll += rect.bottom() - bottom;
        }
        self.prefs_scroll = self.prefs_scroll.clamp(0.0, (geom.height - geom.content.height).max(0.0));
    }

    fn scroll_prefs(&mut self, by: f32) {
        let page = self.prefs_page();
        let geom = self.prefs_geom(&page);
        self.prefs_scroll = (self.prefs_scroll + by).clamp(0.0, (geom.height - geom.content.height).max(0.0));
        self.damage.mark(Damage::Full);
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
        } else if state.choosing {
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
        // The homepage's field has its own keys, but for the one that goes on from it.
        let writing = self.pref_field.is_some();
        if mods.alt || (writing && key != vk::TAB) {
            return false;
        }
        match key {
            vk::TAB if !mods.ctrl => {
                if writing {
                    self.commit_homepage(window);
                    self.prefs_nav.focus = Some(PrefHit::Control(Key::Homepage));
                }
                self.tab_along(mods.shift);
                return true;
            }
            vk::ESCAPE => return self.prefs_escape(),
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
                    let first = self.prefs_stops(&page, &geom).into_iter().nth(2);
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
        let room = self.layout.page.height;
        let entry = |n: usize| page.list.as_ref().and_then(|list| list.entries.get(n));
        let some_go = lines.iter().any(|&n| entry(n).is_some_and(|entry| entry.goes));
        self.page_mods = mods;
        match key {
            A if mods.ctrl && some_go => {
                let still = self.reduced_motion();
                self.prefs_nav.state.choose(true, still);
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
            vk::UP | vk::DOWN => return self.arrow_along(window, key == vk::DOWN, line, &lines, mods),
            vk::LEFT | vk::RIGHT => {
                let Some(PrefHit::Control(key_of)) = self.prefs_nav.focus else {
                    return false;
                };
                return self.nudge_slider(window, key_of, key == vk::RIGHT);
            }
            vk::HOME | vk::END | vk::PAGE_UP | vk::PAGE_DOWN => {
                let down = matches!(key, vk::END | vk::PAGE_DOWN);
                let whole = matches!(key, vk::HOME | vk::END);
                match line {
                    Some(now) => {
                        let by = if whole { lines.len() } else { (room / (super::prefs_list::LINE_H * self.scale)) as usize }.max(2) as isize - 1;
                        if let Some(to) = beside(&lines, Some(now), if down { by } else { -by }) {
                            self.focus_pref(PrefHit::List(ListHit::Line(to)));
                        }
                    }
                    None => self.scroll_prefs(if whole { f32::MAX } else { room * 0.85 } * if down { 1.0 } else { -1.0 }),
                }
            }
            vk::DELETE => {
                let chosen = &self.prefs_nav.state.chosen;
                let ids: HashSet<String> = if chosen.is_empty() { line.and_then(entry).filter(|entry| entry.goes).map(|entry| entry.id.clone()).into_iter().collect() } else { chosen.clone() };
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
    fn arrow_along(&mut self, window: &mut MakoAppWindow, down: bool, line: Option<usize>, lines: &[usize], mods: WinModifiers) -> bool {
        let by = if down { 1 } else { -1 };
        match self.prefs_nav.focus {
            Some(PrefHit::List(ListHit::Line(_))) => {
                if !down && line.is_some() && line == lines.first().copied() {
                    // Up from the first goes back to what is over the lines.
                    self.tab_along(true);
                } else if let Some(to) = beside(lines, line, by) {
                    self.focus_pref(PrefHit::List(ListHit::Line(to)));
                    let page = self.prefs_page();
                    if mods.shift
                        && self.prefs_nav.state.choosing
                        && let Some(list) = &page.list
                    {
                        self.prefs_nav.state.pick(list, to, true);
                    }
                }
            }
            Some(PrefHit::Pane(pane)) => {
                let at = Pane::ALL.iter().position(|&p| p == pane).unwrap_or(0);
                let to = Pane::ALL[at.saturating_add_signed(by).min(Pane::ALL.len() - 1)];
                self.set_pane(to);
                self.focus_pref(PrefHit::Pane(to));
            }
            Some(PrefHit::Control(key)) => {
                if !self.nudge_slider(window, key, !down) {
                    self.tab_along(!down);
                }
            }
            Some(_) => self.tab_along(!down),
            None if down && !lines.is_empty() && self.prefs_nav.place.up().is_some() => self.focus_pref(PrefHit::List(ListHit::Line(lines[0]))),
            None => self.scroll_prefs(by as f32 * LINE_SCROLL * self.scale),
        }
        self.damage.mark(Damage::Full);
        true
    }

    /// Return or the space bar on a control: what a click there does.
    fn use_control(&mut self, window: &mut MakoAppWindow, key: Key) {
        if key == Key::Homepage {
            return self.edit_homepage();
        }
        if !self.open_control(key) {
            self.activate_pref(window, PrefHit::Control(key));
        }
    }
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
    fn removing_extensions_says_which_or_how_many() {
        let t = shell_core::i18n::sonari_strings_in(shell_core::Language::EnUs);
        let one = RemoveAsk { ids: vec!["a".into()], name: "Tradutor".into() }.words(t);
        assert!(one.0.contains("Tradutor"));
        let many = RemoveAsk { ids: vec!["a".into(), "b".into(), "c".into()], name: "Tradutor".into() }.words(t);
        assert!(many.0.contains('3') && !many.0.contains("Tradutor"));
    }
}
