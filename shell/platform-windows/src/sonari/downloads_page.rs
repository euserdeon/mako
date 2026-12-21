//! Sonari's Downloads page (`mako://downloads`, also `chrome://downloads`): a header with what
//! is coming and what came, the files downloading now as large cards with their progress,
//! speed and time left, then the rest by day, each with its own actions.

use std::collections::HashMap;

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::text::FontFace;
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use mako_ui::widgets::text_field::{SearchFieldLook, TextField, draw_search_field};
use shell_core::i18n::fill;
use shell_core::sonari::display_address;
use shell_core::sonari::downloads::{Download, DownloadState, format_size};
use shell_core::{IconBitmap, SonariStrings};

use super::downloads_view::{duration, status};
use super::scene::Scene;

/// A button of a download's line or card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    Body,
    Pause,
    Cancel,
    Show,
    Retry,
    Copy,
    Remove,
}

/// Something clickable on the Downloads page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PageItem {
    OpenFolder,
    ClearAll,
    Search,
    /// Download `id`'s card or line, and which part of it.
    Item(u64, Part),
}

/// The day a finished download is listed under.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Day {
    Today,
    Yesterday,
    Earlier,
}

pub(super) fn day_of(finished: i64, now: i64) -> Day {
    let day = 24 * 60 * 60;
    let today = now - now.rem_euclid(day);
    if finished >= today {
        Day::Today
    } else if finished >= today - day {
        Day::Yesterday
    } else {
        Day::Earlier
    }
}

/// Which downloads show: those whose name or address has every word of `query`.
pub(super) fn matching<'a>(items: &'a [Download], query: &str) -> Vec<&'a Download> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    items
        .iter()
        .filter(|d| {
            let hay = format!("{} {}", d.name, d.url).to_lowercase();
            words.iter().all(|w| hay.contains(w.as_str()))
        })
        .collect()
}

/// A download as laid out: its id, its card or line, and its buttons.
pub(super) type Shown = (u64, RectF, Vec<(Part, RectF)>);

#[derive(Clone, Debug, Default)]
pub(super) struct PageGeom {
    pub title: RectF,
    pub summary: RectF,
    pub open_folder: RectF,
    pub clear_all: RectF,
    pub search: RectF,
    pub headings: Vec<(Option<Day>, RectF)>,
    /// Each download shown: its id, its card or line, and its buttons.
    pub items: Vec<Shown>,
    pub empty: Option<RectF>,
    pub content: RectF,
    pub height: f32,
}

const CARD_H: f32 = 104.0;
const ROW_H: f32 = 64.0;
const BUTTON: f32 = 28.0;

/// The buttons of a download, by what it is now.
pub(super) fn parts_of(d: &Download) -> Vec<Part> {
    match d.state {
        DownloadState::InProgress => vec![Part::Pause, Part::Cancel],
        DownloadState::Paused => vec![Part::Retry, Part::Cancel],
        DownloadState::Interrupted | DownloadState::Canceled => vec![Part::Retry, Part::Copy, Part::Remove],
        DownloadState::Completed => vec![Part::Show, Part::Copy, Part::Remove],
    }
}

