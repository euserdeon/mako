//! Pictures of video files: the still one that a file shows, and the ones it plays with while the
//! pointer is over it. They are small and silent; a film is watched in the program that opens it.

mod frames;
mod media;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use shell_core::IconBitmap;
use windows::Win32::System::Threading::WaitForSingleObject;

use crate::glass_menu::HighResTimer;
use frames::{Purpose, Read, Video};
use media::Media;

/// How long the pointer rests on a film before it plays: passing over a folder of them opens none.
const REST: Duration = Duration::from_millis(300);
/// How long one plays: a pointer left on it is not somebody watching.
const LONGEST: Duration = Duration::from_secs(60);
/// The least time between two pictures. A film of 60 a second shows every other one.
const SPACING: Duration = Duration::from_millis(31);
/// How long before its time the wait for a picture turns exact: the usual waits end only when
/// Windows looks at them, some 16 ms apart, and a film would limp.
const EXACT: Duration = Duration::from_millis(16);
/// How late a picture may be before the film goes on from it, rather than run after the clock.
const LATE: Duration = Duration::from_millis(250);

/// The picture a film shows, and how large the film itself is.
pub struct Still {
    pub picture: IconBitmap,
    pub natural: (u32, u32),
}

/// The picture that tells best what the film at `path` is, of `most` pixels, wide and high, or
/// less. `None` for one that Windows cannot read, and for one that is not on this computer.
pub fn still(path: &Path, most: (u32, u32)) -> Option<Still> {
    // One at a time: each takes as much memory as a player with the film open.
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    // On a thread with nothing else on it: those that ask are COM's of another kind.
    std::thread::scope(|scope| {
        let read = || {
            let media = Media::start()?;
            let (video, frame) = Video::open(path, most, Purpose::Still, &media)?;
            Some(Still { picture: frame.picture, natural: video.natural })
        };
        let reader = std::thread::Builder::new().name("mako-film-still".into()).spawn_scoped(scope, read).ok()?;
        reader.join().ok()?
    })
}

/// A film to play, in pictures of `most` pixels, wide and high, or less.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Film {
    pub path: PathBuf,
    pub most: (u32, u32),
}

/// What there is to show of the film that plays.
pub enum Shown {
    Picture(IconBitmap),
    /// It plays no more, or cannot: the file shows its still picture again.
    Over,
}

/// Plays one film at a time, on a thread that sleeps when there is none.
pub struct FilmPlayer {
    shared: Arc<Shared>,
    asked: Option<Film>,
    has_thread: bool,
}

struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    wake: Box<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
struct State {
    /// Another number for each thing asked for, so that what is late for one is not taken for
    /// the next.
    turn: u64,
    film: Option<Film>,
    /// The newest picture, until it is taken: one that nobody took in time is not shown.
    shown: Option<Shown>,
    is_closing: bool,
}

impl FilmPlayer {
    /// `wake` is called, from another thread, each time there is something to `take`.
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
        let shared = Shared { state: Mutex::default(), changed: Condvar::new(), wake: Box::new(wake) };
        Self { shared: Arc::new(shared), asked: None, has_thread: false }
    }

    /// Plays `film` in place of the one that plays, or none. The same one goes on as it is.
    pub fn show(&mut self, film: Option<Film>) {
        if self.asked == film {
            return;
        }
        self.asked.clone_from(&film);
        let is_wanted = film.is_some();
        let mut state = self.shared.lock();
        state.turn += 1;
        state.film = film;
        state.shown = None;
        drop(state);
        self.shared.changed.notify_all();
        if is_wanted && !self.has_thread {
            let shared = Arc::clone(&self.shared);
            let started = std::thread::Builder::new().name("mako-film".into()).spawn(move || play_films(&shared));
            self.has_thread = started.is_ok();
        }
    }

    /// What there is to show since the last call.
    pub fn take(&self) -> Option<Shown> {
        self.shared.lock().shown.take()
    }
}

