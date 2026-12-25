//! What a window does with Favorites, wherever they show (the bar, the toolbar's button, the
//! star, the sidebar, the Start Page, their own page): opening them, their menus, the questions
//! about them, and dragging them from place to place. The Favorites themselves, with their
//! folders, are `shell_core`'s; everything here goes by a favorite's number.

use std::time::{Duration, Instant};

use mako_ui::geom::RectF;
use shell_core::SonariStrings;
use shell_core::i18n::fill;
use shell_core::sonari::library::{Bookmark, Library, Place, TOP};
use shell_core::sonari::settings::site_key;
use shell_core::sonari::{FAVORITES_URL, OwnPage, display_address, is_own_page, own_page};
use shell_ui::{AnchorPlacement, GlassMenuEntry, GlassMenuIcon, WebIcon};

use super::dialog::{Answer, Ask, AskKind};
use super::menus::{Action, Builder};
use super::pages::{Entry, SideRow};
use super::{Damage, SonariApp, Surface, glass};
use crate::app_window::MakoAppWindow;

/// Past this many pages at once, opening them all is asked about.
const MANY: usize = 15;
/// The most folders one level of the "Move to" menu lists: Mako's menus do not scroll.
const MOST_IN_MENU: usize = 22;
/// How far the pointer goes with the button down before what it holds comes along, in DIPs.
const SLACK: f32 = 5.0;
/// How long the star's pop takes.
pub(super) const STAR_POP: Duration = Duration::from_millis(420);

/// What a menu does to a favorite, by its number. A folder is [`TOP`] for the first level.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum FavAction {
    Open { id: u64, new_tab: bool },
    OpenWindow(u64),
    /// Every page a folder holds itself, each in a new tab.
    OpenAll(u64),
    /// A folder on the Favorites page.
    ShowFolder(u64),
    /// A page's name and address, or a folder's name.
    Edit(u64),
    Copy(u64),
    Move { id: u64, folder: u64 },
    /// A new folder in `folder`, holding the favorite `takes` when there is one.
    NewFolder { folder: u64, takes: Option<u64> },
    AddPage(u64),
    /// The page in front, into a folder.
    AddThis(u64),
    AddLink { url: String, title: String },
    /// Every page open in this window, in a new folder.
    AddTabs,
    Sort(u64),
    Delete(u64),
    Undo,
    Import(usize),
    ImportFile,
    Export,
}

/// What a new folder starts with.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Takes {
    Nothing,
    Favorite(u64),
    /// Titles and addresses.
    Pages(Vec<(String, String)>),
}

/// Sonari's own questions about Favorites.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum FavoriteAsk {
    Add { folder: u64 },
    Edit { id: u64, name: String, address: String },
    Rename { id: u64, name: String },
    NewFolder { folder: u64, name: String, takes: Takes },
    Delete { id: u64, name: String, pages: usize },
    OpenMany { pages: Vec<String> },
}

impl FavoriteAsk {
    /// What its fields start with: a name, then an address when it asks for one.
    pub(super) fn fields(&self) -> Vec<String> {
        match self {
            Self::Add { .. } => vec![String::new(), String::new()],
            Self::Edit { name, address, .. } => vec![name.clone(), address.clone()],
            Self::Rename { name, .. } | Self::NewFolder { name, .. } => vec![name.clone()],
            Self::Delete { .. } | Self::OpenMany { .. } => Vec::new(),
        }
    }

    /// Its title, its message and its main button.
    pub(super) fn words(&self, t: &SonariStrings) -> (String, String, &'static str) {
        match self {
            Self::Add { .. } => (t.menu_add_favorite.to_string(), String::new(), t.ext_add),
            Self::Edit { .. } => (t.fav_edit_title.to_string(), String::new(), t.fav_save),
            Self::Rename { .. } => (t.fav_rename_title.to_string(), String::new(), t.fav_save),
            Self::NewFolder { .. } => (t.fav_new_folder.to_string(), String::new(), t.fav_create),
            Self::Delete { name, pages, .. } => (
                fill(t.fav_delete_title, &[name]),
                fill(t.fav_delete_message, &[pages]),
                t.menu_delete,
            ),
            Self::OpenMany { pages } => (
                fill(t.fav_many_title, &[&pages.len()]),
                t.fav_many_message.to_string(),
                t.menu_open,
            ),
        }
    }
}

/// A place on screen where a favorite shows, for what is dragged over it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Spot {
    pub rect: RectF,
    pub id: u64,
    pub folder: bool,
    pub place: Place,
    /// A folder whose content follows it on screen.
    pub open: bool,
}

/// Where what is dragged would land: in a folder, or between two others. With where that shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Drop {
    Into(u64, RectF),
    Between(Place, RectF),
}

impl Drop {
    /// What shows it: the folder, or the line.
    pub(super) fn rect(&self) -> RectF {
        match *self {
            Self::Into(_, rect) | Self::Between(_, rect) => rect,
        }
    }
}

/// How large the picture of what is dragged is, and the room around it for its shadow.
#[derive(Clone, Copy, Debug)]
pub(super) struct Ghost {
    pub width: usize,
    pub height: usize,
    pub pad: f32,
}

/// A favorite with the button down on it: dragged once `moved`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Held {
    pub id: u64,
    pub from: (f32, f32),
    pub at: (f32, f32),
    pub moved: bool,
    pub over: Option<Drop>,
}

/// Where `(x, y)` falls among `spots`: side by side in a row (`across`), or one under another. The
/// middle of a folder is the folder; the rest is before or after.
pub(super) fn drop_among(spots: &[Spot], x: f32, y: f32, across: bool, s: f32) -> Option<Drop> {
    let last = spots.last()?;
    let past = if across { x >= last.rect.right() } else { y >= last.rect.bottom() };
    let spot = if past {
        *last
    } else {
        *spots.iter().find(|p| if across { x < p.rect.right() } else { y < p.rect.bottom() })?
    };
    let (at, from, size) = if across { (x, spot.rect.x, spot.rect.width) } else { (y, spot.rect.y, spot.rect.height) };
    let along = ((at - from) / size.max(1.0)).clamp(0.0, 1.0);
    if spot.folder && !past && (0.25..=0.75).contains(&along) {
        return Some(Drop::Into(spot.id, spot.rect));
    }
    let after = along > 0.5;
    let place = match (after, spot.open) {
        (false, _) => spot.place,
        // Under an open folder is its first place.
        (true, true) => Place { folder: spot.id, at: 0 },
        (true, false) => Place { folder: spot.place.folder, at: spot.place.at + 1 },
    };
    let thick = (2.0 * s).round().max(2.0);
    let edge = if after { from + size } else { from };
    let line = if across {
        RectF::new((edge - thick * 0.5 + if after { s } else { -s }).round(), spot.rect.y, thick, spot.rect.height)
    } else {
        RectF::new(spot.rect.x, (edge - thick * 0.5).round(), spot.rect.width, thick)
    };
    Some(Drop::Between(place, line))
}

