//! Sites as apps, at work: which there are, for every window, and the window of one of them. It is a
//! window of Sonari's like any other, on the same engine, with one page in it and a slim bar over it
//! (`app_bar`); what Windows knows of it is in `app_identity`, and what it is made of in
//! `shell_core::sonari::web_apps`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use shell_core::IconBitmap;
use shell_core::sonari::update::ReopenApp;
use shell_core::sonari::web_apps::{self, Badge, NewWindow, WebApp, WebApps, count_in_title, new_window, without_count};
use windows::Win32::UI::WindowsAndMessaging::{HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SetWindowPos, ShowWindow};

use super::app_identity::{self, Worn};
use super::app_keys::Keys;
use super::app_notices::Said;
use super::menus::{self, PageNow};
use super::together::{self, AppAsked, Errand, Opening, Order};
use super::{Command, Damage, media_menu, SonariApp, write_atomically};
use crate::app_window::MakoAppWindow;

pub(super) const FILE: &str = "sonari-apps.json";

/// The apps there are, which are every window's.
#[derive(Default)]
pub(super) struct Store {
    path: RefCell<Option<PathBuf>>,
    apps: RefCell<WebApps>,
    keys: RefCell<Keys>,
}

fn read_apps(path: &Path) -> WebApps {
    super::UNREAD.with_borrow_mut(|unread| unread.remove(path));
    super::read_or_keep(path, WebApps::from_json).unwrap_or_default()
}

fn is_unread(path: &Path) -> bool {
    super::UNREAD.with_borrow(|unread| unread.contains(path))
}

impl Store {
    pub(super) fn load(&self, path: PathBuf) {
        *self.apps.borrow_mut() = read_apps(&path);
        *self.path.borrow_mut() = Some(path);
    }

    fn change<T>(&self, change: impl FnOnce(&mut WebApps) -> T) -> T {
        let path = self.path.borrow().clone();
        if let Some(path) = path.as_ref().filter(|path| is_unread(path)) {
            // Another program had it when it was read. It may be free by now.
            *self.apps.borrow_mut() = read_apps(path);
        }
        let before = self.apps.borrow().clone();
        let done = change(&mut self.apps.borrow_mut());
        let apps = self.apps.borrow();
        // Nothing is written over a list nobody has read.
        if let Some(path) = path.filter(|path| *apps != before && !is_unread(path))
            && let Some(json) = apps.to_json()
        {
            write_atomically(&path, &json);
        }
        done
    }

    pub(super) fn get(&self, id: &str) -> Option<WebApp> {
        self.apps.borrow().get(id).cloned()
    }

    pub(super) fn all(&self) -> Vec<WebApp> {
        self.apps.borrow().apps.clone()
    }

    /// The app a link to `url` opens in, among those signed in as `profile` when that is said.
    pub(super) fn for_link(&self, url: &str, profile: Option<&str>) -> Option<String> {
        self.apps.borrow().for_link(url, profile).map(|app| app.id.clone())
    }

    /// The apps made of the site of `url`.
    pub(super) fn of_page(&self, url: &str) -> Vec<WebApp> {
        self.apps.borrow().of_page(url).cloned().collect()
    }

    pub(super) fn free_name(&self, name: &str) -> String {
        self.apps.borrow().free_name(name)
    }

    /// Whether there is room for one more.
    pub(super) fn has_room(&self) -> bool {
        self.apps.borrow().apps.len() < web_apps::MOST
    }

    pub(super) fn add(&self, app: WebApp) -> Option<WebApp> {
        let id = self.change(|apps| apps.add(app))?;
        self.get(&id)
    }

    /// Does `edit` to app `id`. Whether it is another for it.
    pub(super) fn edit(&self, id: &str, edit: impl FnOnce(&mut WebApp)) -> bool {
        let Some(before) = self.get(id) else {
            return false;
        };
        let mut after = before.clone();
        edit(&mut after);
        if after == before {
            return false;
        }
        self.change(|apps| {
            if let Some(app) = apps.get_mut(id) {
                *app = after;
            }
        });
        true
    }

