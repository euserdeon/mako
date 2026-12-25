//! Responsive pixel-accurate macOS Tahoe Finder layout and viewport virtualization.

use finder_core::{
    BatchRenameMode, FinderModel, QuickLookContent, SortColumn, ViewMode, path_breadcrumbs,
};
pub use mako_chrome::TrafficLightsLayout;
use mako_chrome::{ChromeLayout, ChromeRect, ChromeStyle, TrafficLightMetrics, WindowCapabilities};
use mako_ui::widgets::scrollbar::overlay_scrollbar_thumb;
use mako_ui::widgets::toolbar::ToolbarMetrics;
use shell_ui::RectF;

/// Returns `(start_inclusive, end_exclusive)` visible item indices for a virtualized uniform list.
#[inline]
pub fn visible_index_range(
    total: usize,
    scroll_offset: f32,
    viewport_height: f32,
    row_height: f32,
    overscan: usize,
) -> (usize, usize) {
    if total == 0 || row_height <= 0.0 || viewport_height <= 0.0 {
        return (0, 0);
    }
    let first = (scroll_offset.max(0.0) / row_height).floor() as usize;
    let count = (viewport_height / row_height).ceil() as usize + 1;
    let start = first.saturating_sub(overscan).min(total);
    let end = (first + count + overscan).min(total);
    (start, end)
}

#[derive(Debug, Clone)]
pub struct SidebarItemLayout {
    pub section_idx: usize,
    pub item_idx: usize,
    pub rect: RectF,
}

#[derive(Debug, Clone)]
pub struct SidebarSectionLayout {
    pub section_idx: usize,
    pub title_rect: RectF,
    pub items: Vec<SidebarItemLayout>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ToolbarLayout {
    pub rect: RectF,
    pub nav_pill: RectF,
    pub back_btn: RectF,
    pub forward_btn: RectF,
    pub title_rect: RectF,
    pub view_track: RectF,
    pub view_icons_btn: RectF,
    pub view_list_btn: RectF,
    pub view_columns_btn: RectF,
    pub action_pill: RectF,
    pub action_share_btn: RectF,
    pub action_tag_btn: RectF,
    pub action_more_btn: RectF,
    pub search_pill: RectF,
    pub search_clear_btn: RectF,
}

#[derive(Debug, Clone, Copy)]
pub struct TabItemLayout {
    pub tab_idx: usize,
    pub rect: RectF,
    pub close_btn: RectF,
}

#[derive(Debug, Clone, Copy)]
pub struct ColumnHeaderLayout {
    pub column: SortColumn,
    pub rect: RectF,
    /// Draggable divider on the right edge of this column (`None` for the last column).
    pub divider_rect: Option<RectF>,
}

#[derive(Debug, Clone, Copy)]
pub struct ListRowLayout {
    pub visible_idx: usize,
    pub rect: RectF,
    pub pill_rect: RectF,
}

#[derive(Debug, Clone, Copy)]
pub struct IconCellLayout {
    pub visible_idx: usize,
    pub rect: RectF,
    pub icon_rect: RectF,
    pub label_rect: RectF,
}

#[derive(Debug, Clone)]
pub struct MillerColumnLayout {
    pub col_idx: usize,
    pub rect: RectF,
    pub divider_rect: RectF,
    pub rows: Vec<ListRowLayout>,
    /// Total scrollable height of this column's rows.
    pub content_height: f32,
    pub scrollbar_thumb: Option<RectF>,
}

#[derive(Debug, Clone, Copy)]
pub struct MillerInspectorLayout {
    pub rect: RectF,
    pub preview_rect: RectF,
    pub content_rect: RectF,
}

#[derive(Debug, Clone, Copy)]
pub struct PreviewInspectorLayout {
    pub rect: RectF,
    pub preview_rect: RectF,
    pub tag_dots: [RectF; 7],
    pub action_quick_look: RectF,
    pub action_open: RectF,
    pub action_copy_path: RectF,
    pub action_reveal: RectF,
}

#[derive(Debug, Clone, Copy)]
pub struct QuickLookLayout {
    pub sheet_rect: RectF,
    pub header_rect: RectF,
    pub close_btn: RectF,
    pub copy_path_btn: RectF,
    pub open_btn: RectF,
    pub body_rect: RectF,
    pub footer_rect: Option<RectF>,
    pub prev_page_btn: Option<RectF>,
    pub next_page_btn: Option<RectF>,
}

#[derive(Debug, Clone)]
pub struct PathBarSegmentLayout {
    pub seg_idx: usize,
    pub label: String,
    pub rect: RectF,
    pub is_drive: bool,
    pub is_last: bool,
}

#[derive(Debug, Clone)]
pub struct GoToFolderLayout {
    pub sheet_rect: RectF,
    pub title_rect: RectF,
    pub input_rect: RectF,
    pub go_btn: RectF,
    pub error_rect: Option<RectF>,
    pub suggestion_rows: Vec<RectF>,
    pub hint_rect: RectF,
}

#[derive(Debug, Clone)]
pub struct BatchRenameLayout {
    pub sheet_rect: RectF,
    pub title_rect: RectF,
    pub mode_track: RectF,
    pub mode_replace_btn: RectF,
    pub mode_add_btn: RectF,
    pub mode_format_btn: RectF,
    pub primary_label_rect: RectF,
    pub primary_input_rect: RectF,
    pub secondary_label_rect: Option<RectF>,
    pub secondary_input_rect: Option<RectF>,
    pub pos_track: Option<RectF>,
    pub pos_before_btn: Option<RectF>,
    pub pos_after_btn: Option<RectF>,
    pub preview_rect: RectF,
    pub cancel_btn: RectF,
    pub confirm_btn: RectF,
}

/// Complete frame layout computed from `FinderModel`, viewport size, DPI scale, and scroll offsets.
#[derive(Debug, Clone)]
pub struct FinderLayout {
    pub width: f32,
    pub height: f32,
    /// Window chrome & UI scale (strictly display DPI; never zoomed by content zoom).
    pub scale: f32,
    /// Content scale for files/folders (`dpi_scale * user_zoom_scale`).
    pub content_scale: f32,

    // Floating inset Liquid Glass sidebar
    pub sidebar_rect: RectF,
    pub sidebar_corner_radius: f32,
    pub sidebar_resize_handle: RectF,
    pub sidebar_scroll_viewport: RectF,
    pub sidebar_content_height: f32,
    pub chrome: ChromeLayout,
    pub traffic_lights: TrafficLightsLayout,
    pub sidebar_sections: Vec<SidebarSectionLayout>,

    // Top toolbar & optional tab bar
    pub toolbar: ToolbarLayout,
    pub tab_bar_rect: Option<RectF>,
    pub tabs: Vec<TabItemLayout>,
    pub new_tab_btn: Option<RectF>,

    // Main content area
    pub main_rect: RectF,
    pub list_header_rect: RectF,
    pub list_columns: [ColumnHeaderLayout; 4],
    pub content_viewport: RectF,
    pub path_bar_rect: Option<RectF>,
    pub path_segments: Vec<PathBarSegmentLayout>,
    pub path_bar_truncated: bool,
    pub status_bar_rect: RectF,

