//! What each list and each page inside a section of Sonari's settings has: the websites, one of
//! them, those with a choice of their own of one kind, what AutoFill keeps, the search engines and
//! the extensions. How a list looks and answers is in `prefs_list.rs`, and the panel of the websites
//! in `prefs_sites.rs`.

use std::collections::{BTreeSet, HashMap};

use mako_ui::cupertino as cup;
use shell_core::SonariStrings;
use shell_core::i18n::{counted, fill};
use shell_core::sonari::autofill::{AutoFillStore, Entry as Typed, Login, site_of};
use shell_core::sonari::downloads::format_size;
use shell_core::sonari::profiles::{self, Profile, Profiles, Symbol, Tint};
use shell_core::sonari::settings::{AutoPlay, NewPage, Permission, PopUps, SiteSettings, SonariSettings, ZOOM_STEPS, site_key};
use shell_core::sonari::site_list::Topic;
use shell_ui::WebIcon;

use super::dialog::permission_words;
use super::prefs::{self, About, Control, Group, Key, Pane, Row, button, group, index_of, info, leads, toggle, zoom_label};
use super::prefs_list::{Entry, List, Mark, Names, Opens, Order, Show};
use super::prefs_places::{Kept, Place};
use super::site_panel::{choice_label, kind_label};

/// The most lines of one kind the search of the settings shows before it offers them all.
const MOST_FOUND: usize = 6;
/// The most settings of a site that its line names; the others are counted.
const MOST_NAMED: usize = 3;

/// What a site keeps on this PC, as far as it is known.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SiteData {
    /// No page is open to ask through.
    #[default]
    Unknown,
    Counting,
    Known {
        cookies: usize,
        bytes: u64,
    },
}

/// What every site keeps on this PC, as far as it is known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum AllData {
    #[default]
    Unknown,
    Counting,
    /// Each site and how many cookies it has.
    Known(Vec<(String, usize)>),
}

/// Everything the pages of the settings tell.
pub(super) struct Facts<'a> {
    pub set: &'a SonariSettings,
    pub t: &'a SonariStrings,
    pub about: &'a About,
    pub kept: &'a AutoFillStore,
    /// How many times each site was visited, and when it last was.
    pub visits: &'a HashMap<String, (u32, i64)>,
    /// The sites open in the tabs of every window.
    pub open: &'a BTreeSet<String>,
    pub data: SiteData,
    pub all_data: &'a AllData,
    /// The site of the page was just set back as every other, which can be undone.
    pub restored: bool,
    /// Whose the extensions and the sites' data are, when there are several profiles.
    pub whose: String,
}

/// How a place is laid out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Style {
    /// Cards one under another, with a heading: what is a list, or has more than a form can hold.
    #[default]
    Cards,
    /// Safari's: the names on the left of an axis and what they set on its right, all of it seen.
    Form,
    /// Three marks, a few words in the middle and a button.
    Intro,
    /// One card that says what there is elsewhere, and the button that goes there.
    Notice,
    /// A few large words on a panel, the button for what they tell and the other ways to it.
    Explore,
    /// A list in a box of its own on a panel, with what can be done under it.
    Boxed,
}

/// What stands before a name beside the page.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum SideMark {
    Topic(Topic),
    Sites,
    Add,
    Extension(String, bool),
    /// Its symbol, its colour and whether it is the first one, which has none until it is given one.
    Profile(Symbol, Tint, bool),
}

/// One of the pages listed beside the one shown.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SideItem {
    pub place: Place,
    pub mark: SideMark,
    pub label: String,
    /// What is said over it, when it is the first of its kind.
    pub head: String,
    /// The box before it, which turns it on.
    pub check: Option<bool>,
}

/// The pages of a section that has several, beside the one shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Side {
    pub items: Vec<SideItem>,
    pub chosen: Option<usize>,
    /// The buttons under them that add one and take the chosen one away; the second waits for one
    /// that can go.
    pub adds: bool,
    pub removes: bool,
}

/// A place of the settings as shown.
#[derive(Clone, Debug, Default)]
pub(super) struct Page {
    pub title: String,
    pub mark: Option<Mark>,
    pub style: Style,
    pub side: Option<Side>,
    /// What it is about, under its title.
    pub about: String,
    pub groups: Vec<Group>,
    /// Always the last thing on it.
    pub list: Option<List>,
    /// What the question mark in the corner tells; nothing where there is none.
    pub help: String,
    /// The buttons of a form that open pages are one under another, and small.
    pub columns: bool,
    /// The pop-ups of a form are all as wide as one another.
    pub even: bool,
    /// How much lower than the others' its first row is, in DIPs: as Safari has it in each.
    pub top: f32,
    /// What is said over the pages listed and the one shown.
    pub over: String,
    /// The halves it is in, each a place of its own, and the one shown.
    pub halves: Vec<(String, Place)>,
    pub half: usize,
}

impl Page {
    /// The row of `key`, of a section or of the list.
    pub(super) fn row(&self, key: Key, t: &SonariStrings) -> Option<Row> {
        let row = self.groups.iter().flat_map(|g| &g.rows).find(|row| row.key == key).cloned();
        row.or_else(|| self.list.as_ref()?.row(key, t))
    }

    /// What the `n`th row of its groups leads to.
    pub(super) fn leads(&self, n: usize) -> Option<&Place> {
        let row = self.groups.iter().flat_map(|g| &g.rows).nth(n)?;
        row.page.as_ref().map(|(place, _)| place)
    }

    /// What the keyboard goes on from when the row of `key`, where it was, is no longer there:
    /// cleared, put back as the other sites or undone.
    pub(super) fn instead_of(&self, key: Key) -> Option<Key> {
        let has = |key: Key| self.groups.iter().flat_map(|g| &g.rows).any(|row| row.key == key);
        if has(key) {
            return None;
        }
        let first = match key {
            Key::SiteRestore => Key::SiteUndo,
            Key::SiteUndo => Key::SiteRestore,
            Key::AppRemove(n) => Key::AppRemove(n.saturating_sub(1)),
            Key::SiteClear => Key::SiteOpen,
            _ => return None,
        };
        [first, Key::SiteOpen].into_iter().find(|&key| has(key))
    }
}

pub(super) fn topic_label(t: &SonariStrings, topic: Topic) -> &'static str {
    match topic {
        Topic::Zoom => t.site_page_zoom,
        Topic::Reader => t.reader_name,
        Topic::Darken => t.topic_darken,
        Topic::AutoPlay => t.site_auto_play,
        Topic::PopUps => t.site_pop_ups,
        Topic::Trackers => t.privacy_trackers,
        Topic::Translation => t.translation,
        Topic::Apps => t.site_apps,
        Topic::Profile => t.topic_profile,
        Topic::Permission(kind) => kind_label(t, kind),
    }
}

/// What a site can be set to of `topic`, in the pop-up's order; none when that is no pop-up.
fn choices(t: &SonariStrings, topic: Topic, all: &Profiles) -> Vec<String> {
    match topic {
        Topic::Zoom => ZOOM_STEPS.iter().map(|&zoom| zoom_label(zoom)).collect(),
        Topic::Reader | Topic::Darken => vec![t.choice_on.to_string(), t.choice_off.to_string()],
        Topic::AutoPlay => [t.allow_all_auto_play, t.stop_media_with_sound, t.never_auto_play].map(str::to_string).into(),
        Topic::PopUps => [t.block_and_notify, t.block, t.allow].map(str::to_string).into(),
        Topic::Permission(_) => Permission::ALL.map(|p| choice_label(t, p).to_string()).into(),
        Topic::Profile => std::iter::once(t.profile_recent).chain(all.all().map(|profile| profile_name(profile, t))).map(str::to_string).collect(),
        Topic::Translation => [t.tr_site_offer, t.tr_site_never].map(str::to_string).into(),
        Topic::Trackers | Topic::Apps => Vec::new(),
    }
}

fn zoom_step(zoom: f64) -> usize {
    let far = |n: usize| (ZOOM_STEPS[n] - zoom).abs();
    (0..ZOOM_STEPS.len()).min_by(|&a, &b| far(a).total_cmp(&far(b))).unwrap_or(0)
}

