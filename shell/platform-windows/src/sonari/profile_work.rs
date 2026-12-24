//! What each of Sonari's profiles has of its own on this PC: its files beside those of the first,
//! which are where they always were, and its cookies, in a profile of the engine's. And the window's
//! side of it: the Favorites of the first shown in another, and what a menu says of them all.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use shell_core::sonari::library::{Library, Shelf};
use shell_core::sonari::profiles::{self, Profile, Profiles};
use shell_core::sonari::settings::NewPage;

use super::menus::{Action, Builder};
use super::prefs_lists::profile_name;
use super::together::{Kin, Order};
use super::{Damage, SonariApp, data_dir, extensions, file_stamp, write_atomically};
use crate::app_window::MakoAppWindow;
use shell_ui::WebIcon;

/// The files a profile has of its own.
pub(super) const LIBRARY: &str = "sonari-library.json";
const FILES: [&str; 3] = [LIBRARY, super::tab_groups::FILE, super::privacy_ui::FILE];

/// Where `profile` has its own `file`: the first has it by that very name.
pub(super) fn own_file(profile: &str, file: &str) -> PathBuf {
    data_dir().join(own_name(profile, file))
}

fn own_name(profile: &str, file: &str) -> String {
    match file.strip_suffix(".json") {
        Some(stem) if profile != profiles::FIRST => format!("{stem}-{profile}.json"),
        _ => file.to_string(),
    }
}

/// The profile file `name` is of, when it is one of those a profile besides the first has: its own,
/// or a copy of it that could not be read.
fn owner_of(name: &str) -> Option<&str> {
    FILES.iter().find_map(|file| {
        let rest = name.strip_prefix(file.strip_suffix(".json")?)?.strip_prefix('-')?;
        let (id, rest) = rest.split_once('.')?;
        (profiles::is_id(id) && rest.ends_with("json")).then_some(id)
    })
}

/// The files in `dir` that are of a profile besides the first, and whose they are.
fn owned(dir: &Path) -> Vec<(PathBuf, String)> {
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten();
    files.filter_map(|file| Some((file.path(), owner_of(file.file_name().to_str()?)?.to_string()))).collect()
}

/// Deletes the files of the profiles that were deleted, which `profiles` names: never those of one
/// that only is not in it, as when an older Sonari wrote the settings.
pub(super) fn sweep(profiles: &Profiles) {
    sweep_in(&data_dir(), profiles);
    sweep_articles(profiles);
}

fn sweep_in(dir: &Path, profiles: &Profiles) {
    if profiles.gone.is_empty() {
        return;
    }
    for (path, _) in owned(dir).iter().filter(|(_, id)| profiles.gone.contains(id) && profiles.get(id).is_none()) {
        let _ = std::fs::remove_file(path);
    }
}

/// Deletes the articles kept of the profiles that were deleted.
fn sweep_articles(profiles: &Profiles) {
    for id in profiles.gone.iter().filter(|id| profiles.get(id).is_none()) {
        super::offline::forget_profile(id);
    }
}

/// Deletes what the engine left of the profiles that were deleted. Only before it starts: it does this
/// itself for one deleted while it runs, and not when Sonari closes before it could. The names of those
/// there were: it still has them, and makes their folders again, empty, until it is told too.
pub(super) fn sweep_engine(profiles: &Profiles) -> Vec<String> {
    sweep_engine_in(&super::web::data_folder().join("EBWebView"), profiles)
}

fn sweep_engine_in(folder: &Path, profiles: &Profiles) -> Vec<String> {
    let gone = profiles.gone.iter().filter(|id| profiles::is_id(id) && profiles.get(id).is_none());
    // What WebView2 calls the folder of a profile of that name.
    let there = |name: &String| folder.join(format!("WV2Profile_{name}"));
    let names: Vec<String> = gone.filter_map(|id| engine_name(id)).filter(|name| there(name).exists()).collect();
    for name in &names {
        let _ = std::fs::remove_dir_all(there(name));
    }
    names
}

