//! A single-line text field: caret, selection by keyboard and pointer, word motion and the
//! clipboard. The model holds no window and no clock (the caret does not blink, so a focused
//! field costs nothing while idle); drawing goes through the text engine's editable text.

use finder_render::primitives::Canvas;
use finder_render::text::{FontFace, TextEngine};
use shell_ui::RectF;

use crate::app_window::{WinModifiers, vk};

/// Where copied text goes and pasted text comes from.
pub(crate) trait Clipboard {
    fn text(&mut self) -> Option<String>;
    fn set_text(&mut self, text: &str);
}

/// What a key or character did to the field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FieldEvent {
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
pub(crate) struct FieldStyle {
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
pub(crate) struct TextField {
    text: String,
    /// The caret and the other end of the selection, in characters (equal: no selection).
    cursor: usize,
    anchor: usize,
    /// Longest text the field takes, in characters; 0 is no limit.
    max_chars: usize,
}

impl TextField {
    /// A field holding `text`, the caret after it.
    pub(crate) fn new(text: &str, max_chars: usize) -> Self {
        let mut field = Self {
            max_chars,
            ..Self::default()
        };
        field.set_text(text);
        field
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// Replaces the text and puts the caret after it.
    pub(crate) fn set_text(&mut self, text: &str) {
        self.text = clean(text).collect();
        if self.max_chars > 0 {
            self.text = self.text.chars().take(self.max_chars).collect();
        }
        self.cursor = self.len();
        self.anchor = self.cursor;
    }

    /// Length in characters.
    pub(crate) fn len(&self) -> usize {
        self.text.chars().count()
    }

    #[cfg(test)]
    pub(crate) fn cursor(&self) -> usize {
        self.cursor
    }

    /// The selected range `(from, to)` in characters, when there is one.
    pub(crate) fn selection(&self) -> Option<(usize, usize)> {
        (self.cursor != self.anchor)
            .then(|| (self.cursor.min(self.anchor), self.cursor.max(self.anchor)))
    }

    pub(crate) fn selected_text(&self) -> &str {
        self.selection().map_or("", |(from, to)| {
            &self.text[self.byte_at(from)..self.byte_at(to)]
        })
    }

    pub(crate) fn select_all(&mut self) {
        self.anchor = 0;
        self.cursor = self.len();
    }

    fn byte_at(&self, index: usize) -> usize {
        self.text
            .char_indices()
            .nth(index)
            .map_or(self.text.len(), |(byte, _)| byte)
    }

    /// Moves the caret to `index`; `extend` keeps the selection's other end where it is.
    pub(crate) fn move_to(&mut self, index: usize, extend: bool) -> bool {
        let before = (self.cursor, self.anchor);
        self.cursor = index.min(self.len());
        if !extend {
            self.anchor = self.cursor;
        }
        (self.cursor, self.anchor) != before
    }

    /// Start of the word before `index`.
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

    /// End of the word after `index`.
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

    /// Selects the word (or the run of spaces or punctuation) holding `index`: a double click.
    pub(crate) fn select_word(&mut self, index: usize) {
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

    /// Types `text` over the selection (or at the caret), as far as the limit allows.
    pub(crate) fn insert(&mut self, text: &str) -> bool {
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

    /// Backspace: the selection, else the character (or `word`) before the caret.
    pub(crate) fn delete_back(&mut self, word: bool) -> bool {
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

    /// Delete: the selection, else the character (or `word`) after the caret.
    pub(crate) fn delete_forward(&mut self, word: bool) -> bool {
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
            // An arrow alone drops the selection, landing on its edge.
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

    /// A key press while the field has the focus.
    pub(crate) fn key(
        &mut self,
        key: u16,
        mods: WinModifiers,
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
            vk::LEFT => moved(self.step(false, mods.shift, mods.ctrl)),
            vk::RIGHT => moved(self.step(true, mods.shift, mods.ctrl)),
            vk::HOME => moved(self.move_to(0, mods.shift)),
            vk::END => moved(self.move_to(usize::MAX, mods.shift)),
            vk::BACKSPACE => edited(self.delete_back(mods.ctrl)),
            vk::DELETE => edited(self.delete_forward(mods.ctrl)),
            KEY_A if mods.ctrl => {
                let before = (self.cursor, self.anchor);
                self.select_all();
                moved((self.cursor, self.anchor) != before)
            }
            KEY_C if mods.ctrl => {
                if self.selection().is_some() {
                    clipboard.set_text(self.selected_text());
                }
                FieldEvent::Kept
            }
            KEY_X if mods.ctrl => {
                if self.selection().is_some() {
                    clipboard.set_text(self.selected_text());
                }
                edited(self.remove_selection())
            }
            KEY_V if mods.ctrl => {
                let pasted = clipboard.text().unwrap_or_default();
                edited(self.insert(&pasted))
            }
            _ => FieldEvent::Ignored,
        }
    }

    /// A typed character (`WM_CHAR`). Control characters (Ctrl+letter, Enter, Tab, Escape,
    /// Backspace) arrive here too and are not text.
    pub(crate) fn char(&mut self, ch: char) -> FieldEvent {
        if ch.is_control() {
            return FieldEvent::Ignored;
        }
        if self.insert(ch.encode_utf8(&mut [0; 4])) {
            FieldEvent::Edited
        } else {
            FieldEvent::Kept
        }
    }

    /// Offsets of every character boundary from the start of the text, in pixels.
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

    /// The character boundary nearest to window pixel `x` in a field drawn in `rect`: where
    /// a click puts the caret. Follows the text engine's panning when the text overflows.
    pub(crate) fn index_at(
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

    /// Draws the text in `rect`: with caret and selection when `focused`, else the plain
    /// text (cut with an ellipsis), or `placeholder` while empty.
    pub(crate) fn draw(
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

const KEY_A: u16 = b'A' as u16;
const KEY_C: u16 = b'C' as u16;
const KEY_V: u16 = b'V' as u16;
const KEY_X: u16 = b'X' as u16;

/// Text as a single line: line breaks and tabs become spaces, other control characters go.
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
    const CTRL: WinModifiers = WinModifiers {
        ctrl: true,
        shift: false,
        alt: false,
    };
    const CTRL_SHIFT: WinModifiers = WinModifiers {
        ctrl: true,
        shift: true,
        alt: false,
    };

    fn press(field: &mut TextField, key: u16, mods: WinModifiers) -> FieldEvent {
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
        press(&mut field, vk::HOME, NONE);
        field.char('A');
        assert_eq!(field.text(), "AReunião");
        field.select_all();
        field.char('x');
        assert_eq!(field.text(), "x");
        assert_eq!(field.selection(), None);
    }

    #[test]
    fn control_characters_are_not_text() {
        let mut field = TextField::new("abc", 0);
        for ch in ['\u{1}', '\r', '\t', '\u{1b}', '\u{8}'] {
            assert_eq!(field.char(ch), FieldEvent::Ignored);
        }
        assert_eq!(field.text(), "abc");
    }

    #[test]
    fn arrows_move_the_caret_and_shift_selects() {
        let mut field = TextField::new("abcd", 0);
        assert_eq!(press(&mut field, vk::RIGHT, NONE), FieldEvent::Kept);
        assert_eq!(press(&mut field, vk::LEFT, NONE), FieldEvent::Moved);
        assert_eq!(field.cursor(), 3);
        press(&mut field, vk::LEFT, SHIFT);
        press(&mut field, vk::LEFT, SHIFT);
        assert_eq!(field.selection(), Some((1, 3)));
        assert_eq!(field.selected_text(), "bc");
        // An arrow alone lands on the selection's edge.
        press(&mut field, vk::RIGHT, NONE);
        assert_eq!((field.cursor(), field.selection()), (3, None));
        press(&mut field, vk::HOME, SHIFT);
        assert_eq!(field.selection(), Some((0, 3)));
        press(&mut field, vk::LEFT, NONE);
        assert_eq!((field.cursor(), field.selection()), (0, None));
        press(&mut field, vk::END, NONE);
        assert_eq!(field.cursor(), 4);
    }

    #[test]
    fn control_moves_and_deletes_by_word() {
        let mut field = TextField::new("almoço com a Ana, 12h", 0);
        press(&mut field, vk::LEFT, CTRL);
        assert_eq!(field.cursor(), 18);
        press(&mut field, vk::LEFT, CTRL);
        assert_eq!(field.cursor(), 16);
        press(&mut field, vk::LEFT, CTRL);
        assert_eq!(field.cursor(), 13);
        press(&mut field, vk::HOME, NONE);
        press(&mut field, vk::RIGHT, CTRL_SHIFT);
        assert_eq!(field.selected_text(), "almoço");
        press(&mut field, vk::END, NONE);
        assert_eq!(press(&mut field, vk::BACKSPACE, CTRL), FieldEvent::Edited);
        assert_eq!(field.text(), "almoço com a Ana, ");
        press(&mut field, vk::HOME, NONE);
        press(&mut field, vk::DELETE, CTRL);
        assert_eq!(field.text(), " com a Ana, ");
    }

    #[test]
    fn backspace_and_delete_take_one_character_or_the_selection() {
        let mut field = TextField::new("ação", 0);
        assert_eq!(press(&mut field, vk::BACKSPACE, NONE), FieldEvent::Edited);
        assert_eq!(field.text(), "açã");
        assert_eq!(press(&mut field, vk::DELETE, NONE), FieldEvent::Kept);
        press(&mut field, vk::HOME, NONE);
        assert_eq!(press(&mut field, vk::BACKSPACE, NONE), FieldEvent::Kept);
        press(&mut field, vk::DELETE, NONE);
        assert_eq!(field.text(), "çã");
        field.select_all();
        press(&mut field, vk::BACKSPACE, NONE);
        assert_eq!((field.text(), field.cursor()), ("", 0));
    }

    #[test]
    fn copy_cut_and_paste_go_through_the_clipboard() {
        let mut clipboard = FakeClipboard::default();
        let mut field = TextField::new("Dentista", 0);
        // Nothing selected: the clipboard is left alone.
        assert_eq!(field.key(KEY_C, CTRL, &mut clipboard), FieldEvent::Kept);
        assert_eq!(clipboard.0, None);
        assert_eq!(field.key(KEY_A, CTRL, &mut clipboard), FieldEvent::Moved);
        field.key(KEY_C, CTRL, &mut clipboard);
        assert_eq!(clipboard.0.as_deref(), Some("Dentista"));
        assert_eq!(field.key(KEY_X, CTRL, &mut clipboard), FieldEvent::Edited);
        assert_eq!(field.text(), "");
        clipboard.0 = Some("Linha um\r\nlinha\tdois".to_string());
        assert_eq!(field.key(KEY_V, CTRL, &mut clipboard), FieldEvent::Edited);
        assert_eq!(field.text(), "Linha um linha dois");
        clipboard.0 = None;
        assert_eq!(field.key(KEY_V, CTRL, &mut clipboard), FieldEvent::Kept);
    }

    #[test]
    fn the_limit_holds_for_typing_and_pasting() {
        let mut field = TextField::new("abcdefgh", 5);
        assert_eq!(field.text(), "abcde");
        assert_eq!(field.char('x'), FieldEvent::Kept);
        field.select_all();
        assert!(field.insert("1234567"));
        assert_eq!(field.text(), "12345");
    }

    #[test]
    fn a_double_click_selects_the_word_under_it() {
        let mut field = TextField::new("Ligar para o João", 0);
        field.select_word(7);
        assert_eq!(field.selected_text(), "para");
        field.select_word(5);
        assert_eq!(field.selected_text(), " ");
        field.select_word(99);
        assert_eq!(field.selected_text(), "João");
        let mut empty = TextField::new("", 0);
        empty.select_word(0);
        assert_eq!(empty.selection(), None);
    }

    #[test]
    fn keys_that_are_not_the_fields_are_left_to_the_app() {
        let mut field = TextField::new("abc", 0);
        for key in [vk::ENTER, vk::ESCAPE, vk::TAB, vk::UP, vk::DOWN] {
            assert_eq!(press(&mut field, key, NONE), FieldEvent::Ignored);
        }
        let alt = WinModifiers {
            ctrl: false,
            shift: false,
            alt: true,
        };
        assert_eq!(press(&mut field, vk::LEFT, alt), FieldEvent::Ignored);
        assert_eq!(field.cursor(), 3);
    }
}
