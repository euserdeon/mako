//! The Alarms section: the list of alarm cards and the alarm editor's card, where their parts
//! are and what the pointer is over, and the editor's state (what its fields hold, which one
//! has the focus, how it is written back). No window in here.

use shell_core::calendar::alerts::ALARM_SOUNDS;
use shell_core::calendar::text::{format_time, parse_time};
use shell_core::calendar::{
    Alarm, CalendarData, DateTime, ItemId, MINUTES_PER_DAY, TimeOfDay, Weekday, WeekdaySet,
};
use shell_ui::RectF;

use mako_ui::geom::inflate;
use mako_ui::widgets::switch;
use mako_ui::widgets::text_field::{Clipboard, FieldEvent, TextField};

use super::editor::{DeleteScope, EditorOutcome};
use super::layout::{FloatingCard, pixels, shift_all};
use crate::app_kit::input::{to_ui_key, to_ui_modifiers};
use crate::app_window::{WinModifiers, vk};

/// Everything in the alarm editor that can hold the keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum AlarmField {
    Time,
    Label,
    Day(Weekday),
    Sound,
    Snooze,
    Delete,
    Cancel,
    Save,
}

/// What a point of the Alarms section is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AlarmHit {
    /// An alarm's card: a click opens its editor.
    Row(ItemId),
    /// An alarm's switch.
    Switch(ItemId),
    Field(AlarmField),
    /// The "previous" chevron of the sound chooser.
    Previous(AlarmField),
    /// The editor's card, between its controls.
    Card,
}

const LABEL_LIMIT: usize = 60;
/// What an arrow key or a wheel notch moves the time by, in minutes.
const TIME_STEP: i64 = 5;

#[derive(Clone, Debug)]
pub(super) struct AlarmEditor {
    /// The alarm being changed; `None` while it is new.
    pub id: Option<ItemId>,
    pub time: TextField,
    pub label: TextField,
    pub value: TimeOfDay,
    pub days: WeekdaySet,
    pub sound: u8,
    pub snooze: bool,
    pub focus: AlarmField,
    /// Something was changed: a click outside keeps a new alarm only then.
    pub touched: bool,
    week_start: Weekday,
    h24: bool,
}

impl AlarmEditor {
    /// A new alarm at the next five minutes from `now`, every day off, with a snooze.
    pub(super) fn new_alarm(now: TimeOfDay, week_start: Weekday, h24: bool) -> Self {
        let minutes = (now.minutes() / TIME_STEP + 1) * TIME_STEP;
        let mut editor = Self {
            id: None,
            time: TextField::new("", 10),
            label: TextField::new("", LABEL_LIMIT),
            value: TimeOfDay::from_minutes(minutes),
            days: WeekdaySet::EMPTY,
            sound: 1,
            snooze: true,
            focus: AlarmField::Time,
            touched: false,
            week_start,
            h24,
        };
        editor.refresh_time();
        editor.time.select_all();
        editor
    }

    pub(super) fn for_alarm(alarm: &Alarm, week_start: Weekday, h24: bool) -> Self {
        let mut editor = Self::new_alarm(alarm.time, week_start, h24);
        editor.id = Some(alarm.id);
        editor.value = alarm.time;
        editor.label.set_text(&alarm.label);
        editor.days = alarm.days;
        editor.sound = alarm.sound.clamp(1, ALARM_SOUNDS);
        editor.snooze = alarm.snooze;
        editor.refresh_time();
        editor.time.select_all();
        editor
    }

    fn refresh_time(&mut self) {
        self.time.set_text(&format_time(self.value, self.h24));
    }

    /// The days in the order of the week the user starts on.
    pub(super) fn week(&self) -> [Weekday; 7] {
        week_from(self.week_start)
    }

    pub(super) fn text_field(&self, field: AlarmField) -> Option<&TextField> {
        match field {
            AlarmField::Time => Some(&self.time),
            AlarmField::Label => Some(&self.label),
            _ => None,
        }
    }

    pub(super) fn text_field_mut(&mut self, field: AlarmField) -> Option<&mut TextField> {
        match field {
            AlarmField::Time => Some(&mut self.time),
            AlarmField::Label => Some(&mut self.label),
            _ => None,
        }
    }

