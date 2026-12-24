//! Getting an extension ready: copied from a folder, unpacked from a `.crx` or `.zip`, fetched
//! from the Chrome Web Store or taken from another browser. It waits in a staging folder until
//! the person agrees, then moves to Sonari's own extensions folder, which the engine loads from.

use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};

use sha2::{Digest, Sha256};
use shell_core::sonari::profiles::FIRST;
use shell_core::sonari::extensions::{
    Manifest, base64, built_in_ids, crx3_keys, default_locale, id_from_hash, manifest_with_key,
    parse_manifest, version_key, zip_offset,
};

use super::import::{self, Browser};
use crate::app_window::AppWakeHandle;

/// No package larger than this is fetched or read.
const MOST_PACKAGE: u64 = 150 << 20;
/// Nor unpacked past this.
const MOST_UNPACKED: u64 = 600 << 20;

/// What to get ready.
pub(super) enum Job {
    Folder(PathBuf),
    Package(PathBuf),
    /// A Chrome Web Store id, with the engine's version to ask for.
    Store(String, String),
}

/// An extension ready to be added.
#[derive(Debug)]
pub(super) struct Staged {
    dir: PathBuf,
    /// The name of its folder once kept, so a new version replaces the old one.
    slot: String,
    pub manifest: Manifest,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    NotAnExtension,
    Download,
    Unpack,
}

/// `%APPDATA%\MakoShell\SonariExtensions`.
fn root() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("MakoShell")
        .join("SonariExtensions")
}

fn new_staging() -> Result<PathBuf, Failure> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = root().join(".staging").join(format!("{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|_| Failure::Unpack)?;
    Ok(dir)
}

/// The engine refuses folders Chrome keeps for itself (`_metadata` of an installed copy).
fn reserved(name: &str) -> bool {
    name.eq_ignore_ascii_case("_metadata")
}

fn copy_tree(from: &Path, to: &Path, depth: u8, budget: &mut u64) -> Result<(), Failure> {
    if depth > 12 {
        return Err(Failure::Unpack);
    }
    std::fs::create_dir_all(to).map_err(|_| Failure::Unpack)?;
    for entry in std::fs::read_dir(from).map_err(|_| Failure::Unpack)? {
        let entry = entry.map_err(|_| Failure::Unpack)?;
        let name = entry.file_name();
        let kind = entry.file_type().map_err(|_| Failure::Unpack)?;
        if kind.is_symlink() || name.to_str().is_some_and(reserved) {
            continue;
        }
        if kind.is_dir() {
            copy_tree(&entry.path(), &to.join(&name), depth + 1, budget)?;
        } else {
            let size = entry.metadata().map_err(|_| Failure::Unpack)?.len();
            *budget = budget.checked_sub(size).ok_or(Failure::Unpack)?;
            std::fs::copy(entry.path(), to.join(&name)).map_err(|_| Failure::Unpack)?;
        }
    }
    Ok(())
}

/// Unpacks the zip in `bytes` into `dir`, never outside it.
fn unpack(bytes: &[u8], dir: &Path) -> Result<(), Failure> {
    let offset = zip_offset(bytes).ok_or(Failure::NotAnExtension)?;
    let mut archive = zip::ZipArchive::new(Cursor::new(&bytes[offset..])).map_err(|_| Failure::Unpack)?;
    let mut budget = MOST_UNPACKED;
    for n in 0..archive.len() {
        let mut file = archive.by_index(n).map_err(|_| Failure::Unpack)?;
        // Only paths that stay inside the folder.
        let Some(path) = file.enclosed_name() else {
            return Err(Failure::Unpack);
        };
        if path.components().any(|c| c.as_os_str().to_str().is_some_and(reserved)) {
            continue;
        }
        let target = dir.join(&path);
        if file.is_dir() {
            std::fs::create_dir_all(&target).map_err(|_| Failure::Unpack)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|_| Failure::Unpack)?;
        }
        let mut out = std::fs::File::create(&target).map_err(|_| Failure::Unpack)?;
        let mut part = [0u8; 64 << 10];
        loop {
            let read = file.read(&mut part).map_err(|_| Failure::Unpack)?;
            if read == 0 {
                break;
            }
            budget = budget.checked_sub(read as u64).ok_or(Failure::Unpack)?;
            out.write_all(&part[..read]).map_err(|_| Failure::Unpack)?;
        }
    }
    Ok(())
}

