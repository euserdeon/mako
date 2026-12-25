//! What the Smart Search field says of a page that has just come, as Safari's does: that it can be
//! read in the Reader, then that it can be translated. The words stand for a moment where the
//! address is, with their symbol where the page's menu is, and one gives way straight to the other;
//! the address and the button of the translation come once all is said.

use std::time::Instant;

/// How long the words are there, coming and going included, and how long either takes, in seconds.
const FOR: f32 = 2.2;
const FADE: f32 = 0.2;
/// How long the translation waits for the Reader, which goes first and may answer a little later.
const HOLD: f32 = 0.35;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum News {
    Reader,
    Translation,
}

/// How far the words about each are over the address.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Telling {
    pub reader: f32,
    pub translation: f32,
    /// How much the button of the translation waits for what is said of it.
    pub held: f32,
}

impl Telling {
    pub(super) fn over(self) -> f32 {
        (self.reader + self.translation).min(1.0)
    }
}

/// What is being said, and what comes next.
#[derive(Default)]
pub(super) struct Tells {
    tab: u64,
    /// Each with how long after `since` it begins, in seconds.
    said: Vec<(News, f32)>,
    since: Option<Instant>,
    shown: Telling,
}

/// How far the words are over the address `at` seconds after they began to come; none once gone.
fn over(at: f32) -> Option<f32> {
    (at < FOR).then(|| {
        let t = (at / FADE).min((FOR - at) / FADE).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    })
}

impl Tells {
    /// There is something to say, or something is being said.
    pub(super) fn telling(&self) -> bool {
        self.since.is_some()
    }

    /// Has `news` said of the page of tab `tab`, after what is being said of it already.
    pub(super) fn tell(&mut self, tab: u64, news: News, now: Instant) {
        if self.tab != tab || self.since.is_none() {
            *self = Self { tab, since: Some(now), ..Self::default() };
        }
        if self.said.iter().any(|(said, _)| *said == news) {
            return;
        }
        let at = self.since.map_or(0.0, |since| now.duration_since(since).as_secs_f32());
        // The words that come begin as the last ones go.
        let after = |begins: f32| begins + FOR - FADE;
        match self.said.last().copied() {
            // What waits lets the Reader go first.
            Some((_, begins)) if news == News::Reader && begins > at => {
                self.said.insert(0, (news, at));
                self.said[1].1 = begins.max(after(at));
            }
            Some((_, begins)) => self.said.push((news, after(begins).max(at))),
            None => self.said.push((news, if news == News::Translation { at + HOLD } else { at })),
        }
        self.look(at);
    }

    fn look(&mut self, at: f32) {
        self.shown = Telling::default();
        for &(news, begins) in &self.said {
            let there = if at < begins { Some(0.0) } else { over(at - begins) };
            let Some(there) = there else { continue };
            match news {
                News::Reader => self.shown.reader = there,
                News::Translation => {
                    self.shown.translation = there;
                    self.shown.held = if at < begins + FOR - FADE { 1.0 } else { there };
                }
            }
        }
    }

    /// The words come and go. True when the field is to be drawn again.
    pub(super) fn step(&mut self, now: Instant) -> bool {
        let Some(since) = self.since else {
            return false;
        };
        let (at, was) = (now.duration_since(since).as_secs_f32(), self.shown);
        self.look(at);
        if self.said.iter().all(|(_, begins)| at >= begins + FOR) {
            self.stop();
            return true;
        }
        self.shown != was
    }

    /// How it stands for tab `tab`.
    pub(super) fn of(&self, tab: u64) -> Telling {
        if self.tab == tab { self.shown } else { Telling::default() }
    }

    pub(super) fn stop(&mut self) {
        *self = Self::default();
    }

    pub(super) fn forget(&mut self, tab: u64) {
        if self.tab == tab {
            self.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn at(tells: &mut Tells, start: Instant, seconds: f32) -> Telling {
        tells.step(start + Duration::from_secs_f32(seconds));
        tells.of(7)
    }

    #[test]
    fn the_words_come_stay_and_go() {
        assert_eq!(over(0.0), Some(0.0));
        assert!(over(0.1).is_some_and(|t| t > 0.3 && t < 0.7));
        assert_eq!(over(1.0), Some(1.0));
        assert!(over(FOR - 0.1).is_some_and(|t| t > 0.3 && t < 0.7));
        assert_eq!(over(FOR), None);
    }

    #[test]
    fn telling_ends_and_asks_for_no_more_frames() {
        let start = Instant::now();
        let mut tells = Tells::default();
        assert!(!tells.telling() && !tells.step(start));
        tells.tell(7, News::Reader, start);
        assert!(tells.step(start + Duration::from_millis(100)));
        assert!(tells.step(start + Duration::from_millis(500)));
        // Still words are not drawn again.
        assert!(!tells.step(start + Duration::from_millis(900)));
        assert!(tells.step(start + Duration::from_secs(3)) && !tells.telling());
        assert!(!tells.step(start + Duration::from_secs(4)));
        assert_eq!(tells.of(7), Telling::default());
    }

    #[test]
    fn the_reader_goes_first_and_gives_way_straight_to_the_translation() {
        let start = Instant::now();
        let mut tells = Tells::default();
        // The language is known before the article: it waits for it.
        tells.tell(7, News::Translation, start);
        assert_eq!(at(&mut tells, start, 0.1), Telling { held: 1.0, ..Telling::default() });
        tells.tell(7, News::Reader, start + Duration::from_millis(200));
        let one = at(&mut tells, start, 1.0);
        assert_eq!((one.reader, one.translation, one.held), (1.0, 0.0, 1.0));
        // Half way from one to the other the address does not show through.
        let both = at(&mut tells, start, 0.2 + FOR - FADE * 0.5);
        assert!((both.reader - both.translation).abs() < 0.01 && (both.over() - 1.0).abs() < 0.01, "{both:?}");
        let two = at(&mut tells, start, 3.4);
        assert_eq!((two.reader, two.translation, two.held), (0.0, 1.0, 1.0));
        // The button comes as its words go.
        let end = 0.2 + (FOR - FADE) + FOR;
        let last = at(&mut tells, start, end - FADE * 0.5);
        assert!(last.held < 0.7 && last.held == last.translation, "{last:?}");
        assert_eq!(at(&mut tells, start, end + 0.05), Telling::default());
        assert!(!tells.telling());
    }

    #[test]
    fn the_translation_alone_is_said_after_a_moment_and_the_same_is_not_said_twice() {
        let start = Instant::now();
        let mut tells = Tells::default();
        tells.tell(7, News::Translation, start);
        tells.tell(7, News::Translation, start + Duration::from_millis(100));
        assert_eq!(at(&mut tells, start, HOLD + 1.0).translation, 1.0);
        // A Reader that comes in the middle of it is said after.
        tells.tell(7, News::Reader, start + Duration::from_secs_f32(HOLD + 1.0));
        assert_eq!(at(&mut tells, start, HOLD + 1.5).reader, 0.0);
        let after = at(&mut tells, start, HOLD + FOR + 0.5);
        assert_eq!((after.reader, after.held), (1.0, 0.0));
        // Another page has its own news, and one that goes takes its own away.
        tells.tell(8, News::Reader, start + Duration::from_secs(4));
        assert_eq!(tells.of(7), Telling::default());
        tells.forget(7);
        assert!(tells.telling());
        tells.forget(8);
        assert!(!tells.telling());
    }
}
