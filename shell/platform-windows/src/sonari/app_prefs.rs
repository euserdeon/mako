//! The sites that are apps, in Sonari's settings: the list of them beside the page of each, with its
//! name, its icon, how its window is, what it does while it runs, the keys that call it, and the way
//! to clear what it keeps or take it away. The sheet that makes one is in `app_sheet.rs`.

use shell_core::i18n::fill;
use shell_core::sonari::display_address;
use shell_core::sonari::settings::SonariSettings;
use shell_core::sonari::web_apps::{self, CallKeys, Login, WebApp};
use shell_core::{IconBitmap, SonariStrings};
use windows::Win32::UI::WindowsAndMessaging::{WM_SYSCHAR, WM_SYSKEYDOWN};

use super::extensions_ui::Pick;
use super::prefs::{AppKey, Control, Group, Key, KeysAsk, Pane, Row, button, group, info, toggle};
use super::prefs_list::Mark;
use super::prefs_lists::{Facts, Page, Side, SideItem, SideMark, profile_name};
use super::prefs_places::Place;
use super::prefs_work::{Gone, RemoveAsk};
use super::together::{AppAsked, Opening, Order};
use super::{Damage, SonariApp, app_identity};
use crate::app_window::{MakoAppWindow, WinModifiers, vk};

/// Whose login `app` uses, as it is said where it is chosen.
fn login_said(app: &WebApp, set: &SonariSettings, t: &SonariStrings) -> String {
    match &app.login {
        Login::Own => t.app_login_own.to_string(),
        Login::Profile(id) => match set.profiles.get(id).filter(|_| set.profiles.several()) {
            Some(profile) => fill(t.app_login_of, &[&profile_name(profile, t)]),
            None => t.app_login_same.to_string(),
        },
    }
}

/// `keys` as they are written on the keyboard.
pub(super) fn keys_said(keys: CallKeys, t: &SonariStrings) -> String {
    let held = [(keys.ctrl, t.key_ctrl), (keys.alt, t.key_alt), (keys.shift, t.key_shift)];
    let mut said: Vec<String> = held.into_iter().filter(|(on, _)| *on).map(|(_, name)| name.to_string()).collect();
    said.push(keys.key_name());
    said.join(" + ")
}

fn calls(app: &WebApp, facts: &Facts<'_>) -> Group {
    let (t, about) = (facts.t, facts.about);
    let has = app.keys.map(|keys| keys_said(keys, t));
    let (caption, note) = match &about.app_keys {
        KeysAsk::No => (has.unwrap_or_else(|| t.apps_keys_set.to_string()), if about.app_keys_taken { t.apps_keys_taken.to_string() } else { t.apps_keys_text.to_string() }),
        KeysAsk::Asking if has.is_some() => (t.apps_keys_press.to_string(), t.apps_keys_esc.to_string()),
        KeysAsk::Asking | KeysAsk::Unfit => (t.apps_keys_press.to_string(), t.apps_keys_unfit.to_string()),
        KeysAsk::Others(name) => (t.apps_keys_press.to_string(), fill(t.apps_keys_other, &[name])),
    };
    group("", vec![Row::new(Key::App(AppKey::Calls), t.apps_keys, Control::Button(caption)).noted(&note)])
}

/// The page of app `id`; none when there is no such app.
pub(super) fn page(id: &str, facts: &Facts<'_>) -> Option<Page> {
    let t = facts.t;
    let app = facts.about.apps.iter().find(|app| app.id == id)?;
    let does = |which: AppKey, label: &str, caption: &str| button(Key::App(which), label, caption);
    let is = |which: AppKey, label: &str, on: bool| toggle(Key::App(which), label, on);
    let groups = vec![
        group(
            "",
            vec![
                Row::new(Key::App(AppKey::Name), t.app_name, Control::Text),
                does(AppKey::Icon, t.apps_icon, if app.own_icon { t.app_site_icon } else { t.app_choose_icon }),
                info(t.app_login, &login_said(app, facts.set, t)),
                does(AppKey::Open, &display_address(&app.url), t.apps_open),
            ],
        ),
        group(t.apps_window, vec![is(AppKey::HidesBar, t.apps_hide_bar, app.hides_bar), is(AppKey::OnTop, t.apps_on_top, app.on_top)]),
        group(
            t.apps_behaviour,
            vec![
                is(AppKey::TakesLinks, t.apps_takes_links, app.takes_links),
                is(AppKey::Counts, t.apps_counts, app.counts),
                is(AppKey::GoesOn, t.apps_goes_on, app.goes_on).noted(t.apps_goes_on_text),
                is(AppKey::WithWindows, t.apps_with_windows, app.with_windows),
            ],
        ),
        calls(app, facts),
        group("", vec![does(AppKey::Clear, t.apps_data, t.apps_clear), does(AppKey::Remove, t.apps_remove, t.apps_remove_button)]),
    ];
    Some(Page { title: app.name.clone(), mark: Some(Mark::Extension(app.id.clone(), true)), groups, ..Page::default() })
}

