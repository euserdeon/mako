//! What was typed, as a command of the closed list. There is no way to type anything else: what
//! does not name one is not sent.

use shell_core::SettingsPage;
use shell_ipc::control::{ControlCommand, DockHold, MAX_TRACE_SECONDS, SwitcherStep, WindowAction};

/// The command `words` name, or `None`.
pub fn command(words: &[&str]) -> Option<ControlCommand> {
    use ControlCommand as C;
    let (words, display) = without_display(words)?;
    let command = match words[..] {
        ["status"] => C::Status {},
        ["threads"] => C::Threads {},
        ["quit"] => C::Quit {},
        ["restart"] => C::Restart { without_admin: false },
        ["restart", "--without-admin"] => C::Restart { without_admin: true },
        ["mission", way] => C::MissionControl { open: opens(way)? },
        ["launcher", way] => {
            let open = opens(way)?;
            return (open || display.is_none()).then_some(C::Launcher { open, display });
        }
        ["switcher", "open"] => {
            return Some(C::Switcher { step: SwitcherStep::Open, display });
        }
        ["switcher", step] => {
            let step = match step {
                "next" => SwitcherStep::Next,
                "previous" => SwitcherStep::Previous,
                "pick" => SwitcherStep::Pick,
                "close" => SwitcherStep::Close,
                _ => return None,
            };
            C::Switcher { step, display: None }
        }
        ["settings", way] => C::Settings { open: opens(way)?, page: None },
        ["settings", "open", page] => C::Settings { open: true, page: Some(page_named(page)?) },
        ["calculator", way] => C::Calculator { open: opens(way)? },
        ["window", action, hwnd] => {
            let action = match action {
                "activate" => WindowAction::Activate,
                "minimize" => WindowAction::Minimize,
                "restore" => WindowAction::Restore,
                _ => return None,
            };
            C::Window { action, hwnd: number(hwnd).filter(|hwnd| *hwnd != 0)? }
        }
        ["dock", hold] => {
            let hold = match hold {
                "show" => DockHold::Show,
                "hide" => DockHold::Hide,
                "auto" => DockHold::Auto,
                _ => return None,
            };
            C::Dock { hold }
        }
        ["trace", seconds] => {
            let seconds = seconds.parse().ok()?;
            (1..=MAX_TRACE_SECONDS).contains(&seconds).then_some(C::Trace { seconds })?
        }
        _ => return None,
    };
    // Only what is open somewhere takes one.
    display.is_none().then_some(command)
}

fn opens(way: &str) -> Option<bool> {
    match way {
        "open" => Some(true),
        "close" => Some(false),
        _ => None,
    }
}

/// `words` without `--display N`, and N.
fn without_display<'a>(words: &[&'a str]) -> Option<(Vec<&'a str>, Option<u8>)> {
    let Some(at) = words.iter().position(|word| *word == "--display") else {
        return Some((words.to_vec(), None));
    };
    let display = words.get(at + 1)?.parse().ok()?;
    let left = [&words[..at], &words[at + 2..]].concat();
    Some((left, Some(display)))
}

/// A page by the name Mako itself has for it (`desktop_dock`, or `desktop-dock`).
fn page_named(name: &str) -> Option<SettingsPage> {
    serde_json::from_value(name.replace('-', "_").into()).ok()
}

/// A window's number as it is usually written: in tens, or in sixteens after `0x`.
fn number(word: &str) -> Option<u64> {
    match word.strip_prefix("0x").or_else(|| word.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => word.parse().ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(line: &str) -> Option<ControlCommand> {
        command(&line.split(' ').collect::<Vec<_>>())
    }

    #[test]
    fn each_command_is_typed_as_the_usage_says() {
        use ControlCommand as C;
        let open = |display| C::Switcher { step: SwitcherStep::Open, display };
        for (line, expected) in [
            ("status", C::Status {}),
            ("threads", C::Threads {}),
            ("quit", C::Quit {}),
            ("restart", C::Restart { without_admin: false }),
            ("restart --without-admin", C::Restart { without_admin: true }),
            ("mission open", C::MissionControl { open: true }),
            ("mission close", C::MissionControl { open: false }),
            ("launcher open", C::Launcher { open: true, display: None }),
            ("launcher open --display 1", C::Launcher { open: true, display: Some(1) }),
            ("launcher close", C::Launcher { open: false, display: None }),
            ("switcher open", open(None)),
            ("switcher --display 0 open", open(Some(0))),
            ("switcher pick", C::Switcher { step: SwitcherStep::Pick, display: None }),
            ("settings open", C::Settings { open: true, page: None }),
            (
                "settings open desktop-dock",
                C::Settings { open: true, page: Some(SettingsPage::DesktopDock) },
            ),
            ("settings close", C::Settings { open: false, page: None }),
            ("calculator open", C::Calculator { open: true }),
            ("calculator close", C::Calculator { open: false }),
            ("window minimize 0x1A", C::Window { action: WindowAction::Minimize, hwnd: 26 }),
            ("window activate 26", C::Window { action: WindowAction::Activate, hwnd: 26 }),
            ("dock hide", C::Dock { hold: DockHold::Hide }),
            ("trace 60", C::Trace { seconds: 60 }),
        ] {
            assert_eq!(typed(line), Some(expected), "{line}");
        }
    }

    #[test]
    fn anything_else_is_not_sent() {
        for line in [
            "",
            "run notepad.exe",
            "restart C:\\other.exe",
            "restart --config x.json",
            "quit now",
            "status --display 0",
            "launcher close --display 0",
            "launcher open --display",
            "launcher open --display -1",
            "launcher open --display 256",
            "switcher next --display 0",
            "settings open C:\\x",
            "settings close general",
            "calculator",
            "calculator run",
            "calculator open --display 0",
            "calculator open 1+1",
            "window close 26",
            "window activate 0",
            "window activate explorer",
            "dock away",
            "trace 0",
            "trace 61",
        ] {
            assert_eq!(typed(line), None, "{line}");
        }
    }
}
