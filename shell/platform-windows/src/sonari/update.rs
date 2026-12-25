//! Sonari's own newer versions: found, brought, checked and put in this one's place.
//!
//! One [`Updater`] serves all the windows. What takes time runs on a thread of its own and rings the
//! windows as it goes. A release says what is in it, signed ([`Manifest`]); its program is written
//! beside the one that runs (`mako-sonari.exe.new`) and has to be exactly what was signed.
//!
//! Windows lets the file of a running program be renamed, not written over: this one steps aside
//! (`mako-sonari.exe.old`) and the new one takes its name, so that shortcuts, the taskbar and the
//! default browser go on working. The old file goes the next time Sonari starts.

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use sha2::{Digest, Sha256};
use shell_core::sonari::update::{Manifest, Reopen, Stage, Trouble, Version, from_hex};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Security::Cryptography::{
    BCRYPT_ECCPUBLIC_BLOB, BCRYPT_ECDSA_P256_ALG_HANDLE, BCRYPT_ECDSA_PUBLIC_P256_MAGIC, BCRYPT_FLAGS, BCRYPT_KEY_HANDLE, BCryptDestroyKey,
    BCryptImportKeyPair, BCryptVerifySignature,
};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
use windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;

use crate::app_window::AppWakeHandle;
use crate::web::{Server, Streamed, stream};

/// Where the releases are, for people.
pub(super) const PAGE: &str = "https://github.com/trymakos/sonari/releases";
/// Where the changes of `version` are told, for people.
pub(super) fn page_of(version: Version) -> String {
    format!("{PAGE}/tag/v{version}")
}

const HOST: &str = "github.com";
const RELEASES: &str = "/trymakos/sonari/releases";
/// The public half of the key releases are signed with. `scripts/sonari-update-key.ps1` makes both;
/// with none here, no release is trusted and none is looked for.
const KEY: &str = include_str!("update-key.txt");
/// A build to try updating with: the port of a server of this PC's and the key it signs with, both
/// set when it is built. A Sonari for people has none, and nothing can give it one later.
const TRIAL: Option<&str> = option_env!("SONARI_UPDATE_TRIAL");

/// The Sonari with this process number is waited for before this one opens.
const AFTER_ARG: &str = "--after";
/// The windows of the Sonari before this one open again.
const REOPEN_ARG: &str = "--reopen";
/// Only says that it starts: a new version is asked before it takes the old one's place.
const CHECK_ARG: &str = "--check";
/// Takes back what Sonari wrote in Windows' registry. Its uninstaller asks for it.
const UNINSTALL_ARG: &str = "--uninstall";
/// How long a new version has to say that it starts.
const STARTING_WAITS: Duration = Duration::from_secs(30);
/// How long the one before has to end.
const ENDING_WAITS_MS: u32 = 30_000;
/// Sonari opens in peace before it looks for anything.
const SETTLES: Duration = Duration::from_secs(20);
/// How often the windows are asked whether it is time to look again: one that nobody touches hears
/// of nothing else. It costs a wake, and draws nothing.
const ASKS_EVERY: Duration = Duration::from_secs(15 * 60);
/// What a release says of itself is a few lines.
const MANIFEST_MOST: usize = 64 << 10;
/// How often the windows hear how much came.
const TELLS_EVERY: Duration = Duration::from_millis(150);

/// Where releases are asked for, and whose signature counts.
#[derive(Clone, Debug)]
struct Source {
    server: Server,
    key: Option<[u8; 64]>,
}

impl Source {
    fn release() -> Self {
        if let Some((port, key)) = TRIAL.and_then(|trial| trial.split_once(' '))
            && let Ok(port) = port.parse()
        {
            return Self { server: Server::here(port), key: from_hex(key) };
        }
        let key = KEY.lines().map(str::trim).find(|line| !line.is_empty() && !line.starts_with('#'));
        Self { server: Server::https(HOST), key: key.and_then(from_hex) }
    }

    fn manifest(&self) -> String {
        format!("{RELEASES}/latest/download/sonari-update.json")
    }

    fn program(&self, manifest: &Manifest) -> String {
        format!("{RELEASES}/download/v{}/{}", manifest.version, manifest.file)
    }
}

/// What the windows see of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Look {
    pub(super) stage: Stage,
    /// When a look last found out what there is, in seconds since 1970.
    pub(super) checked: Option<i64>,
}

#[derive(Default)]
struct State {
    look: Look,
    /// Goes up with every change.
    round: u64,
    /// What `*.new` is, once it is here and checked.
    ready: Option<Manifest>,
    asked: Option<Instant>,
}

