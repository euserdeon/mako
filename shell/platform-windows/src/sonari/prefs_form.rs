//! How the settings' window looks and what of it is at a place: the row of sections on top as
//! Safari's, the forms with their names on one side of an axis and what they set on the other, the
//! pages listed on a panel beside the one shown, and the cards of what is a list.
//!
//! Where it all goes is in `prefs_place.rs`, what each section has in `prefs.rs`, what its lists and
//! pages have in `prefs_lists.rs`, and how the panel of the websites looks in `prefs_sites.rs`.

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::text::FontFace;
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use mako_ui::widgets::card::draw_card;
use mako_ui::widgets::scrollbar::draw_overlay_scrollbar;
use mako_ui::widgets::text_field::{SearchFieldLook, TextField, TextInputLook, draw_search_field, draw_text_input};
use shell_core::SonariStrings;
use shell_core::sonari::profiles::{Symbol, Tint};
use shell_core::sonari::site_list::Topic;

use super::prefs::{Control, Key, Pane, PrefHit, Row, control_text, index_of};
use super::prefs_list::{List, ListGeom, ListHit, ListState, ListView, Mark, button_ink};
use super::prefs_lists::{Page, Side, SideMark, Style};
use super::prefs_place::{GLYPH_ROOM, is_of_profiles, open_caption, side_measures};
pub(super) use super::prefs_place::{lay_out, wanted};
use super::profile_picks::{ON_LINE, line_cells, on_line};
use super::scene::{Scene, mix};

/// The window: as wide on every section, with this much over the page, and no taller than a page
/// that scrolls makes it.
pub(super) const WIDTH: f32 = 973.0;
pub(super) const CHROME: f32 = 88.0;
pub(super) const TALL: f32 = 600.0;
/// The bar with the window's name, over the row of sections.
pub(super) const BAR_H: f32 = 30.0;

/// The side of a checkbox, and what a pop-up button takes besides its words.
pub(super) const CHECK: f32 = 16.0;
pub(super) const POPUP_ROOM: f32 = 41.0;
/// From one picture to the next.
pub(super) const PICTURE_STEP: f32 = 92.0;
const PICTURE: (f32, f32) = (70.0, 48.0);
pub(super) const UPDATE_ICON: f32 = 52.0;
/// The words in the middle of a page with nothing else.
pub(super) const BIG: f32 = 15.0;

/// One row, as laid out.
#[derive(Clone, Debug)]
pub(super) struct RowGeom {
    pub key: Key,
    pub rect: RectF,
    pub control: RectF,
    /// Where its name goes.
    pub label: RectF,
    /// The button that opens its page, in a form; in a card the row does.
    pub open: Option<RectF>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct SideGeom {
    pub rect: RectF,
    pub items: Vec<(usize, RectF)>,
    pub heads: Vec<(usize, RectF)>,
    pub add: Option<RectF>,
    pub remove: Option<RectF>,
    /// How tall all of it is, and how far down it is.
    pub height: f32,
    pub scrolled: f32,
}

#[derive(Clone, Debug, Default)]
pub(super) struct PrefsGeom {
    /// The window's name, the glass at its end (or the field) and the sections.
    pub bar: RectF,
    pub search: RectF,
    pub panes: Vec<(Pane, RectF)>,
    /// The question mark in the corner, where there is something to tell.
    pub help: Option<RectF>,
    /// What is listed beside the page, and the panel the page is on then.
    pub side: Option<SideGeom>,
    pub panel: Option<RectF>,
    /// What is said over both, and the halves of the panel, on its upper edge.
    pub over: Vec<(String, RectF)>,
    pub halves: Vec<RectF>,
    /// The way back up and the icon before the heading, where there are.
    pub up: Option<RectF>,
    pub mark: Option<RectF>,
    pub heading: Option<RectF>,
    /// The marks over the words of a page with little else, and a line under them.
    pub marks: Vec<RectF>,
    pub line: Option<RectF>,
    /// Lines of words, by how they look.
    pub words: Vec<(String, RectF, Ink)>,
    pub cards: Vec<RectF>,
    pub rows: Vec<RowGeom>,
    pub list: Option<ListGeom>,
    /// The area that scrolls, and how tall what is in it is.
    pub content: RectF,
    pub height: f32,
    /// Its rows are not on cards: a button of its own opens the page of one.
    pub form: bool,
    pub scrolled: f32,
}

/// How a line of words looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ink {
    Title,
    Note,
    About,
    /// What is said over a list in its box.
    Body,
    /// In the middle of its room.
    Centred,
    /// The name of a form's group, before its first row.
    Name,
    /// Keys, before what they do, and what they do.
    Keys,
    Small,
    /// What a page with little else says.
    Big,
}

/// What the layout of a page goes by besides the page: how far down it is and the pages beside it
/// are, whether there is a way up from it, whether something is looked for in all of the settings,
/// what was done to its list and whether that can be undone.
pub(super) struct Shape<'a> {
    pub scroll: f32,
    pub side_scroll: f32,
    pub inside: bool,
    pub searching: bool,
    pub state: &'a ListState,
    pub undo: bool,
    /// What the window's own button takes of the bar's end, in DIPs.
    pub end: f32,
}

/// The pictures of a control of pictures in its rect, or the few symbols of a profile's with the
/// button for the rest of them last.
fn cells(control: &Control, rect: RectF, s: f32) -> Vec<RectF> {
    let picture = |n: usize| RectF::new((rect.x + n as f32 * PICTURE_STEP * s).round(), rect.y, (PICTURE.0 * s).round(), (PICTURE.1 * s).round());
    match control {
        Control::Pictures(all, _) => (0..all.len()).map(picture).collect(),
        Control::Symbols(_) => line_cells(rect.x, rect.y, s).to_vec(),
        _ => Vec::new(),
    }
}

/// What the `cell`th of those is: each symbol goes by its place among them all.
fn cell_hit(key: Key, control: &Control, cell: usize) -> PrefHit {
    match control {
        Control::Symbols(chosen) => on_line(*chosen).get(cell).map_or(PrefHit::Control(key), |&symbol| PrefHit::Picture(key, index_of(&Symbol::ALL, symbol))),
        _ => PrefHit::Picture(key, cell),
    }
}

impl PrefsGeom {
    /// What is at `(x, y)` of `page`, laid out so. What is in a line of its list waits while lines
    /// are chosen (`choosing`), and what only says something there takes no click: the line does.
    pub(super) fn hit_on(&self, page: &Page, choosing: bool, x: f32, y: f32) -> Option<PrefHit> {
        if self.search.contains(x, y) {
            return Some(PrefHit::Search);
        }
        if let Some((pane, _)) = self.panes.iter().find(|(_, r)| r.contains(x, y)) {
            return Some(PrefHit::Pane(*pane));
        }
        if let (Some(at), Some(side)) = (&self.side, &page.side) {
            if at.add.is_some_and(|r| r.contains(x, y)) {
                return side.adds.then_some(PrefHit::SideAdd);
            }
            if at.remove.is_some_and(|r| r.contains(x, y)) {
                return side.removes.then_some(PrefHit::SideRemove);
            }
            if at.rect.contains(x, y) {
                let &(n, rect) = at.items.iter().find(|(_, r)| r.contains(x, y))?;
                let check = side.items.get(n).is_some_and(|item| item.check.is_some());
                return Some(if check && x < rect.x + self.scale_of() * 24.0 { PrefHit::SideCheck(n) } else { PrefHit::Side(n) });
            }
        }
        if self.help.is_some_and(|r| r.contains(x, y)) {
            return Some(PrefHit::Help);
        }
        if let Some(n) = self.halves.iter().position(|half| half.contains(x, y)) {
            return Some(PrefHit::Half(n));
        }
        if !self.panel.unwrap_or(self.content).contains(x, y) {
            return None;
        }
        if self.up.is_some_and(|up| up.contains(x, y)) {
            return Some(PrefHit::Up);
        }
        let s = self.scale_of();
        for (n, (at, row)) in self.rows.iter().zip(page.groups.iter().flat_map(|g| &g.rows)).enumerate() {
            if at.open.is_some_and(|open| open.contains(x, y)) {
                return Some(PrefHit::Page(n));
            }
            if let Some(cell) = cells(&row.control, at.control, s).iter().position(|cell| RectF::new(cell.x - 4.0 * s, cell.y - 4.0 * s, cell.width + 8.0 * s, cell.height + if matches!(row.control, Control::Pictures(..)) { 28.0 * s } else { 8.0 * s }).contains(x, y)) {
                return (!row.off).then(|| cell_hit(row.key, &row.control, cell));
            }
            let whole = matches!(row.control, Control::Toggle(_));
            // A checkbox answers on its words too, as far as they go.
            let on = at.control.contains(x, y) || (whole && y >= at.rect.y && y < at.rect.bottom() && x >= at.control.x - 4.0 * s && x < at.label.right());
            if on && !matches!(row.control, Control::Info(_) | Control::Pictures(..) | Control::Symbols(_)) {
                return (!row.off && row.key != Key::Info).then_some(PrefHit::Control(row.key));
            }
            if !self.form && row.page.is_some() && at.rect.contains(x, y) {
                return Some(PrefHit::Page(n));
            }
        }
        let (list, at) = (page.list.as_ref()?, self.list.as_ref()?);
        // Its lines may scroll in less than the panel they are on.
        let seen = self.content.contains(x, y);
        if let Some(&(key, _, _)) = at.controls.iter().find(|(key, _, control)| control.contains(x, y) && (seen || !matches!(key, Key::Line(_)))) {
            let waits = matches!(key, Key::Line(n) if choosing || list.entries.get(n).is_none_or(|entry| matches!(entry.control, Some(Control::Info(_)))));
            if !waits {
                return Some(PrefHit::Control(key));
            }
        }
        at.hit(list, choosing, x, y).filter(|hit| seen || !hit.is_in_line()).map(PrefHit::List)
    }