    /// Calls app `id` by `name`, or by one like it that no other has. The name it had.
    pub(super) fn rename(&self, id: &str, name: &str) -> Option<String> {
        let had = self.get(id)?.name;
        self.change(|apps| apps.rename(id, name))?;
        Some(had)
    }

    pub(super) fn remove(&self, id: &str) -> Option<WebApp> {
        self.change(|apps| apps.remove(id))
    }

    pub(super) fn profile_gone(&self, profile: &str) {
        self.change(|apps| apps.profile_gone(profile));
    }

    /// No new app has the id of one the engine still keeps something of, though no list has it.
    pub(super) fn skip_used(&self) {
        self.skip_used_in(&super::web::data_folder().join("EBWebView"));
    }

    fn skip_used_in(&self, folder: &Path) {
        let names = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned());
        let number = |name: String| name.strip_prefix("WV2Profile_mako-a")?.parse().ok();
        if let Some(used) = names.filter_map(number).max() {
            self.apps.borrow_mut().count_from(used);
        }
    }

    /// Deletes what the engine kept for apps that are no more, before it starts. The names of the
    /// profiles there were, which it is to be told of.
    pub(super) fn sweep(&self) -> Vec<String> {
        self.sweep_in(&super::web::data_folder().join("EBWebView"))
    }

    fn sweep_in(&self, folder: &Path) -> Vec<String> {
        let apps = self.apps.borrow();
        let gone = apps.gone.iter().filter(|id| web_apps::is_id(id) && apps.get(id).is_none());
        let there = |name: &String| folder.join(format!("WV2Profile_{name}"));
        let names: Vec<String> = gone.map(|id| web_apps::engine_name(id)).filter(|name| there(name).exists()).collect();
        for name in &names {
            let _ = std::fs::remove_dir_all(there(name));
        }
        names
    }

    /// Windows knows every app, wherever Sonari is now, and the keys that call them are held.
    pub(super) fn look_after(&self) {
        for app in self.all().iter().filter(|app| app_identity::is_astray(app)) {
            app_identity::register(app, None);
        }
        self.keys.borrow_mut().hold(self.apps.borrow().apps.iter().filter_map(|app| Some((app.id.clone(), app.keys?))));
    }

    /// No key calls an app while another is being chosen, until [`Self::look_after`].
    pub(super) fn let_keys_go(&self) {
        self.keys.borrow_mut().hold(std::iter::empty());
    }

    /// Whether another program has the keys of app `id`.
    pub(super) fn keys_are_taken(&self, id: &str) -> bool {
        self.keys.borrow().are_taken(id)
    }
}

/// Something done to an app, or with the page in front as one.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum AppAct {
    /// The page in front becomes one.
    Add,
    /// This app shows the page in front.
    Open(String),
    Home,
    /// One of the site's own shortcuts.
    At(String),
    InSonari,
    ToTab,
    OnTop(bool),
    GoesOn(bool),
    WithWindows(bool),
    HidesBar(bool),
    Options,
    Remove,
    /// Closes, whatever it does when its window is.
    Quit,
}

/// What the window of an app knows of it.
pub(super) struct Here {
    pub(super) app: WebApp,
    /// A window one of its pages opened, which goes as any other does.
    beside: bool,
    /// What it says to Windows that it is. Taken back before the window goes.
    worn: Option<Worn>,
    /// It runs with no window, until it is called.
    pub(super) unseen: bool,
    pub(super) icon: Option<IconBitmap>,
    /// What its page says is new, by its own word once it said it, else by its title.
    pub(super) badge: Badge,
    pub(super) said_badge: bool,
    pub(super) notices: Said,
    /// Where its menu opens, asked for with a right click.
    pub(super) menu_at: Option<(f32, f32)>,
}

impl Here {
    pub(super) fn new(window: &MakoAppWindow, app: WebApp, asked: &AppAsked, beside: bool) -> Box<Self> {
        let worn = Worn::new(window.hwnd(), &app);
        let icon = app_identity::read_icon(&app.id);
        let notices = Said::new(window.wake_handle());
        Box::new(Self { app, beside, worn: Some(worn), unseen: asked.unseen, icon, badge: Badge::None, said_badge: false, notices, menu_at: None })
    }

