//! The Privacy Report's popover, hung from the shield in the toolbar as Safari's: the badge with
//! how many trackers this page was kept from, the site, a line on its ads, and the trackers by name. Its sizes are
//! Safari 26's, measured from Apple's own pictures of it.

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::ThemeTokens;
use mako_ui::widgets::scrollbar::draw_overlay_scrollbar;
use shell_core::i18n::fill;
use shell_core::{IconBitmap, SonariStrings};

use super::glass::SHADOW_PAD;

const WIDTH: f32 = 320.0;
/// From the toolbar's foot to the panel.
const DROP: f32 = 5.5;
/// The tallest it gets; a longer list scrolls.
const MOST_HEIGHT: f32 = 295.0;
/// The badge, and the words beside it.
const BADGE: RectF = RectF { x: 12.0, y: 13.0, width: 40.0, height: 47.0 };
const TEXT_X: f32 = 62.0;
/// Safari's words end well before the ⓘ.
const WORDS_W: f32 = 204.0;
const LINE_H: f32 = 16.0;
/// The line under the heading when it has two lines of words, as in English.
const HEAD_H: f32 = 91.0;
const SECTION_H: f32 = 43.0;
const ROW_H: f32 = 27.0;
const RULE_X: f32 = 31.0;
const RULE_END: f32 = 19.0;
const FONT: f32 = 13.0;

/// What the popover says of the page in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Standing {
    /// Trackers are kept out.
    On,
    /// The person let this site load them.
    Allowed,
    /// The whole of it is turned off in Settings.
    Off,
    /// One of Sonari's own pages: the last 30 days are told instead.
    Own,
}

/// The popover while it is open.
#[derive(Clone, Debug)]
pub(super) struct PanelState {
    pub tab: u64,
    pub title: String,
    pub standing: Standing,
    /// Whether trackers are kept out, and how many requests for ads were stopped; none where ads
    /// are not.
    pub trackers: bool,
    pub ads: Option<usize>,
    /// The trackers' list is open.
    pub open: bool,
    pub scroll: f32,
    pub hover: Option<Part>,
    /// What the keyboard is on.
    pub focus: Option<Part>,
}

impl PanelState {
    /// The Tab key: from one of its two parts to the other, when there is a list.
    pub(super) fn cycle(&mut self, listed: bool) {
        self.focus = match self.focus {
            Some(Part::Info) if listed => Some(Part::Section),
            _ => Some(Part::Info),
        };
    }
}

pub(super) fn radius(s: f32) -> f32 {
    super::menu_look::radii(s).0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    /// The ⓘ: the whole report.
    Info,
    /// The list's heading, which opens and closes it.
    Section,
}

/// Where its parts are: the layer in the window, the rest in the layer.
#[derive(Clone, Debug, Default)]
pub(super) struct Geom {
    pub layer: RectF,
    pub panel: RectF,
    lines: Vec<String>,
    info: RectF,
    /// The line under the heading; the list goes from here down.
    body: Option<RectF>,
    /// The heading of the list and its rows, before they scroll.
    section: RectF,
    rows: Vec<RectF>,
    pub most_scroll: f32,
}

impl Geom {
    /// The panel, in the window.
    pub(super) fn in_window(&self) -> RectF {
        RectF::new(self.layer.x + self.panel.x, self.layer.y + self.panel.y, self.panel.width, self.panel.height)
    }

    pub(super) fn has_list(&self) -> bool {
        self.body.is_some()
    }

    pub(super) fn contains(&self, x: f32, y: f32) -> bool {
        self.panel.contains(x - self.layer.x, y - self.layer.y)
    }

    pub(super) fn part_at(&self, x: f32, y: f32, scroll: f32) -> Option<Part> {
        let (x, y) = (x - self.layer.x, y - self.layer.y);
        if self.info.contains(x, y) {
            return Some(Part::Info);
        }
        self.body
            .is_some_and(|b| b.contains(x, y) && self.section.contains(x, y + scroll))
            .then_some(Part::Section)
    }
}

/// The words under the site's name.
fn words(t: &SonariStrings, state: &PanelState, count: usize) -> String {
    match state.standing {
        Standing::Allowed => if state.ads.is_some() { t.privacy_allowed_ads } else { t.privacy_allowed }.to_string(),
        Standing::Off => t.privacy_off.to_string(),
        Standing::On if !state.trackers => t.privacy_off.to_string(),
        Standing::On if count == 0 => t.privacy_none.to_string(),
        Standing::On | Standing::Own if count == 1 => t.privacy_one.to_string(),
        Standing::On | Standing::Own => fill(t.privacy_many, &[&count]),
    }
}

