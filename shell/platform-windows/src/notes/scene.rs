//! Golden Gate / Liquid Glass CPU `Canvas` renderer for Mako Notes (Light, Dark & 2× DPI).

use mako_chrome::TrafficLightRasterCache;
use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::icons::{SymbolAtlas, ToolbarIconAtlas, ToolbarIconKind};
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::{CornerRadius, ThemeTokens};
use mako_ui::widgets::chrome::{Lights, NavState, draw_nav_pill, draw_traffic_lights};
use mako_ui::widgets::scrollbar::draw_overlay_scrollbar;
use mako_ui::widgets::sidebar::{SidebarMotion, draw_sidebar_material};
use mako_ui::widgets::text_field::{SearchFieldLook, TextField, search_field_contents};
use mako_ui::widgets::toolbar::{
    ToolbarCell, draw_toolbar_cells, draw_toolbar_glass, toolbar_ink,
};
use notes_core::{
    DocPos, DocSelection, DrawingShape, DrawingTool, Folder, FolderId, MathLineResult, MathMode,
    Note, NoteDoc, NoteId, NotesAccentMode, SidebarSelection, SmartFolder, SortBy, Stroke,
    StrokeId, SystemView, ViewMode,
};
use shell_core::i18n::{NotesStrings, fill};
use shell_core::{Appearance, IconBitmap, ScreenRect};
use shell_ports::SystemFonts;

use super::browser::{AttachmentTab, BrowserEntry, BrowserLayout, draw_attachments_browser};
use super::drawing_canvas::{
    ColorPopoverLayout, MarkupBarHit, MarkupBarLayout, MarkupMode, MarkupPopoverLayout,
    draw_color_popover, draw_markup_bar, draw_markup_popover,
};
use super::format_popover::{FormatAction, FormatPopoverLayout, draw_format_popover};
use super::glyphs::{self, NoteGlyph};
use super::layout::{Hit, Layout, ListEntryLayout};
use super::org_views::{
    RenameTarget, SmartFolderDraft, SmartFolderModalLayout, draw_drag_ghost, draw_gallery_view,
    draw_rename_modal, draw_smart_folder_modal,
};
use super::overlays::{LinkSuggestState, draw_find_bar, draw_link_modal, draw_link_suggest_popup};
use super::rich_view::{AudioRenderCtx, DocLayout, DrawingOverlayCtx, NotesPalette, draw_doc};

/// Read-only frame view passed into [`Scene::render_rect`].
pub(super) struct NotesView<'a> {
    pub appearance: Appearance,
    pub os_dark: bool,
    pub has_glass_backdrop: bool,
    pub backdrop_luma: Option<f32>,
    #[allow(dead_code)]
    pub focused: bool,
    pub list_focused: bool,
    pub lights: Lights,
    pub strings: &'a NotesStrings,
    pub accent_mode: NotesAccentMode,
    pub nav: NavState,
    pub sidebar_motion: SidebarMotion,
    pub hovered: Option<&'a Hit>,
    pub pressed: Option<&'a Hit>,
    pub keyboard_focus: Option<&'a Hit>,
    pub active_sidebar: &'a SidebarSelection,
    pub folder_title: &'a str,
    pub note_count: usize,
    pub sort_by: SortBy,
    pub notes: &'a [Note],
    pub folders: &'a [Folder],
    pub selected_note: Option<&'a Note>,
    pub doc_layout: &'a DocLayout,
    pub editor_doc: Option<&'a NoteDoc>,
    pub editor_selection: DocSelection,
    pub editor_show_caret: bool,
    pub editor_scroll: f32,
    pub list_scroll: f32,
    #[allow(dead_code)]
    pub sidebar_scroll: f32,
    pub scrollbar_alpha_list: f32,
    pub scrollbar_alpha_editor: f32,
    pub search: &'a TextField,
    pub search_expanded: bool,
    pub search_focused: bool,
    pub timestamp_label: &'a str,
    pub format_time_fn: &'a dyn Fn(i64) -> String,
    pub note_title_fn: &'a dyn Fn(NoteId) -> Option<&'a str>,
    pub find_field: &'a TextField,
    pub replace_field: &'a TextField,
    pub find_focused: bool,
    pub replace_focused: bool,
    pub find_matches: &'a [(DocPos, DocPos)],
    pub active_match: Option<usize>,
    pub hover_heading_idx: Option<usize>,
    pub format_popover: Option<&'a FormatPopoverLayout>,
    pub format_popover_progress: f32,
    pub format_popover_hover: Option<FormatAction>,
    pub format_popover_press: Option<FormatAction>,
    pub format_popover_focus: Option<FormatAction>,
    pub link_field: &'a TextField,
    pub link_has_existing: bool,
    pub link_suggest: Option<&'a LinkSuggestState>,
    // Bloco 5 organization / views state.
    pub view_mode: ViewMode,
    pub drag_target_folder: Option<Option<FolderId>>,
    pub dragging_note: Option<(&'a str, f32, f32)>,
    pub smart_folder_modal: Option<(&'a SmartFolderModalLayout, &'a SmartFolderDraft)>,
    pub rename_modal: Option<(&'a RenameTarget, &'a TextField)>,
    pub now_secs: i64,
    #[allow(dead_code)]
    pub smart_folders: &'a [SmartFolder],
    // Bloco 6 tables & math state.
    pub active_table_cell: Option<(usize, usize, usize)>,
    pub math_mode: MathMode,
    pub math_results: &'a [MathLineResult],
    // Bloco 7 attachments & browser state.
    pub thumbs: &'a std::collections::HashMap<String, Option<IconBitmap>>,
    pub browser_active: bool,
    pub browser_tab: AttachmentTab,
    pub browser_entries: &'a [BrowserEntry],
    pub browser_layout: Option<&'a BrowserLayout>,
    // Bloco 8 Markup / Drawing state.
    pub drawing_bitmaps: &'a std::collections::HashMap<u64, IconBitmap>,
    pub note_thumbs: &'a std::collections::HashMap<NoteId, IconBitmap>,
    pub markup_active: bool,
    pub markup_block_idx: Option<usize>,
    pub markup_mode: MarkupMode,
    pub markup_color: u32,
    pub markup_width_idx: usize,
    pub markup_bar: Option<&'a MarkupBarLayout>,
    pub markup_bar_hover: Option<MarkupBarHit>,
    pub markup_bar_press: Option<MarkupBarHit>,
    pub markup_popover: Option<&'a MarkupPopoverLayout>,
    pub markup_popover_progress: f32,
    pub markup_popover_hover_tool: Option<DrawingTool>,
    pub markup_popover_hover_width: Option<usize>,
    pub markup_color_popover: Option<&'a ColorPopoverLayout>,
    pub active_stroke: Option<&'a Stroke>,
    pub active_shape: Option<&'a DrawingShape>,
    pub lasso_poly: &'a [(f32, f32)],
    pub selected_stroke_ids: &'a [StrokeId],
    // Bloco 9 Audio recording & playback state.
    pub audio_playing_block_id: Option<u64>,
    pub audio_progress: f32,
    pub audio_current_ms: u64,
    pub audio_speed: f32,
    pub audio_recording: bool,
    pub audio_paused: bool,
    pub audio_rec_elapsed_ms: u64,
    pub audio_rec_peaks: &'a [u8],
    pub audio_status_msg: Option<&'a str>,
    // Bloco 10 Locked Notes modal.
    pub lock_modal: Option<LockModalView<'a>>,
    // Bloco 11 Notes Settings sheet.
    pub settings_open: bool,
    pub auto_sort_checklists: bool,
    pub fetch_link_previews: bool,
}

