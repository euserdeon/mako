//! Sonari's mouse, keyboard and window events: the chrome's controls, tabs that drag, the
//! native pages, the menus shown once the window is free, and the page's own mouse.

use std::rc::Rc;
use std::time::Instant;

use mako_chrome::{ChromeAction, ChromeHitTarget};
use mako_ui::widgets::text_field::{FieldEvent, TextField};
use shell_core::DockTheme;
use shell_core::sonari::settings::site_key;
use shell_core::sonari::is_own_page;
use shell_ui::AnchorPlacement;

use super::layout::Hit;
use super::menus::{self, Action, RowKind};
use super::pages::{PageHit, Section, SideRow, SidebarList, overview_close, overview_thumb};
use super::prefs::{self, Control, Key, PrefHit};
use super::scene::field_style;
use super::dialog::Answer;
use super::{ADDRESS_MOST, Damage, SonariApp, Surface, TabDrag, command_for};
use crate::app_kit::clipboard::SystemClipboard;
use crate::app_kit::input::{to_ui_key, to_ui_modifiers};
use crate::app_window::{
    AppWindowEvent, AppWindowHandler, MakoAppWindow, ModalTask, WinCursor, WinModifiers,
    standard_chrome_hit_test, vk,
};
use crate::glass_menu::{GlassBackdropContext, show_glass_menu};

/// Pixels a wheel notch scrolls Sonari's own pages.
const WHEEL_STEP: f32 = 64.0;

/// The toolbar's buttons, which have springs (tabs and the field do not).
fn is_button(hit: Hit) -> bool {
    matches!(
        hit,
        Hit::Sidebar
            | Hit::Reload
            | Hit::Back
            | Hit::Forward
            | Hit::Share
            | Hit::Downloads
            | Hit::Extensions
            | Hit::NewTab
            | Hit::Overview
    )
}

fn open_external_url(url: &str) {
    super::open_external(url);
}

fn ctrl_held() -> bool {
    crate::app_window::current_modifiers().ctrl
}

impl SonariApp {
    /// What of Sonari's own surfaces is under the pointer.
    fn page_hit_at(&mut self, x: f32, y: f32) -> (Option<PageHit>, Option<PrefHit>) {
        // What was laid out for the last full repaint: the mouse costs nothing more.
        if !self.surfaces.ready {
            self.surfaces = self.build_surfaces();
        }
        if let Some((geom, lines)) = self.surfaces.sidebar.as_ref().filter(|_| self.surface() != Surface::Overview)
            && self.layout.sidebar.is_some_and(|r| r.contains(x, y))
        {
            return (geom.hit(x, y, lines), None);
        }
        if !self.layout.page.contains(x, y) {
            return (None, None);
        }
        match self.surface() {
            Surface::Start => {
                let hit = self.surfaces.start.as_ref().and_then(|(_, geom)| {
                    if geom.search.contains(x, y) {
                        return Some(PageHit::StartSearch);
                    }
                    if geom.customize.contains(x, y) {
                        return Some(PageHit::StartCustomize);
                    }
                    if geom.settings.contains(x, y) {
                        return Some(PageHit::StartSettings);
                    }
                    if geom.add_shortcut.is_some_and(|r| r.contains(x, y)) {
                        return Some(PageHit::StartAddShortcut);
                    }
                    geom.items.iter().find(|(_, r)| r.contains(x, y)).map(|(h, _)| *h)
                });
                (hit, None)
            }
            Surface::Overview => {
                let Some(geom) = self.surfaces.overview.clone() else {
                    return (None, None);
                };
                let s = self.scale;
                for (n, tile) in geom.tiles.iter().enumerate() {
                    if overview_close(*tile, s).contains(x, y) {
                        return (Some(PageHit::OverviewClose(n)), None);
                    }
                    if tile.contains(x, y) {
                        return (Some(PageHit::OverviewTab(n)), None);
                    }
                }
                let new = overview_thumb(geom.new_tab, s).contains(x, y);
                (new.then_some(PageHit::OverviewNew), None)
            }
            Surface::Settings => (None, self.surfaces.prefs.as_ref().and_then(|(_, g)| g.hit(x, y))),
            Surface::Downloads => {
                let hit = self.surfaces.downloads.as_ref().and_then(|g| g.hit(x, y));
                (hit.map(PageHit::Download), None)
            }
            Surface::History => {
                let selecting = !self.history_selected.is_empty();
                let hit = self.surfaces.history.as_ref().and_then(|g| g.hit(x, y, &self.history_listing, selecting));
                (hit.map(PageHit::History), None)
            }
            Surface::Web => (None, None),
            Surface::Error => {
                let over = self.surfaces.error.as_ref().is_some_and(|g| g.retry.contains(x, y));
                (over.then_some(PageHit::Retry), None)
            }
        }
    }

    fn hover(&mut self, x: f32, y: f32) {
        self.find_hover(x, y);
        self.site_hover(x, y);
        self.corner_hover(x, y);
        let over_chip = !self.field_focused && self.scene.site_chip.is_some_and(|r| r.contains(x, y));
        if over_chip != self.scene.site_chip_hover {
            self.scene.site_chip_hover = over_chip;
            self.mark_chrome();
        }
        self.control_move(x, y);
        if self.controls.listing() {
            return;
        }
        self.over_list = self.popover_panel.is_some_and(|p| p.contains(x, y));
        if self.front_sheet().is_some() {
            self.sheet_hover(x, y);
            if self.layout.page.contains(x, y) {
                return;
            }
        }
        if let Some(geom) = self.downloads_geom()
            && geom.panel.contains(x, y)
        {
            let hit = geom.hit(x, y, self.scale);
            if hit != self.download_hover {
                self.download_hover = hit;
                self.list_dirty = true;
            }
            return;
        }
        if let Some(list) = &self.list
            && list.panel.contains(x, y)
        {
            let row = list.row_at(x, y);
            if row.is_some() && row != self.selected {
                self.selected = row;
                self.list_dirty = true;
            }
            return;
        }
        let audio: Vec<bool> = self
            .tabs
            .all()
            .iter()
            .map(|t| t.playing_audio || t.muted)
            .collect();
        let hit = self.layout.hit_test(x, y, &audio);
        if hit != self.hovered {
            self.hovered = hit;
            // Buttons and tabs light up on springs.
            let lit = hit.filter(|h| is_button(*h)).or(match hit {
                Some(Hit::Tab(n) | Hit::TabClose(n) | Hit::TabAudio(n)) => Some(Hit::Tab(n)),
                _ => None,
            });
            self.buttons.set_hovered(lit);
            self.mark_chrome();
        }
        let (page, pref) = self.page_hit_at(x, y);
        if page != self.page_hover || pref != self.pref_hover {
            self.page_hover = page;
            self.pref_hover = pref;
            self.damage.mark(Damage::Redraw);
        }
    }

