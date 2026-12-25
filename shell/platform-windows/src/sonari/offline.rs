//! The Reading List's articles kept whole, to be read when the page itself cannot come. A page nobody
//! sees loads each of them once, one after another, and the engine writes it in a file of its own.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use shell_core::sonari::library::page_key;
use shell_core::sonari::links::file_address;
use shell_core::sonari::profiles;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    BasicAuthenticationRequestedEventHandler, ClientCertificateRequestedEventHandler, DownloadStartingEventHandler,
    LaunchingExternalUriSchemeEventHandler, NavigationCompletedEventHandler, NewWindowRequestedEventHandler, PermissionRequestedEventHandler,
};
use windows_core_wv::{HSTRING, Interface};

use super::web::{ask_devtools, read_bool};
use super::{SonariApp, tab_groups};

/// How long an article may take to come.
const MOST: Duration = Duration::from_secs(40);
/// The longest one kept, in bytes.
const LONGEST: usize = 64 << 20;
const ENDS: &str = ".mhtml";

/// What the windows know together of the copies being made.
#[derive(Default)]
pub(super) struct Copies {
    /// Those asked for since Sonari opened: one that could not be made is not tried over and over.
    tried: RefCell<HashSet<PathBuf>>,
    /// When the one being made was asked for.
    since: Cell<Option<Instant>>,
}

