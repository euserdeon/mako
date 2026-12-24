//! Several windows on one thread, each with a state of its own, served by one loop.
//!
//! `MakoAppWindow::run_event_loop` lends one window to its loop and ends the thread's work with it.
//! Here each window is kept with its state, one can be opened or closed while the others go on, and
//! what belongs to one can be given to another between two messages.

use std::cell::RefCell;
use std::ptr::NonNull;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GWLP_USERDATA, GetMessageW, IsWindowVisible, MSG, SetWindowLongPtrW, TranslateMessage,
};

use super::{AppWindowEvent, AppWindowHandler, DynLoopContext, MakoAppWindow};

/// A window and its state, served with others by [`run_hosted`].
pub(crate) struct Hosted<H: AppWindowHandler + 'static> {
    /// Lends out the two below, one borrower at a time; `None` once they are taken back.
    ctx: Option<Box<RefCell<DynLoopContext<'static>>>>,
    window: NonNull<MakoAppWindow>,
    handler: NonNull<H>,
    hwnd: HWND,
}

impl<H: AppWindowHandler + 'static> Hosted<H> {
    /// Takes `window` and its state in. Not shown yet: see [`Hosted::open`].
    pub(crate) fn new(mut window: MakoAppWindow, handler: H) -> Self {
        window.hosted = true;
        window.leaving.set(false);
        let hwnd = window.hwnd;
        let window = NonNull::from(Box::leak(Box::new(window)));
        let handler = NonNull::from(Box::leak(Box::new(handler)));
        // SAFETY: Both were just leaked and stay until `take_back`, which lets go of `ctx` first;
        // they are only reached through it meanwhile.
        let ctx = unsafe {
            Box::new(RefCell::new(DynLoopContext {
                window: &mut *window.as_ptr(),
                handler: &mut *handler.as_ptr(),
            }))
        };
        let raw: *const RefCell<DynLoopContext<'static>> = &raw const *ctx;
        // SAFETY: What `app_wnd_proc` reads, there for as long as the window has it.
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw as isize) };
        Self { ctx: Some(ctx), window, handler, hwnd }
    }

    pub(crate) fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Does `work` with the window and its state. `None`, with nothing done, while a message of
    /// that window's is being answered.
    pub(crate) fn with<T>(&self, work: impl FnOnce(&mut MakoAppWindow, &mut H) -> T) -> Option<T> {
        let mut guard = self.ctx.as_ref()?.try_borrow_mut().ok()?;
        let DynLoopContext { window, handler } = &mut *guard;
        let handler: *mut dyn AppWindowHandler = &raw mut **handler;
        // SAFETY: The state given to `new`, an `H`, held through the borrow above and no other way.
        let handler = unsafe { &mut *handler.cast::<H>() };
        Some(work(window, handler))
    }

    /// Shows the window with its first frame drawn, or brings it to the front when it is shown.
    pub(crate) fn open(&self) {
        // SAFETY: Read-only visibility query.
        if unsafe { IsWindowVisible(self.hwnd) }.as_bool() {
            self.with(|window, _| window.focus_and_restore());
            return;
        }
        self.with(|window, handler| handler.on_event(window, AppWindowEvent::PaintRequested));
        // With nothing borrowed: showing it sends it messages it has to answer.
        MakoAppWindow::show_opening(self.hwnd);
    }

    /// Whether it asked to close.
    pub(crate) fn is_leaving(&self) -> bool {
        self.with(|window, _| window.leaving.get()).unwrap_or(false)
    }

    /// Runs what the window put off until it was free: its menus, a drag out of it.
    fn take_turn(&self) {
        let Some(task) = self.with(|window, handler| handler.take_deferred_modal(window)).flatten() else {
            return;
        };
        if let Some(then) = task() {
            self.with(|window, handler| then(window, handler));
        }
    }

    /// The window and its state back, no longer served.
    pub(crate) fn into_parts(mut self) -> (Box<MakoAppWindow>, Box<H>) {
        self.take_back().expect("taken back once")
    }

    fn take_back(&mut self) -> Option<(Box<MakoAppWindow>, Box<H>)> {
        let ctx = self.ctx.take()?;
        // SAFETY: No message finds `ctx` from here on; nothing else holds it.
        unsafe { SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0) };
        drop(ctx);
        // SAFETY: Leaked in `new`, and nothing borrows them any more.
        unsafe { Some((Box::from_raw(self.window.as_ptr()), Box::from_raw(self.handler.as_ptr()))) }
    }
}

