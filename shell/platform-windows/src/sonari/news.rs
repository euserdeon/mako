//! What is new in this version, for the page of the welcome screen that tells it once after an
//! update: what is told, and the picture of each thing. They are photographs and what Sonari itself
//! shows over them, taken of its own windows (`news/`); what is said on them is written here, in the
//! person's language. A picture moves a little when it is first seen, and is still from then on.

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::thread::JoinHandle;

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::{straight_to_premul, with_alpha};
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::icons::SymbolAtlas;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::{ThemeTokens, Typography};
use shell_core::i18n::{fill, sonari_strings_in};
use shell_core::sonari::update::Version;
use shell_core::{GlassProfile, IconBitmap, Language, SonariStrings};
use shell_ui::WebIcon;

use super::glass::{SHADOW_PAD, panel_body, panel_edge, panel_shadow};
use super::menu_look;
use super::menu_marks::{self, PanelMarks, Weight};
use super::translate_card::{self, Card, Say};
use super::translate_ui::Stage;

/// The version the page tells of. One that has nothing to tell leaves it as it is.
pub(super) const OF: Version = Version { major: 1, minor: 0, patch: 5 };

/// What has a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Art {
    Darker,
    Weight,
    Tabs,
    Translation,
    Extensions,
    Inspector,
    Letters,
    Files,
}

impl Art {
    /// Those of this version first, and then those of the one before.
    pub(super) const ALL: [Self; 8] =
        [Self::Darker, Self::Weight, Self::Tabs, Self::Translation, Self::Extensions, Self::Inspector, Self::Letters, Self::Files];

    /// What it is called, and what there is to know of it.
    pub(super) fn words(self, t: &SonariStrings) -> (&'static str, &'static str) {
        match self {
            Self::Darker => (t.news_darker, t.news_darker_text),
            Self::Weight => (t.news_weight, t.news_weight_text),
            Self::Tabs => (t.news_tabs, t.news_tabs_text),
            Self::Translation => (t.news_translation, t.news_translation_text),
            Self::Extensions => (t.news_extensions, t.news_extensions_text),
            Self::Inspector => (t.news_inspector, t.news_inspector_text),
            Self::Letters => (t.news_letters, t.news_letters_text),
            Self::Files => (t.news_files, t.news_files_text),
        }
    }

    /// How large its picture was made, in DIPs. Where there is more or less room it is as much
    /// larger or smaller.
    pub(super) const fn size(self) -> (f32, f32) {
        match self {
            Self::Darker | Self::Translation => (624.0, 280.0),
            _ => (306.0, 176.0),
        }
    }

    /// Whether it takes all of the page's width. The others are two by two.
    pub(super) const fn is_wide(self) -> bool {
        self.size().0 > 400.0
    }
}

/// How long each picture has been on its way, in seconds, in the order of [`Art::ALL`].
pub(super) type Played = [f32; Art::ALL.len()];
/// When all of a picture is where it stays.
pub(super) const STILL: f32 = 1.9;

/// The rest, each a line with a symbol before it.
pub(super) fn rest(t: &SonariStrings) -> [(Sign, &'static str); 7] {
    [
        (Sign::Symbol(cup::VIEWFINDER), t.news_pointer),
        (Sign::Symbol(cup::SQUARE_GRID_2X2), t.news_apps),
        (Sign::Symbol(cup::RECTANGLE_STACK), t.news_glides),
        (Sign::Mark(WebIcon::SideBar), t.news_side),
        (Sign::Symbol(cup::SEARCH), t.news_icons),
        (Sign::Symbol(cup::INFO_CIRCLE), t.news_errors),
        (Sign::Symbol(cup::BOLT), t.news_light),
    ]
}

/// What stands before a line of the rest: a symbol of the font's, or a mark of the browser's own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Sign {
    Symbol(char),
    Mark(WebIcon),
}

impl Sign {
    pub(super) fn draw(self, canvas: &mut Canvas<'_>, glyphs: &mut SymbolAtlas, middle: (f32, f32), argb: u32, s: f32) {
        match self {
            Self::Symbol(symbol) => canvas.blit_centered_mask(glyphs.mask(symbol, (18.0 * s).round() as u32), middle.0, middle.1, argb),
            Self::Mark(icon) => mark(canvas, icon, middle, menu_marks::ROOM * s, argb),
        }
    }
}

