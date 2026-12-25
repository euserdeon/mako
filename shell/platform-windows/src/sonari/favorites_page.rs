//! Sonari's Favorites page (`mako://favorites`, also `chrome://bookmarks`): one folder at a time,
//! with the way back to the first, a search through all of them, and everything that can be done
//! to one. A folder has an address of its own (`mako://favorites/12`). Lines are dragged to put
//! them in order, onto a folder, or onto the path above.

use std::collections::HashMap;

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::text::FontFace;
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use mako_ui::widgets::text_field::{SearchFieldLook, TextField, draw_search_field};
use shell_core::sonari::display_address;
use shell_core::sonari::library::{Library, TOP};
use shell_core::{IconBitmap, SonariStrings};
use shell_ui::AnchorPlacement;

use super::favorites::{Around, Drop, FavAction, entry_of, folder_menu, holds};
use super::glide::Scrolls;
use super::menus::Builder;
use super::scene::Scene;
use super::{Damage, SonariApp};
use crate::app_window::{MakoAppWindow, WinModifiers};

const COLUMN: f32 = 820.0;
/// A line, in DIPs.
const LINE_H: f32 = 40.0;
/// Lines placed past each edge of the page, so a quick scroll never shows a gap.
const OVERSCAN: usize = 4;

/// Something clickable on the Favorites page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum FavItem {
    Search,
    AddPage,
    NewFolder,
    /// Sorting, importing and the rest.
    More,
    /// What was deleted comes back.
    Undo,
    /// A folder of the path to the one shown.
    Crumb(u64),
    Line(usize),
    /// A line's "…".
    LineMore(usize),
}

/// The lines as shown: a folder's own, or what a search found wherever it is.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Listing {
    pub folder: u64,
    pub searching: bool,
    /// Each one's number, and for one found by a search the folder it is in.
    pub rows: Vec<(u64, String)>,
}

impl Listing {
    pub(super) fn new(library: &Library, folder: u64, words: &str) -> Self {
        let words = words.trim();
        let rows = if words.is_empty() {
            library.favorites_in(folder).unwrap_or_default().iter().map(|b| (b.id, String::new())).collect()
        } else {
            library.search_favorites(words).into_iter().map(|(b, place)| (b.id, place)).collect()
        };
        Self { folder, searching: !words.is_empty(), rows }
    }
}

/// What the page's header says, which its places follow.
pub(super) struct Captions<'a> {
    pub add: &'a str,
    pub new_folder: &'a str,
    /// Something was deleted: the words of the button that brings it back.
    pub undo: Option<&'a str>,
    /// The folders from the first to the one shown, when it is not the first.
    pub path: Vec<(u64, String)>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct PageGeom {
    pub listing: Listing,
    title: RectF,
    summary: RectF,
    add: RectF,
    new_folder: RectF,
    more: RectF,
    undo: Option<RectF>,
    search: RectF,
    crumbs: Vec<(u64, RectF)>,
    /// The lines on the page: which one, and where.
    pub shown: Vec<(usize, RectF)>,
    empty: Option<RectF>,
    content: RectF,
    /// Where the lines begin, before any scroll, below the page's top.
    list_top: f32,
    pub height: f32,
    scale: f32,
}

