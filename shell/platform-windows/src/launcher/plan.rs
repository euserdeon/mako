//! Where everything of the launcher goes: its size on a display, its side column, its page, and
//! around them what each `LauncherStyle` puts where it likes: the search field, the tabs, the user's
//! account and the power button. All in DIPs from the panel's top-left.

use shell_core::{
    LauncherCard, LauncherPreferences, LauncherSize, LauncherStyle, LauncherTab, ScreenRect,
};

use super::UiRect;
use super::deeds::Board;
use super::split::Drops;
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

/// The panels as calm as a window: their corner, and one row of controls as a window's toolbar has
/// them. Round, they go around that corner as evenly.
pub(super) const CALM_CORNER: f32 = 32.0;
pub(super) const CALM_INSET: f32 = CALM_CORNER - ROW_H * 0.5;
pub(super) const ROW_H: f32 = 36.0;
const ROW_GAP: f32 = 9.0;
/// Between that row and what is under it, and between the page and the panel's end beside it: the
/// scroll bar goes there.
const UNDER_ROW: f32 = 16.0;
const PAGE_END: f32 = 20.0;
/// A tab in that row, which has only its icon, and the ends of the glass they lie on.
const ROW_TAB_W: f32 = 40.0;
const ROW_TAB_LEAST: f32 = 34.0;
const ROW_TABS_PAD: f32 = 3.0;
/// The search field there: no wider than one reads at a glance.
const ROW_FIELD_W: f32 = 460.0;
const ROW_FIELD_LEAST: f32 = 220.0;
/// Without a bar along the bottom they need no room for one.
const NO_FOOT: f32 = 64.0;

/// The sidebar: how far in from the panel's edge its glass lies, how wide it is, and its rows.
pub(super) const SIDE_INSET: f32 = 10.0;
const SIDE_W: f32 = 176.0;
const SIDE_PAD: f32 = 8.0;
const SIDE_ROW_H: f32 = 34.0;
const SIDE_ROW_GAP: f32 = 2.0;
/// Its corner is even with the panel's, and its rows' with its own.
pub(super) const SIDE_CORNER: f32 = CALM_CORNER - SIDE_INSET;
pub(super) const SIDE_ROW_CORNER: f32 = SIDE_CORNER - SIDE_PAD;
/// The account and the power button at its foot.
const SIDE_FOOT_H: f32 = 32.0;
/// How much wider the panel is for it.
const SIDE_ROOM: f32 = 140.0;

/// The launcher by itself in the middle of the display, as measured in macOS 26: the bar and what
/// it grows into, with the same top edge, the same middle and the same corner.
pub(super) const ALONE_W: f32 = 640.0;
const ALONE_WIDE: f32 = 844.0;
const ALONE_TALL: f32 = 577.0;
pub(super) const ALONE_BAR_H: f32 = 56.0;
/// The lines across it start this far in from its edges.
pub(super) const ALONE_INSET: f32 = 20.0;
/// Its categories, and the line under them.
const ALONE_CHIPS_Y: f32 = 67.0;
const ALONE_CHIP_H: f32 = 24.0;
const ALONE_CHIPS_H: f32 = 35.0;
/// Its apps: how far apart, how large, and where the first row begins. That one is of the apps used
/// most, parted from the others by a line with some more room around it.
const ALONE_APP_W: f32 = 112.5;
const ALONE_APP_H: f32 = 102.0;
const ALONE_APP_ICON: f32 = 61.0;
const ALONE_APPS_Y: f32 = 110.5;
pub(super) const ALONE_LEAD_GAP: f32 = 15.0;
/// Its tabs, at the bar's end.
const ALONE_TAB: f32 = 36.0;
const ALONE_TAB_GAP: f32 = 4.0;
const ALONE_TABS_END: f32 = 12.0;
/// Around what is found.
pub(super) const ALONE_FOUND_INSET: f32 = 10.0;
/// On a page: the button at the bar's start, which leads back to the bar, and the one at its end, with
/// the other pages: their side, and how far in from the panel's edge their middles are.
pub(super) const ALONE_BUTTON: f32 = 34.0;
pub(super) const ALONE_BACK_X: f32 = 32.5;
pub(super) const ALONE_MORE_X: f32 = 30.5;

