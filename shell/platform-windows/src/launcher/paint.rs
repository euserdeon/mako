//! How the launcher draws its text and pictures: its pages, and its controls around them.

use std::sync::Arc;

use shell_ui::RectF;
use shell_core::calendar::{DateTime, calendar_strings};
use shell_core::i18n::settings_strings;
use shell_core::{
    AppKind, IconBitmap, Language, LauncherStyle, LauncherTab, SpotlightAction, SpotlightItemKind,
    format_wall_time, ui_strings,
};

use super::files::{FileKind, FileLook, Inside};
use super::plan::{ALONE_BAR_H, ALONE_INSET, ALONE_LEAD_GAP, FOOT_H, Grid};
use super::split::{self, NAME_H};
use super::{
    Control, LauncherPanel, Page, PanelCanvas, PanelGlyph, PowerAction, RESULT_H, TextAlign,
    UiRect, draw_result_badge, draw_search_icon, mix_rgb, panel_glyphs, prebake_rounded_bitmap,
    tab_icons,
};
use crate::ui_text::{self, Align, TextStyle};

pub(super) type Rgb = (u8, u8, u8);
pub(super) const WHITE: Rgb = (255, 255, 255);

/// How strong the quieter texts are: the panels' own grey is lost on glass.
pub(super) const QUIET: f32 = 0.64;
const ROW_ICON: f32 = 30.0;
const CHIP_FONT: (bool, f32) = (true, 12.5);
pub(super) const TITLE_FONT: (bool, f32) = (true, 15.0);
/// The names of the tabs in the sidebar.
const SIDE_FONT: (bool, f32) = (false, 13.0);
/// What a panel by itself writes with, on dark glass and on light: its quieter texts and signs, its
/// names and its hairlines. As measured on the Mac's Spotlight, where all of it is light added to the
/// glass, or taken from it.
struct Inks {
    quiet: f32,
    name: f32,
    line: f32,
}

impl Inks {
    fn of(c: &PanelCanvas<'_>) -> Self {
        if c.dark {
            Self { quiet: 0.48, name: 1.0, line: 0.157 }
        } else {
            Self { quiet: 0.57, name: 0.82, line: 0.115 }
        }
    }
}

/// Its categories: around a name, and how wide the least of them is drawn out to at the most.
const ALONE_CHIP_PAD: f32 = 17.0;
const ALONE_CHIP_MOST: f32 = 150.0;
/// The signs of its bar on a page: of the page, and of what else there is.
const ALONE_SIGN: f32 = 30.0;

/// The search field, in DIPs: its text, where its icon is and how large, where the text is between
/// its ends, and how tall the caret and what is selected are.
struct FieldLook {
    font: (bool, f32),
    icon_x: f32,
    icon: f32,
    text_x: f32,
    end: f32,
    caret: f32,
    mark: f32,
}

impl FieldLook {
    fn of(style: LauncherStyle) -> Self {
        match style {
            LauncherStyle::Classic => Self {
                font: (false, 17.0),
                icon_x: 29.0,
                icon: 1.3,
                text_x: 50.0,
                end: 22.0,
                caret: 24.0,
                mark: 28.0,
            },
            LauncherStyle::Bar | LauncherStyle::Sidebar => Self {
                font: (false, 14.0),
                icon_x: 19.0,
                icon: 1.0,
                text_x: 35.0,
                end: 14.0,
                caret: 18.0,
                mark: 22.0,
            },
            LauncherStyle::Spotlight | LauncherStyle::Tahoe => Self {
                // As tall as the Mac's 26 points, whose letters are a little shorter.
                font: (false, 25.0),
                icon_x: 32.5,
                icon: 1.84,
                text_x: 59.0,
                end: 12.0,
                caret: 30.0,
                mark: 31.0,
            },
        }
    }
}

/// Writes `text` in one line of `r` in a font of its own: semibold or not, and its size in DIPs.
pub(super) fn write(
    c: &mut PanelCanvas<'_>,
    text: &str,
    r: UiRect,
    (semibold, size): (bool, f32),
    align: TextAlign,
    rgb: Rgb,
    alpha: f32,
) {
    let align = match align {
        TextAlign::Left => Align::Left,
        TextAlign::Center => Align::Center,
        TextAlign::Right => Align::Right,
    };
    let clip = c
        .clip
        .map(|[x0, y0, x1, y1]| RectF::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)));
    ui_text::draw_line_clipped(
        c.buf,
        (c.w, c.h),
        text,
        RectF::new(c.ox + r.x, c.oy + r.y, r.w, r.h),
        clip,
        TextStyle::new(semibold, size, c.scale),
        align,
        ui_text::argb(rgb, alpha * c.ink),
    );
}

pub(super) fn width(text: &str, (semibold, size): (bool, f32), scale: f32) -> f32 {
    ui_text::measure(text, TextStyle::new(semibold, size, scale))
}

const ACCOUNT_FONT: (bool, f32) = (true, 13.0);
/// The names under the icons along the bottom.
const NAME_FONT: (bool, f32) = (true, 10.5);
/// Those icons, and where they and their names are in a button, from its top.
const FOOT_ICON: f32 = 22.0;
const FOOT_ICON_Y: f32 = 21.0;
const FOOT_NAME_Y: f32 = 34.0;
/// How strong they are when not the chosen one.
const REST: f32 = 0.76;

/// How wide the account's button is with `name` on it, in DIPs: a long one is cut short.
pub(super) fn account_width(name: &str) -> f32 {
    (FOOT_H + width(name, ACCOUNT_FONT, 1.0) + 24.0).ceil().min(210.0)
}

/// How wide `name` is under an icon along the bottom, in pixels.
#[cfg(test)]
pub(super) fn foot_width(name: &str, scale: f32) -> f32 {
    width(name, NAME_FONT, scale)
}

