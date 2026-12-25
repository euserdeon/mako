//! Responsive pixel-accurate macOS Tahoe Finder layout and viewport virtualization.

use finder_core::{
    BatchRenameMode, FinderLocation, FinderModel, FinderTab, PickerMode, QuickLookContent, SidebarIconKind,
    SortColumn, ViewMode, path_breadcrumbs,
};
pub use mako_chrome::TrafficLightsLayout;
use mako_chrome::{ChromeLayout, ChromeRect, ChromeStyle, TrafficLightMetrics, WindowCapabilities};
use mako_ui::widgets::scrollbar::overlay_scrollbar_thumb;
use mako_ui::widgets::toolbar::ToolbarMetrics;
use shell_core::i18n::finder_strings;
use shell_ui::RectF;

use crate::repaint::{Slide, overlap};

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

/// [`visible_index_range`] of a group whose first row is `-scroll_offset` below the top.
fn seen_of_group(total: usize, scroll_offset: f32, viewport_height: f32, row_height: f32, overscan: usize) -> (usize, usize) {
    // What lies under the top has only what is left of the view.
    let view = viewport_height + scroll_offset.min(0.0);
    visible_index_range(total, scroll_offset, view, row_height, overscan)
}

/// Puts one group after another, each with its heading and as high as `height_of` its files, and
/// says where the last ends.
fn place_groups(
    tab: &FinderTab,
    heading: f32,
    height_of: impl Fn(usize) -> f32,
    places: &mut Vec<GroupPlace>,
) -> f32 {
    if tab.groups.is_empty() {
        places.push(GroupPlace { start: 0, len: tab.visible_len(), top: 0.0 });
        return height_of(tab.visible_len());
    }
    let mut top = 0.0;
    for group in &tab.groups {
        places.push(GroupPlace { start: group.start, len: group.len, top });
        top += heading + height_of(group.len);
    }
    top
}

/// The columns of the list after the name. The files' own date gives way to the one they are
/// sorted by, when that has no column.
fn list_columns_shown(model: &FinderModel) -> Vec<SortColumn> {
    let mut shown = model.config.list_columns.clone();
    let sorted = model.active_sort().0;
    if sorted.is_date()
        && !shown.contains(&sorted)
        && let Some(date) = shown.iter_mut().find(|column| **column == SortColumn::Modified)
    {
        *date = sorted;
    }
    shown
}

/// Two lines of a name, and one more of what the file is.
fn icon_label_height(model: &FinderModel, s: f32) -> f32 {
    let lines = if model.config.show_item_info { 34.0 + 15.0 } else { 34.0 };
    (lines * s * model.config.text_scale()).round()
}

#[derive(Debug, Clone)]
pub struct SidebarItemLayout {
    pub section_idx: usize,
    pub item_idx: usize,
    pub rect: RectF,
    /// The button that ejects the row's disk.
    pub eject: Option<RectF>,
}

/// The gallery: the chosen file, large, its name, and the row with all of them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GalleryLayout {
    pub stage: RectF,
    pub name: RectF,
    pub strip: RectF,
    /// How far from the next each file in the row is.
    pub cell: f32,
}

impl GalleryLayout {
    fn of(room: RectF, content_scale: f32, s: f32) -> Self {
        let cell = (64.0 * content_scale).min(room.height * 0.4).round();
        let strip_h = cell + (20.0 * s).round();
        let strip = RectF::new(room.x, room.bottom() - strip_h, room.width, strip_h);
        let name_h = (30.0 * s).round();
        let name = RectF::new(room.x, strip.y - name_h, room.width, name_h);
        let (side, top) = ((24.0 * s).round(), (20.0 * s).round());
        let stage = RectF::new(
            room.x + side,
            room.y + top,
            (room.width - side * 2.0).max(1.0),
            (name.y - room.y - top - (8.0 * s).round()).max(1.0),
        );
        Self { stage, name, strip, cell }
    }

    /// How wide the row is with `files` in it.
    fn length(&self, files: usize) -> f32 {
        files as f32 * self.cell + self.margin() * 2.0
    }

    fn margin(&self) -> f32 {
        (self.cell * 0.2).round()
    }

    /// Where a file is in the row, from the row's start.
    pub fn place_of(&self, visible_idx: usize) -> f32 {
        self.margin() + visible_idx as f32 * self.cell
    }
}