/// The manifest of the extension in `dir`, with its names in its own language.
pub(super) fn read_manifest(dir: &Path) -> Option<Manifest> {
    let json = std::fs::read_to_string(dir.join("manifest.json")).ok()?;
    // Its names in Sonari's language when it has them, as Chrome reads them: the language and
    // region, the language, then the extension's own default.
    let own: &[&str] = match shell_core::i18n::active_language() {
        shell_core::Language::PtBr => &["pt_BR", "pt", "pt_PT"],
        shell_core::Language::EnUs => &["en_US", "en"],
        shell_core::Language::EsEs => &["es", "es_ES", "es_419"],
        shell_core::Language::FrFr => &["fr", "fr_FR"],
        shell_core::Language::DeDe => &["de", "de_DE"],
        shell_core::Language::ItIt => &["it", "it_IT"],
    };
    let messages = own
        .iter()
        .map(|l| (*l).to_string())
        .chain(default_locale(&json))
        .find_map(|locale| std::fs::read_to_string(dir.join("_locales").join(locale).join("messages.json")).ok());
    parse_manifest(&json, messages.as_deref())
}

/// Empties what earlier runs left half made (a package unpacked but never answered). Only what is
/// an hour old: another window may be unpacking one right now.
pub(super) fn clear_staging() {
    let Ok(entries) = std::fs::read_dir(root().join(".staging")) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age.as_secs() > 3600);
        if old {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Writes a `.crx`'s public key into its manifest, so the extension keeps the id it has in the
/// store. Returns that id.
fn keep_id(bytes: &[u8], dir: &Path) -> Option<String> {
    let (id, keys) = crx3_keys(bytes)?;
    let key = keys.into_iter().find(|k| Sha256::digest(k).starts_with(&id))?;
    let path = dir.join("manifest.json");
    let json = std::fs::read_to_string(&path).ok()?;
    if let Some(keyed) = manifest_with_key(&json, &base64(&key)) {
        std::fs::write(&path, keyed).ok()?;
    }
    Some(id_from_hash(&id))
}

/// A folder name from an extension's name.
fn slot_of(name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' })
        .take(40)
        .collect();
    let hash = Sha256::digest(name.as_bytes());
    format!("{safe}-{}", &id_from_hash(&hash)[..8])
}

fn finish(dir: PathBuf, slot: Option<String>) -> Result<Staged, Failure> {
    let Some(manifest) = read_manifest(&dir) else {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(Failure::NotAnExtension);
    };
    let slot = slot.unwrap_or_else(|| slot_of(&manifest.name));
    Ok(Staged { dir, slot, manifest })
}

fn stage_package(bytes: &[u8], known: Option<String>) -> Result<Staged, Failure> {
    let dir = new_staging()?;
    if let Err(failure) = unpack(bytes, &dir) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(failure);
    }
    let id = keep_id(bytes, &dir);
    finish(dir, known.or(id))
}

fn stage(job: Job) -> Result<Staged, Failure> {
    match job {
        Job::Folder(from) => {
            if !from.join("manifest.json").is_file() {
                return Err(Failure::NotAnExtension);
            }
            let dir = new_staging()?;
            let mut budget = MOST_UNPACKED;
            if let Err(failure) = copy_tree(&from, &dir, 0, &mut budget) {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(failure);
            }
            finish(dir, None)
        }
        Job::Package(path) => {
            let size = std::fs::metadata(&path).map_err(|_| Failure::Unpack)?.len();
            if size > MOST_PACKAGE {
                return Err(Failure::Unpack);
            }
            let bytes = std::fs::read(&path).map_err(|_| Failure::Unpack)?;
            stage_package(&bytes, None)
        }
        Job::Store(id, engine) => {
            // The store's own update address, which every Chromium browser asks.
            let path = format!(
                "/service/update2/crx?response=redirect&prodversion={engine}&acceptformat=crx2,crx3&x=id%3D{id}%26uc"
            );
            let bytes = crate::web::download("clients2.google.com", &path, MOST_PACKAGE as usize)
                .ok_or(Failure::Download)?;
            stage_package(&bytes, Some(id))
        }
    }
}

/// Moves a staged extension to its place, over an older copy. Returns the folder to load.
pub(super) fn keep(staged: &Staged) -> Option<PathBuf> {
    let dest = root().join(&staged.slot);
    let _ = std::fs::remove_dir_all(&dest);
    std::fs::create_dir_all(root()).ok()?;
    std::fs::rename(&staged.dir, &dest).ok()?;
    Some(dest)
}

