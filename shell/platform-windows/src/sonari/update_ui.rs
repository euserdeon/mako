//! What a window does with Sonari's newer versions: the section about Sonari in the Settings, the word
//! that one is ready, and starting again for it.

use shell_core::sonari::update::{ReopenWindow, Stage, Trouble};

use super::dialog::{Ask, AskKind};
use super::prefs::{Control, Group, Pane};
use super::prefs_form::UPDATE_ICON;
use super::{BLANK_URL, Damage, SonariApp, Surface, history_page, together};
use crate::app_window::MakoAppWindow;

impl SonariApp {
    /// Woken: looks for a new version when it is time to, and takes in what is known of one.
    pub(super) fn follow_updates(&mut self) {
        let opened = self.shows_updates();
        if self.settings().auto_update {
            self.shared.updates.look_when_due(opened);
        }
        let (round, look) = self.shared.updates.look();
        if round == self.update_seen {
            return;
        }
        self.update_seen = round;
        let before = std::mem::replace(&mut self.about.update, look.stage);
        self.about.update_checked = look.checked.map_or(String::new(), |at| {
            history_page::time_of(at, self.library.utc_offset, self.lang.uses_24h())
        });
        if opened || self.surface() == Surface::Settings && before.is_waiting() != look.stage.is_waiting() {
            self.damage.mark(Damage::Full);
        }
        // Said once, to who is not looking at it already.
        let ready = |stage: Stage| matches!(stage, Stage::Ready { .. });
        if ready(look.stage) && !ready(before) && self.active && !opened && !self.is_settings() {
            self.say(self.strings().update_notice);
        }
    }

    /// Whether the updates are on screen: their section, or a search of the Settings.
    fn shows_updates(&self) -> bool {
        self.surface() == Surface::Settings && (self.pane() == Pane::About || !self.prefs_search.is_empty())
    }

    /// Has Sonari's own icon read once `groups` show it.
    pub(super) fn ask_own_icon(&mut self, groups: &[Group]) {
        if groups.iter().flat_map(|g| &g.rows).any(|row| matches!(row.control, Control::Update { .. })) {
            let icon = self.shared.updates.program().map(|exe| exe.to_string_lossy().into_owned());
            self.file_icons.ask(icon, (UPDATE_ICON * self.scale).round() as u32);
        }
    }

    /// The section about Sonari opens: a first look does not wait for Sonari to settle.
    pub(super) fn entered_updates(&mut self) {
        if self.settings().auto_update {
            self.shared.updates.look_when_due(true);
        }
        self.follow_updates();
    }

    /// The button of the updates: what comes next.
    pub(super) fn update_step(&mut self, window: &mut MakoAppWindow) {
        match self.about.update {
            Stage::Looking => {}
            Stage::Coming { .. } => self.shared.updates.cancel(),
            Stage::Found { .. } => self.shared.updates.look_now(true),
            Stage::Ready { .. } => self.ask_restart(window),
            Stage::Failed(Trouble::Folder) => {
                self.open_tab(window, super::update::PAGE, true);
            }
            Stage::Unknown | Stage::Newest | Stage::Failed(_) => self.shared.updates.look_now(self.settings().auto_update),
        }
    }

    /// Starts again as the new version, asking first when something would be lost.
    pub(super) fn ask_restart(&mut self, window: &mut MakoAppWindow) {
        let files = self.library.downloads.items.iter().any(|d| d.live && d.is_active());
        let private = self.shared.has_private();
        let tab = self.tabs.active_id().filter(|_| files || private);
        let Some(tab) = tab else {
            self.shared.order(together::Order::Restart);
            return;
        };
        if self.sheets.iter().any(|s| matches!(s.ask.kind, AskKind::Restart { .. })) {
            return;
        }
        self.overview = false;
        let kind = AskKind::Restart { files, private };
        self.ask(window, Ask { request: 0, tab, url: String::new(), origin: String::new(), kind, message: String::new() });
    }

    /// This window, for the next Sonari to open again.
    pub(super) fn as_it_is(&self, window: &MakoAppWindow) -> ReopenWindow {
        let kept = |url: &str| !url.is_empty() && !url.eq_ignore_ascii_case(BLANK_URL);
        // Its own; those of a group are in the groups' file, and come back with it.
        let (own, front) = self.tabs.set(None).unwrap_or_default();
        let front = own.get(front).map(|t| t.id);
        // The pinned ones come first, as they are in the row.
        let tabs: Vec<_> = own.iter().filter(|t| kept(&t.url)).collect();
        let loose = || tabs.iter().filter(|t| !t.pinned);
        ReopenWindow {
            rect: window.placed_rect().map(|r| (r.x, r.y, r.width, r.height)).or(self.prefs.window_rect),
            maximized: window.is_maximized() && self.full_screen.is_none(),
            tabs: loose().map(|t| t.url.clone()).collect(),
            stacks: loose().map(|t| t.stack).collect(),
            // The one in front is looked at until now, but that is no news to write down.
            seen: loose().map(|t| t.seen).collect(),
            front: tabs.iter().position(|t| Some(t.id) == front).unwrap_or(0),
            group: self.tabs.group(),
            profile: self.profile.clone(),
        }
    }
}
