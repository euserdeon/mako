//! Pixel-snapped DIP geometry and hit-testing for Mako Activity Monitor.
//!
//! Layout closely mirrors macOS Activity Monitor:
//! - Unified Golden Gate toolbar: traffic lights, title + active filter subtitle,
//!   Quit/Inspect/More action pills, centered 5-tab Liquid Glass segmented control,
//!   and right-aligned Search pill.
//! - Resizable, sortable process table header with right-click column picker.
//! - Virtualized process list viewport with optional hierarchical tree disclosure chevrons.
//! - 3-column bottom telemetry panel with live area/pressure graph.
//! - Liquid Glass overlays: Quit / Force Quit confirmation dialog, Inspect `(i)` sheet,
//!   and in-window dropdown/context menus.

use mako_chrome::{ChromeRect, TrafficLightMetrics, TrafficLightSide, TrafficLightsLayout};
use shell_core::activity::{
    ActivityPreferences, ActivityTab, ColumnId, DisplayRow, ProcessFilter, RefreshInterval,
};
use shell_ui::RectF;

// Canonical DIP constants.
pub(super) const TOOLBAR_H: f32 = 52.0;
pub(super) const TABLE_HEADER_H: f32 = 26.0;
pub(super) const ROW_H: f32 = 24.0;
pub(super) const FOOTER_H: f32 = 98.0;
pub(super) const STATUS_BANNER_H: f32 = 26.0;
const RESIZE_SLOP: f32 = 4.5;

/// Semantic identifier for every interactive target in the Activity Monitor window.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Hit {
    QuitBtn,
    InspectBtn,
    MoreBtn,
    Tab(ActivityTab),
    SearchField,
    SearchClear,
    ColumnHeader(ColumnId),
    ColumnResize(ColumnId),
    Row(usize),
    Disclosure(usize),
    // Quit / Force Quit confirmation sheet
    QuitDialogCancel,
    QuitDialogQuit,
    QuitDialogForce,
    // Process Inspector `(i)` sheet
    InspectClose,
    InspectCopyPath,
    InspectReveal,
    InspectQuit,
    InspectChild(u32),
    // Open dropdown / context menu item
    MenuItem(usize),
}

/// Which Liquid Glass buttons get spring physics (`ButtonPhysics<ButtonKey>`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum ButtonKey {
    Quit,
    Inspect,
    More,
    QuitDialogCancel,
    QuitDialogQuit,
    QuitDialogForce,
    InspectClose,
    InspectCopyPath,
    InspectReveal,
    InspectQuit,
}

/// Action executed when a menu item in the `⋯` menu, row context menu, or column picker is clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MenuAction {
    InspectSelected,
    QuitSelected,
    RevealSelected,
    CopyPid,
    CopyPath,
    RefreshNow,
    SetFilter(ProcessFilter),
    SetRefresh(RefreshInterval),
    ToggleColumn(ColumnId),
    ResetColumnWidths,
    ExpandAll,
    CollapseAll,
}

/// One row inside an open in-window Liquid Glass menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum MenuRow {
    Action {
        label: &'static str,
        action: MenuAction,
        checked: bool,
        enabled: bool,
        destructive: bool,
    },
    Section(&'static str),
    Separator,
}

/// Open in-window Liquid Glass menu (used for More `⋯`, row right-click, and header columns).
#[derive(Clone, Debug)]
pub(super) struct PopupMenu {
    pub anchor: (f32, f32),
    pub rows: Vec<MenuRow>,
    pub hovered: Option<usize>,
}

/// Laid-out column header + resize handle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ColumnLayout {
    pub id: ColumnId,
    pub rect: RectF,
    pub resize_handle: RectF,
}

/// Laid-out visible table row (virtualized).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct RowLayout {
    pub visible_idx: usize,
    pub process_idx: usize,
    pub depth: u16,
    pub has_children: bool,
    pub expanded: bool,
    pub rect: RectF,
    pub disclosure_rect: Option<RectF>,
}

/// Laid-out Quit / Force Quit confirmation dialog.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct QuitDialogLayout {
    pub card: RectF,
    pub cancel_btn: RectF,
    pub quit_btn: Option<RectF>,
    pub force_btn: Option<RectF>,
}

