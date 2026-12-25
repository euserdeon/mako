//! Precision hit-testing from window-local pointer coordinates to `FinderHitTarget`.

use finder_core::{BatchRenameMode, BatchRenamePosition, SortColumn};
pub use mako_chrome::TrafficLightKind;
use shell_ui::RectF;

use crate::layout::{FinderLayout, StripDeed};

/// Quick action buttons inside the collapsible Preview / Inspector pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InspectorActionKind {
    QuickLook,
    Open,
    CopyPath,
    Reveal,
}

/// Interactive element located beneath a pointer coordinate `(x, y)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FinderHitTarget {
    None,
    TrafficLight(TrafficLightKind),
    SidebarResizeHandle,
    SidebarItem { section_idx: usize, item_idx: usize },
    /// The button that ejects the disk of a sidebar row.
    SidebarEject { section_idx: usize, item_idx: usize },
    SidebarBackground,
    /// The title of a section, which folds it.
    SidebarSection(usize),
    /// The size of the icons, in the status bar.
    IconSizeTrack,
    ToolbarBack,
    ToolbarForward,
    ToolbarViewIcons,
    ToolbarViewList,
    ToolbarViewColumns,
    ToolbarViewGallery,
    ToolbarActionShare,
    ToolbarActionTag,
    ToolbarActionMore,
    ToolbarSearch,
    ToolbarSearchClear,
    ToolbarDragArea,
    TabItem(usize),
    TabClose(usize),
    NewTabButton,
    /// *Empty*, over what is in the Recycle Bin.
    StripButton(StripDeed),
    ListColumnHeader(SortColumn),
    ListColumnDivider(usize),
    ListRow(usize),
    IconCell(usize),
    MillerRow { col_idx: usize, entry_idx: usize },
    MillerColumnBg(usize),
    MillerColumnDivider(usize),
    MillerScrollbarThumb(usize),
    ScrollbarThumb,
    ScrollbarTrack,
    ContentEmpty,
    /// The file the gallery shows large.
    GalleryStage,
    QuickLookClose,
    QuickLookCopyPath,
    QuickLookOpen,
    QuickLookPrevPage,
    QuickLookNextPage,
    QuickLookBody,
    QuickLookScrim,
    InspectorTagDot(usize),
    InspectorAction(InspectorActionKind),
    /// The picture of the file the inspector is about.
    InspectorPreview,
    InspectorBackground,
    GoToFolderInput,
    GoToFolderGoButton,
    GoToFolderSuggestion(usize),
    GoToFolderSheet,
    GoToFolderScrim,
    BatchRenameMode(BatchRenameMode),
    BatchRenamePosition(BatchRenamePosition),
    BatchRenamePrimaryInput,
    BatchRenameSecondaryInput,
    BatchRenameCancel,
    BatchRenameConfirm,
    BatchRenameSheet,
    BatchRenameScrim,
    PathBarSegment(usize),
    PathBarBackground,
    StatusActionButton,
    PickerNameInput,
    PickerNewFolder,
    PickerFilter,
    PickerCancel,
    PickerConfirm,
    PickerFooterBg,
}

/// What is under a point of an inspector where nothing can be pressed.
fn preview_or_background(preview: RectF, x: f32, y: f32) -> FinderHitTarget {
    if preview.contains(x, y) { FinderHitTarget::InspectorPreview } else { FinderHitTarget::InspectorBackground }
}