/// The highest number a profile with files here has: one made now takes the next, and never finds
/// another's.
pub(super) fn highest() -> u32 {
    highest_in(&data_dir())
}

fn highest_in(dir: &Path) -> u32 {
    owned(dir).iter().filter_map(|(_, id)| id[1..].parse().ok()).max().unwrap_or(0)
}

/// What the engine calls `profile`; none for the first, which has its own.
pub(super) fn engine_name(profile: &str) -> Option<String> {
    (profile != profiles::FIRST).then(|| format!("mako-{profile}"))
}

/// The first profile's Favorites and Reading List, shown in a window of another.
pub(super) struct Borrowed {
    path: PathBuf,
    /// When they were last read or written here, and as they were then.
    seen: Option<SystemTime>,
    known: Shelf,
    /// The window's own, which stay in its file.
    own: Shelf,
}

impl Borrowed {
    /// Puts those in the library at `path` in the place of `library`'s own.
    pub(super) fn into(library: &mut Library, path: PathBuf) -> Self {
        let mut own = read(&path).unwrap_or_default().shelf();
        library.swap_shelf(&mut own);
        Self { seen: file_stamp(&path), path, known: library.shelf(), own }
    }

    /// Gives `library` its own back.
    pub(super) fn give_back(mut self, library: &mut Library) {
        library.swap_shelf(&mut self.own);
    }

    /// Does `what` with `library` as its own file has it.
    pub(super) fn as_own<T>(&mut self, library: &mut Library, what: impl FnOnce(&mut Library) -> T) -> T {
        library.swap_shelf(&mut self.own);
        let done = what(library);
        library.swap_shelf(&mut self.own);
        done
    }

    /// What was done here to those of the first goes to its file. Whether there was anything.
    pub(super) fn write(&mut self, library: &Library) -> bool {
        let now = library.shelf();
        if now == self.known {
            return false;
        }
        // One that cannot be read now is not written over with less than it had.
        let Some(mut disk) = read(&self.path).or_else(|| (!self.path.exists()).then(Library::default)) else {
            return false;
        };
        disk.swap_shelf(&mut now.clone());
        if let Some(json) = disk.to_json() {
            write_atomically(&self.path, &json);
        }
        (self.seen, self.known) = (file_stamp(&self.path), now);
        true
    }

    /// What the first's windows did to them comes to `library`. Whether there was anything.
    pub(super) fn sync(&mut self, library: &mut Library) -> bool {
        let stamp = file_stamp(&self.path);
        if stamp.is_none() || stamp == self.seen {
            return false;
        }
        self.seen = stamp;
        let Some(mut theirs) = read(&self.path).map(|disk| disk.shelf()) else {
            return false;
        };
        let news = theirs != self.known;
        self.known = theirs.clone();
        library.swap_shelf(&mut theirs);
        news
    }
}

/// The first profile's library, as its file has it.
pub(super) fn first_library() -> Option<Library> {
    read(&own_file(profiles::FIRST, LIBRARY))
}

fn read(path: &Path) -> Option<Library> {
    Library::from_json(&std::fs::read_to_string(path).ok()?)
}

impl SonariApp {
    /// What another window has to be like for its tabs to come here with their pages.
    pub(super) fn kin(&self) -> Kin {
        Kin::new(self.private, &self.profile)
    }

    /// The profile of its pages, when there are several to tell apart. A private window is of none.
    pub(super) fn profile_shown_on_bar(&self) -> Option<&Profile> {
        let all = &self.prefs.settings.profiles;
        all.get(&self.profile).filter(|_| all.several() && !self.private && !self.is_settings())
    }

    /// What a new tab of this window opens with, or a new window of its profile.
    pub(super) fn opens_with(&self, tab: bool) -> NewPage {
        let (set, own) = (self.settings(), self.profile_shown_on_bar());
        if tab { own.and_then(|own| own.new_tabs).unwrap_or(set.new_tabs) } else { own.and_then(|own| own.new_windows).unwrap_or(set.new_windows) }
    }

