//! CPU `Canvas` renderer for Mako Activity Monitor (Light & Dark, 100%–200% DPI, Liquid Glass).

use std::collections::HashMap;

use mako_chrome::TrafficLightRasterCache;
use mako_ui::canvas::{Canvas, ClipRect as RenderClip};
use mako_ui::color::{blend_straight, straight_to_premul, with_alpha};
use mako_ui::cupertino as cup;
use mako_ui::geom::{RectF, inflate, inset_rect};
use mako_ui::glass_surface::{GlassKeep, glass_rim};
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::{CornerRadius, ThemeTokens as Palette, Typography};
use mako_ui::widgets::chrome::{Lights, draw_traffic_lights};
use mako_ui::widgets::scrollbar::draw_overlay_scrollbar;
use mako_ui::widgets::text_field::{FieldStyle, TextField};
use shell_core::activity::{
    ActivityPreferences, ActivityTab, ColumnId, HistorySample, ProcessEntry, ProcessKey, ProcessKind,
    SortDirection, SystemSummary, TelemetryHistory, format_bytes, format_cell, format_count,
    format_cpu_percent, format_cpu_time, format_duration_hm, format_percent_two, format_rate,
};
use shell_core::i18n::fill;
use shell_core::{ActivityStrings, Appearance, IconBitmap, ScreenRect};
use shell_ports::SystemFonts;

use crate::app_kit::glass_button::{
    ButtonLook, ButtonPhysics, ButtonTone, button_ink, draw_glass_button,
};
use crate::app_kit::glass_segmented::{GlassSegment, PillMotion, draw_glass_segmented};

use super::layout::{ButtonKey, Hit, Layout, MenuRow, PopupMenu};

/// Cached Cupertino alpha masks quantized by `(icon_char, pixel_side)`.
#[derive(Default)]
struct GlyphMaskCache {
    masks: HashMap<(char, u32), Vec<u8>>,
}

impl GlyphMaskCache {
    fn get(&mut self, icon: char, side: u32) -> &[u8] {
        let side = side.clamp(8, 64);
        self.masks
            .entry((icon, side))
            .or_insert_with(|| cup::mask(icon, side))
    }
}

/// Read-only view of `ActivityApp` state passed into [`Scene::render_rect`].
pub(super) struct RenderView<'a> {
    pub appearance: Appearance,
    pub os_dark: bool,
    pub focused: bool,
    pub lights: Lights,
    pub strings: &'a ActivityStrings,
    pub prefs: &'a ActivityPreferences,
    pub processes: &'a [ProcessEntry],
    pub summary: &'a SystemSummary,
    pub history: &'a TelemetryHistory,
    pub icons: &'a HashMap<String, IconBitmap>,
    pub selected_pid: Option<u32>,
    pub hovered: Option<Hit>,
    pub keyboard_focus: Option<Hit>,
    pub search: &'a TextField,
    pub search_focused: bool,
    pub scroll: f32,
    pub scrollbar_alpha: f32,
    pub status_message: Option<&'a str>,
    pub tab_pill: Option<PillMotion>,
    pub buttons: &'a ButtonPhysics<ButtonKey>,
    pub quit_dialog: Option<ProcessKey>,
    pub inspect_pid: Option<u32>,
    pub popup_menu: Option<&'a PopupMenu>,
    pub sampled_once: bool,
}

/// Persistent rendering caches (fonts, traffic light SDFs, Cupertino icon masks, overlay glass).
pub(super) struct Scene {
    pub(super) text: TextEngine,
    lights_cache: TrafficLightRasterCache,
    glyphs: GlyphMaskCache,
    menu_glass: GlassKeep,
    inspect_glass: GlassKeep,
    quit_glass: GlassKeep,
}

impl Scene {
    pub(super) fn new(fonts: &SystemFonts) -> Self {
        Self {
            text: TextEngine::from_system_fonts(fonts),
            lights_cache: TrafficLightRasterCache::default(),
            glyphs: GlyphMaskCache::default(),
            menu_glass: GlassKeep::default(),
            inspect_glass: GlassKeep::default(),
            quit_glass: GlassKeep::default(),
        }
    }

    /// Invalidates cached overlay glass panes when pixels behind them change.
    pub(super) fn forget_overlay_glass(&mut self) {
        self.menu_glass.forget();
        self.inspect_glass.forget();
        self.quit_glass.forget();
    }

    /// Invalidates only the popup menu's cached glass pane.
    pub(super) fn forget_menu_glass(&mut self) {
        self.menu_glass.forget();
    }

    pub(super) fn render_rect(
        &mut self,
        pixels: &mut [u32],
        width: usize,
        height: usize,
        layout: &Layout,
        view: &RenderView<'_>,
        dirty: ScreenRect,
    ) {
        let mut root = Canvas::new(pixels, width, height);
        let clip = RenderClip {
            x0: dirty.x,
            y0: dirty.y,
            x1: dirty.right(),
            y1: dirty.bottom(),
        };
        let mut canvas = root.with_clip(clip);
        if canvas.clip.is_empty() {
            return;
        }

        let dark = view.appearance.interface.dark(view.os_dark);
        let palette = Palette::from_appearance(&view.appearance, view.os_dark);
        let s = layout.scale;

        canvas.fill_rect(RectF::new(0.0, 0.0, layout.width, layout.height), palette.background);

        if canvas.is_visible(inflate(layout.toolbar, 8.0 * s)) {
            self.draw_toolbar(&mut canvas, layout, view, &palette, dark, s);
        }
        if let (Some(rect), Some(msg)) = (layout.status_banner, view.status_message)
            && canvas.is_visible(rect)
        {
            self.draw_status_banner(&mut canvas, rect, msg, &palette, dark, s);
        }
        if canvas.is_visible(layout.table_header) {
            self.draw_table_header(&mut canvas, layout, view, &palette, dark, s);
        }
        if canvas.is_visible(layout.table_viewport) {
            self.draw_table_rows(&mut canvas, layout, view, &palette, dark, s);
        }
        if canvas.is_visible(layout.footer) {
            self.draw_footer(&mut canvas, layout, view, &palette, dark, s);
        }

        if let Some(ins_layout) = &layout.inspect_sheet
            && let Some(pid) = view.inspect_pid
        {
            self.draw_inspect_sheet(&mut canvas, layout, ins_layout, pid, view, &palette, dark, s);
        }
        if let Some(qd_layout) = layout.quit_dialog
            && let Some(ProcessKey { pid, .. }) = view.quit_dialog
        {
            self.draw_quit_dialog(&mut canvas, layout, qd_layout, pid, view, &palette, dark, s);
        }
        if let (Some(ml), Some(pm)) = (&layout.menu, view.popup_menu)
            && canvas.is_visible(inflate(ml.card, 28.0 * s))
        {
            self.draw_popup_menu(&mut canvas, ml, pm, view, &palette, dark, s);
        }
    }

