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
use shell_core::sonari::settings::{OpensWith, SonariSettings};
use shell_core::sonari::update::Reopen;
use shell_ports::PortError;
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, SendMessageW, WM_APP, WindowFromPoint};

use super::desk::{self, Desk};
use super::download_work::FileNews;
use super::group_side::SideLanding;
use super::moving::{Kept, Moving};
use super::update::{self, Launch, Updater};
use super::{PRIVATE_ARG, SonariApp, left, open_window, rebuild_window, tab_groups, web};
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

/// A window to open.
#[derive(Default)]
pub(super) struct Opening {
    pub(super) private: bool,
    /// Addresses or files to show, each in a tab.
    pub(super) urls: Vec<String>,
    /// Tabs of another window to show, as they are.
    pub(super) tabs: Vec<Moving>,
    /// Where, when it matters.
    pub(super) place: Option<ScreenRect>,
    /// Asked for by starting Sonari, not from one of its windows.
    pub(super) launched: bool,
    /// A window that was open before, to open as it was.
    pub(super) again: Option<LeftWindow>,
}

impl Opening {
    /// What Sonari was started with: addresses or files, and `--private`.
    fn launch(args: &[String]) -> Self {
        Self {
            private: args.iter().any(|arg| arg == PRIVATE_ARG),
            urls: args.iter().filter(|arg| *arg != PRIVATE_ARG).cloned().collect(),
            launched: true,
            ..Self::default()
        }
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
    Join { tabs: Vec<Moving>, window: HWND, private: bool, at: usize },
    /// Tab `tab` of the window `from`, dragged by Windows' own drag, was let go in `window`: among
    /// its tabs, or on its sidebar.
    Fetch { from: HWND, tab: u64, window: HWND, at: usize, side: Option<SideLanding> },
    /// Every other window like `window` gives it its tabs.
    Merge { window: HWND },
    /// The settings changed in `from`: the others follow.
    Follow { from: HWND, settings: Box<SonariSettings>, pinned: Vec<String> },
    /// What `from` has to say of the files in its list.
    Files { from: HWND, private: bool, news: Vec<FileNews> },
    /// Files still coming to a window that closed.
    Keep { kept: Vec<Kept>, private: bool },
    /// The history from `since` on was cleared, or all of it: what closed since then goes too.
    Forget { since: Option<i64> },
    /// Sonari starts again with these windows, as the new version when one is ready.
    Restart,
}

#[derive(Clone, Copy)]
struct Peer {
    hwnd: HWND,
    private: bool,
}

/// What the windows have together.
#[derive(Default)]
pub(super) struct Shared {
    /// What their pages share.
    pub(super) common: web::Common,
    orders: RefCell<VecDeque<Order>>,
    peers: RefCell<Vec<Peer>>,
    opened: Cell<u64>,
    /// The Tab Groups, which are every window's.
    pub(super) groups: tab_groups::Store,
    /// The windows that can be opened again.
    pub(super) left: left::Store,
    /// What the menus of every window see what is behind through, once one is started.
    menu_glass: RefCell<Option<MenuCapture>>,
    /// Newer versions of Sonari.
    pub(super) updates: Updater,
}

impl Shared {
    /// What the windows of Sonari `version` have together.
    fn of(version: &str) -> Self {
        Self { updates: Updater::new(version), ..Self::default() }
    }