pub(super) fn geometry(area: RectF, s: f32, listing: Listing, scroll: f32, mut width_of: impl FnMut(&str) -> f32, captions: &Captions<'_>) -> PageGeom {
    let column = (COLUMN * s).min(area.width - 48.0 * s).max(260.0 * s);
    let left = (area.x + (area.width - column) * 0.5).round();
    let mut y = area.y + 30.0 * s - scroll;
    let mut g = PageGeom { content: area, scale: s, ..PageGeom::default() };
    let h = (30.0 * s).round();
    g.more = RectF::new(left + column - h, y + 4.0 * s, h, h);
    let mut right = g.more.x - 8.0 * s;
    let mut button = |caption: &str, width_of: &mut dyn FnMut(&str) -> f32| {
        let w = (width_of(caption) + 28.0 * s).round();
        let r = RectF::new(right - w, y + 4.0 * s, w, h);
        right = r.x - 8.0 * s;
        r
    };
    g.new_folder = button(captions.new_folder, &mut width_of);
    g.add = button(captions.add, &mut width_of);
    g.undo = captions.undo.map(|caption| button(caption, &mut width_of));
    g.title = RectF::new(left, y, (right - left).max(60.0 * s), 36.0 * s);
    y += 38.0 * s;
    g.summary = RectF::new(left, y, column, 20.0 * s);
    y += 32.0 * s;
    g.search = RectF::new(left, y, column, (34.0 * s).round());
    y += 34.0 * s + 14.0 * s;
    if !captions.path.is_empty() && !listing.searching {
        let mut x = left;
        for (id, name) in &captions.path {
            // One that does not fit is cut, and there is no room for the ones after it.
            let w = (width_of(name) + 20.0 * s).min(200.0 * s).min(left + column - x);
            if w < 30.0 * s {
                break;
            }
            g.crumbs.push((*id, RectF::new(x, y, w, (26.0 * s).round())));
            x += w + 16.0 * s;
        }
        y += 34.0 * s;
    }
    let row_h = (LINE_H * s).round();
    g.list_top = y + scroll - area.y;
    let n = listing.rows.len();
    if n == 0 {
        let e = RectF::new(left, y + 30.0 * s, column, 180.0 * s);
        g.empty = Some(e);
        y = e.bottom();
    } else {
        let first = (((area.y - y) / row_h).floor().max(0.0) as usize).saturating_sub(OVERSCAN);
        let last = ((((area.bottom() - y) / row_h).ceil().max(0.0)) as usize + OVERSCAN).min(n);
        for k in first.min(n)..last {
            g.shown.push((k, RectF::new(left, (y + row_h * k as f32).round(), column, row_h)));
        }
        y += row_h * n as f32;
    }
    g.height = y + scroll - area.y + 40.0 * s;
    g.listing = listing;
    g
}

impl PageGeom {
    fn line_more(&self, row: RectF) -> RectF {
        let side = (26.0 * self.scale).round();
        RectF::new(row.right() - 8.0 * self.scale - side, (row.center_y() - side * 0.5).round(), side, side)
    }

    pub(super) fn hit(&self, x: f32, y: f32) -> Option<FavItem> {
        if !self.content.contains(x, y) {
            return None;
        }
        for (item, rect) in [(FavItem::More, self.more), (FavItem::NewFolder, self.new_folder), (FavItem::AddPage, self.add), (FavItem::Search, self.search)] {
            if rect.contains(x, y) {
                return Some(item);
            }
        }
        if self.undo.is_some_and(|r| r.contains(x, y)) {
            return Some(FavItem::Undo);
        }
        if let Some((id, _)) = self.crumb_at(x, y) {
            return Some(FavItem::Crumb(id));
        }
        let &(n, rect) = self.shown.iter().find(|(_, r)| r.contains(x, y))?;
        Some(if self.line_more(rect).contains(x, y) { FavItem::LineMore(n) } else { FavItem::Line(n) })
    }

    /// The folder of the path under `(x, y)`, and where it is.
    pub(super) fn crumb_at(&self, x: f32, y: f32) -> Option<(u64, RectF)> {
        self.crumbs.iter().find(|(_, r)| r.contains(x, y)).copied()
    }

    /// The scroll that has line `n` in sight, from `scroll`.
    fn reveal(&self, n: usize, scroll: f32) -> f32 {
        let row_h = (LINE_H * self.scale).round();
        let top = self.list_top + row_h * n as f32;
        let margin = 12.0 * self.scale;
        // The first line brings the page's header with it.
        if n == 0 {
            return 0.0;
        }
        scroll.min(top - margin).max(top + row_h + margin - self.content.height).max(0.0)
    }
}

/// The page while it is there: its search, where it is scrolled, the line the keyboard is on,
/// what it says under its title, and the folders seen before and after this one.
pub(super) struct FavPage {
    pub search: TextField,
    pub search_focused: bool,
    pub scroll: f32,
    pub focus: Option<u64>,
    pub status: Option<String>,
    /// The tab whose steps these are.
    tab: Option<u64>,
    back: Vec<u64>,
    forward: Vec<u64>,
}

