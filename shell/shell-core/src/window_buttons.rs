//! The close, minimize and zoom buttons of other apps' windows, put on the left as on macOS
//! (`Settings → Desktop & Dock → Windows`).

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::window::display_name_from_exe;

/// The program file name of an app (`notepad.exe`), in lower case.
///
/// Settings are passed around by copy, so a name is kept once for the life of the process and
/// shared. There are only as many as the apps a person ever picks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AppExe(&'static str);

impl AppExe {
    /// The longest file name Windows has.
    const MAX_LEN: usize = 255;

    /// The app of `path`, a full path or a file name alone. `None` without a usable name.
    pub fn new(path: &str) -> Option<Self> {
        let name = path.rsplit(['\\', '/']).next()?.trim().to_lowercase();
        if name.is_empty() || name.len() > Self::MAX_LEN || name.chars().any(char::is_control) {
            return None;
        }
        kept(name).map(Self)
    }

    pub const fn as_str(self) -> &'static str {
        self.0
    }

    /// What people call it.
    pub fn label(self) -> &'static str {
        kept(display_name_from_exe(self.0, "")).unwrap_or(self.0)
    }
}

/// The one copy of `name` that lives as long as the process.
fn kept(name: String) -> Option<&'static str> {
    static NAMES: OnceLock<Mutex<HashSet<&'static str>>> = OnceLock::new();
    let mut names = NAMES.get_or_init(Mutex::default).lock().ok()?;
    if let Some(known) = names.get(name.as_str()) {
        return Some(known);
    }
    let kept: &'static str = Box::leak(name.into_boxed_str());
    names.insert(kept);
    Some(kept)
}

/// The apps left out, sorted, each once. Kept like the names are, as it is passed around with
/// them: a person makes only so many different lists.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct AppsLeftOut(&'static [AppExe]);

impl AppsLeftOut {
    pub fn iter(&self) -> impl Iterator<Item = AppExe> + use<> {
        self.0.iter().copied()
    }

    pub fn contains(&self, app: AppExe) -> bool {
        self.0.binary_search(&app).is_ok()
    }

    /// Leaves `app` out, or takes it back.
    pub fn set(&mut self, app: AppExe, left_out: bool) {
        if left_out != self.contains(app) {
            let others = self.iter().filter(|other| *other != app);
            *self = others.chain(left_out.then_some(app)).collect();
        }
    }
}

impl FromIterator<AppExe> for AppsLeftOut {
    fn from_iter<I: IntoIterator<Item = AppExe>>(apps: I) -> Self {
        static LISTS: OnceLock<Mutex<HashSet<&'static [AppExe]>>> = OnceLock::new();
        let mut apps: Vec<AppExe> = apps.into_iter().collect();
        apps.sort_unstable();
        apps.dedup();
        let mut lists = LISTS
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(known) = lists.get(apps.as_slice()) {
            return Self(known);
        }
        let kept: &'static [AppExe] = Box::leak(apps.into_boxed_slice());
        lists.insert(kept);
        Self(kept)
    }
}

impl Serialize for AppsLeftOut {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter().map(AppExe::as_str))
    }
}

impl<'de> Deserialize<'de> for AppsLeftOut {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let names = Vec::<String>::deserialize(deserializer)?;
        Ok(names.iter().filter_map(|name| AppExe::new(name)).collect())
    }
}

/// Where the buttons of other apps' windows are.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowButtonsPreferences {
    /// Mako's traffic lights on the left of every window, in place of the window's own buttons.
    /// Off until asked for: it is a beta.
    pub on_the_left: bool,
    /// Apps that keep their own buttons.
    pub left_out: AppsLeftOut,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str) -> AppExe {
        AppExe::new(name).unwrap()
    }

    #[test]
    fn an_app_is_the_same_by_its_path_its_name_or_in_capitals() {
        assert_eq!(app(r"C:\Program Files\Foo\Foo.exe"), app("foo.EXE"));
        assert_eq!(app("foo.exe").as_str(), "foo.exe");
        assert_eq!(app("notepad.exe").label(), "Notepad");
        assert!(std::ptr::eq(
            app("notepad.exe").label(),
            app("notepad.exe").label()
        ));
        for bad in ["", "  ", r"C:\dir\", "a\nb.exe"] {
            assert_eq!(AppExe::new(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn apps_are_left_out_once_and_taken_back() {
        let mut apps = AppsLeftOut::default();
        for name in ["b.exe", "a.exe", "B.exe"] {
            apps.set(app(name), true);
        }
        let names: Vec<_> = apps.iter().map(AppExe::as_str).collect();
        assert_eq!(names, ["a.exe", "b.exe"]);
        apps.set(app("a.exe"), false);
        assert!(!apps.contains(app("a.exe")) && apps.contains(app("b.exe")));
        apps.set(app("never.exe"), false);
        assert_eq!(apps, [app("b.exe")].into_iter().collect());
    }

    #[test]
    fn settings_stay_small_however_many_apps_are_left_out() {
        let many: AppsLeftOut = (0..500).map(|n| app(&format!("{n}.exe"))).collect();
        assert_eq!(many.iter().count(), 500);
        assert!(size_of::<WindowButtonsPreferences>() <= 24);
    }

    #[test]
    fn it_is_off_until_asked_for_and_reads_any_file() {
        let fresh: WindowButtonsPreferences = serde_json::from_str("{}").unwrap();
        assert_eq!(fresh, WindowButtonsPreferences::default());
        assert!(!fresh.on_the_left);

        let read: WindowButtonsPreferences = serde_json::from_str(
            r#"{"on_the_left":true,"left_out":["Z.exe","", "a.exe","z.exe"]}"#,
        )
        .unwrap();
        assert!(read.on_the_left);
        let json = serde_json::to_string(&read).unwrap();
        assert_eq!(json, r#"{"on_the_left":true,"left_out":["a.exe","z.exe"]}"#);
        assert_eq!(
            serde_json::from_str::<WindowButtonsPreferences>(&json).unwrap(),
            read
        );
    }
}
