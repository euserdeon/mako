use crate::window::WindowInfo;

/// System shell chrome, menus, and XAML popup classes that must never appear as Dock apps.
const IGNORED_CLASS_NAMES: &[&str] = &[
    "Progman",
    "WorkerW",
    "MakoDesktopWindow",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "NotifyIconOverflowWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "Windows.UI.Core.CoreWindow",
    "ForegroundStaging",
    "ApplicationManager_DesktopShellWindow",
    "MakoShellDockWindow",
    // Classic Win32 & Windows 11 XAML context menus, flyouts, dropdowns, and tooltips:
    "#32768",
    "#32769",
    "Xaml_WindowedPopupClass",
    "Microsoft.UI.Content.PopupWindowSiteBridge",
    "Windows.UI.Input.InputSite.WindowClass",
    "PopupHost",
    "tooltips_class32",
    "SysShadow",
    "ComboLBox",
    "DropDown",
    "BaseBar",
    "MenuSite",
    "MultitaskingViewFrame",
    "Shell_InputSwitchTopLevelWindow",
    "TaskListThumbnailWnd",
];

/// Built-in Windows shell host executables (Start, Search, Emoji/IME, Widgets, Snipping overlay)
/// whose transient overlay windows must never appear as Dock apps.
const IGNORED_APP_IDS: &[&str] = &[
    "startmenuexperiencehost",
    "searchhost",
    "searchapp",
    "shellexperiencehost",
    "textinputhost",
    "lockapp",
    "widgets",
    "screenclippinghost",
    "crossdeviceresume",
    "systemsettingsbroker",
    "applicationframehost",
];

/// Decides whether a top-level native window belongs on the Dock.
///
/// Mirrors Windows taskbar eligibility rules while excluding cloaked UWP/VirtualDesktop
/// windows, toolbars, context menus (`#32768`, `Xaml_WindowedPopupClass`), shell overlays,
/// bare popups, owned dialogs, and the shell process itself. A dialog (`#32770`) with no owner
/// is an app's window like any other: the main window of many installers is one.
pub fn should_show_in_dock(win: &WindowInfo, shell_pid: u32) -> bool {
    if win.pid == shell_pid {
        return false;
    }
    if !win.is_visible || win.is_cloaked {
        return false;
    }
    if win.title.trim().is_empty() {
        return false;
    }
    if IGNORED_CLASS_NAMES
        .iter()
        .any(|&cls| win.class_name.eq_ignore_ascii_case(cls))
    {
        return false;
    }
    // Reject Windows 11 XAML popup/menu classes by substring as well.
    let cls_lower = win.class_name.to_ascii_lowercase();
    if cls_lower.contains("popup") || cls_lower.contains("tooltip") || cls_lower.contains("menu") {
        return false;
    }
    if IGNORED_APP_IDS
        .iter()
        .any(|&id| win.app_id.eq_ignore_ascii_case(id))
    {
        return false;
    }
    // For `explorer.exe`, ONLY real File Explorer folder windows (`CabinetWClass` / `ExploreWClass`)
    // belong on the Dock — never desktop menus, flyouts, or shell helper windows!
    if win.app_id.eq_ignore_ascii_case("explorer")
        && !win.class_name.eq_ignore_ascii_case("CabinetWClass")
        && !win.class_name.eq_ignore_ascii_case("ExploreWClass")
    {
        return false;
    }
    if win.is_app_window {
        return true;
    }
    if win.is_tool_window || win.has_owner || win.is_no_activate || win.is_bare_popup {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::window::WindowId;

    fn base_window() -> WindowInfo {
        WindowInfo {
            id: WindowId(1),
            title: "Untitled - Notepad".to_string(),
            exe_path: r"C:\Windows\System32\notepad.exe".to_string(),
            app_id: "notepad".to_string(),
            class_name: "Notepad".to_string(),
            pid: 4242,
            is_visible: true,
            is_minimized: false,
            is_focused: false,
            is_tool_window: false,
            is_app_window: false,
            is_cloaked: false,
            has_owner: false,
            is_no_activate: false,
            is_bare_popup: false,
            is_topmost: false,
        }
    }

    #[test]
    fn policy_table_filters_non_dock_windows() {
        let shell_pid = 999;

        type PolicyCase = (&'static str, fn(&mut WindowInfo), bool);
        let cases: &[PolicyCase] = &[
            ("normal visible app", |_| {}, true),
            ("minimized app stays in dock", |w| w.is_minimized = true, true),
            ("hidden window excluded", |w| w.is_visible = false, false),
            ("cloaked window excluded", |w| w.is_cloaked = true, false),
            ("empty title excluded", |w| w.title = "   ".to_string(), false),
            ("shell own pid excluded", |w| w.pid = 999, false),
            ("tool window excluded", |w| w.is_tool_window = true, false),
            (
                "tool window with WS_EX_APPWINDOW included",
                |w| {
                    w.is_tool_window = true;
                    w.is_app_window = true;
                },
                true,
            ),
            ("owned dialog excluded", |w| w.has_owner = true, false),
            (
                "owned window with WS_EX_APPWINDOW included",
                |w| {
                    w.has_owner = true;
                    w.is_app_window = true;
                },
                true,
            ),
            ("no-activate overlay excluded", |w| w.is_no_activate = true, false),
            ("bare popup menu excluded", |w| w.is_bare_popup = true, false),
            (
                "classic Win32 right-click menu #32768 excluded",
                |w| w.class_name = "#32768".to_string(),
                false,
            ),
            (
                "dialog of its own, as an installer's, included",
                |w| w.class_name = "#32770".to_string(),
                true,
            ),
            (
                "dialog of another window excluded",
                |w| {
                    w.class_name = "#32770".to_string();
                    w.has_owner = true;
                },
                false,
            ),
            (
                "dialog drawn as a palette excluded",
                |w| {
                    w.class_name = "#32770".to_string();
                    w.is_tool_window = true;
                },
                false,
            ),
            (
                "Explorer's own dialogs excluded",
                |w| {
                    w.class_name = "#32770".to_string();
                    w.app_id = "explorer".to_string();
                },
                false,
            ),
            (
                "Windows 11 white XAML right-click menu excluded",
                |w| w.class_name = "Xaml_WindowedPopupClass".to_string(),
                false,
            ),
            (
                "ShellExperienceHost flyout excluded",
                |w| w.app_id = "shellexperiencehost".to_string(),
                false,
            ),
            (
                "explorer non-folder helper excluded",
                |w| {
                    w.app_id = "explorer".to_string();
                    w.class_name = "DesktopWindowXamlSource".to_string();
                },
                false,
            ),
            (
                "real File Explorer folder window included",
                |w| {
                    w.app_id = "explorer".to_string();
                    w.class_name = "CabinetWClass".to_string();
                },
                true,
            ),
            (
                "explorer taskbar class excluded",
                |w| w.class_name = "Shell_TrayWnd".to_string(),
                false,
            ),
            (
                "desktop Progman excluded",
                |w| w.class_name = "Progman".to_string(),
                false,
            ),
        ];

        for &(label, mutate, expected) in cases {
            let mut win = base_window();
            mutate(&mut win);
            assert_eq!(
                should_show_in_dock(&win, shell_pid),
                expected,
                "case failed: {label}"
            );
        }
    }
}