/// A picture, or a piece of one that comes to its place by itself. Each has two pixels to a DIP.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Plate {
    /// A window in the usual dark look over hills, and one in the darker look to come before it.
    Dusk,
    Night,
    /// The tabs over a page, and the card of the one in the middle, with nothing where its number is.
    Bar,
    Card,
    /// The end of the tabs, and the same with one more.
    LastTab,
    NewTab,
    /// A window over a wall, with room in its field for the button and in its page for a headline.
    Window,
    Toolbar,
    /// What an extension opens under its button.
    Palette,
    Page,
    /// The part of the page that is marked while it is inspected.
    Marked,
    Tree,
    Lighthouse,
    /// White where something stands before what is behind the lighthouse.
    LighthouseFront,
    Wall,
    Film,
    Photo,
    Booklet,
}

impl Plate {
    const ALL: [Self; 18] = [
        Self::Dusk,
        Self::Night,
        Self::Bar,
        Self::Card,
        Self::LastTab,
        Self::NewTab,
        Self::Window,
        Self::Toolbar,
        Self::Palette,
        Self::Page,
        Self::Marked,
        Self::Tree,
        Self::Lighthouse,
        Self::LighthouseFront,
        Self::Wall,
        Self::Film,
        Self::Photo,
        Self::Booklet,
    ];

    const fn bytes(self) -> &'static [u8] {
        match self {
            Self::Dusk => include_bytes!("news/dusk.jpg"),
            Self::Night => include_bytes!("news/night.jpg"),
            Self::Bar => include_bytes!("news/bar.jpg"),
            Self::Card => include_bytes!("news/card.jpg"),
            Self::LastTab => include_bytes!("news/last-tab.jpg"),
            Self::NewTab => include_bytes!("news/new-tab.jpg"),
            Self::Window => include_bytes!("news/window.jpg"),
            Self::Toolbar => include_bytes!("news/toolbar.jpg"),
            Self::Palette => include_bytes!("news/palette.jpg"),
            Self::Page => include_bytes!("news/page.jpg"),
            Self::Marked => include_bytes!("news/marked.jpg"),
            Self::Tree => include_bytes!("news/tree.png"),
            Self::Lighthouse => include_bytes!("news/lighthouse.jpg"),
            Self::LighthouseFront => include_bytes!("news/lighthouse-front.png"),
            Self::Wall => include_bytes!("news/wall.jpg"),
            Self::Film => include_bytes!("news/film.jpg"),
            Self::Photo => include_bytes!("news/photo.jpg"),
            Self::Booklet => include_bytes!("news/booklet.jpg"),
        }
    }
}

/// The pictures while the page is open: decoded on a thread of their own, so that the window does
/// not wait, and each kept at the size it is drawn. They go with the page.
#[derive(Default)]
pub(super) struct Plates {
    coming: Cell<Option<JoinHandle<Vec<Option<IconBitmap>>>>>,
    here: OnceCell<Vec<Option<Rc<IconBitmap>>>>,
    sized: RefCell<Vec<(Plate, Rc<IconBitmap>)>>,
}

impl Plates {
    pub(super) fn open() -> Self {
        let all = || Plate::ALL.into_iter().map(|plate| super::image::decode_away(plate.bytes(), u32::MAX)).collect();
        let coming = std::thread::Builder::new().name("sonari-news".into()).spawn(all).ok();
        Self { coming: Cell::new(coming), ..Self::default() }
    }

    /// `plate` at `(w, h)` pixels. None where it could not be read.
    fn at(&self, plate: Plate, (w, h): (u32, u32)) -> Option<Rc<IconBitmap>> {
        let here = self.here.get_or_init(|| {
            let all = self.coming.take().and_then(|coming| coming.join().ok()).unwrap_or_default();
            all.into_iter().map(|one| one.map(Rc::new)).collect()
        });
        let whole = here.get(Plate::ALL.iter().position(|&one| one == plate)?)?.as_ref()?;
        let fits = |one: &IconBitmap| (one.width, one.height) == (w, h);
        if fits(whole) {
            return Some(whole.clone());
        }
        let mut sized = self.sized.borrow_mut();
        if let Some((_, one)) = sized.iter().find(|(of, one)| *of == plate && fits(one)) {
            return Some(one.clone());
        }
        let mut pixels = vec![0u32; w as usize * h as usize];
        Canvas::new(&mut pixels, w as usize, h as usize).blit_bitmap(whole, RectF::new(0.0, 0.0, w as f32, h as f32), 1.0);
        let one = Rc::new(IconBitmap::new(w, h, pixels));
        // One size of each is enough: another is of another scale, and the first is not asked for again.
        sized.retain(|(of, _)| *of != plate);
        sized.push((plate, one.clone()));
        Some(one)
    }
}

