//! What is written straight on a widget: a note, and the lines of a to-do list. It is kept as it is
//! written, and drawn as the rest of the widget is.

use std::ops::Range;
use std::time::{Duration, Instant};

use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::text::FontFace;
use mako_ui::widgets::text_field::{Clipboard, FieldEvent, FieldStyle, TextField};
use shell_core::sonari::start::{Todo, WidgetId, WidgetKind};

use super::{Item, Panel, Part, View};
use crate::app_kit::clipboard::SystemClipboard;
use crate::app_kit::input::{to_ui_key, to_ui_modifiers};
use crate::app_window::{MakoAppWindow, WinModifiers, vk};
use crate::sonari::pages::PageHit;
use crate::sonari::scene::Scene;
use crate::sonari::{SonariApp, Surface};

/// Of a note: how tall a line is, the size of its words and the room round them, in DIPs.
pub(super) const NOTE_LINE: f32 = 20.0;
pub(super) const NOTE_SIZE: f32 = 14.0;
const NOTE_PAD: f32 = 16.0;
/// How long a note and a line of a list may be.
const LONGEST_NOTE: usize = 20_000;
const LONGEST_TODO: usize = 400;
/// How often what is being written is kept on disk.
const KEEP_EVERY: Duration = Duration::from_secs(5);
/// How many steps back a note goes.
const MOST_STEPS: usize = 100;

/// A text of several lines, being written.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Pad {
    text: String,
    /// Where the caret is and where the words chosen begin, in bytes.
    caret: usize,
    anchor: usize,
    before: Vec<(String, usize)>,
    after: Vec<(String, usize)>,
    /// The last change was a letter: the next is of the same step.
    lettering: bool,
}

impl Pad {
    pub(super) fn new(text: &str) -> Self {
        Self { text: text.to_string(), caret: text.len(), anchor: text.len(), ..Self::default() }
    }