/// The folders `moving` can go to, each under the one it is in; `now` is the one it is in.
fn folders_menu(b: &mut Builder, items: &[Bookmark], moving: &Bookmark, now: u64) {
    let holds = |f: &Bookmark| f.items().iter().any(|i| i.is_folder() && i.id != moving.id);
    let to = |f: &Bookmark| Action::Favorite(FavAction::Move { id: moving.id, folder: f.id });
    for folder in items.iter().filter(|f| f.is_folder() && f.id != moving.id).take(MOST_IN_MENU) {
        let label = folder.label();
        if holds(folder) {
            b.submenu(&label, WebIcon::Folder, |b| {
                b.item_with(&label, WebIcon::Folder, None, to(folder), now == folder.id, now != folder.id).separator();
                folders_menu(b, folder.items(), moving, now);
            });
        } else {
            b.item_with(&label, WebIcon::Folder, None, to(folder), now == folder.id, now != folder.id);
        }
    }
}

fn move_menu(b: &mut Builder, t: &SonariStrings, library: &Library, item: &Bookmark) {
    let now = library.favorite_place(item.id).map_or(TOP, |p| p.folder);
    b.submenu(t.fav_move_to, WebIcon::Folder, |b| {
        let top = Action::Favorite(FavAction::Move { id: item.id, folder: TOP });
        b.item_with(t.fav_top, WebIcon::Book, None, top, now == TOP, now != TOP);
        folders_menu(b, &library.favorites, item, now);
        b.separator();
        let new = FavAction::NewFolder { folder: TOP, takes: Some(item.id) };
        b.item(t.fav_new_folder_menu, WebIcon::FolderAdd, None, Action::Favorite(new));
    });
}

/// What there is to know for a menu about Favorites.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Around {
    /// Something was deleted and can come back.
    pub undo: bool,
    /// A page is in front that can be added.
    pub page: bool,
    /// The Favorites bar shows.
    pub bar: bool,
}

/// The menu of favorite `id`, wherever it was clicked.
pub(super) fn favorite_menu(t: &SonariStrings, library: &Library, id: u64, around: Around) -> Option<Builder> {
    let item = library.favorite(id)?;
    let act = Action::Favorite;
    let mut b = Builder::default();
    if item.is_folder() {
        let pages = item.items().iter().any(|i| !i.is_folder());
        b.item(t.fav_open_folder, WebIcon::Open, None, act(FavAction::ShowFolder(id)))
            .item_with(t.fav_open_all, WebIcon::NewTab, None, act(FavAction::OpenAll(id)), false, pages)
            .separator()
            .item(t.fav_rename, WebIcon::Pencil, None, act(FavAction::Edit(id)));
        move_menu(&mut b, t, library, item);
        b.separator()
            .item_with(t.fav_add_this, WebIcon::BookAdd, None, act(FavAction::AddThis(id)), false, around.page)
            .item(t.fav_new_folder_menu, WebIcon::FolderAdd, None, act(FavAction::NewFolder { folder: id, takes: None }))
            .item_with(t.fav_sort, WebIcon::Arrange, None, act(FavAction::Sort(id)), false, item.items().len() > 1);
    } else {
        b.item(t.menu_open, WebIcon::Open, None, act(FavAction::Open { id, new_tab: false }))
            .item(t.menu_open_new_tab, WebIcon::NewTab, None, act(FavAction::Open { id, new_tab: true }))
            .item(t.fav_open_window, WebIcon::ToWindow, None, act(FavAction::OpenWindow(id)))
            .separator()
            .item(t.fav_edit, WebIcon::Pencil, None, act(FavAction::Edit(id)))
            .item(t.menu_copy_link, WebIcon::Link, None, act(FavAction::Copy(id)));
        move_menu(&mut b, t, library, item);
        b.separator().item(
            t.fav_new_folder_menu,
            WebIcon::FolderAdd,
            None,
            act(FavAction::NewFolder { folder: library.favorite_place(id).map_or(TOP, |p| p.folder), takes: None }),
        );
    }
    b.separator().item(t.menu_delete, WebIcon::Trash, None, act(FavAction::Delete(id)));
    if around.undo {
        b.item(t.fav_undo, WebIcon::Undo, None, act(FavAction::Undo));
    }
    b.separator().item(t.fav_show_all, WebIcon::Book, Some("Ctrl+Shift+O"), Action::ShowFavorites);
    Some(b)
}

/// The menu of a folder's own room (the bar where there is nothing, the page's "More").
pub(super) fn folder_menu(t: &SonariStrings, library: &Library, folder: u64, around: Around) -> Builder {
    let act = Action::Favorite;
    let items = library.favorites_in(folder).unwrap_or_default();
    let mut b = Builder::default();
    b.item_with(t.fav_add_this, WebIcon::BookAdd, None, act(FavAction::AddThis(folder)), false, around.page)
        .item(t.fav_add_page, WebIcon::Add, None, act(FavAction::AddPage(folder)))
        .item(t.fav_new_folder_menu, WebIcon::FolderAdd, None, act(FavAction::NewFolder { folder, takes: None }))
        .item(t.fav_add_tabs, WebIcon::TabsAdd, None, act(FavAction::AddTabs))
        .separator()
        .item_with(t.fav_open_all, WebIcon::NewTab, None, act(FavAction::OpenAll(folder)), false, items.iter().any(|i| !i.is_folder()))
        .item_with(t.fav_sort, WebIcon::Arrange, None, act(FavAction::Sort(folder)), false, items.len() > 1);
    if around.undo {
        b.separator().item(t.fav_undo, WebIcon::Undo, None, act(FavAction::Undo));
    }
    b.separator().item(t.fav_show_all, WebIcon::Book, Some("Ctrl+Shift+O"), Action::ShowFavorites).item(
        if around.bar { t.menu_hide_favorites_bar } else { t.menu_show_favorites_bar },
        WebIcon::TopBar,
        Some("Ctrl+Shift+B"),
        Action::ToggleFavoritesBar,
    );
    b
}

