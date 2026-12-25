//! What Sonari does with the Tab Groups (`shell_core::sonari::groups`), as Safari 26 does: the menu
//! of the toolbar's arrow, making, naming, moving and deleting them, and their tabs.
//!
//! The groups belong to Sonari: the [`Store`] the windows share has them, and writes them. A window
//! works on its own tabs only; with no window busy, [`sync`] tells the list what each did to the
//! groups it shows, and has the others follow. The sidebar's part is in `group_side.rs`.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use mako_ui::text::FontFace;
use mako_ui::tokens::Typography;
use mako_ui::widgets::text_field::{Clipboard, TextField};
use shell_core::SonariStrings;
use shell_core::i18n::{counted, fill};
use shell_core::sonari::groups::{GroupId, NAME_MOST, TabGroups, Told, is_start};
use shell_core::sonari::open_tabs::OpenTab;
use shell_core::sonari::settings::site_key;
use shell_core::sonari::{START_URL, Tab, display_address, is_own_page};
use shell_ui::{GlassMenuIcon, WebIcon};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VSC_TO_VK, MapVirtualKeyW};
use windows::Win32::UI::WindowsAndMessaging::{WM_SYSCHAR, WM_SYSKEYDOWN};

use super::dialog::{Answer, Ask, AskKind};
use super::group_side::{Held, SideLanding};
use super::layout::Hit;
use super::left::Reopens;
use super::menus::{Action, Builder};
use super::pages::SideRow;
use super::start_buttons::Beside;
use super::{Damage, SonariApp, command_for, read_or_keep, write_atomically};
use crate::app_kit::clipboard::SystemClipboard;
use crate::app_window::{AppWakeHandle, MakoAppWindow, WinModifiers, vk};
use crate::app_window::hosted::Hosted;

/// The file they are in, beside the library.
pub(super) const FILE: &str = "sonari-groups.json";
/// How often it is written, at the most, while pages go from one address to another. What tabs a
/// group has is written at once.
const WRITE_EVERY: Duration = Duration::from_secs(1);
/// The same for titles alone, which some pages change all the time.
const TITLES_EVERY: Duration = Duration::from_secs(60);

