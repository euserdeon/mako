//! The pictures the picker shows, emojis and the characters that are none, fetched on threads of
//! their own from the `album`, or drawn when they are not in it yet: those on screen first, and then
//! all the others while nobody needs one, so that they are there before the page is. The panel
//! never waits for one, and no more of them are in memory than are about to be seen.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use shell_core::{SkinTone, emoji_at, emojis};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST, THREAD_PRIORITY_NORMAL,
};

use super::album::{Album, Page, album};
use super::pen::{EmojiPen, Face};
use super::{emoji_picker_open, marks};

/// With more pixels than this in memory, 4 MB, those far from the card are let go of: the album has
/// them.
const HELD_PIXELS: usize = 1 << 20;
/// How long a font stays open with nothing to draw. It takes tens of megabytes.
const REST: Duration = Duration::from_secs(1);
/// After how many drawn ahead the font is opened anew: it remembers all it ever drew.
const PEN_LASTS: usize = 256;
/// How long is drawn before what is ready is shown: a frame.
const BATCH: Duration = Duration::from_millis(16);
/// How many draw Windows' own at most, whose shapes and gradients take about 8 ms each; those of a
/// file are pictures already.
const HANDS: usize = 4;
/// The characters that are the buttons of `emoji_symbols()`, in its order.
const SYMBOLS: [&str; 5] = ["№", "✍", "✻", "⌘", "♻"];

/// How the pictures look: what one was drawn for is no good for another.
#[derive(Clone, PartialEq, Eq)]
struct Look {
    face: Face,
    side: u32,
    /// How large a round face is, or a symbol's type.
    size: u32,
    /// The colour of a flag that comes as letters.
    ink: (u8, u8, u8),
}

type Pictures = HashMap<String, Option<Arc<[u32]>>>;

impl Look {
    /// What those `of` another look are still good for: in another ink, all but the letters.
    fn takes(&self, (of, mut had): (Self, Pictures)) -> Option<Pictures> {
        if (&of.face, of.side, of.size) != (&self.face, self.side, self.size) {
            return None;
        }
        if of.ink != self.ink {
            let letters = |text: &str| emoji_at(text).is_some_and(|(at, _)| emojis()[at].is_country());
            had.retain(|text, _| !letters(text));
        }
        Some(had)
    }
}

/// One emoji's picture, for the panel.
pub(crate) enum Picture {
    /// Not drawn yet; it was asked for.
    Waiting,
    /// Premultiplied BGRA, a square.
    Here(Arc<[u32]>),
    /// It could not be drawn.
    Never,
}

struct Shelf {
    pictures: Pictures,
    /// The next to draw is the last.
    wanted: Vec<String>,
    /// To have in the album while none is wanted, the same way round. Nobody is told of these.
    later: Vec<String>,
    /// Which of `emojis()` the font shows, and whether it is still to be asked.
    shows: Option<Arc<[bool]>>,
    asks: bool,
    /// What was asked for last, drawn or not.
    near: Vec<String>,
    /// Those that are being drawn now: nobody else is to.
    drawing: Vec<String>,
    /// When the panel last heard of new ones.
    told: Instant,
    closed: bool,
}

impl Shelf {
    /// Whether `text` is drawn, or about to be.
    fn has(&self, text: &String) -> bool {
        self.pictures.contains_key(text) || self.drawing.contains(text)
    }
}

struct Shared {
    shelf: Mutex<Shelf>,
    asked: Condvar,
}

impl Shared {
    fn shelf(&self) -> MutexGuard<'_, Shelf> {
        self.shelf.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The pictures and the fonts' own lists outlive the picker, so that it opens with them: the last
/// emojis, and the last symbols.
type Kept = Option<(Look, Pictures)>;
static KEPT: [Mutex<Kept>; 2] = [const { Mutex::new(None) }; 2];
static SHOWS: Mutex<Vec<(Face, Arc<[bool]>)>> = Mutex::new(Vec::new());

fn kept(face: &Face) -> MutexGuard<'static, Kept> {
    KEPT[usize::from(*face == Face::Symbols)]
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

pub(crate) struct EmojiPictures {
    shared: Arc<Shared>,
    look: Look,
    /// Which of `emojis()` the font shows, once that is known.
    shows: Option<Arc<[bool]>>,
    /// Whether what is drawn is kept for the next time.
    keeps: bool,
}

impl EmojiPictures {
    /// Pictures `side` pixels square of what `face` draws, `size` large. `ready` is called on other
    /// threads when there are new ones.
    pub(crate) fn new(
        face: Face,
        (side, size): (u32, u32),
        ink: (u8, u8, u8),
        ready: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let album = album(&face, side, size);
        Self::with(album, face, (side, size), ink, ready)
    }

