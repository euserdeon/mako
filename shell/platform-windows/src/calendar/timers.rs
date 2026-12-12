//! The Timer section: the card that starts a timer (a duration typed or picked from the
//! shortcuts, and a name), the timers' cards with their rings and buttons, where all of it is
//! and what the pointer is over. No window in here.

use shell_core::calendar::clocks::{MAX_TIMER_MS, format_countdown, parse_duration};
use shell_core::calendar::{CalendarData, ItemId, Timer, TimerState};
use shell_ui::RectF;

use super::layout::pixels;
use mako_ui::geom::inflate;
use mako_ui::widgets::text_field::{Clipboard, FieldEvent, TextField};

use crate::app_kit::input::{to_ui_key, to_ui_modifiers};
use crate::app_window::WinModifiers;

/// The shortcuts, in minutes.
pub(super) const PRESETS: [u64; 5] = [1, 5, 10, 15, 30];
const MINUTE_MS: u64 = 60_000;
/// What the duration field holds before any timer was made.
const DEFAULT_MS: u64 = 5 * MINUTE_MS;
const LABEL_LIMIT: usize = 40;

/// The controls of the card that starts a timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum ComposerField {
    Duration,
    Label,
    Start,
    /// A shortcut, by its place in [`PRESETS`].
    Preset(usize),
}

/// What a point of the Timer section is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TimerHit {
    Composer(ComposerField),
    /// A timer's coloured button: start, pause, resume or repeat.
    Primary(ItemId),
    /// A timer's other button: cancel, or delete once it is stopped.
    Secondary(ItemId),
    /// A timer's card, between its buttons.
    Row(ItemId),
}

/// What a timer's button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TimerAction {
    Start,
    Pause,
    Resume,
    /// It ran out: from the start again.
    Repeat,
    /// Back to its whole duration, stopped.
    Cancel,
    Delete,
}

/// A timer's two buttons as it is now: the coloured one, then the other.
pub(super) fn actions(timer: &Timer, now_ms: u64) -> (TimerAction, TimerAction) {
    match timer.state {
        TimerState::Idle => (TimerAction::Start, TimerAction::Delete),
        TimerState::Running { .. } if timer.is_finished(now_ms) => {
            (TimerAction::Repeat, TimerAction::Cancel)
        }
        TimerState::Running { .. } => (TimerAction::Pause, TimerAction::Cancel),
        TimerState::Paused { .. } => (TimerAction::Resume, TimerAction::Cancel),
    }
}

/// Does `action` to timer `id`; whether anything changed.
pub(super) fn act(data: &mut CalendarData, id: ItemId, action: TimerAction, now_ms: u64) -> bool {
    if action == TimerAction::Delete {
        let before = data.timers.len();
        data.timers.retain(|timer| timer.id != id);
        return data.timers.len() != before;
    }
    let Some(timer) = data.timers.iter_mut().find(|timer| timer.id == id) else {
        return false;
    };
    match action {
        TimerAction::Start | TimerAction::Resume => timer.start(now_ms),
        TimerAction::Pause => timer.pause(now_ms),
        TimerAction::Repeat => {
            timer.reset();
            timer.start(now_ms);
        }
        TimerAction::Cancel | TimerAction::Delete => timer.reset(),
    }
    true
}

/// The card that starts a timer: its two text fields and whether Start found no duration.
#[derive(Clone, Debug)]
pub(super) struct TimerComposer {
    pub duration: TextField,
    pub label: TextField,
    /// Start was pressed with text that is no duration: shown until the text changes.
    pub invalid: bool,
}

impl TimerComposer {
    /// Holding the duration of the last timer made, or five minutes.
    pub(super) fn for_data(data: &CalendarData) -> Self {
        let last = data
            .timers
            .first()
            .map_or(DEFAULT_MS, |timer| timer.duration_ms);
        Self {
            duration: TextField::new(&format_countdown(last), 12),
            label: TextField::new("", LABEL_LIMIT),
            invalid: false,
        }
    }

    pub(super) fn text_field(&self, field: ComposerField) -> Option<&TextField> {
        match field {
            ComposerField::Duration => Some(&self.duration),
            ComposerField::Label => Some(&self.label),
            _ => None,
        }
    }

    pub(super) fn text_field_mut(&mut self, field: ComposerField) -> Option<&mut TextField> {
        match field {
            ComposerField::Duration => Some(&mut self.duration),
            ComposerField::Label => Some(&mut self.label),
            _ => None,
        }
    }

