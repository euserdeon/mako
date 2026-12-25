//! Sonari's pages: Microsoft Edge WebView2, the engine Windows itself keeps up to date.
//!
//! Each tab is one WebView2 controller. In a window with the compositor backdrop a page renders
//! into a visual of the window's own (visual hosting): it sits above the drawn chrome, inside the
//! window's squircle, and Sonari hands it its mouse. Without one, the page is a child window.
//!
//! With visual hosting the engine still keeps a top-level window of its own where the page is.
//! It has no owner, so Windows shows it on every desktop: while the window is on a desktop not
//! in front, its pages are hidden as when it is minimized, or that window would stay over the
//! desktop in front and take its clicks.
//!
//! WebView2 calls back on this thread from inside the message loop. The callbacks only queue a
//! [`Note`] and wake the window: the app reads them when it is not borrowed.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, BasicAuthenticationRequestedEventHandler,
    BytesReceivedChangedEventHandler, ContextMenuRequestedEventHandler, ScriptDialogOpeningEventHandler,
    StatusBarTextChangedEventHandler, DOMContentLoadedEventHandler, WebMessageReceivedEventHandler,
    FindActiveMatchIndexChangedEventHandler, FindMatchCountChangedEventHandler,
    CapturePreviewCompletedHandler, DownloadStartingEventHandler, StateChangedEventHandler,
    ContainsFullScreenElementChangedEventHandler, FaviconChangedEventHandler,
    GetFaviconCompletedHandler, IsDocumentPlayingAudioChangedEventHandler,
    IsDefaultDownloadDialogOpenChangedEventHandler, LaunchingExternalUriSchemeEventHandler,
    PermissionRequestedEventHandler, ProcessFailedEventHandler,
    ZoomFactorChangedEventHandler,
    CoreWebView2EnvironmentOptions, CreateCoreWebView2CompositionControllerCompletedHandler,
    BrowserExtensionEnableCompletedHandler, BrowserExtensionRemoveCompletedHandler,
    ProfileAddBrowserExtensionCompletedHandler, ProfileGetBrowserExtensionsCompletedHandler,
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    CursorChangedEventHandler, DocumentTitleChangedEventHandler, FocusChangedEventHandler,
    HistoryChangedEventHandler, NavigationCompletedEventHandler, NavigationStartingEventHandler,
    NewWindowRequestedEventHandler, SourceChangedEventHandler, WindowCloseRequestedEventHandler,
    take_pwstr,
};
use shell_core::IconBitmap;
use shell_core::sonari::downloads::Stopped;
use shell_core::sonari::extensions::base64;
use shell_core::sonari::reader::ReaderFont;
use shell_core::sonari::settings::{
    AutoPlay, MemorySaver, Permission, PermissionKind, PopUps, SonariSettings, ThemeChoice,
    ThirdPartyCookies, TrackingLevel, site_key,
};
use shell_core::sonari::web_apps::{Going, WebApp, leaves};
use shell_ports::FontFaceSlot;
use windows::UI::Composition::ContainerVisual;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_NONE};
use windows_core_wv::{BOOL, HSTRING, Interface, PCWSTR, PWSTR};
use windows_wv::Win32::Foundation::{HWND as WvHwnd, POINT as WvPoint, RECT as WvRect};

use self::files::Place;
pub(super) use self::files::Again;
pub(super) use self::translate::Told;
use super::cloak::CloakWatch;
use super::inspector::{self, Inspector, page_of, tab_of};
use super::cursor::{self, CursorAsk, Said};
use super::dialog::{Answer, Ask, AskKind};
use super::engine_wait::Refusals;
use super::block_lists;
use super::guard::{self, Blocked, Guard, Heard, Instead, MAY_BE_A_FILE, Ready, Upset, Wanted};
use super::page_looks::{self, Born, Given, Giver, Shared};
use super::offline;
use super::page_rules::{self, Rules};
use super::page_style;
use super::image;
use super::media;
use super::media_menu::Subject;
use super::prefs::Waiting;
use super::picture::{self, Picture, Want};
use super::site_data::{self, SiteAsk};
use super::tab_weight;
use super::work;
use crate::app_window::{AppWakeHandle, WinModifiers};
use crate::finder_fonts::Win32FontSource;
use crate::window_drop::{Phase, Step};

/// What a page says its colour is: its `theme-color`, else what is behind its top.
const TINT_SCRIPT: &str = "(() => { const m = document.querySelector('meta[name=\"theme-color\"]'); \
    if (m && m.content) return m.content; \
    const top = document.elementFromPoint(innerWidth / 2, 2); \
    let e = top; while (e) { const c = getComputedStyle(e).backgroundColor; \
    if (c && !c.startsWith('rgba(0, 0, 0, 0)') && c !== 'transparent') return c; e = e.parentElement; } \
    return getComputedStyle(document.body).backgroundColor; })()";

/// A favicon's largest side, in pixels.
pub(super) const ICON_MOST: u32 = 64;
/// A tab preview's largest side, in pixels.
const PREVIEW_MOST: u32 = 480;

/// What the pages said, waiting for the app.
pub(super) enum Note {
    /// The engine started, or is not there (`false`): no runtime, or it failed.
    Engine(bool),
    /// A page could not be made.
    Failed { id: u64 },
    Starting { id: u64 },
    /// The page finished loading, or failed to (`ok` false, with the engine's error status, and the
    /// server's answer in `http`, 0 when there was none).
    Finished { id: u64, ok: bool, status: i32, http: i32 },
    /// An `http://` address was held back to be tried over HTTPS first (Always use secure
    /// connections).
    Upgrade { id: u64, http: String, https: String },
    Source { id: u64, url: String },
    Title { id: u64, title: String },
    History { id: u64, back: bool, forward: bool },
    /// The page opens another (a link to a new window, `window.open`): it wants a tab.
    Popup(Popup),
    /// The page closed itself (`window.close`).
    CloseAsked { id: u64 },
    /// The page took the keyboard.
    Focused { id: u64 },
    FullScreen { id: u64, on: bool },
    /// A key the app claimed while the page had the keyboard.
    Key { vk: u16, mods: WinModifiers },
    /// The page asks for another mouse cursor.
    Cursor,
    /// Page `id`, or a frame of it (`by`), says something of the mouse's pointer.
    CursorSaid { id: u64, by: u32, said: Said },
    Favicon { id: u64, icon: Option<IconBitmap> },
    Audio { id: u64, playing: bool },
    /// Page `id`, asked ([`Web::ask_work`]), is in a call, records or shares the screen, or not.
    Works { id: u64, works: bool },
    /// The page's zoom changed (Ctrl and the wheel, Ctrl and +).
    Zoom { id: u64, zoom: f64 },
    /// A picture of the page, for the tab overview.
    Preview { id: u64, image: Option<IconBitmap> },
    /// What the page of each tab takes of the memory, in bytes.
    Weighed(Vec<(u64, u64)>),
    /// A pop-up window the page asked for was blocked.
    PopupBlocked,
    /// An address for a new tab, which comes forward with `front`.
    Beside { url: String, front: bool },
    /// The page of an app was about to go to `url`, which is not the app's.
    Leaves { url: String },
    /// A link went to `url`, which is app `app`'s.
    ToApp { app: String, url: String },
    /// The page of an app has something to say with a notification.
    Notice(Box<super::app_notices::Notice>),
    /// The Chrome Web Store's page called one of the functions Sonari gives it (as JSON).
    Store { id: u64, message: String },
    /// AutoFill's or sign-in's script in page `id` (at `source`) said something (as JSON).
    Page { id: u64, source: String, message: String },
    /// A file at `url` is about to come, from page `id` while it showed `page`: it waits, as question
    /// `request`, to be let.
    Coming { id: u64, request: u64, page: String, url: String },
    /// The page asked for `kind` (whatever the answer).
    PermissionSeen { id: u64, kind: PermissionKind },
    /// Site `id`'s cookies were counted.
    SiteCookies { id: u64, count: usize },
    /// Site `id`'s cookies and data were cleared.
    SiteCleared { id: u64 },
    /// What `site` keeps on this PC was counted, or cleared (see `site_data.rs`).
    SiteKeeps { site: String, cookies: usize, bytes: u64 },
    SiteEmptied { site: String },
    /// Every site that keeps cookies here, and how many.
    EverySite(Vec<(String, usize)>),
    /// The search found `count` matches of its term, `active` the one in front.
    FindCount { id: u64, count: i32, active: i32 },
    /// The extensions the engine has, after asking or changing them.
    Extensions(Vec<ExtensionInfo>),
    /// An extension was added from `folder`, under the engine's `id`.
    ExtensionAdded { id: String, folder: PathBuf },
    /// The engine would not add an extension.
    ExtensionFailed,
    /// The copy of an article that was asked for is made, or could not be.
    Copied,
    /// Where the link under the mouse goes (empty when there is none), for the status bar.
    Status { id: u64, text: String },
    /// The page asks something (a permission, alert, sign-in) and waits for the answer.
    Ask(Ask),
    /// The floating popup's page is this big.
    OverlaySize { width: i32, height: i32 },
    /// The tabs the popup's extension sees (DevTools' answer): which of them the page is.
    OverlayTabs(String),
    /// The extension told of click `number` was listening, or was not.
    ClickHeard { number: u32, heard: bool },
    /// The extension with this id has no popup and listens for no clicks.
    ExtensionDeaf(String),
    /// What the Web Inspector of page `id` says, and what the window it is in says.
    InspectorSaid { id: u64, message: String },
    InspectorTold { id: u64, told: inspector::apart::Told },
    InspectorFocused { id: u64 },
    /// Its own page ended.
    InspectorGone { id: u64 },
    /// What the Web Inspector of page `id` asks of the window.
    Inspector { id: u64, ask: inspector::Ask },
    /// The floating popup closed itself.
    OverlayClosed,
    /// The page was right-clicked: its menu, waiting for the choice.
    ContextMenu { request: u64, tab: u64, items: Vec<PageMenuItem>, target: Box<MenuTarget> },
    /// A picture asked of a page (`source` there), or none when it could not be read.
    Picture { id: u64, source: String, want: Want, picture: Option<Picture> },
    /// What app `id` kept is gone: all of it, or only what `site` had in a profile it shares.
    AppEmptied { id: String, site: Option<String> },
    /// What page `id` says of the app it would be: its head, and DevTools' word on its manifest.
    Offer { id: u64, head: String, manifest: String },
    /// The icon asked for of page `id`, or none when it could not be got.
    OfferIcon { id: u64, url: String, bytes: Option<Vec<u8>> },
    /// What film or sound page `id` has where question `ask` was about; the last word on it when
    /// `last` (see `media.rs`).
    Media { id: u64, ask: u64, found: Option<media::Found>, last: bool },
    /// What was chosen for a film or sound was done or refused, and the picture it was asked for.
    MediaDone { id: u64, act: media::Act, done: bool, picture: String },
    /// The person sent a film back from its window to its tab.
    MediaBack { id: u64 },
    /// A film's picture is about to come from page `id` as the file at `url`.
    MediaKept { id: u64, url: String },
    /// The page wants to open an app with a link (`roblox-player:…`): `origin` the site asking.
    /// The engine's own dialog is not shown; Sonari asks, and opens it.
    OpenApp { id: u64, uri: String, origin: String },
    /// The page's process ended; `engine` when the engine's own (the browser process) did, which
    /// takes every page with it.
    Crashed { id: u64, engine: bool },
    /// The page's own colour (its `theme-color`, else its background), for the toolbar.
    Tint { id: u64, color: Option<u32> },
    /// Another page took page `id`'s place: nothing of the last one's is on it. `failed`: it is the
    /// engine's own, to say that the one asked for did not come.
    Began { id: u64, failed: bool },
    /// The engine's page for what failed in `id` is no error Sonari has a page for, but a warning.
    Warns { id: u64 },
    /// The page asked for something of a tracker or for an ad, and it was stopped.
    Blocked { id: u64, what: Blocked },
    /// The page is built, its pictures and the rest may still be coming.
    Built { id: u64 },
    /// Whether the page can be read in the Reader, and whether it is now.
    Reader { id: u64, can: bool, open: bool },
    /// What the page says about being translated.
    Translation { id: u64, told: Told },
    /// The engine keeps out what it was asked to, or does not (`on` false).
    Guarding { on: bool, wanted: Wanted },
    /// A file started coming; Sonari's list shows it instead of the engine's.
    DownloadStarted {
        key: u64,
        /// The page it came from.
        page: u64,
        url: String,
        path: String,
        total: Option<u64>,
    },
    DownloadProgress { key: u64, received: u64 },
    DownloadState { key: u64, state: DownloadEnd },
    /// Its name was taken by the time it was in: it is at `path`.
    DownloadMoved { key: u64, path: String },
    /// Its site gives it in parts no longer: it is to be asked for again.
    DownloadElsewhere { key: u64 },
    /// Where to put the file `page` was about to give was asked, and the question dismissed.
    DownloadRefused { page: u64 },
    EnvironmentMade(Option<ICoreWebView2Environment>),
    PageMade {
        id: u64,
        controller: Option<ICoreWebView2Controller>,
        composition: Option<ICoreWebView2CompositionController>,
    },
}

/// How a download changed state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DownloadEnd {
    Completed,
    /// It stopped by itself; `live` when the engine can go on from where it is.
    Interrupted { why: Stopped, live: bool },
    Paused,
    Canceled,
    Resumed,
    /// Sonari brings it in parts, and what comes is kept for another day; or it does not any more.
    Kept(bool),
}

/// Closes a page nobody sees.
type Closing = Box<dyn FnOnce()>;

/// A page's request for a new one, held open until its tab's page exists.
pub(super) struct Popup {
    /// The tab whose page asks.
    pub(super) tab: u64,
    pub(super) url: String,
    /// Asked for by a click (a link to a new window), not by a script on its own.
    pub(super) user: bool,
    /// Asked for by the middle button on a link: a tab behind this one.
    pub(super) middle: bool,
    /// How big the page wants it, in its own pixels, when it said.
    pub(super) size: Option<(u32, u32)>,
    /// The page that asks. Its tab may close before the new one is made.
    asker: Option<ICoreWebView2>,
    args: ICoreWebView2NewWindowRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
}

impl Popup {
    /// There is to be no such page: the one that asks is told so.
    pub(super) fn refuse(self) {
        // SAFETY: Answers this thread's page, once.
        unsafe {
            let _ = self.args.SetHandled(true);
            let _ = self.deferral.Complete();
        }
    }
}

/// How long after the middle button comes up a page's new window is that click's.
const MIDDLE_LASTS: Duration = Duration::from_millis(1000);

/// Where a new page goes by itself when the page that asked for it closed first: only to the web, as
/// nobody checks any more what a page may open.
fn goes_alone(url: &str) -> &str {
    let web = |scheme: &str| url.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme));
    if web("https://") || web("http://") { url } else { "about:blank" }
}

/// How a page starts.
enum Start {
    Url(String),
    Popup(Popup),
    /// Something sent to an address, whose answer is the page.
    Post(Post),
}

/// What is sent to an address, as a form sends it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Post {
    pub url: String,
    /// The body's `Content-Type`.
    pub kind: String,
    pub body: Vec<u8>,
}

/// A question the engine is holding a page on, until it is answered.
enum Pending {
    /// A page asks to show the screen, or a window: the engine then has the person choose which.
    Screen(ICoreWebView2ScreenCaptureStartingEventArgs, ICoreWebView2Deferral),
    Permission(ICoreWebView2PermissionRequestedEventArgs, ICoreWebView2Deferral),
    Script(ICoreWebView2ScriptDialogOpeningEventArgs, ICoreWebView2Deferral),
    SignIn(ICoreWebView2BasicAuthenticationRequestedEventArgs, ICoreWebView2Deferral),
    Menu(ICoreWebView2ContextMenuRequestedEventArgs, ICoreWebView2Deferral),
    /// Whether a file may come is being asked, then where it goes: see [`Web::answer`] and
    /// [`Web::start_chosen`].
    Download(ICoreWebView2DownloadStartingEventArgs, ICoreWebView2Deferral),
}

#[derive(Default)]
struct Asks {
    next: u64,
    /// By request: the tab asking and what to answer.
    pending: HashMap<u64, (u64, Pending)>,
}

impl Asks {
    fn keep(&mut self, tab: u64, pending: Pending) -> u64 {
        self.next += 1;
        self.pending.insert(self.next, (tab, pending));
        self.next
    }
}

impl Pending {
    /// Gives the engine `answer` and lets the page go on.
    fn answer(self, answer: Answer) {
        // SAFETY: The event's own arguments and deferral, on this thread.
        unsafe {
            match self {
                Self::Screen(args, deferral) => {
                    if answer != Answer::Allow {
                        let _ = args.SetCancel(true);
                    }
                    let _ = deferral.Complete();
                }
                Self::Permission(args, deferral) => {
                    let state = if answer == Answer::Allow {
                        COREWEBVIEW2_PERMISSION_STATE_ALLOW
                    } else {
                        COREWEBVIEW2_PERMISSION_STATE_DENY
                    };
                    let _ = args.SetState(state);
                    let _ = deferral.Complete();
                }
                Self::Script(args, deferral) => {
                    if let Answer::Accept(text) = answer {
                        let _ = args.SetResultText(&HSTRING::from(text));
                        let _ = args.Accept();
                    }
                    let _ = deferral.Complete();
                }
                Self::SignIn(args, deferral) => {
                    match answer {
                        Answer::SignIn { user, password } => {
                            if let Ok(response) = args.Response() {
                                let _ = response.SetUserName(&HSTRING::from(user));
                                let _ = response.SetPassword(&HSTRING::from(password));
                            }
                        }
                        _ => {
                            let _ = args.SetCancel(true);
                        }
                    }
                    let _ = deferral.Complete();
                }
                Self::Menu(args, deferral) => {
                    if let Answer::Command(command) = answer {
                        let _ = args.SetSelectedCommandId(command);
                    }
                    let _ = deferral.Complete();
                }
                Self::Download(args, deferral) => {
                    let _ = args.SetCancel(true);
                    let _ = deferral.Complete();
                }
            }
        }
    }
}

/// One entry of the page's context menu, as the engine offers it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PageMenuItem {
    /// The engine's own name for it (`copy`, `saveImageAs`, `inspectElement`…).
    pub name: String,
    pub label: String,
    pub command: i32,
    pub enabled: bool,
    pub checked: bool,
    pub separator: bool,
    pub shortcut: String,
    pub children: Vec<PageMenuItem>,
}

/// What a right click was on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum TargetKind {
    #[default]
    Page,
    Image,
    Text,
    Media,
}

/// Where a right click landed: a link, a picture or a sound or film, a selection, a field.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct MenuTarget {
    pub kind: TargetKind,
    pub link: Option<String>,
    pub link_text: String,
    pub source: Option<String>,
    pub selection: Option<String>,
    pub editable: bool,
    pub page: String,
    /// Where in the page, in physical pixels from its corner.
    pub at: (i32, i32),
    /// The film or sound that is there, as its page said when asked.
    pub film: Option<Subject>,
    /// How the page stands with being read in another language, as the window knows.
    pub translate: Option<super::translate_ui::TranslateNow>,
}

/// Reads where a right click landed.
unsafe fn menu_target(args: &ICoreWebView2ContextMenuRequestedEventArgs) -> MenuTarget {
    // SAFETY: The caller's event owns its target.
    let Ok(target) = (unsafe { args.ContextMenuTarget() }) else {
        return MenuTarget::default();
    };
    let mut kind = COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND::default();
    let mut at = WvPoint::default();
    // SAFETY: Reads of the same target.
    unsafe {
        let _ = target.Kind(&mut kind);
        let _ = args.Location(&mut at);
        // The engine gives a picture's address while its `HasSourceUri` says there is none: what
        // is there is what it hands over.
        let some = |text: String| (!text.is_empty()).then_some(text);
        MenuTarget {
            kind: match kind {
                COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_IMAGE => TargetKind::Image,
                COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_SELECTED_TEXT => TargetKind::Text,
                COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_AUDIO | COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_VIDEO => TargetKind::Media,
                _ => TargetKind::Page,
            },
            link: some(read(|out| target.LinkUri(out))),
            link_text: read(|out| target.LinkText(out)),
            source: some(read(|out| target.SourceUri(out))),
            selection: some(read(|out| target.SelectionText(out))),
            editable: read_bool(|out| target.IsEditable(out)),
            page: read(|out| target.PageUri(out)),
            at: (at.x, at.y),
            film: None,
            translate: None,
        }
    }
}

/// The engine's labels without their access-key marks (`&Copy` is `Copy`, `&&` is `&`).
pub(super) fn plain_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            if chars.peek() == Some(&'&') {
                chars.next();
                out.push('&');
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Reads the engine's context menu, submenus and all.
///
/// # Safety
/// `list` belongs to the event being handled.
unsafe fn menu_items(list: &ICoreWebView2ContextMenuItemCollection, depth: u8) -> Vec<PageMenuItem> {
    let mut count = 0u32;
    // SAFETY: The caller's event owns the list.
    if depth > 3 || unsafe { list.Count(&mut count) }.is_err() {
        return Vec::new();
    }
    (0..count)
        .filter_map(|n| {
            // SAFETY: An item of the same list.
            unsafe {
                let item = list.GetValueAtIndex(n).ok()?;
                let mut kind = COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND::default();
                item.Kind(&mut kind).ok()?;
                let mut command = 0i32;
                let _ = item.CommandId(&mut command);
                let children = if kind == COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SUBMENU {
                    item.Children().ok().map(|c| menu_items(&c, depth + 1)).unwrap_or_default()
                } else {
                    Vec::new()
                };
                Some(PageMenuItem {
                    name: read(|out| item.Name(out)),
                    label: plain_label(&read(|out| item.Label(out))),
                    command,
                    enabled: read_bool(|out| item.IsEnabled(out)),
                    checked: read_bool(|out| item.IsChecked(out)),
                    separator: kind == COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR,
                    shortcut: read(|out| item.ShortcutKeyDescription(out)),
                    children,
                })
            }
        })
        .collect()
}

/// What is behind a page in every browser: one that says no colour of its own counts on it, and
/// writes in black. One made for the dark says so, and the engine then has a dark one.
const PAGE_WHITE: u32 = 0xFF_FFFFFF;

/// Whether a tab at `url` has nothing to read, so that the interface's colour can show there. A
/// `popup` may be written in by the page that opened it, whatever its address.
fn is_bare(url: &str, popup: bool) -> bool {
    !popup && url.split('#').next() == Some(shell_core::sonari::BLANK_URL)
}

/// Has `argb` show wherever the page of `controller` draws nothing.
fn put_behind(controller: &ICoreWebView2Controller, argb: u32) {
    if let Ok(c2) = controller.cast::<ICoreWebView2Controller2>() {
        let color = COREWEBVIEW2_COLOR { A: 255, R: (argb >> 16) as u8, G: (argb >> 8) as u8, B: argb as u8 };
        // SAFETY: A setting of this thread's page.
        let _ = unsafe { c2.SetDefaultBackgroundColor(color) };
    }
}

/// Asks the page its colour. `early` (the page just built) says nothing when it has none yet, so
/// the colour shown is kept until the page has one.
fn read_tint(view: &ICoreWebView2, tell: impl Fn(Note) + Clone + 'static, id: u64, early: bool) {
    let script = HSTRING::from(TINT_SCRIPT);
    // SAFETY: Runs a script on this thread's page.
    let _ = unsafe {
        view.ExecuteScript(
            &script,
            &webview2_com::ExecuteScriptCompletedHandler::create(Box::new(move |result, json| {
                let color = result.ok().and_then(|()| shell_core::sonari::parse_css_color(&json));
                if !early || color.is_some() {
                    tell(Note::Tint { id, color });
                }
                Ok(())
            })),
        )
    };
}

/// Takes away what the engine shows for a page that did not come: Sonari has a page of its own for
/// that, and this one would be seen on the way to the next. False for a warning, left as it is.
const FAILED_SCRIPT: &str = "(() => {
    if (location.protocol !== 'chrome-error:') return true;
    if (!document.getElementById('main-frame-error')) return false;
    document.documentElement.style.display = 'none';
    return true;
})()";

/// Takes a page out of full screen, if it is in.
const EXIT_FULL_SCREEN_SCRIPT: &str = include_str!("exit_full_screen.js");

/// What runs on every page, and does something only on the Chrome Web Store's.
const STORE_SCRIPT: &str = include_str!("store.js");

/// Sonari's AutoFill and sign-in, in every page (see `autofill.rs` and `signin.rs`).
const AUTOFILL_SCRIPT: &str = include_str!("autofill.js");
/// A page's `<select>` lists, shown in Sonari's own menu.
const SELECT_SCRIPT: &str = include_str!("select.js");
/// Tells how a site is searched, for the address field to search it.
const QUICK_SCRIPT: &str = include_str!("quick.js");
/// What a page has in its head for who makes an app of it (see `app_sheet.rs`).
const OFFER_SCRIPT: &str = include_str!("app_offer.js");
/// Finds a page's article and shows it by itself (see `reader_ui.rs`).
const READER_SCRIPT: &str = include_str!("reader.js");
/// The name of the world it runs in, where the page's own scripts do not reach it.
pub(super) const READER_WORLD: &str = "reader";
/// The store's pages, the only ones heard.
const STORE_ORIGIN: &str = "https://chromewebstore.google.com/";

/// Runs DevTools method `method` with `params` (JSON) on `view`, then `done`.
pub(super) fn devtools(view: &ICoreWebView2, method: &str, params: &str, done: impl FnOnce() + 'static) {
    let mut done = Some(done);
    let handler = webview2_com::CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |_, _| {
        if let Some(done) = done.take() {
            done();
        }
        Ok(())
    }));
    // SAFETY: A DevTools method on this thread's page.
    let _ = unsafe { view.CallDevToolsProtocolMethod(&HSTRING::from(method), &HSTRING::from(params), &handler) };
}

/// Calls a DevTools method on `view` and hands `done` its answer (empty when it failed).
pub(super) fn ask_devtools(view: &ICoreWebView2, method: &str, params: &str, done: impl FnOnce(String) + 'static) {
    let mut done = Some(done);
    let handler = webview2_com::CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, json| {
        if let Some(done) = done.take() {
            done(if result.is_ok() { json } else { String::new() });
        }
        Ok(())
    }));
    // SAFETY: A DevTools method on this thread's page.
    let _ = unsafe { view.CallDevToolsProtocolMethod(&HSTRING::from(method), &HSTRING::from(params), &handler) };
}

/// As [`ask_devtools`], of the frame of `view` that `session` is about; without a name, of the page.
pub(super) fn ask_frame_devtools(view: &ICoreWebView2, session: &str, method: &str, params: &str, done: impl FnOnce(String) + 'static) {
    if session.is_empty() {
        return ask_devtools(view, method, params, done);
    }
    let Ok(view) = view.cast::<ICoreWebView2_11>() else {
        return done(String::new());
    };
    let handler = webview2_com::CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, json| {
        done(if result.is_ok() { json } else { String::new() });
        Ok(())
    }));
    let (session, method, params) = (HSTRING::from(session), HSTRING::from(method), HSTRING::from(params));
    // SAFETY: A DevTools method on this thread's page.
    let _ = unsafe { view.CallDevToolsProtocolMethodForSession(&session, &method, &params, &handler) };
}

/// What is asked of the Reader in a page.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum ReaderAsk {
    /// Whether the page can be read, once it has been still for this long (in milliseconds).
    Look(u32),
    /// Shows its article dressed so ([`ReaderSettings::look`]), handing over Mako's own `letters`
    /// when it is dressed in them.
    ///
    /// [`ReaderSettings::look`]: shell_core::sonari::reader::ReaderSettings::look
    Open { look: String, letters: bool },
    /// Dresses it another way.
    Dress { look: String, letters: bool },
    /// Goes back to the page, with no motion when it is `still`.
    Close { still: bool },
}

impl ReaderAsk {
    /// The script that does it, whether `reader.js` has run in the page or not.
    fn script(&self) -> String {
        let (call, letters) = match self {
            Self::Look(after) => (format!("look({after})"), false),
            Self::Open { look, letters } => (format!("open({look})"), *letters),
            Self::Dress { look, letters } => (format!("style({look})"), *letters),
            Self::Close { still } => (format!("close({still})"), false),
        };
        let letters = if letters { format!("sonariReader.letters({});", reader_letters()) } else { String::new() };
        format!("{READER_SCRIPT};{letters}sonariReader.{call}")
    }
}

/// Mako's own letters for `reader.js`: each one's weight and slant, and its file in base64. No
/// computer has them installed, and a page may refuse letters that come from an address.
fn reader_letters() -> String {
    let faces = [
        (400, "normal", FontFaceSlot::Regular),
        (700, "normal", FontFaceSlot::Bold),
        (400, "italic", FontFaceSlot::Italic),
        (700, "italic", FontFaceSlot::BoldItalic),
    ];
    let faces = faces.map(|(weight, style, slot)| (weight.to_string(), style, base64(&Win32FontSource::load_face_bytes(slot))));
    serde_json::json!({ "name": ReaderFont::Mako.name(), "faces": faces }).to_string()
}

