//! OS-level default-app registrations managed by Mako (Settings -> Default Apps).
//!
//! - **Finder as Windows folder handler** (`HKCU\Software\Classes\Folder\shell\open\command`):
//!   per-user, requires no administrator privileges. Sets `(Default)` to `"<mako-finder.exe>" "%1"`
//!   and `DelegateExecute` to `""` (empty string overrides `HKLM`'s Explorer `DelegateExecute`
//!   CLSID). Prior values are snapshotted into `%APPDATA%\MakoShell\defaults-restore.txt` so
//!   disabling or running `shell-recovery.exe` restores the user's previous configuration cleanly.
//! - **Activity Monitor as Windows Task Manager** (`HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe` → `Debugger`):
//!   system-wide IFEO redirect (same mechanism used by Sysinternals Process Explorer). Reading
//!   requires no admin privileges; toggling elevates a one-shot helper (`--apply-taskmgr-default`)
//!   via UAC when the current process is not already elevated, and backs up any prior `Debugger`
//!   into `defaults-restore.txt`.

use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE,
    REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegDeleteKeyW,
    RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHCNE_ASSOCCHANGED,
    SHCNF_IDLIST, SHChangeNotify, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
use windows::core::{PCWSTR, w};

use crate::tracker::{ComStaGuard, shell_parameters, to_wide_null};

const FOLDER_COMMAND_SUBKEY: PCWSTR = w!(r"Software\Classes\Folder\shell\open\command");
const FOLDER_OPEN_SUBKEY: PCWSTR = w!(r"Software\Classes\Folder\shell\open");
const FOLDER_SHELL_SUBKEY: PCWSTR = w!(r"Software\Classes\Folder\shell");
const FOLDER_ROOT_SUBKEY: PCWSTR = w!(r"Software\Classes\Folder");
const DELEGATE_EXECUTE_VALUE: PCWSTR = w!("DelegateExecute");

const TASKMGR_IFEO_SUBKEY: PCWSTR =
    w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\taskmgr.exe");
const DEBUGGER_VALUE: PCWSTR = w!("Debugger");

const APPLY_TASKMGR_FLAG: &str = "--apply-taskmgr-default";
const BACKUP_PATH_FLAG: &str = "--backup-path";
const ELEVATED_HELPER_TIMEOUT_MS: u32 = 15_000;

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Handle returned by `ShellExecuteExW` (`SEE_MASK_NOCLOSEPROCESS`) owned here.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

struct OwnedRegKey(HKEY);

impl Drop for OwnedRegKey {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Key handle was returned by `RegOpenKeyExW`/`RegCreateKeyExW` and owned here.
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }
}

/// Snapshot of pre-existing `HKCU\Software\Classes\Folder\shell\open\command` values saved before
/// Mako writes its own folder handler, so turning the toggle off or running `shell-recovery.exe`
/// restores the exact prior state.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct FolderHandlerBackup {
    pub had_key: bool,
    pub previous_command: Option<String>,
    pub previous_delegate_execute: Option<String>,
}

/// Persisted backup of OS-level default-app overrides at `%APPDATA%\MakoShell\defaults-restore.txt`.
///
/// Uses a simple `key=value` line format (matching `taskbar-restore.txt`) so the zero-dependency
/// `tools/shell-recovery` executable can parse and restore it directly.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct DefaultAppsBackup {
    pub folder: Option<FolderHandlerBackup>,
    /// Pre-existing `Debugger` string under IFEO `taskmgr.exe` (e.g. Process Explorer) if one
    /// existed before Mako installed its override.
    pub taskmgr_previous_debugger: Option<String>,
}

impl DefaultAppsBackup {
    fn is_empty(&self) -> bool {
        self.folder.is_none() && self.taskmgr_previous_debugger.is_none()
    }

    pub(crate) fn encode(&self) -> String {
        let mut out = String::new();
        if let Some(folder) = &self.folder {
            out.push_str(if folder.had_key {
                "folder-had-key=1\n"
            } else {
                "folder-had-key=0\n"
            });
            if let Some(cmd) = &folder.previous_command {
                out.push_str("folder-command=");
                out.push_str(cmd);
                out.push('\n');
            }
            if let Some(del) = &folder.previous_delegate_execute {
                out.push_str("folder-delegate=");
                out.push_str(del);
                out.push('\n');
            }
        }
        if let Some(dbg) = &self.taskmgr_previous_debugger {
            out.push_str("taskmgr-debugger=");
            out.push_str(dbg);
            out.push('\n');
        }
        out
    }

    pub(crate) fn decode(raw: &str) -> Self {
        let mut had_key: Option<bool> = None;
        let mut previous_command: Option<String> = None;
        let mut previous_delegate_execute: Option<String> = None;
        let mut taskmgr_previous_debugger: Option<String> = None;

        for line in raw.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key.trim() {
                "folder-had-key" => {
                    had_key = Some(value.trim() == "1");
                }
                "folder-command" => {
                    previous_command = Some(value.to_string());
                }
                "folder-delegate" => {
                    previous_delegate_execute = Some(value.to_string());
                }
                "taskmgr-debugger" => {
                    taskmgr_previous_debugger = Some(value.to_string());
                }
                _ => {}
            }
        }

        let folder = had_key.map(|had_key| FolderHandlerBackup {
            had_key,
            previous_command,
            previous_delegate_execute,
        });
        Self {
            folder,
            taskmgr_previous_debugger,
        }
    }
}

