//! DIP-space geometry, pixel snapping, hit-testing, header relocation, and Tab order
//! for Mako Calculator (Basic 4×5 + floating History sidebar).

use calc_core::{BinaryOp, HistoryBucket, HistoryEntry};
use mako_chrome::{TrafficLightMetrics, TrafficLightSide, TrafficLightsLayout, WindowCapabilities};
use mako_ui::geom::{RectF, snap_rect};
use shell_core::Language;

/// Outer body width of the Basic calculator (DIPs): `12 + 4×46 + 3×8 + 12 = 232`.
pub(crate) const BASIC_WIDTH_DIP: f32 = 232.0;
/// Outer body height of the Basic calculator (DIPs).
pub(crate) const BASIC_HEIGHT_DIP: f32 = 378.0;
/// Horizontal padding around the keypad and display (DIPs).
pub(crate) const PAD_DIP: f32 = 12.0;
/// Basic circular key diameter (DIPs).
pub(crate) const BASIC_KEY_SIZE_DIP: f32 = 46.0;
/// Gap between adjacent Basic keys (DIPs).
pub(crate) const BASIC_KEY_GAP_DIP: f32 = 8.0;
/// Circular button radius (DIPs).
pub(crate) const BASIC_KEY_RADIUS_DIP: f32 = 23.0;
/// Width of the floating History sidebar pane (DIPs).
pub(crate) const SIDEBAR_WIDTH_DIP: f32 = 220.0;
/// Inset between the window outer edge and the floating History sidebar card (DIPs).
pub(crate) const SIDEBAR_INSET_DIP: f32 = 8.0;
/// Extra window width contributed by the open History sidebar (`220 + 8 = 228 DIP`).
pub(crate) const SIDEBAR_SPAN_DIP: f32 = SIDEBAR_WIDTH_DIP + SIDEBAR_INSET_DIP;
/// Concentric corner radius of the floating History sidebar (`26 - 8 = 18 DIP`).
pub(crate) const SIDEBAR_RADIUS_DIP: f32 = 18.0;
/// Circular header glass button size (DIPs).
pub(crate) const HEADER_BTN_SIZE_DIP: f32 = 30.0;
/// Height of the top drag/header strip (DIPs).
pub(crate) const HEADER_HEIGHT_DIP: f32 = 44.0;
/// Height of one History bucket header row (DIPs).
pub(crate) const HISTORY_HEADER_H_DIP: f32 = 24.0;
/// Height of one History entry row (DIPs).
pub(crate) const HISTORY_ROW_H_DIP: f32 = 48.0;
/// Horizontal fade width applied on the left edge of an overflowing display (DIPs).
pub(crate) const DISPLAY_FADE_DIP: f32 = 24.0;
/// Threshold of `sidebar_t` during expand/collapse where the compact overflow `>>` glyph shows.
const OVERFLOW_VISIBLE_THRESHOLD: f32 = 0.08;
const OVERFLOW_MAX_THRESHOLD: f32 = 0.42;

/// Visual role of a key in the Basic 4×5 grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyRole {
    Utility,
    Digit,
    Operator,
}

/// Logical key identity in the Basic 4×5 grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum BasicKey {
    Backspace,
    Clear,
    Percent,
    Divide,
    Digit(u8),
    Multiply,
    Subtract,
    Add,
    Negate,
    Decimal,
    Equals,
}

impl BasicKey {
    pub(crate) const fn role(self) -> KeyRole {
        match self {
            Self::Backspace | Self::Clear | Self::Percent => KeyRole::Utility,
            Self::Divide | Self::Multiply | Self::Subtract | Self::Add | Self::Equals => {
                KeyRole::Operator
            }
            Self::Digit(_) | Self::Negate | Self::Decimal => KeyRole::Digit,
        }
    }

    pub(crate) const fn binary_op(self) -> Option<BinaryOp> {
        match self {
            Self::Divide => Some(BinaryOp::Div),
            Self::Multiply => Some(BinaryOp::Mul),
            Self::Subtract => Some(BinaryOp::Sub),
            Self::Add => Some(BinaryOp::Add),
            _ => None,
        }
    }

    /// Exact 4×5 Basic keypad layout (row-major, matching `final 1.mp4`).
    pub(crate) const GRID: [[Self; 4]; 5] = [
        [Self::Backspace, Self::Clear, Self::Percent, Self::Divide],
        [Self::Digit(7), Self::Digit(8), Self::Digit(9), Self::Multiply],
        [Self::Digit(4), Self::Digit(5), Self::Digit(6), Self::Subtract],
        [Self::Digit(1), Self::Digit(2), Self::Digit(3), Self::Add],
        [Self::Negate, Self::Digit(0), Self::Decimal, Self::Equals],
    ];
}

