//! The windows of one Sonari.
//!
//! They all live on one thread of one program ([`run`]), each with a state of its own. What a window
//! asks of the others, or of the program, waits as an [`Order`] until no window is busy: opening one,
//! a tab going from one to another, the settings that changed in one. A tab held over another window
//! asks that one at once where it would land ([`held_over`]), so that it can show it.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use shell_core::ScreenRect;
use shell_core::sonari::SonariPreferences;
use shell_core::sonari::left::LeftWindow;
use shell_core::sonari::links::path_address;
use shell_core::sonari::settings::{OpensWith, SonariSettings};
use shell_core::sonari::update::Reopen;
use shell_core::sonari::web_apps::is_id;
use shell_ports::PortError;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, SendMessageW, WM_APP, WindowFromPoint};

use super::app_identity::{APP_ARG, AT_ARG, REMOVE_ARG, UNSEEN_ARG};
use super::desk::{self, Desk};
use super::download_work::FileNews;
use super::group_side::SideLanding;
use super::moving::{Kept, Moving};
use super::prefs_places::Place;
use super::prefs_window::{opening_place, settings_asked};
use super::update::{self, Launch, Updater};
use super::{Command, PRIVATE_ARG, SonariApp, left, open_window, profile_work, rebuild_window, tab_groups, web, web_apps};
use crate::app_window::hosted::{Hosted, run_hosted};
use crate::dcomp::DCompContext;
use crate::dpi::all_monitors_metrics;
use crate::finder_window::{MenuCapture, start_menu_capture};
use crate::probe_dwm_visual::{
    PROBE_ARG, answers_probe, capture_log, dwm_visual_capture_supported, run_probe_dwm_visual,
};

/// A tab of another window is held over this one, or no longer is: see [`held_over`].
pub(super) const TAB_HELD: u32 = WM_APP + 0x5E;
/// How far a window opens from one that is right where it would be, in DIPs.
const STEP: f32 = 28.0;
/// Where a window opens around the pointer that let its tab go, in DIPs from its corner: on its
/// toolbar, a little in.
const GRIP: (f32, f32) = (180.0, 22.0);

/// What two windows have to be alike in for a tab to go from one to the other with its page: private
/// or not, and of the same profile. The private ones are of none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Kin {
    pub(super) private: bool,
    pub(super) profile: String,
}

impl Kin {
    pub(super) fn new(private: bool, profile: &str) -> Self {
        Self { private, profile: if private { String::new() } else { profile.to_string() } }
    }
}

/// A window to open.
#[derive(Default)]
pub(super) struct Opening {
    pub(super) private: bool,
    /// Addresses or files to show, each in a tab.
    pub(super) urls: Vec<String>,
    /// Tabs of another window to show, as they are.
    pub(super) tabs: Vec<Moving>,
    /// What a page of another window opens, and the address of that page.
    pub(super) popup: Option<Box<(super::web::Popup, String)>>,
    /// Where, when it matters.
    pub(super) place: Option<ScreenRect>,
    /// It fills its display, `place` being where it goes back to.
    pub(super) maximized: bool,
    /// Asked for by starting Sonari, not from one of its windows.
    pub(super) launched: bool,
    /// A window that was open before, to open as it was.
    pub(super) again: Option<Box<LeftWindow>>,
    /// The profile whose pages it shows.
    pub(super) profile: String,
    /// It is the window of the settings, at this place in them.
    pub(super) settings: Option<Place>,
    /// It is the window of an app made of a site.
    pub(super) app: Option<AppAsked>,
}

/// An app that is asked for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct AppAsked {
    pub(super) id: String,
    /// The page to show, where it is not its first one or the one it is at.
    pub(super) url: Option<String>,
    /// It is only to run, with no window until it is called.
    pub(super) unseen: bool,
}

impl AppAsked {
    pub(super) fn new(id: &str) -> Self {
        Self { id: id.to_string(), ..Self::default() }
    }

    /// The app Sonari was started for, if it was for one.
    fn launch(args: &[String]) -> Option<Self> {
        let of = |name: &str| args.iter().find_map(|arg| arg.strip_prefix(name));
        let id = of(APP_ARG).filter(|id| is_id(id))?;
        Some(Self { url: of(AT_ARG).map(str::to_string), unseen: args.iter().any(|arg| arg == UNSEEN_ARG), ..Self::new(id) })
    }
}

impl Opening {
    /// What Sonari was started with: addresses or files, `--private`, or an app.
    fn launch(args: &[String]) -> Self {
        // One that is no more leaves nothing of what it was asked with.
        if args.iter().any(|arg| arg.starts_with(APP_ARG)) {
            return Self { app: AppAsked::launch(args), launched: true, ..Self::default() };
        }
        Self {
            private: args.iter().any(|arg| arg == PRIVATE_ARG),
            // Windows, Finder and Explorer name a file by its path; from here on it has an address.
            urls: args.iter().filter(|arg| *arg != PRIVATE_ARG).map(|arg| path_address(arg).unwrap_or_else(|| arg.clone())).collect(),
            launched: true,
            ..Self::default()
        }
    }

    /// Whether Sonari was started for itself, and not for a page, an app or a private window.
    fn is_plain(&self) -> bool {
        self.launched && !self.private && self.app.is_none() && self.urls.is_empty()
    }

    /// Whether it is only addresses from another program: they go to a window that is open, each
    /// in a tab. Asked for with none (from the Dock), a window is what is wanted.
    fn is_links(&self) -> bool {
        self.launched && !self.private && !self.urls.is_empty()
    }
}