thread_local! {
    /// Whether there is any group: only then are their keys taken from the pages.
    static ANY: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn any() -> bool {
    ANY.get()
}

/// A command's key with Alt while Sonari's own surface has the keyboard, which the window passes on
/// for the arrows alone: the key to run, or `None` for the letter Windows makes of it, which would
/// sound as a menu that is not there.
pub(super) fn alt_key(msg: u32, wparam: usize, lparam: isize, mods: WinModifiers) -> Option<Option<u16>> {
    let key = match msg {
        WM_SYSKEYDOWN => (wparam & 0xFFFF) as u16,
        // SAFETY: Asks the keyboard's layout which key is at a place on it.
        WM_SYSCHAR => unsafe { MapVirtualKeyW(((lparam >> 16) & 0xFF) as u32, MAPVK_VSC_TO_VK) as u16 },
        _ => return None,
    };
    if !mods.alt || matches!(key, vk::LEFT | vk::RIGHT) || command_for(key, mods).is_none() {
        return None;
    }
    Some((msg == WM_SYSKEYDOWN).then_some(key))
}

/// The groups every window of a profile has, and the file they are in.
#[derive(Default)]
pub(super) struct Store {
    /// None in a test: nothing is written.
    path: RefCell<Option<PathBuf>>,
    list: RefCell<TabGroups>,
    /// Counts the changes of the list: a window follows until it has seen the last.
    version: Cell<u64>,
    /// The most there is to write.
    unsaved: Cell<Option<Told>>,
    /// Asked to be woken for it.
    waking: Cell<bool>,
    written: Cell<Option<Instant>>,
    /// Something happened in a window since the last [`sync`].
    due: Cell<bool>,
    /// The window last used, and the groups each window has the tabs of.
    in_use: Cell<Option<isize>>,
    held: RefCell<Vec<(isize, GroupId)>>,
}

impl Store {
    pub(super) fn load(&self, path: PathBuf) {
        *self.list.borrow_mut() = read_or_keep(&path, TabGroups::from_json).unwrap_or_default();
        *self.path.borrow_mut() = Some(path);
        self.version.set(1);
        ANY.set(!self.list.borrow().is_empty());
    }

    /// The groups are to be looked at once no window is busy.
    pub(super) fn wake(&self) {
        self.due.set(true);
    }

    pub(super) fn used(&self, window: HWND) {
        self.in_use.set(Some(window.0 as isize));
    }

    /// Changes the list itself, and writes it: a group made, named, moved or deleted.
    fn change<R>(&self, what: impl FnOnce(&mut TabGroups) -> R) -> R {
        let out = what(&mut self.list.borrow_mut());
        self.version.set(self.version.get() + 1);
        // Written once the window that changed it told its tabs too.
        self.changed(Told::Tabs);
        self.due.set(true);
        ANY.set(!self.list.borrow().is_empty());
        out
    }

    fn changed(&self, what: Told) {
        self.unsaved.set(self.unsaved.get().max(Some(what)));
    }

    /// How long until what is unsaved is written: `None` with nothing to write.
    fn save_in(&self, since: Option<Duration>) -> Option<Duration> {
        let every = match self.unsaved.get()? {
            Told::Tabs => Duration::ZERO,
            Told::Went => WRITE_EVERY,
            Told::Same | Told::Looks => TITLES_EVERY,
        };
        Some(since.map_or(Duration::ZERO, |since| every.saturating_sub(since)))
    }

    /// Writes what is due, and has a window woken for what is not yet.
    fn save_in_time(&self, windows: &[&Hosted<SonariApp>]) {
        let Some(wait) = self.save_in(self.written.get().map(|at| at.elapsed())) else {
            return;
        };
        if wait.is_zero() {
            self.save();
        } else if wait <= WRITE_EVERY && !self.waking.get() {
            let wake = windows.iter().find(|w| !w.is_leaving()).and_then(|w| w.with(|window, _| window.wake_handle()));
            if let Some(wake) = wake {
                self.waking.set(true);
                wake_in(wait, wake);
            }
        }
    }

    pub(super) fn save(&self) {
        self.waking.set(false);
        if self.unsaved.take().is_none() {
            return;
        }
        self.written.set(Some(Instant::now()));
        if let (Some(path), Some(json)) = (self.path.borrow().as_ref(), self.list.borrow().to_json_pretty()) {
            write_atomically(path, &json);
        }
    }

    /// The window whose pages say where the tabs of `group` are: the one last used, when it has it.
    fn speaker(&self, group: GroupId) -> Option<isize> {
        let held = self.held.borrow();
        let of = |window: Option<isize>| held.iter().find(|h| h.1 == group && window.is_none_or(|w| w == h.0)).map(|h| h.0);
        self.in_use.get().and_then(|w| of(Some(w))).or_else(|| of(None))
    }
}

/// With no window busy: the list hears what each window did to its groups, and the windows hear
/// what the others did.
pub(super) fn sync(store: &Store, windows: &[&Hosted<SonariApp>]) {
    if !store.due.replace(false) {
        store.save_in_time(windows);
        return;
    }
    let open = || windows.iter().filter(|w| !w.is_leaving());
    let held = open().flat_map(|w| {
        let groups = w.with(|_, app| app.groups_held()).unwrap_or_default();
        groups.into_iter().map(|group| (w.hwnd().0 as isize, group))
    });
    *store.held.borrow_mut() = held.collect();
    for window in open() {
        window.with(|window, app| {
            // First what it has not heard: what it tells is all of its groups.
            app.hear_groups(window);
            app.tell_groups(window.hwnd());
        });
    }
    for window in open() {
        window.with(|window, app| app.hear_groups(window));
    }
    store.save_in_time(windows);
}

pub(super) fn wake_in(wait: Duration, wake: AppWakeHandle) {
    std::thread::spawn(move || {
        std::thread::sleep(wait);
        wake.wake();
    });
}

/// What a window has of the groups besides their tabs.
#[derive(Default)]
pub(super) struct State {
    /// The version of the list it follows.
    heard: u64,
    /// The sets whose tabs show in the sidebar.
    pub(super) open: HashSet<Option<GroupId>>,
    /// The set's own line is the one lit while this tab is in front at this address: nothing in it
    /// was chosen yet.
    pub(super) on_set: Option<(u64, String)>,
    /// Since when the set in front is another than the profile on disk says.
    turned: Option<Instant>,
    /// The group being named, in the sidebar.
    pub(super) naming: Option<(GroupId, TextField)>,
    /// The sidebar has the keyboard.
    pub(super) focused: bool,
    /// The toolbar's control that has the keyboard.
    pub(super) ring: Option<Hit>,
    /// The button, or the line of the sidebar, whose menu is open.
    pub(super) menu: Option<Hit>,
    pub(super) menu_line: Option<SideRow>,
    /// A group with the button down on it.
    pub(super) held: Option<Held>,
    /// Where on the sidebar the tab held by the tab bar would go.
    pub(super) onto: Option<SideLanding>,
    /// How wide the name on the toolbar is.
    width: f32,
}

/// Something chosen in a menu about them.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum GroupAction {
    /// Its tabs come to the front; `None` for the window's own.
    Show(Option<GroupId>),
    New,
    /// A new one with the window's own pages.
    NewWithTabs,
    Rename(GroupId),
    Delete(GroupId),
    CopyLinks(Option<GroupId>),
    Overview(Option<GroupId>),
    /// Shows its tabs in the sidebar, or hides them.
    Lines(Option<GroupId>),
    /// The tab goes to a group, or to a new one, the window going with it.
    Move(u64, Option<GroupId>),
    MoveToNew(u64),
}

/// What a tab's menu says of the groups: each one's name, and whether the tab is in it.
#[derive(Clone, Debug, Default)]
pub(super) struct Places(Vec<(Option<GroupId>, String, bool)>);

impl Places {
    pub(super) fn add_to(&self, b: &mut Builder, t: &SonariStrings, tab: u64) {
        if self.0.is_empty() {
            return;
        }
        b.submenu(t.group_move_tab, WebIcon::Open, |b| {
            b.item(t.group_new, WebIcon::Duplicate, None, Action::Groups(GroupAction::MoveToNew(tab))).separator();
            for (group, name, here) in &self.0 {
                b.item_with(name, GlassMenuIcon::None, None, Action::Groups(GroupAction::Move(tab, *group)), *here, !*here);
            }
        });
    }
}

/// Whether to delete a group with pages in it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct GroupAsk {
    pub id: GroupId,
    pub name: String,
    /// What its page in front is called, and how many others there are.
    pub first: String,
    pub others: usize,
}

