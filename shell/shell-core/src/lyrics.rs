//! The words of a song and when each is sung: read from what a lyrics service has of it, the right
//! recording of it chosen, and how much of a line has been sung by now.

use serde::Deserialize;

/// How far apart two recordings of one length can be, in seconds.
const SAME_LENGTH: f32 = 3.0;
/// And with nothing but the name to go by.
const EXACT_LENGTH: f32 = 1.5;
/// How long a line is sung when only its beginning is known: each letter, each character of a
/// script where one is a syllable, and at least.
const CHARACTER_TAKES: f32 = 0.075;
const SYLLABLE_TAKES: f32 = 0.17;
const LINE_TAKES: f32 = 0.3;
/// How long a line stays once it was sung, and how long before it is sung one comes, when there
/// is nothing else to show between two of them.
const STAYS: f32 = 1.0;
const COMES_BEFORE: f32 = 0.8;
/// Two lines nearer than this have no pause between them.
const NO_PAUSE: f32 = 4.0;

/// One word: when it begins, and how many characters of its line come before it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Word {
    start: f32,
    before: usize,
}

/// A line of it. Times are in seconds from the beginning of the song.
#[derive(Debug, Clone, PartialEq)]
pub struct LyricLine {
    pub text: String,
    pub start: f32,
    /// When it has been sung.
    pub end: f32,
    words: Vec<Word>,
}

impl LyricLine {
    /// How many of its characters have been sung at `time`, a part of one included.
    pub fn sung(&self, time: f32) -> f32 {
        let all = self.text.chars().count();
        if time >= self.end {
            return all as f32;
        }
        let Some(now) = self.words.iter().rposition(|word| word.start <= time) else {
            return 0.0;
        };
        let word = self.words[now];
        let (until, after) =
            self.words.get(now + 1).map_or((self.end, all), |next| (next.start, next.before));
        let part = ((time - word.start) / (until - word.start).max(0.01)).clamp(0.0, 1.0);
        word.before as f32 + (after - word.before) as f32 * part
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Lyrics {
    pub lines: Vec<LyricLine>,
}

/// A song as its player tells of it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Song {
    pub title: String,
    pub artist: String,
    /// In seconds.
    pub length: f32,
}

/// What the service has under one name. There are more fields than these.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct Record {
    track_name: Option<String>,
    artist_name: Option<String>,
    duration: Option<f32>,
    instrumental: bool,
    has_word_sync: bool,
    synced_lyrics: Option<String>,
    lyricsfile: Option<String>,
}

impl Lyrics {
    /// The words of `song` among what was found for it, if any of it is that recording.
    pub fn find(answer: &str, song: &Song) -> Option<Self> {
        let records: Vec<Record> = serde_json::from_str(answer).ok()?;
        let mut fitting: Vec<(f32, &Record)> = records
            .iter()
            .filter_map(|record| Some((fits(record, song)?, record)))
            .collect();
        fitting.sort_by(|one, other| other.0.total_cmp(&one.0));
        fitting.into_iter().find_map(|(_, record)| Self::read(record))
    }

    /// The same, when nobody has a song of that name by that artist: some players say something
    /// else for one. By its name and length alone, if those who have it agree on who it is by.
    pub fn find_by_title(answer: &str, song: &Song) -> Option<Self> {
        let records: Vec<Record> = serde_json::from_str(answer).ok()?;
        let wanted = plain(&tidy_title(&song.title));
        let same: Vec<(String, f32, &Record)> = records
            .iter()
            .filter(|record| has_words(record))
            .filter_map(|record| {
                let apart = (record.duration? - song.length).abs();
                let title = plain(&tidy_title(record.track_name.as_deref()?));
                let artist = plain(record.artist_name.as_deref()?);
                let is_it = title == wanted && !artist.is_empty() && apart <= EXACT_LENGTH;
                is_it.then_some((artist, apart, record))
            })
            .collect();
        // Alone or with others, the one most of them name.
        let by = |name: &str| same.iter().filter(|(artist, ..)| artist.contains(name)).count();
        let name = same.iter().map(|(artist, ..)| artist).max_by_key(|artist| by(artist))?;
        let agree = by(name);
        if agree < 2 || agree * 3 < same.len() * 2 {
            return None;
        }
        let mut theirs: Vec<_> =
            same.iter().filter(|(artist, ..)| artist.contains(name.as_str())).collect();
        theirs.sort_by(|(_, one, a), (_, other, b)| {
            b.has_word_sync.cmp(&a.has_word_sync).then(one.total_cmp(other))
        });
        theirs.into_iter().find_map(|(.., record)| Self::read(record))
    }