/// The star's menu for the page in front, which is favorite `id`: just `added`, or already one.
pub(super) fn star_menu(t: &SonariStrings, library: &Library, id: u64, added: bool) -> Option<Builder> {
    let item = library.favorite(id)?;
    let act = Action::Favorite;
    let mut b = Builder::default();
    b.entries.push(GlassMenuEntry::section(if added { t.fav_added } else { t.fav_is_one }.to_string()));
    b.item(t.fav_edit, WebIcon::Pencil, None, act(FavAction::Edit(id)));
    move_menu(&mut b, t, library, item);
    b.item(t.fav_show_all, WebIcon::Book, Some("Ctrl+Shift+O"), Action::ShowFavorites)
        .separator()
        .item(t.menu_remove_favorite, WebIcon::Trash, None, act(FavAction::Delete(id)));
    Some(b)
}

/// A favorite as a line or a tile shows it.
/// What a folder holds itself: "12 pages, 1 folder".
pub(super) fn holds(t: &SonariStrings, items: &[Bookmark]) -> String {
    let folders = items.iter().filter(|b| b.is_folder()).count();
    let pages = items.len() - folders;
    let counted = |count: usize, one: &str, many: &str| match count {
        0 => None,
        1 => Some(one.to_string()),
        _ => Some(fill(many, &[&count])),
    };
    let said: Vec<String> = [counted(pages, t.fav_one_page, t.fav_pages), counted(folders, t.fav_one_folder, t.fav_folders)].into_iter().flatten().collect();
    if said.is_empty() { t.fav_nothing.to_string() } else { said.join(", ") }
}

pub(super) fn entry_of(item: &Bookmark) -> Entry {
    let mut entry = Entry::new(&item.label(), &item.url);
    entry.favorite = item.id;
    entry.folder = item
        .is_folder()
        .then(|| item.pages().iter().take(4).map(|p| (p.url.clone(), p.label())).collect());
    entry
}

impl SonariApp {
    /// The folder of Favorites the Start Page shows: all of them, unless the profile chose another
    /// that is still there.
    pub(super) fn start_folder(&self) -> u64 {
        let chosen = self.settings().profiles.get(&self.profile).map_or(TOP, |profile| profile.start_folder);
        if self.library.favorites_in(chosen).is_some() { chosen } else { TOP }
    }

    /// What it has, as the Start Page shows it.
    pub(super) fn start_favorites(&self) -> Vec<Entry> {
        self.library.favorites_in(self.start_folder()).unwrap_or_default().iter().map(entry_of).collect()
    }

    /// The first `most` favorites of the first level, as the bar shows them.
    pub(super) fn favorites(&self, most: usize) -> Vec<Entry> {
        self.library.favorites.iter().take(most).map(entry_of).collect()
    }

    pub(super) fn around(&self) -> Around {
        Around {
            undo: self.fav_removed.is_some(),
            page: self.page_to_add().is_some(),
            bar: self.settings().favorites_bar,
        }
    }

    /// The page in front (its address and title), when it can be a favorite and is not one.
    pub(super) fn page_to_add(&self) -> Option<(String, String)> {
        let tab = self.tabs.active()?;
        let real = shell_core::sonari::library::is_remembered(&tab.url) && !is_own_page(&tab.url);
        (real && !self.library.is_favorite(&tab.url)).then(|| (tab.url.clone(), tab.title.clone()))
    }

    /// Reads the icon kept for `url`'s site from disk, once.
    pub(super) fn seek_icon(&mut self, url: &str) {
        if let Some(site) = site_key(url)
            && !self.site_icons.contains_key(&site)
            && self.icons_sought.insert(site.clone())
            && let Some(icon) = self.favicons.load(&site)
        {
            self.site_icons.insert(site, icon);
            self.icons_seen += 1;
        }
    }

    /// Reads the icons of the sites in the list under the address field.
    pub(super) fn seek_line_icons(&mut self) {
        let sites: Vec<String> = self.lines.iter().map(|line| line.target.clone()).collect();
        for url in &sites {
            self.seek_icon(url);
        }
    }

    /// Sites with no icon are looked for again: another window, or an import, may have kept theirs.
    pub(super) fn look_again_for_icons(&mut self) {
        self.icons_sought.clear();
        self.favicons.look_again();
    }

    /// Something of the Favorites changed here: kept at once, and shown everywhere they are.
    pub(super) fn favorites_changed(&mut self) {
        self.fav_page.status = None;
        if self.private {
            self.write_private_favorites();
        } else {
            self.touch_library();
        }
        self.relayout();
    }

    /// A private window keeps nothing of what was visited, but a favorite added in it was asked
    /// for: only the Favorites go into the file.
    fn write_private_favorites(&mut self) {
        let favorites = self.library.favorites.clone();
        self.change_kept(|disk| disk.favorites = favorites);
    }

    /// Changes the library in its file alone, for a private window: the rest of what it holds
    /// stays as the other windows left it.
    fn change_kept(&mut self, change: impl FnOnce(&mut Library)) {
        let Some(mut disk) = std::fs::read_to_string(&self.library_path).ok().and_then(|text| Library::from_json(&text)) else {
            return;
        };
        change(&mut disk);
        if let Some(json) = disk.to_json() {
            super::write_atomically(&self.library_path, &json);
        }
        self.library_seen = super::file_stamp(&self.library_path);
    }

    /// Something the person did to the Reading List. It is kept from a private window too, as a
    /// favorite is; what was only visited there is not.
    pub(super) fn change_reading_list(&mut self, change: impl Fn(&mut Library)) {
        change(&mut self.library);
        if self.private {
            self.change_kept(change);
        } else {
            self.touch_library();
            self.articles_due = true;
        }
        self.damage.mark(Damage::Full);
    }

    /// Opens favorite `id`: a page where pages open, a folder on the Favorites page.
    pub(super) fn open_favorite(&mut self, window: &mut MakoAppWindow, id: u64, new_tab: bool) {
        let Some(item) = self.library.favorite(id) else {
            return;
        };
        if new_tab {
            let front = self.settings().new_tab_comes_forward;
            self.open_favorite_beside(window, id, front);
        } else if item.is_folder() {
            self.show_favorites(window, id);
        } else {
            let url = item.url.clone();
            self.open_entry(window, &url, false);
        }
    }

    /// Opens favorite `id` in a new tab; a folder opens all its pages, each in one.
    pub(super) fn open_favorite_beside(&mut self, window: &mut MakoAppWindow, id: u64, front: bool) {
        let Some(item) = self.library.favorite(id) else {
            return;
        };
        if item.is_folder() {
            self.open_all_in(window, id, front);
        } else {
            let url = item.url.clone();
            self.open_beside(window, &url, front);
        }
    }

