//! Windows named-pipe IPC server (`\\.\pipe\mako-finder-<user>`) for the primary Finder instance.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::thread::JoinHandle;

use shell_ipc::{
    DockMessage, FinderMessage, decode_line, default_dock_pipe_name, default_pipe_name, encode_line,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, ERROR_PIPE_CONNECTED, GetLastError, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    FILE_FLAG_OVERLAPPED, FlushFileBuffers, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects,
};
use windows::core::PCWSTR;

use crate::finder_window::FinderWakeHandle;
use crate::tracker::to_wide_null;
use crate::window::DockWakeHandle;

struct OwnedHandle(HANDLE);
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Closes owned Win32 kernel handle exactly once.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// Background named-pipe server listening on `\\.\pipe\mako-finder-<user>`.
///
/// Responds to `DockMessage::Ping` with `FinderMessage::Pong` immediately and forwards
/// all other `DockMessage` commands to the Finder UI thread via `mpsc::Sender` + `FinderWakeHandle`.
pub struct FinderIpcServer {
    stop_flag: Arc<AtomicBool>,
    stop_event_raw: isize,
    thread: Option<JoinHandle<()>>,
}

impl FinderIpcServer {
    pub fn start(tx: Sender<DockMessage>, wake: FinderWakeHandle) -> Option<Self> {
        Self::start_on_pipe(default_pipe_name(), tx, wake)
    }

    pub fn start_on_pipe(
        pipe_name: String,
        tx: Sender<DockMessage>,
        wake: FinderWakeHandle,
    ) -> Option<Self> {
        // SAFETY: Creates a manual-reset event used to wake and shut down the pipe listener cleanly.
        let stop_event = unsafe { CreateEventW(None, true, false, None) }.ok()?;
        let stop_event_raw = stop_event.0 as isize;
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_flag_bg = Arc::clone(&stop_flag);

        let thread = std::thread::Builder::new()
            .name("mako-finder-ipc".to_string())
            .spawn(move || {
                let stop_h = HANDLE(stop_event_raw as *mut std::ffi::c_void);
                let _stop_guard = OwnedHandle(stop_h);
                let wide_pipe = to_wide_null(&pipe_name);

                while !stop_flag_bg.load(Ordering::Acquire) {
                    // SAFETY: `wide_pipe` is NUL-terminated UTF-16.
                    let pipe = unsafe {
                        CreateNamedPipeW(
                            PCWSTR(wide_pipe.as_ptr()),
                            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
                            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                            PIPE_UNLIMITED_INSTANCES,
                            4096,
                            4096,
                            0,
                            None,
                        )
                    };
                    if pipe.is_invalid() {
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        continue;
                    }
                    let pipe_guard = OwnedHandle(pipe);

                    let Ok(io_event) = (unsafe { CreateEventW(None, true, false, None) }) else {
                        continue;
                    };
                    let _io_guard = OwnedHandle(io_event);
                    let mut overlapped = OVERLAPPED {
                        hEvent: io_event,
                        ..Default::default()
                    };

                    // SAFETY: Overlapped `ConnectNamedPipe` waits asynchronously until a client connects.
                    let connected = match unsafe { ConnectNamedPipe(pipe, Some(&mut overlapped)) } {
                        Ok(()) => true,
                        Err(_) => {
                            let err = unsafe { GetLastError() };
                            if err == ERROR_PIPE_CONNECTED {
                                true
                            } else if err == ERROR_IO_PENDING {
                                let handles = [io_event, stop_h];
                                // SAFETY: Waits for either a client connection or clean shutdown signal.
                                let wait =
                                    unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
                                if wait == WAIT_OBJECT_0 {
                                    let mut transferred = 0u32;
                                    unsafe {
                                        GetOverlappedResult(pipe, &overlapped, &mut transferred, false)
                                            .is_ok()
                                    }
                                } else {
                                    unsafe {
                                        let _ = CancelIoEx(pipe, Some(&overlapped));
                                    }
                                    false
                                }
                            } else {
                                false
                            }
                        }
                    };

                    if stop_flag_bg.load(Ordering::Acquire) {
                        break;
                    }
                    if !connected {
                        continue;
                    }

                    if let Some(line) = read_pipe_line(pipe)
                        && let Ok(msg) = decode_line::<DockMessage>(&line)
                    {
                        match msg {
                            DockMessage::Ping => {
                                if let Ok(reply) = encode_line(&FinderMessage::Pong) {
                                    write_pipe_bytes(pipe, reply.as_bytes());
                                }
                            }
                            other => {
                                let _ = tx.send(other);
                                wake.wake();
                            }
                        }
                    }

                    // SAFETY: Disconnects client cleanly before closing this pipe instance handle.
                    unsafe {
                        let _ = FlushFileBuffers(pipe);
                        let _ = DisconnectNamedPipe(pipe);
                    }
                    drop(pipe_guard);
                }
            })
            .ok()?;

        Some(Self {
            stop_flag,
            stop_event_raw,
            thread: Some(thread),
        })
    }
}

