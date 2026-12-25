//! The Tab Groups on the sidebar, as Safari 26 has them: the window's own tabs, then the groups,
//! each a line with its tabs under it, opened and closed by its chevron. A line under the pointer
//! shows what it has: a group its menu, a tab the button that closes it.
//!
//! The sidebar can have the keyboard: the line chosen has the accent's colour then, and Up and Down
//! go from line to line. A group is named on its own line, and moved by dragging it.

use std::collections::HashMap;

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::text::FontFace;
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use mako_ui::widgets::text_field::{FieldEvent, FieldStyle, TextField};
use shell_core::IconBitmap;
use shell_core::i18n::fill;
use shell_core::sonari::groups::GroupId;
use shell_core::sonari::settings::TabLayout;
use shell_core::sonari::{OwnPage, START_URL, own_page};
use shell_ui::AnchorPlacement;

use super::glass;
use super::glide::Scrolls;
use super::layout::Hit;
use super::prefs_lists::profile_name;
use super::pages::{Entry, PageHit, SideLine, SideRow, SidebarGeom, SidebarList, Sign, LINE_CHEVRON};
use super::scene::{Badge, Scene, field_style};
use super::tab_groups::State;
use super::toolbar_marks::{Icon, ROOM};
use super::{Damage, SonariApp, command_for, group_marks, tokens};
use crate::app_kit::clipboard::SystemClipboard;
use crate::app_kit::input::{to_ui_key, to_ui_modifiers};
use crate::app_window::{MakoAppWindow, WinModifiers, vk};

/// In DIPs. A line's height, and how far from its start the middle of a symbol and the words are:
/// of a set, and of a tab under it.
const LINE: f32 = 32.0;
const SET: (f32, f32) = (21.0, 40.0);
const TAB: (f32, f32) = (40.0, 56.0);
/// How far from its end the middles of its buttons are, and how far from there they answer.
const MORE: f32 = 40.0;
const CHEVRON: f32 = 20.0;
const CLOSE: f32 = 19.0;
const SOUND: f32 = 42.0;
const REACH: f32 = 10.0;
/// The field a group is named in: from the line's start, before its end, and its height.
const FIELD: (f32, f32, f32) = (34.0, 8.0, 22.0);
/// How far the pointer goes with the button down before a group comes along.
const SLACK: f32 = 5.0;

/// What of the sidebar is dragged by the window itself. A tab whose page others can open goes as a
/// drag of Windows' own instead (`carry.rs`).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grip {
    Group(GroupId),
    Tab(u64),
}

/// A group, or a tab, with the button down on it.
#[derive(Clone, Copy, Debug)]
pub(super) struct Held {
    what: Grip,
    from: (f32, f32),
    moved: bool,
    /// Before which of them it would go, and the line that says so.
    over: Option<(usize, RectF)>,
}

/// Where on the sidebar a tab, or a link, would go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum SideLanding {
    /// To the end of a set, its line lit.
    Onto(Option<GroupId>),
    /// Among the tabs of one, before the `n`th, a line saying so.
    Among(Option<GroupId>, usize, RectF),
}

/// What part of line `n` is under `x`: one of its buttons, or itself.
pub(super) fn part_at(row: SideRow, n: usize, rect: RectF, x: f32) -> PageHit {
    let s = rect.height / LINE;
    let on = |from_end: f32| (x - (rect.right() - from_end * s)).abs() <= REACH * s;
    match row {
        SideRow::Set(Some(_)) if on(MORE) => PageHit::SideMore(n),
        SideRow::Set(_) if on(CHEVRON) => PageHit::SideOpen(n),
        SideRow::Tab { pinned: false, .. } if on(CLOSE) => PageHit::SideClose(n),
        SideRow::Tab { sound: Some(_), .. } if on(SOUND) => PageHit::SideSound(n),
        _ => PageHit::Side(n),
    }
}

/// Where a group is named, on its line.
fn field_rect(line: RectF) -> RectF {
    let s = line.height / LINE;
    let (x, h) = (line.x + FIELD.0 * s, (FIELD.2 * s).round());
    RectF::new(x.round(), (line.center_y() - h * 0.5).round(), (line.right() - FIELD.1 * s - x).round(), h)
}

fn name_style(palette: &Palette, s: f32) -> FieldStyle {
    field_style(palette, s)
}

/// Where a group let go at `y` goes: before the `n`th of `blocks`, each the top and the bottom of a
/// group with its tabs, or after the last.
fn place_between(blocks: &[(f32, f32)], y: f32) -> Option<(usize, f32)> {
    let last = blocks.last()?;
    let edges = blocks.iter().map(|b| b.0).chain(std::iter::once(last.1)).enumerate();
    edges.min_by(|a, b| (a.1 - y).abs().total_cmp(&(b.1 - y).abs()))
}

/// The line a landing at `y` shows, of the width of `row`.
fn landing_line(row: RectF, y: f32) -> RectF {
    let s = row.height / LINE;
    let thick = (2.0 * s).round().max(1.0);
    RectF::new(row.x + 4.0 * s, (y - thick * 0.5).round(), row.width - 8.0 * s, thick)
}

/// How the lines of the Tab Groups look now, besides what they are.
#[derive(Clone, Copy, Default)]
pub(super) struct SideLook<'a> {
    naming: Option<(GroupId, &'a TextField)>,
    /// The sidebar has the keyboard.
    focused: bool,
    /// The line whose menu is open.
    menu: Option<SideRow>,
    onto: Option<SideLanding>,
    held: Option<Held>,
    /// What the sidebar's glass is over, when that is a profile's own page.
    pub(super) tone: Option<u32>,
}

impl<'a> SideLook<'a> {
    /// `carried` is where what is dragged over the window would go.
    pub(super) fn of(state: &'a State, carried: Option<SideLanding>, active: bool) -> Self {
        Self {
            naming: state.naming.as_ref().map(|(id, field)| (*id, field)),
            focused: state.focused && active,
            menu: state.menu_line,
            onto: carried.or(state.onto),
            held: state.held.filter(|h| h.moved),
            tone: None,
        }
    }
}