    /// Opens each page `folder` holds itself in a new tab; the first comes forward with `front`.
    pub(super) fn open_all_in(&mut self, window: &mut MakoAppWindow, folder: u64, front: bool) {
        let pages: Vec<String> = self
            .library
            .favorites_in(folder)
            .unwrap_or_default()
            .iter()
            .filter(|b| !b.is_folder())
            .map(|b| b.url.clone())
            .collect();
        if pages.len() > MANY {
            self.ask_favorite(window, FavoriteAsk::OpenMany { pages });
        } else {
            self.open_pages(window, &pages, front);
        }
    }

    fn open_pages(&mut self, window: &mut MakoAppWindow, pages: &[String], front: bool) {
        for (n, url) in pages.iter().enumerate() {
            self.open_tab(window, url, front && n == 0);
        }
        if front && !pages.is_empty() {
            self.focus_page(window);
        }
    }

    /// The Favorites page at `folder`, in the tab that shows it or in a new one.
    pub(super) fn show_favorites(&mut self, window: &mut MakoAppWindow, folder: u64) {
        self.close_favorites_menu();
        if self.surface() == Surface::Favorites {
            self.go_to_folder(window, folder);
            return;
        }
        let url = folder_url(folder);
        self.fav_page.arrive();
        self.open_own(window, &url, |p| matches!(p, OwnPage::Favorites(_)));
    }

    /// The folder the Favorites page shows: the one its address names, while it is there.
    pub(super) fn favorites_folder(&self) -> u64 {
        match self.tabs.active().and_then(|t| own_page(&t.url)) {
            Some(OwnPage::Favorites(Some(id))) => id.parse().ok().filter(|&id| self.library.favorites_in(id).is_some()).unwrap_or(TOP),
            _ => TOP,
        }
    }

    /// Another folder on the Favorites page, with Back to the one before.
    pub(super) fn go_to_folder(&mut self, window: &mut MakoAppWindow, folder: u64) {
        let now = self.favorites_folder();
        if folder != now {
            self.fav_page.on_tab(self.tabs.active_id());
            self.fav_page.leave(now);
            self.put_folder(window, folder);
        } else if !self.fav_page.search.is_empty() {
            self.fav_page.arrive();
            self.damage.mark(Damage::Full);
        }
    }

    fn put_folder(&mut self, window: &mut MakoAppWindow, folder: u64) {
        if let Some(id) = self.tabs.active_id()
            && let Some(tab) = self.tabs.get_mut(id)
        {
            tab.url = folder_url(folder);
            self.name_own_page(id, None);
        }
        self.fav_page.arrive();
        self.page_hover = None;
        self.page_pressed = None;
        self.persist(window);
        self.sync_title(window);
        self.damage.mark(Damage::Full);
    }

    /// Back or Forward among the folders seen on the Favorites page. False when there is none.
    pub(super) fn favorites_step(&mut self, window: &mut MakoAppWindow, forward: bool) -> bool {
        if self.surface() != Surface::Favorites {
            return false;
        }
        let now = self.favorites_folder();
        self.fav_page.on_tab(self.tabs.active_id());
        let library = &self.library;
        let Some(folder) = self.fav_page.step(now, forward, |f| library.favorites_in(f).is_some()) else {
            return false;
        };
        self.put_folder(window, folder);
        true
    }

    // The star, and adding.

    /// Adds a page to `folder`, at its end.
    pub(super) fn add_page(&mut self, url: &str, title: &str, folder: u64) -> Option<u64> {
        let id = self.library.add_favorite(Bookmark::page(title, url), Place { folder, at: usize::MAX })?;
        self.favorites_changed();
        Some(id)
    }

    /// The star, or Ctrl+D (`by_key`): the page in front becomes a favorite; one that is already
    /// shows what can be done with it.
    pub(super) fn star(&mut self, by_key: bool) {
        // One press, one change: a key held or seen twice never opens the menu over the first.
        if self.last_favorite.elapsed() < Duration::from_millis(400) {
            return;
        }
        self.last_favorite = Instant::now();
        let Some(url) = self.tabs.active().map(|t| t.url.clone()) else {
            return;
        };
        if let Some(id) = self.library.favorite_of(&url).map(|b| b.id) {
            self.show_star_menu(id, false);
        } else if let Some((url, title)) = self.page_to_add()
            && let Some(id) = self.add_page(&url, &title, TOP)
        {
            if by_key {
                self.say(self.strings().fav_added);
                self.star_at = (!self.reduced_motion()).then(Instant::now);
            } else {
                self.show_star_menu(id, true);
            }
        }
    }

    fn show_star_menu(&mut self, id: u64, added: bool) {
        let Some(menu) = star_menu(self.strings(), &self.library, id, added) else {
            return;
        };
        let at = self.scene.star_chip.unwrap_or(self.layout.reload);
        self.menu_below(at, menu);
    }

    /// How far the star is into its pop: 0 at rest, up and back.
    pub(super) fn star_pop(&self) -> f32 {
        let Some(at) = self.star_at else {
            return 0.0;
        };
        let u = (at.elapsed().as_secs_f32() / STAR_POP.as_secs_f32()).clamp(0.0, 1.0);
        (u * std::f32::consts::PI * 2.0).sin() * (1.0 - u) * (1.0 - u)
    }

    // The questions.

    pub(super) fn ask_favorite(&mut self, window: &mut MakoAppWindow, what: FavoriteAsk) {
        let Some(tab) = self.tabs.active_id() else {
            return;
        };
        self.close_favorites_menu();
        self.sheets.retain(|s| !matches!(s.ask.kind, AskKind::Favorite(_)));
        self.ask(
            window,
            Ask {
                request: 0,
                tab,
                url: String::new(),
                origin: String::new(),
                kind: AskKind::Favorite(what),
                message: String::new(),
            },
        );
    }

