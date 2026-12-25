//! What a click does in the settings: the controls and the pictures, the menu a pop-up opens over
//! itself, the fields typed in where they are, and a profile made or deleted.

use mako_ui::widgets::text_field::TextField;
use shell_core::i18n::fill;
use shell_core::sonari::{profiles, web_apps};
use shell_ui::{AnchorPlacement, GlassMenuIcon, MENU_ITEM_HEIGHT_DIPS, WebIcon};

use super::extensions_ui::Pick;
use super::import::File;
use super::input::{make_default_browser, open_external_url};
use super::menus::{Action, Builder};
use super::dialog::{Ask, AskKind};
use super::prefs::{self, AppKey, Control, Key, Pane, PrefHit};
use super::prefs_lists;
use super::profile_picks::Of;
use super::prefs_place::GLYPH_ROOM;
use super::prefs_places::{Kept, Place};
use super::together::Errand;
use super::{Damage, SonariApp, Surface};
use crate::app_window::MakoAppWindow;

/// Chrome's store of extensions.
const STORE: &str = "https://chromewebstore.google.com/";
/// Where the words of a menu with ticks start, and those of a pop-up, in DIPs; and where they do when
/// there is a symbol before them.
const MENU_WORDS: [f32; 2] = [32.0, 48.0];
const POPUP_WORDS: [f32; 2] = [12.0, 12.0 + GLYPH_ROOM];

/// Where a menu's own corner goes for its row `chosen` to lie over a pop-up at `rect`, word on word.
pub(super) fn over(rect: mako_ui::geom::RectF, chosen: usize, marked: bool, s: f32) -> (f32, f32) {
    let marked = usize::from(marked);
    let (_, inset, _) = shell_ui::concentric_menu_radii(s);
    let row = (MENU_ITEM_HEIGHT_DIPS * s).round();
    (rect.x + (POPUP_WORDS[marked] - MENU_WORDS[marked]) * s, rect.center_y() - inset - (chosen as f32 + 0.5) * row)
}

impl SonariApp {
    /// The button went down at `(x, y)`: a pop-up there opens at once, as on the Mac.
    pub(super) fn choice_press(&mut self, x: f32, y: f32) -> bool {
        if self.surface() != Surface::Settings || self.front_sheet().is_some() {
            return false;
        }
        let page = self.prefs_page();
        let hit = self.prefs_geom(&page).hit_on(&page, self.prefs_nav.state.choosing, x, y);
        match hit.filter(|hit| self.prefs_answer(hit)) {
            Some(PrefHit::Control(key)) => self.open_choice(key),
            _ => false,
        }
    }

    /// Opens the menu of the pop-up `key` over it, its choice of now ticked and where it was. False
    /// when it is no pop-up.
    pub(super) fn open_choice(&mut self, key: Key) -> bool {
        if key == Key::TranslateInto {
            return self.open_targets();
        }
        let page = self.prefs_page();
        let Some(row) = page.row(key, self.strings()).filter(|row| !row.off) else {
            return false;
        };
        let (Control::Choice(choices, now), Some(rect)) = (&row.control, self.prefs_geom(&page).control(key)) else {
            return false;
        };
        let whole = prefs_lists::whole_favorites(&self.profile_shown().unwrap_or_default());
        let mut menu = Builder::default();
        for (n, choice) in choices.iter().enumerate() {
            // The folders have their mark, as what is chosen of them has.
            let icon = match key {
                Key::StartFolder if n == 0 => WebIcon::Star.into(),
                Key::StartFolder => WebIcon::Folder.into(),
                Key::ProfileFavorites if n < whole => WebIcon::Star.into(),
                Key::ProfileFavorites => WebIcon::Folder.into(),
                Key::DownloadPlace if n < 2 && row.glyph.is_some() => WebIcon::Folder.into(),
                _ => GlassMenuIcon::None,
            };
            menu.item_with(choice, icon, None, Action::Pref(key, n), n == *now, true);
        }
        self.prefs_nav.leave_fields();
        self.prefs_search_focused = false;
        self.pending_menu = Some(menu.pending(over(rect, *now, row.glyph.is_some(), self.scale), AnchorPlacement::Over));
        true
    }