/// What the windows and the thread at work have together.
#[derive(Default)]
struct Told {
    state: Mutex<State>,
    stop: AtomicBool,
    bells: Mutex<Vec<AppWakeHandle>>,
}

impl Told {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tell(&self, stage: Stage) {
        {
            let mut state = self.state();
            if state.look.stage == stage {
                return;
            }
            state.look.stage = stage;
            state.round += 1;
        }
        self.ring();
    }

    fn ring(&self) {
        for bell in self.bells.lock().unwrap_or_else(PoisonError::into_inner).iter() {
            bell.wake();
        }
    }
}

/// The program that runs, as its file was when it started.
#[derive(Clone, Debug)]
struct Program {
    path: PathBuf,
    stamp: Option<(SystemTime, u64)>,
}

impl Program {
    fn at(path: PathBuf) -> Self {
        let stamp = stamp(&path);
        Self { path, stamp }
    }

    /// Its file's name with `ending` after it, beside it.
    fn beside(&self, ending: &str) -> PathBuf {
        let mut name: OsString = self.path.clone().into_os_string();
        name.push(ending);
        PathBuf::from(name)
    }

    fn waiting(&self) -> PathBuf {
        self.beside(".new")
    }

    /// Whether another program has its place already: an installer ran meanwhile.
    fn was_replaced(&self) -> bool {
        stamp(&self.path) != self.stamp
    }
}

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Finds, brings and puts in place newer versions of the Sonari that runs. Without a version of its
/// own (a test's windows) it never does anything.
#[derive(Default)]
pub(super) struct Updater {
    about: Option<Arc<About>>,
    told: Arc<Told>,
    opened: Option<Instant>,
}

struct About {
    here: Version,
    program: Program,
    source: Source,
    /// Whether the program at a path starts on this PC.
    starts: fn(&Path) -> bool,
}

impl Updater {
    /// For the program that runs, of `version`.
    pub(super) fn new(version: &str) -> Self {
        let about = Version::parse(version)
            .zip(std::env::current_exe().ok())
            .map(|(here, path)| Arc::new(About { here, program: Program::at(path), source: Source::release(), starts }));
        let updater = Self { about, told: Arc::default(), opened: Some(Instant::now()) };
        if updater.trusts() {
            keep_asking(&updater.told, SETTLES + Duration::from_millis(100), ASKS_EVERY);
        }
        updater
    }

    /// Whether it has the key releases are signed with: without one there is nothing to look for.
    fn trusts(&self) -> bool {
        self.about.as_ref().is_some_and(|about| about.source.key.is_some())
    }

    pub(super) fn version(&self) -> String {
        self.about.as_ref().map(|about| about.here.to_string()).unwrap_or_default()
    }

    /// The program's own file, for its icon.
    pub(super) fn program(&self) -> Option<&Path> {
        self.about.as_ref().map(|about| about.program.path.as_path())
    }

    /// The windows that hear of what changes.
    pub(super) fn rings(&self, bells: Vec<AppWakeHandle>) {
        *self.told.bells.lock().unwrap_or_else(PoisonError::into_inner) = bells;
    }

    /// How it stands, and a number that goes up with every change.
    pub(super) fn look(&self) -> (u64, Look) {
        let state = self.told.state();
        (state.round, state.look)
    }

    /// Looks for a new version, and brings it, when it is time to. `opened` when the person is
    /// looking at the updates: then the first look does not wait for Sonari to settle.
    pub(super) fn look_when_due(&self, opened: bool) {
        let settled = opened || self.opened.is_some_and(|at| at.elapsed() >= SETTLES);
        let due = {
            let state = self.told.state();
            state.look.stage.is_due(state.asked.map(|at| at.elapsed()))
        };
        if settled && self.trusts() && due {
            self.look_now(true);
        }
    }

    /// Looks for a new version now, and has it brought when `bring`.
    pub(super) fn look_now(&self, bring: bool) {
        let Some(about) = self.about.clone() else {
            return;
        };
        {
            let mut state = self.told.state();
            if state.look.stage.is_busy() {
                return;
            }
            state.asked = Some(Instant::now());
            // One that is ready stays so on screen while a newer one is looked for.
            if state.ready.is_none() {
                state.look.stage = Stage::Looking;
                state.round += 1;
            }
        }
        self.told.stop.store(false, Ordering::Relaxed);
        self.told.ring();
        let told = self.told.clone();
        let work = move || {
            let found = find(&about, &told, bring);
            settle(&about, &told, found);
        };
        if std::thread::Builder::new().name("sonari-update".into()).spawn(work).is_err() {
            self.told.tell(Stage::Failed(Trouble::Unavailable));
        }
    }

