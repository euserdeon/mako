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
use shell_core::sonari::settings::site_key;

use super::scene::Scene;

/// A page or place listed somewhere: what it is called and where it goes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Entry {
    pub title: String,
    pub url: String,
    /// A second line (a Reading List item's site), when there is one.
    pub detail: String,
    pub dimmed: bool,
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
            detail: String::new(),
            dimmed: false,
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
    /// Something of the Downloads page.
    Download(super::downloads_page::PageItem),
    History(super::history_page::HistoryItem),
    /// The Start Page's search field (it hands over to the Smart Search field).
    StartSearch,
    /// The Start Page's Customize button, its Settings button, and its Add Shortcut tile.
    StartCustomize,
    StartSettings,
    StartAddShortcut,
    /// The error page's Try Again.
    Retry,
}

/// What the Start Page shows.
#[derive(Clone, Debug, Default)]
pub(super) struct StartData {
    pub favorites: Vec<Entry>,
    pub frequent: Vec<Entry>,
    pub reading: Vec<Entry>,
    pub closed: Vec<Entry>,
    pub private: bool,
    /// The system monitor has a row.
    pub monitor: bool,
    /// Favorites end with a tile to add a shortcut.
    pub shortcut: bool,
    /// The picture behind has a credit to show.
    pub credit: bool,
}

impl StartData {
    pub(super) fn entry(&self, section: Section, index: usize) -> Option<&Entry> {
        match section {
            Section::Favorites => self.favorites.get(index),
            Section::Frequent => self.frequent.get(index),
            Section::Reading => self.reading.get(index),
            Section::Closed => self.closed.get(index),
        }
    }
}

/// The Start Page's workspace, as drawn: its words and its measures.
pub(super) struct StartWork<'a> {
    pub customize: &'a str,
    pub add_shortcut: &'a str,
    pub monitor: Option<MonitorView<'a>>,
    /// The picture's title and credit, when it is the Space picture.
    pub credit: Option<String>,
}

