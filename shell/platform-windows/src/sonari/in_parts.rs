//! Files Sonari brings itself, in several parts at once: the connections, the file on disk and what
//! is written down to go on another day. Which connection brings what is [`shell_core::sonari::parts`]'.
//!
//! The engine asks for every file first, as in any browser. While its download waits, the site is
//! asked whether it gives the same file in parts ([`offers`]); only then does this take over. A site
//! that does not, or stops doing so, is left to the engine. Who brings which file is decided in
//! `web_files`.

use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::FileExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock};
use std::time::{Duration, Instant};

use shell_core::sonari::downloads::Stopped;
use shell_core::sonari::parts::{CONNECTIONS, MOST_FAILURES, Mark, Plan, Reply, Verdict, wait_after};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Networking::WinHttp::*;
use windows::core::{GUID, HSTRING, PCWSTR};

use crate::app_window::AppWakeHandle;

/// What a file not whole yet is called.
const UNFINISHED: &str = ".sonaripart";
/// How often it says how much came.
const TICK: Duration = Duration::from_millis(200);
/// How often what is in is written down.
const NOTED_EVERY: Duration = Duration::from_secs(5);
const CHUNK: usize = 128 << 10;

/// What a site is asked with: as the page that offered the file would.
#[derive(Clone, Debug, Default)]
pub(super) struct Ask {
    pub url: String,
    pub agent: String,
    pub cookies: String,
    pub referrer: String,
    pub total: u64,
}

/// What a file says of itself as it comes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum News {
    /// How many bytes are in.
    Came(u64),
    Paused,
    /// It is whole, here.
    Done(String),
    /// It can go on from where it is, later.
    Stopped(Stopped),
    /// Windows took it for dangerous: it is gone.
    Blocked,
    /// The site gives it in parts no longer, or not at this address or to these cookies. What came is
    /// still there.
    Elsewhere,
}

/// What a site said when asked for a file in parts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Offer {
    /// It gives this very file so, with this mark.
    Parts(Option<Mark>),
    No,
    /// It did not say, or not in time.
    Silent,
}

// ----- The connections -----

struct Handle(*mut c_void);

// SAFETY: WinHTTP's handles may be used, and closed, on any thread.
unsafe impl Send for Handle {}
// SAFETY: As above.
unsafe impl Sync for Handle {}

impl Handle {
    fn of(raw: *mut c_void) -> Option<Self> {
        (!raw.is_null()).then_some(Self(raw))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: Opened by this file and closed once.
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

struct Session(Handle);

/// An answer whose bytes are still to be read. The request is let go before its server.
struct Coming {
    request: Handle,
    _server: Handle,
    reply: Reply,
}

/// Whether it is HTTPS, the host, the port and the path of `url`. `None` for any other address, and
/// for one with a name and password in it.
fn split(url: &str) -> Option<(bool, &str, u16, &str)> {
    let (scheme, rest) = url.split_once("://")?;
    let secure = scheme.eq_ignore_ascii_case("https");
    if !secure && !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    let rest = rest.split('#').next()?;
    let (authority, path) = rest.find(['/', '?']).map_or((rest, "/"), |i| (&rest[..i], &rest[i..]));
    if authority.contains('@') || !path.starts_with('/') {
        return None;
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|c| c.is_ascii_digit()) => (host, port.parse().ok()?),
        _ => (authority, if secure { 443 } else { 80 }),
    };
    (!host.is_empty()).then_some((secure, host, port, path))
}

/// Whether a file at `url` can be asked for here at all.
pub(super) fn can_ask(url: &str) -> bool {
    split(url).is_some()
}

/// The lines a request goes with. What came from a page never starts a line of its own.
fn lines(ask: &Ask, first: u64, last: u64, mark: Option<&Mark>) -> String {
    let mut lines = format!("Range: bytes={first}-{last}\r\nAccept: */*\r\nAccept-Encoding: identity\r\n");
    let own = [("If-Range: ", mark.map_or("", Mark::text)), ("Referer: ", &ask.referrer), ("Cookie: ", &ask.cookies)];
    for (name, value) in own {
        if !value.is_empty() && !value.contains(['\r', '\n', '\0']) {
            lines.push_str(&format!("{name}{value}\r\n"));
        }
    }
    lines
}

impl Session {
    fn new(agent: &str) -> Option<Self> {
        // SAFETY: Plain calls; the handle is closed by its `Handle`.
        unsafe {
            let session = Handle::of(WinHttpOpen(
                &HSTRING::from(agent),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            ))?;
            WinHttpSetTimeouts(session.0, 5000, 8000, 10_000, 20_000).ok()?;
            Some(Self(session))
        }
    }

