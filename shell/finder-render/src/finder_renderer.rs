//! Region-clipped macOS Tahoe Finder compositor (`FinderRenderer`).

use std::fmt::Write as _;
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;

use finder_core::{
    BatchRenameField, BatchRenameMode, BatchRenamePosition, DriveConnectionState, DropTarget,
    FileEntry, FinderLocation, FinderModel, LocalDateTime, PickerError, PickerMode, QuickLookContent,
    SidebarIconKind, SortColumn, SortOrder, TagColor, ViewMode, format_bytes_short, format_file_size,
    format_macos_date, format_status_bar,
};
use finder_ui::{
    DirtyRegion, FinderController, FinderFocus, FinderHitTarget, InspectorActionKind, PickerFooterLayout,
    Slide, StripDeed,
};
use mako_chrome::{ChromeClipRect, TrafficLightRasterCache, render_traffic_lights_animated};
use mako_ui::color::{adaptive_veil, blend_straight, with_alpha};
use mako_ui::geom::pill_overlap;
use mako_ui::icons::ToolbarIconAtlas;
use mako_ui::tokens::{ThemeTokens, Typography};
use mako_ui::widgets::button::{ButtonLook, ButtonVariant, draw_button};
use mako_ui::widgets::chrome::{NavButton, NavState, draw_nav_pill};
use mako_ui::widgets::scrollbar::{draw_overlay_scrollbar, draw_overlay_scrollbar_horizontal};
use mako_ui::widgets::segmented::{
    Segment, draw_segmented,
};
use mako_ui::widgets::sidebar::SidebarPills;
use mako_ui::widgets::text_field::{FieldStyle, TextField, TextInputLook, draw_text_input};
use mako_ui::widgets::toolbar::{
    SegmentFace, ToolbarCell, ToolbarMetrics, ToolbarSegment, draw_toolbar_glass, draw_toolbar_group,
    draw_toolbar_segmented,
};
use shell_core::i18n::{fill, finder_strings};
use shell_core::{IconBitmap, MovedPixels, ScreenRect};
use shell_ports::SystemFonts;
use shell_ui::RectF;

use crate::chrome::draw_sidebar;
use crate::icons::{FileIconVariant, MacIconAtlas, ToolbarIconKind};
use crate::primitives::{Canvas, ClipRect};
use crate::quick_look::{draw_film_frame, draw_media_preview, draw_text_preview};
use crate::text::{FontFace, TextEngine};

/// What *Show Item Info* says of a file: how many items a folder has, how large a file is.
fn item_info(model: &FinderModel, entry: &FileEntry) -> String {
    if let Some(free) = entry.drive_free_bytes {
        return fill(finder_strings().available_space, &[&format_bytes_short(free)]);
    }
    if !entry.is_dir {
        return format_file_size(entry.size_bytes, false);
    }
    match model.measured.get(&entry.path).map(|folder| folder.items) {
        Some(1) => finder_strings().one_item.to_string(),
        Some(items) => fill(finder_strings().items, &[&items]),
        None => String::new(),
    }
}

/// Read-only external data passed into `FinderRenderer::render` on each paint.
pub struct FinderRenderContext<'a> {
    pub controller: &'a FinderController,
    pub os_icons: &'a HashMap<String, IconBitmap>,
    pub now_local: LocalDateTime,
    /// When `true`, leaves the floating sidebar chrome and toolbar translucent (`alpha < 255`)
    /// so Windows DirectComposition Tidal Glass (`HostBackdrop`) blurs live content behind them.
    pub glass_backdrop: bool,
    /// The film that plays, if one does.
    pub film: Option<&'a PlayingFilm>,
}

/// A film that plays in the place of its still picture.
#[derive(Debug)]
pub struct PlayingFilm {
    pub path: PathBuf,
    /// Where: the same file may be on show elsewhere too, and there it is still.
    pub rect: RectF,
    /// It fills `rect` as it is, rather than be the picture of a file.
    pub is_large: bool,
    /// The frame it is at, once there is one.
    pub picture: Option<IconBitmap>,
}

impl PlayingFilm {
    /// The frame to show for `entry` at `rect`, when this is the film that plays there.
    fn picture_at(&self, entry: &FileEntry, rect: RectF) -> Option<&IconBitmap> {
        (self.rect == rect && self.path == entry.path).then_some(self.picture.as_ref()?)
    }
}

/// The bytes of ready-made icons kept at most: what a full window shows, and some more.
const SCALED_ICONS_MAX_BYTES: usize = 16 * 1024 * 1024;

/// An icon or thumbnail at the size it is drawn, so that scrolling only copies it.
struct ScaledIcon {
    /// Which bitmap it was made of: a new one for the same file makes it again.
    source: (usize, u32, u32, u32, u32),
    bitmap: IconBitmap,
}

/// What a drawing changed in the frame: first some pixels went elsewhere, then the rects were drawn.
#[derive(Debug, Default)]
pub struct Painted {
    pub moved: Vec<MovedPixels>,
    pub rects: Vec<ScreenRect>,
}

/// Adds `text` as `FileEntry`'s cache keys have it, without a string of its own.
fn push_lowercase(key: &mut String, text: &str) {
    key.extend(text.chars().map(|ch| ch.to_ascii_lowercase()));
}

/// Stateful CPU renderer holding cached TrueType glyphs and procedural SDF icon atlases.
pub struct FinderRenderer {
    pub text: TextEngine,
    pub icons: MacIconAtlas,
    pub toolbar_icons: ToolbarIconAtlas,
    pub traffic_cache: TrafficLightRasterCache,
    /// By the key the bitmap has in `os_icons`; a file may be seen at two sizes at once.
    scaled_icons: HashMap<String, Vec<ScaledIcon>>,
    scaled_icons_bytes: usize,
    key_buf: String,
}

impl Default for FinderRenderer {
    fn default() -> Self {
        Self::new(&SystemFonts::default())
    }
}

impl FinderRenderer {
    pub fn new(fonts: &SystemFonts) -> Self {
        Self {
            text: TextEngine::from_system_fonts(fonts),
            icons: MacIconAtlas::new(),
            toolbar_icons: ToolbarIconAtlas::new(),
            traffic_cache: TrafficLightRasterCache::new(),
            scaled_icons: HashMap::new(),
            scaled_icons_bytes: 0,
            key_buf: String::with_capacity(128),
        }
    }

    /// Draws `bmp`, which `os_icons` has under `self.key_buf`, on whole pixels.
    fn blit_cached_bitmap(&mut self, canvas: &mut Canvas<'_>, bmp: &IconBitmap, rect: RectF) {
        if !bmp.is_valid() || rect.width <= 0.0 || rect.height <= 0.0 || !canvas.is_visible(rect) {
            return;
        }
        let (width, height) = (rect.width.round().max(1.0), rect.height.round().max(1.0));
        let rect = RectF::new(rect.x.round(), rect.y.round(), width, height);
        let (width, height) = (width as u32, height as u32);
        if bmp.width == width && bmp.height == height {
            canvas.blit_bitmap(bmp, rect, 1.0);
            return;
        }
        let pixels = &bmp.bgra_premul;
        let source = (
            pixels.as_ptr() as usize,
            bmp.width,
            bmp.height,
            pixels[pixels.len() / 2],
            pixels[pixels.len() / 3],
        );
        let is_same = |icon: &ScaledIcon| {
            icon.source == source && icon.bitmap.width == width && icon.bitmap.height == height
        };
        if let Some(icon) =
            self.scaled_icons.get(&self.key_buf).and_then(|sizes| sizes.iter().find(|i| is_same(i)))
        {
            canvas.blit_bitmap(&icon.bitmap, rect, 1.0);
            return;
        }
        let bitmap = mako_ui::canvas::downscale_bitmap_exact(bmp, width, height);
        canvas.blit_bitmap(&bitmap, rect, 1.0);
        let bytes_of = |bitmap: &IconBitmap| bitmap.bgra_premul.len() * 4;
        if self.scaled_icons_bytes + bytes_of(&bitmap) > SCALED_ICONS_MAX_BYTES {
            self.scaled_icons.clear();
            self.scaled_icons_bytes = 0;
        }
        self.scaled_icons_bytes += bytes_of(&bitmap);
        let sizes = self.scaled_icons.entry(self.key_buf.clone()).or_default();
        sizes.retain(|icon| {
            let is_current = icon.source == source;
            if !is_current {
                self.scaled_icons_bytes -= bytes_of(&icon.bitmap);
            }
            is_current
        });
        sizes.push(ScaledIcon { source, bitmap });
    }

    fn tokens_for(model: &finder_core::FinderModel) -> ThemeTokens {
        let dark = model.theme.mode == finder_core::FinderThemeMode::Dark;
        let base = ThemeTokens::new(dark);
        match model.appearance.accent {
            shell_core::AccentColor::Multicolor => base,
            accent => base.with_accent(accent.rgb()),
        }
    }

    /// [`Self::paint`], and where any pixel is another one after it.
    pub fn render(
        &mut self,
        ctx: &FinderRenderContext<'_>,
        dirty: DirtyRegion,
        width: usize,
        height: usize,
        dst_bgra: &mut [u32],
    ) -> Vec<ScreenRect> {
        let Painted { moved, mut rects } = self.paint(ctx, dirty, width, height, dst_bgra);
        rects.extend(moved.iter().map(|moved| moved.area));
        rects
    }

    /// Draws the `dirty` regions over the last frame, which `dst_bgra` still has.
    pub fn paint(
        &mut self,
        ctx: &FinderRenderContext<'_>,
        dirty: DirtyRegion,
        width: usize,
        height: usize,
        dst_bgra: &mut [u32],
    ) -> Painted {
        let mut painted = Painted::default();
        let total = match width.checked_mul(height) {
            Some(n) if n > 0 && dst_bgra.len() >= n => n,
            _ => return painted,
        };
        if dirty.is_empty() {
            return painted;
        }

        let ctrl = ctx.controller;
        let layout = &ctrl.layout;
        let model = &ctrl.model;
        let theme = &model.theme;
        let s = layout.scale;
        self.icons.ensure_scale(s);

        // Nothing lies over Quick Look but these, so a frame of its film goes over the last one.
        let is_covered = model.go_to_folder.is_some()
            || model.batch_rename.is_some()
            || model.drag.as_ref().is_some_and(|d| d.active);
        if dirty == DirtyRegion::FILM && !is_covered {
            let mut canvas = Canvas::new(&mut dst_bgra[..total], width, height);
            if let Some(film) = Self::render_quick_look_film(&mut canvas, ctx) {
                push_clip_rect(&mut painted.rects, ClipRect::from_rect_f(film).intersect(canvas.clip));
                return painted;
            }
        }

        // Quick Look, Go to Folder, Batch Rename, or active Drag overlays require a clean full pass.
        let effective_dirty = if model.quick_look.is_some()
            || is_covered
            || dirty == DirtyRegion::FULL
        {
            DirtyRegion::FULL
        } else {
            dirty
        };

        let Painted { moved, rects: present_rects } = &mut painted;
        let mut canvas = Canvas::new(&mut dst_bgra[..total], width, height);

        if effective_dirty == DirtyRegion::FULL {
            let right_pane = RectF::new(
                layout.sidebar_rect.right(),
                0.0,
                (width as f32 - layout.sidebar_rect.right()).max(0.0),
                height as f32,
            );
            if ctx.glass_backdrop {
                canvas.clear_rect(RectF::new(0.0, 0.0, width as f32, height as f32));
                canvas.fill_rect(right_pane, theme.content_bg);
            } else {
                canvas.fill_rect(RectF::new(0.0, 0.0, width as f32, height as f32), theme.window_bg);
            }
            self.render_sidebar(&mut canvas, ctx);
            self.render_toolbar(&mut canvas, ctx);
            // Its shadow ends where the files begin, as it does when only they are drawn.
            canvas.fill_rect(layout.main_rect, theme.content_bg);
            self.render_content(&mut canvas, ctx);
            self.render_path_bar(&mut canvas, ctx);
            if let Some(footer) = layout.picker_footer {
                self.render_picker_footer(&mut canvas, ctx, footer);
            } else {
                self.render_status_bar(&mut canvas, ctx);
            }
            if model.quick_look.is_some() {
                self.render_quick_look(&mut canvas, ctx);
            }
            if model.go_to_folder.is_some() {
                self.render_go_to_folder(&mut canvas, ctx);
            }
            if model.batch_rename.is_some() {
                self.render_batch_rename(&mut canvas, ctx);
            }
            if let Some(ref drag) = model.drag
                && drag.active
                && !drag.from_outside
            {
                self.render_drag_ghost(&mut canvas, drag, s, theme);
            }
            present_rects.push(ScreenRect::new(0, 0, width as i32, height as i32));
            return painted;
        }

        // With no sidebar the window's buttons are the toolbar's.
        let effective_dirty = if layout.sidebar_rect.width <= 0.0
            && (effective_dirty.contains(DirtyRegion::SIDEBAR)
                || effective_dirty.contains(DirtyRegion::TRAFFIC_LIGHTS))
        {
            effective_dirty
                .without(DirtyRegion::SIDEBAR.union(DirtyRegion::TRAFFIC_LIGHTS))
                .union(DirtyRegion::TOOLBAR)
        } else {
            effective_dirty
        };
        if effective_dirty.contains(DirtyRegion::SIDEBAR) {
            let r = layout.sidebar_rect;
            let clip = ClipRect::from_rect_f(r).intersect(canvas.clip);
            let mut sub = canvas.with_clip(clip);
            self.render_sidebar(&mut sub, ctx);
            push_clip_rect(present_rects, clip);
        } else if effective_dirty.contains(DirtyRegion::TRAFFIC_LIGHTS) {
            let pad = (5.0 * s).ceil();
            let grp = layout.traffic_lights.group_rect;
            let r = RectF::new(
                (grp.x - pad).max(0.0),
                (grp.y - pad).max(0.0),
                grp.width + pad * 2.0,
                grp.height + pad * 2.0,
            );
            let clip = ClipRect::from_rect_f(r).intersect(canvas.clip);
            if !clip.is_empty() {
                let tokens = Self::tokens_for(model);
                let sidebar_fill = if ctx.glass_backdrop {
                    let panel = adaptive_veil(tokens.panel, tokens.dark, model.backdrop_luma);
                    let t = ((grp.center_y() - layout.sidebar_rect.y)
                        / layout.sidebar_rect.height.max(1.0))
                    .clamp(0.0, 1.0);
                    let sheen = (1.0 - t).powi(2) * tokens.panel_sheen;
                    blend_straight(panel, 0xFF_FFFFFF, sheen)
                } else {
                    tokens.sidebar
                };
                let premul_bg = mako_ui::straight_to_premul(sidebar_fill);
                let sub = canvas.with_clip(clip);
                for y in clip.y0..clip.y1 {
                    let row = (y as usize) * sub.width;
                    sub.pixels[row + clip.x0 as usize..row + clip.x1 as usize].fill(premul_bg);
                }
                let tl_clip = ChromeClipRect {
                    x0: clip.x0,
                    y0: clip.y0,
                    x1: clip.x1,
                    y1: clip.y1,
                };
                let anim_snap = ctrl.chrome_anim.snapshot();
                render_traffic_lights_animated(
                    sub.pixels,
                    sub.width,
                    sub.height,
                    tl_clip,
                    &layout.traffic_lights,
                    &ctrl.chrome,
                    &anim_snap,
                    &theme.traffic_lights,
                    &mut self.traffic_cache,
                );
                push_clip_rect(present_rects, clip);
            }
        }

        if effective_dirty.contains(DirtyRegion::TOOLBAR) {
            let top_h = match (&layout.strip, layout.tab_bar_rect) {
                (Some(strip), _) => strip.rect.bottom(),
                (None, Some(tabs)) => tabs.bottom() + 2.0 * s,
                (None, None) => layout.toolbar.rect.bottom(),
            };
            let r = RectF::new(layout.toolbar.rect.x, 0.0, layout.toolbar.rect.width, top_h);
            let clip = ClipRect::from_rect_f(r).intersect(canvas.clip);
            let mut sub = canvas.with_clip(clip);
            sub.fill_rect(r, theme.content_bg);
            self.render_toolbar(&mut sub, ctx);
            push_clip_rect(present_rects, clip);
        }

        if effective_dirty.contains(DirtyRegion::CONTENT) {
            let r = layout.main_rect;
            let whole = ClipRect::from_rect_f(r).intersect(canvas.clip);
            let repaint = ctrl.taken_repaint();
            // What comes from outside the window is not in the last frame.
            let has_them = |slide: &Slide| {
                let area = ClipRect::from_rect_f(slide.area);
                area.intersect(whole) == area
            };
            let mut parts = vec![whole];
            if !repaint.is_all() && repaint.slides().iter().all(has_them) {
                for &Slide { area, dx, dy } in repaint.slides() {
                    let area = ClipRect::from_rect_f(area);
                    canvas.slide(area, dx, dy);
                    let area = ScreenRect::new(area.x0, area.y0, area.x1 - area.x0, area.y1 - area.y0);
                    moved.push(MovedPixels { area, dx, dy });
                }
                parts.clear();
                parts.extend(repaint.parts().iter().map(|&part| ClipRect::from_rect_f(part).intersect(whole)));
            }
            for clip in parts.into_iter().filter(|clip| !clip.is_empty()) {
                let mut sub = canvas.with_clip(clip);
                sub.fill_rect(r, theme.content_bg);
                self.render_content(&mut sub, ctx);
                push_clip_rect(present_rects, clip);
            }
        }

        if effective_dirty.contains(DirtyRegion::PATH_BAR)
            && let Some(r) = layout.path_bar_rect
        {
            let clip = ClipRect::from_rect_f(r).intersect(canvas.clip);
            let mut sub = canvas.with_clip(clip);
            sub.fill_rect(r, theme.content_bg);
            self.render_path_bar(&mut sub, ctx);
            push_clip_rect(present_rects, clip);
        }

        if effective_dirty.contains(DirtyRegion::STATUS) {
            if let Some(footer) = layout.picker_footer {
                let r = footer.rect;
                let clip = ClipRect::from_rect_f(r).intersect(canvas.clip);
                let mut sub = canvas.with_clip(clip);
                sub.fill_rect(r, theme.content_bg);
                self.render_picker_footer(&mut sub, ctx, footer);
                push_clip_rect(present_rects, clip);
            } else {
                let r = layout.status_bar_rect;
                let clip = ClipRect::from_rect_f(r).intersect(canvas.clip);
                let mut sub = canvas.with_clip(clip);
                sub.fill_rect(r, theme.content_bg);
                self.render_status_bar(&mut sub, ctx);
                push_clip_rect(present_rects, clip);
            }
        }

        painted
    }

