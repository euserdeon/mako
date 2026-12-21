//! Draws Sonari's chrome on the CPU canvas, in Safari's Separate and Compact layouts: the
//! toolbar and its buttons, the Smart Search field, the tabs (favicons, pinned tabs, the audio
//! button, a tab being dragged) and the Favorites bar, in light, dark and private windows, at
//! any scale. The page is the engine's; Sonari's own pages are drawn in `pages` and `prefs`.

use std::collections::HashMap;

use mako_chrome::TrafficLightRasterCache;
use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::{RectF, inflate};
use mako_ui::icons::{SymbolAtlas, ToolbarIconAtlas, ToolbarIconKind, blit_toolbar_icon};
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use mako_ui::widgets::button::ButtonPhysics;
use mako_ui::widgets::chrome::{Lights, draw_traffic_lights};
use shell_core::GlassProfile;
use mako_ui::widgets::text_field::{FieldStyle, TextField};
use shell_core::sonari::settings::TabLayout;
use shell_core::sonari::{
    OwnPage, Tab, Tabs, display_address, is_own_page, is_secure, own_page,
};
use shell_core::{IconBitmap, SonariStrings};
use shell_ports::SystemFonts;

use super::layout::{Hit, Layout};
use super::pages::Entry;

/// What the chrome shows now.
pub(super) struct View<'a> {
    pub lights: Lights,
    pub strings: &'a SonariStrings,
    pub tabs: &'a Tabs,
    pub field: &'a TextField,
    pub field_focused: bool,
    /// The rest of the Top Hit's address, completed after what was typed.
    pub completion: Option<&'a str>,
    pub hovered: Option<Hit>,
    /// How far the page in front has loaded, while it loads.
    pub progress: Option<f32>,
    /// Where the loading arcs of tabs are in their turn.
    pub spin: f32,
    /// How far the reload arrow has turned since it was pressed: 0 when still.
    pub reload_turn: f32,
    pub private: bool,
    pub icons: &'a HashMap<u64, IconBitmap>,
    pub show_icons: bool,
    pub always_titles: bool,
    pub full_address: bool,
    /// The page in front is an extension's in the store: the field offers to add it.
    pub add_extension: bool,
    /// The site panel is open (its lock stays lit).
    pub site_panel_open: bool,
    /// The extensions' corner is open.
    pub extensions_open: bool,
    /// A tab being dragged: its place and how far from it.
    pub drag: Option<(usize, f32)>,
    pub favorites: &'a [Entry],
    pub site_icons: &'a HashMap<String, IconBitmap>,
    /// A short word in the field instead of the address (a pop-up was blocked).
    pub notice: Option<&'a str>,
    pub overview: bool,
    /// The Downloads button: whether files are coming, and how far they are together.
    /// Whether a download is coming, how far all of them are, and the bytes they have.
    pub downloads: Option<(bool, Option<f32>, u64)>,
    /// The page's own colour, which the toolbar and the tab bar take.
    pub tint: Option<u32>,
    /// The toolbar buttons' springs: hover, press and the swell of the glass.
    pub buttons: &'a ButtonPhysics<Hit>,
    pub glass: GlassProfile,
}

/// `a` toward `b` by `t`.
pub(super) fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |shift: u32| {
        let x = ((a >> shift) & 255) as f32;
        let y = ((b >> shift) & 255) as f32;
        ((x + (y - x) * t).round() as u32) << shift
    };
    0xFF00_0000 | ch(16) | ch(8) | ch(0)
}

/// The address field's text, also for finding where a click puts the caret.
pub(super) fn field_style(palette: &Palette, s: f32) -> FieldStyle {
    FieldStyle {
        face: FontFace::Regular,
        size_px: (Typography::BODY * s).round(),
        text: palette.primary,
        placeholder: with_alpha(palette.primary, 0.45),
        selection: with_alpha(palette.blue, 0.32),
        caret: palette.blue,
    }
}

/// The colours of a private window's field: dark, with white text, as in Safari.
const PRIVATE_FIELD: (u32, u32) = (0xFF_3A3A3E, 0xFF_2C2C30);

pub(super) struct Scene {
    pub(super) text: TextEngine,
    lights_cache: TrafficLightRasterCache,
    pub(super) glyphs: SymbolAtlas,
    /// The toolbar's symbols at the sizes the Finder draws them.
    fitted: super::glass::Fitted,
    pub(super) icons: ToolbarIconAtlas,
    /// The lock before the address, where the site panel opens, as last drawn; and whether the
    /// pointer is on it.
    pub(super) site_chip: Option<RectF>,
    pub(super) site_chip_hover: bool,
    /// The toolbar's still part (its colour and the glass of its capsules), drawn once for a
    /// size, a colour and a theme: the glass is most of a frame's cost.
    base: Option<Base>,
}

