//! The packs of languages on this computer: fetched from Mozilla's own store when the person asks
//! for them and never otherwise, one after the other, each of its files kept only when it is the
//! one that `shell-core` lists, byte for byte.

use std::collections::{HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use flate2::write::GzDecoder;
use sha2::{Digest, Sha256};
use shell_core::sonari::translate::{Pack, Piece, packs};

use crate::app_window::AppWakeHandle;
use crate::web::{self, Server, Streamed};

const HOST: &str = "storage.googleapis.com";
/// Where the files are on it.
const STORE: &str = "/moz-fx-translations-data--303e-prod-translations-data/";
/// The windows hear of what came no more often than this.
const TELL: Duration = Duration::from_millis(120);

/// How a pack stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum PackState {
    Missing,
    /// Others come before it.
    Waiting,
    /// How much of it is here, `0..=1`.
    Coming(f32),
    /// It could not be fetched, or was not what it should be.
    Failed,
    Ready,
}

impl PackState {
    /// It was asked for and is on its way.
    pub(super) const fn is_under_way(self) -> bool {
        matches!(self, Self::Waiting | Self::Coming(_))
    }
}

/// How packs that are used together stand: what is still to be done about them comes first.
pub(super) fn together(packs: &[(&Pack, PackState)]) -> PackState {
    let any = |state: PackState| packs.iter().any(|(_, is)| *is == state);
    if any(PackState::Missing) || any(PackState::Failed) {
        return if any(PackState::Missing) { PackState::Missing } else { PackState::Failed };
    }
    if packs.iter().all(|(_, is)| *is == PackState::Ready) {
        return PackState::Ready;
    }
    if !packs.iter().any(|(_, is)| matches!(is, PackState::Coming(_))) {
        return PackState::Waiting;
    }
    let (mut all, mut here) = (0.0, 0.0);
    for (pack, is) in packs {
        let size = pack.packed() as f32;
        all += size;
        here += match is {
            PackState::Ready => size,
            PackState::Coming(part) => size * part,
            _ => 0.0,
        };
    }
    PackState::Coming(here / f32::max(all, 1.0))
}

#[derive(Default)]
struct Now {
    ready: HashSet<String>,
    queue: VecDeque<&'static Pack>,
    /// The one being fetched, how much of it came, and whether it is still wanted.
    coming: Option<(&'static Pack, Arc<AtomicU64>, Arc<AtomicBool>)>,
    failed: HashSet<String>,
    hearers: Vec<AppWakeHandle>,
}

impl Now {
    /// How much came of the pack `id`, when it is the one being fetched and nobody gave it up.
    fn got(&self, id: &str) -> Option<u64> {
        let (coming, got, wanted) = self.coming.as_ref()?;
        (coming.id() == id && wanted.load(Ordering::Acquire)).then(|| got.load(Ordering::Relaxed))
    }

    fn state(&self, pack: &Pack) -> PackState {
        let id = pack.id();
        if self.ready.contains(&id) {
            PackState::Ready
        } else if let Some(got) = self.got(&id) {
            PackState::Coming((got as f32 / pack.packed().max(1) as f32).clamp(0.0, 1.0))
        } else if self.queue.contains(&pack) {
            PackState::Waiting
        } else if self.failed.contains(&id) {
            PackState::Failed
        } else {
            PackState::Missing
        }
    }
}

struct Inner {
    folder: PathBuf,
    server: Server,
    store: &'static str,
    now: Mutex<Now>,
    /// Counts what changed, for who shows it.
    changes: AtomicU64,
}

/// The packs, for every window of a Sonari.
#[derive(Clone)]
pub(super) struct Packs(Arc<Inner>);

/// Hands on what is written to it, as long as that is no more than it should be.
struct Checked<'a> {
    file: &'a mut File,
    hash: &'a mut Sha256,
    left: u64,
}

impl Write for Checked<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let size = bytes.len() as u64;
        self.left = self.left.checked_sub(size).ok_or(io::ErrorKind::InvalidData)?;
        self.file.write_all(bytes)?;
        self.hash.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Whether the file of `piece` is in `folder`. By its size: it had to be the right one to get its name.
fn is_here(folder: &Path, piece: &Piece) -> bool {
    fs::metadata(folder.join(piece.file())).is_ok_and(|about| about.is_file() && about.len() == piece.size)
}

fn is_whole(folder: &Path, pack: &Pack) -> bool {
    let folder = folder.join(pack.id());
    pack.pieces.iter().all(|piece| is_here(&folder, piece))
}

