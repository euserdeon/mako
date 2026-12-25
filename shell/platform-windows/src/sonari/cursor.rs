//! The mouse coming back over a page that hid it (`cursor: none`: a film playing).
//!
//! The engine says when a page hides the cursor, but not when the page shows again the one it had
//! before: a player that brings the arrow back as the mouse moves would keep it hidden until
//! something with another cursor went by. So while a page hides it, and only as the mouse moves,
//! the page is asked what the thing under the mouse shows; its frames too, where players of other
//! sites are.
//!
//! A game that takes the mouse for itself (Pointer Lock) has no pointer either, and of that the
//! engine says nothing at all: a script in the page and its frames tells when one takes it, and when
//! it lets it go. The pointer is back too when who took it is gone, or has another document.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    ContentLoadingEventHandler, ExecuteScriptCompletedHandler, FrameChildFrameCreatedEventHandler, FrameContentLoadingEventHandler,
    FrameCreatedEventHandler, FrameDestroyedEventHandler, FrameWebMessageReceivedEventHandler, take_pwstr,
};
use windows_core_wv::{HSTRING, Interface, PWSTR};

const SCRIPT: &str = include_str!("cursor.js");
/// Runs in every page and frame: who takes the mouse for itself says so.
pub(super) const POINTER_SCRIPT: &str = include_str!("pointer.js");
/// A page is asked at most this often as the mouse moves.
const EVERY: Duration = Duration::from_millis(40);

/// What a page answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Said {
    /// What is under the mouse shows a cursor.
    Shown,
    /// A frame is under the mouse: the page's frames know.
    InFrame,
    /// It took the mouse for itself: there is no pointer until it lets it go.
    Taken,
    /// It let the mouse go.
    Free,
}

/// Who says it when it is the page itself; its frames have a number each, from 1.
pub(super) const PAGE_ITSELF: u32 = 0;

/// Which of a page and its frames have the mouse to themselves. It is one, or none; but as it goes
/// from one to another, what the two say may come in any order.
#[derive(Debug, Default)]
struct Takers(Vec<u32>);

impl Takers {
    fn any(&self) -> bool {
        !self.0.is_empty()
    }

    /// `by` said `said`: whether the pointer comes or goes with it.
    fn hear(&mut self, by: u32, said: Said) -> bool {
        let before = self.any();
        self.0.retain(|taker| *taker != by || !matches!(said, Said::Taken | Said::Free));
        if said == Said::Taken {
            self.0.push(by);
        }
        before != self.any()
    }
}

/// What `message`, a page's, says of the cursor, if it is about it.
pub(super) fn said(message: &str) -> Option<Said> {
    match message {
        r#"{"sonari":"cursor"}"# => Some(Said::Shown),
        r#"{"sonari":"cursor-frame"}"# => Some(Said::InFrame),
        r#"{"sonari":"pointer-taken"}"# => Some(Said::Taken),
        r#"{"sonari":"pointer-free"}"# => Some(Said::Free),
        _ => None,
    }
}

/// A page's frames, and the last number given to one.
#[derive(Default)]
struct Kept {
    frames: RefCell<Vec<ICoreWebView2Frame2>>,
    last: Cell<u32>,
}

/// One page's frames, when it was last asked, and who in it has the mouse.
#[derive(Default)]
pub(super) struct CursorAsk {
    frames: Rc<Kept>,
    asked: Option<Instant>,
    takers: Takers,
}

impl CursorAsk {
    /// Keeps the frames of `view` as they come and go; `told` hears what each says, and that the
    /// page itself has another document.
    pub(super) fn new(view: &ICoreWebView2, told: impl Fn(u32, Said) + Clone + 'static) -> Self {
        let frames = Rc::new(Kept::default());
        let tell = told.clone();
        let mut token = 0i64;
        // SAFETY: An event registration on this thread's page.
        let _ = unsafe {
            view.add_ContentLoading(
                &ContentLoadingEventHandler::create(Box::new(move |_, _| {
                    tell(PAGE_ITSELF, Said::Free);
                    Ok(())
                })),
                &mut token,
            )
        };
        if let Ok(view) = view.cast::<ICoreWebView2_4>() {
            let kept = Rc::downgrade(&frames);
            // SAFETY: An event registration on this thread's page.
            let _ = unsafe {
                view.add_FrameCreated(
                    &FrameCreatedEventHandler::create(Box::new(move |_, args| {
                        if let Some(frame) = args.and_then(|args| args.Frame().ok()) {
                            keep(&kept, &frame, &told);
                        }
                        Ok(())
                    })),
                    &mut token,
                )
            };
        }
        Self { frames, asked: None, takers: Takers::default() }
    }

    /// `by`, the page or a frame of it, said `said`: whether the pointer comes or goes with it.
    pub(super) fn hear(&mut self, by: u32, said: Said) -> bool {
        self.takers.hear(by, said)
    }