    fn read(record: &Record) -> Option<Self> {
        let of_file = record.lyricsfile.as_deref().map(read_file);
        let lines = of_file
            .filter(|lines| !lines.is_empty())
            .or_else(|| record.synced_lyrics.as_deref().map(read_lrc))?;
        (!lines.is_empty()).then_some(Self { lines })
    }

    /// The last line that has begun at `time`.
    pub fn line_at(&self, time: f32) -> Option<usize> {
        self.lines.partition_point(|line| line.start <= time).checked_sub(1)
    }

    /// The line to show by itself at `time`: the one that is sung, or the one about to be. None
    /// while there is only music.
    pub fn shown_at(&self, time: f32) -> Option<usize> {
        let now = self.line_at(time);
        let next = now.map_or(0, |now| now + 1);
        let next_start = self.lines.get(next).map(|line| line.start);
        if let Some(now) = now {
            let end = self.lines[now].end;
            if time < end + STAYS || next_start.is_some_and(|start| start - end < NO_PAUSE) {
                return Some(now);
            }
        }
        next_start.filter(|start| start - time < COMES_BEFORE).map(|_| next)
    }

    /// Takes out of it what cannot be drawn. False when that is so much that nothing can be read.
    #[must_use]
    pub fn keep(&mut self, can_draw: impl Fn(char) -> bool) -> bool {
        let there = |ch: &char| ch.is_whitespace() || can_draw(*ch);
        let (mut all, mut kept) = (0, 0);
        for line in &mut self.lines {
            let before: Vec<char> = line.text.chars().collect();
            all += before.len();
            let gone = |until: usize| before[..until].iter().filter(|ch| !there(ch)).count();
            for word in &mut line.words {
                word.before -= gone(word.before);
            }
            line.text = before.iter().filter(|ch| there(ch)).collect();
            kept += line.text.chars().count();
        }
        self.lines.retain(|line| !line.text.trim().is_empty());
        !self.lines.is_empty() && kept * 10 >= all * 8
    }
}

fn has_words(record: &Record) -> bool {
    !record.instrumental && (record.synced_lyrics.is_some() || record.has_word_sync)
}

/// How well `record` is `song`, if it is: the length decides, as a live one or a remix has the
/// same name.
fn fits(record: &Record, song: &Song) -> Option<f32> {
    if !has_words(record) {
        return None;
    }
    let apart = (record.duration? - song.length).abs();
    let title = plain(&tidy_title(record.track_name.as_deref()?));
    let (wanted, artist) = (plain(&tidy_title(&song.title)), plain(&song.artist));
    let holds = |one: &str, other: &str| {
        !one.is_empty() && !other.is_empty() && (one.contains(other) || other.contains(one))
    };
    let of = plain(record.artist_name.as_deref().unwrap_or_default());
    // A video has both in its title, whoever put it there.
    let same_artist = holds(&of, &artist)
        || of.split(' ').any(|word| word.len() > 2 && artist.split(' ').any(|one| one == word))
        || (!of.is_empty() && wanted.contains(&of));
    if apart > SAME_LENGTH || !holds(&title, &wanted) || !same_artist {
        return None;
    }
    let exact = if title == wanted { 4.0 } else { 0.0 };
    let words = if record.has_word_sync { 3.0 } else { 0.0 };
    Some(exact + words - apart)
}

