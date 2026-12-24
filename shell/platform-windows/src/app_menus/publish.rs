//! The menus Mako's own apps publish: a classic menu that no window shows.
//!
//! A window of theirs has no menu bar, as on macOS. Its menus are in one Windows keeps like any
//! other, whose handle is in the window's property [`PROPERTY`]. The menu bar reads it as it reads
//! a classic app's, `WM_INITMENU` asks for it to be brought up to date, and what is chosen comes
//! back as a `WM_COMMAND`. Any app that leaves a menu there is read the same way.

use shell_core::app_menus::{AppCommand, AppMenu, AppMenuRow};
use windows::Win32::Foundation::{HANDLE, HWND};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateMenu, CreatePopupMenu, DeleteMenu, DestroyMenu, GetMenuItemCount, GetSubMenu,
    HMENU, MENU_ITEM_FLAGS, MF_BYPOSITION, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING,
    RemovePropW, SetPropW,
};
use windows::core::{HSTRING, PCWSTR, w};

/// Where a window leaves its menu for the menu bar.
pub(super) const PROPERTY: PCWSTR = w!("Mako.AppMenu");

/// What menus do, each by a number from 1 that it keeps for as long as the app runs: what the bar
/// read a moment ago is still that.
pub(crate) struct Actions<A>(Vec<A>);

impl<A> Default for Actions<A> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<A: Clone + PartialEq> Actions<A> {
    pub(crate) fn number(&mut self, action: &A) -> u32 {
        let at = self.0.iter().position(|known| known == action).unwrap_or_else(|| {
            self.0.push(action.clone());
            self.0.len() - 1
        });
        at as u32 + 1
    }

    pub(crate) fn get(&self, number: u32) -> Option<A> {
        self.0.get((number as usize).checked_sub(1)?).cloned()
    }

    /// The row that does `action`.
    pub(crate) fn row(&mut self, label: &str, action: &A) -> AppMenuRow {
        AppMenuRow::new(label, AppCommand::Command(self.number(action)))
    }
}

/// The menu a window of Mako's publishes. It goes with it.
pub(crate) struct Published {
    window: HWND,
    menu: HMENU,
    commands: Actions<AppCommand>,
    shown: Vec<AppMenu>,
}

impl Published {
    pub(crate) fn new(window: HWND) -> Option<Self> {
        // SAFETY: A menu of this thread, destroyed on drop.
        let menu = unsafe { CreateMenu() }.ok()?;
        let published = Self { window, menu, commands: Actions::default(), shown: Vec::new() };
        // SAFETY: Only the handle is kept in the property, which goes before the menu does.
        unsafe { SetPropW(window, PROPERTY, Some(HANDLE(menu.0))) }.ok()?;
        Some(published)
    }

    /// Whether `menu` is this one.
    pub(crate) fn is(&self, menu: usize) -> bool {
        self.menu.0 as usize == menu
    }

    /// Has the menu say `menus`.
    pub(crate) fn show(&mut self, menus: Vec<AppMenu>) {
        if menus == self.shown {
            return;
        }
        // The bar may be reading the names just now: they go only when they are others.
        let same = menus.iter().map(|menu| &menu.title).eq(self.shown.iter().map(|menu| &menu.title));
        if !same {
            empty(self.menu);
        }
        for (at, menu) in menus.iter().enumerate() {
            if !same {
                let row = AppMenuRow::Submenu { label: menu.title.clone(), rows: menu.rows.clone() };
                self.append(self.menu, &row);
            } else if self.shown[at].rows != menu.rows {
                // SAFETY: A menu inside this one.
                let inside = unsafe { GetSubMenu(self.menu, at as i32) };
                empty(inside);
                for row in &menu.rows {
                    self.append(inside, row);
                }
            }
        }
        self.shown = menus;
    }

    /// What the command `id` does.
    pub(crate) fn command(&self, id: usize) -> Option<AppCommand> {
        self.commands.get(u32::try_from(id).ok()?)
    }

