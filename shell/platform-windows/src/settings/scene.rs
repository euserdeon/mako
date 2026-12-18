use std::collections::HashMap;
use std::time::Instant;

use mako_chrome::TrafficLightRasterCache;
use mako_ui::canvas::{Canvas, ClipRect as RenderClip};
use mako_ui::color::{blend_straight, color_argb, straight_to_premul, with_alpha};
use mako_ui::geom::{RectF, inflate, pill_overlap};
use mako_ui::icons::{ToolbarIconAtlas, ToolbarIconKind, blit_toolbar_icon};
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::ThemeTokens as Palette;
use mako_ui::widgets::button::{ButtonLook as PushButtonLook, ButtonVariant, draw_button};
use mako_ui::widgets::chrome::{draw_nav_pill, draw_traffic_lights};
pub(super) use mako_ui::widgets::chrome::{Lights, NavState};
use mako_ui::widgets::segmented::{Segment, draw_segmented_sized};
pub(super) use mako_ui::widgets::sidebar::SidebarMotion;
use mako_ui::widgets::sidebar::{draw_sidebar_material, draw_sidebar_pills, draw_sidebar_tile};
use mako_ui::widgets::slider::{SliderLook, draw_slider_track_and_knob};
use mako_ui::widgets::swatch::{draw_swatch, draw_thumbnail_ring};
use mako_ui::widgets::switch::{SwitchLook, draw_switch};
use shell_core::i18n::{Language, SettingsStrings, settings_strings};
use shell_core::{Appearance, GlassMode, IconBitmap, InterfaceTheme, ScreenRect};
use shell_ports::SystemFonts;

use mako_ui::widgets::popup::{self, ButtonLook, PopupList};

use super::glyphs::{self, SidebarGlyph};
use super::layout::{
    ActionRow, ColorKind, ColorRow, Control, DynamicSubtitle, GeneralState, Layout, LinkRow, Page, Popup,
    PopupRow, SidebarRow, SliderId, SliderRow, StatusRow, TileChoice, ToggleRow,
};
use super::search::SearchEntry;
use super::user_profile::UserProfileView;

/// Live state of the sidebar search capsule and filtered result list.
#[derive(Default)]
pub(super) struct SearchView {
    pub query: String,
    pub focused: bool,
    pub results: Vec<SearchEntry>,
    pub selected: usize,
    pub hovered: Option<usize>,
    pub hovered_clear: bool,
}

/// Live desktop wallpaper thumbnail & display names shown in Settings → Wallpaper.
#[derive(Default)]
pub(super) struct WallpaperView {
    pub preview: Option<IconBitmap>,
    pub current_name: String,
    pub light_name: String,
    pub dark_name: String,
}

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
    /// The list a pop-up button opened, until it has faded out.
    pub list: Option<PopupList<Popup>>,
    /// Page history on the toolbar pill.
    pub nav: NavState,
    /// The slider whose knob is (or is settling back from being) liquid.
    pub slider_motion: Option<SliderMotion>,
    /// The switch whose knob is moving or liquid.
    pub switch_motion: Option<SwitchMotion>,
    /// The sidebar's selection and hover pills.
    pub sidebar: SidebarMotion,
    /// Interactive sidebar search field and live filtered results.
    pub search: SearchView,
    /// OS/shell-level General pane toggles & recovery watchdog status.
    pub general: GeneralState,
    /// Desktop wallpaper preview thumbnail & chosen filenames (Settings → Wallpaper).
    pub wallpaper: WallpaperView,
    /// Signed-in Windows user name, optional email, and circular account picture.
    pub user_profile: UserProfileView,
    /// How bright the wallpaper behind the sidebar is (0..=1), once known.
    pub backdrop_luma: Option<f32>,
}

/// Spring-driven state of the switch being pressed, dragged or flipped.
pub(super) type SwitchMotion = mako_ui::widgets::switch::SwitchMotion<Control>;

/// Spring-driven state of a dragged slider knob.
pub(super) type SliderMotion = mako_ui::widgets::slider::SliderMotion<SliderId>;

/// A picture of the Appearance pane that looks the same from frame to frame.
#[derive(Clone, Copy, PartialEq)]
enum Picture {
    /// The miniature desktop of a choice, without its ring and label.
    Tile(Control),
    /// The photo under the glass sample.
    Photo,
}

/// The pictures as they were drawn, copied back instead of drawn again. Each is opaque: it
/// covers its rectangle up to the corners, where the card shows.
#[derive(Default)]
struct Pictures {
    /// The card's colour and the scale they were drawn for.
    look: (u32, f32),
    kept: Vec<(Picture, ScreenRect, Vec<u32>)>,
}

impl Pictures {
    /// Forgets them all if they were drawn for another card or scale.
    fn look(&mut self, card: u32, scale: f32) {
        if self.look != (card, scale) {
            self.look = (card, scale);
            self.kept.clear();
        }
    }

    /// Where `rect` is, if on whole pixels, as the layout has it.
    fn place(rect: RectF) -> Option<ScreenRect> {
        let whole = [rect.x, rect.y, rect.width, rect.height]
            .iter()
            .all(|side| side.fract() == 0.0);
        whole.then_some(ScreenRect::new(
            rect.x as i32,
            rect.y as i32,
            rect.width as i32,
            rect.height as i32,
        ))
    }