    /// Choice `n` of `key`, from its menu or among its pictures.
    pub(super) fn pick_pref(&mut self, window: &mut MakoAppWindow, key: Key, n: usize) {
        self.damage.mark(Damage::Full);
        match key {
            Key::Import => return self.import_from(n),
            // The last one is another, which Windows is asked for.
            Key::DownloadPlace if n == 2 => return self.pending_folder = true,
            Key::StyleSheet if n > usize::from(!self.prefs.settings.style_sheet.is_empty()) => {
                return self.pending_pick = Some(Pick::StyleSheet);
            }
            _ => {}
        }
        if self.choose_pref(key, n) {
            self.settings_changed(window);
        }
    }

    /// Turns a switch of the settings, wherever it is. One that puts a widget on the Start Page, or
    /// takes it from there, can be undone there.
    fn turn_switch(&mut self, key: Key, on: bool) {
        if self.turn_line(key, on) {
            return;
        }
        let before = self.prefs.settings.start_pages.clone();
        prefs::set_toggle(&mut self.prefs.settings, key, on);
        self.page_steps.done(before, &self.prefs.settings.start_pages);
    }

    pub(super) fn activate_pref(&mut self, window: &mut MakoAppWindow, hit: PrefHit) {
        if !self.prefs_answer(&hit) {
            return;
        }
        match hit {
            PrefHit::Pane(pane) => {
                self.prefs_search = TextField::new("", 200);
                self.set_pane(pane);
            }
            PrefHit::Search => {}
            PrefHit::Up => self.prefs_up(),
            PrefHit::Page(n) => self.open_row(n),
            PrefHit::List(hit) => self.act_on_list(window, hit, self.page_mods),
            PrefHit::Picture(key, n) => self.pick_pref(window, key, n),
            PrefHit::Half(n) => {
                let page = self.prefs_page();
                if let Some((_, place)) = page.halves.get(n) {
                    self.go_to(place.clone());
                    self.prefs_nav.rest_on(PrefHit::Half(n));
                }
            }
            PrefHit::Side(n) => {
                let page = self.prefs_page();
                if let Some(item) = page.side.as_ref().and_then(|side| side.items.get(n)) {
                    self.go_to(item.place.clone());
                    self.prefs_nav.rest_on(PrefHit::Side(n));
                }
            }
            PrefHit::SideCheck(n) => {
                let page = self.prefs_page();
                let item = page.side.as_ref().and_then(|side| side.items.get(n));
                if let Some((Place::Extension(id), Some(on))) = item.map(|item| (&item.place, item.check))
                    && let Some(at) = self.about.extensions.iter().position(|ext| ext.id == *id)
                {
                    self.set_extension_enabled(at, !on);
                    self.prefs_changed();
                }
            }
            PrefHit::SideAdd if self.pane() == Pane::Apps => self.send(Errand::NewApp),
            PrefHit::SideRemove if self.pane() == Pane::Apps => self.press_app(window, AppKey::Remove),
            PrefHit::SideAdd => self.add_profile(window),
            PrefHit::SideRemove => self.ask_delete_profile(window),
            PrefHit::Control(key) => self.use_pref(window, key),
            PrefHit::Help => self.show_help(window),
        }
    }

    fn use_pref(&mut self, window: &mut MakoAppWindow, key: Key) {
        let page = self.prefs_page();
        let Some(row) = page.row(key, self.strings()).filter(|row| !row.off) else {
            return;
        };
        match row.control {
            Control::Toggle(on) => {
                self.turn_switch(key, !on);
                self.settings_changed(window);
            }
            Control::Text => self.edit_field(key),
            Control::Update { .. } => self.update_step(window),
            Control::Button(_) if self.press_line_button(window, key) => {}
            Control::Button(_) => self.press_button(window, key),
            Control::Symbols(chosen) => self.open_marks(Of::Symbols, key, prefs::index_of(&profiles::Symbol::ALL, chosen)),
            Control::Tints(chosen) => self.open_marks(Of::Tints, key, prefs::index_of(&profiles::Tint::ALL, chosen)),
            // Pop-ups answer on the press, and pictures each for itself.
            Control::Choice(..) | Control::Pictures(..) | Control::Info(_) => {}
        }
    }