    fn chosen(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    fn go(&mut self, to: usize, extend: bool) {
        self.caret = to.min(self.text.len());
        if !extend {
            self.anchor = self.caret;
        }
        self.lettering = false;
    }

    /// Puts `with` in place of the words chosen, or at the caret.
    fn put(&mut self, with: &str, letter: bool) {
        let gone = self.chosen();
        let room = LONGEST_NOTE.saturating_sub(self.text.len() - gone.len());
        let mut end = with.len().min(room);
        while !with.is_char_boundary(end) {
            end -= 1;
        }
        let with = &with[..end];
        if with.is_empty() && gone.is_empty() {
            return;
        }
        if !(letter && self.lettering && gone.is_empty()) {
            self.before.push((self.text.clone(), self.caret));
            if self.before.len() > MOST_STEPS {
                self.before.remove(0);
            }
        }
        self.after.clear();
        self.lettering = letter;
        self.text.replace_range(gone.clone(), with);
        self.caret = gone.start + with.len();
        self.anchor = self.caret;
    }

    fn undo(&mut self, back: bool) {
        let (from, to) = if back { (&mut self.before, &mut self.after) } else { (&mut self.after, &mut self.before) };
        if let Some((text, caret)) = from.pop() {
            to.push((std::mem::replace(&mut self.text, text), self.caret));
            self.go(caret, false);
        }
    }

    /// The letter before or after `at`; or the word's edge.
    fn next(&self, at: usize, forward: bool, word: bool) -> usize {
        let blank = |c: char| !c.is_alphanumeric();
        if forward {
            let rest = &self.text[at..];
            if !word {
                return at + rest.chars().next().map_or(0, char::len_utf8);
            }
            let past = rest.find(blank).unwrap_or(rest.len());
            at + rest[past..].find(|c| !blank(c)).map_or(rest.len(), |n| past + n)
        } else {
            let rest = &self.text[..at];
            if !word {
                return at - rest.chars().next_back().map_or(0, char::len_utf8);
            }
            let trimmed = rest.trim_end_matches(blank);
            trimmed.rfind(blank).map_or(0, |n| n + trimmed[n..].chars().next().map_or(1, char::len_utf8))
        }
    }

    /// The word round `at`.
    fn word_at(&self, at: usize) -> Range<usize> {
        let blank = |c: char| !c.is_alphanumeric();
        let start = self.text[..at].rfind(blank).map_or(0, |n| n + self.text[n..].chars().next().map_or(1, char::len_utf8));
        let end = self.text[at..].find(blank).map_or(self.text.len(), |n| at + n);
        start..end
    }
}

/// `text` in rows no wider than `width`, as `measure` says, broken at spaces where there are any;
/// each is a part of it, without the end of its line.
pub(super) fn rows_of(text: &str, width: f32, measure: &mut dyn FnMut(&str) -> f32) -> Vec<Range<usize>> {
    let mut rows = Vec::new();
    let mut at = 0;
    for line in text.split('\n') {
        let (mut from, mut to) = (at, at);
        for word in line.split_inclusive(' ') {
            let end = to + word.len();
            if measure(text[from..end].trim_end()) <= width {
                to = end;
                continue;
            }
            if to > from {
                rows.push(from..to);
                from = to;
            }
            // A word wider than the whole row is cut where it must.
            for c in word.chars() {
                let end = to + c.len_utf8();
                if to > from && measure(text[from..end].trim_end()) > width {
                    rows.push(from..to);
                    from = to;
                }
                to = end;
            }
        }
        rows.push(from..to);
        at += line.len() + 1;
    }
    rows
}

/// The row `caret` is on: the later one, at the edge of two.
pub(super) fn row_at(rows: &[Range<usize>], caret: usize) -> usize {
    rows.iter().rposition(|row| row.start <= caret).unwrap_or(0)
}

/// Where the words of a note on a widget at `rect` go, and how many rows are seen.
pub(super) fn note_room(rect: RectF, s: f32) -> (RectF, usize) {
    let by = (NOTE_PAD * s).round();
    let inside = RectF::new(rect.x + by, rect.y + by, (rect.width - by * 2.0).max(1.0), (rect.height - by * 2.0).max(1.0));
    (inside, ((inside.height / (NOTE_LINE * s)) as usize).max(1))
}

/// The first of `count` rows seen, scrolled by so many DIPs.
pub(super) fn first_row(scroll: f32, count: usize, seen: usize) -> usize {
    ((scroll / NOTE_LINE).round() as usize).min(count.saturating_sub(seen))
}

/// The first row of a note is its name, as in Notes, when there is more under it.
pub(super) fn note_face(text: &str, row: &Range<usize>) -> FontFace {
    match text.find('\n') {
        Some(end) if row.start <= end => FontFace::Semibold,
        _ => FontFace::Regular,
    }
}

impl Scene {
    pub(super) fn note_rows(&mut self, text: &str, width: f32, s: f32) -> Vec<Range<usize>> {
        let size = (NOTE_SIZE * s).round();
        // The widest of its two faces: the rows are the same whichever is its name.
        rows_of(text, width, &mut |part| self.text.measure_width(part, FontFace::Semibold, size))
    }

    /// Which letter of `text`, on the rows of a note, is at a point of its room.
    fn letter_at(&mut self, text: &str, rows: &[Range<usize>], first: usize, inside: RectF, (x, y): (f32, f32), s: f32) -> usize {
        let line = NOTE_LINE * s;
        let n = (first as f32 + ((y - inside.y) / line).floor()).clamp(0.0, rows.len().saturating_sub(1) as f32) as usize;
        self.letter_on(text, &rows[n], x - inside.x, s)
    }

    /// Which letter of `row` is `x` pixels from its beginning.
    fn letter_on(&mut self, text: &str, row: &Range<usize>, x: f32, s: f32) -> usize {
        let (face, size) = (note_face(text, row), (NOTE_SIZE * s).round());
        let words = &text[row.clone()];
        let mut best = (x.abs(), row.start);
        for (n, c) in words.char_indices() {
            let end = n + c.len_utf8();
            let far = (self.text.measure_width(&words[..end], face, size) - x).abs();
            if far < best.0 {
                best = (far, row.start + end);
            }
        }
        // At the end of a row that goes on, the caret stays on it.
        if best.1 == row.end && words.ends_with(' ') { row.end - 1 } else { best.1 }
    }
}

/// Which line of a to-do list is written, and what of a note.
#[derive(Clone, Debug, PartialEq)]
enum Text {
    Note(Pad),
    /// The `n`th line, or a new one after the last.
    Todo(usize, TextField),
}

/// Something being written on a widget.
pub(in crate::sonari) struct Writing {
    pub id: WidgetId,
    text: Text,
    /// The pointer chooses words.
    pub choosing: bool,
    kept: Instant,
}

impl Writing {
    /// What a note's widget is told of it: the caret and where the words chosen begin.
    pub(super) fn note(&self, id: WidgetId) -> Option<(usize, usize)> {
        match &self.text {
            Text::Note(pad) if self.id == id => Some((pad.caret, pad.anchor)),
            _ => None,
        }
    }