    fn draw_window_buttons(&mut self, canvas: &mut Canvas<'_>, ctrl: &FinderController) {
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
            &ctrl.layout.traffic_lights,
            &ctrl.chrome,
            &ctrl.chrome_anim.snapshot(),
            &ctrl.model.theme.traffic_lights,
            &mut self.traffic_cache,
        );
    }

    fn render_sidebar(&mut self, canvas: &mut Canvas<'_>, ctx: &FinderRenderContext<'_>) {
        let ctrl = ctx.controller;
        let layout = &ctrl.layout;
        let model = &ctrl.model;
        let theme = &model.theme;
        let tokens = Self::tokens_for(model);
        let s = layout.scale;
        if layout.sidebar_rect.width <= 0.0 {
            return;
        }

        draw_sidebar(
            canvas,
            layout.sidebar_rect,
            s,
            &tokens,
            ctx.glass_backdrop.then_some(model.backdrop_luma),
        );

        self.draw_window_buttons(canvas, ctrl);

        // Scrollable Sidebar Sections with Golden Gate gliding selection & hover pills
        let active_loc = &model.active_tab().location;
        let drag_target = model.drag.as_ref().and_then(|d| d.drop_target.as_ref());
        let mut sb_canvas = canvas.with_clip(ClipRect::from_rect_f(layout.sidebar_scroll_viewport));

        let row_radius = (8.0 * s).round();
        let motion = ctrl.sidebar_motion();
        let selection_y = motion.selection_y.or_else(|| {
            layout.sidebar_sections.iter().find_map(|sec_layout| {
                let section = model.sidebar_sections.get(sec_layout.section_idx)?;
                sec_layout.items.iter().find_map(|item_layout| {
                    let item = section.items.get(item_layout.item_idx)?;
                    (item.location == *active_loc).then_some(item_layout.rect.center_y())
                })
            })
        });
        if let Some(model_rect) = layout
            .sidebar_sections
            .iter()
            .find_map(|sec| sec.items.first().map(|it| it.rect))
        {
            let pills = SidebarPills {
                selection: theme.sidebar_selected_bg,
                hover: theme.sidebar_item_hover_bg,
                radius: row_radius,
            };
            // The mark of the folder on show goes with its section as that folds.
            let is_on_show = |sec: &&finder_ui::layout::SidebarSectionLayout| {
                let items = model.sidebar_sections.get(sec.section_idx).map(|section| &section.items);
                items.is_some_and(|items| items.iter().any(|item| item.location == *active_loc))
            };
            let seen = layout.sidebar_sections.iter().find(is_on_show).and_then(|sec| sec.seen);
            let mut pill_canvas =
                sb_canvas.with_clip(ClipRect::from_rect_f(seen.unwrap_or(layout.sidebar_scroll_viewport)));
            pills.draw(&mut pill_canvas, model_rect, &motion, selection_y);
        }

        let header_px = (11.0 * s).round();
        let item_px = (13.0 * s).round();
        let icon_sz = (19.0 * s).round() as u32;

        for sec_layout in &layout.sidebar_sections {
            let Some(section) = model.sidebar_sections.get(sec_layout.section_idx) else {
                continue;
            };
            if !section.title.is_empty()
                && sec_layout.title_rect.bottom() >= layout.sidebar_scroll_viewport.y
                && sec_layout.title_rect.y <= layout.sidebar_scroll_viewport.bottom()
            {
                self.text.draw_text_in_rect(
                    &mut sb_canvas,
                    &section.title,
                    sec_layout.title_rect,
                    FontFace::Semibold,
                    header_px,
                    theme.sidebar_section_text,
                );
                // The arrow is there when it says something: under the pointer, or folded.
                let is_folded = model.section_open(section.key) < 0.5;
                if is_folded || ctrl.hovered == FinderHitTarget::SidebarSection(sec_layout.section_idx) {
                    let kind = if is_folded { ToolbarIconKind::ChevronRight } else { ToolbarIconKind::ChevronDown };
                    let (side, row) = ((18.0 * s).round(), sec_layout.title_rect);
                    let place = RectF::new(sec_layout.title_row.right() - side, row.y, side, row.height);
                    let size = (10.0 * s).round() as u32;
                    self.draw_toolbar_icon(&mut sb_canvas, kind, place, size, theme.sidebar_section_text);
                }
            }

            let seen = sec_layout.seen.unwrap_or(layout.sidebar_scroll_viewport);
            let mut sb_canvas = sb_canvas.with_clip(ClipRect::from_rect_f(seen));
            for item_layout in &sec_layout.items {
                if item_layout.rect.bottom() < layout.sidebar_scroll_viewport.y
                    || item_layout.rect.y > layout.sidebar_scroll_viewport.bottom()
                {
                    continue;
                }
                let Some(item) = section.items.get(item_layout.item_idx) else {
                    continue;
                };
                let is_drop = matches!(
                    drag_target,
                    Some(DropTarget::SidebarItem { section_idx, item_idx, .. })
                    if *section_idx == item_layout.section_idx && *item_idx == item_layout.item_idx
                );
                let covered = selection_y.map_or(0.0, |y| {
                    pill_overlap(
                        item_layout.rect.y,
                        item_layout.rect.height,
                        y,
                        item_layout.rect.height * 0.5,
                    )
                });

                let focused_sidebar =
                    model.window_focused && ctrl.focused_sidebar_item() == Some((item_layout.section_idx, item_layout.item_idx));
                if focused_sidebar {
                    sb_canvas.focus_ring(item_layout.rect, row_radius, with_alpha(tokens.blue, 0.78), s);
                }
                if is_drop {
                    sb_canvas.fill_rounded_rect(item_layout.rect, row_radius, theme.drop_target_fill);
                    sb_canvas.stroke_rounded_rect_specular(
                        item_layout.rect,
                        row_radius,
                        theme.drop_target_ring,
                        theme.drop_target_ring,
                    );
                }

                // The row of the folder on screen is in the accent colour, name and icon.
                let row_color =
                    blend_straight(theme.sidebar_item_text, theme.sidebar_selected_text, covered);
                let icon_cx = item_layout.rect.x + (19.5 * s).round();
                let icon_cy = item_layout.rect.center_y();
                match item.icon {
                    SidebarIconKind::TagDot(color) => {
                        sb_canvas.fill_circle(icon_cx, icon_cy, 6.0 * s, color.argb());
                    }
                    other => {
                        let mask = self.icons.sidebar_mask(other, icon_sz);
                        let mask_side = mask.len().isqrt();
                        let ix = (icon_cx - mask_side as f32 * 0.5).round() as i32;
                        let iy = (icon_cy - mask_side as f32 * 0.5).round() as i32;
                        sb_canvas.blit_alpha_mask(mask, mask_side, mask_side, ix, iy, row_color);
                    }
                }

                let drive_state = item
                    .location
                    .as_dir_path()
                    .and_then(|p| model.drive_state_for_path(p));
                let has_status_dot = matches!(
                    drive_state,
                    Some(DriveConnectionState::Connecting | DriveConnectionState::Failed(_))
                );
                let right_badge_pad = if has_status_dot { 20.0 * s } else { 8.0 * s };
                let eject_w = item_layout.eject.map_or(0.0, |eject| item_layout.rect.right() - eject.x);

                let text_x = item_layout.rect.x + (36.0 * s).round();
                let text_rect = RectF::new(
                    text_x,
                    item_layout.rect.y,
                    (item_layout.rect.right() - text_x - right_badge_pad - eject_w).max(20.0),
                    item_layout.rect.height,
                );
                self.text.draw_text_in_rect(
                    &mut sb_canvas,
                    &item.label,
                    text_rect,
                    FontFace::Regular,
                    item_px,
                    row_color,
                );

                if let Some(eject) = item_layout.eject {
                    let hit = FinderHitTarget::SidebarEject {
                        section_idx: item_layout.section_idx,
                        item_idx: item_layout.item_idx,
                    };
                    let root = item.location.as_dir_path();
                    let leaving = root.is_some_and(|root| model.ejecting.iter().any(|disk| disk == root));
                    let (over, held) = (ctrl.hovered == hit, ctrl.pressed == hit);
                    if over && !leaving {
                        let fill = with_alpha(tokens.primary, if held { 0.18 } else { 0.10 });
                        sb_canvas.fill_rounded_rect(eject, eject.height * 0.5, fill);
                    }
                    let strength = if leaving { 0.3 } else if over { 1.0 } else { 0.62 };
                    let mask = self.icons.sidebar_mask(SidebarIconKind::Eject, (12.0 * s).round() as u32);
                    let side = mask.len().isqrt();
                    let x = (eject.x + (eject.width - side as f32) * 0.5).round() as i32;
                    let y = (eject.y + (eject.height - side as f32) * 0.5).round() as i32;
                    sb_canvas.blit_alpha_mask(mask, side, side, x, y, with_alpha(row_color, strength));
                }

                if let Some(state) = drive_state {
                    let dot_x = item_layout.rect.right() - eject_w - (11.0 * s).round();
                    let dot_y = item_layout.rect.center_y();
                    match state {
                        DriveConnectionState::Connecting => {
                            let pulse = 0.45 + 0.55 * (0.5 + 0.5 * ctrl.spinner_phase.sin());
                            let a = ((pulse * 255.0).round() as u32).min(255);
                            sb_canvas.fill_circle(
                                dot_x,
                                dot_y,
                                (3.6 * s).round(),
                                (a << 24) | (tokens.blue & 0x00FF_FFFF),
                            );
                        }
                        DriveConnectionState::Failed(_) => {
                            sb_canvas.fill_circle(dot_x, dot_y, (3.6 * s).round(), tokens.destructive);
                        }
                        DriveConnectionState::Ready => {}
                    }
                }
            }
        }

        draw_overlay_scrollbar(
            &mut sb_canvas,
            layout.sidebar_scroll_viewport,
            ctrl.sidebar_scroll.offset(),
            ctrl.sidebar_scroll.max_offset,
            ctrl.sidebar_scroll.scrollbar_alpha,
            false,
            &tokens,
            s,
        );
    }

    fn render_toolbar(&mut self, canvas: &mut Canvas<'_>, ctx: &FinderRenderContext<'_>) {
        let ctrl = ctx.controller;
        let layout = &ctrl.layout;
        let model = &ctrl.model;
        let theme = &model.theme;
        let tokens = Self::tokens_for(model);
        let s = layout.scale;
        let tb = &layout.toolbar;
        let tab = model.active_tab();
        if layout.sidebar_rect.width <= 0.0 {
            self.draw_window_buttons(canvas, ctrl);
        }

        // 1. Back / Forward Golden Gate Liquid Glass Pill Capsule (shared with Settings & Calendar)
        let nav_state = NavState {
            can_back: tab.can_go_back(),
            can_forward: tab.can_go_forward(),
            hovered: match ctrl.hovered {
                FinderHitTarget::ToolbarBack => Some(NavButton::Back),
                FinderHitTarget::ToolbarForward => Some(NavButton::Forward),
                _ => None,
            },
            pressed: match ctrl.pressed {
                FinderHitTarget::ToolbarBack => Some(NavButton::Back),
                FinderHitTarget::ToolbarForward => Some(NavButton::Forward),
                _ => None,
            },
            focused: if model.window_focused {
                match ctrl.focus {
                    FinderFocus::ToolbarBack => Some(NavButton::Back),
                    FinderFocus::ToolbarForward => Some(NavButton::Forward),
                    _ => None,
                }
            } else {
                None
            },
        };
        draw_nav_pill(
            canvas,
            &mut self.toolbar_icons,
            tb.nav_pill,
            tb.back_btn,
            tb.forward_btn,
            nav_state,
            model.appearance.glass,
            &tokens,
            s,
        );

        // 2. Directory title, as macOS 27 sets it beside the `< >` capsule.
        let title = tab.title();
        self.text.draw_text_in_rect(
            canvas,
            &title,
            tb.title_rect,
            FontFace::Semibold,
            (ToolbarMetrics::TITLE * s).round(),
            tokens.primary,
        );

        // 3. View switcher (Icons | List | Columns | Gallery): the toolbar's segmented control.
        let segment = |rect: RectF, icon: ToolbarIconKind, hit: FinderHitTarget, focus: FinderFocus| {
            ToolbarSegment {
                rect,
                face: SegmentFace::Icon(icon),
                hover: f32::from(u8::from(ctrl.hovered == hit)),
                focused: model.window_focused && ctrl.focus == focus,
                dimmed: false,
            }
        };
        let view_segments = [
            segment(
                tb.view_icons_btn,
                ToolbarIconKind::ViewIcons,
                FinderHitTarget::ToolbarViewIcons,
                FinderFocus::ToolbarViewIcons,
            ),
            segment(
                tb.view_list_btn,
                ToolbarIconKind::ViewList,
                FinderHitTarget::ToolbarViewList,
                FinderFocus::ToolbarViewList,
            ),
            segment(
                tb.view_columns_btn,
                ToolbarIconKind::ViewColumns,
                FinderHitTarget::ToolbarViewColumns,
                FinderFocus::ToolbarViewColumns,
            ),
            segment(
                tb.view_gallery_btn,
                ToolbarIconKind::ViewGallery,
                FinderHitTarget::ToolbarViewGallery,
                FinderFocus::ToolbarViewGallery,
            ),
        ];
        let selected_view = match model.config.view_mode {
            ViewMode::Icons => 0,
            ViewMode::List => 1,
            ViewMode::Columns => 2,
            ViewMode::Gallery => 3,
        };
        draw_toolbar_segmented(
            canvas,
            &mut self.toolbar_icons,
            None,
            tb.view_track,
            &view_segments,
            Some(selected_view),
            ctrl.view_glide.motion(),
            model.appearance.glass,
            &tokens,
            s,
        );

        // 4. Share, Tag and More in one capsule.
        let cell = |rect: RectF, icon: ToolbarIconKind, hit: FinderHitTarget, focus: FinderFocus| {
            let over = ctrl.hovered == hit;
            ToolbarCell {
                hover: f32::from(u8::from(over)),
                press: f32::from(u8::from(over && ctrl.pressed == hit)),
                focused: model.window_focused && ctrl.focus == focus,
                ..ToolbarCell::new(rect, icon)
            }
        };
        let actions = [
            cell(
                tb.action_share_btn,
                ToolbarIconKind::Share,
                FinderHitTarget::ToolbarActionShare,
                FinderFocus::ToolbarActionShare,
            ),
            cell(
                tb.action_tag_btn,
                ToolbarIconKind::Tag,
                FinderHitTarget::ToolbarActionTag,
                FinderFocus::ToolbarActionTag,
            ),
            cell(
                tb.action_more_btn,
                ToolbarIconKind::More,
                FinderHitTarget::ToolbarActionMore,
                FinderFocus::ToolbarActionMore,
            ),
        ];
        draw_toolbar_group(
            canvas,
            &mut self.toolbar_icons,
            tb.action_pill,
            &actions,
            false,
            model.appearance.glass,
            &tokens,
            s,
        );

        // 5. Search: a circle that opens into a field.
        let expanded = tb.search_pill.width > tb.search_pill.height + 12.0;
        if expanded {
            let search_r = tb.search_pill.height * 0.5;
            draw_toolbar_glass(canvas, tb.search_pill, search_r, model.appearance.glass, &tokens, s);
            if tab.search_active || (model.window_focused && ctrl.focus == FinderFocus::ToolbarSearch) {
                canvas.focus_ring(tb.search_pill, search_r, with_alpha(tokens.blue, 0.75), s);
            }
        } else {
            let search = [cell(
                tb.search_pill,
                ToolbarIconKind::Search,
                FinderHitTarget::ToolbarSearch,
                FinderFocus::ToolbarSearch,
            )];
            draw_toolbar_group(
                canvas,
                &mut self.toolbar_icons,
                tb.search_pill,
                &search,
                false,
                model.appearance.glass,
                &tokens,
                s,
            );
        }
        if expanded {
            let mag_rect = RectF::new(tb.search_pill.x + 6.0 * s, tb.search_pill.y, 22.0 * s, tb.search_pill.height);
            self.draw_toolbar_icon(canvas, ToolbarIconKind::Search, mag_rect, (13.0 * s).round() as u32, theme.text_secondary);

            let input_rect = RectF::new(
                mag_rect.right(),
                tb.search_pill.y,
                (tb.search_clear_btn.x - mag_rect.right() - 2.0 * s).max(20.0),
                tb.search_pill.height,
            );
            let style = FieldStyle {
                face: FontFace::Regular,
                size_px: (12.5 * s).round(),
                text: theme.text_primary,
                placeholder: theme.text_muted,
                selection: theme.input_selection_bg,
                caret: theme.text_primary,
            };
            tab.search_query.draw(
                &mut self.text,
                canvas,
                input_rect,
                &style,
                tab.search_active && model.window_focused,
                finder_strings().search,
            );
            if !tab.search_query.is_empty() || tab.search_active {
                self.draw_toolbar_icon(
                    canvas,
                    ToolbarIconKind::CloseSmall,
                    tb.search_clear_btn,
                    (10.0 * s).round() as u32,
                    theme.text_secondary,
                );
            }
        }

        // 6. Optional Tab Strip
        if let Some(tb_rect) = layout.tab_bar_rect {
            canvas.fill_rounded_rect(tb_rect, 7.0 * s, theme.tab_bar_bg);
            for tab_l in &layout.tabs {
                let is_active = tab_l.tab_idx == model.active_tab;
                let bg = if is_active {
                    theme.tab_active_bg
                } else if ctrl.hovered == FinderHitTarget::TabItem(tab_l.tab_idx) {
                    theme.row_hover_bg
                } else {
                    theme.tab_inactive_bg
                };
                if (bg >> 24) > 0 {
                    canvas.fill_rounded_rect(tab_l.rect, 6.0 * s, bg);
                }
                if let Some(t) = model.tabs.get(tab_l.tab_idx) {
                    let label_rect = RectF::new(
                        tab_l.close_btn.right() + 4.0 * s,
                        tab_l.rect.y,
                        (tab_l.rect.width - 28.0 * s).max(16.0),
                        tab_l.rect.height,
                    );
                    self.text.draw_text_centered(
                        canvas,
                        &t.title(),
                        label_rect,
                        if is_active { FontFace::Semibold } else { FontFace::Regular },
                        (12.0 * s).round(),
                        if is_active { theme.text_primary } else { theme.text_secondary },
                    );
                }
                self.draw_toolbar_icon(
                    canvas,
                    ToolbarIconKind::CloseSmall,
                    tab_l.close_btn,
                    (9.0 * s).round() as u32,
                    theme.text_muted,
                );
            }
            if let Some(plus) = layout.new_tab_btn {
                self.draw_toolbar_icon(
                    canvas,
                    ToolbarIconKind::PlusSmall,
                    plus,
                    (11.0 * s).round() as u32,
                    theme.text_secondary,
                );
            }
        }

        if let Some(strip) = &layout.strip {
            let size = (13.0 * s).round();
            if strip.title_rect.width > 0.0 {
                let (title, rect) = (&strip.title, strip.title_rect);
                self.text.draw_text_in_rect(canvas, title, rect, FontFace::Semibold, size, theme.text_primary);
            }
            for button in &strip.buttons {
                let target = FinderHitTarget::StripButton(button.deed);
                let hovered = ctrl.hovered == target;
                draw_button(
                    canvas,
                    &mut self.text,
                    button.rect,
                    &button.label,
                    if button.chosen { ButtonVariant::Primary } else { ButtonVariant::Secondary },
                    ButtonLook {
                        hovered,
                        pressed: ctrl.pressed == target && hovered,
                        focused: false,
                        disabled: button.deed == StripDeed::EmptyTrash && model.active_tab().visible_len() == 0,
                    },
                    model.appearance.glass,
                    &Self::tokens_for(model),
                    s,
                );
            }
        }
    }

    /// What is said where there is nothing.
    fn nothing_here(model: &FinderModel) -> &'static str {
        let (tab, t) = (model.active_tab(), finder_strings());
        if matches!(tab.location, FinderLocation::Search { .. }) || !tab.search_query.is_empty() {
            t.no_matches
        } else if tab.location == FinderLocation::Trash {
            t.trash_is_empty
        } else {
            t.empty_folder
        }
    }

    fn render_content(&mut self, canvas: &mut Canvas<'_>, ctx: &FinderRenderContext<'_>) {
        let ctrl = ctx.controller;
        let model = &ctrl.model;

        match model.config.view_mode {
            ViewMode::List => self.render_list_view(canvas, ctx),
            ViewMode::Icons => self.render_icon_view(canvas, ctx),
            ViewMode::Columns => self.render_miller_view(canvas, ctx),
            ViewMode::Gallery => self.render_gallery_view(canvas, ctx),
        }

        if ctrl.layout.preview_inspector.as_ref().is_some_and(|panel| canvas.is_visible(panel.rect)) {
            self.render_preview_inspector(canvas, ctx);
        }

        // What is dragged goes to the folder on show.
        if matches!(model.drag.as_ref().and_then(|drag| drag.drop_target.as_ref()), Some(DropTarget::Here { .. })) {
            let (s, ring) = (ctrl.layout.scale, model.theme.drop_target_ring);
            let around = inset(ctrl.layout.content_viewport, 3.0 * s);
            canvas.stroke_rounded_rect_specular(around, 9.0 * s, ring, ring);
        }

        // Rubber-band marquee selection rectangle
        if let Some(marquee) = ctrl.marquee_rect {
            let mut sub = canvas.with_clip(ClipRect::from_rect_f(ctrl.layout.content_viewport));
            sub.fill_rect(marquee, model.theme.marquee_fill);
            sub.stroke_rounded_rect_specular(
                marquee,
                2.0,
                model.theme.marquee_border,
                model.theme.marquee_border,
            );
        }
    }

    fn render_list_view(&mut self, canvas: &mut Canvas<'_>, ctx: &FinderRenderContext<'_>) {
        let ctrl = ctx.controller;
        let layout = &ctrl.layout;
        let model = &ctrl.model;
        let theme = &model.theme;
        let s = layout.scale;
        let tab = model.active_tab();

        // 1. Sticky Table Header (`Name`, `Size`, `Kind`, `Date Modified` / `Date Added`)
        let (active_sort_col, active_sort_order) = model.active_sort();
        let hdr_font = (11.0 * s).round();
        for (idx, col_l) in layout.list_columns.iter().enumerate() {
            let col = &col_l.column;
            let label = col.label();
            let right_align = *col == SortColumn::Size;
            let pad = (8.0 * s).round();
            let is_sorted = active_sort_col == *col;
            let chev_pad = if is_sorted { 14.0 * s } else { 0.0 };
            let text_r = RectF::new(
                col_l.rect.x + pad,
                col_l.rect.y,
                (col_l.rect.width - pad * 2.0 - chev_pad).max(12.0),
                col_l.rect.height,
            );
            let (face, txt_col) = if is_sorted {
                (FontFace::Semibold, theme.text_primary)
            } else {
                (FontFace::Regular, theme.header_text)
            };
            if right_align {
                self.text.draw_text_right(canvas, label, text_r, face, hdr_font, txt_col);
            } else {
                self.text.draw_text_in_rect(canvas, label, text_r, face, hdr_font, txt_col);
            }
            if is_sorted {
                let chev = if active_sort_order == SortOrder::Asc {
                    ToolbarIconKind::ChevronUp
                } else {
                    ToolbarIconKind::ChevronDown
                };
                let chev_rect = RectF::new(
                    col_l.rect.right() - 18.0 * s,
                    col_l.rect.y,
                    12.0 * s,
                    col_l.rect.height,
                );
                self.draw_toolbar_icon(canvas, chev, chev_rect, (10.0 * s).round() as u32, theme.header_text);
            }
            // Subtle vertical column divider tick
            if idx + 1 < layout.list_columns.len() {
                canvas.fill_rect(
                    RectF::new(
                        col_l.rect.right(),
                        col_l.rect.y + 6.0 * s,
                        1.0,
                        (col_l.rect.height - 12.0 * s).max(4.0),
                    ),
                    theme.divider_hairline,
                );
            }
        }
        canvas.fill_rect(
            RectF::new(
                layout.list_header_rect.x + 10.0 * s,
                layout.list_header_rect.bottom() - 1.0,
                (layout.list_header_rect.width - 20.0 * s).max(10.0),
                1.0,
            ),
            theme.divider_hairline,
        );

        // 2. Virtualized Rounded Zebra Rows (or Connecting / Error Card)
        let mut vp = canvas.with_clip(ClipRect::from_rect_f(layout.content_viewport));
        if tab.load_error.is_some() || (tab.is_loading && tab.visible_len() == 0) {
            self.render_status_card(&mut vp, ctx);
            return;
        }
        if tab.visible_len() == 0 {
            let msg = Self::nothing_here(model);
            self.text.draw_text_centered(
                &mut vp,
                msg,
                layout.content_viewport,
                FontFace::Regular,
                (13.0 * s).round(),
                theme.text_muted,
            );
            return;
        }

        let zoom = (layout.content_scale / s.max(0.01)).clamp(0.75, 2.0);
        let font_px = (12.5 * s * zoom.clamp(0.85, 1.35) * model.config.text_scale()).round();
        let icon_sz = (18.0 * layout.content_scale)
            .round()
            .clamp((14.0 * s).round(), (layout.row_height - 6.0 * s).max(14.0)) as u32;
        let drag_target = model.drag.as_ref().and_then(|d| d.drop_target.as_ref());

        self.draw_group_headings(&mut vp, ctrl);
        for row_l in &layout.list_rows {
            if !vp.is_visible(inset(row_l.rect, -4.0 * s)) {
                continue;
            }
            let Some(entry) = tab.visible_entry(row_l.visible_idx) else {
                continue;
            };
            let is_selected = tab.selection.is_selected(row_l.visible_idx);
            let is_hovered = ctrl.hovered == FinderHitTarget::ListRow(row_l.visible_idx);
            let is_drop = matches!(
                drag_target,
                Some(DropTarget::EntryFolder { entry_idx, .. }) if *entry_idx == row_l.visible_idx
            );

            // Authentic macOS alternating rounded zebra pill background
            if is_drop {
                vp.fill_rounded_rect(row_l.pill_rect, 6.0 * s, theme.drop_target_fill);
                vp.stroke_rounded_rect_specular(
                    row_l.pill_rect,
                    6.0 * s,
                    theme.drop_target_ring,
                    theme.drop_target_ring,
                );
            } else if is_selected {
                let sel_bg = if model.window_focused {
                    theme.row_selected_focused_bg
                } else {
                    theme.row_selected_unfocused_bg
                };
                vp.fill_rounded_rect(row_l.pill_rect, 6.0 * s, sel_bg);
            } else if layout.place_in_group(row_l.visible_idx) % 2 == 1 {
                vp.fill_rounded_rect(row_l.pill_rect, 6.0 * s, theme.row_alt_bg);
            } else if is_hovered {
                vp.fill_rounded_rect(row_l.pill_rect, 6.0 * s, theme.row_hover_bg);
            }

            let primary_txt = if is_selected && model.window_focused {
                theme.row_selected_text
            } else {
                theme.text_primary
            };
            let secondary_txt = if is_selected && model.window_focused {
                0xDD_FFFFFF
            } else {
                theme.text_secondary
            };

            // Column 0: Icon + Name (or Inline Rename Editor) + Tag Dots
            let col0 = layout.list_columns[0].rect;
            let icon_rect = RectF::new(
                col0.x + (8.0 * s).round(),
                (row_l.pill_rect.center_y() - icon_sz as f32 * 0.5).round(),
                icon_sz as f32,
                icon_sz as f32,
            );
            self.draw_entry_icon(&mut vp, entry, icon_rect, icon_sz, ctx, theme);

            let tag_space = if entry.tags.is_empty() {
                0.0
            } else {
                (entry.tags.len().min(4) as f32) * (10.0 * s) + 6.0 * s
            };
            let name_x = icon_rect.right() + (8.0 * s).round();
            let name_rect = RectF::new(
                name_x,
                row_l.pill_rect.y,
                (col0.right() - name_x - tag_space - 6.0 * s).max(24.0),
                row_l.pill_rect.height,
            );

            if let Some(ref rename) = model.rename
                && rename.entry_index == row_l.visible_idx
                && rename.target_path == entry.path
            {
                let edit_r = RectF::new(
                    name_rect.x - 2.0,
                    row_l.pill_rect.y + 1.0,
                    (name_rect.width + 4.0).max(80.0),
                    (row_l.pill_rect.height - 2.0).max(16.0),
                );
                self.draw_inline_rename_field(&mut vp, edit_r, &rename.field, font_px, theme, s);
            } else {
                self.text.draw_text_in_rect(
                    &mut vp,
                    &entry.name,
                    name_rect,
                    FontFace::Regular,
                    font_px,
                    primary_txt,
                );
            }

            // Inline macOS color tag dots
            if !entry.tags.is_empty() {
                let mut dot_x = col0.right() - 10.0 * s;
                for &tag in entry.tags.iter().take(4).rev() {
                    vp.fill_circle(dot_x, row_l.pill_rect.center_y(), 3.6 * s, tag.argb());
                    dot_x -= 9.5 * s;
                }
            }

            for column in &layout.list_columns[1..] {
                let (cell, pill) = (column.rect, row_l.pill_rect);
                let of = |left: f32, taken: f32, least: f32| {
                    RectF::new(cell.x + left * s, pill.y, (cell.width - taken * s).max(least), pill.height)
                };
                if column.column == SortColumn::Size {
                    let measured = model.measured.get(&entry.path).filter(|_| model.config.calculate_all_sizes);
                    let size = match (entry.drive_total_bytes, measured) {
                        (Some(total), _) => format_bytes_short(total),
                        (None, Some(folder)) => format_bytes_short(folder.bytes),
                        (None, None) => format_file_size(entry.size_bytes, entry.is_dir),
                    };
                    let rect = of(6.0, 14.0, 16.0);
                    self.text.draw_text_right(&mut vp, &size, rect, FontFace::Regular, font_px, secondary_txt);
                    continue;
                }
                let date = |unix_secs| format_macos_date(unix_secs, model.utc_offset_secs, ctx.now_local);
                let (said, rect) = match column.column {
                    SortColumn::Kind => (Cow::Borrowed(entry.kind_label.as_str()), of(8.0, 14.0, 16.0)),
                    SortColumn::DateAdded => (date(entry.added_unix_secs()).into(), of(8.0, 16.0, 20.0)),
                    SortColumn::LastOpened => (date(entry.accessed_unix_secs).into(), of(8.0, 16.0, 20.0)),
                    SortColumn::Tags => {
                        let tags: Vec<&str> = entry.tags.iter().map(|tag| tag.label()).collect();
                        (tags.join(", ").into(), of(8.0, 14.0, 16.0))
                    }
                    _ => (date(entry.modified_unix_secs).into(), of(8.0, 16.0, 20.0)),
                };
                self.text.draw_text_in_rect(&mut vp, &said, rect, FontFace::Regular, font_px, secondary_txt);
            }
        }

        // Authentic macOS 26.7.5 Tahoe Finder: continue alternating rounded zebra pills to the
        // bottom of the list viewport below the last file so short folders never end in a void.
        let total_items = tab.visible_len();
        let row_inset_x = (10.0 * s).round();
        let pill_w = (layout.content_viewport.width - row_inset_x * 2.0 - 8.0 * s).max(80.0);
        let pill_h = (layout.row_height - 2.0).max(16.0);
        // The stripes go on from the last file's, from where it ends.
        let last = total_items - 1;
        let below = layout.span_of(ViewMode::List, last).1;
        let last_place = layout.place_in_group(last);
        let first_filler = last_place + 1;
        let mut filler_idx = first_filler;
        loop {
            let y = layout.content_viewport.y
                + (below + (filler_idx - first_filler) as f32 * layout.row_height)
                - ctrl.content_scroll.offset().round()
                + (2.0 * s).round();
            if y >= layout.content_viewport.bottom() {
                break;
            }
            if y + layout.row_height > layout.content_viewport.y && filler_idx % 2 == 1 {
                let pill_r = RectF::new(layout.content_viewport.x + row_inset_x, y + 1.0, pill_w, pill_h);
                vp.fill_rounded_rect(pill_r, 6.0 * s, theme.row_alt_bg);
            }
            filler_idx += 1;
        }

        // Overlay Scrollbar
        Self::draw_content_scrollbar(&mut vp, ctrl);
    }

    fn render_icon_view(&mut self, canvas: &mut Canvas<'_>, ctx: &FinderRenderContext<'_>) {
        let ctrl = ctx.controller;
        let layout = &ctrl.layout;
        let model = &ctrl.model;
        let theme = &model.theme;
        let s = layout.scale;
        let tab = model.active_tab();

        let mut vp = canvas.with_clip(ClipRect::from_rect_f(layout.content_viewport));
        if tab.load_error.is_some() || (tab.is_loading && tab.visible_len() == 0) {
            self.render_status_card(&mut vp, ctx);
            return;
        }
        if tab.visible_len() == 0 {
            self.text.draw_text_centered(&mut vp, Self::nothing_here(model), layout.content_viewport, FontFace::Regular, (13.0 * s).round(), theme.text_muted);
            return;
        }

        let zoom = (layout.content_scale / s.max(0.01)).clamp(0.75, 2.0);
        let icon_sz = layout.icon_size.round().max(14.0) as u32;
        let font_px = (12.0 * s * zoom.clamp(0.9, 1.15) * model.config.text_scale()).round();
        let drag_target = model.drag.as_ref().and_then(|d| d.drop_target.as_ref());

        self.draw_group_headings(&mut vp, ctrl);
        for cell in &layout.icon_cells {
            if !vp.is_visible(inset(cell.rect, -12.0 * s)) {
                continue;
            }
            let Some(entry) = tab.visible_entry(cell.visible_idx) else {
                continue;
            };
            let is_selected = tab.selection.is_selected(cell.visible_idx);
            let is_hovered = ctrl.hovered == FinderHitTarget::IconCell(cell.visible_idx);
            let is_drop = matches!(
                drag_target,
                Some(DropTarget::EntryFolder { entry_idx, .. }) if *entry_idx == cell.visible_idx
            );

            let card_r = RectF::new(
                cell.icon_rect.x - 8.0 * s,
                cell.icon_rect.y - 6.0 * s,
                cell.icon_rect.width + 16.0 * s,
                cell.icon_rect.height + 12.0 * s,
            );
            if is_drop {
                vp.fill_rounded_rect(card_r, 10.0 * s, theme.drop_target_fill);
                vp.stroke_rounded_rect_specular(card_r, 10.0 * s, theme.drop_target_ring, theme.drop_target_ring);
            } else if is_selected {
                vp.fill_rounded_rect(card_r, 10.0 * s, theme.sidebar_item_active_bg);
            } else if is_hovered {
                vp.fill_rounded_rect(card_r, 10.0 * s, theme.row_hover_bg);
            }

            self.draw_entry_icon(&mut vp, entry, cell.icon_rect, icon_sz, ctx, theme);

            let pill_bg = is_selected.then_some(if model.window_focused {
                theme.row_selected_focused_bg
            } else {
                theme.row_selected_unfocused_bg
            });
            let txt_col = if is_selected && model.window_focused {
                theme.row_selected_text
            } else {
                theme.text_primary
            };
            if let Some(rename) = model
                .rename
                .as_ref()
                .filter(|r| r.target_path == entry.path)
            {
                let edit_h = (22.0 * s).round().max(font_px * 1.5);
                let edit_r = RectF::new(
                    cell.label_rect.x,
                    cell.label_rect.y,
                    cell.label_rect.width.max(72.0 * s),
                    edit_h,
                );
                self.draw_inline_rename_field(&mut vp, edit_r, &rename.field, font_px, theme, s);
            } else if model.config.labels_on_the_right {
                self.draw_label_beside(&mut vp, entry, cell.label_rect, font_px, (txt_col, pill_bg), model, s);
            } else {
                let mut label = cell.label_rect;
                if model.config.show_item_info {
                    let line = (15.0 * s * model.config.text_scale()).round();
                    label.height -= line;
                    let fits = self.text.measure_width(&entry.name, FontFace::Regular, font_px) <= label.width;
                    let lines = if fits { 1.0 } else { 2.0 };
                    let below = label.y + lines * (font_px * 1.28).round();
                    let info = RectF::new(label.x, below, label.width, line);
                    let small = (font_px - s).round();
                    let said = item_info(model, entry);
                    self.text.draw_text_centered(&mut vp, &said, info, FontFace::Regular, small, theme.drop_target_ring);
                }
                self.text.draw_text_two_lines_centered(
                    &mut vp,
                    &entry.name,
                    label,
                    FontFace::Regular,
                    font_px,
                    txt_col,
                    pill_bg,
                );
            }
        }

        Self::draw_content_scrollbar(&mut vp, ctrl);
    }

    /// The chosen file, large, over a row with all of them.
    fn render_gallery_view(&mut self, canvas: &mut Canvas<'_>, ctx: &FinderRenderContext<'_>) {
        let ctrl = ctx.controller;
        let (layout, model) = (&ctrl.layout, &ctrl.model);
        let (theme, s, tab) = (&model.theme, layout.scale, model.active_tab());
        let Some(gallery) = layout.gallery else {
            return;
        };
        let mut vp = canvas.with_clip(ClipRect::from_rect_f(layout.content_viewport));
        if tab.load_error.is_some() || (tab.is_loading && tab.visible_len() == 0) {
            self.render_status_card(&mut vp, ctx);
            return;
        }
        if tab.visible_len() == 0 {
            let (face, size) = (FontFace::Regular, (13.0 * s).round());
            let nothing = Self::nothing_here(model);
            self.text.draw_text_centered(&mut vp, nothing, layout.content_viewport, face, size, theme.text_muted);
            return;
        }

        vp.fill_rect(RectF::new(gallery.strip.x, gallery.strip.y, gallery.strip.width, 1.0), theme.divider_hairline);
        let drop = model.drag.as_ref().and_then(|drag| drag.drop_target.as_ref());
        for cell in &layout.icon_cells {
            if !vp.is_visible(inset(cell.rect, -4.0 * s)) {
                continue;
            }
            let Some(entry) = tab.visible_entry(cell.visible_idx) else {
                continue;
            };
            let around = inset(cell.icon_rect, -4.0 * s);
            let radius = 8.0 * s;
            let is_drop = matches!(
                drop,
                Some(DropTarget::EntryFolder { entry_idx, .. }) if *entry_idx == cell.visible_idx
            );
            if is_drop {
                vp.fill_rounded_rect(around, radius, theme.drop_target_fill);
                vp.stroke_rounded_rect_specular(around, radius, theme.drop_target_ring, theme.drop_target_ring);
            } else if tab.selection.is_selected(cell.visible_idx) {
                vp.fill_rounded_rect(around, radius, theme.sidebar_item_active_bg);
            } else if ctrl.hovered == FinderHitTarget::IconCell(cell.visible_idx) {
                vp.fill_rounded_rect(around, radius, theme.row_hover_bg);
            }
            let size = cell.icon_rect.width.round().max(14.0) as u32;
            self.draw_entry_icon(&mut vp, entry, cell.icon_rect, size, ctx, theme);
        }
        draw_overlay_scrollbar_horizontal(
            &mut vp,
            gallery.strip,
            ctrl.miller_scroll_x.offset(),
            ctrl.miller_scroll_x.max_offset,
            ctrl.miller_scroll_x.scrollbar_alpha,
            false,
            &Self::tokens_for(model),
            s,
        );

        let Some(entry) = tab.active_entry_for_view(ViewMode::Gallery) else {
            return;
        };
        let name_px = (13.0 * s * model.config.text_scale()).round();
        if let Some(rename) = model.rename.as_ref().filter(|rename| rename.target_path == entry.path) {
            let width = (gallery.name.width * 0.6).min(360.0 * s).round();
            let height = (24.0 * s).round();
            let field = RectF::new(
                (gallery.name.center_x() - width * 0.5).round(),
                (gallery.name.center_y() - height * 0.5).round(),
                width,
                height,
            );
            self.draw_inline_rename_field(&mut vp, field, &rename.field, name_px, theme, s);
        } else {
            let room = gallery.name;
            let (face, ink) = (FontFace::Semibold, theme.text_primary);
            self.text.draw_text_centered(&mut vp, &entry.name, room, face, name_px, ink);
        }

        let mut stage = vp.with_clip(ClipRect::from_rect_f(inset(gallery.stage, -12.0 * s)));
        if stage.clip.is_empty() {
            return;
        }
        let shown = model.gallery.as_ref().filter(|shown| shown.entry.path == entry.path);
        match shown.map(|shown| (&shown.content, shown.scroll_y)) {
            Some((QuickLookContent::Image { bitmap, .. }, _)) => {
                let playing = ctx.film.and_then(|film| film.picture_at(entry, gallery.stage));
                draw_media_preview(&mut stage, playing.unwrap_or(bitmap), gallery.stage, false, 0.0, s);
            }
            Some((QuickLookContent::PdfPage { bitmap, .. }, _)) => {
                draw_media_preview(&mut stage, bitmap, gallery.stage, true, 0.0, s);
            }
            Some((QuickLookContent::Text { lines, truncated }, scroll_y)) => {
                draw_text_preview(
                    &mut stage,
                    &mut self.text,
                    gallery.stage,
                    lines,
                    &entry.extension,
                    *truncated,
                    scroll_y,
                    0.85,
                    &Self::tokens_for(model),
                    s,
                );
            }
            _ => {
                let room = gallery.stage.width.min(gallery.stage.height);
                let side = (room * 0.86).min(256.0 * s).round().max(16.0);
                let icon = RectF::new(
                    (gallery.stage.center_x() - side * 0.5).round(),
                    (gallery.stage.center_y() - side * 0.5).round(),
                    side,
                    side,
                );
                self.draw_entry_icon(&mut stage, entry, icon, side as u32, ctx, theme);
            }
        }
    }

    /// The name of a file at the right of its icon, and what it is under it.
    #[allow(clippy::too_many_arguments)]
    fn draw_label_beside(
        &mut self,
        canvas: &mut Canvas<'_>,
        entry: &FileEntry,
        rect: RectF,
        font_px: f32,
        (color, pill): (u32, Option<u32>),
        model: &FinderModel,
        s: f32,
    ) {
        let line = (font_px * 1.5).round();
        let info = model.config.show_item_info.then(|| item_info(model, entry));
        let height = if info.is_some() { line * 2.0 } else { line };
        let mut name = RectF::new(rect.x, (rect.center_y() - height * 0.5).round(), rect.width, line);
        if let Some(pill) = pill {
            let width = self.text.measure_width(&entry.name, FontFace::Regular, font_px).min(rect.width);
            let behind = RectF::new(name.x - 5.0 * s, name.y, width + 10.0 * s, name.height);
            canvas.fill_rounded_rect(behind, 5.0 * s, pill);
        }
        self.text.draw_text_in_rect(canvas, &entry.name, name, FontFace::Regular, font_px, color);
        if let Some(info) = info {
            name.y += line;
            let small = (font_px - s).round();
            self.text.draw_text_in_rect(canvas, &info, name, FontFace::Regular, small, model.theme.drop_target_ring);
        }
    }

    /// The headings of the groups on screen, each under a line but the first.
    fn draw_group_headings(&mut self, canvas: &mut Canvas<'_>, ctrl: &FinderController) {
        let (layout, theme) = (&ctrl.layout, &ctrl.model.theme);
        let s = layout.scale;
        for heading in &layout.group_headings {
            let Some(group) = ctrl.model.active_tab().groups.get(heading.group) else {
                continue;
            };
            let rect = heading.rect;
            let inset = (18.0 * s).round();
            let inside = RectF::new(rect.x + inset, rect.y, (rect.width - inset * 2.0).max(20.0), rect.height);
            if heading.group > 0 {
                canvas.fill_rect(RectF::new(inside.x, rect.y, inside.width, 1.0), theme.divider_hairline);
            }
            let size = (12.5 * s).round();
            self.text.draw_text_in_rect(canvas, &group.title, inside, FontFace::Semibold, size, theme.text_secondary);
        }
    }

    fn render_miller_view(&mut self, canvas: &mut Canvas<'_>, ctx: &FinderRenderContext<'_>) {
        let ctrl = ctx.controller;
        let layout = &ctrl.layout;
        let model = &ctrl.model;
        let theme = &model.theme;
        let tokens = Self::tokens_for(model);
        let s = layout.scale;
        let tab = model.active_tab();

        let mut vp = canvas.with_clip(ClipRect::from_rect_f(layout.content_viewport));
        if tab.load_error.is_some() || (tab.is_loading && tab.visible_len() == 0) {
            self.render_status_card(&mut vp, ctx);
            return;
        }
        let zoom = (layout.content_scale / s.max(0.01)).clamp(0.75, 2.0);
        let font_px = (12.5 * s * zoom.clamp(0.85, 1.35)).round();
        let icon_sz = (17.0 * layout.content_scale)
            .round()
            .clamp((14.0 * s).round(), (layout.miller_row_height - 6.0 * s).max(14.0)) as u32;
        let chev_sz = (10.0 * s).round() as u32;
        let drag_target = model.drag.as_ref().and_then(|d| d.drop_target.as_ref());

        for col_l in &layout.miller_columns {
            if !vp.is_visible(col_l.rect) {
                continue;
            }
            let Some(col) = tab.miller_columns.get(col_l.col_idx) else {
                continue;
            };
            let is_col_focused = col_l.col_idx == tab.active_miller_col && model.window_focused;

            let mut col_canvas = vp.with_clip(ClipRect::from_rect_f(col_l.rect));
            if matches!(drag_target, Some(DropTarget::MillerColumnBackground { col_idx, .. }) if *col_idx == col_l.col_idx) {
                col_canvas.fill_rect(col_l.rect, theme.drop_target_fill);
            }

            if col.is_loading && col.entries.is_empty() {
                self.text.draw_text_centered(&mut col_canvas, finder_strings().loading, col_l.rect, FontFace::Regular, font_px, theme.text_muted);
            } else {
                for row_l in &col_l.rows {
                    if !col_canvas.is_visible(inset(row_l.rect, -4.0 * s)) {
                        continue;
                    }
                    let Some(entry) = col.entries.get(row_l.visible_idx) else {
                        continue;
                    };
                    let is_selected = col.selected_index == Some(row_l.visible_idx);
                    let is_hovered = ctrl.hovered
                        == FinderHitTarget::MillerRow {
                            col_idx: col_l.col_idx,
                            entry_idx: row_l.visible_idx,
                        };
                    let is_drop = matches!(
                        drag_target,
                        Some(DropTarget::MillerFolder { col_idx, entry_idx, .. })
                        if *col_idx == col_l.col_idx && *entry_idx == row_l.visible_idx
                    );

                    if is_drop {
                        col_canvas.fill_rounded_rect(row_l.pill_rect, 6.0 * s, theme.drop_target_fill);
                        col_canvas.stroke_rounded_rect_specular(row_l.pill_rect, 6.0 * s, theme.drop_target_ring, theme.drop_target_ring);
                    } else if is_selected {
                        let bg = if is_col_focused {
                            theme.row_selected_focused_bg
                        } else {
                            theme.row_selected_unfocused_bg
                        };
                        col_canvas.fill_rounded_rect(row_l.pill_rect, 6.0 * s, bg);
                    } else if is_hovered {
                        col_canvas.fill_rounded_rect(row_l.pill_rect, 6.0 * s, theme.row_hover_bg);
                    }

                    let icon_rect = RectF::new(
                        row_l.pill_rect.x + 6.0 * s,
                        (row_l.pill_rect.center_y() - icon_sz as f32 * 0.5).round(),
                        icon_sz as f32,
                        icon_sz as f32,
                    );
                    self.draw_entry_icon(&mut col_canvas, entry, icon_rect, icon_sz, ctx, theme);

                    let right_pad = if entry.is_dir { 20.0 * s } else { 8.0 * s };
                    let text_rect = RectF::new(
                        icon_rect.right() + 7.0 * s,
                        row_l.pill_rect.y,
                        (row_l.pill_rect.right() - icon_rect.right() - 7.0 * s - right_pad).max(16.0),
                        row_l.pill_rect.height,
                    );
                    let txt_col = if is_selected && is_col_focused {
                        theme.row_selected_text
                    } else {
                        theme.text_primary
                    };
                    if let Some(rename) = model
                        .rename
                        .as_ref()
                        .filter(|r| r.target_path == entry.path)
                    {
                        let edit_r = RectF::new(
                            row_l.pill_rect.x + 3.0 * s,
                            row_l.pill_rect.y + 1.0 * s,
                            row_l.pill_rect.width - 6.0 * s,
                            row_l.pill_rect.height - 2.0 * s,
                        );
                        self.draw_inline_rename_field(
                            &mut col_canvas,
                            edit_r,
                            &rename.field,
                            font_px,
                            theme,
                            s,
                        );
                    } else {
                        self.text.draw_text_in_rect(&mut col_canvas, &entry.name, text_rect, FontFace::Regular, font_px, txt_col);
                    }

                    if entry.is_dir {
                        let chev_rect = RectF::new(
                            row_l.pill_rect.right() - 16.0 * s,
                            row_l.pill_rect.y,
                            12.0 * s,
                            row_l.pill_rect.height,
                        );
                        self.draw_toolbar_icon(
                            &mut col_canvas,
                            ToolbarIconKind::ChevronRight,
                            chev_rect,
                            chev_sz,
                            if is_selected && is_col_focused { theme.row_selected_text } else { theme.text_muted },
                        );
                    }
                }
            }

            // Overlay vertical scrollbar for this column
            draw_overlay_scrollbar(
                &mut col_canvas,
                col_l.rect,
                col.scroll.offset(),
                (col_l.content_height - col_l.rect.height).max(0.0),
                col.scroll.scrollbar_alpha,
                ctrl.hovered == FinderHitTarget::MillerScrollbarThumb(col_l.col_idx),
                &tokens,
                s,
            );

            // Right hairline separating Miller columns
            vp.fill_rect(
                RectF::new(col_l.rect.right() - 1.0, col_l.rect.y, 1.0, col_l.rect.height),
                theme.divider_hairline,
            );
        }

        // Right-most File Inspector / Preview Pane
        if let Some(insp) = layout.miller_inspector.filter(|panel| vp.is_visible(panel.rect))
            && let Some(entry) = tab.active_entry_for_view(ViewMode::Columns)
        {
            let mut ic = vp.with_clip(ClipRect::from_rect_f(insp.rect));
            let raw_sz = insp.preview_rect.width.round().max(1.0) as u32;
            let preview_sz = (raw_sz.div_ceil(16) * 16).clamp(48, 256);
            self.draw_entry_icon(
                &mut ic,
                entry,
                insp.preview_rect,
                preview_sz,
                ctx,
                theme,
            );

            let cx = insp.content_rect.x;
            let rw = insp.content_rect.width.max(40.0);
            let mut y = insp.content_rect.y;
            let title_h = (22.0 * s).round();
            let sub_h = (18.0 * s).round();
            self.text.draw_text_centered(
                &mut ic,
                &entry.name,
                RectF::new(cx, y, rw, title_h),
                FontFace::Semibold,
                (14.0 * s).round(),
                theme.text_primary,
            );
            y += title_h;
            let sub_info = format!(
                "{} - {}",
                entry.kind_label,
                format_file_size(entry.size_bytes, entry.is_dir)
            );
            self.text.draw_text_centered(
                &mut ic,
                &sub_info,
                RectF::new(cx, y, rw, sub_h),
                FontFace::Regular,
                (12.0 * s).round(),
                theme.text_secondary,
            );
            y += sub_h + (10.0 * s).round();
            ic.fill_rect(RectF::new(cx, y, rw, 1.0), theme.divider_hairline);
            y += (12.0 * s).round();

            let rows = [
                (finder_strings().kind, entry.kind_label.clone()),
                (finder_strings().size, format_file_size(entry.size_bytes, entry.is_dir)),
                (finder_strings().modified, format_macos_date(entry.modified_unix_secs, model.utc_offset_secs, ctx.now_local)),
                (finder_strings().created, format_macos_date(entry.created_unix_secs, model.utc_offset_secs, ctx.now_local)),
            ];
            let row_h = (20.0 * s).round();
            let row_step = (22.0 * s).round();
            let label_w = (rw * 0.34).round();
            let gap = (8.0 * s).round();
            let val_x = cx + label_w + gap;
            let val_w = (rw - label_w - gap).max(20.0);
            for (k, v) in rows {
                let label_r = RectF::new(cx, y, label_w, row_h);
                let val_r = RectF::new(val_x, y, val_w, row_h);
                self.text.draw_text_in_rect(&mut ic, k, label_r, FontFace::Regular, (11.5 * s).round(), theme.text_muted);
                self.text.draw_text_right(&mut ic, &v, val_r, FontFace::Regular, (11.5 * s).round(), theme.text_secondary);
                y += row_step;
            }
        }

        // Horizontal overlay scrollbar across all columns
        draw_overlay_scrollbar_horizontal(
            &mut vp,
            layout.content_viewport,
            ctrl.miller_scroll_x.offset(),
            ctrl.miller_scroll_x.max_offset,
            ctrl.miller_scroll_x.scrollbar_alpha,
            false,
            &tokens,
            s,
        );
    }

    fn render_preview_inspector(&mut self, canvas: &mut Canvas<'_>, ctx: &FinderRenderContext<'_>) {
        let ctrl = ctx.controller;
        let Some(insp) = ctrl.layout.preview_inspector else {
            return;
        };
        let model = &ctrl.model;
        let theme = &model.theme;
        let tokens = Self::tokens_for(model);
        let s = ctrl.layout.scale;
        let t = finder_strings();
        let tab = model.active_tab();

        // Subtle panel fill + left hairline divider
        canvas.fill_rect(insp.rect, with_alpha(tokens.card, if tokens.dark { 0.45 } else { 0.55 }));
        canvas.fill_rect(
            RectF::new(insp.rect.x, insp.rect.y, 1.0, insp.rect.height),
            theme.divider_hairline,
        );

        let mut ic = canvas.with_clip(ClipRect::from_rect_f(insp.rect));
        let selected = tab.selected_entries();
        if selected.is_empty() {
            self.text.draw_text_centered(
                &mut ic,
                t.preview_no_selection,
                insp.rect,
                FontFace::Regular,
                (12.5 * s).round(),
                theme.text_muted,
            );
            return;
        }

        let pad = (16.0 * s).round();
        let rw = (insp.rect.width - pad * 2.0).max(40.0);

        if selected.len() == 1 {
            let entry = selected[0];
            let raw_sz = insp.preview_rect.width.round().max(1.0) as u32;
            let preview_sz = (raw_sz.div_ceil(16) * 16).clamp(48, 256);
            self.draw_entry_icon(&mut ic, entry, insp.preview_rect, preview_sz, ctx, theme);

            let mut y = insp.preview_rect.bottom() + (12.0 * s).round();
            self.text.draw_text_centered(
                &mut ic,
                &entry.name,
                RectF::new(insp.rect.x + pad, y, rw, (20.0 * s).round()),
                FontFace::Semibold,
                (13.5 * s).round(),
                theme.text_primary,
            );
            y += (20.0 * s).round();
            let disk = model.disk_at(&entry.path);
            let size = entry.drive_total_bytes.map_or_else(
                || format_file_size(entry.size_bytes, entry.is_dir),
                format_bytes_short,
            );
            let sub = format!("{} - {size}", entry.kind_label);
            self.text.draw_text_centered(
                &mut ic,
                &sub,
                RectF::new(insp.rect.x + pad, y, rw, (18.0 * s).round()),
                FontFace::Regular,
                (11.5 * s).round(),
                theme.text_secondary,
            );
            y += (24.0 * s).round();
            ic.fill_rect(RectF::new(insp.rect.x + pad, y, rw, 1.0), theme.divider_hairline);

            // Interactive 7-color tag dots
            self.draw_inspector_tags(&mut ic, ctrl, insp.tag_dots, &entry.tags, &tokens, s);

            // Metadata key-value rows
            let mut my = insp.tag_dots[0].bottom() + (14.0 * s).round();
            let parent_name = entry
                .path
                .parent()
                .map(finder_core::model::directory_display_title)
                .unwrap_or_default();
            let of_the_disk = disk.map(|disk| {
                let bytes = |bytes| if disk.total_bytes > 0 { format_bytes_short(bytes) } else { String::new() };
                [
                    (t.kind, entry.kind_label.clone()),
                    (t.disk_format, disk.format.clone()),
                    (t.capacity, bytes(disk.total_bytes)),
                    (t.disk_available, bytes(disk.free_bytes)),
                    (t.disk_used, bytes(disk.total_bytes.saturating_sub(disk.free_bytes))),
                ]
            });
            let meta_rows = of_the_disk.unwrap_or_else(|| [
                (t.kind, entry.kind_label.clone()),
                (t.size, size),
                (
                    t.modified,
                    format_macos_date(entry.modified_unix_secs, model.utc_offset_secs, ctx.now_local),
                ),
                (
                    t.created,
                    format_macos_date(entry.created_unix_secs, model.utc_offset_secs, ctx.now_local),
                ),
                (t.preview_where, parent_name),
            ]);
            let max_meta_y = insp.action_quick_look.y - (10.0 * s).round();
            for (k, v) in meta_rows.into_iter().filter(|(_, said)| disk.is_none() || !said.is_empty()) {
                if my + (18.0 * s) > max_meta_y {
                    break;
                }
                let row_r = RectF::new(insp.rect.x + pad, my, rw, (18.0 * s).round());
                self.text.draw_text_in_rect(
                    &mut ic,
                    k,
                    row_r,
                    FontFace::Regular,
                    (11.0 * s).round(),
                    theme.text_muted,
                );
                let val_r = RectF::new(
                    insp.rect.x + pad + rw * 0.34,
                    my,
                    rw * 0.66,
                    (18.0 * s).round(),
                );
                self.text.draw_text_right(
                    &mut ic,
                    &v,
                    val_r,
                    FontFace::Regular,
                    (11.0 * s).round(),
                    theme.text_secondary,
                );
                my += (20.0 * s).round();
            }

            // Quick Actions 2x2 grid
            let fourth_label = if entry.is_dir {
                t.inspector_terminal
            } else {
                t.inspector_reveal
            };
            self.draw_inspector_action_buttons(
                &mut ic,
                ctrl,
                insp,
                if ctrl.is_the_trash_on_show() {
                    ctrl.inspector_deeds()
                } else {
                    [
                        (InspectorActionKind::QuickLook, t.inspector_quick_look),
                        (InspectorActionKind::Open, t.inspector_open),
                        (InspectorActionKind::CopyPath, t.inspector_copy_path),
                        (InspectorActionKind::Reveal, fourth_label),
                    ]
                },
                &tokens,
                s,
            );
        } else {
            // Multi-selection Inspector summary
            let first = selected[0];
            let preview_sz = ((insp.preview_rect.width * 0.82).round() as u32).clamp(40, 128);
            let back_r = RectF::new(
                insp.preview_rect.x + (12.0 * s).round(),
                insp.preview_rect.y + (4.0 * s).round(),
                preview_sz as f32,
                preview_sz as f32,
            );
            let front_r = RectF::new(
                insp.preview_rect.x + (4.0 * s).round(),
                insp.preview_rect.y + (12.0 * s).round(),
                preview_sz as f32,
                preview_sz as f32,
            );
            if let Some(second) = selected.get(1) {
                self.draw_entry_icon(&mut ic, second, back_r, preview_sz, ctx, theme);
            }
            self.draw_entry_icon(&mut ic, first, front_r, preview_sz, ctx, theme);

            let total_bytes: u64 = selected
                .iter()
                .filter(|e| !e.is_dir)
                .map(|e| e.size_bytes)
                .sum();
            let count_lbl = fill(t.preview_selected_count, &[&selected.len()]);
            let mut y = insp.preview_rect.bottom() + (12.0 * s).round();
            self.text.draw_text_centered(
                &mut ic,
                &count_lbl,
                RectF::new(insp.rect.x + pad, y, rw, (20.0 * s).round()),
                FontFace::Semibold,
                (13.5 * s).round(),
                theme.text_primary,
            );
            y += (20.0 * s).round();
            let size_lbl = format_bytes_short(total_bytes);
            self.text.draw_text_centered(
                &mut ic,
                &size_lbl,
                RectF::new(insp.rect.x + pad, y, rw, (18.0 * s).round()),
                FontFace::Regular,
                (11.5 * s).round(),
                theme.text_secondary,
            );
            y += (24.0 * s).round();
            ic.fill_rect(RectF::new(insp.rect.x + pad, y, rw, 1.0), theme.divider_hairline);

            let shared_tags: Vec<TagColor> = TagColor::ALL
                .iter()
                .copied()
                .filter(|c| selected.iter().all(|e| e.tags.contains(c)))
                .collect();
            self.draw_inspector_tags(&mut ic, ctrl, insp.tag_dots, &shared_tags, &tokens, s);

            let my = insp.tag_dots[0].bottom() + (14.0 * s).round();
            let row_r = RectF::new(insp.rect.x + pad, my, rw, (18.0 * s).round());
            self.text.draw_text_in_rect(
                &mut ic,
                t.preview_total_size,
                row_r,
                FontFace::Regular,
                (11.0 * s).round(),
                theme.text_muted,
            );
            self.text.draw_text_right(
                &mut ic,
                &size_lbl,
                row_r,
                FontFace::Regular,
                (11.0 * s).round(),
                theme.text_secondary,
            );

            self.draw_inspector_action_buttons(
                &mut ic,
                ctrl,
                insp,
                ctrl.inspector_deeds(),
                &tokens,
                s,
            );
        }
    }

    fn draw_inspector_tags(
        &self,
        canvas: &mut Canvas<'_>,
        ctrl: &FinderController,
        dots: [RectF; 7],
        active_tags: &[TagColor],
        tokens: &ThemeTokens,
        s: f32,
    ) {
        for (i, (&color, &rect)) in TagColor::ALL.iter().zip(&dots).enumerate() {
            let active = active_tags.contains(&color);
            let hovered = ctrl.hovered == FinderHitTarget::InspectorTagDot(i);
            let cx = rect.center_x();
            let cy = rect.center_y();
            let r = (5.8 * s).round();
            if active || hovered {
                let ring_col = if active {
                    tokens.primary
                } else {
                    with_alpha(tokens.primary, 0.45)
                };
                canvas.fill_circle(cx, cy, r + (2.4 * s).round(), with_alpha(ring_col, 0.28));
            }
            canvas.fill_circle(cx, cy, r, color.argb());
            if active {
                canvas.fill_circle(cx, cy, (2.2 * s).round(), 0xFF_FFFFFF);
            }
        }
    }

    fn draw_inspector_action_buttons(
        &mut self,
        canvas: &mut Canvas<'_>,
        ctrl: &FinderController,
        insp: finder_ui::PreviewInspectorLayout,
        buttons: [(InspectorActionKind, &str); 4],
        tokens: &ThemeTokens,
        s: f32,
    ) {
        let rects = [
            insp.action_quick_look,
            insp.action_open,
            insp.action_copy_path,
            insp.action_reveal,
        ];
        for ((kind, label), rect) in buttons.into_iter().zip(rects) {
            let hovered = ctrl.hovered == FinderHitTarget::InspectorAction(kind);
            let pressed = ctrl.pressed == FinderHitTarget::InspectorAction(kind) && hovered;
            draw_button(
                canvas,
                &mut self.text,
                rect,
                label,
                ButtonVariant::Secondary,
                ButtonLook {
                    hovered,
                    pressed,
                    focused: false,
                    disabled: false,
                },
                ctrl.model.appearance.glass,
                tokens,
                s,
            );
        }
    }

    fn render_path_bar(&mut self, canvas: &mut Canvas<'_>, ctx: &FinderRenderContext<'_>) {
        let ctrl = ctx.controller;
        let layout = &ctrl.layout;
        let Some(pb_rect) = layout.path_bar_rect else {
            return;
        };
        let model = &ctrl.model;
        let theme = &model.theme;
        let tokens = Self::tokens_for(model);
        let s = layout.scale;
        let drag_target = model.drag.as_ref().and_then(|d| d.drop_target.as_ref());

        // Top hairline separating content viewport from Path Bar
        canvas.fill_rect(
            RectF::new(
                pb_rect.x + 10.0 * s,
                pb_rect.y,
                (pb_rect.width - 20.0 * s).max(10.0),
                1.0,
            ),
            theme.divider_hairline,
        );

        let mut pb = canvas.with_clip(ClipRect::from_rect_f(pb_rect));
        let font_px = (11.5 * s).round();
        let icon_sz = (12.0 * s).round() as u32;
        let chev_sz = (9.0 * s).round() as u32;
        let chev_w = (14.0 * s).round();

        if layout.path_bar_truncated {
            let ell_rect = RectF::new(
                pb_rect.x + (12.0 * s).round(),
                pb_rect.y,
                (20.0 * s).round(),
                pb_rect.height,
            );
            self.text.draw_text_centered(
                &mut pb,
                "…",
                ell_rect,
                FontFace::Regular,
                font_px,
                theme.text_muted,
            );
            let chev_r = RectF::new(ell_rect.right(), pb_rect.y, chev_w, pb_rect.height);
            self.draw_toolbar_icon(&mut pb, ToolbarIconKind::ChevronRight, chev_r, chev_sz, theme.text_muted);
        }

        for (pos, seg) in layout.path_segments.iter().enumerate() {
            let is_hovered = ctrl.hovered == FinderHitTarget::PathBarSegment(seg.seg_idx);
            let is_pressed =
                ctrl.pressed == FinderHitTarget::PathBarSegment(seg.seg_idx) && is_hovered;
            let is_drop = matches!(
                drag_target,
                Some(DropTarget::PathBarSegment { seg_idx, .. }) if *seg_idx == seg.seg_idx
            );

            let pill_r = (5.0 * s).round();
            if is_drop {
                pb.fill_rounded_rect(seg.rect, pill_r, theme.drop_target_fill);
                pb.stroke_rounded_rect_specular(
                    seg.rect,
                    pill_r,
                    theme.drop_target_ring,
                    theme.drop_target_ring,
                );
            } else if is_pressed {
                pb.fill_rounded_rect(seg.rect, pill_r, with_alpha(tokens.primary, 0.14));
            } else if is_hovered {
                pb.fill_rounded_rect(seg.rect, pill_r, with_alpha(tokens.primary, 0.08));
            }

            // Mini folder / drive icon
            let mask = match seg.icon {
                Some(kind) => self.icons.sidebar_mask(kind, icon_sz),
                None => self.icons.folder_mask(icon_sz),
            };
            let mask_side = mask.len().isqrt();
            let ix = (seg.rect.x + 5.0 * s).round() as i32;
            let iy = (seg.rect.center_y() - mask_side as f32 * 0.5).round() as i32;
            let icon_tint = if seg.is_last || is_hovered || is_drop {
                tokens.blue
            } else {
                theme.text_muted
            };
            pb.blit_alpha_mask(mask, mask_side, mask_side, ix, iy, icon_tint);

            let txt_x = seg.rect.x + (5.0 * s).round() + mask_side as f32 + (4.0 * s).round();
            let txt_r = RectF::new(
                txt_x,
                seg.rect.y,
                (seg.rect.right() - txt_x - 4.0 * s).max(12.0),
                seg.rect.height,
            );
            let face = if seg.is_last {
                FontFace::Semibold
            } else {
                FontFace::Regular
            };
            let txt_col = if seg.is_last || is_hovered || is_drop {
                theme.text_primary
            } else {
                theme.text_secondary
            };
            self.text.draw_text_in_rect(&mut pb, &seg.label, txt_r, face, font_px, txt_col);

            if pos + 1 < layout.path_segments.len() {
                let chev_r = RectF::new(seg.rect.right(), pb_rect.y, chev_w, pb_rect.height);
                self.draw_toolbar_icon(
                    &mut pb,
                    ToolbarIconKind::ChevronRight,
                    chev_r,
                    chev_sz,
                    theme.text_muted,
                );
            }
        }
    }

    fn render_go_to_folder(&mut self, canvas: &mut Canvas<'_>, ctx: &FinderRenderContext<'_>) {
        let ctrl = ctx.controller;
        let Some(ref gtf_layout) = ctrl.layout.go_to_folder else {
            return;
        };
        let Some(ref gtf) = ctrl.model.go_to_folder else {
            return;
        };
        let theme = &ctrl.model.theme;
        let tokens = Self::tokens_for(&ctrl.model);
        let s = ctrl.layout.scale;

        // Soft backdrop scrim
        canvas.fill_rect(
            RectF::new(0.0, 0.0, ctrl.layout.width, ctrl.layout.height),
            theme.quicklook_scrim,
        );

        // Elevated Liquid Glass sheet card
        let radius = (14.0 * s).round();
        canvas.draw_rounded_shadow(
            gtf_layout.sheet_rect,
            radius,
            18.0 * s,
            6.0 * s,
            0x78_000000,
        );
        canvas.fill_rounded_rect(gtf_layout.sheet_rect, radius, theme.quicklook_bg);
        canvas.stroke_rounded_rect_specular(
            gtf_layout.sheet_rect,
            radius,
            theme.quicklook_border,
            theme.sidebar_border_bottom,
        );

        // Title
        self.text.draw_text_in_rect(
            canvas,
            finder_strings().go_to_folder,
            gtf_layout.title_rect,
            FontFace::Semibold,
            (13.5 * s).round(),
            theme.text_primary,
        );

        // Path text field with focus ring + static caret (0% GPU at idle)
        let input_r = (8.0 * s).round();
        canvas.fill_rounded_rect(gtf_layout.input_rect, input_r, tokens.search);
        canvas.focus_ring(gtf_layout.input_rect, input_r, with_alpha(tokens.blue, 0.78), s);
        canvas.stroke_rounded_rect_specular(
            gtf_layout.input_rect,
            input_r,
            tokens.search_rim,
            tokens.search_rim_low,
        );
        let text_pad = (4.0 * s).round();
        let inner_input = RectF::new(
            gtf_layout.input_rect.x + text_pad,
            gtf_layout.input_rect.y,
            (gtf_layout.input_rect.width - text_pad * 2.0).max(20.0),
            gtf_layout.input_rect.height,
        );
        let gtf_style = FieldStyle {
            face: FontFace::Regular,
            size_px: (12.5 * s).round(),
            text: theme.text_primary,
            placeholder: theme.text_muted,
            selection: theme.input_selection_bg,
            caret: tokens.blue,
        };
        gtf.field.draw(
            &mut self.text,
            canvas,
            inner_input,
            &gtf_style,
            true,
            finder_strings().go_to_folder_placeholder,
        );

        // Primary "Go" button
        let go_hovered = ctrl.hovered == FinderHitTarget::GoToFolderGoButton;
        let go_pressed = ctrl.pressed == FinderHitTarget::GoToFolderGoButton && go_hovered;
        draw_button(
            canvas,
            &mut self.text,
            gtf_layout.go_btn,
            finder_strings().go_btn,
            ButtonVariant::Primary,
            ButtonLook {
                hovered: go_hovered,
                pressed: go_pressed,
                focused: false,
                disabled: gtf.text().trim().is_empty(),
            },
            ctrl.model.appearance.glass,
            &tokens,
            s,
        );

        // Optional validation error message
        if let (Some(err_rect), Some(err_msg)) = (gtf_layout.error_rect, gtf.error.as_deref()) {
            self.text.draw_text_in_rect(
                canvas,
                err_msg,
                err_rect,
                FontFace::Regular,
                (11.5 * s).round(),
                tokens.destructive,
            );
        }

        // Live path completion suggestions
        let icon_sz = (13.0 * s).round() as u32;
        for (idx, row_rect) in gtf_layout.suggestion_rows.iter().enumerate() {
            let Some(path) = gtf.suggestions.get(idx) else {
                continue;
            };
            let is_selected = gtf.selected_suggestion == Some(idx);
            let is_hovered = ctrl.hovered == FinderHitTarget::GoToFolderSuggestion(idx);
            let row_r = (6.0 * s).round();
            if is_selected {
                canvas.fill_rounded_rect(*row_rect, row_r, theme.row_selected_focused_bg);
            } else if is_hovered {
                canvas.fill_rounded_rect(*row_rect, row_r, theme.row_hover_bg);
            }

            let mask = self.icons.folder_mask(icon_sz);
            let mask_side = mask.len().isqrt();
            let ix = (row_rect.x + 8.0 * s).round() as i32;
            let iy = (row_rect.center_y() - mask_side as f32 * 0.5).round() as i32;
            let icon_col = if is_selected { 0xFF_FFFFFF } else { tokens.blue };
            canvas.blit_alpha_mask(mask, mask_side, mask_side, ix, iy, icon_col);

            let txt_x = row_rect.x + (8.0 * s).round() + mask_side as f32 + (8.0 * s).round();
            let txt_r = RectF::new(
                txt_x,
                row_rect.y,
                (row_rect.right() - txt_x - 8.0 * s).max(20.0),
                row_rect.height,
            );
            let label = path.to_string_lossy();
            self.text.draw_text_in_rect(
                canvas,
                &label,
                txt_r,
                if is_selected { FontFace::Semibold } else { FontFace::Regular },
                (12.0 * s).round(),
                if is_selected { theme.row_selected_text } else { theme.text_primary },
            );
        }

        // Keyboard hint footer
        self.text.draw_text_in_rect(
            canvas,
            finder_strings().go_to_folder_hint,
            gtf_layout.hint_rect,
            FontFace::Regular,
            (11.0 * s).round(),
            theme.text_muted,
        );
    }

    fn render_batch_rename(&mut self, canvas: &mut Canvas<'_>, ctx: &FinderRenderContext<'_>) {
        let ctrl = ctx.controller;
        let Some(ref br_layout) = ctrl.layout.batch_rename else {
            return;
        };
        let Some(ref br) = ctrl.model.batch_rename else {
            return;
        };
        let theme = &ctrl.model.theme;
        let tokens = Self::tokens_for(&ctrl.model);
        let s = ctrl.layout.scale;
        let t = finder_strings();
        let plan = br.plan();

        // Scrim & elevated Liquid Glass sheet
        canvas.fill_rect(
            RectF::new(0.0, 0.0, ctrl.layout.width, ctrl.layout.height),
            theme.quicklook_scrim,
        );
        let radius = (14.0 * s).round();
        canvas.draw_rounded_shadow(br_layout.sheet_rect, radius, 18.0 * s, 6.0 * s, 0x78_000000);
        canvas.fill_rounded_rect(br_layout.sheet_rect, radius, theme.quicklook_bg);
        canvas.stroke_rounded_rect_specular(
            br_layout.sheet_rect,
            radius,
            theme.quicklook_border,
            theme.sidebar_border_bottom,
        );

        // Title ("Rename N Items")
        let title = fill(t.batch_rename_title, &[&br.entries.len()]);
        self.text.draw_text_in_rect(
            canvas,
            &title,
            br_layout.title_rect,
            FontFace::Semibold,
            (14.0 * s).round(),
            theme.text_primary,
        );

        // Mode segmented control (Replace Text | Add Text | Format)
        let mode_segments = [
            Segment {
                rect: br_layout.mode_replace_btn,
                label: t.batch_mode_replace,
                selected: br.mode == BatchRenameMode::ReplaceText,
                hovered: ctrl.hovered == FinderHitTarget::BatchRenameMode(BatchRenameMode::ReplaceText),
                focused: false,
                dimmed: false,
            },
            Segment {
                rect: br_layout.mode_add_btn,
                label: t.batch_mode_add,
                selected: br.mode == BatchRenameMode::AddText,
                hovered: ctrl.hovered == FinderHitTarget::BatchRenameMode(BatchRenameMode::AddText),
                focused: false,
                dimmed: false,
            },
            Segment {
                rect: br_layout.mode_format_btn,
                label: t.batch_mode_format,
                selected: br.mode == BatchRenameMode::Format,
                hovered: ctrl.hovered == FinderHitTarget::BatchRenameMode(BatchRenameMode::Format),
                focused: false,
                dimmed: false,
            },
        ];
        draw_segmented(canvas, &mut self.text, br_layout.mode_track, &mode_segments, &tokens, s);

        // Primary label & input
        let primary_label = match br.mode {
            BatchRenameMode::ReplaceText => t.batch_find,
            BatchRenameMode::AddText => t.batch_add_text,
            BatchRenameMode::Format => t.batch_custom_format,
        };
        self.text.draw_text_in_rect(
            canvas,
            primary_label,
            br_layout.primary_label_rect,
            FontFace::Regular,
            (11.5 * s).round(),
            theme.text_secondary,
        );
        self.draw_batch_text_input(
            canvas,
            br_layout.primary_input_rect,
            &br.primary_field,
            br.active_field == BatchRenameField::Primary,
            theme,
            &tokens,
            s,
        );

        // Secondary input (Replace / Format) OR Position segmented control (AddText)
        if let (Some(lbl_r), Some(inp_r)) =
            (br_layout.secondary_label_rect, br_layout.secondary_input_rect)
        {
            let sec_label = match br.mode {
                BatchRenameMode::Format => t.batch_start_at,
                _ => t.batch_replace_with,
            };
            self.text.draw_text_in_rect(
                canvas,
                sec_label,
                lbl_r,
                FontFace::Regular,
                (11.5 * s).round(),
                theme.text_secondary,
            );
            self.draw_batch_text_input(
                canvas,
                inp_r,
                &br.secondary_field,
                br.active_field == BatchRenameField::Secondary,
                theme,
                &tokens,
                s,
            );
        } else if let (Some(pt), Some(before_r), Some(after_r)) = (
            br_layout.pos_track,
            br_layout.pos_before_btn,
            br_layout.pos_after_btn,
        ) {
            let pos_segments = [
                Segment {
                    rect: before_r,
                    label: t.batch_before_name,
                    selected: br.position == BatchRenamePosition::BeforeName,
                    hovered: ctrl.hovered == FinderHitTarget::BatchRenamePosition(BatchRenamePosition::BeforeName),
                    focused: false,
                    dimmed: false,
                },
                Segment {
                    rect: after_r,
                    label: t.batch_after_name,
                    selected: br.position == BatchRenamePosition::AfterName,
                    hovered: ctrl.hovered == FinderHitTarget::BatchRenamePosition(BatchRenamePosition::AfterName),
                    focused: false,
                    dimmed: false,
                },
            ];
            draw_segmented(canvas, &mut self.text, pt, &pos_segments, &tokens, s);
        }

        // Live Example Preview or validation warning
        let (preview_text, preview_color) = if plan.has_conflict {
            (t.batch_conflict.to_string(), tokens.destructive)
        } else if plan.has_invalid_name {
            (t.batch_invalid_name.to_string(), tokens.destructive)
        } else if plan.changed_count == 0 {
            (
                fill(t.batch_example, &[&plan.example_preview]),
                theme.text_muted,
            )
        } else {
            (
                fill(t.batch_example, &[&plan.example_preview]),
                theme.text_secondary,
            )
        };
        self.text.draw_text_in_rect(
            canvas,
            &preview_text,
            br_layout.preview_rect,
            FontFace::Regular,
            (12.0 * s).round(),
            preview_color,
        );

        // Cancel & Rename buttons
        let cancel_hovered = ctrl.hovered == FinderHitTarget::BatchRenameCancel;
        let cancel_pressed = ctrl.pressed == FinderHitTarget::BatchRenameCancel && cancel_hovered;
        draw_button(
            canvas,
            &mut self.text,
            br_layout.cancel_btn,
            t.cancel,
            ButtonVariant::Secondary,
            ButtonLook {
                hovered: cancel_hovered,
                pressed: cancel_pressed,
                focused: false,
                disabled: false,
            },
            ctrl.model.appearance.glass,
            &tokens,
            s,
        );

        let can_apply = plan.can_apply();
        let ok_hovered = can_apply && ctrl.hovered == FinderHitTarget::BatchRenameConfirm;
        let ok_pressed = ok_hovered && ctrl.pressed == FinderHitTarget::BatchRenameConfirm;
        draw_button(
            canvas,
            &mut self.text,
            br_layout.confirm_btn,
            t.rename_btn,
            ButtonVariant::Primary,
            ButtonLook {
                hovered: ok_hovered,
                pressed: ok_pressed,
                focused: false,
                disabled: !can_apply,
            },
            ctrl.model.appearance.glass,
            &tokens,
            s,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_batch_text_input(
        &mut self,
        canvas: &mut Canvas<'_>,
        rect: RectF,
        field: &TextField,
        focused: bool,
        theme: &finder_core::FinderTheme,
        tokens: &ThemeTokens,
        s: f32,
    ) {
        let r = (7.0 * s).round();
        canvas.fill_rounded_rect(rect, r, tokens.search);
        if focused {
            canvas.focus_ring(rect, r, with_alpha(tokens.blue, 0.78), s);
        }
        canvas.stroke_rounded_rect_specular(rect, r, tokens.search_rim, tokens.search_rim_low);
        let pad = (5.0 * s).round();
        let inner = RectF::new(rect.x + pad, rect.y, (rect.width - pad * 2.0).max(20.0), rect.height);
        let style = FieldStyle {
            face: FontFace::Regular,
            size_px: (12.5 * s).round(),
            text: theme.text_primary,
            placeholder: theme.text_muted,
            selection: theme.input_selection_bg,
            caret: tokens.blue,
        };
        field.draw(&mut self.text, canvas, inner, &style, focused, "");
    }

    /// Draws an inline rename editor backed by the shared `mako-ui` [`TextField`].
    fn draw_inline_rename_field(
        &mut self,
        canvas: &mut Canvas<'_>,
        rect: RectF,
        field: &TextField,
        font_px: f32,
        theme: &finder_core::FinderTheme,
        s: f32,
    ) {
        let r = (4.0 * s).round();
        canvas.fill_rounded_rect(rect, r, theme.input_bg);
        canvas.stroke_rounded_rect_specular(
            rect,
            r,
            theme.input_border_focus,
            theme.input_border_focus,
        );
        let style = FieldStyle {
            face: FontFace::Regular,
            size_px: font_px,
            text: theme.text_primary,
            placeholder: theme.text_muted,
            selection: theme.input_selection_bg,
            caret: theme.input_border_focus,
        };
        field.draw(&mut self.text, canvas, rect, &style, true, "");
    }

    fn render_status_bar(&mut self, canvas: &mut Canvas<'_>, ctx: &FinderRenderContext<'_>) {
        let layout = &ctx.controller.layout;
        let model = &ctx.controller.model;
        let theme = &model.theme;
        let s = layout.scale;
        let tab = model.active_tab();

        canvas.fill_rect(
            RectF::new(layout.status_bar_rect.x + 10.0 * s, layout.status_bar_rect.y, (layout.status_bar_rect.width - 20.0 * s).max(10.0), 1.0),
            theme.divider_hairline,
        );

        let text = if let Some(ref msg) = tab.loading_message {
            if tab.is_loading {
                msg.clone()
            } else {
                format_status_bar(tab.visible_len(), tab.selection.len(), tab.free_bytes)
            }
        } else if tab.load_error.is_some() {
            finder_strings().location_unavailable.to_string()
        } else if let Some(ref notice) = tab.status_notice {
            notice.clone()
        } else {
            format_status_bar(tab.visible_len(), tab.selection.len(), tab.free_bytes)
        };
        self.text.draw_text_centered(
            canvas,
            &text,
            layout.status_bar_rect,
            FontFace::Regular,
            (11.5 * s).round(),
            theme.text_muted,
        );

        if let Some(track) = layout.icon_size_track {
            let at = ((model.config.user_zoom_scale - 0.75) / 1.25).clamp(0.0, 1.0);
            let radius = 5.5 * s;
            canvas.fill_rounded_rect(track, track.height * 0.5, theme.divider_hairline);
            let held = ctx.controller.hovered == FinderHitTarget::IconSizeTrack;
            let color = if held { theme.text_secondary } else { theme.text_muted };
            canvas.fill_circle(track.x + track.width * at, track.center_y(), radius, color);
        }
    }

    fn render_picker_footer(
        &mut self,
        canvas: &mut Canvas<'_>,
        ctx: &FinderRenderContext<'_>,
        footer: PickerFooterLayout,
    ) {
        let ctrl = ctx.controller;
        let model = &ctrl.model;
        let Some(ref picker) = model.picker else {
            return;
        };
        let theme = &model.theme;
        let tokens = Self::tokens_for(model);
        let glass = model.appearance.glass;
        let s = ctrl.layout.scale;
        let t = finder_strings();

        // Subtle footer backdrop + hairline top separator
        canvas.fill_rect(footer.rect, theme.content_bg);
        canvas.fill_rect(
            RectF::new(
                footer.rect.x,
                footer.rect.y,
                footer.rect.width,
                (1.0 * s).max(1.0),
            ),
            theme.divider_hairline,
        );

        // Save As label + filename input field
        if let (Some(lbl_rect), Some(inp_rect)) = (footer.name_label_rect, footer.name_input_rect) {
            self.text.draw_text_right(
                canvas,
                t.picker_save_as_label,
                lbl_rect,
                FontFace::Regular,
                (12.5 * s).round(),
                theme.text_secondary,
            );
            draw_text_input(
                canvas,
                &mut self.text,
                inp_rect,
                &picker.name_field,
                t.name,
                TextInputLook {
                    focused: picker.name_focused,
                    invalid: picker.validation_error.is_some(),
                    ..TextInputLook::default()
                },
                &tokens,
                s,
            );
        }

        // Optional New Folder button (Save / Choose Folder)
        if let Some(nf_rect) = footer.new_folder_btn {
            let can_mkdir = model.active_tab().location.as_dir_path().is_some();
            draw_button(
                canvas,
                &mut self.text,
                nf_rect,
                t.new_folder,
                ButtonVariant::Secondary,
                ButtonLook {
                    hovered: ctrl.hovered == FinderHitTarget::PickerNewFolder,
                    pressed: ctrl.pressed == FinderHitTarget::PickerNewFolder,
                    focused: false,
                    disabled: !can_mkdir,
                },
                glass,
                &tokens,
                s,
            );
        }

        // Optional Filter dropdown button (opens Mako's glass menu on click)
        if let Some(filter_rect) = footer.filter_btn {
            let mut label_with_chevron = picker.active_filter().map_or_else(
                || format!("{} ▾", t.picker_all_files),
                |f| format!("{} ▾", f.display_label()),
            );
            // The list says the endings too; the button only while they fit in it.
            let room = filter_rect.width - filter_rect.height;
            let size = (Typography::CAPTION * s).round();
            if let Some(filter) = picker.active_filter()
                && !filter.label.trim().is_empty()
                && self.text.measure_width(&label_with_chevron, FontFace::Regular, size) > room
            {
                label_with_chevron = format!("{} ▾", filter.label.trim());
            }
            draw_button(
                canvas,
                &mut self.text,
                filter_rect,
                &label_with_chevron,
                ButtonVariant::Secondary,
                ButtonLook {
                    hovered: ctrl.hovered == FinderHitTarget::PickerFilter,
                    pressed: ctrl.pressed == FinderHitTarget::PickerFilter,
                    focused: false,
                    disabled: picker.filters.len() <= 1,
                },
                glass,
                &tokens,
                s,
            );
        }

        // Inline validation error (if any)
        if let (Some(err_rect), Some(err)) = (footer.error_rect, picker.validation_error) {
            let msg = match err {
                PickerError::EmptyFileName => t.picker_empty_name,
                PickerError::InvalidFileName => t.picker_invalid_name,
                PickerError::NotAFile | PickerError::NotADirectory => t.location_unavailable,
            };
            self.text.draw_text_in_rect(
                canvas,
                msg,
                err_rect,
                FontFace::Regular,
                (11.5 * s).round(),
                tokens.destructive,
            );
        }

        // Cancel button
        draw_button(
            canvas,
            &mut self.text,
            footer.cancel_btn,
            t.cancel,
            ButtonVariant::Secondary,
            ButtonLook {
                hovered: ctrl.hovered == FinderHitTarget::PickerCancel,
                pressed: ctrl.pressed == FinderHitTarget::PickerCancel,
                focused: false,
                disabled: false,
            },
            glass,
            &tokens,
            s,
        );

        // Primary Confirm button (Open / Save / Choose)
        let selected = model
            .active_tab()
            .active_entry_for_view(model.config.view_mode);
        let can_confirm = picker.can_confirm(&model.active_tab().location, selected);
        let confirm_label = match picker.mode {
            PickerMode::OpenFile => t.open,
            PickerMode::SaveFile => t.picker_save_btn,
            PickerMode::PickFolder => t.picker_choose_btn,
        };
        draw_button(
            canvas,
            &mut self.text,
            footer.confirm_btn,
            confirm_label,
            ButtonVariant::Primary,
            ButtonLook {
                hovered: ctrl.hovered == FinderHitTarget::PickerConfirm,
                pressed: ctrl.pressed == FinderHitTarget::PickerConfirm,
                focused: false,
                disabled: !can_confirm,
            },
            glass,
            &tokens,
            s,
        );
    }

    /// Renders a centered macOS Tahoe Liquid Glass Connecting/Loading spinner card or
    /// Connection Failed card with a clickable `Cancel` / `Try Again` button.
    fn render_status_card(&mut self, canvas: &mut Canvas<'_>, ctx: &FinderRenderContext<'_>) {
        let ctrl = ctx.controller;
        let layout = &ctrl.layout;
        let theme = &ctrl.model.theme;
        let tab = ctrl.model.active_tab();
        let s = layout.scale;

        let Some(card) = layout.status_card_rect else {
            return;
        };
        let r = 14.0 * s;
        canvas.draw_rounded_shadow(card, r, 14.0 * s, 4.0 * s, theme.sidebar_shadow);
        canvas.fill_rounded_rect(card, r, theme.sidebar_bg);
        canvas.stroke_rounded_rect_specular(
            card,
            r,
            theme.sidebar_border_top,
            theme.sidebar_border_bottom,
        );

        let cx = card.center_x();
        let icon_cy = card.y + (34.0 * s).round();
        let pad_x = (18.0 * s).round();
        let text_w = (card.width - pad_x * 2.0).max(40.0);

        if let Some(ref err_msg) = tab.load_error {
            // Crisp macOS red/orange offline warning badge
            canvas.fill_circle(cx, icon_cy, (13.0 * s).round(), 0x26_FF453A);
            canvas.fill_circle(cx, icon_cy, (9.5 * s).round(), 0xFF_FF453A);
            // Exclamation mark inside badge
            canvas.fill_rounded_rect(
                RectF::new(cx - 1.2 * s, icon_cy - 5.2 * s, 2.4 * s, 6.2 * s),
                1.2 * s,
                0xFF_FFFFFF,
            );
            canvas.fill_circle(cx, icon_cy + 3.8 * s, 1.4 * s, 0xFF_FFFFFF);

            self.text.draw_text_centered(
                canvas,
                finder_strings().unable_to_connect,
                RectF::new(card.x + pad_x, icon_cy + 18.0 * s, text_w, 22.0 * s),
                FontFace::Semibold,
                (14.0 * s).round(),
                theme.text_primary,
            );
            self.text.draw_text_centered(
                canvas,
                err_msg,
                RectF::new(card.x + pad_x, icon_cy + 40.0 * s, text_w, 20.0 * s),
                FontFace::Regular,
                (11.5 * s).round(),
                theme.text_secondary,
            );

            if let Some(btn) = layout.status_action_btn {
                let tokens = Self::tokens_for(&ctrl.model);
                let hovered = ctrl.hovered == FinderHitTarget::StatusActionButton;
                let pressed = ctrl.pressed == FinderHitTarget::StatusActionButton && hovered;
                draw_button(
                    canvas,
                    &mut self.text,
                    btn,
                    finder_strings().try_again,
                    ButtonVariant::Primary,
                    ButtonLook {
                        hovered,
                        pressed,
                        focused: false,
                        disabled: false,
                    },
                    ctrl.model.appearance.glass,
                    &tokens,
                    s,
                );
            }
        } else {
            // Classic smooth 8-dot macOS activity spinner wheel
            let ring_r = 10.5 * s;
            let dot_r = 2.1 * s;
            let base_rgb = theme.text_primary & 0x00FF_FFFF;
            for i in 0..8 {
                let angle = (i as f32) * (std::f32::consts::TAU / 8.0);
                let rel = (angle - ctrl.spinner_phase).rem_euclid(std::f32::consts::TAU)
                    / std::f32::consts::TAU;
                let alpha = (0.18 + 0.82 * (1.0 - rel)).clamp(0.18, 1.0);
                let a_u8 = ((alpha * 255.0).round() as u32).min(255);
                let dx = cx + angle.cos() * ring_r;
                let dy = icon_cy + angle.sin() * ring_r;
                canvas.fill_circle(dx, dy, dot_r, (a_u8 << 24) | base_rgb);
            }

            let title = tab
                .loading_message
                .as_deref()
                .unwrap_or(finder_strings().loading);
            self.text.draw_text_centered(
                canvas,
                title,
                RectF::new(card.x + pad_x, icon_cy + 18.0 * s, text_w, 22.0 * s),
                FontFace::Semibold,
                (13.5 * s).round(),
                theme.text_primary,
            );
            self.text.draw_text_centered(
                canvas,
                finder_strings().keep_browsing,
                RectF::new(card.x + pad_x, icon_cy + 40.0 * s, text_w, 20.0 * s),
                FontFace::Regular,
                (11.5 * s).round(),
                theme.text_secondary,
            );

            if let Some(btn) = layout.status_action_btn {
                let tokens = Self::tokens_for(&ctrl.model);
                let hovered = ctrl.hovered == FinderHitTarget::StatusActionButton;
                let pressed = ctrl.pressed == FinderHitTarget::StatusActionButton && hovered;
                draw_button(
                    canvas,
                    &mut self.text,
                    btn,
                    finder_strings().cancel,
                    ButtonVariant::Secondary,
                    ButtonLook {
                        hovered,
                        pressed,
                        focused: false,
                        disabled: false,
                    },
                    ctrl.model.appearance.glass,
                    &tokens,
                    s,
                );
            }
        }
    }

    /// Draws the picture of Quick Look alone: the frame its film is at, or the still one. Returns
    /// where it is, or `None` when a picture is not what it shows.
    fn render_quick_look_film(canvas: &mut Canvas<'_>, ctx: &FinderRenderContext<'_>) -> Option<RectF> {
        let room = ctx.controller.layout.quick_look?.body_rect;
        let shown = ctx.controller.model.quick_look.as_ref()?;
        let QuickLookContent::Image { bitmap: still, .. } = &shown.content else {
            return None;
        };
        let frame = ctx.film.and_then(|film| film.picture_at(&shown.entry, room)).unwrap_or(still);
        let mut body = canvas.with_clip(ClipRect::from_rect_f(room));
        Some(draw_film_frame(&mut body, still, frame, room, 0.0))
    }

    fn render_quick_look(&mut self, canvas: &mut Canvas<'_>, ctx: &FinderRenderContext<'_>) {
        let ctrl = ctx.controller;
        let Some(ql_layout) = ctrl.layout.quick_look else {
            return;
        };
        let Some(ref ql) = ctrl.model.quick_look else {
            return;
        };
        let theme = &ctrl.model.theme;
        let s = ctrl.layout.scale;

        // Dim background scrim
        canvas.fill_rect(RectF::new(0.0, 0.0, ctrl.layout.width, ctrl.layout.height), theme.quicklook_scrim);

        // Floating Liquid Glass sheet
        let radius = 14.0 * s;
        canvas.draw_rounded_shadow(ql_layout.sheet_rect, radius, 18.0 * s, 6.0 * s, 0x80_000000);
        canvas.fill_rounded_rect(ql_layout.sheet_rect, radius, theme.quicklook_bg);
        canvas.fill_rounded_rect(ql_layout.header_rect, radius, theme.quicklook_header_bg);
        canvas.fill_rect(
            RectF::new(ql_layout.header_rect.x, ql_layout.header_rect.bottom() - 1.0, ql_layout.header_rect.width, 1.0),
            theme.divider_hairline,
        );
        canvas.stroke_rounded_rect_specular(ql_layout.sheet_rect, radius, theme.quicklook_border, theme.sidebar_border_bottom);

        // Close button
        let close_bg = if ctrl.hovered == FinderHitTarget::QuickLookClose {
            theme.toolbar_pill_hover_bg
        } else {
            theme.toolbar_pill_bg
        };
        canvas.fill_circle(ql_layout.close_btn.center_x(), ql_layout.close_btn.center_y(), ql_layout.close_btn.width * 0.5, close_bg);
        self.draw_toolbar_icon(canvas, ToolbarIconKind::CloseSmall, ql_layout.close_btn, (10.0 * s).round() as u32, theme.text_primary);

        // Title
        let title_rect = RectF::new(
            ql_layout.close_btn.right() + 12.0 * s,
            ql_layout.header_rect.y,
            (ql_layout.copy_path_btn.x - ql_layout.close_btn.right() - 20.0 * s).max(40.0),
            ql_layout.header_rect.height,
        );
        self.text.draw_text_centered(canvas, &ql.entry.name, title_rect, FontFace::Semibold, (13.5 * s).round(), theme.text_primary);

        // "Copy Path" pill button
        let copy_bg = if ctrl.hovered == FinderHitTarget::QuickLookCopyPath {
            theme.toolbar_pill_hover_bg
        } else {
            theme.toolbar_pill_bg
        };
        canvas.fill_rounded_rect(ql_layout.copy_path_btn, ql_layout.copy_path_btn.height * 0.5, copy_bg);
        canvas.stroke_rounded_rect_specular(
            ql_layout.copy_path_btn,
            ql_layout.copy_path_btn.height * 0.5,
            theme.toolbar_pill_border_top,
            theme.toolbar_pill_border_bottom,
        );
        self.text.draw_text_centered(
            canvas,
            finder_strings().inspector_copy_path,
            ql_layout.copy_path_btn,
            FontFace::Regular,
            (11.0 * s).round(),
            theme.text_primary,
        );

        // "Open" pill button
        let open_hovered = ctrl.hovered == FinderHitTarget::QuickLookOpen;
        let open_bg = if open_hovered {
            theme.row_selected_focused_bg
        } else {
            theme.toolbar_pill_active_bg
        };
        let open_ink = if open_hovered {
            0xFF_FFFFFF
        } else {
            theme.text_primary
        };
        canvas.fill_rounded_rect(ql_layout.open_btn, ql_layout.open_btn.height * 0.5, open_bg);
        canvas.stroke_rounded_rect_specular(
            ql_layout.open_btn,
            ql_layout.open_btn.height * 0.5,
            theme.toolbar_pill_border_top,
            theme.toolbar_pill_border_bottom,
        );
        self.text.draw_text_centered(
            canvas,
            finder_strings().open_app,
            ql_layout.open_btn,
            FontFace::Semibold,
            (11.5 * s).round(),
            open_ink,
        );

        // Preview Body
        let tokens = Self::tokens_for(&ctrl.model);
        let mut body = canvas.with_clip(ClipRect::from_rect_f(ql_layout.body_rect));
        match &ql.content {
            QuickLookContent::Loading => {
                self.text.draw_text_centered(&mut body, finder_strings().loading_preview, ql_layout.body_rect, FontFace::Regular, (13.0 * s).round(), theme.text_muted);
            }
            QuickLookContent::Image { .. } => {
                Self::render_quick_look_film(&mut body, ctx);
            }
            QuickLookContent::PdfPage { bitmap, .. } => {
                draw_media_preview(&mut body, bitmap, ql_layout.body_rect, true, 0.0, s);
            }
            QuickLookContent::Text { lines, truncated } => {
                draw_text_preview(
                    &mut body,
                    &mut self.text,
                    ql_layout.body_rect,
                    lines,
                    &ql.entry.extension,
                    *truncated,
                    ql.scroll_y,
                    0.85,
                    &tokens,
                    s,
                );
            }
            QuickLookContent::FolderSummary { item_count } => {
                let sz = (96.0 * s).round() as u32;
                let icon_r = RectF::new(
                    (ql_layout.body_rect.center_x() - sz as f32 * 0.5).round(),
                    ql_layout.body_rect.center_y() - sz as f32 * 0.85,
                    sz as f32,
                    sz as f32,
                );
                self.draw_entry_icon(&mut body, &ql.entry, icon_r, sz, ctx, theme);
                let summary = format!(
                    "{} - {}",
                    ql.entry.kind_label,
                    format_status_bar(*item_count, 0, None)
                );
                self.text.draw_text_centered(
                    &mut body,
                    &summary,
                    RectF::new(ql_layout.body_rect.x, icon_r.bottom() + 16.0 * s, ql_layout.body_rect.width, 22.0 * s),
                    FontFace::Semibold,
                    (14.0 * s).round(),
                    theme.text_primary,
                );
                let mod_str = fill(
                    finder_strings().modified_on,
                    &[&format_macos_date(ql.entry.modified_unix_secs, ctrl.model.utc_offset_secs, ctx.now_local)],
                );
                self.text.draw_text_centered(
                    &mut body,
                    &mod_str,
                    RectF::new(ql_layout.body_rect.x, icon_r.bottom() + 40.0 * s, ql_layout.body_rect.width, 20.0 * s),
                    FontFace::Regular,
                    (12.0 * s).round(),
                    theme.text_secondary,
                );
            }
            QuickLookContent::MetadataOnly => {
                let sz = (96.0 * s).round() as u32;
                let icon_r = RectF::new(
                    (ql_layout.body_rect.center_x() - sz as f32 * 0.5).round(),
                    ql_layout.body_rect.center_y() - sz as f32 * 0.85,
                    sz as f32,
                    sz as f32,
                );
                self.draw_entry_icon(&mut body, &ql.entry, icon_r, sz, ctx, theme);
                let info = format!(
                    "{} - {}",
                    ql.entry.kind_label,
                    format_file_size(ql.entry.size_bytes, ql.entry.is_dir)
                );
                self.text.draw_text_centered(
                    &mut body,
                    &info,
                    RectF::new(ql_layout.body_rect.x, icon_r.bottom() + 16.0 * s, ql_layout.body_rect.width, 22.0 * s),
                    FontFace::Semibold,
                    (14.0 * s).round(),
                    theme.text_primary,
                );
            }
        }

        // Optional Quick Look footer (Image dimensions or Multi-Page PDF navigation)
        if let Some(footer) = ql_layout.footer_rect {
            canvas.fill_rect(
                RectF::new(footer.x, footer.y, footer.width, 1.0),
                theme.divider_hairline,
            );
            match &ql.content {
                QuickLookContent::Image {
                    natural_width,
                    natural_height,
                    ..
                } => {
                    let info = format!(
                        "{natural_width} × {natural_height}  •  {}",
                        format_file_size(ql.entry.size_bytes, false)
                    );
                    self.text.draw_text_centered(
                        canvas,
                        &info,
                        footer,
                        FontFace::Regular,
                        (11.5 * s).round(),
                        theme.text_secondary,
                    );
                }
                QuickLookContent::PdfPage {
                    page_index,
                    page_count,
                    ..
                } => {
                    let page_num = page_index + 1;
                    let page_label = fill(finder_strings().quicklook_page_of, &[&page_num, page_count]);
                    self.text.draw_text_centered(
                        canvas,
                        &page_label,
                        footer,
                        FontFace::Semibold,
                        (11.5 * s).round(),
                        theme.text_secondary,
                    );
                    if let Some(prev_r) = ql_layout.prev_page_btn {
                        let enabled = *page_index > 0;
                        let hovered = enabled && ctrl.hovered == FinderHitTarget::QuickLookPrevPage;
                        if hovered {
                            canvas.fill_rounded_rect(prev_r, prev_r.height * 0.5, theme.toolbar_pill_hover_bg);
                        }
                        self.draw_toolbar_icon(
                            canvas,
                            ToolbarIconKind::Back,
                            prev_r,
                            (11.0 * s).round() as u32,
                            if enabled { theme.text_primary } else { theme.toolbar_icon_disabled },
                        );
                    }
                    if let Some(next_r) = ql_layout.next_page_btn {
                        let enabled = page_index + 1 < *page_count;
                        let hovered = enabled && ctrl.hovered == FinderHitTarget::QuickLookNextPage;
                        if hovered {
                            canvas.fill_rounded_rect(next_r, next_r.height * 0.5, theme.toolbar_pill_hover_bg);
                        }
                        self.draw_toolbar_icon(
                            canvas,
                            ToolbarIconKind::Forward,
                            next_r,
                            (11.0 * s).round() as u32,
                            if enabled { theme.text_primary } else { theme.toolbar_icon_disabled },
                        );
                    }
                }
                _ => {}
            }
        }
    }

    fn render_drag_ghost(
        &mut self,
        canvas: &mut Canvas<'_>,
        drag: &finder_core::DragState,
        s: f32,
        theme: &finder_core::FinderTheme,
    ) {
        let count = drag.paths.len();
        let text = if count > 1 {
            fill(finder_strings().drag_more, &[&drag.label, &(count - 1)])
        } else {
            drag.label.clone()
        };
        let label = if drag.copy_mode {
            fill(finder_strings().drag_copy, &[&text])
        } else {
            text
        };
        let tw = self.text.measure_width(&label, FontFace::Semibold, (12.0 * s).round());
        let pill_w = (tw + 28.0 * s).clamp(80.0 * s, 260.0 * s);
        let pill_h = (28.0 * s).round();
        let rect = RectF::new(drag.cursor.0 + 14.0 * s, drag.cursor.1 + 10.0 * s, pill_w, pill_h);
        canvas.draw_rounded_shadow(rect, 9.0 * s, 8.0 * s, 3.0 * s, 0x60_000000);
        canvas.fill_rounded_rect(rect, 9.0 * s, theme.toolbar_pill_active_bg);
        canvas.stroke_rounded_rect_specular(rect, 9.0 * s, theme.drop_target_ring, theme.toolbar_pill_border_bottom);
        self.text.draw_text_centered(canvas, &label, rect, FontFace::Semibold, (12.0 * s).round(), theme.text_primary);
    }

    /// List / Icon view vertical overlay scrollbar (same geometry the layout hit-tests).
    fn draw_content_scrollbar(canvas: &mut Canvas<'_>, ctrl: &FinderController) {
        let layout = &ctrl.layout;
        draw_overlay_scrollbar(
            canvas,
            layout.content_viewport,
            ctrl.content_scroll.offset(),
            ctrl.content_scroll.max_offset,
            ctrl.content_scroll.scrollbar_alpha,
            ctrl.hovered == FinderHitTarget::ScrollbarThumb,
            &Self::tokens_for(&ctrl.model),
            layout.scale,
        );
    }

    fn draw_toolbar_icon(
        &mut self,
        canvas: &mut Canvas<'_>,
        kind: ToolbarIconKind,
        rect: RectF,
        size: u32,
        argb: u32,
    ) {
        let mask = self.toolbar_icons.mask(kind, size);
        let mask_side = mask.len().isqrt();
        let x = (rect.center_x() - mask_side as f32 * 0.5).round() as i32;
        let y = (rect.center_y() - mask_side as f32 * 0.5).round() as i32;
        canvas.blit_alpha_mask(mask, mask_side, mask_side, x, y, argb);
    }

    fn draw_entry_icon(
        &mut self,
        canvas: &mut Canvas<'_>,
        entry: &FileEntry,
        rect: RectF,
        size: u32,
        ctx: &FinderRenderContext<'_>,
        theme: &finder_core::FinderTheme,
    ) {
        let os_icons = ctx.os_icons;
        if entry.is_dir && !entry.kind.is_drive() {
            let bmp = self.icons.folder_icon(entry.folder_glyph, size, theme);
            canvas.blit_bitmap(bmp, rect, 1.0);
            return;
        }
        // 1. Live framed thumbnail preview for images, PDFs & films once ready in LRU cache.
        if !entry.is_dir
            && (finder_core::FileKind::is_previewable_image(&entry.extension)
                || finder_core::FileKind::is_previewable_pdf(&entry.extension)
                || finder_core::FileKind::is_previewable_film(&entry.extension))
        {
            if let Some(picture) = ctx.film.and_then(|film| film.picture_at(entry, rect)) {
                canvas.blit_bitmap(picture, rect, 1.0);
                return;
            }
            self.key_buf.clear();
            let _ = write!(self.key_buf, "thumb:{}:", entry.modified_unix_secs);
            push_lowercase(&mut self.key_buf, &entry.path.to_string_lossy());
            if let Some(thumb_bmp) = os_icons.get(&self.key_buf) {
                self.blit_cached_bitmap(canvas, thumb_bmp, rect);
                return;
            }
        }
        // 2. Crisp macOS Tahoe procedural SDF icons for common media/doc/code/archive types;
        // defer to OS Shell icons for applications (`.exe`/`.ico`/`.lnk`) and unknown extensions.
        let variant = FileIconVariant::from_kind_and_ext(entry.kind, &entry.extension);
        if variant.is_macos_styled() {
            let mac_bmp = self.icons.file_icon(entry.kind, &entry.extension, size);
            canvas.blit_bitmap(mac_bmp, rect, 1.0);
            return;
        }
        self.key_buf.clear();
        if matches!(entry.extension.as_str(), "exe" | "ico" | "lnk") {
            self.key_buf.push_str("path:");
            push_lowercase(&mut self.key_buf, &entry.path.to_string_lossy());
        } else if !entry.extension.is_empty() {
            self.key_buf.push_str("ext:");
            self.key_buf.push_str(&entry.extension);
        } else {
            self.key_buf.push_str("ext:_none");
        }
        if let Some(os_bmp) = os_icons.get(&self.key_buf) {
            self.blit_cached_bitmap(canvas, os_bmp, rect);
            return;
        }
        let fallback = self.icons.file_icon(entry.kind, &entry.extension, size);
        canvas.blit_bitmap(fallback, rect, 1.0);
    }
}

/// `rect` with each side `by` further in.
fn inset(rect: RectF, by: f32) -> RectF {
    RectF::new(rect.x + by, rect.y + by, rect.width - by * 2.0, rect.height - by * 2.0)
}

fn push_clip_rect(out: &mut Vec<ScreenRect>, clip: ClipRect) {
    if !clip.is_empty() {
        out.push(ScreenRect::new(
            clip.x0,
            clip.y0,
            clip.x1 - clip.x0,
            clip.y1 - clip.y0,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use finder_core::FinderThemeMode;
    use finder_core::{FinderConfig, FinderModel, QuickLookState, SortOrder, TagStore};
    use shell_ports::FsEntryRaw;

    #[test]
    fn renderer_draws_all_views_and_quick_look_without_panics() {
        let mut model = FinderModel::new(
            FinderConfig::default(),
            TagStore::new(),
            FinderLocation::Directory(PathBuf::from(r"C:\Users\Deon")),
            0,
        );
        model.active_tab_mut().set_entries(
            vec![
                FileEntry::from_raw(
                    FsEntryRaw {
                        name: "Documents".to_string(),
                        path: PathBuf::from(r"C:\Users\Deon\Documents"),
                        is_dir: true,
                        is_hidden: false,
                        is_system: false,
                        is_symlink: false,
                        size_bytes: 0,
                        modified_unix_secs: 1_700_000_000,
                        created_unix_secs: 1_700_000_000,
                        accessed_unix_secs: 0,
                        extension: String::new(),
                    },
                    vec![finder_core::TagColor::Blue],
                ),
                FileEntry::from_raw(
                    FsEntryRaw {
                        name: "notes.rs".to_string(),
                        path: PathBuf::from(r"C:\Users\Deon\notes.rs"),
                        is_dir: false,
                        is_hidden: false,
                        is_system: false,
                        is_symlink: false,
                        size_bytes: 2048,
                        modified_unix_secs: 1_700_000_200,
                        created_unix_secs: 1_700_000_200,
                        accessed_unix_secs: 0,
                        extension: "rs".to_string(),
                    },
                    Vec::new(),
                ),
            ],
            SortColumn::Name,
            SortOrder::Asc,
            true,
            Some(104 * 1024 * 1024 * 1024),
        );

        let w = 960usize;
        let h = 600usize;
        let mut buf = vec![0u32; w * h];
        let mut renderer = FinderRenderer::default();
        let icons = HashMap::new();
        let now = LocalDateTime {
            year: 2026,
            month: 12,
            day: 4,
            hour: 18,
            minute: 0,
            second: 0,
        };

        for mode in ViewMode::ALL {
            let mut m = model.clone();
            m.set_view_mode(mode);
            let ctrl = FinderController::new(m, w as f32, h as f32, 1.0);
            let ctx = FinderRenderContext {
                controller: &ctrl,
                os_icons: &icons,
                now_local: now,
                glass_backdrop: false,
                film: None,
            };
            let rects = renderer.render(&ctx, DirtyRegion::FULL, w, h, &mut buf);
            assert_eq!(rects.len(), 1);
            assert!(buf.iter().any(|&p| p != 0));
        }
    }

    #[test]
    fn the_film_that_plays_shows_its_frame_in_its_place_alone() {
        use finder_ui::{KeyCode, Modifiers, UiInput};
        let film = |name: &str| {
            let raw = FsEntryRaw {
                name: name.to_string(),
                path: PathBuf::from("films").join(name),
                is_dir: false,
                is_hidden: false,
                is_system: false,
                is_symlink: false,
                size_bytes: 1,
                modified_unix_secs: 1_700_000_000,
                created_unix_secs: 1_700_000_000,
                accessed_unix_secs: 0,
                extension: "mp4".to_string(),
            };
            FileEntry::from_raw(raw, Vec::new())
        };
        let files = [film("a.mp4"), film("b.mp4")];
        let mut model = FinderModel::new(
            FinderConfig::default(),
            TagStore::new(),
            FinderLocation::Directory(PathBuf::from("films")),
            0,
        );
        model.window_focused = true;
        model.active_tab_mut().set_entries(files.to_vec(), SortColumn::Name, SortOrder::Asc, true, None);
        let (w, h) = (1280usize, 800usize);
        let mut ctrl = FinderController::new(model, w as f32, h as f32, 1.0);
        let picture = |colour: u32| IconBitmap::new(128, 128, vec![colour; 128 * 128]);
        let stills: HashMap<String, IconBitmap> =
            files.iter().map(|file| (file.thumbnail_cache_key().expect("a film has one"), picture(0xFF_1040C0))).collect();
        let now_local = LocalDateTime { year: 2026, month: 12, day: 25, hour: 1, minute: 0, second: 0 };
        let mut renderer = FinderRenderer::default();
        // Icons, then the large picture of the gallery.
        for mode in ['1', '4'] {
            let mods = Modifiers { ctrl: true, ..Modifiers::default() };
            ctrl.handle_input(UiInput::KeyDown { key: KeyCode::Char(mode), mods });
            ctrl.follow_gallery();
            if let Some(shown) = ctrl.model.gallery.as_mut() {
                shown.content = QuickLookContent::Image { bitmap: picture(0xFF_1040C0), natural_width: 128, natural_height: 128 };
            }
            let rect = ctrl.layout.gallery.map_or_else(|| ctrl.layout.icon_cells[0].icon_rect, |gallery| gallery.stage);
            ctrl.handle_input(UiInput::PointerMove { x: rect.center_x(), y: rect.center_y(), mods: Modifiers::default() });
            let place = ctrl.film_to_play().expect("the film plays there");
            let playing = PlayingFilm {
                path: place.entry.path.clone(),
                rect: place.rect,
                is_large: place.is_large,
                picture: Some(picture(0xFF_E02060)),
            };
            let mut draw = |film: Option<&PlayingFilm>| {
                let mut buf = vec![0u32; w * h];
                let ctx = FinderRenderContext { controller: &ctrl, os_icons: &stills, now_local, glass_backdrop: false, film };
                renderer.render(&ctx, DirtyRegion::FULL, w, h, &mut buf);
                buf
            };
            let (still, plays) = (draw(None), draw(Some(&playing)));
            let middle = rect.center_y() as usize * w + rect.center_x() as usize;
            assert_eq!((still[middle], plays[middle]), (0xFF_1040C0, 0xFF_E02060), "view {mode}");
            let is_outside = |at: usize| !rect.contains((at % w) as f32 + 0.5, (at / w) as f32 + 0.5);
            assert!((0..w * h).filter(|&at| is_outside(at)).all(|at| still[at] == plays[at]), "view {mode}");
            let ready = PlayingFilm { picture: None, ..playing };
            assert!(draw(Some(&ready)) == still, "the still one until there is a frame");
        }

        // In Quick Look a frame is drawn by itself, over the last one, and the window looks as it
        // does when all of it is drawn.
        ctrl.model.quick_look = Some(QuickLookState {
            entry: files[0].clone(),
            content: QuickLookContent::Image { bitmap: picture(0xFF_1040C0), natural_width: 128, natural_height: 128 },
            scroll_y: 0.0,
        });
        ctrl.recompute_layout();
        let place = ctrl.film_to_play().expect("Quick Look plays it by itself");
        let mut playing = PlayingFilm {
            path: place.entry.path.clone(),
            rect: place.rect,
            is_large: place.is_large,
            picture: None,
        };
        let mut window = vec![0u32; w * h];
        for (dirty, colour) in [
            (DirtyRegion::FULL, None),
            (DirtyRegion::FILM, Some(0xFF_E02060)),
            (DirtyRegion::FILM, Some(0xFF_20A040)),
            (DirtyRegion::FILM, None),
        ] {
            playing.picture = colour.map(picture);
            let ctx = FinderRenderContext { controller: &ctrl, os_icons: &stills, now_local, glass_backdrop: false, film: Some(&playing) };
            let parts = renderer.render(&ctx, dirty, w, h, &mut window);
            let mut whole = vec![0u32; w * h];
            renderer.render(&ctx, DirtyRegion::FULL, w, h, &mut whole);
            assert!(window == whole, "{colour:?}");
            if dirty == DirtyRegion::FILM {
                assert_eq!(parts.iter().map(|part| (part.width, part.height)).collect::<Vec<_>>(), [(128, 128)]);
            }
        }
    }

    #[test]
    fn glass_backdrop_keeps_sidebar_translucent_and_content_opaque() {
        let model = FinderModel::new(
            FinderConfig::default(),
            TagStore::new(),
            FinderLocation::Directory(PathBuf::from(r"C:\Users\Deon")),
            0,
        );
        let w = 960usize;
        let h = 600usize;
        let mut buf = vec![0u32; w * h];
        let mut renderer = FinderRenderer::default();
        let icons = HashMap::new();
        let ctrl = FinderController::new(model, w as f32, h as f32, 1.0);
        let ctx = FinderRenderContext {
            controller: &ctrl,
            os_icons: &icons,
            now_local: LocalDateTime {
                year: 2026,
                month: 12,
                day: 4,
                hour: 18,
                minute: 0,
                second: 0,
            },
            glass_backdrop: true,
            film: None,
        };
        let _ = renderer.render(&ctx, DirtyRegion::FULL, w, h, &mut buf);

        // Edge-to-edge Golden Gate sidebar stays translucent from the top-left corner to its right edge
        let top_left_alpha = buf[2 * w + 2] >> 24;
        assert!(top_left_alpha > 0 && top_left_alpha < 255, "top-left sidebar alpha was {top_left_alpha}");
        let sb_x = (ctrl.layout.sidebar_rect.center_x()) as usize;
        let sb_y = (ctrl.layout.sidebar_rect.bottom() - 20.0) as usize;
        let sb_alpha = buf[sb_y * w + sb_x] >> 24;
        assert!(sb_alpha > 0 && sb_alpha < 255, "sidebar alpha was {sb_alpha}");
        // Inside main content pane stays fully opaque for crisp file-row readability
        let cx = (ctrl.layout.content_viewport.center_x()) as usize;
        let cy = (ctrl.layout.content_viewport.center_y()) as usize;
        assert_eq!(buf[cy * w + cx] >> 24, 255);
    }

    #[test]
    fn miller_inspector_renders_across_themes_sizes_and_2x_dpi() {
        let cfg = FinderConfig {
            view_mode: ViewMode::Columns,
            ..Default::default()
        };
        let mut model = FinderModel::new(
            cfg,
            TagStore::new(),
            FinderLocation::Directory(PathBuf::from(r"C:\Users\Deon\Videos")),
            0,
        );
        model.active_tab_mut().set_entries(
            vec![
                FileEntry::from_raw(
                    FsEntryRaw {
                        name: "Captures".to_string(),
                        path: PathBuf::from(r"C:\Users\Deon\Videos\Captures"),
                        is_dir: true,
                        is_hidden: false,
                        is_system: false,
                        is_symlink: false,
                        size_bytes: 0,
                        modified_unix_secs: 1_765_831_740,
                        created_unix_secs: 1_765_831_740,
                        accessed_unix_secs: 0,
                        extension: String::new(),
                    },
                    Vec::new(),
                ),
                FileEntry::from_raw(
                    FsEntryRaw {
                        name: "2026-12-15 17-49-28.mp4".to_string(),
                        path: PathBuf::from(r"C:\Users\Deon\Videos\2026-12-15 17-49-28.mp4"),
                        is_dir: false,
                        is_hidden: false,
                        is_system: false,
                        is_symlink: false,
                        size_bytes: 15_900_000,
                        modified_unix_secs: 1_765_831_740,
                        created_unix_secs: 1_765_831_740,
                        accessed_unix_secs: 0,
                        extension: "mp4".to_string(),
                    },
                    Vec::new(),
                ),
            ],
            SortColumn::Name,
            SortOrder::Asc,
            true,
            Some(58_800_000_000),
        );
        model.active_tab_mut().select_miller_entry(0, 1);

        let icons = HashMap::new();
        let now = LocalDateTime {
            year: 2026,
            month: 12,
            day: 17,
            hour: 17,
            minute: 49,
            second: 0,
        };
        let mut renderer = FinderRenderer::default();
        let snap_dir = std::env::var_os("MAKO_FINDER_SNAPSHOT_DIR").map(PathBuf::from);
        if let Some(dir) = &snap_dir {
            let _ = std::fs::create_dir_all(dir);
        }

        let cases = [
            ("dark_wide", FinderThemeMode::Dark, 1180usize, 620usize, 1.0f32),
            ("light_wide", FinderThemeMode::Light, 1180, 620, 1.0),
            ("dark_short", FinderThemeMode::Dark, 1020, 360, 1.0),
            ("dark_2x", FinderThemeMode::Dark, 2200, 1200, 2.0),
            ("light_2x", FinderThemeMode::Light, 2200, 1200, 2.0),
        ];

        for (label, theme_mode, w, h, dpi) in cases {
            let mut m = model.clone();
            m.theme = finder_core::FinderTheme::from_mode(theme_mode);
            let ctrl = FinderController::new(m, w as f32, h as f32, dpi);
            let insp = ctrl
                .layout
                .miller_inspector
                .expect("miller inspector present");
            assert!((insp.rect.right() - ctrl.layout.content_viewport.right()).abs() <= 1.0);

            let mut buf = vec![0u32; w * h];
            let ctx = FinderRenderContext {
                controller: &ctrl,
                os_icons: &icons,
                now_local: now,
                glass_backdrop: false,
                film: None,
            };
            let rects = renderer.render(&ctx, DirtyRegion::FULL, w, h, &mut buf);
            assert_eq!(rects.len(), 1);
            // Verify pixels were actually drawn inside the centered preview icon rect
            let px_x = insp.preview_rect.center_x() as usize;
            let px_y = insp.preview_rect.center_y() as usize;
            assert_ne!(buf[px_y * w + px_x], buf[insp.rect.y as usize * w + insp.rect.x as usize]);

            if let Some(dir) = &snap_dir {
                write_bgra_bmp(&dir.join(format!("finder_miller_{label}.bmp")), w, h, &buf);
            }
        }
    }

    fn write_bgra_bmp(path: &std::path::Path, w: usize, h: usize, pixels: &[u32]) {
        let img_bytes = (w * h * 4) as u32;
        let file_size = 54 + img_bytes;
        let mut out = Vec::with_capacity(file_size as usize);
        out.extend_from_slice(b"BM");
        out.extend_from_slice(&file_size.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&54u32.to_le_bytes());
        out.extend_from_slice(&40u32.to_le_bytes());
        out.extend_from_slice(&(w as i32).to_le_bytes());
        out.extend_from_slice(&(-(h as i32)).to_le_bytes()); // top-down
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&img_bytes.to_le_bytes());
        out.extend_from_slice(&[0u8; 16]);
        for &argb in pixels {
            let b = (argb & 0xFF) as u8;
            let g = ((argb >> 8) & 0xFF) as u8;
            let r = ((argb >> 16) & 0xFF) as u8;
            out.extend_from_slice(&[b, g, r, 255]);
        }
        let _ = std::fs::write(path, out);
    }

    #[test]
    #[ignore = "release perf benchmark"]
    fn finder_perf_bench() {
        use std::time::Instant;
        use crate::icons::{frame_image_thumbnail, frame_pdf_thumbnail};

        let mut entries = Vec::with_capacity(600);
        let mut os_icons = HashMap::new();
        let raw_photo = IconBitmap::new(128, 96, vec![0xFF_3870B8; 128 * 96]);
        let framed_photo = frame_image_thumbnail(&raw_photo, 128);
        for i in 0..600usize {
            let is_photo = i % 3 != 0;
            let (name, ext) = if is_photo {
                (format!("{i:04}_IMG_holiday_photo.jpg"), "jpg")
            } else {
                (format!("{i:04}_Document_notes.rs"), "rs")
            };
            let path = PathBuf::from(format!(r"C:\Users\Someone\Pictures\{name}"));
            let entry = FileEntry::from_raw(
                FsEntryRaw {
                    name,
                    path,
                    is_dir: false,
                    is_hidden: false,
                    is_system: false,
                    is_symlink: false,
                    size_bytes: 2_450_000 + (i as u64) * 1024,
                    modified_unix_secs: 1_796_397_960 - (i as i64) * 3600,
                    created_unix_secs: 1_796_397_960 - (i as i64) * 3600,
                    accessed_unix_secs: 0,
                    extension: ext.to_string(),
                },
                Vec::new(),
            );
            if let Some(tk) = entry.thumbnail_cache_key() {
                os_icons.insert(tk, framed_photo.clone());
            }
            entries.push(entry);
        }

        let now = LocalDateTime {
            year: 2026,
            month: 12,
            day: 24,
            hour: 14,
            minute: 0,
            second: 0,
        };

        fn measure(label: &str, iters: usize, mut f: impl FnMut()) {
            // warmup
            for _ in 0..5 {
                f();
            }
            let t0 = Instant::now();
            for _ in 0..iters {
                f();
            }
            let us = t0.elapsed().as_micros() as f64 / iters as f64;
            println!("BENCH {label:<32} {:>8.1} us", us);
        }

        // 1. Thumbnail framing (50x 128px image, 20x 128px pdf)
        measure("frame_image_thumbnail_128", 50, || {
            let _ = std::hint::black_box(frame_image_thumbnail(&raw_photo, 128));
        });
        let raw_pdf = IconBitmap::new(96, 128, vec![0xFF_F0F2F5; 96 * 128]);
        measure("frame_pdf_thumbnail_128", 30, || {
            let _ = std::hint::black_box(frame_pdf_thumbnail(&raw_pdf, 128));
        });

        // 2. Render benchmarks at 1x (1140x700) and 2x (2280x1400) with the real font
        let sys_fonts = SystemFonts {
            load_face: Some(|slot| mako_ui::ipanema(slot).unwrap_or_default().into()),
            ..SystemFonts::default()
        };

        for (scale_lbl, w, h, dpi) in [("1x", 1140usize, 700usize, 1.0f32), ("2x", 2280, 1400, 2.0)] {
            let mut renderer = FinderRenderer::new(&sys_fonts);
            let mut buf = vec![0u32; w * h];

            // List view
            let mut m = FinderModel::new(
                FinderConfig {
                    view_mode: ViewMode::List,
                    ..Default::default()
                },
                TagStore::new(),
                FinderLocation::Directory(PathBuf::from(r"C:\Users\Someone\Pictures")),
                0,
            );
            m.active_tab_mut()
                .set_entries(entries.clone(), SortColumn::Name, SortOrder::Asc, true, Some(100_000_000_000));
            let ctrl = FinderController::new(m, w as f32, h as f32, dpi);
            let ctx = FinderRenderContext {
                controller: &ctrl,
                os_icons: &os_icons,
                now_local: now,
                glass_backdrop: true,
                film: None,
            };
            measure(&format!("fill_bg_only_{scale_lbl}"), 30, || {
                let mut c = Canvas::new(&mut buf, w, h);
                c.fill_rect(ctrl.layout.main_rect, ctrl.model.theme.content_bg);
            });
            measure(&format!("list_full_{scale_lbl}"), 20, || {
                let _ = renderer.render(&ctx, DirtyRegion::FULL, w, h, &mut buf);
            });
            measure(&format!("list_content_photos_{scale_lbl}"), 30, || {
                let _ = renderer.render(&ctx, DirtyRegion::CONTENT, w, h, &mut buf);
            });
            measure(&format!("sidebar_glass_{scale_lbl}"), 40, || {
                let _ = renderer.render(&ctx, DirtyRegion::SIDEBAR, w, h, &mut buf);
            });
            measure(&format!("toolbar_glass_{scale_lbl}"), 40, || {
                let _ = renderer.render(&ctx, DirtyRegion::TOOLBAR, w, h, &mut buf);
            });

            // Icon view with photos
            let mut m_ico = FinderModel::new(
                FinderConfig {
                    view_mode: ViewMode::Icons,
                    ..Default::default()
                },
                TagStore::new(),
                FinderLocation::Directory(PathBuf::from(r"C:\Users\Someone\Pictures")),
                0,
            );
            m_ico.active_tab_mut()
                .set_entries(entries.clone(), SortColumn::Name, SortOrder::Asc, true, Some(100_000_000_000));
            let ctrl_ico = FinderController::new(m_ico, w as f32, h as f32, dpi);
            let ctx_ico = FinderRenderContext {
                controller: &ctrl_ico,
                os_icons: &os_icons,
                now_local: now,
                glass_backdrop: true,
                film: None,
            };
            measure(&format!("icons_content_photos_{scale_lbl}"), 30, || {
                let _ = renderer.render(&ctx_ico, DirtyRegion::CONTENT, w, h, &mut buf);
            });
        }
    }

    /// `count` files and folders of every kind, and a picture for each.
    fn many_files(count: u64) -> (Vec<FileEntry>, HashMap<String, IconBitmap>) {
        const EXTENSIONS: [&str; 8] = ["txt", "pdf", "docx", "rs", "zip", "mp3", "json", "jpg"];
        const NAMES: [&str; 5] = ["Relatório", "nota", "build", "Projeto final", "música"];
        let picture = IconBitmap::new(128, 96, (0..128 * 96).map(|i| 0xFF00_0000 | (i * 1973)).collect());
        let picture = crate::icons::frame_image_thumbnail(&picture, 128);
        let mut os_icons = HashMap::new();
        let files: Vec<FileEntry> = (0..count)
            .map(|i| {
                let is_dir = i % 50 == 0;
                let ext = EXTENSIONS[(i * 7 % 8) as usize];
                let name = match is_dir {
                    true => format!("Pasta {i}"),
                    false => format!("{} {}.{ext}", NAMES[(i * 3 % 5) as usize], i * 7919 % 5000),
                };
                let entry = FileEntry::from_raw(
                    FsEntryRaw {
                        path: PathBuf::from(format!(r"C:\Users\Someone\Pictures\{name}")),
                        name,
                        is_dir,
                        is_hidden: false,
                        is_system: false,
                        is_symlink: false,
                        size_bytes: i * 9173 % 5_000_000,
                        modified_unix_secs: 1_796_397_960 - (i as i64 * 7177 % 9_000_000),
                        created_unix_secs: 1_796_397_960 - (i as i64 * 3571 % 9_000_000),
                        accessed_unix_secs: 0,
                        extension: if is_dir { String::new() } else { ext.to_string() },
                    },
                    Vec::new(),
                );
                let key = entry.thumbnail_cache_key().unwrap_or_else(|| entry.icon_cache_key());
                os_icons.entry(key).or_insert_with(|| picture.clone());
                entry
            })
            .collect();
        (files, os_icons)
    }

    /// A scroll moves everything in the list by the same whole pixels at once: a file's icon, its
    /// name, its date and the stripe under it do not tremble against each other on the way.
    #[test]
    fn a_scroll_moves_all_of_a_row_together() {
        let (files, os_icons) = many_files(160);
        let now_local = LocalDateTime { year: 2026, month: 12, day: 24, hour: 14, minute: 0, second: 0 };
        let fonts = SystemFonts {
            load_face: Some(|slot| mako_ui::ipanema(slot).unwrap_or_default().into()),
            ..SystemFonts::default()
        };
        let mut renderer = FinderRenderer::new(&fonts);
        for (view_mode, scale) in [
            (ViewMode::List, 1.0f32),
            (ViewMode::List, 1.25),
            (ViewMode::Icons, 1.0),
            (ViewMode::Columns, 1.0),
        ] {
            let (w, h) = ((760.0 * scale) as usize, (360.0 * scale) as usize);
            let model = FinderModel::new(
                FinderConfig { view_mode, ..Default::default() },
                TagStore::new(),
                FinderLocation::Directory(PathBuf::from(r"C:\Users\Someone\Pictures")),
                0,
            );
            let mut ctrl = FinderController::new(model, w as f32, h as f32, scale);
            ctrl.model.active_tab_mut().set_entries(files.clone(), SortColumn::Name, SortOrder::Asc, true, None);
            ctrl.recompute_layout();
            let view = ctrl.layout.content_viewport;
            let (left, right) = (view.x as usize + 2, view.right() as usize - (24.0 * scale) as usize);
            let (top, bottom) = (view.y as usize + 8, view.bottom() as usize - 8);
            let mut drawn_at = |offset: f32| {
                let mut buf = vec![0u32; w * h];
                if let Some(column) = ctrl.model.active_tab_mut().miller_columns.first_mut() {
                    column.scroll.set_bounds(10_000.0, 100.0);
                    column.scroll.jump_to(offset);
                }
                ctrl.layout.place_content(&ctrl.model, offset, 0.0);
                let ctx = FinderRenderContext { controller: &ctrl, os_icons: &os_icons, now_local, glass_backdrop: true, film: None };
                renderer.render(&ctx, DirtyRegion::FULL, w, h, &mut buf);
                buf
            };
            let still = drawn_at(40.0);
            assert!(still != drawn_at(41.0), "{view_mode:?} did not scroll");
            for step in 0..=10 {
                let offset = 40.0 + step as f32 * 0.1;
                let moved = drawn_at(offset);
                // How far each upright strip went: by nothing, by a pixel, or by neither.
                let mut went = std::collections::BTreeMap::new();
                for x in left..right {
                    let by = |pixels: usize| (top..bottom).all(|y| moved[y * w + x] == still[(y + pixels) * w + x]);
                    let far = match (by(0), by(1)) {
                        (true, true) => continue,
                        (true, false) => "stays",
                        (false, true) => "goes",
                        (false, false) => "neither",
                    };
                    *went.entry(far).or_insert(0usize) += 1;
                }
                assert!(
                    !went.contains_key("neither") && went.len() <= 1,
                    "{view_mode:?} at {scale}, scrolled by {offset}: {went:?}"
                );
            }
        }
    }

    /// Only what changed is drawn, and it has to come out as if all of it had been: files that the
    /// pointer goes over, the selection, a scroll and the scrollbar that fades after it.
    #[test]
    fn what_is_drawn_in_parts_is_what_a_whole_drawing_gives() {
        use finder_ui::{KeyCode, Modifiers, UiInput};

        let (files, os_icons) = many_files(160);
        let now_local = LocalDateTime { year: 2026, month: 12, day: 24, hour: 14, minute: 0, second: 0 };
        let fonts = SystemFonts {
            load_face: Some(|slot| mako_ui::ipanema(slot).unwrap_or_default().into()),
            ..SystemFonts::default()
        };
        let mods = Modifiers::default();
        let (mut in_parts, mut whole) = (FinderRenderer::new(&fonts), FinderRenderer::new(&fonts));
        for (view_mode, reduced, scale) in [
            (ViewMode::List, false, 1.0f32),
            (ViewMode::List, true, 1.25),
            (ViewMode::Icons, false, 1.0),
            (ViewMode::Columns, false, 1.0),
            (ViewMode::Gallery, false, 1.0),
        ] {
            let (w, h) = ((560.0 * scale) as usize, (300.0 * scale) as usize);
            let model = FinderModel::new(
                FinderConfig { view_mode, ..Default::default() },
                TagStore::new(),
                FinderLocation::Directory(PathBuf::from(r"C:\Users\Someone\Pictures")),
                0,
            );
            let mut ctrl = FinderController::new(model, w as f32, h as f32, scale);
            ctrl.model.active_tab_mut().set_entries(files.clone(), SortColumn::Name, SortOrder::Asc, true, None);
            ctrl.set_reduced_motion(reduced);
            ctrl.recompute_layout();
            let view = ctrl.layout.content_viewport;
            let (mut kept, mut fresh) = (vec![0u32; w * h], vec![0u32; w * h]);
            let mut inputs = vec![None];
            for step in 0..8 {
                let (x, y) = (view.x + 40.0 + step as f32 * 9.0 * scale, view.y + step as f32 * 23.0 * scale);
                inputs.push(Some(UiInput::PointerMove { x, y, mods }));
            }
            for _ in 0..4 {
                inputs.push(Some(UiInput::KeyDown { key: KeyCode::Down, mods }));
            }
            let (x, y) = (view.x + 60.0, view.y + 90.0);
            inputs.push(Some(UiInput::Wheel { x, y, delta_x: 0.0, delta_y: -1.0, mods }));
            inputs.extend(std::iter::repeat_with(|| None).take(56));
            inputs.push(Some(UiInput::PointerMove { x: view.right() - 6.0, y: view.y + 20.0, mods }));
            inputs.push(Some(UiInput::PointerLeave));
            inputs.push(Some(UiInput::KeyDown { key: KeyCode::Up, mods }));
            inputs.extend(std::iter::repeat_with(|| None).take(8));
            for (at, input) in inputs.into_iter().enumerate() {
                if let Some(input) = input {
                    ctrl.handle_input(input);
                } else {
                    ctrl.step_animations(1.0 / 40.0);
                }
                let dirty = ctrl.take_dirty();
                let ctx = FinderRenderContext { controller: &ctrl, os_icons: &os_icons, now_local, glass_backdrop: true, film: None };
                in_parts.render(&ctx, dirty, w, h, &mut kept);
                if at % 4 != 0 && at > 16 {
                    continue;
                }
                whole.render(&ctx, DirtyRegion::FULL, w, h, &mut fresh);
                let other = (0..w * h).find(|&i| kept[i] != fresh[i]);
                assert!(
                    other.is_none(),
                    "{view_mode:?} at step {at} ({dirty:?}): pixel {:?} is not up to date",
                    other.map(|i| (i % w, i / w)),
                );
            }
        }
    }

    /// A scroll takes the last frame's pixels along and draws only what comes into view. Whatever
    /// happens on the way, all is as if it had been drawn whole, and little of it was.
    #[test]
    fn a_scroll_that_moves_pixels_shows_what_a_whole_drawing_does() {
        use finder_core::{GroupBy, MillerColumn};
        use finder_ui::{KeyCode, Modifiers, MouseButton, UiInput};

        let (files, os_icons) = many_files(400);
        let other = crate::icons::frame_image_thumbnail(&IconBitmap::new(96, 128, vec![0xFF_30A0F0; 96 * 128]), 128);
        let now_local = LocalDateTime { year: 2026, month: 12, day: 24, hour: 14, minute: 0, second: 0 };
        let fonts = SystemFonts {
            load_face: Some(|slot| mako_ui::ipanema(slot).unwrap_or_default().into()),
            ..SystemFonts::default()
        };
        let mods = Modifiers::default();
        let (mut by_steps, mut whole) = (FinderRenderer::new(&fonts), FinderRenderer::new(&fonts));
        let (by_kind, no_groups) = (GroupBy::Kind, GroupBy::None);
        let (light, dark) = (FinderThemeMode::Light, FinderThemeMode::Dark);
        for (view_mode, scale, theme, group_by, show_preview_pane) in [
            (ViewMode::List, 1.0f32, light, no_groups, false),
            (ViewMode::List, 1.25, dark, by_kind, true),
            (ViewMode::Icons, 1.0, dark, by_kind, false),
            (ViewMode::Icons, 1.5, light, no_groups, true),
            (ViewMode::Columns, 1.0, light, no_groups, false),
            (ViewMode::Columns, 1.25, dark, no_groups, false),
            (ViewMode::Gallery, 1.0, dark, no_groups, false),
        ] {
            let (w, h) = ((640.0 * scale) as usize, (330.0 * scale) as usize);
            let mut os_icons = os_icons.clone();
            let place = PathBuf::from(r"C:\Users\Someone\Pictures");
            let config = FinderConfig { view_mode, theme, group_by, show_preview_pane, ..Default::default() };
            let model = FinderModel::new(config, TagStore::new(), FinderLocation::Directory(place.clone()), 0);
            let mut ctrl = FinderController::new(model, w as f32, h as f32, scale);
            let tab = ctrl.model.active_tab_mut();
            tab.set_entries(files.clone(), SortColumn::Name, SortOrder::Asc, true, None);
            if view_mode == ViewMode::Columns {
                for count in [300, 5, 120] {
                    let mut column = MillerColumn::new(place.clone());
                    column.entries = files[..count].to_vec();
                    tab.miller_columns.push(column);
                }
            }
            ctrl.recompute_layout();
            let view = ctrl.layout.content_viewport;
            let (mut kept, mut fresh) = (vec![0u32; w * h], vec![0u32; w * h]);
            let mut chance = 0x2545_F491u32;
            let mut next = |below: u32| {
                chance = chance.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (chance >> 8) % below
            };
            let (mut scrolled, mut drawn, mut slid) = (0u32, 0.0f32, 0u32);
            for step in 0..110 {
                let at = (view.x + next(view.width as u32) as f32, view.y + next(view.height as u32) as f32);
                let (x, y) = at;
                // First only the wheel, as most of the time, and then all at once.
                let what = if step < 30 { u32::from(step % 6 != 0) * 9 } else { next(10) };
                match what {
                    0 => {
                        let far = if step < 30 { -1.0 } else { next(9) as f32 - 4.0 };
                        let across = if view_mode == ViewMode::Columns && step % 4 == 0 { far } else { 0.0 };
                        ctrl.handle_input(UiInput::Wheel { x, y, delta_x: across, delta_y: far, mods });
                    }
                    1 => _ = ctrl.handle_input(UiInput::PointerMove { x, y, mods }),
                    2 => _ = ctrl.handle_input(UiInput::PointerLeave),
                    3 => {
                        let key = [KeyCode::Down, KeyCode::Up, KeyCode::Right, KeyCode::PageDown][next(4) as usize];
                        ctrl.handle_input(UiInput::KeyDown { key, mods });
                    }
                    4 => {
                        // The scrollbar, held and moved.
                        let columns = ctrl.layout.miller_columns.iter().find_map(|column| column.scrollbar_thumb);
                        let Some(thumb) = ctrl.layout.scrollbar_thumb.or(columns) else { continue };
                        let (x, from) = (thumb.center_x(), thumb.center_y());
                        ctrl.handle_input(UiInput::PointerDown { x, y: from, button: MouseButton::Left, mods });
                        for y in [from + 3.0, from + 9.0, y] {
                            ctrl.handle_input(UiInput::PointerMove { x, y, mods });
                        }
                        ctrl.handle_input(UiInput::PointerUp { x, y, button: MouseButton::Left, mods });
                    }
                    5 => {
                        // The picture of a file comes.
                        let file = &files[next(400) as usize];
                        let key = file.thumbnail_cache_key().unwrap_or_else(|| file.icon_cache_key());
                        ctrl.mark_files(|entry| entry.thumbnail_cache_key().unwrap_or_else(|| entry.icon_cache_key()) == key);
                        os_icons.insert(key, other.clone());
                    }
                    _ => {}
                }
                if next(5) > 0 {
                    ctrl.step_animations(1.0 / 60.0);
                }
                let dirty = ctrl.take_dirty();
                let ctx = FinderRenderContext { controller: &ctrl, os_icons: &os_icons, now_local, glass_backdrop: true, film: None };
                let painted = by_steps.paint(&ctx, dirty, w, h, &mut kept);
                slid += u32::from(!painted.moved.is_empty());
                if step > 0 && step < 30 && !painted.moved.is_empty() {
                    scrolled += 1;
                    drawn += painted.rects.iter().map(|rect| (rect.width * rect.height) as f32).sum::<f32>();
                }
                if step % 3 != 0 {
                    continue;
                }
                whole.render(&ctx, DirtyRegion::FULL, w, h, &mut fresh);
                // All that is under the toolbar.
                let differs = (ctrl.layout.main_rect.y as usize * w..w * h).find(|&i| kept[i] != fresh[i]);
                assert!(
                    differs.is_none(),
                    "{view_mode:?} at {scale}, step {step} ({what}, {dirty:?}, {:?}): pixel {:?} is not up to date",
                    ctrl.taken_repaint(),
                    differs.map(|i| (i % w, i / w)),
                );
            }
            assert!(slid > 20, "{view_mode:?} at {scale} was drawn whole nearly always: {slid}");
            let part = drawn / scrolled as f32 / (view.width * view.height);
            assert!(part < 0.3, "{view_mode:?} at {scale}: {:.0}% of it was drawn at each step", part * 100.0);
        }
    }

    /// What using a folder of 5,000 files costs, a frame at a time, and the sum of every pixel
    /// drawn on the way: a change meant to be quicker alone leaves the sums as they were.
    #[test]
    #[ignore = "release perf benchmark"]
    fn finder_use_bench() {
        use std::time::Instant;

        use finder_ui::{KeyCode, Modifiers, UiInput};

        let (files, os_icons) = many_files(5000);
        let now_local = LocalDateTime { year: 2026, month: 12, day: 24, hour: 14, minute: 0, second: 0 };
        let fonts = SystemFonts {
            load_face: Some(|slot| mako_ui::ipanema(slot).unwrap_or_default().into()),
            ..SystemFonts::default()
        };
        let told = |what: &str, times: &mut Vec<f64>, sum: u64| {
            times.sort_by(f64::total_cmp);
            let at = |part: f64| times[((times.len() - 1) as f64 * part) as usize];
            println!("USE {what:<26} {:>9.1} {:>9.1} {:>9.1} us  {sum:016x}", at(0.5), at(0.95), at(1.0));
        };
        for (view_mode, label) in [(ViewMode::List, "list"), (ViewMode::Icons, "icons"), (ViewMode::Columns, "columns")] {
            for (scale, w, h) in [(1.0f32, 1140usize, 700usize), (2.0, 2280, 1400)] {
                let model = FinderModel::new(
                    FinderConfig { view_mode, show_path_bar: true, ..Default::default() },
                    TagStore::new(),
                    FinderLocation::Directory(PathBuf::from(r"C:\Users\Someone\Pictures")),
                    0,
                );
                let mut ctrl = FinderController::new(model, w as f32, h as f32, scale);
                let (mut times, mut buf) = (Vec::new(), vec![0u32; w * h]);
                for _ in 0..5 {
                    let given = files.clone();
                    let start = Instant::now();
                    ctrl.model.active_tab_mut().set_entries(given, SortColumn::Name, SortOrder::Asc, true, Some(1 << 36));
                    ctrl.recompute_layout();
                    times.push(start.elapsed().as_secs_f64() * 1e6);
                }
                told(&format!("{label}@{scale} open 5000"), &mut times, 0);
                let start = Instant::now();
                let mut renderer = FinderRenderer::new(&fonts);
                let _ = renderer.text.measure_width("a", FontFace::Regular, 12.0);
                let _ = renderer.text.measure_width("a", FontFace::Semibold, 12.0);
                told(&format!("{label}@{scale} fonts"), &mut vec![start.elapsed().as_secs_f64() * 1e6], 0);
                let mut run = |what: &str, ctrl: &mut FinderController, inputs: Vec<UiInput>| {
                    let (mut times, mut sum) = (Vec::new(), 0xcbf2_9ce4_8422_2325u64);
                    let still = std::iter::repeat_n(None, 400);
                    let settles = what != "first" && what != "fade";
                    for input in inputs.into_iter().map(Some).chain(still.take(if settles { 400 } else { 0 })) {
                        let is_input = input.is_some();
                        let start = Instant::now();
                        if let Some(input) = input {
                            ctrl.handle_input(input);
                        }
                        ctrl.step_animations(1.0 / 120.0);
                        let dirty = ctrl.take_dirty();
                        if !dirty.is_empty() {
                            let ctx = FinderRenderContext { controller: ctrl, os_icons: &os_icons, now_local, glass_backdrop: true, film: None };
                            renderer.render(&ctx, dirty, w, h, &mut buf);
                        }
                        if is_input {
                            times.push(start.elapsed().as_secs_f64() * 1e6);
                        } else if !ctrl.is_animating() {
                            break;
                        }
                        for &px in &buf {
                            sum = (sum ^ u64::from(px)).wrapping_mul(0x0000_0100_0000_01b3);
                        }
                    }
                    told(&format!("{label}@{scale} {what}"), &mut times, sum);
                };
                let mods = Modifiers::default();
                let ctrl_key = Modifiers { ctrl: true, ..Modifiers::default() };
                let cx = if view_mode == ViewMode::Columns { ctrl.layout.content_viewport.x + 60.0 * scale } else { w as f32 * 0.6 };
                let cy = h as f32 * 0.5;
                let wheel = |delta_y: f32| UiInput::Wheel { x: cx, y: cy, delta_x: 0.0, delta_y, mods };
                let nowhere = |n: usize| (0..n).map(|_| UiInput::PointerMove { x: cx, y: cy, mods }).collect::<Vec<_>>();
                run("first", &mut ctrl, nowhere(1));
                run("scroll", &mut ctrl, (0..90).map(|i| wheel(if i < 60 { -1.0 } else { 1.0 })).collect());
                run("wheel", &mut ctrl, vec![wheel(-1.0)]);
                ctrl.handle_input(wheel(-1.0));
                run("fade", &mut ctrl, nowhere(180));
                run("pointer in files", &mut ctrl, (0..90).map(|i| UiInput::PointerMove { x: cx + i as f32, y: h as f32 * 0.2 + i as f32 * 5.0 * scale, mods }).collect());
                run("pointer in sidebar", &mut ctrl, (0..60).map(|i| UiInput::PointerMove { x: 80.0 * scale, y: (60.0 + i as f32 * 8.0) * scale, mods }).collect());
                run("arrow keys", &mut ctrl, (0..60).map(|_| UiInput::KeyDown { key: KeyCode::Down, mods }).collect());
                run("search", &mut ctrl, std::iter::once(UiInput::KeyDown { key: KeyCode::Char('f'), mods: ctrl_key }).chain("rel 12".chars().map(UiInput::CharInput)).collect());
            }
        }
    }

    /// The window blurs what is behind the sidebar only (`set_glass_width`).
    #[test]
    fn nothing_shows_through_right_of_the_sidebar() {
        for view_mode in ViewMode::ALL {
            for theme in [FinderThemeMode::Light, FinderThemeMode::Dark] {
                let config =
                    FinderConfig { view_mode, theme, show_preview_pane: true, ..Default::default() };
                let place = FinderLocation::Directory(PathBuf::from(r"C:\Files"));
                let model = FinderModel::new(config, TagStore::new(), place, 0);
                let (w, h) = (960usize, 600usize);
                let ctrl = FinderController::new(model, w as f32, h as f32, 1.0);
                let ctx = FinderRenderContext {
                    controller: &ctrl,
                    os_icons: &HashMap::new(),
                    now_local: LocalDateTime { year: 2026, month: 12, day: 4, hour: 18, minute: 0, second: 0 },
                    glass_backdrop: true,
                    film: None,
                };
                let mut buf = vec![0u32; w * h];
                FinderRenderer::default().render(&ctx, DirtyRegion::FULL, w, h, &mut buf);
                let edge = ctrl.layout.sidebar_rect.right().ceil() as usize;
                let clear = buf.chunks(w).flat_map(|line| &line[edge..]).filter(|&&px| px >> 24 != 255);
                assert_eq!(clear.count(), 0, "{view_mode:?} {theme:?}");
            }
        }
    }

    #[test]
    fn a_new_picture_of_the_same_file_takes_the_place_of_the_old_one() {
        let mut renderer = FinderRenderer::default();
        let rect = RectF::new(2.0, 2.0, 20.0, 20.0);
        let mut draw = |key: &str, icon: &IconBitmap| {
            let mut buf = vec![0xFFFF_FFFFu32; 32 * 32];
            renderer.key_buf = key.to_string();
            renderer.blit_cached_bitmap(&mut Canvas::new(&mut buf, 32, 32), icon, rect);
            buf[12 * 32 + 12]
        };
        // The same memory with other pixels, as when a thumbnail goes and the next takes its room.
        let mut icon = IconBitmap::new(64, 64, vec![0xFF11_2233; 64 * 64]);
        assert_eq!(draw("thumb:a", &icon), 0xFF11_2233);
        assert_eq!(draw("thumb:a", &icon), 0xFF11_2233);
        icon.bgra_premul.fill(0xFF44_5566);
        assert_eq!(draw("thumb:b", &icon), 0xFF44_5566);
        assert_eq!(draw("thumb:a", &icon), 0xFF44_5566);
        assert_eq!(renderer.scaled_icons_bytes, 2 * 20 * 20 * 4);
    }
}