#[derive(Debug, Clone)]
pub struct SidebarSectionLayout {
    pub section_idx: usize,
    pub title_rect: RectF,
    /// Where a click on the title folds the section.
    pub title_row: RectF,
    /// The part of the section that is seen while it opens or folds.
    pub seen: Option<RectF>,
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
    pub view_gallery_btn: RectF,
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

/// The heading of a group of files.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroupHeadingLayout {
    pub group: usize,
    pub rect: RectF,
}

/// Where the files of a group begin, from the top of them all.
#[derive(Debug, Clone, Copy, PartialEq)]
struct GroupPlace {
    start: usize,
    len: usize,
    top: f32,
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
    /// The icon of a place that is not a folder.
    pub icon: Option<SidebarIconKind>,
    pub is_last: bool,
}

/// What a button of the strip does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StripDeed {
    EmptyTrash,
    /// Searches all the disks.
    SearchAll,
    /// Searches the folder the search came from.
    SearchHere,
    FilterSearch,
    SaveSearch,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StripButton {
    pub deed: StripDeed,
    pub label: String,
    pub rect: RectF,
    /// It is the one chosen of those beside it.
    pub chosen: bool,
}

/// The strip over the files where what is on show is no folder.
#[derive(Debug, Clone, PartialEq)]
pub struct StripLayout {
    pub rect: RectF,
    pub title: String,
    pub title_rect: RectF,
    pub buttons: Vec<StripButton>,
}

impl StripLayout {
    /// The one for what `model` has on show, if it has one.
    fn of(model: &FinderModel, rect: RectF, s: f32) -> Option<Self> {
        let (tab, t) = (model.active_tab(), finder_strings());
        let height = (24.0 * s).round();
        let y = (rect.center_y() - height * 0.5).round();
        let gap = (6.0 * s).round();
        let mut buttons = Vec::new();
        let mut right = rect.right() - gap;
        let mut at_the_end = |deed, label: &str| {
            let (label, width) = cut_to(label, rect.width * 0.4, s);
            right -= width;
            buttons.push(StripButton { deed, label, rect: RectF::new(right, y, width, height), chosen: false });
            right -= gap;
            right
        };
        let left = rect.x + (8.0 * s).round();
        match &tab.location {
            FinderLocation::Trash => {
                let end = at_the_end(StripDeed::EmptyTrash, t.empty);
                let title_rect = RectF::new(left, rect.y, (end - left).max(0.0), rect.height);
                Some(Self { rect, title: tab.title(), title_rect, buttons })
            }
            FinderLocation::Search { root, query, filter } => {
                let mut end = at_the_end(StripDeed::FilterSearch, filter.label().as_deref().unwrap_or(t.search_filter));
                let everywhere = root.as_os_str().is_empty();
                let home = if everywhere { tab.search_home.as_ref() } else { Some(root) };
                let here = home.map(|folder| FinderLocation::Directory(folder.clone()).title());
                let title_w = (wide_enough(t.search_in, s) - 20.0 * s).round();
                let all_w = wide_enough(t.this_pc, s);
                let saved = model.config.saved_searches.iter().any(|search| {
                    search.root == *root && search.query == *query && search.filter == *filter
                });
                // Where there is no room for all, the word goes first and then the least needed.
                let least = left + all_w + gap + here.as_ref().map_or(0.0, |_| 70.0 * s);
                if !saved && end - gap - wide_enough(t.search_save, s) > least {
                    end = at_the_end(StripDeed::SaveSearch, t.search_save);
                }
                let title_w = if least + title_w + gap <= end { title_w } else { 0.0 };
                let mut x = left + title_w + if title_w > 0.0 { gap } else { 0.0 };
                buttons.push(StripButton {
                    deed: StripDeed::SearchAll,
                    label: t.this_pc.to_string(),
                    rect: RectF::new(x, y, all_w, height),
                    chosen: everywhere,
                });
                x += all_w + gap;
                if let Some(here) = here.filter(|_| end - x >= 60.0 * s) {
                    let (label, width) = cut_to(&here, end - x, s);
                    let rect = RectF::new(x, y, width, height);
                    buttons.push(StripButton { deed: StripDeed::SearchHere, label, rect, chosen: !everywhere });
                }
                let title_rect = RectF::new(left, rect.y, title_w, rect.height);
                Some(Self { rect, title: t.search_in.to_string(), title_rect, buttons })
            }
            _ => None,
        }
    }

