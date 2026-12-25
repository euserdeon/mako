//! Sonari's mouse, keyboard and window events: the chrome's controls, tabs that drag, the
//! native pages, the menus shown once the window is free, and the page's own mouse.

use std::rc::Rc;
use std::time::Instant;

use mako_chrome::{ChromeAction, ChromeHitTarget};
use mako_ui::widgets::text_field::{FieldEvent, TextField};
use shell_core::sonari::is_own_page;
use shell_core::sonari::library::TOP;
use shell_ui::AnchorPlacement;

use super::favorites::{favorite_menu, folder_menu};
use super::favorites_menu::Hung;
use super::glide::Scrolls;
use super::import::File;
use super::layout::Hit;
use super::menus::{self, Action, RowKind};
use super::pages::{PageHit, Section, SideRow, SidebarList, overview_close, overview_thumb};
use super::prefs::{AppKey, Key, PrefHit};
use super::scene::field_style;
use super::suggestions;
use super::dialog::{Answer, AskKind, Part};
use super::{ADDRESS_MOST, Damage, SonariApp, Surface, TabDrag, command_for};
use crate::app_kit::clipboard::SystemClipboard;
use crate::app_kit::input::{to_ui_key, to_ui_modifiers};
use crate::app_window::{
    AppWindowEvent, AppWindowHandler, MakoAppWindow, ModalTask, WinCursor, WinModifiers,
    current_modifiers, standard_chrome_hit_test, vk,
};
use super::tab_bar::has_speaker;
use crate::finder_window::wait_for_menu_capture;
use crate::glass_menu::{GlassBackdropContext, GlassMenuOutcome, show_glass_menu_with_scrub};
use crate::pointer_rest::{POINTER_REACH_DIP, is_modifier, pointer_at};

/// Pixels a wheel notch scrolls Sonari's own pages.
const WHEEL_STEP: f32 = 64.0;

/// The toolbar's buttons, which have springs (tabs and the field do not).
fn is_button(hit: Hit) -> bool {
    matches!(
        hit,
        Hit::Sidebar
            | Hit::Reload
            | Hit::Sound
            | Hit::Translate
            | Hit::Back
            | Hit::Forward
            | Hit::Home
            | Hit::Share
            | Hit::Downloads
            | Hit::Extension(_)
            | Hit::MoreExtensions
            | Hit::Favorites
            | Hit::Privacy
            | Hit::NewTab
            | Hit::Overview
            | Hit::TabGroups
            | Hit::AddGroup
            | Hit::AppMenu
    )
}

/// Whether a button going down outside the popover closes it before anything else hears of it.
/// The left one on what it hangs from does not: that button closes it itself, and found it
/// closed already it would open it again.
fn press_closes_popover(msg: u32, on_its_button: bool) -> bool {
    match msg {
        0x0201 => !on_its_button,
        0x0204 | 0x0207 => true,
        _ => false,
    }
}

pub(super) fn open_external_url(url: &str) {
    super::opener::open(url);
}

pub(super) fn ctrl_held() -> bool {
    crate::app_window::current_modifiers().ctrl
}

impl SonariApp {
    /// What of the chrome is at `(x, y)`.
    pub(super) fn chrome_at(&self, x: f32, y: f32) -> Option<Hit> {
        if !self.field_focused && self.layout.has_chrome() {
            for (chip, hit) in [(self.scene.sound_chip, Hit::Sound), (self.scene.translate_chip, Hit::Translate)] {
                if chip.is_some_and(|r| r.contains(x, y)) {
                    return Some(hit);
                }
            }
        }
        let front = self.tabs.active_id();
        let speakers: Vec<bool> = self.tabs.all().iter().map(|t| has_speaker(t, front, self.layout.mode)).collect();
        self.layout.hit_test(x, y, &speakers)
    }

    /// What of Sonari's own surfaces is under the pointer.
    pub(super) fn page_hit_at(&mut self, x: f32, y: f32) -> (Option<PageHit>, Option<PrefHit>) {
        // What was laid out for the last full repaint: the mouse costs nothing more.
        if !self.surfaces.ready {
            self.surfaces = self.build_surfaces(false);
        }
        if let Some((geom, lines)) = self.surfaces.sidebar.as_ref()
            && self.layout.sidebar.is_some_and(|r| r.contains(x, y))
        {
            return (geom.hit(x, y, lines), None);
        }
        if !self.layout.page.contains(x, y) {
            return (None, None);
        }
        match self.surface() {
            Surface::Start => {
                let hit = self.surfaces.start.as_ref().and_then(|(_, geom)| geom.hit(x, y));
                (hit, None)
            }
            Surface::Private => (self.over_unlock(x, y).then_some(PageHit::Unlock), None),
            Surface::Overview => {
                let Some(geom) = self.surfaces.overview.clone() else {
                    return (None, None);
                };
                let s = self.scale;
                for (n, tile) in geom.tiles.iter().enumerate() {
                    if overview_close(*tile, self.settings().close_at_end, s).contains(x, y) {
                        return (Some(PageHit::OverviewClose(n)), None);
                    }
                    if tile.contains(x, y) {
                        return (Some(PageHit::OverviewTab(n)), None);
                    }
                }
                let new = overview_thumb(geom.new_tab, s).contains(x, y);
                (new.then_some(PageHit::OverviewNew), None)
            }
            Surface::Settings => (None, self.surfaces.prefs.as_ref().and_then(|(page, g)| g.hit_on(page, self.prefs_nav.state.choosing, x, y)).filter(|hit| self.prefs_answer(hit))),
            Surface::Downloads => {
                let hit = self.surfaces.downloads.as_ref().and_then(|g| g.hit(x, y));
                (hit.map(PageHit::Download), None)
            }
            Surface::History => {
                let selecting = !self.history_selected.is_empty();
                let hit = self.surfaces.history.as_ref().and_then(|g| g.hit(x, y, &self.history_listing, selecting));
                (hit.map(PageHit::History), None)
            }
            Surface::Favorites => {
                let hit = self.surfaces.favorites.as_ref().and_then(|g| g.hit(x, y));
                (hit.map(PageHit::Favorites), None)
            }
            Surface::Web => (None, None),
            Surface::Error => {
                let over = self.surfaces.error.as_ref().is_some_and(|g| g.retry.contains(x, y));
                (over.then_some(PageHit::Retry), None)
            }
        }
    }

    /// A key was typed, or a list opened: the mouse lying there has no say in the lists until it
    /// really moves.
    pub(super) fn rest_pointer(&mut self) {
        self.pointer_rest.rest(pointer_at());
    }

    /// Windows says the pointer is at `(x, y)` of the window, whether it moved or not.
    fn pointer_told(&mut self, window: &MakoAppWindow, x: f32, y: f32) {
        self.pointer_rest.told(window.client_to_screen(x, y), POINTER_REACH_DIP * self.scale);
    }