/// Which of [`choices`] `own` has, when it has one of its own.
fn chosen(own: &SiteSettings, topic: Topic, all: &Profiles) -> Option<usize> {
    match topic {
        Topic::Zoom => own.zoom.map(zoom_step),
        Topic::Reader => own.reader.map(|on| usize::from(!on)),
        Topic::Darken => own.darken.map(|on| usize::from(!on)),
        Topic::AutoPlay => own.auto_play.map(|v| index_of(&AutoPlay::ALL, v)),
        Topic::PopUps => own.pop_ups.map(|v| index_of(&PopUps::ALL, v)),
        Topic::Permission(kind) => own.permission(kind).map(|v| index_of(&Permission::ALL, v)),
        Topic::Profile => own.opens_in.as_ref().and_then(|id| all.all().position(|profile| profile.id == *id)).map(|n| n + 1),
        Topic::Translation => own.keep_language.then_some(1),
        Topic::Trackers | Topic::Apps => None,
    }
}

/// Which of [`choices`] every other site gets.
fn default_choice(set: &SonariSettings, topic: Topic) -> usize {
    match topic {
        Topic::Zoom => zoom_step(set.page_zoom),
        Topic::Reader => usize::from(!set.reader.always),
        Topic::Darken => usize::from(!set.darken),
        Topic::AutoPlay => index_of(&AutoPlay::ALL, set.auto_play),
        Topic::PopUps => index_of(&PopUps::ALL, set.pop_ups),
        Topic::Permission(kind) => index_of(&Permission::ALL, set.default_permission(kind)),
        Topic::Trackers | Topic::Apps | Topic::Profile | Topic::Translation => 0,
    }
}

/// Sets `site` to choice `index` of `topic`; none goes back to what every other site gets.
pub(super) fn choose(site: &mut SiteSettings, topic: Topic, index: Option<usize>, all: &Profiles) {
    let Some(index) = index else {
        return site.forget(topic);
    };
    match topic {
        Topic::Zoom => site.zoom = ZOOM_STEPS.get(index).copied(),
        Topic::Reader => site.reader = Some(index == 0),
        Topic::Darken => site.darken = Some(index == 0),
        Topic::AutoPlay => site.auto_play = AutoPlay::ALL.get(index).copied(),
        Topic::PopUps => site.pop_ups = PopUps::ALL.get(index).copied(),
        Topic::Permission(kind) => site.set_permission(kind, Permission::ALL.get(index).copied()),
        Topic::Trackers => site.allow_trackers = index == 0,
        Topic::Translation => site.keep_language = index == 1,
        Topic::Profile => site.opens_in = index.checked_sub(1).and_then(|n| all.all().nth(n)).map(|profile| profile.id.clone()),
        Topic::Apps => {}
    }
}

/// What a site added by hand to those with a choice of their own of `topic` starts with: one that
/// every other site does not get.
pub(super) fn first_choice(set: &SonariSettings, topic: Topic) -> usize {
    let usual = default_choice(set, topic);
    let other = |wanted: usize, instead: usize| if usual == wanted { instead } else { wanted };
    match topic {
        Topic::Zoom if usual + 1 < ZOOM_STEPS.len() => usual + 1,
        Topic::Zoom => usual - 1,
        Topic::Reader | Topic::Darken => other(0, 1),
        Topic::AutoPlay => other(0, 2),
        Topic::PopUps => other(2, 1),
        Topic::Permission(_) => other(index_of(&Permission::ALL, Permission::Allow), index_of(&Permission::ALL, Permission::Deny)),
        Topic::Profile | Topic::Translation => 1,
        Topic::Trackers | Topic::Apps => 0,
    }
}

/// What a site has of its own, in few words: `Zoom: 125%, Câmera: Permitir`.
fn summary(t: &SonariStrings, own: &SiteSettings, profiles: &Profiles) -> String {
    let all = own.own();
    let mut said: Vec<String> = all
        .iter()
        .take(MOST_NAMED)
        .map(|&topic| {
            let label = topic_label(t, topic);
            match chosen(own, topic, profiles).and_then(|n| choices(t, topic, profiles).into_iter().nth(n)) {
                // "Never Translate" says by itself what it is about.
                Some(value) if topic == Topic::Translation => value,
                Some(value) => fill(t.list_pair, &[&label, &value]),
                None => label.to_string(),
            }
        })
        .collect();
    if all.len() > MOST_NAMED {
        said.push(format!("+{}", all.len() - MOST_NAMED));
    }
    if said.is_empty() { t.site_as_others.to_string() } else { said.join(", ") }
}

fn sites_named(t: &SonariStrings, count: usize) -> String {
    counted(count, t.list_sites_one, t.list_sites)
}

/// How many sites have a choice of their own of `topic`.
fn with_own(set: &SonariSettings, topic: Topic) -> usize {
    set.sites.values().filter(|own| own.has(topic)).count()
}

/// The row of a kind of setting, which opens the sites with a choice of their own of it.
pub(super) fn of_topic(row: Row, topic: Topic, set: &SonariSettings, t: &SonariStrings) -> Row {
    let count = with_own(set, topic);
    leads(row, Place::Topic(topic), if count == 0 { String::new() } else { sites_named(t, count) })
}

fn site_names(t: &SonariStrings) -> Names {
    Names { one: t.list_sites_one, many: t.list_sites, search: t.list_search_sites, empty: t.no_configured_websites, empty_detail: t.sites_none_detail, glyph: cup::GLOBE }
}

fn site_entry(site: &str, facts: &Facts<'_>) -> Entry {
    let own = facts.set.sites.get(site);
    let (uses, last) = facts.visits.get(site).copied().unwrap_or_default();
    Entry {
        opens: Opens::Place(Place::Site(site.to_string())),
        goes: own.is_some(),
        aside: own.is_none(),
        own: own.map(SiteSettings::own).unwrap_or_default(),
        open_now: facts.open.contains(site),
        uses,
        last,
        ..Entry::new(site, Mark::Site(site.to_string()), site)
    }
}

/// Every site with settings of its own, those open now first.
fn every_site(facts: &Facts<'_>) -> List {
    let t = facts.t;
    let sites: BTreeSet<&String> = facts.set.sites.keys().chain(facts.open).collect();
    let entries: Vec<Entry> = sites
        .into_iter()
        .map(|site| {
            let mut entry = site_entry(site, facts);
            entry.detail = facts.set.sites.get(site).map_or_else(|| t.site_as_others.to_string(), |own| summary(t, own, &facts.set.profiles));
            entry.part = usize::from(!entry.open_now);
            entry
        })
        .collect();
    let mut shows = vec![(Show::All, t.list_all.to_string())];
    if !facts.open.is_empty() {
        shows.push((Show::OpenNow, t.list_open_now.to_string()));
    }
    for topic in Topic::ALL {
        let count = with_own(facts.set, topic);
        if count > 0 {
            shows.push((Show::Own(topic), fill(t.list_of_kind, &[&topic_label(t, topic), &count])));
        }
    }
    List {
        parts: [t.list_open_now, t.configured_websites].map(str::to_string).into(),
        boxed: true,
        orders: vec![Order::Name, Order::Own, Order::Uses, Order::Recent],
        shows,
        add: Some(t.list_add_site),
        ..List::new(site_names(t), entries)
    }
}

/// The sites with a choice of their own of `topic`, those open now first, which can be given one
/// here.
fn sites_with(topic: Topic, facts: &Facts<'_>) -> List {
    let (t, set) = (facts.t, facts.set);
    let answers = choices(t, topic, &set.profiles);
    let listed = |site: &&String| {
        let can = !matches!(topic, Topic::Trackers | Topic::Apps);
        set.sites.get(*site).is_some_and(|own| own.has(topic)) || (can && facts.open.contains(*site))
    };
    let sites: BTreeSet<&String> = set.sites.keys().chain(facts.open).filter(listed).collect();
    let entries: Vec<Entry> = sites
        .into_iter()
        .map(|site| {
            let own = set.sites.get(site);
            let mut entry = site_entry(site, facts);
            let has = own.is_some_and(|own| own.has(topic));
            let at = own.and_then(|own| chosen(own, topic, &set.profiles));
            entry.goes = has;
            entry.aside = !has;
            if !answers.is_empty() {
                entry.control = Some(Control::Choice(answers.clone(), at.unwrap_or_else(|| default_choice(set, topic))));
            }
            if has && topic == Topic::Apps {
                entry.detail = own.map(|own| own.apps.join(", ")).unwrap_or_default();
            }
            entry.part = usize::from(!entry.open_now || answers.is_empty());
            entry
        })
        .collect();
    let names = Names { empty: t.topic_none, empty_detail: t.topic_none_detail, ..site_names(t) };
    List {
        parts: [t.list_open_now, t.configured_websites].map(str::to_string).into(),
        boxed: true,
        orders: vec![Order::Name, Order::Uses, Order::Recent],
        add: (topic != Topic::Apps).then_some(t.list_add_site),
        ..List::new(names, entries)
    }
}