    /// The fields the focus walks through, in order.
    pub(super) fn fields(&self) -> Vec<AlarmField> {
        let mut fields = vec![AlarmField::Time, AlarmField::Label];
        fields.extend(self.week().map(AlarmField::Day));
        fields.extend([AlarmField::Sound, AlarmField::Snooze]);
        if self.id.is_some() {
            fields.push(AlarmField::Delete);
        }
        fields.extend([AlarmField::Cancel, AlarmField::Save]);
        fields
    }

    /// Takes what was typed in the time field; text that is not a time goes back to what the
    /// field held.
    pub(super) fn commit(&mut self) {
        if self.focus == AlarmField::Time {
            if let Some(time) = parse_time(self.time.text())
                && time != self.value
            {
                self.value = time;
                self.touched = true;
            }
            self.refresh_time();
        }
    }

    /// Moves the focus to `field`, taking what was typed in the one it leaves.
    pub(super) fn focus_on(&mut self, field: AlarmField) {
        if self.focus == field {
            return;
        }
        self.commit();
        self.focus = field;
        if let Some(text) = self.text_field_mut(field) {
            text.select_all();
        }
    }

    fn focus_step(&mut self, back: bool) {
        let fields = self.fields();
        let n = fields.len();
        let next = match (fields.iter().position(|&f| f == self.focus), back) {
            (Some(i), false) => (i + 1) % n,
            (Some(i), true) => (i + n - 1) % n,
            (None, false) => 0,
            (None, true) => n - 1,
        };
        self.focus_on(fields[next]);
    }

    /// One step of the time: an arrow key or a wheel notch.
    pub(super) fn step(&mut self, field: AlarmField, forward: bool) -> bool {
        if field != AlarmField::Time {
            return false;
        }
        self.commit();
        let by = if forward { TIME_STEP } else { -TIME_STEP };
        // On the grid of five minutes, then by five.
        let minutes = self.value.minutes();
        let snapped = if minutes % TIME_STEP == 0 {
            minutes + by
        } else if forward {
            (minutes / TIME_STEP + 1) * TIME_STEP
        } else {
            minutes / TIME_STEP * TIME_STEP
        };
        self.value = TimeOfDay::from_minutes(snapped.rem_euclid(MINUTES_PER_DAY));
        self.touched = true;
        self.refresh_time();
        self.time.select_all();
        true
    }

    /// The next (or previous) sound, round and round.
    pub(super) fn cycle(&mut self, field: AlarmField, forward: bool) -> bool {
        if field != AlarmField::Sound {
            return false;
        }
        let n = ALARM_SOUNDS;
        self.sound = if forward {
            self.sound % n + 1
        } else {
            (self.sound + n - 2) % n + 1
        };
        self.touched = true;
        true
    }

    pub(super) fn set_snooze(&mut self, on: bool) -> bool {
        if self.snooze == on {
            return false;
        }
        self.snooze = on;
        self.touched = true;
        true
    }

    /// Presses the button, the day or the switch at `field`.
    pub(super) fn activate(&mut self, field: AlarmField) -> EditorOutcome {
        match field {
            AlarmField::Day(day) => {
                self.days = self.days.toggled(day);
                self.touched = true;
                EditorOutcome::Redraw
            }
            AlarmField::Snooze => {
                self.set_snooze(!self.snooze);
                EditorOutcome::Redraw
            }
            AlarmField::Save => {
                self.commit();
                EditorOutcome::Save
            }
            AlarmField::Cancel => EditorOutcome::Cancel,
            AlarmField::Delete => EditorOutcome::Delete(DeleteScope::All),
            AlarmField::Sound => {
                self.cycle(field, true);
                EditorOutcome::Redraw
            }
            AlarmField::Time | AlarmField::Label => EditorOutcome::Kept,
        }
    }