    pub(super) fn duration_ms(&self) -> Option<u64> {
        parse_duration(self.duration.text())
    }

    /// A minute more or less (an arrow key, a wheel notch), on whole minutes, from what the
    /// field holds; never under a minute.
    pub(super) fn step(&mut self, up: bool) {
        let ms = self.duration_ms().unwrap_or(DEFAULT_MS);
        let next = if up {
            (ms / MINUTE_MS + 1) * MINUTE_MS
        } else if ms.is_multiple_of(MINUTE_MS) {
            ms - MINUTE_MS
        } else {
            ms / MINUTE_MS * MINUTE_MS
        };
        let next = next.clamp(MINUTE_MS, MAX_TIMER_MS);
        self.duration.set_text(&format_countdown(next));
        self.duration.select_all();
        self.invalid = false;
    }

    /// A key for one of the text fields.
    pub(super) fn key(
        &mut self,
        field: ComposerField,
        key: u16,
        mods: WinModifiers,
        clipboard: &mut dyn Clipboard,
    ) -> FieldEvent {
        let Some(text) = self.text_field_mut(field) else {
            return FieldEvent::Ignored;
        };
        let event = text.key(to_ui_key(key), to_ui_modifiers(mods), clipboard);
        if event == FieldEvent::Edited && field == ComposerField::Duration {
            self.invalid = false;
        }
        event
    }

    /// A typed character for one of the text fields.
    pub(super) fn char(&mut self, field: ComposerField, ch: char) -> FieldEvent {
        let Some(text) = self.text_field_mut(field) else {
            return FieldEvent::Ignored;
        };
        let event = text.char(ch);
        if event == FieldEvent::Edited && field == ComposerField::Duration {
            self.invalid = false;
        }
        event
    }

    /// A timer of `duration_ms` running from `now_ms`, at the top of the list and named by
    /// the name field, which empties for the next one. Returns its id.
    pub(super) fn make(
        &mut self,
        data: &mut CalendarData,
        duration_ms: u64,
        now_ms: u64,
    ) -> ItemId {
        let id = data.new_id();
        data.timers.insert(
            0,
            Timer {
                id,
                label: self.label.text().trim().to_string(),
                duration_ms,
                state: TimerState::Running {
                    ends_at_ms: now_ms + duration_ms,
                },
                sound: 1,
            },
        );
        self.label.set_text("");
        id
    }
}

// Everything below is in DIPs.
const LIST_MAX_W: f32 = 640.0;
const COMPOSER_H: f32 = 118.0;
const COMPOSER_GAP: f32 = 16.0;
pub(super) const ROW_H: f32 = 92.0;
const ROW_GAP: f32 = 10.0;
const BUTTON_W: f32 = 96.0;
const BUTTON_H: f32 = 32.0;
/// A timer's ring, outside to outside.
pub(super) const RING: f32 = 68.0;
pub(super) const RING_WIDTH: f32 = 6.0;
const PRESET_W: f32 = 70.0;
const PRESET_H: f32 = 26.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ComposerLayout {
    pub card: RectF,
    pub duration: RectF,
    pub label: RectF,
    pub start: RectF,
    pub presets: [RectF; 5],
}

impl ComposerLayout {
    pub fn field(&self, field: ComposerField) -> RectF {
        match field {
            ComposerField::Duration => self.duration,
            ComposerField::Label => self.label,
            ComposerField::Start => self.start,
            ComposerField::Preset(index) => self.presets[index.min(PRESETS.len() - 1)],
        }
    }

