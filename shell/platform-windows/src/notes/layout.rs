//! Geometry, hit-testing, and keyboard Tab order for Mako Notes (3-pane & compact 2-pane).

use mako_chrome::{
    ChromeLayout, ChromeStyle, TrafficLightMetrics, TrafficLightsLayout, WindowCapabilities,
};
use mako_ui::geom::RectF;
use mako_ui::widgets::chrome::NavButton;
use mako_ui::widgets::toolbar::ToolbarMetrics;
use notes_core::{
    DateBucket, FolderId, NoteId, SearchQuickFilter, SidebarSelection, SystemView, ViewMode,
};

pub(super) const SIDEBAR_MIN_DIP: f32 = 180.0;
pub(super) const SIDEBAR_MAX_DIP: f32 = 360.0;
pub(super) const LIST_MIN_DIP: f32 = 220.0;
pub(super) const LIST_MAX_DIP: f32 = 440.0;
pub(super) const COMPACT_BREAKPOINT_DIP: f32 = 760.0;
pub(super) const SIDEBAR_ROW_H_DIP: f32 = 28.0;
pub(super) const NOTE_CARD_H_DIP: f32 = 74.0;
pub(super) const NOTE_CARD_GAP_DIP: f32 = 4.0;
pub(super) const BUCKET_HEADER_H_DIP: f32 = 28.0;
pub(super) const EDITOR_MAX_TEXT_W_DIP: f32 = 760.0;

/// Every interactive hit target inside the Notes window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Hit {
    ToggleSidebar,
    NewFolder,
    SidebarItem(SidebarSelection),
    TagChip(String),
    ListMore,
    SortToggle,
    NoteRow(NoteId),
    Nav(NavButton),
    NewNote,
    FormatAa,
    Checklist,
    Table,
    Attach,
    Markup,
    Share,
    EditorMore,
    Search,
    SearchClear,
    Timestamp,
    SplitterSidebar,
    SplitterList,
    EditorBody,
    #[allow(dead_code)]
    ChecklistBox(usize),
    #[allow(dead_code)]
    CollapseChevron(usize),
    FindInput,
    FindPrev,
    FindNext,
    FindToggleReplace,
    FindClose,
    ReplaceInput,
    ReplaceOne,
    ReplaceAll,
    LinkInput,
    LinkApply,
    LinkRemove,
    LinkCancel,
    EmptyTrash,
    QuickFilterChip(SearchQuickFilter),
    FolderChevron(FolderId),
}

/// Sidebar row geometry with label, optional count, depth, and active flag.
#[derive(Debug, Clone)]
pub(super) struct SidebarRowLayout {
    pub selection: SidebarSelection,
    pub label: String,
    pub count: usize,
    #[allow(dead_code)]
    pub depth: u8,
    pub has_children: bool,
    pub collapsed: bool,
    pub chevron_rect: Option<RectF>,
    pub rect: RectF,
    pub active: bool,
}

/// Tag chip geometry in the sidebar cloud.
#[derive(Debug, Clone)]
pub(super) struct TagChipLayout {
    pub tag: Option<String>, // None = All Tags
    pub label: String,
    pub rect: RectF,
    pub active: bool,
}

/// Visual element in the scrollable Notes list (either a date section header or a note card).
#[derive(Debug, Clone)]
pub(super) enum ListEntryLayout {
    Header {
        #[allow(dead_code)]
        bucket: DateBucket,
        label: String,
        rect: RectF,
    },
    Note {
        note_id: NoteId,
        rect: RectF,
        selected: bool,
    },
}

/// Input snapshot used to compute [`Layout`] deterministically for any window size and DPI.
pub(super) struct LayoutInput<'a> {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    pub maximized: bool,
    pub sidebar_visible: bool,
    pub sidebar_width_dip: f32,
    pub list_width_dip: f32,
    pub search_expanded: bool,
    pub search_non_empty: bool,
    pub find_open: bool,
    pub replace_open: bool,
    pub link_modal_open: bool,
    pub view_mode: ViewMode,
    pub trash_view: bool,
    pub quick_filters: &'a [(SearchQuickFilter, String, bool)],
    pub sidebar_items: &'a [(SidebarSelection, String, usize, u8, bool, bool)],
    pub tags: &'a [(String, String)], // (canonical_key, display_label)
    pub active_sidebar: &'a SidebarSelection,
    pub active_tags: &'a [String],
    pub list_sections: &'a [(DateBucket, String, Vec<NoteId>)],
    pub selected_note: Option<NoteId>,
    pub list_scroll: f32,
    pub sidebar_scroll: f32,
}