    pub(super) fn favorite_answered(&mut self, window: &mut MakoAppWindow, asked: &FavoriteAsk, answer: &Answer) {
        let (name, address) = match answer {
            Answer::Named { name, address } => (name.trim(), address.trim()),
            Answer::Allow => ("", ""),
            _ => return,
        };
        match asked {
            FavoriteAsk::Add { folder } => {
                if let Some(url) = self.settings().resolve_typed(address).filter(|_| !address.is_empty()) {
                    self.add_page(&url, name, *folder);
                }
            }
            FavoriteAsk::Edit { id, address: before, .. } => {
                // An address left as it was stays as it was, whatever resolving makes of it.
                let url = if address == before.as_str() || address.is_empty() {
                    before.clone()
                } else {
                    self.settings().resolve_typed(address).unwrap_or_else(|| before.clone())
                };
                if self.library.edit_favorite(*id, name, &url) {
                    self.favorites_changed();
                }
            }
            FavoriteAsk::Rename { id, .. } => {
                if self.library.edit_favorite(*id, name, "") {
                    self.favorites_changed();
                }
            }
            FavoriteAsk::NewFolder { folder, takes, .. } => {
                let name = if name.is_empty() { self.strings().fav_new_folder } else { name };
                let held = match takes {
                    Takes::Pages(pages) => pages.iter().map(|(title, url)| Bookmark::page(title, url)).collect(),
                    _ => Vec::new(),
                };
                let folder = if self.library.favorites_in(*folder).is_some() { *folder } else { TOP };
                let made = self.library.add_favorite(Bookmark::folder(name, held), Place { folder, at: usize::MAX });
                if let (Some(made), Takes::Favorite(id)) = (made, takes) {
                    self.library.move_favorite(*id, Place { folder: made, at: usize::MAX });
                }
                if made.is_some() {
                    self.favorites_changed();
                    if self.surface() == Surface::Favorites && self.favorites_folder() == folder {
                        self.fav_page.focus = made;
                    }
                }
            }
            FavoriteAsk::Delete { id, .. } => self.delete_favorite(*id),
            FavoriteAsk::OpenMany { pages } => self.open_pages(window, pages, true),
        }
        self.damage.mark(Damage::Full);
    }

    /// Takes it out of the Favorites, kept to be brought back.
    pub(super) fn delete_favorite(&mut self, id: u64) {
        if let Some(removed) = self.library.remove_favorite(id) {
            self.fav_removed = Some(removed);
            self.fav_page.focus = None;
            self.favorites_changed();
        }
    }

    pub(super) fn undo_favorite(&mut self) {
        if let Some(removed) = self.fav_removed.take() {
            self.fav_page.focus = self.library.restore_favorite(removed);
            self.favorites_changed();
        }
    }

    pub(super) fn favorite_act(&mut self, window: &mut MakoAppWindow, action: FavAction) {
        match action {
            FavAction::Open { id, new_tab } => {
                self.close_favorites_menu();
                self.open_favorite(window, id, new_tab);
            }
            FavAction::OpenWindow(id) => {
                if let Some(item) = self.library.favorite(id).filter(|b| !b.is_folder()) {
                    self.open_window_at(self.private, Some(&item.url));
                }
            }
            FavAction::OpenAll(folder) => {
                self.close_favorites_menu();
                self.open_all_in(window, folder, true);
            }
            FavAction::ShowFolder(folder) => self.show_favorites(window, folder),
            FavAction::Edit(id) => {
                let Some(item) = self.library.favorite(id) else {
                    return;
                };
                let (name, address) = (item.label(), item.url.clone());
                let what = if item.is_folder() { FavoriteAsk::Rename { id, name } } else { FavoriteAsk::Edit { id, name, address } };
                self.ask_favorite(window, what);
            }
            FavAction::Copy(id) => {
                use mako_ui::widgets::text_field::Clipboard;
                if let Some(item) = self.library.favorite(id).filter(|b| !b.is_folder()) {
                    crate::app_kit::clipboard::SystemClipboard.set_text(&item.url);
                }
            }
            FavAction::Move { id, folder } => {
                if self.library.move_favorite(id, Place { folder, at: usize::MAX }) {
                    self.favorites_changed();
                }
            }
            FavAction::NewFolder { folder, takes } => {
                let name = self.strings().fav_new_folder.to_string();
                let takes = takes.map_or(Takes::Nothing, Takes::Favorite);
                self.ask_favorite(window, FavoriteAsk::NewFolder { folder, name, takes });
            }
            FavAction::AddPage(folder) => self.ask_favorite(window, FavoriteAsk::Add { folder }),
            FavAction::AddThis(folder) => {
                if let Some((url, title)) = self.page_to_add() {
                    self.add_page(&url, &title, folder);
                }
            }
            FavAction::AddLink { url, title } => {
                if !self.library.is_favorite(&url) {
                    let title = if title.trim().is_empty() { display_address(&url) } else { title };
                    self.add_page(&url, &title, TOP);
                }
                self.say(self.strings().fav_added);
            }
            FavAction::AddTabs => {
                let pages: Vec<(String, String)> = self
                    .tabs
                    .all()
                    .iter()
                    .filter(|t| !is_own_page(&t.url) && shell_core::sonari::library::is_remembered(&t.url))
                    .map(|t| (t.title.clone(), t.url.clone()))
                    .collect();
                if !pages.is_empty() {
                    // A group's tabs go by its name.
                    let name = self.tabs.group().map(|id| self.group_name(id)).unwrap_or_else(|| self.strings().fav_tabs_name.to_string());
                    self.ask_favorite(window, FavoriteAsk::NewFolder { folder: TOP, name, takes: Takes::Pages(pages) });
                }
            }
            FavAction::Sort(folder) => {
                if self.library.sort_favorites(folder) {
                    self.favorites_changed();
                }
            }
            FavAction::Delete(id) => {
                let Some(item) = self.library.favorite(id) else {
                    return;
                };
                let pages = item.pages().len();
                if item.is_folder() && pages > 0 {
                    let name = item.label();
                    self.ask_favorite(window, FavoriteAsk::Delete { id, name, pages });
                } else {
                    self.delete_favorite(id);
                }
            }
            FavAction::Undo => self.undo_favorite(),
            FavAction::Import(n) => {
                self.import_browser(n);
                self.fav_page.status = Some(self.about.import_status.clone());
            }
            FavAction::ImportFile => self.ask_import(super::import::File::Bookmarks),
            FavAction::Export => self.pending_export = true,
        }
        self.damage.mark(Damage::Full);
    }

    /// The folder to export to was chosen (or not): the file every browser reads goes there.
    pub(super) fn export_favorites(&mut self, path: &str) {
        let t = self.strings();
        let html = self.library.favorites_html(t.page_favorites);
        let said = if std::fs::write(path, html).is_ok() { t.fav_exported } else { t.fav_export_failed };
        self.fav_page.status = Some(said.to_string());
        self.damage.mark(Damage::Full);
    }

    /// The Windows dialog that asks where the Favorites go, run once the window is free.
    pub(super) fn ask_export(&mut self, window: &MakoAppWindow) {
        if !std::mem::take(&mut self.pending_export) {
            return;
        }
        let chosen = self.export_chosen.clone();
        let folder = self.settings().download_folder.clone();
        let folder = if folder.is_empty() { std::env::var("USERPROFILE").unwrap_or_default() } else { folder };
        let path = std::path::Path::new(&folder).join(self.strings().fav_export_name).to_string_lossy().into_owned();
        super::dialogs::ask(window.hwnd(), window.wake_handle(), move |owner| chosen.set(super::dialogs::save_file(owner, &path)));
    }

