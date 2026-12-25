//! Mako as an administrator (`Settings → General`), which is what it takes to reach the windows
//! of apps that run as one.
//!
//! What it opens is the user's all the same: an app started from here would be an administrator
//! too, so Explorer, which is not, is asked to open it. And what others tell the Dock still comes
//! through: Windows keeps messages, pipes and the process itself from anyone below otherwise.

use std::ffi::{OsString, c_void};
use std::path::Path;
use std::sync::OnceLock;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    DACL_SECURITY_INFORMATION, DuplicateTokenEx, GetTokenInformation, PSECURITY_DESCRIPTOR,
    SECURITY_ATTRIBUTES, SecurityImpersonation, SetKernelObjectSecurity, TOKEN_ADJUST_DEFAULT,
    TOKEN_ADJUST_SESSIONID, TOKEN_ASSIGN_PRIMARY,
    TOKEN_DUPLICATE, TOKEN_ELEVATION_TYPE, TOKEN_QUERY, TokenElevationType,
    TokenElevationTypeFull, TokenElevationTypeLimited, TokenPrimary,
};
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, CoCreateInstance, IDispatch, IServiceProvider,
};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateProcessWithTokenW, GetCurrentProcess, GetProcessId, INFINITE, OpenProcess,
    OpenProcessToken, PROCESS_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION, STARTUPINFOW,
    WaitForSingleObject,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::{
    IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellWindows, SEE_MASK_FLAG_NO_UI,
    SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SID_STopLevelBrowser, SVGIO_BACKGROUND, SWC_DESKTOP,
    SWFO_NEEDDISPATCH, ShellExecuteExW, ShellWindows,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilter, GetShellWindow, GetWindowThreadProcessId, MSGFLT_ADD,
    RegisterWindowMessageW, SW_SHOWNORMAL, WM_COPYDATA,
};
use windows::core::{BSTR, Interface, PCWSTR, PWSTR, w};

use crate::probe_dwm_visual::capture_log;
use crate::settings::user_profile::current_user_sid_string;
use crate::tracker::{ComStaGuard, shell_parameters, to_wide_null};

/// A handle of ours, closed as it goes.
pub(crate) struct Owned(pub HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: The handle is owned here alone.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

// SAFETY: A kernel handle may be used from any thread.
unsafe impl Send for Owned {}

/// Which half of an administrator's account this process has: the limited one that apps get, the
/// full one, or neither, where there is no such split.
fn elevation() -> TOKEN_ELEVATION_TYPE {
    static KIND: OnceLock<i32> = OnceLock::new();
    TOKEN_ELEVATION_TYPE(*KIND.get_or_init(|| {
        let mut token = HANDLE::default();
        // SAFETY: Opens our own token to read it, and closes it.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) }.is_err() {
            return 0;
        }
        let token = Owned(token);
        let mut kind = TOKEN_ELEVATION_TYPE::default();
        let mut read = 0;
        // SAFETY: `kind` is of the size given.
        let done = unsafe {
            GetTokenInformation(
                token.0,
                TokenElevationType,
                Some((&raw mut kind).cast()),
                size_of::<TOKEN_ELEVATION_TYPE>() as u32,
                &raw mut read,
            )
        };
        if done.is_ok() { kind.0 } else { 0 }
    }))
}

/// Whether this process has more rights than the apps of the same user.
pub fn is_elevated() -> bool {
    elevation() == TokenElevationTypeFull
}

/// Whether this process could have them, with the user's consent. Another account's would not do:
/// it has settings of its own.
pub fn can_elevate() -> bool {
    elevation() == TokenElevationTypeLimited
}

/// Starts this program anew as an administrator, for which Windows asks the user. `false` when
/// they said no.
pub fn start_elevated(args: &[String]) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let _com = ComStaGuard::init();
    let exe = to_wide_null(&exe.to_string_lossy());
    let parameters = to_wide_null(&shell_parameters("", args));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe.as_ptr()),
        lpParameters: PCWSTR(parameters.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: The strings outlive the call.
    let started = unsafe { ShellExecuteExW(&raw mut info) };
    if let Err(err) = &started {
        capture_log(&format!("administrator: not started as one: {err}"));
    }
    started.is_ok()
}

/// Starts this program anew with the rights of any app.
pub fn start_as_user(args: &[String]) -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    if is_elevated() {
        let same: Vec<OsString> = args.iter().map(OsString::from).collect();
        // Explorer may be busy, or starting too: then with its rights, but without its help.
        return open_as_user(&exe.to_string_lossy(), &shell_parameters("", args)).is_ok()
            || spawn_as_user(&exe, &same).is_some();
    }
    std::process::Command::new(exe).args(args).spawn().is_ok()
}

