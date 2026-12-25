//! What the window does for the files that come: what the engine says of each, what its buttons and
//! its menu do, and telling the other windows, so that every one shows the same files as they are.
//!
//! The engine tells how a file goes to the window its page is in. That window says it on
//! ([`FileNews`]); any window can pause, go on with or cancel any file, since what the engine has of
//! it is shared by all of them. A file Sonari brings itself, in parts, is told of the same way.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use shell_core::i18n::sonari_strings_in;
use shell_core::sonari::downloads::{Download, DownloadState, Stopped};
use shell_ports::FilesystemPort;
use shell_ui::AnchorPlacement;

use super::dialog::{Answer, Ask, AskKind};
use super::downloads_view::{self, DownloadHit, Part, main_part};
use super::together::Order;
use super::web::{Again, DownloadEnd};
use super::{Command, Damage, SonariApp, Surface, downloads_page, in_parts, is_safe_file, menus, now_secs, opener};
use crate::app_window::{MakoAppWindow, WinModifiers, vk};

/// What a window tells the others like it of the files in its list.
pub(super) enum FileNews {
    /// How a file is now, with the engine's number for it while it has it.
    Is { key: Option<u64>, item: Download },
    /// Taken off the list.
    Gone(Download),
}

/// The engine's own ways to say that a page's address became a file: it stopped loading it.
const TURNED_TO_FILE: [i32; 2] = [9, 14];

/// What is drawn again as a file gets further, with `shown` under the chrome: the ring on the
/// toolbar, and the page of all the files when that is what is looked at.
fn got_further(shown: Surface) -> Damage {
    if shown == Surface::Downloads { Damage::Redraw } else { Damage::Chrome }
}

impl SonariApp {
    pub(super) fn downloads_geom(&self) -> Option<downloads_view::PopoverGeom> {
        let button = self.layout.downloads.filter(|_| self.downloads_open)?;
        Some(downloads_view::geometry(button, self.layout.width, self.scale, &self.library.downloads.items))
    }

    fn engine_key(&self, id: u64) -> Option<u64> {
        self.download_keys.iter().find(|(_, v)| **v == id).map(|(k, _)| *k)
    }

    // ----- What the engine says -----

    pub(super) fn download_started(&mut self, window: &mut MakoAppWindow, key: u64, page: u64, url: &str, path: &str, total: Option<u64>) {
        let id = match self.retries.remove(&page) {
            Some(id) => {
                let before = self.library.downloads.get(id).cloned();
                self.library.downloads.comes_again(id, url, path, total, now_secs());
                // Kept until its file is in, with the pages closed while theirs came.
                self.web.close(page);
                match before {
                    Some(before) => self.tell_files(window, vec![FileNews::Gone(before)]),
                    // Taken off the list while it was asked for.
                    None => return self.web.cancel_download(key),
                }
                id
            }
            None => self.library.downloads.start(url, path, total, now_secs()),
        };
        self.download_keys.insert(key, id);
        self.file_changed(window, id);
        self.close_empty(window, page);
    }

    pub(super) fn download_progress(&mut self, window: &MakoAppWindow, key: u64, received: u64) {
        let now = self.clock.elapsed().as_secs_f64();
        let Some(&id) = self.download_keys.get(&key) else {
            return;
        };
        if let Some(item) = self.library.downloads.get_mut(id) {
            item.sample(received, now);
        }
        self.tell_file(window, id);
        self.list_dirty |= self.downloads_open;
        self.download_came();
        self.damage.mark(got_further(self.surface()));
    }

