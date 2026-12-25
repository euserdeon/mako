//! What Sonari does with the questions pages ask: it shows the one of the tab in front on a
//! sheet over its page, answers the engine, and keeps what was said about a site.

use mako_ui::canvas::Canvas;
use mako_ui::geom::RectF;
use shell_core::i18n::sonari_strings_in;
use shell_core::sonari::settings::{Permission, PermissionKind};

use super::dialog::{self, Answer, Ask, AskKind, Part, Sheet};
use super::{Damage, SonariApp, Surface};
use crate::app_window::MakoAppWindow;

impl SonariApp {
    /// The question on screen: the first one of the tab in front.
    pub(super) fn front_sheet(&self) -> Option<usize> {
        let front = self.tabs.active_id().filter(|_| !self.is_locked())?;
        // What Sonari itself asks is asked over its own pages too (the Settings, the Favorites).
        let web = self.surface() == Surface::Web;
        self.sheets
            .iter()
            .position(|s| s.ask.tab == front && (web || matches!(s.ask.kind, AskKind::Files | AskKind::Install | AskKind::Shortcut | AskKind::Engine(_) | AskKind::Remove(_) | AskKind::Favorite(_) | AskKind::Group(_) | AskKind::Profile(_) | AskKind::App(_) | AskKind::Help | AskKind::Downloads { .. } | AskKind::Restart { .. })))
    }

    pub(super) fn ask(&mut self, window: &mut MakoAppWindow, ask: Ask) {
        let tab = ask.tab;
        self.sheets.push_back(Sheet::new(ask, std::time::Instant::now()));
        if self.tabs.active_id() == Some(tab) {
            self.take_sheet_focus(window);
        }
        self.list_dirty = true;
        self.mark_chrome();
    }

    /// The keyboard goes to the sheet, out of the page under it.
    pub(super) fn take_sheet_focus(&mut self, window: &mut MakoAppWindow) {
        if self.front_sheet().is_some() {
            self.blur_address();
            window.take_keyboard_focus();
        }
    }

    pub(super) fn answer_sheet(&mut self, window: &mut MakoAppWindow, n: usize, answer: Answer, chosen: bool) {
        let Some(sheet) = self.sheets.remove(n) else {
            return;
        };
        if let AskKind::OpenApp { site, .. } = &sheet.ask.kind {
            if answer == Answer::Allow {
                if sheet.checked
                    && !self.private
                    && let Some(scheme) = super::apps::scheme_of(&sheet.ask.url)
                {
                    self.prefs.settings.allow_app(site, &scheme);
                    self.settings_changed(window);
                }
                super::opener::open(&sheet.ask.url);
            }
        } else if let AskKind::Favorite(what) = &sheet.ask.kind {
            self.favorite_answered(window, what, &answer);
        } else if let AskKind::Group(what) = &sheet.ask.kind {
            self.group_answered(window, what, &answer);
        } else if let AskKind::Remove(what) = &sheet.ask.kind {
            self.remove_answered(window, what, &answer);
        } else if let AskKind::Profile(new) = &sheet.ask.kind {
            self.profile_answered(window, new, &answer);
        } else if let AskKind::App(new) = &sheet.ask.kind {
            self.app_answered(window, sheet.ask.tab, new, &answer);
        } else if sheet.ask.kind == AskKind::Help {
            // It was only to be read; the window had made room for it.
            self.damage.mark(Damage::Full);
        } else if let AskKind::Password(login) = &sheet.ask.kind {
            self.password_answered(login, &answer);
        } else if matches!(sheet.ask.kind, AskKind::Downloads { .. }) {
            self.leaving_answered(window, &answer);
        } else if sheet.ask.kind == AskKind::Files {
            self.downloads_answered(window, &sheet.ask, &answer);
        } else if matches!(sheet.ask.kind, AskKind::Restart { .. }) {
            if matches!(answer, Answer::Accept(_)) {
                self.shared.order(super::together::Order::Restart);
            }
        } else if sheet.ask.kind == AskKind::Install {
            self.finish_install(answer == Answer::Allow);
        } else if matches!(sheet.ask.kind, AskKind::Shortcut | AskKind::Engine(_)) {
            if let Answer::Named { name, address } = &answer
                && !address.trim().is_empty()
            {
                if let AskKind::Engine(was) = &sheet.ask.kind {
                    self.add_engine(window, was.as_ref(), name, address);
                } else {
                    self.add_shortcut(name, address);
                }
            }
        } else {
            if chosen {
                self.remember(window, &sheet.ask, &answer);
            }
            self.web.answer(sheet.ask.request, answer);
        }
        self.sheet_geom = None;
        self.list_dirty = true;
        self.mark_chrome();
        if self.front_sheet().is_none() {
            self.focus_page(window);
        }
    }