/// Lowercase letters and digits, one space between words.
fn plain(text: &str) -> String {
    let only: String = text
        .to_lowercase()
        .chars()
        .map(|ch| if ch.is_alphanumeric() { ch } else { ' ' })
        .collect();
    only.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What players add to a title that is no part of the song's name.
const ADDED: [&str; 16] = [
    "feat", "ft.", "official", "oficial", "video", "vídeo", "audio", "áudio", "lyric", "letra",
    "remaster", "visualizer", "clipe", "explicit", "4k", "hd",
];

/// A title without what players add to it.
pub fn tidy_title(title: &str) -> String {
    let is_added = |part: &str| {
        let part = part.to_lowercase();
        ADDED.iter().any(|added| part.contains(added))
    };
    let mut tidy = String::new();
    let mut rest = title;
    while let Some(open) = rest.find(['(', '[']) {
        let close = if rest[open..].starts_with('(') { ')' } else { ']' };
        let end = rest[open..].find(close).map_or(rest.len(), |end| open + end + 1);
        tidy.push_str(&rest[..open]);
        if !is_added(&rest[open..end]) {
            tidy.push_str(&rest[open..end]);
        }
        rest = &rest[end..];
    }
    tidy.push_str(rest);
    if let Some((song, added)) = tidy.rsplit_once(" - ")
        && is_added(added)
    {
        tidy.truncate(song.len());
    }
    let tidy = tidy.split_whitespace().collect::<Vec<_>>().join(" ");
    if tidy.is_empty() { title.trim().to_string() } else { tidy }
}

/// The first of those who made it, without what a video site adds to the name.
pub fn first_artist(artist: &str) -> &str {
    let end = [",", "&", ";", " feat", " ft.", " x ", " - Topic"]
        .iter()
        .filter_map(|mark| artist.find(mark))
        .min()
        .unwrap_or(artist.len());
    let first = artist[..end].trim().trim_end_matches("VEVO").trim();
    if first.is_empty() { artist.trim() } else { first }
}

/// Puts an end to each line, and the words of those that came without.
fn finish(mut lines: Vec<LyricLine>) -> Vec<LyricLine> {
    lines.sort_by(|one, other| one.start.total_cmp(&other.start));
    let starts: Vec<f32> = lines.iter().map(|line| line.start).collect();
    for (i, line) in lines.iter_mut().enumerate() {
        let next = starts.get(i + 1).copied().unwrap_or(f32::MAX);
        let known = if line.end > line.start { line.end.min(next) } else { next };
        line.end = known;
        if line.words.is_empty() {
            // About as long as it takes to sing, or it would crawl through the music after it.
            let each = |ch: char| match ch {
                '\u{2E80}'..='\u{9FFF}' | '\u{AC00}'..='\u{D7AF}' => SYLLABLE_TAKES,
                _ => CHARACTER_TAKES,
            };
            let takes = line.text.chars().map(each).sum::<f32>() + LINE_TAKES;
            line.end = line.start + ((known - line.start) * 0.94).min(takes * 1.5);
            line.words = vec![Word { start: line.start, before: 0 }];
        } else if known == f32::MAX {
            line.end = line.words.last().map_or(line.start, |word| word.start) + 1.0;
        }
    }
    // Nothing but a note is a pause.
    lines.retain(|line| line.text.chars().any(char::is_alphanumeric));
    lines
}

/// `[01:02.34] words`, with `<01:02.34>` before each word in some.
fn read_lrc(text: &str) -> Vec<LyricLine> {
    let time = |stamp: &str| {
        let (minutes, seconds) = stamp.split_once(':')?;
        Some(minutes.trim().parse::<f32>().ok()? * 60.0 + seconds.trim().parse::<f32>().ok()?)
    };
    let mut lines = Vec::new();
    for line in text.lines() {
        let mut rest = line.trim();
        let mut starts = Vec::new();
        while let Some((stamp, after)) = rest.strip_prefix('[').and_then(|rest| rest.split_once(']'))
        {
            starts.extend(time(stamp));
            rest = after.trim_start();
        }
        let (mut words, mut said) = (Vec::new(), String::new());
        while let Some((before, after)) = rest.split_once('<') {
            said.push_str(before);
            let Some((stamp, after)) = after.split_once('>') else {
                break;
            };
            if let Some(start) = time(stamp) {
                words.push(Word { start, before: said.chars().count() });
            }
            rest = after;
        }
        said.push_str(rest);
        for start in starts {
            let words = words.clone();
            lines.push(LyricLine { text: said.trim_end().to_string(), start, end: 0.0, words });
        }
    }
    finish(lines)
}

/// The service's own file, of which only the lines matter:
///
/// ```yaml
/// lines:
/// - text: Two words
///   start_ms: 1000
///   end_ms: 2000
///   words:
///   - text: 'Two '
///     start_ms: 1000
/// ```
fn read_file(text: &str) -> Vec<LyricLine> {
    let mut lines: Vec<LyricLine> = Vec::new();
    // Whether what follows is of a word, and whether it is said word by word.
    let (mut in_word, mut said) = (false, String::new());
    let close = |lines: &mut Vec<LyricLine>, said: &mut String| {
        if let Some(line) = lines.last_mut() {
            if !said.is_empty() {
                line.text = said.trim_end().to_string();
            }
            let all = line.text.chars().count();
            line.words.retain(|word| word.before < all.max(1));
        }
        said.clear();
    };
    for row in text.lines().skip_while(|row| row.trim_end() != "lines:").skip(1) {
        let deep = row.len() - row.trim_start().len();
        let Some((key, value)) = row.trim_start().trim_start_matches("- ").split_once(':') else {
            continue;
        };
        let new = row.trim_start().starts_with("- ");
        if deep == 0 && !new {
            break;
        }
        let seconds = || value.trim().parse::<f32>().map_or(0.0, |ms| ms / 1000.0);
        match (key, new) {
            ("text", true) if deep == 0 => {
                close(&mut lines, &mut said);
                in_word = false;
                let text = scalar(value);
                lines.push(LyricLine { text, start: 0.0, end: 0.0, words: Vec::new() });
            }
            ("text", true) => {
                in_word = true;
                if let Some(line) = lines.last_mut() {
                    line.words.push(Word { start: line.start, before: said.chars().count() });
                    said.push_str(&scalar(value));
                }
            }
            ("start_ms", _) => {
                let Some(line) = lines.last_mut() else { continue };
                match line.words.last_mut().filter(|_| in_word) {
                    Some(word) => word.start = seconds(),
                    None => line.start = seconds(),
                }
            }
            ("end_ms", _) if !in_word => {
                if let Some(line) = lines.last_mut() {
                    line.end = seconds();
                }
            }
            _ => {}
        }
    }
    close(&mut lines, &mut said);
    finish(lines)
}

/// The text after a key: bare, or in either kind of quotes.
fn scalar(value: &str) -> String {
    let value = value.trim();
    let inside = |quote: char| {
        value.strip_prefix(quote).and_then(|rest| rest.strip_suffix(quote))
    };
    if let Some(text) = inside('\'') {
        return text.replace("''", "'");
    }
    let Some(text) = inside('"') else {
        return value.to_string();
    };
    // The same marks as in JSON, but for a few that no song has.
    serde_json::from_str(&format!("\"{text}\"")).unwrap_or_else(|_| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str, artist: &str, length: f32) -> Song {
        Song { title: title.into(), artist: artist.into(), length }
    }

    const FILE: &str = "version: '1.0'
metadata:
  title: Two lines
lines:
- text: It''s here
  start_ms: 1000
  end_ms: 3000
  words:
  - text: 'It''s '
    start_ms: 1000
  - text: here
    start_ms: 2000
- text: \"\\u266a\"
  start_ms: 4000
  end_ms: 5000
- text: \"Say \\\"no\\\"\"
  start_ms: 10000
  end_ms: 30000
plain: |
  - text: nothing of this
";

    #[test]
    fn the_services_file_is_read_word_by_word_and_a_note_alone_is_a_pause() {
        let lines = read_file(FILE);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].text, "It's here");
        assert_eq!((lines[0].start, lines[0].end), (1.0, 3.0));
        let sung = |at| lines[0].sung(at);
        assert_eq!((sung(0.5), sung(1.0), sung(2.0), sung(2.5)), (0.0, 0.0, 5.0, 7.0));
        assert_eq!((sung(3.0), sung(99.0)), (9.0, 9.0));
        assert!((sung(1.5) - 2.5).abs() < 0.01, "half of the first word");
        assert_eq!(lines[1].text, "Say \"no\"");
        assert!(lines[1].end < 12.0, "not as long as the music after it: {}", lines[1].end);
        assert!(lines[1].sung(10.3) > 0.5 && lines[1].sung(10.3) < 8.0);
    }

    #[test]
    fn lines_with_a_time_before_them_are_read_and_so_are_their_words() {
        let lines = read_lrc(
            "[ar:Someone]\n[00:10.00] One line of it\n[00:12.50]\n[00:15.00][00:45.00] Again\n\
             [01:00.00] <01:00.00>Word <01:01.00>by word\nno time",
        );
        let texts: Vec<_> = lines.iter().map(|line| (line.text.as_str(), line.start)).collect();
        assert_eq!(
            texts,
            [("One line of it", 10.0), ("Again", 15.0), ("Again", 45.0), ("Word by word", 60.0)]
        );
        assert!(lines[0].end <= 12.5, "the empty one ends it");
        assert_eq!(lines[3].sung(61.0), 5.0);
        assert!(read_lrc("only words\nand no times").is_empty());
    }

    #[test]
    fn what_is_sung_only_goes_on() {
        for line in read_file(FILE) {
            let mut before = 0.0;
            for step in 0..600 {
                let now = line.sung(step as f32 * 0.05);
                assert!(now >= before && now <= line.text.chars().count() as f32);
                before = now;
            }
        }
    }

    #[test]
    fn alone_a_line_is_there_while_sung_and_gone_in_a_long_pause() {
        let lyrics = Lyrics { lines: read_file(FILE) };
        let shown = |at| lyrics.shown_at(at);
        assert_eq!((shown(0.0), shown(0.5), shown(2.0)), (None, Some(0), Some(0)));
        assert_eq!((shown(3.5), shown(6.0)), (Some(0), None), "seven seconds of music");
        assert_eq!((shown(9.5), shown(10.5), shown(60.0)), (Some(1), Some(1), None));
        assert_eq!((lyrics.line_at(0.5), lyrics.line_at(6.0)), (None, Some(0)));
    }

    #[test]
    fn the_recording_that_plays_is_found_and_no_other() {
        let record = |name: &str, artist: &str, length: f32, words: bool, text: &str| {
            format!(
                "{{\"trackName\":\"{name}\",\"artistName\":\"{artist}\",\"duration\":{length},\
                 \"instrumental\":false,\"hasWordSync\":{words},\"plainLyrics\":\"x\",\
                 \"syncedLyrics\":\"[00:01.00] {text}\",\"lyricsfile\":null}}"
            )
        };
        let answer = format!(
            "[{},{},{},{},{},{{\"trackName\":\"Name\",\"artistName\":null,\"duration\":null}}]",
            record("Name", "Someone", 260.0, true, "live"),
            record("Other", "Someone", 200.0, true, "another"),
            record("Name", "Nobody", 200.0, true, "by another"),
            record("Name", "Someone", 201.0, false, "lines"),
            record("Name", "Someone & Friend", 200.5, true, "words"),
        );
        let found = |song: Song| {
            Lyrics::find(&answer, &song).map(|lyrics| lyrics.lines[0].text.clone())
        };
        assert_eq!(found(song("Name", "Someone", 200.0)).as_deref(), Some("words"));
        let video = song("Someone - Name (Official Video)", "SomeoneVEVO", 201.0);
        assert!(found(video).is_some());
        assert_eq!(found(song("Name", "Someone", 260.0)).as_deref(), Some("live"));
        assert_eq!(found(song("Name", "Someone", 230.0)), None, "of no such length");
        assert_eq!(found(song("Missing", "Someone", 200.0)), None);
        assert_eq!(Lyrics::find("not an answer", &song("Name", "Someone", 200.0)), None);
    }

    #[test]
    fn with_the_wrong_artist_it_is_found_by_name_if_those_who_have_it_agree() {
        let record = |artist: &str, length: f32, words: bool| {
            format!(
                "{{\"trackName\":\"A NAME\",\"artistName\":\"{artist}\",\"duration\":{length},\
                 \"hasWordSync\":{words},\"syncedLyrics\":\"[00:01.00] by {artist}\"}}"
            )
        };
        let answer = |of: &[(&str, f32, bool)]| {
            let records: Vec<_> = of.iter().map(|(a, l, w)| record(a, *l, *w)).collect();
            format!("[{}]", records.join(","))
        };
        let song = song("A name (Official Audio)", "Music", 236.4);
        let found = |answer: &str| {
            Lyrics::find_by_title(answer, &song).map(|lyrics| lyrics.lines[0].text.clone())
        };
        let mostly = answer(&[
            ("One, Two", 237.0, false),
            ("One", 237.0, false),
            ("One feat. Two", 237.0, true),
            ("Two", 237.0, true),
            ("Another", 175.0, true),
        ]);
        assert_eq!(Lyrics::find(&mostly, &song), None, "nobody is called that");
        assert_eq!(found(&mostly).as_deref(), Some("by One feat. Two"));
        let split = answer(&[("One", 237.0, true), ("Two", 236.0, true)]);
        assert_eq!(found(&split), None, "either could be meant");
        assert_eq!(found(&answer(&[("One", 237.0, true)])), None, "nor is one alone enough");
        let long = answer(&[("One", 240.0, true), ("One", 240.0, true)]);
        assert_eq!(found(&long), None, "of another length");
    }

    #[test]
    fn a_title_loses_what_players_add_and_nothing_of_its_own() {
        for (title, tidy) in [
            ("Name (feat. Someone) [Official Video]", "Name"),
            ("Name - Remastered 2011", "Name"),
            ("Name (Part 2)", "Name (Part 2)"),
            ("One - Two", "One - Two"),
            ("(Official Audio)", "(Official Audio)"),
            ("Open (bracket", "Open (bracket"),
        ] {
            assert_eq!(tidy_title(title), tidy);
        }
        for (artist, first) in [
            ("One, Two & Three", "One"),
            ("One - Topic", "One"),
            ("OneVEVO", "One"),
            ("AC/DC", "AC/DC"),
        ] {
            assert_eq!(first_artist(artist), first);
        }
    }

    #[test]
    fn what_cannot_be_drawn_is_left_out_and_with_too_much_of_it_there_is_none() {
        let mut lyrics = Lyrics { lines: read_file(FILE) };
        assert!(lyrics.keep(|ch| ch != 'h'));
        assert_eq!(lyrics.lines[0].text, "It's ere");
        assert_eq!(lyrics.lines[0].sung(2.0), 5.0, "its words are where they were");
        let mut foreign = Lyrics { lines: read_file(FILE) };
        assert!(!foreign.keep(|ch| ch == 'e'));
    }
}