    /// The scale it was laid out for.
    fn scale_of(&self) -> f32 {
        self.bar.height / BAR_H
    }

    /// Everything of the page moved sideways, as it comes in.
    pub(super) fn slide(&mut self, by: f32) {
        let rects = self.heading.as_mut().into_iter().chain(self.up.as_mut()).chain(self.mark.as_mut()).chain(&mut self.cards);
        for rect in rects.chain(&mut self.marks).chain(self.line.as_mut()).chain(self.words.iter_mut().map(|(_, r, _)| r)) {
            rect.x += by;
        }
        for row in &mut self.rows {
            for rect in [&mut row.rect, &mut row.control, &mut row.label].into_iter().chain(row.open.as_mut()) {
                rect.x += by;
            }
        }
        if let Some(list) = &mut self.list {
            list.slide(by);
        }
    }

    /// How far down the page, and the pages beside it, can go.
    pub(super) fn most(&self) -> f32 {
        (self.height - self.content.height).max(0.0)
    }

    pub(super) fn side_most(&self) -> f32 {
        self.side.as_ref().map_or(0.0, |side| (side.height - side.rect.height).max(0.0))
    }

    /// Where item `n` beside the page is, when it is not seen whole: how much further it has to go.
    pub(super) fn side_reveal(&self, n: usize) -> f32 {
        let Some((side, rect)) = self.side.as_ref().and_then(|side| Some((side, side.items.iter().find(|(k, _)| *k == n)?.1))) else {
            return 0.0;
        };
        let room = 8.0 * self.scale_of();
        if rect.y < side.rect.y + room {
            rect.y - side.rect.y - room
        } else {
            (rect.bottom() - side.rect.bottom() + room).max(0.0)
        }
    }

    /// Where `at` is and how round it is, for the ring of the keyboard's focus; none for what shows
    /// it in its own way (a field).
    pub(super) fn ring(&self, page: &Page, at: PrefHit, s: f32) -> Option<(RectF, f32)> {
        let pill = |r: RectF| (r, (r.height * 0.5).round());
        let low = |r: RectF| (r, (6.0 * s).round());
        Some(match at {
            PrefHit::List(ListHit::Search | ListHit::AddField) => return None,
            PrefHit::Control(Key::Homepage | Key::ProfileName) => return None,
            // The field it opens has a ring of its own.
            PrefHit::Search if self.search.width > self.search.height * 2.0 => return None,
            PrefHit::Search => pill(self.search),
            PrefHit::Pane(pane) => (self.panes.iter().find(|(p, _)| *p == pane)?.1, (8.0 * s).round()),
            PrefHit::Up => pill(self.up?),
            PrefHit::Help => pill(self.help?),
            PrefHit::Half(n) => low(*self.halves.get(n)?),
            PrefHit::Side(n) | PrefHit::SideCheck(n) => (self.side.as_ref()?.items.iter().find(|(k, _)| *k == n)?.1, (8.0 * s).round()),
            PrefHit::SideAdd => low(self.side.as_ref()?.add?),
            PrefHit::SideRemove => low(self.side.as_ref()?.remove?),
            PrefHit::Page(n) => {
                let row = self.rows.get(n)?;
                match row.open {
                    Some(open) => low(open),
                    None => (inset(row.rect, s), (8.0 * s).round()),
                }
            }
            PrefHit::List(hit) => {
                let r = self.list.as_ref()?.rect_of(page.list.as_ref()?, hit)?;
                match hit {
                    _ if hit.is_in_line() && self.list.as_ref()?.boxed => (r, (6.0 * s).round()),
                    _ if hit.is_in_line() => (inset(r, s), (8.0 * s).round()),
                    _ if self.list.as_ref()?.boxed => low(r),
                    _ => pill(r),
                }
            }
            PrefHit::Picture(key, n) => {
                let (at, row) = self.rows.iter().zip(page.groups.iter().flat_map(|g| &g.rows)).find(|(at, _)| at.key == key)?;
                let all = cells(&row.control, at.control, s);
                let (_, cell) = all.into_iter().enumerate().find(|&(cell, _)| cell_hit(key, &row.control, cell) == PrefHit::Picture(key, n))?;
                match row.control {
                    Control::Pictures(..) => (cell, (7.0 * s).round()),
                    // Outside the ring the chosen one has.
                    _ => pill(mako_ui::geom::inflate(cell, 4.0 * s)),
                }
            }
            PrefHit::Control(key) => {
                let r = self.control(key)?;
                let row = page.groups.iter().flat_map(|g| &g.rows).find(|row| row.key == key);
                match row.map(|row| &row.control) {
                    Some(Control::Update { .. } | Control::Tints(_)) => pill(r),
                    Some(Control::Symbols(_)) => pill(self.more_marks(key, s)?),
                    Some(Control::Button(_)) if page.style == Style::Explore && key == Key::ExtStore => pill(r),
                    Some(Control::Toggle(_)) => (r, (4.5 * s).round()),
                    _ => low(r),
                }
            }
        })
    }

    /// The button for the rest of the symbols, on the row of them.
    pub(super) fn more_marks(&self, key: Key, s: f32) -> Option<RectF> {
        let row = self.control(key)?;
        Some(line_cells(row.x, row.y, s)[ON_LINE])
    }

    pub(super) fn control(&self, key: Key) -> Option<RectF> {
        let own = self.rows.iter().find(|row| row.key == key).map(|row| row.control);
        own.or_else(|| self.list.as_ref()?.controls.iter().find(|(k, _, _)| *k == key).map(|(_, _, control)| *control))
    }
}

/// A row's room for the pointer, inside its card.
fn inset(row: RectF, s: f32) -> RectF {
    RectF::new(row.x + 4.0 * s, row.y + 3.0 * s, row.width - 8.0 * s, row.height - 6.0 * s)
}

