//! Moving widgets about: they are drawn to each other's edges, to the page's and to its grid, and
//! those in the way make room. Nothing here knows what a widget is, only where.

use super::{Place, WidgetId};

/// How near something draws an edge to itself, in DIPs.
pub const NEAR: i32 = 8;
/// The room kept between two widgets that are put side by side.
pub const GAP: i32 = 16;

/// The part of the page widgets go in: from `left` to `right` of its middle, and down from `top`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub left: i32,
    pub right: i32,
    pub top: i32,
}

impl Bounds {
    /// That of a page `width` DIPs across with `margin` left at its edges.
    pub fn of(width: i32, margin: i32) -> Self {
        let half = (width / 2 - margin).max(60);
        Self { left: -half, right: half, top: margin }
    }

    pub const fn width(self) -> i32 {
        self.right - self.left
    }

    /// `place` brought inside, as far as it fits.
    pub fn hold(self, place: Place) -> Place {
        let x = place.x.min(self.right - place.w).max(self.left);
        Place { x, y: place.y.max(self.top), ..place }
    }
}

/// A line that shows what an edge is in line with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Guide {
    /// Down at `x`, from `from` to `to`.
    Down { x: i32, from: i32, to: i32 },
    /// Across at `y`.
    Across { y: i32, from: i32, to: i32 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapped {
    pub place: Place,
    pub guides: Vec<Guide>,
}

/// The sides a widget is held by when it is made larger or smaller.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sides {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

/// One direction of a place: from where to where.
#[derive(Clone, Copy)]
struct Span {
    from: i32,
    to: i32,
}

impl Span {
    const fn across(p: Place) -> Self {
        Self { from: p.x, to: p.right() }
    }

    const fn down(p: Place) -> Self {
        Self { from: p.y, to: p.bottom() }
    }
}

/// `value` on the grid.
fn on_grid(value: i32, step: i32) -> i32 {
    if step <= 1 { value } else { (value + step / 2).div_euclid(step) * step }
}

/// How far to move `own` so that it is in line with something: the least there is within [`NEAR`].
fn pull(own: Span, others: &[Span], page: Option<Span>) -> Option<i32> {
    let mut best: Option<i32> = None;
    let mut offer = |by: i32| {
        if by.abs() <= NEAR && best.is_none_or(|b| by.abs() < b.abs()) {
            best = Some(by);
        }
    };
    if let Some(page) = page {
        offer(page.from - own.from);
        offer(page.to - own.to);
        // The middle, in half DIPs so that an odd width has one.
        offer((page.from + page.to - own.from - own.to).div_euclid(2));
    }
    for other in others {
        offer(other.from - own.from);
        offer(other.to - own.to);
        offer(other.to + GAP - own.from);
        offer(other.from - GAP - own.to);
        offer((other.from + other.to - own.from - own.to).div_euclid(2));
    }
    best
}

/// `place`, being carried, drawn to what is near; `step` is the page's grid, and with `free` it goes
/// exactly where it is taken.
pub fn snap_move(place: Place, others: &[Place], bounds: Bounds, step: i32, free: bool) -> Snapped {
    if free {
        return Snapped { place: bounds.hold(place), guides: Vec::new() };
    }
    let across: Vec<Span> = others.iter().map(|&o| Span::across(o)).collect();
    let down: Vec<Span> = others.iter().map(|&o| Span::down(o)).collect();
    let page = Span { from: bounds.left, to: bounds.right };
    let dx = pull(Span::across(place), &across, Some(page)).unwrap_or_else(|| on_grid(place.x, step) - place.x);
    // The page has a top and no foot.
    let to_top = bounds.top - place.y;
    let near_top = to_top.abs() <= NEAR;
    let dy = pull(Span::down(place), &down, None)
        .filter(|by| !near_top || by.abs() < to_top.abs())
        .unwrap_or_else(|| if near_top { to_top } else { on_grid(place.y, step) - place.y });
    let place = bounds.hold(place.moved(dx, dy));
    Snapped { place, guides: guides(place, others, bounds, [true; 4]) }
}

/// What a widget is made larger or smaller by.
#[derive(Clone, Copy, Debug)]
pub struct Resize {
    pub sides: Sides,
    pub least: (i32, i32),
    pub most: (i32, i32),
}

/// `place` with the sides held at where the pointer has them, drawn to what is near and within the
/// sizes it can have.
pub fn snap_resize(place: Place, by: Resize, others: &[Place], bounds: Bounds, step: i32, free: bool) -> Snapped {
    let Resize { sides, least, most } = by;
    // On a page narrower than its least, it is as wide as the page.
    let least = (least.0.min(most.0), least.1.min(most.1));
    let edge = |value: i32, lines: &mut dyn Iterator<Item = i32>| {
        if free {
            return value;
        }
        lines.filter(|line| (line - value).abs() <= NEAR).min_by_key(|line| (line - value).abs()).unwrap_or_else(|| on_grid(value, step))
    };
    let (mut left, mut right, mut top, mut bottom) = (place.x, place.right(), place.y, place.bottom());
    if sides.left {
        left = edge(left, &mut others.iter().flat_map(|o| [o.x, o.right() + GAP, right - o.w]).chain([bounds.left]));
        left = left.max(bounds.left).clamp(right - most.0, right - least.0);
    } else if sides.right {
        right = edge(right, &mut others.iter().flat_map(|o| [o.right(), o.x - GAP, left + o.w]).chain([bounds.right]));
        right = right.min(bounds.right).clamp(left + least.0, left + most.0);
    }
    if sides.top {
        top = edge(top, &mut others.iter().flat_map(|o| [o.y, o.bottom() + GAP, bottom - o.h]).chain([bounds.top]));
        top = top.max(bounds.top).clamp(bottom - most.1, bottom - least.1);
    } else if sides.bottom {
        bottom = edge(bottom, &mut others.iter().flat_map(|o| [o.bottom(), o.y - GAP, top + o.h]));
        bottom = bottom.clamp(top + least.1, top + most.1);
    }
    let place = Place::new(left, top, right - left, bottom - top);
    let guides = if free { Vec::new() } else { guides(place, others, bounds, [sides.left, sides.right, sides.top, sides.bottom]) };
    Snapped { place, guides }
}

/// Adds `guide`, or makes the one on the same line longer.
fn add_guide(found: &mut Vec<Guide>, guide: Guide) {
    for had in found.iter_mut() {
        match (had, guide) {
            (Guide::Down { x, from, to }, Guide::Down { x: other, from: f, to: t }) if *x == other => {
                (*from, *to) = ((*from).min(f), (*to).max(t));
                return;
            }
            (Guide::Across { y, from, to }, Guide::Across { y: other, from: f, to: t }) if *y == other => {
                (*from, *to) = ((*from).min(f), (*to).max(t));
                return;
            }
            _ => {}
        }
    }
    found.push(guide);
}

/// The lines that `place` shares with `others` and the page, for the sides asked (left, right, top,
/// bottom); with all four, its middles too.
fn guides(place: Place, others: &[Place], bounds: Bounds, sides: [bool; 4]) -> Vec<Guide> {
    let mut found: Vec<Guide> = Vec::new();
    let whole = sides == [true; 4];
    let (cx, cy) = (place.x * 2 + place.w, place.y * 2 + place.h);
    for other in others {
        let (from, to) = (place.y.min(other.y), place.bottom().max(other.bottom()));
        for (on, mine) in [(sides[0], place.x), (sides[1], place.right())] {
            if on && (mine == other.x || mine == other.right()) {
                add_guide(&mut found, Guide::Down { x: mine, from, to });
            }
        }
        if whole && (cx - (other.x * 2 + other.w)).abs() <= 1 {
            add_guide(&mut found, Guide::Down { x: cx.div_euclid(2), from, to });
        }
        let (from, to) = (place.x.min(other.x), place.right().max(other.right()));
        for (on, mine) in [(sides[2], place.y), (sides[3], place.bottom())] {
            if on && (mine == other.y || mine == other.bottom()) {
                add_guide(&mut found, Guide::Across { y: mine, from, to });
            }
        }
        if whole && (cy - (other.y * 2 + other.h)).abs() <= 1 {
            add_guide(&mut found, Guide::Across { y: cy.div_euclid(2), from, to });
        }
    }
    for (on, mine, edge) in [(sides[0], place.x, bounds.left), (sides[1], place.right(), bounds.right)] {
        if on && mine == edge {
            add_guide(&mut found, Guide::Down { x: edge, from: place.y, to: place.bottom() });
        }
    }
    if whole && cx.abs() <= 1 {
        add_guide(&mut found, Guide::Down { x: 0, from: bounds.top, to: place.bottom() });
    }
    found
}

/// A widget that may have to make room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    pub id: WidgetId,
    pub place: Place,
    pub locked: bool,
}

