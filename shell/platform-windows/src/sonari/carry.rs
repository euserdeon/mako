//! What is dragged into a Sonari window, and out of it.
//!
//! In: over a page it is the page's (its upload boxes, its editors); on Favorites a link lands
//! where it is let go; between two tabs it opens in a new one, on a tab in that one, and in the
//! address field or on Sonari's own pages in the tab in front. Held over a tab, that tab comes
//! forward, so what is dragged can go on into its page.
//!
//! Out: a page's own pictures, links and words are the engine's to drag. A finished download goes
//! as its file; a favorite, a line of History or of the Reading List, a tile of the Start Page and
//! the address go as a link, which a folder keeps as a shortcut. A favorite moves inside the
//! window by itself (`favorites.rs`) and is dragged this way once it leaves it.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use mako_ui::geom::RectF;
use shell_core::IconBitmap;
use shell_core::sonari::library::{Bookmark, Place};
use shell_core::sonari::links::{Link, file_address, is_shown};
use shell_core::sonari::{display_address, is_own_page};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Ole::{DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE};

use super::downloads_page::PageItem;
use super::downloads_view::{DownloadHit, Part};
use super::favorites::{Drop, entry_of};
use super::group_side::SideLanding;
use super::history_page::{HistoryItem, LinePart};
use super::pages::{Entry, PageHit, SideRow};
use super::together::{Carried, Order, carried, carry, held_at};
use super::{Damage, DownloadState, SonariApp, Surface};
use crate::app_window::{MakoAppWindow, ModalTask};
use crate::ole_drag::{drag_button_is_down, drag_data, dress, link_data, start_ole_file_drag};
use crate::window_drop::{Offer, Phase, Step, answer_step, take_step};

/// How far the pointer goes with the button down before what it holds comes along, in DIPs.
const SLACK: f32 = 5.0;
/// How long something is held over a tab before that tab comes forward.
const DWELL: Duration = Duration::from_millis(500);
/// The most files one drop opens, each in a tab.
const MANY: usize = 15;

/// What can leave a Sonari window under the pointer.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Cargo {
    Link(Link),
    File(PathBuf),
}

#[derive(Clone, Debug)]
struct Lifted {
    cargo: Cargo,
    /// The favorite it is, which only moves when it comes back.
    favorite: Option<u64>,
    /// The tab it is, which goes with its page to another window of Sonari's.
    tab: Option<u64>,
    from: (f32, f32),
}

/// Where what is dragged over the window would land.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Landing {
    Favorite(Drop),
    /// In the tab in front; lit when a part of the window stands for it.
    Front(Option<RectF>),
    /// In tab `n`, lit.
    Tab(usize, RectF),
    /// In a new tab, the `n`th, marked by a line or by the button that makes one.
    NewTab(usize, Drop),
    /// Among the tabs of the sidebar, or in one of the groups there, which show it themselves.
    Side(SideLanding),
}

impl Landing {
    /// What shows where it would land.
    fn mark(&self) -> Option<Drop> {
        match *self {
            Self::Favorite(drop) | Self::NewTab(_, drop) => Some(drop),
            Self::Tab(_, rect) => Some(Drop::Into(0, rect)),
            Self::Front(rect) => rect.map(|rect| Drop::Into(0, rect)),
            Self::Side(_) => None,
        }
    }
}

/// What is dragged over a Sonari window or out of it.
#[derive(Default)]
pub(super) struct Carry {
    /// The button is down on something that can go out.
    lifted: Option<Lifted>,
    /// It moved: dragged as soon as the window is free.
    leaving: Option<Lifted>,
    /// Dragged now, wherever the pointer is.
    away: Option<Lifted>,
    /// That drag is over.
    back: Rc<Cell<bool>>,
    landing: Option<Landing>,
    /// The tab under what is dragged, by its number, and since when.
    dwell: Option<(u64, Instant)>,
    /// A part of the Downloads popover with the button down on it.
    pub(super) download: Option<DownloadHit>,
}

impl Carry {
    /// The button is down on something of Sonari's: the mouse stays the chrome's.
    pub(super) fn holds(&self) -> bool {
        self.lifted.is_some() || self.download.is_some()
    }

    /// The button came up, or the mouse was taken away.
    pub(super) fn let_go(&mut self) {
        self.lifted = None;
        self.download = None;
    }