/// Opens an app, a file or an address as the user would from Explorer, which does it.
pub(crate) fn open_as_user(target: &str, parameters: &str) -> windows::core::Result<()> {
    let _com = ComStaGuard::init();
    let opened = desktop_of_explorer().and_then(|explorer| {
        let nothing = VARIANT::default();
        // SAFETY: Plain calls into Explorer, which copies what it is given.
        unsafe {
            explorer.ShellExecute(
                &BSTR::from(target),
                &VARIANT::from(parameters),
                &nothing,
                &nothing,
                &VARIANT::from(SW_SHOWNORMAL.0),
            )
        }
    });
    if let Err(err) = &opened {
        capture_log(&format!("administrator: Explorer did not open {target:?}: {err}"));
    }
    opened
}

fn desktop_of_explorer() -> windows::core::Result<IShellDispatch2> {
    // SAFETY: COM is initialized on this thread, and every pointer outlives its call.
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
        let (place, root, mut hwnd) = (VARIANT::from(0), VARIANT::default(), 0);
        let desktop = windows.FindWindowSW(
            &raw const place,
            &raw const root,
            SWC_DESKTOP,
            &raw mut hwnd,
            SWFO_NEEDDISPATCH,
        )?;
        let browser: IShellBrowser = desktop
            .cast::<IServiceProvider>()?
            .QueryService(&SID_STopLevelBrowser)?;
        let background: IDispatch = browser
            .QueryActiveShellView()?
            .GetItemObject(SVGIO_BACKGROUND)?;
        background
            .cast::<IShellFolderViewDual>()?
            .Application()?
            .cast()
    }
}

/// A program of ours running as the user.
pub(crate) struct UserProcess(Owned);

impl UserProcess {
    pub fn handle(&self) -> HANDLE {
        self.0.0
    }

    pub fn id(&self) -> u32 {
        // SAFETY: The handle is owned by `self`.
        unsafe { GetProcessId(self.0.0) }
    }

    pub fn wait(&self) {
        // SAFETY: The handle is owned by `self`.
        unsafe { WaitForSingleObject(self.0.0, INFINITE) };
    }
}

/// Starts one of Mako's own programs with the rights Explorer has.
pub(crate) fn spawn_as_user(exe: &Path, args: &[OsString]) -> Option<UserProcess> {
    let args: Vec<String> = args.iter().map(|arg| arg.to_string_lossy().into_owned()).collect();
    let line = format!("\"{}\" {}", exe.display(), shell_parameters("", &args));
    let (program, mut line) = (to_wide_null(&exe.to_string_lossy()), to_wide_null(&line));
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    let token = token_of_explorer();
    let started = token.and_then(|token| {
        // SAFETY: Every buffer outlives the call, and `line` may be written to.
        unsafe {
            CreateProcessWithTokenW(
                token.0,
                Default::default(),
                PCWSTR(program.as_ptr()),
                Some(PWSTR(line.as_mut_ptr())),
                CREATE_NO_WINDOW,
                None,
                PCWSTR::null(),
                &raw const startup,
                &raw mut process,
            )
        }
    });
    if let Err(err) = started {
        capture_log(&format!("administrator: {} did not start: {err}", exe.display()));
        return None;
    }
    drop(Owned(process.hThread));
    Some(UserProcess(Owned(process.hProcess)))
}

fn token_of_explorer() -> windows::core::Result<Owned> {
    // SAFETY: Reads who owns the desktop and copies its token; what is opened is closed.
    unsafe {
        let shell: HWND = GetShellWindow();
        let mut pid = 0;
        GetWindowThreadProcessId(shell, Some(&raw mut pid));
        let process = Owned(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?);
        let mut token = HANDLE::default();
        OpenProcessToken(process.0, TOKEN_DUPLICATE, &raw mut token)?;
        let token = Owned(token);
        let mut copy = HANDLE::default();
        DuplicateTokenEx(
            token.0,
            // Without the last two, which its documentation leaves out, a process is not started
            // with it.
            TOKEN_QUERY
                | TOKEN_DUPLICATE
                | TOKEN_ASSIGN_PRIMARY
                | TOKEN_ADJUST_DEFAULT
                | TOKEN_ADJUST_SESSIONID,
            None,
            SecurityImpersonation,
            TokenPrimary,
            &raw mut copy,
        )?;
        Ok(Owned(copy))
    }
}