    fn lights_leave(&mut self) {
        if self.chrome_state.on_pointer_leave() {
            self.chrome_anim.sync_targets(&self.chrome_state);
            self.mark_chrome();
        }
    }

    fn menu_below(&mut self, rect: shell_ui::RectF, builder: menus::Builder) {
        self.pending_menu = Some(builder.pending((rect.x, rect.bottom() + 4.0 * self.scale), AnchorPlacement::BelowLeft));
    }

    fn press(&mut self, window: &mut MakoAppWindow, x: f32, y: f32, mods: WinModifiers, double: bool) {
        if self.front_sheet().is_some() && self.layout.page.contains(x, y) {
            self.sheet_press(x, y);
            return;
        }
        if self.store_page().is_some() && self.layout.has_chrome() && self.layout.add_button().contains(x, y) {
            self.add_from_store();
            self.mark_chrome();
            return;
        }
        if self.site_press(window, x, y) || self.corner_press(window, x, y) {
            return;
        }
        if !self.field_focused && self.scene.site_chip.is_some_and(|r| r.contains(x, y)) {
            self.toggle_site_panel();
            return;
        }
        if self.find_press(window, x, y) {
            return;
        }
        if self.control_press(x, y) {
            self.blur_address();
            window.take_keyboard_focus();
            return;
        }
        if let Some(geom) = self.downloads_geom() {
            if geom.panel.contains(x, y) {
                if let Some(hit) = geom.hit(x, y, self.scale) {
                    self.download_action(hit);
                }
                return;
            }
            if !self.layout.downloads.is_some_and(|r| r.contains(x, y)) {
                self.downloads_open = false;
                self.list_dirty = true;
            }
        }
        if let Some(list) = &self.list {
            if list.panel.contains(x, y) {
                if let Some(n) = list.row_at(x, y) {
                    self.open_line(window, n, mods.ctrl);
                }
                return;
            }
            // A click anywhere else closes the list, as in Safari.
            if !self.layout.address.contains(x, y) {
                self.blur_address();
            }
        }
        if self.layout.has_chrome() && self.layout.lights.hit_button(x, y).is_some() {
            if self.chrome_state.on_pointer_down(&self.layout.lights, x, y) {
                self.chrome_anim.sync_targets(&self.chrome_state);
            }
            window.capture_pointer();
            self.mark_chrome();
            return;
        }
        let audio: Vec<bool> = self.tabs.all().iter().map(|t| t.playing_audio || t.muted).collect();
        if let Some(hit) = self.layout.hit_test(x, y, &audio) {
            self.press_chrome(window, hit, x, y, mods, double);
            return;
        }
        // Sonari's own pages take the keyboard back from the address field.
        if self.pref_field.is_some() && self.pref_hover != Some(PrefHit::Control(Key::Homepage)) {
            self.commit_homepage(window);
        }
        let (page, pref) = self.page_hit_at(x, y);
        self.prefs_search_focused = pref == Some(PrefHit::Search);
        self.downloads_search_focused = page == Some(PageHit::Download(super::downloads_page::PageItem::Search));
        self.history_search_focused = page == Some(PageHit::History(super::history_page::HistoryItem::Search));
        self.page_mods = mods;
        if page.is_some() || pref.is_some() {
            self.blur_address();
            window.take_keyboard_focus();
            self.page_pressed = page;
            if let Some(PrefHit::Control(Key::Homepage)) = pref {
                let mut field = TextField::new(&self.prefs.settings.homepage, 2048);
                field.select_all();
                self.pref_field = Some(field);
            }
            self.damage.mark(Damage::Full);
            return;
        }
        if double
            && self.layout.tab_strip.is_some_and(|strip| strip.contains(x, y))
        {
            // A double click on the empty tab bar opens a tab, as in Safari.
            self.new_tab(window);
        }
    }

    fn press_chrome(&mut self, window: &mut MakoAppWindow, hit: Hit, x: f32, _y: f32, mods: WinModifiers, double: bool) {
        match hit {
            Hit::Address => {
                if !self.field_focused {
                    self.focus_address(window);
                } else if double {
                    self.field.select_all();
                    self.completion = None;
                } else {
                    let palette = self.palette();
                    let style = field_style(&palette, self.scale);
                    let at = self.field.index_at(&mut self.scene.text, self.layout.address_text, x, &style);
                    self.field.move_to(at, mods.shift);
                    self.completion = None;
                }
                self.mark_chrome();
            }
            Hit::Tab(index) if mods.alt => {
                // Alt-click a tab: close all the others, as in Safari.
                if let Some(id) = self.tabs.all().get(index).map(|t| t.id) {
                    self.act(window, Action::CloseOthers(id));
                }
            }
            Hit::Tab(index) => {
                self.pressed = Some(hit);
                self.buttons.set_pressed(Some(hit));
                self.drag = Some(TabDrag {
                    index,
                    start_x: x,
                    dx: 0.0,
                    moved: false,
                });
                window.capture_pointer();
                self.mark_chrome();
            }
            hit => {
                self.pressed = Some(hit);
                if is_button(hit) {
                    self.buttons.set_pressed(Some(hit));
                    if hit.opens_menu() {
                        // The press shows before the menu takes the window.
                        self.buttons.kick(hit);
                    }
                }
                if hit.opens_menu() {
                    // Menus open on the press, as on the Mac.
                    self.pressed = None;
                    self.open_button_menu(hit);
                } else {
                    window.capture_pointer();
                }
                self.mark_chrome();
            }
        }
    }

