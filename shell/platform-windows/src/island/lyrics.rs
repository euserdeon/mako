//! The words of what plays, looked for at lrclib.net: an open collection that anybody may ask. It
//! is told the name, the artist and nothing else, and only while the words are to be shown.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use shell_core::lyrics::{first_artist, tidy_title};
use shell_core::{Lyrics, Song};

use super::off_thread;
use crate::web::{Answer, escaped, get};

const HOST: &str = "lrclib.net";
/// How long a song plays before it is looked for: those only passed by are not.
const SETTLES: Duration = Duration::from_millis(600);
/// Between two questions of one song, as the service asks for.
const BETWEEN: Duration = Duration::from_millis(400);
/// How many songs are remembered, those without words too.
const REMEMBERS: usize = 60;

/// What is known of a song's words.
#[derive(Clone, Debug, Default)]
pub(super) enum Found {
    /// Not yet.
    #[default]
    Looking,
    Words(Arc<Lyrics>),
    Nothing,
    /// The service was not reached, so there may be some.
    Unreachable,
}

impl Found {
    pub fn words(&self) -> Option<&Arc<Lyrics>> {
        match self {
            Self::Words(words) => Some(words),
            _ => None,
        }
    }
}

/// Looks for words on a thread of its own, which ends with this.
pub(super) struct Finder(Sender<Song>);

impl Finder {
    pub fn start(told: impl Fn(Song, Found) + Send + 'static) -> Self {
        let (ask, asked) = channel();
        off_thread("mako-island-lyrics", move || look(&asked, told, get));
        Self(ask)
    }

    /// Forgets about the one asked for before.
    pub fn ask(&self, song: Song) {
        let _ = self.0.send(song);
    }
}

fn look(asked: &Receiver<Song>, told: impl Fn(Song, Found), get: impl Fn(&str, &str) -> Answer) {
    let mut known: Vec<(Song, Found)> = Vec::new();
    let mut waits: Option<Instant> = None;
    while let Ok(mut song) = asked.recv() {
        let found = loop {
            if let Some(at) = known.iter().position(|(one, _)| same(one, &song)) {
                // The last asked for is the last forgotten.
                let one = known.remove(at);
                known.push(one);
                break known.last().map(|(_, found)| found.clone()).unwrap_or_default();
            }
            let settles = waits.map_or(SETTLES, |until| {
                until.saturating_duration_since(Instant::now()).max(SETTLES)
            });
            match asked.recv_timeout(settles) {
                Ok(next) => {
                    song = next;
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {}
            }
            match search(&song, &get) {
                Ok(words) => {
                    let found = words.map_or(Found::Nothing, |words| Found::Words(words.into()));
                    if known.len() == REMEMBERS {
                        known.remove(0);
                    }
                    known.push((song.clone(), found.clone()));
                    break found;
                }
                Err(Answer::Later(wait)) => waits = Some(Instant::now() + wait),
                Err(_) => break Found::Unreachable,
            }
        };
        told(song, found);
    }
}

/// Players round the length of one song now this way, now that.
pub(super) fn same(one: &Song, other: &Song) -> bool {
    (&one.title, &one.artist) == (&other.title, &other.artist)
        && (one.length - other.length).abs() < 1.5
}

fn search(song: &Song, get: &impl Fn(&str, &str) -> Answer) -> Result<Option<Lyrics>, Answer> {
    let (title, artist) = (tidy_title(&song.title), first_artist(&song.artist));
    let by_name = format!(
        "/api/search?track_name={}&artist_name={}",
        escaped(&title),
        escaped(artist)
    );
    // A video's title has the artist in it already, and the artist may be whoever put it there.
    let by_all = format!("/api/search?q={}", escaped(format!("{title} {artist}").trim()));
    // Or the player has the artist wrong: some say what the service they play from calls it.
    let by_title = format!("/api/search?track_name={}", escaped(&title));
    for (i, path) in [by_name, by_all, by_title].iter().enumerate() {
        if i > 0 {
            std::thread::sleep(BETWEEN);
        }
        match get(HOST, path) {
            Answer::Text(answer) => {
                let found = Lyrics::find(&answer, song);
                if let Some(words) = found.or_else(|| Lyrics::find_by_title(&answer, song)) {
                    return Ok(Some(words));
                }
            }
            Answer::Nothing => {}
            other => return Err(other),
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const ANSWER: &str = "[{\"trackName\":\"Name\",\"artistName\":\"Someone\",\"duration\":200.0,\
        \"syncedLyrics\":\"[00:01.00] The words\"}]";

    fn song(title: &str, length: f32) -> Song {
        Song { title: title.into(), artist: "Someone, Another".into(), length }
    }

    /// What is told of `songs`, asked for at once, and what the service was asked.
    fn ask(songs: &[Song], get: impl Fn(&str) -> Answer) -> (Vec<(String, Found)>, Vec<String>) {
        let (asks, asked) = channel();
        for song in songs {
            asks.send(song.clone()).unwrap();
        }
        let (told, paths) = (RefCell::new(Vec::new()), RefCell::new(Vec::new()));
        let asks = RefCell::new(Some(asks));
        look(
            &asked,
            |song, found| {
                told.borrow_mut().push((song.title, found));
                asks.take();
            },
            |_, path| {
                paths.borrow_mut().push(path.to_string());
                get(path)
            },
        );
        (told.into_inner(), paths.into_inner())
    }

    #[test]
    fn only_the_song_that_stays_is_looked_for_and_by_its_name_alone() {
        let songs = [song("Passed by", 100.0), song("Name (Official Video)", 200.0)];
        let (told, paths) = ask(&songs, |_| Answer::Text(ANSWER.into()));
        assert_eq!(paths, ["/api/search?track_name=Name&artist_name=Someone"]);
        let [(title, found)] = &told[..] else { panic!("{told:?}") };
        assert_eq!(title, "Name (Official Video)");
        assert_eq!(found.words().unwrap().lines[0].text, "The words");
    }

    #[test]
    fn without_words_by_its_name_it_is_looked_for_in_other_ways_and_then_there_are_none() {
        let (told, paths) = ask(&[song("Name", 300.0)], |_| Answer::Text(ANSWER.into()));
        let others = ["/api/search?q=Name%20Someone", "/api/search?track_name=Name"];
        assert_eq!(paths[1..], others);
        assert!(matches!(told[0].1, Found::Nothing), "another recording is no answer");
        let (told, paths) = ask(&[song("Name", 200.0)], |_| Answer::Unreachable);
        assert!(matches!(told[0].1, Found::Unreachable) && paths.len() == 1);
    }

    #[test]
    fn a_song_is_the_same_with_its_length_rounded() {
        assert!(same(&song("Name", 200.0), &song("Name", 200.9)));
        assert!(!same(&song("Name", 200.0), &song("Name", 203.0)));
        assert!(!same(&song("Name", 200.0), &song("Other", 200.0)));
    }

    /// Asks the service itself.
    #[test]
    #[ignore = "uses the internet"]
    fn the_service_answers() {
        let song = Song {
            title: "Blinding Lights (Official Video)".into(),
            artist: "The Weeknd".into(),
            length: 200.0,
        };
        let words = search(&song, &get).unwrap().expect("a song everybody knows");
        println!("{} lines", words.lines.len());
        assert!(words.lines.len() > 10);
    }
}
