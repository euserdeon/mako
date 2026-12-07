use std::collections::HashMap;

use finder_core::FinderTheme;
use finder_render::{
    icons::{MacIconAtlas, ToolbarIconKind},
    primitives::{Canvas, ClipRect as RenderClip},
    text::{FontFace, TextEngine},
};
use mako_chrome::{
    ChromeAnimSnapshot, ChromeClipRect, TrafficLightRasterCache, WindowCapabilities,
    WindowChromeState, render_traffic_lights_animated,
};
use shell_core::{
    AccentColor, Appearance, GlassMode, GlassProfile, IconBitmap, InterfaceTheme, ScreenRect,
};
use shell_ports::SystemFonts;
use shell_ui::RectF;

use super::glyphs::{self, SidebarGlyph};
use super::layout::{
    ColorKind, ColorRow, Control, Layout, MinimizeEffect, NavButton, Page, SegmentedRow,
    SidebarRow, SliderId, SliderRow, TileChoice, ToggleRow, switch,
};

/// The toolbar's `< >` pill: which way history can go and what the pointer is doing on it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct NavState {
    pub can_back: bool,
    pub can_forward: bool,
    pub hovered: Option<NavButton>,
    pub pressed: Option<NavButton>,
}

impl NavState {
    pub const fn enabled(self, button: NavButton) -> bool {
        match button {
            NavButton::Back => self.can_back,
            NavButton::Forward => self.can_forward,
        }
    }
}

/// Traffic light state and the spring values it is drawn with, shared with the Finder.
#[derive(Debug, Clone, Copy)]
pub(super) struct Lights {
    pub state: WindowChromeState,
    pub anim: ChromeAnimSnapshot,
}

impl Default for Lights {
    fn default() -> Self {
        let state = WindowChromeState::new(WindowCapabilities::STANDARD);
        Self {
            state,
            anim: ChromeAnimSnapshot::from_state(&state),
        }
    }
}

#[derive(Default)]
pub(super) struct View {
    pub appearance: Appearance,
    pub os_dark: bool,
    pub dock_has_optics: bool,
    pub focused: bool,
    pub lights: Lights,
    pub hovered: Option<Control>,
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

/// Where the sidebar's gliding pills are, as in the context menu: the blue selection slides to
/// the page on show and a faint hover pill follows the pointer, fading in and out.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct SidebarMotion {
    /// Centre line of the selection pill, in pixels; `None` draws it on the active row.
    pub selection_y: Option<f32>,
    /// Centre line of the hover pill, in pixels, and how visible it is (0..=1).
    pub hover_y: f32,
    pub hover_alpha: f32,
}

/// Spring-driven state of the switch being pressed, dragged or flipped.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SwitchMotion {
    pub control: Control,
    /// Knob position: 0 = off, 1 = on; overshoots a little as it lands.
    pub position: f32,
    /// 0 = solid white knob, 1 = Liquid Glass lens.
    pub morph: f32,
    /// Squash and stretch along the travel: positive is wider and flatter.
    pub stretch: f32,
}

/// Spring-driven state of a dragged slider knob.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SliderMotion {
    pub parameter: SliderId,
    /// 0 = solid white knob, 1 = liquid lens; overshoots on the way in and out.
    pub morph: f32,
    /// Squash and stretch along the drag: positive is wider and flatter.
    pub stretch: f32,
}

pub(super) struct Scene {
    text: TextEngine,
    icons: MacIconAtlas,
    traffic_cache: TrafficLightRasterCache,
    glyphs: HashMap<(SidebarGlyph, u32), Vec<u8>>,
    lake: IconBitmap,
}

#[derive(Clone, Copy)]
struct Palette {
    background: u32,
    sidebar: u32,
    sidebar_edge: u32,
    panel: u32,
    panel_sheen: f32,
    panel_shadow: u32,
    panel_rim: u32,
    panel_rim_low: u32,
    glass_tint: u32,
    track_fill: u32,
    segment: u32,
    segment_hover: u32,
    segment_divider: u32,
    button_rim: u32,
    button_shadow: u32,
    card: u32,
    card_rim: u32,
    card_rim_low: u32,
    control: u32,
    control_hover: u32,
    separator: u32,
    track: u32,
    knob: u32,
    /// Off switch track, and under the pointer: a step darker (lighter in dark mode) than
    /// the card, so hover reads on both.
    switch_off: u32,
    switch_off_hover: u32,
    blue: u32,
    /// The on track under the pointer.
    blue_hover: u32,
    blue_row: u32,
    search: u32,
    search_top: u32,
    search_rim: u32,
    search_rim_low: u32,
    primary: u32,
    secondary: u32,
}