    /// Where on Favorites something dragged from outside would land.
    pub(super) fn over_favorites(&self) -> Option<Drop> {
        match self.landing {
            Some(Landing::Favorite(drop)) => Some(drop),
            _ => None,
        }
    }

    /// Where on the tabs, or on the address, it would.
    pub(super) fn over_chrome(&self) -> Option<Drop> {
        self.landing.filter(|l| !matches!(l, Landing::Favorite(_))).and_then(|l| l.mark())
    }

    /// Where on the sidebar's tabs and groups it would.
    pub(super) fn over_side(&self) -> Option<SideLanding> {
        match self.landing {
            Some(Landing::Side(side)) => Some(side),
            _ => None,
        }
    }
}

/// Where at `x` something dragged lands among `tabs`, side by side: in one, on its middle half; in
/// a new one before the `n`th, nearer an edge or past the last. `pinned` ones stay first.
pub(super) fn landing_on_tabs(tabs: &[RectF], x: f32, pinned: usize, s: f32) -> Landing {
    if let Some(n) = tabs.iter().position(|r| (0.25..=0.75).contains(&((x - r.x) / r.width.max(1.0)))) {
        return Landing::Tab(n, tabs[n]);
    }
    landing_between_tabs(tabs, x, pinned, s)
}

/// The same for a tab, which only goes between two.
fn landing_between_tabs(tabs: &[RectF], x: f32, pinned: usize, s: f32) -> Landing {
    let n = tabs.iter().filter(|r| r.center_x() < x).count().max(pinned.min(tabs.len()));
    let thick = (2.0 * s).round().max(2.0);
    let line = match (n.checked_sub(1).and_then(|before| tabs.get(before)), tabs.get(n)) {
        (Some(before), after) => {
            let edge = after.map_or(before.right() + thick, |after| (before.right() + after.x) * 0.5);
            RectF::new((edge - thick * 0.5).round(), before.y, thick, before.height)
        }
        (None, Some(first)) => RectF::new((first.x - thick * 0.5).round().max(0.0), first.y, thick, first.height),
        (None, None) => RectF::new(x.round(), 0.0, 0.0, 0.0),
    };
    Landing::NewTab(n, Drop::Between(Place { folder: 0, at: n }, line))
}

/// Runs a drag out of the window until it is let go. Nothing happens when the button is up
/// already: it would be let go right there, on whatever is under the pointer.
fn drag_out(lifted: &Lifted, picture: Option<&(IconBitmap, (i32, i32))>) {
    if !drag_button_is_down() {
        return;
    }
    match &lifted.cargo {
        // The file stays where it is: what takes it gets a copy.
        Cargo::File(path) => {
            let _ = start_ole_file_drag(std::slice::from_ref(path), true);
        }
        Cargo::Link(link) => {
            let Ok(data) = link_data(link) else {
                return;
            };
            if let Some((picture, hot)) = picture {
                dress(&data, picture, *hot);
            }
            let moves = if lifted.favorite.is_some() { DROPEFFECT_MOVE } else { DROPEFFECT_NONE };
            let _ = drag_data(&data, DROPEFFECT_COPY | DROPEFFECT_LINK | moves);
        }
    }
}

impl SonariApp {
    // In.

    /// Something is dragged over the window: says what letting go there would do, and does it once
    /// it is let go.
    pub(super) fn dragged_over(&mut self, window: &mut MakoAppWindow) -> Option<isize> {
        let mut step = take_step()?;
        // Nothing is dropped in a locked window.
        if self.is_locked() {
            return None;
        }
        let (x, y) = (step.at.0 as f32, step.at.1 as f32);
        let here = !matches!(step.phase, Phase::Leave);
        if here && self.page_takes_drags(x, y) {
            self.landing_is(None);
            self.carry.dwell = None;
            step.effect = self.web.drag_over_page(&step);
        } else {
            self.web.drag_left_page();
            if here {
                self.dwell_on_tab(window, x, y);
            } else {
                self.carry.dwell = None;
            }
            let landing = if here { self.landing_for(&step.offer, x, y) } else { None };
            let dropped = step.phase == Phase::Drop;
            self.landing_is(landing.filter(|_| !dropped));
            step.effect = match landing {
                None => DROPEFFECT_NONE,
                Some(_) if self.carry.away.as_ref().is_some_and(|a| a.favorite.is_some()) && step.effect.contains(DROPEFFECT_MOVE) => DROPEFFECT_MOVE,
                Some(_) => step.copies(),
            };
            if let Some(landing) = landing.filter(|_| dropped && step.effect != DROPEFFECT_NONE) {
                self.carry.dwell = None;
                self.land(window, landing, &step);
            }
        }
        answer_step(step);
        if self.damage != Damage::Clean || self.list_dirty {
            self.paint(window);
        }
        Some(1)
    }

