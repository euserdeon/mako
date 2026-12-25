//! Draws the Start Page: its widgets, each with what it shows now, and what stays by its edges.

use std::borrow::Cow;
use std::collections::HashMap;
use std::f32::consts::TAU;

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::{mix_argb, with_alpha};
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::text::FontFace;
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use mako_ui::widgets::text_field::TextField;
use shell_core::calendar::date::Date;
use shell_core::sonari::start::{Kind, Material, Todo, WidgetId, WidgetLook};
use shell_core::{IconBitmap, SonariStrings};

use super::sky::sky;
use super::writing;
use super::{
    ClockView, ICON, Item, MediaView, PAD, Panel, Part, StartData, StartGeom, View, WeatherView, calendar_steps, heading, media_buttons,
    media_centred, media_cover, media_text, section_of, timer_buttons, with_shadow,
};
use crate::sonari::pages::{Entry, PageHit, Section, StartLayer};
use crate::sonari::scene::Scene;

/// What the Start Page is drawn with besides what it shows.
pub(in crate::sonari) struct PageLook<'a> {
    pub strings: &'a SonariStrings,
    pub palette: &'a Palette,
    pub scale: f32,
    pub icons: &'a HashMap<String, IconBitmap>,
    /// The pictures of the photo widgets, by number.
    pub pictures: &'a HashMap<u64, IconBitmap>,
    /// The cover of what is playing.
    pub cover: Option<&'a IconBitmap>,
    /// The picture's title and credit, when it is the Space picture.
    pub credit: Option<&'a str>,
    /// The panels are glass and in the picture behind already: only what is on them is drawn.
    pub glassy: bool,
    /// Whether the words on each widget are light, by what is behind it; as the theme where it is
    /// not said.
    pub inks: Option<&'a HashMap<WidgetId, Under>>,
}

/// What is behind a widget, for the words on it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::sonari) struct Under {
    /// The words are light.
    pub light: bool,
    /// How much light it gives, `0..=1`.
    pub level: f32,
}

/// How what is on a widget is drawn.
#[derive(Clone, Copy)]
pub(super) struct Ink {
    pub palette: Palette,
    /// Its accent is one that was chosen.
    chosen: bool,
    /// Straight over the picture: the words have a shadow, to be read on any.
    bare: bool,
    /// How much light what is behind gives, where that is known.
    level: Option<f32>,
    s: f32,
}

impl Ink {
    fn main(&self) -> u32 {
        self.palette.primary
    }

    fn soft(&self) -> u32 {
        self.palette.secondary
    }

    fn accent(&self) -> u32 {
        self.palette.blue
    }

    /// Of words that stand out: Mako's own blue is lost on a picture's, one that was chosen is not.
    fn name(&self) -> u32 {
        if self.chosen { self.palette.blue } else { self.palette.primary }
    }

    fn px(&self, dips: f32) -> f32 {
        (dips * self.s).round()
    }
}

/// How bright a colour looks, `0..=1`.
pub(super) fn brightness(rgb: u32) -> f32 {
    let part = |shift: u32| ((rgb >> shift) & 0xFF) as f32 / 255.0;
    part(16) * 0.2126 + part(8) * 0.7152 + part(0) * 0.0722
}

/// How much light a colour gives back, `0..=1`, as contrast is reckoned.
fn light_of(rgb: u32) -> f32 {
    let part = |shift: u32| (((rgb >> shift) & 0xFF) as f32 / 255.0).powf(2.2);
    part(16) * 0.2126 + part(8) * 0.7152 + part(0) * 0.0722
}

/// How well a colour is told from what gives `level` of light, from 1.
fn told_from(rgb: u32, level: f32) -> f32 {
    let own = light_of(rgb);
    (own.max(level) + 0.05) / (own.min(level) + 0.05)
}

/// How much light `picture` gives at `rect`, `0..=1`; `None` when that is out of it.
fn level_at(picture: &IconBitmap, rect: RectF) -> Option<f32> {
    const SIDE: usize = 10;
    let (w, h) = (picture.width as usize, picture.height as usize);
    let (mut all, mut count) = (0.0, 0u32);
    for n in 0..SIDE * SIDE {
        let at = |from: f32, long: f32, n: usize| from + long * (n as f32 + 0.5) / SIDE as f32;
        let (x, y) = (at(rect.x, rect.width, n % SIDE), at(rect.y, rect.height, n / SIDE));
        if x >= 0.0 && y >= 0.0 && (x as usize) < w && (y as usize) < h {
            all += light_of(picture.bgra_premul[y as usize * w + x as usize]);
            count += 1;
        }
    }
    (count > 0).then(|| all / count as f32)
}

/// How much light a page gives for its words to be dark, in the dark and in the light: white words
/// are let go of sooner in the light, and dark ones in the dark.
pub(in crate::sonari) const DARK_EDGE: f32 = 0.40;
pub(in crate::sonari) const LIGHT_EDGE: f32 = 0.28;

/// What each of a page's widgets, at `rects` of `picture`, has behind it. Their words are all light
/// or all dark, as the theme is or the other way where most of the page is better read so; but for
/// those that could not be read then. Each comes with whether its words were light before: they
/// stay so until the other way is clearly better.
pub(in crate::sonari) fn unders(picture: &IconBitmap, rects: &[(RectF, Option<bool>)], dark: bool, edge: f32) -> Vec<Under> {
    const STAYS: f32 = 0.03;
    let levels: Vec<Option<f32>> = rects.iter().map(|&(rect, _)| level_at(picture, rect)).collect();
    let (mut light, mut area) = (0.0, 0.0);
    for ((rect, _), level) in rects.iter().zip(&levels) {
        if let Some(level) = level {
            light += level * rect.width * rect.height;
            area += rect.width * rect.height;
        }
    }
    let kept = |light: bool| if light { STAYS } else { -STAYS };
    let most: i32 = rects.iter().filter_map(|r| r.1).map(|light| if light { 1 } else { -1 }).sum();
    let edge = edge + if most == 0 { 0.0 } else { kept(most > 0) };
    let page = if area > 0.0 { light / area <= edge } else { dark };
    let edge = if page { 0.35 } else { 0.24 };
    rects
        .iter()
        .zip(levels)
        .map(|(&(_, were), level)| match level {
            Some(level) => Under { light: level <= edge + were.map_or(0.0, kept), level },
            None => Under { light: page, level: if page { 0.0 } else { 1.0 } },
        })
        .collect()
}

/// The colours of what is on a widget of `look`, on glass or on the frosted panel in its place.
pub(super) fn ink_of(look: WidgetLook, page: &Palette, glassy: bool, under: Option<Under>, s: f32) -> Ink {
    let mut palette = *page;
    if let Some(light) = under.map(|u| u.light).filter(|light| *light != page.dark) {
        palette = Palette::new(light);
        palette.blue = page.blue;
    }
    let material = look.material();
    let on = match (material, look.tint) {
        (Material::Solid | Material::Tinted, Some(tint)) => Some(brightness(tint) > 0.55),
        _ => None,
    };
    if let Some(bright) = on {
        palette.primary = if bright { 0xF2_000000 } else { 0xFF_FFFFFF };
        palette.dark = !bright;
    }
    if glassy || on.is_some() || material == Material::Bare {
        // A picture shows through: the grey of a page would be lost on it.
        palette.secondary = with_alpha(palette.primary, 0.74);
        palette.muted = with_alpha(palette.primary, 0.5);
    }
    if let Some(accent) = look.accent {
        palette.blue = 0xFF00_0000 | accent;
    } else if glassy && palette.dark {
        // Lighter over a picture, which may be as blue as it is.
        palette.blue = mix_argb(palette.blue, 0xFF_FFFFFF, 0.24);
    }
    palette.blue_hover = palette.blue;
    Ink { palette, chosen: look.accent.is_some(), bare: material == Material::Bare, level: under.map(|u| u.level), s }
}

/// The size digits are measured at.
const DIGITS_AT: f32 = 100.0;

#[derive(Clone, Copy, PartialEq)]
enum Along {
    Left,
    Middle,
    Right,
}

/// How far a point is from the line of two others, less `half` its width (negative on it).
fn off_line((x, y): (f32, f32), a: (f32, f32), b: (f32, f32), half: f32) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((x - a.0) * dx + (y - a.1) * dy) / (dx * dx + dy * dy).max(1e-6)).clamp(0.0, 1.0);
    (x - a.0 - dx * t).hypot(y - a.1 - dy * t) - half
}

/// Part of a ring round `(cx, cy)`, clockwise from the top: `part` of it (`0..=1`), its ends round.
fn ring(canvas: &mut Canvas<'_>, (cx, cy): (f32, f32), radius: f32, wide: f32, part: f32, argb: u32) {
    let half = wide * 0.5;
    let all = radius + half + 1.0;
    let bounds = RectF::new(cx - all, cy - all, all * 2.0, all * 2.0);
    if part >= 0.999 {
        canvas.fill_sdf(bounds, argb, |x, y| ((x - cx).hypot(y - cy) - radius).abs() - half);
    } else if part > 0.0 {
        let sweep = part * TAU;
        let tip = |angle: f32| (cx + angle.sin() * radius, cy - angle.cos() * radius);
        let (from, to) = (tip(0.0), tip(sweep));
        canvas.fill_sdf(bounds, argb, |x, y| {
            let angle = (x - cx).atan2(cy - y).rem_euclid(TAU);
            if angle <= sweep {
                ((x - cx).hypot(y - cy) - radius).abs() - half
            } else {
                (x - from.0).hypot(y - from.1).min((x - to.0).hypot(y - to.1)) - half
            }
        });
    }
}

/// The ring of a timer on a widget at `rect` that has its buttons in the corners under it, `play`
/// the one on the right: its middle and its radius, as large as leaves them clear.
fn ring_over(rect: RectF, play: RectF, s: f32) -> ((f32, f32), f32) {
    let pad = 13.0 * s;
    let (cx, across) = (rect.center_x(), play.center_x() - rect.center_x());
    let mut radius = rect.width.min(rect.height) * 0.5 - pad;
    loop {
        let clear = radius + play.width * 0.5 + 7.0 * s;
        let top = rect.y + pad + radius;
        let low = if clear > across { play.center_y() - (clear * clear - across * across).sqrt() } else { rect.bottom() - pad - radius };
        if top <= low || radius <= 12.0 * s {
            return ((cx, rect.center_y().clamp(top.min(low), low)), radius.max(8.0 * s));
        }
        radius -= 1.0;
    }
}