/// The words on the page's ads, under those.
fn words_on_ads(t: &SonariStrings, state: &PanelState) -> Option<String> {
    match state.ads.filter(|_| state.standing == Standing::On)? {
        0 => None,
        1 => Some(t.privacy_ads_one.to_string()),
        many => Some(fill(t.privacy_ads_many, &[&many])),
    }
}

/// Lays it out under `button`, for a page kept from `count` trackers, in a window `width` wide
/// whose toolbar ends at `below`.
#[allow(clippy::too_many_arguments)]
pub(super) fn geometry(
    text: &mut TextEngine,
    t: &SonariStrings,
    state: &PanelState,
    count: usize,
    button: RectF,
    below: f32,
    width: f32,
    s: f32,
) -> Geom {
    let r = |v: f32| (v * s).round();
    let pad = r(SHADOW_PAD);
    let (w, line_h) = (r(WIDTH), r(LINE_H));
    let px = FONT * s;
    let room = r(WORDS_W);
    let mut wrap = |words: &str| super::dialog::wrap(words, room, 3, &mut |l| text.measure_width(l, FontFace::Regular, px));
    let mut lines = wrap(&words(t, state, count));
    lines.extend(words_on_ads(t, state).into_iter().flat_map(|words| wrap(&words)));
    // Taller words than Safari's two lines push the rest down.
    let head = r(HEAD_H) + line_h * (lines.len().max(2) - 2) as f32;
    let listed = state.standing != Standing::Own && count > 0;
    let section = RectF::new(0.0, head, w, r(SECTION_H));
    let rows: Vec<RectF> = (0..if listed && state.open { count } else { 0 })
        .map(|n| RectF::new(r(RULE_X), section.bottom() + r(ROW_H) * n as f32, w - r(RULE_X) - r(RULE_END), r(ROW_H)))
        .collect();
    let content = rows.last().map_or(section.bottom(), |l| l.bottom() + r(4.0));
    let h = if listed { content.min(r(MOST_HEIGHT)) } else { (head - r(18.0)).max(r(BADGE.y * 2.0 + BADGE.height)) };
    let x = (button.center_x() - w * 0.5).min(width - w - r(8.0)).max(r(8.0)).round();
    let layer = RectF::new(x - pad, (below + r(DROP)).round() - pad, w + pad * 2.0, h + pad * 2.0);
    let at = |q: RectF| RectF::new(q.x + pad, q.y + pad, q.width, q.height);
    let ring = r(26.0);
    Geom {
        layer,
        panel: at(RectF::new(0.0, 0.0, w, h)),
        lines,
        info: at(RectF::new(r(299.5) - ring * 0.5, r(20.5) - ring * 0.5, ring, ring)),
        body: listed.then(|| at(RectF::new(0.0, head, w, h - head))),
        section: at(section),
        rows: rows.into_iter().map(at).collect(),
        most_scroll: if listed { (content - h).max(0.0) } else { 0.0 },
    }
}

/// The badge's colours, from its top to its point, at the places Safari's has them.
const GREEN: [(f32, u32); 5] =
    [(0.04, 0xFF_9AC8D5), (0.21, 0xFF_8AC9B4), (0.50, 0xFF_62D26E), (0.76, 0xFF_35DE2F), (1.0, 0xFF_2AE80C)];
/// The same, when nothing is kept out.
const GREY: [(f32, u32); 2] = [(0.04, 0xFF_B4B8BF), (1.0, 0xFF_8A8E96)];

/// The badge in `rect`, with `count` on it in tall narrow figures.
fn draw_badge(canvas: &mut Canvas<'_>, text: &mut TextEngine, rect: RectF, count: usize, lit: bool) {
    super::marks::badge(canvas, rect, if lit { &GREEN } else { &GREY });
    let figures = if count > 999 { "999+".to_string() } else { count.to_string() };
    // Drawn large, then narrowed: the interface's font has no narrow cut.
    let tall = rect.height * 0.45;
    let size = (tall / 0.7 * 2.0).round().clamp(16.0, 200.0);
    let wide = text.measure_width(&figures, FontFace::Semibold, size).ceil();
    let bold = (size * 0.035).max(1.0);
    let (w, h) = ((wide + bold * 2.0 + 2.0) as usize, (size * 0.74).ceil() as usize);
    let mut pixels = vec![0u32; w * h];
    {
        let mut c = Canvas::new(&mut pixels, w, h);
        for shift in [0.0, bold * 0.5, bold] {
            text.draw_text_in_rect(&mut c, &figures, RectF::new(1.0 + shift, 0.0, wide + 2.0, h as f32), FontFace::Semibold, size, 0xFF_FFFFFF);
        }
    }
    let narrow = (w as f32 * 0.5 * 0.70).min(rect.width * 0.80);
    let to = RectF::new(
        (rect.center_x() - narrow * 0.5).round(),
        (rect.y + rect.height * 0.49 - h as f32 * 0.25).round(),
        narrow.round().max(1.0),
        (h as f32 * 0.5).round().max(1.0),
    );
    canvas.blit_bitmap(&IconBitmap::new(w as u32, h as u32, pixels), to, 1.0);
}

