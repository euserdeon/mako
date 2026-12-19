//! The World Clock section: the cities' cards, the card that finds a city to add, where they
//! are and what the pointer is over, and what time it is in a city. No window in here.

use shell_core::Language;
use shell_core::calendar::cities::{City, search_cities};
use shell_core::calendar::{DateTime, ItemId};
use shell_ui::RectF;

use super::layout::{FloatingCard, pixels, shift_all};
use super::zones::ZoneOffset;
use mako_ui::geom::inflate;
use mako_ui::widgets::text_field::{Clipboard, FieldEvent, TextField};

use crate::app_kit::input::{to_ui_key, to_ui_modifiers};
use crate::app_window::{WinModifiers, vk};

/// What a point of the World Clock section is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WorldHit {
    /// A city's card.
    Row(ItemId),
    /// The button that takes a city away.
    Remove(ItemId),
    /// The city picker's search field.
    Search,
    /// The clear (`×`) button inside the city picker's search field.
    SearchClear,
    /// A city the search found, by its place among them.
    Result(usize),
    /// The picker's card, between its parts.
    Card,
}

/// Now, as the world clock reads it.
#[derive(Clone, Copy)]
pub(super) struct WorldNow {
    /// Milliseconds since the Unix epoch.
    pub utc_ms: u64,
    pub zones: ZoneOffset,
}

/// What a city's clock reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CityTime {
    pub at: DateTime,
    /// Its day from the local one: -1 yesterday, 0 today, 1 tomorrow.
    pub day: i64,
    /// Minutes ahead of the local clock (negative: behind).
    pub diff: i64,
}

impl WorldNow {
    /// The time in the zone `zone`; `None` for a zone the system does not know.
    pub fn city(&self, zone: &str) -> Option<CityTime> {
        let utc = (self.utc_ms / 60_000) as i64;
        let local = i64::from((self.zones)(None, self.utc_ms).unwrap_or(0));
        let offset = i64::from((self.zones)(Some(zone), self.utc_ms)?);
        let at = DateTime::from_minutes(utc + offset);
        let today = DateTime::from_minutes(utc + local).date;
        Some(CityTime {
            at,
            day: at.date.to_days() - today.to_days(),
            diff: offset - local,
        })
    }
}

/// What a key or a character did in the city picker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PickerOutcome {
    Kept,
    Redraw,
    /// The highlighted result moved: it may need scrolling into sight.
    Moved,
    Close,
    Add(&'static City),
}

/// The card that finds a city: what is typed, what it finds and which one Enter adds.
#[derive(Clone, Debug)]
pub(super) struct CityPicker {
    pub query: TextField,
    pub results: Vec<&'static City>,
    pub highlighted: usize,
    /// How far the results are scrolled, in DIPs.
    pub scroll: f32,
    lang: Language,
}

const QUERY_LIMIT: usize = 40;

impl CityPicker {
    pub(super) fn new(lang: Language) -> Self {
        Self {
            query: TextField::new("", QUERY_LIMIT),
            results: search_cities("", lang),
            highlighted: 0,
            scroll: 0.0,
            lang,
        }
    }

    pub(super) fn clear(&mut self) {
        self.query.set_text("");
        self.search();
    }

    fn search(&mut self) {
        self.results = search_cities(self.query.text(), self.lang);
        self.highlighted = 0;
        self.scroll = 0.0;
    }

