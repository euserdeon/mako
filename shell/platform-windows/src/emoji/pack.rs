//! Google's Noto 3D emojis: one font file of pictures, fetched from Google's own repository when
//! the user asks for it, and never otherwise.
//!
//! It is a file of one commit, so it cannot change under us, and it is kept only when it is the one
//! we know, byte for byte: Mako reads nothing else from there.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use sha2::{Digest, Sha256};
use windows::Win32::Foundation::ERROR_SHARING_VIOLATION;
use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;

use crate::web::{self, Server, Streamed};

/// How much there is to download, as a button says it.
pub(crate) const MEGABYTES: u32 = 36;

/// Where a set of emojis comes from and how it is told from any other file.
#[derive(Clone)]
struct Pack {
    folder: PathBuf,
    name: &'static str,
    server: Server,
    path: String,
    size: u64,
    sha256: [u8; 32],
}

/// What there is of the set, as Settings and the picker show it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PackState {
    Missing,
    /// How much of it is here, `0..=1`.
    Downloading(f32),
    /// It could not be fetched, or was not what it should be.
    Failed,
    Ready,
}

/// A download under way in this program.
struct Job {
    wanted: Arc<AtomicBool>,
    got: Arc<AtomicU64>,
}

#[derive(Default)]
struct Now {
    job: Option<Job>,
    failed: bool,
}

static NOW: Mutex<Now> = Mutex::new(Now {
    job: None,
    failed: false,
});

fn now() -> std::sync::MutexGuard<'static, Now> {
    NOW.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Pack {
    /// Emoji 18, at 64 and 40 pixels: enough for the picker at 200%.
    fn noto() -> Option<Self> {
        Some(Self {
            folder: PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
                .join("MakoShell")
                .join("emoji"),
            name: "noto-3d-18.0.ttf",
            server: Server::https("media.githubusercontent.com"),
            path: "/media/googlefonts/noto-emoji/3f09871afd5de7289104b2feb6192f5c196af32a\
                   /3D/fonts/Noto-3D-watch.ttf"
                .to_string(),
            size: 35_598_452,
            sha256: [
                0xd5, 0x93, 0x44, 0x69, 0xc1, 0x44, 0xa9, 0x51, 0xd2, 0x6b, 0xe9, 0xae, 0x71, 0x73,
                0xa7, 0x02, 0xa6, 0x23, 0x14, 0x18, 0xe1, 0x8b, 0xfb, 0x39, 0x5f, 0xbd, 0xa3, 0x68,
                0x38, 0x91, 0x83, 0x8c,
            ],
        })
    }

    fn file(&self) -> PathBuf {
        self.folder.join(self.name)
    }

    fn part(&self) -> PathBuf {
        self.folder.join(format!("{}.part", self.name))
    }

    /// Asks whichever program of Mako's fetches it to give up.
    fn stop(&self) -> PathBuf {
        self.folder.join(format!("{}.stop", self.name))
    }

    fn is_ready(&self) -> bool {
        fs::metadata(self.file()).is_ok_and(|about| about.is_file() && about.len() == self.size)
    }

    /// The file being fetched, ours alone to write: `None` when another program of Mako's has it.
    fn open_part(&self, anew: bool) -> std::io::Result<File> {
        OpenOptions::new()
            .write(true)
            .create(anew)
            .truncate(anew)
            .share_mode(FILE_SHARE_READ.0)
            .open(self.part())
    }

    /// How much Settings, or the Dock, has fetched while it is not us who do.
    fn elsewhere(&self) -> Option<f32> {
        let held = self
            .open_part(false)
            .is_err_and(|error| error.raw_os_error() == Some(ERROR_SHARING_VIOLATION.0 as i32));
        let got = held.then(|| fs::metadata(self.part()).ok())??.len();
        Some(self.portion(got))
    }

    fn portion(&self, got: u64) -> f32 {
        (got as f32 / self.size as f32).clamp(0.0, 1.0)
    }

    /// Fetches it all, for as long as it is `wanted`, telling how much is here in `got`.
    /// Whether it is ready to use.
    fn fetch(&self, wanted: &AtomicBool, got: &AtomicU64) -> bool {
        if self.is_ready() {
            return true;
        }
        if fs::create_dir_all(&self.folder).is_err() {
            return false;
        }
        let Ok(mut file) = self.open_part(true) else {
            return false;
        };
        let _ = fs::remove_file(self.stop());
        let (mut hash, mut written) = (Sha256::new(), true);
        let ended = web::stream(&self.server, &self.path, |bytes| {
            hash.update(bytes);
            written = file.write_all(bytes).is_ok();
            if self.stop().exists() {
                wanted.store(false, Ordering::Release);
            }
            let all = got.fetch_add(bytes.len() as u64, Ordering::Relaxed) + bytes.len() as u64;
            written && all <= self.size && wanted.load(Ordering::Acquire)
        });
        let whole = ended == Streamed::Whole
            && written
            && got.load(Ordering::Relaxed) == self.size
            && hash.finalize()[..] == self.sha256
            && file.sync_all().is_ok();
        drop(file);
        let kept = whole && fs::rename(self.part(), self.file()).is_ok();
        if !kept {
            let _ = fs::remove_file(self.part());
        }
        let _ = fs::remove_file(self.stop());
        kept
    }

    fn remove(&self) -> bool {
        let _ = fs::remove_file(self.part());
        fs::remove_file(self.file()).is_ok() || !self.file().exists()
    }
}