/// How far `b` is from `a`, corner to corner.
fn apart(a: Place, b: Place) -> f64 {
    f64::from(a.x - b.x).hypot(f64::from(a.y - b.y))
}

/// The free place nearest to where `place` was, with [`GAP`] to all that is `taken`.
fn nearest_free(place: Place, taken: &[Place], bounds: Bounds) -> Place {
    let place = bounds.hold(place);
    // The nearest first: what is further than the best there is need not be looked at.
    let near = |mut all: Vec<i32>, to: i32| {
        all.sort_unstable_by_key(|v| ((v - to).abs(), *v));
        all.dedup();
        all
    };
    let xs = near(std::iter::once(place.x).chain(taken.iter().flat_map(|t| [t.right() + GAP, t.x - GAP - place.w])).collect(), place.x);
    let ys = near(std::iter::once(place.y).chain(taken.iter().flat_map(|t| [t.bottom() + GAP, t.y - GAP - place.h])).collect(), place.y);
    let mut best: Option<(f64, Place)> = None;
    let further = |best: &Option<(f64, Place)>, by: i32| best.is_some_and(|(d, _)| f64::from(by.abs()) > d + 0.01);
    for x in xs {
        if further(&best, x - place.x) {
            break;
        }
        for &y in &ys {
            if further(&best, y - place.y) {
                break;
            }
            let there = Place { x, y, ..place };
            if bounds.hold(there) != there {
                continue;
            }
            let far = apart(place, there);
            // Of two as near, the higher, then the one more to the left.
            let better = best.is_none_or(|(d, b)| far < d - 0.01 || (far < d + 0.01 && (there.y, there.x) < (b.y, b.x)));
            if better && !taken.iter().any(|t| t.grown(GAP).overlaps(there)) {
                best = Some((far, there));
            }
        }
    }
    best.map_or_else(|| Place { y: taken.iter().map(|t| t.bottom() + GAP).max().unwrap_or(place.y), ..place }, |(_, p)| p)
}

