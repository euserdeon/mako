//! The pipes Mako's programs listen on, one message at a time: what `mako-ctl` asks of the shell,
//! and what they tell the Dock and each other.
//!
//! Who can open one is up to Windows: this user alone, from no other computer and from no sandbox
//! (`elevation::for_this_user_alone`). Whoever does is looked at again by their token before what
//! they wrote is read as a message, for the session of Windows they are in too.
//!
//! Where only Mako's own programs have something to say (`Message::FROM_MAKO`), whoever is not in
//! the folder this one is in is let go before a word of theirs is waited for. That keeps out the
//! programs that were not made to get in, and no more: one that was can go into a program of
//! Mako's, or into its folder, as the user may. So no message is one that would hand such a
//! program the rights of a shell that is an administrator.
//!
//! That is so of the Dock, of what tells the user how the Dock is set (Settings), and of what only
//! the Dock and Finder have a word for (the desktop). The other apps hear any program of the user's:
//! they have the user's rights and no more, and what they are told is what such a program could do
//! by itself. What they would lose by being strict is a Mako in another folder, whose second start
//! has to bring the first one forward, or open the folder it was started for.
//!
//! There is one instance of each, made with its program and kept: no other can take the name in
//! between, and nobody makes a second one.

use std::marker::PhantomData;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use shell_ipc::control::{ControlCommand, ControlReply, MAX_COMMAND_BYTES, Refusal};
use shell_ipc::{
    ActivityMessage, CalculatorMessage, CalendarMessage, DesktopMessage, DockMessage,
    FinderMessage, MAX_MESSAGE_BYTES, MediaMessage, NotesMessage, SettingsMessage, SpaceMessage,
    decode_message, encode_line,
};
use windows::Win32::Foundation::{
    ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, HANDLE, WAIT_EVENT, WAIT_OBJECT_0,
};
use windows::Win32::Security::{
    GetLengthSid, GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, RevertToSelf,
    TOKEN_INFORMATION_CLASS, TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TOKEN_USER, TokenIntegrityLevel,
    TokenIsAppContainer, TokenSessionId, TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
    ImpersonateNamedPipeClient, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
    PIPE_WAIT,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentThread, INFINITE, OpenProcessToken, OpenThreadToken,
    SetEvent, WaitForMultipleObjects, WaitForSingleObject,
};
use windows::core::PCWSTR;

use crate::elevation::{Owned, for_this_user_alone};
use crate::tracker::{query_process_exe_path, to_wide_null};

/// How long a client has to say what it wants, and then to read the answer: the next one waits.
pub(crate) const PATIENCE: Duration = Duration::from_secs(2);
/// The integrity of an app with the usual rights; one in a sandbox has less.
pub(crate) const MEDIUM: u32 = 0x2000;

/// What is said on a pipe, and who has something to say on it.
pub(crate) trait Message: Sized {
    /// What the log calls the pipe.
    const PIPE: &str;
    /// In bytes, the line break included.
    const LONGEST: usize;
    /// Mako's own programs alone.
    const FROM_MAKO: bool;

    fn decode(line: &[u8]) -> Result<Self, Refusal>;

    /// The line that answers one that only asks whether anybody is there.
    fn answer(&self) -> Option<String> {
        None
    }
}

impl Message for ControlCommand {
    const PIPE: &str = "control";
    const LONGEST: usize = MAX_COMMAND_BYTES;
    const FROM_MAKO: bool = false;

    fn decode(line: &[u8]) -> Result<Self, Refusal> {
        Self::decode(line)
    }
}

impl Message for FinderMessage {
    const PIPE: &str = "dock";
    const LONGEST: usize = MAX_MESSAGE_BYTES;
    const FROM_MAKO: bool = true;

    fn decode(line: &[u8]) -> Result<Self, Refusal> {
        Self::decode(line)
    }
}

impl Message for DockMessage {
    const PIPE: &str = "finder";
    const LONGEST: usize = MAX_MESSAGE_BYTES;
    const FROM_MAKO: bool = false;

    fn decode(line: &[u8]) -> Result<Self, Refusal> {
        decode_message(line)
    }

    fn answer(&self) -> Option<String> {
        matches!(self, Self::Ping).then(|| encode_line(&FinderMessage::Pong).ok()).flatten()
    }
}

macro_rules! told_to_apps {
    ($($message:ty: $pipe:literal, from_mako: $from_mako:literal;)*) => {$(
        impl Message for $message {
            const PIPE: &str = $pipe;
            const LONGEST: usize = MAX_MESSAGE_BYTES;
            const FROM_MAKO: bool = $from_mako;

            fn decode(line: &[u8]) -> Result<Self, Refusal> {
                decode_message(line)
            }
        }
    )*};
}