    fn append(&mut self, to: HMENU, row: &AppMenuRow) {
        let plain = |label: &str| label.replace('&', "&&");
        let on = |flag: MENU_ITEM_FLAGS, on| if on { flag } else { MENU_ITEM_FLAGS(0) };
        // SAFETY: Terminated texts that outlive the calls; a popup belongs to the menu it is put in.
        unsafe {
            match row {
                AppMenuRow::Separator => {
                    let _ = AppendMenuW(to, MF_SEPARATOR, 0, None);
                }
                AppMenuRow::Submenu { label, rows } => {
                    let Ok(inside) = CreatePopupMenu() else { return };
                    for row in rows {
                        self.append(inside, row);
                    }
                    if AppendMenuW(to, MF_POPUP | MF_STRING, inside.0 as usize, &HSTRING::from(plain(label))).is_err() {
                        let _ = DestroyMenu(inside);
                    }
                }
                AppMenuRow::Item { label, shortcut, checked, enabled, run } => {
                    let mut text = plain(label);
                    if let Some(shortcut) = shortcut {
                        text.push('\t');
                        text.push_str(shortcut);
                    }
                    let state = on(MF_CHECKED, *checked) | on(MF_GRAYED, !enabled);
                    let id = self.commands.number(run) as usize;
                    let _ = AppendMenuW(to, MF_STRING | state, id, &HSTRING::from(text));
                }
            }
        }
    }
}

/// Takes every row of `menu` out, with the menus in them.
fn empty(menu: HMENU) {
    // SAFETY: A menu of this thread's own.
    unsafe {
        while GetMenuItemCount(Some(menu)) > 0 {
            if DeleteMenu(menu, 0, MF_BYPOSITION).is_err() {
                break;
            }
        }
    }
}

impl Drop for Published {
    fn drop(&mut self) {
        // SAFETY: Takes back what `new` left, if the window is still there.
        unsafe {
            let _ = RemovePropW(self.window, PROPERTY);
            let _ = DestroyMenu(self.menu);
        }
    }
}

#[cfg(test)]
mod tests {
    use shell_core::app_menus::{KeyCombo, tidy};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE, WINDOW_STYLE,
    };

    use super::super::classic;
    use super::*;

    /// A window nobody sees, only for messages.
    struct Hidden(HWND);

    impl Hidden {
        fn new() -> Self {
            // SAFETY: A system class; the window goes on drop.
            let window = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0), w!("STATIC"), None, WINDOW_STYLE(0), 0, 0, 0, 0,
                    Some(HWND_MESSAGE), None, None, None,
                )
            };
            Self(window.unwrap())
        }
    }

    impl Drop for Hidden {
        fn drop(&mut self) {
            // SAFETY: This test's own window.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    fn keys(label: &str, keys: &str, checked: bool, enabled: bool) -> AppMenuRow {
        AppMenuRow::Item {
            label: label.into(),
            shortcut: Some(keys.into()),
            checked,
            enabled,
            run: AppCommand::Keys(KeyCombo::parse(keys).unwrap()),
        }
    }

    #[test]
    fn what_an_app_publishes_is_what_the_bar_reads() {
        let window = Hidden::new();
        assert!(classic::names(window.0).is_empty());
        let mut published = Published::new(window.0).unwrap();
        let file = tidy(vec![
            keys("New & Old", "Ctrl+N", false, true),
            AppMenuRow::Separator,
            AppMenuRow::Submenu { label: "More".into(), rows: vec![keys("Close", "Ctrl+W", true, false)] },
        ]);
        published.show(vec![
            AppMenu { title: "File".into(), rows: file },
            AppMenu { title: "Edit".into(), rows: vec![keys("Undo", "Ctrl+Z", false, true)] },
        ]);

        let names: Vec<_> = classic::names(window.0).into_iter().map(|menu| (menu.title, menu.at)).collect();
        assert_eq!(names, [("File".to_string(), 0), ("Edit".to_string(), 1)]);
        let rows = classic::rows(window.0, &[0], false).remove(0);
        let AppMenuRow::Item { label, shortcut, run: AppCommand::Command(new), .. } = &rows[0] else {
            panic!("{rows:?}")
        };
        assert_eq!((label.as_str(), shortcut.as_deref()), ("New & Old", Some("Ctrl+N")));
        assert_eq!(rows[1], AppMenuRow::Separator);
        let AppMenuRow::Submenu { rows: more, .. } = &rows[2] else { panic!() };
        assert!(matches!(&more[0], AppMenuRow::Item { checked: true, enabled: false, .. }));
        let new = *new as usize;
        assert_eq!(published.command(new), Some(AppCommand::Keys(KeyCombo::parse("Ctrl+N").unwrap())));

        // Said anew, a command keeps its number.
        published.show(vec![AppMenu {
            title: "File".into(),
            rows: vec![keys("Undo", "Ctrl+Z", false, true), keys("New", "Ctrl+N", false, true)],
        }]);
        let rows = classic::rows(window.0, &[0], false).remove(0);
        assert!(matches!(&rows[1], AppMenuRow::Item { run: AppCommand::Command(id), .. } if *id as usize == new));
        assert_eq!(classic::names(window.0).len(), 1);
        drop(published);
        assert!(classic::names(window.0).is_empty());
    }
}