impl Inner {
    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tell(&self) {
        self.changes.fetch_add(1, Ordering::Relaxed);
        for hearer in &self.now().hearers {
            hearer.wake();
        }
    }

    /// Fetches one file, for as long as the pack is `wanted`, adding what comes to `got`.
    fn fetch(&self, folder: &Path, piece: &Piece, got: &AtomicU64, wanted: &AtomicBool) -> bool {
        let part = folder.join(format!("{}.part", piece.file()));
        let Ok(mut file) = File::create(&part) else {
            return false;
        };
        let mut hash = Sha256::new();
        let (mut fine, mut told) = (true, Instant::now());
        let mut unpacked = GzDecoder::new(Checked { file: &mut file, hash: &mut hash, left: piece.size });
        let ended = web::stream(&self.server, &format!("{}{}", self.store, piece.path), |bytes| {
            fine = unpacked.write_all(bytes).is_ok();
            got.fetch_add(bytes.len() as u64, Ordering::Relaxed);
            if told.elapsed() >= TELL {
                told = Instant::now();
                self.tell();
            }
            fine && wanted.load(Ordering::Acquire)
        });
        let whole = unpacked.finish().is_ok_and(|checked| checked.left == 0) && fine && ended == Streamed::Whole;
        let right = whole && hex(&hash.finalize()) == piece.sha256 && file.sync_all().is_ok();
        drop(file);
        let kept = right && fs::rename(&part, folder.join(piece.file())).is_ok();
        if !kept {
            let _ = fs::remove_file(&part);
        }
        kept
    }

    fn fetch_pack(&self, pack: &Pack, got: &AtomicU64, wanted: &AtomicBool) -> bool {
        let folder = self.folder.join(pack.id());
        if fs::create_dir_all(&folder).is_err() {
            return false;
        }
        pack.pieces.iter().all(|piece| {
            if is_here(&folder, piece) {
                got.fetch_add(piece.packed, Ordering::Relaxed);
                return true;
            }
            wanted.load(Ordering::Acquire) && self.fetch(&folder, piece, got, wanted)
        })
    }

    /// Brings what is in the queue, until there is nothing in it.
    fn work(&self) {
        loop {
            let (pack, got, wanted) = {
                let mut now = self.now();
                let Some(pack) = now.queue.pop_front() else {
                    now.coming = None;
                    return;
                };
                let (got, wanted) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(true)));
                now.coming = Some((pack, got.clone(), wanted.clone()));
                (pack, got, wanted)
            };
            self.tell();
            let kept = self.fetch_pack(pack, &got, &wanted);
            let given_up = !kept && !wanted.load(Ordering::Acquire);
            if given_up {
                // Before it can be asked for again.
                let _ = fs::remove_dir_all(self.folder.join(pack.id()));
            }
            let last = {
                let mut now = self.now();
                if kept {
                    now.ready.insert(pack.id());
                } else if !given_up {
                    now.failed.insert(pack.id());
                }
                // Nobody sees a moment with nothing under way while there is more to come.
                let last = now.queue.is_empty();
                if last {
                    now.coming = None;
                }
                last
            };
            self.tell();
            // What is asked for from here on starts another: this one is not to go on beside it.
            if last {
                return;
            }
        }
    }
}

impl Default for Packs {
    /// `%LOCALAPPDATA%\MakoShell\SonariTranslate`: beside the pages' own data, which can be cleared.
    fn default() -> Self {
        let local = std::env::var_os("LOCALAPPDATA").map_or_else(|| PathBuf::from("."), PathBuf::from);
        Self::new(local.join("MakoShell").join("SonariTranslate"))
    }
}

impl Packs {
    /// Those kept in `folder`, the others to come from Mozilla's store.
    pub(super) fn new(folder: PathBuf) -> Self {
        Self::from(folder, Server::https(HOST), STORE)
    }

    fn from(folder: PathBuf, server: Server, store: &'static str) -> Self {
        // Who has none, as most do, pays for one look at a folder that is not there.
        let there: HashSet<String> = fs::read_dir(&folder).into_iter().flatten().flatten().filter_map(|entry| entry.file_name().into_string().ok()).collect();
        let ready = packs().iter().filter(|pack| there.contains(&pack.id()) && is_whole(&folder, pack)).map(Pack::id).collect();
        let now = Mutex::new(Now { ready, ..Now::default() });
        Self(Arc::new(Inner { folder, server, store, now, changes: AtomicU64::new(0) }))
    }

    pub(super) fn window_opens(&self, wake: AppWakeHandle) {
        self.0.now().hearers.push(wake);
    }

    pub(super) fn window_goes(&self, wake: AppWakeHandle) {
        self.0.now().hearers.retain(|hearer| hearer.hwnd() != wake.hwnd());
    }