/// Path to `%APPDATA%\MakoShell\defaults-restore.txt`.
pub fn defaults_backup_path() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("MakoShell")
        .join("defaults-restore.txt")
}

fn load_backup(path: &Path) -> DefaultAppsBackup {
    std::fs::read_to_string(path)
        .map(|raw| DefaultAppsBackup::decode(&raw))
        .unwrap_or_default()
}

fn save_backup(path: &Path, backup: &DefaultAppsBackup) {
    if backup.is_empty() {
        let _ = std::fs::remove_file(path);
        return;
    }
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, backup.encode());
}

/// Resolves a sibling Mako executable (`mako-finder.exe`, `mako-activity.exe`, etc.) next to the
/// currently running Mako binary.
pub fn sibling_mako_exe(file_name: &str) -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name(file_name))
        .filter(|candidate| candidate.is_file())
}

/// Resolves `mako-finder.exe` sitting next to the current Mako executable.
pub fn finder_exe_path() -> Option<PathBuf> {
    sibling_mako_exe("mako-finder.exe")
}

/// Resolves `mako-activity.exe` sitting next to the current Mako executable.
pub fn activity_exe_path() -> Option<PathBuf> {
    sibling_mako_exe("mako-activity.exe")
}

/// Formats the `HKCU\Software\Classes\Folder\shell\open\command` value for `mako-finder.exe`.
pub fn folder_command_for_exe(exe: &Path) -> String {
    format!("\"{}\" \"%1\"", exe.display())
}

/// Returns whether a shell open command string invokes `mako-finder.exe`.
pub fn command_targets_mako_finder(command: &str) -> bool {
    command_targets_exe(command, "mako-finder.exe")
}

/// Formats the IFEO `Debugger` value for `mako-activity.exe`.
///
/// Windows automatically appends the original `taskmgr.exe` command line when launching an IFEO
/// debugger, so quoting the binary path cleanly handles spaces in installation directories.
pub fn taskmgr_debugger_for_exe(exe: &Path) -> String {
    format!("\"{}\"", exe.display())
}

/// Returns whether an IFEO `Debugger` string invokes `mako-activity.exe`.
pub fn command_targets_mako_activity(command: &str) -> bool {
    command_targets_exe(command, "mako-activity.exe")
}

fn command_targets_exe(command: &str, expected_file_name: &str) -> bool {
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return false;
    }
    let exe_token = if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or("")
    } else {
        trimmed.split_whitespace().next().unwrap_or("")
    };
    Path::new(exe_token)
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case(expected_file_name))
}

/// Pure predicate deciding whether `HKCU\Software\Classes\Folder\shell\open\command` actively
/// routes folders to Mako Finder (Windows 11 requires `DelegateExecute` to be `""` so `HKLM`'s
/// Explorer CLSID is suppressed).
pub(crate) fn is_mako_folder_registration_active(
    command: Option<&str>,
    delegate_execute: Option<&str>,
) -> bool {
    command.is_some_and(command_targets_mako_finder)
        && delegate_execute.is_some_and(|val| val.trim().is_empty())
}

fn read_reg_sz(key: HKEY, name: PCWSTR) -> Option<String> {
    let mut byte_len = 0u32;
    let mut reg_type = REG_SZ;
    // SAFETY: Queries required buffer size for a string value on an open registry handle.
    let size_status = unsafe {
        RegQueryValueExW(key, name, None, Some(&raw mut reg_type), None, Some(&raw mut byte_len))
    };
    if size_status.is_err() || reg_type != REG_SZ {
        return None;
    }
    if byte_len == 0 {
        return Some(String::new());
    }
    let mut buf = vec![0u16; (byte_len as usize).div_ceil(2)];
    let mut read_len = (buf.len() * 2) as u32;
    // SAFETY: `buf` is sized for `read_len` bytes and aligned for UTF-16.
    let read_status = unsafe {
        RegQueryValueExW(
            key,
            name,
            None,
            Some(&raw mut reg_type),
            Some(buf.as_mut_ptr().cast::<u8>()),
            Some(&raw mut read_len),
        )
    };
    if read_status.is_err() || reg_type != REG_SZ {
        return None;
    }
    let units = (read_len as usize) / 2;
    let slice = &buf[..units.min(buf.len())];
    let trimmed = slice
        .iter()
        .position(|&c| c == 0)
        .map_or(slice, |nul| &slice[..nul]);
    Some(String::from_utf16_lossy(trimmed))
}

fn write_reg_sz(key: HKEY, name: PCWSTR, value: &str) -> Result<(), String> {
    let wide = to_wide_null(value);
    // SAFETY: `wide` is NUL-terminated UTF-16; slice length in bytes matches `wide.len() * 2`.
    let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2) };
    // SAFETY: `key` is an open handle with `KEY_SET_VALUE`, and `bytes` is a valid `REG_SZ`.
    unsafe { RegSetValueExW(key, name, None, REG_SZ, Some(bytes)) }
        .ok()
        .map_err(|e| format!("RegSetValueExW failed: {e}"))
}

fn notify_shell_associations_changed() {
    // SAFETY: Standard Windows notification that file/folder shell associations changed.
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

fn read_hkcu_folder_state() -> (bool, Option<String>, Option<String>) {
    let mut raw = HKEY::default();
    // SAFETY: Read-only open of the per-user folder command key.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            FOLDER_COMMAND_SUBKEY,
            None,
            KEY_QUERY_VALUE,
            &raw mut raw,
        )
    };
    if opened.is_err() {
        return (false, None, None);
    }
    let key = OwnedRegKey(raw);
    let command = read_reg_sz(key.0, PCWSTR::null());
    let delegate = read_reg_sz(key.0, DELEGATE_EXECUTE_VALUE);
    (true, command, delegate)
}