/// What a window asks for that is not its own to do.
pub(super) enum Order {
    Open(Opening),
    /// `tabs` go to `window`, from its `at`th place on.
    Join { tabs: Vec<Moving>, window: HWND, kin: Kin, at: usize },
    /// Tab `tab` of the window `from`, dragged by Windows' own drag, was let go in `window`: among
    /// its tabs, or on its sidebar.
    Fetch { from: HWND, tab: u64, window: HWND, at: usize, side: Option<SideLanding> },
    /// Every other window like `window` gives it its tabs.
    Merge { window: HWND },
    /// The settings changed in `from`: the others follow.
    Follow { from: HWND, settings: Box<SonariSettings>, pins: Pins },
    /// What `from` has to say of the files in its list.
    Files { from: HWND, kin: Kin, news: Vec<FileNews> },
    /// Files still coming to a window that closed.
    Keep { kept: Vec<Kept>, kin: Kin },
    /// The history of `profile` from `since` on was cleared, or all of it: what closed since then goes
    /// too.
    Forget { from: HWND, profile: String, since: Option<i64> },
    /// The settings at a place in them, or where they were, on the display `near` is on: about what
    /// `profile` has, or the last window used.
    Settings { place: Option<Place>, near: Option<ScreenRect>, profile: Option<String> },
    /// What the window of the settings has one that browses do.
    Elsewhere(Errand),
    /// This address in a tab of a window that browses in `profile`, sent `post` when there is one.
    Show { profile: String, url: String, post: Option<Box<web::Post>> },
    /// This app was made or changed: its windows and Windows hear of it. `was` is the name it had.
    AppChanged { id: String, was: Option<String> },
    /// This app goes, with what it kept.
    AppGone(String),
    /// All that app keeps on this PC goes, or what its site keeps in the profile it is signed in with.
    AppEmpty(String),
    /// It went: that app starts again.
    AppEmptied(String),
    /// These tabs of a window with none of its own go on in one of Sonari's, of that profile.
    Receive { profile: String, tabs: Vec<Moving> },
    /// The extensions changed: every window reads them again.
    Extensions,
    /// What this site kept in `profile` is gone: its pages start again without it.
    Emptied { profile: String, site: String },
    /// This profile was deleted: its windows close and what was its own goes.
    Gone(String),
    /// The files of the profiles that are no more go.
    Sweep,
    /// Something came to the library in `from`: the others take it in.
    Library { from: HWND },
    /// Sonari starts again with these windows, as the new version when one is ready.
    Restart,
}

/// The pinned tabs of the first profile, and those of the others.
pub(super) type Pins = (Vec<String>, std::collections::BTreeMap<String, Vec<String>>);

/// Something about pages, asked for where there are none.
pub(super) enum Errand {
    /// Shows this address in a tab.
    Page(String),
    /// What a key asks for.
    Run(Command),
    /// Shows this Tab Group.
    Group(shell_core::sonari::groups::GroupId),
    PrivacyReport,
    Welcome,
    /// What is new in this version.
    News,
    /// Makes an app of the page in front.
    NewApp,
}

#[derive(Clone)]
struct Peer {
    hwnd: HWND,
    kin: Kin,
    /// It is an app's: it shares the files that come, and has no tabs to give or take.
    app: bool,
}

/// What the windows have together.
#[derive(Default)]
pub(super) struct Shared {
    /// What their pages share.
    pub(super) common: web::Common,
    orders: RefCell<VecDeque<Order>>,
    /// Those for once the windows that are leaving left.
    last: RefCell<Vec<Order>>,
    peers: RefCell<Vec<Peer>>,
    opened: Cell<u64>,
    /// The Tab Groups of each profile, which are every window's of it.
    groups: RefCell<std::collections::BTreeMap<String, Rc<tab_groups::Store>>>,
    /// The windows that can be opened again.
    pub(super) left: left::Store,
    /// What the menus of every window see what is behind through, once one is started.
    menu_glass: RefCell<Option<MenuCapture>>,
    /// The copies of the Reading List's articles.
    pub(super) copies: super::offline::Copies,
    /// Newer versions of Sonari.
    pub(super) updates: Updater,
    /// Where the window of the settings was left on the screen, and in the settings.
    pub(super) settings_spot: Cell<Option<(i32, i32)>>,
    pub(super) settings_place: RefCell<Place>,
    /// The sites open in the windows that browse and the address of the page used last, told to the
    /// settings while they are open; and what tells whether they changed.
    pub(super) open_sites: RefCell<Vec<String>>,
    pub(super) front_page: RefCell<Option<String>>,
    pages: Cell<u64>,
}

impl Shared {
    /// What the windows of Sonari `version` have together.
    fn of(version: &str) -> Self {
        Self { updates: Updater::new(version), ..Self::default() }
    }

    pub(super) fn order(&self, order: Order) {
        self.orders.borrow_mut().push_back(order);
    }

    /// `order` is carried out the next time no window is busy, after those that are leaving left.
    fn order_last(&self, order: Order) {
        self.last.borrow_mut().push(order);
    }

    /// The number of the first tab of the next window: no two windows have a tab of the same one.
    pub(super) fn next_tabs(&self) -> u64 {
        let n = self.opened.get();
        self.opened.set(n + 1);
        (n << 32) + 1
    }

    /// The Dock's glass for the menus, started with `ctx` the first time.
    pub(super) fn menu_glass(&self, ctx: Option<&DCompContext>) -> Option<MenuCapture> {
        let mut glass = self.menu_glass.borrow_mut();
        if glass.is_none() {
            *glass = ctx.map(start_menu_capture);
        }
        glass.clone()
    }

    /// The display's device was lost, and the glass with it: the next menu starts another.
    pub(super) fn lose_menu_glass(&self) {
        *self.menu_glass.borrow_mut() = None;
    }

    /// Whether no window that browses was there yet.
    pub(super) fn is_empty(&self) -> bool {
        self.peers.borrow().iter().all(|p| p.app)
    }

    /// The Tab Groups of `profile`, read the first time.
    pub(super) fn groups_of(&self, profile: &str) -> Rc<tab_groups::Store> {
        let mut all = self.groups.borrow_mut();
        let store = all.entry(profile.to_string()).or_insert_with(|| {
            let store = tab_groups::Store::default();
            store.load(profile_work::own_file(profile, tab_groups::FILE));
            Rc::new(store)
        });
        Rc::clone(store)
    }

    fn all_groups(&self) -> Vec<Rc<tab_groups::Store>> {
        self.groups.borrow().values().cloned().collect()
    }

    /// Whether there is a window like `kin`.
    pub(super) fn has_any(&self, kin: &Kin) -> bool {
        self.peers.borrow().iter().any(|p| p.kin == *kin)
    }

    /// Whether there is a private window.
    pub(super) fn has_private(&self) -> bool {
        self.peers.borrow().iter().any(|p| p.kin.private)
    }

    /// Whether there is another window like `hwnd`, which is as `kin`.
    pub(super) fn has_others(&self, hwnd: HWND, kin: &Kin) -> bool {
        self.peers.borrow().iter().any(|p| p.hwnd != hwnd && p.kin == *kin)
    }

    /// Whether there is more than one window like `kin`.
    pub(super) fn several(&self, kin: &Kin) -> bool {
        self.peers.borrow().iter().filter(|p| !p.app && p.kin == *kin).count() > 1
    }

