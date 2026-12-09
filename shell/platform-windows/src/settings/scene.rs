use std::collections::HashMap;

use mako_chrome::TrafficLightRasterCache;
use mako_ui::canvas::{Canvas, ClipRect as RenderClip};
use mako_ui::color::{blend_straight, color_argb, straight_to_premul, with_alpha};
use mako_ui::geom::{RectF, pill_overlap};
use mako_ui::icons::{ToolbarIconAtlas, ToolbarIconKind, blit_toolbar_icon};
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::ThemeTokens as Palette;
use mako_ui::widgets::button::{ButtonLook, ButtonVariant, draw_button};
use mako_ui::widgets::chrome::{draw_nav_pill, draw_traffic_lights};
pub(super) use mako_ui::widgets::chrome::{Lights, NavState};
use mako_ui::widgets::segmented::{Segment, draw_segmented, draw_segmented_sized};
pub(super) use mako_ui::widgets::sidebar::SidebarMotion;
use mako_ui::widgets::sidebar::{draw_sidebar_material, draw_sidebar_pills, draw_sidebar_tile};
use mako_ui::widgets::slider::{SliderLook, draw_slider_track_and_knob};
use mako_ui::widgets::swatch::{draw_swatch, draw_thumbnail_ring};
use mako_ui::widgets::switch::{SwitchLook, draw_switch};
use shell_core::{Appearance, GlassMode, IconBitmap, InterfaceTheme, ScreenRect};
use shell_ports::SystemFonts;

use super::glyphs::{self, SidebarGlyph};
use super::layout::{
    ColorKind, ColorRow, Control, Layout, MinimizeEffect, Page, SegmentedRow,
    SidebarRow, SliderId, SliderRow, TileChoice, ToggleRow,
};

#[derive(Default)]
pub(super) struct View {
    pub appearance: Appearance,
    pub os_dark: bool,
    pub dock_has_optics: bool,
    pub focused: bool,
    pub lights: Lights,
    pub hovered: Option<Control>,
    pub pressed: Option<Control>,
    pub keyboard_focus: Option<Control>,
    /// Page history on the toolbar pill.
    pub nav: NavState,
    /// The slider whose knob is (or is settling back from being) liquid.
    pub slider_motion: Option<SliderMotion>,
    /// The switch whose knob is moving or liquid.
    pub switch_motion: Option<SwitchMotion>,
    /// The sidebar's selection and hover pills.
    pub sidebar: SidebarMotion,
    /// How bright the wallpaper behind the sidebar is (0..=1), once known.
    pub backdrop_luma: Option<f32>,
}

/// Spring-driven state of the switch being pressed, dragged or flipped.
pub(super) type SwitchMotion = mako_ui::widgets::switch::SwitchMotion<Control>;

/// Spring-driven state of a dragged slider knob.
pub(super) type SliderMotion = mako_ui::widgets::slider::SliderMotion<SliderId>;

pub(super) struct Scene {
    text: TextEngine,
    icons: ToolbarIconAtlas,
    traffic_cache: TrafficLightRasterCache,
    glyphs: HashMap<(SidebarGlyph, u32), Vec<u8>>,
    lake: IconBitmap,
}

impl Scene {
    pub fn new(fonts: &SystemFonts) -> Self {
        Self {
            text: TextEngine::from_system_fonts(fonts),
            icons: ToolbarIconAtlas::new(),
            traffic_cache: TrafficLightRasterCache::new(),
            glyphs: HashMap::new(),
            lake: lake_preview(),
        }
    }

    pub fn draw(
        &mut self,
        frame: &mut Canvas<'_>,
        layout: &Layout,
        view: &View,
        backdrop: bool,
        damage: ScreenRect,
    ) {
        let dark = view.appearance.interface.dark(view.os_dark);
        let palette = Palette::from_appearance(&view.appearance, view.os_dark);
        let damage = RectF::new(
            damage.x as f32,
            damage.y as f32,
            damage.width as f32,
            damage.height as f32,
        );
        let mut canvas = frame.with_clip(RenderClip::from_rect_f(damage));
        if damage.x < layout.pane.x {
            self.draw_sidebar(&mut canvas, layout, view, &palette, backdrop);
        }
        let mut pane = canvas.with_clip(RenderClip::from_rect_f(layout.pane));
        if !pane.clip.is_empty() {
            self.draw_pane(&mut pane, layout, view, &palette, dark);
        }
    }

    fn draw_sidebar(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View,
        palette: &Palette,
        backdrop: bool,
    ) {
        let s = layout.scale;
        let column = RectF::new(0.0, 0.0, layout.pane.x, layout.pane.height);
        let mut sidebar_canvas = canvas.with_clip(RenderClip::from_rect_f(column));
        let canvas = &mut sidebar_canvas;
        draw_sidebar_material(
            canvas,
            column,
            palette,
            backdrop.then_some(view.backdrop_luma),
            s,
        );

        draw_traffic_lights(
            canvas,
            &layout.lights,
            &view.lights,
            palette,
            &mut self.traffic_cache,
        );
        self.draw_search(canvas, layout, palette, s);
        self.draw_profile(canvas, layout, palette, s);
        let visible = |row: &&SidebarRow| row.rect.bottom() <= layout.sidebar.bottom() - 4.0 * s;
        let motion = view.sidebar;
        let selection_y = motion.selection_y.or_else(|| {
            layout
                .sidebar_rows
                .iter()
                .find(|row| row.active)
                .map(|row| row.rect.center_y())
        });
        // Every row shares one x, width and height: the pills are drawn from the first.
        if let Some(model) = layout.sidebar_rows.first().map(|row| row.rect) {
            draw_sidebar_pills(canvas, model, &motion, selection_y, palette, s);
        }
        for row in layout.sidebar_rows.iter().filter(visible) {
            // As in the context menu, a label turns white as the gliding pill covers it.
            let covered = selection_y.map_or(0.0, |y| {
                pill_overlap(row.rect.y, row.rect.height, y, row.rect.height * 0.5)
            });
            self.draw_sidebar_row(canvas, layout, row, covered, palette, s);
        }
    }

