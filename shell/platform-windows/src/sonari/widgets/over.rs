//! What is over the Start Page while it is arranged: the lines and the marks of what is chosen, the
//! widgets that are carried, the bar and the panel. It is drawn on each frame over the page as it
//! is kept, and only where it changed.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::text::FontFace;
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use mako_ui::widgets::button::{ButtonLook, ButtonVariant, draw_button};
use mako_ui::widgets::segmented::{Segment, draw_segmented_sized};
use mako_ui::widgets::slider::{SliderLook, draw_slider_track_and_knob};
use mako_ui::widgets::switch::{SwitchLook, TRACK_HEIGHT, TRACK_WIDTH, draw_switch};
use mako_ui::widgets::text_field::{SearchFieldLook, TextInputLook, draw_search_field, draw_text_input};
use shell_core::i18n::Language;
use shell_core::sonari::start::layout::{Align, Guide};
use shell_core::sonari::start::{Kind, Material, Size, WidgetKind, WidgetLook};
use shell_core::{Appearance, IconBitmap};

use super::draw::{PageLook, frosted, ink_of};
use super::live::today;
use super::panel::{BarView, COLORS, Card, PanelHit, PanelView, RADIUS, Row, Sign, Tab, color_at, preview};
use super::rows::kind_name;
use super::{Item, Laid, Panel, StartData, StartGeom, View, on_page, sample, scaled, start_geometry};
use crate::sonari::SonariApp;
use crate::sonari::scene::Scene;

/// How far from a widget the grid is seen while it is carried, in DIPs.
const SEEN: f32 = 132.0;
/// How far the shadow of a widget that is carried goes.
const LIFT: f32 = 44.0;
/// The room its marks take round a widget.
const MARKS: f32 = 16.0;
/// How long the gallery's previews are made for in a frame.
const PREVIEWS_FOR: Duration = Duration::from_millis(3);

/// Something over the page, in the window's pixels.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::sonari) enum Over {
    /// The grid's points round what is carried: a step apart, one of them at `at`.
    Points { round: RectF, step: f32, at: (f32, f32) },
    /// A widget that is carried, or comes, or goes: the page's `n`th.
    Lifted { n: usize, panel: Panel, item: Box<Item> },
    /// What a widget is marked with, chosen or only under the pointer.
    Marks { rect: RectF, radius: f32, chosen: bool, badge: bool, grip: bool, locked: bool },
    /// A line what is carried was drawn to.
    Line(RectF),
    Choosing(RectF),
    Bar(BarView),
    Panel(Box<PanelView>),
}

/// The rectangle round the two.
fn round(a: RectF, b: RectF) -> RectF {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    RectF::new(x, y, a.right().max(b.right()) - x, a.bottom().max(b.bottom()) - y)
}

fn grown(rect: RectF, by: f32) -> RectF {
    RectF::new(rect.x - by, rect.y - by, rect.width + by * 2.0, rect.height + by * 2.0)
}

/// Where the badge that takes a widget away is.
pub(super) fn badge(rect: RectF, s: f32) -> RectF {
    let side = (22.0 * s).round();
    RectF::new((rect.x - 7.0 * s).round(), (rect.y - 7.0 * s).round(), side, side)
}

impl Over {
    /// All the window it is drawn on.
    pub(in crate::sonari) fn covers(&self, s: f32) -> RectF {
        match self {
            Self::Points { round, .. } => *round,
            Self::Lifted { panel, item, .. } => grown(scaled(panel.rect, item.pop), LIFT * s),
            Self::Marks { rect, .. } => grown(*rect, MARKS * s),
            Self::Line(rect) | Self::Choosing(rect) => grown(*rect, 2.0),
            Self::Bar(bar) => grown(bar.rect, 6.0 * s),
            Self::Panel(panel) => grown(panel.geom.rect, 6.0 * s),
        }
    }
}

/// Where the window is not as it was, with `now` over the page in place of `was`.
pub(in crate::sonari) fn changed(was: &[Over], now: &[Over], s: f32) -> Vec<RectF> {
    let gone = was.iter().filter(|o| !now.contains(o));
    gone.chain(now.iter().filter(|o| !was.contains(o))).map(|o| o.covers(s)).collect()
}

/// The gallery's widgets, small, as they were last made.
#[derive(Default)]
pub(in crate::sonari) struct Previews {
    pictures: HashMap<(Kind, Size), IconBitmap>,
    /// The picture some of them show.
    sample: HashMap<u64, IconBitmap>,
    of: Option<(Appearance, bool, u32, Language)>,
    /// Counts those made.
    pub made: u64,
    /// Some that are seen are still to be made.
    pub due: bool,
}