/// Returns whether Mako Finder is currently registered as the per-user Windows folder handler.
pub fn is_finder_default_folder_handler() -> bool {
    let (exists, command, delegate) = read_hkcu_folder_state();
    exists && is_mako_folder_registration_active(command.as_deref(), delegate.as_deref())
}

/// Registers (`enabled = true`) or restores (`enabled = false`) Mako Finder as the per-user
/// Windows folder handler under `HKCU\Software\Classes\Folder\shell\open\command`.
///
/// Requires no administrator privileges. Never overwrites a different third-party folder handler
/// when disabling.
pub fn set_finder_default_folder_handler(enabled: bool) -> Result<(), String> {
    let backup_path = defaults_backup_path();
    let (had_key, existing_cmd, existing_delegate) = read_hkcu_folder_state();

    if enabled {
        let Some(finder_exe) = finder_exe_path() else {
            return Err("mako-finder.exe was not found next to Mako".to_string());
        };
        if !existing_cmd
            .as_deref()
            .is_some_and(command_targets_mako_finder)
        {
            let mut backup = load_backup(&backup_path);
            backup.folder = Some(FolderHandlerBackup {
                had_key,
                previous_command: existing_cmd,
                previous_delegate_execute: existing_delegate,
            });
            save_backup(&backup_path, &backup);
        }

        let mut raw = HKEY::default();
        // SAFETY: Creates or opens the per-user folder command key with write rights.
        unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                FOLDER_COMMAND_SUBKEY,
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &raw mut raw,
                None,
            )
        }
        .ok()
        .map_err(|e| format!("RegCreateKeyExW(Folder\\shell\\open\\command) failed: {e}"))?;
        let key = OwnedRegKey(raw);

        let command = folder_command_for_exe(&finder_exe);
        write_reg_sz(key.0, PCWSTR::null(), &command)?;
        // Empty `DelegateExecute` overrides `HKLM`'s Explorer handler CLSID on Windows 11.
        write_reg_sz(key.0, DELEGATE_EXECUTE_VALUE, "")?;
        notify_shell_associations_changed();
        return Ok(());
    }

    // Disabling: only touch the registry if it still points to Mako Finder.
    let mut backup = load_backup(&backup_path);
    let saved = backup.folder.take();
    if had_key
        && existing_cmd
            .as_deref()
            .is_some_and(command_targets_mako_finder)
    {
        match saved {
            Some(prev) if prev.had_key => {
                let mut raw = HKEY::default();
                // SAFETY: Opens existing per-user key to restore prior values.
                if unsafe {
                    RegOpenKeyExW(
                        HKEY_CURRENT_USER,
                        FOLDER_COMMAND_SUBKEY,
                        None,
                        KEY_SET_VALUE,
                        &raw mut raw,
                    )
                }
                .is_ok()
                {
                    let key = OwnedRegKey(raw);
                    match prev.previous_command {
                        Some(cmd) => {
                            let _ = write_reg_sz(key.0, PCWSTR::null(), &cmd);
                        }
                        None => {
                            // SAFETY: Removes default value we wrote.
                            let _ = unsafe { RegDeleteValueW(key.0, PCWSTR::null()) };
                        }
                    }
                    match prev.previous_delegate_execute {
                        Some(del) => {
                            let _ = write_reg_sz(key.0, DELEGATE_EXECUTE_VALUE, &del);
                        }
                        None => {
                            // SAFETY: Removes empty `DelegateExecute` we wrote.
                            let _ = unsafe { RegDeleteValueW(key.0, DELEGATE_EXECUTE_VALUE) };
                        }
                    }
                }
            }
            _ => {
                // No prior HKCU override existed: remove our key and prune empty parents only.
                // `RegDeleteKeyW` refuses to delete any key that still contains other subkeys.
                for subkey in [
                    FOLDER_COMMAND_SUBKEY,
                    FOLDER_OPEN_SUBKEY,
                    FOLDER_SHELL_SUBKEY,
                    FOLDER_ROOT_SUBKEY,
                ] {
                    // SAFETY: Deletes empty per-user key created by Mako; fails harmlessly if non-empty.
                    let _ = unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, subkey) };
                }
            }
        }
        notify_shell_associations_changed();
    }
    save_backup(&backup_path, &backup);
    Ok(())
}

/// Opens `path` directly in Windows File Explorer (`explorer.exe`), bypassing any `HKCU` folder
/// handler override. Used when the user turns off Mako Finder for internal Mako folders.
pub fn open_folder_in_explorer(path: &Path) {
    let explorer = std::env::var_os("WINDIR")
        .map(|dir| PathBuf::from(dir).join("explorer.exe"))
        .filter(|exe| exe.is_file())
        .unwrap_or_else(|| PathBuf::from("explorer.exe"));
    let _ = std::process::Command::new(explorer).arg(path).spawn();
}