/// Lays the page out in `area`, scrolled by `scroll`. `width_of` measures a button's caption.
pub(super) fn geometry(
    area: RectF,
    s: f32,
    shown: &[&Download],
    now: i64,
    scroll: f32,
    mut width_of: impl FnMut(&str) -> f32,
    captions: (&str, &str),
) -> PageGeom {
    let column = (820.0 * s).min(area.width - 48.0 * s).max(260.0 * s);
    let left = (area.x + (area.width - column) * 0.5).round();
    let mut y = area.y + 30.0 * s - scroll;
    let mut g = PageGeom {
        content: area,
        ..PageGeom::default()
    };
    g.title = RectF::new(left, y, column * 0.6, 36.0 * s);
    let h = (30.0 * s).round();
    let clear_w = (width_of(captions.1) + 28.0 * s).round();
    let open_w = (width_of(captions.0) + 44.0 * s).round();
    g.clear_all = RectF::new(left + column - clear_w, y + 4.0 * s, clear_w, h);
    g.open_folder = RectF::new(g.clear_all.x - 8.0 * s - open_w, y + 4.0 * s, open_w, h);
    y += 38.0 * s;
    g.summary = RectF::new(left, y, column, 20.0 * s);
    y += 32.0 * s;
    g.search = RectF::new(left, y, column, (34.0 * s).round());
    y += 34.0 * s + 22.0 * s;
    let button = (BUTTON * s).round();
    let buttons_for = |rect: RectF, d: &Download| {
        let parts = parts_of(d);
        let mut x = rect.right() - 16.0 * s;
        let cy = rect.center_y();
        let mut out: Vec<(Part, RectF)> = parts
            .iter()
            .rev()
            .map(|&p| {
                x -= button;
                let r = RectF::new(x, (cy - button * 0.5).round(), button, button);
                x -= 6.0 * s;
                (p, r)
            })
            .collect();
        out.reverse();
        out
    };
    let active: Vec<&&Download> = shown.iter().filter(|d| d.is_active()).collect();
    if !active.is_empty() {
        g.headings.push((None, RectF::new(left, y, column, 24.0 * s)));
        y += 30.0 * s;
        for d in active {
            let rect = RectF::new(left, y, column, (CARD_H * s).round());
            g.items.push((d.id, rect, buttons_for(rect, d)));
            y += rect.height + 12.0 * s;
        }
        y += 14.0 * s;
    }
    let mut last: Option<Day> = None;
    for d in shown.iter().filter(|d| !d.is_active()) {
        let day = day_of(d.finished.unwrap_or(d.started), now);
        if last != Some(day) {
            if last.is_some() {
                y += 12.0 * s;
            }
            g.headings.push((Some(day), RectF::new(left, y, column, 24.0 * s)));
            y += 30.0 * s;
            last = Some(day);
        }
        let rect = RectF::new(left, y, column, (ROW_H * s).round());
        g.items.push((d.id, rect, buttons_for(rect, d)));
        y += rect.height + 6.0 * s;
    }
    if shown.is_empty() {
        let e = RectF::new(left, y + 30.0 * s, column, 180.0 * s);
        g.empty = Some(e);
        y = e.bottom();
    }
    g.height = y + scroll - area.y + 40.0 * s;
    g
}

impl PageGeom {
    pub(super) fn hit(&self, x: f32, y: f32) -> Option<PageItem> {
        if !self.content.contains(x, y) {
            return None;
        }
        if self.open_folder.contains(x, y) {
            return Some(PageItem::OpenFolder);
        }
        if self.clear_all.contains(x, y) {
            return Some(PageItem::ClearAll);
        }
        if self.search.contains(x, y) {
            return Some(PageItem::Search);
        }
        for (id, rect, parts) in &self.items {
            if !rect.contains(x, y) {
                continue;
            }
            let part = parts
                .iter()
                .find(|(_, r)| r.contains(x, y))
                .map_or(Part::Body, |(p, _)| *p);
            return Some(PageItem::Item(*id, part));
        }
        None
    }
}

fn part_glyph(part: Part) -> char {
    match part {
        Part::Pause => cup::PAUSE_FILL,
        Part::Cancel => cup::XMARK,
        Part::Show => cup::FOLDER,
        Part::Retry => cup::ARROW_CLOCKWISE,
        Part::Copy => cup::DOC_ON_DOC,
        Part::Remove => cup::TRASH,
        Part::Body => cup::DOC,
    }
}

pub(super) struct PageView<'a> {
    pub items: &'a [&'a Download],
    pub all: &'a [Download],
    pub geom: &'a PageGeom,
    pub hovered: Option<PageItem>,
    pub search: &'a TextField,
    pub search_focused: bool,
    pub icons: &'a HashMap<String, IconBitmap>,
    pub strings: &'a SonariStrings,
}