    /// Whether window `hwnd` is like `kin`.
    pub(super) fn is_like(&self, hwnd: HWND, kin: &Kin) -> bool {
        self.peers.borrow().iter().any(|p| p.hwnd == hwnd && !p.app && p.kin == *kin)
    }

    /// The other window like `hwnd` that is under `at` of the screen, with nothing over it there.
    pub(super) fn window_at(&self, at: (i32, i32), hwnd: HWND, kin: &Kin) -> Option<HWND> {
        // SAFETY: Reads which window is there.
        let top = unsafe { GetAncestor(WindowFromPoint(POINT { x: at.0, y: at.1 }), GA_ROOT) };
        self.peers.borrow().iter().find(|p| p.hwnd == top && p.hwnd != hwnd && !p.app && p.kin == *kin).map(|p| p.hwnd)
    }
}

thread_local! {
    /// Where on the screen the held tab is, `None` once it left, and the answer to it.
    static HELD: Cell<Option<(i32, i32)>> = const { Cell::new(None) };
    /// While a drag of Windows' own goes on with one.
    static CARRIED: Cell<Option<Carried>> = const { Cell::new(None) };
}

/// The tab a drag of Windows' own goes on with, `None` once it is over.
pub(super) fn carry(tab: Option<Carried>) {
    CARRIED.set(tab);
}

pub(super) fn carried() -> Option<Carried> {
    CARRIED.get()
}

/// A tab dragged by Windows' own drag: the window it is in and its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Carried {
    pub(super) window: HWND,
    pub(super) tab: u64,
}

/// Tells `window`, another of this Sonari's, that a tab is held at `at` of the screen, or no longer
/// is over it. Returns the place the tab would take there.
pub(super) fn held_over(window: HWND, at: Option<(i32, i32)>) -> Option<usize> {
    HELD.set(at);
    // SAFETY: A window of this thread's, which answers before this returns; it is not the one busy
    // with the message this comes from.
    let answer = unsafe { SendMessageW(window, TAB_HELD, None, None) }.0;
    HELD.set(None);
    usize::try_from(answer - 1).ok()
}

/// The held tab [`TAB_HELD`] is about.
pub(super) fn held_at() -> Option<(i32, i32)> {
    HELD.get()
}

/// Runs Sonari's windows on the calling thread until the last one closes, or hands `args` to a
/// Sonari that runs already. `version` is this Sonari's own.
pub(super) fn run(args: &[String], version: &str) -> Result<(), PortError> {
    if update::errand(args) {
        return Ok(());
    }
    if asks_for_probe(args) {
        return run_probe_dwm_visual().map_err(|message| PortError::OsError { op: PROBE_ARG, message });
    }
    // Before any window: the first that is touched may already try the glass.
    answers_probe();
    let launch = Launch::read(args);
    if launch.wait() {
        super::engine_wait::for_end(&web::data_folder());
    }
    // From another folder, or in another Sonari, a name alone would be of no file.
    let args: Vec<String> = launch.args.iter().map(|arg| desk::from_anywhere(arg)).collect();
    let args = args.as_slice();
    // The folders are what two Sonaris cannot both have.
    let name = format!("{}|{}", super::default_sonari_prefs_path().display(), web::data_folder().display());
    let Some(mut desk) = Desk::take(&name, args) else {
        return Ok(());
    };
    let shared = Rc::new(Shared::of(version));
    shared.updates.tidy();
    let kept = kept_preferences();
    shared.settings_spot.set(kept.settings_spot);
    shared.left.load(super::default_library_path().with_file_name(left::FILE), &kept);
    shared.left.keep_profiles(&kept.settings.profiles);
    profile_work::sweep(&kept.settings.profiles);
    let mut deleted = profile_work::sweep_engine(&kept.settings.profiles);
    let apps = &shared.common.apps;
    apps.load(super::default_library_path().with_file_name(web_apps::FILE));
    if let Some(id) = removed(args) {
        // Asked for by Windows, with no Sonari running: nothing opens.
        let name = apps.remove(id).map(|app| app.name).unwrap_or_default();
        super::app_identity::unregister_and_end(id, &name);
        apps.sweep();
        return Ok(());
    }
    deleted.extend(apps.sweep());
    apps.skip_used();
    apps.look_after();
    let mut windows = Vec::new();
    let before = launch.windows();
    // The apps first: what was in front stays there.
    for app in before.apps {
        let url = Some(app.url).filter(|url| !url.is_empty());
        let _ = open_app(&shared, AppAsked { id: app.id, url, unseen: app.unseen }, &mut windows);
    }
    for again in shared.left.started_again(before.windows) {
        let opening = Opening { again: Some(Box::new(again)), ..Opening::default() };
        windows.extend(open(&shared, opening, &windows));
        shared.count(&windows);
    }
    launch.done();
    if windows.is_empty() || !args.is_empty() {
        start(&shared, Opening::launch(args), &mut windows)?;
    }
    try_glass_ahead();
    if Opening::launch(args).is_plain() {
        tell_news(&windows);
    }
    let _ten = super::on_ten::begin(version, &windows);
    if let Some(window) = windows.first() {
        window.with(|_, app| deleted.into_iter().for_each(|name| app.web.delete_profile(name)));
    }
    loop {
        run_hosted(&mut windows, |windows| between(&shared, windows));
        // Told to quit with windows still open.
        while let Some(window) = windows.pop() {
            finish(&shared, window, &mut windows);
        }
        shared.count(&windows);
        drop(desk);
        let late = desk::arrived();
        if late.is_empty() {
            shared.updates.put_in_place();
            super::opener::finish(OPENING_WAITS);
            return Ok(());
        }
        desk = Desk::open(&name);
        for args in late {
            match removed(&args) {
                Some(id) => carry_out(&shared, Order::AppGone(id.to_string()), &mut windows),
                None => start(&shared, Opening::launch(&args), &mut windows)?,
            }
        }
    }
}

/// The app Windows was asked to uninstall, when that is what Sonari was started for.
fn removed(args: &[String]) -> Option<&str> {
    match args {
        [only] => only.strip_prefix(REMOVE_ARG).filter(|id| is_id(id)),
        _ => None,
    }
}

/// Whether Sonari was started only to try the glass, by another one ([`try_glass_ahead`]).
fn asks_for_probe(args: &[String]) -> bool {
    matches!(args, [only] if only == PROBE_ARG)
}

/// Sonari opens in peace before it tries the glass.
const GLASS_WAITS: std::time::Duration = std::time::Duration::from_secs(2);