/// The apps, beside the page of one; none while there are none.
pub(super) fn side(place: &Place, facts: &Facts<'_>) -> Option<Side> {
    let item = |app: &WebApp| SideItem { place: Place::App(app.id.clone()), mark: SideMark::Extension(app.id.clone(), true), label: app.name.clone(), head: String::new(), check: None };
    let items: Vec<SideItem> = facts.about.apps.iter().map(item).collect();
    let chosen = items.iter().position(|item| item.place == *place)?;
    Some(Side { chosen: Some(chosen), adds: facts.about.page_open && items.len() < web_apps::MOST, removes: true, items })
}

impl SonariApp {
    /// The app whose page the settings show.
    pub(super) fn app_of_page(&self) -> Option<WebApp> {
        match &self.prefs_nav.place {
            Place::App(id) => self.shared.common.apps.get(id),
            _ => None,
        }
    }

    /// What the page of the apps tells of them, as it is now, with their icons.
    pub(super) fn read_apps(&mut self) {
        let apps = &self.shared.common.apps;
        self.about.apps = apps.all();
        self.about.app_keys_taken = matches!(&self.prefs_nav.place, Place::App(id) if apps.keys_are_taken(id));
        if self.pane() == Pane::Apps {
            for app in &self.about.apps {
                if !self.ext_icons.contains_key(&app.id)
                    && let Some(icon) = app_identity::read_icon(&app.id)
                {
                    self.ext_icons.insert(app.id.clone(), icon);
                }
            }
        }
    }

    /// An app changed, came or went: the settings tell so.
    pub(super) fn apps_in_prefs_changed(&mut self) {
        // Their icons are read again as they are shown.
        self.ext_icons.retain(|id, _| !web_apps::is_id(id));
        self.prefs_changed();
        let place = self.prefs_nav.place.clone();
        if place.pane() == Pane::Apps && self.settled(place.clone()) != place {
            self.enter(place, 0.0, 0.0);
        }
        self.damage.mark(Damage::Full);
    }

    /// The settings open at the page of app `id`.
    pub(super) fn open_app_settings(&mut self, window: &MakoAppWindow, id: &str) {
        self.open_settings_at(window, Some(Place::App(id.to_string())));
    }

    /// Asks whether to take `app` away.
    pub(super) fn ask_to_remove_app(&mut self, window: &mut MakoAppWindow, app: &WebApp) {
        let own = app.login == Login::Own;
        self.ask_remove(window, RemoveAsk { what: Gone::App { own }, ids: vec![app.id.clone()], name: app.name.clone() });
    }

    /// The switch `which` of the app shown is turned.
    pub(super) fn turn_app(&mut self, which: AppKey, on: bool) {
        if let Some(app) = self.app_of_page() {
            self.edit_app(&app.id, &|app| match which {
                AppKey::HidesBar => app.hides_bar = on,
                AppKey::OnTop => app.on_top = on,
                AppKey::TakesLinks => app.takes_links = on,
                AppKey::Counts => app.counts = on,
                AppKey::GoesOn => app.goes_on = on,
                AppKey::WithWindows => app.with_windows = on,
                _ => {}
            });
        }
    }

    /// The button `which` of the app shown.
    pub(super) fn press_app(&mut self, window: &mut MakoAppWindow, which: AppKey) {
        if which == AppKey::New {
            return self.send(super::together::Errand::NewApp);
        }
        let Some(app) = self.app_of_page() else {
            return;
        };
        match which {
            AppKey::Icon if app.own_icon => match app_identity::read_site_icon(&app.id) {
                Some(icon) => self.wear_icon(&app.id, &icon, false),
                None => self.pending_pick = Some(Pick::AppIcon),
            },
            AppKey::Icon => self.pending_pick = Some(Pick::AppIcon),
            AppKey::Open => self.shared.order(Order::Open(Opening { app: Some(AppAsked::new(&app.id)), ..Opening::default() })),
            AppKey::Calls if self.about.app_keys == KeysAsk::No => {
                self.about.app_keys = KeysAsk::Asking;
                // Pressed here, those of another app would call it.
                self.shared.common.apps.let_keys_go();
                self.prefs_changed();
            }
            AppKey::Calls => self.stop_calls(),
            AppKey::Clear => {
                let own = app.login == Login::Own;
                self.ask_remove(window, RemoveAsk { what: Gone::AppData { own }, ids: vec![app.id], name: app.name });
            }
            AppKey::Remove => self.ask_to_remove_app(window, &app),
            _ => {}
        }
        self.damage.mark(Damage::Full);
    }