impl Scene {
    pub(super) fn draw_downloads_page(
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
        let mut canvas = canvas.with_clip(mako_ui::canvas::ClipRect::from_rect_f(area));
        let mark = t.decimal_mark.chars().next().unwrap_or('.');
        let size = (Typography::BODY * s).round();
        let small = (Typography::FOOTNOTE * s).round();
        self.text.draw_text_in_rect(&mut canvas, t.downloads_title, g.title, FontFace::Semibold, (28.0 * s).round(), palette.primary);
        // What is coming, what came, and how much.
        let coming = view.all.iter().filter(|d| d.is_active()).count();
        let done = view.all.iter().filter(|d| d.state == DownloadState::Completed).count();
        let bytes: u64 = view.all.iter().filter(|d| d.state == DownloadState::Completed).map(|d| d.total.unwrap_or(d.received)).sum();
        let mut parts = Vec::new();
        if coming > 0 {
            parts.push(fill(t.downloads_summary_active, &[&coming]));
        }
        parts.push(fill(t.downloads_summary_done, &[&done]));
        if bytes > 0 {
            parts.push(format_size(bytes, mark));
        }
        self.text.draw_text_in_rect(&mut canvas, &parts.join(" \u{00B7} "), g.summary, FontFace::Regular, size, palette.secondary);
        for (item, rect, caption, glyph) in [
            (PageItem::OpenFolder, g.open_folder, t.downloads_open_folder, Some(cup::FOLDER)),
            (PageItem::ClearAll, g.clear_all, t.downloads_clear_all, None),
        ] {
            let over = view.hovered == Some(item);
            canvas.fill_rounded_rect(rect, (rect.height * 0.5).round(), with_alpha(palette.primary, if over { 0.13 } else { 0.07 }));
            let mut text = rect;
            if let Some(glyph) = glyph {
                let mask = self.glyphs.mask(glyph, (13.0 * s).round() as u32);
                canvas.blit_centered_mask(mask, rect.x + 18.0 * s, rect.center_y(), palette.blue);
                text = RectF::new(rect.x + 24.0 * s, rect.y, rect.width - 24.0 * s, rect.height);
            }
            self.text.draw_text_centered(&mut canvas, caption, text, FontFace::Regular, size, palette.primary);
        }
        draw_search_field(
            &mut canvas,
            &mut self.text,
            &mut self.icons,
            g.search,
            view.search,
            t.downloads_search,
            SearchFieldLook {
                focused: view.search_focused,
                ..SearchFieldLook::default()
            },
            palette,
            s,
        );
        for &(day, rect) in &g.headings {
            let title = match day {
                None => t.downloads_now,
                Some(Day::Today) => t.history_today,
                Some(Day::Yesterday) => t.history_yesterday,
                Some(Day::Earlier) => t.history_earlier,
            };
            self.text.draw_text_in_rect(&mut canvas, title, rect, FontFace::Semibold, (15.0 * s).round(), palette.primary);
        }
        if let Some(empty) = g.empty {
            let searching = !view.search.is_empty();
            let mask = self.glyphs.mask(cup::ARROW_DOWN_CIRCLE, (64.0 * s).round() as u32);
            canvas.blit_centered_mask(mask, empty.center_x(), empty.y + 50.0 * s, with_alpha(palette.blue, 0.85));
            let title = if searching { t.downloads_no_match } else { t.downloads_empty };
            self.text.draw_text_centered(&mut canvas, title, RectF::new(empty.x, empty.y + 100.0 * s, empty.width, 26.0 * s), FontFace::Semibold, (17.0 * s).round(), palette.primary);
            if !searching {
                self.text.draw_text_centered(&mut canvas, t.downloads_empty_detail, RectF::new(empty.x, empty.y + 130.0 * s, empty.width, 22.0 * s), FontFace::Regular, size, palette.secondary);
            }
        }
        for (id, rect, parts) in &g.items {
            if !canvas.is_visible(*rect) {
                continue;
            }
            let Some(d) = view.items.iter().find(|d| d.id == *id) else {
                continue;
            };
            let over = matches!(view.hovered, Some(PageItem::Item(k, _)) if k == *id);
            let card = d.is_active();
            let radius = (if card { 16.0 } else { 12.0 } * s).round();
            if card {
                canvas.draw_rounded_shadow(*rect, radius, 12.0 * s, 3.0 * s, 0x22_000000);
                canvas.fill_rounded_rect(*rect, radius, palette.card | 0xFF00_0000);
                canvas.stroke_rounded_rect_specular(*rect, radius, palette.card_rim, palette.card_rim_low);
            } else if over {
                canvas.fill_rounded_rect(*rect, radius, with_alpha(palette.primary, if dark { 0.08 } else { 0.05 }));
            }
            // The file's own icon, as Windows shows it, or a sheet for it.
            let side = (if card { 52.0 } else { 38.0 } * s).round();
            let icon = RectF::new(rect.x + 16.0 * s, (rect.center_y() - side * 0.5).round(), side, side);
            match view.icons.get(&d.path) {
                Some(bitmap) => canvas.blit_bitmap(bitmap, icon, 1.0),
                None => {
                    let sheet = RectF::new(icon.x + side * 0.14, icon.y, side * 0.72, side);
                    canvas.fill_rounded_rect(sheet, (5.0 * s).round(), if dark { 0xFF_48484C } else { 0xFF_FFFFFF });
                    canvas.stroke_rounded_rect_specular(sheet, (5.0 * s).round(), palette.card_rim, palette.card_rim_low);
                    let mask = self.glyphs.mask(cup::ARROW_DOWN_CIRCLE, (side * 0.32).round() as u32);
                    canvas.blit_centered_mask(mask, sheet.center_x(), sheet.center_y(), palette.blue);
                }
            }
            let x = icon.right() + 16.0 * s;
            let buttons_x = parts.first().map_or(rect.right() - 16.0 * s, |(_, r)| r.x);
            let room = (buttons_x - x - 12.0 * s).max(4.0);
            let name_y = if card { rect.y + 16.0 * s } else { rect.y + 11.0 * s };
            let done = d.state == DownloadState::Completed;
            self.text.draw_text_in_rect(
                &mut canvas,
                &d.name,
                RectF::new(x, name_y, room, 22.0 * s),
                FontFace::Semibold,
                (if card { 15.0 } else { 13.5 } * s).round(),
                if done || card { palette.primary } else { palette.secondary },
            );
            let site = display_address(&d.url);
            if card {
                self.text.draw_text_in_rect(&mut canvas, &site, RectF::new(x, name_y + 22.0 * s, room, 18.0 * s), FontFace::Regular, small, palette.secondary);
                let bar = RectF::new(x, name_y + 46.0 * s, room, (6.0 * s).round());
                canvas.fill_rounded_rect(bar, bar.height * 0.5, with_alpha(palette.primary, 0.10));
                if let Some(f) = d.fraction() {
                    let w = (bar.width * f).max(bar.height);
                    canvas.fill_rounded_gradient(RectF::new(bar.x, bar.y, w, bar.height), bar.height * 0.5, with_alpha(palette.blue, 0.85), palette.blue);
                }
                let mut line = status(d, t);
                if d.state == DownloadState::InProgress && d.speed > 1.0 {
                    let speed = fill(t.download_speed, &[&format_size(d.speed as u64, mark)]);
                    line = match (d.total, d.remaining_secs()) {
                        (Some(total), Some(left)) => format!(
                            "{} \u{2014} {speed} \u{2014} {}",
                            fill(t.download_progress_open, &[&format_size(d.received, mark), &format_size(total, mark)]),
                            fill(t.download_remaining, &[&duration(left, t)]),
                        ),
                        // `status` says how fast already.
                        _ => line,
                    };
                }
                self.text.draw_text_in_rect(&mut canvas, &line, RectF::new(x, bar.bottom() + 6.0 * s, room, 18.0 * s), FontFace::Regular, small, palette.secondary);
            } else {
                let failed = matches!(d.state, DownloadState::Interrupted);
                let line = if site.is_empty() { status(d, t) } else { format!("{} \u{00B7} {site}", status(d, t)) };
                self.text.draw_text_in_rect(
                    &mut canvas,
                    &line,
                    RectF::new(x, name_y + 22.0 * s, room, 18.0 * s),
                    FontFace::Regular,
                    small,
                    if failed { palette.destructive } else { palette.secondary },
                );
            }
            // Its buttons: always on a card, under the pointer on a line.
            if card || over {
                for &(part, r) in parts {
                    let lit = view.hovered == Some(PageItem::Item(*id, part));
                    canvas.fill_rounded_rect(r, (r.height * 0.5).round(), with_alpha(palette.primary, if lit { 0.16 } else { 0.07 }));
                    let mask = self.glyphs.mask(part_glyph(part), (12.0 * s).round() as u32);
                    let ink = if part == Part::Cancel || part == Part::Remove { palette.secondary } else { palette.primary };
                    canvas.blit_centered_mask(mask, r.center_x(), r.center_y(), ink);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::sonari::downloads::Downloads;
    use shell_core::sonari::settings::DownloadsKept;

    fn list() -> Downloads {
        let mut list = Downloads::default();
        let a = list.start("https://a.com/x.zip", r"C:\D\x.zip", Some(100), 0);
        list.finish(a, DownloadState::Completed, 1_000, DownloadsKept::Manually);
        let b = list.start("https://b.com/y.pdf", r"C:\D\y.pdf", Some(100), 0);
        list.finish(b, DownloadState::Interrupted, 200_000, DownloadsKept::Manually);
        list.start("https://c.com/mix.wav", r"C:\D\mix.wav", Some(100), 0);
        list
    }

    #[test]
    fn coming_files_are_cards_first_and_the_rest_go_by_day() {
        let l = list();
        let shown = matching(&l.items, "");
        let now = 200_100;
        let g = geometry(RectF::new(0.0, 52.0, 1200.0, 800.0), 1.0, &shown, now, 0.0, |t| t.len() as f32 * 7.0, ("Open", "Clear"));
        assert_eq!(g.items.len(), 3);
        assert_eq!(g.headings[0].0, None, "Downloading now first");
        assert!(g.items[0].1.height > g.items[1].1.height, "a card is taller than a line");
        assert_eq!(g.items[0].2.iter().map(|(p, _)| *p).collect::<Vec<_>>(), [Part::Pause, Part::Cancel]);
        let days: Vec<Option<Day>> = g.headings.iter().map(|(d, _)| *d).collect();
        assert_eq!(days, [None, Some(Day::Today), Some(Day::Earlier)]);
        let (id, rect, parts) = &g.items[1];
        let (part, button) = parts[0];
        assert_eq!(g.hit(button.center_x(), button.center_y()), Some(PageItem::Item(*id, part)));
        assert_eq!(g.hit(rect.x + 30.0, rect.center_y()), Some(PageItem::Item(*id, Part::Body)));
        assert_eq!(g.hit(g.clear_all.center_x(), g.clear_all.center_y()), Some(PageItem::ClearAll));
        assert!(g.empty.is_none());
    }

    #[test]
    fn search_narrows_the_list_and_an_empty_one_says_so() {
        let l = list();
        assert_eq!(matching(&l.items, "pdf").len(), 1);
        assert_eq!(matching(&l.items, "c.com mix").len(), 1);
        let none = matching(&l.items, "nothing");
        let g = geometry(RectF::new(0.0, 0.0, 900.0, 700.0), 1.0, &none, 0, 0.0, |_| 40.0, ("a", "b"));
        assert!(g.empty.is_some() && g.items.is_empty());
        assert_eq!(day_of(10, 86_400 + 5), Day::Yesterday);
    }
}
