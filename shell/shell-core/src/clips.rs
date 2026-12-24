//! What Mako's clipboard (Win+V) keeps, and its rules, without a clipboard, a disk or a clock.
//!
//! - [`ClipboardPreferences`]: Settings → Default Apps → Clipboard.
//! - [`Clip`]: one copy, as the list shows it; [`ClipContents`] is all of it, to paste it again.
//! - [`ClipShelf`]: the copies kept: the same thing copied again comes back to the top, the oldest
//!   leave, what is pinned stays.
//! - [`arrange_clips`]: what the panel lists, for what is typed in its field.

use serde::{Deserialize, Serialize};

use crate::calendar::DateTime;
use crate::i18n::fill;
use crate::i18n::format::{format_clock_time, format_day_month, month_in_a_sentence};
use crate::i18n::{Language, UiStrings, ui_strings};
use crate::menu_bar::fold_latin_lower;

// ---- Preferences ---------------------------------------------------------------------------

/// For how long a copy is kept. What is pinned has no end.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipKeep {
    HalfHour,
    EightHours,
    Day,
    #[default]
    Week,
    Month,
}

impl ClipKeep {
    pub const ALL: [Self; 5] = [Self::HalfHour, Self::EightHours, Self::Day, Self::Week, Self::Month];

    pub const fn seconds(self) -> i64 {
        const HOUR: i64 = 60 * 60;
        match self {
            Self::HalfHour => HOUR / 2,
            Self::EightHours => 8 * HOUR,
            Self::Day => 24 * HOUR,
            Self::Week => 7 * 24 * HOUR,
            Self::Month => 30 * 24 * HOUR,
        }
    }
}

/// Settings → Default Apps → Clipboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipboardPreferences {
    /// Win+V opens Mako's clipboard. Off, the key is Windows' again and Mako keeps nothing.
    pub win_v: bool,
    pub keep: ClipKeep,
    /// The copies are still there after a restart, in files only the user's account can read.
    pub across_restarts: bool,
}

impl Default for ClipboardPreferences {
    fn default() -> Self {
        Self { win_v: true, keep: ClipKeep::default(), across_restarts: true }
    }
}

// ---- One copy ------------------------------------------------------------------------------

/// How much of a text the list keeps at hand, to show and to search.
pub const CLIP_HEAD_BYTES: usize = 4 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipKind {
    Text,
    Link,
    Image,
    Files,
}

/// The app a copy came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipApp {
    pub path: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clip {
    pub id: u64,
    pub kind: ClipKind,
    /// The start of the text, the whole link, or the files' paths, one on each line.
    #[serde(default)]
    pub text: String,
    /// The text has a format of its own (bold, a table…).
    #[serde(default)]
    pub rich: bool,
    /// How many files there are: [`Self::text`] may stop before the last.
    #[serde(default)]
    pub count: u32,
    /// An image's size, in pixels.
    #[serde(default)]
    pub size: Option<(u32, u32)>,
    #[serde(default)]
    pub app: Option<ClipApp>,
    /// Seconds since 1970, UTC.
    pub at: i64,
    #[serde(default)]
    pub pinned: bool,
    /// When it was let loose of a pin: its time starts over there.
    #[serde(default)]
    pub loose_at: i64,
    /// Tells one content from another.
    pub digest: String,
    /// What it takes to keep it whole.
    pub bytes: u64,
}

impl Clip {
    /// The files' paths.
    pub fn files(&self) -> impl Iterator<Item = &str> {
        let lines = if self.kind == ClipKind::Files { self.text.as_str() } else { "" };
        lines.lines().filter(|line| !line.is_empty())
    }

    /// When it leaves by itself, if it does.
    fn ends_at(&self, keep: ClipKeep) -> Option<i64> {
        (!self.pinned).then(|| self.at.max(self.loose_at) + keep.seconds())
    }

    /// What can be pasted without its format: whatever has text and more than it.
    pub const fn has_plain_text(&self) -> bool {
        matches!(self.kind, ClipKind::Text | ClipKind::Link | ClipKind::Files)
    }
}

