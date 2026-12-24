//! What the window does for the site panel: opening it from the lock, its clicks and keys, the
//! permissions it changes and the data it clears.

use mako_ui::canvas::Canvas;
use mako_ui::geom::RectF;
use shell_core::i18n::sonari_strings_in;
use shell_core::sonari::settings::{Permission, PermissionKind, site_key};
use shell_core::sonari::{is_own_page, is_secure};
use shell_ui::{AnchorPlacement, GlassMenuIcon};

use super::menus::{self, Action};
use super::prefs::Pane;
use super::prefs_places::Place;
use super::site_panel::{self, CHOICES, Part, Pens, SitePanel};
use super::{Command, Damage, SonariApp, Surface, command_for};
use crate::app_window::{MakoAppWindow, WinModifiers, vk};

impl SonariApp {
    /// The lock was clicked: the panel opens for the page in front, or closes.
    pub(super) fn toggle_site_panel(&mut self, window: &mut MakoAppWindow) {
        if self.site_panel.is_some() {
            self.close_site_panel();
            return self.focus_page(window);
        }
        let Some(tab) = self.tabs.active().filter(|t| !is_own_page(&t.url) && t.url.starts_with("http")) else {
            return;
        };
        let (id, url) = (tab.id, tab.url.clone());
        self.downloads_open = false;
        self.site_panel = Some(SitePanel {
            tab: id,
            site: site_key(&url).unwrap_or_else(|| url.clone()),
            secure: is_secure(&url),
            url: url.clone(),
            cookies: None,
            expanded: false,
            hover: None,
            focus: None,
            scroll: 0.0,
            said: None,
            reads: (!self.private).then(|| self.settings().reader_for(&url)),
            flip: Default::default(),
        });
        self.rest_pointer();
        self.web.count_cookies(id, &url);
        // Its keys are the panel's while it is open, and not the page's.
        self.blur_address();
        window.take_keyboard_focus();
        self.list_dirty = true;
        self.mark_chrome();
    }

    pub(super) fn close_site_panel(&mut self) {
        if self.site_panel.take().is_some() {
            self.site_geom = None;
            self.list_dirty = true;
            self.mark_chrome();
        }
    }

    /// What the page in front asked for.
    fn asked_here(&self) -> Vec<PermissionKind> {
        self.site_panel
            .as_ref()
            .and_then(|p| self.asked.get(&p.tab))
            .cloned()
            .unwrap_or_default()
    }

    /// Whether `(x, y)` is on the lock or on a permission's own mark in the address field: the
    /// panel hangs from any of them.
    pub(super) fn on_site_chips(&self, x: f32, y: f32) -> bool {
        self.scene.site_chip.iter().chain(&self.scene.permit_chips).any(|r| r.contains(x, y))
    }

    /// A press while the panel is open. True when it was on the panel (or closed it).
    pub(super) fn site_press(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) -> bool {
        let Some(geom) = self.site_geom.clone() else {
            return false;
        };
        if !geom.contains(x, y) {
            // A click anywhere else closes it, as a popover; one on what opens it does no more.
            let on_chip = self.on_site_chips(x, y);
            self.close_site_panel();
            if on_chip {
                self.focus_page(window);
            }
            return on_chip;
        }
        let scroll = self.site_panel.as_ref().map_or(0.0, |p| p.scroll);
        if let Some(part) = geom.part_at(x, y, scroll) {
            // The keyboard goes on from what was clicked, with no ring round it.
            if let Some(panel) = self.site_panel.as_mut() {
                panel.focus = None;
            }
            self.activate_site(window, part);
        }
        true
    }

