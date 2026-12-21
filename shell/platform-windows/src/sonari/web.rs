//! Sonari's pages: Microsoft Edge WebView2, the engine Windows itself keeps up to date.
//!
//! Each tab is one WebView2 controller. In a window with the compositor backdrop a page renders
//! into a visual of the window's own (visual hosting): it sits above the drawn chrome, inside the
//! window's squircle, and Sonari hands it its mouse. Without one, the page is a child window.
//!
//! WebView2 calls back on this thread from inside the message loop. The callbacks only queue a
//! [`Note`] and wake the window: the app reads them when it is not borrowed.

use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    AcceleratorKeyPressedEventHandler, BasicAuthenticationRequestedEventHandler,
    BytesReceivedChangedEventHandler, ContextMenuRequestedEventHandler, ScriptDialogOpeningEventHandler,
    StatusBarTextChangedEventHandler, DOMContentLoadedEventHandler, WebMessageReceivedEventHandler,
    FindActiveMatchIndexChangedEventHandler, FindMatchCountChangedEventHandler,
    CapturePreviewCompletedHandler, DownloadStartingEventHandler, StateChangedEventHandler,
    ContainsFullScreenElementChangedEventHandler, FaviconChangedEventHandler,
    GetFaviconCompletedHandler, IsDocumentPlayingAudioChangedEventHandler,
    PermissionRequestedEventHandler, ProcessFailedEventHandler, ZoomFactorChangedEventHandler,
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
use shell_core::sonari::settings::{
    AutoPlay, Permission, PermissionKind, PopUps, SonariSettings, ThemeChoice, ThirdPartyCookies,
    TrackingLevel, site_key,
};
use windows::UI::Composition::ContainerVisual;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};
use windows_core_wv::{BOOL, HSTRING, Interface, PCWSTR, PWSTR};
use windows_wv::Win32::Foundation::{HWND as WvHwnd, POINT as WvPoint, RECT as WvRect};

use super::dialog::{Answer, Ask, AskKind};
use super::image;
use crate::app_window::{AppWakeHandle, WinModifiers};

/// What a page says its colour is: its `theme-color`, else what is behind its top.
const TINT_SCRIPT: &str = "(() => { const m = document.querySelector('meta[name=\"theme-color\"]'); \
    if (m && m.content) return m.content; \
    const top = document.elementFromPoint(innerWidth / 2, 2); \
    let e = top; while (e) { const c = getComputedStyle(e).backgroundColor; \
    if (c && !c.startsWith('rgba(0, 0, 0, 0)') && c !== 'transparent') return c; e = e.parentElement; } \
    return getComputedStyle(document.body).backgroundColor; })()";

/// A favicon's largest side, in pixels.
const ICON_MOST: u32 = 64;
/// A tab preview's largest side, in pixels.
const PREVIEW_MOST: u32 = 480;

/// What the pages said, waiting for the app.
pub(super) enum Note {
    /// The engine started, or is not there (`false`): no runtime, or it failed.
    Engine(bool),
    /// A page could not be made.
    Failed { id: u64 },
    Starting { id: u64 },
    /// The page finished loading, or failed to (`ok` false, with the engine's error status).
    Finished { id: u64, ok: bool, status: i32 },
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
    Favicon { id: u64, icon: Option<IconBitmap> },
    Audio { id: u64, playing: bool },
    /// The page's zoom changed (Ctrl and the wheel, Ctrl and +).
    Zoom { id: u64, zoom: f64 },
    /// A picture of the page, for the tab overview.
    Preview { id: u64, image: Option<IconBitmap> },
    /// A pop-up window the page asked for was blocked.
    PopupBlocked,
    /// The Chrome Web Store's page called one of the functions Sonari gives it (as JSON).
    Store { id: u64, message: String },
    /// The page asked for `kind` (whatever the answer).
    PermissionSeen { id: u64, kind: PermissionKind },
    /// Site `id`'s cookies were counted.
    SiteCookies { id: u64, count: usize },
    /// Site `id`'s cookies and data were cleared.
    SiteCleared { id: u64 },
    /// The search found `count` matches of its term, `active` the one in front.
    FindCount { id: u64, count: i32, active: i32 },
    /// The extensions the engine has, after asking or changing them.
    Extensions(Vec<ExtensionInfo>),
    /// An extension was added from `folder`, under the engine's `id`.
    ExtensionAdded { id: String, folder: PathBuf },
    /// The engine would not add an extension.
    ExtensionFailed,
    /// Where the link under the mouse goes (empty when there is none), for the status bar.
    Status { id: u64, text: String },
    /// The page asks something (a permission, alert, sign-in) and waits for the answer.
    Ask(Ask),
    /// The floating popup's page is this big.
    OverlaySize { width: i32, height: i32 },
    /// The tabs the popup's extension sees (DevTools' answer): which of them the page is.
    OverlayTabs(String),
    /// The floating popup closed itself.
    OverlayClosed,
    /// The page was right-clicked: its menu, waiting for the choice.
    ContextMenu { request: u64, tab: u64, items: Vec<PageMenuItem> },
    /// The page's process ended.
    Crashed { id: u64 },
    /// The page's own colour (its `theme-color`, else its background), for the toolbar.
    Tint { id: u64, color: Option<u32> },
    /// A file started coming; Sonari's list shows it instead of the engine's.
    DownloadStarted {
        key: u64,
        url: String,
        path: String,
        total: Option<u64>,
    },
    DownloadProgress { key: u64, received: u64 },
    DownloadState { key: u64, state: DownloadEnd },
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
    Interrupted,
    Resumed,
}