/// What the toolbar's still part depends on.
#[derive(Clone, Copy, Debug, PartialEq)]
struct BaseKey {
    width: f32,
    height: f32,
    toolbar_x: f32,
    capsules: [RectF; 4],
    colours: (u32, u32),
    glass: GlassProfile,
    dark: bool,
    private: bool,
    /// Whether the sidebar button's glass is in it (it is not while it moves, or over the
    /// sidebar's own glass).
    sidebar_button: bool,
}

struct Base {
    key: BaseKey,
    pixels: Vec<u32>,
    width: usize,
    height: usize,
}

impl Scene {
    pub(super) fn new(fonts: &SystemFonts) -> Self {
        Self {
            text: TextEngine::from_system_fonts(fonts),
            lights_cache: TrafficLightRasterCache::default(),
            glyphs: SymbolAtlas::default(),
            fitted: super::glass::Fitted::default(),
            icons: ToolbarIconAtlas::default(),
            site_chip: None,
            site_chip_hover: false,
            base: None,
        }
    }

    /// Copies the toolbar's still part into `canvas`, drawing it first when what it depends on
    /// changed.
    fn draw_base(&mut self, canvas: &mut Canvas<'_>, layout: &Layout, key: BaseKey, palette: &Palette) {
        if self.base.as_ref().is_none_or(|b| b.key != key) {
            let s = layout.scale;
            let (w, h) = (key.width.max(1.0) as usize, key.height.max(1.0) as usize);
            let mut pixels = vec![0u32; w * h];
            {
                let mut c = Canvas::new(&mut pixels, w, h);
                let band = RectF::new(key.toolbar_x, 0.0, key.width - key.toolbar_x, key.height);
                c.fill_rounded_gradient(band, 0.0, key.colours.0, key.colours.1);
                let mut shells = vec![layout.nav_group, layout.actions_group];
                if key.sidebar_button {
                    shells.push(layout.sidebar_button);
                }
                for rect in shells {
                    glass_shell(&mut c, rect, palette, key.glass, s);
                }
                if !key.private {
                    // The Smart Search field is the Finder's search field: a quiet fill and a
                    // hairline, no lens of its own across the toolbar.
                    glass_shell(&mut c, layout.address, palette, key.glass, s);
                }
            }
            self.base = Some(Base {
                key,
                pixels,
                width: w,
                height: h,
            });
        }
        let Some(base) = &self.base else {
            return;
        };
        let clip = canvas.clip;
        let x0 = clip.x0.max(key.toolbar_x as i32).max(0) as usize;
        let x1 = (clip.x1.max(0) as usize).min(base.width).min(canvas.width);
        let y0 = clip.y0.max(0) as usize;
        let y1 = (clip.y1.max(0) as usize).min(base.height).min(canvas.height);
        if x0 >= x1 {
            return;
        }
        for y in y0..y1 {
            let from = &base.pixels[y * base.width + x0..y * base.width + x1];
            canvas.pixels[y * canvas.width + x0..y * canvas.width + x1].copy_from_slice(from);
        }
    }