    fn draw_search(&mut self, canvas: &mut Canvas<'_>, layout: &Layout, palette: &Palette, s: f32) {
        let search = layout.search;
        // A Liquid Glass capsule: lifted off the sidebar material by a soft shadow, lit from
        // above and edged with a specular rim, so it reads over any wallpaper.
        // No drop shadow: under the sidebar's blur it read as a smudge below the field.
        let radius = search.height * 0.5;
        canvas.fill_rounded_gradient(search, radius, palette.search_top, palette.search);
        canvas.stroke_rounded_rect_specular(
            search,
            radius,
            palette.search_rim,
            palette.search_rim_low,
        );
        let icon_size = (14.0 * s).round() as u32;
        let icon_x = if layout.compact {
            search.center_x()
        } else {
            search.x + (15.0 * s).round()
        };
        self.blit_toolbar(
            canvas,
            ToolbarIconKind::Search,
            icon_size,
            icon_x,
            search.center_y(),
            with_alpha(palette.primary, 0.87),
        );
        if !layout.compact {
            self.text.draw_text_in_rect(
                canvas,
                "Search",
                RectF::new(
                    search.x + (29.0 * s).round(),
                    search.y,
                    search.width - (37.0 * s).round(),
                    search.height,
                ),
                FontFace::Regular,
                (13.5 * s).round(),
                with_alpha(palette.primary, 0.88),
            );
        }
    }

    fn draw_profile(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        palette: &Palette,
        s: f32,
    ) {
        self.draw_avatar(canvas, layout.avatar, s);
        if layout.compact {
            return;
        }
        self.text.draw_text_in_rect(
            canvas,
            "Mako",
            layout.profile_name,
            FontFace::Semibold,
            (14.0 * s).round(),
            palette.primary,
        );
        self.text.draw_text_in_rect(
            canvas,
            "Mako Shell",
            layout.profile_subtitle,
            FontFace::Regular,
            (12.0 * s).round(),
            with_alpha(palette.primary, 0.88),
        );
    }

    fn draw_avatar(&mut self, canvas: &mut Canvas<'_>, rect: RectF, s: f32) {
        let (cx, cy) = (rect.center_x(), rect.center_y());
        let radius = rect.width * 0.5;
        canvas.fill_circle(cx, cy, radius, 0xFF_13243C);
        canvas.fill_circle(cx - 1.6 * s, cy - 1.8 * s, radius * 0.82, 0xFF_294A73);
        canvas.fill_circle(cx - 3.0 * s, cy - 3.3 * s, radius * 0.58, 0xFF_4D7DB4);
        canvas.fill_circle(cx - 4.1 * s, cy - 4.4 * s, radius * 0.32, 0xFF_8DBAE7);
        canvas.fill_circle(
            cx - radius * 0.36,
            cy - radius * 0.42,
            radius * 0.14,
            0x44_FFFFFF,
        );
        self.text.draw_text_centered(
            canvas,
            "M",
            RectF::new(rect.x, rect.y - 0.5 * s, rect.width, rect.height),
            FontFace::Semibold,
            (15.0 * s).round(),
            0xFF_FFFFFF,
        );
    }

    fn draw_sidebar_row(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        row: &SidebarRow,
        covered: f32,
        palette: &Palette,
        s: f32,
    ) {
        // Panes Settings does not have yet keep their colours (like macOS); only their labels
        // recede.
        let icon_size = (21.0 * s).round();
        let icon = RectF::new(
            if layout.compact {
                row.rect.center_x() - icon_size * 0.5
            } else {
                row.rect.x + (9.0 * s).round()
            },
            row.rect.center_y() - icon_size * 0.5,
            icon_size,
            icon_size,
        );
        draw_sidebar_tile(canvas, icon, row.color, s);
        self.blit_glyph(
            canvas,
            row.glyph,
            (15.0 * s).round() as u32,
            icon.center_x(),
            icon.center_y(),
            0xFF_FFFFFF,
        );
        if layout.compact {
            return;
        }
        let resting = if row.page.is_some() {
            palette.primary
        } else {
            with_alpha(palette.primary, 0.55)
        };
        let text_color = blend_straight(resting, 0xFF_FFFFFF, covered);
        self.text.draw_text_in_rect(
            canvas,
            row.label,
            RectF::new(
                row.rect.x + (35.0 * s).round(),
                row.rect.y,
                row.rect.width - (40.0 * s).round(),
                row.rect.height,
            ),
            if row.active {
                FontFace::Semibold
            } else {
                FontFace::Regular
            },
            (13.5 * s).round(),
            text_color,
        );
    }

