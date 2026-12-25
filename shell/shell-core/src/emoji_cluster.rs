//! Pure Unicode emoji cluster segmentation and cursor boundary helpers.
//!
//! Shared across text rendering (`mako-ui`), rich-text editing (`notes-core`), and platform
//! fallback rasterizers (`platform-windows`) so multi-codepoint emoji sequences (variation
//! selectors, Fitzpatrick skin tones, ZWJ sequences, keycaps, regional-indicator flags, and
//! subdivision tag flags) are measured, drawn, navigated, and deleted as atomic visual units.

const ZWJ: char = '\u{200D}';
const VS15_TEXT: char = '\u{FE0E}';
const VS16_EMOJI: char = '\u{FE0F}';
const COMBINING_ENCLOSING_KEYCAP: char = '\u{20E3}';
const BLACK_FLAG: char = '\u{1F3F4}';
const CANCEL_TAG: char = '\u{E007F}';

/// A single visual cluster sliced from a UTF-8 string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextCluster<'a> {
    /// Exact UTF-8 slice for this cluster.
    pub text: &'a str,
    /// Starting byte index in the original string.
    pub byte_start: usize,
    /// Exclusive ending byte index in the original string.
    pub byte_end: usize,
    /// Starting `char` (Unicode scalar) index in the original string.
    pub char_start: usize,
    /// Exclusive ending `char` index in the original string.
    pub char_end: usize,
    /// Whether this cluster should be rendered through the color emoji path.
    pub is_emoji: bool,
}

impl TextCluster<'_> {
    /// Number of Unicode scalar values (`char`s) contained in this cluster.
    #[inline]
    pub const fn char_len(&self) -> usize {
        self.char_end - self.char_start
    }
}

/// Iterator over [`TextCluster`]s in a UTF-8 string.
pub struct TextClusters<'a> {
    source: &'a str,
    byte_pos: usize,
    char_pos: usize,
}

impl<'a> Iterator for TextClusters<'a> {
    type Item = TextCluster<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let rest = &self.source[self.byte_pos..];
        if rest.is_empty() {
            return None;
        }
        let (byte_len, char_len, is_emoji) = next_cluster_len(rest);
        let byte_start = self.byte_pos;
        let byte_end = byte_start + byte_len;
        let char_start = self.char_pos;
        let char_end = char_start + char_len;
        self.byte_pos = byte_end;
        self.char_pos = char_end;
        Some(TextCluster {
            text: &self.source[byte_start..byte_end],
            byte_start,
            byte_end,
            char_start,
            char_end,
            is_emoji,
        })
    }
}

/// Splits `text` into atomic [`TextCluster`]s (single scalars for normal text, full sequences for
/// emojis).
#[inline]
pub fn text_clusters(text: &str) -> TextClusters<'_> {
    TextClusters {
        source: text,
        byte_pos: 0,
        char_pos: 0,
    }
}

/// Returns `true` if `text` contains at least one emoji cluster.
pub fn contains_emoji_cluster(text: &str) -> bool {
    if text.is_ascii() {
        return false;
    }
    text_clusters(text).any(|c| c.is_emoji)
}

/// Returns the `char` offset of the previous cluster boundary before `char_offset`.
///
/// If `char_offset` is `0`, returns `0`. If `char_offset` lies inside a multi-codepoint cluster,
/// returns the start of that cluster.
pub fn prev_cluster_char_offset(text: &str, char_offset: usize) -> usize {
    if char_offset == 0 {
        return 0;
    }
    let mut prev = 0usize;
    for cluster in text_clusters(text) {
        if cluster.char_end >= char_offset {
            return cluster.char_start;
        }
        prev = cluster.char_start;
    }
    prev
}