/// Finds out whether this Windows can give the menus and panels the Dock's glass, for where there is
/// no Mako that did. It takes a second or two, once and again after each update of Windows, and by the
/// time a menu is opened it is known; one opened before that tries it by itself.
fn try_glass_ahead() {
    let tried = std::thread::Builder::new().name("mako-glass-check".into()).spawn(|| {
        std::thread::sleep(GLASS_WAITS);
        dwm_visual_capture_supported();
    });
    if let Err(error) = tried {
        capture_log(&format!("glass_check: left for the first menu, {error}"));
    }
}

type Window = Hosted<SonariApp>;

/// How long what was asked of Windows just before the last window closed is waited for.
const OPENING_WAITS: std::time::Duration = std::time::Duration::from_secs(8);

fn open(shared: &Rc<Shared>, opening: Opening, others: &[Window]) -> Result<Window, PortError> {
    // The new one starts from what is on disk: the others' newest goes there first.
    for other in others {
        other.with(|_, app| app.save_library());
    }
    let maximized = opening.maximized || opening.again.as_ref().is_some_and(|again| again.window.maximized);
    let unseen = opening.app.as_ref().is_some_and(|app| app.unseen);
    let taken: Vec<ScreenRect> = others.iter().filter(|w| !is_settings(w) && !is_app(w)).filter_map(|w| w.with(|window, _| window.placed_rect()).flatten()).collect();
    let (window, mut app) = open_window(shared, opening, &taken)?;
    // What is still coming is not read from the disk: each of the others knows of all of it.
    let kin = app.kin();
    let coming = others.iter().find_map(|w| browses(w, &kin).then(|| w.with(|_, other| other.coming_files())).flatten());
    app.hear_files(&coming.unwrap_or_default());
    let window = Hosted::new(window, app);
    if unseen {
        return Ok(window);
    }
    window.open();
    if maximized {
        window.with(|window, _| window.toggle_maximize());
    }
    Ok(window)
}

/// The settings on disk, which any window may have changed since they were last read.
fn kept_preferences() -> SonariPreferences {
    let raw = std::fs::read_to_string(super::default_sonari_prefs_path());
    raw.ok().and_then(|raw| SonariPreferences::from_json(&raw)).unwrap_or_default()
}

/// The settings at `place`, or where they were, in front: there is one window of them, opened now when
/// there is none, on the display `near` is on.
fn show_settings(shared: &Rc<Shared>, place: Option<Place>, near: Option<ScreenRect>, profile: Option<String>, windows: &mut Vec<Window>) -> Result<(), PortError> {
    let profile = profile.or_else(|| last_used(windows)?.with(|_, app| app.profile.clone()));
    if let Some(window) = the_settings(windows) {
        window.with(|window, app| {
            if let Some(profile) = &profile {
                app.settings_of(profile);
            }
            app.open_settings_at(window, place);
            app.paint(window);
            window.focus_and_restore();
        });
        return Ok(());
    }
    let near = near.or_else(|| last_used(windows)?.with(|window, _| window.window_rect()));
    let settings = place.unwrap_or_else(|| shared.settings_place.borrow().clone());
    let rect = opening_place(shared.settings_spot.get(), near, crate::pointer_rest::pointer_at());
    let window = open(shared, Opening { settings: Some(settings), place: Some(rect), profile: profile.unwrap_or_default(), ..Opening::default() }, windows)?;
    windows.push(window);
    shared.count(windows);
    // It opens knowing what the others have open.
    shared.pages.set(0);
    Ok(())
}

/// The app asked for in front, at the page asked for: the window it has, or one opened now. With no
/// such app any more there is none, and what was left of it in Windows goes.
fn open_app(shared: &Rc<Shared>, asked: AppAsked, windows: &mut Vec<Window>) -> Result<(), PortError> {
    let Some(app) = shared.common.apps.get(&asked.id) else {
        super::app_identity::unregister(&asked.id, "");
        return Ok(());
    };
    let own = windows.iter().find(|w| !w.is_leaving() && w.with(|_, window| window.is_app_itself(&asked.id)) == Some(true));
    if let Some(window) = own {
        window.with(|window, app| {
            if let Some(url) = &asked.url {
                app.app_goes_to(window, url);
                app.paint(window);
            }
            if !asked.unseen {
                app.app_shown(window);
            }
        });
        if !asked.unseen {
            window.open();
        }
        return Ok(());
    }
    let opening = Opening { profile: app.profile().to_string(), maximized: app.maximized && !asked.unseen, app: Some(asked), ..Opening::default() };
    windows.push(open(shared, opening, windows)?);
    shared.count(windows);
    Ok(())
}

/// `urls` in tabs of the window last used of `profile`, or of a new one of it.
fn show_in(shared: &Rc<Shared>, profile: &str, urls: Vec<String>, windows: &mut Vec<Window>) -> Result<(), PortError> {
    match last_used_of(windows, Some(profile)) {
        Some(window) => show_links(window, &urls),
        None => {
            windows.push(open(shared, Opening { profile: profile.to_string(), urls, ..Opening::default() }, windows)?);
            shared.count(windows);
        }
    }
    Ok(())
}

/// Opens what is asked for, after the windows of the last session when Sonari opens with them.
fn start(shared: &Rc<Shared>, mut opening: Opening, windows: &mut Vec<Window>) -> Result<(), PortError> {
    // What an app's page opens is a window of its own, beside the app's.
    if let Some(asked) = opening.app.take_if(|_| opening.popup.is_none()) {
        let known = shared.common.apps.get(&asked.id).is_some();
        open_app(shared, asked, windows)?;
        if known || !windows.is_empty() {
            return Ok(());
        }
    }
    if opening.is_links() {
        let apps = &shared.common.apps;
        let (own, others): (Vec<_>, Vec<_>) = std::mem::take(&mut opening.urls).into_iter().map(|url| (apps.for_link(&url, None), url)).partition(|(app, _)| app.is_some());
        opening.urls = others.into_iter().map(|(_, url)| url).collect();
        for (app, url) in own {
            let asked = AppAsked { url: Some(url), ..AppAsked::new(&app.unwrap_or_default()) };
            open_app(shared, asked, windows)?;
        }
        if opening.urls.is_empty() {
            return Ok(());
        }
    }
    // The settings are no page of a window that browses.
    let asked = opening.urls.iter().rev().find_map(|url| settings_asked(url));
    if let Some(place) = asked {
        opening.urls.retain(|url| settings_asked(url).is_none());
        if opening.urls.is_empty() && opening.tabs.is_empty() {
            return show_settings(shared, place, opening.place, None, windows);
        }
        shared.order(Order::Settings { place, near: None, profile: None });
    }
    let first = opening.launched && !opening.private && last_used(windows).is_none();
    if first && kept_preferences().settings.opens_with == OpensWith::LastSession {
        for again in shared.left.take_session() {
            let opening = Opening { again: Some(Box::new(again)), ..Opening::default() };
            windows.push(open(shared, opening, windows)?);
            shared.count(windows);
        }
        if opening.urls.is_empty() && last_used(windows).is_some() {
            return Ok(());
        }
    }
    if opening.is_links() {
        // Those of sites that open in a profile of their own, there.
        for (profile, urls) in apart(&mut opening.urls, &kept_preferences().settings) {
            show_in(shared, &profile, urls, windows)?;
        }
        if opening.urls.is_empty() {
            return Ok(());
        }
        if let Some(window) = last_used(windows) {
            show_links(window, &opening.urls);
            return Ok(());
        }
    }
    windows.push(open(shared, opening, windows)?);
    shared.count(windows);
    Ok(())
}