    fn draw_pane(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View,
        palette: &Palette,
        dark: bool,
    ) {
        let s = layout.scale;
        canvas.fill_rect(layout.pane, palette.background);

        // Content scrolls on under the header; `draw_header` fades it out there.
        let scroll_area = RectF::new(
            layout.pane.x,
            layout.pane.y,
            layout.pane.width,
            layout.viewport.bottom() - layout.pane.y,
        );
        let mut content = canvas.with_clip(RenderClip::from_rect_f(scroll_area));
        if content.clip.is_empty() {
            self.draw_header(canvas, layout, view, palette, s);
            return;
        }

        for (_, rect) in &layout.cards {
            if RenderClip::from_rect_f(*rect)
                .intersect(content.clip)
                .is_empty()
            {
                continue;
            }
            let radius = (12.0 * s).round();
            content.fill_rounded_rect(*rect, radius, palette.card);
            // A hairline that catches the light along the top: the grouped box sits on the
            // window instead of being a flat patch of grey.
            content.stroke_rounded_rect_specular(
                *rect,
                radius,
                palette.card_rim,
                palette.card_rim_low,
            );
        }
        if layout.page == Page::Appearance {
            content.fill_rect(layout.appearance_divider, palette.separator);
        }

        for (title, rect) in &layout.sections {
            if RenderClip::from_rect_f(*rect)
                .intersect(content.clip)
                .is_empty()
            {
                continue;
            }
            let standalone = matches!(*title, "Appearance" | "Liquid Glass");
            self.text.draw_text_in_rect(
                &mut content,
                title,
                *rect,
                if standalone {
                    FontFace::Regular
                } else {
                    FontFace::Semibold
                },
                ((if standalone { 14.0 } else { 13.0 }) * s).round(),
                palette.primary,
            );
            if *title == "Material" && rect.width >= 280.0 * s {
                let note = if view.dock_has_optics {
                    "Applied live to the Dock and menus"
                } else {
                    "Tint preview only"
                };
                self.text.draw_text_right(
                    &mut content,
                    note,
                    *rect,
                    FontFace::Regular,
                    (11.0 * s).round(),
                    with_alpha(palette.secondary, 0.75),
                );
            }
        }

        for choice in &layout.interface {
            if RenderClip::from_rect_f(choice_hit(choice))
                .intersect(content.clip)
                .is_empty()
            {
                continue;
            }
            self.draw_interface_tile(&mut content, choice, view, palette, s);
        }
        if layout.page == Page::Appearance
            && !RenderClip::from_rect_f(layout.hero)
                .intersect(content.clip)
                .is_empty()
        {
            self.draw_hero(&mut content, layout.hero, view, palette, s);
        }
        for choice in &layout.modes {
            if RenderClip::from_rect_f(choice_hit(choice))
                .intersect(content.clip)
                .is_empty()
            {
                continue;
            }
            self.draw_mode_tile(&mut content, choice, view, palette, s, dark);
        }
        if layout.page == Page::Appearance {
            self.draw_presets(&mut content, layout, view, palette, s);
        }
        for (index, row) in layout.colors.iter().enumerate() {
            if RenderClip::from_rect_f(row.row)
                .intersect(content.clip)
                .is_empty()
            {
                continue;
            }
            if index > 0 {
                content.fill_rect(
                    RectF::new(row.row.x, row.row.y, row.row.width, (1.0 * s).round()),
                    palette.separator,
                );
            }
            self.draw_color_row(&mut content, row, view, palette, s);
        }
        for row in &layout.sliders {
            if RenderClip::from_rect_f(row.rect)
                .intersect(content.clip)
                .is_empty()
            {
                continue;
            }
            self.draw_slider(&mut content, layout, row, view, palette, s);
        }
        for row in &layout.toggles {
            if RenderClip::from_rect_f(row.rect)
                .intersect(content.clip)
                .is_empty()
            {
                continue;
            }
            self.draw_toggle_row(&mut content, layout, row, view, palette, s);
        }
        for row in &layout.segmented {
            if RenderClip::from_rect_f(row.rect)
                .intersect(content.clip)
                .is_empty()
            {
                continue;
            }
            self.draw_segmented_row(&mut content, row, view, palette, s);
        }

        if layout.max_scroll > 0.0 {
            let height = layout.viewport.height / s;
            let thumb = (height * height / (height + layout.max_scroll)).max(20.0) * s;
            let y = layout.viewport.y
                + (layout.viewport.height - thumb - 12.0 * s).max(0.0)
                    * (layout.scroll / layout.max_scroll);
            let bar = RectF::new(
                layout.pane.right() - (7.0 * s).round(),
                y + 6.0 * s,
                (3.0 * s).round(),
                thumb,
            );
            content.fill_rounded_rect(bar, (2.0 * s).round(), with_alpha(palette.secondary, 0.48));
        }
        self.draw_header(canvas, layout, view, palette, s);
    }

    fn draw_header(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View,
        palette: &Palette,
        s: f32,
    ) {
        // Soft scroll edge: content dissolves into the window surface under the toolbar.
        let fade_start = layout.title.center_y();
        let fade_end = layout.viewport.y + 4.0 * s;
        let top = canvas.clip.y0.max(layout.pane.y as i32);
        let bottom = canvas.clip.y1.min(fade_end.ceil() as i32);
        for y in top..bottom {
            let t = ((y as f32 + 0.5 - fade_start) / (fade_end - fade_start)).clamp(0.0, 1.0);
            let alpha = 0.94 * (1.0 - t * t * (3.0 - 2.0 * t));
            canvas.fill_rect(
                RectF::new(layout.pane.x, y as f32, layout.pane.width, 1.0),
                with_alpha(palette.background, alpha),
            );
        }

        draw_nav_pill(
            canvas,
            &mut self.icons,
            layout.nav_pill,
            layout.nav_back,
            layout.nav_forward,
            view.nav,
            view.appearance.glass,
            palette,
            s,
        );
        self.text.draw_text_in_rect(
            canvas,
            layout.page.title(),
            layout.title,
            FontFace::Semibold,
            (17.0 * s).round(),
            palette.primary,
        );
    }

    fn draw_interface_tile(
        &mut self,
        canvas: &mut Canvas<'_>,
        choice: &TileChoice,
        view: &View,
        palette: &Palette,
        s: f32,
    ) {
        let Control::Interface(theme) = choice.control else {
            return;
        };
        let selected = theme == view.appearance.interface;
        let hovered = view.hovered == Some(choice.control);
        let focused = view.focused && view.keyboard_focus == Some(choice.control);
        let radius = (9.0 * s).round();
        draw_desktop_thumbnail(canvas, choice.tile, theme, s);
        canvas.round_corners(
            choice.tile,
            radius,
            straight_to_premul(palette.card),
        );
        canvas.stroke_rounded_rect_specular(choice.tile, radius, 0x22_FFFFFF, 0x22_000000);
        // The ring goes on after the corner mask, which would otherwise paint over the ring
        // where it crosses the tile's square bounding-box corners.
        draw_thumbnail_ring(
            canvas,
            choice.tile,
            radius,
            selected,
            hovered || focused,
            palette,
            s,
        );
        self.text.draw_text_centered(
            canvas,
            theme.label(),
            choice.label,
            if selected {
                FontFace::Semibold
            } else {
                FontFace::Regular
            },
            (12.0 * s).round(),
            if selected {
                palette.primary
            } else {
                palette.secondary
            },
        );
    }