    /// A key press: the editor takes every key while it is open.
    pub(super) fn key(
        &mut self,
        key: u16,
        mods: WinModifiers,
        clipboard: &mut dyn Clipboard,
    ) -> EditorOutcome {
        match key {
            vk::ESCAPE => return EditorOutcome::Cancel,
            vk::TAB => {
                self.focus_step(mods.shift);
                return EditorOutcome::Redraw;
            }
            vk::ENTER => {
                return match self.focus {
                    AlarmField::Delete | AlarmField::Cancel => self.activate(self.focus),
                    _ => self.activate(AlarmField::Save),
                };
            }
            _ => {}
        }
        let focus = self.focus;
        match focus {
            AlarmField::Time if matches!(key, vk::UP | vk::DOWN) => {
                self.step(focus, key == vk::UP);
                EditorOutcome::Redraw
            }
            AlarmField::Time | AlarmField::Label => {
                let field = self.text_field_mut(focus).expect("a text field");
                match field.key(to_ui_key(key), to_ui_modifiers(mods), clipboard) {
                    FieldEvent::Edited => {
                        self.touched = true;
                        EditorOutcome::Redraw
                    }
                    FieldEvent::Moved => EditorOutcome::Redraw,
                    FieldEvent::Kept | FieldEvent::Ignored => EditorOutcome::Kept,
                }
            }
            AlarmField::Sound => match key {
                vk::LEFT | vk::UP => {
                    self.cycle(focus, false);
                    EditorOutcome::Redraw
                }
                vk::RIGHT | vk::DOWN | vk::SPACE => {
                    self.cycle(focus, true);
                    EditorOutcome::Redraw
                }
                _ => EditorOutcome::Kept,
            },
            AlarmField::Snooze => match key {
                vk::SPACE => self.activate(focus),
                vk::LEFT | vk::RIGHT => {
                    if self.set_snooze(key == vk::RIGHT) {
                        EditorOutcome::Redraw
                    } else {
                        EditorOutcome::Kept
                    }
                }
                _ => EditorOutcome::Kept,
            },
            AlarmField::Day(_) | AlarmField::Delete | AlarmField::Cancel | AlarmField::Save => {
                match key {
                    vk::SPACE => self.activate(focus),
                    vk::LEFT => {
                        self.focus_step(true);
                        EditorOutcome::Redraw
                    }
                    vk::RIGHT => {
                        self.focus_step(false);
                        EditorOutcome::Redraw
                    }
                    _ => EditorOutcome::Kept,
                }
            }
        }
    }

    /// A typed character goes to the focused text field.
    pub(super) fn char(&mut self, ch: char) -> EditorOutcome {
        let focus = self.focus;
        match self.text_field_mut(focus).map(|field| field.char(ch)) {
            Some(FieldEvent::Edited) => {
                self.touched = true;
                EditorOutcome::Redraw
            }
            Some(FieldEvent::Moved) => EditorOutcome::Redraw,
            _ => EditorOutcome::Kept,
        }
    }

    /// Writes the alarm into `data` (a new one, or over the one being changed), switched on and
    /// armed from `now`, and returns its id.
    pub(super) fn apply(&self, data: &mut CalendarData, now: DateTime) -> ItemId {
        let id = match self.id {
            Some(id) if data.alarm(id).is_some() => id,
            _ => {
                let id = data.new_id();
                data.alarms.push(Alarm {
                    id,
                    ..Alarm::default()
                });
                id
            }
        };
        if let Some(alarm) = data.alarms.iter_mut().find(|alarm| alarm.id == id) {
            alarm.label = self.label.text().trim().to_string();
            alarm.time = self.value;
            alarm.days = self.days;
            alarm.sound = self.sound;
            alarm.snooze = self.snooze;
            alarm.enabled = true;
            alarm.armed_at = now;
        }
        id
    }

    pub(super) fn delete(&self, data: &mut CalendarData) -> bool {
        let Some(id) = self.id else {
            return false;
        };
        let before = data.alarms.len();
        data.alarms.retain(|alarm| alarm.id != id);
        data.alarms.len() != before
    }
}

/// The seven days from `first`.
pub(super) fn week_from(first: Weekday) -> [Weekday; 7] {
    std::array::from_fn(|step| Weekday::from_index((first.index() + step as u8) % 7))
}