    /// A button's answer about a site's permission is kept for that site (not in a private
    /// window), so it is not asked again. Settings forgets it.
    fn remember(&mut self, window: &mut MakoAppWindow, ask: &Ask, answer: &Answer) {
        let AskKind::Permission(kind) = ask.kind else {
            return;
        };
        let value = match answer {
            Answer::Allow => Permission::Allow,
            Answer::Block => Permission::Deny,
            _ => return,
        };
        self.keep_permission(window, ask.tab, &ask.url, kind, value);
    }

    /// What was answered about `kind` for the site of `url` is kept for it, and shown by the address
    /// of tab `tab`.
    pub(super) fn keep_permission(&mut self, window: &mut MakoAppWindow, tab: u64, url: &str, kind: PermissionKind, value: Permission) {
        let told = self.told.entry(tab).or_default();
        told.retain(|(k, _)| *k != kind);
        told.push((kind, value));
        self.mark_chrome();
        if self.private {
            return;
        }
        self.prefs.settings.edit_site(url, |site| site.set_permission(kind, Some(value)));
        self.settings_changed(window);
    }

    /// The page of tab `tab` moved on: its questions are answered Cancel. A question about
    /// leaving stays, being asked by the very move, and so do Sonari's own: signing in, which a
    /// password is asked about after, moves the page on.
    pub(super) fn drop_sheets(&mut self, tab: u64) {
        let mut n = 0;
        while n < self.sheets.len() {
            if self.sheets[n].ask.tab == tab && !matches!(self.sheets[n].ask.kind, AskKind::Leave | AskKind::Install | AskKind::Shortcut | AskKind::Engine(_) | AskKind::Remove(_) | AskKind::Favorite(_) | AskKind::Group(_) | AskKind::Profile(_) | AskKind::App(_) | AskKind::Help | AskKind::Downloads { .. } | AskKind::Restart { .. } | AskKind::Password(_)) {
                if let Some(sheet) = self.sheets.remove(n) {
                    self.web.answer(sheet.ask.request, Answer::Cancel);
                }
                self.list_dirty = true;
            } else {
                n += 1;
            }
        }
    }