    /// Asks for the bytes from `first` to `last`. `None` when the site could not be reached.
    fn ask(&self, ask: &Ask, first: u64, last: u64, mark: Option<&Mark>) -> Option<Coming> {
        let (secure, host, port, path) = split(&ask.url)?;
        // SAFETY: Each handle is closed by its `Handle`; every buffer outlives the call it is given to.
        unsafe {
            let server = Handle::of(WinHttpConnect(self.0.0, &HSTRING::from(host), port, 0))?;
            let flags = if secure { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
            let request = Handle::of(WinHttpOpenRequest(
                server.0,
                &HSTRING::from("GET"),
                &HSTRING::from(path),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                // The address goes as the engine wrote it.
                flags | WINHTTP_FLAG_ESCAPE_DISABLE | WINHTTP_FLAG_ESCAPE_DISABLE_QUERY,
            ))?;
            // Elsewhere the cookies are not to be sent: a site that sends us on is the engine's.
            let never = WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes();
            WinHttpSetOption(Some(request.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&never)).ok()?;
            let off = (WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION).to_ne_bytes();
            WinHttpSetOption(Some(request.0), WINHTTP_OPTION_DISABLE_FEATURE, Some(&off)).ok()?;
            let wide: Vec<u16> = lines(ask, first, last, mark).encode_utf16().collect();
            WinHttpAddRequestHeaders(request.0, &wide, WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE).ok()?;
            WinHttpSendRequest(request.0, None, None, 0, 0, 0).ok()?;
            WinHttpReceiveResponse(request.0, std::ptr::null_mut()).ok()?;
            let reply = Reply {
                status: said(&request, WINHTTP_QUERY_STATUS_CODE)?.parse().ok()?,
                range: said(&request, WINHTTP_QUERY_CONTENT_RANGE),
                encoding: said(&request, WINHTTP_QUERY_CONTENT_ENCODING),
                etag: said(&request, WINHTTP_QUERY_ETAG),
                modified: said(&request, WINHTTP_QUERY_LAST_MODIFIED),
            };
            Some(Coming { request, _server: server, reply })
        }
    }
}

/// A line of the answer to `request`.
fn said(request: &Handle, line: u32) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut bytes = size_of_val(&buffer) as u32;
    // SAFETY: Writes at most `bytes` bytes to the buffer, and says how many.
    unsafe {
        WinHttpQueryHeaders(request.0, line, PCWSTR::null(), Some(buffer.as_mut_ptr().cast()), &mut bytes, std::ptr::null_mut())
    }
    .ok()?;
    Some(String::from_utf16_lossy(&buffer[..bytes as usize / 2]))
}

impl Coming {
    /// Reads what came into `buffer`: how much, 0 at the end. `None` when the connection was lost.
    fn read(&self, buffer: &mut [u8]) -> Option<usize> {
        let mut read = 0;
        // SAFETY: Writes at most the buffer's length to it.
        unsafe { WinHttpReadData(self.request.0, buffer.as_mut_ptr().cast(), buffer.len() as u32, &mut read) }.ok()?;
        Some(read as usize)
    }
}

/// Whether the site gives this very file in parts. Waits for the network, `within` that at most.
pub(super) fn offers(ask: &Ask, within: Duration) -> Offer {
    let (tell, hear) = channel();
    let ask = ask.clone();
    let asked = std::thread::Builder::new().name("sonari-in-parts".into()).spawn(move || {
        let coming = Session::new(&ask.agent).and_then(|session| session.ask(&ask, 0, 0, None));
        let _ = tell.send(coming.map_or(Offer::Silent, |coming| match coming.reply.verdict(0, ask.total, None) {
            Verdict::Good => Offer::Parts(coming.reply.mark()),
            Verdict::Busy => Offer::Silent,
            Verdict::No => Offer::No,
        }));
    });
    asked.ok().and_then(|_| hear.recv_timeout(within).ok()).unwrap_or(Offer::Silent)
}

// ----- The file -----

/// Where the bytes of the file that will be at `path` are until it is whole.
fn unfinished(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(UNFINISHED);
    name.into()
}

/// `path`, or as Windows numbers names the first like it that no file has, nor one still coming.
pub(super) fn free_name(path: &Path) -> PathBuf {
    let taken = |path: &Path| path.exists() || unfinished(path).exists();
    if !taken(path) {
        return path.to_path_buf();
    }
    let text = |part: Option<&std::ffi::OsStr>| part.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let (stem, end) = (text(path.file_stem()), text(path.extension()));
    let end = if end.is_empty() { end } else { format!(".{end}") };
    (1..10_000)
        .map(|n| path.with_file_name(format!("{stem} ({n}){end}")))
        .find(|path| !taken(path))
        .unwrap_or_else(|| path.to_path_buf())
}

/// What a disk's refusal means to the person.
fn why_of(error: &io::Error) -> Stopped {
    match error.raw_os_error() {
        // The handle's disk, or the disk, is full; or the file is more than its disk takes.
        Some(39 | 112 | 223) => Stopped::Space,
        // No such folder, denied, write-protected, in use.
        Some(3 | 5 | 19 | 32) => Stopped::Permission,
        _ => Stopped::Unknown,
    }
}

/// Opens the unfinished file at its whole size, taking up only what is written in it.
fn open_file(path: &Path, plan: &Plan) -> io::Result<File> {
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::Win32::System::Ioctl::FSCTL_SET_SPARSE;
    let at = unfinished(path);
    if let Some(folder) = path.parent().filter(|_| !at.exists()) {
        let left = plan.total - plan.received();
        if room(folder).is_some_and(|room| room < left) {
            return Err(io::Error::from_raw_os_error(112));
        }
    }
    let file = OpenOptions::new().read(true).write(true).create(true).truncate(plan.received() == 0).open(at)?;
    // Otherwise the first byte near the end would have Windows write zeros all the way there. A disk
    // that cannot do it does just that.
    // SAFETY: A control code with no buffers, on the file just opened.
    let _ = unsafe { DeviceIoControl(HANDLE(file.as_raw_handle()), FSCTL_SET_SPARSE, None, 0, None, 0, None, None) };
    file.set_len(plan.total)?;
    Ok(file)
}

/// How many bytes the person has free in `folder`'s disk.
fn room(folder: &Path) -> Option<u64> {
    let mut room = 0u64;
    // SAFETY: Writes one number to `room`.
    unsafe {
        windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(&HSTRING::from(folder.as_os_str()), Some(&mut room), None, None)
    }
    .ok()?;
    Some(room)
}

fn write_at(file: &File, mut bytes: &[u8], mut at: u64) -> io::Result<()> {
    while !bytes.is_empty() {
        let n = file.seek_write(bytes, at)?;
        if n == 0 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        bytes = &bytes[n..];
        at += n as u64;
    }
    Ok(())
}

/// Tells Windows the file came from the internet, as every browser does: the antivirus looks at it,
/// and a program is looked over once more before it first runs. False when it is not to be kept.
fn vouch(path: &Path, ask: &Ask, private: bool) -> bool {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Shell::{AttachmentServices, IAttachmentExecute};
    /// Sonari's own, for the answers Windows keeps for each program.
    const SONARI: GUID = GUID::from_u128(0x6b1c_7f0a_52d3_4e57_9a41_2f0e_85c9_d316);
    let save = || -> windows::core::Result<()> {
        // SAFETY: COM is there for this thread while its object is; the strings outlive the calls.
        unsafe {
            let service: IAttachmentExecute = CoCreateInstance(&AttachmentServices, None, CLSCTX_INPROC_SERVER)?;
            service.SetClientGuid(&SONARI)?;
            service.SetLocalPath(&HSTRING::from(path.as_os_str()))?;
            // Of a private window's file no address is kept.
            service.SetSource(&HSTRING::from(if private { "about:internet" } else { ask.url.as_str() }))?;
            if !private && !ask.referrer.is_empty() {
                let _ = service.SetReferrer(&HSTRING::from(ask.referrer.as_str()));
            }
            service.Save()
        }
    };
    // SAFETY: This thread is Sonari's own, and COM is let go once for each time it was asked for.
    let ready = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    let saved = save();
    if ready {
        // SAFETY: As above.
        unsafe { CoUninitialize() };
    }
    let Err(error) = saved else {
        return path.exists();
    };
    /// The antivirus found something, or the zone's rules do not let it in.
    const NOT_KEPT: [u32; 3] = [0x8007_00E1, 0x8007_00E2, 0x800C_000E];
    if NOT_KEPT.contains(&(error.code().0 as u32)) || !path.exists() {
        let _ = std::fs::remove_file(path);
        return false;
    }
    // The service is not there: the mark alone, by hand.
    let mut mark = path.as_os_str().to_owned();
    mark.push(":Zone.Identifier");
    let _ = std::fs::write(mark, "[ZoneTransfer]\r\nZoneId=3\r\n");
    true
}

// ----- What is written down -----

fn notes_folder() -> PathBuf {
    super::data_dir().join("sonari-parts")
}

/// The notes of the file that will be at `path`.
fn notes_of(folder: &Path, path: &Path) -> PathBuf {
    // FNV-1a of the path as Windows compares them: only a name, that stays the same between versions.
    let name = path.to_string_lossy().to_lowercase();
    let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
    folder.join(format!("{hash:016x}.json"))
}

fn read_notes(folder: &Path, path: &Path) -> Option<Plan> {
    let plan: Plan = serde_json::from_str(&std::fs::read_to_string(notes_of(folder, path)).ok()?).ok()?;
    (std::fs::metadata(unfinished(path)).ok()?.len() == plan.total).then_some(plan)
}

/// How much of the file for `path` is still there to go on with, if anything is.
pub(super) fn kept(path: &str) -> Option<u64> {
    read_notes(&notes_folder(), Path::new(path)).map(|plan| plan.received())
}

/// What came of the file for `path`, of which nothing is going on, is not wanted any more.
pub(super) fn discard(path: &str) {
    remove(&notes_folder(), Path::new(path));
}

fn remove(folder: &Path, path: &Path) {
    let _ = std::fs::remove_file(unfinished(path));
    let _ = std::fs::remove_file(notes_of(folder, path));
}

// ----- A file as it comes -----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wants {
    Go,
    Pause,
    /// Sonari closes: as paused, with nobody left to tell.
    Leave,
    Cancel,
}

