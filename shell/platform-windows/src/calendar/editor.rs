//! The event editor's state: what its fields hold, which one has the focus, how typed dates
//! and times are taken, and how the result is written back. No window in here.

use shell_core::Language;
use shell_core::calendar::text::{format_date, format_time, parse_date, parse_time};
use shell_core::calendar::{
    ALERT_CHOICES, CalendarData, Date, DateTime, Event, ItemId, Repeat, RepeatUnit, TimeOfDay,
};

use mako_ui::widgets::text_field::{Clipboard, FieldEvent, TextField};

use crate::app_kit::input::{to_ui_key, to_ui_modifiers};
use crate::app_window::{WinModifiers, vk};

/// Everything in the editor that can hold the keyboard focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum EditorField {
    Title,
    AllDay,
    StartDate,
    StartTime,
    EndDate,
    EndTime,
    Repeat,
    Alert,
    Calendar,
    Location,
    Notes,
    Delete,
    Cancel,
    Save,
    /// The two answers to "delete which?", asked of an event that repeats.
    DeleteThis,
    DeleteAll,
}

/// Which occurrences a delete takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DeleteScope {
    All,
    OnlyThis,
}

/// What a key, a character or a click did in the editor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EditorOutcome {
    /// Nothing to redraw.
    Kept,
    Redraw,
    Save,
    Cancel,
    Delete(DeleteScope),
}

pub(super) const REPEAT_UNITS: [RepeatUnit; 5] = [
    RepeatUnit::Never,
    RepeatUnit::Day,
    RepeatUnit::Week,
    RepeatUnit::Month,
    RepeatUnit::Year,
];

/// Alert choices offered by the editor's pop-up list; includes `current` when the stored event
/// carries a custom lead time not present in `ALERT_CHOICES`.
pub(super) fn alert_choices(current: Option<u32>) -> Vec<Option<u32>> {
    let mut choices: Vec<Option<u32>> = ALERT_CHOICES.to_vec();
    if let Some(minutes) = current
        && !choices.contains(&Some(minutes))
    {
        choices.push(Some(minutes));
    }
    choices
}
const TITLE_LIMIT: usize = 120;
const LINE_LIMIT: usize = 200;
/// What an arrow key or a wheel notch moves a time by, in minutes.
const TIME_STEP: i64 = 15;

#[derive(Clone, Debug)]
pub(super) struct Editor {
    /// The event being changed; `None` while it is new.
    pub id: Option<ItemId>,
    /// Start of the occurrence the editor was opened on: an event that repeats is edited
    /// through one of its days, and the whole series moves by what that one moved.
    pub opened: DateTime,
    pub title: TextField,
    pub location: TextField,
    pub notes: TextField,
    pub start_date: TextField,
    pub start_time: TextField,
    pub end_date: TextField,
    pub end_time: TextField,
    pub all_day: bool,
    /// When it starts and ends. All day, only the dates count and the last day is `end.date`.
    pub start: DateTime,
    pub end: DateTime,
    pub repeat: RepeatUnit,
    pub alert: Option<u32>,
    pub calendar: ItemId,
    /// Calendars it can be put in, in the sidebar's order.
    calendars: Vec<ItemId>,
    /// The stored event repeats, so a delete asks which occurrences.
    repeats: bool,
    pub focus: EditorField,
    /// Showing "delete which?" in place of the buttons.
    pub confirm_delete: bool,
    lang: Language,
    h24: bool,
}

impl Editor {
    fn blank(data: &CalendarData, lang: Language, h24: bool) -> Self {
        Self {
            id: None,
            opened: DateTime::default(),
            title: TextField::new("", TITLE_LIMIT),
            location: TextField::new("", LINE_LIMIT),
            notes: TextField::new("", LINE_LIMIT),
            start_date: TextField::new("", 12),
            start_time: TextField::new("", 10),
            end_date: TextField::new("", 12),
            end_time: TextField::new("", 10),
            all_day: false,
            start: DateTime::default(),
            end: DateTime::default(),
            repeat: RepeatUnit::Never,
            alert: None,
            calendar: data.calendars.first().map_or(0, |calendar| calendar.id),
            calendars: data.calendars.iter().map(|calendar| calendar.id).collect(),
            repeats: false,
            focus: EditorField::Title,
            confirm_delete: false,
            lang,
            h24,
        }
    }