    fn open_button_menu(&mut self, hit: Hit) {
        let t = self.strings();
        let tab = self.tabs.active();
        let url = tab.map(|t| t.url.clone()).unwrap_or_default();
        match hit {
            Hit::PageMenu => {
                let real = !url.is_empty() && !is_own_page(&url);
                let set = self.settings();
                let builder = menus::page_menu(
                    t,
                    set.zoom_for(&url),
                    site_key(&url).as_deref().filter(|_| real),
                    real,
                    set.show_develop,
                    set.sidebar,
                    set.favorites_bar,
                    set.status_bar,
                    self.library.is_favorite(&url),
                );
                self.menu_below(self.layout.page_menu, builder);
            }
            Hit::Share => {
                if is_own_page(&url) || url.is_empty() {
                    return;
                }
                let builder = menus::share_menu(t, self.library.is_favorite(&url), self.library.in_reading_list(&url));
                self.menu_below(self.layout.share, builder);
            }
            _ => {}
        }
    }

    fn drag_to(&mut self, x: f32) {
        let Some(mut drag) = self.drag else {
            return;
        };
        drag.dx = x - drag.start_x;
        if !drag.moved && drag.dx.abs() > 5.0 * self.scale {
            drag.moved = true;
        }
        if drag.moved
            && let Some(slot) = self.layout.tab_slot(x)
            && slot != drag.index
        {
            let before = self.layout.tabs.get(drag.index).map_or(0.0, |r| r.x);
            if self.tabs.move_tab(drag.index, slot) {
                self.relayout();
                let after = self.layout.tabs.get(slot).map_or(before, |r| r.x);
                drag.start_x += after - before;
                drag.dx = x - drag.start_x;
                drag.index = slot;
            }
        }
        self.drag = Some(drag);
        self.mark_chrome();
    }

    fn release(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) {
        if self.sheet_release(window, x, y) || self.control_release(window, x, y) {
            return;
        }
        if self.chrome_state.is_capturing() {
            let update = self.chrome_state.on_pointer_up(&self.layout.lights, x, y);
            if update.dirty {
                self.chrome_anim.sync_targets(&self.chrome_state);
            }
            window.release_pointer();
            match update.action {
                Some(ChromeAction::Close) => {
                    self.closing = true;
                    self.persist(window);
                    self.web.close_all();
                    window.request_close();
                }
                Some(ChromeAction::Minimize) => window.minimize(),
                Some(ChromeAction::ToggleMaximize) => window.toggle_maximize(),
                None => {}
            }
            self.mark_chrome();
            return;
        }
        window.release_pointer();
        if let Some(drag) = self.drag.take() {
            self.pressed = None;
            if drag.moved {
                self.persist(window);
            } else {
                self.select_tab(window, drag.index);
            }
            self.mark_chrome();
            return;
        }
        let pressed = self.pressed.take();
        self.buttons.set_pressed(None);
        if pressed.is_some() {
            self.mark_chrome();
        }
        let audio: Vec<bool> = self.tabs.all().iter().map(|t| t.playing_audio || t.muted).collect();
        if let Some(hit) = pressed
            && self.layout.hit_test(x, y, &audio) == Some(hit)
        {
            self.activate(window, hit);
            return;
        }
        let page_pressed = self.page_pressed.take();
        let (page, pref) = self.page_hit_at(x, y);
        if let Some(hit) = page_pressed.filter(|&p| Some(p) == page) {
            self.activate_page(window, hit);
        } else if let Some(hit) = pref {
            self.activate_pref(window, hit);
        }
        self.damage.mark(Damage::Full);
    }

    fn activate(&mut self, window: &mut MakoAppWindow, hit: Hit) {
        let active = self.tabs.active_id();
        match hit {
            Hit::Sidebar => self.toggle_sidebar(None),
            Hit::Back => self.run(window, super::Command::Back),
            Hit::Forward => self.run(window, super::Command::Forward),
            Hit::Reload => {
                if let Some(id) = active {
                    if self.tabs.get(id).is_some_and(|tab| tab.loading) {
                        self.web.stop(id);
                    } else {
                        self.web.reload(id);
                    }
                }
            }
            Hit::NewTab => self.new_tab(window),
            Hit::Downloads => self.toggle_downloads(),
            Hit::Extensions => self.toggle_corner(),
            Hit::Overview => self.toggle_overview(window),
            Hit::Tab(index) => self.select_tab(window, index),
            Hit::TabClose(index) => {
                if let Some(id) = self.tabs.all().get(index).map(|tab| tab.id) {
                    self.close_tab(window, id);
                }
            }
            Hit::TabAudio(index) => {
                if let Some((id, muted)) = self.tabs.all().get(index).map(|t| (t.id, t.muted)) {
                    self.act(window, Action::Mute(id, !muted));
                }
            }
            Hit::Favorite(index) => {
                if let Some(url) = self.library.favorites.get(index).map(|b| b.url.clone()) {
                    self.open_entry(window, &url, ctrl_held());
                }
            }
            Hit::PageMenu | Hit::Share | Hit::Address => {}
        }
    }