    fn with(
        album: Option<Arc<Album>>,
        face: Face,
        (side, size): (u32, u32),
        ink: (u8, u8, u8),
        ready: impl Fn() + Send + Sync + 'static,
    ) -> Self {
        let look = Look {
            face,
            side,
            size,
            ink,
        };
        // With an album the font is asked once, by those who draw: nobody waits for its answer.
        let shows = known_to_show(&look.face)
            .or_else(|| album.as_ref()?.shows())
            .or_else(|| album.is_none().then(|| shown_by(&look)));
        let had = kept(&look.face).take().and_then(|had| look.takes(had));
        let shelf = Shelf {
            pictures: had.unwrap_or_default(),
            wanted: Vec::new(),
            later: Vec::new(),
            asks: shows.is_none(),
            shows: shows.clone(),
            near: Vec::new(),
            drawing: Vec::new(),
            told: Instant::now(),
            closed: false,
        };
        let shared = Arc::new(Shared {
            shelf: Mutex::new(shelf),
            asked: Condvar::new(),
        });
        let ready = Arc::new(ready);
        for nth in 0..hands(&look.face) {
            let (theirs, ready) = (Arc::clone(&shared), Arc::clone(&ready));
            let (about, album) = (look.clone(), album.clone());
            let _ = std::thread::Builder::new()
                .name("mako-emoji-pictures".into())
                .spawn(move || {
                    with_com(|| draw_as_asked(&theirs, Hand::new(about, album), nth == 0, &*ready));
                });
        }
        Self {
            shared,
            look,
            shows,
            keeps: album.is_some(),
        }
    }

    /// Whether it has just become known that the font lacks some.
    pub(crate) fn learn(&mut self) -> bool {
        if self.shows.is_some() {
            return false;
        }
        self.shows.clone_from(&self.shared.shelf().shows);
        self.shows
            .as_ref()
            .is_some_and(|shows| shows.contains(&false))
    }

    /// As if the font had yet to be asked, and then answered with `shows`.
    #[cfg(test)]
    pub(crate) fn asks_again(&mut self, shows: Arc<[bool]>) {
        self.shows = None;
        self.shared.shelf().shows = Some(shows);
    }

    pub(crate) const fn side(&self) -> u32 {
        self.look.side
    }

    /// Whether the font has the emoji at `at` of `emojis()`. A country with no flag in it is there
    /// all the same, by its letters: many apps have a flag for it. Symbols are no emojis: none is.
    /// All are until the font was asked.
    pub(crate) fn shows(&self, at: usize) -> bool {
        self.shows
            .as_ref()
            .is_none_or(|shows| shows.get(at).copied().unwrap_or(false))
    }

    pub(crate) fn get(&self, text: &str) -> Picture {
        match self.shared.shelf().pictures.get(text) {
            Some(Some(picture)) => Picture::Here(Arc::clone(picture)),
            Some(None) => Picture::Never,
            None => Picture::Waiting,
        }
    }

    /// These are on screen, or about to be, the first the most: those not drawn yet are next, in
    /// place of what was asked for before.
    pub(crate) fn want(&self, texts: impl Iterator<Item = String>) {
        let near: Vec<String> = texts.collect();
        let mut shelf = self.shared.shelf();
        // Taken from the end.
        shelf.wanted = near
            .iter()
            .rev()
            .filter(|text| !shelf.has(text))
            .cloned()
            .collect();
        if shelf.pictures.len() * (self.look.side * self.look.side) as usize > HELD_PIXELS {
            shelf.pictures.retain(|text, _| near.contains(text));
        }
        shelf.near = near;
        if !shelf.wanted.is_empty() {
            self.shared.asked.notify_all();
        }
    }