    /// Where a text field draws its text inside its box.
    pub fn text_rect(rect: RectF, s: f32) -> RectF {
        let inset = (8.0 * s).round();
        RectF::new(
            rect.x + inset,
            rect.y,
            (rect.width - inset * 2.0).max(1.0),
            rect.height,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TimerRow {
    pub id: ItemId,
    pub rect: RectF,
    pub ring: RectF,
    pub time: RectF,
    pub detail: RectF,
    pub primary: RectF,
    pub secondary: RectF,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct TimersLayout {
    pub composer: ComposerLayout,
    /// Where the timers' cards scroll.
    pub area: RectF,
    pub rows: Vec<TimerRow>,
    /// How far the list can scroll, in DIPs.
    pub max_scroll: f32,
    /// With no timer: the glyph's square, the title and the hint.
    pub empty: Option<[RectF; 3]>,
}

impl TimersLayout {
    /// The card that starts a timer at the top of `area` (DIPs), and the timers under it
    /// scrolled by `scroll` DIPs.
    pub fn new(area: RectF, timers: &[Timer], scroll: f32, scale: f32) -> Self {
        let px = |r: RectF| pixels(r, scale);
        let list_w = area.width.min(LIST_MAX_W);
        let x = area.x + ((area.width - list_w) * 0.5).round();
        let right = x + list_w;
        let y = area.y;
        let duration = RectF::new(x + 16.0, y + 14.0, 172.0, 54.0);
        let start = RectF::new(right - 16.0 - BUTTON_W, y + 25.0, BUTTON_W, BUTTON_H);
        let label_x = duration.right() + 12.0;
        let label = RectF::new(
            label_x,
            y + 25.0,
            (start.x - 12.0 - label_x).max(40.0),
            32.0,
        );
        let composer = ComposerLayout {
            card: px(RectF::new(x, y, list_w, COMPOSER_H)),
            duration: px(duration),
            label: px(label),
            start: px(start),
            presets: std::array::from_fn(|index| {
                px(RectF::new(
                    x + 16.0 + index as f32 * (PRESET_W + 8.0),
                    y + 80.0,
                    PRESET_W,
                    PRESET_H,
                ))
            }),
        };

        let top = y + COMPOSER_H + COMPOSER_GAP;
        let list = RectF::new(area.x, top, area.width, (area.bottom() - top).max(1.0));
        let stride = ROW_H + ROW_GAP;
        let max_scroll = (timers.len() as f32 * stride - ROW_GAP - list.height).max(0.0);
        let scroll = scroll.clamp(0.0, max_scroll);
        let rows = timers
            .iter()
            .enumerate()
            .map(|(index, timer)| {
                let y = top + index as f32 * stride - scroll;
                let primary = RectF::new(
                    right - 16.0 - BUTTON_W,
                    y + (ROW_H - BUTTON_H) * 0.5,
                    BUTTON_W,
                    BUTTON_H,
                );
                let secondary =
                    RectF::new(primary.x - 8.0 - BUTTON_W, primary.y, BUTTON_W, BUTTON_H);
                let text_x = x + 14.0 + RING + 16.0;
                let text_w = (secondary.x - 12.0 - text_x).max(1.0);
                TimerRow {
                    id: timer.id,
                    rect: px(RectF::new(x, y, list_w, ROW_H)),
                    ring: px(RectF::new(x + 14.0, y + (ROW_H - RING) * 0.5, RING, RING)),
                    time: px(RectF::new(text_x, y + 12.0, text_w, 46.0)),
                    detail: px(RectF::new(text_x + 2.0, y + 58.0, text_w, 20.0)),
                    primary: px(primary),
                    secondary: px(secondary),
                }
            })
            .collect();
        let empty = timers.is_empty().then(|| {
            let cy = list.y + list.height * 0.36;
            [
                px(RectF::new(list.center_x() - 24.0, cy - 64.0, 48.0, 48.0)),
                px(RectF::new(list.x, cy - 8.0, list.width, 26.0)),
                px(RectF::new(list.x, cy + 20.0, list.width, 20.0)),
            ]
        });
        Self {
            composer,
            area: px(list),
            rows,
            max_scroll,
            empty,
        }
    }

    /// What is at a point: the card that starts a timer, then the timers.
    pub fn hit(&self, x: f32, y: f32) -> Option<TimerHit> {
        let composer = &self.composer;
        if composer.card.contains(x, y) {
            let fields = [
                ComposerField::Duration,
                ComposerField::Label,
                ComposerField::Start,
            ]
            .into_iter()
            .chain((0..PRESETS.len()).map(ComposerField::Preset));
            return fields
                .into_iter()
                .find(|&field| composer.field(field).contains(x, y))
                .map(TimerHit::Composer);
        }
        if !self.area.contains(x, y) {
            return None;
        }
        let row = self.rows.iter().find(|row| row.rect.contains(x, y))?;
        Some(if row.primary.contains(x, y) {
            TimerHit::Primary(row.id)
        } else if row.secondary.contains(x, y) {
            TimerHit::Secondary(row.id)
        } else {
            TimerHit::Row(row.id)
        })
    }

    pub fn row(&self, id: ItemId) -> Option<&TimerRow> {
        self.rows.iter().find(|row| row.id == id)
    }

    pub fn rect_of(&self, hit: TimerHit) -> Option<RectF> {
        match hit {
            TimerHit::Composer(field) => Some(self.composer.field(field)),
            TimerHit::Primary(id) => self.row(id).map(|row| row.primary),
            TimerHit::Secondary(id) => self.row(id).map(|row| row.secondary),
            TimerHit::Row(id) => self.row(id).map(|row| row.rect),
        }
    }

    /// What Tab walks through: the card that starts a timer, then each timer's buttons.
    pub fn focus_order(&self) -> Vec<TimerHit> {
        let mut order = vec![
            TimerHit::Composer(ComposerField::Duration),
            TimerHit::Composer(ComposerField::Label),
            TimerHit::Composer(ComposerField::Start),
        ];
        order.extend(
            (0..PRESETS.len()).map(|index| TimerHit::Composer(ComposerField::Preset(index))),
        );
        for row in &self.rows {
            order.extend([TimerHit::Primary(row.id), TimerHit::Secondary(row.id)]);
        }
        order
    }

    /// The scroll that shows all of `rect` (where a card is now), from `scroll`.
    pub fn scroll_showing(&self, rect: RectF, scroll: f32, scale: f32) -> f32 {
        let shift = if rect.y < self.area.y {
            rect.y - self.area.y
        } else if rect.bottom() > self.area.bottom() {
            rect.bottom() - self.area.bottom()
        } else {
            0.0
        };
        (scroll + shift / scale).clamp(0.0, self.max_scroll)
    }

    /// The cards of `ids` on show, together, within the list: what a running timer redraws.
    pub fn rows_rect(&self, scale: f32, ids: impl Fn(ItemId) -> bool) -> Option<RectF> {
        let mut out: Option<RectF> = None;
        // Their focus rings stand a little out of them.
        let ring = 4.0 * scale;
        for row in self.rows.iter().filter(|row| ids(row.id)) {
            let rect = inflate(row.rect, ring);
            let (x0, y0) = (rect.x, rect.y.max(self.area.y - ring));
            let (x1, y1) = (rect.right(), rect.bottom().min(self.area.bottom() + ring));
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            let clipped = RectF::new(x0, y0, x1 - x0, y1 - y0);
            out = Some(out.map_or(clipped, |out| {
                let (x, y) = (out.x.min(clipped.x), out.y.min(clipped.y));
                RectF::new(
                    x,
                    y,
                    out.right().max(clipped.right()) - x,
                    out.bottom().max(clipped.bottom()) - y,
                )
            }));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_window::vk;

    struct NoClipboard;

    impl Clipboard for NoClipboard {
        fn text(&mut self) -> Option<String> {
            None
        }

        fn set_text(&mut self, _: &str) {}
    }

    fn timer(id: ItemId, minutes: u64, state: TimerState) -> Timer {
        Timer {
            id,
            label: format!("Timer {id}"),
            duration_ms: minutes * MINUTE_MS,
            state,
            sound: 1,
        }
    }

    #[test]
    fn the_buttons_follow_the_timer_and_act_on_it() {
        let mut data = CalendarData::default();
        data.timers.push(timer(3, 5, TimerState::Idle));
        let id = 3;
        assert_eq!(
            actions(&data.timers[0], 0),
            (TimerAction::Start, TimerAction::Delete)
        );
        assert!(act(&mut data, id, TimerAction::Start, 1_000));
        assert_eq!(
            actions(&data.timers[0], 2_000),
            (TimerAction::Pause, TimerAction::Cancel)
        );
        act(&mut data, id, TimerAction::Pause, 61_000);
        assert_eq!(
            actions(&data.timers[0], 90_000),
            (TimerAction::Resume, TimerAction::Cancel)
        );
        assert_eq!(data.timers[0].remaining_ms(90_000), 4 * MINUTE_MS);
        act(&mut data, id, TimerAction::Resume, 100_000);
        // Over: it repeats from the whole duration.
        let over = 100_000 + 4 * MINUTE_MS;
        assert_eq!(
            actions(&data.timers[0], over),
            (TimerAction::Repeat, TimerAction::Cancel)
        );
        act(&mut data, id, TimerAction::Repeat, over);
        assert_eq!(data.timers[0].remaining_ms(over), 5 * MINUTE_MS);
        act(&mut data, id, TimerAction::Cancel, over + 1);
        assert_eq!(data.timers[0].state, TimerState::Idle);
        assert!(act(&mut data, id, TimerAction::Delete, over + 2));
        assert!(data.timers.is_empty());
        assert!(!act(&mut data, id, TimerAction::Start, 0));
    }

    #[test]
    fn the_composer_reads_steps_and_makes_running_timers_at_the_top() {
        let mut data = CalendarData::default();
        let mut composer = TimerComposer::for_data(&data);
        assert_eq!(composer.duration.text(), "05:00");
        assert_eq!(composer.duration_ms(), Some(5 * MINUTE_MS));
        composer.step(true);
        assert_eq!(composer.duration.text(), "06:00");
        composer.duration.set_text("2:30");
        composer.step(false);
        assert_eq!(composer.duration.text(), "02:00");
        composer.step(false);
        composer.step(false);
        assert_eq!(composer.duration.text(), "01:00", "never under a minute");
        // Typing edits; a bad duration is flagged until the text changes.
        let mut clip = NoClipboard;
        composer.duration.select_all();
        for ch in "1h30".chars() {
            composer.char(ComposerField::Duration, ch);
        }
        assert_eq!(composer.duration_ms(), Some(90 * MINUTE_MS));
        composer.invalid = true;
        composer.key(
            ComposerField::Duration,
            vk::BACKSPACE,
            WinModifiers::default(),
            &mut clip,
        );
        assert!(!composer.invalid);
        for ch in "Chá".chars() {
            composer.char(ComposerField::Label, ch);
        }
        let first = composer.make(&mut data, 3 * MINUTE_MS, 10_000);
        let second = composer.make(&mut data, MINUTE_MS, 20_000);
        assert_eq!(data.timers[0].id, second, "the newest on top");
        assert_eq!(data.timers[1].id, first);
        assert_eq!(data.timers[1].label, "Chá");
        assert_eq!(data.timers[0].label, "", "the name went with the first");
        assert_eq!(
            data.timers[1].state,
            TimerState::Running {
                ends_at_ms: 10_000 + 3 * MINUTE_MS
            }
        );
        assert_eq!(TimerComposer::for_data(&data).duration.text(), "01:00");
    }

    #[test]
    fn the_layout_answers_by_composer_and_card_and_scrolls_to_its_end() {
        let timers: Vec<Timer> = (1..=6).map(|id| timer(id, id, TimerState::Idle)).collect();
        let area = RectF::new(240.0, 100.0, 760.0, 560.0);
        for scale in [1.0, 1.5, 2.0] {
            let layout = TimersLayout::new(area, &timers, 0.0, scale);
            let composer = layout.composer;
            for field in [
                ComposerField::Duration,
                ComposerField::Label,
                ComposerField::Start,
                ComposerField::Preset(0),
                ComposerField::Preset(4),
            ] {
                let rect = composer.field(field);
                assert!(
                    rect.x >= composer.card.x && rect.right() <= composer.card.right() + 0.5,
                    "{field:?} at {scale}"
                );
                assert_eq!(
                    layout.hit(rect.center_x(), rect.center_y()),
                    Some(TimerHit::Composer(field))
                );
            }
            assert!(layout.max_scroll > 0.0);
            let first = layout.rows[0];
            assert!(first.rect.width <= LIST_MAX_W * scale + 1.0);
            assert!(first.rect.y >= composer.card.bottom());
            assert_eq!(
                layout.hit(first.primary.center_x(), first.primary.center_y()),
                Some(TimerHit::Primary(1))
            );
            assert_eq!(
                layout.hit(first.secondary.center_x(), first.secondary.center_y()),
                Some(TimerHit::Secondary(1))
            );
            assert_eq!(
                layout.hit(first.ring.center_x(), first.ring.center_y()),
                Some(TimerHit::Row(1))
            );
            assert!(first.secondary.x > first.time.right());
            assert_eq!(layout.focus_order().len(), 8 + 12);
            let last = layout.rows[5].rect;
            let scroll = layout.scroll_showing(last, 0.0, scale);
            let scrolled = TimersLayout::new(area, &timers, scroll, scale);
            assert!(scrolled.rows[5].rect.bottom() <= scrolled.area.bottom() + 1.0);
            let live = layout.rows_rect(scale, |id| id == 1).unwrap();
            assert!(
                live.y >= layout.area.y - 4.0 * scale
                    && live.bottom() <= layout.rows[0].rect.bottom() + 8.0 * scale
            );
            assert!(layout.rows_rect(scale, |_| false).is_none());
        }
        let empty = TimersLayout::new(area, &[], 0.0, 1.0);
        assert!(empty.empty.is_some() && empty.rows.is_empty());
        // The narrowest window still fits the card's controls.
        let narrow = TimersLayout::new(RectF::new(222.0, 100.0, 524.0, 406.0), &timers, 0.0, 1.0);
        assert!(narrow.composer.label.width >= 120.0);
        assert!(narrow.composer.presets[4].right() <= narrow.composer.card.right());
    }
}
