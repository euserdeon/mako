//! Where the time between two frames of an animation goes, for the diagnostics log: a stutter says
//! what it was spent on.

use std::cell::RefCell;
use std::time::{Duration, Instant};

/// What the animations' thread does between two frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    /// Waiting for the time of the next frame.
    Wait,
    /// What was told and asked of it: messages, commands, what other windows did.
    Asked,
    /// Pictures of windows and of what is behind them.
    Pictures,
    /// Drawing the frame, and the Docks' glass its part of it.
    Draw,
    /// Handing it to Windows.
    Present,
    Rest,
}

const PARTS: [(Part, &str); 6] = [
    (Part::Wait, "waited"),
    (Part::Asked, "asked"),
    (Part::Pictures, "pictures"),
    (Part::Draw, "drew"),
    (Part::Present, "presented"),
    (Part::Rest, "rest"),
];

type Spent = [Duration; PARTS.len()];

#[derive(Default)]
pub(crate) struct Gaps {
    marked: Option<Instant>,
    spent: Spent,
    last: Option<Instant>,
    presents: u32,
    worst: Duration,
    worst_spent: Spent,
}

impl Gaps {
    pub(crate) fn starting(now: Instant) -> Self {
        Self { marked: Some(now), ..Self::default() }
    }

    pub(crate) fn spend(&mut self, part: Part, now: Instant) {
        if let Some(marked) = self.marked.replace(now) {
            self.spent[part as usize] += now.saturating_duration_since(marked);
        }
    }

    pub(crate) fn present(&mut self, now: Instant) {
        self.presents += 1;
        let spent = std::mem::take(&mut self.spent);
        if let Some(last) = self.last.replace(now) {
            let gap = now.saturating_duration_since(last);
            if gap > self.worst {
                (self.worst, self.worst_spent) = (gap, spent);
            }
        }
    }

    /// "N presents, worst gap M ms (waited W, drew D)", with what took a millisecond or more.
    pub(crate) fn told(&self) -> String {
        let ms = |time: Duration| time.as_secs_f32() * 1000.0;
        let parts: Vec<String> = PARTS
            .iter()
            .map(|(part, name)| (name, ms(self.worst_spent[*part as usize])))
            .filter(|(_, time)| *time >= 1.0)
            .map(|(name, time)| format!("{name} {time:.1}"))
            .collect();
        let parts = if parts.is_empty() {
            String::new()
        } else {
            format!(" ({})", parts.join(", "))
        };
        format!("{} presents, worst gap {:.1} ms{parts}", self.presents, ms(self.worst))
    }
}

thread_local! {
    /// Of the one thread that animates.
    static GAPS: RefCell<Gaps> = RefCell::default();
}

/// The time since the last call went into `part`.
pub(super) fn spent(part: Part) {
    GAPS.with_borrow_mut(|gaps| gaps.spend(part, Instant::now()));
}

/// A frame went out.
pub(super) fn presented() {
    GAPS.with_borrow_mut(|gaps| gaps.present(Instant::now()));
}

/// The count begins anew, with nothing presented yet: what was done before is no part of it.
pub(super) fn start() {
    GAPS.with_borrow_mut(|gaps| *gaps = Gaps::starting(Instant::now()));
}

/// What there is to say of the animation that just ended; the next count begins.
pub(super) fn take() -> String {
    let told = GAPS.with_borrow(Gaps::told);
    start();
    told
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_worst_gap_says_what_it_was_spent_on() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut gaps = Gaps::starting(at(0));
        gaps.present(at(0));
        // An even one.
        gaps.spend(Part::Wait, at(7));
        gaps.spend(Part::Draw, at(8));
        gaps.present(at(8));
        // One held up by a picture, taken in two goes.
        gaps.spend(Part::Wait, at(10));
        gaps.spend(Part::Pictures, at(24));
        gaps.spend(Part::Wait, at(26));
        gaps.spend(Part::Pictures, at(28));
        gaps.present(at(28));
        // What comes after is no part of it.
        gaps.spend(Part::Present, at(36));
        gaps.present(at(36));
        assert_eq!(gaps.told(), "4 presents, worst gap 20.0 ms (waited 4.0, pictures 16.0)");
        assert_eq!(Gaps::default().told(), "0 presents, worst gap 0.0 ms");
    }

    #[test]
    fn every_part_has_its_own_place() {
        for (at, (part, _)) in PARTS.iter().enumerate() {
            assert_eq!(*part as usize, at);
        }
    }
}
