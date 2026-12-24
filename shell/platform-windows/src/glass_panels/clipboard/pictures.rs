//! The pictures beside the copies: an app's icon, a file's, and a copied image made small. They
//! are read on two threads of their own, one for what is on the user's drives, which may be slow
//! or gone, and the panel is woken when one comes.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};

use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};

use super::super::PanelWake;
use super::super::canvas::prebake_rounded_bitmap;
use crate::clipboard::Clips;

/// What there is a picture of.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Want {
    App(String),
    /// The files of a copy: the first of them that is still there.
    Files(Vec<String>),
    /// A copied image, by its number.
    Image(u64),
}

/// Premultiplied, `w` by `h` pixels.
pub(super) struct Picture {
    pub w: usize,
    pub h: usize,
    pub pixels: Vec<u32>,
}

#[derive(Clone)]
pub(super) enum Found {
    Here(Arc<Picture>),
    /// There is none to show.
    Nothing,
    /// None of the files is there any more.
    Gone,
}

/// How large they are, in pixels.
#[derive(Clone, Copy)]
pub(super) struct Sizes {
    pub icon: u32,
    /// The most an image takes across and down, and how round its corners are.
    pub image: (u32, u32),
    pub round: f32,
}

pub(super) struct Pictures {
    here: Arc<Mutex<HashMap<Want, Found>>>,
    asked: HashSet<Want>,
    near: Sender<Want>,
    drives: Sender<Want>,
}

type Find = Arc<dyn Fn(&Want) -> Found + Send + Sync>;

impl Pictures {
    pub(super) fn of(clips: Clips, sizes: Sizes, wake: Arc<AtomicIsize>) -> Self {
        Self::with(Arc::new(move |want| find(&clips, want, sizes)), wake)
    }

    pub(super) fn with(find: Find, wake: Arc<AtomicIsize>) -> Self {
        let here = Arc::default();
        let start = |name: &str| {
            let (ask, asked) = channel();
            let (find, here, wake) = (Arc::clone(&find), Arc::clone(&here), Arc::clone(&wake));
            // With no thread the drawings of the kinds stand in for them.
            let _ = std::thread::Builder::new()
                .name(name.into())
                .spawn(move || read(&asked, &find, &here, &wake));
            ask
        };
        Self {
            near: start("mako-clips-pictures"),
            drives: start("mako-clips-files"),
            here,
            asked: HashSet::new(),
        }
    }

    /// The picture, once it came; it is asked for the first time.
    pub(super) fn get(&mut self, want: &Want) -> Option<Found> {
        let found = self.here.lock().unwrap_or_else(PoisonError::into_inner).get(want).cloned();
        if found.is_none() && self.asked.insert(want.clone()) {
            let to = if matches!(want, Want::Files(_)) { &self.drives } else { &self.near };
            let _ = to.send(want.clone());
        }
        found
    }
}

/// Until the panel is gone.
fn read(
    asked: &Receiver<Want>,
    find: &Find,
    here: &Mutex<HashMap<Want, Found>>,
    wake: &AtomicIsize,
) {
    // SAFETY: Paired with the call below, on this thread. The Shell's icons want an apartment.
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    while let Ok(want) = asked.recv() {
        let found = find(&want);
        here.lock().unwrap_or_else(PoisonError::into_inner).insert(want, found);
        let window = wake.load(Ordering::Acquire);
        if window != 0 {
            PanelWake(window).wake();
        }
    }
    if com {
        // SAFETY: As above; nothing of it is left on this thread.
        unsafe { CoUninitialize() };
    }
}

fn find(clips: &Clips, want: &Want, sizes: Sizes) -> Found {
    let icon = |path: &Path| {
        let icon = crate::icons::extract_path_icon_bitmap(path, path.is_dir(), sizes.icon);
        Found::Here(Arc::new(Picture {
            w: icon.width as usize,
            h: icon.height as usize,
            pixels: icon.bgra_premul,
        }))
    };
    match want {
        Want::App(path) if Path::new(path).is_file() => icon(Path::new(path)),
        Want::App(_) => Found::Nothing,
        Want::Files(files) => files
            .iter()
            .map(Path::new)
            .find(|path| path.exists())
            .map_or(Found::Gone, icon),
        Want::Image(id) => {
            let Some(image) = clips.thumb(*id).filter(|image| image.width * image.height > 0) else {
                return Found::Nothing;
            };
            let (w, h) = fitted((image.width, image.height), sizes.image);
            Found::Here(Arc::new(Picture {
                w: w as usize,
                h: h as usize,
                pixels: prebake_rounded_bitmap(&image, w as usize, h as usize, sizes.round),
            }))
        }
    }
}

/// The size of a `w` by `h` image in `most`: whole, and never larger than it is.
fn fitted((w, h): (u32, u32), most: (u32, u32)) -> (u32, u32) {
    let k = (most.0 as f32 / w as f32).min(most.1 as f32 / h as f32).min(1.0);
    let side = |long: u32| ((long as f32 * k).round() as u32).max(1);
    (side(w), side(h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_fits_whole_and_never_grows() {
        assert_eq!(fitted((1920, 1080), (84, 56)), (84, 47));
        assert_eq!(fitted((100, 1000), (84, 56)), (6, 56));
        assert_eq!(fitted((16, 16), (84, 56)), (16, 16));
        assert_eq!(fitted((5000, 1), (84, 56)), (84, 1));
    }

    #[test]
    fn each_picture_is_read_once_and_then_is_here() {
        use std::sync::atomic::AtomicUsize;
        use std::time::{Duration, Instant};
        let times = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&times);
        let find = move |want: &Want| {
            count.fetch_add(1, Ordering::Relaxed);
            if matches!(want, Want::Files(_)) { Found::Gone } else { Found::Nothing }
        };
        let mut pictures = Pictures::with(Arc::new(find), Arc::default());
        let wants = [Want::App("a".into()), Want::Files(vec!["b".into()])];
        let until = Instant::now() + Duration::from_secs(5);
        while !wants.iter().all(|want| pictures.get(want).is_some()) {
            assert!(Instant::now() < until, "they never came");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(matches!(pictures.get(&wants[1]), Some(Found::Gone)));
        assert_eq!(times.load(Ordering::Relaxed), 2);
    }
}
