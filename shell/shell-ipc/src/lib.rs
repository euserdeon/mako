#![forbid(unsafe_code)]
//! Minimal Dock <-> Finder <-> Settings <-> Calendar IPC contract and newline-delimited JSON
//! transport over per-user Windows named pipes
//! (`\\.\pipe\mako-{finder,dock,settings,calendar}-<user>`).
//!
//! What tools may ask of the Dock goes over another, with rules of its own ([`control`]).

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use shell_core::activity::ActivityTab;
use shell_core::calendar::{Date, DateTime, ItemId, Section, TimeOfDay};
use shell_core::{Appearance, DesktopPreferences, Language, ScreenRect, SettingsPage};
use thiserror::Error;

pub mod control;

use control::Refusal;

/// Errors returned by IPC message framing or pipe client I/O.
#[derive(Debug, Error)]
pub enum IpcError {
    #[error("IPC serialization failed: {0}")]
    Serialize(#[from] serde_json::Error),
    #[error("IPC pipe I/O failed on {pipe}: {source}")]
    Io {
        pipe: String,
        #[source]
        source: std::io::Error,
    },
    #[error("IPC server closed connection before replying")]
    EmptyReply,
}

impl IpcError {
    /// Whether nobody listens on the pipe, as of an app that is not running or is only starting.
    pub fn is_nobody(&self) -> bool {
        matches!(self, Self::Io { source, .. } if source.kind() == ErrorKind::NotFound)
    }
}

/// Theme mode signaled across the Dock <-> Finder IPC boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IpcThemeMode {
    Dark,
    Light,
}

/// Messages sent from the Dock / Top Menu Bar (or secondary Finder instances) to the primary Finder process.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
// One at a time is read off the pipe and gone: not worth a box.
#[allow(clippy::large_enum_variant)]
pub enum DockMessage {
    OpenAt { path: PathBuf },
    /// Open `path`'s parent folder and highlight `path` (e.g. "Show in folder" / `/select,<path>`).
    RevealPath { path: PathBuf },
    ThemeChanged { mode: IpcThemeMode },
    /// Live shell appearance update (interface theme, accent color, and glass profile).
    AppearanceChanged { appearance: Appearance },
    /// The language chosen in Settings changed: say everything again in it.
    LanguageChanged { language: Language },
    FocusWindow,
    NewFolder,
    SetViewMode { mode: String },
    ToggleHiddenFiles,
    Refresh,
    OpenThisPc,
    OpenRecents,
    Ping,
}

/// Messages sent to the Dock (`\\.\pipe\mako-dock-<user>`) by Finder and Settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FinderMessage {
    /// Live appearance from Settings. The Dock applies it at once and persists it debounced.
    AppearancePreview {
        appearance: Appearance,
    },
    /// Live taskbar replacement toggle from Settings -> General.
    SetReplaceTaskbar {
        enabled: bool,
    },
    /// Whether Mako runs as administrator, from Settings -> General. It starts anew to do so.
    SetRunAsAdmin {
        enabled: bool,
    },
    /// Whether tools may control the shell (`control`), from Settings -> General. A shell that is
    /// an administrator asks the user itself before it lets them.
    SetToolControl {
        enabled: bool,
    },
    /// Dynamic Light/Dark desktop wallpaper preferences from Settings -> Wallpaper.
    SetDynamicWallpaper {
        enabled: bool,
        light_path: Option<String>,
        dark_path: Option<String>,
    },
    WindowStateChanged {
        hwnd: u64,
        focused: bool,
        rect: ScreenRect,
    },
    ThemeChanged {
        mode: IpcThemeMode,
    },
    Pong,
    /// The Calendar saved its data: the Dock reads it again and re-arms its alarms.
    CalendarChanged,
    /// The desktop's view options, chosen in its own menus. The Dock keeps them.
    SetDesktop {
        desktop: DesktopPreferences,
    },
    /// Whether the words of the song are shown, chosen on the island itself.
    SetIslandLyrics {
        on: bool,
    },
    /// Apps' own icons changed elsewhere (Settings gave them theirs back): the Dock reads the
    /// list again.
    CustomIconsChanged,
    /// Empty the clipboard history, but for what is pinned.
    ClearClipboard,
    /// Show the clipboard history, as its key does.
    ShowClipboard,
    /// Put a folder at the end of the Dock.
    AddFolder {
        path: String,
    },
}

/// The longest message Mako's programs take, its line break included.
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;
/// How long a message has to be heard: the thread that listens for them waits for nothing else.
const HEARD_WITHIN: Duration = Duration::from_secs(5);

/// The one message `line` holds, or why it is not taken.
pub fn decode_message<T: DeserializeOwned>(line: &[u8]) -> Result<T, Refusal> {
    let line = control::one_object(line, MAX_MESSAGE_BYTES)?;
    serde_json::from_slice(line).map_err(|_| Refusal::Malformed)
}

impl FinderMessage {
    /// The message `line` holds, or why the Dock does not take it.
    pub fn decode(line: &[u8]) -> Result<Self, Refusal> {
        let message = decode_message(line)?;
        match &message {
            Self::SetDynamicWallpaper { light_path, dark_path, .. }
                if ![light_path, dark_path].into_iter().flatten().all(|path| may_be_a_file(path)) =>
            {
                Err(Refusal::Malformed)
            }
            Self::AddFolder { path } if path.trim().is_empty() || !may_be_a_file(path) => Err(Refusal::Malformed),
            _ => Ok(message),
        }
    }
}

