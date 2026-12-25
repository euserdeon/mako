//! What is new in an app while it runs: its pages' notifications, shown by Windows with the app's own
//! name and icon, and the count on its icon.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use mako_ui::canvas::Canvas;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use serde_json::Value;
use shell_core::IconBitmap;
use shell_core::sonari::web_apps::Badge;
use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2_24, ICoreWebView2Notification};
use webview2_com::NotificationReceivedEventHandler;
use windows::Data::Xml::Dom::XmlDocument;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::{ToastDismissalReason, ToastNotification, ToastNotificationManager, ToastNotifier};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconFromResourceEx, DestroyIcon, HICON, LR_DEFAULTCOLOR};
use windows::core::HSTRING;

use super::web::{Note, read, read_bool};
use super::{SonariApp, app_identity, image};
use crate::app_window::{AppWakeHandle, MakoAppWindow};
use crate::site_apps;

pub(super) const SCRIPT: &str = include_str!("app_badge.js");

/// The most of a notification that is told, as Windows shows no more.
const LONGEST: usize = 400;
/// The most of an app's at once: an old one goes for a new one.
const MOST: usize = 20;
/// The mark over the icon in Windows' taskbar.
const OVERLAY: u32 = 32;
const RED: u32 = 0xFF_FF3B30;

/// One notification of a page.
pub(super) struct Notice {
    origin: String,
    title: String,
    body: String,
    tag: String,
    silent: bool,
    /// The page hears by it that it was seen, clicked and closed.
    page: ICoreWebView2Notification,
}

/// Has a page's notifications told, in the place of the engine showing them as its own, while it is in
/// the window of an app, which `of_app` says: it may go on in a tab.
pub(super) fn hear(view: &ICoreWebView2_24, of_app: impl Fn() -> bool + 'static, tell: impl Fn(Note) + 'static) -> windows_core_wv::Result<()> {
    let mut token = 0i64;
    let handler = NotificationReceivedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args.filter(|_| of_app()) else {
            return Ok(());
        };
        // SAFETY: Reads this thread's event, and says who shows the notification.
        unsafe {
            let page = args.Notification()?;
            args.SetHandled(true)?;
            let origin = read(|out| args.SenderOrigin(out));
            let notice = Notice {
                title: read(|out| page.Title(out)),
                body: without_origin(&read(|out| page.Body(out)), &origin).to_string(),
                origin,
                tag: read(|out| page.Tag(out)),
                silent: read_bool(|out| page.IsSilent(out)),
                page,
            };
            tell(Note::Notice(Box::new(notice)));
        }
        Ok(())
    }));
    // SAFETY: A registration on this thread's page; the handler lives as long as it.
    unsafe { view.add_NotificationReceived(&handler, &mut token) }
}

/// What Windows said of a notification it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Heard {
    Clicked,
    Closed,
}

struct Shown {
    tag: String,
    page: ICoreWebView2Notification,
    toast: ToastNotification,
}

/// The notifications of an app that are there now. They go with it: nothing would answer them.
pub(super) struct Said {
    wake: AppWakeHandle,
    heard: Arc<Mutex<Vec<(u32, Heard)>>>,
    shown: HashMap<u32, Shown>,
    last: u32,
    notifier: Option<ToastNotifier>,
}

impl Said {
    pub(super) fn new(wake: AppWakeHandle) -> Self {
        Self { wake, heard: Arc::default(), shown: HashMap::new(), last: 0, notifier: None }
    }