    /// A tab of another window is held over this one, or no longer is: shows where it would go.
    /// Answers with its place and one, or 0 where it takes none.
    pub(super) fn tab_held_over(&mut self, window: &mut MakoAppWindow) -> isize {
        let landing = held_at().and_then(|(x, y)| {
            let (left, top) = window.client_to_screen(0.0, 0.0);
            self.landing_for_tab((x - left) as f32, (y - top) as f32)
        });
        self.landing_is(landing);
        if self.damage != Damage::Clean || self.list_dirty {
            self.paint(window);
        }
        match landing {
            Some(Landing::NewTab(n, _)) => n as isize + 1,
            _ => 0,
        }
    }

    /// Where a tab of another window would go at `(x, y)`: on this one's toolbar and tabs.
    fn landing_for_tab(&self, x: f32, y: f32) -> Option<Landing> {
        let above = RectF::new(0.0, 0.0, self.width as f32, self.layout.page.y);
        if self.front_sheet().is_some() || !self.layout.has_chrome() || !above.contains(x, y) {
            return None;
        }
        let button = self.layout.new_tab;
        let row = self.tab_row();
        if button.contains(x, y) || self.layout.tabs.is_empty() {
            return Some(Landing::NewTab(self.tabs.len(), Drop::Into(0, button)));
        }
        Some(landing_between_tabs(&self.layout.tabs, x.clamp(row.x, row.right()), self.tabs.pinned_count(), self.scale))
    }

    /// The tab under the pointer when it is one that can come here with its page: of this window,
    /// or of another like it.
    fn tab_carried(&self) -> Option<Carried> {
        carried().filter(|tab| self.shared.is_like(tab.window, &self.kin()))
    }

    /// A tab let go here goes to the `n`th place, from wherever it was.
    fn land_tab(&mut self, window: &mut MakoAppWindow, carried: Carried, n: usize) {
        if carried.window != window.hwnd() {
            self.shared.order(Order::Fetch { from: carried.window, tab: carried.tab, window: window.hwnd(), at: n, side: None });
            return;
        }
        if let Some(now) = self.tabs.index_of(carried.tab)
            // Its own place is counted among those before.
            && self.tabs.move_tab(now, if n > now { n - 1 } else { n })
        {
            self.animate_next = true;
            self.relayout();
            self.persist(window);
            self.damage.mark(Damage::Full);
        }
    }

    /// Whether what is dragged over `(x, y)` is the page's, with nothing of Sonari's over it.
    fn page_takes_drags(&self, x: f32, y: f32) -> bool {
        self.surface() == Surface::Web
            && self.front_sheet().is_none()
            && !self.is_covered(x, y)
            && !self.forms.panel_at(x, y)
            && !self.identity.geom.as_ref().is_some_and(|g| g.panel.contains(x, y))
            && !self.find_geom.as_ref().is_some_and(|g| g.contains(x, y))
            && self.web.takes_drags_at(x as i32, y as i32)
    }

    fn landing_is(&mut self, landing: Option<Landing>) {
        if self.carry.landing != landing {
            self.carry.landing = landing;
            self.list_dirty = true;
            self.damage.mark(Damage::Redraw);
        }
    }

    /// The tabs side by side, wherever the layout has them.
    fn tab_row(&self) -> RectF {
        self.layout.tab_strip.unwrap_or(self.layout.toolbar)
    }

    /// Held over a tab, that tab comes forward.
    fn dwell_on_tab(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) {
        let on_row = self.layout.tabs.iter().position(|r| r.contains(x, y)).filter(|_| !self.is_covered(x, y));
        // On the sidebar a tab is dragged among the others, which stay where they are.
        let on_side = || self.side_tab_at(x, y).filter(|_| carried().is_none());
        let over = on_row.and_then(|n| self.tabs.all().get(n)).map(|t| t.id).or_else(on_side);
        let since = self.carry.dwell.filter(|d| Some(d.0) == over).map(|d| d.1);
        self.carry.dwell = over.map(|id| (id, since.unwrap_or_else(Instant::now)));
        if let Some(id) = over.filter(|_| since.is_some_and(|at| at.elapsed() >= DWELL))
            && self.tabs.active_id() != Some(id)
            && let Some(n) = self.tabs.index_of(id)
        {
            self.select_tab(window, n);
        }
    }