impl Scene {
    pub fn new(fonts: &SystemFonts) -> Self {
        Self {
            text: TextEngine::from_system_fonts(fonts),
            icons: MacIconAtlas::new(),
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
        // The Tahoe sidebar is the window's own translucent material from edge to edge:
        // Finder's HostBackdrop (blurred desktop) under a light veil with a soft sheen.
        if backdrop {
            // Like Apple's material, the veil thickens where the wallpaper fights the text:
            // over bright wallpaper in dark mode, over dark wallpaper in light mode.
            let dark = view.appearance.interface.dark(view.os_dark);
            let panel = adaptive_veil(palette.panel, dark, view.backdrop_luma);
            canvas.clear_rect(column);
            let (top, bottom) = (canvas.clip.y0.max(0), canvas.clip.y1);
            let height = column.height.max(1.0);
            for y in top..bottom {
                let t = (y as f32 + 0.5) / height;
                let sheen = (1.0 - t).powi(2) * palette.panel_sheen;
                let veil = blend_straight(panel, 0xFF_FFFFFF, sheen);
                canvas.fill_rect(RectF::new(column.x, y as f32, column.width, 1.0), veil);
            }
        } else {
            canvas.fill_rect(column, palette.sidebar);
        }
        canvas.fill_rect(
            RectF::new(
                column.right() - s.round().max(1.0),
                0.0,
                s.round().max(1.0),
                column.height,
            ),
            palette.sidebar_edge,
        );

        self.icons.ensure_scale(s);
        let clip = ChromeClipRect {
            x0: canvas.clip.x0,
            y0: canvas.clip.y0,
            x1: canvas.clip.x1,
            y1: canvas.clip.y1,
        };
        render_traffic_lights_animated(
            canvas.pixels,
            canvas.width,
            canvas.height,
            clip,
            &layout.lights,
            &view.lights.state,
            &view.lights.anim,
            &finder.traffic_lights,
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
            let radius = (7.0 * s).round();
            let pill = |center: f32| {
                RectF::new(
                    model.x,
                    center - model.height * 0.5,
                    model.width,
                    model.height,
                )
            };
            if motion.hover_alpha > 0.002 {
                canvas.fill_rounded_rect(
                    pill(motion.hover_y),
                    radius,
                    with_alpha(palette.primary, 0.08 * motion.hover_alpha.min(1.0)),
                );
            }
            if let Some(y) = selection_y {
                canvas.fill_rounded_rect(pill(y), radius, palette.blue_row);
            }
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
        fill_rounded_gradient(canvas, search, radius, palette.search_top, palette.search);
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
        let radius = (5.5 * s).round();
        canvas.draw_rounded_shadow(icon, radius, 1.5 * s, 0.5 * s, 0x2A_000000);
        fill_rounded_gradient(
            canvas,
            icon,
            radius,
            blend_straight(row.color, 0xFF_FFFFFF, 0.22),
            blend_straight(row.color, 0xFF_000000, 0.10),
        );
        canvas.stroke_rounded_rect_specular(icon, radius, 0x55_FFFFFF, 0x1A_000000);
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
        if layout.page == Page::Appearance
            && !RenderClip::from_rect_f(layout.preset_track)
                .intersect(content.clip)
                .is_empty()
        {
            self.draw_preset_track(&mut content, layout, view, palette, s);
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

        let pill = layout.nav_pill;
        let radius = (pill.height * 0.5).round();
        canvas.draw_rounded_shadow(pill, radius, 5.0 * s, 1.0 * s, palette.panel_shadow);
        glass_capsule(canvas, pill, s, view.appearance.glass, palette.glass_tint);
        canvas.stroke_rounded_rect_specular(pill, radius, palette.panel_rim, palette.panel_rim_low);
        canvas.fill_rect(
            RectF::new(
                pill.center_x().round(),
                pill.y + 8.0 * s,
                1.0,
                pill.height - 16.0 * s,
            ),
            with_alpha(palette.secondary, 0.15),
        );
        for (button, half, kind) in [
            (NavButton::Back, layout.nav_back, ToolbarIconKind::Back),
            (
                NavButton::Forward,
                layout.nav_forward,
                ToolbarIconKind::Forward,
            ),
        ] {
            let enabled = view.nav.enabled(button);
            if enabled && (view.nav.hovered == Some(button) || view.nav.pressed == Some(button)) {
                // Tahoe: the hovered half lights up as its own capsule inside the glass.
                let pressed = view.nav.pressed == Some(button) && view.nav.hovered == Some(button);
                let inset = 3.0 * s;
                let well = RectF::new(
                    half.x + inset,
                    half.y + inset,
                    half.width - inset * 2.0,
                    half.height - inset * 2.0,
                );
                canvas.fill_rounded_rect(
                    well,
                    (well.height * 0.5).round(),
                    with_alpha(palette.primary, if pressed { 0.16 } else { 0.08 }),
                );
            }
            self.blit_toolbar(
                canvas,
                kind,
                (13.0 * s).round() as u32,
                half.center_x(),
                pill.center_y(),
                if enabled {
                    with_alpha(palette.primary, 0.82)
                } else {
                    with_alpha(palette.secondary, 0.32)
                },
            );
        }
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
        round_corners(
            canvas,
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
        round_corners(canvas, rect, radius, straight_to_premul(palette.card));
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
        round_corners(canvas, tile, radius, straight_to_premul(palette.card));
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

    fn draw_preset(
        &mut self,
        canvas: &mut Canvas<'_>,
        control: Control,
        rect: RectF,
        view: &View,
        palette: &Palette,
        s: f32,
    ) {
        let hovered = view.hovered == Some(control);
        let focused = view.focused && view.keyboard_focus == Some(control);
        let (label, selected) = match control {
            Control::Preset(preset) => (
                preset.label(),
                preset.apply(view.appearance.glass) == view.appearance.glass,
            ),
            Control::Reset => {
                // A capsule push button, as Tahoe draws them.
                let radius = rect.height * 0.5;
                canvas.draw_rounded_shadow(rect, radius, 1.5 * s, 0.5 * s, palette.button_shadow);
                canvas.fill_rounded_rect(
                    rect,
                    radius,
                    if hovered {
                        palette.control_hover
                    } else {
                        palette.control
                    },
                );
                canvas.stroke_rounded_rect_specular(rect, radius, palette.button_rim, 0x10_000000);
                if focused {
                    canvas.stroke_rounded_rect_specular(rect, radius, palette.blue, palette.blue);
                }
                self.text.draw_text_centered(
                    canvas,
                    "Reset",
                    rect,
                    FontFace::Regular,
                    (12.0 * s).round(),
                    palette.primary,
                );
                return;
            }
            _ => return,
        };
        // One segment of the preset control; the track is drawn by `draw_preset_track`.
        let radius = rect.height * 0.5;
        if selected {
            canvas.draw_rounded_shadow(rect, radius, 2.0 * s, 0.5 * s, palette.button_shadow);
            canvas.fill_rounded_rect(rect, radius, palette.segment);
            canvas.stroke_rounded_rect_specular(rect, radius, palette.button_rim, 0x0C_000000);
        } else if hovered {
            canvas.fill_rounded_rect(rect, radius, palette.segment_hover);
        }
        if focused {
            canvas.stroke_rounded_rect_specular(rect, radius, palette.blue, palette.blue);
        }
        self.text.draw_text_centered(
            canvas,
            label,
            rect,
            if selected {
                FontFace::Semibold
            } else {
                FontFace::Regular
            },
            (11.0 * s).round(),
            palette.primary,
        );
    }

    fn draw_preset_track(
        &self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View,
        palette: &Palette,
        s: f32,
    ) {
        let track = layout.preset_track;
        canvas.fill_rounded_rect(track, track.height * 0.5, palette.track_fill);
        // Hairlines between unselected neighbours, hidden next to the raised segment.
        let selected = |control: Control| match control {
            Control::Preset(preset) => preset.apply(view.appearance.glass) == view.appearance.glass,
            _ => false,
        };
        let segments: Vec<_> = layout
            .presets
            .iter()
            .filter(|(control, _)| matches!(control, Control::Preset(_)))
            .collect();
        for pair in segments.windows(2) {
            let ((left, a), (right, _)) = (*pair[0], *pair[1]);
            if !selected(left) && !selected(right) {
                canvas.fill_rect(
                    RectF::new(
                        a.right().round(),
                        a.y + 5.0 * s,
                        s.round().max(1.0),
                        a.height - 10.0 * s,
                    ),
                    palette.segment_divider,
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
                && view.appearance.dock.displays == shell_core::DockDisplays::Main;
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
        let track = row.track;
        canvas.fill_rounded_rect(track, track.height * 0.5, palette.track_fill);
        let selected = |control: Control| match control {
            Control::Minimize(MinimizeEffect::Genie) => anims.genie_minimize,
            Control::Minimize(MinimizeEffect::Scale) => !anims.genie_minimize,
            Control::Unavailable(option) => option.is_on(),
            Control::DockHide(mode) => view.appearance.dock.hide_mode == mode,
            Control::DockDisplays(displays) => view.appearance.dock.displays == displays,
            Control::DockApps(scope) => view.appearance.dock.apps_scope == scope,
            _ => false,
        };
        for pair in row.segments.windows(2) {
            let ((left, _, a), (right, _, _)) = (pair[0], pair[1]);
            if !selected(left) && !selected(right) {
                canvas.fill_rect(
                    RectF::new(
                        a.right().round(),
                        a.y + 5.0 * s,
                        s.round().max(1.0),
                        a.height - 10.0 * s,
                    ),
                    palette.segment_divider,
                );
            }
        }
        for &(control, text, rect) in &row.segments {
            let on = selected(control);
            let hovered = row.enabled && view.hovered == Some(control);
            let radius = rect.height * 0.5;
            if on {
                canvas.draw_rounded_shadow(rect, radius, 2.0 * s, 0.5 * s, palette.button_shadow);
                canvas.fill_rounded_rect(rect, radius, fade(palette.segment));
                canvas.stroke_rounded_rect_specular(rect, radius, palette.button_rim, 0x0C_000000);
            } else if hovered {
                canvas.fill_rounded_rect(rect, radius, palette.segment_hover);
            }
            if row.enabled && view.focused && view.keyboard_focus == Some(control) {
                canvas.stroke_rounded_rect_specular(rect, radius, palette.blue, palette.blue);
            }
            self.text.draw_text_centered(
                canvas,
                text,
                rect,
                if on {
                    FontFace::Semibold
                } else {
                    FontFace::Regular
                },
                (12.0 * s).round(),
                fade(palette.primary),
            );
        }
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
            view,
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
            Some(motion) if motion.parameter == row.id => (motion.morph, motion.stretch),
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
        // Eighth marks, inner ones only: dots at the very ends sit under the rounded caps and
        // read as a crooked track.
        let ticks = 8;
        for i in 1..ticks {
            let x = rail.x + rail.width * i as f32 / ticks as f32;
            canvas.fill_circle(
                x,
                rail.bottom() + 5.0 * s,
                (0.9 * s).max(0.8),
                fade(with_alpha(palette.secondary, 0.45)),
            );
        }
        canvas.fill_rounded_rect(rail, rail.height * 0.5, palette.track);
        // Size follows the spring (overshoot included); the stretch squashes it along the
        // drag like a drop of liquid, keeping roughly the same area.
        let grow = morph.max(-0.15);
        let stretch = stretch.clamp(-0.15, 0.25);
        let knob_w = ((24.0 + 16.0 * grow) * (1.0 + stretch) * s).max(8.0 * s);
        let knob_h = ((16.0 + 12.0 * grow) / (1.0 + stretch * 0.8) * s).max(8.0 * s);
        let center_x = rail.x + rail.width * fraction;
        canvas.fill_rounded_rect(
            RectF::new(rail.x, rail.y, (center_x - rail.x).max(0.0), rail.height),
            rail.height * 0.5,
            fade(palette.blue),
        );
        let knob = RectF::new(
            center_x - knob_w * 0.5,
            rail.center_y() - knob_h * 0.5,
            knob_w,
            knob_h,
        );
        let radius = knob_h.min(knob_w) * 0.5;
        let liquid = morph.clamp(0.0, 1.0);
        // What the glass refracts is the track as it is *before* the knob's own shadow and
        // focus ring land under it; sampling those made a dark, unbent pill float inside.
        let lens_source = (liquid > 0.0).then(|| LensSource::capture(canvas, knob));
        if view.focused && view.keyboard_focus == Some(Control::Slider(row.id)) {
            canvas.fill_rounded_rect(
                inset_rect(knob, -3.0 * s),
                radius + 3.0 * s,
                with_alpha(palette.blue, 0.5),
            );
        }
        canvas.draw_rounded_shadow(
            knob,
            radius,
            (3.0 + 3.0 * liquid) * s,
            (1.0 - 0.5 * liquid) * s,
            with_alpha(0xFF_000000, 0.26 * (1.0 - liquid) + 0.035 * liquid),
        );
        if let Some(source) = lens_source {
            let dark = view.appearance.interface.dark(view.os_dark);
            liquid_lens(canvas, knob, source, s, view.appearance.glass, dark);
        }
        // The white knob dissolves into the lens, fastest at the start of the press.
        let solid = (1.0 - liquid).powf(1.6);
        canvas.fill_rounded_rect(knob, radius, with_alpha(palette.knob, solid));
        canvas.stroke_rounded_rect_specular(
            knob,
            radius,
            with_alpha(0xFF_FFFFFF, 0.55 - 0.25 * liquid),
            with_alpha(0xFF_000000, 0.14 * solid + 0.04),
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
        let mask = self.icons.toolbar_mask(icon, size);
        let side = mask.len().isqrt();
        let x = (cx - side as f32 * 0.5).round() as i32;
        let y = (cy - side as f32 * 0.5).round() as i32;
        canvas.blit_alpha_mask(mask, side, side, x, y, color);
    }
}

impl Palette {
    fn new(finder: &FinderTheme, dark: bool) -> Self {
        // Neutral macOS greys and system blues (no blue cast in the surfaces).
        if dark {
            Self {
                background: 0xFF_1C1C1E,
                sidebar: 0xFF_2A2A2C,
                sidebar_edge: 0x48_000000,
                // Tahoe's dark sidebar is a dark smoked glass: the wallpaper's hue shows
                // through, its brightness does not.
                panel: 0x40_1C1C20,
                panel_sheen: 0.03,
                panel_shadow: 0x40_000000,
                panel_rim: 0x30_FFFFFF,
                panel_rim_low: 0x14_FFFFFF,
                glass_tint: 0x1A_FFFFFF,
                track_fill: 0xFF_323236,
                segment: 0xFF_636366,
                segment_hover: 0x14_FFFFFF,
                segment_divider: 0x26_FFFFFF,
                button_rim: 0x26_FFFFFF,
                button_shadow: 0x40_000000,
                // Apple's dark grouped box: a lifted grey with a lit top rim.
                card: 0xFF_2A2A2C,
                card_rim: 0x24_FFFFFF,
                card_rim_low: 0x0A_FFFFFF,
                control: 0xFF_414145,
                control_hover: 0xFF_4C4C50,
                separator: 0xFF_3A3A3C,
                track: 0xFF_4A4A4E,
                knob: 0xFF_F2F2F2,
                switch_off: 0xFF_48484D,
                switch_off_hover: 0xFF_5E5E64,
                blue: 0xFF_0A84FF,
                blue_hover: 0xFF_3D9BFF,
                blue_row: 0xFF_0058D0,
                search: 0xD8_2C2C30,
                search_top: 0xD8_45454A,
                search_rim: 0x5C_FFFFFF,
                search_rim_low: 0x1A_FFFFFF,
                primary: finder.text_primary,
                secondary: finder.text_secondary,
            }
        } else {
            Self {
                background: 0xFF_FBFBFB,
                sidebar: 0xFF_EEEEF0,
                sidebar_edge: 0x14_000000,
                panel: 0x8C_F4F4F6,
                panel_sheen: 0.10,
                panel_shadow: 0x1E_000000,
                panel_rim: 0xB0_FFFFFF,
                panel_rim_low: 0x12_000000,
                glass_tint: 0x66_FFFFFF,
                track_fill: 0xFF_E4E4E7,
                segment: 0xFF_FFFFFF,
                segment_hover: 0x0D_000000,
                segment_divider: 0x1F_000000,
                button_rim: 0x14_000000,
                button_shadow: 0x26_000000,
                card: 0xFF_F2F2F2,
                card_rim: 0x0A_000000,
                card_rim_low: 0x0F_000000,
                control: 0xFF_FFFFFF,
                control_hover: 0xFF_F2F2F2,
                separator: 0xFF_E3E3E3,
                track: 0xFF_D9D9D9,
                knob: 0xFF_FFFFFF,
                switch_off: 0xFF_D4D4D8,
                switch_off_hover: 0xFF_BDBDC3,
                blue: 0xFF_007AFF,
                blue_hover: 0xFF_0066DB,
                blue_row: 0xFF_0064E1,
                search: 0xE6_F2F2F5,
                search_top: 0xF5_FFFFFF,
                search_rim: 0xFF_FFFFFF,
                search_rim_low: 0x1F_000000,
                primary: finder.text_primary,
                secondary: finder.text_secondary,
            }
        }
    }
}

/// How one switch is drawn this frame.
#[derive(Clone, Copy)]
struct SwitchLook {
    /// 0 = off, 1 = on.
    position: f32,
    /// 0 = solid knob, 1 = Liquid Glass lens.
    morph: f32,
    stretch: f32,
    hovered: bool,
    focused: bool,
    dimmed: bool,
}

/// The iOS 26 Liquid Glass switch: a capsule knob on a capsule track. Pressed (or flipping)
/// the knob swells past the track into a clear lens that bends the track under it, stretches
/// as it travels, and condenses back into a solid white knob where it lands.
fn draw_switch(
    canvas: &mut Canvas<'_>,
    track: RectF,
    look: SwitchLook,
    view: &View,
    palette: &Palette,
    s: f32,
) {
    let SwitchLook {
        position,
        morph,
        stretch,
        hovered,
        focused,
        dimmed,
    } = look;
    let fill = position.clamp(0.0, 1.0);
    let (off, on) = if hovered {
        (palette.switch_off_hover, palette.blue_hover)
    } else {
        (palette.switch_off, palette.blue)
    };
    let track_color = blend_straight(off, on, fill);
    let track_color = if dimmed {
        with_alpha(track_color, 0.45)
    } else {
        track_color
    };
    let radius = track.height * 0.5;
    if focused {
        canvas.fill_rounded_rect(
            inset_rect(track, -3.0 * s),
            radius + 3.0 * s,
            with_alpha(palette.blue, 0.45),
        );
    }
    canvas.fill_rounded_rect(track, radius, track_color);

    let inset = switch::INSET * s;
    let base_w = switch::KNOB_WIDTH * s;
    let center_x =
        track.x + inset + base_w * 0.5 + switch::TRAVEL * s * position.clamp(-0.08, 1.08);
    let grow = morph.max(-0.15);
    let stretch = stretch.clamp(-0.2, 0.3);
    // Swells taller than the track (its edges then bend through the glass) but stays short
    // of its ends, so the track still frames it.
    let knob_w = ((switch::KNOB_WIDTH + 6.0 * grow) * (1.0 + stretch) * s).max(8.0 * s);
    let knob_h = ((switch::KNOB_HEIGHT + 11.0 * grow) / (1.0 + stretch * 0.7) * s).max(8.0 * s);
    let knob = RectF::new(
        center_x - knob_w * 0.5,
        track.center_y() - knob_h * 0.5,
        knob_w,
        knob_h,
    );
    let knob_radius = knob_h.min(knob_w) * 0.5;
    let liquid = morph.clamp(0.0, 1.0);
    // The lens bends the track as drawn, before the knob's own shadow lands on it.
    let lens_source = (liquid > 0.0).then(|| LensSource::capture(canvas, knob));
    canvas.draw_rounded_shadow(
        knob,
        knob_radius,
        (2.5 + 3.5 * liquid) * s,
        (1.0 - 0.5 * liquid) * s,
        with_alpha(0xFF_000000, 0.24 * (1.0 - liquid) + 0.05 * liquid),
    );
    if let Some(source) = lens_source {
        let dark = view.appearance.interface.dark(view.os_dark);
        liquid_lens(canvas, knob, source, s, view.appearance.glass, dark);
    }
    let solid = (1.0 - liquid).powf(1.6) * if dimmed { 0.7 } else { 1.0 };
    canvas.fill_rounded_rect(knob, knob_radius, with_alpha(palette.knob, solid));
    canvas.stroke_rounded_rect_specular(
        knob,
        knob_radius,
        with_alpha(0xFF_FFFFFF, 0.6 - 0.2 * liquid),
        with_alpha(0xFF_000000, 0.10 * solid + 0.05),
    );
}

/// How much of a row (0..=1, eased) a pill centred on `pill_y` covers.
fn pill_overlap(row_top: f32, row_height: f32, pill_y: f32, pill_half_h: f32) -> f32 {
    if row_height <= 0.0 {
        return 0.0;
    }
    let overlap = ((row_top + row_height).min(pill_y + pill_half_h)
        - row_top.max(pill_y - pill_half_h))
    .max(0.0)
        / row_height;
    let t = ((overlap - 0.12) / 0.76).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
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

fn straight_to_premul(argb: u32) -> u32 {
    let a = argb >> 24;
    let channel = |shift: u32| ((((argb >> shift) & 0xFF) * a + 127) / 255) << shift;
    (a << 24) | channel(16) | channel(8) | channel(0)
}

/// Signed distance from (`px`, `py`) to a rounded rectangle, negative inside, with the
/// outward unit normal of the nearest edge.
fn rounded_rect_sdf(px: f32, py: f32, rect: RectF, radius: f32) -> (f32, f32, f32) {
    let (dx, dy) = (px - rect.center_x(), py - rect.center_y());
    let qx = dx.abs() - (rect.width * 0.5 - radius);
    let qy = dy.abs() - (rect.height * 0.5 - radius);
    let (ox, oy) = (qx.max(0.0), qy.max(0.0));
    let outside = (ox * ox + oy * oy).sqrt();
    let distance = outside + qx.max(qy).min(0.0) - radius;
    let (nx, ny) = if outside > 1e-4 {
        (ox / outside, oy / outside)
    } else if qx > qy {
        (1.0, 0.0)
    } else {
        (0.0, 1.0)
    };
    (distance, nx.copysign(dx), ny.copysign(dy))
}

/// Raises the veil's opacity as the wallpaper's luminance works against the theme.
fn adaptive_veil(panel: u32, dark: bool, luma: Option<f32>) -> u32 {
    let Some(luma) = luma else {
        return panel;
    };
    let base = (panel >> 24) as f32 / 255.0;
    let (strength, ceiling) = if dark {
        (((luma - 0.3) / 0.6).clamp(0.0, 1.0), 0.72)
    } else {
        (((0.55 - luma) / 0.45).clamp(0.0, 1.0), 0.88)
    };
    let eased = strength * strength * (3.0 - 2.0 * strength);
    let alpha = base + (ceiling - base).max(0.0) * eased;
    ((alpha * 255.0).round() as u32) << 24 | (panel & 0x00FF_FFFF)
}

/// Mixes two straight-alpha colours channel by channel.
fn blend_straight(from: u32, to: u32, t: f32) -> u32 {
    let mut out = 0;
    for shift in [24u32, 16, 8, 0] {
        let a = ((from >> shift) & 0xFF) as f32;
        let b = ((to >> shift) & 0xFF) as f32;
        let v = if shift == 24 { a } else { a + (b - a) * t };
        out |= (v.round().clamp(0.0, 255.0) as u32) << shift;
    }
    out
}

/// A rounded rectangle lit from above: `top` fades to `bottom`.
fn fill_rounded_gradient(canvas: &mut Canvas<'_>, rect: RectF, radius: f32, top: u32, bottom: u32) {
    let y0 = canvas.clip.y0.max(rect.y.floor() as i32);
    let y1 = canvas.clip.y1.min(rect.bottom().ceil() as i32);
    for y in y0..y1 {
        let t = ((y as f32 + 0.5 - rect.y) / rect.height.max(1.0)).clamp(0.0, 1.0);
        let mut line = canvas.with_clip(RenderClip::from_rect_f(RectF::new(
            rect.x.floor(),
            y as f32,
            rect.width.ceil() + 1.0,
            1.0,
        )));
        line.fill_rounded_rect(rect, radius, blend_straight(top, bottom, t));
    }
}

/// Paints `premul` over whatever lies outside the rounded corners of `rect`, so a bitmap
/// blitted into `rect` gets anti-aliased round corners on the given surface.
fn round_corners(canvas: &mut Canvas<'_>, rect: RectF, radius: f32, premul: u32) {
    let clip = canvas.clip.intersect(RenderClip::from_rect_f(rect));
    let r = radius.ceil() as i32 + 1;
    let (left, right) = (rect.x.floor() as i32 + r, rect.right().ceil() as i32 - r);
    let (top, bottom) = (rect.y.floor() as i32 + r, rect.bottom().ceil() as i32 - r);
    for y in clip.y0.max(0)..clip.y1 {
        if y >= top && y < bottom {
            continue;
        }
        for x in clip.x0.max(0)..clip.x1 {
            if x >= left && x < right {
                continue;
            }
            let (d, _, _) = rounded_rect_sdf(x as f32 + 0.5, y as f32 + 0.5, rect, radius);
            let outside = (d + 0.5).clamp(0.0, 1.0);
            if outside > 0.0 {
                let index = y as usize * canvas.width + x as usize;
                canvas.pixels[index] = lerp_premul(canvas.pixels[index], premul, outside);
            }
        }
    }
}

/// macOS selection for picture choices: an accent ring that follows the thumbnail's own
/// rounded outline at a small gap, computed from its distance field so it stays concentric.
fn draw_thumbnail_ring(
    canvas: &mut Canvas<'_>,
    tile: RectF,
    radius: f32,
    selected: bool,
    hovered: bool,
    palette: &Palette,
    s: f32,
) {
    let (color, inner, outer) = if selected {
        (palette.blue, 1.5 * s, 4.5 * s)
    } else if hovered {
        (with_alpha(palette.secondary, 0.45), 1.5 * s, 3.0 * s)
    } else {
        return;
    };
    let area = canvas
        .clip
        .intersect(RenderClip::from_rect_f(inset_rect(tile, -(outer + 1.0))));
    for y in area.y0.max(0)..area.y1 {
        for x in area.x0.max(0)..area.x1 {
            let (d, _, _) = rounded_rect_sdf(x as f32 + 0.5, y as f32 + 0.5, tile, radius);
            let coverage = (d - inner + 0.5).min(outer - d + 0.5).clamp(0.0, 1.0);
            if coverage > 0.0 {
                canvas.blend_pixel(x, y, straight_to_premul(with_alpha(color, coverage)));
            }
        }
    }
}

fn lerp_premul(from: u32, to: u32, t: f32) -> u32 {
    let mut out = 0;
    for shift in [24u32, 16, 8, 0] {
        let a = ((from >> shift) & 0xFF) as f32;
        let b = ((to >> shift) & 0xFF) as f32;
        out |= ((a + (b - a) * t).round().clamp(0.0, 255.0) as u32) << shift;
    }
    out
}

/// Liquid Glass capsule drawn from the window's own pixels under it: a blur, a lens that pulls
/// the surroundings in along the bevel, a tint and a light rim. Runs only when the header
/// repaints, so an idle window costs nothing and no screen capture is involved.
fn glass_capsule(canvas: &mut Canvas<'_>, rect: RectF, s: f32, glass: GlassProfile, tint: u32) {
    let radius = rect.height * 0.5;
    let blur = (glass.blur_radius.unwrap_or(1.2).clamp(0.0, 3.0) * 2.5 * s)
        .round()
        .max(1.0) as i32;
    let bevel = (glass.bevel_width.clamp(4.0, 40.0) * 0.32 * s).min(radius);
    let pull = bevel * 0.85 * glass.refraction_strength.clamp(0.0, 2.0);
    let margin = blur * 2 + pull.ceil() as i32 + 1;
    let bounds = canvas.clip.intersect(RenderClip::from_rect_f(rect));
    if bounds.is_empty() {
        return;
    }
    // Source window: the pill plus a margin, limited to pixels repainted in this frame.
    let sx0 = (bounds.x0 - margin).max(canvas.clip.x0).max(0);
    let sy0 = (bounds.y0 - margin).max(canvas.clip.y0).max(0);
    let sx1 = (bounds.x1 + margin)
        .min(canvas.clip.x1)
        .min(canvas.width as i32);
    let sy1 = (bounds.y1 + margin)
        .min(canvas.clip.y1)
        .min(canvas.height as i32);
    let (sw, sh) = ((sx1 - sx0) as usize, (sy1 - sy0) as usize);
    let mut planes = vec![[0f32; 4]; sw * sh];
    for y in 0..sh {
        for x in 0..sw {
            let px = canvas.pixels[(sy0 as usize + y) * canvas.width + sx0 as usize + x];
            planes[y * sw + x] = [24u32, 16, 8, 0].map(|shift| ((px >> shift) & 0xFF) as f32);
        }
    }
    for _ in 0..2 {
        box_blur(&mut planes, sw, sh, blur as usize, true);
        box_blur(&mut planes, sw, sh, blur as usize, false);
    }
    let sample = |x: f32, y: f32| -> [f32; 4] {
        let ix = (x - sx0 as f32).clamp(0.0, sw as f32 - 1.0) as usize;
        let iy = (y - sy0 as f32).clamp(0.0, sh as f32 - 1.0) as usize;
        planes[iy * sw + ix]
    };
    let tint_premul = straight_to_premul(tint);
    let tint_a = (tint >> 24) as f32 / 255.0;
    let tint_c = [24u32, 16, 8, 0].map(|shift| ((tint_premul >> shift) & 0xFF) as f32);
    let rim = glass.rim_light_intensity.clamp(0.0, 2.0);
    for y in bounds.y0..bounds.y1 {
        for x in bounds.x0..bounds.x1 {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let (d, nx, ny) = rounded_rect_sdf(px, py, rect, radius);
            let coverage = (0.5 - d).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            let edge = (1.0 + d / bevel).clamp(0.0, 1.0);
            let shift = edge * edge * pull;
            let mut c = sample(px + nx * shift, py + ny * shift);
            for (channel, tint) in c.iter_mut().zip(tint_c) {
                *channel = *channel * (1.0 - tint_a) + tint;
            }
            // Light from the upper left catches the bevel; the far side gets a faint glint.
            let light = (-0.55 * nx - 0.83 * ny).max(0.0);
            let glint = (0.55 * nx + 0.83 * ny).max(0.0) * 0.35;
            let highlight = (light + glint) * edge.powi(3) * 70.0 * rim;
            let alpha = c[0];
            for channel in &mut c[1..] {
                *channel = (*channel + highlight * (alpha / 255.0)).min(alpha);
            }
            let out = c
                .iter()
                .zip([24u32, 16, 8, 0])
                .fold(0u32, |acc, (v, shift)| {
                    acc | ((v.round().clamp(0.0, 255.0) as u32) << shift)
                });
            let index = y as usize * canvas.width + x as usize;
            canvas.pixels[index] = lerp_premul(canvas.pixels[index], out, coverage);
        }
    }
}

/// The slider's liquid knob: a clear lens over the window's own pixels. The centre magnifies
/// what lies beneath, the rim bends the surroundings in with a slight RGB split, light rakes
/// the upper left edge, and a soft inner shadow along the bottom gives it thickness.
/// The pixels a liquid lens refracts, copied (with a margin for the rim's pull) before
/// anything belonging to the knob itself is painted.
struct LensSource {
    sx0: i32,
    sy0: i32,
    sw: usize,
    sh: usize,
    planes: Vec<[f32; 4]>,
}

impl LensSource {
    fn capture(canvas: &Canvas<'_>, rect: RectF) -> Self {
        let margin = (rect.height * 0.6).ceil() as i32 + 2;
        let bounds = canvas.clip.intersect(RenderClip::from_rect_f(rect));
        let sx0 = (bounds.x0 - margin).max(canvas.clip.x0).max(0);
        let sy0 = (bounds.y0 - margin).max(canvas.clip.y0).max(0);
        let sx1 = (bounds.x1 + margin)
            .min(canvas.clip.x1)
            .min(canvas.width as i32);
        let sy1 = (bounds.y1 + margin)
            .min(canvas.clip.y1)
            .min(canvas.height as i32);
        let (sw, sh) = ((sx1 - sx0).max(0) as usize, (sy1 - sy0).max(0) as usize);
        let mut planes = vec![[0f32; 4]; sw * sh];
        for y in 0..sh {
            for x in 0..sw {
                let px = canvas.pixels[(sy0 as usize + y) * canvas.width + sx0 as usize + x];
                planes[y * sw + x] = [24u32, 16, 8, 0].map(|shift| ((px >> shift) & 0xFF) as f32);
            }
        }
        Self {
            sx0,
            sy0,
            sw,
            sh,
            planes,
        }
    }
}

fn liquid_lens(
    canvas: &mut Canvas<'_>,
    rect: RectF,
    source: LensSource,
    s: f32,
    glass: GlassProfile,
    dark: bool,
) {
    let radius = rect.height.min(rect.width) * 0.5;
    let bounds = canvas.clip.intersect(RenderClip::from_rect_f(rect));
    let LensSource {
        sx0,
        sy0,
        sw,
        sh,
        mut planes,
    } = source;
    if bounds.is_empty() || radius < 1.0 || sw == 0 || sh == 0 {
        return;
    }
    // Clear glass: no frost at the default blur, a touch only when the user raises it.
    let frost = ((glass.blur_radius.unwrap_or(1.2).clamp(0.0, 3.0) - 1.5).max(0.0) * 0.5 * s)
        .round() as usize;
    if frost > 0 {
        box_blur(&mut planes, sw, sh, frost, true);
        box_blur(&mut planes, sw, sh, frost, false);
    }
    let sample = |x: f32, y: f32| -> [f32; 4] {
        // Bilinear, so the magnified track stays smooth.
        let fx = (x - sx0 as f32 - 0.5).clamp(0.0, sw as f32 - 1.001);
        let fy = (y - sy0 as f32 - 0.5).clamp(0.0, sh as f32 - 1.001);
        let (ix, iy) = (fx as usize, fy as usize);
        let (tx, ty) = (fx - ix as f32, fy - iy as f32);
        let (x1, y1) = ((ix + 1).min(sw - 1), (iy + 1).min(sh - 1));
        let mut out = [0f32; 4];
        for (c, value) in out.iter_mut().enumerate() {
            let top = planes[iy * sw + ix][c] * (1.0 - tx) + planes[iy * sw + x1][c] * tx;
            let bottom = planes[y1 * sw + ix][c] * (1.0 - tx) + planes[y1 * sw + x1][c] * tx;
            *value = top * (1.0 - ty) + bottom * ty;
        }
        out
    };
    let refraction = glass.refraction_strength.clamp(0.0, 2.0);
    let dispersion = glass.chromatic_dispersion.clamp(0.0, 1.0);
    let rim = glass.rim_light_intensity.clamp(0.0, 2.0);
    let (cx, cy) = (rect.center_x(), rect.center_y());
    let magnify = 1.0 / (1.0 + 0.22 * refraction);
    let bend = radius * 0.55 * refraction;
    let (lx, ly) = (-0.48f32, -0.88f32);
    let tint = if dark { 0.06 } else { 0.10 };
    for y in bounds.y0..bounds.y1 {
        for x in bounds.x0..bounds.x1 {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let (d, nx, ny) = rounded_rect_sdf(px, py, rect, radius);
            let coverage = (0.5 - d).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            // 0 at the rim, 1 a radius inside: a curved glass profile.
            let depth = (-d / radius).clamp(0.0, 1.0);
            let edge = 1.0 - depth;
            let curve = edge * edge * edge;
            // Magnify towards the centre, then let the rim pull the outside in.
            let mx = cx + (px - cx) * magnify;
            let my = cy + (py - cy) * magnify;
            let push = curve * bend;
            let split = curve * dispersion * radius * 0.18;
            let r = sample(mx + nx * (push + split), my + ny * (push + split));
            let g = sample(mx + nx * push, my + ny * push);
            let b = sample(mx + nx * (push - split), my + ny * (push - split));
            let mut c = [g[0], r[1], g[2], b[3]];
            // Glass body: a faint white lift, brighter towards the rim (Fresnel).
            let lift = tint + edge.powi(4) * 0.12;
            for channel in &mut c[1..] {
                *channel += (255.0 - *channel) * lift;
            }
            c[0] = c[0] + (255.0 - c[0]) * (tint + edge.powi(4) * 0.18);
            // A gentle specular arc on the lit edge and a faint glint opposite (thin and
            // translucent, like light caught in the rim rather than painted on), inner shadow
            // below.
            let facing = (nx * lx + ny * ly).max(0.0);
            let behind = (-(nx * lx + ny * ly)).max(0.0);
            let spec = (facing.powi(4) * edge.powi(9) * 0.42
                + behind.powi(3) * edge.powi(10) * 0.14)
                * rim;
            // No inner shadow: clear glass doesn't darken its lower edge, it only bends light.
            for channel in &mut c[1..] {
                *channel = (*channel + 255.0 * spec).min(255.0);
            }
            c[0] = c[0].max(255.0 * spec.min(1.0));
            let alpha = c[0];
            for channel in &mut c[1..] {
                *channel = channel.min(alpha);
            }
            let out = c
                .iter()
                .zip([24u32, 16, 8, 0])
                .fold(0u32, |acc, (v, shift)| {
                    acc | ((v.round().clamp(0.0, 255.0) as u32) << shift)
                });
            let index = y as usize * canvas.width + x as usize;
            canvas.pixels[index] = lerp_premul(canvas.pixels[index], out, coverage);
        }
    }
}

/// One box-blur pass with clamped edges over interleaved premultiplied channels.
fn box_blur(planes: &mut [[f32; 4]], w: usize, h: usize, r: usize, horizontal: bool) {
    let (lines, len) = if horizontal { (h, w) } else { (w, h) };
    let at = |line: usize, i: usize| {
        if horizontal {
            line * w + i
        } else {
            i * w + line
        }
    };
    let mut row = vec![[0f32; 4]; len];
    let norm = 1.0 / (2 * r + 1) as f32;
    for line in 0..lines {
        for (i, value) in row.iter_mut().enumerate() {
            *value = planes[at(line, i)];
        }
        let mut sum = [0f32; 4];
        for k in 0..=2 * r {
            let v = row[k.saturating_sub(r).min(len - 1)];
            for c in 0..4 {
                sum[c] += v[c];
            }
        }
        for i in 0..len {
            planes[at(line, i)] = sum.map(|v| v * norm);
            let add = row[(i + r + 1).min(len - 1)];
            let sub = row[i.saturating_sub(r)];
            for c in 0..4 {
                sum[c] += add[c] - sub[c];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                let palette = Palette::new(
                    &if dark {
                        FinderTheme::dark()
                    } else {
                        FinderTheme::light()
                    },
                    dark,
                );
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