/// Down until it is over none of `taken`.
fn pushed_down(mut place: Place, taken: &[Place]) -> Place {
    while let Some(foot) = taken.iter().filter(|t| t.overlaps(place)).map(|t| t.bottom()).max() {
        place.y = foot + GAP;
    }
    place
}

/// Where the others go when `held` are put where they are: those under them move the shortest way
/// there is, by going to the nearest free place or by pushing what is below down, whichever moves
/// things less. Locked ones stay, and so do the held; only those that move are told.
pub fn make_room(held: &[Place], others: &[Piece], bounds: Bounds) -> Vec<(WidgetId, Place)> {
    let fixed: Vec<Place> = held.iter().copied().chain(others.iter().filter(|p| p.locked).map(|p| p.place)).collect();
    let mut free: Vec<Piece> = others.iter().filter(|p| !p.locked).copied().collect();
    // In reading order, whichever order they were listed in.
    free.sort_by_key(|p| (p.place.y, p.place.x, p.id));
    let hit = |p: &Piece| fixed.iter().any(|f| f.overlaps(p.place));
    if !free.iter().any(hit) {
        return Vec::new();
    }
    let cost = |moved: &[(WidgetId, Place)]| -> f64 {
        moved.iter().map(|(id, place)| free.iter().find(|p| p.id == *id).map_or(0.0, |p| apart(p.place, *place))).sum()
    };
    let jumped = {
        let mut taken: Vec<Place> = fixed.iter().copied().chain(free.iter().filter(|p| !hit(p)).map(|p| p.place)).collect();
        let mut moved = Vec::new();
        for piece in free.iter().filter(|p| hit(p)) {
            let place = nearest_free(piece.place, &taken, bounds);
            taken.push(place);
            moved.push((piece.id, place));
        }
        moved
    };
    let pushed = {
        let mut taken = fixed.clone();
        let mut moved = Vec::new();
        for piece in &free {
            let place = pushed_down(piece.place, &taken);
            taken.push(place);
            if place != piece.place {
                moved.push((piece.id, place));
            }
        }
        moved
    };
    if cost(&pushed) < cost(&jumped) { pushed } else { jumped }
}