/// What the pictures are drawn with.
pub(super) struct Pens<'a> {
    pub text: &'a mut TextEngine,
    pub palette: &'a ThemeTokens,
    pub glass: GlassProfile,
    pub lang: Language,
    pub plates: Option<&'a Plates>,
}

/// A stage with its picture over all of it: a point of the picture's own is `k` pixels.
struct Set<'a> {
    x: f32,
    y: f32,
    k: f32,
    plates: Option<&'a Plates>,
}

impl Set<'_> {
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        (self.x + x * self.k, self.y + y * self.k)
    }

    /// A box of the picture's, on whole pixels.
    fn rect(&self, (x, y): (f32, f32), (w, h): (f32, f32)) -> RectF {
        let (x, y) = self.at(x, y);
        RectF::new(x.round(), y.round(), (w * self.k).round().max(1.0), (h * self.k).round().max(1.0))
    }

    fn plate(&self, plate: Plate, rect: RectF) -> Option<Rc<IconBitmap>> {
        self.plates?.at(plate, (rect.width as u32, rect.height as u32))
    }

    /// Draws `plate` at `rect`, `seen` of it, its corners as round as `radius`.
    fn put(&self, canvas: &mut Canvas<'_>, plate: Plate, rect: RectF, radius: f32, seen: f32) {
        if seen > 0.0
            && let Some(picture) = self.plate(plate, rect)
        {
            canvas.blit_bitmap_rounded(&picture, rect, radius, seen);
        }
    }
}

/// Draws the picture of `art` on `stage`, `at` seconds after it began.
pub(super) fn draw(canvas: &mut Canvas<'_>, pens: &mut Pens<'_>, art: Art, stage: RectF, at: f32) {
    let mut inside = canvas.with_clip(ClipRect::from_rect_f(stage));
    let canvas = &mut inside;
    let (w, h) = art.size();
    let k = (stage.width / w).max(stage.height / h);
    let (w, h) = (w * k, h * k);
    let set = Set { x: stage.center_x() - w * 0.5, y: stage.center_y() - h * 0.5, k, plates: pens.plates };
    // Under a picture that could not be read, a clear sky.
    canvas.fill_rect(stage, SKY);
    let whole = match art {
        Art::Darker => Plate::Dusk,
        Art::Weight => Plate::Bar,
        Art::Tabs => Plate::LastTab,
        Art::Translation => Plate::Window,
        Art::Extensions => Plate::Toolbar,
        Art::Inspector => Plate::Page,
        Art::Letters => Plate::Lighthouse,
        Art::Files => Plate::Wall,
    };
    set.put(canvas, whole, RectF::new(set.x.floor(), set.y.floor(), w.ceil(), h.ceil()), 0.0, 1.0);
    match art {
        Art::Darker => darker(canvas, &set, at),
        Art::Weight => weight(canvas, pens, &set, at),
        Art::Tabs => tabs(canvas, &set, at),
        Art::Translation => translation(canvas, pens, &set, at),
        Art::Extensions => extensions(canvas, &set, at),
        Art::Inspector => inspector(canvas, &set, at),
        Art::Letters => letters(canvas, pens, &set, at),
        Art::Files => files(canvas, &set, at),
    }
}

const SKY: u32 = 0xFF_4FA8F5;

/// How far (0..1) what begins at `from` and takes `long` seconds is `at` seconds in.
fn along(at: f32, from: f32, long: f32) -> f32 {
    ((at - from) / long).clamp(0.0, 1.0)
}

/// Quick at first, and slower as it comes to its place.
fn ease(p: f32) -> f32 {
    1.0 - (1.0 - p).powi(3)
}

/// The same, a little past its place and back.
fn spring(p: f32) -> f32 {
    let q = p - 1.0;
    1.0 + 2.4 * q * q * q + 1.4 * q * q
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// How a piece is on its way: how much of it is seen, how large it is, the point it grows from, and
/// how far from its place it is.
struct Pose {
    seen: f32,
    size: f32,
    from: (f32, f32),
    off: (f32, f32),
}

impl Pose {
    /// Opens from `from`, as a menu does.
    fn opening(at: f32, begins: f32, from: (f32, f32)) -> Self {
        let size = mix(0.86, 1.0, spring(along(at, begins, 0.42)));
        Self { seen: ease(along(at, begins, 0.2)), size, from, off: (0.0, 0.0) }
    }
}

/// Draws a piece on a layer of its own, which lies at `rect` once it is in its place.
fn piece(canvas: &mut Canvas<'_>, rect: RectF, pose: &Pose, draw: impl FnOnce(&mut Canvas<'_>)) {
    if pose.seen <= 0.0 {
        return;
    }
    let (w, h) = (rect.width.ceil(), rect.height.ceil());
    let mut pixels = vec![0u32; w as usize * h as usize];
    draw(&mut Canvas::new(&mut pixels, w as usize, h as usize));
    let picture = IconBitmap::new(w as u32, h as u32, pixels);
    let place = |at: f32, from: f32, off: f32| from + (at - from) * pose.size + off;
    let seen = RectF::new(place(rect.x, pose.from.0, pose.off.0), place(rect.y, pose.from.1, pose.off.1), w * pose.size, h * pose.size);
    canvas.blit_bitmap_between(&picture, seen, pose.seen);
}