    fn draw_hero(
        &mut self,
        canvas: &mut Canvas<'_>,
        rect: RectF,
        view: &View,
        palette: &Palette,
        s: f32,
    ) {
        let radius = (12.0 * s).round();
        canvas.fill_rounded_rect(rect, radius, 0xFF_38464B);
        canvas.blit_bitmap(&self.lake, rect, 1.0);

        let profile = view.appearance.glass;
        let mode = view.appearance.glass_mode(view.os_dark);
        let style_dark = mode.is_dark();
        let neutral = if style_dark {
            [0.10, 0.12, 0.16]
        } else {
            [0.94, 0.96, 0.98]
        };
        let [r, g, b] = profile.colorize(neutral, 0.40);
        let alpha = (0.49 + profile.tint(mode) * 0.34 + profile.blur(mode) * 0.027).min(0.93);
        let surface = color_argb(r, g, b, alpha);
        let rim = with_alpha(0xFFFF_FFFF, 0.36 * profile.rim_light_intensity);
        let ink = if style_dark { 0xFF_F4F6FA } else { 0xFF_23272D };

        if rect.width >= 148.0 * s && rect.height >= 66.0 * s {
            let top = rect.y + 8.0 * s;
            let mid = top + 10.0 * s;
            let leading = RectF::new(rect.x + 8.0 * s, top, 45.0 * s, 20.0 * s);
            let address = RectF::new(
                leading.right() + 6.0 * s,
                top,
                rect.right() - leading.right() - 14.0 * s,
                20.0 * s,
            );
            for pill in [leading, address] {
                canvas.draw_rounded_shadow(
                    pill,
                    10.0 * s,
                    3.0 * s,
                    s,
                    with_alpha(0xFF00_0000, 0.24 * profile.shadow_strength),
                );
                canvas.fill_rounded_rect(pill, 10.0 * s, surface);
                canvas.stroke_rounded_rect_specular(pill, 10.0 * s, rim, with_alpha(rim, 0.4));
            }
            for (kind, offset) in [
                (ToolbarIconKind::Back, 13.0),
                (ToolbarIconKind::Forward, 32.0),
            ] {
                self.blit_toolbar(
                    canvas,
                    kind,
                    (10.0 * s).round() as u32,
                    leading.x + offset * s,
                    mid,
                    ink,
                );
            }
            self.blit_toolbar(
                canvas,
                ToolbarIconKind::Search,
                (11.0 * s).round() as u32,
                address.x + 12.0 * s,
                mid,
                ink,
            );
            self.text.draw_text_in_rect(
                canvas,
                "Search",
                RectF::new(
                    address.x + 22.0 * s,
                    top,
                    address.width - 26.0 * s,
                    address.height,
                ),
                FontFace::Regular,
                (10.0 * s).round(),
                ink,
            );
        }
        if rect.height >= 56.0 * s {
            let caption = RectF::new(
                rect.x + 8.0 * s,
                rect.bottom() - 27.0 * s,
                rect.width - 16.0 * s,
                19.0 * s,
            );
            canvas.fill_rounded_rect(caption, 7.0 * s, surface);
            self.text.draw_text_in_rect(
                canvas,
                "Emerald Bay, Lake Tahoe",
                RectF::new(
                    caption.x + 7.0 * s,
                    caption.y,
                    caption.width - 14.0 * s,
                    caption.height,
                ),
                FontFace::Semibold,
                (10.0 * s).round(),
                ink,
            );
        }
        canvas.round_corners(rect, radius, straight_to_premul(palette.card));
        canvas.stroke_rounded_rect_specular(rect, radius, 0x44_FFFFFF, 0x38_000000);
    }

