//! Where everything of the launcher goes: its size on a display, the search field along its top,
//! its side column, its page, and at its bottom the tabs and, across from them, the user's account. All in DIPs from the panel's top-left.

use shell_core::{LauncherCard, LauncherPreferences, LauncherSize, LauncherTab, ScreenRect};

use super::UiRect;
use super::deeds::Board;
use super::split;
use crate::launcher::docks::{DockGlass, DockSide};
use crate::launcher::pour::{CORNER, GAP};

/// Between the panel's edge and what is on it.
pub(super) const INSET: f32 = 20.0;
/// The search field's height. Its round ends go around the panel's own corner evenly: that has
/// `CORNER`, and the field lies `INSET` in from it.
pub(super) const BAR_H: f32 = 2.0 * (CORNER - INSET);
/// The height of what is along the bottom, the tabs, the account and the power button: an icon with its
/// name under it. Larger, it lies nearer to the edge, around the same corner as evenly.
pub(super) const FOOT_H: f32 = 56.0;
pub(super) const FOOT_INSET: f32 = CORNER - FOOT_H * 0.5;
/// Between either and the page.
const BAR_GAP: f32 = 16.0;
/// Between the account and the power button.
const POWER_GAP: f32 = 10.0;
/// The least between the tabs and the account.
const APART: f32 = 48.0;
const COLUMN_GAP: f32 = 24.0;
/// A page's header, or its row of chips, with the room under it.
pub(super) const HEADER_H: f32 = 34.0;
pub(super) const CHIPS_H: f32 = 48.0;
pub(super) const CHIP_H: f32 = 34.0;
const SECTION_GAP: f32 = 14.0;
/// A tab bar's ends, outside its first and last button.
pub(super) const TABS_PAD: f32 = 5.0;
/// A tab's button: as wide as it likes, and the least its name fits in.
const TAB_W: f32 = 74.0;
const TAB_LEAST: f32 = 56.0;
/// Between the tabs and the drops the power button splits into.
const SPLIT_GAP: f32 = 8.0;

/// Kept free above the panel, for the top bar, and beside it.
const TOP_MARGIN: f32 = 44.0;
const SIDE_MARGIN: f32 = 10.0;
/// Narrower than this there is no side column: the page needs the room.
const COLUMN_FROM: f32 = 740.0;

/// What of the launcher to show, as far as its layout goes.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Choice {
    pub tabs: Vec<LauncherTab>,
    pub cards: Vec<LauncherCard>,
    pub size: LauncherSize,
    pub power: bool,
    /// How wide the account's button would be, with its name.
    pub account: f32,
    pub most_used: bool,
    pub recent_files: bool,
}

impl Choice {
    pub(super) fn of(preferences: &LauncherPreferences) -> Self {
        let preferences = preferences.sanitize();
        Self {
            tabs: preferences.shown_tabs(),
            cards: preferences.shown_cards(),
            size: preferences.size,
            power: preferences.show_power,
            account: FOOT_H,
            most_used: preferences.show_most_used,
            recent_files: preferences.show_recent_files,
        }
    }
}

/// Cells in rows, from a corner.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Grid {
    pub x: f32,
    pub y: f32,
    pub cols: usize,
    pub cell_w: f32,
    pub cell_h: f32,
    pub gap: f32,
    /// The most rows shown without scrolling.
    pub rows: usize,
}

impl Grid {
    fn across(area: UiRect, cols: usize, cell_h: f32, gap: f32) -> Self {
        Self {
            x: area.x,
            y: area.y,
            cols,
            cell_w: (area.w - gap * (cols - 1) as f32) / cols as f32,
            cell_h,
            gap,
            rows: ((area.h + gap) / (cell_h + gap)).floor().max(0.0) as usize,
        }
    }

    pub(super) fn cell(&self, at: usize) -> UiRect {
        let (col, row) = ((at % self.cols) as f32, (at / self.cols) as f32);
        UiRect::new(
            self.x + col * (self.cell_w + self.gap),
            self.y + row * (self.cell_h + self.gap),
            self.cell_w,
            self.cell_h,
        )
    }

    /// As many as show without scrolling.
    pub(super) fn fits(&self) -> usize {
        self.cols * self.rows
    }

    /// How tall `count` of them are.
    pub(super) fn height(&self, count: usize) -> f32 {
        let rows = count.div_ceil(self.cols) as f32;
        (rows * (self.cell_h + self.gap) - self.gap).max(0.0)
    }

