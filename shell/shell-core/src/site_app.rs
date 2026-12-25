//! Sites installed as apps in Sonari, Mako's browser. Their windows are Sonari's, one program for all
//! of them, and yet each is an app of its own: Windows tells them apart by the id each window says is
//! its program's, and so does the Dock. Only these ids are read that way: every other window goes by
//! its program, as ever.

use std::collections::BTreeMap;
use std::sync::{PoisonError, RwLock};

/// What the ids start with, in small letters as the Dock keeps them.
const PREFIX: &str = "mako.sonari.app.";

/// What the apps found on this PC are called, by the id the Dock has them under. A window is titled
/// after the page in it, never after the app.
static NAMES: RwLock<BTreeMap<String, String>> = RwLock::new(BTreeMap::new());

/// How an app kept in the Dock stands on this PC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SiteAppState {
    /// It is no site's app, or it cannot be told.
    Untold,
    /// It was taken away.
    Gone,
    /// It is there, and this program runs it.
    RunBy(String),
}

/// What the Dock has the windows of `windows_id` under, when that is the id of one of these apps.
pub fn site_app_key(windows_id: &str) -> Option<String> {
    let key = windows_id.trim().to_ascii_lowercase();
    is_site_app(&key).then_some(key)
}

/// Whether `app_id` is one of these apps.
pub fn is_site_app(app_id: &str) -> bool {
    number(app_id).is_some()
}

/// The app's own name in Sonari, `a` and a number, and whether it is of a Sonari whose files are not
/// where the user's are (a test's): that one has a mark after it.
fn number(app_id: &str) -> Option<(&str, bool)> {
    let start = app_id.get(..PREFIX.len()).filter(|start| start.eq_ignore_ascii_case(PREFIX))?;
    let rest = &app_id[start.len()..];
    let (id, mark) = rest.split_once('-').map_or((rest, None), |(id, mark)| (id, Some(mark)));
    let fits = id.len() <= 12 && id.strip_prefix(['a', 'A']).is_some_and(|n| !n.is_empty() && n.bytes().all(|byte| byte.is_ascii_digit()));
    let marked = mark.is_none_or(|mark| mark.len() == 8 && mark.bytes().all(|byte| byte.is_ascii_hexdigit()));
    (fits && marked).then_some((id, mark.is_some()))
}

/// Whether `app_id` is an app of the user's own Sonari, and not of one being tried out.
pub fn is_users_site_app(app_id: &str) -> bool {
    number(app_id).is_some_and(|(_, marked)| !marked)
}

/// What Sonari is started with to open the app; nothing for any other.
pub fn site_app_args(app_id: &str) -> Vec<String> {
    number(app_id).map(|(id, _)| format!("--app={}", id.to_ascii_lowercase())).into_iter().collect()
}

/// What Sonari is started with to open the app at `url`, one of its site's shortcuts.
pub fn site_app_args_at(app_id: &str, url: &str) -> Vec<String> {
    let mut args = site_app_args(app_id);
    if !args.is_empty() {
        args.push(format!("--app-at={url}"));
    }
    args
}

/// The apps there are, by id, and what each is called.
pub fn set_site_app_names(names: BTreeMap<String, String>) {
    *NAMES.write().unwrap_or_else(PoisonError::into_inner) = names;
}

/// What the app is called, when it is one of these.
pub fn site_app_name(app_id: &str) -> Option<String> {
    if !is_site_app(app_id) {
        return None;
    }
    NAMES.read().unwrap_or_else(PoisonError::into_inner).get(&app_id.to_ascii_lowercase()).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_apps_of_sonari_have_an_id_of_their_own() {
        assert_eq!(site_app_key("Mako.Sonari.App.a12").as_deref(), Some("mako.sonari.app.a12"));
        assert_eq!(site_app_key("Mako.Sonari.App.a1-0f3c99aa").as_deref(), Some("mako.sonari.app.a1-0f3c99aa"));
        for other in ["", "Mako.Sonari", "Mako.Sonari.App.", "Mako.Sonari.App.a", "Mako.Sonari.App.b1", "Mako.Sonari.App.a1 --x", "Mako.Sonari.App.a1-zz", "Chrome.App.a1", "mako-sonari", "ação"] {
            assert_eq!(site_app_key(other), None, "{other}");
        }
    }

    #[test]
    fn an_app_is_started_by_its_number() {
        assert_eq!(site_app_args("mako.sonari.app.a7"), ["--app=a7"]);
        assert_eq!(site_app_args("mako.sonari.app.a7-0f3c99aa"), ["--app=a7"]);
        assert_eq!(site_app_args_at("mako.sonari.app.a7", "https://a.example/new"), ["--app=a7", "--app-at=https://a.example/new"]);
        assert!(site_app_args("mako-sonari").is_empty() && site_app_args_at("notepad", "https://a.example/").is_empty());
        assert!(is_users_site_app("mako.sonari.app.a7") && !is_users_site_app("mako.sonari.app.a7-0f3c99aa"));
    }
}