    pub(super) fn download_changed(&mut self, window: &mut MakoAppWindow, key: u64, state: DownloadEnd) {
        let Some(&id) = self.download_keys.get(&key) else {
            // Canceled here: the page kept for it may go.
            return self.web.settle_parked();
        };
        let kept = self.prefs.settings.downloads_kept;
        let now = now_secs();
        let before = self.library.downloads.get(id).cloned();
        let list = &mut self.library.downloads;
        let over = match state {
            DownloadEnd::Completed => {
                list.finish(id, DownloadState::Completed, now, kept);
                true
            }
            DownloadEnd::Canceled => {
                list.finish(id, DownloadState::Canceled, now, kept);
                true
            }
            DownloadEnd::Interrupted { why, live } => {
                list.interrupt(id, why, live, now);
                !live
            }
            DownloadEnd::Paused => {
                list.pause(id);
                false
            }
            DownloadEnd::Resumed => {
                list.resume(id);
                false
            }
            DownloadEnd::Kept(kept) => {
                list.keep(id, kept);
                // The page that brought it, if it is closed, was kept for the answer.
                self.web.settle_parked();
                false
            }
        };
        if over {
            self.download_keys.remove(&key);
            self.web.forget_download(key);
        }
        let Some(before) = before else {
            return;
        };
        if state == DownloadEnd::Completed {
            self.fresh_tried.remove(&before.path);
            if self.prefs.settings.downloads_show_done && self.surface() != Surface::Downloads && !self.library.downloads.is_empty() {
                self.downloads_open = true;
                self.rest_pointer();
            }
            if before.open_done || (self.prefs.settings.open_safe_downloads && is_safe_file(&before.path)) {
                opener::open(&before.path);
            }
        }
        if self.library.downloads.get(id).is_none() {
            // The settings keep no file that is in.
            self.tell_files(window, vec![FileNews::Gone(before)]);
        }
        self.file_changed(window, id);
    }

    /// File `key` is in under another name than it had as it came.
    pub(super) fn download_moved(&mut self, window: &MakoAppWindow, key: u64, path: &str) {
        if let Some(&id) = self.download_keys.get(&key)
            && let Some(before) = self.library.downloads.get(id).cloned()
        {
            self.library.downloads.moved(id, path);
            self.tell_files(window, vec![FileNews::Gone(before)]);
            self.file_changed(window, id);
        }
    }

    /// The site of file `key` gives it in parts no longer. Its address or its cookies may only be
    /// old: once, new ones are asked for, to go on from where it is. After that the engine brings
    /// it, from its start.
    pub(super) fn download_elsewhere(&mut self, window: &mut MakoAppWindow, key: u64) {
        let Some(item) = self.download_keys.remove(&key).and_then(|id| self.library.downloads.get(id)).cloned() else {
            return;
        };
        let fresh = item.kept && item.received > 0 && self.fresh_tried.insert(item.path.clone());
        if !fresh {
            self.web.leave_to_engine(&item.url);
        }
        self.ask_for(window, &item, Some(Again { path: item.path.clone(), whole: !fresh }));
    }

    /// The page nobody sees that asked for a file again finished loading. True when it was one.
    pub(super) fn retry_finished(&mut self, window: &mut MakoAppWindow, page: u64, ok: bool, status: i32) -> bool {
        if !self.retries.contains_key(&page) {
            return false;
        }
        if ok {
            // A page came in the file's place.
            self.retry_failed(window, page, Stopped::Refused);
        } else if !TURNED_TO_FILE.contains(&status) {
            self.retry_failed(window, page, Stopped::Connection);
        }
        true
    }

    /// The file `page` was to bring does not come.
    pub(super) fn retry_failed(&mut self, window: &mut MakoAppWindow, page: u64, why: Stopped) {
        if let Some(id) = self.retries.remove(&page) {
            self.web.close(page);
            self.library.downloads.interrupt(id, why, false, now_secs());
            self.file_changed(window, id);
        }
    }

    /// The window goes, and with it the pages that ask for files again and got none yet.
    pub(super) fn retries_end(&mut self, window: &mut MakoAppWindow) {
        let pages: Vec<u64> = self.retries.keys().copied().collect();
        for page in pages {
            self.retry_failed(window, page, Stopped::Closed);
        }
    }