/// The kinds of settings of the websites beside each of their pages: Safari's first, in its order,
/// then those only Sonari has.
fn websites_side(place: &Place, t: &SonariStrings, several: bool) -> Side {
    // With one profile there is none to choose.
    let there: Vec<Topic> = Topic::ALL.into_iter().filter(|topic| several || *topic != Topic::Profile).collect();
    let own = there.iter().position(|topic| *topic == Topic::Apps).unwrap_or(there.len());
    let topic = |topic: &Topic| SideItem { place: Place::Topic(*topic), mark: SideMark::Topic(*topic), label: topic_label(t, *topic).to_string(), head: String::new(), check: None };
    let mut items: Vec<SideItem> = there.iter().map(topic).collect();
    items.insert(own, SideItem { place: Place::Sites, mark: SideMark::Sites, label: t.sites_all.to_string(), head: t.sites_more.to_string(), check: None });
    if let Some(first) = items.first_mut() {
        first.head = t.pane_general.to_string();
    }
    let on = if matches!(place, Place::Site(_)) { &Place::Sites } else { place };
    Side { chosen: items.iter().position(|item| item.place == *on), items, ..Side::default() }
}

/// What is said over the sites with a choice of their own of `topic`.
fn topic_words(t: &SonariStrings, topic: Topic) -> String {
    let said = match topic {
        Topic::Reader => t.sites_reader,
        Topic::Zoom => t.sites_zoom,
        Topic::Darken => t.sites_darken,
        Topic::AutoPlay => t.sites_auto_play,
        Topic::PopUps => t.sites_pop_ups,
        Topic::Trackers => t.topic_trackers_note,
        Topic::Translation => t.sites_translation,
        Topic::Apps => t.topic_apps_note,
        Topic::Profile => t.sites_profile,
        Topic::Permission(kind) => return fill(t.sites_may, &[&permission_words(t, kind)]),
    };
    said.to_string()
}

fn topic_page(topic: Topic, facts: &Facts<'_>) -> Page {
    let (t, set) = (facts.t, facts.set);
    let first = group("", prefs::default_row(topic, set, t).into_iter().collect());
    let help = match topic {
        Topic::Darken => format!("{}\n\n{}", t.topic_darken_note, t.help_websites),
        Topic::Profile => t.topic_profile_note.to_string(),
        _ => String::new(),
    };
    Page { title: topic_label(t, topic).to_string(), style: Style::Boxed, about: topic_words(t, topic), groups: vec![first], list: Some(sites_with(topic, facts)), help, ..Page::default() }
}

/// What the question mark of a section tells.
fn help_of(t: &SonariStrings, pane: Pane) -> String {
    let said = match pane {
        Pane::General => t.help_general,
        Pane::Appearance => t.help_appearance,
        Pane::Tabs => t.help_tabs,
        Pane::AutoFill => return format!("{}\n\n{}", t.help_autofill, t.forms_note),
        Pane::Search => t.help_search,
        Pane::Security => t.help_security,
        Pane::Privacy => t.help_privacy,
        Pane::Websites => t.help_websites,
        Pane::Extensions => t.help_extensions,
        Pane::Apps => t.help_apps,
        Pane::Advanced => t.help_advanced,
        // These say on the page itself what they are.
        Pane::Passwords | Pane::Profiles | Pane::About => "",
    };
    said.to_string()
}

/// Every setting one site can have, to change there.
fn site_page(site: &str, facts: &Facts<'_>) -> Page {
    let (t, set) = (facts.t, facts.set);
    let none = SiteSettings::default();
    let own = set.sites.get(site).unwrap_or(&none);
    let pick = |topic: Topic| {
        let all = choices(t, topic, &set.profiles);
        let usual = all.get(default_choice(set, topic)).cloned().unwrap_or_default();
        let list = std::iter::once(fill(t.site_usual, &[&usual])).chain(all).collect();
        Row::new(Key::Own(topic), topic_label(t, topic), Control::Choice(list, chosen(own, topic, &set.profiles).map_or(0, |n| n + 1)))
    };
    let mut look = group("", vec![pick(Topic::Zoom), pick(Topic::Reader), pick(Topic::Darken), pick(Topic::AutoPlay), pick(Topic::PopUps)]);
    // Offered is what every other site is.
    let at = chosen(own, Topic::Translation, &set.profiles).unwrap_or(0);
    look.rows.push(Row::new(Key::Own(Topic::Translation), t.translation, Control::Choice(choices(t, Topic::Translation, &set.profiles), at)));
    if set.profiles.several() {
        // As every other is one of these already.
        let list = choices(t, Topic::Profile, &set.profiles);
        let at = chosen(own, Topic::Profile, &set.profiles).unwrap_or(0);
        look.rows.push(Row::new(Key::Own(Topic::Profile), t.topic_profile, Control::Choice(list, at)));
    }
    let kinds = Topic::ALL.into_iter().filter(|topic| matches!(topic, Topic::Permission(_)));
    let permissions = group(t.permissions_title, kinds.map(pick).collect());
    let mut trackers = group(t.pane_privacy, vec![toggle(Key::Own(Topic::Trackers), t.site_let_trackers, own.allow_trackers)]);
    if !set.block_trackers {
        trackers.note = t.site_trackers_all.to_string();
    }
    let mut groups = vec![look, permissions, trackers];
    if !own.apps.is_empty() {
        let rows = own.apps.iter().enumerate().map(|(n, app)| button(Key::AppRemove(n), app, t.menu_remove)).collect();
        groups.push(group(t.site_apps, rows));
    }
    let mark = t.decimal_mark.chars().next().unwrap_or('.');
    let kept = match facts.data {
        SiteData::Unknown => info(t.site_keeps, ""),
        SiteData::Counting => info(t.site_keeps, t.site_counting),
        SiteData::Known { cookies: 0, bytes: 0 } => info(t.site_keeps, t.site_keeps_none),
        SiteData::Known { cookies, bytes } => {
            let cookies = counted(cookies, t.site_cookies_one, t.site_cookies_many);
            let said = if bytes == 0 { cookies } else { fill(t.site_keeps_both, &[&cookies, &format_size(bytes, mark)]) };
            button(Key::SiteClear, &fill(t.list_pair, &[&t.site_keeps, &said]), t.site_clear)
        }
    };
    let mut data = group(t.site_data, vec![kept]);
    data.note = if facts.data == SiteData::Unknown { t.site_keeps_closed } else { t.site_keeps_note }.to_string();
    groups.push(data);
    let mut last = vec![button(Key::SiteOpen, t.site_visit, t.open_button_now)];
    if facts.restored {
        last.push(button(Key::SiteUndo, t.site_restored, t.ctx_undo));
    } else if *own != none {
        last.push(button(Key::SiteRestore, t.site_restore, t.site_restore_now));
    }
    groups.push(group("", last));
    Page { title: site.to_string(), mark: Some(Mark::Site(site.to_string())), groups, ..Page::default() }
}

pub(super) fn login_id(login: &Login) -> String {
    format!("{}\n{}", login.origin, login.username)
}

pub(super) fn typed_id(typed: &Typed) -> String {
    format!("{}\n{}", typed.key, typed.value)
}