/// Returns the `char` offset of the next cluster boundary after `char_offset`.
///
/// If `char_offset` is at or past the end of `text`, returns `text.chars().count()`. If
/// `char_offset` lies inside a multi-codepoint cluster, returns the end of that cluster.
pub fn next_cluster_char_offset(text: &str, char_offset: usize) -> usize {
    let mut end = 0usize;
    for cluster in text_clusters(text) {
        if char_offset < cluster.char_end {
            return cluster.char_end;
        }
        end = cluster.char_end;
    }
    end
}

/// Snaps `char_offset` to the nearest valid cluster boundary (rounding toward the closer edge).
pub fn snap_char_offset_to_cluster(text: &str, char_offset: usize) -> usize {
    let mut total = 0usize;
    for cluster in text_clusters(text) {
        if char_offset <= cluster.char_start {
            return cluster.char_start;
        }
        if char_offset < cluster.char_end {
            let to_start = char_offset - cluster.char_start;
            let to_end = cluster.char_end - char_offset;
            return if to_start <= to_end {
                cluster.char_start
            } else {
                cluster.char_end
            };
        }
        total = cluster.char_end;
    }
    total
}

#[inline]
const fn is_regional_indicator(ch: char) -> bool {
    matches!(ch, '\u{1F1E6}'..='\u{1F1FF}')
}

#[inline]
const fn is_skin_tone(ch: char) -> bool {
    matches!(ch, '\u{1F3FB}'..='\u{1F3FF}')
}

#[inline]
const fn is_tag_spec_char(ch: char) -> bool {
    matches!(ch, '\u{E0020}'..='\u{E007E}')
}

#[inline]
const fn is_keycap_base(ch: char) -> bool {
    matches!(ch, '0'..='9' | '#' | '*')
}

/// Unicode UTS #51 characters whose default presentation is color emoji (`Emoji_Presentation=Yes`).
#[inline]
const fn is_default_emoji_presentation(ch: char) -> bool {
    matches!(
        ch,
        '\u{231A}'..='\u{231B}'
            | '\u{23E9}'..='\u{23EC}'
            | '\u{23F0}'
            | '\u{23F3}'
            | '\u{25FD}'..='\u{25FE}'
            | '\u{2614}'..='\u{2615}'
            | '\u{2648}'..='\u{2653}'
            | '\u{267F}'
            | '\u{2693}'
            | '\u{26A1}'
            | '\u{26AA}'..='\u{26AB}'
            | '\u{26BD}'..='\u{26BE}'
            | '\u{26C4}'..='\u{26C5}'
            | '\u{26CE}'
            | '\u{26D4}'
            | '\u{26EA}'
            | '\u{26F2}'..='\u{26F3}'
            | '\u{26F5}'
            | '\u{26FA}'
            | '\u{26FD}'
            | '\u{2705}'
            | '\u{270A}'..='\u{270B}'
            | '\u{2728}'
            | '\u{274C}'
            | '\u{274E}'
            | '\u{2753}'..='\u{2755}'
            | '\u{2757}'
            | '\u{2795}'..='\u{2797}'
            | '\u{27B0}'
            | '\u{27BF}'
            | '\u{2B1B}'..='\u{2B1C}'
            | '\u{2B50}'
            | '\u{2B55}'
            | '\u{1F004}'
            | '\u{1F0CF}'
            | '\u{1F18E}'
            | '\u{1F191}'..='\u{1F19A}'
            | '\u{1F1E6}'..='\u{1F1FF}'
            | '\u{1F201}'
            | '\u{1F21A}'
            | '\u{1F22F}'
            | '\u{1F232}'..='\u{1F236}'
            | '\u{1F238}'..='\u{1F23A}'
            | '\u{1F250}'..='\u{1F251}'
            | '\u{1F300}'..='\u{1F320}'
            | '\u{1F32D}'..='\u{1F335}'
            | '\u{1F337}'..='\u{1F37C}'
            | '\u{1F37E}'..='\u{1F393}'
            | '\u{1F3A0}'..='\u{1F3CA}'
            | '\u{1F3CF}'..='\u{1F3D3}'
            | '\u{1F3E0}'..='\u{1F3F0}'
            | '\u{1F3F4}'
            | '\u{1F3F8}'..='\u{1F43E}'
            | '\u{1F440}'
            | '\u{1F442}'..='\u{1F4FC}'
            | '\u{1F4FF}'..='\u{1F53D}'
            | '\u{1F54B}'..='\u{1F54E}'
            | '\u{1F550}'..='\u{1F567}'
            | '\u{1F57A}'
            | '\u{1F595}'..='\u{1F596}'
            | '\u{1F5A4}'
            | '\u{1F5FB}'..='\u{1F64F}'
            | '\u{1F680}'..='\u{1F6C5}'
            | '\u{1F6CC}'
            | '\u{1F6D0}'..='\u{1F6DF}'
            | '\u{1F6EB}'..='\u{1F6EC}'
            | '\u{1F6F4}'..='\u{1F6FC}'
            | '\u{1F7E0}'..='\u{1F7EB}'
            | '\u{1F7F0}'
            | '\u{1F90C}'..='\u{1F93A}'
            | '\u{1F93C}'..='\u{1F945}'
            | '\u{1F947}'..='\u{1F9FF}'
            | '\u{1FA70}'..='\u{1FAFF}'
    )
}

