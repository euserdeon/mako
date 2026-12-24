//! Sonari's History page (`mako://history`, also `chrome://history`).
//!
//! A header carries its count, Clear History, a search field and the period. Below it the days
//! come newest first, each page listed once a day with its own icon, title, site and time.
//! A line can be removed on its own, chosen with others to remove them together, or removed with
//! its whole day. The list is laid out from running heights: only the rows on screen are placed
//! and drawn, however long the history is.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::text::FontFace;
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use mako_ui::widgets::segmented::{Segment, draw_segmented_sized};
use mako_ui::widgets::text_field::{SearchFieldLook, TextField, draw_search_field};
use shell_core::calendar::text::{format_time, long_date};
use shell_core::calendar::{CalendarStrings, Date, TimeOfDay};
use shell_core::i18n::{UiStrings, counted, fill};
use shell_core::sonari::display_address;
use shell_core::sonari::history::{Line, Period, Row, rows};
use shell_core::sonari::library::Visit;
use shell_core::sonari::settings::site_key;
use shell_core::{IconBitmap, SonariStrings};

use super::scene::Scene;

const COLUMN: f32 = 820.0;
/// A day's heading, in DIPs.
const DAY_H: f32 = 46.0;
/// A line, in DIPs.
const LINE_H: f32 = 40.0;
/// Rows placed past each edge of the page, so a quick scroll never shows a gap.
const OVERSCAN: usize = 4;
const DAY: i64 = 86_400;

/// A part of a line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LinePart {
    Body,
    Check,
    Remove,
}

/// Something clickable on the History page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HistoryItem {
    Clear,
    RemoveSelected,
    CancelSelection,
    Search,
    Period(Period),
    /// The whole of a day, by its heading's button.
    RemoveDay(i64),
    /// Line `n` of the list, and which part of it.
    Line(usize, LinePart),
}

/// The list as shown: its lines, its rows and where each row begins. Built again only when the
/// history, the words or the period change.
#[derive(Clone, Debug, Default)]
pub(super) struct Listing {
    /// What it was built from: the history's fingerprint, the words, the period and the day.
    pub key: (u64, String, Period, i64),
    pub lines: Vec<Line>,
    pub rows: Vec<Row>,
    /// Where each row starts below the list's top, in DIPs; one more for where the last ends.
    tops: Vec<f32>,
}

impl Listing {
    pub(super) fn new(key: (u64, String, Period, i64), lines: Vec<Line>) -> Self {
        let rows = rows(&lines);
        let mut tops = Vec::with_capacity(rows.len() + 1);
        let mut y = 0.0;
        tops.push(y);
        for row in &rows {
            y += match row {
                Row::Day(_) => DAY_H,
                Row::Line(_) => LINE_H,
            };
            tops.push(y);
        }
        Self { key, lines, rows, tops }
    }

    /// The list's height, in DIPs.
    pub(super) fn height(&self) -> f32 {
        self.tops.last().copied().unwrap_or(0.0)
    }

    /// The rows that reach into `top..bottom` (DIPs below the list's top), a few more each side.
    pub(super) fn visible(&self, top: f32, bottom: f32) -> Range<usize> {
        let n = self.rows.len();
        let first = self.tops[1..].partition_point(|&end| end <= top);
        let last = self.tops[..n].partition_point(|&start| start < bottom);
        first.saturating_sub(OVERSCAN)..(last + OVERSCAN).min(n)
    }