/// Read-only view model for the centered password Lock / Unlock modal.
pub(super) struct LockModalView<'a> {
    pub creating: bool,
    pub password_len: usize,
    pub hint: &'a str,
    pub hint_focused: bool,
    pub error: Option<&'a str>,
}

/// Persistent rendering caches owned by `NotesApp`.
pub(super) struct Scene {
    pub(super) text: TextEngine,
    lights_cache: TrafficLightRasterCache,
    toolbar_icons: ToolbarIconAtlas,
    symbols: SymbolAtlas,
    glyph_cache: std::collections::HashMap<(NoteGlyph, u32), Vec<u8>>,
}

impl Scene {
    pub(super) fn new(fonts: &SystemFonts) -> Self {
        let mut text = TextEngine::from_system_fonts(fonts);
        if !fonts.bold.is_empty() {
            text.set_bold_font(&fonts.bold);
        }
        if !fonts.italic.is_empty() {
            text.set_italic_font(&fonts.italic);
        }
        if !fonts.bold_italic.is_empty() {
            text.set_bold_italic_font(&fonts.bold_italic);
        }
        if !fonts.mono.is_empty() {
            text.set_mono_font(&fonts.mono);
        }
        Self {
            text,
            lights_cache: TrafficLightRasterCache::default(),
            toolbar_icons: ToolbarIconAtlas::new(),
            symbols: SymbolAtlas::new(),
            glyph_cache: std::collections::HashMap::with_capacity(64),
        }
    }

    fn blit_glyph(&mut self, canvas: &mut Canvas<'_>, glyph: NoteGlyph, cx: f32, cy: f32, size: u32, color: u32) {
        let key = (glyph, size.clamp(8, 64));
        let mask = self
            .glyph_cache
            .entry(key)
            .or_insert_with(|| glyphs::mask(key.0, key.1));
        canvas.blit_centered_mask(mask, cx, cy, color);
    }