/// What a kept form entry is of: an email address, a phone number, a field by its name.
fn typed_label(t: &SonariStrings, key: &str) -> String {
    let known = match key {
        "email" => t.form_email,
        "tel" => t.form_phone,
        "name" => t.form_name,
        "given-name" => t.form_given_name,
        "family-name" => t.form_family_name,
        "organization" => t.form_company,
        "street-address" => t.form_street,
        "address-level2" => t.form_city,
        "postal-code" => t.form_postal_code,
        "country" => t.form_country,
        "username" => t.ask_user,
        other => return fill(t.form_field, &[&other.trim_start_matches("field:")]),
    };
    known.to_string()
}

pub(super) fn kept_title(t: &SonariStrings, kept: Kept) -> &'static str {
    match kept {
        Kept::Passwords => t.autofill_logins_row,
        Kept::Entries => t.kept_entries,
        Kept::Never => t.kept_never,
    }
}

fn kept_page(kept: Kept, facts: &Facts<'_>) -> Page {
    let (t, store) = (facts.t, facts.kept);
    let site_mark = |origin: &str| Mark::Site(site_key(origin).unwrap_or_default());
    let mut first = group("", Vec::new());
    let (names, entries, orders) = match kept {
        Kept::Passwords => {
            first = prefs::groups(Pane::Passwords, facts.set, t, facts.about).into_iter().next().unwrap_or_default();
            let entry = |login: &Login| Entry {
                detail: if login.username.is_empty() { t.password_no_user.to_string() } else { login.username.clone() },
                goes: true,
                uses: login.uses,
                last: login.last,
                ..Entry::new(login_id(login), site_mark(&login.origin), site_of(&login.origin))
            };
            let names = Names { one: t.list_passwords_one, many: t.list_passwords, search: t.list_search_passwords, empty: t.passwords_none, empty_detail: t.passwords_none_detail, glyph: cup::LOCK_FILL };
            (names, store.logins.iter().map(entry).collect(), vec![Order::Name, Order::Uses, Order::Recent])
        }
        Kept::Entries => {
            first.rows.push(toggle(Key::AutofillForms, t.autofill_forms, facts.set.autofill_forms));
            let entry = |typed: &Typed| Entry {
                detail: typed_label(t, &typed.key),
                goes: true,
                uses: typed.uses,
                last: typed.last,
                ..Entry::new(typed_id(typed), Mark::Glyph(cup::PENCIL), typed.value.replace(['\r', '\n'], " "))
            };
            let names = Names { one: t.list_entries_one, many: t.list_entries, search: t.list_search_entries, empty: t.entries_none, empty_detail: t.entries_none_detail, glyph: cup::PENCIL };
            (names, store.entries.iter().map(entry).collect(), vec![Order::Name, Order::Uses, Order::Recent])
        }
        Kept::Never => {
            first.note = t.kept_never_note.to_string();
            let entry = |origin: &String| Entry { goes: true, ..Entry::new(origin.clone(), site_mark(origin), site_of(origin)) };
            let names = Names { empty: t.never_none, empty_detail: t.never_none_detail, ..site_names(t) };
            (names, store.never.iter().map(entry).collect(), vec![Order::Name])
        }
    };
    let list = List { orders, ..List::new(names, entries) };
    let title = if kept == Kept::Passwords { t.pane_passwords } else { kept_title(t, kept) };
    Page { title: title.to_string(), groups: vec![first], list: Some(list), ..Page::default() }
}

/// The engines added by hand, by what each is known by in the list.
pub(super) fn engine_id(engine: &shell_core::sonari::settings::CustomEngine) -> String {
    format!("{}\n{}", engine.address, engine.name)
}

fn engines(facts: &Facts<'_>) -> Page {
    let (t, set) = (facts.t, facts.set);
    let entries = set
        .custom_engines
        .iter()
        .enumerate()
        .map(|(n, engine)| Entry {
            detail: engine.address.clone(),
            control: Some(if set.custom_engine == Some(n) { Control::Info(t.engine_in_use.to_string()) } else { Control::Button(t.engine_use.to_string()) }),
            opens: Opens::Edit,
            goes: true,
            ..Entry::new(engine_id(engine), Mark::Site(site_key(&engine.address).unwrap_or_default()), engine.name.clone())
        })
        .collect();
    let names = Names { one: t.list_engines_one, many: t.list_engines, search: t.list_search_engines, empty: t.engines_none, empty_detail: "", glyph: cup::SEARCH };
    let list = List { add: Some(t.engine_add), ..List::new(names, entries) };
    Page { title: t.engines_custom_title.to_string(), about: t.engine_note.to_string(), list: Some(list), ..Page::default() }
}

/// The sites searched in from the address field, the last one learned first.
fn quick(facts: &Facts<'_>) -> Page {
    let t = facts.t;
    let entry = |quick: &shell_core::sonari::settings::QuickSite| Entry {
        detail: quick.address.clone(),
        goes: true,
        ..Entry::new(quick.site.clone(), Mark::Site(site_key(&quick.address).unwrap_or_default()), quick.site.clone())
    };
    let names = Names { empty: t.quick_none, empty_detail: "", ..site_names(t) };
    let list = List::new(names, facts.set.quick_sites.iter().map(entry).collect());
    Page { title: t.quick_title.to_string(), about: t.quick_note.to_string(), list: Some(list), ..Page::default() }
}

/// What every site keeps here, those with the most first.
fn every_data(facts: &Facts<'_>) -> Page {
    let t = facts.t;
    let (sites, empty): (&[(String, usize)], &str) = match facts.all_data {
        AllData::Known(sites) => (sites, t.data_none),
        AllData::Counting => (&[], t.site_counting),
        AllData::Unknown => (&[], t.data_closed),
    };
    let entry = |(site, cookies): &(String, usize)| Entry {
        detail: counted(*cookies, t.site_cookies_one, t.site_cookies_many),
        goes: true,
        uses: u32::try_from(*cookies).unwrap_or(u32::MAX),
        ..Entry::new(site.clone(), Mark::Site(site.clone()), site.clone())
    };
    let names = Names { empty, empty_detail: "", ..site_names(t) };
    let list = List::new(names, sites.iter().map(entry).collect());
    Page { title: t.data_title.to_string(), about: t.data_note.to_string(), list: Some(list), ..Page::default() }
}

/// What `profile` is called: the first one may never have been given a name.
pub(super) fn profile_name<'a>(profile: &'a Profile, t: &'a SonariStrings) -> &'a str {
    if profile.name.is_empty() { t.profile_first } else { &profile.name }
}

/// The profiles beside the page of `id`: of its `extensions`, those of each.
fn profiles_side(id: &str, extensions: bool, facts: &Facts<'_>) -> Side {
    let all = &facts.set.profiles;
    let item = |profile: &Profile| {
        let (id, first) = (profile.id.clone(), profile.id == profiles::FIRST);
        let name = profile_name(profile, facts.t);
        SideItem {
            place: if extensions { Place::ProfileExtensions(id) } else { Place::Profile(id) },
            mark: SideMark::Profile(profile.symbol, profile.tint, first),
            label: if first { fill(facts.t.profile_default, &[&name]) } else { name.to_string() },
            head: String::new(),
            check: None,
        }
    };
    Side {
        items: all.all().map(item).collect(),
        chosen: all.all().position(|profile| profile.id == id),
        adds: all.others.len() < profiles::MOST,
        removes: id != profiles::FIRST,
    }
}

/// Which Favorites `profile` shows, in the order they are chosen from: its own and the first one's
/// (of the first, only these), then the first one's `folders`. And which it has now.
fn favorites_of(profile: &Profile, first: &str, folders: &[(u64, String)], t: &SonariStrings) -> (Vec<String>, usize) {
    let mut all = if profile.id == profiles::FIRST { vec![t.start_favorites.to_string()] } else { vec![t.profile_favorites_own.to_string(), fill(t.profile_favorites_shared, &[&first])] };
    let whole = all.len();
    let at = folders.iter().position(|&(id, _)| id == profile.start_folder);
    all.extend(folders.iter().map(|(_, name)| name.clone()));
    let theirs = profile.id == profiles::FIRST || profile.shares_favorites;
    (all, if theirs { at.map_or(whole - 1, |n| whole + n) } else { 0 })
}

/// How many of [`favorites_of`] are no folder.
pub(super) fn whole_favorites(id: &str) -> usize {
    if id == profiles::FIRST { 1 } else { 2 }
}