pub(super) fn discard(staged: &Staged) {
    let _ = std::fs::remove_dir_all(&staged.dir);
}

/// Notes, beside the kept folder, the id the engine gave it, and that `profile` has it.
pub(super) fn remember_id(folder: &Path, id: &str, profile: &str) {
    if folder.parent() == Some(root().as_path()) {
        let mut all = users(folder);
        if !all.iter().any(|known| known == profile) {
            all.push(profile.to_string());
        }
        let _ = std::fs::write(folder.with_extension("id"), id);
        set_users(folder, &all);
    }
}

/// The profiles that have what is in `folder`. Before there were profiles it was not written down:
/// it is the first's.
fn users(folder: &Path) -> Vec<String> {
    match std::fs::read_to_string(folder.with_extension("users")) {
        Ok(text) => text.lines().map(|line| line.trim_start_matches('-').to_string()).collect(),
        Err(_) if folder.with_extension("id").exists() => vec![FIRST.to_string()],
        Err(_) => Vec::new(),
    }
}

/// Writes them down, one to a line; the first, which has no name, as a line of its own.
fn set_users(folder: &Path, users: &[String]) {
    let lines: Vec<String> = users.iter().map(|user| format!("-{user}")).collect();
    let _ = std::fs::write(folder.with_extension("users"), lines.join("\n"));
}

/// `profile` has what is in `folder` no more: it goes when no other has it.
fn let_go(folder: &Path, profile: &str) {
    let mut left = users(folder);
    left.retain(|user| user != profile);
    if left.is_empty() {
        let _ = std::fs::remove_file(folder.with_extension("id"));
        let _ = std::fs::remove_file(folder.with_extension("users"));
        let _ = std::fs::remove_dir_all(folder);
    } else {
        set_users(folder, &left);
    }
}

/// `profile` was deleted: what only it had goes.
pub(super) fn forget_profile(profile: &str) {
    for file in std::fs::read_dir(root()).into_iter().flatten().flatten() {
        let folder = file.path();
        if folder.is_dir() && users(&folder).iter().any(|user| user == profile) {
            let_go(&folder, profile);
        }
    }
}

/// The kept folder of the engine's extension `id`.
pub(super) fn folder_of(id: &str) -> Option<PathBuf> {
    std::fs::read_dir(root())
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "id"))
        .find(|path| std::fs::read_to_string(path).is_ok_and(|text| text.trim() == id))
        .map(|path| path.with_extension(""))
        .filter(|folder| folder.is_dir())
}

/// Deletes what Sonari kept of the extension `id`, unless a profile besides `profile` has it.
pub(super) fn forget(id: &str, profile: &str) {
    if let Some(folder) = folder_of(id) {
        let_go(&folder, profile);
    }
}

/// An extension the other browsers on this PC have: the newest copy, and every browser with it.
#[derive(Clone, Debug)]
pub(super) struct Elsewhere {
    pub browsers: Vec<Browser>,
    pub dir: PathBuf,
    pub manifest: Manifest,
}

/// The extensions of the other Chromium browsers, the newest version of each, one entry for an
/// extension more than one has. The browsers' own parts (their PDF viewer, Edge's text helpers)
/// stay out.
pub(super) fn installed_elsewhere() -> Vec<Elsewhere> {
    let mut out: Vec<Elsewhere> = Vec::new();
    for found in import::find_all().into_iter().filter(|f| f.browser != Browser::Firefox) {
        let Ok(ids) = std::fs::read_dir(found.profile.join("Extensions")) else {
            continue;
        };
        let files = [found.profile.join("Secure Preferences"), found.profile.join("Preferences")];
        let own: Vec<String> = files
            .iter()
            .filter_map(|file| std::fs::read_to_string(file).ok())
            .flat_map(|json| built_in_ids(&json))
            .collect();
        for id in ids.filter_map(Result::ok) {
            if own.iter().any(|o| *o == id.file_name().to_string_lossy()) {
                continue;
            }
            let newest = std::fs::read_dir(id.path()).ok().and_then(|versions| {
                versions
                    .filter_map(Result::ok)
                    .filter(|v| v.path().join("manifest.json").is_file())
                    .max_by_key(|v| version_key(&v.file_name().to_string_lossy()))
            });
            let Some(version) = newest else {
                continue;
            };
            let Some(manifest) = read_manifest(&version.path()) else {
                continue;
            };
            let name = manifest.name.to_lowercase();
            match out.iter_mut().find(|e| e.manifest.name.to_lowercase() == name) {
                Some(seen) => {
                    if !seen.browsers.contains(&found.browser) {
                        seen.browsers.push(found.browser);
                    }
                    if version_key(&manifest.version) > version_key(&seen.manifest.version) {
                        seen.dir = version.path();
                        seen.manifest = manifest;
                    }
                }
                None => out.push(Elsewhere {
                    browsers: vec![found.browser],
                    dir: version.path(),
                    manifest,
                }),
            }
        }
    }
    out.sort_by_key(|e| e.manifest.name.to_lowercase());
    out
}

