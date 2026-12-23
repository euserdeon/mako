//! The emoji picker's emojis: which there are, what each is called and found by, and which were
//! used last.
//!
//! The list and the names are Unicode's (`i18n/emoji`, made by `scripts/emoji-names.py`): a line
//! for each emoji, the same line in every language. The order is macOS's.

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::i18n::Language;
use crate::menu_bar::fold_latin_lower;

const LIST: &str = include_str!("i18n/emoji/list.txt");
/// Where the tone goes in an emoji that takes one.
const TONE_PLACE: char = '\u{1F3FB}';
/// Asks for the picture of a character that is also plain text.
const PICTURE: char = '\u{FE0F}';
/// The characters that are no emoji, a line for each group, in macOS's order.
const SYMBOLS: &str = include_str!("i18n/emoji/symbols.txt");
/// How many of those used last are kept: five rows of the picker.
pub const RECENT_EMOJIS: usize = 30;

/// The picker's groups, in its order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EmojiGroup {
    People,
    Nature,
    Food,
    Activity,
    Travel,
    Objects,
    Symbols,
    Flags,
}

impl EmojiGroup {
    pub const ALL: [Self; 8] = [
        Self::People,
        Self::Nature,
        Self::Food,
        Self::Activity,
        Self::Travel,
        Self::Objects,
        Self::Symbols,
        Self::Flags,
    ];

    fn from_key(key: &str) -> Option<Self> {
        Some(match key {
            "people" => Self::People,
            "nature" => Self::Nature,
            "food" => Self::Food,
            "activity" => Self::Activity,
            "travel" => Self::Travel,
            "objects" => Self::Objects,
            "symbols" => Self::Symbols,
            "flags" => Self::Flags,
            _ => return None,
        })
    }
}

/// The skin of the emojis that have one. `Yellow` is nobody's: the emoji as it comes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkinTone {
    #[default]
    Yellow,
    Light,
    MediumLight,
    Medium,
    MediumDark,
    Dark,
}

impl SkinTone {
    pub const ALL: [Self; 6] =
        [Self::Yellow, Self::Light, Self::MediumLight, Self::Medium, Self::MediumDark, Self::Dark];