    // Virtualized active view geometry
    pub row_height: f32,
    pub miller_row_height: f32,
    pub list_rows: Vec<ListRowLayout>,
    pub icon_cells: Vec<IconCellLayout>,
    pub icon_grid_cols: usize,
    pub icon_size: f32,
    pub icon_cell_height: f32,
    pub miller_columns: Vec<MillerColumnLayout>,
    pub miller_inspector: Option<MillerInspectorLayout>,
    pub preview_inspector: Option<PreviewInspectorLayout>,
    pub content_total_height: f32,
    pub content_total_width: f32,
    pub scrollbar_track: RectF,
    pub scrollbar_thumb: Option<RectF>,

    // Quick Look, Go to Folder & Batch Rename floating modals
    pub quick_look: Option<QuickLookLayout>,
    pub go_to_folder: Option<GoToFolderLayout>,
    pub batch_rename: Option<BatchRenameLayout>,

    // Centered loading / error status card action button (`Cancel` or `Try Again`)
    pub status_card_rect: Option<RectF>,
    pub status_action_btn: Option<RectF>,
}

impl FinderLayout {
    pub fn compute(
        model: &FinderModel,
        width: f32,
        height: f32,
        dpi_scale: f32,
        sidebar_scroll: f32,
        content_scroll_y: f32,
        miller_scroll_x: f32,
    ) -> Self {
        let s = dpi_scale.clamp(0.75, 4.0);
        let zoom = model.config.user_zoom_scale.clamp(0.75, 2.0);
        let content_scale = (s * zoom).clamp(0.5, 8.0);
        let w = width.max(480.0);
        let h = height.max(320.0);

        // 1. Full-bleed macOS 27 Golden Gate translucent sidebar column (matches Settings & Calendar)
        let sidebar_w = (model.config.sidebar_width * s)
            .clamp(164.0 * s, (w * 0.38).max(168.0 * s))
            .round();
        let sidebar_rect = RectF::new(0.0, 0.0, sidebar_w, h);
        let sidebar_corner_radius = 0.0;
        let sidebar_resize_handle = RectF::new(
            sidebar_rect.right() - 4.0 * s,
            0.0,
            8.0 * s,
            h,
        );

        // Traffic lights & standardized chrome nestled in the top-left of the sidebar column.
        let main_x_preview = sidebar_rect.right();
        let main_w_preview = (w - main_x_preview).max(200.0);
        let toolbar_h_preview = (52.0 * s).round();
        let chrome = ChromeLayout::compute(
            w,
            h,
            s,
            ChromeStyle::SidebarIntegrated {
                sidebar_rect: ChromeRect::new(
                    sidebar_rect.x,
                    sidebar_rect.y,
                    sidebar_rect.width,
                    sidebar_rect.height,
                ),
                inset_x_dip: 15.0,
                inset_y_dip: 16.0,
                titlebar_rect: ChromeRect::new(main_x_preview, 0.0, main_w_preview, toolbar_h_preview),
            },
            WindowCapabilities::STANDARD,
            false,
            TrafficLightMetrics::MACOS_STANDARD,
        );
        let traffic_lights = chrome.traffic_lights;

        // Sidebar scrollable sections
        let sb_top = traffic_lights.close.bottom() + (18.0 * s).round();
        let sidebar_scroll_viewport = RectF::new(
            sidebar_rect.x,
            sb_top,
            sidebar_rect.width,
            (sidebar_rect.bottom() - sb_top - 8.0 * s).max(40.0),
        );
        let mut cursor_y = sidebar_scroll_viewport.y - sidebar_scroll;
        let mut sidebar_sections = Vec::with_capacity(model.sidebar_sections.len());
        // Rows and titles are as tall as macOS has them: 32, and the title low in its own.
        let item_h = (32.0 * s).round();
        let header_h = (17.0 * s).round();
        let item_pad_x = (10.0 * s).round();

        for (sec_idx, section) in model.sidebar_sections.iter().enumerate() {
            let title_h = if section.title.is_empty() { 0.0 } else { header_h };
            let title_rect = RectF::new(
                sidebar_rect.x + item_pad_x + (6.0 * s).round(),
                cursor_y + if title_h > 0.0 { item_h - header_h } else { 0.0 },
                (sidebar_rect.width - 2.0 * item_pad_x - (6.0 * s).round()).max(40.0),
                title_h,
            );
            if title_h > 0.0 {
                cursor_y += item_h;
            }

            let mut items = Vec::with_capacity(section.items.len());
            for item_idx in 0..section.items.len() {
                let rect = RectF::new(
                    sidebar_rect.x + item_pad_x,
                    cursor_y,
                    (sidebar_rect.width - item_pad_x * 2.0).max(40.0),
                    item_h,
                );
                items.push(SidebarItemLayout {
                    section_idx: sec_idx,
                    item_idx,
                    rect,
                });
                cursor_y += item_h;
            }
            sidebar_sections.push(SidebarSectionLayout {
                section_idx: sec_idx,
                title_rect,
                items,
            });
        }
        let sidebar_content_height = (cursor_y + sidebar_scroll - sidebar_scroll_viewport.y).max(0.0);

        // 2. Main right-side area & Top Golden Gate Toolbar
        let main_x = sidebar_rect.right();
        let main_w = (w - main_x).max(200.0);
        // macOS 27 toolbar metrics (`mako_ui::widgets::toolbar::ToolbarMetrics`).
        let px = |dip: f32| ToolbarMetrics::px(dip, s);
        let toolbar_h = px(ToolbarMetrics::HEIGHT);
        let toolbar_rect = RectF::new(main_x, 0.0, main_w, toolbar_h);

        let pill_h = px(ToolbarMetrics::ITEM);
        let pill_y = ((toolbar_h - pill_h) * 0.5).round();
        let cell_w = px(ToolbarMetrics::CELL);
        let nav_w = cell_w * 2.0;
        let nav_pill = RectF::new((main_x + 12.0 * s).round(), pill_y, nav_w, pill_h);
        let back_btn = RectF::new(nav_pill.x, nav_pill.y, cell_w, pill_h);
        let forward_btn = RectF::new(nav_pill.x + cell_w, nav_pill.y, cell_w, pill_h);

        // Right-aligned Golden Gate controls (right-to-left placement)
        let right_margin = px(ToolbarMetrics::EDGE);
        let btn_gap = px(ToolbarMetrics::GAP);
        let active_tab = model.active_tab();
        let search_w = if active_tab.search_active || !active_tab.search_query.is_empty() {
            (204.0 * s).min((main_w * 0.34).max(110.0 * s)).round()
        } else {
            pill_h
        };
        let search_pill = RectF::new(w - right_margin - search_w, pill_y, search_w, pill_h);
        let clear_h = (20.0 * s).round();
        let search_clear_btn = RectF::new(
            search_pill.right() - (24.0 * s).round(),
            (search_pill.center_y() - clear_h * 0.5).round(),
            (18.0 * s).round(),
            clear_h,
        );

        let action_btn_w = cell_w;
        let action_pill_w = action_btn_w * 3.0;
        let action_pill = RectF::new(
            search_pill.x - btn_gap - action_pill_w,
            pill_y,
            action_pill_w,
            pill_h,
        );
        let action_share_btn = RectF::new(action_pill.x, pill_y, action_btn_w, pill_h);
        let action_tag_btn = RectF::new(action_pill.x + action_btn_w, pill_y, action_btn_w, pill_h);
        let action_more_btn =
            RectF::new(action_pill.x + action_btn_w * 2.0, pill_y, action_btn_w, pill_h);

        // Golden Gate segmented View Switcher track (Icons | List | Columns)
        let seg_pad = px(ToolbarMetrics::SEGMENT_INSET);
        let view_seg_w = px(ToolbarMetrics::SEGMENT);
        let view_track_w = view_seg_w * 3.0 + seg_pad * 2.0;
        let view_track = RectF::new(
            action_pill.x - btn_gap - view_track_w,
            pill_y,
            view_track_w,
            pill_h,
        );
        // Each segment is a cell the full height of the track; its pill is inset when drawn.
        let view_icons_btn = RectF::new(view_track.x + seg_pad, pill_y, view_seg_w, pill_h);
        let view_list_btn = RectF::new(view_icons_btn.right(), pill_y, view_seg_w, pill_h);
        let view_columns_btn = RectF::new(view_list_btn.right(), pill_y, view_seg_w, pill_h);

        let title_x = nav_pill.right() + px(ToolbarMetrics::TITLE_GAP);
        let title_w = (view_track.x - title_x - 10.0 * s).max(40.0);
        let title_rect = RectF::new(title_x, pill_y, title_w, pill_h);

        let toolbar = ToolbarLayout {
            rect: toolbar_rect,
            nav_pill,
            back_btn,
            forward_btn,
            title_rect,
            view_track,
            view_icons_btn,
            view_list_btn,
            view_columns_btn,
            action_pill,
            action_share_btn,
            action_tag_btn,
            action_more_btn,
            search_pill,
            search_clear_btn,
        };

        // 3. Optional macOS Tab Strip (only shown when > 1 tab is open)
        let mut content_top = toolbar_rect.bottom();
        let mut tab_bar_rect = None;
        let mut tabs_layout = Vec::new();
        let mut new_tab_btn = None;
        if model.tabs.len() > 1 {
            let tb_h = (28.0 * s).round();
            let tb_rect = RectF::new(main_x + 8.0 * s, content_top, main_w - 16.0 * s, tb_h);
            let plus_w = (26.0 * s).round();
            let avail_w = (tb_rect.width - plus_w - 4.0 * s).max(60.0);
            let per_tab_w = (avail_w / model.tabs.len() as f32).max(64.0 * s);
            for i in 0..model.tabs.len() {
                let tx = tb_rect.x + (i as f32) * per_tab_w;
                let r = RectF::new(tx + 2.0 * s, tb_rect.y + 2.0 * s, (per_tab_w - 4.0 * s).max(24.0), tb_h - 4.0 * s);
                let close_sz = (14.0 * s).round();
                let close_btn = RectF::new(
                    r.x + 6.0 * s,
                    r.center_y() - close_sz * 0.5,
                    close_sz,
                    close_sz,
                );
                tabs_layout.push(TabItemLayout {
                    tab_idx: i,
                    rect: r,
                    close_btn,
                });
            }
            new_tab_btn = Some(RectF::new(
                tb_rect.right() - plus_w,
                tb_rect.y + 2.0 * s,
                plus_w,
                tb_h - 4.0 * s,
            ));
            tab_bar_rect = Some(tb_rect);
            content_top = tb_rect.bottom() + (2.0 * s).round();
        }

        // 4. Bottom Status Bar & optional Breadcrumb Path Bar directly above it
        let status_h = (24.0 * s).round();
        let status_bar_rect = RectF::new(main_x, h - status_h, main_w, status_h);
        let (path_bar_rect, path_segments, path_bar_truncated, content_bottom) =
            if model.config.show_path_bar {
                let pb_h = (26.0 * s).round();
                let pb_rect = RectF::new(main_x, status_bar_rect.y - pb_h, main_w, pb_h);
                let raw_segs = path_breadcrumbs(&active_tab.location, &model.drives);
                let pad_x = (12.0 * s).round();
                let chev_w = (14.0 * s).round();
                let ellipsis_w = (20.0 * s).round();
                let avail_w = (pb_rect.width - pad_x * 2.0).max(40.0);
                let seg_widths: Vec<f32> = raw_segs
                    .iter()
                    .map(|seg| {
                        let chars = seg.label.chars().count().clamp(1, 28) as f32;
                        let icon_w = (14.0 * s).round();
                        (icon_w + chars * (8.2 * s) + 18.0 * s)
                            .clamp(48.0 * s, (220.0 * s).min(avail_w))
                            .round()
                    })
                    .collect();

                // Fit from the right so the current folder and nearest parents always stay visible.
                let mut start_idx = raw_segs.len();
                let mut used_w = 0.0_f32;
                for idx in (0..raw_segs.len()).rev() {
                    let add = seg_widths[idx] + if idx + 1 < raw_segs.len() { chev_w } else { 0.0 };
                    let reserve = if idx > 0 { ellipsis_w + chev_w } else { 0.0 };
                    if used_w + add + reserve <= avail_w || start_idx == raw_segs.len() {
                        used_w += add;
                        start_idx = idx;
                    } else {
                        break;
                    }
                }
                let truncated = start_idx > 0;
                let mut cursor_x = pb_rect.x + pad_x + if truncated { ellipsis_w + chev_w } else { 0.0 };
                let pill_h = (20.0 * s).round();
                let pill_y = (pb_rect.center_y() - pill_h * 0.5).round();
                let mut layouts = Vec::with_capacity(raw_segs.len().saturating_sub(start_idx));
                for (i, seg) in raw_segs.iter().enumerate().skip(start_idx) {
                    let max_rem = (pb_rect.right() - pad_x - cursor_x).max(32.0 * s);
                    let w_pill = seg_widths[i].min(max_rem);
                    layouts.push(PathBarSegmentLayout {
                        seg_idx: i,
                        label: seg.label.clone(),
                        rect: RectF::new(cursor_x, pill_y, w_pill, pill_h),
                        is_drive: seg.is_drive,
                        is_last: i + 1 == raw_segs.len(),
                    });
                    cursor_x += w_pill + chev_w;
                }
                (Some(pb_rect), layouts, truncated, pb_rect.y)
            } else {
                (None, Vec::new(), false, status_bar_rect.y)
            };
        let main_rect = RectF::new(main_x, content_top, main_w, (content_bottom - content_top).max(40.0));

        // 4b. Optional Collapsible Right Preview / Inspector Pane (List & Icon Views)
        let (list_area_w, preview_inspector) =
            if model.config.show_preview_pane && model.config.view_mode != ViewMode::Columns && main_w >= 460.0 * s {
                let insp_w = (main_w * 0.28)
                    .clamp(216.0 * s, 360.0 * s)
                    .min((main_w - 220.0 * s).max(196.0 * s))
                    .round();
                let area_w = (main_w - insp_w).max(200.0 * s);
                let insp_rect = RectF::new(main_x + area_w, content_top, insp_w, main_rect.height);
                let prev_sz = (insp_w * 0.44)
                    .min((main_rect.height * 0.26).max(56.0 * s))
                    .min(insp_w - 36.0 * s)
                    .clamp(56.0 * s, 152.0 * s)
                    .round();
                let preview_rect = RectF::new(
                    (insp_rect.center_x() - prev_sz * 0.5).round(),
                    insp_rect.y + (20.0 * s).round(),
                    prev_sz,
                    prev_sz,
                );
                let pad = (16.0 * s).round();
                let rw = (insp_w - pad * 2.0).max(40.0);
                // Interactive 7-color tag row sits below title/subtitle + divider
                let tag_y = preview_rect.bottom() + (68.0 * s).round();
                let dot_sz = (18.0 * s).round();
                let dot_gap = ((rw - dot_sz * 7.0) / 6.0).clamp(2.0 * s, 10.0 * s);
                let total_dots_w = dot_sz * 7.0 + dot_gap * 6.0;
                let dot_x0 = (insp_rect.center_x() - total_dots_w * 0.5).round();
                let mut tag_dots = [RectF::new(0.0, 0.0, 0.0, 0.0); 7];
                for (i, slot) in tag_dots.iter_mut().enumerate() {
                    *slot = RectF::new(
                        dot_x0 + (i as f32) * (dot_sz + dot_gap),
                        tag_y,
                        dot_sz,
                        dot_sz,
                    );
                }
                // 2x2 Quick Actions pill row anchored cleanly near the bottom of the inspector
                let btn_h = (26.0 * s).round();
                let btn_gap = (6.0 * s).round();
                let btn_w = ((rw - btn_gap) * 0.5).floor();
                let row2_y = (insp_rect.bottom() - pad - btn_h).max(tag_y + dot_sz + 8.0 * s + btn_h + btn_gap);
                let row1_y = row2_y - btn_gap - btn_h;
                let action_quick_look = RectF::new(insp_rect.x + pad, row1_y, btn_w, btn_h);
                let action_open = RectF::new(action_quick_look.right() + btn_gap, row1_y, btn_w, btn_h);
                let action_copy_path = RectF::new(insp_rect.x + pad, row2_y, btn_w, btn_h);
                let action_reveal = RectF::new(action_copy_path.right() + btn_gap, row2_y, btn_w, btn_h);
                (
                    area_w,
                    Some(PreviewInspectorLayout {
                        rect: insp_rect,
                        preview_rect,
                        tag_dots,
                        action_quick_look,
                        action_open,
                        action_copy_path,
                        action_reveal,
                    }),
                )
            } else {
                (main_w, None)
            };

        // 5. List View Column Headers (Name flexes to fill remaining width cleanly)
        let list_header_h = if model.config.view_mode == ViewMode::List {
            (26.0 * s).round()
        } else {
            0.0
        };
        let list_header_rect = RectF::new(main_x, content_top, list_area_w, list_header_h);
        let row_inset_x = (10.0 * s).round();
        let inner_w = (list_area_w - row_inset_x * 2.0).max(200.0);

        let col_size_w = (model.config.list_column_widths[1] * s).min(inner_w * 0.22);
        let col_kind_w = (model.config.list_column_widths[2] * s).min(inner_w * 0.28);
        let col_date_w = (model.config.list_column_widths[3] * s).min(inner_w * 0.34);
        let col_name_w = (inner_w - col_size_w - col_kind_w - col_date_w).max(120.0 * s);

        let cx0 = main_x + row_inset_x;
        let cx1 = cx0 + col_name_w;
        let cx2 = cx1 + col_size_w;
        let cx3 = cx2 + col_kind_w;
        let div_w = (8.0 * s).round();
        let date_col = if model.active_sort().0 == SortColumn::DateAdded {
            SortColumn::DateAdded
        } else {
            SortColumn::Modified
        };
        let list_columns = [
            ColumnHeaderLayout {
                column: SortColumn::Name,
                rect: RectF::new(cx0, list_header_rect.y, col_name_w, list_header_h),
                divider_rect: Some(RectF::new(cx1 - div_w * 0.5, list_header_rect.y, div_w, list_header_h)),
            },
            ColumnHeaderLayout {
                column: SortColumn::Size,
                rect: RectF::new(cx1, list_header_rect.y, col_size_w, list_header_h),
                divider_rect: Some(RectF::new(cx2 - div_w * 0.5, list_header_rect.y, div_w, list_header_h)),
            },
            ColumnHeaderLayout {
                column: SortColumn::Kind,
                rect: RectF::new(cx2, list_header_rect.y, col_kind_w, list_header_h),
                divider_rect: Some(RectF::new(cx3 - div_w * 0.5, list_header_rect.y, div_w, list_header_h)),
            },
            ColumnHeaderLayout {
                column: date_col,
                rect: RectF::new(
                    cx3,
                    list_header_rect.y,
                    (list_header_rect.right() - row_inset_x - cx3).max(60.0),
                    list_header_h,
                ),
                divider_rect: None,
            },
        ];

        let content_viewport = RectF::new(
            main_x,
            list_header_rect.bottom(),
            list_area_w,
            (content_bottom - list_header_rect.bottom()).max(20.0),
        );

        // 6. Virtualized View Geometry (scaled by `content_scale` so zoom only affects files/folders)
        let row_height = (26.0 * content_scale).round().max((20.0 * s).round());
        let miller_row_height = (25.0 * content_scale).round().max((20.0 * s).round());
        let icon_size = (56.0 * content_scale)
            .round()
            .clamp((28.0 * s).round(), (160.0 * s).round());
        let icon_label_h = (34.0 * s).round();
        let icon_cell_height = (icon_size + 22.0 * s + icon_label_h).round();

        // Overlay vertical scrollbar for List / Icon views (thumb geometry shared with mako-ui drawing)
        let scrollbar_track = RectF::new(
            content_viewport.right() - (9.0 * s).round(),
            content_viewport.y + (4.0 * s).round(),
            (9.0 * s).round(),
            (content_viewport.height - 8.0 * s).max(12.0),
        );

        // 7. Quick Look Floating Glass Modal
        let quick_look = model.quick_look.as_ref().map(|ql| {
            let sw = (w * 0.72).clamp(420.0 * s, 960.0 * s).min(w - 48.0 * s);
            let sh = (h * 0.76).clamp(300.0 * s, 720.0 * s).min(h - 48.0 * s);
            let sheet_rect = RectF::new(((w - sw) * 0.5).round(), ((h - sh) * 0.5).round(), sw.round(), sh.round());
            let hdr_h = (40.0 * s).round();
            let header_rect = RectF::new(sheet_rect.x, sheet_rect.y, sheet_rect.width, hdr_h);
            let close_sz = (24.0 * s).round();
            let close_btn = RectF::new(
                sheet_rect.x + (12.0 * s).round(),
                header_rect.center_y() - close_sz * 0.5,
                close_sz,
                close_sz,
            );
            let open_w = (96.0 * s).round();
            let open_h = (24.0 * s).round();
            let open_btn = RectF::new(
                sheet_rect.right() - open_w - (12.0 * s).round(),
                header_rect.center_y() - open_h * 0.5,
                open_w,
                open_h,
            );
            let copy_w = (88.0 * s).round();
            let copy_path_btn = RectF::new(
                open_btn.x - copy_w - (8.0 * s).round(),
                header_rect.center_y() - open_h * 0.5,
                copy_w,
                open_h,
            );
            let has_footer = matches!(
                ql.content,
                QuickLookContent::Image { .. } | QuickLookContent::PdfPage { .. }
            );
            let footer_h = if has_footer { (32.0 * s).round() } else { 0.0 };
            let footer_rect = has_footer.then_some(RectF::new(
                sheet_rect.x,
                sheet_rect.bottom() - footer_h,
                sheet_rect.width,
                footer_h,
            ));
            let (prev_page_btn, next_page_btn) =
                if let (Some(fr), QuickLookContent::PdfPage { page_count, .. }) =
                    (footer_rect, &ql.content)
                    && *page_count > 1
                {
                    let nav_sz = (24.0 * s).round();
                    let span_half = (68.0 * s).round();
                    let prev = RectF::new(
                        fr.center_x() - span_half - nav_sz,
                        fr.center_y() - nav_sz * 0.5,
                        nav_sz,
                        nav_sz,
                    );
                    let next = RectF::new(
                        fr.center_x() + span_half,
                        fr.center_y() - nav_sz * 0.5,
                        nav_sz,
                        nav_sz,
                    );
                    (Some(prev), Some(next))
                } else {
                    (None, None)
                };
            let body_rect = RectF::new(
                sheet_rect.x + (14.0 * s).round(),
                header_rect.bottom() + (10.0 * s).round(),
                (sheet_rect.width - 28.0 * s).max(40.0),
                (sheet_rect.height - hdr_h - footer_h - 24.0 * s).max(40.0),
            );
            QuickLookLayout {
                sheet_rect,
                header_rect,
                close_btn,
                copy_path_btn,
                open_btn,
                body_rect,
                footer_rect,
                prev_page_btn,
                next_page_btn,
            }
        });

        // 7b. Go to Folder Floating Glass Sheet (`Ctrl+Shift+G` / `Ctrl+L`)
        let go_to_folder = model.go_to_folder.as_ref().map(|gtf| {
            let sw = (w * 0.56).clamp(420.0 * s, 600.0 * s).min(w - 40.0 * s).round();
            let pad = (16.0 * s).round();
            let title_h = (22.0 * s).round();
            let input_h = (32.0 * s).round();
            let go_w = (68.0 * s).round();
            let gap = (8.0 * s).round();
            let err_h = if gtf.error.is_some() { (20.0 * s).round() } else { 0.0 };
            let row_h = (26.0 * s).round();
            let sug_count = gtf.suggestions.len().min(6);
            let sug_h = if sug_count > 0 {
                (sug_count as f32) * row_h + (8.0 * s).round()
            } else {
                0.0
            };
            let hint_h = (18.0 * s).round();
            let sh = (pad + title_h + gap + input_h + err_h + sug_h + gap + hint_h + pad)
                .min(h - 48.0 * s)
                .round();
            let sx = ((w - sw) * 0.5).round();
            let sy = (toolbar_rect.bottom() + 26.0 * s)
                .min((h - sh - 20.0 * s).max(16.0 * s))
                .round();
            let sheet_rect = RectF::new(sx, sy, sw, sh);
            let inner_x = sx + pad;
            let inner_w = (sw - pad * 2.0).max(80.0);
            let title_rect = RectF::new(inner_x, sy + pad, inner_w, title_h);
            let input_y = title_rect.bottom() + gap;
            let input_rect = RectF::new(inner_x, input_y, (inner_w - go_w - gap).max(80.0), input_h);
            let go_btn = RectF::new(input_rect.right() + gap, input_y, go_w, input_h);
            let mut cur_y = input_rect.bottom() + (4.0 * s).round();
            let error_rect = gtf.error.as_ref().map(|_| {
                let r = RectF::new(inner_x, cur_y, inner_w, err_h);
                cur_y = r.bottom() + (2.0 * s).round();
                r
            });
            let mut suggestion_rows = Vec::with_capacity(sug_count);
            if sug_count > 0 {
                cur_y += (4.0 * s).round();
                for _ in 0..sug_count {
                    let r = RectF::new(inner_x, cur_y, inner_w, row_h);
                    suggestion_rows.push(r);
                    cur_y += row_h;
                }
            }
            let hint_rect = RectF::new(
                inner_x,
                sheet_rect.bottom() - pad - hint_h,
                inner_w,
                hint_h,
            );
            GoToFolderLayout {
                sheet_rect,
                title_rect,
                input_rect,
                go_btn,
                error_rect,
                suggestion_rows,
                hint_rect,
            }
        });

        // 7c. Batch Rename Floating Glass Sheet (`F2` on 2+ selected items)
        let batch_rename = model.batch_rename.as_ref().map(|br| {
            let sw = (w * 0.56).clamp(430.0 * s, 560.0 * s).min(w - 40.0 * s).round();
            let pad = (18.0 * s).round();
            let title_h = (22.0 * s).round();
            let mode_h = (28.0 * s).round();
            let label_h = (16.0 * s).round();
            let input_h = (30.0 * s).round();
            let gap = (10.0 * s).round();
            let preview_h = (22.0 * s).round();
            let btn_h = (30.0 * s).round();
            let sh = (pad
                + title_h
                + gap
                + mode_h
                + gap
                + label_h
                + (4.0 * s).round()
                + input_h
                + gap
                + label_h
                + (4.0 * s).round()
                + input_h
                + gap
                + preview_h
                + gap
                + btn_h
                + pad)
                .min(h - 40.0 * s)
                .round();
            let sx = ((w - sw) * 0.5).round();
            let sy = ((h - sh) * 0.45).max(16.0 * s).round();
            let sheet_rect = RectF::new(sx, sy, sw, sh);
            let inner_x = sx + pad;
            let inner_w = (sw - pad * 2.0).max(80.0);

            let title_rect = RectF::new(inner_x, sy + pad, inner_w, title_h);
            let mode_track = RectF::new(inner_x, title_rect.bottom() + gap, inner_w, mode_h);
            let seg_pad = (2.0 * s).round();
            let seg_w = ((inner_w - seg_pad * 2.0) / 3.0).floor();
            let seg_h = (mode_h - seg_pad * 2.0).max(14.0);
            let mode_replace_btn = RectF::new(mode_track.x + seg_pad, mode_track.y + seg_pad, seg_w, seg_h);
            let mode_add_btn = RectF::new(mode_replace_btn.right(), mode_track.y + seg_pad, seg_w, seg_h);
            let mode_format_btn = RectF::new(
                mode_add_btn.right(),
                mode_track.y + seg_pad,
                (mode_track.right() - seg_pad - mode_add_btn.right()).max(24.0),
                seg_h,
            );

            let primary_label_rect = RectF::new(inner_x, mode_track.bottom() + gap, inner_w, label_h);
            let primary_input_rect =
                RectF::new(inner_x, primary_label_rect.bottom() + (4.0 * s).round(), inner_w, input_h);

            let row2_y = primary_input_rect.bottom() + gap;
            let (secondary_label_rect, secondary_input_rect, pos_track, pos_before_btn, pos_after_btn) =
                if br.mode == BatchRenameMode::AddText {
                    let pt = RectF::new(inner_x, row2_y + label_h + (4.0 * s).round(), inner_w, input_h);
                    let half = ((inner_w - seg_pad * 2.0) * 0.5).floor();
                    let ph = (input_h - seg_pad * 2.0).max(14.0);
                    let before = RectF::new(pt.x + seg_pad, pt.y + seg_pad, half, ph);
                    let after = RectF::new(
                        before.right(),
                        pt.y + seg_pad,
                        (pt.right() - seg_pad - before.right()).max(24.0),
                        ph,
                    );
                    (None, None, Some(pt), Some(before), Some(after))
                } else {
                    let lbl = RectF::new(inner_x, row2_y, inner_w, label_h);
                    let inp = RectF::new(inner_x, lbl.bottom() + (4.0 * s).round(), inner_w, input_h);
                    (Some(lbl), Some(inp), None, None, None)
                };

            let row2_bottom = secondary_input_rect
                .or(pos_track)
                .map_or(primary_input_rect.bottom(), |r| r.bottom());
            let preview_rect = RectF::new(inner_x, row2_bottom + gap, inner_w, preview_h);
            let btn_y = sheet_rect.bottom() - pad - btn_h;
            let confirm_w = (104.0 * s).round();
            let cancel_w = (96.0 * s).round();
            let confirm_btn = RectF::new(inner_x + inner_w - confirm_w, btn_y, confirm_w, btn_h);
            let cancel_btn = RectF::new(confirm_btn.x - (8.0 * s).round() - cancel_w, btn_y, cancel_w, btn_h);

            BatchRenameLayout {
                sheet_rect,
                title_rect,
                mode_track,
                mode_replace_btn,
                mode_add_btn,
                mode_format_btn,
                primary_label_rect,
                primary_input_rect,
                secondary_label_rect,
                secondary_input_rect,
                pos_track,
                pos_before_btn,
                pos_after_btn,
                preview_rect,
                cancel_btn,
                confirm_btn,
            }
        });

        // 8. Centered Loading / Connection Error status card button (`Cancel` or `Try Again`)
        let (status_card_rect, status_action_btn) =
            if active_tab.load_error.is_some() || (active_tab.is_loading && active_tab.visible_len() == 0) {
                let cw = (360.0 * s).min(content_viewport.width - 32.0 * s).max(200.0 * s);
                let ch = (158.0 * s).min(content_viewport.height - 24.0 * s).max(110.0 * s);
                let card = RectF::new(
                    (content_viewport.center_x() - cw * 0.5).round(),
                    (content_viewport.center_y() - ch * 0.5).round(),
                    cw.round(),
                    ch.round(),
                );
                let bw = (116.0 * s).round();
                let bh = (30.0 * s).round();
                let btn = RectF::new(
                    (card.center_x() - bw * 0.5).round(),
                    card.bottom() - bh - (18.0 * s).round(),
                    bw,
                    bh,
                );
                (Some(card), Some(btn))
            } else {
                (None, None)
            };

        let mut layout = Self {
            width: w,
            height: h,
            scale: s,
            content_scale,
            sidebar_rect,
            sidebar_corner_radius,
            sidebar_resize_handle,
            sidebar_scroll_viewport,
            sidebar_content_height,
            chrome,
            traffic_lights,
            sidebar_sections,
            toolbar,
            tab_bar_rect,
            tabs: tabs_layout,
            new_tab_btn,
            main_rect,
            list_header_rect,
            list_columns,
            content_viewport,
            path_bar_rect,
            path_segments,
            path_bar_truncated,
            status_bar_rect,
            row_height,
            miller_row_height,
            list_rows: Vec::new(),
            icon_cells: Vec::new(),
            icon_grid_cols: 1,
            icon_size,
            icon_cell_height,
            miller_columns: Vec::new(),
            miller_inspector: None,
            preview_inspector,
            content_total_height: 0.0,
            content_total_width: content_viewport.width,
            scrollbar_track,
            scrollbar_thumb: None,
            quick_look,
            go_to_folder,
            batch_rename,
            status_card_rect,
            status_action_btn,
        };
        layout.place_content(model, content_scroll_y, miller_scroll_x);
        layout
    }

