//! The extensions' corner: the toolbar button at the right, its popover listing each extension
//! with its own icon, and the extension's popup floating under it, as Chrome shows it. The
//! popover is one of Mako's menus: its rows, its pill sliding under the pointer, its glass.

use std::collections::HashMap;

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::text::FontFace;
use mako_ui::tokens::{ThemeTokens, Typography};
use shell_core::{IconBitmap, SonariStrings};

use super::extensions;
use super::menu_look::{self, HEADING, Pill, ROW, SEPARATOR};
use super::scene::Scene;
use super::web::{Bounds, ExtensionInfo};
use super::{SonariApp, tokens};

const WIDTH: f32 = 288.0;
const SHADOW: f32 = 44.0;
/// The popup's room before its page says its own size.
const POPUP: (f32, f32) = (360.0, 480.0);

/// The corner while it is open.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Corner {
    pub hover: Option<Part>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    Row(usize),
    Manage,
    Store,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Geom {
    /// The layer, in the window; the rest in the layer.
    pub layer: RectF,
    pub panel: RectF,
    title: RectF,
    rows: Vec<RectF>,
    /// The line saying there is none yet.
    empty: Option<RectF>,
    rule: f32,
    manage: RectF,
    store: RectF,
}

impl Geom {
    pub(super) fn part_at(&self, x: f32, y: f32) -> Option<Part> {
        let (x, y) = (x - self.layer.x, y - self.layer.y);
        if let Some(n) = self.rows.iter().position(|r| r.contains(x, y)) {
            return Some(Part::Row(n));
        }
        if self.manage.contains(x, y) {
            return Some(Part::Manage);
        }
        self.store.contains(x, y).then_some(Part::Store)
    }

    pub(super) fn contains(&self, x: f32, y: f32) -> bool {
        self.panel.contains(x - self.layer.x, y - self.layer.y)
    }

    /// Where a part is, in the layer.
    pub(super) fn rect(&self, part: Part) -> Option<RectF> {
        match part {
            Part::Row(n) => self.rows.get(n).copied(),
            Part::Manage => Some(self.manage),
            Part::Store => Some(self.store),
        }
    }
}

/// Lays the corner out under `button`, right-aligned to it, in a window `width` wide.
pub(super) fn geometry(count: usize, button: RectF, width: f32, s: f32) -> Geom {
    let w = (WIDTH * s).round();
    let (_, inset, _) = menu_look::radii(s);
    let row = (ROW * s).round();
    let shadow = (SHADOW * s).round();
    let line = |y: f32| RectF::new(inset, y, w - inset * 2.0, row);
    let mut y = inset;
    let title = RectF::new(inset, y, w - inset * 2.0, (HEADING * s).round());
    y = title.bottom();
    let rows: Vec<RectF> = (0..count).map(|n| line(y + row * n as f32)).collect();
    y += row * count as f32;
    let empty = (count == 0).then(|| {
        let r = line(y);
        y = r.bottom();
        r
    });
    let gap = (SEPARATOR * s).round();
    let rule = (y + gap * 0.5).round();
    y += gap;
    let manage = line(y);
    let store = line(manage.bottom());
    let h = store.bottom() + inset;
    let right = button.right().min(width - 8.0 * s);
    let layer = RectF::new(right - w - shadow, button.bottom() + (6.0 * s).round() - shadow * 0.5, w + shadow * 2.0, h + shadow * 1.5);
    let at = |r: RectF| RectF::new(r.x + shadow, r.y + shadow * 0.5, r.width, r.height);
    Geom {
        layer,
        panel: at(RectF::new(0.0, 0.0, w, h)),
        title: at(title),
        rows: rows.into_iter().map(at).collect(),
        empty: empty.map(at),
        rule: rule + shadow * 0.5,
        manage: at(manage),
        store: at(store),
    }
}

