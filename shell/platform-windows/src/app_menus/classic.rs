//! Classic menus (`HMENU`): those of a window, and the ones Mako's own apps publish without
//! showing them ([`super::publish`]).
//!
//! Windows keeps them where every program of the session can read them. The app fills in some only
//! as they open, told by `WM_INITMENU` and `WM_INITMENUPOPUP`, so those two are sent first. It is
//! never told that the menu closed: some take their rows away then, and the one chosen with them.

use std::time::{Duration, Instant};

use shell_core::app_menus::{
    AppCommand, AppMenuRow, MAX_OWN_MENUS, OwnMenu, label_and_shortcut, out_of_reach, tidy,
};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, GetLastError, HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetMenu, GetMenuInfo, GetMenuItemCount, GetMenuItemInfoW, GetPropW,
    GetWindowLongPtrW, HMENU, IsMenu, MENUINFO, MENUITEMINFOW, MFS_CHECKED, MFS_DISABLED,
    MFT_SEPARATOR, MIIM_FTYPE, MIIM_ID, MIIM_STATE, MIIM_STRING, MIIM_SUBMENU, MIM_STYLE,
    MNS_NOTIFYBYPOS, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_INITMENU, WM_INITMENUPOPUP, WS_CHILD,
};
use windows::core::PWSTR;

use super::publish::PROPERTY;

/// Menus inside menus: no app goes deeper, and one that names itself would never end.
const DEEPEST: usize = 6;
/// The most rows read of one menu, with all inside it.
const MOST_ROWS: usize = 1500;
/// How long the app has, over all the messages of one menu.
const LONGEST_ASKING: Duration = Duration::from_millis(220);

/// A row as Windows keeps it.
struct Raw {
    text: String,
    id: u32,
    separator: bool,
    enabled: bool,
    checked: bool,
    inside: Option<HMENU>,
}

/// The names of the menus of `window`, without a message to it.
pub(super) fn names(window: HWND) -> Vec<OwnMenu> {
    let Some(menu) = menu_of(window) else {
        return Vec::new();
    };
    (0..count(menu))
        .filter_map(|at| {
            let row = raw(menu, at)?;
            let title = label_and_shortcut(&row.text).0;
            // A mark with no menu under it is a button the app put there: a cross that closes.
            let named = title.chars().any(char::is_alphanumeric) || row.inside.is_some();
            (!title.is_empty() && named).then_some(OwnMenu { title, at })
        })
        .take(MAX_OWN_MENUS)
        .collect()
}

/// The rows of the menus of `window` at `places`. `ask` has the app bring them up to date first.
///
/// What stands there may itself be a command, with no menu under it: then it is the one row.
pub(super) fn rows(window: HWND, places: &[u32], ask: bool) -> Vec<Vec<AppMenuRow>> {
    let Some(menu) = menu_of(window) else {
        return vec![Vec::new(); places.len()];
    };
    let mut reader = Reader {
        window,
        by_place: by_place(menu),
        until: ask.then(|| Instant::now() + LONGEST_ASKING),
        refused: false,
        left: MOST_ROWS,
    };
    reader.tell(WM_INITMENU, WPARAM(menu.0 as usize), LPARAM(0));
    places
        .iter()
        .map(|&at| {
            let rows = match raw(menu, at) {
                Some(Raw { inside: Some(inside), .. }) => reader.read(inside, at, 0),
                Some(row) => reader.row(menu, at, row, 0).into_iter().collect(),
                None => Vec::new(),
            };
            let rows = tidy(rows);
            if reader.refused { out_of_reach(rows) } else { rows }
        })
        .collect()
}

struct Reader {
    window: HWND,
    /// The window is told the place of what was chosen, not its number.
    by_place: bool,
    /// The app is asked no more after this; `None` asks it nothing.
    until: Option<Instant>,
    /// Windows let no message through: the app is an administrator's, and Mako is not.
    refused: bool,
    left: usize,
}

impl Reader {
    fn read(&mut self, menu: HMENU, at: u32, depth: usize) -> Vec<AppMenuRow> {
        if depth >= DEEPEST {
            return Vec::new();
        }
        self.tell(WM_INITMENUPOPUP, WPARAM(menu.0 as usize), LPARAM(at as isize));
        let mut rows = Vec::new();
        for at in 0..count(menu) {
            if self.left == 0 {
                break;
            }
            self.left -= 1;
            if let Some(row) = raw(menu, at) {
                rows.extend(self.row(menu, at, row, depth));
            }
        }
        tidy(rows)
    }