/// Whether `path` is of a file on a drive or in a shared folder, or empty. What else Windows opens
/// by a path, such as a device or the pipe of another program, is not for the Dock to open: it may
/// be an administrator.
fn may_be_a_file(path: &str) -> bool {
    if path.trim().is_empty() {
        return true;
    }
    let path = path.replace('/', r"\");
    let on_drive = |path: &str| {
        matches!(path.as_bytes(), [drive, b':', b'\\', ..] if drive.is_ascii_alphabetic())
    };
    let in_share = |path: &str| {
        let mut parts = path.split('\\');
        let (server, share) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        let not_files = ["", "pipe", "mailslot", "ipc$"];
        !matches!(server, "" | "." | "?")
            && !not_files.iter().any(|other| share.eq_ignore_ascii_case(other))
    };
    if path.contains(char::is_control) {
        return false;
    }
    let Some(place) = path.strip_prefix(r"\\") else {
        return on_drive(&path);
    };
    let Some(place) = place.strip_prefix(r"?\") else {
        return in_share(place);
    };
    match place.split_at_checked(4) {
        Some((unc, share)) if unc.eq_ignore_ascii_case(r"UNC\") => in_share(share),
        _ => on_drive(place),
    }
}

/// Messages sent to the Settings app (`\\.\pipe\mako-settings-<user>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
// One at a time is read off the pipe and gone: not worth a box.
#[allow(clippy::large_enum_variant)]
pub enum SettingsMessage {
    /// Bring the existing Settings window forward (single instance).
    Focus,
    /// Open a specific sidebar page and bring the Settings window forward.
    ShowPage { page: SettingsPage },
    /// The Dock changed the appearance itself (for example from its context menu).
    AppearanceChanged { appearance: Appearance },
    /// An app was given another icon, or its own back, in the Dock: the list is read again.
    CustomIconsChanged,
    /// Whether tools may control the shell: what came of asking the user.
    ToolControlChanged { enabled: bool },
    /// Close the window.
    Close,
}

/// Messages sent to the Space app (`\\.\pipe\mako-space-<user>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
// One at a time is read off the pipe and gone: not worth a box.
#[allow(clippy::large_enum_variant)]
pub enum SpaceMessage {
    /// Bring the existing Mako Space window forward (single instance).
    Focus,
    /// The shell's appearance changed (theme, accent, glass, language).
    AppearanceChanged { appearance: Appearance },
}

/// Messages sent to the Calendar app (`\\.\pipe\mako-calendar-<user>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
// One at a time is read off the pipe and gone: not worth a box.
#[allow(clippy::large_enum_variant)]
pub enum CalendarMessage {
    /// Bring the existing Calendar window forward (single instance).
    Focus,
    /// Show the calendar on a day.
    ShowDate { date: Date },
    /// Open an event, as it happens on a day.
    ShowEvent { event: ItemId, date: Date },
    /// Open one of the app's sections.
    ShowSection { section: Section },
    /// The shell's appearance changed (theme, accent, glass, language, clock).
    AppearanceChanged { appearance: Appearance },
    /// The shell rang something and wrote down what it rang: alarms that rang once are off.
    RuntimeChanged,
    /// "Repeat" on a timer's banner: start that timer again.
    RestartTimer { timer: ItemId },
    /// Create and immediately start a countdown timer without stealing focus.
    StartTimer { duration_ms: u64, label: String },
    /// Pause a running timer without stealing focus.
    PauseTimer { timer: ItemId },
    /// Resume a paused timer (or start an idle one) without stealing focus.
    ResumeTimer { timer: ItemId },
    /// Extend a running or paused timer by `extra_ms` without stealing focus.
    AddTimerTime { timer: ItemId, extra_ms: u64 },
    /// Reset a timer back to idle without stealing focus.
    ResetTimer { timer: ItemId },
    /// Delete a timer without stealing focus.
    RemoveTimer { timer: ItemId },
    /// Create and arm a one-shot alarm without stealing focus.
    CreateAlarm { time: TimeOfDay, label: String },
    /// Create a timed calendar event without stealing focus.
    CreateEvent {
        title: String,
        start: DateTime,
        duration_minutes: i64,
    },
}

/// Messages sent to the Notes app (`\\.\pipe\mako-notes-<user>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
// One at a time is read off the pipe and gone: not worth a box.
#[allow(clippy::large_enum_variant)]
pub enum NotesMessage {
    /// Bring the existing Mako Notes window forward (single instance).
    Focus,
    /// Open a specific note by id and bring the window forward.
    OpenNote { note_id: u64 },
    /// Create a Quick Note (optionally seeded with title/body) and focus it.
    CreateQuickNote {
        #[serde(default)]
        title: String,
        #[serde(default)]
        body: String,
    },
    /// Open the global Attachments Browser view.
    ShowAttachmentsBrowser,
    /// The shell's appearance changed (theme, accent, glass, language, reduce motion).
    AppearanceChanged { appearance: Appearance },
    /// Another process (e.g. Spotlight offline write) modified `notes.db`; reload.
    ReloadData,
}

/// Messages sent to the Activity Monitor app (`\\.\pipe\mako-activity-<user>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
// One at a time is read off the pipe and gone: not worth a box.
#[allow(clippy::large_enum_variant)]
pub enum ActivityMessage {
    /// Bring the existing Activity Monitor window forward (single instance).
    Focus,
    /// Open a specific tab and bring the window forward.
    ShowTab { tab: ActivityTab },
    /// The shell's appearance changed (theme, accent, glass, language).
    AppearanceChanged { appearance: Appearance },
}

/// Messages sent to the desktop (`\\.\pipe\mako-desktop-<user>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
// One at a time is read off the pipe and gone: not worth a box.
#[allow(clippy::large_enum_variant)]
pub enum DesktopMessage {
    /// The shell's appearance changed (theme, accent, glass, language, the desktop's options).
    AppearanceChanged { appearance: Appearance },
    /// Finder saved the tags: read them again.
    TagsChanged,
    /// Give Explorer its desktop back and go.
    Quit,
}

/// Messages sent to Mako Media (`\\.\pipe\mako-media-<user>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
// One at a time is read off the pipe and gone: not worth a box.
#[allow(clippy::large_enum_variant)]
pub enum MediaMessage {
    /// Bring the existing Mako Media window forward (single instance).
    Focus,
    /// Open one or more local media files, either replacing the queue or appending to it.
    OpenFiles {
        paths: Vec<PathBuf>,
        #[serde(default)]
        enqueue: bool,
    },
    /// Toggle play/pause on the running player.
    TogglePlayPause,
    /// The shell's appearance changed (theme, accent, glass, language, reduce motion).
    AppearanceChanged { appearance: Appearance },
    /// The language chosen in Settings changed.
    LanguageChanged { language: Language },
    /// Close the media player cleanly.
    Quit,
}

impl MediaMessage {
    /// Decodes and validates one `MediaMessage`, rejecting non-file/device/pipe paths.
    pub fn decode(line: &[u8]) -> Result<Self, Refusal> {
        let message: Self = decode_message(line)?;
        match &message {
            Self::OpenFiles { paths, .. }
                if paths.is_empty()
                    || !paths.iter().all(|path| {
                        path.to_str()
                            .is_some_and(|s| !s.trim().is_empty() && may_be_a_file(s))
                    }) =>
            {
                Err(Refusal::Malformed)
            }
            _ => Ok(message),
        }
    }
}

/// Target calculator mode sent over `\\.\pipe\mako-calculator-<user>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CalculatorMode {
    Basic,
    Scientific,
    Programmer,
}

/// Messages sent to Mako Calculator (`\\.\pipe\mako-calculator-<user>`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
// One at a time is read off the pipe and gone: not worth a box.
#[allow(clippy::large_enum_variant)]
pub enum CalculatorMessage {
    /// Bring the existing Calculator window forward (single instance).
    Focus,
    /// Load a validated arithmetic expression into the Calculator display.
    OpenExpression { expr: String },
    /// Switch the active Calculator mode.
    SetMode { mode: CalculatorMode },
    /// The shell's appearance changed (theme, accent, glass, language, reduce motion).
    AppearanceChanged { appearance: Appearance },
    /// Close the Calculator window cleanly.
    Close,
}

impl CalculatorMessage {
    /// Maximum byte length accepted for an incoming `OpenExpression` string.
    pub const MAX_EXPR_BYTES: usize = 160;

    /// Decodes and validates one `CalculatorMessage`.
    pub fn decode(line: &[u8]) -> Result<Self, Refusal> {
        let message: Self = decode_message(line)?;
        match &message {
            Self::OpenExpression { expr }
                if expr.trim().is_empty()
                    || expr.len() > Self::MAX_EXPR_BYTES
                    || expr.chars().any(char::is_control) =>
            {
                Err(Refusal::Malformed)
            }
            _ => Ok(message),
        }
    }
}

fn sanitize_username(username: &str) -> String {
    let sanitized: String = username
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if sanitized.is_empty() {
        "default".to_string()
    } else {
        sanitized
    }
}

/// Builds the per-user Windows named pipe path `\\.\pipe\mako-finder-<user>`.
pub fn pipe_name_for_user(username: &str) -> String {
    let suffix = sanitize_username(username);
    format!(r"\\.\pipe\mako-finder-{suffix}")
}

/// Builds the per-user Windows named pipe path `\\.\pipe\mako-dock-<user>`.
pub fn dock_pipe_name_for_user(username: &str) -> String {
    let suffix = sanitize_username(username);
    format!(r"\\.\pipe\mako-dock-{suffix}")
}

/// Builds the per-user Windows named pipe path `\\.\pipe\mako-settings-<user>`.
pub fn settings_pipe_name_for_user(username: &str) -> String {
    let suffix = sanitize_username(username);
    format!(r"\\.\pipe\mako-settings-{suffix}")
}

/// Builds the per-user Windows named pipe path `\\.\pipe\mako-space-<user>`.
pub fn space_pipe_name_for_user(username: &str) -> String {
    let suffix = sanitize_username(username);
    format!(r"\\.\pipe\mako-space-{suffix}")
}

/// Builds the per-user Windows named pipe path `\\.\pipe\mako-calendar-<user>`.
pub fn calendar_pipe_name_for_user(username: &str) -> String {
    let suffix = sanitize_username(username);
    format!(r"\\.\pipe\mako-calendar-{suffix}")
}

/// Builds the per-user Windows named pipe path `\\.\pipe\mako-notes-<user>`.
pub fn notes_pipe_name_for_user(username: &str) -> String {
    let suffix = sanitize_username(username);
    format!(r"\\.\pipe\mako-notes-{suffix}")
}

/// Builds the per-user Windows named pipe path `\\.\pipe\mako-activity-<user>`.
pub fn activity_pipe_name_for_user(username: &str) -> String {
    let suffix = sanitize_username(username);
    format!(r"\\.\pipe\mako-activity-{suffix}")
}

/// Builds the per-user Windows named pipe path `\\.\pipe\mako-desktop-<user>`.
pub fn desktop_pipe_name_for_user(username: &str) -> String {
    let suffix = sanitize_username(username);
    format!(r"\\.\pipe\mako-desktop-{suffix}")
}

/// Builds the per-user Windows named pipe path `\\.\pipe\mako-media-<user>`.
pub fn media_pipe_name_for_user(username: &str) -> String {
    let suffix = sanitize_username(username);
    format!(r"\\.\pipe\mako-media-{suffix}")
}

/// Builds the per-user Windows named pipe path `\\.\pipe\mako-calculator-<user>`.
pub fn calculator_pipe_name_for_user(username: &str) -> String {
    let suffix = sanitize_username(username);
    format!(r"\\.\pipe\mako-calculator-{suffix}")
}

fn current_user() -> String {
    std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "default".to_string())
}