    /// Gives up on what is coming.
    pub(super) fn cancel(&self) {
        self.told.stop.store(true, Ordering::Relaxed);
    }

    /// Whether a new version takes this one's place when Sonari ends.
    pub(super) fn is_ready(&self) -> bool {
        self.told.state().ready.is_some()
    }

    /// Sonari ends: the version that is ready, if any, is the one that opens next.
    pub(super) fn put_in_place(&self) {
        if let Some(about) = &self.about {
            let ready = self.told.state().ready.take();
            if let Some(manifest) = ready {
                let _ = swap(&about.program, &manifest);
            }
        }
    }

    /// Starts Sonari again, to open `windows` once this one has ended: as the version that is ready,
    /// put in this one's place, or as it is when none is. False, with everything as it was, when that
    /// could not be.
    pub(super) fn start_again(&self, windows: &Reopen) -> bool {
        let Some(about) = &self.about else {
            return false;
        };
        let ready = self.told.state().ready.take();
        let file = reopen_file();
        if let Some(json) = windows.to_json() {
            super::write_atomically(&file, &json);
        }
        let swapped = match ready.map(|manifest| swap(&about.program, &manifest)).transpose() {
            Ok(swapped) => swapped,
            Err(trouble) => {
                let _ = std::fs::remove_file(&file);
                self.told.tell(Stage::Failed(trouble));
                return false;
            }
        };
        let next = std::process::Command::new(&about.program.path)
            .args([REOPEN_ARG, AFTER_ARG, &std::process::id().to_string()])
            .spawn();
        match next {
            Ok(next) => {
                // SAFETY: Lets the one just started come to the front, as this one may.
                let _ = unsafe { AllowSetForegroundWindow(next.id()) };
                true
            }
            Err(_) => {
                let _ = std::fs::remove_file(&file);
                if let Some(swapped) = swapped {
                    swapped.undo(&about.program);
                    let _ = std::fs::remove_file(about.program.waiting());
                    self.told.tell(Stage::Failed(Trouble::Untrusted));
                }
                false
            }
        }
    }

    /// Clears away what the version before left, and tells Windows' list of apps which one is here.
    pub(super) fn tidy(&self) {
        let Some(about) = self.about.clone() else {
            return;
        };
        let _ = std::thread::Builder::new().name("sonari-tidy".into()).spawn(move || {
            clear_old(&about.program);
            crate::default_apps::refresh_sonari_entry(&about.program.path, &about.here.to_string());
        });
    }
}

/// Wakes the windows after `first` and then `every` so often, for as long as there is an updater.
fn keep_asking(told: &Arc<Told>, first: Duration, every: Duration) {
    let told = Arc::downgrade(told);
    let work = move || {
        std::thread::sleep(first);
        while let Some(told) = told.upgrade() {
            told.ring();
            drop(told);
            std::thread::sleep(every);
        }
    };
    let _ = std::thread::Builder::new().name("sonari-update-clock".into()).spawn(work);
}

/// What a look came to: the stage, and the release behind it.
type Found = (Stage, Option<Manifest>);

/// Finds out whether there is a newer version, and brings it when `bring`.
fn find(about: &About, told: &Told, bring: bool) -> Found {
    let mut json = Vec::new();
    let asked = stream(&about.source.server, &about.source.manifest(), |part| {
        json.extend_from_slice(part);
        json.len() <= MANIFEST_MOST
    });
    match asked {
        Streamed::Whole => {}
        Streamed::Unreachable => return (Stage::Failed(Trouble::Offline), None),
        Streamed::Nothing | Streamed::Stopped => return (Stage::Failed(Trouble::Unavailable), None),
    }
    let Some(manifest) = String::from_utf8(json).ok().and_then(|json| Manifest::read(&json)) else {
        return (Stage::Failed(Trouble::Unavailable), None);
    };
    if !about.source.key.is_some_and(|key| is_signed(&manifest, &key)) {
        return (Stage::Failed(Trouble::Untrusted), None);
    }
    if manifest.version <= about.here {
        return (Stage::Newest, None);
    }
    let version = manifest.version;
    // Brought before, by a Sonari that ended without putting it in place.
    if is_it(&about.program.waiting(), &manifest) {
        return (Stage::Ready { version }, Some(manifest));
    }
    if !bring {
        return (Stage::Found { version, size: manifest.size }, None);
    }
    match fetch(about, told, &manifest) {
        Ok(true) => (Stage::Ready { version }, Some(manifest)),
        Ok(false) => (Stage::Found { version, size: manifest.size }, None),
        Err(trouble) => (Stage::Failed(trouble), None),
    }
}