/// Takes from `urls` those whose site opens in a profile of its own, each profile's together.
fn apart(urls: &mut Vec<String>, set: &SonariSettings) -> Vec<(String, Vec<String>)> {
    let mut own: Vec<(String, Vec<String>)> = Vec::new();
    urls.retain(|url| {
        let Some(profile) = set.profile_for(url) else {
            return true;
        };
        match own.iter_mut().find(|(id, _)| id == profile) {
            Some((_, urls)) => urls.push(url.clone()),
            None => own.push((profile.to_string(), vec![url.clone()])),
        }
        false
    });
    own
}

fn show_links(window: &Window, urls: &[String]) {
    window.with(|window, app| {
        app.show_links(window, urls);
        app.paint(window);
        window.focus_and_restore();
    });
}

/// With no window busy: does what they asked for, and lets go of those that are leaving.
fn between(shared: &Rc<Shared>, windows: &mut Vec<Window>) {
    for args in desk::arrived() {
        shared.order(match removed(&args) {
            Some(id) => Order::AppGone(id.to_string()),
            None => Order::Open(Opening::launch(&args)),
        });
    }
    loop {
        let next = shared.orders.borrow_mut().pop_front();
        let Some(order) = next else {
            break;
        };
        carry_out(shared, order, windows);
        shared.count(windows);
        shared.all_groups().iter().for_each(|store| store.wake());
    }
    for store in shared.all_groups() {
        let of = |app: &SonariApp| !app.is_settings() && !app.is_app() && Rc::ptr_eq(&app.group_list, &store);
        let mine: Vec<&Window> = windows.iter().filter(|w| !w.is_leaving() && w.with(|_, app| of(app)) == Some(true)).collect();
        tab_groups::sync(&store, &mine);
    }
    tell_pages(shared, windows);
    if shared.left.is_due() {
        let open = windows.iter().filter(|w| browses_openly(w));
        let open = open.filter_map(|w| w.with(|window, app| app.as_left(window)));
        shared.left.are_now(open.collect());
    }
    while let Some(n) = windows.iter().position(Hosted::is_leaving) {
        let window = windows.remove(n);
        finish(shared, window, windows);
        shared.count(windows);
    }
    let last = shared.last.take();
    for order in last {
        carry_out(shared, order, windows);
    }
}

/// The settings, while they are open, know the pages the other windows show.
fn tell_pages(shared: &Shared, windows: &[Window]) {
    use std::hash::{Hash, Hasher};
    let Some(settings) = the_settings(windows) else {
        return;
    };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let open = || windows.iter().filter(|w| browses_openly(w));
    for window in open() {
        window.with(|_, app| (app.active, app.pages_mark())).hash(&mut hasher);
    }
    let mark = hasher.finish().max(1);
    if shared.pages.replace(mark) == mark {
        return;
    }
    let mut sites: Vec<String> = open().filter_map(|w| w.with(|_, app| app.pages_open().0)).flatten().collect();
    sites.sort_unstable();
    sites.dedup();
    let front = last_used(windows).and_then(|w| w.with(|_, app| app.pages_open().1)).flatten();
    let before = (shared.open_sites.replace(sites), shared.front_page.replace(front));
    if (&before.0, &before.1) != (&*shared.open_sites.borrow(), &*shared.front_page.borrow()) {
        settings.with(|window, app| {
            app.pages_changed();
            app.paint(window);
        });
    }
}

/// Whether `window` is one with pages, like `kin`, that stays open.
fn browses(window: &Window, kin: &Kin) -> bool {
    !window.is_leaving() && window.with(|_, app| !app.is_settings() && app.kin() == *kin) == Some(true)
}

/// Whether it is one with tabs, of any profile, and not private.
fn browses_openly(window: &Window) -> bool {
    !window.is_leaving() && window.with(|_, app| !app.is_settings() && !app.is_app() && !app.private) == Some(true)
}

fn is_app(window: &Window) -> bool {
    window.with(|_, app| app.is_app()) == Some(true)
}

fn is_settings(window: &Window) -> bool {
    window.with(|_, app| app.is_settings()) == Some(true)
}

fn the_settings(windows: &[Window]) -> Option<&Window> {
    windows.iter().find(|w| !w.is_leaving() && is_settings(w))
}

impl Shared {
    /// The windows that browse are each other's peers; the one of the settings is no window of pages.
    fn count(&self, windows: &[Window]) {
        let peers = windows.iter().filter(|w| !w.is_leaving() && !is_settings(w));
        *self.peers.borrow_mut() = peers.filter_map(|w| w.with(|_, app| Peer { hwnd: w.hwnd(), kin: app.kin(), app: app.is_app() })).collect();
        self.updates.rings(windows.iter().filter_map(|w| w.with(|window, _| window.wake_handle())).collect());
    }
}

fn staying(windows: &[Window], hwnd: HWND) -> Option<&Window> {
    windows.iter().find(|w| w.hwnd() == hwnd && !w.is_leaving())
}

/// The window last used that is not private: of all of them, the one nearest the front.
fn last_used(windows: &[Window]) -> Option<&Window> {
    last_used_of(windows, None)
}

/// Tells what is new, over the window used last, to who was not told yet.
fn tell_news(windows: &[Window]) {
    if let Some(window) = last_used(windows) {
        window.with(|window, app| app.tell_news(window));
    }
}