    fn activate_page(&mut self, window: &mut MakoAppWindow, hit: PageHit) {
        match hit {
            PageHit::Start(section, n) => {
                let data = self.start_data();
                if let Some(url) = data.entry(section, n).map(|e| e.url.clone()) {
                    if section == Section::Closed {
                        self.tabs.forget_closed(&url);
                    }
                    self.open_entry(window, &url, ctrl_held());
                }
            }
            PageHit::OverviewTab(n) => {
                self.overview = false;
                if !self.tabs.select(n) {
                    self.sync_front();
                }
                self.relayout();
                self.show_active(window);
                self.after_switch(window);
            }
            PageHit::OverviewClose(n) => {
                if let Some(id) = self.tabs.all().get(n).map(|t| t.id) {
                    self.close_tab(window, id);
                    // Closing from the overview keeps the overview.
                    if !self.closing {
                        self.overview = true;
                        self.sync_front();
                    }
                }
            }
            PageHit::OverviewNew => self.new_tab(window),
            PageHit::StartSearch => self.focus_address(window),
            PageHit::StartCustomize => self.open_start_menu(),
            PageHit::StartSettings => self.open_settings(window, super::prefs::Pane::Appearance),
            PageHit::StartAddShortcut => self.ask_shortcut(window),
            PageHit::Retry => {
                if let Some(id) = self.tabs.active_id() {
                    self.errors.remove(&id);
                    self.web.reload(id);
                    self.sync_front();
                    self.damage.mark(Damage::Full);
                }
            }
            PageHit::Download(item) => self.download_page_action(window, item),
            PageHit::History(item) => self.history_page_action(window, item),
            PageHit::Side(n) => {
                let Some(line) = self.sidebar_lines().get(n).cloned() else {
                    return;
                };
                match line.row {
                    SideRow::StartPage => {
                        if let Some(id) = self.tabs.active_id() {
                            self.navigate(window, id, shell_core::sonari::START_URL);
                        }
                    }
                    SideRow::Tab(index) => self.select_tab(window, index),
                    SideRow::Saved(list) => {
                        self.sidebar_list = if self.sidebar_list == Some(list) { None } else { Some(list) };
                    }
                    SideRow::Item(list, index) => {
                        if let Some(url) = self.side_url(list, index) {
                            self.open_entry(window, &url, ctrl_held());
                        }
                    }
                    SideRow::AllHistory => self.run(window, super::Command::OpenHistory),
                    SideRow::ClearHistory => self.act(window, Action::ClearHistory),
                    SideRow::Header => {}
                }
            }
        }
    }

    fn activate_pref(&mut self, window: &mut MakoAppWindow, hit: PrefHit) {
        match hit {
            PrefHit::Pane(pane) => {
                self.prefs_search = TextField::new("", 200);
                self.set_pane(pane);
            }
            PrefHit::Search => {}
            PrefHit::Control(key) => {
                let groups = self.prefs_groups();
                let Some(row) = groups.iter().flat_map(|g| &g.rows).find(|r| r.key == key).cloned() else {
                    return;
                };
                match row.control {
                    Control::Toggle(on) => match key {
                        Key::ExtEnabled(n) => self.set_extension_enabled(n, !on),
                        _ => {
                            prefs::set_toggle(&mut self.prefs.settings, key, !on);
                            self.settings_changed(window);
                        }
                    },
                    // Lists and sliders answer on the press.
                    Control::Choice(..) | Control::Slider { .. } => {}
                    Control::Text | Control::Info(_) => {}
                    Control::Button(_) => match key {
                        Key::DefaultBrowser => open_external_url("ms-settings:defaultapps"),
                        Key::Proxy => open_external_url("ms-settings:network-proxy"),
                        Key::Certificates => {
                            let _ = std::process::Command::new("rundll32.exe")
                                .args(["cryptui.dll,CryptUIStartCertMgr"])
                                .spawn();
                        }
                        Key::ClearData => self.act(window, Action::ClearHistory),
                        Key::ChangeFolder => self.pending_folder = true,
                        Key::ExtStore => {
                            self.open_tab(window, "https://chromewebstore.google.com/", true);
                        }
                        Key::ExtPackage => self.pending_pick = Some(super::extensions_ui::Pick::Package),
                        Key::StartPicture => self.pending_pick = Some(super::extensions_ui::Pick::StartPicture),
                        Key::EngineAdd => self.ask_engine(window),
                        Key::EngineRemove(n) => {
                            self.prefs.settings.remove_custom_engine(n);
                            self.settings_changed(window);
                        }
                        Key::ExtFolder => self.pending_pick = Some(super::extensions_ui::Pick::Folder),
                        Key::ExtFrom(n) => self.add_from_elsewhere(n),
                        Key::ExtOpen(n) => self.open_extension_page(window, n),
                        Key::ExtRemove(n) => self.remove_extension(n),
                        Key::Import(n) => self.import_browser(n),
                        Key::ImportFile => self.pending_import_file = true,
                        Key::Reset => {
                            self.prefs.settings = shell_core::sonari::settings::SonariSettings::default();
                            self.settings_changed(window);
                        }
                        Key::SetHomepage => {
                            let current = self
                                .tabs
                                .all()
                                .iter()
                                .rev()
                                .find(|t| !is_own_page(&t.url) && t.url.starts_with("http"))
                                .map(|t| t.url.clone());
                            if let Some(url) = current {
                                self.prefs.settings.homepage = url;
                                self.settings_changed(window);
                            }
                        }
                        Key::ForgetSite(n) => {
                            if let Some(site) = self.prefs.settings.sites.keys().nth(n).cloned() {
                                self.prefs.settings.sites.remove(&site);
                                self.settings_changed(window);
                            }
                        }
                        _ => {}
                    },
                }
            }
        }
    }

    fn commit_homepage(&mut self, window: &mut MakoAppWindow) {
        if let Some(field) = self.pref_field.take() {
            self.prefs.settings.homepage = field.text().trim().to_string();
            self.settings_changed(window);
        }
    }