    fn span(&self, row: usize) -> (f32, f32) {
        (self.tops[row], self.tops[row + 1] - self.tops[row])
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct PageGeom {
    pub title: RectF,
    pub summary: RectF,
    pub clear: RectF,
    pub remove: RectF,
    pub cancel: RectF,
    pub search: RectF,
    pub track: RectF,
    pub periods: [RectF; 4],
    /// The rows on the page: which row, and where.
    pub shown: Vec<(usize, RectF)>,
    /// Where each shown day heading's Remove This Day button is.
    pub day_buttons: Vec<(i64, RectF)>,
    pub empty: Option<RectF>,
    pub content: RectF,
    pub height: f32,
    scale: f32,
}

/// The captions of the header's buttons, which their widths follow.
pub(super) struct Captions<'a> {
    pub clear: &'a str,
    pub remove: &'a str,
    pub cancel: &'a str,
    pub remove_day: &'a str,
}

/// Lays the page out in `area`, scrolled by `scroll`. `width_of` measures a caption.
pub(super) fn geometry(
    area: RectF,
    s: f32,
    listing: &Listing,
    scroll: f32,
    mut width_of: impl FnMut(&str) -> f32,
    captions: &Captions<'_>,
) -> PageGeom {
    let column = (COLUMN * s).min(area.width - 48.0 * s).max(260.0 * s);
    let left = (area.x + (area.width - column) * 0.5).round();
    let mut y = area.y + 30.0 * s - scroll;
    let mut g = PageGeom {
        content: area,
        scale: s,
        ..PageGeom::default()
    };
    g.title = RectF::new(left, y, column * 0.5, 36.0 * s);
    let h = (30.0 * s).round();
    let button = |caption: &str, right: f32, width_of: &mut dyn FnMut(&str) -> f32| {
        let w = (width_of(caption) + 28.0 * s).round();
        RectF::new(right - w, y + 4.0 * s, w, h)
    };
    g.clear = button(captions.clear, left + column, &mut width_of);
    g.cancel = button(captions.cancel, left + column, &mut width_of);
    g.remove = button(captions.remove, g.cancel.x - 8.0 * s, &mut width_of);
    y += 38.0 * s;
    g.summary = RectF::new(left, y, column, 20.0 * s);
    y += 32.0 * s;
    let track_w = (320.0 * s).round().min(column * 0.5);
    g.search = RectF::new(left, y, column - track_w - 12.0 * s, (34.0 * s).round());
    g.track = RectF::new(left + column - track_w, y + 3.0 * s, track_w, (28.0 * s).round());
    let third = g.track.width / 4.0;
    for (n, r) in g.periods.iter_mut().enumerate() {
        *r = RectF::new(g.track.x + third * n as f32, g.track.y, third, g.track.height);
    }
    y += 34.0 * s + 18.0 * s;
    let list_top = y;
    let view = ((area.y - list_top) / s, (area.bottom() - list_top) / s);
    let remove_day_w = (width_of(captions.remove_day) + 22.0 * s).round();
    for row in listing.visible(view.0, view.1) {
        let (top, height) = listing.span(row);
        let rect = RectF::new(left, (list_top + top * s).round(), column, (height * s).round());
        if let Row::Day(day) = listing.rows[row] {
            let b = RectF::new(rect.right() - remove_day_w, rect.y + 14.0 * s, remove_day_w, (24.0 * s).round());
            g.day_buttons.push((day, b));
        }
        g.shown.push((row, rect));
    }
    if listing.rows.is_empty() {
        let e = RectF::new(left, y + 30.0 * s, column, 180.0 * s);
        g.empty = Some(e);
        y = e.bottom();
    } else {
        y = list_top + listing.height() * s;
    }
    g.height = y + scroll - area.y + 40.0 * s;
    g
}

impl PageGeom {
    fn check(&self, row: RectF) -> RectF {
        let s = self.scale;
        let side = (18.0 * s).round();
        RectF::new(row.x + 12.0 * s, (row.center_y() - side * 0.5).round(), side, side)
    }

    fn remove_button(&self, row: RectF) -> RectF {
        let s = self.scale;
        let side = (26.0 * s).round();
        RectF::new(row.right() - 8.0 * s - side, (row.center_y() - side * 0.5).round(), side, side)
    }