/// Laid-out Process Inspector `(i)` sheet.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct InspectLayout {
    pub card: RectF,
    pub close_btn: RectF,
    pub copy_path_btn: RectF,
    pub reveal_btn: RectF,
    pub quit_btn: RectF,
    pub child_rows: Vec<(u32, RectF)>,
}

/// Laid-out popup menu.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct MenuLayout {
    pub card: RectF,
    pub row_rects: Vec<RectF>,
}

/// Complete physical-pixel layout computed for one frame.
#[derive(Clone, Debug)]
pub(super) struct Layout {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    pub lights: TrafficLightsLayout,
    pub toolbar: RectF,
    pub title_rect: RectF,
    pub subtitle_rect: RectF,
    pub action_capsule: RectF,
    pub quit_btn: RectF,
    pub inspect_btn: RectF,
    pub more_btn: RectF,
    pub tabs_track: RectF,
    pub tabs: [(ActivityTab, RectF); 5],
    pub search_pill: RectF,
    pub search_text: RectF,
    pub search_clear: Option<RectF>,
    pub status_banner: Option<RectF>,
    pub table_header: RectF,
    pub columns: Vec<ColumnLayout>,
    pub table_viewport: RectF,
    pub visible_rows: Vec<RowLayout>,
    pub max_scroll: f32,
    pub footer: RectF,
    pub footer_left: RectF,
    pub footer_graph_area: RectF,
    pub footer_graph_box: RectF,
    pub footer_right: RectF,
    pub quit_dialog: Option<QuitDialogLayout>,
    pub inspect_sheet: Option<InspectLayout>,
    pub menu: Option<MenuLayout>,
}

pub(super) struct LayoutInput<'a> {
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub prefs: &'a ActivityPreferences,
    pub rows: &'a [DisplayRow],
    pub scroll: f32,
    pub search_non_empty: bool,
    pub has_status_banner: bool,
    pub quit_dialog_protected: Option<bool>,
    pub inspect_children: Option<&'a [u32]>,
    pub popup_menu: Option<&'a PopupMenu>,
}

