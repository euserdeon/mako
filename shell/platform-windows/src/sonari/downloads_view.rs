//! The Downloads popover, one of Mako's menus. Each file comes with its own icon and a line on how
//! far it is, how fast and how long it still takes. A ring round the button at the line's end
//! shows its progress; its buttons pause it, go on with it, cancel it, ask for it again or show it
//! in its folder. Clear empties the list, and the foot opens the Downloads page. It is drawn into
//! the layer above the page, under the toolbar's Downloads button.

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::text::FontFace;
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use shell_core::i18n::fill;
use shell_core::sonari::downloads::{Download, DownloadState, Stopped, format_size};
use shell_core::{IconBitmap, SonariStrings};

use super::menu_look::{self, Pill};
use super::scene::Scene;

/// Lines the popover shows at most.
pub(super) const MOST_ROWS: usize = 7;
const WIDTH: f32 = 388.0;
const HEADER_H: f32 = 38.0;
const ROW_H: f32 = 52.0;
const FOOT_H: f32 = 34.0;
const ACTION: f32 = 26.0;
const SHADOW: f32 = super::glass::SHADOW_PAD;

/// What can be done with a file: by a button of its line, or by its menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    /// The line itself: a file that is in opens.
    Body,
    Open,
    Pause,
    /// Goes on from where it is.
    Resume,
    Cancel,
    Show,
    /// Asks for it again from its start.
    Retry,
    Copy,
    Remove,
    /// Opens it once it is in, or no longer.
    OpenDone,
    Trash,
}

impl Part {
    /// The button now where this one was, `parts` being the line's: under a pointer that did not
    /// move, Resume takes the place of Pause.
    pub(super) fn now_among(self, parts: impl Iterator<Item = Self> + Clone) -> Self {
        const GOES_ON: &[Part] = &[Part::Pause, Part::Resume, Part::Retry];
        const ENDS: &[Part] = &[Part::Cancel, Part::Remove, Part::Show];
        if parts.clone().any(|part| part == self) {
            return self;
        }
        let place = [GOES_ON, ENDS].into_iter().find(|place| place.contains(&self));
        place.and_then(|place| parts.clone().find(|part| place.contains(part))).unwrap_or(Part::Body)
    }
}

/// The buttons of a file's line, by how it is now.
pub(super) fn parts_of(d: &Download) -> Vec<Part> {
    match d.state {
        DownloadState::InProgress => vec![Part::Pause, Part::Cancel],
        DownloadState::Paused => vec![Part::Resume, Part::Cancel],
        DownloadState::Completed if !d.missing => vec![Part::Show],
        _ if d.can_go_on() => vec![Part::Resume, Part::Remove],
        _ if d.can_retry() => vec![Part::Retry, Part::Remove],
        _ => vec![Part::Remove],
    }
}

/// What Enter does with a file: opens it when it is in, else what goes on with it.
pub(super) fn main_part(d: &Download) -> Option<Part> {
    let first = parts_of(d).into_iter().next();
    first.map(|part| if part == Part::Show { Part::Open } else { part }).filter(|part| *part != Part::Remove)
}

/// The glyph of a button and its size, in DIPs.
pub(super) fn glyph(part: Part) -> (char, f32) {
    match part {
        Part::Pause => (cup::PAUSE_FILL, 12.0),
        Part::Resume => (cup::PLAY_FILL, 12.0),
        Part::Cancel | Part::Remove => (cup::XMARK, 10.0),
        Part::Show => (cup::FOLDER, 14.0),
        Part::Retry => (cup::ARROW_CLOCKWISE, 14.0),
        Part::Copy => (cup::DOC_ON_DOC, 12.0),
        Part::Trash => (cup::TRASH, 12.0),
        Part::Body | Part::Open | Part::OpenDone => (cup::DOC, 12.0),
    }
}