pub(super) struct PrefsView<'a> {
    /// The section it is on, and the one the window still has the size of while it goes from one to
    /// another: until it is there, the page is not seen (`blank`).
    pub pane: Pane,
    pub was: Pane,
    pub blank: bool,
    /// The window is the one in front.
    pub active: bool,
    /// The extensions' own icons, by id, and the sites'.
    pub icons: &'a std::collections::HashMap<String, shell_core::IconBitmap>,
    pub site_icons: &'a std::collections::HashMap<String, shell_core::IconBitmap>,
    /// Sonari's own icon, once read, and whether a new version of it waits for the person.
    pub app_icon: Option<&'a shell_core::IconBitmap>,
    pub update_waits: bool,
    pub page: &'a Page,
    pub geom: &'a PrefsGeom,
    pub state: &'a ListState,
    /// What was last done to the list, said over it.
    pub said: Option<&'a str>,
    pub hovered: Option<PrefHit>,
    pub pressed: Option<PrefHit>,
    /// What the keyboard is on, once it was used to get there.
    pub focus: Option<PrefHit>,
    /// How much of a page coming in is still covered.
    pub veil: f32,
    /// The field typed in, and what the others say.
    pub field: Option<(Key, &'a TextField)>,
    pub homepage: &'a str,
    pub search: &'a TextField,
    pub search_focused: bool,
    pub strings: &'a SonariStrings,
}

impl PrefsView<'_> {
    fn over(&self, hit: PrefHit) -> bool {
        self.hovered == Some(hit)
    }

    fn held(&self, hit: PrefHit) -> bool {
        self.pressed == Some(hit) && self.over(hit)
    }
}

/// The colours of this window: Safari's white, or its grey, with the panels a little apart from it.
fn own_palette(palette: &Palette) -> Palette {
    let mut own = *palette;
    if palette.dark {
        (own.background, own.card) = (0xFF_2B2B2D, 0xFF_353538);
        (own.card_rim, own.card_rim_low) = (0x14_FFFFFF, 0x0A_FFFFFF);
        own.separator = 0xFF_404043;
        (own.search_top, own.search) = (0x12_FFFFFF, 0x12_FFFFFF);
        (own.search_rim, own.search_rim_low) = (0x12_FFFFFF, 0x12_FFFFFF);
    } else {
        (own.background, own.card) = (0xFF_FFFFFF, 0xFF_F6F6F7);
        (own.card_rim, own.card_rim_low) = (0x0F_000000, 0x14_000000);
        own.separator = 0xFF_E5E5E7;
        (own.search_top, own.search) = (0x0D_000000, 0x0D_000000);
        (own.search_rim, own.search_rim_low) = (0x0A_000000, 0x0A_000000);
    }
    own
}

/// The same for a field to write in, which is white with an even line around it.
pub(super) fn written_palette(palette: &Palette) -> Palette {
    let mut own = *palette;
    own.search = if palette.dark { 0x0D_FFFFFF } else { 0xFF_FFFFFF };
    (own.search_rim, own.search_rim_low) = if palette.dark { (0x2E_FFFFFF, 0x2E_FFFFFF) } else { (0x2B_000000, 0x2B_000000) };
    own
}

/// What a panel that is a little apart from the window is filled with.
fn panel_fill(palette: &Palette) -> u32 {
    if palette.dark { 0xFF_333336 } else { 0xFF_F5F5F6 }
}

/// A panel that is only outlined.
fn draw_frame(canvas: &mut Canvas<'_>, rect: RectF, radius: f32, palette: &Palette) {
    let rim = if palette.dark { 0xFF_505053 } else { 0xFF_D2D2D5 };
    canvas.stroke_rounded_rect_specular(rect, radius, rim, rim);
}

/// The colour of a kind of setting's mark beside the page: of those Safari has too, its own.
fn topic_color(topic: Topic, dark: bool) -> u32 {
    use shell_core::sonari::settings::PermissionKind as P;
    let [light, darker] = match topic {
        Topic::Reader | Topic::Darken => [0xFF_262629; 2],
        Topic::Permission(P::Screen) => [0xFF_32ADE6; 2],
        Topic::Trackers | Topic::Permission(P::Sensors) => [0xFF_28A745, 0xFF_30D158],
        Topic::AutoPlay | Topic::Zoom | Topic::Apps | Topic::Permission(P::FileEditing) => [0xFF_FF9500, 0xFF_FF9F0A],
        Topic::Permission(P::Midi) => [0xFF_FF2D55, 0xFF_FF375F],
        Topic::Permission(P::Camera | P::Microphone | P::WindowManagement | P::Clipboard) => [0xFF_8E8E93, 0xFF_98989D],
        Topic::Permission(P::Downloads) | Topic::Profile => [0xFF_AF52DE, 0xFF_BF5AF2],
        Topic::Permission(P::Notifications) => [0xFF_FF3B30, 0xFF_FF453A],
        Topic::PopUps | Topic::Permission(P::Location | P::LocalFonts) => BLUE,
    };
    if dark { darker } else { light }
}

/// The blue of the marks beside the pages, in the light and in the dark.
const BLUE: [u32; 2] = [0xFF_007AFF, 0xFF_0A84FF];

/// The colour a profile's symbol is in where there is no round under it: the first one's is grey until
/// it is given one, and another's the accent.
fn mark_colour(tint: Tint, first: bool, palette: &Palette) -> u32 {
    tint.argb().unwrap_or(if first { 0xFF_8E8E93 } else { palette.blue })
}

impl Scene {
    /// The whole of the settings' window but its Marbles.
    pub(super) fn draw_prefs(&mut self, canvas: &mut Canvas<'_>, area: RectF, view: &PrefsView<'_>, palette: &Palette, s: f32) {
        let palette = &own_palette(palette);
        let mut canvas = canvas.with_clip(ClipRect::from_rect_f(area));
        canvas.fill_rect(area, palette.background);
        self.draw_pref_tabs(&mut canvas, area, view, palette, s);
        if view.blank {
            return;
        }
        let (content, page) = (view.geom.content, view.geom.panel.unwrap_or(view.geom.content));
        if let (Some(side), Some(at)) = (&view.page.side, &view.geom.side) {
            self.draw_pref_side(&mut canvas, side, at, view, palette, s);
        }
        // The websites' panel is filled, with what is on it as dark as the window; the others are
        // outlined.
        let filled = view.page.side.as_ref().is_some_and(|side| side.items.iter().any(|item| matches!(item.mark, SideMark::Topic(_))));
        let on = if filled { panel_fill(palette) } else { palette.background };
        let palette = &if filled { Palette { card: palette.background, ..*palette } } else { *palette };
        match view.geom.panel {
            Some(panel) if filled => canvas.fill_rounded_rect(panel, (10.0 * s).round(), on),
            Some(panel) => draw_frame(&mut canvas, panel, (10.0 * s).round(), palette),
            None => {}
        }
        for (words, rect) in &view.geom.over {
            self.text.draw_text_in_rect(&mut canvas, words, *rect, FontFace::Regular, (Typography::BODY * s).round(), palette.secondary);
        }
        // What scrolls does so under the names of the halves, and not behind them.
        let seen = if view.geom.halves.is_empty() { page } else { content };
        self.draw_pref_page(&mut canvas.with_clip(ClipRect::from_rect_f(seen)), view, palette, s);
        self.draw_halves(&mut canvas, view, palette, s);
        if let Some(help) = view.geom.help {
            let hit = PrefHit::Help;
            let (fill, ink) = button_ink(palette, false, false, view.over(hit), view.held(hit));
            canvas.fill_circle(help.center_x(), help.center_y(), help.width * 0.5, fill);
            self.text.draw_text_centered(&mut canvas, "?", help, FontFace::Regular, (14.0 * s).round(), ink);
        }
        if let Some((rect, radius)) = view.focus.and_then(|at| view.geom.ring(view.page, at, s)) {
            let on = match view.focus {
                Some(PrefHit::Pane(_) | PrefHit::Search | PrefHit::SideAdd | PrefHit::SideRemove | PrefHit::Help | PrefHit::Half(_)) => area,
                Some(PrefHit::Side(_) | PrefHit::SideCheck(_)) => view.geom.side.as_ref().map_or(area, |side| side.rect),
                Some(PrefHit::List(hit)) if hit.is_in_line() => content,
                Some(PrefHit::Control(Key::Line(_))) => content,
                _ => page,
            };
            canvas.with_clip(ClipRect::from_rect_f(on)).focus_ring(rect, radius, with_alpha(palette.blue, 0.6), s);
        }
        draw_overlay_scrollbar(&mut canvas.with_clip(ClipRect::from_rect_f(content)), content, view.geom.scrolled, view.geom.most(), 1.0, false, palette, s);
        if view.veil > 0.004 {
            // Over what is on the panel, and not its edge.
            let edge = if view.geom.panel.is_some() { (12.0 * s).round() } else { 0.0 };
            let top = if view.geom.halves.is_empty() { 0.0 } else { (14.0 * s).round() };
            let under = RectF::new(page.x + edge, page.y + top + s.ceil(), page.width - edge * 2.0, page.height - top - s.ceil() * 2.0);
            canvas.fill_rect(under, with_alpha(on, view.veil.min(1.0)));
        }
    }