impl GroupAsk {
    /// Its title, its message and its main button.
    pub(super) fn words(&self, t: &SonariStrings) -> (String, String, &'static str) {
        let first = &self.first;
        let message = match self.others {
            0 => fill(t.group_delete_one, &[first]),
            1 => fill(t.group_delete_two, &[first]),
            n => fill(t.group_delete_more, &[first, &n]),
        };
        (fill(t.group_delete_title, &[&self.name]), message, t.menu_delete)
    }
}

/// The links of a set of tabs as Safari copies them: its name when it has one, then each page's
/// title and address.
fn links_text<'a>(name: Option<&str>, pages: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    let mut out = name.map(|name| format!("{name}\n\n")).unwrap_or_default();
    for (title, url) in pages {
        let title = if title.trim().is_empty() { display_address(url) } else { title.to_string() };
        out.push_str(&format!("{title}\n{url}\n\n"));
    }
    out
}

/// The pages of `tabs`, which are what a new group takes and what links there are to copy.
fn pages(tabs: &[Tab]) -> impl Iterator<Item = &Tab> {
    tabs.iter().filter(|t| !is_start(&t.url))
}

// The list and the windows.
impl SonariApp {
    /// The groups it has the tabs of, in front or behind.
    fn groups_held(&self) -> Vec<GroupId> {
        self.tabs.group().into_iter().chain(self.tabs.behind().iter().filter_map(|s| s.group())).collect()
    }

    fn tell_groups(&mut self, window: HWND) {
        let store = &Rc::clone(&self.group_list);
        let me = window.0 as isize;
        let news = self.tabs.tell(&mut store.list.borrow_mut(), |group| store.speaker(group).is_none_or(|w| w == me));
        let Some(most) = news.iter().map(|(_, told)| *told).max() else {
            return;
        };
        let follows = self.groups.heard == store.version.get();
        store.version.set(store.version.get() + 1);
        store.changed(most);
        if follows {
            self.groups.heard = store.version.get();
        }
    }

    /// What it did last goes to the list, before it closes.
    pub(super) fn tell_last(&mut self, window: HWND) {
        let list = Rc::clone(&self.group_list);
        if self.groups.heard == list.version.get() {
            self.tell_groups(window);
        }
        list.save();
    }

    /// Follows the list: what other windows did to its groups, and which there are.
    fn hear_groups(&mut self, window: &mut MakoAppWindow) {
        let store = &Rc::clone(&self.group_list);
        if self.groups.heard == store.version.get() || self.closing {
            return;
        }
        self.groups.heard = store.version.get();
        if self.private {
            return;
        }
        let list = store.list.borrow().clone();
        let front = self.tabs.active_id();
        let mut moved = false;
        for id in self.groups_held() {
            let Some(group) = list.get(id) else {
                self.lose_group(id);
                moved = true;
                continue;
            };
            let heard = self.tabs.hear(group);
            moved |= heard.changed;
            for id in heard.closed {
                self.forget_tab(id);
            }
            for id in heard.opened {
                self.sleeps(id);
            }
            for id in heard.moved_on {
                self.follow_page(id);
            }
        }
        self.groups.open.retain(|set| set.is_none_or(|id| list.get(id).is_some()));
        if self.groups.naming.as_ref().is_some_and(|(id, _)| list.get(*id).is_none()) {
            self.groups.naming = None;
        }
        if moved {
            self.drag = None;
            self.hovered = None;
            self.pressed = None;
            self.animate_next = true;
        }
        self.relayout();
        self.sync_title(window);
        if self.tabs.active_id() != front {
            self.show_active(window);
        }
        self.paint(window);
    }

    /// Another window's page went on to where the tab `id` is now. One that is not in front here
    /// goes there once it is looked at: loading it now could play its sound twice.
    fn follow_page(&mut self, id: u64) {
        let Some(url) = self.tabs.get(id).map(|t| t.url.clone()) else {
            return;
        };
        if is_own_page(&url) {
            self.name_own_page(id, None);
        } else if self.web.has_page(id) && (self.tabs.active_id() == Some(id) || self.library.downloads.any_active()) {
            // A download goes with the page it came from.
            self.web.navigate(id, &url);
        } else {
            self.web.close(id);
            self.asleep.insert(id);
        }
    }

    /// Group `id` is no more: its tabs go, and the window's own come back when they were in front.
    fn lose_group(&mut self, id: GroupId) {
        if self.tabs.group() == Some(id) {
            self.tabs.switch(None);
            self.refill(None);
            self.rest_on_set();
        }
        for tab in self.tabs.drop_set(Some(id)) {
            self.forget_tab(tab);
        }
        self.tabs.forget_group(id);
        self.groups.open.remove(&Some(id));
    }

    /// All that is known of tab `id` but the tab itself goes, its page with it.
    pub(super) fn forget_tab(&mut self, id: u64) {
        self.web.close(id);
        self.rest.forget(id);
        self.asleep.remove(&id);
        self.forms_tab_closed(id);
        if self.find.as_ref().is_some_and(|b| b.tab == id) {
            self.find = None;
            self.find_focused = false;
            self.list_dirty = true;
        }
        // A confirmation for an extension goes with its tab.
        if self.sheets.iter().any(|s| s.ask.tab == id && s.ask.kind == AskKind::Install) {
            self.finish_install(false);
        }
        self.forget_sheets(id);
        self.errors.remove(&id);
        self.copies_shown.remove(&id);
        self.privacy.forget_tab(id);
        self.reader.forget_tab(id);
        self.translation.forget_tab(id);
        self.icons.remove(&id);
        self.previews.remove(&id);
    }