    /// Whether one of its pages opened the window.
    pub(super) fn is_beside(&self) -> bool {
        self.beside
    }
}

impl SonariApp {
    pub(super) fn is_app(&self) -> bool {
        self.web_app.is_some()
    }

    /// Whether this is app `id`'s own window, not one its page opened.
    pub(super) fn is_app_itself(&self, id: &str) -> bool {
        self.web_app.as_ref().is_some_and(|here| !here.beside && here.app.id == id)
    }

    fn own_app_window(&self) -> Option<&Here> {
        self.web_app.as_deref().filter(|here| !here.beside)
    }

    /// Sends the app to `url`, one of its pages.
    pub(super) fn app_goes_to(&mut self, window: &mut MakoAppWindow, url: &str) {
        let holds = self.web_app.as_ref().is_some_and(|here| here.app.holds(url));
        if let Some(id) = self.tabs.active_id().filter(|_| holds) {
            self.navigate(window, id, url);
        }
    }

    /// The app was called: it has its window again.
    pub(super) fn app_shown(&mut self, window: &mut MakoAppWindow) {
        if let Some(here) = self.web_app.as_mut() {
            here.unseen = false;
        }
        self.place_page();
        self.damage.mark(Damage::Full);
        if window.is_visible() {
            window.focus_and_restore();
        }
    }

    /// Called to close, an app that goes on only takes its window away. Whether that is so.
    pub(super) fn app_goes_on(&mut self, window: &mut MakoAppWindow) -> bool {
        let goes_on = self.only_hides();
        if goes_on {
            self.persist(window);
            if let Some(here) = self.web_app.as_mut() {
                here.unseen = true;
            }
            // SAFETY: Takes this thread's own window off the screen.
            let _ = unsafe { ShowWindow(window.hwnd(), SW_HIDE) };
            self.place_page();
        }
        goes_on
    }

    /// The app ends, also one that goes on when it is closed.
    fn quit_app(&mut self, window: &mut MakoAppWindow) {
        if !self.asks_for_files(window) {
            self.leaves_anyway = true;
            self.leave(window);
        }
    }

    /// Whether closing this window only takes it away.
    pub(super) fn only_hides(&self) -> bool {
        !self.leaves_anyway && self.own_app_window().is_some_and(|here| here.app.goes_on)
    }

    /// Whether the app has no window now.
    pub(super) fn is_unseen(&self) -> bool {
        self.web_app.as_ref().is_some_and(|here| here.unseen)
    }

    /// It is wherever it was put, over the others or not.
    pub(super) fn settle_app(&mut self, window: &MakoAppWindow) {
        let Some(here) = self.web_app.as_ref() else {
            return;
        };
        let after = if here.app.on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
        // SAFETY: Puts this thread's own window over the others or among them, where it is.
        let _ = unsafe { SetWindowPos(window.hwnd(), Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE) };
    }

    /// App `app` is as this says from now on.
    pub(super) fn app_changed(&mut self, window: &mut MakoAppWindow, app: &WebApp) {
        if self.is_settings() {
            self.apps_in_prefs_changed();
            self.paint(window);
            return;
        }
        let Some(here) = self.web_app.as_mut().filter(|here| here.app.id == app.id) else {
            return;
        };
        let before = std::mem::replace(&mut here.app, app.clone());
        here.icon = app_identity::read_icon(&app.id);
        if let Some(worn) = here.worn.as_mut() {
            worn.say(app);
        }
        if !app.counts {
            here.badge = Badge::None;
        }
        self.web.set_app(app);
        if before.goes_on && !app.goes_on && self.is_unseen() {
            // It ran only because it was to go on, and nothing on the screen would close it.
            self.quit_app(window);
            return;
        }
        if before.on_top != app.on_top {
            self.settle_app(window);
        }
        self.show_badge(window);
        self.animate_next = false;
        self.relayout();
        self.sync_title(window);
        self.damage.mark(Damage::Full);
        self.paint(window);
    }