    /// The browsers whose Favorites can come over, then a file, then exporting: the end of the
    /// Favorites page's "More".
    pub(super) fn exchange_menu(&mut self, b: &mut Builder) {
        let t = self.strings();
        if self.browsers.is_empty() {
            self.find_browsers();
        }
        let names = self.about.browsers.clone();
        let busy = self.importer.busy || self.private;
        b.separator()
            .submenu(t.fav_import, WebIcon::Down, |b| {
                for (n, name) in names.iter().enumerate() {
                    b.item_with(name, GlassMenuIcon::None, None, Action::Favorite(FavAction::Import(n)), false, !busy);
                }
                b.separator()
                    .item_with(t.import_file, WebIcon::Document, None, Action::Favorite(FavAction::ImportFile), false, !busy);
            })
            .item_with(t.fav_export, WebIcon::Share, None, Action::Favorite(FavAction::Export), false, !self.library.favorites.is_empty());
    }

    // Dragging.

    /// The button went down on favorite `id`.
    pub(super) fn hold_favorite(&mut self, id: u64, x: f32, y: f32) {
        self.fav_held = Some(Held {
            id,
            from: (x, y),
            at: (x, y),
            moved: false,
            over: None,
        });
    }

    /// The favorites on screen under `(x, y)`'s surface, and whether they are side by side.
    fn spots_at(&self, x: f32, y: f32) -> Option<(Vec<Spot>, bool)> {
        if let Some(spots) = self.favorites_menu_spots(x, y) {
            return Some((spots, false));
        }
        let spot = |rect: RectF, item: &Bookmark, place: Place| Spot {
            rect,
            id: item.id,
            folder: item.is_folder(),
            place,
            open: false,
        };
        if self.layout.favorites_bar.is_some_and(|r| r.contains(x, y)) {
            let shown = self.layout.favorites.iter().zip(&self.library.favorites).enumerate();
            return Some((shown.map(|(at, (&rect, item))| spot(rect, item, Place { folder: TOP, at })).collect(), true));
        }
        if self.layout.sidebar.is_some_and(|r| r.contains(x, y)) && self.surface() != Surface::Overview {
            let (geom, lines) = self.surfaces.sidebar.as_ref()?;
            let spots = lines
                .iter()
                .zip(&geom.rows)
                .filter_map(|(line, &rect)| {
                    let SideRow::Favorite(id) = line.row else {
                        return None;
                    };
                    let indent = super::pages::indent(line, self.scale);
                    let rect = RectF::new(rect.x + indent, rect.y, rect.width - indent, rect.height);
                    let open = line.expanded && line.entry.folder.is_some();
                    Some(Spot { open, ..spot(rect, self.library.favorite(id)?, self.library.favorite_place(id)?) })
                })
                .collect();
            return Some((spots, false));
        }
        if self.surface() == Surface::Favorites && self.layout.page.contains(x, y) {
            let geom = self.surfaces.favorites.as_ref()?;
            if geom.listing.searching {
                return None;
            }
            let spots = geom
                .shown
                .iter()
                .filter_map(|&(n, rect)| {
                    let id = geom.listing.rows.get(n)?.0;
                    Some(spot(rect, self.library.favorite(id)?, Place { folder: geom.listing.folder, at: n }))
                })
                .collect();
            return Some((spots, false));
        }
        None
    }

    /// Where favorite `id`, or a link that is none yet, would land at `(x, y)`, when it can go there.
    pub(super) fn drop_for(&self, id: Option<u64>, x: f32, y: f32) -> Option<Drop> {
        let crumb = self.surfaces.favorites.as_ref().filter(|_| self.surface() == Surface::Favorites).and_then(|g| g.crumb_at(x, y));
        let drop = if let Some((folder, rect)) = crumb {
            Drop::Into(folder, rect)
        } else {
            let (spots, across) = self.spots_at(x, y)?;
            match drop_among(&spots, x, y, across, self.scale) {
                Some(drop) => drop,
                // An empty bar takes its first.
                None if across => {
                    let bar = self.layout.favorites_bar?;
                    let s = self.scale;
                    Drop::Between(Place { folder: TOP, at: 0 }, RectF::new(bar.x + 8.0 * s, bar.y + 4.0 * s, (2.0 * s).round(), bar.height - 8.0 * s))
                }
                None => return None,
            }
        };
        let folder = match drop {
            Drop::Into(folder, _) => folder,
            Drop::Between(place, _) => place.folder,
        };
        // A folder does not go into itself.
        let itself = id.is_some_and(|id| folder == id || self.library.favorite_path(folder).contains(&id));
        (!itself).then_some(drop)
    }

    /// The pointer moved with a favorite held. True while it is dragged.
    pub(super) fn drag_favorite(&mut self, x: f32, y: f32) -> bool {
        let Some(mut held) = self.fav_held else {
            return false;
        };
        held.at = (x, y);
        if !held.moved {
            let slack = SLACK * self.scale;
            if (x - held.from.0).abs() <= slack && (y - held.from.1).abs() <= slack {
                return false;
            }
            held.moved = true;
            self.pressed = None;
            self.page_pressed = None;
            self.buttons.set_pressed(None);
            self.hovered = None;
            self.page_hover = None;
        }
        let over = self.drop_for(Some(held.id), x, y);
        if over != held.over || !self.fav_held.is_some_and(|h| h.moved) {
            held.over = over;
            self.list_dirty = true;
            self.damage.mark(Damage::Redraw);
        }
        self.fav_held = Some(held);
        self.show_favorite_ghost();
        true
    }

    /// The button came up. True when a drag ended there.
    pub(super) fn let_go_favorite(&mut self) -> bool {
        let Some(held) = self.fav_held.take() else {
            return false;
        };
        if !held.moved {
            return false;
        }
        self.hide_ghost();
        let place = match held.over {
            Some(Drop::Into(folder, _)) => Some(Place { folder, at: usize::MAX }),
            Some(Drop::Between(place, _)) => Some(place),
            None => None,
        };
        if place.is_some_and(|to| self.library.move_favorite(held.id, to)) {
            self.favorites_changed();
        }
        self.list_dirty = true;
        self.damage.mark(Damage::Full);
        true
    }

    /// Escape, or the mouse taken away: what was dragged stays where it was.
    pub(super) fn drop_nothing(&mut self) -> bool {
        let dragged = self.fav_held.take().is_some_and(|h| h.moved);
        if dragged {
            self.hide_ghost();
            self.list_dirty = true;
            self.damage.mark(Damage::Full);
        }
        dragged
    }

