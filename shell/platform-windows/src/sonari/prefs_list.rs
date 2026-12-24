//! The one list of Sonari's settings: whatever can grow (websites, passwords, search engines,
//! extensions) is shown in it. It has a search, an order and a filter, parts under headings, lines
//! that open, change in place or are taken away, one or several at a time, and a way to add one by
//! hand. However long it is, only the lines on screen are placed and drawn.
//!
//! What a list holds is made in `prefs_lists.rs`, and what a click or a key does in
//! `prefs_work.rs`.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use mako_ui::widgets::card::draw_card;
use mako_ui::widgets::text_field::{SearchFieldLook, TextField, TextInputLook, draw_search_field, draw_text_input};
use shell_core::i18n::{counted, fill};
use shell_core::sonari::site_list::Topic;
use shell_core::{IconBitmap, SonariStrings};
use tidal_glass::math::{Spring1D, SpringParams};

use super::prefs::{Control, Key, Row, control_text, control_width};
use super::prefs_places::Place;
use super::scene::Scene;

/// A line and a part's heading, in DIPs.
pub(super) const LINE_H: f32 = 50.0;
const HEAD_H: f32 = 32.0;
/// The same in a box, where a line has one line of words.
const BOX_LINE_H: f32 = 29.0;
/// Its name with the line under it, and what is left before the first line of what it names.
const BOX_HEAD_H: f32 = 34.0;
/// Between a part's card and the next part's heading.
const PART_GAP: f32 = 12.0;
/// Lines placed past each edge of the page, so a quick scroll never shows a gap.
const OVERSCAN: usize = 4;
/// With no more entries than this, a list inside a section needs no search nor order.
const FEW: usize = 8;
const ICON: f32 = 26.0;
/// How far a line's words move for the boxes that choose lines.
const EDIT: f32 = 30.0;
/// The most a list's lines close up from, when some of them go.
const MOST_GAP: f32 = 6.0 * LINE_H;
const SPRING: SpringParams = SpringParams { stiffness: 420.0, damping: 41.0 };

/// What stands before a line's words.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Mark {
    /// A site's own icon, by the key it is kept under, or a tile with its letter.
    Site(String),
    /// An extension's, by its key, faded when it is off.
    Extension(String, bool),
    Glyph(char),
}

/// What Return, and a click on its words, do with a line.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Opens {
    Nothing,
    Place(Place),
    /// A question where it is changed.
    Edit,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Entry {
    /// What it is known by, whatever the list's order.
    pub id: String,
    pub mark: Mark,
    pub title: String,
    pub detail: String,
    /// Its control, when it has one that is used in place.
    pub control: Option<Control>,
    pub opens: Opens,
    /// The part of the list it is under.
    pub part: usize,
    /// It can be taken out of the list.
    pub goes: bool,
    /// It is only there to be given something of its own (a site open now): not counted.
    pub aside: bool,
    /// What the orders and the filters go by.
    pub own: Vec<Topic>,
    pub open_now: bool,
    pub uses: u32,
    pub last: i64,
}

impl Entry {
    pub(super) fn new(id: impl Into<String>, mark: Mark, title: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            mark,
            title: title.into(),
            detail: String::new(),
            control: None,
            opens: Opens::Nothing,
            part: 0,
            goes: false,
            aside: false,
            own: Vec::new(),
            open_now: false,
            uses: 0,
            last: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Order {
    #[default]
    Name,
    /// The ones with the most settings of their own first.
    Own,
    /// The most visited, or used, first.
    Uses,
    /// The last used first.
    Recent,
}

impl Order {
    fn label(self, t: &SonariStrings) -> &'static str {
        match self {
            Self::Name => t.list_by_name,
            Self::Own => t.list_by_own,
            Self::Uses => t.list_by_uses,
            Self::Recent => t.list_by_recent,
        }
    }
}

/// Which entries are listed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Show {
    #[default]
    All,
    OpenNow,
    /// Those with a setting of their own of this kind.
    Own(Topic),
}

impl Show {
    fn takes(self, entry: &Entry) -> bool {
        match self {
            Self::All => true,
            Self::OpenNow => entry.open_now,
            Self::Own(topic) => entry.own.contains(&topic),
        }
    }
}

/// A row of the list as shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shown {
    /// The heading of a part.
    Head(usize),
    /// An entry, by its place in [`List::entries`].
    Line(usize),
}

/// How a list calls what it has: one of them, many, and its search field.
#[derive(Clone, Copy, Debug)]
pub(super) struct Names {
    pub one: &'static str,
    pub many: &'static str,
    pub search: &'static str,
    /// What an empty list says, and under it.
    pub empty: &'static str,
    pub empty_detail: &'static str,
    pub glyph: char,
}

#[derive(Clone, Debug)]
pub(super) struct List {
    pub names: Names,
    pub entries: Vec<Entry>,
    /// The headings of its parts, in order; one with no name has none.
    pub parts: Vec<String>,
    pub orders: Vec<Order>,
    pub shows: Vec<(Show, String)>,
    /// The words of the button that adds one by hand.
    pub add: Option<&'static str>,
    /// It is the page, and not the end of a section.
    pub whole: bool,
    /// It scrolls in a box of its own, with what can be done under it: a click chooses a line there
    /// and a second one opens it (`prefs_sites.rs`).
    pub boxed: bool,
    /// What [`List::arrange`] made of it: how it is listed now, and its rows.
    pub order: Order,
    pub show: Show,
    pub searching: bool,
    pub rows: Vec<Shown>,
    /// Where each row starts below the first, in DIPs; one more for where the last ends.
    pub tops: Vec<f32>,
}

impl List {
    pub(super) fn new(names: Names, entries: Vec<Entry>) -> Self {
        Self {
            names,
            entries,
            parts: vec![String::new()],
            orders: vec![Order::Name],
            shows: Vec::new(),
            add: None,
            whole: true,
            boxed: false,
            order: Order::Name,
            show: Show::All,
            searching: false,
            rows: Vec::new(),
            tops: vec![0.0],
        }
    }

    /// How tall a line of it is, in DIPs.
    pub(super) fn line_h(&self) -> f32 {
        if self.boxed { BOX_LINE_H } else { LINE_H }
    }

    pub(super) fn head_h(&self) -> f32 {
        if self.boxed { BOX_HEAD_H } else { HEAD_H }
    }