    /// Tab `id` was just made with no page: it loads when it is first looked at.
    pub(super) fn sleeps(&mut self, id: u64) {
        let Some(url) = self.tabs.get(id).map(|t| t.url.clone()) else {
            return;
        };
        self.name_own_page(id, None);
        if is_own_page(&url) {
            return;
        }
        self.asleep.insert(id);
        // The name it had when it was last seen, until the page says its own.
        if let Some(tab) = self.tabs.get_mut(id).filter(|tab| tab.title.is_empty())
            && let Some(title) = self.library.title_of(&url)
        {
            tab.title = title.to_string();
        }
        // Its site's own icon, kept from a visit, until the page gives its own.
        if let Some(site) = site_key(&url)
            && let Some(icon) = self.site_icons.get(&site).cloned().or_else(|| self.favicons.load(&site))
        {
            self.icons.insert(id, icon);
        }
    }

    /// Takes in the tabs of group `id`, behind, when they are not here yet. False when there is no
    /// such group.
    pub(super) fn hold_group(&mut self, id: GroupId) -> bool {
        if self.tabs.holds(Some(id)) {
            return true;
        }
        let list = Rc::clone(&self.group_list);
        let Some(group) = list.list.borrow().get(id).cloned() else {
            return false;
        };
        for tab in self.tabs.load(&group) {
            self.sleeps(tab);
        }
        list.wake();
        true
    }

    /// A set of tabs is never left with none to look at: a Start Page goes in.
    fn keep_filled(&mut self, set: Option<GroupId>) -> Option<u64> {
        let (tabs, _) = self.tabs.set(set)?;
        if tabs.iter().any(|t| !t.pinned) {
            return None;
        }
        let start = self.tabs.open_in(set, START_URL)?;
        self.name_own_page(start, None);
        Some(start)
    }

    /// The same, with the Start Page coming to the front of the set when it was made.
    pub(super) fn refill(&mut self, set: Option<GroupId>) -> bool {
        let Some(start) = self.keep_filled(set) else {
            return false;
        };
        self.tabs.within(set, |tabs| tabs.index_of(start).map(|n| tabs.select(n)));
        true
    }

    pub(super) fn group_name(&self, id: GroupId) -> String {
        self.group_list.list.borrow().get(id).map(|g| g.name.clone()).unwrap_or_default()
    }

    /// Every group: its number and name, in the sidebar's order. A private window has none.
    pub(super) fn all_groups(&self) -> Vec<(GroupId, String)> {
        if self.private {
            return Vec::new();
        }
        self.group_list.list.borrow().all().iter().map(|g| (g.id, g.name.clone())).collect()
    }

    /// What the window's own tabs are called: how many there are, as Safari says it.
    pub(super) fn own_label(&self) -> String {
        let t = self.strings();
        let own = self.tabs.own();
        if self.private {
            t.private_browsing.to_string()
        } else if own.len() == 1 && is_start(&own[0].url) {
            t.page_start.to_string()
        } else {
            counted(own.len(), t.tab_count_one, t.tab_count)
        }
    }
}

// The toolbar.
impl SonariApp {
    /// What the toolbar has beside the sidebar's icon.
    pub(super) fn beside(&self) -> Beside {
        if self.private {
            Beside::Word(self.groups.width)
        } else if self.profile_shown_on_bar().is_some() {
            Beside::Profile(self.groups.width)
        } else if self.tabs.group().is_some() {
            Beside::Named(self.groups.width)
        } else {
            Beside::Arrow
        }
    }

    /// The name of the group in front, else of the profile when there are several, or what a private
    /// window is called.
    pub(super) fn start_name(&self) -> String {
        match self.tabs.group() {
            _ if self.private => self.strings().private_word.to_string(),
            Some(id) => self.group_name(id),
            None => self.profile_told().unwrap_or_default(),
        }
    }

    pub(super) fn measure_start_name(&mut self) {
        let name = self.start_name();
        let strong = self.private || self.profile_shown_on_bar().is_some();
        let face = if strong { FontFace::Semibold } else { FontFace::Regular };
        let size = (Typography::BODY * self.scale).round();
        self.groups.width = if name.is_empty() { 0.0 } else { self.scene.text.measure_width(&name, face, size).ceil() };
    }

    /// Opens the menu of the arrow, or of "Add Tab Group".
    pub(super) fn open_groups_menu(&mut self, hit: Hit) {
        let Some(well) = self.layout.start.well(hit, self.scale) else {
            return;
        };
        let builder = match hit {
            Hit::AddGroup => self.add_group_menu(),
            _ => self.groups_menu(),
        };
        self.groups.menu = Some(hit);
        self.menu_below(well, builder);
        self.mark_chrome();
    }

    fn groups_menu(&self) -> Builder {
        let t = self.strings();
        let front = self.tabs.group();
        let mut b = Builder::default();
        let show = |set| Action::Groups(GroupAction::Show(set));
        self.profile_head(&mut b);
        b.item_with(&self.own_label(), GlassMenuIcon::None, None, show(None), front.is_none(), true);
        for (id, name) in self.all_groups() {
            b.item_with(&name, GlassMenuIcon::None, None, show(Some(id)), front == Some(id), true);
        }
        b.separator().item(t.group_new_empty, WebIcon::Duplicate, Some(KEY_NEW), Action::Groups(GroupAction::New));
        self.add_with_tabs(&mut b);
        self.profile_foot(&mut b);
        b
    }