/// Gives `profile` the `index`th of [`favorites_of`].
pub(super) fn choose_favorites(profile: &mut Profile, index: usize, folders: &[(u64, String)]) {
    let folder = index.checked_sub(whole_favorites(&profile.id)).and_then(|n| folders.get(n)).map_or(0, |(id, _)| *id);
    let theirs = profile.id == profiles::FIRST || index > 0;
    // Going back to its own, the folder was one of the others.
    if theirs || profile.shares_favorites {
        profile.start_folder = folder;
    }
    profile.shares_favorites = theirs && profile.id != profiles::FIRST;
}

/// A profile: what tells it from the others and what it opens with, or its `extensions`.
fn profile_page(id: &str, extensions: bool, facts: &Facts<'_>) -> Page {
    let (t, set) = (facts.t, facts.set);
    let Some(profile) = set.profiles.get(id).filter(|_| set.profiles.several()) else {
        return section(Pane::Profiles, facts);
    };
    let first = profile_name(&set.profiles.first, t);
    let mut page = Page {
        title: profile_name(profile, t).to_string(),
        style: if extensions { Style::Cards } else { Style::Form },
        over: t.profile_note.to_string(),
        halves: vec![(t.pane_general.to_string(), Place::Profile(id.to_string())), (t.pane_extensions.to_string(), Place::ProfileExtensions(id.to_string()))],
        half: usize::from(extensions),
        help: fill(t.help_profiles, &[&first, &t.topic_profile, &t.pane_websites]),
        even: true,
        top: 9.0,
        ..Page::default()
    };
    if extensions {
        page.list = Some(own_extensions(facts));
        return page;
    }
    let (shown, at) = favorites_of(profile, first, &facts.about.first_folders, t);
    let glyph = if at < whole_favorites(id) { WebIcon::Star } else { WebIcon::Folder };
    let opens = |key: Key, label: &str, now: Option<NewPage>| {
        let all = std::iter::once(t.profile_as_general).chain(prefs::new_page_names(t)).map(str::to_string).collect();
        Row::new(key, label, Control::Choice(all, now.map_or(0, |page| index_of(&prefs::NEW_PAGES, page) + 1)))
    };
    page.groups = vec![
        group(
            "",
            vec![
                Row::new(Key::ProfileName, t.profile_name, Control::Text),
                Row::new(Key::ProfileSymbol, t.profile_symbol, Control::Symbols(profile.symbol)),
                Row::new(Key::ProfileTint, t.profile_tint, Control::Tints(profile.tint)),
                Row::new(Key::ProfileFavorites, t.profile_favorites, Control::Choice(shown, at)).with_glyph(glyph),
            ],
        ),
        group("", vec![opens(Key::ProfileWindows, t.new_windows_open_with, profile.new_windows), opens(Key::ProfileTabs, t.new_tabs_open_with, profile.new_tabs)]),
    ];
    page
}

/// The extensions of the profile whose page is shown, each with the box that turns it on.
fn own_extensions(facts: &Facts<'_>) -> List {
    let t = facts.t;
    let entry = |ext: &prefs::ExtensionRow| Entry {
        detail: ext.description.clone(),
        control: Some(Control::Toggle(ext.enabled)),
        opens: Opens::Place(Place::Extension(ext.id.clone())),
        ..Entry::new(ext.id.clone(), Mark::Extension(ext.id.clone(), ext.enabled), ext.title.clone())
    };
    // Until the engine says which there are, there is nothing to say of them.
    let empty = if facts.about.listing { "" } else { t.ext_none };
    List::new(Names { empty, ..extension_names(t) }, facts.about.extensions.iter().map(entry).collect())
}

fn extension_names(t: &SonariStrings) -> Names {
    Names { one: t.list_extensions_one, many: t.list_extensions, search: t.list_search_extensions, empty: t.ext_none, empty_detail: "", glyph: cup::SQUARE_GRID_2X2 }
}

/// The way to more extensions and those there are, beside each of their pages.
fn extensions_side(place: &Place, facts: &Facts<'_>) -> Side {
    let t = facts.t;
    let add = SideItem { place: Place::Pane(Pane::Extensions), mark: SideMark::Add, label: t.ext_add_side.to_string(), head: String::new(), check: None };
    let own = facts.about.extensions.iter().enumerate().map(|(n, ext)| SideItem {
        place: Place::Extension(ext.id.clone()),
        mark: SideMark::Extension(ext.id.clone(), ext.enabled),
        label: ext.title.clone(),
        head: if n == 0 { t.ext_installed.to_string() } else { String::new() },
        check: Some(ext.enabled),
    });
    let items: Vec<SideItem> = std::iter::once(add).chain(own).collect();
    let chosen = if *place == Place::Offers { Some(0) } else { items.iter().position(|item| item.place == *place) };
    Side { items, chosen, ..Side::default() }
}

fn offers(facts: &Facts<'_>) -> Page {
    let t = facts.t;
    let entries = facts
        .about
        .elsewhere
        .iter()
        .map(|offer| {
            let from = offer.browsers.join(", ");
            Entry {
                detail: if offer.description.is_empty() { from } else { fill(t.list_pair, &[&from, &offer.description]) },
                // One added takes no click, nor does any while another is on its way.
                control: Some(if offer.added {
                    Control::Info(t.ext_here.to_string())
                } else if facts.about.adding {
                    Control::Info(t.ext_waits.to_string())
                } else {
                    Control::Button(t.ext_add.to_string())
                }),
                ..Entry::new(offer.icon.clone(), Mark::Extension(offer.icon.clone(), true), offer.name.clone())
            }
        })
        .collect();
    let about = if facts.about.extension_status.is_empty() { t.ext_from_note.to_string() } else { facts.about.extension_status.clone() };
    let names = Names { empty: t.offers_none, empty_detail: t.offers_none_detail, ..extension_names(t) };
    Page { title: t.ext_from_browsers.to_string(), about, list: Some(List::new(names, entries)), ..Page::default() }
}

fn extension_page(id: &str, facts: &Facts<'_>) -> Page {
    let t = facts.t;
    let Some((n, ext)) = facts.about.extensions.iter().enumerate().find(|(_, ext)| ext.id == id) else {
        return Page { title: t.pane_extensions.to_string(), groups: vec![group("", vec![info(t.ext_none, "")])], ..Page::default() };
    };
    let mut first = group("", vec![
        toggle(Key::ExtEnabled(n), t.ext_enabled, ext.enabled),
        Row { off: !ext.enabled, ..toggle(Key::ExtShown(n), t.ext_on_bar, ext.shown) },
    ]);
    if ext.page {
        first.rows.push(button(Key::ExtOpen(n), t.ext_page, t.ext_open));
    }
    let about = ext.description.clone();
    let can = group(t.ext_can, ext.can.iter().map(|line| info(line, "")).collect());
    let last = group("", vec![button(Key::ExtRemove(n), t.ext_remove_row, t.ext_remove)]);
    Page { title: ext.title.clone(), mark: Some(Mark::Extension(ext.id.clone(), ext.enabled)), about, groups: vec![first, can, last], ..Page::default() }
}

/// A section.
fn section(pane: Pane, facts: &Facts<'_>) -> Page {
    let (t, set) = (facts.t, facts.set);
    let style = match pane {
        Pane::About | Pane::Websites => Style::Cards,
        Pane::Extensions => Style::Explore,
        Pane::Passwords | Pane::Apps => Style::Notice,
        Pane::Profiles => Style::Intro,
        _ => Style::Form,
    };
    let mut page = Page {
        title: pane.label(t).to_string(),
        style,
        groups: prefs::groups(pane, set, t, facts.about),
        columns: pane == Pane::AutoFill,
        even: matches!(pane, Pane::General | Pane::Appearance),
        top: match pane {
            Pane::Tabs => 6.0,
            Pane::AutoFill => -4.0,
            _ => 0.0,
        },
        ..Page::default()
    };
    match pane {
        Pane::Extensions => {
            page.title = t.ext_add_side.to_string();
            page.about = t.ext_intro.to_string();
            let waiting = facts.about.elsewhere.iter().filter(|offer| !offer.added).count();
            if let Some(add) = page.groups.first_mut() {
                add.title.clear();
                // Each is a button that says what it is.
                for row in &mut add.rows {
                    let name = std::mem::take(&mut row.label);
                    row.control = Control::Button(if row.key == Key::ExtStore { t.ext_explore.to_string() } else { fill(t.opens_label, &[&name]) });
                }
                if !facts.about.elsewhere.is_empty() {
                    let name = if waiting == 0 { t.ext_from_browsers.to_string() } else { fill(t.count_label, &[&t.ext_from_browsers, &waiting]) };
                    add.rows.push(leads(info("", ""), Place::Offers, fill(t.opens_label, &[&name])));
                }
            }
        }
        Pane::Passwords => {
            page.title = t.passwords_card_title.to_string();
            page.about = t.passwords_card.to_string();
            page.groups = vec![group("", vec![button(Key::PasswordsOpen, "", t.passwords_open)])];
        }
        Pane::Profiles => page.about = t.profiles_intro.to_string(),
        Pane::Apps => (page.title, page.about) = (t.apps_none.to_string(), t.apps_none_text.to_string()),
        _ => {}
    }
    page
}