    pub(super) fn hit(&self, x: f32, y: f32, listing: &Listing, selecting: bool) -> Option<HistoryItem> {
        if !self.content.contains(x, y) {
            return None;
        }
        if selecting {
            if self.remove.contains(x, y) {
                return Some(HistoryItem::RemoveSelected);
            }
            if self.cancel.contains(x, y) {
                return Some(HistoryItem::CancelSelection);
            }
        } else if self.clear.contains(x, y) {
            return Some(HistoryItem::Clear);
        }
        if self.search.contains(x, y) {
            return Some(HistoryItem::Search);
        }
        if let Some(n) = self.periods.iter().position(|r| r.contains(x, y)) {
            return Some(HistoryItem::Period(Period::ALL[n]));
        }
        if let Some((day, _)) = self.day_buttons.iter().find(|(_, r)| r.contains(x, y)) {
            return Some(HistoryItem::RemoveDay(*day));
        }
        let (row, rect) = self.shown.iter().find(|(_, r)| r.contains(x, y))?;
        let Row::Line(n) = listing.rows[*row] else {
            return None;
        };
        let part = if self.check(*rect).contains(x, y) {
            LinePart::Check
        } else if self.remove_button(*rect).contains(x, y) {
            LinePart::Remove
        } else {
            LinePart::Body
        };
        Some(HistoryItem::Line(n, part))
    }
}

/// A day's heading: "Hoje — Domingo, 20 de dezembro", a weekday and date for the others, and the
/// year for a day of another year.
pub(super) fn day_title(day: i64, today: i64, t: &SonariStrings, ui: &UiStrings, cal: &CalendarStrings) -> String {
    let date = Date::from_days(day);
    let mut long = long_date(date, ui, cal);
    if date.year != Date::from_days(today).year {
        long = fill(t.history_day_year, &[&long, &date.year]);
    }
    match today - day {
        0 => fill(t.history_day_named, &[&t.history_today, &long]),
        1 => fill(t.history_day_named, &[&t.history_yesterday, &long]),
        _ => long,
    }
}

/// The time of a visit on the user's clock.
pub(super) fn time_of(at: i64, offset: i64, h24: bool) -> String {
    let secs = (at + offset).rem_euclid(DAY);
    format_time(TimeOfDay::new((secs / 3600) as u8, (secs / 60 % 60) as u8), h24)
}

/// The key a line is chosen by, kept across lists: its page and its day.
pub(super) fn chosen(line: &Line, history: &[Visit]) -> Option<(String, i64)> {
    history.get(line.visit).map(|v| (v.url.clone(), line.day))
}

/// A colour of a site's own, for the tile that stands in for its icon.
pub(super) fn tile_color(site: &str) -> u32 {
    const COLORS: [u32; 6] = [0xFF_0A84FF, 0xFF_30B0C7, 0xFF_34C759, 0xFF_FF9F0A, 0xFF_FF375F, 0xFF_BF5AF2];
    let n = site.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    COLORS[n as usize % COLORS.len()]
}

pub(super) struct PageView<'a> {
    pub listing: &'a Listing,
    pub history: &'a [Visit],
    pub geom: &'a PageGeom,
    pub hovered: Option<HistoryItem>,
    pub selected: &'a HashSet<(String, i64)>,
    pub period: Period,
    pub search: &'a TextField,
    pub search_focused: bool,
    pub icons: &'a HashMap<String, IconBitmap>,
    pub strings: &'a SonariStrings,
    pub ui: &'a UiStrings,
    pub cal: &'a CalendarStrings,
    pub today: i64,
    pub offset: i64,
    pub h24: bool,
}

