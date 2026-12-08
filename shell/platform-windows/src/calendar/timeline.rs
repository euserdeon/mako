//! Geometry of a day or a week by the hour: the days' headers, the strip of whole-day events
//! and, under it, the hours, which scroll.

use shell_core::calendar::{Date, DateTime, ItemId, MINUTES_PER_DAY, TimeGrid, TimedBlock};
use shell_ui::RectF;

use super::layout::{ChipRect, Hit};

// Everything below is in DIPs.
/// How tall an hour is.
pub(super) const HOUR_H: f32 = 48.0;
/// The column of hour labels, left of the days.
const GUTTER_W: f32 = 56.0;
const HEADER_H: f32 = 46.0;
const STRIP_LANE_H: f32 = 19.0;
const STRIP_LANE_GAP: f32 = 2.0;
const STRIP_PAD: f32 = 4.0;
/// Room above midnight and under the last hour, so their labels are whole.
const HOURS_PAD: f32 = 10.0;
/// The part of an event's lower edge that drags its end.
const GRIP_H: f32 = 6.0;

/// How many whole-day events a day shows before "+N more".
pub(super) const STRIP_LANES: usize = 3;
/// What an event snaps to while it is dragged, in minutes.
pub(super) const SNAP_MINUTES: i64 = 15;
/// The empty slot a double click makes an event in, in minutes.
pub(super) const SLOT_MINUTES: i64 = 30;

/// A timed event's piece, placed among the hours.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct BlockRect {
    pub block: TimedBlock,
    /// Where it is with the hours scrolled; the view clips it.
    pub rect: RectF,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Timeline {
    pub first: Date,
    /// Headers, strip and hours together.
    pub area: RectF,
    /// Each day's name and number, over its column.
    pub headers: Vec<(Date, RectF)>,
    /// The whole-day events, across every day.
    pub strip: RectF,
    /// The strip's caption, in the hours' gutter.
    pub strip_label: RectF,
    pub strip_cells: Vec<(Date, RectF)>,
    pub bars: Vec<ChipRect>,
    /// "+N more", per day whose strip leaves events out.
    pub more: Vec<(Date, u16, RectF)>,
    /// The hours on show: everything that scrolls is clipped to it.
    pub view: RectF,
    /// Each day's column of the hours, as tall as the view.
    pub columns: Vec<(Date, RectF)>,
    /// How far the hours are scrolled, in pixels.
    pub scroll: f32,
    /// How far they can scroll, in DIPs.
    pub max_scroll: f32,
    pub blocks: Vec<BlockRect>,
    pub scale: f32,
}