    fn context_menu(&mut self, x: f32, y: f32) {
        let t = self.strings();
        let audio: Vec<bool> = self.tabs.all().iter().map(|t| t.playing_audio || t.muted).collect();
        let builder = match self.layout.hit_test(x, y, &audio) {
            Some(Hit::Tab(n) | Hit::TabClose(n) | Hit::TabAudio(n)) => {
                let Some(tab) = self.tabs.all().get(n).cloned() else {
                    return;
                };
                let others = !self.tabs.others(tab.id).is_empty();
                let right = !self.tabs.after(tab.id).is_empty();
                Some(menus::tab_menu(t, &tab, others, right))
            }
            Some(Hit::Address) if self.layout.mode == shell_core::sonari::settings::TabLayout::Compact => {
                self.tabs.active().cloned().map(|tab| {
                    let others = !self.tabs.others(tab.id).is_empty();
                    let right = !self.tabs.after(tab.id).is_empty();
                    menus::tab_menu(t, &tab, others, right)
                })
            }
            Some(Hit::NewTab) => Some(menus::new_menu(t, self.tabs.closed().next().is_some())),
            Some(Hit::Favorite(n)) => self
                .library
                .favorites
                .get(n)
                .map(|b| menus::row_menu(t, &b.url, RowKind::Favorite(n))),
            _ => match self.page_hit_at(x, y).0 {
                Some(PageHit::Start(section, n)) => {
                    let data = self.start_data();
                    data.entry(section, n).map(|e| {
                        let kind = match section {
                            Section::Favorites => RowKind::Favorite(n),
                            Section::Reading => self
                                .library
                                .reading_list
                                .iter()
                                .position(|r| r.url == e.url)
                                .map_or(RowKind::Other, RowKind::Reading),
                            _ => RowKind::Other,
                        };
                        menus::row_menu(t, &e.url, kind)
                    })
                }
                Some(PageHit::Side(n)) => match self.sidebar_lines().get(n).map(|l| l.row) {
                    Some(SideRow::Tab(index)) => self.tabs.all().get(index).cloned().map(|tab| {
                        let others = !self.tabs.others(tab.id).is_empty();
                        let right = !self.tabs.after(tab.id).is_empty();
                        menus::tab_menu(t, &tab, others, right)
                    }),
                    Some(SideRow::Item(list, index)) => self.side_url(list, index).map(|url| {
                        let kind = match list {
                            SidebarList::Bookmarks => RowKind::Favorite(index),
                            SidebarList::ReadingList => RowKind::Reading(index),
                            SidebarList::History => RowKind::History,
                        };
                        menus::row_menu(t, &url, kind)
                    }),
                    _ => None,
                },
                Some(PageHit::OverviewTab(n)) => self.tabs.all().get(n).cloned().map(|tab| {
                    let others = !self.tabs.others(tab.id).is_empty();
                    let right = !self.tabs.after(tab.id).is_empty();
                    menus::tab_menu(t, &tab, others, right)
                }),
                _ => None,
            },
        };
        if let Some(builder) = builder {
            self.pending_menu = Some(builder.pending((x, y), AnchorPlacement::Cursor));
        }
    }

    /// The search field of Sonari's own page that has the keyboard.
    fn page_search(&mut self) -> Option<&mut TextField> {
        if self.prefs_search_focused {
            Some(&mut self.prefs_search)
        } else if self.downloads_search_focused {
            Some(&mut self.downloads_search)
        } else if self.history_search_focused {
            Some(&mut self.history_search)
        } else {
            None
        }
    }

    /// A page's search changed: its list starts from the top again.
    fn searched(&mut self) {
        self.prefs_scroll = 0.0;
        self.downloads_scroll = 0.0;
        self.history_scroll = 0.0;
        self.damage.mark(Damage::Full);
    }

    fn scroll(&mut self, x: f32, y: f32, delta: f32) {
        let by = -delta * WHEEL_STEP * self.scale;
        if self.control_wheel(by) {
            return;
        }
        let clamp = |now: f32, height: f32, room: f32| (now + by).clamp(0.0, (height - room).max(0.0));
        if let Some(area) = self.layout.sidebar.filter(|r| r.contains(x, y))
            && self.surface() != Surface::Overview
        {
            if let Some((geom, _)) = self.sidebar_geom() {
                self.sidebar_scroll = clamp(self.sidebar_scroll, geom.height, geom.list.height.min(area.height));
                self.damage.mark(Damage::Full);
            }
            return;
        }
        let room = self.layout.page.height;
        match self.surface() {
            Surface::Start => {
                let data = self.start_data();
                let height = self.start_geom(&data).height;
                self.start_scroll = clamp(self.start_scroll, height, room);
            }
            Surface::Overview => {
                let height = self.overview_geom().height;
                self.overview_scroll = clamp(self.overview_scroll, height, room);
            }
            Surface::Settings => {
                let groups = self.prefs_groups();
                let height = self.prefs_geom(&groups).height;
                self.prefs_scroll = clamp(self.prefs_scroll, height, room);
            }
            Surface::Downloads => {
                let height = self.surfaces.downloads.as_ref().map_or(0.0, |g| g.height);
                self.downloads_scroll = clamp(self.downloads_scroll, height, room);
            }
            Surface::History => {
                let height = self.surfaces.history.as_ref().map_or(0.0, |g| g.height);
                self.history_scroll = clamp(self.history_scroll, height, room);
            }
            Surface::Web | Surface::Error => return,
        }
        self.damage.mark(Damage::Full);
    }

    /// A key while a page's question is on screen. False for a command that works over it
    /// (a new tab, closing the tab).
    fn sheet_key(&mut self, window: &mut MakoAppWindow, n: usize, key: u16, mods: WinModifiers) -> bool {
        match key {
            vk::TAB if !mods.ctrl => self.sheets[n].cycle(mods.shift),
            vk::ENTER => {
                if let Some(answer) = self.sheets[n].enter()
                    && self.sheets[n].armed(Instant::now())
                {
                    self.answer_sheet(window, n, answer, true);
                }
            }
            vk::ESCAPE => {
                // Not a choice about the site: it may ask again.
                let answer = self.sheets[n].escape();
                self.answer_sheet(window, n, answer, false);
            }
            _ => {
                if command_for(key, mods).is_some() {
                    return false;
                }
                let mut clipboard = SystemClipboard;
                if let Some(field) = self.sheets[n].field_mut()
                    && field.key(to_ui_key(key), to_ui_modifiers(mods), &mut clipboard) == FieldEvent::Ignored
                {
                    return true;
                }
            }
        }
        self.list_dirty = true;
        self.mark_chrome();
        true
    }

