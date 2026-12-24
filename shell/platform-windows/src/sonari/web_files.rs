//! Who brings each file: the engine, as in any browser, or Sonari itself, in several parts at once
//! ([`in_parts`]).
//!
//! The engine has every file first, and waits with it while its site is asked whether it gives the
//! same one in parts. When it does, the engine lets go of the file and Sonari brings it. When it
//! does not, or says nothing, the engine goes on, and nobody notices.

use std::path::{Path, PathBuf};

use shell_core::sonari::parts::{LEAST_FILE, referrer};

use super::super::in_parts::{self, Bringing, News, Offer, Post};
use super::*;

/// The engine waits this long for what a site has to say.
const SAYS_IN: Duration = Duration::from_millis(2500);
/// And this long when much of the file may be there already.
const SAYS_AGAIN_IN: Duration = Duration::from_secs(12);
/// How long Sonari waits, as it closes, for its files to be written down.
const LEAVES_IN: Duration = Duration::from_secs(3);

/// A file asked for again, by a page nobody sees.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct Again {
    /// Where it goes, with what is there of it.
    pub path: String,
    /// Its site was seen not to give it in parts: the engine brings it.
    pub whole: bool,
}

/// Where a file goes.
pub(super) enum Place {
    /// Where the engine would put it.
    Suggested,
    /// Where the person said.
    Chosen(String),
    /// Where it was going before.
    Before(Again),
}

/// A file the engine waits with, while its site is asked for it in parts.
pub(super) struct Waiting {
    args: ICoreWebView2DownloadStartingEventArgs,
    deferral: ICoreWebView2Deferral,
    page: u64,
    line: Line,
    path: String,
    /// The person chose the place, a file that is there included.
    over: bool,
    /// Some of it may be there already.
    before: bool,
    private: bool,
    paused: bool,
}

/// A file Sonari brings, and the window that hears of it.
pub(super) struct Own {
    work: Bringing,
    home: AppWakeHandle,
    private: bool,
}

/// Brings what a site said to the windows' thread. Let go unanswered, it did not say.
struct Asked {
    post: Arc<Post>,
    key: u64,
    home: AppWakeHandle,
    private: bool,
    answer: Option<(in_parts::Ask, Offer)>,
}

impl Asked {
    fn says(mut self, ask: in_parts::Ask, offer: Offer) {
        self.answer = Some((ask, offer));
    }
}

impl Drop for Asked {
    fn drop(&mut self) {
        let (ask, offer) = self.answer.take().unwrap_or((in_parts::Ask::default(), Offer::Silent));
        self.post.answered(self.key, ask, offer);
        if let Some(window) = self.post.hearer(self.home, self.private) {
            window.wake();
        }
    }
}

impl Waiting {
    /// The engine lets go of the file: nothing of it comes.
    fn let_go(&self) {
        // SAFETY: The event's own arguments and deferral, on this thread.
        unsafe {
            let op = self.args.DownloadOperation();
            let _ = self.args.SetCancel(true);
            let _ = self.deferral.Complete();
            // Its page may go right after this, and what was only marked would come to its end unseen.
            let _ = op.and_then(|op| op.Cancel());
        }
    }
}

impl Common {
    pub(super) fn next_key(&self) -> u64 {
        let mut n = self.next_download.borrow_mut();
        *n += 1;
        *n
    }

    /// The engine brings file `key`, from its start.
    fn by_engine(&self, key: u64, waiting: &Waiting) {
        let Waiting { args, deferral, page, line, path, before, paused, .. } = waiting;
        if *before {
            in_parts::discard(path);
            line.tell(Note::DownloadState { key, state: DownloadEnd::Kept(false) });
        }
        begin_download(*page, Some(key), args, line, self);
        // SAFETY: The event's own deferral, on this thread.
        let _ = unsafe { deferral.Complete() };
        if *paused {
            let op = self.downloads.borrow().get(&key).cloned();
            // SAFETY: Pauses a download of this thread's pages.
            if op.is_none_or(|op| unsafe { op.Pause() }.is_err()) {
                line.tell(Note::DownloadState { key, state: DownloadEnd::Resumed });
            }
        }
    }

    /// Sonari brings file `key`, which its site gives in parts.
    fn by_parts(&self, key: u64, waiting: &Waiting, ask: in_parts::Ask, mark: Option<shell_core::sonari::parts::Mark>) {
        waiting.let_go();
        self.download_pages.borrow_mut().remove(&key);
        let (home, private, post) = (waiting.line.owner().wake, waiting.private, self.post.clone());
        let start = in_parts::Start { ask, mark, path: PathBuf::from(&waiting.path), over: waiting.over, private };
        waiting.line.tell(Note::DownloadState { key, state: DownloadEnd::Kept(!private) });
        let work = Bringing::start(start, move |news| {
            post.put(key, news);
            if let Some(window) = post.hearer(home, private) {
                window.wake();
            }
        });
        if waiting.paused {
            work.pause();
        }
        self.own.borrow_mut().insert(key, Own { work, home, private });
    }