    /// These may come on screen some time, the first the soonest: drawn while none is wanted, when
    /// there is an album to keep them in.
    pub(crate) fn later(&self, texts: impl Iterator<Item = String>) {
        if !self.keeps {
            return;
        }
        let mut later: Vec<String> = texts.collect();
        later.reverse();
        self.shared.shelf().later = later;
        self.shared.asked.notify_all();
    }
}

impl Drop for EmojiPictures {
    fn drop(&mut self) {
        let mut shelf = self.shared.shelf();
        shelf.closed = true;
        let mut pictures = std::mem::take(&mut shelf.pictures);
        pictures.retain(|text, _| shelf.near.contains(text));
        self.shared.asked.notify_all();
        drop(shelf);
        *kept(&self.look.face) = Some((self.look.clone(), pictures));
    }
}

fn with_com(work: impl FnOnce()) {
    // SAFETY: Ended below on the same thread, when every object `work` made is gone.
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    work();
    if com {
        // SAFETY: Pairs with the start.
        unsafe { CoUninitialize() };
    }
}

/// Line drawings, shared by who shows them: how much of each pixel is covered.
type Marks = Arc<[Vec<u8>]>;

/// The line drawings of the buttons of the emojis' groups and, after them, of the symbols', each
/// `side` pixels square, as how much of a pixel is covered. Those of the symbols are characters
/// themselves, their type `size` pixels.
pub(crate) fn group_marks(side: u32, size: f32) -> Marks {
    static MARKS: Mutex<Option<(u32, Marks)>> = Mutex::new(None);
    let mut kept = MARKS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, marks)) = kept.as_ref().filter(|(of, _)| *of == side) {
        return Arc::clone(marks);
    }
    let marks: Marks = std::thread::scope(|scope| {
        let drawn = scope.spawn(|| {
            let mut marks = marks::drawn(side);
            with_com(|| {
                let ink = (0, 0, 0);
                if let Ok(pen) = EmojiPen::new(&Face::Symbols, side, size, ink) {
                    marks.extend(
                        SYMBOLS
                            .iter()
                            .map(|text| pen.outline(text).unwrap_or_default()),
                    );
                }
            });
            marks
        });
        drawn.join().unwrap_or_default().into()
    });
    *kept = Some((side, Arc::clone(&marks)));
    marks
}

/// How many draw what `face` has: no more than half of what the PC can do at once.
fn hands(face: &Face) -> usize {
    if *face != Face::Windows {
        return 1;
    }
    let at_once = std::thread::available_parallelism().map_or(2, usize::from);
    (at_once / 2).clamp(1, HANDS)
}

/// One who draws, with the font open only while there is something to draw.
struct Hand {
    look: Look,
    album: Option<Arc<Album>>,
    /// `None` within: the font could not be opened.
    pen: Option<Option<EmojiPen>>,
    drawn: usize,
}

impl Hand {
    const fn new(look: Look, album: Option<Arc<Album>>) -> Self {
        Self {
            look,
            album,
            pen: None,
            drawn: 0,
        }
    }

    fn pen(&mut self) -> Option<&EmojiPen> {
        let look = &self.look;
        self.pen
            .get_or_insert_with(|| {
                EmojiPen::new(&look.face, look.side, look.size as f32, look.ink).ok()
            })
            .as_ref()
    }

    /// Whether the album has no `text` yet.
    fn lacks(&self, text: &str) -> bool {
        self.album.as_ref().is_some_and(|album| album.lacks(text))
    }