    const fn mark(self) -> Option<char> {
        match self {
            Self::Yellow => None,
            Self::Light => Some('\u{1F3FB}'),
            Self::MediumLight => Some('\u{1F3FC}'),
            Self::Medium => Some('\u{1F3FD}'),
            Self::MediumDark => Some('\u{1F3FE}'),
            Self::Dark => Some('\u{1F3FF}'),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Emoji {
    pub group: EmojiGroup,
    plain: String,
    /// The same with a tone in it, at `TONE_PLACE`; `None` when it has no skin.
    toned: Option<String>,
}

impl Emoji {
    /// What is typed: the emoji as it comes, or in `tone` when it has a skin.
    pub fn text(&self, tone: SkinTone) -> String {
        match (tone.mark(), &self.toned) {
            (Some(mark), Some(toned)) => toned.replace(TONE_PLACE, mark.encode_utf8(&mut [0; 4])),
            _ => self.plain.clone(),
        }
    }

    pub const fn has_skin(&self) -> bool {
        self.toned.is_some()
    }

    /// A country's flag: two letters, which a font with no flags shows as letters.
    pub fn is_country(&self) -> bool {
        self.plain.chars().all(|c| ('\u{1F1E6}'..='\u{1F1FF}').contains(&c))
    }
}

/// Every emoji, group by group.
pub fn emojis() -> &'static [Emoji] {
    static ALL: OnceLock<Vec<Emoji>> = OnceLock::new();
    ALL.get_or_init(|| {
        let mut group = EmojiGroup::People;
        let mut all = Vec::with_capacity(2000);
        for line in LIST.lines() {
            if let Some(key) = line.strip_prefix('@') {
                group = EmojiGroup::from_key(key).unwrap_or(group);
                continue;
            }
            let (plain, toned) = line.split_once('=').map_or((line, None), |(a, b)| (a, Some(b)));
            all.push(Emoji { group, plain: spelled(plain), toned: toned.map(spelled) });
        }
        all
    })
}

/// The characters that come after the emojis, group by group: letter-like ones, pictographs,
/// bullets and stars, technical ones, and signs.
pub fn emoji_symbols() -> &'static [Vec<&'static str>] {
    static ALL: OnceLock<Vec<Vec<&'static str>>> = OnceLock::new();
    ALL.get_or_init(|| SYMBOLS.lines().map(|group| group.split(' ').collect()).collect())
}

fn spelled(points: &str) -> String {
    let point = |p: &str| if p == "T" { Some(TONE_PLACE) } else { char::from_u32(u32::from_str_radix(p, 16).ok()?) };
    points.split(' ').filter_map(point).collect()
}

/// Which emoji `text` is, and in which tone.
pub fn emoji_at(text: &str) -> Option<(usize, SkinTone)> {
    static PLACES: OnceLock<HashMap<String, usize>> = OnceLock::new();
    let bare = |text: &str| -> String {
        text.chars().filter(|&c| c != PICTURE && !SkinTone::ALL.iter().any(|t| t.mark() == Some(c))).collect()
    };
    let places = PLACES.get_or_init(|| emojis().iter().enumerate().map(|(i, e)| (bare(&e.plain), i)).collect());
    let at = *places.get(&bare(text))?;
    let tone = SkinTone::ALL.into_iter().find(|t| t.mark().is_some_and(|mark| text.contains(mark)));
    Some((at, tone.unwrap_or_default()))
}

/// What the emojis are called in one language, and the words each is found by.
pub struct EmojiNames {
    lines: Vec<Named>,
}

struct Named {
    name: &'static str,
    /// The name, then its other words, with no accents nor capitals.
    words: Vec<String>,
}

impl EmojiNames {
    fn read(text: &'static str) -> Self {
        let named = |line: &'static str| {
            let mut parts = line.split('|');
            let name = parts.next().unwrap_or_default();
            Named { name, words: std::iter::once(name).chain(parts).map(fold_latin_lower).collect() }
        };
        Self { lines: text.lines().map(named).collect() }
    }

    /// The name of the emoji at `at`, or nothing.
    pub fn name(&self, at: usize) -> &'static str {
        self.lines.get(at).map_or("", |line| line.name)
    }

    /// How well the emoji at `at` answers `asked` (words with no accents nor capitals), the lowest
    /// the best. Every word has to be the start of one of its own.
    fn rank(&self, at: usize, asked: &[&str]) -> Option<u32> {
        let words = &self.lines.get(at)?.words;
        let whole = asked.join(" ");
        if words[0] == whole {
            return Some(0);
        }
        let mut worst = 0;
        for word in asked {
            let starts = |text: &str| text.split([' ', '-', ':', '’', '\'']).any(|w| w.starts_with(word));
            let place = words.iter().position(|text| starts(text))?;
            worst = worst.max(match place {
                0 if words[0].starts_with(word) => 1,
                0 => 2,
                _ if words.iter().any(|text| text == word) => 3,
                _ => 4,
            });
        }
        Some(worst)
    }
}

/// The names in `lang`.
pub fn emoji_names(lang: Language) -> &'static EmojiNames {
    static NAMES: [OnceLock<EmojiNames>; 6] = [const { OnceLock::new() }; 6];
    let (slot, text) = match lang {
        Language::EnUs => (0, include_str!("i18n/emoji/en_us.txt")),
        Language::PtBr => (1, include_str!("i18n/emoji/pt_br.txt")),
        Language::EsEs => (2, include_str!("i18n/emoji/es_es.txt")),
        Language::FrFr => (3, include_str!("i18n/emoji/fr_fr.txt")),
        Language::DeDe => (4, include_str!("i18n/emoji/de_de.txt")),
        Language::ItIt => (5, include_str!("i18n/emoji/it_it.txt")),
    };
    NAMES[slot].get_or_init(|| EmojiNames::read(text))
}

