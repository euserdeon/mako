//! Tabs on their way from one window to another, with their pages alive.
//!
//! What a window knows of a tab goes with it: its page (`web::Parcel`), its icon and preview, what
//! its site was allowed and asks now, and the files still coming to it. Nothing loads again, unless
//! the page had not been made yet or cannot go on in the other window.

use shell_core::IconBitmap;
use shell_core::sonari::downloads::Download;
use shell_core::sonari::settings::{Permission, PermissionKind};
use shell_core::sonari::{Tab, is_own_page};

use super::dialog::{AskKind, Sheet};
use super::errors::Failed;
use super::privacy_ui::Met;
use super::together::Order;
use super::{Damage, SonariApp, Surface, web};
use crate::app_window::MakoAppWindow;

/// A tab out of its window.
pub(super) struct Moving {
    tab: Tab,
    /// `None` while there is no page to go with it: one of Sonari's own, one never loaded.
    page: Option<web::Parcel>,
    asleep: bool,
    icon: Option<IconBitmap>,
    preview: Option<IconBitmap>,
    tint: Option<u32>,
    error: Option<Failed>,
    asked: Option<Vec<PermissionKind>>,
    told: Option<Vec<(PermissionKind, Permission)>>,
    https_try: Option<String>,
    typed_next: bool,
    /// The trackers its page was kept from.
    trackers: Option<Met>,
    /// How its page stands with the Reader.
    reader: Option<super::reader_ui::Met>,
    /// The same with the translator.
    translation: super::translate_ui::Along,
    /// Who was signing in, for the password to be saved once in.
    user: Option<(String, String, i64)>,
    sheets: Vec<Sheet>,
    files: Vec<Coming>,
}

/// A file still coming: its key in the engine's notes, and its line in Downloads.
type Coming = (u64, Download);

/// A page kept only for the files still coming to it.
pub(super) struct Kept {
    page: web::Parcel,
    files: Vec<Coming>,
}

impl SonariApp {
    /// Takes the tabs `ids` out of this window, in that order, for another to take in. The window
    /// closes when it has no other.
    pub(super) fn lift_tabs(&mut self, window: &mut MakoAppWindow, ids: &[u64]) -> Vec<Moving> {
        // What their pages said and nobody heard yet is about them as they go.
        self.take_notes(window);
        let mut sets: Vec<_> = ids.iter().filter_map(|&id| self.tabs.group_of(id)).collect();
        sets.dedup();
        let gone: Vec<Moving> = ids.iter().filter_map(|&id| self.lift_tab(window, id)).collect();
        if gone.is_empty() {
            return gone;
        }
        self.hovered = None;
        self.pressed = None;
        self.page_hover = None;
        self.page_pressed = None;
        // Neither a group nor tabs that wait behind are left with none.
        for set in sets {
            if set.is_some() || self.tabs.group().is_some() {
                self.refill(set);
            }
        }
        self.group_list.wake();
        if self.tabs.is_empty() {
            // Nothing of this window's is left to come back to: the other one has it.
            self.moved_out = true;
            self.leave(window);
            return gone;
        }
        self.animate_next = true;
        self.relayout();
        self.show_active(window);
        self.persist(window);
        self.paint(window);
        gone
    }

    /// Takes all of this window's own tabs out for another to take in, and closes it. Its groups are
    /// Sonari's, not its own to give.
    pub(super) fn lift_own(&mut self, window: &mut MakoAppWindow) -> Vec<Moving> {
        self.show_set(window, None, false);
        let own: Vec<u64> = self.tabs.own().iter().map(|t| t.id).collect();
        self.lift_tabs(window, &own)
    }