    /// The engine is gone, and with it what it had of the files coming.
    pub(super) fn files_lost(&mut self) {
        self.retries.clear();
        // Those Sonari brings itself do not go with it.
        let (ours, lost): (HashMap<u64, u64>, _) = std::mem::take(&mut self.download_keys).into_iter().partition(|(key, _)| self.web.brings(*key));
        self.download_keys = ours;
        for key in lost.into_keys() {
            self.web.forget_download(key);
        }
        let coming = self.library.downloads.items.iter().filter(|d| d.live && self.engine_key(d.id).is_none());
        let coming: Vec<u64> = coming.map(|d| d.id).collect();
        for id in coming {
            self.library.downloads.interrupt(id, Stopped::Unknown, false, now_secs());
        }
        self.library_dirty = true;
        self.list_dirty |= self.downloads_open;
    }

    // ----- Every window's list -----

    /// Something of file `id` changed here: it is written, drawn, and the other windows are told.
    fn file_changed(&mut self, window: &MakoAppWindow, id: u64) {
        self.tell_file(window, id);
        self.touch_library();
        self.list_dirty |= self.downloads_open;
        self.relayout();
        self.mark_chrome();
    }

    fn tell_file(&self, window: &MakoAppWindow, id: u64) {
        if let Some(item) = self.library.downloads.get(id) {
            self.tell_files(window, vec![FileNews::Is { key: self.engine_key(id), item: item.clone() }]);
        }
    }

    fn tell_files(&self, window: &MakoAppWindow, news: Vec<FileNews>) {
        if self.shared.has_others(window.hwnd(), &self.kin()) {
            self.shared.order(Order::Files { from: window.hwnd(), kin: self.kin(), news });
        }
    }

    /// The files the engine has, for a window that just opened.
    pub(super) fn coming_files(&self) -> Vec<FileNews> {
        let coming = self.library.downloads.items.iter().filter(|d| d.live);
        coming.map(|d| FileNews::Is { key: self.engine_key(d.id), item: d.clone() }).collect()
    }

    /// What another window said of its files.
    pub(super) fn hear_files(&mut self, news: &[FileNews]) {
        let empty = self.library.downloads.is_empty();
        for news in news {
            match news {
                FileNews::Is { key, item } => {
                    let live = item.live;
                    let id = self.library.downloads.adopt(item.clone());
                    self.download_keys.retain(|_, line| *line != id);
                    if let Some(key) = key.filter(|_| live) {
                        self.download_keys.insert(key, id);
                    }
                }
                FileNews::Gone(item) => {
                    if let Some(id) = self.library.downloads.items.iter().find(|d| d.same_as(item)).map(|d| d.id) {
                        self.download_keys.retain(|_, line| *line != id);
                        self.library.downloads.remove(id);
                    }
                }
            }
        }
        self.library_dirty = true;
        self.list_dirty |= self.downloads_open;
        // One canceled there may be what a closed page is kept for here.
        self.web.settle_parked();
        if empty != self.library.downloads.is_empty() || self.surface() == Surface::Downloads {
            self.relayout();
        }
        self.mark_chrome();
    }

    /// Notes which files are no longer where they were put, for the list about to be seen.
    pub(super) fn look_for_downloads(&mut self) {
        // A folder of the network that does not answer would hold the window up.
        self.library.downloads.look_for_files(|path| opener::is_far(Path::new(path)) || Path::new(path).exists());
        self.list_dirty |= self.downloads_open;
    }

    // ----- The popover -----

    pub(super) fn toggle_downloads(&mut self, window: &mut MakoAppWindow) {
        self.downloads_open = !self.downloads_open && !self.library.downloads.is_empty();
        self.download_hover = None;
        self.list_dirty = true;
        if self.downloads_open {
            self.rest_pointer();
            self.blur_address();
            self.look_for_downloads();
            // Its own keys: the arrows, Enter, Delete and Escape.
            window.take_keyboard_focus();
        } else {
            self.focus_page(window);
        }
    }

