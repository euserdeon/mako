//! Find on Page, Sonari's own: a small bar over the page's top-right corner with the search field,
//! where it is (`3 of 12`), previous and next, and Done. The engine does the searching and the
//! highlighting; this asks it and shows what it says.

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::{ThemeTokens, Typography};
use mako_ui::widgets::text_field::TextField;
use shell_core::SonariStrings;
use shell_core::i18n::fill;

use super::scene::field_style;

const WIDTH: f32 = 430.0;
const HEIGHT: f32 = 40.0;
const MARGIN: f32 = 12.0;
const PAD: f32 = 12.0;
/// Room around the bar in its layer, for its shadow.
const SHADOW: f32 = 18.0;

/// A search in progress.
pub(super) struct FindBar {
    /// The tab it searches.
    pub tab: u64,
    pub field: TextField,
    /// How many matches, and the active one, counted from 1 (the engine's way; 0 or less: none).
    pub count: i32,
    pub active: i32,
    pub hover: Option<Part>,
}

impl FindBar {
    pub(super) fn new(tab: u64) -> Self {
        let mut field = TextField::new("", 512);
        field.select_all();
        Self {
            tab,
            field,
            count: 0,
            active: 0,
            hover: None,
        }
    }

    /// "3 of 12", "No matches", or nothing before anything is typed.
    pub(super) fn summary(&self, t: &SonariStrings) -> String {
        if self.field.is_empty() {
            String::new()
        } else if self.count <= 0 {
            t.find_none.to_string()
        } else {
            fill(t.find_count, &[&self.active.clamp(1, self.count), &self.count])
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    Field,
    Previous,
    Next,
    Done,
}

/// Where the bar's parts are: the layer over the page, and each part within it.
#[derive(Clone, Debug, Default)]
pub(super) struct Geom {
    /// The layer, in the window.
    pub layer: RectF,
    pub bar: RectF,
    pub field: RectF,
    pub count: RectF,
    pub previous: RectF,
    pub next: RectF,
    pub done: RectF,
}

impl Geom {
    /// The part under `(x, y)` of the window.
    pub(super) fn part_at(&self, x: f32, y: f32) -> Option<Part> {
        let (x, y) = (x - self.layer.x, y - self.layer.y);
        [
            (self.previous, Part::Previous),
            (self.next, Part::Next),
            (self.done, Part::Done),
            (self.field, Part::Field),
        ]
        .into_iter()
        .find(|(rect, _)| rect.contains(x, y))
        .map(|(_, part)| part)
    }

    /// Whether `(x, y)` of the window is on the bar.
    pub(super) fn contains(&self, x: f32, y: f32) -> bool {
        self.bar.contains(x - self.layer.x, y - self.layer.y)
    }
}

pub(super) fn geometry(text: &mut TextEngine, t: &SonariStrings, page: RectF, s: f32) -> Geom {
    let width = (WIDTH * s).round().min(page.width - MARGIN * 2.0 * s);
    let height = (HEIGHT * s).round();
    let margin = (MARGIN * s).round();
    let shadow = (SHADOW * s).round();
    let pad = (PAD * s).round();
    let layer = RectF::new(
        page.right() - margin - width - shadow,
        page.y + margin - shadow,
        width + shadow * 2.0,
        height + shadow * 2.0,
    );
    let bar = RectF::new(shadow, shadow, width, height);
    let size = (Typography::BODY * s).round();
    let done_w = text.measure_width(t.find_done, FontFace::Regular, size).ceil() + 8.0 * s;
    let done = RectF::new(bar.right() - pad - done_w, bar.y, done_w, height);
    let step = (28.0 * s).round();
    let next = RectF::new(done.x - 6.0 * s - step, bar.y + (height - step) * 0.5, step, step);
    let previous = RectF::new(next.x - step, next.y, step, step);
    let count_w = (96.0 * s).round();
    let count = RectF::new(previous.x - 6.0 * s - count_w, bar.y, count_w, height);
    let field_x = bar.x + pad + 24.0 * s;
    let field = RectF::new(field_x, bar.y + 5.0 * s, (count.x - 4.0 * s - field_x).max(40.0 * s), height - 10.0 * s);
    Geom {
        layer,
        bar,
        field,
        count,
        previous,
        next,
        done,
    }
}

/// Draws the bar into a layer of `geom.layer`'s size.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    t: &SonariStrings,
    bar: &FindBar,
    geom: &Geom,
    palette: &ThemeTokens,
    s: f32,
) {
    let dark = palette.dark;
    let radius = (geom.bar.height * 0.5).round();
    super::glass::panel_shadow(canvas, geom.bar, radius, dark, s);
    canvas.fill_rounded_rect(geom.bar, radius, super::glass::popover_fill(dark));
    canvas.stroke_rounded_rect_specular(geom.bar, radius, palette.panel_rim, palette.panel_rim_low);
    let size = (Typography::BODY * s).round();
    let ink = palette.primary;
    // The magnifier.
    text.draw_text_centered(
        canvas,
        "⌕",
        RectF::new(geom.bar.x + PAD * s, geom.bar.y, 20.0 * s, geom.bar.height),
        FontFace::Regular,
        (size * 1.2).round(),
        with_alpha(ink, 0.55),
    );
    bar.field.draw(text, canvas, geom.field, &field_style(palette, s), true, t.find_placeholder);
    let summary = bar.summary(t);
    text.draw_text_right(canvas, &summary, geom.count, FontFace::Regular, size, with_alpha(ink, 0.55));
    let can = bar.count > 0;
    for (rect, glyph, part) in [(geom.previous, "‹", Part::Previous), (geom.next, "›", Part::Next)] {
        if bar.hover == Some(part) && can {
            canvas.fill_rounded_rect(rect, (7.0 * s).round(), with_alpha(ink, 0.10));
        }
        let ink = if can { ink } else { with_alpha(ink, 0.30) };
        text.draw_text_centered(canvas, glyph, rect, FontFace::Semibold, (size * 1.5).round(), ink);
    }
    if bar.hover == Some(Part::Done) {
        let pill = RectF::new(geom.done.x - 4.0 * s, geom.done.y + 8.0 * s, geom.done.width + 8.0 * s, geom.done.height - 16.0 * s);
        canvas.fill_rounded_rect(pill, (7.0 * s).round(), with_alpha(ink, 0.10));
    }
    text.draw_text_centered(canvas, t.find_done, geom.done, FontFace::Semibold, size, palette.blue);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_reads_where_the_search_is() {
        let t = shell_core::i18n::sonari_strings_in(shell_core::Language::EnUs);
        let mut bar = FindBar::new(1);
        assert_eq!(bar.summary(t), "");
        bar.field.set_text("x");
        assert_eq!(bar.summary(t), "No matches");
        bar.count = 12;
        bar.active = 3;
        assert_eq!(bar.summary(t), "3 of 12");
        bar.active = 0;
        assert_eq!(bar.summary(t), "1 of 12", "before the engine says which");
    }
}