    fn show(&mut self, app: &str, notice: Notice) -> windows::core::Result<()> {
        // One with the tag of another takes its place.
        let old = self.shown.iter().find(|(_, one)| !notice.tag.is_empty() && one.tag == notice.tag).map(|(n, _)| *n);
        let oldest = (self.shown.len() >= MOST).then(|| self.shown.keys().min().copied()).flatten();
        [old, oldest].into_iter().flatten().for_each(|n| self.take_away(n));
        let document = XmlDocument::new()?;
        document.LoadXml(&HSTRING::from(toast(&notice.title, &notice.body, notice.silent)))?;
        let toast = ToastNotification::CreateToastNotification(&document)?;
        self.last += 1;
        let n = self.last;
        // Windows tells them on a thread of its own.
        let tell = |what: Heard| {
            let (heard, wake) = (self.heard.clone(), self.wake);
            move || {
                heard.lock().unwrap_or_else(PoisonError::into_inner).push((n, what));
                wake.wake();
            }
        };
        let clicked = tell(Heard::Clicked);
        toast.Activated(&TypedEventHandler::new(move |_, _| {
            clicked();
            Ok(())
        }))?;
        let closed = tell(Heard::Closed);
        toast.Dismissed(&TypedEventHandler::new(move |_, args: windows::core::Ref<'_, windows::UI::Notifications::ToastDismissedEventArgs>| {
            // One that only left the screen waits in the notification centre.
            if args.as_ref().is_none_or(|args| args.Reason() != Ok(ToastDismissalReason::TimedOut)) {
                closed();
            }
            Ok(())
        }))?;
        let notifier = match &self.notifier {
            Some(notifier) => notifier.clone(),
            None => {
                let made = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(app_identity::own_id(app)))?;
                self.notifier.insert(made).clone()
            }
        };
        // A Sonari being tried out does not come before who uses the computer: it goes to the centre.
        toast.SetSuppressPopup(!app_identity::mark().is_empty())?;
        notifier.Show(&toast)?;
        // SAFETY: Tells this thread's page that its notification is there.
        let _ = unsafe { notice.page.ReportShown() };
        self.shown.insert(n, Shown { tag: notice.tag, page: notice.page, toast });
        Ok(())
    }

    fn take_away(&mut self, n: u32) {
        if let Some(one) = self.shown.remove(&n) {
            if let Some(notifier) = &self.notifier {
                let _ = notifier.Hide(&one.toast);
            }
            // SAFETY: Tells this thread's page that its notification is gone.
            let _ = unsafe { one.page.ReportClosed() };
        }
    }

    /// Whether one was clicked since the last time. Its page hears so.
    fn answered(&mut self) -> bool {
        let heard = std::mem::take(&mut *self.heard.lock().unwrap_or_else(PoisonError::into_inner));
        let mut clicked = false;
        for (n, what) in heard {
            let Some(one) = self.shown.get(&n) else {
                continue;
            };
            if what == Heard::Clicked {
                clicked = true;
                // SAFETY: Tells this thread's page, which does what it does then.
                let _ = unsafe { one.page.ReportClicked() };
            }
            self.take_away(n);
        }
        clicked
    }
}

impl Drop for Said {
    fn drop(&mut self) {
        let all: Vec<u32> = self.shown.keys().copied().collect();
        all.into_iter().for_each(|n| self.take_away(n));
    }
}

/// What the page wrote: the engine puts the page's address below it, for who does not say whose the
/// notification is.
fn without_origin<'a>(body: &'a str, origin: &str) -> &'a str {
    let address = origin.trim_end_matches('/');
    match body.trim_end().trim_end_matches('/').strip_suffix(address) {
        Some(before) if !address.is_empty() && (before.is_empty() || before.ends_with('\n')) => before.trim_end(),
        _ => body,
    }
}

/// What Windows is asked to show. The app's name and icon it knows already.
fn toast(title: &str, body: &str, silent: bool) -> String {
    let text = |text: &str| {
        let text: String = text.chars().take(LONGEST).collect();
        format!("<text>{}</text>", escaped(&text))
    };
    let body = if body.trim().is_empty() { String::new() } else { text(body) };
    let sound = if silent { "<audio silent=\"true\"/>" } else { "" };
    format!("<toast><visual><binding template=\"ToastGeneric\">{}{body}</binding></visual>{sound}</toast>", text(title))
}

fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' | '\t' => out.push(c),
            // XML has no room for these, written in any way.
            c if c.is_control() || matches!(c, '\u{FFFE}' | '\u{FFFF}') => {}
            c => out.push(c),
        }
    }
    out
}

/// What a page said with `setAppBadge`: `-1` is something new that is not counted.
fn badge_said(message: &Value) -> Option<Badge> {
    let count = message.get("count")?.as_i64()?;
    Some(match count {
        0 => Badge::None,
        ..0 => Badge::Dot,
        count => Badge::Count(u32::try_from(count).unwrap_or(u32::MAX)),
    })
}

/// The red mark with how much is new, `side` pixels wide.
fn mark(badge: Badge, side: u32, text: &mut TextEngine) -> IconBitmap {
    let mut pixels = vec![0u32; (side * side) as usize];
    let whole = side as f32;
    let words = badge.words();
    // One that says nothing is smaller, in the corner Windows gives it.
    let across = if words.is_empty() { whole * 0.62 } else { whole };
    let at = RectF::new(whole - across, whole - across, across, across);
    let mut canvas = Canvas::new(&mut pixels, side as usize, side as usize);
    canvas.fill_rounded_rect(at, across * 0.5, RED);
    let size = whole * [0.70, 0.60, 0.46][words.chars().count().clamp(1, 3) - 1];
    text.draw_text_centered(&mut canvas, &words, at, FontFace::Semibold, size.round(), 0xFF_FFFFFF);
    IconBitmap::new(side, side, pixels)
}