impl Timeline {
    /// Lays `grid` out in `area` (DIPs), its hours scrolled by `scroll` DIPs.
    pub fn new(area: RectF, grid: &TimeGrid, scroll: f32, scale: f32) -> Self {
        let s = scale;
        let px = |v: f32| (v * s).round();
        let days = grid.days.max(1);
        let days_x = area.x + GUTTER_W;
        let day_w = ((area.right() - days_x) / days as f32).max(1.0);
        // Column edges are rounded once, so neighbours share them.
        let xs: Vec<f32> = (0..=days)
            .map(|col| px(days_x + col as f32 * day_w))
            .collect();
        let (left, right) = (px(area.x), px(area.right()));
        let top = px(area.y);
        let header_bottom = px(area.y + HEADER_H);
        let lanes = grid.strip_lanes(STRIP_LANES).max(1) as f32;
        let strip_h = STRIP_PAD * 2.0 + lanes * (STRIP_LANE_H + STRIP_LANE_GAP) - STRIP_LANE_GAP;
        let strip_bottom = px(area.y + HEADER_H + strip_h);
        let bottom = px(area.bottom()).max(strip_bottom + 1.0);
        let view = RectF::new(left, strip_bottom, right - left, bottom - strip_bottom);

        let dates: Vec<Date> = (0..days).map(|day| grid.date(day as u8)).collect();
        let column = |col: usize, y: f32, h: f32| RectF::new(xs[col], y, xs[col + 1] - xs[col], h);
        let headers = dates
            .iter()
            .enumerate()
            .map(|(col, &date)| (date, column(col, top, header_bottom - top)))
            .collect();
        let strip_cells = dates
            .iter()
            .enumerate()
            .map(|(col, &date)| {
                (
                    date,
                    column(col, header_bottom, strip_bottom - header_bottom),
                )
            })
            .collect();
        let columns = dates
            .iter()
            .enumerate()
            .map(|(col, &date)| (date, column(col, view.y, view.height)))
            .collect();

        let lane_rect = |first: usize, last: usize, lane: usize| {
            let y = header_bottom + px(STRIP_PAD + lane as f32 * (STRIP_LANE_H + STRIP_LANE_GAP));
            RectF::new(xs[first], y, xs[last + 1] - xs[first], px(STRIP_LANE_H))
        };
        let pad = px(3.0);
        let bars = grid
            .strip
            .chips
            .iter()
            .map(|chip| {
                let (first, last) = (
                    usize::from(chip.first_col).min(days - 1),
                    usize::from(chip.last_col).min(days - 1),
                );
                let mut rect = lane_rect(first, last, usize::from(chip.lane));
                // A bar that goes on past these days runs to the edge.
                let (before, after) = (
                    if chip.opens { pad } else { 0.0 },
                    if chip.closes { pad } else { 0.0 },
                );
                rect.x += before;
                rect.width = (rect.width - before - after).max(1.0);
                ChipRect {
                    chip: *chip,
                    first_day: dates[first],
                    rect,
                }
            })
            .collect();
        let more = grid
            .strip
            .hidden
            .iter()
            .take(days)
            .enumerate()
            .filter(|&(_, &hidden)| hidden > 0)
            .map(|(col, &hidden)| {
                let mut rect = lane_rect(col, col, STRIP_LANES - 1);
                rect.x += pad;
                rect.width = (rect.width - pad * 2.0).max(1.0);
                (dates[col], hidden, rect)
            })
            .collect();

        let max_scroll = (24.0 * HOUR_H + HOURS_PAD * 2.0 - view.height / s).max(0.0);
        let mut timeline = Self {
            first: grid.first,
            area: RectF::new(left, top, right - left, bottom - top),
            headers,
            strip: RectF::new(
                xs[0],
                header_bottom,
                right - xs[0],
                strip_bottom - header_bottom,
            ),
            strip_label: RectF::new(
                left,
                header_bottom,
                xs[0] - left,
                strip_bottom - header_bottom,
            ),
            strip_cells,
            bars,
            more,
            view,
            columns,
            scroll: px(scroll.clamp(0.0, max_scroll)),
            max_scroll,
            blocks: Vec::new(),
            scale,
        };
        timeline.blocks = grid
            .blocks
            .iter()
            .map(|block| BlockRect {
                block: *block,
                rect: timeline.block_rect(block),
            })
            .collect();
        timeline
    }

    /// Where a minute of the day is on screen, with the hours scrolled.
    pub fn y_of(&self, minutes: f32) -> f32 {
        self.view.y + ((HOURS_PAD + minutes / 60.0 * HOUR_H) * self.scale).round() - self.scroll
    }

    /// The minute of the day at a height of the screen (before midnight or past the next
    /// one when the point is off the hours).
    fn minute_at(&self, y: f32) -> f32 {
        ((y - self.view.y + self.scroll) / self.scale - HOURS_PAD) / HOUR_H * 60.0
    }

    /// Where the events of a day's column go: clear of its edges, and of a margin on the
    /// right that stays empty to click on.
    fn lane(&self, col: usize) -> (f32, f32) {
        let column = self.columns[col].1;
        let x = column.x + (2.0 * self.scale).round();
        let right = column.right() - (9.0 * self.scale).round();
        (x, (right - x).max(4.0))
    }

    fn block_rect(&self, block: &TimedBlock) -> RectF {
        let col = usize::from(block.day).min(self.columns.len() - 1);
        let (x, width) = self.lane(col);
        let share = width / f32::from(block.columns.max(1));
        let gap = (2.0 * self.scale).round();
        let y = self.y_of(f32::from(block.from));
        let bottom = self.y_of(f32::from(block.drawn_to())) - self.scale.round().max(1.0);
        RectF::new(
            (x + f32::from(block.column) * share).round(),
            y,
            (share - gap).max(4.0).round(),
            (bottom - y).max(4.0),
        )
    }