    fn add_group_menu(&self) -> Builder {
        let mut b = Builder::default();
        b.item(self.strings().group_new_empty, WebIcon::Duplicate, Some(KEY_NEW), Action::Groups(GroupAction::New));
        self.add_with_tabs(&mut b);
        b
    }

    /// "New Tab Group with 3 Tabs": only of the window's own tabs, while they are in front.
    fn add_with_tabs(&self, b: &mut Builder) {
        let t = self.strings();
        let count = pages(self.tabs.own()).filter(|tab| !tab.pinned).count();
        if count == 0 || self.tabs.group().is_some() || self.private {
            return;
        }
        let label = if count == 1 { t.group_new_with_tab.to_string() } else { fill(t.group_new_with_tabs, &[&count]) };
        b.item(&label, WebIcon::Duplicate, None, Action::Groups(GroupAction::NewWithTabs));
    }

    /// The menu of a set's line: of a group, or of the window's own tabs.
    pub(super) fn set_menu(&self, set: Option<GroupId>) -> Builder {
        let t = self.strings();
        let mut b = Builder::default();
        let links = self.links_of(set).len();
        let label = if links == 1 { t.menu_copy_link } else { t.group_copy_links };
        b.item_with(label, WebIcon::Link, None, Action::Groups(GroupAction::CopyLinks(set)), false, links > 0).separator();
        match set {
            Some(id) => {
                b.item(t.group_rename, WebIcon::Pencil, None, Action::Groups(GroupAction::Rename(id)))
                    .item(t.menu_delete, WebIcon::Trash, None, Action::Groups(GroupAction::Delete(id)));
            }
            None => self.add_with_tabs(&mut b),
        }
        let front = self.tabs.group() == set;
        let overview = if front && self.overview { t.group_hide_overview } else { t.group_show_overview };
        let lines = if self.groups.open.contains(&set) { t.group_hide_tabs } else { t.group_show_tabs };
        b.separator()
            .item(overview, WebIcon::Overview, None, Action::Groups(GroupAction::Overview(set)))
            .item(lines, WebIcon::Lines, None, Action::Groups(GroupAction::Lines(set)));
        b
    }

    /// Where the menu of tab `id` offers to move it: nowhere from a private window, or pinned.
    pub(super) fn places_for(&self, id: u64) -> Places {
        let Some(set) = self.tabs.group_of(id).filter(|_| !self.private && self.tabs.get(id).is_some_and(|t| !t.pinned)) else {
            return Places::default();
        };
        let mut out = vec![(None, self.own_label(), set.is_none())];
        out.extend(self.all_groups().into_iter().map(|(id, name)| (Some(id), name, set == Some(id))));
        Places(out)
    }

    /// Titles and addresses of the pages of `set`.
    fn links_of(&self, set: Option<GroupId>) -> Vec<(String, String)> {
        if let Some((tabs, _)) = self.tabs.set(set) {
            return pages(tabs).map(|t| (t.title.clone(), t.url.clone())).collect();
        }
        let list = self.group_list.list.borrow();
        let group = set.and_then(|id| list.get(id));
        group.map(|g| g.pages().map(|t| (t.title.clone(), t.url.clone())).collect()).unwrap_or_default()
    }
}

/// The keys the menus show.
const KEY_NEW: &str = "Alt+Shift+N";

// What is done to them.
impl SonariApp {
    pub(super) fn group_act(&mut self, window: &mut MakoAppWindow, action: GroupAction) {
        match action {
            GroupAction::Show(set) => self.show_set(window, set, true),
            GroupAction::New => self.new_group(window, &[]),
            GroupAction::NewWithTabs => {
                let own: Vec<u64> = pages(self.tabs.own()).filter(|t| !t.pinned).map(|t| t.id).collect();
                self.new_group(window, &own);
            }
            GroupAction::Rename(id) => self.begin_naming(window, id),
            GroupAction::Delete(id) => self.ask_delete_group(window, id),
            GroupAction::CopyLinks(set) => {
                let name = set.map(|id| self.group_name(id));
                let links = self.links_of(set);
                SystemClipboard.set_text(&links_text(name.as_deref(), links.iter().map(|(t, u)| (t.as_str(), u.as_str()))));
            }
            GroupAction::Overview(set) => {
                let hides = self.overview && self.tabs.group() == set;
                self.show_set(window, set, false);
                if self.overview == hides {
                    self.toggle_overview(window);
                }
            }
            GroupAction::Lines(set) => self.toggle_lines(set),
            GroupAction::Move(tab, set) => {
                self.move_tab_to(window, tab, set, None);
            }
            GroupAction::MoveToNew(tab) => self.new_group(window, &[tab]),
        }
    }

    /// The tabs of `set` come to the front, as they were left: their pages did not go. The keyboard
    /// goes to the page when `to_page`, else it stays where it is.
    pub(super) fn show_set(&mut self, window: &mut MakoAppWindow, set: Option<GroupId>, to_page: bool) {
        if self.private || set.is_some_and(|id| !self.hold_group(id)) {
            return;
        }
        let anew = self.tabs.group() != set;
        if anew {
            // What is being dragged is of the tabs that go.
            self.hold_nothing(window);
            self.close_card();
            self.tabs.switch(set);
            self.refill(set);
            self.groups.open.insert(set);
            self.hovered = None;
            self.pressed = None;
        }
        self.rest_on_set();
        if !anew {
            self.damage.mark(Damage::Full);
            return;
        }
        self.relayout();
        self.show_active(window);
        // The overview stays, with the tabs of the other set.
        if self.overview {
            self.overview_scroll = 0.0;
            self.picture_overview();
        } else if to_page {
            self.after_switch(window);
        }
        // Not now: writing would hold the frame that shows the other tabs.
        if self.groups.turned.is_none() {
            self.groups.turned = Some(Instant::now());
            wake_in(WRITE_EVERY, window.wake_handle());
        }
        self.group_list.wake();
    }

