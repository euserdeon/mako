//! The language Sonari speaks: its own choice, Windows' or Mako's, taken up at once in every
//! window; and what a profile starts with the first time Sonari opens.

use std::path::Path;

use shell_core::i18n::{LanguagePreference, SonariStrings};
use shell_core::sonari::SonariPreferences;
use shell_core::sonari::settings::SonariSettings;
use shell_core::{Language, set_active_language};

use super::{Damage, SonariApp, browser_name, read_or_keep, write_atomically};
use crate::app_window::MakoAppWindow;
use crate::system_ui_language;

/// What `choice` is called in a list of languages.
pub(super) fn language_name(choice: Option<LanguagePreference>, t: &SonariStrings) -> &'static str {
    match choice {
        None => t.language_mako,
        Some(LanguagePreference::Auto) => t.language_windows,
        Some(own) => own.resolve(Language::default()).native_name(),
    }
}

/// The preferences kept at `path`. Where there are none, and no library either, the profile is
/// new: it gets what a first run starts with, written down at once so that a first window that
/// writes nothing (a private one, or one that crashed) leaves the welcome screen to the next.
pub(super) fn kept_or_new(path: &Path, library: &Path, mako_here: bool) -> SonariPreferences {
    if path.exists() || library.exists() {
        return read_or_keep(path, SonariPreferences::from_json).unwrap_or_default();
    }
    let new = SonariPreferences { settings: SonariSettings::first_run(mako_here), ..SonariPreferences::default() };
    if let Some(json) = new.to_json_pretty() {
        write_atomically(path, &json);
    }
    new
}

impl SonariApp {
    /// Speaks the language the settings ask for, if it is not the one spoken now. The engine
    /// takes its own when Sonari next opens.
    pub(super) fn speak(&mut self, window: &MakoAppWindow) {
        let lang = self.settings().spoken(self.appearance.menu_bar.language, system_ui_language());
        if lang == self.lang {
            return;
        }
        self.lang = lang;
        set_active_language(lang);
        let open: Vec<u64> = self.tabs.everything().map(|tab| tab.id).collect();
        for id in open {
            self.name_own_page(id, None);
        }
        self.sync_title(window);
        let t = self.strings();
        self.about.browsers = self.browsers.iter().map(|f| browser_name(t, f.browser).to_string()).collect();
        // What was said in the other language is not said again in this one.
        self.about.import_status = if self.importer.busy { t.import_busy.to_string() } else { String::new() };
        self.about.passwords_status.clear();
        self.about.extension_status.clear();
        self.fav_page.status = None;
        self.relayout();
        self.damage.mark(Damage::Full);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mako-sonari-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a folder for the test");
        dir
    }

    #[test]
    fn only_an_empty_profile_is_welcomed() {
        let dir = folder("welcome");
        let (prefs, library) = (dir.join("sonari.json"), dir.join("sonari-library.json"));

        let new = kept_or_new(&prefs, &library, true);
        assert!(!new.settings.welcomed);
        assert_eq!(new.settings.language, None, "Mako's language, where Mako is");
        // Written down: the next window reads the same, without being the first any more.
        assert!(prefs.exists());
        assert!(!kept_or_new(&prefs, &library, true).settings.welcomed);

        // One from before there was a welcome screen.
        std::fs::write(&prefs, r#"{"settings":{"favorites_bar":false}}"#).expect("a file");
        let old = kept_or_new(&prefs, &library, true);
        assert!(old.settings.welcomed && !old.settings.favorites_bar);

        // One that cannot be read is still somebody's.
        std::fs::write(&prefs, "{").expect("a file");
        assert!(kept_or_new(&prefs, &library, true).settings.welcomed);
        std::fs::remove_file(&prefs).expect("the file is there");
        std::fs::write(&library, "{}").expect("a file");
        assert!(kept_or_new(&prefs, &library, true).settings.welcomed);
        assert!(!prefs.exists());
        std::fs::remove_file(&library).expect("the file is there");

        // Without Mako, Windows' own language.
        assert_eq!(kept_or_new(&prefs, &library, false).settings.language, Some(LanguagePreference::Auto));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_language_is_listed_by_its_own_name() {
        for lang in Language::ALL {
            let t = shell_core::i18n::sonari_strings_in(lang);
            let names: Vec<&str> = SonariSettings::languages().into_iter().map(|choice| language_name(choice, t)).collect();
            assert_eq!(names[..2], [t.language_mako, t.language_windows]);
            assert_eq!(names[2..], Language::ALL.map(Language::native_name));
        }
    }
}