    /// The day column at `x`, the nearest one when `x` is off the days.
    fn nearest_column(&self, x: f32) -> usize {
        self.columns
            .iter()
            .position(|(_, column)| x < column.right())
            .unwrap_or(self.columns.len() - 1)
    }

    /// The day whose column `x` is over.
    pub fn day_at(&self, x: f32, y: f32) -> Option<Date> {
        (y >= self.area.y && y < self.area.bottom())
            .then(|| {
                self.columns
                    .iter()
                    .find(|(_, column)| x >= column.x && x < column.right())
                    .map(|&(date, _)| date)
            })
            .flatten()
    }

    /// The moment under a point, to the minute: the nearest day when it is off the days, and
    /// within that day when it is off the hours.
    pub fn time_at(&self, x: f32, y: f32) -> DateTime {
        let date = self.columns[self.nearest_column(x)].0;
        let minutes = self.minute_at(y).round().clamp(0.0, MINUTES_PER_DAY as f32) as i64;
        date.midnight().add_minutes(minutes)
    }

    /// The empty slot at a point of the hours, snapped back to `step` minutes.
    fn slot_at(&self, x: f32, y: f32, step: i64) -> Option<DateTime> {
        let date = self.day_at(x, y)?;
        let minutes = self.minute_at(y).floor() as i64;
        (0..MINUTES_PER_DAY).contains(&minutes).then(|| {
            date.midnight()
                .add_minutes(minutes - minutes.rem_euclid(step))
        })
    }