/// Where widgets are shown on a page: each inside it, and pushed down where they would then be one
/// over another. On a page they fit on, just where they are.
pub fn fit(places: &[Place], bounds: Bounds) -> Vec<Place> {
    let mut order: Vec<usize> = (0..places.len()).collect();
    order.sort_by_key(|&n| (places[n].y, places[n].x, n));
    let mut shown = places.to_vec();
    let mut taken: Vec<Place> = Vec::with_capacity(places.len());
    for n in order {
        let mut place = places[n];
        place.w = place.w.min(bounds.width());
        // Its top stays: a page with less of a margin than another may have it higher.
        place.x = place.x.min(bounds.right - place.w).max(bounds.left);
        let place = pushed_down(place, &taken);
        taken.push(place);
        shown[n] = place;
    }
    shown
}

/// The first place free for something of `size`: as high as there is, then as near the middle.
pub fn free_place(size: (i32, i32), taken: &[Place], bounds: Bounds) -> Place {
    let (w, h) = (size.0.min(bounds.width()), size.1);
    let xs: Vec<i32> = [-w / 2, bounds.left, bounds.right - w].into_iter().chain(taken.iter().flat_map(|t| [t.right() + GAP, t.x - GAP - w, t.x])).collect();
    let ys = std::iter::once(bounds.top).chain(taken.iter().flat_map(|t| [t.bottom() + GAP, t.y]));
    ys.flat_map(|y| xs.iter().map(move |&x| Place::new(x, y, w, h)))
        .filter(|&p| bounds.hold(p) == p && !taken.iter().any(|t| t.grown(GAP - 1).overlaps(p)))
        .min_by_key(|p| (p.y, (p.x * 2 + p.w).abs(), p.x))
        .unwrap_or_else(|| Place::new(-w / 2, taken.iter().map(|t| t.bottom() + GAP).max().unwrap_or(bounds.top), w, h))
}

/// The ways several widgets are put in line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Middle,
    Right,
    Top,
    Center,
    Bottom,
}

/// `places` in line; those that then lie one over another are spread along the line.
pub fn align(places: &[Place], how: Align) -> Vec<Place> {
    let Some(all) = places.iter().copied().reduce(Place::around) else {
        return Vec::new();
    };
    let mut out: Vec<Place> = places
        .iter()
        .map(|&p| match how {
            Align::Left => Place { x: all.x, ..p },
            Align::Middle => Place { x: all.x + (all.w - p.w) / 2, ..p },
            Align::Right => Place { x: all.right() - p.w, ..p },
            Align::Top => Place { y: all.y, ..p },
            Align::Center => Place { y: all.y + (all.h - p.h) / 2, ..p },
            Align::Bottom => Place { y: all.bottom() - p.h, ..p },
        })
        .collect();
    let down = matches!(how, Align::Left | Align::Middle | Align::Right);
    let mut order: Vec<usize> = (0..out.len()).collect();
    order.sort_by_key(|&n| if down { (places[n].y, places[n].x, n) } else { (places[n].x, places[n].y, n) });
    let mut after: Option<i32> = None;
    for n in order {
        let p = &mut out[n];
        if down {
            p.y = after.map_or(p.y, |a| p.y.max(a));
            after = Some(p.bottom() + GAP);
        } else {
            p.x = after.map_or(p.x, |a| p.x.max(a));
            after = Some(p.right() + GAP);
        }
    }
    out
}

/// `places` with the same room between each and the next, the first and the last staying.
pub fn distribute(places: &[Place], across: bool) -> Vec<Place> {
    let mut out = places.to_vec();
    if places.len() < 3 {
        return out;
    }
    let from = |p: &Place| if across { p.x } else { p.y };
    let size = |p: &Place| if across { p.w } else { p.h };
    let mut order: Vec<usize> = (0..places.len()).collect();
    order.sort_by_key(|&n| (from(&places[n]) * 2 + size(&places[n]), n));
    let start = from(&places[order[0]]);
    let last = &places[order[order.len() - 1]];
    let sizes: i32 = places.iter().map(size).sum();
    let gaps = order.len() as i32 - 1;
    // Too close for a gap, they take the room they need.
    let room = (from(last) + size(last) - start - sizes).max(GAP * gaps);
    let mut used = 0;
    for (n, &at) in order.iter().enumerate() {
        let value = start + used + room * n as i32 / gaps;
        if across {
            out[at].x = value;
        } else {
            out[at].y = value;
        }
        used += size(&places[at]);
    }
    out
}