    /// A new one-hour event at `start`, in the first calendar on show.
    pub(super) fn new_event(
        data: &CalendarData,
        start: DateTime,
        lang: Language,
        h24: bool,
    ) -> Self {
        let mut editor = Self::blank(data, lang, h24);
        editor.opened = start;
        editor.start = start;
        editor.end = start.add_minutes(60);
        editor.alert = Some(15);
        if let Some(calendar) = data.calendars.iter().find(|calendar| calendar.visible) {
            editor.calendar = calendar.id;
        }
        editor.refresh_texts();
        editor
    }

    /// The editor of `event`, opened on its occurrence that starts at `occurrence`.
    pub(super) fn for_event(
        data: &CalendarData,
        event: &Event,
        occurrence: DateTime,
        lang: Language,
        h24: bool,
    ) -> Self {
        let mut editor = Self::blank(data, lang, h24);
        let end = occurrence.add_minutes(event.duration_minutes());
        editor.id = Some(event.id);
        editor.opened = occurrence;
        editor.title.set_text(&event.title);
        editor.location.set_text(&event.location);
        editor.notes.set_text(&event.notes);
        editor.all_day = event.all_day;
        if event.all_day {
            // Times to fall back on if "all day" is switched off.
            editor.start = occurrence.date.at(9, 0);
            editor.end = end.add_minutes(-1).date.at(10, 0);
        } else {
            editor.start = occurrence;
            editor.end = end;
        }
        editor.repeat = event.repeat.unit;
        editor.repeats = event.repeat.repeats();
        editor.alert = event.reminders.first().copied();
        editor.calendar = event.calendar;
        if !editor.calendars.contains(&event.calendar) {
            editor.calendars.push(event.calendar);
        }
        editor.title.select_all();
        editor.refresh_texts();
        editor
    }

    /// The four date and time fields say what `start` and `end` hold.
    fn refresh_texts(&mut self) {
        self.start_date
            .set_text(&format_date(self.start.date, self.lang));
        self.start_time
            .set_text(&format_time(self.start.time, self.h24));
        self.end_date
            .set_text(&format_date(self.end.date, self.lang));
        self.end_time
            .set_text(&format_time(self.end.time, self.h24));
    }

    /// Calendars the event can be placed in, in sidebar order.
    pub(super) fn calendars(&self) -> &[ItemId] {
        &self.calendars
    }

    /// The text field behind `field`, when it is one.
    pub(super) fn text_field(&self, field: EditorField) -> Option<&TextField> {
        Some(match field {
            EditorField::Title => &self.title,
            EditorField::Location => &self.location,
            EditorField::Notes => &self.notes,
            EditorField::StartDate => &self.start_date,
            EditorField::StartTime => &self.start_time,
            EditorField::EndDate => &self.end_date,
            EditorField::EndTime => &self.end_time,
            _ => return None,
        })
    }

    pub(super) fn text_field_mut(&mut self, field: EditorField) -> Option<&mut TextField> {
        Some(match field {
            EditorField::Title => &mut self.title,
            EditorField::Location => &mut self.location,
            EditorField::Notes => &mut self.notes,
            EditorField::StartDate => &mut self.start_date,
            EditorField::StartTime => &mut self.start_time,
            EditorField::EndDate => &mut self.end_date,
            EditorField::EndTime => &mut self.end_time,
            _ => return None,
        })
    }