    pub(super) fn highlighted_city(&self) -> Option<&'static City> {
        self.results.get(self.highlighted).copied()
    }

    /// Moves the highlight by `by` results, staying among them.
    pub(super) fn move_highlight(&mut self, by: isize) -> bool {
        if self.results.is_empty() {
            return false;
        }
        let last = self.results.len() - 1;
        let next = self.highlighted.saturating_add_signed(by).min(last);
        let changed = next != self.highlighted;
        self.highlighted = next;
        changed
    }

    pub(super) fn key(
        &mut self,
        key: u16,
        mods: WinModifiers,
        clipboard: &mut dyn Clipboard,
    ) -> PickerOutcome {
        let moved = |changed: bool| {
            if changed {
                PickerOutcome::Moved
            } else {
                PickerOutcome::Kept
            }
        };
        match key {
            vk::ESCAPE => PickerOutcome::Close,
            vk::ENTER => self
                .highlighted_city()
                .map_or(PickerOutcome::Kept, PickerOutcome::Add),
            vk::UP => moved(self.move_highlight(-1)),
            vk::DOWN => moved(self.move_highlight(1)),
            vk::PAGE_UP => moved(self.move_highlight(-8)),
            vk::PAGE_DOWN => moved(self.move_highlight(8)),
            _ => match self.query.key(to_ui_key(key), to_ui_modifiers(mods), clipboard) {
                FieldEvent::Edited => {
                    self.search();
                    PickerOutcome::Redraw
                }
                FieldEvent::Moved => PickerOutcome::Redraw,
                FieldEvent::Kept | FieldEvent::Ignored => PickerOutcome::Kept,
            },
        }
    }

    pub(super) fn char(&mut self, ch: char) -> PickerOutcome {
        match self.query.char(ch) {
            FieldEvent::Edited => {
                self.search();
                PickerOutcome::Redraw
            }
            FieldEvent::Moved => PickerOutcome::Redraw,
            FieldEvent::Kept | FieldEvent::Ignored => PickerOutcome::Kept,
        }
    }
}