    fn key(&mut self, window: &mut MakoAppWindow, key: u16, mods: WinModifiers) {
        if !self.field_focused
            && let Some(n) = self.front_sheet()
            && self.sheet_key(window, n, key, mods)
        {
            return;
        }
        if self.control_key(window, key) {
            return;
        }
        if key == vk::ESCAPE && (self.site_panel.is_some() || self.corner.is_some()) {
            self.close_site_panel();
            self.close_corner();
            return;
        }
        if !self.field_focused && self.find_key(window, key, mods) {
            return;
        }
        // The settings', the downloads' and the history's search fields.
        if self.page_search().is_some() {
            if key == vk::ESCAPE || key == vk::ENTER {
                if key == vk::ESCAPE
                    && let Some(field) = self.page_search()
                {
                    *field = TextField::new("", 200);
                }
                self.prefs_search_focused = false;
                self.downloads_search_focused = false;
                self.history_search_focused = false;
                self.damage.mark(Damage::Full);
                return;
            }
            let mut clipboard = SystemClipboard;
            let field = self.page_search().expect("focused");
            match field.key(to_ui_key(key), to_ui_modifiers(mods), &mut clipboard) {
                FieldEvent::Ignored => {}
                _ => {
                    self.searched();
                    return;
                }
            }
        }
        if let Some(field) = self.pref_field.as_mut() {
            match key {
                vk::ENTER | vk::TAB => return self.commit_homepage(window),
                vk::ESCAPE => {
                    self.pref_field = None;
                    self.damage.mark(Damage::Full);
                    return;
                }
                _ => {}
            }
            let mut clipboard = SystemClipboard;
            if field.key(to_ui_key(key), to_ui_modifiers(mods), &mut clipboard) != FieldEvent::Ignored {
                self.damage.mark(Damage::Full);
                return;
            }
        }
        if self.field_focused {
            match key {
                vk::ENTER => {
                    if let Some(n) = self.selected {
                        return self.open_line(window, n, mods.ctrl || mods.alt);
                    }
                    return self.commit_address(window, mods.ctrl || mods.alt);
                }
                vk::DOWN | vk::UP if !self.lines.is_empty() => {
                    let count = self.lines.len();
                    self.selected = Some(match (self.selected, key == vk::DOWN) {
                        (None, true) => 0,
                        (None, false) => count - 1,
                        (Some(n), true) => (n + 1) % count,
                        (Some(n), false) => (n + count - 1) % count,
                    });
                    self.list_dirty = true;
                    return;
                }
                vk::ESCAPE => {
                    if self.completion.take().is_some() {
                        self.mark_chrome();
                    } else if !self.lines.is_empty() {
                        self.close_suggestions();
                    } else {
                        // The address goes back to the page's, and the page gets the keyboard.
                        self.focus_page(window);
                    }
                    return;
                }
                vk::TAB if !mods.ctrl => {
                    self.focus_page(window);
                    return;
                }
                vk::RIGHT | vk::END if self.completion.is_some() => {
                    // Takes the completed address into what was typed.
                    let rest = self.completion.take().unwrap_or_default();
                    let mut text = self.field.text().to_string();
                    text.push_str(&rest);
                    self.field = TextField::new(&text, ADDRESS_MOST);
                    self.field.move_to(usize::MAX, false);
                    self.mark_chrome();
                    return;
                }
                vk::BACKSPACE if self.completion.is_some() => {
                    self.completion = None;
                    self.mark_chrome();
                    return;
                }
                _ => {}
            }
            if command_for(key, mods).is_none() {
                let mut clipboard = SystemClipboard;
                match self.field.key(to_ui_key(key), to_ui_modifiers(mods), &mut clipboard) {
                    FieldEvent::Edited => {
                        self.typed();
                        return self.mark_chrome();
                    }
                    FieldEvent::Moved => {
                        self.completion = None;
                        return self.mark_chrome();
                    }
                    FieldEvent::Kept => return,
                    FieldEvent::Ignored => {}
                }
            }
        }
        if let Some(command) = command_for(key, mods) {
            self.run(window, command);
            return;
        }
        match key {
            vk::ESCAPE if self.downloads_open => self.toggle_downloads(),
            vk::ESCAPE if self.overview => self.toggle_overview(window),
            vk::ENTER if self.overview => {
                let index = self.tabs.active_index();
                self.activate_page(window, PageHit::OverviewTab(index));
            }
            vk::ESCAPE => {
                if let Some(id) = self.tabs.active_id()
                    && self.tabs.get(id).is_some_and(|tab| tab.loading)
                {
                    self.web.stop(id);
                }
            }
            _ => {}
        }
    }
}

impl AppWindowHandler for SonariApp {
    fn chrome_hit_test(&self, x: f32, y: f32) -> ChromeHitTarget {
        standard_chrome_hit_test(
            self.width as f32,
            self.height as f32,
            self.scale,
            true,
            self.maximized,
            x,
            y,
            self.layout
                .has_chrome()
                .then(|| self.layout.lights.hit_button(x, y))
                .flatten(),
            self.drag.is_none() && self.layout.is_drag_area(x, y),
        )
    }

    fn cursor_shape(&self) -> WinCursor {
        if self.list.is_some() && self.over_list {
            return WinCursor::Arrow;
        }
        if self.surface() == Surface::Web
            && let Some(cursor) = self.web.cursor()
        {
            return WinCursor::System(cursor);
        }
        let over_field = self.hovered == Some(Hit::Address) && self.field_focused;
        let over_pref = self.pref_hover == Some(PrefHit::Control(Key::Homepage));
        if over_field || over_pref {
            WinCursor::Text
        } else {
            WinCursor::Arrow
        }
    }