impl Message for MediaMessage {
    const PIPE: &str = "media";
    const LONGEST: usize = MAX_MESSAGE_BYTES;
    const FROM_MAKO: bool = false;

    fn decode(line: &[u8]) -> Result<Self, Refusal> {
        Self::decode(line)
    }
}

impl Message for CalculatorMessage {
    const PIPE: &str = "calculator";
    const LONGEST: usize = MAX_MESSAGE_BYTES;
    const FROM_MAKO: bool = false;

    fn decode(line: &[u8]) -> Result<Self, Refusal> {
        Self::decode(line)
    }
}

told_to_apps! {
    SettingsMessage: "settings", from_mako: true;
    DesktopMessage: "desktop", from_mako: true;
    CalendarMessage: "calendar", from_mako: false;
    NotesMessage: "notes", from_mako: false;
    ActivityMessage: "activity", from_mako: false;
    SpaceMessage: "space", from_mako: false;
}

/// An event set by hand.
struct Event(Owned);

// SAFETY: An event may be used from any thread, by several at once.
unsafe impl Sync for Event {}

impl Event {
    fn new() -> Option<Self> {
        // SAFETY: An event with no name, owned from here on.
        let event = unsafe { CreateEventW(None, true, false, PCWSTR::null()) }.ok()?;
        Some(Self(Owned(event)))
    }

    fn handle(&self) -> HANDLE {
        self.0.0
    }
}

/// Tells the listener to stop, from any thread.
#[derive(Clone)]
pub(crate) struct Stop(Arc<Event>);

impl Stop {
    pub(crate) fn new() -> Option<Self> {
        Event::new().map(|event| Self(Arc::new(event)))
    }

    pub(crate) fn set(&self) {
        // SAFETY: The event is alive for as long as `self` is.
        let _ = unsafe { SetEvent(self.0.handle()) };
    }

    /// Whether it was told to, within `time`.
    pub(crate) fn within(&self, time: Duration) -> bool {
        // SAFETY: As above.
        unsafe { WaitForSingleObject(self.0.handle(), time.as_millis() as u32) == WAIT_OBJECT_0 }
    }
}

/// What came of waiting for a client.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Turn<T> {
    Asked(T),
    Refused(Refusal),
    /// None came in time, or one that said nothing.
    Nobody,
    Stop,
}

/// What came of an operation on the pipe.
enum Ended {
    /// It went through, with so many bytes.
    Moved(usize),
    Failed,
    Late,
    Stopped,
}

pub(crate) struct Listener<T> {
    pipe: Owned,
    done: Event,
    stop: Stop,
    me: Who,
    /// The folder of Mako's programs, where only those may speak.
    home: Option<String>,
    /// A client took it, and is to be let go before the next.
    taken: bool,
    says: PhantomData<T>,
}