/// What a text is: one web address and nothing else is a link.
pub fn kind_of_text(text: &str) -> ClipKind {
    let text = text.trim();
    let lower: String = text.chars().take(8).collect::<String>().to_ascii_lowercase();
    let rest = ["https://", "http://", "ftp://", "mailto:", "www."]
        .into_iter()
        .find(|start| lower.starts_with(start))
        .map(|start| &text[start.len()..]);
    match rest {
        Some(rest) if !rest.is_empty() && !text.contains(char::is_whitespace) => ClipKind::Link,
        _ => ClipKind::Text,
    }
}

/// The first of `files`, one on each line, as many as fit in [`CLIP_HEAD_BYTES`].
pub fn head_of_files(files: &[String]) -> String {
    let mut head = String::new();
    for file in files {
        if !head.is_empty() {
            if head.len() + file.len() >= CLIP_HEAD_BYTES {
                break;
            }
            head.push('\n');
        }
        head.push_str(file);
    }
    head
}

/// The start of `text`, [`CLIP_HEAD_BYTES`] at most, without breaking a letter.
pub fn head_of_text(text: &str) -> &str {
    if text.len() <= CLIP_HEAD_BYTES {
        return text;
    }
    let mut end = CLIP_HEAD_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

// ---- All of a copy -------------------------------------------------------------------------

/// A copy whole, in every form it is pasted in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClipContents {
    pub text: Option<String>,
    /// The clipboard's "HTML Format" and "Rich Text Format", byte by byte.
    pub html: Option<Vec<u8>>,
    pub rtf: Option<Vec<u8>>,
    pub png: Option<Vec<u8>>,
    pub files: Vec<String>,
}

impl ClipContents {
    const MARK: &'static [u8; 4] = b"MKC1";

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = Self::MARK.to_vec();
        let mut part = |tag: u8, bytes: &[u8]| {
            out.push(tag);
            out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
            out.extend_from_slice(bytes);
        };
        if let Some(text) = &self.text {
            part(b'T', text.as_bytes());
        }
        if let Some(html) = &self.html {
            part(b'H', html);
        }
        if let Some(rtf) = &self.rtf {
            part(b'R', rtf);
        }
        if let Some(png) = &self.png {
            part(b'P', png);
        }
        for file in &self.files {
            part(b'F', file.as_bytes());
        }
        out
    }

    /// `None` for bytes that are not [`Self::to_bytes`]' own, cut short included.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let mut rest = bytes.strip_prefix(Self::MARK.as_slice())?;
        let mut contents = Self::default();
        while let Some((tag, after)) = rest.split_first() {
            let (length, after) = after.split_first_chunk::<8>()?;
            let length = usize::try_from(u64::from_le_bytes(*length)).ok()?;
            if after.len() < length {
                return None;
            }
            let (part, after) = after.split_at(length);
            let words = || String::from_utf8(part.to_vec()).ok();
            match tag {
                b'T' => contents.text = Some(words()?),
                b'H' => contents.html = Some(part.to_vec()),
                b'R' => contents.rtf = Some(part.to_vec()),
                b'P' => contents.png = Some(part.to_vec()),
                b'F' => contents.files.push(words()?),
                _ => return None,
            }
            rest = after;
        }
        Some(contents)
    }

    /// Its text and nothing else: files as their paths. `None` for an image.
    pub fn plain(&self) -> Option<String> {
        match &self.text {
            Some(text) => Some(text.clone()),
            None if !self.files.is_empty() => Some(self.files.join("\r\n")),
            None => None,
        }
    }
}

// ---- The copies kept -----------------------------------------------------------------------

/// The most copies kept, beside those pinned.
pub const MAX_CLIPS: usize = 200;
/// The most that can be pinned: they never leave by themselves.
pub const MAX_PINNED_CLIPS: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipShelf {
    /// The newest first.
    clips: Vec<Clip>,
    /// The next copy's `id`: none is used twice, not even after a restart.
    next: u64,
}

impl Default for ClipShelf {
    fn default() -> Self {
        Self { clips: Vec::new(), next: 1 }
    }
}

/// What [`ClipShelf::add`] did with a copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Added {
    pub id: u64,
    /// The copies that left to make room.
    pub gone: Vec<u64>,
}