/// Puts `picture` over the app's icon in Windows' taskbar, or takes away what is there.
fn put_over(window: HWND, picture: Option<&IconBitmap>, says: &str) -> windows::core::Result<()> {
    // SAFETY: Windows copies the icon, which is this function's own and goes at its end.
    unsafe {
        let bar: ITaskbarList3 = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)?;
        bar.HrInit()?;
        let bytes = picture.and_then(image::png_of);
        let icon: Option<HICON> = bytes.and_then(|bytes| CreateIconFromResourceEx(&bytes, true, 0x0003_0000, OVERLAY as i32, OVERLAY as i32, LR_DEFAULTCOLOR).ok());
        let done = bar.SetOverlayIcon(window, icon.unwrap_or_default(), &HSTRING::from(says));
        if let Some(icon) = icon {
            let _ = DestroyIcon(icon);
        }
        done
    }
}

impl SonariApp {
    /// A page of the app has something to say.
    pub(super) fn notice_came(&mut self, notice: Notice) {
        let Some(here) = self.web_app.as_mut() else {
            return;
        };
        let app = here.app.id.clone();
        // One of another site's page, in a pop-up, says whose it is.
        let notice = if here.app.is_of_site(&notice.origin) || notice.origin.is_empty() { notice } else { Notice { body: format!("{}\n{}", notice.body, notice.origin), ..notice } };
        if let Err(error) = here.notices.show(&app, notice) {
            crate::probe_dwm_visual::capture_log(&format!("[sonari] a notification of {app} was not shown: {error}"));
        }
    }

    /// Clicked, a notification brings its app to the front.
    pub(super) fn notices_heard(&mut self) {
        if let Some(here) = self.web_app.as_mut()
            && here.notices.answered()
        {
            let app = here.app.id.clone();
            self.open_web_app(&app, None);
        }
    }

    /// A page of the app said how much is new in it (`setAppBadge`), and its title says it no more.
    pub(super) fn app_counts(&mut self, window: &MakoAppWindow, source: &str, message: &Value) {
        // The app's own window says it for those its pages opened: the Dock adds them up.
        let Some(here) = self.web_app.as_mut().filter(|here| here.app.holds(source) && !here.is_beside()) else {
            return;
        };
        let Some(badge) = badge_said(message) else {
            return;
        };
        here.said_badge = true;
        if here.app.counts && here.badge != badge {
            here.badge = badge;
            self.show_badge(window);
        }
    }

    /// Shows on the app's icon what is new in it, in Mako's Dock and in Windows' taskbar.
    pub(super) fn show_badge(&mut self, window: &MakoAppWindow) {
        let Some(here) = self.web_app.as_ref() else {
            return;
        };
        let badge = here.badge;
        site_apps::say_count(window.hwnd(), match badge {
            Badge::None => None,
            Badge::Dot => Some(0),
            Badge::Count(count) => Some(count),
        });
        let picture = (badge != Badge::None).then(|| mark(badge, OVERLAY, &mut self.scene.text));
        // A PC without Windows' taskbar, or one that has no button for the window yet, has nowhere
        // to show it: it is said again when the window comes to the front.
        let _ = put_over(window.hwnd(), picture.as_ref(), &badge.words());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_cannot_write_the_notification_itself() {
        let told = toast("<b>Ana & \"Bia\"", "a\u{0}b</text><image/>\nc", false);
        assert_eq!(
            told,
            "<toast><visual><binding template=\"ToastGeneric\"><text>&lt;b&gt;Ana &amp; &quot;Bia&quot;</text><text>ab&lt;/text&gt;&lt;image/&gt;\nc</text></binding></visual></toast>"
        );
        assert!(toast("a", " ", true).ends_with("<text>a</text></binding></visual><audio silent=\"true\"/></toast>"));
        assert!(toast(&"\u{1F600}".repeat(5000), "", false).chars().count() < LONGEST + 200);
        let document = XmlDocument::new().unwrap();
        document.LoadXml(&HSTRING::from(told)).expect("Windows reads it");
    }

    #[test]
    fn the_address_the_engine_adds_is_not_said() {
        let origin = "https://chat.example/";
        assert_eq!(without_origin("Hi\nhow are you?\nhttps://chat.example/", origin), "Hi\nhow are you?");
        assert_eq!(without_origin("https://chat.example", origin), "");
        assert_eq!(without_origin("See https://chat.example/", origin), "See https://chat.example/", "that is what it says");
        assert_eq!(without_origin("Hi", ""), "Hi");
    }

    #[test]
    fn what_a_page_says_is_counted() {
        let of = |count: Value| badge_said(&serde_json::json!({ "sonari": "badge", "count": count }));
        assert_eq!(of(0.into()), Some(Badge::None));
        assert_eq!(of((-1).into()), Some(Badge::Dot));
        assert_eq!(of(3.into()), Some(Badge::Count(3)));
        assert_eq!(of(9_007_199_254_740_991_i64.into()), Some(Badge::Count(u32::MAX)));
        assert_eq!(of("3".into()), None);
        assert_eq!(badge_said(&Value::Null), None);
    }
}
