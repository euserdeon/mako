//! What is done to a page while it is being arranged: widgets put on it, moved, made another size,
//! put in line, copied and taken away, the others making room. Each of these leaves a page with
//! no widget over another.

use super::layout::{Align, Bounds, Piece, align, distribute, free_place, make_room, tidy};
use super::{Kind, MOST_PAGES, MOST_WIDGETS, Place, Size, StartBoard, StartPages, Widget, WidgetId, WidgetKind};
use crate::calendar::date::Date;
use std::collections::HashMap;

impl Kind {
    /// Which of its ready-made sizes `(w, h)` is.
    pub fn size_of(self, (w, h): (i32, i32)) -> Option<Size> {
        Size::ALL.into_iter().find(|&size| self.size(size) == (w, h))
    }
}

/// `place` no smaller and no larger than a widget of `kind` can be.
pub fn sized(kind: Kind, place: Place) -> Place {
    let ((lw, lh), (mw, mh)) = (kind.least(), kind.most());
    Place { w: place.w.clamp(lw, mw), h: place.h.clamp(lh, mh), ..place }
}

impl StartPages {
    /// Takes in what another window made of `base`, from which these pages come too: `theirs`. All
    /// of it, when nothing was changed here. If not these stay as they are, with what each widget
    /// says (a note's words, a list's lines) taken from there where it changed only there, and
    /// with the widgets and the pages that were put there.
    pub fn take_in(&mut self, base: &Self, theirs: &Self) {
        if self.pages == base.pages {
            // The page in front stays: which one it is, is each window's own.
            self.pages.clone_from(&theirs.pages);
            self.current = self.current.min(self.pages.len().saturating_sub(1));
            return;
        }
        let all = |pages: &Self| -> HashMap<WidgetId, WidgetKind> { pages.pages.iter().flat_map(|p| &p.widgets).map(|w| (w.id, w.kind.clone())).collect() };
        let (was, now) = (all(base), all(theirs));
        for widget in self.pages.iter_mut().flat_map(|p| &mut p.widgets) {
            if let (Some(was), Some(now)) = (was.get(&widget.id), now.get(&widget.id))
                && widget.kind == *was
            {
                widget.kind.clone_from(now);
            }
        }
        let here = all(self);
        // One of the same number and kind is the same: both windows began from the page as Sonari
        // lays it out.
        let new = |w: &Widget| !was.contains_key(&w.id) && here.get(&w.id).is_none_or(|kind| kind.kind() != w.kind.kind());
        let mut next = self.next_id().max(theirs.next_id());
        for (n, page) in theirs.pages.iter().enumerate() {
            let mut came: Vec<Widget> = page.widgets.iter().filter(|w| new(w)).cloned().collect();
            for widget in came.iter_mut().filter(|w| here.contains_key(&w.id)) {
                widget.id = next;
                next += 1;
            }
            if n >= base.pages.len().max(1) {
                if self.pages.len() < MOST_PAGES {
                    self.pages.push(StartBoard { widgets: came, ..page.clone() });
                }
            } else if let Some(mine) = self.pages.get_mut(n) {
                came.into_iter().for_each(|widget| mine.take(widget));
            }
        }
    }
}

impl StartBoard {
    /// Puts `widget` at its place, or as near it as there is room.
    fn take(&mut self, widget: Widget) {
        if !self.takes(widget.kind.kind()) {
            return;
        }
        let taken: Vec<Place> = self.widgets.iter().map(|w| w.place).collect();
        let all = taken.iter().copied().fold(widget.place, Place::around);
        let bounds = Bounds { left: all.x, right: all.right(), top: i32::from(self.margin) };
        let piece = Piece { id: widget.id, place: widget.place, locked: false };
        let place = make_room(&taken, &[piece], bounds).first().map_or(widget.place, |m| m.1);
        self.widgets.push(Widget { place, ..widget });
    }

    fn places_but(&self, ids: &[WidgetId]) -> Vec<Piece> {
        self.widgets.iter().filter(|w| !ids.contains(&w.id)).map(|w| Piece { id: w.id, place: w.place, locked: w.locked }).collect()
    }