impl<H: AppWindowHandler + 'static> Drop for Hosted<H> {
    fn drop(&mut self) {
        if let Some((window, handler)) = self.take_back() {
            // What the state draws with goes before the window it draws in.
            drop(handler);
            drop(window);
        }
    }
}

/// Serves `windows` until none is left. `between` runs after each message with no window busy: the
/// place to open one, to let one that is leaving go, or to pass things between them.
pub(crate) fn run_hosted<H: AppWindowHandler + 'static>(
    windows: &mut Vec<Hosted<H>>,
    mut between: impl FnMut(&mut Vec<Hosted<H>>),
) {
    let mut msg = MSG::default();
    // SAFETY: A blocking loop on this thread's own messages.
    while !windows.is_empty() && unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        for window in windows.iter() {
            window.take_turn();
        }
        between(windows);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_window::{AppWindowConfig, WinCursor};
    use shell_core::ScreenRect;
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SendMessageW, WM_CLOSE};

    /// Counts the wakes it got, and closes when asked.
    #[derive(Default)]
    struct Counts {
        wakes: u32,
    }

    impl AppWindowHandler for Counts {
        fn chrome_hit_test(&self, _x: f32, _y: f32) -> mako_chrome::ChromeHitTarget {
            mako_chrome::ChromeHitTarget::Client
        }

        fn cursor_shape(&self) -> WinCursor {
            WinCursor::Arrow
        }

        fn on_event(&mut self, window: &mut MakoAppWindow, event: AppWindowEvent) {
            match event {
                AppWindowEvent::WorkerWake => self.wakes += 1,
                AppWindowEvent::CloseRequested => window.request_close(),
                _ => {}
            }
        }
    }

    fn hidden() -> Hosted<Counts> {
        let config = AppWindowConfig::settings(ScreenRect::new(0, 0, 480, 320), true, false);
        Hosted::new(MakoAppWindow::create_hidden(&config).expect("a window never shown"), Counts::default())
    }

    #[test]
    fn a_window_that_closes_leaves_the_others_served() {
        let mut windows = vec![hidden(), hidden()];
        let (first, second) = (windows[0].hwnd(), windows[1].hwnd());
        let post = |hwnd, msg| {
            // SAFETY: A message to a window of this test's.
            unsafe { PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(0)) }.expect("posted");
        };
        post(first, WM_CLOSE);
        let mut wakes = Vec::new();
        run_hosted(&mut windows, |windows| {
            let before = windows.len();
            windows.retain(|w| !w.is_leaving());
            if windows.len() < before {
                match windows.first() {
                    Some(left) => {
                        assert_eq!(left.hwnd(), second);
                        left.with(|window, _| window.wake_handle().wake());
                        post(second, WM_CLOSE);
                    }
                    None => wakes.push(before),
                }
            } else if let Some(left) = windows.first() {
                wakes.push(left.with(|_, state| state.wakes as usize).unwrap_or(9));
            }
        });
        assert!(windows.is_empty());
        assert!(wakes.contains(&1), "the one left was woken after the other had gone: {wakes:?}");
    }

    #[test]
    fn a_window_answering_a_message_is_not_reached_twice() {
        let one = hidden();
        let two = hidden();
        let inner = one.with(|_, state| {
            state.wakes += 1;
            // The other one is free, this one is not.
            (one.with(|_, _| ()).is_some(), two.with(|_, state| state.wakes).is_some())
        });
        assert_eq!(inner, Some((false, true)));
        // SAFETY: A message to a window of this test's; nothing answers for it once taken back.
        let (window, state) = one.into_parts();
        assert_eq!(state.wakes, 1);
        assert_eq!(unsafe { SendMessageW(window.hwnd(), WM_CLOSE, None, None) }.0, 0);
        std::mem::forget(window);
    }
}