/// Complete computed pixel-space layout for one frame.
#[derive(Debug, Clone)]
pub(super) struct Layout {
    pub scale: f32,
    pub sidebar_shown: bool,
    pub sidebar_rect: RectF,
    pub sidebar_viewport: RectF,
    pub sidebar_content_h: f32,
    pub list_rect: RectF,
    pub list_viewport: RectF,
    pub list_content_h: f32,
    pub editor_rect: RectF,
    pub editor_viewport: RectF,
    pub editor_text_origin_x: f32,
    pub editor_text_width: f32,
    pub toolbar_h: f32,
    pub traffic_lights: TrafficLightsLayout,
    #[allow(dead_code)]
    pub chrome: ChromeLayout,
    pub splitter_sidebar: Option<RectF>,
    pub splitter_list: RectF,

    // Chrome / Toolbar buttons
    pub new_folder_btn: Option<RectF>,
    pub toggle_sidebar_btn: RectF,
    pub list_title_rect: RectF,
    pub list_count_rect: RectF,
    pub list_more_btn: RectF,
    pub sort_pill_rect: RectF,

    pub nav_capsule: RectF,
    pub nav_back_btn: RectF,
    pub nav_forward_btn: RectF,
    pub new_note_btn: RectF,
    pub format_capsule: Option<RectF>,
    pub format_aa_btn: Option<RectF>,
    pub checklist_btn: Option<RectF>,
    pub table_btn: Option<RectF>,
    pub attach_btn: Option<RectF>,
    pub markup_btn: Option<RectF>,
    pub actions_capsule: Option<RectF>,
    pub share_btn: Option<RectF>,
    pub editor_more_btn: Option<RectF>,
    pub search_rect: RectF,
    pub search_clear_btn: Option<RectF>,
    pub timestamp_rect: RectF,
    pub find_bar: Option<super::overlays::FindBarLayout>,
    pub link_modal: Option<super::overlays::LinkModalLayout>,
    pub gallery_viewport: Option<RectF>,
    pub gallery_cards: Vec<super::org_views::GalleryCardLayout>,
    pub gallery_content_h: f32,
    pub empty_trash_btn: Option<RectF>,
    pub trash_banner_rect: Option<RectF>,
    pub quick_filter_chips: Vec<(SearchQuickFilter, RectF, String, bool)>,

    pub sidebar_rows: Vec<SidebarRowLayout>,
    pub tag_chips: Vec<TagChipLayout>,
    pub list_entries: Vec<ListEntryLayout>,
    pub focus_order: Vec<Hit>,
}