/// `rect` with `pad` more on each side of it, and where `rect` is on a layer of that size.
fn padded(rect: RectF, pad: f32) -> (RectF, RectF) {
    let layer = RectF::new(rect.x - pad, rect.y - pad, rect.width + pad * 2.0, rect.height + pad * 2.0);
    (layer, RectF::new(pad, pad, rect.width, rect.height))
}

fn mark(canvas: &mut Canvas<'_>, icon: WebIcon, (cx, cy): (f32, f32), size: f32, argb: u32) {
    let s = size / menu_marks::ROOM;
    let side = menu_marks::room(s);
    let corner = |middle: f32| (middle - side as f32 * 0.5).round() as i32;
    canvas.blit_alpha_mask(&menu_marks::mask(icon, Weight::Menu, s), side, side, corner(cx), corner(cy), argb);
}

// ----- The darker look -----

/// Where the window in the darker look is, how round its corners are, and how large it is drawn.
const NIGHT: (f32, f32, f32, f32) = (162.0, 113.0, 430.0, 186.0);
const NIGHT_ROUND: f32 = 17.0;
const NIGHT_SIZE: f32 = 0.61;

/// The window in the darker look comes up before the other.
fn darker(canvas: &mut Canvas<'_>, set: &Set<'_>, at: f32) {
    let pose = Pose { seen: ease(along(at, 0.3, 0.3)), size: 1.0, from: (0.0, 0.0), off: (0.0, 60.0 * set.k * (1.0 - spring(along(at, 0.3, 0.8)))) };
    lay(canvas, set, Plate::Night, set.rect((NIGHT.0, NIGHT.1), (NIGHT.2, NIGHT.3)), (NIGHT_ROUND, NIGHT_SIZE), &pose, false);
}

// ----- What a tab takes of the memory -----

/// Where the card is, how large it is drawn, and in it the end and the middle of its number.
const CARD: (f32, f32, f32, f32) = (28.3, 29.2, 249.4, 141.5);
const CARD_SIZE: f32 = 306.0 / 346.0;
const NUMBER: (f32, f32) = (235.3, 125.4);
const MEGABYTES: f32 = 312.0;

/// The tab's card opens, and its number goes up to what it is.
fn weight(canvas: &mut Canvas<'_>, pens: &mut Pens<'_>, set: &Set<'_>, at: f32) {
    let rect = set.rect((CARD.0, CARD.1), (CARD.2, CARD.3));
    let pose = Pose::opening(at, 0.3, (rect.center_x(), rect.y));
    lay(canvas, set, Plate::Card, rect, (14.0 * CARD_SIZE, CARD_SIZE), &pose, false);
    let seen = ease(along(at, 0.55, 0.2));
    if seen > 0.0 {
        let much = MEGABYTES * ease(along(at, 0.55, 1.1));
        let words = fill(sonari_strings_in(pens.lang).tr_megabytes, &[&format!("{much:.0}")]);
        let size = Typography::CAPTION * CARD_SIZE * set.k;
        let wide = pens.text.measure_width(&words, FontFace::Semibold, size).ceil();
        let (right, middle) = (rect.x + NUMBER.0 * set.k, rect.y + NUMBER.1 * set.k);
        let line = RectF::new(right - wide, middle - size, wide + 2.0, size * 2.0);
        pens.text.draw_text_in_rect(canvas, &words, line, FontFace::Semibold, size, with_alpha(ThemeTokens::light().blue, seen));
    }
}

// ----- Tabs -----

/// One more tab opens after the last, and its page with it.
fn tabs(canvas: &mut Canvas<'_>, set: &Set<'_>, at: f32) {
    let (w, h) = Art::Tabs.size();
    set.put(canvas, Plate::NewTab, RectF::new(set.x.floor(), set.y.floor(), (w * set.k).ceil(), (h * set.k).ceil()), 0.0, ease(along(at, 0.5, 0.45)));
}