/// A file as laid out: its number, its card or line, and its buttons.
pub(super) type Shown = (u64, RectF, Vec<(Part, RectF)>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DownloadHit {
    Clear,
    /// The foot: the Downloads page.
    ShowAll,
    /// A file, by its number, and which part of its line.
    Item(u64, Part),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct PopoverGeom {
    pub panel: RectF,
    pub canvas: RectF,
    pub clear: RectF,
    pub rows: Vec<Shown>,
    pub foot: RectF,
}

impl PopoverGeom {
    pub(super) fn hit(&self, x: f32, y: f32) -> Option<DownloadHit> {
        if self.clear.contains(x, y) {
            return Some(DownloadHit::Clear);
        }
        if self.foot.contains(x, y) {
            return Some(DownloadHit::ShowAll);
        }
        let (id, _, parts) = self.rows.iter().find(|(_, row, _)| row.contains(x, y))?;
        let part = parts.iter().find(|(_, r)| r.contains(x, y)).map_or(Part::Body, |(part, _)| *part);
        Some(DownloadHit::Item(*id, part))
    }

    /// What `hit` is now that the files changed: `None` when its line is gone.
    pub(super) fn still(&self, hit: DownloadHit) -> Option<DownloadHit> {
        let DownloadHit::Item(id, part) = hit else {
            return Some(hit);
        };
        still_among(&self.rows, id, part).map(|part| DownloadHit::Item(id, part))
    }

    /// The line after `id`, or before it: the first or the last with none chosen.
    pub(super) fn next_line(&self, id: Option<u64>, down: bool) -> Option<DownloadHit> {
        let last = self.rows.len().checked_sub(1)?;
        let at = id.and_then(|id| self.rows.iter().position(|(n, ..)| *n == id));
        let next = match (at, down) {
            (Some(at), true) => (at + 1).min(last),
            (Some(at), false) => at.saturating_sub(1),
            (None, true) => 0,
            (None, false) => last,
        };
        Some(DownloadHit::Item(self.rows[next].0, Part::Body))
    }

    /// What Tab goes to after `from`, round and round.
    pub(super) fn next(&self, from: Option<DownloadHit>, forward: bool) -> Option<DownloadHit> {
        let mut stops = Vec::new();
        for (id, _, parts) in &self.rows {
            stops.push(DownloadHit::Item(*id, Part::Body));
            stops.extend(parts.iter().map(|(part, _)| DownloadHit::Item(*id, *part)));
        }
        stops.extend([DownloadHit::ShowAll, DownloadHit::Clear]);
        let at = from.and_then(|from| stops.iter().position(|stop| *stop == from));
        let next = match (at, forward) {
            (Some(at), true) => (at + 1) % stops.len(),
            (Some(at), false) => (at + stops.len() - 1) % stops.len(),
            (None, true) => 0,
            (None, false) => stops.len() - 1,
        };
        stops.get(next).copied()
    }
}

/// What `part` of the file `id` is now in `lines`: `None` when its line is gone.
pub(super) fn still_among(lines: &[Shown], id: u64, part: Part) -> Option<Part> {
    let (.., parts) = lines.iter().find(|(n, ..)| *n == id)?;
    Some(part.now_among(parts.iter().map(|(part, _)| *part)))
}

/// Hangs under `button`, its right edge on the button's, inside the window.
pub(super) fn geometry(button: RectF, window_w: f32, s: f32, items: &[Download]) -> PopoverGeom {
    let width = (WIDTH * s).round().min(window_w - 16.0 * s);
    let x = (button.right() + 8.0 * s - width).clamp(8.0 * s, (window_w - width - 8.0 * s).max(8.0 * s)).round();
    let top = (button.bottom() + 8.0 * s).round();
    let (_, inset, _) = menu_look::radii(s);
    let header = (HEADER_H * s).round();
    let row_h = (ROW_H * s).round();
    let side = (ACTION * s).round();
    let rows: Vec<Shown> = items
        .iter()
        .take(MOST_ROWS)
        .enumerate()
        .map(|(n, d)| {
            let row = RectF::new(x + inset, top + header + row_h * n as f32, width - inset * 2.0, row_h);
            let parts = parts_of(d);
            let count = parts.len();
            let place = |k: usize| {
                let from_end = (count - k) as f32;
                let left = row.right() - 10.0 * s - side * from_end - 4.0 * s * (from_end - 1.0);
                RectF::new(left.round(), (row.center_y() - side * 0.5).round(), side, side)
            };
            (d.id, row, parts.into_iter().enumerate().map(|(k, part)| (part, place(k))).collect())
        })
        .collect();
    let lines = row_h * rows.len().max(1) as f32;
    let foot_h = (FOOT_H * s).round();
    let foot = RectF::new(x + inset, top + header + lines, width - inset * 2.0, foot_h);
    let height = header + lines + foot_h + inset;
    let panel = RectF::new(x, top, width, height);
    let clear_h = (24.0 * s).round();
    let clear_w = (64.0 * s).round();
    let clear = RectF::new(panel.right() - inset - 6.0 * s - clear_w, (top + (header - clear_h) * 0.5 + 2.0 * s).round(), clear_w, clear_h);
    let pad = (SHADOW * s).round();
    PopoverGeom {
        panel,
        canvas: RectF::new(panel.x - pad, panel.y - pad * 0.5, panel.width + pad * 2.0, panel.height + pad * 1.5),
        clear,
        rows,
        foot,
    }
}

/// How long is left, as a browser says it.
pub(super) fn duration(secs: u64, t: &SonariStrings) -> String {
    if secs < 60 {
        fill(t.download_seconds, &[&secs.max(1)])
    } else if secs < 3600 {
        fill(t.download_minutes, &[&secs.div_ceil(60)])
    } else {
        fill(t.download_hours, &[&(secs / 3600), &((secs % 3600) / 60)])
    }
}

/// The line under a file's name.
pub(super) fn status(d: &Download, t: &SonariStrings) -> String {
    let mark = t.decimal_mark.chars().next().unwrap_or('.');
    let got = format_size(d.received, mark);
    let total = d.total.map(|n| format_size(n, mark));
    let size = || total.as_ref().map_or(got.clone(), |total| fill(t.download_progress_open, &[&got, total]));
    match d.state {
        // Nothing of it yet: it was just asked for.
        DownloadState::InProgress if d.received == 0 => t.download_starting.to_string(),
        DownloadState::InProgress => {
            let line = match (&total, d.remaining_secs()) {
                (Some(total), Some(left)) => fill(t.download_progress, &[&got, total, &duration(left, t)]),
                (Some(total), None) => fill(t.download_progress_open, &[&got, total]),
                (None, _) => fill(t.download_got, &[&got]),
            };
            if d.speed >= 1.0 {
                let speed = fill(t.download_speed, &[&format_size(d.speed as u64, mark)]);
                format!("{speed} \u{00B7} {line}")
            } else {
                line
            }
        }
        DownloadState::Paused => format!("{} \u{2014} {}", t.download_paused, size()),
        // What is there already matters while it can go on from there.
        DownloadState::Interrupted if d.can_go_on() => format!("{} \u{2014} {}", reason(d.why, t), size()),
        DownloadState::Interrupted => reason(d.why, t).to_string(),
        DownloadState::Completed if d.missing => t.download_missing.to_string(),
        DownloadState::Canceled => t.download_canceled.to_string(),
        DownloadState::Completed => format_size(d.total.unwrap_or(d.received), mark),
    }
}

/// Whether something went wrong with a file. One that stopped as Sonari closed, and goes on from
/// there, only waits.
pub(super) fn is_failed(d: &Download) -> bool {
    d.state == DownloadState::Interrupted && !(d.why == Stopped::Closed && d.can_go_on())
}

const fn reason(why: Stopped, t: &SonariStrings) -> &'static str {
    match why {
        Stopped::Unknown => t.download_failed,
        Stopped::Connection => t.download_lost,
        Stopped::Space => t.download_no_space,
        Stopped::Permission => t.download_no_permission,
        Stopped::Refused => t.download_refused,
        Stopped::Blocked => t.download_blocked,
        Stopped::Closed => t.download_closed,
    }
}

/// Where the ring's arc starts and ends. A file of unknown size has a short arc that turns as its
/// bytes come in: it moves only when something arrives, so it never asks for a frame of its own.
fn arc(d: &Download) -> (f32, f32) {
    match d.fraction() {
        Some(done) => (0.0, done.clamp(0.0, 1.0)),
        None => {
            let turn = (d.received / (512 * 1024)) as f32 * 0.07 % 1.0;
            (turn, turn + 0.28)
        }
    }
}

/// The extension a file's icon is looked up by.
pub(super) fn extension(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(_, ext)| ext)
}