    /// What is at a point of the view, topmost first.
    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        if !self.area.contains(x, y) {
            return None;
        }
        if let Some(&(date, _)) = self.headers.iter().find(|(_, rect)| rect.contains(x, y)) {
            // A day's header leads to that day; the day view is already there.
            return (self.columns.len() > 1).then_some(Hit::DayHeader(date));
        }
        if let Some(&(day, _)) = self
            .strip_cells
            .iter()
            .find(|(_, rect)| rect.contains(x, y))
        {
            if let Some(bar) = self.bars.iter().find(|bar| bar.rect.contains(x, y)) {
                return Some(Hit::Chip {
                    event: bar.chip.event,
                    start: bar.chip.start,
                    day,
                });
            }
            if self.more.iter().any(|(_, _, rect)| rect.contains(x, y)) {
                return Some(Hit::More(day));
            }
            return Some(Hit::Day(day));
        }
        if !self.view.contains(x, y) {
            return None;
        }
        if let Some(placed) = self.blocks.iter().find(|placed| placed.rect.contains(x, y)) {
            let block = placed.block;
            let day = self.columns[usize::from(block.day).min(self.columns.len() - 1)].0;
            let grip = (GRIP_H * self.scale).min(placed.rect.height / 3.0);
            // Only the piece the event ends in has an end to drag.
            return Some(if block.closes && y >= placed.rect.bottom() - grip {
                Hit::BlockEnd {
                    event: block.event,
                    start: block.start,
                    day,
                }
            } else {
                Hit::Block {
                    event: block.event,
                    start: block.start,
                    day,
                }
            });
        }
        self.slot_at(x, y, SLOT_MINUTES).map(Hit::Slot)
    }

    /// The part on show of an occurrence's first piece among the hours.
    pub fn block_on_show(&self, event: ItemId, start: DateTime) -> Option<RectF> {
        self.blocks
            .iter()
            .filter(|placed| placed.block.event == event && placed.block.start == start)
            .find_map(|placed| intersection(placed.rect, self.view))
    }

    /// Where a span of time is among the hours, a piece per day, as wide as its day. For the
    /// outline of an event being dragged, and for a new event's place.
    pub fn span_rects(&self, start: DateTime, end: DateTime) -> Vec<RectF> {
        let mut rects = Vec::new();
        for (col, &(date, _)) in self.columns.iter().enumerate() {
            let (open, close) = (date.midnight(), date.add_days(1).midnight());
            let (from, to) = (start.max(open), end.min(close));
            if from >= close || to <= from {
                continue;
            }
            let (x, width) = self.lane(col);
            let y = self.y_of(open.minutes_until(from) as f32);
            let bottom = self.y_of(open.minutes_until(to) as f32) - self.scale.round().max(1.0);
            rects.push(RectF::new(x, y, width, (bottom - y).max(4.0)));
        }
        rects
    }

    /// The date of a day of the grid, counted from its first.
    pub fn date_of(&self, day: u8) -> Date {
        self.first.add_days(i64::from(day))
    }

    /// A day's whole column: its header, its strip and its hours.
    pub fn column(&self, day: Date) -> Option<RectF> {
        self.columns
            .iter()
            .find(|(date, _)| *date == day)
            .map(|&(_, column)| {
                RectF::new(
                    column.x,
                    self.area.y,
                    column.width,
                    self.area.bottom() - self.area.y,
                )
            })
    }

    /// Where an occurrence's first piece among the hours is, on show or scrolled away.
    pub fn block(&self, event: ItemId, start: DateTime) -> Option<RectF> {
        self.blocks
            .iter()
            .find(|placed| placed.block.event == event && placed.block.start == start)
            .map(|placed| placed.rect)
    }

    /// What the event editor's card points at: the event's bar or its piece among the hours;
    /// for a new event, the strip's cell of its day or its place among the hours.
    pub fn anchor(
        &self,
        event: Option<ItemId>,
        opened: DateTime,
        all_day: bool,
        day: Date,
    ) -> Option<RectF> {
        let placed = event.and_then(|event| {
            self.bars
                .iter()
                .find(|bar| bar.chip.event == event && bar.chip.start == opened)
                .map(|bar| bar.rect)
                .or_else(|| self.block_on_show(event, opened))
        });
        placed
            .or_else(|| match (event, all_day) {
                (None, true) => self.strip_cell(day),
                (None, false) => self
                    .span_rects(opened, opened.add_minutes(60))
                    .first()
                    .and_then(|&rect| intersection(rect, self.view)),
                _ => None,
            })
            .or_else(|| self.header(day))
    }

    /// A whole-day event's cell of the strip, or a day's.
    pub fn strip_cell(&self, day: Date) -> Option<RectF> {
        self.strip_cells
            .iter()
            .find(|(date, _)| *date == day)
            .map(|&(_, rect)| rect)
    }

    pub fn header(&self, day: Date) -> Option<RectF> {
        self.headers
            .iter()
            .find(|(date, _)| *date == day)
            .map(|&(_, rect)| rect)
    }

    /// The scroll, in DIPs, that shows `rect` whole (or its top, when it is taller than the
    /// view), starting from where the hours are now.
    pub fn scroll_showing(&self, rect: RectF) -> f32 {
        let margin = (6.0 * self.scale).round();
        let shift = if rect.y < self.view.y + margin {
            rect.y - self.view.y - margin
        } else if rect.bottom() > self.view.bottom() - margin {
            (rect.bottom() - self.view.bottom() + margin).min(rect.y - self.view.y - margin)
        } else {
            0.0
        };
        ((self.scroll + shift) / self.scale).clamp(0.0, self.max_scroll)
    }
}

/// The scroll, in DIPs, that puts a minute of the day at the top of the hours.
pub(super) fn scroll_to_minute(minutes: i64) -> f32 {
    minutes as f32 / 60.0 * HOUR_H
}

