//! The thread the windows of one strip live on. They belong to the app's window, so that Windows
//! keeps them over it whatever comes forward: no frame has the app without them.
//!
//! Windows ties the input of their thread to that of the app's as each is made, which is undone at
//! once (`surface::part_input`). It still sends them what it sends to the app's window, and one that
//! does not answer would hold the app up. So this thread does nothing but answer: all that takes
//! time is done elsewhere, and each app has one to itself.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Threading::{
    GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_NULL,
    WM_QUIT,
};

use super::surface::Sink;

/// How long something asked of it is waited for. It has nothing else to do; but making a window that
/// belongs to one that hangs may take as long as that does.
const ANSWER: Duration = Duration::from_millis(700);

type Work = Box<dyn FnOnce() + Send>;

pub(super) struct Home {
    thread: u32,
    work: Sender<Work>,
}

impl Home {
    /// `sink` gets what happens to its windows.
    pub fn start(sink: Sink) -> Option<Self> {
        let (work, asked) = channel::<Work>();
        let (ready, thread) = channel();
        std::thread::Builder::new()
            .name("mako-title-home".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                sink.use_here();
                let mut msg = MSG::default();
                // SAFETY: Makes the queue of this thread, which the others post to, and has it run
                // as soon as there is something in it.
                unsafe {
                    let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
                    let _ = ready.send(GetCurrentThreadId());
                }
                live(&asked);
            })
            .ok()?;
        let thread = thread.recv_timeout(ANSWER).ok()?;
        Some(Self { thread, work })
    }

    /// Has `what` done there, and goes on.
    pub fn tell(&self, what: impl FnOnce() + Send + 'static) {
        if self.work.send(Box::new(what)).is_ok() {
            self.post(WM_NULL);
        }
    }

    /// Has `what` done there and waits for what it comes to. `None` when that takes too long.
    pub fn ask<T: Send + 'static>(&self, what: impl FnOnce() -> T + Send + 'static) -> Option<T> {
        let (answer, answered) = channel();
        self.tell(move || {
            let _ = answer.send(what());
        });
        let answer = answered.recv_timeout(ANSWER).ok();
        if answer.is_none() {
            crate::probe_dwm_visual::capture_log(&format!(
                "title strips: what was asked of a window's thread took over {} ms",
                ANSWER.as_millis()
            ));
        }
        answer
    }

    fn post(&self, message: u32) {
        // SAFETY: A message to our own thread, with nothing in it.
        let _ = unsafe { PostThreadMessageW(self.thread, message, WPARAM(0), LPARAM(0)) };
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        // What was asked before is still done. Windows left on it go with the thread.
        self.post(WM_QUIT);
    }
}

fn live(asked: &Receiver<Work>) {
    let mut msg = MSG::default();
    // SAFETY: The usual loop, on windows made by this thread.
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        // SAFETY: As above.
        unsafe { DispatchMessageW(&msg) };
        for work in asked.try_iter() {
            work();
        }
    }
    for work in asked.try_iter() {
        work();
    }
}