// Drawing.
impl Scene {
    /// Draws line `n` when it is one of the Tab Groups'.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_group_line(
        &mut self,
        canvas: &mut Canvas<'_>,
        n: usize,
        line: &SideLine,
        rect: RectF,
        icons: &HashMap<String, IconBitmap>,
        hovered: Option<PageHit>,
        look: &SideLook<'_>,
        palette: &Palette,
        dark: bool,
    ) -> bool {
        let s = rect.height / LINE;
        let (at, set) = match line.row {
            SideRow::Set(set) => (SET, Some(set)),
            SideRow::Tab { .. } => (TAB, None),
            _ => return false,
        };
        let round = (8.0 * s).round();
        let naming = look.naming.filter(|(id, _)| set == Some(Some(*id)));
        let lit = set.is_some_and(|set| look.onto == Some(SideLanding::Onto(set)));
        // White on the accent's colour, which is the accent on grey without the keyboard.
        let full = lit || naming.is_some() || line.selected && look.focused;
        let over = matches!(hovered, Some(PageHit::Side(k) | PageHit::SideMore(k) | PageHit::SideOpen(k) | PageHit::SideClose(k) | PageHit::SideSound(k)) if k == n) && look.held.is_none();
        if full {
            canvas.fill_rounded_rect(rect, round, palette.blue);
        } else if line.selected {
            canvas.fill_rounded_rect(rect, round, with_alpha(palette.primary, if dark { 0.16 } else { 0.10 }));
        } else if over {
            canvas.fill_rounded_rect(rect, round, with_alpha(palette.primary, 0.06));
        }
        if look.menu == Some(line.row) {
            canvas.focus_ring(mako_ui::geom::inset_rect(rect, 3.0 * s), round - 3.0 * s, palette.blue, s);
        }
        let held = look.held.is_some_and(|h| match (h.what, line.row) {
            (Grip::Group(id), SideRow::Set(set)) => set == Some(id),
            (Grip::Tab(held), SideRow::Tab { id, .. }) => held == id,
            _ => false,
        });
        let faint = if held { 0.4 } else { 1.0 };
        // On a profile's colour only the sign of the line chosen has the accent's: words in it would
        // not be read there.
        let accent = with_alpha(palette.blue, faint);
        let ink = with_alpha(if full { 0xFF_FFFFFF } else if line.selected && look.tone.is_none() { palette.blue } else { palette.primary }, faint);
        let quiet = if full { with_alpha(0xFF_FFFFFF, 0.9) } else { palette.secondary };
        let (side_ink, chevron_ink) = glass::side_ink(dark);
        let sign_ink = if full { ink } else if line.selected { accent } else { with_alpha(side_ink, faint) };
        let (cx, cy) = (rect.x + at.0 * s, rect.center_y());
        match (set, line.glyph) {
            (Some(Some(_)), Some(sign)) => self.side_sign(canvas, sign, cx, cy - s, sign_ink, s),
            (_, Some(sign)) => self.side_sign(canvas, sign, cx, cy, sign_ink, s),
            (_, None) => {
                let side = (16.0 * s).round();
                let icon = RectF::new((cx - side * 0.5).round(), (cy - side * 0.5).round(), side, side);
                self.draw_line_icon(canvas, icon, &line.entry, icons, palette);
            }
        }
        if let Some((_, field)) = naming {
            let at = field_rect(rect);
            canvas.fill_rounded_rect(at, (5.0 * s).round(), if dark { super::night::dusk(0xFF_1C1C1E) } else { 0xFF_FFFFFF });
            field.draw(&mut self.text, canvas, at, &name_style(palette, s), true, "");
            return true;
        }
        // What the pointer brings: the words leave it room.
        let pinned = matches!(line.row, SideRow::Tab { pinned: true, .. });
        let buttons = over || look.menu == Some(line.row);
        let room = match line.row {
            SideRow::Set(Some(_)) if buttons => MORE + 10.0,
            SideRow::Set(None) if buttons => CHEVRON + 10.0,
            SideRow::Tab { sound: Some(_), .. } => SOUND + 11.0,
            SideRow::Tab { .. } if buttons || pinned => CLOSE + 10.0,
            _ => 8.0,
        };
        let x = rect.x + at.1 * s;
        let words = RectF::new(x, rect.y, (rect.right() - room * s - x).max(4.0), rect.height);
        let size = (Typography::BODY * s).round();
        if line.entry.detail.is_empty() {
            self.text.draw_text_in_rect(canvas, &line.entry.title, words, FontFace::Regular, size, ink);
        } else {
            // A profile's name stands out from how many tabs it has, chosen or not.
            let (name, rest) = if full { (ink, quiet) } else { (with_alpha(palette.primary, faint), with_alpha(palette.primary, 0.62 * faint)) };
            let wide = self.text.measure_width(&line.entry.title, FontFace::Regular, size).ceil().min(words.width);
            self.text.draw_text_in_rect(canvas, &line.entry.title, RectF { width: wide + 1.0, ..words }, FontFace::Regular, size, name);
            let left = words.width - wide;
            if left > 24.0 * s {
                self.text.draw_text_in_rect(canvas, &line.entry.detail, RectF { x: words.x + wide, width: left, ..words }, FontFace::Regular, size, rest);
            }
        }
        let mid = |from_end: f32| rect.right() - from_end * s;
        let mark = |hit: PageHit| if hovered == Some(hit) && !full { with_alpha(palette.primary, 0.85) } else { quiet };
        if set.is_some() && buttons {
            if set != Some(None) {
                group_marks::more(canvas, mid(MORE), cy, mark(PageHit::SideMore(n)), s);
            }
            let icon = if line.expanded { Icon::Opened } else { Icon::Closed };
            let ink = if full || hovered == Some(PageHit::SideOpen(n)) { mark(PageHit::SideOpen(n)) } else { chevron_ink };
            self.marks.draw(canvas, icon, rect.right() - LINE_CHEVRON * s, cy - ROOM * 0.5 * s, ink, s);
        } else if pinned {
            let mask = self.glyphs.mask(cup::PIN, (13.0 * s).round() as u32);
            canvas.blit_centered_mask(mask, mid(CLOSE), cy, quiet);
        } else if set.is_none() && buttons {
            group_marks::close(canvas, mid(CLOSE), cy, mark(PageHit::SideClose(n)), s);
        }
        if let SideRow::Tab { sound: Some(muted), .. } = line.row {
            super::tab_bar::tab_speaker(canvas, mid(SOUND), cy, muted, mark(PageHit::SideSound(n)), s);
        }
        true
    }

    /// The line that says where what is dragged would go, over all the others.
    pub(super) fn draw_side_landing(&self, canvas: &mut Canvas<'_>, look: &SideLook<'_>, palette: &Palette, s: f32) {
        let line = match (look.held.and_then(|h| h.over), look.onto) {
            (Some((_, line)), _) | (None, Some(SideLanding::Among(_, _, line))) => line,
            _ => return,
        };
        group_marks::landing(canvas, line, palette.blue, s);
    }
}

/// The symbol of a group of tabs, and of the window's own.
fn set_sign(set: Option<GroupId>) -> Sign {
    Sign::Mark(if set.is_some() { Icon::Overview } else { Icon::Laptop })
}

// The lines.
impl SonariApp {
    /// The sidebar's first lines: the window's own tabs, then the groups.
    pub(super) fn group_lines(&self) -> Vec<SideLine> {
        let mut lines = Vec::new();
        self.set_lines(None, &self.own_label(), &mut lines);
        let (groups, profile) = (self.all_groups(), self.profile_shown_on_bar());
        if let Some((line, profile)) = lines.first_mut().zip(profile) {
            // Whose the tabs are, and then how many.
            line.glyph = Some(Sign::Profile(profile.symbol));
            line.entry.detail = format!(" \u{2014} {}", line.entry.title);
            line.entry.title = profile_name(profile, self.strings()).to_string();
        }
        if !groups.is_empty() {
            let t = self.strings();
            let title = profile.map_or(t.groups_title.to_string(), |profile| fill(t.groups_title_of, &[&profile_name(profile, t)]));
            lines.push(plain_line(SideRow::Header, Entry::new(&title, "")));
        }
        for (id, name) in groups {
            self.set_lines(Some(id), &name, &mut lines);
        }
        lines
    }