impl ClipShelf {
    pub fn clips(&self) -> &[Clip] {
        &self.clips
    }

    pub fn get(&self, id: u64) -> Option<&Clip> {
        self.clips.iter().find(|clip| clip.id == id)
    }

    /// Puts a copy at the top. The same content copied before is that one again: it keeps its
    /// `id` and its pin, and takes the new time, app and format. `most_bytes` is all the room
    /// there is.
    pub fn add(&mut self, mut clip: Clip, most_bytes: u64) -> Added {
        match self.clips.iter().position(|old| old.kind == clip.kind && old.digest == clip.digest) {
            Some(at) => {
                let old = self.clips.remove(at);
                clip.id = old.id;
                clip.pinned = old.pinned;
                clip.app = clip.app.or(old.app);
            }
            None => {
                clip.id = self.next;
                self.next += 1;
            }
        }
        let id = clip.id;
        self.clips.insert(0, clip);
        Added { id, gone: self.trim(most_bytes) }
    }

    /// Lets the oldest go until the rest fits. The newest and what is pinned stay.
    pub fn trim(&mut self, most_bytes: u64) -> Vec<u64> {
        let mut loose = self.clips.iter().filter(|clip| !clip.pinned).count();
        let mut bytes: u64 = self.clips.iter().map(|clip| clip.bytes).sum();
        let mut gone = Vec::new();
        for at in (1..self.clips.len()).rev() {
            if loose <= MAX_CLIPS && bytes <= most_bytes {
                break;
            }
            if !self.clips[at].pinned {
                let clip = self.clips.remove(at);
                loose -= 1;
                bytes -= clip.bytes;
                gone.push(clip.id);
            }
        }
        gone
    }

    /// Lets go of what was copied more than `keep` ago.
    pub fn expire(&mut self, keep: ClipKeep, now: i64) -> Vec<u64> {
        let mut gone = Vec::new();
        self.clips.retain(|clip| {
            let stays = clip.ends_at(keep).is_none_or(|end| now < end);
            if !stays {
                gone.push(clip.id);
            }
            stays
        });
        gone
    }

    /// When the next one leaves.
    pub fn next_to_expire(&self, keep: ClipKeep) -> Option<i64> {
        self.clips.iter().filter_map(|clip| clip.ends_at(keep)).min()
    }

    pub fn remove(&mut self, id: u64) -> Option<Clip> {
        let at = self.clips.iter().position(|clip| clip.id == id)?;
        Some(self.clips.remove(at))
    }

    /// Whether there is room for one more pin.
    pub fn can_pin(&self) -> bool {
        self.clips.iter().filter(|clip| clip.pinned).count() < MAX_PINNED_CLIPS
    }

    /// Pins or lets loose, and says whether it did.
    pub fn pin(&mut self, id: u64, pinned: bool, now: i64) -> bool {
        if pinned && !self.can_pin() {
            return false;
        }
        match self.clips.iter_mut().find(|clip| clip.id == id) {
            Some(clip) if clip.pinned != pinned => {
                clip.pinned = pinned;
                clip.loose_at = if pinned { 0 } else { now };
                true
            }
            _ => false,
        }
    }

    /// Lets go of everything that is not pinned.
    pub fn clear(&mut self) -> Vec<u64> {
        let gone = self.clips.iter().filter(|clip| !clip.pinned).map(|clip| clip.id).collect();
        self.clips.retain(|clip| clip.pinned);
        gone
    }

    /// Lets go of all, what is pinned too.
    pub fn clear_all(&mut self) -> Vec<u64> {
        self.clips.drain(..).map(|clip| clip.id).collect()
    }

    /// Keeps only the copies `there` says are whole.
    pub fn keep_only(&mut self, there: impl Fn(u64) -> bool) {
        self.clips.retain(|clip| there(clip.id));
    }
}

// ---- The list ------------------------------------------------------------------------------

/// The parts of the list, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipSection {
    Pinned,
    Today,
    Yesterday,
    Earlier,
}

impl ClipSection {
    pub const fn title(self, ui: &UiStrings) -> &'static str {
        match self {
            Self::Pinned => ui.clips_pinned,
            Self::Today => ui.today,
            Self::Yesterday => ui.clips_yesterday,
            Self::Earlier => ui.clips_earlier,
        }
    }
}

