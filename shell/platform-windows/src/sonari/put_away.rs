//! What is open only for a moment, and is put away when the window is left for another one.
//!
//! Sonari's menus are windows of their own, which have the front while they are open: a window that
//! loses it to its menu is not left, and what the menu hangs from (the site panel, the Favorites)
//! stays. Left from there, the menu closes by itself (`glass_menu`) and says that it lost the
//! front. That the window does not have it again is not enough: Windows gives it to the window that
//! is next, which is another program's when that one is always on top.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use super::SonariApp;

/// Whether the window is left, or has only given the front to its own menu.
#[derive(Debug, Default)]
pub(super) struct Front {
    menu: bool,
    menu_lost_it: Rc<Cell<bool>>,
}

impl Front {
    /// A menu of the window's is about to open.
    pub(super) fn menu_opens(&mut self) {
        self.menu = true;
        self.menu_lost_it.set(false);
    }

    /// Where the menu says, as it closes, whether the front went from it to another window.
    pub(super) fn told_by_menu(&self) -> Rc<Cell<bool>> {
        Rc::clone(&self.menu_lost_it)
    }

    /// The window lost the front. Whether it is left.
    pub(super) fn lost(&self) -> bool {
        !self.menu
    }

    /// The menu closed, and the window has the front again if `active` (a click on it closes its
    /// menu too). Whether it was left from the menu.
    pub(super) fn menu_closed(&mut self, active: bool) -> bool {
        std::mem::take(&mut self.menu) && self.menu_lost_it.take() && !active
    }
}

impl SonariApp {
    /// The window was left: all that hangs over it for a moment closes. What asks something stays
    /// (the sheets, and with them what is typed there), and so does what is typed anywhere else.
    /// Tooltips go by themselves (`tooltips_held`).
    pub(super) fn put_away(&mut self) {
        self.close_popovers();
        self.web.close_overlay();
        // The field keeps the keyboard and its text.
        self.close_suggestions();
        self.forms.close_list();
        self.leave_chooser();
        self.controls.close_list(Instant::now());
        self.close_card();
        self.list_dirty = true;
        self.mark_chrome();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_is_left_for_another_and_not_for_its_own_menu() {
        let mut front = Front::default();
        assert!(front.lost());

        // Its menu takes the front, something is chosen there, and it has the front again.
        front.menu_opens();
        assert!(!front.lost());
        assert!(!front.menu_closed(true));
        assert!(front.lost());

        // `Esc` in the menu, and Windows gave the front to a window that is always on top.
        front.menu_opens();
        assert!(!front.menu_closed(false));

        // A click on the window: the menu lost the front to it.
        front.menu_opens();
        front.told_by_menu().set(true);
        assert!(!front.menu_closed(true));

        // Alt+Tab from the menu.
        front.menu_opens();
        assert!(!front.lost());
        front.told_by_menu().set(true);
        assert!(front.menu_closed(false));
        // And that was that menu alone.
        assert!(!front.menu_closed(false));
    }
}
