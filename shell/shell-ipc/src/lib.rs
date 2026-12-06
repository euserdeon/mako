#![forbid(unsafe_code)]
//! Minimal Dock <-> Finder IPC contract and newline-delimited JSON transport over
//! Windows named pipes (`\\.\pipe\mako-finder-<user>`).

use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use shell_core::ScreenRect;
use thiserror::Error;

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

/// Messages sent from the Dock (or secondary Finder instances) to the primary Finder process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DockMessage {
    OpenAt { path: PathBuf },
    ThemeChanged { mode: IpcThemeMode },
    FocusWindow,
    Ping,
}

/// Messages sent from the Finder process back to the Dock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FinderMessage {
    WindowStateChanged {
        hwnd: u64,
        focused: bool,
        rect: ScreenRect,
    },
    ThemeChanged {
        mode: IpcThemeMode,
    },
    Pong,
}

/// Control commands sent from Mako Shell / Settings to the optional `mako-decorator.exe` host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DecoratorCommand {
    ReloadConfig,
    SetTheme { mode: IpcThemeMode },
    DetachAll,
    ClearQuarantine,
    GetStatus,
    Shutdown,
}

/// Replies returned by `mako-decorator.exe` over `\\.\pipe\mako-decorator-<user>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DecoratorReply {
    Status {
        enabled: bool,
        attached_count: usize,
        quarantined_count: usize,
    },
    Ack,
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

/// Builds the per-user Windows named pipe path `\\.\pipe\mako-decorator-<user>`.
pub fn decorator_pipe_name_for_user(username: &str) -> String {
    let suffix = sanitize_username(username);
    format!(r"\\.\pipe\mako-decorator-{suffix}")
}

/// Returns `\\.\pipe\mako-finder-<current_user>` using `USERNAME` / `USER` env vars.
pub fn default_pipe_name() -> String {
    let user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "default".to_string());
    pipe_name_for_user(&user)
}

/// Returns `\\.\pipe\mako-dock-<current_user>` using `USERNAME` / `USER` env vars.
pub fn default_dock_pipe_name() -> String {
    let user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "default".to_string());
    dock_pipe_name_for_user(&user)
}

/// Returns `\\.\pipe\mako-decorator-<current_user>` using `USERNAME` / `USER` env vars.
pub fn default_decorator_pipe_name() -> String {
    let user = std::env::var("USERNAME")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "default".to_string());
    decorator_pipe_name_for_user(&user)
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

/// Sends a `DecoratorCommand` to `mako-decorator.exe` and reads its synchronous `DecoratorReply`.
pub fn send_decorator_command(
    pipe_path: &str,
    cmd: &DecoratorCommand,
) -> Result<DecoratorReply, IpcError> {
    let payload = encode_line(cmd)?;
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

    let mut reader = BufReader::new(stream);
    let mut reply = String::new();
    let bytes = reader.read_line(&mut reply).map_err(|source| IpcError::Io {
        pipe: pipe_path.to_string(),
        source,
    })?;
    if bytes == 0 {
        return Err(IpcError::EmptyReply);
    }
    decode_line(&reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dock_messages_round_trip_json() {
        let cases = [
            DockMessage::OpenAt {
                path: PathBuf::from(r"C:\Users\Daniel\Downloads"),
            },
            DockMessage::ThemeChanged {
                mode: IpcThemeMode::Dark,
            },
            DockMessage::ThemeChanged {
                mode: IpcThemeMode::Light,
            },
            DockMessage::FocusWindow,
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
        assert_eq!(
            decorator_pipe_name_for_user("Daniel Silva"),
            r"\\.\pipe\mako-decorator-daniel_silva"
        );
    }

    #[test]
    fn decorator_ipc_messages_round_trip_json() {
        let cmds = [
            DecoratorCommand::ReloadConfig,
            DecoratorCommand::SetTheme {
                mode: IpcThemeMode::Dark,
            },
            DecoratorCommand::DetachAll,
            DecoratorCommand::ClearQuarantine,
            DecoratorCommand::GetStatus,
            DecoratorCommand::Shutdown,
        ];
        for cmd in cmds {
            let line = encode_line(&cmd).expect("serialize DecoratorCommand");
            let parsed: DecoratorCommand = decode_line(&line).expect("deserialize DecoratorCommand");
            assert_eq!(parsed, cmd);
        }
        let replies = [
            DecoratorReply::Ack,
            DecoratorReply::Status {
                enabled: true,
                attached_count: 3,
                quarantined_count: 1,
            },
        ];
        for r in replies {
            let line = encode_line(&r).expect("serialize DecoratorReply");
            let parsed: DecoratorReply = decode_line(&line).expect("deserialize DecoratorReply");
            assert_eq!(parsed, r);
        }
    }
}