// Everything below is in DIPs.
const LIST_MAX_W: f32 = 640.0;
pub(super) const ROW_H: f32 = 80.0;
const ROW_GAP: f32 = 10.0;
pub(super) const DIAL: f32 = 52.0;
const REMOVE: f32 = 26.0;
const CARD_W: f32 = 380.0;
const CARD_H: f32 = 440.0;
const RESULTS_TOP: f32 = 90.0;
pub(super) const RESULT_H: f32 = 44.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct CityRow {
    pub id: ItemId,
    pub rect: RectF,
    /// The small clock face.
    pub dial: RectF,
    pub city: RectF,
    pub detail: RectF,
    pub time: RectF,
    pub remove: RectF,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct PickerLayout {
    pub card: RectF,
    pub heading: RectF,
    pub search: RectF,
    /// Clear (`×`) button inside `search` when the query is non-empty (matches `draw_search_field`).
    pub search_clear: Option<RectF>,
    /// Where the results scroll.
    pub list: RectF,
    /// Each result on show (by its place among them) and where it is.
    pub rows: Vec<(usize, RectF)>,
    pub max_scroll: f32,
}

impl FloatingCard for PickerLayout {
    fn card(&self) -> RectF {
        self.card
    }

    fn shift(&mut self, dx: f32, dy: f32) {
        shift_all(
            [
                &mut self.card,
                &mut self.heading,
                &mut self.search,
                &mut self.list,
            ]
            .into_iter()
            .chain(&mut self.search_clear)
            .chain(self.rows.iter_mut().map(|(_, rect)| rect)),
            dx,
            dy,
        );
    }
}

impl PickerLayout {
    /// Where the search field draws its text (matches `mako_ui::widgets::text_field::draw_search_field`).
    pub fn search_text(&self, s: f32) -> RectF {
        let x = self.search.x + (24.0 * s).round();
        let right = self
            .search_clear
            .map_or(self.search.right() - 8.0 * s, |clear| clear.x - 2.0 * s);
        RectF::new(x, self.search.y, (right - x).max(4.0), self.search.height)
    }

    pub fn row(&self, index: usize) -> Option<RectF> {
        self.rows
            .iter()
            .find(|(at, _)| *at == index)
            .map(|&(_, rect)| rect)
    }

    /// The scroll that shows all of the result at `index`, from `scroll`.
    pub fn scroll_showing(&self, index: usize, scroll: f32, scale: f32) -> f32 {
        let top = index as f32 * RESULT_H;
        let height = self.list.height / scale;
        let scroll = if top < scroll {
            top
        } else if top + RESULT_H > scroll + height {
            top + RESULT_H - height
        } else {
            scroll
        };
        scroll.clamp(0.0, self.max_scroll)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct WorldLayout {
    /// Where the cities' cards scroll.
    pub area: RectF,
    pub rows: Vec<CityRow>,
    pub max_scroll: f32,
    /// With no city: the glyph's square, the title and the hint.
    pub empty: Option<[RectF; 3]>,
    pub picker: Option<PickerLayout>,
}

impl WorldLayout {
    /// `ids` are the cities on the clock; the picker's card goes over the middle of `pane`
    /// (pixels) while it is open.
    pub fn new(
        area: RectF,
        ids: &[ItemId],
        scroll: f32,
        picker: Option<&CityPicker>,
        pane: RectF,
        scale: f32,
    ) -> Self {
        let px = |r: RectF| pixels(r, scale);
        let list_w = area.width.min(LIST_MAX_W);
        let x = area.x + ((area.width - list_w) * 0.5).round();
        let right = x + list_w;
        let stride = ROW_H + ROW_GAP;
        let max_scroll = (ids.len() as f32 * stride - ROW_GAP - area.height).max(0.0);
        let scroll = scroll.clamp(0.0, max_scroll);
        let rows = ids
            .iter()
            .enumerate()
            .map(|(index, &id)| {
                let y = area.y + index as f32 * stride - scroll;
                let remove = RectF::new(
                    right - 16.0 - REMOVE,
                    y + (ROW_H - REMOVE) * 0.5,
                    REMOVE,
                    REMOVE,
                );
                let time_w = (list_w * 0.42).min(200.0);
                let time = RectF::new(remove.x - 12.0 - time_w, y + 12.0, time_w, 56.0);
                let text_x = x + 16.0 + DIAL + 16.0;
                let text_w = (time.x - 8.0 - text_x).max(1.0);
                CityRow {
                    id,
                    rect: px(RectF::new(x, y, list_w, ROW_H)),
                    dial: px(RectF::new(x + 16.0, y + (ROW_H - DIAL) * 0.5, DIAL, DIAL)),
                    city: px(RectF::new(text_x, y + 15.0, text_w, 26.0)),
                    detail: px(RectF::new(text_x, y + 42.0, text_w, 20.0)),
                    time: px(time),
                    remove: px(remove),
                }
            })
            .collect();
        let empty = ids.is_empty().then(|| {
            let cy = area.y + area.height * 0.4;
            [
                px(RectF::new(area.center_x() - 24.0, cy - 64.0, 48.0, 48.0)),
                px(RectF::new(area.x, cy - 8.0, area.width, 26.0)),
                px(RectF::new(area.x, cy + 20.0, area.width, 20.0)),
            ]
        });
        Self {
            area: px(area),
            rows,
            max_scroll,
            empty,
            picker: picker.map(|picker| picker_layout(picker, pane, scale)),
        }
    }

    /// What is at a point: the picker's card over everything (nothing else answers while it
    /// is open), then the cities.
    pub fn hit(&self, x: f32, y: f32) -> Option<WorldHit> {
        if let Some(card) = &self.picker {
            if !card.card.contains(x, y) {
                return None;
            }
            if let Some(clear) = card.search_clear
                && clear.contains(x, y)
            {
                return Some(WorldHit::SearchClear);
            }
            if card.search.contains(x, y) {
                return Some(WorldHit::Search);
            }
            if card.list.contains(x, y)
                && let Some(&(index, _)) = card.rows.iter().find(|(_, r)| r.contains(x, y))
            {
                return Some(WorldHit::Result(index));
            }
            return Some(WorldHit::Card);
        }
        if !self.area.contains(x, y) {
            return None;
        }
        let row = self.rows.iter().find(|row| row.rect.contains(x, y))?;
        Some(if inflate(row.remove, 4.0).contains(x, y) {
            WorldHit::Remove(row.id)
        } else {
            WorldHit::Row(row.id)
        })
    }

    pub fn row(&self, id: ItemId) -> Option<&CityRow> {
        self.rows.iter().find(|row| row.id == id)
    }

    pub fn rect_of(&self, hit: WorldHit) -> Option<RectF> {
        match hit {
            WorldHit::Row(id) => self.row(id).map(|row| row.rect),
            WorldHit::Remove(id) => self.row(id).map(|row| row.remove),
            WorldHit::Search => self.picker.as_ref().map(|card| card.search),
            WorldHit::SearchClear => self.picker.as_ref().and_then(|card| card.search_clear),
            WorldHit::Result(index) => self.picker.as_ref()?.row(index),
            WorldHit::Card => self.picker.as_ref().map(|card| card.card),
        }
    }

    /// What Tab walks through in the list: each city, then its Remove button.
    pub fn focus_order(&self) -> Vec<WorldHit> {
        self.rows
            .iter()
            .flat_map(|row| [WorldHit::Row(row.id), WorldHit::Remove(row.id)])
            .collect()
    }

    /// The scroll that shows all of `rect` (where a card is now), from `scroll`.
    pub fn scroll_showing(&self, rect: RectF, scroll: f32, scale: f32) -> f32 {
        let shift = if rect.y < self.area.y {
            rect.y - self.area.y
        } else if rect.bottom() > self.area.bottom() {
            rect.bottom() - self.area.bottom()
        } else {
            0.0
        };
        (scroll + shift / scale).clamp(0.0, self.max_scroll)
    }
}

/// The picker's card, over the middle of the pane, and its search and results.
fn picker_layout(picker: &CityPicker, pane: RectF, scale: f32) -> PickerLayout {
    let s = scale;
    let pane = RectF::new(pane.x / s, pane.y / s, pane.width / s, pane.height / s);
    let height = CARD_H.min(pane.height - 16.0).max(200.0);
    let x = pane.x + ((pane.width - CARD_W) * 0.5).round().max(8.0);
    let y = pane.y + ((pane.height - height) * 0.42).round().max(8.0);
    let px = |r: RectF| pixels(r, s);
    let list = RectF::new(
        x + 8.0,
        y + RESULTS_TOP,
        CARD_W - 16.0,
        height - RESULTS_TOP - 10.0,
    );
    let max_scroll = (picker.results.len() as f32 * RESULT_H - list.height).max(0.0);
    let scroll = picker.scroll.clamp(0.0, max_scroll);
    // Only the results in sight and one each side: there are many.
    let first = (scroll / RESULT_H).floor() as usize;
    let count = (list.height / RESULT_H).ceil() as usize + 2;
    let rows = (first..(first + count).min(picker.results.len()))
        .map(|index| {
            (
                index,
                px(RectF::new(
                    list.x,
                    list.y + index as f32 * RESULT_H - scroll,
                    list.width,
                    RESULT_H,
                )),
            )
        })
        .collect();
    let search = px(RectF::new(x + 16.0, y + 46.0, CARD_W - 32.0, 32.0));
    let search_clear = (!picker.query.is_empty()).then(|| {
        let side = (search.height - 6.0 * s).clamp(14.0 * s, 20.0 * s).round();
        RectF::new(
            (search.right() - side - 4.0 * s).round(),
            (search.center_y() - side * 0.5).round(),
            side,
            side,
        )
    });
    PickerLayout {
        card: px(RectF::new(x, y, CARD_W, height)),
        heading: px(RectF::new(x + 16.0, y + 12.0, CARD_W - 32.0, 24.0)),
        search,
        search_clear,
        list: px(list),
        rows,
        max_scroll,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::calendar::Date;

    struct NoClipboard;

    impl Clipboard for NoClipboard {
        fn text(&mut self) -> Option<String> {
            None
        }

        fn set_text(&mut self, _: &str) {}
    }

    /// Brasília locally, and a few zones with fixed offsets.
    fn zones(zone: Option<&str>, _: u64) -> Option<i32> {
        match zone {
            None | Some("E. South America Standard Time") => Some(-180),
            Some("Tokyo Standard Time") => Some(540),
            Some("Pacific Standard Time") => Some(-480),
            Some("UTC") => Some(0),
            _ => None,
        }
    }

    #[test]
    fn a_city_s_time_knows_its_day_and_how_far_it_is() {
        // 23:30 in Brasília on 7 December is 02:30 UTC on the 8th.
        let utc = (Date::new(2026, 12, 8).to_days() as u64 * 1440 + 150) * 60_000;
        let now = WorldNow { utc_ms: utc, zones };
        let tokyo = now.city("Tokyo Standard Time").unwrap();
        assert_eq!(tokyo.at, Date::new(2026, 12, 8).at(11, 30));
        assert_eq!((tokyo.day, tokyo.diff), (1, 720));
        let la = now.city("Pacific Standard Time").unwrap();
        assert_eq!(la.at, Date::new(2026, 12, 7).at(18, 30));
        assert_eq!((la.day, la.diff), (0, -300));
        let home = now.city("E. South America Standard Time").unwrap();
        assert_eq!((home.day, home.diff), (0, 0));
        assert!(now.city("Atlantis Standard Time").is_none());
    }

    #[test]
    fn the_picker_searches_moves_its_highlight_and_adds_by_enter() {
        let mut picker = CityPicker::new(Language::PtBr);
        let all = picker.results.len();
        assert!(all > 100);
        let mut clip = NoClipboard;
        let mods = WinModifiers::default();
        assert_eq!(picker.key(vk::UP, mods, &mut clip), PickerOutcome::Kept);
        assert_eq!(picker.key(vk::DOWN, mods, &mut clip), PickerOutcome::Moved);
        assert_eq!(picker.highlighted, 1);
        for ch in "tóq".chars() {
            assert_eq!(picker.char(ch), PickerOutcome::Redraw);
        }
        assert_eq!(picker.results.len(), 1);
        assert_eq!(picker.highlighted, 0, "a new search starts at the top");
        assert_eq!(
            picker.key(vk::ENTER, mods, &mut clip),
            PickerOutcome::Add(picker.results[0])
        );
        assert_eq!(picker.results[0].name_en, "Tokyo");
        assert_eq!(
            picker.key(vk::BACKSPACE, mods, &mut clip),
            PickerOutcome::Redraw
        );
        assert!(picker.results.len() > 1);
        for ch in "zzz".chars() {
            picker.char(ch);
        }
        assert!(picker.results.is_empty());
        assert_eq!(picker.key(vk::ENTER, mods, &mut clip), PickerOutcome::Kept);
        assert_eq!(
            picker.key(vk::ESCAPE, mods, &mut clip),
            PickerOutcome::Close
        );
    }

    #[test]
    fn the_cities_answer_by_card_and_remove_and_the_picker_takes_the_pointer() {
        let ids: Vec<ItemId> = (1..=9).collect();
        let area = RectF::new(240.0, 100.0, 760.0, 560.0);
        let pane = RectF::new(240.0, 0.0, 800.0, 700.0);
        for scale in [1.0, 1.5, 2.0] {
            let pane_px = pixels(pane, scale);
            let layout = WorldLayout::new(area, &ids, 0.0, None, pane_px, scale);
            assert!(layout.max_scroll > 0.0);
            let first = layout.rows[0];
            assert!(first.time.x > first.city.right() && first.remove.x > first.time.right());
            assert_eq!(
                layout.hit(first.remove.center_x(), first.remove.center_y()),
                Some(WorldHit::Remove(1))
            );
            assert_eq!(
                layout.hit(first.dial.center_x(), first.dial.center_y()),
                Some(WorldHit::Row(1))
            );
            assert_eq!(layout.focus_order().len(), 18);
            let last = layout.rows[8].rect;
            let scroll = layout.scroll_showing(last, 0.0, scale);
            let scrolled = WorldLayout::new(area, &ids, scroll, None, pane_px, scale);
            assert!(scrolled.rows[8].rect.bottom() <= scrolled.area.bottom() + 1.0);

            let mut picker = CityPicker::new(Language::EnUs);
            let open = WorldLayout::new(area, &ids, 0.0, Some(&picker), pane_px, scale);
            let card = open.picker.as_ref().unwrap();
            assert!(card.card.x >= pane_px.x && card.card.right() <= pane_px.right() + 1.0);
            assert!(card.list.bottom() <= card.card.bottom());
            // Only what is in sight is laid out.
            assert!(card.rows.len() < picker.results.len());
            assert_eq!(
                open.hit(card.search.center_x(), card.search.center_y()),
                Some(WorldHit::Search)
            );
            let (index, row) = card.rows[1];
            assert_eq!(
                open.hit(row.center_x(), row.center_y()),
                Some(WorldHit::Result(index))
            );
            assert_eq!(open.hit(pane_px.x + 2.0, pane_px.bottom() - 2.0), None);
            // The highlight far down scrolls into sight.
            picker.highlighted = 40;
            picker.scroll = card.scroll_showing(40, 0.0, scale);
            let down = WorldLayout::new(area, &ids, 0.0, Some(&picker), pane_px, scale);
            let card = down.picker.as_ref().unwrap();
            let row = card.row(40).unwrap();
            assert!(row.y >= card.list.y - 1.0 && row.bottom() <= card.list.bottom() + 1.0);
        }
        let empty = WorldLayout::new(area, &[], 0.0, None, pane, 1.0);
        assert!(empty.empty.is_some());
    }
}