    pub(super) fn todo(&self, id: WidgetId) -> Option<(usize, TextField)> {
        match &self.text {
            Text::Todo(n, field) if self.id == id => Some((*n, field.clone())),
            _ => None,
        }
    }
}

/// Where the words of a line of a to-do list go, on its row: a field keeps a room of its own
/// before them.
pub(super) fn todo_words(row: RectF, s: f32) -> RectF {
    RectF::new(row.x + 32.0 * s - 4.0, row.y + 2.0 * s, row.width - 38.0 * s + 8.0, row.height - 4.0 * s)
}

/// How a line of a to-do list is written, of the size and the colour it is read in.
pub(super) fn todo_style(accent: u32, caret: u32, ink: u32, s: f32) -> FieldStyle {
    FieldStyle {
        face: FontFace::Regular,
        size_px: (14.0 * s).round(),
        text: ink,
        placeholder: ink,
        selection: with_alpha(accent, 0.38),
        caret,
    }
}

impl SonariApp {
    fn shown_widget(&self, id: WidgetId) -> Option<(&Item, &Panel)> {
        let (data, geom) = self.surfaces.start.as_ref()?;
        data.items.iter().zip(&geom.panels).find(|(item, _)| item.id == id)
    }

    /// Whether what is under the pointer is written on. Nothing is in a private window, which
    /// would not keep it.
    pub(in crate::sonari) fn is_written(&self, hit: PageHit) -> bool {
        let PageHit::Widget(id, part) = hit else {
            return false;
        };
        if self.private {
            return false;
        }
        matches!(
            (self.shown_widget(id).map(|(item, _)| &item.view), part),
            (Some(View::Note { .. }), Part::Body) | (Some(View::Todos { .. }), Part::Row(_) | Part::Add)
        )
    }

    /// The pointer is pressed on the page: what is under it is begun to be written, or gone on
    /// with. Whether it was something written.
    pub(in crate::sonari) fn write_press(&mut self, window: &MakoAppWindow, (x, y): (f32, f32), hit: Option<PageHit>, extend: bool, double: bool) -> bool {
        let Some(PageHit::Widget(id, part)) = hit.filter(|&hit| self.is_written(hit)) else {
            self.end_writing(window);
            return false;
        };
        let line = match part {
            Part::Row(n) => Some(n),
            Part::Add => self.todos(id).map(|items| items.len()),
            _ => None,
        };
        let on = self.writing.as_ref().is_some_and(|w| w.id == id && line == w.todo(id).map(|(n, _)| n));
        if !on {
            match line {
                Some(n) => self.write_todo(window, id, n),
                None => self.write_note(window, id),
            }
        }
        self.blur_address();
        window.take_keyboard_focus();
        self.write_at(x, y, extend && on);
        if let Some(writing) = &mut self.writing {
            writing.choosing = true;
            match &mut writing.text {
                Text::Note(pad) if double => {
                    let word = pad.word_at(pad.caret);
                    (pad.anchor, pad.caret, writing.choosing) = (word.start, word.end, false);
                }
                Text::Todo(_, field) if double => {
                    field.select_all();
                    writing.choosing = false;
                }
                _ => {}
            }
        }
        self.mark_widgets();
        true
    }

    fn todos(&self, id: WidgetId) -> Option<&Vec<Todo>> {
        match &self.board()?.widget(id)?.kind {
            WidgetKind::Todos { items } => Some(items),
            _ => None,
        }
    }

    /// Begins to write on the note `id`, at its end.
    pub(super) fn write_note(&mut self, window: &MakoAppWindow, id: WidgetId) {
        self.end_writing(window);
        if let Some(WidgetKind::Note { text }) = self.board().and_then(|b| b.widget(id)).map(|w| &w.kind) {
            self.writing = Some(Writing { id, text: Text::Note(Pad::new(text)), choosing: false, kept: Instant::now() });
        }
    }