/// The heading of a widget that has one.
fn title_of<'a>(item: &'a Item, data: &'a StartData, t: &'a SonariStrings) -> &'a str {
    match (&item.view, item.kind) {
        (_, Kind::Favorites) => data.favorites_title.as_deref().unwrap_or(t.start_favorites),
        (_, Kind::Frequent) => t.start_frequent,
        (_, Kind::Reading) => t.start_reading_list,
        (_, Kind::Closed) => t.start_recently_closed,
        (View::Tiles { title, .. } | View::Rows { title, .. }, _) => title,
        (View::Todos { .. }, _) => t.widget_todos,
        _ => "",
    }
}

impl Scene {
    /// One line of words in `rect`, over the picture itself with a shadow.
    #[allow(clippy::too_many_arguments)]
    fn say(&mut self, canvas: &mut Canvas<'_>, ink: &Ink, text: &str, rect: RectF, along: Along, face: FontFace, size: f32, argb: u32) {
        let size = (size * ink.s).round().max(6.0);
        let mut put = |scene: &mut Self, rect: RectF, argb: u32| match along {
            Along::Left => scene.text.draw_text_in_rect(canvas, text, rect, face, size, argb),
            Along::Middle => scene.text.draw_text_centered(canvas, text, rect, face, size, argb),
            Along::Right => scene.text.draw_text_right(canvas, text, rect, face, size, argb),
        };
        if ink.bare {
            let shade = if ink.palette.dark { 0x66_000000 } else { 0x59_FFFFFF };
            for (dx, dy) in [(0.0, 1.0), (0.0, 2.0), (1.0, 1.0), (-1.0, 1.0)] {
                put(self, RectF::new(rect.x + dx * ink.s, rect.y + dy * ink.s, rect.width, rect.height), with_alpha(shade, 0.6));
            }
        }
        put(self, rect, argb);
    }

    /// `say`, in letters a little smaller where that is what it takes for the words to be whole.
    #[allow(clippy::too_many_arguments)]
    fn say_whole(&mut self, canvas: &mut Canvas<'_>, ink: &Ink, text: &str, rect: RectF, along: Along, face: FontFace, size: f32, argb: u32) {
        let px = (size * ink.s).round();
        let wide = self.text.measure_width(text, face, px).ceil();
        let px = if wide > rect.width { (px * (rect.width / wide).max(0.8)).floor() } else { px };
        self.say(canvas, ink, text, rect, along, face, px / ink.s, argb);
    }

    /// How large digits are in `rect`, up to `most` pixels, and how wide that makes them.
    fn digits_fit(&mut self, text: &str, rect: RectF, face: FontFace, most: f32) -> (f32, f32) {
        let mut wide = |c: char| self.text.measure_width(c.encode_utf8(&mut [0; 4]), face, DIGITS_AT);
        let cell = ('0'..='9').map(&mut wide).fold(0.0, f32::max);
        let all: f32 = text.chars().map(|c| if c.is_ascii_digit() { cell } else { wide(c) }).sum();
        // The largest text there is, in pixels.
        let size = (rect.width / all.max(1.0) * DIGITS_AT).min(most).min(rect.height / 0.86).min(476.0).floor().max(8.0);
        (size, all * size / DIGITS_AT)
    }

    /// A time in `rect`, every digit as wide as any other so that it does not dance as it runs;
    /// as large as fits, up to `most` DIPs.
    #[allow(clippy::too_many_arguments)]
    fn digits(&mut self, canvas: &mut Canvas<'_>, ink: &Ink, text: &str, rect: RectF, along: Along, face: FontFace, most: f32, argb: u32) -> RectF {
        const AT: f32 = DIGITS_AT;
        let cell = ('0'..='9').map(|c| self.text.measure_width(c.encode_utf8(&mut [0; 4]), face, AT)).fold(0.0, f32::max);
        let wide = |scene: &mut Self, c: char| if c.is_ascii_digit() { cell } else { scene.text.measure_width(c.encode_utf8(&mut [0; 4]), face, AT) };
        let (size, used) = self.digits_fit(text, rect, face, most * ink.s);
        let k = size / AT;
        let mut x = match along {
            Along::Left => rect.x,
            Along::Middle => rect.x + (rect.width - used) * 0.5,
            Along::Right => rect.right() - used,
        };
        let line = RectF::new(x, rect.center_y() - size * 0.5, used, size);
        for c in text.chars() {
            let own = wide(self, c) * k;
            if c == ':' {
                // Between the digits, not on their foot.
                let (r, cx) = (size * 0.055, x + own * 0.5);
                for up in [0.10, -0.14] {
                    let cy = line.center_y() - size * up + size * 0.02;
                    if ink.bare {
                        canvas.fill_circle(cx, cy + ink.s * 1.5, r * 1.15, 0x40_000000);
                    }
                    canvas.fill_circle(cx, cy, r, argb);
                }
            } else {
                let glyph = c.encode_utf8(&mut [0; 4]).to_string();
                let at = RectF::new(x - own * 0.2, line.y - size * 0.1, own * 1.4, size * 1.2);
                self.say(canvas, ink, &glyph, at, Along::Middle, face, size / ink.s, argb);
            }
            x += own;
        }
        line
    }

    fn mark(&mut self, canvas: &mut Canvas<'_>, ink: &Ink, glyph: char, size: f32, (x, y): (f32, f32), argb: u32) {
        let side = (size * ink.s).round().max(4.0) as u32;
        let mask = self.glyphs.mask(glyph, side);
        if ink.bare {
            canvas.blit_centered_mask(mask, x, y + ink.s * 1.5, 0x50_000000);
        }
        canvas.blit_centered_mask(mask, x, y, argb);
    }