    /// `None` for one with no text, as a picture or what the app paints itself.
    fn row(&mut self, menu: HMENU, at: u32, row: Raw, depth: usize) -> Option<AppMenuRow> {
        if row.separator {
            return Some(AppMenuRow::Separator);
        }
        let (label, shortcut) = label_and_shortcut(&row.text);
        if label.is_empty() {
            return None;
        }
        Some(match row.inside {
            Some(inside) => {
                // One that cannot be opened is shown, with nothing in it.
                let rows = if row.enabled { self.read(inside, at, depth + 1) } else { Vec::new() };
                AppMenuRow::Submenu { label, rows }
            }
            None => AppMenuRow::Item {
                label,
                shortcut,
                checked: row.checked,
                enabled: row.enabled,
                run: if self.by_place {
                    AppCommand::Place { menu: menu.0 as isize, at }
                } else {
                    AppCommand::Command(row.id)
                },
            },
        })
    }

    fn tell(&mut self, message: u32, wparam: WPARAM, lparam: LPARAM) {
        let Some(until) = self.until else { return };
        let left = until.saturating_duration_since(Instant::now()).as_millis() as u32;
        if left == 0 {
            self.until = None;
            return;
        }
        // SAFETY: Two messages every window with a menu gets, with plain numbers in them. The wait
        // is bounded, and a window that is gone just fails.
        let answered = unsafe {
            SendMessageTimeoutW(self.window, message, wparam, lparam, SMTO_ABORTIFHUNG, left, None)
        };
        if answered.0 == 0 {
            // SAFETY: Reads the error of the call just made.
            self.refused |= unsafe { GetLastError() } == ERROR_ACCESS_DENIED;
            self.until = None;
        }
    }
}

/// The menu `window` publishes, or else the one it shows.
pub(super) fn menu_of(window: HWND) -> Option<HMENU> {
    // SAFETY: Read-only queries; a window that is gone has neither. Of a child window, `GetMenu`
    // would give its number instead.
    unsafe {
        let published = HMENU(GetPropW(window, PROPERTY).0);
        if IsMenu(published).as_bool() {
            return Some(published);
        }
        if GetWindowLongPtrW(window, GWL_STYLE) as u32 & WS_CHILD.0 != 0 {
            return None;
        }
        Some(GetMenu(window)).filter(|&menu| IsMenu(menu).as_bool())
    }
}

/// Whether the window wants the place of what is chosen (`WM_MENUCOMMAND`).
fn by_place(menu: HMENU) -> bool {
    let mut info = MENUINFO {
        cbSize: size_of::<MENUINFO>() as u32,
        fMask: MIM_STYLE,
        ..Default::default()
    };
    // SAFETY: A structure of the size it says.
    unsafe { GetMenuInfo(menu, &mut info) }.is_ok() && info.dwStyle.contains(MNS_NOTIFYBYPOS)
}

fn count(menu: HMENU) -> u32 {
    // SAFETY: Read-only query; -1 for what is not a menu.
    unsafe { GetMenuItemCount(Some(menu)) }.max(0) as u32
}

fn raw(menu: HMENU, at: u32) -> Option<Raw> {
    let mut text = [0u16; 512];
    let mut info = MENUITEMINFOW {
        cbSize: size_of::<MENUITEMINFOW>() as u32,
        fMask: MIIM_FTYPE | MIIM_STATE | MIIM_ID | MIIM_SUBMENU | MIIM_STRING,
        dwTypeData: PWSTR(text.as_mut_ptr()),
        cch: text.len() as u32,
        ..Default::default()
    };
    // SAFETY: The buffer is writable for the length given with it.
    unsafe { GetMenuItemInfoW(menu, at, true, &mut info) }.ok()?;
    let long = (info.cch as usize).min(text.len() - 1);
    // The app may have changed the row between two looks: the text ends where it says it does.
    let long = text[..long].iter().position(|&unit| unit == 0).unwrap_or(long);
    Some(Raw {
        text: String::from_utf16_lossy(&text[..long]),
        id: info.wID,
        separator: info.fType.contains(MFT_SEPARATOR),
        enabled: info.fState.0 & MFS_DISABLED.0 == 0,
        checked: info.fState.contains(MFS_CHECKED),
        inside: (!info.hSubMenu.is_invalid()).then_some(info.hSubMenu),
    })
}
