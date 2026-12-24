//! Whether a site may put files on this PC: asked in the middle of the page before its first one, as
//! Safari does, and kept for the site once it is always allowed.

use std::time::{Duration, Instant};

use shell_core::sonari::settings::{Permission, PermissionKind, site_key};

use super::SonariApp;
use super::dialog::{Answer, Ask, AskKind};
use super::web::{MenuTarget, PageMenuItem};
use crate::app_window::MakoAppWindow;

/// How long after a no the same site's files are refused with nothing asked: a page that starts
/// them in a loop would never let go of the person.
const NO_LASTS: Duration = Duration::from_millis(1500);

/// The icon's side over the question, in DIPs.
const ICON: f32 = 64.0;

/// What sent a tab to an address it has not shown yet. Files that come in place of a page are asked
/// about by whoever wanted them, not by the page that happens to be there.
pub(super) enum Sender {
    /// The person typed it, or chose it in Sonari.
    Person(String),
    /// The page at this address, in this tab, opened it in a tab of its own.
    Page { url: String, tab: u64 },
}

impl Sender {
    fn url(&self) -> &str {
        match self {
            Self::Person(url) | Self::Page { url, .. } => url,
        }
    }
}

/// A file about to come: the engine's question, the tab it is for, the page there and its address.
pub(super) struct Coming {
    pub request: u64,
    pub tab: u64,
    pub page: String,
    pub file: String,
}

/// The address whose site is asked about: who sent the tab there, else the page in it, else where
/// the file is. `None` when no website is behind it (a page of this PC's).
fn who_asks<'a>(sender: Option<&'a str>, page: &'a str, file: &'a str) -> Option<&'a str> {
    sender.into_iter().chain([page, file]).find(|url| site_key(url).is_some())
}

/// What the page's menu `items` save at `target`: the engine's number for each such command, and
/// the address of the file it brings.
pub(super) fn savable(items: &[PageMenuItem], target: &MenuTarget) -> Vec<(i32, String)> {
    let mut found = Vec::new();
    for item in items {
        let file = match item.name.as_str() {
            "saveLinkAs" => target.link.clone(),
            "saveImageAs" | "saveMediaAs" => target.source.clone(),
            "saveAs" => Some(target.page.clone()),
            _ => None,
        };
        found.extend(file.map(|file| (item.command, file)));
        found.extend(savable(&item.children, target));
    }
    found
}

impl SonariApp {
    /// A file is about to come to a tab, and waits to be let.
    pub(super) fn may_download(&mut self, window: &mut MakoAppWindow, coming: Coming) {
        let Coming { request, tab, page, file } = coming;
        // One tried again from the list, or saved from the page's menu: asked for by the person.
        let chosen = self.saving.take_if(|(id, url)| *id == tab && *url == file).is_some();
        if chosen || self.retries.contains_key(&tab) {
            return self.web.answer(request, Answer::Allow);
        }
        let sender = self.senders.get(&tab);
        let over = match sender {
            // Nobody sees the empty tab behind the page that opened it: that page asks.
            Some(Sender::Page { tab: from, .. }) if self.tabs.active_id() != Some(tab) && self.tabs.get(*from).is_some() => *from,
            _ => tab,
        };
        let empty = matches!(sender, Some(Sender::Page { .. }));
        if let Some(Sender::Page { url, .. }) = sender {
            self.web.sent_by(tab, url);
        }
        let url = who_asks(sender.map(Sender::url), &page, &file).map(str::to_string);
        if empty {
            self.empty_tabs.insert(tab);
        }
        let Some(url) = url else {
            return self.web.answer(request, Answer::Allow);
        };
        let origin = site_key(&url).unwrap_or_default();
        let rule = if self.private_downloads.contains(&origin) {
            Permission::Allow
        } else {
            self.settings().permission_for(&url, PermissionKind::Downloads)
        };
        if rule != Permission::Allow {
            self.permission_seen(over, PermissionKind::Downloads);
        }
        let again = self.refused.as_ref().is_some_and(|(site, at)| *site == origin && at.elapsed() < NO_LASTS);
        match rule {
            Permission::Allow => self.web.answer(request, Answer::Allow),
            Permission::Ask if !again && self.tabs.get(over).is_some() => {
                if self.own_icon.is_none() {
                    self.own_icon = std::env::current_exe().ok().map(|exe| exe.to_string_lossy().into_owned());
                }
                self.file_icons.ask(self.own_icon.clone(), (ICON * self.scale).round() as u32);
                self.ask(window, Ask { request, tab: over, url, origin, kind: AskKind::Files, message: String::new() });
            }
            Permission::Ask => self.refuse_file(window, request),
            Permission::Deny => {
                self.refuse_file(window, request);
                self.say(self.strings().downloads_blocked);
            }
        }
    }