    /// Places the files at these offsets, and the scrollbar with them. All that a scroll changes:
    /// the sidebar, the toolbar, the tabs and the path bar stay as they are.
    pub fn place_content(
        &mut self,
        model: &FinderModel,
        content_scroll_y: f32,
        miller_scroll_x: f32,
    ) {
        let s = self.scale;
        let active_tab = model.active_tab();
        let content_viewport = self.content_viewport;
        let (row_height, miller_row_height) = (self.row_height, self.miller_row_height);
        let (icon_size, icon_cell_height) = (self.icon_size, self.icon_cell_height);
        let row_inset_x = (10.0 * s).round();
        let icon_label_h = (34.0 * s).round();
        let icon_cell_w = (icon_size + 52.0 * s).round();
        // The room these had is used again: this runs at every frame of a scroll.
        let mut list_rows = std::mem::take(&mut self.list_rows);
        list_rows.clear();
        let mut icon_cells = std::mem::take(&mut self.icon_cells);
        icon_cells.clear();
        let mut miller_columns = std::mem::take(&mut self.miller_columns);
        miller_columns.clear();
        let mut miller_inspector = None;
        let mut icon_grid_cols = 1usize;
        let mut content_total_height = 0.0_f32;
        let mut content_total_width = content_viewport.width;

        match model.config.view_mode {
            ViewMode::List => {
                let total = active_tab.visible_len();
                content_total_height = (total as f32) * row_height + (12.0 * s).round();
                let (start, end) = visible_index_range(
                    total,
                    content_scroll_y,
                    content_viewport.height,
                    row_height,
                    2,
                );
                list_rows.reserve(end.saturating_sub(start));
                for vis_idx in start..end {
                    let y = content_viewport.y + (vis_idx as f32) * row_height - content_scroll_y + (2.0 * s).round();
                    let rect = RectF::new(content_viewport.x, y, content_viewport.width, row_height);
                    let pill_rect = RectF::new(
                        content_viewport.x + row_inset_x,
                        y + 1.0,
                        (content_viewport.width - row_inset_x * 2.0 - 8.0 * s).max(80.0),
                        (row_height - 2.0).max(16.0),
                    );
                    list_rows.push(ListRowLayout {
                        visible_idx: vis_idx,
                        rect,
                        pill_rect,
                    });
                }
            }
            ViewMode::Icons => {
                let total = active_tab.visible_len();
                let pad_x = (16.0 * s).round();
                let pad_y = (12.0 * s).round();
                let avail_w = (content_viewport.width - pad_x * 2.0 - 8.0 * s).max(icon_cell_w);
                icon_grid_cols = (avail_w / icon_cell_w).floor().max(1.0) as usize;
                let total_rows = total.div_ceil(icon_grid_cols);
                content_total_height = (total_rows as f32) * icon_cell_height + pad_y * 2.0;

                let (row_start, row_end) = visible_index_range(
                    total_rows,
                    content_scroll_y,
                    content_viewport.height,
                    icon_cell_height,
                    1,
                );
                let cell_spacing_x = avail_w / icon_grid_cols as f32;
                let icon_sz = icon_size;
                for r in row_start..row_end {
                    let cy = content_viewport.y + pad_y + (r as f32) * icon_cell_height - content_scroll_y;
                    for c in 0..icon_grid_cols {
                        let vis_idx = r * icon_grid_cols + c;
                        if vis_idx >= total {
                            break;
                        }
                        let cx = content_viewport.x + pad_x + (c as f32) * cell_spacing_x;
                        let cell_rect = RectF::new(cx, cy, cell_spacing_x, icon_cell_height);
                        let icon_rect = RectF::new(
                            (cell_rect.center_x() - icon_sz * 0.5).round(),
                            cy + (8.0 * s).round(),
                            icon_sz,
                            icon_sz,
                        );
                        let label_rect = RectF::new(
                            cell_rect.x + 6.0 * s,
                            icon_rect.bottom() + (6.0 * s).round(),
                            (cell_rect.width - 12.0 * s).max(24.0),
                            icon_label_h,
                        );
                        icon_cells.push(IconCellLayout {
                            visible_idx: vis_idx,
                            rect: cell_rect,
                            icon_rect,
                            label_rect,
                        });
                    }
                }
            }
            ViewMode::Columns => {
                let col_w = (model.config.miller_column_width * s).round();
                let cols_w = (active_tab.miller_columns.len() as f32) * col_w;
                let mut x = content_viewport.x - miller_scroll_x;
                let col_row_h = miller_row_height;
                for (col_idx, col) in active_tab.miller_columns.iter().enumerate() {
                    let col_rect = RectF::new(x, content_viewport.y, col_w, content_viewport.height);
                    let divider_rect = RectF::new(col_rect.right() - 4.0 * s, content_viewport.y, 8.0 * s, content_viewport.height);
                    let mut rows = Vec::new();
                    if col_rect.right() >= content_viewport.x && col_rect.x <= content_viewport.right() {
                        let (start, end) = visible_index_range(
                            col.entries.len(),
                            col.scroll.offset(),
                            col_rect.height,
                            col_row_h,
                            2,
                        );
                        for i in start..end {
                            let ry = col_rect.y + 4.0 * s + (i as f32) * col_row_h - col.scroll.offset();
                            let r = RectF::new(col_rect.x, ry, col_rect.width, col_row_h);
                            let pill = RectF::new(col_rect.x + 6.0 * s, ry + 1.0, (col_rect.width - 12.0 * s).max(20.0), (col_row_h - 2.0).max(16.0));
                            rows.push(ListRowLayout {
                                visible_idx: i,
                                rect: r,
                                pill_rect: pill,
                            });
                        }
                    }
                    let col_total_h = (col.entries.len() as f32) * col_row_h + 10.0 * s;
                    let thumb = overlay_scrollbar_thumb(
                        col_rect,
                        col.scroll.offset(),
                        (col_total_h - col_rect.height).max(0.0),
                        true,
                        s,
                    );
                    miller_columns.push(MillerColumnLayout {
                        col_idx,
                        rect: col_rect,
                        divider_rect,
                        rows,
                        content_height: col_total_h,
                        scrollbar_thumb: thumb,
                    });
                    x += col_w;
                }

                // Right-most File Inspector / Preview column when a non-directory file is selected
                let selected_is_file = active_tab
                    .active_entry_for_view(ViewMode::Columns)
                    .is_some_and(|e| !e.is_dir);
                if selected_is_file {
                    let min_insp_w = (260.0 * s)
                        .min(content_viewport.width.max(180.0 * s))
                        .round();
                    let remaining_w = (content_viewport.width - cols_w).max(0.0);
                    let insp_w = remaining_w.max(min_insp_w).round();
                    let insp_rect = RectF::new(x, content_viewport.y, insp_w, content_viewport.height);

                    let pad = (insp_w * 0.06).clamp(16.0 * s, 32.0 * s).round();
                    let max_content_w = (540.0 * s).round();
                    let content_w = (insp_w - pad * 2.0).clamp(40.0, max_content_w).round();
                    let content_x = (insp_rect.center_x() - content_w * 0.5).round();

                    let icon_gap = (16.0 * s).round();
                    let meta_block_h = (184.0 * s).round();
                    let min_top_pad = (12.0 * s).round();
                    let avail_prev_h = (insp_rect.height - min_top_pad - meta_block_h).max(48.0 * s);
                    let target_by_w = (content_w * 0.44).round();
                    let target_by_h = (insp_rect.height * 0.34).round();
                    let prev_sz = target_by_w
                        .min(target_by_h)
                        .min(avail_prev_h)
                        .clamp((56.0 * s).round(), (208.0 * s).round())
                        .min((insp_rect.height - min_top_pad * 2.0).max(32.0 * s))
                        .round();

                    let total_block_h = prev_sz + meta_block_h;
                    let extra_h = (insp_rect.height - total_block_h).max(0.0);
                    let top_pad = (min_top_pad + extra_h * 0.22).min((64.0 * s).round()).round();
                    let preview_rect = RectF::new(
                        (insp_rect.center_x() - prev_sz * 0.5).round(),
                        insp_rect.y + top_pad,
                        prev_sz,
                        prev_sz,
                    );
                    let content_y = preview_rect.bottom() + icon_gap;
                    let content_rect = RectF::new(
                        content_x,
                        content_y,
                        content_w,
                        (insp_rect.bottom() - content_y).max(0.0),
                    );
                    miller_inspector = Some(MillerInspectorLayout {
                        rect: insp_rect,
                        preview_rect,
                        content_rect,
                    });
                }
                content_total_width = (cols_w + miller_inspector.map_or(0.0, |i| i.rect.width))
                    .max(content_viewport.width);
            }
        }

        self.scrollbar_thumb = if matches!(model.config.view_mode, ViewMode::List | ViewMode::Icons) {
            overlay_scrollbar_thumb(
                content_viewport,
                content_scroll_y,
                (content_total_height - content_viewport.height).max(0.0),
                true,
                s,
            )
        } else {
            None
        };
        self.list_rows = list_rows;
        self.icon_cells = icon_cells;
        self.icon_grid_cols = icon_grid_cols;
        self.miller_columns = miller_columns;
        self.miller_inspector = miller_inspector;
        self.content_total_height = content_total_height;
        self.content_total_width = content_total_width;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use finder_core::{FinderConfig, FinderLocation, TagStore};
    use std::path::PathBuf;

    #[test]
    fn visible_index_range_handles_huge_lists() {
        let (s, e) = visible_index_range(100_000, 52_000.0, 650.0, 26.0, 2);
        assert_eq!(s, 1998);
        assert!(e - s <= 32);
    }

    #[test]
    fn layout_invariants_hold_across_sizes_and_dpis() {
        let model = FinderModel::new(
            FinderConfig::default(),
            TagStore::new(),
            FinderLocation::Directory(PathBuf::from(r"C:\Users\Deon")),
            0,
        );
        for &(w, h, dpi) in &[(800.0, 520.0, 1.0), (1280.0, 800.0, 1.25), (1920.0, 1080.0, 1.5)] {
            let l = FinderLayout::compute(&model, w, h, dpi, 0.0, 0.0, 0.0);
            assert!(l.sidebar_rect.width >= 160.0);
            assert!(l.content_viewport.width > 100.0);
            assert!(l.content_viewport.height > 100.0);
            assert!(l.toolbar.search_pill.right() <= w);
            assert!(l.status_bar_rect.bottom() <= h + 0.5);
        }
    }

    #[test]
    fn miller_inspector_molds_to_window_across_sizes_columns_and_dpis() {
        use finder_core::{FileEntry, MillerColumn, SortColumn, SortOrder};
        use shell_ports::FsEntryRaw;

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
        let video = FileEntry::from_raw(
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
                extension: "mp4".to_string(),
            },
            Vec::new(),
        );
        model
            .active_tab_mut()
            .set_entries(vec![video], SortColumn::Name, SortOrder::Asc, true, None);
        model.active_tab_mut().select_miller_entry(0, 0);

        // 1. Wide window: inspector fills the entire remaining width (no 360px cap!)
        let med = FinderLayout::compute(&model, 1100.0, 620.0, 1.0, 0.0, 0.0, 0.0);
        let med_insp = med.miller_inspector.expect("miller inspector present");
        assert!(
            med_insp.rect.width > 500.0,
            "expected inspector to expand beyond 360px, got {}",
            med_insp.rect.width
        );
        assert!(
            (med_insp.rect.right() - med.content_viewport.right()).abs() <= 1.0,
            "inspector should flush-fill right edge of viewport"
        );
        assert!(
            (med_insp.preview_rect.center_x() - med_insp.rect.center_x()).abs() <= 1.0,
            "preview icon should be centered in full inspector width"
        );
        assert!(
            (med_insp.content_rect.center_x() - med_insp.rect.center_x()).abs() <= 1.0,
            "metadata content block should be centered in inspector"
        );

        // 2. Larger / maximized window: pane grows further, preview grows, content stays readable
        let wide = FinderLayout::compute(&model, 1920.0, 1080.0, 1.0, 0.0, 0.0, 0.0);
        let wide_insp = wide.miller_inspector.expect("wide inspector");
        assert!(wide_insp.rect.width > med_insp.rect.width + 500.0);
        assert!((wide_insp.rect.right() - wide.content_viewport.right()).abs() <= 1.0);
        assert!(wide_insp.preview_rect.width > med_insp.preview_rect.width);
        assert!(wide_insp.content_rect.width <= 540.5);

        // 3. Short window: preview shrinks gracefully so content stays inside pane
        let short = FinderLayout::compute(&model, 1100.0, 340.0, 1.0, 0.0, 0.0, 0.0);
        let short_insp = short.miller_inspector.expect("short inspector");
        assert!(short_insp.preview_rect.width < med_insp.preview_rect.width);
        assert!(short_insp.preview_rect.bottom() < short_insp.rect.bottom());
        assert!(short_insp.content_rect.y > short_insp.preview_rect.bottom());

        // 4. Multiple DPIs (100%, 150%, 200%) keep all rects inside inspector
        for &dpi in &[1.0_f32, 1.5, 2.0] {
            let l = FinderLayout::compute(&model, 1280.0 * dpi, 760.0 * dpi, dpi, 0.0, 0.0, 0.0);
            let insp = l.miller_inspector.expect("dpi inspector");
            assert!(insp.preview_rect.x >= insp.rect.x);
            assert!(insp.preview_rect.right() <= insp.rect.right());
            assert!(insp.content_rect.x >= insp.rect.x);
            assert!(insp.content_rect.right() <= insp.rect.right());
            assert!((insp.rect.right() - l.content_viewport.right()).abs() <= 1.0);
        }

        // 5. Many open columns overflow horizontally while preserving minimum readable width
        for i in 1..=4 {
            let mut col = MillerColumn::new(PathBuf::from(format!(r"C:\Users\Deon\Sub{i}")));
            if i == 4 {
                col.entries = model.active_tab().entries.clone();
                col.selected_index = Some(0);
            }
            model.active_tab_mut().miller_columns.push(col);
        }
        model.active_tab_mut().active_miller_col = 4;
        let overflow = FinderLayout::compute(&model, 960.0, 600.0, 1.0, 0.0, 0.0, 0.0);
        let ov_insp = overflow.miller_inspector.expect("overflow inspector");
        assert!(ov_insp.rect.width >= 260.0);
        assert!(overflow.content_total_width > overflow.content_viewport.width);
    }