/// Whether the page in front is, or can be, read in the Reader: some keys are its then.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Reading {
    #[default]
    No,
    Can,
    Open,
}

/// What `reader.js` answered, through the engine's: whether the page can be read, and is.
fn reader_said(json: &str) -> Option<(bool, bool)> {
    let said: serde_json::Value = serde_json::from_str(json).ok()?;
    let value = said.get("result")?.get("value")?;
    Some((value.get("can")?.as_bool()?, value.get("open")?.as_bool()?))
}

/// The kinds of request a private window answers itself, and the names its rules know them by.
const ANSWERED: [(COREWEBVIEW2_WEB_RESOURCE_CONTEXT, &str); 8] = [
    (COREWEBVIEW2_WEB_RESOURCE_CONTEXT_SCRIPT, "script"),
    (COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE, "image"),
    (COREWEBVIEW2_WEB_RESOURCE_CONTEXT_XML_HTTP_REQUEST, "xmlhttprequest"),
    (COREWEBVIEW2_WEB_RESOURCE_CONTEXT_FETCH, "xmlhttprequest"),
    (COREWEBVIEW2_WEB_RESOURCE_CONTEXT_PING, "ping"),
    (COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA, "media"),
    (COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT, "sub_frame"),
    (COREWEBVIEW2_WEB_RESOURCE_CONTEXT_OTHER, "other"),
];

/// Answers a request in place of its server, so it never leaves the computer.
fn answer(
    environment: &ICoreWebView2Environment,
    args: &ICoreWebView2WebResourceRequestedEventArgs,
    with: Instead,
) -> windows_core_wv::Result<()> {
    let file = if let Instead::StandIn(file) = with { block_lists::stand_in(file) } else { None };
    // Nobody reads the status line's words, but without any the engine takes the answer for none:
    // it holds the request, and with it the page, and lets it go when the page closes.
    let (status, reason, headers, body) = match file {
        Some((bytes, kind)) => {
            let headers = format!("Content-Type: {kind}\r\nAccess-Control-Allow-Origin: *");
            (200, "OK", headers, image::stream_of(bytes).and_then(|stream| image::to_wv(&stream)))
        }
        None => (403, "blocked", String::new(), None),
    };
    // SAFETY: An answer to a request of this thread's page.
    unsafe {
        args.SetResponse(&environment.CreateWebResourceResponse(body.as_ref(), status, &HSTRING::from(reason), &HSTRING::from(headers))?)
    }
}

/// Whether `request`, for a document, says it is for one in a frame of the page.
fn for_a_frame(request: &ICoreWebView2WebResourceRequest) -> bool {
    // SAFETY: Reads a request of this thread's page.
    let said = unsafe { request.Headers() }.map(|headers| read(|out| unsafe { headers.GetHeader(windows_core_wv::w!("Sec-Fetch-Dest"), out) }));
    said.is_ok_and(|said| matches!(said.as_str(), "iframe" | "frame"))
}

/// Hears DevTools event `event` of `view`, for as long as the receiver is kept: `hear` gets what it
/// says and the session it is from, which has no name when that is the page's own.
pub(super) fn on_devtools(view: &ICoreWebView2, event: &str, hear: impl Fn(String, String) + 'static) -> Option<ICoreWebView2DevToolsProtocolEventReceiver> {
    let handler = webview2_com::DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
        if let Some(args) = args {
            // SAFETY: Reads what the engine handed this callback.
            let from = args.cast::<ICoreWebView2DevToolsProtocolEventReceivedEventArgs2>().map(|args| read(|out| unsafe { args.SessionId(out) }));
            // SAFETY: As above.
            hear(read(|out| unsafe { args.ParameterObjectAsJson(out) }), from.unwrap_or_default());
        }
        Ok(())
    }));
    let mut token = 0i64;
    // SAFETY: An event registration on this thread's page.
    unsafe {
        let receiver = view.GetDevToolsProtocolEventReceiver(&HSTRING::from(event)).ok()?;
        receiver.add_DevToolsProtocolEventReceived(&handler, &mut token).ok()?;
        Some(receiver)
    }
}

/// Calls a DevTools method on the frame or worker of `view` that `session` is about, and `done` once
/// it answered.
pub(super) fn frame_devtools(view: &ICoreWebView2, session: &str, method: &str, params: &str, done: impl FnOnce() + 'static) {
    let handler = webview2_com::CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| {
        done();
        Ok(())
    }));
    if let Ok(view) = view.cast::<ICoreWebView2_11>() {
        let (session, method, params) = (HSTRING::from(session), HSTRING::from(method), HSTRING::from(params));
        // SAFETY: A DevTools method on this thread's page.
        let _ = unsafe { view.CallDevToolsProtocolMethodForSession(&session, &method, &params, &handler) };
    }
}

/// Has the engine get `url` as `frame` of `view` would, its cookies and cache included, and hands
/// `done` the bytes.
fn get_again(view: &ICoreWebView2, frame: &str, url: &str, done: impl FnOnce(Option<Vec<u8>>) + 'static) {
    let params = serde_json::json!({
        "frameId": frame, "url": url, "options": {"disableCache": false, "includeCredentials": true},
    });
    let again = view.clone();
    ask_devtools(view, "Network.loadNetworkResource", &params.to_string(), move |answer| match picture::stream(&answer) {
        Some(handle) => pull(&again, handle, Vec::new(), Box::new(done)),
        None => done(None),
    });
}

/// Reads the rest of DevTools' stream `handle` onto `have`, then `done`.
fn pull(view: &ICoreWebView2, handle: String, mut have: Vec<u8>, done: Box<dyn FnOnce(Option<Vec<u8>>)>) {
    let again = view.clone();
    let params = serde_json::json!({"handle": handle, "size": 1 << 20}).to_string();
    ask_devtools(view, "IO.read", &params, move |answer| {
        let part = picture::part(&answer);
        let more = part.as_ref().is_some_and(|(_, last)| !last) && have.len() < picture::MOST;
        if let Some((bytes, _)) = &part {
            have.extend_from_slice(bytes);
        }
        if more {
            return pull(&again, handle, have, done);
        }
        devtools(&again, "IO.close", &serde_json::json!({"handle": handle}).to_string(), || ());
        done((part.is_some() && !have.is_empty() && have.len() <= picture::MOST).then_some(have));
    });
}

/// Sizes an extension's popup to its page, and again as the page changes.
const FIT_SCRIPT: &str = include_str!("popup_fit.js");
/// Asks the extension which tabs it sees.
const TABS_SCRIPT: &str = include_str!("popup_tabs.js");
/// Answers a popup's question for the tab in front with the page's.
const SHIM_SCRIPT: &str = include_str!("popup_shim.js");
/// Tells an extension with no popup of a click on its button.
const CLICK_SCRIPT: &str = include_str!("popup_click.js");
/// Where that takes the address of the page in front.
const PAGE_MARK: &str = "__SONARI_PAGE__";
/// How long an extension has to hear of it, in milliseconds.
const CLICK_WAIT: u32 = 5000;
/// Where the shim takes the page's tab.
const TAB_MARK: &str = "__SONARI_TAB__";

/// A popup's size until its page says its own, in CSS pixels, and the least and the most it may be:
/// Safari's.
const OVERLAY_START: (i32, i32) = (360, 480);
const OVERLAY_LEAST: (i32, i32) = (50, 50);
const OVERLAY_MOST: (i32, i32) = (800, 600);
/// How round its corners are.
pub(super) const OVERLAY_RADIUS: f32 = 12.0;
/// A plain round corner is as deep as a continuous one, which the line round the popup has, at this
/// much of its radius.
const AS_DEEP: f32 = 0.733;

/// A click on the button of an extension with no popup.
struct Click {
    id: String,
    /// The address of the page in front.
    page: String,
    number: u32,
    ears: Vec<ICoreWebView2DevToolsProtocolEventReceiver>,
}

/// Whether a `ServiceWorker.workerVersionUpdated` says that the worker of the extension at `home` runs.
fn is_awake(json: &str, home: &str) -> bool {
    let event: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    let its = |v: &serde_json::Value| v["runningStatus"] == "running" && v["scriptURL"].as_str().is_some_and(|url| url.starts_with(home));
    event["versions"].as_array().is_some_and(|versions| versions.iter().any(its))
}

/// The session of the worker of the extension at `home` that a `Target.attachedToTarget` tells of.
fn worker_of(json: &str, home: &str) -> Option<String> {
    let event: serde_json::Value = serde_json::from_str(json).ok()?;
    let target = &event["targetInfo"];
    let its = target["type"] == "service_worker" && target["url"].as_str()?.starts_with(home);
    its.then(|| event["sessionId"].as_str().map(str::to_string)).flatten()
}

/// Where a popup of `size` CSS pixels goes: its middle under the button at `from.0`, its top at
/// `from.1`, and all of it in the window whose pages are at `pages`.
fn hung_from(from: (i32, i32), size: (i32, i32), pages: Bounds, s: f32) -> Bounds {
    let px = |css: i32| (css as f32 * s).round() as i32;
    let edge = px(8);
    let right = pages.x + pages.width;
    let most = (right.max(200) - edge * 2, (pages.y + pages.height - from.1).max(200) - edge);
    let width = px(size.0.clamp(OVERLAY_LEAST.0, OVERLAY_MOST.0)).min(most.0);
    let height = px(size.1.clamp(OVERLAY_LEAST.1, OVERLAY_MOST.1)).min(most.1);
    let x = (from.0 - width / 2).min(right - edge - width).max(edge);
    Bounds { x, y: from.1, width, height }
}

/// The size a popup's page said it is, in CSS pixels.
fn popup_size(json: &str) -> Option<(i32, i32)> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    if v.get("sonari")?.as_str()? != "popup-size" {
        return None;
    }
    let side = |key: &str| v.get(key)?.as_i64().map(|n| n.clamp(0, 4000) as i32);
    Some((side("width")?, side("height")?))
}

/// Clips `visual` to a rounded rectangle `width` by `height`, its corners `radius` round.
fn round_corners(visual: &ContainerVisual, width: f32, height: f32, radius: f32) {
    let clip = (|| {
        let compositor = visual.Compositor().ok()?;
        let shape = compositor.CreateRoundedRectangleGeometry().ok()?;
        shape.SetSize(windows_numerics::Vector2::new(width, height)).ok()?;
        shape.SetCornerRadius(windows_numerics::Vector2::new(radius, radius)).ok()?;
        compositor.CreateGeometricClipWithGeometry(&shape).ok()
    })();
    if let Some(clip) = clip {
        let _ = visual.SetClip(&clip);
    }
}

/// The page floating over the others: an extension's popup.
pub(super) const OVERLAY: u64 = u64::MAX - 1;

/// The page a note is about, when it is about one.
fn note_page(note: &Note) -> Option<u64> {
    match note {
        Note::Failed { id }
        | Note::Starting { id }
        | Note::Finished { id, .. }
        | Note::Upgrade { id, .. }
        | Note::Source { id, .. }
        | Note::Title { id, .. }
        | Note::History { id, .. }
        | Note::CloseAsked { id }
        | Note::Focused { id }
        | Note::FullScreen { id, .. }
        | Note::Favicon { id, .. }
        | Note::Audio { id, .. }
        | Note::Works { id, .. }
        | Note::Zoom { id, .. }
        | Note::Preview { id, .. }
        | Note::Store { id, .. }
        | Note::Page { id, .. }
        | Note::PermissionSeen { id, .. }
        | Note::Coming { id, .. }
        | Note::SiteCookies { id, .. }
        | Note::SiteCleared { id }
        | Note::FindCount { id, .. }
        | Note::Status { id, .. }
        | Note::Crashed { id, .. }
        | Note::OpenApp { id, .. }
        | Note::Picture { id, .. }
        | Note::Media { id, .. }
        | Note::MediaDone { id, .. }
        | Note::MediaBack { id }
        | Note::MediaKept { id, .. }
        | Note::Began { id, .. }
        | Note::Warns { id }
        | Note::Blocked { id, .. }
        | Note::Built { id }
        | Note::Reader { id, .. }
        | Note::Translation { id, .. }
        | Note::Tint { id, .. } => Some(*id),
        Note::Ask(ask) => Some(ask.tab),
        Note::ContextMenu { tab, .. } => Some(*tab),
        _ => None,
    }
}

/// The hidden page that gives the profile when no other is open.
const SERVICE_PAGE: u64 = u64::MAX;

/// What to do with the engine's extensions.
pub(super) enum ExtensionOp {
    List,
    Add(PathBuf),
    Remove(String),
    Enable(String, bool),
}

/// An extension the engine has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ExtensionInfo {
    pub id: String,
    pub name: String,
    pub enabled: bool,
}

fn profile_of(view: &ICoreWebView2) -> Option<ICoreWebView2Profile7> {
    // SAFETY: Asks this thread's page for its profile.
    unsafe {
        view.cast::<ICoreWebView2_13>()
            .and_then(|v| v.Profile())
            .and_then(|p| p.cast::<ICoreWebView2Profile7>())
            .ok()
    }
}

/// What `profile` is called.
fn name_of(profile: &ICoreWebView2Profile7) -> String {
    // SAFETY: Asks this thread's profile for its name.
    read(|out| unsafe { profile.ProfileName(out) })
}

/// New options for a page, on a runtime that has them.
pub(super) fn new_options(environment: &ICoreWebView2Environment) -> Option<(ICoreWebView2Environment10, ICoreWebView2ControllerOptions)> {
    let env: ICoreWebView2Environment10 = environment.cast().ok()?;
    // SAFETY: A new object of this thread's engine.
    let options = unsafe { env.CreateCoreWebView2ControllerOptions() }.ok()?;
    Some((env, options))
}

fn extension_info(item: &ICoreWebView2BrowserExtension) -> ExtensionInfo {
    // SAFETY: Reads this thread's extension.
    unsafe {
        ExtensionInfo {
            id: read(|out| item.Id(out)),
            name: read(|out| item.Name(out)),
            enabled: read_bool(|out| item.IsEnabled(out)),
        }
    }
}

fn each_extension(list: &ICoreWebView2BrowserExtensionList) -> Vec<ICoreWebView2BrowserExtension> {
    let mut count = 0u32;
    // SAFETY: Reads the list the engine gave.
    unsafe {
        if list.Count(&mut count).is_err() {
            return Vec::new();
        }
        (0..count).filter_map(|n| list.GetValueAtIndex(n).ok()).collect()
    }
}

/// Runs `then` with the profile's extensions.
fn with_extensions(profile: &ICoreWebView2Profile7, then: impl FnOnce(Vec<ICoreWebView2BrowserExtension>) + 'static) {
    let handler = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(move |result, list| {
        let all = result.ok().and(list).map(|l| each_extension(&l)).unwrap_or_default();
        then(all);
        Ok(())
    }));
    // SAFETY: Asks this thread's profile.
    let _ = unsafe { profile.GetBrowserExtensions(&handler) };
}

fn list_extensions(profile: &ICoreWebView2Profile7, tell: impl Fn(Note) + 'static) {
    with_extensions(profile, move |all| {
        tell(Note::Extensions(all.iter().map(extension_info).collect()));
    });
}

fn run_extension(profile: ICoreWebView2Profile7, op: ExtensionOp, tell: impl Fn(Note) + Clone + 'static) {
    let again = profile.clone();
    match op {
        ExtensionOp::List => list_extensions(&profile, tell),
        ExtensionOp::Add(folder) => {
            let done = tell.clone();
            let path = HSTRING::from(folder.as_os_str());
            let handler = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |result, added| {
                match result.ok().and(added) {
                    Some(item) => done(Note::ExtensionAdded {
                        id: extension_info(&item).id,
                        folder: folder.clone(),
                    }),
                    None => done(Note::ExtensionFailed),
                }
                list_extensions(&again, done.clone());
                Ok(())
            }));
            // SAFETY: Hands this thread's profile a folder.
            if unsafe { profile.AddBrowserExtension(&path, &handler) }.is_err() {
                tell(Note::ExtensionFailed);
            }
        }
        ExtensionOp::Remove(id) => with_extensions(&profile, move |all| {
            if let Some(item) = all.iter().find(|e| extension_info(e).id == id) {
                let handler = BrowserExtensionRemoveCompletedHandler::create(Box::new(move |_| {
                    list_extensions(&again, tell.clone());
                    Ok(())
                }));
                // SAFETY: Removes this thread's extension.
                let _ = unsafe { item.Remove(&handler) };
            }
        }),
        ExtensionOp::Enable(id, on) => with_extensions(&profile, move |all| {
            if let Some(item) = all.iter().find(|e| extension_info(e).id == id) {
                let handler = BrowserExtensionEnableCompletedHandler::create(Box::new(move |_| {
                    list_extensions(&again, tell.clone());
                    Ok(())
                }));
                // SAFETY: Turns this thread's extension on or off.
                let _ = unsafe { item.Enable(on, &handler) };
            }
        }),
    }
}

/// Has the engine keep trackers out as `ready` says, and `tell` whether it does.
fn run_guard(profile: ICoreWebView2Profile7, ready: Ready, tell: impl Fn(bool) + Clone + 'static) {
    if !ready.written {
        return tell(false);
    }
    let again = profile.clone();
    let name = name_of(&profile);
    with_extensions(&profile, move |all| {
        let kept = guard::installed(&ready.folder, &name);
        let ours = kept.and_then(|(id, mark)| Some((all.into_iter().find(|e| extension_info(e).id == id)?, mark)));
        match ours {
            None if !ready.on() => tell(false),
            Some((item, mark)) if !ready.on() || mark == ready.mark => switch(&item, ready.on(), tell),
            // Not there yet, or made of other rules: the engine reads the folder again.
            _ => {
                let failed = tell.clone();
                let path = HSTRING::from(ready.folder.as_os_str());
                let handler = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |result, added| {
                    match result.ok().and(added) {
                        Some(item) => {
                            guard::set_installed(&ready, &name, &extension_info(&item).id);
                            switch(&item, true, tell.clone());
                        }
                        None => tell(false),
                    }
                    Ok(())
                }));
                // SAFETY: Hands this thread's profile a folder.
                if unsafe { again.AddBrowserExtension(&path, &handler) }.is_err() {
                    failed(false);
                }
            }
        }
    });
}

/// Has the pages of `profile` go by `rules`, and calls `done` once that is so. `key` is what the
/// profile is called where that is kept.
fn run_rules(profile: ICoreWebView2Profile7, key: String, rules: Rules, done: Box<dyn FnOnce()>) {
    let again = profile.clone();
    with_extensions(&profile, move |all| {
        let folder = page_rules::folder();
        let ours = page_rules::installed(&folder, &key).and_then(|(id, mark)| Some((all.into_iter().find(|e| extension_info(e).id == id)?, mark)));
        match ours {
            Some((_, mark)) if rules.any() && mark == rules.mark() => done(),
            Some((item, _)) if !rules.any() => {
                page_rules::set_installed(&folder, &key, None);
                let mut done = Some(done);
                let handler = BrowserExtensionRemoveCompletedHandler::create(Box::new(move |_| {
                    if let Some(done) = done.take() {
                        done();
                    }
                    Ok(())
                }));
                // SAFETY: Removes this thread's extension.
                let _ = unsafe { item.Remove(&handler) };
            }
            _ if !rules.any() || page_rules::write(&folder, rules).is_err() => done(),
            // Not there yet, or it says something else: the engine reads the folder again.
            _ => {
                let mut done = Some(done);
                let path = HSTRING::from(folder.as_os_str());
                let handler = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(move |result, added| {
                    if let Some(item) = result.ok().and(added) {
                        page_rules::set_installed(&folder, &key, Some((&extension_info(&item).id, &rules.mark())));
                    }
                    if let Some(done) = done.take() {
                        done();
                    }
                    Ok(())
                }));
                // SAFETY: Hands this thread's profile a folder.
                let _ = unsafe { again.AddBrowserExtension(&path, &handler) };
            }
        }
    });
}

/// Turns the extension `item` on or off, and tells whether it is on then.
fn switch(item: &ICoreWebView2BrowserExtension, on: bool, tell: impl Fn(bool) + Clone + 'static) {
    let is_on = extension_info(item).enabled;
    if is_on == on {
        return tell(on);
    }
    let failed = tell.clone();
    let handler = BrowserExtensionEnableCompletedHandler::create(Box::new(move |result| {
        tell(if result.is_ok() { on } else { is_on });
        Ok(())
    }));
    // SAFETY: Turns this thread's extension on or off.
    if unsafe { item.Enable(on, &handler) }.is_err() {
        failed(is_on);
    }
}

/// The site `url` is on, as a question names it.
fn origin_of(url: &str) -> String {
    site_key(url).unwrap_or_else(|| url.to_string())
}

/// What the pages of every window of one Sonari share, so that one can go to another window with
/// what it has going.
#[derive(Clone, Default)]
pub(super) struct Common {
    /// Questions pages are waiting on.
    asks: Rc<RefCell<Asks>>,
    /// The files coming, by the key their notes carry.
    downloads: Rc<RefCell<HashMap<u64, ICoreWebView2DownloadOperation>>>,
    /// The objects a download had before its connection was lost and the engine went on with
    /// another. Kept as long as it is: let go, the engine says nothing more of the new one either.
    outlived: Rc<RefCell<HashMap<u64, Vec<ICoreWebView2DownloadOperation>>>>,
    /// Which page each download came from.
    download_pages: Rc<RefCell<HashMap<u64, u64>>>,
    next_download: Rc<RefCell<u64>>,
    /// The files whose sites are being asked for them in parts, by the same key.
    waiting: Rc<RefCell<HashMap<u64, files::Waiting>>>,
    /// The files Sonari brings itself, and what is said of them.
    own: Rc<RefCell<HashMap<u64, files::Own>>>,
    post: Arc<super::in_parts::Post>,
    /// The pages that opened a tab whose address came as a file, by that tab.
    senders: Rc<RefCell<HashMap<u64, String>>>,
    /// The files asked for again, by the page that asks.
    again: Rc<RefCell<HashMap<u64, files::Again>>>,
    /// The sites that did not keep their word on giving files in parts.
    refusing: Rc<RefCell<std::collections::HashSet<String>>>,
    /// Whether an extension may choose the engine's way out to the network.
    proxied: Rc<Cell<bool>>,
    /// The engine the windows already open run on, private ones apart.
    engines: Rc<RefCell<HashMap<bool, ICoreWebView2Environment>>>,
    /// The settings the first of them started with. The engine takes its options once: another
    /// one asked for with others, while it runs, is refused.
    started: Rc<RefCell<Option<SonariSettings>>>,
    /// Those the private windows' own started with, and whether it is an engine of their own.
    started_private: Rc<RefCell<Option<SonariSettings>>>,
    private_apart: Rc<Cell<bool>>,
    /// What each profile's pages were told to go by.
    rules: Rc<RefCell<HashMap<String, Rules>>>,
    /// The apps made of sites.
    pub(super) apps: Rc<super::web_apps::Store>,
    /// The packs of languages on this computer.
    pub(super) packs: super::translate_packs::Packs,
    /// What translates with them, of each engine, once it was needed; and when it is to be looked at,
    /// for it to go.
    translators: Rc<RefCell<HashMap<bool, super::translator::Translator>>>,
    rests: Rc<Cell<Option<Instant>>>,
}

/// A page loaded before it was asked for: nobody sees or hears it, and what it says waits.
struct Early {
    id: u64,
    url: String,
    said: Vec<Note>,
}

#[path = "web_files.rs"]
mod files;
#[path = "web_translate.rs"]
mod translate;
#[path = "web_inspect.rs"]
mod inspect;
#[path = "web_viewport.rs"]
mod viewport;

/// The window a page is in now, as its handlers reach it.
#[derive(Clone)]
struct Owner {
    hwnd: HWND,
    notes: Rc<RefCell<VecDeque<Note>>>,
    wake: AppWakeHandle,
    policy: Rc<RefCell<SonariSettings>>,
    http_allowed: Rc<RefCell<std::collections::HashSet<String>>>,
    middle: Rc<Cell<Option<Instant>>>,
    chosen: Arc<Mutex<Vec<Chosen>>>,
    kept_out: Rc<RefCell<Wanted>>,
    cut: Rc<RefCell<HashMap<u64, String>>>,
    backdrop: Rc<Cell<u32>>,
    /// Where links go from here.
    links: Rc<Links>,
}

/// What decides where a link goes that is an app's, or that leaves one.
struct Links {
    apps: Rc<super::web_apps::Store>,
    /// The app this window is of.
    own: RefCell<Option<WebApp>>,
    /// The profile its pages are of, `None` in a private window, whose links stay in it.
    profile: Option<String>,
    /// The pages Sonari itself is sending somewhere, and since when: the engine says that was the
    /// person's doing, as a click on a link is.
    sent: RefCell<HashMap<u64, Instant>>,
    /// The links that were pressed in an app's pages, for when a site sends them on.
    pressed: RefCell<HashMap<u64, String>>,
}

/// How a page goes on to another address.
struct Way {
    /// The user pressed something for it.
    asked: bool,
    /// The site asked for sent it on.
    sent_on: bool,
    /// It takes a form's data along.
    form: bool,
}

/// Closes a page nobody sees.
type Close = Box<dyn FnOnce()>;

/// How long after Sonari sent a page somewhere its going is still that.
const SENT_LASTS: Duration = Duration::from_secs(5);

impl Links {
    /// Where page `id` is to go in another window, about to leave `from` for `url`.
    fn elsewhere(&self, id: u64, from: &str, url: &str, way: Way) -> Option<Note> {
        let Way { asked, sent_on, form } = way;
        let ours = self.sent.borrow_mut().remove(&id).is_some_and(|at| at.elapsed() < SENT_LASTS);
        if !sent_on {
            self.pressed.borrow_mut().remove(&id);
        }
        // What is written in a form would be lost on the way to another window.
        if ours || form {
            return None;
        }
        if let Some(own) = self.own.borrow().as_ref() {
            if asked && !sent_on {
                self.pressed.borrow_mut().insert(id, url.to_string());
            }
            let pressed = self.pressed.borrow();
            let going = Going { asked, sent_on, pressed: pressed.get(&id).map(String::as_str) };
            return leaves(own, from, url, going).then(|| Note::Leaves { url: url.to_string() });
        }
        if !asked || sent_on || !from.starts_with("http") {
            return None;
        }
        let app = self.apps.for_link(url, Some(self.profile.as_deref()?))?;
        // Within its site a link is followed where it is.
        let within = self.apps.get(&app).is_none_or(|app| app.holds(from));
        (!within).then(|| Note::ToApp { app, url: url.to_string() })
    }
}

/// Whether a form's data goes along, which only this page has.
fn read_form(args: &ICoreWebView2NavigationStartingEventArgs) -> bool {
    // SAFETY: Reads this thread's event.
    unsafe { args.RequestHeaders() }.is_ok_and(|h| read_bool(|out| unsafe { h.Contains(windows_core_wv::w!("Content-Type"), out) }))
}

/// What kind of going `args` tells of; an engine too old to say has only new ones.
fn kind_of(args: &ICoreWebView2NavigationStartingEventArgs) -> COREWEBVIEW2_NAVIGATION_KIND {
    let mut kind = COREWEBVIEW2_NAVIGATION_KIND_NEW_DOCUMENT;
    if let Ok(args) = args.cast::<ICoreWebView2NavigationStartingEventArgs3>() {
        // SAFETY: Reads this thread's event into a value that outlives the call.
        let _ = unsafe { args.NavigationKind(&mut kind) };
    }
    kind
}

/// Where the file of the download asked about goes; `None` when the question was dismissed.
type Chosen = (u64, Option<String>);

/// A page's way to its window. The handlers hold this, not the window: a page that goes to another
/// one is told of it here.
#[derive(Clone)]
struct Line(Rc<RefCell<Owner>>);

impl Line {
    fn new(owner: Owner) -> Self {
        Self(Rc::new(RefCell::new(owner)))
    }

    /// The window as it is now, with nothing left borrowed.
    fn owner(&self) -> Owner {
        self.0.borrow().clone()
    }

    fn goes_to(&self, owner: Owner) {
        *self.0.borrow_mut() = owner;
    }

    fn tell(&self, note: Note) {
        let owner = self.owner();
        owner.notes.borrow_mut().push_back(note);
        owner.wake.wake();
    }

    fn teller(&self) -> impl Fn(Note) + Clone + 'static + use<> {
        let line = self.clone();
        move |note: Note| line.tell(note)
    }

    /// Reads the settings of the page's window.
    fn policy<T>(&self, read: impl FnOnce(&SonariSettings) -> T) -> T {
        let policy = self.owner().policy;
        let policy = policy.borrow();
        read(&policy)
    }
}