    /// The names of the halves of the panel: one capsule, with the one shown in the accent.
    fn draw_halves(&mut self, canvas: &mut Canvas<'_>, view: &PrefsView<'_>, palette: &Palette, s: f32) {
        let (Some(first), Some(last)) = (view.geom.halves.first(), view.geom.halves.last()) else {
            return;
        };
        let radius = (6.0 * s).round();
        let whole = RectF::new(first.x, first.y, last.right() - first.x, first.height);
        // The edge of the panel is not seen through it.
        canvas.fill_rounded_rect(whole, radius, palette.background);
        canvas.fill_rounded_rect(whole, radius, button_ink(palette, false, false, false, false).0);
        for (n, (rect, (name, _))) in view.geom.halves.iter().zip(&view.page.halves).enumerate() {
            let (hit, on) = (PrefHit::Half(n), n == view.page.half);
            if on {
                canvas.fill_rounded_rect(*rect, radius, palette.blue);
            } else if view.over(hit) {
                canvas.fill_rounded_rect(*rect, radius, with_alpha(palette.primary, if view.held(hit) { 0.12 } else { 0.06 }));
            }
            let ink = if on { 0xFF_FFFFFF } else { with_alpha(palette.primary, 0.92) };
            self.text.draw_text_centered(canvas, name, *rect, FontFace::Regular, (Typography::BODY * s).round(), ink);
        }
    }

    fn draw_pref_tabs(&mut self, canvas: &mut Canvas<'_>, area: RectF, view: &PrefsView<'_>, palette: &Palette, s: f32) {
        let t = view.strings;
        let searching = !view.search.is_empty();
        let faded = if view.active { 1.0 } else { 0.5 };
        let title = if searching { t.settings_search } else { view.was.label(t) };
        self.text.draw_text_centered(canvas, title, view.geom.bar, FontFace::Semibold, (Typography::BODY * s).round(), with_alpha(palette.primary, 0.85 * faded));
        let size = (Typography::FOOTNOTE * s).round();
        for &(pane, rect) in &view.geom.panes {
            let hit = PrefHit::Pane(pane);
            let radius = (8.0 * s).round();
            if pane == view.was && !searching {
                if palette.dark {
                    canvas.fill_rounded_rect(rect, radius, 0x05_FFFFFF);
                    canvas.stroke_rounded_rect_specular(rect, radius, 0xFF_414850, 0xFF_414850);
                } else {
                    canvas.drop_shadow(rect, radius, 7.0 * s, 1.0 * s, 0x1C_000000);
                    canvas.fill_rounded_rect(rect, radius, 0xFF_FFFFFF);
                    canvas.stroke_rounded_rect_specular(rect, radius, 0x0F_000000, 0x14_000000);
                }
            } else if view.held(hit) || view.over(hit) {
                canvas.fill_rounded_rect(rect, radius, with_alpha(palette.primary, if view.held(hit) { 0.09 } else { 0.045 }));
            }
            let on = pane == view.pane && !searching;
            let ink = with_alpha(if on { palette.blue } else { palette.primary }, if on { 1.0 } else { 0.58 } * faded);
            self.pane_marks.draw(canvas, pane, (rect.center_x(), rect.y + 16.0 * s), ink, s);
            let words = RectF::new(rect.x, rect.y + 28.0 * s, rect.width, 17.0 * s);
            self.text.draw_text_centered(canvas, pane.label(t), words, FontFace::Regular, size, ink);
            if pane == Pane::About && view.update_waits {
                let (cx, cy) = (rect.center_x() + 12.0 * s, rect.y + 7.0 * s);
                canvas.fill_circle(cx, cy, 5.0 * s, if palette.dark { 0xFF_FF453A } else { 0xFF_FF3B30 });
            }
        }
        let line = s.round().max(1.0);
        // Hardly seen, as Safari's.
        let faint = if palette.dark { 0xFF_252527 } else { 0xFF_E7E7E9 };
        canvas.fill_rect(RectF::new(area.x, (area.y + CHROME * s).round() - line, area.width, line), faint);
        let search = view.geom.search;
        if searching || view.search_focused {
            let look = SearchFieldLook { focused: view.search_focused, ..SearchFieldLook::default() };
            draw_search_field(canvas, &mut self.text, &mut self.icons, search, view.search, t.settings_search, look, palette, s);
        } else {
            let hit = PrefHit::Search;
            if view.over(hit) {
                canvas.fill_circle(search.center_x(), search.center_y(), search.width * 0.5, with_alpha(palette.primary, if view.held(hit) { 0.12 } else { 0.07 }));
            }
            let mask = self.glyphs.mask(cup::SEARCH, (14.0 * s).round() as u32);
            canvas.blit_centered_mask(mask, search.center_x(), search.center_y(), with_alpha(palette.primary, 0.6 * faded));
        }
    }