impl Layout {
    pub(super) fn compute(inp: LayoutInput<'_>) -> Self {
        let s = inp.scale.max(0.5);
        let px = |dip: f32| (dip * s).round();
        let w = inp.width.max(1.0);
        let h = inp.height.max(1.0);
        let toolbar_h = px(ToolbarMetrics::HEIGHT);
        let item_h = px(ToolbarMetrics::ITEM);
        let cell_w = px(ToolbarMetrics::CELL);
        let gap = px(ToolbarMetrics::GAP);
        let tool_y = ((toolbar_h - item_h) * 0.5).round();

        let compact = w / s < COMPACT_BREAKPOINT_DIP;
        let sidebar_shown = inp.sidebar_visible && !compact;
        let sidebar_w = if sidebar_shown {
            px(inp.sidebar_width_dip.clamp(SIDEBAR_MIN_DIP, SIDEBAR_MAX_DIP))
                .min((w * 0.34).round())
        } else {
            0.0
        };
        let list_w = px(inp.list_width_dip.clamp(LIST_MIN_DIP, LIST_MAX_DIP))
            .min(((w - sidebar_w) * 0.45).round())
            .max(px(200.0));
        let editor_x = sidebar_w + list_w;
        let editor_w = (w - editor_x).max(px(220.0));

        let sidebar_rect = RectF::new(0.0, 0.0, sidebar_w, h);
        let list_rect = RectF::new(sidebar_w, 0.0, list_w, h);
        let editor_rect = RectF::new(editor_x, 0.0, editor_w, h);

        let chrome = ChromeLayout::compute(
            w,
            h,
            s,
            ChromeStyle::UnifiedTitlebar {
                height_dip: ToolbarMetrics::HEIGHT,
                side: mako_chrome::TrafficLightSide::Left,
                margin_x_dip: 14.0,
            },
            WindowCapabilities::STANDARD,
            inp.maximized,
            TrafficLightMetrics::MACOS_STANDARD,
        );
        let traffic_lights = chrome.traffic_lights;

        // Sidebar buttons (when visible) or compact toggle inside List header.
        let (new_folder_btn, toggle_sidebar_btn, list_title_x) = if sidebar_shown {
            let toggle = RectF::new(sidebar_w - px(10.0) - item_h, tool_y, item_h, item_h);
            let add_folder = RectF::new(toggle.x - px(6.0) - item_h, tool_y, item_h, item_h);
            (Some(add_folder), toggle, list_rect.x + px(14.0))
        } else {
            let lights_right = traffic_lights.group_rect.right();
            let toggle = RectF::new(
                (lights_right + px(12.0)).round(),
                tool_y,
                item_h,
                item_h,
            );
            (None, toggle, toggle.right() + px(10.0))
        };

        let list_more_btn = RectF::new(list_rect.right() - px(10.0) - item_h, tool_y, item_h, item_h);
        let list_title_w = (list_more_btn.x - list_title_x - px(8.0)).max(40.0);
        let list_title_rect = RectF::new(list_title_x, px(10.0), list_title_w, px(18.0));
        let list_count_rect = RectF::new(list_title_x, px(28.0), list_title_w, px(14.0));
        let sort_pill_rect = RectF::new(list_rect.x + px(14.0), toolbar_h + px(2.0), px(150.0), px(24.0));

        // Sidebar scrollable items + tag chip cloud.
        let sidebar_viewport = RectF::new(0.0, toolbar_h + px(4.0), sidebar_w, (h - toolbar_h - px(8.0)).max(1.0));
        let mut sidebar_rows = Vec::new();
        let mut tag_chips = Vec::new();
        let mut sy = sidebar_viewport.y - inp.sidebar_scroll;
        let row_h = px(SIDEBAR_ROW_H_DIP);
        let row_x = px(10.0);
        let row_w = (sidebar_w - px(20.0)).max(40.0);

        if sidebar_shown {
            let mut drew_folders_gap = false;
            let mut drew_smart_gap = false;
            for (sel, label, count, depth, has_children, collapsed) in inp.sidebar_items {
                if !drew_folders_gap && matches!(sel, SidebarSelection::Folder(_)) {
                    sy += px(24.0);
                    drew_folders_gap = true;
                }
                if !drew_smart_gap && matches!(sel, SidebarSelection::SmartFolder(_)) {
                    sy += px(24.0);
                    drew_smart_gap = true;
                }
                let active = sel == inp.active_sidebar;
                let indent = f32::from(*depth) * px(12.0);
                let row_rect = RectF::new(row_x + indent, sy, (row_w - indent).max(40.0), row_h);
                let chevron_rect = has_children.then(|| {
                    RectF::new(row_rect.x - px(2.0), sy + px(5.0), px(14.0), px(18.0))
                });
                sidebar_rows.push(SidebarRowLayout {
                    selection: sel.clone(),
                    label: label.clone(),
                    count: *count,
                    depth: *depth,
                    has_children: *has_children,
                    collapsed: *collapsed,
                    chevron_rect,
                    rect: row_rect,
                    active,
                });
                sy += row_h + px(2.0);
            }

            if !inp.tags.is_empty() {
                sy += px(26.0);
                let mut cx = row_x;
                let max_x = sidebar_w - px(10.0);
                let chip_h = px(23.0);
                let chip_gap = px(5.0);
                for (key, display) in inp.tags {
                    let est_w = px((display.chars().count() as f32 * 6.9 + 16.0).max(40.0)).min(row_w);
                    if cx + est_w > max_x && cx > row_x {
                        cx = row_x;
                        sy += chip_h + chip_gap;
                    }
                    let is_all = key.is_empty();
                    let active = if is_all {
                        matches!(inp.active_sidebar, SidebarSelection::System(SystemView::AllTags))
                    } else {
                        inp.active_tags.iter().any(|t| t == key)
                    };
                    tag_chips.push(TagChipLayout {
                        tag: (!is_all).then(|| key.clone()),
                        label: display.clone(),
                        rect: RectF::new(cx, sy, est_w, chip_h),
                        active,
                    });
                    cx += est_w + chip_gap;
                }
                sy += chip_h + px(12.0);
            }
        }
        let sidebar_content_h = (sy + inp.sidebar_scroll - sidebar_viewport.y).max(0.0);

        // Quick-filter chips bar beneath sort header when search is expanded.
        let mut list_top = sort_pill_rect.bottom() + px(8.0);
        let mut quick_filter_chips = Vec::new();
        if inp.search_expanded && !inp.quick_filters.is_empty() && inp.view_mode == ViewMode::List {
            let mut qx = list_rect.x + px(12.0);
            let mut qy = list_top;
            let qh = px(21.0);
            let qgap = px(4.0);
            let max_qx = list_rect.right() - px(12.0);
            for (kind, label, active) in inp.quick_filters {
                let qw = px((label.chars().count() as f32 * 6.3 + 14.0).max(42.0));
                if qx + qw > max_qx && qx > list_rect.x + px(12.0) {
                    qx = list_rect.x + px(12.0);
                    qy += qh + qgap;
                }
                quick_filter_chips.push((*kind, RectF::new(qx, qy, qw, qh), label.clone(), *active));
                qx += qw + qgap;
            }
            list_top = qy + qh + px(6.0);
        }

        // Recently Deleted top banner with Empty Trash button.
        let (trash_banner_rect, empty_trash_btn) = if inp.trash_view {
            let bw = if inp.view_mode == ViewMode::Gallery {
                w - sidebar_w - px(24.0)
            } else {
                list_rect.width - px(20.0)
            };
            let banner = RectF::new(list_rect.x + px(10.0), list_top, bw.max(120.0), px(34.0));
            let btn = RectF::new(banner.right() - px(88.0), banner.y + px(5.0), px(80.0), px(24.0));
            list_top = banner.bottom() + px(6.0);
            (Some(banner), Some(btn))
        } else {
            (None, None)
        };

        // List entries (date headers + note cards) or full-width Gallery View.
        let list_viewport = RectF::new(list_rect.x, list_top, list_rect.width, (h - list_top - px(8.0)).max(1.0));
        let mut list_entries = Vec::new();
        let mut ly = list_viewport.y - inp.list_scroll;
        let card_x = list_rect.x + px(10.0);
        let card_w = (list_rect.width - px(20.0)).max(80.0);
        let card_h = px(NOTE_CARD_H_DIP);
        let card_gap = px(NOTE_CARD_GAP_DIP);
        let header_h = px(BUCKET_HEADER_H_DIP);

        let mut all_ids = Vec::new();
        for (bucket, label, note_ids) in inp.list_sections {
            all_ids.extend_from_slice(note_ids);
            list_entries.push(ListEntryLayout::Header {
                bucket: *bucket,
                label: label.clone(),
                rect: RectF::new(card_x + px(8.0), ly, card_w - px(16.0), header_h),
            });
            ly += header_h;
            for &id in note_ids {
                list_entries.push(ListEntryLayout::Note {
                    note_id: id,
                    rect: RectF::new(card_x, ly, card_w, card_h),
                    selected: inp.selected_note == Some(id),
                });
                ly += card_h + card_gap;
            }
            ly += px(6.0);
        }
        let mut list_content_h = (ly + inp.list_scroll - list_viewport.y).max(0.0);

        let (gallery_viewport, gallery_cards, gallery_content_h) = if inp.view_mode == ViewMode::Gallery {
            let gv = RectF::new(sidebar_w, list_top, (w - sidebar_w).max(220.0), (h - list_top).max(1.0));
            let (cards, gh) = super::org_views::compute_gallery_cards(gv, &all_ids, inp.selected_note, inp.list_scroll, s);
            list_content_h = gh;
            (Some(gv), cards, gh)
        } else {
            (None, Vec::new(), 0.0)
        };

        // Editor floating Liquid Glass toolbar (adapts cleanly to narrow widths).
        let edge = px(10.0);
        let mut ex = editor_rect.x + px(12.0);

        // Right-aligned search pill or magnifying-glass circle.
        let search_w = if inp.search_expanded {
            px(164.0).min((editor_w * 0.34).round()).max(px(108.0))
        } else {
            item_h
        };
        let search_rect = RectF::new(editor_rect.right() - edge - search_w, tool_y, search_w, item_h);
        let search_clear_btn = (inp.search_expanded && inp.search_non_empty).then(|| {
            let cs = px(18.0);
            RectF::new(
                search_rect.right() - px(8.0) - cs,
                search_rect.center_y() - cs * 0.5,
                cs,
                cs,
            )
        });

        // Left: `< >` Back/Forward history capsule + New Note circle.
        let nav_capsule = RectF::new(ex, tool_y, cell_w * 2.0, item_h);
        let nav_back_btn = RectF::new(nav_capsule.x, tool_y, cell_w, item_h);
        let nav_forward_btn = RectF::new(nav_back_btn.right(), tool_y, cell_w, item_h);
        ex = nav_capsule.right() + gap;

        let new_note_btn = RectF::new(ex, tool_y, item_h, item_h);
        ex = new_note_btn.right() + gap;

        let remaining = search_rect.x - ex - gap;
        let actions_w = cell_w * 2.0;
        let format_w = cell_w * 5.0;

        let (format_capsule, format_aa_btn, checklist_btn, table_btn, attach_btn, markup_btn, actions_capsule, share_btn, editor_more_btn) =
            if remaining >= format_w + gap + actions_w {
                let act_x = search_rect.x - gap - actions_w;
                let act = RectF::new(act_x, tool_y, actions_w, item_h);
                let share = RectF::new(act.x, tool_y, cell_w, item_h);
                let more = RectF::new(share.right(), tool_y, cell_w, item_h);

                let fmt_x = ex + ((act.x - gap - ex - format_w) * 0.5).max(0.0);
                let fmt = RectF::new(fmt_x, tool_y, format_w, item_h);
                let aa = RectF::new(fmt.x, tool_y, cell_w, item_h);
                let chk = RectF::new(aa.right(), tool_y, cell_w, item_h);
                let tbl = RectF::new(chk.right(), tool_y, cell_w, item_h);
                let att = RectF::new(tbl.right(), tool_y, cell_w, item_h);
                let mkp = RectF::new(att.right(), tool_y, cell_w, item_h);
                (
                    Some(fmt),
                    Some(aa),
                    Some(chk),
                    Some(tbl),
                    Some(att),
                    Some(mkp),
                    Some(act),
                    Some(share),
                    Some(more),
                )
            } else if remaining >= actions_w {
                let act_x = search_rect.x - gap - actions_w;
                let act = RectF::new(act_x, tool_y, actions_w, item_h);
                let share = RectF::new(act.x, tool_y, cell_w, item_h);
                let more = RectF::new(share.right(), tool_y, cell_w, item_h);
                let fmt_aa = (act.x - ex >= item_h + gap).then(|| RectF::new(ex, tool_y, item_h, item_h));
                (fmt_aa, fmt_aa, None, None, None, None, Some(act), Some(share), Some(more))
            } else {
                (None, None, None, None, None, None, None, None, None)
            };

        let find_bar = inp.find_open.then(|| {
            super::overlays::FindBarLayout::compute(editor_rect, toolbar_h + px(4.0), inp.replace_open, s)
        });
        let timestamp_top = find_bar
            .as_ref()
            .map_or(toolbar_h + px(2.0), |fb| fb.bar.bottom() + px(4.0));
        let timestamp_rect = RectF::new(
            editor_rect.x + px(24.0),
            timestamp_top,
            (editor_rect.width - px(48.0)).max(60.0),
            px(20.0),
        );
        let editor_top = timestamp_rect.bottom() + px(6.0);
        let editor_viewport = RectF::new(
            editor_rect.x,
            editor_top,
            editor_rect.width,
            (h - editor_top).max(1.0),
        );
        let link_modal = inp
            .link_modal_open
            .then(|| super::overlays::LinkModalLayout::compute(editor_rect, s));
        let max_text_w = px(EDITOR_MAX_TEXT_W_DIP).min((editor_rect.width - px(64.0)).max(120.0));
        let editor_text_origin_x =
            (editor_rect.x + (editor_rect.width - max_text_w) * 0.5).round();

        let splitter_grab = px(6.0);
        let splitter_sidebar = sidebar_shown.then(|| {
            RectF::new(sidebar_w - splitter_grab * 0.5, toolbar_h, splitter_grab, h - toolbar_h)
        });
        let splitter_list = RectF::new(editor_x - splitter_grab * 0.5, toolbar_h, splitter_grab, h - toolbar_h);

        // Deterministic keyboard Tab order.
        let mut focus_order = Vec::with_capacity(24);
        focus_order.push(Hit::ToggleSidebar);
        if new_folder_btn.is_some() {
            focus_order.push(Hit::NewFolder);
        }
        focus_order.push(Hit::SortToggle);
        focus_order.push(Hit::ListMore);
        focus_order.push(Hit::Nav(NavButton::Back));
        focus_order.push(Hit::Nav(NavButton::Forward));
        focus_order.push(Hit::NewNote);
        if format_aa_btn.is_some() {
            focus_order.push(Hit::FormatAa);
        }
        if checklist_btn.is_some() {
            focus_order.push(Hit::Checklist);
        }
        if table_btn.is_some() {
            focus_order.push(Hit::Table);
        }
        if attach_btn.is_some() {
            focus_order.push(Hit::Attach);
        }
        if markup_btn.is_some() {
            focus_order.push(Hit::Markup);
        }
        if share_btn.is_some() {
            focus_order.push(Hit::Share);
        }
        if editor_more_btn.is_some() {
            focus_order.push(Hit::EditorMore);
        }
        focus_order.push(Hit::Search);
        focus_order.push(Hit::EditorBody);

        Self {
            scale: s,
            sidebar_shown,
            sidebar_rect,
            sidebar_viewport,
            sidebar_content_h,
            list_rect,
            list_viewport,
            list_content_h,
            editor_rect,
            editor_viewport,
            editor_text_origin_x,
            editor_text_width: max_text_w,
            toolbar_h,
            traffic_lights,
            chrome,
            splitter_sidebar,
            splitter_list,
            new_folder_btn,
            toggle_sidebar_btn,
            list_title_rect,
            list_count_rect,
            list_more_btn,
            sort_pill_rect,
            nav_capsule,
            nav_back_btn,
            nav_forward_btn,
            new_note_btn,
            format_capsule,
            format_aa_btn,
            checklist_btn,
            table_btn,
            attach_btn,
            markup_btn,
            actions_capsule,
            share_btn,
            editor_more_btn,
            search_rect,
            search_clear_btn,
            timestamp_rect,
            find_bar,
            link_modal,
            gallery_viewport,
            gallery_cards,
            gallery_content_h,
            empty_trash_btn,
            trash_banner_rect,
            quick_filter_chips,
            sidebar_rows,
            tag_chips,
            list_entries,
            focus_order,
        }
    }