/// Hit-tests `(x, y)` against the computed `FinderLayout`.
pub fn hit_test(layout: &FinderLayout, x: f32, y: f32) -> FinderHitTarget {
    // 0a. Batch Rename modal intercepts all pointer events while open.
    if let Some(ref br) = layout.batch_rename {
        if br.confirm_btn.contains(x, y) {
            return FinderHitTarget::BatchRenameConfirm;
        }
        if br.cancel_btn.contains(x, y) {
            return FinderHitTarget::BatchRenameCancel;
        }
        if br.mode_replace_btn.contains(x, y) {
            return FinderHitTarget::BatchRenameMode(BatchRenameMode::ReplaceText);
        }
        if br.mode_add_btn.contains(x, y) {
            return FinderHitTarget::BatchRenameMode(BatchRenameMode::AddText);
        }
        if br.mode_format_btn.contains(x, y) {
            return FinderHitTarget::BatchRenameMode(BatchRenameMode::Format);
        }
        if br.primary_input_rect.contains(x, y) {
            return FinderHitTarget::BatchRenamePrimaryInput;
        }
        if let Some(sec) = br.secondary_input_rect
            && sec.contains(x, y)
        {
            return FinderHitTarget::BatchRenameSecondaryInput;
        }
        if let Some(before) = br.pos_before_btn
            && before.contains(x, y)
        {
            return FinderHitTarget::BatchRenamePosition(BatchRenamePosition::BeforeName);
        }
        if let Some(after) = br.pos_after_btn
            && after.contains(x, y)
        {
            return FinderHitTarget::BatchRenamePosition(BatchRenamePosition::AfterName);
        }
        if br.sheet_rect.contains(x, y) {
            return FinderHitTarget::BatchRenameSheet;
        }
        return FinderHitTarget::BatchRenameScrim;
    }

    // 0b. Go to Folder modal intercepts all pointer events while open.
    if let Some(ref gtf) = layout.go_to_folder {
        if gtf.go_btn.contains(x, y) {
            return FinderHitTarget::GoToFolderGoButton;
        }
        if gtf.input_rect.contains(x, y) {
            return FinderHitTarget::GoToFolderInput;
        }
        for (idx, row) in gtf.suggestion_rows.iter().enumerate() {
            if row.contains(x, y) {
                return FinderHitTarget::GoToFolderSuggestion(idx);
            }
        }
        if gtf.sheet_rect.contains(x, y) {
            return FinderHitTarget::GoToFolderSheet;
        }
        return FinderHitTarget::GoToFolderScrim;
    }

    // 1. Quick Look modal intercepts all pointer events while open.
    if let Some(ql) = layout.quick_look {
        if ql.close_btn.contains(x, y) {
            return FinderHitTarget::QuickLookClose;
        }
        if ql.copy_path_btn.contains(x, y) {
            return FinderHitTarget::QuickLookCopyPath;
        }
        if ql.open_btn.contains(x, y) {
            return FinderHitTarget::QuickLookOpen;
        }
        if let Some(prev) = ql.prev_page_btn
            && prev.contains(x, y)
        {
            return FinderHitTarget::QuickLookPrevPage;
        }
        if let Some(next) = ql.next_page_btn
            && next.contains(x, y)
        {
            return FinderHitTarget::QuickLookNextPage;
        }
        if ql.sheet_rect.contains(x, y) {
            return FinderHitTarget::QuickLookBody;
        }
        return FinderHitTarget::QuickLookScrim;
    }

    // 2. Traffic lights (delegated to shared `mako-chrome` geometry)
    if let Some(kind) = layout.traffic_lights.hit_button(x, y) {
        return FinderHitTarget::TrafficLight(kind);
    }

    // 3. Sidebar resize divider
    if layout.sidebar_resize_handle.contains(x, y) {
        return FinderHitTarget::SidebarResizeHandle;
    }

    // 4. Floating Sidebar items
    if layout.sidebar_rect.contains(x, y) {
        if layout.sidebar_scroll_viewport.contains(x, y) {
            for sec in &layout.sidebar_sections {
                if sec.title_row.contains(x, y) {
                    return FinderHitTarget::SidebarSection(sec.section_idx);
                }
                if sec.seen.is_some_and(|seen| !seen.contains(x, y)) {
                    continue;
                }
                for item in &sec.items {
                    if item.rect.contains(x, y) {
                        let (section_idx, item_idx) = (item.section_idx, item.item_idx);
                        return if item.eject.is_some_and(|eject| eject.contains(x, y)) {
                            FinderHitTarget::SidebarEject { section_idx, item_idx }
                        } else {
                            FinderHitTarget::SidebarItem { section_idx, item_idx }
                        };
                    }
                }
            }
        }
        return FinderHitTarget::SidebarBackground;
    }

    // 5. Top Liquid Glass Toolbar
    let tb = &layout.toolbar;
    if tb.rect.contains(x, y) {
        if tb.back_btn.contains(x, y) {
            return FinderHitTarget::ToolbarBack;
        }
        if tb.forward_btn.contains(x, y) {
            return FinderHitTarget::ToolbarForward;
        }
        if tb.view_icons_btn.contains(x, y) {
            return FinderHitTarget::ToolbarViewIcons;
        }
        if tb.view_list_btn.contains(x, y) {
            return FinderHitTarget::ToolbarViewList;
        }
        if tb.view_columns_btn.contains(x, y) {
            return FinderHitTarget::ToolbarViewColumns;
        }
        if tb.view_gallery_btn.contains(x, y) {
            return FinderHitTarget::ToolbarViewGallery;
        }
        if tb.action_share_btn.contains(x, y) {
            return FinderHitTarget::ToolbarActionShare;
        }
        if tb.action_tag_btn.contains(x, y) {
            return FinderHitTarget::ToolbarActionTag;
        }
        if tb.action_more_btn.contains(x, y) {
            return FinderHitTarget::ToolbarActionMore;
        }
        if tb.search_pill.contains(x, y) {
            if tb.search_pill.width > tb.search_pill.height + 12.0 * layout.scale
                && tb.search_clear_btn.contains(x, y)
            {
                return FinderHitTarget::ToolbarSearchClear;
            }
            return FinderHitTarget::ToolbarSearch;
        }
        return FinderHitTarget::ToolbarDragArea;
    }

    if let Some(track) = layout.icon_size_track {
        let around = 9.0 * layout.scale;
        let reach = RectF::new(track.x - around, track.y - around, track.width + around * 2.0, track.height + around * 2.0);
        if reach.contains(x, y) {
            return FinderHitTarget::IconSizeTrack;
        }
    }

    if let Some(strip) = &layout.strip
        && strip.rect.contains(x, y)
    {
        let button = strip.buttons.iter().find(|button| button.rect.contains(x, y));
        return button.map_or(FinderHitTarget::None, |button| FinderHitTarget::StripButton(button.deed));
    }

    // 6. Optional Tab Strip
    if let Some(tb_rect) = layout.tab_bar_rect
        && tb_rect.contains(x, y)
    {
        if let Some(plus) = layout.new_tab_btn
            && plus.contains(x, y)
        {
            return FinderHitTarget::NewTabButton;
        }
        for tab in &layout.tabs {
            if tab.close_btn.contains(x, y) {
                return FinderHitTarget::TabClose(tab.tab_idx);
            }
            if tab.rect.contains(x, y) {
                return FinderHitTarget::TabItem(tab.tab_idx);
            }
        }
        return FinderHitTarget::ToolbarDragArea;
    }

    // 7. List View column headers & resize dividers
    if layout.list_header_rect.height > 0.0 && layout.list_header_rect.contains(x, y) {
        for (idx, col) in layout.list_columns.iter().enumerate() {
            if let Some(div) = col.divider_rect
                && div.contains(x, y)
            {
                return FinderHitTarget::ListColumnDivider(idx);
            }
        }
        for col in &layout.list_columns {
            if col.rect.contains(x, y) {
                return FinderHitTarget::ListColumnHeader(col.column);
            }
        }
    }

    // 8. Scrollbar
    if let Some(thumb) = layout.scrollbar_thumb {
        let pad = 4.0 * layout.scale;
        let hit_thumb = shell_ui::RectF::new(thumb.x - pad, thumb.y, thumb.width + pad * 2.0, thumb.height);
        if hit_thumb.contains(x, y) {
            return FinderHitTarget::ScrollbarThumb;
        }
        let hit_track = shell_ui::RectF::new(
            layout.scrollbar_track.x - pad,
            layout.scrollbar_track.y,
            layout.scrollbar_track.width + pad * 2.0,
            layout.scrollbar_track.height,
        );
        if hit_track.contains(x, y) {
            return FinderHitTarget::ScrollbarTrack;
        }
    }

    // 8a. Modal Picker Footer Bar
    if let Some(footer) = layout.picker_footer
        && footer.rect.contains(x, y)
    {
        if footer.confirm_btn.contains(x, y) {
            return FinderHitTarget::PickerConfirm;
        }
        if footer.cancel_btn.contains(x, y) {
            return FinderHitTarget::PickerCancel;
        }
        if let Some(input) = footer.name_input_rect
            && input.contains(x, y)
        {
            return FinderHitTarget::PickerNameInput;
        }
        if let Some(nf) = footer.new_folder_btn
            && nf.contains(x, y)
        {
            return FinderHitTarget::PickerNewFolder;
        }
        if let Some(filter) = footer.filter_btn
            && filter.contains(x, y)
        {
            return FinderHitTarget::PickerFilter;
        }
        return FinderHitTarget::PickerFooterBg;
    }

    // 8b. Bottom Path Bar breadcrumbs
    if let Some(pb_rect) = layout.path_bar_rect
        && pb_rect.contains(x, y)
    {
        for seg in &layout.path_segments {
            if seg.rect.contains(x, y) {
                return FinderHitTarget::PathBarSegment(seg.seg_idx);
            }
        }
        return FinderHitTarget::PathBarBackground;
    }

    // 8c. Collapsible Right Preview / Inspector Pane
    if let Some(insp) = layout.preview_inspector
        && insp.rect.contains(x, y)
    {
        for (idx, dot) in insp.tag_dots.iter().enumerate() {
            if dot.contains(x, y) {
                return FinderHitTarget::InspectorTagDot(idx);
            }
        }
        if insp.action_quick_look.contains(x, y) {
            return FinderHitTarget::InspectorAction(InspectorActionKind::QuickLook);
        }
        if insp.action_open.contains(x, y) {
            return FinderHitTarget::InspectorAction(InspectorActionKind::Open);
        }
        if insp.action_copy_path.contains(x, y) {
            return FinderHitTarget::InspectorAction(InspectorActionKind::CopyPath);
        }
        if insp.action_reveal.contains(x, y) {
            return FinderHitTarget::InspectorAction(InspectorActionKind::Reveal);
        }
        return preview_or_background(insp.preview_rect, x, y);
    }

    // 9. Active Content Viewport
    if layout.content_viewport.contains(x, y) {
        if let Some(btn) = layout.status_action_btn
            && btn.contains(x, y)
        {
            return FinderHitTarget::StatusActionButton;
        }
        for row in &layout.list_rows {
            if row.rect.contains(x, y) {
                return FinderHitTarget::ListRow(row.visible_idx);
            }
        }
        for cell in &layout.icon_cells {
            if cell.rect.contains(x, y) {
                return FinderHitTarget::IconCell(cell.visible_idx);
            }
        }
        if layout.gallery.is_some_and(|gallery| y < gallery.strip.y) {
            return FinderHitTarget::GalleryStage;
        }
        for col in &layout.miller_columns {
            if col.divider_rect.contains(x, y) {
                return FinderHitTarget::MillerColumnDivider(col.col_idx);
            }
            if let Some(thumb) = col.scrollbar_thumb {
                let pad = 3.0 * layout.scale;
                let hit = shell_ui::RectF::new(thumb.x - pad, thumb.y, thumb.width + pad * 2.0, thumb.height);
                if hit.contains(x, y) {
                    return FinderHitTarget::MillerScrollbarThumb(col.col_idx);
                }
            }
            if col.rect.contains(x, y) {
                for row in &col.rows {
                    if row.rect.contains(x, y) {
                        return FinderHitTarget::MillerRow {
                            col_idx: col.col_idx,
                            entry_idx: row.visible_idx,
                        };
                    }
                }
                return FinderHitTarget::MillerColumnBg(col.col_idx);
            }
        }
        if let Some(insp) = layout.miller_inspector
            && insp.rect.contains(x, y)
        {
            return preview_or_background(insp.preview_rect, x, y);
        }
        return FinderHitTarget::ContentEmpty;
    }

    FinderHitTarget::None
}