/// Characters that can participate in an emoji sequence (default emoji, text-default pictographs
/// upgraded by `U+FE0F`, or emoji symbols in BMP/SMP).
#[inline]
const fn is_emoji_capable(ch: char) -> bool {
    is_default_emoji_presentation(ch)
        || matches!(
            ch,
            '\u{00A9}'
                | '\u{00AE}'
                | '\u{203C}'
                | '\u{2049}'
                | '\u{2122}'
                | '\u{2139}'
                | '\u{2194}'..='\u{2199}'
                | '\u{21A9}'..='\u{21AA}'
                | '\u{2328}'
                | '\u{23CF}'
                | '\u{23ED}'..='\u{23EF}'
                | '\u{23F1}'..='\u{23F2}'
                | '\u{23F8}'..='\u{23FA}'
                | '\u{24C2}'
                | '\u{25AA}'..='\u{25AB}'
                | '\u{25B6}'
                | '\u{25C0}'
                | '\u{25FB}'..='\u{25FC}'
                | '\u{2600}'..='\u{27BF}'
                | '\u{2934}'..='\u{2935}'
                | '\u{2B05}'..='\u{2B07}'
                | '\u{3030}'
                | '\u{303D}'
                | '\u{3297}'
                | '\u{3299}'
                | '\u{1F000}'..='\u{1FAFF}'
        )
}

