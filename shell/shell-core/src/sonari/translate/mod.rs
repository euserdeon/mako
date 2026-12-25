//! Translating pages on this computer: the languages there are, the packs that each pair of them
//! takes, what language a page is in, and when Sonari translates it by itself. The packs are those
//! of Firefox, made by Mozilla (MPL 2.0), each of one language into another, all of them from or
//! into English: any other pair goes through it.

use std::collections::{BTreeSet, HashMap};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::i18n::Language;

/// Every pack, as `> from into` and a line for each of its files: what it is, its size, its size
/// as it comes (gzip), its SHA-256 and its path. A file that is not the one listed is not kept.
const PACKS: &str = include_str!("packs.txt");
/// The commonest words of the languages that letters alone do not tell apart.
const WORDS: &str = include_str!("words.txt");
/// The language that every other goes through.
pub const HUB: &str = "en";
/// The languages most of what people come across is in, the commonest first.
pub const POPULAR: [&str; 12] = ["en", "es", "fr", "de", "pt", "it", "ja", "ru", "zh", "ko", "ar", "hi"];
/// How much of a text says what language it is in.
const SAMPLE: usize = 4000;
/// Fewer common words than this say nothing.
const FEWEST: usize = 4;

/// What a file is to the translator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Model,
    Shortlist,
    Vocabulary,
    SourceVocabulary,
    TargetVocabulary,
}

impl Kind {
    fn of(name: &str) -> Option<Self> {
        Some(match name {
            "model" => Self::Model,
            "lex" => Self::Shortlist,
            "vocab" => Self::Vocabulary,
            "srcvocab" => Self::SourceVocabulary,
            "trgvocab" => Self::TargetVocabulary,
            _ => return None,
        })
    }

    /// What the translator's page calls it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Model => "model",
            Self::Shortlist => "lex",
            Self::Vocabulary => "vocab",
            Self::SourceVocabulary => "srcvocab",
            Self::TargetVocabulary => "trgvocab",
        }
    }
}

/// A file of a pack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub kind: Kind,
    pub size: u64,
    /// What there is to download of it.
    pub packed: u64,
    pub sha256: &'static str,
    pub path: &'static str,
}

impl Piece {
    /// The file's own name, once unpacked.
    pub fn file(&self) -> &'static str {
        let name = self.path.rsplit('/').next().unwrap_or(self.path);
        name.strip_suffix(".gz").unwrap_or(name)
    }
}

/// What translates one language into another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pack {
    pub from: &'static str,
    pub into: &'static str,
    pub pieces: Vec<Piece>,
}

impl Pack {
    /// The name of its folder.
    pub fn id(&self) -> String {
        format!("{}-{}", self.from, self.into)
    }

    /// What there is to download, in bytes.
    pub fn packed(&self) -> u64 {
        self.pieces.iter().map(|piece| piece.packed).sum()
    }

    /// What it takes of the disk, in bytes.
    pub fn size(&self) -> u64 {
        self.pieces.iter().map(|piece| piece.size).sum()
    }
}

fn read_packs(text: &'static str) -> Vec<Pack> {
    let mut packs: Vec<Pack> = Vec::new();
    for line in text.lines() {
        let words: Vec<&'static str> = line.split_whitespace().collect();
        match words[..] {
            [">", from, into] => packs.push(Pack { from, into, pieces: Vec::new() }),
            [kind, size, packed, sha256, path] => {
                if let (Some(pack), Some(kind), Ok(size), Ok(packed)) = (packs.last_mut(), Kind::of(kind), size.parse(), packed.parse()) {
                    pack.pieces.push(Piece { kind, size, packed, sha256, path });
                }
            }
            _ => {}
        }
    }
    packs
}

pub fn packs() -> &'static [Pack] {
    static ALL: OnceLock<Vec<Pack>> = OnceLock::new();
    ALL.get_or_init(|| read_packs(PACKS))
}

pub fn pack(from: &str, into: &str) -> Option<&'static Pack> {
    packs().iter().find(|pack| pack.from == from && pack.into == into)
}