/// Kept free above the panel, for the top bar, and beside it.
const TOP_MARGIN: f32 = 44.0;
const SIDE_MARGIN: f32 = 10.0;
/// Narrower than this there is no side column: the page needs the room.
const COLUMN_FROM: f32 = 740.0;

/// What of the launcher to show, as far as its layout goes.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Choice {
    pub style: LauncherStyle,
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
        let (mut tabs, mut cards) = (preferences.shown_tabs(), preferences.shown_cards());
        let alone = preferences.style.floats();
        if alone {
            // Its first page is the bar itself, and it always has the apps.
            tabs.retain(|&tab| tab != LauncherTab::Home);
            if !tabs.contains(&LauncherTab::Apps) {
                tabs.insert(0, LauncherTab::Apps);
            }
            cards.clear();
        }
        Self {
            style: preferences.style,
            tabs,
            cards,
            size: preferences.size,
            power: preferences.show_power && !alone,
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
    /// How many are in a first row of their own (`0`: there is none), and how much farther the
    /// others are from it.
    pub lead: usize,
    pub lead_gap: f32,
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
            lead: 0,
            lead_gap: 0.0,
        }
    }

    pub(super) fn cell(&self, at: usize) -> UiRect {
        let (at, down, more) = match at.checked_sub(self.lead) {
            Some(after) if self.lead > 0 => (after, 1, self.lead_gap),
            _ => (at, 0, 0.0),
        };
        let (col, row) = ((at % self.cols) as f32, (at / self.cols + down) as f32);
        UiRect::new(
            self.x + col * (self.cell_w + self.gap),
            self.y + row * (self.cell_h + self.gap) + more,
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
        let (rows, more) = match count.saturating_sub(self.lead) {
            after if self.lead > 0 && after > 0 => (after.div_ceil(self.cols) + 1, self.lead_gap),
            _ => (count.div_ceil(self.cols), 0.0),
        };
        (rows as f32 * (self.cell_h + self.gap) - self.gap).max(0.0) + more
    }

    /// The same with at most `rows` of them.
    fn with_rows(mut self, rows: usize) -> Self {
        self.rows = self.rows.min(rows);
        self
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Plan {
    pub style: LauncherStyle,
    pub w: f32,
    pub h: f32,
    /// The panel's own corner, that of the cards on it, and that of a page's chips.
    pub corner: f32,
    pub card_radius: f32,
    pub chip_radius: f32,
    /// The side column's cards that fit, from the top.
    pub cards: Vec<(LauncherCard, UiRect)>,
    pub page: UiRect,
    /// How tall a chip is, a page's row of them with the room under it, and a header with its own.
    pub chip_h: f32,
    pub chips_h: f32,
    pub header_h: f32,
    /// How much farther a page scrolls than its cells reach.
    pub beyond: f32,
    pub field: UiRect,
    /// The tabs' buttons, and the glass they lie on; none with a single tab.
    pub tabs: Vec<(LauncherTab, UiRect)>,
    pub tab_bar: Option<UiRect>,
    /// The sidebar's glass.
    pub side: Option<UiRect>,
    pub power: Option<UiRect>,
    /// Only the picture where there is no room for the name.
    pub account: Option<UiRect>,
    /// Where results go, one under the other.
    pub found: UiRect,
    /// How many of the apps used most stand before all the others.
    pub suggested: usize,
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

/// What a style puts around the page and the column, and what is left for these.
struct Frame {
    field: UiRect,
    tabs: Vec<(LauncherTab, UiRect)>,
    tab_bar: Option<UiRect>,
    side: Option<UiRect>,
    power: Option<UiRect>,
    account: Option<UiRect>,
    inside: UiRect,
}

impl Frame {
    /// The search on top, all else in a bar along the bottom.
    fn classic(w: f32, h: f32, choice: &Choice) -> Self {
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
            let reach = Drops::NAMED.reach(FOOT_H);
            let end = match power {
                Some(power) => account.x.min(power.right() - reach + APART * 0.25 - SPLIT_GAP),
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
        let inside = UiRect::new(INSET, top, w - 2.0 * INSET, bar_y - BAR_GAP - top);
        Self { field, tabs, tab_bar, side: None, power, account: Some(account), inside }
    }

    /// All of it in one row along the top, as in a window's toolbar. `column`: what is under its left
    /// end is a card, as near to the edge as it is.
    fn bar(w: f32, h: f32, choice: &Choice, column: bool) -> Self {
        let y = CALM_INSET;
        let round = |right: f32| UiRect::new(right - ROW_H, y, ROW_H, ROW_H);
        let mut right = w - CALM_INSET;
        let power = choice.power.then(|| round(right));
        if power.is_some() {
            right -= ROW_H + ROW_GAP;
        }
        let account = round(right);
        // The field never has to give way to the drops.
        let reach = Drops::IN_BAR.reach(ROW_H);
        let end = power.map_or(account.x, |power| account.x.min(power.right() - reach)) - ROW_GAP;
        let (mut tabs, mut tab_bar, mut start) = (Vec::new(), None, CALM_INSET);
        if choice.tabs.len() > 1 {
            let count = choice.tabs.len() as f32;
            let spare = end - ROW_FIELD_LEAST - ROW_GAP - start - 2.0 * ROW_TABS_PAD;
            let tab_w = (spare / count).clamp(ROW_TAB_LEAST, ROW_TAB_W);
            let bar = UiRect::new(start, y, count * tab_w + 2.0 * ROW_TABS_PAD, ROW_H);
            let place = |i: usize| bar.x + ROW_TABS_PAD + i as f32 * tab_w;
            let places = choice.tabs.iter().enumerate();
            tabs = places.map(|(i, &tab)| (tab, UiRect::new(place(i), y, tab_w, ROW_H))).collect();
            tab_bar = Some(bar);
            start = bar.right() + ROW_GAP;
        }
        // In the panel's middle, as far as what is beside it leaves that free.
        let wide = ROW_FIELD_W.min(end - start);
        let x = (w * 0.5 - wide * 0.5).min(end - wide).max(start);
        let field = UiRect::new(x, y, wide, ROW_H);
        let left = if column { CALM_INSET } else { PAGE_END };
        let inside = under_row(left, w, h);
        Self { field, tabs, tab_bar, side: None, power, account: Some(account), inside }
    }

    /// The tabs, the account and the power button in a sidebar, the search on top of the rest.
    fn sidebar(w: f32, h: f32, choice: &Choice) -> Self {
        let side = UiRect::new(SIDE_INSET, SIDE_INSET, SIDE_W, h - 2.0 * SIDE_INSET);
        let (x, wide) = (side.x + SIDE_PAD, side.w - 2.0 * SIDE_PAD);
        let foot = side.bottom() - SIDE_PAD - SIDE_FOOT_H;
        let row = |i: usize| {
            let y = side.y + SIDE_PAD + i as f32 * (SIDE_ROW_H + SIDE_ROW_GAP);
            UiRect::new(x, y, wide, SIDE_ROW_H)
        };
        let tabs = choice.tabs.iter().enumerate().map(|(i, &tab)| (tab, row(i))).collect();
        let power = choice
            .power
            .then(|| UiRect::new(x + wide - SIDE_FOOT_H, foot, SIDE_FOOT_H, SIDE_FOOT_H));
        let account_w = if power.is_some() { wide - SIDE_FOOT_H - 6.0 } else { wide };
        let left = side.right() + UNDER_ROW;
        Self {
            field: UiRect::new(left, CALM_INSET, w - CALM_INSET - left, ROW_H),
            tabs,
            tab_bar: None,
            side: Some(side),
            power,
            account: Some(UiRect::new(x, foot, account_w, SIDE_FOOT_H)),
            inside: under_row(left, w, h),
        }
    }

    /// The bar as wide as it gets, with the tabs at its end, and what it opens under it.
    fn alone(w: f32, h: f32, choice: &Choice) -> Self {
        let count = choice.tabs.len();
        let y = (ALONE_BAR_H - ALONE_TAB) * 0.5;
        let tabs = choice.tabs.iter().enumerate().map(|(i, &tab)| {
            let from_end = (count - i) as f32 * (ALONE_TAB + ALONE_TAB_GAP) - ALONE_TAB_GAP;
            (tab, UiRect::new(w - ALONE_TABS_END - from_end, y, ALONE_TAB, ALONE_TAB))
        });
        Self {
            field: UiRect::new(0.0, 0.0, w, ALONE_BAR_H),
            tabs: tabs.collect(),
            tab_bar: None,
            side: None,
            power: None,
            account: None,
            inside: UiRect::new(
                ALONE_INSET,
                ALONE_CHIPS_Y,
                w - 2.0 * ALONE_INSET,
                h - ALONE_CHIPS_Y,
            ),
        }
    }
}

/// What is under a row of controls, from `left` on.
fn under_row(left: f32, w: f32, h: f32) -> UiRect {
    let top = CALM_INSET + ROW_H + UNDER_ROW;
    UiRect::new(left, top, w - PAGE_END - left, h - CALM_INSET - top)
}

impl Plan {
    /// The launcher as chosen, as far as `room_w` by `room_h` DIPs allow.
    pub(super) fn within(room_w: f32, room_h: f32, choice: &Choice) -> Self {
        let style = choice.style;
        if style.floats() {
            return Self::alone(room_w, room_h, choice);
        }
        let (want_w, want_h, column_w, app_icon) = match choice.size {
            LauncherSize::Compact => (900.0, 568.0, 250.0, 54.0),
            LauncherSize::Standard => (1100.0, 640.0, 286.0, 62.0),
            LauncherSize::Large => (1280.0, 716.0, 304.0, 66.0),
        };
        let (more_w, less_h) = match style {
            LauncherStyle::Sidebar => (SIDE_ROOM, NO_FOOT),
            LauncherStyle::Bar => (0.0, NO_FOOT),
            _ => (0.0, 0.0),
        };
        let (want_w, want_h) = (want_w + more_w, want_h - less_h);
        let column = !choice.cards.is_empty() && room_w.min(want_w) >= COLUMN_FROM + more_w;
        let beside = if column { column_w + COLUMN_GAP } else { 0.0 };
        let w = if column {
            want_w
        } else {
            want_w - column_w - COLUMN_GAP
        };
        let (w, h) = (w.min(room_w).floor(), f32::min(want_h, room_h).floor());
        let frame = match style {
            LauncherStyle::Bar => Frame::bar(w, h, choice, column),
            LauncherStyle::Sidebar => Frame::sidebar(w, h, choice),
            _ => Frame::classic(w, h, choice),
        };
        let inside = frame.inside;
        let cards = if column {
            stack(UiRect::new(inside.x, inside.y, column_w, inside.h), &choice.cards)
        } else {
            Vec::new()
        };
        let page = UiRect::new(inside.x + beside, inside.y, inside.w - beside, inside.h);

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
        let (corner, inset) = match style {
            LauncherStyle::Classic => (CORNER, INSET),
            _ => (CALM_CORNER, CALM_INSET),
        };
        Self {
            style,
            w,
            h,
            corner,
            card_radius: corner - inset,
            chip_radius: CHIP_H * 0.5,
            cards,
            page,
            chip_h: CHIP_H,
            chips_h: CHIPS_H,
            header_h: HEADER_H,
            beyond: 0.0,
            field: frame.field,
            tabs: frame.tabs,
            tab_bar: frame.tab_bar,
            side: frame.side,
            power: frame.power,
            account: frame.account,
            found: page,
            suggested: 0,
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

    /// The launcher by itself, as large as it grows.
    fn alone(room_w: f32, room_h: f32, choice: &Choice) -> Self {
        let (w, h) = (ALONE_WIDE.min(room_w).floor(), ALONE_TALL.min(room_h).floor());
        let frame = Frame::alone(w, h, choice);
        let page = frame.inside;
        let cols = ((w / ALONE_APP_W).floor() as usize).max(3);
        let apps = {
            let end = (ALONE_WIDE - 7.0 * ALONE_APP_W) * 0.5;
            let area = UiRect::new(end * 0.66, ALONE_APPS_Y, w - 2.0 * end, h - ALONE_APPS_Y);
            Grid { lead_gap: ALONE_LEAD_GAP, ..Grid::across(area, cols, ALONE_APP_H, 0.0) }
        };
        // The others keep clear of the line above them, and of the panel's end.
        let clear = 11.0;
        let top = ALONE_CHIPS_Y + ALONE_CHIPS_H + clear;
        let area = UiRect::new(page.x, top, page.w, h - top - ALONE_INSET);
        let files = {
            let rows = ((area.h + 10.0) / 166.0).floor().max(1.0);
            let tall = ((area.h - (rows - 1.0) * 10.0) / rows).min(190.0);
            Grid::across(area, ((page.w / 178.0).round() as usize).clamp(2, 6), tall, 10.0)
        };
        let clips = {
            let rows = ((area.h + 12.0) / 124.0).floor().max(1.0);
            let tall = (area.h - (rows - 1.0) * 12.0) / rows;
            Grid::across(area, if page.w >= 480.0 { 2 } else { 1 }, tall.min(136.0), 12.0)
        };
        // Results are as wide as the bar; opened on the apps, as wide as those.
        let wide = if choice.style == LauncherStyle::Tahoe { w } else { ALONE_W.min(w) };
        let found = UiRect::new(
            (w - wide) * 0.5 + ALONE_FOUND_INSET,
            ALONE_BAR_H + ALONE_FOUND_INSET,
            wide - 2.0 * ALONE_FOUND_INSET,
            h - ALONE_BAR_H - 2.0 * ALONE_FOUND_INSET,
        );
        Self {
            style: choice.style,
            w,
            h,
            corner: ALONE_BAR_H * 0.5,
            card_radius: 16.0,
            chip_radius: 8.0,
            cards: Vec::new(),
            page,
            chip_h: ALONE_CHIP_H,
            chips_h: ALONE_CHIPS_H,
            header_h: ALONE_CHIPS_H,
            beyond: clear + ALONE_INSET,
            field: frame.field,
            tabs: frame.tabs,
            tab_bar: None,
            side: None,
            power: None,
            account: None,
            found,
            suggested: cols,
            app_icon: ALONE_APP_ICON,
            used: None,
            recents_y: page.y,
            recents: None,
            apps,
            files,
            actions: Board::within(area),
            clips,
        }
    }

    /// How large the glass is as a bar and nothing else.
    pub(super) fn as_bar(&self) -> [f32; 2] {
        [self.found.w + 2.0 * ALONE_FOUND_INSET, ALONE_BAR_H]
    }

    /// How large the glass is with `results` under the bar.
    pub(super) fn with_results(&self, results: usize) -> [f32; 2] {
        // With none there is a line that says so.
        let rows = (results as f32 * super::RESULT_H).max(2.0 * super::RESULT_H);
        let [w, bar] = self.as_bar();
        [w, (bar + rows + 2.0 * ALONE_FOUND_INSET).min(self.h)]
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
    if choice.style.floats() {
        // In the display's middle, and clear of the Dock and the top bar where that is too low.
        let middle = |from: f32, to: f32, size: f32, least: f32, most: f32| {
            ((from + to - size) * 0.5).min(most - size).max(least).round() as i32
        };
        let (left, right, foot) = match dock.side {
            DockSide::Bottom => (mx + side, mr - side, dy - gap),
            DockSide::Left => (dx + dw + gap, mr - side, mb - side),
            DockSide::Right => (mx + side, dx - gap, mb - side),
        };
        let (x, y) = (middle(mx, mr, w, left, right), middle(my, mb, h, top, foot));
        return (ScreenRect::new(x, y, w as i32, h as i32), plan);
    }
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