/// Lets in what Explorer, the apps and Mako's own programs tell the Dock, and lets them see when
/// it is gone. Nothing to do for a process with no more rights than they have.
pub fn stay_within_reach() {
    if !is_elevated() {
        return;
    }
    // SAFETY: Registered message names, and a filter for this process alone.
    let messages = unsafe {
        [
            // What an app says of its icon by the clock.
            WM_COPYDATA,
            crate::appbar::WM_APP_APPBAR_CALLBACK,
            crate::taskbar::WM_APP_TOPBAR_APPBAR,
            RegisterWindowMessageW(w!("TaskbarCreated")),
            RegisterWindowMessageW(w!("SHELLHOOK")),
            crate::win_anim::opening::ask_message(),
        ]
    };
    for message in messages {
        // SAFETY: As above.
        if let Err(err) = unsafe { ChangeWindowMessageFilter(message, MSGFLT_ADD) } {
            capture_log(&format!("administrator: message {message:#x} stays out: {err}"));
        }
    }
    let seen = current_user_sid_string()
        .and_then(|user| descriptor(&format!("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x101000;;;{user})")));
    if let Some(seen) = seen {
        // SAFETY: Our own process; others of the user may wait for it and read its name.
        let set =
            unsafe { SetKernelObjectSecurity(GetCurrentProcess(), DACL_SECURITY_INFORMATION, seen) };
        if let Err(err) = set {
            capture_log(&format!("administrator: not to be seen by the others: {err}"));
        }
    }
}

/// For what this process makes for the user's other programs to open, such as its pipes. `None`
/// where the usual will do.
pub(crate) fn for_the_user() -> Option<*const SECURITY_ATTRIBUTES> {
    static SHARED: OnceLock<Option<Rights>> = OnceLock::new();
    if !is_elevated() {
        return None;
    }
    let shared = SHARED.get_or_init(|| Rights::new(&shared_rights(&current_user_sid_string()?)));
    shared.as_ref().map(|shared| &raw const shared.0)
}

/// For a pipe only programs of this user, on this computer and with the usual rights at least, may
/// open, to ask and be answered. `None` where it could not be made: there is no doing without.
pub(crate) fn for_this_user_alone() -> Option<*const SECURITY_ATTRIBUTES> {
    static ALONE: OnceLock<Option<Rights>> = OnceLock::new();
    let alone = ALONE.get_or_init(|| Rights::new(&lone_rights(&current_user_sid_string()?)));
    alone.as_ref().map(|alone| &raw const alone.0)
}

struct Rights(SECURITY_ATTRIBUTES);

// SAFETY: Written once and only read from then on; the descriptor is never freed.
unsafe impl Send for Rights {}
// SAFETY: As above.
unsafe impl Sync for Rights {}

impl Rights {
    fn new(rights: &str) -> Option<Self> {
        Some(Self(SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor(rights)?.0,
            bInheritHandle: false.into(),
        }))
    }
}

/// This user's and no other's, from apps with the usual rights on.
fn shared_rights(user: &str) -> String {
    format!("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{user})S:(ML;;NW;;;ME)")
}

/// Nobody from the network, and this user no more than it takes to ask and be answered: not to
/// make another pipe of the name, nor to change who may open this one, which its owner (`OW`) could
/// do unasked. What is below the usual rights neither writes nor reads.
fn lone_rights(user: &str) -> String {
    let ask = shell_ipc::control::CLIENT_ACCESS;
    format!("D:P(D;;GA;;;NU)(A;;RC;;;OW)(A;;{ask:#x};;;{user})S:(ML;;NWNR;;;ME)")
}

/// Kept for as long as the process runs.
fn descriptor(rights: &str) -> Option<PSECURITY_DESCRIPTOR> {
    let rights = to_wide_null(rights);
    let mut descriptor = PSECURITY_DESCRIPTOR(std::ptr::null_mut::<c_void>());
    // SAFETY: A NUL-terminated string in, an allocation of Windows' out.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(rights.as_ptr()),
            SDDL_REVISION_1,
            &raw mut descriptor,
            None,
        )
    }
    .ok()?;
    Some(descriptor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rights_given_are_ones_windows_understands() {
        let user = current_user_sid_string().expect("a user");
        assert!(user.starts_with("S-1-"));
        assert!(descriptor(&shared_rights(&user)).is_some());
        assert!(descriptor(&lone_rights(&user)).is_some());
        assert!(descriptor("D:(A;;GA;;;nobody)").is_none());
    }

    #[test]
    fn a_process_is_not_both_an_administrator_and_about_to_be_one() {
        assert!(!(is_elevated() && can_elevate()));
        assert_eq!(for_the_user().is_some(), is_elevated());
    }

    /// Asks Explorer to open what `MAKO_OPEN_AS_USER` names, for a look at whose it is.
    #[test]
    #[ignore = "opens an app on the screen"]
    fn explorer_opens_it_for_the_user() {
        let target = std::env::var("MAKO_OPEN_AS_USER").expect("what to open");
        let parameters = std::env::var("MAKO_OPEN_WITH").unwrap_or_default();
        open_as_user(&target, &parameters).expect("opened");
    }
}