    /// The fields the focus walks through, in order, as the editor shows them now.
    pub(super) fn fields(&self) -> Vec<EditorField> {
        use EditorField::*;
        if self.confirm_delete {
            return vec![Cancel, DeleteThis, DeleteAll];
        }
        let mut fields = vec![Title, AllDay, StartDate];
        if !self.all_day {
            fields.push(StartTime);
        }
        fields.push(EndDate);
        if !self.all_day {
            fields.push(EndTime);
        }
        fields.extend([Repeat, Alert, Calendar, Location, Notes]);
        if self.id.is_some() {
            fields.push(Delete);
        }
        fields.extend([Cancel, Save]);
        fields
    }

    fn set_start(&mut self, start: DateTime) {
        // Moving the start keeps the length.
        let length = self.start.minutes_until(self.end);
        self.start = start;
        self.end = start.add_minutes(length);
        self.refresh_texts();
    }

    fn set_end(&mut self, end: DateTime) {
        self.end = end;
        if self.all_day {
            if self.end.date < self.start.date {
                self.end.date = self.start.date;
            }
        } else if self.end < self.start {
            // An end before the start: an hour after it instead.
            self.end = self.start.add_minutes(60);
        }
        self.refresh_texts();
    }

    /// Takes what was typed in the focused date or time field; text that is not a date or a
    /// time goes back to what the field held.
    pub(super) fn commit(&mut self) {
        let near = self.start.date;
        match self.focus {
            EditorField::StartDate => {
                if let Some(date) = parse_date(self.start_date.text(), self.lang, near) {
                    self.set_start(DateTime {
                        date,
                        time: self.start.time,
                    });
                }
            }
            EditorField::StartTime => {
                if let Some(time) = parse_time(self.start_time.text()) {
                    self.set_start(DateTime {
                        date: self.start.date,
                        time,
                    });
                }
            }
            EditorField::EndDate => {
                if let Some(date) = parse_date(self.end_date.text(), self.lang, near) {
                    self.set_end(DateTime {
                        date,
                        time: self.end.time,
                    });
                }
            }
            EditorField::EndTime => {
                if let Some(time) = parse_time(self.end_time.text()) {
                    self.set_end(DateTime {
                        date: self.end.date,
                        time,
                    });
                }
            }
            _ => return,
        }
        self.refresh_texts();
    }

    /// Moves the focus to `field`, taking what was typed in the one it leaves.
    pub(super) fn focus_on(&mut self, field: EditorField) {
        if self.focus == field {
            return;
        }
        self.commit();
        self.focus = field;
        if let Some(text) = self.text_field_mut(field) {
            // A field entered by Tab or a click on its label is typed over.
            text.select_all();
        }
    }

    fn focus_step(&mut self, back: bool) {
        let fields = self.fields();
        let at = fields.iter().position(|&field| field == self.focus);
        let next = match (at, back) {
            (Some(i), false) => (i + 1) % fields.len(),
            (Some(i), true) => (i + fields.len() - 1) % fields.len(),
            (None, false) => 0,
            (None, true) => fields.len() - 1,
        };
        self.focus_on(fields[next]);
    }

    /// One step of a date (a day) or a time (a quarter of an hour): an arrow key or the wheel.
    pub(super) fn step(&mut self, field: EditorField, forward: bool) -> bool {
        let sign = if forward { 1 } else { -1 };
        match field {
            EditorField::StartDate => self.set_start(DateTime {
                date: self.start.date.add_days(sign),
                time: self.start.time,
            }),
            EditorField::StartTime => self.set_start(self.start.add_minutes(sign * TIME_STEP)),
            EditorField::EndDate => self.set_end(DateTime {
                date: self.end.date.add_days(sign),
                time: self.end.time,
            }),
            EditorField::EndTime => self.set_end(self.end.add_minutes(sign * TIME_STEP)),
            _ => return false,
        }
        true
    }