fn read_taskmgr_ifeo_debugger() -> Option<String> {
    let mut raw = HKEY::default();
    // SAFETY: Read-only open of the IFEO `taskmgr.exe` key in `HKLM` (allowed for standard users).
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            TASKMGR_IFEO_SUBKEY,
            None,
            KEY_QUERY_VALUE,
            &raw mut raw,
        )
    };
    if opened.is_err() {
        return None;
    }
    let key = OwnedRegKey(raw);
    read_reg_sz(key.0, DEBUGGER_VALUE)
}

/// Returns whether Mako Activity Monitor is currently registered as the system-wide replacement
/// for Windows Task Manager (`taskmgr.exe` IFEO `Debugger`). Requires no administrator privileges.
pub fn is_activity_default_task_manager() -> bool {
    read_taskmgr_ifeo_debugger()
        .as_deref()
        .is_some_and(command_targets_mako_activity)
}

/// Applies the `HKLM` IFEO `taskmgr.exe` override directly in-process (caller must be elevated).
fn apply_taskmgr_default_direct(enabled: bool, backup_path: &Path) -> Result<(), String> {
    let existing = read_taskmgr_ifeo_debugger();

    if enabled {
        let Some(activity_exe) = activity_exe_path() else {
            return Err("mako-activity.exe was not found next to Mako".to_string());
        };
        if let Some(prev) = existing.as_ref()
            && !command_targets_mako_activity(prev)
        {
            let mut backup = load_backup(backup_path);
            backup.taskmgr_previous_debugger = Some(prev.clone());
            save_backup(backup_path, &backup);
        }
        let mut raw = HKEY::default();
        // SAFETY: Creates or opens `HKLM\...\IFEO\taskmgr.exe` with write rights (elevated).
        unsafe {
            RegCreateKeyExW(
                HKEY_LOCAL_MACHINE,
                TASKMGR_IFEO_SUBKEY,
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &raw mut raw,
                None,
            )
        }
        .ok()
        .map_err(|e| format!("RegCreateKeyExW(IFEO\\taskmgr.exe) failed: {e}"))?;
        let key = OwnedRegKey(raw);
        let value = taskmgr_debugger_for_exe(&activity_exe);
        write_reg_sz(key.0, DEBUGGER_VALUE, &value)?;
        return Ok(());
    }

    // Disabling: never clobber a different third-party Task Manager replacement.
    let mut backup = load_backup(backup_path);
    let prior = backup.taskmgr_previous_debugger.take();
    if existing
        .as_deref()
        .is_some_and(command_targets_mako_activity)
    {
        let mut raw = HKEY::default();
        // SAFETY: Opens IFEO `taskmgr.exe` with write rights to restore or delete `Debugger`.
        unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                TASKMGR_IFEO_SUBKEY,
                None,
                KEY_SET_VALUE,
                &raw mut raw,
            )
        }
        .ok()
        .map_err(|e| format!("RegOpenKeyExW(IFEO\\taskmgr.exe) failed: {e}"))?;
        let key = OwnedRegKey(raw);
        match prior {
            Some(prev) => write_reg_sz(key.0, DEBUGGER_VALUE, &prev)?,
            None => {
                // SAFETY: Deletes only the `Debugger` value created by Mako.
                let _ = unsafe { RegDeleteValueW(key.0, DEBUGGER_VALUE) };
                drop(key);
                // SAFETY: Prunes `taskmgr.exe` IFEO key only if now empty.
                let _ = unsafe { RegDeleteKeyW(HKEY_LOCAL_MACHINE, TASKMGR_IFEO_SUBKEY) };
            }
        }
    }
    save_backup(backup_path, &backup);
    Ok(())
}

/// Runs the current executable elevated (`runas`) with `--apply-taskmgr-default on|off` and waits
/// for completion. Returns `Err` if the user cancels UAC or the helper exits non-zero.
fn run_elevated_taskmgr_helper(enabled: bool, backup_path: &Path) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let args = vec![
        APPLY_TASKMGR_FLAG.to_string(),
        if enabled { "on" } else { "off" }.to_string(),
        BACKUP_PATH_FLAG.to_string(),
        backup_path.to_string_lossy().into_owned(),
    ];
    let _com = ComStaGuard::init();
    let exe_w = to_wide_null(&exe.to_string_lossy());
    let params_w = to_wide_null(&shell_parameters("", &args));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(exe_w.as_ptr()),
        lpParameters: PCWSTR(params_w.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: `exe_w` and `params_w` outlive `ShellExecuteExW`.
    unsafe { ShellExecuteExW(&raw mut info) }.map_err(|e| format!("elevation declined: {e}"))?;
    if info.hProcess.is_invalid() {
        return Err("elevated helper returned no process handle".to_string());
    }
    let proc_handle = OwnedHandle(info.hProcess);
    // SAFETY: Bounded wait on the helper process handle owned by `proc_handle`.
    let waited = unsafe { WaitForSingleObject(proc_handle.0, ELEVATED_HELPER_TIMEOUT_MS) };
    if waited != WAIT_OBJECT_0 {
        return Err("elevated helper timed out".to_string());
    }
    let mut exit_code = 1u32;
    // SAFETY: Queries exit status of the finished helper process.
    let _ = unsafe { GetExitCodeProcess(proc_handle.0, &raw mut exit_code) };
    if exit_code != 0 {
        return Err(format!("elevated helper exited with code {exit_code}"));
    }
    Ok(())
}