    /// Where `offer` would land at `(x, y)`, outside a page.
    fn landing_for(&self, offer: &Offer, x: f32, y: f32) -> Option<Landing> {
        let away = self.carry.away.as_ref();
        if self.front_sheet().is_some() || self.forms.panel_at(x, y) {
            return None;
        }
        let favorite = away.and_then(|a| a.favorite);
        if (favorite.is_some() || offer.link.is_some())
            && let Some(drop) = self.drop_for(favorite, x, y)
        {
            return Some(Landing::Favorite(drop));
        }
        let opens = offer.link.is_some() || offer.text.is_some() || offer.files.iter().any(|f| shown(f));
        if !opens || self.is_covered(x, y) || !self.layout.has_chrome() && y < self.layout.page.y {
            return None;
        }
        if self.layout.address.contains(x, y) {
            return Some(Landing::Front(Some(self.layout.address)));
        }
        if let Some(button) = Some(self.layout.new_tab).filter(|r| r.contains(x, y)) {
            return Some(Landing::NewTab(self.tabs.len(), Drop::Into(0, button)));
        }
        let here = self.tab_carried().filter(|c| self.tabs.get(c.tab).is_some());
        if let Some(side) = self.side_landing(here.map(|c| c.tab), x, y) {
            return Some(Landing::Side(side));
        }
        // This window's only one has nowhere to go in it: its address does.
        if self.tab_carried().is_some_and(|c| self.tabs.len() > 1 || self.tabs.index_of(c.tab).is_none()) {
            return self.landing_for_tab(x, y);
        }
        let row = self.tab_row();
        let among = self.layout.tab_strip.is_some() || self.layout.tabs.iter().any(|r| r.contains(x, y));
        if among && row.contains(x, y) && !self.layout.tabs.is_empty() {
            return Some(landing_on_tabs(&self.layout.tabs, x, self.tabs.pinned_count(), self.scale));
        }
        // What was picked up on one of Sonari's pages and let go there again stays as it was.
        let own_page = self.layout.page.contains(x, y) && self.surface() != Surface::Web && !self.layout.sidebar.is_some_and(|r| r.contains(x, y));
        (own_page && away.is_none()).then_some(Landing::Front(None))
    }

    /// The addresses in what was let go: its link, its files, or what its words mean.
    fn addresses_in(&self, offer: &Offer) -> Vec<String> {
        if let Some(link) = &offer.link {
            return vec![link.url.clone()];
        }
        let files: Vec<String> = offer.files.iter().filter(|f| shown(f)).take(MANY).map(|f| file_address(&f.to_string_lossy())).collect();
        if !files.is_empty() {
            return files;
        }
        offer.text.as_deref().and_then(|words| self.settings().resolve_input(words)).into_iter().collect()
    }

    fn land(&mut self, window: &mut MakoAppWindow, landing: Landing, step: &Step) {
        if let Landing::Favorite(drop) = landing {
            self.land_on_favorites(drop, &step.offer);
            return;
        }
        if let Landing::Side(side) = landing {
            match self.tab_carried() {
                Some(c) if c.window == window.hwnd() => self.land_on_side(window, &[c.tab], side),
                Some(c) => self.shared.order(Order::Fetch { from: c.window, tab: c.tab, window: window.hwnd(), at: usize::MAX, side: Some(side) }),
                None => {
                    let urls = self.addresses_in(&step.offer);
                    self.open_on_side(urls.into_iter(), side);
                    self.persist(window);
                }
            }
            return;
        }
        let carried = self.tab_carried().filter(|c| self.tabs.len() > 1 || c.window != window.hwnd());
        if let (Landing::NewTab(n, _), Some(tab)) = (landing, carried) {
            self.land_tab(window, tab, n);
            return;
        }
        let mut urls = self.addresses_in(&step.offer).into_iter();
        let Some(first) = urls.next() else {
            return;
        };
        let next = match landing {
            Landing::Front(_) => {
                self.open_entry(window, &first, false);
                self.tabs.active_index() + 1
            }
            Landing::Tab(n, _) => {
                let Some(id) = self.tabs.all().get(n).map(|t| t.id) else {
                    return;
                };
                self.tabs.select(n);
                self.navigate(window, id, &first);
                self.focus_page(window);
                n + 1
            }
            Landing::NewTab(n, _) => {
                self.open_tab_at(window, &first, n, true);
                n + 1
            }
            Landing::Favorite(_) | Landing::Side(_) => return,
        };
        for (n, url) in (next..).zip(urls) {
            self.open_tab_at(window, &url, n, false);
        }
        window.focus_and_restore();
        self.persist(window);
        self.damage.mark(Damage::Full);
    }