    /// How fast a list under what is dragged scrolls, near its top or its foot: pixels a second.
    pub(super) fn drag_scroll(&self) -> Option<(bool, f32)> {
        let held = self.fav_held.filter(|h| h.moved)?;
        let (x, y) = held.at;
        let sidebar = self.layout.sidebar.is_some_and(|r| r.contains(x, y));
        let page = self.surface() == Surface::Favorites && self.layout.page.contains(x, y);
        let area = if sidebar { self.surfaces.sidebar.as_ref()?.0.list } else if page { self.layout.page } else { return None };
        let edge = 32.0 * self.scale;
        let by = if y < area.y + edge { y - area.y - edge } else if y > area.bottom() - edge { y - area.bottom() + edge } else { return None };
        Some((sidebar, by.clamp(-edge, edge) / edge * 700.0 * self.scale))
    }

    /// Held near the top or the foot of a list, what is dragged scrolls it.
    pub(super) fn scroll_dragging(&mut self, dt: f32) {
        let Some((sidebar, speed)) = self.drag_scroll() else {
            return;
        };
        let (now, most) = if sidebar {
            let most = self.surfaces.sidebar.as_ref().map_or(0.0, |(g, _)| g.height - g.list.height);
            (&mut self.sidebar_scroll, most)
        } else {
            let most = self.surfaces.favorites.as_ref().map_or(0.0, |g| g.height - self.layout.page.height);
            (&mut self.fav_page.scroll, most)
        };
        let to = (*now + speed * dt).clamp(0.0, most.max(0.0));
        if to != *now {
            *now = to;
            self.damage.mark(Damage::Full);
        }
    }

    /// The sidebar's lines for `items`, each folder open there with what it holds under it.
    pub(super) fn favorite_lines(&self, items: &[Bookmark], depth: usize, lines: &mut Vec<super::pages::SideLine>) {
        let shown = if self.surface() == Surface::Favorites { self.favorites_folder() } else { TOP };
        for item in items {
            let open = item.is_folder() && self.fav_open.contains(&item.id);
            lines.push(super::pages::SideLine {
                row: SideRow::Favorite(item.id),
                entry: entry_of(item),
                glyph: None,
                selected: item.is_folder() && shown == item.id,
                expanded: open,
                depth,
            });
            if open && item.items().is_empty() {
                lines.push(super::pages::SideLine {
                    row: SideRow::Nothing,
                    entry: Entry::new(self.strings().sidebar_empty, ""),
                    glyph: None,
                    selected: false,
                    expanded: false,
                    depth: depth + 1,
                });
            }
            if open {
                self.favorite_lines(item.items(), depth + 1, lines);
            }
        }
    }

    /// Draws `entry` in `ghost_pixels`, as it goes with the pointer. `solid` when it is to pass over
    /// other programs, with no glass under it.
    pub(super) fn draw_entry_ghost(&mut self, entry: &Entry, solid: bool) -> Ghost {
        let s = self.scale;
        let size = (mako_ui::tokens::Typography::FOOTNOTE * s).round();
        let wide = self.scene.text.measure_width(&entry.title, mako_ui::text::FontFace::Semibold, size) + 56.0 * s;
        let (w, h) = (wide.clamp(80.0 * s, 240.0 * s).round(), (32.0 * s).round());
        let pad = (glass::SHADOW_PAD * s * 0.5).round();
        let (width, height) = ((w + pad * 2.0) as usize, (h + pad * 2.0) as usize);
        self.ghost_pixels.resize(width * height, 0);
        let palette = if solid { self.palette() } else { self.tokens_on(self.ghost_layer.as_ref()) };
        let badge = super::scene::Badge::Favorite(entry, &self.site_icons);
        self.scene.draw_ghost(&mut self.ghost_pixels, width, height, RectF::new(pad, pad, w, h), &entry.title, badge, solid, &palette, s);
        Ghost { width, height, pad }
    }

    /// What is dragged, floating under the pointer.
    fn show_favorite_ghost(&mut self) {
        let Some(held) = self.fav_held.filter(|h| h.moved) else {
            return;
        };
        let Some(entry) = self.library.favorite(held.id).map(entry_of) else {
            return;
        };
        let s = self.scale;
        let Ghost { width: cw, height: ch, pad } = self.draw_entry_ghost(&entry, false);
        let (w, h) = (cw as f32 - pad * 2.0, ch as f32 - pad * 2.0);
        // Under the pointer and a little to its right: where it would land stays in sight.
        let at = (held.at.0 + 10.0 * s - pad, held.at.1 + 6.0 * s - pad);
        let panel = RectF::new(at.0 + pad, at.1 + pad, w, h);
        let glass = glass::panel_glass(panel, RectF::new(at.0, at.1, cw as f32, ch as f32), h * 0.5);
        if let Some(layer) = self.ghost_layer.as_mut() {
            let _ = layer.show_panel(at.0 as i32, at.1 as i32, cw as u32, ch as u32, &self.ghost_pixels, Some(glass));
            self.ghost_shown = true;
        }
    }

    /// The menu under the pointer when it is a favorite's, or the bar's own.
    pub(super) fn favorite_menu_at(&self, hit: Option<super::layout::Hit>, x: f32, y: f32) -> Option<super::menus::PendingMenu> {
        use super::layout::Hit;
        let t = self.strings();
        let menu = if let Some(id) = self.favorites_menu_id(x, y) {
            favorite_menu(t, &self.library, id, self.around())
        } else {
            match hit {
                Some(Hit::Favorite(n)) => favorite_menu(t, &self.library, self.library.favorites.get(n)?.id, self.around()),
                Some(Hit::FavoritesMore | Hit::Favorites) => Some(folder_menu(t, &self.library, TOP, self.around())),
                None if self.layout.favorites_bar.is_some_and(|r| r.contains(x, y)) => Some(folder_menu(t, &self.library, TOP, self.around())),
                _ => None,
            }
        };
        menu.map(|m| m.pending((x, y), AnchorPlacement::Cursor))
    }
}