    #[test]
    fn preview_inspector_scales_with_window_and_stays_in_bounds() {
        let cfg = FinderConfig {
            show_preview_pane: true,
            ..Default::default()
        };
        let model = FinderModel::new(
            cfg,
            TagStore::new(),
            FinderLocation::Directory(PathBuf::from(r"C:\Users\Deon")),
            0,
        );
        let narrow = FinderLayout::compute(&model, 760.0, 520.0, 1.0, 0.0, 0.0, 0.0);
        let wide = FinderLayout::compute(&model, 1440.0, 860.0, 1.0, 0.0, 0.0, 0.0);
        let n_insp = narrow.preview_inspector.expect("narrow preview inspector");
        let w_insp = wide.preview_inspector.expect("wide preview inspector");
        assert!(w_insp.rect.width > n_insp.rect.width);
        assert!(w_insp.preview_rect.width > n_insp.preview_rect.width);

        let short = FinderLayout::compute(&model, 900.0, 360.0, 1.0, 0.0, 0.0, 0.0);
        let s_insp = short.preview_inspector.expect("short preview inspector");
        assert!(s_insp.preview_rect.width <= n_insp.preview_rect.width);

        // However short the window, the buttons never climb over the tags.
        for height in [240.0, 300.0, 360.0, 520.0] {
            let l = FinderLayout::compute(&model, 900.0, height, 1.0, 0.0, 0.0, 0.0);
            let insp = l.preview_inspector.expect("preview inspector");
            assert!(insp.action_quick_look.y >= insp.tag_dots[0].bottom(), "at {height}");
        }
    }