// ----- Translation -----

/// How large the window of the picture is, and where in it the button and the field's end are.
const WINDOW: f32 = 0.74;
const BUTTON: (f32, f32) = (250.3, 45.2);
const UNDER_FIELD: f32 = 58.6;
/// Where the headline is, in the sky beside the card.
const HEADLINE: (f32, f32, f32, f32) = (393.0, 88.0, 196.0, 36.0);
const HEADLINE_FONT: f32 = 31.0;

/// The language of the page in the picture, and the one it is turned into.
fn pair(lang: Language) -> (Language, Language) {
    (if lang == Language::FrFr { Language::EnUs } else { Language::FrFr }, lang)
}

/// The button in the field is lit, its card opens, and the page's headline is in the other language.
fn translation(canvas: &mut Canvas<'_>, pens: &mut Pens<'_>, set: &Set<'_>, at: f32) {
    let (from, into) = pair(pens.lang);
    // The window is by day whatever the theme is.
    let palette = ThemeTokens { blue: pens.palette.blue, ..ThemeTokens::light() };
    let (s, button) = (WINDOW * set.k, set.at(BUTTON.0, BUTTON.1));
    let lit = ease(along(at, 0.25, 0.2));
    let size = menu_marks::ROOM * s * super::scene::TRANSLATE;
    mark(canvas, WebIcon::Translate, button, size, with_alpha(palette.secondary, 1.0 - lit));
    mark(canvas, WebIcon::Translate, button, size, with_alpha(palette.blue, lit));

    let (out, come) = (ease(along(at, 0.7, 0.28)), ease(along(at, 0.86, 0.45)));
    for (lang, seen, off) in [(from, 1.0 - out, -6.0 * out), (into, come, 8.0 * (1.0 - come))] {
        let lines: Vec<&str> = sonari_strings_in(lang).news_headline.split('\n').collect();
        let widest = lines.iter().map(|line| pens.text.measure_width(line, FontFace::Bold, HEADLINE_FONT * set.k)).fold(1.0, f32::max);
        let font = HEADLINE_FONT * set.k * (HEADLINE.2 * set.k / widest).min(1.0);
        let layer = set.rect((HEADLINE.0, HEADLINE.1), (HEADLINE.2 + 4.0, HEADLINE.3 * lines.len() as f32));
        let pose = Pose { seen, size: 1.0, from: (0.0, 0.0), off: (0.0, off * set.k) };
        piece(canvas, layer, &pose, |canvas| {
            for (n, line) in lines.iter().enumerate() {
                let one = HEADLINE.3 * set.k;
                pens.text.draw_text_in_rect(canvas, line, RectF::new(0.0, one * n as f32, layer.width, one), FontFace::Bold, font, 0xFF_FFFFFF);
            }
        });
    }

    let code = |lang: Language| &lang.code()[..2];
    let say = Say {
        site: String::new(),
        from: Some(code(from)),
        picked: false,
        into: code(into),
        stage: Stage::Shown,
        can: true,
        missing: None,
        here: 1.0,
        trouble: None,
    };
    let (t, chip) = (sonari_strings_in(into), RectF::new(button.0, button.1, 0.0, 0.0));
    let (below, end) = (set.at(0.0, UNDER_FIELD).1, set.at(Art::Translation.size().0, 0.0).0);
    let geom = translate_card::geometry(pens.text, t, into == Language::PtBr, &say, chip, below, end, s);
    let top = (button.0, geom.in_window().y);
    let mut symbols = PanelMarks::default();
    piece(canvas, geom.layer, &Pose::opening(at, 0.35, top), |canvas| {
        panel_body(canvas, geom.panel, menu_look::radii(s).0, false, s);
        let mut pens = translate_card::Pens { text: &mut *pens.text, symbols: &mut symbols, palette: &palette, glass: pens.glass };
        translate_card::draw(canvas, &mut pens, t, &say, &Card::new(0, &say), &geom, s);
    });
}

// ----- Extensions -----

/// How large the toolbar of the picture is, where what an extension opened is, and the middle of
/// its button.
const TOOLBAR: f32 = 0.62;
const PALETTE: (f32, f32, f32, f32) = (71.0, 35.6, 156.5, 129.0);
const PALETTE_BUTTON: f32 = 149.4;