impl Layout {
    pub(super) fn compute(input: LayoutInput<'_>) -> Self {
        let s = input.scale.max(0.5);
        let w = input.width.max(1) as f32;
        let h = input.height.max(1) as f32;

        let toolbar_h = (TOOLBAR_H * s).round();
        let toolbar = RectF::new(0.0, 0.0, w, toolbar_h);

        let metrics = TrafficLightMetrics::default();
        let lights = TrafficLightsLayout::compute_centered_in_band(
            ChromeRect::new(0.0, 0.0, w, toolbar_h),
            TrafficLightSide::Left,
            18.0,
            s,
            metrics,
        );

        let lights_right = lights.group_rect.right() + 12.0 * s;

        // Right-aligned search pill (scales down gracefully on narrower windows).
        let search_w = (206.0 * s).min((w * 0.22).max(136.0 * s)).round();
        let pill_h = (28.0 * s).round();
        let pill_y = ((toolbar_h - pill_h) * 0.5).round();
        let search_pill = RectF::new(w - 14.0 * s - search_w, pill_y, search_w, pill_h);
        let clear_w = if input.search_non_empty {
            22.0 * s
        } else {
            0.0
        };
        let search_clear = input.search_non_empty.then(|| {
            RectF::new(
                search_pill.right() - 24.0 * s,
                search_pill.y + 3.0 * s,
                20.0 * s,
                search_pill.height - 6.0 * s,
            )
        });
        let search_text = RectF::new(
            search_pill.x + 26.0 * s,
            search_pill.y + 3.0 * s,
            (search_pill.width - 32.0 * s - clear_w).max(20.0),
            search_pill.height - 6.0 * s,
        );

        // Centered 5-tab segmented control.
        let tab_w = (62.0 * s).min(((w - 460.0 * s) / 5.0).max(46.0 * s)).round();
        let tabs_pad = (2.0 * s).round();
        let tabs_track_w = tab_w * 5.0 + tabs_pad * 2.0;
        let ideal_tabs_x = ((w - tabs_track_w) * 0.5).round();

        // Action pills immediately left of the segmented control (matching macOS Activity Monitor).
        let act_btn_w = (30.0 * s).round();
        let more_w = (38.0 * s).round();
        let act_gap = (6.0 * s).round();
        let action_capsule_w = act_btn_w * 2.0 + (2.0 * s).round();
        let actions_total_w = action_capsule_w + act_gap + more_w;

        // Title + subtitle area between traffic lights and action buttons.
        let min_title_w = (128.0 * s).round();
        let min_tabs_x = lights_right + min_title_w + 10.0 * s + actions_total_w + 10.0 * s;
        let max_tabs_x = (search_pill.x - 12.0 * s - tabs_track_w).max(lights_right);
        let tabs_x = ideal_tabs_x.clamp(min_tabs_x.min(max_tabs_x), max_tabs_x);
        let tabs_track = RectF::new(tabs_x, pill_y, tabs_track_w, pill_h);

        let mut tabs = [(ActivityTab::Cpu, RectF::default()); 5];
        for (i, tab) in ActivityTab::ALL.into_iter().enumerate() {
            tabs[i] = (
                tab,
                RectF::new(
                    tabs_track.x + tabs_pad + i as f32 * tab_w,
                    tabs_track.y + tabs_pad,
                    tab_w,
                    (pill_h - tabs_pad * 2.0).max(12.0),
                ),
            );
        }

        let more_btn = RectF::new(tabs_track.x - 10.0 * s - more_w, pill_y, more_w, pill_h);
        let action_capsule = RectF::new(
            more_btn.x - act_gap - action_capsule_w,
            pill_y,
            action_capsule_w,
            pill_h,
        );
        let quit_btn = RectF::new(action_capsule.x, action_capsule.y, act_btn_w, pill_h);
        let inspect_btn = RectF::new(
            action_capsule.x + act_btn_w + (2.0 * s).round(),
            action_capsule.y,
            act_btn_w,
            pill_h,
        );

        let title_x = lights_right;
        let title_w = (action_capsule.x - 10.0 * s - title_x).max(40.0 * s);
        let title_rect = RectF::new(title_x, (8.0 * s).round(), title_w, (18.0 * s).round());
        let subtitle_rect = RectF::new(title_x, (27.0 * s).round(), title_w, (15.0 * s).round());

        // Optional transient status banner right under the toolbar.
        let mut cursor_y = toolbar_h;
        let status_banner = input.has_status_banner.then(|| {
            let bh = (STATUS_BANNER_H * s).round();
            let rect = RectF::new(0.0, cursor_y, w, bh);
            cursor_y += bh;
            rect
        });

        // Table header & columns.
        let header_h = (TABLE_HEADER_H * s).round();
        let table_header = RectF::new(0.0, cursor_y, w, header_h);
        cursor_y += header_h;

        let visible_cols = input.prefs.visible_columns(input.prefs.tab);
        let right_pad = (10.0 * s).round();
        let usable_w = (w - right_pad).max(100.0);
        let mut widths: Vec<f32> = visible_cols
            .iter()
            .map(|&col| (input.prefs.column_width(col) * s).round())
            .collect();
        let sum_w: f32 = widths.iter().sum();
        if sum_w < usable_w
            && let Some(first) = widths.first_mut()
        {
            *first += usable_w - sum_w;
        }

        let mut columns = Vec::with_capacity(visible_cols.len());
        let mut col_x = 0.0;
        let slop = (RESIZE_SLOP * s).round();
        for (col, cw) in visible_cols.into_iter().zip(widths) {
            let rect = RectF::new(col_x, table_header.y, cw, header_h);
            let resize_handle = RectF::new(rect.right() - slop, rect.y, slop * 2.0, header_h);
            columns.push(ColumnLayout {
                id: col,
                rect,
                resize_handle,
            });
            col_x += cw;
        }

        // Bottom telemetry footer.
        let footer_h = (FOOTER_H * s).round();
        let footer_y = (h - footer_h).max(cursor_y + 40.0 * s);
        let footer = RectF::new(0.0, footer_y, w, (h - footer_y).max(0.0));
        let pad_x = (18.0 * s).round();
        let col1_w = (w * 0.29).round();
        let col3_w = (w * 0.29).round();
        let col2_w = (w - col1_w - col3_w).max(120.0 * s);
        let footer_left = RectF::new(pad_x, footer.y + 10.0 * s, col1_w - pad_x * 2.0, footer.height - 20.0 * s);
        let footer_graph_area = RectF::new(col1_w, footer.y, col2_w, footer.height);
        let graph_pad_x = (18.0 * s).round();
        let footer_graph_box = RectF::new(
            footer_graph_area.x + graph_pad_x,
            footer.y + 24.0 * s,
            (footer_graph_area.width - graph_pad_x * 2.0).max(40.0),
            (footer.height - 34.0 * s).max(24.0),
        );
        let footer_right = RectF::new(
            col1_w + col2_w + pad_x,
            footer.y + 10.0 * s,
            col3_w - pad_x * 2.0,
            footer.height - 20.0 * s,
        );

        // Virtualized process table viewport.
        let table_viewport = RectF::new(0.0, cursor_y, w, (footer.y - cursor_y).max(0.0));
        let row_h = (ROW_H * s).round();
        let total_content_h = input.rows.len() as f32 * row_h;
        let max_scroll = (total_content_h - table_viewport.height).max(0.0);
        let scroll = input.scroll.clamp(0.0, max_scroll);

        let first_idx = ((scroll / row_h).floor() as isize).max(0) as usize;
        let visible_count = (table_viewport.height / row_h).ceil() as usize + 2;
        let end_idx = (first_idx + visible_count).min(input.rows.len());

        let mut visible_rows = Vec::with_capacity(end_idx.saturating_sub(first_idx));
        for (i, row) in input.rows[first_idx..end_idx].iter().enumerate() {
            let visible_idx = first_idx + i;
            let ry = table_viewport.y + visible_idx as f32 * row_h - scroll;
            let rect = RectF::new(table_viewport.x, ry, table_viewport.width, row_h);
            let disclosure_rect = row.has_children.then(|| {
                let indent = (10.0 + f32::from(row.depth.min(8)) * 14.0) * s;
                RectF::new(rect.x + indent, rect.y + 3.0 * s, 18.0 * s, row_h - 6.0 * s)
            });
            visible_rows.push(RowLayout {
                visible_idx,
                process_idx: row.index,
                depth: row.depth,
                has_children: row.has_children,
                expanded: row.expanded,
                rect,
                disclosure_rect,
            });
        }

        // Quit / Force Quit modal dialog layout.
        let quit_dialog = input.quit_dialog_protected.map(|protected| {
            let card_w = (410.0 * s).min(w - 40.0 * s).round();
            let card_h = (156.0 * s).round();
            let card = RectF::new(
                ((w - card_w) * 0.5).round(),
                ((h - card_h) * 0.44).round(),
                card_w,
                card_h,
            );
            let btn_h = (28.0 * s).round();
            let btn_y = card.bottom() - btn_h - 16.0 * s;
            if protected {
                let close_w = (96.0 * s).round();
                QuitDialogLayout {
                    card,
                    cancel_btn: RectF::new(card.right() - 18.0 * s - close_w, btn_y, close_w, btn_h),
                    quit_btn: None,
                    force_btn: None,
                }
            } else {
                let force_w = (128.0 * s).round();
                let quit_w = (82.0 * s).round();
                let cancel_w = (86.0 * s).round();
                let gap = (8.0 * s).round();
                let force_btn =
                    RectF::new(card.right() - 18.0 * s - force_w, btn_y, force_w, btn_h);
                let quit_btn = RectF::new(force_btn.x - gap - quit_w, btn_y, quit_w, btn_h);
                let cancel_btn = RectF::new(card.x + 18.0 * s, btn_y, cancel_w, btn_h);
                QuitDialogLayout {
                    card,
                    cancel_btn,
                    quit_btn: Some(quit_btn),
                    force_btn: Some(force_btn),
                }
            }
        });

        // Process Inspector `(i)` sheet layout.
        let inspect_sheet = input.inspect_children.map(|children| {
            let card_w = (500.0 * s).min(w - 48.0 * s).round();
            let card_h = (446.0 * s).min(h - 60.0 * s).round();
            let card = RectF::new(
                ((w - card_w) * 0.5).round(),
                ((h - card_h) * 0.48).round(),
                card_w,
                card_h,
            );
            let btn_h = (28.0 * s).round();
            let btn_y = card.bottom() - btn_h - 14.0 * s;
            let close_w = (84.0 * s).round();
            let quit_w = (132.0 * s).round();
            let close_btn = RectF::new(card.right() - 16.0 * s - close_w, btn_y, close_w, btn_h);
            let quit_btn = RectF::new(card.x + 16.0 * s, btn_y, quit_w, btn_h);

            let mini_h = (22.0 * s).round();
            let mini_y = card.y + (164.0 * s).round();
            let reveal_w = (128.0 * s).round();
            let copy_w = (156.0 * s).round();
            let reveal_btn = RectF::new(card.right() - 16.0 * s - reveal_w, mini_y, reveal_w, mini_h);
            let copy_path_btn = RectF::new(reveal_btn.x - 8.0 * s - copy_w, mini_y, copy_w, mini_h);

            let children_y = card.y + (342.0 * s).round();
            let child_row_h = (20.0 * s).round();
            let max_children = (((btn_y - 10.0 * s - children_y) / child_row_h).floor() as isize)
                .clamp(0, 4) as usize;
            let mut child_rows = Vec::with_capacity(max_children);
            for (i, &cpid) in children.iter().take(max_children).enumerate() {
                child_rows.push((
                    cpid,
                    RectF::new(
                        card.x + 18.0 * s,
                        children_y + i as f32 * child_row_h,
                        card.width - 36.0 * s,
                        child_row_h,
                    ),
                ));
            }

            InspectLayout {
                card,
                close_btn,
                copy_path_btn,
                reveal_btn,
                quit_btn,
                child_rows,
            }
        });

        // Open in-window Liquid Glass popup menu layout.
        let menu = input.popup_menu.map(|m| {
            let menu_w = (232.0 * s).round();
            let pad_y = (6.0 * s).round();
            let mut row_heights = Vec::with_capacity(m.rows.len());
            let mut total_h = pad_y * 2.0;
            for row in &m.rows {
                let rh = match row {
                    MenuRow::Action { .. } => (24.0 * s).round(),
                    MenuRow::Section(_) => (20.0 * s).round(),
                    MenuRow::Separator => (9.0 * s).round(),
                };
                row_heights.push(rh);
                total_h += rh;
            }
            let margin = (8.0 * s).round();
            let mx = m.anchor.0.clamp(margin, (w - menu_w - margin).max(margin));
            let my = m.anchor.1.clamp(margin, (h - total_h - margin).max(margin));
            let card = RectF::new(mx, my, menu_w, total_h);
            let mut row_rects = Vec::with_capacity(m.rows.len());
            let mut ry = card.y + pad_y;
            for rh in row_heights {
                row_rects.push(RectF::new(card.x + 5.0 * s, ry, card.width - 10.0 * s, rh));
                ry += rh;
            }
            MenuLayout { card, row_rects }
        });

        Self {
            width: w,
            height: h,
            scale: s,
            lights,
            toolbar,
            title_rect,
            subtitle_rect,
            action_capsule,
            quit_btn,
            inspect_btn,
            more_btn,
            tabs_track,
            tabs,
            search_pill,
            search_text,
            search_clear,
            status_banner,
            table_header,
            columns,
            table_viewport,
            visible_rows,
            max_scroll,
            footer,
            footer_left,
            footer_graph_area,
            footer_graph_box,
            footer_right,
            quit_dialog,
            inspect_sheet,
            menu,
        }
    }