    /// Begins to write the `n`th line of the list `id`, or a new one.
    fn write_todo(&mut self, window: &MakoAppWindow, id: WidgetId, n: usize) {
        self.end_writing(window);
        if let Some(items) = self.todos(id) {
            let n = n.min(items.len());
            let field = TextField::new(items.get(n).map_or("", |item| item.text.as_str()), LONGEST_TODO);
            self.writing = Some(Writing { id, text: Text::Todo(n, field), choosing: false, kept: Instant::now() });
        }
    }

    /// The pointer goes on choosing words of what is written.
    pub(in crate::sonari) fn write_at(&mut self, x: f32, y: f32, extend: bool) {
        let s = self.scale;
        let Some(id) = self.writing.as_ref().map(|w| w.id) else {
            return;
        };
        // Only how wide the letters are matters here.
        let style = todo_style(0, 0, 0, s);
        let (Some((data, geom)), Some(writing)) = (&self.surfaces.start, &mut self.writing) else {
            return;
        };
        let Some(n) = data.items.iter().position(|i| i.id == id) else {
            return;
        };
        match &mut writing.text {
            Text::Note(pad) => {
                let (inside, seen) = note_room(geom.panels[n].rect, s);
                let rows = self.scene.note_rows(&pad.text, inside.width, s);
                let first = first_row(data.items[n].scroll, rows.len(), seen);
                let to = self.scene.letter_at(&pad.text, &rows, first, inside, (x, y), s);
                pad.go(to, extend);
            }
            Text::Todo(line, field) => {
                let count = if let View::Todos { items, .. } = &data.items[n].view { items.len() } else { 0 };
                let part = if *line < count { Part::Row(*line) } else { Part::Add };
                if let Some(spot) = geom.spots.iter().find(|spot| spot.hit == PageHit::Widget(id, part)) {
                    let at = field.index_at(&mut self.scene.text, todo_words(spot.rect, s), x, &style);
                    field.move_to(at, extend);
                }
            }
        }
        self.see_caret();
        self.mark_widgets();
    }

    pub(in crate::sonari) fn write_choosing(&self) -> bool {
        self.writing.as_ref().is_some_and(|w| w.choosing)
    }

    /// The pointer lets go of the words it chose. Whether it was choosing some.
    pub(in crate::sonari) fn write_release(&mut self) -> bool {
        self.writing.as_mut().is_some_and(|w| std::mem::take(&mut w.choosing))
    }

    /// Scrolls the note being written to where its caret is, and a list to its line.
    fn see_caret(&mut self) {
        let s = self.scale;
        let Some(writing) = &self.writing else {
            return;
        };
        let id = writing.id;
        let Some((item, panel)) = self.shown_widget(id) else {
            return;
        };
        let (scroll, rect, over, tall) = (item.scroll, panel.rect, panel.over / s, panel.inside.height / s);
        let to = match &writing.text {
            Text::Note(pad) => {
                let (inside, seen) = note_room(rect, s);
                let rows = self.scene.note_rows(&pad.text, inside.width, s);
                let (first, at) = (first_row(scroll, rows.len(), seen), row_at(&rows, pad.caret));
                let first = if at < first { at } else { first.max((at + 1).saturating_sub(seen)) };
                first as f32 * NOTE_LINE
            }
            Text::Todo(n, _) => {
                let (top, foot) = (*n as f32 * 32.0, (*n + 1) as f32 * 32.0 + 12.0);
                // A line just added is yet to be laid out.
                scroll.min(top).max(foot - tall).clamp(0.0, over + 32.0)
            }
        };
        if to != scroll {
            self.live.scroll.insert(id, to);
        }
    }

    /// How much more of note `id` there is than is seen, in DIPs.
    pub(super) fn note_over(&mut self, id: WidgetId) -> f32 {
        let s = self.scale;
        let Some((View::Note { text, .. }, rect)) = self.shown_widget(id).map(|(item, panel)| (item.view.clone(), panel.rect)) else {
            return 0.0;
        };
        let (inside, seen) = note_room(rect, s);
        self.scene.note_rows(&text, inside.width, s).len().saturating_sub(seen) as f32 * NOTE_LINE
    }