/// A live page between two windows: its scripts, its film and what was typed in it go on. One that
/// no window takes in ends when this is dropped.
pub(super) struct Parcel {
    id: u64,
    /// `None` once taken in.
    page: Option<Page>,
    /// The Web Inspector it has.
    inspector: Option<inspect::Moving>,
    viewport: Option<viewport::Fitted>,
    lean: bool,
    /// Kept only for the files still coming to it.
    parked: bool,
}

impl Parcel {
    /// Of a window that closed: hidden from here on, and there only for its files.
    pub(super) fn kept_for_files(mut self) -> Self {
        self.parked = true;
        self
    }
}

impl Drop for Parcel {
    fn drop(&mut self) {
        if let Some(page) = self.page.take() {
            Web::release(page);
        }
        if let Some(inspector) = self.inspector.take() {
            inspector.end();
        }
    }
}

/// Whether a page stays as it is for now, last told it was `seen` (none when it has to be told
/// again). Telling one its place costs the window a good part of a frame's time, so while a bar
/// slides only the page in `front` follows it: a hidden one waits for the end.
fn waits(seen: Option<bool>, front: bool, sliding: bool) -> bool {
    sliding && !front && seen == Some(false)
}

/// Whether the engine, told a page is at `told`, hears only at the end of a slide that it is at `now`:
/// one with a visual of its `own` has its pixels moved by that. While a big page is at work, each
/// word of where it is can hold the window for several frames' time. A new size is told at once.
fn moves_later(told: Option<WvRect>, now: WvRect, own: bool, sliding: bool) -> bool {
    let size = |r: WvRect| (r.right - r.left, r.bottom - r.top);
    own && sliding && told.is_some_and(|told| size(told) == size(now))
}

/// Whether a page last told it was `seen`, and no longer in `front`, is told so later: the engine
/// takes several frames' time to hide one, and the new page is coming just then. Only one with another
/// `instead` of it, which is out of the window's picture without the engine.
fn told_later(seen: Option<bool>, front: bool, instead: bool) -> bool {
    instead && !front && seen == Some(true)
}

/// How long a page has been out of the picture when the engine is told: the one that took its place
/// is there by then, and tabs gone through in a row are told once, together.
const LATE: Duration = Duration::from_millis(500);

pub(super) struct Page {
    line: Line,
    controller: ICoreWebView2Controller,
    composition: Option<ICoreWebView2CompositionController>,
    view: ICoreWebView2,
    /// Its own place in the window's visual tree (visual hosting only).
    visual: Option<ContainerVisual>,
    /// Where the engine was last told it is, and whether it is seen: telling it again costs a
    /// call into its process.
    placed: Cell<Option<(WvRect, bool)>>,
    /// The last cursor it showed.
    cursor: PageCursor,
    /// Whether it hides the cursor now (`cursor: none`).
    cursor_hidden: bool,
    /// Asks it whether it shows one again, and knows whether it took the mouse for itself.
    cursor_ask: CursorAsk,
    /// What its log and its frames' are heard by.
    _log: Vec<ICoreWebView2DevToolsProtocolEventReceiver>,
    /// What it was kept from, and what gives it what the lists say of its site. Sonari's own have
    /// neither.
    heard: Heard,
    giver: Option<Giver>,
    /// What its keys go by, with the page wherever it goes.
    reading: Rc<Cell<Reading>>,
    /// It has no page yet, or an empty one: the interface's colour shows there.
    bare: Rc<Cell<bool>>,
    /// The user's own style sheet, which it is given.
    sheet: Option<Rc<Given>>,
    /// Hears what it has, when it is asked whether it is at work.
    ear: work::Ear,
    /// Its frames of other sites, for what is asked of a film in one.
    frames: media::Frames,
}

impl Page {
    /// Tells the engine and the window's picture where it is, `front` when it is to be seen, and
    /// drawn only when it is to `show`. While a bar slides (`sliding`) the picture alone moves.
    fn put(&self, b: Bounds, front: bool, show: bool, sliding: bool) {
        let rect = WvRect { left: b.x, top: b.y, right: b.x + b.width.max(0), bottom: b.y + b.height.max(0) };
        if let Some(visual) = &self.visual {
            let _ = visual.SetOffset(windows_numerics::Vector3::new(b.x as f32, b.y as f32, 0.0));
            let _ = visual.SetSize(windows_numerics::Vector2::new(b.width.max(0) as f32, b.height.max(0) as f32));
            let _ = visual.SetIsVisible(show);
        }
        // SAFETY: Sizes and shows this thread's page. The bounds are where it is in the window, visual
        // hosting or not: the engine places its own pop-ups (a `<select>`'s list, autofill) from
        // them, while the visual's offset places the pixels.
        unsafe {
            let before = self.placed.get();
            let told = before.map(|(at, _)| at);
            let at = told.filter(|_| moves_later(told, rect, self.visual.is_some(), sliding)).unwrap_or(rect);
            self.placed.set(Some((at, front)));
            if told != Some(at) {
                let _ = self.controller.SetBounds(rect);
            }
            if before.is_none_or(|(_, seen)| seen != front) {
                let _ = self.controller.SetIsVisible(front);
            }
        }
    }

    /// The cursor it asks for.
    fn cursor_shape(&self) -> crate::app_window::WinCursor {
        use crate::app_window::WinCursor;
        match &self.cursor {
            _ if self.cursor_hidden || self.cursor_ask.is_taken() => WinCursor::Hidden,
            PageCursor::System(id) => WinCursor::System(*id),
            PageCursor::Own(own) => WinCursor::Handle(own.0),
        }
    }
}

/// The cursor a page asks for: a system one, a picture of its own (kept as a copy, as the engine
/// may free its handle).
#[derive(Debug)]
enum PageCursor {
    System(u16),
    Own(OwnCursor),
}

/// A copy of a page's own cursor, let go with it.
#[derive(Debug)]
struct OwnCursor(usize);

impl Drop for OwnCursor {
    fn drop(&mut self) {
        // SAFETY: The copy `CopyIcon` made for this page, no longer shown.
        let _ = unsafe {
            windows::Win32::UI::WindowsAndMessaging::DestroyCursor(windows::Win32::UI::WindowsAndMessaging::HCURSOR(
                self.0 as *mut core::ffi::c_void,
            ))
        };
    }
}

/// Where the mouse is with respect to the page in front.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Pointer {
    inside: bool,
    captured: bool,
}

/// Physical-pixel rectangle of the pages in the window's client area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Bounds {
    pub(super) x: i32,
    pub(super) y: i32,
    pub(super) width: i32,
    pub(super) height: i32,
}

impl Bounds {
    pub(super) fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.width && y < self.y + self.height
    }
}

/// Shows `composition`'s page in a visual of its own at the top of `host`.
fn hang(
    composition: &ICoreWebView2CompositionController,
    host: &ContainerVisual,
) -> windows_core_wv::Result<ContainerVisual> {
    let refused = || windows_core_wv::Error::from_hresult(windows_core_wv::HRESULT(0x8000_4005_u32 as i32));
    let visual = host.Compositor().and_then(|c| c.CreateContainerVisual()).map_err(|_| refused())?;
    let _ = host.Children().and_then(|kids| kids.InsertAtTop(&visual));
    let raw = windows::core::Interface::as_raw(&visual);
    // SAFETY: The same COM object, seen through the other `windows` version's `IUnknown`;
    // borrowing adds no reference, `cloned` adds one for the page.
    let unknown = unsafe { windows_core_wv::IUnknown::from_raw_borrowed(&raw) }.cloned().ok_or_else(refused)?;
    // SAFETY: Gives this thread's page somewhere to draw.
    if let Err(error) = unsafe { composition.SetRootVisualTarget(&unknown) } {
        unhang(&visual);
        return Err(error);
    }
    Ok(visual)
}

/// Takes `visual` out of the window it is in.
fn unhang(visual: &ContainerVisual) {
    if let Ok(parent) = visual.Parent()
        && let Ok(kids) = parent.Children()
    {
        let _ = kids.Remove(visual);
    }
}

/// A page made after its window had gone: nobody shows it.
fn close_unseen(controller: Option<ICoreWebView2Controller>) -> windows_core_wv::Result<()> {
    if let Some(controller) = controller {
        // SAFETY: Releases a page of this thread's.
        let _ = unsafe { controller.Close() };
    }
    Ok(())
}

/// Where to save the file `args` tells of is asked on a thread of its own, with the download waiting,
/// so that the other windows go on.
fn ask_where(id: u64, args: ICoreWebView2DownloadStartingEventArgs, deferral: ICoreWebView2Deferral, line: &Line, common: &Common) {
    // SAFETY: Reads the event's own arguments, on this thread.
    let suggested = read(|out| unsafe { args.ResultFilePath(out) });
    let request = common.asks.borrow_mut().keep(id, Pending::Download(args, deferral));
    let Owner { hwnd, wake, chosen, .. } = line.owner();
    super::dialogs::ask(hwnd, wake, move |owner| {
        let path = super::dialogs::save_file(owner, &suggested);
        if let Ok(mut chosen) = chosen.lock() {
            chosen.push((request, path));
        }
    });
}

/// The download `args` tells of starts: Sonari's own list shows it, not the engine's panel, in the
/// window page `id` is in as it comes. With a `key`, the list has it already.
fn begin_download(id: u64, key: Option<u64>, args: &ICoreWebView2DownloadStartingEventArgs, line: &Line, common: &Common) {
    // SAFETY: The event's own arguments, and the download it starts, on this thread.
    unsafe {
        let Ok(op) = args.DownloadOperation() else {
            return;
        };
        let _ = args.SetHandled(true);
        let known = key.is_some();
        let before = gone_on(&op, common).filter(|_| !known);
        if let Some((_, path)) = &before {
            // The engine would give what is left a name of its own, as if it were another file.
            let _ = args.SetResultFilePath(&HSTRING::from(path.as_str()));
        }
        let key = key.or(before.as_ref().map(|(key, _)| *key)).unwrap_or_else(|| common.next_key());
        let url = read(|out| op.Uri(out));
        let path = read(|out| args.ResultFilePath(out));
        let mut total = 0i64;
        let _ = op.TotalBytesToReceive(&mut total);
        let mut token = 0i64;
        let progress = line.teller();
        let _ = op.add_BytesReceivedChanged(
            &BytesReceivedChangedEventHandler::create(Box::new(move |sender, _| {
                if let Some(op) = sender {
                    let mut got = 0i64;
                    if op.BytesReceived(&mut got).is_ok() {
                        progress(Note::DownloadProgress { key, received: got.max(0) as u64 });
                    }
                }
                Ok(())
            })),
            &mut token,
        );
        let changed = line.teller();
        let _ = op.add_StateChanged(
            &StateChangedEventHandler::create(Box::new(move |sender, _| {
                if let Some(op) = sender {
                    let mut state = COREWEBVIEW2_DOWNLOAD_STATE::default();
                    if op.State(&mut state).is_ok() {
                        let state = match state {
                            COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED => DownloadEnd::Completed,
                            COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED => stopped(&op),
                            _ => DownloadEnd::Resumed,
                        };
                        changed(Note::DownloadState { key, state });
                    }
                }
                Ok(())
            })),
            &mut token,
        );
        if let Some(old) = common.downloads.borrow_mut().insert(key, op) {
            common.outlived.borrow_mut().entry(key).or_default().push(old);
        }
        if before.is_some() {
            return line.tell(Note::DownloadState { key, state: DownloadEnd::Resumed });
        }
        common.download_pages.borrow_mut().insert(key, id);
        if known {
            return;
        }
        line.tell(Note::DownloadStarted { key, page: id, url, path, total: (total > 0).then_some(total as u64) });
    }
}

/// The download `op` goes on with after its connection was lost, by its key, and where its file is
/// to be. The engine goes on by itself, but with another object: the first one stays as it was when
/// the connection went, "in progress" for good, and what comes of the file is told to the new one.
fn gone_on(op: &ICoreWebView2DownloadOperation, common: &Common) -> Option<(u64, String)> {
    let broke = |op: &ICoreWebView2DownloadOperation| {
        let mut reason = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON::default();
        // SAFETY: Reads a download of this thread's.
        let _ = unsafe { op.InterruptReason(&mut reason) };
        reason
    };
    // SAFETY: As above.
    let address = |op: &ICoreWebView2DownloadOperation| read(|out| unsafe { op.Uri(out) });
    let reason = broke(op);
    if reason == COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NONE {
        return None;
    }
    let url = address(op);
    let ops = common.downloads.borrow();
    let same = ops.iter().filter(|(_, old)| *old != op && address(old) == url);
    let (key, old) = same.max_by_key(|(key, old)| (broke(old) == reason, **key))?;
    // SAFETY: As above.
    Some((*key, read(|out| unsafe { old.ResultFilePath(out) })))
}

/// How `op`, which the engine calls interrupted, stopped: a pause is one to it too.
fn stopped(op: &ICoreWebView2DownloadOperation) -> DownloadEnd {
    let mut reason = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON::default();
    // SAFETY: Reads a download of this thread's.
    let _ = unsafe { op.InterruptReason(&mut reason) };
    match reason {
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_PAUSED => DownloadEnd::Paused,
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_CANCELED | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_USER_SHUTDOWN => DownloadEnd::Canceled,
        _ => DownloadEnd::Interrupted { why: why(reason), live: goes_on(op) },
    }
}

fn why(reason: COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON) -> Stopped {
    match reason {
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_FAILED
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_TIMEOUT
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_DISCONNECTED
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_SERVER_DOWN
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_CONTENT_LENGTH_MISMATCH => Stopped::Connection,
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_NO_SPACE | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_TOO_LARGE => Stopped::Space,
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_ACCESS_DENIED | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_NAME_TOO_LONG => Stopped::Permission,
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_MALICIOUS
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_BLOCKED_BY_POLICY
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_FILE_SECURITY_CHECK_FAILED => Stopped::Blocked,
        COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NETWORK_INVALID_REQUEST
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_FAILED
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_BAD_CONTENT
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_UNAUTHORIZED
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_CERTIFICATE_PROBLEM
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_FORBIDDEN
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_UNEXPECTED_RESPONSE
        | COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_SERVER_CROSS_ORIGIN_REDIRECT => Stopped::Refused,
        _ => Stopped::Unknown,
    }
}

/// Whether the engine can go on with `op`, which stopped, from where it is.
fn goes_on(op: &ICoreWebView2DownloadOperation) -> bool {
    let mut can = BOOL::default();
    // SAFETY: Reads a download of this thread's.
    unsafe { op.CanResume(&mut can) }.is_ok() && can.as_bool()
}

/// All of a window's pages.
pub(super) struct Web {
    hwnd: HWND,
    host: Option<ContainerVisual>,
    environment: Option<ICoreWebView2Environment>,
    failed: bool,
    pages: HashMap<u64, Page>,
    /// The pages told to keep little in memory: every one not in front.
    lean: RefCell<std::collections::HashSet<u64>>,
    /// Since when a page out of the picture is still to be told it is hidden
    /// ([`Web::tell_hidden`]).
    late: Cell<Option<Instant>>,
    /// Pages asked for before the engine or their controller was there.
    waiting: HashMap<u64, Start>,
    notes: Rc<RefCell<VecDeque<Note>>>,
    wake: AppWakeHandle,
    claims: fn(u16, WinModifiers) -> bool,
    front: Option<u64>,
    bounds: Bounds,
    scale: f32,
    shown: bool,
    /// Whether a bar is sliding, the pages not in front waiting for its end.
    sliding: bool,
    /// Windows hides the window (`DWMWA_CLOAKED`): it is on a desktop not in front.
    away: bool,
    /// Hears Windows hide the window and show it again.
    cloak: Option<CloakWatch>,
    /// The page asked to have the keyboard while away: it gets it once shown again.
    refocus: std::cell::Cell<Option<u64>>,
    pointer: Pointer,
    /// The page something dragged is over.
    dragged_over: Option<u64>,
    /// The pages' language, to start the engine again with.
    language: String,
    /// Whether the engine is asked to run extensions: not when another window of the same profile
    /// already started without them (the engine wants one set of options for a profile).
    extensions_on: bool,
    /// The times in a row that the engine refused, when it is asked again, and for which pages.
    refusals: Refusals,
    ask_at: Option<Instant>,
    refused: std::collections::HashSet<u64>,
    /// The page floating over the others (an extension's popup), and where it is.
    overlay: Option<Bounds>,
    /// What it hangs from: the middle of a button, and how far down.
    overlay_from: (i32, i32),
    /// The popup's address, the address of the page it is about, whether it has been told which
    /// tab that page is, and whether it is ready to be seen.
    overlay_url: String,
    overlay_for: Option<String>,
    overlay_probed: bool,
    /// The click an extension with no popup is being told of, from a page of its own in the popup's
    /// place, never seen.
    clicked: Option<Click>,
    clicks: u32,
    overlay_ready: bool,
    /// The mouse went down on it, and stays with it until let go.
    on_overlay: bool,
    /// The Web Inspectors, by the page each is about, and whether the mouse is on the one of the page
    /// in front or was pressed there.
    inspectors: HashMap<u64, Inspector>,
    on_inspector: bool,
    /// The viewports of the pages in Responsive Design Mode, and the page that fills the display.
    viewports: HashMap<u64, viewport::Fitted>,
    whole: Option<u64>,
    /// How the inspectors' own windows are dressed.
    look: Option<inspector::apart::Look>,
    /// What to do with extensions once a page (and so the profile) is there.
    extension_queue: Vec<ExtensionOp>,
    /// What is asked about sites until a page comes to ask through.
    site_queue: Vec<SiteAsk>,
    /// What closes the page that loads an article nobody sees.
    copying: Rc<RefCell<Option<Closing>>>,
    /// The script that dresses its pages in the user's own style sheet.
    sheet: Option<String>,
    /// A page loaded before it was asked for.
    early: Option<Early>,
    /// What the engine calls the profile of its pages; none is its own.
    profile: Option<String>,
    /// The profiles deleted, until the engine runs and hears of it.
    profiles_gone: Vec<String>,
    /// The apps whose data is to go, each with the profile of the engine it is in and, when that is
    /// not its own, its site; and what closes the pages that see to it.
    apps_to_empty: Vec<(String, Option<String>, Option<String>)>,
    emptying: Rc<RefCell<HashMap<String, Close>>>,
    common: Common,
    /// Where the files asked about go, answered on a thread of its own.
    chosen: Arc<Mutex<Vec<Chosen>>>,
    /// The window is gone: a page made after that is let go at once.
    gone: Rc<Cell<bool>>,
    /// Pages of a private window: nothing they do is kept.
    private: bool,
    /// What the pages are allowed, read by the callbacks that must answer at once.
    policy: Rc<RefCell<SonariSettings>>,
    /// When the middle button last came up over a page.
    middle: Rc<Cell<Option<Instant>>>,
    /// Whether the profile (tracking prevention, downloads) has been set up.
    profiled: bool,
    /// Hosts that answered over HTTPS with an error: they are let through on `http://`.
    http_allowed: Rc<RefCell<std::collections::HashSet<String>>>,
    /// The interface's colour, which a tab shows until it has a page.
    backdrop: Rc<Cell<u32>>,
    /// Chrome's User-Agent for this engine, and the DevTools parameters for its client hints.
    chrome: (String, String),
    /// The engine's own user agent, before any setting changed it.
    default_agent: RefCell<Option<String>>,
    /// Pages closed while a file of theirs was still coming (a tab opened only for a download
    /// closes at once): kept hidden, as the engine stops telling how a closed page's downloads
    /// go, until those are done.
    parked: RefCell<HashMap<u64, Page>>,
    /// The pages' pictures, decoded on threads of their own.
    previews: Arc<Mutex<Vec<(u64, IconBitmap)>>>,
    /// The page in front was taken out of the picture: true once the screen shows it so.
    covered: Option<Arc<AtomicBool>>,
    /// The page in front, closed: let go once something else is in its place.
    closing: Option<Page>,
    /// Keeps trackers out: its rules being written, then waiting for a page's profile.
    guard: Guard,
    guard_ready: Option<Ready>,
    upset: Upset,
    /// Where the pages that wait for the rules are to start.
    held: HashMap<u64, Start>,
    /// Where the pages whose connection was cut were going, until that is looked at.
    cut: Rc<RefCell<HashMap<u64, String>>>,
    /// What the pages are kept from, once it is so.
    kept_out: Rc<RefCell<Wanted>>,
    /// What the lists say of each site.
    links: Rc<Links>,
    looks: Shared,
    /// What the pages and their frames say the browser is.
    says: page_looks::Says,
}

/// `%LOCALAPPDATA%\MakoShell\Sonari`: the pages' cookies, cache and storage.
pub(super) fn data_folder() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("MakoShell")
        .join("Sonari")
}

/// The engine's own options for what `set` says, as its command line has them.
fn engine_flags(set: &SonariSettings, private: bool) -> String {
    let policy = match set.auto_play {
        AutoPlay::AllowAll => "no-user-gesture-required",
        AutoPlay::StopMediaWithSound | AutoPlay::NeverAutoPlay => "document-user-activation-required",
    };
    let mut flags = vec![format!("--autoplay-policy={policy}")];
    if !set.hardware_acceleration {
        flags.push("--disable-gpu".to_string());
    }
    let block_cookies = match set.third_party_cookies {
        ThirdPartyCookies::Block => true,
        ThirdPartyCookies::BlockInPrivate => private,
        ThirdPartyCookies::Allow => false,
    };
    if block_cookies {
        flags.push("--test-third-party-cookie-phaseout".to_string());
    }
    // Elsewhere an extension says it (`page_rules.rs`), which a private page does not go by.
    if private && set.least_font > 0 {
        flags.push(format!("--blink-settings=minimumFontSize={}", set.least_font));
    }
    // Memory Saver: no renderer kept warm for the next site, and at its most, no page kept alive
    // behind the one in front for Back.
    let mut off = Vec::new();
    if set.memory_saver != MemorySaver::Off {
        off.push("SpareRendererForSitePerProcess");
    }
    if set.memory_saver == MemorySaver::Maximum {
        off.push("BackForwardCache");
    }
    if !off.is_empty() {
        flags.push(format!("--disable-features={}", off.join(",")));
    }
    flags.join(" ")
}

/// Whether the light pages at `url` are darkened: when that was asked for, and Sonari is dark.
fn darkens(set: &SonariSettings, url: &str) -> bool {
    let dark = match set.theme {
        ThemeChoice::Dark => true,
        ThemeChoice::Light => false,
        ThemeChoice::Device => crate::app_window::windows_apps_use_dark_theme(),
    };
    dark && url.starts_with("http") && set.darken_for(url)
}

/// What `set` has pages say the browser is, when that is `chrome`, by its client hints too.
fn said_by(set: &SonariSettings, chrome: &(String, String)) -> Option<Rc<str>> {
    set.user_agent.is_chrome().then(|| Rc::from(chrome.1.as_str()))
}

fn wv_hwnd(hwnd: HWND) -> WvHwnd {
    WvHwnd(hwnd.0)
}

pub(super) fn read(get: impl FnOnce(&mut PWSTR) -> windows_core_wv::Result<()>) -> String {
    let mut text = PWSTR::null();
    if get(&mut text).is_ok() && !text.is_null() {
        take_pwstr(text)
    } else {
        String::new()
    }
}

pub(super) fn read_bool(get: impl FnOnce(&mut BOOL) -> windows_core_wv::Result<()>) -> bool {
    let mut value = BOOL::default();
    get(&mut value).is_ok() && value.as_bool()
}

fn modifiers_now() -> WinModifiers {
    crate::app_window::current_modifiers()
}