    /// Shows the first profile's Favorites or its own, as the settings have it now.
    pub(super) fn follow_profile(&mut self) {
        if self.private || self.is_settings() || self.profile == profiles::FIRST {
            return;
        }
        let Some(shares) = self.prefs.settings.profiles.get(&self.profile).map(|profile| profile.shares_favorites) else {
            return;
        };
        match self.borrowed.take() {
            None if shares => self.borrowed = Some(Borrowed::into(&mut self.library, own_file(profiles::FIRST, LIBRARY))),
            Some(borrowed) if !shares => borrowed.give_back(&mut self.library),
            same => {
                self.borrowed = same;
                return;
            }
        }
        self.relayout();
        self.damage.mark(Damage::Full);
    }

    /// The settings' window is about what `profile` has from now on: its extensions, what sites kept
    /// in it, and where what is imported goes.
    pub(super) fn turn_to_profile(&mut self, profile: &str) {
        let profile = self.prefs.settings.profiles.get(profile).map_or(profiles::FIRST, |profile| &profile.id).to_string();
        if !self.is_settings() || self.profile == profile {
            return;
        }
        self.save_library();
        self.library_path = own_file(&profile, LIBRARY);
        self.library_seen = super::file_stamp(&self.library_path);
        let offset = self.library.utc_offset;
        self.library = super::read_or_keep(&self.library_path, Library::from_json).unwrap_or_default();
        self.library.utc_offset = offset;
        self.library_dirty = false;
        self.privacy.turn_to(own_file(&profile, super::privacy_ui::FILE), self.prefs.settings.history_kept.days());
        self.group_list = self.shared.groups_of(&profile);
        self.web.wear_profile(engine_name(&profile));
        self.profile = profile;
        self.about.extensions.clear();
        self.about.listing = true;
        self.web.extensions(super::web::ExtensionOp::List);
        self.forget_all_data();
        self.relayout();
        self.damage.mark(Damage::Full);
    }

    /// Whose the extensions and the sites' data in the settings are, when there are several profiles.
    pub(super) fn whose(&self) -> String {
        let all = &self.prefs.settings.profiles;
        let named = all.get(&self.profile).filter(|_| all.several());
        named.map(|profile| shell_core::i18n::fill(self.strings().of_profile, &[&profile_name(profile, self.strings())])).unwrap_or_default()
    }

    /// A menu's rows that open a window of each profile, when there are several.
    pub(super) fn profile_rows(&self, b: &mut Builder) {
        let all = &self.prefs.settings.profiles;
        if !all.several() {
            return;
        }
        let t = self.strings();
        for profile in all.all() {
            let label = shell_core::i18n::fill(t.menu_profile_window, &[&profile_name(profile, t)]);
            b.item(&label, super::profile_face::icon(profile), None, Action::ProfileWindow(profile.id.clone()));
        }
    }

    /// The end of the menu of the toolbar's capsule.
    pub(super) fn profile_foot(&self, b: &mut Builder) {
        if self.profile_shown_on_bar().is_some() {
            self.profile_rows(b.separator());
            b.separator().item(self.strings().menu_profiles_manage, WebIcon::Gear, None, Action::ManageProfiles);
        }
    }