/// `text` broken between words into lines no wider than `room`, at most `most`: the last one
/// has all that is left.
fn lines_of(text: &str, font: (bool, f32), scale: f32, room: f32, most: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for own in text.lines() {
        for word in own.split_whitespace() {
            let longer = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if lines.len() + 1 < most && !line.is_empty() && width(&longer, font, scale) > room {
                lines.push(std::mem::replace(&mut line, word.to_owned()));
            } else {
                line = longer;
            }
        }
        // A new line of its own, as long as there is one left for it.
        if lines.len() + 1 < most && !line.is_empty() {
            lines.push(std::mem::take(&mut line));
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// `text`, its middle left out where it is wider than `room`: how a file's name ends says what it is.
pub(super) fn cut_middle(text: &str, font: (bool, f32), scale: f32, room: f32) -> String {
    if width(text, font, scale) <= room {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    // Its ending, and a little of what is before that.
    let ending = chars.iter().rev().position(|&ch| ch == '.').filter(|&at| at <= 5);
    let tail = (ending.map_or(0, |at| at + 1) + 4).min(chars.len());
    let foot: String = chars[chars.len() - tail..].iter().collect();
    let with = |head: usize| {
        let head: String = chars[..head].iter().collect();
        format!("{}…{foot}", head.trim_end())
    };
    // The most of its beginning that fits before that.
    let (mut fits, mut not) = (0, chars.len() - tail + 1);
    while not - fits > 1 {
        let half = (fits + not) / 2;
        if width(&with(half), font, scale) <= room {
            fits = half;
        } else {
            not = half;
        }
    }
    if fits == 0 { text.to_owned() } else { with(fits) }
}

/// `text` in one line or two, as it needs, in the middle of `r`.
pub(super) fn write_two_lines(
    c: &mut PanelCanvas<'_>,
    text: &str,
    r: UiRect,
    font: (bool, f32),
    rgb: Rgb,
    alpha: f32,
) {
    let h = (font.1 + 4.0) * c.scale;
    let lines = lines_of(text, font, c.scale, r.w, 2);
    let top = r.cy() - lines.len() as f32 * h * 0.5;
    for (i, line) in lines.iter().enumerate() {
        let at = UiRect::new(r.x, top + i as f32 * h, r.w, h);
        write(c, line, at, font, TextAlign::Left, rgb, alpha);
    }
}

/// A picture ready to be copied to where it goes.
pub(super) struct Baked {
    pub size: (usize, usize),
    pub pixels: Vec<u32>,
}

/// A pixel of `picture` between its own four, from `0..1` across and down.
fn between(picture: &IconBitmap, u: f32, v: f32) -> [f32; 4] {
    let (w, h) = (picture.width as usize, picture.height as usize);
    let x = (u * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
    let y = (v * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let at = |x: usize, y: usize| {
        let p = picture.bgra_premul[y * w + x];
        [0, 8, 16, 24].map(|shift| ((p >> shift) & 0xFF) as f32)
    };
    let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
    std::array::from_fn(|i| {
        let top = a[i] + (b[i] - a[i]) * fx;
        let bottom = c[i] + (d[i] - c[i]) * fx;
        top + (bottom - top) * fy
    })
}

fn packed(bgra: [f32; 4]) -> u32 {
    let part = |i: usize| (bgra[i] + 0.5).clamp(0.0, 255.0) as u32;
    part(3) << 24 | part(2) << 16 | part(1) << 8 | part(0)
}

/// `picture` filling `size`, what does not fit cut off all round, with rounded corners.
pub(super) fn covering(picture: &IconBitmap, size: (usize, usize), radius: f32) -> Baked {
    let (w, h) = (size.0.max(1), size.1.max(1));
    let (pw, ph) = (picture.width as f32, picture.height as f32);
    if !picture.is_valid() || pw < 1.0 || ph < 1.0 {
        return Baked {
            size,
            pixels: vec![0; w * h],
        };
    }
    let zoom = (w as f32 / pw).max(h as f32 / ph);
    let (cw, ch) = (w as f32 / zoom, h as f32 / zoom);
    let (x0, y0) = ((pw - cw) * 0.5, (ph - ch) * 0.5);
    let cut = if zoom > 1.0 {
        // Smaller than its place: smoothed up to it.
        let mut pixels = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let u = (x0 + (x as f32 + 0.5) / zoom) / pw;
                let v = (y0 + (y as f32 + 0.5) / zoom) / ph;
                pixels.push(packed(between(picture, u, v)));
            }
        }
        IconBitmap::new(w as u32, h as u32, pixels)
    } else {
        let (cw, ch) = ((cw.round() as usize).max(1), (ch.round() as usize).max(1));
        let (x0, y0) = (x0.max(0.0) as usize, y0.max(0.0) as usize);
        let row = picture.width as usize;
        let (cw, ch) = (cw.min(row - x0), ch.min(picture.height as usize - y0));
        let pixels = (y0..y0 + ch)
            .flat_map(|y| &picture.bgra_premul[y * row + x0..y * row + x0 + cw])
            .copied()
            .collect();
        IconBitmap::new(cw as u32, ch as u32, pixels)
    };
    Baked {
        size,
        pixels: prebake_rounded_bitmap(&cut, w, h, radius),
    }
}

/// Up to four files of a folder on one card, parted by hairlines: one fills it, two share it, and the
/// first of three has a half of its own. A file with no picture of its own shows its icon.
fn side_by_side(files: &[Inside], size: (usize, usize), radius: f32, scale: f32) -> Baked {
    let (w, h) = (size.0.max(1), size.1.max(1));
    let gap = (2.0 * scale).round() as usize;
    let (left, upper) = (w.saturating_sub(gap) / 2, h.saturating_sub(gap) / 2);
    let (x1, y1) = (left + gap, upper + gap);
    let (right, lower) = (w.saturating_sub(x1), h.saturating_sub(y1));
    let places: &[(usize, usize, usize, usize)] = match files.len() {
        0 => &[],
        1 => &[(0, 0, w, h)],
        2 => &[(0, 0, left, h), (x1, 0, right, h)],
        3 => &[(0, 0, left, h), (x1, 0, right, upper), (x1, y1, right, lower)],
        _ => &[(0, 0, left, upper), (x1, 0, right, upper), (0, y1, left, lower), (x1, y1, right, lower)],
    };
    let mut pixels = vec![0u32; w * h];
    for (file, &(x, y, pw, ph)) in files.iter().zip(places) {
        if pw == 0 || ph == 0 {
            continue;
        }
        let (cut, at, part) = if file.thumbnail {
            (covering(&file.picture, (pw, ph), 0.0), (x, y), (pw, ph))
        } else {
            for row in y..y + ph {
                pixels[row * w + x..][..pw].fill(0xFFEE_F0F4);
            }
            let side = ((pw.min(ph) as f32) * 0.62) as usize;
            let at = (x + (pw - side) / 2, y + (ph - side) / 2);
            (covering(&file.picture, (side, side), 0.0), at, (side, side))
        };
        for row in 0..part.1 {
            for col in 0..part.0 {
                let top = cut.pixels[row * part.0 + col];
                let under = &mut pixels[(at.1 + row) * w + at.0 + col];
                let rest = 255 - (top >> 24);
                let mix = |shift: u32| ((top >> shift) & 0xFF) + ((*under >> shift) & 0xFF) * rest / 255;
                *under = mix(24).min(255) << 24 | mix(16).min(255) << 16 | mix(8).min(255) << 8 | mix(0).min(255);
            }
        }
    }
    let whole = IconBitmap::new(w as u32, h as u32, pixels);
    Baked { size, pixels: prebake_rounded_bitmap(&whole, w, h, radius) }
}

/// A card of Mako's own colours run into each other, dark enough for white text.
pub(super) fn melted(size: (usize, usize), radius: f32) -> Baked {
    const ACROSS: usize = 5;
    const DOWN: usize = 4;
    let spots: Vec<[f32; 3]> = (0..ACROSS * DOWN)
        .map(|i| {
            let t = (i % ACROSS) as f32 / 4.0 * 0.6 + (i / ACROSS) as f32 / 3.0 * 0.4;
            [0.82, 0.30 - 0.06 * t, 0.34 + 0.36 * t]
        })
        .collect();
    let (w, h) = (size.0.max(1), size.1.max(1));
    let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
    let mut pixels = Vec::with_capacity(w * h);
    for y in 0..h {
        let v = (y as f32 + 0.5) / h as f32;
        let fy = v * (DOWN - 1) as f32;
        let y0 = (fy as usize).min(DOWN - 2);
        let ty = smooth(fy - y0 as f32);
        // Lit from above, as the glass is.
        let light = 1.10 - 0.24 * v;
        for x in 0..w {
            let fx = (x as f32 + 0.5) / w as f32 * (ACROSS - 1) as f32;
            let x0 = (fx as usize).min(ACROSS - 2);
            let tx = smooth(fx - x0 as f32);
            let spot = |x: usize, y: usize| spots[y * ACROSS + x];
            let (a, b) = (spot(x0, y0), spot(x0 + 1, y0));
            let (c, d) = (spot(x0, y0 + 1), spot(x0 + 1, y0 + 1));
            let mixed: [f32; 3] = std::array::from_fn(|i| {
                let top = a[i] + (b[i] - a[i]) * tx;
                let bottom = c[i] + (d[i] - c[i]) * tx;
                (top + (bottom - top) * ty) * light * 255.0
            });
            pixels.push(packed([mixed[0], mixed[1], mixed[2], 255.0]));
        }
    }
    let whole = IconBitmap::new(w as u32, h as u32, pixels);
    Baked {
        size,
        pixels: prebake_rounded_bitmap(&whole, w, h, radius),
    }
}

/// When a file was opened, as one says it.
fn when(opened_ms: u64, (now, now_ms): (DateTime, u64), lang: Language, use_24h: bool) -> String {
    if opened_ms == 0 {
        return String::new();
    }
    let offset = now.to_minutes() - (now_ms / 60_000) as i64;
    let then = DateTime::from_minutes((opened_ms / 60_000) as i64 + offset);
    if then.date == now.date {
        format_wall_time(then.time, use_24h)
    } else if then.date.add_days(1) == now.date {
        calendar_strings(lang).yesterday.to_owned()
    } else {
        let t = ui_strings(lang);
        let month = t.months_short[usize::from(then.date.month.saturating_sub(1)) % 12];
        shell_core::i18n::format::format_day_month(then.date.day, month, lang)
    }
}

/// `mask`, `side` pixels square, `zoom` times as large with its middle right at (`cx`, `cy`), between
/// pixels too: what moves by less than one does not tremble.
fn draw_moving(
    c: &mut PanelCanvas<'_>,
    (mask, side): (&[u8], u32),
    (cx, cy): (f32, f32),
    zoom: f32,
    rgb: Rgb,
    alpha: f32,
) {
    if zoom <= 0.05 || alpha <= 0.004 {
        return;
    }
    let n = side as i32;
    let at = |x: i32, y: i32| {
        let inside = (0..n).contains(&x) && (0..n).contains(&y);
        if inside { f32::from(mask[(y * n + x) as usize]) } else { 0.0 }
    };
    let (mx, my) = (c.ox + cx, c.oy + cy);
    let half = side as f32 * 0.5;
    let reach = half * zoom + 1.0;
    for py in (my - reach).floor() as i32..=(my + reach).ceil() as i32 {
        for px in (mx - reach).floor() as i32..=(mx + reach).ceil() as i32 {
            let u = (px as f32 + 0.5 - mx) / zoom + half - 0.5;
            let v = (py as f32 + 0.5 - my) / zoom + half - 0.5;
            let (x, y) = (u.floor(), v.floor());
            let (fx, fy) = (u - x, v - y);
            let (x, y) = (x as i32, y as i32);
            let top = at(x, y) * (1.0 - fx) + at(x + 1, y) * fx;
            let foot = at(x, y + 1) * (1.0 - fx) + at(x + 1, y + 1) * fx;
            let cover = (top * (1.0 - fy) + foot * fy) / 255.0;
            if cover > 0.004 {
                c.plot(px, py, cover, rgb, alpha);
            }
        }
    }
}

/// What each option is called under its drop, and its icon. That some of them ask first is seen soon
/// enough, so the names go without their dots.
fn power_option(action: PowerAction, lang: Language) -> (PanelGlyph, &'static str) {
    let t = ui_strings(lang);
    let (glyph, name) = match action {
        PowerAction::Lock => (PanelGlyph::Lock, t.lock_screen),
        PowerAction::Sleep => (PanelGlyph::Moon, t.sleep),
        PowerAction::Restart => (PanelGlyph::Restart, t.restart),
        PowerAction::ShutDown => (PanelGlyph::Power, t.shutdown),
        PowerAction::SignOut => (PanelGlyph::Leave, t.sign_out),
    };
    // In German a space stands before the dots.
    (glyph, name.trim_end_matches(['…', '\u{a0}']))
}

impl LauncherPanel {
    /// The names of the chips on the page now.
    pub(super) fn chip_names(&self) -> Vec<&'static str> {
        let t = ui_strings(self.lang);
        let without = self.without_all();
        match self.page {
            Page::Tab(LauncherTab::Apps) => std::iter::once(t.launcher_kind_all)
                .chain(self.kinds.iter().map(|kind: &AppKind| kind.label(t)))
                .skip(without)
                .collect(),
            Page::Tab(LauncherTab::Files) => FileKind::ALL
                .iter()
                .skip(without)
                .map(|kind| match kind {
                    FileKind::All => t.launcher_files_all,
                    FileKind::Images => t.launcher_files_images,
                    FileKind::Documents => t.launcher_files_documents,
                    FileKind::Folders => t.launcher_files_folders,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Where those chips are; what runs past the page's end is left out.
    pub(super) fn lay_chips(&mut self) {
        let s = self.scale;
        let page = self.page_rect();
        let (font, tall) = (self.chip_font(), self.plan.chip_h * s);
        let alone = self.plan.style.floats();
        let pad = if alone { ALONE_CHIP_PAD } else { 28.0 } * s;
        let mut x = page.x;
        self.chips = self
            .chip_names()
            .into_iter()
            .map_while(|name| {
                let w = (width(name, font, s) + pad).round();
                let r = UiRect::new(x, page.y, w, tall);
                x += w + 8.0 * s;
                (r.right() <= page.right() + 0.5).then_some(r)
            })
            .collect();
        // By itself its page is as wide as they are: the narrow ones are drawn out, all to one width.
        if let Some(last) = self.chips.last().filter(|_| alone) {
            let room = page.right() - last.right();
            let short = |least: f32| -> f32 { self.chips.iter().map(|r| (least - r.w).max(0.0)).sum() };
            let (mut least, mut most) = (0.0, ALONE_CHIP_MOST * s);
            if short(most) > room {
                for _ in 0..20 {
                    let half = (least + most) * 0.5;
                    if short(half) > room { most = half } else { least = half }
                }
                most = least;
            }
            let mut x = page.x;
            for chip in &mut self.chips {
                (chip.x, chip.w) = (x, chip.w.max(most));
                x = chip.right() + 8.0 * s;
            }
        }
    }

    fn chip_font(&self) -> (bool, f32) {
        if self.plan.style.floats() { (false, 15.0) } else { CHIP_FONT }
    }

    pub(super) fn draw_header(&self, c: &mut PanelCanvas<'_>, text: &str, y: f32) {
        let s = self.scale;
        let page = self.page_rect();
        let r = UiRect::new(page.x + 4.0 * s, y, page.w * 0.7, 26.0 * s);
        write(c, text, r, TITLE_FONT, TextAlign::Left, c.text_rgb(), 0.96);
    }

    /// The name of a section of the first page, and what opens the rest of it: `rest`, across from it,
    /// or the name itself, with an arrow after it.
    fn draw_section(&self, c: &mut PanelCanvas<'_>, (text, rest): (&str, &str), tab: LauncherTab, y: f32) {
        self.draw_header(c, text, y);
        if !self.titles_open() {
            self.draw_link(c, rest, Control::More(tab));
        } else if let Some(r) = self.rect_of(Control::More(tab)) {
            let s = self.scale;
            let (x, ink) = (r.right() - 15.0 * s, c.text_rgb());
            c.draw_glyph(PanelGlyph::ChevronRight, x, r.cy(), 11.0 * s, ink, 0.6);
        }
    }

    /// A header's other end, which opens something: `control` there.
    fn draw_link(&self, c: &mut PanelCanvas<'_>, text: &str, control: Control) {
        let s = self.scale;
        let Some(r) = self.rect_of(control) else {
            return;
        };
        let ink = c.text_rgb();
        let label = UiRect::new(r.x, r.y, r.w - 24.0 * s, r.h);
        write(c, text, label, (false, 12.5), TextAlign::Right, ink, 0.8);
        let x = r.right() - 14.0 * s;
        c.draw_glyph(PanelGlyph::ChevronRight, x, r.cy(), 11.0 * s, ink, 0.6);
    }

    fn draw_note(&self, c: &mut PanelCanvas<'_>, text: &str, cy: f32) {
        let s = self.scale;
        let page = self.page_rect();
        let r = UiRect::new(page.x, cy - 12.0 * s, page.w, 24.0 * s);
        write(c, text, r, (false, 13.5), TextAlign::Center, c.text_rgb(), QUIET);
    }

    /// The chips' names; their glass is `raised`.
    fn draw_chips(&self, c: &mut PanelCanvas<'_>) {
        let (ink, chosen, font) = (c.text_rgb(), self.chosen_chip(), self.chip_font());
        let rest = if self.plan.style.floats() { Inks::of(c).quiet } else { 0.80 };
        for (i, (name, &r)) in self.chip_names().into_iter().zip(&self.chips).enumerate() {
            let alpha = if Some(i) == chosen { 1.0 } else { rest };
            write(c, name, r, font, TextAlign::Center, ink, alpha);
        }
    }

    fn draw_icon(
        &mut self,
        c: &mut PanelCanvas<'_>,
        (target, is_dir): (&str, bool),
        (cx, cy): (f32, f32),
        dip: f32,
    ) {
        let side = (dip * self.scale).round();
        match self.icon(target, is_dir, side as u32) {
            Some(icon) if icon.is_valid() => {
                let (w, h) = (icon.width as f32, icon.height as f32);
                let r = UiRect::new(cx - w * 0.5, cy - h * 0.5, w, h);
                let size = (icon.width as usize, icon.height as usize);
                c.blit_premul_rect(&icon.bgra_premul, size.0, size.1, r);
            }
            _ => {
                let r = UiRect::new(cx - side * 0.5, cy - side * 0.5, side, side);
                c.fill_rounded_rect(r, side * 0.24, c.hover_rgb(), 0.08);
            }
        }
    }

    fn draw_app(&mut self, c: &mut PanelCanvas<'_>, at: usize, cell: UiRect) {
        let catalog = Arc::clone(&self.catalog);
        self.draw_app_as(c, (&catalog[at].target, &catalog[at].title), cell);
    }

    /// An app's picture and its name under it.
    fn draw_app_as(&mut self, c: &mut PanelCanvas<'_>, (target, title): (&str, &str), cell: UiRect) {
        let s = self.scale;
        let icon = self.plan.app_icon;
        let cy = cell.y + (9.0 + icon * 0.5) * s;
        self.draw_icon(c, (target, false), (cell.cx(), cy), icon);
        // By itself each has one line, a little lower.
        let alone = self.plan.style.floats();
        let (under, most, ink) = if alone { (18.0, 1, Inks::of(c).name) } else { (13.0, 2, 0.94) };
        let y = cell.y + (icon + under) * s;
        let (size, aside) = if alone { (13.0, 4.5 * s) } else { (12.0, 7.0 * s) };
        let (font, h) = ((false, size), 15.0 * s);
        let room = cell.w - 2.0 * aside;
        for (i, line) in lines_of(title, font, s, room, most).iter().enumerate() {
            let name = UiRect::new(cell.x + aside, y + i as f32 * h, room, h);
            write(c, line, name, font, TextAlign::Center, c.text_rgb(), ink);
        }
    }

    /// A file as a card: what is in it, its name and when it was opened.
    fn draw_file(&mut self, c: &mut PanelCanvas<'_>, at: usize, cell: UiRect) {
        let s = self.scale;
        let catalog = Arc::clone(&self.catalog);
        let item = &catalog[at];
        let pad = 4.0 * s;
        let words = 40.0 * s;
        let top = UiRect::new(
            cell.x + pad,
            cell.y + pad,
            cell.w - 2.0 * pad,
            cell.h - 2.0 * pad - words,
        );
        // Even with the panel's own corner, as far in from it as these lie.
        let radius = (self.plan.card_radius - 4.0) * s;
        let look = self.look_of(&item.target);
        let calm = self.plan.style.is_calm();
        // A folder with nothing to show in it is one, and not four blank sheets.
        let shows = |look: &FileLook| {
            look.thumbnail || look.inside.iter().any(|file| file.thumbnail || !calm)
        };
        match &look {
            Some(look) if shows(look) => {
                let size = (top.w.round() as usize, top.h.round() as usize);
                let kept = self.covers.remove(&item.target);
                let baked = kept
                    .filter(|kept| kept.size == size)
                    .unwrap_or_else(|| match look.inside.as_slice() {
                        [] => covering(&look.picture, size, radius),
                        inside => side_by_side(inside, size, radius, s),
                    });
                c.blit_premul_rect(&baked.pixels, size.0, size.1, top);
                self.covers.insert(item.target.clone(), baked);
                let rim = if c.dark { (WHITE, 0.14) } else { ((20, 26, 38), 0.10) };
                c.stroke_rounded_rect(top, radius, s, rim.0, rim.1);
                if look.folder && look.picture.is_valid() {
                    // What it is, over what is in it.
                    let side = (26.0 * s).round();
                    let icon = covering(&look.picture, (side as usize, side as usize), 0.0);
                    let at = UiRect::new(top.x + 8.0 * s, top.bottom() - side - 6.0 * s, side, side);
                    c.blit_premul_rect(&icon.pixels, side as usize, side as usize, at);
                }
            }
            _ => {
                c.fill_rounded_rect(top, radius, c.hover_rgb(), if c.dark { 0.09 } else { 0.06 });
                let side = (top.h * 0.62).min(64.0 * s).round();
                if let Some(FileLook { picture, .. }) = &look
                    && picture.is_valid()
                {
                    let size = (side as usize, side as usize);
                    let icon = covering(picture, size, 0.0);
                    let x = top.cx() - side * 0.5;
                    let r = UiRect::new(x, top.cy() - side * 0.5, side, side);
                    c.blit_premul_rect(&icon.pixels, size.0, size.1, r);
                }
            }
        }
        let ink = c.text_rgb();
        let name = UiRect::new(top.x + 4.0 * s, top.bottom() + 5.0 * s, top.w - 8.0 * s, 17.0 * s);
        let font = (true, 12.0);
        if calm {
            write(c, &cut_middle(&item.title, font, s, name.w), name, font, TextAlign::Left, ink, 0.94);
        } else {
            write(c, &item.title, name, font, TextAlign::Left, ink, 0.94);
        }
        let opened = look.map_or(0, |look| look.opened_ms);
        let text = when(opened, self.now, self.lang, self.use_24h);
        let under = UiRect::new(name.x, name.bottom(), name.w, 15.0 * s);
        write(c, &text, under, (false, 11.0), TextAlign::Left, ink, QUIET);
    }

    fn draw_home(&mut self, c: &mut PanelCanvas<'_>) {
        let t = ui_strings(self.lang);
        let page = self.page_rect();
        if let Some(grid) = self.plan.used {
            let name = (t.launcher_most_used, t.launcher_all_apps);
            self.draw_section(c, name, LauncherTab::Apps, page.y);
            if self.most_used.is_empty() {
                let cell = self.px(grid.cell(0));
                self.draw_note(c, t.launcher_no_apps, cell.cy());
            }
            for at in 0..self.most_used.len() {
                let cell = self.px(grid.cell(at));
                self.draw_app(c, self.most_used[at], cell);
            }
        }
        if let Some(grid) = self.plan.recents {
            let y = self.plan.recents_y * self.scale;
            let name = (t.launcher_recent_files, t.launcher_files_more);
            self.draw_section(c, name, LauncherTab::Files, y);
            if self.recents.is_empty() {
                let cell = self.px(grid.cell(0));
                self.draw_note(c, t.launcher_no_recent_files, cell.cy());
            }
            for at in 0..self.recents.len().min(grid.fits()) {
                let cell = self.px(grid.cell(at));
                self.draw_file(c, self.recents[at], cell);
            }
        }
    }

    /// The scroll bar beside a page longer than its view.
    pub(super) fn draw_scroll_bar(&self, c: &mut PanelCanvas<'_>) {
        let end = self.scroll_end();
        if end <= 0.0 {
            return;
        }
        let view = self.view_rect();
        // `overlay_scrollbar_thumb` hugs `viewport.right() - 4dp - 3dp`, so widening `view` by
        // 15dp places the 4dp thumb at `view.right() + 8dp` inside the page gutter.
        let gutter = UiRect::new(view.x, view.y, view.w + 15.0 * self.scale, view.h);
        c.draw_overlay_scrollbar(gutter, self.scroll.value, end, 0.72);
    }

    /// Draws the cells of `grid` in view, scrolled, cut where the view ends.
    fn draw_cells(
        &mut self,
        c: &mut PanelCanvas<'_>,
        grid: Grid,
        count: usize,
        mut draw: impl FnMut(&mut Self, &mut PanelCanvas<'_>, usize, UiRect),
    ) {
        let view = self.view_rect();
        let scrolled = self.scroll.value;
        c.clipped(view, |c| {
            for at in 0..count {
                let cell = self.px(grid.cell(at));
                let now = UiRect::new(cell.x, cell.y - scrolled, cell.w, cell.h);
                if now.bottom() > view.y && now.y < view.bottom() {
                    draw(self, c, at, now);
                }
            }
        });
        self.draw_scroll_bar(c);
    }

    fn draw_apps(&mut self, c: &mut PanelCanvas<'_>) {
        self.draw_chips(c);
        if self.apps.is_empty() {
            let text = ui_strings(self.lang).launcher_no_apps;
            self.draw_note(c, text, self.view_rect().cy());
        }
        let Some((grid, count)) = self.cells() else {
            return;
        };
        let s = self.scale;
        // Under the ones used most, which come first, a line.
        let line = (grid.lead > 0).then(|| {
            let first = self.cell_now(&grid, 0);
            let y = first.bottom() + (ALONE_LEAD_GAP * 0.5 - 2.0) * s;
            UiRect::new(self.page_rect().x, y, self.page_rect().w - 17.0 * s, s.max(1.0))
        });
        if let Some(line) = line {
            let ink = Inks::of(c).line;
            c.clipped(self.view_rect(), |c| c.fill_rounded_rect(line, 0.0, c.text_rgb(), ink));
        }
        self.draw_cells(c, grid, count, |panel, c, at, cell| {
            panel.draw_app(c, panel.apps[at], cell);
        });
    }

    fn draw_files(&mut self, c: &mut PanelCanvas<'_>) {
        self.draw_chips(c);
        if self.files.is_empty() {
            let t = ui_strings(self.lang);
            let text = if self.files_of == FileKind::All {
                t.launcher_no_recent_files
            } else {
                t.launcher_files_none
            };
            self.draw_note(c, text, self.view_rect().cy());
        }
        let count = self.files.len();
        self.draw_cells(c, self.plan.files, count, |panel, c, at, cell| {
            panel.draw_file(c, panel.files[at], cell);
        });
    }

    /// Over a page: its name, unless the field has it, as it does by itself.
    pub(super) fn draw_page_name(&self, c: &mut PanelCanvas<'_>, name: &str) {
        if !self.plan.style.floats() {
            self.draw_header(c, name, self.page_rect().y);
        }
    }

    /// And after that name what can be done there, or in its place.
    pub(super) fn draw_hint(&self, c: &mut PanelCanvas<'_>, name: &str, text: &str) {
        let s = self.scale;
        let page = self.page_rect();
        let mut letters = text.chars();
        let (x, first) = if self.plan.style.floats() {
            (page.x, letters.next().map(char::to_uppercase))
        } else {
            (page.x + 4.0 * s + width(name, TITLE_FONT, s) + 10.0 * s, None)
        };
        let text: String = first.into_iter().flatten().chain(letters).collect();
        let r = UiRect::new(x, page.y + s, page.right() - x, 26.0 * s);
        write(c, &text, r, (false, 12.5), TextAlign::Left, c.text_rgb(), QUIET);
    }

    fn draw_clips(&mut self, c: &mut PanelCanvas<'_>) {
        let t = ui_strings(self.lang);
        let name = LauncherTab::Clipboard.label(settings_strings(self.lang));
        self.draw_page_name(c, name);
        if self.clips.is_empty() {
            let text = if self.keeps_clips {
                t.launcher_clipboard_empty
            } else {
                t.launcher_clipboard_off
            };
            self.draw_note(c, text, self.view_rect().cy());
            return;
        }
        self.draw_hint(c, name, t.launcher_clipboard_hint);
        if let Some(r) = self.rect_of(Control::ClearClips) {
            let ink = c.text_rgb();
            let text = t.launcher_clipboard_clear;
            write(c, text, r, (false, 12.5), TextAlign::Center, ink, 0.8);
        }
        let catalog = Arc::clone(&self.catalog);
        let count = self.clips.len();
        self.draw_cells(c, self.plan.clips, count, |panel, c, at, r| {
            let s = panel.scale;
            let text = &catalog[panel.clips[at]].target;
            let ink = c.text_rgb();
            let font = (false, 12.5);
            let h = 18.0 * s;
            let room = UiRect::new(
                r.x + 16.0 * s,
                r.y + 14.0 * s,
                r.w - 32.0 * s,
                r.h - 28.0 * s,
            );
            // No more of a long one than shows.
            let head: String = text.chars().take(600).collect();
            let most = ((room.h / h).floor() as usize).max(1);
            for (i, line) in lines_of(&head, font, s, room.w, most).iter().enumerate() {
                let at = UiRect::new(room.x, room.y + i as f32 * h, room.w, h);
                write(c, line, at, font, TextAlign::Left, ink, 0.94);
            }
        });
    }

    fn draw_results(&mut self, c: &mut PanelCanvas<'_>) {
        let s = self.scale;
        let (_, tiles) = self.found_tiles();
        let places: Vec<UiRect> = (0..self.results.len()).map(|at| self.result_rect(at)).collect();
        let results = std::mem::take(&mut self.results);
        if results.is_empty() {
            let text = ui_strings(self.lang).search_no_results;
            let cy = if self.plan.style.floats() {
                self.result_rect(0).y + RESULT_H * s
            } else {
                self.page_rect().cy()
            };
            self.draw_note(c, text, cy);
        }
        for (i, entry) in results.iter().enumerate() {
            let r = places[i];
            if let (true, SpotlightAction::LaunchTarget(target)) = (i < tiles, &entry.action) {
                self.draw_app_as(c, (target, &entry.title), r);
                continue;
            }
            let at = (r.x + 30.0 * s, r.cy());
            let on_disk = match (entry.kind, &entry.action) {
                (
                    SpotlightItemKind::App | SpotlightItemKind::RecentFile,
                    SpotlightAction::LaunchTarget(target),
                ) => Some((target.as_str(), false)),
                (_, SpotlightAction::OpenFinderPath(path)) => Some((path.as_str(), true)),
                _ => None,
            };
            match on_disk {
                Some(target) => self.draw_icon(c, target, at, ROW_ICON),
                None => draw_result_badge(c, entry, at.0, at.1, false),
            }
            let (x, w) = (r.x + 58.0 * s, r.w - 72.0 * s);
            let ink = c.text_rgb();
            let title = UiRect::new(x, r.cy() - 17.0 * s, w, 18.0 * s);
            write(c, &entry.title, title, (true, 13.5), TextAlign::Left, ink, 0.98);
            let under = UiRect::new(x, title.bottom(), w, 16.0 * s);
            write(c, &entry.subtitle, under, (false, 11.5), TextAlign::Left, ink, QUIET);
        }
        self.results = results;
    }

    fn draw_back(&self, c: &mut PanelCanvas<'_>, title: &str) {
        let s = self.scale;
        let Some(r) = self.rect_of(Control::Back) else {
            return;
        };
        let ink = c.text_rgb();
        c.draw_glyph(PanelGlyph::ChevronLeft, r.x + 16.0 * s, r.cy(), 12.0 * s, ink, 0.8);
        let text = UiRect::new(r.x + 30.0 * s, r.y, r.w - 34.0 * s, r.h);
        write(c, title, text, (true, 15.0), TextAlign::Left, ink, 0.96);
    }

    /// The account's page: a card for each choice.
    fn draw_choices(&self, c: &mut PanelCanvas<'_>) {
        let s = self.scale;
        let t = ui_strings(self.lang);
        self.draw_back(c, self.back_title());
        for (i, &control) in self.choices().iter().enumerate() {
            let r = self.choice_rect(i);
            let (glyph, label) = match control {
                Control::Choose(PowerAction::SignOut) => (PanelGlyph::Leave, t.sign_out),
                Control::Choose(action) => power_option(action, self.lang),
                _ => (PanelGlyph::Person, t.launcher_account_settings),
            };
            let ink = c.text_rgb();
            c.draw_glyph(glyph, r.cx(), r.y + r.h * 0.40, 32.0 * s, ink, 0.95);
            let y = r.bottom() - r.h * 0.32;
            let text = UiRect::new(r.x + 6.0 * s, y, r.w - 12.0 * s, 22.0 * s);
            write(c, label, text, (true, 13.0), TextAlign::Center, ink, 0.94);
        }
    }

    /// The account's button: the user's picture, or their first letter, and their name.
    fn draw_account(&self, c: &mut PanelCanvas<'_>) {
        let s = self.scale;
        let Some(r) = self.plan.account.map(|r| self.px(r)) else {
            return;
        };
        let (pad, apart, end) = match self.plan.style {
            LauncherStyle::Classic => (5.0 * s, 10.0 * s, 16.0 * s),
            LauncherStyle::Sidebar => (3.0 * s, 8.0 * s, 6.0 * s),
            _ => (3.0 * s, 10.0 * s, 16.0 * s),
        };
        let side = (r.h - 2.0 * pad).round();
        let at = UiRect::new((r.x + pad).round(), (r.y + pad).round(), side, side);
        if let Some(photo) = self.profile.avatar.as_ref().filter(|photo| photo.is_valid()) {
            let size = (side as usize, side as usize);
            let cut = covering(photo, size, side * 0.5);
            c.blit_premul_rect(&cut.pixels, size.0, size.1, at);
        } else {
            c.fill_rounded_rect(at, side * 0.5, c.accent_rgb(), 0.95);
            let font = (true, if side < 40.0 * s { 13.0 } else { 15.0 });
            write(c, &self.profile.initial(), at, font, TextAlign::Center, WHITE, 1.0);
        }
        let name = UiRect::new(at.right() + apart, r.y, r.right() - at.right() - apart - end, r.h);
        if name.w > 12.0 * s {
            write(c, &self.profile.name, name, ACCOUNT_FONT, TextAlign::Left, c.text_rgb(), 0.94);
        }
    }

    fn draw_confirm(&self, c: &mut PanelCanvas<'_>, action: PowerAction) {
        let s = self.scale;
        let t = ui_strings(self.lang);
        self.draw_back(c, self.back_title());
        let (title, body) = match action {
            PowerAction::Restart => (t.confirm_restart_title, t.confirm_restart_body),
            PowerAction::SignOut => (t.confirm_sign_out_title, t.confirm_sign_out_body),
            _ => (t.confirm_shutdown_title, t.confirm_shutdown_body),
        };
        let page = self.page_rect();
        let ink = c.text_rgb();
        for (text, y, font, alpha) in [
            (title, -70.0, (true, 20.0), 0.98),
            (body, -36.0, (false, 13.5), 0.8),
        ] {
            let r = UiRect::new(page.x, page.cy() + y * s, page.w, 28.0 * s);
            write(c, text, r, font, TextAlign::Center, ink, alpha);
        }
        for (i, label) in [t.cancel_btn, t.confirm_btn].into_iter().enumerate() {
            let rgb = if i == 1 { c.destructive_rgb() } else { ink };
            let r = self.answer_rect(i);
            write(c, label, r, (true, 13.5), TextAlign::Center, rgb, 0.98);
        }
    }

    pub(super) fn draw_page(&mut self, c: &mut PanelCanvas<'_>) {
        let opened = !self.searching() && self.page != Page::Tab(LauncherTab::Home);
        if self.plan.style.floats() && opened {
            // Under its chips or its name.
            let (page, s) = (self.page_rect(), self.scale);
            let y = (page.y + self.plan.header_h * s).round() - s.max(1.0);
            let line = UiRect::new(page.x, y, page.w, s.max(1.0));
            c.fill_rounded_rect(line, 0.0, c.text_rgb(), Inks::of(c).line);
        }
        if self.searching() {
            self.draw_results(c);
            return;
        }
        match self.page {
            Page::Tab(LauncherTab::Home) => self.draw_home(c),
            Page::Tab(LauncherTab::Apps) => self.draw_apps(c),
            Page::Tab(LauncherTab::Files) => self.draw_files(c),
            Page::Tab(LauncherTab::Actions) => self.draw_actions(c),
            Page::Tab(LauncherTab::Clipboard) => self.draw_clips(c),
            Page::Account => self.draw_choices(c),
            Page::Confirm(action) => self.draw_confirm(c, action),
        }
    }

    // ---- The controls --------------------------------------------------------------------

    /// Every name along the bottom, and the room it has, in pixels.
    #[cfg(test)]
    pub(super) fn foot_names(&self) -> Vec<(&'static str, f32)> {
        if self.plan.style != LauncherStyle::Classic {
            return Vec::new();
        }
        let s = self.scale;
        let tabs = self.plan.tabs.iter();
        let mut all: Vec<_> =
            tabs.map(|&(tab, r)| (tab.short_label(settings_strings(self.lang)), (r.w - 6.0) * s)).collect();
        if let Some(whole) = self.plan.power.map(|power| self.px(power)) {
            all.push((ui_strings(self.lang).launcher_power, whole.w - 8.0 * s));
            for drop in self.split.drops(whole, s) {
                all.push((power_option(drop.action, self.lang).1, self.split.place(0, whole, s).w));
            }
        }
        all
    }

    /// The name of each tab in the sidebar, and the room it has, in pixels.
    pub(super) fn side_names(&self) -> Vec<(&'static str, f32)> {
        let words = settings_strings(self.lang);
        let of = |&(tab, r): &(LauncherTab, UiRect)| {
            let room = (r.w - 46.0) * self.scale;
            let whole = tab.label(words);
            let fits = width(whole, SIDE_FONT, self.scale) <= room;
            (if fits { whole } else { tab.short_label(words) }, room)
        };
        self.plan.tabs.iter().map(of).collect()
    }

    /// How wide the first `chars` characters of the query are drawn.
    fn width_to(&self, chars: usize) -> f32 {
        let upto: String = self.query.text().chars().take(chars).collect();
        width(&upto, FieldLook::of(self.plan.style).font, self.scale)
    }

    /// The search field's text, between its icon and its end, or the tabs there.
    pub(super) fn text_rect(&self) -> UiRect {
        let s = self.scale;
        let (f, look) = (self.field_rect(), FieldLook::of(self.plan.style));
        let end = match (self.plan.style.floats(), self.plan.tabs.first()) {
            (true, _) if !self.on_bar() => self.page_buttons()[1].x,
            (true, Some(&(_, tab))) => self.tab_rect(tab).x,
            _ => f.right(),
        } - look.end * s;
        let x = f.x + look.text_x * s;
        UiRect::new(x, f.y, end - x, f.h)
    }

    /// How far the query is slid left: one longer than the field shows its caret.
    fn query_slid(&self) -> f32 {
        let caret = self.width_to(self.query.cursor());
        (caret + 3.0 * self.scale - self.text_rect().w).max(0.0)
    }

    /// The place in the query under `x`.
    pub(super) fn char_at(&self, x: f32) -> usize {
        let local = x - self.text_rect().x + self.query_slid();
        let off = |chars: usize| (self.width_to(chars) - local).abs();
        (0..=self.query.len())
            .min_by(|&a, &b| off(a).total_cmp(&off(b)))
            .unwrap_or(0)
    }

    pub(super) fn draw_bar(&self, c: &mut PanelCanvas<'_>) {
        let s = self.scale;
        let ink = c.text_rgb();
        let field = self.field_rect();
        let look = FieldLook::of(self.plan.style);
        let font = look.font;
        let alone = self.plan.style.floats();
        let inks = Inks::of(c);
        let (sign, hint_ink) = if alone { (inks.quiet, inks.quiet) } else { (0.78, 0.56) };
        // On a page by itself it says which, there and in the field.
        let shown = match self.page {
            Page::Tab(tab) if alone && !self.on_bar() => Some(tab),
            _ => None,
        };
        if let Some(tab) = shown {
            let side = (ALONE_SIGN * s).round() as u32;
            let [back, more] = self.page_buttons();
            c.draw_mask(&tab_icons::tab(tab, false, side), side, back.cx(), back.cy(), ink, sign);
            if self.choice.tabs.len() > 1 {
                c.draw_mask(&tab_icons::more(side), side, more.cx(), more.cy(), ink, sign);
            }
        } else {
            draw_search_icon(
                c.buf,
                c.w,
                c.h,
                c.ox + field.x + look.icon_x * s,
                c.oy + field.cy(),
                s * look.icon,
                ink,
                sign * c.ink,
                0.0,
            );
        }
        let text = self.text_rect();
        let slid = self.query_slid();
        c.clipped(text.inflate(2.0 * s), |c| {
            if self.query.is_empty() {
                let hint = match self.active {
                    // By itself it has no room under its bar for the name of what is pointed at.
                    Some(Control::Tab(tab)) if alone => tab.label(settings_strings(self.lang)),
                    _ => match shown {
                        Some(tab) => tab.label(settings_strings(self.lang)),
                        None => ui_strings(self.lang).launcher_search,
                    },
                };
                let after = if alone { 1.0 } else { 4.0 } * s;
                let r = UiRect::new(text.x + after, text.y, text.w - after, text.h);
                write(c, hint, r, font, TextAlign::Left, ink, hint_ink);
            }
            if let Some((from, to)) = self.query.selection() {
                let (x0, x1) = (self.width_to(from), self.width_to(to));
                let y = text.cy() - look.mark * 0.5 * s;
                let r = UiRect::new(text.x + x0 - slid, y, x1 - x0, look.mark * s);
                let (round, strong) = if alone && c.dark { (0.0, 0.70) } else { (5.0, 0.32) };
                c.fill_rounded_rect(r, round * s, c.accent_rgb(), strong);
            }
            let r = UiRect::new(text.x - slid, text.y, text.w + slid, text.h);
            write(c, self.query.text(), r, font, TextAlign::Left, ink, 0.98);
            let caret = text.x + self.width_to(self.query.cursor()) - slid;
            let r = UiRect::new(caret, text.cy() - look.caret * 0.5 * s, 1.8 * s, look.caret * s);
            let accent = c.accent_rgb();
            let rgb = match c.dark {
                _ if alone => ink,
                true => mix_rgb(accent, WHITE, 0.45),
                false => accent,
            };
            c.fill_rounded_rect(r, 1.0 * s, rgb, 0.95);
        });
        if alone {
            // What it opens is under a line.
            let (pane, thin) = (self.pane(), s.max(1.0));
            let room = pane.w - 2.0 * ALONE_INSET * s;
            let line = UiRect::new(pane.x + ALONE_INSET * s, (ALONE_BAR_H * s).round(), room, thin);
            c.fill_rounded_rect(line, 0.0, ink, inks.line);
        }
        let whole = c.ink;
        if alone {
            // They come with the pointer, and only while no page is open.
            c.ink = whole * self.tabs_in.value.clamp(0.0, 1.0);
        }
        if c.ink > 0.004 {
            self.draw_tabs(c);
        }
        c.ink = whole;
        // The account gives its place to the drops.
        let (whole, left) = (c.ink, self.split.room_left());
        if left > 0.004 {
            c.ink = whole * left;
            self.draw_account(c);
            c.ink = whole;
        }
        if let Some(power) = self.plan.power {
            self.draw_split(c, self.px(power));
        }
    }

    fn draw_tabs(&self, c: &mut PanelCanvas<'_>) {
        let s = self.scale;
        let ink = c.text_rgb();
        let listed = self.plan.side.map(|_| self.side_names());
        for (i, &(tab, r)) in self.plan.tabs.iter().enumerate() {
            let r = self.tab_rect(r);
            let chosen = !self.searching() && self.page == Page::Tab(tab);
            if self.plan.style.is_calm() {
                // The chosen one is only a little stronger: the glass under it says the rest.
                let rest = if self.plan.style.floats() { Inks::of(c).quiet } else { REST };
                let alpha = if chosen { 0.98 } else { rest };
                let side = (if listed.is_some() { 20.0 } else { 22.0 } * s).round() as u32;
                let icon = tab_icons::tab(tab, chosen, side);
                let x = if listed.is_some() { r.x + 20.0 * s } else { r.cx() };
                c.draw_mask(&icon, side, x, r.cy(), ink, alpha);
                if let Some(&(name, room)) = listed.as_ref().and_then(|names| names.get(i)) {
                    let at = UiRect::new(r.x + 38.0 * s, r.y, room, r.h);
                    let alpha = if chosen { 0.98 } else { 0.86 };
                    write(c, name, at, SIDE_FONT, TextAlign::Left, ink, alpha);
                }
                continue;
            }
            // The chosen one in the accent colour, its glass left clear, as in macOS's tab bars.
            let accent = c.accent_rgb();
            let (rgb, alpha) = match (chosen, c.dark) {
                (true, false) => (accent, 1.0),
                (true, true) => (mix_rgb(accent, WHITE, 0.50), 1.0),
                (false, _) => (ink, REST),
            };
            let side = (FOOT_ICON * s).round() as u32;
            let icon = tab_icons::tab(tab, chosen, side);
            c.draw_mask(&icon, side, r.cx(), r.y + FOOT_ICON_Y * s, rgb, alpha);
            let name = tab.short_label(settings_strings(self.lang));
            let under = UiRect::new(r.x, r.y + FOOT_NAME_Y * s, r.w, NAME_H * s);
            write(c, name, under, NAME_FONT, TextAlign::Center, rgb, alpha);
        }
    }

    /// The power button's sign and name, and those of the drops it splits into; their glass is
    /// `Split::glass`.
    fn draw_split(&self, c: &mut PanelCanvas<'_>, whole: UiRect) {
        let s = self.scale;
        let ink = c.text_rgb();
        let open = self.split.opened();
        let (x, y, r) = self.split.button(whole, s);
        let drops = self.split.drops(whole, s);
        if self.draws_cards {
            for drop in drops.iter().filter(|drop| drop.dyed > 0.0) {
                let place = UiRect::new(drop.x - drop.r, drop.y - drop.r, 2.0 * drop.r, 2.0 * drop.r);
                c.fill_rounded_rect(place, drop.r, split::rgb_of(drop.action), 0.92 * drop.dyed);
            }
            c.draw_card(UiRect::new(x - r, y - r, 2.0 * r, 2.0 * r), r, false);
        }
        let size = self.split.size;
        let side = (size.icon * s).round() as u32;
        // At rest both are drawn pixel by pixel, and between pixels only as they move.
        let moving = self.split.is_parting();
        for drop in &drops {
            let (glyph, name) = power_option(drop.action, self.lang);
            let icon = panel_glyphs::mask(glyph, side);
            if moving {
                let zoom = drop.r / (size.drop_r * s);
                draw_moving(c, (&icon, side), (drop.x, drop.y), zoom, WHITE, drop.icon);
            } else if drop.icon > 0.0 {
                c.draw_mask(&icon, side, drop.x, drop.y, WHITE, 1.0);
            }
            if drop.name > 0.0 && size.named {
                let top = whole.y + self.split.name_top() * s;
                let under = UiRect::new(drop.x - 40.0 * s, top, 80.0 * s, NAME_H * s);
                write(c, name, under, NAME_FONT, TextAlign::Center, ink, 0.86 * drop.name);
            }
        }
        // Its sign comes to the middle as its name goes.
        let sign = tab_icons::power(open, side);
        let above = if size.named { whole.cy() - whole.y - FOOT_ICON_Y * s } else { 0.0 };
        let up = y - above * (1.0 - open);
        if moving {
            draw_moving(c, (&sign, side), (x, up), 1.0, ink, REST + 0.18 * open);
        } else {
            c.draw_mask(&sign, side, x, up, ink, REST + 0.18 * open);
        }
        let named = (1.0 - open * 4.0).max(0.0);
        if named > 0.0 && size.named {
            let under = UiRect::new(whole.x, whole.y + FOOT_NAME_Y * s, whole.w, NAME_H * s);
            let name = ui_strings(self.lang).launcher_power;
            write(c, name, under, NAME_FONT, TextAlign::Center, ink, REST * named);
        }
        self.draw_split_focus(c, whole);
    }

    /// A ring around the one the keyboard is on: their glass has no drop gliding over it.
    fn draw_split_focus(&self, c: &mut PanelCanvas<'_>, whole: UiRect) {
        let Some(control) = self.active.filter(|_| self.by_keys) else {
            return;
        };
        let s = self.scale;
        let (x, y, r) = match control {
            Control::Power => self.split.button(whole, s),
            Control::Choose(action) if self.split.is_open() => {
                let drops = self.split.drops(whole, s);
                let Some(drop) = drops.iter().find(|drop| drop.action == action) else {
                    return;
                };
                (drop.x, drop.y, drop.r)
            }
            _ => return,
        };
        let accent = c.accent_rgb();
        let rgb = if c.dark { mix_rgb(accent, WHITE, 0.50) } else { accent };
        let r = r + 2.5 * s;
        c.stroke_rounded_rect(UiRect::new(x - r, y - r, 2.0 * r, 2.0 * r), r, 2.0 * s, rgb, 0.95);
    }

    /// What the button `control` is, if it does not say so itself.
    fn unsaid(&self, control: Control) -> Option<&'static str> {
        let t = ui_strings(self.lang);
        let named = self.split.size.named;
        match control {
            Control::Account => Some(t.launcher_account),
            Control::Tab(tab) if self.plan.style == LauncherStyle::Bar => {
                Some(tab.label(settings_strings(self.lang)))
            }
            Control::Power if !named && !self.split.is_open() => Some(t.launcher_power),
            Control::Choose(action) if !named && self.split.is_open() => {
                Some(power_option(action, self.lang).1)
            }
            _ => None,
        }
    }

    /// What the button is that is pointed at, for one that has only an icon: where that goes, and it.
    pub(super) fn tip(&self) -> Option<(UiRect, &'static str)> {
        let control = self.active?;
        let name = self.unsaid(control)?;
        let s = self.scale;
        let over = self.rect_of(control)?;
        let w = (width(name, (true, 12.0), s) + 24.0 * s).round();
        let most = self.plan.w * s - 10.0 * s - w;
        let x = (over.cx() - w * 0.5).min(most).max(10.0 * s).round();
        // Over what it names, or under what is along the top.
        let y = if over.y > self.page_rect().y { over.y - 32.0 * s } else { over.bottom() + 6.0 * s };
        Some((UiRect::new(x, y.round(), w, 26.0 * s), name))
    }

    pub(super) fn draw_tip(&self, c: &mut PanelCanvas<'_>) {
        let Some((r, name)) = self.tip() else {
            return;
        };
        let s = self.scale;
        let tokens = mako_ui::ThemeTokens::new(c.dark);
        let bg_argb = if c.dark { tokens.card } else { tokens.background };
        let back = super::rgb_from_u32(bg_argb);
        let ink = super::rgb_from_u32(tokens.primary);
        let rim = super::rgb_from_u32(tokens.panel_rim);
        let radius = (mako_ui::CornerRadius::ROW_PILL * s).round().min(r.h * 0.5);
        let shadow = UiRect::new(r.x - s, r.y + s, r.w + 2.0 * s, r.h + s);
        c.fill_rounded_rect(shadow, radius + s, (0, 0, 0), if c.dark { 0.24 } else { 0.12 });
        c.fill_rounded_rect(r, radius, back, if c.dark { 0.94 } else { 0.96 });
        c.stroke_rounded_rect(r, radius, 1.0 * s, rim, if c.dark { 0.22 } else { 0.14 });
        write(c, name, r, (true, 12.0), TextAlign::Center, ink, 0.96);
    }

    /// What `draw_tip` draws, with its shadow.
    pub(super) fn tip_room(&self) -> Option<UiRect> {
        self.tip().map(|(r, _)| r.inflate(2.0 * self.scale))
    }

}