    /// The chrome above the page (toolbar, Favorites bar, tab bar).
    pub(super) fn draw_chrome(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
        dark: bool,
    ) {
        if !layout.has_chrome() || !canvas.is_visible(layout.chrome) {
            return;
        }
        let s = layout.scale;
        let (top, bottom) = match view.tint {
            Some(tint) if !view.private => (tint, tint),
            _ if view.private => (0xFF_242428, 0xFF_1E1E22),
            // The Finder's toolbar: the window's own colour, flat, under its capsules.
            _ => (palette.background | 0xFF00_0000, palette.background | 0xFF00_0000),
        };
        // The toolbar starts where the sidebar ends. Its still part comes from the cache; the
        // bars under it are drawn here.
        let band = RectF::new(layout.toolbar.x, 0.0, layout.width - layout.toolbar.x, layout.chrome.height);
        let sidebar_still = view.buttons.motion(Hit::Sidebar) == Default::default() && layout.sidebar.is_none();
        let key = BaseKey {
            width: layout.width,
            height: layout.toolbar.height,
            toolbar_x: layout.toolbar.x,
            capsules: [layout.sidebar_button, layout.nav_group, layout.address, layout.actions_group],
            colours: (top, bottom),
            glass: view.glass,
            dark,
            private: view.private,
            sidebar_button: sidebar_still,
        };
        self.draw_base(canvas, layout, key, palette);
        if band.height > layout.toolbar.height {
            let below = RectF::new(band.x, layout.toolbar.height, band.width, band.height - layout.toolbar.height);
            canvas.fill_rounded_gradient(below, 0.0, bottom, bottom);
        }
        let line = s.round().max(1.0);
        canvas.fill_rect(
            RectF::new(band.x, layout.chrome.bottom() - line, band.width, line),
            with_alpha(palette.separator, if view.tint.is_some() { 0.5 } else { 1.0 }),
        );

        if canvas.is_visible(inflate(layout.toolbar, 8.0 * s)) {
            draw_traffic_lights(
                canvas,
                &layout.lights,
                &view.lights,
                palette,
                &mut self.lights_cache,
            );
            let tab = view.tabs.active();
            // The sidebar button: a Liquid Glass capsule of its own that swells when pressed;
            // at rest its glass is in the cached part.
            let drawn = if sidebar_still {
                layout.sidebar_button
            } else {
                // Swells a little while pressed, the Finder's capsule all the same.
                let motion = view.buttons.motion(Hit::Sidebar);
                let grow = motion.press.clamp(-0.3, 1.2) * 1.5 * s;
                let b = layout.sidebar_button;
                let rect = RectF::new(b.x - grow, b.y - grow, b.width + grow * 2.0, b.height + grow * 2.0);
                glass_shell(canvas, rect, palette, view.glass, s);
                super::glass::well(canvas, rect, motion.hover, motion.press, palette.dark, s);
                rect
            };
            self.symbol_with_chevron(canvas, drawn, cup::SQUARE_LEFTHALF_FILL, ink(palette, true), s);
            let back = tab.is_some_and(|t| t.can_back);
            let forward = tab.is_some_and(|t| t.can_forward);
            // The Finder's `< >` pill: a line between its halves while neither is lit.
            let pill = layout.nav_group;
            let lit = |hit| {
                let motion = view.buttons.motion(hit);
                motion.hover + motion.press > 0.001
            };
            if !lit(Hit::Back) && !lit(Hit::Forward) {
                super::glass::divider(canvas, layout.back.right(), pill.center_y(), palette.dark, s);
            }
            self.glass_group(canvas, view, palette, s, &[
                (layout.back, cup::CHEVRON_LEFT, 14.5, Hit::Back, ink(palette, back), back),
                (layout.forward, cup::CHEVRON_RIGHT, 14.5, Hit::Forward, ink(palette, forward), forward),
            ]);
            let real = tab.is_some_and(|t| !is_own_page(&t.url));
            let mut items = Vec::with_capacity(4);
            let downloads = layout.downloads.zip(view.downloads);
            if let Some((rect, _)) = downloads {
                items.push((rect, cup::ARROW_DOWN_CIRCLE, 18.0, Hit::Downloads, ink(palette, true), true));
            }
            if let Some(rect) = layout.extensions {
                let color = if view.extensions_open { palette.blue } else { ink(palette, true) };
                items.insert(0, (rect, cup::SQUARE_GRID_2X2, 16.5, Hit::Extensions, color, true));
            }
            let overview_ink = if view.overview { palette.blue } else { ink(palette, true) };
            items.extend([
                (layout.share, cup::SHARE, 18.8, Hit::Share, ink(palette, real), real),
                (layout.new_tab, cup::PLUS, 15.0, Hit::NewTab, ink(palette, true), true),
                (layout.overview, cup::RECTANGLE_ON_RECTANGLE, 18.0, Hit::Overview, overview_ink, true),
            ]);
            self.glass_group(canvas, view, palette, s, &items);
            if let Some((rect, (true, done, got))) = downloads {
                // The progress runs round the symbol's own circle (8.25 DIPs out, 1.6 thick at 18
                // DIPs of ink), so it can never be cut by the capsule as a bar under it was.
                let (from, to) = match done {
                    Some(done) => (0.0, done.clamp(0.02, 1.0)),
                    None => {
                        let turn = (got / (512 * 1024)) as f32 * 0.07 % 1.0;
                        (turn, turn + 0.28)
                    }
                };
                super::marks::ring(canvas, rect.center_x(), rect.center_y(), 8.25 * s, 1.9 * s, from, to, palette.blue);
            }
            if layout.mode == TabLayout::Compact {
                self.draw_compact_tabs(canvas, layout, view, palette, dark);
            }
            self.draw_address(canvas, layout, view, palette, dark);
        }
        if let Some(bar) = layout.favorites_bar
            && canvas.is_visible(bar)
        {
            self.draw_favorites(&mut canvas.with_clip(below(layout.favorites_clip)), layout, view, palette);
        }
        if let Some(strip) = layout.tab_strip
            && canvas.is_visible(strip)
        {
            self.draw_separate_tabs(&mut canvas.with_clip(below(layout.strip_clip)), layout, view, palette, dark);
        }
    }

    /// The buttons inside a glass capsule, each with a pill that lights on its own springs.
    /// The capsule's glass is in the cached part: only the pills and the symbols are drawn.
    #[allow(clippy::type_complexity)]
    fn glass_group(
        &mut self,
        canvas: &mut Canvas<'_>,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
        items: &[(RectF, char, f32, Hit, u32, bool)],
    ) {
        for &(rect, symbol, ink_dip, hit, color, enabled) in items {
            if enabled {
                let motion = view.buttons.motion(hit);
                super::glass::well(canvas, rect, motion.hover, motion.press, palette.dark, s);
            }
            self.fitted.draw(canvas, symbol, ink_dip, rect.center_x(), rect.center_y(), color, s);
        }
    }