    fn lift_tab(&mut self, window: &mut MakoAppWindow, id: u64) -> Option<Moving> {
        self.tabs.get(id)?;
        if self.full_screen == Some(id) {
            self.full_screen = None;
            self.web.exit_full_screen(id);
            window.set_full_screen(false);
        }
        if self.find.as_ref().is_some_and(|bar| bar.tab == id) {
            self.web.find_stop(id);
            self.find = None;
            self.find_focused = false;
            self.list_dirty = true;
        }
        // What hangs over the page is about it here.
        if self.tabs.active_id() == Some(id) {
            self.close_site_panel();
            self.close_translate_card();
            self.close_privacy();
            self.close_popup();
        }
        // Confirming an extension is this window's to finish.
        if self.sheets.iter().any(|s| s.ask.tab == id && s.ask.kind == AskKind::Install) {
            self.finish_install(false);
        }
        let mut sheets = Vec::new();
        for sheet in std::mem::take(&mut self.sheets) {
            if sheet.ask.tab == id {
                sheets.push(sheet);
            } else {
                self.sheets.push_back(sheet);
            }
        }
        let user = self.forms.take_user(id);
        self.forms_tab_closed(id);
        let files = self.lift_files(id);
        let page = self.web.hand_over(id);
        // One not made yet is asked for again there.
        self.web.close(id);
        if self.status.as_ref().is_some_and(|(tab, _)| *tab == id) {
            self.status = None;
        }
        self.last_front.remove(&id);
        self.rest.forget(id);
        let trackers = self.lift_trackers(id);
        let reader = self.reader.lift(id);
        let translation = self.translation.lift(id);
        let tab = self.tabs.take(id)?;
        Some(Moving {
            trackers,
            reader,
            translation,
            tab,
            page,
            asleep: self.asleep.remove(&id),
            icon: self.icons.remove(&id),
            preview: self.previews.remove(&id),
            tint: self.tints.remove(&id),
            error: self.errors.remove(&id),
            asked: self.asked.remove(&id),
            told: self.told.remove(&id),
            https_try: self.https_tries.remove(&id),
            typed_next: self.typed_next.remove(&id),
            user,
            sheets,
            files,
        })
    }

    /// The files coming to page `id`, for the window it goes to. They stay in this one's list, which
    /// hears from there how they go on.
    fn lift_files(&self, id: u64) -> Vec<Coming> {
        let mut files = Vec::new();
        for key in self.web.downloads_of(id) {
            let Some(&line) = self.download_keys.get(&key) else {
                continue;
            };
            // One that is in already is history, which every window has.
            if let Some(item) = self.library.downloads.get(line).filter(|d| d.live).cloned() {
                files.push((key, item));
            }
        }
        files
    }

    fn take_in_files(&mut self, files: Vec<Coming>) {
        if files.is_empty() {
            return;
        }
        for (key, item) in files {
            let line = self.library.downloads.adopt(item);
            self.download_keys.retain(|_, known| *known != line);
            self.download_keys.insert(key, line);
        }
        self.touch_library();
        self.relayout();
    }

    /// Takes in `tabs` of another window, from the `at`th place on. The first comes to the front
    /// when `front`; else the one in front stays there.
    pub(super) fn take_in_tabs(&mut self, window: &mut MakoAppWindow, tabs: Vec<Moving>, at: usize, front: bool) {
        let first = tabs.first().map(|t| t.tab.id);
        let Some(shown) = first.filter(|_| front || self.tabs.is_empty()).or(self.tabs.active_id()).filter(|_| first.is_some()) else {
            return;
        };
        self.overview = false;
        self.blur_address();
        let mut shown = shown;
        let mut at = at;
        let mut pages = Vec::new();
        for mut moving in tabs {
            let id = moving.tab.id;
            // Every window has the pinned tabs it opened with: one that comes to be here twice does
            // not.
            let known = self.tabs.all().iter().find(|t| moving.tab.pinned && t.pinned && t.url == moving.tab.url).map(|t| t.id);
            if let Some(known) = known.filter(|_| moving.files.is_empty()) {
                if shown == id {
                    shown = known;
                }
                continue;
            }
            let loads = !moving.asleep && !is_own_page(&moving.tab.url) && !moving.tab.url.is_empty();
            pages.push((id, moving.page.take(), loads.then(|| moving.tab.url.clone())));
            self.take_in_tab(moving, at);
            at = at.saturating_add(1);
        }
        if let Some(n) = self.tabs.index_of(shown) {
            self.tabs.select(n);
        }
        self.animate_next = true;
        self.relayout();
        // Their pages come last, straight to the size they have here.
        let front = (self.surface() == Surface::Web).then_some(shown);
        for (id, page, url) in pages {
            let alive = page.is_some_and(|page| self.web.take_in(page, front == Some(id)));
            if let Some(url) = url.filter(|_| !alive) {
                self.web.open(id, &url);
            }
        }
        self.show_active(window);
        self.after_switch(window);
        self.persist(window);
        self.damage.mark(Damage::Full);
    }