impl Scene {
    pub(super) fn draw_history_page(
        &mut self,
        canvas: &mut Canvas<'_>,
        area: RectF,
        view: &PageView<'_>,
        palette: &Palette,
        dark: bool,
        s: f32,
    ) {
        let t = view.strings;
        let g = view.geom;
        let mut canvas = canvas.with_clip(ClipRect::from_rect_f(area));
        let size = (Typography::BODY * s).round();
        let small = (Typography::FOOTNOTE * s).round();
        self.text.draw_text_in_rect(&mut canvas, t.history_title, g.title, FontFace::Semibold, (28.0 * s).round(), palette.primary);
        let selecting = !view.selected.is_empty();
        let summary = if selecting {
            counted(view.selected.len(), t.history_selected_one, t.history_selected)
        } else {
            counted(view.listing.lines.len(), t.history_summary_one, t.history_summary)
        };
        self.text.draw_text_in_rect(&mut canvas, &summary, g.summary, FontFace::Regular, size, if selecting { palette.blue } else { palette.secondary });
        let buttons: Vec<(HistoryItem, RectF, &str, bool)> = if selecting {
            vec![(HistoryItem::RemoveSelected, g.remove, t.menu_remove, true), (HistoryItem::CancelSelection, g.cancel, t.ask_cancel, false)]
        } else {
            vec![(HistoryItem::Clear, g.clear, t.clear_history, false)]
        };
        for (item, rect, caption, strong) in buttons {
            let over = view.hovered == Some(item);
            let (fill_color, ink) = if strong {
                (if over { palette.blue_hover } else { palette.blue }, 0xFF_FFFFFF)
            } else {
                (with_alpha(palette.primary, if over { 0.13 } else { 0.07 }), palette.primary)
            };
            canvas.fill_rounded_rect(rect, (rect.height * 0.5).round(), fill_color);
            self.text.draw_text_centered(&mut canvas, caption, rect, FontFace::Regular, size, ink);
        }
        draw_search_field(
            &mut canvas,
            &mut self.text,
            &mut self.icons,
            g.search,
            view.search,
            t.history_search,
            SearchFieldLook {
                focused: view.search_focused,
                ..SearchFieldLook::default()
            },
            palette,
            s,
        );
        let labels = [t.history_all, t.history_today, t.history_week, t.history_month];
        let segments: Vec<Segment<'_>> = Period::ALL
            .iter()
            .zip(labels)
            .zip(g.periods)
            .map(|((&p, label), rect)| Segment {
                rect,
                label,
                selected: p == view.period,
                hovered: view.hovered == Some(HistoryItem::Period(p)),
                focused: false,
                dimmed: false,
            })
            .collect();
        draw_segmented_sized(&mut canvas, &mut self.text, g.track, &segments, 12.0, palette, s);
        if let Some(empty) = g.empty {
            let searching = !view.search.is_empty() || view.period != Period::All;
            let mask = self.glyphs.mask(cup::CLOCK, (64.0 * s).round() as u32);
            canvas.blit_centered_mask(mask, empty.center_x(), empty.y + 50.0 * s, with_alpha(palette.blue, 0.85));
            let title = if searching { t.history_no_match } else { t.history_empty };
            self.text.draw_text_centered(&mut canvas, title, RectF::new(empty.x, empty.y + 100.0 * s, empty.width, 26.0 * s), FontFace::Semibold, (17.0 * s).round(), palette.primary);
            if !searching {
                self.text.draw_text_centered(&mut canvas, t.history_empty_detail, RectF::new(empty.x, empty.y + 130.0 * s, empty.width, 22.0 * s), FontFace::Regular, size, palette.secondary);
            }
        }
        for &(row, rect) in &g.shown {
            if !canvas.is_visible(rect) {
                continue;
            }
            match view.listing.rows[row] {
                Row::Day(day) => {
                    let title = day_title(day, view.today, t, view.ui, view.cal);
                    let text = RectF::new(rect.x + 4.0 * s, rect.y + 14.0 * s, rect.width * 0.7, 24.0 * s);
                    self.text.draw_text_in_rect(&mut canvas, &title, text, FontFace::Semibold, (15.0 * s).round(), palette.primary);
                    if let Some((_, b)) = g.day_buttons.iter().find(|(d, _)| *d == day) {
                        let over = view.hovered == Some(HistoryItem::RemoveDay(day));
                        if over {
                            canvas.fill_rounded_rect(*b, (b.height * 0.5).round(), with_alpha(palette.destructive, 0.12));
                        }
                        let ink = if over { palette.destructive } else { with_alpha(palette.secondary, 0.9) };
                        self.text.draw_text_centered(&mut canvas, t.history_remove_day, *b, FontFace::Regular, small, ink);
                    }
                }
                Row::Line(n) => self.draw_history_line(&mut canvas, view, palette, n, rect, selecting, dark, s),
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_history_line(&mut self, canvas: &mut Canvas<'_>, view: &PageView<'_>, palette: &Palette, n: usize, rect: RectF, selecting: bool, dark: bool, s: f32) {
        let Some(line) = view.listing.lines.get(n) else {
            return;
        };
        let Some(visit) = view.history.get(line.visit) else {
            return;
        };
        let hovered = matches!(view.hovered, Some(HistoryItem::Line(k, _)) if k == n);
        let checked = chosen(line, view.history).is_some_and(|key| view.selected.contains(&key));
        let g = view.geom;
        let radius = (10.0 * s).round();
        if checked {
            canvas.fill_rounded_rect(rect, radius, with_alpha(palette.blue, if dark { 0.22 } else { 0.12 }));
        } else if hovered {
            canvas.fill_rounded_rect(rect, radius, with_alpha(palette.primary, if dark { 0.08 } else { 0.05 }));
        }
        let check = g.check(rect);
        if checked || selecting || hovered {
            let r = (5.0 * s).round();
            if checked {
                canvas.fill_rounded_rect(check, r, palette.blue);
                let mask = self.glyphs.mask(cup::CHECKMARK, (11.0 * s).round() as u32);
                canvas.blit_centered_mask(mask, check.center_x(), check.center_y(), 0xFF_FFFFFF);
            } else {
                let over = view.hovered == Some(HistoryItem::Line(n, LinePart::Check));
                canvas.fill_rounded_rect(check, r, with_alpha(palette.primary, if over { 0.16 } else { 0.07 }));
                canvas.stroke_rounded_rect_specular(check, r, with_alpha(palette.primary, 0.28), with_alpha(palette.primary, 0.18));
            }
        }
        // The site's own icon, kept from when it was visited, or a tile with its letter.
        let site = site_key(&visit.url).unwrap_or_default();
        let side = (16.0 * s).round();
        let icon = RectF::new(check.right() + 12.0 * s, (rect.center_y() - side * 0.5).round(), side, side);
        match view.icons.get(&site) {
            Some(picture) => canvas.blit_bitmap(picture, icon, 1.0),
            None => {
                canvas.fill_rounded_rect(icon, (4.0 * s).round(), tile_color(&site));
                let first: String = site.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
                self.text.draw_text_centered(canvas, &first, icon, FontFace::Semibold, (10.0 * s).round(), 0xFF_FFFFFF);
            }
        }
        let size = (13.5 * s).round();
        let small = (Typography::FOOTNOTE * s).round();
        let time = time_of(line.at, view.offset, view.h24);
        let remove = g.remove_button(rect);
        let time_w = self.text.measure_width(&time, FontFace::Regular, small);
        let time_rect = RectF::new(remove.x - 10.0 * s - time_w, rect.y, time_w, rect.height);
        self.text.draw_text_right(canvas, &time, time_rect, FontFace::Regular, small, palette.secondary);
        let x = icon.right() + 12.0 * s;
        let room = (time_rect.x - x - 16.0 * s).max(4.0);
        let title = visit.label();
        let host = display_address(&visit.url);
        let title_w = self.text.measure_width(&title, FontFace::Regular, size).min(room * 0.72);
        self.text.draw_text_in_rect(canvas, &title, RectF::new(x, rect.y, title_w + 1.0, rect.height), FontFace::Regular, size, palette.primary);
        let host_x = x + title_w + 10.0 * s;
        if host != title && host_x < x + room {
            self.text.draw_text_in_rect(canvas, &host, RectF::new(host_x, rect.y, x + room - host_x, rect.height), FontFace::Regular, small, palette.secondary);
        }
        if hovered {
            let over = view.hovered == Some(HistoryItem::Line(n, LinePart::Remove));
            if over {
                canvas.fill_circle(remove.center_x(), remove.center_y(), remove.width * 0.5, with_alpha(palette.primary, 0.10));
            }
            let mask = self.glyphs.mask(cup::XMARK, (11.0 * s).round() as u32);
            canvas.blit_centered_mask(mask, remove.center_x(), remove.center_y(), with_alpha(palette.primary, if over { 0.8 } else { 0.5 }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::sonari::history::lines;

    /// `pages` pages, one each 50 minutes back from now, made as the history keeps them.
    fn listing(pages: usize) -> Listing {
        let now = 1_797_789_600;
        let history: Vec<Visit> = (0..pages)
            .map(|n| {
                let at = now - n as i64 * 3_000;
                Visit {
                    title: "A page".into(),
                    url: format!("https://site{n}.example/page"),
                    last: at,
                    count: 1,
                    days: vec![at],
                    ..Visit::default()
                }
            })
            .collect();
        let found = lines(&history, "", Period::All, now, 0);
        Listing::new((0, String::new(), Period::All, 0), found)
    }

    #[test]
    fn only_the_rows_on_screen_are_placed_however_long_the_history() {
        let l = listing(5_000);
        let area = RectF::new(0.0, 60.0, 1200.0, 800.0);
        let g = geometry(area, 1.0, &l, 150_000.0, |text| text.len() as f32 * 7.0, &Captions { clear: "Clear", remove: "Remove", cancel: "Cancel", remove_day: "Remove This Day" });
        assert!(g.shown.len() < 40, "{} rows placed for one screen", g.shown.len());
        assert!(g.height > 200_000.0, "the page is as tall as all of it");
        assert!(g.shown.iter().any(|(_, r)| r.y >= area.y && r.bottom() <= area.bottom()), "and those rows are on the screen");
    }

    #[test]
    fn a_line_its_box_its_remove_button_and_a_days_button_are_hit() {
        let l = listing(30);
        let area = RectF::new(0.0, 60.0, 1200.0, 800.0);
        let g = geometry(area, 1.0, &l, 0.0, |text| text.len() as f32 * 7.0, &Captions { clear: "Clear", remove: "Remove", cancel: "Cancel", remove_day: "Remove This Day" });
        let (row, rect) = g.shown.iter().find(|(row, _)| matches!(l.rows[*row], Row::Line(_))).copied().unwrap();
        let Row::Line(n) = l.rows[row] else { unreachable!() };
        let check = g.check(rect);
        assert_eq!(g.hit(check.center_x(), check.center_y(), &l, false), Some(HistoryItem::Line(n, LinePart::Check)));
        let remove = g.remove_button(rect);
        assert_eq!(g.hit(remove.center_x(), remove.center_y(), &l, false), Some(HistoryItem::Line(n, LinePart::Remove)));
        assert_eq!(g.hit(rect.center_x(), rect.center_y(), &l, false), Some(HistoryItem::Line(n, LinePart::Body)));
        let (day, b) = g.day_buttons[0];
        assert_eq!(g.hit(b.center_x(), b.center_y(), &l, false), Some(HistoryItem::RemoveDay(day)));
        let p = g.periods[2];
        assert_eq!(g.hit(p.center_x(), p.center_y(), &l, false), Some(HistoryItem::Period(Period::Week)));
        assert_eq!(g.hit(g.clear.center_x(), g.clear.center_y(), &l, false), Some(HistoryItem::Clear));
        assert_eq!(g.hit(g.cancel.center_x(), g.cancel.center_y(), &l, true), Some(HistoryItem::CancelSelection));
    }

    #[test]
    fn days_are_named_as_people_say_them() {
        let t = shell_core::i18n::sonari_strings_in(shell_core::Language::PtBr);
        let ui = shell_core::i18n::ui_strings(shell_core::Language::PtBr);
        let cal = shell_core::calendar::calendar_strings(shell_core::Language::PtBr);
        let today = Date::new(2026, 12, 20).to_days();
        assert_eq!(day_title(today, today, t, ui, cal), "Hoje \u{2014} Domingo, 20 de dezembro");
        assert_eq!(day_title(today - 1, today, t, ui, cal), "Ontem \u{2014} Sábado, 19 de dezembro");
        assert_eq!(day_title(Date::new(2025, 3, 3).to_days(), today, t, ui, cal), "Segunda-feira, 3 de março de 2025");
        assert_eq!(time_of(1_797_789_600, -3 * 3600, true), "15:00");
    }
}