    /// A symbol, then the small chevron of a button with a menu.
    fn symbol_with_chevron(&mut self, canvas: &mut Canvas<'_>, rect: RectF, symbol: char, color: u32, s: f32) {
        let x = rect.x + rect.height * 0.55;
        self.fitted.draw(canvas, symbol, 17.0, x, rect.center_y(), color, s);
        let chevron = rect.right() - rect.height * 0.38;
        self.fitted.draw(canvas, cup::CHEVRON_DOWN, 9.0, chevron, rect.center_y() + 0.5 * s, with_alpha(color, 0.8), s);
    }


    /// A tab's icon: its favicon, or a sign for Sonari's own pages and for pages without one.
    #[allow(clippy::too_many_arguments)]
    fn tab_icon(
        &mut self,
        canvas: &mut Canvas<'_>,
        tab: &Tab,
        view: &View<'_>,
        palette: &Palette,
        cx: f32,
        cy: f32,
        side: f32,
    ) {
        // A tab loading turns an arc round its icon, which waits faded under it.
        let loading = tab.loading && !is_own_page(&tab.url);
        if loading {
            let s = side / 16.0;
            super::marks::ring(canvas, cx, cy, side * 0.62, 1.6 * s, 0.0, 1.0, with_alpha(palette.primary, 0.10));
            super::marks::spinner(canvas, cx, cy, side * 0.62, 1.7 * s, view.spin, palette.blue);
        }
        let faded = if loading { 0.45 } else { 1.0 };
        if let Some(icon) = view.icons.get(&tab.id).filter(|_| view.show_icons) {
            let shrink = if loading { 0.78 } else { 1.0 };
            let side = side * shrink;
            let r = RectF::new((cx - side * 0.5).round(), (cy - side * 0.5).round(), side.round(), side.round());
            canvas.blit_bitmap(icon, r, faded);
            return;
        }
        if loading {
            return;
        }
        // Sonari's own pages by their own signs, whatever section or address they are at.
        let glyph = match own_page(&tab.url) {
            Some(OwnPage::NewTab) => cup::HOUSE,
            Some(OwnPage::Settings(_)) => cup::GEAR_ALT,
            Some(OwnPage::Downloads) => cup::ARROW_DOWN_CIRCLE,
            Some(OwnPage::History) => cup::CLOCK,
            None => cup::GLOBE,
        };
        let mask = self.glyphs.mask(glyph, (side * 0.85).round() as u32);
        canvas.blit_centered_mask(mask, cx, cy, with_alpha(palette.primary, 0.55));
    }

