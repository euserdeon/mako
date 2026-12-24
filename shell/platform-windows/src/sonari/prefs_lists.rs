//! What each list and each page inside a section of Sonari's settings has: the websites, one of
//! them, those with a choice of their own of one kind, what AutoFill keeps, the search engines and
//! the extensions. How a list looks and answers is in `prefs_list.rs`.

use std::collections::{BTreeSet, HashMap};

use mako_ui::cupertino as cup;
use shell_core::SonariStrings;
use shell_core::i18n::{counted, fill};
use shell_core::sonari::autofill::{AutoFillStore, Entry as Typed, Login, site_of};
use shell_core::sonari::downloads::format_size;
use shell_core::sonari::settings::{AutoPlay, Permission, PermissionKind, PopUps, SiteSettings, SonariSettings, ZOOM_STEPS, site_key};
use shell_core::sonari::site_list::Topic;

use super::prefs::{self, About, Control, Group, Key, Pane, Row, button, group, index_of, info, leads, toggle, zoom_label};
use super::prefs_list::{Entry, List, Mark, Names, Opens, Order, Show};
use super::prefs_places::{Kept, Place};
use super::site_panel::{choice_label, kind_label};

/// The most sites open now that the Websites section names, and the most lines of one kind the
/// search of the settings shows before it offers them all.
const MOST_OPEN: usize = 4;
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

/// Everything the pages of the settings tell.
pub(super) struct Facts<'a> {
    pub set: &'a SonariSettings,
    pub t: &'a SonariStrings,
    pub about: &'a About,
    pub kept: &'a AutoFillStore,
    /// How many times each site was visited, and when it last was.
    pub visits: &'a HashMap<String, (u32, i64)>,
    /// The sites open in this window's tabs.
    pub open: &'a BTreeSet<String>,
    pub data: SiteData,
    /// The site of the page was just set back as every other, which can be undone.
    pub restored: bool,
}

/// A place of the settings as shown.
#[derive(Clone, Debug, Default)]
pub(super) struct Page {
    pub title: String,
    pub mark: Option<Mark>,
    pub groups: Vec<Group>,
    /// Always the last thing on it.
    pub list: Option<List>,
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
        Topic::AutoPlay => t.site_auto_play,
        Topic::PopUps => t.site_pop_ups,
        Topic::Trackers => t.privacy_trackers,
        Topic::Apps => t.site_apps,
        Topic::Permission(kind) => kind_label(t, kind),
    }
}

/// What a site can be set to of `topic`, in the pop-up's order; none when that is no pop-up.
fn choices(t: &SonariStrings, topic: Topic) -> Vec<String> {
    match topic {
        Topic::Zoom => ZOOM_STEPS.iter().map(|&zoom| zoom_label(zoom)).collect(),
        Topic::Reader => vec![t.automatically.to_string(), t.never.to_string()],
        Topic::AutoPlay => [t.allow_all_auto_play, t.stop_media_with_sound, t.never_auto_play].map(str::to_string).into(),
        Topic::PopUps => [t.block_and_notify, t.block, t.allow].map(str::to_string).into(),
        Topic::Permission(_) => Permission::ALL.map(|p| choice_label(t, p).to_string()).into(),
        Topic::Trackers | Topic::Apps => Vec::new(),
    }
}

fn zoom_step(zoom: f64) -> usize {
    let far = |n: usize| (ZOOM_STEPS[n] - zoom).abs();
    (0..ZOOM_STEPS.len()).min_by(|&a, &b| far(a).total_cmp(&far(b))).unwrap_or(0)
}

/// Which of [`choices`] `own` has, when it has one of its own.
fn chosen(own: &SiteSettings, topic: Topic) -> Option<usize> {
    match topic {
        Topic::Zoom => own.zoom.map(zoom_step),
        Topic::Reader => own.reader.map(|on| usize::from(!on)),
        Topic::AutoPlay => own.auto_play.map(|v| index_of(&AutoPlay::ALL, v)),
        Topic::PopUps => own.pop_ups.map(|v| index_of(&PopUps::ALL, v)),
        Topic::Permission(kind) => own.permission(kind).map(|v| index_of(&Permission::ALL, v)),
        Topic::Trackers | Topic::Apps => None,
    }
}