    /// Opens `url` in a new tab, the `n`th.
    pub(super) fn open_tab_at(&mut self, window: &mut MakoAppWindow, url: &str, n: usize, front: bool) {
        let id = self.open_tab(window, url, front);
        if let Some(now) = self.tabs.all().iter().position(|t| t.id == id)
            && self.tabs.move_tab(now, n.min(self.tabs.len().saturating_sub(1)))
        {
            self.relayout();
        }
        if front {
            self.focus_page(window);
        }
    }

    /// A link let go on Favorites is one from then on, there; one that already was moves.
    fn land_on_favorites(&mut self, drop: Drop, offer: &Offer) {
        let place = match drop {
            Drop::Into(folder, _) => Place { folder, at: usize::MAX },
            Drop::Between(place, _) => place,
        };
        let known = self.carry.away.as_ref().and_then(|a| a.favorite);
        let changed = if let Some(id) = known {
            self.library.move_favorite(id, place)
        } else if let Some(link) = &offer.link {
            let title = if link.title.is_empty() { display_address(&link.url) } else { link.title.clone() };
            match self.library.favorite_of(&link.url).map(|b| b.id) {
                Some(id) => self.library.move_favorite(id, place),
                None => self.library.add_favorite(Bookmark::page(&title, &link.url), place).is_some(),
            }
        } else {
            false
        };
        if changed {
            self.favorites_changed();
        }
        self.list_dirty = true;
        self.damage.mark(Damage::Full);
    }

    // Out.

    fn lift(&mut self, window: &MakoAppWindow, cargo: Cargo, tab: Option<u64>, x: f32, y: f32) {
        self.carry.lifted = Some(Lifted { cargo, favorite: None, tab, from: (x, y) });
        window.capture_pointer();
    }

    /// The button went down on `hit`, of Sonari's own pages or of the sidebar.
    pub(super) fn lift_from_page(&mut self, window: &MakoAppWindow, hit: PageHit, x: f32, y: f32) {
        if let Some(cargo) = self.cargo_of(hit) {
            let tab = self.tab_of(hit);
            self.lift(window, cargo, tab, x, y);
        }
    }

    /// Whether tab `id` leaves as a link, which others can take too: Sonari's own pages do not.
    pub(super) fn goes_as_link(&self, id: u64) -> bool {
        self.tabs.get(id).is_some_and(|t| link_to(&t.url, &t.title).is_some())
    }

    /// The tab of the set in front whose line on the sidebar is at `(x, y)`.
    fn side_tab_at(&self, x: f32, y: f32) -> Option<u64> {
        let (geom, lines) = self.surfaces.sidebar.as_ref()?;
        match geom.hit(x, y, lines)? {
            PageHit::Side(n) | PageHit::SideClose(n) | PageHit::SideSound(n) => match lines.get(n)?.row {
                SideRow::Tab { id, .. } => self.tabs.index_of(id).map(|_| id),
                _ => None,
            },
            _ => None,
        }
    }

    /// The tab that `hit` stands for.
    fn tab_of(&self, hit: PageHit) -> Option<u64> {
        let n = match hit {
            PageHit::OverviewTab(n) => n,
            PageHit::Side(n) => match self.side_row(n)? {
                SideRow::Tab { id, .. } => return Some(id),
                _ => return None,
            },
            _ => return None,
        };
        self.tabs.all().get(n).map(|t| t.id)
    }

    /// The button went down on the address, which stands for the page in front.
    pub(super) fn lift_address(&mut self, window: &MakoAppWindow, x: f32, y: f32) {
        let link = self.tabs.active().and_then(|t| link_to(&t.url, &t.title));
        if let Some(link) = link {
            // Of a window's only tab, which no row shows, it stands for the tab itself.
            let tab = self.tabs.active_id().filter(|_| self.tabs.len() == 1);
            self.lift(window, Cargo::Link(link), tab, x, y);
        }
    }