impl Default for FavPage {
    fn default() -> Self {
        Self {
            search: TextField::new("", 200),
            search_focused: false,
            scroll: 0.0,
            focus: None,
            status: None,
            tab: None,
            back: Vec::new(),
            forward: Vec::new(),
        }
    }
}

impl FavPage {
    /// The page comes forward: no search, from its top.
    pub(super) fn arrive(&mut self) {
        self.search = TextField::new("", 200);
        self.search_focused = false;
        self.scroll = 0.0;
        self.focus = None;
        self.status = None;
    }

    /// The tab in front is `tab`: the steps of another one are not its own.
    pub(super) fn on_tab(&mut self, tab: Option<u64>) {
        if self.tab != tab {
            self.tab = tab;
            self.back.clear();
            self.forward.clear();
        }
    }

    /// Leaves `folder` for another one chosen there.
    pub(super) fn leave(&mut self, folder: u64) {
        self.back.push(folder);
        self.forward.clear();
    }

    /// Whether `tab` has a folder to go back or forward to.
    pub(super) fn can(&self, tab: u64, forward: bool) -> bool {
        self.tab == Some(tab) && !if forward { &self.forward } else { &self.back }.is_empty()
    }

    /// The folder before (or after) `now`, skipping those that are gone.
    pub(super) fn step(&mut self, now: u64, forward: bool, there: impl Fn(u64) -> bool) -> Option<u64> {
        let (from, to) = if forward { (&mut self.forward, &mut self.back) } else { (&mut self.back, &mut self.forward) };
        while let Some(folder) = from.pop() {
            if folder != now && there(folder) {
                to.push(now);
                return Some(folder);
            }
        }
        None
    }
}

pub(super) struct PageView<'a> {
    pub geom: &'a PageGeom,
    pub library: &'a Library,
    pub title: String,
    pub path: Vec<(u64, String)>,
    /// What it holds, or what was last done.
    pub summary: String,
    pub said: bool,
    pub hovered: Option<FavItem>,
    pub focus: Option<u64>,
    /// The line being dragged, and where it would land.
    pub held: Option<u64>,
    pub over: Option<Drop>,
    pub search: &'a TextField,
    pub search_focused: bool,
    pub icons: &'a HashMap<String, IconBitmap>,
    pub strings: &'a SonariStrings,
}