impl Drop for FinderIpcServer {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if self.stop_event_raw != 0 {
            let stop_h = HANDLE(self.stop_event_raw as *mut std::ffi::c_void);
            // SAFETY: Signals shutdown event owned by the listener thread before joining.
            let _ = unsafe { SetEvent(stop_h) };
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

/// Background named-pipe server listening on `\\.\pipe\mako-dock-<user>` for Finder -> Dock messages.
pub struct DockIpcServer {
    stop_flag: Arc<AtomicBool>,
    stop_event_raw: isize,
    thread: Option<JoinHandle<()>>,
}

impl DockIpcServer {
    pub fn start(tx: Sender<FinderMessage>, wake: DockWakeHandle) -> Option<Self> {
        Self::start_on_pipe(default_dock_pipe_name(), tx, wake)
    }

    pub fn start_on_pipe(
        pipe_name: String,
        tx: Sender<FinderMessage>,
        wake: DockWakeHandle,
    ) -> Option<Self> {
        // SAFETY: Creates a manual-reset event used to wake and shut down the pipe listener cleanly.
        let stop_event = unsafe { CreateEventW(None, true, false, None) }.ok()?;
        let stop_event_raw = stop_event.0 as isize;
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_flag_bg = Arc::clone(&stop_flag);

        let thread = std::thread::Builder::new()
            .name("mako-dock-ipc".to_string())
            .spawn(move || {
                let stop_h = HANDLE(stop_event_raw as *mut std::ffi::c_void);
                let _stop_guard = OwnedHandle(stop_h);
                let wide_pipe = to_wide_null(&pipe_name);

                while !stop_flag_bg.load(Ordering::Acquire) {
                    // SAFETY: `wide_pipe` is NUL-terminated UTF-16.
                    let pipe = unsafe {
                        CreateNamedPipeW(
                            PCWSTR(wide_pipe.as_ptr()),
                            PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
                            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                            PIPE_UNLIMITED_INSTANCES,
                            4096,
                            4096,
                            0,
                            None,
                        )
                    };
                    if pipe.is_invalid() {
                        std::thread::sleep(std::time::Duration::from_millis(200));
                        continue;
                    }
                    let pipe_guard = OwnedHandle(pipe);

                    let Ok(io_event) = (unsafe { CreateEventW(None, true, false, None) }) else {
                        continue;
                    };
                    let _io_guard = OwnedHandle(io_event);
                    let mut overlapped = OVERLAPPED {
                        hEvent: io_event,
                        ..Default::default()
                    };

                    let connected = match unsafe { ConnectNamedPipe(pipe, Some(&mut overlapped)) } {
                        Ok(()) => true,
                        Err(_) => {
                            let err = unsafe { GetLastError() };
                            if err == ERROR_PIPE_CONNECTED {
                                true
                            } else if err == ERROR_IO_PENDING {
                                let handles = [io_event, stop_h];
                                let wait =
                                    unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
                                if wait == WAIT_OBJECT_0 {
                                    let mut transferred = 0u32;
                                    unsafe {
                                        GetOverlappedResult(pipe, &overlapped, &mut transferred, false)
                                            .is_ok()
                                    }
                                } else {
                                    unsafe {
                                        let _ = CancelIoEx(pipe, Some(&overlapped));
                                    }
                                    false
                                }
                            } else {
                                false
                            }
                        }
                    };

                    if stop_flag_bg.load(Ordering::Acquire) {
                        break;
                    }
                    if !connected {
                        continue;
                    }

                    if let Some(line) = read_pipe_line(pipe)
                        && let Ok(msg) = decode_line::<FinderMessage>(&line)
                    {
                        let _ = tx.send(msg);
                        wake.wake();
                    }

                    unsafe {
                        let _ = FlushFileBuffers(pipe);
                        let _ = DisconnectNamedPipe(pipe);
                    }
                    drop(pipe_guard);
                }
            })
            .ok()?;

        Some(Self {
            stop_flag,
            stop_event_raw,
            thread: Some(thread),
        })
    }
}

impl Drop for DockIpcServer {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        if self.stop_event_raw != 0 {
            let stop_h = HANDLE(self.stop_event_raw as *mut std::ffi::c_void);
            // SAFETY: Signals shutdown event owned by the listener thread before joining.
            let _ = unsafe { SetEvent(stop_h) };
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn read_pipe_line(pipe: HANDLE) -> Option<String> {
    let Ok(io_event) = (unsafe { CreateEventW(None, true, false, None) }) else {
        return None;
    };
    let _guard = OwnedHandle(io_event);
    let mut acc = Vec::with_capacity(256);
    let mut chunk = [0u8; 512];

    while acc.len() < 64 * 1024 {
        let mut overlapped = OVERLAPPED {
            hEvent: io_event,
            ..Default::default()
        };
        let mut read = 0u32;
        // SAFETY: Reads from valid overlapped pipe handle into stack buffer `chunk`.
        let ok = unsafe { ReadFile(pipe, Some(&mut chunk), Some(&mut read), Some(&mut overlapped)) };
        let n = match ok {
            Ok(()) => read as usize,
            Err(_) => {
                if unsafe { GetLastError() } == ERROR_IO_PENDING {
                    let mut transferred = 0u32;
                    if unsafe { GetOverlappedResult(pipe, &overlapped, &mut transferred, true) }.is_ok() {
                        transferred as usize
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            }
        };
        if n == 0 {
            break;
        }
        acc.extend_from_slice(&chunk[..n]);
        if acc.contains(&b'\n') {
            break;
        }
    }

    if acc.is_empty() {
        return None;
    }
    let end = acc.iter().position(|&b| b == b'\n').unwrap_or(acc.len());
    String::from_utf8(acc[..end].to_vec()).ok()
}

fn write_pipe_bytes(pipe: HANDLE, bytes: &[u8]) {
    let Ok(io_event) = (unsafe { CreateEventW(None, true, false, None) }) else {
        return;
    };
    let _guard = OwnedHandle(io_event);
    let mut overlapped = OVERLAPPED {
        hEvent: io_event,
        ..Default::default()
    };
    let mut written = 0u32;
    // SAFETY: Writes `bytes` to valid overlapped pipe handle.
    let res = unsafe { WriteFile(pipe, Some(bytes), Some(&mut written), Some(&mut overlapped)) };
    if res.is_err() && unsafe { GetLastError() } == ERROR_IO_PENDING {
        let mut transferred = 0u32;
        let _ = unsafe { GetOverlappedResult(pipe, &overlapped, &mut transferred, true) };
    }
}
