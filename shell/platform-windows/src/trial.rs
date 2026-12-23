//! Parts of Mako put aside for a moment, one at a time, to see what each costs the screen.
//!
//! Only for looking into it: the words in `%LOCALAPPDATA%\MakoShell\trial.txt` name them, read
//! again a few times a second. Without that file, as anywhere but on a developer's computer,
//! everything works. Nothing else can be asked for by it.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Instant;

/// What can be put aside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The glass's picture of what is behind it.
    Capture,
    /// Building that picture's windows again as their order changes.
    Rebuild,
    /// The animations of windows.
    Animations,
    /// The pictures of windows taken ahead for those animations.
    Pictures,
    /// `Alt+Tab`'s window made ahead.
    Switcher,
    /// Drawing the Dock as it moves.
    Dock,
    /// The marbles of windows that show up.
    Marbles,
    /// Leaving the glass's picture alone when what changed is nowhere behind it.
    Spared,
}

const PARTS: [(Part, &str); 8] = [
    (Part::Capture, "capture"),
    (Part::Rebuild, "rebuild"),
    (Part::Animations, "animations"),
    (Part::Pictures, "pictures"),
    (Part::Switcher, "switcher"),
    (Part::Dock, "dock"),
    (Part::Marbles, "marbles"),
    (Part::Spared, "spared"),
];

const LOOK_AGAIN_MS: u64 = 250;

fn named(words: &str) -> u32 {
    let words: Vec<&str> = words.split_whitespace().take(PARTS.len()).collect();
    PARTS
        .iter()
        .filter(|(_, name)| words.contains(name))
        .fold(0, |bits, (part, _)| bits | 1 << *part as u32)
}

fn file() -> Option<std::path::PathBuf> {
    // A test's own, not the one of the Mako that runs meanwhile.
    #[cfg(test)]
    if let Some(own) = std::env::var_os("MAKO_TRIAL_FILE") {
        return Some(own.into());
    }
    std::env::var_os("LOCALAPPDATA")
        .map(|base| std::path::Path::new(&base).join("MakoShell").join("trial.txt"))
}

/// Whether `part` is put aside now.
pub fn aside(part: Part) -> bool {
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    static NEXT: AtomicU64 = AtomicU64::new(0);
    static ASIDE: AtomicU32 = AtomicU32::new(0);
    let now = BEGAN.get_or_init(Instant::now).elapsed().as_millis() as u64;
    let next = NEXT.load(Ordering::Relaxed);
    if now >= next
        && NEXT
            .compare_exchange(next, now + LOOK_AGAIN_MS, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
    {
        let words = file()
            .filter(|path| path.metadata().is_ok_and(|file| file.len() < 256))
            .and_then(|path| std::fs::read_to_string(path).ok());
        ASIDE.store(words.as_deref().map_or(0, named), Ordering::Relaxed);
    }
    ASIDE.load(Ordering::Relaxed) & (1 << part as u32) != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_parts_there_are_can_be_named() {
        assert_eq!(named(""), 0);
        assert_eq!(named("dock"), 1 << Part::Dock as u32);
        assert_eq!(named("rebuild\r\n capture"), 0b11);
        assert_eq!(named("docks C:\\x.exe ../dock"), 0);
        for (at, (part, _)) in PARTS.iter().enumerate() {
            assert_eq!(*part as usize, at);
        }
    }
}