impl Drop for FilmPlayer {
    fn drop(&mut self) {
        let mut state = self.shared.lock();
        state.turn += 1;
        state.is_closing = true;
        drop(state);
        self.shared.changed.notify_all();
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits for a film to play. `None` when there will be no more.
    fn next_film(&self, after: u64) -> Option<(u64, Film)> {
        let mut state = self.lock();
        loop {
            if state.is_closing {
                return None;
            }
            if state.turn != after
                && let Some(film) = &state.film
            {
                return Some((state.turn, film.clone()));
            }
            state = self.changed.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Waits until `when`. `false`, and next to at once, when something else is asked for.
    fn is_still_on(&self, turn: u64, when: Instant, timer: Option<&HighResTimer>) -> bool {
        let mut state = self.lock();
        while state.turn == turn {
            let left = when.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return true;
            }
            let rough = left.saturating_sub(EXACT);
            if rough.is_zero()
                && let Some(due) = timer.and_then(|timer| timer.arm(left))
            {
                drop(state);
                // SAFETY: The timer lives through the wait, which it ends.
                unsafe { WaitForSingleObject(due, 100) };
                state = self.lock();
                continue;
            }
            let wait = if rough.is_zero() { left } else { rough };
            state = self.changed.wait_timeout(state, wait).unwrap_or_else(PoisonError::into_inner).0;
        }
        false
    }

    fn tell(&self, turn: u64, shown: Shown) {
        let mut state = self.lock();
        if state.turn != turn {
            return;
        }
        state.shown = Some(shown);
        drop(state);
        (self.wake)();
    }
}

fn play_films(shared: &Shared) {
    let mut last = 0;
    while let Some((turn, film)) = shared.next_film(last) {
        last = turn;
        if !shared.is_still_on(turn, Instant::now() + REST, None) {
            continue;
        }
        if let Some(media) = Media::start()
            && let Some((video, first)) = Video::open(&film.path, film.most, Purpose::Playing, &media)
        {
            play(shared, turn, video, first);
        }
        shared.tell(turn, Shown::Over);
    }
}

/// Shows the frames of `video` at their times, over and over, from the still picture on.
fn play(shared: &Shared, turn: u64, mut video: Video, first: frames::Frame) {
    let ends = Instant::now() + LONGEST;
    let timer = HighResTimer::new();
    let mut pace = Pace::default();
    let mut read = Read::Frame(first);
    // Some have one picture and a song.
    let mut in_this_round = 0u32;
    loop {
        match read {
            Read::Frame(frame) => {
                in_this_round += 1;
                let now = Instant::now();
                if now >= ends {
                    return;
                }
                let due = pace.when(frame.at, now);
                if !shared.is_still_on(turn, due.unwrap_or(now), timer.as_ref()) {
                    return;
                }
                if due.is_some() {
                    shared.tell(turn, Shown::Picture(frame.picture));
                }
            }
            Read::End if in_this_round > 1 && video.go_to(Duration::ZERO) => {
                in_this_round = 0;
                pace = Pace::default();
            }
            Read::End | Read::Failed => return,
        }
        read = video.next();
    }
}

/// When each frame is due.
#[derive(Default)]
struct Pace {
    /// The moment at which the frame of a time was shown, by which the others go.
    start: Option<(Instant, Duration)>,
    last: Option<Instant>,
}

impl Pace {
    /// When to show the frame of the time `at`; `None` for one too close after the last shown.
    fn when(&mut self, at: Duration, now: Instant) -> Option<Instant> {
        let (start, from) = *self.start.get_or_insert((now, at));
        let mut due = start + at.saturating_sub(from);
        if due + LATE < now {
            self.start = Some((now, at));
            due = now;
        }
        if self.last.is_some_and(|last| due < last + SPACING) {
            return None;
        }
        self.last = Some(due);
        Some(due)
    }
}

#[cfg(test)]
mod tests;