    /// A click on the popover, or Enter on what is chosen there.
    pub(super) fn download_action(&mut self, window: &mut MakoAppWindow, hit: DownloadHit) {
        match hit {
            DownloadHit::Clear => self.clear_downloads(window),
            DownloadHit::ShowAll => {
                self.downloads_open = false;
                self.list_dirty = true;
                self.run(window, Command::ShowDownloads);
            }
            DownloadHit::Item(id, part) => self.download_part(window, id, part),
        }
    }

    /// A key while the popover is open. True when it was its own.
    pub(super) fn downloads_key(&mut self, window: &mut MakoAppWindow, key: u16, mods: WinModifiers) -> bool {
        let Some(geom) = self.downloads_geom() else {
            return false;
        };
        let chosen = self.download_hover;
        let line = match chosen {
            Some(DownloadHit::Item(id, _)) => Some(id),
            _ => None,
        };
        match key {
            vk::ESCAPE => self.toggle_downloads(window),
            vk::UP | vk::DOWN => self.download_hover = geom.next_line(line, key == vk::DOWN),
            vk::TAB => self.download_hover = geom.next(chosen, !mods.shift),
            vk::ENTER | vk::SPACE => match chosen {
                Some(DownloadHit::Item(id, Part::Body)) => {
                    if let Some(part) = self.library.downloads.get(id).and_then(main_part) {
                        self.download_part(window, id, part);
                    }
                }
                Some(hit) => self.download_action(window, hit),
                None => return false,
            },
            vk::DELETE => {
                let Some(item) = line.and_then(|id| self.library.downloads.get(id)) else {
                    return false;
                };
                let (id, part) = (item.id, if item.is_active() { Part::Cancel } else { Part::Remove });
                // The line under it is chosen next.
                let next = geom.next_line(Some(id), true);
                self.download_part(window, id, part);
                if self.library.downloads.get(id).is_none() {
                    self.download_hover = next.filter(|hit| !matches!(hit, DownloadHit::Item(n, _) if *n == id));
                }
            }
            vk::APPS => {
                let Some(row) = line.and_then(|id| geom.rows.iter().find(|(n, ..)| *n == id)).map(|(_, row, _)| *row) else {
                    return false;
                };
                self.open_download_menu(line.unwrap_or_default(), row.x + row.height, row.center_y());
            }
            _ => return false,
        }
        self.list_dirty = true;
        true
    }

    /// The file's menu under `(x, y)` of the popover or of the Downloads page. True when there is
    /// one there.
    pub(super) fn download_menu_at(&mut self, x: f32, y: f32) -> bool {
        let popover = self.downloads_geom().filter(|g| g.panel.contains(x, y));
        let id = match &popover {
            Some(geom) => match geom.hit(x, y) {
                Some(DownloadHit::Item(id, _)) => Some(id),
                _ => None,
            },
            None => match self.surfaces.downloads.as_ref().filter(|_| self.surface() == Surface::Downloads).and_then(|g| g.hit(x, y)) {
                Some(downloads_page::PageItem::Item(id, _)) => Some(id),
                _ => None,
            },
        };
        if let Some(id) = id {
            self.open_download_menu(id, x, y);
        }
        id.is_some()
    }

    fn open_download_menu(&mut self, id: u64, x: f32, y: f32) {
        self.look_for_downloads();
        if let Some(item) = self.library.downloads.get(id) {
            let menu = menus::download_menu(sonari_strings_in(self.lang), item);
            self.pending_menu = Some(menu.pending((x, y), AnchorPlacement::Cursor));
        }
    }

    // ----- What can be done with a file -----