struct State {
    plan: Plan,
    wants: Wants,
    /// One for each time it went on: a connection of another time has no say.
    run: u64,
    working: bool,
    nudge: Option<Sender<Said>>,
}

struct Shared {
    ask: Ask,
    path: PathBuf,
    /// The person chose to replace the file that is there.
    over: bool,
    /// Where it is written down; nowhere for a private window's.
    notes: Option<PathBuf>,
    state: Mutex<State>,
    rested: Condvar,
    /// Open while it comes. Taken from the connections, one that is late writes nothing.
    file: RwLock<Option<File>>,
    tell: Box<dyn Fn(News) + Send + Sync>,
}

/// How a connection ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    /// Its part is in, or another's, or nobody wants it now.
    In,
    Lost,
    Busy,
    No,
    Disk(Stopped),
}

enum Said {
    Gone { part: usize, how: How },
    Look,
}

/// How a run ended.
enum End {
    Told,
    Whole,
    Stopped(Stopped),
    Elsewhere,
}

/// A file Sonari brings. Letting go of this does not stop it.
#[derive(Clone)]
pub(super) struct Bringing(Arc<Shared>);

/// What a file starts with.
pub(super) struct Start {
    pub ask: Ask,
    pub mark: Option<Mark>,
    pub path: PathBuf,
    /// The person chose to replace the file that is there.
    pub over: bool,
    pub private: bool,
}