impl SonariApp {
    /// What is over the page as it is now, the page showing `data` laid out as `geom`.
    pub(in crate::sonari) fn overlay(&self, data: &StartData, geom: &StartGeom) -> Vec<Over> {
        let Some(editing) = &self.editing else {
            return Vec::new();
        };
        let (page, s, edit) = (self.layout.page, self.scale, &editing.edit);
        let mut over = Vec::new();
        let on_top = || geom.panels.iter().zip(&data.items).enumerate().filter(|(_, (_, item))| item.lifted);
        let step = edit.page().grid.step();
        if edit.is_carrying()
            && step > 1
            && let Some(round) = on_top().filter(|(_, (_, i))| edit.selected.contains(&i.id)).map(|(_, (p, _))| p.rect).reduce(round)
        {
            // As close as they can be told apart.
            let step = step as f32 * if step < 16 { 2.0 } else { 1.0 } * s;
            over.push(Over::Points { round: grown(round, SEEN * s), step, at: ((page.x + page.width * 0.5).round(), page.y - self.start_scroll) });
        }
        over.extend(on_top().map(|(n, (panel, item))| Over::Lifted { n, panel: *panel, item: Box::new(item.clone()) }));
        if !editing.over {
            let carrying = edit.is_holding() && edit.is_carrying();
            for (panel, item) in geom.panels.iter().zip(&data.items) {
                let chosen = edit.selected.contains(&item.id);
                let hovered = editing.over_widget == Some(item.id) && !edit.is_holding();
                let Some(widget) = edit.page().widget(item.id).filter(|_| chosen || hovered) else {
                    continue;
                };
                let alone = chosen && edit.selected.len() == 1;
                let marked = !carrying && item.pop > 0.9;
                over.push(Over::Marks {
                    rect: scaled(panel.rect, item.pop),
                    radius: panel.radius,
                    chosen,
                    badge: marked && (alone || hovered) && !widget.locked,
                    grip: marked && alone && !widget.locked,
                    locked: marked && widget.locked,
                });
            }
            let at = |x: f32, y: f32, w: f32, h: f32| on_page(RectF::new(x, y, w, h), page, s, self.start_scroll);
            let thin = s.round().max(1.0);
            over.extend(edit.guides.iter().map(|guide| {
                Over::Line(match *guide {
                    Guide::Down { x, from, to } => RectF { width: thin, ..at(x as f32, from as f32, 0.0, (to - from) as f32) },
                    Guide::Across { y, from, to } => RectF { height: thin, ..at(from as f32, y as f32, (to - from) as f32, 0.0) },
                })
            }));
            over.extend(edit.choosing.map(|r| Over::Choosing(at(r.x, r.y, r.width, r.height))));
        }
        if editing.bar_in.value > 0.002 {
            over.push(Over::Bar(editing.bar.clone()));
        }
        if editing.panel_there() {
            over.push(Over::Panel(Box::new(editing.panel_view())));
        }
        over
    }

    /// Makes some of the gallery's previews that are seen and are not there yet.
    pub(super) fn preview_cards(&mut self, data: &StartData) {
        let of = (self.appearance, self.dark(), self.scale.to_bits(), self.lang);
        let (s, lang, t) = (self.scale, self.lang, self.strings());
        let Some(editing) = &mut self.editing else {
            return;
        };
        editing.previews.due = false;
        if editing.tab != Tab::Widgets || !editing.panel_there() || editing.over {
            return;
        }
        if editing.previews.of.as_ref() != Some(&of) {
            editing.previews.pictures.clear();
            editing.previews.of = Some(of);
        }
        if editing.previews.sample.is_empty() {
            editing.previews.sample.insert(sample::PICTURE, sample::picture());
        }
        let list = editing.geom.list;
        let mut missing: Vec<(Card, RectF)> = Vec::new();
        for (row, rect) in editing.rows.iter().zip(&editing.geom.rows) {
            if let Row::Cards(cards) = row
                && rect.bottom() > list.y
                && rect.y < list.bottom()
            {
                let there = &editing.previews.pictures;
                missing.extend(cards.iter().copied().zip(row.parts(*rect, s)).filter(|(c, _)| !there.contains_key(&(c.kind, c.size))));
            }
        }
        if missing.is_empty() {
            return;
        }
        let (began, count) = (Instant::now(), missing.len());
        let palette = self.palette();
        let mut made = 0;
        for (card, rect) in missing {
            if made > 0 && began.elapsed() > PREVIEWS_FOR {
                break;
            }
            let view = sample::view(card.kind, t, lang, today()).unwrap_or_else(|| match card.kind {
                Kind::Folder => View::Tiles {
                    title: t.widget_folder.to_string(),
                    entries: data.favorites.iter().filter(|e| e.folder.is_none()).take(8).cloned().collect(),
                    nothing: t.widget_nothing_yet.to_string(),
                },
                Kind::Shortcut => View::Shortcut(data.favorites.iter().find(|e| e.folder.is_none()).cloned()),
                kind @ (Kind::Tabs | Kind::Downloads) => self.view(0, &WidgetKind::new(kind, today())),
                _ => View::Plain,
            });
            let (w, h) = card.kind.size(card.size);
            let item = Item {
                id: 0,
                kind: card.kind,
                place: RectF::new(0.0, 0.0, w as f32, h as f32),
                look: WidgetLook::default(),
                title: true,
                grows: false,
                scroll: 0.0,
                view,
                pop: 1.0,
                lifted: false,
            };
            let Some(editing) = &mut self.editing else {
                return;
            };
            let look = PageLook {
                strings: t,
                palette: &palette,
                scale: s,
                icons: &self.site_icons,
                pictures: &editing.previews.sample,
                cover: editing.previews.sample.get(&sample::PICTURE),
                credit: None,
                glassy: true,
                inks: None,
            };
            let whole = self.scene.picture_of(&item, data, &look, true);
            let room = preview(rect, s);
            let k = ((room.width - 20.0 * s) / whole.width as f32).min((room.height - 18.0 * s) / whole.height as f32).min(1.0);
            let (pw, ph) = (((whole.width as f32 * k).round() as u32).max(1), ((whole.height as f32 * k).round() as u32).max(1));
            let mut pixels = vec![0u32; (pw * ph) as usize];
            Canvas::new(&mut pixels, pw as usize, ph as usize).blit_bitmap(&whole, RectF::new(0.0, 0.0, pw as f32, ph as f32), 1.0);
            editing.previews.pictures.insert((card.kind, card.size), IconBitmap::new(pw, ph, pixels));
            made += 1;
        }
        if let Some(editing) = &mut self.editing {
            editing.previews.made += made;
            editing.previews.due = (made as usize) < count;
        }
    }
}

