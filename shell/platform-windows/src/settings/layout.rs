use mako_chrome::{TrafficLightMetrics, TrafficLightSide, TrafficLightsLayout};
use shell_core::{AccentColor, GlassMode, GlassParameter, GlassPreset, InterfaceTheme};
use shell_ui::RectF;

use super::glyphs::SidebarGlyph;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Control {
    Interface(InterfaceTheme),
    Accent(AccentColor),
    Mode(GlassMode),
    Tint(AccentColor),
    Preset(GlassPreset),
    Reset,
    Slider(GlassParameter),
    ToggleAnimations,
    ToggleGenie,
    ToggleTopScale,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WindowButton {
    Close,
    Minimize,
    Maximize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CardKind {
    Appearance,
    Theme,
    GlassOptions,
    Material,
    WindowAnimations,
}

#[derive(Clone)]
pub(super) struct SidebarRow {
    pub label: &'static str,
    pub glyph: SidebarGlyph,
    pub color: u32,
    pub active: bool,
    pub rect: RectF,
}

#[derive(Clone, Copy)]
pub(super) struct TileChoice {
    pub control: Control,
    pub tile: RectF,
    pub label: RectF,
}

#[derive(Clone, Copy)]
pub(super) struct SliderRow {
    pub parameter: GlassParameter,
    pub rect: RectF,
    pub divider: bool,
}

#[derive(Clone, Copy)]
pub(super) struct ToggleRow {
    pub control: Control,
    pub label: &'static str,
    pub subtitle: &'static str,
    pub rect: RectF,
    pub divider: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ColorKind {
    Accent,
    Tint,
}

#[derive(Clone)]
pub(super) struct ColorRow {
    pub kind: ColorKind,
    pub label: &'static str,
    pub row: RectF,
    pub swatches: Vec<(Control, RectF)>,
}

pub(super) struct Layout {
    pub scale: f32,
    pub compact: bool,
    pub sidebar: RectF,
    pub lights: TrafficLightsLayout,
    pub search: RectF,
    pub avatar: RectF,
    pub profile_name: RectF,
    pub profile_subtitle: RectF,
    pub sidebar_rows: Vec<SidebarRow>,
    pub pane: RectF,
    pub nav_pill: RectF,
    pub title: RectF,
    pub viewport: RectF,
    pub sections: Vec<(&'static str, RectF)>,
    pub cards: Vec<(CardKind, RectF)>,
    pub interface: Vec<TileChoice>,
    pub appearance_divider: RectF,
    pub hero: RectF,
    pub modes: Vec<TileChoice>,
    pub presets: Vec<(Control, RectF)>,
    pub preset_track: RectF,
    pub colors: Vec<ColorRow>,
    pub sliders: Vec<SliderRow>,
    pub toggles: Vec<ToggleRow>,
    pub controls: Vec<(Control, RectF)>,
    pub scroll: f32,
    pub max_scroll: f32,
}

struct SidebarEntry {
    label: &'static str,
    glyph: SidebarGlyph,
    color: u32,
}

const fn entry(label: &'static str, glyph: SidebarGlyph, color: u32) -> SidebarEntry {
    SidebarEntry {
        label,
        glyph,
        color,
    }
}

const SIDEBAR_GROUPS: [&[SidebarEntry]; 3] = [
    &[
        entry("Wi-Fi", SidebarGlyph::Wifi, 0xFF_0A84FF),
        entry("Bluetooth", SidebarGlyph::Bluetooth, 0xFF_0A84FF),
        entry("Network", SidebarGlyph::Network, 0xFF_2E8BFF),
        entry("VPN", SidebarGlyph::Vpn, 0xFF_3478F6),
        entry("Battery", SidebarGlyph::Battery, 0xFF_34C759),
    ],
    &[
        entry("General", SidebarGlyph::General, 0xFF_8E8E93),
        entry("Accessibility", SidebarGlyph::Accessibility, 0xFF_0A84FF),
        entry("Appearance", SidebarGlyph::Appearance, 0xFF_1C1C1E),
        entry("Desktop & Dock", SidebarGlyph::DesktopDock, 0xFF_3A3A3C),
        entry("Displays", SidebarGlyph::Displays, 0xFF_0A84FF),
        entry("Menu Bar", SidebarGlyph::MenuBar, 0xFF_8E8E93),
        entry("Spotlight", SidebarGlyph::Spotlight, 0xFF_0A84FF),
        entry("Wallpaper", SidebarGlyph::Wallpaper, 0xFF_30B0C7),
    ],
    &[
        entry("Notifications", SidebarGlyph::Notifications, 0xFF_FF3B30),
        entry("Sound", SidebarGlyph::Sound, 0xFF_FF3B30),
    ],
];

impl Layout {
    pub fn new(width: u32, height: u32, scale: f32, scroll: f32) -> Self {
        let w = width as f32 / scale;
        let h = height as f32 / scale;
        let compact = w < 560.0;
        let column_width = if compact {
            86.0
        } else {
            (w * 0.315).clamp(210.0, 250.0)
        };
        let sidebar = pixels(
            RectF::new(8.0, 8.0, column_width - 16.0, (h - 16.0).max(0.0)),
            scale,
        );
        let lights = TrafficLightsLayout::compute_at(
            sidebar.x + (15.0 * scale).round(),
            sidebar.y + (16.0 * scale).round(),
            scale,
            TrafficLightMetrics::MACOS_STANDARD,
            TrafficLightSide::Left,
        );
        let pad = 14.0 * scale;
        // Tahoe: a full-width capsule tucked right under the traffic lights.
        let search_pad = 10.0 * scale;
        let search = snap(RectF::new(
            if compact {
                sidebar.center_x() - 16.0 * scale
            } else {
                sidebar.x + search_pad
            },
            lights.close.bottom() + 14.0 * scale,
            if compact {
                32.0 * scale
            } else {
                sidebar.width - search_pad * 2.0
            },
            32.0 * scale,
        ));
        let avatar_size = 40.0 * scale;
        let avatar = snap(RectF::new(
            sidebar.x
                + if compact {
                    (sidebar.width - avatar_size) * 0.5
                } else {
                    pad
                },
            search.bottom() + 16.0 * scale,
            avatar_size,
            avatar_size,
        ));
        let profile_left = avatar.right() + 11.0 * scale;
        let profile_name = snap(RectF::new(
            profile_left,
            avatar.y + 1.0 * scale,
            (sidebar.right() - profile_left - pad).max(1.0),
            18.0 * scale,
        ));
        let profile_subtitle = snap(RectF::new(
            profile_left,
            avatar.y + 20.0 * scale,
            (sidebar.right() - profile_left - pad).max(1.0),
            15.0 * scale,
        ));

        // Sidebar rows: grouped macOS Tahoe panes with only `Appearance` enabled.
        let row_h = 28.0 * scale;
        let stride = ((h - 184.0) / 15.0).clamp(27.0, 34.0) * scale;
        let row_h = row_h.min(stride - scale);
        let group_gap = 10.0 * scale;
        let mut row_y = avatar.bottom() + 18.0 * scale;
        let mut sidebar_rows = Vec::with_capacity(15);
        for (group_index, group) in SIDEBAR_GROUPS.iter().enumerate() {
            if group_index > 0 {
                row_y += group_gap;
            }
            for SidebarEntry {
                label,
                glyph,
                color,
            } in group.iter()
            {
                sidebar_rows.push(SidebarRow {
                    label,
                    glyph: *glyph,
                    color: *color,
                    active: *label == "Appearance",
                    rect: snap(RectF::new(
                        sidebar.x + 8.0 * scale,
                        row_y,
                        (sidebar.width - 16.0 * scale).max(1.0),
                        row_h,
                    )),
                });
                row_y += stride;
            }
        }

        // Content column: a single airy macOS preferences pane.
        let pane_x = column_width;
        let pane = pixels(RectF::new(pane_x, 0.0, (w - pane_x).max(1.0), h), scale);
        let content_x = pane_x + 16.0;
        let card_w = (w - content_x - 20.0).max(1.0);
        // Toolbar row: the glass `< >` pill and the title share the traffic lights' centre
        // line, with the pill clear of the floating sidebar like a Tahoe toolbar item.
        let toolbar_center = (lights.close.center_y() / scale).round();
        let nav_pill = pixels(
            RectF::new(pane_x + 6.0, toolbar_center - 16.0, 72.0, 32.0),
            scale,
        );
        let title = pixels(
            RectF::new(
                pane_x + 92.0,
                toolbar_center - 16.0,
                (card_w - 76.0).max(1.0),
                32.0,
            ),
            scale,
        );
        let viewport = pixels(
            RectF::new(pane_x, 58.0, (w - pane_x).max(1.0), (h - 58.0).max(0.0)),
            scale,
        );

        let mut sections = Vec::with_capacity(6);
        let mut cards = Vec::with_capacity(4);
        let mut interface = Vec::with_capacity(3);
        let mut modes = Vec::with_capacity(5);
        let mut presets = Vec::with_capacity(5);
        let mut colors = Vec::with_capacity(2);
        let mut sliders = Vec::with_capacity(8);

        let card_pad = 14.0;
        let inner_x = content_x + card_pad;
        let inner_w = (card_w - card_pad * 2.0).max(1.0);
        let appearance_top = 68.0;
        let mut y = appearance_top + 12.0;
        let stacked = inner_w < 290.0;
        let tile_gap = 8.0;
        let right = inner_x + inner_w;
        let preview_width = if stacked {
            inner_w
        } else {
            (inner_w - 115.0).min(258.0)
        };
        let preview_x = right - preview_width;
        let tile_w = ((preview_width - tile_gap * 2.0) / 3.0).max(1.0);
        let tile_h = (tile_w * 0.65).min(50.0);
        let label_width = if stacked {
            inner_w
        } else {
            preview_x - inner_x - 10.0
        };
        sections.push(("Appearance", RectF::new(inner_x, y, label_width, 20.0)));
        let tile_y = y + if stacked { 24.0 } else { 0.0 };
        for (index, theme) in InterfaceTheme::ALL.into_iter().enumerate() {
            let x = preview_x + index as f32 * (tile_w + tile_gap);
            interface.push(TileChoice {
                control: Control::Interface(theme),
                tile: RectF::new(x, tile_y, tile_w, tile_h),
                label: RectF::new(x, tile_y + tile_h + 2.0, tile_w, 16.0),
            });
        }
        y = tile_y + tile_h + 32.0;
        let appearance_divider = RectF::new(inner_x, y - 7.0, inner_w, 1.0 / scale);
        sections.push(("Liquid Glass", RectF::new(inner_x, y, label_width, 20.0)));
        let hero_y = y + if stacked { 24.0 } else { 0.0 };
        let hero = RectF::new(
            preview_x,
            hero_y,
            preview_width,
            (preview_width * 0.57).min(142.0),
        );
        y = hero.bottom() + 9.0;
        sliders.push(SliderRow {
            parameter: GlassParameter::Tint,
            rect: RectF::new(inner_x, y, inner_w, 36.0),
            divider: true,
        });
        let appearance_bottom = y + 42.0;
        cards.push((
            CardKind::Appearance,
            RectF::new(
                content_x,
                appearance_top,
                card_w,
                appearance_bottom - appearance_top,
            ),
        ));
        y = appearance_bottom + 16.0;
        sections.push(("Theme", RectF::new(content_x, y, card_w, 16.0)));
        y += 22.0;
        let theme_top = y;
        let theme_inner = inner_w;
        let mut theme_y = theme_top + 8.0;
        for (kind, label) in [
            (ColorKind::Accent, "Color"),
            (ColorKind::Tint, "Tint Color"),
        ] {
            let (row, bottom) = color_row(kind, label, inner_x, theme_y, theme_inner, 88.0);
            colors.push(row);
            theme_y = bottom;
        }
        theme_y += 6.0;
        cards.push((
            CardKind::Theme,
            RectF::new(content_x, theme_top, card_w, theme_y - theme_top),
        ));

        y = theme_y + 16.0;
        sections.push(("Glass Options", RectF::new(content_x, y, card_w, 16.0)));
        let options_top = y + 22.0;
        y = options_top + 12.0;
        let (mode_choices, mode_bottom) = tile_grid(
            &GlassMode::ALL.map(Control::Mode),
            inner_x,
            y,
            inner_w,
            72.0,
            12.0,
            48.0,
            16.0,
            10.0,
        );
        modes.extend(mode_choices);
        y = mode_bottom + 10.0;
        sections.push(("Presets", RectF::new(inner_x, y, inner_w, 16.0)));
        y += 20.0;
        // A Tahoe segmented control for the presets, with Reset as its own push button.
        let reset_w = 64.0;
        let mut preset_track = RectF::new(inner_x, y, (inner_w - reset_w - 10.0).max(1.0), 24.0);
        let segments = [
            GlassPreset::Tahoe,
            GlassPreset::Crystal,
            GlassPreset::Frosted,
            GlassPreset::WetIce,
        ];
        let segment_w = (preset_track.width - 4.0) / segments.len() as f32;
        for (index, preset) in segments.into_iter().enumerate() {
            presets.push((
                Control::Preset(preset),
                RectF::new(
                    preset_track.x + 2.0 + index as f32 * segment_w,
                    y + 2.0,
                    segment_w,
                    20.0,
                ),
            ));
        }
        presets.push((
            Control::Reset,
            RectF::new(inner_x + inner_w - reset_w, y, reset_w, 24.0),
        ));
        let preset_bottom = preset_track.bottom();
        let options_bottom = preset_bottom + 12.0;
        cards.push((
            CardKind::GlassOptions,
            RectF::new(content_x, options_top, card_w, options_bottom - options_top),
        ));

        y = options_bottom + 16.0;
        sections.push(("Material", RectF::new(content_x, y, card_w, 16.0)));
        y += 22.0;
        let material_top = y;
        for (index, parameter) in GlassParameter::ALL
            .into_iter()
            .filter(|parameter| *parameter != GlassParameter::Tint)
            .enumerate()
        {
            sliders.push(SliderRow {
                parameter,
                rect: RectF::new(inner_x, y, inner_w, 34.0),
                divider: index > 0,
            });
            y += 34.0;
        }
        y += 6.0;
        cards.push((
            CardKind::Material,
            RectF::new(content_x, material_top, card_w, y - material_top),
        ));

        y += 16.0;
        sections.push(("Window Animations", RectF::new(content_x, y, card_w, 16.0)));
        y += 22.0;
        let anim_top = y;
        let mut toggles = Vec::with_capacity(3);
        let toggle_specs = [
            (
                Control::ToggleAnimations,
                "Window animations",
                "Hardware-accelerated GPU transitions while Mako Shell is open",
            ),
            (
                Control::ToggleGenie,
                "Genie effect",
                "Liquid funnel when minimizing and restoring from the Dock",
            ),
            (
                Control::ToggleTopScale,
                "Top-to-bottom scale",
                "Top-anchored scale for opening, closing, and maximizing apps",
            ),
        ];
        for (index, (control, label, subtitle)) in toggle_specs.into_iter().enumerate() {
            toggles.push(ToggleRow {
                control,
                label,
                subtitle,
                rect: RectF::new(inner_x, y, inner_w, 40.0),
                divider: index > 0,
            });
            y += 40.0;
        }
        y += 6.0;
        cards.push((
            CardKind::WindowAnimations,
            RectF::new(content_x, anim_top, card_w, y - anim_top),
        ));

        let max_scroll = (y + 18.0 - h).max(0.0);
        let scroll = scroll.clamp(0.0, max_scroll);
        let map = |rect: RectF| {
            pixels(
                RectF::new(rect.x, rect.y - scroll, rect.width, rect.height),
                scale,
            )
        };
        for (_, rect) in &mut sections {
            *rect = map(*rect);
        }
        for (_, rect) in &mut cards {
            *rect = map(*rect);
        }
        for choice in &mut interface {
            choice.tile = map(choice.tile);
            choice.label = map(choice.label);
        }
        let appearance_divider = map(appearance_divider);
        let hero = map(hero);
        for choice in &mut modes {
            choice.tile = map(choice.tile);
            choice.label = map(choice.label);
        }
        for (_, rect) in &mut presets {
            *rect = map(*rect);
        }
        preset_track = map(preset_track);
        for row in &mut colors {
            row.row = map(row.row);
            for (_, rect) in &mut row.swatches {
                *rect = map(*rect);
            }
        }
        for row in &mut sliders {
            row.rect = map(row.rect);
        }
        for row in &mut toggles {
            row.rect = map(row.rect);
        }

        let mut controls = Vec::with_capacity(42);
        for choice in &interface {
            controls.push((choice.control, choice_hit_rect(*choice)));
        }
        for choice in &modes {
            controls.push((choice.control, choice_hit_rect(*choice)));
        }
        controls.extend(presets.iter().copied());
        controls.extend(
            sliders
                .iter()
                .map(|row| (Control::Slider(row.parameter), row.rect)),
        );
        for row in &colors {
            controls.extend(row.swatches.iter().copied());
        }
        controls.extend(toggles.iter().map(|row| (row.control, row.rect)));
        controls.sort_unstable_by_key(|(_, rect)| (rect.y as i32, rect.x as i32));

        Self {
            scale,
            compact,
            sidebar,
            lights,
            search,
            avatar,
            profile_name,
            profile_subtitle,
            sidebar_rows,
            pane,
            nav_pill,
            title,
            viewport,
            sections,
            cards,
            interface,
            appearance_divider,
            hero,
            modes,
            presets,
            preset_track,
            colors,
            sliders,
            toggles,
            controls,
            scroll,
            max_scroll,
        }
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Control> {
        self.viewport.contains(x, y).then_some(())?;
        self.controls
            .iter()
            .find_map(|&(control, rect)| rect.contains(x, y).then_some(control))
    }

    pub fn window_button(&self, x: f32, y: f32) -> Option<WindowButton> {
        [
            (self.lights.close, WindowButton::Close),
            (self.lights.minimize, WindowButton::Minimize),
            (self.lights.maximize, WindowButton::Maximize),
        ]
        .into_iter()
        .find_map(|(rect, button)| rect.contains(x, y).then_some(button))
    }

    pub fn slider_track(&self, row: RectF) -> RectF {
        let x = (row.x + (row.width * 0.46).min(190.0 * self.scale)).round();
        let available = row.right() - x;
        let value_width = (48.0 * self.scale).min(available * 0.35);
        RectF::new(
            x,
            row.center_y(),
            (available - value_width).max(1.0).round(),
            3.5 * self.scale,
        )
    }
}

fn choice_hit_rect(choice: TileChoice) -> RectF {
    RectF::new(
        choice.tile.x,
        choice.tile.y,
        choice.tile.width,
        choice.label.bottom() - choice.tile.y,
    )
}

/// Builds a responsive row of miniature visual tiles with captions underneath.
#[allow(clippy::too_many_arguments)]
fn tile_grid(
    controls: &[Control],
    x: f32,
    y: f32,
    width: f32,
    min_tile: f32,
    gap: f32,
    tile_h: f32,
    label_h: f32,
    row_gap: f32,
) -> (Vec<TileChoice>, f32) {
    let columns = (((width + gap) / (min_tile + gap)).floor() as usize).clamp(1, controls.len());
    let cell = (width - gap * (columns - 1) as f32) / columns as f32;
    let mut choices = Vec::with_capacity(controls.len());
    for (index, control) in controls.iter().copied().enumerate() {
        let column = index % columns;
        let row = index / columns;
        let tile = RectF::new(
            x + column as f32 * (cell + gap),
            y + row as f32 * (tile_h + label_h + row_gap),
            cell,
            tile_h,
        );
        choices.push(TileChoice {
            control,
            tile,
            label: RectF::new(tile.x, tile.bottom() + 2.0, tile.width, label_h),
        });
    }
    let rows = controls.len().div_ceil(columns) as f32;
    (
        choices,
        y + rows * (tile_h + label_h) + (rows - 1.0).max(0.0) * row_gap,
    )
}

fn color_row(
    kind: ColorKind,
    label: &'static str,
    x: f32,
    y: f32,
    width: f32,
    label_width: f32,
) -> (ColorRow, f32) {
    let value_width = 72.0;
    let stride = 21.0;
    let available = (width - label_width - value_width - 10.0).max(stride);
    let columns = ((available / stride).floor() as usize).clamp(1, 9);
    let rows = 9usize.div_ceil(columns);
    let height = (14.0 + rows as f32 * stride).max(42.0);
    let swatch_x = x + (width - value_width - columns as f32 * stride - 8.0).max(label_width);
    let swatch_y = y + (height - (rows as f32 * stride - 6.0)) * 0.5;
    let mut swatches = Vec::with_capacity(9);
    for (index, color) in AccentColor::ALL.into_iter().enumerate() {
        let column = index % columns;
        let row = index / columns;
        let control = match kind {
            ColorKind::Accent => Control::Accent(color),
            ColorKind::Tint => Control::Tint(color),
        };
        swatches.push((
            control,
            RectF::new(
                swatch_x + column as f32 * stride,
                swatch_y + row as f32 * stride,
                18.0,
                18.0,
            ),
        ));
    }
    let row = ColorRow {
        kind,
        label,
        row: RectF::new(x, y, width, height),
        swatches,
    };
    (row, y + height)
}

fn pixels(r: RectF, scale: f32) -> RectF {
    let x = (r.x * scale).round();
    let y = (r.y * scale).round();
    RectF::new(
        x,
        y,
        (r.right() * scale).round() - x,
        (r.bottom() * scale).round() - y,
    )
}

fn snap(r: RectF) -> RectF {
    let x = r.x.round();
    let y = r.y.round();
    RectF::new(
        x,
        y,
        (r.right().round() - x).max(1.0),
        (r.bottom().round() - y).max(1.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_contents_are_inset_and_appearance_thumbnails_stay_in_one_right_aligned_row() {
        for (width, height, dpi) in [(780, 720, 1.0), (975, 900, 1.25), (680, 420, 1.0)] {
            let layout = Layout::new(width, height, dpi, 0.0);
            assert!(layout.sidebar.x >= 6.0 * dpi && layout.sidebar.y >= 6.0 * dpi);
            assert!(layout.sidebar.bottom() <= height as f32 - 6.0 * dpi);
            assert!(layout.pane.x > layout.sidebar.right());
            let [light, dark, auto] = layout.interface.as_slice() else {
                panic!("expected three appearance thumbnails");
            };
            assert_eq!(light.tile.y, dark.tile.y);
            assert_eq!(dark.tile.y, auto.tile.y);
            assert!(light.tile.x > layout.pane.x + 80.0 * dpi);
            assert!(auto.tile.right() > width as f32 - 40.0 * dpi);
            assert!(light.tile.width <= 86.0 * dpi);
            assert!(layout.hero.width < layout.pane.width * 0.66);
            assert!((layout.hero.right() - auto.tile.right()).abs() <= 1.0);
            let color = &layout.colors[0];
            assert!(color.row.y > layout.sliders[0].rect.bottom());
            assert!(layout.modes[0].tile.y > color.row.bottom());
        }
    }

    #[test]
    fn controls_and_titlebar_share_physical_pixels_at_each_dpi() {
        for dpi in [1.0, 1.25, 1.5, 2.0] {
            let width = (780.0 * dpi) as u32;
            let height = (720.0 * dpi) as u32;
            let layout = Layout::new(width, height, dpi, 0.0);
            let light = layout.lights.close;
            assert!((light.center_y() - 30.0 * dpi).abs() <= 1.0);
            for &(control, rect) in &layout.controls {
                assert_eq!(rect.x.fract(), 0.0);
                assert_eq!(rect.y.fract(), 0.0);
                assert!(rect.right() <= width as f32);
                if layout.viewport.contains(rect.center_x(), rect.center_y()) {
                    assert_eq!(layout.hit(rect.center_x(), rect.center_y()), Some(control));
                }
            }
            let end = Layout::new(width, height, dpi, f32::MAX);
            let &(control, shadow) = end.controls.last().unwrap();
            assert_eq!(end.hit(shadow.center_x(), shadow.center_y()), Some(control));
            assert!(end.hit(shadow.center_x(), end.viewport.y - 1.0).is_none());
            assert_eq!(layout.sidebar_rows.len(), 15);
            assert!(
                layout
                    .sidebar_rows
                    .iter()
                    .all(|row| row.rect.bottom() <= layout.sidebar.bottom())
            );
            assert_eq!(
                layout
                    .sidebar_rows
                    .iter()
                    .filter(|row| row.active)
                    .map(|row| row.label)
                    .collect::<Vec<_>>(),
                vec!["Appearance"]
            );
            assert!(layout.search.bottom() > layout.lights.close.bottom());
            assert!(layout.avatar.bottom() < layout.sidebar_rows[0].rect.y);
            assert_eq!(layout.interface.len(), 3);
            assert_eq!(layout.modes.len(), 5);
            assert_eq!(layout.presets.len(), 5);
            assert_eq!(layout.sliders.len(), 8);
            assert_eq!(layout.colors.len(), 2);
            assert_eq!(layout.toggles.len(), 3);
            assert_eq!(layout.controls.len(), 42);
        }
    }
}
