//! Sonari's own surfaces, drawn by Sonari rather than by the engine: the Start Page, the tab
//! overview and the sidebar (Bookmarks, Reading List, History). Geometry and hit testing live
//! here with the drawing, so a click always lands on what was drawn.

use std::collections::HashMap;

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::text::FontFace;
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use shell_core::IconBitmap;
use shell_core::sonari::display_address;
use shell_core::sonari::groups::GroupId;
use shell_core::sonari::settings::site_key;
use shell_core::sonari::start::WidgetId;

use super::scene::Scene;
use super::toolbar_marks::{Icon, ROOM};
use super::widgets::Part;

/// A page or place listed somewhere: what it is called and where it goes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Entry {
    pub title: String,
    pub url: String,
    /// A second line (a Reading List item's site), when there is one.
    pub detail: String,
    pub dimmed: bool,
    /// Its number, when it is a favorite.
    pub favorite: u64,
    /// A folder of Favorites, with the first pages in it (address and title) for its tile.
    pub folder: Option<Vec<(String, String)>>,
}

impl Entry {
    pub(super) fn new(title: &str, url: &str) -> Self {
        let title = if title.trim().is_empty() {
            display_address(url)
        } else {
            title.trim().to_string()
        };
        Self {
            title,
            url: url.to_string(),
            ..Self::default()
        }
    }
}

/// Which section of the Start Page a tile or row belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Section {
    Favorites,
    Frequent,
    Reading,
    Closed,
}

/// The sidebar's lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum SidebarList {
    #[default]
    Bookmarks,
    ReadingList,
    History,
}

/// Something clickable on one of Sonari's own surfaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PageHit {
    Start(Section, usize),
    OverviewTab(usize),
    OverviewClose(usize),
    OverviewNew,
    /// A line of the sidebar.
    Side(usize),
    /// The buttons of one: a Tab Group's menu, the chevron of a set's tabs, and what closes a tab.
    SideMore(usize),
    SideOpen(usize),
    SideClose(usize),
    /// The speaker of a tab there.
    SideSound(usize),
    /// Something of the Downloads page.
    Download(super::downloads_page::PageItem),
    History(super::history_page::HistoryItem),
    /// Something of the Favorites page.
    Favorites(super::favorites_page::FavItem),
    /// The Start Page's search field (it hands over to the Smart Search field).
    StartSearch,
    /// The Start Page's Customize button, its Settings button, and its Add Shortcut tile.
    StartCustomize,
    StartSettings,
    StartAddShortcut,
    /// Something of a widget of the Start Page's; the dot of another of its pages.
    Widget(WidgetId, Part),
    StartPage(usize),
    /// The error page's Try Again.
    Retry,
    /// What shows a locked private window's tabs again.
    Unlock,
}

/// Which of the Start Page's parts are drawn: all of them, or only those that move with the page's
/// middle (kept as one picture while a bar slides), without the ones by its edges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum StartLayer {
    Whole,
    Middle,
}

/// The tab overview: a grid of the tabs' pictures, and a tile for a new one.
#[derive(Clone, Debug, Default)]
pub(super) struct OverviewGeom {
    pub tiles: Vec<RectF>,
    pub new_tab: RectF,
    pub height: f32,
}

pub(super) fn overview_geometry(area: RectF, s: f32, count: usize, scroll: f32) -> OverviewGeom {
    let pad = 28.0 * s;
    let tile_w = (240.0 * s).round();
    let tile_h = (tile_w * 0.62 + 30.0 * s).round();
    let gap = 22.0 * s;
    let per_row = (((area.width - pad * 2.0 + gap) / (tile_w + gap)).floor() as usize).max(1);
    let used = per_row as f32 * (tile_w + gap) - gap;
    let left = (area.x + (area.width - used) * 0.5).round();
    let top = area.y + pad + 34.0 * s - scroll;
    let place = |n: usize| {
        let (row, col) = (n / per_row, n % per_row);
        RectF::new(
            left + col as f32 * (tile_w + gap),
            top + row as f32 * (tile_h + gap),
            tile_w,
            tile_h,
        )
    };
    let tiles: Vec<RectF> = (0..count).map(place).collect();
    let new_tab = place(count);
    let rows = (count + 1).div_ceil(per_row);
    OverviewGeom {
        tiles,
        new_tab,
        height: pad * 2.0 + 34.0 * s + rows as f32 * (tile_h + gap),
    }
}