    /// Copies `picture` to `rect`, or draws it in local `(0, 0)` coordinates, caches it, and
    /// copies it so integer-pixel scrolling never drifts by a floating-point ULP.
    fn draw_or_put(
        &mut self,
        canvas: &mut Canvas<'_>,
        picture: Picture,
        rect: RectF,
        paint: impl FnOnce(&mut Canvas<'_>, RectF),
    ) {
        let Some(at) = Self::place(rect) else {
            paint(canvas, rect);
            return;
        };
        if self.put(canvas, picture, rect) {
            return;
        }
        let (w, h) = (at.width.max(0) as usize, at.height.max(0) as usize);
        if w == 0 || h == 0 {
            return;
        }
        let mut pixels = vec![straight_to_premul(self.look.0); w * h];
        let local_rect = RectF::new(0.0, 0.0, w as f32, h as f32);
        {
            let mut local = Canvas::new(&mut pixels, w, h);
            paint(&mut local, local_rect);
        }
        self.kept.retain(|(id, ..)| *id != picture);
        self.kept.push((picture, at, pixels));
        let _ = self.put(canvas, picture, rect);
    }

    /// Copies `picture` to `rect`, or returns `false` for it to be drawn.
    fn put(&self, canvas: &mut Canvas<'_>, picture: Picture, rect: RectF) -> bool {
        let Some(at) = Self::place(rect) else {
            return false;
        };
        let Some((_, _, pixels)) = self.kept.iter().find(|(id, size, _)| {
            *id == picture && (size.width, size.height) == (at.width, at.height)
        }) else {
            return false;
        };
        let part = canvas.clip.intersect(RenderClip::from_rect_f(rect));
        if part.is_empty() {
            return true;
        }
        let width = (part.x1 - part.x0) as usize;
        for y in part.y0..part.y1 {
            let from = ((y - at.y) * at.width + part.x0 - at.x) as usize;
            let to = y as usize * canvas.width + part.x0 as usize;
            canvas.pixels[to..to + width].copy_from_slice(&pixels[from..from + width]);
        }
        true
    }
}

pub(super) struct Scene {
    text: TextEngine,
    icons: ToolbarIconAtlas,
    traffic_cache: TrafficLightRasterCache,
    glyphs: HashMap<(SidebarGlyph, u32), Vec<u8>>,
    lake: IconBitmap,
    pictures: Pictures,
    popup_scratch: Vec<u32>,
    /// What Settings says, as the layout being drawn has it.
    strings: &'static SettingsStrings,
}

impl Scene {
    pub fn new(fonts: &SystemFonts) -> Self {
        Self {
            text: TextEngine::from_system_fonts(fonts),
            icons: ToolbarIconAtlas::new(),
            traffic_cache: TrafficLightRasterCache::new(),
            glyphs: HashMap::new(),
            lake: lake_preview(),
            pictures: Pictures::default(),
            popup_scratch: Vec::new(),
            strings: settings_strings(Language::default()),
        }
    }

    /// Draws every picture anew the next time.
    #[cfg(test)]
    pub fn forget_pictures(&mut self) {
        self.pictures.kept.clear();
    }

    /// Draws each pop-up button of `layout` in around the choice it shows.
    pub fn fit_popups(&mut self, layout: &mut Layout, appearance: &Appearance, general: GeneralState) {
        let s = layout.scale;
        layout.fit_popups_with(appearance, general, |label| {
            popup::button_width(popup::label_width(&mut self.text, label, s), s)
        });
    }

    /// The list of `row`'s choices, opening over its button.
    pub fn open_list(
        &mut self,
        layout: &Layout,
        row: &PopupRow,
        appearance: &Appearance,
        general: GeneralState,
        now: Instant,
    ) -> PopupList<Popup> {
        let labels: Vec<_> = row.choices.iter().map(|&(_, label)| label).collect();
        let widest = labels.iter().fold(0.0, |widest: f32, label| {
            widest.max(popup::label_width(&mut self.text, label, layout.scale))
        });
        PopupList::open(
            row.id,
            row.button,
            labels,
            row.chosen_with(appearance, general),
            widest,
            layout.pane,
            layout.scale,
            now,
        )
    }