    /// What is written now is what the widget has.
    fn keep_written(&mut self, window: &MakoAppWindow) {
        let Some((id, text)) = self.writing.as_ref().and_then(|w| match &w.text {
            Text::Note(pad) => Some((w.id, pad.text.clone())),
            Text::Todo(..) => None,
        }) else {
            return self.mark_widgets();
        };
        self.each_pages(|pages| {
            if let Some(WidgetKind::Note { text: kept }) = pages.widget_mut(id).map(|w| &mut w.kind) {
                kept.clone_from(&text);
            }
        });
        self.pages_dirty = true;
        self.see_caret();
        self.mark_widgets();
        if let Some(writing) = self.writing.as_mut().filter(|w| w.kept.elapsed() > KEEP_EVERY) {
            writing.kept = Instant::now();
            self.persist(window);
        }
    }

    /// What is being written is done, and kept.
    pub(in crate::sonari) fn end_writing(&mut self, window: &MakoAppWindow) {
        let Some(writing) = self.writing.take() else {
            return;
        };
        match writing.text {
            Text::Note(_) => {
                if self.pages_dirty {
                    self.persist(window);
                }
            }
            Text::Todo(n, field) => {
                let text = field.text().trim().to_string();
                self.change_widget(window, writing.id, |kind| {
                    if let WidgetKind::Todos { items } = kind {
                        put_todo(items, n, text);
                    }
                });
            }
        }
        self.mark_widgets();
    }

    /// A letter while something is written on a widget. Whether it was for that.
    pub(in crate::sonari) fn write_char(&mut self, window: &MakoAppWindow, ch: char) -> bool {
        if self.field_focused {
            return false;
        }
        let Some(writing) = &mut self.writing else {
            return false;
        };
        match &mut writing.text {
            Text::Note(pad) if !ch.is_control() => pad.put(ch.encode_utf8(&mut [0; 4]), true),
            Text::Note(_) => return true,
            Text::Todo(_, field) => {
                field.char(ch);
            }
        }
        self.keep_written(window);
        true
    }

    /// A key while something is written on a widget. Whether it was for that.
    pub(in crate::sonari) fn write_key(&mut self, window: &MakoAppWindow, key: u16, mods: WinModifiers) -> bool {
        if self.field_focused {
            return false;
        }
        let Some(writing) = &self.writing else {
            return false;
        };
        if key == vk::ESCAPE || (key == vk::TAB && !mods.ctrl) {
            if key == vk::ESCAPE && matches!(writing.text, Text::Todo(..)) {
                // A line goes back to what it was.
                self.writing = None;
                self.mark_widgets();
            }
            self.end_writing(window);
            return true;
        }
        match &writing.text {
            Text::Note(_) => self.note_key(window, key, mods),
            Text::Todo(..) => self.todo_key(window, key, mods),
        }
    }