impl Scene {
    pub(super) fn draw_favorites_page(&mut self, canvas: &mut Canvas<'_>, area: RectF, view: &PageView<'_>, palette: &Palette, s: f32) {
        let t = view.strings;
        let g = view.geom;
        let mut canvas = canvas.with_clip(ClipRect::from_rect_f(area));
        let size = (Typography::BODY * s).round();
        self.text.draw_text_in_rect(&mut canvas, &view.title, g.title, FontFace::Semibold, (28.0 * s).round(), palette.primary);
        self.text.draw_text_in_rect(&mut canvas, &view.summary, g.summary, FontFace::Regular, size, if view.said { palette.blue } else { palette.secondary });
        let undo = g.undo.map(|r| (FavItem::Undo, r, t.fav_undo));
        for (item, rect, caption) in [(FavItem::AddPage, g.add, t.fav_add_page), (FavItem::NewFolder, g.new_folder, t.fav_new_folder)].into_iter().chain(undo) {
            let over = view.hovered == Some(item);
            canvas.fill_rounded_rect(rect, (rect.height * 0.5).round(), with_alpha(palette.primary, if over { 0.13 } else { 0.07 }));
            self.text.draw_text_centered(&mut canvas, caption, rect, FontFace::Regular, size, palette.primary);
        }
        let over = view.hovered == Some(FavItem::More);
        canvas.fill_rounded_rect(g.more, (g.more.height * 0.5).round(), with_alpha(palette.primary, if over { 0.13 } else { 0.07 }));
        self.dots(&mut canvas, g.more, palette.primary, s);
        draw_search_field(
            &mut canvas,
            &mut self.text,
            &mut self.icons,
            g.search,
            view.search,
            t.fav_search,
            SearchFieldLook { focused: view.search_focused, ..SearchFieldLook::default() },
            palette,
            s,
        );
        let last = g.crumbs.len().saturating_sub(1);
        for (n, ((id, rect), (_, name))) in g.crumbs.iter().zip(&view.path).enumerate() {
            let here = n == last;
            if view.hovered == Some(FavItem::Crumb(*id)) && !here {
                canvas.fill_rounded_rect(*rect, (rect.height * 0.5).round(), with_alpha(palette.primary, 0.08));
            }
            let text = RectF::new(rect.x + 10.0 * s, rect.y, rect.width - 14.0 * s, rect.height);
            let (face, ink) = if here { (FontFace::Semibold, palette.primary) } else { (FontFace::Regular, palette.secondary) };
            self.text.draw_text_in_rect(&mut canvas, name, text, face, size, ink);
            if !here {
                let mask = self.glyphs.mask(cup::CHEVRON_RIGHT, (9.0 * s).round() as u32);
                canvas.blit_centered_mask(mask, rect.right() + 8.0 * s, rect.center_y(), palette.secondary);
            }
        }
        if let Some(empty) = g.empty {
            super::marks::star(&mut canvas, empty.center_x(), empty.y + 50.0 * s, 34.0 * s, 4.5 * s, 0.0, with_alpha(palette.blue, 0.85), |_, _| 0.0);
            let (title, detail) = if g.listing.searching {
                (t.fav_no_match, None)
            } else if g.listing.folder != TOP {
                (t.fav_folder_empty, None)
            } else {
                (t.fav_empty, Some(t.fav_empty_detail))
            };
            self.text.draw_text_centered(&mut canvas, title, RectF::new(empty.x, empty.y + 100.0 * s, empty.width, 26.0 * s), FontFace::Semibold, (17.0 * s).round(), palette.primary);
            if let Some(detail) = detail {
                self.text.draw_text_centered(&mut canvas, detail, RectF::new(empty.x, empty.y + 130.0 * s, empty.width, 22.0 * s), FontFace::Regular, size, palette.secondary);
            }
        }
        for &(n, rect) in &g.shown {
            if canvas.is_visible(rect) {
                self.draw_favorite_line(&mut canvas, view, palette, n, rect, s);
            }
        }
        if let Some(over) = view.over {
            super::favorites_menu::draw_drop(&mut canvas, over, (0.0, 0.0), palette, s);
        }
    }

    /// Three dots: a menu.
    fn dots(&mut self, canvas: &mut Canvas<'_>, rect: RectF, ink: u32, s: f32) {
        for n in [-1.0, 0.0, 1.0] {
            canvas.fill_circle(rect.center_x() + n * 5.0 * s, rect.center_y(), 1.6 * s, ink);
        }
    }