    #[test]
    fn a_sidebar_title_takes_a_row_and_no_title_takes_none() {
        for s in [1.0f32, 1.25, 1.5, 2.0] {
            let place = FinderLocation::Directory(PathBuf::from(r"C:\Files"));
            let mut model = FinderModel::new(FinderConfig::default(), TagStore::new(), place, 0);
            model.rebuild_sidebar(&[], Vec::new());
            let l = FinderLayout::compute(&model, 1140.0 * s, 700.0 * s, s, 0.0, 0.0, 0.0);
            let row = (32.0 * s).round();
            assert_eq!(l.sidebar_sections[0].title_rect.height, 0.0);
            assert_eq!(l.sidebar_sections[0].items[0].rect.y, l.sidebar_scroll_viewport.y);
            let mut below = l.sidebar_scroll_viewport.y;
            for (i, section) in l.sidebar_sections.iter().enumerate() {
                if i > 0 {
                    let title = section.title_rect;
                    assert!(title.y >= below && title.bottom() <= below + row, "{i} at {s}");
                    below += row;
                }
                for item in &section.items {
                    assert_eq!((item.rect.y, item.rect.height), (below, row));
                    below += row;
                }
            }
        }
    }

    #[test]
    fn scrolling_in_place_gives_what_a_whole_layout_gives() {
        use finder_core::{FileEntry, SortColumn, SortOrder};
        use shell_ports::FsEntryRaw;

        let entries: Vec<FileEntry> = (0..400)
            .map(|i| {
                let name = format!("file {i:03}.txt");
                let raw = FsEntryRaw {
                    path: PathBuf::from(r"C:\Files").join(&name),
                    name,
                    is_dir: false,
                    is_hidden: false,
                    is_system: false,
                    is_symlink: false,
                    size_bytes: 10,
                    modified_unix_secs: 1_700_000_000,
                    created_unix_secs: 1_700_000_000,
                    extension: "txt".to_string(),
                };
                FileEntry::from_raw(raw, Vec::new())
            })
            .collect();
        for view_mode in [ViewMode::List, ViewMode::Icons, ViewMode::Columns] {
            for show_preview_pane in [false, true] {
                let config = FinderConfig { view_mode, show_preview_pane, ..Default::default() };
                let place = FinderLocation::Directory(PathBuf::from(r"C:\Files"));
                let mut model = FinderModel::new(config, TagStore::new(), place, 0);
                model.active_tab_mut().set_entries(
                    entries.clone(),
                    SortColumn::Name,
                    SortOrder::Asc,
                    true,
                    None,
                );
                for dpi in [1.0, 1.25] {
                    let at = |y, x| FinderLayout::compute(&model, 1100.0, 640.0, dpi, 0.0, y, x);
                    let mut layout = at(0.0, 0.0);
                    for (y, x) in [(37.5, 12.0), (900.0, 0.0), (3.0, 4.0)] {
                        layout.place_content(&model, y, x);
                        assert_eq!(format!("{layout:?}"), format!("{:?}", at(y, x)));
                    }
                }
            }
        }
    }
}