/// The picture part of an overview tile, above its title.
pub(super) fn overview_thumb(tile: RectF, s: f32) -> RectF {
    RectF::new(tile.x, tile.y, tile.width, tile.height - 30.0 * s)
}

/// The × of an overview tile, in its first upper corner, or in the other (`right`).
pub(super) fn overview_close(tile: RectF, right: bool, s: f32) -> RectF {
    let side = (22.0 * s).round();
    let x = if right { tile.right() - 8.0 * s - side } else { tile.x + 8.0 * s };
    RectF::new(x, tile.y + 8.0 * s, side, side)
}

/// What a line of the sidebar is, as in Safari 26: the window's own tabs, the Tab Groups, and the
/// saved lists, each opening under its own line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SideRow {
    Header,
    /// The line of a set of tabs: a Tab Group's, or that of the window's own.
    Set(Option<GroupId>),
    /// A tab, by its number, in any of them.
    Tab { id: u64, pinned: bool, sound: Option<bool> },
    Saved(SidebarList),
    Item(SidebarList, usize),
    /// A favorite, by its number: a page, or a folder that opens in place.
    Favorite(u64),
    /// The Favorites page.
    AllFavorites,
    AllHistory,
    ClearHistory,
    /// Said under an open list, or folder, that holds nothing.
    Nothing,
}

/// The symbol of a line of the sidebar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Sign {
    Mark(Icon),
    /// The star of the Start Page's tab, smaller than a list's symbol.
    Star,
    /// One of the symbol font's.
    Letter(char),
    /// A profile's.
    Profile(shell_core::sonari::profiles::Symbol),
}

/// The lines of the sidebar as Safari 26 has them, in DIPs: how far they are from its sides, how
/// high they are, and how far from their start the words, the middle of a symbol and the middle of
/// a site's icon inside a list are.
const LINE_INSET: f32 = 10.0;
const LINE: f32 = 32.0;
const LINE_WORDS: f32 = 40.0;
const LINE_SIGN: f32 = 21.0;
const LINE_SITE: f32 = 24.0;
/// From the end of a line to the start of the room its small chevron is in.
pub(super) const LINE_CHEVRON: f32 = 39.0;

/// A line of the sidebar with what it shows.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SideLine {
    pub row: SideRow,
    pub entry: Entry,
    /// A symbol in place of the site's icon.
    pub glyph: Option<Sign>,
    pub selected: bool,
    pub expanded: bool,
    /// How many folders a favorite is inside.
    pub depth: usize,
}

/// How far a line starts from the sidebar's own edge, in pixels at scale `s`.
pub(super) fn indent(line: &SideLine, s: f32) -> f32 {
    let dips = match line.row {
        // Past the sixth folder they stay in line: there would be no room left for the name.
        SideRow::Favorite(_) | SideRow::Nothing => 16.0 + 14.0 * line.depth.min(6) as f32,
        SideRow::Item(..) | SideRow::AllFavorites | SideRow::AllHistory | SideRow::ClearHistory => 16.0,
        _ => 0.0,
    };
    dips * s
}

#[derive(Clone, Debug, Default)]
pub(super) struct SidebarGeom {
    pub rows: Vec<RectF>,
    pub list: RectF,
    pub height: f32,
}

/// The lines of `area` from `top` (under the marbles), scrolled by `scroll`.
pub(super) fn sidebar_geometry(area: RectF, top: f32, s: f32, lines: &[SideLine], scroll: f32) -> SidebarGeom {
    let list = RectF::new(area.x, top, area.width, (area.bottom() - top).max(0.0));
    let mut y = list.y + 2.0 * s - scroll;
    let mut rows = Vec::with_capacity(lines.len());
    for line in lines {
        let h = match line.row {
            SideRow::Item(SidebarList::ReadingList, _) => 44.0,
            _ => LINE,
        } * s;
        let inset = (LINE_INSET * s).round();
        rows.push(RectF::new(area.x + inset, y, area.width - inset * 2.0, h.round()));
        y += h.round();
    }
    SidebarGeom {
        rows,
        list,
        height: y + scroll - list.y + 12.0 * s,
    }
}