    fn set_lines(&self, set: Option<GroupId>, name: &str, lines: &mut Vec<SideLine>) {
        let t = self.strings();
        let front = self.tabs.group() == set;
        let expanded = self.groups.open.contains(&set);
        // In Vertical the tab in front always shows which it is.
        let rests = front && (!expanded || !self.tabs_aside() && self.rests_on_set());
        let glyph = Some(set_sign(set));
        lines.push(SideLine { glyph, selected: rests, expanded, ..plain_line(SideRow::Set(set), Entry::new(name, "")) });
        let Some((tabs, active)) = self.tabs.set(set).filter(|_| expanded) else {
            return;
        };
        let (aside, active_id) = (self.tabs_aside(), self.tabs.active_id());
        for (n, tab) in tabs.iter().enumerate() {
            let glyph = match own_page(&tab.url) {
                Some(OwnPage::NewTab) => Some(Sign::Star),
                Some(OwnPage::Favorites(_)) => Some(Sign::Mark(Icon::Book)),
                Some(OwnPage::Settings(_)) => Some(Sign::Letter(cup::GEAR_ALT)),
                Some(OwnPage::Downloads) => Some(Sign::Mark(Icon::Downloads)),
                Some(OwnPage::History) => Some(Sign::Mark(Icon::Clock)),
                None => None,
            };
            let entry = Entry::new(&tab.label(t.page_start), &tab.url);
            // The row of tabs has the speakers when it is there; the one in front has its own in the
            // address field.
            let heard = aside && super::tab_bar::has_speaker(tab, active_id, TabLayout::Vertical);
            let row = SideRow::Tab { id: tab.id, pinned: tab.pinned, sound: heard.then_some(tab.muted) };
            lines.push(SideLine { glyph, selected: front && !rests && n == active, ..plain_line(row, entry) });
        }
    }

    fn rests_on_set(&self) -> bool {
        let front = self.tabs.active().map(|t| (t.id, t.url.as_str()));
        front.is_some() && self.groups.on_set.as_ref().map(|(id, url)| (*id, url.as_str())) == front
    }

    /// What line `n` of the sidebar is, as it is on the screen.
    pub(super) fn side_row(&self, n: usize) -> Option<SideRow> {
        self.surfaces.sidebar.as_ref()?.1.get(n).map(|l| l.row)
    }

    fn side_rect(&self, n: usize) -> Option<RectF> {
        self.surfaces.sidebar.as_ref()?.0.rows.get(n).copied()
    }

    /// Scrolls the sidebar for `row` to be seen.
    pub(super) fn reveal_line(&mut self, row: SideRow) {
        let Some((geom, lines)) = self.sidebar_geom() else {
            return;
        };
        let same = |other: SideRow| match (other, row) {
            (SideRow::Tab { id: a, .. }, SideRow::Tab { id: b, .. }) => a == b,
            (a, b) => a == b,
        };
        if let Some(rect) = lines.iter().position(|l| same(l.row)).and_then(|n| geom.rows.get(n)) {
            let to = scrolled_to(self.sidebar_scroll, *rect, &geom);
            self.glide_in(Scrolls::Sidebar, to, (self.sidebar_scroll, (geom.height - geom.list.height).max(0.0)));
        }
        self.damage.mark(Damage::Full);
    }

    /// Shows the tabs of `set` in the sidebar, or hides them.
    pub(super) fn toggle_lines(&mut self, set: Option<GroupId>) {
        if !self.groups.open.remove(&set) && set.is_none_or(|id| self.hold_group(id)) {
            self.groups.open.insert(set);
        }
        self.damage.mark(Damage::Full);
        // In Vertical the tabs in front go back to their row, or leave it.
        if self.settings().tab_layout == TabLayout::Vertical && set == self.tabs.group() {
            self.animate_next = true;
            self.relayout();
        }
    }

    /// The sidebar opens, on `list` when there is one, or closes. It opens with only the tabs of
    /// the set in front under their line.
    pub(super) fn turn_sidebar(&mut self, window: &mut MakoAppWindow, list: Option<SidebarList>) {
        if !self.prefs.settings.sidebar {
            self.groups.open.clear();
            self.groups.open.insert(self.tabs.group());
        }
        self.toggle_sidebar(list);
        let open = self.prefs.settings.sidebar;
        if !open {
            self.end_naming(true);
            if std::mem::take(&mut self.groups.focused) {
                self.focus_page(window);
            }
        }
    }
}

/// How far the sidebar is scrolled for all of `rect` to be in sight.
fn scrolled_to(scroll: f32, rect: RectF, geom: &SidebarGeom) -> f32 {
    let list = geom.list;
    let by = if rect.y < list.y {
        rect.y - list.y - 2.0
    } else if rect.bottom() > list.bottom() {
        rect.bottom() - list.bottom() + 4.0
    } else {
        0.0
    };
    (scroll + by).clamp(0.0, (geom.height - list.height).max(0.0))
}

pub(super) fn plain_line(row: SideRow, entry: Entry) -> SideLine {
    SideLine { row, entry, glyph: None, selected: false, expanded: false, depth: 0 }
}

// The mouse.
impl SonariApp {
    /// The button went down while a group is being named: in its field the caret goes there, and
    /// anywhere else the name is kept. True when that is all it does.
    pub(super) fn naming_press(&mut self, window: &MakoAppWindow, x: f32, y: f32, shift: bool, double: bool) -> bool {
        let Some(id) = self.groups.naming.as_ref().map(|(id, _)| *id) else {
            return false;
        };
        let line = self.surfaces.sidebar.as_ref().and_then(|(geom, lines)| {
            let n = lines.iter().position(|l| l.row == SideRow::Set(Some(id)))?;
            geom.rows.get(n).copied()
        });
        let field = line.map(field_rect).filter(|r| r.contains(x, y));
        let (Some(rect), Some((_, name))) = (field, self.groups.naming.as_mut()) else {
            self.end_naming(true);
            return false;
        };
        let palette = tokens(&self.appearance, self.host_dark);
        let at = name.index_at(&mut self.scene.text, rect, x, &name_style(&palette, self.scale));
        if double {
            name.select_word(at);
        } else {
            name.move_to(at, shift);
        }
        window.take_keyboard_focus();
        self.damage.mark(Damage::Full);
        true
    }

    /// The button went down on `hit` of the sidebar. True when it is all a line of the groups' does
    /// with it now: its menu opens, or it may be dragged.
    pub(super) fn press_group_line(&mut self, window: &MakoAppWindow, hit: PageHit, x: f32, y: f32) -> bool {
        match hit {
            PageHit::SideMore(n) => {
                self.page_pressed = None;
                self.open_line_menu(n);
                true
            }
            PageHit::Side(n) => {
                let what = match self.side_row(n) {
                    Some(SideRow::Set(Some(id))) => Grip::Group(id),
                    Some(SideRow::Tab { id, .. }) if !self.goes_as_link(id) => Grip::Tab(id),
                    _ => return false,
                };
                super::escape_pressed();
                self.groups.held = Some(Held { what, from: (x, y), moved: false, over: None });
                window.capture_pointer();
                true
            }
            _ => false,
        }
    }

