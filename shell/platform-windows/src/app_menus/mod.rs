//! The menus of the app in front, for the menu bar: read from its window, run on it.
//!
//! Nothing goes into the app: a classic menu can be read by any program, and its commands are the
//! messages Windows itself would send. What the bar shows all the time, the names, is read without
//! a word to the app ([`menus_of`]). Only as a menu opens is the app asked to bring its rows up to
//! date ([`rows_of`]), as it is when its own is opened, and not for longer than [`PATIENCE`]: an
//! app that hangs costs the bar no more than that.

mod classic;
#[cfg(test)]
mod live_tests;
mod office;
mod publish;
mod run;
mod which;

use std::ffi::c_void;
use std::sync::mpsc;
use std::time::Duration;

use shell_core::app_menus::{AppMenuRow, AppMenus, listed};
use shell_core::{ActiveAppInfo, Language, WindowId, WindowInfo};
use windows::Win32::Foundation::HWND;

pub(crate) use publish::{Actions, Published};
pub(crate) use run::{key_of, run};

/// How long an app may take to say what is in a menu that is being opened.
const PATIENCE: Duration = Duration::from_millis(250);
/// Office answers one question at a time, and a menu is a few dozen.
const OFFICE_PATIENCE: Duration = Duration::from_millis(600);

/// Where the menus of `window` come from, and what they are called.
pub(crate) fn menus_of(window: &WindowInfo) -> AppMenus {
    match classic::names(hwnd(window.id)) {
        own if !own.is_empty() => AppMenus::Own(own),
        _ => which::listed_app(window).map_or(AppMenus::None, AppMenus::Listed),
    }
}

/// The rows of the menus in `places` among `app`'s own, as they are now. The app is waited for
/// once for all of them.
pub(crate) fn rows_of(app: &ActiveAppInfo, places: &[usize], lang: Language) -> Vec<Vec<AppMenuRow>> {
    let Some(id) = app.hwnd.filter(|_| !places.is_empty()) else {
        return vec![Vec::new(); places.len()];
    };
    match &app.menus {
        AppMenus::None => vec![Vec::new(); places.len()],
        AppMenus::Own(own) => {
            let at: Vec<u32> = places.iter().filter_map(|&place| Some(own.get(place)?.at)).collect();
            let asked = at.clone();
            within(PATIENCE, move || classic::rows(hwnd(id), &asked, true))
                .unwrap_or_else(|| classic::rows(hwnd(id), &at, false))
        }
        AppMenus::Listed(listed) => {
            let menus: Vec<_> = places.iter().filter_map(|&place| listed.menus().get(place)).collect();
            let commands: Vec<_> = menus.iter().flat_map(|menu| menu.office_commands()).collect();
            let known = (!commands.is_empty())
                .then(|| within(OFFICE_PATIENCE, move || office::ask(hwnd(id), &commands)))
                .flatten()
                .unwrap_or_default();
            menus.iter().map(|menu| menu.rows(lang, |name| known.get(name).cloned())).collect()
        }
    }
}

/// *Edit* for an app that says nothing: what every text field of Windows does.
pub(crate) fn plain_edit(lang: Language) -> Vec<AppMenuRow> {
    listed::PLAIN_EDIT.rows(lang, |_| None)
}

fn hwnd(id: WindowId) -> HWND {
    HWND(id.0 as usize as *mut c_void)
}

/// What `work` answers within `longest`, on a thread of its own: it waits for another program,
/// and the thread that asks draws the Dock. Too late, its answer is for nobody.
fn within<T: Send + 'static>(longest: Duration, work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let (answer, answered) = mpsc::channel();
    std::thread::Builder::new()
        .name("mako-app-menu".into())
        .spawn(move || {
            let _ = answer.send(work());
        })
        .ok()?;
    answered.recv_timeout(longest).ok()
}

#[cfg(test)]
pub(crate) mod testing {
    use shell_core::app_menus::{AppCommand, AppMenu, Key, KeyCombo};

    use super::*;

    /// Whether Mako keeps `keys` for itself, so that no app hears of them.
    pub(crate) fn is_makos(keys: KeyCombo) -> bool {
        let tiles = |key| shell_core::TileAction::ALL.iter().any(|&tile| crate::tiling::key_of(tile) == key);
        let mission_control = !keys.alt && !keys.shift && matches!(keys.key, Key::Up | Key::Down);
        keys.ctrl && (mission_control || (keys.alt && run::key_of(keys.key).is_some_and(tiles)))
    }

    /// The row called `label`, wherever it is in `menus`.
    pub(crate) fn row<'a>(menus: &'a [AppMenu], label: &str) -> &'a AppMenuRow {
        fn within<'a>(rows: &'a [AppMenuRow], name: &str) -> Option<&'a AppMenuRow> {
            rows.iter().find_map(|row| match row {
                AppMenuRow::Item { label, .. } if label == name => Some(row),
                AppMenuRow::Submenu { rows, .. } => within(rows, name),
                _ => None,
            })
        }
        menus.iter().find_map(|menu| within(&menu.rows, label)).unwrap_or_else(|| panic!("no {label}"))
    }

    /// The command of the row called `label`, which can be chosen.
    pub(crate) fn command(menus: &[AppMenu], label: &str) -> u32 {
        match row(menus, label) {
            AppMenuRow::Item { run: AppCommand::Command(command), enabled: true, .. } => *command,
            other => panic!("{other:?}"),
        }
    }

    pub(crate) fn is_on(menus: &[AppMenu], label: &str) -> bool {
        matches!(row(menus, label), AppMenuRow::Item { checked: true, .. })
    }

    pub(crate) fn can(menus: &[AppMenu], label: &str) -> bool {
        matches!(row(menus, label), AppMenuRow::Item { enabled: true, .. })
    }

    /// Every row says something, has keys that reach the app, and no two answer to the same.
    pub(crate) fn assert_sound(menus: &[AppMenu]) {
        fn each(rows: &[AppMenuRow], seen: &mut Vec<String>) {
            assert!(!rows.is_empty());
            for row in rows {
                match row {
                    AppMenuRow::Item { label, shortcut, run, .. } => {
                        assert!(!label.is_empty());
                        if let AppCommand::Keys(keys) = run {
                            assert!(run::key_of(keys.key).is_some(), "{label}");
                            assert!(!is_makos(*keys), "{label} is on keys of Mako's");
                        }
                        if let Some(keys) = shortcut {
                            assert!(!seen.contains(keys), "{label}: {keys} twice");
                            seen.push(keys.clone());
                        }
                    }
                    AppMenuRow::Submenu { label, rows } => {
                        assert!(!label.is_empty());
                        each(rows, seen);
                    }
                    AppMenuRow::Separator => {}
                }
            }
        }
        let mut seen = Vec::new();
        for menu in menus {
            assert!(!menu.title.is_empty());
            each(&menu.rows, &mut seen);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_that_hangs_costs_no_more_than_the_wait() {
        let began = std::time::Instant::now();
        let hung = within(Duration::from_millis(20), || std::thread::sleep(Duration::from_millis(400)));
        assert!(hung.is_none());
        assert!(began.elapsed() < Duration::from_millis(300));
        assert_eq!(within(Duration::from_secs(5), || 7), Some(7));
    }
}