/// `picture`'s own pixels, its top left at `by`, where `rect` with its round corners is.
fn put_behind(canvas: &mut Canvas<'_>, picture: &IconBitmap, by: (f32, f32), rect: RectF, radius: f32) {
    let clip = ClipRect::from_rect_f(rect).intersect(canvas.clip);
    let (ox, oy) = (by.0.round() as i32, by.1.round() as i32);
    let (wide, high) = (picture.width as i32, picture.height as i32);
    let (x0, x1) = (clip.x0.max(ox), clip.x1.min(ox + wide));
    let (y0, y1) = (clip.y0.max(oy), clip.y1.min(oy + high));
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let r = radius.clamp(0.0, rect.width.min(rect.height) * 0.5);
    let (cx, cy) = (rect.center_x(), rect.center_y());
    let (hw, hh) = (rect.width * 0.5 - r, rect.height * 0.5 - r);
    let cover = |x: i32, y: i32| {
        let (dx, dy) = ((x as f32 + 0.5 - cx).abs() - hw, (y as f32 + 0.5 - cy).abs() - hh);
        (0.5 - (dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r)).clamp(0.0, 1.0)
    };
    for y in y0..y1 {
        let from = (y - oy) as usize * wide as usize;
        let at = |x: i32| from + (x - ox) as usize;
        // Only by the corners and on the edges is a pixel not all of it.
        let near = if ((y as f32 + 0.5 - cy).abs() - hh).max(0.0) > 0.0 { r + 1.5 } else { 1.5 };
        let edge = (y as f32 + 0.5 - cy).abs() > rect.height * 0.5 - 1.0;
        let (mut a, mut b) = ((rect.x + near).ceil() as i32, (rect.right() - near).floor() as i32);
        if edge {
            (a, b) = (x1, x1);
        }
        let (a, b) = (a.clamp(x0, x1), b.clamp(x0, x1).max(a.clamp(x0, x1)));
        let row = y as usize * canvas.width;
        canvas.pixels[row + a as usize..row + b as usize].copy_from_slice(&picture.bgra_premul[at(a)..at(b)]);
        for x in (x0..a).chain(b..x1) {
            let much = cover(x, y);
            if much > 0.0 {
                let pixel = picture.bgra_premul[at(x)];
                canvas.blend_pixel(x, y, if much >= 1.0 { pixel } else { super::draw::faded(pixel, much) });
            }
        }
    }
}

/// Draws `sign` in the middle of `rect`: two bars by a line, or between two.
fn draw_sign(canvas: &mut Canvas<'_>, rect: RectF, sign: Sign, argb: u32, s: f32) {
    let px = |v: f32| (v * s).round();
    let (cx, cy) = (rect.center_x().round(), rect.center_y().round());
    // Drawn as for what goes across, and turned for what goes down.
    let mut bar = |x: f32, y: f32, w: f32, h: f32, turned: bool, soft: bool| {
        let (x, y, w, h) = if turned { (y, x, h, w) } else { (x, y, w, h) };
        let argb = if soft { with_alpha(argb, 0.55) } else { argb };
        canvas.fill_rounded_rect(RectF::new(cx + px(x), cy + px(y), px(w).max(1.0), px(h).max(1.0)), px(1.0), argb);
    };
    match sign {
        Sign::Align(how) => {
            let (place, turned) = match how {
                Align::Left => (0, false),
                Align::Middle => (1, false),
                Align::Right => (2, false),
                Align::Top => (0, true),
                Align::Center => (1, true),
                Align::Bottom => (2, true),
            };
            let line = [-8.0, -0.75, 6.5][place];
            bar(line, -8.0, 1.5, 16.0, turned, false);
            for (y, long) in [(-5.0, 12.0), (1.5, 8.0)] {
                let x = [-5.5, -long * 0.5, 5.5 - long][place];
                bar(x, y, long, 3.5, turned, true);
            }
        }
        Sign::Distribute(across) => {
            for x in [-8.0, 6.5] {
                bar(x, -8.0, 1.5, 16.0, !across, false);
            }
            bar(-2.0, -5.0, 4.0, 10.0, !across, true);
        }
    }
}