    /// The next (or previous) choice of a chooser row, round and round.
    pub(super) fn cycle(&mut self, field: EditorField, forward: bool) -> bool {
        fn turn<T: Copy + PartialEq>(all: &[T], current: T, forward: bool) -> T {
            let Some(at) = all.iter().position(|&item| item == current) else {
                return all.first().copied().unwrap_or(current);
            };
            let step = if forward { 1 } else { all.len() - 1 };
            all[(at + step) % all.len()]
        }
        match field {
            EditorField::Repeat => self.repeat = turn(&REPEAT_UNITS, self.repeat, forward),
            EditorField::Alert => self.alert = turn(&ALERT_CHOICES, self.alert, forward),
            EditorField::Calendar => {
                self.calendar = turn(&self.calendars, self.calendar, forward);
            }
            _ => return false,
        }
        true
    }

    pub(super) fn set_all_day(&mut self, all_day: bool) -> bool {
        if self.all_day == all_day {
            return false;
        }
        self.all_day = all_day;
        if all_day {
            if self.end.date < self.start.date {
                self.end.date = self.start.date;
            }
        } else if self.end <= self.start {
            self.end = self.start.add_minutes(60);
        }
        if !self.fields().contains(&self.focus) {
            self.focus = EditorField::AllDay;
        }
        self.refresh_texts();
        true
    }

    /// Presses the button (or flips the switch) at `field`.
    pub(super) fn activate(&mut self, field: EditorField) -> EditorOutcome {
        match field {
            EditorField::AllDay => {
                self.set_all_day(!self.all_day);
                EditorOutcome::Redraw
            }
            EditorField::Save => {
                self.commit();
                EditorOutcome::Save
            }
            EditorField::Cancel if self.confirm_delete => {
                self.confirm_delete = false;
                self.focus = EditorField::Delete;
                EditorOutcome::Redraw
            }
            EditorField::Cancel => EditorOutcome::Cancel,
            EditorField::Delete if self.repeats => {
                self.commit();
                self.confirm_delete = true;
                self.focus = EditorField::DeleteThis;
                EditorOutcome::Redraw
            }
            EditorField::Delete | EditorField::DeleteAll => EditorOutcome::Delete(DeleteScope::All),
            EditorField::DeleteThis => EditorOutcome::Delete(DeleteScope::OnlyThis),
            _ => EditorOutcome::Kept,
        }
    }