    /// The menu of a group's "…", under it.
    fn open_line_menu(&mut self, n: usize) {
        let (Some(row @ SideRow::Set(set)), Some(rect)) = (self.side_row(n), self.side_rect(n)) else {
            return;
        };
        let s = self.scale;
        let mark = RectF::new(rect.right() - (MORE + 6.5) * s, rect.center_y() - 6.5 * s, 13.0 * s, 13.0 * s);
        self.groups.menu_line = Some(row);
        let builder = self.set_menu(set);
        self.menu_below(mark, builder);
        self.damage.mark(Damage::Full);
    }

    /// The menu of the line under the pointer, when it is one of the groups'.
    pub(super) fn group_line_menu(&mut self, window: &mut MakoAppWindow, hit: PageHit, x: f32, y: f32) -> bool {
        let (PageHit::Side(n) | PageHit::SideMore(n) | PageHit::SideOpen(n) | PageHit::SideClose(n) | PageHit::SideSound(n)) = hit else {
            return false;
        };
        match self.side_row(n) {
            Some(SideRow::Set(set)) => self.pending_menu = Some(self.set_menu(set).pending((x, y), AnchorPlacement::Cursor)),
            Some(SideRow::Tab { id, .. }) if self.tabs.get(id).is_some() => self.tab_menu_asked(window, id, (x, y)),
            _ => return false,
        }
        self.groups.menu_line = self.side_row(n);
        self.damage.mark(Damage::Full);
        true
    }

    /// A click on a line of the groups', or on a button of it. False when it is another's.
    pub(super) fn activate_group_line(&mut self, window: &mut MakoAppWindow, hit: PageHit) -> bool {
        let (PageHit::Side(n) | PageHit::SideMore(n) | PageHit::SideOpen(n) | PageHit::SideClose(n) | PageHit::SideSound(n)) = hit else {
            return false;
        };
        match (self.side_row(n), hit) {
            (Some(SideRow::Set(set)), PageHit::SideOpen(_)) => self.toggle_lines(set),
            (Some(SideRow::Set(_)), PageHit::SideMore(_)) => {}
            (Some(SideRow::Set(set)), _) => {
                self.side_takes_keyboard(window);
                self.show_set(window, set, false);
            }
            (Some(SideRow::Tab { id, .. }), PageHit::SideClose(_)) => self.close_tab(window, id),
            (Some(SideRow::Tab { id, sound: Some(muted), .. }), PageHit::SideSound(_)) => self.act(window, super::Action::Mute(id, !muted)),
            (Some(SideRow::Tab { id, .. }), _) => {
                self.side_takes_keyboard(window);
                self.bring_tab(window, id, false);
            }
            _ => return false,
        }
        true
    }

    /// The pointer moved with the button down on a group, or on a tab. True while it is dragged.
    pub(super) fn drag_group(&mut self, window: &MakoAppWindow, x: f32, y: f32) -> bool {
        let Some(mut held) = self.groups.held else {
            return false;
        };
        if !held.moved {
            let slack = SLACK * self.scale;
            if (x - held.from.0).abs() <= slack && (y - held.from.1).abs() <= slack {
                return false;
            }
            held.moved = true;
            self.page_pressed = None;
            self.page_hover = None;
        }
        // The page may have the keyboard.
        if super::escape_pressed() {
            self.drop_group();
            return true;
        }
        match held.what {
            Grip::Group(id) => {
                held.over = self.place_among_groups(x, y);
                let name = self.group_name(id);
                self.show_side_ghost(&name, None, x, y);
            }
            Grip::Tab(id) => {
                self.look_below(window, x, y);
                self.groups.onto = self.side_landing(Some(id), x, y);
                let Some(tab) = self.tabs.get(id) else {
                    self.drop_group();
                    return true;
                };
                let name = tab.label(self.strings().page_start).to_string();
                let inside = self.over.is_none() && self.is_inside(x, y);
                self.show_side_ghost(&name, Some((window, id, inside)), x, y);
            }
        }
        self.groups.held = Some(held);
        self.damage.mark(Damage::Redraw);
        true
    }

    /// Where among the groups one let go at `(x, y)` goes, and the line that says so.
    fn place_among_groups(&self, x: f32, y: f32) -> Option<(usize, RectF)> {
        let (geom, lines) = self.surfaces.sidebar.as_ref()?;
        let row = *geom.rows.first()?;
        // A little beside the sidebar is as good as on it.
        if x < geom.list.x || x > geom.list.right() + LINE * self.scale || y < geom.list.y || y > geom.list.bottom() {
            return None;
        }
        let mut blocks: Vec<(f32, f32)> = Vec::new();
        for (line, rect) in lines.iter().zip(&geom.rows) {
            match line.row {
                SideRow::Set(Some(_)) => blocks.push((rect.y, rect.bottom())),
                SideRow::Tab { .. } => {
                    if let Some(last) = blocks.last_mut() {
                        last.1 = rect.bottom();
                    }
                }
                _ => {}
            }
        }
        place_between(&blocks, y).map(|(n, y)| (n, landing_line(row, y)))
    }

    fn is_inside(&self, x: f32, y: f32) -> bool {
        RectF::new(0.0, 0.0, self.width as f32, self.height as f32).contains(x, y)
    }

    /// The group dragged, or the tab, floating beside the pointer: in glass over this window, and
    /// in a window of its own past its edge, where a tab can go.
    fn show_side_ghost(&mut self, name: &str, tab: Option<(&MakoAppWindow, u64, bool)>, x: f32, y: f32) {
        let s = self.scale;
        let size = (Typography::FOOTNOTE * s).round();
        let wide = self.scene.text.measure_width(name, FontFace::Semibold, size) + 56.0 * s;
        let (w, h) = (wide.clamp(80.0 * s, 240.0 * s).round(), (32.0 * s).round());
        let pad = (glass::SHADOW_PAD * s * 0.5).round();
        let (cw, ch) = ((w + pad * 2.0) as usize, (h + pad * 2.0) as usize);
        self.ghost_pixels.resize(cw * ch, 0);
        let outside = tab.filter(|(_, _, inside)| !inside).map(|(window, ..)| window);
        let palette = self.tokens_on(self.ghost_layer.as_ref().filter(|_| outside.is_none()));
        let badge = match tab {
            Some((_, id, _)) => Badge::Tab(self.icons.get(&id)),
            None => Badge::Group,
        };
        self.scene.draw_ghost(&mut self.ghost_pixels, cw, ch, RectF::new(pad, pad, w, h), name, badge, outside.is_some(), &palette, s);
        let at = (x + 10.0 * s - pad, y + 6.0 * s - pad);
        if let Some(window) = outside {
            self.show_aloft(window, at, (cw as u32, ch as u32));
            return;
        }
        self.aloft = None;
        let panel = RectF::new(at.0 + pad, at.1 + pad, w, h);
        let look = glass::panel_glass(panel, RectF::new(at.0, at.1, cw as f32, ch as f32), h * 0.5);
        if let Some(layer) = self.ghost_layer.as_mut() {
            let _ = layer.show_panel(at.0 as i32, at.1 as i32, cw as u32, ch as u32, &self.ghost_pixels, Some(look));
            self.ghost_shown = true;
        }
    }