    /// `text`'s picture, from the album or drawn, and then it is in the album too.
    fn picture(&mut self, text: &str) -> Option<Arc<[u32]>> {
        let page = self.album.as_ref().map(|album| album.page(text));
        if let Some(Page::Picture(picture)) = page {
            return Some(picture);
        }
        let of_windows = self.look.face == Face::Windows;
        self.drawn += 1;
        let pen = self.pen()?;
        let picture: Arc<[u32]> = pen.draw(text).ok()?.into();
        if matches!(page, Some(Page::Empty)) {
            let country = emoji_at(text).is_some_and(|(at, _)| emojis()[at].is_country());
            // In the ink of the day, which the album knows nothing of.
            let letters = country && (of_windows || !pen.has(text));
            let album = self.album.as_ref()?;
            if letters {
                album.keep_letters(text);
            } else {
                album.keep(text, &picture);
            }
        }
        Some(picture)
    }

    /// Has `text` in the album, for whoever wants it some time.
    fn draw_ahead(&mut self, text: &str) -> Option<Arc<[u32]>> {
        if self.drawn >= PEN_LASTS {
            self.drawn = 0;
            self.pen = None;
        }
        self.picture(text)
    }

    /// Asks the font which emojis it shows.
    fn ask(&mut self) -> Option<Arc<[bool]>> {
        let shows = all_shown(self.pen()?);
        remember(&self.look.face, &shows);
        if let Some(album) = &self.album {
            album.keep_shows(&shows);
        }
        Some(shows)
    }
}

fn hurry(hurries: bool) {
    let how = if hurries {
        THREAD_PRIORITY_NORMAL
    } else {
        THREAD_PRIORITY_LOWEST
    };
    // SAFETY: This thread's own.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), how) };
}

enum Job {
    Wanted(String),
    Later(String),
    Ask,
    Rest,
}

/// Draws what is wanted until the picker closes. The `first` of those who do also asks the font
/// what it shows, and draws ahead while none is wanted.
fn draw_as_asked(shared: &Shared, mut hand: Hand, first: bool, ready: &dyn Fn()) {
    let mut hurries = true;
    loop {
        let job = {
            let mut shelf = shared.shelf();
            loop {
                if shelf.closed {
                    return;
                }
                if let Some(text) = shelf.wanted.pop() {
                    shelf.drawing.push(text.clone());
                    break Job::Wanted(text);
                }
                if first && std::mem::take(&mut shelf.asks) {
                    break Job::Ask;
                }
                if first && let Some(text) = shelf.later.pop() {
                    if shelf.has(&text) {
                        continue;
                    }
                    shelf.drawing.push(text.clone());
                    break Job::Later(text);
                }
                if hand.pen.is_none() {
                    shelf = shared
                        .asked
                        .wait(shelf)
                        .unwrap_or_else(PoisonError::into_inner);
                    continue;
                }
                let rested;
                (shelf, rested) = shared
                    .asked
                    .wait_timeout(shelf, REST)
                    .unwrap_or_else(PoisonError::into_inner);
                if rested.timed_out() {
                    break Job::Rest;
                }
            }
        };
        let wanted = !matches!(job, Job::Later(_));
        if wanted != hurries {
            hurries = wanted;
            hurry(hurries);
        }
        let (text, picture) = match job {
            Job::Rest => {
                hand.pen = None;
                continue;
            }
            Job::Ask => {
                let shows = hand.ask();
                shared.shelf().shows = shows;
                ready();
                continue;
            }
            Job::Wanted(text) => {
                let picture = hand.picture(&text);
                (text, Some(picture))
            }
            Job::Later(text) => {
                let picture = hand.lacks(&text).then(|| hand.draw_ahead(&text));
                (text, picture)
            }
        };
        let mut shelf = shared.shelf();
        if shelf.closed {
            return;
        }
        shelf.drawing.retain(|of| *of != text);
        // It may have come on screen meanwhile.
        let near = shelf.near.contains(&text);
        let Some(picture) = picture else {
            if near && !shelf.has(&text) {
                shelf.wanted.push(text);
            }
            continue;
        };
        if !wanted && !near {
            continue;
        }
        shelf.pictures.insert(text, picture);
        // The last ones are always told of.
        if shelf.wanted.is_empty() || shelf.told.elapsed() >= BATCH {
            shelf.told = Instant::now();
            drop(shelf);
            ready();
        }
    }
}