    /// A key press: the editor takes every key while it is open.
    pub(super) fn key(
        &mut self,
        key: u16,
        mods: WinModifiers,
        clipboard: &mut dyn Clipboard,
    ) -> EditorOutcome {
        use EditorField::*;
        match key {
            vk::ESCAPE if self.confirm_delete => return self.activate(Cancel),
            vk::ESCAPE => return EditorOutcome::Cancel,
            vk::TAB => {
                self.focus_step(mods.shift);
                return EditorOutcome::Redraw;
            }
            vk::ENTER => {
                return match self.focus {
                    Delete | Cancel | DeleteThis | DeleteAll => self.activate(self.focus),
                    // Asked "delete which?", Enter does not save behind the question.
                    _ if self.confirm_delete => EditorOutcome::Kept,
                    _ => self.activate(Save),
                };
            }
            _ => {}
        }
        let focus = self.focus;
        match focus {
            StartDate | StartTime | EndDate | EndTime if matches!(key, vk::UP | vk::DOWN) => {
                self.commit();
                self.step(focus, key == vk::UP);
                if let Some(text) = self.text_field_mut(focus) {
                    text.select_all();
                }
                EditorOutcome::Redraw
            }
            Title | Location | Notes | StartDate | StartTime | EndDate | EndTime => {
                let field = self.text_field_mut(focus).expect("a text field");
                match field.key(to_ui_key(key), to_ui_modifiers(mods), clipboard) {
                    FieldEvent::Moved | FieldEvent::Edited => EditorOutcome::Redraw,
                    FieldEvent::Kept | FieldEvent::Ignored => EditorOutcome::Kept,
                }
            }
            Repeat | Alert | Calendar => match key {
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
            AllDay => match key {
                vk::SPACE => self.activate(AllDay),
                vk::LEFT | vk::RIGHT => {
                    if self.set_all_day(key == vk::RIGHT) {
                        EditorOutcome::Redraw
                    } else {
                        EditorOutcome::Kept
                    }
                }
                _ => EditorOutcome::Kept,
            },
            Delete | Cancel | Save | DeleteThis | DeleteAll => match key {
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
            },
        }
    }

    /// A typed character goes to the focused text field.
    pub(super) fn char(&mut self, ch: char) -> EditorOutcome {
        let focus = self.focus;
        match self.text_field_mut(focus).map(|field| field.char(ch)) {
            Some(FieldEvent::Edited | FieldEvent::Moved) => EditorOutcome::Redraw,
            _ => EditorOutcome::Kept,
        }
    }

    /// The event as the editor holds it: when it starts and ends, as the data stores it.
    fn span(&self) -> (DateTime, DateTime) {
        if self.all_day {
            let last = self.end.date.max(self.start.date);
            (self.start.date.midnight(), last.add_days(1).midnight())
        } else {
            (self.start, self.end.max(self.start))
        }
    }

    /// Writes the event into `data` (a new one, or over the one being changed) and returns
    /// its id. An empty title becomes `untitled`.
    pub(super) fn apply(&self, data: &mut CalendarData, untitled: &str) -> ItemId {
        let title = match self.title.text().trim() {
            "" => untitled,
            title => title,
        };
        let (start, end) = self.span();
        let length = start.minutes_until(end);
        let existing = self.id.filter(|&id| data.event(id).is_some());
        let id = existing.unwrap_or_else(|| data.new_id());
        if existing.is_none() {
            data.events.push(Event {
                id,
                start,
                ..Event::default()
            });
        }
        let opened = if existing.is_some() {
            self.opened
        } else {
            start
        };
        let event = data
            .event_mut(id)
            .expect("the event was just found or made");
        // Changed through one occurrence, the whole series moves by what that one moved.
        let from = event.start;
        event.start = from.add_minutes(opened.minutes_until(start));
        if self.all_day {
            event.start = event.start.date.midnight();
        }
        event.end = event.start.add_minutes(length);
        let days = event.start.date.to_days() - from.date.to_days();
        for skipped in &mut event.skipped {
            *skipped = skipped.add_days(days);
        }
        event.title = title.to_string();
        event.location = self.location.text().trim().to_string();
        event.notes = self.notes.text().trim().to_string();
        event.all_day = self.all_day;
        event.calendar = self.calendar;
        if event.repeat.unit != self.repeat {
            event.repeat = Repeat::every(self.repeat);
        }
        if !event.repeat.repeats() {
            event.skipped.clear();
        }
        match self.alert {
            Some(minutes) => match event.reminders.first_mut() {
                Some(first) => *first = minutes,
                None => event.reminders.push(minutes),
            },
            None => event.reminders.clear(),
        }
        id
    }

    /// Takes the event out of `data`: all of it, or only the occurrence the editor was opened
    /// on. Returns whether anything changed.
    pub(super) fn delete(&self, data: &mut CalendarData, scope: DeleteScope) -> bool {
        let Some(id) = self.id else {
            return false;
        };
        match scope {
            DeleteScope::All => {
                let before = data.events.len();
                data.events.retain(|event| event.id != id);
                data.events.len() != before
            }
            DeleteScope::OnlyThis => {
                let day = self.opened.date;
                match data.event_mut(id) {
                    Some(event) if !event.skipped.contains(&day) => {
                        event.skipped.push(day);
                        true
                    }
                    _ => false,
                }
            }
        }
    }

    /// The day the event (as edited) starts on: where the calendar goes after a save.
    pub(super) fn start_day(&self) -> Date {
        self.start.date
    }
}

/// The full hour after `now`, for a new event made today; nine o'clock on any other day.
pub(super) fn default_start(day: Date, today: Date, now: TimeOfDay) -> DateTime {
    if day == today {
        day.at((now.hour + 1).min(23), 0)
    } else {
        day.at(9, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::calendar::occurrences;

    #[derive(Default)]
    struct NoClipboard;

    impl Clipboard for NoClipboard {
        fn text(&mut self) -> Option<String> {
            None
        }

        fn set_text(&mut self, _: &str) {}
    }

    const NONE: WinModifiers = WinModifiers {
        ctrl: false,
        shift: false,
        alt: false,
    };
    const SHIFT: WinModifiers = WinModifiers {
        ctrl: false,
        shift: true,
        alt: false,
    };
    const DAY: Date = Date::new(2026, 12, 7);

    fn data() -> CalendarData {
        let mut data = CalendarData::default();
        data.ensure_calendars(&[("Pessoal", 0xFF_0A84FF), ("Trabalho", 0xFF_AF52DE)]);
        data
    }

    fn press(editor: &mut Editor, key: u16) -> EditorOutcome {
        editor.key(key, NONE, &mut NoClipboard)
    }

    fn type_text(editor: &mut Editor, text: &str) {
        for ch in text.chars() {
            editor.char(ch);
        }
    }

    #[test]
    fn a_new_event_is_typed_and_saved_with_enter() {
        let mut data = data();
        let mut editor = Editor::new_event(&data, DAY.at(14, 0), Language::PtBr, true);
        assert_eq!(editor.focus, EditorField::Title);
        assert_eq!(editor.start_date.text(), "07/12/2026");
        assert_eq!(
            (editor.start_time.text(), editor.end_time.text()),
            ("14:00", "15:00")
        );
        type_text(&mut editor, "Dentista");
        assert_eq!(press(&mut editor, vk::ENTER), EditorOutcome::Save);
        let id = editor.apply(&mut data, "Novo evento");
        let event = data.event(id).unwrap();
        assert_eq!(event.title, "Dentista");
        assert_eq!((event.start, event.end), (DAY.at(14, 0), DAY.at(15, 0)));
        assert_eq!(event.reminders, [15]);
        assert_eq!(event.calendar, data.calendars[0].id);
        // An empty title takes the stand-in name.
        let untitled = Editor::new_event(&data, DAY.at(9, 0), Language::PtBr, true);
        let id = untitled.apply(&mut data, "Novo evento");
        assert_eq!(data.event(id).unwrap().title, "Novo evento");
        assert_eq!(data.events.len(), 2);
    }

    #[test]
    fn typed_dates_and_times_are_taken_on_leaving_the_field() {
        let data = data();
        let mut editor = Editor::new_event(&data, DAY.at(14, 0), Language::PtBr, true);
        editor.focus_on(EditorField::StartTime);
        type_text(&mut editor, "930");
        press(&mut editor, vk::TAB);
        // The start moved and the hour-long event moved with it.
        assert_eq!((editor.start, editor.end), (DAY.at(9, 30), DAY.at(10, 30)));
        assert_eq!(editor.focus, EditorField::EndDate);
        type_text(&mut editor, "9/12");
        press(&mut editor, vk::TAB);
        assert_eq!(editor.end, Date::new(2026, 12, 9).at(10, 30));
        assert_eq!(editor.focus, EditorField::EndTime);
        // Nonsense goes back to what the field held.
        type_text(&mut editor, "cedo");
        editor.key(vk::TAB, SHIFT, &mut NoClipboard);
        assert_eq!(editor.end_time.text(), "10:30");
        // An end before the start becomes an hour after it.
        type_text(&mut editor, "1/12");
        press(&mut editor, vk::TAB);
        assert_eq!(editor.end, DAY.at(10, 30));
    }

    #[test]
    fn arrows_step_dates_by_a_day_and_times_by_a_quarter() {
        let data = data();
        let mut editor = Editor::new_event(&data, DAY.at(23, 30), Language::EnUs, false);
        assert_eq!(editor.start_date.text(), "12/07/2026");
        assert_eq!(editor.start_time.text(), "11:30 PM");
        editor.focus_on(EditorField::StartTime);
        press(&mut editor, vk::UP);
        press(&mut editor, vk::UP);
        // Past midnight the date follows.
        assert_eq!(editor.start, Date::new(2026, 12, 8).midnight());
        assert_eq!(editor.end, Date::new(2026, 12, 8).at(1, 0));
        editor.focus_on(EditorField::EndDate);
        press(&mut editor, vk::DOWN);
        // The end cannot go before the start.
        assert_eq!(editor.end, Date::new(2026, 12, 8).at(1, 0));
        press(&mut editor, vk::UP);
        assert_eq!(editor.end, Date::new(2026, 12, 9).at(1, 0));
    }

    #[test]
    fn the_focus_walks_only_the_fields_on_show() {
        let data = data();
        let mut editor = Editor::new_event(&data, DAY.at(9, 0), Language::PtBr, true);
        assert!(!editor.fields().contains(&EditorField::Delete));
        editor.focus_on(EditorField::AllDay);
        assert_eq!(press(&mut editor, vk::SPACE), EditorOutcome::Redraw);
        assert!(editor.all_day);
        let fields = editor.fields();
        assert!(
            !fields.contains(&EditorField::StartTime) && !fields.contains(&EditorField::EndTime)
        );
        press(&mut editor, vk::TAB);
        assert_eq!(editor.focus, EditorField::StartDate);
        press(&mut editor, vk::TAB);
        assert_eq!(editor.focus, EditorField::EndDate);
        editor.key(vk::TAB, SHIFT, &mut NoClipboard);
        editor.key(vk::TAB, SHIFT, &mut NoClipboard);
        editor.key(vk::TAB, SHIFT, &mut NoClipboard);
        assert_eq!(editor.focus, EditorField::Title);
        editor.key(vk::TAB, SHIFT, &mut NoClipboard);
        assert_eq!(editor.focus, EditorField::Save);
    }

    #[test]
    fn choosers_go_round_with_the_arrows() {
        let data = data();
        let mut editor = Editor::new_event(&data, DAY.at(9, 0), Language::PtBr, true);
        editor.focus_on(EditorField::Repeat);
        press(&mut editor, vk::RIGHT);
        press(&mut editor, vk::RIGHT);
        assert_eq!(editor.repeat, RepeatUnit::Week);
        press(&mut editor, vk::LEFT);
        press(&mut editor, vk::LEFT);
        press(&mut editor, vk::LEFT);
        assert_eq!(editor.repeat, RepeatUnit::Year);
        editor.focus_on(EditorField::Alert);
        press(&mut editor, vk::LEFT);
        press(&mut editor, vk::LEFT);
        press(&mut editor, vk::LEFT);
        assert_eq!(editor.alert, None);
        editor.focus_on(EditorField::Calendar);
        press(&mut editor, vk::RIGHT);
        assert_eq!(editor.calendar, data.calendars[1].id);
        press(&mut editor, vk::RIGHT);
        assert_eq!(editor.calendar, data.calendars[0].id);
    }

    #[test]
    fn an_all_day_event_is_stored_from_midnight_to_the_midnight_after_its_last_day() {
        let mut data = data();
        let mut editor = Editor::new_event(&data, DAY.at(9, 0), Language::PtBr, true);
        editor.set_all_day(true);
        editor.focus_on(EditorField::EndDate);
        press(&mut editor, vk::UP);
        press(&mut editor, vk::UP);
        let id = editor.apply(&mut data, "Viagem");
        let event = data.event(id).unwrap().clone();
        assert!(event.all_day);
        assert_eq!(event.start, DAY.midnight());
        assert_eq!(event.end, Date::new(2026, 12, 10).midnight());
        // Opened again it shows its last day, not the midnight after.
        let again = Editor::for_event(&data, &event, event.start, Language::PtBr, true);
        assert_eq!(again.end_date.text(), "09/12/2026");
        let mut same = data.clone();
        again.apply(&mut same, "Viagem");
        assert_eq!(same.event(id), data.event(id));
    }

    #[test]
    fn a_repeating_event_changed_on_one_day_moves_the_whole_series() {
        let mut data = data();
        let id = data.new_id();
        data.events.push(Event {
            id,
            calendar: data.calendars[0].id,
            title: "Aula".into(),
            start: DAY.at(19, 0),
            end: DAY.at(20, 0),
            repeat: Repeat::every(RepeatUnit::Week),
            skipped: vec![Date::new(2026, 12, 28)],
            ..Event::default()
        });
        // Opened on the third week and moved to the day after, half an hour later.
        let third = Date::new(2026, 12, 21).at(19, 0);
        let event = data.event(id).unwrap().clone();
        let mut editor = Editor::for_event(&data, &event, third, Language::PtBr, true);
        assert_eq!(editor.start_date.text(), "21/12/2026");
        editor.focus_on(EditorField::StartDate);
        press(&mut editor, vk::UP);
        editor.focus_on(EditorField::StartTime);
        press(&mut editor, vk::UP);
        press(&mut editor, vk::UP);
        editor.apply(&mut data, "");
        let event = data.event(id).unwrap();
        assert_eq!(
            (event.start, event.end),
            (
                Date::new(2026, 12, 8).at(19, 30),
                Date::new(2026, 12, 8).at(20, 30)
            )
        );
        assert_eq!(event.skipped, [Date::new(2026, 12, 29)]);
        assert_eq!(event.title, "Aula");
    }

    #[test]
    fn deleting_a_repeating_event_asks_which_occurrences() {
        let mut data = data();
        let id = data.new_id();
        data.events.push(Event {
            id,
            title: "Aula".into(),
            start: DAY.at(19, 0),
            end: DAY.at(20, 0),
            repeat: Repeat::every(RepeatUnit::Week),
            ..Event::default()
        });
        let second = Date::new(2026, 12, 14).at(19, 0);
        let event = data.event(id).unwrap().clone();
        let mut editor = Editor::for_event(&data, &event, second, Language::PtBr, true);
        assert_eq!(editor.activate(EditorField::Delete), EditorOutcome::Redraw);
        assert!(editor.confirm_delete);
        assert_eq!(
            editor.fields(),
            [
                EditorField::Cancel,
                EditorField::DeleteThis,
                EditorField::DeleteAll
            ]
        );
        // Escape answers "neither"; Enter on the question's default takes only this one.
        assert_eq!(press(&mut editor, vk::ESCAPE), EditorOutcome::Redraw);
        assert!(!editor.confirm_delete);
        editor.activate(EditorField::Delete);
        assert_eq!(
            press(&mut editor, vk::ENTER),
            EditorOutcome::Delete(DeleteScope::OnlyThis)
        );
        assert!(editor.delete(&mut data, DeleteScope::OnlyThis));
        let month = occurrences(
            data.event(id).unwrap(),
            DAY.midnight(),
            Date::new(2026, 12, 31).midnight(),
        );
        let days: Vec<u8> = month.iter().map(|o| o.start.date.day).collect();
        assert_eq!(days, [7, 21, 28]);
        assert!(editor.delete(&mut data, DeleteScope::All));
        assert!(data.events.is_empty());
        // One that does not repeat goes at once.
        let single = Editor::new_event(&data, DAY.at(9, 0), Language::PtBr, true);
        let id = single.apply(&mut data, "Único");
        let event = data.event(id).unwrap().clone();
        let mut editor = Editor::for_event(&data, &event, event.start, Language::PtBr, true);
        assert_eq!(
            editor.activate(EditorField::Delete),
            EditorOutcome::Delete(DeleteScope::All)
        );
    }

    #[test]
    fn a_new_event_starts_on_the_next_full_hour_today_and_at_nine_otherwise() {
        let now = TimeOfDay::new(14, 20);
        assert_eq!(default_start(DAY, DAY, now), DAY.at(15, 0));
        assert_eq!(
            default_start(DAY.add_days(1), DAY, now),
            DAY.add_days(1).at(9, 0)
        );
        assert_eq!(
            default_start(DAY, DAY, TimeOfDay::new(23, 10)),
            DAY.at(23, 0)
        );
    }
}