    fn draw_favorite_line(&mut self, canvas: &mut Canvas<'_>, view: &PageView<'_>, palette: &Palette, n: usize, rect: RectF, s: f32) {
        let Some((id, place)) = view.geom.listing.rows.get(n) else {
            return;
        };
        let Some(item) = view.library.favorite(*id) else {
            return;
        };
        let entry = entry_of(item);
        let hovered = matches!(view.hovered, Some(FavItem::Line(k) | FavItem::LineMore(k)) if k == n);
        let focused = view.focus == Some(*id) && !view.search_focused;
        let held = view.held == Some(*id);
        let radius = (10.0 * s).round();
        if focused {
            canvas.fill_rounded_rect(rect, radius, with_alpha(palette.blue, if palette.dark { 0.22 } else { 0.12 }));
        } else if hovered {
            canvas.fill_rounded_rect(rect, radius, with_alpha(palette.primary, if palette.dark { 0.08 } else { 0.05 }));
        }
        let faded = if held { 0.4 } else { 1.0 };
        let side = (20.0 * s).round();
        let icon = RectF::new(rect.x + 12.0 * s, (rect.center_y() - side * 0.5).round(), side, side);
        self.draw_line_icon(canvas, icon, &entry, view.icons, palette);
        let size = (13.5 * s).round();
        let small = (Typography::FOOTNOTE * s).round();
        let more = view.geom.line_more(rect);
        let x = icon.right() + 12.0 * s;
        let room = (more.x - x - 12.0 * s).max(4.0);
        // A page says its site, a folder what it holds; found by a search, where it is too.
        let mut detail = if item.is_folder() {
            holds(view.strings, item.items())
        } else {
            display_address(&item.url)
        };
        if !place.is_empty() {
            detail = format!("{detail} \u{2014} {place}");
        }
        let title_w = self.text.measure_width(&entry.title, FontFace::Regular, size).min(room * 0.72);
        self.text.draw_text_in_rect(canvas, &entry.title, RectF::new(x, rect.y, title_w + 1.0, rect.height), FontFace::Regular, size, with_alpha(palette.primary, faded));
        let detail_x = x + title_w + 10.0 * s;
        if detail != entry.title && detail_x < x + room {
            self.text.draw_text_in_rect(canvas, &detail, RectF::new(detail_x, rect.y, x + room - detail_x, rect.height), FontFace::Regular, small, with_alpha(palette.secondary, faded));
        }
        if hovered || focused {
            if view.hovered == Some(FavItem::LineMore(n)) {
                canvas.fill_circle(more.center_x(), more.center_y(), more.width * 0.5, with_alpha(palette.primary, 0.10));
            }
            self.dots(canvas, more, with_alpha(palette.primary, 0.65), s);
        }
    }
}

impl SonariApp {
    /// The folders from the first to `folder`, for the path above the lines; none at the first.
    fn favorites_path(&self, folder: u64) -> Vec<(u64, String)> {
        if folder == TOP {
            return Vec::new();
        }
        let name = |id: u64| self.library.favorite(id).map(|b| (id, b.label()));
        let above = self.library.favorite_path(folder);
        let mut path = vec![(TOP, self.strings().page_favorites.to_string())];
        path.extend(above.into_iter().filter(|&id| id != folder && id != TOP).filter_map(name));
        path.extend(name(folder));
        path
    }

    /// The Favorites page laid out, with the icons of the sites on screen.
    pub(super) fn favorites_page_geom(&mut self) -> PageGeom {
        let folder = self.favorites_folder();
        let listing = Listing::new(&self.library, folder, self.fav_page.search.text());
        let t = self.strings();
        let size = (Typography::BODY * self.scale).round();
        let captions = Captions {
            add: t.fav_add_page,
            new_folder: t.fav_new_folder,
            undo: self.fav_removed.is_some().then_some(t.fav_undo),
            path: self.favorites_path(folder),
        };
        let mut lay = |scroll: f32, listing: Listing| {
            let text = &mut self.scene.text;
            geometry(self.layout.page, self.scale, listing, scroll, |caption| text.measure_width(caption, FontFace::Regular, size), &captions)
        };
        let mut geom = lay(self.fav_page.scroll, listing);
        // Shorter than it was (something left it): no further than its end.
        let most = (geom.height - self.layout.page.height).max(0.0);
        if self.fav_page.scroll > most {
            geom = lay(most, geom.listing);
            self.fav_page.scroll = most;
        }
        let urls: Vec<String> = geom
            .shown
            .iter()
            .filter_map(|&(n, _)| self.library.favorite(geom.listing.rows.get(n)?.0))
            .map(|b| b.url.clone())
            .collect();
        for url in urls {
            self.seek_icon(&url);
        }
        geom
    }

    /// What the page shows, for its drawing.
    pub(super) fn favorites_view_words(&self) -> (String, Vec<(u64, String)>, String, bool) {
        let folder = self.favorites_folder();
        let title = self.library.favorite(folder).map_or_else(|| self.strings().page_favorites.to_string(), |b| b.label());
        match &self.fav_page.status {
            Some(said) => (title, self.favorites_path(folder), said.clone(), true),
            None => (title, self.favorites_path(folder), self.folder_summary(folder), false),
        }
    }