impl Web {
    /// Starts the engine for the pages of `hwnd`. `host` is the window's own visual for visual
    /// hosting, `language` the pages' (`en-US`), and `claims` which keys the app keeps even
    /// while a page has the keyboard. The first window of a Sonari starts the engine; the others
    /// run on the same one, through `common`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn start(
        common: Common,
        hwnd: HWND,
        host: Option<ContainerVisual>,
        wake: AppWakeHandle,
        language: &str,
        claims: fn(u16, WinModifiers) -> bool,
        private: bool,
        profile: Option<String>,
        of: (Option<&str>, Option<&WebApp>),
        settings: &SonariSettings,
    ) -> Self {
        let links = Links { apps: common.apps.clone(), own: RefCell::new(of.1.cloned()), profile: of.0.map(str::to_string), sent: RefCell::default(), pressed: RefCell::default() };
        // One engine for all the windows of a kind.
        let environment = common.engines.borrow().get(&private).cloned();
        let chrome = shell_core::sonari::settings::chrome_identity(&engine_version());
        let mut web = Self {
            hwnd,
            host,
            failed: false,
            pages: HashMap::new(),
            lean: RefCell::default(),
            late: Cell::new(None),
            waiting: HashMap::new(),
            notes: Rc::default(),
            wake,
            claims,
            front: None,
            bounds: Bounds::default(),
            scale: 1.0,
            shown: true,
            sliding: false,
            away: crate::window_query::is_cloaked(hwnd),
            cloak: CloakWatch::new(hwnd, wake),
            refocus: std::cell::Cell::new(None),
            pointer: Pointer::default(),
            dragged_over: None,
            chosen: Arc::default(),
            gone: Rc::default(),
            language: language.to_string(),
            early: None,
            sheet: page_style::read(&settings.style_sheet).map(|css| page_style::script(Some(&css))),
            profile,
            profiles_gone: Vec::new(),
            apps_to_empty: Vec::new(),
            emptying: Rc::default(),
            extensions_on: true,
            refusals: Refusals::default(),
            ask_at: None,
            refused: std::collections::HashSet::new(),
            extension_queue: Vec::new(),
            site_queue: Vec::new(),
            copying: Rc::default(),
            overlay: None,
            overlay_from: (0, 0),
            overlay_url: String::new(),
            overlay_for: None,
            overlay_probed: false,
            clicked: None,
            clicks: 0,
            overlay_ready: false,
            on_overlay: false,
            inspectors: HashMap::new(),
            on_inspector: false,
            viewports: HashMap::new(),
            whole: None,
            look: None,
            private,
            policy: Rc::new(RefCell::new(settings.clone())),
            middle: Rc::default(),
            profiled: false,
            http_allowed: Rc::default(),
            default_agent: RefCell::new(None),
            says: Rc::new(RefCell::new(said_by(settings, &chrome))),
            chrome,
            backdrop: Rc::new(Cell::new(0xFF_1C1C1E)),
            parked: RefCell::default(),
            environment,
            common,
            previews: Arc::default(),
            covered: None,
            closing: None,
            guard: Guard::default(),
            guard_ready: None,
            upset: Upset::default(),
            held: HashMap::new(),
            cut: Rc::default(),
            kept_out: Rc::default(),
            looks: Rc::default(),
            links: Rc::new(links),
        };
        web.common.post.window_opens(wake, private);
        web.common.packs.window_opens(wake);
        if web.environment.is_some() {
            web.push(Note::Engine(true));
        } else if web.create_environment().is_err() {
            web.failed = true;
            web.push(Note::Engine(false));
        }
        web
    }

    fn push(&self, note: Note) {
        self.notes.borrow_mut().push_back(note);
        self.wake.wake();
    }

    /// What `set` has that the engine, which takes its options as it starts, runs without.
    pub(super) fn waiting(&self, set: &SonariSettings) -> Waiting {
        self.common.started.borrow().as_ref().map_or(Waiting::default(), |started| Waiting::between(started, set))
    }

    fn create_environment(&self) -> windows_core_wv::Result<()> {
        let language = self.language.as_str();
        let options = CoreWebView2EnvironmentOptions::default();
        let now = self.policy.borrow().clone();
        let mut started = self.common.started.borrow_mut();
        let mut set = started.as_ref().unwrap_or(&now).clone();
        let mut folder = data_folder();
        // One folder has one engine, with one set of options. A private window keeps nothing in it,
        // and with options of its own it has a folder apart, whose engine starts with those of now.
        if self.private {
            let own = self.common.started_private.borrow_mut().get_or_insert(now).clone();
            if engine_flags(&own, true) != engine_flags(&set, false) {
                folder.set_file_name("SonariPrivate");
                self.common.private_apart.set(true);
                set = own;
            }
        }
        if !self.common.private_apart.get() || !self.private {
            started.get_or_insert_with(|| set.clone());
        }
        drop(started);
        let flags = if self.private && !self.common.private_apart.get() { engine_flags(&set, false) } else { engine_flags(&set, self.private) };
        // SAFETY: Plain settings on an options object nobody else holds yet.
        unsafe {
            options.set_language(language.to_string());
            options.set_scroll_bar_style(COREWEBVIEW2_SCROLLBAR_STYLE_FLUENT_OVERLAY);
            options.set_additional_browser_arguments(flags);
            if !set.page_language.is_empty() {
                options.set_language(set.page_language.clone());
            }
        }
        // SAFETY: Set before the engine starts, on this thread's options.
        unsafe {
            options.set_are_browser_extensions_enabled(self.extensions_on);
        }
        let options: ICoreWebView2EnvironmentOptions = options.into();
        let notes = self.notes.clone();
        let wake = self.wake;
        let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
            move |result, environment| {
                let made = result.ok().and(environment);
                notes.borrow_mut().push_back(Note::EnvironmentMade(made));
                wake.wake();
                Ok(())
            },
        ));
        let folder = HSTRING::from(folder.as_os_str());
        // SAFETY: Asks the runtime Windows installed for an engine; it answers on this thread.
        unsafe {
            CreateCoreWebView2EnvironmentWithOptions(
                PCWSTR::null(),
                &folder,
                &options,
                &handler,
            )
        }
    }

    /// Whether there is no engine to show pages with.
    pub(super) fn failed(&self) -> bool {
        self.failed
    }

    /// Has every page of this window's profile go by the settings' smallest letters and cookies.
    /// `view` is one of them; without any it waits for the first.
    fn keep_rules(&mut self, view: Option<&ICoreWebView2>) {
        let rules = Rules::of(&self.policy.borrow());
        let profile = match &self.profile {
            _ if self.private && self.common.private_apart.get() => "private".to_string(),
            Some(name) if !self.private => name.clone(),
            _ => "first".to_string(),
        };
        // What a private page goes by is its profile's, in the engine they share.
        if self.common.rules.borrow().get(&profile) == Some(&rules) || self.environment.is_none() {
            return;
        }
        let folder = page_rules::folder();
        if rules.any() || page_rules::installed(&folder, &profile).is_some() {
            if self.private {
                self.with_unseen_page(None, {
                    let profile = profile.clone();
                    move |view, close| match profile_of(view) {
                        Some(engine) => run_rules(engine, profile, rules, close),
                        None => close(),
                    }
                });
            } else if let Some(engine) = view.or_else(|| self.pages.values().next().map(|p| &p.view)).and_then(profile_of) {
                run_rules(engine, profile.clone(), rules, Box::new(|| {}));
            } else {
                return;
            }
        }
        self.common.rules.borrow_mut().insert(profile, rules);
    }

    /// Loads `url` for tab `id`, which has no page, before it is asked for.
    pub(super) fn open_early(&mut self, id: u64, url: &str) {
        if self.failed || self.environment.is_none() || self.pages.contains_key(&id) || self.waiting.contains_key(&id) {
            return;
        }
        self.drop_early(None);
        self.early = Some(Early { id, url: url.to_string(), said: Vec::new() });
        self.begin(id, Start::Url(url.to_string()));
    }

    /// The page loaded before it was asked for goes, unless it is at `but`.
    pub(super) fn drop_early(&mut self, but: Option<&str>) {
        if let Some(early) = self.early.take_if(|early| Some(early.url.as_str()) != but) {
            self.close(early.id);
        }
    }

    fn is_early(&self, id: u64) -> bool {
        self.early.as_ref().is_some_and(|early| early.id == id)
    }

    /// Tab `id` goes to `url`: the page already loaded for it is it now, or goes.
    fn early_becomes(&mut self, id: u64, url: &str) -> bool {
        let Some(early) = self.early.take_if(|early| early.id == id) else {
            return false;
        };
        if early.url != url || !(self.pages.contains_key(&id) || self.waiting.contains_key(&id)) {
            self.close(id);
            return false;
        }
        if self.policy.borrow().sound
            && let Some(view8) = self.view(id).and_then(|view| view.cast::<ICoreWebView2_8>().ok())
        {
            // SAFETY: This thread's page is heard from now on.
            let _ = unsafe { view8.SetIsMuted(false) };
        }
        let mut notes = self.notes.borrow_mut();
        for note in early.said.into_iter().rev() {
            notes.push_front(note);
        }
        drop(notes);
        self.wake.wake();
        true
    }

    /// Keeps what the page loaded early says for when it is asked for. One that asks for something,
    /// or that is no page, goes.
    fn hush_early(&mut self, out: &mut Vec<Note>) {
        let Some(id) = self.early.as_ref().map(|early| early.id) else {
            return;
        };
        let (theirs, others): (Vec<Note>, Vec<Note>) = std::mem::take(out).into_iter().partition(|note| match note {
            Note::DownloadStarted { page, .. } => *page == id,
            note => note_page(note) == Some(id),
        });
        *out = others;
        let asks = |note: &Note| {
            matches!(
                note,
                Note::Ask(_) | Note::Coming { .. } | Note::DownloadStarted { .. } | Note::OpenApp { .. } | Note::CloseAsked { .. } | Note::Crashed { .. } | Note::Failed { .. }
            )
        };
        if theirs.iter().any(asks) {
            self.drop_early(None);
        } else if let Some(early) = self.early.as_mut() {
            early.said.extend(theirs);
        }
    }

    /// What wakes the window.
    pub(super) fn wakes(&self) -> AppWakeHandle {
        self.wake
    }

    /// Opens a page `id` on `url`, as soon as the engine is there.
    pub(super) fn open(&mut self, id: u64, url: &str) {
        if self.early_becomes(id, url) {
            return;
        }
        self.begin(id, Start::Url(url.to_string()));
    }

    /// Asks for the file at `url` with a page nobody sees. Returns its number: what comes of it is
    /// told of that page, which goes once its file is in ([`Web::close`]). `again` says where the
    /// file was going.
    pub(super) fn fetch(&mut self, url: &str, again: Option<Again>) -> u64 {
        // Far from the numbers of the tabs.
        let id = (1 << 62) | self.common.next_key();
        if let Some(again) = again {
            self.common.again.borrow_mut().insert(id, again);
        }
        self.begin(id, Start::Url(url.to_string()));
        id
    }

    fn cookie_manager(&self, id: u64) -> Option<ICoreWebView2CookieManager> {
        // SAFETY: Asks this thread's page for its cookies.
        unsafe { self.view(id)?.cast::<ICoreWebView2_2>().and_then(|v| v.CookieManager()).ok() }
    }

    /// Counts the cookies `url` gets; the answer comes as [`Note::SiteCookies`].
    pub(super) fn count_cookies(&self, id: u64, url: &str) {
        let Some(manager) = self.cookie_manager(id) else {
            return self.push(Note::SiteCookies { id, count: 0 });
        };
        let tell = self.teller_of(id);
        let handler = webview2_com::GetCookiesCompletedHandler::create(Box::new(move |result, list| {
            let mut count = 0u32;
            if result.is_ok()
                && let Some(list) = list
            {
                // SAFETY: The list the engine gave.
                let _ = unsafe { list.Count(&mut count) };
            }
            tell(Note::SiteCookies { id, count: count as usize });
            Ok(())
        }));
        // SAFETY: Asks this thread's profile.
        let _ = unsafe { manager.GetCookies(&HSTRING::from(url), &handler) };
    }

    /// The cookies the profile of page `id` holds for `url`, as a `Cookie` header's value.
    pub(super) fn cookies(&self, id: u64, url: &str, done: impl FnOnce(String) + 'static) {
        let Some(manager) = self.cookie_manager(id) else {
            return done(String::new());
        };
        let mut done = Some(done);
        let handler = webview2_com::GetCookiesCompletedHandler::create(Box::new(move |result, list| {
            let mut pairs = Vec::new();
            if result.is_ok()
                && let Some(list) = list
            {
                let mut count = 0u32;
                // SAFETY: The list the engine gave.
                unsafe {
                    let _ = list.Count(&mut count);
                    for n in 0..count {
                        if let Ok(cookie) = list.GetValueAtIndex(n) {
                            pairs.push(format!("{}={}", read(|out| cookie.Name(out)), read(|out| cookie.Value(out))));
                        }
                    }
                }
            }
            if let Some(done) = done.take() {
                done(pairs.join("; "));
            }
            Ok(())
        }));
        // SAFETY: Asks this thread's profile.
        let _ = unsafe { manager.GetCookies(&HSTRING::from(url), &handler) };
    }

    /// Clears `url`'s site: its cookies, then everything it stored (local storage, caches,
    /// service workers) through the engine's own DevTools method; [`Note::SiteCleared`] after.
    pub(super) fn clear_site_data(&self, id: u64, url: &str) {
        let Some(view) = self.view(id) else {
            return;
        };
        let origin = url
            .split_once("://")
            .map(|(scheme, rest)| format!("{scheme}://{}", rest.split(['/', '?', '#']).next().unwrap_or_default()))
            .unwrap_or_default();
        if let Some(manager) = self.cookie_manager(id) {
            let deleter = manager.clone();
            let handler = webview2_com::GetCookiesCompletedHandler::create(Box::new(move |result, list| {
                if result.is_ok()
                    && let Some(list) = list
                {
                    let mut count = 0u32;
                    // SAFETY: The list the engine gave, its cookies deleted from this profile.
                    unsafe {
                        let _ = list.Count(&mut count);
                        for n in 0..count {
                            if let Ok(cookie) = list.GetValueAtIndex(n) {
                                let _ = deleter.DeleteCookie(&cookie);
                            }
                        }
                    }
                }
                Ok(())
            }));
            // SAFETY: Asks this thread's profile.
            let _ = unsafe { manager.GetCookies(&HSTRING::from(url), &handler) };
        }
        let params = serde_json::json!({"origin": origin, "storageTypes": "all"}).to_string();
        let tell = self.teller_of(id);
        devtools(view, "Storage.clearDataForOrigin", &params, move || tell(Note::SiteCleared { id }));
    }

    /// Sends page `id` a message as JSON (the store's answers).
    pub(super) fn post_json(&self, id: u64, json: &str) {
        if let Some(view) = self.view(id) {
            // SAFETY: A message to this thread's page.
            let _ = unsafe { view.PostWebMessageAsJson(&HSTRING::from(json)) };
        }
    }

    /// The colour every tab shows until it has a page (the interface's background).
    pub(super) fn set_backdrop(&self, argb: u32) {
        if self.backdrop.replace(argb) == argb {
            return;
        }
        for page in self.pages.values().filter(|page| page.bare.get()) {
            put_behind(&page.controller, argb);
        }
    }

    /// Opens `url` (an extension's popup) floating over the page in front, which is at `page`: its
    /// middle under `from.0` and its top at `from.1`. It shows once it knows that page as its tab and has its own size.
    pub(super) fn open_overlay(&mut self, url: &str, from: (i32, i32), page: Option<&str>) {
        self.close_overlay();
        self.overlay_from = from;
        self.overlay = Some(self.hung(OVERLAY_START));
        self.overlay_url = url.to_string();
        self.overlay_for = page.filter(|p| p.starts_with("http")).map(str::to_string);
        self.overlay_probed = false;
        self.overlay_ready = false;
        self.open(OVERLAY, url);
    }

    /// The popup's page loaded. To an extension each page is a window of its own, the popup one
    /// more, so a popup asking for the tab in front finds itself (uBlock Origin then says it is
    /// "not a site"). Chrome's popups take the tab as `tabId` in their address: the first load
    /// asks the extension which tab the page is, and the popup opens again told so.
    fn overlay_loaded(&mut self) {
        if self.clicked.is_some() {
            return self.hand_click();
        }
        if !self.overlay_probed && self.overlay_for.is_some() && !self.overlay_url.contains("tabId=") {
            self.overlay_probed = true;
            if let Some(view) = self.view(OVERLAY) {
                let tell = self.teller();
                let params = serde_json::json!({ "expression": TABS_SCRIPT, "awaitPromise": true, "returnByValue": true });
                ask_devtools(view, "Runtime.evaluate", &params.to_string(), move |json| tell(Note::OverlayTabs(json)));
                return;
            }
        }
        self.overlay_probed = true;
        self.measure_overlay();
    }

    /// The extension answered which tabs it sees: the popup opens again on the page's.
    fn overlay_tabs(&mut self, json: &str) {
        let tabs: Vec<(i64, String, bool)> = serde_json::from_str::<serde_json::Value>(json)
            .ok()
            .and_then(|v| v.pointer("/result/value").cloned())
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        // The page by its address when the extension may read it, else the tab whose window
        // had the focus, else the only one.
        let page = self.overlay_for.clone().unwrap_or_default();
        let same = |url: &str| !url.is_empty() && url.trim_end_matches('/') == page.trim_end_matches('/');
        let tab = tabs
            .iter()
            .find(|t| same(&t.1))
            .or_else(|| tabs.iter().find(|t| t.2))
            .or_else(|| (tabs.len() == 1).then(|| &tabs[0]))
            .map(|t| t.0);
        match tab {
            Some(tab) if self.overlay.is_some() => {
                let join = if self.overlay_url.contains('?') { '&' } else { '?' };
                self.overlay_url = format!("{}{join}tabId={tab}", self.overlay_url);
                let url = HSTRING::from(self.overlay_url.as_str());
                let Some(view) = self.view(OVERLAY) else {
                    return;
                };
                // uBlock Origin reads `tabId`; uBlock Origin Lite and others ask `chrome.tabs`,
                // which the shim answers, set before the popup's own scripts run.
                let shim = HSTRING::from(SHIM_SCRIPT.replace(TAB_MARK, &tab.to_string()));
                let again = view.clone();
                // SAFETY: A script for this thread's popup page, then its address again.
                unsafe {
                    let _ = view.AddScriptToExecuteOnDocumentCreated(
                        &shim,
                        &webview2_com::AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |_, _| {
                            let _ = again.Navigate(&url);
                            Ok(())
                        })),
                    );
                }
            }
            _ => {
                self.measure_overlay();
            }
        }
    }

    pub(super) fn close_overlay(&mut self) {
        let clicked = self.clicked.take().is_some();
        if self.overlay.take().is_some() || clicked {
            self.on_overlay = false;
            self.close(OVERLAY);
        }
    }

    /// Tells extension `id`, which has no popup, that its button was clicked with `page` in front.
    /// The engine has no call for it: a page of the extension's own, never seen, reaches its worker.
    pub(super) fn click_extension(&mut self, id: &str, page: Option<&str>) {
        self.close_overlay();
        self.clicks = self.clicks.wrapping_add(1);
        self.clicked = Some(Click { id: id.to_string(), page: page.unwrap_or_default().to_string(), number: self.clicks, ears: Vec::new() });
        self.open(OVERLAY, &format!("chrome-extension://{id}/manifest.json"));
    }

    /// That page is there: the worker is woken, and told as it comes.
    fn hand_click(&mut self) {
        let (Some(view), tell) = (self.view(OVERLAY).cloned(), self.teller()) else {
            return;
        };
        let Some(click) = self.clicked.as_mut().filter(|click| click.ears.is_empty()) else {
            return;
        };
        let (home, number) = (format!("chrome-extension://{}/", click.id), click.number);
        let script = CLICK_SCRIPT.replace(PAGE_MARK, &serde_json::Value::from(click.page.as_str()).to_string());
        let params = serde_json::json!({ "expression": script, "awaitPromise": true, "returnByValue": true }).to_string();
        let (at, scope, told, answer) = (view.clone(), home.clone(), Cell::new(false), tell.clone());
        click.ears.extend(on_devtools(&view, "Target.attachedToTarget", move |json, _| {
            if let Some(session) = worker_of(&json, &scope).filter(|_| !told.replace(true)) {
                let tell = answer.clone();
                ask_frame_devtools(&at, &session, "Runtime.evaluate", &params, move |json| {
                    let said = serde_json::from_str::<serde_json::Value>(&json).unwrap_or_default();
                    tell(Note::ClickHeard { number, heard: said["result"]["value"] == true });
                });
            }
        }));
        // Only a worker that is awake is told of, and only as it is asked.
        let (at, scope, asked) = (view.clone(), home.clone(), Cell::new(false));
        click.ears.extend(on_devtools(&view, "ServiceWorker.workerVersionUpdated", move |json, _| {
            if is_awake(&json, &scope) && !asked.replace(true) {
                let all = serde_json::json!({ "autoAttach": true, "waitForDebuggerOnStart": false, "flatten": true });
                devtools(&at, "Target.setAutoAttach", &all.to_string(), || {});
            }
        }));
        devtools(&view, "ServiceWorker.enable", "{}", || {});
        devtools(&view, "ServiceWorker.startWorker", &serde_json::json!({ "scopeURL": home }).to_string(), || {});
        // One whose worker never comes is not waited for.
        let wait = serde_json::json!({ "expression": format!("new Promise((done) => setTimeout(done, {CLICK_WAIT}))"), "awaitPromise": true });
        ask_devtools(&view, "Runtime.evaluate", &wait.to_string(), move |_| tell(Note::ClickHeard { number, heard: false }));
    }

    /// The extension was told, or could not be: the page goes. Gives the one that listens for none.
    fn click_heard(&mut self, number: u32, heard: bool) -> Option<Note> {
        let click = self.clicked.take_if(|click| click.number == number)?;
        self.close(OVERLAY);
        (!heard).then_some(Note::ExtensionDeaf(click.id))
    }

    /// Where an extension's popup is, once it is to be seen.
    pub(super) fn popup_shown(&self) -> Option<Bounds> {
        self.overlay.filter(|_| self.overlay_ready && self.visible())
    }

    pub(super) fn overlay(&self) -> Option<Bounds> {
        self.overlay
    }

    /// The popup's page is `width` by `height` CSS pixels: it takes that size, and is there to be
    /// seen.
    fn fit_overlay(&mut self, width: i32, height: i32) {
        if self.overlay.is_some() {
            self.overlay = Some(self.hung((width, height)));
            self.overlay_ready = true;
        }
        self.place();
    }

    /// Where a popup of `size` CSS pixels goes, from what it hangs from.
    fn hung(&self, size: (i32, i32)) -> Bounds {
        hung_from(self.overlay_from, size, self.bounds, self.scale.max(0.5))
    }

    /// Asks the popup's page its size, once it is drawn.
    fn measure_overlay(&self) {
        let Some(view) = self.view(OVERLAY) else {
            return;
        };
        let tell = self.teller();
        let script = HSTRING::from(FIT_SCRIPT);
        // SAFETY: Runs a script on this thread's popup page.
        let _ = unsafe {
            view.ExecuteScript(
                &script,
                &webview2_com::ExecuteScriptCompletedHandler::create(Box::new(move |result, json| {
                    let size = result.is_ok().then(|| serde_json::from_str::<[i32; 2]>(&json).ok()).flatten();
                    // One that does not say its size shows at the one it began with.
                    let (width, height) = size.map_or(OVERLAY_START, |[w, h]| (w, h));
                    tell(Note::OverlaySize { width, height });
                    Ok(())
                })),
            )
        };
    }

    /// Asks or changes the engine's extensions. The profile they belong to comes with a page:
    /// with none open yet, a hidden one is made.
    pub(super) fn extensions(&mut self, op: ExtensionOp) {
        // A private window leaves extensions out, as Chrome does.
        if self.private {
            return;
        }
        let profile = self.pages.values().find_map(|p| profile_of(&p.view));
        match profile {
            Some(profile) => run_extension(profile, op, self.teller()),
            None => {
                self.extension_queue.push(op);
                // A page on its way brings the profile; a hidden one only when none is.
                if self.waiting.is_empty() {
                    self.open(SERVICE_PAGE, "about:blank");
                }
            }
        }
    }

    /// Asks what a site keeps, or clears it. False in a private window, whose pages have a
    /// profile of their own: what they keep goes with it.
    pub(super) fn ask_site(&mut self, ask: SiteAsk) -> bool {
        if self.private {
            return false;
        }
        match self.pages.values().next() {
            Some(page) => site_data::run(&page.view, ask, self.teller()),
            None => {
                self.site_queue.push(ask);
                if self.waiting.is_empty() {
                    self.open(SERVICE_PAGE, "about:blank");
                }
            }
        }
        true
    }

    fn run_extension_queue(&mut self, view: &ICoreWebView2) {
        for ask in std::mem::take(&mut self.site_queue) {
            site_data::run(view, ask, self.teller());
        }
        if self.extension_queue.is_empty() {
            return;
        }
        if let Some(profile) = profile_of(view) {
            for op in std::mem::take(&mut self.extension_queue) {
                run_extension(profile.clone(), op, self.teller());
            }
        }
    }

    /// Has the pages kept from what `wanted` says; [`Note::Guarding`] tells when they are.
    pub(super) fn keep_out(&mut self, wanted: Wanted) {
        self.guard.want(wanted, self.private, self.wake);
        if !self.private {
            self.guard.look_after_lists(self.wake);
        }
    }

    /// Has the app told of what page `id` is kept from, and the page and its frames given what the
    /// lists say of their sites. The page's own log says what was stopped, and that of each frame
    /// of another site, which the engine runs apart.
    fn hear_trackers(&self, id: u64, view: &ICoreWebView2, line: &Line) -> (Vec<ICoreWebView2DevToolsProtocolEventReceiver>, Heard, Option<Giver>) {
        let heard = Heard::default();
        if id == SERVICE_PAGE || id == OVERLAY {
            return (Vec::new(), heard, None);
        }
        let giver = Giver::new(self.looks.clone(), self.says.clone());
        let mut token = 0i64;
        // SAFETY: Event registrations on this thread's page.
        unsafe {
            let (tell, begun, gives) = (line.teller(), heard.clone(), giver.clone());
            let _ = view.add_ContentLoading(
                &webview2_com::ContentLoadingEventHandler::create(Box::new(move |view, args| {
                    begun.clear();
                    if let Some(view) = view {
                        gives.begins(&view);
                    }
                    tell(Note::Began { id, failed: args.is_some_and(|args| read_bool(|out| args.IsErrorPage(out))) });
                    Ok(())
                })),
                &mut token,
            );
            let (gives, way) = (giver.clone(), line.clone());
            let _ = view.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |view, args| {
                    if let (Some(view), Some(args)) = (view, args) {
                        let url = read(|out| args.Uri(out));
                        gives.darken(&view, way.policy(|set| darkens(set, &url)));
                        gives.sets_off(&view, &url);
                    }
                    Ok(())
                })),
                &mut token,
            );
            let gives = giver.clone();
            let _ = view.add_FrameNavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |view, args| {
                    if let (Some(view), Some(args)) = (view, args) {
                        gives.frame_sets_off(&view, &read(|out| args.Uri(out)));
                    }
                    Ok(())
                })),
                &mut token,
            );
        }
        let private = self.private;
        let mut kept = Vec::new();
        if private {
            self.answer_trackers(id, view, heard.clone(), line);
        } else {
            let (tell, log) = (line.teller(), heard.clone());
            kept.extend(on_devtools(view, "Log.entryAdded", move |json, _| {
                if let Some(what) = log.stopped(&json) {
                    tell(Note::Blocked { id, what });
                }
            }));
            devtools(view, "Log.enable", "{}", || {});
        }
        let (frames, gives) = (view.clone(), giver.clone());
        kept.extend(on_devtools(view, "Target.attachedToTarget", move |json, from| {
            if let Some(session) = guard::session(&json) {
                match page_looks::born(&json) {
                    Born::Frame => {
                        if !private {
                            frame_devtools(&frames, &session, "Log.enable", "{}", || {});
                        }
                        gives.frame_born(&frames, &session);
                    }
                    Born::Worker => gives.worker_born(&frames, &session),
                    Born::Other => return page_looks::let_pass(&frames, &from, &session),
                }
                page_looks::let_go(&frames, &session, gives.has_any());
            }
        }));
        let gives = giver.clone();
        kept.extend(on_devtools(view, "Target.detachedFromTarget", move |json, _| {
            if let Some(session) = guard::session(&json) {
                gives.frame_gone(&session);
            }
        }));
        page_looks::hear_born(view, giver.has_any());
        (kept, heard, Some(giver))
    }

    /// Answers what a private page asks of trackers and for ads.
    fn answer_trackers(&self, id: u64, view: &ICoreWebView2, heard: Heard, line: &Line) {
        let (Some(environment), Ok(filters)) = (self.environment.clone(), view.cast::<ICoreWebView2_22>()) else {
            return;
        };
        let (line, tell) = (line.clone(), line.teller());
        let mut token = 0i64;
        // A page itself is never stopped, only its frames. The engine asks for a frame's document
        // even as the frame is told not to go there, and the request says what it is for only when
        // it is a secure one: so what was stopped here is kept for when it comes.
        let (way, tells, log) = (line.clone(), line.teller(), heard.clone());
        let stopped = Rc::new(RefCell::new(None::<String>));
        let frame_stopped = stopped.clone();
        let frame = NavigationStartingEventHandler::create(Box::new(move |view, args| {
            if let (Some(view), Some(args)) = (view, args) {
                // SAFETY: Reads and answers what the engine handed this callback.
                unsafe {
                    let (url, page) = (read(|out| args.Uri(out)), read(|out| view.Source(out)));
                    if way.owner().kept_out.borrow().stops(&url, &page, "sub_frame").is_some() && args.SetCancel(true).is_ok() {
                        if let Some(what) = log.what(&url) {
                            tells(Note::Blocked { id, what });
                        }
                        frame_stopped.replace(Some(url));
                    }
                }
            }
            Ok(())
        }));
        // SAFETY: Resource filters and handlers on this thread's page.
        unsafe {
            let _ = view.add_FrameNavigationStarting(&frame, &mut token);
            for (kind, _) in ANSWERED {
                let _ = filters.AddWebResourceRequestedFilterWithRequestSourceKinds(
                    windows_core_wv::w!("*"),
                    kind,
                    COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL,
                );
            }
            let _ = view.add_WebResourceRequested(
                &webview2_com::WebResourceRequestedEventHandler::create(Box::new(move |sender, args| {
                    let (Some(view), Some(args)) = (sender, args) else {
                        return Ok(());
                    };
                    let request = args.Request();
                    let url = request.as_ref().map(|request| read(|out| request.Uri(out))).unwrap_or_default();
                    let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
                    let _ = args.ResourceContext(&mut context);
                    let Some((_, kind)) = ANSWERED.into_iter().find(|(theirs, _)| *theirs == context) else {
                        return Ok(());
                    };
                    // As the window it is in by now has it.
                    let kept_out = line.owner().kept_out;
                    if kind == "sub_frame" {
                        let told = stopped.borrow_mut().take_if(|theirs| *theirs == url).is_some();
                        if told || request.is_ok_and(|request| for_a_frame(&request)) && kept_out.borrow().stops(&url, &read(|out| view.Source(out)), kind).is_some() {
                            let _ = answer(&environment, &args, Instead::Nothing);
                        }
                        return Ok(());
                    }
                    let page = read(|out| view.Source(out));
                    if let Some(with) = kept_out.borrow().stops(&url, &page, kind)
                        && answer(&environment, &args, with).is_ok()
                        && let Some(what) = heard.what(&url)
                    {
                        tell(Note::Blocked { id, what });
                    }
                    Ok(())
                })),
                &mut token,
            );
        }
    }

    /// Hands the engine the rules that are ready, once there is a page (`view`, or one of those
    /// open) to tell the profile by.
    fn run_guard(&mut self, view: Option<&ICoreWebView2>) {
        if let Some(mut ready) = self.guard.ready(self.private, self.wake) {
            self.looks.replace(ready.table.take().map(Rc::new));
            for page in self.pages.values() {
                if let Some(giver) = &page.giver {
                    giver.table_changed(&page.view);
                    page_looks::hear_born(&page.view, giver.has_any());
                }
            }
            self.kept_out.replace(ready.wanted.clone());
            if self.private {
                // The engine runs no extension in private pages: their requests are answered here.
                self.push(Note::Guarding { on: ready.on(), wanted: ready.wanted });
                return;
            }
            self.guard_ready = Some(ready);
        }
        if self.guard_ready.is_none() {
            return;
        }
        let profile = view.or_else(|| self.pages.values().next().map(|p| &p.view)).and_then(profile_of);
        if let Some(profile) = profile
            && let Some(ready) = self.guard_ready.take()
        {
            self.upset.begins();
            let tell = self.teller();
            let wanted = ready.wanted.clone();
            run_guard(profile, ready, move |on| tell(Note::Guarding { on, wanted: wanted.clone() }));
        }
    }

    /// This window, for its pages to reach.
    fn owner(&self) -> Owner {
        Owner {
            hwnd: self.hwnd,
            notes: self.notes.clone(),
            wake: self.wake,
            policy: self.policy.clone(),
            http_allowed: self.http_allowed.clone(),
            backdrop: self.backdrop.clone(),
            middle: self.middle.clone(),
            chosen: self.chosen.clone(),
            kept_out: self.kept_out.clone(),
            cut: self.cut.clone(),
            links: self.links.clone(),
        }
    }

    /// The app this window is of, as it is now.
    pub(super) fn set_app(&self, app: &WebApp) {
        *self.links.own.borrow_mut() = Some(app.clone());
    }

    /// Tells what page `id` answers later to the window it is in by then.
    pub(super) fn teller_of(&self, id: u64) -> impl Fn(Note) + Clone + 'static + use<> {
        let line = self.pages.get(&id).map_or_else(|| Line::new(self.owner()), |page| page.line.clone());
        line.teller()
    }

    fn teller(&self) -> impl Fn(Note) + Clone + 'static + use<> {
        let notes = self.notes.clone();
        let wake = self.wake;
        move |note: Note| {
            notes.borrow_mut().push_back(note);
            wake.wake();
        }
    }

    /// Opens page `id` as the one `popup` asked for.
    pub(super) fn open_popup(&mut self, id: u64, popup: Popup) {
        self.begin(id, Start::Popup(popup));
    }

    /// Page `id`, just opened, starts with `post` in place of its address.
    pub(super) fn send_first(&mut self, id: u64, post: Post) {
        if let Some(start) = self.waiting.get_mut(&id).or_else(|| self.held.get_mut(&id)) {
            *start = Start::Post(post);
        }
    }

    /// Sends the new page `view` where it is to start.
    fn go(&self, view: &ICoreWebView2, giver: Option<&Giver>, start: Start) -> windows_core_wv::Result<()> {
        // SAFETY: Navigates this thread's page, or hands it to the page that asked for it.
        unsafe {
            match start {
                Start::Url(url) => {
                    self.give(giver, view, &url);
                    view.Navigate(&HSTRING::from(url.as_str()))
                }
                Start::Popup(popup) => {
                    self.give(giver, view, &popup.url);
                    // The engine compares the profiles of the two pages. A closed one has none, and
                    // the engine reads it all the same: all of Sonari would end there.
                    let both = profile_of(view).is_some() && popup.asker.as_ref().and_then(profile_of).is_some();
                    if both {
                        let _ = popup.args.SetNewWindow(view);
                    }
                    let _ = popup.args.SetHandled(true);
                    let _ = popup.deferral.Complete();
                    if both { Ok(()) } else { view.Navigate(&HSTRING::from(goes_alone(&popup.url))) }
                }
                Start::Post(post) => self
                    .send(view, &post)
                    .ok_or_else(|| windows_core_wv::Error::from_hresult(windows_core_wv::HRESULT(0x8000_4005_u32 as i32))),
            }
        }
    }

    /// Has `view` given what is its at `url` before it sets off: in a new page the engine says so
    /// too late.
    fn give(&self, giver: Option<&Giver>, view: &ICoreWebView2, url: &str) {
        if let Some(giver) = giver {
            giver.sets_off(view, url);
        }
    }

    /// Sends `post` from `view`, which shows the answer.
    fn send(&self, view: &ICoreWebView2, post: &Post) -> Option<()> {
        let stream = image::stream_of(&post.body)?;
        let body = image::to_wv(&stream)?;
        let environment: ICoreWebView2Environment2 = self.environment.as_ref()?.cast().ok()?;
        let headers = HSTRING::from(format!("Content-Type: {}", post.kind));
        // SAFETY: A request made by this thread's engine, for its own page.
        unsafe {
            let request = environment
                .CreateWebResourceRequest(&HSTRING::from(post.url.as_str()), windows_core_wv::w!("POST"), &body, &headers)
                .ok()?;
            view.cast::<ICoreWebView2_2>().ok()?.NavigateWithWebResourceRequest(&request).ok()
        }
    }

    /// Has the address one step back (or `forward`) in page `id`'s history come as
    /// [`Note::Beside`].
    pub(super) fn ask_step(&self, id: u64, forward: bool, front: bool) {
        let Some(view) = self.view(id) else {
            return;
        };
        let tell = self.teller_of(id);
        ask_devtools(view, "Page.getNavigationHistory", "{}", move |answer| {
            if let Some(url) = super::middle::step_address(&answer, forward) {
                tell(Note::Beside { url, front });
            }
        });
    }

    /// Asks page `id` what app it would be; it comes as [`Note::Offer`].
    pub(super) fn ask_offer(&self, id: u64) {
        let Some(view) = self.view(id).cloned() else {
            return;
        };
        let tell = self.teller_of(id);
        let again = view.clone();
        let handler = webview2_com::ExecuteScriptCompletedHandler::create(Box::new(move |_, head| {
            let tell = tell.clone();
            ask_devtools(&again, "Page.getAppManifest", "{}", move |manifest| tell(Note::Offer { id, head, manifest }));
            Ok(())
        }));
        // SAFETY: Runs a script on this thread's page.
        let _ = unsafe { view.ExecuteScript(&HSTRING::from(OFFER_SCRIPT), &handler) };
    }

    /// Gets the icon at `url` as page `id` would; it comes as [`Note::OfferIcon`].
    pub(super) fn get_icon(&self, id: u64, url: &str) {
        let (tell, url) = (self.teller_of(id), url.to_string());
        if let Some(found) = picture::from_data(&url) {
            return tell(Note::OfferIcon { id, url, bytes: Some(found.bytes) });
        }
        let Some(view) = self.view(id).cloned() else {
            return tell(Note::OfferIcon { id, url, bytes: None });
        };
        let again = view.clone();
        ask_devtools(&view, "Page.getFrameTree", "{}", move |tree| {
            let Some((frame, _)) = picture::find(&tree, "") else {
                return tell(Note::OfferIcon { id, url, bytes: None });
            };
            let asked = url.clone();
            get_again(&again, &frame, &asked, move |bytes| tell(Note::OfferIcon { id, url, bytes }));
        });
    }

    /// Reads the picture at `source` as page `id` already has it; it comes as [`Note::Picture`].
    pub(super) fn read_picture(&self, id: u64, source: &str, want: Want) {
        let tell = self.teller_of(id);
        let source = source.to_string();
        if let Some(found) = picture::from_data(&source) {
            return tell(Note::Picture { id, source, want, picture: Some(found) });
        }
        let Some(view) = self.view(id).cloned() else {
            return tell(Note::Picture { id, source, want, picture: None });
        };
        let asked = source.clone();
        // The page's own copy, through DevTools' Page domain: on only for as long as it takes, or as
        // the Web Inspector needs it.
        let held = self.is_inspected(id);
        let off = move |view: &ICoreWebView2| {
            if !held {
                devtools(view, "Page.disable", "{}", || ());
            }
        };
        let again = view.clone();
        ask_devtools(&view, "Page.enable", "{}", move |_| {
            let last = again.clone();
            ask_devtools(&again, "Page.getResourceTree", "{}", move |tree| {
                let done = move |bytes: Option<Vec<u8>>, mime: String| {
                    let picture = bytes.map(|bytes| Picture { mime: picture::kind_of(&bytes, &mime), bytes });
                    tell(Note::Picture { id, source, want, picture });
                };
                let Some((frame, mime)) = picture::find(&tree, &asked) else {
                    off(&last);
                    return done(None, String::new());
                };
                let params = serde_json::json!({"frameId": frame, "url": asked}).to_string();
                let end = last.clone();
                ask_devtools(&last, "Page.getResourceContent", &params, move |answer| {
                    off(&end);
                    match picture::content(&answer) {
                        Some(bytes) => done(Some(bytes), mime),
                        // Not kept: the engine gets it again, as the page would.
                        None if asked.starts_with("http") => get_again(&end, &frame, &asked, move |bytes| done(bytes, mime)),
                        None => done(None, mime),
                    }
                });
            });
        });
    }

    fn begin(&mut self, id: u64, start: Start) {
        if self.failed {
            // There was no engine. Whoever asks again wants to know whether there is one now.
            self.extensions_on = true;
            self.failed = self.create_environment().is_err();
            if self.failed {
                return;
            }
        }
        let asked = self.environment.is_some();
        self.waiting.insert(id, start);
        if asked {
            self.create_page(id);
        }
    }

    fn create_page(&mut self, id: u64) {
        let Some(environment) = self.environment.clone() else {
            return;
        };
        let notes = self.notes.clone();
        let wake = self.wake;
        let gone = self.gone.clone();
        let parent = wv_hwnd(self.hwnd);
        let asked = if self.host.is_some() {
            let handler = CreateCoreWebView2CompositionControllerCompletedHandler::create(
                Box::new(move |result, composition: Option<ICoreWebView2CompositionController>| {
                    let composition = result.ok().and(composition);
                    let controller: Option<ICoreWebView2Controller> = composition.as_ref().and_then(|c| c.cast().ok());
                    if gone.get() {
                        return close_unseen(controller);
                    }
                    notes.borrow_mut().push_back(Note::PageMade {
                        id,
                        controller,
                        composition,
                    });
                    wake.wake();
                    Ok(())
                }),
            );
            match self.page_options(&environment, id) {
                // SAFETY: Asks for a private page drawn into a visual of this window.
                Some((env, options)) => unsafe {
                    env.CreateCoreWebView2CompositionControllerWithOptions(
                        parent, &options, &handler,
                    )
                },
                None => environment
                    .cast::<ICoreWebView2Environment3>()
                    // SAFETY: Asks for a page drawn into a visual of this thread's window.
                    .and_then(|env| unsafe {
                        env.CreateCoreWebView2CompositionController(parent, &handler)
                    }),
            }
        } else {
            let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
                move |result, controller| {
                    let controller = result.ok().and(controller);
                    if gone.get() {
                        return close_unseen(controller);
                    }
                    notes.borrow_mut().push_back(Note::PageMade {
                        id,
                        controller,
                        composition: None,
                    });
                    wake.wake();
                    Ok(())
                },
            ));
            match self.page_options(&environment, id) {
                // SAFETY: Asks for a private page in a child window of this window.
                Some((env, options)) => unsafe {
                    env.CreateCoreWebView2ControllerWithOptions(parent, &options, &handler)
                },
                // SAFETY: Asks for a page in a child window of this thread's window.
                None => unsafe { environment.CreateCoreWebView2Controller(parent, &handler) },
            }
        };
        if asked.is_err()
            && let Some(start) = self.waiting.remove(&id)
            && !self.is_asked_again(id, start)
        {
            self.push(Note::Failed { id });
        }
    }

    /// Page `id` was refused: whether it is asked for again. An engine on its way out does that,
    /// the one of the Sonari before this one or one that just ended.
    fn is_asked_again(&mut self, id: u64, start: Start) -> bool {
        // The page that opened a pop-up is not there to be asked again.
        if matches!(start, Start::Popup(_)) || !self.ask_later() {
            return false;
        }
        self.waiting.insert(id, start);
        self.refused.insert(id);
        if self.pages.is_empty() {
            self.environment = None;
            // The new one is told anew where files go, and what is kept out.
            self.profiled = false;
            self.common.engines.borrow_mut().remove(&self.private);
        }
        true
    }

    /// What the engine refused is asked for again in a while. False once that was done enough.
    fn ask_later(&mut self) -> bool {
        if self.ask_at.is_some() {
            return true;
        }
        let Some(after) = self.refusals.another() else {
            return false;
        };
        self.ask_at = Some(Instant::now() + after);
        self.wake_in(after + Duration::from_millis(5));
        true
    }

    /// Asks again for what the engine refused, when it is time.
    fn ask_again(&mut self) {
        if self.ask_at.is_none_or(|at| Instant::now() < at) {
            return;
        }
        self.ask_at = None;
        if self.environment.is_none() {
            // Every page that waits is asked for once it is there.
            if self.create_environment().is_err() {
                self.give_up();
            }
            return;
        }
        for id in std::mem::take(&mut self.refused) {
            if self.waiting.contains_key(&id) {
                self.create_page(id);
            }
        }
    }

    /// There is no engine to show pages with.
    fn give_up(&mut self) {
        self.failed = true;
        self.waiting.clear();
        self.push(Note::Engine(false));
    }

    /// The options of a page of this window's: private, or of a profile besides the engine's own.
    fn page_options(
        &self,
        environment: &ICoreWebView2Environment,
        id: u64,
    ) -> Option<(ICoreWebView2Environment10, ICoreWebView2ControllerOptions)> {
        if tab_of(id).is_some() {
            return self.inspector_options(environment);
        }
        if !self.private && self.profile.is_none() {
            return None;
        }
        let (env, options) = new_options(environment)?;
        // SAFETY: Plain settings on a new options object.
        unsafe {
            match &self.profile {
                _ if self.private => options.SetIsInPrivateModeEnabled(true).ok()?,
                Some(profile) => options.SetProfileName(&HSTRING::from(profile.as_str())).ok()?,
                None => {}
            }
        }
        Some((env, options))
    }

    /// The pages made from now on are of `profile`: those there are, which nobody sees, go.
    pub(super) fn wear_profile(&mut self, profile: Option<String>) {
        if self.profile == profile {
            return;
        }
        self.profile = profile;
        self.profiled = false;
        self.early = None;
        for (_, page) in self.pages.drain() {
            Self::release(page);
        }
        // One on its way is closed as it comes.
        self.waiting.clear();
        self.site_queue.clear();
        self.extension_queue.clear();
    }

    /// The engine forgets `profile` and all that was kept in it, once it runs.
    pub(super) fn delete_profile(&mut self, profile: String) {
        self.profiles_gone.push(profile);
        self.run_profiles_gone();
    }

    /// What `app` keeps goes, once the engine runs.
    pub(super) fn empty_app(&mut self, app: &WebApp) {
        let shared = app.engine_name().is_none();
        let engine = super::engine_profile(Some(app), app.profile());
        let site = shell_core::sonari::settings::site_key(&app.url);
        if shared && site.is_none() {
            // With no site to tell its own by, nothing of a login it shares is touched.
            return;
        }
        self.apps_to_empty.push((app.id.clone(), engine, site.filter(|_| shared)));
        self.run_profiles_gone();
    }

    /// The page that emptied app `id`'s data goes.
    pub(super) fn close_emptied(&self, id: &str) {
        let close = self.emptying.borrow_mut().remove(id);
        if let Some(close) = close {
            close();
        }
    }

    pub(super) fn is_running(&self) -> bool {
        self.environment.is_some()
    }

    fn run_profiles_gone(&mut self) {
        if !self.is_running() {
            return;
        }
        for (id, engine, site) in std::mem::take(&mut self.apps_to_empty) {
            let (tell, emptying) = (self.teller(), self.emptying.clone());
            self.with_unseen_page(engine.as_deref(), move |view, close| {
                // Closed in the window's own time: never from inside a call of the page that closes.
                emptying.borrow_mut().insert(id.clone(), close);
                let of = site.clone();
                let done = move || tell(Note::AppEmptied { id: id.clone(), site: of.clone() });
                match site {
                    Some(site) => site_data::run(view, SiteAsk::Empty(site), move |_| done()),
                    None => site_data::clear_all(view, done),
                }
            });
        }
        for name in std::mem::take(&mut self.profiles_gone) {
            // Only a page of it reaches it: it closes with all the others of the profile.
            self.with_unseen_page(Some(&name), |view, close| {
                // SAFETY: This thread's page, which nobody sees, and its profile.
                let deleted = unsafe {
                    let profile = view.cast::<ICoreWebView2_13>().and_then(|view| view.Profile());
                    profile.and_then(|profile| profile.cast::<ICoreWebView2Profile8>()).and_then(|profile| profile.Delete())
                };
                if deleted.is_err() {
                    close();
                }
            });
        }
    }

    /// Gives `then` a page of `profile`, or of the engine's first, that nobody sees, and what
    /// closes it.
    fn with_unseen_page(&self, profile: Option<&str>, then: impl FnOnce(&ICoreWebView2, Box<dyn FnOnce()>) + 'static) {
        let Some((env, options)) = self.environment.as_ref().and_then(new_options) else {
            return;
        };
        let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |result, controller: Option<ICoreWebView2Controller>| {
            let Some(controller) = result.ok().and(controller) else {
                return Ok(());
            };
            // SAFETY: This thread's page, just made.
            match unsafe { controller.CoreWebView2() } {
                Ok(view) => then(&view, Box::new(move || {
                    let _ = close_unseen(Some(controller));
                })),
                Err(_) => close_unseen(Some(controller))?,
            }
            Ok(())
        }));
        // SAFETY: Asks for a page of that profile, never shown, in this window.
        let _ = unsafe {
            let named = profile.map_or(Ok(()), |name| options.SetProfileName(&HSTRING::from(name)));
            named.and_then(|()| env.CreateCoreWebView2ControllerWithOptions(wv_hwnd(self.hwnd), &options, &handler))
        };
    }

    /// What the pages said since the last time, with the engine's own work done first.
    pub(super) fn take_notes(&mut self) -> Vec<Note> {
        inspector::apart::sweep();
        if self.cloak.as_ref().is_some_and(CloakWatch::heard) {
            self.sync_away();
        }
        self.start_chosen();
        self.start_offered();
        self.run_guard(None);
        self.ask_again();
        let mut out = Vec::new();
        self.take_own_news(&mut out);
        if let Ok(mut previews) = self.previews.lock() {
            out.extend(previews.drain(..).map(|(id, image)| Note::Preview { id, image: Some(image) }));
        }
        loop {
            let Some(note) = self.notes.borrow_mut().pop_front() else {
                break;
            };
            // The popup's page is no tab: what it says stays here, but for its size and its end.
            if note_page(&note) == Some(OVERLAY) {
                match note {
                    Note::Finished { .. } => self.overlay_loaded(),
                    Note::CloseAsked { .. } | Note::Crashed { .. } => {
                        self.close_overlay();
                        out.push(Note::OverlayClosed);
                    }
                    Note::Ask(ask) => out.push(Note::Ask(ask)),
                    _ => {}
                }
                continue;
            }
            let Some(note) = self.inspector_note(note, &mut out) else {
                continue;
            };
            if let Note::OverlaySize { width, height } = note {
                self.fit_overlay(width, height);
                continue;
            }
            if let Note::ClickHeard { number, heard } = note {
                out.extend(self.click_heard(number, heard));
                continue;
            }
            if let Note::OverlayTabs(json) = note {
                self.overlay_tabs(&json);
                continue;
            }
            match note {
                // Refused: the engine of the Sonari before this one still ends, with other options.
                Note::EnvironmentMade(None) if self.extensions_on && self.ask_later() => {}
                Note::EnvironmentMade(None) if self.extensions_on => {
                    // It does not end: a window of an older Sonari holds this profile without
                    // extensions. Join it, without them, rather than not start.
                    self.extensions_on = false;
                    if self.create_environment().is_err() {
                        self.failed = true;
                        self.waiting.clear();
                        out.push(Note::Engine(false));
                    }
                }
                Note::EnvironmentMade(environment) => {
                    let ok = environment.is_some();
                    if let Some(made) = &environment {
                        self.common.engines.borrow_mut().insert(self.private, made.clone());
                    }
                    self.environment = environment;
                    self.failed = !ok;
                    self.refused.clear();
                    self.run_profiles_gone();
                    if ok {
                        let ids: Vec<u64> = self.waiting.keys().copied().collect();
                        for id in ids {
                            self.create_page(id);
                        }
                    } else {
                        self.waiting.clear();
                    }
                    out.push(Note::Engine(ok));
                }
                Note::PageMade {
                    id,
                    controller,
                    composition,
                } => {
                    let start = self.waiting.remove(&id);
                    match (controller, start) {
                        (Some(controller), Some(start)) => {
                            let again = match &start {
                                Start::Url(url) => Some(Start::Url(url.clone())),
                                _ => None,
                            };
                            if self.adopt(id, controller, composition, start).is_ok() {
                                self.refusals.end();
                            } else if !again.is_some_and(|start| self.is_asked_again(id, start)) {
                                self.page_failed(id, &mut out);
                            }
                        }
                        // The tab was closed meanwhile.
                        (Some(controller), None) => {
                            // SAFETY: Releases a page nobody shows.
                            let _ = unsafe { controller.Close() };
                        }
                        (None, start) => {
                            if !start.is_some_and(|start| self.is_asked_again(id, start)) {
                                self.page_failed(id, &mut out);
                            }
                        }
                    }
                }
                Note::Cursor => {
                    self.refresh_cursor();
                    out.push(Note::Cursor);
                }
                Note::CursorSaid { id, by, said } => {
                    if let Some(page) = self.page_mut(id) {
                        match said {
                            Said::Taken | Said::Free => {
                                if page.cursor_ask.hear(by, said) {
                                    out.push(Note::Cursor);
                                }
                            }
                            _ if !page.cursor_hidden => {}
                            Said::Shown => {
                                page.cursor_hidden = false;
                                self.inspector_cursors();
                                out.push(Note::Cursor);
                            }
                            Said::InFrame => page.cursor_ask.ask_frames(),
                        }
                    }
                }
                Note::Starting { id } => {
                    self.upset.forget(id);
                    out.push(Note::Starting { id });
                }
                Note::Finished { id, ok, status, http } => {
                    let url = self.cut.borrow_mut().remove(&id);
                    if url.is_some_and(|url| self.upset.cut(id, url)) {
                        let wake = self.wake;
                        std::thread::spawn(move || {
                            std::thread::sleep(MAY_BE_A_FILE);
                            wake.wake();
                        });
                    } else {
                        out.push(Note::Finished { id, ok, status, http });
                    }
                }
                Note::Coming { id, request, ref url, .. } if self.upset.is_twice(id, url, Instant::now()) => {
                    self.answer(request, Answer::Cancel);
                }
                Note::Coming { id, .. } | Note::DownloadStarted { page: id, .. } => {
                    // What was cut came, as a file: asked for again it would come twice.
                    if self.upset.forget(id) {
                        let status = COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED.0;
                        out.push(Note::Finished { id, ok: false, status, http: 0 });
                    }
                    out.push(note);
                }
                Note::Guarding { wanted, on } => {
                    self.upset.ends();
                    if !on && wanted.on() && !self.private {
                        self.guard.refused(self.wake);
                    }
                    // The answer to an earlier wish says nothing: a later one is on its way.
                    if self.guard.answered(&wanted) {
                        out.push(Note::Guarding { wanted, on });
                    }
                }
                other => out.push(other),
            }
        }
        for (id, page) in &self.pages {
            out.extend(page.heard.late().into_iter().map(|what| Note::Blocked { id: *id, what }));
        }
        for (id, url) in self.upset.due(Instant::now()) {
            // Its tab may be closed by now: that is no reason to open it again.
            if self.pages.contains_key(&id) {
                self.navigate(id, &url);
            }
        }
        if !self.guard.holds_pages() {
            for (id, start) in std::mem::take(&mut self.held) {
                if self.pages.get(&id).is_some_and(|page| self.go(&page.view, page.giver.as_ref(), start).is_err()) {
                    out.push(Note::Failed { id });
                }
            }
        }
        self.hush_early(&mut out);
        out
    }

    fn adopt(
        &mut self,
        id: u64,
        controller: ICoreWebView2Controller,
        composition: Option<ICoreWebView2CompositionController>,
        start: Start,
    ) -> windows_core_wv::Result<()> {
        if let Some(tab) = tab_of(id) {
            return self.adopt_inspector(tab, controller, composition);
        }
        // SAFETY: Every call below is on the controller WebView2 just made on this thread.
        let view = unsafe { controller.CoreWebView2() }?;
        let visual = match (&composition, &self.host) {
            (Some(composition), Some(host)) => Some(hang(composition, host)?),
            _ => None,
        };
        if visual.is_some()
            && let Ok(scaled) = controller.cast::<ICoreWebView2Controller3>()
        {
            unsafe {
                let _ = scaled.SetShouldDetectMonitorScaleChanges(false);
                let _ = scaled.SetRasterizationScale(f64::from(self.scale));
            }
        }
        let line = Line::new(self.owner());
        let reading = Rc::new(Cell::new(Reading::No));
        self.wire(id, &line, &controller, composition.as_ref(), &view, reading.clone())?;
        let bare = self.keep_behind(&line, &controller, &view, matches!(start, Start::Popup(_)));
        // Before the engine is asked to tell of the frames.
        let frames = if id == SERVICE_PAGE || id == OVERLAY { media::Frames::default() } else { media::Frames::hear(&view) };
        let (log, heard, giver) = self.hear_trackers(id, &view, &line);
        let tell = line.teller();
        let cursor_ask = CursorAsk::new(&view, move |by, said| tell(Note::CursorSaid { id, by, said }));
        self.run_extension_queue(&view);
        self.run_guard(Some(&view));
        self.keep_rules(Some(&view));
        self.apply_to(&view);
        let sheet = self.sheet.as_deref().filter(|_| giver.is_some()).map(|js| page_looks::give(&view, String::new(), js));
        self.block_images(&view);
        // Sound off for every site: new pages start muted. So does one nobody asked for yet.
        if (!self.policy.borrow().sound || self.is_early(id))
            && let Ok(view8) = view.cast::<ICoreWebView2_8>()
        {
            // SAFETY: Mutes this thread's new page.
            let _ = unsafe { view8.SetIsMuted(true) };
        }
        if !self.profiled {
            self.profiled = true;
            self.apply_profile(&view);
        }
        unsafe {
            let _ = controller.SetIsVisible(false);
        }
        // The page that asked for this one waits for it: it goes on at once.
        if self.guard.holds_pages() && !matches!(start, Start::Popup(_)) {
            self.held.insert(id, start);
        } else {
            self.go(&view, giver.as_ref(), start)?;
        }
        let before = self.pages.insert(
            id,
            Page {
                line,
                controller,
                composition,
                view,
                visual,
                placed: Cell::new(None),
                cursor: PageCursor::System(32512), // IDC_ARROW
                cursor_hidden: false,
                cursor_ask,
                _log: log,
                heard,
                giver,
                reading,
                bare,
                sheet,
                ear: work::Ear::default(),
                frames,
            },
        );
        self.forget_told(id);
        // Only let go of, it would stay in the window for good, over whatever comes.
        if let Some(before) = before {
            Self::release(before);
        }
        self.place();
        Ok(())
    }

    /// Has the right colour show behind what `view` shows, from now on; says whether that is the
    /// interface's (see [`is_bare`]).
    fn keep_behind(&self, line: &Line, controller: &ICoreWebView2Controller, view: &ICoreWebView2, popup: bool) -> Rc<Cell<bool>> {
        let bare = Rc::new(Cell::new(!popup));
        put_behind(controller, if popup { PAGE_WHITE } else { self.backdrop.get() });
        let (way, now, controller) = (line.clone(), bare.clone(), controller.clone());
        let mut token = 0i64;
        // SAFETY: An event registration on this thread's page.
        let _ = unsafe {
            view.add_ContentLoading(
                &webview2_com::ContentLoadingEventHandler::create(Box::new(move |view, args| {
                    // Nothing is left to see of the engine's own page for a failure (`FAILED_SCRIPT`).
                    let failed = args.is_some_and(|args| read_bool(|out| args.IsErrorPage(out)));
                    let empty = failed || view.is_some_and(|view| is_bare(&read(|out| view.Source(out)), popup));
                    if now.replace(empty) != empty {
                        put_behind(&controller, if empty { way.owner().backdrop.get() } else { PAGE_WHITE });
                    }
                    Ok(())
                })),
                &mut token,
            )
        };
        bare
    }

    /// Has the page's events reach the app as notes.
    fn wire(
        &self,
        id: u64,
        line: &Line,
        controller: &ICoreWebView2Controller,
        composition: Option<&ICoreWebView2CompositionController>,
        view: &ICoreWebView2,
        reading: Rc<Cell<Reading>>,
    ) -> windows_core_wv::Result<()> {
        let note = line.teller();
        let mut token = 0i64;
        // SAFETY: Event registrations on this thread's page; the handlers live as long as it.
        unsafe {
            let tell = note.clone();
            let way = line.clone();
            // The engine reports a navigation it gave up (a redirect, another one over it) as
            // failed: only the latest one's end counts.
            let latest = Rc::new(std::cell::Cell::new(0u64));
            let started = latest.clone();
            // Where it is going, unless it takes a form's data along: that is not to be sent twice.
            let going = Rc::new(RefCell::new(None));
            let goes = going.clone();
            view.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |view, args| {
                    if let Some(args) = &args {
                        let mut navigation = 0u64;
                        if args.NavigationId(&mut navigation).is_ok() {
                            started.set(navigation);
                        }
                        goes.replace((!read_form(args)).then(|| read(|out| args.Uri(out))));
                    }
                    if let Some(args) = &args
                        && kind_of(args) == COREWEBVIEW2_NAVIGATION_KIND_NEW_DOCUMENT
                    {
                        let url = read(|out| args.Uri(out));
                        let from = view.as_ref().map(|view| read(|out| view.Source(out))).unwrap_or_default();
                        let asked = read_bool(|out| args.IsUserInitiated(out));
                        let sent_on = read_bool(|out| args.IsRedirected(out));
                        let form = read_form(args);
                        let elsewhere = way.owner().links.elsewhere(id, &from, &url, Way { asked, sent_on, form });
                        if let Some(note) = elsewhere {
                            let _ = args.SetCancel(true);
                            tell(note);
                            return Ok(());
                        }
                    }
                    if let Some(args) = &args
                        && way.policy(|set| set.https_first)
                    {
                        let url = read(|out| args.Uri(out));
                        if let Some(https) = https_upgrade(&url, &way.owner().http_allowed.borrow()) {
                            let _ = args.SetCancel(true);
                            tell(Note::Upgrade { id, http: url, https });
                            return Ok(());
                        }
                    }
                    tell(Note::Starting { id });
                    Ok(())
                })),
                &mut token,
            )?;
            let tell = note.clone();
            let way = line.clone();
            view.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |sender, args| {
                    if let Some(a) = &args {
                        let mut navigation = 0u64;
                        if a.NavigationId(&mut navigation).is_ok() && navigation != latest.get() {
                            return Ok(());
                        }
                    }
                    let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
                    let ok = args.as_ref().is_none_or(|a| {
                        let _ = a.WebErrorStatus(&mut status);
                        read_bool(|out| a.IsSuccess(out))
                    });
                    if !ok
                        && status == COREWEBVIEW2_WEB_ERROR_STATUS_CONNECTION_ABORTED
                        && let Some(url) = going.take()
                    {
                        way.owner().cut.borrow_mut().insert(id, url);
                    }
                    let mut http = 0;
                    if let Some(answer) = args.as_ref().and_then(|a| a.cast::<ICoreWebView2NavigationCompletedEventArgs2>().ok()) {
                        let _ = answer.HttpStatusCode(&mut http);
                    }
                    tell(Note::Finished { id, ok, status: status.0, http });
                    if let Some(view) = sender {
                        read_tint(&view, tell.clone(), id, false);
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let tell = note.clone();
            view.add_SourceChanged(
                &SourceChangedEventHandler::create(Box::new(move |sender, _| {
                    if let Some(view) = sender {
                        let url = read(|out| view.Source(out));
                        tell(Note::Source { id, url });
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let tell = note.clone();
            view.add_DocumentTitleChanged(
                &DocumentTitleChangedEventHandler::create(Box::new(move |sender, _| {
                    if let Some(view) = sender {
                        let title = read(|out| view.DocumentTitle(out));
                        tell(Note::Title { id, title });
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let tell = note.clone();
            view.add_HistoryChanged(
                &HistoryChangedEventHandler::create(Box::new(move |sender, _| {
                    if let Some(view) = sender {
                        let back = read_bool(|out| view.CanGoBack(out));
                        let forward = read_bool(|out| view.CanGoForward(out));
                        tell(Note::History { id, back, forward });
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let tell = note.clone();
            let way = line.clone();
            view.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(move |sender, args| {
                    let Some(args) = args else {
                        return Ok(());
                    };
                    let url = read(|out| args.Uri(out));
                    let user = read_bool(|out| args.IsUserInitiated(out));
                    let from = sender.as_ref().map(|v| read(|out| v.Source(out))).unwrap_or_default();
                    // An ad in a window of its own opens on a click meant for something else.
                    if way.owner().kept_out.borrow().stops_window(&url, &from) {
                        let _ = args.SetHandled(true);
                        tell(Note::Blocked { id, what: Blocked::Ad });
                        return Ok(());
                    }
                    let allowed = user || way.policy(|set| set.pop_ups_for(&from)) == PopUps::Allow;
                    if !allowed {
                        // Blocked: no window, and Sonari says so when asked to notify.
                        let _ = args.SetHandled(true);
                        if way.policy(|set| set.pop_ups_for(&from)) == PopUps::BlockAndNotify {
                            tell(Note::PopupBlocked);
                        }
                        return Ok(());
                    }
                    let size = args.WindowFeatures().ok().filter(|asked| read_bool(|out| asked.HasSize(out))).and_then(|asked| {
                        let (mut wide, mut tall) = (0, 0);
                        (asked.Width(&mut wide).is_ok() && asked.Height(&mut tall).is_ok()).then_some((wide, tall))
                    });
                    if let Ok(deferral) = args.GetDeferral() {
                        let _ = args.SetHandled(true);
                        tell(Note::Popup(Popup {
                            tab: id,
                            url,
                            user,
                            size,
                            middle: way.owner().middle.get().is_some_and(|at| at.elapsed() < MIDDLE_LASTS),
                            asker: sender,
                            args,
                            deferral,
                        }));
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            if let Ok(view18) = view.cast::<ICoreWebView2_18>() {
                let tell = note.clone();
                view18.add_LaunchingExternalUriScheme(
                    &LaunchingExternalUriSchemeEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else {
                            return Ok(());
                        };
                        // Sonari asks in its own sheet, and opens the app itself.
                        let _ = args.SetCancel(true);
                        let uri = read(|out| args.Uri(out));
                        let origin = read(|out| args.InitiatingOrigin(out));
                        tell(Note::OpenApp { id, uri, origin });
                        Ok(())
                    })),
                    &mut token,
                )?;
            }
            let way = line.clone();
            let asks = self.common.asks.clone();
            let tell = note.clone();
            view.add_PermissionRequested(
                &PermissionRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else {
                        return Ok(());
                    };
                    let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                    if args.PermissionKind(&mut kind).is_err() {
                        return Ok(());
                    }
                    let which = match kind {
                        COREWEBVIEW2_PERMISSION_KIND_CAMERA => PermissionKind::Camera,
                        COREWEBVIEW2_PERMISSION_KIND_MICROPHONE => PermissionKind::Microphone,
                        COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION => PermissionKind::Location,
                        COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS => PermissionKind::Notifications,
                        COREWEBVIEW2_PERMISSION_KIND_OTHER_SENSORS => PermissionKind::Sensors,
                        COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS => PermissionKind::Downloads,
                        COREWEBVIEW2_PERMISSION_KIND_FILE_READ_WRITE => PermissionKind::FileEditing,
                        COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ => PermissionKind::Clipboard,
                        COREWEBVIEW2_PERMISSION_KIND_LOCAL_FONTS => PermissionKind::LocalFonts,
                        COREWEBVIEW2_PERMISSION_KIND_MIDI_SYSTEM_EXCLUSIVE_MESSAGES => PermissionKind::Midi,
                        COREWEBVIEW2_PERMISSION_KIND_WINDOW_MANAGEMENT => PermissionKind::WindowManagement,
                        _ => return Ok(()),
                    };
                    let url = read(|out| args.Uri(out));
                    // Several files at once: each is asked about as it comes, if it has to be.
                    let each = which == PermissionKind::Downloads;
                    if !each {
                        tell(Note::PermissionSeen { id, kind: which });
                    }
                    // Sonari keeps what was answered; the engine does not keep its own list.
                    if let Ok(args3) = args.cast::<ICoreWebView2PermissionRequestedEventArgs3>() {
                        let _ = args3.SetSavesInProfile(false);
                    }
                    let state = match way.policy(|set| set.permission_for(&url, which)) {
                        Permission::Allow => COREWEBVIEW2_PERMISSION_STATE_ALLOW,
                        Permission::Ask if each => COREWEBVIEW2_PERMISSION_STATE_ALLOW,
                        Permission::Deny => COREWEBVIEW2_PERMISSION_STATE_DENY,
                        Permission::Ask => {
                            if let Ok(deferral) = args.GetDeferral() {
                                let request = asks.borrow_mut().keep(id, Pending::Permission(args, deferral));
                                tell(Note::Ask(Ask {
                                    request,
                                    tab: id,
                                    origin: origin_of(&url),
                                    url,
                                    kind: AskKind::Permission(which),
                                    message: String::new(),
                                }));
                            }
                            return Ok(());
                        }
                    };
                    let _ = args.SetState(state);
                    Ok(())
                })),
                &mut token,
            )?;
            if let Ok(view27) = view.cast::<ICoreWebView2_27>() {
                let (way, asks, tell) = (line.clone(), self.common.asks.clone(), note.clone());
                view27.add_ScreenCaptureStarting(
                    &webview2_com::ScreenCaptureStartingEventHandler::create(Box::new(move |view, args| {
                        let (Some(view), Some(args)) = (view, args) else {
                            return Ok(());
                        };
                        let url = read(|out| view.Source(out));
                        tell(Note::PermissionSeen { id, kind: PermissionKind::Screen });
                        match way.policy(|set| set.permission_for(&url, PermissionKind::Screen)) {
                            Permission::Allow => {}
                            Permission::Deny => args.SetCancel(true)?,
                            Permission::Ask => {
                                let deferral = args.GetDeferral()?;
                                let request = asks.borrow_mut().keep(id, Pending::Screen(args, deferral));
                                tell(Note::Ask(Ask {
                                    request,
                                    tab: id,
                                    origin: origin_of(&url),
                                    url,
                                    kind: AskKind::Permission(PermissionKind::Screen),
                                    message: String::new(),
                                }));
                            }
                        }
                        Ok(())
                    })),
                    &mut token,
                )?;
            }
            let asks = self.common.asks.clone();
            let tell = note.clone();
            view.add_ScriptDialogOpening(
                &ScriptDialogOpeningEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else {
                        return Ok(());
                    };
                    let mut kind = COREWEBVIEW2_SCRIPT_DIALOG_KIND::default();
                    if args.Kind(&mut kind).is_err() {
                        return Ok(());
                    }
                    let kind = match kind {
                        COREWEBVIEW2_SCRIPT_DIALOG_KIND_ALERT => AskKind::Alert,
                        COREWEBVIEW2_SCRIPT_DIALOG_KIND_CONFIRM => AskKind::Confirm,
                        COREWEBVIEW2_SCRIPT_DIALOG_KIND_PROMPT => AskKind::Prompt {
                            default: read(|out| args.DefaultText(out)),
                        },
                        COREWEBVIEW2_SCRIPT_DIALOG_KIND_BEFOREUNLOAD => AskKind::Leave,
                        _ => return Ok(()),
                    };
                    let url = read(|out| args.Uri(out));
                    let message = read(|out| args.Message(out));
                    if let Ok(deferral) = args.GetDeferral() {
                        let request = asks.borrow_mut().keep(id, Pending::Script(args, deferral));
                        tell(Note::Ask(Ask {
                            request,
                            tab: id,
                            origin: origin_of(&url),
                            url,
                            kind,
                            message,
                        }));
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            // The toolbar takes the page's colour as soon as the page is built, without waiting
            // for its pictures and the rest.
            if let Ok(view2) = view.cast::<ICoreWebView2_2>() {
                let tell = note.clone();
                view2.add_DOMContentLoaded(
                    &DOMContentLoadedEventHandler::create(Box::new(move |sender, _| {
                        if let Some(view) = sender {
                            read_tint(&view, tell.clone(), id, true);
                        }
                        tell(Note::Built { id });
                        Ok(())
                    })),
                    &mut token,
                )?;
            }
            if let Ok(find) = view.cast::<ICoreWebView2_28>().and_then(|v| v.Find()) {
                let counted = move |find: &ICoreWebView2Find, tell: &dyn Fn(Note)| {
                    let (mut count, mut active) = (0i32, -1i32);
                    let _ = find.MatchCount(&mut count);
                    let _ = find.ActiveMatchIndex(&mut active);
                    tell(Note::FindCount { id, count, active });
                };
                let (tell, reader) = (note.clone(), find.clone());
                find.add_MatchCountChanged(
                    &FindMatchCountChangedEventHandler::create(Box::new(move |_, _| {
                        counted(&reader, &tell);
                        Ok(())
                    })),
                    &mut token,
                )?;
                let (tell, reader) = (note.clone(), find.clone());
                find.add_ActiveMatchIndexChanged(
                    &FindActiveMatchIndexChangedEventHandler::create(Box::new(move |_, _| {
                        counted(&reader, &tell);
                        Ok(())
                    })),
                    &mut token,
                )?;
            }
            // The Chrome Web Store's buttons: Sonari's answers to what Chrome would give it.
            let _ = view.AddScriptToExecuteOnDocumentCreated(
                &HSTRING::from(STORE_SCRIPT),
                &webview2_com::AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| Ok(()))),
            );
            let _ = view.AddScriptToExecuteOnDocumentCreated(
                &HSTRING::from(AUTOFILL_SCRIPT),
                &webview2_com::AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| Ok(()))),
            );
            let _ = view.AddScriptToExecuteOnDocumentCreated(
                &HSTRING::from(SELECT_SCRIPT),
                &webview2_com::AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| Ok(()))),
            );
            let _ = view.AddScriptToExecuteOnDocumentCreated(
                &HSTRING::from(cursor::POINTER_SCRIPT),
                &webview2_com::AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| Ok(()))),
            );
            if !self.private && id != OVERLAY {
                let _ = view.AddScriptToExecuteOnDocumentCreated(
                    &HSTRING::from(QUICK_SCRIPT),
                    &webview2_com::AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| Ok(()))),
                );
            }
            if self.links.own.borrow().is_some() && id != OVERLAY {
                let _ = view.AddScriptToExecuteOnDocumentCreated(
                    &HSTRING::from(super::app_notices::SCRIPT),
                    &webview2_com::AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| Ok(()))),
                );
                if let Ok(view) = view.cast::<ICoreWebView2_24>() {
                    let way = line.clone();
                    let of_app = move || way.owner().links.own.borrow().is_some();
                    super::app_notices::hear(&view, of_app, note.clone())?;
                }
            }
            let tell = note.clone();
            view.add_WebMessageReceived(
                &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else {
                        return Ok(());
                    };
                    // Only the store's own pages are heard, and an extension's popup saying its size.
                    let source = read(|out| args.Source(out));
                    let message = read(|out| args.WebMessageAsJson(out));
                    if id == OVERLAY && source.starts_with("chrome-extension://") {
                        if let Some((width, height)) = popup_size(&message) {
                            tell(Note::OverlaySize { width, height });
                        }
                        return Ok(());
                    }
                    if let Some(said) = cursor::said(&message) {
                        tell(Note::CursorSaid { id, by: cursor::PAGE_ITSELF, said });
                        return Ok(());
                    }
                    // AutoFill's and sign-in's script, from any web page.
                    if id != OVERLAY && message.starts_with("{\"sonari\":") && (source.starts_with("https://") || source.starts_with("http://")) {
                        tell(Note::Page { id, source, message });
                        return Ok(());
                    }
                    if !source.starts_with(STORE_ORIGIN) {
                        return Ok(());
                    }
                    tell(Note::Store { id, message });
                    Ok(())
                })),
                &mut token,
            )?;
            if let Ok(view12) = view.cast::<ICoreWebView2_12>() {
                let tell = note.clone();
                view12.add_StatusBarTextChanged(
                    &StatusBarTextChangedEventHandler::create(Box::new(move |sender, _| {
                        let Some(view) = sender.and_then(|v| v.cast::<ICoreWebView2_12>().ok()) else {
                            return Ok(());
                        };
                        let text = read(|out| view.StatusBarText(out));
                        tell(Note::Status { id, text });
                        Ok(())
                    })),
                    &mut token,
                )?;
            }
            if let Ok(view11) = view.cast::<ICoreWebView2_11>() {
                let asks = self.common.asks.clone();
                let tell = note.clone();
                view11.add_ContextMenuRequested(
                    &ContextMenuRequestedEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else {
                            return Ok(());
                        };
                        let Ok(list) = args.MenuItems() else {
                            return Ok(());
                        };
                        let items = menu_items(&list, 0);
                        if items.is_empty() {
                            return Ok(());
                        }
                        let target = menu_target(&args);
                        if let Ok(deferral) = args.GetDeferral() {
                            // Sonari shows it: the engine's own menu stays closed.
                            let _ = args.SetHandled(true);
                            let request = asks.borrow_mut().keep(id, Pending::Menu(args, deferral));
                            tell(Note::ContextMenu { request, tab: id, items, target: Box::new(target) });
                        }
                        Ok(())
                    })),
                    &mut token,
                )?;
            }
            if let Ok(view10) = view.cast::<ICoreWebView2_10>() {
                let asks = self.common.asks.clone();
                let tell = note.clone();
                view10.add_BasicAuthenticationRequested(
                    &BasicAuthenticationRequestedEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else {
                            return Ok(());
                        };
                        let url = read(|out| args.Uri(out));
                        if let Ok(deferral) = args.GetDeferral() {
                            let request = asks.borrow_mut().keep(id, Pending::SignIn(args, deferral));
                            tell(Note::Ask(Ask {
                                request,
                                tab: id,
                                origin: origin_of(&url),
                                url,
                                kind: AskKind::SignIn,
                                message: String::new(),
                            }));
                        }
                        Ok(())
                    })),
                    &mut token,
                )?;
            }
            let tell = note.clone();
            view.add_ProcessFailed(
                &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                    // Only the page's own process ending takes the page with it. A frame's (a
                    // sign-in box, an ad), the GPU's or a helper's ending is the engine's to
                    // mend: reloading then would throw away what the page was doing (a sign-in
                    // in a pop-up, a form).
                    let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
                    let Some(args) = args else {
                        return Ok(());
                    };
                    if args.ProcessFailedKind(&mut kind).is_err() {
                        return Ok(());
                    }
                    if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
                        || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED
                    {
                        let engine = kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED;
                        tell(Note::Crashed { id, engine });
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let tell = note.clone();
            controller.add_ZoomFactorChanged(
                &ZoomFactorChangedEventHandler::create(Box::new(move |sender, _| {
                    if let Some(controller) = sender {
                        let mut zoom = 1.0f64;
                        if controller.ZoomFactor(&mut zoom).is_ok() {
                            tell(Note::Zoom { id, zoom });
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            if let Ok(view8) = view.cast::<ICoreWebView2_8>() {
                let tell = note.clone();
                view8.add_IsDocumentPlayingAudioChanged(
                    &IsDocumentPlayingAudioChangedEventHandler::create(Box::new(
                        move |sender, _| {
                            if let Some(view) = sender.and_then(|v| v.cast::<ICoreWebView2_8>().ok())
                            {
                                let playing = read_bool(|out| view.IsDocumentPlayingAudio(out));
                                tell(Note::Audio { id, playing });
                            }
                            Ok(())
                        },
                    )),
                    &mut token,
                )?;
            }
            if let Ok(view9) = view.cast::<ICoreWebView2_9>() {
                // Sonari's list shows downloads; the engine's own panel opens all the same on some
                // runtimes, empty: it is closed the moment it opens.
                view9.add_IsDefaultDownloadDialogOpenChanged(
                    &IsDefaultDownloadDialogOpenChangedEventHandler::create(Box::new(move |sender, _| {
                        if let Some(view) = sender.and_then(|v| v.cast::<ICoreWebView2_9>().ok()) {
                            let mut open = BOOL::default();
                            if view.IsDefaultDownloadDialogOpen(&mut open).is_ok() && open.as_bool() {
                                let _ = view.CloseDefaultDownloadDialog();
                            }
                        }
                        Ok(())
                    })),
                    &mut token,
                )?;
            }
            if let Ok(view4) = view.cast::<ICoreWebView2_4>() {
                let way = line.clone();
                let common = self.common.clone();
                view4.add_DownloadStarting(
                    &DownloadStartingEventHandler::create(Box::new(move |sender, args| {
                        let Some(args) = args else {
                            return Ok(());
                        };
                        let op = args.DownloadOperation();
                        // One that goes on after its connection was lost was let come already.
                        if !op.as_ref().is_ok_and(|op| gone_on(op, &common).is_some())
                            && let Ok(deferral) = args.GetDeferral()
                        {
                            let _ = args.SetHandled(true);
                            let url = op.map(|op| read(|out| op.Uri(out))).unwrap_or_default();
                            let page = sender.map(|view| read(|out| view.Source(out))).unwrap_or_default();
                            let request = common.asks.borrow_mut().keep(id, Pending::Download(args, deferral));
                            way.tell(Note::Coming { id, request, page, url });
                            return Ok(());
                        }
                        begin_download(id, None, &args, &way, &common);
                        Ok(())
                    })),
                    &mut token,
                )?;
            }
            if let Ok(view15) = view.cast::<ICoreWebView2_15>() {
                let tell = note.clone();
                view15.add_FaviconChanged(
                    &FaviconChangedEventHandler::create(Box::new(move |sender, _| {
                        let Some(view) = sender.and_then(|v| v.cast::<ICoreWebView2_15>().ok())
                        else {
                            return Ok(());
                        };
                        let tell = tell.clone();
                        let _ = view.GetFavicon(
                            COREWEBVIEW2_FAVICON_IMAGE_FORMAT_PNG,
                            &GetFaviconCompletedHandler::create(Box::new(move |result, stream| {
                                let icon = result
                                    .ok()
                                    .and(stream)
                                    .and_then(|s| image::from_wv(&s))
                                    .and_then(|s| image::decode(&s, ICON_MOST));
                                tell(Note::Favicon { id, icon });
                                Ok(())
                            })),
                        );
                        Ok(())
                    })),
                    &mut token,
                )?;
            }
            let tell = note.clone();
            view.add_WindowCloseRequested(
                &WindowCloseRequestedEventHandler::create(Box::new(move |_, _| {
                    tell(Note::CloseAsked { id });
                    Ok(())
                })),
                &mut token,
            )?;
            let tell = note.clone();
            view.add_ContainsFullScreenElementChanged(
                &ContainsFullScreenElementChangedEventHandler::create(Box::new(
                    move |sender, _| {
                        if let Some(view) = sender {
                            let on = read_bool(|out| view.ContainsFullScreenElement(out));
                            tell(Note::FullScreen { id, on });
                        }
                        Ok(())
                    },
                )),
                &mut token,
            )?;
            let tell = note.clone();
            controller.add_GotFocus(
                &FocusChangedEventHandler::create(Box::new(move |_, _| {
                    tell(Note::Focused { id });
                    Ok(())
                })),
                &mut token,
            )?;
            let tell = note.clone();
            let claims = self.claims;
            controller.add_AcceleratorKeyPressed(
                &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else {
                        return Ok(());
                    };
                    let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                    let mut vk = 0u32;
                    if args.KeyEventKind(&mut kind).is_err() || args.VirtualKey(&mut vk).is_err()
                    {
                        return Ok(());
                    }
                    let down = kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                        || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN;
                    let mods = modifiers_now();
                    let vk = vk as u16;
                    if down && (claims(vk, mods) || super::reader_ui::claims(reading.get(), vk, mods)) {
                        let _ = args.SetHandled(true);
                        tell(Note::Key { vk, mods });
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            if let Some(composition) = composition {
                let tell = note;
                composition.add_CursorChanged(
                    &CursorChangedEventHandler::create(Box::new(move |_, _| {
                        tell(Note::Cursor);
                        Ok(())
                    })),
                    &mut token,
                )?;
            }
        }
        Ok(())
    }

    fn refresh_cursor(&mut self) {
        for page in self.pages.values_mut().chain(self.inspectors.values_mut().filter_map(|inspector| inspector.page.as_mut())) {
            let Some(composition) = &page.composition else {
                continue;
            };
            let mut handle = windows_wv::Win32::UI::WindowsAndMessaging::HCURSOR::default();
            // SAFETY: Reads the cursor the page asks for.
            if unsafe { composition.Cursor(&mut handle) }.is_err() {
                continue;
            }
            // `cursor: none`: no cursor at all.
            page.cursor_hidden = handle.0.is_null();
            if page.cursor_hidden {
                continue;
            }
            let mut id = 0u32;
            // SAFETY: Reads the same cursor's system number, if it is a system one.
            if unsafe { composition.SystemCursorId(&mut id) }.is_ok() && id != 0 {
                page.cursor = PageCursor::System(id as u16);
                continue;
            }
            // A picture of the page's own (`cursor: url(…)`): kept as a copy.
            // SAFETY: Copies a live cursor the engine just gave.
            if let Ok(copy) = unsafe { windows::Win32::UI::WindowsAndMessaging::CopyIcon(windows::Win32::UI::WindowsAndMessaging::HICON(handle.0)) } {
                page.cursor = PageCursor::Own(OwnCursor(copy.0 as usize));
            }
        }
        self.inspector_cursors();
    }

    /// The cursor the page in front asks for, while the mouse is over it.
    pub(super) fn cursor(&self) -> Option<crate::app_window::WinCursor> {
        let front = self.front?;
        let page = self.page(if self.on_inspector { page_of(front) } else { front })?;
        (self.pointer.inside && page.composition.is_some()).then(|| page.cursor_shape())
    }

    /// Whether a page is in the window's picture, one just closed included.
    pub(super) fn shows_page(&self) -> bool {
        self.front.is_some() || self.closing.is_some()
    }

    /// Shows page `id` (the tab in front) and hides the others.
    pub(super) fn bring_to_front(&mut self, id: Option<u64>) {
        let covered = self.covered.take().is_some();
        if self.front != id || covered {
            self.front = id;
            self.pointer = Pointer::default();
            self.on_inspector = false;
            self.place();
        }
        if let Some(page) = self.closing.take() {
            Self::release(page);
        }
    }

    /// Takes the page in front out of the window's picture together with what was just drawn
    /// under it: hidden by the engine, which answers to nobody's frame, it would leave the window
    /// empty for a moment. The window is woken once that is on screen ([`Self::is_covered`]);
    /// false when there is nothing to wait for.
    pub(super) fn cover(&mut self) -> bool {
        let page = self.closing.as_ref().or_else(|| self.pages.get(&self.front?));
        let Some(visual) = page.and_then(|page| page.visual.as_ref()) else {
            return false;
        };
        let shown = Arc::new(AtomicBool::new(false));
        let (tell, wake) = (shown.clone(), self.wake);
        let asked = visual
            .SetIsVisible(false)
            .and_then(|()| visual.Compositor())
            .and_then(|compositor| compositor.RequestCommitAsync())
            .and_then(|commit| {
                commit.when(move |_| {
                    tell.store(true, Ordering::Release);
                    wake.wake();
                })
            });
        self.covered = Some(shown);
        asked.is_ok()
    }

    /// Whether the screen shows the window without the page [`Self::cover`] took out.
    pub(super) fn is_covered(&self) -> bool {
        self.covered.as_ref().is_none_or(|shown| shown.load(Ordering::Acquire))
    }

    /// Puts the pages in `bounds` at `scale`; `shown` is false while the window is minimized.
    /// While a bar slides (`sliding`) the pages not in front wait for the end of it, and the engine
    /// hears of the one in front there.
    pub(super) fn set_bounds(&mut self, bounds: Bounds, scale: f32, shown: bool, sliding: bool) {
        let rescale = (scale - self.scale).abs() > f32::EPSILON;
        if bounds == self.bounds && !rescale && shown == self.shown && sliding == self.sliding {
            return;
        }
        self.sliding = sliding;
        self.bounds = bounds;
        self.scale = scale;
        self.shown = shown;
        if rescale {
            for page in self.pages.values().chain(self.docked()) {
                page.placed.set(None);
                if page.visual.is_some()
                    && let Ok(scaled) = page.controller.cast::<ICoreWebView2Controller3>()
                {
                    // SAFETY: Tells this thread's page the window's new scale.
                    let _ = unsafe { scaled.SetRasterizationScale(f64::from(scale)) };
                }
            }
        }
        self.place();
    }

    /// The pages not in front keep little in memory, and every page while the window is
    /// minimized or on another desktop; the one in front, what it needs. Told only when that
    /// changes.
    fn lean_pages(&self, all: bool) {
        let mut lean = self.lean.borrow_mut();
        lean.retain(|id| self.pages.contains_key(id));
        for (&id, page) in &self.pages {
            let want = (Some(id) != self.front || !self.visible()) && id != OVERLAY;
            if want == lean.contains(&id) || !all && self.leaves_later(id, page) {
                continue;
            }
            let level = if want {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
            } else {
                COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
            };
            // SAFETY: A setting on this thread's page.
            if let Ok(view) = page.view.cast::<ICoreWebView2_19>()
                && unsafe { view.SetMemoryUsageTargetLevel(level) }.is_ok()
            {
                if want {
                    lean.insert(id);
                } else {
                    lean.remove(&id);
                }
            }
        }
    }

    /// Whether page `id` went to the back so lately that the engine is told later.
    fn leaves_later(&self, id: u64, page: &Page) -> bool {
        let instead = page.visual.is_some() && self.front.is_some() && self.visible();
        id != OVERLAY && told_later(page.placed.get().map(|(_, seen)| seen), Some(id) == self.front, instead)
    }

    /// Whether a page that went to the back has not been told so yet.
    pub(super) fn tells_later(&self) -> bool {
        self.late.get().is_some()
    }

    /// The pages that went to the back a while ago are told they are hidden.
    pub(super) fn tell_hidden(&self) {
        if self.late.get().is_some_and(|since| since.elapsed() >= LATE) {
            self.place_pages(true);
        }
    }

    fn place(&self) {
        self.place_pages(false);
    }

    /// Puts each page where it goes, `all` of them told so at once.
    fn place_pages(&self, all: bool) {
        let since = self.late.take();
        self.lean_pages(all);
        for (&id, page) in &self.pages {
            let (front, b) = match self.overlay.filter(|_| id == OVERLAY) {
                Some(o) => (self.visible() && self.overlay_ready, o),
                None => (Some(id) == self.front && self.visible(), self.part_of(id)),
            };
            // The popup is measured before it is shown: it never waits.
            if id != OVERLAY && waits(page.placed.get().map(|(_, seen)| seen), front, self.sliding) {
                continue;
            }
            if !all && self.leaves_later(id, page) {
                if let Some(visual) = &page.visual {
                    let _ = visual.SetIsVisible(false);
                }
                self.late.set(since.or_else(|| Some(Instant::now())));
                continue;
            }
            // Taken out of the picture already, it does not come back for being placed again.
            page.put(b, front, front && (id == OVERLAY || self.covered.is_none()), self.sliding);
            if front {
                self.tell_viewport(id);
            }
            if let Some(visual) = page.visual.as_ref().filter(|_| id == OVERLAY) {
                round_corners(visual, b.width as f32, b.height as f32, OVERLAY_RADIUS * AS_DEEP * self.scale);
            }
        }
        self.place_inspectors();
    }

    /// Whether the pages can be seen: the window is neither minimized nor on another desktop.
    fn visible(&self) -> bool {
        self.shown && !self.away
    }

    /// Windows hid the window or showed it again. Hidden, it is on a desktop not in front: its
    /// pages go hidden as when it is minimized, and with them the engine's own window.
    fn sync_away(&mut self) {
        let away = crate::window_query::is_cloaked(self.hwnd);
        if away != self.away {
            self.away = away;
            self.place();
            if !away && let Some(id) = self.refocus.take() {
                self.focus(id);
            }
        }
    }

    /// The window moved: pages that open popups (a `<select>`) put them in the right place.
    pub(super) fn window_moved(&self) {
        for page in self.pages.values().chain(self.docked()) {
            // SAFETY: A notification to this thread's page.
            let _ = unsafe { page.controller.NotifyParentWindowPositionChanged() };
        }
    }

    /// Gives page `id` the keyboard.
    pub(super) fn focus(&self, id: u64) {
        if self.away {
            // Back on its desktop, the window may be given the keyboard before Sonari hears it
            // shown again, while its page is still hidden: the page has it once shown.
            self.refocus.set(Some(id));
            return;
        }
        if let Some(page) = self.page(id) {
            // SAFETY: Moves the keyboard into this thread's page.
            let _ = unsafe {
                page.controller
                    .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC)
            };
        }
    }

    pub(super) fn view(&self, id: u64) -> Option<&ICoreWebView2> {
        self.page(id).map(|page| &page.view)
    }

    /// Page `id`, a tab's or an inspector's.
    fn page(&self, id: u64) -> Option<&Page> {
        match tab_of(id) {
            Some(tab) => self.inspectors.get(&tab)?.page.as_ref(),
            None => self.pages.get(&id),
        }
    }

    fn page_mut(&mut self, id: u64) -> Option<&mut Page> {
        match tab_of(id) {
            Some(tab) => self.inspectors.get_mut(&tab)?.page.as_mut(),
            None => self.pages.get_mut(&id),
        }
    }

    /// The frames of page `id` that the engine runs apart.
    pub(super) fn frames(&self, id: u64) -> Option<&media::Frames> {
        self.pages.get(&id).map(|page| &page.frames)
    }

    /// Wakes the window once, `after` from now.
    pub(super) fn wake_in(&self, after: Duration) {
        let wake = self.wake;
        let _ = std::thread::Builder::new().name("sonari-wait".into()).spawn(move || {
            std::thread::sleep(after);
            wake.wake();
        });
    }

    pub(super) fn navigate(&mut self, id: u64, url: &str) {
        if self.early_becomes(id, url) {
            return;
        }
        if let Some(start) = self.held.get_mut(&id) {
            *start = Start::Url(url.to_string());
        } else if let Some(view) = self.view(id) {
            let url = HSTRING::from(url);
            self.links.sent.borrow_mut().insert(id, Instant::now());
            // SAFETY: Navigates this thread's page.
            let _ = unsafe { view.Navigate(&url) };
        } else if let Some(Start::Url(waiting)) = self.waiting.get_mut(&id) {
            *waiting = url.to_string();
        } else if !self.waiting.contains_key(&id) {
            // A tab that showed one of Sonari's own pages gets its first real one.
            self.open(id, url);
        }
    }

    /// Sonari's own page stands for the failure of `id`: the engine's goes, unless it is a warning.
    pub(super) fn clear_failed(&self, id: u64) {
        let Some(view) = self.view(id) else {
            return;
        };
        let tell = self.teller_of(id);
        // SAFETY: Runs a script on this thread's page.
        let _ = unsafe {
            view.ExecuteScript(
                &HSTRING::from(FAILED_SCRIPT),
                &webview2_com::ExecuteScriptCompletedHandler::create(Box::new(move |result, said| {
                    if result.is_ok() && said == "false" {
                        tell(Note::Warns { id });
                    }
                    Ok(())
                })),
            )
        };
    }

    pub(super) fn back(&self, id: u64) {
        if let Some(view) = self.view(id) {
            // SAFETY: History on this thread's page.
            let _ = unsafe { view.GoBack() };
        }
    }

    /// Back from a copy of a page that did not come: past that page, which would not come again.
    pub(super) fn back_over(&self, id: u64) {
        let Some(view) = self.view(id) else {
            return;
        };
        let page = view.clone();
        ask_devtools(view, "Page.getNavigationHistory", "{}", move |answer| match offline::before_copy(&answer) {
            Some(entry) => devtools(&page, "Page.navigateToHistoryEntry", &format!(r#"{{"entryId":{entry}}}"#), || {}),
            // SAFETY: History on this thread's page.
            None => drop(unsafe { page.GoBack() }),
        });
    }

    /// Whether any page is there, and the engine with it.
    pub(super) fn has_pages(&self) -> bool {
        self.environment.is_some() && !self.pages.is_empty()
    }

    /// Writes the page at `url` whole in `path`: as tab `open` has it, or loaded for this by a page
    /// that nobody sees. `Note::Copied` says when it is over.
    pub(super) fn keep_copy(&self, open: Option<u64>, url: &str, path: PathBuf) {
        let tell = self.teller();
        if let Some(view) = open.and_then(|id| self.view(id)) {
            return offline::write_page(view, path, move |_| tell(Note::Copied));
        }
        let (url, copying) = (url.to_string(), self.copying.clone());
        self.with_unseen_page(self.profile.as_deref(), move |view, close| {
            // Closed in the window's own time: never from inside a call of the page that closes.
            *copying.borrow_mut() = Some(close);
            let done = tell.clone();
            let loads = offline::load(view, &url, move |view, came| match came {
                true => offline::write_page(view, path, move |_| done(Note::Copied)),
                false => done(Note::Copied),
            });
            if loads.is_err() {
                tell(Note::Copied);
            }
        });
    }

    /// The page an article was loaded in goes: it is written, or takes too long.
    pub(super) fn close_copied(&self) {
        let close = self.copying.borrow_mut().take();
        if let Some(close) = close {
            close();
        }
    }

    pub(super) fn forward(&self, id: u64) {
        if let Some(view) = self.view(id) {
            // SAFETY: History on this thread's page.
            let _ = unsafe { view.GoForward() };
        }
    }

    /// Whether tab `id` has a page in the engine, or one on its way.
    pub(super) fn has_page(&self, id: u64) -> bool {
        (self.pages.contains_key(&id) || self.waiting.contains_key(&id)) && !self.is_early(id)
    }

    /// Whether tab `id`'s page is made and alive in the engine (not one still on its way).
    pub(super) fn has_made_page(&self, id: u64) -> bool {
        self.pages.contains_key(&id)
    }

    /// The engine's own process ended and every page with it: they are let go, and a new engine
    /// is asked for. Pages opened from now on wait for it.
    pub(super) fn engine_lost(&mut self) {
        self.overlay = None;
        self.on_overlay = false;
        self.lose_inspectors();
        // Gone with the engine, their downloads too.
        for page in self.parked.borrow_mut().drain().map(|(_, page)| page).chain(self.closing.take()) {
            Self::release(page);
        }
        for (_, page) in self.pages.drain() {
            Self::release(page);
        }
        self.waiting.clear();
        self.refused.clear();
        self.ask_at = None;
        self.held.clear();
        self.lean.borrow_mut().clear();
        self.front = None;
        self.pointer = Pointer::default();
        self.environment = None;
        // The new one is told anew where files go, and what is kept out.
        self.profiled = false;
        self.common.engines.borrow_mut().remove(&self.private);
        self.common.end_translator(self.private);
        self.lose_waiting();
        if self.create_environment().is_err() {
            self.failed = true;
        }
    }

    /// Takes page `id` out of full screen, as Esc in it does.
    pub(super) fn exit_full_screen(&self, id: u64) {
        let Some(view) = self.view(id) else {
            return;
        };
        let script = HSTRING::from(EXIT_FULL_SCREEN_SCRIPT);
        // SAFETY: Runs a script on this thread's page.
        let _ = unsafe {
            view.ExecuteScript(
                &script,
                &webview2_com::ExecuteScriptCompletedHandler::create(Box::new(|_, _| Ok(()))),
            )
        };
    }

    pub(super) fn reload(&self, id: u64) {
        if let Some(view) = self.view(id) {
            // SAFETY: Reloads this thread's page.
            let _ = unsafe { view.Reload() };
        }
    }

    pub(super) fn stop(&self, id: u64) {
        if let Some(view) = self.view(id) {
            // SAFETY: Stops this thread's page loading.
            let _ = unsafe { view.Stop() };
        }
    }

    /// The settings changed: every page follows them.
    pub(super) fn set_settings(&mut self, settings: &SonariSettings) {
        *self.policy.borrow_mut() = settings.clone();
        let said = self.says.replace(said_by(settings, &self.chrome));
        let changed = said != *self.says.borrow();
        let sheet = page_style::read(&settings.style_sheet).map(|css| page_style::script(Some(&css)));
        let dressed = std::mem::replace(&mut self.sheet, sheet.clone()) != sheet;
        for page in self.pages.values_mut() {
            if dressed && page.giver.is_some() {
                if let Some(old) = page.sheet.take() {
                    page_looks::take_back(&page.view, &old);
                }
                page.sheet = sheet.as_deref().map(|js| page_looks::give(&page.view, String::new(), js));
                // The page that is there changes its clothes now.
                let js = sheet.clone().unwrap_or_else(|| page_style::script(None));
                // SAFETY: Runs a script in this thread's page.
                let _ = unsafe { page.view.ExecuteScript(&HSTRING::from(js), None) };
            }
            if let Some(giver) = &page.giver {
                // SAFETY: Reads this thread's page.
                let url = read(|out| unsafe { page.view.Source(out) });
                giver.darken(&page.view, darkens(settings, &url));
            }
        }
        for page in self.pages.values() {
            self.apply_to(&page.view);
            if let Some(giver) = page.giver.as_ref().filter(|_| changed) {
                giver.says_changed(&page.view);
                page_looks::hear_born(&page.view, giver.has_any());
            }
        }
        if let Some(page) = self.pages.values().next() {
            self.apply_profile(&page.view);
        }
        self.keep_rules(None);
    }

    fn apply_to(&self, view: &ICoreWebView2) {
        let policy = self.policy.borrow();
        // SAFETY: Settings of this thread's page.
        unsafe {
            if let Ok(settings) = view.Settings() {
                let _ = settings.SetIsScriptEnabled(policy.javascript);
                // The Web Inspector is Sonari's own, never the engine's.
                let _ = settings.SetAreDevToolsEnabled(false);
                // Sonari draws its own.
                let _ = settings.SetIsStatusBarEnabled(false);
                let _ = settings.SetIsZoomControlEnabled(true);
                let _ = settings.SetAreDefaultContextMenusEnabled(true);
                // Sonari asks its own way.
                let _ = settings.SetAreDefaultScriptDialogsEnabled(false);
                if let Ok(s4) = settings.cast::<ICoreWebView2Settings4>() {
                    let _ = s4.SetIsGeneralAutofillEnabled(policy.autofill_forms);
                    let _ = s4.SetIsPasswordAutosaveEnabled(policy.save_passwords);
                }
                if let Ok(s6) = settings.cast::<ICoreWebView2Settings6>() {
                    let _ = s6.SetIsSwipeNavigationEnabled(true);
                }
                if let Ok(s8) = settings.cast::<ICoreWebView2Settings8>() {
                    let _ = s8.SetIsReputationCheckingRequired(policy.fraud_warning);
                }
                if let Ok(s2) = settings.cast::<ICoreWebView2Settings2>() {
                    if self.default_agent.borrow().is_none() {
                        *self.default_agent.borrow_mut() = Some(read(|out| s2.UserAgent(out)));
                    }
                    let agent = if policy.user_agent.is_chrome() {
                        Some(self.chrome.0.clone())
                    } else {
                        policy.user_agent.string().map(str::to_string)
                    }
                    .or_else(|| self.default_agent.borrow().clone())
                    .unwrap_or_default();
                    if !agent.is_empty() {
                        let agent = HSTRING::from(agent.as_str());
                        let _ = s2.SetUserAgent(&agent);
                    }
                }
                // The client hints say Chrome too: the string alone leaves `Sec-CH-UA` and
                // `navigator.userAgentData` saying "Microsoft Edge WebView2", which sites that
                // check the browser (Google's sign-in, the Chrome Web Store) go by.
                page_looks::say(view, None, policy.user_agent.is_chrome().then_some(self.chrome.1.as_str()));
            }
        }
    }

    /// Tracking prevention and the downloads folder belong to the profile all pages share.
    fn apply_profile(&self, view: &ICoreWebView2) {
        let policy = self.policy.borrow();
        // SAFETY: Settings of this thread's pages' profile.
        unsafe {
            let Ok(profile) = view.cast::<ICoreWebView2_13>().and_then(|v| v.Profile()) else {
                return;
            };
            if let Ok(p3) = profile.cast::<ICoreWebView2Profile3>() {
                let level = match policy.tracking {
                    TrackingLevel::Off => COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_NONE,
                    TrackingLevel::Basic => COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_BASIC,
                    TrackingLevel::Balanced => COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_BALANCED,
                    TrackingLevel::Strict => COREWEBVIEW2_TRACKING_PREVENTION_LEVEL_STRICT,
                };
                let _ = p3.SetPreferredTrackingPreventionLevel(level);
            }
            let scheme = match policy.theme {
                ThemeChoice::Device => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_AUTO,
                ThemeChoice::Light => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT,
                ThemeChoice::Dark => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK,
            };
            let _ = profile.SetPreferredColorScheme(scheme);
            if !policy.download_folder.is_empty() {
                let folder = HSTRING::from(policy.download_folder.as_str());
                let _ = profile.SetDefaultDownloadFolderPath(&folder);
            }
        }
    }

    /// Sets page `id`'s zoom (1.0 is actual size).
    pub(super) fn set_zoom(&self, id: u64, zoom: f64) {
        if let Some(page) = self.page(id) {
            let mut now = 0.0f64;
            // SAFETY: Zoom of this thread's page.
            unsafe {
                if page.controller.ZoomFactor(&mut now).is_ok() && (now - zoom).abs() < 0.001 {
                    return;
                }
                let _ = page.controller.SetZoomFactor(zoom);
            }
        }
    }

    pub(super) fn set_muted(&self, id: u64, muted: bool) {
        if let Some(view) = self.view(id).and_then(|v| v.cast::<ICoreWebView2_8>().ok()) {
            // SAFETY: Sound of this thread's page.
            let _ = unsafe { view.SetIsMuted(muted) };
        }
    }

    /// The languages on this computer that pages are translated with.
    pub(super) fn packs(&self) -> &super::translate_packs::Packs {
        &self.common.packs
    }

    /// Asks the Reader something in page `id`; the answer comes as [`Note::Reader`]. A page that is
    /// gone, or went on to another, answers nothing.
    pub(super) fn reader(&self, id: u64, ask: &ReaderAsk) {
        let Some(view) = self.view(id).cloned() else {
            return;
        };
        let tell = self.teller_of(id);
        let script = ask.script();
        // The engine's own answer only: the page has no way to know that it was asked.
        translate::own_world(&view.clone(), move |context| {
            let run = serde_json::json!({ "expression": script, "contextId": context, "returnByValue": true, "awaitPromise": true });
            ask_devtools(&view, "Runtime.evaluate", &run.to_string(), move |said| {
                if let Some((can, open)) = reader_said(&said) {
                    tell(Note::Reader { id, can, open });
                }
            });
        });
    }

    /// Says how page `id` stands with the Reader, for its keys.
    pub(super) fn set_reading(&self, id: u64, reading: Reading) {
        if let Some(page) = self.pages.get(&id) {
            page.reading.set(reading);
        }
    }

    /// Loads page `id` again, with nothing of what was kept of it.
    pub(super) fn reload_anew(&self, id: u64) {
        if let Some(view) = self.view(id) {
            devtools(view, "Page.reload", &serde_json::json!({ "ignoreCache": true }).to_string(), || {});
        }
    }

    /// The print dialog for page `id`.
    pub(super) fn print(&self, id: u64) {
        if let Some(view) = self.view(id).and_then(|v| v.cast::<ICoreWebView2_16>().ok()) {
            // SAFETY: Opens the system print dialog for this thread's page.
            let _ = unsafe { view.ShowPrintUI(COREWEBVIEW2_PRINT_DIALOG_KIND_SYSTEM) };
        }
    }

    /// The engine's Save As dialog for page `id`.
    pub(super) fn save_as(&self, id: u64) {
        if let Some(view) = self.view(id).and_then(|v| v.cast::<ICoreWebView2_25>().ok()) {
            // SAFETY: Opens the Save As dialog of this thread's page; its answer is not needed.
            let _ = unsafe { view.ShowSaveAsUI(None) };
        }
    }

    /// The engine's own find bar on page `id`.
    /// Starts (or goes on with) a search of page `id` for `term`, the highlights the engine's.
    pub(super) fn find_start(&self, id: u64, term: &str) {
        let (Some(environment), Some(find)) = (&self.environment, self.find_of(id)) else {
            return;
        };
        // SAFETY: Starts a search on this thread's page, the engine's own bar suppressed.
        unsafe {
            let Ok(env) = environment.cast::<ICoreWebView2Environment15>() else {
                return;
            };
            let Ok(options) = env.CreateFindOptions() else {
                return;
            };
            let _ = options.SetFindTerm(&HSTRING::from(term));
            let _ = options.SetSuppressDefaultFindDialog(true);
            let _ = options.SetShouldHighlightAllMatches(true);
            let _ = find.Start(
                &options,
                &webview2_com::FindStartCompletedHandler::create(Box::new(|_| Ok(()))),
            );
        }
    }

    /// Goes to the next match, or the one before.
    pub(super) fn find_step(&self, id: u64, forward: bool) {
        if let Some(find) = self.find_of(id) {
            // SAFETY: Moves this thread's page's search along.
            let _ = unsafe { if forward { find.FindNext() } else { find.FindPrevious() } };
        }
    }

    /// Ends the search: the highlights go.
    pub(super) fn find_stop(&self, id: u64) {
        if let Some(find) = self.find_of(id) {
            // SAFETY: Ends this thread's page's search.
            let _ = unsafe { find.Stop() };
        }
    }

    fn find_of(&self, id: u64) -> Option<ICoreWebView2Find> {
        // SAFETY: Asks this thread's page for its search.
        unsafe { self.view(id)?.cast::<ICoreWebView2_28>().and_then(|v| v.Find()).ok() }
    }

    /// Asks how much of the memory each page takes; it comes as [`Note::Weighed`].
    pub(super) fn weigh(&self) {
        let pages = self.pages.iter().filter_map(|(&id, page)| Some((id, tab_weight::frame_of(&page.view)?))).collect();
        if let Some(environment) = &self.environment {
            let tell = self.teller();
            tab_weight::ask(environment, pages, move |weights| tell(Note::Weighed(weights)));
        }
    }

    /// Asks page `id` for a picture of itself; it comes as [`Note::Preview`].
    pub(super) fn capture(&self, id: u64) {
        let Some(view) = self.view(id) else {
            return;
        };
        let Some(stream) = image::memory_stream() else {
            return;
        };
        let Some(wv) = image::to_wv(&stream) else {
            return;
        };
        let previews = self.previews.clone();
        let wake = self.wake;
        // It comes while the tabs still glide, and takes about a frame to decode: not here.
        let handler = CapturePreviewCompletedHandler::create(Box::new(move |result| {
            if let Some(bytes) = result.ok().and_then(|()| image::bytes_of(&stream)) {
                let _ = std::thread::Builder::new().name("sonari-preview".into()).spawn(move || {
                    if let Some(image) = image::decode_away(&bytes, PREVIEW_MOST)
                        && let Ok(mut previews) = previews.lock()
                    {
                        previews.push((id, image));
                        drop(previews);
                        wake.wake();
                    }
                });
            }
            Ok(())
        }));
        // SAFETY: The page writes a PNG of itself into a stream of ours.
        let _ = unsafe {
            view.CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &wv, &handler)
        };
    }

    /// Forgets every site's data: cookies, cache, storage, logins (Clear History). From `since`
    /// (seconds since 1970) until now when it is told: Safari's Clear History for a part of it takes
    /// the sites' data of that time with it. A window with no page yet does it through a hidden one.
    pub(super) fn clear_browsing_data(&mut self, since: Option<i64>) {
        match self.pages.values().next() {
            // A private window's pages have a profile of their own, which this is of.
            Some(page) => site_data::run(&page.view, SiteAsk::Clear(since), self.teller()),
            None => drop(self.ask_site(SiteAsk::Clear(since))),
        }
    }

    /// Images off: the page's image requests are answered with nothing.
    fn block_images(&self, view: &ICoreWebView2) {
        if self.policy.borrow().images {
            return;
        }
        let Some(environment) = self.environment.clone() else {
            return;
        };
        let filter = HSTRING::from("*");
        let mut token = 0i64;
        // SAFETY: A resource filter and its handler on this thread's page.
        unsafe {
            let _ = view.AddWebResourceRequestedFilter(&filter, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE);
            let _ = view.add_WebResourceRequested(
                &webview2_com::WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                    let mut kind = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
                    // Other handlers' filters bring their requests here too.
                    let picture = |a: &ICoreWebView2WebResourceRequestedEventArgs| a.ResourceContext(&mut kind).is_ok() && kind == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE;
                    if let Some(args) = args.filter(picture) {
                        let _ = answer(&environment, &args, Instead::Nothing);
                    }
                    Ok(())
                })),
                &mut token,
            );
        }
    }

    /// An address that failed over HTTPS may be tried over HTTP from now on.
    pub(super) fn allow_http(&self, host: &str) {
        self.http_allowed.borrow_mut().insert(host.to_ascii_lowercase());
    }

    /// Stops download `key` for good, and what came of it goes.
    pub(super) fn cancel_download(&self, key: u64) {
        self.cancel_own(key);
        let op = self.common.downloads.borrow_mut().remove(&key);
        if let Some(op) = op {
            // SAFETY: Cancels a download of this thread's pages.
            let _ = unsafe { op.Cancel() };
        }
        self.common.outlived.borrow_mut().remove(&key);
        self.settle_parked();
    }

    pub(super) fn pause_download(&self, key: u64) {
        if self.rest_own(key, true) {
            return;
        }
        // Its answer comes at once, as a note: nothing is left borrowed.
        let op = self.common.downloads.borrow().get(&key).cloned();
        if let Some(op) = op {
            // SAFETY: Pauses a download of this thread's pages.
            let _ = unsafe { op.Pause() };
        }
    }

    /// Goes on with download `key` from where it is. False when the engine cannot.
    pub(super) fn resume_download(&self, key: u64) -> bool {
        if self.rest_own(key, false) {
            return true;
        }
        let op = self.common.downloads.borrow().get(&key).cloned();
        // SAFETY: Goes on with a download of this thread's pages.
        op.is_some_and(|op| goes_on(&op) && unsafe { op.Resume() }.is_ok())
    }

    /// A finished download is forgotten by the engine side.
    pub(super) fn forget_download(&self, key: u64) {
        self.common.own.borrow_mut().remove(&key);
        self.common.downloads.borrow_mut().remove(&key);
        self.common.outlived.borrow_mut().remove(&key);
        self.settle_parked();
    }

    /// Whether a file of page `id` is still coming, or can go on: it stops for good with its page.
    fn downloading(&self, id: u64) -> bool {
        if self.common.waits_with(id) {
            return true;
        }
        let ops = self.common.downloads.borrow();
        self.common.download_pages.borrow().iter().any(|(key, page)| {
            *page == id
                && ops.get(key).is_some_and(|op| {
                    let mut state = COREWEBVIEW2_DOWNLOAD_STATE::default();
                    // SAFETY: Reads a download's state on this thread.
                    unsafe { op.State(&mut state) }.is_ok()
                        && (state == COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS || (state == COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED && goes_on(op)))
                })
        })
    }

    /// Lets go of the pages kept for their downloads once none of theirs is still coming.
    pub(super) fn settle_parked(&self) {
        let done: Vec<u64> = self.parked.borrow().keys().copied().filter(|id| !self.downloading(*id)).collect();
        for id in done {
            if let Some(page) = self.parked.borrow_mut().remove(&id) {
                Self::release(page);
            }
            self.common.download_pages.borrow_mut().retain(|_, page| *page != id);
        }
    }

    /// Answers the question `request` and lets its page go on.
    pub(super) fn answer(&self, request: u64, answer: Answer) {
        let pending = self.common.asks.borrow_mut().pending.remove(&request);
        match pending {
            Some((id, Pending::Download(args, deferral))) if answer == Answer::Allow => {
                let line = self.pages.get(&id).map_or_else(|| Line::new(self.owner()), |page| page.line.clone());
                let again = self.common.again.borrow_mut().remove(&id);
                match again {
                    Some(again) => self.bring(id, args, deferral, Place::Before(again), &line),
                    None if line.policy(|set| set.downloads_ask) => ask_where(id, args, deferral, &line, &self.common),
                    None => self.bring(id, args, deferral, Place::Suggested, &line),
                }
            }
            Some((_, pending)) => pending.answer(answer),
            None => {}
        }
    }

    /// The page that question `request` is about, while the engine still waits for its answer.
    pub(super) fn asking(&self, request: u64) -> Option<u64> {
        self.common.asks.borrow().pending.get(&request).map(|(id, _)| *id)
    }

    /// Asks page `id` whether something goes on in it that ends with it; [`Note::Works`] says. False
    /// when it has no page to ask.
    pub(super) fn ask_work(&self, id: u64) -> bool {
        let Some(page) = self.pages.get(&id) else {
            return false;
        };
        let tell = page.line.teller();
        // To look into it, what the Web Inspector hears it by would be turned off. It is in use.
        if self.is_inspected(id) {
            tell(Note::Works { id, works: true });
            return true;
        }
        let frames = page.giver.as_ref().map(Giver::sessions).unwrap_or_default();
        page.ear.ask(&page.view, frames, move |works| tell(Note::Works { id, works }));
        true
    }

    /// Whether page `id` is waiting for an answer.
    pub(super) fn waits_for_answer(&self, id: u64) -> bool {
        self.common.asks.borrow().pending.values().any(|(page, _)| *page == id)
    }

    /// Lets go of every question of tab `id`: its page is closing or moving on.
    fn drop_asks(&self, id: u64) {
        let gone: Vec<Pending> = {
            let mut asks = self.common.asks.borrow_mut();
            let ids: Vec<u64> = asks.pending.iter().filter(|(_, (tab, _))| *tab == id).map(|(n, _)| *n).collect();
            ids.into_iter().filter_map(|n| asks.pending.remove(&n)).map(|(_, p)| p).collect()
        };
        for pending in gone {
            pending.answer(Answer::Cancel);
        }
    }

    /// Closes page `id` for good.
    pub(super) fn close(&mut self, id: u64) {
        self.close_inspector(id);
        self.viewports.remove(&id);
        self.early.take_if(|early| early.id == id);
        self.drop_asks(id);
        self.common.again.borrow_mut().remove(&id);
        self.common.senders.borrow_mut().remove(&id);
        self.waiting.remove(&id);
        self.held.remove(&id);
        if let Some(page) = self.pages.remove(&id) {
            if self.downloading(id) {
                // SAFETY: Hides this thread's page; it stays until its files are in.
                let _ = unsafe { page.controller.SetIsVisible(false) };
                self.parked.borrow_mut().insert(id, page);
            } else if self.front == Some(id) && page.visual.is_some() {
                if let Some(before) = self.closing.replace(page) {
                    Self::release(before);
                }
            } else {
                Self::release(page);
            }
        }
        if self.front == Some(id) {
            self.front = None;
            self.pointer = Pointer::default();
        }
    }

    fn release(page: Page) {
        // SAFETY: Ends this thread's page; its visual leaves the window's tree.
        let _ = unsafe { page.controller.Close() };
        if let Some(visual) = page.visual {
            unhang(&visual);
        }
    }

    /// Takes page `id` out of this window alive, for another's [`Web::take_in`]: its scripts, its
    /// film and what was typed in it go on. `None` when it has no page made.
    pub(super) fn hand_over(&mut self, id: u64) -> Option<Parcel> {
        let inspector = self.pack_inspector(id);
        let viewport = self.viewports.remove(&id);
        let parked = !self.pages.contains_key(&id);
        let page = self.pages.remove(&id).or_else(|| self.parked.borrow_mut().remove(&id))?;
        // It waits for this window's rules no longer.
        if let Some(start) = self.held.remove(&id) {
            let _ = self.go(&page.view, page.giver.as_ref(), start);
        }
        let lean = self.lean.borrow_mut().remove(&id);
        if self.front == Some(id) {
            self.front = None;
            self.pointer = Pointer::default();
        }
        if self.dragged_over == Some(id) {
            self.dragged_over = None;
        }
        if self.refocus.get() == Some(id) {
            self.refocus.set(None);
        }
        // No longer drawn here; not told it is hidden, as it is about to be seen again.
        if let Some(visual) = &page.visual {
            unhang(visual);
        }
        Some(Parcel { id, page: Some(page), inspector, viewport, lean, parked })
    }

    /// Takes in a page another window handed over, as the one in front or behind it. False when it
    /// cannot go on here, and it ended. The bounds are to be right by then: it takes them at once.
    pub(super) fn take_in(&mut self, mut parcel: Parcel, front: bool) -> bool {
        let (id, lean, parked) = (parcel.id, parcel.lean, parcel.parked);
        let Some(mut page) = parcel.page.take() else {
            return false;
        };
        let hung = match (&page.composition, &self.host) {
            (Some(composition), Some(host)) => hang(composition, host).ok().map(Some),
            (None, None) => Some(None),
            // Drawn in a visual there and in a window of its own here, or the other way about.
            _ => None,
        };
        let Some(visual) = hung else {
            Self::release(page);
            return false;
        };
        page.visual = visual;
        // Where it was is where it was in the other window.
        page.placed.set(None);
        // SAFETY: This thread's page goes to another window of this thread's.
        if unsafe { page.controller.SetParentWindow(wv_hwnd(self.hwnd)) }.is_err() {
            Self::release(page);
            return false;
        }
        if page.visual.is_some()
            && let Ok(scaled) = page.controller.cast::<ICoreWebView2Controller3>()
        {
            // SAFETY: Tells this thread's page its new window's scale.
            let _ = unsafe { scaled.SetRasterizationScale(f64::from(self.scale)) };
        }
        page.line.goes_to(self.owner());
        if let Some(giver) = &page.giver {
            giver.moves_to(&page.view, self.looks.clone(), self.says.clone());
            page_looks::hear_born(&page.view, giver.has_any());
        }
        if parked {
            // SAFETY: It stays hidden until its files are in.
            let _ = unsafe { page.controller.SetIsVisible(false) };
            self.parked.borrow_mut().insert(id, page);
            return true;
        }
        if lean {
            self.lean.borrow_mut().insert(id);
        }
        let view = page.view.clone();
        self.pages.insert(id, page);
        self.run_extension_queue(&view);
        // It is never hidden on its way: a film would stop, a call would go black.
        if front {
            self.front = Some(id);
            // One on its way out does not take this one with it.
            self.covered = None;
            self.pointer = Pointer::default();
        }
        if let Some(inspector) = parcel.inspector.take() {
            self.unpack_inspector(id, inspector);
        }
        if let Some(viewport) = parcel.viewport.take() {
            self.viewports.insert(id, viewport);
        }
        self.place();
        true
    }

    /// The pages here with files still coming, closed or not.
    pub(super) fn downloading_pages(&self) -> Vec<u64> {
        let parked = self.parked.borrow();
        self.pages.keys().chain(parked.keys()).copied().filter(|id| self.downloading(*id)).collect()
    }

    /// The downloads that came from page `id`, by the key their notes carry.
    pub(super) fn downloads_of(&self, id: u64) -> Vec<u64> {
        self.common.download_pages.borrow().iter().filter(|(_, page)| **page == id).map(|(key, _)| *key).collect()
    }

    /// The downloads whose place was chosen start there, or not at all.
    fn start_chosen(&mut self) {
        let chosen = self.chosen.lock().map(|mut chosen| std::mem::take(&mut *chosen)).unwrap_or_default();
        for (request, path) in chosen {
            let asked = self.common.asks.borrow_mut().pending.remove(&request);
            // Gone with its tab meanwhile.
            let Some((id, Pending::Download(args, deferral))) = asked else {
                continue;
            };
            // SAFETY: The event's own arguments and deferral, on this thread.
            unsafe {
                if let Some(path) = path {
                    let line = self.pages.get(&id).map_or_else(|| Line::new(self.owner()), |page| page.line.clone());
                    self.bring(id, args, deferral, Place::Chosen(path), &line);
                } else {
                    let _ = args.SetCancel(true);
                    self.push(Note::DownloadRefused { page: id });
                    let _ = deferral.Complete();
                }
            }
        }
    }

    /// Closes every page before the window goes.
    pub(super) fn close_all(&mut self) {
        self.gone.set(true);
        self.common.post.window_goes(self.wake);
        self.common.packs.window_goes(self.wake);
        // What was said to it and not heard is another's to hear.
        match self.common.post.hearer(self.wake, self.private) {
            Some(window) => window.wake(),
            None => self.common.end_translator(self.private),
        }
        // One made since the notes were last read has no other owner.
        for note in self.notes.borrow_mut().drain(..) {
            if let Note::PageMade { controller, .. } = note {
                let _ = close_unseen(controller);
            }
        }
        for page in self.pages.drain().map(|(_, page)| page).chain(self.closing.take()) {
            Self::release(page);
        }
        for (_, page) in self.parked.borrow_mut().drain() {
            Self::release(page);
        }
        self.waiting.clear();
        self.held.clear();
        self.lose_inspectors();
        self.front = None;
    }

    /// Whether the page in front is at `(x, y)` and hears of drags (visual hosting only: a page in
    /// a window of its own hears of them by itself).
    pub(super) fn takes_drags_at(&self, x: i32, y: i32) -> bool {
        let popup = self.overlay.is_some_and(|o| o.contains(x, y));
        self.shown
            && !popup
            && self.at_point(x, y).and_then(|id| self.page(id)).is_some_and(|page| page.composition.is_some())
    }

    /// The page at this point of the window, of the one in front and the inspector by it.
    fn at_point(&self, x: i32, y: i32) -> Option<u64> {
        let front = self.front?;
        let inspector = self.inspector_bounds().filter(|(_, b)| b.contains(x, y)).map(|(id, _)| id);
        inspector.or_else(|| self.part_of(front).contains(x, y).then_some(front))
    }

    /// Hands the page in front a step of a drag. Returns what letting go there would do, which the
    /// page says.
    pub(super) fn drag_over_page(&mut self, step: &Step) -> DROPEFFECT {
        let (x, y) = step.at;
        let over = self.at_point(x, y).or(self.front);
        if self.dragged_over != over {
            self.drag_left_page();
        }
        let page = over.and_then(|id| self.page(id)).and_then(|page| page.composition.as_ref());
        let (Some(id), Some(data), Some(target)) = (
            over,
            step.data.as_ref(),
            page.and_then(|composition| composition.cast::<ICoreWebView2CompositionController3>().ok()),
        ) else {
            return DROPEFFECT_NONE;
        };
        let part = self.part_of(id);
        let entered = self.dragged_over == over;
        let effect = hand_drag(&target, data, step, (x - part.x, y - part.y), entered);
        self.dragged_over = (step.phase != Phase::Drop).then_some(id);
        effect
    }

    /// The drag left the page it was over, if it was over one.
    pub(super) fn drag_left_page(&mut self) {
        let page = self.dragged_over.take().and_then(|id| self.page(id));
        if let Some(target) = page
            .and_then(|page| page.composition.as_ref())
            .and_then(|composition| composition.cast::<ICoreWebView2CompositionController3>().ok())
        {
            // SAFETY: The page was entered, and is left once.
            let _ = unsafe { target.DragLeave() };
        }
    }

    /// Whether the mouse is on a page, no button held there.
    pub(super) fn has_mouse(&self) -> bool {
        self.shown && self.pointer.inside && !self.pointer.captured
    }

    /// The page at `at` of the window, an extension's popup over the one in front, and its frames.
    pub(super) fn under_mouse(&self, at: (f32, f32)) -> Option<(ICoreWebView2, Vec<ICoreWebView2Frame2>)> {
        let popup = self.overlay.is_some_and(|o| o.contains(at.0 as i32, at.1 as i32));
        let over = if popup { Some(OVERLAY) } else { self.at_point(at.0 as i32, at.1 as i32) };
        let page = over.and_then(|id| self.page(id)).or_else(|| self.pages.get(&self.front?))?;
        Some((page.view.clone(), page.cursor_ask.frames()))
    }

    /// The process of the engine the page in front is in.
    pub(super) fn engine_process(&self) -> Option<u32> {
        let mut process = 0;
        // SAFETY: Reads a number of this thread's page.
        unsafe { self.pages.get(&self.front?)?.view.BrowserProcessId(&mut process) }.ok()?;
        (process != 0).then_some(process)
    }

    /// Hands a mouse message over the page in front to it (visual hosting only). Returns the
    /// message's answer when the page took it.
    pub(super) fn mouse(&mut self, msg: u32, wparam: usize, lparam: isize) -> Option<isize> {
        const WM_MOUSEMOVE: u32 = 0x0200;
        const WM_LBUTTONDOWN: u32 = 0x0201;
        const WM_LBUTTONUP: u32 = 0x0202;
        const WM_RBUTTONDOWN: u32 = 0x0204;
        const WM_RBUTTONUP: u32 = 0x0205;
        const WM_MBUTTONDOWN: u32 = 0x0207;
        const WM_MBUTTONUP: u32 = 0x0208;
        const WM_MOUSEWHEEL: u32 = 0x020A;
        const WM_XBUTTONDOWN: u32 = 0x020B;
        const WM_XBUTTONUP: u32 = 0x020C;
        const WM_MOUSEHWHEEL: u32 = 0x020E;
        const WM_MOUSELEAVE: u32 = 0x02A3;
        const WM_CAPTURECHANGED: u32 = 0x0215;

        if !tells_of_mouse(msg) {
            return None;
        }
        // The popup takes the mouse over it, and keeps it while a button pressed there is held.
        let (mx, my) = (
            i32::from((lparam & 0xFFFF) as u16 as i16),
            i32::from(((lparam >> 16) & 0xFFFF) as u16 as i16),
        );
        let wheel_msg = matches!(msg, WM_MOUSEWHEEL | WM_MOUSEHWHEEL);
        let over = |o: Bounds| {
            let (x, y) = if wheel_msg {
                let mut pt = windows::Win32::Foundation::POINT { x: mx, y: my };
                // SAFETY: Maps a screen point into this thread's window.
                let _ = unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut pt) };
                (pt.x, pt.y)
            } else {
                (mx, my)
            };
            o.contains(x, y)
        };
        let on_popup = self.overlay.is_some_and(over) || (self.on_overlay && self.pointer.captured);
        // The Web Inspector's part is its own. The one a button is held on keeps the mouse.
        let on_inspector = match self.inspector_bounds() {
            Some(_) if self.pointer.captured => self.on_inspector,
            Some((_, b)) if msg != WM_MOUSELEAVE && msg != WM_CAPTURECHANGED => over(b),
            Some(_) => self.on_inspector,
            None => false,
        };
        if on_inspector != self.on_inspector {
            // The mouse went from one to the other: the one before hears that it left.
            let before = if self.on_inspector { self.front.map(page_of) } else { self.front };
            if self.pointer.inside
                && let Some(left) = before.and_then(|id| self.page(id)).and_then(|page| page.composition.as_ref())
            {
                // SAFETY: Hands this thread's page a mouse event.
                let _ = unsafe {
                    left.SendMouseInput(COREWEBVIEW2_MOUSE_EVENT_KIND(WM_MOUSELEAVE as i32), COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS(0), 0, WvPoint { x: 0, y: 0 })
                };
            }
            self.on_inspector = on_inspector;
        }
        let target = if on_popup && self.pages.contains_key(&OVERLAY) {
            OVERLAY
        } else if on_inspector {
            page_of(self.front?)
        } else {
            self.front?
        };
        if matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
            self.on_overlay = target == OVERLAY;
        }
        let composition = self
            .page(target)
            .filter(|_| self.shown)?
            .composition
            .clone()?;
        let send = |kind: u32, keys: usize, data: u32, x: i32, y: i32| {
            // SAFETY: Hands this thread's page a mouse event at a point in its own pixels.
            let _ = unsafe {
                composition.SendMouseInput(
                    COREWEBVIEW2_MOUSE_EVENT_KIND(kind as i32),
                    COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS((keys & 0xFFFF) as i32),
                    data,
                    WvPoint { x, y },
                )
            };
        };
        let b = if target == OVERLAY { self.overlay.unwrap_or(self.bounds) } else { self.part_of(target) };
        match msg {
            WM_MOUSELEAVE => {
                // Not while a button pressed on the page is held: a page told that the mouse left
                // forgets the press, and with it a drag about to start. It hears of it on release.
                if self.pointer.inside && !self.pointer.captured {
                    self.pointer.inside = false;
                    send(WM_MOUSELEAVE, 0, 0, 0, 0);
                }
                None
            }
            WM_CAPTURECHANGED => {
                self.pointer.captured = false;
                None
            }
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP
            | WM_MBUTTONDOWN | WM_MBUTTONUP | WM_XBUTTONDOWN | WM_XBUTTONUP | 0x0203 | 0x0206
            | 0x0209 | 0x020D | WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let wheel = matches!(msg, WM_MOUSEWHEEL | WM_MOUSEHWHEEL);
                let (mut x, mut y) = (
                    i32::from((lparam & 0xFFFF) as u16 as i16),
                    i32::from(((lparam >> 16) & 0xFFFF) as u16 as i16),
                );
                if wheel {
                    // The wheel's point is on the screen.
                    let mut pt = windows::Win32::Foundation::POINT { x, y };
                    // SAFETY: Maps a screen point into this thread's window.
                    let _ = unsafe {
                        windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut pt)
                    };
                    (x, y) = (pt.x, pt.y);
                }
                let inside = b.contains(x, y);
                if !inside && !self.pointer.captured {
                    if self.pointer.inside {
                        self.pointer.inside = false;
                        send(WM_MOUSELEAVE, 0, 0, 0, 0);
                    }
                    return None;
                }
                if inside && !self.pointer.inside {
                    self.pointer.inside = true;
                    track_leave(self.hwnd);
                }
                let down = matches!(
                    msg,
                    WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_XBUTTONDOWN
                );
                let up = matches!(msg, WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_XBUTTONUP);
                if down || msg == WM_MBUTTONUP {
                    self.middle.set((msg == WM_MBUTTONUP).then(Instant::now));
                }
                if down {
                    self.pointer.captured = true;
                    // SAFETY: Keeps the mouse while a button pressed on the page is held.
                    unsafe {
                        windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(self.hwnd);
                    }
                }
                let data = if wheel || matches!(msg, WM_XBUTTONDOWN | WM_XBUTTONUP | 0x020D) {
                    ((wparam >> 16) & 0xFFFF) as u32
                } else {
                    0
                };
                send(msg, wparam, data, x - b.x, y - b.y);
                if msg == WM_MOUSEMOVE
                    && let Some(page) = self.page_mut(target).filter(|page| page.cursor_hidden && !page.cursor_ask.is_taken())
                {
                    page.cursor_ask.ask(&page.view, std::time::Instant::now());
                }
                if up && (wparam & 0x73) == 0 {
                    self.pointer.captured = false;
                    if self.on_inspector {
                        self.inspector_sized();
                    }
                    // SAFETY: Lets the mouse go once no button is held, only when this window has
                    // it: a menu that opened from the press (a `<select>`'s list) keeps it.
                    unsafe {
                        use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture};
                        if GetCapture() == self.hwnd {
                            let _ = ReleaseCapture();
                        }
                    }
                    if inside {
                        // A leave that came while it was held was not passed on: ask again.
                        track_leave(self.hwnd);
                    } else if self.pointer.inside {
                        self.pointer.inside = false;
                        send(WM_MOUSELEAVE, 0, 0, 0, 0);
                    }
                }
                if down {
                    // The page takes the keyboard; it says so with `Note::Focused`.
                    self.focus(target);
                }
                Some(if matches!(msg, WM_XBUTTONDOWN | WM_XBUTTONUP) { 1 } else { 0 })
            }
            _ => None,
        }
    }
}