/// Registers (`enabled = true`) or restores (`enabled = false`) Mako Activity Monitor as the
/// system-wide replacement for Windows Task Manager (`taskmgr.exe` IFEO).
///
/// Writes directly when already elevated; otherwise spawns a silent elevated one-shot helper via
/// UAC (`--apply-taskmgr-default`).
pub fn set_activity_default_task_manager(enabled: bool) -> Result<(), String> {
    if enabled && activity_exe_path().is_none() {
        return Err("mako-activity.exe was not found next to Mako".to_string());
    }
    let backup_path = defaults_backup_path();
    if crate::elevation::is_elevated() {
        apply_taskmgr_default_direct(enabled, &backup_path)
    } else {
        run_elevated_taskmgr_helper(enabled, &backup_path)
    }
}

/// Restores all OS-level default-app overrides owned by Mako (per-user folder handler, and
/// `taskmgr.exe` IFEO only if it is currently active so standard users see no unnecessary UAC).
pub fn restore_all_windows_default_apps() -> Result<(), String> {
    let mut first_err: Option<String> = None;
    if let Err(err) = set_finder_default_folder_handler(false) {
        first_err = Some(err);
    }
    if is_activity_default_task_manager()
        && let Err(err) = set_activity_default_task_manager(false)
        && first_err.is_none()
    {
        first_err = Some(err);
    }
    match first_err {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

#[derive(Debug, PartialEq, Eq)]
struct TaskmgrCliCommand {
    enabled: bool,
    backup_path: Option<PathBuf>,
}

fn parse_default_apps_cli(args: &[String]) -> Option<TaskmgrCliCommand> {
    let mut enabled: Option<bool> = None;
    let mut backup_path: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            APPLY_TASKMGR_FLAG => {
                if let Some(val) = args.get(i + 1) {
                    enabled = match val.as_str() {
                        "on" | "true" | "1" => Some(true),
                        "off" | "false" | "0" => Some(false),
                        _ => None,
                    };
                    i += 1;
                }
            }
            BACKUP_PATH_FLAG => {
                if let Some(path) = args.get(i + 1) {
                    backup_path = Some(PathBuf::from(path));
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    enabled.map(|enabled| TaskmgrCliCommand {
        enabled,
        backup_path,
    })
}

/// Handles one-shot elevated helper CLI flags (`--apply-taskmgr-default on|off`) before an app
/// acquires its single-instance mutex or creates any UI window.
///
/// Returns `None` for normal interactive launches, or `Some(Result)` when the helper ran and the
/// process should exit immediately with the corresponding status.
pub fn handle_default_apps_cli(args: &[String]) -> Option<Result<(), String>> {
    let cmd = parse_default_apps_cli(args)?;
    let backup_path = cmd.backup_path.unwrap_or_else(defaults_backup_path);
    Some(apply_taskmgr_default_direct(cmd.enabled, &backup_path))
}

/// Registered application name under `HKCU\Software\RegisteredApplications` for Sonari.
pub const SONARI_APP_NAME: &str = "Sonari";
/// `ms-settings:` deep link that opens Windows 11 Default Apps directly on Sonari's page.
pub const SONARI_DEFAULT_APPS_URI: &str = "ms-settings:defaultapps?registeredAppUser=Sonari";
const SONARI_CAPABILITIES_PATH: &str = r"Software\Clients\StartMenuInternet\Sonari\Capabilities";
const SONARI_CLIENT_KEY: &str = r"Software\Clients\StartMenuInternet\Sonari";
const SONARI_PROGRAM_KEY: &str = r"Software\Classes\Applications\mako-sonari.exe";
const SONARI_AUMID: &str = "Mako.Sonari";
const SONARI_HTML_PROGID: &str = "SonariHTML";
const SONARI_URL_PROGID: &str = "SonariURL";

const SONARI_URL_ASSOCIATIONS: &[(&str, &str)] = &[
    ("http", SONARI_URL_PROGID),
    ("https", SONARI_URL_PROGID),
];

const SONARI_FILE_ASSOCIATIONS: &[(&str, &str)] = &[
    (".htm", SONARI_HTML_PROGID),
    (".html", SONARI_HTML_PROGID),
    (".shtml", SONARI_HTML_PROGID),
    (".xht", SONARI_HTML_PROGID),
    (".xhtml", SONARI_HTML_PROGID),
    (".svg", SONARI_HTML_PROGID),
    (".webp", SONARI_HTML_PROGID),
    (".pdf", SONARI_HTML_PROGID),
];

/// Formats the shell open command used for Sonari URL/HTML handlers.
pub fn sonari_open_command(exe: &Path) -> String {
    format!("\"{}\" \"%1\"", exe.display())
}

/// Formats the `DefaultIcon` / `ApplicationIcon` value pointing at resource icon 0 of `exe`.
pub fn sonari_icon_ref(exe: &Path) -> String {
    format!("{},0", exe.display())
}

pub(crate) fn set_hkcu_str(subkey: &str, name: Option<&str>, value: &str) -> Result<(), String> {
    let subkey_w = to_wide_null(subkey);
    let mut raw = HKEY::default();
    // SAFETY: Creates or opens a per-user `HKCU` subkey with `KEY_SET_VALUE`.
    unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &raw mut raw,
            None,
        )
    }
    .ok()
    .map_err(|e| format!("RegCreateKeyExW({subkey}) failed: {e}"))?;
    let key = OwnedRegKey(raw);
    match name {
        Some(n) => {
            let name_w = to_wide_null(n);
            write_reg_sz(key.0, PCWSTR(name_w.as_ptr()), value)
        }
        None => write_reg_sz(key.0, PCWSTR::null(), value),
    }
}

/// Registers `exe` (`mako-sonari.exe`) per-user under `HKCU` as a Windows web browser
/// (`StartMenuInternet`, `RegisteredApplications`, `SonariHTML`/`SonariURL` ProgIDs, and
/// `Applications\mako-sonari.exe`) so it appears in Windows Settings -> Default apps with a
/// one-click "Set default" button. Requires no administrator privileges.
pub fn register_sonari_browser(exe: &Path) -> Result<(), String> {
    register_sonari_under("", exe)?;
    notify_shell_associations_changed();
    Ok(())
}

/// Takes back what [`register_sonari_browser`] wrote, when it was for this `exe`: another Sonari's
/// registration stays. Windows then asks which browser to use, if Sonari was the one.
pub fn unregister_sonari_browser(exe: &Path) {
    if unregister_sonari_under("", exe) {
        notify_shell_associations_changed();
    }
}

/// Whether there was a registration of this `exe` below `root`, now gone.
fn unregister_sonari_under(root: &str, exe: &Path) -> bool {
    let command = format!(r"{root}Software\Classes\{SONARI_HTML_PROGID}\shell\open\command");
    if !hkcu_str(&command, None).is_some_and(|found| found.eq_ignore_ascii_case(&sonari_open_command(exe))) {
        return false;
    }
    let keys = [
        format!(r"Software\Classes\{SONARI_HTML_PROGID}"),
        format!(r"Software\Classes\{SONARI_URL_PROGID}"),
        SONARI_PROGRAM_KEY.to_string(),
        SONARI_CLIENT_KEY.to_string(),
    ];
    for key in keys {
        let key = to_wide_null(&format!("{root}{key}"));
        // SAFETY: Deletes a key only Sonari writes, with what is below it.
        let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr())) };
    }
    let list = to_wide_null(&format!(r"{root}Software\RegisteredApplications"));
    let name = to_wide_null(SONARI_APP_NAME);
    // SAFETY: Deletes Sonari's own line of the list.
    let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(list.as_ptr()), PCWSTR(name.as_ptr())) };
    true
}

