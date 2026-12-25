//! What an inspector asks of the window it is in: its menus and lists in Mako's glass, what it copies,
//! opens and has kept, and the keys that are Sonari's.

use std::collections::HashMap;

use mako_ui::widgets::text_field::Clipboard;
use serde_json::{Value, json};
use shell_core::ScreenRect;
use shell_ui::AnchorPlacement;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow;

use super::apart::Look;
use super::{Ask, File, Row, Show, page_of};
use crate::app_window::{MakoAppWindow, WinModifiers};
use crate::sonari::dialog::Answer;
use crate::sonari::menus::{self, Action, Builder, Elsewhere};
use crate::sonari::web::{MenuTarget, PageMenuItem};
use crate::sonari::{Command, SonariApp, command_for, dialogs};

/// What the window remembers of what its inspectors asked.
#[derive(Default)]
pub(in crate::sonari) struct Asked {
    /// The tab whose inspector's menu is open.
    pub(in crate::sonari) menu: Option<u64>,
    /// A file to be kept, once the window is free to ask where.
    save: Option<(File, Option<HWND>)>,
    /// Where it goes, once chosen.
    saved: dialogs::Reply<(File, Option<String>)>,
    /// Where each was kept before, by what the inspector calls it.
    kept: HashMap<String, String>,
}

/// Puts `rows` in `b`, as the inspector has them.
fn fill(b: &mut Builder, rows: &[Row]) {
    use shell_ui::GlassMenuIcon::None as Bare;
    for row in rows {
        match row {
            Row::Item { id, label, enabled, checked } => {
                b.item_with(label, Bare, None, Action::InspectorItem(*id), *checked, *enabled);
            }
            Row::Menu { label, rows, .. } => {
                b.submenu(label, Bare, |b| fill(b, rows));
            }
            Row::Line => {
                b.separator();
            }
        }
    }
}

impl SonariApp {
    /// The page the Web Inspector can be opened on now, with it turned on in the settings.
    fn inspectable(&self) -> Option<u64> {
        self.page_in_front().filter(|_| self.settings().show_develop)
    }

    /// Opens the Web Inspector on the page in front to show `then`; closes it when it is there and
    /// nothing is asked of it.
    pub(in crate::sonari) fn inspect(&mut self, then: Option<Show>) {
        match (self.inspectable(), then) {
            (Some(id), None) => self.web.toggle_inspector(id),
            (Some(id), then) => self.web.inspect(id, then),
            (None, _) => {}
        }
    }

    /// The engine's own developer tools, in a window of theirs.
    pub(in crate::sonari) fn engine_tools(&self) {
        if let Some(id) = self.inspectable() {
            self.web.engine_tools(id);
        }
    }

    /// The inspectors' own windows are as this one is.
    pub(in crate::sonari) fn dress_inspectors(&mut self) {
        let look = Look { appearance: self.appearance, dark: self.dark(), buttons: self.settings().window_buttons, lang: self.lang, accent: self.palette().blue };
        self.web.dress_inspectors(look);
    }

