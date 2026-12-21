//! What Sonari does with the questions pages ask: it shows the one of the tab in front on a
//! sheet over its page, answers the engine, and keeps what was said about a site.

use mako_ui::canvas::Canvas;
use shell_core::i18n::sonari_strings_in;
use shell_core::sonari::settings::Permission;

use super::dialog::{self, Answer, Ask, AskKind, Part, Sheet};
use super::{SonariApp, Surface, tokens};
use crate::app_window::MakoAppWindow;

impl SonariApp {
    /// The question on screen: the first one of the tab in front.
    pub(super) fn front_sheet(&self) -> Option<usize> {
        let front = self.tabs.active_id()?;
        // Adding an extension is asked over Sonari's own pages too (the Settings).
        let web = self.surface() == Surface::Web;
        self.sheets
            .iter()
            .position(|s| s.ask.tab == front && (web || matches!(s.ask.kind, AskKind::Install | AskKind::Shortcut | AskKind::Engine)))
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
        if sheet.ask.kind == AskKind::Install {
            self.finish_install(answer == Answer::Allow);
        } else if matches!(sheet.ask.kind, AskKind::Shortcut | AskKind::Engine) {
            if let Answer::Named { name, address } = &answer
                && !address.trim().is_empty()
            {
                if sheet.ask.kind == AskKind::Shortcut {
                    self.add_shortcut(name, address);
                } else {
                    self.add_engine(window, name, address);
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
        if self.private {
            return;
        }
        self.prefs.settings.edit_site(&ask.url, |site| site.set_permission(kind, Some(value)));
        self.settings_changed(window);
    }

    /// The page of tab `tab` moved on: its questions are answered Cancel. A question about
    /// leaving stays, being asked by the very move.
    pub(super) fn drop_sheets(&mut self, tab: u64) {
        let mut n = 0;
        while n < self.sheets.len() {
            if self.sheets[n].ask.tab == tab && !matches!(self.sheets[n].ask.kind, AskKind::Leave | AskKind::Install | AskKind::Shortcut | AskKind::Engine) {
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
        let dark = self.dark();
        let palette = tokens(&self.appearance, dark);
        let glass = self.appearance.glass;
        let s = self.scale;
        let strings = sonari_strings_in(self.lang);
        let Some(layer) = self.top_layer.as_mut() else {
            return false;
        };
        let sheet = &self.sheets[n];
        let words = dialog::words(strings, &sheet.ask);
        let geom = dialog::geometry(&mut self.scene.text, &words, sheet, w as f32, h as f32, s);
        self.list_pixels.clear();
        self.list_pixels.resize(w * h, 0);
        {
            let mut canvas = Canvas::new(&mut self.list_pixels, w, h);
            dialog::draw(&mut canvas, &mut self.scene.text, &words, sheet, &geom, &palette, glass, s);
        }
        let _ = layer.show(page.x as i32, page.y as i32, w as u32, h as u32, &self.list_pixels);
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
        if part == Some(pressed)
            && self.sheets[n].armed(std::time::Instant::now())
            && let Some(answer) = self.sheets[n].answer(pressed)
        {
            self.answer_sheet(window, n, answer, true);
        }
        true
    }
}