    fn draw_pref_side(&mut self, canvas: &mut Canvas<'_>, side: &Side, at: &SideGeom, view: &PrefsView<'_>, palette: &Palette, s: f32) {
        let radius = (10.0 * s).round();
        draw_frame(canvas, at.rect, radius, palette);
        let (_, _, tile) = side_measures(side);
        let line = s.round().max(1.0);
        let inner = RectF::new(at.rect.x, at.rect.y + line, at.rect.width, at.rect.height - line * 2.0);
        let mut inside = canvas.with_clip(ClipRect::from_rect_f(inner));
        let (body, small) = ((Typography::BODY * s).round(), (Typography::FOOTNOTE * s).round());
        for &(n, rect) in &at.heads {
            if let Some(item) = side.items.get(n).filter(|_| inside.is_visible(rect)) {
                self.text.draw_text_in_rect(&mut inside, &item.head, rect, FontFace::Semibold, small, with_alpha(palette.primary, 0.6));
            }
        }
        // The marks of extensions are under one another, whether or not there is a box before them; a
        // profile's has no round, and is as far from the end of its line as from its name.
        let boxes = side.items.iter().any(|item| item.check.is_some() || item.mark == SideMark::Add);
        let (before, after) = if boxes { (27.0, 6.0) } else if is_of_profiles(side) { (9.0, 9.0) } else { (10.0, 10.0) };
        for &(n, rect) in &at.items {
            let Some(item) = side.items.get(n).filter(|_| inside.is_visible(rect)) else {
                continue;
            };
            let on = side.chosen == Some(n);
            let hit = PrefHit::Side(n);
            if on {
                inside.fill_rounded_rect(rect, (8.0 * s).round(), palette.blue);
            } else if view.over(hit) || view.over(PrefHit::SideCheck(n)) {
                inside.fill_rounded_rect(rect, (8.0 * s).round(), with_alpha(palette.primary, if view.held(hit) { 0.10 } else { 0.055 }));
            }
            let x = rect.x + before * s;
            if let Some(check) = item.check {
                let side = (CHECK * s).round();
                let at = RectF::new((rect.x + 5.0 * s).round(), (rect.center_y() - side * 0.5).round(), side, side);
                self.draw_check(&mut inside, at, check, false, view.held(PrefHit::SideCheck(n)), on, palette, s);
            }
            let tile = (tile * s).round();
            let mark = RectF::new(x.round(), (rect.center_y() - tile * 0.5).round(), tile, tile);
            self.draw_side_mark(&mut inside, &item.mark, mark, on, view, palette, s);
            let x = mark.right() + after * s;
            let ink = if on { 0xFF_FFFFFF } else { palette.primary };
            self.text.draw_text_in_rect(&mut inside, &item.label, RectF::new(x, rect.y, rect.right() - 6.0 * s - x, rect.height), FontFace::Regular, body, ink);
        }
        draw_overlay_scrollbar(&mut inside, inner, at.scrolled, view.geom.side_most(), 1.0, false, palette, s);
        let (Some(add), Some(remove)) = (at.add, at.remove) else {
            return;
        };
        // One button, in two with a line between them.
        let radius = (6.0 * s).round();
        let whole = RectF::new(add.x, add.y, remove.right() - add.x, add.height);
        canvas.fill_rounded_rect(whole, radius, button_ink(palette, false, false, false, false).0);
        for (rect, hit, off) in [(add, PrefHit::SideAdd, !side.adds), (remove, PrefHit::SideRemove, !side.removes)] {
            if view.over(hit) && !off {
                canvas.fill_rounded_rect(rect, radius, with_alpha(palette.primary, if view.held(hit) { 0.12 } else { 0.06 }));
            }
            let ink = with_alpha(palette.primary, if off { 0.3 } else { 0.92 });
            let (w, h) = ((11.0 * s).round(), (1.3 * s).round().max(1.0));
            let (cx, cy) = (rect.center_x(), rect.center_y());
            canvas.fill_rect(RectF::new((cx - w * 0.5).round(), (cy - h * 0.5).round(), w, h), ink);
            if hit == PrefHit::SideAdd {
                let (x, y) = ((cx - h * 0.5).round(), (cy - w * 0.5).round());
                let half = ((cy - h * 0.5).round() - y).max(0.0);
                canvas.fill_rect(RectF::new(x, y, h, half), ink);
                canvas.fill_rect(RectF::new(x, y + half + h, h, w - half - h), ink);
            }
        }
        canvas.fill_rect(RectF::new(add.right(), add.y + (5.0 * s).round(), remove.x - add.right(), add.height - (5.0 * s).round() * 2.0), with_alpha(palette.primary, 0.16));
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_side_mark(&mut self, canvas: &mut Canvas<'_>, mark: &SideMark, rect: RectF, on: bool, view: &PrefsView<'_>, palette: &Palette, s: f32) {
        use shell_core::sonari::settings::PermissionKind as P;
        let color = match mark {
            SideMark::Topic(topic) => topic_color(*topic, palette.dark),
            SideMark::Sites => BLUE[usize::from(palette.dark)],
            SideMark::Add => {
                // A piece with no tile under it, as what there is to add has none yet.
                let ink = if on { 0xFF_FFFFFF } else { with_alpha(palette.primary, 0.75) };
                return self.pane_marks.draw(canvas, Pane::Extensions, (rect.center_x(), rect.center_y()), ink, s);
            }
            SideMark::Profile(symbol, tint, first) => {
                let ink = if on { 0xFF_FFFFFF } else { mark_colour(*tint, *first, palette) };
                return self.profile_marks.draw(canvas, *symbol, (rect.center_x(), rect.center_y()), rect.width, ink);
            }
            SideMark::Extension(id, enabled) => return self.draw_extension_mark(canvas, id, *enabled, rect, view.icons, palette, s),
        };
        let radius = (7.0 * s).round();
        canvas.fill_rounded_gradient(rect, radius, mix(color, 0xFF_FFFFFF, 0.16), mix(color, 0xFF_000000, 0.08));
        if on {
            canvas.stroke_rounded_rect_specular(rect, radius, 0x66_FFFFFF, 0x40_FFFFFF);
        }
        let glyph = match mark {
            SideMark::Topic(Topic::Permission(kind @ (P::Camera | P::Microphone | P::Location))) => {
                return self.permit_icon(canvas, *kind, false, rect.center_x(), rect.center_y(), (15.0 * s).round(), 0xFF_FFFFFF);
            }
            SideMark::Topic(topic) => match topic {
                Topic::Reader => cup::LIST_BULLET,
                Topic::Trackers => cup::EYE_SLASH,
                Topic::AutoPlay => cup::PLAY_FILL,
                Topic::Zoom => cup::SEARCH,
                Topic::Darken => cup::CIRCLE_LEFTHALF_FILL,
                Topic::PopUps => cup::RECTANGLE_ON_RECTANGLE,
                Topic::Apps => cup::SQUARE_GRID_2X2_FILL,
                Topic::Profile => return self.profile_marks.draw(canvas, Symbol::Person, (rect.center_x(), rect.center_y()), rect.width * 0.54, 0xFF_FFFFFF),
                Topic::Permission(P::Screen) => cup::TV,
                Topic::Permission(P::Notifications) => cup::BELL_FILL,
                Topic::Permission(P::Downloads) => cup::ARROW_DOWN_CIRCLE,
                Topic::Permission(P::FileEditing) => cup::PENCIL,
                Topic::Permission(P::Clipboard) => cup::DOC_ON_CLIPBOARD_FILL,
                Topic::Permission(P::LocalFonts) => cup::DOC_FILL,
                Topic::Permission(P::Midi) => cup::MUSIC_NOTE,
                Topic::Permission(P::WindowManagement) => cup::MACWINDOW,
                Topic::Permission(_) => cup::VIEWFINDER,
            },
            SideMark::Sites => cup::GLOBE,
            _ => cup::PLUS,
        };
        let mask = self.glyphs.mask(glyph, (16.0 * s).round() as u32);
        canvas.blit_centered_mask(mask, rect.center_x(), rect.center_y(), 0xFF_FFFFFF);
    }

    /// A profile's symbol on a round of its colour, on the sidebar's own row.
    pub(super) fn draw_profile_mark(&mut self, canvas: &mut Canvas<'_>, symbol: Symbol, tint: Tint, rect: RectF, palette: &Palette) {
        let deep = tint.is_deep() || tint == Tint::None;
        canvas.fill_circle(rect.center_x(), rect.center_y(), rect.width * 0.5, tint.argb().unwrap_or(palette.blue));
        self.profile_marks.draw(canvas, symbol, (rect.center_x(), rect.center_y()), rect.width * 0.58, if deep { 0xFF_FFFFFF } else { 0xD8_000000 });
    }

    fn draw_pref_page(&mut self, canvas: &mut Canvas<'_>, view: &PrefsView<'_>, palette: &Palette, s: f32) {
        let t = view.strings;
        let g = view.geom;
        let (body, small) = ((Typography::BODY * s).round(), (Typography::FOOTNOTE * s).round());
        if view.page.style == Style::Boxed {
            super::prefs_sites::draw_box(canvas, g.content, palette, s);
        }
        if let Some(up) = g.up {
            let (fill, ink) = button_ink(palette, false, false, view.over(PrefHit::Up), view.held(PrefHit::Up));
            canvas.fill_circle(up.center_x(), up.center_y(), up.width * 0.5, fill);
            let mask = self.glyphs.mask(cup::CHEVRON_LEFT, (13.0 * s).round() as u32);
            canvas.blit_centered_mask(mask, up.center_x() - s, up.center_y(), ink);
        }
        match (&view.page.mark, g.mark) {
            (Some(Mark::Site(site)), Some(rect)) => self.draw_site_mark(canvas, site, rect, view.site_icons),
            (Some(Mark::Extension(id, on)), Some(rect)) => self.draw_extension_mark(canvas, id, *on, rect, view.icons, palette, s),
            _ => {}
        }
        if let Some(heading) = g.heading {
            self.text.draw_text_in_rect(canvas, &view.page.title, heading, FontFace::Semibold, (17.0 * s).round(), palette.primary);
        }
        if !view.search.is_empty() && view.page.groups.is_empty() {
            let r = RectF::new(g.content.x, g.content.y + 40.0 * s, g.content.width, 22.0 * s);
            self.text.draw_text_centered(canvas, t.settings_no_results, r, FontFace::Regular, body, palette.secondary);
        }
        for card in &g.cards {
            if view.page.style == Style::Notice {
                canvas.fill_rounded_rect(*card, (12.0 * s).round(), panel_fill(palette));
            } else {
                draw_card(canvas, *card, palette, s);
            }
        }
        for (rect, symbol) in g.marks.iter().zip([Symbol::Person, Symbol::Badge, Symbol::Study]) {
            if view.page.style == Style::Notice {
                self.draw_key_tile(canvas, *rect, palette, s);
            } else {
                self.profile_marks.draw(canvas, symbol, (rect.center_x(), rect.center_y()), rect.width * 0.84, with_alpha(palette.primary, 0.30));
            }
        }
        if let Some(line) = g.line {
            canvas.fill_rect(line, palette.separator);
        }
        let mut above = f32::MIN;
        for (n, (row, at)) in view.page.groups.iter().flat_map(|group| &group.rows).zip(&g.rows).enumerate() {
            let joined = !g.form && (at.rect.y - above).abs() < 0.5;
            above = at.rect.bottom();
            if canvas.is_visible(at.rect) {
                if joined {
                    let x = at.rect.x + 14.0 * s;
                    canvas.fill_rect(RectF::new(x, at.rect.y, at.rect.right() - 14.0 * s - x, s.round().max(1.0)), palette.separator);
                }
                self.draw_pref_row(canvas, view, n, row, at, palette, s);
            }
        }
        for (words, rect, ink) in &g.words {
            if !canvas.is_visible(*rect) {
                continue;
            }
            match ink {
                Ink::Title => self.text.draw_text_in_rect(canvas, words, *rect, FontFace::Semibold, body, palette.primary),
                Ink::Note => self.text.draw_text_in_rect(canvas, words, *rect, FontFace::Regular, small, palette.secondary),
                Ink::About => self.text.draw_text_in_rect(canvas, words, *rect, FontFace::Regular, body, palette.secondary),
                Ink::Body => self.text.draw_text_in_rect(canvas, words, *rect, FontFace::Regular, body, with_alpha(palette.primary, 0.92)),
                Ink::Centred => self.text.draw_text_centered(canvas, words, *rect, FontFace::Regular, small, palette.secondary),
                Ink::Name => self.text.draw_text_right(canvas, words, *rect, FontFace::Regular, body, with_alpha(palette.primary, 0.92)),
                Ink::Keys => self.text.draw_text_right(canvas, words, *rect, FontFace::Regular, small, with_alpha(palette.primary, 0.92)),
                Ink::Small => self.text.draw_text_in_rect(canvas, words, *rect, FontFace::Regular, small, with_alpha(palette.primary, 0.92)),
                Ink::Big => self.text.draw_text_in_rect(canvas, words, *rect, FontFace::Regular, (BIG * s).round(), with_alpha(palette.primary, 0.5)),
            }
        }
        if let (Some(list), Some(geom)) = (&view.page.list, &g.list) {
            let of_list = |hit: Option<PrefHit>| match hit {
                Some(PrefHit::List(hit)) => Some(hit),
                Some(PrefHit::Control(Key::Line(n))) => Some(ListHit::Line(n)),
                _ => None,
            };
            let shown = ListView {
                list,
                geom,
                state: view.state,
                hovered: of_list(view.hovered),
                // One of its controls is held, and not the line it is in.
                pressed: view.pressed.filter(|hit| matches!(hit, PrefHit::List(_))).and_then(|hit| of_list(Some(hit))),
                sites: view.site_icons,
                extensions: view.icons,
                strings: t,
                said: view.said,
            };
            if geom.boxed {
                self.draw_sites(canvas, &shown, g.content, palette, s);
            } else {
                self.draw_list(canvas, &shown, palette, s);
            }
            for &(key, rect, control) in &geom.controls {
                // Those of its lines go where these do.
                let mut on = canvas.with_clip(ClipRect::from_rect_f(if matches!(key, Key::Line(_)) { g.content } else { g.panel.unwrap_or(g.content) }));
                if on.is_visible(rect) {
                    let chosen = geom.boxed && matches!(key, Key::Line(n) if list.entries.get(n).is_some_and(|entry| view.state.chosen.contains(&entry.id)));
                    let palette = &if chosen { super::prefs_sites::on_accent(palette) } else { *palette };
                    self.draw_list_control(&mut on, view, list, key, control, palette, s);
                }
            }
        }
    }

    /// The mark of the passwords: a key on a tile, as an app's icon.
    fn draw_key_tile(&mut self, canvas: &mut Canvas<'_>, rect: RectF, palette: &Palette, s: f32) {
        let radius = (rect.width * 0.24).round();
        canvas.fill_rounded_gradient(rect, radius, mix(palette.blue, 0xFF_FFFFFF, 0.22), palette.blue);
        self.pane_marks.draw(canvas, Pane::Passwords, (rect.center_x(), rect.center_y()), 0xFF_FFFFFF, s * 0.8);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_pref_row(&mut self, canvas: &mut Canvas<'_>, view: &PrefsView<'_>, n: usize, row: &Row, at: &RowGeom, palette: &Palette, s: f32) {
        let body = (Typography::BODY * s).round();
        let hit = PrefHit::Control(at.key);
        let faded = if row.off { 0.35 } else { 1.0 };
        if matches!(row.control, Control::Update { .. }) {
            return self.draw_update(canvas, row, at.rect, at.control, view.app_icon, view.over(hit), palette, s);
        }
        let page = PrefHit::Page(n);
        let mut label = at.label;
        if let Some(open) = at.open {
            let caption = open_caption(row, view.strings).unwrap_or_default();
            // Those one under another are small.
            let size = if view.page.columns { Typography::FOOTNOTE } else { Typography::BODY };
            self.draw_push(canvas, open, caption, size, view.over(page), view.held(page), false, palette, s);
        } else if let Some((_, said)) = &row.page {
            let over = view.over(page);
            if over {
                canvas.fill_rounded_rect(inset(at.rect, s), (8.0 * s).round(), with_alpha(palette.primary, if view.held(page) { 0.09 } else { 0.05 }));
            }
            let mask = self.glyphs.mask(cup::CHEVRON_RIGHT, (11.0 * s).round() as u32);
            canvas.blit_centered_mask(mask, at.rect.right() - 18.0 * s, at.rect.center_y(), with_alpha(palette.primary, if over { 0.55 } else { 0.3 }));
            // What it says of the page gives way to the name of the row.
            let named = self.text.measure_width(&row.label, FontFace::Regular, body) + 14.0 * s;
            let wide = (self.text.measure_width(said, FontFace::Regular, body) + 2.0).min((label.width - named).max(0.0));
            let words = RectF::new(label.right() - wide, at.rect.y, wide, at.rect.height);
            self.text.draw_text_in_rect(canvas, said, words, FontFace::Regular, body, palette.secondary);
            label.width -= wide;
        }
        if label.width > 0.0 {
            self.text.draw_text_in_rect(canvas, &row.label, label, FontFace::Regular, body, with_alpha(palette.primary, 0.92 * faded));
        }
        match &row.control {
            Control::Toggle(on) => self.draw_check(canvas, at.control, *on, row.off, view.held(hit), false, palette, s),
            Control::Choice(..) => {
                self.draw_popup(canvas, at.control, control_text(row), row.glyph.is_some(), row.off, view.over(hit), view.held(hit), palette, s);
                if let Some(glyph) = row.glyph {
                    let ink = with_alpha(palette.primary, 0.9 * faded);
                    self.symbols.draw(canvas, glyph, (at.control.x + 19.0 * s, at.control.center_y()), ink, s);
                }
            }
            Control::Button(caption) if view.page.style == Style::Explore && at.key == Key::ExtStore => {
                let (fill, ink) = button_ink(palette, false, row.off, view.over(hit), view.held(hit));
                canvas.fill_rounded_rect(at.control, (at.control.height * 0.5).round(), fill);
                self.pane_marks.draw(canvas, Pane::Extensions, (at.control.x + 22.0 * s, at.control.center_y()), ink, s * 0.66);
                let words = RectF::new(at.control.x + 36.0 * s, at.control.y, at.control.width - 48.0 * s, at.control.height);
                self.text.draw_text_in_rect(canvas, caption, words, FontFace::Regular, body, ink);
            }
            Control::Button(caption) => self.draw_push(canvas, at.control, caption, Typography::BODY, view.over(hit), view.held(hit), row.off, palette, s),
            Control::Info(value) => self.text.draw_text_right(canvas, value, at.control, FontFace::Regular, body, palette.secondary),
            Control::Pictures(names, chosen) => self.draw_pictures(canvas, view, at, &row.control, names, *chosen, palette, s),
            Control::Symbols(chosen) => {
                let all = cells(&row.control, at.control, s);
                for (cell, symbol) in all.iter().zip(on_line(*chosen)) {
                    let hit = PrefHit::Picture(at.key, index_of(&Symbol::ALL, symbol));
                    self.draw_symbol(canvas, symbol, *cell, 0.11, symbol == *chosen, view.over(hit), view.held(hit), palette, s);
                }
                if let Some(more) = all.last() {
                    self.draw_more(canvas, *more, view.over(hit), view.held(hit), palette, s);
                }
            }
            Control::Tints(tint) => self.draw_well(canvas, *tint, at.control, view.over(hit), view.held(hit), palette, s),
            Control::Text => {
                let own = if at.key == Key::Homepage { view.homepage } else { &view.page.title };
                let shown = TextField::new(own, 2048);
                let field = view.field.filter(|(key, _)| *key == at.key).map(|(_, field)| field);
                let look = TextInputLook { focused: field.is_some(), radius_dip: 6.0, ..TextInputLook::default() };
                draw_text_input(canvas, &mut self.text, at.control, field.unwrap_or(&shown), "", look, &written_palette(palette), s);
            }
            Control::Update { .. } => {}
        }
    }

    /// A control of the list that ends the page: of a line, or the list's own order and filter.
    #[allow(clippy::too_many_arguments)]
    fn draw_list_control(&mut self, canvas: &mut Canvas<'_>, view: &PrefsView<'_>, list: &List, key: Key, control: RectF, palette: &Palette, s: f32) {
        let Some(row) = list.row(key, view.strings) else {
            return;
        };
        let hit = PrefHit::Control(key);
        // While lines are chosen, what is in them waits.
        let waits = view.state.choosing && matches!(key, Key::Line(_));
        match &row.control {
            Control::Toggle(on) => self.draw_check(canvas, control, *on, waits, view.held(hit), false, palette, s),
            Control::Choice(..) => self.draw_popup(canvas, control, control_text(&row), false, waits, view.over(hit), view.held(hit), palette, s),
            Control::Button(caption) => self.draw_push(canvas, control, caption, Typography::BODY, view.over(hit), view.held(hit), waits, palette, s),
            Control::Info(value) => self.text.draw_text_right(canvas, value, control, FontFace::Regular, (Typography::BODY * s).round(), palette.secondary),
            _ => {}
        }
    }

    /// A checkbox; `bare` on a row in the accent, where its own would not be seen.
    #[allow(clippy::too_many_arguments)]
    fn draw_check(&mut self, canvas: &mut Canvas<'_>, rect: RectF, on: bool, off: bool, held: bool, bare: bool, palette: &Palette, s: f32) {
        let radius = (4.5 * s).round();
        let faded = if off { 0.35 } else { 1.0 };
        let (fill, tick) = match (on, bare) {
            (true, false) => (palette.blue, 0xFF_FFFFFF),
            (true, true) => (0xFF_FFFFFF, palette.blue),
            (false, true) => (0x40_FFFFFF, 0),
            (false, false) => (with_alpha(palette.primary, if held { 0.18 } else { 0.10 }), 0),
        };
        let fill = if on && held { super::scene::mix(fill, 0xFF_000000, 0.14) } else { fill };
        canvas.fill_rounded_rect(rect, radius, with_alpha(fill, faded));
        if on {
            super::dialog::draw_tick(canvas, rect, with_alpha(tick, if off { 0.8 } else { 1.0 }), s);
        }
    }

    /// A push button, with its words `size` DIPs tall.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_push(&mut self, canvas: &mut Canvas<'_>, rect: RectF, caption: &str, size: f32, over: bool, held: bool, off: bool, palette: &Palette, s: f32) {
        let (fill, ink) = button_ink(palette, false, off, over, held);
        canvas.fill_rounded_rect(rect, (6.0 * s).round(), fill);
        self.text.draw_text_centered(canvas, caption, rect, FontFace::Regular, (size * s).round(), ink);
    }

    /// The button of a menu of choices, with what is chosen; `marked` leaves room for a symbol before
    /// it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_popup(&mut self, canvas: &mut Canvas<'_>, rect: RectF, caption: &str, marked: bool, off: bool, over: bool, held: bool, palette: &Palette, s: f32) {
        let (fill, ink) = button_ink(palette, false, off, over && !off, held);
        canvas.fill_rounded_rect(rect, (6.0 * s).round(), fill);
        let before = if marked { 12.0 + GLYPH_ROOM } else { 12.0 };
        let words = RectF::new(rect.x + before * s, rect.y, rect.width - (before + 22.0) * s, rect.height);
        // A folder inside another is so in the menu; here it goes by its name alone.
        self.text.draw_text_in_rect(canvas, caption.trim_start(), words, FontFace::Regular, (Typography::BODY * s).round(), ink);
        let (x, y) = (rect.right() - 13.0 * s, rect.center_y());
        let thick = 1.3 * s;
        for (tip, foot) in [(-4.4, -1.7), (4.4, 1.7)] {
            super::marks::stroke(canvas, (x - 2.8 * s, y + foot * s), (x, y + tip * s), thick, ink);
            super::marks::stroke(canvas, (x, y + tip * s), (x + 2.8 * s, y + foot * s), thick, ink);
        }
    }