impl SidebarGeom {
    pub(super) fn hit(&self, x: f32, y: f32, lines: &[SideLine]) -> Option<PageHit> {
        if !self.list.contains(x, y) {
            return None;
        }
        let n = self.rows.iter().position(|r| r.contains(x, y))?;
        let row = lines.get(n)?.row;
        (!matches!(row, SideRow::Header | SideRow::Nothing)).then(|| super::group_side::part_at(row, n, self.rows[n], x))
    }
}

/// A colour for a site without an icon, always the same for the same site.
fn site_colour(url: &str) -> u32 {
    const COLOURS: [u32; 8] = [
        0xFF_0A84FF, 0xFF_30D158, 0xFF_FF9F0A, 0xFF_FF375F, 0xFF_BF5AF2, 0xFF_64D2FF,
        0xFF_FFD60A, 0xFF_AC8E68,
    ];
    let hash = url
        .bytes()
        .fold(2166136261u32, |h, b| (h ^ u32::from(b)).wrapping_mul(16777619));
    COLOURS[(hash % COLOURS.len() as u32) as usize]
}

/// The first letter of a site's name, for its monogram.
fn monogram(url: &str, title: &str) -> String {
    let site = site_key(url).unwrap_or_default();
    site.chars()
        .chain(title.chars())
        .find(|ch| ch.is_alphanumeric())
        .map(|ch| ch.to_uppercase().collect())
        .unwrap_or_default()
}

impl Scene {
    /// A site's icon in `rect`: its favicon on a plate, or a monogram in its colour.
    pub(super) fn draw_site_icon(
        &mut self,
        canvas: &mut Canvas<'_>,
        rect: RectF,
        url: &str,
        title: &str,
        icons: &HashMap<String, IconBitmap>,
        palette: &Palette,
    ) {
        let radius = (rect.height * 0.22).round();
        match site_key(url).and_then(|key| icons.get(&key)) {
            Some(icon) => {
                canvas.fill_rounded_rect(rect, radius, palette.card | 0xFF00_0000);
                canvas.stroke_rounded_rect_specular(
                    rect,
                    radius,
                    palette.card_rim,
                    palette.card_rim_low,
                );
                let side = (rect.height * 0.56).round();
                let inner = RectF::new(
                    (rect.center_x() - side * 0.5).round(),
                    (rect.center_y() - side * 0.5).round(),
                    side,
                    side,
                );
                canvas.blit_bitmap(icon, inner, 1.0);
            }
            None => {
                canvas.fill_rounded_rect(rect, radius, site_colour(url));
                let letter = monogram(url, title);
                self.text.draw_text_centered(
                    canvas,
                    &letter,
                    rect,
                    FontFace::Semibold,
                    (rect.height * 0.46).round(),
                    0xFF_FFFFFF,
                );
            }
        }
    }

    /// The icon of `entry` beside its name, in a line or in the bar: too small for a plate, a
    /// site's fills `rect`.
    pub(super) fn draw_line_icon(&mut self, canvas: &mut Canvas<'_>, rect: RectF, entry: &Entry, icons: &HashMap<String, IconBitmap>, palette: &Palette) {
        if entry.folder.is_some() {
            let mask = self.glyphs.mask(cup::FOLDER, rect.height.round() as u32);
            canvas.blit_centered_mask(mask, rect.center_x(), rect.center_y(), palette.blue);
        } else if let Some(icon) = site_key(&entry.url).and_then(|key| icons.get(&key)) {
            canvas.blit_bitmap(icon, rect, 1.0);
        } else {
            self.draw_site_icon(canvas, rect, &entry.url, &entry.title, icons, palette);
        }
    }