    pub(super) fn render_rect(
        &mut self,
        pixels: &mut [u32],
        width: usize,
        height: usize,
        layout: &Layout,
        view: &NotesView<'_>,
        dirty: ScreenRect,
    ) {
        let s = layout.scale;
        let dark = view.appearance.interface.dark(view.os_dark);
        let tokens = ThemeTokens::from_appearance(&view.appearance, view.os_dark);
        let palette = NotesPalette::from_tokens(
            &tokens,
            matches!(view.accent_mode, NotesAccentMode::NotesYellow),
        );
        let glass = view.appearance.glass;
        let mut canvas = Canvas::new(pixels, width, height);
        canvas.clip = ClipRect {
            x0: dirty.x.max(0),
            y0: dirty.y.max(0),
            x1: (dirty.x + dirty.width).min(width as i32),
            y1: (dirty.y + dirty.height).min(height as i32),
        };
        if canvas.clip.is_empty() {
            return;
        }

        let list_bg = if dark { 0xFF_1E1E20 } else { 0xFF_FFFFFF };
        let editor_bg = if dark { 0xFF_1C1C1E } else { 0xFF_FFFFFF };
        let divider_col = if dark { 0xFF_323236 } else { 0xFF_E6E6E9 };

        // 1. Panel backgrounds.
        if layout.sidebar_shown {
            let backdrop = view.has_glass_backdrop.then_some(view.backdrop_luma);
            draw_sidebar_material(&mut canvas, layout.sidebar_rect, &tokens, backdrop, s);
        }
        canvas.fill_rect(layout.list_rect, list_bg);
        canvas.fill_rect(layout.editor_rect, editor_bg);
        // Subtle vertical dividers between List and Editor.
        canvas.fill_rect(
            RectF::new(layout.list_rect.right() - s.round().max(1.0), 0.0, s.round().max(1.0), height as f32),
            divider_col,
        );

        // 2. Traffic lights.
        draw_traffic_lights(&mut canvas, &layout.traffic_lights, &view.lights, &tokens, &mut self.lights_cache);

        // 3. Sidebar contents.
        if layout.sidebar_shown {
            self.draw_sidebar(&mut canvas, layout, view, &tokens, palette, glass, s);
        } else {
            // Compact mode: Sidebar toggle circle in List toolbar.
            self.draw_circle_tool(
                &mut canvas,
                layout.toggle_sidebar_btn,
                NoteGlyph::SidebarToggle,
                Hit::ToggleSidebar,
                true,
                view,
                glass,
                &tokens,
                s,
            );
        }

        // 4. List pane header, sort pill, date sections & cards (or full-width Gallery / Attachments Browser).
        if view.browser_active
            && let Some(bl) = view.browser_layout
        {
            let pane = RectF::new(
                layout.list_rect.x,
                0.0,
                width as f32 - layout.list_rect.x,
                height as f32,
            );
            let header_left = if layout.sidebar_shown {
                pane.x + (18.0 * s).round()
            } else {
                layout.toggle_sidebar_btn.right() + (14.0 * s).round()
            };
            draw_attachments_browser(
                &mut canvas,
                &mut self.text,
                pane,
                header_left,
                bl,
                view.browser_tab,
                view.browser_entries,
                view.thumbs,
                view.strings,
                palette,
                &tokens,
                s,
            );
        } else if let Some(gv) = layout.gallery_viewport {
            let list_bg = if dark { 0xFF_1E1E20 } else { 0xFF_FFFFFF };
            canvas.fill_rect(
                RectF::new(layout.list_rect.x, 0.0, width as f32 - layout.list_rect.x, height as f32),
                list_bg,
            );
            // Draw header controls (title, count, more, sort, trash banner).
            self.draw_list_header(&mut canvas, layout, view, &tokens, palette, glass, s);
            draw_gallery_view(
                &mut canvas,
                &mut self.text,
                gv,
                &layout.gallery_cards,
                view.notes,
                view.folders,
                view.hovered,
                view.strings,
                palette,
                &tokens,
                view.format_time_fn,
                s,
            );
            let max_scroll = (layout.gallery_content_h - gv.height).max(0.0);
            let mut clip = canvas.with_clip(ClipRect::from_rect_f(gv));
            draw_overlay_scrollbar(
                &mut clip,
                gv,
                view.list_scroll,
                max_scroll,
                view.scrollbar_alpha_list,
                false,
                &tokens,
                s,
            );
        } else {
            self.draw_list_pane(&mut canvas, layout, view, &tokens, palette, glass, s);
            // 5. Editor toolbar, timestamp & rich document view.
            self.draw_editor_toolbar(&mut canvas, layout, view, &tokens, glass, s);
            self.draw_editor_body(&mut canvas, layout, view, &tokens, palette, s);
        }

        // 6. Floating Liquid Glass overlays (Find bar, Format popover, Link modal, >> autocomplete).
        if let Some(ref fb) = layout.find_bar {
            draw_find_bar(
                &mut canvas,
                &mut self.text,
                fb,
                view.find_field,
                view.replace_field,
                view.find_focused,
                view.replace_focused,
                view.find_matches.len(),
                view.active_match,
                view.hovered,
                view.pressed,
                view.strings,
                palette,
                &tokens,
                s,
            );
        }
        if let Some(pop) = view.format_popover
            && view.format_popover_progress > 0.01
        {
            draw_format_popover(
                &mut canvas,
                &mut self.text,
                pop,
                view.format_popover_hover,
                view.format_popover_press,
                view.format_popover_focus,
                view.format_popover_progress,
                palette,
                &tokens,
                s,
            );
        }
        if let Some(ref lm) = layout.link_modal {
            draw_link_modal(
                &mut canvas,
                &mut self.text,
                lm,
                view.link_field,
                view.link_has_existing,
                view.hovered,
                view.strings,
                palette,
                &tokens,
                s,
            );
        }
        if let Some(ls) = view.link_suggest {
            draw_link_suggest_popup(
                &mut canvas,
                &mut self.text,
                ls,
                width as f32,
                height as f32,
                view.strings,
                palette,
                &tokens,
                s,
            );
        }
        if let Some((title, dx, dy)) = view.dragging_note {
            draw_drag_ghost(&mut canvas, &mut self.text, title, dx, dy, palette, s);
        }
        // Live recording bar or non-intrusive audio notice banner (never MessageBoxW).
        if view.audio_recording || view.audio_status_msg.is_some() {
            let px = |d: f32| (d * s).round();
            let bw = px(380.0).min(layout.editor_rect.width - px(32.0));
            let bh = px(44.0);
            let br = RectF::new(
                (layout.editor_rect.center_x() - bw * 0.5).round(),
                layout.editor_rect.bottom() - bh - px(16.0),
                bw,
                bh,
            );
            let r = bh * 0.5;
            let bg = if tokens.dark { 0xF5_2C2C30 } else { 0xFA_FFFFFF };
            canvas.drop_shadow(br, r, 16.0 * s, 5.0 * s, with_alpha(0xFF_000000, 0.22));
            canvas.fill_rounded_rect(br, r, bg);
            canvas.stroke_rounded_rect_specular(
                br,
                r,
                if tokens.dark { 0x33_FFFFFF } else { 0xFF_FFFFFF },
                if tokens.dark { 0x1E_FFFFFF } else { 0x1F_000000 },
            );
            if view.audio_recording {
                let dot_col = if view.audio_paused { tokens.muted } else { 0xFF_FF3B30 };
                canvas.fill_circle(br.x + px(20.0), br.center_y(), px(5.5), dot_col);
                let timer = super::audio::format_duration_ms(view.audio_rec_elapsed_ms);
                self.text.draw_text_in_rect(
                    &mut canvas,
                    &timer,
                    RectF::new(br.x + px(32.0), br.y, px(48.0), bh),
                    FontFace::Semibold,
                    px(12.5),
                    tokens.primary,
                );
                let wf_x = br.x + px(84.0);
                let wf_w = (br.width - px(214.0)).max(36.0);
                let n = view.audio_rec_peaks.len().max(1);
                let slot = wf_w / n as f32;
                for (i, &pk) in view.audio_rec_peaks.iter().enumerate() {
                    let h = ((pk.max(18) as f32 / 255.0) * px(20.0)).max(px(2.5));
                    canvas.fill_rounded_rect(
                        RectF::new(wf_x + i as f32 * slot, br.center_y() - h * 0.5, (slot * 0.55).max(1.5), h),
                        1.0,
                        dot_col,
                    );
                }
                let stop_r = RectF::new(br.right() - px(62.0), br.y + px(8.0), px(52.0), bh - px(16.0));
                let pause_r = RectF::new(stop_r.x - px(60.0), stop_r.y, px(54.0), bh - px(16.0));
                canvas.fill_rounded_rect(pause_r, pause_r.height * 0.5, with_alpha(tokens.primary, 0.10));
                self.text.draw_text_centered(
                    &mut canvas,
                    if view.audio_paused { view.strings.audio_play } else { view.strings.audio_pause },
                    pause_r,
                    FontFace::Semibold,
                    px(10.5),
                    tokens.primary,
                );
                canvas.fill_rounded_rect(stop_r, stop_r.height * 0.5, 0xFF_FF3B30);
                self.text.draw_text_centered(
                    &mut canvas,
                    view.strings.audio_stop,
                    stop_r,
                    FontFace::Semibold,
                    px(10.5),
                    0xFF_FFFFFF,
                );
            } else if let Some(msg) = view.audio_status_msg {
                self.text.draw_text_centered(
                    &mut canvas,
                    msg,
                    br,
                    FontFace::Semibold,
                    px(12.0),
                    tokens.primary,
                );
            }
        }
        if let Some(ref lm) = view.lock_modal {
            let px = |d: f32| (d * s).round();
            canvas.fill_rect(
                RectF::new(0.0, 0.0, width as f32, height as f32),
                with_alpha(0xFF_000000, if tokens.dark { 0.45 } else { 0.25 }),
            );
            let pw = px(360.0);
            let ph = px(if lm.creating { 214.0 } else { 172.0 });
            let panel = RectF::new(
                ((width as f32 - pw) * 0.5).round(),
                ((height as f32 - ph) * 0.5).round(),
                pw,
                ph,
            );
            let pr = px(16.0);
            let bg = if tokens.dark { 0xFF_2A2A2E } else { 0xFF_FFFFFF };
            canvas.drop_shadow(panel, pr, 28.0 * s, 10.0 * s, with_alpha(0xFF_000000, 0.30));
            canvas.fill_rounded_rect(panel, pr, bg);
            canvas.stroke_rounded_rect_specular(
                panel,
                pr,
                if tokens.dark { 0x38_FFFFFF } else { 0xFF_FFFFFF },
                if tokens.dark { 0x1E_FFFFFF } else { 0x22_000000 },
            );

            let title = if lm.creating {
                view.strings.lock_create_password
            } else {
                view.strings.locked_note_title
            };
            self.text.draw_text_in_rect(
                &mut canvas,
                title,
                RectF::new(panel.x + px(20.0), panel.y + px(18.0), panel.width - px(40.0), px(24.0)),
                FontFace::Bold,
                px(15.0),
                tokens.primary,
            );
            self.text.draw_text_in_rect(
                &mut canvas,
                view.strings.locked_note_prompt,
                RectF::new(panel.x + px(20.0), panel.y + px(42.0), panel.width - px(40.0), px(18.0)),
                FontFace::Regular,
                px(11.5),
                tokens.muted,
            );

            let field_bg = if tokens.dark { 0xFF_1E1E22 } else { 0xFF_F3F3F5 };
            let pass_r = RectF::new(panel.x + px(20.0), panel.y + px(68.0), panel.width - px(40.0), px(32.0));
            canvas.fill_rounded_rect(pass_r, px(8.0), field_bg);
            if !lm.hint_focused {
                canvas.focus_ring(pass_r, px(8.0), palette.accent, s);
            }
            let masked: String = "•".repeat(lm.password_len.min(32));
            self.text.draw_text_in_rect(
                &mut canvas,
                &masked,
                RectF::new(pass_r.x + px(10.0), pass_r.y, pass_r.width - px(20.0), pass_r.height),
                FontFace::Semibold,
                px(14.0),
                tokens.primary,
            );

            let mut cur_y = pass_r.bottom() + px(10.0);
            if lm.creating {
                let hint_r = RectF::new(panel.x + px(20.0), cur_y, panel.width - px(40.0), px(30.0));
                canvas.fill_rounded_rect(hint_r, px(8.0), field_bg);
                if lm.hint_focused {
                    canvas.focus_ring(hint_r, px(8.0), palette.accent, s);
                }
                let shown = if lm.hint.is_empty() {
                    view.strings.lock_hint_placeholder
                } else {
                    lm.hint
                };
                self.text.draw_text_in_rect(
                    &mut canvas,
                    shown,
                    RectF::new(hint_r.x + px(10.0), hint_r.y, hint_r.width - px(20.0), hint_r.height),
                    FontFace::Regular,
                    px(12.0),
                    if lm.hint.is_empty() { tokens.muted } else { tokens.primary },
                );
                cur_y = hint_r.bottom() + px(8.0);
            }

            if let Some(err) = lm.error {
                self.text.draw_text_in_rect(
                    &mut canvas,
                    err,
                    RectF::new(panel.x + px(20.0), cur_y, panel.width - px(40.0), px(18.0)),
                    FontFace::Semibold,
                    px(11.0),
                    0xFF_FF3B30,
                );
            }

            let ok_w = px(104.0);
            let btn_h = px(28.0);
            let ok_r = RectF::new(panel.right() - px(20.0) - ok_w, panel.bottom() - px(44.0), ok_w, btn_h);
            let cancel_r = RectF::new(ok_r.x - px(8.0) - px(78.0), ok_r.y, px(78.0), btn_h);
            canvas.fill_rounded_rect(cancel_r, px(8.0), with_alpha(tokens.primary, 0.08));
            self.text.draw_text_centered(&mut canvas, view.strings.cancel, cancel_r, FontFace::Semibold, px(12.0), tokens.primary);
            canvas.fill_rounded_rect(ok_r, px(8.0), palette.accent);
            let ok_lbl = if lm.creating {
                view.strings.lock_set_password_btn
            } else {
                view.strings.lock_unlock_btn
            };
            self.text.draw_text_centered(
                &mut canvas,
                ok_lbl,
                ok_r,
                FontFace::Semibold,
                px(12.0),
                if tokens.dark { 0xFF_1D1D22 } else { 0xFF_FFFFFF },
            );
        }
        if view.settings_open {
            let px = |d: f32| (d * s).round();
            canvas.fill_rect(
                RectF::new(0.0, 0.0, width as f32, height as f32),
                with_alpha(0xFF_000000, if tokens.dark { 0.45 } else { 0.25 }),
            );
            let pw = px(420.0);
            let ph = px(256.0);
            let panel = RectF::new(
                ((width as f32 - pw) * 0.5).round(),
                ((height as f32 - ph) * 0.5).round(),
                pw,
                ph,
            );
            let pr = px(16.0);
            let bg = if tokens.dark { 0xFF_2A2A2E } else { 0xFF_FFFFFF };
            canvas.drop_shadow(panel, pr, 28.0 * s, 10.0 * s, with_alpha(0xFF_000000, 0.30));
            canvas.fill_rounded_rect(panel, pr, bg);
            canvas.stroke_rounded_rect_specular(
                panel,
                pr,
                if tokens.dark { 0x38_FFFFFF } else { 0xFF_FFFFFF },
                if tokens.dark { 0x1E_FFFFFF } else { 0x22_000000 },
            );
            self.text.draw_text_in_rect(
                &mut canvas,
                view.strings.settings_title,
                RectF::new(panel.x + px(22.0), panel.y + px(18.0), panel.width - px(44.0), px(24.0)),
                FontFace::Bold,
                px(15.5),
                tokens.primary,
            );
            let draw_toggle_row = |c: &mut Canvas<'_>, t: &mut TextEngine, row_y: f32, label: &str, on: bool| {
                let row_r = RectF::new(panel.x + px(22.0), row_y, panel.width - px(44.0), px(34.0));
                t.draw_text_in_rect(
                    c,
                    label,
                    RectF::new(row_r.x, row_r.y, row_r.width - px(52.0), row_r.height),
                    FontFace::Regular,
                    px(12.5),
                    tokens.primary,
                );
                let sw = RectF::new(row_r.right() - px(40.0), row_r.center_y() - px(11.0), px(40.0), px(22.0));
                c.fill_rounded_rect(
                    sw,
                    sw.height * 0.5,
                    if on { palette.accent } else { with_alpha(tokens.primary, 0.16) },
                );
                let knob_x = if on { sw.right() - px(19.0) } else { sw.x + px(3.0) };
                c.fill_circle(knob_x + px(8.0), sw.center_y(), px(8.0), 0xFF_FFFFFF);
            };
            let y0 = panel.y + px(54.0);
            let is_yellow = view.accent_mode == NotesAccentMode::NotesYellow;
            draw_toggle_row(&mut canvas, &mut self.text, y0, view.strings.settings_use_notes_yellow, is_yellow);
            draw_toggle_row(&mut canvas, &mut self.text, y0 + px(38.0), view.strings.settings_auto_sort_checklists, view.auto_sort_checklists);
            draw_toggle_row(&mut canvas, &mut self.text, y0 + px(76.0), view.strings.settings_fetch_link_previews, view.fetch_link_previews);

            // Math mode row pill switcher.
            let my = y0 + px(116.0);
            self.text.draw_text_in_rect(
                &mut canvas,
                view.strings.settings_math_results,
                RectF::new(panel.x + px(22.0), my, px(160.0), px(30.0)),
                FontFace::Regular,
                px(12.5),
                tokens.primary,
            );
            let m_labels = [
                (MathMode::Suggest, view.strings.settings_math_suggest),
                (MathMode::Insert, view.strings.settings_math_insert),
                (MathMode::Off, view.strings.settings_math_off),
            ];
            let mut mx = panel.right() - px(22.0);
            for (mode, lbl) in m_labels.iter().rev() {
                let lw = (lbl.chars().count() as f32 * 5.8 + 18.0).round() * s;
                mx -= lw;
                let pill = RectF::new(mx, my + px(3.0), lw, px(24.0));
                let active = view.math_mode == *mode;
                canvas.fill_rounded_rect(
                    pill,
                    pill.height * 0.5,
                    if active { palette.accent } else { with_alpha(tokens.primary, 0.08) },
                );
                self.text.draw_text_centered(
                    &mut canvas,
                    lbl,
                    pill,
                    FontFace::Semibold,
                    px(10.0),
                    if active {
                        if tokens.dark { 0xFF_1D1D22 } else { 0xFF_FFFFFF }
                    } else {
                        tokens.primary
                    },
                );
                mx -= px(6.0);
            }

            let done_r = RectF::new(panel.right() - px(22.0) - px(82.0), panel.bottom() - px(44.0), px(82.0), px(28.0));
            canvas.fill_rounded_rect(done_r, px(8.0), palette.accent);
            self.text.draw_text_centered(
                &mut canvas,
                view.strings.markup_done,
                done_r,
                FontFace::Semibold,
                px(12.0),
                if tokens.dark { 0xFF_1D1D22 } else { 0xFF_FFFFFF },
            );
        }
        if view.markup_active
            && !view.browser_active
            && let Some(bar) = view.markup_bar
        {
            draw_markup_bar(
                &mut canvas,
                bar,
                view.markup_mode,
                view.markup_color,
                view.markup_popover.is_some() && view.markup_popover_progress > 0.05,
                view.markup_bar_hover,
                view.markup_bar_press,
                palette,
                &tokens,
                s,
            );
            if let Some(cp) = view.markup_color_popover {
                draw_color_popover(&mut canvas, cp, view.markup_color, &tokens, s);
            }
            if let Some(mp) = view.markup_popover
                && view.markup_popover_progress > 0.01
            {
                let active_tool = match view.markup_mode {
                    MarkupMode::Tool(t) => t,
                    _ => DrawingTool::Monoline,
                };
                draw_markup_popover(
                    &mut canvas,
                    &mut self.text,
                    mp,
                    active_tool,
                    view.markup_width_idx,
                    view.markup_popover_hover_tool,
                    view.markup_popover_hover_width,
                    view.markup_popover_progress,
                    view.strings,
                    &tokens,
                    s,
                );
            }
        }
        if let Some((ml, draft)) = view.smart_folder_modal {
            draw_smart_folder_modal(
                &mut canvas,
                &mut self.text,
                width as f32,
                height as f32,
                ml,
                draft,
                view.notes,
                view.now_secs,
                view.strings,
                palette,
                &tokens,
                s,
            );
        }
        if let Some((target, field)) = view.rename_modal {
            let title = match target {
                RenameTarget::Folder(_) => view.strings.action_rename,
                RenameTarget::Tag(_) => view.strings.sidebar_rename_tag,
            };
            let _ = draw_rename_modal(
                &mut canvas,
                &mut self.text,
                width as f32,
                height as f32,
                field,
                title,
                view.strings,
                palette,
                &tokens,
                s,
            );
        }

