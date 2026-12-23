//! The pictures the picker shows, emojis and the characters that are none, drawn on threads of
//! their own: those on screen first, and then all the others while nobody needs one, so that they
//! are there before the page is. The panel never waits for one.

use std::collections::HashMap;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use shell_core::{SkinTone, emoji_at, emojis};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST, THREAD_PRIORITY_NORMAL,
};

use super::marks;
use super::pen::{EmojiPen, Face};

/// With the picker closed no more of them are kept than have this many pixels, 16 MB: all of them
/// but on a display of a high scale, where those last on screen are.
const KEPT_PIXELS: usize = 4 << 20;
/// How long is drawn before what is ready is shown: a frame.
const BATCH: Duration = Duration::from_millis(16);
/// How many draw Windows' own, whose shapes and gradients take about 8 ms each; those of a file are
/// pictures already.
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
    /// To draw while none is wanted, the same way round. Nobody is told of these.
    later: Vec<String>,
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
    /// Which of `emojis()` the font shows.
    shows: Arc<[bool]>,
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
        let look = Look {
            face,
            side,
            size,
            ink,
        };
        let had = kept(&look.face).take().and_then(|had| look.takes(had));
        let shelf = Shelf {
            pictures: had.unwrap_or_default(),
            wanted: Vec::new(),
            later: Vec::new(),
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
        for _ in 0..if look.face == Face::Windows { HANDS } else { 1 } {
            let (theirs, about, ready) = (Arc::clone(&shared), look.clone(), Arc::clone(&ready));
            let _ = std::thread::Builder::new()
                .name("mako-emoji-pictures".into())
                .spawn(move || with_com(|| draw_as_asked(&theirs, &about, &*ready)));
        }
        let shows = shown_by(&look);
        Self {
            shared,
            look,
            shows,
        }
    }

    pub(crate) const fn side(&self) -> u32 {
        self.look.side
    }

    /// Whether the font has the emoji at `at` of `emojis()`. A country with no flag in it is there
    /// all the same, by its letters: many apps have a flag for it. Symbols are no emojis: none is.
    pub(crate) fn shows(&self, at: usize) -> bool {
        self.shows.get(at).copied().unwrap_or(false)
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
        shelf.near = near;
        if !shelf.wanted.is_empty() {
            self.shared.asked.notify_all();
        }
    }

    /// These may come on screen some time, the first the soonest: drawn while none is wanted.
    pub(crate) fn later(&self, texts: impl Iterator<Item = String>) {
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
        if pictures.len() * (self.look.side * self.look.side) as usize > KEPT_PIXELS {
            pictures.retain(|text, _| shelf.near.contains(text));
        }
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

fn draw_as_asked(shared: &Shared, look: &Look, ready: &dyn Fn()) {
    // The font's file is open for as long as the pen is: closed, the picker lets go of it.
    let pen = EmojiPen::new(&look.face, look.side, look.size as f32, look.ink).ok();
    let mut hurries = true;
    loop {
        let (next, wanted) = {
            let mut shelf = shared.shelf();
            let (next, wanted) = loop {
                if shelf.closed {
                    return;
                }
                if let Some(text) = shelf.wanted.pop() {
                    break (text, true);
                }
                if let Some(text) = shelf.later.pop() {
                    if shelf.has(&text) {
                        continue;
                    }
                    break (text, false);
                }
                shelf = shared
                    .asked
                    .wait(shelf)
                    .unwrap_or_else(PoisonError::into_inner);
            };
            shelf.drawing.push(next.clone());
            (next, wanted)
        };
        if wanted != hurries {
            hurries = wanted;
            let how = if hurries {
                THREAD_PRIORITY_NORMAL
            } else {
                THREAD_PRIORITY_LOWEST
            };
            // SAFETY: This thread's own.
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), how) };
        }
        let picture = pen
            .as_ref()
            .and_then(|pen| pen.draw(&next).ok())
            .map(Arc::from);
        let mut shelf = shared.shelf();
        if shelf.closed {
            return;
        }
        // It may have come on screen meanwhile.
        let wanted = wanted || shelf.near.contains(&next);
        shelf.drawing.retain(|text| *text != next);
        shelf.pictures.insert(next, picture);
        // The last ones are always told of.
        if wanted && (shelf.wanted.is_empty() || shelf.told.elapsed() >= BATCH) {
            shelf.told = Instant::now();
            drop(shelf);
            ready();
        }
    }
}

/// Which emojis the font of `look` shows. Asked of it once.
fn shown_by(look: &Look) -> Arc<[bool]> {
    if look.face == Face::Symbols {
        return Arc::default();
    }
    let kept = SHOWS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, shows)) = kept.iter().find(|(face, _)| *face == look.face) {
        return Arc::clone(shows);
    }
    drop(kept);
    let mut shows: Arc<[bool]> = Arc::from(vec![false; emojis().len()]);
    std::thread::scope(|scope| {
        let asked = scope.spawn(|| {
            let mut found = None;
            with_com(|| {
                found = EmojiPen::new(&look.face, 32, 32.0, look.ink)
                    .ok()
                    .map(|pen| {
                        emojis()
                            .iter()
                            .map(|e| e.is_country() || pen.has(&e.text(SkinTone::Yellow)))
                            .collect::<Arc<[bool]>>()
                    });
            });
            found
        });
        if let Ok(Some(found)) = asked.join() {
            shows = found;
        }
    });
    SHOWS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((look.face.clone(), Arc::clone(&shows)));
    shows
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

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
        // One that nobody asked for yet is drawn too, and told to nobody.
        while told.try_recv().is_ok() {}
        again.later(["\u{1F600}", "\u{1F1E7}\u{1F1F7}"].into_iter().map(String::from));
        let since = Instant::now();
        while matches!(again.get("\u{1F1E7}\u{1F1F7}"), Picture::Waiting) {
            assert!(since.elapsed() < Duration::from_secs(20), "drawn");
            std::thread::sleep(Duration::from_millis(2));
        }
        std::thread::sleep(Duration::from_millis(20));
        assert!(told.try_recv().is_err());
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