    fn raw_message(&mut self, window: &mut MakoAppWindow, msg: u32, wparam: usize, lparam: isize) -> Option<isize> {
        // The chrome keeps the mouse it is holding; Sonari's own pages are not the engine's.
        if self.chrome_state.is_capturing()
            || self.pressed.is_some()
            || self.drag.is_some()
            || self.surface() != Surface::Web
        {
            return None;
        }
        // Find on Page's bar is Sonari's, as far as it reaches.
        if let Some(geom) = &self.find_geom
            && (0x0200..=0x020D).contains(&msg)
            && msg != 0x020A
        {
            let x = f32::from((lparam & 0xFFFF) as u16 as i16);
            let y = f32::from(((lparam >> 16) & 0xFFFF) as u16 as i16);
            if geom.contains(x, y) {
                return None;
            }
        }
        // A sheet covers the page: the wheel does not reach under it.
        if matches!(msg, 0x020A | 0x020E) && self.front_sheet().is_some() {
            return Some(0);
        }
        // The popovers lie over the page: their mouse is Sonari's, and a click on the page
        // closes them.
        if let Some(panel) = self.popover_panel
            && (0x0200..=0x020D).contains(&msg)
            && msg != 0x020A
        {
            let x = f32::from((lparam & 0xFFFF) as u16 as i16);
            let y = f32::from(((lparam >> 16) & 0xFFFF) as u16 as i16);
            if panel.contains(x, y) {
                return None;
            }
            if matches!(msg, 0x0201 | 0x0204 | 0x0207) && (self.downloads_open || self.site_panel.is_some() || self.corner.is_some()) {
                self.downloads_open = false;
                self.close_site_panel();
                self.close_corner();
                self.list_dirty = true;
                self.paint(window);
            }
        }
        if (0x0200..=0x020D).contains(&msg) && msg != 0x020A {
            self.page_pointer = (
                f32::from((lparam & 0xFFFF) as u16 as i16),
                f32::from(((lparam >> 16) & 0xFFFF) as u16 as i16),
            );
        }
        let answer = self.web.mouse(msg, wparam, lparam)?;
        if self.hovered.is_some() || self.page_hover.is_some() {
            self.hovered = None;
            self.page_hover = None;
            self.mark_chrome();
        }
        self.lights_leave();
        if self.damage != Damage::Clean {
            self.paint(window);
        }
        Some(answer)
    }

    fn on_event(&mut self, window: &mut MakoAppWindow, event: AppWindowEvent) {
        match event {
            AppWindowEvent::WorkerWake => self.take_notes(window),
            AppWindowEvent::AnimationTick => self.step(Instant::now()),
            AppWindowEvent::PaintRequested => self.damage.mark(Damage::Full),
            AppWindowEvent::Minimized => {
                self.minimized = true;
                self.web.set_bounds(self.layout.page_bounds(), self.scale, false);
                // Release the CPU framebuffer while minimized; reallocated cleanly on restore.
                self.frame = Vec::new();
                self.damage.mark(Damage::Full);
            }
            AppWindowEvent::Resized {
                width,
                height,
                dpi_scale,
                maximized,
            } => {
                self.maximized = maximized;
                self.minimized = window.is_minimized();
                if width > 0 && height > 0 {
                    self.width = width;
                    self.height = height;
                    self.scale = dpi_scale;
                    self.relayout();
                }
            }
            AppWindowEvent::MoveFinished => {
                self.persist(window);
                self.web.window_moved();
            }
            AppWindowEvent::FocusChanged(active) => {
                self.active = active;
                if self.chrome_state.on_focus_changed(active) {
                    self.chrome_anim.sync_targets(&self.chrome_state);
                }
                if active {
                    // Another window may have changed Favorites while this one was behind.
                    self.sync_library();
                }
                if active && !self.field_focused && self.pref_field.is_none() {
                    // The page had the keyboard when the window went to the back.
                    self.focus_page(window);
                }
                if !active {
                    self.pressed = None;
                    self.drag = None;
                    self.lights_leave();
                    self.save_library();
                }
                self.mark_chrome();
            }
            AppWindowEvent::SystemThemeChanged(os_dark) => {
                self.os_dark = os_dark;
                let dark = self.dark();
                if dark != self.host_dark {
                    self.host_dark = dark;
                    window.set_dark_mode(dark);
                    window.set_glass(self.appearance.glass, dark);
                }
                self.sync_backdrop();
                self.damage.mark(Damage::Full);
            }
            AppWindowEvent::MouseMove { x, y, .. } => {
                if self.drag.is_some() {
                    self.drag_to(x);
                } else {
                    if self.chrome_state.on_pointer_move(&self.layout.lights, x, y) {
                        self.chrome_anim.sync_targets(&self.chrome_state);
                        self.mark_chrome();
                    }
                    self.hover(x, y);
                }
            }
            AppWindowEvent::MouseLeave => {
                self.lights_leave();
                self.buttons.set_hovered(None);
                self.buttons.set_pressed(None);
                if self.hovered.take().is_some() {
                    self.mark_chrome();
                }
                if self.page_hover.take().is_some() || self.pref_hover.take().is_some() {
                    self.damage.mark(Damage::Full);
                }
            }
            AppWindowEvent::CaptureLost => {
                if self.pressed.take().is_some() | self.drag.take().is_some() {
                    self.relayout();
                }
                self.lights_leave();
            }
            AppWindowEvent::MouseDown { x, y, button: 0, mods } => self.press(window, x, y, mods, false),
            AppWindowEvent::MouseDown { x, y, button: 1, .. } => self.context_menu(x, y),
            AppWindowEvent::MouseDown { button: 2, x, y, .. } => {
                // The middle button closes the tab under it, or opens a link in a new tab.
                let audio: Vec<bool> = self.tabs.all().iter().map(|t| t.playing_audio).collect();
                match self.layout.hit_test(x, y, &audio) {
                    Some(Hit::Tab(n) | Hit::TabClose(n) | Hit::TabAudio(n)) => {
                        if let Some(id) = self.tabs.all().get(n).map(|tab| tab.id) {
                            self.close_tab(window, id);
                        }
                    }
                    Some(Hit::Favorite(n)) => {
                        if let Some(url) = self.library.favorites.get(n).map(|b| b.url.clone()) {
                            self.open_entry(window, &url, true);
                        }
                    }
                    _ => {}
                }
            }
            AppWindowEvent::MouseDown { button: 3, .. } => self.run(window, super::Command::Back),
            AppWindowEvent::MouseDown { button: 4, .. } => self.run(window, super::Command::Forward),
            AppWindowEvent::MouseDown { .. } => {}
            AppWindowEvent::MouseUp { x, y, button: 0, .. } => self.release(window, x, y),
            AppWindowEvent::MouseUp { .. } => {}
            AppWindowEvent::DoubleClick { x, y, mods } => self.press(window, x, y, mods, true),
            AppWindowEvent::Wheel { x, y, delta_y, .. } => self.scroll(x, y, delta_y),
            AppWindowEvent::KeyDown { vk: key, mods } => self.key(window, key, mods),
            AppWindowEvent::Char(ch) => {
                if !self.field_focused && self.front_sheet().is_none() && self.find_char(ch) {
                    // Typed into the search.
                } else if !self.field_focused
                    && let Some(n) = self.front_sheet()
                {
                    if let Some(field) = self.sheets[n].field_mut()
                        && field.char(ch) == FieldEvent::Edited
                    {
                        self.list_dirty = true;
                        self.mark_chrome();
                    }
                } else if let Some(field) = self.page_search() {
                    if field.char(ch) == FieldEvent::Edited {
                        self.searched();
                    }
                } else if let Some(field) = self.pref_field.as_mut() {
                    if field.char(ch) == FieldEvent::Edited {
                        self.damage.mark(Damage::Full);
                    }
                } else if self.field_focused && self.field.char(ch) == FieldEvent::Edited {
                    self.typed();
                    self.mark_chrome();
                }
            }
            AppWindowEvent::CloseRequested | AppWindowEvent::SmokeTimeout => {
                self.closing = true;
                self.persist(window);
                self.web.close_all();
                window.request_close();
                return;
            }
            AppWindowEvent::WallpaperChanged
            | AppWindowEvent::DisksChanged
            | AppWindowEvent::FilesOver(_)
            | AppWindowEvent::ExternalDrop(_)
            | AppWindowEvent::KeyUp { .. }
            | AppWindowEvent::SystemMotionChanged(_) => {}
        }
        self.paint(window);
    }