    /// Woken: the set in front is written, once it was there for a while.
    pub(super) fn write_turned(&mut self, window: &MakoAppWindow) {
        if self.groups.turned.is_some_and(|at| at.elapsed() >= WRITE_EVERY) {
            self.groups.turned = None;
            self.persist(window);
        }
    }

    /// The line of the set in front is the one lit, until one of its tabs is chosen.
    pub(super) fn rest_on_set(&mut self) {
        self.groups.on_set = self.tabs.active().map(|t| (t.id, t.url.clone()));
    }

    /// Tab `id` comes to the front, with the tabs of its set.
    pub(super) fn bring_tab(&mut self, window: &mut MakoAppWindow, id: u64, to_page: bool) {
        let Some(set) = self.tabs.group_of(id) else {
            return;
        };
        if set != self.tabs.group() {
            // Selected behind first: only its page comes, not the one last in front there.
            self.tabs.within(set, |tabs| tabs.index_of(id).map(|n| tabs.select(n)));
            self.show_set(window, set, to_page);
        } else {
            self.close_card();
            let to = self.tabs.index_of(id).unwrap_or_default();
            let anew = self.tabs.select(to);
            if anew || self.overview {
                self.overview = false;
                self.relayout();
                self.show_active(window);
            }
            if to_page {
                self.after_switch(window);
            }
        }
        self.groups.on_set = None;
        self.damage.mark(Damage::Full);
    }

    /// Makes a group with `tabs`, or with a Start Page, before the others. The window goes to it,
    /// and the sidebar opens to ask for its name.
    pub(super) fn new_group(&mut self, window: &mut MakoAppWindow, tabs: &[u64]) {
        if self.private {
            return;
        }
        self.end_naming(true);
        let word = self.strings().group_untitled;
        let list = Rc::clone(&self.group_list);
        let id = list.change(|list| {
            let name = list.untitled(word);
            list.create(name)
        });
        self.hold_group(id);
        let left = tabs.first().and_then(|&tab| self.tabs.group_of(tab)).unwrap_or(self.tabs.group());
        // The one that was in front stays so among them.
        let front = self.tabs.set(left).and_then(|(all, n)| all.get(n)).map(|t| t.id);
        for &tab in tabs {
            self.tabs.move_to_group(tab, Some(id));
        }
        self.refill(left);
        self.tabs.within(Some(id), |tabs| front.and_then(|f| tabs.index_of(f)).map(|n| tabs.select(n)));
        self.overview = false;
        self.show_set(window, Some(id), false);
        self.begin_naming(window, id);
    }

    /// The pages another browser had open become a group called after it, to load as they are looked
    /// at. Bringing them again adds those that are new to it.
    pub(super) fn bring_open_tabs(&mut self, browser: &str, tabs: Vec<OpenTab>) -> GroupId {
        let list = Rc::clone(&self.group_list);
        list.change(|list| list.take_in(browser, tabs))
    }

    /// The name of group `id` becomes a field on its line of the sidebar, all of it chosen.
    pub(super) fn begin_naming(&mut self, window: &mut MakoAppWindow, id: GroupId) {
        self.end_naming(true);
        if self.private {
            return;
        }
        if self.overview {
            self.toggle_overview(window);
        }
        if !self.prefs.settings.sidebar {
            self.turn_sidebar(window, None);
        }
        let mut field = TextField::new(&self.group_name(id), NAME_MOST);
        field.select_all();
        self.groups.naming = Some((id, field));
        self.reveal_line(SideRow::Set(Some(id)));
        self.side_takes_keyboard(window);
        self.damage.mark(Damage::Full);
    }

    /// The name written is the group's when `keep`; else the group keeps the one it had.
    pub(super) fn end_naming(&mut self, keep: bool) {
        let Some((id, field)) = self.groups.naming.take() else {
            return;
        };
        self.damage.mark(Damage::Full);
        if keep && field.text() != self.group_name(id) {
            let list = Rc::clone(&self.group_list);
            list.change(|list| list.rename(id, field.text()));
        }
    }

    /// Deletes group `id`, asking first when it has pages.
    pub(super) fn ask_delete_group(&mut self, window: &mut MakoAppWindow, id: GroupId) {
        let links = self.links_of(Some(id));
        if links.is_empty() {
            return self.delete_group(window, id);
        }
        let Some(tab) = self.tabs.active_id() else {
            return;
        };
        // Said of the one in front there, when it is a page.
        let front = self.tabs.set(Some(id)).and_then(|(tabs, n)| tabs.get(n)).filter(|t| !is_start(&t.url)).map(|t| (t.title.clone(), t.url.clone()));
        let (title, url) = front.unwrap_or_else(|| links[0].clone());
        let first = if title.trim().is_empty() { display_address(&url) } else { title };
        let ask = GroupAsk { id, name: self.group_name(id), first, others: links.len() - 1 };
        self.sheets.retain(|s| !matches!(s.ask.kind, AskKind::Group(_)));
        self.overview = false;
        self.sync_front();
        self.ask(window, Ask { request: 0, tab, url: String::new(), origin: String::new(), kind: AskKind::Group(ask), message: String::new() });
    }