    /// Whether page `id` is needed for a file its site is being asked for.
    pub(super) fn waits_with(&self, id: u64) -> bool {
        self.waiting.borrow().values().any(|waiting| waiting.page == id)
    }
}

impl Web {
    /// The file `args` tells of comes, by Sonari or by the engine. The list shows it at once.
    pub(super) fn bring(&self, page: u64, args: ICoreWebView2DownloadStartingEventArgs, deferral: ICoreWebView2Deferral, place: Place, line: &Line) {
        let common = &self.common;
        // SAFETY: The event's own arguments and deferral, on this thread.
        let Ok(op) = (unsafe { args.DownloadOperation() }) else {
            // SAFETY: As above.
            let _ = unsafe { deferral.Complete() };
            return;
        };
        let (mut total, whole) = (0i64, matches!(&place, Place::Before(again) if again.whole));
        // SAFETY: As above, and the download it starts.
        let (url, suggested) = unsafe {
            let _ = args.SetHandled(true);
            let _ = op.TotalBytesToReceive(&mut total);
            (read(|out| op.Uri(out)), read(|out| args.ResultFilePath(out)))
        };
        let total = total.max(0) as u64;
        let (over, before) = (matches!(place, Place::Chosen(_)), matches!(place, Place::Before(_)));
        let path = match place {
            // The engine does not know of the files that come here.
            Place::Suggested => in_parts::free_name(Path::new(&suggested)).to_string_lossy().into_owned(),
            Place::Chosen(path) | Place::Before(Again { path, .. }) => path,
        };
        if path != suggested {
            // SAFETY: As above.
            let _ = unsafe { args.SetResultFilePath(&HSTRING::from(path.as_str())) };
        }
        let key = common.next_key();
        common.download_pages.borrow_mut().insert(key, page);
        line.tell(Note::DownloadStarted { key, page, url: url.clone(), path: path.clone(), total: (total > 0).then_some(total) });
        let private = self.private;
        let waiting = Waiting { args, deferral, page, line: line.clone(), path, over, before, private, paused: false };
        // What came in parts goes on so, whatever is set now.
        let wanted = before || line.policy(|set| set.downloads_in_parts);
        let refused = site_key(&url).is_some_and(|site| common.refusing.borrow().contains(&site));
        // An extension's way out to the network is the engine's alone.
        let ours = wanted && !whole && !refused && !common.proxied.get() && total >= LEAST_FILE && in_parts::can_ask(&url);
        let Some(view) = self.view(page).filter(|_| ours) else {
            return common.by_engine(key, &waiting);
        };
        common.waiting.borrow_mut().insert(key, waiting);
        // SAFETY: Reads this thread's page.
        let from = common.senders.borrow_mut().remove(&page).unwrap_or_else(|| read(|out| unsafe { view.Source(out) }));
        let ask = in_parts::Ask {
            agent: agent_of(view),
            referrer: referrer(&from, &url),
            cookies: String::new(),
            url: url.clone(),
            total,
        };
        let within = if before { SAYS_AGAIN_IN } else { SAYS_IN };
        let asked = Asked { post: common.post.clone(), key, home: line.owner().wake, private, answer: None };
        self.cookies(page, &url, move |cookies| {
            // Not started, it is let go, and with it the question.
            let _ = std::thread::Builder::new().name("sonari-offers".into()).spawn(move || {
                let ask = in_parts::Ask { cookies, ..ask };
                let offer = in_parts::offers(&ask, within);
                asked.says(ask, offer);
            });
        });
    }

    /// The files whose sites answered start.
    pub(super) fn start_offered(&self) {
        for (key, ask, offer) in self.common.post.take_offers() {
            // Canceled meanwhile, or gone with the engine.
            let Some(waiting) = self.common.waiting.borrow_mut().remove(&key) else {
                continue;
            };
            match offer {
                Offer::Parts(mark) => self.common.by_parts(key, &waiting, ask, mark),
                // What is there is not thrown away for a network that is down.
                Offer::Silent if waiting.before && in_parts::kept(&waiting.path).is_some() => {
                    waiting.let_go();
                    self.common.download_pages.borrow_mut().remove(&key);
                    let state = DownloadEnd::Interrupted { why: Stopped::Connection, live: false };
                    waiting.line.tell(Note::DownloadState { key, state });
                }
                Offer::Silent | Offer::No => self.common.by_engine(key, &waiting),
            }
        }
    }