    /// Draws the sheet of the tab in front into the layer over the page. False when there is
    /// none to draw.
    pub(super) fn show_sheet(&mut self) -> bool {
        let Some(n) = self.front_sheet() else {
            self.sheet_geom = None;
            return false;
        };
        let page = self.layout.page;
        let (w, h) = (page.width.max(1.0) as usize, page.height.max(1.0) as usize);
        let palette = self.tokens_on(self.top_layer.as_ref());
        let glass = self.appearance.glass;
        let s = self.scale;
        let strings = sonari_strings_in(self.lang);
        let Some(layer) = self.top_layer.as_mut() else {
            return false;
        };
        let sheet = &self.sheets[n];
        let words = dialog::words(strings, &sheet.ask);
        let geom = match &sheet.ask.kind {
            AskKind::Profile(new) => super::profile_sheet::geometry(&mut self.scene.text, &words, new, strings, (w as f32, h as f32), s),
            AskKind::App(new) => super::app_sheet::geometry(&mut self.scene.text, &words, new, strings, (w as f32, h as f32), s),
            _ => dialog::geometry(&mut self.scene.text, &words, sheet, w as f32, h as f32, s),
        };
        // An app's own icon, for the question about opening it.
        let mut pending = false;
        let icon = match &sheet.ask.kind {
            AskKind::OpenApp { .. } => self.app_icon.as_ref().filter(|(uri, _)| *uri == sheet.ask.url).and_then(|(_, exe)| {
                pending = self.file_icons.is_coming(exe);
                self.file_icons.get(exe)
            }),
            AskKind::Files => self.own_icon.as_deref().and_then(|exe| {
                pending = self.file_icons.is_coming(exe);
                self.file_icons.get(exe)
            }),
            AskKind::Password(_) => {
                let side = geom.icon.map_or(0, |place| place.width as u32);
                if self.key_icon.as_ref().is_none_or(|icon| icon.width != side) {
                    self.key_icon = (side > 0).then(|| super::key_icon::draw(side));
                }
                self.key_icon.as_ref()
            }
            _ => None,
        };
        self.list_pixels.clear();
        self.list_pixels.resize(w * h, 0);
        {
            let mut canvas = Canvas::new(&mut self.list_pixels, w, h);
            if matches!(sheet.ask.kind, AskKind::Profile(_)) {
                self.scene.draw_new_profile(&mut canvas, &words, sheet, &geom, strings, &palette, s);
            } else if matches!(sheet.ask.kind, AskKind::App(_)) {
                self.scene.draw_new_app(&mut canvas, &words, sheet, &geom, strings, &palette, s);
            } else {
                dialog::draw(&mut canvas, &mut self.scene.text, &words, sheet, &geom, icon, pending, &palette, glass, s);
            }
        }
        let whole = RectF::new(0.0, 0.0, w as f32, h as f32);
        let on = super::glass::panel_glass(geom.panel, whole, dialog::panel_radius(sheet, s));
        let area = shell_core::ScreenRect::new(page.x as i32, page.y as i32, w as i32, h as i32);
        let _ = layer.show_veiled(area, dialog::veil(sheet), &self.list_pixels, on);
        self.list = None;
        self.popover_panel = Some(page);
        self.sheet_geom = Some(geom);
        true
    }

    /// The part of the sheet under `(x, y)` in the window.
    fn sheet_part(&self, x: f32, y: f32) -> Option<Part> {
        let page = self.layout.page;
        self.sheet_geom.as_ref()?.part_at(x - page.x, y - page.y)
    }

    /// The pointer over the page while a sheet covers it.
    pub(super) fn sheet_hover(&mut self, x: f32, y: f32) {
        let part = self.sheet_part(x, y);
        if let Some(n) = self.front_sheet()
            && self.sheets[n].hover != part
        {
            self.sheets[n].hover = part;
            self.list_dirty = true;
        }
    }

    pub(super) fn sheet_press(&mut self, x: f32, y: f32) {
        let part = self.sheet_part(x, y);
        let Some(n) = self.front_sheet() else {
            return;
        };
        let sheet = &mut self.sheets[n];
        match part {
            Some(Part::Field(_)) => {
                sheet.focus = part;
                sheet.pressed = None;
            }
            // A pop-up opens as the button goes down.
            Some(part @ (Part::Folder | Part::Login)) => {
                sheet.pressed = None;
                self.use_sheet_part(n, part, false);
            }
            _ => {
                sheet.pressed = part;
                sheet.hover = part;
            }
        }
        self.list_dirty = true;
    }

    /// Whether the button let go of answers the sheet.
    pub(super) fn sheet_release(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) -> bool {
        let part = self.sheet_part(x, y);
        let Some(n) = self.front_sheet() else {
            return false;
        };
        let Some(pressed) = self.sheets[n].pressed.take() else {
            return false;
        };
        self.list_dirty = true;
        if pressed == Part::Check {
            if part == Some(Part::Check) {
                self.sheets[n].checked = !self.sheets[n].checked;
                self.sheets[n].focus = Some(Part::Check);
            }
            return true;
        }
        if pressed.is_choice() {
            if part == Some(pressed) {
                self.use_sheet_part(n, pressed, false);
            }
            return true;
        }
        if part == Some(pressed)
            && self.sheets[n].armed(std::time::Instant::now())
            && let Some(answer) = self.sheets[n].answer(pressed)
        {
            self.answer_sheet(window, n, answer, true);
        }
        true
    }
}