/// A tab that shows a copy in the place of its page, or is on its way to it or from it.
#[derive(Debug)]
pub(super) struct Shown {
    /// The page's own address.
    url: String,
    at: At,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum At {
    /// The page did not come, and its copy was asked for.
    Coming,
    Copy,
    /// Back from the copy, at the page that did not come: it is on the way to the one before.
    Back,
}

/// The file the page at `url` is kept in: the same for every address of it.
fn name_of(url: &str) -> String {
    // FNV-1a: only a name, that stays the same between versions.
    let hash = page_key(url).bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
    format!("{hash:016x}{ENDS}")
}

/// Where the articles of `profile` are, beside the pages' own data.
fn home(profile: &str) -> PathBuf {
    let name = if profile == profiles::FIRST { "first" } else { profile };
    super::web::data_folder().with_file_name("SonariReading").join(name)
}

/// Deletes the articles that were kept of a deleted profile.
pub(super) fn forget_profile(id: &str) {
    if id != profiles::FIRST && profiles::is_id(id) {
        let _ = std::fs::remove_dir_all(home(id));
    }
}

/// Deletes the copies in `home` but those in `keep`.
fn clean(home: &Path, keep: &HashSet<String>) {
    for file in std::fs::read_dir(home).into_iter().flatten().flatten() {
        let ours = file.file_name().to_str().is_some_and(|name| name.ends_with(ENDS) && !keep.contains(name));
        if ours {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

/// Whether a page that ended with this `COREWEBVIEW2_WEB_ERROR_STATUS` could not come, whatever the
/// engine makes of it (a server that refuses is of no kind it names). One whose certificate is wrong
/// did answer; one given up for another, or for a download, was not waited for.
pub(super) fn did_not_come(status: i32) -> bool {
    !matches!(status, 1..=5 | 9 | 14)
}

/// The file of the engine's `url`, when it is a copy's.
fn copy_in(url: &str) -> Option<&str> {
    let path = url.strip_prefix("file:")?.split(['#', '?']).next()?;
    let (folder, name) = path.rsplit_once('/')?;
    (folder.contains("/SonariReading/") && name.ends_with(ENDS)).then_some(name)
}

/// The entry of the engine's history before the last page that is not a copy's: `answer` is that of
/// `Page.getNavigationHistory` with a copy shown, which came after the page that did not.
pub(super) fn before_copy(answer: &str) -> Option<i64> {
    let json: serde_json::Value = serde_json::from_str(answer).ok()?;
    let now = usize::try_from(json.get("currentIndex")?.as_u64()?).ok()?;
    json.get("entries")?.get(now.checked_sub(2)?)?.get("id")?.as_i64()
}

/// Writes what `view` shows at `path`, whole. `done` is told whether there was anything to write.
pub(super) fn write_page(view: &ICoreWebView2, path: PathBuf, done: impl FnOnce(bool) + 'static) {
    ask_devtools(view, "Page.captureSnapshot", r#"{"format":"mhtml"}"#, move |answer| {
        let kept = !answer.is_empty() && answer.len() <= LONGEST;
        if kept {
            // An article with its pictures is some megabytes: the window does not wait for the disk.
            std::thread::spawn(move || {
                let json = serde_json::from_str::<serde_json::Value>(&answer).ok();
                if let Some(data) = json.as_ref().and_then(|json| json.get("data")?.as_str())
                    && let Some(folder) = path.parent()
                    && std::fs::create_dir_all(folder).is_ok()
                {
                    super::write_atomically(&path, data);
                }
            });
        }
        done(kept);
    });
}

/// Has every picture of a page come, those further down too, for six seconds at most.
const WHOLE: &str = "(async()=>{const all=[...document.images];for(const i of all)i.loading='eager';\
    await Promise.race([new Promise(r=>setTimeout(r,6000)),Promise.all(all.map(i=>i.decode().catch(()=>{})))])})()";

/// Loads `url` in `view`, which nobody sees and which asks nobody anything, then `then` with whether it
/// came.
pub(super) fn load(view: &ICoreWebView2, url: &str, then: impl FnOnce(&ICoreWebView2, bool) + 'static) -> windows_core_wv::Result<()> {
    let mut token = 0i64;
    // SAFETY: This thread's page, just made: what it may do is set before it goes anywhere.
    unsafe {
        view.Settings()?.SetAreDefaultScriptDialogsEnabled(false)?;
        view.cast::<ICoreWebView2_8>()?.SetIsMuted(true)?;
        let denies = PermissionRequestedEventHandler::create(Box::new(|_, args| args.map_or(Ok(()), |args| args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY))));
        view.add_PermissionRequested(&denies, &mut token)?;
        let opens_none = NewWindowRequestedEventHandler::create(Box::new(|_, args| args.map_or(Ok(()), |args| args.SetHandled(true))));
        view.add_NewWindowRequested(&opens_none, &mut token)?;
        let takes_none = DownloadStartingEventHandler::create(Box::new(|_, args| {
            args.map_or(Ok(()), |args| args.SetHandled(true).and_then(|()| args.SetCancel(true)))
        }));
        view.cast::<ICoreWebView2_4>()?.add_DownloadStarting(&takes_none, &mut token)?;
        let shows_none = ClientCertificateRequestedEventHandler::create(Box::new(|_, args| {
            args.map_or(Ok(()), |args| args.SetHandled(true).and_then(|()| args.SetCancel(true)))
        }));
        view.cast::<ICoreWebView2_5>()?.add_ClientCertificateRequested(&shows_none, &mut token)?;
        let signs_in_nowhere = BasicAuthenticationRequestedEventHandler::create(Box::new(|_, args| args.map_or(Ok(()), |args| args.SetCancel(true))));
        view.cast::<ICoreWebView2_10>()?.add_BasicAuthenticationRequested(&signs_in_nowhere, &mut token)?;
        let starts_none = LaunchingExternalUriSchemeEventHandler::create(Box::new(|_, args| args.map_or(Ok(()), |args| args.SetCancel(true))));
        view.cast::<ICoreWebView2_18>()?.add_LaunchingExternalUriScheme(&starts_none, &mut token)?;

        let mut then = Some(then);
        let came = NavigationCompletedEventHandler::create(Box::new(move |view, args| {
            let ok = args.is_some_and(|args| read_bool(|out| args.IsSuccess(out)));
            let (Some(view), Some(then)) = (view, then.take()) else {
                return Ok(());
            };
            if ok {
                let all = serde_json::json!({ "expression": WHOLE, "awaitPromise": true }).to_string();
                let page = view.clone();
                ask_devtools(&view, "Runtime.evaluate", &all, move |_| then(&page, true));
            } else {
                then(&view, false);
            }
            Ok(())
        }));
        view.add_NavigationCompleted(&came, &mut token)?;
        view.Navigate(&HSTRING::from(url))
    }
}

impl SonariApp {
    /// Where the articles of the Reading List this window shows are.
    fn articles_home(&self) -> PathBuf {
        let own = !self.private && self.borrowed.is_none();
        home(if own { &self.profile } else { profiles::FIRST })
    }

    /// Makes the next copy that is wanted, or deletes those that no longer are, once either changed.
    pub(super) fn keep_articles(&mut self) {
        if !self.articles_due || self.private || self.is_settings() || self.is_app() {
            return;
        }
        let home = self.articles_home();
        let listed: Vec<(String, String)> = match self.settings().offline_reading {
            true => self.library.reading_list.iter().map(|item| (item.url.clone(), name_of(&item.url))).collect(),
            false => Vec::new(),
        };
        let shared = self.shared.clone();
        let copies = &shared.copies;
        if let Some(since) = copies.since.get() {
            if since.elapsed() < MOST {
                return;
            }
            self.web.close_copied();
            copies.since.set(None);
        }
        let keep: HashSet<String> = listed.iter().map(|(_, name)| name.clone()).collect();
        clean(&home, &keep);
        copies.tried.borrow_mut().retain(|path| path.parent() != Some(&home) || path.file_name().and_then(|name| name.to_str()).is_some_and(|name| keep.contains(name)));
        // Nothing starts the engine for this: with no page open it waits for one.
        if !listed.is_empty() && !self.web.has_pages() {
            return;
        }
        let next = listed.into_iter().find(|(url, name)| {
            let path = home.join(name);
            url.starts_with("http") && !path.exists() && copies.tried.borrow_mut().insert(path)
        });
        let Some((url, name)) = next else {
            self.articles_due = false;
            return;
        };
        copies.since.set(Some(Instant::now()));
        tab_groups::wake_in(MOST + Duration::from_millis(100), self.web.wakes());
        // As it is read now, when it is open: it may be one that only who signed in has.
        let key = page_key(&url);
        let open = self.tabs.all().iter().find(|tab| {
            !tab.loading && page_key(&tab.url) == key && self.web.has_page(tab.id) && !self.errors.contains_key(&tab.id) && !self.shows_copy(tab.id)
        });
        self.web.keep_copy(open.map(|tab| tab.id), &url, home.join(name));
    }

    /// A copy was made, or could not be.
    pub(super) fn article_kept(&mut self) {
        self.web.close_copied();
        self.shared.copies.since.set(None);
        self.articles_due = true;
        self.keep_articles();
    }

    /// The page at `url` came: when it is an article there is no copy of yet, one is made.
    pub(super) fn article_came(&mut self, id: u64) {
        self.copy_left(id);
        if self.private || !self.settings().offline_reading || self.shows_copy(id) {
            return;
        }
        if let Some(url) = self.tabs.get(id).map(|tab| tab.url.clone()).filter(|url| self.library.in_reading_list(url)) {
            let path = self.articles_home().join(name_of(&url));
            if !path.exists() {
                self.shared.copies.tried.borrow_mut().remove(&path);
                self.articles_due = true;
            }
        }
    }

    /// Tab `id` shows the copy of the page that did not come. Whether there is one.
    pub(super) fn show_copy(&mut self, id: u64) -> bool {
        match self.copies_shown.remove(&id).map(|shown| shown.at) {
            // Going back from the copy goes past the page that does not come.
            Some(At::Back) if self.tabs.get(id).is_some_and(|tab| tab.can_back) => {
                self.web.back(id);
                return true;
            }
            None | Some(At::Back) => {}
            // The copy itself did not open.
            Some(At::Coming | At::Copy) => return false,
        }
        let Some(url) = self.tabs.get(id).map(|tab| tab.url.clone()) else {
            return false;
        };
        let path = self.articles_home().join(name_of(&url));
        if !path.exists() {
            return false;
        }
        self.web.navigate(id, &file_address(&path.to_string_lossy()));
        self.copies_shown.insert(id, Shown { url, at: At::Coming });
        if self.tabs.active_id() == Some(id) {
            self.say(self.strings().offline_shown);
        }
        true
    }

    /// The address tab `id` has when the engine says that it is at `url`: a copy goes by its page's,
    /// however it was come to.
    pub(super) fn own_address(&mut self, id: u64, url: String) -> String {
        let before = self.copies_shown.remove(&id);
        let Some(name) = copy_in(&url) else {
            if let Some(shown) = before.filter(|shown| page_key(&shown.url) == page_key(&url)) {
                let at = if shown.at == At::Copy { At::Back } else { shown.at };
                self.copies_shown.insert(id, Shown { at, ..shown });
            }
            return url;
        };
        let listed = self.library.reading_list.iter().map(|item| &item.url).find(|url| name_of(url) == name).cloned();
        let Some(page) = listed.or_else(|| before.map(|shown| shown.url).filter(|url| name_of(url) == name)) else {
            return url;
        };
        self.copies_shown.insert(id, Shown { url: page.clone(), at: At::Copy });
        page
    }

    /// Tab `id` got where it was going.
    fn copy_left(&mut self, id: u64) {
        if self.copies_shown.get(&id).is_some_and(|shown| shown.at != At::Copy) {
            self.copies_shown.remove(&id);
        }
    }

    pub(super) fn shows_copy(&self, id: u64) -> bool {
        self.copies_shown.get(&id).is_some_and(|shown| shown.at == At::Copy)
    }

    /// Tab `id` asks for its page again instead of the copy it shows. Whether it shows one.
    pub(super) fn ask_page_again(&mut self, id: u64) -> bool {
        let Some(shown) = self.copies_shown.remove(&id).filter(|shown| shown.at == At::Copy) else {
            return false;
        };
        self.web.navigate(id, &shown.url);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_has_one_file_whatever_its_address_ends_in() {
        let name = name_of("https://a.com/post");
        assert_eq!(name, name_of("https://a.com/post/#part"));
        assert_ne!(name, name_of("https://a.com/other"));
        assert!(name.len() == 16 + ENDS.len() && name.is_ascii());
    }

    #[test]
    fn a_copy_is_known_by_its_name_and_nothing_else_is() {
        let path = Path::new(r"C:\Users\João #1\AppData\Local\MakoShell\SonariReading\first").join(name_of("https://a.com/"));
        let url = file_address(&path.to_string_lossy());
        assert_eq!(copy_in(&url), Some(name_of("https://a.com/").as_str()));
        assert!(copy_in(&format!("{url}#top")).is_some());
        for other in ["https://a.com/SonariReading/first/0.mhtml", "file:///C:/a.mhtml", "file:///C:/SonariReading/first/a.html"] {
            assert_eq!(copy_in(other), None, "{other}");
        }
    }

    #[test]
    fn a_copy_is_for_a_page_that_could_not_come() {
        assert!([0, 6, 7, 11, 12, 13].into_iter().all(did_not_come));
        assert!(![1, 5, 9, 14].into_iter().any(did_not_come));
    }

    #[test]
    fn back_from_a_copy_skips_the_page_that_did_not_come() {
        let said = r#"{"currentIndex":2,"entries":[{"id":4,"url":"https://a.com/"},{"id":7,"url":"https://b.com/"},{"id":9,"url":"file:///C:/x.mhtml"}]}"#;
        assert_eq!(before_copy(said), Some(4));
        assert_eq!(before_copy(r#"{"currentIndex":1,"entries":[{"id":4},{"id":7}]}"#), None);
        assert_eq!(before_copy(""), None);
    }

    #[test]
    fn only_copies_nobody_wants_are_deleted() {
        let dir = std::env::temp_dir().join(format!("mako-reading-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (kept, gone) = (name_of("https://a.com/"), name_of("https://b.com/"));
        for name in [kept.as_str(), gone.as_str(), "notes.txt"] {
            std::fs::write(dir.join(name), "x").unwrap();
        }
        clean(&dir, &HashSet::from([kept.clone()]));
        assert!(dir.join(&kept).exists() && dir.join("notes.txt").exists() && !dir.join(&gone).exists());
        clean(&dir, &HashSet::new());
        assert!(!dir.join(&kept).exists() && dir.join("notes.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