impl Scene {
    /// `item` alone, on a picture as large as it is; `whole`, with a panel of its own under it.
    pub(super) fn picture_of(&mut self, item: &Item, data: &StartData, look: &PageLook<'_>, whole: bool) -> IconBitmap {
        let s = look.scale;
        let (w, h) = (item.place.width, item.place.height);
        let (pw, ph) = ((w * s).round().max(1.0), (h * s).round().max(1.0));
        let has = |kind: Kind| item.kind == kind;
        let one = StartData {
            favorites: if has(Kind::Favorites) { data.favorites.clone() } else { Vec::new() },
            frequent: if has(Kind::Frequent) { data.frequent.clone() } else { Vec::new() },
            reading: if has(Kind::Reading) { data.reading.clone() } else { Vec::new() },
            closed: if has(Kind::Closed) { data.closed.clone() } else { Vec::new() },
            shortcut: data.shortcut,
            laid: Laid::Exactly,
            items: vec![Item { place: RectF::new(-w * 0.5, 0.0, w, h), pop: 1.0, lifted: false, ..item.clone() }],
            ..StartData::default()
        };
        let area = RectF::new(0.0, 0.0, pw, ph);
        let geom = start_geometry(area, s, &one, 0.0);
        let mut pixels = vec![0u32; pw as usize * ph as usize];
        let mut canvas = Canvas::new(&mut pixels, pw as usize, ph as usize);
        let panel = geom.panels[0];
        if whole {
            let dark = look.palette.dark;
            canvas.fill_rounded_rect(panel.rect, panel.radius, if dark { 0x33_FFFFFF } else { 0xD9_FFFFFF });
            canvas.stroke_rounded_rect_specular(panel.rect, panel.radius, look.palette.panel_rim, look.palette.panel_rim_low);
        }
        self.draw_widget(&mut canvas, &geom, 0, &one.items[0], &panel, &one, None, look);
        IconBitmap::new(pw as u32, ph as u32, pixels)
    }