    /// The tile of `entry` in `rect`: its site's icon, or a folder's, which holds the icons of its
    /// first pages, as the Start Page of Safari shows them.
    pub(super) fn draw_entry_icon(&mut self, canvas: &mut Canvas<'_>, rect: RectF, entry: &Entry, icons: &HashMap<String, IconBitmap>, palette: &Palette) {
        let Some(pages) = &entry.folder else {
            return self.draw_site_icon(canvas, rect, &entry.url, &entry.title, icons, palette);
        };
        let side = rect.height;
        if pages.is_empty() {
            canvas.fill_rounded_rect(rect, (side * 0.22).round(), with_alpha(palette.primary, 0.08));
            let mask = self.glyphs.mask(cup::FOLDER, (side * 0.5).round() as u32);
            canvas.blit_centered_mask(mask, rect.center_x(), rect.center_y(), palette.blue);
            return;
        }
        let radius = (side * 0.22).round();
        canvas.fill_rounded_rect(rect, radius, with_alpha(palette.primary, if palette.dark { 0.12 } else { 0.08 }));
        canvas.stroke_rounded_rect_specular(rect, radius, palette.card_rim, palette.card_rim_low);
        let (pad, gap) = ((side * 0.13).round(), (side * 0.08).round());
        let small = ((side - pad * 2.0 - gap) * 0.5).floor();
        for (n, (url, title)) in pages.iter().take(4).enumerate() {
            let at = RectF::new(rect.x + pad + (n % 2) as f32 * (small + gap), rect.y + pad + (n / 2) as f32 * (small + gap), small, small);
            self.draw_site_icon(canvas, at, url, title, icons, palette);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_overview(
        &mut self,
        canvas: &mut Canvas<'_>,
        area: RectF,
        geom: &OverviewGeom,
        tabs: &[Entry],
        active: usize,
        previews: &[Option<&IconBitmap>],
        title: &str,
        icons: &HashMap<String, IconBitmap>,
        hovered: Option<PageHit>,
        close_right: bool,
        palette: &Palette,
        dark: bool,
        s: f32,
    ) {
        let mut canvas = canvas.with_clip(mako_ui::canvas::ClipRect::from_rect_f(area));
        canvas.fill_rect(area, if dark { super::night::dusk(0xFF_1C1C1E) } else { 0xFF_E9E9EE });
        let head = RectF::new(area.x, area.y + 18.0 * s, area.width, 30.0 * s);
        self.text.draw_text_centered(
            &mut canvas,
            title,
            head,
            FontFace::Semibold,
            (17.0 * s).round(),
            palette.primary,
        );
        let radius = (12.0 * s).round();
        for (n, (&tile, entry)) in geom.tiles.iter().zip(tabs).enumerate() {
            let thumb = overview_thumb(tile, s);
            canvas.draw_rounded_shadow(thumb, radius, 10.0 * s, 3.0 * s, 0x33_000000);
            canvas.fill_rounded_rect(thumb, radius, palette.background | 0xFF00_0000);
            if let Some(Some(picture)) = previews.get(n) {
                let mut clip = canvas.with_clip(mako_ui::canvas::ClipRect::from_rect_f(thumb));
                // The top of the page, as wide as the tile.
                let k = thumb.width / picture.width.max(1) as f32;
                let shown = RectF::new(thumb.x, thumb.y, thumb.width, picture.height as f32 * k);
                clip.blit_bitmap(picture, shown, 1.0);
            } else {
                let side = (thumb.height * 0.34).round();
                let icon = RectF::new(
                    (thumb.center_x() - side * 0.5).round(),
                    (thumb.center_y() - side * 0.5).round(),
                    side,
                    side,
                );
                self.draw_site_icon(&mut canvas, icon, &entry.url, &entry.title, icons, palette);
            }
            if n == active {
                canvas.focus_ring(thumb, radius, with_alpha(palette.blue, 0.9), s);
            }
            let label = RectF::new(tile.x + 22.0 * s, thumb.bottom() + 4.0 * s, tile.width - 24.0 * s, 24.0 * s);
            let small = RectF::new(tile.x, label.y + 4.0 * s, 16.0 * s, 16.0 * s);
            self.draw_site_icon(&mut canvas, small, &entry.url, &entry.title, icons, palette);
            self.text.draw_text_in_rect(
                &mut canvas,
                &entry.title,
                label,
                FontFace::Regular,
                (Typography::FOOTNOTE * s).round(),
                palette.primary,
            );
            let over = matches!(hovered, Some(PageHit::OverviewTab(k) | PageHit::OverviewClose(k)) if k == n);
            if over {
                let close = overview_close(tile, close_right, s);
                canvas.fill_rounded_rect(close, close.height * 0.5, with_alpha(0xFF_000000, 0.55));
                let mask = self.glyphs.mask(cup::XMARK, (10.0 * s).round() as u32);
                canvas.blit_centered_mask(mask, close.center_x(), close.center_y(), 0xFF_FFFFFF);
            }
        }
        let plus = overview_thumb(geom.new_tab, s);
        let over = hovered == Some(PageHit::OverviewNew);
        canvas.fill_rounded_rect(plus, radius, with_alpha(palette.primary, if over { 0.10 } else { 0.05 }));
        let mask = self.glyphs.mask(cup::PLUS, (28.0 * s).round() as u32);
        canvas.blit_centered_mask(mask, plus.center_x(), plus.center_y(), palette.secondary);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_sidebar(
        &mut self,
        canvas: &mut Canvas<'_>,
        area: RectF,
        geom: &SidebarGeom,
        lines: &[SideLine],
        icons: &HashMap<String, IconBitmap>,
        hovered: Option<PageHit>,
        look: &super::group_side::SideLook<'_>,
        palette: &Palette,
        dark: bool,
        s: f32,
    ) {
        let mut canvas = canvas.with_clip(mako_ui::canvas::ClipRect::from_rect_f(area));
        // Glass: what is behind the window shows through, blurred, as in Safari's sidebar.
        canvas.clear_rect(area);
        canvas.fill_rect(area, look.tone.unwrap_or(if dark { super::night::dusk(0xC0_1C1C1F) } else { 0xB4_EDEDF0 }));
        let line_w = s.round().max(1.0);
        canvas.fill_rect(RectF::new(area.right() - line_w, area.y, line_w, area.height), palette.separator);
        let mut inside = canvas.with_clip(mako_ui::canvas::ClipRect::from_rect_f(geom.list));
        let size = (Typography::BODY * s).round();
        for (n, (line, &rect)) in lines.iter().zip(&geom.rows).enumerate() {
            if !inside.is_visible(rect) {
                continue;
            }
            if self.draw_group_line(&mut inside, n, line, rect, icons, hovered, look, palette, dark) {
                continue;
            }
            if line.row == SideRow::Header {
                self.text.draw_text_in_rect(
                    &mut inside,
                    &line.entry.title,
                    // Nearer to what it is over than to what is above it.
                    RectF::new(rect.x + 8.0 * s, rect.y + 12.0 * s, rect.width - 16.0 * s, rect.height - 12.0 * s),
                    FontFace::Semibold,
                    (Typography::FOOTNOTE * s).round(),
                    palette.secondary,
                );
                continue;
            }
            if line.row == SideRow::Nothing {
                let x = rect.x + (LINE_SITE - 8.0) * s + indent(line, s);
                self.text.draw_text_in_rect(&mut inside, &line.entry.title, RectF::new(x, rect.y, (rect.right() - x).max(4.0), rect.height), FontFace::Regular, size, palette.secondary);
                continue;
            }
            let over = hovered == Some(PageHit::Side(n));
            if line.selected {
                inside.fill_rounded_rect(rect, (8.0 * s).round(), with_alpha(palette.primary, if dark { 0.16 } else { 0.10 }));
            } else if over {
                inside.fill_rounded_rect(rect, (8.0 * s).round(), with_alpha(palette.primary, 0.06));
            }
            let indent = indent(line, s);
            let side = (16.0 * s).round();
            let first = rect.height.min((LINE * s).round());
            let cx = rect.x + if indent > 0.0 { LINE_SITE } else { LINE_SIGN } * s + indent;
            let cy = rect.y + first * 0.5;
            let ink = if line.selected && look.tone.is_none() { palette.blue } else { palette.primary };
            let (sign_ink, chevron_ink) = super::glass::side_ink(dark);
            match line.glyph {
                Some(sign) => {
                    let ink = if line.selected { palette.blue } else { sign_ink };
                    self.side_sign(&mut inside, sign, cx, cy, ink, s);
                }
                None => {
                    let icon = RectF::new((cx - side * 0.5).round(), (cy - side * 0.5).round(), side, side);
                    self.draw_line_icon(&mut inside, icon, &line.entry, icons, palette);
                }
            }
            let x = rect.x + LINE_WORDS * s + indent;
            let chevron = matches!(line.row, SideRow::Saved(_)) || line.entry.folder.is_some();
            let right = rect.right() - if chevron { 30.0 * s } else { 8.0 * s };
            let color = if line.entry.dimmed { palette.secondary } else { ink };
            if line.entry.detail.is_empty() {
                self.text.draw_text_in_rect(&mut inside, &line.entry.title, RectF::new(x, rect.y, (right - x).max(4.0), first), FontFace::Regular, size, color);
            } else {
                self.text.draw_text_in_rect(&mut inside, &line.entry.title, RectF::new(x, rect.y + 4.0 * s, (right - x).max(4.0), 20.0 * s), FontFace::Regular, size, color);
                self.text.draw_text_in_rect(&mut inside, &line.entry.detail, RectF::new(x, rect.y + 22.0 * s, (right - x).max(4.0), 18.0 * s), FontFace::Regular, (Typography::FOOTNOTE * s).round(), palette.secondary);
            }
            if chevron {
                let mark = if line.expanded { Icon::Opened } else { Icon::Closed };
                self.marks.draw(&mut inside, mark, rect.right() - LINE_CHEVRON * s, cy - ROOM * 0.5 * s, chevron_ink, s);
            }
        }
        self.draw_side_landing(&mut inside, look, palette, s);
    }

    /// The symbol of a line of the sidebar, the middle of its place at `(cx, cy)`.
    pub(super) fn side_sign(&mut self, canvas: &mut Canvas<'_>, sign: Sign, cx: f32, cy: f32, ink: u32, s: f32) {
        match sign {
            Sign::Mark(mark) => self.marks.draw(canvas, mark, cx - ROOM * 0.5 * s, cy - ROOM * 0.5 * s, ink, s),
            Sign::Star => super::marks::star(canvas, cx, cy + 0.3 * s, 6.6 * s, 0.9 * s, 0.0, ink, |_, _| 0.0),
            Sign::Letter(letter) => self.sign(canvas, letter, 19.0 * s, cx, cy, ink),
            Sign::Profile(symbol) => self.profile_marks.draw(canvas, symbol, (cx, cy), 18.0 * s, ink),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_overview_has_a_tile_per_tab_and_one_for_a_new_tab() {
        let area = RectF::new(0.0, 52.0, 1200.0, 800.0);
        let g = overview_geometry(area, 1.0, 5, 0.0);
        assert_eq!(g.tiles.len(), 5);
        assert!(g.new_tab.x > g.tiles[0].x || g.new_tab.y > g.tiles[0].y);
        for pair in g.tiles.windows(2) {
            assert!(pair[0].right() <= pair[1].x || pair[1].y > pair[0].y);
        }
    }

    #[test]
    fn the_sidebar_lines_go_down_under_the_marbles_and_headers_are_not_hit() {
        let line = |row| SideLine {
            row,
            entry: Entry::new("x", "https://x.com"),
            glyph: None,
            selected: false,
            expanded: false,
            depth: 0,
        };
        let lines = vec![
            line(SideRow::Set(None)),
            line(SideRow::Header),
            line(SideRow::Tab { id: 1, pinned: false, sound: None }),
            line(SideRow::Saved(SidebarList::Bookmarks)),
            line(SideRow::Favorite(7)),
        ];
        let area = RectF::new(0.0, 0.0, 264.0, 700.0);
        let g = sidebar_geometry(area, 52.0, 1.0, &lines, 0.0);
        assert!(g.rows[0].y >= 52.0);
        for pair in g.rows.windows(2) {
            assert!(pair[0].bottom() <= pair[1].y);
        }
        let header = g.rows[1];
        assert_eq!(g.hit(header.center_x(), header.center_y(), &lines), None);
        let item = g.rows[4];
        assert_eq!(g.hit(item.center_x(), item.center_y(), &lines), Some(PageHit::Side(4)));
        let deeper = SideLine { depth: 2, ..lines[4].clone() };
        assert!(indent(&deeper, 1.0) > indent(&lines[4], 1.0) && indent(&lines[4], 1.0) > indent(&lines[3], 1.0));
        assert_eq!(monogram("https://www.github.com", ""), "G");
        assert_eq!(site_colour("https://a.com"), site_colour("https://a.com"));
    }
}