impl<T: Message> Listener<T> {
    pub(crate) fn create(name: &str, stop: &Stop, log: fn(&str)) -> Option<Self> {
        let me = Who::this_process()?;
        let done = Event::new()?;
        // Without the rights it is to have it is not made at all: the usual ones let more in.
        let Some(rights) = for_this_user_alone() else {
            log(&format!("{}: no pipe, as its rights could not be made", T::PIPE));
            return None;
        };
        let home = T::FROM_MAKO.then(|| folder_of(std::process::id()));
        if home == Some(None) {
            log(&format!("{}: no pipe, as Mako's folder is not known", T::PIPE));
            return None;
        }
        let name = to_wide_null(name);
        // SAFETY: The name and the rights outlive the call.
        let pipe = unsafe {
            CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                4096,
                4096,
                0,
                Some(rights),
            )
        };
        if pipe.is_invalid() {
            log(&format!("{}: no pipe: {}", T::PIPE, windows::core::Error::from_thread()));
            return None;
        }
        Some(Self {
            pipe: Owned(pipe),
            done,
            stop: stop.clone(),
            me,
            home: home.flatten(),
            taken: false,
            says: PhantomData,
        })
    }

    #[cfg(test)]
    pub(crate) fn handle(&self) -> HANDLE {
        self.pipe.0
    }

    /// Waits for a client, and for what it asks, until `until` at most.
    pub(crate) fn next(&mut self, until: Option<Instant>) -> Turn<T> {
        // Only then: one that came while nobody was waiting would be let go unheard.
        if std::mem::take(&mut self.taken) {
            // SAFETY: Our own pipe.
            let _ = unsafe { DisconnectNamedPipe(self.pipe.0) };
        }
        let mut wait = self.overlapped();
        // SAFETY: `wait` stays where it is until `finish` returns, and Windows is done with it.
        let started = unsafe { ConnectNamedPipe(self.pipe.0, Some(&raw mut wait)) };
        let ended = self.finish(&wait, started, until, true);
        self.taken = matches!(ended, Ended::Moved(_) | Ended::Failed);
        match ended {
            // Before a word: one that has no business here must not keep the others waiting.
            Ended::Moved(_) if !self.may_speak() => Turn::Refused(Refusal::NotAllowed),
            Ended::Moved(_) => self.hear(),
            Ended::Stopped => Turn::Stop,
            Ended::Late => Turn::Nobody,
            // One that came and went at once; or something that fails every time, which must not
            // keep a processor busy.
            Ended::Failed if self.stop.within(Duration::from_millis(50)) => Turn::Stop,
            Ended::Failed => Turn::Nobody,
        }
    }

    /// Whether the program on the other end is one that has something to say here.
    fn may_speak(&self) -> bool {
        let Some(home) = &self.home else {
            return true;
        };
        let mut id = 0;
        // SAFETY: Writes the number of the client's process to a local.
        let known = unsafe { GetNamedPipeClientProcessId(self.pipe.0, &raw mut id) };
        known.is_ok() && folder_of(id).as_ref() == Some(home)
    }

    fn hear(&mut self) -> Turn<T> {
        let mut said = Vec::new();
        let mut chunk = vec![0u8; T::LONGEST.min(4096)];
        let until = Instant::now() + PATIENCE;
        while !said.contains(&b'\n') && said.len() <= T::LONGEST {
            match self.read(&mut chunk, until, true) {
                Ended::Moved(read) if read > 0 => said.extend_from_slice(&chunk[..read]),
                Ended::Stopped => return Turn::Stop,
                Ended::Late => return Turn::Nobody,
                Ended::Moved(_) | Ended::Failed => break,
            }
        }
        if said.is_empty() {
            return Turn::Nobody;
        }
        if !self.client().is_some_and(|client| client.may_ask(&self.me)) {
            return Turn::Refused(Refusal::NotAllowed);
        }
        match T::decode(&said) {
            Ok(message) => Turn::Asked(message),
            Err(why) => Turn::Refused(why),
        }
    }

    /// Who is on the other end, by the token they opened the pipe with. A process id would not do:
    /// it may be another's by the time it is looked at.
    fn client(&self) -> Option<Who> {
        let mut token = HANDLE::default();
        // SAFETY: This thread goes by the client's token only to read it. If it cannot go back to
        // its own, nothing more may be done on it.
        let opened = unsafe {
            ImpersonateNamedPipeClient(self.pipe.0).ok()?;
            let opened = OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &raw mut token);
            if RevertToSelf().is_err() {
                std::process::abort();
            }
            opened
        };
        opened.ok()?;
        Who::of(&Owned(token))
    }

    /// Tells the client, and waits for it to have read it: what it has not is lost as it is let go.
    /// With `stops` not once told to stop.
    pub(crate) fn answer(&mut self, line: &str, stops: bool) {
        let until = Instant::now() + PATIENCE;
        let mut left = line.as_bytes();
        while !left.is_empty() {
            let mut wait = self.overlapped();
            // SAFETY: `left` and `wait` stay where they are until `finish` returns.
            let started = unsafe { WriteFile(self.pipe.0, Some(left), None, Some(&raw mut wait)) };
            match self.finish(&wait, started, Some(until), stops) {
                Ended::Moved(written) if written > 0 => left = &left[written..],
                _ => return,
            }
        }
        // Whatever else it says is not heard: it is the end of it that is waited for.
        let mut more = [0u8; 256];
        while matches!(self.read(&mut more, until, stops), Ended::Moved(read) if read > 0) {}
    }

    fn read(&self, into: &mut [u8], until: Instant, stops: bool) -> Ended {
        let mut wait = self.overlapped();
        // SAFETY: `into` and `wait` stay where they are until `finish` returns.
        let started = unsafe { ReadFile(self.pipe.0, Some(into), None, Some(&raw mut wait)) };
        self.finish(&wait, started, Some(until), stops)
    }

    fn overlapped(&self) -> OVERLAPPED {
        OVERLAPPED { hEvent: self.done.handle(), ..Default::default() }
    }

    /// Waits for what was started with `wait`, until `until` at most, and with `stops` until told
    /// to stop. Windows has let go of `wait`, and of what it reads or writes, when this returns.
    fn finish(
        &self,
        wait: &OVERLAPPED,
        started: windows::core::Result<()>,
        until: Option<Instant>,
        stops: bool,
    ) -> Ended {
        let moved = |blocks: bool| {
            let mut bytes = 0;
            // SAFETY: `wait` is of an operation on this pipe.
            unsafe { GetOverlappedResult(self.pipe.0, wait, &raw mut bytes, blocks) }
                .map(|()| bytes as usize)
        };
        match started {
            Ok(()) => return moved(false).map_or(Ended::Failed, Ended::Moved),
            Err(error) if error.code() == ERROR_PIPE_CONNECTED.to_hresult() => {
                return Ended::Moved(0);
            }
            Err(error) if error.code() != ERROR_IO_PENDING.to_hresult() => return Ended::Failed,
            Err(_) => {}
        }
        const TOLD_TO_STOP: WAIT_EVENT = WAIT_EVENT(WAIT_OBJECT_0.0 + 1);
        let events = [self.done.handle(), self.stop.0.handle()];
        let patience = until.map_or(INFINITE, |until| {
            let left = until.saturating_duration_since(Instant::now());
            // Rounded up, so as not to be back a moment before it is time.
            u32::try_from(left.as_millis() + 1).unwrap_or(INFINITE - 1)
        });
        // SAFETY: Both events outlive the wait.
        let woken = unsafe {
            WaitForMultipleObjects(&events[..if stops { 2 } else { 1 }], false, patience)
        };
        if woken == WAIT_OBJECT_0 {
            return moved(false).map_or(Ended::Failed, Ended::Moved);
        }
        // SAFETY: Called off, and then waited for: it may have gone through meanwhile.
        let _ = unsafe { CancelIoEx(self.pipe.0, Some(wait)) };
        match moved(true) {
            _ if woken == TOLD_TO_STOP => Ended::Stopped,
            Ok(bytes) => Ended::Moved(bytes),
            Err(_) => Ended::Late,
        }
    }
}