/// What there is of the set now. Reads the disk: cheap, but not for every frame.
pub(crate) fn state() -> PackState {
    let Some(pack) = Pack::noto() else {
        return PackState::Failed;
    };
    if pack.is_ready() {
        return PackState::Ready;
    }
    let now = now();
    if let Some(job) = &now.job {
        return PackState::Downloading(pack.portion(job.got.load(Ordering::Relaxed)));
    }
    let failed = now.failed;
    drop(now);
    match pack.elsewhere() {
        Some(portion) => PackState::Downloading(portion),
        None if failed => PackState::Failed,
        None => PackState::Missing,
    }
}

/// The font file, when it is here.
pub(crate) fn font() -> Option<PathBuf> {
    Pack::noto().filter(Pack::is_ready).map(|pack| pack.file())
}

/// Starts fetching the set on a thread of its own, once.
pub(crate) fn download() {
    let Some(pack) = Pack::noto() else { return };
    let mut now = now();
    if now.job.is_some() || pack.elsewhere().is_some() {
        return;
    }
    let (wanted, got) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicU64::new(0)));
    let (still, so_far) = (Arc::clone(&wanted), Arc::clone(&got));
    let started = std::thread::Builder::new()
        .name("mako-emoji-pack".into())
        .spawn(move || {
            let kept = pack.fetch(&still, &so_far);
            let mut now = self::now();
            now.job = None;
            now.failed = !kept && still.load(Ordering::Acquire);
        });
    now.failed = started.is_err();
    now.job = started.is_ok().then_some(Job { wanted, got });
}

/// Gives the download up, whichever program of Mako's it is in.
pub(crate) fn cancel() {
    if let Some(job) = &now().job {
        job.wanted.store(false, Ordering::Release);
    } else if let Some(pack) = Pack::noto().filter(|pack| pack.elsewhere().is_some()) {
        let _ = fs::write(pack.stop(), []);
    }
}

