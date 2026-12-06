use std::collections::HashMap;

use finder_core::FinderTheme;
use finder_render::{
    chrome::draw_traffic_lights,
    icons::{MacIconAtlas, ToolbarIconKind},
    primitives::{Canvas, ClipRect as RenderClip},
    text::{FontFace, TextEngine},
};
use shell_core::{
    AccentColor, Appearance, GlassMode, GlassParameter, IconBitmap, InterfaceTheme, ScreenRect,
};
use shell_ports::SystemFonts;
use shell_ui::RectF;

use super::glyphs::{self, SidebarGlyph};
use super::layout::{
    ColorKind, ColorRow, Control, Layout, SidebarRow, SliderRow, TileChoice, ToggleRow,
};

#[derive(Default)]
pub(super) struct View {
    pub appearance: Appearance,
    pub os_dark: bool,
    pub dock_has_optics: bool,
    pub focused: bool,
    pub lights_hovered: bool,
    pub hovered: Option<Control>,
    pub keyboard_focus: Option<Control>,
}

pub(super) struct Scene {
    text: TextEngine,
    icons: MacIconAtlas,
    glyphs: HashMap<(SidebarGlyph, u32), Vec<u8>>,
    lake: IconBitmap,
}

#[derive(Clone, Copy)]
struct Palette {
    background: u32,
    sidebar: u32,
    sidebar_edge: u32,
    sidebar_label_shade: u32,
    navigation: u32,
    card: u32,
    border: u32,
    control: u32,
    control_hover: u32,
    selected_fill: u32,
    separator: u32,
    track: u32,
    knob: u32,
    blue: u32,
    blue_row: u32,
    search: u32,
    primary: u32,
    secondary: u32,
}

