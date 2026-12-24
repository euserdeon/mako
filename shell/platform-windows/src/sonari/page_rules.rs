//! What every page goes by that only an extension may have the engine do: no letters smaller than
//! the settings say, and no cookies at all. Sonari's own small extension says it as it is put in,
//! and the engine keeps to it from then on, the pages that are open too. It has nothing that runs:
//! with neither asked for it is taken out, and with it what it said.

use std::path::{Path, PathBuf};

use serde_json::json;
use shell_core::sonari::settings::SonariSettings;

/// What pages go by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Rules {
    pub least_font: u32,
    pub no_cookies: bool,
}

/// Raised when what the extension does with the same rules changes.
const MADE: u32 = 1;

impl Rules {
    pub(super) fn of(set: &SonariSettings) -> Self {
        Self { least_font: u32::from(set.least_font), no_cookies: set.block_cookies }
    }

    pub(super) fn any(self) -> bool {
        self != Self::default()
    }

    /// What an extension made of these is known by.
    pub(super) fn mark(self) -> String {
        format!("{MADE}-{}-{}", self.least_font, u32::from(self.no_cookies))
    }

    /// What the extension does, once.
    fn script(self) -> String {
        let font = match self.least_font {
            0 => "chrome.fontSettings.clearMinimumFontSize()".to_string(),
            size => format!("chrome.fontSettings.setMinimumFontSize({{ pixelSize: {size} }})"),
        };
        let cookies = if self.no_cookies {
            r#"chrome.contentSettings.cookies.set({ primaryPattern: "<all_urls>", setting: "block" })"#
        } else {
            "chrome.contentSettings.cookies.clear({})"
        };
        format!("{font};\n{cookies};\n")
    }
}

/// Where the extension is, beside the pages' own data.
pub(super) fn folder() -> PathBuf {
    super::web::data_folder().with_file_name("SonariRules")
}

/// Writes the extension that says `rules`.
pub(super) fn write(folder: &Path, rules: Rules) -> std::io::Result<()> {
    let manifest = json!({
        "manifest_version": 3,
        "name": "sonari-rules",
        // Another version is another worker: the engine never goes by the one it knew.
        "version": format!("{MADE}.{}.{}", rules.least_font, u32::from(rules.no_cookies)),
        "permissions": ["contentSettings", "fontSettings"],
        "background": { "service_worker": "rules.js" },
    });
    super::guard::put(&folder.join("rules.js"), rules.script().as_bytes())?;
    super::guard::put(&folder.join("manifest.json"), manifest.to_string().as_bytes())
}

fn mark_of(profile: &str) -> String {
    let plain = !profile.is_empty() && profile.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    format!("installed-{}.txt", if plain { profile } else { "first" })
}

/// The name `profile` has for the extension, and the mark of what it was made of there.
pub(super) fn installed(folder: &Path, profile: &str) -> Option<(String, String)> {
    let text = std::fs::read_to_string(folder.join(mark_of(profile))).ok()?;
    let (id, mark) = text.trim().split_once(' ')?;
    Some((id.to_string(), mark.to_string()))
}

/// `profile` has the extension as `id`, made of `mark`; with none, it has it no more.
pub(super) fn set_installed(folder: &Path, profile: &str, has: Option<(&str, &str)>) {
    let file = folder.join(mark_of(profile));
    match has {
        Some((id, mark)) => super::write_atomically(&file, &format!("{id} {mark}")),
        None => {
            let _ = std::fs::remove_file(file);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extension_says_what_is_asked_and_takes_back_what_is_not() {
        let folder = std::env::temp_dir().join(format!("mako-rules-{}", std::process::id()));
        let rules = Rules { least_font: 14, no_cookies: false };
        write(&folder, rules).unwrap();
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
        assert!(read("rules.js").contains("pixelSize: 14") && read("rules.js").contains("cookies.clear"));
        let before = read("manifest.json");
        write(&folder, Rules { no_cookies: true, ..Rules::default() }).unwrap();
        assert!(read("rules.js").contains("clearMinimumFontSize") && read("rules.js").contains(r#"setting: "block""#));
        assert_ne!(read("manifest.json"), before, "the engine must see another version");
        assert!(!Rules::default().any() && rules.any());

        assert_eq!(installed(&folder, "mako-p2"), None);
        set_installed(&folder, "mako-p2", Some(("abc", &rules.mark())));
        assert_eq!(installed(&folder, "mako-p2"), Some(("abc".into(), rules.mark())));
        assert_eq!(installed(&folder, "../x"), None, "a name goes nowhere else");
        set_installed(&folder, "mako-p2", None);
        assert_eq!(installed(&folder, "mako-p2"), None);
        let _ = std::fs::remove_dir_all(&folder);
    }
}