/// Where Sonari's installer says what it installed, for Windows' list of apps.
const SONARI_ENTRY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\MakoSonari";

/// Has Windows' list of apps say `version` of the installed Sonari, when that is `exe`: one that
/// updated itself is not the one its installer wrote there.
pub fn refresh_sonari_entry(exe: &Path, version: &str) {
    refresh_entry(SONARI_ENTRY, exe, version);
}

fn refresh_entry(entry: &str, exe: &Path, version: &str) {
    let folder = hkcu_str(entry, Some("InstallLocation"));
    let here = folder.is_some_and(|folder| {
        exe.parent().is_some_and(|parent| parent.as_os_str().eq_ignore_ascii_case(folder.trim_end_matches('\\')))
    });
    if here && hkcu_str(entry, Some("DisplayVersion")).as_deref() != Some(version) {
        let _ = set_hkcu_str(entry, Some("DisplayVersion"), version);
    }
}

/// Deletes `subkey` of `HKCU` with what is below it. Only for keys Mako's own programs made.
pub(crate) fn delete_hkcu_tree(subkey: &str) {
    let key = to_wide_null(subkey);
    // SAFETY: Deletes a per-user key; one that is not there is left so.
    let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr())) };
}

/// Deletes the value `name` of `subkey` of `HKCU`.
pub(crate) fn delete_hkcu_value(subkey: &str, name: &str) {
    let (key, name) = (to_wide_null(subkey), to_wide_null(name));
    // SAFETY: As above, of one value.
    let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr())) };
}

/// A text below `HKCU`, `None` when there is none.
pub(crate) fn hkcu_str(subkey: &str, name: Option<&str>) -> Option<String> {
    let subkey = to_wide_null(subkey);
    let mut raw = HKEY::default();
    // SAFETY: Read-only open of a per-user key, closed when dropped.
    unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(subkey.as_ptr()), None, KEY_QUERY_VALUE, &raw mut raw) }.ok().ok()?;
    let key = OwnedRegKey(raw);
    let name = name.map(to_wide_null);
    read_reg_sz(key.0, name.as_ref().map_or(PCWSTR::null(), |name| PCWSTR(name.as_ptr())))
}