    /// Puts the entries in order under their parts, with those only that `state` lets through.
    pub(super) fn arrange(&mut self, state: &ListState) {
        // What is looked for has no say once the field for it is gone.
        let typed = if self.has_tools() { state.search.text() } else { "" };
        self.order = if self.orders.contains(&state.order) { state.order } else { self.orders.first().copied().unwrap_or_default() };
        self.show = if self.shows.iter().any(|(show, _)| *show == state.show) { state.show } else { Show::All };
        let words: Vec<String> = typed.split_whitespace().map(str::to_lowercase).collect();
        self.searching = !words.is_empty();
        let mut kept: Vec<(usize, String)> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| self.show.takes(entry))
            .filter(|(_, entry)| {
                let hay = format!("{} {}", entry.title, entry.detail).to_lowercase();
                words.iter().all(|word| hay.contains(word.as_str()))
            })
            .map(|(n, entry)| (n, entry.title.to_lowercase()))
            .collect();
        let (line_h, head_h) = (self.line_h(), self.head_h());
        let entries = &self.entries;
        let first = |n: usize| match self.order {
            Order::Name => 0,
            Order::Own => entries[n].own.len() as i64,
            Order::Uses => i64::from(entries[n].uses),
            Order::Recent => entries[n].last,
        };
        kept.sort_by(|(a, name_a), (b, name_b)| {
            let part = entries[*a].part.cmp(&entries[*b].part);
            part.then_with(|| first(*b).cmp(&first(*a))).then_with(|| name_a.cmp(name_b)).then_with(|| entries[*a].id.cmp(&entries[*b].id))
        });
        self.rows.clear();
        self.tops.clear();
        let (mut y, mut part) = (0.0, None);
        for (n, _) in kept {
            let own = entries[n].part;
            if part != Some(own) {
                if part.is_some() {
                    y += PART_GAP;
                }
                part = Some(own);
                if self.parts.get(own).is_some_and(|name| !name.is_empty()) {
                    self.rows.push(Shown::Head(own));
                    self.tops.push(y);
                    y += head_h;
                }
            }
            self.rows.push(Shown::Line(n));
            self.tops.push(y);
            y += line_h;
        }
        self.tops.push(y);
    }

    /// The entries as listed, from the first.
    pub(super) fn lines(&self) -> impl DoubleEndedIterator<Item = usize> + '_ {
        self.rows.iter().filter_map(|row| match row {
            Shown::Line(n) => Some(*n),
            Shown::Head(_) => None,
        })
    }

    pub(super) fn find(&self, id: &str) -> Option<usize> {
        self.entries.iter().position(|entry| entry.id == id)
    }

    /// The entry of `id`, when it is among those listed now.
    pub(super) fn listed(&self, id: &str) -> Option<usize> {
        self.lines().find(|&n| self.entries[n].id == id)
    }

    /// Whether any of its lines can be taken away.
    fn crosses(&self) -> bool {
        self.entries.iter().any(|entry| entry.goes)
    }

    /// Whether it has a search, an order and a filter: a long one does, and any that is a page.
    pub(super) fn has_tools(&self) -> bool {
        !self.entries.is_empty() && (self.whole && !self.boxed || self.entries.len() > FEW)
    }

    /// The rows that reach into `top..bottom` (DIPs below the first), a few more each side.
    pub(super) fn visible(&self, top: f32, bottom: f32) -> Range<usize> {
        let n = self.rows.len();
        let first = self.tops[1..].partition_point(|&end| end <= top);
        let last = self.tops[..n].partition_point(|&start| start < bottom);
        let last = (last + OVERSCAN).min(n);
        first.saturating_sub(OVERSCAN).min(last)..last
    }

    /// The control under `key`, as a row of a section has it.
    pub(super) fn row(&self, key: Key, t: &SonariStrings) -> Option<Row> {
        let (label, control) = match key {
            Key::Line(n) => {
                let entry = self.entries.get(n)?;
                (entry.title.as_str(), entry.control.clone()?)
            }
            Key::ListOrder => {
                let at = self.orders.iter().position(|order| *order == self.order)?;
                ("", Control::Choice(self.orders.iter().map(|order| order.label(t).to_string()).collect(), at))
            }
            Key::ListShow => {
                let at = self.shows.iter().position(|(show, _)| *show == self.show)?;
                ("", Control::Choice(self.shows.iter().map(|(_, label)| label.clone()).collect(), at))
            }
            _ => return None,
        };
        Some(Row::new(key, label, control))
    }

    /// How many there are, or how many of them are listed.
    fn summary(&self, t: &SonariStrings, chosen: Option<usize>) -> String {
        if let Some(chosen) = chosen {
            return counted(chosen, t.list_chosen_one, t.list_chosen);
        }
        let listed = self.lines().filter(|&n| !self.entries[n].aside).count();
        let all = self.entries.iter().filter(|entry| !entry.aside).count();
        let total = counted(all, self.names.one, self.names.many);
        if listed == all { total } else { fill(t.list_of, &[&listed, &total]) }
    }
}

/// What the person did to the list of the page: it goes when they leave it.
#[derive(Clone)]
pub(super) struct ListState {
    pub search: TextField,
    pub search_focused: bool,
    pub order: Order,
    pub show: Show,
    /// Lines are being chosen, and which.
    pub choosing: bool,
    pub chosen: HashSet<String>,
    /// The line the last choice was made on: Shift chooses all from it.
    pub anchor: Option<String>,
    /// The address being typed to add one by hand, and whether the last one was no address.
    pub adding: Option<TextField>,
    pub add_focused: bool,
    pub wrong: bool,
    /// The boxes coming in from the side: 1 with all of them there.
    edit: Spring1D,
    /// The lines from this row on close up over the ones that went.
    gap_at: usize,
    gap: Spring1D,
}

impl Default for ListState {
    fn default() -> Self {
        Self {
            search: TextField::new("", 200),
            search_focused: false,
            order: Order::default(),
            show: Show::default(),
            choosing: false,
            chosen: HashSet::new(),
            anchor: None,
            adding: None,
            add_focused: false,
            wrong: false,
            edit: Spring1D::new(0.0),
            gap_at: 0,
            gap: Spring1D::new(0.0),
        }
    }
}

impl ListState {
    pub(super) fn choose(&mut self, on: bool, still: bool) {
        self.choosing = on;
        if !on {
            self.chosen.clear();
            self.anchor = None;
        }
        self.edit.set_target(if on { 1.0 } else { 0.0 });
        if still {
            self.edit = Spring1D::new(self.edit.target);
        }
    }

    /// Chooses line `n` of `list`, or no longer; with `through`, all from the last one chosen.
    pub(super) fn pick(&mut self, list: &List, n: usize, through: bool) {
        let Some(entry) = list.entries.get(n).filter(|entry| entry.goes) else {
            return;
        };
        let lines: Vec<usize> = list.lines().collect();
        let place = |id: &str| lines.iter().position(|&k| list.entries[k].id == id);
        let from = self.anchor.as_deref().filter(|_| through).and_then(place);
        if let (Some(from), Some(to)) = (from, place(&entry.id)) {
            let ids = lines[from.min(to)..=from.max(to)].iter().map(|&k| &list.entries[k]);
            self.chosen.extend(ids.filter(|entry| entry.goes).map(|entry| entry.id.clone()));
            return;
        }
        if !self.chosen.remove(&entry.id) {
            self.chosen.insert(entry.id.clone());
        }
        self.anchor = Some(entry.id.clone());
    }