impl Bringing {
    /// Starts bringing a file, or goes on with what came of it before when that is the same one.
    pub(super) fn start(start: Start, tell: impl Fn(News) + Send + Sync + 'static) -> Self {
        Self::start_in(&notes_folder(), start, tell)
    }

    fn start_in(folder: &Path, start: Start, tell: impl Fn(News) + Send + Sync + 'static) -> Self {
        let Start { ask, mark, path, over, private } = start;
        let before = (!private).then(|| read_notes(folder, &path)).flatten();
        let plan = before
            .filter(|plan| plan.goes_on_as(ask.total, mark.as_ref()))
            .unwrap_or_else(|| Plan::new(ask.total, mark, CONNECTIONS));
        let state = State { plan, wants: Wants::Pause, run: 0, working: false, nudge: None };
        let this = Self(Arc::new(Shared {
            ask,
            path,
            over,
            notes: (!private).then(|| folder.to_path_buf()),
            state: Mutex::new(state),
            rested: Condvar::new(),
            file: RwLock::new(None),
            tell: Box::new(tell),
        }));
        this.resume();
        this
    }

    #[cfg(test)]
    fn received(&self) -> u64 {
        self.0.state().plan.received()
    }

    pub(super) fn path(&self) -> String {
        self.0.path.to_string_lossy().into_owned()
    }