/// A page's request for a new one, held open until its tab's page exists.
pub(super) struct Popup {
    pub(super) url: String,
    /// Asked for by a click (a link to a new window), not by a script on its own.
    pub(super) user: bool,
    args: ICoreWebView2NewWindowRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
}

/// How a page starts.
enum Start {
    Url(String),
    Popup(Popup),
}

/// A question the engine is holding a page on, until it is answered.
enum Pending {
    Permission(ICoreWebView2PermissionRequestedEventArgs, ICoreWebView2Deferral),
    Script(ICoreWebView2ScriptDialogOpeningEventArgs, ICoreWebView2Deferral),
    SignIn(ICoreWebView2BasicAuthenticationRequestedEventArgs, ICoreWebView2Deferral),
    Menu(ICoreWebView2ContextMenuRequestedEventArgs, ICoreWebView2Deferral),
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
            }
        }
    }
}

/// One entry of the page's context menu, as the engine offers it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PageMenuItem {
    pub label: String,
    pub command: i32,
    pub enabled: bool,
    pub checked: bool,
    pub separator: bool,
    pub shortcut: String,
    pub children: Vec<PageMenuItem>,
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

/// What runs on every page, and does something only on the Chrome Web Store's.
const STORE_SCRIPT: &str = include_str!("store.js");
/// The store's pages, the only ones heard.
const STORE_ORIGIN: &str = "https://chromewebstore.google.com/";