    /// A picture was chosen for the icon of the app shown.
    pub(super) fn app_icon_picked(&mut self, icon: &IconBitmap) {
        if let Some(app) = self.app_of_page() {
            self.wear_icon(&app.id, icon, true);
        }
    }

    fn wear_icon(&mut self, id: &str, icon: &IconBitmap, own: bool) {
        app_identity::keep_icon(id, icon);
        self.shared.common.apps.edit(id, |app| app.own_icon = own);
        self.shared.order(Order::AppChanged { id: id.to_string(), was: None });
    }

    /// The name typed is the app's from now on; one left blank changes nothing.
    pub(super) fn call_app(&mut self, name: &str) {
        let Some((app, name)) = self.app_of_page().zip(web_apps::tidy_name(name)).filter(|(app, name)| app.name != *name) else {
            return;
        };
        if let Some(was) = self.shared.common.apps.rename(&app.id, &name) {
            self.shared.order(Order::AppChanged { id: app.id, was: Some(was) });
        }
    }

    /// No keys are being chosen any longer.
    pub(super) fn stop_calls(&mut self) {
        if self.about.app_keys != KeysAsk::No {
            self.about.app_keys = KeysAsk::No;
            self.shared.common.apps.look_after();
            self.prefs_changed();
            self.damage.mark(Damage::Full);
        }
    }

    /// A key while those that call the app shown are being chosen. False when none are.
    pub(super) fn calls_key(&mut self, key: u16, mods: WinModifiers) -> bool {
        if self.about.app_keys == KeysAsk::No {
            return false;
        }
        const HELD: std::ops::RangeInclusive<u16> = 0x10..=0x12;
        const EITHER: std::ops::RangeInclusive<u16> = 0xA0..=0xA5;
        let bare = !(mods.ctrl || mods.shift || mods.alt);
        match (key, self.app_of_page()) {
            // The keys held come first, each by itself.
            _ if HELD.contains(&key) || EITHER.contains(&key) => return true,
            (vk::ESCAPE, _) | (_, None) => self.stop_calls(),
            (vk::DELETE | vk::BACKSPACE, Some(app)) if bare => {
                self.edit_app(&app.id, &|app| app.keys = None);
                self.stop_calls();
            }
            // On from it, as from any other button.
            (vk::TAB, _) if !mods.ctrl && !mods.alt => {
                self.stop_calls();
                return false;
            }
            (_, Some(app)) => {
                let keys = CallKeys { ctrl: mods.ctrl, alt: mods.alt, shift: mods.shift, key };
                let other = self.about.apps.iter().find(|other| other.id != app.id && other.keys == Some(keys)).map(|other| other.name.clone());
                self.about.app_keys = match other {
                    _ if !keys.is_fit() => KeysAsk::Unfit,
                    Some(name) => KeysAsk::Others(name),
                    None => {
                        self.edit_app(&app.id, &|app| app.keys = Some(keys));
                        KeysAsk::No
                    }
                };
                if self.about.app_keys == KeysAsk::No {
                    self.shared.common.apps.look_after();
                }
                self.prefs_changed();
            }
        }
        self.damage.mark(Damage::Full);
        true
    }

    /// The keys chosen for an app may be held with Alt alone, which Windows takes for a menu's: the
    /// key, while they are being chosen, and `None` for the letter that comes after it, which would
    /// sound as a menu that is not there. Alt with F4, Space or Tab stays Windows'.
    pub(super) fn alt_call(&self, msg: u32, wparam: usize) -> Option<Option<u16>> {
        const F4: u16 = 0x73;
        let key = (wparam & 0xFFFF) as u16;
        match msg {
            WM_SYSKEYDOWN if self.about.app_keys != KeysAsk::No && !matches!(key, F4 | vk::SPACE | vk::TAB) => Some(Some(key)),
            WM_SYSCHAR if self.pane() == Pane::Apps && self.is_settings() && wparam != usize::from(b' ') => Some(None),
            _ => None,
        }
    }

    /// What app `id` kept is gone, or what `site` had in the profile it shares: the pages of it open
    /// start again.
    pub(super) fn app_emptied(&mut self, id: &str, site: Option<String>) {
        self.web.close_emptied(id);
        self.shared.order(Order::AppEmptied(id.to_string()));
        if let Some((site, app)) = site.zip(self.shared.common.apps.get(id)) {
            self.shared.order(Order::Emptied { profile: app.profile().to_string(), site });
        }
    }

    /// The app in this window forgot all it knew: it starts where it opens.
    pub(super) fn app_starts_again(&mut self, window: &mut MakoAppWindow, id: &str) {
        let home = self.web_app.as_ref().filter(|here| here.app.id == id).map(|here| here.app.url.clone());
        if let Some((home, tab)) = home.zip(self.tabs.active_id()) {
            self.navigate(window, tab, &home);
            self.paint(window);
        }
    }
}