    /// A click on the Favorites page.
    pub(super) fn favorites_page_action(&mut self, window: &mut MakoAppWindow, item: FavItem) {
        let folder = self.favorites_folder();
        self.fav_page.search_focused = item == FavItem::Search;
        match item {
            FavItem::Search => window.take_keyboard_focus(),
            FavItem::AddPage => self.favorite_act(window, FavAction::AddPage(folder)),
            FavItem::NewFolder => self.favorite_act(window, FavAction::NewFolder { folder, takes: None }),
            FavItem::Undo => self.undo_favorite(),
            FavItem::Crumb(id) => self.go_to_folder(window, id),
            FavItem::Line(n) => {
                if let Some(id) = self.favorites_line(n) {
                    self.fav_page.focus = Some(id);
                    let new_tab = self.page_mods.ctrl;
                    self.open_favorite(window, id, new_tab);
                }
            }
            FavItem::LineMore(n) => {
                let at = self.surfaces.favorites.as_ref().and_then(|g| g.shown.iter().find(|(k, _)| *k == n).map(|&(_, r)| g.line_more(r)));
                let menu = self.favorites_line(n).and_then(|id| super::favorites::favorite_menu(self.strings(), &self.library, id, self.around()));
                if let (Some(at), Some(menu)) = (at, menu) {
                    self.pending_menu = Some(menu.pending((at.x, at.bottom()), AnchorPlacement::Below));
                }
            }
            FavItem::More => {
                let menu = self.favorites_more_menu(folder);
                if let Some(at) = self.surfaces.favorites.as_ref().map(|g| g.more) {
                    self.pending_menu = Some(menu.pending((at.x, at.bottom()), AnchorPlacement::Below));
                }
            }
        }
        self.damage.mark(Damage::Full);
    }

    /// The middle button on the Favorites page: a line, or a folder of the path, in a new tab.
    pub(super) fn favorites_page_middle(&mut self, window: &mut MakoAppWindow, item: FavItem, front: bool) {
        match item {
            FavItem::Line(n) | FavItem::LineMore(n) => {
                if let Some(id) = self.favorites_line(n) {
                    self.open_favorite_beside(window, id, front);
                }
            }
            FavItem::Crumb(id) => self.open_beside(window, &super::favorites::folder_url(id), front),
            _ => {}
        }
    }

    /// The favorite of line `n`.
    pub(super) fn favorites_line(&self, n: usize) -> Option<u64> {
        self.surfaces.favorites.as_ref()?.listing.rows.get(n).map(|r| r.0)
    }

    fn favorites_more_menu(&mut self, folder: u64) -> Builder {
        let around = Around { page: false, ..self.around() };
        let mut menu = folder_menu(self.strings(), &self.library, folder, around);
        self.exchange_menu(&mut menu);
        menu
    }

    /// The menu of what is under `(x, y)` on the page: a line's, or the folder's own.
    pub(super) fn favorites_page_menu(&mut self, x: f32, y: f32) -> Option<Builder> {
        let hit = self.surfaces.favorites.as_ref()?.hit(x, y);
        match hit {
            Some(FavItem::Line(n) | FavItem::LineMore(n)) => {
                let id = self.surfaces.favorites.as_ref()?.listing.rows.get(n)?.0;
                self.fav_page.focus = Some(id);
                self.damage.mark(Damage::Redraw);
                super::favorites::favorite_menu(self.strings(), &self.library, id, self.around())
            }
            Some(FavItem::Crumb(id)) if id != TOP => super::favorites::favorite_menu(self.strings(), &self.library, id, self.around()),
            Some(FavItem::Search) => None,
            _ => {
                let folder = self.favorites_folder();
                Some(self.favorites_more_menu(folder))
            }
        }
    }