    fn note_key(&mut self, window: &MakoAppWindow, key: u16, mods: WinModifiers) -> bool {
        let s = self.scale;
        let Some(id) = self.writing.as_ref().map(|w| w.id) else {
            return false;
        };
        let Some(rect) = self.shown_widget(id).map(|(_, panel)| panel.rect) else {
            return false;
        };
        let Some(Writing { text: Text::Note(pad), .. }) = &mut self.writing else {
            return false;
        };
        let (width, seen) = (note_room(rect, s).0.width, note_room(rect, s).1);
        let mut clipboard = SystemClipboard;
        match key {
            vk::LEFT | vk::RIGHT => {
                let on = key == vk::RIGHT;
                let chosen = pad.chosen();
                let to = if !mods.shift && !chosen.is_empty() {
                    if on { chosen.end } else { chosen.start }
                } else {
                    pad.next(pad.caret, on, mods.ctrl)
                };
                pad.go(to, mods.shift);
            }
            vk::UP | vk::DOWN | vk::PAGE_UP | vk::PAGE_DOWN | vk::HOME | vk::END => {
                let rows = self.scene.note_rows(&pad.text, width, s);
                let at = row_at(&rows, pad.caret);
                let row = rows[at].clone();
                let by = if matches!(key, vk::PAGE_UP | vk::PAGE_DOWN) { seen.max(1) } else { 1 };
                let to = match key {
                    vk::HOME => if mods.ctrl { 0 } else { row.start },
                    vk::END if mods.ctrl => pad.text.len(),
                    vk::END => {
                        // The end of a row that goes on is before the space it was broken at.
                        let goes_on = rows.get(at + 1).is_some_and(|next| next.start == row.end);
                        if goes_on && row.end > row.start { pad.next(row.end, false, false) } else { row.end }
                    }
                    vk::UP | vk::PAGE_UP if at == 0 => 0,
                    vk::DOWN | vk::PAGE_DOWN if at + 1 == rows.len() => pad.text.len(),
                    _ => {
                        let size = (NOTE_SIZE * s).round();
                        let x = self.scene.text.measure_width(&pad.text[row.start..pad.caret], note_face(&pad.text, &row), size);
                        let to = if matches!(key, vk::UP | vk::PAGE_UP) { at.saturating_sub(by) } else { (at + by).min(rows.len() - 1) };
                        self.scene.letter_on(&pad.text, &rows[to], x, s)
                    }
                };
                pad.go(to, mods.shift);
            }
            vk::BACKSPACE | vk::DELETE => {
                if pad.chosen().is_empty() {
                    pad.anchor = pad.next(pad.caret, key == vk::DELETE, mods.ctrl);
                }
                pad.put("", false);
            }
            vk::ENTER => pad.put("\n", false),
            0x41 if mods.ctrl => (pad.anchor, pad.caret) = (0, pad.text.len()),
            0x43 | 0x58 if mods.ctrl => {
                let chosen = pad.chosen();
                if !chosen.is_empty() {
                    clipboard.set_text(&pad.text[chosen]);
                    if key == 0x58 {
                        pad.put("", false);
                    }
                }
            }
            0x56 if mods.ctrl => {
                let text = clipboard.text().unwrap_or_default().replace("\r\n", "\n").replace('\r', "\n");
                pad.put(&text, false);
            }
            0x5A | 0x59 if mods.ctrl => pad.undo(key == 0x5A && !mods.shift),
            // A letter comes as one; a command of Sonari's goes on.
            _ => return !mods.ctrl && !mods.alt && !is_function(key),
        }
        self.keep_written(window);
        true
    }

    fn todo_key(&mut self, window: &MakoAppWindow, key: u16, mods: WinModifiers) -> bool {
        let Some(Writing { id, text: Text::Todo(n, field), .. }) = &mut self.writing else {
            return false;
        };
        let (id, n) = (*id, *n);
        match key {
            vk::ENTER | vk::DOWN | vk::UP => {
                let empty = field.text().trim().is_empty();
                let new = self.todos(id).is_some_and(|items| n >= items.len());
                self.end_writing(window);
                let count = self.todos(id).map_or(0, Vec::len);
                match key {
                    vk::UP if n > 0 => self.write_todo(window, id, n - 1),
                    vk::UP => self.write_todo(window, id, 0),
                    // Enter on a new line that has nothing is the end of the list.
                    vk::ENTER if empty && new => {}
                    vk::ENTER => self.write_todo(window, id, count),
                    _ => self.write_todo(window, id, if empty { n } else { n + 1 }),
                }
            }
            vk::BACKSPACE if field.is_empty() && n > 0 => {
                self.end_writing(window);
                self.write_todo(window, id, n - 1);
                if let Some(Writing { text: Text::Todo(_, field), .. }) = &mut self.writing {
                    field.move_to(usize::MAX, false);
                }
            }
            _ => {
                let mut clipboard = SystemClipboard;
                if field.key(to_ui_key(key), to_ui_modifiers(mods), &mut clipboard) == FieldEvent::Ignored {
                    return !mods.ctrl && !mods.alt && !is_function(key);
                }
            }
        }
        self.see_caret();
        self.mark_widgets();
        true
    }