/// All of `places` in rows, in the order they are read, each row in the page's middle.
pub fn tidy(places: &[Place], bounds: Bounds) -> Vec<Place> {
    let mut order: Vec<usize> = (0..places.len()).collect();
    // What starts within half of a widget's height is in the same row.
    order.sort_by_key(|&n| (places[n].y, places[n].x, n));
    let mut rows: Vec<Vec<usize>> = Vec::new();
    for n in order {
        let joins = rows.last().is_some_and(|row| {
            let first = places[row[0]];
            let wide: i32 = row.iter().map(|&m| places[m].w + GAP).sum::<i32>() + places[n].w;
            places[n].y < first.y + first.h / 2 && wide <= bounds.width()
        });
        match rows.last_mut() {
            Some(row) if joins => row.push(n),
            _ => rows.push(vec![n]),
        }
    }
    let mut out = places.to_vec();
    let mut y = bounds.top;
    for mut row in rows {
        row.sort_by_key(|&n| (places[n].x, n));
        let wide: i32 = row.iter().map(|&n| places[n].w).sum::<i32>() + GAP * (row.len() as i32 - 1);
        let mut x = -wide / 2;
        for &n in &row {
            (out[n].x, out[n].y) = (x, y);
            x += places[n].w + GAP;
        }
        y += row.iter().map(|&n| places[n].h).max().unwrap_or(0) + GAP;
    }
    out
}

/// What was done, to undo it and do it again: a step for each finished change.
#[derive(Clone, Debug)]
pub struct Steps<T> {
    past: Vec<T>,
    future: Vec<T>,
}

impl<T> Default for Steps<T> {
    fn default() -> Self {
        Self { past: Vec::new(), future: Vec::new() }
    }
}

/// How many steps are kept.
const MOST_STEPS: usize = 100;

impl<T: PartialEq> Steps<T> {
    /// `before` gave way to `now`.
    pub fn done(&mut self, before: T, now: &T) {
        if before == *now {
            return;
        }
        if self.past.len() == MOST_STEPS {
            self.past.remove(0);
        }
        self.past.push(before);
        self.future.clear();
    }

    /// What there was before `now`; `now` itself when there is nothing to undo.
    pub fn undo(&mut self, now: T) -> Result<T, T> {
        match self.past.pop() {
            Some(before) => {
                self.future.push(now);
                Ok(before)
            }
            None => Err(now),
        }
    }