    /// App `app` is no more: its windows close.
    pub(super) fn app_is_gone(&mut self, window: &mut MakoAppWindow, app: &WebApp) {
        if self.is_settings() {
            self.apps_in_prefs_changed();
            self.paint(window);
        } else if self.web_app.as_ref().is_some_and(|here| here.app.id == app.id) {
            // There is nowhere to write its place any more.
            self.leaves_anyway = true;
            self.leave(window);
        }
    }

    /// The app, to be opened again as it is.
    pub(super) fn app_as_it_is(&self, window: &MakoAppWindow) -> Option<ReopenApp> {
        self.keep_app_place(window);
        let here = self.own_app_window()?;
        let at = self.tabs.active().map(|tab| tab.url.clone()).filter(|url| here.app.holds(url));
        Some(ReopenApp { id: here.app.id.clone(), url: at.unwrap_or_default(), unseen: here.unseen })
    }

    /// The menu of the app in this window, the page being as `now` is.
    pub(super) fn app_menu(&self, now: &PageNow, film: Option<&media_menu::Subject>) -> Option<menus::Builder> {
        Some(menus::app_menu(self.strings(), &self.web_app.as_ref()?.app, now, film))
    }

    /// Does what was chosen of an app.
    pub(super) fn app_act(&mut self, window: &mut MakoAppWindow, act: AppAct) {
        let edit = |own: &Self, change: &dyn Fn(&mut WebApp)| {
            if let Some(here) = own.web_app.as_ref() {
                own.edit_app(&here.app.id, change);
            }
        };
        match act {
            AppAct::Add => self.ask_for_app(window),
            AppAct::Open(id) => {
                let url = self.tabs.active().map(|tab| tab.url.clone());
                self.open_web_app(&id, url);
            }
            AppAct::Home => drop(self.run_in_app(window, Command::Home)),
            AppAct::At(url) => self.app_goes_to(window, &url),
            AppAct::InSonari => {
                if let Some(url) = self.tabs.active().map(|tab| tab.url.clone()) {
                    self.show_in_sonari(&url);
                }
            }
            AppAct::ToTab => self.app_to_tab(window),
            AppAct::OnTop(on) => edit(self, &|app| app.on_top = on),
            AppAct::GoesOn(on) => edit(self, &|app| app.goes_on = on),
            AppAct::WithWindows(on) => edit(self, &|app| app.with_windows = on),
            AppAct::HidesBar(on) => edit(self, &|app| app.hides_bar = on),
            AppAct::Options => {
                if let Some(id) = self.web_app.as_ref().map(|here| here.app.id.clone()) {
                    self.open_app_settings(window, &id);
                }
            }
            AppAct::Quit => self.quit_app(window),
            AppAct::Remove => {
                if let Some(app) = self.web_app.as_ref().map(|here| here.app.clone()) {
                    self.ask_to_remove_app(window, &app);
                }
            }
        }
    }

    /// Does `change` to app `id`, which its window, the settings and Windows hear of.
    pub(super) fn edit_app(&self, id: &str, change: &dyn Fn(&mut WebApp)) {
        if self.shared.common.apps.edit(id, change) {
            self.shared.order(Order::AppChanged { id: id.to_string(), was: None });
        }
    }

    /// Its place on the screen, for the next time.
    pub(super) fn keep_app_place(&self, window: &MakoAppWindow) {
        let Some(here) = self.own_app_window() else {
            return;
        };
        let maximized = window.is_maximized() && self.full_screen.is_none();
        if let Some(r) = window.placed_rect().filter(|r| r.width >= super::APP_MIN.0 && r.height >= super::APP_MIN.1) {
            self.shared.common.apps.edit(&here.app.id, |app| {
                app.place = Some((r.x, r.y, r.width, r.height));
                app.maximized = maximized;
            });
        }
    }

