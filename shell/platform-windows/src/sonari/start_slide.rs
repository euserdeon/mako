//! The Start Page as it was last drawn: its middle (the picture, the widgets) is kept, and each
//! frame, a bar sliding or not, only moves it and draws what is live over it (the edges, what is
//! under the pointer). Drawn whole it costs more than a frame has at 120 Hz: it is drawn ahead, a
//! few rows at a time, while another page is in front, and after that only where a widget changed.

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::geom::RectF;
use shell_core::i18n::Language;
use shell_core::{Appearance, IconBitmap};

use super::pages::{PageHit, StartLayer};
use super::scene::Scene;
use super::start_backdrop::Piece;
use super::widgets::draw::PageLook;
use super::widgets::{StartData, StartGeom, start_geometry};

/// All the middle of the Start Page is drawn from besides what it shows: with the same it would
/// look the same.
#[derive(Clone, PartialEq)]
pub(super) struct ShotKey {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    pub scroll: f32,
    pub dark: bool,
    /// It is the darker dark look.
    pub deeper: bool,
    pub look: Appearance,
    pub lang: Language,
    /// Counts the pictures behind it, and the sites' icons.
    pub picture: u64,
    pub icons: u64,
}

/// The Start Page's middle as last drawn, what it showed and how it was laid out.
pub(super) struct StartShot {
    pub key: ShotKey,
    pub data: StartData,
    pub geom: StartGeom,
    pub pixels: Vec<u32>,
    /// The rows drawn so far, from the top.
    pub drawn: usize,
}

impl StartShot {
    /// One to be drawn, on the memory of the one before it.
    pub(super) fn new(key: ShotKey, data: StartData, geom: StartGeom, before: Option<Self>) -> Self {
        let mut pixels = before.map(|b| b.pixels).unwrap_or_default();
        pixels.resize(key.width as usize * key.height as usize, 0);
        Self { key, data, geom, pixels, drawn: 0 }
    }

    pub(super) fn area(&self) -> RectF {
        RectF::new(0.0, 0.0, self.key.width, self.key.height)
    }

    pub(super) fn is_whole(&self) -> bool {
        self.drawn >= self.key.height as usize
    }

    /// The next `rows` to draw, which count as drawn from now on.
    pub(super) fn next_rows(&mut self, rows: usize) -> Option<RectF> {
        let (from, to) = (self.drawn, (self.drawn.saturating_add(rows)).min(self.key.height as usize));
        self.drawn = to;
        (from < to).then(|| RectF::new(0.0, from as f32, self.key.width, (to - from) as f32))
    }

    /// It is to show `data`, laid out as `geom`, from now on: where it does not yet, in pixels.
    pub(super) fn take(&mut self, data: &StartData, geom: StartGeom) -> Vec<RectF> {
        let parts = self.geom.differs(&self.data, &geom, data, self.key.scale);
        if self.data != *data {
            self.data = data.clone();
        }
        self.geom = geom;
        parts
    }
}

/// What the Start Page is painted with, wherever it is painted.
pub(super) struct Painter<'a> {
    pub scene: &'a mut Scene,
    pub picture: Option<&'a IconBitmap>,
    pub look: PageLook<'a>,
    /// How wide the picture's credit is.
    pub credit: f32,
}

impl Painter<'_> {
    /// Draws `layer` of the page on `area`, laid out as `geom`, its picture's top left at `at`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint(&mut self, canvas: &mut Canvas<'_>, area: RectF, at: (f32, f32), geom: &StartGeom, data: &StartData, hovered: Option<PageHit>, layer: StartLayer) {
        match self.picture {
            Some(p) => copy(canvas, area, &p.bgra_premul, p.width as usize, at),
            None => backdrop(canvas, area, None, self.look.palette.dark),
        }
        self.scene.draw_start(canvas, area, geom, data, hovered, &self.look, layer);
    }

    /// Draws `part` of `shot`.
    pub(super) fn draw_part(&mut self, shot: &mut StartShot, part: RectF) {
        let area = shot.area();
        let mut canvas = Canvas::new(&mut shot.pixels, area.width as usize, area.height as usize);
        let mut canvas = canvas.with_clip(ClipRect::from_rect_f(part));
        self.paint(&mut canvas, area, (0.0, 0.0), &shot.geom, &shot.data, None, StartLayer::Middle);
    }

    /// Draws on `shot` the next `rows` it has not. Whether there were any.
    pub(super) fn draw_rows(&mut self, shot: &mut StartShot, rows: usize) -> bool {
        let next = shot.next_rows(rows);
        if let Some(part) = next {
            self.draw_part(shot, part);
        }
        next.is_some()
    }

    /// Puts `shot` on `page`, moved by `by`, with all that is live over it: the parts that stay by
    /// the page's edges, and what is under the pointer.
    pub(super) fn show(&mut self, canvas: &mut Canvas<'_>, page: RectF, geom: &StartGeom, shot: &StartShot, by: (f32, f32), hovered: Option<PageHit>) {
        copy(canvas, page, &shot.pixels, shot.key.width as usize, by);
        let lit = hovered.and_then(|hit| geom.lit(hit));
        for part in geom.edges(self.credit, self.look.scale).chain(lit) {
            let clip = ClipRect::from_rect_f(part).intersect(ClipRect::from_rect_f(page));
            self.paint(&mut canvas.with_clip(clip), page, by, geom, &shot.data, hovered, StartLayer::Whole);
        }
    }
}