/// Runs DevTools method `method` with `params` (JSON) on `view`, then `done`.
fn devtools(view: &ICoreWebView2, method: &str, params: &str, done: impl FnOnce() + 'static) {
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
fn ask_devtools(view: &ICoreWebView2, method: &str, params: &str, done: impl FnOnce(String) + 'static) {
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

/// Sizes an extension's popup to its page, and again as the page changes.
const FIT_SCRIPT: &str = include_str!("popup_fit.js");
/// Asks the extension which tabs it sees.
const TABS_SCRIPT: &str = include_str!("popup_tabs.js");
/// Answers a popup's question for the tab in front with the page's.
const SHIM_SCRIPT: &str = include_str!("popup_shim.js");
/// Where the shim takes the page's tab.
const TAB_MARK: &str = "__SONARI_TAB__";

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
        | Note::Zoom { id, .. }
        | Note::Preview { id, .. }
        | Note::Store { id, .. }
        | Note::PermissionSeen { id, .. }
        | Note::SiteCookies { id, .. }
        | Note::SiteCleared { id }
        | Note::FindCount { id, .. }
        | Note::Status { id, .. }
        | Note::Crashed { id }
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

/// The site `url` is on, as a question names it.
fn origin_of(url: &str) -> String {
    site_key(url).unwrap_or_else(|| url.to_string())
}

struct Page {
    controller: ICoreWebView2Controller,
    composition: Option<ICoreWebView2CompositionController>,
    view: ICoreWebView2,
    /// Its own place in the window's visual tree (visual hosting only).
    visual: Option<ContainerVisual>,
    cursor: u16,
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

/// All of a window's pages.
pub(super) struct Web {
    hwnd: HWND,
    host: Option<ContainerVisual>,
    environment: Option<ICoreWebView2Environment>,
    failed: bool,
    pages: HashMap<u64, Page>,
    /// Pages asked for before the engine or their controller was there.
    waiting: HashMap<u64, Start>,
    notes: Rc<RefCell<VecDeque<Note>>>,
    wake: AppWakeHandle,
    claims: fn(u16, WinModifiers) -> bool,
    front: Option<u64>,
    bounds: Bounds,
    scale: f32,
    shown: bool,
    pointer: Pointer,
    /// The pages' language, to start the engine again with.
    language: String,
    /// Whether the engine is asked to run extensions: not when another window of the same profile
    /// already started without them (the engine wants one set of options for a profile).
    extensions_on: bool,
    /// The page floating over the others (an extension's popup), and where it is.
    overlay: Option<Bounds>,
    /// The popup's address, the address of the page it is about, whether it has been told which
    /// tab that page is, and whether it is ready to be seen.
    overlay_url: String,
    overlay_for: Option<String>,
    overlay_probed: bool,
    overlay_ready: bool,
    /// The mouse went down on it, and stays with it until let go.
    on_overlay: bool,
    /// What to do with extensions once a page (and so the profile) is there.
    extension_queue: Vec<ExtensionOp>,
    /// Questions pages are waiting on.
    asks: Rc<RefCell<Asks>>,
    /// Pages of a private window: nothing they do is kept.
    private: bool,
    /// What the pages are allowed, read by the callbacks that must answer at once.
    policy: Rc<RefCell<SonariSettings>>,
    /// Whether the profile (tracking prevention, downloads) has been set up.
    profiled: bool,
    /// Hosts that answered over HTTPS with an error: they are let through on `http://`.
    http_allowed: Rc<RefCell<std::collections::HashSet<String>>>,
    /// The colour pages show before they draw.
    backdrop: std::cell::Cell<u32>,
    /// Chrome's User-Agent for this engine, and the DevTools parameters for its client hints.
    chrome: (String, String),
    /// The engine's own user agent, before any setting changed it.
    default_agent: RefCell<Option<String>>,
    /// The files coming, by the key their notes carry.
    downloads: Rc<RefCell<HashMap<u64, ICoreWebView2DownloadOperation>>>,
    next_download: Rc<RefCell<u64>>,
}

/// `%LOCALAPPDATA%\MakoShell\Sonari`: the pages' cookies, cache and storage.
fn data_folder() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("MakoShell")
        .join("Sonari")
}

fn wv_hwnd(hwnd: HWND) -> WvHwnd {
    WvHwnd(hwnd.0)
}

fn read(get: impl FnOnce(&mut PWSTR) -> windows_core_wv::Result<()>) -> String {
    let mut text = PWSTR::null();
    if get(&mut text).is_ok() && !text.is_null() {
        take_pwstr(text)
    } else {
        String::new()
    }
}

fn read_bool(get: impl FnOnce(&mut BOOL) -> windows_core_wv::Result<()>) -> bool {
    let mut value = BOOL::default();
    get(&mut value).is_ok() && value.as_bool()
}

fn modifiers_now() -> WinModifiers {
    // SAFETY: Reads this thread's keyboard state.
    let down = |key: u16| unsafe { GetKeyState(key as i32) } < 0;
    WinModifiers {
        ctrl: down(VK_CONTROL.0),
        shift: down(VK_SHIFT.0),
        alt: down(VK_MENU.0),
    }
}

impl Web {
    /// Starts the engine for the pages of `hwnd`. `host` is the window's own visual for visual
    /// hosting, `language` the pages' (`en-US`), and `claims` which keys the app keeps even
    /// while a page has the keyboard.
    pub(super) fn start(
        hwnd: HWND,
        host: Option<ContainerVisual>,
        wake: AppWakeHandle,
        language: &str,
        claims: fn(u16, WinModifiers) -> bool,
        private: bool,
        settings: &SonariSettings,
    ) -> Self {
        let mut web = Self {
            hwnd,
            host,
            environment: None,
            failed: false,
            pages: HashMap::new(),
            waiting: HashMap::new(),
            notes: Rc::default(),
            wake,
            claims,
            front: None,
            bounds: Bounds::default(),
            scale: 1.0,
            shown: true,
            pointer: Pointer::default(),
            asks: Rc::default(),
            language: language.to_string(),
            extensions_on: true,
            extension_queue: Vec::new(),
            overlay: None,
            overlay_url: String::new(),
            overlay_for: None,
            overlay_probed: false,
            overlay_ready: false,
            on_overlay: false,
            private,
            policy: Rc::new(RefCell::new(settings.clone())),
            profiled: false,
            http_allowed: Rc::default(),
            default_agent: RefCell::new(None),
            chrome: shell_core::sonari::settings::chrome_identity(&engine_version()),
            backdrop: std::cell::Cell::new(0xFF_1C1C1E),
            downloads: Rc::default(),
            next_download: Rc::default(),
        };
        if web.create_environment().is_err() {
            web.failed = true;
            web.push(Note::Engine(false));
        }
        web
    }

    fn push(&self, note: Note) {
        self.notes.borrow_mut().push_back(note);
        self.wake.wake();
    }

    fn create_environment(&self) -> windows_core_wv::Result<()> {
        let language = self.language.as_str();
        let options = CoreWebView2EnvironmentOptions::default();
        // SAFETY: Plain settings on an options object nobody else holds yet.
        unsafe {
            options.set_language(language.to_string());
            options.set_scroll_bar_style(COREWEBVIEW2_SCROLLBAR_STYLE_FLUENT_OVERLAY);
            let policy = match self.policy.borrow().auto_play {
                AutoPlay::AllowAll => "no-user-gesture-required",
                AutoPlay::StopMediaWithSound | AutoPlay::NeverAutoPlay => {
                    "document-user-activation-required"
                }
            };
            let set = self.policy.borrow();
            let mut flags = vec![format!("--autoplay-policy={policy}")];
            if !set.hardware_acceleration {
                flags.push("--disable-gpu".to_string());
            }
            let block_cookies = match set.third_party_cookies {
                ThirdPartyCookies::Block => true,
                ThirdPartyCookies::BlockInPrivate => self.private,
                ThirdPartyCookies::Allow => false,
            };
            if block_cookies {
                flags.push("--test-third-party-cookie-phaseout".to_string());
            }
            options.set_additional_browser_arguments(flags.join(" "));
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
        let folder = HSTRING::from(data_folder().as_os_str());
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

    /// Opens a page `id` on `url`, as soon as the engine is there.
    pub(super) fn open(&mut self, id: u64, url: &str) {
        self.begin(id, Start::Url(url.to_string()));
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
        let tell = self.teller();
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
        let tell = self.teller();
        devtools(view, "Storage.clearDataForOrigin", &params, move || tell(Note::SiteCleared { id }));
    }

    /// Sends page `id` a message as JSON (the store's answers).
    pub(super) fn post_json(&self, id: u64, json: &str) {
        if let Some(view) = self.view(id) {
            // SAFETY: A message to this thread's page.
            let _ = unsafe { view.PostWebMessageAsJson(&HSTRING::from(json)) };
        }
    }

    /// The colour every page shows before it draws (the interface's background).
    pub(super) fn set_backdrop(&self, argb: u32) {
        if self.backdrop.replace(argb) == argb {
            return;
        }
        for page in self.pages.values() {
            if let Ok(c2) = page.controller.cast::<ICoreWebView2Controller2>() {
                // SAFETY: A setting of this thread's page.
                let _ = unsafe {
                    c2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR {
                        A: 255,
                        R: (argb >> 16) as u8,
                        G: (argb >> 8) as u8,
                        B: argb as u8,
                    })
                };
            }
        }
    }

    /// Opens `url` (an extension's popup) floating at `bounds` over the page in front, which is at
    /// `page`. It shows once it knows that page as its tab and has its own size.
    pub(super) fn open_overlay(&mut self, url: &str, bounds: Bounds, page: Option<&str>) {
        self.close_overlay();
        self.overlay = Some(bounds);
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
        self.overlay_ready = true;
        self.measure_overlay();
        self.place();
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
                self.overlay_ready = true;
                self.measure_overlay();
                self.place();
            }
        }
    }

    pub(super) fn close_overlay(&mut self) {
        if self.overlay.take().is_some() {
            self.on_overlay = false;
            self.close(OVERLAY);
        }
    }

    pub(super) fn overlay(&self) -> Option<Bounds> {
        self.overlay
    }

    /// The popup's page is `width` by `height` CSS pixels: it takes that size, as Chrome's do,
    /// from 25 by 25 to 800 by 600 and inside the window, keeping its right edge.
    fn fit_overlay(&mut self, width: i32, height: i32) {
        let s = self.scale.max(0.5);
        let px = |css: i32| (css as f32 * s).round() as i32;
        let most = (px(800).min(self.bounds.width.max(200) - 16), px(600).min(self.bounds.height.max(200) - 16));
        if let Some(b) = self.overlay.as_mut() {
            let right = b.x + b.width;
            b.width = px(width.max(25)).min(most.0);
            b.height = px(height.max(25)).min(most.1);
            b.x = right - b.width;
        }
        self.place();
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
                    if result.is_ok()
                        && let Ok(serde_json::Value::Array(size)) = serde_json::from_str::<serde_json::Value>(&json)
                        && let (Some(w), Some(h)) = (size.first().and_then(|v| v.as_i64()), size.get(1).and_then(|v| v.as_i64()))
                    {
                        tell(Note::OverlaySize { width: w as i32, height: h as i32 });
                    }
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

    fn run_extension_queue(&mut self, view: &ICoreWebView2) {
        if self.extension_queue.is_empty() {
            return;
        }
        if let Some(profile) = profile_of(view) {
            for op in std::mem::take(&mut self.extension_queue) {
                run_extension(profile.clone(), op, self.teller());
            }
        }
    }

    fn teller(&self) -> impl Fn(Note) + Clone + 'static {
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

    fn begin(&mut self, id: u64, start: Start) {
        if self.failed {
            return;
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
        let parent = wv_hwnd(self.hwnd);
        let asked = if self.host.is_some() {
            let handler = CreateCoreWebView2CompositionControllerCompletedHandler::create(
                Box::new(move |result, composition: Option<ICoreWebView2CompositionController>| {
                    let composition = result.ok().and(composition);
                    let controller = composition.as_ref().and_then(|c| c.cast().ok());
                    notes.borrow_mut().push_back(Note::PageMade {
                        id,
                        controller,
                        composition,
                    });
                    wake.wake();
                    Ok(())
                }),
            );
            match self.private_options(&environment) {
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
                    notes.borrow_mut().push_back(Note::PageMade {
                        id,
                        controller,
                        composition: None,
                    });
                    wake.wake();
                    Ok(())
                },
            ));
            match self.private_options(&environment) {
                // SAFETY: Asks for a private page in a child window of this window.
                Some((env, options)) => unsafe {
                    env.CreateCoreWebView2ControllerWithOptions(parent, &options, &handler)
                },
                // SAFETY: Asks for a page in a child window of this thread's window.
                None => unsafe { environment.CreateCoreWebView2Controller(parent, &handler) },
            }
        };
        if asked.is_err() {
            self.waiting.remove(&id);
            self.push(Note::Failed { id });
        }
    }

    /// The options of a private page, when this window is one and the runtime can.
    fn private_options(
        &self,
        environment: &ICoreWebView2Environment,
    ) -> Option<(ICoreWebView2Environment10, ICoreWebView2ControllerOptions)> {
        if !self.private {
            return None;
        }
        let env: ICoreWebView2Environment10 = environment.cast().ok()?;
        // SAFETY: Plain settings on a new options object.
        unsafe {
            let options = env.CreateCoreWebView2ControllerOptions().ok()?;
            options.SetIsInPrivateModeEnabled(true).ok()?;
            Some((env, options))
        }
    }

    /// What the pages said since the last time, with the engine's own work done first.
    pub(super) fn take_notes(&mut self) -> Vec<Note> {
        let mut out = Vec::new();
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
            if let Note::OverlaySize { width, height } = note {
                self.fit_overlay(width, height);
                continue;
            }
            if let Note::OverlayTabs(json) = note {
                self.overlay_tabs(&json);
                continue;
            }
            match note {
                Note::EnvironmentMade(None) if self.extensions_on => {
                    // Refused: a window of an older Sonari holds this profile without extensions.
                    // Join it, without them, rather than not start.
                    self.extensions_on = false;
                    if self.create_environment().is_err() {
                        self.failed = true;
                        self.waiting.clear();
                        out.push(Note::Engine(false));
                    }
                }
                Note::EnvironmentMade(environment) => {
                    let ok = environment.is_some();
                    self.environment = environment;
                    self.failed = !ok;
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
                            if self.adopt(id, controller, composition, start).is_err() {
                                out.push(Note::Failed { id });
                            }
                        }
                        // The tab was closed meanwhile.
                        (Some(controller), None) => {
                            // SAFETY: Releases a page nobody shows.
                            let _ = unsafe { controller.Close() };
                        }
                        (None, _) => out.push(Note::Failed { id }),
                    }
                }
                Note::Cursor => {
                    self.refresh_cursor();
                    out.push(Note::Cursor);
                }
                other => out.push(other),
            }
        }
        out
    }

    fn adopt(
        &mut self,
        id: u64,
        controller: ICoreWebView2Controller,
        composition: Option<ICoreWebView2CompositionController>,
        start: Start,
    ) -> windows_core_wv::Result<()> {
        // SAFETY: Every call below is on the controller WebView2 just made on this thread.
        let view = unsafe { controller.CoreWebView2() }?;
        let visual = match (&composition, &self.host) {
            (Some(composition), Some(host)) => {
                let visual = host.Compositor().and_then(|c| c.CreateContainerVisual());
                let Ok(visual) = visual else {
                    return Err(windows_core_wv::Error::from_hresult(
                        windows_core_wv::HRESULT(0x8000_4005_u32 as i32),
                    ));
                };
                let _ = host.Children().and_then(|kids| kids.InsertAtTop(&visual));
                let raw = windows::core::Interface::as_raw(&visual);
                // SAFETY: The same COM object, seen through the other `windows` version's
                // `IUnknown`; borrowing adds no reference, `cloned` adds one for the page.
                let unknown = unsafe { windows_core_wv::IUnknown::from_raw_borrowed(&raw) }.cloned();
                if let Some(unknown) = unknown {
                    unsafe { composition.SetRootVisualTarget(&unknown) }?;
                }
                Some(visual)
            }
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
        self.wire(id, &controller, composition.as_ref(), &view)?;
        self.run_extension_queue(&view);
        self.apply_to(&controller, &view);
        self.block_images(&view);
        // Sound off for every site: new pages start muted.
        if !self.policy.borrow().sound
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
        match start {
            Start::Url(url) => {
                let url = HSTRING::from(url.as_str());
                unsafe { view.Navigate(&url) }?;
            }
            Start::Popup(popup) => unsafe {
                let _ = popup.args.SetNewWindow(&view);
                let _ = popup.args.SetHandled(true);
                let _ = popup.deferral.Complete();
            },
        }
        self.pages.insert(
            id,
            Page {
                controller,
                composition,
                view,
                visual,
                cursor: 32512, // IDC_ARROW
            },
        );
        self.place();
        Ok(())
    }

    /// Has the page's events reach the app as notes.
    fn wire(
        &self,
        id: u64,
        controller: &ICoreWebView2Controller,
        composition: Option<&ICoreWebView2CompositionController>,
        view: &ICoreWebView2,
    ) -> windows_core_wv::Result<()> {
        let note = {
            let notes = self.notes.clone();
            let wake = self.wake;
            move |note: Note| {
                notes.borrow_mut().push_back(note);
                wake.wake();
            }
        };
        let mut token = 0i64;
        // SAFETY: Event registrations on this thread's page; the handlers live as long as it.
        unsafe {
            let tell = note.clone();
            let policy = self.policy.clone();
            let allowed = self.http_allowed.clone();
            // The engine reports a navigation it gave up (a redirect, another one over it) as
            // failed: only the latest one's end counts.
            let latest = Rc::new(std::cell::Cell::new(0u64));
            let started = latest.clone();
            view.add_NavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = &args {
                        let mut navigation = 0u64;
                        if args.NavigationId(&mut navigation).is_ok() {
                            started.set(navigation);
                        }
                    }
                    if let Some(args) = &args
                        && policy.borrow().https_first
                    {
                        let url = read(|out| args.Uri(out));
                        if let Some(https) = https_upgrade(&url, &allowed.borrow()) {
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
            view.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |sender, args| {
                    if let Some(a) = &args {
                        let mut navigation = 0u64;
                        if a.NavigationId(&mut navigation).is_ok() && navigation != latest.get() {
                            return Ok(());
                        }
                    }
                    let mut status = COREWEBVIEW2_WEB_ERROR_STATUS::default();
                    let ok = args.is_none_or(|a| {
                        let _ = a.WebErrorStatus(&mut status);
                        read_bool(|out| a.IsSuccess(out))
                    });
                    tell(Note::Finished { id, ok, status: status.0 });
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
            let policy = self.policy.clone();
            view.add_NewWindowRequested(
                &NewWindowRequestedEventHandler::create(Box::new(move |sender, args| {
                    let Some(args) = args else {
                        return Ok(());
                    };
                    let url = read(|out| args.Uri(out));
                    let user = read_bool(|out| args.IsUserInitiated(out));
                    let from = sender.map(|v| read(|out| v.Source(out))).unwrap_or_default();
                    let allowed = user || policy.borrow().pop_ups_for(&from) == PopUps::Allow;
                    if !allowed {
                        // Blocked: no window, and Sonari says so when asked to notify.
                        let _ = args.SetHandled(true);
                        if policy.borrow().pop_ups_for(&from) == PopUps::BlockAndNotify {
                            tell(Note::PopupBlocked);
                        }
                        return Ok(());
                    }
                    if let Ok(deferral) = args.GetDeferral() {
                        let _ = args.SetHandled(true);
                        tell(Note::Popup(Popup {
                            url,
                            user,
                            args,
                            deferral,
                        }));
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            let policy = self.policy.clone();
            let asks = self.asks.clone();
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
                        COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS => PermissionKind::AutoDownloads,
                        COREWEBVIEW2_PERMISSION_KIND_FILE_READ_WRITE => PermissionKind::FileEditing,
                        COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ => PermissionKind::Clipboard,
                        COREWEBVIEW2_PERMISSION_KIND_LOCAL_FONTS => PermissionKind::LocalFonts,
                        COREWEBVIEW2_PERMISSION_KIND_MIDI_SYSTEM_EXCLUSIVE_MESSAGES => PermissionKind::Midi,
                        COREWEBVIEW2_PERMISSION_KIND_WINDOW_MANAGEMENT => PermissionKind::WindowManagement,
                        _ => return Ok(()),
                    };
                    let url = read(|out| args.Uri(out));
                    tell(Note::PermissionSeen { id, kind: which });
                    // Sonari keeps what was answered; the engine does not keep its own list.
                    if let Ok(args3) = args.cast::<ICoreWebView2PermissionRequestedEventArgs3>() {
                        let _ = args3.SetSavesInProfile(false);
                    }
                    let state = match policy.borrow().permission_for(&url, which) {
                        Permission::Allow => COREWEBVIEW2_PERMISSION_STATE_ALLOW,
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
            let asks = self.asks.clone();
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
                let asks = self.asks.clone();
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
                        if let Ok(deferral) = args.GetDeferral() {
                            // Sonari shows it: the engine's own menu stays closed.
                            let _ = args.SetHandled(true);
                            let request = asks.borrow_mut().keep(id, Pending::Menu(args, deferral));
                            tell(Note::ContextMenu { request, tab: id, items });
                        }
                        Ok(())
                    })),
                    &mut token,
                )?;
            }
            if let Ok(view10) = view.cast::<ICoreWebView2_10>() {
                let asks = self.asks.clone();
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
                        tell(Note::Crashed { id });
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
            if let Ok(view4) = view.cast::<ICoreWebView2_4>() {
                let tell = note.clone();
                let ops = self.downloads.clone();
                let next = self.next_download.clone();
                let ask_where = self.policy.clone();
                let parent_hwnd = self.hwnd;
                view4.add_DownloadStarting(
                    &DownloadStartingEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else {
                            return Ok(());
                        };
                        let Ok(op) = args.DownloadOperation() else {
                            return Ok(());
                        };
                        // Ask where to save each file, when the settings say so.
                        if ask_where.borrow().downloads_ask {
                            let suggested = read(|out| args.ResultFilePath(out));
                            match super::dialogs::save_file(parent_hwnd, &suggested) {
                                Some(path) => {
                                    let path = HSTRING::from(path.as_str());
                                    let _ = args.SetResultFilePath(&path);
                                }
                                None => {
                                    let _ = args.SetCancel(true);
                                    return Ok(());
                                }
                            }
                        }
                        // Sonari's own list shows it, not the engine's panel.
                        let _ = args.SetHandled(true);
                        let key = {
                            let mut n = next.borrow_mut();
                            *n += 1;
                            *n
                        };
                        let url = read(|out| op.Uri(out));
                        let path = read(|out| args.ResultFilePath(out));
                        let mut total = 0i64;
                        let _ = op.TotalBytesToReceive(&mut total);
                        let mut token = 0i64;
                        let progress = tell.clone();
                        let _ = op.add_BytesReceivedChanged(
                            &BytesReceivedChangedEventHandler::create(Box::new(move |sender, _| {
                                if let Some(op) = sender {
                                    let mut got = 0i64;
                                    if op.BytesReceived(&mut got).is_ok() {
                                        progress(Note::DownloadProgress {
                                            key,
                                            received: got.max(0) as u64,
                                        });
                                    }
                                }
                                Ok(())
                            })),
                            &mut token,
                        );
                        let changed = tell.clone();
                        let _ = op.add_StateChanged(
                            &StateChangedEventHandler::create(Box::new(move |sender, _| {
                                if let Some(op) = sender {
                                    let mut state = COREWEBVIEW2_DOWNLOAD_STATE::default();
                                    if op.State(&mut state).is_ok() {
                                        let state = match state {
                                            COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED => DownloadEnd::Completed,
                                            COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED => DownloadEnd::Interrupted,
                                            _ => DownloadEnd::Resumed,
                                        };
                                        changed(Note::DownloadState { key, state });
                                    }
                                }
                                Ok(())
                            })),
                            &mut token,
                        );
                        ops.borrow_mut().insert(key, op);
                        tell(Note::DownloadStarted {
                            key,
                            url,
                            path,
                            total: (total > 0).then_some(total as u64),
                        });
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
                    if down && claims(vk, mods) {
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
        for page in self.pages.values_mut() {
            if let Some(composition) = &page.composition {
                let mut id = 0u32;
                // SAFETY: Reads the cursor the page asks for.
                if unsafe { composition.SystemCursorId(&mut id) }.is_ok() && id != 0 {
                    page.cursor = id as u16;
                }
            }
        }
    }

    /// The cursor the page in front asks for, while the mouse is over it.
    pub(super) fn cursor(&self) -> Option<u16> {
        let page = self.pages.get(&self.front?)?;
        (self.pointer.inside && page.composition.is_some()).then_some(page.cursor)
    }

    /// Shows page `id` (the tab in front) and hides the others.
    pub(super) fn bring_to_front(&mut self, id: Option<u64>) {
        if self.front != id {
            self.front = id;
            self.pointer = Pointer::default();
            self.place();
        }
    }

    /// Puts the pages in `bounds` at `scale`; `shown` is false while the window is minimized.
    pub(super) fn set_bounds(&mut self, bounds: Bounds, scale: f32, shown: bool) {
        let rescale = (scale - self.scale).abs() > f32::EPSILON;
        if bounds == self.bounds && !rescale && shown == self.shown {
            return;
        }
        self.bounds = bounds;
        self.scale = scale;
        self.shown = shown;
        if rescale {
            for page in self.pages.values() {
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

    fn place(&self) {
        let b = self.bounds;
        let rect = WvRect {
            left: b.x,
            top: b.y,
            right: b.x + b.width.max(0),
            bottom: b.y + b.height.max(0),
        };
        for (&id, page) in &self.pages {
            let (front, b, rect) = match self.overlay.filter(|_| id == OVERLAY) {
                Some(o) => (
                    self.shown && self.overlay_ready,
                    o,
                    WvRect { left: o.x, top: o.y, right: o.x + o.width.max(0), bottom: o.y + o.height.max(0) },
                ),
                None => (Some(id) == self.front && self.shown, b, rect),
            };
            if let Some(visual) = &page.visual {
                let _ = visual.SetOffset(windows_numerics::Vector3::new(b.x as f32, b.y as f32, 0.0));
                let _ = visual.SetSize(windows_numerics::Vector2::new(
                    b.width.max(0) as f32,
                    b.height.max(0) as f32,
                ));
                if id == OVERLAY {
                    round_corners(visual, b.width as f32, b.height as f32, 12.0 * self.scale);
                }
            }
            // SAFETY: Sizes and shows this thread's pages. The bounds are where the page is in the
            // window, visual hosting or not: the engine places its own pop-ups (a `<select>`'s
            // list, autofill) from them, while the visual's offset places the pixels.
            unsafe {
                let _ = page.controller.SetBounds(rect);
                let _ = page.controller.SetIsVisible(front);
            }
        }
    }

    /// The window moved: pages that open popups (a `<select>`) put them in the right place.
    pub(super) fn window_moved(&self) {
        for page in self.pages.values() {
            // SAFETY: A notification to this thread's page.
            let _ = unsafe { page.controller.NotifyParentWindowPositionChanged() };
        }
    }

    /// Gives page `id` the keyboard.
    pub(super) fn focus(&self, id: u64) {
        if let Some(page) = self.pages.get(&id) {
            // SAFETY: Moves the keyboard into this thread's page.
            let _ = unsafe {
                page.controller
                    .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC)
            };
        }
    }

    fn view(&self, id: u64) -> Option<&ICoreWebView2> {
        self.pages.get(&id).map(|page| &page.view)
    }

    pub(super) fn navigate(&mut self, id: u64, url: &str) {
        if let Some(view) = self.view(id) {
            let url = HSTRING::from(url);
            // SAFETY: Navigates this thread's page.
            let _ = unsafe { view.Navigate(&url) };
        } else if let Some(Start::Url(waiting)) = self.waiting.get_mut(&id) {
            *waiting = url.to_string();
        } else if !self.waiting.contains_key(&id) {
            // A tab that showed one of Sonari's own pages gets its first real one.
            self.open(id, url);
        }
    }

    pub(super) fn back(&self, id: u64) {
        if let Some(view) = self.view(id) {
            // SAFETY: History on this thread's page.
            let _ = unsafe { view.GoBack() };
        }
    }

    pub(super) fn forward(&self, id: u64) {
        if let Some(view) = self.view(id) {
            // SAFETY: History on this thread's page.
            let _ = unsafe { view.GoForward() };
        }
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
        for page in self.pages.values() {
            self.apply_to(&page.controller, &page.view);
        }
        if let Some(page) = self.pages.values().next() {
            self.apply_profile(&page.view);
        }
    }

    fn apply_to(&self, controller: &ICoreWebView2Controller, view: &ICoreWebView2) {
        let policy = self.policy.borrow();
        // SAFETY: Settings of this thread's page.
        unsafe {
            if let Ok(settings) = view.Settings() {
                let _ = settings.SetIsScriptEnabled(policy.javascript);
                let _ = settings.SetAreDevToolsEnabled(policy.show_develop);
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
                if policy.user_agent.is_chrome() {
                    devtools(view, "Emulation.setUserAgentOverride", &self.chrome.1, || {});
                }
            }
            // What shows before the page draws: the interface's colour, never the engine's white.
            if let Ok(c2) = controller.cast::<ICoreWebView2Controller2>() {
                let argb = self.backdrop.get();
                let _ = c2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR {
                    A: 255,
                    R: (argb >> 16) as u8,
                    G: (argb >> 8) as u8,
                    B: argb as u8,
                });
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
        if let Some(page) = self.pages.get(&id) {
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

    pub(super) fn open_dev_tools(&self, id: u64) {
        if let Some(view) = self.view(id) {
            // SAFETY: Opens the engine's developer tools for this thread's page.
            let _ = unsafe { view.OpenDevToolsWindow() };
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
        let notes = self.notes.clone();
        let wake = self.wake;
        let handler = CapturePreviewCompletedHandler::create(Box::new(move |result| {
            let image = result.ok().and_then(|()| image::decode(&stream, PREVIEW_MOST));
            notes.borrow_mut().push_back(Note::Preview { id, image });
            wake.wake();
            Ok(())
        }));
        // SAFETY: The page writes a PNG of itself into a stream of ours.
        let _ = unsafe {
            view.CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &wv, &handler)
        };
    }

    /// Forgets every site's data: cookies, cache, storage, logins (Clear History).
    pub(super) fn clear_browsing_data(&self) {
        let Some(page) = self.pages.values().next() else {
            return;
        };
        // SAFETY: Clears this thread's pages' profile data; the answer is not needed.
        unsafe {
            if let Ok(profile) = page
                .view
                .cast::<ICoreWebView2_13>()
                .and_then(|v| v.Profile())
                .and_then(|p| p.cast::<ICoreWebView2Profile2>())
            {
                let _ = profile.ClearBrowsingDataAll(None);
            }
        }
    }

    /// Clears what the engine kept from `since` (seconds since 1970) until now: Safari's Clear
    /// History for a part of it takes the sites' data of that time with it.
    pub(super) fn clear_browsing_data_since(&self, since: i64) {
        let Some(page) = self.pages.values().next() else {
            return;
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64());
        // SAFETY: Clears this thread's pages' profile data in that time; the answer is not needed.
        unsafe {
            if let Ok(profile) = page
                .view
                .cast::<ICoreWebView2_13>()
                .and_then(|v| v.Profile())
                .and_then(|p| p.cast::<ICoreWebView2Profile2>())
            {
                let _ = profile.ClearBrowsingDataInTimeRange(COREWEBVIEW2_BROWSING_DATA_KINDS_ALL_PROFILE, since as f64, now, None);
            }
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
                    if let Some(args) = args {
                        // The status line's words, which no one reads.
                        let reason = HSTRING::from("blocked");
                        let headers = HSTRING::new();
                        if let Ok(response) = environment.CreateWebResourceResponse(None, 403, &reason, &headers) {
                            let _ = args.SetResponse(&response);
                        }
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

    /// Puts page `id` to sleep when it is in the back (Memory Saver); it wakes when shown.
    pub(super) fn suspend(&self, id: u64) {
        if self.front == Some(id) {
            return;
        }
        if let Some(view) = self.view(id).and_then(|v| v.cast::<ICoreWebView2_3>().ok()) {
            // SAFETY: Asks this thread's hidden page to sleep; the answer is not needed.
            let _ = unsafe {
                view.TrySuspend(&webview2_com::TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(()))))
            };
        }
    }

    /// Stops download `key` for good.
    pub(super) fn cancel_download(&self, key: u64) {
        if let Some(op) = self.downloads.borrow_mut().remove(&key) {
            // SAFETY: Cancels a download of this thread's pages.
            let _ = unsafe { op.Cancel() };
        }
    }

    pub(super) fn pause_download(&self, key: u64, pause: bool) {
        if let Some(op) = self.downloads.borrow().get(&key) {
            // SAFETY: Pauses or resumes a download of this thread's pages.
            let _ = unsafe {
                if pause {
                    op.Pause()
                } else {
                    let mut can = BOOL::default();
                    let _ = op.CanResume(&mut can);
                    if can.as_bool() { op.Resume() } else { Ok(()) }
                }
            };
        }
    }

    /// A finished download is forgotten by the engine side.
    pub(super) fn forget_download(&self, key: u64) {
        self.downloads.borrow_mut().remove(&key);
    }

    /// Closes page `id` for good.
    /// Answers the question `request` and lets its page go on.
    pub(super) fn answer(&self, request: u64, answer: Answer) {
        let pending = self.asks.borrow_mut().pending.remove(&request);
        if let Some((_, pending)) = pending {
            pending.answer(answer);
        }
    }

    /// Lets go of every question of tab `id`: its page is closing or moving on.
    fn drop_asks(&self, id: u64) {
        let gone: Vec<Pending> = {
            let mut asks = self.asks.borrow_mut();
            let ids: Vec<u64> = asks.pending.iter().filter(|(_, (tab, _))| *tab == id).map(|(n, _)| *n).collect();
            ids.into_iter().filter_map(|n| asks.pending.remove(&n)).map(|(_, p)| p).collect()
        };
        for pending in gone {
            pending.answer(Answer::Cancel);
        }
    }

    pub(super) fn close(&mut self, id: u64) {
        self.drop_asks(id);
        self.waiting.remove(&id);
        if let Some(page) = self.pages.remove(&id) {
            Self::release(page);
        }
        if self.front == Some(id) {
            self.front = None;
            self.pointer = Pointer::default();
        }
    }

    fn release(page: Page) {
        // SAFETY: Ends this thread's page; its visual leaves the window's tree.
        let _ = unsafe { page.controller.Close() };
        if let Some(visual) = page.visual
            && let Ok(parent) = visual.Parent()
            && let Ok(kids) = parent.Children()
        {
            let _ = kids.Remove(&visual);
        }
    }

    /// Closes every page before the window goes.
    pub(super) fn close_all(&mut self) {
        for (_, page) in self.pages.drain() {
            Self::release(page);
        }
        self.waiting.clear();
        self.front = None;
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

        // The popup takes the mouse over it, and keeps it while a button pressed there is held.
        let (mx, my) = (
            i32::from((lparam & 0xFFFF) as u16 as i16),
            i32::from(((lparam >> 16) & 0xFFFF) as u16 as i16),
        );
        let wheel_msg = matches!(msg, WM_MOUSEWHEEL | WM_MOUSEHWHEEL);
        let on_popup = self.overlay.is_some_and(|o| {
            let (x, y) = if wheel_msg {
                let mut pt = windows::Win32::Foundation::POINT { x: mx, y: my };
                // SAFETY: Maps a screen point into this thread's window.
                let _ = unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut pt) };
                (pt.x, pt.y)
            } else {
                (mx, my)
            };
            o.contains(x, y)
        }) || (self.on_overlay && self.pointer.captured);
        let target = if on_popup && self.pages.contains_key(&OVERLAY) { OVERLAY } else { self.front? };
        if matches!(msg, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
            self.on_overlay = target == OVERLAY;
        }
        let composition = self
            .pages
            .get(&target)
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
        let b = if target == OVERLAY { self.overlay.unwrap_or(self.bounds) } else { self.bounds };
        match msg {
            WM_MOUSELEAVE => {
                if self.pointer.inside {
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
                if up && (wparam & 0x73) == 0 {
                    self.pointer.captured = false;
                    // SAFETY: Lets the mouse go once no button is held.
                    let _ = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture() };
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

/// Asks for `WM_MOUSELEAVE` when the mouse leaves the window.
fn track_leave(hwnd: HWND) {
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