    #[allow(dead_code)]
    pub(super) fn rect_of(&self, hit: &Hit) -> Option<RectF> {
        match hit {
            Hit::ToggleSidebar => Some(self.toggle_sidebar_btn),
            Hit::NewFolder => self.new_folder_btn,
            Hit::ListMore => Some(self.list_more_btn),
            Hit::SortToggle => Some(self.sort_pill_rect),
            Hit::Nav(NavButton::Back) => Some(self.nav_back_btn),
            Hit::Nav(NavButton::Forward) => Some(self.nav_forward_btn),
            Hit::NewNote => Some(self.new_note_btn),
            Hit::FormatAa => self.format_aa_btn,
            Hit::Checklist => self.checklist_btn,
            Hit::Table => self.table_btn,
            Hit::Attach => self.attach_btn,
            Hit::Markup => self.markup_btn,
            Hit::Share => self.share_btn,
            Hit::EditorMore => self.editor_more_btn,
            Hit::Search => Some(self.search_rect),
            Hit::SearchClear => self.search_clear_btn,
            Hit::Timestamp => Some(self.timestamp_rect),
            Hit::FindInput => self.find_bar.as_ref().map(|f| f.find_input),
            Hit::FindPrev => self.find_bar.as_ref().map(|f| f.prev_btn),
            Hit::FindNext => self.find_bar.as_ref().map(|f| f.next_btn),
            Hit::FindToggleReplace => self.find_bar.as_ref().map(|f| f.toggle_replace_btn),
            Hit::FindClose => self.find_bar.as_ref().map(|f| f.close_btn),
            Hit::ReplaceInput => self.find_bar.as_ref().and_then(|f| f.replace_input),
            Hit::ReplaceOne => self.find_bar.as_ref().and_then(|f| f.replace_one_btn),
            Hit::ReplaceAll => self.find_bar.as_ref().and_then(|f| f.replace_all_btn),
            Hit::LinkInput => self.link_modal.as_ref().map(|l| l.input),
            Hit::LinkApply => self.link_modal.as_ref().map(|l| l.apply_btn),
            Hit::LinkRemove => self.link_modal.as_ref().map(|l| l.remove_btn),
            Hit::LinkCancel => self.link_modal.as_ref().map(|l| l.cancel_btn),
            Hit::EmptyTrash => self.empty_trash_btn,
            Hit::QuickFilterChip(kind) => self
                .quick_filter_chips
                .iter()
                .find(|(k, _, _, _)| k == kind)
                .map(|(_, r, _, _)| *r),
            Hit::FolderChevron(fid) => self.sidebar_rows.iter().find_map(|r| match r.selection {
                SidebarSelection::Folder(id) if id == *fid => r.chevron_rect,
                _ => None,
            }),
            Hit::SplitterSidebar => self.splitter_sidebar,
            Hit::SplitterList => Some(self.splitter_list),
            Hit::EditorBody => Some(self.editor_viewport),
            Hit::SidebarItem(sel) => self
                .sidebar_rows
                .iter()
                .find(|r| &r.selection == sel)
                .map(|r| r.rect),
            Hit::TagChip(tag) => self
                .tag_chips
                .iter()
                .find(|c| c.tag.as_deref().unwrap_or("") == tag)
                .map(|c| c.rect),
            Hit::NoteRow(id) => self.list_entries.iter().find_map(|e| match e {
                ListEntryLayout::Note { note_id, rect, .. } if note_id == id => Some(*rect),
                _ => None,
            }),
            Hit::ChecklistBox(_) | Hit::CollapseChevron(_) => None,
        }
    }

