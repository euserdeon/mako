//! The mouse coming back over a page that hid it (`cursor: none`: a film playing).
//!
//! The engine says when a page hides the cursor, but not when the page shows again the one it had
//! before: a player that brings the arrow back as the mouse moves would keep it hidden until
//! something with another cursor went by. So while a page hides it, and only as the mouse moves,
//! the page is asked what the thing under the mouse shows; its frames too, where players of other
//! sites are.

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    ExecuteScriptCompletedHandler, FrameChildFrameCreatedEventHandler, FrameCreatedEventHandler,
    FrameDestroyedEventHandler, FrameWebMessageReceivedEventHandler, take_pwstr,
};
use windows_core_wv::{HSTRING, Interface, PWSTR};

const SCRIPT: &str = include_str!("cursor.js");
/// A page is asked at most this often as the mouse moves.
const EVERY: Duration = Duration::from_millis(40);

/// What a page answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Said {
    /// What is under the mouse shows a cursor.
    Shown,
    /// A frame is under the mouse: the page's frames know.
    InFrame,
}

/// What `message`, a page's, says of the cursor, if it is about it.
pub(super) fn said(message: &str) -> Option<Said> {
    match message {
        r#"{"sonari":"cursor"}"# => Some(Said::Shown),
        r#"{"sonari":"cursor-frame"}"# => Some(Said::InFrame),
        _ => None,
    }
}

type Kept = RefCell<Vec<ICoreWebView2Frame2>>;

/// One page's frames, and when it was last asked.
#[derive(Default)]
pub(super) struct CursorAsk {
    frames: Rc<Kept>,
    asked: Option<Instant>,
}

impl CursorAsk {
    /// Keeps the frames of `view` as they come and go; `shown` is called when one says it shows a
    /// cursor.
    pub(super) fn new(view: &ICoreWebView2, shown: impl Fn() + Clone + 'static) -> Self {
        let frames = Rc::new(Kept::default());
        if let Ok(view) = view.cast::<ICoreWebView2_4>() {
            let kept = Rc::downgrade(&frames);
            let mut token = 0i64;
            // SAFETY: An event registration on this thread's page.
            let _ = unsafe {
                view.add_FrameCreated(
                    &FrameCreatedEventHandler::create(Box::new(move |_, args| {
                        if let Some(frame) = args.and_then(|args| args.Frame().ok()) {
                            keep(&kept, &frame, &shown);
                        }
                        Ok(())
                    })),
                    &mut token,
                )
            };
        }
        Self { frames, asked: None }
    }

    /// Asks `view` what the thing under the mouse shows, unless it was asked just now.
    pub(super) fn ask(&mut self, view: &ICoreWebView2, now: Instant) {
        if !due(self.asked, now) {
            return;
        }
        self.asked = Some(now);
        // SAFETY: Runs a script on this thread's page.
        let _ = unsafe { view.ExecuteScript(&HSTRING::from(SCRIPT), &ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(())))) };
    }

    /// The page's frames there are now, those inside others too.
    pub(super) fn frames(&self) -> Vec<ICoreWebView2Frame2> {
        self.frames.borrow().clone()
    }

    /// Asks the page's frames the same.
    pub(super) fn ask_frames(&self) {
        let script = HSTRING::from(SCRIPT);
        // Copied out: a call may bring in an event that changes the list.
        for frame in self.frames() {
            // SAFETY: Runs a script in a live frame of this thread's page.
            let _ = unsafe { frame.ExecuteScript(&script, &ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(())))) };
        }
    }
}

/// Whether a page last asked at `asked` may be asked again.
fn due(asked: Option<Instant>, now: Instant) -> bool {
    asked.is_none_or(|at| now.saturating_duration_since(at) >= EVERY)
}

/// Keeps `frame` until it is gone, and the frames inside it.
fn keep(frames: &Weak<Kept>, frame: &ICoreWebView2Frame, shown: &(impl Fn() + Clone + 'static)) {
    let (Some(list), Ok(frame2)) = (frames.upgrade(), frame.cast::<ICoreWebView2Frame2>()) else {
        return;
    };
    let mut token = 0i64;
    // SAFETY: Event registrations on a live frame of this thread's page.
    unsafe {
        let told = shown.clone();
        let _ = frame2.add_WebMessageReceived(
            &FrameWebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                let mut message = PWSTR::null();
                if let Some(args) = args
                    && args.WebMessageAsJson(&mut message).is_ok()
                    && said(&take_pwstr(message)) == Some(Said::Shown)
                {
                    told();
                }
                Ok(())
            })),
            &mut token,
        );
        let kept = frames.clone();
        let _ = frame.add_Destroyed(
            &FrameDestroyedEventHandler::create(Box::new(move |gone, _| {
                if let (Some(list), Some(gone)) = (kept.upgrade(), gone.and_then(|g| g.cast::<ICoreWebView2Frame2>().ok())) {
                    list.borrow_mut().retain(|f| *f != gone);
                }
                Ok(())
            })),
            &mut token,
        );
        if let Ok(frame7) = frame.cast::<ICoreWebView2Frame7>() {
            let kept = frames.clone();
            let shown = shown.clone();
            let _ = frame7.add_FrameCreated(
                &FrameChildFrameCreatedEventHandler::create(Box::new(move |_, args| {
                    if let Some(frame) = args.and_then(|args| args.Frame().ok()) {
                        keep(&kept, &frame, &shown);
                    }
                    Ok(())
                })),
                &mut token,
            );
        }
    }
    list.borrow_mut().push(frame2);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_cursors_own_messages_are_heard() {
        assert_eq!(said(r#"{"sonari":"cursor"}"#), Some(Said::Shown));
        assert_eq!(said(r#"{"sonari":"cursor-frame"}"#), Some(Said::InFrame));
        assert_eq!(said(r#"{"sonari":"sel"}"#), None);
        assert_eq!(said(r#""cursor""#), None);
    }

    #[test]
    fn a_page_is_not_asked_at_every_move() {
        let now = Instant::now();
        assert!(due(None, now));
        assert!(!due(Some(now), now + Duration::from_millis(8)));
        assert!(due(Some(now), now + EVERY));
        // A clock read a little before the last one.
        assert!(!due(Some(now + Duration::from_millis(1)), now));
    }

    #[test]
    fn the_script_says_only_what_is_heard() {
        for (name, heard) in [("cursor-frame", Said::InFrame), ("cursor", Said::Shown)] {
            assert!(SCRIPT.contains(&format!("{{ sonari: '{name}' }}")));
            assert_eq!(said(&format!("{{\"sonari\":\"{name}\"}}")), Some(heard));
        }
    }
}