    pub(super) fn download_part(&mut self, window: &mut MakoAppWindow, id: u64, part: Part) {
        let Some(item) = self.library.downloads.get(id).cloned() else {
            return;
        };
        let key = self.engine_key(id);
        match part {
            Part::Body | Part::Open | Part::Show | Part::Trash if item.state == DownloadState::Completed => {
                self.look_for_downloads();
                if self.library.downloads.get(id).is_some_and(|d| d.missing) {
                    self.relayout();
                    self.mark_chrome();
                    return;
                }
                match part {
                    Part::Show => opener::show(&item.path),
                    Part::Trash => return self.trash_download(window, id, &item.path),
                    _ => opener::open(&item.path),
                }
            }
            Part::Body | Part::Open | Part::Show | Part::Trash => {}
            Part::Pause => {
                if let Some(key) = key {
                    self.web.pause_download(key);
                    self.library.downloads.pause(id);
                }
            }
            Part::Resume => {
                if key.is_some_and(|key| self.web.resume_download(key)) {
                    self.library.downloads.resume(id);
                } else if item.kept {
                    // Of another day: the page nobody sees brings the address and the cookies of now.
                    return self.ask_for(window, &item, Some(Again { path: item.path.clone(), whole: false }));
                } else {
                    return self.retry_download(window, &item);
                }
            }
            Part::Retry => return self.retry_download(window, &item),
            Part::Cancel => self.cancel_download(&item, key),
            Part::Copy => {
                use mako_ui::widgets::text_field::Clipboard;
                crate::app_kit::clipboard::SystemClipboard.set_text(&item.url);
                return;
            }
            Part::OpenDone => {
                if let Some(item) = self.library.downloads.get_mut(id) {
                    item.open_done = !item.open_done;
                }
            }
            Part::Remove => return self.forget_downloads(window, &[id]),
        }
        self.file_changed(window, id);
    }

    fn cancel_download(&mut self, item: &Download, key: Option<u64>) {
        if let Some(key) = key {
            self.download_keys.remove(&key);
            self.web.cancel_download(key);
        }
        if let Some(page) = self.retries.iter().find(|(_, id)| **id == item.id).map(|(page, _)| *page) {
            self.retries.remove(&page);
            self.web.close(page);
        }
        if key.is_none() && item.kept {
            in_parts::discard(&item.path);
        }
        let kept = self.prefs.settings.downloads_kept;
        // One the engine no longer has may be whole already.
        let size = std::fs::metadata(&item.path).ok().filter(|m| m.is_file()).map(|m| m.len());
        let whole = key.is_none() && size.is_some_and(|size| item.total == Some(size));
        let state = if whole { DownloadState::Completed } else { DownloadState::Canceled };
        self.library.downloads.finish(item.id, state, now_secs(), kept);
    }

    /// Asks for the file again from its start, in its own line of the list.
    fn retry_download(&mut self, window: &mut MakoAppWindow, item: &Download) {
        if !item.can_retry() {
            return;
        }
        self.let_file_go(item);
        self.library.downloads.keep(item.id, false);
        self.ask_for(window, item, None);
    }

    /// What there is of a file that is not whole goes, whoever has it.
    fn let_file_go(&mut self, item: &Download) {
        if let Some(key) = self.engine_key(item.id) {
            self.download_keys.remove(&key);
            self.web.cancel_download(key);
        } else if item.kept {
            in_parts::discard(&item.path);
        }
    }

    /// Has a page nobody sees ask for the file, for its own line of the list. `again` says where it
    /// was going.
    fn ask_for(&mut self, window: &mut MakoAppWindow, item: &Download, again: Option<Again>) {
        let page = self.web.fetch(&item.url, again);
        self.retries.insert(page, item.id);
        self.library.downloads.ask_again(item.id);
        self.file_changed(window, item.id);
    }

    fn trash_download(&mut self, window: &mut MakoAppWindow, id: u64, path: &str) {
        match crate::finder_fs::Win32Filesystem.trash_items(&[PathBuf::from(path)]) {
            Ok(()) => self.forget_downloads(window, &[id]),
            Err(_) => self.say(sonari_strings_in(self.lang).download_trash_failed),
        }
    }