/// Every interactive target in the Basic + History calculator window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum CalcHit {
    Close,
    Minimize,
    Maximize,
    SidebarToggle,
    Trash,
    Overflow,
    ModeButton,
    Key(BasicKey),
    Display,
    HistoryRow(u64),
}

/// One placed keypad button in physical body-local pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct KeyRect {
    pub(crate) key: BasicKey,
    pub(crate) rect: RectF,
    pub(crate) radius: f32,
}

/// One visible item inside the floating History sidebar list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum HistoryItemLayout {
    Header {
        bucket: HistoryBucket,
        year: i32,
        month: u8,
        rect: RectF,
        divider_before: bool,
    },
    Entry {
        id: u64,
        rect: RectF,
    },
}

/// Complete computed geometry for one frame (physical pixels, origin = top-left of body).
#[derive(Debug, Clone)]
pub(crate) struct CalcLayout {
    pub(crate) scale: f32,
    pub(crate) body_w_dip: f32,
    pub(crate) body_h_dip: f32,
    pub(crate) body_rect: RectF,
    pub(crate) sidebar_t: f32,
    pub(crate) sidebar_card: Option<RectF>,
    pub(crate) sidebar_clip: Option<RectF>,
    pub(crate) sidebar_list_rect: Option<RectF>,
    pub(crate) history_items: Vec<HistoryItemLayout>,
    pub(crate) history_content_h: f32,
    pub(crate) history_max_scroll: f32,
    pub(crate) traffic_lights: TrafficLightsLayout,
    pub(crate) sidebar_btn: RectF,
    pub(crate) trash_btn: Option<RectF>,
    pub(crate) overflow_btn: Option<RectF>,
    pub(crate) mode_btn: RectF,
    pub(crate) main_origin_x: f32,
    pub(crate) secondary_display: RectF,
    pub(crate) primary_display: RectF,
    pub(crate) keys: [KeyRect; 20],
    pub(crate) header_drag_max_y: f32,
}

