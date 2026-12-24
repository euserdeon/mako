//! Platform-agnostic single-line text field: caret, keyboard & pointer selection, word motion,
//! and clipboard trait (zero Win32 dependencies, zero idle cost).

use shell_core::{next_cluster_char_offset, prev_cluster_char_offset, text_clusters};

use crate::canvas::Canvas;
use crate::color::with_alpha;
use crate::geom::RectF;
use crate::icons::{ToolbarIconAtlas, ToolbarIconKind, blit_toolbar_icon};
use crate::text::{FontFace, TextEngine};
use crate::tokens::{CornerRadius, ThemeTokens, Typography};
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
            prev_cluster_char_offset(&self.text, self.cursor)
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
            next_cluster_char_offset(&self.text, self.cursor)
        };
        self.remove(self.cursor, to)
    }

    fn step(&mut self, forward: bool, extend: bool, word: bool) -> bool {
        if !extend && let Some((from, to)) = self.selection() {
            return self.move_to(if forward { to } else { from }, false);
        }
        let target = match (forward, word) {
            (true, true) => self.word_after(self.cursor),
            (true, false) => next_cluster_char_offset(&self.text, self.cursor),
            (false, true) => self.word_before(self.cursor),
            (false, false) => prev_cluster_char_offset(&self.text, self.cursor),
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
        engine.measure_char_offsets(&self.text, style.face, style.size_px)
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
        let mut best_idx = 0usize;
        let mut best_dist = local.abs();
        for cluster in text_clusters(&self.text) {
            let end_x = edges.get(cluster.char_end).copied().unwrap_or(0.0);
            let dist = (end_x - local).abs();
            if dist < best_dist {
                best_dist = dist;
                best_idx = cluster.char_end;
            }
        }
        best_idx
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

/// Visual state for drawing a standardized Golden Gate capsule search field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SearchFieldLook {
    pub focused: bool,
    pub clear_hovered: bool,
    pub clear_pressed: bool,
    pub dimmed: bool,
}

/// Draws a Golden Gate search capsule (gradient well, specular rim, focus ring, leading search
/// glyph, editable [`TextField`], and trailing clear button when non-empty).
/// Returns the clear button's hit rectangle when `!field.is_empty()`.
/// Returns the clear (`×`) button rect inside a search field drawn with `draw_search_field`.
pub fn search_clear_rect(rect: RectF, s: f32) -> RectF {
    let side = (rect.height - 6.0 * s).clamp(14.0 * s, 20.0 * s).round();
    RectF::new(
        (rect.right() - side - 4.0 * s).round(),
        (rect.center_y() - side * 0.5).round(),
        side,
        side,
    )
}

/// Returns the editable text box rect inside a search field drawn with `draw_search_field`.
pub fn search_text_rect(rect: RectF, has_text: bool, s: f32) -> RectF {
    let clear_x = has_text.then(|| search_clear_rect(rect, s).x);
    let text_left = rect.x + (24.0 * s).round();
    let text_right = clear_x.map_or(rect.right() - 8.0 * s, |x| x - 2.0 * s);
    RectF::new(
        text_left,
        rect.y,
        (text_right - text_left).max(4.0),
        rect.height,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn draw_search_field(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    icons: &mut ToolbarIconAtlas,
    rect: RectF,
    field: &TextField,
    placeholder: &str,
    look: SearchFieldLook,
    tokens: &ThemeTokens,
    s: f32,
) -> Option<RectF> {
    let radius = rect.height * 0.5;
    canvas.fill_rounded_gradient(rect, radius, tokens.search_top, tokens.search);
    canvas.stroke_rounded_rect_specular(rect, radius, tokens.search_rim, tokens.search_rim_low);
    if !look.dimmed && look.focused {
        canvas.focus_ring(rect, radius, with_alpha(tokens.blue, 0.75), s);
    }
    search_field_contents(canvas, text, icons, rect, field, placeholder, look, tokens, s)
}

/// What a search capsule holds, over whatever surface it has: the leading search glyph, the
/// editable [`TextField`] and, when it holds text, the trailing clear button, whose rectangle
/// it returns.
#[allow(clippy::too_many_arguments)]
pub fn search_field_contents(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    icons: &mut ToolbarIconAtlas,
    rect: RectF,
    field: &TextField,
    placeholder: &str,
    look: SearchFieldLook,
    tokens: &ThemeTokens,
    s: f32,
) -> Option<RectF> {
    let icon_px = (12.0 * s).round().max(10.0) as u32;
    let icon_cx = rect.x + (14.0 * s).round();
    blit_toolbar_icon(
        canvas,
        icons,
        ToolbarIconKind::Search,
        icon_px,
        icon_cx,
        rect.center_y(),
        with_alpha(tokens.primary, if look.dimmed { 0.45 } else { 0.82 }),
    );

    let clear_rect = (!field.is_empty()).then(|| search_clear_rect(rect, s));
    let text_rect = search_text_rect(rect, !field.is_empty(), s);
    let style = FieldStyle {
        face: FontFace::Regular,
        size_px: (Typography::CAPTION * s).round(),
        text: with_alpha(tokens.primary, if look.dimmed { 0.45 } else { 1.0 }),
        placeholder: with_alpha(
            tokens.primary,
            if look.dimmed {
                0.45
            } else if look.focused {
                0.52
            } else {
                0.82
            },
        ),
        selection: with_alpha(tokens.blue, 0.32),
        caret: tokens.blue,
    };
    field.draw(text, canvas, text_rect, &style, look.focused && !look.dimmed, placeholder);

    if let Some(clear) = clear_rect {
        let cr = clear.height * 0.5;
        let bg_alpha = if look.clear_pressed {
            0.24
        } else if look.clear_hovered {
            0.16
        } else {
            0.09
        };
        canvas.fill_rounded_rect(clear, cr, with_alpha(tokens.primary, bg_alpha));
        blit_toolbar_icon(
            canvas,
            icons,
            ToolbarIconKind::CloseSmall,
            (9.0 * s).round().max(8.0) as u32,
            clear.center_x(),
            clear.center_y(),
            with_alpha(tokens.primary, 0.78),
        );
    }
    clear_rect
}

/// Visual state for drawing a standardized Golden Gate form text input well.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextInputLook {
    pub focused: bool,
    pub invalid: bool,
    pub dimmed: bool,
    /// Corner radius in DIPs (defaults to [`CornerRadius::ROW_PILL`] = `7.0`).
    pub radius_dip: f32,
}

impl Default for TextInputLook {
    fn default() -> Self {
        Self {
            focused: false,
            invalid: false,
            dimmed: false,
            radius_dip: CornerRadius::ROW_PILL,
        }
    }
}

/// Draws a Golden Gate rounded form text input well with specular rim, focus/error ring, and
/// editable [`TextField`].
#[allow(clippy::too_many_arguments)]
pub fn draw_text_input(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    rect: RectF,
    field: &TextField,
    placeholder: &str,
    look: TextInputLook,
    tokens: &ThemeTokens,
    s: f32,
) {
    let radius = (look.radius_dip * s).round();
    canvas.fill_rounded_rect(rect, radius, tokens.search);
    canvas.stroke_rounded_rect_specular(rect, radius, tokens.search_rim_low, tokens.search_rim);
    if !look.dimmed && (look.focused || look.invalid) {
        let ring = if look.invalid {
            with_alpha(tokens.destructive, 0.85)
        } else {
            with_alpha(tokens.blue, 0.75)
        };
        canvas.focus_ring(rect, radius, ring, s);
    }
    let inner = RectF::new(
        rect.x + 6.0 * s,
        rect.y,
        (rect.width - 12.0 * s).max(4.0),
        rect.height,
    );
    let style = FieldStyle {
        face: FontFace::Regular,
        size_px: (Typography::BODY * s).round(),
        text: with_alpha(tokens.primary, if look.dimmed { 0.45 } else { 1.0 }),
        placeholder: with_alpha(tokens.muted, if look.dimmed { 0.45 } else { 0.9 }),
        selection: with_alpha(tokens.blue, 0.32),
        caret: tokens.blue,
    };
    field.draw(text, canvas, inner, &style, look.focused && !look.dimmed, placeholder);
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

    #[test]
    fn search_field_and_text_input_render_cleanly_and_expose_clear_rect() {
        let mut pixels = vec![0xFF_FBFBFBu32; 240 * 80];
        let mut canvas = Canvas::new(&mut pixels, 240, 80);
        let mut text = TextEngine::default();
        let mut icons = ToolbarIconAtlas::new();
        let tokens = ThemeTokens::light();

        let empty = TextField::new("", 0);
        assert!(
            draw_search_field(
                &mut canvas,
                &mut text,
                &mut icons,
                RectF::new(10.0, 8.0, 200.0, 26.0),
                &empty,
                "Search",
                SearchFieldLook::default(),
                &tokens,
                1.0,
            )
            .is_none()
        );

        let filled = TextField::new("Mako", 0);
        let clear = draw_search_field(
            &mut canvas,
            &mut text,
            &mut icons,
            RectF::new(10.0, 8.0, 200.0, 26.0),
            &filled,
            "Search",
            SearchFieldLook {
                focused: true,
                clear_hovered: true,
                ..SearchFieldLook::default()
            },
            &tokens,
            1.0,
        );
        assert!(clear.is_some());

        draw_text_input(
            &mut canvas,
            &mut text,
            RectF::new(10.0, 44.0, 200.0, 26.0),
            &filled,
            "Title",
            TextInputLook {
                focused: true,
                ..TextInputLook::default()
            },
            &tokens,
            1.0,
        );
    }

    #[test]
    fn emoji_clusters_step_and_delete_atomically() {
        let mut field = TextField::new("A👍🏿🧑‍💻B", 0);
        let mut clip = FakeClipboard::default();
        let none = NONE;

        // Caret starts at end (char 7). Left skips 'B' (6), then '🧑‍💻' (3), then '👍🏿' (1), then 'A' (0).
        assert_eq!(field.key(Key::Left, none, &mut clip), FieldEvent::Moved);
        assert_eq!(field.cursor, 6);
        assert_eq!(field.key(Key::Left, none, &mut clip), FieldEvent::Moved);
        assert_eq!(field.cursor, 3);
        assert_eq!(field.key(Key::Left, none, &mut clip), FieldEvent::Moved);
        assert_eq!(field.cursor, 1);
        assert_eq!(field.key(Key::Left, none, &mut clip), FieldEvent::Moved);
        assert_eq!(field.cursor, 0);

        // Right skips 'A' (1), then '👍🏿' (3).
        assert_eq!(field.key(Key::Right, none, &mut clip), FieldEvent::Moved);
        assert_eq!(field.cursor, 1);
        assert_eq!(field.key(Key::Right, none, &mut clip), FieldEvent::Moved);
        assert_eq!(field.cursor, 3);

        // Delete forward removes the entire ZWJ emoji '🧑‍💻', leaving "A👍🏿B".
        assert_eq!(field.key(Key::Delete, none, &mut clip), FieldEvent::Edited);
        assert_eq!(field.text(), "A👍🏿B");
        assert_eq!(field.cursor, 3);

        // Backspace removes the entire toned emoji '👍🏿', leaving "AB".
        assert_eq!(field.key(Key::Backspace, none, &mut clip), FieldEvent::Edited);
        assert_eq!(field.text(), "AB");
        assert_eq!(field.cursor, 1);
    }
}
