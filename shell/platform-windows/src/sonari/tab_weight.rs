//! How much of the computer's memory the page of a tab takes, which the card under the tab says.
//!
//! The engine tells which frames each of its processes runs: a page's own, and those of other sites
//! in it, which it runs apart. A process that runs the frames of several tabs counts for each of
//! them in equal parts, so that no memory is told twice. It is read as a card opens, and every
//! couple of seconds while it is open; never otherwise.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use shell_core::SonariStrings;
use shell_core::sonari::downloads::format_size;
use webview2_com::GetProcessExtendedInfosCompletedHandler;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use windows_core_wv::Interface;

use super::SonariApp;
use super::monitor::memory_of;

/// How often it is read again while the card is open.
const EVERY: Duration = Duration::from_secs(2);
/// No page is this many frames deep.
const DEEPEST: usize = 64;

/// What the tabs of a window were last seen to take, in bytes, and when that was asked.
#[derive(Default)]
pub(super) struct Weights {
    by: HashMap<u64, u64>,
    asked: Option<Instant>,
}

impl Weights {
    /// What tab `id` takes, as it is said.
    pub(super) fn said(&self, id: u64, t: &SonariStrings) -> Option<String> {
        let mark = t.decimal_mark.chars().next().unwrap_or('.');
        self.by.get(&id).map(|&bytes| format_size(bytes, mark))
    }

    /// Whether it is to be read now, a card being open.
    fn due(&mut self, now: Instant) -> bool {
        let due = self.asked.is_none_or(|at| now.duration_since(at) >= EVERY);
        if due {
            self.asked = Some(now);
        }
        due
    }
}

/// Asks what each of `pages` (a tab, and its page's own frame) takes.
pub(super) fn ask(environment: &ICoreWebView2Environment, pages: Vec<(u64, u32)>, tell: impl Fn(Vec<(u64, u64)>) + 'static) {
    let Ok(environment) = environment.cast::<ICoreWebView2Environment13>() else {
        return;
    };
    let done = GetProcessExtendedInfosCompletedHandler::create(Box::new(move |result, infos| {
        if let Some(infos) = result.ok().and(infos) {
            tell(shares(&pages, &running(&infos)));
        }
        Ok(())
    }));
    // SAFETY: Asks this thread's engine, which answers on this thread.
    let _ = unsafe { environment.GetProcessExtendedInfos(&done) };
}

/// The frame of a page, as the engine numbers it.
pub(super) fn frame_of(view: &ICoreWebView2) -> Option<u32> {
    let mut id = 0;
    // SAFETY: Reads a number of this thread's page.
    unsafe { view.cast::<ICoreWebView2_20>().ok()?.FrameId(&mut id) }.ok()?;
    Some(id)
}

/// What each process that runs pages takes, and the pages it runs something of.
fn running(infos: &ICoreWebView2ProcessExtendedInfoCollection) -> Vec<(u64, Vec<u32>)> {
    let mut count = 0;
    // SAFETY: Reads what the engine has just handed to this thread.
    let _ = unsafe { infos.Count(&mut count) };
    (0..count).filter_map(|n| one(infos, n)).collect()
}

fn one(infos: &ICoreWebView2ProcessExtendedInfoCollection, n: u32) -> Option<(u64, Vec<u32>)> {
    let (mut kind, mut pid) = (COREWEBVIEW2_PROCESS_KIND::default(), 0);
    // SAFETY: As in `running`.
    unsafe {
        let info = infos.GetValueAtIndex(n).ok()?;
        let process = info.ProcessInfo().ok()?;
        process.Kind(&mut kind).ok()?;
        if kind != COREWEBVIEW2_PROCESS_KIND_RENDERER {
            return None;
        }
        process.ProcessId(&mut pid).ok()?;
        let frames = info.AssociatedFrameInfos().ok()?.GetIterator().ok()?;
        let mut pages = Vec::new();
        let mut more = windows_core_wv::BOOL::default();
        let _ = frames.HasCurrent(&mut more);
        while more.as_bool() {
            if let Some(page) = frames.GetCurrent().ok().and_then(page_of)
                && !pages.contains(&page)
            {
                pages.push(page);
            }
            more = false.into();
            let _ = frames.MoveNext(&mut more);
        }
        Some((memory_of(u32::try_from(pid).ok()?)?, pages))
    }
}