    /// The button went down on a part of the Downloads popover: what it does waits for the button
    /// to come up there, since the file can also be dragged away.
    pub(super) fn press_download(&mut self, window: &MakoAppWindow, hit: DownloadHit, x: f32, y: f32) {
        self.carry.download = Some(hit);
        window.capture_pointer();
        if let DownloadHit::Item(id, Part::Body) = hit
            && let Some(cargo) = self.library.downloads.get(id).and_then(finished_file)
        {
            self.lift(window, cargo, None, x, y);
        }
    }

    fn cargo_of(&self, hit: PageHit) -> Option<Cargo> {
        let link = |url: &str, title: &str| link_to(url, title).map(Cargo::Link);
        match hit {
            PageHit::Start(section, n) => {
                let data = self.start_data();
                let entry = data.entry(section, n).filter(|e| e.folder.is_none())?;
                link(&entry.url, &entry.title)
            }
            PageHit::Side(n) => match self.surfaces.sidebar.as_ref()?.1.get(n)?.row {
                SideRow::Tab { id, .. } => self.tabs.get(id).and_then(|t| link(&t.url, &t.title)),
                SideRow::Item(list, n) => {
                    let url = self.side_url(list, n)?;
                    let title = self.title_known(&url);
                    link(&url, &title)
                }
                _ => None,
            },
            PageHit::OverviewTab(n) => self.tabs.all().get(n).and_then(|t| link(&t.url, &t.title)),
            PageHit::History(item @ HistoryItem::Line(_, LinePart::Body)) => {
                let url = self.history_line_url(item)?;
                let title = self.title_known(&url);
                link(&url, &title)
            }
            PageHit::Download(PageItem::Item(id, Part::Body)) => self.library.downloads.items.iter().find(|d| d.id == id).and_then(finished_file),
            _ => None,
        }
    }

    /// What the page at `url` was called when it was last seen.
    fn title_known(&self, url: &str) -> String {
        let library = &self.library;
        let seen = library.history.iter().find(|v| v.url == url).map(|v| &v.title);
        seen.or_else(|| library.reading_list.iter().find(|r| r.url == url).map(|r| &r.title)).cloned().unwrap_or_default()
    }

    /// The pointer moved. True when what it holds leaves with it, by a drag of Windows' own.
    pub(super) fn carry_moved(&mut self, window: &MakoAppWindow, x: f32, y: f32) -> bool {
        let slack = SLACK * self.scale;
        let far = |from: (f32, f32)| (x - from.0).abs() > slack || (y - from.1).abs() > slack;
        if let Some(lifted) = self.carry.lifted.take_if(|l| far(l.from)) {
            self.carry.leaving = Some(lifted);
        } else if let Some(held) = self.fav_held.filter(|h| h.moved)
            && !RectF::new(0.0, 0.0, self.width as f32, self.height as f32).contains(x, y)
            && let Some(link) = self.library.favorite(held.id).filter(|b| !b.is_folder()).and_then(|b| link_to(&b.url, &b.label()))
        {
            self.drop_nothing();
            self.carry.leaving = Some(Lifted { cargo: Cargo::Link(link), favorite: Some(held.id), tab: None, from: held.from });
        } else {
            return false;
        }
        self.carry.let_go();
        if let Some(menu) = self.fav_menu.as_mut() {
            menu.pressed = None;
        }
        self.pressed = None;
        self.page_pressed = None;
        self.buttons.set_pressed(None);
        self.hovered = None;
        self.page_hover = None;
        self.blur_address();
        window.release_pointer();
        self.list_dirty = true;
        self.damage.mark(Damage::Full);
        true
    }

    /// The drag that waits for the window to be free, which it runs in.
    pub(super) fn carry_modal(&mut self, window: HWND) -> Option<ModalTask> {
        let lifted = self.carry.leaving.take()?;
        let picture = self.carry_picture(&lifted);
        let back = Rc::clone(&self.carry.back);
        self.carry.away = Some(lifted.clone());
        let tab = lifted.tab.map(|tab| Carried { window, tab });
        Some(Box::new(move || {
            carry(tab);
            drag_out(&lifted, picture.as_ref());
            carry(None);
            back.set(true);
            Some(Box::new(|window, handler| {
                let _ = handler.take_deferred_modal(window);
            }))
        }))
    }