    /// The layouts of the tabs, each as a little window.
    #[allow(clippy::too_many_arguments)]
    fn draw_pictures(&mut self, canvas: &mut Canvas<'_>, view: &PrefsView<'_>, at: &RowGeom, control: &Control, names: &[String], chosen: usize, palette: &Palette, s: f32) {
        let px = |v: f32| (v * s).round();
        for (n, (cell, name)) in cells(control, at.control, s).into_iter().zip(names).enumerate() {
            let hit = PrefHit::Picture(at.key, n);
            let radius = px(6.0);
            if n == chosen {
                let ring = px(3.0);
                canvas.fill_rounded_rect(RectF::new(cell.x - ring, cell.y - ring, cell.width + ring * 2.0, cell.height + ring * 2.0), radius + ring, palette.blue);
            }
            // A corner of a window on a desktop of our own.
            let lit = if view.held(hit) { 0.18 } else if view.over(hit) { 0.10 } else { 0.0 };
            let paper = [0xFF_4C86F0, 0xFF_35BDB9].map(|argb| mix(argb, palette.primary, lit));
            canvas.fill_rounded_gradient(cell, radius, paper[0], paper[1]);
            let (window, page, piece) = if palette.dark { (0xFF_47474B, 0xFF_333336, 0xFF_78787E) } else { (0xFF_ECECEF, 0xFF_FFFFFF, 0xFF_BFBFC5) };
            let (left, top) = (cell.x + px(8.0), cell.y + px(9.0));
            canvas.fill_rounded_rect(RectF::new(left, top, cell.right() - left, cell.bottom() - top), radius, window);
            // It goes on past the picture: only the picture is round there.
            canvas.fill_rect(RectF::new(cell.right() - radius, top, radius, radius), window);
            canvas.fill_rect(RectF::new(left, cell.bottom() - radius, radius, radius), window);
            for (n, argb) in [0xFF_FF5F57, 0xFF_FEBC2E, 0xFF_28C840].into_iter().enumerate() {
                canvas.fill_circle(left + (5.0 + n as f32 * 4.0) * s, top + 5.0 * s, 1.35 * s, argb);
            }
            // The page under the bars, or beside the sidebar.
            let (x, y) = [(8.0, 27.0), (8.0, 19.0), (30.0, 19.0), (8.0, 28.0)][n.min(3)];
            let under = RectF::new(cell.x + px(x), cell.y + px(y), cell.right() - cell.x - px(x), cell.bottom() - cell.y - px(y));
            canvas.fill_rounded_rect(under, radius, page);
            canvas.fill_rect(RectF::new(under.x, under.y, under.width, under.height - radius), page);
            canvas.fill_rect(RectF::new(under.x, under.bottom() - radius, radius, radius), page);
            let mut bar = |x: f32, y: f32, w: f32, h: f32, argb: u32| {
                canvas.fill_rounded_rect(RectF::new(cell.x + px(x), cell.y + px(y), px(w), px(h)), px(h) * 0.5, argb);
            };
            let accent = palette.blue;
            match n {
                // The address over the tabs, on lines apart.
                0 => {
                    bar(29.0, 12.0, 28.0, 4.0, piece);
                    bar(12.0, 20.0, 26.0, 4.0, accent);
                    bar(41.0, 20.0, 26.0, 4.0, piece);
                }
                // All on one line.
                1 => {
                    bar(26.0, 12.0, 20.0, 4.0, accent);
                    bar(48.0, 12.0, 9.0, 4.0, piece);
                    bar(59.0, 12.0, 9.0, 4.0, piece);
                }
                // Down the sidebar.
                2 => {
                    bar(35.0, 12.0, 28.0, 4.0, piece);
                    bar(12.0, 21.0, 14.0, 4.0, accent);
                    bar(12.0, 28.0, 14.0, 4.0, piece);
                    bar(12.0, 35.0, 14.0, 4.0, piece);
                }
                // Drops: each a round of its own.
                _ => {
                    bar(29.0, 12.0, 28.0, 4.0, piece);
                    for (n, x) in [27.0, 34.0, 41.0, 48.0, 55.0].into_iter().enumerate() {
                        bar(x, 20.0, 5.0, 5.0, if n == 0 { accent } else { piece });
                    }
                }
            }
            for (n, w) in [30.0, 22.0].into_iter().enumerate() {
                bar(x + 5.0, y + 5.0 + n as f32 * 6.0, w, 2.0, with_alpha(piece, 0.6));
            }
            let words = RectF::new(cell.x - px(11.0), cell.y + px(53.0), cell.width + px(22.0), px(18.0));
            self.text.draw_text_centered(canvas, name, words, FontFace::Regular, px(Typography::BODY), with_alpha(palette.primary, 0.92));
        }
    }