    fn draw_address(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
        dark: bool,
    ) {
        let field = layout.address;
        let s = layout.scale;
        if field.width < 40.0 * s {
            return;
        }
        let radius = (field.height * 0.5).round();
        let (top, bottom, text_ink) = if view.private {
            (PRIVATE_FIELD.0, PRIVATE_FIELD.1, 0xFF_FFFFFF)
        } else {
            (0, 0, palette.primary)
        };
        if view.private {
            canvas.fill_rounded_gradient(field, radius, top, bottom);
            canvas.stroke_rounded_rect_specular(field, radius, palette.search_rim, palette.search_rim_low);
        }
        // Otherwise the Smart Search field's fill is in the cached part.
        let _ = (top, bottom);
        // No ring around the Smart Search field while typing, as in Safari 26: the caret says it.
        let tab = view.tabs.active();
        let url = tab.map_or("", |tab| tab.url.as_str());
        // The page menu: its icon, or the page's own in Compact.
        let menu = layout.page_menu;
        let over = matches!(view.hovered, Some(Hit::PageMenu));
        if over && !view.field_focused {
            canvas.fill_rounded_rect(menu, (menu.height * 0.5).round(), with_alpha(text_ink, 0.10));
        }
        if view.field_focused || url.is_empty() || is_own_page(url) && view.notice.is_none() {
            blit_toolbar_icon(canvas, &mut self.icons, ToolbarIconKind::Search, (12.0 * s).round() as u32, menu.center_x(), menu.center_y(), with_alpha(text_ink, 0.6));
        } else if layout.mode == TabLayout::Compact && let Some(tab) = tab {
            self.tab_icon(canvas, tab, view, palette, menu.center_x(), menu.center_y(), 16.0 * s);
        } else {
            let mask = self.glyphs.mask(cup::LIST_BULLET, (13.0 * s).round() as u32);
            canvas.blit_centered_mask(mask, menu.center_x(), menu.center_y(), with_alpha(text_ink, 0.7));
        }

        let mut style = field_style(palette, s);
        style.text = text_ink;
        style.placeholder = with_alpha(text_ink, 0.45);
        let room = layout.address_text;
        self.site_chip = None;
        if view.field_focused {
            view.field.draw(&mut self.text, canvas, room, &style, true, placeholder(view));
            // Safari completes the Top Hit's address after the caret, selected.
            if let Some(rest) = view.completion.filter(|r| !r.is_empty()) {
                let typed = self.text.measure_width(view.field.text(), style.face, style.size_px);
                let x = room.x + 4.0 * s + typed;
                if x < room.right() - 8.0 * s {
                    let wide = self.text.measure_width(rest, style.face, style.size_px).min(room.right() - x);
                    let band = RectF::new(x, field.center_y() - style.size_px * 0.62, wide, style.size_px * 1.24);
                    canvas.fill_rect(band, style.selection);
                    self.text.draw_text_in_rect(canvas, rest, RectF::new(x, room.y, room.right() - x, room.height), style.face, style.size_px, text_ink);
                }
            }
        } else {
            let (words, color) = if let Some(notice) = view.notice {
                (notice.to_string(), with_alpha(text_ink, 0.7))
            } else {
                let shown = if view.full_address && !is_own_page(url) {
                    url.to_string()
                } else {
                    display_address(url)
                };
                if shown.is_empty() {
                    (placeholder(view).to_string(), style.placeholder)
                } else if !is_secure(url) && url.starts_with("http") {
                    (format!("{} \u{2014} {shown}", view.strings.not_secure), text_ink)
                } else {
                    (shown, text_ink)
                }
            };
            let wide = self.text.measure_width(&words, style.face, style.size_px);
            // A web page's address comes after its lock, which opens the site panel.
            let lock = view.notice.is_none() && url.starts_with("http");
            let chip_w = if lock { (22.0 * s).round() } else { 0.0 };
            let centred = wide + chip_w + 8.0 * s < room.width
                && field.center_x() - (wide + chip_w) * 0.5 > room.x
                && field.center_x() + (wide + chip_w) * 0.5 < room.right();
            let text_x = if centred { (field.center_x() - (wide - chip_w) * 0.5).round() } else { room.x + chip_w };
            if lock {
                let side = (20.0 * s).round();
                let chip = RectF::new(text_x - chip_w - 1.0 * s, field.center_y() - side * 0.5, side, side);
                if self.site_chip_hover || view.site_panel_open {
                    canvas.fill_rounded_rect(chip, side * 0.5, with_alpha(text_ink, 0.12));
                }
                let (glyph, ink) = if is_secure(url) {
                    (cup::LOCK_FILL, with_alpha(text_ink, 0.7))
                } else {
                    (cup::LOCK, 0xFF_FF9F0A)
                };
                let mask = self.glyphs.mask(glyph, (11.0 * s).round() as u32);
                canvas.blit_centered_mask(mask, chip.center_x(), chip.center_y(), ink);
                self.site_chip = Some(chip);
            }
            let line = RectF::new(text_x - 4.0 * s, room.y, room.right() - text_x + 4.0 * s, room.height);
            self.text.draw_text_in_rect(canvas, &words, line, style.face, style.size_px, color);
        }

        let loading = tab.is_some_and(|tab| tab.loading);
        if tab.is_some_and(|t| !is_own_page(&t.url)) && (!view.field_focused || loading) {
            let motion = view.buttons.motion(Hit::Reload);
            let glow = motion.hover.clamp(0.0, 1.0) * 0.10 + motion.press.clamp(0.0, 1.0) * 0.06;
            let r = layout.reload;
            if glow > 0.002 {
                canvas.fill_rounded_rect(r, (r.height * 0.5).round(), with_alpha(text_ink, glow));
            }
            let size = r.height * 0.5 * (1.0 - 0.12 * motion.press.clamp(0.0, 1.0));
            // Stop while it loads; the arrow, which turns once as the page reloads, the rest of
            // the time.
            if loading && view.reload_turn == 0.0 {
                let mask = self.glyphs.mask(cup::XMARK, size.round() as u32);
                canvas.blit_centered_mask(mask, r.center_x(), r.center_y(), with_alpha(text_ink, 0.75));
            } else {
                super::marks::reload(canvas, r.center_x(), r.center_y(), size, view.reload_turn, with_alpha(text_ink, 0.75));
            }
        }
        if view.add_extension {
            // An extension's page in the store: add it from here.
            let button = layout.add_button();
            canvas.fill_rounded_rect(button, button.height * 0.5, palette.blue);
            let px = (Typography::FOOTNOTE * s).round();
            self.text.draw_text_centered(canvas, view.strings.ext_add, button, FontFace::Semibold, px, 0xFF_FFFFFF);
        }

        if let Some(done) = view.progress {
            let inset = radius * 0.6;
            let thick = (2.0 * s).round().max(1.0);
            let bar = RectF::new(
                field.x + inset,
                field.bottom() - thick - 1.0 * s,
                ((field.width - inset * 2.0) * done.clamp(0.0, 1.0)).max(thick),
                thick,
            );
            canvas.fill_rounded_rect(bar, thick * 0.5, palette.blue);
        }
        let _ = dark;
    }

