//! Arranging the Start Page: which widgets are chosen, what is held and where it is drawn to, the
//! others making room, and what was done, to be undone. Nothing here knows of a window: it is told
//! of the pointer in the page's own DIPs, from its middle and its top.

use std::collections::HashMap;

use mako_ui::geom::RectF;
use mako_ui::motion::{DampedSpring, MotionPreference, SpringSpec};
use shell_core::calendar::date::Date;
use shell_core::sonari::start::change::sized;
use shell_core::sonari::start::layout::{Align, Bounds, Guide, Resize, Sides, Steps, snap_move, snap_resize};
use shell_core::sonari::start::{Kind, MOST_PAGES, Place, Size, StartBoard, StartPages, Widget, WidgetId, WidgetKind};

use super::{Item, StartData};

/// How far the pointer goes, in DIPs, before what is pressed is carried.
const SLACK: f32 = 4.0;
/// Of the widgets that make room, and of what is let go.
const GLIDE: SpringSpec = SpringSpec { stiffness: 420.0, zeta: 0.86, pos_eps: 0.05, vel_eps: 1.0 };
/// Of the pull towards a line, while carried.
const PULL: SpringSpec = SpringSpec { stiffness: 1500.0, zeta: 0.92, pos_eps: 0.05, vel_eps: 1.0 };
/// Of a widget that comes, and of one that goes.
const POP: SpringSpec = SpringSpec { stiffness: 360.0, zeta: 0.70, pos_eps: 0.003, vel_eps: 0.02 };
const GONE: SpringSpec = SpringSpec { stiffness: 620.0, zeta: 1.0, pos_eps: 0.02, vel_eps: 0.2 };

/// A widget's four edges: left, top, right and bottom.
type Edges = [f32; 4];

fn edges(p: Place) -> Edges {
    [p.x as f32, p.y as f32, p.right() as f32, p.bottom() as f32]
}

fn rect_of([l, t, r, b]: Edges) -> RectF {
    RectF::new(l, t, (r - l).max(1.0), (b - t).max(1.0))
}

/// A widget on its way to its place.
struct Glide {
    at: [DampedSpring; 4],
    /// How much of its size it has: it grows as it comes.
    pop: DampedSpring,
}

impl Glide {
    fn at(place: Place, pop: f32) -> Self {
        let mut own = Self { at: edges(place).map(|v| DampedSpring::new(v, GLIDE)), pop: DampedSpring::new(pop, POP) };
        own.pop.set_target(1.0);
        own
    }

    fn go(&mut self, place: Place) {
        for (spring, to) in self.at.iter_mut().zip(edges(place)) {
            spring.set_target(to);
        }
    }

    fn moving(&self) -> bool {
        self.pop.is_moving() || self.at.iter().any(DampedSpring::is_moving)
    }
}

/// What the pointer holds.
#[derive(Clone, Debug, PartialEq)]
enum Hold {
    /// Widgets, each from where it was. `new` was just taken from the gallery; let go without
    /// having been moved, `only` is the one chosen.
    Widgets { from: Vec<(WidgetId, Place)>, new: bool, only: Option<WidgetId> },
    /// Sides of a widget.
    Sides { id: WidgetId, from: Place, sides: Sides },
    /// A corner of the rectangle that chooses what it touches, besides those chosen before.
    Choosing { had: Vec<WidgetId> },
    /// One of the gallery's.
    Card(Kind, Size),
}

#[derive(Debug)]
struct Held {
    what: Hold,
    /// Where the pointer took it, and whether it has gone from there.
    at: (f32, f32),
    moved: bool,
    before: StartPages,
}

/// The widgets carried, as the pointer has them, and how far they are drawn from there.
struct Carry {
    raw: Vec<(WidgetId, Edges)>,
    pull: [DampedSpring; 4],
}

/// The Start Page being arranged.
pub(in crate::sonari) struct Edit {
    pub pages: StartPages,
    /// The page as Sonari lays it out by itself: kept so, nothing is written of it.
    own: StartPages,
    pub selected: Vec<WidgetId>,
    steps: Steps<StartPages>,
    glide: HashMap<WidgetId, Glide>,
    leaving: Vec<(Item, DampedSpring)>,
    held: Option<Held>,
    carry: Option<Carry>,
    pub guides: Vec<Guide>,
    /// The rectangle being drawn round widgets to choose them.
    pub choosing: Option<RectF>,
}

impl Edit {
    /// Begins with `pages`, or with the page as Sonari lays it out (`own`) when there are none.
    pub(in crate::sonari) fn new(pages: StartPages, own: StartPages) -> Self {
        let pages = if pages.pages.is_empty() { own.clone() } else { pages };
        let mut edit = Self {
            pages,
            own,
            selected: Vec::new(),
            steps: Steps::default(),
            glide: HashMap::new(),
            leaving: Vec::new(),
            held: None,
            carry: None,
            guides: Vec::new(),
            choosing: None,
        };
        edit.place_all();
        edit
    }

    /// Goes on from the steps of the last time the page was arranged: they can still be undone.
    pub(in crate::sonari) fn with_steps(mut self, mut steps: Steps<StartPages>) -> Self {
        steps.each(|pages| {
            if pages.pages.is_empty() {
                pages.clone_from(&self.own);
            }
        });
        self.steps = steps;
        self
    }