    pub(super) fn pause(&self) {
        self.0.want(Wants::Pause);
    }

    /// Goes on from where it is.
    pub(super) fn resume(&self) {
        let shared = &self.0;
        let mut state = shared.state();
        state.wants = Wants::Go;
        if state.working {
            return;
        }
        state.working = true;
        drop(state);
        let own = shared.clone();
        let started = std::thread::Builder::new().name("sonari-download".into()).spawn(move || own.work());
        if started.is_err() {
            shared.state().working = false;
            (shared.tell)(News::Stopped(Stopped::Unknown));
        }
    }

    /// Stops it for good; what came of it goes.
    pub(super) fn cancel(&self) {
        let mut state = self.0.state();
        state.wants = Wants::Cancel;
        if state.working {
            state.look();
        } else {
            drop(state);
            self.0.clear();
        }
    }

    /// Sonari closes: it stops, to go on another day.
    pub(super) fn leave(&self) {
        self.0.want(Wants::Leave);
    }

    /// Waits until it stands still, no longer than `until`.
    pub(super) fn rests(&self, until: Instant) {
        let left = until.saturating_duration_since(Instant::now());
        let _ = self.0.rested.wait_timeout_while(self.0.state(), left, |state| state.working);
    }

    /// Whether it is to come: told so since it last said that it rests, it does.
    pub(super) fn is_wanted(&self) -> bool {
        self.0.state().wants == Wants::Go
    }
}

impl State {
    /// Has the thread that sees to it look at what is wanted now.
    fn look(&self) {
        if let Some(nudge) = &self.nudge {
            let _ = nudge.send(Said::Look);
        }
    }
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn want(&self, wants: Wants) {
        let mut state = self.state();
        state.wants = wants;
        state.look();
    }

    /// The file is no longer the connections' to write.
    fn shut(&self) -> Option<File> {
        self.file.write().unwrap_or_else(PoisonError::into_inner).take()
    }

    fn clear(&self) {
        drop(self.shut());
        match &self.notes {
            Some(folder) => remove(folder, &self.path),
            None => drop(std::fs::remove_file(unfinished(&self.path))),
        }
    }

    /// Writes down what is in: first the bytes, so that none is said to be in that is not.
    fn note(&self) {
        let Some(folder) = &self.notes else {
            return;
        };
        let plan = self.state().plan.clone();
        let file = self.file.read().unwrap_or_else(PoisonError::into_inner);
        let written = file.as_ref().is_some_and(|file| file.sync_data().is_ok());
        drop(file);
        if written
            && std::fs::create_dir_all(folder).is_ok()
            && let Ok(json) = serde_json::to_string(&plan)
        {
            super::write_atomically(&notes_of(folder, &self.path), &json);
        }
    }

    /// Sees to the file until it is whole, stops or is told to.
    fn work(self: Arc<Self>) {
        loop {
            let end = self.bring();
            if !matches!(end, End::Whole) {
                self.note();
            }
            let news = match end {
                End::Told => None,
                End::Whole => Some(self.finish()),
                End::Stopped(why) => Some(News::Stopped(why)),
                End::Elsewhere => Some(News::Elsewhere),
            };
            drop(self.shut());
            let mut state = self.state();
            (state.nudge, state.run) = (None, state.run + 1);
            state.plan.leave_all();
            if news.is_none() && state.wants == Wants::Go {
                // Told to go on again before it stood still.
                continue;
            }
            if state.wants == Wants::Cancel {
                // Before it rests: who waits for that finds nothing of it.
                drop(state);
                self.clear();
                state = self.state();
            }
            state.working = false;
            let wants = state.wants;
            drop(state);
            if wants == Wants::Cancel {
                // Nobody asks how it ended.
            } else if let Some(news) = news {
                (self.tell)(news);
            } else if wants == Wants::Pause {
                (self.tell)(News::Paused);
            }
            self.rested.notify_all();
            return;
        }
    }