/// The system monitor: its title, then each measure's name and value.
pub(super) struct MonitorView<'a> {
    pub title: &'a str,
    pub cells: [(&'a str, String); 4],
}

/// Where everything of the Start Page goes, scrolled by `scroll` pixels.
#[derive(Clone, Debug, Default)]
pub(super) struct StartGeom {
    pub search: RectF,
    /// The buttons at the page's top right: Settings, then Customize.
    pub settings: RectF,
    pub customize: RectF,
    /// The system monitor's panel and its four measures.
    pub monitor: Option<(RectF, [RectF; 4])>,
    pub add_shortcut: Option<RectF>,
    /// Where the picture's credit goes, at the page's foot.
    pub credit: Option<RectF>,
    /// The frosted panel behind each section.
    pub panels: Vec<RectF>,
    pub note: Option<RectF>,
    pub headings: Vec<(Section, RectF)>,
    pub items: Vec<(PageHit, RectF)>,
    /// The whole content's height, for how far it scrolls.
    pub height: f32,
}

const TILE_W: f32 = 92.0;
const TILE_H: f32 = 98.0;
const ICON: f32 = 60.0;

pub(super) fn start_geometry(area: RectF, s: f32, data: &StartData, scroll: f32) -> StartGeom {
    let column = (760.0 * s).min(area.width - 96.0 * s).max(200.0 * s);
    let left = (area.x + (area.width - column) * 0.5).round();
    let top = area.y + 56.0 * s;
    let mut y = top - scroll;
    let mut geom = StartGeom::default();
    let search_w = (600.0 * s).min(column);
    geom.search = RectF::new(
        (area.x + (area.width - search_w) * 0.5).round(),
        y,
        search_w,
        (46.0 * s).round(),
    );
    y = geom.search.bottom() + 48.0 * s;
    // Settings and Customize stay at the page's top right, as Chrome's New Tab has them.
    let button_h = (30.0 * s).round();
    geom.customize = RectF::new((area.right() - 24.0 * s - 132.0 * s).round(), (area.y + 16.0 * s).round(), (132.0 * s).round(), button_h);
    geom.settings = RectF::new(geom.customize.x - 8.0 * s - button_h, geom.customize.y, button_h, button_h);
    if data.monitor {
        // As wide as the sections' panels, their contents on the same line.
        let pad = 18.0 * s;
        let panel = RectF::new(left - pad, geom.search.bottom() + 26.0 * s, column + pad * 2.0, (80.0 * s).round());
        let cell_w = column / 4.0;
        let cells = std::array::from_fn(|n| RectF::new(left + cell_w * n as f32, panel.y + 30.0 * s, cell_w, 40.0 * s));
        geom.monitor = Some((panel, cells));
        y = panel.bottom() + 40.0 * s;
    }
    if data.credit {
        geom.credit = Some(RectF::new(area.x + 24.0 * s, area.bottom() - 34.0 * s, area.width - 48.0 * s, 22.0 * s));
    }
    if data.private {
        let note = RectF::new(left, y, column, (86.0 * s).round());
        geom.note = Some(note);
        y = note.bottom() + 28.0 * s;
    }
    let heading_h = (28.0 * s).round();
    let tiles = |geom: &mut StartGeom, y: &mut f32, section: Section, count: usize| {
        geom.headings.push((section, RectF::new(left, *y, column, heading_h)));
        *y += heading_h + 6.0 * s;
        let per_row = ((column / (TILE_W * s)).floor() as usize).max(1);
        let rows = count.div_ceil(per_row).max(1);
        for n in 0..count {
            let (row, col) = (n / per_row, n % per_row);
            geom.items.push((
                PageHit::Start(section, n),
                RectF::new(
                    left + col as f32 * TILE_W * s,
                    *y + row as f32 * TILE_H * s,
                    TILE_W * s,
                    TILE_H * s,
                ),
            ));
        }
        // An empty section keeps a line for what it says instead.
        let tall = if count == 0 { 26.0 * s } else { rows as f32 * TILE_H * s };
        *y += tall + 46.0 * s;
    };
    tiles(&mut geom, &mut y, Section::Favorites, data.favorites.len() + usize::from(data.shortcut));
    if data.shortcut
        && let Some((hit, rect)) = geom.items.pop()
    {
        debug_assert!(matches!(hit, PageHit::Start(Section::Favorites, _)));
        geom.add_shortcut = Some(rect);
    }
    if !data.frequent.is_empty() {
        tiles(&mut geom, &mut y, Section::Frequent, data.frequent.len());
    }
    let rows = |geom: &mut StartGeom, y: &mut f32, section: Section, count: usize, row_h: f32| {
        geom.headings.push((section, RectF::new(left, *y, column, heading_h)));
        *y += heading_h + 4.0 * s;
        for n in 0..count {
            geom.items.push((
                PageHit::Start(section, n),
                RectF::new(left, *y, column, row_h),
            ));
            *y += row_h + 2.0 * s;
        }
        *y += 44.0 * s;
    };
    if !data.reading.is_empty() {
        rows(&mut geom, &mut y, Section::Reading, data.reading.len(), (46.0 * s).round());
    }
    if !data.closed.is_empty() {
        rows(&mut geom, &mut y, Section::Closed, data.closed.len(), (30.0 * s).round());
    }
    // Each section sits on a panel of its own, with room around it.
    let pad = 18.0 * s;
    for &(section, heading) in &geom.headings {
        let mut panel = heading;
        for (hit, rect) in &geom.items {
            if matches!(hit, PageHit::Start(sec, _) if *sec == section) {
                let right = panel.right().max(rect.right());
                let bottom = panel.bottom().max(rect.bottom());
                panel = RectF::new(panel.x.min(rect.x), panel.y, right - panel.x.min(rect.x), bottom - panel.y);
            }
        }
        if section == Section::Favorites {
            if let Some(tile) = geom.add_shortcut {
                panel = RectF::new(panel.x.min(tile.x), panel.y, panel.right().max(tile.right()) - panel.x.min(tile.x), tile.bottom().max(panel.bottom()) - panel.y);
            } else if data.favorites.is_empty() {
                panel.height += 30.0 * s;
            }
        }
        geom.panels.push(RectF::new(left - pad, panel.y - pad, column + pad * 2.0, panel.height + pad * 2.0));
    }
    geom.height = y + scroll - area.y + 20.0 * s;
    geom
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

pub(super) fn overview_close(tile: RectF, s: f32) -> RectF {
    let side = (22.0 * s).round();
    RectF::new(tile.x + 8.0 * s, tile.y + 8.0 * s, side, side)
}

/// What a line of the sidebar is, as in Safari 26: the Start Page, the window's tabs, and the
/// saved lists, each opening under its own line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SideRow {
    StartPage,
    Header,
    Tab(usize),
    Saved(SidebarList),
    Item(SidebarList, usize),
    AllHistory,
    ClearHistory,
}

/// A line of the sidebar with what it shows.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SideLine {
    pub row: SideRow,
    pub entry: Entry,
    /// A symbol in place of the site's icon.
    pub glyph: Option<char>,
    pub selected: bool,
    pub expanded: bool,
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
    for (n, line) in lines.iter().enumerate() {
        let h = match line.row {
            SideRow::Header => {
                if n > 0 {
                    y += 10.0 * s;
                }
                24.0
            }
            SideRow::Item(SidebarList::ReadingList, _) => 40.0,
            _ => 28.0,
        } * s;
        rows.push(RectF::new(area.x + 8.0 * s, y, area.width - 16.0 * s, h.round()));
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
        (lines.get(n)?.row != SideRow::Header).then_some(PageHit::Side(n))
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

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_start(
        &mut self,
        canvas: &mut Canvas<'_>,
        area: RectF,
        geom: &StartGeom,
        data: &StartData,
        titles: [&str; 4],
        private: (&str, &str),
        empty_favorites: &str,
        search_hint: &str,
        icons: &HashMap<String, IconBitmap>,
        hovered: Option<PageHit>,
        work: &StartWork<'_>,
        palette: &Palette,
        s: f32,
    ) {
        let mut canvas = canvas.with_clip(mako_ui::canvas::ClipRect::from_rect_f(area));
        let dark = palette.dark;
        // The search field, as Chrome's New Tab has it: a click hands over to the address.
        let field = geom.search;
        let radius = (field.height * 0.5).round();
        canvas.draw_rounded_shadow(field, radius, 14.0 * s, 4.0 * s, 0x30_000000);
        canvas.fill_rounded_rect(field, radius, if dark { 0xD0_2A2A2E } else { 0xE6_FFFFFF });
        canvas.stroke_rounded_rect_specular(field, radius, palette.panel_rim, palette.panel_rim_low);
        if hovered == Some(PageHit::StartSearch) {
            canvas.fill_rounded_rect(field, radius, with_alpha(palette.primary, 0.04));
        }
        let mask = self.glyphs.mask(cup::SEARCH, (16.0 * s).round() as u32);
        canvas.blit_centered_mask(mask, field.x + 26.0 * s, field.center_y(), palette.secondary);
        self.text.draw_text_in_rect(
            &mut canvas,
            search_hint,
            RectF::new(field.x + 46.0 * s, field.y, field.width - 60.0 * s, field.height),
            FontFace::Regular,
            (15.0 * s).round(),
            palette.secondary,
        );
        self.draw_start_work(&mut canvas, geom, work, hovered, palette, s);
        // Frosted panels over the wallpaper, one for each section.
        for &panel in &geom.panels {
            let r = (20.0 * s).round();
            canvas.draw_rounded_shadow(panel, r, 18.0 * s, 5.0 * s, 0x26_000000);
            canvas.fill_rounded_rect(panel, r, if dark { 0xA8_1C1C1F } else { 0xB8_FFFFFF });
            canvas.stroke_rounded_rect_specular(panel, r, palette.panel_rim, palette.panel_rim_low);
        }
        if let Some(note) = geom.note {
            canvas.fill_rounded_rect(note, (12.0 * s).round(), with_alpha(palette.primary, 0.06));
            let mask = self.glyphs.mask(cup::LOCK_FILL, (22.0 * s).round() as u32);
            canvas.blit_centered_mask(mask, note.x + 34.0 * s, note.center_y(), palette.primary);
            let text_x = note.x + 64.0 * s;
            let wide = note.right() - text_x - 18.0 * s;
            self.text.draw_text_in_rect(
                &mut canvas,
                private.0,
                RectF::new(text_x, note.y + 16.0 * s, wide, 22.0 * s),
                FontFace::Semibold,
                (Typography::BODY * s * 1.1).round(),
                palette.primary,
            );
            self.text.draw_text_two_lines_centered(
                &mut canvas,
                private.1,
                RectF::new(text_x, note.y + 40.0 * s, wide, 40.0 * s),
                FontFace::Regular,
                (Typography::FOOTNOTE * s).round(),
                palette.secondary,
                None,
            );
        }
        for &(section, rect) in &geom.headings {
            let title = match section {
                Section::Favorites => titles[0],
                Section::Frequent => titles[1],
                Section::Reading => titles[2],
                Section::Closed => titles[3],
            };
            self.text.draw_text_in_rect(
                &mut canvas,
                title,
                rect,
                FontFace::Semibold,
                (17.0 * s).round(),
                palette.primary,
            );
            if section == Section::Favorites && data.favorites.is_empty() && geom.add_shortcut.is_none() {
                let below = RectF::new(rect.x, rect.bottom() + 4.0 * s, rect.width, 26.0 * s);
                self.text.draw_text_in_rect(
                    &mut canvas,
                    empty_favorites,
                    below,
                    FontFace::Regular,
                    (Typography::BODY * s).round(),
                    palette.secondary,
                );
            }
        }
        if let Some(tile) = geom.add_shortcut {
            self.draw_add_shortcut(&mut canvas, tile, work.add_shortcut, hovered == Some(PageHit::StartAddShortcut), palette, s);
        }
        for &(hit, rect) in &geom.items {
            let PageHit::Start(section, n) = hit else {
                continue;
            };
            let Some(entry) = data.entry(section, n) else {
                continue;
            };
            let over = hovered == Some(hit);
            match section {
                Section::Favorites | Section::Frequent => {
                    if over {
                        canvas.fill_rounded_rect(
                            rect,
                            (10.0 * s).round(),
                            with_alpha(palette.primary, 0.06),
                        );
                    }
                    let icon = RectF::new(
                        (rect.center_x() - ICON * s * 0.5).round(),
                        rect.y + 6.0 * s,
                        (ICON * s).round(),
                        (ICON * s).round(),
                    );
                    self.draw_site_icon(&mut canvas, icon, &entry.url, &entry.title, icons, palette);
                    let label = RectF::new(
                        rect.x + 4.0 * s,
                        icon.bottom() + 6.0 * s,
                        rect.width - 8.0 * s,
                        28.0 * s,
                    );
                    self.text.draw_text_two_lines_centered(
                        &mut canvas,
                        &entry.title,
                        label,
                        FontFace::Regular,
                        (Typography::FOOTNOTE * s).round(),
                        palette.primary,
                        None,
                    );
                }
                Section::Reading | Section::Closed => {
                    if over {
                        canvas.fill_rounded_rect(
                            rect,
                            (8.0 * s).round(),
                            with_alpha(palette.primary, 0.06),
                        );
                    }
                    let side = (rect.height - 12.0 * s).min(28.0 * s).round();
                    let icon = RectF::new(rect.x + 8.0 * s, (rect.center_y() - side * 0.5).round(), side, side);
                    self.draw_site_icon(&mut canvas, icon, &entry.url, &entry.title, icons, palette);
                    let x = icon.right() + 10.0 * s;
                    let wide = rect.right() - x - 8.0 * s;
                    let size = (Typography::BODY * s).round();
                    if entry.detail.is_empty() {
                        self.text.draw_text_in_rect(
                            &mut canvas,
                            &entry.title,
                            RectF::new(x, rect.y, wide, rect.height),
                            FontFace::Regular,
                            size,
                            palette.primary,
                        );
                    } else {
                        let half = rect.height * 0.5;
                        self.text.draw_text_in_rect(
                            &mut canvas,
                            &entry.title,
                            RectF::new(x, rect.y + 4.0 * s, wide, half - 2.0 * s),
                            FontFace::Semibold,
                            size,
                            if entry.dimmed { palette.secondary } else { palette.primary },
                        );
                        self.text.draw_text_in_rect(
                            &mut canvas,
                            &entry.detail,
                            RectF::new(x, rect.y + half, wide, half - 4.0 * s),
                            FontFace::Regular,
                            (Typography::FOOTNOTE * s).round(),
                            palette.secondary,
                        );
                    }
                }
            }
        }
    }

    /// The workspace's own pieces: Settings and Customize, the system monitor, the Add Shortcut
    /// tile and the picture's credit.
    fn draw_start_work(&mut self, canvas: &mut Canvas<'_>, geom: &StartGeom, work: &StartWork<'_>, hovered: Option<PageHit>, palette: &Palette, s: f32) {
        let dark = palette.dark;
        let face = if dark { 0xB8_26262A } else { 0xC8_FFFFFF };
        for (hit, rect, glyph, label) in [
            (PageHit::StartSettings, geom.settings, cup::GEAR_ALT, None),
            (PageHit::StartCustomize, geom.customize, cup::SLIDER_HORIZONTAL_3, Some(work.customize)),
        ] {
            let r = (rect.height * 0.5).round();
            canvas.draw_rounded_shadow(rect, r, 10.0 * s, 2.0 * s, 0x22_000000);
            canvas.fill_rounded_rect(rect, r, face);
            if hovered == Some(hit) {
                canvas.fill_rounded_rect(rect, r, with_alpha(palette.primary, 0.08));
            }
            canvas.stroke_rounded_rect_specular(rect, r, palette.panel_rim, palette.panel_rim_low);
            let mask = self.glyphs.mask(glyph, (14.0 * s).round() as u32);
            match label {
                Some(label) => {
                    canvas.blit_centered_mask(mask, rect.x + 18.0 * s, rect.center_y(), palette.primary);
                    let text = RectF::new(rect.x + 32.0 * s, rect.y, rect.width - 40.0 * s, rect.height);
                    self.text.draw_text_in_rect(canvas, label, text, FontFace::Regular, (Typography::FOOTNOTE * s).round(), palette.primary);
                }
                None => canvas.blit_centered_mask(mask, rect.center_x(), rect.center_y(), palette.primary),
            }
        }
        if let (Some((panel, cells)), Some(monitor)) = (geom.monitor, work.monitor.as_ref()) {
            let r = (20.0 * s).round();
            canvas.draw_rounded_shadow(panel, r, 18.0 * s, 5.0 * s, 0x26_000000);
            canvas.fill_rounded_rect(panel, r, if dark { 0xA8_1C1C1F } else { 0xB8_FFFFFF });
            canvas.stroke_rounded_rect_specular(panel, r, palette.panel_rim, palette.panel_rim_low);
            let title = RectF::new(panel.x + 18.0 * s, panel.y + 10.0 * s, panel.width - 36.0 * s, 20.0 * s);
            self.text.draw_text_in_rect(canvas, monitor.title, title, FontFace::Semibold, (Typography::FOOTNOTE * s).round(), palette.secondary);
            for (cell, (name, value)) in cells.iter().zip(&monitor.cells) {
                let top = RectF::new(cell.x, cell.y, cell.width - 8.0 * s, 22.0 * s);
                self.text.draw_text_in_rect(canvas, value, top, FontFace::Semibold, (17.0 * s).round(), palette.primary);
                let below = RectF::new(cell.x, cell.y + 22.0 * s, cell.width - 8.0 * s, 16.0 * s);
                self.text.draw_text_in_rect(canvas, name, below, FontFace::Regular, (Typography::CAPTION * s).round(), palette.secondary);
            }
        }
        if let (Some(rect), Some(credit)) = (geom.credit, work.credit.as_deref()) {
            // Over the picture: a soft shadow under the words so they read on any sky.
            let size = (Typography::CAPTION * s).round();
            let wide = self.text.measure_width(credit, FontFace::Regular, size).min(rect.width);
            let pill = RectF::new(rect.x - 8.0 * s, rect.y, wide + 16.0 * s, rect.height);
            canvas.fill_rounded_rect(pill, (pill.height * 0.5).round(), if dark { 0x66_000000 } else { 0x80_FFFFFF });
            self.text.draw_text_in_rect(canvas, credit, RectF::new(rect.x, rect.y, wide + 2.0, rect.height), FontFace::Regular, size, palette.primary);
        }
    }

    /// The tile that adds a shortcut, at the end of Favorites.
    fn draw_add_shortcut(&mut self, canvas: &mut Canvas<'_>, rect: RectF, label: &str, over: bool, palette: &Palette, s: f32) {
        if over {
            canvas.fill_rounded_rect(rect, (10.0 * s).round(), with_alpha(palette.primary, 0.06));
        }
        let icon = RectF::new((rect.center_x() - ICON * s * 0.5).round(), rect.y + 6.0 * s, (ICON * s).round(), (ICON * s).round());
        let r = (14.0 * s).round();
        canvas.fill_rounded_rect(icon, r, with_alpha(palette.primary, if over { 0.12 } else { 0.07 }));
        canvas.stroke_rounded_rect_specular(icon, r, palette.panel_rim, palette.panel_rim_low);
        let mask = self.glyphs.mask(cup::PLUS, (22.0 * s).round() as u32);
        canvas.blit_centered_mask(mask, icon.center_x(), icon.center_y(), palette.blue);
        let text = RectF::new(rect.x + 4.0 * s, icon.bottom() + 6.0 * s, rect.width - 8.0 * s, 28.0 * s);
        self.text.draw_text_two_lines_centered(canvas, label, text, FontFace::Regular, (Typography::FOOTNOTE * s).round(), palette.primary, None);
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
        palette: &Palette,
        dark: bool,
        s: f32,
    ) {
        let mut canvas = canvas.with_clip(mako_ui::canvas::ClipRect::from_rect_f(area));
        canvas.fill_rect(area, if dark { 0xFF_1C1C1E } else { 0xFF_E9E9EE });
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
                let close = overview_close(tile, s);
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
        palette: &Palette,
        dark: bool,
        s: f32,
    ) {
        let mut canvas = canvas.with_clip(mako_ui::canvas::ClipRect::from_rect_f(area));
        // Glass: what is behind the window shows through, blurred, as in Safari's sidebar.
        canvas.clear_rect(area);
        canvas.fill_rect(area, if dark { 0xC0_1C1C1F } else { 0xB4_EDEDF0 });
        let line_w = s.round().max(1.0);
        canvas.fill_rect(RectF::new(area.right() - line_w, area.y, line_w, area.height), palette.separator);
        let mut inside = canvas.with_clip(mako_ui::canvas::ClipRect::from_rect_f(geom.list));
        let size = (Typography::BODY * s).round();
        for (n, (line, &rect)) in lines.iter().zip(&geom.rows).enumerate() {
            if !inside.is_visible(rect) {
                continue;
            }
            if line.row == SideRow::Header {
                self.text.draw_text_in_rect(
                    &mut inside,
                    &line.entry.title,
                    RectF::new(rect.x + 8.0 * s, rect.y, rect.width - 16.0 * s, rect.height),
                    FontFace::Semibold,
                    (Typography::FOOTNOTE * s).round(),
                    palette.secondary,
                );
                continue;
            }
            let over = hovered == Some(PageHit::Side(n));
            if line.selected {
                inside.fill_rounded_rect(rect, (7.0 * s).round(), with_alpha(palette.primary, if dark { 0.16 } else { 0.10 }));
            } else if over {
                inside.fill_rounded_rect(rect, (7.0 * s).round(), with_alpha(palette.primary, 0.06));
            }
            let indent = if matches!(line.row, SideRow::Item(..) | SideRow::AllHistory | SideRow::ClearHistory) { 18.0 * s } else { 0.0 };
            let side = (16.0 * s).round();
            let icon = RectF::new(rect.x + 8.0 * s + indent, (rect.y + (rect.height.min(28.0 * s) - side) * 0.5).round(), side, side);
            let ink = if line.selected { palette.blue } else { palette.primary };
            match line.glyph {
                Some(glyph) => {
                    let mask = self.glyphs.mask(glyph, (side * 0.9).round() as u32);
                    inside.blit_centered_mask(mask, icon.center_x(), icon.center_y(), if line.selected { palette.blue } else { with_alpha(palette.primary, 0.7) });
                }
                None => self.draw_site_icon(&mut inside, icon, &line.entry.url, &line.entry.title, icons, palette),
            }
            let x = icon.right() + 9.0 * s;
            let chevron = matches!(line.row, SideRow::Saved(_));
            let right = rect.right() - if chevron { 24.0 * s } else { 6.0 * s };
            let color = if line.entry.dimmed { palette.secondary } else { ink };
            if line.entry.detail.is_empty() {
                self.text.draw_text_in_rect(&mut inside, &line.entry.title, RectF::new(x, rect.y, (right - x).max(4.0), rect.height.min(28.0 * s)), FontFace::Regular, size, color);
            } else {
                self.text.draw_text_in_rect(&mut inside, &line.entry.title, RectF::new(x, rect.y + 2.0 * s, (right - x).max(4.0), 20.0 * s), FontFace::Regular, size, color);
                self.text.draw_text_in_rect(&mut inside, &line.entry.detail, RectF::new(x, rect.y + 20.0 * s, (right - x).max(4.0), 18.0 * s), FontFace::Regular, (Typography::FOOTNOTE * s).round(), palette.secondary);
            }
            if chevron {
                let glyph = if line.expanded { cup::CHEVRON_DOWN } else { cup::CHEVRON_RIGHT };
                let mask = self.glyphs.mask(glyph, (10.0 * s).round() as u32);
                inside.blit_centered_mask(mask, rect.right() - 14.0 * s, rect.center_y(), palette.secondary);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(favorites: usize, reading: usize) -> StartData {
        StartData {
            favorites: (0..favorites).map(|n| Entry::new("", &format!("https://s{n}.com"))).collect(),
            reading: (0..reading).map(|n| Entry::new("R", &format!("https://r{n}.com"))).collect(),
            ..StartData::default()
        }
    }

    #[test]
    fn start_page_tiles_wrap_in_rows_and_scroll_together() {
        let area = RectF::new(0.0, 52.0, 1000.0, 700.0);
        let g = start_geometry(area, 1.0, &data(12, 2), 0.0);
        let tiles: Vec<RectF> = g.items.iter().filter(|(h, _)| matches!(h, PageHit::Start(Section::Favorites, _))).map(|(_, r)| *r).collect();
        assert_eq!(tiles.len(), 12);
        assert!(tiles[8].y > tiles[0].y, "a second row");
        assert!(tiles.iter().all(|t| t.x >= 0.0 && t.right() <= 1000.0));
        let scrolled = start_geometry(area, 1.0, &data(12, 2), 100.0);
        assert_eq!(scrolled.items[0].1.y, g.items[0].1.y - 100.0);
        assert_eq!(scrolled.height, g.height);
        assert_eq!(g.headings.len(), 2, "Favorites and the Reading List");
    }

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
        };
        let lines = vec![
            line(SideRow::StartPage),
            line(SideRow::Header),
            line(SideRow::Tab(0)),
            line(SideRow::Saved(SidebarList::Bookmarks)),
            line(SideRow::Item(SidebarList::Bookmarks, 0)),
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
        assert_eq!(monogram("https://www.github.com", ""), "G");
        assert_eq!(site_colour("https://a.com"), site_colour("https://a.com"));
    }
}