    fn take_deferred_modal(&mut self, window: &mut MakoAppWindow) -> Option<ModalTask> {
        if let Some(folder) = self.folder_chosen.take() {
            if let Some(folder) = folder {
                self.prefs.settings.download_folder = folder;
                self.settings_changed(window);
            }
            self.paint(window);
        }
        if let Some(file) = self.import_file_chosen.take() {
            if let Some(file) = file {
                self.import_file(&file);
            }
            self.paint(window);
        }
        if std::mem::take(&mut self.pending_import_file) {
            let owner = window.hwnd();
            let chosen = Rc::clone(&self.import_file_chosen);
            let name = self.strings().import_file;
            return Some(Box::new(move || {
                chosen.set(Some(super::dialogs::open_file(owner, name, "*.html;*.htm")));
                Some(Box::new(|win, handler| {
                    let _ = handler.take_deferred_modal(win);
                }))
            }));
        }
        if let Some((pick, chosen)) = self.picked.take() {
            if let Some(path) = chosen {
                match pick {
                    super::extensions_ui::Pick::Package => self.add_extension(super::extensions::Job::Package(path.into())),
                    super::extensions_ui::Pick::Folder => self.add_extension(super::extensions::Job::Folder(path.into())),
                    super::extensions_ui::Pick::StartPicture => self.start_picture_chosen(window, &path),
                }
            }
            self.paint(window);
        }
        if let Some(pick) = self.pending_pick.take() {
            let owner = window.hwnd();
            let picked = Rc::clone(&self.picked);
            let name = self.strings().ext_package;
            let picture = self.strings().start_bg_picture;
            return Some(Box::new(move || {
                let chosen = match pick {
                    super::extensions_ui::Pick::Package => super::dialogs::open_file(owner, name, "*.crx;*.zip"),
                    super::extensions_ui::Pick::Folder => super::dialogs::pick_folder(owner),
                    super::extensions_ui::Pick::StartPicture => {
                        super::dialogs::open_file(owner, picture, "*.jpg;*.jpeg;*.png;*.bmp;*.gif;*.webp;*.heic;*.jxr;*.tif;*.tiff")
                    }
                };
                picked.set(Some((pick, chosen)));
                Some(Box::new(|win, handler| {
                    let _ = handler.take_deferred_modal(win);
                }))
            }));
        }
        if std::mem::take(&mut self.pending_folder) {
            let owner = window.hwnd();
            let chosen = Rc::clone(&self.folder_chosen);
            return Some(Box::new(move || {
                chosen.set(Some(super::dialogs::pick_folder(owner)));
                Some(Box::new(|win, handler| {
                    let _ = handler.take_deferred_modal(win);
                }))
            }));
        }
        if let Some(outcome) = self.chosen.take() {
            if let Some(request) = self.page_menu.take() {
                let answer = match &outcome {
                    Some(Action::PageCommand(command)) => Answer::Command(*command),
                    _ => Answer::Cancel,
                };
                self.web.answer(request, answer);
                self.focus_page(window);
            }
            if let Some(action) = outcome {
                self.act(window, action);
            }
            self.hovered = None;
            self.damage.mark(Damage::Full);
            self.paint(window);
        }
        let menu = self.pending_menu.take()?;
        window.release_pointer();
        let anchor = window.client_to_screen(menu.anchor.0, menu.anchor.1);
        let monitor_rect = window.monitor_rect();
        let dark = self.dark();
        let theme = DockTheme::from_mode(self.appearance.glass_mode(dark))
            .with_appearance(self.appearance, dark);
        let scale = self.scale;
        let dcomp = window.ensure_dcomp_ctx();
        let chosen = Rc::clone(&self.chosen);
        Some(Box::new(move || {
            let id = show_glass_menu(
                anchor,
                monitor_rect,
                menu.placement,
                &theme,
                scale,
                &menu.entries,
                GlassBackdropContext {
                    dcomp_ctx: dcomp.as_deref(),
                    dock_material: true,
                    ..Default::default()
                },
            );
            chosen.set(Some(id.and_then(|id| menu.resolve(id))));
            Some(Box::new(|win, handler| {
                let _ = handler.take_deferred_modal(win);
            }))
        }))
    }
}