    pub(super) fn hit_test(&self, x: f32, y: f32) -> Option<Hit> {
        if let Some(ref lm) = self.link_modal {
            if lm.apply_btn.contains(x, y) {
                return Some(Hit::LinkApply);
            }
            if lm.remove_btn.contains(x, y) {
                return Some(Hit::LinkRemove);
            }
            if lm.cancel_btn.contains(x, y) {
                return Some(Hit::LinkCancel);
            }
            if lm.input.contains(x, y) {
                return Some(Hit::LinkInput);
            }
        }
        if let Some(ref fb) = self.find_bar {
            if fb.close_btn.contains(x, y) {
                return Some(Hit::FindClose);
            }
            if fb.toggle_replace_btn.contains(x, y) {
                return Some(Hit::FindToggleReplace);
            }
            if fb.prev_btn.contains(x, y) {
                return Some(Hit::FindPrev);
            }
            if fb.next_btn.contains(x, y) {
                return Some(Hit::FindNext);
            }
            if fb.find_input.contains(x, y) {
                return Some(Hit::FindInput);
            }
            if fb.replace_one_btn.is_some_and(|r| r.contains(x, y)) {
                return Some(Hit::ReplaceOne);
            }
            if fb.replace_all_btn.is_some_and(|r| r.contains(x, y)) {
                return Some(Hit::ReplaceAll);
            }
            if fb.replace_input.is_some_and(|r| r.contains(x, y)) {
                return Some(Hit::ReplaceInput);
            }
        }
        if self.splitter_sidebar.is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::SplitterSidebar);
        }
        if self.splitter_list.contains(x, y) {
            return Some(Hit::SplitterList);
        }
        if self.toggle_sidebar_btn.contains(x, y) {
            return Some(Hit::ToggleSidebar);
        }
        if self.new_folder_btn.is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::NewFolder);
        }
        if self.list_more_btn.contains(x, y) {
            return Some(Hit::ListMore);
        }
        if self.sort_pill_rect.contains(x, y) {
            return Some(Hit::SortToggle);
        }
        if self.nav_back_btn.contains(x, y) {
            return Some(Hit::Nav(NavButton::Back));
        }
        if self.nav_forward_btn.contains(x, y) {
            return Some(Hit::Nav(NavButton::Forward));
        }
        if self.new_note_btn.contains(x, y) {
            return Some(Hit::NewNote);
        }
        if self.format_aa_btn.is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::FormatAa);
        }
        if self.checklist_btn.is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::Checklist);
        }
        if self.table_btn.is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::Table);
        }
        if self.attach_btn.is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::Attach);
        }
        if self.markup_btn.is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::Markup);
        }
        if self.share_btn.is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::Share);
        }
        if self.editor_more_btn.is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::EditorMore);
        }
        if self.search_clear_btn.is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::SearchClear);
        }
        if self.search_rect.contains(x, y) {
            return Some(Hit::Search);
        }
        if self.empty_trash_btn.is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::EmptyTrash);
        }
        for (kind, r, _, _) in &self.quick_filter_chips {
            if r.contains(x, y) {
                return Some(Hit::QuickFilterChip(*kind));
            }
        }
        if self.sidebar_shown && self.sidebar_viewport.contains(x, y) {
            for row in &self.sidebar_rows {
                if let SidebarSelection::Folder(fid) = row.selection
                    && row.chevron_rect.is_some_and(|cr| cr.contains(x, y))
                {
                    return Some(Hit::FolderChevron(fid));
                }
                if row.rect.contains(x, y) {
                    return Some(Hit::SidebarItem(row.selection.clone()));
                }
            }
            for chip in &self.tag_chips {
                if chip.rect.contains(x, y) {
                    return Some(Hit::TagChip(chip.tag.clone().unwrap_or_default()));
                }
            }
        }
        if self.gallery_viewport.is_some_and(|gv| gv.contains(x, y)) {
            for card in &self.gallery_cards {
                if card.rect.contains(x, y) {
                    return Some(Hit::NoteRow(card.note_id));
                }
            }
            return None;
        }
        if self.list_viewport.contains(x, y) {
            for entry in &self.list_entries {
                if let ListEntryLayout::Note { note_id, rect, .. } = entry
                    && rect.contains(x, y)
                {
                    return Some(Hit::NoteRow(*note_id));
                }
            }
        }
        if self.timestamp_rect.contains(x, y) {
            return Some(Hit::Timestamp);
        }
        if self.editor_viewport.contains(x, y) {
            return Some(Hit::EditorBody);
        }
        None
    }

    pub(super) fn is_drag_area(&self, x: f32, y: f32) -> bool {
        y < self.toolbar_h
            && self.traffic_lights.hit_button(x, y).is_none()
            && self.hit_test(x, y).is_none()
    }
}

/// Placeholder helper kept internal so future folder lookups share one path.
#[allow(dead_code)]
pub(super) fn folder_id_of(sel: &SidebarSelection) -> Option<FolderId> {
    match sel {
        SidebarSelection::Folder(id) => Some(*id),
        _ => None,
    }
}