    fn draw_toolbar(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &RenderView<'_>,
        palette: &Palette,
        dark: bool,
        s: f32,
    ) {
        let top_bg = if dark {
            0xFF_262629
        } else {
            0xFF_F5F5F7
        };
        let bot_bg = if dark {
            0xFF_1F1F22
        } else {
            0xFF_ECECEF
        };
        canvas.fill_rounded_gradient(layout.toolbar, 0.0, top_bg, bot_bg);
        canvas.fill_rect(
            RectF::new(0.0, layout.toolbar.bottom() - s.round().max(1.0), layout.width, s.round().max(1.0)),
            palette.separator,
        );

        let lights_rect = RectF::new(
            layout.lights.group_rect.x,
            layout.lights.group_rect.y,
            layout.lights.group_rect.width,
            layout.lights.group_rect.height,
        );
        if canvas.is_visible(inflate(lights_rect, 8.0 * s)) {
            draw_traffic_lights(
                canvas,
                &layout.lights,
                &view.lights,
                palette,
                &mut self.lights_cache,
            );
        }

        // Title + active filter subtitle.
        if canvas.is_visible(layout.title_rect) {
            self.text.draw_text_in_rect(
                canvas,
                view.strings.app_title,
                layout.title_rect,
                FontFace::Semibold,
                (Typography::BODY * s).round(),
                palette.primary,
            );
        }
        if canvas.is_visible(layout.subtitle_rect) {
            self.text.draw_text_in_rect(
                canvas,
                view.prefs.filter.label(view.strings),
                layout.subtitle_rect,
                FontFace::Regular,
                (Typography::FOOTNOTE * s).round(),
                palette.secondary,
            );
        }

        // Left action buttons: Quit (x), Inspect (i), More (... v).
        let has_sel = view.selected_pid.is_some();
        let glass = view.appearance.glass;
        let icon_side = (14.0 * s).round() as u32;
        let btn_pad = 14.0 * s;

        // Quit button
        if canvas.is_visible(inflate(layout.quit_btn, btn_pad)) {
            let quit_drawn = draw_glass_button(
                canvas,
                layout.quit_btn,
                layout.quit_btn.height * 0.5,
                ButtonLook {
                    tone: ButtonTone::Plain,
                    motion: view.buttons.motion(ButtonKey::Quit),
                    dimmed: !has_sel,
                },
                glass,
                palette,
                dark,
                s,
            );
            let quit_ink = button_ink(ButtonTone::Plain, palette, dark, !has_sel);
            let mask = self.glyphs.get(cup::XMARK_OCTAGON, icon_side);
            canvas.blit_centered_mask(mask, quit_drawn.center_x(), quit_drawn.center_y(), quit_ink);
            if view.keyboard_focus == Some(Hit::QuitBtn) {
                canvas.focus_ring(quit_drawn, quit_drawn.height * 0.5, with_alpha(palette.blue, 0.75), s);
            }
        }

        // Inspect button
        if canvas.is_visible(inflate(layout.inspect_btn, btn_pad)) {
            let ins_drawn = draw_glass_button(
                canvas,
                layout.inspect_btn,
                layout.inspect_btn.height * 0.5,
                ButtonLook {
                    tone: ButtonTone::Plain,
                    motion: view.buttons.motion(ButtonKey::Inspect),
                    dimmed: !has_sel,
                },
                glass,
                palette,
                dark,
                s,
            );
            let ins_ink = button_ink(ButtonTone::Plain, palette, dark, !has_sel);
            let mask = self.glyphs.get(cup::INFO_CIRCLE, icon_side);
            canvas.blit_centered_mask(mask, ins_drawn.center_x(), ins_drawn.center_y(), ins_ink);
            if view.keyboard_focus == Some(Hit::InspectBtn) {
                canvas.focus_ring(ins_drawn, ins_drawn.height * 0.5, with_alpha(palette.blue, 0.75), s);
            }
        }

        // More (...) button with tiny downward chevron
        if canvas.is_visible(inflate(layout.more_btn, btn_pad)) {
            let more_drawn = draw_glass_button(
                canvas,
                layout.more_btn,
                layout.more_btn.height * 0.5,
                ButtonLook {
                    tone: ButtonTone::Plain,
                    motion: view.buttons.motion(ButtonKey::More),
                    dimmed: false,
                },
                glass,
                palette,
                dark,
                s,
            );
            let more_ink = button_ink(ButtonTone::Plain, palette, dark, false);
            let dots_mask = self.glyphs.get(cup::ELLIPSIS_CIRCLE, icon_side);
            canvas.blit_centered_mask(
                dots_mask,
                more_drawn.center_x() - 5.0 * s,
                more_drawn.center_y(),
                more_ink,
            );
            let chev_mask = self.glyphs.get(cup::CHEVRON_DOWN, (9.0 * s).round() as u32);
            canvas.blit_centered_mask(
                chev_mask,
                more_drawn.center_x() + 9.0 * s,
                more_drawn.center_y() + 0.5 * s,
                with_alpha(more_ink, 0.78),
            );
            if view.keyboard_focus == Some(Hit::MoreBtn) {
                canvas.focus_ring(more_drawn, more_drawn.height * 0.5, with_alpha(palette.blue, 0.75), s);
            }
        }

        // Centered 5-tab Liquid Glass segmented control.
        if canvas.is_visible(inflate(layout.tabs_track, 16.0 * s)) {
            let mut segments = Vec::with_capacity(5);
            for (tab, rect) in layout.tabs {
                let hovered = view.hovered == Some(Hit::Tab(tab)) && tab.is_ready();
                segments.push(GlassSegment {
                    rect,
                    label: tab.label(view.strings),
                    hover: if hovered { 1.0 } else { 0.0 },
                });
            }
            draw_glass_segmented(
                canvas,
                &mut self.text,
                layout.tabs_track,
                &segments,
                view.tab_pill,
                glass,
                palette,
                dark,
                s,
            );
            for (tab, rect) in layout.tabs {
                if view.keyboard_focus == Some(Hit::Tab(tab)) {
                    canvas.focus_ring(rect, rect.height * 0.5, with_alpha(palette.blue, 0.75), s);
                }
            }
        }

        // Right search pill.
        if canvas.is_visible(inflate(layout.search_pill, 6.0 * s)) {
            let sr = layout.search_pill.height * 0.5;
            canvas.fill_rounded_gradient(layout.search_pill, sr, palette.search_top, palette.search);
            canvas.stroke_rounded_rect_specular(
                layout.search_pill,
                sr,
                palette.search_rim,
                palette.search_rim_low,
            );
            if view.search_focused || view.keyboard_focus == Some(Hit::SearchField) {
                canvas.focus_ring(layout.search_pill, sr, with_alpha(palette.blue, 0.8), s);
            }
            let search_mask = self.glyphs.get(cup::SEARCH, (13.0 * s).round() as u32);
            canvas.blit_centered_mask(
                search_mask,
                layout.search_pill.x + 14.0 * s,
                layout.search_pill.center_y(),
                palette.secondary,
            );
            let style = FieldStyle {
                face: FontFace::Regular,
                size_px: (Typography::CAPTION * s).round(),
                text: palette.primary,
                placeholder: palette.muted,
                selection: with_alpha(palette.blue, 0.35),
                caret: palette.blue,
            };
            view.search.draw(
                &mut self.text,
                canvas,
                layout.search_text,
                &style,
                view.search_focused,
                view.strings.search_placeholder,
            );
            if let Some(clear_rect) = layout.search_clear {
                let clear_ink = if view.hovered == Some(Hit::SearchClear) {
                    palette.primary
                } else {
                    palette.secondary
                };
                let clear_mask = self.glyphs.get(cup::XMARK_CIRCLE, (13.0 * s).round() as u32);
                canvas.blit_centered_mask(clear_mask, clear_rect.center_x(), clear_rect.center_y(), clear_ink);
            }
        }
    }

    fn draw_status_banner(
        &mut self,
        canvas: &mut Canvas<'_>,
        rect: RectF,
        message: &str,
        palette: &Palette,
        dark: bool,
        s: f32,
    ) {
        let bg = if dark {
            with_alpha(palette.blue, 0.16)
        } else {
            with_alpha(palette.blue, 0.10)
        };
        canvas.fill_rect(rect, bg);
        canvas.fill_rect(
            RectF::new(rect.x, rect.bottom() - s.round().max(1.0), rect.width, s.round().max(1.0)),
            palette.separator,
        );
        self.text.draw_text_in_rect(
            canvas,
            message,
            RectF::new(rect.x + 14.0 * s, rect.y, rect.width - 28.0 * s, rect.height),
            FontFace::Regular,
            (Typography::FOOTNOTE * s).round(),
            palette.primary,
        );
    }

    fn draw_table_header(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &RenderView<'_>,
        palette: &Palette,
        dark: bool,
        s: f32,
    ) {
        let header_bg = if dark { 0xFF_222225 } else { 0xFF_FAFAFC };
        canvas.fill_rect(layout.table_header, header_bg);
        canvas.fill_rect(
            RectF::new(
                0.0,
                layout.table_header.bottom() - s.round().max(1.0),
                layout.width,
                s.round().max(1.0),
            ),
            palette.separator,
        );

        let sort = view.prefs.sort_for(view.prefs.tab);
        let font_px = (Typography::FOOTNOTE * s).round();
        let pad = (8.0 * s).round();
        let chev_side = (9.0 * s).round() as u32;

        for (i, col) in layout.columns.iter().enumerate() {
            let is_sorted = sort.column == col.id;
            let is_hovered = view.hovered == Some(Hit::ColumnHeader(col.id))
                || view.hovered == Some(Hit::ColumnResize(col.id));

            if is_sorted {
                let pill = RectF::new(
                    col.rect.x + 2.0 * s,
                    col.rect.y + 2.0 * s,
                    (col.rect.width - 4.0 * s).max(4.0),
                    (col.rect.height - 4.0 * s).max(4.0),
                );
                let fill = if dark {
                    with_alpha(palette.blue, 0.22)
                } else {
                    with_alpha(palette.blue, 0.12)
                };
                canvas.fill_rounded_rect(pill, 5.0 * s, fill);
            } else if is_hovered {
                canvas.fill_rect(col.rect, palette.row_hover);
            }

            // Hairline vertical divider between headers.
            if i > 0 {
                canvas.fill_rect(
                    RectF::new(
                        col.rect.x.round(),
                        col.rect.y + 5.0 * s,
                        s.round().max(1.0),
                        (col.rect.height - 10.0 * s).max(4.0),
                    ),
                    palette.separator,
                );
            }

            let label = col.id.label(view.strings);
            let ink = if is_sorted {
                palette.primary
            } else {
                palette.secondary
            };
            let face = if is_sorted {
                FontFace::Semibold
            } else {
                FontFace::Regular
            };
            let chevron_room = if is_sorted { 14.0 * s } else { 0.0 };
            let text_rect = RectF::new(
                col.rect.x + pad,
                col.rect.y,
                (col.rect.width - pad * 2.0 - chevron_room).max(4.0),
                col.rect.height,
            );
            if col.id.is_numeric() {
                self.text
                    .draw_text_right(canvas, label, text_rect, face, font_px, ink);
            } else {
                self.text
                    .draw_text_in_rect(canvas, label, text_rect, face, font_px, ink);
            }

            if is_sorted {
                let icon = match sort.direction {
                    SortDirection::Descending => cup::CHEVRON_DOWN,
                    SortDirection::Ascending => cup::CHEVRON_UP,
                };
                let mask = self.glyphs.get(icon, chev_side);
                canvas.blit_centered_mask(
                    mask,
                    col.rect.right() - 10.0 * s,
                    col.rect.center_y(),
                    palette.blue,
                );
            }
        }
    }