impl Listener<ControlCommand> {
    /// Tells the tool what came of its command, also when told to stop: it may have asked for that.
    pub(crate) fn reply(&mut self, reply: &ControlReply) {
        if let Ok(line) = encode_line(reply) {
            self.answer(&line, false);
        }
    }
}

/// Where the program of the process `id` is, as two of them are compared.
fn folder_of(id: u32) -> Option<String> {
    let exe = query_process_exe_path(id)?;
    Some(Path::new(&exe).parent()?.to_str()?.to_lowercase())
}

/// Whose a token is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Who {
    /// Their SID, as it is in memory.
    pub(crate) user: Vec<u8>,
    pub(crate) session: u32,
    pub(crate) integrity: u32,
    pub(crate) sandboxed: bool,
}

impl Who {
    pub(crate) fn this_process() -> Option<Self> {
        let mut token = HANDLE::default();
        // SAFETY: Our own token, only read, and closed.
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) }.ok()?;
        Self::of(&Owned(token))
    }

    fn of(token: &Owned) -> Option<Self> {
        let user = read_token(token, TokenUser)?;
        let label = read_token(token, TokenIntegrityLevel)?;
        // SAFETY: Windows filled each buffer with the structure asked for, aligned as it needs,
        // and the SID it points to lies in the same buffer.
        let (user, integrity) = unsafe {
            let user = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
            let label = (*label.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
            let last = u32::from(*GetSidSubAuthorityCount(label)).checked_sub(1)?;
            let length = GetLengthSid(user) as usize;
            (
                std::slice::from_raw_parts(user.0.cast::<u8>(), length).to_vec(),
                *GetSidSubAuthority(label, last),
            )
        };
        Some(Self {
            user,
            integrity,
            session: read_number(token, TokenSessionId)?,
            sandboxed: read_number(token, TokenIsAppContainer)? != 0,
        })
    }

    /// Whether they may ask anything of `shell`.
    pub(crate) fn may_ask(&self, shell: &Self) -> bool {
        self.user == shell.user
            && self.session == shell.session
            && self.integrity >= MEDIUM
            && !self.sandboxed
    }
}

fn read_number(token: &Owned, what: TOKEN_INFORMATION_CLASS) -> Option<u32> {
    read_token(token, what).map(|read| read[0] as u32)
}

/// In words of eight bytes, which is how the structures want to be aligned.
fn read_token(token: &Owned, what: TOKEN_INFORMATION_CLASS) -> Option<Vec<u64>> {
    let mut needed = 0;
    // SAFETY: Only the size is asked for.
    let _ = unsafe { GetTokenInformation(token.0, what, None, 0, &raw mut needed) };
    let mut read = vec![0u64; (needed as usize).div_ceil(8).max(1)];
    let size = (read.len() * 8) as u32;
    // SAFETY: `read` is of the size given.
    unsafe {
        GetTokenInformation(token.0, what, Some(read.as_mut_ptr().cast()), size, &raw mut needed)
    }
    .ok()?;
    Some(read)
}