fn extensions(canvas: &mut Canvas<'_>, set: &Set<'_>, at: f32) {
    let rect = set.rect((PALETTE.0, PALETTE.1), (PALETTE.2, PALETTE.3));
    float(canvas, set, Plate::Palette, rect, (6.5, TOOLBAR), &Pose::opening(at, 0.3, (set.at(PALETTE_BUTTON, 0.0).0, rect.y)));
}

/// Draws `plate` at `rect` as one of the browser's floating panels, its corners as round as `round`
/// and it drawn `size` times as large as the browser does.
fn float(canvas: &mut Canvas<'_>, set: &Set<'_>, plate: Plate, rect: RectF, look: (f32, f32), pose: &Pose) {
    lay(canvas, set, plate, rect, look, pose, true);
}

/// The same, with a panel's `edge` or with the one it has in the picture.
fn lay(canvas: &mut Canvas<'_>, set: &Set<'_>, plate: Plate, rect: RectF, (round, size): (f32, f32), pose: &Pose, edge: bool) {
    let (radius, s) = (round * set.k, size * set.k);
    let (layer, inner) = padded(rect, (SHADOW_PAD * s).ceil());
    piece(canvas, layer, pose, |canvas| {
        panel_shadow(canvas, inner, radius, false, s);
        set.put(canvas, plate, inner, radius, 1.0);
        if edge {
            panel_edge(canvas, inner, radius, false, s);
        }
    });
}

// ----- Web Inspector -----

const MARKED: (f32, f32) = (149.5, 103.5);
const TREE: (f32, f32, f32, f32) = (76.0, 110.0, 214.0, 85.5);

/// The headline of the page is marked, and what it is made of comes up from below.
fn inspector(canvas: &mut Canvas<'_>, set: &Set<'_>, at: f32) {
    set.put(canvas, Plate::Marked, set.rect((0.0, 0.0), MARKED), 0.0, ease(along(at, 0.25, 0.3)));
    let up = along(at, 0.5, 0.6);
    let pose = Pose { seen: ease(along(at, 0.5, 0.25)), size: 1.0, from: (0.0, 0.0), off: (0.0, 46.0 * set.k * (1.0 - spring(up))) };
    float(canvas, set, Plate::Tree, set.rect((TREE.0, TREE.1), (TREE.2, TREE.3)), (8.0, TOOLBAR), &pose);
}

// ----- Letters -----

const LETTERS: &str = "Aa";
/// Where their middle and their feet are, and how large they are.
const STAND: (f32, f32, f32) = (154.5, 127.0, 158.0);

/// Two letters rise from the sea, behind the lighthouse.
fn letters(canvas: &mut Canvas<'_>, pens: &mut Pens<'_>, set: &Set<'_>, at: f32) {
    let (w, h) = Art::Letters.size();
    let all = set.rect((0.0, 0.0), (w, h));
    let Some(front) = set.plate(Plate::LighthouseFront, all) else {
        return;
    };
    let size = STAND.2 * set.k;
    let up = spring(along(at, 0.2, 0.9));
    let feet = (STAND.1 + 130.0 * (1.0 - up)) * set.k;
    let (wide, high) = (all.width as usize, all.height as usize);
    let mut layer = vec![0u32; wide * high];
    let rect = RectF::new(STAND.0 * set.k - size * 2.0, feet - size * 0.354 - size, size * 4.0, size * 2.0);
    pens.text.draw_text_centered(&mut Canvas::new(&mut layer, wide, high), LETTERS, rect, FontFace::Bold, size, 0xFF_FFFFFF);
    for (n, (&letter, &before)) in layer.iter().zip(&front.bgra_premul).enumerate() {
        let seen = (letter >> 24) * (255 - (before & 0xFF)) / 255;
        if seen > 0 {
            canvas.blend_pixel(all.x as i32 + (n % wide) as i32, all.y as i32 + (n / wide) as i32, seen << 24 | seen << 16 | seen << 8 | seen);
        }
    }
}

// ----- Files -----

/// A sheet of paper turned round its middle, `s` pixels to a DIP.
struct Sheet {
    middle: (f32, f32),
    sin: f32,
    cos: f32,
    /// Half of it, and how round its corners are, in pixels.
    half: (f32, f32),
    round: f32,
    s: f32,
}

impl Sheet {
    /// Where the pixel `(x, y)` is on it, in pixels from its middle.
    fn place(&self, x: f32, y: f32) -> (f32, f32) {
        let (dx, dy) = (x - self.middle.0, y - self.middle.1);
        (dx * self.cos + dy * self.sin, dy * self.cos - dx * self.sin)
    }