    /// Hires the connections and hears from them.
    fn bring(self: &Arc<Self>) -> End {
        let (tell, hear) = channel();
        let (run, plan) = {
            let mut state = self.state();
            state.run += 1;
            state.nudge = Some(tell.clone());
            if !unfinished(&self.path).exists() {
                // Somebody took away what was in.
                state.plan = Plan::new(state.plan.total, state.plan.mark.clone(), CONNECTIONS);
            }
            (state.run, state.plan.clone())
        };
        match open_file(&self.path, &plan) {
            Ok(file) => *self.file.write().unwrap_or_else(PoisonError::into_inner) = Some(file),
            Err(error) => return End::Stopped(why_of(&error)),
        }
        let Some(session) = Session::new(&self.ask.agent).map(Arc::new) else {
            return End::Stopped(Stopped::Connection);
        };
        self.see_to_it(run, &session, &tell, &hear)
    }

    fn see_to_it(self: &Arc<Self>, run: u64, session: &Arc<Session>, tell: &Sender<Said>, hear: &Receiver<Said>) -> End {
        let (mut at_work, mut most) = (0, CONNECTIONS);
        let (mut failures, mut waits) = (0, None::<Instant>);
        let (mut said, mut before) = (None, 0);
        let mut noted = Instant::now();
        loop {
            let received = {
                let mut state = self.state();
                if state.wants != Wants::Go {
                    return End::Told;
                }
                if state.plan.is_done() {
                    return End::Whole;
                }
                if waits.is_none_or(|until| Instant::now() >= until) {
                    waits = None;
                    while at_work < most
                        && let Some(part) = state.plan.take()
                    {
                        let (shared, session, tell) = (self.clone(), session.clone(), tell.clone());
                        let hired = std::thread::Builder::new().name("sonari-part".into()).spawn(move || {
                            let how = shared.bring_part(run, part, &session);
                            let _ = tell.send(Said::Gone { part, how });
                        });
                        if hired.is_err() {
                            state.plan.leave(part);
                            break;
                        }
                        at_work += 1;
                    }
                }
                state.plan.received()
            };
            if said != Some(received) {
                (self.tell)(News::Came(received));
                said = Some(received);
            }
            if noted.elapsed() >= NOTED_EVERY {
                self.note();
                noted = Instant::now();
            }
            let Ok(Said::Gone { part, how }) = hear.recv_timeout(TICK) else {
                continue;
            };
            at_work -= 1;
            let received = {
                let mut state = self.state();
                state.plan.leave(part);
                state.plan.received()
            };
            if received > before {
                (failures, before) = (0, received);
            }
            match how {
                How::In => {}
                How::Disk(why) => return End::Stopped(why),
                // It gives no more at once than it does now.
                How::No | How::Busy if at_work > 0 => most = at_work,
                How::No if most > 1 => most = 1,
                How::No => return End::Elsewhere,
                // The others that were lost at the same time are the same failure.
                How::Lost | How::Busy if waits.is_none() => {
                    failures += 1;
                    if failures >= MOST_FAILURES {
                        return End::Stopped(Stopped::Connection);
                    }
                    waits = Some(Instant::now() + Duration::from_secs(wait_after(failures)));
                }
                How::Lost | How::Busy => {}
            }
        }
    }