    /// Does what `part` of the panel is for.
    fn activate_site(&mut self, window: &mut MakoAppWindow, part: Part) {
        let Some(panel) = self.site_panel.as_ref() else {
            return;
        };
        let (url, tab) = (panel.url.clone(), panel.tab);
        match part {
            Part::Choice(kind) => self.open_choices(kind),
            Part::Reader => {
                let (now, still) = (self.settings().reader_for(&url), self.reduced_motion());
                self.prefs.settings.read_site(&url, !now);
                if let Some(panel) = self.site_panel.as_mut() {
                    panel.reads = Some(!now);
                    panel.flip.set_reduced_motion(still);
                    panel.flip.begin((), now);
                }
                self.settings_changed(window);
            }
            Part::ShowAll => {
                if let Some(panel) = self.site_panel.as_mut() {
                    panel.expanded = !panel.expanded;
                }
            }
            Part::Clear => self.web.clear_site_data(tab, &url),
            Part::Reset => {
                self.prefs.settings.edit_site(&url, |site| {
                    for kind in PermissionKind::ALL {
                        site.set_permission(kind, None);
                    }
                    // And the apps it was let open without asking.
                    site.apps.clear();
                });
                self.settings_changed(window);
            }
            Part::AllSettings => {
                let site = self.site_panel.as_ref().and_then(|p| site_key(&p.url));
                self.close_site_panel();
                self.open_settings_at(window, Some(site.map_or(Place::of(Pane::Websites), Place::Site)));
            }
        }
        self.list_dirty = true;
        self.mark_chrome();
    }

    /// The choices there are for `kind`, under the one the site has.
    fn open_choices(&mut self, kind: PermissionKind) {
        let Some((geom, panel)) = self.site_geom.as_ref().zip(self.site_panel.as_ref()) else {
            return;
        };
        let Some(at) = geom.choices_at(kind, panel.scroll, self.scale) else {
            return;
        };
        let now = self.settings().permission_for(&panel.url, kind);
        let t = sonari_strings_in(self.lang);
        let mut menu = menus::Builder::default();
        for choice in CHOICES {
            menu.item_with(site_panel::choice_label(t, choice), GlassMenuIcon::None, None, Action::SitePermission(kind, choice), choice == now, true);
        }
        self.pending_menu = Some(menu.pending(at, AnchorPlacement::BelowRight));
    }

    /// The site of the panel may do `value` of `kind` from now on.
    pub(super) fn permit_site(&mut self, window: &mut MakoAppWindow, kind: PermissionKind, value: Permission) {
        let Some(url) = self.site_panel.as_ref().map(|p| p.url.clone()) else {
            return;
        };
        let default = self.prefs.settings.default_permission(kind);
        let own = (value != default).then_some(value);
        self.prefs.settings.edit_site(&url, |site| site.set_permission(kind, own));
        self.settings_changed(window);
        self.list_dirty = true;
        self.mark_chrome();
    }

    /// A key while the panel is open. True when it was its.
    pub(super) fn site_key(&mut self, window: &mut MakoAppWindow, key: u16, mods: WinModifiers) -> bool {
        let Some((geom, panel)) = self.site_geom.as_ref().zip(self.site_panel.as_mut()) else {
            return false;
        };
        match command_for(key, mods) {
            Some(Command::ZoomIn | Command::ZoomOut | Command::ActualSize) => return false,
            Some(_) => {
                self.close_site_panel();
                return false;
            }
            None => {}
        }
        // It goes on from where the mouse is.
        let from = panel.focus.or(panel.hover);
        let to = match key {
            vk::TAB => geom.beside(from, if mods.shift { -1 } else { 1 }),
            vk::DOWN => geom.beside(from, 1),
            vk::UP => geom.beside(from, -1),
            vk::HOME => geom.beside(None, 1),
            vk::END => geom.beside(None, -1),
            vk::ESCAPE => {
                self.close_site_panel();
                self.focus_page(window);
                return true;
            }
            vk::ENTER | vk::SPACE => {
                if let Some(part) = from {
                    self.activate_site(window, part);
                }
                return true;
            }
            _ => None,
        };
        if let Some(to) = to {
            panel.focus = Some(to);
            panel.hover = None;
            panel.scroll = geom.reveal(to, panel.scroll);
            self.list_dirty = true;
        }
        true
    }