    /// Whether the page, or a frame of it, has the mouse to itself.
    pub(super) fn is_taken(&self) -> bool {
        self.takers.any()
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
        self.frames.frames.borrow().clone()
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
fn keep(frames: &Weak<Kept>, frame: &ICoreWebView2Frame, told: &(impl Fn(u32, Said) + Clone + 'static)) {
    let (Some(list), Ok(frame2)) = (frames.upgrade(), frame.cast::<ICoreWebView2Frame2>()) else {
        return;
    };
    let number = list.last.get() + 1;
    list.last.set(number);
    // It has the mouse; let go by itself, by another document in its place, or as it goes.
    let has = Rc::new(Cell::new(false));
    let let_go = {
        let (has, told) = (has.clone(), told.clone());
        move || {
            if has.replace(false) {
                told(number, Said::Free);
            }
        }
    };
    let mut token = 0i64;
    // SAFETY: Event registrations on a live frame of this thread's page.
    unsafe {
        let tell = told.clone();
        let _ = frame2.add_WebMessageReceived(
            &FrameWebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                let mut message = PWSTR::null();
                if let Some(args) = args
                    && args.WebMessageAsJson(&mut message).is_ok()
                    && let Some(said) = said(&take_pwstr(message)).filter(|said| *said != Said::InFrame)
                {
                    if said != Said::Shown {
                        has.set(said == Said::Taken);
                    }
                    tell(number, said);
                }
                Ok(())
            })),
            &mut token,
        );
        let gone = let_go.clone();
        let _ = frame2.add_ContentLoading(
            &FrameContentLoadingEventHandler::create(Box::new(move |_, _| {
                gone();
                Ok(())
            })),
            &mut token,
        );
        let kept = frames.clone();
        let _ = frame.add_Destroyed(
            &FrameDestroyedEventHandler::create(Box::new(move |gone, _| {
                let_go();
                if let (Some(list), Some(gone)) = (kept.upgrade(), gone.and_then(|g| g.cast::<ICoreWebView2Frame2>().ok())) {
                    list.frames.borrow_mut().retain(|f| *f != gone);
                }
                Ok(())
            })),
            &mut token,
        );
        if let Ok(frame7) = frame.cast::<ICoreWebView2Frame7>() {
            let kept = frames.clone();
            let told = told.clone();
            let _ = frame7.add_FrameCreated(
                &FrameChildFrameCreatedEventHandler::create(Box::new(move |_, args| {
                    if let Some(frame) = args.and_then(|args| args.Frame().ok()) {
                        keep(&kept, &frame, &told);
                    }
                    Ok(())
                })),
                &mut token,
            );
        }
    }
    list.frames.borrow_mut().push(frame2);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_cursors_own_messages_are_heard() {
        assert_eq!(said(r#"{"sonari":"cursor"}"#), Some(Said::Shown));
        assert_eq!(said(r#"{"sonari":"cursor-frame"}"#), Some(Said::InFrame));
        assert_eq!(said(r#"{"sonari":"pointer-taken"}"#), Some(Said::Taken));
        assert_eq!(said(r#"{"sonari":"pointer-free"}"#), Some(Said::Free));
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
        for (name, heard) in [("pointer-taken", Said::Taken), ("pointer-free", Said::Free)] {
            assert!(POINTER_SCRIPT.contains(&format!("{{ sonari: '{name}' }}")));
            assert_eq!(said(&format!("{{\"sonari\":\"{name}\"}}")), Some(heard));
        }
    }

    #[test]
    fn the_pointer_is_away_only_while_somebody_has_the_mouse() {
        let mut takers = Takers::default();
        assert!(!takers.any());
        assert!(takers.hear(PAGE_ITSELF, Said::Taken));
        // Said twice, it is still let go of once.
        assert!(!takers.hear(PAGE_ITSELF, Said::Taken));
        // What is under the mouse says nothing of who has it.
        assert!(!takers.hear(PAGE_ITSELF, Said::Shown) && !takers.hear(PAGE_ITSELF, Said::InFrame));
        assert!(takers.any());
        assert!(takers.hear(PAGE_ITSELF, Said::Free));
        assert!(!takers.any() && !takers.hear(PAGE_ITSELF, Said::Free));
    }

    #[test]
    fn the_mouse_goes_from_a_frame_to_another() {
        let mut takers = Takers::default();
        assert!(takers.hear(1, Said::Taken));
        // The second one's word comes before the first one's.
        assert!(!takers.hear(2, Said::Taken));
        assert!(!takers.hear(1, Said::Free));
        assert!(takers.any());
        // A frame that never had it goes.
        assert!(!takers.hear(3, Said::Free));
        assert!(takers.hear(2, Said::Free));
        assert!(!takers.any());
    }
}