    /// How far `(x, y)` from its middle is out of it.
    fn body(&self, x: f32, y: f32) -> f32 {
        let (dx, dy) = (x.abs() - self.half.0 + self.round, y.abs() - self.half.1 + self.round);
        dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - self.round
    }

    /// All of it and `more` round it.
    fn reach(&self, clip: ClipRect, more: f32) -> ClipRect {
        let reach = (self.half.0.hypot(self.half.1) + more).ceil();
        clip.intersect(ClipRect::from_rect_f(RectF::new(self.middle.0 - reach, self.middle.1 - reach, reach * 2.0, reach * 2.0)))
    }

    /// Draws `picture` on it, over its shadow.
    fn draw(&self, canvas: &mut Canvas<'_>, picture: &IconBitmap) {
        // Soft: darkest at its edge, and nothing `spread` away.
        let (spread, drop) = (18.0 * self.s, 5.0 * self.s);
        let clip = self.reach(canvas.clip, spread + drop);
        for (y, x) in (clip.y0..clip.y1).flat_map(|y| (clip.x0..clip.x1).map(move |x| (y, x))) {
            let (px, py) = self.place(x as f32 + 0.5, y as f32 + 0.5 - drop);
            let left = 1.0 - (self.body(px, py) / spread).clamp(0.0, 1.0);
            if left > 0.0 {
                canvas.blend_pixel(x, y, straight_to_premul(with_alpha(0xFF_000000, 0.42 * left * left * left)));
            }
        }
        let (w, h) = (picture.width as i32, picture.height as i32);
        let pixel = |x: i32, y: i32| picture.bgra_premul[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize];
        let clip = self.reach(canvas.clip, 2.0);
        for (y, x) in (clip.y0..clip.y1).flat_map(|y| (clip.x0..clip.x1).map(move |x| (y, x))) {
            let (px, py) = self.place(x as f32 + 0.5, y as f32 + 0.5);
            let seen = (0.5 - self.body(px, py)).clamp(0.0, 1.0);
            if seen <= 0.0 {
                continue;
            }
            // Between the four pixels round the point.
            let (u, v) = (px + w as f32 * 0.5 - 0.5, py + h as f32 * 0.5 - 0.5);
            let (u0, v0) = (u.floor(), v.floor());
            let (fu, fv) = (u - u0, v - v0);
            let (u0, v0) = (u0 as i32, v0 as i32);
            let four = [(0, 0, (1.0 - fu) * (1.0 - fv)), (1, 0, fu * (1.0 - fv)), (0, 1, (1.0 - fu) * fv), (1, 1, fu * fv)].map(|(dx, dy, much)| (pixel(u0 + dx, v0 + dy), much));
            let part = |shift: u32| four.iter().map(|&(argb, much)| (argb >> shift & 0xFF) as f32 * much).sum::<f32>() * seen;
            let premul = [24, 16, 8, 0].into_iter().fold(0, |all, shift| all | ((part(shift) + 0.5) as u32) << shift);
            canvas.blend_pixel(x, y, premul);
        }
    }
}

/// Something laid down: where its middle comes to be, how large it is, how far it is turned, and
/// how round its corners are.
struct Laid {
    plate: Plate,
    middle: (f32, f32),
    size: (f32, f32),
    turned: f32,
    round: f32,
}

/// A film, a picture and a booklet over both.
const SHEETS: [Laid; 3] = [
    Laid { plate: Plate::Film, middle: (98.0, 95.0), size: (160.0, 100.0), turned: -9.0, round: 7.0 },
    Laid { plate: Plate::Photo, middle: (222.0, 100.0), size: (160.0, 120.0), turned: 9.0, round: 4.0 },
    Laid { plate: Plate::Booklet, middle: (153.0, 90.0), size: (121.0, 161.0), turned: 0.0, round: 4.5 },
];