/// Waits for the download under way in this program, for one that is about to end.
pub fn finish_emoji_download() {
    while now().job.is_some() {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Deletes the set from this PC. Whether it is gone.
pub(crate) fn remove() -> bool {
    now().failed = false;
    super::album::forget_pack();
    Pack::noto().is_none_or(|pack| pack.remove())
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    use super::*;

    /// A server of this PC's own that has `body` for one who asks once.
    fn serving(body: Vec<u8>) -> Server {
        serving_after(body, 0, || {})
    }

    /// The same, with something that happens once `first` bytes of it were sent.
    fn serving_after(body: Vec<u8>, first: usize, then: impl FnOnce() + Send + 'static) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
            while lines
                .next()
                .is_some_and(|line| line.is_ok_and(|line| !line.is_empty()))
            {}
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body[..first]);
            then();
            let _ = stream.write_all(&body[first..]);
        });
        Server::here(port)
    }

    fn pack_of(name: &str, sent: &[u8], expected: &[u8]) -> Pack {
        let folder = std::env::temp_dir().join(format!("mako-emoji-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        Pack {
            folder,
            name: "set.ttf",
            server: serving(sent.to_vec()),
            path: "/set.ttf".into(),
            size: expected.len() as u64,
            sha256: Sha256::digest(expected).into(),
        }
    }

    fn fetched(pack: &Pack, wanted: bool) -> (bool, u64) {
        let got = AtomicU64::new(0);
        (pack.fetch(&AtomicBool::new(wanted), &got), got.into_inner())
    }

    #[test]
    fn the_whole_file_is_kept_and_nothing_else_is_left() {
        let body: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let pack = pack_of("whole", &body, &body);
        assert!(!pack.is_ready());
        assert_eq!(fetched(&pack, true), (true, body.len() as u64));
        assert!(pack.is_ready() && !pack.part().exists());
        assert_eq!(fs::read(pack.file()).unwrap(), body);
        // There is nobody to ask twice: it is there already.
        assert!(fetched(&pack, true).0);
        assert!(pack.remove() && !pack.is_ready());
        let _ = fs::remove_dir_all(&pack.folder);
    }

    #[test]
    fn another_file_a_short_one_and_a_long_one_are_not_kept() {
        let right = vec![7u8; 90_000];
        let mut other = right.clone();
        other[40_000] = 8;
        for (name, sent) in [
            ("other", other),
            ("short", right[..60_000].to_vec()),
            ("long", vec![7u8; 400_000]),
        ] {
            let pack = pack_of(name, &sent, &right);
            assert!(!fetched(&pack, true).0, "{name}");
            assert!(!pack.is_ready() && !pack.part().exists(), "{name}");
            let _ = fs::remove_dir_all(&pack.folder);
        }
    }

    #[test]
    fn given_up_it_leaves_nothing() {
        let body = vec![3u8; 300_000];
        let pack = pack_of("given-up", &body, &body);
        assert!(!fetched(&pack, false).0);
        assert!(!pack.is_ready() && !pack.part().exists());
        let _ = fs::remove_dir_all(&pack.folder);
    }

    #[test]
    fn another_program_of_makos_can_stop_it() {
        let body = vec![5u8; 600_000];
        let mut pack = pack_of("stopped", &body, &body);
        let stop = pack.stop();
        pack.server = serving_after(body, 100_000, move || {
            // As `cancel` does there, once some of it is here.
            let part = stop.with_extension("part");
            while fs::metadata(&part).map_or(0, |about| about.len()) == 0 {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            fs::write(&stop, []).unwrap();
        });
        let (wanted, got) = (AtomicBool::new(true), AtomicU64::new(0));
        assert!(!pack.fetch(&wanted, &got));
        assert!(!wanted.into_inner(), "given up, not failed");
        assert!(!pack.is_ready() && !pack.part().exists() && !pack.stop().exists());
        let _ = fs::remove_dir_all(&pack.folder);
    }

    #[test]
    fn one_fetches_at_a_time_and_the_other_sees_how_far_it_is() {
        let pack = pack_of("held", b"", &[0u8; 1000]);
        fs::create_dir_all(&pack.folder).unwrap();
        assert_eq!(pack.elsewhere(), None);
        let mut held = pack.open_part(true).unwrap();
        held.write_all(&[0u8; 250]).unwrap();
        assert!(pack.open_part(true).is_err());
        assert_eq!(pack.elsewhere(), Some(0.25));
        drop(held);
        // Left behind by one that ended: nobody has it.
        assert_eq!(pack.elsewhere(), None);
        let _ = fs::remove_dir_all(&pack.folder);
    }
}