    pub(super) fn group_answered(&mut self, window: &mut MakoAppWindow, asked: &GroupAsk, answer: &Answer) {
        if *answer == Answer::Allow {
            self.delete_group(window, asked.id);
        }
    }

    fn delete_group(&mut self, window: &mut MakoAppWindow, id: GroupId) {
        let list = Rc::clone(&self.group_list);
        // What this window did last to the others is not lost by following the list now.
        self.hear_groups(window);
        self.tell_groups(window.hwnd());
        list.change(|list| list.remove(id));
        self.hear_groups(window);
        self.persist(window);
    }

    /// Tab `id` goes to the tabs of `set`: to the end, or before the `at`th. The window stays where
    /// it is, and nothing loads. False when it cannot.
    pub(super) fn move_tab_to(&mut self, window: &mut MakoAppWindow, id: u64, set: Option<GroupId>, at: Option<usize>) -> bool {
        if set.is_some_and(|group| !self.hold_group(group)) {
            return false;
        }
        let from = self.tabs.group_of(id);
        let front = self.tabs.active_id();
        let shown = from.and_then(|from| self.tabs.set(from)).is_some_and(|(tabs, n)| tabs.get(n).is_some_and(|t| t.id == id));
        if from == Some(set) {
            let moved = self.tabs.within(set, |tabs| {
                let (now, at) = (tabs.index_of(id)?, at?);
                Some(tabs.move_tab(now, if at > now { at - 1 } else { at }))
            });
            if moved.flatten() != Some(true) {
                return false;
            }
        } else {
            let Some(from) = from.filter(|_| self.tabs.move_to_group(id, set)) else {
                return false;
            };
            if let Some(at) = at {
                self.tabs.within(set, |tabs| tabs.index_of(id).map(|now| tabs.move_tab(now, at.min(now))));
            }
            if shown {
                self.refill(from);
            } else {
                self.keep_filled(from);
            }
            self.groups.open.insert(set);
        }
        self.hovered = None;
        self.pressed = None;
        self.animate_next = true;
        self.relayout();
        if self.tabs.active_id() != front {
            self.show_active(window);
        }
        self.persist(window);
        self.group_list.wake();
        true
    }

    /// Opens a tab on `url` in `set`, behind, its page to load when it is looked at.
    pub(super) fn open_in_set(&mut self, set: Option<GroupId>, at: Option<usize>, url: &str) -> Option<u64> {
        if set.is_some_and(|group| !self.hold_group(group)) {
            return None;
        }
        let id = self.tabs.open_in(set, url)?;
        if let Some(at) = at {
            self.tabs.within(set, |tabs| tabs.index_of(id).map(|now| tabs.move_tab(now, at.min(now))));
        }
        self.sleeps(id);
        self.group_list.wake();
        Some(id)
    }

    /// The tab closed last comes back where it was, its group coming to the front with it; or the
    /// window, when that closed after it.
    pub(super) fn reopen_tab(&mut self, window: &mut MakoAppWindow) {
        while let Some(last) = self.reopens() {
            if last == Reopens::Window {
                self.reopen_window(window);
                return;
            }
            let Some(closed) = self.tabs.take_closed_tab() else {
                return;
            };
            if closed.group.is_some_and(|id| !self.hold_group(id)) {
                continue;
            }
            self.overview = false;
            if closed.group != self.tabs.group() {
                self.show_set(window, closed.group, false);
            }
            let id = self.open_tab(window, &closed.url, true);
            if let Some(now) = self.tabs.index_of(id)
                && self.tabs.move_tab(now, closed.at.min(self.tabs.len().saturating_sub(1)))
            {
                self.animate_next = true;
                self.relayout();
            }
            self.focus_page(window);
            return;
        }
    }

    /// Group `id` goes before the `before`th of them, or after the last.
    pub(super) fn move_group(&mut self, id: GroupId, before: usize) {
        let list = Rc::clone(&self.group_list);
        list.change(|list| list.move_before(id, before));
    }

    /// The set after the one in front, or before it.
    pub(super) fn step_group(&mut self, window: &mut MakoAppWindow, step: isize) {
        if self.private {
            return;
        }
        let next = self.group_list.list.borrow().step(self.tabs.group(), step);
        if next != self.tabs.group() {
            self.show_set(window, next, true);
        }
    }

    /// Closing tab `id` would leave its set with none. Returns true when that was all there was to
    /// do: else a Start Page takes its place, and it closes as any other.
    pub(super) fn last_of_its_set(&mut self, window: &mut MakoAppWindow, id: u64) -> bool {
        let Some(set) = self.tabs.group_of(id) else {
            return false;
        };
        let front = set == self.tabs.group();
        let Some((tabs, _)) = self.tabs.set(set).filter(|(tabs, _)| tabs.len() == 1) else {
            return false;
        };
        if is_start(&tabs[0].url) {
            // Nothing is left to close but the window, the group staying as it is.
            if front && set.is_some() {
                self.leave(window);
            }
            return !front || set.is_some();
        }
        // The window's own last tab takes the window with it, as ever.
        if !front || set.is_some() {
            self.tabs.open_in(set, START_URL);
        }
        false
    }

    /// Whether closing tab `id` closes the window too.
    pub(super) fn takes_window(&self, id: u64) -> bool {
        let last = self.tabs.len() == 1 && self.tabs.index_of(id).is_some();
        last && self.tabs.get(id).is_some_and(|t| self.tabs.group().is_none() || is_start(&t.url))
    }