    fn draw_table_rows(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &RenderView<'_>,
        palette: &Palette,
        dark: bool,
        s: f32,
    ) {
        let mut sub = canvas.with_clip(RenderClip::from_rect_f(layout.table_viewport));

        if layout.visible_rows.is_empty() {
            let msg = if view.sampled_once {
                view.strings.no_matching_processes
            } else {
                view.strings.loading_processes
            };
            self.text.draw_text_centered(
                &mut sub,
                msg,
                layout.table_viewport,
                FontFace::Regular,
                (Typography::BODY * s).round(),
                palette.secondary,
            );
            return;
        }

        let font_px = (Typography::CAPTION * s).round();
        let pad = (8.0 * s).round();
        let icon_sz = (15.0 * s).round();
        let icon_side = icon_sz as u32;
        let chev_side = (10.0 * s).round() as u32;
        let hierarchical = view.prefs.filter == shell_core::activity::ProcessFilter::Hierarchical;

        for row in &layout.visible_rows {
            if !sub.is_visible(row.rect) {
                continue;
            }
            let Some(proc) = view.processes.get(row.process_idx) else {
                continue;
            };
            let selected = view.selected_pid == Some(proc.pid);
            let hovered = view.hovered == Some(Hit::Row(row.visible_idx))
                || view.hovered == Some(Hit::Disclosure(row.visible_idx));

            let row_pill = RectF::new(
                row.rect.x + 6.0 * s,
                row.rect.y + 1.0 * s,
                (row.rect.width - 12.0 * s).max(10.0),
                (row.rect.height - 2.0 * s).max(6.0),
            );
            if selected {
                let bg = if view.focused {
                    palette.blue
                } else {
                    palette.row_selected_unfocused
                };
                sub.fill_rounded_rect(row_pill, CornerRadius::ROW_PILL * s, bg);
            } else {
                if row.visible_idx % 2 == 1 {
                    sub.fill_rect(row.rect, palette.row_alt);
                }
                if hovered {
                    sub.fill_rounded_rect(row_pill, CornerRadius::ROW_PILL * s, palette.row_hover);
                }
            }

            let fg_primary = if selected && view.focused {
                0xFF_FFFFFF
            } else {
                palette.primary
            };
            let fg_secondary = if selected && view.focused {
                with_alpha(0xFF_FFFFFF, 0.85)
            } else {
                palette.secondary
            };

            for col in &layout.columns {
                if !sub.is_visible(RectF::new(col.rect.x, row.rect.y, col.rect.width, row.rect.height)) {
                    continue;
                }
                if col.id == ColumnId::ProcessName {
                    let base_indent = if hierarchical {
                        (10.0 + f32::from(row.depth.min(8)) * 14.0) * s
                    } else {
                        12.0 * s
                    };
                    let mut x = col.rect.x + base_indent;
                    if hierarchical {
                        if let Some(drect) = row.disclosure_rect {
                            let icon = if row.expanded {
                                cup::CHEVRON_DOWN
                            } else {
                                cup::CHEVRON_RIGHT
                            };
                            let mask = self.glyphs.get(icon, chev_side);
                            sub.blit_centered_mask(mask, drect.center_x(), drect.center_y(), fg_secondary);
                        }
                        x += 18.0 * s;
                    }

                    // Process icon (real extracted `.exe` bitmap or clean Cupertino fallback).
                    let icon_rect = RectF::new(
                        x,
                        (row.rect.center_y() - icon_sz * 0.5).round(),
                        icon_sz,
                        icon_sz,
                    );
                    let icon_bmp = proc
                        .exe_path
                        .as_deref()
                        .and_then(|p| view.icons.get(&p.to_ascii_lowercase()));
                    if let Some(bmp) = icon_bmp {
                        sub.blit_bitmap(bmp, icon_rect, 1.0);
                    } else {
                        let fallback_char = if proc.kind == ProcessKind::System || proc.is_kernel_pseudo() {
                            cup::GEAR_ALT
                        } else if proc.has_window {
                            cup::MACWINDOW
                        } else {
                            cup::DOC
                        };
                        let mask = self.glyphs.get(fallback_char, icon_side);
                        let tint = if selected && view.focused {
                            with_alpha(0xFF_FFFFFF, 0.85)
                        } else if dark {
                            with_alpha(0xFF_FFFFFF, 0.45)
                        } else {
                            with_alpha(0xFF_000000, 0.38)
                        };
                        sub.blit_centered_mask(mask, icon_rect.center_x(), icon_rect.center_y(), tint);
                    }

                    let name_x = icon_rect.right() + 7.0 * s;
                    let name_rect = RectF::new(
                        name_x,
                        row.rect.y,
                        (col.rect.right() - pad - name_x).max(4.0),
                        row.rect.height,
                    );
                    self.text.draw_text_in_rect(
                        &mut sub,
                        &proc.name,
                        name_rect,
                        FontFace::Regular,
                        font_px,
                        fg_primary,
                    );
                } else {
                    let cell_text = format_cell(proc, col.id, view.strings);
                    let cell_rect = RectF::new(
                        col.rect.x + pad,
                        row.rect.y,
                        (col.rect.width - pad * 2.0).max(4.0),
                        row.rect.height,
                    );
                    let ink = if matches!(col.id, ColumnId::Kind | ColumnId::User) {
                        fg_secondary
                    } else {
                        fg_primary
                    };
                    if col.id.is_numeric() {
                        self.text.draw_text_right(
                            &mut sub,
                            &cell_text,
                            cell_rect,
                            FontFace::Regular,
                            font_px,
                            ink,
                        );
                    } else {
                        self.text.draw_text_in_rect(
                            &mut sub,
                            &cell_text,
                            cell_rect,
                            FontFace::Regular,
                            font_px,
                            ink,
                        );
                    }
                }
            }
        }

        draw_overlay_scrollbar(
            &mut sub,
            layout.table_viewport,
            view.scroll,
            layout.max_scroll,
            view.scrollbar_alpha,
            false,
            palette,
            s,
        );
    }