/// What the settings' snapshots show.
#[cfg(test)]
pub(super) fn sample() -> Vec<WebApp> {
    let app = |id: &str, name: &str, url: &str| WebApp { id: id.into(), name: name.into(), url: url.into(), scope: url.into(), ..WebApp::default() };
    vec![
        WebApp { goes_on: true, keys: Some(CallKeys { ctrl: true, alt: true, shift: false, key: 0x57 }), ..app("a1", "Conversas", "https://conversas.example/") },
        WebApp { login: Login::Own, own_icon: true, ..app("a2", "Conversas 2", "https://conversas.example/") },
        app("a4", "Mapa", "https://mapa.example/app/"),
    ]
}

/// The icons of [`sample`], as the settings keep them.
#[cfg(test)]
pub(super) fn sample_icons() -> std::collections::HashMap<String, IconBitmap> {
    let colours = [("a1", 0xFF_34C759u32), ("a2", 0xFF_AF52DE), ("a4", 0xFF_FF9F0A)];
    colours.map(|(id, colour)| (id.to_string(), super::app_icon::made(&IconBitmap::new(64, 64, vec![colour; 64 * 64]), true, 64))).into()
}

#[cfg(test)]
mod tests {
    use super::super::prefs_lists::{self, tests::Sample};
    use super::*;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;

    fn t() -> &'static SonariStrings {
        sonari_strings_in(Language::EnUs)
    }

    fn with_apps() -> Sample {
        let mut sample = Sample::default();
        sample.about.apps = super::sample();
        sample.about.page_open = true;
        sample
    }

    #[test]
    fn each_app_has_a_page_beside_the_list_of_them() {
        let sample = with_apps();
        let page = prefs_lists::page(&Place::App("a2".into()), &sample.facts(t()));
        let side = page.side.as_ref().unwrap();
        assert_eq!((side.items.len(), side.chosen, side.adds, side.removes), (3, Some(1), true, true));
        assert_eq!(page.title, "Conversas 2");
        assert!(!page.help.is_empty(), "what an app cannot do is told");
        let row = |key: AppKey| page.row(Key::App(key), t()).unwrap();
        assert_eq!(row(AppKey::Icon).control, Control::Button(t().app_site_icon.to_string()));
        assert_eq!(row(AppKey::Calls).control, Control::Button(t().apps_keys_set.to_string()));
        assert!(page.groups[0].rows.iter().any(|row| row.control == Control::Info(t().app_login_own.to_string())));
        for key in [AppKey::Name, AppKey::Open, AppKey::HidesBar, AppKey::OnTop, AppKey::TakesLinks, AppKey::Counts, AppKey::GoesOn, AppKey::WithWindows, AppKey::Clear, AppKey::Remove] {
            assert!(page.row(Key::App(key), t()).is_some(), "{key:?}");
        }
    }

    #[test]
    fn with_none_it_says_how_to_make_one() {
        let mut sample = Sample::default();
        for (open, off) in [(false, true), (true, false)] {
            sample.about.page_open = open;
            for place in [Place::Pane(Pane::Apps), Place::App("a1".into())] {
                let page = prefs_lists::page(&place, &sample.facts(t()));
                assert!(page.side.is_none() && page.title == t().apps_none);
                assert_eq!(page.row(Key::App(AppKey::New), t()).unwrap().off, off, "there is a page to make it of or not");
            }
        }
    }

    #[test]
    fn the_keys_say_how_their_choosing_goes() {
        let mut sample = with_apps();
        let said = |sample: &Sample, id: &str| {
            let row = prefs_lists::page(&Place::App(id.into()), &sample.facts(t())).row(Key::App(AppKey::Calls), t()).unwrap();
            (super::super::prefs::control_text(&row).to_string(), row.note)
        };
        assert_eq!(said(&sample, "a1"), ("Ctrl + Alt + W".into(), t().apps_keys_text.into()));
        sample.about.app_keys_taken = true;
        assert_eq!(said(&sample, "a1").1, t().apps_keys_taken);
        sample.about.app_keys = KeysAsk::Asking;
        assert_eq!(said(&sample, "a1"), (t().apps_keys_press.into(), t().apps_keys_esc.into()));
        assert_eq!(said(&sample, "a2").1, t().apps_keys_unfit, "one with none has none to take away");
        sample.about.app_keys = KeysAsk::Others("Mapa".into());
        assert!(said(&sample, "a1").1.contains("Mapa"));
    }

    #[test]
    fn the_search_finds_an_app_by_its_name_and_its_address() {
        let sample = with_apps();
        for query in ["mapa", "conversas.example"] {
            let page = prefs_lists::found(query, &sample.facts(t()));
            assert!(page.groups.iter().flat_map(|g| &g.rows).any(|row| matches!(&row.page, Some((Place::App(_), _)))), "{query}");
        }
    }
}
