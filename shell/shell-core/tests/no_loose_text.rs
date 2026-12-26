//! Everything Mako says comes from the catalog (`shell_core::i18n`), so that it can be said in
//! another language. This reads the sources of what draws text and fails on words written there.

use std::path::{Path, PathBuf};

/// What draws text, under `shell/`. A folder stands for every non-test file in it.
const SOURCES: [&str; 50] = [
    "calc-core/src",
    "desktop-ui/src/labels.rs",
    "desktop-ui/src/menu.rs",
    "desktop-ui/src/scene.rs",
    "desktop-ui/src/stacks.rs",
    "desktop-ui/src/ui.rs",
    "finder-core/src/format.rs",
    "finder-core/src/model.rs",
    "finder-core/src/state.rs",
    "finder-core/src/tags.rs",
    "finder-render/src/finder_renderer.rs",
    "finder-render/src/quick_look.rs",
    "finder-ui/src/controller.rs",
    "platform-windows/src/activity",
    "platform-windows/src/alerts/banner.rs",
    "platform-windows/src/calendar",
    "platform-windows/src/calculator",
    "platform-windows/src/custom_icons.rs",
    "platform-windows/src/control_center/detail.rs",
    "platform-windows/src/control_center/draw.rs",
    "platform-windows/src/control_center/flow.rs",
    "platform-windows/src/control_center/mod.rs",
    "platform-windows/src/desktop/app.rs",
    "platform-windows/src/desktop/files.rs",
    "platform-windows/src/desktop/quick_look.rs",
    "platform-windows/src/desktop/shell_open.rs",
    "platform-windows/src/finder_window.rs",
    "platform-windows/src/glass_menu.rs",
    "platform-windows/src/glass_panels",
    "platform-windows/src/hud/mod.rs",
    "platform-windows/src/hud/render.rs",
    "platform-windows/src/island",
    "platform-windows/src/launcher",
    "platform-windows/src/launcher_panel.rs",
    "platform-windows/src/media/ui",
    "platform-windows/src/menu_bar_controller.rs",
    "platform-windows/src/menu_bar_window.rs",
    "platform-windows/src/mission_control",
    "platform-windows/src/notes",
    "platform-windows/src/settings",
    "platform-windows/src/sonari",
    "platform-windows/src/stack_panel.rs",
    "platform-windows/src/switcher",
    "platform-windows/src/title_strip/mod.rs",
    "platform-windows/src/title_strip/paint.rs",
    "platform-windows/src/title_strip/pointer.rs",
    "shell-core/src/appearance.rs",
    "shell-core/src/display.rs",
    "shell-core/src/dock_visibility.rs",
    "shell-core/src/menu_bar.rs",
];

/// What reads the same in every language: names, formats and units.
const NAMES: [&str; 38] = [
    "Mako",
    "Mako Shell",
    "Mako Finder",
    "MakoShell",
    "OneDrive",
    "WebP",
    "WebM",
    "QuickTime",
    "Rust",
    "TypeScript",
    "JavaScript",
    "Python",
    "PowerShell",
    "Shell",
    "Word",
    "Markdown",
    "Enter",
    "7-Zip",
    "Finder",
    "PID {}",
    "PID {pid}",
    "{} \u{b7} PID {}",
    "{} (PID {})",
    "{} min",
    "{mins} min",
    // Folders on disk.
    "program files",
    "program files (x86)",
    "$Recycle.Bin",
    // What tools call a file with a picture of the screen.
    "screen shot",
    "captura de tela",
    "captura da tela",
    "captura de ecr\u{e3}",
    // In a frame log.
    "fade out",
    "applying the preferences",
    "a look at a bar",
    "zooming a window",
    "the text cursor",
    "what is in a bar",
];

/// Calls whose text goes to a log, a panic or Windows, not to the screen.
const NOT_SHOWN: [&str; 21] = [
    "eprintln!",
    "println!",
    "panic!",
    "unreachable!",
    "assert",
    "expect(",
    "context(",
    "diag_log(",
    "log(",
    "slow(",
    "win_err(",
    "PortError",
    "w!(",
    "s!(",
    ".name(",
    "to_wide_null(",
    // A folder on disk.
    "user_folder(",
    // A file or folder within a path.
    ".join(",
    // A DevTools protocol method's name.
    "devtools(",
    // What the Chrome Web Store's page reads back, in Chrome's own words.
    "store_words(",
    // Test-only fixture values.
    "cfg!(test)",
];

#[test]
fn what_is_drawn_takes_its_words_from_the_catalog() {
    let shell = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut loose = Vec::new();
    for source in SOURCES {
        for file in rust_files(&shell.join(source)) {
            let code = std::fs::read_to_string(&file).unwrap();
            let name = file.strip_prefix(shell).unwrap().display().to_string();
            for (line, text) in loose_texts(&code) {
                loose.push(format!("{name}:{line}: {text:?}"));
            }
        }
    }
    assert!(
        loose.is_empty(),
        "text outside the catalog; add it to shell-core/src/i18n:\n{}",
        loose.join("\n")
    );
}