    /// What the window of an app writes: its place, and the settings when they were changed in it.
    pub(super) fn persist_app(&mut self, window: &MakoAppWindow) {
        self.keep_app_place(window);
        if self.settings_known != self.prefs.settings {
            self.settings_known = self.prefs.settings.clone();
            // All but the settings is the other windows' to write.
            let raw = std::fs::read_to_string(&self.prefs_path).ok();
            let mut kept = raw.and_then(|raw| shell_core::sonari::SonariPreferences::from_json(&raw)).unwrap_or_else(|| self.prefs.clone());
            kept.settings = self.prefs.settings.clone();
            if let Some(json) = kept.to_json_pretty() {
                write_atomically(&self.prefs_path, &json);
            }
            self.shared.order(Order::Follow { from: window.hwnd(), settings: Box::new(kept.settings.clone()), pins: (kept.pinned.clone(), kept.other_pins.clone()) });
            self.prefs_seen = super::file_stamp(&self.prefs_path);
        }
        self.save_library();
    }

    /// The zoom of `url` here: the app's own in its window, else the site's.
    pub(super) fn zoom_of(&self, url: &str) -> f64 {
        self.web_app.as_ref().map_or_else(|| self.settings().zoom_for(url), |here| here.app.zoom)
    }

    /// Keeps the app's zoom. False in a window that is none's.
    pub(super) fn keep_app_zoom(&mut self, zoom: f64) -> bool {
        let Some(here) = self.web_app.as_mut() else {
            return false;
        };
        here.app.zoom = zoom;
        self.shared.common.apps.edit(&here.app.id, |app| app.zoom = zoom);
        true
    }

    /// What the window is called: its page's title, or the app's name while there is none; the site,
    /// while the page is another's.
    pub(super) fn app_title(&self) -> Option<String> {
        let here = self.web_app.as_ref()?;
        if let Some(site) = self.tabs.active().and_then(|tab| here.app.foreign_site(&tab.url)) {
            // On the way to sign in, or wherever a page sent it: it is not the app that speaks.
            return Some(site);
        }
        let title = self.tabs.active().map(|tab| without_count(&tab.title).trim()).unwrap_or_default();
        let bare = title.is_empty() || title.starts_with("http") || self.tabs.active().is_some_and(|tab| title == shell_core::sonari::display_address(&tab.url));
        Some(if bare { here.app.name.clone() } else { title.to_string() })
    }

    /// The page's title may say how much is new in it.
    pub(super) fn title_counts(&mut self, window: &MakoAppWindow, title: &str) {
        let Some(here) = self.web_app.as_mut().filter(|here| here.app.counts && !here.said_badge && !here.beside) else {
            return;
        };
        let badge = count_in_title(title);
        if here.badge != badge {
            here.badge = badge;
            self.show_badge(window);
        }
    }

    /// A page wants another window: an app's stay with it, or open in Sonari. The popup back when it
    /// is for this window to open as any other does.
    pub(super) fn app_popup(&mut self, window: &MakoAppWindow, popup: super::web::Popup, from: String) -> Option<(super::web::Popup, String)> {
        if let Some(here) = self.web_app.as_ref() {
            match new_window(&here.app, &popup.url, popup.size.is_some()) {
                NewWindow::WithApp => self.open_popup_window(window, popup, from),
                NewWindow::Sonari => {
                    let url = popup.url.clone();
                    popup.refuse();
                    self.show_in_sonari(&url);
                }
            }
            return None;
        }
        // A link that opens a window of its own, with no key that says where.
        let mods = crate::app_window::current_modifiers();
        let plain = popup.user && !popup.middle && popup.size.is_none() && !self.private && !(mods.ctrl || mods.shift || mods.alt);
        let app = plain.then(|| self.shared.common.apps.for_link(&popup.url, Some(&self.profile))).flatten();
        match app.filter(|id| self.shared.common.apps.get(id).is_some_and(|app| !app.holds(&from))) {
            Some(id) => {
                let url = popup.url.clone();
                popup.refuse();
                self.shared.order(Order::Open(Opening { app: Some(AppAsked { url: Some(url), ..AppAsked::new(&id) }), ..Opening::default() }));
                None
            }
            None => Some((popup, from)),
        }
    }

    /// `url` in a tab of Sonari's, in this app's profile.
    pub(super) fn show_in_sonari(&self, url: &str) {
        self.shared.order(Order::Show { profile: self.profile.clone(), url: url.to_string(), post: None });
    }