/// What the line of an extension says at its end: its version, or that it is off.
fn detail(ext: &ExtensionInfo, t: &SonariStrings) -> String {
    if ext.enabled {
        extensions::folder_of(&ext.id)
            .and_then(|f| extensions::read_manifest(&f))
            .map(|m| m.version)
            .unwrap_or_default()
    } else {
        t.ext_off.to_string()
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    canvas: &mut Canvas<'_>,
    scene: &mut Scene,
    t: &SonariStrings,
    geom: &Geom,
    list: &[ExtensionInfo],
    icons: &HashMap<String, IconBitmap>,
    pill: &Pill,
    palette: &ThemeTokens,
    s: f32,
) {
    let dark = palette.dark;
    let (radius, _, pill_radius) = menu_look::radii(s);
    super::glass::panel_shadow(canvas, geom.panel, radius, dark, s);
    canvas.fill_rounded_rect(geom.panel, radius, super::glass::popover_fill(dark));
    canvas.stroke_rounded_rect_specular(geom.panel, radius, palette.panel_rim, palette.panel_rim_low);
    pill.draw(canvas, pill_radius, palette.blue);
    let ink = palette.primary;
    let body = (Typography::BODY * s).round();
    let small = (Typography::FOOTNOTE * s).round();
    let pad = (10.0 * s).round();
    let side = (16.0 * s).round();
    let title = RectF::new(geom.title.x + pad, geom.title.y, geom.title.width - pad * 2.0, geom.title.height);
    scene.text.draw_text_in_rect(canvas, t.pane_extensions, title, FontFace::Semibold, small, palette.secondary);
    let icon_at = |row: RectF| RectF::new(row.x + pad, (row.center_y() - side * 0.5).round(), side, side);
    let text_x = |row: RectF| row.x + pad + side + (8.0 * s).round();
    for (row, ext) in geom.rows.iter().zip(list) {
        let row = *row;
        let icon = icon_at(row);
        let faded = if ext.enabled { 1.0 } else { 0.45 };
        match icons.get(&ext.id) {
            Some(picture) => canvas.blit_bitmap(picture, icon, faded),
            None => {
                canvas.fill_rounded_rect(icon, (4.0 * s).round(), with_alpha(palette.blue, 0.85 * faded));
                let first: String = ext.name.chars().take(1).collect();
                scene.text.draw_text_centered(canvas, &first, icon, FontFace::Semibold, small, 0xFF_FFFFFF);
            }
        }
        let what = detail(ext, t);
        let what_w = scene.text.measure_width(&what, FontFace::Regular, small).min(row.width * 0.4);
        let right = RectF::new(row.right() - pad - what_w, row.y, what_w, row.height);
        scene.text.draw_text_right(canvas, &what, right, FontFace::Regular, small, pill.ink(row, palette.secondary));
        let x = text_x(row);
        let name = RectF::new(x, row.y, (right.x - x - pad).max(4.0), row.height);
        scene.text.draw_text_in_rect(canvas, &ext.name, name, FontFace::Regular, body, pill.ink(row, with_alpha(ink, if ext.enabled { 1.0 } else { 0.55 })));
    }
    if let Some(r) = geom.empty {
        let line = RectF::new(r.x + pad, r.y, r.width - pad * 2.0, r.height);
        scene.text.draw_text_in_rect(canvas, t.ext_corner_empty, line, FontFace::Regular, body, palette.secondary);
    }
    let rule = s.round().max(1.0);
    canvas.fill_rect(RectF::new(geom.panel.x + pad + 6.0 * s, geom.rule, geom.panel.width - (pad + 6.0 * s) * 2.0, rule), palette.separator);
    for (row, glyph, label) in [(geom.manage, cup::GEAR_ALT, t.ext_manage), (geom.store, cup::GLOBE, t.ext_corner_store)] {
        let icon = icon_at(row);
        let mask = scene.glyphs.mask(glyph, (14.0 * s).round() as u32);
        canvas.blit_centered_mask(mask, icon.center_x(), icon.center_y(), pill.ink(row, palette.secondary));
        let x = text_x(row);
        let line = RectF::new(x, row.y, row.right() - x - pad, row.height);
        scene.text.draw_text_in_rect(canvas, label, line, FontFace::Regular, body, pill.ink(row, ink));
    }
}

impl SonariApp {
    pub(super) fn toggle_corner(&mut self) {
        if self.corner.take().is_none() {
            self.close_site_panel();
            self.downloads_open = false;
            self.corner = Some(Corner::default());
        }
        self.list_dirty = true;
        self.mark_chrome();
    }

    pub(super) fn close_corner(&mut self) {
        if self.corner.take().is_some() {
            self.corner_geom = None;
            self.list_dirty = true;
            self.mark_chrome();
        }
    }

    /// The extensions' own icons, read from their folders once.
    pub(super) fn load_extension_icons(&mut self) {
        for ext in &self.engine_extensions {
            if self.ext_icons.contains_key(&ext.id) {
                continue;
            }
            let icon = extensions::folder_of(&ext.id).and_then(|folder| {
                let path = extensions::read_manifest(&folder)?.icon?;
                let bytes = std::fs::read(folder.join(path)).ok()?;
                super::image::decode_bytes(&bytes, (32.0 * self.scale).round() as u32)
            });
            if let Some(icon) = icon {
                self.ext_icons.insert(ext.id.clone(), icon);
            }
        }
    }

    /// A press on the corner. True when it was on it (or closed it).
    pub(super) fn corner_press(&mut self, window: &mut crate::app_window::MakoAppWindow, x: f32, y: f32) -> bool {
        // A click outside the floating popup closes it, as Chrome's does.
        if let Some(popup) = self.web.overlay()
            && !popup.contains(x as i32, y as i32)
            && !self.layout.extensions.is_some_and(|r| r.contains(x, y))
        {
            self.web.close_overlay();
        }
        let Some(geom) = self.corner_geom.clone() else {
            return false;
        };
        if !geom.contains(x, y) {
            let on_button = self.layout.extensions.is_some_and(|r| r.contains(x, y));
            self.close_corner();
            return on_button;
        }
        match geom.part_at(x, y) {
            Some(Part::Row(n)) => self.open_extension_popup(window, n),
            Some(Part::Manage) => {
                self.close_corner();
                self.open_settings(window, super::prefs::Pane::Extensions);
            }
            Some(Part::Store) => {
                self.close_corner();
                self.open_tab(window, "https://chromewebstore.google.com/", true);
            }
            None => {}
        }
        true
    }

    pub(super) fn corner_hover(&mut self, x: f32, y: f32) {
        let part = self.corner_geom.as_ref().and_then(|g| g.part_at(x, y));
        if let Some(corner) = self.corner.as_mut()
            && corner.hover != part
        {
            corner.hover = part;
            self.list_dirty = true;
        }
    }

    /// Opens extension `n`'s popup floating under the button, or its options in a tab when it has
    /// no popup.
    fn open_extension_popup(&mut self, window: &mut crate::app_window::MakoAppWindow, n: usize) {
        let Some(ext) = self.engine_extensions.get(n).cloned() else {
            return;
        };
        self.close_corner();
        let manifest = extensions::folder_of(&ext.id).and_then(|f| extensions::read_manifest(&f));
        let Some(manifest) = manifest else {
            return;
        };
        if let Some(popup) = manifest.popup {
            let s = self.scale;
            let button = self.layout.extensions.unwrap_or(self.layout.actions_group);
            let (w, h) = ((POPUP.0 * s).round() as i32, (POPUP.1 * s).round() as i32);
            let right = (button.right() as i32).min(self.layout.width as i32 - 8);
            let bounds = Bounds {
                x: right - w,
                y: (self.layout.chrome.bottom() + 6.0 * s) as i32,
                width: w,
                height: h,
            };
            let page = self.tabs.active().map(|t| t.url.clone());
            self.web.open_overlay(&format!("chrome-extension://{}/{popup}", ext.id), bounds, page.as_deref());
        } else if let Some(options) = manifest.options {
            self.open_tab(window, &format!("chrome-extension://{}/{options}", ext.id), true);
        }
    }

    /// Draws the corner in the layer over the page. False when it is not open.
    pub(super) fn show_corner(&mut self) -> bool {
        if self.corner.is_none() || self.layout.extensions.is_none() {
            self.corner = None;
            self.corner_geom = None;
            return false;
        }
        self.load_extension_icons();
        let t = shell_core::i18n::sonari_strings_in(self.lang);
        let palette = tokens(&self.appearance, self.dark());
        let button = self.layout.extensions.unwrap_or_default();
        let geom = geometry(self.engine_extensions.len(), button, self.layout.width, self.scale);
        let (w, h) = (geom.layer.width as usize, geom.layer.height as usize);
        self.list_pixels.clear();
        self.list_pixels.resize(w * h, 0);
        let hover = self.corner.as_ref().and_then(|c| c.hover).and_then(|p| geom.rect(p));
        let animated = !self.reduced_motion();
        self.pill_owner(super::PillOwner::Corner);
        self.pill.aim(hover, animated);
        {
            let mut canvas = Canvas::new(&mut self.list_pixels, w, h);
            draw(&mut canvas, &mut self.scene, t, &geom, &self.engine_extensions, &self.ext_icons, &self.pill, &palette, self.scale);
        }
        if let Some(layer) = self.top_layer.as_mut() {
            let glass = super::glass::panel_glass(
                RectF::new(geom.layer.x + geom.panel.x, geom.layer.y + geom.panel.y, geom.panel.width, geom.panel.height),
                geom.layer,
                menu_look::radii(self.scale).0,
            );
            let _ = layer.show_panel(geom.layer.x as i32, geom.layer.y as i32, w as u32, h as u32, &self.list_pixels, Some(glass));
        }
        self.list = None;
        self.popover_panel = Some(geom.layer);
        self.corner_geom = Some(geom);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_corner_hangs_from_its_button_and_finds_its_rows() {
        let button = RectF::new(1200.0, 8.0, 36.0, 36.0);
        let g = geometry(3, button, 1400.0, 1.0);
        assert!((g.layer.x + g.panel.right() - button.right()).abs() < 1.0, "right-aligned to the button");
        assert!(g.layer.y + g.panel.y > button.bottom());
        let row = g.rows[1];
        assert_eq!(g.part_at(g.layer.x + row.center_x(), g.layer.y + row.center_y()), Some(Part::Row(1)));
        let empty = geometry(0, button, 1400.0, 1.0);
        assert!(empty.empty.is_some() && empty.part_at(empty.layer.x + empty.store.center_x(), empty.layer.y + empty.store.center_y()) == Some(Part::Store));
    }
}