/// Which of [`choices`] every other site gets.
fn default_choice(set: &SonariSettings, topic: Topic) -> usize {
    match topic {
        Topic::Zoom => zoom_step(set.page_zoom),
        Topic::Reader => usize::from(!set.reader.always),
        Topic::AutoPlay => index_of(&AutoPlay::ALL, set.auto_play),
        Topic::PopUps => index_of(&PopUps::ALL, set.pop_ups),
        Topic::Permission(kind) => index_of(&Permission::ALL, set.default_permission(kind)),
        Topic::Trackers | Topic::Apps => 0,
    }
}

/// Sets `site` to choice `index` of `topic`; none goes back to what every other site gets.
pub(super) fn choose(site: &mut SiteSettings, topic: Topic, index: Option<usize>) {
    let Some(index) = index else {
        return site.forget(topic);
    };
    match topic {
        Topic::Zoom => site.zoom = ZOOM_STEPS.get(index).copied(),
        Topic::Reader => site.reader = Some(index == 0),
        Topic::AutoPlay => site.auto_play = AutoPlay::ALL.get(index).copied(),
        Topic::PopUps => site.pop_ups = PopUps::ALL.get(index).copied(),
        Topic::Permission(kind) => site.set_permission(kind, Permission::ALL.get(index).copied()),
        Topic::Trackers => site.allow_trackers = index == 0,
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
        Topic::Reader => other(0, 1),
        Topic::AutoPlay => other(0, 2),
        Topic::PopUps => other(2, 1),
        Topic::Permission(_) => other(index_of(&Permission::ALL, Permission::Allow), index_of(&Permission::ALL, Permission::Deny)),
        Topic::Trackers | Topic::Apps => 0,
    }
}