/// Hands `target` a step of a drag, at a point of its own, once `entered`. Returns what letting go
/// there would do.
pub(super) fn hand_drag(
    target: &ICoreWebView2CompositionController3,
    data: &windows::Win32::System::Com::IDataObject,
    step: &Step,
    (x, y): (i32, i32),
    entered: bool,
) -> DROPEFFECT {
    let raw = windows::core::Interface::as_raw(data);
    // SAFETY: The same COM object, seen through the other `windows` version; borrowed for the
    // calls below, which take a reference of their own if they keep it.
    let Some(data) = (unsafe { windows_wv::Win32::System::Com::IDataObject::from_raw_borrowed(&raw) }) else {
        return DROPEFFECT_NONE;
    };
    let at = WvPoint { x, y };
    let mut effect = step.effect.0;
    // SAFETY: Steps of the drag going on, told to this thread's page in the order they come: it is
    // entered before it hears of anything else.
    let told = unsafe {
        if !entered {
            let first = target.DragEnter(data, step.keys, at, &mut effect);
            if step.phase != Phase::Drop {
                first
            } else {
                effect = step.effect.0;
                target.Drop(data, step.keys, at, &mut effect)
            }
        } else if step.phase == Phase::Drop {
            target.Drop(data, step.keys, at, &mut effect)
        } else {
            target.DragOver(step.keys, at, &mut effect)
        }
    };
    if told.is_ok() { DROPEFFECT(effect) } else { DROPEFFECT_NONE }
}