    /// The same with at most `rows` of them.
    fn with_rows(mut self, rows: usize) -> Self {
        self.rows = self.rows.min(rows);
        self
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Plan {
    pub w: f32,
    pub h: f32,
    /// The side column's cards that fit, from the top.
    pub cards: Vec<(LauncherCard, UiRect)>,
    pub page: UiRect,
    pub field: UiRect,
    /// The tabs' buttons, and the glass they lie on; none with a single tab.
    pub tabs: Vec<(LauncherTab, UiRect)>,
    pub tab_bar: Option<UiRect>,
    pub power: Option<UiRect>,
    /// Only the picture where there is no room for the name.
    pub account: UiRect,
    pub app_icon: f32,
    /// The first page: the apps used most, then the files opened last.
    pub used: Option<Grid>,
    pub recents_y: f32,
    pub recents: Option<Grid>,
    pub apps: Grid,
    pub files: Grid,
    pub actions: Board,
    pub clips: Grid,
}

impl Plan {
    /// The launcher as chosen, as far as `room_w` by `room_h` DIPs allow.
    pub(super) fn within(room_w: f32, room_h: f32, choice: &Choice) -> Self {
        let (want_w, want_h, column_w, app_icon) = match choice.size {
            LauncherSize::Compact => (900.0, 568.0, 250.0, 54.0),
            LauncherSize::Standard => (1100.0, 640.0, 286.0, 62.0),
            LauncherSize::Large => (1280.0, 716.0, 304.0, 66.0),
        };
        let column = !choice.cards.is_empty() && room_w.min(want_w) >= COLUMN_FROM;
        let beside = if column { column_w + COLUMN_GAP } else { 0.0 };
        let w = if column {
            want_w
        } else {
            want_w - column_w - COLUMN_GAP
        };
        let (w, h) = (w.min(room_w).floor(), f32::min(want_h, room_h).floor());

        // The search field along the top, where one looks first.
        let field = UiRect::new(INSET, INSET, w - 2.0 * INSET, BAR_H);
        // At the bottom, from the right end: the power button, and the account beside it.
        let bar_y = h - FOOT_INSET - FOOT_H;
        let mut right = w - FOOT_INSET;
        let mut power = None;
        if choice.power {
            power = Some(UiRect::new(right - FOOT_H, bar_y, FOOT_H, FOOT_H));
            right -= FOOT_H + POWER_GAP;
        }
        let count = choice.tabs.len() as f32;
        let tabs_want = if choice.tabs.len() > 1 { count * TAB_W + 2.0 * TABS_PAD } else { 0.0 };
        let named = choice.account.max(FOOT_H);
        let account_w = if FOOT_INSET + tabs_want + APART + named <= right { named } else { FOOT_H };
        let account = UiRect::new(right - account_w, bar_y, account_w, FOOT_H);
        let mut tabs = Vec::new();
        let mut tab_bar = None;
        if choice.tabs.len() > 1 {
            // Clear of the account, and of the drops that take its place.
            let end = match power {
                Some(power) => account.x.min(power.right() - split::REACH + APART * 0.25 - SPLIT_GAP),
                None => account.x,
            };
            let fits = (end - APART * 0.25 - FOOT_INSET - 2.0 * TABS_PAD) / count;
            let tab_w = fits.clamp(TAB_LEAST, TAB_W);
            let bar_w = count * tab_w + 2.0 * TABS_PAD;
            let bar = UiRect::new(FOOT_INSET, bar_y, bar_w, FOOT_H);
            tabs = choice
                .tabs
                .iter()
                .enumerate()
                .map(|(i, &tab)| {
                    let x = bar.x + TABS_PAD + i as f32 * tab_w;
                    (tab, UiRect::new(x, bar.y, tab_w, FOOT_H))
                })
                .collect();
            tab_bar = Some(bar);
        }

        let top = INSET + BAR_H + BAR_GAP;
        let above = bar_y - BAR_GAP - top;
        let cards = if column {
            stack(UiRect::new(INSET, top, column_w, above), &choice.cards)
        } else {
            Vec::new()
        };
        let x = INSET + beside;
        let page = UiRect::new(x, top, w - INSET - x, above);

        // Room for two lines of a name.
        let app_w = app_icon + 54.0;
        let app_h = app_icon + 54.0;
        let under = |top: f32| UiRect::new(page.x, page.y + top, page.w, page.h - top);
        let app_cols = ((page.w / app_w).floor() as usize).max(3);
        let apps = Grid::across(under(CHIPS_H), app_cols, app_h, 0.0);

        // The files' cards are as tall as the rows leave them.
        let file_cols = ((page.w / 178.0).round() as usize).clamp(2, 6);
        let files = {
            let area = under(CHIPS_H);
            let rows = ((area.h + 10.0) / 166.0).floor().max(1.0);
            let tall = ((area.h - (rows - 1.0) * 10.0) / rows).min(190.0);
            Grid::across(area, file_cols, tall, 10.0)
        };
        let (mut used, mut recents, mut recents_y) = (None, None, page.y);
        if choice.most_used {
            let all = Grid::across(under(HEADER_H), app_cols, app_h, 0.0);
            used = Some(all);
            if choice.recent_files {
                let left = |rows: usize| {
                    page.h - 2.0 * HEADER_H - SECTION_GAP - rows as f32 * app_h
                };
                let rows = (1..=all.rows).rev().find(|&rows| left(rows) >= 118.0);
                if let Some(rows) = rows {
                    used = Some(all.with_rows(rows));
                    let top = HEADER_H + rows as f32 * app_h + SECTION_GAP;
                    recents_y = page.y + top;
                    let tall = left(rows).min(172.0);
                    let area = UiRect::new(page.x, recents_y + HEADER_H, page.w, tall);
                    recents = Some(Grid::across(area, file_cols, tall, 10.0));
                }
            }
        } else if choice.recent_files {
            let area = under(HEADER_H);
            let rows = ((area.h + 10.0) / 166.0).floor().max(1.0);
            let tall = ((area.h - (rows - 1.0) * 10.0) / rows).min(200.0);
            recents = Some(Grid::across(area, file_cols, tall, 10.0));
        }
        let actions = Board::within(under(HEADER_H));
        let clips = {
            let area = under(HEADER_H);
            let cols = if page.w >= 480.0 { 2 } else { 1 };
            let rows = ((area.h + 12.0) / 124.0).floor().max(1.0);
            let tall = (area.h - (rows - 1.0) * 12.0) / rows;
            Grid::across(area, cols, tall.min(136.0), 12.0)
        };
        Self {
            w,
            h,
            cards,
            page,
            field,
            tabs,
            tab_bar,
            power,
            account,
            app_icon,
            used,
            recents_y,
            recents,
            apps,
            files,
            actions,
            clips,
        }
    }
}

/// The least room a card needs, and the room it would like.
const fn card_height(card: LauncherCard) -> (f32, f32) {
    match card {
        LauncherCard::Clock => (106.0, 196.0),
        LauncherCard::Music => (94.0, 148.0),
        LauncherCard::Controls => (60.0, 78.0),
        LauncherCard::Upcoming => (76.0, 128.0),
        LauncherCard::Levels => (82.0, 92.0),
    }
}

/// `cards` one under the other in `area`; those that do not fit are left out, from the last.
fn stack(area: UiRect, cards: &[LauncherCard]) -> Vec<(LauncherCard, UiRect)> {
    let gap_for = |count: usize| if count > 3 { 10.0 } else { 14.0 };
    let least = |count: usize| {
        let heights: f32 = cards[..count].iter().map(|&card| card_height(card).0).sum();
        heights + gap_for(count) * count.saturating_sub(1) as f32
    };
    let count = (0..=cards.len())
        .rev()
        .find(|&count| least(count) <= area.h)
        .unwrap_or(0);
    let gap = gap_for(count);
    // What is over goes to each as it likes, then to the clock.
    let mut over = area.h - least(count);
    let wanted: f32 = cards[..count]
        .iter()
        .map(|&card| card_height(card).1 - card_height(card).0)
        .sum();
    let share = if wanted > 0.0 { (over / wanted).min(1.0) } else { 0.0 };
    over -= wanted * share;
    let mut y = area.y;
    cards[..count]
        .iter()
        .map(|&card| {
            let (least, likes) = card_height(card);
            let mut h = least + (likes - least) * share;
            if card == LauncherCard::Clock {
                h += over.min(60.0);
            }
            let r = UiRect::new(area.x, y.round(), area.w, h.floor());
            y += h + gap;
            (card, r)
        })
        .collect()
}

/// The panel's place on screen, beside `dock` and centred on it, and what fits in it.
pub(super) fn place(
    display: ScreenRect,
    dock: DockGlass,
    scale: f32,
    choice: &Choice,
) -> (ScreenRect, Plan) {
    let (mx, my) = (display.x as f32, display.y as f32);
    let (mr, mb) = (display.right() as f32, display.bottom() as f32);
    let [dx, dy, dw, dh] = dock.rest;
    let (gap, side) = (GAP * scale, SIDE_MARGIN * scale);
    let top = my + TOP_MARGIN * scale;
    let (room_w, room_h) = match dock.side {
        DockSide::Bottom => (mr - mx - 2.0 * side, dy - gap - top),
        DockSide::Left => (mr - side - (dx + dw + gap), mb - side - top),
        DockSide::Right => (dx - gap - side - mx, mb - side - top),
    };
    let plan = Plan::within(room_w / scale, room_h / scale, choice);
    let (w, h) = ((plan.w * scale).round(), (plan.h * scale).round());
    let along = |middle: f32, size: f32, from: f32, to: f32| {
        (middle - size * 0.5).min(to - size).max(from)
    };
    let (x, y) = match dock.side {
        DockSide::Bottom => (
            along(dx + dw * 0.5, w, mx + side, mr - side),
            dy - gap - h,
        ),
        DockSide::Left => (dx + dw + gap, along(dy + dh * 0.5, h, top, mb - side)),
        DockSide::Right => (dx - gap - w, along(dy + dh * 0.5, h, top, mb - side)),
    };
    let card = ScreenRect::new(x.round() as i32, y.round() as i32, w as i32, h as i32);
    (card, plan)
}

/// Without a Dock to come out of: one just out of sight under the display.
pub(super) fn dock_below(display: ScreenRect, scale: f32) -> DockGlass {
    let (w, h) = (560.0 * scale, 62.0 * scale);
    let x = display.x as f32 + (display.width as f32 - w) * 0.5;
    let now = [x, display.bottom() as f32 + 2.0 * scale, w, h];
    DockGlass {
        now,
        rest: now,
        corner_radius: h * 0.30,
        side: DockSide::Bottom,
    }
}