    /// Profile `id` was deleted: the engine lets go of what it kept there, its windows close and its
    /// files go.
    pub(super) fn profile_deleted(&mut self, window: &MakoAppWindow, id: &str) {
        self.persist(window);
        extensions::forget_profile(id);
        if let Some(name) = engine_name(id) {
            self.web.delete_profile(name);
        }
        self.shared.order(Order::Gone(id.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::sonari::favorites::{Place, TOP};
    use shell_core::sonari::library::Bookmark;
    use shell_core::sonari::profiles::{Symbol, Tint};

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mako-profiles-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_first_profile_is_in_the_files_there_always_were() {
        for file in FILES {
            assert_eq!(own_name(profiles::FIRST, file), file);
        }
        assert_eq!(own_name("p2", LIBRARY), "sonari-library-p2.json");
        assert_eq!(engine_name(profiles::FIRST), None, "its cookies are where they were");
        assert_eq!(engine_name("p2").as_deref(), Some("mako-p2"));
        assert_eq!(owner_of("sonari-library.json"), None);
        assert_eq!(owner_of("sonari-library-p2.json"), Some("p2"));
        assert_eq!(owner_of("sonari-library-p12.unreadable-2000.json"), Some("p12"));
        assert_eq!(owner_of("sonari-library-pictures.json"), None);
        assert_eq!(owner_of("sonari.json"), None);
    }

    #[test]
    fn what_the_engine_kept_of_a_deleted_profile_goes_and_nothing_else() {
        let dir = folder("engine");
        for name in ["Default", "WV2Profile_mako-p1", "WV2Profile_mako-p2", "WV2Profile_mako-p11"] {
            std::fs::create_dir_all(dir.join(name).join("Network")).unwrap();
        }
        let mut profiles = Profiles::default();
        let one = profiles.add("Um", Symbol::Work, Tint::Red, false).unwrap();
        profiles.add("Dois", Symbol::Star, Tint::Red, false).unwrap();
        profiles.remove(&one);
        profiles.gone.extend(["p2".to_string(), "../Default".to_string()]);
        assert_eq!(sweep_engine_in(&dir, &profiles), ["mako-p1"]);
        assert!(sweep_engine_in(&dir, &profiles).is_empty(), "it is told once");
        let mut left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|f| f.file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, ["Default", "WV2Profile_mako-p11", "WV2Profile_mako-p2"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_what_a_deleted_profile_had_goes() {
        let dir = folder("sweep");
        for name in ["sonari-library.json", "sonari-library-p1.json", "sonari-groups-p1.json", "sonari-library-p2.json", "sonari-privacy-p3.json"] {
            std::fs::write(dir.join(name), "{}").unwrap();
        }
        let mut all = Profiles::default();
        let one = all.add("Um", Symbol::Star, Tint::Red, false).unwrap();
        all.add("Dois", Symbol::Star, Tint::Red, false).unwrap();
        // One that is only not there, as after an older Sonari wrote the settings, keeps its files.
        sweep_in(&dir, &Profiles::default());
        assert!(dir.join("sonari-library-p1.json").exists());
        all.remove(&one);
        sweep_in(&dir, &all);
        let mut left: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|file| file.file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, ["sonari-library-p2.json", "sonari-library.json", "sonari-privacy-p3.json"]);
        assert_eq!(highest_in(&dir), 3, "the next one is not the third again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_profile_that_shows_the_firsts_favorites_keeps_its_own() {
        let dir = folder("shelf");
        let path = dir.join(LIBRARY);
        let mut first = Library::default();
        let put = |library: &mut Library, title: &str, url: &str| library.add_favorite(Bookmark::page(title, url), Place { folder: TOP, at: usize::MAX }).unwrap();
        put(&mut first, "Mapa", "https://mapa.example/");
        std::fs::write(&path, first.to_json().unwrap()).unwrap();
        let mut own = Library::default();
        put(&mut own, "Loja", "https://loja.example/");
        let was = own.shelf();

        let mut borrowed = Borrowed::into(&mut own, path.clone());
        assert_eq!(own.shelf(), first.shelf());
        assert!(!borrowed.write(&own), "nothing was done to them");
        borrowed.as_own(&mut own, |library| assert_eq!(library.shelf(), was, "what goes to its own file"));
        put(&mut own, "Jornal", "https://jornal.example/");
        assert!(borrowed.write(&own));
        assert_eq!(read(&path).unwrap().shelf(), own.shelf(), "the first has the new one too");
        // And what the first does comes here.
        put(&mut first, "Banco", "https://banco.example/");
        std::fs::write(&path, first.to_json().unwrap()).unwrap();
        borrowed.seen = None;
        assert!(borrowed.sync(&mut own));
        assert_eq!(own.shelf(), first.shelf());
        borrowed.give_back(&mut own);
        assert_eq!(own.shelf(), was);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