/// The packs that translate `from` into `into`, in order: one, or two through English. Bosnian,
/// Croatian and Serbian are one language to translate from, and none of them takes it.
pub fn route(from: &str, into: &str) -> Option<Vec<&'static Pack>> {
    if from == into || (from == "hbs" && matches!(into, "bs" | "hr" | "sr")) {
        return None;
    }
    if let Some(straight) = pack(from, into) {
        return Some(vec![straight]);
    }
    (from != HUB && into != HUB).then(|| Some(vec![pack(from, HUB)?, pack(HUB, into)?])).flatten()
}

/// The languages that pages can be translated from, into `into`.
pub fn sources(into: &str) -> Vec<&'static str> {
    let all: BTreeSet<&'static str> = packs().iter().map(|pack| pack.from).collect();
    all.into_iter().filter(|from| route(from, into).is_some()).collect()
}

/// The languages that pages can be translated into.
pub fn targets() -> Vec<&'static str> {
    let all: BTreeSet<&'static str> = packs().iter().map(|pack| pack.into).collect();
    all.into_iter().collect()
}

/// The packs that pages in `from` take to be read in `into`, each once.
pub fn needed(from: &[&str], into: &str) -> Vec<&'static Pack> {
    let mut all: Vec<&'static Pack> = Vec::new();
    for pack in from.iter().filter_map(|from| route(from, into)).flatten() {
        if !all.contains(&pack) {
            all.push(pack);
        }
    }
    all
}

/// Bytes in the megabytes that a button says: never none of them where there is something.
pub fn megabytes(bytes: u64) -> u32 {
    u32::try_from(bytes.div_ceil(1_000_000)).unwrap_or(u32::MAX)
}

/// What the packs call the language that `tag` names (`pt-BR`), as pages say theirs.
pub fn tongue(tag: &str) -> Option<&'static str> {
    let tag = tag.trim().to_ascii_lowercase().replace('_', "-");
    let mut parts = tag.split('-');
    let first = parts.next().unwrap_or_default();
    let name = match first {
        "zh" | "yue" => {
            if parts.any(|part| matches!(part, "hant" | "tw" | "hk" | "mo")) || first == "yue" { "zh_hant" } else { "zh" }
        }
        "hr" | "bs" | "sr" | "sh" => "hbs",
        "nb" | "nn" => "no",
        "iw" => "he",
        "in" => "id",
        "fil" => "tl",
        other => other,
    };
    packs().iter().flat_map(|pack| [pack.from, pack.into]).find(|known| *known == name)
}

/// As [`tongue`], of a language to read in: those written alike are apart there.
pub fn tongue_into(tag: &str) -> Option<&'static str> {
    let lower = tag.trim().to_ascii_lowercase();
    let first = lower.split(['-', '_']).next().unwrap_or_default();
    targets().into_iter().find(|known| *known == first).or_else(|| tongue(tag).filter(|known| targets().contains(known)))
}

/// What `code` is called, by the `tongues` of the words of Sonari ([`SonariStrings`]), as in the
/// middle of a sentence.
///
/// [`SonariStrings`]: crate::i18n::SonariStrings
pub fn name_of(tongues: &'static str, code: &str) -> &'static str {
    let name = tongues.split('|').filter_map(|one| one.split_once('=')).find(|(of, _)| *of == code);
    name.map_or("", |(_, name)| name)
}

/// The same, by itself or at the start of a line.
pub fn name_alone(tongues: &'static str, code: &str) -> String {
    let mut letters = name_of(tongues, code).chars();
    letters.next().map_or(String::new(), |first| first.to_uppercase().chain(letters).collect())
}

/// `codes` as a person looks through them: by name, in the order of the alphabet.
pub fn by_name(tongues: &'static str, codes: &[&'static str]) -> Vec<&'static str> {
    let plain = |code: &str| -> String {
        let bare = |c: char| match c {
            'á' | 'à' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' => 'e',
            'í' | 'ì' | 'î' => 'i',
            'ó' | 'ò' | 'ô' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            c => c,
        };
        name_of(tongues, code).to_lowercase().chars().map(bare).collect()
    };
    let mut codes = codes.to_vec();
    codes.sort_by_cached_key(|code| plain(code));
    codes
}

// ----- What language a text is in -----