/// Brings the program of `manifest` beside this one. False when it was given up.
fn fetch(about: &About, told: &Told, manifest: &Manifest) -> Result<bool, Trouble> {
    let part = about.program.beside(".part");
    let mut brought = fetch_into(&part, about, told, manifest);
    // One that Windows does not let start, or that cannot, would leave no Sonari at all.
    if brought == Ok(true) && !(about.starts)(&part) {
        brought = Err(Trouble::Untrusted);
    }
    if brought == Ok(true) && again(|| std::fs::rename(&part, about.program.waiting())).is_err() {
        let _ = std::fs::remove_file(&part);
        return Err(Trouble::Folder);
    }
    if brought != Ok(true) {
        let _ = std::fs::remove_file(&part);
    }
    brought
}

fn fetch_into(part: &Path, about: &About, told: &Told, manifest: &Manifest) -> Result<bool, Trouble> {
    let mut file = File::create(part).map_err(|_| Trouble::Folder)?;
    let coming = |got| Stage::Coming { version: manifest.version, got, size: manifest.size };
    told.tell(coming(0));
    let (mut hash, mut got, mut said) = (Sha256::new(), 0u64, Instant::now());
    let mut trouble = None;
    let asked = stream(&about.source.server, &about.source.program(manifest), |bytes| {
        got += bytes.len() as u64;
        if got > manifest.size {
            trouble = Some(Trouble::Untrusted);
        } else if file.write_all(bytes).is_err() {
            trouble = Some(Trouble::Folder);
        }
        hash.update(bytes);
        if said.elapsed() >= TELLS_EVERY {
            said = Instant::now();
            told.tell(coming(got));
        }
        trouble.is_none() && !told.stop.load(Ordering::Relaxed)
    });
    if let Some(trouble) = trouble {
        return Err(trouble);
    }
    match asked {
        Streamed::Stopped => return Ok(false),
        Streamed::Unreachable => return Err(Trouble::Offline),
        Streamed::Nothing => return Err(Trouble::Unavailable),
        // A connection that ended early reads as one that ended.
        Streamed::Whole if got < manifest.size => return Err(Trouble::Offline),
        Streamed::Whole => {}
    }
    if hash.finalize().as_slice() != manifest.sha256 {
        return Err(Trouble::Untrusted);
    }
    file.sync_all().map_err(|_| Trouble::Folder)?;
    Ok(true)
}

/// Whether the program at `path` starts, and says so, on this PC.
fn starts(path: &Path) -> bool {
    let Ok(mut trial) = std::process::Command::new(path).arg(CHECK_ARG).spawn() else {
        return false;
    };
    let from = Instant::now();
    while from.elapsed() < STARTING_WAITS {
        match trial.try_wait() {
            Ok(Some(ended)) => return ended.success(),
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => break,
        }
    }
    let _ = trial.kill();
    let _ = trial.wait();
    false
}

/// Does what Sonari was started for when that is no window. False when it is to open one.
pub(super) fn errand(args: &[String]) -> bool {
    match args {
        [only] if only == CHECK_ARG => true,
        [only] if only == UNINSTALL_ARG => {
            if let Ok(exe) = std::env::current_exe() {
                crate::default_apps::unregister_sonari_browser(&exe);
            }
            // The sites that were apps have no Sonari to open them.
            super::app_identity::unregister_all();
            true
        }
        _ => false,
    }
}

/// Writes down what a look came to.
fn settle(about: &About, told: &Told, (stage, manifest): Found) {
    {
        let mut state = told.state();
        let stage = match (stage, &state.ready) {
            // What was ready before still is.
            (Stage::Failed(_), Some(ready)) => Stage::Ready { version: ready.version },
            _ => stage,
        };
        if !matches!(stage, Stage::Failed(_)) {
            state.look.checked = Some(super::now_secs());
        }
        if stage == Stage::Newest {
            // Nothing newer is offered (any more): what may be here of one goes.
            state.ready = None;
            let _ = std::fs::remove_file(about.program.waiting());
        }
        if manifest.is_some() {
            state.ready = manifest;
        }
        state.look.stage = stage;
        state.round += 1;
    }
    told.ring();
}