    fn put(&mut self, moved: &[(WidgetId, Place)]) {
        for &(id, place) in moved {
            if let Some(widget) = self.widget_mut(id) {
                widget.place = place;
            }
        }
    }

    /// Puts each of `held` where it is told, off the locked ones, and has the others make room.
    pub fn move_to(&mut self, held: &[(WidgetId, Place)], bounds: Bounds) {
        let ids: Vec<WidgetId> = held.iter().map(|h| h.0).collect();
        let locked: Vec<Place> = self.widgets.iter().filter(|w| w.locked && !ids.contains(&w.id)).map(|w| w.place).collect();
        let mut held = held.to_vec();
        let pieces: Vec<Piece> = held.iter().map(|&(id, place)| Piece { id, place, locked: false }).collect();
        for (id, place) in make_room(&locked, &pieces, bounds) {
            if let Some(h) = held.iter_mut().find(|h| h.0 == id) {
                h.1 = place;
            }
        }
        let places: Vec<Place> = held.iter().map(|h| h.1).collect();
        let moved = make_room(&places, &self.places_but(&ids), bounds);
        self.put(&held);
        self.put(&moved);
    }

    /// Those of `ids` that are not locked.
    pub fn loose(&self, ids: &[WidgetId]) -> Vec<WidgetId> {
        self.widgets.iter().filter(|w| !w.locked && ids.contains(&w.id)).map(|w| w.id).collect()
    }

    /// Moves `ids` by so much, together, as far as the page goes.
    pub fn nudge(&mut self, ids: &[WidgetId], (dx, dy): (i32, i32), bounds: Bounds) {
        let ids = self.loose(ids);
        let Some(all) = self.widgets.iter().filter(|w| ids.contains(&w.id)).map(|w| w.place).reduce(Place::around) else {
            return;
        };
        let to = bounds.hold(all.moved(dx, dy));
        let (dx, dy) = (to.x - all.x, to.y - all.y);
        let held: Vec<(WidgetId, Place)> = self.widgets.iter().filter(|w| ids.contains(&w.id)).map(|w| (w.id, w.place.moved(dx, dy))).collect();
        self.move_to(&held, bounds);
    }

    /// Gives `ids` one of the ready-made sizes, each from its own middle and its top.
    pub fn resize(&mut self, ids: &[WidgetId], size: Size, bounds: Bounds) {
        for id in self.loose(ids) {
            let Some(widget) = self.widget_mut(id) else {
                continue;
            };
            let (w, h) = widget.kind.kind().size(size);
            let was = widget.place;
            widget.grows = false;
            let w = w.min(bounds.width());
            let place = bounds.hold(Place::new(was.x + (was.w - w) / 2, was.y, w, h));
            self.move_to(&[(id, place)], bounds);
        }
    }

    /// Makes `ids` larger or smaller by so much, to the right and down.
    pub fn stretch(&mut self, ids: &[WidgetId], (dw, dh): (i32, i32), bounds: Bounds) {
        for id in self.loose(ids) {
            let Some(widget) = self.widget_mut(id) else {
                continue;
            };
            let was = widget.place;
            let place = sized(widget.kind.kind(), Place { w: (was.w + dw).min(bounds.width()), h: was.h + dh, ..was });
            if dh != 0 {
                widget.grows = false;
            }
            self.move_to(&[(id, bounds.hold(place))], bounds);
        }
    }

    /// Puts `ids` in line.
    pub fn align(&mut self, ids: &[WidgetId], how: Align, bounds: Bounds) {
        self.arrange(ids, bounds, |places| align(places, how));
    }

    /// Leaves the same room between `ids`.
    pub fn distribute(&mut self, ids: &[WidgetId], across: bool, bounds: Bounds) {
        self.arrange(ids, bounds, |places| distribute(places, across));
    }

    /// Puts all that is not locked in rows.
    pub fn tidy(&mut self, bounds: Bounds) {
        let all: Vec<WidgetId> = self.widgets.iter().map(|w| w.id).collect();
        self.arrange(&all, bounds, |places| tidy(places, bounds));
    }