/// The emojis found by `query`, the best first: by their names in `lang`, then in English, which
/// many know them by. An emoji asked for by itself is found too.
pub fn find_emojis(query: &str, lang: Language) -> Vec<usize> {
    if let Some((at, _)) = emoji_at(query.trim()).filter(|_| !query.trim().is_empty()) {
        return vec![at];
    }
    let folded = fold_latin_lower(query);
    let asked: Vec<&str> = folded.split_whitespace().collect();
    if asked.is_empty() {
        return Vec::new();
    }
    let (own, english) = (emoji_names(lang), emoji_names(Language::EnUs));
    let rank = |at| {
        own.rank(at, &asked)
            .or_else(|| (lang != Language::EnUs).then(|| english.rank(at, &asked))?.map(|rank| rank + 10))
    };
    let mut found: Vec<(u32, usize)> = (0..emojis().len()).filter_map(|at| Some((rank(at)?, at))).collect();
    found.sort_unstable();
    found.into_iter().map(|(_, at)| at).collect()
}

/// What the picker remembers from one time to the next.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EmojiHabits {
    /// As they were typed, the last one first.
    pub recent: Vec<String>,
    /// The skin last chosen for each emoji, by the emoji as it comes.
    pub tones: BTreeMap<String, SkinTone>,
}

impl EmojiHabits {
    /// The skin `emoji` was last typed with.
    pub fn tone_of(&self, emoji: &Emoji) -> SkinTone {
        self.tones.get(&emoji.plain).copied().unwrap_or_default()
    }

    /// `emoji` comes in `tone` from now on.
    pub fn choose_tone(&mut self, emoji: &Emoji, tone: SkinTone) {
        if tone == SkinTone::Yellow || !emoji.has_skin() {
            self.tones.remove(&emoji.plain);
        } else {
            self.tones.insert(emoji.plain.clone(), tone);
        }
    }

    /// `text` was typed: it goes to the front, in place of the same emoji in another tone.
    pub fn used(&mut self, text: &str) {
        let Some((at, _)) = emoji_at(text) else { return };
        self.recent.retain(|had| emoji_at(had).is_some_and(|(it, _)| it != at));
        self.recent.insert(0, text.to_string());
        self.recent.truncate(RECENT_EMOJIS);
    }