    /// The button came up. True when a group was being dragged, or a tab, which goes where the line
    /// is; a tab let go out of the window opens in one of its own, or in the one under it.
    pub(super) fn let_go_group(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) -> bool {
        let Some(held) = self.groups.held.take().filter(|h| h.moved) else {
            return false;
        };
        let (onto, over) = (self.groups.onto, self.over);
        self.hide_ghost();
        self.damage.mark(Damage::Full);
        match held.what {
            Grip::Group(id) => {
                if let Some((before, _)) = held.over {
                    self.move_group(id, before);
                }
            }
            Grip::Tab(id) => {
                if let Some(onto) = onto {
                    self.land_on_side(window, &[id], onto);
                } else if over.is_some() || !self.is_inside(x, y) && self.tabs.group_of(id) == Some(self.tabs.group()) {
                    let at = window.client_to_screen(x, y);
                    self.let_go_off(window, &[id], at, over);
                }
            }
        }
        true
    }

    /// The group held goes back where it was. False when none is.
    pub(super) fn drop_group(&mut self) -> bool {
        let Some(held) = self.groups.held.take() else {
            return false;
        };
        if held.moved {
            self.hide_ghost();
        }
        self.damage.mark(Damage::Full);
        held.moved
    }

    /// Where on the sidebar a tab (`tab`, one of this window's) or a link let go at `(x, y)` goes.
    pub(super) fn side_landing(&self, tab: Option<u64>, x: f32, y: f32) -> Option<SideLanding> {
        let (geom, lines) = self.surfaces.sidebar.as_ref()?;
        if !self.layout.sidebar.is_some_and(|r| r.contains(x, y)) || !geom.list.contains(x, y) {
            return None;
        }
        let n = geom.rows.iter().position(|r| r.contains(x, y))?;
        let rect = geom.rows[n];
        let from = tab.and_then(|id| self.tabs.group_of(id));
        let pinned = tab.and_then(|id| self.tabs.get(id)).is_some_and(|t| t.pinned);
        match lines.get(n)?.row {
            // It is there already.
            SideRow::Set(set) if from == Some(set) => None,
            SideRow::Set(set) => (!pinned).then_some(SideLanding::Onto(set)),
            SideRow::Tab { id, .. } => {
                let set = self.tabs.group_of(id)?;
                let (tabs, _) = self.tabs.set(set)?;
                let pins = tabs.iter().filter(|t| t.pinned).count();
                let under = y > rect.center_y();
                let at = tabs.iter().position(|t| t.id == id)? + usize::from(under);
                // The pinned ones stay first, and among themselves.
                let fits = if pinned { from == Some(set) && at <= pins } else { at >= pins };
                fits.then(|| SideLanding::Among(set, at, landing_line(rect, if under { rect.bottom() } else { rect.y })))
            }
            _ => None,
        }
    }

    /// The tab held by the tab bar is at `(x, y)`: the sidebar shows where it would go there.
    pub(super) fn look_at_side(&mut self, x: f32, y: f32) {
        let held = self.drag.filter(|d| d.moved).and_then(|d| self.held_tabs(d).first().copied());
        let onto = held.filter(|_| self.surface() != super::Surface::Overview).and_then(|id| self.side_landing(Some(id), x, y));
        if self.groups.onto != onto {
            self.groups.onto = onto;
            self.damage.mark(Damage::Redraw);
        }
    }

    /// Tabs of this window go where `landing` says.
    pub(super) fn land_on_side(&mut self, window: &mut MakoAppWindow, ids: &[u64], landing: SideLanding) {
        let (set, at) = match landing {
            SideLanding::Onto(set) => (set, None),
            SideLanding::Among(set, at, _) => (set, Some(at)),
        };
        for (n, &id) in ids.iter().enumerate() {
            self.move_tab_to(window, id, set, at.map(|at| at + n));
        }
        self.damage.mark(Damage::Full);
    }

    /// Pages dragged from elsewhere open where `landing` says, to load when they are looked at.
    pub(super) fn open_on_side(&mut self, urls: impl Iterator<Item = String>, landing: SideLanding) {
        let (set, at) = match landing {
            SideLanding::Onto(set) => (set, None),
            SideLanding::Among(set, at, _) => (set, Some(at)),
        };
        for (n, url) in urls.enumerate() {
            self.open_in_set(set, at.map(|at| at + n), &url);
        }
        self.groups.open.insert(set);
        self.animate_next = true;
        self.relayout();
    }
}

// The keyboard.
impl SonariApp {
    /// The sidebar takes the keyboard: from the page, the address or a page of Sonari's.
    pub(super) fn side_takes_keyboard(&mut self, window: &MakoAppWindow) {
        self.blur_address();
        self.take_keyboard(window);
        self.groups.ring = None;
        self.groups.focused = true;
    }

    /// Neither the sidebar nor the toolbar has the keyboard any more.
    pub(super) fn side_leaves_keyboard(&mut self) {
        if std::mem::take(&mut self.groups.focused) {
            self.damage.mark(Damage::Full);
        }
        if self.groups.ring.take().is_some() {
            self.mark_chrome();
        }
    }

    /// The controls at the toolbar's start that can have the keyboard, in their order.
    fn start_controls(&self) -> Vec<Hit> {
        let start = &self.layout.start;
        let mut all = vec![(Hit::Sidebar, (!self.overview).then_some(start.icon)), (Hit::TabGroups, start.arrow.filter(|_| start.open <= 0.0)), (Hit::AddGroup, start.add)];
        all.retain(|c| c.1.is_some());
        all.sort_by(|a, b| a.1.map_or(0.0, |r| r.right()).total_cmp(&b.1.map_or(0.0, |r| r.right())));
        all.into_iter().map(|c| c.0).collect()
    }

    /// Shift and Tab in the address field: the keyboard goes to the control before it. False when
    /// there is none.
    pub(super) fn ring_start(&mut self, window: &MakoAppWindow) -> bool {
        let last = self.start_controls().last().copied().filter(|_| self.layout.has_chrome());
        if last.is_some() {
            self.blur_address();
            self.take_keyboard(window);
            self.groups.ring = last;
            self.mark_chrome();
        }
        last.is_some()
    }

    fn ring_key(&mut self, window: &mut MakoAppWindow, hit: Hit, key: u16, mods: WinModifiers) -> bool {
        let controls = self.start_controls();
        let at = controls.iter().position(|&c| c == hit);
        match key {
            vk::TAB if !mods.ctrl => {
                let next = at.and_then(|n| if mods.shift { n.checked_sub(1) } else { Some(n + 1) }).and_then(|n| controls.get(n));
                match next {
                    Some(&next) => self.groups.ring = Some(next),
                    None if mods.shift => self.focus_page(window),
                    None => self.focus_address(window),
                }
            }
            vk::ENTER | vk::SPACE if hit == Hit::Sidebar => {
                self.turn_sidebar(window, None);
                self.groups.ring = Some(hit);
            }
            vk::ENTER | vk::SPACE | vk::DOWN if hit != Hit::Sidebar => self.open_groups_menu(hit),
            vk::ESCAPE => self.focus_page(window),
            _ => return false,
        }
        self.mark_chrome();
        true
    }