    /// What was done, to be undone later. The page as Sonari lays it out is none there: it may be
    /// another by then.
    pub(in crate::sonari) fn into_steps(self) -> Steps<StartPages> {
        let Self { own, mut steps, .. } = self;
        steps.each(|pages| {
            if *pages == own {
                *pages = StartPages::default();
            }
        });
        steps
    }

    /// Has `change` done to the pages as they are and as they were, `besides` too: what is no step
    /// of arranging them is not undone by one, nor put back with what is held. The page as Sonari
    /// lays it out is none, as it is kept.
    pub(in crate::sonari) fn each<'a>(&'a mut self, besides: impl Iterator<Item = &'a mut StartPages>, mut change: impl FnMut(&mut StartPages)) {
        let Self { pages, own, steps, held, .. } = self;
        let mut one = |pages: &mut StartPages| {
            if *pages == *own {
                *pages = StartPages::default();
            }
            change(pages);
            if pages.pages.is_empty() {
                pages.clone_from(own);
            }
        };
        one(pages);
        if let Some(held) = held {
            one(&mut held.before);
        }
        steps.each(&mut one);
        besides.for_each(one);
    }

    /// The pages are others than they were, not by arranging them: they are shown.
    pub(in crate::sonari) fn came(&mut self, shown: &StartData) {
        self.pages.current = self.pages.current.min(self.pages.pages.len().saturating_sub(1));
        self.send_all(shown);
    }

    /// A number no widget has, or had in what can be undone.
    pub(in crate::sonari) fn next_id(&self) -> WidgetId {
        self.steps.iter().map(StartPages::next_id).fold(self.pages.next_id(), WidgetId::max)
    }

    /// The pages as they are kept: none when all is as Sonari would have it.
    pub(in crate::sonari) fn written(&self) -> StartPages {
        if self.pages == self.own { StartPages::default() } else { self.pages.clone() }
    }

    pub(in crate::sonari) fn page(&self) -> &StartBoard {
        &self.pages.pages[self.pages.current]
    }

    pub(in crate::sonari) fn page_mut(&mut self) -> &mut StartBoard {
        let current = self.pages.current;
        &mut self.pages.pages[current]
    }

    /// The one widget chosen, when it is one.
    pub(in crate::sonari) fn chosen(&self) -> Option<&Widget> {
        match self.selected.as_slice() {
            [one] => self.page().widget(*one),
            _ => None,
        }
    }

    pub(in crate::sonari) fn can_undo(&self) -> bool {
        self.steps.can_undo()
    }

    pub(in crate::sonari) fn can_redo(&self) -> bool {
        self.steps.can_redo()
    }

    pub(in crate::sonari) fn is_carrying(&self) -> bool {
        self.held.as_ref().is_some_and(|h| h.moved && matches!(h.what, Hold::Widgets { .. } | Hold::Sides { .. }))
    }

    /// One taken from the gallery is on its way to the page.
    pub(in crate::sonari) fn is_bringing(&self) -> bool {
        self.held.as_ref().is_some_and(|h| matches!(h.what, Hold::Widgets { new: true, .. }))
    }

    pub(in crate::sonari) fn is_holding(&self) -> bool {
        self.held.is_some()
    }

    fn carries(&self, id: WidgetId) -> bool {
        self.carry.as_ref().is_some_and(|c| c.raw.iter().any(|r| r.0 == id))
    }

    pub(in crate::sonari) fn moving(&self) -> bool {
        self.glide.values().any(Glide::moving)
            || !self.leaving.is_empty()
            || self.carry.as_ref().is_some_and(|c| c.pull.iter().any(DampedSpring::is_moving))
    }

    /// Where a widget is shown now.
    fn shown(&self, id: WidgetId) -> Option<Edges> {
        if let Some(carry) = &self.carry
            && let Some((_, raw)) = carry.raw.iter().find(|r| r.0 == id)
        {
            return Some(std::array::from_fn(|n| raw[n] + carry.pull[n].value));
        }
        self.glide.get(&id).map(|g| std::array::from_fn(|n| g.at[n].value))
    }

    /// Puts the widgets of `data` where they are shown now, those carried over the others, with
    /// those that are going.
    pub(in crate::sonari) fn arrange(&self, data: &mut StartData) {
        data.items.retain(|item| self.page().widget(item.id).is_some());
        for item in &mut data.items {
            if let Some(at) = self.shown(item.id) {
                item.place = rect_of(at);
            }
            item.pop = self.glide.get(&item.id).map_or(1.0, |g| g.pop.value);
            item.lifted = self.carries(item.id) || item.pop != 1.0;
        }
        data.items.extend(self.leaving.iter().map(|(item, pop)| Item { pop: pop.value, lifted: true, ..item.clone() }));
        data.items.sort_by_key(|item| self.carries(item.id));
    }

    /// All of the page at its place at once.
    fn place_all(&mut self) {
        self.glide = self.page().widgets.iter().map(|w| (w.id, Glide::at(w.place, 1.0))).collect();
        self.leaving.clear();
        self.selected.retain(|&id| self.pages.pages[self.pages.current].widget(id).is_some());
    }

    /// The widgets go to their places; new ones come, and those of `shown` that are not on the page
    /// any more go.
    fn send_all(&mut self, shown: &StartData) {
        let page = &self.pages.pages[self.pages.current];
        for widget in &page.widgets {
            match self.glide.get_mut(&widget.id) {
                Some(glide) => glide.go(widget.place),
                None => {
                    self.glide.insert(widget.id, Glide::at(widget.place, 0.3));
                }
            }
        }
        for item in &shown.items {
            let gone = page.widget(item.id).is_none() && !self.leaving.iter().any(|(l, _)| l.id == item.id);
            if gone && self.glide.contains_key(&item.id) {
                let mut pop = DampedSpring::new(item.pop, GONE);
                pop.set_target(0.0);
                self.leaving.push((item.clone(), pop));
            }
        }
        self.glide.retain(|&id, _| page.widget(id).is_some());
        self.leaving.retain(|(item, _)| page.widget(item.id).is_none());
        self.selected.retain(|&id| page.widget(id).is_some());
    }

    /// All the page has is brought inside it, `wide` as it is.
    pub(in crate::sonari) fn bring_inside(&mut self, wide: i32) {
        let bounds = Bounds::of(wide, i32::from(self.page().margin));
        let places: Vec<Place> = self.page().widgets.iter().map(|w| w.place).collect();
        let fitted = shell_core::sonari::start::layout::fit(&places, bounds);
        for (widget, place) in self.page_mut().widgets.iter_mut().zip(fitted) {
            widget.place = place;
        }
    }

    /// The page got narrower or wider, or its margin did: all goes inside.
    pub(in crate::sonari) fn refit(&mut self, wide: i32, shown: &StartData) {
        self.bring_inside(wide);
        self.send_all(shown);
    }

    /// The widgets that are as tall as what they list are that tall, those under them making room.
    /// Not a change to undo.
    pub(in crate::sonari) fn grow(&mut self, tall: &[(WidgetId, i32)], bounds: Bounds, shown: &StartData) {
        let page = self.page_mut();
        let grown: Vec<(WidgetId, Place)> =
            tall.iter().filter_map(|&(id, h)| Some((id, Place { h, ..page.widget(id)?.place })).filter(|(id, p)| page.widget(*id).is_some_and(|w| w.place != *p))).collect();
        if !grown.is_empty() {
            for (id, place) in grown {
                page.move_to(&[(id, place)], bounds);
            }
            self.send_all(shown);
        }
    }

    /// Each widget of the page is where it is shown, however it came to be there.
    pub(in crate::sonari) fn take_places(&mut self, places: &[(WidgetId, Place)]) {
        for &(id, place) in places {
            if let Some(widget) = self.page_mut().widget_mut(id) {
                widget.place = place;
            }
        }
        self.place_all();
    }

    /// A widget is pressed: chosen, alone or `adding` it to the others, and held.
    pub(in crate::sonari) fn press_widget(&mut self, id: WidgetId, at: (f32, f32), adding: bool) {
        let chosen = self.selected.contains(&id);
        match (chosen, adding) {
            (true, true) => {
                self.selected.retain(|&s| s != id);
                return;
            }
            (false, true) => self.selected.push(id),
            (false, false) => self.selected = vec![id],
            (true, false) => {}
        }
        let page = self.page();
        let from: Vec<(WidgetId, Place)> = page.loose(&self.selected).into_iter().filter_map(|id| Some((id, page.widget(id)?.place))).collect();
        let only = (chosen && !adding).then_some(id);
        self.hold(Hold::Widgets { from, new: false, only }, at);
    }

    pub(in crate::sonari) fn press_sides(&mut self, id: WidgetId, sides: Sides, at: (f32, f32)) {
        if let Some(widget) = self.page().widget(id).filter(|w| !w.locked) {
            let from = widget.place;
            self.selected = vec![id];
            self.hold(Hold::Sides { id, from, sides }, at);
        }
    }

    pub(in crate::sonari) fn press_page(&mut self, at: (f32, f32), adding: bool) {
        if !adding {
            self.selected.clear();
        }
        let had = self.selected.clone();
        self.hold(Hold::Choosing { had }, at);
    }

    pub(in crate::sonari) fn press_card(&mut self, kind: Kind, size: Size, at: (f32, f32)) {
        self.hold(Hold::Card(kind, size), at);
    }

    fn hold(&mut self, what: Hold, at: (f32, f32)) {
        self.held = Some(Held { what, at, moved: false, before: self.pages.clone() });
    }

    /// The pointer, holding something, is at `at`. With `free` nothing draws it. Whether anything
    /// changed.
    pub(in crate::sonari) fn drag(&mut self, at: (f32, f32), bounds: Bounds, free: bool, today: Date, shown: &StartData) -> bool {
        let Some(held) = &mut self.held else {
            return false;
        };
        let (dx, dy) = (at.0 - held.at.0, at.1 - held.at.1);
        if !held.moved && dx.hypot(dy) < SLACK {
            return false;
        }
        let began = !held.moved;
        held.moved = true;
        let (what, origin) = (held.what.clone(), held.at);
        let mut page = held.before.pages[held.before.current].clone();
        let grid = page.grid.step();
        match what {
            Hold::Card(kind, size) => {
                // It comes under the pointer, and is carried from there.
                let (w, h) = kind.size(size);
                let id = self.next_id();
                let place = Place::new((at.0 - w as f32 * 0.5) as i32, (at.1 - h as f32 * 0.5) as i32, w, h);
                if !self.page().takes(kind) {
                    self.held = None;
                    return false;
                }
                if let Some(held) = &mut self.held {
                    held.what = Hold::Widgets { from: vec![(id, place)], new: true, only: None };
                    held.at = at;
                }
                self.page_mut().widgets.push(Widget::new(id, WidgetKind::new(kind, today), place));
                self.glide.insert(id, Glide::at(place, 0.3));
                self.selected = vec![id];
                self.carry_from(&[(id, place)]);
                true
            }
            Hold::Widgets { from, new, .. } => {
                if from.is_empty() {
                    return false;
                }
                if began {
                    self.carry_from(&from);
                }
                let (mx, my) = (dx.round() as i32, dy.round() as i32);
                let all = from.iter().map(|f| f.1).reduce(Place::around).unwrap_or_default();
                let there = all.moved(mx, my);
                if new && let Some(widget) = self.pages.pages[self.pages.current].widget(from[0].0) {
                    page.widgets.push(widget.clone());
                }
                let others = others_of(&page, &from.iter().map(|f| f.0).collect::<Vec<_>>(), there);
                let snapped = snap_move(there, &others, bounds, grid, free);
                let by = (snapped.place.x - all.x, snapped.place.y - all.y);
                let to: Vec<(WidgetId, Place)> = from.iter().map(|&(id, p)| (id, p.moved(by.0, by.1))).collect();
                page.move_to(&to, bounds);
                self.guides = snapped.guides;
                self.pages.pages[self.pages.current] = page;
                if let Some(carry) = &mut self.carry {
                    for ((_, raw), (_, place)) in carry.raw.iter_mut().zip(&from) {
                        let e = edges(*place);
                        *raw = [e[0] + dx, e[1] + dy, e[2] + dx, e[3] + dy];
                    }
                    let (px, py) = (by.0 as f32 - dx, by.1 as f32 - dy);
                    for (spring, to) in carry.pull.iter_mut().zip([px, py, px, py]) {
                        spring.set_target(to);
                    }
                }
                self.send_all(shown);
                true
            }
            Hold::Sides { id, from, sides } => {
                if began {
                    self.carry_from(&[(id, from)]);
                }
                let Some(kind) = page.widget(id).map(|w| w.kind.kind()) else {
                    return false;
                };
                let most = (kind.most().0.min(bounds.width()), kind.most().1);
                // On a page narrower than its least, it is as wide as the page.
                let least = (kind.least().0.min(most.0), kind.least().1);
                let e = edges(from);
                let mut raw = e;
                if sides.left {
                    raw[0] = (e[0] + dx).clamp(e[2] - most.0 as f32, e[2] - least.0 as f32);
                }
                if sides.right {
                    raw[2] = (e[2] + dx).clamp(e[0] + least.0 as f32, e[0] + most.0 as f32);
                }
                if sides.top {
                    raw[1] = (e[1] + dy).clamp(e[3] - most.1 as f32, e[3] - least.1 as f32);
                }
                if sides.bottom {
                    raw[3] = (e[3] + dy).clamp(e[1] + least.1 as f32, e[1] + most.1 as f32);
                }
                let [l, t, r, b] = raw.map(|v| v.round() as i32);
                let there = Place::new(l, t, r - l, b - t);
                let others = others_of(&page, &[id], there);
                let snapped = snap_resize(there, Resize { sides, least, most }, &others, bounds, grid, free);
                let place = sized(kind, snapped.place);
                if let Some(widget) = page.widget_mut(id)
                    && (sides.top || sides.bottom)
                {
                    widget.grows = false;
                }
                page.move_to(&[(id, place)], bounds);
                self.guides = snapped.guides;
                self.pages.pages[self.pages.current] = page;
                if let Some(carry) = &mut self.carry {
                    carry.raw[0].1 = raw;
                    for ((spring, to), raw) in carry.pull.iter_mut().zip(edges(place)).zip(raw) {
                        spring.set_target(to - raw);
                    }
                }
                self.send_all(shown);
                true
            }
            Hold::Choosing { had } => {
                let area = RectF::new(origin.0.min(at.0), origin.1.min(at.1), (origin.0 - at.0).abs(), (origin.1 - at.1).abs());
                let touched = |p: Place| {
                    let r = rect_of(edges(p));
                    r.x < area.right() && area.x < r.right() && r.y < area.bottom() && area.y < r.bottom()
                };
                let mut chosen = had;
                chosen.extend(self.page().widgets.iter().filter(|w| touched(w.place)).map(|w| w.id).filter(|id| !self.selected_before(*id)).collect::<Vec<_>>());
                self.selected = chosen;
                self.choosing = Some(area);
                true
            }
        }
    }

    /// Whether `id` was chosen before the rectangle was begun.
    fn selected_before(&self, id: WidgetId) -> bool {
        matches!(&self.held, Some(Held { what: Hold::Choosing { had }, .. }) if had.contains(&id))
    }

    /// `these` follow the pointer from where they are shown now.
    fn carry_from(&mut self, these: &[(WidgetId, Place)]) {
        self.carry = Some(Carry { raw: these.iter().map(|&(id, place)| (id, edges(place))).collect(), pull: [DampedSpring::new(0.0, PULL); 4] });
    }

    /// The pointer lets go of what it holds: it goes to its place. Whether the page changed.
    pub(in crate::sonari) fn drop_held(&mut self, shown: &StartData) -> bool {
        let Some(held) = self.held.take() else {
            return false;
        };
        self.guides.clear();
        self.choosing = None;
        self.put_down();
        if !held.moved {
            if let Hold::Widgets { only: Some(id), .. } = held.what {
                self.selected = vec![id];
            }
            return false;
        }
        self.send_all(shown);
        let changed = held.before != self.pages;
        self.steps.done(held.before, &self.pages);
        changed
    }

    /// What is carried goes on from where it is, to its place.
    fn put_down(&mut self) {
        let Some(carry) = self.carry.take() else {
            return;
        };
        for (id, raw) in carry.raw {
            if let Some(glide) = self.glide.get_mut(&id) {
                for ((at, raw), pull) in glide.at.iter_mut().zip(raw).zip(&carry.pull) {
                    at.value = raw + pull.value;
                    at.velocity = pull.velocity;
                }
            }
        }
    }

    /// Puts back what is held. Whether anything was.
    pub(in crate::sonari) fn cancel(&mut self, shown: &StartData) -> bool {
        let Some(held) = self.held.take() else {
            return false;
        };
        self.guides.clear();
        self.choosing = None;
        self.put_down();
        if let Hold::Choosing { had } = held.what {
            self.selected = had;
        }
        self.pages = held.before;
        self.send_all(shown);
        true
    }

    /// Does `change` to the pages, as one step. Whether it changed anything.
    pub(in crate::sonari) fn change(&mut self, shown: &StartData, change: impl FnOnce(&mut Self)) -> bool {
        self.cancel(shown);
        let (before, page) = (self.pages.clone(), self.pages.current);
        change(self);
        self.pages.current = self.pages.current.min(self.pages.pages.len().saturating_sub(1));
        if self.pages == before {
            return false;
        }
        if self.pages.current == page && self.pages.pages.len() == before.pages.len() {
            self.send_all(shown);
        } else {
            self.place_all();
        }
        self.steps.done(before, &self.pages);
        true
    }

    /// A change that goes on (a slider's): one step from where it began, `before`.
    pub(in crate::sonari) fn changed_since(&mut self, before: StartPages) -> bool {
        let changed = before != self.pages;
        self.steps.done(before, &self.pages);
        changed
    }

    /// A change that went on is not wanted after all: all is as it was `before`.
    pub(in crate::sonari) fn put_back(&mut self, before: StartPages, shown: &StartData) {
        self.pages = before;
        self.send_all(shown);
    }

    pub(in crate::sonari) fn undo(&mut self, shown: &StartData) -> bool {
        self.go_back(shown, true)
    }

    pub(in crate::sonari) fn redo(&mut self, shown: &StartData) -> bool {
        self.go_back(shown, false)
    }

    fn go_back(&mut self, shown: &StartData, back: bool) -> bool {
        self.cancel(shown);
        let now = std::mem::take(&mut self.pages);
        let page = (now.current, now.pages.len());
        let got = if back { self.steps.undo(now) } else { self.steps.redo(now) };
        let changed = got.is_ok();
        self.pages = got.unwrap_or_else(|same| same);
        if (self.pages.current, self.pages.pages.len()) == page {
            self.send_all(shown);
        } else {
            self.place_all();
        }
        changed
    }

    /// Goes to page `n`; not a change to undo. What is held goes back to the page it is of.
    pub(in crate::sonari) fn turn_to(&mut self, n: usize, shown: &StartData) {
        self.cancel(shown);
        if n < self.pages.pages.len() {
            self.pages.current = n;
            self.selected.clear();
            self.place_all();
        }
    }

    /// Puts `page` after the one in front, and goes to it.
    pub(in crate::sonari) fn insert_page(&mut self, mut page: StartBoard) {
        if self.pages.pages.len() >= MOST_PAGES {
            return;
        }
        let next = self.next_id();
        for (n, widget) in page.widgets.iter_mut().enumerate() {
            widget.id = next + n as u64;
        }
        self.pages.current += 1;
        self.pages.pages.insert(self.pages.current.min(self.pages.pages.len()), page);
        self.selected.clear();
    }

    /// The widgets chosen go to the `n`th page: those it can have, and that are not locked.
    pub(in crate::sonari) fn send_to(&mut self, n: usize, wide: i32) {
        if n == self.pages.current || n >= self.pages.pages.len() {
            return;
        }
        let next = self.next_id();
        let page = self.page();
        let there = &self.pages.pages[n];
        let going: Vec<Widget> = page.copies(&self.selected).into_iter().filter(|w| !w.locked && there.takes(w.kind.kind())).collect();
        let bounds = Bounds::of(wide, i32::from(there.margin));
        let made = self.pages.pages[n].paste(&going, next, bounds);
        let ids: Vec<WidgetId> = going.iter().map(|w| w.id).collect();
        self.page_mut().remove(&ids);
        // They are the same ones, on another page.
        for (made, id) in made.into_iter().zip(ids) {
            if let Some(widget) = self.pages.pages[n].widget_mut(made) {
                widget.id = id;
            }
        }
    }

    /// The widgets chosen get the size of the first of them, each as near it as it can.
    pub(in crate::sonari) fn same_size(&mut self, bounds: Bounds) {
        let ids = self.selected.clone();
        let page = self.page_mut();
        let Some(Place { w, h, .. }) = ids.first().and_then(|id| page.widget(*id)).map(|w| w.place) else {
            return;
        };
        for id in page.loose(&ids) {
            if let Some(widget) = page.widget_mut(id) {
                let place = sized(widget.kind.kind(), Place { w, h, ..widget.place });
                widget.grows &= place.h == widget.place.h;
                page.move_to(&[(id, place)], bounds);
            }
        }
    }

    pub(in crate::sonari) fn duplicate(&mut self, bounds: Bounds, shown: &StartData) -> bool {
        let copies = self.page().copies(&self.selected);
        self.put_copies(&copies, bounds, shown)
    }

    /// Puts copies of `these` on the page, and chooses them.
    pub(in crate::sonari) fn put_copies(&mut self, these: &[Widget], bounds: Bounds, shown: &StartData) -> bool {
        self.change(shown, |edit| {
            let next = edit.next_id();
            let made = edit.page_mut().paste(these, next, bounds);
            if !made.is_empty() {
                edit.selected = made;
            }
        })
    }

    pub(in crate::sonari) fn align(&mut self, how: Align, bounds: Bounds, shown: &StartData) -> bool {
        let ids = self.selected.clone();
        self.change(shown, |edit| edit.page_mut().align(&ids, how, bounds))
    }

    /// The widget after the one chosen, in the order they are read (before it, `back`).
    pub(in crate::sonari) fn choose_next(&mut self, back: bool) {
        let mut order: Vec<(i32, i32, WidgetId)> = self.page().widgets.iter().map(|w| (w.place.y, w.place.x, w.id)).collect();
        order.sort_unstable();
        if order.is_empty() {
            return;
        }
        let at = self.selected.last().and_then(|id| order.iter().position(|o| o.2 == *id));
        let n = match (at, back) {
            (None, false) => 0,
            (None, true) => order.len() - 1,
            (Some(n), false) => (n + 1) % order.len(),
            (Some(n), true) => (n + order.len() - 1) % order.len(),
        };
        self.selected = vec![order[n].2];
    }

    /// Whether the page is as Sonari lays it out by itself, and the only one.
    pub(in crate::sonari) fn is_own(&self) -> bool {
        self.pages == self.own
    }

    /// The page in front as Sonari lays it out by itself again.
    pub(in crate::sonari) fn reset(&mut self, shown: &StartData) -> bool {
        self.change(shown, |edit| {
            if edit.pages.pages.len() == 1 {
                edit.pages = edit.own.clone();
                return;
            }
            let next = edit.next_id();
            let mut page = edit.own.pages[0].clone();
            for (n, widget) in page.widgets.iter_mut().enumerate() {
                widget.id = next + n as u64;
            }
            page.name.clone_from(&edit.page().name);
            *edit.page_mut() = page;
        })
    }

    /// One animation frame. Whether anything moved.
    pub(in crate::sonari) fn step(&mut self, dt: f32, motion: MotionPreference) -> bool {
        let mut moved = false;
        for glide in self.glide.values_mut() {
            for spring in &mut glide.at {
                moved |= spring.step_with_motion(dt, motion);
            }
            moved |= glide.pop.step_with_motion(dt, motion);
        }
        if let Some(carry) = &mut self.carry {
            for spring in &mut carry.pull {
                moved |= spring.step_with_motion(dt, motion);
            }
        }
        for (_, pop) in &mut self.leaving {
            moved |= pop.step_with_motion(dt, motion);
        }
        let before = self.leaving.len();
        self.leaving.retain(|(_, pop)| pop.value > 0.05);
        moved | (before != self.leaving.len())
    }
}