    fn draw_mode_tile(
        &mut self,
        canvas: &mut Canvas<'_>,
        choice: &TileChoice,
        view: &View,
        palette: &Palette,
        s: f32,
        dark: bool,
    ) {
        let Control::Mode(mode) = choice.control else {
            return;
        };
        let selected = mode == view.appearance.glass.style;
        let hovered = view.hovered == Some(choice.control);
        let focused = view.focused && view.keyboard_focus == Some(choice.control);
        let tile = choice.tile;
        let radius = (11.0 * s).round();

        // A miniature desktop: the wallpaper with a menu bar and a Dock in this glass style.
        canvas.fill_rounded_rect(tile, radius, 0xFF_38464B);
        canvas.blit_bitmap(&self.lake, tile, 1.0);
        let bar = RectF::new(tile.x, tile.y, tile.width, (6.0 * s).round());
        let dock_w = (tile.width * 0.62).round();
        let dock = RectF::new(
            (tile.center_x() - dock_w * 0.5).round(),
            tile.bottom() - (14.0 * s).round(),
            dock_w,
            (9.0 * s).round(),
        );
        let glass = |dark: bool, clear: bool| -> (u32, u32) {
            match (dark, clear) {
                (false, false) => (0xC8_F4F6FA, 0xE0_FFFFFF),
                (false, true) => (0x66_FFFFFF, 0xF0_FFFFFF),
                (true, false) => (0xC0_1C1E24, 0x50_FFFFFF),
                (true, true) => (0x70_14161B, 0x70_FFFFFF),
            }
        };
        let paint = |canvas: &mut Canvas<'_>, dark: bool, clear: bool| {
            let (fill, rim) = glass(dark, clear);
            let mut menu = canvas.with_clip(RenderClip::from_rect_f(bar));
            menu.fill_rounded_rect(
                RectF::new(tile.x, tile.y, tile.width, bar.height + radius),
                radius,
                fill,
            );
            canvas.draw_rounded_shadow(dock, dock.height * 0.5, 2.0 * s, 0.5 * s, 0x30_000000);
            canvas.fill_rounded_rect(dock, dock.height * 0.5, fill);
            canvas.stroke_rounded_rect_specular(dock, dock.height * 0.5, rim, with_alpha(rim, 0.3));
            for i in 0..4 {
                let d = (5.0 * s).round();
                let x = dock.x + dock.width * (0.2 + 0.2 * i as f32) - d * 0.5;
                canvas.fill_rounded_rect(
                    RectF::new(x.round(), dock.center_y() - d * 0.5, d, d),
                    (1.5 * s).round(),
                    [0xFF_0A84FF, 0xFF_34C759, 0xFF_FF9F0A, 0xFF_FF453A][i],
                );
            }
        };
        match mode {
            GlassMode::MatchSystem => {
                // Split like the Auto appearance: light glass on the left, dark on the right.
                let half = RectF::new(tile.x, tile.y, (tile.width * 0.5).round(), tile.height);
                paint(
                    &mut canvas.with_clip(RenderClip::from_rect_f(half)),
                    false,
                    false,
                );
                let right = RectF::new(
                    half.right(),
                    tile.y,
                    tile.right() - half.right(),
                    tile.height,
                );
                paint(
                    &mut canvas.with_clip(RenderClip::from_rect_f(right)),
                    true,
                    false,
                );
            }
            GlassMode::LightGlass => paint(canvas, false, false),
            GlassMode::DarkGlass => paint(canvas, true, false),
            GlassMode::DynamicLight => paint(canvas, false, true),
            GlassMode::DynamicDark => paint(canvas, true, true),
        }
        let _ = dark;
        // Mask last, so the photo, menu bar and Dock all share the thumbnail's corners.
        canvas.round_corners(tile, radius, straight_to_premul(palette.card));
        canvas.stroke_rounded_rect_specular(tile, radius, 0x22_FFFFFF, 0x22_000000);
        draw_thumbnail_ring(
            canvas,
            tile,
            radius,
            selected,
            hovered || focused,
            palette,
            s,
        );
        self.text.draw_text_centered(
            canvas,
            mode.label(),
            choice.label,
            if selected {
                FontFace::Semibold
            } else {
                FontFace::Regular
            },
            (10.5 * s).round(),
            if selected {
                palette.primary
            } else {
                palette.secondary
            },
        );
    }

    fn draw_presets(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View,
        palette: &Palette,
        s: f32,
    ) {
        if canvas.is_visible(layout.preset_track) {
            let segments: Vec<Segment<'_>> = layout
                .presets
                .iter()
                .filter_map(|&(control, rect)| match control {
                    Control::Preset(preset) => Some(Segment {
                        rect,
                        label: preset.label(),
                        selected: preset.apply(view.appearance.glass) == view.appearance.glass,
                        hovered: view.hovered == Some(control),
                        focused: view.focused && view.keyboard_focus == Some(control),
                        dimmed: false,
                    }),
                    _ => None,
                })
                .collect();
            draw_segmented_sized(
                canvas,
                &mut self.text,
                layout.preset_track,
                &segments,
                11.0,
                palette,
                s,
            );
        }
        for &(control, rect) in &layout.presets {
            if control == Control::Reset && canvas.is_visible(rect) {
                let hovered = view.hovered == Some(control);
                let pressed = view.pressed == Some(control) && hovered;
                let focused = view.focused && view.keyboard_focus == Some(control);
                draw_button(
                    canvas,
                    &mut self.text,
                    rect,
                    "Reset",
                    ButtonVariant::Secondary,
                    ButtonLook {
                        hovered,
                        pressed,
                        focused,
                        disabled: false,
                    },
                    view.appearance.glass,
                    palette,
                    s,
                );
            }
        }
    }

    /// A label and a segmented control (the preset control's look) in one row.
    fn draw_segmented_row(
        &mut self,
        canvas: &mut Canvas<'_>,
        row: &SegmentedRow,
        view: &View,
        palette: &Palette,
        s: f32,
    ) {
        if row.divider {
            canvas.fill_rect(
                RectF::new(row.rect.x, row.rect.y, row.rect.width, (1.0 * s).round()),
                palette.separator,
            );
        }
        let anims = view.appearance.animations;
        // Genie / Scale only matters while window animations are on.
        let dimmed = !row.enabled
            || row
                .segments
                .iter()
                .any(|(control, _, _)| matches!(control, Control::Minimize(_)))
                && !anims.enabled
            // Which apps each Dock shows only matters with a Dock on every display.
            || row
                .segments
                .iter()
                .any(|(control, _, _)| matches!(control, Control::DockApps(_)))
                && view.appearance.dock.displays == shell_core::DockDisplays::Main
            // The bar's own options only matter while it shows (its language also names the
            // Dock's menus, so that row stays lit).
            || row.segments.iter().any(|(control, _, _)| {
                matches!(
                    control,
                    Control::MenuBarHide(_)
                        | Control::MenuBarDisplays(_)
                        | Control::MenuBarBattery(_)
                        | Control::MenuBarTray(_)
                        | Control::MenuBarClock(_)
                )
            }) && !view.appearance.menu_bar.enabled;
        let fade = |color: u32| {
            if dimmed {
                with_alpha(color, 0.45)
            } else {
                color
            }
        };
        self.text.draw_text_in_rect(
            canvas,
            row.label,
            RectF::new(
                row.rect.x,
                row.rect.y,
                (row.track.x - row.rect.x - 8.0 * s).max(1.0),
                row.rect.height,
            ),
            FontFace::Regular,
            (13.0 * s).round(),
            fade(palette.primary),
        );
        let bar = view.appearance.menu_bar;
        let selected = |control: Control| match control {
            Control::Minimize(MinimizeEffect::Genie) => anims.genie_minimize,
            Control::Minimize(MinimizeEffect::Scale) => !anims.genie_minimize,
            Control::Unavailable(option) => option.is_on(),
            Control::DockHide(mode) => view.appearance.dock.hide_mode == mode,
            Control::DockDisplays(displays) => view.appearance.dock.displays == displays,
            Control::DockApps(scope) => view.appearance.dock.apps_scope == scope,
            Control::MenuBarHide(full_screen) => bar.auto_hide_fullscreen == full_screen,
            Control::MenuBarDisplays(all) => bar.multi_monitor == all,
            Control::MenuBarBattery(mode) => bar.show_battery == mode,
            Control::MenuBarTray(mode) => bar.show_tray == mode,
            Control::MenuBarClock(format) => bar.clock_24h == format,
            Control::MenuBarLanguage(language) => bar.language == language,
            _ => false,
        };
        let segments: Vec<Segment<'_>> = row
            .segments
            .iter()
            .map(|&(control, label, rect)| Segment {
                rect,
                label,
                selected: selected(control),
                hovered: row.enabled && view.hovered == Some(control),
                focused: row.enabled && view.focused && view.keyboard_focus == Some(control),
                dimmed,
            })
            .collect();
        draw_segmented(canvas, &mut self.text, row.track, &segments, palette, s);
    }

    fn draw_color_row(
        &mut self,
        canvas: &mut Canvas<'_>,
        row: &ColorRow,
        view: &View,
        palette: &Palette,
        s: f32,
    ) {
        let current = match row.kind {
            ColorKind::Accent => view.appearance.accent,
            ColorKind::Tint => view.appearance.glass.tint_color,
        };
        let label_right = row
            .swatches
            .first()
            .map_or(row.row.center_x(), |(_, rect)| rect.x);
        self.text.draw_text_in_rect(
            canvas,
            row.label,
            RectF::new(
                row.row.x,
                row.row.y,
                (label_right - row.row.x - 8.0 * s).max(1.0),
                row.row.height,
            ),
            FontFace::Regular,
            (13.0 * s).round(),
            palette.primary,
        );
        self.text.draw_text_right(
            canvas,
            current.label(),
            RectF::new(
                row.row.right() - (74.0 * s).round(),
                row.row.y,
                (64.0 * s).round(),
                row.row.height,
            ),
            FontFace::Regular,
            (12.0 * s).round(),
            palette.secondary,
        );
        for &(control, rect) in &row.swatches {
            let color = match control {
                Control::Accent(color) | Control::Tint(color) => color,
                _ => continue,
            };
            draw_swatch(
                canvas,
                rect.center_x(),
                rect.center_y(),
                color,
                color == current,
                view.hovered == Some(control),
                view.focused && view.keyboard_focus == Some(control),
                palette,
                s,
            );
        }
    }

    fn draw_toggle_row(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        row: &ToggleRow,
        view: &View,
        palette: &Palette,
        s: f32,
    ) {
        if row.divider {
            canvas.fill_rect(
                RectF::new(row.rect.x, row.rect.y, row.rect.width, (1.0 * s).round()),
                palette.separator,
            );
        }
        let Some((checked, dimmed)) = row.control.toggle_state(&view.appearance) else {
            return;
        };
        let hovered = row.enabled && view.hovered == Some(row.control);
        let focused = row.enabled && view.focused && view.keyboard_focus == Some(row.control);

        let track = layout.switch_rect(row.rect);
        let text_w = (track.x - row.rect.x - 12.0 * s).max(1.0);
        let title_rect = if row.subtitle.is_empty() {
            RectF::new(row.rect.x, row.rect.y, text_w, row.rect.height)
        } else {
            RectF::new(row.rect.x, row.rect.y + 8.0 * s, text_w, 18.0 * s)
        };
        let sub_rect = RectF::new(row.rect.x, row.rect.y + 27.0 * s, text_w, 16.0 * s);

        let title_color = if dimmed {
            with_alpha(palette.primary, 0.45)
        } else {
            palette.primary
        };
        let sub_color = if dimmed {
            with_alpha(palette.secondary, 0.42)
        } else {
            with_alpha(palette.secondary, 0.82)
        };
        self.text.draw_text_in_rect(
            canvas,
            row.label,
            title_rect,
            FontFace::Regular,
            (13.0 * s).round(),
            title_color,
        );
        if !row.subtitle.is_empty() {
            self.text.draw_text_in_rect(
                canvas,
                row.subtitle,
                sub_rect,
                FontFace::Regular,
                (11.0 * s).round(),
                sub_color,
            );
        }
        let motion = view
            .switch_motion
            .filter(|motion| motion.control == row.control);
        let (position, morph, stretch) = motion
            .map_or((if checked { 1.0 } else { 0.0 }, 0.0, 0.0), |m| {
                (m.position, m.morph, m.stretch)
            });
        draw_switch(
            canvas,
            track,
            SwitchLook {
                position,
                morph,
                stretch,
                hovered,
                focused,
                dimmed,
            },
            view.appearance.glass,
            palette,
            s,
        );
    }

    fn draw_slider(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        row: &SliderRow,
        view: &View,
        palette: &Palette,
        s: f32,
    ) {
        if row.divider {
            canvas.fill_rect(
                RectF::new(row.rect.x, row.rect.y, row.rect.width, (1.0 * s).round()),
                palette.separator,
            );
        }
        let fraction = row.id.fraction(&view.appearance, view.os_dark);
        // Drawn dimmed while the other settings make it change nothing; it still moves.
        let dimmed = !row.id.matters(&view.appearance);
        let fade = |color: u32| {
            if dimmed {
                with_alpha(color, 0.45)
            } else {
                color
            }
        };
        let track = layout.slider_track(row.rect);
        // Label, rail and value share one line; the captions sit under the rail's ends.
        let line = RectF::new(row.rect.x, track.y - 10.0 * s, row.rect.width, 20.0 * s);
        let label = RectF::new(
            line.x,
            line.y,
            (track.x - row.rect.x - 10.0 * s).max(1.0),
            line.height,
        );
        self.text.draw_text_in_rect(
            canvas,
            row.id.label(),
            label,
            FontFace::Regular,
            (13.0 * s).round(),
            fade(palette.primary),
        );
        // Tahoe slider: a thin capsule track with faint ticks and a white capsule knob that,
        // while dragged, swells into a Liquid Glass lens over the track and springs back.
        let (morph, stretch) = match view.slider_motion {
            Some(motion) if motion.id == row.id => (motion.morph, motion.stretch),
            _ => (0.0, 0.0),
        };
        let rail_h = (4.0 * s).round().max(2.0);
        let rail = RectF::new(
            track.x,
            (track.y - rail_h * 0.5).round(),
            track.width,
            rail_h,
        );
        let (low, high) = row.id.captions();
        let caption = RectF::new(rail.x, rail.bottom() + 9.0 * s, rail.width, 15.0 * s);
        let caption_color = fade(with_alpha(palette.secondary, 0.9));
        self.text.draw_text_in_rect(
            canvas,
            low,
            caption,
            FontFace::Regular,
            (11.0 * s).round(),
            caption_color,
        );
        self.text.draw_text_right(
            canvas,
            high,
            caption,
            FontFace::Regular,
            (11.0 * s).round(),
            caption_color,
        );
        draw_slider_track_and_knob(
            canvas,
            rail,
            SliderLook {
                fraction,
                morph,
                stretch,
                focused: view.focused && view.keyboard_focus == Some(Control::Slider(row.id)),
                dimmed,
                ticks: 8,
            },
            view.appearance.glass,
            palette,
            s,
        );
        let text = row.id.value_text(&view.appearance, view.os_dark);
        self.text.draw_text_right(
            canvas,
            &text,
            RectF::new(
                track.right(),
                line.y,
                (row.rect.right() - track.right()).max(1.0),
                line.height,
            ),
            FontFace::Regular,
            (12.5 * s).round(),
            fade(palette.secondary),
        );
    }

    fn blit_glyph(
        &mut self,
        canvas: &mut Canvas<'_>,
        glyph: SidebarGlyph,
        size: u32,
        cx: f32,
        cy: f32,
        color: u32,
    ) {
        let mask = self
            .glyphs
            .entry((glyph, size))
            .or_insert_with(|| glyphs::mask(glyph, size));
        let side = size as i32;
        let x = (cx - side as f32 * 0.5).round() as i32;
        let y = (cy - side as f32 * 0.5).round() as i32;
        canvas.blit_alpha_mask(mask, size as usize, size as usize, x, y, color);
    }

    fn blit_toolbar(
        &mut self,
        canvas: &mut Canvas<'_>,
        icon: ToolbarIconKind,
        size: u32,
        cx: f32,
        cy: f32,
        color: u32,
    ) {
        blit_toolbar_icon(canvas, &mut self.icons, icon, size, cx, cy, color);
    }
}