/// The language that the letters of `text` say by themselves, and whether most of them are Latin
/// or Cyrillic, which say little.
fn by_letters(text: &str) -> (Option<&'static str>, bool) {
    let mut seen = [0usize; 16];
    let (mut all, mut open) = (0usize, 0usize);
    let mut persian = 0usize;
    let mut urdu = 0usize;
    for c in text.chars().filter(|c| c.is_alphabetic()) {
        all += 1;
        let at = match u32::from(c) {
            0x3040..=0x30FF => 0,
            0xAC00..=0xD7AF | 0x1100..=0x11FF => 1,
            0x4E00..=0x9FFF => 2,
            0x0E00..=0x0E7F => 3,
            0x0590..=0x05FF => 4,
            0x0600..=0x06FF => {
                persian += usize::from(matches!(c, 'پ' | 'چ' | 'ژ' | 'گ' | 'ک' | 'ی'));
                urdu += usize::from(matches!(c, 'ٹ' | 'ڈ' | 'ڑ' | 'ں' | 'ے' | 'ہ'));
                5
            }
            0x0370..=0x03FF => 6,
            0x0900..=0x097F => 7,
            0x0980..=0x09FF => 8,
            0x0A80..=0x0AFF => 9,
            0x0B80..=0x0BFF => 10,
            0x0C00..=0x0C7F => 11,
            0x0C80..=0x0CFF => 12,
            0x0D00..=0x0D7F => 13,
            _ => {
                open += 1;
                continue;
            }
        };
        seen[at] += 1;
    }
    if all < 12 {
        return (None, false);
    }
    // Japanese is written with Chinese's letters too: a tenth of its own is enough.
    if seen[0] * 10 >= all {
        return (Some("ja"), false);
    }
    let names = ["ja", "ko", "zh", "th", "he", "ar", "el", "hi", "bn", "gu", "ta", "te", "kn", "ml"];
    let most = (0..names.len()).max_by_key(|&at| seen[at]).unwrap_or_default();
    if seen[most] * 10 >= all * 4 {
        let name = match names[most] {
            "ar" if urdu * 25 > all => "ur",
            "ar" if persian * 25 > all => "fa",
            name => name,
        };
        return (Some(name), false);
    }
    (None, open * 2 > all)
}

/// The languages of [`WORDS`], and each of its words with those it is common in.
type CommonWords = (Vec<&'static str>, HashMap<&'static str, Vec<usize>>);

fn common_words() -> &'static CommonWords {
    static ALL: OnceLock<CommonWords> = OnceLock::new();
    ALL.get_or_init(|| {
        let (mut names, mut common) = (Vec::new(), HashMap::<&'static str, Vec<usize>>::new());
        for line in WORDS.lines() {
            let mut words = line.split(' ');
            let Some(name) = words.next().filter(|name| !name.is_empty()) else { continue };
            for word in words {
                let of = common.entry(word).or_default();
                if of.last() != Some(&names.len()) {
                    of.push(names.len());
                }
            }
            names.push(name);
        }
        (names, common)
    })
}

/// The language `text` is in, when it says so plainly.
pub fn told_by(text: &str) -> Option<&'static str> {
    let text: String = text.chars().take(SAMPLE).collect::<String>().to_lowercase();
    let (name, open) = by_letters(&text);
    if name.is_some() || !open {
        return name;
    }
    let words: Vec<&str> = text.split(|c: char| !c.is_alphabetic()).filter(|word| !word.is_empty()).collect();
    let (names, common) = common_words();
    // Of each language, how many of its words there are, and how many different ones: "a" alone is
    // in many languages.
    let mut seen = vec![(0usize, 0usize); names.len()];
    let mut met: BTreeSet<&str> = BTreeSet::new();
    for word in &words {
        let Some(of) = common.get(word) else { continue };
        let new = usize::from(met.insert(word));
        for &at in of {
            seen[at].0 += 1;
            seen[at].1 += new;
        }
    }
    let mut best: [(f32, &'static str); 2] = [(0.0, ""); 2];
    for (name, (hits, kinds)) in names.iter().zip(seen) {
        let score = hits as f32 / words.len().max(1) as f32 * (kinds as f32).sqrt();
        if hits >= FEWEST && kinds >= 3 && score > best[1].0 {
            best[1] = (score, name);
            best.sort_by(|a, b| b.0.total_cmp(&a.0));
        }
    }
    let [first, second] = best;
    (first.0 > 0.25 && first.0 > second.0 * 1.12).then_some(first.1)
}

/// The language of a page that `says` it is in one, with `text` in it: what it says goes, unless
/// its words plainly tell of another, as with sites made from a template and never told.
pub fn page_tongue(says: &str, text: &str) -> Option<&'static str> {
    let said = tongue(says);
    let read = told_by(text);
    match (said, read) {
        // These are told apart by few words.
        (Some(said), Some(read)) if alike(said, read) => Some(said),
        (_, Some(read)) => Some(read),
        (said, None) => said,
    }
}