    /// A click on line `n` of a list in a box: it alone is chosen; with `more` it is one more, or
    /// one less, and with `through` all from the last one chosen are.
    pub(super) fn select(&mut self, list: &List, n: usize, more: bool, through: bool) {
        let Some(entry) = list.entries.get(n) else {
            return;
        };
        let lines: Vec<usize> = list.lines().collect();
        let place = |id: &str| lines.iter().position(|&k| list.entries[k].id == id);
        let from = self.anchor.as_deref().filter(|_| through).and_then(place);
        if let (Some(from), Some(to)) = (from, place(&entry.id)) {
            if !more {
                self.chosen.clear();
            }
            self.chosen.extend(lines[from.min(to)..=from.max(to)].iter().map(|&k| list.entries[k].id.clone()));
            return;
        }
        if !more {
            self.chosen = HashSet::from([entry.id.clone()]);
        } else if !self.chosen.remove(&entry.id) {
            self.chosen.insert(entry.id.clone());
        }
        self.anchor = Some(entry.id.clone());
    }

    /// Those chosen that can be taken out of `list`.
    pub(super) fn going(&self, list: &List) -> HashSet<String> {
        list.entries.iter().filter(|entry| entry.goes && self.chosen.contains(&entry.id)).map(|entry| entry.id.clone()).collect()
    }

    /// Every line listed, or none when they all were.
    pub(super) fn pick_all(&mut self, list: &List) {
        let all: HashSet<String> = list.lines().map(|n| &list.entries[n]).filter(|entry| entry.goes || list.boxed).map(|entry| entry.id.clone()).collect();
        self.chosen = if all.is_subset(&self.chosen) { HashSet::new() } else { all };
    }

    /// `gone` are about to leave `list`: what is after them comes up to take their place.
    pub(super) fn close_up(&mut self, list: &List, gone: &HashSet<String>, still: bool) {
        self.chosen.retain(|id| !gone.contains(id));
        let is_gone = |row: &Shown| matches!(row, Shown::Line(n) if gone.contains(&list.entries[*n].id));
        let Some(first) = list.rows.iter().position(is_gone) else {
            return;
        };
        let lines = list.rows.iter().filter(|row| is_gone(row)).count();
        self.gap_at = first;
        self.gap = Spring1D::new(if still { 0.0 } else { (lines as f32 * list.line_h()).min(MOST_GAP) });
        self.gap.set_target(0.0);
    }

    /// How far the lines from row `row` on still have to come up, in DIPs.
    pub(super) fn gap(&self, row: usize) -> f32 {
        if row >= self.gap_at { self.gap.value.max(0.0) } else { 0.0 }
    }

    pub(super) fn moving(&self) -> bool {
        !self.edit.is_settled() || !self.gap.is_settled()
    }

    pub(super) fn step(&mut self, dt: f32) {
        self.edit.step(dt, SPRING);
        self.gap.step(dt, SPRING);
    }

    /// Nothing moves any longer: all is where it was going.
    pub(super) fn rest(&mut self) {
        self.edit = Spring1D::new(self.edit.target);
        self.gap = Spring1D::new(0.0);
    }

    /// Whether one of its fields has the keyboard.
    pub(super) fn typing(&self) -> bool {
        self.search_focused || (self.add_focused && self.adding.is_some())
    }

    /// The field typed in: the search, or the address to add.
    pub(super) fn field(&mut self) -> Option<&mut TextField> {
        if self.search_focused {
            return Some(&mut self.search);
        }
        self.adding.as_mut().filter(|_| self.add_focused)
    }
}

/// Something of the list to click, or for the keyboard to be on. A line goes by its place in
/// [`List::entries`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ListHit {
    Search,
    Add,
    AddField,
    AddOk,
    AddCancel,
    Choose,
    ChooseAll,
    Cancel,
    Remove,
    RemoveAll,
    Undo,
    Line(usize),
    /// Its box.
    Check(usize),
    /// Its cross.
    Drop(usize),
    /// Its chevron, in a list where a click only chooses the line.
    Open(usize),
}

impl ListHit {
    /// Whether it is of one of the lines, which may scroll in less than the page.
    pub(super) fn is_in_line(self) -> bool {
        matches!(self, Self::Line(_) | Self::Check(_) | Self::Drop(_) | Self::Open(_))
    }
}

/// A button over the lines.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Button {
    pub hit: ListHit,
    pub rect: RectF,
    pub caption: &'static str,
    /// What is waited for: in the accent.
    pub strong: bool,
    pub off: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) struct ListGeom {
    pub boxed: bool,
    pub search: Option<RectF>,
    pub said: RectF,
    pub buttons: Vec<Button>,
    pub add_field: Option<RectF>,
    pub wrong: Option<RectF>,
    pub heads: Vec<(usize, RectF)>,
    pub cards: Vec<RectF>,
    /// The lines on screen: which entry, and where.
    pub lines: Vec<(usize, RectF)>,
    /// The controls of the lines on screen, and the list's own.
    pub controls: Vec<(Key, RectF, RectF)>,
    pub empty: Option<RectF>,
    /// Where the first row is, and the whole of the list's end.
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
    pub column: f32,
    pub scale: f32,
    pub edit: f32,
}

/// Where a list is laid out: its column, where it starts and the part of the window that shows it.
pub(super) struct Room {
    pub left: f32,
    pub column: f32,
    pub top: f32,
    pub view: RectF,
    pub scale: f32,
}

pub(super) fn lay_out(text: &mut TextEngine, list: &List, state: &ListState, undo: bool, t: &SonariStrings, room: &Room) -> ListGeom {
    let s = room.scale;
    let (left, column) = (room.left, room.column);
    let size = (Typography::BODY * s).round();
    let mut g = ListGeom { left, column, scale: s, edit: state.edit.value.clamp(0.0, 1.0), ..ListGeom::default() };
    let mut y = room.top;
    if list.has_tools() {
        let h = (30.0 * s).round();
        let mut right = left + column;
        for key in [Key::ListOrder, Key::ListShow] {
            let several = match key {
                Key::ListOrder => list.orders.len() > 1,
                _ => list.shows.len() > 1,
            };
            let Some(row) = list.row(key, t).filter(|_| several) else {
                continue;
            };
            // As wide as what it says now: the search has the rest.
            let now = Control::Choice(vec![control_text(&row).to_string()], 0);
            let w = control_width(text, &now, s).min(column * 0.3).round();
            let rect = RectF::new(right - w, (y + 2.0 * s).round(), w, (26.0 * s).round());
            g.controls.push((key, rect, rect));
            right = rect.x - 8.0 * s;
        }
        g.search = Some(RectF::new(left, y, right - left, h));
        y += h + 12.0 * s;
    }
    y = place_buttons(text, &mut g, list, state, undo, t, y, size);
    if state.adding.is_some() {
        let (add, cancel) = (t.ext_add, t.ask_cancel);
        let mut width = |caption: &str| (text.measure_width(caption, FontFace::Regular, size) + 28.0 * s).round();
        let h = (28.0 * s).round();
        let (add_w, cancel_w) = (width(add), width(cancel));
        let cancel_at = RectF::new(left + column - cancel_w, y, cancel_w, h);
        let add_at = RectF::new(cancel_at.x - 8.0 * s - add_w, y, add_w, h);
        g.buttons.push(Button { hit: ListHit::AddOk, rect: add_at, caption: add, strong: true, off: state.adding.as_ref().is_some_and(TextField::is_empty) });
        g.buttons.push(Button { hit: ListHit::AddCancel, rect: cancel_at, caption: cancel, strong: false, off: false });
        g.add_field = Some(RectF::new(left, y, add_at.x - 10.0 * s - left, h));
        y += h + 6.0 * s;
        if state.wrong {
            g.wrong = Some(RectF::new(left + 4.0 * s, y, column - 8.0 * s, 18.0 * s));
            y += 18.0 * s;
        }
        y += 8.0 * s;
    }
    g.top = y;
    if list.rows.is_empty() {
        let tall = if list.whole { 190.0 } else { 64.0 } * s;
        g.empty = Some(RectF::new(left, y, column, tall));
        g.bottom = y + tall;
        return g;
    }
    place_lines(text, &mut g, list, state, room.view);
    let gap = state.gap.value.max(0.0);
    g.bottom = y + (list.tops[list.rows.len()] + gap) * s;
    g
}