/// The local day of a moment, counted from 1970.
const fn day_of(at: i64, utc_offset: i64) -> i64 {
    (at + utc_offset).div_euclid(24 * 60 * 60)
}

/// The copies that have every word of `query` (in their text, their app's name or the name of
/// their kind), by section. `now` and `utc_offset` are in seconds.
pub fn arrange_clips<'a>(
    clips: &'a [Clip],
    query: &str,
    now: i64,
    utc_offset: i64,
    lang: Language,
) -> Vec<(ClipSection, Vec<&'a Clip>)> {
    let ui = ui_strings(lang);
    let query = fold_latin_lower(query);
    let words: Vec<&str> = query.split_whitespace().collect();
    let has_all = |clip: &Clip| {
        words.is_empty() || {
            let app = clip.app.as_ref().map_or("", |app| app.name.as_str());
            let all = [clip.text.as_str(), app, clip_kind_name(clip, ui)].join("\n");
            let all = fold_latin_lower(&all);
            words.iter().all(|word| all.contains(word))
        }
    };
    let today = day_of(now, utc_offset);
    let mut parts: Vec<(ClipSection, Vec<&Clip>)> =
        [ClipSection::Pinned, ClipSection::Today, ClipSection::Yesterday, ClipSection::Earlier]
            .map(|section| (section, Vec::new()))
            .into();
    for clip in clips.iter().filter(|clip| has_all(clip)) {
        let part = match today - day_of(clip.at, utc_offset) {
            _ if clip.pinned => 0,
            // A clock set back leaves copies "in the future": they are of today.
            ..=0 => 1,
            1 => 2,
            _ => 3,
        };
        parts[part].1.push(clip);
    }
    parts.retain(|(_, clips)| !clips.is_empty());
    parts
}

/// What a copy is, in a word.
pub fn clip_kind_name(clip: &Clip, ui: &UiStrings) -> &'static str {
    match clip.kind {
        ClipKind::Text => ui.clips_text,
        ClipKind::Link => ui.clips_link,
        ClipKind::Image => ui.clips_image,
        ClipKind::Files if clip.count > 1 => ui.clips_files,
        ClipKind::Files => ui.clips_file,
    }
}

/// The name of a file, from its path.
pub fn file_name_of(path: &str) -> &str {
    let path = path.trim_end_matches(['\\', '/']);
    path.rsplit(['\\', '/']).next().filter(|name| !name.is_empty()).unwrap_or(path)
}

/// What a copy is called in the list: its text on one line, the link without what every link
/// has, "Image", or the files' names.
pub fn clip_title(clip: &Clip, lang: Language) -> String {
    let ui = ui_strings(lang);
    match clip.kind {
        ClipKind::Text => crate::clipboard::collapse_preview(&clip.text, 240),
        ClipKind::Link => {
            let link = clip.text.trim();
            let bare = link.split_once("://").map_or(link, |(_, rest)| rest);
            let bare = bare.strip_prefix("www.").unwrap_or(bare);
            bare.strip_suffix('/').unwrap_or(bare).to_string()
        }
        ClipKind::Image => ui.clips_image.to_string(),
        ClipKind::Files => clip.files().map(file_name_of).collect::<Vec<_>>().join(", "),
    }
}

/// When it was copied: "now", "5 min ago", the time of day, or the day.
pub fn clip_when(at: i64, now: i64, utc_offset: i64, h24: bool, lang: Language) -> String {
    let ui = ui_strings(lang);
    let ago = now - at;
    let days = day_of(now, utc_offset) - day_of(at, utc_offset);
    match ago {
        ..60 => ui.clips_now.to_string(),
        60..3600 => fill(ui.clips_minutes_ago, &[&(ago / 60)]),
        _ => {
            let when = DateTime::from_minutes((at + utc_offset).div_euclid(60));
            if days <= 1 {
                format_clock_time(when.time.hour, when.time.minute, h24)
            } else {
                let month = ui.months_short[usize::from(when.date.month - 1)];
                format_day_month(when.date.day, &month_in_a_sentence(month, lang), lang)
            }
        }
    }
}

#[cfg(test)]
mod tests;