/// The same of those of `profile`.
fn last_used_of<'a>(windows: &'a [Window], profile: Option<&str>) -> Option<&'a Window> {
    use windows::Win32::UI::WindowsAndMessaging::{GW_HWNDNEXT, GetTopWindow, GetWindow};
    /// Windows may come and go meanwhile: never round and round.
    const MOST: usize = 10_000;
    let of_it = |w: &Window| profile.is_none_or(|id| w.with(|_, app| app.profile == id) == Some(true));
    let open: Vec<&Window> = windows.iter().filter(|w| browses_openly(w) && of_it(w)).collect();
    if open.len() < 2 {
        return open.first().copied();
    }
    // SAFETY: Only walks the desktop's windows from the front to the back.
    let mut next = unsafe { GetTopWindow(None) }.ok();
    for _ in 0..MOST {
        let Some(hwnd) = next else {
            break;
        };
        if let Some(found) = open.iter().find(|w| w.hwnd() == hwnd) {
            return Some(found);
        }
        // SAFETY: As above; a window gone since ends the walk.
        next = unsafe { GetWindow(hwnd, GW_HWNDNEXT) }.ok();
    }
    open.first().copied()
}

fn carry_out(shared: &Rc<Shared>, order: Order, windows: &mut Vec<Window>) {
    match order {
        // One that cannot be made leaves the others as they are.
        Order::Open(opening) => {
            let plain = opening.is_plain();
            if start(shared, opening, windows).is_ok() && plain {
                tell_news(windows);
            }
        }
        Order::Join { tabs, window, kin, at } => match staying(windows, window) {
            Some(window) => join(window, tabs, at),
            // It closed meanwhile: they get one of their own.
            None => shared.order(Order::Open(Opening { private: kin.private, profile: kin.profile, tabs, ..Opening::default() })),
        },
        Order::Receive { profile, tabs } => match last_used_of(windows, Some(&profile)) {
            Some(window) => join(window, tabs, usize::MAX),
            None => shared.order(Order::Open(Opening { profile, tabs, ..Opening::default() })),
        },
        Order::Fetch { from, tab, window, at, side } => {
            if let (Some(from), Some(window)) = (staying(windows, from), staying(windows, window)) {
                let tabs = from.with(|window, app| app.lift_tabs(window, &[tab])).unwrap_or_default();
                match side {
                    None => join(window, tabs, at),
                    // It goes where it was let go, the tab in front staying so.
                    Some(side) => {
                        window.with(|window, app| {
                            app.take_in_tabs(window, tabs, at, false);
                            app.land_on_side(window, &[tab], side);
                            app.paint(window);
                            window.focus_and_restore();
                        });
                    }
                }
            }
        }
        Order::Merge { window: into } => {
            let Some(window) = staying(windows, into) else {
                return;
            };
            let kin = window.with(|_, app| app.kin()).unwrap_or_default();
            for other in windows.iter().filter(|w| w.hwnd() != into && browses(w, &kin) && !is_app(w)) {
                let tabs = other.with(|window, app| app.lift_own(window));
                // After its own there, with the tab in front of them staying so.
                window.with(|window, app| {
                    app.show_set(window, None, false);
                    app.take_in_tabs(window, tabs.unwrap_or_default(), usize::MAX, false);
                });
            }
            window.with(|window, app| app.paint(window));
        }
        Order::Follow { from, settings, pins } => {
            for other in windows.iter().filter(|w| w.hwnd() != from && !w.is_leaving()) {
                other.with(|window, app| app.follow(window, &settings, &pins));
            }
        }
        Order::Files { from, kin, news } => {
            for other in windows.iter().filter(|w| w.hwnd() != from && browses(w, &kin)) {
                other.with(|window, app| {
                    app.hear_files(&news);
                    app.paint(window);
                });
            }
        }
        Order::Keep { kept, kin } => {
            let next = windows.iter().find(|w| browses(w, &kin));
            match next {
                Some(window) => {
                    window.with(|_, app| app.keep(kept));
                    window.with(|window, app| app.paint(window));
                }
                // None left to go on with them: they end.
                None => drop(kept),
            }
        }
        Order::Forget { from, profile, since } => {
            let kin = Kin::new(false, &profile);
            for window in windows.iter().filter(|w| w.with(|_, app| app.kin()).as_ref() == Some(&kin)) {
                window.with(|window, app| {
                    app.tabs.forget_closed_since(since);
                    if window.hwnd() != from {
                        app.hear_forgotten(since);
                        app.paint(window);
                    }
                });
            }
            shared.left.forget(&profile, since);
        }
        // One that cannot be made leaves the others as they are.
        Order::Settings { place, near, profile } => drop(show_settings(shared, place, near, profile, windows)),
        Order::Elsewhere(errand) => run_errand(shared, errand, windows),
        Order::Show { profile, url, post } => {
            let shown = show_in(shared, &profile, vec![url], windows);
            if let (Ok(()), Some(post)) = (shown, post)
                && let Some(window) = last_used_of(windows, Some(&profile))
            {
                window.with(|_, own| {
                    if let Some(id) = own.tabs.active_id() {
                        own.web.send_first(id, *post);
                    }
                });
            }
        }
        Order::AppChanged { id, was } => {
            let Some(app) = shared.common.apps.get(&id) else {
                return;
            };
            super::app_identity::register(&app, was.as_deref());
            shared.common.apps.look_after();
            for window in windows.iter().filter(|w| !w.is_leaving()) {
                window.with(|window, own| own.app_changed(window, &app));
            }
        }
        Order::AppGone(id) => {
            let app = shared.common.apps.remove(&id);
            super::app_identity::unregister(&id, app.as_ref().map_or("", |app| &app.name));
            let Some(app) = app else {
                return;
            };
            shared.common.apps.look_after();
            for window in windows.iter().filter(|w| !w.is_leaving()) {
                window.with(|window, own| own.app_is_gone(window, &app));
            }
            // What it kept goes with the last of its pages.
            if let Some(name) = app.engine_name()
                && let Some(window) = windows.iter().find(|w| !w.is_leaving())
            {
                window.with(|_, own| own.web.delete_profile(name));
            }
        }
        Order::AppEmpty(id) => {
            // One with the engine running does it now; another, once it runs.
            let runs = windows.iter().filter(|w| !w.is_leaving()).max_by_key(|w| w.with(|_, own| own.web.is_running()) == Some(true));
            if let (Some(app), Some(window)) = (shared.common.apps.get(&id), runs) {
                window.with(|_, own| own.web.empty_app(&app));
            }
        }
        Order::AppEmptied(id) => {
            for window in windows.iter().filter(|w| !w.is_leaving()) {
                window.with(|window, own| own.app_starts_again(window, &id));
            }
        }
        Order::Extensions => {
            for window in windows.iter().filter(|w| !w.is_leaving()) {
                window.with(|_, app| app.web.extensions(web::ExtensionOp::List));
            }
        }
        Order::Emptied { profile, site } => {
            let kin = Kin::new(false, &profile);
            for window in windows.iter().filter(|w| browses(w, &kin)) {
                window.with(|_, app| app.reload_site(&site));
            }
        }
        Order::Gone(profile) => {
            let kin = Kin::new(false, &profile);
            // The apps that were signed in there go on in the first one.
            shared.common.apps.profile_gone(&profile);
            for window in windows.iter().filter(|w| browses(w, &kin)) {
                window.with(|window, app| {
                    app.leaves_anyway = true;
                    app.leave(window);
                });
            }
            // The settings are about one that is still there.
            if let Some(settings) = the_settings(windows) {
                settings.with(|window, app| {
                    let shown = app.profile.clone();
                    app.turn_to_profile(&shown);
                    app.paint(window);
                });
            }
            shared.groups.borrow_mut().remove(&profile);
            shared.left.keep_profiles(&kept_preferences().settings.profiles);
            // Its files go once its windows, which write them last, are gone.
            shared.order_last(Order::Sweep);
        }
        Order::Sweep => profile_work::sweep(&kept_preferences().settings.profiles),
        Order::Library { from } => {
            for other in windows.iter().filter(|w| w.hwnd() != from && !w.is_leaving()) {
                other.with(|window, app| {
                    app.sync_library();
                    app.forms.refresh();
                    app.paint(window);
                });
            }
        }
        Order::Restart => {
            // The one last used opens last, in front of the others.
            let front = last_used(windows).map(Hosted::hwnd);
            let normal = windows.iter().filter(|w| browses_openly(w));
            let mut open: Vec<&Window> = normal.collect();
            open.sort_by_key(|w| Some(w.hwnd()) == front);
            let again = open.iter().filter_map(|w| w.with(|window, app| app.as_it_is(window))).collect();
            let apps = windows.iter().filter(|w| !w.is_leaving()).filter_map(|w| w.with(|window, app| app.app_as_it_is(window))).flatten().collect();
            if shared.updates.start_again(&Reopen { windows: again, apps }) {
                for window in windows.iter().filter(|w| !w.is_leaving()) {
                    window.with(|window, app| {
                        app.leaves_anyway = true;
                        app.leave(window);
                    });
                }
            }
        }
    }
}