/// The count on the left and what can be done with the list on the right, on a second line when
/// they do not fit in one. Where what comes under them starts.
#[allow(clippy::too_many_arguments)]
fn place_buttons(text: &mut TextEngine, g: &mut ListGeom, list: &List, state: &ListState, undo: bool, t: &SonariStrings, mut y: f32, size: f32) -> f32 {
    let (s, left, column) = (g.scale, g.left, g.column);
    let h = (26.0 * s).round();
    let some_go = list.lines().any(|n| list.entries[n].goes);
    let none = state.chosen.is_empty();
    // From the right.
    let mut wanted: Vec<(ListHit, &'static str, bool, bool)> = Vec::new();
    if state.choosing {
        wanted.push((ListHit::Cancel, t.ask_cancel, false, false));
        wanted.push((ListHit::Remove, t.menu_remove, true, none));
        wanted.push((ListHit::ChooseAll, t.ctx_select_all, false, !some_go));
    } else {
        if let Some(add) = list.add.filter(|_| state.adding.is_none()) {
            wanted.push((ListHit::Add, add, false, false));
        }
        if some_go {
            wanted.push((ListHit::RemoveAll, t.list_remove_all, false, false));
            wanted.push((ListHit::Choose, t.list_choose, false, false));
        }
        if undo {
            wanted.push((ListHit::Undo, t.ctx_undo, false, false));
        }
    }
    // Nothing to count and nothing to do: no empty strip over what says so.
    if wanted.is_empty() && list.entries.is_empty() {
        return y;
    }
    let widths: Vec<f32> = wanted.iter().map(|(_, caption, ..)| (text.measure_width(caption, FontFace::Regular, size) + 24.0 * s).round()).collect();
    let all: f32 = widths.iter().map(|w| w + 8.0 * s).sum();
    let beside = all <= column - 170.0 * s;
    g.said = RectF::new(left + 4.0 * s, y, if beside { column - all - 8.0 * s } else { column - 8.0 * s }, h);
    if !beside && !wanted.is_empty() {
        y += h + 2.0 * s;
    }
    let mut right = left + column;
    for ((hit, caption, strong, off), w) in wanted.into_iter().zip(widths) {
        g.buttons.push(Button { hit, rect: RectF::new(right - w, y, w, h), caption, strong, off });
        right -= w + 8.0 * s;
    }
    y + h + 12.0 * s
}

fn place_lines(text: &mut TextEngine, g: &mut ListGeom, list: &List, state: &ListState, view: RectF) {
    let (s, left, column, top) = (g.scale, g.left, g.column, g.top);
    let gap = state.gap.value.max(0.0);
    // Where row `row` starts on screen, with those closing up still on their way.
    let at = |row: usize| (top + (list.tops[row] + state.gap(row)) * s).round();
    let shown = list.visible((view.y - top) / s - gap, (view.bottom() - top) / s);
    let crosses = list.crosses();
    let mut card: Option<RectF> = None;
    for row in shown {
        let y = at(row);
        match list.rows[row] {
            Shown::Head(part) => {
                g.cards.extend(card.take());
                g.heads.push((part, RectF::new(left + 4.0 * s, y, column - 8.0 * s, HEAD_H * s)));
            }
            Shown::Line(n) => {
                let rect = RectF::new(left, y, column, (LINE_H * s).round());
                g.lines.push((n, rect));
                // A part with no heading still has a card of its own.
                let apart = row > 0 && matches!(list.rows[row - 1], Shown::Line(before) if list.entries[before].part != list.entries[n].part);
                if apart {
                    g.cards.extend(card.take());
                }
                card = Some(match card {
                    Some(card) => RectF::new(card.x, card.y, card.width, rect.bottom() - card.y),
                    None => rect,
                });
                if let Some(control) = &list.entries[n].control {
                    let wide = control_width(text, control, s).min(column * 0.45).round();
                    let tall = match control {
                        Control::Toggle(_) => (super::prefs_form::CHECK * s).round(),
                        _ => (24.0 * s).round(),
                    };
                    let right = rect.right() - 14.0 * s - after_control(&list.entries[n], crosses, s);
                    g.controls.push((Key::Line(n), rect, RectF::new((right - wide).round(), (rect.center_y() - tall * 0.5).round(), wide, tall)));
                }
            }
        }
    }
    g.cards.extend(card);
}

/// The room kept at a line's end, past its control, for its cross (which all leave room for when
/// one of them has it: the controls are one under another) and its chevron.
fn after_control(entry: &Entry, crosses: bool, s: f32) -> f32 {
    let cross = if crosses { 24.0 } else { 0.0 };
    let chevron = if entry.opens == Opens::Nothing { 0.0 } else { 18.0 };
    (cross + chevron) * s
}

impl ListGeom {
    fn check(&self, line: RectF) -> RectF {
        let side = (20.0 * self.scale).round();
        let x = line.x + 14.0 * self.scale - (1.0 - self.edit) * EDIT * self.scale;
        RectF::new(x.round(), (line.center_y() - side * 0.5).round(), side, side)
    }

    fn icon(&self, line: RectF) -> RectF {
        let side = (ICON * self.scale).round();
        let x = line.x + 14.0 * self.scale + self.edit * EDIT * self.scale;
        RectF::new(x.round(), (line.center_y() - side * 0.5).round(), side, side)
    }

    fn cross(&self, line: RectF, entry: &Entry) -> RectF {
        let s = self.scale;
        let side = (24.0 * s).round();
        let chevron = if entry.opens == Opens::Nothing { 0.0 } else { 18.0 * s };
        RectF::new((line.right() - 10.0 * s - chevron - side).round(), (line.center_y() - side * 0.5).round(), side, side)
    }

    /// What of the list is at `(x, y)`; its controls are found with the page's own.
    pub(super) fn hit(&self, list: &List, choosing: bool, x: f32, y: f32) -> Option<ListHit> {
        if let Some(button) = self.buttons.iter().find(|b| b.rect.contains(x, y)) {
            return (!button.off).then_some(button.hit);
        }
        if self.search.is_some_and(|r| r.contains(x, y)) {
            return Some(ListHit::Search);
        }
        if self.add_field.is_some_and(|r| r.contains(x, y)) {
            return Some(ListHit::AddField);
        }
        let &(n, rect) = self.lines.iter().find(|(_, r)| r.contains(x, y))?;
        let entry = list.entries.get(n)?;
        if self.boxed {
            let opens = entry.opens != Opens::Nothing && x >= super::prefs_sites::chevron(rect, self.scale).x;
            return Some(if opens { ListHit::Open(n) } else { ListHit::Line(n) });
        }
        if choosing {
            return entry.goes.then_some(ListHit::Check(n));
        }
        Some(if entry.goes && self.cross(rect, entry).contains(x, y) { ListHit::Drop(n) } else { ListHit::Line(n) })
    }

    /// Where `hit` is, on screen or not.
    pub(super) fn rect_of(&self, list: &List, hit: ListHit) -> Option<RectF> {
        match hit {
            ListHit::Search => self.search,
            ListHit::AddField => self.add_field,
            ListHit::Line(n) | ListHit::Check(n) | ListHit::Drop(n) | ListHit::Open(n) => {
                let row = list.rows.iter().position(|row| *row == Shown::Line(n))?;
                Some(RectF::new(self.left, (self.top + list.tops[row] * self.scale).round(), self.column, (list.line_h() * self.scale).round()))
            }
            _ => self.buttons.iter().find(|b| b.hit == hit).map(|b| b.rect),
        }
    }

    /// What Tab goes through, in order; the lines are one stop, and the arrows go along them.
    pub(super) fn stops(&self) -> Vec<ListHit> {
        let mut stops: Vec<ListHit> = self.search.map(|_| ListHit::Search).into_iter().collect();
        let field = self.add_field.map(|_| ListHit::AddField);
        let (typing, over): (Vec<&Button>, Vec<&Button>) = self.buttons.iter().filter(|b| !b.off).partition(|b| matches!(b.hit, ListHit::AddOk | ListHit::AddCancel));
        // They are laid out from the right.
        stops.extend(over.iter().rev().map(|b| b.hit));
        if self.boxed {
            // Those under a box from the left, but for the one over it.
            stops.sort_by_key(|hit| match hit {
                ListHit::Search => 0,
                ListHit::Undo => 1,
                ListHit::Remove => 2,
                _ => 3,
            });
        }
        stops.extend(field);
        stops.extend(typing.iter().map(|b| b.hit));
        stops
    }

    /// Everything moved sideways, as the page comes in.
    pub(super) fn slide(&mut self, by: f32) {
        self.left += by;
        let rects = [&mut self.said].into_iter().chain(self.search.as_mut()).chain(self.add_field.as_mut()).chain(self.wrong.as_mut()).chain(self.empty.as_mut());
        let rects = rects.chain(self.buttons.iter_mut().map(|b| &mut b.rect)).chain(self.heads.iter_mut().map(|(_, r)| r));
        for rect in rects.chain(&mut self.cards).chain(self.lines.iter_mut().map(|(_, r)| r)) {
            rect.x += by;
        }
        for (_, row, control) in &mut self.controls {
            row.x += by;
            control.x += by;
        }
    }
}

/// What the drawing of a list needs besides its places.
pub(super) struct ListView<'a> {
    pub list: &'a List,
    pub geom: &'a ListGeom,
    pub state: &'a ListState,
    pub hovered: Option<ListHit>,
    pub pressed: Option<ListHit>,
    pub sites: &'a HashMap<String, IconBitmap>,
    pub extensions: &'a HashMap<String, IconBitmap>,
    pub strings: &'a SonariStrings,
    /// What was last done to it, said in the count's place.
    pub said: Option<&'a str>,
}