    /// A key while a group is being named, or while the sidebar or one of the controls at the
    /// toolbar's start has the keyboard.
    pub(super) fn groups_key(&mut self, window: &mut MakoAppWindow, key: u16, mods: WinModifiers) -> bool {
        if let Some((_, field)) = self.groups.naming.as_mut() {
            match key {
                vk::ENTER | vk::TAB => self.end_naming(true),
                vk::ESCAPE => self.end_naming(false),
                _ if command_for(key, mods).is_some() => {
                    self.end_naming(true);
                    return false;
                }
                _ => {
                    if field.key(to_ui_key(key), to_ui_modifiers(mods), &mut SystemClipboard) != FieldEvent::Ignored {
                        self.damage.mark(Damage::Full);
                    }
                }
            }
            return true;
        }
        if self.field_focused {
            return false;
        }
        if let Some(hit) = self.groups.ring {
            return self.ring_key(window, hit, key, mods);
        }
        if !self.groups.focused || self.layout.sidebar.is_none() || mods.ctrl || mods.alt || mods.shift && key != vk::TAB {
            return false;
        }
        match key {
            vk::DOWN | vk::UP => self.walk_side(window, if key == vk::DOWN { 1 } else { -1 }),
            vk::LEFT | vk::RIGHT => {
                let set = self.tabs.group();
                if self.groups.open.contains(&set) != (key == vk::RIGHT) {
                    self.toggle_lines(set);
                }
            }
            vk::TAB if mods.shift => {
                self.ring_start(window);
                self.side_ring_only();
            }
            vk::TAB | vk::ESCAPE => self.focus_page(window),
            _ => return false,
        }
        true
    }

    fn side_ring_only(&mut self) {
        self.groups.focused = false;
        self.damage.mark(Damage::Full);
    }

    /// The line after the one lit, or before it, among the groups' and their tabs: it opens.
    fn walk_side(&mut self, window: &mut MakoAppWindow, step: isize) {
        let lines: Vec<(SideRow, bool)> = self.group_lines().iter().filter(|l| l.row != SideRow::Header).map(|l| (l.row, l.selected)).collect();
        let Some(now) = lines.iter().position(|l| l.1) else {
            return;
        };
        let Some(&(row, _)) = now.checked_add_signed(step).and_then(|n| lines.get(n)) else {
            return;
        };
        match row {
            SideRow::Set(set) => self.show_set(window, set, false),
            SideRow::Tab { id, .. } => self.bring_tab(window, id, false),
            _ => return,
        }
        self.groups.focused = true;
        self.reveal_line(row);
    }

    /// A letter for the name being written. True when there is one.
    pub(super) fn naming_char(&mut self, ch: char) -> bool {
        let Some((_, field)) = self.groups.naming.as_mut() else {
            return false;
        };
        if field.char(ch) == FieldEvent::Edited {
            self.damage.mark(Damage::Full);
        }
        true
    }