    /// All of `moving` but its page.
    fn take_in_tab(&mut self, moving: Moving, at: usize) {
        let id = moving.tab.id;
        self.tabs.put(moving.tab, at, false);
        if moving.asleep {
            self.asleep.insert(id);
        }
        self.icons.extend(moving.icon.map(|icon| (id, icon)));
        self.previews.extend(moving.preview.map(|preview| (id, preview)));
        self.tints.extend(moving.tint.map(|tint| (id, tint)));
        self.errors.extend(moving.error.map(|error| (id, error)));
        self.asked.extend(moving.asked.map(|asked| (id, asked)));
        self.told.extend(moving.told.map(|told| (id, told)));
        self.https_tries.extend(moving.https_try.map(|url| (id, url)));
        if moving.typed_next {
            self.typed_next.insert(id);
        }
        if let Some(user) = moving.user {
            self.forms.give_user(id, user);
        }
        if let Some(trackers) = moving.trackers {
            self.take_in_trackers(id, trackers);
        }
        if let Some(met) = moving.reader {
            self.reader.take_in(id, met);
        }
        self.translation.take_in(id, moving.translation);
        if !moving.sheets.is_empty() {
            self.sheets.extend(moving.sheets);
            self.list_dirty = true;
        }
        self.take_in_files(moving.files);
    }

    /// This window closes: what it has is written, its pages end, and the files still coming go on
    /// in another window.
    pub(super) fn leave(&mut self, window: &mut MakoAppWindow) {
        // An app may go on without its window.
        if self.app_goes_on(window) {
            return;
        }
        if !std::mem::replace(&mut self.closing, true) {
            // What is being written on a widget, or typed on the panel or in the settings, is kept.
            self.commit_field(window);
            self.end_writing(window);
            self.commit_typing(window);
            self.retries_end(window);
            self.end_naming(true);
            if !self.is_app() {
                self.tell_last(window.hwnd());
            }
            self.persist(window);
            // Its picture is over it before the pages go. Those that went to another window are there.
            if !self.moved_out {
                crate::win_anim::opening::request_close_cover(window.hwnd());
            }
            if self.shared.has_others(window.hwnd(), &self.kin()) {
                let kept: Vec<Kept> = self
                    .web
                    .downloading_pages()
                    .into_iter()
                    .filter_map(|id| {
                        let files = self.lift_files(id);
                        self.web.hand_over(id).map(|page| Kept { page: page.kept_for_files(), files })
                    })
                    .collect();
                if !kept.is_empty() {
                    self.shared.order(Order::Keep { kept, kin: self.kin() });
                }
            } else {
                self.web.files_rest();
            }
            self.web.close_all();
        }
        window.request_close();
    }

    /// Goes on with the files of a window that closed.
    pub(super) fn keep(&mut self, kept: Vec<Kept>) {
        for Kept { page, files } in kept {
            if self.web.take_in(page, false) {
                self.take_in_files(files);
            }
        }
        self.damage.mark(Damage::Full);
    }
}