/// Returns `\\.\pipe\mako-finder-<current_user>` using `USERNAME` / `USER` env vars.
pub fn default_pipe_name() -> String {
    pipe_name_for_user(&current_user())
}

/// Returns `\\.\pipe\mako-settings-<current_user>` using `USERNAME` / `USER` env vars.
pub fn default_settings_pipe_name() -> String {
    settings_pipe_name_for_user(&current_user())
}

/// Returns `\\.\pipe\mako-space-<current_user>` using `USERNAME` / `USER` env vars.
pub fn default_space_pipe_name() -> String {
    space_pipe_name_for_user(&current_user())
}

/// Returns `\\.\pipe\mako-calendar-<current_user>` using `USERNAME` / `USER` env vars.
pub fn default_calendar_pipe_name() -> String {
    calendar_pipe_name_for_user(&current_user())
}

/// Returns `\\.\pipe\mako-dock-<current_user>` using `USERNAME` / `USER` env vars.
pub fn default_dock_pipe_name() -> String {
    dock_pipe_name_for_user(&current_user())
}

/// Returns `\\.\pipe\mako-notes-<current_user>` using `USERNAME` / `USER` env vars.
pub fn default_notes_pipe_name() -> String {
    notes_pipe_name_for_user(&current_user())
}

/// Returns `\\.\pipe\mako-activity-<current_user>` using `USERNAME` / `USER` env vars.
pub fn default_activity_pipe_name() -> String {
    activity_pipe_name_for_user(&current_user())
}