    /// Brings all the symbols, or all the colours, out of what is on the row of `key`.
    fn open_marks(&mut self, of: Of, key: Key, chosen: usize) {
        let page = self.prefs_page();
        let geom = self.prefs_geom(&page);
        let from = if of == Of::Symbols { geom.more_marks(key, self.scale) } else { geom.control(key) };
        if let Some(from) = from {
            let keys = self.prefs_nav.focus().is_some();
            self.open_picks(of, from, chosen, false, keys);
        }
    }

    fn press_button(&mut self, window: &mut MakoAppWindow, key: Key) {
        match key {
            Key::DefaultBrowser => make_default_browser(),
            Key::Welcome => self.send(Errand::Welcome),
            Key::PrivacyReport => self.send(Errand::PrivacyReport),
            Key::UpdateNotes => self.send(Errand::News),
            Key::ExtStore => self.send(Errand::Page(STORE.to_string())),
            Key::Relaunch => self.ask_restart(window),
            Key::Proxy => open_external_url("ms-settings:network-proxy"),
            Key::Certificates => {
                let _ = std::process::Command::new("rundll32.exe").args(["cryptui.dll,CryptUIStartCertMgr"]).spawn();
            }
            Key::ClearData => {
                let menu = self.history_choices();
                self.menu_under(key, menu);
            }
            Key::Import => {
                let menu = self.import_menu();
                self.menu_under(key, menu);
            }
            Key::ImportPasswords => self.ask_import(File::Passwords),
            Key::ExtPackage => self.pending_pick = Some(Pick::Package),
            Key::ExtFolder => self.pending_pick = Some(Pick::Folder),
            Key::StartPicture => self.pending_pick = Some(Pick::StartPicture),
            Key::ExtOpen(n) => self.open_extension_page(window, n),
            Key::ExtRemove(n) => self.ask_remove_extension(window, n),
            Key::Reset => {
                // What the user made of the Start Page is no setting: it has its own reset.
                self.prefs.settings.reset();
                self.settings_changed(window);
            }
            Key::SetHomepage => {
                let page = self.shared.front_page.borrow().clone();
                if let Some(url) = page {
                    self.prefs.settings.homepage = url;
                    self.settings_changed(window);
                }
            }
            Key::MorePrivacy => self.set_pane(Pane::Advanced),
            Key::App(which) => self.press_app(window, which),
            Key::PasswordsOpen => self.go_to(Place::Kept(Kept::Passwords)),
            Key::ProfileStart => self.add_profile(window),
            Key::TranslateAgain(n) => self.translate_again(window, n),
            _ => {}
        }
    }

    /// What the question mark in the corner tells of the section shown.
    fn show_help(&mut self, window: &mut MakoAppWindow) {
        let page = self.prefs_page();
        let Some(tab) = self.tabs.active_id().filter(|_| !page.help.is_empty()) else {
            return;
        };
        let origin = self.pane().label(self.strings()).to_string();
        self.sheets.retain(|sheet| sheet.ask.kind != AskKind::Help);
        self.ask(window, Ask { request: 0, tab, url: String::new(), origin, kind: AskKind::Help, message: page.help.clone() });
        self.damage.mark(Damage::Full);
    }

    /// Opens `menu` under the button `key`.
    fn menu_under(&mut self, key: Key, menu: Builder) {
        let page = self.prefs_page();
        if let Some(rect) = self.prefs_geom(&page).control(key) {
            self.menu_below(rect, menu);
        }
    }