    fn draw_footer(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &RenderView<'_>,
        palette: &Palette,
        dark: bool,
        s: f32,
    ) {
        let footer_bg = if dark { 0xFF_232326 } else { 0xFF_F4F4F6 };
        canvas.fill_rect(layout.footer, footer_bg);
        canvas.fill_rect(
            RectF::new(0.0, layout.footer.y, layout.width, s.round().max(1.0)),
            palette.separator,
        );

        // Subtle vertical column dividers.
        let div_h = (layout.footer.height - 20.0 * s).max(10.0);
        let div_y = layout.footer.y + 10.0 * s;
        canvas.fill_rect(
            RectF::new(layout.footer_graph_area.x.round(), div_y, s.round().max(1.0), div_h),
            palette.separator,
        );
        canvas.fill_rect(
            RectF::new(layout.footer_graph_area.right().round(), div_y, s.round().max(1.0), div_h),
            palette.separator,
        );

        let sum = view.summary;
        let red = if dark { 0xFF_FF453A } else { 0xFF_E53935 };
        let blue = if dark { 0xFF_30A5FF } else { 0xFF_007AFF };
        let green = if dark { 0xFF_30D158 } else { 0xFF_34C759 };
        let amber = if dark { 0xFF_FF9F0A } else { 0xFF_FF9500 };
        let label_px = (Typography::FOOTNOTE * s).round();
        let title_rect = RectF::new(
            layout.footer_graph_area.x,
            layout.footer.y + 6.0 * s,
            layout.footer_graph_area.width,
            14.0 * s,
        );

        match view.prefs.tab {
            ActivityTab::Cpu => {
                let left_rows = [
                    (view.strings.footer_system, format_percent_two(sum.cpu_system_pct), red),
                    (view.strings.footer_user, format_percent_two(sum.cpu_user_pct), blue),
                    (view.strings.footer_idle, format_percent_two(sum.cpu_idle_pct), palette.primary),
                ];
                self.draw_stat_column(canvas, layout.footer_left, &left_rows, label_px, palette, s);

                let right_rows = [
                    (view.strings.footer_threads, format_count(u64::from(sum.total_threads)), palette.primary),
                    (view.strings.footer_processes, format_count(u64::from(sum.total_processes)), palette.primary),
                ];
                self.draw_stat_column(canvas, layout.footer_right, &right_rows, label_px, palette, s);

                self.text.draw_text_centered(
                    canvas,
                    view.strings.footer_cpu_load,
                    title_rect,
                    FontFace::Semibold,
                    (Typography::MICRO * s).round(),
                    palette.secondary,
                );
                draw_cpu_load_graph(
                    canvas,
                    layout.footer_graph_box,
                    view.history.samples(),
                    view.history.capacity(),
                    red,
                    blue,
                    palette,
                    dark,
                    s,
                );
            }
            ActivityTab::Memory => {
                let left_rows = [
                    (view.strings.footer_physical_memory, format_bytes(sum.physical_memory_bytes), palette.primary),
                    (view.strings.footer_memory_used, format_bytes(sum.memory_used_bytes), palette.primary),
                    (view.strings.footer_cached_files, format_bytes(sum.memory_cached_bytes), palette.secondary),
                    (view.strings.footer_swap_used, format_bytes(sum.swap_used_bytes), palette.secondary),
                ];
                self.draw_stat_column(canvas, layout.footer_left, &left_rows, label_px, palette, s);

                let right_rows = [
                    (view.strings.footer_app_memory, format_bytes(sum.app_memory_bytes), palette.primary),
                    (view.strings.footer_wired_memory, format_bytes(sum.wired_memory_bytes), palette.primary),
                    (view.strings.footer_commit, format_bytes(sum.commit_total_bytes), palette.secondary),
                ];
                self.draw_stat_column(canvas, layout.footer_right, &right_rows, label_px, palette, s);

                self.text.draw_text_centered(
                    canvas,
                    view.strings.footer_memory_pressure,
                    title_rect,
                    FontFace::Semibold,
                    (Typography::MICRO * s).round(),
                    palette.secondary,
                );
                draw_memory_pressure_graph(
                    canvas,
                    layout.footer_graph_box,
                    view.history.samples(),
                    view.history.capacity(),
                    sum.memory_pressure_pct,
                    palette,
                    dark,
                    s,
                );
            }
            ActivityTab::Energy => {
                let charge_str = sum
                    .battery_percent
                    .map(|p| format!("{p}%"))
                    .unwrap_or_else(|| view.strings.power_desktop.to_string());
                let source_str = if !sum.battery_present {
                    view.strings.power_desktop
                } else if sum.battery_charging {
                    view.strings.power_charging
                } else if sum.battery_plugged_in {
                    view.strings.power_ac
                } else {
                    view.strings.power_battery
                };
                let left_rows = [
                    (
                        view.strings.footer_energy_impact,
                        format_cpu_percent(sum.energy_impact_total),
                        amber,
                    ),
                    (view.strings.footer_battery, charge_str, green),
                    (view.strings.footer_power_source, source_str.to_string(), palette.primary),
                ];
                self.draw_stat_column(canvas, layout.footer_left, &left_rows, label_px, palette, s);

                let rem_str = sum
                    .battery_remaining_secs
                    .map(format_duration_hm)
                    .unwrap_or_else(|| view.strings.kind_unknown.to_string());
                let right_rows = [
                    (view.strings.footer_time_remaining, rem_str, palette.primary),
                    (
                        view.strings.footer_processes,
                        format_count(u64::from(sum.total_processes)),
                        palette.primary,
                    ),
                ];
                self.draw_stat_column(canvas, layout.footer_right, &right_rows, label_px, palette, s);

                self.text.draw_text_centered(
                    canvas,
                    view.strings.footer_energy_graph,
                    title_rect,
                    FontFace::Semibold,
                    (Typography::MICRO * s).round(),
                    palette.secondary,
                );
                draw_energy_impact_graph(
                    canvas,
                    layout.footer_graph_box,
                    view.history.samples(),
                    view.history.capacity(),
                    amber,
                    palette,
                    dark,
                    s,
                );
            }
            ActivityTab::Disk => {
                let left_rows = [
                    (view.strings.footer_reads_in, format_count(sum.disk_reads_in), blue),
                    (view.strings.footer_writes_out, format_count(sum.disk_writes_out), red),
                    (view.strings.footer_data_read, format_bytes(sum.disk_data_read), palette.primary),
                    (view.strings.footer_data_written, format_bytes(sum.disk_data_written), palette.primary),
                ];
                self.draw_stat_column(canvas, layout.footer_left, &left_rows, label_px, palette, s);

                let right_rows = [
                    (view.strings.footer_reads_per_sec, format_count(sum.disk_reads_ops_per_sec), blue),
                    (view.strings.footer_writes_per_sec, format_count(sum.disk_writes_ops_per_sec), red),
                    (view.strings.footer_read_rate, format_rate(sum.disk_read_per_sec), palette.primary),
                    (view.strings.footer_write_rate, format_rate(sum.disk_write_per_sec), palette.primary),
                ];
                self.draw_stat_column(canvas, layout.footer_right, &right_rows, label_px, palette, s);

                self.text.draw_text_centered(
                    canvas,
                    view.strings.footer_disk_activity,
                    title_rect,
                    FontFace::Semibold,
                    (Typography::MICRO * s).round(),
                    palette.secondary,
                );
                draw_dual_rate_graph(
                    canvas,
                    layout.footer_graph_box,
                    view.history.samples(),
                    view.history.capacity(),
                    |sample| (sample.disk_read_per_sec, sample.disk_write_per_sec),
                    blue,
                    red,
                    palette,
                    dark,
                    s,
                );
            }
            ActivityTab::Network => {
                let left_rows = [
                    (view.strings.footer_packets_in, format_count(sum.net_packets_in), green),
                    (view.strings.footer_packets_out, format_count(sum.net_packets_out), red),
                    (view.strings.footer_data_received, format_bytes(sum.net_data_rcvd), palette.primary),
                    (view.strings.footer_data_sent, format_bytes(sum.net_data_sent), palette.primary),
                ];
                self.draw_stat_column(canvas, layout.footer_left, &left_rows, label_px, palette, s);

                let right_rows = [
                    (view.strings.footer_packets_in_sec, format_count(sum.net_packets_in_per_sec), green),
                    (view.strings.footer_packets_out_sec, format_count(sum.net_packets_out_per_sec), red),
                    (view.strings.footer_recv_rate, format_rate(sum.net_rcvd_per_sec), palette.primary),
                    (view.strings.footer_sent_rate, format_rate(sum.net_sent_per_sec), palette.primary),
                ];
                self.draw_stat_column(canvas, layout.footer_right, &right_rows, label_px, palette, s);

                self.text.draw_text_centered(
                    canvas,
                    view.strings.footer_network_graph,
                    title_rect,
                    FontFace::Semibold,
                    (Typography::MICRO * s).round(),
                    palette.secondary,
                );
                let graph_box = if sum.net_etw_active {
                    layout.footer_graph_box
                } else {
                    RectF::new(
                        layout.footer_graph_box.x,
                        layout.footer_graph_box.y,
                        layout.footer_graph_box.width,
                        (layout.footer_graph_box.height - 13.0 * s).max(20.0),
                    )
                };
                draw_dual_rate_graph(
                    canvas,
                    graph_box,
                    view.history.samples(),
                    view.history.capacity(),
                    |sample| (sample.net_rcvd_per_sec, sample.net_sent_per_sec),
                    green,
                    red,
                    palette,
                    dark,
                    s,
                );
                if !sum.net_etw_active {
                    self.text.draw_text_centered(
                        canvas,
                        view.strings.footer_etw_hint,
                        RectF::new(
                            layout.footer_graph_area.x + 8.0 * s,
                            graph_box.bottom() + 2.0 * s,
                            layout.footer_graph_area.width - 16.0 * s,
                            13.0 * s,
                        ),
                        FontFace::Regular,
                        (9.5 * s).round(),
                        palette.muted,
                    );
                }
            }
        }
    }