/// Returns `\\.\pipe\mako-desktop-<current_user>` using `USERNAME` / `USER` env vars.
pub fn default_desktop_pipe_name() -> String {
    desktop_pipe_name_for_user(&current_user())
}

/// Returns `\\.\pipe\mako-media-<current_user>` using `USERNAME` / `USER` env vars.
pub fn default_media_pipe_name() -> String {
    media_pipe_name_for_user(&current_user())
}

/// Returns `\\.\pipe\mako-calculator-<current_user>` using `USERNAME` / `USER` env vars.
pub fn default_calculator_pipe_name() -> String {
    calculator_pipe_name_for_user(&current_user())
}

/// Encodes a message as a single newline-terminated JSON line.
pub fn encode_line<T: Serialize>(msg: &T) -> Result<String, IpcError> {
    let mut line = serde_json::to_string(msg)?;
    line.push('\n');
    Ok(line)
}

/// Decodes a single newline-delimited JSON message.
pub fn decode_line<T: DeserializeOwned>(line: &str) -> Result<T, IpcError> {
    Ok(serde_json::from_str(line.trim())?)
}

/// Says `msg` on a pipe of Mako's, and waits until it was heard: who listens looks at which program
/// speaks, and one that closed right after its last word would be nobody by then. That is a moment,
/// and [`HEARD_WITHIN`] at most, so never on the thread of a window. Returns what was answered,
/// which is nothing to all but a `Ping`.
fn say<T: Serialize>(pipe_path: &str, msg: &T) -> Result<String, IpcError> {
    let line = encode_line(msg)?;
    control::within(pipe_path, HEARD_WITHIN, move |pipe, until| {
        let failed = |source| IpcError::Io { pipe: pipe.to_string(), source };
        let mut stream = control::open(pipe, until).map_err(failed)?;
        stream.write_all(line.as_bytes()).map_err(failed)?;
        let mut answer = String::new();
        // Without one this ends as it is let go of, which is an error to Windows.
        let _ = BufReader::new(stream.take(MAX_MESSAGE_BYTES as u64)).read_line(&mut answer);
        Ok(answer)
    })
}

