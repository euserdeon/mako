//! Names under the icons: cut into lines as Finder cuts them.

use std::collections::HashMap;

use mako_ui::{FontFace, TextEngine};

/// Names are semibold on the desktop, so that they read over any wallpaper.
pub const FACE: FontFace = FontFace::Semibold;

const ELLIPSIS: char = '\u{2026}';

/// A name cut into lines, and how wide they are in points.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lines {
    pub lines: Vec<String>,
    pub widths: Vec<f32>,
}

impl Lines {
    pub fn width(&self) -> f32 {
        self.widths.iter().copied().fold(0.0, f32::max)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct LinesKey {
    name: String,
    /// Width and text size in quarter points, and the display's scale in percent.
    sizes: [u32; 3],
    most: usize,
}

/// Measures and cuts names, and keeps what it found.
pub struct Labels {
    pub text: TextEngine,
    cut: HashMap<LinesKey, Lines>,
}

impl Labels {
    pub fn new(text: TextEngine) -> Self {
        Self {
            text,
            cut: HashMap::new(),
        }
    }

    /// How wide `text` is on a display of this scale, in points.
    pub fn width(&mut self, text: &str, size: f32, scale: f32) -> f32 {
        self.text
            .measure_width(text, FACE, (size * scale).max(8.0))
            / scale
    }

    /// `name` in at most `most` lines no wider than `wide`. What does not fit is left out of the
    /// middle of the last line, so that its end (the extension, a number) still shows.
    pub fn lines(&mut self, name: &str, wide: f32, size: f32, scale: f32, most: usize) -> Lines {
        let key = LinesKey {
            name: name.to_string(),
            sizes: [(wide * 4.0) as u32, (size * 4.0) as u32, (scale * 100.0) as u32],
            most,
        };
        if let Some(found) = self.cut.get(&key) {
            return found.clone();
        }
        let text = &mut self.text;
        let px = (size * scale).max(8.0);
        let mut measure = |piece: &str| text.measure_width(piece, FACE, px) / scale;
        let lines = cut(name, wide, most, &mut measure);
        let widths = lines.iter().map(|line| measure(line)).collect();
        let made = Lines { lines, widths };
        if self.cut.len() > 4_000 {
            self.cut.clear();
        }
        self.cut.insert(key, made.clone());
        made
    }
}

/// Where a line may end: after a space or a dash, and before a dot that starts an extension.
fn breaks_after(letter: char) -> bool {
    matches!(letter, ' ' | '-' | '_' | '\u{2013}' | '\u{2014}' | ',' | ')' | ']')
}

fn cut(name: &str, wide: f32, most: usize, measure: &mut impl FnMut(&str) -> f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut rest = name.trim();
    while !rest.is_empty() {
        if measure(rest) <= wide {
            lines.push(rest.to_string());
            break;
        }
        if lines.len() + 1 == most.max(1) {
            lines.push(shorten(rest, wide, measure));
            break;
        }
        let at = line_end(rest, wide, measure);
        lines.push(rest[..at].trim_end().to_string());
        rest = rest[at..].trim_start();
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// How much of `text` a line of `wide` takes, in bytes: whole words when a break is near enough,
/// and letters otherwise.
fn line_end(text: &str, wide: f32, measure: &mut impl FnMut(&str) -> f32) -> usize {
    let mut fits = 0;
    let mut word = None;
    for (at, letter) in text.char_indices() {
        let end = at + letter.len_utf8();
        // A space at the end of a line takes no room.
        if measure(text[..end].trim_end()) > wide {
            break;
        }
        fits = end;
        if breaks_after(letter) {
            word = Some(end);
        }
    }
    let least = text.chars().next().map_or(0, char::len_utf8);
    word.unwrap_or(fits).max(least)
}

/// `text` with its middle replaced by an ellipsis so that it fits.
fn shorten(text: &str, wide: f32, measure: &mut impl FnMut(&str) -> f32) -> String {
    let letters: Vec<char> = text.chars().collect();
    let with = |kept: usize| -> String {
        let tail = kept / 2;
        let head = kept - tail;
        let start: String = letters[..head].iter().collect();
        let end: String = letters[letters.len() - tail..].iter().collect();
        format!("{}{ELLIPSIS}{}", start.trim_end(), end.trim_start())
    };
    let (mut low, mut high) = (0, letters.len().saturating_sub(1));
    while low < high {
        let middle = (low + high).div_ceil(2);
        if measure(&with(middle)) <= wide {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    with(low)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every letter is ten points wide.
    fn lines(name: &str, wide: f32, most: usize) -> Vec<String> {
        cut(name, wide, most, &mut |text| text.chars().count() as f32 * 10.0)
    }

    #[test]
    fn a_short_name_is_one_line_and_a_long_one_breaks_between_words() {
        assert_eq!(lines("Notes", 100.0, 2), ["Notes"]);
        assert_eq!(lines("Tax return 2026", 110.0, 2), ["Tax return", "2026"]);
        assert_eq!(
            lines("Screenshot-of-it", 110.0, 2),
            ["Screenshot-", "of-it"]
        );
    }

    #[test]
    fn a_word_longer_than_the_line_breaks_inside() {
        assert_eq!(lines("abcdefghijklmno", 100.0, 2), ["abcdefghij", "klmno"]);
    }

    #[test]
    fn what_is_left_out_comes_from_the_middle_of_the_last_line() {
        let cut = lines("Screenshot 2026-12-15 at 10.22.33.png", 110.0, 2);
        assert_eq!(cut[0], "Screenshot");
        assert!(cut[1].starts_with("2026") && cut[1].ends_with(".png"), "{cut:?}");
        assert!(cut[1].contains(ELLIPSIS));
        assert!(cut[1].chars().count() <= 11);
        assert!(
            lines("Screenshot 2026-12-15 at 10.22.33.png", 110.0, 9)
                .concat()
                .ends_with("10.22.33.png"),
            "with room for it, all of it shows"
        );
    }

    #[test]
    fn letters_of_several_bytes_are_never_cut_apart() {
        for wide in [5.0, 15.0, 35.0, 95.0] {
            let cut = lines("Orçamento — viagem à São João 🏝️ número 12.pdf", wide, 2);
            assert!(!cut.is_empty() && cut.len() <= 2);
        }
        assert_eq!(lines("", 100.0, 2), [""]);
    }
}
