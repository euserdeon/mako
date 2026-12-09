//! Platform-agnostic single-line text field: caret, keyboard & pointer selection, word motion,
//! and clipboard trait (zero Win32 dependencies, zero idle cost).

use crate::canvas::Canvas;
use crate::geom::RectF;
use crate::text::{FontFace, TextEngine};
use crate::widgets::state::{Key, Modifiers};

/// Where copied text goes and pasted text comes from.
pub trait Clipboard {
    fn text(&mut self) -> Option<String>;
    fn set_text(&mut self, text: &str);
}

/// What a key or character did to the field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldEvent {
    /// Not the field's: the app handles it (Enter, Escape, Tab, its own shortcuts).
    Ignored,
    /// The field's, with nothing to redraw (Left at the start, a copy).
    Kept,
    /// The caret or the selection moved.
    Moved,
    /// The text changed.
    Edited,
}

/// How a field's text is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FieldStyle {
    pub face: FontFace,
    pub size_px: f32,
    pub text: u32,
    pub placeholder: u32,
    pub selection: u32,
    pub caret: u32,
}

/// The text engine's inset of editable text from its rectangle, in pixels.
const TEXT_INSET: f32 = 4.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Space,
    Word,
    Other,
}

fn class_of(ch: char) -> CharClass {
    if ch.is_whitespace() {
        CharClass::Space
    } else if ch.is_alphanumeric() || ch == '_' {
        CharClass::Word
    } else {
        CharClass::Other
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextField {
    text: String,
    cursor: usize,
    anchor: usize,
    max_chars: usize,
}

impl TextField {
    pub fn new(text: &str, max_chars: usize) -> Self {
        let mut field = Self {
            max_chars,
            ..Self::default()
        };
        field.set_text(text);
        field
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn set_text(&mut self, text: &str) {
        self.text = clean(text).collect();
        if self.max_chars > 0 {
            self.text = self.text.chars().take(self.max_chars).collect();
        }
        self.cursor = self.len();
        self.anchor = self.cursor;
    }

    pub fn len(&self) -> usize {
        self.text.chars().count()
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn selection(&self) -> Option<(usize, usize)> {
        (self.cursor != self.anchor)
            .then(|| (self.cursor.min(self.anchor), self.cursor.max(self.anchor)))
    }

    pub fn selected_text(&self) -> &str {
        self.selection().map_or("", |(from, to)| {
            &self.text[self.byte_at(from)..self.byte_at(to)]
        })
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.len();
    }

    pub fn select_range(&mut self, from: usize, to: usize) {
        let len = self.len();
        self.anchor = from.min(len);
        self.cursor = to.min(len);
    }

    fn byte_at(&self, index: usize) -> usize {
        self.text
            .char_indices()
            .nth(index)
            .map_or(self.text.len(), |(byte, _)| byte)
    }

    pub fn move_to(&mut self, index: usize, extend: bool) -> bool {
        let before = (self.cursor, self.anchor);
        self.cursor = index.min(self.len());
        if !extend {
            self.anchor = self.cursor;
        }
        (self.cursor, self.anchor) != before
    }

    fn word_before(&self, index: usize) -> usize {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = index.min(chars.len());
        while i > 0 && class_of(chars[i - 1]) == CharClass::Space {
            i -= 1;
        }
        if i > 0 {
            let class = class_of(chars[i - 1]);
            while i > 0 && class_of(chars[i - 1]) == class {
                i -= 1;
            }
        }
        i
    }

    fn word_after(&self, index: usize) -> usize {
        let chars: Vec<char> = self.text.chars().collect();
        let mut i = index.min(chars.len());
        while i < chars.len() && class_of(chars[i]) == CharClass::Space {
            i += 1;
        }
        if i < chars.len() {
            let class = class_of(chars[i]);
            while i < chars.len() && class_of(chars[i]) == class {
                i += 1;
            }
        }
        i
    }

    pub fn select_word(&mut self, index: usize) {
        let chars: Vec<char> = self.text.chars().collect();
        if chars.is_empty() {
            return;
        }
        let at = index.min(chars.len() - 1);
        let class = class_of(chars[at]);
        let (mut from, mut to) = (at, at + 1);
        while from > 0 && class_of(chars[from - 1]) == class {
            from -= 1;
        }
        while to < chars.len() && class_of(chars[to]) == class {
            to += 1;
        }
        self.anchor = from;
        self.cursor = to;
    }

    fn remove(&mut self, from: usize, to: usize) -> bool {
        if from >= to {
            return false;
        }
        let (start, end) = (self.byte_at(from), self.byte_at(to));
        self.text.replace_range(start..end, "");
        self.cursor = from;
        self.anchor = from;
        true
    }

    fn remove_selection(&mut self) -> bool {
        self.selection()
            .is_some_and(|(from, to)| self.remove(from, to))
    }

    pub fn insert(&mut self, text: &str) -> bool {
        let mut changed = self.remove_selection();
        let room = match self.max_chars {
            0 => usize::MAX,
            max => max.saturating_sub(self.len()),
        };
        let typed: String = clean(text).take(room).collect();
        if !typed.is_empty() {
            let at = self.byte_at(self.cursor);
            self.text.insert_str(at, &typed);
            self.cursor += typed.chars().count();
            self.anchor = self.cursor;
            changed = true;
        }
        changed
    }

    pub fn delete_back(&mut self, word: bool) -> bool {
        if self.remove_selection() {
            return true;
        }
        let from = if word {
            self.word_before(self.cursor)
        } else {
            self.cursor.saturating_sub(1)
        };
        self.remove(from, self.cursor)
    }

    pub fn delete_forward(&mut self, word: bool) -> bool {
        if self.remove_selection() {
            return true;
        }
        let to = if word {
            self.word_after(self.cursor)
        } else {
            (self.cursor + 1).min(self.len())
        };
        self.remove(self.cursor, to)
    }

    fn step(&mut self, forward: bool, extend: bool, word: bool) -> bool {
        if !extend && let Some((from, to)) = self.selection() {
            return self.move_to(if forward { to } else { from }, false);
        }
        let target = match (forward, word) {
            (true, true) => self.word_after(self.cursor),
            (true, false) => self.cursor + 1,
            (false, true) => self.word_before(self.cursor),
            (false, false) => self.cursor.saturating_sub(1),
        };
        self.move_to(target, extend)
    }

    /// Processes a platform-agnostic key press while focused.
    pub fn key(
        &mut self,
        key: Key,
        mods: Modifiers,
        clipboard: &mut dyn Clipboard,
    ) -> FieldEvent {
        if mods.alt {
            return FieldEvent::Ignored;
        }
        let moved = |moved: bool| {
            if moved {
                FieldEvent::Moved
            } else {
                FieldEvent::Kept
            }
        };
        let edited = |edited: bool| {
            if edited {
                FieldEvent::Edited
            } else {
                FieldEvent::Kept
            }
        };
        match key {
            Key::Left => moved(self.step(false, mods.shift, mods.ctrl)),
            Key::Right => moved(self.step(true, mods.shift, mods.ctrl)),
            Key::Home => moved(self.move_to(0, mods.shift)),
            Key::End => moved(self.move_to(usize::MAX, mods.shift)),
            Key::Backspace => edited(self.delete_back(mods.ctrl)),
            Key::Delete => edited(self.delete_forward(mods.ctrl)),
            Key::A if mods.ctrl => {
                let before = (self.cursor, self.anchor);
                self.select_all();
                moved((self.cursor, self.anchor) != before)
            }
            Key::C if mods.ctrl => {
                if self.selection().is_some() {
                    clipboard.set_text(self.selected_text());
                }
                FieldEvent::Kept
            }
            Key::X if mods.ctrl => {
                if self.selection().is_some() {
                    clipboard.set_text(self.selected_text());
                }
                edited(self.remove_selection())
            }
            Key::V if mods.ctrl => {
                let pasted = clipboard.text().unwrap_or_default();
                edited(self.insert(&pasted))
            }
            _ => FieldEvent::Ignored,
        }
    }

    pub fn char(&mut self, ch: char) -> FieldEvent {
        if ch.is_control() {
            return FieldEvent::Ignored;
        }
        if self.insert(ch.encode_utf8(&mut [0; 4])) {
            FieldEvent::Edited
        } else {
            FieldEvent::Kept
        }
    }

    fn boundaries(&self, engine: &mut TextEngine, style: &FieldStyle) -> Vec<f32> {
        let mut edges = Vec::with_capacity(self.len() + 1);
        let mut x = 0.0;
        edges.push(x);
        for ch in self.text.chars() {
            x += engine.measure_width(ch.encode_utf8(&mut [0; 4]), style.face, style.size_px);
            edges.push(x);
        }
        edges
    }

    pub fn index_at(
        &self,
        engine: &mut TextEngine,
        rect: RectF,
        x: f32,
        style: &FieldStyle,
    ) -> usize {
        let edges = self.boundaries(engine, style);
        let caret = edges[self.cursor.min(edges.len() - 1)];
        let scroll = (caret - (rect.width - TEXT_INSET * 2.0)).max(0.0);
        let local = x - (rect.x + TEXT_INSET - scroll);
        edges
            .iter()
            .enumerate()
            .min_by(|a, b| (a.1 - local).abs().total_cmp(&(b.1 - local).abs()))
            .map_or(0, |(index, _)| index)
    }

    pub fn draw(
        &self,
        engine: &mut TextEngine,
        canvas: &mut Canvas<'_>,
        rect: RectF,
        style: &FieldStyle,
        focused: bool,
        placeholder: &str,
    ) {
        let inner = RectF::new(
            rect.x + TEXT_INSET,
            rect.y,
            (rect.width - TEXT_INSET * 2.0).max(0.0),
            rect.height,
        );
        if self.text.is_empty() {
            engine.draw_text_in_rect(
                canvas,
                placeholder,
                inner,
                style.face,
                style.size_px,
                style.placeholder,
            );
        }
        if focused {
            engine.draw_editable_text(
                canvas,
                &self.text,
                rect,
                style.face,
                style.size_px,
                style.text,
                self.selection(),
                style.selection,
                self.cursor,
                style.caret,
            );
        } else {
            engine.draw_text_in_rect(
                canvas,
                &self.text,
                inner,
                style.face,
                style.size_px,
                style.text,
            );
        }
    }
}

fn clean(text: &str) -> impl Iterator<Item = char> + '_ {
    text.chars()
        .filter(|&ch| ch != '\r')
        .map(|ch| if matches!(ch, '\n' | '\t') { ' ' } else { ch })
        .filter(|ch| !ch.is_control())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct FakeClipboard(Option<String>);

    impl Clipboard for FakeClipboard {
        fn text(&mut self) -> Option<String> {
            self.0.clone()
        }

        fn set_text(&mut self, text: &str) {
            self.0 = Some(text.to_string());
        }
    }

    const NONE: Modifiers = Modifiers {
        ctrl: false,
        shift: false,
        alt: false,
    };
    const SHIFT: Modifiers = Modifiers {
        ctrl: false,
        shift: true,
        alt: false,
    };
    const CTRL: Modifiers = Modifiers {
        ctrl: true,
        shift: false,
        alt: false,
    };
    const CTRL_SHIFT: Modifiers = Modifiers {
        ctrl: true,
        shift: true,
        alt: false,
    };

    fn press(field: &mut TextField, key: Key, mods: Modifiers) -> FieldEvent {
        field.key(key, mods, &mut FakeClipboard::default())
    }

    #[test]
    fn typing_goes_in_at_the_caret_and_over_the_selection() {
        let mut field = TextField::new("", 0);
        for ch in "Reunião".chars() {
            assert_eq!(field.char(ch), FieldEvent::Edited);
        }
        assert_eq!(field.text(), "Reunião");
        assert_eq!(field.cursor(), 7);
        press(&mut field, Key::Home, NONE);
        field.char('A');
        assert_eq!(field.text(), "AReunião");
        field.select_all();
        field.char('x');
        assert_eq!(field.text(), "x");
        assert_eq!(field.selection(), None);
    }

    #[test]
    fn arrows_word_motion_and_clipboard_work() {
        let mut clipboard = FakeClipboard::default();
        let mut field = TextField::new("almoço com a Ana", 0);
        press(&mut field, Key::Home, SHIFT);
        assert_eq!(field.selected_text(), "almoço com a Ana");
        field.set_text("abcd");
        press(&mut field, Key::Left, SHIFT);
        assert_eq!(field.selected_text(), "d");
        press(&mut field, Key::Home, NONE);
        field.set_text("almoço com a Ana");
        press(&mut field, Key::Left, CTRL);
        assert_eq!(field.cursor(), 13);
        press(&mut field, Key::Home, NONE);
        press(&mut field, Key::Right, CTRL_SHIFT);
        assert_eq!(field.selected_text(), "almoço");
        field.key(Key::C, CTRL, &mut clipboard);
        assert_eq!(clipboard.0.as_deref(), Some("almoço"));
        field.key(Key::X, CTRL, &mut clipboard);
        assert_eq!(field.text(), " com a Ana");
        field.key(Key::V, CTRL, &mut clipboard);
        assert_eq!(field.text(), "almoço com a Ana");
    }

    #[test]
    fn double_click_selects_word_and_limit_holds() {
        let mut field = TextField::new("Ligar para o João", 0);
        field.select_word(7);
        assert_eq!(field.selected_text(), "para");

        let mut bounded = TextField::new("abcdefgh", 5);
        assert_eq!(bounded.text(), "abcde");
        assert_eq!(bounded.char('x'), FieldEvent::Kept);
    }
}