    /// What the files Sonari brings say to this window.
    pub(super) fn take_own_news(&self, out: &mut Vec<Note>) {
        let post = self.common.post.clone();
        let hears = |own: &Own| post.hearer(own.home, own.private).is_none_or(|window| window.hwnd() == self.wake.hwnd());
        let news = post.take(|key| self.common.own.borrow().get(&key).is_none_or(hears));
        for (key, news) in news {
            // Canceled, it has nothing to say.
            let Some(work) = self.common.own.borrow().get(&key).map(|own| own.work.clone()) else {
                continue;
            };
            let state = match news {
                News::Came(received) => {
                    out.push(Note::DownloadProgress { key, received });
                    continue;
                }
                News::Paused if work.is_wanted() => continue,
                News::Paused => DownloadEnd::Paused,
                News::Done(path) => {
                    if path != work.path() {
                        out.push(Note::DownloadMoved { key, path });
                    }
                    DownloadEnd::Completed
                }
                News::Stopped(why) => DownloadEnd::Interrupted { why, live: true },
                News::Blocked => DownloadEnd::Interrupted { why: Stopped::Blocked, live: false },
                News::Elsewhere => {
                    self.common.own.borrow_mut().remove(&key);
                    out.push(Note::DownloadElsewhere { key });
                    continue;
                }
            };
            out.push(Note::DownloadState { key, state });
        }
    }

    /// The page at `url` opened tab `id` for what turned out to be a file: its site is told so.
    pub(in super::super) fn sent_by(&self, id: u64, url: &str) {
        self.common.senders.borrow_mut().insert(id, url.to_string());
    }

    /// Whether Sonari brings file `key` itself: it does not go with the engine.
    pub(in super::super) fn brings(&self, key: u64) -> bool {
        self.common.own.borrow().contains_key(&key)
    }

    /// The site of `url` does not keep its word on giving files in parts: the engine brings its
    /// files from now on.
    pub(in super::super) fn leave_to_engine(&self, url: &str) {
        if let Some(site) = site_key(url) {
            self.common.refusing.borrow_mut().insert(site);
        }
    }

    /// Whether an extension may choose the way out to the network. Sonari's own connections would
    /// not take it, and would show the address it hides.
    pub(in super::super) fn set_proxied(&self, on: bool) {
        self.common.proxied.set(on);
    }

    /// Stops file `key` when it is Sonari's, or its site is still being asked. What came of it goes.
    pub(super) fn cancel_own(&self, key: u64) {
        let waiting = self.common.waiting.borrow_mut().remove(&key);
        if let Some(waiting) = waiting {
            waiting.let_go();
            self.common.download_pages.borrow_mut().remove(&key);
            if waiting.before {
                in_parts::discard(&waiting.path);
            }
        }
        let own = self.common.own.borrow_mut().remove(&key);
        if let Some(own) = own {
            own.work.cancel();
        }
    }

    /// Has file `key` rest or go on, when it is not the engine's. False when it is.
    pub(super) fn rest_own(&self, key: u64, rest: bool) -> bool {
        if let Some(waiting) = self.common.waiting.borrow_mut().get_mut(&key) {
            waiting.paused = rest;
            return true;
        }
        let work = self.common.own.borrow().get(&key).map(|own| own.work.clone());
        if let Some(work) = &work {
            if rest { work.pause() } else { work.resume() }
        }
        work.is_some()
    }

    /// The engine is gone, and with it the files it waited with.
    pub(super) fn lose_waiting(&self) {
        self.common.waiting.borrow_mut().retain(|_, waiting| waiting.private != self.private);
    }

    /// The last window like this one closes: its files stop, to go on another day. A private
    /// window's leave nothing.
    pub(in super::super) fn files_rest(&self) {
        let like = |private: bool| private == self.private;
        let waiting: Vec<Waiting> = self.common.waiting.borrow_mut().extract_if(|_, w| like(w.private)).map(|(_, w)| w).collect();
        for waiting in waiting {
            waiting.let_go();
        }
        let works: Vec<Bringing> = self.common.own.borrow_mut().extract_if(|_, own| like(own.private)).map(|(_, own)| own.work).collect();
        for work in &works {
            if self.private { work.cancel() } else { work.leave() }
        }
        let until = Instant::now() + LEAVES_IN;
        for work in works {
            work.rests(until);
        }
    }
}

/// What the engine says it is to the sites page `view` asks.
fn agent_of(view: &ICoreWebView2) -> String {
    // SAFETY: Reads the settings of this thread's page.
    unsafe {
        let settings = view.Settings().and_then(|settings| settings.cast::<ICoreWebView2Settings2>());
        settings.map(|settings| read(|out| settings.UserAgent(out))).unwrap_or_default()
    }
}