/// Whether a message of the window's says where the mouse is, or that it is gone. The window hands
/// over every one it gets, and any other has something else where these have a point: taken for the
/// mouse at 0,0, it had the Web Inspector told that the mouse had left it, again and again.
fn tells_of_mouse(msg: u32) -> bool {
    const WM_MOUSEFIRST: u32 = 0x0200;
    const WM_MOUSELAST: u32 = 0x020E;
    const WM_CAPTURECHANGED: u32 = 0x0215;
    const WM_MOUSELEAVE: u32 = 0x02A3;
    matches!(msg, WM_MOUSEFIRST..=WM_MOUSELAST | WM_CAPTURECHANGED | WM_MOUSELEAVE)
}

/// Asks for `WM_MOUSELEAVE` when the mouse leaves the window.
pub(super) fn track_leave(hwnd: HWND) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
    let mut tme = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE,
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    // SAFETY: Tracks the mouse over this thread's window.
    let _ = unsafe { TrackMouseEvent(&mut tme) };
}

impl Drop for Web {
    fn drop(&mut self) {
        self.close_all();
    }
}

/// The HTTPS address to try first for `url`, when it is a plain `http://` one that is not
/// local and has not already failed over HTTPS.
pub(super) fn https_upgrade(url: &str, allowed: &std::collections::HashSet<String>) -> Option<String> {
    let rest = url.strip_prefix("http://")?;
    let host = rest.split(['/', ':', '?', '#']).next().unwrap_or("").to_ascii_lowercase();
    let local = host == "localhost"
        || host.ends_with(".local")
        || host.ends_with(".localhost")
        || host.split('.').count() == 4 && host.split('.').all(|p| p.parse::<u8>().is_ok());
    (!host.is_empty() && !local && !allowed.contains(&host)).then(|| format!("https://{rest}"))
}