/// Does `errand` in the window last used, or in a new one, which comes to the front.
fn run_errand(shared: &Rc<Shared>, errand: Errand, windows: &mut Vec<Window>) {
    let opened = last_used(windows).is_none();
    if opened {
        let urls = match &errand {
            Errand::Page(url) => vec![url.clone()],
            _ => Vec::new(),
        };
        if start(shared, Opening { urls, ..Opening::default() }, windows).is_err() {
            return;
        }
    }
    let Some(window) = last_used(windows) else {
        return;
    };
    window.with(|window, app| {
        app.run_errand(window, errand, opened);
        app.paint(window);
        window.focus_and_restore();
    });
}

fn join(window: &Window, tabs: Vec<Moving>, at: usize) {
    if tabs.is_empty() {
        return;
    }
    window.with(|window, app| {
        app.take_in_tabs(window, tabs, at, true);
        app.paint(window);
        window.focus_and_restore();
    });
}

/// A window that is leaving goes, or comes back when it was only its surface that was lost.
fn finish(shared: &Rc<Shared>, window: Window, others: &mut Vec<Window>) {
    let (window, mut app) = window.into_parts();
    if app.closes_for_good(&window) {
        app.clear_away(&window, others.is_empty());
        // What it draws with goes before the window it draws in.
        drop(app);
        drop(window);
        return;
    }
    if let Ok(window) = rebuild_window(shared, *window, &mut app) {
        let unseen = app.is_unseen();
        let window = Hosted::new(window, *app);
        if !unseen {
            window.open();
        }
        others.push(window);
    }
}

/// Where a window of `rect`'s size opens when others are at `taken`: a step down and to the right of
/// one that is right there, within `area`.
pub(super) fn beside(rect: ScreenRect, taken: &[ScreenRect], area: ScreenRect, s: f32) -> ScreenRect {
    let step = (STEP * s).round() as i32;
    let near = |a: &ScreenRect, b: &ScreenRect| (a.x - b.x).abs() < step && (a.y - b.y).abs() < step;
    let mut place = rect;
    for _ in 0..=taken.len() {
        let Some(other) = taken.iter().find(|other| near(other, &place)) else {
            break;
        };
        (place.x, place.y) = (other.x + step, other.y + step);
        // Past the edges, from the corner on.
        if place.x + place.width > area.x + area.width || place.y + place.height > area.y + area.height {
            place.x = area.x + (place.x - area.x) % (step * 4).max(1);
            place.y = area.y + (place.y - area.y) % (step * 4).max(1);
        }
    }
    place
}

/// Where a window of `size` goes when its tab is let go at `at` of the screen: with its toolbar
/// under the pointer, whole on `area` when it fits.
pub(super) fn under_pointer(at: (i32, i32), size: (i32, i32), area: ScreenRect, s: f32) -> ScreenRect {
    let (width, height) = (size.0.min(area.width), size.1.min(area.height));
    let grip = ((GRIP.0 * s).round() as i32, (GRIP.1 * s).round() as i32);
    let x = (at.0 - grip.0.min(width / 2)).clamp(area.x, area.x + area.width - width);
    let y = (at.1 - grip.1).clamp(area.y, area.y + area.height - height);
    ScreenRect::new(x, y, width, height)
}