    fn arrange(&mut self, ids: &[WidgetId], bounds: Bounds, how: impl FnOnce(&[Place]) -> Vec<Place>) {
        let ids = self.loose(ids);
        let places: Vec<Place> = ids.iter().filter_map(|&id| self.widget(id)).map(|w| w.place).collect();
        let held: Vec<(WidgetId, Place)> = ids.into_iter().zip(how(&places)).map(|(id, place)| (id, bounds.hold(place))).collect();
        self.move_to(&held, bounds);
    }

    /// Whether another of `kind` can go on the page.
    pub fn takes(&self, kind: Kind) -> bool {
        self.widgets.len() < MOST_WIDGETS && (!kind.only_once() || !self.has(kind))
    }

    /// Puts a new widget on the page where there is room, below `from`. Its number is `id`.
    pub fn add(&mut self, id: WidgetId, kind: Kind, size: Size, from: i32, bounds: Bounds, today: Date) -> bool {
        if !self.takes(kind) {
            return false;
        }
        let taken: Vec<Place> = self.widgets.iter().map(|w| w.place).collect();
        let place = free_place(kind.size(size), &taken, Bounds { top: bounds.top.max(from), ..bounds });
        self.widgets.push(Widget::new(id, WidgetKind::new(kind, today), place));
        true
    }

    /// Puts Sonari Now on the page, as widget `id`, or takes it away. Told from Settings, which
    /// does not know how wide the page is: it goes among the widgets there are.
    pub fn show_monitor(&mut self, id: WidgetId, on: bool) {
        if !on {
            self.widgets.retain(|w| w.kind.kind() != Kind::Monitor);
            return;
        }
        if self.has(Kind::Monitor) {
            return;
        }
        let size = Kind::Monitor.size(Size::M);
        let taken: Vec<Place> = self.widgets.iter().map(|w| w.place).collect();
        let half = size.0 / 2;
        let left = taken.iter().map(|p| p.x).min().unwrap_or(0).min(-half);
        let right = taken.iter().map(|p| p.right()).max().unwrap_or(0).max(half);
        let place = free_place(size, &taken, Bounds { left, right, top: i32::from(self.margin) });
        self.widgets.push(Widget::new(id, WidgetKind::Monitor, place));
    }

    /// Puts copies of `these` on the page, numbered from `next`, each where there is room nearest
    /// to its place. Those that a page has once are left out. The copies' numbers.
    pub fn paste(&mut self, these: &[Widget], next: WidgetId, bounds: Bounds) -> Vec<WidgetId> {
        let mut made = Vec::new();
        for widget in these {
            if !self.takes(widget.kind.kind()) {
                continue;
            }
            let id = next + made.len() as u64;
            let mut taken: Vec<Place> = self.widgets.iter().map(|w| w.place).collect();
            // Beside the one it is a copy of, not on it.
            taken.dedup();
            let piece = Piece { id, place: widget.place, locked: false };
            let place = make_room(&taken, &[piece], bounds).first().map_or(widget.place, |m| m.1);
            self.widgets.push(Widget { id, place: bounds.hold(place), locked: false, ..widget.clone() });
            made.push(id);
        }
        made
    }

    /// Takes `ids` away, but for the locked ones.
    pub fn remove(&mut self, ids: &[WidgetId]) {
        self.widgets.retain(|w| w.locked || !ids.contains(&w.id));
    }