/// Has all that `face` shows in its album before the picker ever opens, with what the PC has to
/// spare. The picker does the same for itself while it is open.
pub(crate) fn draw_ahead(face: Face, (side, size): (u32, u32)) {
    let Some(album) = album(&face, side, size) else {
        return;
    };
    let ink = (0, 0, 0);
    let look = Look {
        face,
        side,
        size,
        ink,
    };
    with_com(|| {
        let mut hand = Hand::new(look, Some(Arc::clone(&album)));
        hurry(false);
        let Some(shows) = album.shows().or_else(|| hand.ask()) else {
            return;
        };
        for (emoji, _) in emojis().iter().zip(shows.iter()).filter(|(_, shown)| **shown) {
            while emoji_picker_open() {
                hand.pen = None;
                std::thread::sleep(REST);
            }
            let text = emoji.text(SkinTone::Yellow);
            if hand.lacks(&text) {
                hand.draw_ahead(&text);
            }
        }
    });
}

fn known_to_show(face: &Face) -> Option<Arc<[bool]>> {
    if *face == Face::Symbols {
        return Some(Arc::default());
    }
    let kept = SHOWS.lock().unwrap_or_else(PoisonError::into_inner);
    let of = kept.iter().find(|(of, _)| of == face);
    of.map(|(_, shows)| Arc::clone(shows))
}

fn remember(face: &Face, shows: &Arc<[bool]>) {
    let mut kept = SHOWS.lock().unwrap_or_else(PoisonError::into_inner);
    kept.retain(|(of, _)| of != face);
    kept.push((face.clone(), Arc::clone(shows)));
}

fn all_shown(pen: &EmojiPen) -> Arc<[bool]> {
    emojis()
        .iter()
        .map(|e| e.is_country() || pen.has(&e.text(SkinTone::Yellow)))
        .collect()
}

