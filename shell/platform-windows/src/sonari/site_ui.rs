//! What the window does for the site panel: opening it from the lock, its clicks and keys, the
//! permissions it changes and the data it clears.

use mako_ui::canvas::Canvas;
use shell_core::i18n::sonari_strings_in;
use shell_core::sonari::settings::{PermissionKind, site_key};
use shell_core::sonari::{is_own_page, is_secure};

use super::prefs::Pane;
use super::site_panel::{self, Part, SitePanel};
use super::{Damage, SonariApp, Surface, tokens};
use crate::app_window::MakoAppWindow;

impl SonariApp {
    /// The lock was clicked: the panel opens for the page in front, or closes.
    pub(super) fn toggle_site_panel(&mut self) {
        if self.site_panel.take().is_some() {
            self.list_dirty = true;
            self.mark_chrome();
            return;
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
            said: None,
        });
        self.web.count_cookies(id, &url);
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

    /// A press while the panel is open. True when it was on the panel (or closed it).
    pub(super) fn site_press(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) -> bool {
        let Some(geom) = self.site_geom.clone() else {
            return false;
        };
        if !geom.contains(x, y) {
            // A click anywhere else closes it, as a popover; the lock's own click toggles.
            let on_lock = self.scene.site_chip.is_some_and(|r| r.contains(x, y));
            self.close_site_panel();
            return on_lock;
        }
        let Some(panel) = self.site_panel.as_ref() else {
            return true;
        };
        let (url, tab) = (panel.url.clone(), panel.tab);
        match geom.part_at(x, y) {
            Some(Part::Choice(kind, value)) => {
                let default = self.prefs.settings.default_permission(kind);
                let own = (value != default).then_some(value);
                self.prefs.settings.edit_site(&url, |site| site.set_permission(kind, own));
                self.settings_changed(window);
            }
            Some(Part::ShowAll) => {
                if let Some(panel) = self.site_panel.as_mut() {
                    panel.expanded = true;
                }
            }
            Some(Part::Clear) => self.web.clear_site_data(tab, &url),
            Some(Part::Reset) => {
                self.prefs.settings.edit_site(&url, |site| {
                    for kind in PermissionKind::ALL {
                        site.set_permission(kind, None);
                    }
                });
                self.settings_changed(window);
            }
            Some(Part::AllSettings) => {
                self.close_site_panel();
                self.open_settings(window, Pane::Websites);
            }
            None => {}
        }
        self.list_dirty = true;
        self.mark_chrome();
        true
    }

    pub(super) fn site_hover(&mut self, x: f32, y: f32) {
        let part = self.site_geom.as_ref().and_then(|g| g.part_at(x, y));
        if let Some(panel) = self.site_panel.as_mut()
            && panel.hover != part
        {
            panel.hover = part;
            self.list_dirty = true;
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
        let dark = self.dark();
        let palette = tokens(&self.appearance, dark);
        let Some(panel) = self.site_panel.as_ref() else {
            return false;
        };
        let geom = site_panel::geometry(&mut self.scene.text, t, panel, &asked, self.layout.address, self.layout.width, self.scale);
        let (w, h) = (geom.layer.width as usize, geom.layer.height as usize);
        self.list_pixels.clear();
        self.list_pixels.resize(w * h, 0);
        {
            let mut canvas = Canvas::new(&mut self.list_pixels, w, h);
            site_panel::draw(&mut canvas, &mut self.scene.text, t, panel, &geom, &self.prefs.settings, &asked, &palette, self.scale);
        }
        if let Some(layer) = self.top_layer.as_mut() {
            let glass = super::glass::panel_glass(
                mako_ui::geom::RectF::new(geom.layer.x + geom.panel.x, geom.layer.y + geom.panel.y, geom.panel.width, geom.panel.height),
                geom.layer,
                (16.0 * self.scale).round(),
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