    /// A key on the Favorites page, with the keyboard not in a field. True when it was the page's.
    pub(super) fn favorites_page_key(&mut self, window: &mut MakoAppWindow, vk: u32, mods: WinModifiers) -> bool {
        const RETURN: u32 = 0x0D;
        const END: u32 = 0x23;
        const HOME: u32 = 0x24;
        const UP: u32 = 0x26;
        const DOWN: u32 = 0x28;
        const DELETE: u32 = 0x2E;
        const F2: u32 = 0x71;
        let Some(geom) = self.surfaces.favorites.as_ref() else {
            return false;
        };
        let rows = &geom.listing.rows;
        let now = self.fav_page.focus.and_then(|id| rows.iter().position(|r| r.0 == id));
        let last = rows.len().saturating_sub(1);
        let page = ((self.layout.page.height / (LINE_H * self.scale)) as usize).saturating_sub(1).max(1);
        // Down past the search leaves it for the lines; every other key is the search's.
        if self.fav_page.search_focused && !matches!(vk, UP | DOWN | RETURN) {
            return false;
        }
        let to = match vk {
            DOWN if mods.ctrl || mods.alt => return false,
            UP if mods.ctrl || mods.alt => return false,
            DOWN => now.map_or(0, |n| (n + 1).min(last)),
            UP => match now {
                Some(0) | None => {
                    self.fav_page.focus = None;
                    self.fav_page.search_focused = true;
                    self.fav_page.scroll = 0.0;
                    self.damage.mark(Damage::Full);
                    return true;
                }
                Some(n) => n - 1,
            },
            HOME => 0,
            END => last,
            0x21 => now.unwrap_or(0).saturating_sub(page),
            0x22 => (now.unwrap_or(0) + page).min(last),
            RETURN => {
                // In the search, Return opens the first found.
                let n = if self.fav_page.search_focused { (!self.fav_page.search.is_empty()).then_some(0) } else { now };
                if let Some(id) = n.and_then(|n| rows.get(n)).map(|r| r.0) {
                    self.fav_page.search_focused = false;
                    self.fav_page.focus = Some(id);
                    self.open_favorite(window, id, mods.ctrl);
                }
                return true;
            }
            DELETE | F2 => {
                if let Some(id) = self.fav_page.focus.filter(|_| now.is_some()) {
                    self.favorite_act(window, if vk == F2 { FavAction::Edit(id) } else { FavAction::Delete(id) });
                }
                return true;
            }
            // Backspace: out of the folder, as in the Finder's and Explorer's windows.
            0x08 => {
                let folder = self.favorites_folder();
                if folder != TOP {
                    let up = self.library.favorite_place(folder).map_or(TOP, |p| p.folder);
                    self.go_to_folder(window, up);
                    self.fav_page.focus = Some(folder);
                }
                return true;
            }
            // Ctrl+Z.
            0x5A if mods.ctrl => {
                self.undo_favorite();
                self.damage.mark(Damage::Full);
                return true;
            }
            _ => return false,
        };
        let Some(id) = rows.get(to).map(|r| r.0) else {
            return true;
        };
        self.glide_to(Scrolls::Favorites, geom.reveal(to, self.fav_page.scroll));
        self.fav_page.focus = Some(id);
        self.fav_page.search_focused = false;
        self.damage.mark(Damage::Full);
        true
    }