/// Says it to an app that may only be starting: again, for `patience`, while nobody listens yet.
pub fn once_it_listens(
    patience: Duration,
    say: impl Fn() -> Result<(), IpcError>,
) -> Result<(), IpcError> {
    let until = Instant::now() + patience;
    loop {
        match say() {
            Err(error) if error.is_nobody() && Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(25));
            }
            said => return said,
        }
    }
}

/// Sends a single `DockMessage` to a listening Finder named pipe.
///
/// For `DockMessage::Ping`, returns the `FinderMessage::Pong` reply.
pub fn send_dock_message(
    pipe_path: &str,
    msg: &DockMessage,
) -> Result<Option<FinderMessage>, IpcError> {
    let answer = say(pipe_path, msg)?;
    match msg {
        DockMessage::Ping if answer.is_empty() => Err(IpcError::EmptyReply),
        DockMessage::Ping => Ok(Some(decode_line(&answer)?)),
        _ => Ok(None),
    }
}

/// Sends a single `FinderMessage` to a listening Dock named pipe (`\\.\pipe\mako-dock-<user>`).
pub fn send_finder_message(pipe_path: &str, msg: &FinderMessage) -> Result<(), IpcError> {
    say(pipe_path, msg).map(|_| ())
}

/// Sends a single `SettingsMessage` to a listening Settings named pipe.
pub fn send_settings_message(pipe_path: &str, msg: &SettingsMessage) -> Result<(), IpcError> {
    say(pipe_path, msg).map(|_| ())
}

/// Sends a single `CalendarMessage` to a listening Calendar named pipe.
pub fn send_calendar_message(pipe_path: &str, msg: &CalendarMessage) -> Result<(), IpcError> {
    say(pipe_path, msg).map(|_| ())
}

/// Sends a single `NotesMessage` to a listening Mako Notes named pipe.
pub fn send_notes_message(pipe_path: &str, msg: &NotesMessage) -> Result<(), IpcError> {
    say(pipe_path, msg).map(|_| ())
}

/// Sends a single `ActivityMessage` to a listening Activity Monitor named pipe.
pub fn send_activity_message(pipe_path: &str, msg: &ActivityMessage) -> Result<(), IpcError> {
    say(pipe_path, msg).map(|_| ())
}

/// Sends a single `DesktopMessage` to a listening desktop named pipe.
pub fn send_desktop_message(pipe_path: &str, msg: &DesktopMessage) -> Result<(), IpcError> {
    say(pipe_path, msg).map(|_| ())
}

/// Sends a single `SpaceMessage` to a listening Mako Space named pipe.
pub fn send_space_message(pipe_path: &str, msg: &SpaceMessage) -> Result<(), IpcError> {
    say(pipe_path, msg).map(|_| ())
}

/// Sends a single `MediaMessage` to a listening Mako Media named pipe.
pub fn send_media_message(pipe_path: &str, msg: &MediaMessage) -> Result<(), IpcError> {
    say(pipe_path, msg).map(|_| ())
}