    /// The inspector of tab `id` asks something.
    pub(in crate::sonari) fn inspector_asked(&mut self, window: &mut MakoAppWindow, id: u64, ask: Ask) {
        match ask {
            Ask::Menu { rows, at } => {
                let mut b = Builder::default();
                fill(&mut b, &rows);
                let anchor = self.web.inspector_point(id, (at.0 as f32, at.1 as f32));
                self.inspector_menu_ends(None);
                match anchor.filter(|_| !b.is_empty()) {
                    Some(anchor) => {
                        self.inspector_menu(window, id, b, anchor, AnchorPlacement::Cursor);
                        self.inspector.menu = Some(id);
                    }
                    None => self.web.tell_inspector(id, &json!({"host": true, "menu": null})),
                }
            }
            Ask::List(asked) => self.inspector_list(window, id, &asked),
            Ask::Field { request, items, target } => self.inspector_field(window, id, request, &items, &target),
            Ask::Key { vk, mods } => self.inspector_key(window, id, vk, mods),
            Ask::Copy(text) => crate::app_kit::clipboard::SystemClipboard.set_text(&text),
            Ask::Open(url) => {
                self.open_beside(window, &url, true);
                self.comes_front(window);
            }
            Ask::Save(file) => {
                match self.inspector.kept.get(&file.url).filter(|_| !file.anew).cloned() {
                    Some(path) => self.inspector_keeps(&file, &path),
                    None => self.inspector.save = Some((file, self.web.inspector_window(id))),
                }
            }
            Ask::Placed(place) => {
                self.prefs.settings.inspector = place;
                self.persist(window);
            }
            Ask::Front { .. } => {
                if let Some(n) = self.tabs.index_of(id).filter(|_| self.tabs.active_id() != Some(id)) {
                    self.select_tab(window, n);
                    self.after_switch(window);
                }
                self.comes_front(window);
            }
        }
    }

    /// The window comes forward from behind an inspector's own.
    fn comes_front(&self, window: &MakoAppWindow) {
        if !window.is_active() {
            // SAFETY: Brings this thread's window to the front, from another of its own.
            let _ = unsafe { SetForegroundWindow(window.hwnd()) };
        }
    }

    /// Opens `b` at `anchor`, a point of the screen, over the inspector of tab `id`.
    fn inspector_menu(&mut self, window: &mut MakoAppWindow, id: u64, b: Builder, anchor: (i32, i32), placement: AnchorPlacement) {
        window.release_pointer();
        let display = crate::dpi::monitor_metrics_at(ScreenRect::new(anchor.0, anchor.1, 1, 1));
        let elsewhere = Elsewhere {
            anchor,
            display: display.screen_rect,
            scale: if self.web.inspector_window(id).is_some() { display.dpi_scale } else { self.scale },
            // The window with its page loses nothing when a menu opens over another.
            apart: self.web.inspector_window(id).is_some(),
        };
        self.web.inspector_menu_is(id, true);
        self.pending_menu = Some(b.pending((0.0, 0.0), placement).at(elsewhere));
    }

    /// A list of a field of its own was opened: Sonari's menu shows it just below.
    fn inspector_list(&mut self, window: &mut MakoAppWindow, id: u64, asked: &Value) {
        if asked["k"] != "open" {
            return;
        }
        let ui = page_of(id);
        if let Some(older) = self.select_menu.take() {
            self.web.post_json(older, &json!({"sonari": "sel", "k": "pick", "i": -1}).to_string());
        }
        let rows = crate::sonari::autofill::select_rows(asked);
        let chosen = asked["at"].as_i64().unwrap_or(-1) as i32;
        let dpr = asked["dpr"].as_f64().unwrap_or(1.0);
        let n = |i: usize| asked["r"][i].as_f64().map(|v| (v * dpr) as f32);
        let below = n(0).zip(n(1)).zip(n(3)).map(|((x, y), h)| (x, y + h + 4.0 * self.scale));
        match below.and_then(|at| self.web.inspector_point(id, at)).filter(|_| !rows.is_empty()) {
            Some(anchor) => {
                self.inspector_menu(window, id, menus::select_menu(&rows, chosen), anchor, AnchorPlacement::BelowLeft);
                self.select_menu = Some(ui);
            }
            None => self.web.post_json(ui, &json!({"sonari": "sel", "k": "pick", "i": -1}).to_string()),
        }
    }

    /// A right click in it that it has no menu for: that of a field, or of what is selected.
    fn inspector_field(&mut self, window: &mut MakoAppWindow, id: u64, request: u64, items: &[PageMenuItem], target: &MenuTarget) {
        if let Some(older) = self.page_menu.take() {
            self.web.answer(older, Answer::Cancel);
        }
        let b = menus::own_field_menu(self.strings(), target, items);
        let anchor = self.web.inspector_point(id, (target.at.0 as f32, target.at.1 as f32));
        match anchor.filter(|_| !b.is_empty()) {
            Some(anchor) => {
                self.inspector_menu(window, id, b, anchor, AnchorPlacement::Cursor);
                self.savable = Vec::new();
                self.page_menu = Some(request);
            }
            None => self.web.answer(request, Answer::Cancel),
        }
    }