    fn hover(&mut self, x: f32, y: f32) {
        if self.picks_hover(x, y) || self.welcome_hover(x, y) || self.privacy_hover(x, y) {
            self.over_list = true;
            self.leave_controls();
            return;
        }
        self.private_look(Some((x, y)));
        self.lens_at(Some((x, y)));
        self.find_hover(x, y);
        self.responsive_hover(x, y, WinModifiers::default());
        self.adder_hover(x, y);
        self.site_hover(x, y);
        self.translate_hover(x, y);
        // AutoFill's list, the password question and the sign-in list lie over the page.
        if self.forms_hover(x, y) {
            return;
        }
        let over_chip = !self.field_focused && self.scene.site_chip.is_some_and(|r| r.contains(x, y));
        if over_chip != self.scene.site_chip_hover {
            self.scene.site_chip_hover = over_chip;
            self.mark_chrome();
        }
        let over_star = !self.field_focused && self.scene.star_chip.is_some_and(|r| r.contains(x, y));
        if over_star != self.scene.star_hover {
            self.scene.star_hover = over_star;
            self.mark_chrome();
        }
        let over_permit = if self.field_focused { None } else { self.scene.permit_chips.iter().position(|r| r.contains(x, y)) };
        if over_permit != self.scene.permit_hover {
            self.scene.permit_hover = over_permit;
            self.mark_chrome();
        }
        self.over_list = self.is_covered(x, y);
        self.favorites_menu_hover(x, y);
        if self.front_sheet().is_some() {
            self.sheet_hover(x, y);
            if self.layout.page.contains(x, y) {
                return;
            }
        }
        if self.fav_menu.is_some() && self.over_list {
            self.leave_controls();
            return;
        }
        if let Some(geom) = self.downloads_geom()
            && geom.panel.contains(x, y)
        {
            let hit = self.pointer_rest.choose(geom.hit(x, y), self.download_hover);
            if hit != self.download_hover {
                self.download_hover = hit;
                self.list_dirty = true;
            }
            return;
        }
        if let Some(list) = &self.list
            && list.panel.contains(x, y)
        {
            let row = list.pointed((x, y), &self.pointer_rest, self.selected);
            if row != self.selected {
                self.selected = row;
                self.pointed = true;
                self.list_dirty = true;
            }
            return;
        }
        // What is behind a popover does not light up.
        if self.over_list {
            self.leave_controls();
            return;
        }
        if self.arranging() {
            if self.layout.page.contains(x, y) {
                self.leave_controls();
                self.arrange_hover(x, y);
                return;
            }
            self.arrange_leave();
        }
        let hit = self.chrome_at(x, y);
        self.card_hover(x, y, hit);
        if hit != self.hovered {
            self.hovered = hit;
            self.favorites_menu_follow(hit);
            // Buttons and tabs light up on springs.
            let lit = hit.filter(|h| is_button(*h)).or(match hit {
                // Those of Safari's bar light up at once.
                _ if self.on_bar() => None,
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

    /// The pointer is not over the address field: nothing in it stays lit, and its "+" goes.
    fn leave_field(&mut self) {
        self.adder_hover(-1.0, -1.0);
        let lit = self.scene.site_chip_hover || self.scene.star_hover || self.scene.permit_hover.is_some();
        if lit {
            self.scene.site_chip_hover = false;
            self.scene.star_hover = false;
            self.scene.permit_hover = None;
            self.mark_chrome();
        }
    }

    /// The pointer is on something over the window: nothing under it stays lit.
    pub(super) fn leave_controls(&mut self) {
        self.bar_left();
        if self.hovered.take().is_some() {
            self.buttons.set_hovered(None);
            self.mark_chrome();
        }
        if self.page_hover.take().is_some() || self.pref_hover.take().is_some() {
            self.damage.mark(Damage::Redraw);
        }
    }

    fn lights_leave(&mut self) {
        if self.chrome_state.on_pointer_leave() {
            self.chrome_anim.sync_targets(&self.chrome_state);
            self.mark_chrome();
        }
    }

    pub(super) fn menu_below(&mut self, rect: shell_ui::RectF, builder: menus::Builder) {
        self.pending_menu = Some(builder.pending((rect.x, rect.bottom() + 4.0 * self.scale), AnchorPlacement::BelowLeft));
    }

    fn press(&mut self, window: &mut MakoAppWindow, x: f32, y: f32, mods: WinModifiers, double: bool) {
        if self.picks_press(x, y) || self.welcome_press(window, x, y) || self.privacy_press(window, x, y) || self.forms_press(x, y) {
            return;
        }
        if self.front_sheet().is_some() && self.layout.page.contains(x, y) {
            self.sheet_press(x, y);
            return;
        }
        // The card of a drop answers before what is under it.
        if self.card_press(x, y) {
            window.capture_pointer();
            return;
        }
        if self.store_page().is_some() && self.layout.has_chrome() && self.layout.add_button().contains(x, y) {
            self.add_from_store();
            self.mark_chrome();
            return;
        }
        if self.site_press(window, x, y) || self.translate_press(window, x, y) || self.popup_press(window, x, y) {
            return;
        }
        if self.fav_menu.is_some() && self.favorites_menu_press(x, y) {
            if self.fav_menu.is_none() {
                self.focus_page(window);
            }
            window.capture_pointer();
            return;
        }
        if !self.field_focused && self.scene.star_chip.is_some_and(|r| r.contains(x, y)) {
            self.star(false);
            return;
        }
        if self.adder_press(x, y) {
            window.capture_pointer();
            return;
        }
        if !self.field_focused && self.on_site_chips(x, y) {
            self.toggle_site_panel(window);
            return;
        }
        if self.find_press(window, x, y) || self.responsive_press(window, x, y, double) {
            return;
        }
        if self.choice_press(x, y) {
            self.commit_field(window);
            self.blur_address();
            window.take_keyboard_focus();
            return;
        }
        if let Some(geom) = self.downloads_geom() {
            if geom.panel.contains(x, y) {
                if let Some(hit) = geom.hit(x, y) {
                    self.press_download(window, hit, x, y);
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
        if (self.layout.has_chrome() || self.is_bare()) && self.layout.lights.hit_button(x, y).is_some() {
            if self.chrome_state.on_pointer_down(&self.layout.lights, x, y) {
                self.chrome_anim.sync_targets(&self.chrome_state);
            }
            window.capture_pointer();
            self.mark_chrome();
            return;
        }
        if self.naming_press(window, x, y, mods.shift, double) {
            return;
        }
        self.side_leaves_keyboard();
        if let Some(hit) = self.chrome_at(x, y) {
            self.press_chrome(window, hit, x, y, mods, double);
            return;
        }
        if self.arranging() && self.layout.page.contains(x, y) {
            self.arrange_press(window, (x, y), mods, double);
            return;
        }
        if self.surface() == Surface::Start && self.layout.page.contains(x, y) {
            let hit = self.page_hit_at(x, y).0;
            if self.write_press(window, (x, y), hit, mods.shift, double) {
                window.capture_pointer();
                return;
            }
        }
        // Sonari's own pages take the keyboard back from the address field.
        let (page, pref) = self.page_hit_at(x, y);
        if self.pref_field.as_ref().is_some_and(|&(key, _)| pref != Some(PrefHit::Control(key))) {
            self.commit_field(window);
        }
        self.press_pref(pref);
        self.downloads_search_focused = page == Some(PageHit::Download(super::downloads_page::PageItem::Search));
        self.history_search_focused = page == Some(PageHit::History(super::history_page::HistoryItem::Search));
        self.fav_page.search_focused = page == Some(PageHit::Favorites(super::favorites_page::FavItem::Search));
        self.page_mods = mods;
        self.prefs_nav.double = double;
        if page.is_some() || pref.is_some() {
            self.blur_address();
            window.take_keyboard_focus();
            self.page_pressed = page;
            if page.is_some_and(|hit| self.press_group_line(window, hit, x, y)) {
                return;
            }
            if let Some(id) = page.and_then(|hit| self.favorite_under(hit)) {
                self.hold_favorite(id, x, y);
                window.capture_pointer();
            } else if let Some(hit) = page {
                self.lift_from_page(window, hit, x, y);
            }
            if let Some(PrefHit::Control(key @ (Key::Homepage | Key::ProfileName | Key::App(AppKey::Name)))) = pref {
                self.edit_field(key);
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

    fn press_chrome(&mut self, window: &mut MakoAppWindow, hit: Hit, x: f32, y: f32, mods: WinModifiers, double: bool) {
        match hit {
            // In Compact the field is a tab: it can be moved, and is typed in once let go.
            Hit::Address if self.compact() && !self.field_focused && self.tabs.len() > 1 => {
                super::escape_pressed();
                self.pressed = Some(hit);
                let index = self.layout.front;
                self.drag = Some(TabDrag::new(index, x, y, self.layout.tabs.get(index).map_or(x, |r| r.x)));
                window.capture_pointer();
            }
            Hit::Address => {
                if !self.field_focused {
                    self.lift_address(window, x, y);
                    self.focus_address(window);
                } else if double {
                    self.select_address();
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
                // One pressed before this is not about it.
                super::escape_pressed();
                self.pressed = Some(hit);
                if !self.on_bar() {
                    self.buttons.set_pressed(Some(hit));
                }
                self.bring_on_press(window, index);
                let tab_x = self.layout.tabs.get(index).map_or(x, |r| r.x);
                self.drag = Some(TabDrag::new(index, x, y, tab_x));
                window.capture_pointer();
                self.mark_chrome();
            }
            Hit::PageMenu => {
                self.press_page_button(window);
                self.mark_chrome();
            }
            Hit::AppMenu => {
                self.buttons.kick(hit);
                self.open_page_options(window);
                self.mark_chrome();
            }
            // As on the Mac with its Command: it is to be moved, not opened.
            Hit::Extension(n) if mods.ctrl => {
                self.hold_extension(n, x, y);
                self.buttons.set_pressed(Some(hit));
                window.capture_pointer();
                self.mark_chrome();
            }
            hit => {
                self.pressed = Some(hit);
                if let Hit::Favorite(n) = hit
                    && let Some(id) = self.library.favorites.get(n).map(|b| b.id)
                {
                    self.hold_favorite(id, x, y);
                }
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
                    if hit == Hit::Translate {
                        self.toggle_translate_card(window);
                    } else {
                        self.open_button_menu(hit);
                    }
                } else {
                    window.capture_pointer();
                }
                self.mark_chrome();
            }
        }
    }

    /// The favorite a part of Sonari's own pages (or of the sidebar) stands for.
    fn favorite_under(&self, hit: PageHit) -> Option<u64> {
        match hit {
            PageHit::Start(Section::Favorites, n) => self.library.favorites_in(self.start_folder())?.get(n).map(|b| b.id),
            PageHit::Side(n) => match self.surfaces.sidebar.as_ref()?.1.get(n)?.row {
                SideRow::Favorite(id) => Some(id),
                _ => None,
            },
            PageHit::Favorites(super::favorites_page::FavItem::Line(n)) => self.favorites_line(n),
            _ => None,
        }
    }

    /// Find, on one of Sonari's own pages: its search field gets the keyboard.
    pub(super) fn search_own_page(&mut self, window: &mut MakoAppWindow) {
        match self.surface() {
            Surface::Settings => self.search_settings(),
            Surface::Downloads => self.downloads_search_focused = true,
            Surface::History => self.history_search_focused = true,
            Surface::Favorites => self.fav_page.search_focused = true,
            Surface::Start | Surface::Private => return self.focus_address(window),
            _ => return,
        }
        self.blur_address();
        window.take_keyboard_focus();
        if let Some(field) = self.page_search() {
            field.select_all();
        }
        self.damage.mark(Damage::Full);
    }

    /// The menu of a button that has one: the Share button's, and those of the Tab Groups.
    pub(super) fn open_button_menu(&mut self, hit: Hit) {
        if matches!(hit, Hit::TabGroups | Hit::AddGroup) {
            return self.open_groups_menu(hit);
        }
        if hit == Hit::Translate {
            if let Some(chip) = self.scene.translate_chip {
                self.open_translate_more(chip);
            }
            return;
        }
        if hit == Hit::MoreExtensions {
            return self.open_more_extensions();
        }
        let url = self.tabs.active().map(|t| t.url.clone()).unwrap_or_default();
        if hit != Hit::Share || is_own_page(&url) || url.is_empty() {
            return;
        }
        let apps = if self.is_app() { None } else { self.apps_here() };
        let builder = menus::share_menu(self.strings(), self.library.is_favorite(&url), self.library.in_reading_list(&url), apps.as_deref());
        self.menu_below(self.layout.share, builder);
    }

    fn drag_to(&mut self, window: &MakoAppWindow, x: f32, y: f32) {
        let Some(mut drag) = self.drag else {
            return;
        };
        // A drop lands only when let go: until then it only shows where.
        if self.layout.mode == shell_core::sonari::settings::TabLayout::Drops {
            (drag.x, drag.y, drag.dx) = (x, y, x - drag.start_x);
            let slack = 5.0 * self.scale;
            let starts = !drag.moved && (drag.dx.abs() > slack || (y - drag.start_y).abs() > slack);
            drag.moved |= starts;
            self.drag = Some(drag);
            if starts {
                self.lens_at(None);
            }
            if drag.moved && !self.gives_up(window) {
                self.look_below(window, x, y);
                self.show_ghost(window);
            }
            self.mark_chrome();
            return;
        }
        self.hold_tab_at(window, x, y);
    }

    fn release(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) {
        if self.picks_release(window, x, y) || self.welcome_release(window, x, y) || self.privacy_release(window, x, y) || self.translate_release(window, x, y) {
            return;
        }
        if self.arrange_release(window, x, y) || self.write_release() || self.adder_release(x, y) {
            window.release_pointer();
            return;
        }
        if self.forms_release(window, x, y) || self.responsive_release(window, x, y) {
            return;
        }
        if self.sheet_release(window, x, y) {
            return;
        }
        let pref_pressed = self.prefs_nav.pressed.take();
        if self.card_release(window, x, y) {
            window.release_pointer();
            return;
        }
        if self.chrome_state.is_capturing() {
            let update = self.chrome_state.on_pointer_up(&self.layout.lights, x, y);
            if update.dirty {
                self.chrome_anim.sync_targets(&self.chrome_state);
            }
            window.release_pointer();
            match update.action {
                Some(ChromeAction::Close) if self.stays_for_files(window) => {}
                Some(ChromeAction::Close) => self.leave(window),
                // The settings only close, as Safari's.
                Some(_) if self.is_settings() => {}
                Some(ChromeAction::Minimize) => window.minimize(),
                Some(ChromeAction::ToggleMaximize) => window.toggle_maximize(),
                None => {}
            }
            self.mark_chrome();
            return;
        }
        window.release_pointer();
        let download = self.carry.download.take();
        self.carry.let_go();
        if let Some(hit) = download {
            if self.downloads_geom().and_then(|g| g.hit(x, y)) == Some(hit) {
                self.download_action(window, hit);
            }
            return;
        }
        if self.let_go_group(window, x, y) || self.let_go_extension(window) {
            return;
        }
        if self.let_go_favorite() {
            if let Some(menu) = self.fav_menu.as_mut() {
                menu.pressed = None;
            }
            return;
        }
        if self.favorites_menu_release(window, x, y, ctrl_held()) {
            return;
        }
        if let Some(drag) = self.drag.take() {
            let field = self.pressed.take() == Some(Hit::Address);
            self.buttons.set_pressed(None);
            let id = self.tabs.all().get(drag.index).map(|t| t.id);
            if drag.moved {
                self.let_go_tab(window, drag);
            } else if self.layout.mode == shell_core::sonari::settings::TabLayout::Drops {
                self.select_drop(window, drag.index);
            } else if field {
                self.focus_address(window);
            } else {
                self.select_tab(window, drag.index);
            }
            self.after_bring(window, id);
            self.mark_chrome();
            return;
        }
        let pressed = self.pressed.take();
        self.buttons.set_pressed(None);
        if pressed.is_some() {
            self.mark_chrome();
        }
        if let Some(hit) = pressed
            && self.chrome_at(x, y) == Some(hit)
        {
            self.activate(window, hit);
            return;
        }
        let page_pressed = self.page_pressed.take();
        let (page, pref) = self.page_hit_at(x, y);
        if let Some(hit) = page_pressed.filter(|&p| Some(p) == page) {
            self.activate_page(window, hit);
        } else if let Some(hit) = pref_pressed.filter(|&p| Some(p) == pref) {
            self.activate_pref(window, hit);
        }
        self.damage.mark(Damage::Full);
    }

    fn activate(&mut self, window: &mut MakoAppWindow, hit: Hit) {
        let active = self.tabs.active_id();
        match hit {
            // Off in the overview, as Safari's.
            Hit::Sidebar if self.overview => {}
            Hit::Sidebar => self.turn_sidebar(window, None),
            Hit::Back => self.run(window, super::Command::Back),
            Hit::Forward => self.run(window, super::Command::Forward),
            Hit::Home => self.run(window, super::Command::Home),
            Hit::Reload => {
                if let Some(id) = active {
                    if self.tabs.get(id).is_some_and(|tab| tab.loading) {
                        self.web.stop(id);
                    } else {
                        self.reload_tab(id);
                    }
                }
            }
            Hit::NewTab => self.new_tab(window),
            Hit::Downloads => self.toggle_downloads(window),
            Hit::Extension(n) => self.press_extension(window, n),
            Hit::Overview | Hit::MoreTabs => self.toggle_overview(window),
            Hit::Tab(index) => self.select_tab(window, index),
            Hit::TabClose(index) => {
                if let Some(id) = self.tabs.all().get(index).map(|tab| tab.id) {
                    self.keep_widths(index);
                    self.close_tab(window, id);
                    self.follow_pointer();
                }
            }
            Hit::TabAudio(index) => {
                if let Some((id, muted)) = self.tabs.all().get(index).map(|t| (t.id, t.muted)) {
                    self.act(window, Action::Mute(id, !muted));
                }
            }
            Hit::Sound => {
                if let Some((id, muted)) = self.tabs.active().map(|t| (t.id, t.muted)) {
                    self.act(window, Action::Mute(id, !muted));
                }
            }
            Hit::Favorite(index) => {
                let Some((id, folder)) = self.library.favorites.get(index).map(|b| (b.id, b.is_folder())) else {
                    return;
                };
                if folder && !ctrl_held() {
                    self.toggle_favorites_menu(window, Hung::Bar(id));
                } else {
                    self.open_favorite(window, id, ctrl_held());
                }
            }
            Hit::FavoritesMore => self.toggle_favorites_menu(window, Hung::More),
            Hit::Favorites => self.toggle_favorites_menu(window, Hung::Button),
            Hit::Privacy => self.toggle_privacy(window),
            Hit::PageMenu | Hit::Share | Hit::Address | Hit::TabGroups | Hit::AddGroup | Hit::AppMenu | Hit::Translate | Hit::MoreExtensions => {}
        }
    }

    pub(super) fn activate_page(&mut self, window: &mut MakoAppWindow, hit: PageHit) {
        match hit {
            PageHit::Start(section, n) => {
                let data = self.start_data();
                if let Some(id) = data.entry(section, n).filter(|e| e.folder.is_some()).map(|e| e.favorite) {
                    if ctrl_held() {
                        self.open_favorite(window, id, true);
                    } else {
                        self.toggle_favorites_menu(window, Hung::Tile(id));
                    }
                } else if let Some(url) = data.entry(section, n).map(|e| e.url.clone()) {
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
            PageHit::StartCustomize => self.arrange(window, Some(super::widgets::panel::Tab::Widgets)),
            PageHit::StartSettings => self.open_settings(window, super::prefs::Pane::Appearance),
            PageHit::StartAddShortcut => self.ask_shortcut(window),
            PageHit::Widget(id, part) => self.widget_pressed(window, id, part),
            PageHit::StartPage(n) => self.show_start_page(window, n),
            PageHit::Retry => {
                if let Some(id) = self.tabs.active_id() {
                    self.reload_tab(id);
                }
            }
            PageHit::Unlock => self.ask_to_unlock(window),
            PageHit::Download(item) => self.download_page_action(window, item),
            PageHit::History(item) => self.history_page_action(window, item),
            PageHit::Favorites(item) => self.favorites_page_action(window, item),
            PageHit::Side(_) | PageHit::SideMore(_) | PageHit::SideOpen(_) | PageHit::SideClose(_) | PageHit::SideSound(_) if self.activate_group_line(window, hit) => {}
            PageHit::SideMore(_) | PageHit::SideOpen(_) | PageHit::SideClose(_) | PageHit::SideSound(_) => {}
            PageHit::Side(n) => {
                let Some(line) = self.sidebar_lines().get(n).cloned() else {
                    return;
                };
                match line.row {
                    SideRow::Saved(list) => {
                        self.sidebar_list = if self.sidebar_list == Some(list) { None } else { Some(list) };
                    }
                    SideRow::Item(list, index) => {
                        if let Some(url) = self.side_url(list, index) {
                            self.open_entry(window, &url, ctrl_held());
                        }
                    }
                    SideRow::Favorite(id) => {
                        if line.entry.folder.is_none() || ctrl_held() {
                            self.open_favorite(window, id, ctrl_held());
                        } else if !self.fav_open.remove(&id) {
                            self.fav_open.insert(id);
                        }
                    }
                    SideRow::AllFavorites => self.run(window, super::Command::ShowFavorites),
                    SideRow::AllHistory => self.run(window, super::Command::OpenHistory),
                    SideRow::ClearHistory => self.act(window, Action::ClearHistory),
                    SideRow::Set(_) | SideRow::Tab { .. } | SideRow::Header | SideRow::Nothing => {}
                }
            }
        }
    }

    fn context_menu(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) {
        let t = self.strings();
        if self.close_picks() {
            return;
        }
        // Of what is behind a popover, nothing.
        let hit = if self.is_covered(x, y) { None } else { self.chrome_at(x, y) };
        if self.front_sheet().is_some() && self.layout.page.contains(x, y) {
            return;
        }
        if let Some(menu) = self.favorite_menu_at(hit, x, y) {
            self.pending_menu = Some(menu);
            return;
        }
        if self.front_sheet().is_none() && self.download_menu_at(x, y) {
            return;
        }
        if self.is_covered(x, y) {
            return;
        }
        if hit.is_none() && self.list_menu_at(x, y) {
            return;
        }
        if hit.is_none() && self.arranging() && self.layout.page.contains(x, y) {
            return self.arrange_menu(x, y);
        }
        if self.on_adder(x, y) {
            return self.ask_where_to_keep();
        }
        self.end_naming(true);
        // The bar of an app has its menu, wherever it is pressed.
        if let Some(here) = self.web_app.as_mut().filter(|_| self.layout.chrome.contains(x, y)) {
            here.menu_at = Some((x, y));
            return self.open_page_options(window);
        }
        if hit.is_none()
            && let Some(line) = self.page_hit_at(x, y).0
            && self.group_line_menu(window, line, x, y)
        {
            return;
        }
        let builder = match hit {
            Some(Hit::Tab(n) | Hit::TabClose(n) | Hit::TabAudio(n)) => {
                if let Some(id) = self.tabs.all().get(n).map(|tab| tab.id) {
                    self.tab_menu_asked(window, id, (x, y));
                }
                return;
            }
            // The speaker's too: it is the tab in front that it silences.
            Some(Hit::Address | Hit::Sound) if hit == Some(Hit::Sound) || self.compact() => {
                if let Some(id) = self.tabs.active_id() {
                    self.tab_menu_asked(window, id, (x, y));
                }
                return;
            }
            Some(Hit::NewTab) => {
                let mut menu = menus::new_menu(t, self.reopens());
                menu.separator();
                self.profile_rows(&mut menu);
                Some(menu)
            }
            Some(hit @ Hit::TabGroups) if self.profile_shown_on_bar().is_some() => {
                self.open_groups_menu(hit);
                None
            }
            Some(Hit::Extension(n)) => self.extension_menu(n),
            Some(hit @ Hit::MoreExtensions) => return self.open_button_menu(hit),
            Some(Hit::PageMenu) => return self.open_page_options(window),
            Some(hit @ Hit::Translate) => return self.open_button_menu(hit),
            _ => match self.page_hit_at(x, y).0 {
                Some(PageHit::Start(section, n)) => {
                    let data = self.start_data();
                    data.entry(section, n).and_then(|e| {
                        let kind = match section {
                            Section::Favorites => return favorite_menu(t, &self.library, e.favorite, self.around()),
                            Section::Reading => self
                                .library
                                .reading_list
                                .iter()
                                .position(|r| r.url == e.url)
                                .map_or(RowKind::Other, RowKind::Reading),
                            _ => RowKind::Other,
                        };
                        Some(menus::row_menu(t, &e.url, kind))
                    })
                }
                Some(PageHit::Side(n)) => match self.sidebar_lines().get(n).map(|l| l.row) {
                    Some(SideRow::Favorite(id)) => favorite_menu(t, &self.library, id, self.around()),
                    Some(SideRow::Saved(SidebarList::Bookmarks) | SideRow::AllFavorites) => Some(folder_menu(t, &self.library, TOP, self.around())),
                    Some(SideRow::Item(list, index)) => self.side_url(list, index).map(|url| {
                        let kind = match list {
                            SidebarList::Bookmarks => RowKind::Other,
                            SidebarList::ReadingList => RowKind::Reading(index),
                            SidebarList::History => RowKind::History,
                        };
                        menus::row_menu(t, &url, kind)
                    }),
                    _ => None,
                },
                Some(PageHit::OverviewTab(n)) => {
                    if let Some(id) = self.tabs.all().get(n).map(|tab| tab.id) {
                        self.tab_menu_asked(window, id, (x, y));
                    }
                    return;
                }
                _ if self.surface() == Surface::Favorites && self.layout.page.contains(x, y) => self.favorites_page_menu(x, y),
                _ if self.surface() == Surface::Start && self.layout.page.contains(x, y) => match self.widget_at(x, y) {
                    Some(id) => self.widget_menu(id),
                    None => self.board_menu(),
                },
                _ => None,
            },
        };
        if let Some(builder) = builder {
            self.pending_menu = Some(builder.pending((x, y), AnchorPlacement::Cursor));
        }
    }

    /// The search field of Sonari's own page that has the keyboard.
    fn page_search(&mut self) -> Option<&mut TextField> {
        match searched_page(self.surface(), self.field_focused)? {
            Surface::Settings if self.prefs_search_focused => Some(&mut self.prefs_search),
            Surface::Settings => self.prefs_nav.state.field(),
            Surface::Downloads => self.downloads_search_focused.then_some(&mut self.downloads_search),
            Surface::History => self.history_search_focused.then_some(&mut self.history_search),
            Surface::Favorites => self.fav_page.search_focused.then_some(&mut self.fav_page.search),
            _ => None,
        }
    }

    /// The searches of Sonari's own pages let go of the keyboard: the address field has it.
    pub(super) fn searches_leave_keyboard(&mut self) {
        let searches = [&mut self.prefs_search_focused, &mut self.downloads_search_focused, &mut self.history_search_focused, &mut self.fav_page.search_focused];
        if searches.map(std::mem::take).contains(&true) {
            self.damage.mark(Damage::Full);
        }
    }

    /// A page's search changed: its list starts from the top again.
    fn searched(&mut self) {
        // What was wrong with the address typed is said only until it changes.
        self.prefs_nav.state.wrong = false;
        self.glide.stop();
        // A list of the settings is under its search, which stays where it is.
        if !self.prefs_nav.state.typing() {
            self.prefs_scroll = 0.0;
        }
        self.downloads_scroll = 0.0;
        self.history_scroll = 0.0;
        self.fav_page.scroll = 0.0;
        self.fav_page.focus = None;
        self.damage.mark(Damage::Full);
    }

    fn scroll(&mut self, x: f32, y: f32, delta: f32) {
        let by = -delta * WHEEL_STEP * self.scale;
        if self.picks.is_open() || self.welcome_wheel(by) || self.privacy_wheel(x, y, by) || self.site_wheel(x, y, by) || self.favorites_menu_scroll(x, y, by) {
            return;
        }
        if self.layout.sidebar.is_some_and(|r| r.contains(x, y)) {
            self.glide_by(Scrolls::Sidebar, by);
            return;
        }
        let what = match self.surface() {
            Surface::Start if self.widget_wheel(x, y, by) => return,
            Surface::Start => Scrolls::Start,
            Surface::Overview => Scrolls::Overview,
            // What is under the pointer: the pages beside the one shown, or it.
            Surface::Settings => {
                let beside = self.surfaces.prefs.as_ref().and_then(|(_, geom)| geom.side.as_ref()).is_some_and(|side| side.rect.contains(x, y));
                if beside { Scrolls::Beside } else { Scrolls::Settings }
            }
            Surface::Downloads => Scrolls::Downloads,
            Surface::History => Scrolls::History,
            Surface::Favorites => Scrolls::Favorites,
            Surface::Web | Surface::Error | Surface::Private => return,
        };
        self.glide_by(what, by);
    }

    /// A key while a page's question is on screen. False for a command that works over it
    /// (a new tab, closing the tab).
    fn sheet_key(&mut self, window: &mut MakoAppWindow, n: usize, key: u16, mods: WinModifiers) -> bool {
        match key {
            vk::TAB if !mods.ctrl => self.sheets[n].cycle(mods.shift),
            vk::SPACE if self.sheets[n].focus == Some(super::dialog::Part::Check) => {
                self.sheets[n].checked = !self.sheets[n].checked;
                self.list_dirty = true;
            }
            vk::SPACE if self.sheets[n].focus.is_some_and(Part::is_choice) => {
                if let Some(part) = self.sheets[n].focus {
                    self.use_sheet_part(n, part, true);
                }
            }
            vk::LEFT | vk::RIGHT | vk::UP | vk::DOWN if self.sheets[n].focus.is_some_and(Part::is_choice) => {
                let way = match key {
                    vk::LEFT => (-1, 0),
                    vk::RIGHT => (1, 0),
                    vk::UP => (0, -1),
                    _ => (0, 1),
                };
                let to = match (&self.sheets[n].ask.kind, self.sheets[n].focus) {
                    (AskKind::Profile(new), Some(part)) => new.beside(part, way),
                    _ => None,
                };
                if let Some(part) = to {
                    self.use_sheet_part(n, part, true);
                } else if key == vk::DOWN
                    && let Some(part @ (Part::Folder | Part::Login)) = self.sheets[n].focus
                {
                    self.use_sheet_part(n, part, true);
                }
            }
            // The space bar presses the button chosen, as Enter does.
            vk::ENTER | vk::SPACE if key == vk::ENTER || self.sheets[n].on_button() => {
                if let Some(answer) = self.sheets[n].enter()
                    && self.sheets[n].armed(Instant::now())
                {
                    self.answer_sheet(window, n, answer, true);
                } else if let Some(field) = self.sheets[n].missing() {
                    self.sheets[n].focus = Some(super::dialog::Part::Field(field));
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
        // Escape puts what is dragged back.
        if key == vk::ESCAPE && (self.drop_nothing() || self.drop_group() || self.hold_nothing(window)) {
            return;
        }
        if self.calls_key(key, mods) || self.picks_key(window, key, mods) || self.welcome_key(window, key, mods) || self.privacy_key(window, key, mods) || self.site_key(window, key, mods) || self.translate_key(window, key, mods) {
            return;
        }
        if !self.field_focused
            && let Some(n) = self.front_sheet()
            && self.sheet_key(window, n, key, mods)
        {
            return;
        }
        if self.groups_key(window, key, mods) {
            return;
        }
        if key == vk::ESCAPE && (self.drop_extension() || self.close_popup()) {
            return;
        }
        if self.fav_menu.is_none() && (self.arrange_key(window, key, mods) || self.write_key(window, key, mods)) {
            return;
        }
        let plain = !self.field_focused && command_for(key, mods).is_none();
        if plain && self.fav_menu.is_some() && self.favorites_menu_key(window, u32::from(key), mods) {
            return;
        }
        if !self.field_focused && (self.find_key(window, key, mods) || self.responsive_key(window, key, mods)) {
            return;
        }
        if plain && self.surface() == Surface::Favorites && self.favorites_page_key(window, u32::from(key), mods) {
            return;
        }
        if plain && self.surface() == Surface::Settings && self.prefs_key(window, key, mods) {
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
                self.fav_page.search_focused = false;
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
        if let Some((_, field)) = self.pref_field.as_mut() {
            match key {
                vk::ENTER | vk::TAB => return self.commit_field(window),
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
            // Back in the field, the line the mouse was on is not what Enter opens.
            let stays = matches!(key, vk::ENTER | vk::DOWN | vk::UP) || is_modifier(key);
            if !stays && std::mem::take(&mut self.pointed) {
                self.selected = None;
                self.list_dirty = true;
            }
            match key {
                vk::ENTER => {
                    if let Some(n) = self.selected {
                        return self.open_line(window, n, mods.ctrl || mods.alt);
                    }
                    return self.commit_address(window, mods.ctrl || mods.alt);
                }
                vk::DOWN | vk::UP if !self.lines.is_empty() => {
                    let count = self.lines.len();
                    let lit = self.selected.or_else(|| suggestions::first(&self.lines, self.completion.is_some()));
                    self.selected = Some(match (lit, key == vk::DOWN) {
                        (Some(lit), true) => (lit + 1) % count,
                        (Some(lit), false) => (lit + count - 1) % count,
                        (None, true) => 0,
                        (None, false) => count - 1,
                    });
                    self.pointed = false;
                    self.list_dirty = true;
                    return;
                }
                vk::ESCAPE => {
                    if self.completion.take().is_some() {
                        self.mark_chrome();
                        // Enter would open another line now.
                        self.list_dirty = true;
                        self.follow_top();
                    } else if !self.lines.is_empty() {
                        self.close_suggestions();
                    } else {
                        // The address goes back to the page's, and the page gets the keyboard.
                        self.focus_page(window);
                    }
                    return;
                }
                vk::TAB if mods.shift && !mods.ctrl && self.ring_start(window) => return,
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
        if self.downloads_open && self.downloads_key(window, key, mods) {
            return;
        }
        match key {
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
                } else {
                    self.reader_key(key, mods);
                }
            }
            _ => {}
        }
    }
}

/// The page whose search may have the keyboard: the one in front, unless the address field has it.
/// A search left with the keyboard has it again once its page is back, and never from behind another.
fn searched_page(front: Surface, in_address: bool) -> Option<Surface> {
    let searched = matches!(front, Surface::Settings | Surface::Downloads | Surface::History | Surface::Favorites);
    (searched && !in_address).then_some(front)
}

/// Tells Windows about Sonari and opens its page for choosing the default browser.
pub(super) fn make_default_browser() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = crate::default_apps::register_sonari_browser(&exe);
    }
    open_external_url(crate::default_apps::SONARI_DEFAULT_APPS_URI);
}

impl AppWindowHandler for SonariApp {
    fn chrome_hit_test(&self, x: f32, y: f32) -> ChromeHitTarget {
        // A popover over the title bar is no title bar.
        let covered = self.is_covered(x, y) || self.privacy.covers(x, y) || self.welcome.covers(x, y);
        standard_chrome_hit_test(
            self.width as f32,
            self.height as f32,
            self.scale,
            !self.is_settings(),
            self.maximized,
            x,
            y,
            ((self.layout.has_chrome() || self.is_bare()) && !covered)
                .then(|| self.layout.lights.hit_button(x, y))
                .flatten(),
            self.on_prefs_bar(x, y) || self.is_locked() && y < self.layout.lights.close.bottom() * 2.0 || self.drag.is_none() && !covered && !self.is_settings() && self.layout.is_drag_area(x, y),
        )
    }

    fn cursor_shape(&self) -> WinCursor {
        let listing = self.list.is_some() || self.fav_menu.is_some() || self.privacy.panel_open();
        if (listing && self.over_list) || self.forms.over || self.privacy.report_open() || self.welcome.open() {
            return WinCursor::Arrow;
        }
        if self.surface() == Surface::Web
            && let Some(cursor) = self.web.cursor()
        {
            return cursor;
        }
        if self.surface() == Surface::Web
            && let Some(cursor) = self.responsive_cursor()
        {
            return cursor;
        }
        if self.hovered.is_none()
            && let Some(cursor) = self.arrange_cursor()
        {
            return cursor;
        }
        if self.surface() == Surface::Start && self.page_hover.is_some_and(|hit| self.is_written(hit)) {
            return WinCursor::Text;
        }
        let over_field = self.hovered == Some(Hit::Address) && self.field_focused;
        use super::prefs_list::ListHit;
        let over_pref = matches!(self.pref_hover, Some(PrefHit::Control(Key::Homepage | Key::ProfileName | Key::App(AppKey::Name)) | PrefHit::Search | PrefHit::List(ListHit::Search | ListHit::AddField)));
        if over_field || over_pref {
            WinCursor::Text
        } else {
            WinCursor::Arrow
        }
    }

    fn raw_message(&mut self, window: &mut MakoAppWindow, msg: u32, wparam: usize, lparam: isize) -> Option<isize> {
        if msg == crate::window_drop::DRAGGED_OVER {
            return self.dragged_over(window);
        }
        if let Some(answer) = self.caption_message(window, msg, wparam, lparam) {
            return Some(answer);
        }
        if self.lock_message(window, msg, wparam) {
            return Some(0);
        }
        if msg == super::together::TAB_HELD {
            return Some(self.tab_held_over(window));
        }
        if self.tooltip_message(window, msg, wparam, lparam) {
            return Some(0);
        }
        let mods = current_modifiers();
        if let Some(key) = self.alt_call(msg, wparam) {
            if let Some(key) = key {
                self.on_event(window, AppWindowEvent::KeyDown { vk: key, mods });
            }
            return Some(0);
        }
        if let Some(key) = super::tab_groups::alt_key(msg, wparam, lparam, mods) {
            if let Some(key) = key {
                self.on_event(window, AppWindowEvent::KeyDown { vk: key, mods });
            }
            return Some(0);
        }
        // The chrome keeps the mouse it is holding; Sonari's own pages are not the engine's.
        if self.chrome_state.is_capturing()
            || self.pressed.is_some()
            || self.adder.is_held()
            || self.responsive.holds()
            || self.drag.is_some()
            || self.fav_held.is_some()
            || self.ext_buttons.holds()
            || self.groups.held.is_some()
            || self.carry.holds()
            || self.privacy.report_open()
            || self.welcome.open()
            || self.translation.card.as_ref().is_some_and(|card| card.pressed.is_some())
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
        // AutoFill's and sign-in's panels are Sonari's, as far as they reach.
        if (0x0200..=0x020D).contains(&msg) && msg != 0x020A {
            let x = f32::from((lparam & 0xFFFF) as u16 as i16);
            let y = f32::from(((lparam >> 16) & 0xFFFF) as u16 as i16);
            if self.forms.panel_at(x, y) || self.identity.geom.as_ref().is_some_and(|g| g.panel.contains(x, y)) {
                return None;
            }
        }
        // A sheet covers the page: the wheel does not reach under it.
        if matches!(msg, 0x020A | 0x020E) && self.front_sheet().is_some() {
            return Some(0);
        }
        // The Favorites popover scrolls, and the Privacy Report's: the wheel over them is not the
        // page's (its point is on the screen).
        if msg == 0x020A
            && (self.fav_menu.is_some() || self.privacy.panel_open())
            && self.popover_panel.is_some()
        {
            let (left, top) = window.client_to_screen(0.0, 0.0);
            let x = f32::from((lparam & 0xFFFF) as u16 as i16) - left as f32;
            let y = f32::from(((lparam >> 16) & 0xFFFF) as u16 as i16) - top as f32;
            if self.is_covered(x, y) {
                return None;
            }
        }
        // A button pressed since: the menu it would open over is not wanted any more.
        if matches!(msg, 0x0201 | 0x0204 | 0x0207) {
            self.drop_waiting_menu();
        }
        // The popovers lie over the page: their mouse is Sonari's, and a click on the page
        // closes them.
        if self.popover_panel.is_some()
            && (0x0200..=0x020D).contains(&msg)
            && msg != 0x020A
        {
            let x = f32::from((lparam & 0xFFFF) as u16 as i16);
            let y = f32::from(((lparam >> 16) & 0xFFFF) as u16 as i16);
            if self.is_covered(x, y) {
                return None;
            }
            let hanging = self.downloads_open || self.site_panel.is_some() || self.translation.card.is_some() || self.fav_menu.is_some() || self.privacy.panel_open();
            if hanging && press_closes_popover(msg, self.on_popover_button(x, y)) {
                self.close_popovers();
                self.list_dirty = true;
                self.paint(window);
            }
        }
        if (0x0200..=0x020D).contains(&msg) && msg != 0x020A {
            self.page_pointer = (
                f32::from((lparam & 0xFFFF) as u16 as i16),
                f32::from(((lparam >> 16) & 0xFFFF) as u16 as i16),
            );
            self.pointer_told(window, self.page_pointer.0, self.page_pointer.1);
        }
        // An extension's floating popup goes with a click on the page beside it, as Chrome's does.
        // One on the window's own controls is `press`'s to answer.
        if matches!(msg, 0x0201 | 0x0204 | 0x0207)
            && self.layout.page.contains(self.page_pointer.0, self.page_pointer.1)
            && self.web.overlay().is_some_and(|popup| !popup.contains(self.page_pointer.0 as i32, self.page_pointer.1 as i32))
        {
            self.close_popup();
            self.paint(window);
        }
        // Ctrl and the wheel are the Reader's own zoom over a page being read.
        if msg == 0x020A && wparam & 0x0008 != 0 && self.reader_turned(window, (wparam >> 16) as u16 as i16) {
            self.paint(window);
            return Some(0);
        }
        let answer = self.web.mouse(msg, wparam, lparam)?;
        self.over_list = false;
        self.favorites_menu_hover(-1.0, -1.0);
        self.leave_field();
        self.responsive_left();
        self.bar_left();
        if self.hovered.is_some() || self.page_hover.is_some() {
            self.hovered = None;
            self.page_hover = None;
            self.mark_chrome();
        }
        self.lights_leave();
        if self.damage != Damage::Clean {
            self.paint(window);
        }
        self.settle_tooltip(window);
        Some(answer)
    }

    fn on_event(&mut self, window: &mut MakoAppWindow, event: AppWindowEvent) {
        // The windows share a thread, and a private one may have been put in another language.
        shell_core::set_active_language(self.lang);
        // Anything but these may change the tabs the groups are told of.
        if !matches!(event, AppWindowEvent::MouseMove { .. } | AppWindowEvent::AnimationTick | AppWindowEvent::PaintRequested | AppWindowEvent::Wheel { .. }) {
            self.group_list.wake();
        }
        // The Dock's glass takes a moment to start: it is there by the time the first panel comes.
        if matches!(event, AppWindowEvent::MouseMove { .. } | AppWindowEvent::KeyDown { .. }) && self.shared.menu_glass(None).is_none() {
            self.shared.menu_glass(window.ensure_dcomp_ctx().as_deref());
        }
        match event {
            AppWindowEvent::MouseMove { x, y, .. } => self.pointer_told(window, x, y),
            AppWindowEvent::KeyDown { vk, .. } if !is_modifier(vk) => self.rest_pointer(),
            AppWindowEvent::Char(_) => self.rest_pointer(),
            _ => {}
        }
        match event {
            AppWindowEvent::WorkerWake => {
                self.tooltips_told();
                self.write_turned(window);
                self.take_notes(window);
            }
            AppWindowEvent::AnimationTick => self.step(Instant::now()),
            AppWindowEvent::PaintRequested => self.damage.mark(Damage::Full),
            AppWindowEvent::Minimized => {
                self.minimized = true;
                self.web.set_bounds(self.layout.page_bounds(), self.scale, false, false);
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
                self.chrome_state.on_maximized_changed(maximized);
                self.minimized = window.is_minimized();
                if width > 0 && height > 0 {
                    self.width = width;
                    self.height = height;
                    if self.scale != dpi_scale {
                        self.scale = dpi_scale;
                        // Their pictures are as sharp as the display.
                        self.read_extension_buttons();
                    }
                    self.relayout();
                }
            }
            AppWindowEvent::MoveFinished => {
                self.persist(window);
                self.web.window_moved();
            }
            AppWindowEvent::FocusChanged(active) => {
                self.active = active;
                self.lock_left(window, active);
                if !active {
                    self.close_picks();
                    self.commit_field(window);
                    self.arrange_lost();
                    self.end_writing(window);
                    self.end_naming(true);
                    self.drop_group();
                    if self.front.lost() {
                        self.put_away();
                        self.stop_calls();
                    }
                }
                // With its own menu open the window looks as it did, for it is not left.
                if self.chrome_state.on_focus_changed(active || !self.front.lost()) {
                    self.chrome_anim.sync_targets(&self.chrome_state);
                }
                if active {
                    // Another window may have changed Favorites while this one was behind.
                    self.sync_library();
                    if self.downloads_open || self.surface() == Surface::Downloads {
                        self.look_for_downloads();
                    }
                    self.sync_pages();
                }
                if active && !self.private {
                    self.group_list.used(window.hwnd());
                }
                let elsewhere = self.groups.focused || self.groups.ring.is_some() || self.privacy.report_open() || self.translation.card.is_some();
                if active && !elsewhere && !self.field_focused && self.pref_field.is_none() && !self.downloads_open {
                    // The page had the keyboard when the window went to the back, or what is asked
                    // over it.
                    self.focus_page(window);
                    self.take_sheet_focus(window);
                }
                if !active {
                    self.pressed = None;
                    self.drag = None;
                    self.drop_nothing();
                    self.drop_extension();
                    self.carry.let_go();
                    self.lights_leave();
                    self.save_library();
                }
                if self.groups.focused {
                    self.damage.mark(Damage::Full);
                }
                self.mark_chrome();
            }
            AppWindowEvent::SystemThemeChanged(os_dark) => {
                self.os_dark = os_dark;
                self.wear_look(window);
            }
            AppWindowEvent::MouseMove { x, y, mods } => {
                if self.responsive.holds() {
                    self.responsive_hover(x, y, mods);
                } else if self.arrange_holds() {
                    self.arrange_hover(x, y);
                } else if self.write_choosing() {
                    self.write_at(x, y, true);
                } else if self.drag_group(window, x, y) {
                    // Where it would go shows.
                } else if self.carry_moved(window, x, y) {
                    // It goes on as a drag of Windows' own.
                } else if self.drag_extension(window, x, y) {
                    // A button goes with the pointer.
                } else if self.drag.is_some() {
                    self.drag_to(window, x, y);
                } else if !self.drag_favorite(x, y) {
                    if self.chrome_state.on_pointer_move(&self.layout.lights, x, y) {
                        self.chrome_anim.sync_targets(&self.chrome_state);
                        self.mark_chrome();
                    }
                    self.hover(x, y);
                }
            }
            AppWindowEvent::MouseLeave => {
                self.picks_hover(-1.0, -1.0);
                self.privacy_hover(-1.0, -1.0);
                self.translate_hover(-1.0, -1.0);
                self.leave_field();
                self.responsive_left();
                self.welcome_hover(-1.0, -1.0);
                self.private_look(None);
                self.lens_at(None);
                self.close_card();
                self.bar_left();
                self.arrange_leave();
                self.over_list = false;
                self.favorites_menu_hover(-1.0, -1.0);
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
                    self.animate_next = true;
                    self.relayout();
                }
                self.adder.let_go();
                self.translate_let_go();
                self.responsive_lost(window);
                self.drop_group();
                self.drop_nothing();
                self.drop_extension();
                self.carry.let_go();
                self.arrange_lost();
                self.write_release();
                self.welcome.let_go();
                if let Some(menu) = self.fav_menu.as_mut() {
                    menu.pressed = None;
                }
                self.hide_ghost();
                self.close_card();
                self.lights_leave();
            }
            // A locked window has its Marbles, and what unlocks it.
            AppWindowEvent::MouseDown { button: 1..=4, .. } | AppWindowEvent::Wheel { .. } | AppWindowEvent::Char(_) if self.is_locked() => {}
            AppWindowEvent::KeyDown { vk: key, mods } if self.is_locked() => self.locked_key(window, key, mods),
            AppWindowEvent::MouseDown { x, y, button: 0, .. } | AppWindowEvent::DoubleClick { x, y, .. }
                if self.is_locked() && self.layout.lights.hit_button(x, y).is_none() =>
            {
                self.locked_press(window, x, y);
            }
            AppWindowEvent::MouseDown { x, y, button: 0, mods } => self.press(window, x, y, mods, false),
            // Under the report nothing answers but the report, and under the welcome screen but it.
            AppWindowEvent::MouseDown { button: side @ 3..=4, .. } if self.welcome.open() => self.welcome_side(side == 4),
            AppWindowEvent::MouseDown { button: 1..=4, .. } if self.privacy.report_open() || self.welcome.open() => {}
            AppWindowEvent::MouseDown { x, y, button: 1, .. } => self.context_menu(window, x, y),
            AppWindowEvent::MouseDown { button: 2, x, y, mods } => self.middle_press(window, x, y, mods),
            AppWindowEvent::MouseDown { button: 3, .. } => self.run(window, super::Command::Back),
            AppWindowEvent::MouseDown { button: 4, .. } => self.run(window, super::Command::Forward),
            AppWindowEvent::MouseDown { .. } => {}
            AppWindowEvent::MouseUp { x, y, button: 0, .. } => self.release(window, x, y),
            AppWindowEvent::MouseUp { .. } => {}
            AppWindowEvent::DoubleClick { x, y, mods } => self.press(window, x, y, mods, true),
            // Sideways, or with Shift as on the Mac, over tabs that do not all fit.
            AppWindowEvent::Wheel { x, y, delta_x, delta_y, mods } => {
                let along = if mods.shift { -delta_y } else { delta_x };
                if !self.wheeled((x, y), along, |app| app.scroll_bar(x, y, along)) {
                    self.wheeled((x, y), delta_y, |app| app.scroll(x, y, delta_y));
                }
            }
            AppWindowEvent::KeyDown { vk: key, mods } => self.key(window, key, mods),
            AppWindowEvent::Char(_) if self.picks.is_open() => {}
            AppWindowEvent::Char(_) if self.privacy.report_open() || self.privacy.panel_open() || self.translation.card.is_some() => {}
            AppWindowEvent::Char(_) if self.welcome.open() && self.front_sheet().is_none() => {}
            AppWindowEvent::Char(ch) => {
                if self.naming_char(ch) {
                    // Written in the group's name.
                } else if self.front_sheet().is_none() && (self.arrange_char(ch) || self.write_char(window, ch)) {
                    // Written on the panel, or on a widget.
                } else if !self.field_focused && self.front_sheet().is_none() && (self.find_char(ch) || self.responsive_char(ch)) {
                    // Typed into the search, or as a side of the viewport.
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
                } else if let Some((_, field)) = self.pref_field.as_mut() {
                    if field.char(ch) == FieldEvent::Edited {
                        self.damage.mark(Damage::Full);
                    }
                } else if self.field_focused && self.field.char(ch) == FieldEvent::Edited {
                    self.typed();
                    self.mark_chrome();
                }
            }
            AppWindowEvent::CloseRequested if self.stays_for_files(window) => {}
            AppWindowEvent::CloseRequested | AppWindowEvent::SmokeTimeout => {
                self.leave(window);
                return;
            }
            AppWindowEvent::WallpaperChanged
            | AppWindowEvent::ExternalDrop(_)
            | AppWindowEvent::KeyUp { .. }
            | AppWindowEvent::SystemMotionChanged(_) => {}
        }
        self.keep_full_screen(window);
        self.paint(window);
        self.settle_tooltip(window);
    }

    fn take_deferred_modal(&mut self, window: &mut MakoAppWindow) -> Option<ModalTask> {
        if self.carry_done() {
            self.paint(window);
        }
        if let Some(task) = self.carry_modal(window.hwnd()) {
            return Some(task);
        }
        if let Some(folder) = self.folder_chosen.take() {
            if let Some(folder) = folder {
                self.prefs.settings.download_folder = folder;
                self.prefs.settings.downloads_ask = false;
                self.settings_changed(window);
            }
            self.paint(window);
        }
        if let Some(chosen) = self.import_chosen.take() {
            if let Some((file, path)) = chosen {
                self.import_file(file, &path);
            }
            self.paint(window);
        }
        if let Some(path) = self.export_chosen.take() {
            if let Some(path) = path {
                self.export_favorites(&path);
            }
            self.paint(window);
        }
        self.ask_export(window);
        self.inspector_saves(window);
        if let Some(file) = self.pending_import.take() {
            let chosen = self.import_chosen.clone();
            let name = match file {
                File::Bookmarks => self.strings().import_file,
                File::Passwords => self.strings().import_passwords,
            };
            super::dialogs::ask(window.hwnd(), window.wake_handle(), move |owner| {
                chosen.set(super::dialogs::open_file(owner, name, file.spec()).map(|path| (file, path)));
            });
        }
        if let Some((pick, chosen)) = self.picked.take() {
            if let Some(path) = chosen {
                match pick {
                    super::extensions_ui::Pick::Package => self.add_extension(super::extensions::Job::Package(path.into())),
                    super::extensions_ui::Pick::Folder => self.add_extension(super::extensions::Job::Folder(path.into())),
                    super::extensions_ui::Pick::StartPicture => self.start_picture_chosen(window, &path),
                    super::extensions_ui::Pick::AppIcon => self.app_icon_chosen(&path),
                    super::extensions_ui::Pick::StyleSheet => {
                        self.prefs.settings.style_sheet = path;
                        self.settings_changed(window);
                    }
                    _ => self.start_picked(window, pick, path),
                }
            }
            self.paint(window);
        }
        if let Some(pick) = self.pending_pick.take() {
            let picked = self.picked.clone();
            let name = self.strings().ext_package;
            let t = self.strings();
            let (picture, page, sheet, icon) = (t.start_bg_picture, t.page_import, t.style_sheet, t.app_choose_icon);
            let folder = self.settings().download_folder.clone();
            let folder = if folder.is_empty() { std::env::var("USERPROFILE").unwrap_or_default() } else { folder };
            let suggested = std::path::Path::new(&folder).join(t.page_export_name).to_string_lossy().into_owned();
            super::dialogs::ask(window.hwnd(), window.wake_handle(), move |owner| {
                let chosen = match pick {
                    super::extensions_ui::Pick::Package => super::dialogs::open_file(owner, name, "*.crx;*.zip"),
                    super::extensions_ui::Pick::Folder => super::dialogs::pick_folder(owner),
                    super::extensions_ui::Pick::Pictures => super::dialogs::pick_folder(owner),
                    super::extensions_ui::Pick::SavePage => super::dialogs::save_file(owner, &suggested),
                    super::extensions_ui::Pick::OpenPage => super::dialogs::open_file(owner, page, "*.json"),
                    super::extensions_ui::Pick::StyleSheet => super::dialogs::open_file(owner, sheet, "*.css"),
                    super::extensions_ui::Pick::AppIcon => super::dialogs::open_file(owner, icon.trim_end_matches(['…', '\u{a0}', ' ']), "*.png;*.ico;*.icns;*.jpg;*.jpeg;*.webp;*.bmp;*.gif;*.heic;*.tif;*.tiff"),
                    super::extensions_ui::Pick::StartPicture | super::extensions_ui::Pick::PagePicture | super::extensions_ui::Pick::Photo => {
                        super::dialogs::open_file(owner, picture, "*.jpg;*.jpeg;*.png;*.bmp;*.gif;*.webp;*.heic;*.jxr;*.tif;*.tiff")
                    }
                };
                picked.set((pick, chosen));
            });
        }
        if std::mem::take(&mut self.pending_folder) {
            let chosen = self.folder_chosen.clone();
            super::dialogs::ask(window.hwnd(), window.wake_handle(), move |owner| chosen.set(super::dialogs::pick_folder(owner)));
        }
        if let Some(outcome) = self.chosen.take() {
            // Left from the menu, the page has the keyboard again as the window comes back: given
            // to it now, Windows would tell the window that it is in front.
            let left = self.front.menu_closed(self.active);
            if left && self.chrome_state.on_focus_changed(false) {
                self.chrome_anim.sync_targets(&self.chrome_state);
            }
            self.groups.menu = None;
            self.groups.menu_line = None;
            self.group_list.wake();
            if let Some(tab) = self.select_menu.take() {
                let picked = match &outcome {
                    Some(Action::PickOption(index)) => *index,
                    _ => -1,
                };
                self.web.post_json(tab, &serde_json::json!({"sonari": "sel", "k": "pick", "i": picked}).to_string());
                if !left {
                    self.focus_asker(window, tab);
                }
            }
            self.inspector_menu_ends(outcome.as_ref());
            if let Some(request) = self.page_menu.take() {
                let savable = std::mem::take(&mut self.savable);
                let answer = match &outcome {
                    Some(Action::PageCommand(command)) => {
                        // A file chosen here is not asked about when it comes.
                        let file = savable.into_iter().find(|(n, _)| n == command);
                        if let (Some((_, url)), Some(tab)) = (file, self.tabs.active_id()) {
                            self.saving = Some((tab, url));
                        }
                        Answer::Command(*command)
                    }
                    _ => Answer::Cancel,
                };
                let asker = self.web.asking(request);
                self.web.answer(request, answer);
                if !left {
                    self.focus_asker(window, asker.unwrap_or_default());
                }
            }
            if let Some(action) = outcome {
                self.act(window, action);
            }
            if left {
                self.put_away();
            }
            self.hovered = None;
            self.damage.mark(Damage::Full);
            self.paint(window);
        }
        let menu = self.pending_menu.take()?;
        // One over another window takes nothing from this one.
        if !menu.elsewhere.is_some_and(|elsewhere| elsewhere.apart) {
            self.front.menu_opens();
        }
        window.release_pointer();
        let (anchor, monitor_rect, scale) = match menu.elsewhere {
            Some(elsewhere) => (elsewhere.anchor, elsewhere.display, elsewhere.scale),
            None => (window.client_to_screen(menu.anchor.0, menu.anchor.1), window.monitor_rect(), self.scale),
        };
        let dark = self.dark();
        let theme = menus::theme(self.appearance, dark);
        let dcomp = window.ensure_dcomp_ctx();
        let glass = self.shared.menu_glass(dcomp.as_deref());
        let chosen = Rc::clone(&self.chosen);
        let lost_front = self.front.told_by_menu();
        Some(Box::new(move || {
            // Windows' own blur only if the Dock's glass is not there by now.
            let glass = glass.as_ref().and_then(wait_for_menu_capture);
            let outcome = show_glass_menu_with_scrub(
                anchor,
                monitor_rect,
                menu.placement,
                &theme,
                scale,
                &menu.entries,
                GlassBackdropContext {
                    dcomp_ctx: dcomp.as_deref(),
                    capture_source: glass.as_ref(),
                    dock_material: true,
                    ..Default::default()
                },
                &[],
                None,
                false,
            );
            lost_front.set(outcome == GlassMenuOutcome::LostFront);
            chosen.set(Some(match outcome {
                GlassMenuOutcome::Selected(id) => menu.resolve(id),
                _ => None,
            }));
            Some(Box::new(|win, handler| {
                let _ = handler.take_deferred_modal(win);
            }))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Over a page of the web the popover was closed as the button went down, and the button,
    /// let go, opened it again: a second click never closed it.
    #[test]
    fn the_button_a_popover_hangs_from_closes_it_itself() {
        const LEFT: u32 = 0x0201;
        const RIGHT: u32 = 0x0204;
        const MIDDLE: u32 = 0x0207;
        assert!(!press_closes_popover(LEFT, true));
        // Anywhere else, and the other buttons anywhere, it goes at once.
        assert!([LEFT, RIGHT, MIDDLE].into_iter().all(|msg| press_closes_popover(msg, false)));
        assert!([RIGHT, MIDDLE].into_iter().all(|msg| press_closes_popover(msg, true)));
        // Moving, letting go and the wheel leave it.
        assert!([0x0200, 0x0202, 0x0205, 0x020A].into_iter().all(|msg| !press_closes_popover(msg, false)));
    }

    /// Once the History's search had been typed in, the address field of every tab was dead: what
    /// was typed, chosen and copied in it went to that search, out of sight.
    #[test]
    fn the_search_of_a_page_never_takes_the_keys_of_the_address_field_or_of_another_page() {
        let searched = [Surface::Settings, Surface::Downloads, Surface::History, Surface::Favorites];
        for page in searched {
            assert_eq!(searched_page(page, false), Some(page));
            assert_eq!(searched_page(page, true), None, "the address field has the keyboard");
        }
        for front in [Surface::Web, Surface::Start, Surface::Private, Surface::Overview, Surface::Error] {
            assert!(searched_page(front, false).is_none() && searched_page(front, true).is_none());
        }
    }
}