        let _ = (&mut self.symbols, dark);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_sidebar(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &NotesView<'_>,
        tokens: &ThemeTokens,
        palette: NotesPalette,
        glass: shell_core::GlassProfile,
        s: f32,
    ) {
        if let Some(add_r) = layout.new_folder_btn {
            self.draw_circle_tool(
                canvas,
                add_r,
                NoteGlyph::FolderPlus,
                Hit::NewFolder,
                true,
                view,
                glass,
                tokens,
                s,
            );
        }
        self.draw_circle_tool(
            canvas,
            layout.toggle_sidebar_btn,
            NoteGlyph::SidebarToggle,
            Hit::ToggleSidebar,
            true,
            view,
            glass,
            tokens,
            s,
        );

        let mut clip = canvas.with_clip(ClipRect::from_rect_f(layout.sidebar_viewport));
        let radius = (CornerRadius::ROW_PILL * s).round();

        // Section title: "On My PC"
        if let Some(first) = layout.sidebar_rows.first() {
            let hdr_r = RectF::new(first.rect.x + (8.0 * s).round(), first.rect.y - (16.0 * s).round(), first.rect.width, (14.0 * s).round());
            let _ = hdr_r;
        }

        // Gliding hover & selection pills.
        if view.sidebar_motion.hover_alpha > 0.004
            && let Some(first) = layout.sidebar_rows.first()
        {
            let hr = RectF::new(
                first.rect.x,
                view.sidebar_motion.hover_y - first.rect.height * 0.5,
                first.rect.width,
                first.rect.height,
            );
            clip.fill_rounded_rect(
                hr,
                radius,
                with_alpha(tokens.primary, 0.08 * view.sidebar_motion.hover_alpha.min(1.0)),
            );
        }

        let mut drew_folders_header = false;
        let mut drew_smart_header = false;
        for row in &layout.sidebar_rows {
            if !drew_folders_header && matches!(row.selection, SidebarSelection::Folder(_)) {
                let hdr = RectF::new(row.rect.x + (8.0 * s).round(), row.rect.y - (17.0 * s).round(), row.rect.width, (14.0 * s).round());
                self.text.draw_text_in_rect(
                    &mut clip,
                    view.strings.sidebar_folders,
                    hdr,
                    FontFace::Semibold,
                    (11.0 * s).round(),
                    tokens.muted,
                );
                drew_folders_header = true;
            }
            if !drew_smart_header && matches!(row.selection, SidebarSelection::SmartFolder(_)) {
                let hdr = RectF::new(row.rect.x + (8.0 * s).round(), row.rect.y - (17.0 * s).round(), row.rect.width, (14.0 * s).round());
                self.text.draw_text_in_rect(
                    &mut clip,
                    view.strings.sidebar_smart_folders,
                    hdr,
                    FontFace::Semibold,
                    (11.0 * s).round(),
                    tokens.muted,
                );
                drew_smart_header = true;
            }

            let is_hover = view.hovered == Some(&Hit::SidebarItem(row.selection.clone()));
            let is_drop_target = match (&view.drag_target_folder, &row.selection) {
                (Some(Some(fid)), SidebarSelection::Folder(id)) => fid == id,
                (Some(None), SidebarSelection::System(SystemView::AllNotes)) => true,
                _ => false,
            };
            if is_drop_target {
                clip.fill_rounded_rect(row.rect, radius, with_alpha(palette.accent, 0.22));
                clip.focus_ring(row.rect, radius, palette.accent, s);
            } else if row.active {
                let bg = if tokens.dark { 0x26_FFFFFF } else { 0x16_000000 };
                clip.fill_rounded_rect(row.rect, radius, bg);
            } else if is_hover {
                clip.fill_rounded_rect(row.rect, radius, with_alpha(tokens.primary, 0.07));
            }

            if row.has_children
                && let Some(cv) = row.chevron_rect
            {
                let g = if row.collapsed {
                    NoteGlyph::ChevronRight
                } else {
                    NoteGlyph::ChevronDown
                };
                self.blit_glyph(&mut clip, g, cv.center_x(), cv.center_y(), (9.0 * s).round() as u32, tokens.muted);
            }

            let glyph = match row.selection {
                SidebarSelection::System(SystemView::AllNotes) => NoteGlyph::AllNotes,
                SidebarSelection::System(SystemView::QuickNotes) => NoteGlyph::QuickNote,
                SidebarSelection::System(SystemView::RecentlyDeleted) => NoteGlyph::Trash,
                SidebarSelection::System(SystemView::AttachmentsBrowser) => NoteGlyph::Paperclip,
                SidebarSelection::SmartFolder(_) => NoteGlyph::Tag,
                _ => NoteGlyph::Folder,
            };
            let icon_color = palette.accent;
            let icon_x = row.rect.x + if row.has_children { (20.0 * s).round() } else { (14.0 * s).round() };
            self.blit_glyph(
                &mut clip,
                glyph,
                icon_x,
                row.rect.center_y(),
                (15.0 * s).round() as u32,
                icon_color,
            );

            let count_str = row.count.to_string();
            let count_w = self.text.measure_width(&count_str, FontFace::Regular, (12.0 * s).round());
            let label_left = if row.has_children { (32.0 * s).round() } else { (28.0 * s).round() };
            let label_r = RectF::new(
                row.rect.x + label_left,
                row.rect.y,
                (row.rect.width - (label_left + 10.0 * s).round() - count_w).max(20.0),
                row.rect.height,
            );
            self.text.draw_text_in_rect(
                &mut clip,
                &row.label,
                label_r,
                if row.active { FontFace::Semibold } else { FontFace::Regular },
                (13.0 * s).round(),
                tokens.primary,
            );
            let count_r = RectF::new(row.rect.right() - count_w - (10.0 * s).round(), row.rect.y, count_w + 4.0, row.rect.height);
            self.text.draw_text_right(
                &mut clip,
                &count_str,
                count_r,
                FontFace::Regular,
                (12.0 * s).round(),
                tokens.muted,
            );

            if view.keyboard_focus == Some(&Hit::SidebarItem(row.selection.clone())) {
                clip.focus_ring(row.rect, radius, with_alpha(palette.accent, 0.8), s);
            }
        }

        // Tags chip cloud (ref. image 4).
        if let Some(first_chip) = layout.tag_chips.first() {
            let hdr = RectF::new(
                first_chip.rect.x + (4.0 * s).round(),
                first_chip.rect.y - (17.0 * s).round(),
                layout.sidebar_rect.width - (24.0 * s).round(),
                (14.0 * s).round(),
            );
            self.text.draw_text_in_rect(
                &mut clip,
                view.strings.sidebar_tags,
                hdr,
                FontFace::Semibold,
                (11.0 * s).round(),
                tokens.muted,
            );
        }
        for chip in &layout.tag_chips {
            let hit = Hit::TagChip(chip.tag.clone().unwrap_or_default());
            let hovered = view.hovered == Some(&hit);
            let bg = if chip.active {
                palette.selection_row
            } else if hovered {
                if tokens.dark { 0x33_FFFFFF } else { 0x1A_000000 }
            } else if tokens.dark {
                0x1A_FFFFFF
            } else {
                0x0F_000000
            };
            let fg = if chip.active {
                palette.selection_row_ink
            } else {
                tokens.primary
            };
            clip.fill_rounded_rect(chip.rect, chip.rect.height * 0.5, bg);
            self.text.draw_text_centered(
                &mut clip,
                &chip.label,
                chip.rect,
                FontFace::Regular,
                (11.5 * s).round(),
                fg,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_list_header(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &NotesView<'_>,
        tokens: &ThemeTokens,
        palette: NotesPalette,
        glass: shell_core::GlassProfile,
        s: f32,
    ) {
        self.text.draw_text_in_rect(
            canvas,
            view.folder_title,
            layout.list_title_rect,
            FontFace::Bold,
            (14.5 * s).round(),
            tokens.primary,
        );
        let count_text = if view.note_count == 1 {
            fill(view.strings.note_count_one, &[&view.note_count])
        } else {
            fill(view.strings.note_count_many, &[&view.note_count])
        };
        self.text.draw_text_in_rect(
            canvas,
            &count_text,
            layout.list_count_rect,
            FontFace::Regular,
            (11.0 * s).round(),
            tokens.muted,
        );
        self.draw_circle_tool(
            canvas,
            layout.list_more_btn,
            NoteGlyph::More,
            Hit::ListMore,
            true,
            view,
            glass,
            tokens,
            s,
        );

        let sort_label = match view.sort_by {
            SortBy::DateEdited => view.strings.sort_date_edited,
            SortBy::DateCreated => view.strings.sort_date_created,
            SortBy::Title => view.strings.sort_title,
        };
        let sort_text = format!("{} {}", view.strings.sort_by, sort_label);
        if view.hovered == Some(&Hit::SortToggle) {
            canvas.fill_rounded_rect(
                layout.sort_pill_rect,
                (6.0 * s).round(),
                with_alpha(tokens.primary, 0.06),
            );
        }
        let sort_tw = self
            .text
            .measure_width(&sort_text, FontFace::Regular, (11.5 * s).round())
            .min(layout.sort_pill_rect.width - (18.0 * s).round());
        self.text.draw_text_in_rect(
            canvas,
            &sort_text,
            RectF::new(
                layout.sort_pill_rect.x + (4.0 * s).round(),
                layout.sort_pill_rect.y,
                sort_tw + 4.0,
                layout.sort_pill_rect.height,
            ),
            FontFace::Regular,
            (11.5 * s).round(),
            tokens.secondary,
        );
        self.blit_glyph(
            canvas,
            NoteGlyph::ChevronDown,
            layout.sort_pill_rect.x + sort_tw + (14.0 * s).round(),
            layout.sort_pill_rect.center_y(),
            (9.0 * s).round() as u32,
            tokens.secondary,
        );

        // Quick-filter chips beneath Sort when Search is expanded.
        for (kind, rect, label, active) in &layout.quick_filter_chips {
            let over = view.hovered == Some(&Hit::QuickFilterChip(*kind));
            let bg = if *active {
                palette.selection_row
            } else if over {
                with_alpha(tokens.primary, 0.12)
            } else {
                with_alpha(tokens.primary, 0.06)
            };
            let fg = if *active {
                palette.selection_row_ink
            } else {
                tokens.secondary
            };
            canvas.fill_rounded_rect(*rect, rect.height * 0.5, bg);
            self.text.draw_text_centered(
                canvas,
                label,
                *rect,
                FontFace::Regular,
                (10.5 * s).round(),
                fg,
            );
        }

        // Recently Deleted retention notice + Empty Trash button.
        if let (Some(banner), Some(btn)) = (layout.trash_banner_rect, layout.empty_trash_btn) {
            canvas.fill_rounded_rect(banner, (8.0 * s).round(), with_alpha(tokens.destructive, 0.10));
            let txt_r = RectF::new(banner.x + (10.0 * s).round(), banner.y, (btn.x - banner.x - 16.0 * s).max(20.0), banner.height);
            self.text.draw_text_in_rect(
                canvas,
                view.strings.empty_trash_notice,
                txt_r,
                FontFace::Regular,
                (10.5 * s).round(),
                tokens.secondary,
            );
            let over = view.hovered == Some(&Hit::EmptyTrash);
            canvas.fill_rounded_rect(
                btn,
                (6.0 * s).round(),
                with_alpha(tokens.destructive, if over { 0.25 } else { 0.16 }),
            );
            self.text.draw_text_centered(
                canvas,
                view.strings.action_empty_trash,
                btn,
                FontFace::Semibold,
                (10.5 * s).round(),
                tokens.destructive,
            );
        }

        let sep_y = layout.list_viewport.y - (2.0 * s).round();
        let sep_w = if view.view_mode == ViewMode::Gallery {
            layout.editor_rect.right() - layout.list_rect.x - (24.0 * s).round()
        } else {
            layout.list_rect.width - (24.0 * s).round()
        };
        canvas.fill_rect(
            RectF::new(layout.list_rect.x + (12.0 * s).round(), sep_y, sep_w.max(40.0), s.round().max(1.0)),
            tokens.separator,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_list_pane(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &NotesView<'_>,
        tokens: &ThemeTokens,
        palette: NotesPalette,
        glass: shell_core::GlassProfile,
        s: f32,
    ) {
        self.draw_list_header(canvas, layout, view, tokens, palette, glass, s);

        // Empty list state.
        let mut clip = canvas.with_clip(ClipRect::from_rect_f(layout.list_viewport));
        if layout.list_entries.is_empty() {
            let empty_msg = if !view.search.is_empty() {
                view.strings.search_no_results
            } else {
                view.strings.empty_no_notes
            };
            self.text.draw_text_centered(
                &mut clip,
                empty_msg,
                layout.list_viewport,
                FontFace::Semibold,
                (13.5 * s).round(),
                tokens.muted,
            );
            return;
        }

        let card_r = (10.0 * s).round();
        let show_folder_badge = matches!(
            view.active_sidebar,
            SidebarSelection::System(SystemView::AllNotes | SystemView::QuickNotes)
        );
        let mut prev_was_selected = false;

        for entry in &layout.list_entries {
            match entry {
                ListEntryLayout::Header { label, rect, .. } => {
                    if rect.bottom() >= layout.list_viewport.y - 8.0 && rect.y <= layout.list_viewport.bottom() + 8.0 {
                        self.text.draw_text_in_rect(
                            &mut clip,
                            label,
                            *rect,
                            FontFace::Bold,
                            (12.5 * s).round(),
                            tokens.primary,
                        );
                    }
                    prev_was_selected = false;
                }
                ListEntryLayout::Note {
                    note_id,
                    rect,
                    selected,
                } => {
                    if rect.bottom() < layout.list_viewport.y - 8.0 || rect.y > layout.list_viewport.bottom() + 8.0 {
                        prev_was_selected = *selected;
                        continue;
                    }
                    let Some(note) = view.notes.iter().find(|n| n.id == *note_id) else {
                        continue;
                    };
                    let hit = Hit::NoteRow(*note_id);
                    let hovered = view.hovered == Some(&hit);
                    if *selected {
                        let bg = if view.list_focused {
                            palette.selection_row
                        } else {
                            tokens.row_selected_unfocused
                        };
                        clip.fill_rounded_rect(*rect, card_r, bg);
                    } else if hovered {
                        clip.fill_rounded_rect(*rect, card_r, with_alpha(tokens.primary, 0.06));
                    } else if !prev_was_selected {
                        // Subtle hairline separating consecutive unselected rows.
                        clip.fill_rect(
                            RectF::new(
                                rect.x + (14.0 * s).round(),
                                rect.y - (2.0 * s).round(),
                                rect.width - (28.0 * s).round(),
                                s.round().max(1.0),
                            ),
                            with_alpha(tokens.separator, 0.65),
                        );
                    }

                    let active_ink = if *selected && view.list_focused {
                        palette.selection_row_ink
                    } else {
                        tokens.primary
                    };
                    let sub_ink = if *selected && view.list_focused {
                        with_alpha(palette.selection_row_ink, 0.80)
                    } else {
                        tokens.secondary
                    };
                    let meta_ink = if *selected && view.list_focused {
                        with_alpha(palette.selection_row_ink, 0.72)
                    } else {
                        tokens.muted
                    };

                    let pad_x = (14.0 * s).round();
                    let thumb_bmp = if !note.locked {
                        view.note_thumbs.get(&note.id)
                    } else {
                        None
                    };
                    let right_reserve = if thumb_bmp.is_some() {
                        (54.0 * s).round()
                    } else {
                        0.0
                    };
                    if let Some(bmp) = thumb_bmp {
                        let side = (44.0 * s).round();
                        let tr = RectF::new(
                            rect.right() - pad_x - side,
                            rect.y + ((rect.height - side) * 0.5).round(),
                            side,
                            side,
                        );
                        clip.blit_bitmap_rounded(bmp, tr, (7.0 * s).round(), 1.0);
                        clip.stroke_rounded_rect_specular(
                            tr,
                            (7.0 * s).round(),
                            if tokens.dark { 0x26_FFFFFF } else { 0x1A_000000 },
                            if tokens.dark { 0x26_FFFFFF } else { 0x1A_000000 },
                        );
                    }
                    let title = if note.title.trim().is_empty() {
                        view.strings.untitled_note
                    } else {
                        &note.title
                    };
                    let mut tx = rect.x + pad_x;
                    if note.pinned {
                        self.blit_glyph(
                            &mut clip,
                            NoteGlyph::Pin,
                            tx + (5.0 * s).round(),
                            rect.y + (20.0 * s).round(),
                            (11.0 * s).round() as u32,
                            if *selected && view.list_focused { active_ink } else { palette.accent },
                        );
                        tx += (14.0 * s).round();
                    }
                    if note.locked {
                        self.blit_glyph(
                            &mut clip,
                            NoteGlyph::Lock,
                            tx + (5.0 * s).round(),
                            rect.y + (20.0 * s).round(),
                            (11.0 * s).round() as u32,
                            sub_ink,
                        );
                        tx += (14.0 * s).round();
                    }

                    self.text.draw_text_in_rect(
                        &mut clip,
                        title,
                        RectF::new(tx, rect.y + (10.0 * s).round(), (rect.right() - pad_x - right_reserve - tx).max(20.0), (19.0 * s).round()),
                        FontFace::Bold,
                        (13.0 * s).round(),
                        active_ink,
                    );

                    let date_str = (view.format_time_fn)(note.modified_at);
                    let snippet = note.visible_snippet();
                    let body_text = if note.locked {
                        view.strings.locked_note_title.to_string()
                    } else if snippet.is_empty() {
                        view.strings.no_additional_text.to_string()
                    } else {
                        snippet
                    };
                    let dw = self.text.measure_width(&date_str, FontFace::Regular, (11.5 * s).round());
                    self.text.draw_text_in_rect(
                        &mut clip,
                        &date_str,
                        RectF::new(rect.x + pad_x, rect.y + (30.0 * s).round(), dw + 4.0, (17.0 * s).round()),
                        FontFace::Regular,
                        (11.5 * s).round(),
                        active_ink,
                    );
                    self.text.draw_text_in_rect(
                        &mut clip,
                        &body_text,
                        RectF::new(
                            rect.x + pad_x + dw + (8.0 * s).round(),
                            rect.y + (30.0 * s).round(),
                            (rect.width - pad_x * 2.0 - right_reserve - dw - (8.0 * s).round()).max(16.0),
                            (17.0 * s).round(),
                        ),
                        FontFace::Regular,
                        (11.5 * s).round(),
                        sub_ink,
                    );

                    if show_folder_badge {
                        let folder_name = note
                            .folder_id
                            .and_then(|fid| view.folders.iter().find(|f| f.id == fid))
                            .map_or(view.strings.sidebar_notes_default, |f| f.name.as_str());
                        self.blit_glyph(
                            &mut clip,
                            NoteGlyph::Folder,
                            rect.x + pad_x + (5.0 * s).round(),
                            rect.y + (56.0 * s).round(),
                            (10.0 * s).round() as u32,
                            meta_ink,
                        );
                        self.text.draw_text_in_rect(
                            &mut clip,
                            folder_name,
                            RectF::new(
                                rect.x + pad_x + (15.0 * s).round(),
                                rect.y + (48.0 * s).round(),
                                (rect.width - pad_x * 2.0 - (15.0 * s).round()).max(20.0),
                                (16.0 * s).round(),
                            ),
                            FontFace::Regular,
                            (11.0 * s).round(),
                            meta_ink,
                        );
                    }

                    prev_was_selected = *selected;
                }
            }
        }

        let max_scroll = (layout.list_content_h - layout.list_viewport.height).max(0.0);
        draw_overlay_scrollbar(
            &mut clip,
            layout.list_viewport,
            view.list_scroll,
            max_scroll,
            view.scrollbar_alpha_list,
            false,
            tokens,
            s,
        );
    }

    fn draw_editor_toolbar(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &NotesView<'_>,
        tokens: &ThemeTokens,
        glass: shell_core::GlassProfile,
        s: f32,
    ) {
        // `< >` Back / Forward history pill.
        draw_nav_pill(
            canvas,
            &mut self.toolbar_icons,
            layout.nav_capsule,
            layout.nav_back_btn,
            layout.nav_forward_btn,
            view.nav,
            glass,
            tokens,
            s,
        );

        // New Note circle button.
        self.draw_circle_tool(
            canvas,
            layout.new_note_btn,
            NoteGlyph::NewNote,
            Hit::NewNote,
            true,
            view,
            glass,
            tokens,
            s,
        );

        let has_note = view.selected_note.is_some();

        // Central formatting capsule.
        if let Some(capsule) = layout.format_capsule {
            let defs = [
                (layout.format_aa_btn, Hit::FormatAa, NoteGlyph::FormatAa, has_note),
                (layout.checklist_btn, Hit::Checklist, NoteGlyph::Checklist, has_note),
                (layout.table_btn, Hit::Table, NoteGlyph::Table, has_note),
                (layout.attach_btn, Hit::Attach, NoteGlyph::Paperclip, has_note),
                (layout.markup_btn, Hit::Markup, NoteGlyph::Markup, has_note),
            ];
            let mut cells = Vec::new();
            let mut glyph_list = Vec::new();
            for (opt_r, hit, glyph, enabled) in defs {
                if let Some(rect) = opt_r {
                    let over = view.hovered == Some(&hit);
                    let held = view.pressed == Some(&hit);
                    cells.push(ToolbarCell {
                        enabled,
                        hover: f32::from(u8::from(over)),
                        press: f32::from(u8::from(held && over)),
                        selected: (hit == Hit::FormatAa && view.format_popover.is_some())
                            || (hit == Hit::Markup && view.markup_active),
                        focused: view.keyboard_focus == Some(&hit),
                        ..ToolbarCell::new(rect, ToolbarIconKind::More)
                    });
                    glyph_list.push((rect, glyph, enabled));
                }
            }
            if !cells.is_empty() {
                draw_toolbar_cells(canvas, capsule, &cells, true, glass, tokens, s);
                for (rect, glyph, enabled) in glyph_list {
                    self.blit_glyph(
                        canvas,
                        glyph,
                        rect.center_x(),
                        rect.center_y(),
                        (16.0 * s).round() as u32,
                        toolbar_ink(tokens, enabled),
                    );
                }
            }
        }

        // Right Share + More capsule.
        if let (Some(capsule), Some(share_r), Some(more_r)) =
            (layout.actions_capsule, layout.share_btn, layout.editor_more_btn)
        {
            let make_cell = |rect: RectF, hit: Hit, enabled: bool| ToolbarCell {
                enabled,
                hover: f32::from(u8::from(view.hovered == Some(&hit))),
                press: f32::from(u8::from(view.pressed == Some(&hit) && view.hovered == Some(&hit))),
                focused: view.keyboard_focus == Some(&hit),
                ..ToolbarCell::new(rect, ToolbarIconKind::More)
            };
            let cells = [
                make_cell(share_r, Hit::Share, has_note),
                make_cell(more_r, Hit::EditorMore, has_note),
            ];
            draw_toolbar_cells(canvas, capsule, &cells, true, glass, tokens, s);
            self.blit_glyph(
                canvas,
                NoteGlyph::Share,
                share_r.center_x(),
                share_r.center_y(),
                (16.0 * s).round() as u32,
                toolbar_ink(tokens, has_note),
            );
            self.blit_glyph(
                canvas,
                NoteGlyph::More,
                more_r.center_x(),
                more_r.center_y(),
                (16.0 * s).round() as u32,
                toolbar_ink(tokens, has_note),
            );
        }

        // Search circle or expanded Liquid Glass search pill (ref. image 2).
        if view.search_expanded {
            let r = layout.search_rect;
            draw_toolbar_glass(canvas, r, r.height * 0.5, glass, tokens, s);
            let look = SearchFieldLook {
                focused: view.search_focused,
                clear_hovered: view.hovered == Some(&Hit::SearchClear),
                clear_pressed: view.pressed == Some(&Hit::SearchClear),
                dimmed: false,
            };
            let _ = search_field_contents(
                canvas,
                &mut self.text,
                &mut self.toolbar_icons,
                r,
                view.search,
                view.strings.search_placeholder,
                look,
                tokens,
                s,
            );
        } else {
            self.draw_circle_tool(
                canvas,
                layout.search_rect,
                NoteGlyph::Search,
                Hit::Search,
                true,
                view,
                glass,
                tokens,
                s,
            );
        }
    }

    fn draw_editor_body(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &NotesView<'_>,
        tokens: &ThemeTokens,
        palette: NotesPalette,
        s: f32,
    ) {
        let Some(note) = view.selected_note else {
            self.text.draw_text_centered(
                canvas,
                view.strings.empty_no_selection,
                layout.editor_viewport,
                FontFace::Regular,
                (14.0 * s).round(),
                tokens.muted,
            );
            return;
        };

        if note.locked {
            self.text.draw_text_centered(
                canvas,
                view.strings.locked_note_title,
                layout.editor_viewport,
                FontFace::Semibold,
                (15.0 * s).round(),
                tokens.secondary,
            );
            return;
        }

        self.text.draw_text_centered(
            canvas,
            view.timestamp_label,
            layout.timestamp_rect,
            FontFace::Regular,
            (11.5 * s).round(),
            tokens.muted,
        );

        if let Some(doc) = view.editor_doc {
            draw_doc(
                canvas,
                &mut self.text,
                doc,
                view.doc_layout,
                layout.editor_viewport,
                view.editor_scroll,
                view.editor_selection,
                view.editor_show_caret,
                view.find_matches,
                view.active_match,
                view.hover_heading_idx,
                view.active_table_cell,
                view.math_mode,
                view.math_results,
                view.thumbs,
                view.drawing_bitmaps,
                DrawingOverlayCtx {
                    active_block_idx: view.markup_block_idx,
                    active_stroke: view.active_stroke,
                    active_shape: view.active_shape,
                    lasso_poly: view.lasso_poly,
                    selected_ids: view.selected_stroke_ids,
                },
                AudioRenderCtx {
                    playing_block_id: view.audio_playing_block_id,
                    progress: view.audio_progress,
                    current_ms: view.audio_current_ms,
                    speed: view.audio_speed,
                    transcript_note: view.strings.audio_transcript_unavailable,
                    export_label: view.strings.audio_export_wav,
                },
                view.note_title_fn,
                palette,
                tokens,
                s,
            );
        }

        let max_scroll = (view.doc_layout.content_height - layout.editor_viewport.height + (48.0 * s)).max(0.0);
        let mut clip = canvas.with_clip(ClipRect::from_rect_f(layout.editor_viewport));
        draw_overlay_scrollbar(
            &mut clip,
            layout.editor_viewport,
            view.editor_scroll,
            max_scroll,
            view.scrollbar_alpha_editor,
            false,
            tokens,
            s,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_circle_tool(
        &mut self,
        canvas: &mut Canvas<'_>,
        rect: RectF,
        glyph: NoteGlyph,
        hit: Hit,
        enabled: bool,
        view: &NotesView<'_>,
        glass: shell_core::GlassProfile,
        tokens: &ThemeTokens,
        s: f32,
    ) {
        let over = view.hovered == Some(&hit);
        let held = view.pressed == Some(&hit);
        let cell = ToolbarCell {
            enabled,
            hover: f32::from(u8::from(over)),
            press: f32::from(u8::from(held && over)),
            focused: view.keyboard_focus == Some(&hit),
            ..ToolbarCell::new(rect, ToolbarIconKind::More)
        };
        draw_toolbar_cells(canvas, rect, &[cell], false, glass, tokens, s);
        self.blit_glyph(
            canvas,
            glyph,
            rect.center_x(),
            rect.center_y(),
            (16.0 * s).round() as u32,
            toolbar_ink(tokens, enabled),
        );
    }
}