    /// Clear: every file that is not coming leaves the list, in every window.
    fn clear_downloads(&mut self, window: &mut MakoAppWindow) {
        let ids: Vec<u64> = self.library.downloads.items.iter().filter(|d| !d.is_active()).map(|d| d.id).collect();
        self.forget_downloads(window, &ids);
    }

    fn forget_downloads(&mut self, window: &MakoAppWindow, ids: &[u64]) {
        let mut news = Vec::new();
        for &id in ids {
            if let Some(item) = self.library.downloads.get(id).cloned() {
                // One that stopped and could go on ends here, with what came of it.
                self.let_file_go(&item);
                self.library.downloads.remove(id);
                news.push(FileNews::Gone(item));
            }
        }
        if self.library.downloads.is_empty() {
            self.downloads_open = false;
        }
        self.tell_files(window, news);
        self.touch_library();
        self.list_dirty = true;
        self.relayout();
        self.mark_chrome();
    }

    /// A click on the Downloads page.
    pub(super) fn download_page_action(&mut self, window: &mut MakoAppWindow, item: downloads_page::PageItem) {
        use downloads_page::PageItem;
        match item {
            PageItem::OpenFolder => {
                let folder = if self.prefs.settings.download_folder.is_empty() {
                    std::env::var("USERPROFILE").map(|home| format!(r"{home}\Downloads")).unwrap_or_default()
                } else {
                    self.prefs.settings.download_folder.clone()
                };
                if !folder.is_empty() {
                    opener::open(&folder);
                }
            }
            PageItem::ClearAll => self.clear_downloads(window),
            PageItem::Search => {
                self.downloads_search_focused = true;
                window.take_keyboard_focus();
            }
            PageItem::Item(id, part) => self.download_part(window, id, part),
        }
        self.relayout();
    }

    // ----- Closing -----

    /// Closing Sonari's last window would stop the files still coming: it asks first. True while it
    /// waits for the answer.
    pub(super) fn stays_for_files(&mut self, window: &mut MakoAppWindow) -> bool {
        !self.is_settings() && !self.only_hides() && self.asks_for_files(window)
    }

    /// As [`Self::stays_for_files`], in a window that ends whatever it does when it is closed.
    pub(super) fn asks_for_files(&mut self, window: &mut MakoAppWindow) -> bool {
        let coming = || self.library.downloads.items.iter().filter(|d| d.live && d.is_active());
        let (files, kept) = (coming().count(), coming().all(|d| d.kept));
        if files == 0 || self.leaves_anyway || self.closing || self.shared.has_others(window.hwnd(), &self.kin()) {
            return false;
        }
        let Some(tab) = self.tabs.active_id() else {
            return false;
        };
        if !self.sheets.iter().any(|s| matches!(s.ask.kind, AskKind::Downloads { .. })) {
            self.overview = false;
            self.downloads_open = false;
            let kind = AskKind::Downloads { files, kept };
            let ask = Ask { request: 0, tab, url: String::new(), origin: String::new(), kind, message: String::new() };
            // Before what a page asks: it is about the window.
            self.sheets.push_front(super::dialog::Sheet::new(ask, Instant::now()));
            self.take_sheet_focus(window);
            self.list_dirty = true;
            self.mark_chrome();
        }
        window.focus_and_restore();
        true
    }

    pub(super) fn leaving_answered(&mut self, window: &mut MakoAppWindow, answer: &Answer) {
        if *answer == Answer::Block {
            self.leaves_anyway = true;
            self.leave(window);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_of_the_files_follows_one_that_is_coming() {
        assert_eq!(got_further(Surface::Downloads), Damage::Redraw);
        assert_eq!(got_further(Surface::Web), Damage::Chrome, "a page of the web is not drawn again for it");
    }
}