    /// Draws `shown` over a page of `data` laid out as `geom`, whose picture is at `by`.
    #[allow(clippy::too_many_arguments)]
    pub(in crate::sonari) fn draw_over(
        &mut self,
        canvas: &mut Canvas<'_>,
        page: RectF,
        (data, geom): (&StartData, &StartGeom),
        picture: Option<&IconBitmap>,
        by: (f32, f32),
        look: &PageLook<'_>,
        shown: &[Over],
        previews: &Previews,
        glass: shell_core::GlassProfile,
    ) {
        let s = look.scale;
        let palette = look.palette;
        let mut canvas = canvas.with_clip(ClipRect::from_rect_f(page).intersect(canvas.clip));
        let words = ink_of(WidgetLook { material: Some(Material::Tinted), ..WidgetLook::default() }, palette, look.glassy, None, s).palette;
        let behind = |canvas: &mut Canvas<'_>, rect: RectF, radius: f32| match picture.filter(|_| look.glassy) {
            Some(picture) => put_behind(canvas, picture, by, rect, radius),
            None => {
                let panel = Panel { id: 0, rect, radius, inside: rect, over: 0.0 };
                frosted(canvas, &panel, WidgetLook { material: Some(Material::Tinted), ..WidgetLook::default() }, palette, s);
            }
        };
        for over in shown {
            if !canvas.is_visible(over.covers(s)) {
                continue;
            }
            match over {
                Over::Points { round, step, at } => {
                    let (cx, cy) = (round.center_x(), round.center_y());
                    let (hw, hh) = (round.width * 0.5, round.height * 0.5);
                    let side = (1.5 * s).round().max(1.0);
                    let first = |from: f32, at: f32| ((from - at) / step).ceil() * step + at;
                    let mut y = first(round.y, at.1);
                    while y < round.bottom() {
                        let mut x = first(round.x, at.0);
                        while x < round.right() {
                            let far = ((x - cx).abs() / hw).max((y - cy).abs() / hh);
                            let on = geom.panels.iter().zip(&data.items).any(|(p, i)| !i.lifted && p.rect.contains(x, y));
                            if !on {
                                let argb = with_alpha(palette.primary, 0.34 * (1.0 - far).clamp(0.0, 0.5) * 2.0);
                                canvas.fill_rect(RectF::new((x - side * 0.5).round(), (y - side * 0.5).round(), side, side), argb);
                            }
                            x += step;
                        }
                        y += step;
                    }
                }
                Over::Lifted { n, panel, item } => {
                    let (rect, radius) = (scaled(panel.rect, item.pop), panel.radius * item.pop);
                    let bare = item.look.material() == Material::Bare;
                    if !bare {
                        canvas.drop_shadow(rect, radius, 30.0 * s, 12.0 * s, if palette.dark { 0x59_000000 } else { 0x38_000000 });
                    }
                    if look.glassy && !bare {
                        behind(&mut canvas, rect, radius);
                    }
                    if item.pop == 1.0 {
                        self.draw_widget(&mut canvas, geom, *n, item, panel, data, None, look);
                    } else {
                        let own = self.picture_of(item, data, look, false);
                        canvas.blit_bitmap(&own, rect, item.pop.clamp(0.0, 1.0));
                    }
                }
                Over::Marks { rect, radius, chosen, badge: cross, grip, locked } => {
                    let line = if *chosen { palette.blue } else { with_alpha(palette.primary, 0.45) };
                    canvas.focus_ring(grown(*rect, 1.0 * s), radius + s, line, s);
                    if *grip {
                        self.draw_grip(&mut canvas, *rect, *radius, s);
                    }
                    if *cross || *locked {
                        let at = badge(*rect, s);
                        let r = at.width * 0.5;
                        canvas.drop_shadow(at, r, 5.0 * s, 1.0 * s, 0x40_000000);
                        canvas.fill_circle(at.center_x(), at.center_y(), r, if palette.dark { 0xFF_4A4A50 } else { 0xFF_F4F4F6 });
                        let ink = if palette.dark { 0xFF_FFFFFF } else { 0xD9_000000 };
                        if *locked {
                            let mask = self.glyphs.mask(cup::LOCK_FILL, (11.0 * s).round() as u32);
                            canvas.blit_centered_mask(mask, at.center_x(), at.center_y(), ink);
                        } else {
                            let (w, h) = ((10.0 * s).round(), (2.0 * s).round());
                            canvas.fill_rounded_rect(RectF::new((at.center_x() - w * 0.5).round(), (at.center_y() - h * 0.5).round(), w, h), h * 0.5, ink);
                        }
                    }
                }
                Over::Line(rect) => canvas.fill_rect(*rect, palette.blue),
                Over::Choosing(rect) => {
                    canvas.fill_rect(*rect, with_alpha(palette.blue, 0.16));
                    let w = s.round().max(1.0);
                    for side in [
                        RectF { height: w, ..*rect },
                        RectF { y: rect.bottom() - w, height: w, ..*rect },
                        RectF { width: w, ..*rect },
                        RectF { x: rect.right() - w, width: w, ..*rect },
                    ] {
                        canvas.fill_rect(side, with_alpha(palette.blue, 0.8));
                    }
                }
                Over::Bar(bar) => {
                    behind(&mut canvas, bar.rect, (bar.rect.height * 0.5).round());
                    self.draw_bar(&mut canvas, bar, &words, s);
                }
                Over::Panel(view) => {
                    behind(&mut canvas, view.geom.rect, (RADIUS * s).round());
                    self.draw_panel(&mut canvas, view, look, &words, previews, glass);
                }
            }
        }
    }

    /// The mark at a widget's corner that makes it larger or smaller.
    fn draw_grip(&mut self, canvas: &mut Canvas<'_>, rect: RectF, radius: f32, s: f32) {
        let r = radius.max(12.0 * s);
        let (cx, cy) = (rect.right() - r, rect.bottom() - r);
        let (far, half) = (r + 2.5 * s, 2.5 * s);
        let turn = (16.0 * s / far).min(0.7);
        let tip = |angle: f32| (cx + angle.cos() * far, cy + angle.sin() * far);
        let mid = std::f32::consts::FRAC_PI_4;
        let (a, b) = (tip(mid - turn), tip(mid + turn));
        let bounds = RectF::new(b.0.min(a.0) - 8.0 * s, a.1.min(b.1) - 8.0 * s, 0.0, 0.0);
        let bounds = RectF::new(bounds.x, bounds.y, cx + far + 6.0 * s - bounds.x, cy + far + 6.0 * s - bounds.y);
        let off = |x: f32, y: f32| {
            let angle = (y - cy).atan2(x - cx);
            if (angle - mid).abs() <= turn { ((x - cx).hypot(y - cy) - far).abs() - half } else { (x - a.0).hypot(y - a.1).min((x - b.0).hypot(y - b.1)) - half }
        };
        canvas.fill_sdf(bounds, 0x50_000000, |x, y| off(x, y) - s);
        canvas.fill_sdf(bounds, 0xFF_FFFFFF, off);
    }

    fn draw_bar(&mut self, canvas: &mut Canvas<'_>, bar: &BarView, palette: &Palette, s: f32) {
        let size = (Typography::BODY * s).round();
        for (n, button) in bar.buttons.iter().enumerate() {
            let rect = button.rect;
            let r = (rect.height * 0.5).round();
            let last = n + 1 == bar.buttons.len();
            let (hover, pressed) = (bar.hover == Some(n) && button.enabled, bar.pressed == Some(n));
            let mut ink = with_alpha(palette.primary, if button.enabled { 1.0 } else { 0.32 });
            if last {
                canvas.fill_rounded_rect(rect, r, if hover { palette.blue_hover } else { palette.blue });
                ink = 0xFF_FFFFFF;
            } else if button.on || hover {
                canvas.fill_rounded_rect(rect, r, with_alpha(palette.primary, if button.on { 0.16 } else { 0.09 }));
            }
            if pressed {
                canvas.fill_rounded_rect(rect, r, with_alpha(palette.primary, 0.10));
            }
            let mut words = rect;
            if let Some(glyph) = button.glyph {
                let mask = self.glyphs.mask(glyph, (15.0 * s).round() as u32);
                let x = if button.label.is_empty() { rect.center_x() } else { rect.x + 18.0 * s };
                canvas.blit_centered_mask(mask, x, rect.center_y(), ink);
                words = RectF::new(rect.x + 31.0 * s, rect.y, rect.width - 40.0 * s, rect.height);
            }
            if button.label.is_empty() {
                continue;
            }
            // Room is measured; a rounding must not cut a word.
            let words = RectF { width: words.width + 6.0 * s, ..words };
            match button.glyph {
                Some(_) => self.text.draw_text_in_rect(canvas, button.label, words, FontFace::Semibold, size, ink),
                None => self.text.draw_text_centered(canvas, button.label, rect, FontFace::Semibold, size, ink),
            }
        }
    }

    pub(super) fn draw_panel(&mut self, canvas: &mut Canvas<'_>, view: &PanelView, look: &PageLook<'_>, palette: &Palette, previews: &Previews, glass: shell_core::GlassProfile) {
        let (s, t, geom) = (look.scale, look.strings, &view.geom);
        let mut canvas = canvas.with_clip(ClipRect::from_rect_f(geom.rect).intersect(canvas.clip));
        let names = [t.arrange_widgets, t.arrange_selected, t.arrange_page];
        let tabs: Vec<Segment<'_>> = Tab::ALL
            .iter()
            .enumerate()
            .map(|(n, &tab)| Segment {
                rect: geom.tabs[n],
                label: names[n],
                selected: tab == view.tab,
                hovered: view.hover == Some(PanelHit::Tab(tab)),
                focused: view.focus == Some(PanelHit::Tab(tab)),
                dimmed: false,
            })
            .collect();
        draw_segmented_sized(&mut canvas, &mut self.text, geom.track(), &tabs, 12.0, palette, s);
        let close = geom.close;
        let r = (close.width * 0.5).round();
        let much = if view.hover == Some(PanelHit::Close) { 0.18 } else { 0.10 };
        canvas.fill_rounded_rect(close, r, with_alpha(palette.primary, much));
        if view.focus == Some(PanelHit::Close) {
            canvas.focus_ring(close, r, with_alpha(palette.blue, 0.75), s);
        }
        let mask = self.glyphs.mask(cup::XMARK, (11.0 * s).round() as u32);
        canvas.blit_centered_mask(mask, close.center_x(), close.center_y(), with_alpha(palette.primary, 0.85));

        let list = RectF { height: geom.list.height - 6.0 * s, ..geom.list };
        let mut inside = canvas.with_clip(ClipRect::from_rect_f(list).intersect(canvas.clip));
        for (n, (row, rect)) in view.rows.iter().zip(&geom.rows).enumerate() {
            if rect.bottom() > list.y && rect.y < list.bottom() && inside.is_visible(*rect) {
                self.draw_row(&mut inside, view, n, row, *rect, look, palette, previews, glass);
            }
        }
        let most = (geom.height - geom.list.height).max(0.0);
        if most > 1.0 {
            let track = RectF::new(geom.rect.right() - 7.0 * s, geom.list.y + 4.0 * s, 3.0 * s, geom.list.height - RADIUS * s);
            let tall = (track.height * track.height / (track.height + most)).max(18.0 * s);
            let y = track.y + (track.height - tall) * (view.scroll / most).clamp(0.0, 1.0);
            canvas.fill_rounded_rect(RectF::new(track.x, y, track.width, tall), track.width * 0.5, with_alpha(palette.primary, 0.30));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_row(&mut self, canvas: &mut Canvas<'_>, view: &PanelView, n: usize, row: &Row, rect: RectF, look: &PageLook<'_>, palette: &Palette, previews: &Previews, glass: shell_core::GlassProfile) {
        let (s, t) = (look.scale, look.strings);
        let is = |hit: Option<PanelHit>, part: usize| hit == Some(PanelHit::Part { row: n, part });
        let ring = with_alpha(palette.blue, 0.75);
        let small = (Typography::FOOTNOTE * s).round();
        let body = (Typography::BODY * s).round();
        let parts = row.parts(rect, s);
        // The name over a control, and what it says at the other end.
        let named = |scene: &mut Self, canvas: &mut Canvas<'_>, name: &str, value: &str| {
            let line = RectF::new(rect.x, rect.y + 3.0 * s, rect.width, 18.0 * s);
            scene.text.draw_text_in_rect(canvas, name, line, FontFace::Regular, small, palette.secondary);
            if !value.is_empty() {
                scene.text.draw_text_right(canvas, value, line, FontFace::Regular, small, palette.primary);
            }
        };
        match row {
            Row::Heading(name) => {
                let line = RectF::new(rect.x, rect.bottom() - 24.0 * s, rect.width, 20.0 * s);
                self.text.draw_text_in_rect(canvas, name, line, FontFace::Semibold, body, palette.primary);
            }
            Row::Words(lines) => {
                for (k, line) in lines.iter().enumerate() {
                    let at = RectF::new(rect.x, rect.y + (2.0 + 17.0 * k as f32) * s, rect.width + 6.0 * s, 17.0 * s);
                    self.text.draw_text_in_rect(canvas, line, at, FontFace::Regular, small, palette.secondary);
                }
            }
            Row::Search => {
                draw_search_field(
                    canvas,
                    &mut self.text,
                    &mut self.icons,
                    parts[0],
                    &view.search,
                    t.arrange_search,
                    SearchFieldLook { focused: view.searching, ..SearchFieldLook::default() },
                    palette,
                    s,
                );
            }
            Row::Segments { name, names, at, .. } => {
                if !name.is_empty() {
                    named(self, canvas, name, "");
                }
                let segments: Vec<Segment<'_>> = names
                    .iter()
                    .zip(&parts)
                    .enumerate()
                    .map(|(k, (label, &rect))| Segment { rect, label, selected: *at == Some(k), hovered: is(view.hover, k), focused: is(view.focus, k), dimmed: false })
                    .collect();
                let font = if names.len() > 4 { 11.0 } else { 12.0 };
                draw_segmented_sized(canvas, &mut self.text, row.well(rect, s), &segments, font, palette, s);
            }
            Row::Slider { field, name, value, at, steps } => {
                named(self, canvas, name, value);
                let motion = view.knob.filter(|k| k.id == *field);
                draw_slider_track_and_knob(
                    canvas,
                    row.rail(rect, s),
                    SliderLook {
                        fraction: *at as f32 / (steps.saturating_sub(1)).max(1) as f32,
                        morph: motion.map_or(0.0, |m| m.morph),
                        stretch: motion.map_or(0.0, |m| m.stretch),
                        focused: is(view.focus, 0),
                        hovered: is(view.hover, 0),
                        ..SliderLook::default()
                    },
                    glass,
                    palette,
                    s,
                );
            }
            Row::Switch { field, name, on } => {
                let words = RectF::new(rect.x, rect.y, rect.width - (TRACK_WIDTH + 10.0) * s, rect.height);
                self.text.draw_text_in_rect(canvas, name, words, FontFace::Regular, body, palette.primary);
                let (w, h) = ((TRACK_WIDTH * s).round(), (TRACK_HEIGHT * s).round());
                let track = RectF::new(rect.right() - w, (rect.center_y() - h * 0.5).round(), w, h);
                let motion = view.switch.filter(|m| m.control == *field);
                draw_switch(
                    canvas,
                    track,
                    SwitchLook {
                        position: motion.map_or(if *on { 1.0 } else { 0.0 }, |m| m.position),
                        morph: motion.map_or(0.0, |m| m.morph),
                        stretch: motion.map_or(0.0, |m| m.stretch),
                        hovered: is(view.hover, 0),
                        focused: is(view.focus, 0),
                        dimmed: false,
                    },
                    glass,
                    palette,
                    s,
                );
            }
            Row::Colors { name, value, .. } => {
                named(self, canvas, name, "");
                let chosen = color_at(*value);
                for (k, at) in parts.iter().enumerate() {
                    let (x, y, r) = (at.center_x(), at.center_y(), at.width * 0.5);
                    if k == chosen {
                        canvas.focus_ring(*at, r, palette.primary, s);
                    } else if is(view.focus, k) || is(view.hover, k) {
                        canvas.focus_ring(*at, r, if is(view.focus, k) { ring } else { with_alpha(palette.primary, 0.3) }, s);
                    }
                    if k == 0 {
                        // None: a slash across it.
                        canvas.fill_circle(x, y, r, with_alpha(palette.primary, 0.14));
                        let half = 1.0 * s;
                        let bounds = *at;
                        let d = std::f32::consts::FRAC_1_SQRT_2;
                        canvas.fill_sdf(bounds, palette.destructive, |px, py| {
                            let along = (px - x) * d - (py - y) * d;
                            let off = ((px - x) * d + (py - y) * d).abs();
                            (off - half).max(along.abs() - r + 1.0)
                        });
                    } else if let Some(&rgb) = COLORS.get(k - 1) {
                        canvas.fill_circle(x, y, r, 0xFF00_0000 | rgb);
                    } else {
                        let own = value.filter(|_| k == chosen);
                        canvas.fill_circle(x, y, r, own.map_or(with_alpha(palette.primary, 0.14), |rgb| 0xFF00_0000 | rgb));
                        let light = own.is_some_and(|rgb| super::draw::brightness(rgb) > 0.6);
                        let ink = if own.is_none() { palette.primary } else if light { 0xCC_000000 } else { 0xFF_FFFFFF };
                        let mask = self.glyphs.mask(cup::PENCIL, (12.0 * s).round() as u32);
                        canvas.blit_centered_mask(mask, x, y, ink);
                    }
                }
            }
            Row::Text { field, name, value, hint, wrong } => {
                if !name.is_empty() {
                    named(self, canvas, name, "");
                }
                let typed = view.typing.as_ref().filter(|(f, _)| f == field).map(|(_, text)| text);
                let kept;
                let shown = match typed {
                    Some(text) => text,
                    None => {
                        kept = mako_ui::widgets::text_field::TextField::new(value, 2048);
                        &kept
                    }
                };
                let input = TextInputLook { focused: typed.is_some(), invalid: *wrong, ..TextInputLook::default() };
                draw_text_input(canvas, &mut self.text, parts[0], shown, hint, input, palette, s);
                if typed.is_none() && is(view.focus, 0) {
                    canvas.focus_ring(parts[0], 7.0 * s, ring, s);
                }
            }
            Row::Choice { name, value, .. } => {
                let wide = (self.text.measure_width(value, FontFace::Regular, body) + 38.0 * s).min(rect.width * 0.66).round();
                let pill = RectF::new(rect.right() - wide, (rect.center_y() - 14.0 * s).round(), wide, (28.0 * s).round());
                let words = RectF::new(rect.x, rect.y, rect.width - wide - 8.0 * s, rect.height);
                self.text.draw_text_in_rect(canvas, name, words, FontFace::Regular, body, palette.primary);
                let r = (pill.height * 0.5).round();
                canvas.fill_rounded_rect(pill, r, with_alpha(palette.primary, if is(view.hover, 0) { 0.18 } else { 0.11 }));
                if is(view.focus, 0) {
                    canvas.focus_ring(pill, r, ring, s);
                }
                let words = RectF::new(pill.x + 12.0 * s, pill.y, pill.width - 34.0 * s, pill.height);
                self.text.draw_text_in_rect(canvas, value, words, FontFace::Regular, body, palette.primary);
                for (glyph, dy) in [(cup::CHEVRON_UP, -4.0), (cup::CHEVRON_DOWN, 4.0)] {
                    let mask = self.glyphs.mask(glyph, (8.0 * s).round() as u32);
                    canvas.blit_centered_mask(mask, pill.right() - 14.0 * s, pill.center_y() + dy * s, palette.secondary);
                }
            }
            Row::Buttons(buttons) => {
                for (k, (button, &at)) in buttons.iter().zip(&parts).enumerate() {
                    let state = ButtonLook { hovered: is(view.hover, k), pressed: is(view.pressed, k), focused: is(view.focus, k), disabled: !button.enabled };
                    let variant = if button.strong { ButtonVariant::Primary } else { ButtonVariant::Secondary };
                    draw_button(canvas, &mut self.text, at, &button.label, variant, state, glass, palette, s);
                }
            }
            Row::Signs(signs) => {
                for (k, ((sign, enabled), &at)) in signs.iter().zip(&parts).enumerate() {
                    let state = ButtonLook { hovered: is(view.hover, k), pressed: is(view.pressed, k), focused: is(view.focus, k), disabled: !enabled };
                    draw_button(canvas, &mut self.text, at, "", ButtonVariant::Secondary, state, glass, palette, s);
                    draw_sign(canvas, at, *sign, with_alpha(palette.primary, if *enabled { 0.95 } else { 0.35 }), s);
                }
            }
            Row::Line { name, detail, command, remove, on } => {
                if command.is_some() && (is(view.hover, 0) || is(view.pressed, 0)) || *on {
                    canvas.fill_rounded_rect(rect, (8.0 * s).round(), with_alpha(palette.primary, if is(view.hover, 0) && command.is_some() { 0.13 } else { 0.08 }));
                }
                if is(view.focus, 0) {
                    canvas.focus_ring(rect, 8.0 * s, ring, s);
                }
                let wide = rect.width - if remove.is_some() || *on { 46.0 } else { 20.0 } * s;
                let (x, half) = (rect.x + 10.0 * s, rect.height * 0.5);
                if detail.is_empty() {
                    self.text.draw_text_in_rect(canvas, name, RectF::new(x, rect.y, wide, rect.height), FontFace::Regular, body, palette.primary);
                } else {
                    self.text.draw_text_in_rect(canvas, name, RectF::new(x, rect.y + 3.0 * s, wide, half - 2.0 * s), FontFace::Regular, body, palette.primary);
                    self.text.draw_text_in_rect(canvas, detail, RectF::new(x, rect.y + half, wide, half - 4.0 * s), FontFace::Regular, small, palette.secondary);
                }
                if let Some(&at) = parts.get(1) {
                    if is(view.hover, 1) || is(view.focus, 1) {
                        canvas.fill_circle(at.center_x(), at.center_y(), at.width * 0.42, with_alpha(palette.primary, 0.16));
                    }
                    let mask = self.glyphs.mask(cup::XMARK, (10.0 * s).round() as u32);
                    canvas.blit_centered_mask(mask, at.center_x(), at.center_y(), palette.secondary);
                } else if *on {
                    let mask = self.glyphs.mask(cup::CHECKMARK, (12.0 * s).round() as u32);
                    canvas.blit_centered_mask(mask, rect.right() - 16.0 * s, rect.center_y(), palette.blue);
                }
            }
            Row::Cards(cards) => {
                for (k, (card, &at)) in cards.iter().zip(&parts).enumerate() {
                    self.draw_gallery_card(canvas, card, at, (is(view.hover, k), is(view.pressed, k), is(view.focus, k)), look, palette, previews);
                }
            }
        }
    }

    /// One of the gallery's: what the widget looks like, over its name.
    #[allow(clippy::too_many_arguments)]
    fn draw_gallery_card(&mut self, canvas: &mut Canvas<'_>, card: &Card, rect: RectF, (hover, pressed, focus): (bool, bool, bool), look: &PageLook<'_>, palette: &Palette, previews: &Previews) {
        let s = look.scale;
        let well = preview(rect, s);
        let r = (14.0 * s).round();
        let much = match (card.there, pressed, hover) {
            (true, ..) => 0.05,
            (_, true, _) => 0.20,
            (_, _, true) => 0.15,
            _ => 0.09,
        };
        canvas.fill_rounded_rect(well, r, with_alpha(palette.primary, much));
        if focus {
            canvas.focus_ring(well, r, with_alpha(palette.blue, 0.75), s);
        }
        if let Some(picture) = previews.pictures.get(&(card.kind, card.size)) {
            let (w, h) = (picture.width as f32, picture.height as f32);
            let at = RectF::new((well.center_x() - w * 0.5).round(), (well.center_y() - h * 0.5).round(), w, h);
            canvas.blit_bitmap(picture, at, if card.there { 0.4 } else { 1.0 });
        }
        let size = (Typography::FOOTNOTE * s).round();
        let name = RectF::new(rect.x, well.bottom() + 2.0 * s, rect.width, 16.0 * s);
        let words = if card.there && hover { look.strings.arrange_on_page } else { kind_name(look.strings, card.kind) };
        let ink = if card.there { palette.secondary } else { palette.primary };
        // A long name is written smaller rather than cut.
        let sizes = [1.0, 0.95, 0.9, 0.85, 0.8, 0.75].map(|part| size * part);
        let size = sizes.into_iter().find(|&size| self.text.measure_width(words, FontFace::Regular, size) <= name.width).unwrap_or(size);
        self.text.draw_text_centered(canvas, words, name, FontFace::Regular, size, ink);
        if card.there {
            let (x, y) = (well.right() - 14.0 * s, well.y + 14.0 * s);
            canvas.fill_circle(x, y, 8.0 * s, palette.blue);
            let mask = self.glyphs.mask(cup::CHECKMARK, (9.0 * s).round() as u32);
            canvas.blit_centered_mask(mask, x, y, 0xFF_FFFFFF);
        }
    }
}