impl Scene {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_downloads(
        &mut self,
        pixels: &mut [u32],
        geom: &PopoverGeom,
        items: &[Download],
        icons: &[Option<IconBitmap>],
        hovered: Option<DownloadHit>,
        pill: &Pill,
        strings: &SonariStrings,
        palette: &Palette,
        dark: bool,
        s: f32,
    ) {
        let (w, h) = (geom.canvas.width as usize, geom.canvas.height as usize);
        pixels.fill(0);
        let mut canvas = Canvas::new(pixels, w, h);
        let shift = |r: RectF| RectF::new(r.x - geom.canvas.x, r.y - geom.canvas.y, r.width, r.height);
        let panel = shift(geom.panel);
        let (_, inset, pill_radius) = menu_look::radii(s);
        pill.draw(&mut canvas, pill_radius, palette.blue);
        let body = (Typography::BODY * s).round();
        let small = (Typography::FOOTNOTE * s).round();
        let header = RectF::new(panel.x + inset + 10.0 * s, panel.y + 2.0 * s, panel.width - inset * 2.0 - 20.0 * s, (HEADER_H * s).round());
        self.text.draw_text_in_rect(&mut canvas, strings.downloads_title, header, FontFace::Semibold, body, palette.primary);
        let clear = shift(geom.clear);
        let can_clear = items.iter().any(|d| !d.is_active());
        if hovered == Some(DownloadHit::Clear) && can_clear {
            canvas.fill_rounded_rect(clear, (clear.height * 0.5).round(), with_alpha(palette.primary, 0.14));
        }
        self.text.draw_text_centered(
            &mut canvas,
            strings.downloads_clear,
            clear,
            FontFace::Regular,
            small,
            if can_clear { palette.primary } else { with_alpha(palette.secondary, 0.5) },
        );
        for (n, (item, (id, row, parts))) in items.iter().zip(&geom.rows).enumerate() {
            let row = shift(*row);
            let side = (32.0 * s).round();
            let icon = RectF::new(row.x + 10.0 * s, (row.center_y() - side * 0.5).round(), side, side);
            match icons.get(n).and_then(Option::as_ref) {
                Some(picture) => canvas.blit_bitmap(picture, icon, if item.state == DownloadState::Completed && !item.missing { 1.0 } else { 0.7 }),
                None => {
                    // A sheet for the file, as Finder shows a document.
                    let sheet = RectF::new(icon.x + 3.0 * s, icon.y, icon.width - 6.0 * s, icon.height);
                    canvas.fill_rounded_rect(sheet, (4.0 * s).round(), if dark { 0xFF_48484C } else { 0xFF_FFFFFF });
                    canvas.stroke_rounded_rect_specular(sheet, (4.0 * s).round(), palette.card_rim, palette.card_rim_low);
                    let mask = self.glyphs.mask(cup::DOC, (14.0 * s).round() as u32);
                    canvas.blit_centered_mask(mask, sheet.center_x(), sheet.center_y(), with_alpha(palette.blue, 0.85));
                }
            }
            let x = icon.right() + 10.0 * s;
            let room = (parts.first().map_or(row.right(), |(_, r)| shift(*r).x) - x - 10.0 * s).max(4.0);
            let name = RectF::new(x, row.y + 8.0 * s, room, 18.0 * s);
            self.text.draw_text_in_rect(&mut canvas, &item.name, name, FontFace::Regular, body, pill.ink(row, palette.primary));
            let failed = is_failed(item);
            let line = RectF::new(x, row.y + 27.0 * s, room, 16.0 * s);
            let tone = if failed { palette.destructive } else { palette.secondary };
            self.text.draw_text_in_rect(&mut canvas, &status(item, strings), line, FontFace::Regular, small, pill.ink(row, tone));
            let on_pill = pill.over(row);
            for &(part, place) in parts {
                let place = shift(place);
                let (cx, cy) = (place.center_x(), place.center_y());
                if hovered == Some(DownloadHit::Item(*id, part)) {
                    let tint = if on_pill > 0.5 { with_alpha(0xFF_FFFFFF, 0.24) } else { with_alpha(palette.primary, 0.10) };
                    canvas.fill_circle(cx, cy, place.width * 0.5, tint);
                }
                if part == Part::Cancel {
                    let ring = place.width * 0.5 - 1.5 * s;
                    let thick = (2.0 * s).max(1.5);
                    // Not through the pill's ink, which would make it as white as the part done.
                    let track = if on_pill > 0.5 { with_alpha(0xFF_FFFFFF, 0.28) } else { with_alpha(palette.primary, 0.14) };
                    super::marks::ring(&mut canvas, cx, cy, ring, thick, 0.0, 1.0, track);
                    let (from, to) = arc(item);
                    let fill = match item.state {
                        // It stands still: grey, as Safari's.
                        DownloadState::Paused => pill.ink(row, with_alpha(palette.primary, 0.45)),
                        _ if on_pill > 0.5 => 0xFF_FFFFFF,
                        _ => palette.blue,
                    };
                    super::marks::ring(&mut canvas, cx, cy, ring, thick, from, to, fill);
                }
                let (glyph, size) = glyph(part);
                let mask = self.glyphs.mask(glyph, (size * s).round() as u32);
                canvas.blit_centered_mask(mask, cx, cy, pill.ink(row, with_alpha(palette.primary, 0.65)));
            }
        }
        let foot = shift(geom.foot);
        let line = RectF::new(foot.x + 10.0 * s, foot.y, foot.width - 20.0 * s, (0.5 * s).max(1.0));
        canvas.fill_rounded_rect(line, 0.0, with_alpha(palette.primary, 0.10));
        // Not blue: on glass that is lost over a colour.
        let ink = pill.ink(foot, palette.primary);
        self.text.draw_text_centered(&mut canvas, strings.menu_show_downloads, foot, FontFace::Regular, small, ink);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;
    use shell_core::sonari::downloads::Downloads;

    #[test]
    fn a_line_says_how_far_and_how_long_in_the_language() {
        let t = sonari_strings_in(Language::PtBr);
        let mut list = Downloads::default();
        let id = list.start("u", r"C:\D\mix.wav", Some(124_000_000), 0);
        let d = list.get_mut(id).unwrap();
        d.sample(10_000_000, 0.0);
        d.sample(20_600_000, 1.0);
        let speed = fill(t.download_speed, &[&format_size(d.speed as u64, ',')]);
        assert_eq!(status(d, t), format!("{speed} \u{00B7} 20,6 MB de 124 MB \u{2014} 10 s restantes"), "how fast, then how far");
        d.state = DownloadState::Interrupted;
        d.why = Stopped::Connection;
        assert_eq!(status(d, t), "Conexão perdida \u{2014} 20,6 MB de 124 MB");
        assert!(is_failed(d));
        d.live = false;
        assert_eq!(status(d, t), "Conexão perdida");
        assert_eq!(parts_of(d), [Part::Remove], "no address to ask again");
        // In parts, it goes on another day, and nothing went wrong when Sonari only closed.
        (d.kept, d.why) = (true, Stopped::Closed);
        assert_eq!(status(d, t), "Parou quando o Sonari fechou \u{2014} 20,6 MB de 124 MB");
        assert_eq!((parts_of(d), is_failed(d)), (vec![Part::Resume, Part::Remove], false));
        d.kept = false;
        assert!(is_failed(d));
        d.state = DownloadState::Paused;
        assert_eq!(status(d, t), "Pausado \u{2014} 20,6 MB de 124 MB");
        d.state = DownloadState::Completed;
        assert_eq!(status(d, t), "124 MB");
        assert_eq!(duration(3_700, t), "1 h 1 min");
        assert_eq!(duration(61, t), "2 min");
    }

    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows sonari_downloads_snapshot -- --ignored`
    #[test]
    #[ignore]
    fn sonari_downloads_snapshot() {
        use crate::finder_fonts::Win32FontSource;
        use shell_core::sonari::settings::DownloadsKept;
        use shell_ports::FontSourcePort;
        let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let t = sonari_strings_in(Language::PtBr);
        let mut list = Downloads::default();
        let done = list.start("u", r"C:\D\relatorio-final.pdf", Some(2_400_000), 0);
        list.finish(done, DownloadState::Completed, 1, DownloadsKept::Manually);
        let failed = list.start("https://a.com/i", r"C:\D\instalador.exe", Some(80_000_000), 0);
        list.get_mut(failed).unwrap().sample(31_000_000, 0.0);
        list.interrupt(failed, Stopped::Connection, true, 1);
        let canceled = list.start("https://a.com/p", r"C:\D\Phi_2.22.1_1127.dmg", Some(396_021_168), 0);
        list.finish(canceled, DownloadState::Canceled, 1, DownloadsKept::Manually);
        let paused = list.start("https://a.com/v", r"C:\D\ferias.mp4", Some(900_000_000), 0);
        list.get_mut(paused).unwrap().sample(410_000_000, 0.0);
        list.pause(paused);
        let id = list.start("u", r"C:\D\00_MIX_COMPLETO_TODAS_FALAS-enhanced-v2.wav", Some(124_000_000), 0);
        let d = list.get_mut(id).unwrap();
        d.sample(10_300_000, 0.0);
        d.sample(20_600_000, 1.0);
        for (dark, scale) in [(false, 1.0), (true, 1.0), (true, 2.0)] {
            let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
            let button = RectF::new(560.0 * scale, 11.0 * scale, 30.0 * scale, 30.0 * scale);
            let g = geometry(button, 640.0 * scale, scale, &list.items);
            let (w, h) = (g.canvas.width as usize, g.canvas.height as usize);
            let mut px = vec![0u32; w * h];
            let palette = super::super::glass_layer::inks(Palette::from_appearance(&shell_core::Appearance::default(), dark));
            let mut pill = Pill::default();
            let row = g.rows[2].1;
            pill.aim(Some(RectF::new(row.x - g.canvas.x, row.y - g.canvas.y, row.width, row.height)), false);
            scene.draw_downloads(&mut px, &g, &list.items, &[], Some(DownloadHit::Item(g.rows[2].0, Part::Retry)), &pill, t, &palette, dark, scale);
            let glass = super::super::glass::panel_glass(g.panel, g.canvas, menu_look::radii(scale).0);
            let rgb = super::super::glass_layer::picture(&px, (w, h), glass, dark, scale);
            let name = format!("sonari-downloads-{}-{}x.png", if dark { "dark" } else { "light" }, scale);
            std::fs::write(dir.join(name), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
        }
    }

    #[test]
    fn the_popover_hangs_under_its_button_inside_the_window() {
        let button = RectF::new(1100.0, 11.0, 30.0, 30.0);
        let mut list = Downloads::default();
        for n in 0..9 {
            list.start("https://a.com/", &format!("C:/dl/{n}"), None, n);
        }
        let g = geometry(button, 1200.0, 1.0, &list.items);
        assert_eq!(g.rows.len(), MOST_ROWS);
        assert!(g.panel.right() <= 1200.0 && g.panel.y > button.bottom() && g.foot.bottom() < g.panel.bottom());
        let (id, row, parts) = &g.rows[2];
        assert_eq!(parts.iter().map(|(p, _)| *p).collect::<Vec<_>>(), [Part::Pause, Part::Cancel]);
        assert!(parts[0].1.right() < parts[1].1.x && parts[1].1.right() < row.right());
        for (part, r) in parts {
            assert_eq!(g.hit(r.center_x(), r.center_y()), Some(DownloadHit::Item(*id, *part)));
        }
        assert_eq!(g.hit(row.x + 40.0, row.center_y()), Some(DownloadHit::Item(*id, Part::Body)));
        assert_eq!(g.hit(g.clear.center_x(), g.clear.center_y()), Some(DownloadHit::Clear));
        assert_eq!(g.hit(g.foot.center_x(), g.foot.center_y()), Some(DownloadHit::ShowAll));
    }

    #[test]
    fn a_file_offers_what_can_be_done_with_it_now() {
        let mut list = Downloads::default();
        let id = list.start("https://a.com/a.dmg", "C:/dl/a.dmg", Some(100), 1);
        let at = |list: &Downloads| (parts_of(list.get(id).unwrap()), main_part(list.get(id).unwrap()));
        assert_eq!(at(&list), (vec![Part::Pause, Part::Cancel], Some(Part::Pause)));
        list.pause(id);
        assert_eq!(at(&list), (vec![Part::Resume, Part::Cancel], Some(Part::Resume)));
        list.interrupt(id, Stopped::Connection, true, 2);
        assert_eq!(at(&list).0, [Part::Resume, Part::Remove]);
        list.interrupt(id, Stopped::Refused, false, 2);
        assert_eq!(at(&list).0, [Part::Retry, Part::Remove]);
        // Canceled there is no file: its folder is not offered.
        list.finish(id, DownloadState::Canceled, 3, shell_core::sonari::settings::DownloadsKept::Manually);
        assert_eq!(at(&list), (vec![Part::Retry, Part::Remove], Some(Part::Retry)));
        list.finish(id, DownloadState::Completed, 3, shell_core::sonari::settings::DownloadsKept::Manually);
        assert_eq!(at(&list), (vec![Part::Show], Some(Part::Open)));
        list.look_for_files(|_| false);
        assert_eq!(at(&list).0, [Part::Retry, Part::Remove], "moved or deleted");
        list.get_mut(id).unwrap().url = "blob:https://a.com/1".into();
        assert_eq!(at(&list), (vec![Part::Remove], None), "what a page made cannot be asked for again");
    }

    #[test]
    fn the_button_under_the_pointer_stays_lit_when_it_changes() {
        let mut list = Downloads::default();
        let id = list.start("https://a.com/a.dmg", "C:/dl/a.dmg", Some(100), 1);
        let shown = |list: &Downloads| geometry(RectF::new(500.0, 11.0, 30.0, 30.0), 600.0, 1.0, &list.items);
        let item = |part| DownloadHit::Item(id, part);
        list.pause(id);
        assert_eq!(shown(&list).still(item(Part::Pause)), Some(item(Part::Resume)));
        assert_eq!(shown(&list).still(item(Part::Cancel)), Some(item(Part::Cancel)));
        list.finish(id, DownloadState::Canceled, 3, shell_core::sonari::settings::DownloadsKept::Manually);
        assert_eq!(shown(&list).still(item(Part::Resume)), Some(item(Part::Retry)));
        assert_eq!(shown(&list).still(item(Part::Cancel)), Some(item(Part::Remove)));
        list.finish(id, DownloadState::Completed, 3, shell_core::sonari::settings::DownloadsKept::Manually);
        assert_eq!(shown(&list).still(item(Part::Pause)), Some(item(Part::Body)), "nothing there now");
        assert_eq!(shown(&list).still(DownloadHit::Clear), Some(DownloadHit::Clear));
        assert_eq!(shown(&list).still(DownloadHit::Item(id + 1, Part::Body)), None);
    }

    #[test]
    fn the_keyboard_goes_through_the_popover() {
        let mut list = Downloads::default();
        let old = list.start("https://a.com/", "C:/dl/a", None, 1);
        let new = list.start("https://a.com/", "C:/dl/b", None, 2);
        list.finish(old, DownloadState::Completed, 3, shell_core::sonari::settings::DownloadsKept::Manually);
        let g = geometry(RectF::new(500.0, 11.0, 30.0, 30.0), 600.0, 1.0, &list.items);
        let line = |id| Some(DownloadHit::Item(id, Part::Body));
        assert_eq!((g.next_line(None, true), g.next_line(Some(new), true), g.next_line(Some(old), true)), (line(new), line(old), line(old)));
        assert_eq!((g.next_line(None, false), g.next_line(Some(old), false)), (line(old), line(new)));
        let mut seen = vec![g.next(None, true).unwrap()];
        while let Some(next) = g.next(seen.last().copied(), true).filter(|next| *next != seen[0]) {
            assert_eq!(g.next(Some(next), false), seen.last().copied());
            seen.push(next);
        }
        let item = |id, part| DownloadHit::Item(id, part);
        assert_eq!(
            seen,
            [item(new, Part::Body), item(new, Part::Pause), item(new, Part::Cancel), item(old, Part::Body), item(old, Part::Show), DownloadHit::ShowAll, DownloadHit::Clear]
        );
    }
}