    /// Opens app `id`, at `url` when one is given.
    pub(super) fn open_web_app(&self, id: &str, url: Option<String>) {
        self.shared.order(Order::Open(Opening { app: Some(AppAsked { url, ..AppAsked::new(id) }), ..Opening::default() }));
    }

    /// What the opening of a window that one of an app's pages asks for has of the app.
    pub(super) fn popup_app(&self) -> Option<AppAsked> {
        self.web_app.as_ref().map(|here| AppAsked::new(&here.app.id))
    }

    /// An app has one page and no tabs: another goes to a window that browses. Whether it does.
    pub(super) fn app_sends_away(&self, url: &str) -> bool {
        let away = self.is_app() && !self.tabs.is_empty();
        if away {
            self.show_in_sonari(url);
        }
        away
    }

    /// Does what a key or a menu asks for in the window of an app. What is of tabs, and of Sonari as a
    /// whole, is done in Sonari.
    pub(super) fn run_in_app(&mut self, window: &mut MakoAppWindow, command: Command) -> bool {
        let Some(here) = self.web_app.as_ref() else {
            return false;
        };
        match command {
            Command::CloseTab => self.leave(window),
            Command::Home => {
                let url = here.app.url.clone();
                if let Some(id) = self.tabs.active_id() {
                    self.navigate(window, id, &url);
                }
            }
            Command::NewWindow | Command::NewPrivateWindow => {
                let private = command == Command::NewPrivateWindow;
                self.shared.order(Order::Open(Opening { private, profile: self.profile.clone(), ..Opening::default() }));
            }
            Command::ShowDownloads => self.toggle_downloads(window),
            Command::OpenHistory => self.shared.order(Order::Elsewhere(Errand::Run(command))),
            Command::Reload
            | Command::ReloadAnew
            | Command::Reader
            | Command::Stop
            | Command::Back
            | Command::Forward
            | Command::ZoomIn
            | Command::ZoomOut
            | Command::ActualSize
            | Command::Find
            | Command::FindNext
            | Command::FindPrevious
            | Command::Print
            | Command::SaveAs
            | Command::Settings
            | Command::WebInspector
            | Command::Responsive => return false,
            // An app has no address, no tabs, no groups, no sidebar and no Favorites.
            _ => {}
        }
        true
    }

    /// What a window of its own is as big as, for a pop-up of an app.
    pub(super) fn bar_height(&self) -> f32 {
        match &self.web_app {
            Some(here) => super::app_bar::height(here.app.hides_bar),
            None => super::layout::TOOLBAR_H,
        }
    }

    /// Before its window goes, or is made again: Windows takes back what it was told of it.
    pub(super) fn take_off(&mut self) {
        if let Some(here) = self.web_app.as_mut() {
            here.worn = None;
        }
    }

    /// The new window of an app whose surface was lost says what it is.
    pub(super) fn put_on(&mut self, window: &MakoAppWindow) {
        if let Some(here) = self.web_app.as_mut() {
            here.worn = Some(Worn::new(window.hwnd(), &here.app));
            here.notices = Said::new(window.wake_handle());
        }
        self.settle_app(window);
        self.show_badge(window);
    }

    /// The apps the page in front already is; `None` when it is of no site, as a file of this PC, and
    /// cannot be one.
    pub(super) fn apps_here(&self) -> Option<Vec<WebApp>> {
        let url = &self.tabs.active()?.url;
        web_apps::whole_site(url).map(|_| self.shared.common.apps.of_page(url))
    }

    /// The app's page goes on in a tab of Sonari's, with all it has, and its window closes.
    pub(super) fn app_to_tab(&mut self, window: &mut MakoAppWindow) {
        let Some(id) = self.tabs.active_id() else {
            return;
        };
        let own = self.web_app.as_ref().is_some_and(|here| here.app.engine_name().is_some());
        let url = self.tabs.active().map(|tab| tab.url.clone()).unwrap_or_default();
        if own {
            // Its login is its own: Sonari's would be another page.
            self.show_in_sonari(&url);
            return;
        }
        let tabs = self.lift_tabs(window, &[id]);
        self.shared.order(Order::Receive { profile: self.profile.clone(), tabs });
        self.leaves_anyway = true;
        self.leave(window);
    }
}