    /// A number that is another one whenever something changed.
    pub(super) fn changes(&self) -> u64 {
        self.0.changes.load(Ordering::Relaxed)
    }

    pub(super) fn folder(&self) -> &Path {
        &self.0.folder
    }

    pub(super) fn state(&self, pack: &Pack) -> PackState {
        self.0.now().state(pack)
    }

    /// How `wanted` stand as one.
    pub(super) fn standing(&self, wanted: &[&'static Pack]) -> PackState {
        let now = self.0.now();
        let packs: Vec<(&Pack, PackState)> = wanted.iter().map(|&pack| (pack, now.state(pack))).collect();
        together(&packs)
    }

    /// Every pack that is here, or was asked for.
    pub(super) fn known(&self) -> Vec<(&'static Pack, PackState)> {
        let now = self.0.now();
        packs().iter().map(|pack| (pack, now.state(pack))).filter(|(_, is)| *is != PackState::Missing).collect()
    }

    /// Whether all of `wanted` are here.
    pub(super) fn has(&self, wanted: &[&'static Pack]) -> bool {
        let now = self.0.now();
        wanted.iter().all(|pack| now.ready.contains(&pack.id()))
    }

    /// Brings those of `wanted` that are not here, after the ones already asked for.
    pub(super) fn get(&self, wanted: &[&'static Pack]) {
        let start = {
            let mut now = self.0.now();
            for &pack in wanted {
                let id = pack.id();
                // One given up is still on its way out: it is brought again after that.
                if now.got(&id).is_none() && !now.ready.contains(&id) && !now.queue.contains(&pack) {
                    now.failed.remove(&id);
                    now.queue.push_back(pack);
                }
            }
            // Held at once, so that a second press does not start another thread.
            let first = now.queue.front().copied().filter(|_| now.coming.is_none());
            if let Some(first) = first {
                now.coming = Some((first, Arc::default(), Arc::new(AtomicBool::new(true))));
            }
            first.is_some()
        };
        if start {
            let inner = self.0.clone();
            let started = std::thread::Builder::new().name("sonari-packs".into()).spawn(move || inner.work());
            if started.is_err() {
                let mut now = self.0.now();
                now.coming = None;
                let left: Vec<String> = now.queue.drain(..).map(Pack::id).collect();
                now.failed.extend(left);
            }
        }
        self.0.tell();
    }

    /// Stops bringing `pack`; nothing of it stays.
    pub(super) fn cancel(&self, pack: &Pack) {
        {
            let mut now = self.0.now();
            now.queue.retain(|waiting| *waiting != pack);
            now.failed.remove(&pack.id());
            if let Some((_, _, wanted)) = now.coming.as_ref().filter(|(coming, _, _)| *coming == pack) {
                wanted.store(false, Ordering::Release);
            }
        }
        self.0.tell();
    }

    /// Takes `pack` off the computer.
    pub(super) fn remove(&self, pack: &Pack) {
        let id = pack.id();
        {
            let mut now = self.0.now();
            now.ready.remove(&id);
            now.failed.remove(&id);
        }
        let _ = fs::remove_dir_all(self.0.folder.join(id));
        self.0.tell();
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    use flate2::{Compression, write::GzEncoder};
    use shell_core::sonari::translate::{Kind, pack};

    use super::*;

    fn gz(bytes: &[u8]) -> Vec<u8> {
        let mut out = GzEncoder::new(Vec::new(), Compression::fast());
        out.write_all(bytes).expect("memory");
        out.finish().expect("memory")
    }

    /// Answers `times` requests with `body`.
    fn serve(body: Vec<u8>, times: usize) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = listener.local_addr().expect("bound").port();
        std::thread::spawn(move || {
            for stream in listener.incoming().take(times) {
                let mut stream = stream.expect("a caller");
                let mut lines = BufReader::new(stream.try_clone().expect("the same")).lines();
                while lines.next().is_some_and(|line| line.is_ok_and(|line| !line.is_empty())) {}
                let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = stream.write_all(&body);
            }
        });
        Server::here(port)
    }

    fn piece(said: &'static [u8], size: u64) -> Piece {
        let sha256 = Box::leak(hex(&Sha256::digest(said)).into_boxed_str());
        Piece { kind: Kind::Model, size, packed: 1, sha256, path: "models/a/model.bin.gz" }
    }

    fn fetched(server: Server, piece: &Piece, wanted: bool) -> (bool, Option<Vec<u8>>, bool) {
        let folder = tempfile_dir();
        let packs = Packs::from(folder.clone(), server, "/");
        let kept = packs.0.fetch(&folder, piece, &AtomicU64::new(0), &AtomicBool::new(wanted));
        let part = folder.join("model.bin.part").exists();
        let read = fs::read(folder.join("model.bin")).ok();
        let _ = fs::remove_dir_all(folder);
        (kept, read, part)
    }

    fn tempfile_dir() -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!("sonari-packs-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(&folder).expect("a folder");
        folder
    }

    #[test]
    fn a_file_is_kept_only_when_it_is_the_one_listed() {
        assert_eq!(fetched(serve(gz(b"the model"), 1), &piece(b"the model", 9), true), (true, Some(b"the model".to_vec()), false));
        // Another of the same size, one longer than it should be, and what is not packed at all.
        assert_eq!(fetched(serve(gz(b"the wrong"), 1), &piece(b"the model", 9), true), (false, None, false));
        assert_eq!(fetched(serve(gz(b"the model and more"), 1), &piece(b"the model", 9), true), (false, None, false));
        assert_eq!(fetched(serve(b"<html>sign in</html>".to_vec(), 1), &piece(b"the model", 9), true), (false, None, false));
        // Given up: nothing of it stays.
        assert_eq!(fetched(serve(gz(b"the model"), 1), &piece(b"the model", 9), false), (false, None, false));
    }

    #[test]
    fn a_pack_is_ready_once_all_its_files_are_here() {
        let folder = tempfile_dir();
        let wanted = pack("en", "pt").expect("listed");
        let own = folder.join(wanted.id());
        fs::create_dir_all(&own).expect("a folder");
        for piece in &wanted.pieces {
            assert_eq!(Packs::new(folder.clone()).state(wanted), PackState::Missing);
            File::create(own.join(piece.file())).and_then(|file| file.set_len(piece.size)).expect("room");
        }
        let packs = Packs::new(folder.clone());
        assert!(packs.state(wanted) == PackState::Ready && packs.has(&[wanted]));
        let before = packs.changes();
        packs.remove(wanted);
        assert!(packs.state(wanted) == PackState::Missing && !own.exists() && packs.changes() != before);
        let _ = fs::remove_dir_all(folder);
    }

    #[test]
    fn packs_that_go_together_stand_as_what_is_left_to_do() {
        use PackState::*;
        let (first, second) = (pack("es", "en").expect("listed"), pack("en", "pt").expect("listed"));
        let both = |a: PackState, b: PackState| together(&[(first, a), (second, b)]);
        assert_eq!((both(Ready, Ready), both(Ready, Missing), both(Coming(0.5), Missing)), (Ready, Missing, Missing));
        assert_eq!((both(Ready, Failed), both(Waiting, Ready), both(Waiting, Failed)), (Failed, Waiting, Failed));
        let half = first.packed() as f32 / (first.packed() + second.packed()) as f32;
        assert!(matches!(both(Ready, Coming(0.0)), Coming(at) if (at - half).abs() < 0.001));
        assert!(matches!(both(Coming(1.0), Waiting), Coming(at) if (at - half).abs() < 0.001));
    }

    #[test]
    fn one_given_up_can_be_asked_for_again_at_once() {
        let folder = tempfile_dir();
        let wanted = pack("en", "pt").expect("listed");
        let packs = Packs::from(folder.clone(), Server::here(1), "/");
        // As while it is being fetched.
        packs.0.now().coming = Some((wanted, Arc::default(), Arc::new(AtomicBool::new(true))));
        assert_eq!(packs.state(wanted), PackState::Coming(0.0));
        packs.get(&[wanted]);
        assert!(packs.0.now().queue.is_empty(), "it is coming already");
        packs.cancel(wanted);
        assert_eq!((packs.state(wanted), packs.known().len()), (PackState::Missing, 0));
        packs.get(&[wanted]);
        assert_eq!((packs.state(wanted), packs.standing(&[wanted])), (PackState::Waiting, PackState::Waiting));
        let _ = fs::remove_dir_all(folder);
    }

    #[test]
    fn one_that_does_not_come_says_so_and_the_next_is_tried() {
        let folder = tempfile_dir();
        let (first, second) = (pack("en", "pt").expect("listed"), pack("es", "en").expect("listed"));
        // Nobody is there to answer.
        let packs = Packs::from(folder.clone(), Server::here(1), "/");
        packs.get(&[first, second]);
        let until = Instant::now() + Duration::from_secs(20);
        while packs.state(second) != PackState::Failed && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!((packs.state(first), packs.state(second)), (PackState::Failed, PackState::Failed));
        let _ = fs::remove_dir_all(folder);
    }
}