    /// Brings part `n` until it is in, the connection ends or run `run` is over.
    fn bring_part(&self, run: u64, n: usize, session: &Session) -> How {
        let asked = {
            let state = self.state();
            let needs = state.plan.needs(n).filter(|_| state.run == run);
            needs.map(|(first, last)| (first, last, state.plan.total, state.plan.mark.clone()))
        };
        let Some((first, last, total, mark)) = asked else {
            return How::In;
        };
        let Some(coming) = session.ask(&self.ask, first, last, mark.as_ref()) else {
            return How::Lost;
        };
        match coming.reply.verdict(first, total, mark.as_ref()) {
            Verdict::Good => {}
            Verdict::Busy => return How::Busy,
            Verdict::No => return How::No,
        }
        let mut buffer = vec![0; CHUNK];
        loop {
            let Some(read) = coming.read(&mut buffer).filter(|&read| read > 0) else {
                return if self.state().plan.needs(n).is_some() { How::Lost } else { How::In };
            };
            let held = {
                let mut state = self.state();
                let ours = state.run == run && state.wants == Wants::Go;
                ours.then(|| state.plan.hold(n, read)).flatten()
            };
            let Some((at, len)) = held else {
                return How::In;
            };
            {
                let file = self.file.read().unwrap_or_else(PoisonError::into_inner);
                let Some(file) = file.as_ref() else {
                    return How::In;
                };
                if let Err(error) = write_at(file, &buffer[..len], at) {
                    return How::Disk(why_of(&error));
                }
            }
            let mut state = self.state();
            if state.run != run {
                return How::In;
            }
            state.plan.wrote(n);
            if state.plan.needs(n).is_none() {
                return How::In;
            }
        }
    }

    /// The bytes are all in: the file takes its name.
    fn finish(&self) -> News {
        (self.tell)(News::Came(self.ask.total));
        if let Some(file) = self.shut()
            && let Err(error) = file.sync_all()
        {
            return News::Stopped(why_of(&error));
        }
        let to = if self.over || !self.path.exists() { self.path.clone() } else { free_name(&self.path) };
        if let Err(error) = std::fs::rename(unfinished(&self.path), &to) {
            return News::Stopped(why_of(&error));
        }
        self.clear();
        if vouch(&to, &self.ask, self.notes.is_none()) { News::Done(to.to_string_lossy().into_owned()) } else { News::Blocked }
    }
}

// ----- Who hears of them -----

/// What the files and their sites say, for the windows' own thread to take, and the windows to wake
/// for it.
#[derive(Default)]
pub(super) struct Post {
    news: Mutex<Vec<(u64, News)>>,
    offers: Mutex<Vec<(u64, Ask, Offer)>>,
    windows: Mutex<Vec<(AppWakeHandle, bool)>>,
}

impl Post {
    pub(super) fn window_opens(&self, wake: AppWakeHandle, private: bool) {
        self.window_goes(wake);
        if let Ok(mut windows) = self.windows.lock() {
            windows.push((wake, private));
        }
    }

    /// A window closed.
    pub(super) fn window_goes(&self, wake: AppWakeHandle) {
        if let Ok(mut windows) = self.windows.lock() {
            windows.retain(|(other, _)| other.hwnd() != wake.hwnd());
        }
    }

    /// The window that hears of a file that came to window `home`: that one, or another like it once
    /// it is gone.
    pub(super) fn hearer(&self, home: AppWakeHandle, private: bool) -> Option<AppWakeHandle> {
        let windows = self.windows.lock().ok()?;
        let at_home = windows.iter().find(|(window, _)| window.hwnd() == home.hwnd());
        at_home.or_else(|| windows.iter().find(|(_, is)| *is == private)).map(|(window, _)| *window)
    }

    /// Of a file's news only the last of how much came is of use.
    pub(super) fn put(&self, key: u64, news: News) {
        if let Ok(mut all) = self.news.lock() {
            if let (Some((last, News::Came(came))), News::Came(now)) = (all.last_mut(), &news)
                && *last == key
            {
                *came = *now;
                return;
            }
            all.push((key, news));
        }
    }

    /// What the site of file `key` said.
    pub(super) fn answered(&self, key: u64, ask: Ask, offer: Offer) {
        if let Ok(mut offers) = self.offers.lock() {
            offers.push((key, ask, offer));
        }
    }

    pub(super) fn take_offers(&self) -> Vec<(u64, Ask, Offer)> {
        self.offers.lock().map(|mut offers| std::mem::take(&mut *offers)).unwrap_or_default()
    }

    /// Takes the news of the files that are `ours`.
    pub(super) fn take(&self, ours: impl Fn(u64) -> bool) -> Vec<(u64, News)> {
        let Ok(mut all) = self.news.lock() else {
            return Vec::new();
        };
        let (taken, left) = std::mem::take(&mut *all).into_iter().partition(|(key, _)| ours(*key));
        *all = left;
        taken
    }
}

#[cfg(test)]
#[path = "in_parts_tests.rs"]
mod tests;