    pub(super) fn tab_rect(&self, tab: ActivityTab) -> RectF {
        self.tabs
            .iter()
            .find(|(t, _)| *t == tab)
            .map_or(self.tabs[0].1, |(_, r)| *r)
    }

    pub(super) fn is_toolbar_drag_area(&self, x: f32, y: f32) -> bool {
        if self.menu.is_some() || self.quit_dialog.is_some() || self.inspect_sheet.is_some() {
            return false;
        }
        if !self.toolbar.contains(x, y) {
            return false;
        }
        if self.lights.hit_button(x, y).is_some() {
            return false;
        }
        if self.action_capsule.contains(x, y)
            || self.more_btn.contains(x, y)
            || self.tabs_track.contains(x, y)
            || self.search_pill.contains(x, y)
        {
            return false;
        }
        true
    }

    /// Hit-tests pointer `(x, y)` in physical pixels, honoring modal overlay Z-order.
    pub(super) fn hit_test(&self, x: f32, y: f32, popup_menu: Option<&PopupMenu>) -> Option<Hit> {
        if let (Some(ml), Some(pm)) = (&self.menu, popup_menu) {
            if ml.card.contains(x, y) {
                for (i, rect) in ml.row_rects.iter().enumerate() {
                    if rect.contains(x, y)
                        && matches!(
                            pm.rows.get(i),
                            Some(MenuRow::Action { enabled: true, .. })
                        )
                    {
                        return Some(Hit::MenuItem(i));
                    }
                }
            }
            return None;
        }

        if let Some(qd) = self.quit_dialog {
            if qd.cancel_btn.contains(x, y) {
                return Some(Hit::QuitDialogCancel);
            }
            if qd.quit_btn.is_some_and(|r| r.contains(x, y)) {
                return Some(Hit::QuitDialogQuit);
            }
            if qd.force_btn.is_some_and(|r| r.contains(x, y)) {
                return Some(Hit::QuitDialogForce);
            }
            return None;
        }

        if let Some(ins) = &self.inspect_sheet {
            if ins.close_btn.contains(x, y) {
                return Some(Hit::InspectClose);
            }
            if ins.copy_path_btn.contains(x, y) {
                return Some(Hit::InspectCopyPath);
            }
            if ins.reveal_btn.contains(x, y) {
                return Some(Hit::InspectReveal);
            }
            if ins.quit_btn.contains(x, y) {
                return Some(Hit::InspectQuit);
            }
            for &(pid, rect) in &ins.child_rows {
                if rect.contains(x, y) {
                    return Some(Hit::InspectChild(pid));
                }
            }
            return None;
        }

        if self.quit_btn.contains(x, y) {
            return Some(Hit::QuitBtn);
        }
        if self.inspect_btn.contains(x, y) {
            return Some(Hit::InspectBtn);
        }
        if self.more_btn.contains(x, y) {
            return Some(Hit::MoreBtn);
        }
        for (tab, rect) in self.tabs {
            if rect.contains(x, y) {
                return Some(Hit::Tab(tab));
            }
        }
        if self.search_clear.is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::SearchClear);
        }
        if self.search_pill.contains(x, y) {
            return Some(Hit::SearchField);
        }

        if self.table_header.contains(x, y) {
            for col in &self.columns {
                if col.resize_handle.contains(x, y) {
                    return Some(Hit::ColumnResize(col.id));
                }
            }
            for col in &self.columns {
                if col.rect.contains(x, y) {
                    return Some(Hit::ColumnHeader(col.id));
                }
            }
        }

        if self.table_viewport.contains(x, y) {
            for row in &self.visible_rows {
                if row.rect.contains(x, y) {
                    if row.disclosure_rect.is_some_and(|r| r.contains(x, y)) {
                        return Some(Hit::Disclosure(row.visible_idx));
                    }
                    return Some(Hit::Row(row.visible_idx));
                }
            }
        }

        None
    }

    /// Keyboard Tab focus order for the main window controls.
    pub(super) fn focus_ring_controls(&self, has_selection: bool) -> Vec<Hit> {
        let mut out = Vec::with_capacity(8);
        if has_selection {
            out.push(Hit::QuitBtn);
            out.push(Hit::InspectBtn);
        }
        out.push(Hit::MoreBtn);
        out.push(Hit::Tab(ActivityTab::Cpu));
        out.push(Hit::Tab(ActivityTab::Memory));
        out.push(Hit::SearchField);
        if !self.visible_rows.is_empty() {
            out.push(Hit::Row(0));
        }
        out
    }
}