fn alike(a: &str, b: &str) -> bool {
    const KIN: [&[&str]; 4] = [&["no", "da"], &["id", "ms"], &["zh", "zh_hant"], &["pt", "gl"]];
    a == b || KIN.iter().any(|kin| kin.contains(&a) && kin.contains(&b))
}

// ----- What the person wants -----

/// How pages are translated: none is by itself, only when the person asks for it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TranslateSettings {
    /// The language to read in; none is what [`Reader`] tells.
    pub into: Option<String>,
    /// Nothing in the field says that a page can be translated.
    pub quiet: bool,
    /// The languages left as they are.
    pub never: Vec<String>,
    /// The page of the packs was shown, or is not to be.
    pub offered: bool,
}

/// What the person reads, as far as can be told before they choose it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reader {
    /// The language pages are read in.
    into: &'static str,
    /// That is Windows' language, which Sonari does not speak.
    pub of_windows: bool,
    /// The language they read already, where Sonari does not speak it.
    own: Option<&'static str>,
}

impl Default for Reader {
    fn default() -> Self {
        Self { into: HUB, of_windows: false, own: None }
    }
}

impl Reader {
    /// Of a Sonari that speaks `speaks`, with Windows in `windows` (`ja-JP`). It speaks English to
    /// who has a language it does not know, so English says nothing of what they read: Windows does.
    pub fn new(speaks: Language, windows: &str) -> Self {
        let known = tongue(Language::from_locale_tag(windows).code());
        let own = tongue(windows).filter(|own| speaks == Language::EnUs && known != Some(*own));
        let theirs = own.and_then(|_| tongue_into(windows));
        Self { into: theirs.or_else(|| tongue_into(speaks.code())).unwrap_or(HUB), of_windows: theirs.is_some(), own }
    }
}

/// What Sonari does about a page in another language.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Nothing is said: it can be read as it is, or cannot be translated.
    Quiet,
    /// The field offers it.
    Offer,
}

impl TranslateSettings {
    /// The language to read in: the one chosen, or the one that `reader` has.
    pub fn target(&self, reader: Reader) -> &'static str {
        self.into.as_deref().and_then(tongue_into).unwrap_or(reader.into)
    }

    /// Whether `reader` reads pages in `from` as they are. Who chose what to read in is taken at
    /// their word.
    fn reads(&self, from: &str, reader: Reader) -> bool {
        self.into.is_none() && reader.own.is_some_and(|own| alike(from, own))
    }

    /// The languages that `reader` may want pages translated from.
    pub fn sources(&self, reader: Reader) -> Vec<&'static str> {
        sources(self.target(reader)).into_iter().filter(|from| !self.reads(from, reader)).collect()
    }

    pub fn leaves(&self, from: &str) -> bool {
        self.never.iter().any(|left| left == from)
    }

    /// Whether pages in `from` are left as they are from now on.
    pub fn leave(&mut self, from: &str, on: bool) {
        self.never.retain(|left| left != from);
        if on {
            self.never.push(from.to_string());
        }
    }

    /// What to do about a page in `from` for `reader`; `site` is whether its site may be translated.
    pub fn plan(&self, from: &str, reader: Reader, site: bool) -> Plan {
        let into = self.target(reader);
        if self.quiet || alike(from, into) || self.reads(from, reader) || !site || self.leaves(from) || route(from, into).is_none() {
            Plan::Quiet
        } else {
            Plan::Offer
        }
    }

    pub fn sanitize(&mut self) {
        self.into = self.into.take().and_then(|into| tongue_into(&into)).map(str::to_string);
        self.never.retain(|left| tongue(left) == Some(left.as_str()));
        self.never.sort();
        self.never.dedup();
    }
}

#[cfg(test)]
mod tests;