/// Whether `manifest` was signed with the private half of `key`.
fn is_signed(manifest: &Manifest, key: &[u8; 64]) -> bool {
    let hash = Sha256::digest(manifest.signed_text());
    // BCRYPT_ECCKEY_BLOB: what it is, the length of one coordinate, the two of them.
    let mut blob = Vec::with_capacity(8 + key.len());
    blob.extend_from_slice(&BCRYPT_ECDSA_PUBLIC_P256_MAGIC.to_le_bytes());
    blob.extend_from_slice(&32u32.to_le_bytes());
    blob.extend_from_slice(key);
    let mut handle = BCRYPT_KEY_HANDLE::default();
    // SAFETY: The buffers outlive the calls that read them; the key is destroyed once, when made.
    unsafe {
        if BCryptImportKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, None, BCRYPT_ECCPUBLIC_BLOB, &mut handle, &blob, 0).is_err() {
            return false;
        }
        let good = BCryptVerifySignature(handle, None, &hash, &manifest.signature, BCRYPT_FLAGS(0)).is_ok();
        let _ = BCryptDestroyKey(handle);
        good
    }
}

/// Whether the file at `path` is the program of `manifest`, whole.
fn is_it(path: &Path, manifest: &Manifest) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    if file.metadata().map(|meta| meta.len()).ok() != Some(manifest.size) {
        return false;
    }
    let mut hash = Sha256::new();
    let mut part = vec![0u8; 256 << 10];
    loop {
        match file.read(&mut part) {
            Ok(0) => return hash.finalize().as_slice() == manifest.sha256,
            Ok(n) => hash.update(&part[..n]),
            Err(_) => return false,
        }
    }
}

/// The program that ran, stepped aside for the new one.
#[derive(Debug)]
struct Swapped {
    /// `None` when another program had its place already.
    old: Option<PathBuf>,
}

impl Swapped {
    /// Puts everything back as it was.
    fn undo(self, program: &Program) {
        if let Some(old) = self.old
            && again(|| std::fs::rename(&program.path, program.waiting())).is_ok()
        {
            let _ = again(|| std::fs::rename(&old, &program.path));
        }
    }
}

/// Puts the program of `manifest`, brought beside `program`, in its place.
fn swap(program: &Program, manifest: &Manifest) -> Result<Swapped, Trouble> {
    let new = program.waiting();
    if program.was_replaced() {
        let _ = std::fs::remove_file(new);
        return Ok(Swapped { old: None });
    }
    // It may have waited for days: still the one that was checked.
    if !is_it(&new, manifest) {
        let _ = std::fs::remove_file(new);
        return Err(Trouble::Untrusted);
    }
    let old = (0..100)
        .map(|n| program.beside(&if n == 0 { ".old".to_string() } else { format!(".old{n}") }))
        .find(|path| !path.exists() || std::fs::remove_file(path).is_ok())
        .ok_or(Trouble::Folder)?;
    again(|| std::fs::rename(&program.path, &old)).map_err(|_| Trouble::Folder)?;
    if again(|| std::fs::rename(&new, &program.path)).is_err() {
        let _ = again(|| std::fs::rename(&old, &program.path));
        return Err(Trouble::Folder);
    }
    Ok(Swapped { old: Some(old) })
}

/// Does `work`, again for a moment while it fails: a file just written is often still being read by
/// what guards the PC.
fn again(work: impl Fn() -> io::Result<()>) -> io::Result<()> {
    let mut done = work();
    for _ in 0..20 {
        if done.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
        done = work();
    }
    done
}

/// Removes the versions that stepped aside for `program`, and what was only half brought.
fn clear_old(program: &Program) {
    let (Some(folder), Some(name)) = (program.path.parent(), program.path.file_name().and_then(|n| n.to_str())) else {
        return;
    };
    let old = format!("{name}.old");
    let part = format!("{name}.part");
    for file in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let found = file.file_name();
        let left = found.to_str().is_some_and(|found| {
            found == part || found.strip_prefix(&old).is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
        });
        if left {
            let _ = again(|| std::fs::remove_file(file.path()));
        }
    }
}

fn reopen_file() -> PathBuf {
    super::data_dir().join("sonari-reopen.json")
}

/// What Sonari was started with.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Launch {
    after: Option<u32>,
    reopen: bool,
    /// Addresses, files and `--private`.
    pub(super) args: Vec<String>,
}