impl CalcLayout {
    /// Builds snapped geometry for the given animation progress `sidebar_t` (`0..=1`).
    pub(crate) fn compute(
        scale: f32,
        sidebar_t: f32,
        entries: &[HistoryEntry],
        now_unix_s: i64,
        utc_offset_secs: i32,
        history_scroll_px: f32,
        lang: Language,
    ) -> Self {
        let _ = lang;
        let t = sidebar_t.clamp(0.0, 1.0);
        let body_w_dip = BASIC_WIDTH_DIP + SIDEBAR_SPAN_DIP * t;
        let body_h_dip = BASIC_HEIGHT_DIP;
        let bw = (body_w_dip * scale).round();
        let bh = (body_h_dip * scale).round();
        let body_rect = RectF::new(0.0, 0.0, bw, bh);

        let main_x_dip = SIDEBAR_SPAN_DIP * t;
        let main_origin_x = (main_x_dip * scale).round();

        let show_sidebar = t > 0.001;
        let sidebar_card = show_sidebar.then(|| {
            let vis_w = (SIDEBAR_WIDTH_DIP * t).max(1.0);
            snap_rect(RectF::new(
                SIDEBAR_INSET_DIP * scale,
                SIDEBAR_INSET_DIP * scale,
                vis_w * scale,
                (body_h_dip - SIDEBAR_INSET_DIP * 2.0) * scale,
            ))
        });
        let sidebar_clip = sidebar_card;

        // Traffic lights & header controls relocate into the sidebar once it opens (`pasted-image-1.png`).
        let metrics = TrafficLightMetrics::MACOS_STANDARD;
        // Origin is top-left of the 12 DIP orb (centered vertically at y=22 closed, y=26 open).
        let lights_origin = if t >= 0.5 {
            (
                (SIDEBAR_INSET_DIP + 12.0) * scale,
                (SIDEBAR_INSET_DIP + 12.0) * scale,
            )
        } else {
            (12.0 * scale, 16.0 * scale)
        };
        let traffic_lights = TrafficLightsLayout::compute_at(
            lights_origin.0,
            lights_origin.1,
            scale,
            metrics,
            TrafficLightSide::Left,
        );

        let btn_px = (HEADER_BTN_SIZE_DIP * scale).round();
        let (sidebar_btn, trash_btn, overflow_btn) = if t >= 0.5 {
            let card_r = (SIDEBAR_INSET_DIP + SIDEBAR_WIDTH_DIP) * scale;
            let btn_y = ((SIDEBAR_INSET_DIP + 3.0) * scale).round();
            let sb = snap_rect(RectF::new(card_r - 8.0 * scale - btn_px, btn_y, btn_px, btn_px));
            let tr = snap_rect(RectF::new(sb.x - 6.0 * scale - btn_px, btn_y, btn_px, btn_px));
            (sb, Some(tr), None)
        } else {
            let btn_y = (7.0 * scale).round();
            let sb_x = (78.0 * scale).round();
            let sb = snap_rect(RectF::new(sb_x, btn_y, btn_px, btn_px));
            let ov = (t > OVERFLOW_VISIBLE_THRESHOLD && t < OVERFLOW_MAX_THRESHOLD).then(|| {
                snap_rect(RectF::new(sb.right() + 6.0 * scale, btn_y, btn_px, btn_px))
            });
            (sb, None, ov)
        };

        let mode_btn = snap_rect(RectF::new(
            bw - (PAD_DIP + HEADER_BTN_SIZE_DIP) * scale,
            (7.0 * scale).round(),
            btn_px,
            btn_px,
        ));

        // Display band inside the Basic pane.
        let disp_x = main_origin_x + (16.0 * scale).round();
        let disp_w = ((BASIC_WIDTH_DIP - 32.0) * scale).round().max(1.0);
        let secondary_display = snap_rect(RectF::new(
            disp_x,
            (38.0 * scale).round(),
            disp_w,
            (18.0 * scale).round(),
        ));
        let primary_display = snap_rect(RectF::new(
            disp_x,
            (56.0 * scale).round(),
            disp_w,
            (42.0 * scale).round(),
        ));

        // 4×5 Basic circular grid (`y = 104..366 DIP`).
        let keypad_top_dip = BASIC_HEIGHT_DIP - PAD_DIP - (5.0 * BASIC_KEY_SIZE_DIP + 4.0 * BASIC_KEY_GAP_DIP);
        let mut keys = Vec::with_capacity(20);
        for (r, row) in BasicKey::GRID.iter().enumerate() {
            for (c, &key) in row.iter().enumerate() {
                let x_dip = main_x_dip + PAD_DIP + c as f32 * (BASIC_KEY_SIZE_DIP + BASIC_KEY_GAP_DIP);
                let y_dip = keypad_top_dip + r as f32 * (BASIC_KEY_SIZE_DIP + BASIC_KEY_GAP_DIP);
                let rect = snap_rect(RectF::new(
                    x_dip * scale,
                    y_dip * scale,
                    BASIC_KEY_SIZE_DIP * scale,
                    BASIC_KEY_SIZE_DIP * scale,
                ));
                keys.push(KeyRect {
                    key,
                    rect,
                    radius: BASIC_KEY_RADIUS_DIP * scale,
                });
            }
        }
        let keys: [KeyRect; 20] = keys.try_into().expect("Basic 4x5 grid always has 20 keys");

        // History list items (only laid out when sidebar is visible).
        let (sidebar_list_rect, history_items, history_content_h, history_max_scroll) =
            if let Some(card) = sidebar_card {
                let list_x = card.x + 6.0 * scale;
                let list_y = card.y + 42.0 * scale;
                let list_w = (card.width - 12.0 * scale).max(1.0);
                let list_h = (card.bottom() - 8.0 * scale - list_y).max(1.0);
                let list_rect = RectF::new(list_x, list_y, list_w, list_h);

                let mut items = Vec::new();
                let mut cursor_y = 0.0f32;
                let mut prev_bucket: Option<(HistoryBucket, i32, u8)> = None;
                let header_h = (HISTORY_HEADER_H_DIP * scale).round();
                let row_h = (HISTORY_ROW_H_DIP * scale).round();
                for entry in entries {
                    let b = calc_core::bucket_for(
                        entry.timestamp_unix_s,
                        now_unix_s,
                        utc_offset_secs,
                    );
                    let group = match b {
                        HistoryBucket::MonthYear { year, month } => (b, year, month),
                        other => (other, 0, 0),
                    };
                    if prev_bucket != Some(group) {
                        let divider_before = prev_bucket.is_some();
                        if divider_before {
                            cursor_y += (6.0 * scale).round();
                        }
                        items.push(HistoryItemLayout::Header {
                            bucket: b,
                            year: group.1,
                            month: group.2,
                            rect: RectF::new(list_x, list_y + cursor_y, list_w, header_h),
                            divider_before,
                        });
                        cursor_y += header_h;
                        prev_bucket = Some(group);
                    }
                    items.push(HistoryItemLayout::Entry {
                        id: entry.id,
                        rect: RectF::new(list_x, list_y + cursor_y, list_w, row_h),
                    });
                    cursor_y += row_h + (2.0 * scale).round();
                }
                let max_scroll = (cursor_y - list_h).max(0.0);
                let clamped = history_scroll_px.clamp(0.0, max_scroll);
                if clamped > 0.0 {
                    for item in &mut items {
                        match item {
                            HistoryItemLayout::Header { rect, .. }
                            | HistoryItemLayout::Entry { rect, .. } => rect.y -= clamped,
                        }
                    }
                }
                (Some(list_rect), items, cursor_y, max_scroll)
            } else {
                (None, Vec::new(), 0.0, 0.0)
            };

        Self {
            scale,
            body_w_dip,
            body_h_dip,
            body_rect,
            sidebar_t: t,
            sidebar_card,
            sidebar_clip,
            sidebar_list_rect,
            history_items,
            history_content_h,
            history_max_scroll,
            traffic_lights,
            sidebar_btn,
            trash_btn,
            overflow_btn,
            mode_btn,
            main_origin_x,
            secondary_display,
            primary_display,
            keys,
            header_drag_max_y: (HEADER_HEIGHT_DIP * scale).round(),
        }
    }