#[test]
fn the_guard_tells_words_on_screen_from_the_rest() {
    let found = |code: &str| -> Vec<String> {
        loose_texts(code)
            .into_iter()
            .map(|(_, text)| text)
            .collect()
    };
    assert_eq!(found(r#"draw("Open Folder");"#), ["Open Folder"]);
    assert_eq!(found(r#"draw("Busca");"#), ["Busca"]);
    assert_eq!(
        found(r#"draw(format!("{count} of {total} items"));"#),
        ["{count} of {total} items"]
    );
    // A quote as a char, or an escaped one, does not turn code into text.
    assert_eq!(found(r#"if c == '"' { draw("Say \"Hi\" now"); }"#).len(), 1);
    assert!(found(r#"draw(t.open); // "Not this""#).is_empty());
    assert!(found(r#"eprintln!("Could not draw");"#).is_empty());
    assert!(found("eprintln!(\n    \"Could not draw\",\n);").is_empty());
    assert!(
        found(r#"item("Ctrl+Shift+N"); draw("{h}:{m} {suffix}"); find("ms-settings:");"#)
            .is_empty()
    );
    assert!(found("#[cfg(test)]\nmod tests { const A: &str = \"Only a test\"; }").is_empty());
}

fn rust_files(path: &Path) -> Vec<PathBuf> {
    if path.is_file() {
        return vec![path.to_path_buf()];
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(path)
        .unwrap_or_else(|err| panic!("{}: {err}", path.display()))
        .flat_map(|entry| rust_files(&entry.unwrap().path()))
        .filter(|file| {
            file.extension().is_some_and(|ext| ext == "rs")
                && !file
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| {
                        n == "tests.rs" || n == "snapshots.rs" || n.ends_with("_tests.rs")
                    })
        })
        .collect();
    files.sort();
    files
}

/// The texts in `code` (tests aside) that read as words for the screen, with their lines.
fn loose_texts(code: &str) -> Vec<(usize, String)> {
    let code = code.replace("\r\n", "\n");
    let code = code.split("#[cfg(test)]\n").next().unwrap_or_default();
    literals(code)
        .into_iter()
        .filter(|&(start, ref text)| reads_as_words(text) && !is_not_shown(&code[..start]))
        .map(|(start, text)| (code[..start].matches('\n').count() + 1, text))
        .collect()
}

/// Every string literal of `code` and where it starts.
fn literals(code: &str) -> Vec<(usize, String)> {
    let bytes = code.as_bytes();
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let rest = &code[at..];
        if rest.starts_with("//") {
            at += rest.find('\n').unwrap_or(rest.len());
        } else if let Some(raw) = rest.strip_prefix("r#\"") {
            let end = raw.find("\"#").unwrap_or(raw.len());
            found.push((at, raw[..end].to_string()));
            at += 3 + end + 2;
        } else if let Some(raw) = rest.strip_prefix("r\"") {
            let end = raw.find('"').unwrap_or(raw.len());
            found.push((at, raw[..end].to_string()));
            at += 2 + end + 1;
        } else if rest.starts_with("'\"'") || rest.starts_with("'\\\"'") {
            at += 1 + rest[1..].find('\'').unwrap_or(0) + 1;
        } else if bytes[at] == b'"' {
            let mut end = 1;
            while end < rest.len() && rest.as_bytes()[end] != b'"' {
                end += if rest.as_bytes()[end] == b'\\' { 2 } else { 1 };
            }
            let end = end.min(rest.len());
            found.push((at, rest[1..end].to_string()));
            at += end + 1;
        } else {
            at += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    found
}

/// Whether `text` has a word for someone to read, once its `{}` are gone.
fn reads_as_words(text: &str) -> bool {
    if NAMES.contains(&text) || is_shortcut(text) {
        return false;
    }
    let mut plain = String::new();
    let mut depth = 0;
    for ch in text.replace("\\\"", "'").replace("\\n", " ").chars() {
        match ch {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ if depth == 0 => plain.push(ch),
            _ => {}
        }
    }
    // Paths, window classes, internal cache keys, settings keys and links.
    if plain.starts_with('?')
        || plain.contains(['\\', '/', '_', '#', '='])
        || plain.contains("::")
        || plain.contains(':')
    {
        return false;
    }
    let words: Vec<&str> = plain
        .split(|ch: char| !ch.is_alphabetic())
        .filter(|word| word.chars().count() > 2)
        .collect();
    let capital = |word: &&str| {
        let mut chars = word.chars();
        chars.next().is_some_and(char::is_uppercase) && chars.all(char::is_lowercase)
    };
    words.iter().any(capital)
        || (words.len() > 1 && plain.contains(' '))
        || (!words.is_empty() && text.contains('{') && plain.contains(' '))
}

fn is_shortcut(text: &str) -> bool {
    ["Ctrl", "Shift", "Alt", "Win"]
        .iter()
        .any(|key| text.starts_with(key) && text.contains('+'))
        || matches!(text, "Del" | "Esc" | "Shift")
}

/// Whether the text that starts after `before` goes to a log or to Windows: the call it is in
/// is on its own line or on the one above.
fn is_not_shown(before: &str) -> bool {
    let mut lines = before.rsplit('\n');
    let own = lines.next().unwrap_or_default();
    let call = if own.trim().is_empty() {
        lines.next().unwrap_or_default()
    } else {
        own
    };
    NOT_SHOWN.iter().any(|name| call.contains(name))
}