/// The ⓘ in its circle.
fn draw_info(canvas: &mut Canvas<'_>, rect: RectF, ink: u32, s: f32) {
    let (cx, cy) = (rect.center_x(), rect.center_y());
    let line = 1.1 * s;
    super::marks::ring(canvas, cx, cy, 7.0 * s, line, 0.0, 1.0, ink);
    canvas.fill_circle(cx, cy - 3.3 * s, 0.95 * s, ink);
    super::marks::stroke(canvas, (cx, cy - 0.6 * s), (cx, cy + 3.5 * s), 1.25 * s, ink);
    super::marks::stroke(canvas, (cx - 1.4 * s, cy - 0.6 * s), (cx, cy - 0.6 * s), line, ink);
    super::marks::stroke(canvas, (cx - 1.6 * s, cy + 3.5 * s), (cx + 1.6 * s, cy + 3.5 * s), line, ink);
}

/// A chevron pointing down (`open` of 1) or to the right (0).
pub(super) fn chevron(canvas: &mut Canvas<'_>, cx: f32, cy: f32, size: f32, thick: f32, open: f32, ink: u32) {
    let turn = open.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2;
    let (sin, cos) = turn.sin_cos();
    // Pointing right: its two arms meet at the right.
    let at = |x: f32, y: f32| (cx + x * cos - y * sin, cy + x * sin + y * cos);
    let (short, long) = (size * 0.26, size * 0.5);
    super::marks::stroke(canvas, at(-short, -long), at(short, 0.0), thick, ink);
    super::marks::stroke(canvas, at(short, 0.0), at(-short, long), thick, ink);
}

