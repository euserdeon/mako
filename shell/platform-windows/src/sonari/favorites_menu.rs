//! The Favorites popover: what hangs from the toolbar's Favorites button, from the bar's "»" and
//! from a folder of the bar or of the Start Page. A folder in it opens in its place, with the way
//! back above. It is one of Mako's menus (their rows, their pill, their glass) that scrolls and
//! takes what is dragged onto it.

use std::collections::HashMap;

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::text::FontFace;
use mako_ui::tokens::{ThemeTokens, Typography};
use shell_core::sonari::library::{Place, TOP};
use shell_core::{IconBitmap, SonariStrings};

use super::favorites::{Drop, FavAction, Spot, entry_of};
use super::menu_look::{self, HEADING, Pill, ROW, SEPARATOR};
use super::pages::{Entry, PageHit, Section};
use super::scene::Scene;
use super::{Damage, SonariApp};
use crate::app_window::{MakoAppWindow, WinModifiers};

const WIDTH: f32 = 288.0;
const SHADOW: f32 = 44.0;
/// Room kept between the popover and the window's edges.
const MARGIN: f32 = 8.0;
/// With less than this under what it hangs from, it goes up over it.
const LEAST: f32 = 260.0;

/// What the popover hangs from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hung {
    Button,
    /// The bar's "»": the favorites that do not fit in it.
    More,
    /// A folder of the bar, by its number.
    Bar(u64),
    /// A folder's tile on the Start Page.
    Tile(u64),
}