    /// Whether Back and Forward go anywhere in the tab in front: among the folders seen on the
    /// Favorites page, the places seen in the settings, or in the engine's own history.
    pub(super) fn can_step(&self) -> (bool, bool) {
        let Some(tab) = self.tabs.active() else {
            return (false, false);
        };
        let surface = self.surface();
        let can = |forward: bool| match surface {
            super::Surface::Favorites => self.fav_page.can(tab.id, forward),
            super::Surface::Settings => self.prefs_nav.steps.can(tab.id, forward),
            _ => false,
        };
        (tab.can_back || can(false), tab.can_forward || can(true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library(pages: usize) -> Library {
        let items: Vec<String> = (0..pages)
            .map(|n| format!(r#"{{"title":"Page {n}","url":"https://site{n}.example/","id":{}}}"#, n + 10))
            .collect();
        let json = format!(r#"{{"favorites":[{{"title":"Dev","url":"","id":1,"items":[{{"title":"Rust","url":"https://rust-lang.org/","id":2}}]}},{}]}}"#, items.join(","));
        Library::from_json(&json).expect("a library")
    }

    fn captions(path: Vec<(u64, String)>) -> Captions<'static> {
        Captions { add: "Add Page", new_folder: "New Folder", undo: None, path }
    }

    fn lay(library: &Library, folder: u64, words: &str, scroll: f32, s: f32) -> PageGeom {
        let path = if folder == TOP { Vec::new() } else { vec![(TOP, "Favorites".into()), (folder, "Dev".into())] };
        geometry(RectF::new(0.0, 60.0 * s, 1200.0 * s, 800.0 * s), s, Listing::new(library, folder, words), scroll, |t| t.len() as f32 * 7.0 * s, &captions(path))
    }

    #[test]
    fn a_folders_lines_its_buttons_and_its_path_are_hit_where_they_are() {
        let lib = library(3);
        for s in [1.0, 1.5, 2.0] {
            let g = lay(&lib, TOP, "", 0.0, s);
            assert_eq!(g.shown.len(), 4);
            let (n, rect) = g.shown[2];
            assert_eq!(g.hit(rect.center_x(), rect.center_y()), Some(FavItem::Line(n)));
            let more = g.line_more(rect);
            assert_eq!(g.hit(more.center_x(), more.center_y()), Some(FavItem::LineMore(n)));
            for (rect, item) in [(g.add, FavItem::AddPage), (g.new_folder, FavItem::NewFolder), (g.more, FavItem::More), (g.search, FavItem::Search)] {
                assert_eq!(g.hit(rect.center_x(), rect.center_y()), Some(item));
            }
            assert!(g.title.right() <= g.add.x && g.crumbs.is_empty());
            let inside = lay(&lib, 1, "", 0.0, s);
            assert_eq!(inside.listing.rows.len(), 1);
            let (id, first) = inside.crumbs[0];
            assert_eq!(id, TOP);
            assert_eq!(inside.hit(first.center_x(), first.center_y()), Some(FavItem::Crumb(TOP)));
        }
    }

    #[test]
    fn a_search_finds_what_is_inside_folders_and_says_where() {
        let lib = library(3);
        let g = lay(&lib, TOP, "rust", 0.0, 1.0);
        assert!(g.listing.searching);
        assert_eq!(g.listing.rows, [(2, "Dev".to_string())]);
        let none = lay(&lib, TOP, "nothing like it", 0.0, 1.0);
        assert!(none.empty.is_some() && none.shown.is_empty());
    }

    #[test]
    fn only_the_lines_on_screen_are_placed_and_the_keyboards_is_brought_there() {
        let lib = library(2_000);
        let g = lay(&lib, TOP, "", 30_000.0, 1.0);
        assert!(g.shown.len() < 40, "{} lines placed for one screen", g.shown.len());
        assert!(g.height > 80_000.0);
        let to = g.reveal(1_500, 0.0);
        let there = lay(&lib, TOP, "", to, 1.0);
        let (_, rect) = there.shown.iter().find(|(n, _)| *n == 1_500).expect("placed");
        assert!(rect.y >= 60.0 && rect.bottom() <= 860.0);
        assert_eq!(g.reveal(0, 500.0), 0.0, "the first brings the header");
    }

    #[test]
    fn back_and_forward_go_through_the_folders_seen_and_skip_those_gone() {
        let mut page = FavPage::default();
        page.on_tab(Some(1));
        page.leave(TOP);
        page.leave(5);
        assert!(page.can(1, false) && !page.can(1, true));
        assert!(!page.can(2, false), "another tab has its own steps");
        assert_eq!(page.step(9, false, |f| f != 5), Some(TOP), "5 was deleted");
        assert_eq!(page.step(TOP, true, |_| true), Some(9));
        assert_eq!(page.step(9, false, |_| true), Some(TOP));
        page.leave(TOP);
        assert!(!page.can(1, true), "a folder chosen starts a new way forward");
        page.on_tab(Some(2));
        assert!(!page.can(2, false));
    }
}