/// The number of the page `frame` is in, itself or a frame of it.
fn page_of(frame: ICoreWebView2FrameInfo) -> Option<u32> {
    let mut frame: ICoreWebView2FrameInfo2 = frame.cast().ok()?;
    for _ in 0..DEEPEST {
        // SAFETY: As in `running`. A page's own frame has none over it.
        match unsafe { frame.ParentFrameInfo() } {
            Ok(over) => frame = over.cast().ok()?,
            Err(_) => break,
        }
    }
    let mut id = 0;
    // SAFETY: As in `running`.
    unsafe { frame.FrameId(&mut id) }.ok()?;
    Some(id)
}

/// What each of `pages` takes of the `running` processes.
fn shares(pages: &[(u64, u32)], running: &[(u64, Vec<u32>)]) -> Vec<(u64, u64)> {
    let of = |frame: u32| -> u64 { running.iter().filter(|(_, runs)| runs.contains(&frame)).map(|(bytes, runs)| bytes / runs.len() as u64).sum() };
    pages.iter().map(|&(id, frame)| (id, of(frame))).filter(|&(_, bytes)| bytes > 0).collect()
}

impl SonariApp {
    /// The tab whose card is open.
    fn card_open(&self) -> Option<u64> {
        self.bar.cards_open().or_else(|| self.card.filter(|card| card.open).map(|card| card.tab))
    }

    /// Reads what the tabs take when the card that says it is open, or about to be (`soon`).
    pub(super) fn weigh_tabs(&mut self, soon: bool) {
        if (soon || self.card_open().is_some()) && self.weights.due(Instant::now()) {
            self.web.weigh();
            self.web.wake_in(EVERY + Duration::from_millis(10));
        }
    }

    /// What the tabs take came.
    pub(super) fn tabs_weighed(&mut self, now: Vec<(u64, u64)>) {
        let t = self.strings();
        let open = self.card_open();
        let shown: Vec<u64> = open.map(|id| self.card_tabs(id)).unwrap_or_default();
        let said = |weights: &Weights| shown.iter().chain(&open).map(|&id| weights.said(id, t)).collect::<Vec<_>>();
        let before = said(&self.weights);
        self.weights.by = now.into_iter().collect();
        if said(&self.weights) != before {
            self.bar.card_changed();
            self.card_dirty |= self.card.is_some_and(|card| card.open);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1024 * 1024;

    #[test]
    fn a_tab_takes_its_own_processes_and_a_part_of_those_it_shares() {
        let running = [
            (200 * MB, vec![10]),
            // A site framed in both, run apart from them.
            (60 * MB, vec![10, 20]),
            (90 * MB, vec![20]),
            // Another window's, and one kept ready that runs nothing yet.
            (500 * MB, vec![99]),
            (30 * MB, vec![]),
        ];
        assert_eq!(shares(&[(1, 10), (2, 20), (3, 30)], &running), [(1, 230 * MB), (2, 120 * MB)], "and none is told of one with no process");
    }

    #[test]
    fn it_is_said_in_the_persons_language() {
        let mut weights = Weights::default();
        weights.by.insert(1, 312_000_000);
        weights.by.insert(2, 1_500_000_000);
        let t = shell_core::i18n::sonari_strings_in(shell_core::Language::PtBr);
        assert_eq!(weights.said(1, t).as_deref(), Some("312 MB"));
        assert_eq!(weights.said(2, t).as_deref(), Some("1,5 GB"));
        assert_eq!(weights.said(3, t), None);
    }

    #[test]
    fn it_is_read_at_most_every_couple_of_seconds() {
        let (mut weights, now) = (Weights::default(), Instant::now());
        assert!(weights.due(now) && !weights.due(now + Duration::from_secs(1)));
        assert!(weights.due(now + EVERY));
    }
}
