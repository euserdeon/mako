//! Which of the apps with a list a window is of.
//!
//! Two are told by what they are, so that any browser or editor made of the same is known too: a
//! browser made of Chromium is one Windows has among its browsers and draws in a window of
//! Chromium's, and an editor made of VS Code has its editor beside its program.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use shell_core::WindowInfo;
use shell_core::app_menus::ListedApp;
use windows::core::{PCWSTR, w};

use crate::installed_apps::texts_under;

/// The class of the windows of Chromium, and of all that is made with Electron.
const CHROMIUM_WINDOW: &str = "Chrome_WidgetWin_1";

pub(super) fn listed_app(window: &WindowInfo) -> Option<ListedApp> {
    static KNOWN: OnceLock<Mutex<HashMap<String, Option<ListedApp>>>> = OnceLock::new();
    // A site put up as an app is of the browser, but has no tabs nor bookmarks.
    if window.app_id.to_ascii_lowercase().contains("_crx_") {
        return None;
    }
    let mut known = KNOWN.get_or_init(Default::default).lock().ok()?;
    let key = format!("{}|{}", window.class_name, window.exe_path.to_ascii_lowercase());
    *known.entry(key).or_insert_with(|| {
        let program = Path::new(&window.exe_path);
        if window.class_name == CHROMIUM_WINDOW {
            if browsers().iter().any(|browser| browser.eq_ignore_ascii_case(&window.exe_path)) {
                return Some(ListedApp::Chromium);
            }
            if holds_the_editor(program) {
                return Some(ListedApp::CodeEditor);
            }
        }
        ListedApp::of_program(program.file_stem()?.to_str()?)
    })
}

/// The programs Windows has as browsers.
fn browsers() -> Vec<String> {
    let commands = texts_under(
        w!(r"Software\Clients\StartMenuInternet"),
        r"\shell\open\command",
        &[PCWSTR::null()],
    );
    commands.iter().filter_map(|command| program_of(command)).collect()
}

/// The program a command starts: what is between quotes, or all of it.
fn program_of(command: &str) -> Option<String> {
    let command = command.trim();
    let program = match command.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next()?,
        None => command,
    };
    (!program.is_empty()).then(|| program.to_string())
}

/// Whether the editor of VS Code is beside `program`, or in the folder of its version.
fn holds_the_editor(program: &Path) -> bool {
    const EDITOR: &str = r"resources\app\out\vs";
    let Some(folder) = program.parent().filter(|folder| !folder.as_os_str().is_empty()) else {
        return false;
    };
    // Not over the network: this is on the way to showing the bar.
    if folder.to_string_lossy().starts_with(r"\\") {
        return false;
    }
    folder.join(EDITOR).is_dir()
        || std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .take(200)
            .any(|entry| entry.path().join(EDITOR).is_dir())
}

#[cfg(test)]
mod tests {
    use shell_core::WindowId;

    use super::*;

    fn window(exe: &str, class: &str, app: &str) -> WindowInfo {
        WindowInfo {
            id: WindowId(1),
            title: String::new(),
            exe_path: exe.into(),
            app_id: app.into(),
            class_name: class.into(),
            pid: 1,
            is_visible: true,
            is_minimized: false,
            is_focused: true,
            is_tool_window: false,
            is_app_window: true,
            is_cloaked: false,
            has_owner: false,
            is_no_activate: false,
            is_bare_popup: false,
            is_topmost: false,
        }
    }

    #[test]
    fn a_command_is_told_from_what_it_is_started_with() {
        assert_eq!(program_of(r#""C:\B B\b.exe" --x"#).as_deref(), Some(r"C:\B B\b.exe"));
        assert_eq!(program_of(r"C:\B\b.exe").as_deref(), Some(r"C:\B\b.exe"));
        assert_eq!(program_of("  "), None);
    }

    #[test]
    fn an_editor_is_known_by_what_is_beside_it() {
        let folder = std::env::temp_dir().join(format!("mako-editor-{}", std::process::id()));
        for (n, inside) in [r"resources\app\out\vs", r"0a1b\resources\app\out\vs"].iter().enumerate() {
            let home = folder.join(n.to_string());
            std::fs::create_dir_all(home.join(inside)).unwrap();
            let program = home.join("whatever.exe");
            let found = listed_app(&window(program.to_str().unwrap(), CHROMIUM_WINDOW, ""));
            assert_eq!(found, Some(ListedApp::CodeEditor));
        }
        let other = folder.join("other.exe");
        assert_eq!(listed_app(&window(other.to_str().unwrap(), "Other", "")), None);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_site_put_up_as_an_app_is_no_browser() {
        let site = window(r"C:\F\firefox.exe", "MozillaWindowClass", "Browser._crx_abc");
        assert_eq!(listed_app(&site), None);
        let browser = window(r"C:\F\firefox.exe", "MozillaWindowClass", "308046B0AF4A39CB");
        assert_eq!(listed_app(&browser), Some(ListedApp::Firefox));
    }
}