    /// What there was after `now`, before that was undone.
    pub fn redo(&mut self, now: T) -> Result<T, T> {
        match self.future.pop() {
            Some(after) => {
                self.past.push(now);
                Ok(after)
            }
            None => Err(now),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.past.iter().chain(&self.future)
    }

    /// Has `change` done to all that is kept: what is no step of its own is not undone by one.
    pub fn each(&mut self, change: impl FnMut(&mut T)) {
        self.past.iter_mut().chain(&mut self.future).for_each(change);
    }

    pub fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: Bounds = Bounds { left: -600, right: 600, top: 24 };

    fn piece(id: u64, x: i32, y: i32, w: i32, h: i32) -> Piece {
        Piece { id, place: Place::new(x, y, w, h), locked: false }
    }

    /// Where all are once some have moved.
    fn after(others: &[Piece], moved: &[(WidgetId, Place)]) -> Vec<Place> {
        others.iter().map(|p| moved.iter().find(|m| m.0 == p.id).map_or(p.place, |m| m.1)).collect()
    }

    fn assert_apart(places: &[Place]) {
        for (n, a) in places.iter().enumerate() {
            for b in &places[n + 1..] {
                assert!(!a.overlaps(*b), "{a:?} over {b:?}");
            }
        }
    }

    /// Numbers that are not in any order, the same each time.
    fn numbers(seed: u64) -> impl FnMut(i32) -> i32 {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        move |most| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % most as u64) as i32
        }
    }

    /// A page of widgets with none over another.
    fn page_of(seed: u64) -> Vec<Piece> {
        let mut next = numbers(seed);
        let mut pieces: Vec<Piece> = Vec::new();
        for id in 1..=14 {
            let place = PAGE.hold(Place::new(next(1000) - 600, 24 + next(900), 100 + next(220), 80 + next(200)));
            if !pieces.iter().any(|p| p.place.overlaps(place)) {
                pieces.push(Piece { id, place, locked: next(5) == 0 });
            }
        }
        pieces
    }

    #[test]
    fn an_edge_near_another_goes_to_it_and_says_so() {
        let other = Place::new(0, 100, 200, 100);
        let snapped = snap_move(Place::new(5, 300, 150, 80), &[other], PAGE, 8, false);
        assert_eq!(snapped.place, Place::new(0, 304, 150, 80));
        assert!(snapped.guides.contains(&Guide::Down { x: 0, from: 100, to: 384 }));
        // Beside it, a gap is left.
        let beside = snap_move(Place::new(212, 103, 150, 80), &[other], PAGE, 8, false);
        assert_eq!((beside.place.x, beside.place.y), (200 + GAP, 100));
    }

    #[test]
    fn far_from_all_it_goes_to_the_grid_and_free_it_stays() {
        let place = Place::new(-303, 407, 150, 80);
        assert_eq!(snap_move(place, &[], PAGE, 16, false).place, Place::new(-304, 400, 150, 80));
        assert_eq!(snap_move(place, &[], PAGE, 16, true), Snapped { place, guides: Vec::new() });
    }

    #[test]
    fn it_goes_to_the_pages_middle_and_margins() {
        let middle = snap_move(Place::new(-71, 300, 150, 80), &[], PAGE, 8, false);
        assert_eq!(middle.place.x, -75);
        assert!(middle.guides.iter().any(|g| matches!(g, Guide::Down { x: 0, .. })));
        assert_eq!(snap_move(Place::new(444, 20, 150, 80), &[], PAGE, 8, false).place, Place::new(450, 24, 150, 80));
        // And never past them.
        assert_eq!(snap_move(Place::new(900, -90, 150, 80), &[], PAGE, 8, true).place, Place::new(450, 24, 150, 80));
    }

    #[test]
    fn made_larger_it_goes_to_edges_and_stays_within_its_sizes() {
        let resize = |sides| Resize { sides, least: (80, 80), most: (400, 400) };
        let corner = Sides { right: true, bottom: true, ..Sides::default() };
        let other = Place::new(0, 400, 240, 90);
        let wide = snap_resize(Place::new(0, 104, 235, 155), resize(corner), &[other], PAGE, 8, false);
        assert_eq!(wide.place, Place::new(0, 104, 240, 152), "one edge to the other's, the other to the grid");
        assert!(wide.guides.contains(&Guide::Down { x: 240, from: 104, to: 490 }));
        let left = Sides { left: true, ..Sides::default() };
        let small = snap_resize(Place::new(90, 100, 10, 100), resize(left), &[], PAGE, 1, true);
        assert_eq!(small.place, Place::new(20, 100, 80, 100), "the other side stays");
        let large = snap_resize(Place::new(0, 100, 5000, 100), resize(corner), &[], PAGE, 1, true);
        assert_eq!(large.place.w, 400);
    }

    #[test]
    fn nothing_is_left_over_another_and_locked_ones_stay() {
        for seed in 1..400 {
            let pieces = page_of(seed);
            let mut next = numbers(seed + 7000);
            let held = PAGE.hold(Place::new(next(1100) - 600, 24 + next(700), 120 + next(500), 90 + next(300)));
            // One is not put down over a locked one.
            if pieces.iter().any(|p| p.locked && p.place.overlaps(held)) {
                continue;
            }
            let moved = make_room(&[held], &pieces, PAGE);
            assert!(moved.iter().all(|(id, _)| pieces.iter().any(|p| p.id == *id && !p.locked)), "seed {seed}");
            let mut all = after(&pieces, &moved);
            assert!(all.iter().all(|p| PAGE.hold(*p) == *p), "seed {seed}: all inside");
            all.push(held);
            assert_apart(&all);
        }
    }

    #[test]
    fn the_order_they_are_listed_in_changes_nothing() {
        for seed in 1..100 {
            let mut pieces = page_of(seed);
            let held = Place::new(-120, 200, 400, 260);
            let mut one = make_room(&[held], &pieces, PAGE);
            pieces.reverse();
            let mut two = make_room(&[held], &pieces, PAGE);
            one.sort_by_key(|m| m.0);
            two.sort_by_key(|m| m.0);
            assert_eq!(one, two, "seed {seed}");
        }
    }

    #[test]
    fn one_put_over_another_changes_places_with_it() {
        // A column of two; the first is taken to where the second is.
        let second = piece(2, -100, 240, 200, 100);
        let held = Place::new(-100, 240, 200, 100);
        assert_eq!(make_room(&[held], &[second], PAGE), [(2, Place::new(-100, 240 - 100 - GAP, 200, 100))]);
    }

    #[test]
    fn made_taller_it_pushes_down_what_is_below() {
        let below = [piece(2, -380, 240, 760, 160), piece(3, -380, 416, 760, 160)];
        let held = Place::new(-380, 24, 760, 260);
        let moved = make_room(&[held], &below, PAGE);
        assert_eq!(moved, [(2, Place::new(-380, 300, 760, 160)), (3, Place::new(-380, 476, 760, 160))]);
    }

    #[test]
    fn what_is_not_in_the_way_stays() {
        let others = [piece(2, 200, 24, 100, 100), piece(3, 200, 140, 100, 100)];
        assert!(make_room(&[Place::new(0, 24, 200, 100)], &others, PAGE).is_empty(), "side by side is not over");
    }

    #[test]
    fn a_narrow_page_shows_them_all_and_a_wide_one_where_they_are() {
        for seed in 1..200 {
            let places: Vec<Place> = page_of(seed).iter().map(|p| p.place).collect();
            assert_eq!(fit(&places, PAGE), places, "seed {seed}");
            for width in [1000, 700, 420, 260] {
                let bounds = Bounds::of(width, 24);
                let shown = fit(&places, bounds);
                assert_apart(&shown);
                assert!(shown.iter().all(|p| p.x >= bounds.left && p.right() <= bounds.right), "seed {seed} at {width}");
            }
        }
    }

    #[test]
    fn a_new_one_goes_to_the_first_room_there_is() {
        assert_eq!(free_place((164, 164), &[], PAGE), Place::new(-82, 24, 164, 164));
        let taken = [Place::new(-82, 24, 164, 164)];
        let next = free_place((164, 164), &taken, PAGE);
        assert_eq!((next.y, next.x), (24, -82 - GAP - 164));
        let full = [Place::new(PAGE.left, 24, PAGE.width(), 300)];
        assert_eq!(free_place((164, 164), &full, PAGE), Place::new(-82, 324 + GAP, 164, 164));
    }

    #[test]
    fn put_in_line_they_are_not_left_one_over_another() {
        let places = [Place::new(0, 0, 100, 50), Place::new(150, 10, 60, 50), Place::new(300, 200, 80, 50)];
        for how in [Align::Left, Align::Middle, Align::Right, Align::Top, Align::Center, Align::Bottom] {
            assert_apart(&align(&places, how));
        }
        let left = align(&places, Align::Left);
        assert!(left.iter().all(|p| p.x == 0) && left[2] == Place::new(0, 200, 80, 50));
        assert!(align(&places, Align::Right).iter().all(|p| p.right() == 380));
    }

    #[test]
    fn spread_they_have_the_same_room_between_them() {
        let places = [Place::new(0, 0, 100, 50), Place::new(320, 0, 60, 50), Place::new(120, 0, 80, 50)];
        let out = distribute(&places, true);
        assert_eq!((out[0], out[1]), (places[0], places[1]));
        assert_eq!(out[2].x - out[0].right(), out[1].x - out[2].right());
        assert_apart(&distribute(&[Place::new(0, 0, 50, 50), Place::new(10, 0, 50, 50), Place::new(20, 0, 50, 50)], true));
    }

    #[test]
    fn tidied_they_are_in_rows_within_the_page() {
        for seed in 1..200 {
            let places: Vec<Place> = page_of(seed).iter().map(|p| p.place).collect();
            let out = tidy(&places, PAGE);
            assert_apart(&out);
            assert!(out.iter().all(|p| PAGE.hold(*p) == *p), "seed {seed}");
        }
    }

    #[test]
    fn each_change_is_undone_and_done_again() {
        let mut steps = Steps::default();
        steps.done(1, &1);
        assert!(!steps.can_undo(), "nothing changed");
        steps.done(1, &2);
        steps.done(2, &3);
        assert_eq!(steps.undo(3), Ok(2));
        assert_eq!(steps.undo(2), Ok(1));
        assert_eq!(steps.undo(1), Err(1));
        assert_eq!(steps.redo(1), Ok(2));
        steps.done(2, &9);
        assert!(!steps.can_redo());
        for n in 0..300 {
            steps.done(n, &(n + 1));
        }
        assert_eq!(steps.past.len(), MOST_STEPS);
    }
}