    fn draw_stat_column(
        &mut self,
        canvas: &mut Canvas<'_>,
        rect: RectF,
        rows: &[(&str, String, u32)],
        font_px: f32,
        palette: &Palette,
        s: f32,
    ) {
        let row_h = (19.0 * s).round();
        for (i, (label, value, val_color)) in rows.iter().enumerate() {
            let y = rect.y + i as f32 * row_h;
            if y + row_h > rect.bottom() + 4.0 * s {
                break;
            }
            let r = RectF::new(rect.x, y, rect.width, row_h);
            self.text.draw_text_in_rect(
                canvas,
                label,
                RectF::new(r.x, r.y, r.width * 0.58, r.height),
                FontFace::Regular,
                font_px,
                palette.secondary,
            );
            self.text.draw_text_right(
                canvas,
                value,
                RectF::new(r.x + r.width * 0.45, r.y, r.width * 0.55, r.height),
                FontFace::Semibold,
                font_px,
                *val_color,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_quit_dialog(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        qd: super::layout::QuitDialogLayout,
        pid: u32,
        view: &RenderView<'_>,
        palette: &Palette,
        dark: bool,
        s: f32,
    ) {
        canvas.fill_rect(RectF::new(0.0, 0.0, layout.width, layout.height), palette.scrim);

        let radius = CornerRadius::SHEET * s;
        if !canvas.is_visible(inflate(qd.card, 28.0 * s)) {
            return;
        }
        if !clip_inside_rect(canvas.clip, qd.card) {
            canvas.draw_rounded_shadow(qd.card, radius, 22.0 * s, 8.0 * s, palette.panel_shadow);
        }
        let sheet_tint = if dark { 0xE8_26262A } else { 0xEE_FFFFFF };
        self.quit_glass
            .panel(canvas, qd.card, radius, s, view.appearance.glass, sheet_tint);
        if !clip_inside_rect(canvas.clip, inset_rect(qd.card, 3.0 * s)) {
            glass_rim(canvas, qd.card, radius, palette.panel_rim, palette.panel_rim_low);
        }

        let proc = view.processes.iter().find(|p| p.pid == pid);
        let name = proc.map_or("—", |p| p.name.as_str());
        let protected = proc.is_some_and(ProcessEntry::is_kernel_pseudo);

        let title = if protected {
            fill(view.strings.quit_dialog_protected, &[&name])
        } else {
            fill(view.strings.quit_dialog_title, &[&name])
        };
        let body = if protected {
            String::new()
        } else {
            fill(view.strings.quit_dialog_body, &[&pid])
        };

        let pad = (18.0 * s).round();
        self.text.draw_text_in_rect(
            canvas,
            &title,
            RectF::new(qd.card.x + pad, qd.card.y + 18.0 * s, qd.card.width - pad * 2.0, 22.0 * s),
            FontFace::Semibold,
            (Typography::CARD_TITLE * s).round(),
            palette.primary,
        );
        if !body.is_empty() {
            self.text.draw_text_two_lines_centered(
                canvas,
                &body,
                RectF::new(qd.card.x + pad, qd.card.y + 48.0 * s, qd.card.width - pad * 2.0, 42.0 * s),
                FontFace::Regular,
                (Typography::CAPTION * s).round(),
                palette.secondary,
                None,
            );
        }

        let btn_font = (Typography::CAPTION * s).round();
        let cancel_label = if protected {
            view.strings.btn_close
        } else {
            view.strings.btn_cancel
        };
        let drawn = draw_glass_button(
            canvas,
            qd.cancel_btn,
            qd.cancel_btn.height * 0.5,
            ButtonLook {
                tone: ButtonTone::Plain,
                motion: view.buttons.motion(ButtonKey::QuitDialogCancel),
                dimmed: false,
            },
            view.appearance.glass,
            palette,
            dark,
            s,
        );
        self.text.draw_text_centered(
            canvas,
            cancel_label,
            drawn,
            FontFace::Regular,
            btn_font,
            button_ink(ButtonTone::Plain, palette, dark, false),
        );

        if let Some(quit_rect) = qd.quit_btn {
            let drawn = draw_glass_button(
                canvas,
                quit_rect,
                quit_rect.height * 0.5,
                ButtonLook {
                    tone: ButtonTone::Plain,
                    motion: view.buttons.motion(ButtonKey::QuitDialogQuit),
                    dimmed: false,
                },
                view.appearance.glass,
                palette,
                dark,
                s,
            );
            self.text.draw_text_centered(
                canvas,
                view.strings.btn_quit,
                drawn,
                FontFace::Semibold,
                btn_font,
                button_ink(ButtonTone::Plain, palette, dark, false),
            );
        }
        if let Some(force_rect) = qd.force_btn {
            let drawn = draw_glass_button(
                canvas,
                force_rect,
                force_rect.height * 0.5,
                ButtonLook {
                    tone: ButtonTone::Destructive,
                    motion: view.buttons.motion(ButtonKey::QuitDialogForce),
                    dimmed: false,
                },
                view.appearance.glass,
                palette,
                dark,
                s,
            );
            self.text.draw_text_centered(
                canvas,
                view.strings.btn_force_quit,
                drawn,
                FontFace::Semibold,
                btn_font,
                button_ink(ButtonTone::Destructive, palette, dark, false),
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_inspect_sheet(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        ins: &super::layout::InspectLayout,
        pid: u32,
        view: &RenderView<'_>,
        palette: &Palette,
        dark: bool,
        s: f32,
    ) {
        canvas.fill_rect(RectF::new(0.0, 0.0, layout.width, layout.height), palette.scrim);

        let radius = CornerRadius::SHEET * s;
        if !canvas.is_visible(inflate(ins.card, 30.0 * s)) {
            return;
        }
        if !clip_inside_rect(canvas.clip, ins.card) {
            canvas.draw_rounded_shadow(ins.card, radius, 24.0 * s, 10.0 * s, palette.panel_shadow);
        }
        let sheet_tint = if dark { 0xEC_242428 } else { 0xF2_FFFFFF };
        self.inspect_glass
            .panel(canvas, ins.card, radius, s, view.appearance.glass, sheet_tint);
        if !clip_inside_rect(canvas.clip, inset_rect(ins.card, 3.0 * s)) {
            glass_rim(canvas, ins.card, radius, palette.panel_rim, palette.panel_rim_low);
        }

        let pad = (18.0 * s).round();
        let proc = view.processes.iter().find(|p| p.pid == pid);
        let Some(proc) = proc else {
            self.text.draw_text_centered(
                canvas,
                view.strings.inspect_exited,
                ins.card,
                FontFace::Regular,
                (Typography::BODY * s).round(),
                palette.secondary,
            );
            let close_drawn = draw_glass_button(
                canvas,
                ins.close_btn,
                ins.close_btn.height * 0.5,
                ButtonLook {
                    tone: ButtonTone::Prominent,
                    motion: view.buttons.motion(ButtonKey::InspectClose),
                    dimmed: false,
                },
                view.appearance.glass,
                palette,
                dark,
                s,
            );
            self.text.draw_text_centered(
                canvas,
                view.strings.btn_close,
                close_drawn,
                FontFace::Semibold,
                (Typography::CAPTION * s).round(),
                button_ink(ButtonTone::Prominent, palette, dark, false),
            );
            return;
        };

        // Header: icon + name + subtitle
        let icon_sz = (28.0 * s).round();
        let icon_rect = RectF::new(ins.card.x + pad, ins.card.y + 16.0 * s, icon_sz, icon_sz);
        if let Some(bmp) = proc
            .exe_path
            .as_deref()
            .and_then(|p| view.icons.get(&p.to_ascii_lowercase()))
        {
            sub_blit(canvas, bmp, icon_rect);
        } else {
            let mask = self.glyphs.get(cup::GEAR_ALT, icon_sz as u32);
            canvas.blit_centered_mask(mask, icon_rect.center_x(), icon_rect.center_y(), palette.secondary);
        }
        self.text.draw_text_in_rect(
            canvas,
            &proc.name,
            RectF::new(
                icon_rect.right() + 10.0 * s,
                ins.card.y + 14.0 * s,
                ins.card.width - pad * 2.0 - icon_sz - 12.0 * s,
                20.0 * s,
            ),
            FontFace::Semibold,
            (Typography::CARD_TITLE * s).round(),
            palette.primary,
        );
        let sub_text = format!("{} · PID {}", view.strings.inspect_title, proc.pid);
        self.text.draw_text_in_rect(
            canvas,
            &sub_text,
            RectF::new(
                icon_rect.right() + 10.0 * s,
                ins.card.y + 33.0 * s,
                ins.card.width - pad * 2.0 - icon_sz - 12.0 * s,
                16.0 * s,
            ),
            FontFace::Regular,
            (Typography::FOOTNOTE * s).round(),
            palette.secondary,
        );
        canvas.fill_rect(
            RectF::new(ins.card.x + pad, ins.card.y + 56.0 * s, ins.card.width - pad * 2.0, s.round().max(1.0)),
            palette.separator,
        );

        // Metadata grid (2 columns).
        let parent_str = view
            .processes
            .iter()
            .find(|p| p.pid == proc.parent_pid)
            .map(|p| format!("{} ({})", p.name, p.pid))
            .unwrap_or_else(|| format!("PID {}", proc.parent_pid));

        let fn_px = (Typography::FOOTNOTE * s).round();
        let col_w = (ins.card.width - pad * 2.0 - 16.0 * s) * 0.5;
        let left_meta = [
            (view.strings.inspect_pid, proc.pid.to_string()),
            (view.strings.inspect_user, proc.user.clone()),
            (view.strings.inspect_kind, proc.kind.label(view.strings).to_string()),
        ];
        let right_meta = [
            (view.strings.inspect_parent, parent_str),
            (view.strings.inspect_priority, proc.base_priority.to_string()),
            (view.strings.inspect_session, proc.session_id.to_string()),
        ];
        self.draw_kv_rows(
            canvas,
            RectF::new(ins.card.x + pad, ins.card.y + 66.0 * s, col_w, 66.0 * s),
            &left_meta,
            fn_px,
            palette,
            s,
        );
        self.draw_kv_rows(
            canvas,
            RectF::new(ins.card.x + pad + col_w + 16.0 * s, ins.card.y + 66.0 * s, col_w, 66.0 * s),
            &right_meta,
            fn_px,
            palette,
            s,
        );

        // Executable path + Copy / Reveal buttons.
        let path_str = proc
            .exe_path
            .as_deref()
            .unwrap_or(view.strings.inspect_path_unavailable);
        self.text.draw_text_in_rect(
            canvas,
            view.strings.inspect_path,
            RectF::new(ins.card.x + pad, ins.card.y + 132.0 * s, 120.0 * s, 16.0 * s),
            FontFace::Semibold,
            fn_px,
            palette.secondary,
        );
        self.text.draw_text_in_rect(
            canvas,
            path_str,
            RectF::new(ins.card.x + pad, ins.card.y + 147.0 * s, ins.card.width - pad * 2.0, 16.0 * s),
            FontFace::Regular,
            fn_px,
            palette.primary,
        );

        let has_path = proc.exe_path.is_some();
        let copy_drawn = draw_glass_button(
            canvas,
            ins.copy_path_btn,
            ins.copy_path_btn.height * 0.5,
            ButtonLook {
                tone: ButtonTone::Plain,
                motion: view.buttons.motion(ButtonKey::InspectCopyPath),
                dimmed: !has_path,
            },
            view.appearance.glass,
            palette,
            dark,
            s,
        );
        self.text.draw_text_centered(
            canvas,
            view.strings.menu_copy_path,
            copy_drawn,
            FontFace::Regular,
            (Typography::MICRO * s).round(),
            button_ink(ButtonTone::Plain, palette, dark, !has_path),
        );
        let rev_drawn = draw_glass_button(
            canvas,
            ins.reveal_btn,
            ins.reveal_btn.height * 0.5,
            ButtonLook {
                tone: ButtonTone::Plain,
                motion: view.buttons.motion(ButtonKey::InspectReveal),
                dimmed: !has_path,
            },
            view.appearance.glass,
            palette,
            dark,
            s,
        );
        self.text.draw_text_centered(
            canvas,
            view.strings.menu_open_location,
            rev_drawn,
            FontFace::Regular,
            (Typography::MICRO * s).round(),
            button_ink(ButtonTone::Plain, palette, dark, !has_path),
        );

        // Two metric cards side by side: CPU & Threads | Memory & I/O.
        let cards_y = ins.card.y + 196.0 * s;
        let cards_h = 118.0 * s;
        let card_bg = if dark { 0x20_FFFFFF } else { 0x0C_000000 };
        let left_card = RectF::new(ins.card.x + pad, cards_y, col_w, cards_h);
        let right_card = RectF::new(ins.card.x + pad + col_w + 16.0 * s, cards_y, col_w, cards_h);
        canvas.fill_rounded_rect(left_card, 8.0 * s, card_bg);
        canvas.fill_rounded_rect(right_card, 8.0 * s, card_bg);

        self.text.draw_text_in_rect(
            canvas,
            view.strings.inspect_cpu_section,
            RectF::new(left_card.x + 10.0 * s, left_card.y + 6.0 * s, left_card.width - 20.0 * s, 16.0 * s),
            FontFace::Semibold,
            fn_px,
            palette.primary,
        );
        let cpu_rows = [
            (view.strings.col_cpu_percent, format!("{}%", format_cpu_percent(proc.cpu_percent))),
            (view.strings.col_gpu_percent, format!("{}%", format_cpu_percent(proc.gpu_percent))),
            (view.strings.col_cpu_time, format_cpu_time(proc.cpu_time_secs)),
            (view.strings.col_energy_impact, format_cpu_percent(proc.energy_impact)),
            (view.strings.col_threads, format!("{} · {} {}", format_count(u64::from(proc.threads)), format_count(u64::from(proc.handles)), view.strings.col_handles)),
        ];
        self.draw_kv_rows(
            canvas,
            RectF::new(left_card.x + 10.0 * s, left_card.y + 24.0 * s, left_card.width - 20.0 * s, cards_h - 28.0 * s),
            &cpu_rows,
            (Typography::MICRO * s).round(),
            palette,
            s,
        );

        self.text.draw_text_in_rect(
            canvas,
            view.strings.inspect_memory_section,
            RectF::new(right_card.x + 10.0 * s, right_card.y + 6.0 * s, right_card.width - 20.0 * s, 16.0 * s),
            FontFace::Semibold,
            fn_px,
            palette.primary,
        );
        let mem_rows = [
            (view.strings.inspect_private_mem, format_bytes(proc.memory_private_bytes)),
            (view.strings.inspect_peak_mem, format_bytes(proc.memory_peak_bytes)),
            (view.strings.inspect_disk_read, format_bytes(proc.read_bytes)),
            (view.strings.inspect_disk_written, format_bytes(proc.write_bytes)),
            (view.strings.col_connections, format_count(u64::from(proc.net_connections))),
        ];
        self.draw_kv_rows(
            canvas,
            RectF::new(right_card.x + 10.0 * s, right_card.y + 24.0 * s, right_card.width - 20.0 * s, cards_h - 28.0 * s),
            &mem_rows,
            (Typography::MICRO * s).round(),
            palette,
            s,
        );

        // Child processes list.
        self.text.draw_text_in_rect(
            canvas,
            view.strings.inspect_children,
            RectF::new(ins.card.x + pad, ins.card.y + 322.0 * s, ins.card.width - pad * 2.0, 16.0 * s),
            FontFace::Semibold,
            fn_px,
            palette.secondary,
        );
        if ins.child_rows.is_empty() {
            self.text.draw_text_in_rect(
                canvas,
                view.strings.inspect_no_children,
                RectF::new(ins.card.x + pad, ins.card.y + 342.0 * s, ins.card.width - pad * 2.0, 18.0 * s),
                FontFace::Regular,
                fn_px,
                palette.muted,
            );
        } else {
            for &(cpid, crect) in &ins.child_rows {
                let hovered = view.hovered == Some(Hit::InspectChild(cpid));
                if hovered {
                    canvas.fill_rounded_rect(crect, 5.0 * s, palette.row_hover);
                }
                if let Some(child) = view.processes.iter().find(|p| p.pid == cpid) {
                    let label = format!("{} (PID {})", child.name, child.pid);
                    self.text.draw_text_in_rect(
                        canvas,
                        &label,
                        RectF::new(crect.x + 6.0 * s, crect.y, crect.width - 80.0 * s, crect.height),
                        FontFace::Regular,
                        fn_px,
                        palette.blue,
                    );
                    self.text.draw_text_right(
                        canvas,
                        &format_bytes(child.memory_private_bytes),
                        RectF::new(crect.right() - 74.0 * s, crect.y, 68.0 * s, crect.height),
                        FontFace::Regular,
                        fn_px,
                        palette.secondary,
                    );
                }
            }
        }

        // Bottom actions: Quit Process... + Close.
        let quit_dimmed = proc.is_kernel_pseudo();
        let quit_drawn = draw_glass_button(
            canvas,
            ins.quit_btn,
            ins.quit_btn.height * 0.5,
            ButtonLook {
                tone: ButtonTone::Destructive,
                motion: view.buttons.motion(ButtonKey::InspectQuit),
                dimmed: quit_dimmed,
            },
            view.appearance.glass,
            palette,
            dark,
            s,
        );
        self.text.draw_text_centered(
            canvas,
            view.strings.menu_quit_process,
            quit_drawn,
            FontFace::Semibold,
            (Typography::CAPTION * s).round(),
            button_ink(ButtonTone::Destructive, palette, dark, quit_dimmed),
        );

        let close_drawn = draw_glass_button(
            canvas,
            ins.close_btn,
            ins.close_btn.height * 0.5,
            ButtonLook {
                tone: ButtonTone::Prominent,
                motion: view.buttons.motion(ButtonKey::InspectClose),
                dimmed: false,
            },
            view.appearance.glass,
            palette,
            dark,
            s,
        );
        self.text.draw_text_centered(
            canvas,
            view.strings.btn_close,
            close_drawn,
            FontFace::Semibold,
            (Typography::CAPTION * s).round(),
            button_ink(ButtonTone::Prominent, palette, dark, false),
        );
    }

    fn draw_kv_rows(
        &mut self,
        canvas: &mut Canvas<'_>,
        rect: RectF,
        rows: &[(&str, String)],
        font_px: f32,
        palette: &Palette,
        s: f32,
    ) {
        let row_h = (17.5 * s).round();
        for (i, (k, v)) in rows.iter().enumerate() {
            let y = rect.y + i as f32 * row_h;
            self.text.draw_text_in_rect(
                canvas,
                k,
                RectF::new(rect.x, y, rect.width * 0.52, row_h),
                FontFace::Regular,
                font_px,
                palette.secondary,
            );
            self.text.draw_text_right(
                canvas,
                v,
                RectF::new(rect.x + rect.width * 0.44, y, rect.width * 0.56, row_h),
                FontFace::Semibold,
                font_px,
                palette.primary,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_popup_menu(
        &mut self,
        canvas: &mut Canvas<'_>,
        ml: &super::layout::MenuLayout,
        pm: &PopupMenu,
        view: &RenderView<'_>,
        palette: &Palette,
        dark: bool,
        s: f32,
    ) {
        let radius = (11.0 * s).round();
        if !clip_inside_rect(canvas.clip, ml.card) {
            canvas.draw_rounded_shadow(ml.card, radius, 18.0 * s, 6.0 * s, palette.panel_shadow);
        }
        let menu_tint = if dark { 0xE6_28282C } else { 0xF0_FFFFFF };
        self.menu_glass
            .panel(canvas, ml.card, radius, s, view.appearance.glass, menu_tint);
        if !clip_inside_rect(canvas.clip, inset_rect(ml.card, 3.0 * s)) {
            glass_rim(canvas, ml.card, radius, palette.panel_rim, palette.panel_rim_low);
        }

        let check_side = (11.0 * s).round() as u32;
        let item_font = (Typography::CAPTION * s).round();
        let sec_font = (Typography::MICRO * s).round();

        for (i, (row, rect)) in pm.rows.iter().zip(&ml.row_rects).enumerate() {
            if !canvas.is_visible(*rect) {
                continue;
            }
            match row {
                MenuRow::Separator => {
                    canvas.fill_rect(
                        RectF::new(
                            rect.x + 8.0 * s,
                            rect.center_y().round(),
                            (rect.width - 16.0 * s).max(1.0),
                            s.round().max(1.0),
                        ),
                        palette.separator,
                    );
                }
                MenuRow::Section(title) => {
                    self.text.draw_text_in_rect(
                        canvas,
                        title,
                        RectF::new(rect.x + 22.0 * s, rect.y, rect.width - 28.0 * s, rect.height),
                        FontFace::Semibold,
                        sec_font,
                        palette.muted,
                    );
                }
                MenuRow::Action {
                    label,
                    checked,
                    enabled,
                    destructive,
                    ..
                } => {
                    let hovered = pm.hovered == Some(i) && *enabled;
                    if hovered {
                        let hi = if *destructive {
                            if dark { 0xFF_FF453A } else { 0xFF_FF3B30 }
                        } else {
                            palette.blue
                        };
                        canvas.fill_rounded_rect(*rect, 6.0 * s, hi);
                    }
                    let ink = if hovered {
                        0xFF_FFFFFF
                    } else if !*enabled {
                        with_alpha(palette.primary, 0.36)
                    } else if *destructive {
                        if dark { 0xFF_FF453A } else { 0xFF_FF3B30 }
                    } else {
                        palette.primary
                    };
                    if *checked {
                        let mask = self.glyphs.get(cup::CHECKMARK, check_side);
                        canvas.blit_centered_mask(mask, rect.x + 11.0 * s, rect.center_y(), ink);
                    }
                    self.text.draw_text_in_rect(
                        canvas,
                        label,
                        RectF::new(rect.x + 22.0 * s, rect.y, rect.width - 28.0 * s, rect.height),
                        FontFace::Regular,
                        item_font,
                        ink,
                    );
                }
            }
        }
    }
}

fn sub_blit(canvas: &mut Canvas<'_>, bmp: &IconBitmap, rect: RectF) {
    canvas.blit_bitmap(bmp, rect, 1.0);
}

fn clip_inside_rect(clip: RenderClip, rect: RectF) -> bool {
    clip.x0 >= rect.x.ceil() as i32
        && clip.y0 >= rect.y.ceil() as i32
        && clip.x1 <= rect.right().floor() as i32
        && clip.y1 <= rect.bottom().floor() as i32
}

/// Draws the macOS-style stacked live CPU Load area graph (System red at bottom, User blue stacked).
#[allow(clippy::too_many_arguments)]
fn draw_cpu_load_graph(
    canvas: &mut Canvas<'_>,
    box_rect: RectF,
    samples: &[HistorySample],
    capacity: usize,
    red: u32,
    blue: u32,
    palette: &Palette,
    dark: bool,
    s: f32,
) {
    let well = if dark { 0xFF_18181B } else { 0xFF_FFFFFF };
    let radius = (5.0 * s).round();
    canvas.fill_rounded_rect(box_rect, radius, well);
    canvas.stroke_rounded_rect_specular(box_rect, radius, palette.separator, palette.separator);

    // Subtle horizontal 50% grid line.
    canvas.fill_rect(
        RectF::new(
            box_rect.x + 2.0 * s,
            box_rect.center_y().round(),
            (box_rect.width - 4.0 * s).max(1.0),
            s.round().max(1.0),
        ),
        with_alpha(palette.separator, 0.45),
    );

    if samples.is_empty() {
        return;
    }

    let inner = RectF::new(
        box_rect.x + 1.0,
        box_rect.y + 1.0,
        (box_rect.width - 2.0).max(2.0),
        (box_rect.height - 2.0).max(2.0),
    );
    let mut clip = canvas.with_clip(RenderClip::from_rect_f(inner));
    let cap = capacity.max(2) as f32;
    let x0 = inner.x.floor() as i32;
    let x1 = inner.right().ceil() as i32;
    let w = (x1 - x0).max(1) as f32;

    let red_fill = straight_to_premul(with_alpha(red, if dark { 0.42 } else { 0.34 }));
    let blue_fill = straight_to_premul(with_alpha(blue, if dark { 0.36 } else { 0.28 }));
    let red_line = straight_to_premul(red);
    let blue_line = straight_to_premul(blue);

    let start_slot = capacity.saturating_sub(samples.len());

    for px in x0..x1 {
        let u = (px - x0) as f32 / w;
        let slot_f = u * (cap - 1.0);
        if slot_f < start_slot as f32 {
            continue;
        }
        let local_f = (slot_f - start_slot as f32).clamp(0.0, (samples.len() - 1) as f32);
        let i0 = local_f.floor() as usize;
        let i1 = (i0 + 1).min(samples.len() - 1);
        let t = local_f - i0 as f32;

        let sys = samples[i0].cpu_system_pct * (1.0 - t) + samples[i1].cpu_system_pct * t;
        let usr = samples[i0].cpu_user_pct * (1.0 - t) + samples[i1].cpu_user_pct * t;
        let total = (sys + usr).clamp(0.0, 100.0);

        let y_bot = inner.bottom().floor() as i32;
        let y_sys = (inner.bottom() - (sys.clamp(0.0, 100.0) / 100.0) * inner.height).round() as i32;
        let y_tot = (inner.bottom() - (total / 100.0) * inner.height).round() as i32;

        for py in y_tot.max(inner.y as i32)..y_sys.min(y_bot) {
            clip.blend_pixel(px, py, blue_fill);
        }
        for py in y_sys.max(inner.y as i32)..y_bot {
            clip.blend_pixel(px, py, red_fill);
        }
        // Crisp 1.5px strokes on both curves.
        let stroke = s.round().max(1.0) as i32;
        for d in 0..stroke {
            clip.blend_pixel(px, y_tot + d, blue_line);
            clip.blend_pixel(px, y_sys + d, red_line);
        }
    }
}

/// Draws the macOS-style Memory Pressure area graph (green / amber / red based on live pressure).
#[allow(clippy::too_many_arguments)]
fn draw_memory_pressure_graph(
    canvas: &mut Canvas<'_>,
    box_rect: RectF,
    samples: &[HistorySample],
    capacity: usize,
    current_pressure: f32,
    palette: &Palette,
    dark: bool,
    s: f32,
) {
    let well = if dark { 0xFF_18181B } else { 0xFF_FFFFFF };
    let radius = (5.0 * s).round();
    canvas.fill_rounded_rect(box_rect, radius, well);
    canvas.stroke_rounded_rect_specular(box_rect, radius, palette.separator, palette.separator);

    canvas.fill_rect(
        RectF::new(
            box_rect.x + 2.0 * s,
            box_rect.center_y().round(),
            (box_rect.width - 4.0 * s).max(1.0),
            s.round().max(1.0),
        ),
        with_alpha(palette.separator, 0.45),
    );

    if samples.is_empty() {
        return;
    }

    let accent = if current_pressure >= 82.0 {
        if dark { 0xFF_FF453A } else { 0xFF_FF3B30 }
    } else if current_pressure >= 62.0 {
        if dark { 0xFF_FFD60A } else { 0xFF_FF9500 }
    } else if dark {
        0xFF_30D158
    } else {
        0xFF_34C759
    };

    let inner = RectF::new(
        box_rect.x + 1.0,
        box_rect.y + 1.0,
        (box_rect.width - 2.0).max(2.0),
        (box_rect.height - 2.0).max(2.0),
    );
    let mut clip = canvas.with_clip(RenderClip::from_rect_f(inner));
    let cap = capacity.max(2) as f32;
    let x0 = inner.x.floor() as i32;
    let x1 = inner.right().ceil() as i32;
    let w = (x1 - x0).max(1) as f32;
    let start_slot = capacity.saturating_sub(samples.len());
    let stroke = s.round().max(1.0) as i32;
    let top_col = with_alpha(accent, if dark { 0.46 } else { 0.36 });
    let bot_col = with_alpha(accent, if dark { 0.14 } else { 0.10 });
    let line_premul = straight_to_premul(accent);

    for px in x0..x1 {
        let u = (px - x0) as f32 / w;
        let slot_f = u * (cap - 1.0);
        if slot_f < start_slot as f32 {
            continue;
        }
        let local_f = (slot_f - start_slot as f32).clamp(0.0, (samples.len() - 1) as f32);
        let i0 = local_f.floor() as usize;
        let i1 = (i0 + 1).min(samples.len() - 1);
        let t = local_f - i0 as f32;

        let pressure = (samples[i0].memory_pressure_pct * (1.0 - t)
            + samples[i1].memory_pressure_pct * t)
            .clamp(0.0, 100.0);

        let y_bot = inner.bottom().floor() as i32;
        let y_top = (inner.bottom() - (pressure / 100.0) * inner.height).round() as i32;
        let span = (y_bot - y_top).max(1) as f32;

        for py in y_top.max(inner.y as i32)..y_bot {
            let gt = ((py - y_top) as f32 / span).clamp(0.0, 1.0);
            clip.blend_pixel(px, py, straight_to_premul(blend_straight(top_col, bot_col, gt)));
        }
        for d in 0..stroke {
            clip.blend_pixel(px, y_top + d, line_premul);
        }
    }
}

/// Draws the auto-scaled Energy Impact area graph.
#[allow(clippy::too_many_arguments)]
fn draw_energy_impact_graph(
    canvas: &mut Canvas<'_>,
    box_rect: RectF,
    samples: &[HistorySample],
    capacity: usize,
    accent: u32,
    palette: &Palette,
    dark: bool,
    s: f32,
) {
    let well = if dark { 0xFF_18181B } else { 0xFF_FFFFFF };
    let radius = (5.0 * s).round();
    canvas.fill_rounded_rect(box_rect, radius, well);
    canvas.stroke_rounded_rect_specular(box_rect, radius, palette.separator, palette.separator);
    canvas.fill_rect(
        RectF::new(
            box_rect.x + 2.0 * s,
            box_rect.center_y().round(),
            (box_rect.width - 4.0 * s).max(1.0),
            s.round().max(1.0),
        ),
        with_alpha(palette.separator, 0.45),
    );
    if samples.is_empty() {
        return;
    }

    let peak = samples
        .iter()
        .map(|s| s.energy_impact)
        .fold(50.0f32, f32::max);
    let inner = RectF::new(
        box_rect.x + 1.0,
        box_rect.y + 1.0,
        (box_rect.width - 2.0).max(2.0),
        (box_rect.height - 2.0).max(2.0),
    );
    let mut clip = canvas.with_clip(RenderClip::from_rect_f(inner));
    let cap = capacity.max(2) as f32;
    let x0 = inner.x.floor() as i32;
    let x1 = inner.right().ceil() as i32;
    let w = (x1 - x0).max(1) as f32;
    let start_slot = capacity.saturating_sub(samples.len());
    let stroke = s.round().max(1.0) as i32;
    let top_col = with_alpha(accent, if dark { 0.46 } else { 0.34 });
    let bot_col = with_alpha(accent, if dark { 0.12 } else { 0.08 });
    let line_premul = straight_to_premul(accent);

    for px in x0..x1 {
        let u = (px - x0) as f32 / w;
        let slot_f = u * (cap - 1.0);
        if slot_f < start_slot as f32 {
            continue;
        }
        let local_f = (slot_f - start_slot as f32).clamp(0.0, (samples.len() - 1) as f32);
        let i0 = local_f.floor() as usize;
        let i1 = (i0 + 1).min(samples.len() - 1);
        let t = local_f - i0 as f32;
        let val = (samples[i0].energy_impact * (1.0 - t) + samples[i1].energy_impact * t)
            .clamp(0.0, peak);
        let frac = (val / peak).clamp(0.0, 1.0);

        let y_bot = inner.bottom().floor() as i32;
        let y_top = (inner.bottom() - frac * inner.height).round() as i32;
        let span = (y_bot - y_top).max(1) as f32;
        for py in y_top.max(inner.y as i32)..y_bot {
            let gt = ((py - y_top) as f32 / span).clamp(0.0, 1.0);
            clip.blend_pixel(px, py, straight_to_premul(blend_straight(top_col, bot_col, gt)));
        }
        for d in 0..stroke {
            clip.blend_pixel(px, y_top + d, line_premul);
        }
    }
}

/// Draws an auto-scaled dual-series area graph (used by Disk Read/Write and Network Recv/Sent).
#[allow(clippy::too_many_arguments)]
fn draw_dual_rate_graph(
    canvas: &mut Canvas<'_>,
    box_rect: RectF,
    samples: &[HistorySample],
    capacity: usize,
    extract: impl Fn(&HistorySample) -> (u64, u64),
    color_in: u32,
    color_out: u32,
    palette: &Palette,
    dark: bool,
    s: f32,
) {
    let well = if dark { 0xFF_18181B } else { 0xFF_FFFFFF };
    let radius = (5.0 * s).round();
    canvas.fill_rounded_rect(box_rect, radius, well);
    canvas.stroke_rounded_rect_specular(box_rect, radius, palette.separator, palette.separator);
    canvas.fill_rect(
        RectF::new(
            box_rect.x + 2.0 * s,
            box_rect.center_y().round(),
            (box_rect.width - 4.0 * s).max(1.0),
            s.round().max(1.0),
        ),
        with_alpha(palette.separator, 0.45),
    );
    if samples.is_empty() {
        return;
    }

    let peak = samples
        .iter()
        .map(|sample| {
            let (a, b) = extract(sample);
            a.max(b)
        })
        .max()
        .unwrap_or(1)
        .max(64 * 1024) as f32;

    let inner = RectF::new(
        box_rect.x + 1.0,
        box_rect.y + 1.0,
        (box_rect.width - 2.0).max(2.0),
        (box_rect.height - 2.0).max(2.0),
    );
    let mut clip = canvas.with_clip(RenderClip::from_rect_f(inner));
    let cap = capacity.max(2) as f32;
    let x0 = inner.x.floor() as i32;
    let x1 = inner.right().ceil() as i32;
    let w = (x1 - x0).max(1) as f32;
    let start_slot = capacity.saturating_sub(samples.len());
    let stroke = s.round().max(1.0) as i32;

    let fill_in = straight_to_premul(with_alpha(color_in, if dark { 0.34 } else { 0.26 }));
    let fill_out = straight_to_premul(with_alpha(color_out, if dark { 0.34 } else { 0.26 }));
    let line_in = straight_to_premul(color_in);
    let line_out = straight_to_premul(color_out);

    for px in x0..x1 {
        let u = (px - x0) as f32 / w;
        let slot_f = u * (cap - 1.0);
        if slot_f < start_slot as f32 {
            continue;
        }
        let local_f = (slot_f - start_slot as f32).clamp(0.0, (samples.len() - 1) as f32);
        let i0 = local_f.floor() as usize;
        let i1 = (i0 + 1).min(samples.len() - 1);
        let t = local_f - i0 as f32;

        let (a0, b0) = extract(&samples[i0]);
        let (a1, b1) = extract(&samples[i1]);
        let va = (a0 as f32 * (1.0 - t) + a1 as f32 * t) / peak;
        let vb = (b0 as f32 * (1.0 - t) + b1 as f32 * t) / peak;

        let y_bot = inner.bottom().floor() as i32;
        let y_a = (inner.bottom() - va.clamp(0.0, 1.0) * inner.height).round() as i32;
        let y_b = (inner.bottom() - vb.clamp(0.0, 1.0) * inner.height).round() as i32;

        for py in y_a.max(inner.y as i32)..y_bot {
            clip.blend_pixel(px, py, fill_in);
        }
        for py in y_b.max(inner.y as i32)..y_bot {
            clip.blend_pixel(px, py, fill_out);
        }
        for d in 0..stroke {
            clip.blend_pixel(px, y_a + d, line_in);
            clip.blend_pixel(px, y_b + d, line_out);
        }
    }
}