    /// Scrolls the panel under `(x, y)` by `by`. True when it was its.
    pub(super) fn site_wheel(&mut self, x: f32, y: f32, by: f32) -> bool {
        let Some((geom, panel)) = self.site_geom.as_ref().zip(self.site_panel.as_mut()).filter(|(g, _)| g.contains(x, y)) else {
            return false;
        };
        panel.scroll = (panel.scroll + by).clamp(0.0, geom.most_scroll);
        self.list_dirty = true;
        self.site_hover(x, y);
        true
    }

    pub(super) fn site_hover(&mut self, x: f32, y: f32) {
        let scroll = self.site_panel.as_ref().map_or(0.0, |p| p.scroll);
        let part = self.site_geom.as_ref().and_then(|g| g.part_at(x, y, scroll));
        if let Some(panel) = self.site_panel.as_mut() {
            let part = self.pointer_rest.choose(part, panel.hover);
            self.list_dirty |= std::mem::replace(&mut panel.hover, part) != part;
        }
    }

    /// The site's cookies were counted, or cleared (then its page loads again without them).
    pub(super) fn site_counted(&mut self, id: u64, count: usize) {
        if let Some(panel) = self.site_panel.as_mut().filter(|p| p.tab == id) {
            panel.cookies = Some(count);
            self.list_dirty = true;
            self.mark_chrome();
        }
    }

    pub(super) fn site_cleared(&mut self, id: u64) {
        let said = sonari_strings_in(self.lang).site_cleared;
        if let Some(panel) = self.site_panel.as_mut().filter(|p| p.tab == id) {
            panel.said = Some(said);
            panel.cookies = Some(0);
        }
        self.web.reload(id);
        self.list_dirty = true;
        self.mark_chrome();
    }

    /// Draws the panel in the layer over the page. False when it is not open.
    pub(super) fn show_site_panel(&mut self) -> bool {
        let front = self.tabs.active_id();
        let open = self.surface() == Surface::Web && self.site_panel.as_ref().is_some_and(|p| Some(p.tab) == front);
        if !open {
            self.site_panel = None;
            self.site_geom = None;
            return false;
        }
        let t = sonari_strings_in(self.lang);
        let asked = self.asked_here();
        let palette = self.tokens_on(self.top_layer.as_ref());
        let (s, room) = (self.scale, (self.layout.width, self.height as f32));
        let Some(panel) = self.site_panel.as_mut() else {
            return false;
        };
        let settings = &self.prefs.settings;
        let geom = site_panel::geometry(&mut self.scene.text, t, panel, settings, &asked, self.layout.address, room, s);
        // The window may have grown, or the panel become shorter.
        panel.scroll = panel.scroll.clamp(0.0, geom.most_scroll);
        let (w, h) = (geom.layer.width as usize, geom.layer.height as usize);
        self.list_pixels.clear();
        self.list_pixels.resize(w * h, 0);
        {
            let mut canvas = Canvas::new(&mut self.list_pixels, w, h);
            let mut pens = Pens { text: &mut self.scene.text, symbols: &mut self.scene.symbols, palette: &palette, glass: self.appearance.glass };
            site_panel::draw(&mut canvas, &mut pens, t, panel, &geom, settings, &asked, s);
            let icon = RectF::new(geom.icon.x, geom.icon.y - panel.scroll, geom.icon.width, geom.icon.height);
            self.scene.draw_site_icon(&mut canvas.with_clip(site_panel::inside(&geom, s)), icon, &panel.url, &panel.site, &self.site_icons, &palette);
        }
        if let Some(layer) = self.top_layer.as_mut() {
            let glass = super::glass::panel_glass(
                RectF::new(geom.layer.x + geom.panel.x, geom.layer.y + geom.panel.y, geom.panel.width, geom.panel.height),
                geom.layer,
                super::menu_look::radii(self.scale).0,
            );
            let _ = layer.show_panel(geom.layer.x as i32, geom.layer.y as i32, w as u32, h as u32, &self.list_pixels, Some(glass));
        }
        self.list = None;
        self.popover_panel = Some(geom.layer);
        self.site_geom = Some(geom);
        self.damage.mark(Damage::Clean);
        true
    }
}