    /// The Start Page on `area`, laid out as `geom`: the parts of `layer`, what is under the
    /// pointer lit.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::sonari) fn draw_start(
        &mut self,
        canvas: &mut Canvas<'_>,
        area: RectF,
        geom: &StartGeom,
        data: &StartData,
        hovered: Option<PageHit>,
        look: &PageLook<'_>,
        layer: StartLayer,
    ) {
        let mut canvas = canvas.with_clip(ClipRect::from_rect_f(area));
        for (n, (panel, item)) in geom.panels.iter().zip(&data.items).enumerate() {
            let here = layer != StartLayer::Middle || !item.lifted;
            if here && canvas.is_visible(with_shadow(panel.rect, look.scale)) {
                self.draw_widget(&mut canvas, geom, n, item, panel, data, hovered, look);
            }
        }
        if layer != StartLayer::Middle {
            self.draw_edges(&mut canvas, geom, data, hovered, look);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_widget(&mut self, canvas: &mut Canvas<'_>, geom: &StartGeom, n: usize, item: &Item, panel: &Panel, data: &StartData, hovered: Option<PageHit>, look: &PageLook<'_>) {
        let s = look.scale;
        let rect = panel.rect;
        if !look.glassy && item.look.material() != Material::Bare {
            frosted(canvas, panel, item.look, look.palette, s);
        }
        let under = look.inks.and_then(|inks| inks.get(&item.id)).copied();
        let ink = ink_of(item.look, look.palette, look.glassy, under, s);
        let own = hovered.filter(|hit| geom.spots.iter().any(|spot| spot.panel == n && spot.hit == *hit));
        let part = match own {
            Some(PageHit::Widget(_, part)) => Some(part),
            _ => None,
        };
        let mut canvas = canvas.with_clip(ClipRect::from_rect_f(rect));
        let t = look.strings;
        let title = title_of(item, data, t);
        if item.title && !title.is_empty() {
            self.say(&mut canvas, &ink, title, heading(rect, s), Along::Left, FontFace::Semibold, 17.0, ink.main());
        }
        match &item.view {
            View::Plain => match item.kind {
                Kind::Search => self.draw_search(&mut canvas, panel, own.is_some(), &ink, look),
                _ => self.draw_listed(&mut canvas, geom, n, item, data, hovered, &ink, look),
            },
            View::Monitor(cells) => self.draw_monitor(&mut canvas, rect, item.title.then_some(t.monitor_title), cells, &ink),
            View::Tiles { .. } | View::Rows { .. } => self.draw_listed(&mut canvas, geom, n, item, data, hovered, &ink, look),
            View::Shortcut(entry) => self.draw_shortcut(&mut canvas, rect, entry.as_ref(), part.is_some(), &ink, look),
            View::Clock { hands: true, now } => self.draw_hands(&mut canvas, inset(rect, ink.px(10.0)), now, &ink),
            View::Clock { hands: false, now } => self.draw_digital(&mut canvas, rect, now, &ink),
            View::World(cities) => self.draw_world(&mut canvas, rect, cities, &ink, look),
            View::Date { weekday, day, month } => self.draw_date(&mut canvas, rect, [weekday, day, month], &ink),
            View::Calendar { title, days, grid, month, today } => self.draw_calendar(&mut canvas, rect, title, days, grid, *month, *today, part, &ink),
            View::Countdown { name, number, unit, date } => self.draw_countdown(&mut canvas, rect, [name, number, unit, date], &ink),
            View::Timer { text, gone, running, over } => self.draw_timer(&mut canvas, rect, text, *gone, *running, *over, part, &ink),
            View::Stopwatch { text, running, fresh } => self.draw_stopwatch(&mut canvas, rect, text, *running, *fresh, part, &ink, look),
            View::Note { text, hint, at } => self.draw_note(&mut canvas, panel, item.scroll, (text, hint), *at, &ink),
            View::Todos { items, hint, writing } => self.draw_todos(&mut canvas, geom, n, items, hint, writing.as_ref(), part, &ink),
            View::Photo { picture, hint } => self.draw_photo(&mut canvas, panel, picture.and_then(|n| look.pictures.get(&n)), hint, &ink),
            View::Computer { cells } => self.draw_computer(&mut canvas, rect, cells, &ink),
            View::Media(media) => self.draw_media(&mut canvas, rect, media, part, &ink, look),
            View::Weather(weather) => self.draw_weather(&mut canvas, rect, weather, &ink),
        }
    }

    fn draw_search(&mut self, canvas: &mut Canvas<'_>, panel: &Panel, over: bool, ink: &Ink, look: &PageLook<'_>) {
        let (rect, s) = (panel.rect, ink.s);
        if over {
            canvas.fill_rounded_rect(rect, panel.radius, with_alpha(ink.main(), 0.06));
        }
        self.mark(canvas, ink, cup::SEARCH, 16.0, (rect.x + 26.0 * s, rect.center_y()), ink.soft());
        let words = RectF::new(rect.x + 46.0 * s, rect.y, rect.width - 60.0 * s, rect.height);
        self.say(canvas, ink, look.strings.address_placeholder, words, Along::Left, FontFace::Regular, 15.0, ink.soft());
    }

    fn draw_monitor(&mut self, canvas: &mut Canvas<'_>, rect: RectF, title: Option<&str>, cells: &[(String, String); 4], ink: &Ink) {
        let s = ink.s;
        let mut top = rect.center_y() - 20.0 * s;
        if let Some(title) = title {
            let line = RectF::new(rect.x + PAD * s, rect.y + 10.0 * s, rect.width - PAD * s * 2.0, 20.0 * s);
            self.say(canvas, ink, title, line, Along::Left, FontFace::Semibold, Typography::FOOTNOTE, ink.soft());
            top = rect.y + 30.0 * s + ((rect.height - 80.0 * s) * 0.5).max(0.0);
        }
        let (size, columns) = self.monitor_columns(rect.width - PAD * s * 2.0, s, cells);
        let mut x = rect.x + PAD * s;
        for ((name, value), (column, wide)) in cells.iter().zip(columns) {
            let at = |y: f32, h: f32| RectF::new(x, top + y * s, wide, h * s);
            self.say_whole(canvas, ink, value, at(0.0, 22.0), Along::Left, FontFace::Semibold, 17.0, ink.main());
            self.say(canvas, ink, name, at(22.0, 16.0), Along::Left, FontFace::Regular, size, ink.soft());
            x += column;
        }
    }

    /// How large the names of the monitor are, and in `inside` pixels how far each of its columns
    /// goes and how wide its words may be: all the same where that is enough, or else as each name
    /// needs. The figures do not count, for the columns to stay where they are as they run.
    fn monitor_columns(&mut self, inside: f32, s: f32, cells: &[(String, String); 4]) -> (f32, [(f32, f32); 4]) {
        let (even, least) = (inside / 4.0, 5.0 * s);
        let mut size = Typography::CAPTION;
        loop {
            let needs: [f32; 4] = std::array::from_fn(|n| {
                let name = self.text.measure_width(&cells[n].0, FontFace::Regular, (size * s).round()).ceil() + s;
                // And what their longest figures need: "1,24 GB", "12,4%".
                name.max([66.0, 44.0, 53.0, 47.0][n] * s)
            });
            if needs.iter().all(|need| need + 8.0 * s <= even) {
                return (size, [(even, even - 8.0 * s); 4]);
            }
            let gap = (inside - needs.iter().sum::<f32>()) / 3.0;
            if gap >= least || size <= 10.0 {
                return (size, needs.map(|need| (need + gap.max(least), need)));
            }
            size -= 1.0;
        }
    }

    /// What a widget lists, as tiles or as lines; said in words when that is nothing.
    #[allow(clippy::too_many_arguments)]
    fn draw_listed(&mut self, canvas: &mut Canvas<'_>, geom: &StartGeom, n: usize, item: &Item, data: &StartData, hovered: Option<PageHit>, ink: &Ink, look: &PageLook<'_>) {
        let s = ink.s;
        let panel = &geom.panels[n];
        let (entries, nothing): (&[Entry], &str) = match &item.view {
            View::Tiles { entries, nothing, .. } | View::Rows { entries, nothing, .. } => (entries, nothing),
            _ => match section_of(item.kind) {
                Some(Section::Favorites) if data.shortcut => (&data.favorites, ""),
                Some(Section::Favorites) => (&data.favorites, look.strings.start_no_favorites),
                Some(section) => (data.section(section), look.strings.widget_nothing_yet),
                None => return,
            },
        };
        if entries.is_empty() && !nothing.is_empty() {
            let rect = panel.rect;
            let line = RectF::new(rect.x + PAD * s, panel.inside.y + 4.0 * s, rect.width - PAD * s * 2.0, 26.0 * s);
            self.say(canvas, ink, nothing, line, Along::Left, FontFace::Regular, Typography::BODY, ink.soft());
        }
        let mut canvas = canvas.with_clip(ClipRect::from_rect_f(panel.inside));
        for spot in geom.spots.iter().filter(|spot| spot.panel == n) {
            if !canvas.is_visible(spot.rect) {
                continue;
            }
            let over = hovered == Some(spot.hit);
            let entry = match spot.hit {
                PageHit::StartAddShortcut => {
                    self.draw_add_shortcut(&mut canvas, spot.rect, look.strings.start_add_shortcut, over, ink);
                    continue;
                }
                PageHit::Start(_, at) | PageHit::Widget(_, Part::Row(at)) => entries.get(at),
                _ => None,
            };
            let Some(entry) = entry else {
                continue;
            };
            // A tile is taller than any line.
            if spot.rect.height > 60.0 * s {
                self.draw_tile(&mut canvas, spot.rect, entry, over, ink, look);
            } else {
                self.draw_line(&mut canvas, spot.rect, entry, over, ink, look);
            }
        }
        if panel.over > 0.0 {
            scroll_mark(&mut canvas, panel, item.scroll * s, ink);
        }
    }

    fn draw_tile(&mut self, canvas: &mut Canvas<'_>, rect: RectF, entry: &Entry, over: bool, ink: &Ink, look: &PageLook<'_>) {
        let s = ink.s;
        if over {
            canvas.fill_rounded_rect(rect, ink.px(10.0), with_alpha(ink.main(), 0.08));
        }
        let icon = RectF::new((rect.center_x() - ICON * s * 0.5).round(), rect.y + 6.0 * s, ink.px(ICON), ink.px(ICON));
        self.draw_entry_icon(canvas, icon, entry, look.icons, &ink.palette);
        let label = RectF::new(rect.x + 4.0 * s, icon.bottom() + 6.0 * s, rect.width - 8.0 * s, 28.0 * s);
        self.label(canvas, ink, &entry.title, label);
    }

    /// A tile's name under it, on two lines at most.
    fn label(&mut self, canvas: &mut Canvas<'_>, ink: &Ink, text: &str, rect: RectF) {
        let size = ink.px(Typography::FOOTNOTE);
        if ink.bare {
            let shade = with_alpha(if ink.palette.dark { 0x80_000000 } else { 0x80_FFFFFF }, 0.7);
            for dy in [1.0, 2.0] {
                let below = RectF::new(rect.x, rect.y + dy * ink.s, rect.width, rect.height);
                self.text.draw_text_two_lines_centered(canvas, text, below, FontFace::Regular, size, shade, None);
            }
        }
        self.text.draw_text_two_lines_centered(canvas, text, rect, FontFace::Regular, size, ink.main(), None);
    }

    fn draw_line(&mut self, canvas: &mut Canvas<'_>, rect: RectF, entry: &Entry, over: bool, ink: &Ink, look: &PageLook<'_>) {
        let s = ink.s;
        if over {
            canvas.fill_rounded_rect(rect, ink.px(8.0), with_alpha(ink.main(), 0.08));
        }
        let side = (rect.height - 12.0 * s).min(28.0 * s).round();
        let icon = RectF::new(rect.x + 8.0 * s, (rect.center_y() - side * 0.5).round(), side, side);
        if entry.url.is_empty() {
            // A file, not a page.
            self.mark(canvas, ink, cup::DOC_FILL, 20.0, (icon.center_x(), icon.center_y()), ink.soft());
        } else {
            self.draw_site_icon(canvas, icon, &entry.url, &entry.title, look.icons, &ink.palette);
        }
        let x = icon.right() + 10.0 * s;
        let wide = rect.right() - x - 8.0 * s;
        if entry.detail.is_empty() {
            let face = if entry.dimmed { FontFace::Semibold } else { FontFace::Regular };
            self.say(canvas, ink, &entry.title, RectF::new(x, rect.y, wide, rect.height), Along::Left, face, Typography::BODY, ink.main());
            return;
        }
        let half = rect.height * 0.5;
        let main = if entry.dimmed { ink.soft() } else { ink.main() };
        self.say(canvas, ink, &entry.title, RectF::new(x, rect.y + 4.0 * s, wide, half - 2.0 * s), Along::Left, FontFace::Semibold, Typography::BODY, main);
        self.say(canvas, ink, &entry.detail, RectF::new(x, rect.y + half, wide, half - 4.0 * s), Along::Left, FontFace::Regular, Typography::FOOTNOTE, ink.soft());
    }

    /// The tile that adds a shortcut, at the end of Favorites.
    fn draw_add_shortcut(&mut self, canvas: &mut Canvas<'_>, rect: RectF, label: &str, over: bool, ink: &Ink) {
        let s = ink.s;
        if over {
            canvas.fill_rounded_rect(rect, ink.px(10.0), with_alpha(ink.main(), 0.08));
        }
        let icon = RectF::new((rect.center_x() - ICON * s * 0.5).round(), rect.y + 6.0 * s, ink.px(ICON), ink.px(ICON));
        let r = ink.px(14.0);
        canvas.fill_rounded_rect(icon, r, with_alpha(ink.main(), if over { 0.2 } else { 0.13 }));
        canvas.stroke_rounded_rect_specular(icon, r, ink.palette.panel_rim, ink.palette.panel_rim_low);
        self.mark(canvas, ink, cup::PLUS, 22.0, (icon.center_x(), icon.center_y()), with_alpha(ink.main(), 0.9));
        self.label(canvas, ink, label, RectF::new(rect.x + 4.0 * s, icon.bottom() + 6.0 * s, rect.width - 8.0 * s, 28.0 * s));
    }

    fn draw_shortcut(&mut self, canvas: &mut Canvas<'_>, rect: RectF, entry: Option<&Entry>, over: bool, ink: &Ink, look: &PageLook<'_>) {
        let s = ink.s;
        let named = rect.height > 90.0 * s;
        let room = rect.height - if named { 46.0 * s } else { 24.0 * s };
        let side = room.min(rect.width - 24.0 * s).min(96.0 * s).round();
        let top = rect.y + (rect.height - side - if named { 24.0 * s } else { 0.0 }) * 0.5;
        let icon = RectF::new((rect.center_x() - side * 0.5).round(), top.round(), side, side);
        let grow = if over { 2.0 * s } else { 0.0 };
        let lit = RectF::new(icon.x - grow, icon.y - grow, side + grow * 2.0, side + grow * 2.0);
        let name = RectF::new(rect.x + 10.0 * s, icon.bottom() + 6.0 * s, rect.width - 20.0 * s, 20.0 * s);
        match entry {
            Some(entry) => {
                self.draw_entry_icon(canvas, lit, entry, look.icons, &ink.palette);
                if named {
                    self.say(canvas, ink, &entry.title, name, Along::Middle, FontFace::Regular, Typography::BODY, ink.main());
                }
            }
            None => {
                canvas.fill_rounded_rect(lit, (side * 0.22).round(), with_alpha(ink.main(), 0.12));
                self.mark(canvas, ink, cup::PLUS, side * 0.4 / s, (lit.center_x(), lit.center_y()), ink.main());
                if named {
                    self.say(canvas, ink, look.strings.widget_choose_page, name, Along::Middle, FontFace::Regular, Typography::FOOTNOTE, ink.soft());
                }
            }
        }
    }

    /// A clock's face in the middle of `rect`, with its hands.
    fn draw_hands(&mut self, canvas: &mut Canvas<'_>, rect: RectF, now: &ClockView, ink: &Ink) {
        let radius = rect.width.min(rect.height) * 0.5;
        let (cx, cy) = (rect.center_x(), rect.center_y());
        canvas.fill_circle(cx, cy, radius, with_alpha(ink.main(), if ink.palette.dark { 0.10 } else { 0.07 }));
        let at = |turn: f32, far: f32| {
            let angle = turn * TAU;
            (cx + angle.sin() * radius * far, cy - angle.cos() * radius * far)
        };
        let line = |canvas: &mut Canvas<'_>, from: (f32, f32), to: (f32, f32), wide: f32, argb: u32| {
            let half = wide * 0.5;
            let by = half + 1.0;
            let bounds = RectF::new(from.0.min(to.0) - by, from.1.min(to.1) - by, (from.0 - to.0).abs() + by * 2.0, (from.1 - to.1).abs() + by * 2.0);
            canvas.fill_sdf(bounds, argb, |x, y| off_line((x, y), from, to, half));
        };
        let small = radius < 34.0 * ink.s;
        for tick in 0..60 {
            let hour = tick % 5 == 0;
            if !hour && small {
                continue;
            }
            let turn = tick as f32 / 60.0;
            let (from, wide, argb) = if hour { (0.84, 0.030, ink.soft()) } else { (0.90, 0.012, with_alpha(ink.main(), 0.32)) };
            line(canvas, at(turn, from), at(turn, 0.93), (radius * wide).max(1.0), argb);
        }
        if radius > 54.0 * ink.s {
            for hour in 1..=12 {
                let (x, y) = at(hour as f32 / 12.0, 0.69);
                let side = radius * 0.4;
                self.say(canvas, ink, &hour.to_string(), RectF::new(x - side * 0.5, y - side * 0.5, side, side), Along::Middle, FontFace::Semibold, radius * 0.19 / ink.s, ink.main());
            }
        }
        let seconds = f32::from(now.second.unwrap_or(0));
        let minutes = f32::from(now.minute) + seconds / 60.0;
        let hours = f32::from(now.hour % 12) + minutes / 60.0;
        for (turn, far, wide) in [(hours / 12.0, 0.50, 0.075), (minutes / 60.0, 0.78, 0.055)] {
            let (root, tip) = ((cx, cy), at(turn, far));
            let wide = (radius * wide).max(1.6);
            // Thin by the middle, as a watch's.
            line(canvas, root, at(turn, 0.18), (wide * 0.45).max(1.0), ink.main());
            line(canvas, at(turn, 0.18), tip, wide, ink.main());
        }
        if now.second.is_some() {
            line(canvas, at(seconds / 60.0 + 0.5, 0.16), at(seconds / 60.0, 0.86), (radius * 0.022).max(1.0), ink.accent());
            canvas.fill_circle(cx, cy, (radius * 0.05).max(1.8), ink.accent());
        } else {
            canvas.fill_circle(cx, cy, (radius * 0.05).max(1.8), ink.main());
        }
    }

    fn draw_digital(&mut self, canvas: &mut Canvas<'_>, rect: RectF, now: &ClockView, ink: &Ink) {
        let s = ink.s;
        let inside = inset(rect, ink.px(14.0));
        let dated = !now.detail.is_empty() && inside.height > 60.0 * s;
        let below = if dated { (inside.height * 0.22).clamp(16.0 * s, 34.0 * s) } else { 0.0 };
        let face = if inside.height > 90.0 * s { FontFace::Regular } else { FontFace::Semibold };
        // The two together in its middle.
        let room = RectF::new(inside.x, inside.y, inside.width, inside.height - below);
        let tall = (self.digits_fit(&now.text, room, face, 190.0 * s).0 * 1.02).min(room.height);
        let time = RectF::new(inside.x, inside.center_y() - (tall + below) * 0.5, inside.width, tall);
        let line = self.digits(canvas, ink, &now.text, time, Along::Middle, face, 190.0, ink.main());
        if dated {
            let y = (line.bottom() + 2.0 * s).min(inside.bottom() - below);
            self.say(canvas, ink, &now.detail, RectF::new(inside.x, y, inside.width, below), Along::Middle, FontFace::Semibold, (below / s * 0.6).clamp(11.0, 18.0), ink.soft());
        }
    }

    fn draw_world(&mut self, canvas: &mut Canvas<'_>, rect: RectF, cities: &[ClockView], ink: &Ink, look: &PageLook<'_>) {
        let s = ink.s;
        let inside = inset(rect, ink.px(14.0));
        if cities.is_empty() {
            self.say(canvas, ink, look.strings.widget_choose_cities, inside, Along::Middle, FontFace::Regular, Typography::BODY, ink.soft());
            return;
        }
        if rect.width > rect.height * 1.5 {
            // Side by side, each with its face.
            let shown = ((inside.width / (84.0 * s)) as usize).clamp(1, cities.len());
            let wide = inside.width / shown as f32;
            let face = (inside.height - 40.0 * s).min(wide - 14.0 * s).max(30.0 * s);
            let top = (inside.center_y() - (face + 40.0 * s) * 0.5).round();
            for (n, city) in cities.iter().take(shown).enumerate() {
                let x = inside.x + wide * n as f32;
                let dial = RectF::new((x + (wide - face) * 0.5).round(), top, face, face);
                self.draw_hands(canvas, dial, city, ink);
                let line = |y: f32| RectF::new(x + 3.0 * s, dial.bottom() + y * s, wide - 6.0 * s, 16.0 * s);
                self.say(canvas, ink, &city.name, line(6.0), Along::Middle, FontFace::Semibold, Typography::FOOTNOTE, ink.main());
                let far = self.city_detail(&city.detail, wide - 6.0 * s, Typography::CAPTION * s);
                self.say(canvas, ink, far, line(22.0), Along::Middle, FontFace::Regular, Typography::CAPTION, ink.soft());
            }
            return;
        }
        let shown = cities.len().min(((inside.height / (40.0 * s)) as usize).max(1));
        // As large as leaves them all in sight.
        let tall = (inside.height / shown as f32).clamp(40.0 * s, 62.0 * s);
        let k = tall / (40.0 * s);
        let top = inside.y + ((inside.height - tall * shown as f32) * 0.5).max(0.0);
        for (n, city) in cities.iter().take(shown).enumerate() {
            let line = RectF::new(inside.x, top + tall * n as f32, inside.width, tall);
            let most = RectF::new(line.right() - 62.0 * s * k, line.y, 62.0 * s * k, tall * 0.95);
            // The name has all that the time leaves.
            let clock = self.digits_fit(&city.text, most, FontFace::Regular, 23.0 * k * s).1.ceil() + 6.0 * s;
            let words = |y: f32, h: f32| RectF::new(line.x, line.y + y * s * k, line.width - clock, h * s * k);
            self.say_whole(canvas, ink, &city.name, words(3.0, 18.0), Along::Left, FontFace::Semibold, Typography::BODY * k.min(1.3), ink.main());
            let far = self.city_detail(&city.detail, line.width - clock, Typography::CAPTION * k.min(1.25) * s);
            self.say_whole(canvas, ink, far, words(20.0, 15.0), Along::Left, FontFace::Regular, Typography::CAPTION * k.min(1.25), ink.soft());
            self.digits(canvas, ink, &city.text, most, Along::Right, FontFace::Regular, 23.0 * k, ink.main());
        }
    }

    /// The day and how far off a city is, or only how far where there is no room for both.
    fn city_detail<'a>(&mut self, detail: &'a str, wide: f32, px: f32) -> &'a str {
        match detail.split_once(", ") {
            Some((_, far)) if self.text.measure_width(detail, FontFace::Regular, px.round()) > wide => far,
            _ => detail,
        }
    }

    fn draw_date(&mut self, canvas: &mut Canvas<'_>, rect: RectF, [weekday, day, month]: [&String; 3], ink: &Ink) {
        let s = ink.s;
        let inside = inset(rect, ink.px(14.0));
        let red = if ink.palette.dark { 0xFF_FF6961 } else { 0xFF_E5352B };
        // As a calendar's, where red can be told from what is behind.
        let red = match (ink.chosen, ink.level) {
            (true, _) => ink.accent(),
            (_, Some(level)) if told_from(red, level) < 2.2 => ink.main(),
            _ => red,
        };
        if rect.width > rect.height * 1.5 {
            // The number, and the words beside it.
            let k = (inside.height / (132.0 * s)).clamp(1.0, 1.7);
            let mut words = 0.0_f32;
            for (text, face, size) in [(weekday, FontFace::Semibold, 17.0), (month, FontFace::Regular, 15.0)] {
                words = words.max(self.text.measure_width(text, face, (size * k * s).round()).ceil() + 2.0 * s);
            }
            // The words are read whole: the number takes what they leave.
            let room = (inside.width - 16.0 * k * s - words).max(inside.width * 0.3).min(inside.height * 1.15);
            let number = RectF::new(inside.x, inside.y, room, inside.height);
            let wide = self.digits_fit(day, number, FontFace::Semibold, 130.0 * k * s).1;
            let left = inside.x + ((inside.width - wide - 16.0 * k * s - words) * 0.5).max(0.0);
            let line = self.digits(canvas, ink, day, RectF { x: left, ..number }, Along::Left, FontFace::Semibold, 130.0 * k, ink.main());
            let x = line.right() + 16.0 * k * s;
            let (wide, mid) = (inside.right() - x, inside.center_y());
            self.say(canvas, ink, weekday, RectF::new(x, mid - 27.0 * k * s, wide, 26.0 * k * s), Along::Left, FontFace::Semibold, 17.0 * k, red);
            self.say(canvas, ink, month, RectF::new(x, mid + 1.0 * s, wide, 24.0 * k * s), Along::Left, FontFace::Regular, 15.0 * k, ink.soft());
            return;
        }
        let line = (inside.height * 0.17).clamp(14.0 * s, 40.0 * s);
        let size = (line / s * 0.78).clamp(11.0, 28.0);
        self.say(canvas, ink, weekday, RectF::new(inside.x, inside.y, inside.width, line), Along::Middle, FontFace::Semibold, size, red);
        let number = RectF::new(inside.x, inside.y + line, inside.width, inside.height - line * 2.0);
        self.digits(canvas, ink, day, number, Along::Middle, FontFace::Semibold, 210.0, ink.main());
        self.say(canvas, ink, month, RectF::new(inside.x, inside.bottom() - line, inside.width, line), Along::Middle, FontFace::Regular, size, ink.soft());
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_calendar(&mut self, canvas: &mut Canvas<'_>, rect: RectF, title: &str, days: &[&'static str; 7], grid: &[Date; 42], month: u8, today: Date, over: Option<Part>, ink: &Ink) {
        let s = ink.s;
        let pad = ink.px(14.0);
        let (previous, next) = calendar_steps(rect, s);
        for (at, glyph, part) in [(previous, cup::CHEVRON_LEFT, Part::Previous), (next, cup::CHEVRON_RIGHT, Part::Next)] {
            if over == Some(part) {
                canvas.fill_circle(at.center_x(), at.center_y(), at.width * 0.5, with_alpha(ink.main(), 0.12));
            }
            self.mark(canvas, ink, glyph, 12.0, (at.center_x(), at.center_y()), ink.soft());
        }
        let head = RectF::new(rect.x + pad, rect.y + 12.0 * s, previous.x - rect.x - pad, 22.0 * s);
        self.say(canvas, ink, title, head, Along::Left, FontFace::Semibold, 14.0, ink.name());
        let inside = RectF::new(rect.x + 10.0 * s, head.bottom() + 4.0 * s, rect.width - 20.0 * s, rect.bottom() - head.bottom() - 12.0 * s);
        // The last week is left out when it is all of the next month.
        let weeks = if grid[35].month == month { 6 } else { 5 };
        let (wide, tall) = (inside.width / 7.0, inside.height / (weeks + 1) as f32);
        let size = (tall / s * 0.52).min(wide / s * 0.5).clamp(8.0, 15.0);
        for (n, day) in days.iter().enumerate() {
            let cell = RectF::new(inside.x + wide * n as f32, inside.y, wide, tall);
            self.say(canvas, ink, day, cell, Along::Middle, FontFace::Semibold, size * 0.86, ink.palette.muted);
        }
        for (n, date) in grid.iter().take(weeks * 7).enumerate() {
            let cell = RectF::new(inside.x + wide * (n % 7) as f32, inside.y + tall * (n / 7 + 1) as f32, wide, tall);
            let own = date.month == month;
            if *date == today {
                canvas.fill_circle(cell.center_x(), cell.center_y(), wide.min(tall) * 0.48, ink.accent());
                self.say(canvas, &Ink { bare: false, ..*ink }, &date.day.to_string(), cell, Along::Middle, FontFace::Semibold, size, 0xFF_FFFFFF);
            } else {
                let argb = if own { ink.main() } else { with_alpha(ink.main(), 0.3) };
                self.say(canvas, ink, &date.day.to_string(), cell, Along::Middle, FontFace::Regular, size, argb);
            }
        }
    }

    fn draw_countdown(&mut self, canvas: &mut Canvas<'_>, rect: RectF, [name, number, unit, date]: [&String; 4], ink: &Ink) {
        let s = ink.s;
        let inside = inset(rect, ink.px(16.0));
        self.say(canvas, ink, name, RectF::new(inside.x, inside.y, inside.width, 20.0 * s), Along::Left, FontFace::Semibold, 14.0, ink.name());
        let foot = if inside.height > 100.0 * s { 16.0 * s } else { 0.0 };
        let middle = RectF::new(inside.x, inside.y + 22.0 * s, inside.width, inside.height - 22.0 * s - foot);
        let line = (middle.height * 0.26).clamp(14.0 * s, 34.0 * s);
        let big = RectF::new(middle.x, middle.y, middle.width, middle.height - line);
        self.digits(canvas, ink, number, big, Along::Left, FontFace::Semibold, 200.0, ink.main());
        self.say(canvas, ink, unit, RectF::new(middle.x, big.bottom(), middle.width, line), Along::Left, FontFace::Semibold, (line / s * 0.7).min(24.0), ink.main());
        if foot > 0.0 {
            self.say(canvas, ink, date, RectF::new(inside.x, inside.bottom() - foot, inside.width, foot), Along::Left, FontFace::Regular, Typography::FOOTNOTE, ink.soft());
        }
    }

    /// A round button with a symbol; `strong` in the accent's colour.
    fn round_button(&mut self, canvas: &mut Canvas<'_>, rect: RectF, glyph: char, over: bool, strong: bool, ink: &Ink) {
        let radius = rect.width * 0.5;
        let (face, sign) = if strong {
            (with_alpha(ink.accent(), if over { 1.0 } else { 0.88 }), 0xFF_FFFFFF)
        } else {
            (with_alpha(ink.main(), if over { 0.22 } else { 0.13 }), ink.main())
        };
        canvas.fill_circle(rect.center_x(), rect.center_y(), radius, face);
        // What points to the right looks off its middle there.
        let nudge = if glyph == cup::PLAY_FILL { rect.width * 0.03 } else { 0.0 };
        self.mark(canvas, &Ink { bare: false, ..*ink }, glyph, rect.width / ink.s * 0.46, (rect.center_x() + nudge, rect.center_y()), sign);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_timer(&mut self, canvas: &mut Canvas<'_>, rect: RectF, text: &str, gone: f32, running: bool, over: bool, hit: Option<Part>, ink: &Ink) {
        let s = ink.s;
        let (play, reset) = timer_buttons(rect, s);
        let beside = rect.width > rect.height * 1.4;
        let argb = if over { ink.palette.warning } else { ink.accent() };
        let pad = ink.px(14.0);
        let (at, radius) = if beside {
            let room = RectF::new(rect.x + pad, rect.y + pad, play.x - rect.x - pad * 2.0, rect.height - pad * 2.0);
            ((room.center_x(), room.center_y()), room.width.min(room.height) * 0.5 - 4.0 * s)
        } else {
            ring_over(rect, play, s)
        };
        let wide = (radius * 0.10).clamp(3.0 * s, 9.0 * s);
        ring(canvas, at, radius, wide, 1.0, with_alpha(ink.main(), 0.14));
        ring(canvas, at, radius, wide, if over { 1.0 } else { 1.0 - gone }, argb);
        let words = RectF::new(at.0 - radius * 0.76, at.1 - radius * 0.5, radius * 1.52, radius);
        self.digits(canvas, ink, text, words, Along::Middle, FontFace::Semibold, 88.0, if over { argb } else { ink.main() });
        self.round_button(canvas, play, if running { cup::PAUSE_FILL } else { cup::PLAY_FILL }, hit == Some(Part::Play), true, ink);
        if gone > 0.0 || over || running {
            self.round_button(canvas, reset, cup::ARROW_CLOCKWISE, hit == Some(Part::Reset), false, ink);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_stopwatch(&mut self, canvas: &mut Canvas<'_>, rect: RectF, text: &str, running: bool, fresh: bool, hit: Option<Part>, ink: &Ink, look: &PageLook<'_>) {
        let s = ink.s;
        let (play, reset) = timer_buttons(rect, s);
        let pad = ink.px(16.0);
        let beside = rect.width > rect.height * 1.4;
        let (right, foot) = if beside { (play.x - pad, rect.bottom() - pad) } else { (rect.right() - pad, play.y - 4.0 * s) };
        let mut room = RectF::new(rect.x + pad, rect.y + pad, right - rect.x - pad, foot - rect.y - pad);
        if room.height > 60.0 * s {
            let line = RectF::new(room.x, room.y, room.width, 18.0 * s);
            self.say(canvas, ink, look.strings.widget_stopwatch, line, Along::Left, FontFace::Semibold, Typography::BODY, ink.soft());
            room = RectF::new(room.x, room.y + 18.0 * s, room.width, room.height - 18.0 * s);
        }
        self.digits(canvas, ink, text, room, if beside { Along::Left } else { Along::Middle }, FontFace::Semibold, if rect.height > 200.0 * s { 150.0 } else { 72.0 }, ink.main());
        self.round_button(canvas, play, if running { cup::PAUSE_FILL } else { cup::PLAY_FILL }, hit == Some(Part::Play), true, ink);
        if !fresh {
            self.round_button(canvas, reset, cup::ARROW_CLOCKWISE, hit == Some(Part::Reset), false, ink);
        }
    }

    /// The words of a note from the row it is scrolled to, with the caret and what is chosen while
    /// it is written; or what to do for some.
    fn draw_note(&mut self, canvas: &mut Canvas<'_>, panel: &Panel, scroll: f32, (text, hint): (&str, &str), at: Option<(usize, usize)>, ink: &Ink) {
        let s = ink.s;
        let (inside, seen) = writing::note_room(panel.rect, s);
        if text.trim().is_empty() && at.is_none() {
            self.mark(canvas, ink, cup::PENCIL, 15.0, (inside.x + 8.0 * s, inside.y + 10.0 * s), ink.soft());
            self.say(canvas, ink, hint, RectF::new(inside.x + 22.0 * s, inside.y, inside.width - 22.0 * s, 20.0 * s), Along::Left, FontFace::Regular, Typography::BODY, ink.soft());
            return;
        }
        let line = writing::NOTE_LINE * s;
        let size = (writing::NOTE_SIZE * s).round();
        let rows = self.note_rows(text, inside.width, s);
        let first = writing::first_row(scroll, rows.len(), seen);
        let chosen = at.map_or(0..0, |(caret, from)| caret.min(from)..caret.max(from));
        let caret = at.map(|(caret, _)| (writing::row_at(&rows, caret), caret));
        for (n, row) in rows.iter().enumerate().skip(first).take(seen) {
            let face = writing::note_face(text, row);
            let rect = RectF::new(inside.x, inside.y + line * (n - first) as f32, inside.width, line);
            let mut along = |to: usize| self.text.measure_width(&text[row.start..to.clamp(row.start, row.end)], face, size);
            if chosen.start < row.end && chosen.end > row.start || (chosen.contains(&row.start) && row.is_empty()) {
                // A line that ends among the words chosen shows that its end is too.
                let past = if chosen.end > row.end { 4.0 * s } else { 0.0 };
                let (from, to) = (along(chosen.start), (along(chosen.end) + past).min(inside.width + past));
                canvas.fill_rounded_rect(RectF::new(rect.x + from, rect.y, (to - from).max(2.0), line), 3.0 * s, with_alpha(ink.accent(), 0.38));
            }
            if let Some((_, caret)) = caret.filter(|(at, _)| *at == n) {
                let x = (rect.x + along(caret).min(inside.width)).round();
                canvas.fill_rect(RectF::new(x, rect.y + 2.0 * s, (1.5 * s).round().max(1.0), line - 4.0 * s), ink.name());
            }
            let more = at.is_none() && n + 1 == first + seen && n + 1 < rows.len();
            let words = text[row.clone()].trim_end();
            let words = if more { Cow::Owned(format!("{words}\u{2026}")) } else { Cow::Borrowed(words) };
            self.say(canvas, ink, &words, rect, Along::Left, face, writing::NOTE_SIZE, ink.main());
        }
    }

    /// `text` in lines no wider than `width` pixels, broken at spaces where there are any.
    pub(in crate::sonari) fn wrapped(&mut self, text: &str, width: f32, size: f32, face: FontFace) -> Vec<String> {
        let mut lines = Vec::new();
        for row in text.split('\n') {
            let mut line = String::new();
            for word in row.split_inclusive(' ') {
                let longer = format!("{line}{word}");
                if self.text.measure_width(longer.trim_end(), face, size) <= width || line.is_empty() && self.text.measure_width(word.trim_end(), face, size) <= width {
                    line = longer;
                    continue;
                }
                if !line.is_empty() {
                    lines.push(std::mem::take(&mut line));
                }
                // A word wider than the whole line is cut where it must.
                for c in word.chars() {
                    line.push(c);
                    if self.text.measure_width(line.trim_end(), face, size) > width && line.chars().count() > 1 {
                        line.pop();
                        lines.push(std::mem::take(&mut line));
                        line.push(c);
                    }
                }
            }
            lines.push(line);
        }
        lines
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_todos(&mut self, canvas: &mut Canvas<'_>, geom: &StartGeom, n: usize, items: &[Todo], hint: &str, writing: Option<&(usize, TextField)>, over: Option<Part>, ink: &Ink) {
        let s = ink.s;
        let panel = &geom.panels[n];
        // One that is only read, as in a private window, asks for nothing and has nothing to click.
        let over = over.filter(|_| !hint.is_empty());
        let mut canvas = canvas.with_clip(ClipRect::from_rect_f(panel.inside));
        let on = |at: usize| matches!(over, Some(Part::Row(n) | Part::Tick(n) | Part::Drop(n)) if n == at);
        for spot in geom.spots.iter().filter(|spot| spot.panel == n && canvas.is_visible(spot.rect)).copied().collect::<Vec<_>>() {
            let rect = spot.rect;
            match spot.hit {
                PageHit::Widget(_, Part::Row(at)) => {
                    let Some(todo) = items.get(at) else {
                        continue;
                    };
                    if on(at) {
                        canvas.fill_rounded_rect(rect, ink.px(8.0), with_alpha(ink.main(), 0.07));
                    }
                    if let Some((_, field)) = writing.filter(|(n, _)| *n == at) {
                        field.draw(&mut self.text, &mut canvas, writing::todo_words(rect, s), &writing::todo_style(ink.accent(), ink.name(), ink.main(), s), true, "");
                        continue;
                    }
                    let argb = if todo.done { ink.palette.muted } else { ink.main() };
                    let cross = if on(at) { rect.height } else { 6.0 * s };
                    let words = RectF::new(rect.x + 32.0 * s, rect.y, rect.width - 32.0 * s - cross, rect.height);
                    self.say(&mut canvas, ink, &todo.text, words, Along::Left, FontFace::Regular, 14.0, argb);
                    if todo.done {
                        let wide = self.text.measure_width(&todo.text, FontFace::Regular, ink.px(14.0)).min(words.width);
                        canvas.fill_rect(RectF::new(words.x, rect.center_y().round(), wide, s.max(1.0).round()), argb);
                    }
                }
                PageHit::Widget(_, Part::Tick(at)) => {
                    let done = items.get(at).is_some_and(|t| t.done);
                    let (cx, cy, r) = (rect.center_x(), rect.center_y(), 9.0 * s);
                    if done {
                        canvas.fill_circle(cx, cy, r, ink.accent());
                        self.mark(&mut canvas, &Ink { bare: false, ..*ink }, cup::CHECKMARK, 10.0, (cx, cy), 0xFF_FFFFFF);
                    } else {
                        let argb = if over == Some(Part::Tick(at)) { ink.accent() } else { ink.soft() };
                        ring(&mut canvas, (cx, cy), r - 0.75 * s, 1.5 * s, 1.0, argb);
                    }
                }
                PageHit::Widget(_, Part::Drop(at)) if on(at) => {
                    let argb = if over == Some(Part::Drop(at)) { ink.main() } else { ink.soft() };
                    self.mark(&mut canvas, ink, cup::XMARK, 10.0, (rect.center_x(), rect.center_y()), argb);
                }
                PageHit::Widget(_, Part::Add) => {
                    if let Some((_, field)) = writing.filter(|(n, _)| *n >= items.len()) {
                        ring(&mut canvas, (rect.x + rect.height * 0.5, rect.center_y()), 9.0 * s - 0.75 * s, 1.5 * s, 1.0, ink.soft());
                        field.draw(&mut self.text, &mut canvas, writing::todo_words(rect, s), &writing::todo_style(ink.accent(), ink.name(), ink.main(), s), true, "");
                        continue;
                    }
                    let argb = if over == Some(Part::Add) { ink.main() } else { ink.soft() };
                    self.mark(&mut canvas, ink, cup::PLUS, 13.0, (rect.x + rect.height * 0.5, rect.center_y()), argb);
                    let words = RectF::new(rect.x + 32.0 * s, rect.y, rect.width - 38.0 * s, rect.height);
                    self.say(&mut canvas, ink, hint, words, Along::Left, FontFace::Regular, 14.0, argb);
                }
                _ => {}
            }
        }
    }

    fn draw_photo(&mut self, canvas: &mut Canvas<'_>, panel: &Panel, picture: Option<&IconBitmap>, hint: &str, ink: &Ink) {
        let (rect, s) = (panel.rect, ink.s);
        let Some(picture) = picture else {
            self.mark(canvas, ink, cup::PHOTO, 30.0, (rect.center_x(), rect.center_y() - 12.0 * s), ink.soft());
            let words = RectF::new(rect.x + 10.0 * s, rect.center_y() + 10.0 * s, rect.width - 20.0 * s, 20.0 * s);
            self.say(canvas, ink, hint, words, Along::Middle, FontFace::Regular, Typography::FOOTNOTE, ink.soft());
            return;
        };
        // A frame of its glass is left round it; it is as large as is needed to fill the rest.
        let frame = if ink.bare { 0.0 } else { ink.px(5.0) };
        let inside = inset(rect, frame);
        let k = (inside.width / picture.width.max(1) as f32).max(inside.height / picture.height.max(1) as f32);
        let (w, h) = (picture.width as f32 * k, picture.height as f32 * k);
        let at = RectF::new(inside.center_x() - w * 0.5, inside.center_y() - h * 0.5, w, h);
        rounded_picture(canvas, picture, at, inside, (panel.radius - frame).max(0.0));
    }

    fn draw_computer(&mut self, canvas: &mut Canvas<'_>, rect: RectF, cells: &[(String, String, f32); 2], ink: &Ink) {
        let s = ink.s;
        let inside = inset(rect, ink.px(12.0));
        let across = rect.width > rect.height * 1.2 || rect.width > 230.0 * s && rect.width > rect.height * 0.8;
        for (n, (name, value, part)) in cells.iter().enumerate() {
            let cell = if across {
                let wide = inside.width * 0.5;
                let tall = inside.height.min(wide + 18.0 * s);
                RectF::new(inside.x + wide * n as f32, inside.center_y() - tall * 0.5, wide, tall)
            } else {
                RectF::new(inside.x, inside.y + inside.height * 0.5 * n as f32, inside.width, inside.height * 0.5)
            };
            let low = cell.height < 86.0 * s;
            let radius = if low { cell.height * 0.5 - 4.0 * s } else { ((cell.height - 20.0 * s) * 0.5).min(cell.width * 0.5) - 5.0 * s };
            let at = if low { (cell.x + radius + 5.0 * s, cell.center_y()) } else { (cell.center_x(), cell.y + radius + 5.0 * s) };
            let wide = (radius * 0.18).clamp(3.0 * s, 9.0 * s);
            let argb = if *part > 0.9 { ink.palette.warning } else { ink.accent() };
            ring(canvas, at, radius, wide, 1.0, with_alpha(ink.main(), 0.14));
            ring(canvas, at, radius, wide, part.clamp(0.0, 1.0), argb);
            let room = radius * 1.3;
            self.digits(canvas, ink, value, RectF::new(at.0 - room * 0.5, at.1 - room * 0.5, room, room), Along::Middle, FontFace::Semibold, (radius / s * 0.42).clamp(12.0, 44.0), ink.main());
            let words = if low {
                let x = at.0 + radius + 10.0 * s;
                RectF::new(x, cell.y, cell.right() - x, cell.height)
            } else {
                RectF::new(cell.x, cell.bottom() - 16.0 * s, cell.width, 16.0 * s)
            };
            self.say_whole(canvas, ink, name, words, if low { Along::Left } else { Along::Middle }, FontFace::Semibold, Typography::FOOTNOTE, ink.soft());
        }
    }

    fn draw_media(&mut self, canvas: &mut Canvas<'_>, rect: RectF, media: &MediaView, over: Option<Part>, ink: &Ink, look: &PageLook<'_>) {
        let s = ink.s;
        if !media.active {
            self.mark(canvas, ink, cup::MUSIC_NOTE, 28.0, (rect.center_x(), rect.center_y() - 12.0 * s), ink.soft());
            let words = RectF::new(rect.x + 10.0 * s, rect.center_y() + 10.0 * s, rect.width - 20.0 * s, 20.0 * s);
            self.say(canvas, ink, look.strings.widget_nothing_playing, words, Along::Middle, FontFace::Regular, Typography::FOOTNOTE, ink.soft());
            return;
        }
        let cover = media_cover(rect, s);
        if cover.width > 0.0 {
            let radius = ink.px(12.0);
            canvas.drop_shadow(cover, radius, 10.0 * s, 3.0 * s, 0x33_000000);
            match look.cover {
                Some(picture) => {
                    let k = (cover.width / picture.width.max(1) as f32).max(cover.height / picture.height.max(1) as f32);
                    let (w, h) = (picture.width as f32 * k, picture.height as f32 * k);
                    let at = RectF::new(cover.center_x() - w * 0.5, cover.center_y() - h * 0.5, w, h);
                    rounded_picture(canvas, picture, at, cover, radius);
                }
                None => {
                    canvas.fill_rounded_rect(cover, radius, with_alpha(ink.main(), 0.12));
                    self.mark(canvas, ink, cup::MUSIC_NOTE, cover.width / s * 0.36, (cover.center_x(), cover.center_y()), ink.soft());
                }
            }
        }
        let words = media_text(rect, s);
        let along = if media_centred(rect, s) { Along::Middle } else { Along::Left };
        let k = words.height / (40.0 * s);
        self.say(canvas, ink, &media.title, RectF::new(words.x, words.y, words.width, 20.0 * k * s), along, FontFace::Semibold, 14.0 * k, ink.main());
        self.say(canvas, ink, &media.artist, RectF::new(words.x, words.y + 20.0 * k * s, words.width, 18.0 * k * s), along, FontFace::Regular, (Typography::FOOTNOTE + 1.0) * k, ink.soft());
        let play = if media.playing { cup::PAUSE_FILL } else { cup::PLAY_FILL };
        for (at, (glyph, part)) in media_buttons(rect, s).into_iter().zip([(cup::BACKWARD_FILL, Part::Previous), (play, Part::Play), (cup::FORWARD_FILL, Part::Next)]) {
            if over == Some(part) {
                canvas.fill_circle(at.center_x(), at.center_y(), at.width * 0.5, with_alpha(ink.main(), 0.14));
            }
            let size = if part == Part::Play { 20.0 } else { 17.0 };
            self.mark(canvas, ink, glyph, size, (at.center_x(), at.center_y()), ink.main());
        }
    }

    fn draw_weather(&mut self, canvas: &mut Canvas<'_>, rect: RectF, weather: &WeatherView, ink: &Ink) {
        let s = ink.s;
        let inside = inset(rect, ink.px(16.0));
        if !weather.said.is_empty() {
            self.mark(canvas, ink, cup::CLOUD, 30.0, (rect.center_x(), rect.center_y() - 14.0 * s), ink.soft());
            let words = RectF::new(rect.x + 12.0 * s, rect.center_y() + 8.0 * s, rect.width - 24.0 * s, 34.0 * s);
            self.text.draw_text_two_lines_centered(canvas, &weather.said, words, FontFace::Regular, ink.px(Typography::FOOTNOTE), ink.soft(), None);
            return;
        }
        let tall = rect.height > 260.0 * s;
        let wide = rect.width > rect.height * 1.4;
        let by_hour = wide && rect.height > 130.0 * s || tall;
        // What is said of now, larger where there is room.
        let k = if tall { 1.3 } else { 1.0 };
        self.say(canvas, ink, &weather.city, RectF::new(inside.x, inside.y, inside.width, 20.0 * k * s), Along::Left, FontFace::Semibold, 15.0 * k, ink.main());
        let warm = RectF::new(inside.x, inside.y + 20.0 * k * s, inside.width * if by_hour { 0.5 } else { 1.0 }, 46.0 * k * s);
        self.say(canvas, ink, &weather.degrees, warm, Along::Left, FontFace::Regular, 40.0 * k, ink.main());
        if by_hour {
            let line = |y: f32, h: f32| RectF::new(inside.x + inside.width * 0.4, inside.y + y * k * s, inside.width * 0.6, h * k * s);
            let said = Typography::FOOTNOTE * k.min(1.15);
            sky(canvas, weather.sky, (inside.right() - 13.0 * k * s, inside.y + 10.0 * k * s), 26.0 * k * s, ink.palette.dark);
            self.say(canvas, ink, &weather.said_sky, line(24.0, 17.0), Along::Right, FontFace::Semibold, said, ink.main());
            self.say(canvas, ink, &weather.range, line(42.0, 17.0), Along::Right, FontFace::Regular, said, ink.soft());
            if tall && !wide {
                // The hours one under the other.
                let top = inside.y + 74.0 * k * s;
                let shown = (((inside.bottom() - top) / (26.0 * s)) as usize).clamp(1, weather.hours.len().max(1));
                let step = ((inside.bottom() - top) / shown as f32).min(38.0 * s);
                canvas.fill_rect(RectF::new(inside.x, (top - 3.0 * s).round(), inside.width, s.max(1.0).round()), with_alpha(ink.main(), 0.14));
                for (n, (when, icon, degrees)) in weather.hours.iter().take(shown).enumerate() {
                    let row = RectF::new(inside.x, top + step * n as f32, inside.width, step);
                    self.say(canvas, ink, when, row, Along::Left, FontFace::Semibold, Typography::BODY, ink.soft());
                    sky(canvas, *icon, (row.center_x(), row.center_y()), 22.0 * s, ink.palette.dark);
                    self.say(canvas, ink, degrees, row, Along::Right, FontFace::Semibold, Typography::BODY + 1.0, ink.main());
                }
                return;
            }
            let each = if tall { 1.7 } else { 1.0 };
            let shown = ((inside.width / (46.0 * each * s)) as usize).clamp(1, weather.hours.len().max(1));
            let step = inside.width / shown as f32;
            // At its foot, or in the middle of what is left.
            let from = inside.y + if tall { 66.0 * k * s } else { 0.0 };
            let y = if tall { from + (inside.bottom() - from - 62.0 * each * s) * 0.5 } else { inside.bottom() - 62.0 * s };
            for (n, (when, icon, degrees)) in weather.hours.iter().take(shown).enumerate() {
                let cell = |dy: f32, h: f32| RectF::new(inside.x + step * n as f32, y + dy * each * s, step, h * each * s);
                self.say(canvas, ink, when, cell(0.0, 16.0), Along::Middle, FontFace::Semibold, Typography::CAPTION * each.min(1.35), ink.soft());
                sky(canvas, *icon, (cell(0.0, 0.0).center_x(), y + 30.0 * each * s), 23.0 * each * s, ink.palette.dark);
                self.say(canvas, ink, degrees, cell(44.0, 18.0), Along::Middle, FontFace::Semibold, Typography::BODY * each.min(1.4), ink.main());
            }
            return;
        }
        let foot = inside.bottom();
        sky(canvas, weather.sky, (inside.x + 12.0 * s, foot - 47.0 * s), 25.0 * s, ink.palette.dark);
        self.say(canvas, ink, &weather.said_sky, RectF::new(inside.x, foot - 34.0 * s, inside.width, 17.0 * s), Along::Left, FontFace::Semibold, Typography::FOOTNOTE, ink.main());
        self.say(canvas, ink, &weather.range, RectF::new(inside.x, foot - 17.0 * s, inside.width, 17.0 * s), Along::Left, FontFace::Regular, Typography::FOOTNOTE, ink.soft());
    }

    /// What stays by the page's edges: Settings and Customize, the picture's credit and the dots
    /// of the pages.
    fn draw_edges(&mut self, canvas: &mut Canvas<'_>, geom: &StartGeom, data: &StartData, hovered: Option<PageHit>, look: &PageLook<'_>) {
        let (s, palette) = (look.scale, look.palette);
        let dark = palette.dark;
        let face = if dark { super::super::night::dusk(0xB8_26262A) } else { 0xC8_FFFFFF };
        for (hit, rect, glyph, label) in [
            (PageHit::StartSettings, geom.settings, cup::GEAR_ALT, None),
            (PageHit::StartCustomize, geom.customize, cup::SLIDER_HORIZONTAL_3, Some(look.strings.start_customize)),
        ] {
            if rect.width <= 0.0 {
                continue;
            }
            let r = (rect.height * 0.5).round();
            canvas.drop_shadow(rect, r, 10.0 * s, 2.0 * s, 0x22_000000);
            canvas.fill_rounded_rect(rect, r, face);
            if hovered == Some(hit) {
                canvas.fill_rounded_rect(rect, r, with_alpha(palette.primary, 0.08));
            }
            canvas.stroke_rounded_rect_specular(rect, r, palette.panel_rim, palette.panel_rim_low);
            let mask = self.glyphs.mask(glyph, (14.0 * s).round() as u32);
            match label {
                Some(label) => {
                    canvas.blit_centered_mask(mask, rect.x + 18.0 * s, rect.center_y(), palette.primary);
                    let text = RectF::new(rect.x + 32.0 * s, rect.y, rect.width - 40.0 * s, rect.height);
                    self.text.draw_text_in_rect(canvas, label, text, FontFace::Regular, (Typography::FOOTNOTE * s).round(), palette.primary);
                }
                None => canvas.blit_centered_mask(mask, rect.center_x(), rect.center_y(), palette.primary),
            }
        }
        if let (Some(rect), Some(credit)) = (geom.credit, look.credit) {
            // Over the picture: a soft shadow under the words so they read on any sky.
            let size = (Typography::CAPTION * s).round();
            let wide = self.text.measure_width(credit, FontFace::Regular, size).min(rect.width);
            let pill = RectF::new(rect.x - 8.0 * s, rect.y, wide + 16.0 * s, rect.height);
            canvas.fill_rounded_rect(pill, (pill.height * 0.5).round(), if dark { 0x66_000000 } else { 0x80_FFFFFF });
            self.text.draw_text_in_rect(canvas, credit, RectF::new(rect.x, rect.y, wide + 2.0, rect.height), FontFace::Regular, size, palette.primary);
        }
        if let (Some((current, _)), Some(first), Some(last)) = (data.pages, geom.dots.first(), geom.dots.last()) {
            let pill = RectF::new(first.x - 5.0 * s, first.y, last.right() - first.x + 10.0 * s, first.height);
            canvas.fill_rounded_rect(pill, (pill.height * 0.5).round(), if dark { 0x59_000000 } else { 0x73_FFFFFF });
            for (n, dot) in geom.dots.iter().enumerate() {
                let much = match (n == current, hovered == Some(PageHit::StartPage(n))) {
                    (true, _) => 1.0,
                    (false, true) => 0.65,
                    _ => 0.35,
                };
                canvas.fill_circle(dot.center_x(), dot.center_y(), if n == current { 4.0 * s } else { 3.4 * s }, with_alpha(palette.primary, much));
            }
        }
    }
}

fn inset(rect: RectF, by: f32) -> RectF {
    RectF::new(rect.x + by, rect.y + by, (rect.width - by * 2.0).max(0.0), (rect.height - by * 2.0).max(0.0))
}

/// The panel of a widget where there is no glass to be had: frosted, as a sheet over the picture.
pub(super) fn frosted(canvas: &mut Canvas<'_>, panel: &Panel, look: WidgetLook, palette: &Palette, s: f32) {
    let (rect, r) = (panel.rect, panel.radius);
    canvas.drop_shadow(rect, r, 18.0 * s, 5.0 * s, 0x26_000000);
    let much = match look.material() {
        Material::Glass => 0.68,
        Material::Clear => 0.36,
        Material::Tinted => 0.82,
        Material::Solid | Material::Bare => 1.0,
    };
    let own = if palette.dark { super::super::night::dusk(0xFF_1C1C1F) } else { 0xFF_FFFFFF };
    let face = look.tint.map_or(own, |tint| mako_ui::color::blend_straight(own, 0xFF00_0000 | tint, if look.material() == Material::Glass { 0.35 } else { 0.8 }));
    canvas.fill_rounded_rect(rect, r, with_alpha(face, much));
    canvas.stroke_rounded_rect_specular(rect, r, palette.panel_rim, palette.panel_rim_low);
}

/// Where a widget's list is, when there is more of it than is seen.
fn scroll_mark(canvas: &mut Canvas<'_>, panel: &Panel, scroll: f32, ink: &Ink) {
    let track = RectF::new(panel.rect.right() - 7.0 * ink.s, panel.inside.y + 4.0 * ink.s, 3.0 * ink.s, panel.inside.height - 14.0 * ink.s);
    let all = track.height + panel.over;
    let tall = (track.height * track.height / all.max(1.0)).max(14.0 * ink.s);
    let y = track.y + (track.height - tall) * (scroll / panel.over).clamp(0.0, 1.0);
    canvas.fill_rounded_rect(RectF::new(track.x, y, track.width, tall), track.width * 0.5, with_alpha(ink.main(), 0.28));
}

/// `picture` at `at`, what of it is in `inside` only, that with round corners.
fn rounded_picture(canvas: &mut Canvas<'_>, picture: &IconBitmap, at: RectF, inside: RectF, radius: f32) {
    let clip = ClipRect::from_rect_f(inside).intersect(canvas.clip);
    let (w, h) = ((clip.x1 - clip.x0).max(0) as usize, (clip.y1 - clip.y0).max(0) as usize);
    if w == 0 || h == 0 {
        return;
    }
    let (ox, oy) = (clip.x0 as f32, clip.y0 as f32);
    let mut pixels = vec![0u32; w * h];
    Canvas::new(&mut pixels, w, h).blit_bitmap(picture, RectF::new(at.x - ox, at.y - oy, at.width, at.height), 1.0);
    let (hw, hh) = (inside.width * 0.5 - radius, inside.height * 0.5 - radius);
    let (cx, cy) = (inside.center_x(), inside.center_y());
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = (((ox + x as f32 + 0.5) - cx).abs() - hw, ((oy + y as f32 + 0.5) - cy).abs() - hh);
            let off = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius;
            let cover = (0.5 - off).clamp(0.0, 1.0);
            if cover <= 0.0 {
                continue;
            }
            let pixel = pixels[y * w + x];
            canvas.blend_pixel(clip.x0 + x as i32, clip.y0 + y as i32, if cover >= 1.0 { pixel } else { faded(pixel, cover) });
        }
    }
}

/// A premultiplied pixel with so much of itself.
pub(super) fn faded(pixel: u32, much: f32) -> u32 {
    let m = (much * 256.0) as u32;
    let part = |shift: u32| ((((pixel >> shift) & 0xFF) * m) >> 8) << shift;
    part(24) | part(16) | part(8) | part(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture whose columns are as light as `grey` says, out of 255.
    fn picture(w: u32, h: u32, grey: impl Fn(u32) -> u32) -> IconBitmap {
        let pixels = (0..w * h).map(|n| 0xFF00_0000 | (grey(n % w) * 0x01_0101)).collect();
        IconBitmap::new(w, h, pixels)
    }

    fn inks(picture: &IconBitmap, rects: &[RectF], dark: bool, were: Option<bool>) -> Vec<bool> {
        let rects: Vec<_> = rects.iter().map(|&r| (r, were)).collect();
        unders(picture, &rects, dark, if dark { DARK_EDGE } else { LIGHT_EDGE }).iter().map(|u| u.light).collect()
    }

    const LEFT: RectF = RectF { x: 0.0, y: 0.0, width: 70.0, height: 40.0 };
    const RIGHT: RectF = RectF { x: 80.0, y: 0.0, width: 20.0, height: 40.0 };

    #[test]
    fn words_are_as_the_theme_says_where_they_can_be_read() {
        for (grey, of_light, of_dark) in [(20, true, true), (150, false, true), (240, false, false)] {
            let page = picture(100, 40, |_| grey);
            assert_eq!(inks(&page, &[LEFT, RIGHT], false, None), [of_light; 2], "{grey}");
            assert_eq!(inks(&page, &[LEFT, RIGHT], true, None), [of_dark; 2], "{grey}");
        }
    }

    #[test]
    fn a_page_is_of_one_ink_but_for_what_could_not_be_read_so() {
        // A little lighter on the right: the light theme alone would have dark words there.
        let near = picture(100, 40, |x| if x < 75 { 100 } else { 155 });
        assert_eq!(inks(&near, &[RIGHT], false, None), [false]);
        assert_eq!(inks(&near, &[LEFT, RIGHT], false, None), [true, true]);
        let far = picture(100, 40, |x| if x < 75 { 100 } else { 240 });
        assert_eq!(inks(&far, &[LEFT, RIGHT], false, None), [true, false]);
    }

    #[test]
    fn words_do_not_turn_and_turn_back_at_the_edge() {
        let level = |grey| level_at(&picture(100, 40, |_| grey), LEFT).unwrap();
        let grey = (0..256).find(|&g| level(g) > 0.28).unwrap();
        let page = picture(100, 40, |_| grey);
        assert_eq!(inks(&page, &[LEFT], false, Some(true)), [true]);
        assert_eq!(inks(&page, &[LEFT], false, Some(false)), [false]);
    }

    #[test]
    fn what_is_out_of_sight_has_no_say() {
        let page = picture(100, 40, |_| 240);
        let away = RectF { y: 400.0, ..LEFT };
        assert_eq!(inks(&page, &[away, RIGHT], true, None), [false, false]);
        assert_eq!(inks(&page, &[away], true, None), [true]);
    }

    #[test]
    fn a_timers_ring_is_on_the_widget_and_clear_of_its_buttons() {
        for s in [1.0f32, 1.5, 2.0] {
            for (w, h) in [(160.0, 160.0), (254.0, 254.0), (332.0, 332.0), (200.0, 260.0), (110.0, 110.0)] {
                let rect = RectF::new(20.0, 30.0, w * s, h * s);
                let (play, _) = timer_buttons(rect, s);
                let ((x, y), radius) = ring_over(rect, play, s);
                assert!(x - radius >= rect.x && x + radius <= rect.right() && y - radius >= rect.y, "{w}x{h} at {s}");
                let apart = (play.center_x() - x).hypot(play.center_y() - y);
                assert!(apart >= radius + play.width * 0.5, "{w}x{h} at {s}");
            }
        }
    }
}