impl Hung {
    /// The folder it opens with.
    fn folder(self) -> u64 {
        match self {
            Self::Button | Self::More => TOP,
            Self::Bar(id) | Self::Tile(id) => id,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct FavMenu {
    pub from: Hung,
    /// The folder shown now.
    pub folder: u64,
    pub scroll: f32,
    pub hover: Option<Part>,
    pub pressed: Option<Part>,
    /// Where the pointer was seen last, in the window.
    pointer: (f32, f32),
}

impl FavMenu {
    fn hung(from: Hung) -> Self {
        Self { from, folder: from.folder(), scroll: 0.0, hover: None, pressed: None, pointer: (-1.0, -1.0) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    Back,
    Row(usize),
    OpenAll,
    AddThis,
    ShowAll,
}

/// The lines it has besides its rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Lines {
    pub back: bool,
    pub count: usize,
    pub open_all: bool,
    pub add_this: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Geom {
    /// The layer, in the window; the rest in the layer.
    pub layer: RectF,
    pub panel: RectF,
    title: RectF,
    back: Option<RectF>,
    /// Where the rows show; they scroll inside it.
    list: RectF,
    rows: Vec<RectF>,
    empty: Option<RectF>,
    rule: f32,
    /// What can be done with the folder, under the rule.
    foot: Vec<(Part, RectF)>,
    /// How far the rows can scroll.
    pub most_scroll: f32,
}

impl Geom {
    pub(super) fn contains(&self, x: f32, y: f32) -> bool {
        self.panel.contains(x - self.layer.x, y - self.layer.y)
    }

    pub(super) fn part_at(&self, x: f32, y: f32) -> Option<Part> {
        let (x, y) = (x - self.layer.x, y - self.layer.y);
        if self.back.is_some_and(|r| r.contains(x, y)) {
            return Some(Part::Back);
        }
        if self.list.contains(x, y) {
            return self.rows.iter().position(|r| r.contains(x, y)).map(Part::Row);
        }
        self.foot.iter().find(|(_, r)| r.contains(x, y)).map(|&(part, _)| part)
    }

    pub(super) fn rect(&self, part: Part) -> Option<RectF> {
        match part {
            Part::Back => self.back,
            Part::Row(n) => self.rows.get(n).copied(),
            _ => self.foot.iter().find(|(p, _)| *p == part).map(|&(_, r)| r),
        }
    }

    /// Every part the arrows go through, from the top.
    fn parts(&self) -> Vec<Part> {
        let back = self.back.map(|_| Part::Back);
        back.into_iter()
            .chain((0..self.rows.len()).map(Part::Row))
            .chain(self.foot.iter().map(|&(part, _)| part))
            .collect()
    }
}

/// Lays the popover out by `anchor`, in a window `window` big: right-aligned to it when `right`,
/// else from its left. What does not fit scrolls.
pub(super) fn geometry(lines: Lines, anchor: RectF, right: bool, window: (f32, f32), scroll: f32, s: f32) -> Geom {
    let (_, inset, _) = menu_look::radii(s);
    let margin = (MARGIN * s).round();
    let w = (WIDTH * s).round().min(window.0 - margin * 2.0);
    let row = (ROW * s).round();
    let gap = (SEPARATOR * s).round();
    let shadow = (SHADOW * s).round();
    let foot: Vec<Part> = [(lines.open_all, Part::OpenAll), (lines.add_this, Part::AddThis), (true, Part::ShowAll)]
        .into_iter()
        .filter_map(|(on, part)| on.then_some(part))
        .collect();
    let head = if lines.back { row } else { (HEADING * s).round() };
    let around = inset * 2.0 + head + gap + row * foot.len() as f32;
    let content = row * lines.count.max(1) as f32;
    // Under what it hangs from, as far as the window goes; higher when that is too little.
    let under = anchor.bottom() + (6.0 * s).round();
    let bottom = window.1 - margin;
    let wanted = around + content;
    let room = (bottom - under).max((LEAST * s).min(bottom - margin));
    let list_h = content.min((room - around).max(row));
    let h = around + list_h;
    let top = under.min((bottom - h).max(margin)).round();
    let left = if right { anchor.right() - w } else { anchor.x };
    let left = left.min(window.0 - margin - w).max(margin).round();
    let most_scroll = (wanted - h).max(0.0);
    let scroll = scroll.clamp(0.0, most_scroll).round();

    let line = |y: f32| RectF::new(inset, y, w - inset * 2.0, row);
    let mut y = inset;
    let title = RectF::new(inset, y, w - inset * 2.0, head);
    y += head;
    let list = RectF::new(inset, y, w - inset * 2.0, list_h);
    let rows: Vec<RectF> = (0..lines.count).map(|n| line(y - scroll + row * n as f32)).collect();
    let empty = (lines.count == 0).then(|| line(y));
    y += list_h;
    let rule = (y + gap * 0.5).round();
    y += gap;
    let foot: Vec<(Part, RectF)> = foot.into_iter().enumerate().map(|(n, part)| (part, line(y + row * n as f32))).collect();
    let at = |r: RectF| RectF::new(r.x + shadow, r.y + shadow * 0.5, r.width, r.height);
    Geom {
        layer: RectF::new(left - shadow, top - shadow * 0.5, w + shadow * 2.0, h + shadow * 1.5),
        panel: at(RectF::new(0.0, 0.0, w, h)),
        title: at(title),
        back: lines.back.then(|| at(title)),
        list: at(list),
        rows: rows.into_iter().map(at).collect(),
        empty: empty.map(at),
        rule: rule + shadow * 0.5,
        foot: foot.into_iter().map(|(part, r)| (part, at(r))).collect(),
        most_scroll,
    }
}

struct Look<'a> {
    title: &'a str,
    entries: &'a [Entry],
    scroll: f32,
    icons: &'a HashMap<String, IconBitmap>,
    pill: &'a Pill,
    /// Where what is dragged would land, in the layer.
    over: Option<Drop>,
}

fn draw(canvas: &mut Canvas<'_>, scene: &mut Scene, t: &SonariStrings, geom: &Geom, look: &Look<'_>, palette: &ThemeTokens, s: f32) {
    let pill = look.pill;
    let (_, _, pill_radius) = menu_look::radii(s);
    let body = (Typography::BODY * s).round();
    let small = (Typography::FOOTNOTE * s).round();
    let pad = (10.0 * s).round();
    let side = (16.0 * s).round();
    let icon_at = |row: RectF| RectF::new(row.x + pad, (row.center_y() - side * 0.5).round(), side, side);
    let text_x = |row: RectF| row.x + pad + side + (8.0 * s).round();
    // The pill goes under the rows' edge like the rows do, and freely over the rest.
    let in_list = pill.over(geom.list) > 0.0;
    if !in_list {
        pill.draw(canvas, pill_radius, palette.blue);
    }
    match geom.back {
        Some(back) => {
            let icon = icon_at(back);
            let mask = scene.glyphs.mask(cup::CHEVRON_LEFT, (12.0 * s).round() as u32);
            canvas.blit_centered_mask(mask, icon.center_x(), icon.center_y(), pill.ink(back, palette.secondary));
            let x = text_x(back);
            let line = RectF::new(x, back.y, back.right() - x - pad, back.height);
            scene.text.draw_text_in_rect(canvas, look.title, line, FontFace::Semibold, body, pill.ink(back, palette.primary));
        }
        None => {
            let title = RectF::new(geom.title.x + pad, geom.title.y, geom.title.width - pad * 2.0, geom.title.height);
            scene.text.draw_text_in_rect(canvas, look.title, title, FontFace::Semibold, small, palette.secondary);
        }
    }
    {
        let mut inside = canvas.with_clip(ClipRect::from_rect_f(geom.list));
        if in_list {
            pill.draw(&mut inside, pill_radius, palette.blue);
        }
        for (&row, entry) in geom.rows.iter().zip(look.entries) {
            if !inside.is_visible(row) {
                continue;
            }
            let icon = icon_at(row);
            let folder = entry.folder.is_some();
            if folder {
                let mask = scene.glyphs.mask(cup::FOLDER, side as u32);
                inside.blit_centered_mask(mask, icon.center_x(), icon.center_y(), pill.ink(row, palette.blue));
                let mask = scene.glyphs.mask(cup::CHEVRON_RIGHT, (10.0 * s).round() as u32);
                inside.blit_centered_mask(mask, row.right() - pad - 4.0 * s, row.center_y(), pill.ink(row, palette.secondary));
            } else {
                scene.draw_line_icon(&mut inside, icon, entry, look.icons, palette);
            }
            let x = text_x(row);
            let end = row.right() - pad - if folder { 16.0 * s } else { 0.0 };
            scene.text.draw_text_in_rect(&mut inside, &entry.title, RectF::new(x, row.y, (end - x).max(4.0), row.height), FontFace::Regular, body, pill.ink(row, palette.primary));
        }
        if let Some(over) = look.over {
            draw_drop(&mut inside, over, (0.0, 0.0), palette, s);
        }
        if geom.most_scroll > 0.0 {
            // How much there is, and where in it this is.
            let track = geom.list;
            let tall = (track.height * track.height / (track.height + geom.most_scroll)).max(24.0 * s);
            let at = track.y + (track.height - tall) * (look.scroll / geom.most_scroll).clamp(0.0, 1.0);
            let wide = (3.0 * s).round().max(2.0);
            inside.fill_rounded_rect(RectF::new(track.right() - wide - 1.0 * s, at, wide, tall), wide * 0.5, with_alpha(palette.primary, 0.28));
        }
    }
    if let Some(r) = geom.empty {
        let line = RectF::new(r.x + pad, r.y, r.width - pad * 2.0, r.height);
        scene.text.draw_text_in_rect(canvas, t.fav_folder_empty, line, FontFace::Regular, body, palette.secondary);
    }
    let rule = s.round().max(1.0);
    canvas.fill_rect(RectF::new(geom.panel.x + pad + 6.0 * s, geom.rule, geom.panel.width - (pad + 6.0 * s) * 2.0, rule), palette.separator);
    for &(part, row) in &geom.foot {
        let icon = icon_at(row);
        let ink = pill.ink(row, palette.secondary);
        let label = match part {
            Part::OpenAll => {
                let mask = scene.glyphs.mask(cup::ARROW_UP_RIGHT_SQUARE, (14.0 * s).round() as u32);
                canvas.blit_centered_mask(mask, icon.center_x(), icon.center_y(), ink);
                t.fav_open_all
            }
            Part::AddThis => {
                super::marks::star(canvas, icon.center_x(), icon.center_y(), 7.5 * s, 1.4 * s, 0.0, ink, |_, _| 0.0);
                t.fav_add_this
            }
            _ => {
                let mask = scene.glyphs.mask(cup::LIST_BULLET, (14.0 * s).round() as u32);
                canvas.blit_centered_mask(mask, icon.center_x(), icon.center_y(), ink);
                t.fav_show_all
            }
        };
        let x = text_x(row);
        let line = RectF::new(x, row.y, row.right() - x - pad, row.height);
        scene.text.draw_text_in_rect(canvas, label, line, FontFace::Regular, body, pill.ink(row, palette.primary));
    }
}

/// Shows where what is dragged would land: a line between two, or a folder lit. `by` is where
/// the canvas starts in the window.
pub(super) fn draw_drop(canvas: &mut Canvas<'_>, over: Drop, by: (f32, f32), palette: &ThemeTokens, s: f32) {
    let moved = |r: RectF| RectF::new(r.x - by.0, r.y - by.1, r.width, r.height);
    match over {
        Drop::Into(_, rect) => {
            let r = (7.0 * s).round();
            let rect = moved(rect);
            canvas.fill_rounded_rect(rect, r, with_alpha(palette.blue, 0.20));
            canvas.focus_ring(rect, r, palette.blue, s);
        }
        Drop::Between(_, line) => {
            let line = moved(line);
            canvas.fill_rounded_rect(line, line.width.min(line.height) * 0.5, palette.blue);
        }
    }
}

impl SonariApp {
    /// Opens the popover hanging from `from`, or closes it when it already does.
    pub(super) fn toggle_favorites_menu(&mut self, window: &mut MakoAppWindow, from: Hung) {
        let again = self.fav_menu.as_ref().is_some_and(|m| m.from == from);
        self.close_favorites_menu();
        if !again {
            self.close_corner();
            self.close_site_panel();
            self.downloads_open = false;
            self.fav_menu = Some(FavMenu::hung(from));
            self.rest_pointer();
            // The arrows, Return and Escape are the popover's while it is open.
            self.blur_address();
            window.take_keyboard_focus();
        }
        self.list_dirty = true;
        self.mark_chrome();
    }

    pub(super) fn close_favorites_menu(&mut self) {
        if self.fav_menu.take().is_some() {
            self.fav_menu_geom = None;
            self.list_dirty = true;
            self.mark_chrome();
        }
    }

    /// The first favorite the popover shows: past the ones already in the bar, under its "»".
    fn favorites_menu_first(&self) -> usize {
        match &self.fav_menu {
            Some(m) if m.from == Hung::More && m.folder == TOP => self.layout.favorites.len(),
            _ => 0,
        }
    }

    fn favorites_menu_entries(&self) -> Vec<Entry> {
        let Some(menu) = &self.fav_menu else {
            return Vec::new();
        };
        let first = self.favorites_menu_first();
        self.library.favorites_in(menu.folder).unwrap_or_default().iter().skip(first).map(entry_of).collect()
    }

    /// Where what the popover hangs from is, and whether it hangs from its right.
    fn favorites_menu_anchor(&self, from: Hung) -> Option<(RectF, bool)> {
        match from {
            Hung::Button => self.layout.favorites_button.map(|r| (r, true)),
            Hung::More => self.layout.favorites_more.map(|r| (r, true)),
            Hung::Bar(id) => {
                let n = self.library.favorites.iter().position(|b| b.id == id)?;
                self.layout.favorites.get(n).map(|&r| (r, false))
            }
            Hung::Tile(id) => {
                let (data, geom) = self.surfaces.start.as_ref()?;
                let n = data.favorites.iter().position(|e| e.favorite == id)?;
                geom.rect_of(PageHit::Start(Section::Favorites, n)).map(|r| (r, false))
            }
        }
    }

    /// Draws the popover in the layer over the page. False when it is not open.
    pub(super) fn show_favorites_menu(&mut self) -> bool {
        let Some(menu) = self.fav_menu.clone() else {
            return false;
        };
        let anchor = self.favorites_menu_anchor(menu.from).filter(|_| self.layout.has_chrome());
        let (Some((anchor, right)), true) = (anchor, self.library.favorites_in(menu.folder).is_some()) else {
            // What it hung from, or the folder it showed, is gone.
            self.fav_menu = None;
            self.fav_menu_geom = None;
            return false;
        };
        let entries = self.favorites_menu_entries();
        for entry in &entries {
            self.seek_icon(&entry.url);
        }
        let t = self.strings();
        let palette = self.tokens_on(self.top_layer.as_ref());
        let s = self.scale;
        let lines = Lines {
            back: menu.folder != menu.from.folder(),
            count: entries.len(),
            open_all: entries.iter().any(|e| e.folder.is_none()),
            add_this: self.page_to_add().is_some(),
        };
        let geom = geometry(lines, anchor, right, (self.layout.width, self.height as f32), menu.scroll, s);
        let title = self.library.favorite(menu.folder).map_or_else(|| t.page_favorites.to_string(), |b| b.label());
        let scroll = menu.scroll.clamp(0.0, geom.most_scroll);
        // What the wheel, or a folder opening, brought under a pointer that did not move is lit,
        // but for one the keyboard has the choice from.
        let lit = self.pointer_rest.choose(geom.part_at(menu.pointer.0, menu.pointer.1), menu.hover);
        if let Some(m) = self.fav_menu.as_mut() {
            m.scroll = scroll;
            m.hover = lit;
        }
        let dragging = self.fav_held.filter(|h| h.moved);
        let over = dragging.and_then(|h| h.over).or(self.carry.over_favorites()).map(|over| {
            let moved = |r: RectF| RectF::new(r.x - geom.layer.x, r.y - geom.layer.y, r.width, r.height);
            match over {
                Drop::Into(id, r) => Drop::Into(id, moved(r)),
                Drop::Between(place, r) => Drop::Between(place, moved(r)),
            }
        });
        let hover = lit.filter(|_| dragging.is_none()).and_then(|p| geom.rect(p));
        let animated = !self.reduced_motion();
        self.pill_owner(super::PillOwner::Favorites);
        self.pill.aim(hover, animated);
        let (w, h) = (geom.layer.width.max(1.0) as usize, geom.layer.height.max(1.0) as usize);
        self.list_pixels.clear();
        self.list_pixels.resize(w * h, 0);
        {
            let mut canvas = Canvas::new(&mut self.list_pixels, w, h);
            let look = Look { title: &title, entries: &entries, scroll, icons: &self.site_icons, pill: &self.pill, over };
            draw(&mut canvas, &mut self.scene, t, &geom, &look, &palette, s);
        }
        if let Some(layer) = self.top_layer.as_mut() {
            let panel = RectF::new(geom.layer.x + geom.panel.x, geom.layer.y + geom.panel.y, geom.panel.width, geom.panel.height);
            let glass = super::glass::panel_glass(panel, geom.layer, menu_look::radii(s).0);
            let _ = layer.show_panel(geom.layer.x as i32, geom.layer.y as i32, w as u32, h as u32, &self.list_pixels, Some(glass));
        }
        self.list = None;
        self.popover_panel = Some(RectF::new(geom.layer.x + geom.panel.x, geom.layer.y + geom.panel.y, geom.panel.width, geom.panel.height));
        self.fav_menu_geom = Some(geom);
        true
    }

    /// The favorite under `(x, y)` in the popover.
    pub(super) fn favorites_menu_id(&self, x: f32, y: f32) -> Option<u64> {
        match self.fav_menu_geom.as_ref()?.part_at(x, y)? {
            Part::Row(n) => self.favorites_menu_row(n),
            _ => None,
        }
    }

    fn favorites_menu_row(&self, n: usize) -> Option<u64> {
        let menu = self.fav_menu.as_ref()?;
        self.library.favorites_in(menu.folder)?.get(self.favorites_menu_first() + n).map(|b| b.id)
    }

    /// The popover's rows as places to drop on, when `(x, y)` is over it.
    pub(super) fn favorites_menu_spots(&self, x: f32, y: f32) -> Option<Vec<Spot>> {
        let (menu, geom) = (self.fav_menu.as_ref()?, self.fav_menu_geom.as_ref()?);
        if !geom.contains(x, y) {
            return None;
        }
        let first = self.favorites_menu_first();
        let items = self.library.favorites_in(menu.folder)?;
        let list = RectF::new(geom.list.x + geom.layer.x, geom.list.y + geom.layer.y, geom.list.width, geom.list.height);
        let spots = geom.rows.iter().zip(items.iter().enumerate().skip(first)).filter_map(|(&r, (at, item))| {
            let rect = RectF::new(r.x + geom.layer.x, r.y + geom.layer.y, r.width, r.height);
            let seen = rect.bottom() > list.y && rect.y < list.bottom();
            seen.then(|| Spot { rect, id: item.id, folder: item.is_folder(), place: Place { folder: menu.folder, at }, open: false })
        });
        Some(spots.collect())
    }

    /// Whether `(x, y)` is on what the open popover hangs from: the button, the "»" or a folder.
    pub(super) fn on_favorites_menu_button(&self, x: f32, y: f32) -> bool {
        self.fav_menu.as_ref().and_then(|m| self.favorites_menu_anchor(m.from)).is_some_and(|(r, _)| r.contains(x, y))
    }

    /// The button went down with the popover open. True when it was on it, or on what it hangs
    /// from (which then only closes it).
    pub(super) fn favorites_menu_press(&mut self, x: f32, y: f32) -> bool {
        let Some(geom) = self.fav_menu_geom.as_ref().filter(|_| self.fav_menu.is_some()) else {
            return false;
        };
        if !geom.contains(x, y) {
            let on_anchor = self.on_favorites_menu_button(x, y);
            self.close_favorites_menu();
            return on_anchor;
        }
        let part = geom.part_at(x, y);
        let id = self.favorites_menu_id(x, y);
        if let Some(m) = self.fav_menu.as_mut() {
            m.pressed = part;
            m.hover = part;
        }
        if let Some(id) = id {
            self.hold_favorite(id, x, y);
        }
        self.list_dirty = true;
        true
    }

    /// The button came up with the popover open. True when it had gone down on it.
    pub(super) fn favorites_menu_release(&mut self, window: &mut MakoAppWindow, x: f32, y: f32, new_tab: bool) -> bool {
        let Some(pressed) = self.fav_menu.as_mut().and_then(|m| m.pressed.take()) else {
            return false;
        };
        if self.fav_menu_geom.as_ref().and_then(|g| g.part_at(x, y)) == Some(pressed) {
            self.favorites_menu_do(window, pressed, new_tab);
        }
        true
    }

    /// The middle button over the popover: its row in a new tab, the popover left open for the
    /// next. True when it was over it.
    pub(super) fn favorites_menu_middle(&mut self, window: &mut MakoAppWindow, x: f32, y: f32, front: bool) -> bool {
        let Some(geom) = self.fav_menu_geom.as_ref().filter(|g| g.contains(x, y)) else {
            return false;
        };
        let part = geom.part_at(x, y);
        let folder = self.fav_menu.as_ref().map_or(TOP, |m| m.folder);
        if let Some(id) = self.favorites_menu_id(x, y) {
            self.open_favorite_beside(window, id, front);
        } else if part == Some(Part::ShowAll) {
            self.open_beside(window, &super::favorites::folder_url(folder), front);
        }
        true
    }

    /// With the popover open from the bar, the pointer on another folder of it (or on its "»")
    /// moves it there, as a menu bar's menus do.
    pub(super) fn favorites_menu_follow(&mut self, hit: Option<super::layout::Hit>) {
        use super::layout::Hit;
        let Some(from) = self.fav_menu.as_ref().map(|m| m.from).filter(|f| matches!(f, Hung::Bar(_) | Hung::More)) else {
            return;
        };
        let to = match hit {
            Some(Hit::Favorite(n)) => self.library.favorites.get(n).filter(|b| b.is_folder()).map(|b| Hung::Bar(b.id)),
            Some(Hit::FavoritesMore) => Some(Hung::More),
            _ => None,
        };
        if let Some(to) = to.filter(|&to| to != from) {
            self.fav_menu = Some(FavMenu::hung(to));
            self.pill.reset();
            self.list_dirty = true;
            self.mark_chrome();
        }
    }

    fn favorites_menu_do(&mut self, window: &mut MakoAppWindow, part: Part, new_tab: bool) {
        let Some(folder) = self.fav_menu.as_ref().map(|m| m.folder) else {
            return;
        };
        match part {
            Part::Back => self.favorites_menu_back(),
            Part::Row(n) => {
                let Some(id) = self.favorites_menu_row(n) else {
                    return;
                };
                if self.library.favorites_in(id).is_some() && !new_tab {
                    self.favorites_menu_show(id);
                } else {
                    // One in a new tab behind leaves the popover open, for the next.
                    if !new_tab || self.settings().new_tab_comes_forward {
                        self.close_favorites_menu();
                    }
                    self.open_favorite(window, id, new_tab);
                }
            }
            Part::OpenAll => self.favorite_act(window, FavAction::OpenAll(folder)),
            Part::AddThis => self.favorite_act(window, FavAction::AddThis(folder)),
            Part::ShowAll => self.show_favorites(window, folder),
        }
    }

    fn favorites_menu_show(&mut self, folder: u64) {
        if let Some(m) = self.fav_menu.as_mut() {
            *m = FavMenu { folder, scroll: 0.0, hover: None, pressed: None, ..*m };
            self.pill.reset();
            self.list_dirty = true;
        }
    }

    /// Out of the folder shown, into the one it is in, as far as the one the popover opened with.
    fn favorites_menu_back(&mut self) {
        let Some((root, folder)) = self.fav_menu.as_ref().map(|m| (m.from.folder(), m.folder)) else {
            return;
        };
        if folder != root {
            let up = self.library.favorite_place(folder).map_or(root, |p| p.folder);
            self.favorites_menu_show(up);
        }
    }

    pub(super) fn favorites_menu_hover(&mut self, x: f32, y: f32) {
        let part = self.fav_menu_geom.as_ref().and_then(|g| g.part_at(x, y));
        if let Some(menu) = self.fav_menu.as_mut() {
            menu.pointer = (x, y);
            let part = self.pointer_rest.choose(part, menu.hover);
            if menu.hover != part {
                menu.hover = part;
                self.list_dirty = true;
            }
        }
    }

    /// The wheel over the popover. True when it was over it.
    pub(super) fn favorites_menu_scroll(&mut self, x: f32, y: f32, by: f32) -> bool {
        let Some(most) = self.fav_menu_geom.as_ref().filter(|g| g.contains(x, y)).map(|g| g.most_scroll) else {
            return false;
        };
        if let Some(menu) = self.fav_menu.as_mut() {
            let to = (menu.scroll + by).clamp(0.0, most);
            if to != menu.scroll {
                menu.scroll = to;
                self.list_dirty = true;
            }
        }
        true
    }

    /// A key with the popover open. True when it was the popover's.
    pub(super) fn favorites_menu_key(&mut self, window: &mut MakoAppWindow, vk: u32, mods: WinModifiers) -> bool {
        const TAB: u32 = 0x09;
        const RETURN: u32 = 0x0D;
        const ESCAPE: u32 = 0x1B;
        const SPACE: u32 = 0x20;
        const END: u32 = 0x23;
        const HOME: u32 = 0x24;
        const LEFT: u32 = 0x25;
        const UP: u32 = 0x26;
        const RIGHT: u32 = 0x27;
        const DOWN: u32 = 0x28;
        let (Some(menu), Some(geom)) = (self.fav_menu.as_ref(), self.fav_menu_geom.as_ref()) else {
            return false;
        };
        let parts = geom.parts();
        let now = menu.hover.and_then(|p| parts.iter().position(|&q| q == p));
        let last = parts.len().saturating_sub(1);
        let step = |forward: bool| match now {
            Some(n) if forward => if n == last { 0 } else { n + 1 },
            Some(0) => last,
            Some(n) => n - 1,
            None if forward => 0,
            None => last,
        };
        let to = match vk {
            ESCAPE => {
                self.close_favorites_menu();
                self.focus_page(window);
                return true;
            }
            DOWN => step(true),
            UP => step(false),
            TAB => step(!mods.shift),
            HOME => 0,
            END => last,
            LEFT | 0x08 => {
                self.favorites_menu_back();
                return true;
            }
            RIGHT | RETURN | SPACE => {
                if let Some(part) = now.map(|n| parts[n]) {
                    let folder = matches!(part, Part::Row(n) if self.favorites_menu_row(n).is_some_and(|id| self.library.favorites_in(id).is_some()));
                    if vk != RIGHT || folder {
                        self.favorites_menu_do(window, part, mods.ctrl);
                    }
                }
                return true;
            }
            _ => return false,
        };
        self.favorites_menu_aim(parts.get(to).copied());
        true
    }

    /// The keyboard is on `part`: lit, and scrolled into sight.
    fn favorites_menu_aim(&mut self, part: Option<Part>) {
        let (Some(menu), Some(geom)) = (self.fav_menu.as_mut(), self.fav_menu_geom.as_ref()) else {
            return;
        };
        menu.hover = part;
        if let Some(Part::Row(_)) = part
            && let Some(row) = part.and_then(|p| geom.rect(p))
        {
            let (above, below) = (geom.list.y - row.y, row.bottom() - geom.list.bottom());
            if above > 0.0 {
                menu.scroll -= above;
            } else if below > 0.0 {
                menu.scroll += below;
            }
        }
        self.list_dirty = true;
        self.damage.mark(Damage::Chrome);
    }

    /// What the folder `id` holds.
    pub(super) fn folder_summary(&self, id: u64) -> String {
        super::favorites::holds(self.strings(), self.library.favorites_in(id).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(count: usize) -> Lines {
        Lines { count, open_all: true, add_this: true, ..Lines::default() }
    }

    #[test]
    fn it_hangs_from_what_was_clicked_and_stays_in_the_window() {
        for s in [1.0, 1.5, 2.0] {
            let window = (1000.0 * s, 700.0 * s);
            let button = RectF::new(900.0 * s, 8.0 * s, 36.0 * s, 36.0 * s);
            let g = geometry(lines(3), button, true, window, 0.0, s);
            assert!((g.layer.x + g.panel.right() - button.right()).abs() < 1.0);
            assert!(g.layer.y + g.panel.y > button.bottom());
            let row = g.rows[1];
            assert_eq!(g.part_at(g.layer.x + row.center_x(), g.layer.y + row.center_y()), Some(Part::Row(1)));
            // From a folder at the bar's end it is kept inside the window.
            let folder = RectF::new(950.0 * s, 56.0 * s, 40.0 * s, 22.0 * s);
            let g = geometry(lines(3), folder, false, window, 0.0, s);
            assert!(g.layer.x + g.panel.right() <= window.0);
            // From a tile low on the Start Page it goes up rather than being cut.
            let tile = RectF::new(100.0 * s, 580.0 * s, 92.0 * s, 98.0 * s);
            let g = geometry(lines(9), tile, false, window, 0.0, s);
            assert!(g.layer.y + g.panel.bottom() <= window.1 && g.layer.y + g.panel.y >= 0.0);
        }
    }

    #[test]
    fn a_long_folder_scrolls_with_its_foot_in_sight() {
        let window = (1000.0, 600.0);
        let button = RectF::new(900.0, 8.0, 36.0, 36.0);
        let g = geometry(lines(200), button, true, window, 0.0, 1.0);
        assert!(g.most_scroll > 1000.0);
        assert!(g.layer.y + g.panel.bottom() <= window.1);
        let last = g.foot.last().unwrap();
        assert_eq!(last.0, Part::ShowAll);
        assert!(last.1.bottom() <= g.panel.bottom());
        // A row that scrolled under the foot is not hit there.
        assert_eq!(g.part_at(g.layer.x + last.1.center_x(), g.layer.y + last.1.center_y()), Some(Part::ShowAll));
        let end = geometry(lines(200), button, true, window, 1e9, 1.0);
        assert!((end.rows[199].bottom() - end.list.bottom()).abs() < 1.5, "scrolled to its end, never past");
    }

    #[test]
    fn a_folder_inside_has_the_way_back_first_and_an_empty_one_says_so() {
        let button = RectF::new(900.0, 8.0, 36.0, 36.0);
        let g = geometry(Lines { back: true, count: 2, ..Lines::default() }, button, true, (1000.0, 700.0), 0.0, 1.0);
        assert_eq!(g.parts(), [Part::Back, Part::Row(0), Part::Row(1), Part::ShowAll]);
        let back = g.rect(Part::Back).unwrap();
        assert_eq!(g.part_at(g.layer.x + back.center_x(), g.layer.y + back.center_y()), Some(Part::Back));
        let empty = geometry(Lines::default(), button, true, (1000.0, 700.0), 0.0, 1.0);
        assert!(empty.empty.is_some() && empty.rows.is_empty());
    }

    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows sonari_favorites_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNGs to look at"]
    fn sonari_favorites_snapshot() {
        use super::super::favorites_page::{self as page, Captions, FavItem, Listing, PageView};
        use crate::finder_fonts::Win32FontSource;
        use mako_ui::widgets::text_field::TextField;
        use shell_core::Language;
        use shell_core::i18n::sonari_strings_in;
        use shell_core::sonari::library::Library;
        use shell_ports::FontSourcePort;
        let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let t = sonari_strings_in(Language::PtBr);
        let library = Library::from_json(
            r#"{"favorites":[
                {"title":"GitHub","url":"https://github.com/","id":1},
                {"title":"Receitas","url":"","id":2,"items":[
                    {"title":"Bolo de cenoura","url":"https://bolo.com/","id":3},
                    {"title":"Pães","url":"","id":4,"items":[]},
                    {"title":"Uma receita com um nome tão comprido que não cabe inteiro em lugar nenhum desta janela","url":"https://longa.com/uma/receita","id":5}]},
                {"title":"Notícias","url":"https://news.com/","id":6}]}"#,
        )
        .expect("a library");
        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        let icons = HashMap::new();
        let search = TextField::new("", 100);
        for (dark, s) in [(true, 1.0f32), (false, 1.0), (true, 1.5), (false, 2.0)] {
            let palette = super::super::glass_layer::inks(ThemeTokens::from_appearance(&shell_core::Appearance::default(), dark));
            let (w, h) = ((980.0 * s) as usize, (520.0 * s) as usize);
            let mut px = vec![palette.background | 0xFF00_0000; w * h];
            let area = RectF::new(0.0, 0.0, 640.0 * s, h as f32);
            let path = vec![(TOP, t.page_favorites.to_string()), (2, "Receitas".to_string())];
            let size = (Typography::BODY * s).round();
            let captions = Captions { add: t.fav_add_page, new_folder: t.fav_new_folder, undo: Some(t.fav_undo), path: path.clone() };
            let geom = page::geometry(area, s, Listing::new(&library, 2, ""), 0.0, |c| scene.text.measure_width(c, FontFace::Regular, size), &captions);
            let first = geom.shown[0].1;
            let view = PageView {
                geom: &geom,
                library: &library,
                title: "Receitas".into(),
                path,
                summary: super::super::favorites::holds(t, library.favorites_in(2).unwrap_or_default()),
                said: false,
                hovered: Some(FavItem::Line(0)),
                focus: Some(5),
                held: Some(4),
                over: Some(Drop::Between(Place { folder: 2, at: 0 }, RectF::new(first.x, first.y - s, first.width, 2.0 * s))),
                search: &search,
                search_focused: false,
                icons: &icons,
                strings: t,
            };
            {
                let mut canvas = Canvas::new(&mut px, w, h);
                scene.draw_favorites_page(&mut canvas, area, &view, &palette, s);
            }
            let entries: Vec<Entry> = library.favorites_in(2).unwrap_or_default().iter().map(entry_of).collect();
            let lines = Lines { back: true, count: entries.len(), open_all: true, add_this: true };
            let menu = geometry(lines, RectF::new(700.0 * s, 6.0 * s, 60.0 * s, 24.0 * s), false, (w as f32, h as f32), 0.0, s);
            let (mw, mh) = (menu.layer.width as usize, menu.layer.height as usize);
            let mut mp = vec![0u32; mw * mh];
            let mut pill = Pill::default();
            pill.aim(menu.rect(Part::Row(1)), false);
            draw(&mut Canvas::new(&mut mp, mw, mh), &mut scene, t, &menu, &Look { title: "Receitas", entries: &entries, scroll: 0.0, icons: &icons, pill: &pill, over: None }, &palette, s);
            let at = RectF::new(menu.layer.x + menu.panel.x, menu.layer.y + menu.panel.y, menu.panel.width, menu.panel.height);
            let over = super::super::glass_layer::set_in(&mp, menu.layer, (w, h));
            let glass = super::super::glass::panel_glass(at, RectF::new(0.0, 0.0, w as f32, h as f32), menu_look::radii(s).0);
            let rgb = super::super::glass_layer::picture_over(&px, &over, (w, h), glass, dark, s);
            let file = format!("sonari-favorites-{}-{s}x.png", if dark { "dark" } else { "light" });
            std::fs::write(dir.join(file), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
        }
    }
}