    /// Another page than the Start Page is in front, or the keyboard is in the address field:
    /// nothing of the page is held or written, nor is it arranged once it is not seen.
    pub(in crate::sonari) fn leave_start(&mut self, window: &MakoAppWindow) {
        let seen = self.surface() == Surface::Start;
        if self.writing.is_some() && (!seen || self.field_focused) {
            self.end_writing(window);
        }
        if self.editing.is_some() && !seen {
            self.commit_typing(window);
            self.arrange_lost();
            self.stop_arranging();
        }
    }
}

fn is_function(key: u16) -> bool {
    (0x70..=0x87).contains(&key)
}

/// The `n`th line says `text`; one that says nothing goes.
fn put_todo(items: &mut Vec<Todo>, n: usize, text: String) {
    match (items.get_mut(n), text.is_empty()) {
        (Some(_), true) => {
            items.remove(n);
        }
        (Some(item), false) => item.text = text,
        (None, false) => items.push(Todo { text, done: false }),
        (None, true) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ten pixels a letter.
    fn rows(text: &str, width: f32) -> Vec<&str> {
        rows_of(text, width, &mut |part| part.chars().count() as f32 * 10.0).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn words_go_to_the_next_row_whole_and_nothing_is_lost() {
        assert_eq!(rows("one two three", 80.0), ["one two ", "three"]);
        assert_eq!(rows("one\n\ntwo", 80.0), ["one", "", "two"]);
        assert_eq!(rows("incomprehensible it", 60.0), ["incomp", "rehens", "ible ", "it"]);
        assert_eq!(rows("", 60.0), [""]);
        assert_eq!(rows("a\n", 60.0), ["a", ""]);
        let text = "Água é boa, não é? Sim: muito boa mesmo\ne fria";
        let all = rows_of(text, 90.0, &mut |part| part.chars().count() as f32 * 10.0);
        let joined: String = all.iter().map(|r| &text[r.clone()]).collect();
        assert_eq!(joined, text.replace('\n', ""));
    }

    #[test]
    fn the_caret_is_on_the_row_it_begins() {
        let text = "one two three";
        let rows = rows_of(text, 80.0, &mut |part| part.chars().count() as f32 * 10.0);
        assert_eq!((row_at(&rows, 0), row_at(&rows, 7), row_at(&rows, 8), row_at(&rows, 13)), (0, 0, 1, 1));
        assert_eq!((first_row(0.0, 9, 4), first_row(40.0, 9, 4), first_row(999.0, 9, 4), first_row(40.0, 2, 4)), (0, 2, 5, 0));
    }

    #[test]
    fn a_note_is_written_and_what_was_done_undone() {
        let mut pad = Pad::new("né");
        for c in ["o", "i"] {
            pad.put(c, true);
        }
        pad.put("\n", false);
        pad.put("fim", false);
        assert_eq!((pad.text.as_str(), pad.caret), ("néoi\nfim", 9));
        pad.undo(true);
        pad.undo(true);
        assert_eq!(pad.text, "néoi");
        pad.undo(true);
        assert_eq!(pad.text, "né", "letters one after the other are one step");
        pad.undo(false);
        assert_eq!((pad.text.as_str(), pad.caret), ("néoi", 5));
        // Back over a letter of two bytes, and over a word.
        pad.go(3, false);
        assert_eq!(pad.next(3, false, false), 1);
        let pad = Pad::new("uma, duas três");
        assert_eq!((pad.next(0, true, true), pad.next(15, false, true), pad.next(9, false, true)), (5, 10, 5));
        assert_eq!(pad.word_at(7), 5..9);
    }

    #[test]
    fn what_is_chosen_gives_way_and_a_note_has_an_end() {
        let mut pad = Pad::new("one two");
        (pad.anchor, pad.caret) = (0, 3);
        pad.put("1", true);
        assert_eq!((pad.text.as_str(), pad.caret, pad.anchor), ("1 two", 1, 1));
        let mut long = Pad::new(&"a".repeat(LONGEST_NOTE - 1));
        long.put("éé", false);
        assert_eq!(long.text.len(), LONGEST_NOTE - 1, "no half of a letter");
    }

    #[test]
    fn a_line_with_nothing_goes() {
        let item = |text: &str| Todo { text: text.into(), done: true };
        let mut items = vec![item("a"), item("b")];
        put_todo(&mut items, 0, "c".into());
        put_todo(&mut items, 2, "d".into());
        put_todo(&mut items, 3, String::new());
        assert_eq!(items, [item("c"), item("b"), Todo { text: "d".into(), done: false }]);
        put_todo(&mut items, 1, String::new());
        assert_eq!(items.len(), 2);
    }
}