/// What `place` shows; its list, if any, still to be arranged.
pub(super) fn page(place: &Place, facts: &Facts<'_>) -> Page {
    let page = match place {
        Place::Pane(pane) => section(*pane, facts),
        Place::Sites => {
            let t = facts.t;
            Page { title: t.sites_all.to_string(), style: Style::Boxed, about: fill(t.form_label, &[&t.configured_websites]), list: Some(every_site(facts)), ..Page::default() }
        }
        Place::Topic(topic) => topic_page(*topic, facts),
        Place::Site(site) => site_page(site, facts),
        Place::Kept(kept) => kept_page(*kept, facts),
        Place::Engines => engines(facts),
        Place::Quick => quick(facts),
        Place::Data => every_data(facts),
        Place::Offers => offers(facts),
        Place::Translation => super::prefs_translate::page(facts),
        Place::Extension(id) => extension_page(id, facts),
        Place::Profile(id) => profile_page(id, false, facts),
        Place::ProfileExtensions(id) => profile_page(id, true, facts),
        Place::App(id) => super::app_prefs::page(id, facts).unwrap_or_else(|| section(Pane::Apps, facts)),
    };
    let whose = matches!(place, Place::Pane(Pane::Extensions) | Place::Extension(_) | Place::Data | Place::Offers) && !facts.whose.is_empty();
    let about = match (whose, page.about.is_empty()) {
        (false, _) => page.about.clone(),
        (true, true) => facts.whose.clone(),
        (true, false) => format!("{} {}", facts.whose, page.about),
    };
    let side = match place {
        Place::Profile(id) | Place::ProfileExtensions(id) if !page.halves.is_empty() => Some(profiles_side(id, page.half == 1, facts)),
        _ => match place.pane() {
            Pane::Websites => Some(websites_side(place, facts.t, facts.set.profiles.several())),
            Pane::Extensions => Some(extensions_side(place, facts)),
            Pane::Apps => super::app_prefs::side(place, facts),
            _ => None,
        },
    };
    // What is inside a section says on the page itself what it is of.
    let told = !page.help.is_empty() || !matches!(place, Place::Pane(_) | Place::Sites | Place::Topic(_) | Place::Site(_) | Place::Extension(_) | Place::Offers | Place::App(_));
    let help = if told { page.help.clone() } else { help_of(facts.t, place.pane()) };
    Page { side, about, help, ..page }
}