/// They are spread as a hand of cards.
fn files(canvas: &mut Canvas<'_>, set: &Set<'_>, at: f32) {
    let fan = spring(along(at, 0.3, 0.8));
    let low = 40.0 * (1.0 - ease(along(at, 0.05, 0.4)));
    for Laid { plate, middle: (x, y), size, turned, round } in SHEETS {
        let rect = set.rect((mix(153.0, x, fan) - size.0 * 0.5, y + low - size.1 * 0.5), size);
        let Some(picture) = set.plate(plate, rect) else {
            continue;
        };
        let (sin, cos) = (turned * fan).to_radians().sin_cos();
        let half = (rect.width * 0.5, rect.height * 0.5);
        Sheet { middle: (rect.x + half.0, rect.y + half.1), sin, cos, half, round: round * set.k, s: set.k }.draw(canvas, &picture);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_news_are_of_this_version_or_of_one_before_it() {
        let own = include_str!("../../../sonari-bin/Cargo.toml");
        let own = own.lines().find_map(|line| line.strip_prefix("version = \"")?.strip_suffix('"')).and_then(Version::parse);
        assert!(own.is_some_and(|own| OF <= own), "{OF} {own:?}");
    }

    #[test]
    fn what_moves_ends_where_it_stays() {
        assert_eq!((ease(0.0), ease(1.0), spring(1.0)), (0.0, 1.0, 1.0));
        assert!(spring(0.0).abs() < 1e-6 && (0..=100).all(|n| spring(n as f32 / 100.0) < 1.12), "a little past its place, no more");
        for lang in Language::ALL {
            let (from, into) = pair(lang);
            assert!(from != into && into == lang);
        }
    }

    /// Each picture is the same from [`STILL`] on, and draws nothing out of its stage.
    #[test]
    fn a_picture_is_still_in_the_end_and_keeps_to_its_stage() {
        let mut text = TextEngine::from_system_fonts(&shell_ports::FontSourcePort::load_ui_fonts(&crate::finder_fonts::Win32FontSource));
        let (plates, palette) = (Plates::open(), ThemeTokens::dark());
        let (w, h, stage) = (420usize, 220usize, RectF::new(30.0, 20.0, 350.0, 170.0));
        for art in Art::ALL {
            let mut of = |at: f32| {
                let mut pixels = vec![0u32; w * h];
                let mut pens = Pens { text: &mut text, palette: &palette, glass: GlassProfile::default(), lang: Language::PtBr, plates: Some(&plates) };
                draw(&mut Canvas::new(&mut pixels, w, h), &mut pens, art, stage, at);
                pixels
            };
            let still = of(STILL);
            assert!(still == of(STILL + 5.0), "{art:?} goes on");
            assert!(still != of(0.0), "{art:?} does not move");
            let out = still.iter().enumerate().find(|&(n, &p)| p != 0 && !stage.contains((n % w) as f32 + 0.5, (n / w) as f32 + 0.5));
            assert!(out.is_none(), "{art:?} {out:?}");
        }
    }

    /// Every picture can be read, and is as large as what it is drawn for: twice, at most.
    #[test]
    fn the_pictures_are_read_and_have_two_pixels_to_a_dip() {
        let plates = Plates::open();
        assert!(plates.at(Plate::Window, (1, 1)).is_some());
        let here = plates.here.get().expect("they came");
        let new = [Art::Darker.size(), (NIGHT.2, NIGHT.3), Art::Weight.size(), (CARD.2, CARD.3), Art::Tabs.size(), Art::Tabs.size()];
        let sizes = [Art::Translation.size(), Art::Extensions.size(), (PALETTE.2, PALETTE.3), Art::Inspector.size(), MARKED, (TREE.2, TREE.3), Art::Letters.size(), Art::Letters.size(), Art::Files.size()];
        let sheets = SHEETS.map(|one| one.size);
        for ((plate, picture), (w, h)) in Plate::ALL.into_iter().zip(here).zip(new.into_iter().chain(sizes).chain(sheets)) {
            let picture = picture.as_ref().unwrap_or_else(|| panic!("{plate:?} is not read"));
            assert!((picture.width as f32 - w * 2.0).abs() <= 17.0 && (picture.height as f32 - h * 2.0).abs() <= 17.0, "{plate:?} {} {}", picture.width, picture.height);
            assert!((picture.width as f32 / picture.height as f32 - w / h).abs() < 0.02, "{plate:?} is not drawn as it is");
        }
    }

    /// At its own size a picture is not touched, and at another it is made once.
    #[test]
    fn a_picture_is_made_once_at_each_size() {
        let plates = Plates::open();
        let own = plates.at(Plate::Wall, (612, 352)).expect("the wall");
        assert!(Rc::ptr_eq(&own, &plates.at(Plate::Wall, (612, 352)).expect("the wall")) && plates.sized.borrow().is_empty());
        let half = plates.at(Plate::Wall, (306, 176)).expect("the wall");
        assert!(Rc::ptr_eq(&half, &plates.at(Plate::Wall, (306, 176)).expect("the wall")));
        plates.at(Plate::Wall, (459, 264));
        assert_eq!(plates.sized.borrow().len(), 1);
        assert!(Plates::default().at(Plate::Wall, (1, 1)).is_none(), "none came");
    }
}