    /// Its middle button on a line of the groups': a tab closes, and a set opens a tab in it.
    pub(super) fn middle_on_group_line(&mut self, window: &mut MakoAppWindow, row: SideRow, front: bool) {
        match row {
            SideRow::Tab { id, pinned: false, .. } => self.close_tab(window, id),
            SideRow::Set(set) if self.open_in_set(set, None, START_URL).is_some() => {
                self.relayout();
                if front {
                    self.show_set(window, set, true);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::pages::sidebar_geometry;
    use super::*;

    fn rect(s: f32) -> RectF {
        RectF::new(10.0 * s, 100.0, 244.0 * s, LINE * s)
    }

    #[test]
    fn a_lines_buttons_are_where_safaris_are() {
        for s in [1.0, 1.25, 1.5, 2.0] {
            let r = rect(s);
            // From the sidebar's own edge, 264 wide: 50, 30 and 29.
            let at = |from_edge: f32| (264.0 - from_edge) * s;
            let group = SideRow::Set(Some(4));
            assert_eq!(part_at(group, 3, r, at(50.0)), PageHit::SideMore(3));
            assert_eq!(part_at(group, 3, r, at(30.0)), PageHit::SideOpen(3));
            assert_eq!(part_at(group, 3, r, at(150.0)), PageHit::Side(3));
            assert_eq!(part_at(SideRow::Set(None), 0, r, at(50.0)), PageHit::Side(0), "the window's own has no menu button");
            assert_eq!(part_at(SideRow::Set(None), 0, r, at(30.0)), PageHit::SideOpen(0));
            assert_eq!(part_at(SideRow::Tab { id: 1, pinned: false, sound: None }, 1, r, at(29.0)), PageHit::SideClose(1));
            assert_eq!(part_at(SideRow::Tab { id: 1, pinned: false, sound: None }, 1, r, at(52.0)), PageHit::Side(1));
            assert_eq!(part_at(SideRow::Tab { id: 1, pinned: false, sound: Some(true) }, 1, r, at(52.0)), PageHit::SideSound(1));
            assert_eq!(part_at(SideRow::Tab { id: 1, pinned: true, sound: None }, 1, r, at(29.0)), PageHit::Side(1), "a pinned tab is not closed there");
        }
    }

    #[test]
    fn a_group_is_put_before_the_nearest_or_after_the_last() {
        let blocks = [(100.0, 132.0), (132.0, 228.0), (228.0, 260.0)];
        for (y, n) in [(90.0, 0), (110.0, 0), (120.0, 1), (170.0, 1), (190.0, 2), (240.0, 2), (250.0, 3), (900.0, 3)] {
            assert_eq!(place_between(&blocks, y).map(|p| p.0), Some(n), "at {y}");
        }
        assert_eq!(place_between(&[], 10.0), None);
    }

    #[test]
    fn the_name_is_written_inside_its_line() {
        for s in [1.0, 1.5, 2.0] {
            let (line, field) = (rect(s), field_rect(rect(s)));
            assert!(field.x > line.x + SET.0 * s && field.right() < line.right() && field.y > line.y && field.bottom() < line.bottom());
        }
    }

    #[test]
    fn a_line_out_of_sight_is_scrolled_to() {
        let lines: Vec<SideLine> = (0..40).map(|n| plain_line(SideRow::Set(Some(n)), Entry::new("x", ""))).collect();
        let area = RectF::new(0.0, 0.0, 264.0, 400.0);
        let geom = |scroll| sidebar_geometry(area, 52.0, 1.0, &lines, scroll);
        let at_rest = geom(0.0);
        assert_eq!(scrolled_to(0.0, at_rest.rows[2], &at_rest), 0.0, "one in sight moves nothing");
        for n in [15, 39, 0] {
            let to = scrolled_to(0.0, at_rest.rows[n], &at_rest);
            let row = geom(to).rows[n];
            assert!(row.y >= 52.0 && row.bottom() <= 400.0, "line {n} at {row:?}");
        }
    }

    #[test]
    fn the_lines_draw_in_both_themes_with_their_buttons_only_under_the_pointer() {
        let mut scene = Scene::new(&shell_ports::FontSourcePort::load_ui_fonts(&crate::finder_fonts::Win32FontSource));
        let (w, h) = (264usize, 40usize);
        for dark in [false, true] {
            let palette = super::super::tokens(&shell_core::Appearance::default(), dark);
            let r = RectF::new(10.0, 4.0, 244.0, LINE);
            let mut shot = |row, hovered, look: &SideLook<'_>, selected| {
                let mut px = vec![if dark { 0xFF_1C1C1F } else { 0xFF_EDEDF0 }; w * h];
                let line = SideLine { glyph: Some(Sign::Mark(Icon::Overview)), selected, ..plain_line(row, Entry::new("Work", "")) };
                assert!(scene.draw_group_line(&mut Canvas::new(&mut px, w, h), 0, &line, r, &HashMap::new(), hovered, look, &palette, dark));
                px
            };
            let group = SideRow::Set(Some(1));
            let plain = shot(group, None, &SideLook::default(), false);
            let over = shot(group, Some(PageHit::Side(0)), &SideLook::default(), false);
            let end = |px: &[u32], from: f32| px[20 * w + (264.0 - from) as usize];
            assert_eq!(end(&plain, 55.0), end(&plain, 100.0), "nothing at its end at rest");
            assert_ne!(end(&over, 55.0), end(&over, 100.0), "the menu's circle under the pointer");
            let focused = SideLook { focused: true, ..SideLook::default() };
            let lit = shot(group, None, &focused, true);
            assert_eq!(end(&lit, 20.0), palette.blue | 0xFF00_0000, "the accent's colour with the keyboard");
            assert_ne!(end(&shot(group, None, &SideLook::default(), true), 20.0), end(&lit, 20.0));
            let onto = SideLook { onto: Some(SideLanding::Onto(Some(1))), ..SideLook::default() };
            assert_eq!(end(&shot(group, None, &onto, false), 20.0), end(&lit, 20.0), "a tab held over it lights it all");
            // Its arrow is as far from the line's end as Safari's, and as those of the lines below.
            let shown = shot(group, Some(PageHit::Side(0)), &focused, true);
            let ink = |x: usize| (12..29).any(|y| shown[y * w + x] != palette.blue | 0xFF00_0000);
            let of: Vec<f32> = (226..246).filter(|x| ink(*x)).map(|x| x as f32 + 0.5).collect();
            let middle = r.right() - (of[0] + of[of.len() - 1]) * 0.5;
            assert!((middle - 20.5).abs() <= 0.5, "the arrow's middle is {middle} from the end");
        }
    }

    /// The toolbar's start and the sidebar in each state, light and dark, at 1x, 1.5x and 2x:
    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows --lib sonari_groups_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNGs to look at"]
    fn sonari_groups_snapshot() {
        use mako_ui::widgets::button::ButtonPhysics;
        use super::super::layout::{Layout, LayoutInput};
        use super::super::scene::View;
        use super::super::profile_face::{Face, page_colour, side_colour};
        use super::super::start_buttons::{Beside, StartView};
        use shell_core::sonari::profiles::{Symbol, Tint};
        use shell_core::sonari::Tabs;
        use shell_core::sonari::settings::TabLayout;

        let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let mut scene = Scene::new(&shell_ports::FontSourcePort::load_ui_fonts(&crate::finder_fonts::Win32FontSource));
        let t = shell_core::i18n::sonari_strings_in(shell_core::Language::PtBr);
        let (empty, site_icons, buttons, none) = (TextField::new("", 10), HashMap::new(), ButtonPhysics::default(), std::collections::HashSet::new());
        let icons = HashMap::new();
        let mut tabs = Tabs::new();
        for (url, title) in [("https://www.roblox.com/", "Roblox"), ("https://github.com/", "GitHub")] {
            let id = tabs.open(url, true);
            tabs.get_mut(id).unwrap().title = title.into();
        }
        let mut name = TextField::new("Sem T\u{ed}tulo", 100);
        name.select_all();
        let tab = |id: u64, title: &str, url: &str, pinned: bool| plain_line(SideRow::Tab { id, pinned, sound: (id == 3).then_some(false) }, Entry::new(title, url));
        let lines = |front: usize, tabs_too: bool| {
            let mut all = vec![
                SideLine { expanded: true, ..plain_line(SideRow::Set(None), Entry::new("3 Abas", "")) },
                tab(1, "Roblox", "https://www.roblox.com/", true),
                tab(2, "GitHub \u{b7} Build and ship software on a single platform", "https://github.com/", false),
                SideLine { glyph: Some(Sign::Star), ..tab(3, t.page_start, START_URL, false) },
                plain_line(SideRow::Header, Entry::new(t.groups_title, "")),
                SideLine { expanded: tabs_too, ..plain_line(SideRow::Set(Some(1)), Entry::new("Sem T\u{ed}tulo", "")) },
                plain_line(SideRow::Set(Some(2)), Entry::new("Viagem para Portugal em julho", "")),
                plain_line(SideRow::Header, Entry::new(t.sidebar_saved, "")),
                SideLine { glyph: Some(Sign::Mark(Icon::Book)), ..plain_line(SideRow::Saved(SidebarList::Bookmarks), Entry::new(t.sidebar_bookmarks, "")) },
            ];
            if tabs_too {
                all.insert(6, tab(9, "Example Domain", "https://example.org/", false));
            }
            all[front].selected = true;
            for line in &mut all {
                if let SideRow::Set(set) = line.row {
                    line.glyph = Some(set_sign(set));
                }
            }
            all
        };
        let focused = SideLook { focused: true, ..SideLook::default() };
        type Shown<'a> = Option<(Vec<SideLine>, SideLook<'a>, Option<usize>, Option<PageHit>)>;
        // (what is beside the icon, the name, the button hovered, its menu open, focused, the sidebar)
        type State<'a> = (Beside, &'a str, Option<Hit>, Option<Hit>, Option<Hit>, Shown<'a>);
        let long = "Viagem para Portugal em julho com a fam\u{ed}lia";
        let states: Vec<State<'_>> = vec![
            (Beside::Arrow, "", None, None, None, None),
            (Beside::Arrow, "", Some(Hit::Sidebar), None, None, None),
            (Beside::Arrow, "", None, Some(Hit::TabGroups), None, None),
            (Beside::Arrow, "", None, None, Some(Hit::TabGroups), None),
            (Beside::Named(0.0), "Viagem", Some(Hit::TabGroups), None, None, None),
            (Beside::Named(0.0), long, None, None, Some(Hit::Sidebar), None),
            (Beside::Word(0.0), "Privado", None, None, None, None),
            (Beside::Arrow, "", Some(Hit::AddGroup), None, None, Some((lines(0, false), focused, None, Some(PageHit::Side(5))))),
            (Beside::Named(0.0), "Sem T\u{ed}tulo", None, Some(Hit::AddGroup), None, Some((lines(6, true), SideLook::default(), None, Some(PageHit::SideClose(2))))),
            (Beside::Named(0.0), "Sem T\u{ed}tulo", None, None, None, Some((lines(5, true), SideLook { naming: Some((1, &name)), ..focused }, None, None))),
            (Beside::Arrow, "", None, None, None, Some((lines(2, false), SideLook { onto: Some(SideLanding::Onto(Some(2))), menu: Some(SideRow::Set(Some(1))), ..focused }, Some(2), None))),
        ];
        // Those of a profile: its first line says whose the tabs are.
        let face = |tint: Tint, first: bool, over_page: bool| Some(Face { symbol: Symbol::Work, tint, first, over_page });
        let whose = || {
            let mut all = lines(0, false);
            all[0].glyph = Some(Sign::Profile(Symbol::Work));
            all[0].entry = Entry { detail: " \u{2014} 3 Abas".into(), ..Entry::new("Trabalho", "") };
            Some((all, focused, None, None))
        };
        let profiles: Vec<(State<'_>, Option<Face>)> = vec![
            ((Beside::Profile(0.0), "Trabalho", None, None, None, None), face(Tint::Pink, false, false)),
            ((Beside::Profile(0.0), "Trabalho", Some(Hit::TabGroups), None, None, None), face(Tint::Pink, false, false)),
            ((Beside::Profile(0.0), "Trabalho", None, Some(Hit::TabGroups), None, None), face(Tint::Pink, false, false)),
            ((Beside::Profile(0.0), long, None, None, Some(Hit::TabGroups), None), face(Tint::None, false, false)),
            ((Beside::Profile(0.0), "Pessoal", None, None, None, None), face(Tint::None, true, false)),
            ((Beside::Profile(0.0), "Trabalho", None, None, None, None), face(Tint::Pink, false, true)),
            ((Beside::Profile(0.0), "Trabalho", None, None, None, None), face(Tint::Yellow, false, true)),
            ((Beside::Profile(0.0), "Trabalho", None, None, None, whose()), face(Tint::Pink, false, true)),
            ((Beside::Profile(0.0), "Trabalho", None, None, None, whose()), face(Tint::Pink, false, false)),
        ];
        let states: Vec<_> = states.into_iter().map(|state| (state, None)).chain(profiles).collect();
        for s in [1.0f32, 1.5, 2.0] {
            for dark in [false, true] {
                let palette = Palette::from_appearance(&shell_core::Appearance::default(), dark);
                let (w, h) = ((640.0 * s) as usize, (400.0 * s) as usize);
                let band = |with: bool| if with { (330.0 * s) as usize } else { (56.0 * s) as usize };
                let mut sheet: Vec<u32> = Vec::new();
                for ((beside, word, hovered, open, focus, side), face) in &states {
                    // In the dark only a deep colour goes up into the toolbar.
                    let face = face.map(|face| Face { over_page: face.over_page && (!dark || face.tint.is_deep()), ..face });
                    let paged = face.filter(|face| face.over_page).map(|face| (page_colour(face.tint, dark), face.tint.is_deep(), side_colour(face.tint, dark)));
                    let theme = palette;
                    let (palette, chrome_dark) = paged.map_or((palette, dark), |(_, deep, _)| (Palette::from_appearance(&shell_core::Appearance::default(), deep), deep));
                    let strong = if matches!(beside, Beside::Word(_) | Beside::Profile(_)) { FontFace::Semibold } else { FontFace::Regular };
                    let wide = scene.text.measure_width(word, strong, (Typography::BODY * s).round()).ceil();
                    let beside = match beside {
                        Beside::Arrow => Beside::Arrow,
                        Beside::Named(_) => Beside::Named(wide),
                        Beside::Word(_) => Beside::Word(wide),
                        Beside::Profile(_) => Beside::Profile(wide),
                    };
                    let input = LayoutInput {
                        width: w as u32,
                        height: h as u32,
                        scale: s,
                        mode: TabLayout::Separate,
                        tabs: tabs.len(),
                        pinned: 0,
                        active: tabs.active_index(),
                        favorites: None,
                        sidebar: side.is_some(),
                        full_screen: false,
                        close_right: false,
                        downloads: false,
                        slide: None,
                        extensions: 0,
                        home: false,
                        favorites_button: false,
                        privacy_button: false,
                        buttons: Default::default(),
                        drops: &[],
                    };
                    let layout = Layout::compute_with(input, beside);
                    let mut px = vec![palette.background | 0xFF00_0000; w * h];
                    let mut canvas = Canvas::new(&mut px, w, h);
                    if let (Some((lines, look, line_after, over)), Some(area)) = (side, layout.sidebar) {
                        let geom = sidebar_geometry(area, layout.toolbar.height, s, lines, 0.0);
                        let mut look = *look;
                        if let Some(n) = line_after {
                            look.held = Some(Held { what: Grip::Group(9), from: (0.0, 0.0), moved: true, over: Some((1, landing_line(geom.rows[*n], geom.rows[*n].bottom()))) });
                        }
                        look.tone = paged.and_then(|(_, _, side)| side);
                        scene.draw_sidebar(&mut canvas, area, &geom, lines, &site_icons, *over, &look, &theme, dark, s);
                    }
                    let view = View {
                        lights: Default::default(),
                        strings: t,
                        tabs: &tabs,
                        field: &empty,
                        field_focused: false,
                        completion: None,
                        hovered: *hovered,
                        progress: None,
                        spin: 0.0,
                        reload_turn: 0.0,
                        private: matches!(beside, Beside::Word(_)),
                        icons: &icons,
                        show_icons: true,
                        always_titles: false,
                        full_address: false,
                        add_extension: false,
                        site_panel_open: false,
                        translate_open: false,
                        permits: Vec::new(),
                        star: None,
                        star_pop: 0.0,
                        history: (true, false),
                        favorites_menu: None,
                        fav_drop: None,
                        landing: None,
                        extensions: Default::default(),
                        privacy: (false, true),
                        drag: None,
                        favorites: &[],
                        site_icons: &site_icons,
                        notice: None,
                        reader: Default::default(),
                        translate: Default::default(),
                        adder: Default::default(),
                        overview: false,
                        downloads: None,
                        tint: paged.map(|(colour, _, _)| colour),
                        buttons: &buttons,
                        glass: shell_core::GlassProfile::default(),
                        asleep: &none,
                        drop_list: &[],
                        lens: None,
                        drop_drag: None,
                        drag_torn: false,
                        sliding: false,
                        bar: Default::default(),
                        app: None,
                        start: StartView { name: word, disabled: false, open: *open, focus: *focus, face, side_dark: Some(dark) },
                    };
                    scene.draw_chrome(&mut canvas, &layout, &view, &palette, chrome_dark);
                    // The glass of the sidebar over what a window would have behind it.
                    let under = if dark { 0x20u32 } else { 0xD8 };
                    for p in &mut px[..w * band(side.is_some())] {
                        let a = *p >> 24;
                        let mix = |shift: u32| (((*p >> shift) & 0xFF) + under * (255 - a) / 255).min(255);
                        sheet.push(0xFF00_0000 | mix(16) << 16 | mix(8) << 8 | mix(0));
                    }
                }
                let rgb: Vec<u8> = sheet.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
                let file = format!("sonari-grupos-{}-{s}x.png", if dark { "escuro" } else { "claro" });
                std::fs::write(dir.join(file), crate::test_png::encode_png(w as u32, (sheet.len() / w) as u32, &rgb)).unwrap();
            }
        }
    }
}