fn register_sonari_under(root: &str, exe: &Path) -> Result<(), String> {
    let set_hkcu_str = |subkey: &str, name: Option<&str>, value: &str| set_hkcu_str(&format!("{root}{subkey}"), name, value);
    let open_cmd = sonari_open_command(exe);
    let launch_cmd = format!("\"{}\"", exe.display());
    let icon = sonari_icon_ref(exe);

    for (progid, label, is_url) in [
        (SONARI_HTML_PROGID, "Sonari HTML Document", false),
        (SONARI_URL_PROGID, "Sonari URL", true),
    ] {
        let base = format!(r"Software\Classes\{progid}");
        set_hkcu_str(&base, None, label)?;
        set_hkcu_str(&base, Some("AppUserModelId"), SONARI_AUMID)?;
        if is_url {
            set_hkcu_str(&base, Some("URL Protocol"), "")?;
        }
        set_hkcu_str(&format!(r"{base}\DefaultIcon"), None, &icon)?;
        set_hkcu_str(&format!(r"{base}\Application"), Some("ApplicationName"), SONARI_APP_NAME)?;
        set_hkcu_str(
            &format!(r"{base}\Application"),
            Some("ApplicationDescription"),
            "Mako Liquid Glass web browser",
        )?;
        set_hkcu_str(&format!(r"{base}\Application"), Some("ApplicationIcon"), &icon)?;
        set_hkcu_str(&format!(r"{base}\Application"), Some("AppUserModelID"), SONARI_AUMID)?;
        set_hkcu_str(&format!(r"{base}\shell\open\command"), None, &open_cmd)?;
    }

    let app_key = SONARI_PROGRAM_KEY;
    set_hkcu_str(app_key, Some("FriendlyAppName"), SONARI_APP_NAME)?;
    set_hkcu_str(&format!(r"{app_key}\DefaultIcon"), None, &icon)?;
    set_hkcu_str(&format!(r"{app_key}\shell\open\command"), None, &open_cmd)?;

    let client = SONARI_CLIENT_KEY;
    set_hkcu_str(client, None, SONARI_APP_NAME)?;
    set_hkcu_str(&format!(r"{client}\DefaultIcon"), None, &icon)?;
    set_hkcu_str(&format!(r"{client}\shell\open\command"), None, &launch_cmd)?;

    set_hkcu_str(SONARI_CAPABILITIES_PATH, Some("ApplicationName"), SONARI_APP_NAME)?;
    set_hkcu_str(
        SONARI_CAPABILITIES_PATH,
        Some("ApplicationDescription"),
        "Mako Liquid Glass web browser",
    )?;
    set_hkcu_str(SONARI_CAPABILITIES_PATH, Some("ApplicationIcon"), &icon)?;
    set_hkcu_str(
        &format!(r"{SONARI_CAPABILITIES_PATH}\Startmenu"),
        Some("StartMenuInternet"),
        SONARI_APP_NAME,
    )?;

    let url_key = format!(r"{SONARI_CAPABILITIES_PATH}\URLAssociations");
    for (scheme, progid) in SONARI_URL_ASSOCIATIONS {
        set_hkcu_str(&url_key, Some(scheme), progid)?;
    }

    let file_key = format!(r"{SONARI_CAPABILITIES_PATH}\FileAssociations");
    for (ext, progid) in SONARI_FILE_ASSOCIATIONS {
        set_hkcu_str(&file_key, Some(ext), progid)?;
    }

    set_hkcu_str(
        r"Software\RegisteredApplications",
        Some(SONARI_APP_NAME),
        SONARI_CAPABILITIES_PATH,
    )?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Keys of this test's own, gone when it ends.
    struct TestRoot(String);

    impl TestRoot {
        fn new(name: &str) -> Self {
            Self(format!(r"Software\MakoShell-test-{name}-{}\", std::process::id()))
        }
    }

    impl Drop for TestRoot {
        fn drop(&mut self) {
            let key = to_wide_null(self.0.trim_end_matches('\\'));
            // SAFETY: Deletes the key this test made.
            let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr())) };
        }
    }

    #[test]
    fn a_sonari_takes_back_its_own_registration_and_no_other() {
        let test = TestRoot::new("browser");
        let root = test.0.as_str();
        let (mine, other) = (Path::new(r"C:\Sonari\mako-sonari.exe"), Path::new(r"D:\Mako\mako-sonari.exe"));
        assert!(!unregister_sonari_under(root, mine), "there is none yet");
        register_sonari_under(root, mine).unwrap();
        let program = format!(r"{root}{SONARI_PROGRAM_KEY}\shell\open\command");
        let listed = format!(r"{root}Software\RegisteredApplications");
        assert_eq!(hkcu_str(&program, None), Some(sonari_open_command(mine)));
        assert_eq!(hkcu_str(&listed, Some(SONARI_APP_NAME)).as_deref(), Some(SONARI_CAPABILITIES_PATH));
        assert!(!unregister_sonari_under(root, other), "it is another's");
        assert!(hkcu_str(&program, None).is_some());
        assert!(unregister_sonari_under(root, Path::new(r"c:\sonari\MAKO-SONARI.exe")));
        assert_eq!(hkcu_str(&program, None), None);
        assert_eq!(hkcu_str(&listed, Some(SONARI_APP_NAME)), None);
        assert_eq!(hkcu_str(&format!("{root}{SONARI_CLIENT_KEY}"), None), None);
    }

    #[test]
    fn the_list_of_apps_hears_of_an_update_of_the_installed_sonari_alone() {
        let test = TestRoot::new("entry");
        let entry = format!("{}Entry", test.0);
        let exe = Path::new(r"C:\Users\me\AppData\Local\Programs\Sonari\mako-sonari.exe");
        refresh_entry(&entry, exe, "0.2.0");
        assert_eq!(hkcu_str(&entry, Some("DisplayVersion")), None, "never installed: nothing is made");
        set_hkcu_str(&entry, Some("InstallLocation"), r"C:\Users\me\AppData\Local\Programs\Sonari\").unwrap();
        set_hkcu_str(&entry, Some("DisplayVersion"), "0.1.0").unwrap();
        refresh_entry(&entry, Path::new(r"D:\dist\mako-sonari.exe"), "0.3.0");
        assert_eq!(hkcu_str(&entry, Some("DisplayVersion")).as_deref(), Some("0.1.0"), "that one is another");
        refresh_entry(&entry, exe, "0.2.0");
        assert_eq!(hkcu_str(&entry, Some("DisplayVersion")).as_deref(), Some("0.2.0"));
    }

    #[test]
    fn formats_sonari_browser_registration_values() {
        let exe = Path::new(r"C:\Users\Deon\AppData\Local\Programs\Sonari\mako-sonari.exe");
        assert_eq!(
            sonari_open_command(exe),
            r#""C:\Users\Deon\AppData\Local\Programs\Sonari\mako-sonari.exe" "%1""#
        );
        assert_eq!(
            sonari_icon_ref(exe),
            r"C:\Users\Deon\AppData\Local\Programs\Sonari\mako-sonari.exe,0"
        );
        assert!(SONARI_URL_ASSOCIATIONS.iter().any(|(s, _)| *s == "http"));
        assert!(SONARI_URL_ASSOCIATIONS.iter().any(|(s, _)| *s == "https"));
        assert!(SONARI_FILE_ASSOCIATIONS.iter().any(|(e, _)| *e == ".html"));
        assert!(SONARI_DEFAULT_APPS_URI.contains(SONARI_APP_NAME));
    }

    #[test]
    fn formats_and_recognizes_mako_finder_folder_command() {
        let exe = Path::new(r"C:\Program Files\Mako\mako-finder.exe");
        let cmd = folder_command_for_exe(exe);
        assert_eq!(cmd, r#""C:\Program Files\Mako\mako-finder.exe" "%1""#);

        assert!(command_targets_mako_finder(&cmd));
        assert!(command_targets_mako_finder(
            r#""D:\Build\MAKO-FINDER.EXE" "%1""#
        ));
        assert!(command_targets_mako_finder(r"X:\mako\mako-finder.exe %1"));

        assert!(!command_targets_mako_finder(""));
        assert!(!command_targets_mako_finder(r#""C:\Windows\explorer.exe" "%1""#));
        assert!(!command_targets_mako_finder(r#""C:\Apps\Files\Files.exe" "%1""#));
    }

    #[test]
    fn registration_predicate_requires_empty_delegate_execute() {
        let cmd = r#""C:\Mako\mako-finder.exe" "%1""#;
        assert!(is_mako_folder_registration_active(Some(cmd), Some("")));
        assert!(!is_mako_folder_registration_active(Some(cmd), None));
        assert!(!is_mako_folder_registration_active(
            Some(cmd),
            Some("{11dbb47c-a525-400b-9e80-a54615a090c0}")
        ));
        assert!(!is_mako_folder_registration_active(
            Some(r#""C:\Windows\explorer.exe" "%1""#),
            Some("")
        ));
    }

    #[test]
    fn formats_and_recognizes_mako_activity_debugger_command() {
        let exe = Path::new(r"C:\Program Files\Mako\mako-activity.exe");
        let dbg = taskmgr_debugger_for_exe(exe);
        assert_eq!(dbg, r#""C:\Program Files\Mako\mako-activity.exe""#);

        assert!(command_targets_mako_activity(&dbg));
        assert!(command_targets_mako_activity(
            r#""D:\Mako\MAKO-ACTIVITY.EXE" --from-ifeo"#
        ));
        assert!(command_targets_mako_activity(r"X:\mako\mako-activity.exe"));

        assert!(!command_targets_mako_activity(""));
        assert!(!command_targets_mako_activity(
            r#""C:\Sysinternals\procexp64.exe""#
        ));
        assert!(!command_targets_mako_activity(
            r#""C:\Program Files\Mako\mako-finder.exe""#
        ));
    }

    #[test]
    fn parses_one_shot_taskmgr_helper_cli_flags() {
        assert_eq!(parse_default_apps_cli(&[]), None);
        assert_eq!(
            parse_default_apps_cli(&["--page".to_string(), "general".to_string()]),
            None
        );

        assert_eq!(
            parse_default_apps_cli(&[
                "--apply-taskmgr-default".to_string(),
                "on".to_string(),
                "--backup-path".to_string(),
                r"C:\Users\Daniel\AppData\Roaming\MakoShell\defaults-restore.txt".to_string(),
            ]),
            Some(TaskmgrCliCommand {
                enabled: true,
                backup_path: Some(PathBuf::from(
                    r"C:\Users\Daniel\AppData\Roaming\MakoShell\defaults-restore.txt"
                )),
            })
        );
        assert_eq!(
            parse_default_apps_cli(&["--apply-taskmgr-default".to_string(), "off".to_string()]),
            Some(TaskmgrCliCommand {
                enabled: false,
                backup_path: None,
            })
        );
    }

    #[test]
    fn defaults_backup_format_round_trips_and_handles_empty_input() {
        let empty = DefaultAppsBackup::decode("");
        assert!(empty.is_empty());

        let backup = DefaultAppsBackup {
            folder: Some(FolderHandlerBackup {
                had_key: true,
                previous_command: Some(r#""C:\Apps\Files.exe" "%1""#.to_string()),
                previous_delegate_execute: Some(String::new()),
            }),
            taskmgr_previous_debugger: Some(r#""C:\Tools\procexp64.exe""#.to_string()),
        };
        assert!(!backup.is_empty());
        let encoded = backup.encode();
        let decoded = DefaultAppsBackup::decode(&encoded);
        assert_eq!(decoded, backup);

        let no_prior = DefaultAppsBackup {
            folder: Some(FolderHandlerBackup {
                had_key: false,
                previous_command: None,
                previous_delegate_execute: None,
            }),
            taskmgr_previous_debugger: None,
        };
        assert_eq!(DefaultAppsBackup::decode(&no_prior.encode()), no_prior);
    }
}