    pub(crate) fn capabilities(modal_open: bool) -> WindowCapabilities {
        WindowCapabilities {
            closable: !modal_open,
            minimizable: !modal_open,
            maximizable: false,
            resizable: false,
        }
    }

    pub(crate) fn key_rect(&self, key: BasicKey) -> RectF {
        self.keys
            .iter()
            .find(|k| k.key == key)
            .map_or(RectF::new(0.0, 0.0, 0.0, 0.0), |k| k.rect)
    }

    pub(crate) fn history_row_rect(&self, id: u64) -> Option<RectF> {
        self.history_items.iter().find_map(|item| match *item {
            HistoryItemLayout::Entry { id: eid, rect } if eid == id => Some(rect),
            _ => None,
        })
    }

    /// Hit-tests a body-local physical pixel coordinate.
    pub(crate) fn hit_test(&self, x: f32, y: f32) -> Option<CalcHit> {
        if let Some(kind) = self.traffic_lights.hit_button(x, y) {
            return Some(match kind {
                mako_chrome::TrafficLightKind::Close => CalcHit::Close,
                mako_chrome::TrafficLightKind::Minimize => CalcHit::Minimize,
                mako_chrome::TrafficLightKind::Maximize => CalcHit::Maximize,
            });
        }
        if self.sidebar_btn.contains(x, y) {
            return Some(CalcHit::SidebarToggle);
        }
        if self.trash_btn.is_some_and(|r| r.contains(x, y)) {
            return Some(CalcHit::Trash);
        }
        if self.overflow_btn.is_some_and(|r| r.contains(x, y)) {
            return Some(CalcHit::Overflow);
        }
        if self.mode_btn.contains(x, y) {
            return Some(CalcHit::ModeButton);
        }
        for k in &self.keys {
            // Circular hit test matches the visual button silhouette accurately.
            let dx = x - k.rect.center_x();
            let dy = y - k.rect.center_y();
            if dx * dx + dy * dy <= k.radius * k.radius {
                return Some(CalcHit::Key(k.key));
            }
        }
        if let Some(list_rect) = self.sidebar_list_rect
            && list_rect.contains(x, y)
        {
            for item in &self.history_items {
                if let HistoryItemLayout::Entry { id, rect } = *item
                    && rect.contains(x, y)
                {
                    return Some(CalcHit::HistoryRow(id));
                }
            }
        }
        if self.primary_display.contains(x, y) || self.secondary_display.contains(x, y) {
            return Some(CalcHit::Display);
        }
        None
    }

    /// True if `(x, y)` sits inside the draggable window background (excluding interactive items).
    pub(crate) fn is_drag_area(&self, x: f32, y: f32) -> bool {
        self.body_rect.contains(x, y)
            && self.hit_test(x, y).is_none()
            && y < self.primary_display.bottom()
    }

