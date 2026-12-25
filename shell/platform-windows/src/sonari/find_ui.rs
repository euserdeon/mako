//! What the window does for Find on Page: opening and closing the bar, the keys and clicks that
//! reach it, and drawing it in its layer.

use mako_ui::canvas::Canvas;
use mako_ui::widgets::text_field::FieldEvent;
use shell_core::i18n::sonari_strings_in;

use super::find::{self, FindBar, Part};
use super::{Damage, SonariApp, Surface};
use crate::app_kit::clipboard::SystemClipboard;
use crate::app_kit::input::{to_ui_key, to_ui_modifiers};
use crate::app_window::{MakoAppWindow, WinModifiers, vk};

impl SonariApp {
    /// Ctrl+F: the bar opens over the page in front, its field ready.
    pub(super) fn open_find(&mut self, window: &mut MakoAppWindow) {
        if self.surface() != Surface::Web {
            return;
        }
        let Some(tab) = self.tabs.active_id() else {
            return;
        };
        if self.find.as_ref().is_none_or(|b| b.tab != tab) {
            self.find = Some(FindBar::new(tab));
        } else if let Some(bar) = self.find.as_mut() {
            bar.field.select_all();
        }
        self.commit_side(window);
        self.find_focused = true;
        self.blur_address();
        window.take_keyboard_focus();
        self.list_dirty = true;
        self.mark_chrome();
    }

    /// Closes the bar; `refocus` gives the page the keyboard again.
    pub(super) fn close_find(&mut self, window: &mut MakoAppWindow, refocus: bool) {
        if let Some(bar) = self.find.take() {
            self.web.find_stop(bar.tab);
        }
        self.find_focused = false;
        self.find_geom = None;
        self.list_dirty = true;
        if refocus {
            self.focus_page(window);
        }
        self.mark_chrome();
    }

    /// Ctrl+G and Ctrl+Shift+G, the arrows of the bar.
    pub(super) fn find_step(&mut self, forward: bool) {
        if let Some(bar) = self.find.as_ref().filter(|b| b.count > 0) {
            self.web.find_step(bar.tab, forward);
        }
    }

    pub(super) fn search_again(&mut self) {
        if let Some(bar) = self.find.as_mut() {
            let term = bar.field.text().to_string();
            if term.is_empty() {
                bar.count = 0;
                bar.active = 0;
                self.web.find_stop(bar.tab);
            } else {
                self.web.find_start(bar.tab, &term);
            }
            self.list_dirty = true;
            self.mark_chrome();
        }
    }

    /// Whether what is typed goes to the bar's field: over the page it was opened on, and never from
    /// behind another tab, where the bar waits out of sight.
    fn find_takes_keys(&self) -> bool {
        self.find_focused && self.surface() == Surface::Web && self.find.as_ref().is_some_and(|b| Some(b.tab) == self.tabs.active_id())
    }

    /// A key while the field has the keyboard. False for the ones that work anywhere.
    pub(super) fn find_key(&mut self, window: &mut MakoAppWindow, key: u16, mods: WinModifiers) -> bool {
        if !self.find_takes_keys() {
            return false;
        }
        match key {
            vk::ESCAPE => self.close_find(window, true),
            vk::ENTER => self.find_step(!mods.shift),
            _ => {
                if super::command_for(key, mods).is_some() {
                    return false;
                }
                let mut clipboard = SystemClipboard;
                let event = self
                    .find
                    .as_mut()
                    .map(|b| b.field.key(to_ui_key(key), to_ui_modifiers(mods), &mut clipboard));
                match event {
                    Some(FieldEvent::Edited) => self.search_again(),
                    Some(FieldEvent::Ignored) | None => return true,
                    Some(_) => {}
                }
            }
        }
        self.list_dirty = true;
        self.mark_chrome();
        true
    }

    pub(super) fn find_char(&mut self, ch: char) -> bool {
        if !self.find_takes_keys() {
            return false;
        }
        let edited = self.find.as_mut().is_some_and(|b| b.field.char(ch) == FieldEvent::Edited);
        if edited {
            self.search_again();
        }
        true
    }

    /// A press on the bar. True when it was on it.
    pub(super) fn find_press(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) -> bool {
        let Some(geom) = self.find_geom.as_ref().filter(|g| g.contains(x, y)) else {
            return false;
        };
        match geom.part_at(x, y) {
            Some(Part::Previous) => self.find_step(false),
            Some(Part::Next) => self.find_step(true),
            Some(Part::Done) => self.close_find(window, true),
            _ => {
                self.find_focused = true;
                self.blur_address();
                window.take_keyboard_focus();
            }
        }
        self.list_dirty = true;
        true
    }

    pub(super) fn find_hover(&mut self, x: f32, y: f32) {
        let part = self.find_geom.as_ref().and_then(|g| g.part_at(x, y));
        if let Some(bar) = self.find.as_mut()
            && bar.hover != part
        {
            bar.hover = part;
            self.list_dirty = true;
        }
    }

    /// Draws the bar in its layer, or hides the layer.
    pub(super) fn show_find(&mut self) {
        let front = self.tabs.active_id();
        // The report and the welcome are of the window itself, under every panel.
        let covered = self.privacy.report_open() || self.welcome.open();
        let visible = !covered && self.surface() == Surface::Web && self.find.as_ref().is_some_and(|b| Some(b.tab) == front);
        let palette = self.tokens_on(self.find_layer.as_ref());
        let Some(layer) = self.find_layer.as_mut() else {
            return;
        };
        let (true, Some(bar)) = (visible, self.find.as_ref()) else {
            layer.hide();
            self.find_geom = None;
            return;
        };
        let t = sonari_strings_in(self.lang);
        let geom = find::geometry(&mut self.scene.text, t, self.layout.page, self.scale);
        let (w, h) = (geom.layer.width as usize, geom.layer.height as usize);
        self.find_pixels.clear();
        self.find_pixels.resize(w * h, 0);
        {
            let mut canvas = Canvas::new(&mut self.find_pixels, w, h);
            find::draw(&mut canvas, &mut self.scene.text, t, bar, &geom, &palette, self.scale);
        }
        let bar = mako_ui::geom::RectF::new(geom.layer.x + geom.bar.x, geom.layer.y + geom.bar.y, geom.bar.width, geom.bar.height);
        let glass = super::glass::panel_glass(bar, geom.layer, (geom.bar.height * 0.5).round());
        let _ = layer.show_panel(geom.layer.x as i32, geom.layer.y as i32, w as u32, h as u32, &self.find_pixels, Some(glass));
        self.find_geom = Some(geom);
        self.damage.mark(Damage::Clean);
    }
}
