//! The Downloads popover, one of Mako's menus. Each file comes with its own icon and a line on how
//! far it is, how fast and how long it still takes. A ring round the button at the line's end
//! shows its progress; the button stops, resumes or shows the file in its folder. Clear empties
//! the list. It is drawn into the layer above the page, under the toolbar's Downloads button.

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::text::FontFace;
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use shell_core::i18n::fill;
use shell_core::sonari::downloads::{Download, DownloadState, format_size};
use shell_core::{IconBitmap, SonariStrings};

use super::menu_look::{self, Pill};
use super::scene::Scene;

/// Lines the popover shows at most.
pub(super) const MOST_ROWS: usize = 7;
const WIDTH: f32 = 348.0;
const HEADER_H: f32 = 38.0;
const ROW_H: f32 = 52.0;
const ACTION: f32 = 26.0;
const SHADOW: f32 = super::glass::SHADOW_PAD;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DownloadHit {
    Clear,
    Row(usize),
    /// The button at a line's end: stop, resume, or show in the folder.
    Action(usize),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct PopoverGeom {
    pub panel: RectF,
    pub canvas: RectF,
    pub clear: RectF,
    pub rows: Vec<RectF>,
}

impl PopoverGeom {
    pub(super) fn action(&self, n: usize, s: f32) -> Option<RectF> {
        let row = self.rows.get(n)?;
        let side = (ACTION * s).round();
        Some(RectF::new((row.right() - 10.0 * s - side).round(), (row.center_y() - side * 0.5).round(), side, side))
    }

    pub(super) fn hit(&self, x: f32, y: f32, s: f32) -> Option<DownloadHit> {
        if self.clear.contains(x, y) {
            return Some(DownloadHit::Clear);
        }
        let n = self.rows.iter().position(|r| r.contains(x, y))?;
        if self.action(n, s).is_some_and(|r| r.contains(x, y)) {
            Some(DownloadHit::Action(n))
        } else {
            Some(DownloadHit::Row(n))
        }
    }
}

/// Hangs under `button`, its right edge on the button's, inside the window.
pub(super) fn geometry(button: RectF, window_w: f32, s: f32, count: usize) -> PopoverGeom {
    let width = (WIDTH * s).round().min(window_w - 16.0 * s);
    let x = (button.right() + 8.0 * s - width).clamp(8.0 * s, (window_w - width - 8.0 * s).max(8.0 * s)).round();
    let top = (button.bottom() + 8.0 * s).round();
    let (_, inset, _) = menu_look::radii(s);
    let header = (HEADER_H * s).round();
    let row_h = (ROW_H * s).round();
    let rows: Vec<RectF> = (0..count.min(MOST_ROWS))
        .map(|n| RectF::new(x + inset, top + header + row_h * n as f32, width - inset * 2.0, row_h))
        .collect();
    let height = header + row_h * rows.len().max(1) as f32 + inset;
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
    match d.state {
        DownloadState::InProgress => {
            let line = match (total, d.remaining_secs()) {
                (Some(total), Some(left)) => fill(t.download_progress, &[&got, &total, &duration(left, t)]),
                (Some(total), None) => fill(t.download_progress_open, &[&got, &total]),
                (None, _) => fill(t.download_got, &[&got]),
            };
            if d.speed >= 1.0 {
                let speed = fill(t.download_speed, &[&format_size(d.speed as u64, mark)]);
                format!("{speed} \u{00B7} {line}")
            } else {
                line
            }
        }
        DownloadState::Paused => {
            let size = total.map_or(got.clone(), |total| fill(t.download_progress_open, &[&got, &total]));
            format!("{} \u{2014} {size}", t.download_paused)
        }
        DownloadState::Interrupted => t.download_failed.to_string(),
        DownloadState::Canceled => t.download_canceled.to_string(),
        DownloadState::Completed => format_size(d.total.unwrap_or(d.received), mark),
    }
}

/// The glyph of a line's button.
fn action_glyph(d: &Download) -> char {
    match d.state {
        DownloadState::InProgress => cup::XMARK,
        DownloadState::Paused | DownloadState::Interrupted => cup::ARROW_CLOCKWISE,
        DownloadState::Canceled | DownloadState::Completed => cup::FOLDER,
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
        let (radius, inset, pill_radius) = menu_look::radii(s);
        super::glass::panel_shadow(&mut canvas, panel, radius, dark, s);
        canvas.fill_rounded_rect(panel, radius, super::glass::popover_fill(dark));
        canvas.stroke_rounded_rect_specular(panel, radius, palette.panel_rim, palette.panel_rim_low);
        pill.draw(&mut canvas, pill_radius, palette.blue);
        let body = (Typography::BODY * s).round();
        let small = (Typography::FOOTNOTE * s).round();
        let header = RectF::new(panel.x + inset + 10.0 * s, panel.y + 2.0 * s, panel.width - inset * 2.0 - 20.0 * s, (HEADER_H * s).round());
        self.text.draw_text_in_rect(&mut canvas, strings.downloads_title, header, FontFace::Semibold, body, palette.primary);
        let clear = shift(geom.clear);
        let can_clear = items.iter().any(|d| !d.is_active());
        if hovered == Some(DownloadHit::Clear) && can_clear {
            canvas.fill_rounded_rect(clear, (clear.height * 0.5).round(), with_alpha(palette.blue, 0.14));
        }
        self.text.draw_text_centered(
            &mut canvas,
            strings.downloads_clear,
            clear,
            FontFace::Regular,
            small,
            if can_clear { palette.blue } else { with_alpha(palette.secondary, 0.5) },
        );
        for (n, (item, &row)) in items.iter().zip(&geom.rows).enumerate() {
            let row = shift(row);
            let side = (32.0 * s).round();
            let icon = RectF::new(row.x + 10.0 * s, (row.center_y() - side * 0.5).round(), side, side);
            match icons.get(n).and_then(Option::as_ref) {
                Some(picture) => canvas.blit_bitmap(picture, icon, if item.is_active() { 0.7 } else { 1.0 }),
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
            let action = geom.action(n, s).map(shift).unwrap_or(row);
            let room = (action.x - x - 10.0 * s).max(4.0);
            let name = RectF::new(x, row.y + 8.0 * s, room, 18.0 * s);
            self.text.draw_text_in_rect(&mut canvas, &item.name, name, FontFace::Regular, body, pill.ink(row, palette.primary));
            let failed = matches!(item.state, DownloadState::Interrupted);
            let line = RectF::new(x, row.y + 27.0 * s, room, 16.0 * s);
            let tone = if failed { palette.destructive } else { palette.secondary };
            self.text.draw_text_in_rect(&mut canvas, &status(item, strings), line, FontFace::Regular, small, pill.ink(row, tone));
            let on_pill = pill.over(row);
            if matches!(hovered, Some(DownloadHit::Action(k)) if k == n) {
                let tint = if on_pill > 0.5 { with_alpha(0xFF_FFFFFF, 0.24) } else { with_alpha(palette.primary, 0.10) };
                canvas.fill_circle(action.center_x(), action.center_y(), action.width * 0.5, tint);
            }
            let (cx, cy) = (action.center_x(), action.center_y());
            let ring = action.width * 0.5 - 1.5 * s;
            let thick = (2.0 * s).max(1.5);
            if item.is_active() {
                let track = pill.ink(row, with_alpha(palette.primary, 0.14));
                super::marks::ring(&mut canvas, cx, cy, ring, thick, 0.0, 1.0, track);
                let (from, to) = arc(item);
                let fill = if on_pill > 0.5 { 0xFF_FFFFFF } else { palette.blue };
                super::marks::ring(&mut canvas, cx, cy, ring, thick, from, to, fill);
            }
            let glyph = action_glyph(item);
            let size = if item.is_active() { 10.0 } else { 14.0 };
            let mask = self.glyphs.mask(glyph, (size * s).round() as u32);
            canvas.blit_centered_mask(mask, cx, cy, pill.ink(row, with_alpha(palette.primary, 0.65)));
        }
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
        let failed = list.start("u", r"C:\D\instalador.exe", Some(80_000_000), 0);
        list.finish(failed, DownloadState::Interrupted, 1, DownloadsKept::Manually);
        let id = list.start("u", r"C:\D\00_MIX_COMPLETO_TODAS_FALAS-enhanced-v2.wav", Some(124_000_000), 0);
        let d = list.get_mut(id).unwrap();
        d.sample(10_300_000, 0.0);
        d.sample(20_600_000, 1.0);
        for (dark, scale) in [(false, 1.0), (true, 1.0), (true, 2.0)] {
            let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
            let button = RectF::new(560.0 * scale, 11.0 * scale, 30.0 * scale, 30.0 * scale);
            let g = geometry(button, 640.0 * scale, scale, list.items.len());
            let (w, h) = (g.canvas.width as usize, g.canvas.height as usize);
            let mut px = vec![0u32; w * h];
            let palette = Palette::from_appearance(&shell_core::Appearance::default(), dark);
            let mut pill = Pill::default();
            pill.aim(Some(RectF::new(g.rows[2].x - g.canvas.x, g.rows[2].y - g.canvas.y, g.rows[2].width, g.rows[2].height)), false);
            scene.draw_downloads(&mut px, &g, &list.items, &[], Some(DownloadHit::Action(2)), &pill, t, &palette, dark, scale);
            let back = if dark { 30u32 } else { 236 };
            let rgb: Vec<u8> = px
                .iter()
                .flat_map(|&p| {
                    let a = p >> 24;
                    let mix = |c: u32| (c + back * (255 - a) / 255).min(255) as u8;
                    [mix((p >> 16) & 255), mix((p >> 8) & 255), mix(p & 255)]
                })
                .collect();
            let name = format!("sonari-downloads-{}-{}x.png", if dark { "dark" } else { "light" }, scale);
            std::fs::write(dir.join(name), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
        }
    }

    #[test]
    fn the_popover_hangs_under_its_button_inside_the_window() {
        let button = RectF::new(1100.0, 11.0, 30.0, 30.0);
        let g = geometry(button, 1200.0, 1.0, 9);
        assert_eq!(g.rows.len(), MOST_ROWS);
        assert!(g.panel.right() <= 1200.0 && g.panel.y > button.bottom());
        let a = g.action(2, 1.0).unwrap();
        assert_eq!(g.hit(a.center_x(), a.center_y(), 1.0), Some(DownloadHit::Action(2)));
        let r = g.rows[1];
        assert_eq!(g.hit(r.x + 40.0, r.center_y(), 1.0), Some(DownloadHit::Row(1)));
        assert_eq!(g.hit(g.clear.center_x(), g.clear.center_y(), 1.0), Some(DownloadHit::Clear));
    }
}