/// Computes `(byte_len, char_len, is_emoji)` for the first cluster of non-empty `s`.
fn next_cluster_len(s: &str) -> (usize, usize, bool) {
    let first = s.chars().next().expect("non-empty cluster input");
    let first_bytes = first.len_utf8();

    // Fast path for ASCII: only keycap bases (`0-9`, `#`, `*`) can start an emoji sequence.
    if first.is_ascii() {
        if is_keycap_base(first) {
            let mut it = s[first_bytes..].chars();
            match (it.next(), it.next()) {
                (Some(COMBINING_ENCLOSING_KEYCAP), _) => {
                    return (first_bytes + COMBINING_ENCLOSING_KEYCAP.len_utf8(), 2, true);
                }
                (Some(VS16_EMOJI), Some(COMBINING_ENCLOSING_KEYCAP)) => {
                    return (
                        first_bytes + VS16_EMOJI.len_utf8() + COMBINING_ENCLOSING_KEYCAP.len_utf8(),
                        3,
                        true,
                    );
                }
                _ => {}
            }
        }
        return (first_bytes, 1, false);
    }

    // Regional indicator pair (country flag, e.g. `🇧🇷`).
    if is_regional_indicator(first) {
        if let Some(second) = s[first_bytes..].chars().next()
            && is_regional_indicator(second)
        {
            return (first_bytes + second.len_utf8(), 2, true);
        }
        return (first_bytes, 1, true);
    }

    // Subdivision flag tag sequence (`🏴` + tag chars + `U+E007F`).
    if first == BLACK_FLAG {
        let mut byte_len = first_bytes;
        let mut char_len = 1usize;
        let mut saw_tag = false;
        for ch in s[first_bytes..].chars() {
            if is_tag_spec_char(ch) {
                saw_tag = true;
                byte_len += ch.len_utf8();
                char_len += 1;
            } else if saw_tag && ch == CANCEL_TAG {
                byte_len += ch.len_utf8();
                char_len += 1;
                return (byte_len, char_len, true);
            } else {
                break;
            }
        }
    }

    if !is_emoji_capable(first) {
        return (first_bytes, 1, false);
    }

    let mut byte_len = first_bytes;
    let mut char_len = 1usize;
    let mut has_vs16 = false;
    let mut has_vs15 = false;
    let mut has_modifier_or_zwj = false;

    loop {
        let mut rest = &s[byte_len..];

        // Optional presentation selector (`FE0F` or `FE0E`).
        if let Some(next) = rest.chars().next() {
            if next == VS16_EMOJI {
                has_vs16 = true;
                byte_len += next.len_utf8();
                char_len += 1;
                rest = &s[byte_len..];
            } else if next == VS15_TEXT {
                has_vs15 = true;
                byte_len += next.len_utf8();
                char_len += 1;
                rest = &s[byte_len..];
            }
        }

        // Optional Fitzpatrick skin tone modifier.
        if let Some(next) = rest.chars().next()
            && is_skin_tone(next)
        {
            has_modifier_or_zwj = true;
            byte_len += next.len_utf8();
            char_len += 1;
            rest = &s[byte_len..];
            // Some inputs put `FE0F` after a skin tone modifier.
            if let Some(vs) = rest.chars().next()
                && vs == VS16_EMOJI
            {
                has_vs16 = true;
                byte_len += vs.len_utf8();
                char_len += 1;
                rest = &s[byte_len..];
            }
        }

        // Optional ZWJ continuation (`ZWJ` + another emoji-capable component).
        let mut it = rest.chars();
        if it.next() == Some(ZWJ)
            && let Some(joined) = it.next()
            && is_emoji_capable(joined)
        {
            has_modifier_or_zwj = true;
            byte_len += ZWJ.len_utf8() + joined.len_utf8();
            char_len += 2;
            continue;
        }
        break;
    }

    let is_emoji = if has_vs15 && !has_vs16 && !has_modifier_or_zwj {
        false
    } else {
        has_vs16 || has_modifier_or_zwj || is_default_emoji_presentation(first)
    };
    (byte_len, char_len, is_emoji)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(text: &str) -> Vec<(&str, usize, usize, bool)> {
        text_clusters(text)
            .map(|c| (c.text, c.char_start, c.char_end, c.is_emoji))
            .collect()
    }

    #[test]
    fn ascii_and_latin_text_stay_non_emoji() {
        let s = "Olá 123 #tag *bold* © → ✓";
        assert!(!contains_emoji_cluster(s));
        let clusters: Vec<_> = text_clusters(s).collect();
        assert_eq!(clusters.len(), s.chars().count());
        assert!(clusters.iter().all(|c| !c.is_emoji && c.char_len() == 1));
    }

    #[test]
    fn simple_and_compound_emoji_sequences_stay_atomic() {
        let s = "Hi 😀👍🏿❤️🧑‍💻1️⃣🇧🇷!";
        assert!(contains_emoji_cluster(s));
        assert_eq!(
            collect(s),
            vec![
                ("H", 0, 1, false),
                ("i", 1, 2, false),
                (" ", 2, 3, false),
                ("😀", 3, 4, true),
                ("👍🏿", 4, 6, true),
                ("❤️", 6, 8, true),
                ("🧑‍💻", 8, 11, true),
                ("1️⃣", 11, 14, true),
                ("🇧🇷", 14, 16, true),
                ("!", 16, 17, false),
            ]
        );
    }

    #[test]
    fn consecutive_flags_and_family_zwj_and_subdivision_flag_segment_cleanly() {
        let s = "🇧🇷🇺🇸👨‍👩‍👧‍👦🏴󠁧󠁢󠁥󠁮󠁧󠁿";
        let got: Vec<(&str, bool)> = text_clusters(s).map(|c| (c.text, c.is_emoji)).collect();
        assert_eq!(
            got,
            vec![("🇧🇷", true), ("🇺🇸", true), ("👨‍👩‍👧‍👦", true), ("🏴󠁧󠁢󠁥󠁮󠁧󠁿", true),]
        );
    }

    #[test]
    fn text_presentation_selector_keeps_monochrome_and_stays_attached() {
        let s = "❤\u{FE0E}❤\u{FE0F}";
        assert_eq!(
            collect(s),
            vec![("❤\u{FE0E}", 0, 2, false), ("❤\u{FE0F}", 2, 4, true)]
        );
    }

    #[test]
    fn cluster_cursor_navigation_and_snapping_never_split_emojis() {
        // Indices: 'A'(0..1), "👍🏿"(1..3), "🧑‍💻"(3..6), 'B'(6..7)
        let s = "A👍🏿🧑‍💻B";
        assert_eq!(next_cluster_char_offset(s, 0), 1);
        assert_eq!(next_cluster_char_offset(s, 1), 3);
        assert_eq!(next_cluster_char_offset(s, 2), 3); // mid-emoji jumps to end
        assert_eq!(next_cluster_char_offset(s, 3), 6);
        assert_eq!(next_cluster_char_offset(s, 4), 6);
        assert_eq!(next_cluster_char_offset(s, 6), 7);
        assert_eq!(next_cluster_char_offset(s, 7), 7);

        assert_eq!(prev_cluster_char_offset(s, 7), 6);
        assert_eq!(prev_cluster_char_offset(s, 6), 3);
        assert_eq!(prev_cluster_char_offset(s, 5), 3); // mid-emoji jumps to start
        assert_eq!(prev_cluster_char_offset(s, 3), 1);
        assert_eq!(prev_cluster_char_offset(s, 2), 1);
        assert_eq!(prev_cluster_char_offset(s, 1), 0);
        assert_eq!(prev_cluster_char_offset(s, 0), 0);

        assert_eq!(snap_char_offset_to_cluster(s, 0), 0);
        assert_eq!(snap_char_offset_to_cluster(s, 1), 1);
        assert_eq!(snap_char_offset_to_cluster(s, 2), 1);
        assert_eq!(snap_char_offset_to_cluster(s, 4), 3);
        assert_eq!(snap_char_offset_to_cluster(s, 5), 6);
        assert_eq!(snap_char_offset_to_cluster(s, 99), 7);
    }

    #[test]
    fn every_catalog_emoji_is_recognized_as_a_single_emoji_cluster() {
        for emoji in crate::emojis() {
            for tone in [crate::SkinTone::Yellow, crate::SkinTone::MediumDark] {
                let text = emoji.text(tone);
                let clusters: Vec<_> = text_clusters(&text).collect();
                assert_eq!(
                    clusters.len(),
                    1,
                    "catalog emoji {text:?} ({:x?}) split into {} clusters",
                    text.chars().map(u32::from).collect::<Vec<_>>(),
                    clusters.len()
                );
                assert!(
                    clusters[0].is_emoji,
                    "catalog emoji {text:?} ({:x?}) was not marked as emoji",
                    text.chars().map(u32::from).collect::<Vec<_>>()
                );
            }
        }
    }
}