impl ListView<'_> {
    pub(super) fn over(&self, hit: ListHit) -> bool {
        self.hovered == Some(hit)
    }

    pub(super) fn held(&self, hit: ListHit) -> bool {
        self.pressed == Some(hit) && self.over(hit)
    }
}

/// The colours of a page's button at rest, under the pointer and held.
pub(super) fn button_ink(palette: &Palette, strong: bool, off: bool, over: bool, held: bool) -> (u32, u32) {
    let faded = if off { 0.4 } else { 1.0 };
    if strong {
        let fill = if held || over { palette.blue_hover } else { palette.blue };
        (with_alpha(fill, faded), with_alpha(0xFF_FFFFFF, if off { 0.7 } else { 1.0 }))
    } else {
        let fill = if held { 0.18 } else if over { 0.13 } else { 0.07 };
        (with_alpha(palette.primary, fill * faded), with_alpha(palette.primary, faded))
    }
}

impl Scene {
    pub(super) fn draw_list(&mut self, canvas: &mut Canvas<'_>, view: &ListView<'_>, palette: &Palette, s: f32) {
        let (g, list, t) = (view.geom, view.list, view.strings);
        let size = (Typography::BODY * s).round();
        if let Some(rect) = g.search {
            let look = SearchFieldLook { focused: view.state.search_focused, ..SearchFieldLook::default() };
            draw_search_field(canvas, &mut self.text, &mut self.icons, rect, &view.state.search, list.names.search, look, palette, s);
        }
        let chosen = view.state.choosing.then_some(view.state.chosen.len());
        let (words, ink) = match view.said.filter(|_| chosen.is_none()) {
            Some(said) => (said.to_string(), palette.blue),
            None if list.entries.is_empty() => (String::new(), palette.secondary),
            None => (list.summary(t, chosen), if chosen.is_some() { palette.blue } else { palette.secondary }),
        };
        self.text.draw_text_in_rect(canvas, &words, g.said, FontFace::Regular, size, ink);
        for button in &g.buttons {
            let over = view.hovered == Some(button.hit);
            let (fill, ink) = button_ink(palette, button.strong, button.off, over, over && view.pressed == Some(button.hit));
            canvas.fill_rounded_rect(button.rect, (button.rect.height * 0.5).round(), fill);
            self.text.draw_text_centered(canvas, button.caption, button.rect, FontFace::Regular, size, ink);
        }
        if let (Some(rect), Some(field)) = (g.add_field, view.state.adding.as_ref()) {
            let look = TextInputLook { focused: view.state.add_focused, invalid: view.state.wrong, ..TextInputLook::default() };
            draw_text_input(canvas, &mut self.text, rect, field, t.list_add_hint, look, &super::prefs_form::written_palette(palette), s);
        }
        if let Some(rect) = g.wrong {
            self.text.draw_text_in_rect(canvas, t.list_add_wrong, rect, FontFace::Regular, (Typography::FOOTNOTE * s).round(), palette.destructive);
        }
        if let Some(rect) = g.empty {
            self.draw_empty(canvas, list, rect, t, palette, s);
        }
        for (part, rect) in &g.heads {
            let words = RectF::new(rect.x, rect.y + 4.0 * s, rect.width, rect.height - 8.0 * s);
            self.text.draw_text_in_rect(canvas, &list.parts[*part], words, FontFace::Semibold, size, palette.primary);
        }
        for card in &g.cards {
            draw_card(canvas, *card, palette, s);
        }
        let mut above = f32::MIN;
        for &(n, rect) in &g.lines {
            let joined = (rect.y - above).abs() < 1.5;
            above = rect.bottom();
            if canvas.is_visible(rect) {
                self.draw_list_line(canvas, view, n, rect, joined, palette, s);
            }
        }
    }