fn intersection(a: RectF, b: RectF) -> Option<RectF> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let (right, bottom) = (a.right().min(b.right()), a.bottom().min(b.bottom()));
    (right > x && bottom > y).then(|| RectF::new(x, y, right - x, bottom - y))
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::calendar::{CalendarData, Event};

    /// Monday.
    const MON: Date = Date::new(2026, 12, 7);

    fn data() -> CalendarData {
        let mut data = CalendarData::default();
        data.ensure_calendars(&[("Pessoal", 0xFF_0A84FF)]);
        let calendar = data.calendars[0].id;
        let mut add = |title: &str, start: DateTime, end: DateTime, all_day: bool| {
            let id = data.new_id();
            data.events.push(Event {
                id,
                calendar,
                title: title.into(),
                start,
                end,
                all_day,
                ..Event::default()
            });
        };
        add("gym", MON.at(7, 0), MON.at(8, 0), false);
        add("review", MON.at(10, 0), MON.at(11, 30), false);
        add("call", MON.at(10, 30), MON.at(11, 0), false);
        add(
            "party",
            MON.add_days(2).at(22, 0),
            MON.add_days(3).at(1, 0),
            false,
        );
        add(
            "fair",
            MON.add_days(1).midnight(),
            MON.add_days(3).midnight(),
            true,
        );
        data
    }

    fn week(scroll: f32, scale: f32) -> Timeline {
        let grid = TimeGrid::new(&data(), MON.add_days(-1), 7, STRIP_LANES);
        Timeline::new(RectF::new(254.0, 100.0, 772.0, 586.0), &grid, scroll, scale)
    }

    fn block(timeline: &Timeline, from: u16, day: u8) -> &BlockRect {
        timeline
            .blocks
            .iter()
            .find(|placed| placed.block.from == from && placed.block.day == day)
            .expect("the block")
    }

    #[test]
    fn days_share_the_width_and_the_hours_keep_their_height() {
        for scale in [1.0, 1.5, 2.0] {
            let timeline = week(0.0, scale);
            assert_eq!(timeline.columns.len(), 7);
            assert_eq!(timeline.headers.len(), 7);
            for pair in timeline.columns.windows(2) {
                assert_eq!(pair[0].1.right(), pair[1].1.x, "columns share their edges");
            }
            assert_eq!(timeline.columns[6].1.right(), timeline.area.right());
            assert_eq!(timeline.view.bottom(), timeline.area.bottom());
            assert!(timeline.strip.bottom() <= timeline.view.y);
            // An hour is as tall at every scale, and midnight starts a little into the view.
            let hour = timeline.y_of(60.0) - timeline.y_of(0.0);
            assert!((hour - HOUR_H * scale).abs() <= 1.0, "{hour} at {scale}");
            assert!(timeline.y_of(0.0) > timeline.view.y);
            // The whole day does not fit, so the hours scroll.
            assert!(timeline.max_scroll > 0.0);
        }
    }

    #[test]
    fn events_sit_at_their_hours_and_side_by_side() {
        let timeline = week(0.0, 1.0);
        let gym = block(&timeline, 7 * 60, 1);
        assert_eq!(gym.rect.y, timeline.y_of(7.0 * 60.0));
        assert!((gym.rect.bottom() - timeline.y_of(8.0 * 60.0)).abs() <= 1.0);
        let monday = timeline.columns[1].1;
        assert!(gym.rect.x >= monday.x && gym.rect.right() < monday.right());

        let (review, call) = (block(&timeline, 600, 1), block(&timeline, 630, 1));
        assert!(
            review.rect.right() <= call.rect.x,
            "they do not cover each other"
        );
        assert!(call.rect.right() < monday.right());
        assert!(review.rect.width < gym.rect.width * 0.6);

        // The event past midnight is a piece on Wednesday and one on Thursday.
        let (late, early) = (block(&timeline, 22 * 60, 3), block(&timeline, 0, 4));
        assert!(late.block.opens && !late.block.closes);
        assert!(early.block.closes && !early.block.opens);
        assert_eq!(early.rect.y, timeline.y_of(0.0));

        // The whole-day event is a bar over Tuesday and Wednesday.
        assert_eq!(timeline.bars.len(), 1);
        let bar = timeline.bars[0].rect;
        assert!(bar.x >= timeline.columns[2].1.x && bar.right() <= timeline.columns[3].1.right());
        assert!(bar.y >= timeline.strip.y && bar.bottom() <= timeline.strip.bottom());
    }

    #[test]
    fn scrolling_moves_the_hours_and_stops_at_their_ends() {
        let (top, down) = (week(0.0, 1.0), week(96.0, 1.0));
        assert_eq!(top.y_of(600.0) - down.y_of(600.0), 96.0);
        assert_eq!(top.view, down.view, "only the hours move");
        assert_eq!(top.bars, down.bars);

        let end = week(99_999.0, 1.0);
        assert_eq!(end.scroll, end.max_scroll);
        // The last hour's line is on show, with its label's room under it.
        let last = end.y_of(24.0 * 60.0);
        assert!(last < end.view.bottom() && last > end.view.bottom() - 16.0);
        assert_eq!(scroll_to_minute(7 * 60), 7.0 * HOUR_H);
    }

    #[test]
    fn a_point_is_an_event_its_lower_edge_or_an_empty_half_hour() {
        let timeline = week(240.0, 1.0);
        let gym = block(&timeline, 7 * 60, 1);
        let (x, y) = (gym.rect.center_x(), gym.rect.center_y());
        let event = gym.block.event;
        let start = MON.at(7, 0);
        assert_eq!(
            timeline.hit(x, y),
            Some(Hit::Block {
                event,
                start,
                day: MON
            })
        );
        assert_eq!(
            timeline.hit(x, gym.rect.bottom() - 2.0),
            Some(Hit::BlockEnd {
                event,
                start,
                day: MON
            })
        );
        // The margin on the right of the day is empty: a slot, snapped to the half hour.
        let monday = timeline.columns[1].1;
        assert_eq!(
            timeline.hit(monday.right() - 3.0, timeline.y_of(7.0 * 60.0 + 40.0)),
            Some(Hit::Slot(MON.at(7, 30)))
        );
        assert_eq!(
            timeline.hit(monday.center_x(), timeline.y_of(13.0 * 60.0 + 5.0)),
            Some(Hit::Slot(MON.at(13, 0)))
        );
        // The piece an event does not end in has no end to drag.
        let late = block(&timeline, 22 * 60, 3);
        let scrolled = week(timeline.max_scroll, 1.0);
        let late_rect = scrolled
            .blocks
            .iter()
            .find(|b| b.block == late.block)
            .unwrap()
            .rect;
        assert!(matches!(
            scrolled.hit(late_rect.center_x(), late_rect.bottom() - 2.0),
            Some(Hit::Block { .. })
        ));

        let header = timeline.headers[2].1;
        assert_eq!(
            timeline.hit(header.center_x(), header.center_y()),
            Some(Hit::DayHeader(MON.add_days(1)))
        );
        let bar = timeline.bars[0];
        assert_eq!(
            timeline.hit(bar.rect.right() - 4.0, bar.rect.center_y()),
            Some(Hit::Chip {
                event: bar.chip.event,
                start: bar.chip.start,
                day: MON.add_days(2)
            })
        );
        let cell = timeline.strip_cells[5].1;
        assert_eq!(
            timeline.hit(cell.center_x(), cell.center_y()),
            Some(Hit::Day(MON.add_days(4)))
        );
        // The gutter of hour labels is nothing.
        assert_eq!(
            timeline.hit(timeline.area.x + 10.0, timeline.view.center_y()),
            None
        );
        // What is scrolled out of the view is not there to click.
        assert_eq!(
            timeline.hit(x, timeline.view.y - 4.0),
            Some(Hit::Day(MON)),
            "the strip covers the hours scrolled under it"
        );
    }

    #[test]
    fn a_point_tells_the_time_for_a_drag() {
        let timeline = week(240.0, 1.0);
        let monday = timeline.columns[1].1;
        let at = timeline.time_at(monday.center_x(), timeline.y_of(9.0 * 60.0 + 20.0));
        assert_eq!(at, MON.at(9, 20));
        // Off the days, the nearest day; off the hours, the day's own ends.
        assert_eq!(
            timeline.time_at(0.0, timeline.y_of(600.0)).date,
            MON.add_days(-1)
        );
        assert_eq!(
            timeline.time_at(9_999.0, timeline.y_of(600.0)).date,
            MON.add_days(5)
        );
        assert_eq!(
            timeline.time_at(monday.center_x(), -9_999.0),
            MON.midnight()
        );
        assert_eq!(
            timeline.time_at(monday.center_x(), 9_999.0),
            MON.add_days(1).midnight()
        );
        assert_eq!(
            timeline.day_at(monday.center_x(), monday.center_y()),
            Some(MON)
        );
        assert_eq!(
            timeline.day_at(timeline.area.x + 5.0, monday.center_y()),
            None
        );
    }

    #[test]
    fn a_span_is_outlined_on_each_day_it_touches() {
        let timeline = week(0.0, 1.0);
        let one = timeline.span_rects(MON.at(3, 0), MON.at(4, 0));
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].y, timeline.y_of(180.0));
        assert!(
            one[0].x > timeline.columns[1].1.x && one[0].right() < timeline.columns[1].1.right()
        );

        let two = timeline.span_rects(MON.at(23, 0), MON.add_days(1).at(1, 0));
        assert_eq!(two.len(), 2);
        assert!(two[1].x > two[0].right());
        assert_eq!(two[1].y, timeline.y_of(0.0));
        // Out of these days: nothing to outline.
        assert!(
            timeline
                .span_rects(MON.add_days(9).at(1, 0), MON.add_days(9).at(2, 0))
                .is_empty()
        );
    }

    #[test]
    fn an_event_out_of_sight_is_scrolled_to() {
        let timeline = week(0.0, 1.0);
        let late = block(&timeline, 22 * 60, 3);
        assert!(
            late.rect.y > timeline.view.bottom(),
            "it starts out below the view"
        );
        // Only its piece after midnight, the next day, is in sight.
        let next_day = timeline
            .block_on_show(late.block.event, late.block.start)
            .expect("the piece after midnight");
        assert!(next_day.x > late.rect.right());

        let scroll = timeline.scroll_showing(late.rect);
        let shown = week(scroll, 1.0);
        let rect = shown
            .block_on_show(late.block.event, late.block.start)
            .expect("on show now");
        assert_eq!(
            rect.height,
            block(&shown, 22 * 60, 3).rect.height,
            "all of it"
        );
        // One already in sight leaves the hours where they are.
        let gym = block(&shown, 7 * 60, 1);
        let back = shown.scroll_showing(gym.rect);
        assert!(back < scroll, "scrolls back up for it");
        let there = week(back, 1.0);
        assert_eq!(there.scroll_showing(block(&there, 7 * 60, 1).rect), back);
    }

    #[test]
    fn a_day_has_one_column_and_keeps_only_its_pieces() {
        let grid = TimeGrid::new(&data(), MON.add_days(3), 1, STRIP_LANES);
        let day = Timeline::new(RectF::new(254.0, 100.0, 500.0, 586.0), &grid, 0.0, 1.0);
        assert_eq!(day.columns.len(), 1);
        assert_eq!(day.blocks.len(), 1);
        assert_eq!(day.blocks[0].block.to, 60);
        assert_eq!(day.columns[0].1.right(), day.area.right());
        assert!(day.bars.is_empty());
        assert_eq!(day.strip_cell(MON.add_days(3)), Some(day.strip_cells[0].1));
        assert_eq!(day.header(MON), None);
        let header = day.headers[0].1;
        assert_eq!(day.hit(header.center_x(), header.center_y()), None);
    }

    #[test]
    fn the_editor_points_at_the_event_or_where_a_new_one_goes() {
        let timeline = week(0.0, 1.0);
        let gym = block(&timeline, 7 * 60, 1);
        assert_eq!(
            timeline.anchor(Some(gym.block.event), MON.at(7, 0), false, MON),
            Some(gym.rect)
        );
        let bar = timeline.bars[0];
        assert_eq!(
            timeline.anchor(Some(bar.chip.event), bar.chip.start, true, MON.add_days(1)),
            Some(bar.rect)
        );
        // A new event: its strip cell when all day, its hour otherwise.
        assert_eq!(
            timeline.anchor(None, MON.at(9, 0), true, MON),
            timeline.strip_cell(MON)
        );
        let new = timeline.anchor(None, MON.at(9, 0), false, MON).unwrap();
        assert_eq!(new.y, timeline.y_of(9.0 * 60.0));
        // Scrolled out of sight, it points at the day.
        assert_eq!(
            timeline.anchor(None, MON.at(23, 0), false, MON),
            timeline.header(MON)
        );
        assert_eq!(timeline.column(MON).unwrap().y, timeline.area.y);
        assert_eq!(
            timeline.block(gym.block.event, MON.at(7, 0)),
            Some(gym.rect)
        );
        assert_eq!(timeline.date_of(1), MON);
    }
}