/// The page to draw `geom`'s middle on so that it is only moved from there: the largest it gets
/// (`whole`), else (a narrow window) `page` itself. How it is laid out there, and how far it moves.
pub(super) fn drawn_on(whole: RectF, page: RectF, geom: &StartGeom, data: &StartData, scroll: f32, s: f32) -> Option<(RectF, StartGeom, (f32, f32))> {
    let own = RectF::new(0.0, 0.0, page.width.ceil(), page.height.ceil());
    [whole, own].into_iter().find_map(|area| {
        let mut there = start_geometry(area, s, data, scroll);
        // One with nothing on it to go by is moved as its middle and its top are.
        let empty = ((page.x + page.width * 0.5).round() - (area.width * 0.5).round(), page.y);
        let by = if there.panels.is_empty() && geom.panels.is_empty() { empty } else { there.moved_to(geom)? };
        there.over = geom.over.iter().map(|p| Piece { rect: RectF::new(p.rect.x - by.0, p.rect.y - by.1, p.rect.width, p.rect.height), ..*p }).collect();
        Some((area, there, by))
    })
}

/// Copies the opaque `pixels` (`width` across), their top left at `at`, onto what they cover of
/// `area`.
pub(super) fn copy(canvas: &mut Canvas<'_>, area: RectF, pixels: &[u32], width: usize, at: (f32, f32)) {
    if width == 0 {
        return;
    }
    let height = pixels.len() / width;
    let (ox, oy) = (at.0.round() as i32, at.1.round() as i32);
    let clip = ClipRect::from_rect_f(area).intersect(canvas.clip);
    let (x0, x1) = (clip.x0.max(ox).max(0), clip.x1.min(ox + width as i32).min(canvas.width as i32));
    let (y0, y1) = (clip.y0.max(oy).max(0), clip.y1.min(oy + height as i32).min(canvas.height as i32));
    if x0 >= x1 {
        return;
    }
    for y in y0..y1 {
        let from = (y - oy) as usize * width;
        let to = y as usize * canvas.width;
        canvas.pixels[to + x0 as usize..to + x1 as usize]
            .copy_from_slice(&pixels[from + (x0 - ox) as usize..from + (x1 - ox) as usize]);
    }
}