    fn draw_empty(&mut self, canvas: &mut Canvas<'_>, list: &List, rect: RectF, t: &SonariStrings, palette: &Palette, s: f32) {
        let size = (Typography::BODY * s).round();
        let none = list.entries.is_empty();
        let (title, detail) = if none { (list.names.empty, list.names.empty_detail) } else { (t.find_none, "") };
        // Not known yet.
        if title.is_empty() {
            return;
        }
        if !list.whole {
            draw_card(canvas, rect, palette, s);
            return self.text.draw_text_centered(canvas, title, rect, FontFace::Regular, size, palette.secondary);
        }
        let mask = self.glyphs.mask(list.names.glyph, (44.0 * s).round() as u32);
        canvas.blit_centered_mask(mask, rect.center_x(), rect.y + 54.0 * s, with_alpha(palette.blue, 0.85));
        self.text.draw_text_centered(canvas, title, RectF::new(rect.x, rect.y + 92.0 * s, rect.width, 24.0 * s), FontFace::Semibold, (15.0 * s).round(), palette.primary);
        self.text.draw_text_centered(canvas, detail, RectF::new(rect.x, rect.y + 118.0 * s, rect.width, 20.0 * s), FontFace::Regular, size, palette.secondary);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_list_line(&mut self, canvas: &mut Canvas<'_>, view: &ListView<'_>, n: usize, rect: RectF, joined: bool, palette: &Palette, s: f32) {
        let (g, state) = (view.geom, view.state);
        let Some(entry) = view.list.entries.get(n) else {
            return;
        };
        let on = |hit: Option<ListHit>| matches!(hit, Some(ListHit::Line(k) | ListHit::Check(k) | ListHit::Drop(k) | ListHit::Open(k)) if k == n);
        let hovered = on(view.hovered);
        let chosen = state.chosen.contains(&entry.id);
        let icon = g.icon(rect);
        if joined {
            let x = icon.right() + 12.0 * s;
            canvas.fill_rect(RectF::new(x, rect.y, rect.right() - 14.0 * s - x, s.round().max(1.0)), palette.separator);
        }
        let inset = RectF::new(rect.x + 4.0 * s, rect.y + 3.0 * s, rect.width - 8.0 * s, rect.height - 6.0 * s);
        if chosen {
            canvas.fill_rounded_rect(inset, (8.0 * s).round(), with_alpha(palette.blue, if palette.dark { 0.22 } else { 0.12 }));
        } else if hovered && (state.choosing || entry.opens != Opens::Nothing) {
            let held = on(view.pressed);
            canvas.fill_rounded_rect(inset, (8.0 * s).round(), with_alpha(palette.primary, if held { 0.09 } else { 0.05 }));
        }
        if g.edit > 0.01 && entry.goes {
            let check = g.check(rect);
            if chosen {
                canvas.fill_circle(check.center_x(), check.center_y(), check.width * 0.5, with_alpha(palette.blue, g.edit));
                let mask = self.glyphs.mask(cup::CHECKMARK, (11.0 * s).round() as u32);
                canvas.blit_centered_mask(mask, check.center_x(), check.center_y(), with_alpha(0xFF_FFFFFF, g.edit));
            } else {
                let ink = with_alpha(palette.primary, 0.32 * g.edit);
                canvas.stroke_rounded_rect_specular(check, check.width * 0.5, ink, ink);
            }
        }
        let faded = match &entry.mark {
            Mark::Extension(_, on) if !on => 0.45,
            _ => 1.0,
        };
        self.draw_mark(canvas, &entry.mark, icon, view, palette, s);
        let control = g.controls.iter().find(|(key, _, _)| *key == Key::Line(n)).map(|(_, _, control)| *control);
        let end = control.map_or(rect.right() - 14.0 * s - after_control(entry, view.list.crosses(), s), |c| c.x);
        let x = icon.right() + 12.0 * s;
        let words = |y: f32, h: f32| RectF::new(x, rect.y + y * s, (end - 12.0 * s - x).max(4.0), h * s);
        let (size, small) = ((Typography::BODY * s).round(), (Typography::FOOTNOTE * s).round());
        let ink = with_alpha(palette.primary, faded);
        if entry.detail.is_empty() {
            self.text.draw_text_in_rect(canvas, &entry.title, words(0.0, LINE_H), FontFace::Regular, size, ink);
        } else {
            self.text.draw_text_in_rect(canvas, &entry.title, words(6.0, 20.0), FontFace::Regular, size, ink);
            self.text.draw_text_in_rect(canvas, &entry.detail, words(25.0, 18.0), FontFace::Regular, small, palette.secondary);
        }
        // While lines are chosen a click opens none.
        if entry.opens != Opens::Nothing && !state.choosing {
            let (glyph, size) = if entry.opens == Opens::Edit { (cup::PENCIL, 17.0) } else { (cup::CHEVRON_RIGHT, 11.0) };
            let mask = self.glyphs.mask(glyph, (size * s).round() as u32);
            canvas.blit_centered_mask(mask, rect.right() - 18.0 * s, rect.center_y(), with_alpha(palette.primary, if hovered { 0.55 } else { 0.3 }));
        }
        if entry.goes && !state.choosing && hovered {
            let over = view.hovered == Some(ListHit::Drop(n));
            let cross = g.cross(rect, entry);
            if over {
                let held = view.pressed == Some(ListHit::Drop(n));
                canvas.fill_circle(cross.center_x(), cross.center_y(), cross.width * 0.5, with_alpha(palette.primary, if held { 0.18 } else { 0.10 }));
            }
            let mask = self.glyphs.mask(cup::XMARK, (11.0 * s).round() as u32);
            canvas.blit_centered_mask(mask, cross.center_x(), cross.center_y(), with_alpha(palette.primary, if over { 0.8 } else { 0.45 }));
        }
    }

    pub(super) fn draw_mark(&mut self, canvas: &mut Canvas<'_>, mark: &Mark, rect: RectF, view: &ListView<'_>, palette: &Palette, s: f32) {
        match mark {
            Mark::Site(site) => self.draw_site_mark(canvas, site, rect, view.sites),
            Mark::Extension(key, on) => self.draw_extension_mark(canvas, key, *on, rect, view.extensions, palette, s),
            Mark::Glyph(glyph) => {
                let mask = self.glyphs.mask(*glyph, (18.0 * s).round() as u32);
                canvas.blit_centered_mask(mask, rect.center_x(), rect.center_y(), palette.secondary);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_extension_mark(&mut self, canvas: &mut Canvas<'_>, key: &str, on: bool, rect: RectF, icons: &HashMap<String, IconBitmap>, palette: &Palette, s: f32) {
        let faded = if on { 1.0 } else { 0.4 };
        match icons.get(key) {
            Some(icon) => canvas.blit_bitmap(icon, rect, faded),
            None => {
                canvas.fill_rounded_rect(rect, (6.0 * s).round(), with_alpha(palette.blue, 0.85 * faded));
                let mask = self.glyphs.mask(cup::SQUARE_GRID_2X2, (14.0 * s).round() as u32);
                canvas.blit_centered_mask(mask, rect.center_x(), rect.center_y(), 0xFF_FFFFFF);
            }
        }
    }

    /// A site's own icon, kept from when it was visited, or a tile with its letter.
    pub(super) fn draw_site_mark(&mut self, canvas: &mut Canvas<'_>, site: &str, rect: RectF, icons: &HashMap<String, IconBitmap>) {
        match icons.get(site) {
            Some(icon) => canvas.blit_bitmap(icon, rect, 1.0),
            None => {
                canvas.fill_rounded_rect(rect, (rect.height * 0.24).round(), super::history_page::tile_color(site));
                let first: String = site.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
                self.text.draw_text_centered(canvas, &first, rect, FontFace::Semibold, (rect.height * 0.56).round(), 0xFF_FFFFFF);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;
    use shell_ports::FontSourcePort;

    const NAMES: Names = Names { one: "{0} one", many: "{0} many", search: "", empty: "", empty_detail: "", glyph: 'x' };
    const VIEW: RectF = RectF { x: 232.0, y: 60.0, width: 900.0, height: 700.0 };

    fn t() -> &'static SonariStrings {
        sonari_strings_in(Language::EnUs)
    }

    fn sites(count: usize) -> List {
        let entries = (0..count)
            .map(|n| {
                let site = format!("site{n:04}.example");
                Entry {
                    goes: true,
                    opens: Opens::Place(Place::Site(site.clone())),
                    uses: (n * 7 % 11) as u32,
                    last: n as i64,
                    own: if n % 3 == 0 { vec![Topic::Zoom] } else { vec![Topic::PopUps, Topic::Reader] },
                    open_now: n == 2,
                    detail: if n == 5 { "Camera".into() } else { String::new() },
                    ..Entry::new(site.clone(), Mark::Site(site.clone()), site)
                }
            })
            .collect();
        let mut list = List::new(NAMES, entries);
        list.orders = vec![Order::Name, Order::Own, Order::Uses, Order::Recent];
        list.shows = vec![(Show::All, String::new()), (Show::OpenNow, String::new()), (Show::Own(Topic::Zoom), String::new())];
        list
    }

    fn laid(list: &List, state: &ListState, scroll: f32) -> ListGeom {
        let mut text = TextEngine::from_system_fonts(&crate::finder_fonts::Win32FontSource.load_ui_fonts());
        let room = Room { left: 300.0, column: 680.0, top: 120.0 - scroll, view: VIEW, scale: 1.0 };
        lay_out(&mut text, list, state, false, t(), &room)
    }

    fn titles(list: &List) -> Vec<&str> {
        list.lines().map(|n| list.entries[n].title.as_str()).collect()
    }

    /// The user's list went on and on: with hundreds of sites only a screenful is laid out.
    #[test]
    fn only_the_lines_on_screen_are_placed_however_many_there_are() {
        let mut list = sites(5_000);
        let state = ListState::default();
        list.arrange(&state);
        for scroll in [0.0, 40_000.0, 249_000.0] {
            let g = laid(&list, &state, scroll);
            assert!(g.lines.len() < 30, "{} lines placed at {scroll}", g.lines.len());
            assert!(g.lines.iter().any(|(_, r)| r.y >= VIEW.y && r.bottom() <= VIEW.bottom()), "and they are on screen");
            assert!(g.cards.iter().all(|c| c.height < 2_000.0), "nor is a card drawn as tall as the whole list");
            assert!(g.bottom + scroll > 250_000.0, "the page is as tall as all of it");
        }
    }

    #[test]
    fn search_filter_and_order_choose_what_is_listed_and_how() {
        let mut list = sites(12);
        let mut state = ListState::default();
        list.arrange(&state);
        assert_eq!(titles(&list)[0], "site0000.example");
        assert_eq!(list.summary(t(), None), "12 many");
        state.search = TextField::new("CAMERA", 200);
        list.arrange(&state);
        assert_eq!(titles(&list), ["site0005.example"], "by what its line says too");
        assert!(list.summary(t(), None).contains("12 many"), "and still says of how many");
        state.search = TextField::new("nothing like it", 200);
        list.arrange(&state);
        assert!(titles(&list).is_empty() && laid(&list, &state, 0.0).empty.is_some());
        state.search = TextField::new("", 200);
        state.show = Show::OpenNow;
        list.arrange(&state);
        assert_eq!(titles(&list), ["site0002.example"]);
        state.show = Show::Own(Topic::Zoom);
        list.arrange(&state);
        assert_eq!(titles(&list).len(), 4);
        // A filter whose last entry went shows them all again, and not an empty page.
        state.show = Show::Own(Topic::Trackers);
        list.arrange(&state);
        assert_eq!(titles(&list).len(), 12);
        state.order = Order::Recent;
        list.arrange(&state);
        assert_eq!(titles(&list)[0], "site0011.example");
        state.order = Order::Uses;
        list.arrange(&state);
        let uses: Vec<u32> = list.lines().map(|n| list.entries[n].uses).collect();
        assert!(uses.is_sorted_by(|a, b| a >= b), "{uses:?}");
    }

    #[test]
    fn parts_have_their_heading_over_a_card_of_their_own() {
        let mut list = sites(6);
        list.parts = vec!["Allowed".into(), "Denied".into(), "Asked".into()];
        for (n, entry) in list.entries.iter_mut().enumerate() {
            entry.part = [0, 2, 0, 2, 2, 0][n];
        }
        let state = ListState::default();
        list.arrange(&state);
        assert_eq!(titles(&list), ["site0000.example", "site0002.example", "site0005.example", "site0001.example", "site0003.example", "site0004.example"]);
        let g = laid(&list, &state, 0.0);
        assert_eq!(g.heads.iter().map(|(part, _)| *part).collect::<Vec<_>>(), [0, 2], "a part with nothing has no heading");
        assert_eq!(g.cards.len(), 2);
        assert!(g.cards.iter().zip(&g.heads).all(|(card, (_, head))| card.y >= head.bottom() - 0.5));
        assert!(g.cards[0].bottom() < g.heads[1].1.y);
    }

    #[test]
    fn a_line_its_cross_and_its_control_answer_where_they_are_drawn() {
        let mut list = sites(10);
        list.entries[3].control = Some(Control::Choice(vec!["Allow".into(), "Deny".into()], 0));
        list.entries[4].goes = false;
        let mut state = ListState::default();
        list.arrange(&state);
        let g = laid(&list, &state, 0.0);
        let (n, rect) = g.lines[3];
        let cross = g.cross(rect, &list.entries[n]);
        assert_eq!(g.hit(&list, false, cross.center_x(), cross.center_y()), Some(ListHit::Drop(n)));
        assert_eq!(g.hit(&list, false, rect.x + 100.0, rect.center_y()), Some(ListHit::Line(n)));
        let control = g.controls.iter().find(|(key, _, _)| *key == Key::Line(n)).unwrap().2;
        assert!(control.right() <= cross.x + 1.0, "the control and the cross do not overlap: {control:?} {cross:?}");
        assert_eq!(g.rect_of(&list, ListHit::Line(n)), Some(rect));
        // While choosing, a line is its box; one that cannot go cannot be chosen.
        state.choose(true, true);
        let g = laid(&list, &state, 0.0);
        assert_eq!(g.hit(&list, true, rect.center_x(), rect.center_y()), Some(ListHit::Check(3)));
        let still = g.lines[4].1;
        assert_eq!(g.hit(&list, true, still.center_x(), still.center_y()), None);
        // With nothing chosen, Remove is there but does not answer.
        let remove = g.buttons.iter().find(|b| b.hit == ListHit::Remove).unwrap().clone();
        assert_eq!(g.hit(&list, true, remove.rect.center_x(), remove.rect.center_y()), None);
        assert!(!g.stops().contains(&ListHit::Remove));
        state.pick(&list, 3, false);
        let g = laid(&list, &state, 0.0);
        assert_eq!(g.hit(&list, true, remove.rect.center_x(), remove.rect.center_y()), Some(ListHit::Remove));
    }

    /// As in Safari's: a click has it alone, Ctrl one more or less, Shift all between.
    #[test]
    fn in_a_box_a_click_chooses_a_line_and_the_keys_held_more_of_them() {
        let mut list = sites(8);
        list.boxed = true;
        list.entries[4].goes = false;
        let mut state = ListState::default();
        list.arrange(&state);
        assert!((list.tops[1] - list.tops[0] - BOX_LINE_H).abs() < 0.01);
        let chosen = |state: &ListState| {
            let mut all: Vec<usize> = list.entries.iter().enumerate().filter(|(_, e)| state.chosen.contains(&e.id)).map(|(n, _)| n).collect();
            all.sort_unstable();
            all
        };
        state.select(&list, 2, false, false);
        state.select(&list, 6, false, false);
        assert_eq!(chosen(&state), [6]);
        state.select(&list, 3, false, true);
        assert_eq!(chosen(&state), [3, 4, 5, 6]);
        state.select(&list, 5, true, false);
        assert_eq!(chosen(&state), [3, 4, 6]);
        assert_eq!(state.going(&list).len(), 2, "one that has nothing of its own is chosen, and stays");
        assert!(!state.choosing, "with no boxes to tick");
    }

    #[test]
    fn shift_chooses_all_between_two_lines_as_they_are_listed() {
        let mut list = sites(8);
        list.entries[4].goes = false;
        let mut state = ListState { order: Order::Recent, ..ListState::default() };
        list.arrange(&state);
        state.choose(true, true);
        state.pick(&list, 6, false);
        state.pick(&list, 3, true);
        let mut chosen: Vec<&str> = state.chosen.iter().map(String::as_str).collect();
        chosen.sort_unstable();
        assert_eq!(chosen, ["site0003.example", "site0005.example", "site0006.example"], "but not the one that cannot go");
        state.pick(&list, 6, false);
        assert_eq!(state.chosen.len(), 2, "again, and it is not");
        state.pick_all(&list);
        assert_eq!(state.chosen.len(), 7);
        state.pick_all(&list);
        assert!(state.chosen.is_empty());
    }

    /// What is chosen and hidden by a search would be removed unseen.
    #[test]
    fn choosing_all_takes_only_what_is_listed() {
        let mut list = sites(12);
        let mut state = ListState { show: Show::Own(Topic::Zoom), ..ListState::default() };
        list.arrange(&state);
        state.choose(true, true);
        state.pick_all(&list);
        assert_eq!(state.chosen.len(), 4);
    }

    #[test]
    fn the_lines_close_up_and_the_boxes_come_in_and_then_all_is_still() {
        let mut list = sites(10);
        let mut state = ListState::default();
        list.arrange(&state);
        let gone: HashSet<String> = ["site0002.example".to_string(), "site0003.example".to_string()].into();
        state.close_up(&list, &gone, false);
        state.choose(true, false);
        list.entries.retain(|entry| !gone.contains(&entry.id));
        list.arrange(&state);
        assert!(state.moving());
        let g = laid(&list, &state, 0.0);
        assert!((g.lines[2].1.y - g.lines[1].1.bottom() - 2.0 * LINE_H).abs() < 1.5, "the lines after start from where they were");
        let mut frames = 0;
        while state.moving() {
            state.step(1.0 / 60.0);
            frames += 1;
            assert!(frames < 90, "it never settles");
        }
        let g = laid(&list, &state, 0.0);
        assert!(g.lines.windows(2).all(|l| (l[1].1.y - l[0].1.bottom()).abs() < 1.0));
        assert!((g.edit - 1.0).abs() < 0.01);
        // With motion reduced nothing moves at all.
        state.choose(false, true);
        state.close_up(&list, &["site0005.example".to_string()].into(), true);
        assert!(!state.moving());
    }

    #[test]
    fn a_short_list_in_a_section_has_no_tools_and_narrow_buttons_go_under_the_count() {
        let mut list = sites(FEW);
        list.whole = false;
        let state = ListState::default();
        list.arrange(&state);
        assert!(laid(&list, &state, 0.0).search.is_none());
        let mut list = sites(FEW + 1);
        list.whole = false;
        list.add = Some(t().ext_add_group);
        list.arrange(&state);
        let wide = laid(&list, &state, 0.0);
        assert!(wide.search.is_some());
        assert!(wide.buttons.iter().all(|b| (b.rect.y - wide.said.y).abs() < 0.5 && b.rect.x >= wide.said.right()));
        let mut text = TextEngine::from_system_fonts(&crate::finder_fonts::Win32FontSource.load_ui_fonts());
        let room = Room { left: 240.0, column: 230.0, top: 120.0, view: VIEW, scale: 1.0 };
        let narrow = lay_out(&mut text, &list, &state, false, t(), &room);
        assert!(narrow.buttons.iter().all(|b| b.rect.y >= narrow.said.bottom()));
    }
}