    /// `ids`, copied.
    pub fn copies(&self, ids: &[WidgetId]) -> Vec<Widget> {
        self.widgets.iter().filter(|w| ids.contains(&w.id)).cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::layout::GAP;
    use super::*;

    #[test]
    fn what_two_windows_did_is_all_there() {
        let note = |id: u64, text: &str, y: i32| Widget::new(id, WidgetKind::Note { text: text.into() }, Place::new(0, y, 164, 164));
        let of = |widgets: Vec<Widget>| StartPages { pages: vec![StartBoard { widgets, ..StartBoard::default() }], current: 0 };
        let says = |pages: &StartPages, id: u64| match pages.pages.iter().find_map(|p| p.widget(id)).map(|w| &w.kind) {
            Some(WidgetKind::Note { text }) => text.clone(),
            other => panic!("{other:?}"),
        };
        let base = of(vec![note(1, "a", 24), note(2, "b", 224)]);
        // Nothing done here: all is as the other window left it.
        let mut theirs = of(vec![note(1, "escrito lá", 24), note(2, "b", 224), note(3, "nova lá", 424)]);
        theirs.pages.push(StartBoard { name: "Lá".into(), widgets: vec![note(4, "outra", 24)], ..StartBoard::default() });
        let mut mine = base.clone();
        mine.take_in(&base, &theirs);
        assert_eq!(mine, theirs);
        // A widget moved here, one written on and one put here, of the number of one put there.
        let mut mine = of(vec![note(1, "a", 600), note(2, "escrito aqui", 224)]);
        mine.pages[0].widgets.push(Widget::new(3, WidgetKind::Date, Place::new(0, 424, 164, 164)));
        mine.take_in(&base, &theirs);
        assert_eq!((says(&mine, 1).as_str(), says(&mine, 2).as_str()), ("escrito lá", "escrito aqui"));
        assert_eq!(mine.pages[0].widget(1).unwrap().place.y, 600, "it stays where it was put");
        assert_eq!(mine.pages[0].widget(3).unwrap().kind, WidgetKind::Date);
        let new = mine.pages[0].widgets.last().unwrap();
        assert_eq!((says(&mine, new.id).as_str(), new.id), ("nova lá", 5));
        assert!(mine.pages[0].widgets.iter().filter(|w| w.id != new.id).all(|w| !w.place.overlaps(new.place)));
        assert_eq!((mine.pages.len(), says(&mine, 4).as_str()), (2, "outra"));
        // Told of the same again, nothing comes twice.
        let once = mine.clone();
        mine.take_in(&theirs, &theirs);
        assert_eq!(mine, once);
        // Both began from Sonari's own page: what is on it is not there twice.
        let mut first = of(vec![note(1, "", 24), note(2, "", 424)]);
        first.take_in(&StartPages::default(), &of(vec![note(1, "", 624), note(2, "", 224)]));
        assert_eq!(first.pages[0].widgets.len(), 2);
    }

    #[test]
    fn a_page_takes_no_more_than_it_can_have() {
        let mut page = StartBoard::default();
        let bounds = Bounds { left: -500, right: 500, top: 24 };
        page.add(1, Kind::Date, Size::S, 0, bounds, Date::new(2026, 12, 22));
        while page.widgets.len() < MOST_WIDGETS {
            let these = page.copies(&page.widgets.iter().map(|w| w.id).take(50).collect::<Vec<_>>());
            let next = page.widgets.len() as u64 + 1;
            assert!(!page.paste(&these, next, bounds).is_empty());
        }
        assert_eq!(page.widgets.len(), MOST_WIDGETS);
        assert!(!page.takes(Kind::Date) && page.paste(&page.copies(&[1]), 900, bounds).is_empty());
    }

    const BOUNDS: Bounds = Bounds { left: -500, right: 500, top: 24 };

    fn board(places: &[(i32, i32, i32, i32)]) -> StartBoard {
        let widgets = places
            .iter()
            .enumerate()
            .map(|(n, &(x, y, w, h))| Widget::new(n as u64 + 1, WidgetKind::Note { text: String::new() }, Place::new(x, y, w, h)))
            .collect();
        StartBoard { widgets, ..StartBoard::default() }
    }

    fn apart(board: &StartBoard) {
        for (n, a) in board.widgets.iter().enumerate() {
            for b in &board.widgets[n + 1..] {
                assert!(!a.place.overlaps(b.place), "{a:?} over {b:?}");
            }
        }
    }

    #[test]
    fn settings_put_the_monitor_among_the_widgets_and_take_it_away() {
        let mut page = board(&[(-200, 24, 164, 164), (0, 24, 164, 164)]);
        page.show_monitor(9, true);
        page.show_monitor(10, true);
        assert_eq!(page.widgets.iter().filter(|w| w.kind == WidgetKind::Monitor).count(), 1);
        assert_eq!(page.widgets[2].id, 9);
        apart(&page);
        page.widgets[2].locked = true;
        page.show_monitor(11, false);
        assert_eq!(page.widgets.len(), 2);
    }

    #[test]
    fn one_put_over_another_has_it_make_room() {
        let mut page = board(&[(-200, 24, 164, 164), (0, 24, 164, 164)]);
        page.move_to(&[(1, Place::new(10, 24, 164, 164))], BOUNDS);
        assert_eq!(page.widgets[0].place, Place::new(10, 24, 164, 164));
        apart(&page);
    }

    #[test]
    fn one_put_over_a_locked_one_goes_beside_it() {
        let mut page = board(&[(-200, 24, 164, 164), (0, 24, 164, 164)]);
        page.widgets[1].locked = true;
        page.move_to(&[(1, Place::new(10, 24, 164, 164))], BOUNDS);
        assert_eq!(page.widgets[1].place, Place::new(0, 24, 164, 164));
        apart(&page);
    }

    #[test]
    fn several_are_moved_together_as_far_as_the_page_goes() {
        let mut page = board(&[(-480, 40, 164, 164), (-300, 40, 164, 164)]);
        page.nudge(&[1, 2], (-60, 0), BOUNDS);
        assert_eq!((page.widgets[0].place.x, page.widgets[1].place.x), (-500, -320));
        page.widgets[0].locked = true;
        page.nudge(&[1], (50, 50), BOUNDS);
        assert_eq!(page.widgets[0].place.x, -500, "locked");
    }

    #[test]
    fn a_ready_made_size_keeps_the_middle_and_makes_room() {
        let mut page = board(&[(0, 24, 164, 164), (180, 24, 164, 164)]);
        page.resize(&[1], Size::L, BOUNDS);
        let (w, h) = Kind::Note.size(Size::L);
        assert_eq!((page.widgets[0].place.w, page.widgets[0].place.h), (w, h));
        assert_eq!(Kind::Note.size_of((w, h)), Some(Size::L));
        apart(&page);
        page.stretch(&[1], (-9000, -9000), BOUNDS);
        assert_eq!((page.widgets[0].place.w, page.widgets[0].place.h), Kind::Note.least());
    }

    #[test]
    fn what_a_page_has_once_is_not_put_there_twice() {
        let today = Date::new(2026, 12, 22);
        let mut page = StartBoard::default();
        assert!(page.add(1, Kind::Search, Size::L, 0, BOUNDS, today));
        assert!(!page.add(2, Kind::Search, Size::L, 0, BOUNDS, today));
        assert!(page.add(2, Kind::Clock, Size::S, 0, BOUNDS, today));
        assert!(page.add(3, Kind::Clock, Size::S, 0, BOUNDS, today));
        apart(&page);
        let copies = page.copies(&[1, 2]);
        assert_eq!(page.paste(&copies, 4, BOUNDS), [4], "the clock alone");
        apart(&page);
        assert_eq!(page.widgets.len(), 4);
        page.remove(&[1, 4]);
        assert_eq!(page.widgets.iter().map(|w| w.id).collect::<Vec<_>>(), [2, 3]);
    }

    #[test]
    fn a_copy_goes_next_to_what_it_is_of() {
        let mut page = board(&[(0, 24, 164, 164)]);
        let copies = page.copies(&[1]);
        page.paste(&copies, 9, BOUNDS);
        let far = page.widgets[1].place;
        assert!((far.x - 164 - GAP).abs() <= 1 && far.y == 24 || far.y == 24 + 164 + GAP && far.x == 0 || far.x == -164 - GAP, "{far:?}");
    }

    #[test]
    fn put_in_line_and_in_rows_none_is_over_another() {
        let mut page = board(&[(-400, 30, 164, 164), (-100, 60, 120, 90), (100, 400, 344, 164), (110, 200, 164, 164)]);
        for how in [Align::Left, Align::Middle, Align::Right, Align::Top, Align::Center, Align::Bottom] {
            let mut other = page.clone();
            other.align(&[1, 2, 4], how, BOUNDS);
            apart(&other);
        }
        page.distribute(&[1, 2, 3], true, BOUNDS);
        apart(&page);
        page.tidy(BOUNDS);
        apart(&page);
        assert_eq!(page.widgets.iter().map(|w| w.place.y).min(), Some(24));
    }
}