    /// Read from a file anybody can write to: only emojis, each once, and no more than are kept.
    pub fn sanitize(&mut self) {
        let mut seen = Vec::new();
        self.recent.retain(|had| match emoji_at(had) {
            Some((at, _)) if !seen.contains(&at) => {
                seen.push(at);
                true
            }
            _ => false,
        });
        self.recent.truncate(RECENT_EMOJIS);
        self.tones.retain(|text, _| emoji_at(text).is_some_and(|(at, _)| emojis()[at].plain == *text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(query: &str, lang: Language) -> Vec<String> {
        find_emojis(query, lang).into_iter().take(12).map(|at| emojis()[at].text(SkinTone::Yellow)).collect()
    }

    #[test]
    fn every_language_names_every_emoji() {
        assert!(emojis().len() > 1900);
        for lang in Language::ALL {
            let names = emoji_names(lang);
            assert_eq!(names.lines.len(), emojis().len(), "{lang:?}");
            assert!((0..emojis().len()).all(|at| !names.name(at).is_empty()), "{lang:?}");
        }
    }

    #[test]
    fn every_group_has_its_own_run_of_the_list() {
        let mut runs: Vec<EmojiGroup> = emojis().iter().map(|e| e.group).collect();
        runs.dedup();
        assert_eq!(runs, EmojiGroup::ALL);
    }

    #[test]
    fn no_emoji_is_there_twice_and_each_is_found_again() {
        for (at, emoji) in emojis().iter().enumerate() {
            for tone in SkinTone::ALL {
                let expected = if emoji.has_skin() { tone } else { SkinTone::Yellow };
                assert_eq!(emoji_at(&emoji.text(tone)), Some((at, expected)), "{}", emoji.plain);
            }
        }
    }

    #[test]
    fn the_symbols_come_in_their_groups_and_none_is_an_emoji_in_colour() {
        let groups = emoji_symbols();
        assert_eq!(groups.len(), 5);
        for text in groups.iter().flatten() {
            assert!((1..=2).contains(&text.chars().count()), "{text:?}");
            // One that has a picture too asks for its text.
            let picture = emoji_at(text).map(|(at, _)| at);
            assert!(!text.contains(PICTURE) && picture.is_none_or(|at| emojis()[at].plain != *text), "{text:?}");
        }
    }

    #[test]
    fn a_tone_goes_where_unicode_has_it() {
        let toned = |plain: &str, tone| emojis()[emoji_at(plain).unwrap().0].text(tone);
        assert_eq!(toned("👍", SkinTone::Dark), "👍🏿");
        // The picture selector gives way to the tone.
        assert_eq!(toned("☝️", SkinTone::Light), "☝🏻");
        // Both people take it.
        assert_eq!(toned("🧑‍🤝‍🧑", SkinTone::Medium), "🧑🏽‍🤝‍🧑🏽");
        assert_eq!(toned("💀", SkinTone::Dark), "💀");
    }

    #[test]
    fn the_search_goes_by_the_language_with_or_without_accents() {
        assert_eq!(found("caveira", Language::PtBr)[0], "💀");
        assert_eq!(found("coracao vermelho", Language::PtBr)[0], "❤️");
        assert_eq!(found("coração vermelho", Language::PtBr)[0], "❤️");
        assert_eq!(found("brasil", Language::PtBr)[0], "🇧🇷");
        assert_eq!(found("skull", Language::EnUs)[0], "💀");
        assert_eq!(found("totenkopf", Language::DeDe)[0], "💀");
    }

    #[test]
    fn english_finds_too_but_after_the_language() {
        assert_eq!(found("skull", Language::PtBr)[0], "💀");
        // "pain" is bread in French before it is anything in English.
        assert_eq!(found("pain", Language::FrFr)[0], "🍞");
    }

    #[test]
    fn every_word_counts_and_nothing_finds_nothing() {
        let hearts = find_emojis("heart", Language::EnUs).len();
        let blue = find_emojis("blue heart", Language::EnUs);
        assert!(!blue.is_empty() && blue.len() < hearts);
        assert!(find_emojis("", Language::EnUs).is_empty());
        assert!(find_emojis("   ", Language::EnUs).is_empty());
        assert!(find_emojis("xqzwv", Language::EnUs).is_empty());
        assert_eq!(found("👍🏿", Language::PtBr), ["👍"]);
    }

    #[test]
    fn the_last_used_come_first_once_each() {
        let mut habits = EmojiHabits::default();
        for text in ["💀", "👍", "😂", "💀", "👍🏿", "not one"] {
            habits.used(text);
        }
        assert_eq!(habits.recent, ["👍🏿", "💀", "😂"]);
        for emoji in &emojis()[..60] {
            habits.used(&emoji.text(SkinTone::Yellow));
        }
        assert_eq!(habits.recent.len(), RECENT_EMOJIS);
    }

    #[test]
    fn a_file_that_was_touched_or_is_old_still_loads() {
        let mut habits: EmojiHabits = serde_json::from_str(r#"{"recent":["💀","x","💀","👍🏽"]}"#).unwrap();
        habits.sanitize();
        assert_eq!(habits.recent, ["💀", "👍🏽"]);
        assert!(habits.tones.is_empty());
        let thumb = &emojis()[emoji_at("👍").unwrap().0];
        habits.choose_tone(thumb, SkinTone::Medium);
        habits.tones.insert("nothing".into(), SkinTone::Dark);
        habits.sanitize();
        assert_eq!((habits.tones.len(), habits.tone_of(thumb)), (1, SkinTone::Medium));
        let again: EmojiHabits = serde_json::from_str(&serde_json::to_string(&habits).unwrap()).unwrap();
        assert_eq!(again, habits);
        habits.choose_tone(thumb, SkinTone::Yellow);
        assert!(habits.tones.is_empty(), "as it comes there is nothing to remember");
        assert_eq!(serde_json::from_str::<EmojiHabits>("{}").unwrap(), EmojiHabits::default());
    }
}