    /// The drag out of the window is over, wherever it was let go.
    pub(super) fn carry_done(&mut self) -> bool {
        let done = self.carry.back.take();
        if done {
            self.carry.away = None;
            self.carry.dwell = None;
            self.landing_is(None);
        }
        done
    }

    /// The picture a link goes with, and where in it the pointer is. A file has the one Windows
    /// gives it.
    fn carry_picture(&mut self, lifted: &Lifted) -> Option<(IconBitmap, (i32, i32))> {
        let Cargo::Link(link) = &lifted.cargo else {
            return None;
        };
        let entry = match lifted.favorite.and_then(|id| self.library.favorite(id)) {
            Some(item) => entry_of(item),
            None => Entry::new(&link.title, &link.url),
        };
        self.seek_icon(&link.url);
        let ghost = self.draw_entry_ghost(&entry, true);
        let pixels = self.ghost_pixels[..ghost.width * ghost.height].to_vec();
        // Under the pointer and a little to its right: where it would land stays in sight.
        let hot = (ghost.pad - 10.0 * self.scale, ghost.pad - 6.0 * self.scale);
        Some((IconBitmap::new(ghost.width as u32, ghost.height as u32, pixels), (hot.0.round() as i32, hot.1.round() as i32)))
    }
}

/// The page at `url`, when another program can go there too.
fn link_to(url: &str, title: &str) -> Option<Link> {
    let known = shell_core::sonari::links::address_in(url).is_some() && !is_own_page(url);
    known.then(|| Link { url: url.to_string(), title: title.trim().to_string() })
}

/// The file of a download that is done, while it is still there.
fn finished_file(item: &shell_core::sonari::downloads::Download) -> Option<Cargo> {
    let path = PathBuf::from(&item.path);
    let there = item.state == DownloadState::Completed && !item.missing && (super::opener::is_far(&path) || path.is_file());
    there.then_some(Cargo::File(path))
}

fn shown(file: &Path) -> bool {
    file.file_name().is_some_and(|name| is_shown(&name.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs() -> Vec<RectF> {
        (0..3).map(|n| RectF::new(10.0 + 100.0 * n as f32, 40.0, 100.0, 30.0)).collect()
    }

    #[test]
    fn a_link_lands_in_a_tab_or_between_two() {
        let tabs = tabs();
        let at = |x: f32, pinned: usize| landing_on_tabs(&tabs, x, pinned, 1.0);
        assert_eq!(at(60.0, 0), Landing::Tab(0, tabs[0]));
        assert_eq!(at(235.0, 0), Landing::Tab(2, tabs[2]));
        let new = |landing: Landing| match landing {
            Landing::NewTab(n, Drop::Between(_, line)) => (n, line.x, line.y, line.height),
            other => panic!("{other:?}"),
        };
        assert_eq!(new(at(12.0, 0)), (0, 9.0, 40.0, 30.0));
        assert_eq!(new(at(108.0, 0)), (1, 109.0, 40.0, 30.0));
        assert_eq!(new(at(113.0, 0)), (1, 109.0, 40.0, 30.0), "the same gap from its other side");
        assert_eq!(new(at(900.0, 0)).0, 3, "past the last is after it");
        assert_eq!(new(at(12.0, 2)).0, 2, "never among the pinned ones");
    }

    #[test]
    fn a_tab_of_another_window_only_goes_between_two() {
        let tabs = tabs();
        for (x, place) in [(12.0, 0), (55.0, 0), (65.0, 1), (235.0, 2), (290.0, 3)] {
            let Landing::NewTab(n, Drop::Between(..)) = landing_between_tabs(&tabs, x, 0, 1.0) else {
                panic!("never in one, at {x}");
            };
            assert_eq!(n, place, "at {x}");
        }
    }

    #[test]
    fn a_line_over_no_tabs_is_not_seen() {
        let Landing::NewTab(0, Drop::Between(_, line)) = landing_on_tabs(&[], 50.0, 0, 1.0) else {
            panic!("it is the first");
        };
        assert_eq!((line.width, line.height), (0.0, 0.0));
    }

    #[test]
    fn only_pages_others_can_open_leave_as_links() {
        assert!(link_to("https://a.com/", " A ").is_some_and(|l| l.title == "A"));
        assert_eq!(link_to("mako://history", "History"), None);
        assert_eq!(link_to("about:blank", ""), None);
        assert_eq!(link_to("javascript:void(0)", ""), None);
    }
}