/// The work area and scale of the monitor at `at` of the screen, or of the first one.
pub(super) fn monitor_at(at: (i32, i32)) -> Option<(ScreenRect, f32)> {
    let monitors = all_monitors_metrics();
    let holds = |r: &ScreenRect| at.0 >= r.x && at.1 >= r.y && at.0 < r.x + r.width && at.1 < r.y + r.height;
    let found = monitors.iter().find(|m| holds(&m.metrics.screen_rect)).or(monitors.first())?;
    Some((found.metrics.work_area, found.metrics.dpi_scale))
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: ScreenRect = ScreenRect { x: -1366, y: 0, width: 1366, height: 728 };

    #[test]
    fn the_windows_share_the_menus_glass_until_it_is_lost() {
        let shared = Shared::default();
        // With no device there is none, and the next menu tries again.
        assert!(shared.menu_glass(None).is_none());
        let made = MenuCapture::default();
        *shared.menu_glass.borrow_mut() = Some(made.clone());
        assert!(shared.menu_glass(None).is_some_and(|glass| std::sync::Arc::ptr_eq(&glass, &made)));
        shared.lose_menu_glass();
        assert!(shared.menu_glass(None).is_none());
    }

    #[test]
    fn the_probe_is_only_what_is_asked_alone() {
        let args = |all: &[&str]| all.iter().map(|one| (*one).to_string()).collect::<Vec<_>>();
        assert!(asks_for_probe(&args(&[PROBE_ARG])));
        assert!(!asks_for_probe(&args(&[])));
        assert!(!asks_for_probe(&args(&[PROBE_ARG, "https://a.com/"])));
        assert!(!asks_for_probe(&args(&["https://a.com/"])));
    }

    #[test]
    fn a_window_opens_a_step_from_the_one_right_there() {
        let rect = ScreenRect::new(-1300, 40, 900, 600);
        assert_eq!(beside(rect, &[], AREA, 1.0), rect);
        assert_eq!(beside(rect, &[ScreenRect::new(-900, 40, 400, 400)], AREA, 1.0), rect);
        let second = beside(rect, &[rect], AREA, 1.0);
        assert_eq!((second.x, second.y), (-1272, 68));
        let third = beside(rect, &[rect, second], AREA, 1.0);
        assert_eq!((third.x, third.y, third.width), (-1244, 96, 900));
        // Windows may have moved the first a little when it opened.
        let moved = beside(rect, &[ScreenRect::new(-1300, 58, 900, 600)], AREA, 1.0);
        assert_eq!((moved.x, moved.y), (-1272, 86));
        // Never past the edges, however many there are.
        let mut taken = vec![rect];
        for _ in 0..12 {
            let next = beside(rect, &taken, AREA, 1.0);
            assert!(next.x >= AREA.x && next.y >= AREA.y, "{next:?}");
            assert!(next.x + 160 < AREA.x + AREA.width && next.y + 48 < AREA.y + AREA.height, "{next:?}");
            taken.push(next);
        }
    }

    #[test]
    fn a_tab_let_go_opens_its_window_under_the_pointer_and_on_the_monitor() {
        let rect = under_pointer((-700, 300), (800, 400), AREA, 1.0);
        assert_eq!((rect.x, rect.y, rect.width, rect.height), (-880, 278, 800, 400));
        // By the corner, the whole window is still seen.
        let rect = under_pointer((-2, 725), (800, 400), AREA, 1.0);
        assert_eq!((rect.x + rect.width, rect.y + rect.height), (0, 728));
        let rect = under_pointer((-1366, 0), (800, 400), AREA, 1.0);
        assert_eq!((rect.x, rect.y), (-1366, 0));
        // One larger than the monitor is made to fit it.
        let rect = under_pointer((-700, 300), (3000, 2000), AREA, 1.0);
        assert_eq!((rect.x, rect.y, rect.width, rect.height), (-1366, 0, 1366, 728));
    }

    #[test]
    fn a_launch_says_what_to_open_and_whether_in_private() {
        let args = ["https://a.com/", "--private", "C:\\b.html"].map(String::from);
        let opening = Opening::launch(&args);
        assert!(opening.private && opening.launched);
        assert!(!opening.is_links(), "a private window of its own");
        let link = Opening::launch(&["https://a.com/login?code=1".to_string()]);
        assert!(link.is_links(), "a tab of the window that is open");
        assert!(!Opening::launch(&[]).is_links(), "a new window was asked for");
        assert!(!Opening { urls: link.urls, ..Opening::default() }.is_links(), "Open in New Window is one");
        assert_eq!(opening.urls, ["https://a.com/", "file:///C:/b.html"]);
        // As Windows asks for a file on a double click.
        let file = Opening::launch(&[r"C:\Users\Ana\Área de Trabalho\nota 1.html".to_string()]);
        assert_eq!(file.urls, ["file:///C:/Users/Ana/%C3%81rea%20de%20Trabalho/nota%201.html"]);
        assert!(file.is_links());
        assert!(!Opening::launch(&[]).private);
        // The languages are offered over what was asked for with nothing else in mind.
        assert!(Opening::launch(&[]).is_plain() && !Opening::default().is_plain());
        assert!(!opening.is_plain() && !Opening::launch(&["C:\\b.html".to_string()]).is_plain());
        assert!(!Opening::launch(&["--private".to_string()]).is_plain());
        assert!(!Opening { app: Some(AppAsked::new("a")), ..Opening::launch(&[]) }.is_plain());
    }

    #[test]
    fn links_go_to_the_profile_their_site_opens_in() {
        use shell_core::sonari::profiles::{FIRST, Symbol, Tint};
        let mut set = SonariSettings::default();
        let work = set.profiles.add("Trabalho", Symbol::Work, Tint::Pink, false).unwrap();
        set.edit_site("https://loja.example/", |site| site.opens_in = Some(work.clone()));
        set.edit_site("https://casa.example/", |site| site.opens_in = Some(FIRST.to_string()));
        let all = || ["https://loja.example/a", "https://outro.example/", "https://casa.example/", "https://www.loja.example/b"].map(str::to_string).to_vec();
        let mut urls = all();
        let own = apart(&mut urls, &set);
        assert_eq!(urls, ["https://outro.example/"]);
        assert_eq!(own[0], (work.clone(), vec!["https://loja.example/a".to_string(), "https://www.loja.example/b".to_string()]));
        assert_eq!(own[1], (FIRST.to_string(), vec!["https://casa.example/".to_string()]));
        // With that profile gone, and no other left, they go where every link does.
        assert!(set.remove_profile(&work) && !set.remove_profile(&work));
        assert!(set.site("https://loja.example/").is_none());
        let mut urls = all();
        assert!(apart(&mut urls, &set).is_empty() && urls == all());
    }

    #[test]
    fn no_two_windows_number_their_tabs_alike() {
        let shared = Shared::default();
        let (one, two) = (shared.next_tabs(), shared.next_tabs());
        assert_eq!(one, 1);
        assert!(two - one > 1 << 31);
        assert!(shared.next_tabs() < web::OVERLAY);
    }
}