// Everything below is in DIPs.
const LIST_MAX_W: f32 = 640.0;
pub(super) const ROW_H: f32 = 84.0;
const ROW_GAP: f32 = 10.0;
const CARD_W: f32 = 340.0;
const CARD_PAD: f32 = 16.0;
const LABEL_W: f32 = 84.0;
const FIELD_H: f32 = 32.0;
const DAY_SIZE: f32 = 34.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct AlarmRow {
    pub id: ItemId,
    pub rect: RectF,
    pub time: RectF,
    pub detail: RectF,
    /// "Rings in…", at the top right.
    pub rings: RectF,
    pub switch: RectF,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct AlarmEditorLayout {
    pub card: RectF,
    pub heading: RectF,
    pub labels: Vec<(AlarmField, RectF)>,
    pub fields: Vec<(AlarmField, RectF)>,
    /// The line over the buttons.
    pub rule: RectF,
}

impl FloatingCard for AlarmEditorLayout {
    fn card(&self) -> RectF {
        self.card
    }

    fn shift(&mut self, dx: f32, dy: f32) {
        shift_all(
            [&mut self.card, &mut self.heading, &mut self.rule]
                .into_iter()
                .chain(self.labels.iter_mut().map(|(_, rect)| rect))
                .chain(self.fields.iter_mut().map(|(_, rect)| rect)),
            dx,
            dy,
        );
    }
}

impl AlarmEditorLayout {
    pub fn field(&self, field: AlarmField) -> Option<RectF> {
        self.fields
            .iter()
            .find(|(id, _)| *id == field)
            .map(|&(_, rect)| rect)
    }

    /// Where a field's text is drawn inside its box.
    pub fn text_rect(rect: RectF, s: f32) -> RectF {
        let inset = (6.0 * s).round();
        RectF::new(
            rect.x + inset,
            rect.y,
            (rect.width - inset * 2.0).max(1.0),
            rect.height,
        )
    }

    pub fn previous_zone(rect: RectF) -> RectF {
        RectF::new(rect.x, rect.y, rect.height, rect.height)
    }

    pub fn next_zone(rect: RectF) -> RectF {
        RectF::new(rect.right() - rect.height, rect.y, rect.height, rect.height)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct AlarmsLayout {
    /// Where the cards scroll.
    pub area: RectF,
    pub rows: Vec<AlarmRow>,
    /// How far the list can scroll, in DIPs.
    pub max_scroll: f32,
    /// With no alarm: the glyph's square, the title and the hint.
    pub empty: Option<[RectF; 3]>,
    pub editor: Option<AlarmEditorLayout>,
}

impl AlarmsLayout {
    /// The list in `area` (DIPs) scrolled by `scroll` DIPs, and the editor's card over the
    /// middle of `pane` (pixels) when it is open.
    pub fn new(
        area: RectF,
        alarms: &[Alarm],
        scroll: f32,
        editor: Option<&AlarmEditor>,
        pane: RectF,
        scale: f32,
    ) -> Self {
        let px = |r: RectF| pixels(r, scale);
        let list_w = area.width.min(LIST_MAX_W);
        let list_x = area.x + ((area.width - list_w) * 0.5).round();
        let stride = ROW_H + ROW_GAP;
        let max_scroll = (alarms.len() as f32 * stride - ROW_GAP - area.height).max(0.0);
        let scroll = scroll.clamp(0.0, max_scroll);
        let rows = alarms
            .iter()
            .enumerate()
            .map(|(index, alarm)| {
                let y = area.y + index as f32 * stride - scroll;
                let right = list_x + list_w;
                AlarmRow {
                    id: alarm.id,
                    rect: px(RectF::new(list_x, y, list_w, ROW_H)),
                    time: px(RectF::new(list_x + 18.0, y + 6.0, list_w * 0.55, 48.0)),
                    detail: px(RectF::new(
                        list_x + 20.0,
                        y + 54.0,
                        list_w - 40.0 - 60.0,
                        20.0,
                    )),
                    rings: px(RectF::new(
                        list_x + list_w * 0.4,
                        y + 8.0,
                        list_w * 0.6 - 18.0,
                        18.0,
                    )),
                    switch: px(RectF::new(
                        right - 18.0 - switch::TRACK_WIDTH,
                        y + (ROW_H - switch::TRACK_HEIGHT) * 0.5 + 6.0,
                        switch::TRACK_WIDTH,
                        switch::TRACK_HEIGHT,
                    )),
                }
            })
            .collect();
        let empty = alarms.is_empty().then(|| {
            let cy = area.y + area.height * 0.4;
            [
                px(RectF::new(area.center_x() - 24.0, cy - 64.0, 48.0, 48.0)),
                px(RectF::new(area.x, cy - 8.0, area.width, 26.0)),
                px(RectF::new(area.x, cy + 20.0, area.width, 20.0)),
            ]
        });
        Self {
            area: px(area),
            rows,
            max_scroll,
            empty,
            editor: editor.map(|editor| editor_layout(editor, pane, scale)),
        }
    }

    /// What is at a point, the editor's card first.
    pub fn hit(&self, x: f32, y: f32) -> Option<AlarmHit> {
        if let Some(card) = &self.editor {
            if !card.card.contains(x, y) {
                return None;
            }
            return Some(match card.fields.iter().find(|(_, r)| r.contains(x, y)) {
                Some(&(AlarmField::Sound, rect))
                    if AlarmEditorLayout::previous_zone(rect).contains(x, y) =>
                {
                    AlarmHit::Previous(AlarmField::Sound)
                }
                Some(&(field, _)) => AlarmHit::Field(field),
                None => AlarmHit::Card,
            });
        }
        if !self.area.contains(x, y) {
            return None;
        }
        let row = self.rows.iter().find(|row| row.rect.contains(x, y))?;
        // A little room around the switch, so it is easy to hit.
        let reach = inflate(row.switch, 6.0);
        Some(if reach.contains(x, y) {
            AlarmHit::Switch(row.id)
        } else {
            AlarmHit::Row(row.id)
        })
    }

    pub fn rect_of(&self, hit: AlarmHit) -> Option<RectF> {
        match hit {
            AlarmHit::Row(id) => self.rows.iter().find(|r| r.id == id).map(|r| r.rect),
            AlarmHit::Switch(id) => self.rows.iter().find(|r| r.id == id).map(|r| r.switch),
            AlarmHit::Field(field) | AlarmHit::Previous(field) => {
                self.editor.as_ref()?.field(field)
            }
            AlarmHit::Card => self.editor.as_ref().map(|card| card.card),
        }
    }

    /// What Tab walks through in the list: each alarm, then its switch.
    pub fn focus_order(&self) -> Vec<AlarmHit> {
        self.rows
            .iter()
            .flat_map(|row| [AlarmHit::Row(row.id), AlarmHit::Switch(row.id)])
            .collect()
    }

    /// The scroll that shows all of `rect` (where a row is now), from `scroll`.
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
}

/// The editor's card, over the middle of the pane, and everything on it.
fn editor_layout(editor: &AlarmEditor, pane: RectF, scale: f32) -> AlarmEditorLayout {
    let s = scale;
    let pane_dips = RectF::new(pane.x / s, pane.y / s, pane.width / s, pane.height / s);
    let height = 334.0;
    let x = pane_dips.x + ((pane_dips.width - CARD_W) * 0.5).round().max(8.0);
    let y = pane_dips.y + ((pane_dips.height - height) * 0.42).round().max(8.0);
    let px = |r: RectF| pixels(r, s);
    let inner_x = x + CARD_PAD;
    let inner_w = CARD_W - CARD_PAD * 2.0;
    let field_x = inner_x + LABEL_W;
    let field_w = inner_w - LABEL_W;
    let mut labels = Vec::new();
    let mut fields = vec![
        (
            AlarmField::Time,
            px(RectF::new(inner_x + 40.0, y + 44.0, inner_w - 80.0, 52.0)),
        ),
        (
            AlarmField::Label,
            px(RectF::new(field_x, y + 108.0, field_w, FIELD_H)),
        ),
    ];
    labels.push((
        AlarmField::Label,
        px(RectF::new(inner_x, y + 108.0, LABEL_W, FIELD_H)),
    ));
    let gap = (inner_w - 7.0 * DAY_SIZE) / 6.0;
    for (index, day) in editor.week().into_iter().enumerate() {
        fields.push((
            AlarmField::Day(day),
            px(RectF::new(
                inner_x + index as f32 * (DAY_SIZE + gap),
                y + 150.0,
                DAY_SIZE,
                DAY_SIZE,
            )),
        ));
    }
    labels.push((
        AlarmField::Sound,
        px(RectF::new(inner_x, y + 196.0, LABEL_W, FIELD_H)),
    ));
    fields.push((
        AlarmField::Sound,
        px(RectF::new(field_x, y + 196.0, field_w, FIELD_H)),
    ));
    labels.push((
        AlarmField::Snooze,
        px(RectF::new(inner_x, y + 236.0, LABEL_W, FIELD_H)),
    ));
    fields.push((
        AlarmField::Snooze,
        px(RectF::new(
            inner_x + inner_w - switch::TRACK_WIDTH,
            y + 236.0 + (FIELD_H - switch::TRACK_HEIGHT) * 0.5,
            switch::TRACK_WIDTH,
            switch::TRACK_HEIGHT,
        )),
    ));
    let buttons_y = y + 290.0;
    if editor.id.is_some() {
        fields.push((
            AlarmField::Delete,
            px(RectF::new(inner_x, buttons_y, 84.0, 30.0)),
        ));
    }
    let right = inner_x + inner_w;
    fields.push((
        AlarmField::Cancel,
        px(RectF::new(right - 92.0 * 2.0 - 8.0, buttons_y, 92.0, 30.0)),
    ));
    fields.push((
        AlarmField::Save,
        px(RectF::new(right - 92.0, buttons_y, 92.0, 30.0)),
    ));
    AlarmEditorLayout {
        card: px(RectF::new(x, y, CARD_W, height)),
        heading: px(RectF::new(inner_x, y + 12.0, inner_w, 24.0)),
        labels,
        fields,
        rule: px(RectF::new(inner_x, y + 278.0, inner_w, 1.0)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::calendar::Date;

    struct NoClipboard;

    impl Clipboard for NoClipboard {
        fn text(&mut self) -> Option<String> {
            None
        }

        fn set_text(&mut self, _: &str) {}
    }

    fn mods() -> WinModifiers {
        WinModifiers::default()
    }

    fn alarm(id: ItemId, hour: u8) -> Alarm {
        Alarm {
            id,
            label: format!("Alarme {id}"),
            time: TimeOfDay::new(hour, 0),
            ..Alarm::default()
        }
    }

    #[test]
    fn a_new_alarm_starts_at_the_next_five_minutes_and_saves_switched_on() {
        let mut editor = AlarmEditor::new_alarm(TimeOfDay::new(10, 32), Weekday::Monday, true);
        assert_eq!(editor.value, TimeOfDay::new(10, 35));
        assert_eq!(editor.time.text(), "10:35");
        assert_eq!(editor.week()[0], Weekday::Monday);
        // Typed over, then Tab takes it.
        let mut clip = NoClipboard;
        for ch in "6:45".chars() {
            editor.char(ch);
        }
        assert_eq!(
            editor.key(vk::TAB, mods(), &mut clip),
            EditorOutcome::Redraw
        );
        assert_eq!(editor.value, TimeOfDay::new(6, 45));
        assert_eq!(editor.focus, AlarmField::Label);
        for ch in "Academia".chars() {
            editor.char(ch);
        }
        editor.focus_on(AlarmField::Day(Weekday::Friday));
        assert_eq!(
            editor.key(vk::SPACE, mods(), &mut clip),
            EditorOutcome::Redraw
        );
        assert!(editor.days.contains(Weekday::Friday));
        editor.focus_on(AlarmField::Sound);
        editor.key(vk::LEFT, mods(), &mut clip);
        assert_eq!(
            editor.sound, ALARM_SOUNDS,
            "round from the first to the last"
        );
        editor.key(vk::RIGHT, mods(), &mut clip);
        assert_eq!(editor.sound, 1);
        assert!(editor.touched);
        assert_eq!(
            editor.key(vk::ENTER, mods(), &mut clip),
            EditorOutcome::Save
        );

        let mut data = CalendarData::default();
        let now = Date::new(2026, 12, 7).at(10, 32);
        let id = editor.apply(&mut data, now);
        let saved = data.alarm(id).unwrap();
        assert_eq!(saved.label, "Academia");
        assert_eq!(saved.time, TimeOfDay::new(6, 45));
        assert!(saved.enabled && saved.snooze);
        assert_eq!(saved.armed_at, now);
        assert_eq!(saved.days.len(), 1);
    }

    #[test]
    fn editing_an_alarm_changes_it_in_place_and_delete_takes_it_away() {
        let mut data = CalendarData::default();
        data.alarms.push(Alarm {
            enabled: false,
            ..alarm(4, 7)
        });
        let mut editor = AlarmEditor::for_alarm(&data.alarms[0], Weekday::Sunday, false);
        assert_eq!(editor.time.text(), "7:00 AM");
        assert!(editor.fields().contains(&AlarmField::Delete));
        let mut clip = NoClipboard;
        editor.key(vk::UP, mods(), &mut clip);
        assert_eq!(editor.value, TimeOfDay::new(7, 5));
        editor.key(vk::DOWN, mods(), &mut clip);
        editor.key(vk::DOWN, mods(), &mut clip);
        assert_eq!(editor.value, TimeOfDay::new(6, 55));
        editor.activate(AlarmField::Snooze);
        let id = editor.apply(&mut data, Date::new(2026, 12, 7).at(9, 0));
        assert_eq!(id, 4);
        assert_eq!(data.alarms.len(), 1);
        assert!(data.alarms[0].enabled, "saving switches it on");
        assert!(!data.alarms[0].snooze);
        assert!(editor.delete(&mut data));
        assert!(data.alarms.is_empty());
        // Escape cancels; Enter on Delete deletes.
        editor.focus_on(AlarmField::Delete);
        assert_eq!(
            editor.key(vk::ENTER, mods(), &mut clip),
            EditorOutcome::Delete(DeleteScope::All)
        );
        assert_eq!(
            editor.key(vk::ESCAPE, mods(), &mut clip),
            EditorOutcome::Cancel
        );
    }

    #[test]
    fn the_list_answers_by_card_and_switch_and_scrolls_to_its_end() {
        let alarms: Vec<Alarm> = (1..=8).map(|id| alarm(id, id as u8 + 5)).collect();
        let area = RectF::new(240.0, 100.0, 760.0, 500.0);
        let pane = RectF::new(240.0, 0.0, 800.0, 700.0);
        for scale in [1.0, 1.5, 2.0] {
            let layout = AlarmsLayout::new(area, &alarms, 0.0, None, pane, scale);
            assert_eq!(layout.rows.len(), 8);
            assert!(layout.max_scroll > 0.0);
            let first = layout.rows[0];
            assert!(first.rect.width <= LIST_MAX_W * scale + 1.0);
            assert!(first.switch.right() <= first.rect.right());
            assert_eq!(
                layout.hit(first.switch.center_x(), first.switch.center_y()),
                Some(AlarmHit::Switch(1))
            );
            assert_eq!(
                layout.hit(first.time.center_x(), first.time.center_y()),
                Some(AlarmHit::Row(1))
            );
            // Below the area nothing answers, though a row is laid out there.
            assert_eq!(
                layout.hit(first.rect.center_x(), (area.bottom() + 5.0) * scale),
                None
            );
            assert_eq!(layout.focus_order().len(), 16);
            let last = layout.rows[7].rect;
            let scroll = layout.scroll_showing(last, 0.0, scale);
            let scrolled = AlarmsLayout::new(area, &alarms, scroll, None, pane, scale);
            assert!(scrolled.rows[7].rect.bottom() <= scrolled.area.bottom() + 1.0);
            assert!(scroll <= layout.max_scroll);
        }
        let empty = AlarmsLayout::new(area, &[], 0.0, None, pane, 1.0);
        assert!(empty.empty.is_some() && empty.rows.is_empty());
    }

    #[test]
    fn the_editor_card_sits_in_the_pane_and_takes_the_pointer() {
        let alarms = vec![alarm(1, 7)];
        let editor = AlarmEditor::for_alarm(&alarms[0], Weekday::Sunday, true);
        let area = RectF::new(240.0, 100.0, 520.0, 380.0);
        let pane = RectF::new(240.0, 0.0, 560.0, 520.0);
        for scale in [1.0, 1.5, 2.0] {
            let pane_px = pixels(pane, scale);
            let layout = AlarmsLayout::new(area, &alarms, 0.0, Some(&editor), pane_px, scale);
            let card = layout.editor.as_ref().unwrap();
            assert!(card.card.x >= pane_px.x && card.card.right() <= pane_px.right() + 1.0);
            assert!(card.card.y >= 0.0 && card.card.bottom() <= pane_px.bottom() + 1.0);
            for &(field, rect) in &card.fields {
                assert!(
                    rect.x >= card.card.x && rect.right() <= card.card.right() + 0.5,
                    "{field:?} {rect:?}"
                );
                assert!(rect.bottom() <= card.card.bottom(), "{field:?}");
            }
            let sound = card.field(AlarmField::Sound).unwrap();
            assert_eq!(
                layout.hit(sound.x + 2.0, sound.center_y()),
                Some(AlarmHit::Previous(AlarmField::Sound))
            );
            assert_eq!(
                layout.hit(sound.right() - 2.0, sound.center_y()),
                Some(AlarmHit::Field(AlarmField::Sound))
            );
            let row = layout.rows[0];
            if !card
                .card
                .contains(row.switch.center_x(), row.switch.center_y())
            {
                assert_eq!(
                    layout.hit(row.switch.center_x(), row.switch.center_y()),
                    None,
                    "the list under an open editor does not answer"
                );
            }
        }
    }
}