/// Draws it. `hosts` are the trackers the page was kept from; for a page of Sonari's own
/// `count` is the last 30 days'.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    t: &SonariStrings,
    state: &PanelState,
    geom: &Geom,
    hosts: &[String],
    count: usize,
    palette: &ThemeTokens,
    s: f32,
) {
    let panel = geom.panel;
    let r = |v: f32| (v * s).round();
    let ink = palette.primary;
    let px = FONT * s;
    let badge = RectF::new(panel.x + r(BADGE.x), panel.y + r(BADGE.y), r(BADGE.width), r(BADGE.height));
    let lit = (count > 0 || state.ads.is_some_and(|ads| ads > 0)) && matches!(state.standing, Standing::On | Standing::Own);
    draw_badge(canvas, text, badge, count, lit);
    let line_h = r(LINE_H);
    let title = RectF::new(panel.x + r(TEXT_X), panel.y + r(16.5), geom.info.x - panel.x - r(TEXT_X) - r(2.0), line_h);
    text.draw_text_in_rect(canvas, &state.title, title, FontFace::Semibold, px, ink);
    for (n, line) in geom.lines.iter().enumerate() {
        let at = RectF::new(title.x, title.bottom() + r(2.0) + line_h * n as f32, panel.right() - title.x - r(14.0), line_h);
        text.draw_text_in_rect(canvas, line, at, FontFace::Regular, px, with_alpha(ink, 0.88));
    }
    if state.hover == Some(Part::Info) {
        canvas.fill_circle(geom.info.center_x(), geom.info.center_y(), geom.info.width * 0.5, with_alpha(ink, 0.10));
    }
    draw_info(canvas, geom.info, with_alpha(ink, 0.62), s);
    if state.focus == Some(Part::Info) {
        canvas.focus_ring(geom.info, geom.info.width * 0.5, with_alpha(palette.blue, 0.75), s);
    }
    let Some(body) = geom.body else {
        return;
    };
    let rule = s.round().max(1.0);
    canvas.fill_rect(RectF::new(panel.x + rule, body.y, panel.width - rule * 2.0, rule), with_alpha(ink, 0.11));
    // The list goes under the panel's round foot, not past it.
    let inside = RectF::new(body.x, body.y + rule, body.width, body.height - rule * 2.0);
    let mut list = canvas.with_clip(ClipRect::from_rect_f(inside));
    let section = RectF::new(geom.section.x, geom.section.y - state.scroll, geom.section.width, geom.section.height);
    if state.hover == Some(Part::Section) {
        let well = RectF::new(section.x + r(5.0), section.center_y() - r(13.0), section.width - r(10.0), r(24.0));
        list.fill_rounded_rect(well, r(7.0), with_alpha(ink, 0.06));
    }
    if state.focus == Some(Part::Section) {
        let well = RectF::new(section.x + r(5.0), section.center_y() - r(13.0), section.width - r(10.0), r(24.0));
        list.focus_ring(well, r(7.0), with_alpha(palette.blue, 0.75), s);
    }
    let heading_y = section.y + r(21.0);
    chevron(&mut list, section.x + r(16.0), heading_y, 9.5 * s, 1.4 * s, if state.open { 1.0 } else { 0.0 }, with_alpha(ink, 0.45));
    let heading = RectF::new(section.x + r(27.5), heading_y - line_h * 0.5, section.width - r(44.0), line_h);
    text.draw_text_in_rect(&mut list, t.privacy_on_page, heading, FontFace::Regular, px, with_alpha(ink, 0.92));
    for (host, row) in hosts.iter().zip(&geom.rows) {
        let row = RectF::new(row.x, row.y - state.scroll, row.width, row.height);
        if row.bottom() < inside.y || row.y > inside.bottom() {
            continue;
        }
        list.fill_rect(RectF::new(row.x, row.y, row.width, rule), with_alpha(ink, 0.13));
        text.draw_text_in_rect(&mut list, host, row, FontFace::Regular, px, with_alpha(ink, 0.84));
    }
    draw_overlay_scrollbar(&mut list, inside, state.scroll, geom.most_scroll, 1.0, false, palette, s);
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;

    fn engine() -> TextEngine {
        TextEngine::from_system_fonts(&shell_ports::FontSourcePort::load_ui_fonts(&crate::finder_fonts::Win32FontSource))
    }

    fn state(standing: Standing) -> PanelState {
        PanelState { tab: 1, title: "betterbuild.cc".into(), standing, trackers: true, ads: None, open: true, scroll: 0.0, hover: None, focus: None }
    }

    fn lay(state: &PanelState, count: usize, button_x: f32, width: f32) -> Geom {
        let t = sonari_strings_in(Language::EnUs);
        geometry(&mut engine(), t, state, count, RectF::new(button_x, 8.0, 36.0, 36.0), 52.0, width, 1.0)
    }

    #[test]
    fn it_hangs_centred_from_the_shield_and_stays_in_the_window() {
        let g = lay(&state(Standing::On), 12, 400.0, 1200.0);
        let panel = |g: &Geom| RectF::new(g.layer.x + g.panel.x, g.layer.y + g.panel.y, g.panel.width, g.panel.height);
        let p = panel(&g);
        assert!((p.center_x() - 418.0).abs() <= 1.0 && p.y > 52.0);
        assert_eq!((p.width, p.height), (WIDTH, MOST_HEIGHT));
        assert!(g.most_scroll > 0.0, "twelve do not fit");
        for (x, width) in [(10.0, 1200.0), (1150.0, 1200.0), (150.0, 420.0)] {
            let g = lay(&state(Standing::On), 12, x, width);
            let p = panel(&g);
            assert!(p.x >= 8.0 && p.right() <= width - 8.0, "{x} in {width}: {p:?}");
        }
    }

    #[test]
    fn it_is_no_taller_than_what_it_says() {
        let few = lay(&state(Standing::On), 2, 400.0, 1200.0);
        assert!(few.panel.height < MOST_HEIGHT && few.most_scroll == 0.0 && few.rows.len() == 2);
        for standing in [Standing::On, Standing::Allowed, Standing::Off] {
            let none = lay(&state(standing), 0, 400.0, 1200.0);
            assert!(none.body.is_none() && none.panel.height < few.panel.height);
        }
        let mut shut = state(Standing::On);
        shut.open = false;
        let shut = lay(&shut, 40, 400.0, 1200.0);
        assert!(shut.rows.is_empty() && shut.most_scroll == 0.0);
        assert!(lay(&state(Standing::Own), 72, 400.0, 1200.0).body.is_none(), "its own pages have no list");
    }

    #[test]
    fn its_parts_are_hit_where_they_are_drawn_even_scrolled() {
        let g = lay(&state(Standing::On), 40, 400.0, 1200.0);
        let on = |r: RectF| (g.layer.x + r.center_x(), g.layer.y + r.center_y());
        let (x, y) = on(g.info);
        assert_eq!(g.part_at(x, y, 0.0), Some(Part::Info));
        let (x, y) = on(g.section);
        assert_eq!(g.part_at(x, y, 0.0), Some(Part::Section));
        assert_eq!(g.part_at(x, y, 200.0), None, "scrolled away");
        assert!(g.contains(x, y) && !g.contains(g.layer.x, g.layer.y));
        let mut st = state(Standing::On);
        st.cycle(true);
        assert_eq!(st.focus, Some(Part::Info));
        st.cycle(true);
        assert_eq!(st.focus, Some(Part::Section));
        st.cycle(false);
        assert_eq!(st.focus, Some(Part::Info), "with no list there is only the report");
    }

    #[test]
    fn it_counts_one_and_many_and_says_why_there_are_none() {
        let t = sonari_strings_in(Language::EnUs);
        assert_eq!(words(t, &state(Standing::On), 1), t.privacy_one);
        assert!(words(t, &state(Standing::On), 12).starts_with("12 "));
        assert_eq!(words(t, &state(Standing::On), 0), t.privacy_none);
        assert_eq!(words(t, &state(Standing::Allowed), 0), t.privacy_allowed);
        assert_eq!(words(t, &state(Standing::Off), 0), t.privacy_off);
        let with = |standing, trackers, ads| PanelState { trackers, ads: Some(ads), ..state(standing) };
        assert_eq!(words(t, &with(Standing::Allowed, true, 3), 0), t.privacy_allowed_ads);
        assert_eq!(words(t, &with(Standing::On, false, 3), 0), t.privacy_off);
        assert_eq!(words_on_ads(t, &with(Standing::On, true, 0)), None);
        assert_eq!(words_on_ads(t, &with(Standing::On, true, 1)).as_deref(), Some(t.privacy_ads_one));
        assert!(words_on_ads(t, &with(Standing::On, true, 14)).unwrap().starts_with("14 "));
        assert_eq!(words_on_ads(t, &with(Standing::Allowed, true, 14)), None, "nothing is stopped there now");
        let plain = lay(&state(Standing::On), 2, 400.0, 1200.0).panel.height;
        let ads = lay(&with(Standing::On, true, 14), 2, 400.0, 1200.0).panel.height;
        assert!(ads >= plain && ads <= plain + LINE_H, "one line more at most");
    }

    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows sonari_privacy_panel_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNGs to look at"]
    fn sonari_privacy_panel_snapshot() {
        let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let hosts: Vec<String> = [
            "securepubads.g.doubleclick.net",
            "contextual.media.net",
            "c.amazon-adsystem.com",
            "cdn.optimizely.com",
            "sb.scorecardresearch.com",
            "www.google-analytics.com",
            "tags.bluekai.com",
        ]
        .map(String::from)
        .to_vec();
        for (name, dark, lang, s, count) in [
            ("light", false, Language::EnUs, 1.0, 12usize),
            ("light2x", false, Language::EnUs, 2.0, 12),
            ("dark2x", true, Language::PtBr, 2.0, 7),
            ("one2x", false, Language::PtBr, 2.0, 1),
            ("none2x", false, Language::EnUs, 2.0, 0),
            ("many2x", true, Language::EnUs, 2.0, 128),
        ] {
            let t = sonari_strings_in(lang);
            let mut text = engine();
            let mut st = state(Standing::On);
            st.hover = (count == 7).then_some(Part::Info);
            st.ads = (count != 12).then_some(count * 3);
            let palette = super::super::glass_layer::inks(super::super::tokens(&shell_core::Appearance::default(), dark));
            let button = RectF::new(190.0 * s, 8.0 * s, 36.0 * s, 36.0 * s);
            let g = geometry(&mut text, t, &st, count, button, 52.0 * s, 420.0 * s, s);
            let (w, h) = (g.layer.width as usize, g.layer.height as usize);
            let mut px = vec![0u32; w * h];
            {
                let mut canvas = Canvas::new(&mut px, w, h);
                draw(&mut canvas, &mut text, t, &st, &g, &hosts, count, &palette, s);
            }
            let glass = super::super::glass::panel_glass(g.in_window(), g.layer, radius(s));
            let rgb = super::super::glass_layer::picture(&px, (w, h), glass, dark, s);
            std::fs::write(dir.join(format!("sonari-privacy-panel-{name}.png")), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
        }
    }
}