/// What the search of the settings finds of `query`: the rows of every section, and what is inside
/// their lists, each leading to its page.
pub(super) fn found(query: &str, facts: &Facts<'_>) -> Page {
    let t = facts.t;
    let mut page = Page { title: t.settings_search.to_string(), groups: prefs::search(query, facts.set, t, facts.about), ..Page::default() };
    // What a form's button says is not for the end of a row.
    for (_, said) in page.groups.iter_mut().flat_map(|g| &mut g.rows).filter_map(|row| row.page.as_mut()) {
        if said.ends_with('…') {
            said.clear();
        }
    }
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return page;
    }
    let mut add = |title: &str, all: Option<Place>, hits: &mut dyn Iterator<Item = (Place, String, String)>| {
        let hits: Vec<_> = hits
            .filter(|(_, label, said)| {
                let hay = format!("{label} {said}").to_lowercase();
                words.iter().all(|word| hay.contains(word.as_str()))
            })
            .collect();
        let count = hits.len();
        let mut rows: Vec<Row> = hits.into_iter().take(MOST_FOUND).map(|(place, label, said)| leads(info(&label, ""), place, said)).collect();
        if let Some(all) = all.filter(|_| count > MOST_FOUND) {
            rows.push(leads(info(&fill(t.list_show_all, &[&count]), ""), all, String::new()));
        }
        if !rows.is_empty() {
            page.groups.push(group(title, rows));
        }
    };
    let sites = facts.set.sites.iter().map(|(site, own)| (Place::Site(site.clone()), site.clone(), summary(t, own, &facts.set.profiles)));
    add(t.configured_websites, Some(Place::Sites), &mut sites.into_iter());
    add(t.translation, Some(Place::Translation), &mut super::prefs_translate::found(facts));
    let engines = facts.set.custom_engines.iter().map(|e| (Place::Engines, e.name.clone(), e.address.clone()));
    add(t.engines_custom_title, Some(Place::Engines), &mut engines.into_iter());
    for kept in Kept::ALL {
        let list = kept_page(kept, facts).list.map(|list| list.entries).unwrap_or_default();
        add(kept_title(t, kept), Some(Place::Kept(kept)), &mut list.into_iter().map(|e| (Place::Kept(kept), e.title, e.detail)));
    }
    let extensions = facts.about.extensions.iter().map(|e| (Place::Extension(e.id.clone()), e.title.clone(), e.description.clone()));
    add(t.pane_extensions, None, &mut extensions.into_iter());
    let apps = facts.about.apps.iter().map(|app| (Place::App(app.id.clone()), app.name.clone(), shell_core::sonari::display_address(&app.url)));
    add(t.pane_apps, None, &mut apps.into_iter());
    let profiles = facts.set.profiles.others.iter().map(|p| (Place::Profile(p.id.clone()), p.name.clone(), String::new()));
    add(t.pane_profiles, None, &mut profiles.into_iter());
    page
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::prefs_list::ListState;
    use super::*;
    use shell_core::sonari::settings::PermissionKind;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;
    use shell_core::sonari::settings::CustomEngine;

    /// Everything the pages tell, of invented sites and people.
    #[derive(Default)]
    pub(in crate::sonari) struct Sample {
        pub set: SonariSettings,
        pub about: About,
        pub kept: AutoFillStore,
        pub visits: HashMap<String, (u32, i64)>,
        pub open: BTreeSet<String>,
        pub data: SiteData,
        pub all_data: AllData,
        pub restored: bool,
        pub whose: String,
    }

    impl Sample {
        pub(in crate::sonari) fn facts<'a>(&'a self, t: &'a SonariStrings) -> Facts<'a> {
            Facts { set: &self.set, t, about: &self.about, kept: &self.kept, visits: &self.visits, open: &self.open, data: self.data, all_data: &self.all_data, restored: self.restored, whose: self.whose.clone() }
        }

        /// `count` sites, each set apart in one way or two.
        pub(in crate::sonari) fn with_sites(count: usize) -> Self {
            let mut sample = Self::default();
            for n in 0..count {
                let name = ["mapa", "loja", "jornal", "receitas", "musica", "viagens", "banco", "escola"][n % 8];
                let site = if n < 8 { format!("{name}.example") } else { format!("{name}{n}.example") };
                let topic = Topic::ALL.into_iter().filter(|topic| *topic != Topic::Profile).nth(n * 5 % 15).unwrap();
                sample.set.edit_site(&format!("https://{site}/"), |own| {
                    choose(own, topic, Some(n % 3), &Profiles::default());
                    if n % 4 == 0 {
                        own.zoom = Some(1.25);
                    }
                });
                sample.visits.insert(site, ((n * 13 % 40) as u32, n as i64));
            }
            sample.open = ["loja.example".to_string(), "noticias.example".to_string()].into();
            sample
        }

        pub(in crate::sonari) fn with_logins(mut self, count: usize) -> Self {
            for n in 0..count {
                self.kept.logins.push(Login { origin: format!("https://www.conta{n:02}.example"), username: format!("ana{n}@correio.example"), password: "not shown".into(), uses: n as u32, last: n as i64 });
            }
            self
        }
    }

    fn t() -> &'static SonariStrings {
        sonari_strings_in(Language::EnUs)
    }

    fn line<'a>(list: &'a List, id: &str) -> &'a Entry {
        &list.entries[list.find(id).unwrap_or_else(|| panic!("no {id}"))]
    }

    #[test]
    fn a_site_says_in_few_words_what_it_has_of_its_own() {
        let mut own = SiteSettings { zoom: Some(1.25), allow_trackers: true, ..SiteSettings::default() };
        own.set_permission(PermissionKind::Camera, Some(Permission::Allow));
        let said = summary(t(), &own, &Profiles::default());
        assert!(said.contains(t().site_camera) && said.contains(t().allow) && said.contains("125") && said.contains(t().privacy_trackers), "{said}");
        assert_eq!(summary(t(), &SiteSettings::default(), &Profiles::default()), t().site_as_others);
    }

    #[test]
    fn every_choice_of_a_site_can_be_made_told_and_taken_back() {
        let mut set = SonariSettings::default();
        set.profiles.add("Escola", Symbol::Study, Tint::Green, false).unwrap();
        let profiles = &set.profiles;
        for topic in Topic::ALL {
            let all = choices(t(), topic, profiles);
            // The profile used last is what a site with none of its own has, and so is being offered.
            for index in usize::from(matches!(topic, Topic::Profile | Topic::Translation))..all.len() {
                let mut own = SiteSettings::default();
                choose(&mut own, topic, Some(index), profiles);
                assert_eq!(chosen(&own, topic, profiles), Some(index), "{topic:?}");
                assert_eq!(own.own(), [topic], "and nothing else");
                choose(&mut own, topic, None, profiles);
                assert_eq!(own, SiteSettings::default());
            }
            assert!(all.is_empty() || default_choice(&set, topic) < all.len());
            // One added by hand gets what the others do not.
            let first = first_choice(&set, topic);
            assert!(all.is_empty() || (first < all.len() && first != default_choice(&set, topic)), "{topic:?}");
        }
    }

    #[test]
    fn a_site_has_a_page_with_every_setting_it_can_have() {
        let mut sample = Sample::with_sites(3);
        sample.set.allow_app("https://loja.example/", "mailto");
        let page = page(&Place::Site("loja.example".into()), &sample.facts(t()));
        let keys: Vec<Key> = page.groups.iter().flat_map(|g| &g.rows).map(|row| row.key).collect();
        for topic in Topic::ALL.into_iter().filter(|topic| *topic != Topic::Apps) {
            assert_eq!(keys.contains(&Key::Own(topic)), topic != Topic::Profile, "{topic:?}: with one profile there is none to choose");
        }
        sample.set.profiles.add("Escola", Symbol::Study, Tint::Green, false).unwrap();
        let page = super::page(&Place::Site("loja.example".into()), &sample.facts(t()));
        assert_eq!(page.row(Key::Own(Topic::Profile), t()).map(|row| row.control), Some(Control::Choice([t().profile_recent, t().profile_first, "Escola"].map(str::to_string).into(), 0)));
        assert!(keys.contains(&Key::AppRemove(0)) && keys.contains(&Key::SiteOpen) && keys.contains(&Key::SiteRestore));
        // One like every other has nothing to restore.
        let plain = super::page(&Place::Site("outro.example".into()), &sample.facts(t()));
        assert!(!plain.groups.iter().flat_map(|g| &g.rows).any(|row| row.key == Key::SiteRestore));
    }

    #[test]
    fn a_permission_lists_who_has_a_choice_of_it_and_the_sites_open_now_on_top() {
        let mut sample = Sample::default();
        let camera = Topic::Permission(PermissionKind::Camera);
        for (site, answer) in [("a.example", Permission::Allow), ("b.example", Permission::Deny), ("c.example", Permission::Allow)] {
            sample.set.edit_site(&format!("https://{site}/"), |own| own.set_permission(PermissionKind::Camera, Some(answer)));
        }
        sample.set.edit_site("https://zoomed.example/", |own| own.zoom = Some(2.0));
        sample.open = ["c.example".to_string(), "new.example".to_string()].into();
        let page = page(&Place::Topic(camera), &sample.facts(t()));
        let list = page.list.unwrap();
        assert!(list.find("zoomed.example").is_none(), "only those with a choice of it");
        assert!(list.boxed && page.style == Style::Boxed);
        for site in ["a.example", "b.example"] {
            assert_eq!(list.parts[line(&list, site).part], t().configured_websites);
        }
        assert_eq!(list.parts[line(&list, "c.example").part], t().list_open_now);
        let new = line(&list, "new.example");
        assert!(new.aside && !new.goes, "one open now can be given a choice, and has none to remove");
        assert_eq!(page.groups[0].rows[0].key, Key::Camera, "what every other site gets is there to change");
        // The search says how many there are of each.
        let camera_row = found(t().site_camera, &sample.facts(t())).row(Key::Camera, t()).unwrap();
        assert_eq!(camera_row.page, Some((Place::Topic(camera), sites_named(t(), 3))));
    }

    #[test]
    fn every_page_of_the_websites_is_beside_the_others() {
        let mut sample = Sample::with_sites(3);
        let without = page(&Place::Sites, &sample.facts(t())).side.unwrap();
        assert!(without.items.len() == Topic::ALL.len() && !without.items.iter().any(|item| item.place == Place::Topic(Topic::Profile)), "with one profile there is none to choose");
        sample.set.profiles.add("Escola", Symbol::Study, Tint::Green, false).unwrap();
        for place in Topic::ALL.map(Place::Topic).into_iter().chain([Place::Sites, Place::Site("mapa.example".into())]) {
            let side = page(&place, &sample.facts(t())).side.unwrap();
            assert_eq!(side.items.len(), Topic::ALL.len() + 1);
            assert_eq!(side.items.iter().filter(|item| !item.head.is_empty()).count(), 2);
            let on = &side.items[side.chosen.unwrap()].place;
            assert!(*on == place || (*on == Place::Sites && matches!(place, Place::Site(_))));
        }
    }

    #[test]
    fn every_kind_of_setting_says_what_its_sites_are_there_for() {
        for lang in Language::ALL {
            let t = sonari_strings_in(lang);
            let mut said = BTreeSet::new();
            for topic in Topic::ALL {
                let words = topic_words(t, topic);
                assert!(!words.contains(['{', '}']) && words.ends_with([':', '.']), "{lang:?} {words}");
                assert!(said.insert(words), "{lang:?} {topic:?} reads as another");
            }
        }
    }

    /// Where Safari has its question mark, and on the section it has not.
    #[test]
    fn the_question_mark_is_on_the_sections_that_say_little_of_themselves() {
        let sample = Sample::with_sites(3);
        for pane in Pane::ALL {
            let has = !page(&Place::of(pane), &sample.facts(t())).help.is_empty();
            assert_eq!(has, !matches!(pane, Pane::Passwords | Pane::Profiles | Pane::About), "{pane:?}");
        }
        assert!(page(&Place::Kept(Kept::Entries), &sample.facts(t())).help.is_empty());
        assert!(page(&Place::Topic(Topic::Darken), &sample.facts(t())).help.contains(t().topic_darken_note));
    }

    #[test]
    fn a_profile_can_be_told_apart_and_only_the_first_stays() {
        let mut sample = Sample::default();
        let start = page(&Place::Pane(Pane::Profiles), &sample.facts(t()));
        assert!(start.style == Style::Intro && start.side.is_none() && start.row(Key::ProfileStart, t()).is_some());
        let id = sample.set.profiles.add("Escola", Symbol::Study, Tint::Green, false).unwrap();
        let first = page(&Place::Profile(profiles::FIRST.into()), &sample.facts(t()));
        assert_eq!(first.title, t().profile_first);
        let side = first.side.unwrap();
        assert!(!side.removes && side.adds);
        assert_eq!(side.items[0].label, fill(t().profile_default, &[&t().profile_first]));
        let own = page(&Place::Profile(id.clone()), &sample.facts(t()));
        assert_eq!((own.title.as_str(), own.half), ("Escola", 0));
        let keys: Vec<Key> = own.groups.iter().flat_map(|g| &g.rows).map(|row| row.key).collect();
        assert_eq!(keys, [Key::ProfileName, Key::ProfileSymbol, Key::ProfileTint, Key::ProfileFavorites, Key::ProfileWindows, Key::ProfileTabs], "as Safari has them");
        assert!(own.help.contains(t().profile_first) && !own.help.contains(['{', '}']));
        let side = own.side.unwrap();
        assert!(side.adds && side.removes && side.chosen == Some(1));
        // With as many as there can be none is added, and one can still go.
        while sample.set.profiles.add("Mais um", Symbol::Star, Tint::Red, false).is_some() {}
        let side = page(&Place::Profile(id.clone()), &sample.facts(t())).side.unwrap();
        assert!(!side.adds && side.removes && side.items.len() == profiles::MOST + 1);
        // The address of one that is gone.
        sample.set.profiles = Profiles::default();
        let gone = page(&Place::Profile(id), &sample.facts(t()));
        assert!(gone.style == Style::Intro && gone.side.is_none());
    }

    #[test]
    fn a_profile_has_its_extensions_on_the_other_half() {
        let mut sample = Sample::default();
        let id = sample.set.profiles.add("Escola", Symbol::Study, Tint::Green, false).unwrap();
        sample.about.extensions = vec![prefs::ExtensionRow { id: "a".repeat(32), title: "Tradutor".into(), enabled: true, ..Default::default() }];
        let half = page(&Place::ProfileExtensions(id.clone()), &sample.facts(t()));
        assert_eq!((half.half, &half.halves[0].1, &half.halves[1].1), (1, &Place::Profile(id.clone()), &Place::ProfileExtensions(id.clone())));
        let side = half.side.unwrap();
        assert_eq!((side.chosen, &side.items[0].place), (Some(1), &Place::ProfileExtensions(profiles::FIRST.into())), "from one to another, on the same half");
        let list = half.list.unwrap();
        assert_eq!((&list.entries[0].control, &list.entries[0].opens), (&Some(Control::Toggle(true)), &Opens::Place(Place::Extension("a".repeat(32)))));
        // Before the engine says which there are, it does not say there are none.
        sample.about.extensions.clear();
        sample.about.listing = true;
        assert_eq!(page(&Place::ProfileExtensions(id), &sample.facts(t())).list.unwrap().names.empty, "");
    }

    #[test]
    fn a_profile_shows_its_own_favorites_or_any_folder_of_the_first_ones() {
        let folders = [(4, "Receitas".to_string()), (9, "Viagens".to_string())];
        let mut own = Profile { id: "p1".into(), ..Profile::default() };
        for index in [1, 2, 3, 0] {
            choose_favorites(&mut own, index, &folders);
            let (all, at) = favorites_of(&own, "Casa", &folders, t());
            assert_eq!((all.len(), at), (4, index));
            assert_eq!((own.shares_favorites, own.start_folder), (index > 0, [0, 0, 4, 9][index]));
        }
        // A folder of its own is still the one its Start Page shows.
        own.start_folder = 77;
        choose_favorites(&mut own, 0, &folders);
        assert_eq!(own.start_folder, 77);
        let mut first = Profile::default();
        for index in [2, 1, 0] {
            choose_favorites(&mut first, index, &folders);
            assert_eq!((favorites_of(&first, "Casa", &folders, t()).1, first.shares_favorites), (index, false));
        }
        // The folder it showed was deleted.
        first.start_folder = 5;
        assert_eq!(favorites_of(&first, "Casa", &folders, t()).1, 0);
    }

    #[test]
    fn passwords_are_listed_by_site_and_user_and_never_told() {
        let sample = Sample::default().with_logins(3);
        let list = page(&Place::Kept(Kept::Passwords), &sample.facts(t())).list.unwrap();
        assert_eq!(list.entries.len(), 3);
        assert_eq!((list.entries[0].title.as_str(), list.entries[0].detail.as_str()), ("conta00.example", "ana0@correio.example"));
        assert!(!format!("{list:?}").contains("not shown"), "the password is not even in the list");
    }

    #[test]
    fn the_search_of_the_settings_finds_what_is_inside_the_lists() {
        let mut sample = Sample::with_sites(60).with_logins(2);
        sample.set.custom_engines = vec![CustomEngine { name: "Enciclopedia".into(), address: "https://enc.example/?q=%s".into() }];
        sample.about.extensions = vec![prefs::ExtensionRow { id: "a".repeat(32), title: "Tradutor".into(), ..Default::default() }];
        let places = |query: &str| -> Vec<Place> {
            let page = found(query, &sample.facts(t()));
            page.groups.iter().flat_map(|g| &g.rows).filter_map(|row| row.page.as_ref().map(|(place, _)| place.clone())).collect()
        };
        assert_eq!(places("receitas.example"), [Place::Site("receitas.example".into())]);
        assert!(places("conta01").contains(&Place::Kept(Kept::Passwords)));
        assert!(places("tradutor").contains(&Place::Extension("a".repeat(32))));
        assert!(places("enciclopedia").contains(&Place::Engines));
        let many = places("receitas");
        assert_eq!(many.len(), MOST_FOUND + 1, "some, and the way to all of them");
        assert_eq!(many.last(), Some(&Place::Sites));
        assert!(places(t().site_camera).contains(&Place::Topic(Topic::Permission(PermissionKind::Camera))));
    }

    #[test]
    fn engines_have_a_list_and_extensions_are_beside_their_pages() {
        let mut sample = Sample::default();
        sample.set.custom_engines = (0..3).map(|n| CustomEngine { name: format!("E{n}"), address: format!("https://e{n}.example/?q=%s") }).collect();
        sample.set.custom_engine = Some(1);
        sample.about.elsewhere = vec![prefs::OfferRow { name: "Notes".into(), icon: "from:x".into(), browsers: vec!["Edge".into()], ..Default::default() }];
        sample.about.extensions = vec![prefs::ExtensionRow { id: "a".repeat(32), title: "Tradutor".into(), enabled: true, ..Default::default() }];
        let mut list = page(&Place::Engines, &sample.facts(t())).list.unwrap();
        list.arrange(&ListState::default());
        assert_eq!(list.lines().count(), 3);
        assert_eq!(list.entries[1].control, Some(Control::Info(t().engine_in_use.into())));
        let add = page(&Place::Pane(Pane::Extensions), &sample.facts(t()));
        assert!(add.style == Style::Explore && add.groups[0].rows[0].key == Key::ExtStore, "the way to more of them is first");
        assert!(add.groups[0].rows.iter().any(|row| matches!(row.page, Some((Place::Offers, _)))));
        let side = add.side.unwrap();
        assert_eq!((side.chosen, side.items.len(), side.items[1].check), (Some(0), 2, Some(true)));
        assert_eq!(page(&Place::Offers, &sample.facts(t())).side.unwrap().chosen, Some(0));
    }

    #[test]
    fn the_keyboard_has_a_row_to_go_on_from_when_its_own_is_gone() {
        let (sample, t) = (Sample::with_sites(9), sonari_strings_in(Language::EnUs));
        let of = |site: &str, key: Key| page(&Place::Site(site.into()), &sample.facts(t)).instead_of(key);
        assert_eq!(of("mapa.example", Key::SiteOpen), None, "still there");
        assert_eq!(of("mapa.example", Key::SiteClear), Some(Key::SiteOpen), "nothing left to clear");
        assert_eq!(of("mapa.example", Key::SiteUndo), Some(Key::SiteRestore));
        assert_eq!(of("outro.example", Key::SiteRestore), Some(Key::SiteOpen), "as the other sites, with no undo");
        assert_eq!(of("mapa.example", Key::AppRemove(1)), Some(Key::SiteOpen), "its last app went");
        assert_eq!(of("mapa.example", Key::Homepage), None, "not of this page");
    }

    #[test]
    fn a_form_entry_says_what_it_is_of() {
        assert_eq!(typed_label(t(), "email"), t().form_email);
        assert!(typed_label(t(), "field:coupon").contains("coupon"));
    }
}
