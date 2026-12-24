//! The menus of real apps, on a desktop no one sees. Not part of a normal run.
//!
//! `MAKO_MENU_APP=<command line> [MAKO_MENU_RUN=<row>] [MAKO_MENU_ASK=<commands of Office>]
//! cargo test -p platform-windows real_menus_of_an_app -- --ignored --nocapture`

use std::collections::HashSet;
use std::process::Command;
use std::time::Instant;

use shell_core::app_menus::{AppCommand, bar_menus};
use shell_ports::WindowTracker;
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    BM_CLICK, FindWindowExW, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
};
use windows::core::{PCWSTR, w};

use super::*;

/// The windows of this desktop, as the shell sees them.
fn windows() -> Vec<WindowInfo> {
    crate::tracker::Win32WindowTracker.list_windows().unwrap_or_default()
}

fn say(rows: &[AppMenuRow], depth: usize, total: &mut usize) {
    for row in rows {
        match row {
            AppMenuRow::Separator => {}
            AppMenuRow::Submenu { label, rows } => {
                println!("{}{label} >", "    ".repeat(depth));
                say(rows, depth + 1, total);
            }
            AppMenuRow::Item { label, shortcut, checked, enabled, .. } => {
                *total += 1;
                let marks = [(*checked, " [on]"), (!enabled, " [off]")].map(|(is, mark)| if is { mark } else { "" });
                println!("{}{label}{}  {}", "    ".repeat(depth), marks.concat(), shortcut.as_deref().unwrap_or(""));
            }
        }
    }
}

fn find(rows: &[AppMenuRow], name: &str) -> Option<AppCommand> {
    rows.iter().find_map(|row| match row {
        AppMenuRow::Item { label, run, .. } if label == name => Some(run.clone()),
        AppMenuRow::Submenu { rows, .. } => find(rows, name),
        _ => None,
    })
}

#[test]
#[ignore = "opens another program"]
fn real_menus_of_an_app() {
    use std::os::windows::process::CommandExt;

    let Ok(line) = std::env::var("MAKO_MENU_APP") else { return };
    let (program, rest) = match line.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"').unwrap(),
        None => line.split_once(' ').unwrap_or((&line, "")),
    };
    let before: HashSet<_> = windows().iter().map(|window| window.id).collect();
    let mut app = Command::new(program).raw_arg(rest).spawn().expect("it starts");
    let began = Instant::now();
    let mut found = None;
    while began.elapsed() < Duration::from_secs(20) && found.is_none() {
        std::thread::sleep(Duration::from_millis(250));
        found = windows()
            .into_iter()
            .filter(|window| !before.contains(&window.id))
            .find(|window| window.class_name != "#32770" && !matches!(menus_of(window), AppMenus::None));
    }
    let Some(window) = found else {
        let there: Vec<_> = windows().into_iter().map(|w| (w.title, w.class_name)).collect();
        let _ = app.kill();
        panic!("no window with menus: {there:?}");
    };
    // What it asks as it starts, whether it is to be the default for its files, is told no.
    for _ in 0..8 {
        std::thread::sleep(Duration::from_millis(500));
        let mut dialog = None;
        // SAFETY: Looks through the dialogs of this desktop, one after the other.
        while let Ok(next) = unsafe { FindWindowExW(None, dialog, w!("#32770"), PCWSTR::null()) } {
            dialog = Some(next);
            let mut owner = 0;
            // SAFETY: Only asks whose window it is. Another program's is not touched.
            unsafe { GetWindowThreadProcessId(next, Some(&mut owner)) };
            if owner != window.pid {
                continue;
            }
            // SAFETY: Its second button, "No", pressed as an assistant would; one it lacks is an error.
            let no = unsafe {
                FindWindowExW(dialog, None, w!("Button"), PCWSTR::null())
                    .and_then(|yes| FindWindowExW(dialog, Some(yes), w!("Button"), PCWSTR::null()))
            };
            if let Ok(no) = no {
                println!("it asked something, and was told no");
                // SAFETY: A message with nothing in it.
                let _ = unsafe { PostMessageW(Some(no), BM_CLICK, WPARAM(0), LPARAM(0)) };
            }
        }
    }
    // It goes on filling them in for a while.
    std::thread::sleep(Duration::from_secs(3));
    let menus = menus_of(&window);
    println!("{} ({}) {}", window.title, window.class_name, match &menus {
        AppMenus::Own(_) => "says its own".to_string(),
        other => format!("{other:?}"),
    });
    let info = ActiveAppInfo {
        hwnd: Some(window.id),
        pid: window.pid,
        is_finder_or_desktop: false,
        menus,
        ..ActiveAppInfo::default()
    };
    let titles: Vec<_> = bar_menus(&info, Language::PtBr).into_iter().map(|menu| menu.title).collect();
    println!("bar: {titles:?}");
    let count = match &info.menus {
        AppMenus::Own(own) => own.len(),
        AppMenus::Listed(listed) => listed.menus().len(),
        AppMenus::None => 0,
    };
    let (mut slowest, mut total, mut chosen) = (Duration::ZERO, 0, None);
    let wanted = std::env::var("MAKO_MENU_RUN").ok();
    for place in 0..count {
        let asked = Instant::now();
        let rows = rows_of(&info, &[place], Language::PtBr).remove(0);
        slowest = slowest.max(asked.elapsed());
        println!("== {}", titles.get(place).map_or("?", String::as_str));
        say(&rows, 1, &mut total);
        chosen = chosen.or_else(|| find(&rows, wanted.as_deref()?));
    }
    println!("{total} rows, the slowest menu in {slowest:?}");
    if let AppMenus::Listed(listed) = &info.menus {
        let commands: Vec<_> = listed.menus().iter().flat_map(|menu| menu.office_commands()).collect();
        if !commands.is_empty() {
            let known = office::ask(hwnd(window.id), &commands);
            let unknown: Vec<_> = commands.iter().filter(|name| !known.contains_key(*name)).collect();
            if let Ok(names) = std::env::var("MAKO_MENU_ASK") {
                let names: Vec<&'static str> = names.leak().split(',').collect();
                println!("asked: {:?}", office::ask(hwnd(window.id), &names));
            }
            println!("Office knows {} of {}, not {unknown:?}", known.len(), commands.len());
        }
    }
    if let Some(name) = wanted {
        run(window.id, chosen.unwrap_or_else(|| panic!("no {name}")));
        std::thread::sleep(Duration::from_secs(3));
        let after: Vec<_> = windows().into_iter().map(|w| w.title).collect();
        println!("after {name}: {after:?}");
        for place in 0..count {
            let rows = rows_of(&info, &[place], Language::PtBr).remove(0);
            let on = |row: &&AppMenuRow| matches!(row, AppMenuRow::Item { checked: true, .. });
            rows.iter().filter(on).for_each(|row| println!("now on: {row:?}"));
        }
    }
    // It is asked to close, so that it leaves nothing half done.
    for own in windows().into_iter().filter(|own| own.pid == window.pid) {
        // SAFETY: What its own close button sends.
        let _ = unsafe { PostMessageW(Some(hwnd(own.id)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
    }
    let asked = Instant::now();
    while asked.elapsed() < Duration::from_secs(6) && matches!(app.try_wait(), Ok(None)) {
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = app.kill();
}