    pub fn draw(
        &mut self,
        frame: &mut Canvas<'_>,
        layout: &Layout,
        view: &View,
        backdrop: bool,
        damage: ScreenRect,
    ) {
        self.strings = layout.strings;
        let palette = Palette::from_appearance(&view.appearance, view.os_dark);
        self.pictures.look(palette.card, layout.scale);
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
            self.draw_pane(&mut pane, layout, view, &palette);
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
        self.draw_search(canvas, layout, view, palette, s);
        if !layout.compact && !view.search.query.is_empty() {
            self.draw_search_results(canvas, layout, view, palette, s);
            return;
        }
        self.draw_profile(canvas, layout, view, palette, s);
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

    fn draw_search(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View,
        palette: &Palette,
        s: f32,
    ) {
        let search = layout.search;
        // A Liquid Glass capsule: lifted off the sidebar material by a soft shadow, lit from
        // above and edged with a specular rim, so it reads over any wallpaper.
        // No drop shadow: under the sidebar's blur it read as a smudge below the field.
        let radius = search.height * 0.5;
        canvas.fill_rounded_gradient(search, radius, palette.search_top, palette.search);
        if view.focused && view.search.focused {
            let ring = inflate(search, (1.0 * s).round());
            let ring_color = with_alpha(palette.blue, 0.85);
            canvas.stroke_rounded_rect_specular(
                ring,
                ring.height * 0.5,
                ring_color,
                ring_color,
            );
            canvas.stroke_rounded_rect_specular(search, radius, ring_color, ring_color);
        } else {
            canvas.stroke_rounded_rect_specular(
                search,
                radius,
                palette.search_rim,
                palette.search_rim_low,
            );
        }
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
        if layout.compact {
            return;
        }

        let has_query = !view.search.query.is_empty();
        let text_left = search.x + (29.0 * s).round();
        let right_pad = if has_query {
            (28.0 * s).round()
        } else {
            (8.0 * s).round()
        };
        let text_rect = RectF::new(
            text_left,
            search.y,
            (search.right() - text_left - right_pad).max(1.0),
            search.height,
        );
        let font_px = (13.5 * s).round();
        if has_query {
            self.text.draw_text_in_rect(
                canvas,
                &view.search.query,
                text_rect,
                FontFace::Regular,
                font_px,
                palette.primary,
            );
            if view.focused && view.search.focused {
                let measured = self
                    .text
                    .measure_width(&view.search.query, FontFace::Regular, font_px)
                    .min(text_rect.width - 2.0 * s);
                let caret_x = (text_rect.x + measured + 1.0 * s).round();
                let caret_h = (15.0 * s).round();
                canvas.fill_rounded_rect(
                    RectF::new(
                        caret_x,
                        (search.center_y() - caret_h * 0.5).round(),
                        (1.5 * s).max(1.5),
                        caret_h,
                    ),
                    0.75 * s,
                    palette.blue,
                );
            }
            // Crisp circular `×` clear button on the right edge of the capsule.
            let clear = layout.search_clear_rect();
            let bg_alpha = if view.search.hovered_clear { 0.34 } else { 0.20 };
            canvas.fill_circle(
                clear.center_x(),
                clear.center_y(),
                clear.width * 0.5,
                with_alpha(palette.primary, bg_alpha),
            );
            self.text.draw_text_centered(
                canvas,
                "×",
                RectF::new(clear.x, clear.y - 0.5 * s, clear.width, clear.height),
                FontFace::Semibold,
                (12.0 * s).round(),
                palette.primary,
            );
        } else {
            let ph_alpha = if view.search.focused { 0.52 } else { 0.88 };
            self.text.draw_text_in_rect(
                canvas,
                self.strings.search,
                text_rect,
                FontFace::Regular,
                font_px,
                with_alpha(palette.primary, ph_alpha),
            );
            if view.focused && view.search.focused {
                let caret_h = (15.0 * s).round();
                canvas.fill_rounded_rect(
                    RectF::new(
                        text_rect.x.round(),
                        (search.center_y() - caret_h * 0.5).round(),
                        (1.5 * s).max(1.5),
                        caret_h,
                    ),
                    0.75 * s,
                    palette.blue,
                );
            }
        }
    }

    fn draw_search_results(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View,
        palette: &Palette,
        s: f32,
    ) {
        if view.search.results.is_empty() {
            let empty_rect = RectF::new(
                layout.sidebar.x + 12.0 * s,
                layout.search.bottom() + 28.0 * s,
                (layout.sidebar.width - 24.0 * s).max(1.0),
                22.0 * s,
            );
            self.text.draw_text_centered(
                canvas,
                self.strings.search_no_results,
                empty_rect,
                FontFace::Regular,
                (13.0 * s).round(),
                with_alpha(palette.primary, 0.55),
            );
            return;
        }

        let radius = (8.0 * s).round();
        let icon_size = (21.0 * s).round();
        for (idx, entry) in view.search.results.iter().enumerate() {
            let Some(rect) = layout.search_result_rect(idx) else {
                break;
            };
            let selected = idx == view.search.selected;
            let hovered = view.search.hovered == Some(idx);
            if selected {
                canvas.fill_rounded_rect(rect, radius, palette.blue);
            } else if hovered {
                canvas.fill_rounded_rect(rect, radius, with_alpha(palette.primary, 0.10));
            }
            let icon = RectF::new(
                rect.x + (9.0 * s).round(),
                (rect.center_y() - icon_size * 0.5).round(),
                icon_size,
                icon_size,
            );
            draw_sidebar_tile(canvas, icon, entry.color, s);
            self.blit_glyph(
                canvas,
                entry.glyph,
                (15.0 * s).round() as u32,
                icon.center_x(),
                icon.center_y(),
                0xFF_FFFFFF,
            );
            let tx = rect.x + (36.0 * s).round();
            let tw = (rect.right() - tx - 8.0 * s).max(1.0);
            let title_color = if selected {
                0xFF_FFFFFF
            } else {
                palette.primary
            };
            let sub_color = if selected {
                with_alpha(0xFF_FFFFFF, 0.84)
            } else {
                with_alpha(palette.primary, 0.60)
            };
            self.text.draw_text_in_rect(
                canvas,
                entry.title,
                RectF::new(tx, rect.y + 4.0 * s, tw, 17.0 * s),
                if selected {
                    FontFace::Semibold
                } else {
                    FontFace::Regular
                },
                (12.5 * s).round(),
                title_color,
            );
            self.text.draw_text_in_rect(
                canvas,
                entry.subtitle,
                RectF::new(tx, rect.y + 21.0 * s, tw, 15.0 * s),
                FontFace::Regular,
                (11.0 * s).round(),
                sub_color,
            );
        }
    }

    fn draw_profile(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View,
        palette: &Palette,
        s: f32,
    ) {
        self.draw_avatar(canvas, layout.avatar, &view.user_profile, palette, s);
        if layout.compact {
            return;
        }
        let display_name = if view.user_profile.name.is_empty() {
            "Mako"
        } else {
            view.user_profile.name.as_str()
        };
        let subtitle = view
            .user_profile
            .email
            .as_deref()
            .filter(|e| !e.is_empty())
            .unwrap_or(self.strings.local_account);
        self.text.draw_text_in_rect(
            canvas,
            display_name,
            layout.profile_name,
            FontFace::Semibold,
            (14.0 * s).round(),
            palette.primary,
        );
        self.text.draw_text_in_rect(
            canvas,
            subtitle,
            layout.profile_subtitle,
            FontFace::Regular,
            (12.0 * s).round(),
            with_alpha(palette.primary, 0.88),
        );
    }

    fn draw_avatar(
        &mut self,
        canvas: &mut Canvas<'_>,
        rect: RectF,
        profile: &UserProfileView,
        palette: &Palette,
        s: f32,
    ) {
        let (cx, cy) = (rect.center_x(), rect.center_y());
        let radius = rect.width * 0.5;
        if let Some(photo) = profile.avatar.as_ref().filter(|b| !b.bgra_premul.is_empty()) {
            blit_circular_avatar(canvas, photo, rect);
            // Crisp 1px Liquid Glass rim around the circular account picture.
            canvas.stroke_rounded_rect_specular(
                rect,
                radius,
                palette.search_rim,
                palette.search_rim_low,
            );
            return;
        }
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
        let initial = profile.initial();
        self.text.draw_text_centered(
            canvas,
            &initial,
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
        // What is drawn may reach past its own rectangle: rings, shadows and lenses do.
        let reach = (12.0 * s).ceil() as i32;
        let near = RenderClip {
            x0: content.clip.x0 - reach,
            y0: content.clip.y0 - reach,
            x1: content.clip.x1 + reach,
            y1: content.clip.y1 + reach,
        };

        for (_, rect) in &layout.cards {
            if RenderClip::from_rect_f(*rect)
                .intersect(near)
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
                .intersect(near)
                .is_empty()
            {
                continue;
            }
            let standalone = layout.page == Page::Appearance
                && [self.strings.appearance, self.strings.liquid_glass].contains(title);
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
            if *title == self.strings.material && rect.width >= 280.0 * s {
                let note = if view.dock_has_optics {
                    self.strings.material_live
                } else {
                    self.strings.material_preview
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
                .intersect(near)
                .is_empty()
            {
                continue;
            }
            self.draw_interface_tile(&mut content, choice, view, palette, s);
        }
        if layout.page == Page::Appearance
            && !RenderClip::from_rect_f(layout.hero)
                .intersect(near)
                .is_empty()
        {
            self.draw_hero(&mut content, layout.hero, view, palette, s);
        }
        if layout.page == Page::Wallpaper
            && !RenderClip::from_rect_f(layout.wallpaper_hero)
                .intersect(near)
                .is_empty()
        {
            self.draw_wallpaper_hero(&mut content, layout.wallpaper_hero, view, palette, s);
        }
        for choice in &layout.modes {
            if RenderClip::from_rect_f(choice_hit(choice))
                .intersect(near)
                .is_empty()
            {
                continue;
            }
            self.draw_mode_tile(&mut content, choice, view, palette, s);
        }
        if layout.page == Page::Appearance {
            self.draw_presets(&mut content, layout, view, palette, s);
        }
        for (index, row) in layout.colors.iter().enumerate() {
            if RenderClip::from_rect_f(row.row)
                .intersect(near)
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
                .intersect(near)
                .is_empty()
            {
                continue;
            }
            self.draw_slider(&mut content, layout, row, view, palette, s);
        }
        for row in &layout.toggles {
            if RenderClip::from_rect_f(row.rect)
                .intersect(near)
                .is_empty()
            {
                continue;
            }
            self.draw_toggle_row(&mut content, layout, row, view, palette, s);
        }
        for row in &layout.popups {
            if RenderClip::from_rect_f(row.rect)
                .intersect(near)
                .is_empty()
            {
                continue;
            }
            self.draw_popup_row(&mut content, row, view, palette, s);
        }
        for row in &layout.actions {
            if RenderClip::from_rect_f(row.rect)
                .intersect(near)
                .is_empty()
            {
                continue;
            }
            self.draw_action_row(&mut content, row, view, palette, s);
        }
        for row in &layout.statuses {
            if RenderClip::from_rect_f(row.rect)
                .intersect(near)
                .is_empty()
            {
                continue;
            }
            self.draw_status_row(&mut content, row, view, palette, s);
        }
        for row in &layout.links {
            if RenderClip::from_rect_f(row.press)
                .intersect(near)
                .is_empty()
            {
                continue;
            }
            self.draw_link_row(&mut content, row, view, palette, s);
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
        // Over everything: a list near the top reaches up past the header.
        if let Some(list) = &view.list {
            let glass = view.appearance.glass;
            popup::draw_list_with_scratch(
                canvas,
                &mut self.text,
                list,
                glass,
                palette,
                &mut self.popup_scratch,
            );
        }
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
            layout.page.title(self.strings),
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
        let picture = Picture::Tile(choice.control);
        self.pictures
            .draw_or_put(canvas, picture, choice.tile, |local, tile| {
                draw_desktop_thumbnail(local, tile, theme, s);
                local.round_corners(tile, radius, straight_to_premul(palette.card));
                local.stroke_rounded_rect_specular(tile, radius, 0x22_FFFFFF, 0x22_000000);
            });
        // The ring goes on after the corner mask, which would otherwise paint over the ring
        // where it crosses the tile's square bounding-box corners.
        draw_thumbnail_ring(
            canvas,
            choice.tile,
            radius,
            selected,
            hovered,
            focused,
            palette,
            s,
        );
        self.text.draw_text_centered(
            canvas,
            theme.label(self.strings),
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
        let lake = &self.lake;
        self.pictures
            .draw_or_put(canvas, Picture::Photo, rect, |local, area| {
                local.fill_rounded_rect(area, radius, 0xFF_38464B);
                local.blit_bitmap(lake, area, 1.0);
            });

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
                self.strings.search,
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
                self.strings.hero_caption,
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
    ) {
        let Control::Mode(mode) = choice.control else {
            return;
        };
        let selected = mode == view.appearance.glass.style;
        let hovered = view.hovered == Some(choice.control);
        let focused = view.focused && view.keyboard_focus == Some(choice.control);
        let tile = choice.tile;
        let radius = (11.0 * s).round();
        let picture = Picture::Tile(choice.control);
        let lake = &self.lake;
        self.pictures
            .draw_or_put(canvas, picture, tile, |local, area| {
                Self::draw_mode_picture(lake, local, mode, area, radius, palette, s);
            });
        draw_thumbnail_ring(
            canvas,
            tile,
            radius,
            selected,
            hovered,
            focused,
            palette,
            s,
        );
        self.text.draw_text_centered(
            canvas,
            mode.label(self.strings),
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

    fn draw_mode_picture(
        lake: &IconBitmap,
        canvas: &mut Canvas<'_>,
        mode: GlassMode,
        tile: RectF,
        radius: f32,
        palette: &Palette,
        s: f32,
    ) {
        // A miniature desktop: the wallpaper with a menu bar and a Dock in this glass style.
        canvas.fill_rounded_rect(tile, radius, 0xFF_38464B);
        canvas.blit_bitmap(lake, tile, 1.0);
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
        // Mask last, so the photo, menu bar and Dock all share the thumbnail's corners.
        canvas.round_corners(tile, radius, straight_to_premul(palette.card));
        canvas.stroke_rounded_rect_specular(tile, radius, 0x22_FFFFFF, 0x22_000000);
    }

    fn draw_presets(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View,
        palette: &Palette,
        s: f32,
    ) {
        let pad = 12.0 * s;
        if canvas.is_visible(inflate(layout.preset_track, pad)) {
            let segments: Vec<Segment<'_>> = layout
                .presets
                .iter()
                .filter_map(|&(control, rect)| match control {
                    Control::Preset(preset) => Some(Segment {
                        rect,
                        label: preset.label(self.strings),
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
            if control == Control::Reset && canvas.is_visible(inflate(rect, pad)) {
                let hovered = view.hovered == Some(control);
                let pressed = view.pressed == Some(control) && hovered;
                let focused = view.focused && view.keyboard_focus == Some(control);
                draw_button(
                    canvas,
                    &mut self.text,
                    rect,
                    self.strings.reset,
                    ButtonVariant::Secondary,
                    PushButtonLook {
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

    /// A label and the pop-up button with its choice in one row.
    fn draw_popup_row(
        &mut self,
        canvas: &mut Canvas<'_>,
        row: &PopupRow,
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
        let dimmed = row.dimmed(&view.appearance);
        self.text.draw_text_in_rect(
            canvas,
            row.label,
            RectF::new(
                row.rect.x,
                row.rect.y,
                (row.button.x - row.rect.x - 8.0 * s).max(1.0),
                row.rect.height,
            ),
            FontFace::Regular,
            (13.0 * s).round(),
            with_alpha(palette.primary, if dimmed { 0.45 } else { 1.0 }),
        );
        let button = Some(Control::Popup(row.id));
        let choice = row.chosen_with(&view.appearance, view.general);
        let list = view.list.as_ref().filter(|list| list.id == row.id);
        popup::draw_button(
            canvas,
            &mut self.text,
            row.button,
            choice.map_or("", |index| row.choices[index].1),
            ButtonLook {
                hovered: row.enabled && view.hovered == button,
                open: list.is_some_and(|list| list.is_open()),
                focused: view.focused && view.keyboard_focus == button,
                dimmed,
                covered: list.map_or(0.0, |list| list.shown()),
                dot: None,
            },
            palette,
            s,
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
            (13.0 * s).round(),
            palette.primary,
        );
        self.text.draw_text_right(
            canvas,
            current.label(self.strings),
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

    /// A small capsule with a word after a title, where there is room for it.
    fn draw_badge(
        &mut self,
        canvas: &mut Canvas<'_>,
        word: &str,
        x: f32,
        line: RectF,
        palette: &Palette,
        s: f32,
    ) {
        let size = (9.5 * s).round();
        let width = self.text.measure_width(word, FontFace::Semibold, size) + 12.0 * s;
        if x + width > line.right() {
            return;
        }
        let height = (15.0 * s).round();
        let capsule = RectF::new(
            x.round(),
            (line.center_y() - height * 0.5).round(),
            width.round(),
            height,
        );
        canvas.fill_rounded_rect(capsule, height * 0.5, with_alpha(palette.blue, 0.18));
        self.text
            .draw_text_centered(canvas, word, capsule, FontFace::Semibold, size, palette.blue);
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
        let Some((checked, dimmed)) = row.control.toggle_state_with(&view.appearance, view.general)
        else {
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
        if row.control == Control::ToggleWindowButtons {
            let label_w = self
                .text
                .measure_width(row.label, FontFace::Regular, (13.0 * s).round());
            self.draw_badge(
                canvas,
                super::strings_for(&view.appearance).beta,
                title_rect.x + label_w + 7.0 * s,
                title_rect,
                palette,
                s,
            );
        }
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

    fn draw_action_row(
        &mut self,
        canvas: &mut Canvas<'_>,
        row: &ActionRow,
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
        let buttons_left = row
            .buttons
            .iter()
            .map(|(_, _, r)| r.x)
            .fold(row.rect.right(), f32::min);
        let text_w = (buttons_left - row.rect.x - 12.0 * s).max(1.0);
        let resolved_sub: &str = match row.dynamic_sub {
            Some(DynamicSubtitle::Current) => {
                if view.wallpaper.current_name.is_empty() {
                    self.strings.wallpaper_not_set
                } else {
                    &view.wallpaper.current_name
                }
            }
            Some(DynamicSubtitle::Light) => {
                if view.wallpaper.light_name.is_empty() {
                    self.strings.wallpaper_not_set
                } else {
                    &view.wallpaper.light_name
                }
            }
            Some(DynamicSubtitle::Dark) => {
                if view.wallpaper.dark_name.is_empty() {
                    self.strings.wallpaper_not_set
                } else {
                    &view.wallpaper.dark_name
                }
            }
            None => row.subtitle,
        };
        let title_rect = if resolved_sub.is_empty() {
            RectF::new(row.rect.x, row.rect.y, text_w, row.rect.height)
        } else {
            RectF::new(row.rect.x, row.rect.y + 8.0 * s, text_w, 18.0 * s)
        };
        let sub_rect = RectF::new(row.rect.x, row.rect.y + 27.0 * s, text_w, 16.0 * s);
        self.text.draw_text_in_rect(
            canvas,
            row.label,
            title_rect,
            FontFace::Regular,
            (13.0 * s).round(),
            palette.primary,
        );
        if !resolved_sub.is_empty() {
            self.text.draw_text_in_rect(
                canvas,
                resolved_sub,
                sub_rect,
                FontFace::Regular,
                (11.0 * s).round(),
                with_alpha(palette.secondary, 0.82),
            );
        }
        for &(control, label, rect) in &row.buttons {
            let hovered = view.hovered == Some(control);
            let pressed = view.pressed == Some(control) && hovered;
            let focused = view.focused && view.keyboard_focus == Some(control);
            draw_button(
                canvas,
                &mut self.text,
                rect,
                label,
                ButtonVariant::Secondary,
                PushButtonLook {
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

    /// A label, what is set on the page it opens, and an arrow.
    fn draw_link_row(
        &mut self,
        canvas: &mut Canvas<'_>,
        row: &LinkRow,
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
        let control = Some(Control::Open(row.opens));
        let radius = (8.0 * s).round();
        if view.hovered == control {
            let alpha = if view.pressed == control { 0.10 } else { 0.05 };
            canvas.fill_rounded_rect(row.press, radius, with_alpha(palette.primary, alpha));
        }
        if view.focused && view.keyboard_focus == control {
            canvas.focus_ring(row.press, radius, with_alpha(palette.blue, 0.75), s);
        }
        let shown = if row.dimmed(&view.appearance) { 0.45 } else { 1.0 };
        let size = (13.0 * s).round();
        let value = row.value(&view.appearance, self.strings);
        let value_w = self.text.measure_width(&value, FontFace::Regular, size).ceil();
        let quiet = with_alpha(palette.secondary, 0.82 * shown);
        let arrow_x = row.rect.right() - (4.0 * s).round();
        let value_x = arrow_x - (12.0 * s).round() - value_w;
        let line = |x: f32, width: f32| RectF::new(x, row.rect.y, width.max(1.0), row.rect.height);
        self.text.draw_text_in_rect(
            canvas,
            row.label,
            line(row.rect.x, value_x - row.rect.x - 12.0 * s),
            FontFace::Regular,
            size,
            with_alpha(palette.primary, shown),
        );
        self.text
            .draw_text_in_rect(canvas, &value, line(value_x, value_w + 1.0), FontFace::Regular, size, quiet);
        blit_toolbar_icon(
            canvas,
            &mut self.icons,
            ToolbarIconKind::ChevronRight,
            size as u32,
            arrow_x,
            row.rect.center_y(),
            quiet,
        );
    }

    fn draw_status_row(
        &mut self,
        canvas: &mut Canvas<'_>,
        row: &StatusRow,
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
        let (badge_label, badge_rgb) = if view.general.recovery_ready {
            (self.strings.general_recovery_ready, 0xFF_34C759)
        } else {
            (self.strings.general_recovery_missing, 0xFF_FF9F0A)
        };
        let badge_font = (11.5 * s).round();
        let label_w = self.text.measure_width(badge_label, FontFace::Semibold, badge_font);
        let pill_w = (label_w + 20.0 * s).round();
        let pill_h = (22.0 * s).round();
        let pill = RectF::new(
            row.rect.right() - pill_w,
            (row.rect.center_y() - pill_h * 0.5).round(),
            pill_w,
            pill_h,
        );
        canvas.fill_rounded_rect(pill, pill_h * 0.5, with_alpha(badge_rgb, 0.18));
        self.text.draw_text_centered(
            canvas,
            badge_label,
            pill,
            FontFace::Semibold,
            badge_font,
            badge_rgb,
        );

        let text_w = (pill.x - row.rect.x - 12.0 * s).max(1.0);
        let title_rect = RectF::new(row.rect.x, row.rect.y + 8.0 * s, text_w, 18.0 * s);
        let sub_rect = RectF::new(row.rect.x, row.rect.y + 27.0 * s, text_w, 16.0 * s);
        self.text.draw_text_in_rect(
            canvas,
            row.label,
            title_rect,
            FontFace::Regular,
            (13.0 * s).round(),
            palette.primary,
        );
        if !row.subtitle.is_empty() {
            self.text.draw_text_in_rect(
                canvas,
                row.subtitle,
                sub_rect,
                FontFace::Regular,
                (11.0 * s).round(),
                with_alpha(palette.secondary, 0.82),
            );
        }
    }

    /// Rounded miniature desktop preview showing the live desktop wallpaper (or fallback) under a
    /// miniature translucent Menu Bar and Liquid Glass Dock.
    fn draw_wallpaper_hero(
        &self,
        canvas: &mut Canvas<'_>,
        rect: RectF,
        view: &View,
        palette: &Palette,
        s: f32,
    ) {
        let radius = (12.0 * s).round();
        canvas.fill_rounded_rect(rect, radius, 0xFF_26323B);
        let bmp = view.wallpaper.preview.as_ref().unwrap_or(&self.lake);
        canvas.blit_bitmap(bmp, rect, 1.0);
        canvas.round_corners(rect, radius, straight_to_premul(palette.card));

        let dark = view.appearance.glass_mode(view.os_dark).is_dark();
        let (bar_fill, dock_fill, rim) = if dark {
            (0xA8_181A20, 0xA8_1C1E26, 0x55_FFFFFF)
        } else {
            (0xB8_F4F6FA, 0xB8_FFFFFF, 0xD8_FFFFFF)
        };
        // Miniature Menu Bar strip along top of the preview.
        let bar = RectF::new(rect.x, rect.y, rect.width, (11.0 * s).round());
        {
            let mut top_clip = canvas.with_clip(RenderClip::from_rect_f(bar));
            top_clip.fill_rounded_rect(
                RectF::new(rect.x, rect.y, rect.width, bar.height + radius),
                radius,
                bar_fill,
            );
        }
        // Miniature Liquid Glass Dock centered near bottom of the preview.
        let dock_w = (rect.width * 0.56).round();
        let dock_h = (16.0 * s).round();
        let dock = RectF::new(
            (rect.center_x() - dock_w * 0.5).round(),
            rect.bottom() - dock_h - (8.0 * s).round(),
            dock_w,
            dock_h,
        );
        canvas.draw_rounded_shadow(dock, dock_h * 0.5, 4.0 * s, 1.0 * s, 0x3A_000000);
        canvas.fill_rounded_rect(dock, dock_h * 0.5, dock_fill);
        canvas.stroke_rounded_rect_specular(dock, dock_h * 0.5, rim, with_alpha(rim, 0.35));
        for i in 0..5 {
            let d = (9.0 * s).round();
            let x = dock.x + dock.width * (0.16 + 0.17 * i as f32) - d * 0.5;
            canvas.fill_rounded_rect(
                RectF::new(x.round(), (dock.center_y() - d * 0.5).round(), d, d),
                (2.5 * s).round(),
                [0xFF_0A84FF, 0xFF_34C759, 0xFF_FF9F0A, 0xFF_FF453A, 0xFF_AF52DE][i],
            );
        }
        canvas.stroke_rounded_rect_specular(
            rect,
            radius,
            palette.card_rim,
            palette.card_rim_low,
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
            row.id.label(self.strings),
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
        let (low, high) = row.id.captions(self.strings);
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
        let text = row.id.value_text(&view.appearance, view.os_dark, self.strings);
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

fn blit_circular_avatar(canvas: &mut Canvas<'_>, bmp: &IconBitmap, dst_rect: RectF) {
    let sw = bmp.width as usize;
    let sh = bmp.height as usize;
    if sw == 0 || sh == 0 || dst_rect.width <= 0.0 || dst_rect.height <= 0.0 {
        return;
    }
    let bounds = RenderClip::from_rect_f(RectF::new(
        dst_rect.x - 1.0,
        dst_rect.y - 1.0,
        dst_rect.width + 2.0,
        dst_rect.height + 2.0,
    ))
    .intersect(canvas.clip);
    if bounds.is_empty() {
        return;
    }
    let cx = dst_rect.center_x();
    let cy = dst_rect.center_y();
    let radius = dst_rect.width.min(dst_rect.height) * 0.5;
    let scale_x = sw as f32 / dst_rect.width;
    let scale_y = sh as f32 / dst_rect.height;
    let max_sx = (sw - 1) as f32;
    let max_sy = (sh - 1) as f32;

    for y in bounds.y0..bounds.y1 {
        let fy = y as f32 + 0.5;
        let dy = fy - cy;
        let sy = ((fy - dst_rect.y) * scale_y - 0.5).clamp(0.0, max_sy);
        let iy0 = sy as usize;
        let iy1 = (iy0 + 1).min(sh - 1);
        let ty = sy - iy0 as f32;
        let ity = 1.0 - ty;
        let srow0 = &bmp.bgra_premul[iy0 * sw..(iy0 + 1) * sw];
        let srow1 = &bmp.bgra_premul[iy1 * sw..(iy1 + 1) * sw];

        for x in bounds.x0..bounds.x1 {
            let fx = x as f32 + 0.5;
            let dx = fx - cx;
            let dist = dx.hypot(dy);
            let cov = (radius + 0.5 - dist).clamp(0.0, 1.0);
            if cov <= 1e-3 {
                continue;
            }
            let sx = ((fx - dst_rect.x) * scale_x - 0.5).clamp(0.0, max_sx);
            let ix0 = sx as usize;
            let ix1 = (ix0 + 1).min(sw - 1);
            let tx = sx - ix0 as f32;
            let itx = 1.0 - tx;

            let p00 = srow0[ix0];
            let p10 = srow0[ix1];
            let p01 = srow1[ix0];
            let p11 = srow1[ix1];
            if (p00 | p10 | p01 | p11) == 0 {
                continue;
            }

            let w00 = itx * ity * cov;
            let w10 = tx * ity * cov;
            let w01 = itx * ty * cov;
            let w11 = tx * ty * cov;

            let a = (((p00 >> 24) & 0xFF) as f32 * w00
                + ((p10 >> 24) & 0xFF) as f32 * w10
                + ((p01 >> 24) & 0xFF) as f32 * w01
                + ((p11 >> 24) & 0xFF) as f32 * w11
                + 0.5) as u32;
            if a == 0 {
                continue;
            }
            let a = a.min(255);
            let r = (((p00 >> 16) & 0xFF) as f32 * w00
                + ((p10 >> 16) & 0xFF) as f32 * w10
                + ((p01 >> 16) & 0xFF) as f32 * w01
                + ((p11 >> 16) & 0xFF) as f32 * w11
                + 0.5) as u32;
            let g = (((p00 >> 8) & 0xFF) as f32 * w00
                + ((p10 >> 8) & 0xFF) as f32 * w10
                + ((p01 >> 8) & 0xFF) as f32 * w01
                + ((p11 >> 8) & 0xFF) as f32 * w11
                + 0.5) as u32;
            let b = ((p00 & 0xFF) as f32 * w00
                + (p10 & 0xFF) as f32 * w10
                + (p01 & 0xFF) as f32 * w01
                + (p11 & 0xFF) as f32 * w11
                + 0.5) as u32;

            let premul = (a << 24) | (r.min(a) << 16) | (g.min(a) << 8) | b.min(a);
            canvas.blend_pixel(x, y, premul);
        }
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
    use shell_core::i18n::en_us::SETTINGS;

    const ENGLISH: &SettingsStrings = &SETTINGS;
    use mako_chrome::ChromeAnimSnapshot;
    use mako_ui::color::adaptive_veil;

    #[test]
    fn every_label_fits_in_every_language() {
        use crate::finder_fonts::Win32FontSource;
        use shell_ports::FontSourcePort;

        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        scene.text.watch_cut();
        let mut cut = Vec::new();
        let now = Instant::now();
        // Tall enough for a whole pane at once.
        let (width, height) = (782u32, 1600u32);
        let mut frame = vec![0u32; (width * height) as usize];
        for lang in Language::ALL {
            for page in [
                Page::General,
                Page::Appearance,
                Page::DesktopDock,
                Page::WindowButtons,
                Page::Desktop,
                Page::MenuBar,
                Page::Island,
            ] {
                let mut layout =
                    Layout::new(width, height, 1.0, 0.0, page, settings_strings(lang));
                assert_eq!(layout.max_scroll, 0.0, "all of {page:?} is drawn");
                // Every choice is tried on its button, and every list open.
                for choice in 0..3 {
                    let mut view = View::default();
                    let appearance = &mut view.appearance;
                    for row in &layout.popups {
                        match row.choices[choice.min(row.choices.len() - 1)].0 {
                            Control::Language(v) => appearance.menu_bar.language = v,
                            Control::Desktop(v) => v.activate(&mut appearance.desktop),
                            Control::Island(v) => v.activate(&mut appearance.island),
                            Control::DockHide(v) => appearance.dock.hide_mode = v,
                            Control::DockDisplays(v) => appearance.dock.displays = v,
                            Control::DockApps(v) => appearance.dock.apps_scope = v,
                            Control::MenuBarHide(v) => appearance.menu_bar.set_hide_mode(v),
                            Control::MenuBarDisplays(v) => appearance.menu_bar.multi_monitor = v,
                            Control::MenuBarBattery(v) => appearance.menu_bar.show_battery = v,
                            Control::MenuBarClock(v) => appearance.menu_bar.clock_24h = v,
                            _ => {}
                        }
                    }
                    scene.fit_popups(&mut layout, &view.appearance, view.general);
                    for open in 0..layout.popups.len().max(1) {
                        view.list = layout.popups.get(open).map(|row| {
                            let mut list = scene.open_list(
                                &layout,
                                row,
                                &view.appearance,
                                view.general,
                                now,
                            );
                            list.step(now + std::time::Duration::from_secs(1));
                            list
                        });
                        scene.draw(
                            &mut Canvas::new(&mut frame, width as usize, height as usize),
                            &layout,
                            &view,
                            true,
                            ScreenRect::new(0, 0, width as i32, height as i32),
                        );
                        cut.extend(scene.text.take_cut().into_iter().map(|text| (lang, page, text)));
                    }
                }
            }
        }
        assert!(cut.is_empty(), "too long for their place: {cut:?}");
    }

    /// How long each part of Settings takes to draw, at 100% and 200%, and maximized:
    /// `cargo test --release -p platform-windows settings_draw_cost -- --ignored --nocapture`
    #[test]
    #[ignore = "measures drawing time"]
    fn settings_draw_cost() {
        use crate::finder_fonts::Win32FontSource;
        use shell_ports::FontSourcePort;

        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        for (w, h, scale) in [(782, 720, 1.0f32), (1564, 1440, 2.0), (1920, 1052, 1.0)] {
            let mut frame = vec![0u32; (w * h) as usize];
            for page in [Page::Appearance, Page::DesktopDock, Page::MenuBar] {
                let layout = Layout::new(w, h, scale, 0.0, page, ENGLISH);
                let view = View::default();
                let (pane_x, w, h) = (layout.pane.x as i32, w as i32, h as i32);
                let header = layout.viewport.y as i32;
                let row = layout.sliders.first().map(|row| row.rect);
                let row = row.or(layout.toggles.first().map(|row| row.rect)).unwrap();
                let row = ScreenRect::new(pane_x, row.y as i32, w - pane_x, row.height as i32);
                for (name, rect) in [
                    ("one row", row),
                    ("whole", ScreenRect::new(0, 0, w, h)),
                    ("sidebar", ScreenRect::new(0, 0, pane_x, h)),
                    ("pane", ScreenRect::new(pane_x, 0, w - pane_x, h)),
                    ("header", ScreenRect::new(pane_x, 0, w - pane_x, header)),
                    ("below header", ScreenRect::new(pane_x, header + 8, w - pane_x, h - header - 8)),
                ] {
                    let mut times: Vec<f32> = (0..24)
                        .map(|_| {
                            let start = Instant::now();
                            scene.draw(
                                &mut Canvas::new(&mut frame, w as usize, h as usize),
                                &layout,
                                &view,
                                true,
                                rect,
                            );
                            start.elapsed().as_secs_f32() * 1000.0
                        })
                        .collect();
                    times.sort_by(f32::total_cmp);
                    eprintln!("{w}x{h} at {scale}x {page:?} {name}: {:.2} ms", times[times.len() / 2]);
                }
            }
        }
    }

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
            let layout = Layout::new(width, 720, 1.0, 0.0, Page::Appearance, ENGLISH);
            let search = layout.search;
            for dark in [false, true] {
                let palette = Palette::new(dark);
                for background in [0xFF_000000, 0xFF_FFFFFF] {
                    let mut frame = vec![background; width as usize * 720];
                    scene.draw_search(
                        &mut Canvas::new(&mut frame, width as usize, 720),
                        &layout,
                        &View::default(),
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
                let layout = Layout::new(w, h, dpi, 0.0, Page::Appearance, ENGLISH);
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

    #[test]
    fn sidebar_profile_draws_windows_user_photo_and_fallback_cleanly() {
        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        let photo = IconBitmap::new(32, 32, vec![0xFF_22AA66; 32 * 32]);
        let profiles = [
            UserProfileView::default(),
            UserProfileView {
                name: "Daniel Senzaki".to_string(),
                email: Some("daniel@example.com".to_string()),
                avatar: Some(photo),
            },
        ];

        for dpi in [1.0f32, 2.0] {
            let (w, h) = ((782.0 * dpi) as u32, (720.0 * dpi) as u32);
            let layout = Layout::new(w, h, dpi, 0.0, Page::Appearance, ENGLISH);
            for dark in [false, true] {
                let palette = Palette::new(dark);
                for (idx, profile) in profiles.iter().enumerate() {
                    let view = View {
                        user_profile: profile.clone(),
                        ..View::default()
                    };
                    let mut frame = vec![0xFF_202024; (w * h) as usize];
                    scene.draw_profile(
                        &mut Canvas::new(&mut frame, w as usize, h as usize),
                        &layout,
                        &view,
                        &palette,
                        dpi,
                    );
                    let cx = layout.avatar.center_x() as usize;
                    let cy = layout.avatar.center_y() as usize;
                    let center_px = frame[cy * w as usize + cx];
                    if idx == 1 {
                        // Green account photo rendered at the avatar center.
                        let g = (center_px >> 8) & 0xFF;
                        let r = (center_px >> 16) & 0xFF;
                        assert!(g > r + 40, "expected photo pixels inside circular avatar, got {center_px:#010x}");
                        // Outside the circle corner remains background.
                        let corner = frame[(layout.avatar.y as usize) * w as usize + layout.avatar.x as usize];
                        assert_eq!(corner, 0xFF_202024, "circular mask must leave corners untouched");
                    }
                    assert!(
                        frame
                            .iter()
                            .all(|p| [0, 8, 16].into_iter().all(|i| ((p >> i) & 255) <= p >> 24)),
                        "all pixels must keep valid premultiplied alpha"
                    );
                }
            }
        }
    }
}