/// The engine's version, as the runtime installed says it.
pub(super) fn engine_version() -> String {
    let mut version = PWSTR::null();
    // SAFETY: Reads the runtime's version string, which the call allocates and we take.
    let ok = unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut version) }.is_ok();
    if ok && !version.is_null() {
        take_pwstr(version)
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each time a page says something the window is woken, by a message with no point in it. Taken
    /// for the mouse at 0,0, it made the mark of the Web Inspector blink with the mouse still on it.
    #[test]
    fn a_click_is_told_to_the_extensions_own_worker_alone() {
        let event = |kind: &str, url: &str| serde_json::json!({"sessionId": "S1", "targetInfo": {"type": kind, "url": url}}).to_string();
        let home = "chrome-extension://abc/";
        assert_eq!(worker_of(&event("service_worker", "chrome-extension://abc/w.js"), home).as_deref(), Some("S1"));
        assert_eq!(worker_of(&event("service_worker", "chrome-extension://abcd/w.js"), home), None);
        assert_eq!(worker_of(&event("worker", "chrome-extension://abc/w.js"), home), None);
        assert_eq!(worker_of("not json", home), None);
        let versions = |status: &str, url: &str| serde_json::json!({"versions": [{"runningStatus": status, "scriptURL": url}]}).to_string();
        assert!(is_awake(&versions("running", "chrome-extension://abc/w.js"), home));
        assert!(!is_awake(&versions("starting", "chrome-extension://abc/w.js"), home));
        assert!(!is_awake(&versions("running", "chrome-extension://abcd/w.js"), home) && !is_awake("", home));
        // The page's address goes in as text, whatever it has in it.
        let script = CLICK_SCRIPT.replace(PAGE_MARK, &serde_json::Value::from("https://a.b/\"+x+\"").to_string());
        assert!(script.contains(r#"const page = "https://a.b/\"+x+\"";"#) && !script.contains(PAGE_MARK));
    }

    #[test]
    fn a_popup_hangs_from_the_middle_of_its_button_and_stays_in_the_window() {
        let pages = Bounds { x: 0, y: 52, width: 1200, height: 700 };
        let at = |x: i32, size: (i32, i32), s: f32| hung_from((x, 58), size, pages, s);
        assert_eq!(at(600, (300, 200), 1.0), Bounds { x: 450, y: 58, width: 300, height: 200 });
        assert_eq!(at(30, (300, 200), 1.0).x, 8);
        let end = at(1190, (300, 200), 1.0);
        assert_eq!(end.x + end.width, 1192);
        assert_eq!((at(600, (0, 0), 1.0).width, at(600, (9999, 9999), 1.0).width), (50, 800));
        let tall = at(600, (400, 9999), 2.0);
        assert_eq!((tall.width, tall.y + tall.height), (800, 752 - 16), "no taller than the window has room for");
        let narrow = hung_from((100, 58), (800, 600), Bounds { width: 400, ..pages }, 1.0);
        assert_eq!((narrow.x, narrow.width), (8, 384));
    }

    #[test]
    fn only_the_mouses_messages_say_where_the_mouse_is() {
        for msg in (0x0200..=0x020E).chain([0x0215, 0x02A3]) {
            assert!(tells_of_mouse(msg), "{msg:#06x}");
        }
        // Null, paint, cursor, hit test, the frame's mouse, key, timer.
        for msg in [crate::app_window::WM_APP_WINDOW_WAKE, 0x0000, 0x000F, 0x0020, 0x0084, 0x00A0, 0x0100, 0x0113, 0x02A2] {
            assert!(!tells_of_mouse(msg), "{msg:#06x}");
        }
    }

    #[test]
    fn a_page_left_alone_goes_only_to_the_web() {
        for web in ["https://a.com/x?y=1#z", "http://a.com/", "HTTPS://a.com/"] {
            assert_eq!(goes_alone(web), web);
        }
        for other in ["", "about:blank", "file:///C:/a.html", "edge://settings", "mako://start", "javascript:alert(1)", "data:text/html,a", "httpsé"] {
            assert_eq!(goes_alone(other), "about:blank");
        }
    }

    #[test]
    fn a_private_windows_engine_differs_only_where_the_cookies_do() {
        let with = |cookies| SonariSettings { third_party_cookies: cookies, ..SonariSettings::default() };
        let same = |set: &SonariSettings| engine_flags(set, true) == engine_flags(set, false);
        assert!(same(&with(ThirdPartyCookies::Allow)) && same(&with(ThirdPartyCookies::Block)));
        let apart = with(ThirdPartyCookies::BlockInPrivate);
        assert!(!same(&apart));
        assert!(engine_flags(&apart, true).contains("third-party-cookie"));
        assert!(!engine_flags(&apart, false).contains("third-party-cookie"));
        // No extension of Sonari's reaches a private page: its engine is told of the letters.
        let large = SonariSettings { least_font: 14, ..with(ThirdPartyCookies::Allow) };
        assert!(engine_flags(&large, true).contains("minimumFontSize=14") && !engine_flags(&large, false).contains("minimumFontSize"));
    }

    #[test]
    fn light_pages_are_darkened_only_where_that_is_wanted() {
        let mut set = SonariSettings { theme: ThemeChoice::Dark, darken: true, ..SonariSettings::default() };
        assert!(darkens(&set, "https://a.com/"));
        assert!(!darkens(&set, "about:blank") && !darkens(&set, "file:///C:/a.html"));
        set.sites.entry("a.com".into()).or_default().darken = Some(false);
        assert!(!darkens(&set, "https://a.com/x") && darkens(&set, "https://b.com/"));
        set.theme = ThemeChoice::Light;
        assert!(!darkens(&set, "https://b.com/"));
        set.theme = ThemeChoice::Dark;
        set.darken = false;
        assert!(!darkens(&set, "https://b.com/"));
    }

    #[test]
    fn only_an_empty_tab_has_the_interfaces_colour_behind() {
        assert!(is_bare("about:blank", false) && is_bare("about:blank#top", false));
        for page in ["https://a.com/", "http://127.0.0.1:8080/x", "file:///C:/a.html", "data:text/html,a", "chrome-extension://abc/popup.html", "about:blankets"] {
            assert!(!is_bare(page, false), "{page} is read on white");
        }
        assert!(!is_bare("about:blank", true), "a page writes in the one it opened");
    }

    #[test]
    fn plain_http_is_tried_over_https_except_where_it_cannot_be() {
        let none = std::collections::HashSet::new();
        assert_eq!(https_upgrade("http://example.com/a?b", &none).as_deref(), Some("https://example.com/a?b"));
        assert_eq!(https_upgrade("https://example.com", &none), None);
        assert_eq!(https_upgrade("http://localhost:3000", &none), None);
        assert_eq!(https_upgrade("http://192.168.0.1/", &none), None);
        let mut failed = std::collections::HashSet::new();
        failed.insert("old.example".to_string());
        assert_eq!(https_upgrade("http://old.example/", &failed), None);
    }
}

#[cfg(test)]
mod menu_tests {
    use super::plain_label;

    #[test]
    fn access_key_marks_leave_the_labels() {
        assert_eq!(plain_label("&Copiar"), "Copiar");
        assert_eq!(plain_label("Vo&ltar"), "Voltar");
        assert_eq!(plain_label("A && B"), "A & B");
    }
}

#[cfg(test)]
mod slide_tests {
    use super::{WvRect, moves_later, told_later, waits};

    #[test]
    fn only_the_page_seen_follows_a_sliding_bar() {
        // Hidden before and still: it waits for the end, and only for as long as a bar slides.
        assert!(waits(Some(false), false, true));
        assert!(!waits(Some(false), false, false));
        // The one in front follows every step.
        assert!(!waits(Some(true), true, true));
        // Tabs switched in the middle of it: the one leaving is hidden, the other one comes.
        assert!(!waits(Some(true), false, true));
        assert!(!waits(Some(false), true, true));
        // New, from another window or with a new scale: told, whatever goes on.
        assert!(!waits(None, false, true));
    }

    #[test]
    fn the_engine_hears_where_a_page_is_once_the_bar_stopped() {
        let at = |x: i32, y: i32, w: i32, h: i32| WvRect { left: x, top: y, right: x + w, bottom: y + h };
        let told = Some(at(264, 52, 1494, 808));
        // The sidebar and the bars over the page move it: its picture alone follows.
        assert!(moves_later(told, at(130, 52, 1494, 808), true, true));
        assert!(moves_later(told, at(264, 40, 1494, 808), true, true));
        // The slide is over: told.
        assert!(!moves_later(told, at(0, 52, 1494, 808), true, false));
        // A new size, a page never told, one with no picture of its own: told on the way too.
        assert!(!moves_later(told, at(130, 52, 1230, 808), true, true));
        assert!(!moves_later(None, at(130, 52, 1494, 808), true, true));
        assert!(!moves_later(told, at(130, 52, 1494, 808), false, true));
    }

    #[test]
    fn a_page_gone_to_the_back_is_told_once_another_took_its_place() {
        assert!(told_later(Some(true), false, true));
        // The one in front, one hidden already and one never told are not waited with.
        assert!(!told_later(Some(true), true, true));
        assert!(!told_later(Some(false), false, true));
        assert!(!told_later(None, false, true));
        // Nor any when nothing takes its place, or the window itself is out of sight.
        assert!(!told_later(Some(true), false, false));
    }
}