/// The address of `folder` on the Favorites page.
pub(super) fn folder_url(folder: u64) -> String {
    if folder == TOP { FAVORITES_URL.to_string() } else { format!("{FAVORITES_URL}/{folder}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;

    /// GitHub, Dev { Rust, Docs { MDN } }, News, each numbered as a file would have them.
    fn library() -> Library {
        let json = r#"{"favorites":[
            {"title":"GitHub","url":"https://github.com/","id":1},
            {"title":"Dev","url":"","id":2,"items":[
                {"title":"Rust","url":"https://rust-lang.org/","id":3},
                {"title":"Docs","url":"","id":4,"items":[{"title":"MDN","url":"https://developer.mozilla.org/","id":5}]}]},
            {"title":"News","url":"https://news.com/","id":6}]}"#;
        Library::from_json(json).expect("a library")
    }

    fn spot(id: u64, folder: bool, at: usize, open: bool, rect: RectF) -> Spot {
        Spot { rect, id, folder, place: Place { folder: TOP, at }, open }
    }

    #[test]
    fn what_a_folder_holds_is_counted_as_it_is_said() {
        let library = library();
        let said = |id: u64, lang: Language| holds(sonari_strings_in(lang), library.favorites_in(id).unwrap_or_default());
        assert_eq!(said(TOP, Language::EnUs), "2 pages, 1 folder");
        assert_eq!(said(2, Language::PtBr), "1 página, 1 pasta");
        assert_eq!(said(4, Language::EnUs), "1 page", "no folders are not counted out");
        assert_eq!(holds(sonari_strings_in(Language::PtBr), &[]), "Vazia");
    }

    #[test]
    fn a_favorite_lands_before_after_or_in_a_folder_of_the_bar() {
        let row = |n: usize| RectF::new(10.0 + 100.0 * n as f32, 0.0, 98.0, 22.0);
        let spots = [spot(1, false, 0, false, row(0)), spot(2, true, 1, false, row(1)), spot(6, false, 2, false, row(2))];
        let at = |x: f32| drop_among(&spots, x, 10.0, true, 1.0);
        let place = |x: f32| match at(x) {
            Some(Drop::Between(p, _)) => p.at,
            other => panic!("between, not {other:?}"),
        };
        assert_eq!(place(0.0), 0, "before the first, left of it");
        assert_eq!(place(20.0), 0);
        assert_eq!(place(90.0), 1);
        assert!(matches!(at(160.0), Some(Drop::Into(2, _))), "a folder's middle is the folder");
        assert_eq!(place(112.0), 1, "its edges are not");
        assert_eq!(place(205.0), 2);
        assert_eq!(place(900.0), 3, "past the last");
        assert_eq!(drop_among(&[], 5.0, 5.0, true, 1.0), None);
    }

    #[test]
    fn under_an_open_folder_of_a_list_is_its_first_place() {
        let row = |n: usize| RectF::new(0.0, 28.0 * n as f32, 200.0, 28.0);
        let spots = [spot(1, false, 0, false, row(0)), spot(2, true, 1, true, row(1))];
        assert!(matches!(drop_among(&spots, 50.0, 54.0, false, 1.0), Some(Drop::Between(Place { folder: 2, at: 0 }, _))));
        assert!(matches!(drop_among(&spots, 50.0, 30.0, false, 1.0), Some(Drop::Between(Place { folder: TOP, at: 1 }, _))));
    }

    fn labels(entries: &[GlassMenuEntry]) -> Vec<String> {
        entries
            .iter()
            .flat_map(|e| match e {
                GlassMenuEntry::Item { label, enabled, .. } => vec![if *enabled { label.clone() } else { format!("({label})") }],
                GlassMenuEntry::Submenu { label, items, .. } => {
                    std::iter::once(format!("{label} >")).chain(labels(items).into_iter().map(|l| format!("  {l}"))).collect()
                }
                GlassMenuEntry::Section { label } => vec![format!("[{label}]")],
                GlassMenuEntry::Separator => Vec::new(),
            })
            .collect()
    }

    #[test]
    fn a_page_and_a_folder_each_have_their_menu() {
        let t = sonari_strings_in(Language::EnUs);
        let lib = library();
        let page = favorite_menu(t, &lib, 3, Around::default()).unwrap();
        let shown = labels(&page.entries);
        for want in [t.menu_open, t.menu_open_new_tab, t.fav_open_window, t.fav_edit, t.menu_copy_link, t.menu_delete, t.fav_show_all] {
            assert!(shown.iter().any(|l| l == want), "{want} in {shown:?}");
        }
        assert!(!shown.iter().any(|l| l == t.fav_undo), "nothing was deleted");
        let folder = favorite_menu(t, &lib, 2, Around { undo: true, page: true, bar: true }).unwrap();
        let shown = labels(&folder.entries);
        for want in [t.fav_open_all, t.fav_rename, t.fav_add_this, t.fav_sort, t.fav_undo] {
            assert!(shown.iter().any(|l| l == want), "{want} in {shown:?}");
        }
        assert!(favorite_menu(t, &lib, 99, Around::default()).is_none(), "one that is gone has none");
        assert!(labels(&star_menu(t, &lib, 1, true).unwrap().entries)[0].contains(t.fav_added));
    }

    #[test]
    fn a_favorite_can_go_to_any_folder_but_the_one_it_is_in_or_itself() {
        let t = sonari_strings_in(Language::EnUs);
        let lib = library();
        let moves = |id: u64| {
            let menu = favorite_menu(t, &lib, id, Around::default()).unwrap();
            let mut to: Vec<u64> = menu
                .actions
                .iter()
                .filter_map(|(_, a)| match a {
                    Action::Favorite(FavAction::Move { id: of, folder }) if *of == id => Some(*folder),
                    _ => None,
                })
                .collect();
            to.sort_unstable();
            to
        };
        assert_eq!(moves(3), [TOP, 2, 4]);
        assert_eq!(moves(2), [TOP], "a folder goes into neither itself nor what it holds");
        let menu = favorite_menu(t, &lib, 3, Around::default()).unwrap();
        assert!(labels(&menu.entries).iter().any(|l| l.trim() == "(Dev)"), "the one it is in is dimmed");
    }

    #[test]
    fn the_questions_ask_for_what_they_need() {
        let t = sonari_strings_in(Language::PtBr);
        let edit = FavoriteAsk::Edit { id: 1, name: "GitHub".into(), address: "https://github.com/".into() };
        assert_eq!(edit.fields(), ["GitHub", "https://github.com/"]);
        assert_eq!(FavoriteAsk::Rename { id: 2, name: "Dev".into() }.fields(), ["Dev"]);
        let delete = FavoriteAsk::Delete { id: 2, name: "Dev".into(), pages: 2 };
        assert!(delete.fields().is_empty());
        let (title, message, button) = delete.words(t);
        assert!(title.contains("Dev") && message.contains('2') && button == t.menu_delete);
        assert_eq!(folder_url(TOP), "mako://favorites");
        assert_eq!(own_page(&folder_url(12)), Some(OwnPage::Favorites(Some("12"))));
    }
}
