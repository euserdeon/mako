#![forbid(unsafe_code)]
//! Minimal Dock <-> Finder <-> Settings <-> Calendar IPC contract and newline-delimited JSON
//! transport over per-user Windows named pipes
//! (`\\.\pipe\mako-{finder,dock,settings,calendar}-<user>`).
//!
//! What tools may ask of the Dock goes over another, with rules of its own ([`control`]).

use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use shell_core::activity::ActivityTab;
use shell_core::calendar::{Date, DateTime, ItemId, Section, TimeOfDay};
use shell_core::{Appearance, DesktopPreferences, Language, ScreenRect, SettingsPage};
use thiserror::Error;

pub mod control;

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

/// Sends a single `DockMessage` to a listening Finder named pipe.
///
/// For `DockMessage::Ping`, waits for and returns the `FinderMessage::Pong` reply.
pub fn send_dock_message(
    pipe_path: &str,
    msg: &DockMessage,
) -> Result<Option<FinderMessage>, IpcError> {
    let payload = encode_line(msg)?;
    let mut stream = OpenOptions::new()
        .read(true)
        .write(true)
        .open(pipe_path)
        .map_err(|source| IpcError::Io {
            pipe: pipe_path.to_string(),
            source,
        })?;
    stream
        .write_all(payload.as_bytes())
        .and_then(|()| stream.flush())
        .map_err(|source| IpcError::Io {
            pipe: pipe_path.to_string(),
            source,
        })?;

    if matches!(msg, DockMessage::Ping) {
        let mut reader = BufReader::new(stream);
        let mut reply = String::new();
        let bytes = reader.read_line(&mut reply).map_err(|source| IpcError::Io {
            pipe: pipe_path.to_string(),
            source,
        })?;
        if bytes == 0 {
            return Err(IpcError::EmptyReply);
        }
        return Ok(Some(decode_line(&reply)?));
    }

    Ok(None)
}

/// Sends a single `FinderMessage` to a listening Dock named pipe (`\\.\pipe\mako-dock-<user>`).
pub fn send_finder_message(pipe_path: &str, msg: &FinderMessage) -> Result<(), IpcError> {
    send_line(pipe_path, msg)
}

/// Sends a single `SettingsMessage` to a listening Settings named pipe.
pub fn send_settings_message(pipe_path: &str, msg: &SettingsMessage) -> Result<(), IpcError> {
    send_line(pipe_path, msg)
}

/// Sends a single `CalendarMessage` to a listening Calendar named pipe.
pub fn send_calendar_message(pipe_path: &str, msg: &CalendarMessage) -> Result<(), IpcError> {
    send_line(pipe_path, msg)
}

/// Sends a single `NotesMessage` to a listening Mako Notes named pipe.
pub fn send_notes_message(pipe_path: &str, msg: &NotesMessage) -> Result<(), IpcError> {
    send_line(pipe_path, msg)
}

/// Sends a single `ActivityMessage` to a listening Activity Monitor named pipe.
pub fn send_activity_message(pipe_path: &str, msg: &ActivityMessage) -> Result<(), IpcError> {
    send_line(pipe_path, msg)
}

/// Sends a single `DesktopMessage` to a listening desktop named pipe.
pub fn send_desktop_message(pipe_path: &str, msg: &DesktopMessage) -> Result<(), IpcError> {
    send_line(pipe_path, msg)
}

/// Writes one newline-delimited JSON message to a listening pipe.
fn send_line<T: Serialize>(pipe_path: &str, msg: &T) -> Result<(), IpcError> {
    let payload = encode_line(msg)?;
    let mut stream = OpenOptions::new()
        .read(true)
        .write(true)
        .open(pipe_path)
        .map_err(|source| IpcError::Io {
            pipe: pipe_path.to_string(),
            source,
        })?;
    stream
        .write_all(payload.as_bytes())
        .and_then(|()| stream.flush())
        .map_err(|source| IpcError::Io {
            pipe: pipe_path.to_string(),
            source,
        })
}

/// Sends a one-way `SpaceMessage` to `mako-space.exe`.
pub fn send_space_message(pipe_path: &str, msg: &SpaceMessage) -> Result<(), IpcError> {
    let payload = encode_line(msg)?;
    let mut stream = OpenOptions::new()
        .read(true)
        .write(true)
        .open(pipe_path)
        .map_err(|source| IpcError::Io {
            pipe: pipe_path.to_string(),
            source,
        })?;
    stream
        .write_all(payload.as_bytes())
        .and_then(|()| stream.flush())
        .map_err(|source| IpcError::Io {
            pipe: pipe_path.to_string(),
            source,
        })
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
        assert_eq!(pipe_name_for_user(""), r"\\.\pipe\mako-finder-default");
        assert_eq!(dock_pipe_name_for_user(""), r"\\.\pipe\mako-dock-default");
    }
}