    /// Whether tab `id` waits behind, in a set that is not in front.
    pub(super) fn is_behind(&self, id: u64) -> bool {
        self.tabs.group_of(id).is_some_and(|set| set != self.tabs.group())
    }

    /// Closes tabs that wait behind.
    pub(super) fn close_behind(&mut self, ids: Vec<u64>) {
        for id in ids {
            self.forget_tab(id);
            self.tabs.close(id);
        }
        self.group_list.wake();
    }

    /// The other tabs of tab `id`'s set that a menu can close: all of them, and those after it.
    pub(super) fn set_mates(&self, id: u64) -> (Vec<u64>, Vec<u64>) {
        let Some((tabs, _)) = self.tabs.group_of(id).and_then(|set| self.tabs.set(set)) else {
            return (Vec::new(), Vec::new());
        };
        let at = tabs.iter().position(|t| t.id == id).unwrap_or(tabs.len());
        let loose = |from: usize| tabs.iter().skip(from).filter(|t| t.id != id && !t.pinned).map(|t| t.id).collect();
        (loose(0), loose(at + 1))
    }

    /// The group in front when Sonari last closed comes back with the window's own tabs.
    pub(super) fn restore_group(&mut self) {
        if let Some(id) = self.prefs.session_group
            && self.hold_group(id)
        {
            self.tabs.switch(Some(id));
            self.refill(Some(id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;

    #[test]
    fn links_are_copied_with_their_groups_name_as_safari_copies_them() {
        let one = [("Example Domain", "https://example.org/")];
        // Its very bytes, read from the Mac's clipboard.
        assert_eq!(links_text(Some("Sem Título"), one.into_iter()), "Sem Título\n\nExample Domain\nhttps://example.org/\n\n");
        let two = [("A", "https://a.com/"), ("", "https://b.com/x")];
        let text = links_text(None, two.into_iter());
        assert!(text.starts_with("A\nhttps://a.com/\n\n") && text.ends_with("\nhttps://b.com/x\n\n"));
        assert_eq!(text.lines().filter(|l| l.is_empty()).count(), 2, "one with no title goes by its address");
    }

    #[test]
    fn the_question_counts_the_other_tabs_in_every_language() {
        for lang in Language::ALL {
            let t = sonari_strings_in(lang);
            let words = |others| GroupAsk { id: 1, name: "Work".into(), first: "Mail".into(), others }.words(t);
            for n in 0..4 {
                let (title, message, button) = words(n);
                assert!(title.contains("Work") && message.contains("Mail") && !button.is_empty(), "{message}");
                assert!(!message.contains('{') && message.contains('3') == (n == 3), "{message}");
            }
            assert!(words(0).1 != words(1).1 && words(1).1 != words(2).1);
        }
    }

    #[test]
    fn one_window_speaks_for_a_group_the_one_in_use_when_it_has_it() {
        let store = Store::default();
        *store.held.borrow_mut() = vec![(10, 1), (20, 1), (20, 2)];
        assert_eq!(store.speaker(1), Some(10), "nobody used one yet: the first");
        store.in_use.set(Some(20));
        assert_eq!((store.speaker(1), store.speaker(2)), (Some(20), Some(20)));
        store.in_use.set(Some(10));
        assert_eq!((store.speaker(1), store.speaker(2)), (Some(10), Some(20)));
        assert_eq!(store.speaker(3), None);
    }

    #[test]
    fn tabs_are_written_at_once_and_addresses_and_titles_in_their_time() {
        let store = Store::default();
        let just_now = Some(Duration::from_millis(400));
        assert_eq!(store.save_in(just_now), None, "nothing to write");
        store.changed(Told::Looks);
        assert!(store.save_in(just_now).unwrap() > WRITE_EVERY);
        store.changed(Told::Went);
        assert_eq!(store.save_in(just_now), Some(Duration::from_millis(600)));
        assert_eq!(store.save_in(Some(WRITE_EVERY)), Some(Duration::ZERO));
        store.changed(Told::Tabs);
        store.changed(Told::Looks);
        assert_eq!(store.save_in(just_now), Some(Duration::ZERO), "the most of them counts");
    }

    #[test]
    fn a_key_with_alt_is_a_command_from_sonaris_own_surface_too() {
        let alt = |shift: bool| WinModifiers { alt: true, shift, ..WinModifiers::default() };
        let n = usize::from(b'N');
        assert_eq!(alt_key(WM_SYSKEYDOWN, n, 0, alt(true)), Some(Some(n as u16)));
        // The letter goes no further; F4 and a menu's letter are Windows' own.
        assert_eq!(alt_key(WM_SYSCHAR, n, 0x31 << 16, alt(true)), Some(None));
        assert_eq!(alt_key(WM_SYSKEYDOWN, n, 0, alt(false)), None);
        assert_eq!(alt_key(WM_SYSKEYDOWN, 0x73, 0, alt(false)), None);
        // The arrows come as they always did.
        assert_eq!(alt_key(WM_SYSKEYDOWN, usize::from(vk::LEFT), 0, alt(false)), None);
    }

    #[test]
    fn a_change_of_the_list_is_news_and_a_store_with_no_file_writes_none() {
        let store = Store::default();
        let id = store.change(|list| list.create("Work".into()));
        assert!(store.version.get() == 1 && store.due.get());
        store.save();
        assert!(store.unsaved.get().is_none() && store.written.get().is_some());
        assert!(any());
        store.change(|list| list.remove(id));
        assert!(!any());
    }
}