    /// The question about a site's files was answered. Always is kept for the site; only this time
    /// lets the files that are waiting come, and no refuses them. The same site's others were behind
    /// this one: they go the same way, not one question each.
    pub(super) fn downloads_answered(&mut self, window: &mut MakoAppWindow, ask: &Ask, answer: &Answer) {
        let same = |other: &Ask| other.origin == ask.origin && other.kind == AskKind::Files;
        let mut requests = vec![ask.request];
        requests.extend(self.sheets.iter().filter(|sheet| same(&sheet.ask)).map(|sheet| sheet.ask.request));
        self.sheets.retain(|sheet| !same(&sheet.ask));
        if matches!(answer, Answer::Allow | Answer::Once) {
            if *answer == Answer::Allow {
                if self.private {
                    self.private_downloads.insert(ask.origin.clone());
                }
                self.keep_permission(window, ask.tab, &ask.url, PermissionKind::Downloads, Permission::Allow);
            }
            for request in requests {
                self.web.answer(request, Answer::Allow);
            }
        } else {
            self.refused = Some((ask.origin.clone(), Instant::now()));
            for request in requests {
                self.refuse_file(window, request);
            }
        }
    }

    /// The file `request` is about does not come, and a tab opened for it alone goes.
    fn refuse_file(&mut self, window: &mut MakoAppWindow, request: u64) {
        let tab = self.web.asking(request);
        self.web.answer(request, Answer::Cancel);
        if let Some(tab) = tab {
            self.close_empty(window, tab);
        }
    }

    /// A tab that a page opened only for a file, and that shows nothing, closes once the file comes
    /// or is refused.
    pub(super) fn close_empty(&mut self, window: &mut MakoAppWindow, tab: u64) {
        if self.empty_tabs.remove(&tab) && self.tabs.len() > 1 && self.tabs.get(tab).is_some() {
            self.close_tab(window, tab);
        }
    }

    /// Tab `id` is closing: the questions over it are answered no, and so go those over another tab
    /// about a file that was coming to it.
    pub(super) fn forget_sheets(&mut self, id: u64) {
        self.senders.remove(&id);
        self.empty_tabs.remove(&id);
        let web = &self.web;
        self.sheets.retain(|sheet| {
            let here = sheet.ask.tab == id;
            if here && sheet.ask.kind == AskKind::Files {
                web.answer(sheet.ask.request, Answer::Cancel);
            }
            !here && (sheet.ask.kind != AskKind::Files || web.asking(sheet.ask.request).is_some())
        });
        self.list_dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::super::web::TargetKind;
    use super::*;

    #[test]
    fn the_site_asked_about_is_the_one_that_wanted_the_file() {
        let (page, file) = ("https://github.com/a/b/releases", "https://objects.cdn.net/b.zip");
        assert_eq!(who_asks(None, page, file), Some(page), "a link in a page");
        assert_eq!(who_asks(Some("https://b.org/b.zip"), page, "https://b.org/b.zip"), Some("https://b.org/b.zip"), "typed over another page");
        assert_eq!(who_asks(Some(page), "about:blank", file), Some(page), "opened by a page in a tab of its own");
        assert_eq!(who_asks(None, "about:blank", file), Some(file), "nobody known: where it comes from");
        assert_eq!(who_asks(None, page, "blob:https://github.com/1"), Some(page), "made by the page itself");
        assert_eq!(who_asks(None, "file:///C:/a.html", "data:text/plain,a"), None, "a page of this PC's");
    }

    #[test]
    fn what_a_menu_saves_is_known_by_its_command() {
        let item = |name: &str, command: i32, children: Vec<PageMenuItem>| PageMenuItem {
            name: name.into(),
            label: String::new(),
            command,
            enabled: true,
            checked: false,
            separator: false,
            shortcut: String::new(),
            children,
        };
        let items = [item("copy", 1, vec![]), item("other", 2, vec![item("saveLinkAs", 3, vec![])]), item("saveImageAs", 4, vec![]), item("saveAs", 5, vec![])];
        let target = MenuTarget {
            kind: TargetKind::Image,
            link: Some("https://a.com/b.zip".into()),
            source: None,
            page: "https://a.com/".into(),
            ..MenuTarget::default()
        };
        assert_eq!(savable(&items, &target), [(3, "https://a.com/b.zip".into()), (5, "https://a.com/".into())]);
    }
}