    /// The menu open over an inspector closed: it is told what was chosen, and that it is over.
    pub(in crate::sonari) fn inspector_menu_ends(&mut self, outcome: Option<&Action>) {
        let Some(id) = self.inspector.menu.take() else {
            return;
        };
        let chosen = match outcome {
            Some(Action::InspectorItem(item)) => json!(item),
            _ => Value::Null,
        };
        self.web.tell_inspector(id, &json!({"host": true, "menu": chosen}));
        self.keyboard_back_to(page_of(id));
    }

    /// The keyboard goes back to page `ui`, which a menu took it from.
    pub(in crate::sonari) fn keyboard_back_to(&mut self, ui: u64) {
        if let Some(id) = super::tab_of(ui) {
            self.web.inspector_menu_is(id, false);
        }
        self.web.focus(ui);
    }

    fn inspector_key(&mut self, window: &mut MakoAppWindow, id: u64, vk: u16, mods: WinModifiers) {
        match command_for(vk, mods) {
            Some(Command::WebInspector) => {
                self.web.close_inspector(id);
            }
            Some(Command::CloseTab) if self.web.inspector_window(id).is_some() => {
                self.web.close_inspector(id);
            }
            Some(command) => {
                self.run(window, command);
                if self.web.inspector_window(id).is_some() && !matches!(command, Command::NewWindow | Command::NewPrivateWindow) {
                    self.comes_front(window);
                }
            }
            None => {}
        }
    }

    /// What was put off until the window was free: where a file goes, asked and answered.
    pub(in crate::sonari) fn inspector_saves(&mut self, window: &MakoAppWindow) {
        if let Some((file, path)) = self.inspector.saved.take()
            && let Some(path) = path
        {
            self.inspector_keeps(&file, &path);
            self.inspector.kept.insert(file.url, path);
        }
        let Some((file, over)) = self.inspector.save.take() else {
            return;
        };
        let folder = self.settings().download_folder.clone();
        let folder = if folder.is_empty() { std::env::var("USERPROFILE").unwrap_or_default() } else { folder };
        let suggested = std::path::Path::new(&folder).join(&file.name).to_string_lossy().into_owned();
        let saved = self.inspector.saved.clone();
        dialogs::ask(over.unwrap_or(window.hwnd()), window.wake_handle(), move |owner| {
            let path = dialogs::save_file(owner, &suggested);
            saved.set((file, path));
        });
    }

    fn inspector_keeps(&mut self, file: &File, path: &str) {
        if std::fs::write(path, &file.bytes).is_err() {
            self.say(self.strings().inspector_not_saved);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_ui::GlassMenuEntry;

    #[test]
    fn its_menu_is_the_same_in_glass() {
        let item = |id, label: &str, checked| Row::Item { id, label: label.into(), enabled: true, checked };
        let rows = [item(1, "Edit", false), Row::Line, Row::Menu { label: "Add".into(), enabled: true, rows: vec![item(2, "Child", true), item(3, "Next", false)] }];
        let mut b = Builder::default();
        fill(&mut b, &rows);
        let menu = b.pending((0.0, 0.0), AnchorPlacement::Cursor);
        assert_eq!(menu.actions.iter().map(|(_, action)| action.clone()).collect::<Vec<_>>(), [Action::InspectorItem(1), Action::InspectorItem(2), Action::InspectorItem(3)]);
        assert!(matches!(menu.entries[..], [GlassMenuEntry::Item { .. }, GlassMenuEntry::Separator, GlassMenuEntry::Submenu { .. }]));
    }
}