    pub fn button(&self, deed: StripDeed) -> Option<&StripButton> {
        self.buttons.iter().find(|button| button.deed == deed)
    }
}

/// As much of `label` as a button no wider than `room` can say, and how wide that one is.
fn cut_to(label: &str, room: f32, scale: f32) -> (String, f32) {
    let whole = wide_enough(label, scale);
    if whole <= room {
        return (label.to_string(), whole);
    }
    let letters = ((room / scale - 28.0) / 7.6).floor().max(2.0) as usize - 1;
    let cut: String = label.chars().take(letters).collect();
    let cut = format!("{}\u{2026}", cut.trim_end());
    let width = wide_enough(&cut, scale).min(room);
    (cut, width)
}

/// The width of a button that says `label`, in any of the languages.
fn wide_enough(label: &str, scale: f32) -> f32 {
    ((label.chars().count() as f32 * 7.6 + 28.0) * scale).round()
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

/// Bottom action footer bar shown when Finder runs as a modal Open/Save/Folder picker.
#[derive(Debug, Clone, Copy)]
pub struct PickerFooterLayout {
    pub rect: RectF,
    pub name_label_rect: Option<RectF>,
    pub name_input_rect: Option<RectF>,
    pub error_rect: Option<RectF>,
    pub new_folder_btn: Option<RectF>,
    pub filter_btn: Option<RectF>,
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
    /// Between the toolbar and the files, where what is on show is no folder.
    pub strip: Option<StripLayout>,
    pub tabs: Vec<TabItemLayout>,
    pub new_tab_btn: Option<RectF>,

    // Main content area
    pub main_rect: RectF,
    pub list_header_rect: RectF,
    /// The name first; the others are the user's choice.
    pub list_columns: Vec<ColumnHeaderLayout>,
    pub content_viewport: RectF,
    pub path_bar_rect: Option<RectF>,
    pub path_segments: Vec<PathBarSegmentLayout>,
    pub path_bar_truncated: bool,
    pub status_bar_rect: RectF,
    /// The track of the size of the icons, in the status bar.
    pub icon_size_track: Option<RectF>,
    pub picker_footer: Option<PickerFooterLayout>,

    // Virtualized active view geometry
    pub row_height: f32,
    pub miller_row_height: f32,
    pub list_rows: Vec<ListRowLayout>,
    pub icon_cells: Vec<IconCellLayout>,
    pub gallery: Option<GalleryLayout>,
    pub group_headings: Vec<GroupHeadingLayout>,
    /// Every group, on screen or not; one of them all when the files are not grouped.
    group_places: Vec<GroupPlace>,
    /// How high the heading of a group is; 0 when the files are not grouped.
    heading_height: f32,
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
    /// The offsets the files were placed at: of the view, across the columns, and of each column.
    pub(crate) placed_at: (f32, f32, Vec<f32>),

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
        let shows_sidebar = model.config.show_sidebar;
        let sidebar_w = if shows_sidebar {
            (model.config.sidebar_width * s).clamp(164.0 * s, (w * 0.38).max(168.0 * s)).round()
        } else {
            0.0
        };
        let sidebar_rect = RectF::new(0.0, 0.0, sidebar_w, h);
        let sidebar_corner_radius = 0.0;
        let sidebar_resize_handle = RectF::new(
            sidebar_rect.right() - 4.0 * s,
            0.0,
            if shows_sidebar { 8.0 * s } else { 0.0 },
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
        let sidebar_scroll = sidebar_scroll.round();
        let mut cursor_y = sidebar_scroll_viewport.y - sidebar_scroll;
        let mut sidebar_sections = Vec::with_capacity(model.sidebar_sections.len());
        // Rows and titles are as tall as macOS has them: 32, and the title low in its own.
        let item_h = (32.0 * s).round();
        let header_h = (17.0 * s).round();
        let item_pad_x = (10.0 * s).round();

        let shown_sections = if shows_sidebar { model.sidebar_sections.as_slice() } else { &[] };
        for (sec_idx, section) in shown_sections.iter().enumerate() {
            let title_h = if section.title.is_empty() { 0.0 } else { header_h };
            let title_rect = RectF::new(
                sidebar_rect.x + item_pad_x + (6.0 * s).round(),
                cursor_y + if title_h > 0.0 { item_h - header_h } else { 0.0 },
                (sidebar_rect.width - 2.0 * item_pad_x - (6.0 * s).round()).max(40.0),
                title_h,
            );
            let title_row = RectF::new(
                sidebar_rect.x + item_pad_x,
                cursor_y,
                (sidebar_rect.width - item_pad_x * 2.0).max(40.0),
                if title_h > 0.0 { item_h } else { 0.0 },
            );
            cursor_y += title_row.height;

            let open = model.section_open(section.key);
            let (top, height) = (cursor_y, (section.items.len() as f32 * item_h * open).round());
            let shown = if open > 0.0 { section.items.as_slice() } else { &[] };
            let mut items = Vec::with_capacity(shown.len());
            for (item_idx, item) in shown.iter().enumerate() {
                let rect = RectF::new(
                    sidebar_rect.x + item_pad_x,
                    cursor_y,
                    (sidebar_rect.width - item_pad_x * 2.0).max(40.0),
                    item_h,
                );
                let side = (22.0 * s).round();
                let eject = item.icon.has_eject().then(|| {
                    let x = rect.right() - side - (5.0 * s).round();
                    RectF::new(x, rect.y + ((item_h - side) * 0.5).round(), side, side)
                });
                items.push(SidebarItemLayout {
                    section_idx: sec_idx,
                    item_idx,
                    rect,
                    eject,
                });
                cursor_y += item_h;
            }
            cursor_y = top + height;
            let seen = (open < 1.0).then(|| RectF::new(sidebar_rect.x, top, sidebar_rect.width, height));
            sidebar_sections.push(SidebarSectionLayout { section_idx: sec_idx, title_rect, title_row, seen, items });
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
        // With no sidebar the window's buttons are on the toolbar, and it begins after them.
        let nav_x = if shows_sidebar { main_x + 12.0 * s } else { traffic_lights.group_rect.right() + 16.0 * s };
        let nav_pill = RectF::new(nav_x.round(), pill_y, nav_w, pill_h);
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

        // Golden Gate segmented View Switcher track (Icons | List | Columns | Gallery)
        let seg_pad = px(ToolbarMetrics::SEGMENT_INSET);
        let view_seg_w = px(ToolbarMetrics::SEGMENT);
        let view_track_w = view_seg_w * 4.0 + seg_pad * 2.0;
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
        let view_gallery_btn = RectF::new(view_columns_btn.right(), pill_y, view_seg_w, pill_h);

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
            view_gallery_btn,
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
        if model.tabs.len() > 1 || model.config.show_tab_bar {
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

        // The strip that says what is on show where it is no folder, with what is done to all of it.
        let strip_rect = RectF::new(main_x + 8.0 * s, content_top, main_w - 16.0 * s, (34.0 * s).round());
        let strip = StripLayout::of(model, strip_rect, s);
        if strip.is_some() {
            content_top = strip_rect.bottom();
        }

        // 4. Bottom Status Bar (or modal Picker Footer) & optional Breadcrumb Path Bar above it
        let (status_bar_rect, picker_footer, footer_top) = if let Some(ref picker) = model.picker {
            let is_save = picker.mode == PickerMode::SaveFile;
            let footer_h = if is_save {
                (90.0 * s).round()
            } else {
                (52.0 * s).round()
            };
            let rect = RectF::new(main_x, h - footer_h, main_w, footer_h);
            let pad_x = (14.0 * s).round();
            let gap = (8.0 * s).round();
            let btn_h = (28.0 * s).round();
            let action_y = rect.bottom() - (12.0 * s).round() - btn_h;

            let confirm_w = (96.0 * s).round();
            let cancel_w = (88.0 * s).round();
            let confirm_btn = RectF::new(rect.right() - pad_x - confirm_w, action_y, confirm_w, btn_h);
            let cancel_btn = RectF::new(confirm_btn.x - gap - cancel_w, action_y, cancel_w, btn_h);

            let mut left_x = rect.x + pad_x;
            let new_folder_btn = matches!(picker.mode, PickerMode::SaveFile | PickerMode::PickFolder)
                .then(|| {
                    let nf_w = (108.0 * s).round();
                    let r = RectF::new(left_x, action_y, nf_w, btn_h);
                    left_x = r.right() + gap;
                    r
                });
            let filter_btn = (picker.mode != PickerMode::PickFolder && !picker.filters.is_empty())
                .then(|| {
                    let avail = (cancel_btn.x - gap - left_x).max(0.0);
                    let fw = (196.0 * s).min(avail).round();
                    (fw >= 76.0 * s).then(|| {
                        let r = RectF::new(left_x, action_y, fw, btn_h);
                        left_x = r.right() + gap;
                        r
                    })
                })
                .flatten();

            let (name_label_rect, name_input_rect) = if is_save {
                let row_y = rect.y + (10.0 * s).round();
                let input_h = (28.0 * s).round();
                let lbl_w = (86.0 * s).round();
                let lbl = RectF::new(rect.x + pad_x, row_y, lbl_w, input_h);
                let inp_x = lbl.right() + gap;
                let inp_w = (rect.right() - pad_x - inp_x).max(100.0 * s);
                (Some(lbl), Some(RectF::new(inp_x, row_y, inp_w, input_h)))
            } else {
                (None, None)
            };

            let error_rect = picker.validation_error.and_then(|_| {
                let avail = (cancel_btn.x - gap - left_x).max(0.0);
                (avail >= 60.0 * s).then_some(RectF::new(left_x, action_y, avail, btn_h))
            });

            let footer = PickerFooterLayout {
                rect,
                name_label_rect,
                name_input_rect,
                error_rect,
                new_folder_btn,
                filter_btn,
                cancel_btn,
                confirm_btn,
            };
            (RectF::new(main_x, h, main_w, 0.0), Some(footer), rect.y)
        } else {
            let status_h = if model.config.show_status_bar { (24.0 * s).round() } else { 0.0 };
            let sb = RectF::new(main_x, h - status_h, main_w, status_h);
            (sb, None, sb.y)
        };
        let has_track = picker_footer.is_none()
            && model.config.show_status_bar
            && model.config.view_mode == ViewMode::Icons
            && main_w >= 380.0 * s;
        let icon_size_track = has_track.then(|| {
            let (width, height) = ((92.0 * s).round(), (3.0 * s).round().max(2.0));
            let x = status_bar_rect.right() - width - (18.0 * s).round();
            RectF::new(x, (status_bar_rect.center_y() - height * 0.5).round(), width, height)
        });
        let (path_bar_rect, path_segments, path_bar_truncated, content_bottom) =
            if model.config.show_path_bar {
                let pb_h = (26.0 * s).round();
                let pb_rect = RectF::new(main_x, footer_top - pb_h, main_w, pb_h);
                let raw_segs = path_breadcrumbs(&active_tab.location, &model.drives);
                let pad_x = (12.0 * s).round();
                let chev_w = (14.0 * s).round();
                let ellipsis_w = (20.0 * s).round();
                let avail_w = (pb_rect.width - pad_x * 2.0).max(40.0);
                let seg_widths: Vec<f32> = raw_segs
                    .iter()
                    .map(|seg| {
                        // The icon, the name in the size it is drawn, and the room around them.
                        let name = mako_ui::typeface::about_wide(&seg.label, (11.5 * s).round());
                        (name + 30.0 * s).min((220.0 * s).min(avail_w)).round()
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
                        icon: match seg.location {
                            FinderLocation::Trash => Some(SidebarIconKind::Trash),
                            FinderLocation::Search { .. } => Some(SidebarIconKind::SmartFolder),
                            _ => seg.is_drive.then_some(SidebarIconKind::Drive),
                        },
                        is_last: i + 1 == raw_segs.len(),
                    });
                    cursor_x += w_pill + chev_w;
                }
                (Some(pb_rect), layouts, truncated, pb_rect.y)
            } else {
                (None, Vec::new(), false, footer_top)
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

        let shown = list_columns_shown(model);
        // However many there are, the name keeps its room.
        let most = if shown.len() > 3 { 3.0 / shown.len() as f32 } else { 1.0 };
        let widths: Vec<f32> = shown
            .iter()
            .map(|&column| {
                let part = match column {
                    SortColumn::Size => 0.22,
                    column if column.is_date() => 0.34,
                    _ => 0.28,
                };
                (model.config.list_column_width(column) * s).min(inner_w * part * most)
            })
            .collect();
        let col_name_w = widths.iter().fold(inner_w, |left, width| left - width).max(120.0 * s);
        let div_w = (8.0 * s).round();
        let mut list_columns = Vec::with_capacity(shown.len() + 1);
        let mut x = main_x + row_inset_x;
        for (place, column) in std::iter::once(SortColumn::Name).chain(shown.iter().copied()).enumerate() {
            let is_last = place == shown.len();
            let width = match place.checked_sub(1) {
                _ if is_last => (list_header_rect.right() - row_inset_x - x).max(60.0),
                Some(at) => widths[at],
                None => col_name_w,
            };
            let right = x + width;
            list_columns.push(ColumnHeaderLayout {
                column,
                rect: RectF::new(x, list_header_rect.y, width, list_header_h),
                divider_rect: (!is_last)
                    .then_some(RectF::new(right - div_w * 0.5, list_header_rect.y, div_w, list_header_h)),
            });
            x = right;
        }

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
        let icon_label_h = icon_label_height(model, s);
        let gap = 22.0 * s * model.config.grid_spacing;
        let icon_cell_height = if model.config.labels_on_the_right {
            (icon_size.max(icon_label_h) + gap).round()
        } else {
            (icon_size + gap + icon_label_h).round()
        };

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
            strip,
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
            icon_size_track,
            picker_footer,
            row_height,
            miller_row_height,
            list_rows: Vec::new(),
            icon_cells: Vec::new(),
            gallery: None,
            group_headings: Vec::new(),
            group_places: Vec::new(),
            heading_height: 0.0,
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
            placed_at: (0.0, 0.0, Vec::new()),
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
        // A list goes by whole pixels: between two of them the stripes are blurred over both while
        // the letters stay on one, and a row trembles against itself all the way.
        let (content_scroll_y, miller_scroll_x) = (content_scroll_y.round(), miller_scroll_x.round());
        let s = self.scale;
        let active_tab = model.active_tab();
        let content_viewport = self.content_viewport;
        let (row_height, miller_row_height) = (self.row_height, self.miller_row_height);
        let (icon_size, icon_cell_height) = (self.icon_size, self.icon_cell_height);
        let row_inset_x = (10.0 * s).round();
        let icon_label_h = icon_label_height(model, s);
        let on_the_right = model.config.labels_on_the_right;
        let beside = if on_the_right { 132.0 * s * model.config.text_scale() } else { 0.0 };
        let icon_cell_w = (icon_size + 52.0 * s * model.config.grid_spacing + beside).round();
        // The room these had is used again: this runs at every frame of a scroll.
        let mut list_rows = std::mem::take(&mut self.list_rows);
        list_rows.clear();
        let mut icon_cells = std::mem::take(&mut self.icon_cells);
        icon_cells.clear();
        let mut miller_columns = std::mem::take(&mut self.miller_columns);
        miller_columns.clear();
        let mut group_headings = std::mem::take(&mut self.group_headings);
        group_headings.clear();
        let mut group_places = std::mem::take(&mut self.group_places);
        group_places.clear();
        let heading_h = if active_tab.groups.is_empty() { 0.0 } else { (30.0 * s).round() };
        self.gallery = None;
        let mut miller_inspector = None;
        let mut icon_grid_cols = 1usize;
        let mut content_total_height = 0.0_f32;
        let mut content_total_width = content_viewport.width;

        match model.config.view_mode {
            ViewMode::List => {
                let end = place_groups(active_tab, heading_h, |files| files as f32 * row_height, &mut group_places);
                content_total_height = end + (12.0 * s).round();
                let view_h = content_viewport.height;
                for (group, place) in group_places.iter().enumerate() {
                    let from = content_viewport.y + place.top - content_scroll_y;
                    if heading_h > 0.0 && from < content_viewport.bottom() && from + heading_h > content_viewport.y {
                        let rect = RectF::new(content_viewport.x, from, content_viewport.width, heading_h);
                        group_headings.push(GroupHeadingLayout { group, rect });
                    }
                    let files_top = place.top + heading_h;
                    let (start, end) = seen_of_group(place.len, content_scroll_y - files_top, view_h, row_height, 2);
                    list_rows.reserve(end.saturating_sub(start));
                    for row in start..end {
                        let y = content_viewport.y + (files_top + (row as f32) * row_height) - content_scroll_y
                            + (2.0 * s).round();
                        let rect = RectF::new(content_viewport.x, y, content_viewport.width, row_height);
                        let pill_rect = RectF::new(
                            content_viewport.x + row_inset_x,
                            y + 1.0,
                            (content_viewport.width - row_inset_x * 2.0 - 8.0 * s).max(80.0),
                            (row_height - 2.0).max(16.0),
                        );
                        list_rows.push(ListRowLayout {
                            visible_idx: place.start + row,
                            rect,
                            pill_rect,
                        });
                    }
                }
            }
            ViewMode::Icons => {
                let pad_x = (16.0 * s).round();
                let pad_y = (12.0 * s).round();
                let avail_w = (content_viewport.width - pad_x * 2.0 - 8.0 * s).max(icon_cell_w);
                icon_grid_cols = (avail_w / icon_cell_w).floor().max(1.0) as usize;
                let cols = icon_grid_cols;
                let height_of = |files: usize| files.div_ceil(cols) as f32 * icon_cell_height;
                let end = place_groups(active_tab, heading_h, height_of, &mut group_places);
                content_total_height = end + pad_y * 2.0;

                let view_h = content_viewport.height;
                let cell_spacing_x = avail_w / icon_grid_cols as f32;
                let icon_sz = icon_size;
                for (group, place) in group_places.iter().enumerate() {
                    let from = content_viewport.y + place.top - content_scroll_y;
                    if heading_h > 0.0 && from < content_viewport.bottom() && from + heading_h > content_viewport.y {
                        let rect = RectF::new(content_viewport.x, from, content_viewport.width, heading_h);
                        group_headings.push(GroupHeadingLayout { group, rect });
                    }
                    let files_top = place.top + heading_h;
                    let rows = place.len.div_ceil(cols);
                    let (row_start, row_end) =
                        seen_of_group(rows, content_scroll_y - files_top, view_h, icon_cell_height, 1);
                    for r in row_start..row_end {
                        let cy = content_viewport.y + pad_y + (files_top + (r as f32) * icon_cell_height)
                            - content_scroll_y;
                        for c in 0..cols {
                            let in_group = r * cols + c;
                            if in_group >= place.len {
                                break;
                            }
                            let cx = content_viewport.x + pad_x + (c as f32) * cell_spacing_x;
                            let cell_rect = RectF::new(cx, cy, cell_spacing_x, icon_cell_height);
                            let (icon_rect, label_rect) = if on_the_right {
                                let icon_rect = RectF::new(
                                    (cx + 10.0 * s).round(),
                                    (cell_rect.center_y() - icon_sz * 0.5).round(),
                                    icon_sz,
                                    icon_sz,
                                );
                                let x = icon_rect.right() + (12.0 * s).round();
                                let y = (cell_rect.center_y() - icon_label_h * 0.5).round();
                                let width = (cell_rect.right() - 6.0 * s - x).max(24.0);
                                (icon_rect, RectF::new(x, y, width, icon_label_h))
                            } else {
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
                                (icon_rect, label_rect)
                            };
                            icon_cells.push(IconCellLayout {
                                visible_idx: place.start + in_group,
                                rect: cell_rect,
                                icon_rect,
                                label_rect,
                            });
                        }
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
                            let ry = col_rect.y + 4.0 * s + (i as f32) * col_row_h - col.scroll.offset().round();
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
            ViewMode::Gallery => {
                let gallery = GalleryLayout::of(content_viewport, self.content_scale, s);
                let (strip, cell, files) = (gallery.strip, gallery.cell, active_tab.visible_len());
                content_total_height = content_viewport.height;
                content_total_width = gallery.length(files).max(strip.width);
                // A few of them stand in the middle.
                let slack = ((strip.width - gallery.length(files)) * 0.5).max(0.0).round();
                let left = strip.x + slack - miller_scroll_x;
                let first = ((strip.x - left - gallery.margin()) / cell).floor().max(0.0) as usize;
                let end = ((strip.right() - left) / cell).ceil().max(0.0) as usize;
                let gap = (6.0 * s).round();
                for visible_idx in first..end.min(files) {
                    let x = left + gallery.place_of(visible_idx);
                    let rect = RectF::new(x, strip.y + (6.0 * s).round(), cell, cell);
                    let icon_rect = RectF::new(rect.x + gap, rect.y + gap, cell - gap * 2.0, cell - gap * 2.0);
                    icon_cells.push(IconCellLayout { visible_idx, rect, icon_rect, label_rect: gallery.name });
                }
                self.gallery = Some(gallery);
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
        self.group_headings = group_headings;
        self.group_places = group_places;
        self.heading_height = heading_h;
        self.icon_grid_cols = icon_grid_cols;
        self.miller_columns = miller_columns;
        self.miller_inspector = miller_inspector;
        self.content_total_height = content_total_height;
        self.content_total_width = content_total_width;
        self.placed_at.0 = content_scroll_y;
        self.placed_at.1 = miller_scroll_x;
        self.placed_at.2.clear();
        self.placed_at.2.extend(active_tab.miller_columns.iter().map(|col| col.scroll.offset().round()));
    }

    /// [`Self::place_content`], and how it moved the files that were on the screen. `None` when
    /// they did not just go somewhere else.
    pub fn scroll_content(&mut self, model: &FinderModel, content_scroll_y: f32, miller_scroll_x: f32) -> Option<Vec<Slide>> {
        let (y, x, columns) = std::mem::take(&mut self.placed_at);
        self.place_content(model, content_scroll_y, miller_scroll_x);
        let (down, across) = ((y - self.placed_at.0) as i32, (x - self.placed_at.1) as i32);
        let view = self.content_viewport;
        let mut slides = match model.config.view_mode {
            ViewMode::List | ViewMode::Icons => vec![Slide { area: view, dx: 0, dy: down }],
            ViewMode::Gallery => vec![Slide { area: self.gallery?.strip, dx: across, dy: 0 }],
            ViewMode::Columns => {
                if columns.len() != self.miller_columns.len() {
                    return None;
                }
                let of_columns = self.miller_columns.iter().zip(columns).zip(&self.placed_at.2);
                let slides = of_columns.filter_map(|((column, before), now)| {
                    Some(Slide { area: overlap(column.rect, view)?, dx: 0, dy: (before - now) as i32 })
                });
                // The columns are where they went across to by now, so that comes first.
                std::iter::once(Slide { area: view, dx: across, dy: 0 }).chain(slides).collect()
            }
        };
        slides.retain(|slide| (slide.dx, slide.dy) != (0, 0));
        Some(slides)
    }

    /// The group a file is in, and its place in it.
    fn in_group(&self, visible_idx: usize) -> (GroupPlace, usize) {
        let after = self.group_places.partition_point(|place| place.start <= visible_idx);
        let first = GroupPlace { start: 0, len: usize::MAX, top: 0.0 };
        let place = after.checked_sub(1).map_or(first, |at| self.group_places[at]);
        (place, visible_idx - place.start)
    }

    /// Where the row of a file begins and ends in the list or among the icons, from the top of
    /// them all, on screen or not.
    pub fn span_of(&self, view: ViewMode, visible_idx: usize) -> (f32, f32) {
        let (place, at) = self.in_group(visible_idx);
        let (row, height) = match view {
            ViewMode::Icons => (at / self.icon_grid_cols.max(1), self.icon_cell_height),
            _ => (at, self.row_height),
        };
        let top = place.top + self.heading_height + row as f32 * height;
        (top, top + height)
    }

    /// How many files on the one in the row under (or over) this one's is, in the icons. Across
    /// a heading it is the one in the same column, or the last of a row that is shorter.
    pub fn icon_row_step(&self, visible_idx: usize, down: bool) -> usize {
        let cols = self.icon_grid_cols.max(1);
        let (place, at) = self.in_group(visible_idx);
        let column = at % cols;
        if down {
            if at / cols < (place.len.max(1) - 1) / cols {
                return cols.min(place.len - 1 - at);
            }
            let next = self.group_places.iter().find(|next| next.start > visible_idx);
            return next.map_or(cols, |next| next.start + column.min(next.len - 1) - visible_idx);
        }
        if at >= cols {
            return cols;
        }
        let before = self.group_places.iter().rev().find(|before| before.start + before.len <= place.start);
        before.filter(|before| before.len > 0).map_or(cols, |before| {
            let row = (before.len - 1) / cols * cols;
            visible_idx - (before.start + (row + column).min(before.len - 1))
        })
    }

    /// The place of a file in its group, which the stripes of the list go by.
    pub fn place_in_group(&self, visible_idx: usize) -> usize {
        self.in_group(visible_idx).1
    }

    /// Whether the files are already where these offsets put them.
    pub fn is_placed_at(&self, model: &FinderModel, content_scroll_y: f32, miller_scroll_x: f32) -> bool {
        let (y, x, columns) = &self.placed_at;
        *y == content_scroll_y.round()
            && *x == miller_scroll_x.round()
            && columns.iter().copied().eq(model.active_tab().miller_columns.iter().map(|col| col.scroll.offset().round()))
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
                accessed_unix_secs: 0,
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
                    accessed_unix_secs: 0,
                    extension: "txt".to_string(),
                };
                FileEntry::from_raw(raw, Vec::new())
            })
            .collect();
        for view_mode in ViewMode::ALL {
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