impl Launch {
    pub(super) fn read(args: &[String]) -> Self {
        let mut launch = Self::default();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                AFTER_ARG => launch.after = args.next().and_then(|n| n.parse().ok()),
                REOPEN_ARG => launch.reopen = true,
                _ => launch.args.push(arg.clone()),
            }
        }
        launch
    }

    /// Waits for the Sonari this one takes over from: the two cannot have the same folders at once.
    /// Whether there was one.
    pub(super) fn wait(&self) -> bool {
        let Some(process) = self.after else {
            return false;
        };
        // SAFETY: Only waits for a process to end; one that has already is not found.
        unsafe {
            if let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, process) {
                let _ = WaitForSingleObject(process, ENDING_WAITS_MS);
                let _ = CloseHandle(process);
            }
        }
        true
    }

    /// The windows to open again, when it was started for that.
    pub(super) fn windows(&self) -> Reopen {
        let read = || Reopen::from_json(&std::fs::read_to_string(reopen_file()).ok()?);
        self.reopen.then(read).flatten().unwrap_or_default()
    }

    /// They are open: they are not to be opened another time.
    pub(super) fn done(&self) {
        if self.reopen {
            let _ = std::fs::remove_file(reopen_file());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use windows::Win32::Security::Cryptography::{BCryptExportKey, BCryptFinalizeKeyPair, BCryptGenerateKeyPair, BCryptSignHash};

    /// A key made for one test.
    struct Signer {
        handle: BCRYPT_KEY_HANDLE,
        public: [u8; 64],
    }

    impl Signer {
        fn new() -> Self {
            let mut handle = BCRYPT_KEY_HANDLE::default();
            let mut blob = [0u8; 72];
            let mut size = 0;
            // SAFETY: Makes a key of this test's own; the buffers outlive the calls.
            unsafe {
                assert!(BCryptGenerateKeyPair(BCRYPT_ECDSA_P256_ALG_HANDLE, &mut handle, 256, 0).is_ok());
                assert!(BCryptFinalizeKeyPair(handle, 0).is_ok());
                assert!(BCryptExportKey(handle, None, BCRYPT_ECCPUBLIC_BLOB, Some(&mut blob), &mut size, 0).is_ok());
            }
            assert_eq!(size, 72);
            Self { handle, public: blob[8..].try_into().unwrap() }
        }

        fn release(&self, version: &str, program: &[u8]) -> Manifest {
            let mut manifest = Manifest {
                version: Version::parse(version).unwrap(),
                file: "mako-sonari.exe".into(),
                size: program.len() as u64,
                sha256: Sha256::digest(program).into(),
                signature: [0; 64],
            };
            let hash = Sha256::digest(manifest.signed_text());
            let mut size = 0;
            // SAFETY: As above.
            let signed = unsafe { BCryptSignHash(self.handle, None, &hash, Some(&mut manifest.signature), &mut size, BCRYPT_FLAGS(0)) };
            assert!(signed.is_ok() && size == 64);
            manifest
        }
    }

    impl Drop for Signer {
        fn drop(&mut self) {
            // SAFETY: Made in `new`.
            let _ = unsafe { BCryptDestroyKey(self.handle) };
        }
    }

    fn json(m: &Manifest) -> Vec<u8> {
        use shell_core::sonari::update::to_hex;
        serde_json::json!({
            "version": m.version.to_string(), "file": m.file, "size": m.size,
            "sha256": to_hex(&m.sha256), "signature": to_hex(&m.signature),
        })
        .to_string()
        .into_bytes()
    }

    /// Answers `requests` on this PC with what `files` has at the address asked for.
    fn serve(files: Vec<(String, Vec<u8>)>, requests: usize) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let served = std::thread::spawn(move || {
            let mut asked = Vec::new();
            for _ in 0..requests {
                let (mut socket, _) = listener.accept().unwrap();
                let mut lines = BufReader::new(socket.try_clone().unwrap()).lines();
                let first = lines.next().unwrap().unwrap();
                while lines.next().is_some_and(|line| !line.unwrap().is_empty()) {}
                let path = first.split(' ').nth(1).unwrap().to_string();
                let found = files.iter().find(|(at, _)| *at == path);
                let (status, body) = found.map_or(("404 Not Found", &[][..]), |(_, body)| ("200 OK", body));
                let _ = write!(socket, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = socket.write_all(body);
                asked.push(path);
            }
            asked
        });
        (port, served)
    }

    const LATEST: &str = "/trymakos/sonari/releases/latest/download/sonari-update.json";
    const PROGRAM: &str = "/trymakos/sonari/releases/download/v0.2.0/mako-sonari.exe";
    const OLD: &[u8] = b"the one that runs";
    const NEW: &[u8] = b"the one that is newer";

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("sonari-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn about(folder: &Path, port: u16, key: [u8; 64]) -> About {
        let path = folder.join("mako-sonari.exe");
        std::fs::write(&path, OLD).unwrap();
        About {
            here: Version::parse("0.1.0").unwrap(),
            program: Program::at(path),
            source: Source { server: Server::here(port), key: Some(key) },
            starts: |_| true,
        }
    }

    fn files_in(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    #[test]
    fn a_newer_version_is_brought_checked_and_takes_the_old_ones_name() {
        let signer = Signer::new();
        let release = signer.release("0.2.0", NEW);
        let (port, served) = serve(vec![(LATEST.into(), json(&release)), (PROGRAM.into(), NEW.to_vec())], 3);
        let folder = folder("whole");
        let about = about(&folder, port, signer.public);
        let told = Told::default();
        let version = release.version;

        // Only looked for, it is not brought.
        assert_eq!(find(&about, &told, false), (Stage::Found { version, size: NEW.len() as u64 }, None));
        assert_eq!(files_in(&folder), ["mako-sonari.exe"]);
        let found = find(&about, &told, true);
        assert_eq!(found, (Stage::Ready { version }, Some(release.clone())));
        assert_eq!(served.join().unwrap(), [LATEST, LATEST, PROGRAM]);
        settle(&about, &told, found);
        assert_eq!(told.state().look.stage, Stage::Ready { version });
        assert!(told.state().look.checked.is_some());
        assert_eq!(files_in(&folder), ["mako-sonari.exe", "mako-sonari.exe.new"]);
        assert_eq!(std::fs::read(&about.program.path).unwrap(), OLD, "nothing changes until it is put in place");

        let swapped = swap(&about.program, &release).unwrap();
        assert_eq!(std::fs::read(&about.program.path).unwrap(), NEW);
        assert_eq!(files_in(&folder), ["mako-sonari.exe", "mako-sonari.exe.old"]);
        // The new one would not start.
        swapped.undo(&about.program);
        assert_eq!(std::fs::read(&about.program.path).unwrap(), OLD);
        assert_eq!(files_in(&folder), ["mako-sonari.exe", "mako-sonari.exe.new"]);

        swap(&about.program, &release).unwrap();
        clear_old(&about.program);
        assert_eq!(files_in(&folder), ["mako-sonari.exe"]);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn what_was_not_signed_or_is_not_what_was_signed_never_stays() {
        let (signer, other) = (Signer::new(), Signer::new());
        let release = signer.release("0.2.0", NEW);
        let folder = folder("refused");
        let refused = |manifest: &Manifest, program: &[u8], requests| {
            let (port, served) = serve(vec![(LATEST.into(), json(manifest)), (PROGRAM.into(), program.to_vec())], requests);
            let about = about(&folder, port, signer.public);
            let found = find(&about, &Told::default(), true);
            served.join().unwrap();
            assert_eq!(files_in(&folder), ["mako-sonari.exe"]);
            found.0
        };
        let untrusted = Stage::Failed(Trouble::Untrusted);
        assert_eq!(refused(&other.release("0.2.0", NEW), NEW, 1), untrusted, "another's key");
        let relabelled = Manifest { version: Version::parse("0.3.0").unwrap(), ..release.clone() };
        assert_eq!(refused(&relabelled, NEW, 1), untrusted, "an old program as a new one");
        assert_eq!(refused(&release, b"the one that is NEWER", 2), untrusted, "another file as large");
        assert_eq!(refused(&release, b"the one that is newer and larger", 2), untrusted);
        assert_eq!(refused(&release, b"cut", 2), Stage::Failed(Trouble::Offline));
        assert_eq!(refused(&signer.release("0.1.0", NEW), NEW, 1), Stage::Newest, "the same again");
        assert_eq!(refused(&signer.release("0.0.9", NEW), NEW, 1), Stage::Newest, "never back to an older one");
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn one_that_does_not_start_here_is_not_kept() {
        let signer = Signer::new();
        let release = signer.release("0.2.0", NEW);
        let folder = folder("starts");
        let (port, served) = serve(vec![(LATEST.into(), json(&release)), (PROGRAM.into(), NEW.to_vec())], 2);
        // The words of a test are no program: Windows says no.
        let about = About { starts, ..about(&folder, port, signer.public) };
        assert_eq!(find(&about, &Told::default(), true).0, Stage::Failed(Trouble::Untrusted));
        served.join().unwrap();
        assert_eq!(files_in(&folder), ["mako-sonari.exe"]);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn only_what_is_asked_alone_is_an_errand() {
        assert!(errand(&["--check".to_string()]));
        assert!(!errand(&[]));
        assert!(!errand(&["https://a.com/".to_string()]));
        assert!(!errand(&["--check".to_string(), "https://a.com/".to_string()]));
    }

    #[test]
    fn a_look_that_fails_says_why_and_leaves_what_was_ready() {
        let signer = Signer::new();
        let folder = folder("fails");
        let (port, served) = serve(Vec::new(), 1);
        let about = about(&folder, port, signer.public);
        let told = Told::default();
        assert_eq!(find(&about, &told, true).0, Stage::Failed(Trouble::Unavailable), "no release yet");
        served.join().unwrap();
        // The server is gone.
        let found = find(&about, &told, true);
        assert_eq!(found.0, Stage::Failed(Trouble::Offline));
        settle(&about, &told, found);
        assert_eq!(told.state().look, Look { stage: Stage::Failed(Trouble::Offline), checked: None });
        let release = signer.release("0.2.0", NEW);
        std::fs::write(about.program.waiting(), NEW).unwrap();
        settle(&about, &told, (Stage::Ready { version: release.version }, Some(release.clone())));
        settle(&about, &told, (Stage::Failed(Trouble::Offline), None));
        assert_eq!(told.state().look.stage, Stage::Ready { version: release.version });
        // The release was taken back: what was brought of it goes.
        settle(&about, &told, (Stage::Newest, None));
        assert!(told.state().ready.is_none());
        assert_eq!(files_in(&folder), ["mako-sonari.exe"]);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn one_brought_before_is_not_brought_again_and_one_given_up_leaves_nothing() {
        let signer = Signer::new();
        let release = signer.release("0.2.0", NEW);
        let version = release.version;
        let folder = folder("before");
        let (port, served) = serve(vec![(LATEST.into(), json(&release)), (PROGRAM.into(), NEW.to_vec())], 3);
        let about = about(&folder, port, signer.public);
        let told = Told::default();
        told.stop.store(true, Ordering::Relaxed);
        assert_eq!(find(&about, &told, true).0, Stage::Found { version, size: NEW.len() as u64 });
        assert_eq!(files_in(&folder), ["mako-sonari.exe"]);
        std::fs::write(about.program.waiting(), NEW).unwrap();
        assert_eq!(find(&about, &told, true).0, Stage::Ready { version });
        assert_eq!(served.join().unwrap(), [LATEST, PROGRAM, LATEST]);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_program_changed_since_is_never_put_in_place() {
        let signer = Signer::new();
        let release = signer.release("0.2.0", NEW);
        let folder = folder("changed");
        let about = about(&folder, 1, signer.public);
        std::fs::write(about.program.waiting(), b"something else altogether").unwrap();
        assert_eq!(swap(&about.program, &release).unwrap_err(), Trouble::Untrusted);
        assert_eq!(files_in(&folder), ["mako-sonari.exe"]);
        assert_eq!(std::fs::read(&about.program.path).unwrap(), OLD);
        // An installer put its own there meanwhile: that one stays. Of another size, for a test is
        // so quick that both may have the same time.
        std::fs::write(about.program.waiting(), NEW).unwrap();
        std::fs::write(&about.program.path, b"brought by an installer").unwrap();
        assert!(swap(&about.program, &release).unwrap().old.is_none());
        assert_eq!(std::fs::read(&about.program.path).unwrap(), b"brought by an installer");
        assert_eq!(files_in(&folder), ["mako-sonari.exe"]);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn only_what_stepped_aside_is_cleared_away() {
        let folder = folder("clear");
        let program = Program::at(folder.join("mako-sonari.exe"));
        for name in ["", ".new", ".old", ".old1", ".part", ".old-mine", ".older"] {
            std::fs::write(program.beside(name), b"x").unwrap();
        }
        std::fs::write(folder.join("mako-sonari.old-1202.exe"), b"x").unwrap();
        clear_old(&program);
        assert_eq!(
            files_in(&folder),
            ["mako-sonari.exe", "mako-sonari.exe.new", "mako-sonari.exe.old-mine", "mako-sonari.exe.older", "mako-sonari.old-1202.exe"]
        );
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_launch_keeps_what_is_for_it_from_what_is_to_open() {
        let args = |list: &[&str]| list.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        let launch = Launch::read(&args(&["--reopen", "--after", "1234"]));
        assert_eq!(launch, Launch { after: Some(1234), reopen: true, args: Vec::new() });
        let plain = Launch::read(&args(&["https://a.com/", "--private"]));
        assert_eq!(plain, Launch { args: args(&["https://a.com/", "--private"]), ..Launch::default() });
        assert!(plain.windows().windows.is_empty(), "nothing is opened again unasked");
        // One that never was, or has ended, is not waited for.
        Launch { after: Some(u32::MAX - 3), ..Launch::default() }.wait();
    }

    #[test]
    fn with_no_version_of_its_own_it_does_nothing() {
        let updater = Updater::default();
        updater.look_when_due(true);
        updater.look_now(true);
        updater.put_in_place();
        assert!(!updater.start_again(&Reopen::default()) && !updater.is_ready());
        assert_eq!(updater.look(), (0, Look::default()));
    }
}