fn draw_desktop_thumbnail(canvas: &mut Canvas<'_>, rect: RectF, theme: InterfaceTheme, s: f32) {
    match theme {
        InterfaceTheme::Light => draw_desktop(canvas, rect, false, s),
        InterfaceTheme::Dark => draw_desktop(canvas, rect, true, s),
        InterfaceTheme::Auto => {
            let split = rect.center_x().round();
            let light = RectF::new(rect.x, rect.y, split - rect.x, rect.height);
            let dark = RectF::new(split, rect.y, rect.right() - split, rect.height);
            draw_desktop(
                &mut canvas.with_clip(RenderClip::from_rect_f(light)),
                rect,
                false,
                s,
            );
            draw_desktop(
                &mut canvas.with_clip(RenderClip::from_rect_f(dark)),
                rect,
                true,
                s,
            );
        }
    }
}

fn draw_desktop(canvas: &mut Canvas<'_>, rect: RectF, dark: bool, s: f32) {
    let (sky, wave, water, window, sidebar, line) = if dark {
        (
            0xFF_183D75,
            0xFF_2452A2,
            0xFF_14244C,
            0xFF_303443,
            0xFF_24293B,
            0xFF_727786,
        )
    } else {
        (
            0xFF_84C4ED,
            0xFF_438FD3,
            0xFF_1D67AB,
            0xFF_FFFFFF,
            0xFF_E2ECF4,
            0xFF_B0BAC3,
        )
    };
    let radius = 4.0 * s;
    canvas.fill_rounded_rect(rect, radius, sky);
    let band = RectF::new(
        rect.x,
        rect.y + rect.height * 0.25,
        rect.width,
        rect.height * 0.62,
    );
    canvas.fill_rounded_rect(band, rect.height * 0.19, wave);
    let lower = RectF::new(
        rect.x,
        rect.y + rect.height * 0.57,
        rect.width,
        rect.height * 0.43,
    );
    canvas.fill_rounded_rect(lower, radius, water);

    let mini = RectF::new(
        rect.x + rect.width * 0.16,
        rect.y + rect.height * 0.29,
        rect.width * 0.68,
        rect.height * 0.52,
    );
    canvas.draw_rounded_shadow(mini, 2.5 * s, 2.0 * s, s, 0x50_000000);
    canvas.fill_rounded_rect(mini, 2.5 * s, window);
    let mini_sidebar = RectF::new(
        mini.x + s,
        mini.y + s,
        mini.width * 0.28,
        mini.height - 2.0 * s,
    );
    canvas.fill_rounded_rect(mini_sidebar, 2.0 * s, sidebar);
    for (i, dot) in [0xFF_FF5F57, 0xFF_FEBC2E, 0xFF_28C840]
        .into_iter()
        .enumerate()
    {
        canvas.fill_circle(
            mini.x + (3.0 + 2.3 * i as f32) * s,
            mini.y + 3.0 * s,
            0.65 * s,
            dot,
        );
    }
    for (i, fraction) in [0.53, 0.43, 0.49].into_iter().enumerate() {
        canvas.fill_rounded_rect(
            RectF::new(
                mini.x + mini.width * 0.38,
                mini.y + mini.height * (0.33 + 0.19 * i as f32),
                mini.width * fraction,
                1.0 * s,
            ),
            0.5 * s,
            line,
        );
    }
    let dock = RectF::new(
        rect.x + rect.width * 0.22,
        rect.bottom() - 5.5 * s,
        rect.width * 0.56,
        4.0 * s,
    );
    canvas.fill_rounded_rect(dock, 2.0 * s, 0x66_E8F3FF);
    for (i, color) in [
        0xFF_83C9FF,
        0xFF_49A5EF,
        0xFF_74CD99,
        0xFF_F6BA66,
        0xFF_DCB7EF,
    ]
    .into_iter()
    .enumerate()
    {
        canvas.fill_circle(
            dock.x + dock.width * (i as f32 + 1.0) / 6.0,
            dock.center_y(),
            1.2 * s,
            color,
        );
    }
}