/// What a site has of its own, in few words: `Zoom: 125%, Câmera: Permitir`.
fn summary(t: &SonariStrings, own: &SiteSettings) -> String {
    let all = own.own();
    let mut said: Vec<String> = all
        .iter()
        .take(MOST_NAMED)
        .map(|&topic| {
            let label = topic_label(t, topic);
            match chosen(own, topic).and_then(|n| choices(t, topic).into_iter().nth(n)) {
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
            entry.detail = facts.set.sites.get(site).map_or_else(|| t.site_as_others.to_string(), |own| summary(t, own));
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
        parts: vec![t.list_open_now.to_string(), if facts.open.is_empty() { String::new() } else { t.configured_websites.to_string() }],
        orders: vec![Order::Name, Order::Own, Order::Uses, Order::Recent],
        shows,
        add: Some(t.list_add_site),
        ..List::new(site_names(t), entries)
    }
}

/// The sites with a choice of their own of `topic`, those open now first (which can be given one
/// here), the others under each answer.
fn sites_with(topic: Topic, facts: &Facts<'_>) -> List {
    let (t, set) = (facts.t, facts.set);
    let answers = choices(t, topic);
    // Under an answer each only where there are few.
    let split = matches!(topic, Topic::Permission(_) | Topic::PopUps | Topic::AutoPlay);
    let listed = |site: &&String| {
        let can = !matches!(topic, Topic::Trackers | Topic::Apps);
        set.sites.get(*site).is_some_and(|own| own.has(topic)) || (can && facts.open.contains(*site))
    };
    let sites: BTreeSet<&String> = set.sites.keys().chain(facts.open).filter(listed).collect();
    let mut any_open = false;
    let entries: Vec<Entry> = sites
        .into_iter()
        .map(|site| {
            let own = set.sites.get(site);
            let mut entry = site_entry(site, facts);
            let has = own.is_some_and(|own| own.has(topic));
            let at = own.and_then(|own| chosen(own, topic));
            entry.goes = has;
            entry.aside = !has;
            if !answers.is_empty() {
                entry.control = Some(Control::Choice(answers.clone(), at.unwrap_or_else(|| default_choice(set, topic))));
            }
            if !has {
                entry.detail = t.site_as_others.to_string();
            } else if topic == Topic::Apps {
                entry.detail = own.map(|own| own.apps.join(", ")).unwrap_or_default();
            }
            let now = entry.open_now && !answers.is_empty();
            any_open |= now;
            entry.part = match at {
                _ if now => 0,
                Some(at) if split => at + 1,
                _ => 1,
            };
            entry
        })
        .collect();
    let mut parts = vec![t.list_open_now.to_string()];
    match topic {
        Topic::Permission(_) => parts.extend([t.sites_asked, t.sites_denied, t.sites_allowed].map(str::to_string)),
        _ if split => parts.extend(answers),
        _ => parts.push(if any_open { t.configured_websites.to_string() } else { String::new() }),
    }
    let names = Names { empty: t.topic_none, empty_detail: t.topic_none_detail, ..site_names(t) };
    List {
        parts,
        orders: vec![Order::Name, Order::Uses, Order::Recent],
        add: (topic != Topic::Apps).then_some(t.list_add_site),
        ..List::new(names, entries)
    }
}

fn topic_page(topic: Topic, facts: &Facts<'_>) -> Page {
    let (t, set) = (facts.t, facts.set);
    let mut first = group("", Vec::new());
    match topic {
        Topic::Trackers => {
            first.rows.push(toggle(Key::BlockTrackers, t.prevent_tracking, set.block_trackers));
            first.note = t.topic_trackers_note.to_string();
        }
        Topic::Apps => first.note = t.topic_apps_note.to_string(),
        _ => {
            let of = |row: &Row| matches!(&row.page, Some((Place::Topic(of), _)) if *of == topic);
            let row = prefs::groups(Pane::Websites, set, t, facts.about).into_iter().flat_map(|g| g.rows).find(of);
            first.rows.extend(row.map(|row| Row { label: t.when_visiting_other.to_string(), page: None, ..row }));
        }
    }
    Page { title: topic_label(t, topic).to_string(), mark: None, groups: vec![first], list: Some(sites_with(topic, facts)) }
}

/// Every setting one site can have, to change there.
fn site_page(site: &str, facts: &Facts<'_>) -> Page {
    let (t, set) = (facts.t, facts.set);
    let none = SiteSettings::default();
    let own = set.sites.get(site).unwrap_or(&none);
    let pick = |topic: Topic| {
        let all = choices(t, topic);
        let usual = all.get(default_choice(set, topic)).cloned().unwrap_or_default();
        let list = std::iter::once(fill(t.site_usual, &[&usual])).chain(all).collect();
        Row { key: Key::Own(topic), label: topic_label(t, topic).to_string(), control: Control::Choice(list, chosen(own, topic).map_or(0, |n| n + 1)), page: None }
    };
    let look = group("", vec![pick(Topic::Zoom), pick(Topic::Reader), pick(Topic::AutoPlay), pick(Topic::PopUps)]);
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
    Page { title: site.to_string(), mark: Some(Mark::Site(site.to_string())), groups, list: None }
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

pub(super) fn kept_count(store: &AutoFillStore, kept: Kept) -> usize {
    match kept {
        Kept::Passwords => store.logins.len(),
        Kept::Entries => store.entries.len(),
        Kept::Never => store.never.len(),
    }
}

fn kept_page(kept: Kept, facts: &Facts<'_>) -> Page {
    let (t, store) = (facts.t, facts.kept);
    let site_mark = |origin: &str| Mark::Site(site_key(origin).unwrap_or_default());
    let mut first = group("", Vec::new());
    let (names, entries, orders) = match kept {
        Kept::Passwords => {
            first.rows.push(toggle(Key::SavePasswords, t.autofill_passwords, facts.set.save_passwords));
            first.rows.push(button(Key::ImportPasswords, t.import_title, t.import_choose));
            first.note = match facts.about.passwords_status.as_str() {
                "" => format!("{} {}", t.forms_note, t.import_passwords_how),
                status => status.to_string(),
            };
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
    Page { title: kept_title(t, kept).to_string(), mark: None, groups: vec![first], list: Some(list) }
}

/// The engines added by hand, by what each is known by in the list.
pub(super) fn engine_id(engine: &shell_core::sonari::settings::CustomEngine) -> String {
    format!("{}\n{}", engine.address, engine.name)
}

fn engines(facts: &Facts<'_>) -> List {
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
    List { add: Some(t.engine_add), whole: false, ..List::new(names, entries) }
}

fn extension_names(t: &SonariStrings) -> Names {
    Names { one: t.list_extensions_one, many: t.list_extensions, search: t.list_search_extensions, empty: t.ext_none, empty_detail: "", glyph: cup::SQUARE_GRID_2X2 }
}

fn installed(facts: &Facts<'_>) -> List {
    let entry = |ext: &prefs::ExtensionRow| Entry {
        detail: ext.description.clone(),
        control: Some(Control::Toggle(ext.enabled)),
        opens: Opens::Place(Place::Extension(ext.id.clone())),
        goes: true,
        ..Entry::new(ext.id.clone(), Mark::Extension(ext.id.clone(), ext.enabled), ext.title.clone())
    };
    List { whole: false, ..List::new(extension_names(facts.t), facts.about.extensions.iter().map(entry).collect()) }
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
    let mut first = group("", Vec::new());
    first.note = if facts.about.extension_status.is_empty() { t.ext_from_note.to_string() } else { facts.about.extension_status.clone() };
    let names = Names { empty: t.offers_none, empty_detail: t.offers_none_detail, ..extension_names(t) };
    Page { title: t.ext_from_browsers.to_string(), mark: None, groups: vec![first], list: Some(List::new(names, entries)) }
}

fn extension_page(id: &str, facts: &Facts<'_>) -> Page {
    let t = facts.t;
    let Some((n, ext)) = facts.about.extensions.iter().enumerate().find(|(_, ext)| ext.id == id) else {
        return Page { title: t.pane_extensions.to_string(), groups: vec![group("", vec![info(t.ext_none, "")])], ..Page::default() };
    };
    let mut first = group("", vec![toggle(Key::ExtEnabled(n), t.ext_enabled, ext.enabled)]);
    if ext.page {
        first.rows.push(button(Key::ExtOpen(n), t.ext_page, t.ext_open));
    }
    first.note = ext.description.clone();
    let can = group(t.ext_can, ext.can.iter().map(|line| info(line, "")).collect());
    let last = group("", vec![button(Key::ExtRemove(n), t.ext_remove_row, t.ext_remove)]);
    Page { title: ext.title.clone(), mark: Some(Mark::Extension(ext.id.clone(), ext.enabled)), groups: vec![first, can, last], list: None }
}

/// A section, with its list when it ends in one.
fn section(pane: Pane, facts: &Facts<'_>) -> Page {
    let (t, set) = (facts.t, facts.set);
    let mut page = Page { title: pane.label(t).to_string(), groups: prefs::groups(pane, set, t, facts.about), ..Page::default() };
    match pane {
        Pane::Websites => {
            let count = set.sites.len();
            let mut rows = vec![leads(info(t.sites_all, ""), Place::Sites, if count == 0 { String::new() } else { sites_named(t, count) })];
            rows.extend(facts.open.iter().take(MOST_OPEN).map(|site| {
                let said = set.sites.get(site).map_or_else(|| t.site_as_others.to_string(), |own| summary(t, own));
                leads(info(site, ""), Place::Site(site.clone()), said)
            }));
            let mut sites = group(t.configured_websites, rows);
            sites.note = if count == 0 { t.no_configured_websites.to_string() } else { String::new() };
            page.groups.insert(0, sites);
        }
        Pane::AutoFill => {
            let rows = Kept::ALL.map(|kept| leads(info(kept_title(t, kept), ""), Place::Kept(kept), kept_count(facts.kept, kept).to_string()));
            let mut kept = group(t.autofill_kept_title, rows.into());
            kept.note = t.autofill_kept_note.to_string();
            page.groups.push(kept);
        }
        Pane::Search => {
            let mut own = group(t.engines_custom_title, Vec::new());
            own.note = t.engine_note.to_string();
            page.groups.push(own);
            page.list = Some(engines(facts));
        }
        Pane::Extensions => {
            let waiting = facts.about.elsewhere.iter().filter(|offer| !offer.added).count();
            if let Some(add) = page.groups.first_mut().filter(|_| !facts.about.elsewhere.is_empty()) {
                add.rows.push(leads(info(t.ext_from_browsers, ""), Place::Offers, waiting.to_string()));
            }
            page.groups.push(group(t.ext_installed, Vec::new()));
            page.list = Some(installed(facts));
        }
        _ => {}
    }
    page
}

/// What `place` shows; its list, if any, still to be arranged.
pub(super) fn page(place: &Place, facts: &Facts<'_>) -> Page {
    match place {
        Place::Pane(pane) => section(*pane, facts),
        Place::Sites => Page { title: facts.t.sites_all.to_string(), list: Some(every_site(facts)), ..Page::default() },
        Place::Topic(topic) => topic_page(*topic, facts),
        Place::Site(site) => site_page(site, facts),
        Place::Kept(kept) => kept_page(*kept, facts),
        Place::Offers => offers(facts),
        Place::Extension(id) => extension_page(id, facts),
    }
}

/// What the search of the settings finds of `query`: the rows of every section, and what is inside
/// their lists, each leading to its page.
pub(super) fn found(query: &str, facts: &Facts<'_>) -> Page {
    let t = facts.t;
    let mut page = Page { title: t.settings_search.to_string(), groups: prefs::search(query, facts.set, t, facts.about), ..Page::default() };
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
    let sites = facts.set.sites.iter().map(|(site, own)| (Place::Site(site.clone()), site.clone(), summary(t, own)));
    add(t.configured_websites, Some(Place::Sites), &mut sites.into_iter());
    let engines = facts.set.custom_engines.iter().map(|e| (Place::Pane(Pane::Search), e.name.clone(), e.address.clone()));
    add(t.engines_custom_title, None, &mut engines.into_iter());
    for kept in Kept::ALL {
        let list = kept_page(kept, facts).list.map(|list| list.entries).unwrap_or_default();
        add(kept_title(t, kept), Some(Place::Kept(kept)), &mut list.into_iter().map(|e| (Place::Kept(kept), e.title, e.detail)));
    }
    let extensions = facts.about.extensions.iter().map(|e| (Place::Extension(e.id.clone()), e.title.clone(), e.description.clone()));
    add(t.pane_extensions, None, &mut extensions.into_iter());
    page
}

/// The kinds of permission a site's page lists, for what follows a change of one.
pub(super) fn permission_of(topic: Topic) -> Option<PermissionKind> {
    match topic {
        Topic::Permission(kind) => Some(kind),
        _ => None,
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::prefs_list::ListState;
    use super::*;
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
        pub restored: bool,
    }

    impl Sample {
        pub(in crate::sonari) fn facts<'a>(&'a self, t: &'a SonariStrings) -> Facts<'a> {
            Facts { set: &self.set, t, about: &self.about, kept: &self.kept, visits: &self.visits, open: &self.open, data: self.data, restored: self.restored }
        }

        /// `count` sites, each set apart in one way or two.
        pub(in crate::sonari) fn with_sites(count: usize) -> Self {
            let mut sample = Self::default();
            for n in 0..count {
                let name = ["mapa", "loja", "jornal", "receitas", "musica", "viagens", "banco", "escola"][n % 8];
                let site = if n < 8 { format!("{name}.example") } else { format!("{name}{n}.example") };
                let topic = Topic::ALL[n * 5 % 15];
                sample.set.edit_site(&format!("https://{site}/"), |own| {
                    choose(own, topic, Some(n % 3));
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
        let said = summary(t(), &own);
        assert!(said.contains(t().site_camera) && said.contains(t().allow) && said.contains("125") && said.contains(t().privacy_trackers), "{said}");
        assert_eq!(summary(t(), &SiteSettings::default()), t().site_as_others);
    }

    #[test]
    fn every_choice_of_a_site_can_be_made_told_and_taken_back() {
        let set = SonariSettings::default();
        for topic in Topic::ALL {
            let all = choices(t(), topic);
            for index in 0..all.len() {
                let mut own = SiteSettings::default();
                choose(&mut own, topic, Some(index));
                assert_eq!(chosen(&own, topic), Some(index), "{topic:?}");
                assert_eq!(own.own(), [topic], "and nothing else");
                choose(&mut own, topic, None);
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
            assert!(keys.contains(&Key::Own(topic)), "{topic:?} is missing");
        }
        assert!(keys.contains(&Key::AppRemove(0)) && keys.contains(&Key::SiteOpen) && keys.contains(&Key::SiteRestore));
        // One like every other has nothing to restore.
        let plain = super::page(&Place::Site("outro.example".into()), &sample.facts(t()));
        assert!(!plain.groups.iter().flat_map(|g| &g.rows).any(|row| row.key == Key::SiteRestore));
    }

    #[test]
    fn a_permission_lists_who_has_it_under_each_answer_and_the_sites_open_now_on_top() {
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
        assert_eq!(list.parts[line(&list, "a.example").part], t().sites_allowed);
        assert_eq!(list.parts[line(&list, "b.example").part], t().sites_denied);
        assert_eq!(list.parts[line(&list, "c.example").part], t().list_open_now);
        let new = line(&list, "new.example");
        assert!(new.aside && !new.goes, "one open now can be given a choice, and has none to remove");
        assert_eq!(page.groups[0].rows[0].key, Key::Camera, "what every other site gets is there to change");
        // The section says how many there are of each.
        let camera_row = super::page(&Place::Pane(Pane::Websites), &sample.facts(t())).row(Key::Camera, t()).unwrap();
        assert_eq!(camera_row.page, Some((Place::Topic(camera), sites_named(t(), 3))));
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
        assert!(places("enciclopedia").contains(&Place::Pane(Pane::Search)));
        let many = places("receitas");
        assert_eq!(many.len(), MOST_FOUND + 1, "some, and the way to all of them");
        assert_eq!(many.last(), Some(&Place::Sites));
        assert!(places(t().site_camera).contains(&Place::Topic(Topic::Permission(PermissionKind::Camera))));
    }

    /// The lists with no page of their own still are the one list.
    #[test]
    fn engines_and_extensions_end_their_sections_in_the_same_list() {
        let mut sample = Sample::default();
        sample.set.custom_engines = (0..3).map(|n| CustomEngine { name: format!("E{n}"), address: format!("https://e{n}.example/?q=%s") }).collect();
        sample.set.custom_engine = Some(1);
        sample.about.elsewhere = vec![prefs::OfferRow { name: "Notes".into(), icon: "from:x".into(), browsers: vec!["Edge".into()], ..Default::default() }];
        let mut list = page(&Place::Pane(Pane::Search), &sample.facts(t())).list.unwrap();
        list.arrange(&ListState::default());
        assert_eq!(list.lines().count(), 3);
        assert_eq!(list.entries[1].control, Some(Control::Info(t().engine_in_use.into())));
        let page = page(&Place::Pane(Pane::Extensions), &sample.facts(t()));
        assert!(page.list.unwrap().entries.is_empty());
        assert!(page.groups[0].rows.iter().any(|row| matches!(row.page, Some((Place::Offers, _)))));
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