/// Sends a single `CalculatorMessage` to a listening Mako Calculator named pipe.
pub fn send_calculator_message(pipe_path: &str, msg: &CalculatorMessage) -> Result<(), IpcError> {
    say(pipe_path, msg).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_and_appearance_messages_round_trip_json() {
        let mut appearance = Appearance::default();
        appearance.glass.tint_level = Some(0.42);
        let preview = FinderMessage::AppearancePreview { appearance };
        let line = encode_line(&preview).unwrap();
        assert_eq!(decode_line::<FinderMessage>(&line).unwrap(), preview);
        for msg in [
            SettingsMessage::Focus,
            SettingsMessage::ShowPage {
                page: SettingsPage::MenuBar,
            },
            SettingsMessage::AppearanceChanged { appearance },
            SettingsMessage::ToolControlChanged { enabled: true },
            SettingsMessage::Close,
        ] {
            let line = encode_line(&msg).unwrap();
            assert_eq!(decode_line::<SettingsMessage>(&line).unwrap(), msg);
        }
        assert_eq!(
            encode_line(&SettingsMessage::ShowPage {
                page: SettingsPage::DesktopDock,
            })
            .unwrap()
            .trim(),
            "{\"type\":\"show_page\",\"page\":\"desktop_dock\"}"
        );
        assert_eq!(
            settings_pipe_name_for_user("Deon M"),
            r"\\.\pipe\mako-settings-deon_m"
        );
    }

    /// What the Dock makes of the bytes on its pipe.
    #[test]
    fn the_dock_takes_one_whole_message_and_no_more() {
        let line = encode_line(&FinderMessage::CalendarChanged).unwrap();
        assert_eq!(FinderMessage::decode(line.as_bytes()), Ok(FinderMessage::CalendarChanged));
        let preview = FinderMessage::AppearancePreview { appearance: Appearance::default() };
        let line = encode_line(&preview).unwrap();
        assert!(line.len() < MAX_MESSAGE_BYTES / 4, "{}", line.len());
        assert_eq!(FinderMessage::decode(line.as_bytes()), Ok(preview));

        let long = format!(
            "{{\"type\":\"calendar_changed\"{}}}\n",
            " ".repeat(MAX_MESSAGE_BYTES)
        );
        assert_eq!(FinderMessage::decode(long.as_bytes()), Err(Refusal::TooLong));
        for bytes in [
            &b""[..],
            b"\n",
            b"\xff\xfe\n",
            b"[\"calendar_changed\"]\n",
            b"\"calendar_changed\"\n",
            b"{\"type\":\"calendar_changed\"\n",
            b"{\"type\":\"calendar_changed\"} {}\n",
            b"{\"type\":\"calendar_changed\"}\n{\"type\":\"pong\"}\n",
            b"{\"type\":\"run\"}\n",
            b"{\"type\":\"set_run_as_admin\"}\n",
            b"{\"type\":\"set_run_as_admin\",\"enabled\":\"yes\"}\n",
        ] {
            let said = String::from_utf8_lossy(bytes);
            assert_eq!(FinderMessage::decode(bytes), Err(Refusal::Malformed), "{said}");
        }
    }

    /// What the apps make of the bytes on theirs, whatever it is they are told.
    #[test]
    fn an_app_takes_one_whole_message_and_no_more() {
        fn takes<T: DeserializeOwned + Serialize + PartialEq + std::fmt::Debug>(message: T) {
            let line = encode_line(&message).unwrap();
            assert!(line.len() < MAX_MESSAGE_BYTES / 4, "{}", line.len());
            assert_eq!(decode_message::<T>(line.as_bytes()).as_ref(), Ok(&message));
            let object = line.trim_end().strip_suffix('}').unwrap();
            let long = format!("{object}{}}}\n", " ".repeat(MAX_MESSAGE_BYTES));
            assert_eq!(decode_message::<T>(long.as_bytes()), Err(Refusal::TooLong));
            for bytes in [
                object.to_string(),
                format!("[{}]\n", line.trim_end()),
                format!("{} {{}}\n", line.trim_end()),
                format!("{line}{line}"),
                "{\"type\":\"run\"}\n".into(),
                "\"focus\"\n".into(),
                "\n".into(),
                String::new(),
            ] {
                assert_eq!(decode_message::<T>(bytes.as_bytes()), Err(Refusal::Malformed), "{bytes}");
            }
            assert_eq!(decode_message::<T>(b"\xff\xfe\n"), Err(Refusal::Malformed));
        }
        let appearance = Appearance::default();
        takes(DockMessage::AppearanceChanged { appearance });
        takes(SettingsMessage::AppearanceChanged { appearance });
        takes(CalendarMessage::AppearanceChanged { appearance });
        takes(NotesMessage::AppearanceChanged { appearance });
        takes(ActivityMessage::AppearanceChanged { appearance });
        takes(SpaceMessage::AppearanceChanged { appearance });
        takes(DesktopMessage::AppearanceChanged { appearance });
        takes(CalculatorMessage::AppearanceChanged { appearance });
        takes(CalculatorMessage::SetMode {
            mode: CalculatorMode::Scientific,
        });
        assert_eq!(
            calculator_pipe_name_for_user("Daniel S"),
            r"\\.\pipe\mako-calculator-daniel_s"
        );
        let ok_expr = encode_line(&CalculatorMessage::OpenExpression {
            expr: "200+15%".into(),
        })
        .unwrap();
        assert_eq!(
            CalculatorMessage::decode(ok_expr.as_bytes()),
            Ok(CalculatorMessage::OpenExpression {
                expr: "200+15%".into(),
            })
        );
        let bad_expr = encode_line(&CalculatorMessage::OpenExpression {
            expr: "   ".into(),
        })
        .unwrap();
        assert_eq!(
            CalculatorMessage::decode(bad_expr.as_bytes()),
            Err(Refusal::Malformed)
        );
    }

    #[test]
    fn only_an_app_that_is_starting_is_told_again() {
        let failed = |kind: ErrorKind| IpcError::Io { pipe: String::new(), source: kind.into() };
        let tries = std::cell::Cell::new(0);
        let told = |patience, answer: &dyn Fn(u32) -> Result<(), IpcError>| {
            tries.set(0);
            let said = once_it_listens(patience, || {
                tries.set(tries.get() + 1);
                answer(tries.get())
            });
            (said.is_ok(), tries.get())
        };
        let long = Duration::from_secs(60);
        assert_eq!(told(long, &|_| Ok(())), (true, 1));
        let third = |nth| if nth < 3 { Err(failed(ErrorKind::NotFound)) } else { Ok(()) };
        assert_eq!(told(long, &third), (true, 3));
        for other in [ErrorKind::TimedOut, ErrorKind::PermissionDenied, ErrorKind::BrokenPipe] {
            assert_eq!(told(long, &|_| Err(failed(other))), (false, 1), "{other}");
        }
        assert_eq!(told(Duration::ZERO, &|_| Err(failed(ErrorKind::NotFound))), (false, 1));
    }

    #[test]
    fn a_wallpaper_is_a_file_and_not_a_device_or_a_pipe() {
        let decoded = |path: &str| {
            let message = FinderMessage::SetDynamicWallpaper {
                enabled: true,
                light_path: None,
                dark_path: Some(path.into()),
            };
            let decoded = FinderMessage::decode(encode_line(&message).unwrap().as_bytes());
            assert!(decoded.as_ref().is_ok_and(|same| *same == message) || decoded.is_err());
            decoded.is_ok()
        };
        for path in [
            "",
            r"C:\Users\someone\Pictures\dia de sol \u{e9}.jpg",
            "d:/pictures/night.webp",
            r"\\nas\pictures\night.png",
            r"\\?\C:\a folder\night.png",
            r"\\?\UNC\nas\pictures\night.png",
        ] {
            assert!(decoded(path), "{path}");
        }
        for path in [
            r"night.png",
            r"..\night.png",
            r"C:night.png",
            r"\night.png",
            r"\\.\pipe\x.png",
            r"//./pipe/x.png",
            r"//?/pipe/x.png",
            r"\\?\pipe\x.png",
            r"\\?\GLOBALROOT\Device\NamedPipe\x.png",
            r"\\.\C:\night.png",
            r"\??\C:\night.png",
            r"\\nas\pipe\x.png",
            r"\\nas\PIPE\x.png",
            r"\\?\unc\nas\Pipe\x.png",
            r"\\nas",
            r"\\nas\\pipe\x.png",
            "C:\\night.png\0.jpg",
        ] {
            assert!(!decoded(path), "{path}");
        }
    }

    #[test]
    fn notes_messages_round_trip_json() {
        for msg in [
            NotesMessage::Focus,
            NotesMessage::OpenNote { note_id: 77 },
            NotesMessage::CreateQuickNote {
                title: "Ideas".into(),
                body: "First line".into(),
            },
            NotesMessage::ShowAttachmentsBrowser,
            NotesMessage::AppearanceChanged {
                appearance: Appearance::default(),
            },
            NotesMessage::ReloadData,
        ] {
            let line = encode_line(&msg).unwrap();
            assert_eq!(decode_line::<NotesMessage>(&line).unwrap(), msg);
        }
        assert_eq!(
            notes_pipe_name_for_user("Daniel Silva"),
            r"\\.\pipe\mako-notes-daniel_silva"
        );
    }

    #[test]
    fn activity_messages_round_trip_json() {
        for msg in [
            ActivityMessage::Focus,
            ActivityMessage::ShowTab {
                tab: ActivityTab::Memory,
            },
            ActivityMessage::AppearanceChanged {
                appearance: Appearance::default(),
            },
        ] {
            let line = encode_line(&msg).unwrap();
            assert_eq!(decode_line::<ActivityMessage>(&line).unwrap(), msg);
        }
        assert_eq!(
            activity_pipe_name_for_user("Daniel Silva"),
            r"\\.\pipe\mako-activity-daniel_silva"
        );
    }

    #[test]
    fn desktop_messages_round_trip_json() {
        for msg in [
            DesktopMessage::AppearanceChanged {
                appearance: Appearance::default(),
            },
            DesktopMessage::TagsChanged,
            DesktopMessage::Quit,
        ] {
            let line = encode_line(&msg).unwrap();
            assert_eq!(decode_line::<DesktopMessage>(&line).unwrap(), msg);
        }
        let chosen = FinderMessage::SetDesktop {
            desktop: DesktopPreferences {
                use_stacks: true,
                ..DesktopPreferences::default()
            },
        };
        let line = encode_line(&chosen).unwrap();
        assert_eq!(decode_line::<FinderMessage>(&line).unwrap(), chosen);
        let chosen = FinderMessage::SetIslandLyrics { on: true };
        let line = encode_line(&chosen).unwrap();
        assert_eq!(decode_line::<FinderMessage>(&line).unwrap(), chosen);
        let line = encode_line(&FinderMessage::CustomIconsChanged).unwrap();
        assert_eq!(
            decode_line::<FinderMessage>(&line).unwrap(),
            FinderMessage::CustomIconsChanged
        );
        let line = encode_line(&FinderMessage::ClearClipboard).unwrap();
        assert_eq!(decode_line::<FinderMessage>(&line).unwrap(), FinderMessage::ClearClipboard);
        let line = encode_line(&SettingsMessage::CustomIconsChanged).unwrap();
        assert_eq!(
            decode_line::<SettingsMessage>(&line).unwrap(),
            SettingsMessage::CustomIconsChanged
        );
        assert_eq!(
            desktop_pipe_name_for_user("Deon M"),
            r"\\.\pipe\mako-desktop-deon_m"
        );
    }

    #[test]
    fn calendar_messages_round_trip_json() {
        let date = Date::new(2026, 12, 7);
        for msg in [
            CalendarMessage::Focus,
            CalendarMessage::ShowDate { date },
            CalendarMessage::ShowEvent { event: 42, date },
            CalendarMessage::ShowSection {
                section: Section::Alarms,
            },
            CalendarMessage::AppearanceChanged {
                appearance: Appearance::default(),
            },
            CalendarMessage::RuntimeChanged,
            CalendarMessage::RestartTimer { timer: 7 },
            CalendarMessage::StartTimer {
                duration_ms: 600_000,
                label: "Coffee".into(),
            },
            CalendarMessage::PauseTimer { timer: 7 },
            CalendarMessage::ResumeTimer { timer: 7 },
            CalendarMessage::AddTimerTime {
                timer: 7,
                extra_ms: 60_000,
            },
            CalendarMessage::ResetTimer { timer: 7 },
            CalendarMessage::RemoveTimer { timer: 7 },
            CalendarMessage::CreateAlarm {
                time: TimeOfDay::new(7, 30),
                label: "Wake".into(),
            },
            CalendarMessage::CreateEvent {
                title: "Standup".into(),
                start: date.at(9, 30),
                duration_minutes: 30,
            },
        ] {
            let line = encode_line(&msg).unwrap();
            assert_eq!(decode_line::<CalendarMessage>(&line).unwrap(), msg);
        }
        assert_eq!(
            encode_line(&CalendarMessage::ShowSection {
                section: Section::WorldClock
            })
            .unwrap()
            .trim(),
            "{\"type\":\"show_section\",\"section\":\"world_clock\"}"
        );
        assert_eq!(
            calendar_pipe_name_for_user("Deon M"),
            r"\\.\pipe\mako-calendar-deon_m"
        );
    }

    #[test]
    fn dock_messages_round_trip_json() {
        let cases = [
            DockMessage::LanguageChanged {
                language: Language::PtBr,
            },
            DockMessage::OpenAt {
                path: PathBuf::from(r"C:\Users\Daniel\Downloads"),
            },
            DockMessage::RevealPath {
                path: PathBuf::from(r"C:\Users\Daniel\Downloads\report.pdf"),
            },
            DockMessage::ThemeChanged {
                mode: IpcThemeMode::Dark,
            },
            DockMessage::ThemeChanged {
                mode: IpcThemeMode::Light,
            },
            DockMessage::FocusWindow,
            DockMessage::NewFolder,
            DockMessage::SetViewMode {
                mode: "columns".to_string(),
            },
            DockMessage::ToggleHiddenFiles,
            DockMessage::Refresh,
            DockMessage::OpenThisPc,
            DockMessage::OpenRecents,
            DockMessage::Ping,
        ];
        for msg in cases {
            let line = encode_line(&msg).expect("serialize DockMessage");
            assert!(line.ends_with('\n'));
            let parsed: DockMessage = decode_line(&line).expect("deserialize DockMessage");
            assert_eq!(parsed, msg);
        }
    }

    #[test]
    fn finder_messages_round_trip_json() {
        let cases = [
            FinderMessage::WindowStateChanged {
                hwnd: 0x0012_3456,
                focused: true,
                rect: ScreenRect::new(120, 80, 1140, 700),
            },
            FinderMessage::ThemeChanged {
                mode: IpcThemeMode::Dark,
            },
            FinderMessage::ThemeChanged {
                mode: IpcThemeMode::Light,
            },
            FinderMessage::Pong,
            FinderMessage::SetToolControl { enabled: true },
        ];
        for msg in cases {
            let line = encode_line(&msg).expect("serialize FinderMessage");
            assert!(line.ends_with('\n'));
            let parsed: FinderMessage = decode_line(&line).expect("deserialize FinderMessage");
            assert_eq!(parsed, msg);
        }
    }

    #[test]
    fn pipe_name_sanitizes_username() {
        assert_eq!(
            pipe_name_for_user("Daniel Silva"),
            r"\\.\pipe\mako-finder-daniel_silva"
        );
        assert_eq!(
            dock_pipe_name_for_user("Daniel Silva"),
            r"\\.\pipe\mako-dock-daniel_silva"
        );
        assert_eq!(
            media_pipe_name_for_user("Daniel Silva"),
            r"\\.\pipe\mako-media-daniel_silva"
        );
        assert_eq!(pipe_name_for_user(""), r"\\.\pipe\mako-finder-default");
        assert_eq!(dock_pipe_name_for_user(""), r"\\.\pipe\mako-dock-default");
        assert_eq!(media_pipe_name_for_user(""), r"\\.\pipe\mako-media-default");
    }

    #[test]
    fn media_messages_round_trip_and_validate_paths() {
        for msg in [
            MediaMessage::Focus,
            MediaMessage::OpenFiles {
                paths: vec![
                    PathBuf::from(r"C:\Videos\film.mkv"),
                    PathBuf::from(r"\\nas\media\episode.mp4"),
                ],
                enqueue: true,
            },
            MediaMessage::TogglePlayPause,
            MediaMessage::AppearanceChanged {
                appearance: Appearance::default(),
            },
            MediaMessage::LanguageChanged {
                language: Language::PtBr,
            },
            MediaMessage::Quit,
        ] {
            let line = encode_line(&msg).unwrap();
            assert_eq!(MediaMessage::decode(line.as_bytes()).unwrap(), msg);
        }

        // Reject empty file list, blank paths, relative traversal, and device/pipe paths.
        let empty = encode_line(&MediaMessage::OpenFiles {
            paths: Vec::new(),
            enqueue: false,
        })
        .unwrap();
        assert!(MediaMessage::decode(empty.as_bytes()).is_err());

        for bad in [
            "",
            "   ",
            r"..\secret.mkv",
            r"relative.mp4",
            r"\\.\pipe\mako-dock",
            r"\\nas\pipe\stream.mkv",
            r"\\?\GLOBALROOT\Device\NamedPipe\x.mp4",
        ] {
            let line = encode_line(&MediaMessage::OpenFiles {
                paths: vec![PathBuf::from(bad)],
                enqueue: false,
            })
            .unwrap();
            assert!(
                MediaMessage::decode(line.as_bytes()).is_err(),
                "expected rejection for {bad:?}"
            );
        }
    }
}