fn lake_preview() -> IconBitmap {
    // Emerald Bay, Lake Tahoe, California. 2015 — Eric Philbin, CC0 1.0.
    // https://commons.wikimedia.org/wiki/File:Emerald_Bay,_Lake_Tahoe,_California._2015.jpg
    const WIDTH: usize = 480;
    const HEIGHT: usize = 264;
    const PHOTO: &[u8; WIDTH * HEIGHT * 3] = include_bytes!("emerald-bay.bgr");
    let mut pixels = vec![0; WIDTH * HEIGHT];
    Canvas::new(&mut pixels, WIDTH, HEIGHT).fill_rounded_rect(
        RectF::new(0.0, 0.0, WIDTH as f32, HEIGHT as f32),
        15.0,
        u32::MAX,
    );
    for (pixel, bgr) in pixels.iter_mut().zip(PHOTO.as_chunks::<3>().0) {
        let alpha = *pixel >> 24;
        let premultiply = |c| (u32::from(c) * alpha + 127) / 255;
        *pixel = (alpha << 24)
            | (premultiply(bgr[2]) << 16)
            | (premultiply(bgr[1]) << 8)
            | premultiply(bgr[0]);
    }
    IconBitmap::new(WIDTH as u32, HEIGHT as u32, pixels)
}