    /// Where bookmarks, history and passwords can come from, and the tabs that came last.
    fn import_menu(&self) -> Builder {
        let t = self.strings();
        let mut menu = Builder::default();
        let browsers = self.about.browsers.len();
        for (n, name) in self.about.browsers.iter().enumerate() {
            menu.item(name, WebIcon::Down, None, Action::Pref(Key::Import, n));
        }
        menu.separator();
        menu.item(t.import_file, WebIcon::Book, None, Action::Pref(Key::Import, browsers));
        menu.item(t.import_passwords, WebIcon::Keys, None, Action::Pref(Key::Import, browsers + 1));
        if let Some((_, browser)) = &self.about.imported_tabs {
            menu.separator();
            menu.item(&fill(t.import_tabs_row, &[browser]), WebIcon::Grid, None, Action::Pref(Key::Import, browsers + 2));
        }
        menu
    }

    fn import_from(&mut self, n: usize) {
        match n.checked_sub(self.about.browsers.len()) {
            None => self.import_browser(n),
            Some(0) => self.ask_import(File::Bookmarks),
            Some(1) => self.ask_import(File::Passwords),
            Some(_) => {
                if let Some((group, _)) = self.about.imported_tabs {
                    self.send(Errand::Group(group));
                }
            }
        }
    }

    /// The text of `key` is typed in where it is.
    pub(super) fn edit_field(&mut self, key: Key) {
        if self.pref_field.as_ref().is_some_and(|(open, _)| *open == key) {
            return;
        }
        let mut field = match key {
            Key::ProfileName => TextField::new(&self.name_shown(), profiles::LONGEST),
            Key::App(_) => TextField::new(&self.app_of_page().map(|app| app.name).unwrap_or_default(), web_apps::LONGEST),
            _ => TextField::new(&self.prefs.settings.homepage, 2048),
        };
        field.select_all();
        self.pref_field = Some((key, field));
        self.damage.mark(Damage::Full);
    }

    /// What the profile shown is called.
    fn name_shown(&self) -> String {
        let profile = self.profile_shown().and_then(|id| self.prefs.settings.profiles.get(&id));
        profile.map_or(String::new(), |profile| prefs_lists::profile_name(profile, self.strings()).to_string())
    }

    /// What was typed is what it is from now on.
    pub(super) fn commit_field(&mut self, window: &mut MakoAppWindow) {
        let Some((key, field)) = self.pref_field.take() else {
            return;
        };
        self.damage.mark(Damage::Full);
        if key == Key::App(AppKey::Name) {
            return self.call_app(field.text());
        }
        if key == Key::ProfileName {
            // One left blank keeps the name it had, and the first one's own follows the language.
            let name = profiles::tidy_name(field.text()).filter(|name| *name != self.name_shown());
            let id = self.profile_shown();
            let Some((name, profile)) = name.zip(id.and_then(|id| self.prefs.settings.profiles.get_mut(&id))) else {
                return;
            };
            profile.name = name;
        } else {
            self.prefs.settings.homepage = field.text().trim().to_string();
        }
        self.settings_changed(window);
    }

    /// Profile `id` goes, with its windows and all that was its own.
    pub(super) fn delete_profile(&mut self, window: &mut MakoAppWindow, id: &str) {
        if self.prefs.settings.remove_profile(id) {
            self.settings_changed(window);
            self.profile_deleted(window, id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mako_ui::geom::RectF;

    #[test]
    fn the_choice_of_now_lies_over_its_pop_up() {
        for s in [1.0f32, 1.25, 1.5, 2.0] {
            let rect = RectF::new(300.0 * s, 200.0 * s, 333.0 * s, 24.0 * s);
            let (_, inset, _) = shell_ui::concentric_menu_radii(s);
            let row = (MENU_ITEM_HEIGHT_DIPS * s).round();
            for (chosen, marked) in [(0, 0), (3, 1), (9, 0)] {
                let (x, y) = over(rect, chosen, marked == 1, s);
                assert_eq!(x + MENU_WORDS[marked] * s, rect.x + POPUP_WORDS[marked] * s);
                assert_eq!(y + inset + row * chosen as f32 + row * 0.5, rect.center_y());
            }
        }
    }
}