/// Gets extensions ready on threads of their own and wakes the window with them.
pub(super) struct Installer {
    tx: Sender<Result<Staged, Failure>>,
    rx: Receiver<Result<Staged, Failure>>,
    wake: AppWakeHandle,
    pub busy: bool,
}

impl Installer {
    pub(super) fn new(wake: AppWakeHandle) -> Self {
        let (tx, rx) = channel();
        Self {
            tx,
            rx,
            wake,
            busy: false,
        }
    }

    /// The window is another one now.
    pub(super) fn wakes(&mut self, wake: AppWakeHandle) {
        self.wake = wake;
    }

    pub(super) fn start(&mut self, job: Job) {
        if self.busy {
            return;
        }
        self.busy = true;
        let (tx, wake) = (self.tx.clone(), self.wake);
        let _ = std::thread::Builder::new()
            .name("sonari-extension".into())
            .spawn(move || {
                let _ = tx.send(stage(job));
                wake.wake();
            });
    }

    pub(super) fn take(&mut self) -> Option<Result<Staged, Failure>> {
        let done = self.rx.try_recv().ok()?;
        self.busy = false;
        Some(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zip::write::SimpleFileOptions;

    fn package(files: &[(&str, &str)]) -> Vec<u8> {
        let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, body) in files {
            out.start_file(*name, SimpleFileOptions::default()).unwrap();
            out.write_all(body.as_bytes()).unwrap();
        }
        out.finish().unwrap().into_inner()
    }

    #[test]
    fn an_extension_two_profiles_have_goes_with_the_last() {
        let root = std::env::temp_dir().join(format!("mako-ext-users-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join("bloqueador-abcdefgh");
        std::fs::create_dir_all(&folder).unwrap();
        assert!(users(&folder).is_empty());
        // As one that was there before there were profiles.
        std::fs::write(folder.with_extension("id"), "abc").unwrap();
        assert_eq!(users(&folder), [FIRST]);
        set_users(&folder, &[FIRST.to_string(), "p2".to_string()]);
        assert_eq!(users(&folder), [FIRST, "p2"]);
        let_go(&folder, FIRST);
        assert!(folder.is_dir(), "the other has it");
        assert_eq!(users(&folder), ["p2"]);
        let_go(&folder, "p2");
        assert!(!folder.exists() && !folder.with_extension("id").exists() && !folder.with_extension("users").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_package_unpacks_without_chromes_own_folders_and_never_outside() {
        let dir = std::env::temp_dir().join(format!("sonari-ext-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bytes = package(&[
            ("manifest.json", r#"{"manifest_version":3,"name":"T","version":"1"}"#),
            ("js/a.js", "1"),
            ("_metadata/verified_contents.json", "{}"),
        ]);
        unpack(&bytes, &dir).unwrap();
        assert!(dir.join("js/a.js").is_file());
        assert!(!dir.join("_metadata").exists());
        assert_eq!(read_manifest(&dir).unwrap().name, "T");
        let evil = package(&[("../escaped.txt", "x")]);
        assert_eq!(unpack(&evil, &dir), Err(Failure::Unpack));
        assert!(!dir.parent().unwrap().join("escaped.txt").exists());
        assert_eq!(unpack(b"<html>", &dir), Err(Failure::NotAnExtension));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn folder_names_are_safe_and_stable() {
        let a = slot_of("uBlock Origin / Lite");
        assert!(!a.contains(['/', '\\', ' ', '.']), "{a}");
        assert_eq!(a, slot_of("uBlock Origin / Lite"));
        assert_ne!(a, slot_of("uBlock Origin : Lite"));
    }
}