/// What the window that opens is, when it is an app's.
pub(super) fn of_opening(shared: &together::Shared, opening: &Opening) -> Option<(WebApp, AppAsked)> {
    let asked = opening.app.clone()?;
    Some((shared.common.apps.get(&asked.id)?, asked))
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::sonari::web_apps::{Login, whole_site};

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("mako-apps-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn app(name: &str, login: Login) -> WebApp {
        let url = format!("https://{}.example/", name.to_lowercase());
        WebApp { name: name.into(), scope: whole_site(&url).unwrap(), url, login, ..WebApp::default() }
    }

    #[test]
    fn the_apps_are_there_the_next_time() {
        let place = folder("store");
        let store = Store::default();
        store.load(place.join(FILE));
        let chat = store.add(app("Chat", Login::Own)).unwrap();
        assert!(store.edit(&chat.id, |app| app.zoom = 1.25));
        let kept = std::fs::read(place.join(FILE)).unwrap();
        std::fs::remove_file(place.join(FILE)).unwrap();
        assert!(!store.edit(&chat.id, |app| app.zoom = 1.25) && !place.join(FILE).exists(), "it is so already: nothing is written");
        std::fs::write(place.join(FILE), kept).unwrap();
        let again = Store::default();
        again.load(place.join(FILE));
        assert_eq!(again.get(&chat.id).unwrap().zoom, 1.25);
        assert_eq!(again.rename(&chat.id, "Work").as_deref(), Some("Chat"));
        assert_eq!(again.all()[0].name, "Work");
        let _ = std::fs::remove_dir_all(place);
    }

    #[test]
    fn a_list_that_cannot_be_read_is_not_written_over() {
        let place = folder("unread");
        let path = place.join(FILE);
        let store = Store::default();
        store.load(path.clone());
        store.add(app("Chat", Login::Own)).unwrap();
        // Another program has it for as long as Sonari starts.
        let held = {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::OpenOptions::new().read(true).share_mode(0).open(&path).unwrap()
        };
        let again = Store::default();
        again.load(path.clone());
        assert!(again.all().is_empty() && again.remove("a1").is_none());
        drop(held);
        assert_eq!(again.add(app("Mail", Login::Own)).unwrap().id, "a2");
        let names = |store: &Store| store.all().into_iter().map(|app| app.name).collect::<Vec<_>>();
        assert_eq!(names(&again), ["Chat", "Mail"]);
        // One that says nothing is kept beside it.
        std::fs::write(&path, "{ nonsense").unwrap();
        again.load(path.clone());
        assert!(again.all().is_empty());
        assert!(std::fs::read_dir(&place).unwrap().flatten().any(|file| file.path() != path && std::fs::read_to_string(file.path()).is_ok_and(|raw| raw == "{ nonsense")));
        // What the engine still has of one is no other's.
        std::fs::create_dir_all(place.join("WV2Profile_mako-a7")).unwrap();
        again.skip_used_in(&place);
        assert_eq!(again.add(app("News", Login::Own)).unwrap().id, "a8");
        let _ = std::fs::remove_dir_all(place);
    }

    #[test]
    fn only_what_the_engine_kept_for_a_removed_app_goes() {
        let place = folder("sweep");
        let store = Store::default();
        store.load(place.join(FILE));
        let (chat, mail) = (store.add(app("Chat", Login::Own)).unwrap(), store.add(app("Mail", Login::Own)).unwrap());
        let of = |id: &str| place.join(format!("WV2Profile_{}", web_apps::engine_name(id)));
        for made in [of(&chat.id), of(&mail.id), place.join("WV2Profile_mako-p1"), place.join("Default")] {
            std::fs::create_dir_all(made).unwrap();
        }
        assert!(store.sweep_in(&place).is_empty());
        store.remove(&chat.id);
        assert_eq!(store.sweep_in(&place), [web_apps::engine_name(&chat.id)]);
        assert!(!of(&chat.id).exists() && of(&mail.id).exists() && place.join("WV2Profile_mako-p1").exists());
        assert!(store.sweep_in(&place).is_empty());
        let _ = std::fs::remove_dir_all(place);
    }
}