impl Scene {
    pub fn new(fonts: &SystemFonts) -> Self {
        Self {
            text: TextEngine::from_system_fonts(fonts),
            icons: MacIconAtlas::new(),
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
        let finder = if dark {
            FinderTheme::dark()
        } else {
            FinderTheme::light()
        };
        let palette = Palette::new(&finder, dark);
        let damage = RectF::new(
            damage.x as f32,
            damage.y as f32,
            damage.width as f32,
            damage.height as f32,
        );
        let mut canvas = frame.with_clip(RenderClip::from_rect_f(damage));
        if damage.x < layout.pane.x {
            self.draw_sidebar(&mut canvas, layout, view, &finder, &palette, backdrop);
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
        finder: &FinderTheme,
        palette: &Palette,
        backdrop: bool,
    ) {
        let s = layout.scale;
        let column = RectF::new(0.0, 0.0, layout.pane.x, layout.pane.height);
        let mut sidebar_canvas = canvas.with_clip(RenderClip::from_rect_f(column));
        let canvas = &mut sidebar_canvas;
        if backdrop {
            // Finder's HostBackdrop already supplies the tint and blur.
            canvas.clear_rect(column);
            if !layout.compact {
                // Feather the contrast layer horizontally, leaving the edges and the
                // open area beside the labels on the full-strength native backdrop.
                let start = layout.sidebar.x + 15.0 * s;
                let solid_start = start + 23.0 * s;
                let solid_end = layout.sidebar.x + 156.0 * s;
                let end = layout.sidebar.right();
                let left = canvas.clip.x0.max(start.floor() as i32);
                let right = canvas.clip.x1.min(end.ceil() as i32);
                for x in left..right {
                    let center = x as f32 + 0.5;
                    let fade_in = (center - start) / (solid_start - start);
                    let fade_out = (end - center) / (end - solid_end);
                    let t = fade_in.min(fade_out).clamp(0.0, 1.0);
                    canvas.fill_rect(
                        RectF::new(x as f32, column.y, 1.0, column.height),
                        with_alpha(palette.sidebar_label_shade, t * t * (3.0 - 2.0 * t)),
                    );
                }
            }
        } else {
            canvas.fill_rect(column, palette.sidebar);
        }

        self.icons.ensure_scale(s);
        draw_traffic_lights(
            canvas,
            &mut self.icons,
            &layout.lights,
            finder,
            view.focused,
            view.lights_hovered,
        );
        self.draw_search(canvas, layout, palette, s);
        self.draw_profile(canvas, layout, palette, s);
        for row in &layout.sidebar_rows {
            if row.rect.bottom() <= layout.sidebar.bottom() - 4.0 * s {
                self.draw_sidebar_row(canvas, layout, row, palette, s);
            }
        }
    }

    fn draw_search(&mut self, canvas: &mut Canvas<'_>, layout: &Layout, palette: &Palette, s: f32) {
        let search = layout.search;
        let radius = (search.height * 0.5).round();
        canvas.fill_rounded_rect(search, radius, palette.search);
        let icon_size = (13.0 * s).round() as u32;
        let icon_x = if layout.compact {
            search.center_x()
        } else {
            search.x + (13.0 * s).round()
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
                    search.x + (26.0 * s).round(),
                    search.y,
                    search.width - (34.0 * s).round(),
                    search.height,
                ),
                FontFace::Regular,
                (12.5 * s).round(),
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
            (11.5 * s).round(),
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
        palette: &Palette,
        s: f32,
    ) {
        if row.active {
            canvas.fill_rounded_rect(row.rect, (7.0 * s).round(), palette.blue_row);
        }
        let icon_alpha = if row.active { 1.0 } else { 0.83 };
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
        let radius = (5.5 * s).round();
        canvas.draw_rounded_shadow(icon, radius, 2.0 * s, s, 0x32_000000);
        canvas.fill_rounded_rect(icon, radius, with_alpha(row.color, icon_alpha));
        canvas.stroke_rounded_rect_specular(icon, radius, 0x60_FFFFFF, 0x26_000000);
        self.blit_glyph(
            canvas,
            row.glyph,
            (15.0 * s).round() as u32,
            icon.center_x(),
            icon.center_y(),
            if row.active { 0xFF_FFFFFF } else { 0xE6_FFFFFF },
        );
        if layout.compact {
            return;
        }
        let text_color = if row.active {
            0xFF_FFFFFF
        } else {
            with_alpha(palette.primary, 0.90)
        };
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
        canvas.fill_rect(
            RectF::new(layout.pane.x, 0.0, 1.0, layout.pane.height),
            palette.sidebar_edge,
        );
        self.draw_header(canvas, layout, palette, s);

        let mut content = canvas.with_clip(RenderClip::from_rect_f(layout.viewport));
        if content.clip.is_empty() {
            return;
        }

        for (_, rect) in &layout.cards {
            if RenderClip::from_rect_f(*rect)
                .intersect(content.clip)
                .is_empty()
            {
                continue;
            }
            content.fill_rounded_rect(*rect, (12.0 * s).round(), palette.card);
        }
        content.fill_rect(layout.appearance_divider, palette.separator);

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
                ((if standalone { 13.5 } else { 12.0 }) * s).round(),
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
                    (9.5 * s).round(),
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
        if !RenderClip::from_rect_f(layout.hero)
            .intersect(content.clip)
            .is_empty()
        {
            self.draw_hero(&mut content, layout.hero, view, s);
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
        for (control, rect) in &layout.presets {
            if RenderClip::from_rect_f(*rect)
                .intersect(content.clip)
                .is_empty()
            {
                continue;
            }
            self.draw_preset(&mut content, *control, *rect, view, palette, s);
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
            self.draw_toggle_row(&mut content, row, view, palette, s);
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
    }

    fn draw_header(&mut self, canvas: &mut Canvas<'_>, layout: &Layout, palette: &Palette, s: f32) {
        let radius = (layout.nav_pill.height * 0.5).round();
        let pill = layout.nav_pill;
        canvas.fill_rounded_rect(pill, radius, palette.navigation);
        canvas.fill_rect(
            RectF::new(
                pill.center_x().round(),
                pill.y + 8.0 * s,
                1.0,
                pill.height - 16.0 * s,
            ),
            with_alpha(palette.secondary, 0.15),
        );
        for (kind, x) in [
            (ToolbarIconKind::Back, 0.25),
            (ToolbarIconKind::Forward, 0.75),
        ] {
            self.blit_toolbar(
                canvas,
                kind,
                (13.0 * s).round() as u32,
                pill.x + pill.width * x,
                pill.center_y(),
                with_alpha(palette.secondary, 0.55),
            );
        }
        self.text.draw_text_in_rect(
            canvas,
            "Appearance",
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
        let frame = if selected {
            palette.blue
        } else if hovered {
            with_alpha(palette.blue, 0.45)
        } else {
            palette.border
        };
        canvas.fill_rounded_rect(choice.tile, (7.0 * s).round(), frame);
        let inset = if selected { 2.0 * s } else { 1.0 * s };
        let inner = inset_rect(choice.tile, inset);
        canvas.fill_rounded_rect(inner, (5.5 * s).round(), palette.background);
        let preview = inset_rect(inner, 0.75 * s);
        draw_desktop_thumbnail(canvas, preview, theme, s);
        if focused && !selected {
            canvas.stroke_rounded_rect_specular(
                choice.tile,
                (7.0 * s).round(),
                palette.blue,
                palette.blue,
            );
        }
        self.text.draw_text_centered(
            canvas,
            theme.label(),
            choice.label,
            if selected {
                FontFace::Semibold
            } else {
                FontFace::Regular
            },
            (11.5 * s).round(),
            if selected {
                palette.primary
            } else {
                palette.secondary
            },
        );
    }

    fn draw_hero(&mut self, canvas: &mut Canvas<'_>, rect: RectF, view: &View, s: f32) {
        let radius = (8.0 * s).round();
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
        let frame = if selected {
            palette.blue
        } else if hovered {
            with_alpha(palette.blue, 0.40)
        } else {
            palette.border
        };
        canvas.fill_rounded_rect(choice.tile, (6.0 * s).round(), frame);
        let inner = inset_rect(choice.tile, if selected { 2.0 * s } else { 1.0 * s });
        canvas.fill_rounded_rect(inner, (4.5 * s).round(), palette.card);
        let preview = inset_rect(inner, 1.0 * s);
        let style_dark = match mode {
            GlassMode::MatchSystem => dark,
            GlassMode::LightGlass | GlassMode::DynamicLight => false,
            GlassMode::DarkGlass | GlassMode::DynamicDark => true,
        };
        let base = if style_dark { 0xFF_202B3A } else { 0xFF_EAF4FB };
        canvas.fill_rounded_rect(preview, (4.0 * s).round(), base);
        if mode == GlassMode::MatchSystem {
            canvas.fill_rounded_rect(
                RectF::new(
                    preview.center_x(),
                    preview.y,
                    preview.width * 0.5,
                    preview.height,
                ),
                (4.0 * s).round(),
                if dark { 0xFF_EAF4FB } else { 0xFF_202B3A },
            );
        } else if matches!(mode, GlassMode::DynamicLight | GlassMode::DynamicDark) {
            canvas.fill_rounded_rect(
                RectF::new(
                    preview.x + preview.width * 0.56,
                    preview.y,
                    preview.width * 0.40,
                    preview.height,
                ),
                (4.0 * s).round(),
                with_alpha(if style_dark { 0xFF_EAF4FB } else { 0xFF_202B3A }, 0.55),
            );
        }
        let cap = RectF::new(
            preview.x + preview.width * 0.18,
            preview.y + preview.height * 0.30,
            preview.width * 0.64,
            preview.height * 0.40,
        );
        canvas.fill_rounded_rect(cap, cap.height * 0.5, 0x55_FFFFFF);
        canvas.stroke_rounded_rect_specular(cap, cap.height * 0.5, 0xAA_FFFFFF, 0x44_FFFFFF);
        if focused && !selected {
            canvas.stroke_rounded_rect_specular(
                choice.tile,
                (6.0 * s).round(),
                palette.blue,
                palette.blue,
            );
        }
        self.text.draw_text_centered(
            canvas,
            mode.label(),
            choice.label,
            if selected {
                FontFace::Semibold
            } else {
                FontFace::Regular
            },
            (9.5 * s).round(),
            if selected {
                palette.primary
            } else {
                palette.secondary
            },
        );
    }

    fn draw_preset(
        &mut self,
        canvas: &mut Canvas<'_>,
        control: Control,
        rect: RectF,
        view: &View,
        palette: &Palette,
        s: f32,
    ) {
        let (label, selected) = match control {
            Control::Preset(preset) => (
                preset.label(),
                preset.apply(view.appearance.glass) == view.appearance.glass,
            ),
            Control::Reset => ("Reset", false),
            _ => return,
        };
        let hovered = view.hovered == Some(control);
        let focused = view.focused && view.keyboard_focus == Some(control);
        let fill = if selected {
            palette.selected_fill
        } else if hovered {
            palette.control_hover
        } else {
            palette.control
        };
        let border = if selected || focused {
            palette.blue
        } else {
            palette.border
        };
        canvas.fill_rounded_rect(rect, (6.0 * s).round(), fill);
        canvas.stroke_rounded_rect_specular(rect, (6.0 * s).round(), border, border);
        self.text.draw_text_centered(
            canvas,
            label,
            rect,
            if selected {
                FontFace::Semibold
            } else {
                FontFace::Regular
            },
            (10.5 * s).round(),
            if selected {
                palette.blue
            } else {
                palette.primary
            },
        );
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
            (12.5 * s).round(),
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
            (10.5 * s).round(),
            palette.secondary,
        );
        for &(control, rect) in &row.swatches {
            let color = match control {
                Control::Accent(color) | Control::Tint(color) => color,
                _ => continue,
            };
            let selected = color == current;
            let hovered = view.hovered == Some(control);
            let (cx, cy) = (rect.center_x(), rect.center_y());
            if selected {
                canvas.fill_circle(cx, cy, (9.0 * s).round(), palette.blue);
                canvas.fill_circle(cx, cy, (7.6 * s).round(), palette.card);
            } else if hovered {
                canvas.fill_circle(cx, cy, (8.6 * s).round(), with_alpha(palette.blue, 0.30));
            }
            let radius = (6.8 * s).round();
            draw_color_dot(canvas, cx, cy, radius, color);
            if !selected && view.focused && view.keyboard_focus == Some(control) {
                canvas.fill_circle(cx, cy, (9.0 * s).round(), with_alpha(palette.blue, 0.45));
                draw_color_dot(canvas, cx, cy, radius, color);
            }
        }
    }

    fn draw_toggle_row(
        &mut self,
        canvas: &mut Canvas<'_>,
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
        let anims = view.appearance.animations;
        let (checked, dimmed) = match row.control {
            Control::ToggleAnimations => (anims.enabled, false),
            Control::ToggleGenie => (anims.genie_minimize, !anims.enabled),
            Control::ToggleTopScale => (anims.top_scale_transitions, !anims.enabled),
            _ => return,
        };
        let hovered = view.hovered == Some(row.control);
        let focused = view.focused && view.keyboard_focus == Some(row.control);

        let switch_w = (36.0 * s).round();
        let switch_h = (20.0 * s).round();
        let switch_rect = RectF::new(
            row.rect.right() - switch_w,
            row.rect.center_y() - switch_h * 0.5,
            switch_w,
            switch_h,
        );
        let text_w = (switch_rect.x - row.rect.x - 12.0 * s).max(1.0);
        let title_rect = RectF::new(row.rect.x, row.rect.y + 4.0 * s, text_w, 16.0 * s);
        let sub_rect = RectF::new(row.rect.x, row.rect.y + 20.0 * s, text_w, 14.0 * s);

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
            (12.0 * s).round(),
            title_color,
        );
        self.text.draw_text_in_rect(
            canvas,
            row.subtitle,
            sub_rect,
            FontFace::Regular,
            (9.5 * s).round(),
            sub_color,
        );

        let track_color = if checked {
            let on = palette.blue;
            if dimmed { with_alpha(on, 0.42) } else { on }
        } else if hovered {
            palette.control_hover
        } else {
            palette.track
        };
        let radius = switch_h * 0.5;
        canvas.fill_rounded_rect(switch_rect, radius, track_color);
        if focused {
            canvas.stroke_rounded_rect_specular(switch_rect, radius, palette.blue, palette.blue);
        }
        let knob_r = (switch_h * 0.5 - 2.2 * s).max(4.0);
        let knob_cx = if checked {
            switch_rect.right() - radius
        } else {
            switch_rect.x + radius
        };
        let knob_color = if dimmed {
            with_alpha(palette.knob, 0.65)
        } else {
            palette.knob
        };
        canvas.fill_circle(knob_cx, switch_rect.center_y(), knob_r, knob_color);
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
        let mode = view.appearance.glass_mode(view.os_dark);
        let fraction = row.parameter.fraction(view.appearance.glass, mode);
        let track = layout.slider_track(row.rect);
        let label = RectF::new(
            row.rect.x,
            row.rect.y,
            (track.x - row.rect.x - 6.0 * s).max(1.0),
            row.rect.height,
        );
        self.text.draw_text_in_rect(
            canvas,
            row.parameter.label(),
            label,
            FontFace::Regular,
            (12.0 * s).round(),
            palette.primary,
        );
        let rail = RectF::new(
            track.x,
            (row.rect.center_y() - track.height * 0.5).round(),
            track.width,
            track.height,
        );
        canvas.fill_rounded_rect(rail, rail.height * 0.5, palette.track);
        let thumb_x = rail.x + rail.width * fraction;
        canvas.fill_rounded_rect(
            RectF::new(rail.x, rail.y, (thumb_x - rail.x).max(0.0), rail.height),
            rail.height * 0.5,
            palette.blue,
        );
        if view.focused && view.keyboard_focus == Some(Control::Slider(row.parameter)) {
            canvas.fill_circle(
                thumb_x,
                rail.center_y(),
                (7.8 * s).round(),
                with_alpha(palette.blue, 0.55),
            );
        }
        canvas.fill_circle(
            thumb_x,
            rail.center_y(),
            (7.0 * s).round(),
            with_alpha(0xFF_0000, 0.16),
        );
        canvas.fill_circle(thumb_x, rail.center_y(), (5.8 * s).round(), palette.knob);
        let value = row.parameter.value(view.appearance.glass, mode);
        let text = match row.parameter {
            GlassParameter::Bevel => format!("{value:.0}"),
            GlassParameter::Blur => format!("{value:.2}"),
            _ => format!("{:.0}%", value * 100.0),
        };
        self.text.draw_text_right(
            canvas,
            &text,
            RectF::new(
                track.right(),
                row.rect.y,
                (row.rect.right() - track.right()).max(1.0),
                row.rect.height,
            ),
            FontFace::Regular,
            (10.5 * s).round(),
            palette.secondary,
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
        let mask = self.icons.toolbar_mask(icon, size);
        let side = mask.len().isqrt();
        let x = (cx - side as f32 * 0.5).round() as i32;
        let y = (cy - side as f32 * 0.5).round() as i32;
        canvas.blit_alpha_mask(mask, side, side, x, y, color);
    }
}

impl Palette {
    fn new(finder: &FinderTheme, dark: bool) -> Self {
        if dark {
            Self {
                background: 0xFF_232325,
                sidebar: 0xFF_30343A,
                sidebar_edge: 0x17_FFFFFF,
                sidebar_label_shade: 0xA4_0B0E16,
                navigation: 0xFF_333336,
                card: 0xFF_2D2D30,
                border: 0xFF_3A3A3C,
                control: 0xFF_3A3A3C,
                control_hover: 0xFF_47474B,
                selected_fill: 0xFF_18334F,
                separator: 0xFF_38383C,
                track: 0xFF_48484A,
                knob: 0xFF_F2F2F7,
                blue: 0xFF_0A84FF,
                blue_row: 0xFF_0A6BDD,
                search: 0xB8_111117,
                primary: finder.text_primary,
                secondary: finder.text_secondary,
            }
        } else {
            Self {
                background: 0xFF_FCFCFD,
                sidebar: 0xFF_EBF3F8,
                sidebar_edge: 0x12_000000,
                sidebar_label_shade: 0x74_FFFFFF,
                navigation: 0xFF_F3F3F4,
                card: 0xFF_F4F4F5,
                border: 0xFF_E4E4E9,
                control: 0xFF_E9E9EE,
                control_hover: 0xFF_E0E0E7,
                selected_fill: 0xFF_E8F2FF,
                separator: 0xFF_ECECF0,
                track: 0xFF_D9D9DF,
                knob: 0xFF_FFFFFF,
                blue: 0xFF_0A84FF,
                blue_row: 0xFF_0A6BDD,
                search: 0xC0_FFFFFF,
                primary: finder.text_primary,
                secondary: finder.text_secondary,
            }
        }
    }
}

fn draw_color_dot(canvas: &mut Canvas<'_>, cx: f32, cy: f32, radius: f32, color: AccentColor) {
    if color == AccentColor::Multicolor {
        draw_multicolor(canvas, cx, cy, radius);
    } else {
        canvas.fill_circle(cx, cy, radius, 0xFF00_0000 | color.rgb());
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
    for (pixel, bgr) in pixels.iter_mut().zip(PHOTO.chunks_exact(3)) {
        let alpha = *pixel >> 24;
        let premultiply = |c| (u32::from(c) * alpha + 127) / 255;
        *pixel = (alpha << 24)
            | (premultiply(bgr[2]) << 16)
            | (premultiply(bgr[1]) << 8)
            | premultiply(bgr[0]);
    }
    IconBitmap::new(WIDTH as u32, HEIGHT as u32, pixels)
}

fn draw_multicolor(canvas: &mut Canvas<'_>, cx: f32, cy: f32, radius: f32) {
    let r = radius.max(1.0);
    for y in (cy - r).floor() as i32..=(cy + r).ceil() as i32 {
        for x in (cx - r).floor() as i32..=(cx + r).ceil() as i32 {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let distance = (dx * dx + dy * dy).sqrt();
            let coverage = (r + 0.5 - distance).clamp(0.0, 1.0);
            if coverage > 0.0 {
                let hue = ((dy.atan2(dx) / std::f32::consts::TAU) + 1.0) % 1.0;
                let [red, green, blue] = hsv(hue, 0.78, 1.0);
                canvas.blend_pixel(x, y, color_argb(red, green, blue, coverage));
            }
        }
    }
}

fn hsv(hue: f32, saturation: f32, value: f32) -> [f32; 3] {
    let h = (hue.fract() + 1.0).fract() * 6.0;
    let i = h.floor() as i32;
    let f = h - i as f32;
    let p = value * (1.0 - saturation);
    let q = value * (1.0 - saturation * f);
    let t = value * (1.0 - saturation * (1.0 - f));
    match i % 6 {
        0 => [value, t, p],
        1 => [q, value, p],
        2 => [p, value, t],
        3 => [p, q, value],
        4 => [t, p, value],
        _ => [value, p, q],
    }
}

fn choice_hit(choice: &TileChoice) -> RectF {
    RectF::new(
        choice.tile.x,
        choice.tile.y,
        choice.tile.width,
        choice.label.bottom() - choice.tile.y,
    )
}

fn inset_rect(rect: RectF, amount: f32) -> RectF {
    RectF::new(
        rect.x + amount,
        rect.y + amount,
        (rect.width - amount * 2.0).max(1.0),
        (rect.height - amount * 2.0).max(1.0),
    )
}

fn with_alpha(argb: u32, factor: f32) -> u32 {
    let alpha = ((argb >> 24) & 0xFF) as f32 * factor.clamp(0.0, 1.0);
    ((alpha.round() as u32) << 24) | (argb & 0x00FF_FFFF)
}

fn color_argb(red: f32, green: f32, blue: f32, alpha: f32) -> u32 {
    let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u32;
    (channel(alpha) << 24) | (channel(red) << 16) | (channel(green) << 8) | channel(blue)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finder_fonts::Win32FontSource;
    use shell_ports::FontSourcePort;

    #[test]
    fn sidebar_search_stays_legible_over_black_and_white_in_both_layouts() {
        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        for width in [500, 780] {
            let layout = Layout::new(width, 720, 1.0, 0.0);
            let search = layout.search;
            for dark in [false, true] {
                let theme = if dark {
                    FinderTheme::dark()
                } else {
                    FinderTheme::light()
                };
                let palette = Palette::new(&theme, dark);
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
                let layout = Layout::new(w, h, dpi, 0.0);
                let mut view = View {
                    focused: true,
                    dock_has_optics: true,
                    ..View::default()
                };
                view.appearance.interface = interface;
                let mut frame = vec![0; w as usize * h as usize];
                scene.draw(
                    &mut Canvas::new(&mut frame, w as usize, h as usize),
                    &layout,
                    &view,
                    true,
                    ScreenRect::new(0, 0, w as i32, h as i32),
                );
                let pixel = |x: f32, y: f32| frame[y as usize * w as usize + x as usize];
                let sidebar = pixel(layout.sidebar.right() + 2.0, layout.sidebar.bottom() - 20.0);
                let color = pixel(
                    layout.lights.close.center_x(),
                    layout.lights.close.center_y(),
                );
                assert_eq!(sidebar, 0, "only the native material fills the sidebar");
                let shaded = pixel(layout.sidebar.center_x(), 2.0);
                let alpha = (shaded >> 24) as f32 / 255.0;
                let green = ((shaded >> 8) & 255) as f32;
                if interface == InterfaceTheme::Dark {
                    assert!(green + 255.0 * (1.0 - alpha) <= 102.0);
                } else {
                    assert!(green >= 115.0);
                }
                assert_eq!(
                    pixel(1.0, layout.sidebar.bottom() - 20.0),
                    sidebar,
                    "the sidebar surface reaches the window edge without a frame"
                );
                assert_eq!(
                    pixel(layout.pane.x - 2.0, 2.0),
                    sidebar,
                    "the sidebar surface reaches the top and meets the content pane"
                );
                let label = layout.sections[0].1;
                assert_eq!(
                    pixel(label.x + 3.0, layout.interface[0].tile.bottom() - 2.0),
                    if interface == InterfaceTheme::Dark {
                        0xFF_2D2D30
                    } else {
                        0xFF_F4F4F5
                    },
                    "the Appearance row is on the same card as the preview and tint"
                );
                assert_eq!(color, 0xFF_FF5F57);
                assert_eq!(pixel(layout.pane.center_x(), 11.0) >> 24, 255);
                let active = layout
                    .sidebar_rows
                    .iter()
                    .find(|row| row.active)
                    .expect("Appearance row");
                assert_eq!(
                    pixel(active.rect.right() - 4.0, active.rect.center_y()),
                    0xFF_0A6BDD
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