/// What is behind the Start Page on `area`: `picture`, made once for the page at its largest (no
/// sidebar, no bars) and centred across, so it moves with the panels over it and is never made
/// again for a bar; the theme's colours where there is none.
pub(super) fn backdrop(canvas: &mut Canvas<'_>, area: RectF, picture: Option<&IconBitmap>, dark: bool) {
    if picture.is_none_or(|p| (p.width as f32) < area.width || (p.height as f32) < area.height) {
        let (top, bottom) = if dark { (super::night::dusk(0xFF_1B2433), super::night::dusk(0xFF_0F1016)) } else { (0xFF_E6EDF8, 0xFF_F7F1FA) };
        canvas.fill_rounded_gradient(area, 0.0, top, bottom);
    }
    if let Some(p) = picture.filter(|p| p.width > 1) {
        copy(canvas, area, &p.bgra_premul, p.width as usize, (area.x + (area.width - p.width as f32) * 0.5, area.y));
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use mako_ui::tokens::ThemeTokens as Palette;
    use shell_ports::FontSourcePort;

    use super::super::pages::Section;
    use super::super::widgets::View;
    use super::super::widgets::tests::page;
    use super::*;
    use crate::finder_fonts::Win32FontSource;

    fn data(measured: &str) -> StartData {
        let mut data = page(12, 0, 0, 6);
        data.credit = true;
        data.items[1].view = View::Monitor(std::array::from_fn(|_| ("n".into(), measured.into())));
        data
    }

    /// A picture with a different colour in every pixel, so one out of place shows.
    fn picture(w: u32, h: u32) -> IconBitmap {
        IconBitmap::new(w, h, (0..w * h).map(|n| 0xFF00_0000 | (((n % w) * 7) & 0xFF) << 16 | (((n / w) * 5) & 0xFF) << 8 | 0x40).collect())
    }

    fn key(area: RectF, scale: f32, dark: bool) -> ShotKey {
        ShotKey {
            width: area.width,
            height: area.height,
            scale,
            scroll: 0.0,
            dark,
            deeper: false,
            look: Appearance::default(),
            lang: Language::default(),
            picture: 0,
            icons: 0,
        }
    }

    #[test]
    fn kept_the_page_looks_as_it_does_drawn_again() {
        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        let (icons, pictures) = (HashMap::new(), HashMap::new());
        let strings = shell_core::sonari_strings_in(Language::default());
        // Long enough to run under the panels.
        let credit = "P".repeat(48);
        for (dark, s) in [(false, 1.0f32), (true, 1.0), (true, 1.5)] {
            let px = |dips: f32| (dips * s).round();
            let (w, h, tall) = (px(1340.0) as usize, px(678.0) as usize, px(730.0) as usize);
            let whole = RectF::new(0.0, 0.0, w as f32, h as f32);
            let picture = picture(w as u32, h as u32);
            let palette = Palette::from_appearance(&Appearance::default(), dark);
            let (before, data) = (data("1"), data("22"));
            let mut shot = StartShot::new(key(whole, s, dark), before.clone(), start_geometry(whole, s, &before, 0.0), None);
            let mut with = |act: &mut dyn FnMut(&mut Painter<'_>)| {
                let look = PageLook {
                    strings,
                    palette: &palette,
                    scale: s,
                    icons: &icons,
                    pictures: &pictures,
                    cover: None,
                    credit: Some(&credit),
                    glassy: false,
                    inks: None,
                };
                act(&mut Painter { scene: &mut scene, picture: Some(&picture), look, credit: 420.0 * s });
            };
            // Drawn a few rows at a time, then the monitor measured something else.
            with(&mut |p| while p.draw_rows(&mut shot, 100) {});
            assert!(shot.is_whole());
            let parts = shot.take(&data, start_geometry(whole, s, &data, 0.0));
            assert!(!parts.is_empty() && parts.iter().all(|r| r.height < 200.0 * s), "only the monitor: {parts:?}");
            with(&mut |p| parts.iter().for_each(|&part| p.draw_part(&mut shot, part)));
            assert!(shot.take(&data, start_geometry(whole, s, &data, 0.0)).is_empty(), "once");
            // The tab row coming down, then the sidebar part of the way open.
            for (left, top) in [(0.0, 52.0), (0.0, 69.0), (0.0, 86.0), (120.0, 86.0), (240.0, 52.0)] {
                let page = RectF::new(px(left), px(top), w as f32 - px(left), tall as f32 - px(top));
                let geom = start_geometry(page, s, &data, 0.0);
                let (area, _, by) = drawn_on(whole, page, &geom, &data, 0.0, s).expect("only moved");
                assert_eq!(area, whole);
                let credit = geom.credit.expect("a credit");
                assert!(geom.panels.iter().any(|p| p.rect.bottom() > credit.y && p.rect.x < 420.0 * s), "the credit runs under a panel");
                for hovered in [
                    None,
                    Some(PageHit::StartSearch),
                    Some(PageHit::StartAddShortcut),
                    Some(PageHit::StartCustomize),
                    Some(PageHit::Start(Section::Favorites, 3)),
                    Some(PageHit::Start(Section::Closed, 1)),
                ] {
                    let (mut again, mut kept) = (vec![0u32; w * tall], vec![0u32; w * tall]);
                    with(&mut |p| {
                        p.paint(&mut Canvas::new(&mut again, w, tall), page, by, &geom, &data, hovered, StartLayer::Whole);
                        p.show(&mut Canvas::new(&mut kept, w, tall), page, &geom, &shot, by, hovered);
                    });
                    let wrong = again.iter().zip(&kept).filter(|(a, b)| a != b).count();
                    assert_eq!(wrong, 0, "{page:?} {hovered:?} dark {dark} at {s}");
                }
            }
        }
    }

    #[test]
    fn a_narrow_page_is_drawn_on_its_own_size() {
        let data = data("1");
        let whole = RectF::new(0.0, 0.0, 900.0, 678.0);
        // The sidebar leaves it no room for the same column.
        let page = RectF::new(240.0, 52.0, 660.0, 626.0);
        let geom = start_geometry(page, 1.0, &data, 0.0);
        let (area, _, by) = drawn_on(whole, page, &geom, &data, 0.0, 1.0).expect("drawn as it is");
        assert_eq!((area.width, area.height, by), (660.0, 626.0, (240.0, 52.0)));
    }

    #[test]
    fn a_page_laid_out_differently_is_not_only_moved() {
        let data = data("1");
        let whole = start_geometry(RectF::new(0.0, 0.0, 900.0, 678.0), 1.0, &data, 0.0);
        // The sidebar leaves a narrow window no room for the same column.
        let narrow = start_geometry(RectF::new(240.0, 52.0, 660.0, 678.0), 1.0, &data, 0.0);
        assert!(whole.moved_to(&narrow).is_none());
    }

    #[test]
    fn an_empty_page_is_moved_by_its_middle_and_its_top() {
        let data = StartData::default();
        let (whole, page) = (RectF::new(0.0, 0.0, 900.0, 678.0), RectF::new(240.0, 52.0, 660.0, 626.0));
        let geom = start_geometry(page, 1.0, &data, 0.0);
        let (area, _, by) = drawn_on(whole, page, &geom, &data, 0.0, 1.0).expect("moved");
        assert_eq!((area, by), (whole, (120.0, 52.0)));
    }
}