/// Which emojis the font of `look` shows, asked of it here and now.
fn shown_by(look: &Look) -> Arc<[bool]> {
    std::thread::scope(|scope| {
        let asked = scope.spawn(|| {
            let mut found = None;
            with_com(|| found = Hand::new(look.clone(), None).ask());
            found
        });
        let shows = asked.join().ok().flatten();
        shows.unwrap_or_else(|| vec![false; emojis().len()].into())
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::mpsc;

    use super::*;

    /// What this process has taken for itself, and what of it is in memory, in MB.
    fn memory() -> (f64, f64) {
        use windows::Win32::System::ProcessStatus::{
            K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
        };
        use windows::Win32::System::Threading::GetCurrentProcess;
        let mut is = PROCESS_MEMORY_COUNTERS_EX::default();
        let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        // SAFETY: Written into a local of the size told.
        _ = unsafe {
            K32GetProcessMemoryInfo(
                GetCurrentProcess(),
                std::ptr::from_mut(&mut is).cast::<PROCESS_MEMORY_COUNTERS>(),
                size,
            )
        };
        let mb = |bytes: usize| bytes as f64 / f64::from(1 << 20);
        (mb(is.PrivateUsage), mb(is.WorkingSetSize))
    }

    /// What a first opening costs, step by step: alone in a process, and in release. With
    /// `MAKO_EMOJI_ALBUM` a folder, what is drawn is kept there; with `MAKO_EMOJI_FONT` it is drawn
    /// from that file.
    /// `cargo test --release -p platform-windows emoji_costs -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement"]
    fn emoji_costs() {
        let face = std::env::var_os("MAKO_EMOJI_FONT")
            .map_or(Face::Windows, |file| Face::File(file.into()));
        let (side, size) = (44, 32);
        let look = Look {
            face: face.clone(),
            side,
            size,
            ink: (236, 238, 244),
        };
        let mut last = (Instant::now(), memory());
        println!("{face:?}: at first {:.1} MB, {:.1} in memory", last.1.0, last.1.1);
        let mut step = |what: &str| {
            let (took, now) = (last.0.elapsed(), memory());
            println!(
                "{what:<34} {:>7.1} ms  {:+6.1} MB ({:.1})  in memory {:+6.1} ({:.1})",
                took.as_secs_f64() * 1000.0,
                now.0 - last.1.0,
                now.0,
                now.1 - last.1.1,
                now.1
            );
            last = (Instant::now(), now);
        };
        _ = emojis().len();
        step("the list");
        group_marks(20, 15.0);
        step("the buttons' drawings");
        let texts = |of: std::ops::Range<usize>| -> Vec<String> {
            let of = emojis()[of].iter();
            of.map(|emoji| emoji.text(SkinTone::Yellow)).collect()
        };
        let all = emojis().len();
        for time in ["first", "second"] {
            println!("the {time} time");
            let mut pictures = EmojiPictures::new(face.clone(), (side, size), look.ink, || {});
            step("  the pictures, to open with");
            for page in [0..54, 900..954] {
                let page = texts(page);
                pictures.want(page.iter().cloned());
                while page.iter().any(|text| matches!(pictures.get(text), Picture::Waiting)) {
                    std::thread::sleep(Duration::from_micros(200));
                }
                step("  a page of them");
            }
            pictures.later(texts(0..all).into_iter());
            let since = Instant::now();
            loop {
                let shelf = pictures.shared.shelf();
                if shelf.later.is_empty() && shelf.drawing.is_empty() {
                    break;
                }
                drop(shelf);
                assert!(since.elapsed() < Duration::from_secs(50), "drawn ahead");
                std::thread::sleep(Duration::from_millis(5));
            }
            pictures.learn();
            step("  all the others, ahead");
            std::thread::sleep(REST + Duration::from_millis(300));
            step("  at rest");
            drop(pictures);
            std::thread::sleep(Duration::from_millis(100));
            step("  the picker closed");
            crate::dpi::give_back_freed_memory();
            step("  what was freed given back");
        }
    }

    #[test]
    fn what_the_album_has_needs_no_font_and_what_is_far_is_let_go_of() {
        let folder = std::env::temp_dir().join(format!("mako-pictures-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        // A size no other test has: what is kept of the last picker is nobody else's then. And
        // Windows' font by its file, which no other test asks what it has: it is asked but once.
        let (side, size) = (28, 25);
        let windows = std::env::var_os("WINDIR").map_or_else(|| "C:/Windows".into(), PathBuf::from);
        let font = Face::File(windows.join("Fonts/seguiemj.ttf"));
        let open = |face: Face, tell: mpsc::Sender<()>| {
            let album = Album::within(&folder, &face, side, size);
            assert!(album.is_some());
            let tell = Mutex::new(tell);
            EmojiPictures::with(album, face, (side, size), (9, 9, 9), move || {
                _ = tell.lock().unwrap().send(())
            })
        };
        let texts: Vec<String> = emojis()[..40]
            .iter()
            .map(|emoji| emoji.text(SkinTone::Yellow))
            .collect();
        let (tell, told) = mpsc::channel();
        let mut pictures = open(font.clone(), tell);
        // Nobody waits for the font to say what it has; it does, and nothing else is told.
        assert!(pictures.shows(0));
        pictures.later(texts.iter().cloned());
        let album = Album::within(&folder, &font, side, size);
        assert!(album.is_none(), "one at a time writes in it");
        let since = Instant::now();
        while pictures.shared.shelf().shows.is_none() || !pictures.shared.shelf().later.is_empty() {
            assert!(since.elapsed() < Duration::from_secs(20), "drawn");
            std::thread::sleep(Duration::from_millis(2));
        }
        pictures.learn();
        assert!(!pictures.shows(usize::MAX));
        assert!(pictures.shared.shelf().pictures.is_empty(), "nobody needs one yet");
        drop(pictures);
        assert!(told.recv_timeout(Duration::from_secs(20)).is_ok(), "told of what the font has");
        // Those who drew let go of the album a moment later.
        let since = Instant::now();
        let album = loop {
            if let Some(album) = Album::within(&folder, &font, side, size) {
                break album;
            }
            assert!(since.elapsed() < Duration::from_secs(20), "let go of");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert!(album.shows().is_some());
        assert!(texts[..39].iter().all(|text| !album.lacks(text)));
        // Drawn by a font that is not there, it can only be the album's.
        let nowhere = Look {
            face: Face::File("nowhere.ttf".into()),
            side,
            size,
            ink: (9, 9, 9),
        };
        let mut hand = Hand::new(nowhere, Some(album));
        assert!(hand.picture(&texts[3]).is_some() && hand.pen.is_none());
        assert!(hand.picture("\u{1F1E7}\u{1F1F7}").is_none());
        drop(hand);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn no_more_are_held_than_are_about_to_be_seen() {
        let (side, size) = (400, 30);
        let pictures = EmojiPictures::new(Face::Symbols, (side, size), (9, 9, 9), || {});
        let blank: Option<Arc<[u32]>> = Some(Arc::from(Vec::new()));
        for text in ["a", "b", "c", "d", "e", "f", "g"] {
            pictures.shared.shelf().pictures.insert(text.into(), blank.clone());
        }
        pictures.want(["a", "g"].into_iter().map(String::from));
        let mut held: Vec<String> = pictures.shared.shelf().pictures.keys().cloned().collect();
        held.sort();
        assert_eq!(held, ["a", "g"]);
        assert!((1..=HANDS).contains(&hands(&Face::Windows)));
        assert_eq!(hands(&Face::Symbols), 1);
    }

    #[test]
    fn they_come_as_asked_and_are_there_the_next_time() {
        let (tell, told) = mpsc::channel();
        let open = |tell: mpsc::Sender<()>| {
            let tell = Mutex::new(tell);
            EmojiPictures::new(Face::Windows, (26, 24), (9, 9, 9), move || {
                _ = tell.lock().unwrap().send(())
            })
        };
        let pictures = open(tell.clone());
        assert!(matches!(pictures.get("😀"), Picture::Waiting));
        pictures.want(["😀", "💀"].into_iter().map(String::from));
        while matches!(pictures.get("💀"), Picture::Waiting) {
            told.recv_timeout(Duration::from_secs(20)).expect("drawn");
        }
        for text in ["😀", "💀"] {
            assert!(
                matches!(pictures.get(text), Picture::Here(p) if p.len() == 26 * 26),
                "{text}"
            );
        }
        drop(pictures);
        let again = open(tell);
        assert!(matches!(again.get("💀"), Picture::Here(_)));
        // With no album to keep them in, those that nobody asked for wait until somebody does.
        while told.try_recv().is_ok() {}
        again.later(["\u{1F1E7}\u{1F1F7}"].into_iter().map(String::from));
        std::thread::sleep(Duration::from_millis(30));
        assert!(matches!(again.get("\u{1F1E7}\u{1F1F7}"), Picture::Waiting));
        again.want(["\u{1F480}", "\u{1F1E7}\u{1F1F7}"].into_iter().map(String::from));
        while matches!(again.get("\u{1F1E7}\u{1F1F7}"), Picture::Waiting) {
            told.recv_timeout(Duration::from_secs(20)).expect("drawn");
        }
        // In another ink all but the flags that are letters are good.
        drop(again);
        let other = EmojiPictures::new(Face::Windows, (26, 24), (240, 240, 240), || {});
        assert!(matches!(other.get("\u{1F480}"), Picture::Here(_)));
        assert!(matches!(other.get("\u{1F1E7}\u{1F1F7}"), Picture::Waiting));
        // What was drawn for another size is not taken for this one.
        drop(other);
        let larger = EmojiPictures::new(Face::Windows, (40, 36), (9, 9, 9), || {});
        assert!(matches!(larger.get("💀"), Picture::Waiting));
        // Countries are there with or without flags in the font.
        let at = |text| shell_core::emoji_at(text).unwrap().0;
        assert!(larger.shows(at("🇧🇷")) && larger.shows(at("😀")));
        assert!(!larger.shows(usize::MAX));
        // Every group has a line drawing, and lines are not all of it.
        let marks = group_marks(20, 14.0);
        assert_eq!(
            marks.len(),
            shell_core::EmojiGroup::ALL.len() + shell_core::emoji_symbols().len()
        );
        for mark in marks.iter() {
            let inked = mark.iter().filter(|ink| **ink > 128).count();
            assert!((10..300).contains(&inked), "{inked}");
        }
    }
}