    /// The row of Sonari itself: its icon, how it stands with newer versions, how much of one came
    /// and the button for what comes next.
    #[allow(clippy::too_many_arguments)]
    fn draw_update(
        &mut self,
        canvas: &mut Canvas<'_>,
        row: &Row,
        rect: RectF,
        button: RectF,
        icon: Option<&shell_core::IconBitmap>,
        over: bool,
        palette: &Palette,
        s: f32,
    ) {
        let Control::Update { detail, progress, caption, main } = &row.control else {
            return;
        };
        let side = (UPDATE_ICON * s).round();
        let icon_rect = RectF::new((rect.x + 14.0 * s).round(), (rect.center_y() - side * 0.5).round(), side, side);
        if let Some(icon) = icon {
            canvas.blit_bitmap(icon, icon_rect, 1.0);
        }
        let x = icon_rect.right() + 14.0 * s;
        let end = if caption.is_empty() { rect.right() - 14.0 * s } else { button.x - 14.0 * s };
        let wide = (end - x).max(4.0);
        let body = (Typography::BODY * s).round();
        let small = (Typography::FOOTNOTE * s).round();
        let line_h = (18.0 * s).round();
        let bar_h = (4.0 * s).round().max(2.0);
        // The lines there are, one under the other, in the middle of the row.
        let gap = (if progress.is_some() { 6.0 } else { 2.0 } * s).round();
        let mut tall = line_h;
        if progress.is_some() {
            tall += gap + bar_h;
        }
        if !detail.is_empty() {
            tall += gap + line_h;
        }
        let mut y = (rect.center_y() - tall * 0.5).round();
        self.text.draw_text_in_rect(canvas, &row.label, RectF::new(x, y, wide, line_h), FontFace::Semibold, body, palette.primary);
        y += line_h + gap;
        if let Some(progress) = progress {
            let rail = RectF::new(x, y, wide, bar_h);
            canvas.fill_rounded_rect(rail, bar_h * 0.5, palette.track);
            let done = (wide * progress).round();
            if done >= 1.0 {
                canvas.fill_rounded_rect(RectF::new(x, y, done.max(bar_h), bar_h), bar_h * 0.5, palette.blue);
            }
            y += bar_h + gap;
        }
        if !detail.is_empty() {
            self.text.draw_text_in_rect(canvas, detail, RectF::new(x, y, wide, line_h), FontFace::Regular, small, palette.secondary);
        }
        if caption.is_empty() {
            return;
        }
        if *main {
            let fill = if over { super::scene::mix(palette.blue, 0xFF_FFFFFF, 0.14) } else { palette.blue };
            canvas.fill_rounded_rect(button, (button.height * 0.5).round(), fill);
            self.text.draw_text_centered(canvas, caption, button, FontFace::Semibold, body, 0xFF_FFFFFF);
        } else {
            canvas.fill_rounded_rect(button, (7.0 * s).round(), with_alpha(palette.primary, if over { 0.13 } else { 0.08 }));
            self.text.draw_text_centered(canvas, caption, button, FontFace::Regular, body, palette.primary);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::prefs_page_tests::{Shot, sample};
    use super::super::prefs_places::Place;
    use super::*;
    use crate::finder_fonts::Win32FontSource;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;
    use shell_ports::FontSourcePort;

    #[test]
    fn the_sections_stand_in_a_row_that_fits_in_every_language_and_scale() {
        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        let full = sample(3, 3);
        for (lang, s) in Language::ALL.into_iter().flat_map(|lang| [1.0, 1.25, 1.5, 2.0].map(|s| (lang, s))) {
            let t = sonari_strings_in(lang);
            let shot = Shot::of(&full, Place::of(Pane::General));
            let (w, h) = shot.window(&mut scene, t, s);
            let (page, geom) = shot.placed(&mut scene, t, RectF::new(0.0, 0.0, w as f32, h as f32), s);
            assert_eq!(geom.panes.len(), Pane::ALL.len());
            assert!(geom.panes.windows(2).all(|p| p[0].1.right() <= p[1].1.x), "{lang:?}: one beside the other");
            assert!(geom.panes[0].1.x >= 0.0 && geom.panes[12].1.right() <= w as f32, "{lang:?} at {s}: {:?}", geom.panes[12]);
            for &(pane, rect) in &geom.panes {
                assert_eq!(geom.hit_on(&page, false, rect.center_x(), rect.center_y()), Some(PrefHit::Pane(pane)));
            }
            assert_eq!(geom.hit_on(&page, false, geom.search.center_x(), geom.search.center_y()), Some(PrefHit::Search));
        }
    }

    #[test]
    fn a_form_is_seen_whole_and_its_controls_are_one_under_another() {
        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        let (full, t) = (sample(3, 3), sonari_strings_in(Language::EnUs));
        for pane in [Pane::General, Pane::Appearance, Pane::Tabs, Pane::AutoFill, Pane::Passwords, Pane::Search, Pane::Security, Pane::Privacy, Pane::Profiles, Pane::Advanced] {
            let shot = Shot::of(&full, Place::of(pane));
            let (w, h) = shot.window(&mut scene, t, 1.0);
            let (page, geom) = shot.placed(&mut scene, t, RectF::new(0.0, 0.0, w as f32, h as f32), 1.0);
            assert!(!matches!(page.style, Style::Cards | Style::Boxed), "{pane:?}");
            assert!(geom.most() <= 0.0, "{pane:?} scrolls by {}", geom.most());
            let rows: Vec<&RowGeom> = geom.rows.iter().collect();
            assert!(rows.iter().all(|row| row.control.right() <= w as f32 && row.control.bottom() <= h as f32), "{pane:?}");
            for row in rows.iter().filter(|row| row.key != Key::Info) {
                let hit = geom.hit_on(&page, false, row.control.x + 4.0, row.control.center_y());
                assert!(hit.is_some() || page.row(row.key, t).is_some_and(|row| row.off), "{pane:?} {:?}", row.key);
            }
        }
    }
}