    fn draw_compact_tabs(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
        dark: bool,
    ) {
        let s = layout.scale;
        let active = view.tabs.active_index();
        let drag = view.drag;
        for (index, (tab, &rect)) in view.tabs.all().iter().zip(&layout.tabs).enumerate() {
            if index == active || drag.is_some_and(|(n, _)| n == index) {
                continue;
            }
            self.inactive_tab(canvas, layout, view, palette, dark, index, tab, rect, s);
        }
        if let Some((index, dx)) = drag
            && index != active
            && let (Some(tab), Some(&rect)) = (view.tabs.all().get(index), layout.tabs.get(index))
        {
            let moved = RectF::new(rect.x + dx, rect.y, rect.width, rect.height);
            canvas.draw_rounded_shadow(moved, (rect.height * 0.5).round(), 6.0 * s, 2.0 * s, 0x33_000000);
            canvas.fill_rounded_rect(moved, (rect.height * 0.5).round(), if dark { 0xFF_3A3A3E } else { 0xFF_FFFFFF });
            self.inactive_tab(canvas, layout, view, palette, dark, index, tab, moved, s);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn inactive_tab(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
        dark: bool,
        index: usize,
        tab: &Tab,
        rect: RectF,
        s: f32,
    ) {
        let radius = (rect.height * 0.5).round().min(9.0 * s);
        let over = matches!(view.hovered, Some(Hit::Tab(n) | Hit::TabClose(n) | Hit::TabAudio(n)) if n == index);
        // The hover comes and goes on a spring; a press sinks the tab a little further.
        let motion = view.buttons.motion(Hit::Tab(index));
        let glow = motion.hover.clamp(0.0, 1.0) * if dark { 0.10 } else { 0.06 } + motion.press.clamp(0.0, 1.0) * 0.05;
        if glow > 0.002 {
            canvas.fill_rounded_rect(rect, radius, with_alpha(palette.primary, glow));
        }
        let pinned = tab.pinned;
        let icon_side = 16.0 * s;
        let size = (Typography::FOOTNOTE * s).round();
        let has_audio = tab.playing_audio || tab.muted;
        let label = tab.label(view.strings.new_tab);
        let title_room = rect.width - 40.0 * s - if has_audio { 18.0 * s } else { 0.0 };
        let icon_only = pinned || (title_room < 40.0 * s && !view.always_titles);
        if icon_only {
            self.tab_icon(canvas, tab, view, palette, rect.center_x(), rect.center_y(), icon_side);
        } else {
            let wide = self.text.measure_width(&label, FontFace::Regular, size).min(title_room.max(0.0));
            let group = icon_side + 6.0 * s + wide;
            let x = (rect.center_x() - group * 0.5).max(rect.x + 26.0 * s);
            self.tab_icon(canvas, tab, view, palette, x + icon_side * 0.5, rect.center_y(), icon_side);
            let text = RectF::new(x + icon_side + 6.0 * s, rect.y, wide + 2.0, rect.height);
            self.text.draw_text_in_rect(canvas, &label, text, FontFace::Regular, size, palette.secondary);
        }
        self.tab_extras(canvas, layout, view, palette, index, tab, over);
    }

    /// The × and the audio button of a tab, where they show.
    #[allow(clippy::too_many_arguments)]
    fn tab_extras(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
        index: usize,
        tab: &Tab,
        over: bool,
    ) {
        let s = layout.scale;
        let dx = view.drag.filter(|(n, _)| *n == index).map_or(0.0, |(_, dx)| dx);
        let shift = |r: RectF| RectF::new(r.x + dx, r.y, r.width, r.height);
        let hover = view.buttons.motion(Hit::Tab(index)).hover.clamp(0.0, 1.0);
        let shown = if over { hover.max(0.35) } else { hover };
        if shown > 0.01 && let Some(close) = layout.tab_close(index).map(shift) {
            if view.hovered == Some(Hit::TabClose(index)) {
                canvas.fill_rounded_rect(close, (close.height * 0.5).round(), with_alpha(palette.primary, 0.12));
            }
            let mask = self.glyphs.mask(cup::XMARK, (9.0 * s).round() as u32);
            canvas.blit_centered_mask(mask, close.center_x(), close.center_y(), with_alpha(palette.primary, 0.75 * shown));
        }
        if (tab.playing_audio || tab.muted)
            && let Some(audio) = layout.tab_audio(index).map(shift)
        {
            if view.hovered == Some(Hit::TabAudio(index)) {
                canvas.fill_rounded_rect(audio, (audio.height * 0.5).round(), with_alpha(palette.primary, 0.12));
            }
            let glyph = if tab.muted { cup::SPEAKER_SLASH_FILL } else { cup::SPEAKER_2_FILL };
            let mask = self.glyphs.mask(glyph, (11.0 * s).round() as u32);
            canvas.blit_centered_mask(mask, audio.center_x(), audio.center_y(), with_alpha(palette.primary, 0.7));
        }
    }

    fn draw_separate_tabs(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
        dark: bool,
    ) {
        let Some(strip) = layout.tab_strip else {
            return;
        };
        let s = layout.scale;
        // The tabs sit in a slot, as in Safari 26.
        let well = RectF::new(strip.x + 4.0 * s, strip.y + 2.0 * s, strip.width - 8.0 * s, strip.height - 4.0 * s - s.round().max(1.0));
        canvas.fill_rounded_rect(well, (10.0 * s).round(), with_alpha(0xFF_000000, if dark { 0.22 } else { 0.06 }));
        let active = view.tabs.active_index();
        let lifted = |n: usize| n == active || matches!(view.hovered, Some(Hit::Tab(k) | Hit::TabClose(k) | Hit::TabAudio(k)) if k == n);
        // Hairlines between tabs that are not lifted, as in Safari's tab bar.
        for n in 1..layout.tabs.len() {
            if lifted(n) || lifted(n - 1) || view.drag.is_some() {
                continue;
            }
            let r = layout.tabs[n];
            let line = RectF::new((r.x - 1.0 * s).round(), r.y + r.height * 0.25, s.round().max(1.0), r.height * 0.5);
            canvas.fill_rect(line, with_alpha(palette.separator, 0.9));
        }
        let order = (0..view.tabs.len()).filter(|&n| view.drag.is_none_or(|(d, _)| d != n)).chain(view.drag.map(|(d, _)| d));
        for index in order {
            let (Some(tab), Some(&rect)) = (view.tabs.all().get(index), layout.tabs.get(index)) else {
                continue;
            };
            let dx = view.drag.filter(|(n, _)| *n == index).map_or(0.0, |(_, dx)| dx);
            let rect = RectF::new(rect.x + dx, rect.y, rect.width, rect.height);
            let radius = (8.0 * s).round();
            let over = matches!(view.hovered, Some(Hit::Tab(n) | Hit::TabClose(n) | Hit::TabAudio(n)) if n == index);
            if index == active || dx != 0.0 {
                let face = match view.tint {
                    Some(tint) if !view.private => mix(tint, 0xFF_FFFFFF, if dark { 0.16 } else { 0.55 }),
                    _ if view.private || dark => 0xFF_3A3A3E,
                    _ => 0xFF_FFFFFF,
                };
                canvas.draw_rounded_shadow(rect, radius, 3.0 * s, 0.5 * s, 0x26_000000);
                canvas.fill_rounded_rect(rect, radius, face);
            } else {
                let motion = view.buttons.motion(Hit::Tab(index));
                let glow = motion.hover.clamp(0.0, 1.0) * 0.06 + motion.press.clamp(0.0, 1.0) * 0.05;
                if glow > 0.002 {
                    canvas.fill_rounded_rect(rect, radius, with_alpha(palette.primary, glow));
                }
            }
            let icon_side = 16.0 * s;
            if tab.pinned {
                self.tab_icon(canvas, tab, view, palette, rect.center_x(), rect.center_y(), icon_side);
                continue;
            }
            let label = tab.label(view.strings.new_tab);
            let (face, color) = if index == active {
                (FontFace::Semibold, palette.primary)
            } else {
                (FontFace::Regular, palette.secondary)
            };
            let size = (Typography::FOOTNOTE * s).round();
            // The favicon and the title from the tab's start, after room for its ×.
            let icon_x = rect.x + 30.0 * s;
            if view.show_icons || view.icons.get(&tab.id).is_none() {
                self.tab_icon(canvas, tab, view, palette, icon_x, rect.center_y(), icon_side);
            }
            let has_audio = tab.playing_audio || tab.muted;
            let text_x = icon_x + icon_side * 0.5 + 7.0 * s;
            let end = rect.right() - if has_audio { 28.0 * s } else { 10.0 * s };
            self.text.draw_text_in_rect(canvas, &label, RectF::new(text_x, rect.y, (end - text_x).max(4.0), rect.height), face, size, color);
            self.tab_extras(canvas, layout, view, palette, index, tab, over);
        }
    }

    fn draw_favorites(&mut self, canvas: &mut Canvas<'_>, layout: &Layout, view: &View<'_>, palette: &Palette) {
        let s = layout.scale;
        for (n, (&rect, entry)) in layout.favorites.iter().zip(view.favorites).enumerate() {
            if view.hovered == Some(Hit::Favorite(n)) {
                canvas.fill_rounded_rect(rect, (6.0 * s).round(), with_alpha(palette.primary, 0.08));
            }
            let side = (14.0 * s).round();
            let icon = RectF::new(rect.x + 4.0 * s, (rect.center_y() - side * 0.5).round(), side, side);
            self.draw_site_icon(canvas, icon, &entry.url, &entry.title, view.site_icons, palette);
            let text = RectF::new(icon.right() + 5.0 * s, rect.y, rect.right() - icon.right() - 8.0 * s, rect.height);
            self.text.draw_text_in_rect(canvas, &entry.title, text, FontFace::Regular, (Typography::FOOTNOTE * s).round(), palette.primary);
        }
    }

    pub(super) fn draw_no_engine(&mut self, canvas: &mut Canvas<'_>, page: RectF, strings: &SonariStrings, palette: &Palette, s: f32) {
        let line = (22.0 * s).round();
        let title = RectF::new(page.x, page.center_y() - line, page.width, line);
        self.text.draw_text_centered(canvas, strings.runtime_missing, title, FontFace::Semibold, (Typography::BODY * s * 1.2).round(), palette.primary);
        let detail = RectF::new(page.x, title.bottom() + 4.0 * s, page.width, line);
        self.text.draw_text_centered(canvas, strings.runtime_missing_detail, detail, FontFace::Regular, (Typography::BODY * s).round(), palette.secondary);
    }
}

/// A Liquid Glass capsule: its shadow, its glass over what is under it, and its rim.
/// Everything from the line `y` down.
fn below(y: f32) -> ClipRect {
    ClipRect {
        x0: i32::MIN,
        y0: y.round() as i32,
        x1: i32::MAX,
        y1: i32::MAX,
    }
}

/// A toolbar capsule with the Finder's glass.
fn glass_shell(canvas: &mut Canvas<'_>, rect: RectF, palette: &Palette, glass: GlassProfile, s: f32) {
    super::glass::draw(canvas, rect, rect.height * 0.5, glass, palette.dark, s);
}

fn ink(palette: &Palette, enabled: bool) -> u32 {
    super::glass::ink(palette.dark, enabled)
}

fn placeholder<'a>(view: &View<'a>) -> &'a str {
    if view.private {
        view.strings.private_placeholder
    } else {
        view.strings.address_placeholder
    }
}