    /// Deterministic keyboard Tab traversal order covering every visible interactive control.
    pub(crate) fn tab_order(&self) -> Vec<CalcHit> {
        let mut order = Vec::with_capacity(24);
        order.push(CalcHit::SidebarToggle);
        if self.trash_btn.is_some() {
            order.push(CalcHit::Trash);
        }
        order.push(CalcHit::ModeButton);
        for row in &BasicKey::GRID {
            for &key in row {
                order.push(CalcHit::Key(key));
            }
        }
        order
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use calc_core::CalcMode;

    #[test]
    fn basic_and_history_dimensions_match_spec_exactly() {
        let closed = CalcLayout::compute(1.0, 0.0, &[], 1_700_000_000, 0, 0.0, Language::PtBr);
        assert_eq!((closed.body_rect.width, closed.body_rect.height), (232.0, 378.0));
        assert!(closed.sidebar_card.is_none());
        assert!(closed.trash_btn.is_none());
        assert_eq!(closed.keys.len(), 20);
        // Check exact 12 + 4*46 + 3*8 + 12 = 232 DIP symmetry.
        assert_eq!(closed.key_rect(BasicKey::Backspace).x, 12.0);
        assert_eq!(closed.key_rect(BasicKey::Divide).right(), 220.0);
        assert_eq!(closed.key_rect(BasicKey::Equals).bottom(), 366.0);

        // Open sidebar at 100%, 150%, 200% DPI.
        let open = CalcLayout::compute(1.0, 1.0, &[], 1_700_000_000, 0, 0.0, Language::PtBr);
        assert_eq!((open.body_rect.width, open.body_rect.height), (460.0, 378.0));
        let card = open.sidebar_card.unwrap();
        assert_eq!((card.x, card.y, card.width, card.height), (8.0, 8.0, 220.0, 362.0));
        assert!(open.trash_btn.is_some());
        // Header controls relocate inside the sidebar card.
        assert!(open.sidebar_btn.right() <= card.right());
        assert!(open.trash_btn.unwrap().x >= card.x);
        // Mode button stays top-right of the entire window.
        assert_eq!(open.mode_btn.right(), 448.0);

        let open_150 = CalcLayout::compute(1.5, 1.0, &[], 1_700_000_000, 0, 0.0, Language::PtBr);
        assert_eq!((open_150.body_rect.width, open_150.body_rect.height), (690.0, 567.0));
        let open_200 = CalcLayout::compute(2.0, 1.0, &[], 1_700_000_000, 0, 0.0, Language::PtBr);
        assert_eq!((open_200.body_rect.width, open_200.body_rect.height), (920.0, 756.0));
    }

    #[test]
    fn overflow_button_appears_during_narrow_sidebar_transition() {
        let mid = CalcLayout::compute(1.0, 0.22, &[], 1_700_000_000, 0, 0.0, Language::PtBr);
        assert!(mid.overflow_btn.is_some());
        let closed = CalcLayout::compute(1.0, 0.0, &[], 1_700_000_000, 0, 0.0, Language::PtBr);
        assert!(closed.overflow_btn.is_none());
        let open = CalcLayout::compute(1.0, 1.0, &[], 1_700_000_000, 0, 0.0, Language::PtBr);
        assert!(open.overflow_btn.is_none());
    }

    #[test]
    fn circular_hit_test_and_tab_order_cover_all_controls() {
        let entries = vec![HistoryEntry {
            id: 42,
            timestamp_unix_s: 1_700_000_000,
            expr_plain: "200+15%".into(),
            tokens: Vec::new(),
            result_exact: "230".into(),
            mode: CalcMode::Basic,
        }];
        let layout = CalcLayout::compute(1.0, 1.0, &entries, 1_700_000_000, 0, 0.0, Language::PtBr);
        let div = layout.key_rect(BasicKey::Divide);
        assert_eq!(layout.hit_test(div.center_x(), div.center_y()), Some(CalcHit::Key(BasicKey::Divide)));
        // Far corner outside circular silhouette must NOT hit the circular key.
        assert_eq!(layout.hit_test(div.x + 0.5, div.y + 0.5), None);
        // History entry row is hit-testable.
        let row = layout.history_row_rect(42).unwrap();
        assert_eq!(layout.hit_test(row.center_x(), row.center_y()), Some(CalcHit::HistoryRow(42)));
        // Maximize capability is strictly false.
        assert!(!CalcLayout::capabilities(false).maximizable);
        // Tab order includes sidebar, trash, mode, and all 20 keys.
        assert_eq!(layout.tab_order().len(), 23);
    }
}