/// The places what is carried is drawn to: all but those carried and those right under it, which
/// will not stay there.
fn others_of(page: &StartBoard, but: &[WidgetId], there: Place) -> Vec<Place> {
    page.widgets.iter().filter(|w| !but.contains(&w.id) && (w.locked || !w.place.overlaps(there))).map(|w| w.place).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::sonari::start::layout::GAP;

    const BOUNDS: Bounds = Bounds { left: -500, right: 500, top: 24 };
    const TODAY: Date = Date::new(2026, 12, 22);

    fn note(id: WidgetId, x: i32, y: i32) -> Widget {
        Widget::new(id, WidgetKind::Note { text: String::new() }, Place::new(x, y, 164, 164))
    }

    fn edit(widgets: Vec<Widget>) -> (Edit, StartData) {
        let pages = StartPages { pages: vec![StartBoard { widgets, ..StartBoard::default() }], current: 0 };
        let edit = Edit::new(pages, StartPages { pages: vec![StartBoard::default()], current: 0 });
        (edit, StartData::default())
    }

    fn place(edit: &Edit, id: WidgetId) -> Place {
        edit.page().widget(id).expect("there").place
    }

    fn settle(edit: &mut Edit) {
        let mut frames = 0;
        while edit.moving() {
            edit.step(1.0 / 120.0, MotionPreference::Full);
            frames += 1;
            assert!(frames < 600, "never still");
        }
    }

    #[test]
    fn carried_a_widget_is_under_the_pointer_and_lands_where_it_is_drawn_to() {
        let (mut e, data) = edit(vec![note(1, -200, 24), note(2, 60, 24)]);
        e.press_widget(1, (-100.0, 80.0), false);
        assert!(!e.drag((-98.0, 80.0), BOUNDS, false, TODAY, &data), "not moved yet");
        // Near the other's left, less the gap.
        assert!(e.drag((-23.0, 82.0), BOUNDS, false, TODAY, &data));
        assert_eq!(place(&e, 1), Place::new(60 - GAP - 164, 24, 164, 164));
        let shown = e.shown(1).unwrap();
        assert!((shown[0] - -123.0).abs() < 0.1, "still under the pointer: {shown:?}");
        for _ in 0..60 {
            e.step(1.0 / 60.0, MotionPreference::Full);
        }
        assert!((e.shown(1).unwrap()[0] - -120.0).abs() < 0.2, "drawn to the line");
        assert!(e.drop_held(&data));
        settle(&mut e);
        assert_eq!(e.shown(1).unwrap(), edges(place(&e, 1)));
        assert!(e.undo(&data) && place(&e, 1).x == -200 && e.redo(&data) && place(&e, 1).x == -120);
    }

    #[test]
    fn the_others_make_room_and_come_back() {
        let (mut e, data) = edit(vec![note(1, -400, 24), note(2, 0, 24)]);
        e.press_widget(1, (-390.0, 30.0), false);
        e.drag((10.0, 30.0), BOUNDS, true, TODAY, &data);
        assert_ne!(place(&e, 2).x, 0, "made room");
        e.drag((-390.0, 330.0), BOUNDS, true, TODAY, &data);
        assert_eq!(place(&e, 2), Place::new(0, 24, 164, 164), "and came back");
        assert!(e.cancel(&data));
        assert_eq!(place(&e, 1), Place::new(-400, 24, 164, 164));
        assert!(!e.can_undo());
    }

    #[test]
    fn a_page_turned_to_while_one_is_carried_keeps_what_it_has() {
        let (mut e, data) = edit(vec![note(1, -400, 24)]);
        let other = StartBoard { widgets: vec![note(1, 0, 24), note(2, 200, 24)], ..StartBoard::default() };
        assert!(e.change(&data, |e| e.insert_page(other)));
        e.turn_to(0, &data);
        let there = e.pages.pages[1].clone();
        e.press_widget(1, (-390.0, 30.0), false);
        assert!(e.drag((10.0, 330.0), BOUNDS, true, TODAY, &data));
        e.turn_to(1, &data);
        assert!(!e.drag((50.0, 400.0), BOUNDS, true, TODAY, &data) && !e.drop_held(&data));
        assert_eq!(e.pages.pages[1], there);
        assert_eq!(e.pages.pages[0].widgets[0].place, Place::new(-400, 24, 164, 164), "and the one carried went back");
    }

    #[test]
    fn one_wider_than_a_narrow_page_can_still_be_pulled() {
        let own = Widget::new(1, WidgetKind::Monitor, Place::new(-100, 24, 200, 80));
        let (mut e, data) = edit(vec![own]);
        let narrow = Bounds { left: -100, right: 100, top: 24 };
        for sides in [Sides { left: true, ..Sides::default() }, Sides { right: true, ..Sides::default() }] {
            for to in [-300.0, 300.0] {
                e.press_sides(1, sides, (0.0, 60.0));
                e.drag((to, 60.0), narrow, false, TODAY, &data);
                e.drop_held(&data);
            }
        }
        assert!(place(&e, 1).w >= 200);
    }

    #[test]
    fn what_is_written_meanwhile_is_not_undone() {
        let (mut e, data) = edit(vec![note(1, 0, 24), note(2, 200, 24)]);
        let says = |pages: &mut StartPages| {
            if let Some(Widget { kind: WidgetKind::Note { text }, .. }) = pages.widget_mut(1) {
                *text = "leite".into();
            }
        };
        assert!(e.change(&data, |e| e.page_mut().nudge(&[1], (0, 200), BOUNDS)));
        e.press_widget(1, (10.0, 230.0), false);
        e.each(std::iter::empty(), says);
        assert!(e.drag((310.0, 430.0), BOUNDS, true, TODAY, &data) && e.drop_held(&data));
        // The page is left, and arranged again later.
        let mut e = Edit::new(e.written(), StartPages { pages: vec![StartBoard::default()], current: 0 }).with_steps(e.into_steps());
        for _ in 0..3 {
            assert!(matches!(&e.page().widget(1).unwrap().kind, WidgetKind::Note { text } if text == "leite"));
            e.undo(&data);
        }
        assert_eq!(place(&e, 1), Place::new(0, 24, 164, 164));
        assert!(!e.can_undo() && e.can_redo());
    }

    #[test]
    fn a_new_widget_is_never_taken_for_one_that_went() {
        let (mut e, data) = edit(vec![note(1, 0, 24), note(2, 200, 24)]);
        assert!(e.change(&data, |e| e.page_mut().remove(&[2])));
        assert_eq!(e.next_id(), 3);
        // And one sent to another page is still itself.
        assert!(e.change(&data, |e| e.insert_page(StartBoard::default())));
        e.turn_to(0, &data);
        e.selected = vec![1];
        assert!(e.change(&data, |e| e.send_to(1, 1000)));
        assert!(e.pages.pages[0].widgets.is_empty() && e.pages.pages[1].widget(1).is_some());
    }

    #[test]
    fn a_card_becomes_a_widget_once_it_is_carried() {
        let (mut e, data) = edit(vec![note(1, 0, 24)]);
        e.press_card(Kind::Clock, Size::S, (900.0, 100.0));
        assert!(!e.drop_held(&data), "only pressed");
        e.press_card(Kind::Clock, Size::S, (900.0, 100.0));
        assert!(e.drag((800.0, 100.0), BOUNDS, false, TODAY, &data) && e.is_bringing());
        assert!(e.drag((-300.0, 200.0), BOUNDS, true, TODAY, &data));
        assert!(e.drop_held(&data));
        assert_eq!((e.page().widgets.len(), place(&e, 2)), (2, Place::new(-382, 118, 164, 164)));
        assert_eq!(e.selected, [2]);
        assert!(e.undo(&data));
        assert_eq!(e.page().widgets.len(), 1);
        // Let go of with Escape, it was never there.
        e.press_card(Kind::Clock, Size::S, (900.0, 100.0));
        e.drag((0.0, 100.0), BOUNDS, false, TODAY, &data);
        assert!(e.cancel(&data));
        assert_eq!(e.page().widgets.len(), 1);
    }

    #[test]
    fn sides_go_no_further_than_the_widget_can() {
        let (mut e, data) = edit(vec![note(1, 0, 24)]);
        let sides = Sides { right: true, bottom: true, ..Sides::default() };
        e.press_sides(1, sides, (164.0, 188.0));
        e.drag((-900.0, -900.0), BOUNDS, true, TODAY, &data);
        e.drop_held(&data);
        let least = Kind::Note.least();
        assert_eq!(place(&e, 1), Place::new(0, 24, least.0, least.1));
        e.press_sides(1, sides, (120.0, 114.0));
        e.drag((9000.0, 200.0), BOUNDS, false, TODAY, &data);
        e.drop_held(&data);
        assert_eq!(place(&e, 1).right(), 500, "no further than the page");
    }

    #[test]
    fn a_rectangle_chooses_what_it_touches() {
        let (mut e, data) = edit(vec![note(1, -400, 24), note(2, 0, 24), note(3, 200, 400)]);
        e.selected = vec![3];
        e.press_page((-450.0, 10.0), true);
        e.drag((10.0, 60.0), BOUNDS, false, TODAY, &data);
        assert_eq!(e.selected, [3, 1, 2]);
        e.drag((-300.0, 60.0), BOUNDS, false, TODAY, &data);
        assert_eq!(e.selected, [3, 1]);
        assert!(!e.drop_held(&data), "nothing to undo");
        e.press_page((0.0, 900.0), false);
        assert!(e.selected.is_empty());
        e.cancel(&data);
        e.choose_next(false);
        e.choose_next(false);
        assert_eq!(e.selected, [2]);
        e.choose_next(true);
        assert_eq!(e.selected, [1]);
    }

    #[test]
    fn pressed_again_one_of_several_is_chosen_alone_unless_it_is_moved() {
        let (mut e, data) = edit(vec![note(1, -400, 24), note(2, 0, 24)]);
        e.press_widget(1, (0.0, 0.0), false);
        e.drop_held(&data);
        e.press_widget(2, (0.0, 0.0), true);
        e.drop_held(&data);
        assert_eq!(e.selected, [1, 2]);
        e.press_widget(1, (0.0, 0.0), false);
        e.drag((0.0, 100.0), BOUNDS, true, TODAY, &data);
        e.drop_held(&data);
        assert_eq!((e.selected.len(), place(&e, 1).y, place(&e, 2).y), (2, 124, 124), "both carried");
        e.press_widget(1, (0.0, 0.0), false);
        e.drop_held(&data);
        assert_eq!(e.selected, [1]);
    }

    #[test]
    fn a_locked_widget_stays() {
        let (mut e, data) = edit(vec![note(1, 0, 24)]);
        e.page_mut().widgets[0].locked = true;
        e.press_widget(1, (10.0, 30.0), false);
        assert!(!e.drag((200.0, 300.0), BOUNDS, false, TODAY, &data));
        assert!(!e.drop_held(&data));
        assert_eq!(place(&e, 1), Place::new(0, 24, 164, 164));
        e.press_sides(1, Sides { right: true, ..Sides::default() }, (164.0, 60.0));
        assert!(!e.is_holding());
    }

    #[test]
    fn the_page_as_it_was_is_written_as_none() {
        let own = StartPages { pages: vec![StartBoard { widgets: vec![note(1, 0, 24)], ..StartBoard::default() }], current: 0 };
        let data = StartData::default();
        let mut e = Edit::new(StartPages::default(), own.clone());
        assert_eq!(e.written(), StartPages::default());
        assert!(e.change(&data, |e| e.page_mut().nudge(&[1], (40, 0), BOUNDS)));
        assert_eq!(e.written().pages.len(), 1);
        assert!(e.reset(&data));
        assert_eq!(e.written(), StartPages::default());
        e.undo(&data);
        assert_eq!(place(&e, 1).x, 40);
    }

    #[test]
    fn one_that_goes_shrinks_away_and_one_that_comes_grows() {
        let (mut e, mut data) = edit(vec![note(1, 0, 24)]);
        data.items = vec![super::super::tests::item(1, Kind::Note, super::super::View::Plain)];
        assert!(e.change(&data, |e| {
            e.page_mut().remove(&[1]);
            e.page_mut().add(2, Kind::Clock, Size::S, 0, BOUNDS, TODAY);
        }));
        let mut now = data.clone();
        now.items.push(super::super::tests::item(2, Kind::Clock, super::super::View::Plain));
        e.arrange(&mut now);
        assert_eq!(now.items.len(), 2);
        assert!(now.items.iter().all(|i| i.lifted));
        settle(&mut e);
        now = data.clone();
        now.items[0].id = 2;
        e.arrange(&mut now);
        assert!(now.items.len() == 1 && now.items[0].pop == 1.0 && !now.items[0].lifted);
    }
}