#[cfg(test)]
mod bench {
    use super::*;
    use crate::finder_fonts::Win32FontSource;
    use mako_ui::widgets::text_field::TextField;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;
    use shell_core::sonari::settings::TabLayout;
    use shell_ports::FontSourcePort;

    use super::super::layout::{Layout, LayoutInput};

    /// How long one toolbar frame takes:
    /// `cargo test -p platform-windows --lib sonari_chrome_bench -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn sonari_chrome_bench() {
        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        let mut tabs = Tabs::new();
        for site in ["https://www.masterclass.com", "https://github.com", "https://ccmagazine.es"] {
            tabs.open(site, true);
        }
        let field = TextField::new("", 100);
        let buttons = ButtonPhysics::default();
        let icons = HashMap::new();
        let site_icons = HashMap::new();
        for scale in [1.0f32, 2.0] {
            let (w, h) = ((1340.0 * scale) as u32, (730.0 * scale) as u32);
            let layout = Layout::compute(LayoutInput {
                width: w,
                height: h,
                scale,
                mode: TabLayout::Separate,
                tabs: 3,
                pinned: 0,
                active: 0,
                favorites: None,
                sidebar: false,
                full_screen: false,
                downloads: false,
                slide: None,
                extensions: false,
            });
            let view = View {
                lights: Lights::default(),
                strings: sonari_strings_in(Language::PtBr),
                tabs: &tabs,
                field: &field,
                field_focused: false,
                completion: None,
                hovered: Some(Hit::Back),
                progress: Some(0.4),
                spin: 0.0,
                reload_turn: 0.0,
                private: false,
                icons: &icons,
                show_icons: true,
                always_titles: false,
                full_address: false,
                add_extension: false,
                site_panel_open: false,
                extensions_open: false,
                drag: None,
                favorites: &[],
                site_icons: &site_icons,
                notice: None,
                overview: false,
                downloads: None,
                tint: Some(0xFF_101010),
                buttons: &buttons,
                glass: shell_core::GlassProfile::default(),
            };
            let palette = Palette::from_appearance(&shell_core::Appearance::default(), true);
            let mut px = vec![0u32; (w * h) as usize];
            let frames = 30;
            let started = std::time::Instant::now();
            for _ in 0..frames {
                let mut canvas = Canvas::new(&mut px, w as usize, h as usize);
                scene.draw_chrome(&mut canvas, &layout, &view, &palette, true);
            }
            let each = started.elapsed().as_secs_f64() * 1000.0 / f64::from(frames);
            println!("chrome {scale}x ({w}x{}): {each:.2} ms a frame", layout.chrome.height);
            let time = |label: &str, px: &mut Vec<u32>, f: &mut dyn FnMut(&mut Canvas<'_>)| {
                let started = std::time::Instant::now();
                for _ in 0..frames {
                    let mut canvas = Canvas::new(px, w as usize, h as usize);
                    f(&mut canvas);
                }
                let each = started.elapsed().as_secs_f64() * 1000.0 / f64::from(frames);
                println!("  {label}: {each:.2} ms");
            };
            let glass = shell_core::GlassProfile::default();
            time("background", &mut px, &mut |c| c.fill_rounded_gradient(layout.chrome, 0.0, 0xFF_101010, 0xFF_101010));
            time("4 toolbar glass", &mut px, &mut |c| {
                for r in [layout.sidebar_button, layout.nav_group, layout.address, layout.actions_group] {
                    glass_shell(c, r, &palette, glass, scale);
                }
            });
            time("lights", &mut px, &mut |c| {
                let mut cache = TrafficLightRasterCache::default();
                draw_traffic_lights(c, &layout.lights, &Lights::default(), &palette, &mut cache);
            });
        }
    }
}