    pub(super) fn order(&self, order: Order) {
        self.orders.borrow_mut().push_back(order);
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

    /// Whether no window was there yet.
    pub(super) fn is_empty(&self) -> bool {
        self.peers.borrow().is_empty()
    }

    /// Whether there is a window that is not private.
    pub(super) fn has_normal(&self) -> bool {
        self.peers.borrow().iter().any(|p| !p.private)
    }

    /// Whether there is a private window.
    pub(super) fn has_private(&self) -> bool {
        self.peers.borrow().iter().any(|p| p.private)
    }

    /// Whether there is another window like `hwnd`, private or not.
    pub(super) fn has_others(&self, hwnd: HWND, private: bool) -> bool {
        self.peers.borrow().iter().any(|p| p.hwnd != hwnd && p.private == private)
    }

    /// Whether there is more than one window like the asking one, private or not.
    pub(super) fn several(&self, private: bool) -> bool {
        self.peers.borrow().iter().filter(|p| p.private == private).count() > 1
    }

    /// The other window like `hwnd` that is under `at` of the screen, with nothing over it there.
    pub(super) fn window_at(&self, at: (i32, i32), hwnd: HWND, private: bool) -> Option<HWND> {
        // SAFETY: Reads which window is there.
        let top = unsafe { GetAncestor(WindowFromPoint(POINT { x: at.0, y: at.1 }), GA_ROOT) };
        self.peers.borrow().iter().find(|p| p.hwnd == top && p.hwnd != hwnd && p.private == private).map(|p| p.hwnd)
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
    pub(super) private: bool,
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
    launch.wait();
    let args = launch.args.as_slice();
    // The folders are what two Sonaris cannot both have.
    let name = format!("{}|{}", super::default_sonari_prefs_path().display(), web::data_folder().display());
    let Some(mut desk) = Desk::take(&name, args) else {
        return Ok(());
    };
    let shared = Rc::new(Shared::of(version));
    shared.updates.tidy();
    shared.groups.load(super::default_library_path().with_file_name(tab_groups::FILE));
    shared.left.load(super::default_library_path().with_file_name(left::FILE), &kept_preferences());
    let mut windows = Vec::new();
    for again in shared.left.started_again(launch.windows().windows) {
        let opening = Opening { again: Some(again), ..Opening::default() };
        windows.extend(open(&shared, opening, &windows));
        shared.count(&windows);
    }
    launch.done();
    if windows.is_empty() || !args.is_empty() {
        start(&shared, Opening::launch(args), &mut windows)?;
    }
    try_glass_ahead();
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
            start(&shared, Opening::launch(&args), &mut windows)?;
        }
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
    let maximized = opening.again.as_ref().is_some_and(|again| again.window.maximized);
    let taken: Vec<ScreenRect> = others.iter().filter_map(|w| w.with(|window, _| window.placed_rect()).flatten()).collect();
    let (window, mut app) = open_window(shared, opening, &taken)?;
    // What is still coming is not read from the disk: each of the others knows of all of it.
    let coming = others.iter().find_map(|w| w.with(|_, other| (other.private == app.private).then(|| other.coming_files())).flatten());
    app.hear_files(&coming.unwrap_or_default());
    let window = Hosted::new(window, app);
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

/// Opens what is asked for, after the windows of the last session when Sonari opens with them.
fn start(shared: &Rc<Shared>, opening: Opening, windows: &mut Vec<Window>) -> Result<(), PortError> {
    let first = opening.launched && !opening.private && last_used(windows).is_none();
    if first && kept_preferences().settings.opens_with == OpensWith::LastSession {
        for again in shared.left.take_session() {
            let opening = Opening { again: Some(again), ..Opening::default() };
            windows.push(open(shared, opening, windows)?);
            shared.count(windows);
        }
        if opening.urls.is_empty() && last_used(windows).is_some() {
            return Ok(());
        }
    }
    if opening.is_links()
        && let Some(window) = last_used(windows)
    {
        window.with(|window, app| {
            app.show_links(window, &opening.urls);
            app.paint(window);
            window.focus_and_restore();
        });
        return Ok(());
    }
    windows.push(open(shared, opening, windows)?);
    shared.count(windows);
    Ok(())
}

/// With no window busy: does what they asked for, and lets go of those that are leaving.
fn between(shared: &Rc<Shared>, windows: &mut Vec<Window>) {
    for args in desk::arrived() {
        shared.order(Order::Open(Opening::launch(&args)));
    }
    loop {
        let next = shared.orders.borrow_mut().pop_front();
        let Some(order) = next else {
            break;
        };
        carry_out(shared, order, windows);
        shared.count(windows);
        shared.groups.wake();
    }
    tab_groups::sync(shared, windows);
    if shared.left.is_due() {
        let open = windows.iter().filter(|w| !w.is_leaving());
        let open = open.filter_map(|w| w.with(|window, app| (!app.private).then(|| app.as_left(window))).flatten());
        shared.left.are_now(open.collect());
    }
    while let Some(n) = windows.iter().position(Hosted::is_leaving) {
        let window = windows.remove(n);
        finish(shared, window, windows);
        shared.count(windows);
    }
}

impl Shared {
    fn count(&self, windows: &[Window]) {
        let peers = windows.iter().filter(|w| !w.is_leaving());
        *self.peers.borrow_mut() = peers.filter_map(|w| w.with(|_, app| Peer { hwnd: w.hwnd(), private: app.private })).collect();
        self.updates.rings(windows.iter().filter_map(|w| w.with(|window, _| window.wake_handle())).collect());
    }
}

fn staying(windows: &[Window], hwnd: HWND) -> Option<&Window> {
    windows.iter().find(|w| w.hwnd() == hwnd && !w.is_leaving())
}

/// The window last used that is not private: of all of them, the one nearest the front.
fn last_used(windows: &[Window]) -> Option<&Window> {
    use windows::Win32::UI::WindowsAndMessaging::{GW_HWNDNEXT, GetTopWindow, GetWindow};
    /// Windows may come and go meanwhile: never round and round.
    const MOST: usize = 10_000;
    let open: Vec<&Window> = windows.iter().filter(|w| !w.is_leaving() && w.with(|_, app| app.private) == Some(false)).collect();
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
        Order::Open(opening) => drop(start(shared, opening, windows)),
        Order::Join { tabs, window, private, at } => match staying(windows, window) {
            Some(window) => join(window, tabs, at),
            // It closed meanwhile: they get one of their own.
            None => shared.order(Order::Open(Opening { private, tabs, ..Opening::default() })),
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
            let private = window.with(|_, app| app.private);
            for other in windows.iter().filter(|w| w.hwnd() != into && !w.is_leaving() && w.with(|_, app| app.private) == private) {
                let tabs = other.with(|window, app| app.lift_own(window));
                // After its own there, with the tab in front of them staying so.
                window.with(|window, app| {
                    app.show_set(window, None, false);
                    app.take_in_tabs(window, tabs.unwrap_or_default(), usize::MAX, false);
                });
            }
            window.with(|window, app| app.paint(window));
        }
        Order::Follow { from, settings, pinned } => {
            for other in windows.iter().filter(|w| w.hwnd() != from && !w.is_leaving()) {
                other.with(|window, app| app.follow(window, &settings, &pinned));
            }
        }
        Order::Files { from, private, news } => {
            for other in windows.iter().filter(|w| w.hwnd() != from && !w.is_leaving()) {
                other.with(|window, app| {
                    if app.private == private {
                        app.hear_files(&news);
                        app.paint(window);
                    }
                });
            }
        }
        Order::Keep { kept, private } => {
            let next = windows.iter().find(|w| !w.is_leaving() && w.with(|_, app| app.private) == Some(private));
            match next {
                Some(window) => {
                    window.with(|_, app| app.keep(kept));
                    window.with(|window, app| app.paint(window));
                }
                // None left to go on with them: they end.
                None => drop(kept),
            }
        }
        Order::Forget { since } => {
            for window in windows.iter().filter(|w| w.with(|_, app| app.private) == Some(false)) {
                window.with(|_, app| app.tabs.forget_closed_since(since));
            }
            shared.left.forget(since);
        }
        Order::Restart => {
            // The one last used opens last, in front of the others.
            let front = last_used(windows).map(Hosted::hwnd);
            let normal = windows.iter().filter(|w| !w.is_leaving() && w.with(|_, app| app.private) == Some(false));
            let mut open: Vec<&Window> = normal.collect();
            open.sort_by_key(|w| Some(w.hwnd()) == front);
            let again = open.iter().filter_map(|w| w.with(|window, app| app.as_it_is(window))).collect();
            if shared.updates.start_again(&Reopen { windows: again }) {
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
        let window = Hosted::new(window, *app);
        window.open();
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
        assert_eq!(opening.urls, ["https://a.com/", "C:\\b.html"]);
        assert!(!Opening::launch(&[]).private);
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