fn choice_hit(choice: &TileChoice) -> RectF {
    RectF::new(
        choice.tile.x,
        choice.tile.y,
        choice.tile.width,
        choice.label.bottom() - choice.tile.y,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use mako_chrome::ChromeAnimSnapshot;
    use mako_ui::color::adaptive_veil;

    #[test]
    fn sidebar_veil_thickens_only_where_the_wallpaper_fights_the_theme() {
        let alpha =
            |panel: u32, dark: bool, luma: Option<f32>| adaptive_veil(panel, dark, luma) >> 24;
        let dark_panel = 0x40_1C1C20;
        assert_eq!(alpha(dark_panel, true, None), 0x40);
        assert_eq!(
            alpha(dark_panel, true, Some(0.1)),
            0x40,
            "dark wallpaper: stay clear"
        );
        assert_eq!(
            alpha(dark_panel, true, Some(1.0)),
            (0.72f32 * 255.0).round() as u32
        );
        let light_panel = 0x8C_F4F4F6;
        assert_eq!(
            alpha(light_panel, false, Some(0.9)),
            0x8C,
            "bright wallpaper: stay clear"
        );
        assert_eq!(
            alpha(light_panel, false, Some(0.0)),
            (0.88f32 * 255.0).round() as u32
        );
        assert_eq!(
            adaptive_veil(dark_panel, true, Some(1.0)) & 0xFF_FFFF,
            0x1C1C20
        );
    }
    use crate::finder_fonts::Win32FontSource;
    use shell_ports::FontSourcePort;

    #[test]
    fn sidebar_search_stays_legible_over_black_and_white_in_both_layouts() {
        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        for width in [500, 780] {
            let layout = Layout::new(width, 720, 1.0, 0.0, Page::Appearance);
            let search = layout.search;
            for dark in [false, true] {
                let palette = Palette::new(dark);
                for background in [0xFF_000000, 0xFF_FFFFFF] {
                    let mut frame = vec![background; width as usize * 720];
                    scene.draw_search(
                        &mut Canvas::new(&mut frame, width as usize, 720),
                        &layout,
                        &palette,
                        1.0,
                    );
                    let luminance = |x: usize, y: usize| {
                        let pixel = frame[y * width as usize + x];
                        let linear = |shift: u32| {
                            let channel = ((pixel >> shift) & 255) as f32 / 255.0;
                            if channel <= 0.04045 {
                                channel / 12.92
                            } else {
                                ((channel + 0.055) / 1.055).powf(2.4)
                            }
                        };
                        linear(16) * 0.2126 + linear(8) * 0.7152 + linear(0) * 0.0722
                    };
                    let pill = luminance(search.right() as usize - 4, search.center_y() as usize);
                    let best_contrast = |left, right| {
                        let mut best = 1.0_f32;
                        for y in search.y as usize + 7..search.bottom() as usize - 7 {
                            for x in left..right {
                                let ink = luminance(x, y);
                                best = best.max((ink.max(pill) + 0.05) / (ink.min(pill) + 0.05));
                            }
                        }
                        best
                    };
                    let left = search.x as usize;
                    assert!(
                        best_contrast(left + 6, left + 23) >= 3.0,
                        "search icon, width={width}, dark={dark}, background={background:08X}"
                    );
                    if !layout.compact {
                        assert!(
                            best_contrast(left + 26, left + 75) >= 4.5,
                            "search text, dark={dark}, background={background:08X}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn settings_rasterizes_opaque_cards_and_a_translucent_sidebar_offscreen() {
        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        for dpi in [1.0, 1.25, 1.5, 2.0] {
            for interface in [InterfaceTheme::Light, InterfaceTheme::Dark] {
                let (w, h) = ((780.0 * dpi) as u32, (720.0 * dpi) as u32);
                let layout = Layout::new(w, h, dpi, 0.0, Page::Appearance);
                let mut view = View {
                    focused: true,
                    dock_has_optics: true,
                    ..View::default()
                };
                view.appearance.interface = interface;
                view.lights.state.on_focus_changed(true);
                view.lights.anim = ChromeAnimSnapshot::from_state(&view.lights.state);
                let mut frame = vec![0; w as usize * h as usize];
                scene.draw(
                    &mut Canvas::new(&mut frame, w as usize, h as usize),
                    &layout,
                    &view,
                    true,
                    ScreenRect::new(0, 0, w as i32, h as i32),
                );
                let pixel = |x: f32, y: f32| frame[y as usize * w as usize + x as usize];
                let color = pixel(
                    layout.lights.close.center_x(),
                    layout.lights.close.center_y(),
                );
                let dark = interface == InterfaceTheme::Dark;
                let palette = Palette::new(dark);
                // One translucent material from the window's left, top and bottom edges
                // to the content pane: no card nested inside the window.
                let bottom = layout.pane.height - 2.0;
                let veil = straight_to_premul(palette.panel);
                for (x, y) in [
                    (1.0, 1.0),
                    (1.0, bottom),
                    (layout.sidebar.center_x(), bottom),
                    (layout.pane.x - 3.0, bottom),
                ] {
                    assert_eq!(
                        pixel(x, y) >> 24,
                        veil >> 24,
                        "translucent sidebar at ({x}, {y})"
                    );
                }
                assert!(veil >> 24 < 255);
                assert_eq!(pixel(layout.pane.x + 3.0, bottom) >> 24, 255);
                let label = layout.sections[0].1;
                assert_eq!(
                    pixel(label.x + 3.0, layout.interface[0].tile.bottom() - 2.0),
                    if interface == InterfaceTheme::Dark {
                        0xFF_2A2A2C
                    } else {
                        0xFF_F2F2F2
                    },
                    "the Appearance row is on the same card as the preview and tint"
                );
                // `mako-chrome` shades the close light with a glass gradient: opaque and red.
                let [b, g, r, a] = color.to_le_bytes();
                assert_eq!(a, 255);
                assert!(
                    r > 0xE0 && g < 0x90 && b < 0x90,
                    "close light {color:#010x}"
                );
                assert_eq!(pixel(layout.pane.center_x(), 11.0) >> 24, 255);
                let active = layout
                    .sidebar_rows
                    .iter()
                    .find(|row| row.active)
                    .expect("Appearance row");
                assert_eq!(
                    pixel(active.rect.right() - 4.0, active.rect.center_y()),
                    palette.blue_row
                );
                assert!(layout.search.width > 0.0);
                assert!(!layout.interface.is_empty());
                let wifi = &layout.sidebar_rows[0];
                let icon_left = (wifi.rect.x + 9.0 * dpi) as usize;
                let icon_top = (wifi.rect.center_y() - 10.0 * dpi) as usize;
                let icon_side = (20.0 * dpi) as usize;
                let glyph_visible = frame
                    .chunks_exact(w as usize)
                    .skip(icon_top)
                    .take(icon_side)
                    .flat_map(|row| row.iter().skip(icon_left).take(icon_side))
                    .any(|pixel| (pixel >> 16) & 255 > 120);
                assert!(glyph_visible, "sidebar squircles must show their glyph");
                assert!(
                    frame
                        .iter()
                        .all(|p| [0, 8, 16].into_iter().all(|i| ((p >> i) & 255) <= p >> 24))
                );
            }
        }
    }
}
