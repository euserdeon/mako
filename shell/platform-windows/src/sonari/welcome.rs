//! The welcome screen's pages, in the manner of a Mac's setup: what each one has, where its
//! parts are, how it is drawn and how the keyboard goes through it. What the parts do is in
//! `welcome_ui.rs`.

use std::cell::RefCell;

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::{RectF, inflate};
use mako_ui::icons::SymbolAtlas;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::ThemeTokens;
use mako_ui::widgets::button::{ButtonLook, ButtonVariant, draw_button};
use mako_ui::widgets::scrollbar::draw_overlay_scrollbar;
use mako_ui::widgets::switch::{SwitchLook, SwitchMotion, TRACK_HEIGHT, TRACK_WIDTH, draw_switch};
use shell_core::i18n::fill;
use shell_core::sonari::settings::{SearchEngine, TabLayout};
use shell_core::sonari::translate::megabytes;
use shell_core::{GlassProfile, IconBitmap, Language, SonariStrings};
use shell_ui::WebIcon;

use super::soft_edges::SoftEdges;
use super::dialog::wrap;
use super::import::Browser;
use super::menu_marks::{self, Weight};
use super::news::{self, Art, Played};
use super::prefs::Key;

/// The panel, its foot and what it keeps from the window's edge, in DIPs.
const WIDTH: f32 = 680.0;
const HEIGHT: f32 = 632.0;
const MARGIN: f32 = 12.0;
const FOOT: f32 = 68.0;
pub(super) const RADIUS: f32 = 26.0;
/// Below this height the picture over the title gives way.
const LOW: f32 = 500.0;
const PICTURE: f32 = 56.0;
const TITLE: f32 = 24.0;
const TEXT: f32 = 13.0;
const SMALL: f32 = 12.0;
/// What a scene of the news is called.
const SCENE: f32 = 15.0;
/// What a language's tile says under its name.
const TINY: f32 = 11.0;
/// What says more than there is room for gives way this far before it is cut.
const LEAST: f32 = 10.0;
const BUTTON_H: f32 = 32.0;
const CARD_RADIUS: f32 = 12.0;
const SCENE_RADIUS: f32 = 16.0;
/// How far the keyboard's focus ring keeps from the panel's edge.
const EDGE: f32 = 6.0;

/// The layouts shown, in their order.
pub(super) const LAYOUTS: [TabLayout; 3] = [TabLayout::Separate, TabLayout::Compact, TabLayout::Drops];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Step {
    #[default]
    Language,
    Look,
    Import,
    Basics,
    /// The languages pages are translated from, to bring to this computer.
    Tongues,
    Done,
    /// What is new in this version, for who knows Sonari already.
    News,
}

/// The pages gone through, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Path(&'static [Step]);

impl Path {
    pub(super) const WHOLE: Self = Self(&Step::ALL);
    pub(super) const TONGUES: Self = Self(&[Step::Tongues]);
    pub(super) const NEWS: Self = Self(&[Step::News]);
    pub(super) const NEWS_AND_TONGUES: Self = Self(&[Step::News, Step::Tongues]);

    pub(super) fn first(self) -> Step {
        self.0[0]
    }

    pub(super) fn has(self, step: Step) -> bool {
        self.0.contains(&step)
    }

    /// Whether it is a page or two for who knows Sonari already.
    pub(super) fn is_short(self) -> bool {
        self != Self::WHOLE
    }

    pub(super) fn index(self, step: Step) -> usize {
        self.0.iter().position(|&one| one == step).unwrap_or(0)
    }

    pub(super) fn next(self, step: Step) -> Option<Step> {
        self.0.get(self.index(step) + 1).copied()
    }

    pub(super) fn back(self, step: Step) -> Option<Step> {
        self.index(step).checked_sub(1).map(|n| self.0[n])
    }
}

impl Step {
    pub(super) const ALL: [Self; 6] = [Self::Language, Self::Look, Self::Import, Self::Basics, Self::Tongues, Self::Done];

    fn title(self, t: &SonariStrings) -> &'static str {
        match self {
            Self::Language => t.welcome_title,
            Self::Look => t.welcome_look,
            Self::Import => t.welcome_import,
            Self::Basics => t.welcome_basics,
            Self::Tongues => t.tr_welcome,
            Self::Done => t.welcome_done,
            Self::News => t.news_title,
        }
    }

    fn detail(self, t: &SonariStrings) -> String {
        let said = match self {
            Self::News => return fill(t.news_version, &[&news::OF]),
            Self::Language => t.welcome_detail,
            Self::Look => t.welcome_look_detail,
            Self::Import => t.welcome_import_detail,
            Self::Basics => t.welcome_basics_detail,
            Self::Tongues => t.tr_welcome_detail,
            Self::Done => t.welcome_done_detail,
        };
        said.to_string()
    }

    /// The symbol over the title; the first page and the news have Sonari's own icon there, and the
    /// languages the sign of the translation.
    fn symbol(self) -> char {
        match self {
            Self::Language | Self::Tongues | Self::News => cup::GLOBE,
            Self::Look => cup::CIRCLE_LEFTHALF_FILL,
            Self::Import => cup::ARROW_DOWN_CIRCLE,
            Self::Basics => cup::SLIDER_HORIZONTAL_3,
            Self::Done => cup::CHECKMARK,
        }
    }
}

/// Something that answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    Language(usize),
    Theme(usize),
    Layout(usize),
    Import(usize),
    ImportFile,
    ImportPasswords,
    Engine(usize),
    Switch(Key),
    DownloadFolder,
    DefaultBrowser,
    /// A language, by its place among those of the page.
    Tongue(usize),
    Back,
    Later,
    /// All the changes, on the web.
    Changes,
    Next,
}

impl Part {
    /// The set of choices it is one of, of which one is taken: the arrows go through it.
    fn group(self) -> Option<fn(usize) -> Self> {
        match self {
            Self::Language(_) => Some(Self::Language),
            Self::Theme(_) => Some(Self::Theme),
            Self::Layout(_) => Some(Self::Layout),
            Self::Engine(_) => Some(Self::Engine),
            _ => None,
        }
    }

    /// Whether Return presses it: the choices and switches leave it to the way on.
    pub(super) fn is_button(self) -> bool {
        self.group().is_none() && !matches!(self, Self::Switch(_) | Self::Tongue(_))
    }

    fn in_foot(self) -> bool {
        matches!(self, Self::Back | Self::Later | Self::Changes | Self::Next)
    }
}

/// How far a browser's data is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Bringing {
    Offered,
    /// Another one is being brought over: one at a time.
    Waiting,
    Busy,
    Brought,
}

/// How a language is, from what is on this computer and what was chosen here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Getting {
    Offered,
    /// Chosen, to be brought with the others.
    Wanted,
    Waiting,
    Coming(f32),
    Failed,
    Ready,
}

/// A language to translate from, and how much of it there is still to download.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Tongue {
    pub code: &'static str,
    pub name: String,
    pub bytes: u64,
    pub state: Getting,
}

impl Tongue {
    /// What its tile says under its name.
    fn said(&self, t: &SonariStrings) -> String {
        let mb = |bytes: u64| fill(t.tr_megabytes, &[&megabytes(bytes)]);
        match self.state {
            Getting::Offered | Getting::Wanted => mb(self.bytes),
            Getting::Waiting => t.tr_waiting.to_string(),
            Getting::Coming(here) => fill(t.download_progress_open, &[&mb((self.bytes as f64 * f64::from(here)) as u64), &mb(self.bytes)]),
            Getting::Failed => t.tr_did_not.to_string(),
            Getting::Ready => t.tr_here.to_string(),
        }
    }
}

/// What the foot shows.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Foot {
    step: Step,
    parts: [Option<Part>; 3],
    /// The words of the way on, whether it can be left for later, and how the downloads go.
    on: String,
    later: bool,
    news: String,
}

/// Everything a page shows: drawn again only when any of it changes.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Page {
    pub step: Step,
    pub languages: Vec<&'static str>,
    pub language: usize,
    pub theme: usize,
    pub layout: usize,
    pub browsers: Vec<(Browser, &'static str, Bringing)>,
    pub file: Bringing,
    pub passwords: Bringing,
    /// How the last import went.
    pub status: String,
    /// The engine searched with, of Sonari's own; one of theirs is none of them.
    pub engine: Option<usize>,
    pub color_in_tab_bar: bool,
    pub block_trackers: bool,
    pub save_passwords: bool,
    pub tabs_come_back: bool,
    /// The window has Windows' buttons.
    pub windows_buttons: bool,
    /// Where downloads go, as it is called, and whether each is asked about.
    pub download_folder: String,
    pub downloads_ask: bool,
    /// The languages to translate from: first the `popular` ones, then the others by name.
    pub tongues: Vec<Tongue>,
    pub popular: usize,
    /// How much the languages chosen here take to download, together.
    pub picked: u64,
    /// The pages it is one of.
    pub path: Path,
    /// Something was asked for there, and how that goes.
    pub asked: bool,
    pub news: String,
    /// How many of the browsers' icons are here.
    pub icons: usize,
    pub hover: Option<Part>,
    pub pressed: Option<Part>,
    pub focus: Option<Part>,
    pub scroll: f32,
    pub motion: Option<SwitchMotion<Key>>,
    /// How long the pictures of the news have been on their way.
    pub played: Played,
}

impl Page {
    pub(super) fn switch(&self, key: Key) -> Option<bool> {
        match key {
            Key::ColorInTabBar => Some(self.color_in_tab_bar),
            Key::BlockTrackers => Some(self.block_trackers),
            Key::SavePasswords => Some(self.save_passwords),
            Key::TabsComeBack => Some(self.tabs_come_back),
            Key::WindowButtons => Some(self.windows_buttons),
            Key::DownloadPlace => Some(self.downloads_ask),
            _ => None,
        }
    }

    /// The pages after this one and before it.
    pub(super) fn next(&self) -> Option<Step> {
        self.path.next(self.step)
    }

    pub(super) fn back(&self) -> Option<Step> {
        self.path.back(self.step)
    }

    /// Whether there is a button that leaves it all for later: once something is on its way there is
    /// nothing left to.
    fn has_later(&self) -> bool {
        match self.step {
            Step::News => false,
            _ if self.path.is_short() => !self.asked,
            _ => self.next().is_some(),
        }
    }

    /// What the way on says.
    fn way_on(&self, t: &SonariStrings) -> String {
        match (self.picked, self.path.is_short(), self.next()) {
            (1.., ..) if self.step == Step::Tongues => fill(t.tr_welcome_get, &[&megabytes(self.picked)]),
            (_, true, None) if self.asked => t.find_done.to_string(),
            (_, false, None) => t.welcome_start.to_string(),
            _ => t.welcome_continue.to_string(),
        }
    }

    /// The folder downloads go to, as its button says it: a long name does not push the words away.
    fn folder(&self) -> String {
        const MOST: usize = 24;
        match self.download_folder.char_indices().nth(MOST) {
            Some((end, _)) => format!("{}…", self.download_folder[..end].trim_end()),
            None => self.download_folder.clone(),
        }
    }

    /// Whether `other` has everything where this one has it: only what is over it, held or
    /// scrolled to is another.
    pub(super) fn laid_as(&self, other: &Self) -> bool {
        let still = |page: &Self| Self { hover: None, pressed: None, focus: None, scroll: 0.0, motion: None, played: Played::default(), ..page.clone() };
        still(self) == still(other)
    }

    /// The page without what is only its foot's.
    pub(super) fn above(&self) -> Self {
        let own = |part: Option<Part>| part.filter(|part| !part.in_foot());
        let page = Self { hover: own(self.hover), pressed: own(self.pressed), focus: own(self.focus), ..self.clone() };
        Self { picked: 0, asked: false, news: String::new(), ..page }
    }

    /// What its foot shows.
    pub(super) fn below(&self, t: &SonariStrings) -> Foot {
        Foot {
            step: self.step,
            parts: [self.hover, self.pressed, self.focus].map(|part| part.filter(|part| part.in_foot())),
            on: self.way_on(t),
            later: self.has_later(),
            news: self.news.clone(),
        }
    }

    /// The parts of the page itself, in order.
    fn parts(&self) -> Vec<Part> {
        match self.step {
            Step::Language => (0..self.languages.len()).map(Part::Language).collect(),
            Step::Look => {
                let mut parts: Vec<Part> = (0..3).map(Part::Theme).collect();
                parts.extend((0..3).map(Part::Layout));
                parts.extend([Part::Switch(Key::WindowButtons), Part::Switch(Key::ColorInTabBar)]);
                parts
            }
            Step::Import => {
                let offered = self.browsers.iter().enumerate().filter(|(_, b)| b.2 == Bringing::Offered);
                let mut parts: Vec<Part> = offered.map(|(n, _)| Part::Import(n)).collect();
                parts.extend((self.file == Bringing::Offered).then_some(Part::ImportFile));
                parts.extend((self.passwords == Bringing::Offered).then_some(Part::ImportPasswords));
                parts
            }
            Step::Basics => {
                let mut parts: Vec<Part> = (0..SearchEngine::ALL.len()).map(Part::Engine).collect();
                parts.extend([Part::Switch(Key::BlockTrackers), Part::Switch(Key::SavePasswords), Part::Switch(Key::TabsComeBack)]);
                parts.extend([Part::DownloadFolder, Part::Switch(Key::DownloadPlace), Part::DefaultBrowser]);
                parts
            }
            Step::Tongues => (0..self.tongues.len()).map(Part::Tongue).collect(),
            Step::Done | Step::News => Vec::new(),
        }
    }

    fn foot_parts(&self) -> Vec<Part> {
        let mut parts = Vec::new();
        parts.extend(self.back().map(|_| Part::Back));
        parts.extend((self.step == Step::News).then_some(Part::Changes));
        parts.extend(self.has_later().then_some(Part::Later));
        parts.push(Part::Next);
        parts
    }

    /// Whether `part` is what is chosen of its group.
    fn chosen(&self, part: Part) -> bool {
        match part {
            Part::Language(n) => n == self.language,
            Part::Theme(n) => n == self.theme,
            Part::Layout(n) => n == self.layout,
            Part::Engine(n) => Some(n) == self.engine,
            _ => false,
        }
    }

    /// Where Tab stops: a group once, at what is chosen in it, as a Mac's radio buttons, and the
    /// languages once too, at the one it was on.
    fn stops(&self) -> Vec<Part> {
        let parts = self.parts();
        let tongue = self.focus.filter(|part| matches!(part, Part::Tongue(_))).unwrap_or(Part::Tongue(0));
        let same = |a: Part, b: Part| std::mem::discriminant(&a) == std::mem::discriminant(&b);
        let mut stops: Vec<Part> = parts
            .iter()
            .copied()
            .filter(|&part| match part.group() {
                None => !matches!(part, Part::Tongue(_)) || part == tongue,
                Some(of) => self.chosen(part) || (part == of(0) && !parts.iter().any(|&p| same(p, part) && self.chosen(p))),
            })
            .collect();
        stops.extend(self.foot_parts());
        stops
    }

    /// The part the focus goes to after `from` (before it, `back`).
    pub(super) fn cycle(&self, from: Option<Part>, back: bool) -> Option<Part> {
        let stops = self.stops();
        let count = stops.len();
        let at = from.and_then(|part| stops.iter().position(|&stop| stop == part));
        let to = match (at, back) {
            (Some(at), false) => (at + 1) % count,
            (Some(at), true) => (at + count - 1) % count,
            (None, false) => 0,
            (None, true) => count - 1,
        };
        stops.get(to).copied()
    }

    /// What an arrow takes, with the focus on `from`: the next of its group (the one before,
    /// `back`). With no focus, of the page's first group.
    pub(super) fn arrow(&self, from: Option<Part>, back: bool) -> Option<Part> {
        let parts = self.parts();
        let from = from.or_else(|| self.stops().into_iter().next().filter(|part| part.group().is_some()))?;
        let of = from.group()?;
        let count = parts.iter().filter(|p| std::mem::discriminant(*p) == std::mem::discriminant(&from)).count();
        let at = (0..count).find(|&n| of(n) == from)?;
        // Nothing of it chosen yet: the first arrow takes the one it is on.
        if !self.chosen(from) {
            return Some(from);
        }
        let to = if back { at.checked_sub(1)? } else { at + 1 };
        (to < count).then(|| of(to))
    }
}

/// The panel in a window of `w` by `h` pixels.
pub(super) fn panel(w: f32, h: f32, s: f32) -> RectF {
    let margin = (MARGIN * s).round() * 2.0;
    let width = (WIDTH * s).round().min(w - margin).max(240.0 * s);
    let height = (HEIGHT * s).round().min(h - margin).max(200.0 * s);
    RectF::new(((w - width) * 0.5).round(), ((h - height) * 0.5).round().max(0.0), width, height)
}

/// Words at a place, over as many lines as there are.
#[derive(Clone, Debug, Default, PartialEq)]
struct Words {
    lines: Vec<String>,
    rect: RectF,
    line_h: f32,
}

impl Words {
    fn line(&self, n: usize) -> RectF {
        RectF::new(self.rect.x, self.rect.y + self.line_h * n as f32, self.rect.width, self.line_h)
    }
}

/// A line of a card: what it says and what it has at its end.
#[derive(Clone, Debug, PartialEq)]
struct Row {
    part: Option<Part>,
    rect: RectF,
    label: Words,
    control: RectF,
}

/// Something new: its picture, and what is said of it.
#[derive(Clone, Debug, PartialEq)]
struct Scene {
    art: Art,
    rect: RectF,
    stage: RectF,
    head: Words,
    text: Words,
}

/// Where a page's parts are, in the panel's pixels and not scrolled.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Geom {
    pub width: f32,
    pub height: f32,
    /// Where the page ends and the foot begins.
    pub foot: f32,
    picture: Option<RectF>,
    title: Words,
    detail: Words,
    /// What scrolls, and how tall it is in all.
    pub view: RectF,
    content: f32,
    cards: Vec<RectF>,
    heads: Vec<Words>,
    rows: Vec<Row>,
    /// Pictures of a choice with its name under them, and names in a box.
    tiles: Vec<(Part, RectF, Words)>,
    note: Words,
    scenes: Vec<Scene>,
    back: Option<RectF>,
    later: Option<RectF>,
    changes: Option<RectF>,
    next: RectF,
    dots: RectF,
    /// Where it is told how the downloads go.
    news: RectF,
}

impl Geom {
    pub(super) fn most_scroll(&self) -> f32 {
        (self.content - self.view.height).max(0.0)
    }

    /// The same with all that scrolls in view, for it to be drawn once and only moved from there.
    pub(super) fn unrolled(&self) -> Self {
        let mut all = self.clone();
        all.view.height = self.content;
        all.foot = all.view.bottom();
        all
    }

    /// Moves what scrolls down by `by`.
    fn lower(&mut self, by: f32) {
        let rects = self.cards.iter_mut();
        let rects = rects.chain(self.heads.iter_mut().map(|words| &mut words.rect));
        let rects = rects.chain(self.rows.iter_mut().flat_map(|row| [&mut row.rect, &mut row.label.rect, &mut row.control]));
        let rects = rects.chain(self.tiles.iter_mut().flat_map(|(_, tile, name)| [tile, &mut name.rect]));
        let rects = rects.chain(self.scenes.iter_mut().flat_map(|scene| [&mut scene.rect, &mut scene.stage, &mut scene.head.rect, &mut scene.text.rect]));
        for rect in rects.chain([&mut self.note.rect]) {
            rect.y += by;
        }
    }

    /// The part of `page` under `(x, y)` of the panel.
    pub(super) fn part_at(&self, page: &Page, x: f32, y: f32) -> Option<Part> {
        let foot = [(self.back, Part::Back), (self.later, Part::Later), (self.changes, Part::Changes), (Some(self.next), Part::Next)];
        if let Some((_, part)) = foot.into_iter().find(|(rect, _)| rect.is_some_and(|r| r.contains(x, y))) {
            return Some(part);
        }
        if !self.view.contains(x, y) {
            return None;
        }
        let parts = page.parts();
        parts.into_iter().find(|&part| self.target(part).is_some_and(|r| r.contains(x, y + page.scroll)))
    }

    /// Where `part` takes the pointer.
    pub(super) fn target(&self, part: Part) -> Option<RectF> {
        let tile = self.tiles.iter().find(|(p, ..)| *p == part).map(|(_, rect, name)| match part {
            Part::Engine(_) | Part::Tongue(_) => *rect,
            _ => RectF::new(rect.x, rect.y, rect.width, name.rect.bottom() - rect.y),
        });
        tile.or_else(|| {
            let row = self.rows.iter().find(|row| row.part == Some(part))?;
            Some(match part {
                Part::Language(_) => row.rect,
                _ => row.control,
            })
        })
        .or(match part {
            Part::Back => self.back,
            Part::Later => self.later,
            Part::Changes => self.changes,
            Part::Next => Some(self.next),
            _ => None,
        })
    }

    /// The language an arrow goes to from language `n`: the one beside it, or the nearest in the row
    /// over it or under it.
    pub(super) fn beside(&self, n: usize, (right, down): (i32, i32)) -> Option<Part> {
        let all: Vec<RectF> = self.tiles.iter().filter(|(part, ..)| matches!(part, Part::Tongue(_))).map(|(_, rect, _)| *rect).collect();
        let from = all.get(n)?;
        if down == 0 {
            return n.checked_add_signed(right as isize).filter(|to| *to < all.len()).map(Part::Tongue);
        }
        let away = |rect: &RectF| (rect.y - from.y) * down as f32;
        let row = all.iter().map(away).filter(|by| *by > 0.0).min_by(f32::total_cmp)?;
        let mut there = all.iter().enumerate().filter(|(_, rect)| away(rect) == row);
        let first = there.next()?;
        let aside = |rect: &RectF| (rect.x - from.x).abs();
        Some(Part::Tongue(there.fold(first, |best, one| if aside(one.1) < aside(best.1) { one } else { best }).0))
    }

    /// The scroll nearest `scroll` that shows `part` whole.
    pub(super) fn reveal(&self, part: Part, scroll: f32, s: f32) -> f32 {
        let Some(rect) = self.target(part).filter(|_| !part.in_foot()) else {
            return scroll;
        };
        let room = 8.0 * s;
        let least = rect.bottom() + room - self.view.bottom();
        let most = rect.y - room - self.view.y;
        scroll.max(least).min(most).clamp(0.0, self.most_scroll())
    }
}

/// A line of a card before it has a place: its control's size is in pixels, the rest in DIPs.
struct RowPlan<'a> {
    part: Option<Part>,
    label: &'a str,
    /// What stands before the words.
    lead: f32,
    height: f32,
    control: (f32, f32),
}

/// Places words, by their size.
struct Pen<'a> {
    text: &'a mut TextEngine,
    s: f32,
}

impl Pen<'_> {
    fn px(&self, dip: f32) -> f32 {
        (dip * self.s).round()
    }

    fn width(&mut self, said: &str, face: FontFace, size: f32) -> f32 {
        let size = self.px(size);
        self.text.measure_width(said, face, size).ceil()
    }

    /// `said` from `(x, y)` in lines of `width`, no more than `most`.
    fn words(&mut self, said: &str, face: FontFace, size: f32, (x, y, width): (f32, f32, f32), most: usize) -> Words {
        let size = self.px(size);
        let line_h = (size * 1.38).round();
        let text = &mut *self.text;
        let lines = wrap(said, width, most, &mut |part| text.measure_width(part, face, size));
        let rect = RectF::new(x, y, width, line_h * lines.len() as f32);
        Words { lines, rect, line_h }
    }

    /// How large a button that says `caption` is.
    fn button(&mut self, caption: &str, height: f32) -> (f32, f32) {
        let words = self.width(caption, FontFace::Semibold, TEXT);
        ((words + self.px(30.0)).max(self.px(76.0)), self.px(height))
    }

    /// Adds a card of `rows` at `y`, as tall as its words need, and returns where it ends.
    fn card(&mut self, geom: &mut Geom, y: f32, (x, w): (f32, f32), rows: &[RowPlan<'_>]) -> f32 {
        let pad = self.px(14.0);
        let mut at = y;
        for row in rows {
            let lead = self.px(row.lead);
            let (end, tall) = row.control;
            let room = if end > 0.0 { end + self.px(12.0) } else { 0.0 };
            let mut label = self.words(row.label, FontFace::Regular, TEXT, (x + pad + lead, at, w - pad * 2.0 - lead - room), 3);
            let h = self.px(row.height).max(label.rect.height + self.px(14.0));
            label.rect.y = (at + (h - label.rect.height) * 0.5).round();
            let control = RectF::new(x + w - pad - end, (at + (h - tall) * 0.5).round(), end, tall);
            geom.rows.push(Row { part: row.part, rect: RectF::new(x, at, w, h), label, control });
            at += h;
        }
        geom.cards.push(RectF::new(x, y, w, at - y));
        at
    }
}

/// Lays `page` out in a panel of `width` by `height` pixels.
pub(super) fn geometry(text: &mut TextEngine, page: &Page, t: &SonariStrings, width: f32, height: f32, s: f32) -> Geom {
    let mut pen = Pen { text, s };
    let low = height < LOW * s;
    let foot = height - pen.px(if low { 58.0 } else { FOOT });
    let mut geom = Geom { width, height, foot, ..Geom::default() };

    // The head: a picture, the title and what the page is about.
    let side = pen.px(28.0);
    let across = width - side * 2.0;
    let mut y = pen.px(if low { 20.0 } else { 34.0 });
    if !low {
        let picture = pen.px(PICTURE);
        geom.picture = Some(RectF::new(((width - picture) * 0.5).round(), y, picture, picture));
        y += picture + pen.px(12.0);
    }
    geom.title = pen.words(page.step.title(t), FontFace::Semibold, title_size(low), (side, y, across), 2);
    y = geom.title.rect.bottom() + pen.px(4.0);
    geom.detail = pen.words(&page.step.detail(t), FontFace::Regular, TEXT, (side, y, across), 3);
    y = geom.detail.rect.bottom() + pen.px(if low { 8.0 } else { 14.0 });
    geom.view = RectF::new(0.0, y, width, (foot - y).max(1.0));

    let end = content(&mut pen, &mut geom, page, t, y + 6.0 * s, side);
    geom.content = end + pen.px(8.0) - y;
    // Less than there is room for stands a little above the middle of it.
    let spare = (geom.view.height - geom.content).max(0.0);
    geom.lower((spare * 0.4).round());
    footer(&mut pen, &mut geom, page, t);
    geom
}

fn title_size(low: bool) -> f32 {
    if low { 20.0 } else { TITLE }
}

/// Places what the page has under its head, from `y` on, and returns where it ends.
fn content(pen: &mut Pen<'_>, geom: &mut Geom, page: &Page, t: &SonariStrings, y: f32, side: f32) -> f32 {
    let width = geom.width;
    let mut y = y.round();
    let column = |w: f32| {
        let w = w.min(width - side * 2.0);
        (((width - w) * 0.5).round(), w)
    };
    match page.step {
        Step::Language => {
            let check = pen.px(18.0);
            let row = |(n, name): (usize, &&'static str)| RowPlan {
                part: Some(Part::Language(n)),
                label: name,
                lead: 0.0,
                height: 36.0,
                control: (check, check),
            };
            let rows: Vec<RowPlan<'_>> = page.languages.iter().enumerate().map(row).collect();
            let place = column(pen.px(360.0));
            pen.card(geom, y, place, &rows)
        }
        Step::Look => {
            let (x, w) = column(pen.px(500.0));
            let gap = pen.px(22.0);
            let tile_w = ((w - gap * 2.0) / 3.0).floor();
            let tile_h = (tile_w * 0.5).round();
            let themes = [t.theme_device, t.theme_light, t.theme_dark];
            let layouts = [t.layout_separate, t.layout_compact, t.layout_drops];
            let groups = [(t.theme_mode, themes, Part::Theme as fn(usize) -> Part), (t.tab_layout, layouts, Part::Layout)];
            for (head, names, of) in groups {
                let said = pen.words(head, FontFace::Semibold, SMALL, (x, y, w), 1);
                y = said.rect.bottom() + pen.px(8.0);
                geom.heads.push(said);
                let mut bottom = y;
                for (n, name) in names.into_iter().enumerate() {
                    let tile = RectF::new(x + (tile_w + gap) * n as f32, y, tile_w, tile_h);
                    let name = pen.words(name, FontFace::Regular, SMALL, (tile.x, tile.bottom() + pen.px(7.0), tile_w), 1);
                    bottom = name.rect.bottom();
                    geom.tiles.push((of(n), tile, name));
                }
                y = bottom + pen.px(10.0);
            }
            let track = (pen.px(TRACK_WIDTH), pen.px(TRACK_HEIGHT));
            let row = |key, label| RowPlan { part: Some(Part::Switch(key)), label, lead: 0.0, height: 40.0, control: track };
            pen.card(geom, y, (x, w), &[row(Key::WindowButtons, t.caption_windows), row(Key::ColorInTabBar, t.color_in_tab_bar)])
        }
        Step::Import => {
            let place = column(pen.px(480.0));
            let mut size = |state: Bringing, action: &str| match said(state, t) {
                None => pen.button(action, 26.0),
                Some(words) => {
                    let check = if state == Bringing::Brought { pen.px(20.0) } else { 0.0 };
                    (pen.width(words, FontFace::Regular, TEXT) + check, pen.px(20.0))
                }
            };
            let mut rows = Vec::new();
            for (n, (_, name, state)) in page.browsers.iter().enumerate() {
                let control = size(*state, t.import_action);
                rows.push(RowPlan { part: Some(Part::Import(n)), label: name, lead: 36.0, height: 46.0, control });
            }
            if rows.is_empty() {
                rows.push(RowPlan { part: None, label: t.import_none, lead: 0.0, height: 46.0, control: (0.0, 0.0) });
            }
            for (part, label, state) in [(Part::ImportFile, t.import_file, page.file), (Part::ImportPasswords, t.import_passwords, page.passwords)] {
                let control = size(state, t.import_choose);
                rows.push(RowPlan { part: Some(part), label, lead: 36.0, height: 46.0, control });
            }
            y = pen.card(geom, y, place, &rows) + pen.px(10.0);
            let note = if page.status.is_empty() { t.import_passwords_how } else { &page.status };
            let inset = pen.px(14.0);
            geom.note = pen.words(note, FontFace::Regular, SMALL, (place.0 + inset, y, place.1 - inset * 2.0), 3);
            // Room for what it says once something came over, so that nothing moves then.
            y + geom.note.rect.height.max(geom.note.line_h * 2.0)
        }
        Step::Basics => {
            let (x, w) = column(pen.px(520.0));
            let said = pen.words(t.search_engine, FontFace::Semibold, SMALL, (x, y, w), 1);
            y = said.rect.bottom() + pen.px(8.0);
            geom.heads.push(said);
            let gap = pen.px(8.0);
            let count = SearchEngine::ALL.len() as f32;
            let (tile_w, tile_h) = (((w - gap * (count - 1.0)) / count).floor(), pen.px(42.0));
            for (n, engine) in SearchEngine::ALL.into_iter().enumerate() {
                let tile = RectF::new(x + (tile_w + gap) * n as f32, y, tile_w, tile_h);
                let mut name = pen.words(engine.name(), FontFace::Semibold, SMALL, (tile.x, y, tile_w), 1);
                name.rect.y = (tile.center_y() - name.rect.height * 0.5).round();
                geom.tiles.push((Part::Engine(n), tile, name));
            }
            y += tile_h + pen.px(18.0);
            let track = (pen.px(TRACK_WIDTH), pen.px(TRACK_HEIGHT));
            let set = pen.button(t.make_default, 28.0);
            let folder = pen.button(&page.folder(), 28.0);
            let row = |part, label, control| RowPlan { part: Some(part), label, lead: 0.0, height: 42.0, control };
            let rows = [
                row(Part::Switch(Key::BlockTrackers), t.prevent_tracking, track),
                row(Part::Switch(Key::SavePasswords), t.welcome_passwords, track),
                row(Part::Switch(Key::TabsComeBack), t.tabs_come_back, track),
                row(Part::DownloadFolder, t.page_downloads, folder),
                row(Part::Switch(Key::DownloadPlace), t.download_each, track),
                row(Part::DefaultBrowser, t.default_browser, set),
            ];
            pen.card(geom, y, (x, w), &rows)
        }
        Step::Tongues => {
            let (x, w) = column(pen.px(TONGUES_W));
            let (gap, tile_h) = (pen.px(8.0), pen.px(46.0));
            let across = ((w + gap) / (pen.px(188.0) + gap)).floor().clamp(1.0, 3.0);
            let tile_w = ((w - gap * (across - 1.0)) / across).floor();
            let (popular, rest) = page.tongues.split_at(page.popular.min(page.tongues.len()));
            for (head, first, some) in [(t.tr_popular, 0, popular), (t.tr_more, popular.len(), rest)] {
                if some.is_empty() {
                    continue;
                }
                let said = pen.words(head, FontFace::Semibold, SMALL, (x, y, w), 1);
                y = said.rect.bottom() + pen.px(8.0);
                geom.heads.push(said);
                for (n, tongue) in some.iter().enumerate() {
                    let (row, at) = (n / across as usize, n % across as usize);
                    let tile = RectF::new(x + (tile_w + gap) * at as f32, y + (tile_h + gap) * row as f32, tile_w, tile_h);
                    let room = tile_w - pen.px(TONGUE_PAD + TONGUE_END);
                    let size = tongue_size(pen.text, &tongue.name, room, pen.s);
                    let mut name = pen.words(&tongue.name, FontFace::Regular, size, (tile.x + pen.px(TONGUE_PAD), tile.y + pen.px(6.0), room), 1);
                    // The line is as tall whatever the size, for what is under it to stay in its row.
                    name.line_h = (pen.px(TEXT) * 1.38).round();
                    name.rect.height = name.line_h;
                    geom.tiles.push((Part::Tongue(first + n), tile, name));
                }
                y += (tile_h + gap) * some.len().div_ceil(across as usize) as f32 + pen.px(8.0);
            }
            y
        }
        Step::Done => {
            let tip = |label| RowPlan { part: None, label, lead: 50.0, height: 62.0, control: (0.0, 0.0) };
            let tips = [t.welcome_tip_search, t.welcome_tip_favorites, t.welcome_tip_settings].map(tip);
            let place = column(pen.px(470.0));
            pen.card(geom, y, place, &tips)
        }
        Step::News => {
            let (x, w) = column(pen.px(TONGUES_W));
            let gap = pen.px(12.0);
            y = scenes(pen, geom, (x, y, w), gap, t) + pen.px(8.0);
            let said = pen.words(t.news_more, FontFace::Semibold, SMALL, (x, y, w), 1);
            y = said.rect.bottom() + pen.px(8.0);
            geom.heads.push(said);
            let line = |(_, label)| RowPlan { part: None, label, lead: 34.0, height: 42.0, control: (0.0, 0.0) };
            pen.card(geom, y, (x, w), &news::rest(t).map(line)) + pen.px(6.0)
        }
    }
}

/// Places the scenes in the column `(x, y, w)`, each with its words under its picture: the wide
/// ones across all of it and the others two by two, or one under the other where there is no room.
/// Returns where they end.
fn scenes(pen: &mut Pen<'_>, geom: &mut Geom, (x, mut y, w): (f32, f32, f32), gap: f32, t: &SonariStrings) -> f32 {
    let pad = pen.px(16.0);
    let two = w >= pen.px(520.0);
    let alone = |art: &Art| art.is_wide() || !two;
    let mut left = &Art::ALL[..];
    while let Some(first) = left.first() {
        let (row, rest) = left.split_at(if alone(first) || left.get(1).is_none_or(alone) { 1 } else { 2 });
        left = rest;
        let each = if row.len() > 1 { ((w - gap) / 2.0).floor() } else { w };
        let from = geom.scenes.len();
        let mut low = y;
        for (n, &art) in row.iter().enumerate() {
            let x = x + (each + gap) * n as f32;
            let (wide, tall) = art.size();
            let stage = RectF::new(x, y, each, (each * tall / wide).round());
            let (head, text) = art.words(t);
            let head = pen.words(head, FontFace::Semibold, SCENE, (x + pad, stage.bottom() + pen.px(12.0), each - pad * 2.0), 2);
            let text = pen.words(text, FontFace::Regular, SMALL, (x + pad, head.rect.bottom() + pen.px(3.0), each - pad * 2.0), 6);
            low = low.max(text.rect.bottom() + pen.px(14.0));
            geom.scenes.push(Scene { art, rect: RectF::new(x, y, each, 0.0), stage, head, text });
        }
        // Beside one another they are as tall.
        geom.scenes[from..].iter_mut().for_each(|scene| scene.rect.height = low - y);
        y = low + gap;
    }
    y
}

/// What a language's tile keeps before its words, for its plate, and for its mark after them.
const TONGUE_PAD: f32 = 39.0;
/// How far in the plate with a language's letters is, how wide and how tall.
const PLATE: (f32, f32, f32) = (8.0, 24.0, 18.0);
const TONGUE_END: f32 = 28.0;
/// What the languages take of the panel's width.
const TONGUES_W: f32 = 624.0;

/// The largest size, in DIPs, at which `name` is whole in `room` pixels: some are three languages'.
fn tongue_size(text: &mut TextEngine, name: &str, room: f32, s: f32) -> f32 {
    let mut fits = |size: &f32| text.measure_width(name, FontFace::Regular, (size * s).round()) <= room;
    [TEXT, SMALL, TINY, LEAST].into_iter().find(|size| fits(size)).unwrap_or(LEAST)
}

/// What stands where a row's Import button is, once it was pressed.
fn said(state: Bringing, t: &SonariStrings) -> Option<&'static str> {
    match state {
        Bringing::Offered | Bringing::Waiting => None,
        Bringing::Busy => Some(t.import_busy),
        Bringing::Brought => Some(t.welcome_imported),
    }
}

/// Places the foot: Back on the left, the way on at the right, and the dots between them.
fn footer(pen: &mut Pen<'_>, geom: &mut Geom, page: &Page, t: &SonariStrings) {
    let side = pen.px(22.0);
    let (_, h) = pen.button("", BUTTON_H);
    let y = (geom.foot + (geom.height - geom.foot - h) * 0.5 - pen.px(2.0)).round();
    let next_w = pen.button(&page.way_on(t), BUTTON_H).0.max(pen.px(100.0));
    geom.next = RectF::new(geom.width - side - next_w, y, next_w, h);
    let mut right = geom.next.x;
    if page.has_later() {
        let w = pen.button(t.welcome_skip, BUTTON_H).0;
        geom.later = Some(RectF::new(right - pen.px(8.0) - w, y, w, h));
        right -= pen.px(8.0) + w;
    }
    let mut left = side;
    if page.back().is_some() {
        let w = pen.button(t.ctx_back, BUTTON_H).0;
        geom.back = Some(RectF::new(left, y, w, h));
        left += w + pen.px(12.0);
    }
    if page.step == Step::News {
        let w = pen.button(t.news_all, BUTTON_H).0;
        geom.changes = Some(RectF::new(left, y, w, h));
        return;
    }
    if page.path.is_short() {
        // There is nowhere to be in: what is told of the downloads has the place of the dots, and
        // begins where the languages do.
        let left = left.max(((geom.width - pen.px(TONGUES_W)) / 2.0).round());
        geom.news = RectF::new(left, y, (right - pen.px(16.0) - left).max(0.0), h);
        return;
    }
    // In the panel's middle where they fit there, else in what is left between the buttons.
    let w = pen.px(DOT * 2.0 + DOT_STEP * (Step::ALL.len() - 1) as f32);
    let air = pen.px(12.0);
    let middle = (geom.width - w) * 0.5;
    let x = if middle > left + air && middle + w < right - air { middle } else { (left + right - w) * 0.5 };
    if x > left + air {
        geom.dots = RectF::new(x.round(), y, w, h);
    }
}

/// A dot's radius, and from one to the next.
const DOT: f32 = 3.5;
const DOT_STEP: f32 = 16.0;

/// What the pages are drawn with.
pub(super) struct Look<'a> {
    pub palette: ThemeTokens,
    pub glass: GlassProfile,
    pub s: f32,
    pub lang: Language,
    /// Sonari's own icon, and the other browsers', when they are here.
    pub app: Option<&'a IconBitmap>,
    pub icons: Vec<Option<&'a IconBitmap>>,
    /// The pictures of the news, while they are told.
    pub plates: Option<&'a news::Plates>,
}

/// Draws the panel itself at `rect`: its shadow, its colour over the glass and its rim.
pub(super) fn draw_body(canvas: &mut Canvas<'_>, rect: RectF, palette: &ThemeTokens, s: f32) {
    let radius = (RADIUS * s).round();
    super::glass::panel_shadow(canvas, rect, radius, palette.dark, s);
    canvas.clear_rounded_rect(rect, radius);
    canvas.fill_rounded_rect(rect, radius, super::glass::popover_fill(palette.dark));
    super::glass::panel_edge(canvas, rect, radius, palette.dark, s);
}

/// Draws a page `scroll` pixels down on a canvas as large as the panel without its foot. `all` is it
/// drawn [unrolled](Geom::unrolled), as wide as the canvas.
pub(super) fn draw_rolled(canvas: &mut Canvas<'_>, all: &[u32], geom: &Geom, scroll: f32, palette: &ThemeTokens, s: f32) {
    let edges = SoftEdges::keep(canvas, geom.view, (scroll, geom.most_scroll() - scroll), s);
    let (width, view) = (canvas.width, ClipRect::from_rect_f(geom.view).intersect(canvas.clip));
    let down = scroll.round().max(0.0) as usize;
    for (y, row) in canvas.pixels.chunks_exact_mut(width).enumerate().take(view.y1.max(0) as usize) {
        let from = (if y < view.y0 as usize { y } else { y + down }) * width;
        if let Some(there) = all.get(from..from + width) {
            row.copy_from_slice(there);
        }
    }
    edges.soften(canvas);
    draw_scrollbar(canvas, geom, scroll, palette, s);
}

fn draw_scrollbar(canvas: &mut Canvas<'_>, geom: &Geom, scroll: f32, palette: &ThemeTokens, s: f32) {
    if geom.most_scroll() > 0.0 {
        let edge = EDGE * s;
        let view = RectF::new(geom.view.x, geom.view.y, geom.view.width - edge, geom.view.height);
        draw_overlay_scrollbar(canvas, view, scroll, geom.most_scroll(), 1.0, false, palette, s);
    }
}

/// Draws `page` on a canvas as large as the panel without its foot.
pub(super) fn draw_page(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    glyphs: &mut SymbolAtlas,
    page: &Page,
    geom: &Geom,
    t: &SonariStrings,
    look: &Look<'_>,
) {
    let (palette, s) = (&look.palette, look.s);
    let low = geom.picture.is_none();
    if let Some(rect) = geom.picture {
        match look.app.filter(|_| matches!(page.step, Step::Language | Step::News)) {
            Some(icon) => canvas.blit_bitmap(icon, rect, 1.0),
            None if page.step == Step::Tongues => draw_sign(canvas, rect, palette.blue, s),
            None => draw_symbol(canvas, glyphs, page.step, rect, palette, s),
        }
    }
    let put = |canvas: &mut Canvas<'_>, text: &mut TextEngine, words: &Words, face, size: f32, ink| {
        for (n, line) in words.lines.iter().enumerate() {
            text.draw_text_centered(canvas, line, words.line(n), face, (size * s).round(), ink);
        }
    };
    put(canvas, text, &geom.title, FontFace::Semibold, title_size(low), palette.primary);
    put(canvas, text, &geom.detail, FontFace::Regular, TEXT, palette.secondary);

    let edges = SoftEdges::keep(canvas, geom.view, (page.scroll, geom.most_scroll() - page.scroll), s);
    let mut inside = canvas.with_clip(ClipRect::from_rect_f(geom.view));
    let canvas = &mut inside;
    let up = |r: RectF| RectF::new(r.x, r.y - page.scroll, r.width, r.height);
    for head in &geom.heads {
        for (n, line) in head.lines.iter().enumerate() {
            text.draw_text_in_rect(canvas, line, up(head.line(n)), FontFace::Semibold, (SMALL * s).round(), palette.primary);
        }
    }
    for n in 0..geom.scenes.len() {
        draw_scene(canvas, text, (page, n), geom, page.scroll, look);
    }
    let accent = palette.blue;
    let ring = |canvas: &mut Canvas<'_>, part: Part, rect: RectF, radius: f32| {
        if page.focus == Some(part) {
            canvas.focus_ring(rect, radius, with_alpha(accent, 0.75), s);
        }
    };
    for (part, tile, name) in &geom.tiles {
        let (tile, chosen) = (up(*tile), page.chosen(*part));
        let radius = (9.0 * s).round();
        if let Part::Tongue(n) = *part {
            // Those scrolled away cost nothing.
            if tile.bottom() > geom.view.y && tile.y < geom.view.bottom() {
                draw_tongue(canvas, text, glyphs, (page, n), (tile, up(name.rect)), name, t, look);
                ring(canvas, *part, tile, radius);
            }
            continue;
        }
        if chosen {
            let (out, gap) = ((4.0 * s).round(), (2.0 * s).round());
            canvas.fill_rounded_rect(inflate(tile, out), radius + out, accent);
            canvas.clear_rounded_rect(inflate(tile, gap), radius + gap);
        }
        match *part {
            Part::Theme(n) => draw_theme(canvas, tile, radius, n, (page.layout, page.windows_buttons), look),
            Part::Layout(n) => draw_window(canvas, tile, radius, palette.dark, (n, page.windows_buttons), look),
            _ => {
                let over = page.hover == Some(*part) && !chosen;
                canvas.fill_rounded_rect(tile, radius, if over { palette.control_hover } else { palette.control });
                canvas.stroke_rounded_rect_specular(tile, radius, palette.card_rim, palette.card_rim_low);
            }
        }
        let (face, ink) = match (chosen, page.hover == Some(*part)) {
            (true, _) => (FontFace::Semibold, palette.primary),
            (false, true) => (FontFace::Regular, palette.primary),
            (false, false) => (FontFace::Regular, with_alpha(palette.primary, 0.8)),
        };
        for (n, line) in name.lines.iter().enumerate() {
            text.draw_text_centered(canvas, line, up(name.line(n)), face, (SMALL * s).round(), ink);
        }
        ring(canvas, *part, inflate(tile, if chosen { (4.0 * s).round() } else { 0.0 }), radius + if chosen { 4.0 * s } else { 0.0 });
    }
    for card in &geom.cards {
        let (card, radius) = (up(*card), (CARD_RADIUS * s).round());
        canvas.fill_rounded_rect(card, radius, palette.card);
        canvas.stroke_rounded_rect_specular(card, radius, palette.card_rim, palette.card_rim_low);
    }
    let last = geom.rows.len().saturating_sub(1);
    for (n, row) in geom.rows.iter().enumerate() {
        let (rect, control) = (up(row.rect), up(row.control));
        let over = row.part.is_some() && page.hover == row.part;
        if let Some(part @ Part::Language(_)) = row.part {
            let well = inflate(rect, -(4.0 * s).round());
            let radius = ((CARD_RADIUS - 4.0) * s).round();
            if over {
                canvas.fill_rounded_rect(well, radius, palette.row_hover);
            }
            ring(canvas, part, well, radius);
        }
        if n < last && !matches!(row.part, Some(Part::Language(_))) {
            let hair = s.round().max(1.0);
            let x = row.label.rect.x;
            canvas.fill_rect(RectF::new(x, rect.bottom() - hair, rect.right() - x - 14.0 * s, hair), palette.separator);
        }
        let ink = palette.primary;
        for (n, line) in row.label.lines.iter().enumerate() {
            text.draw_text_in_rect(canvas, line, up(row.label.line(n)), FontFace::Regular, (TEXT * s).round(), ink);
        }
        let mark = (rect.x + 14.0 * s + 12.0 * s, rect.center_y());
        match row.part {
            Some(Part::Language(at)) if at == page.language => {
                let mask = glyphs.mask(cup::CHECKMARK, (15.0 * s).round() as u32);
                canvas.blit_centered_mask(mask, control.center_x(), control.center_y(), accent);
            }
            Some(part @ Part::Switch(key)) => {
                let on = page.switch(key).unwrap_or_default();
                let motion = page.motion.filter(|m| m.control == key);
                let state = SwitchLook {
                    position: motion.map_or(if on { 1.0 } else { 0.0 }, |m| m.position),
                    morph: motion.map_or(0.0, |m| m.morph),
                    stretch: motion.map_or(0.0, |m| m.stretch),
                    hovered: over,
                    focused: page.focus == Some(part),
                    dimmed: false,
                };
                draw_switch(canvas, control, state, look.glass, palette, s);
            }
            Some(part @ (Part::Import(_) | Part::ImportFile | Part::ImportPasswords)) => {
                let (state, icon, action) = match part {
                    Part::Import(n) => (page.browsers[n].2, look.icons.get(n).copied().flatten(), t.import_action),
                    Part::ImportPasswords => (page.passwords, None, t.import_choose),
                    _ => (page.file, None, t.import_choose),
                };
                match icon {
                    Some(icon) => {
                        let side = (24.0 * s).round();
                        canvas.blit_bitmap(icon, RectF::new((mark.0 - side * 0.5).round(), (mark.1 - side * 0.5).round(), side, side), 1.0);
                    }
                    None => {
                        let symbol = match part {
                            Part::ImportFile => cup::DOC,
                            Part::ImportPasswords => cup::LOCK_FILL,
                            _ => cup::GLOBE,
                        };
                        canvas.blit_centered_mask(glyphs.mask(symbol, (20.0 * s).round() as u32), mark.0, mark.1, palette.secondary);
                    }
                }
                match said(state, t) {
                    None => {
                        let mut state_look = pressable(page, part);
                        state_look.disabled = state == Bringing::Waiting;
                        draw_button(canvas, text, control, action, ButtonVariant::Secondary, state_look, look.glass, palette, s);
                    }
                    Some(words) => {
                        text.draw_text_right(canvas, words, control, FontFace::Regular, (TEXT * s).round(), palette.secondary);
                        if state == Bringing::Brought {
                            let mask = glyphs.mask(cup::CHECKMARK, (13.0 * s).round() as u32);
                            canvas.blit_centered_mask(mask, control.x + 7.0 * s, control.center_y(), accent);
                        }
                    }
                }
            }
            Some(part @ Part::DownloadFolder) => {
                draw_button(canvas, text, control, &page.folder(), ButtonVariant::Secondary, pressable(page, part), look.glass, palette, s);
            }
            Some(part @ Part::DefaultBrowser) => {
                draw_button(canvas, text, control, t.make_default, ButtonVariant::Secondary, pressable(page, part), look.glass, palette, s);
            }
            None if page.step == Step::Done => {
                let symbol = [cup::SEARCH, super::marks::STAR, cup::GEAR_ALT][n.min(2)];
                let side = (34.0 * s).round();
                let tile = RectF::new((rect.x + 14.0 * s).round(), (rect.center_y() - side * 0.5).round(), side, side);
                canvas.fill_rounded_rect(tile, (9.0 * s).round(), with_alpha(accent, if palette.dark { 0.24 } else { 0.14 }));
                draw_glyph(canvas, glyphs, symbol, 18.0, tile, accent, s);
            }
            None if page.step == Step::News => {
                if let Some((sign, _)) = news::rest(t).get(n) {
                    sign.draw(canvas, glyphs, (rect.x + 24.0 * s, rect.center_y()), accent, s);
                }
            }
            _ => {}
        }
    }
    for (n, line) in geom.note.lines.iter().enumerate() {
        text.draw_text_in_rect(canvas, line, up(geom.note.line(n)), FontFace::Regular, (SMALL * s).round(), palette.secondary);
    }
    edges.soften(canvas);
    draw_scrollbar(canvas, geom, page.scroll, palette, s);
}

/// The scenes that are seen well enough to begin, in the order of [`Art::ALL`].
pub(super) fn begun(geom: &Geom, scroll: f32) -> impl Iterator<Item = usize> + '_ {
    let (from, to) = (geom.view.y + scroll, geom.view.bottom() + scroll);
    let seen = move |stage: RectF| stage.y + stage.height * 0.55 < to && stage.bottom() - stage.height * 0.55 > from;
    geom.scenes.iter().filter(move |scene| seen(scene.stage)).filter_map(|scene| Art::ALL.iter().position(|&art| art == scene.art))
}

/// Draws the scenes that moved since `before` again on `all`, the page [unrolled](Geom::unrolled).
pub(super) fn draw_moved(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    page: &Page,
    before: &Played,
    geom: &Geom,
    look: &Look<'_>,
) {
    for (n, scene) in geom.scenes.iter().enumerate() {
        let at = Art::ALL.iter().position(|&art| art == scene.art).unwrap_or(0);
        if page.played[at] != before[at] {
            canvas.clear_rect(scene.rect);
            draw_scene(canvas, text, (page, n), geom, 0.0, look);
        }
    }
}

/// Draws scene `n`, `scroll` pixels up.
fn draw_scene(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    (page, n): (&Page, usize),
    geom: &Geom,
    scroll: f32,
    look: &Look<'_>,
) {
    let (palette, s, scene) = (&look.palette, look.s, &geom.scenes[n]);
    let up = |r: RectF| RectF::new(r.x, r.y - scroll, r.width, r.height);
    let (rect, radius) = (up(scene.rect), (SCENE_RADIUS * s).round());
    if !canvas.is_visible(rect) {
        return;
    }
    canvas.fill_rounded_rect(rect, radius, palette.card);
    let at = Art::ALL.iter().position(|&art| art == scene.art).unwrap_or(0);
    {
        // The picture goes to the edges, and the corners are cut from it.
        let mut whole = canvas.with_clip(ClipRect::from_rect_f(rect));
        let mut pens = news::Pens { text: &mut *text, palette, glass: look.glass, lang: look.lang, plates: look.plates };
        news::draw(&mut whole, &mut pens, scene.art, up(scene.stage), page.played[at]);
        whole.round_corners(rect, radius, 0);
    }
    canvas.stroke_rounded_rect_specular(rect, radius, palette.card_rim, palette.card_rim_low);
    for (words, face, size, ink) in [(&scene.head, FontFace::Semibold, SCENE, palette.primary), (&scene.text, FontFace::Regular, SMALL, palette.secondary)] {
        for (n, line) in words.lines.iter().enumerate() {
            text.draw_text_in_rect(canvas, line, up(words.line(n)), face, (size * s).round(), ink);
        }
    }
}

fn pressable(page: &Page, part: Part) -> ButtonLook {
    ButtonLook {
        hovered: page.hover == Some(part),
        pressed: page.pressed == Some(part) && page.hover == Some(part),
        focused: page.focus == Some(part),
        disabled: false,
    }
}

/// Draws the foot on a canvas that begins where the foot does.
pub(super) fn draw_foot(canvas: &mut Canvas<'_>, text: &mut TextEngine, page: &Page, geom: &Geom, t: &SonariStrings, look: &Look<'_>) {
    let (palette, s) = (&look.palette, look.s);
    let up = |r: RectF| RectF::new(r.x, r.y - geom.foot, r.width, r.height);
    let next = page.way_on(t);
    for (rect, part, caption, variant) in [
        (geom.back, Part::Back, t.ctx_back, ButtonVariant::Secondary),
        (geom.later, Part::Later, t.welcome_skip, ButtonVariant::Secondary),
        (geom.changes, Part::Changes, t.news_all, ButtonVariant::Secondary),
        (Some(geom.next), Part::Next, next.as_str(), ButtonVariant::Primary),
    ] {
        if let Some(rect) = rect {
            draw_button(canvas, text, up(rect), caption, variant, pressable(page, part), look.glass, palette, s);
        }
    }
    if geom.news.width > 0.0 && !page.news.is_empty() {
        text.draw_text_in_rect(canvas, &page.news, up(geom.news), FontFace::Regular, (SMALL * s).round(), palette.secondary);
    }
    if geom.dots.width > 0.0 {
        let dots = up(geom.dots);
        for step in Step::ALL {
            let ink = with_alpha(palette.primary, if step == page.step { 0.75 } else { 0.22 });
            canvas.fill_circle(dots.x + (DOT + DOT_STEP * page.path.index(step) as f32) * s, dots.center_y(), DOT * s, ink);
        }
    }
}

/// `symbol` in the middle of `rect`; the star is Sonari's own mark.
fn draw_glyph(canvas: &mut Canvas<'_>, glyphs: &mut SymbolAtlas, symbol: char, size: f32, rect: RectF, ink: u32, s: f32) {
    if symbol == super::marks::STAR {
        let r = size * 0.5 * s;
        super::marks::star(canvas, rect.center_x(), rect.center_y() + 0.5 * s, r, 1.4 * s, 0.0, ink, |_, _| 0.0);
        return;
    }
    canvas.blit_centered_mask(glyphs.mask(symbol, (size * s).round() as u32), rect.center_x(), rect.center_y(), ink);
}

/// The picture over a page's title: its symbol in the accent, on a round of its own at the end.
fn draw_symbol(canvas: &mut Canvas<'_>, glyphs: &mut SymbolAtlas, step: Step, rect: RectF, palette: &ThemeTokens, s: f32) {
    if step == Step::Done {
        let r = (24.0 * s).round();
        canvas.fill_circle(rect.center_x(), rect.center_y(), r, palette.blue);
        draw_glyph(canvas, glyphs, step.symbol(), 27.0, rect, 0xFF_FFFFFF, s);
        return;
    }
    draw_glyph(canvas, glyphs, step.symbol(), 48.0, rect, palette.blue, s);
}

/// The sign of the translation over the page of the languages.
fn draw_sign(canvas: &mut Canvas<'_>, rect: RectF, ink: u32, s: f32) {
    // Kept as it was drawn last: as large as this it takes milliseconds, and the pointer over a
    // language has the page drawn again.
    thread_local!(static DRAWN: RefCell<(f32, Vec<u8>)> = const { RefCell::new((0.0, Vec::new())) });
    let s = s * PICTURE * 1.25 / menu_marks::ROOM;
    let side = menu_marks::room(s);
    let corner = |middle: f32| (middle - side as f32 * 0.5).round() as i32;
    DRAWN.with_borrow_mut(|(at, mask)| {
        if *at != s {
            (*at, *mask) = (s, menu_marks::mask(WebIcon::Translate, Weight::Menu, s));
        }
        canvas.blit_alpha_mask(mask, side, side, corner(rect.center_x()), corner(rect.center_y()), ink);
    });
}

/// Language `n` of the page: its name, how it is under that, and a mark at the end for whether it is
/// chosen, how much of it came, or that it is here.
#[allow(clippy::too_many_arguments)]
fn draw_tongue(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    glyphs: &mut SymbolAtlas,
    (page, n): (&Page, usize),
    (tile, name): (RectF, RectF),
    words: &Words,
    t: &SonariStrings,
    look: &Look<'_>,
) {
    let Some(tongue) = page.tongues.get(n) else { return };
    let (palette, s, part) = (&look.palette, look.s, Part::Tongue(n));
    let (accent, radius) = (palette.blue, (9.0 * s).round());
    let ready = tongue.state == Getting::Ready;
    let over = page.hover == Some(part) && !ready;
    let fill_of = match (over && page.pressed == Some(part), over) {
        (true, _) => palette.control_pressed,
        (_, true) => palette.control_hover,
        _ => palette.control,
    };
    canvas.fill_rounded_rect(tile, radius, fill_of);
    if tongue.state == Getting::Wanted {
        canvas.fill_rounded_rect(tile, radius, with_alpha(accent, if palette.dark { 0.24 } else { 0.14 }));
    }
    canvas.stroke_rounded_rect_specular(tile, radius, palette.card_rim, palette.card_rim_low);
    let plate = RectF::new((tile.x + PLATE.0 * s).round(), (tile.center_y() - PLATE.2 * s * 0.5).round(), (PLATE.1 * s).round(), (PLATE.2 * s).round());
    let lit = matches!(tongue.state, Getting::Wanted | Getting::Ready);
    canvas.fill_rounded_rect(plate, 5.0 * s, if lit { accent } else { with_alpha(palette.primary, if palette.dark { 0.16 } else { 0.10 }) });
    let letters: String = tongue.code.chars().take(2).flat_map(char::to_uppercase).collect();
    let ink = if lit { 0xFF_FFFFFF } else { with_alpha(palette.primary, 0.75) };
    text.draw_text_centered(canvas, &letters, plate, FontFace::Semibold, (10.0 * s).round(), ink);
    let size = tongue_size(text, &tongue.name, name.width, s);
    for line in &words.lines {
        text.draw_text_in_rect(canvas, line, name, FontFace::Regular, (size * s).round(), palette.primary);
    }
    let under = RectF::new(name.x, name.bottom() - s.round(), name.width, tile.bottom() - (5.0 * s).round() - name.bottom());
    let ink = if tongue.state == Getting::Failed { palette.destructive } else { palette.secondary };
    let said = tongue.said(t);
    let size = tongue_size(text, &said, under.width, s).min(TINY);
    text.draw_text_in_rect(canvas, &said, under, FontFace::Regular, (size * s).round(), ink);

    let (cx, cy, r) = ((tile.right() - 17.0 * s).round(), tile.center_y(), 8.5 * s);
    let ring = |canvas: &mut Canvas<'_>, to: f32, ink: u32| super::marks::ring(canvas, cx, cy, r - 0.75 * s, 1.5 * s, 0.0, to, ink);
    let glyph = |canvas: &mut Canvas<'_>, glyphs: &mut SymbolAtlas, symbol: char, size: f32, ink: u32| {
        canvas.blit_centered_mask(glyphs.mask(symbol, (size * s).round() as u32), cx, cy, ink);
    };
    match tongue.state {
        Getting::Offered => ring(canvas, 1.0, with_alpha(palette.primary, if over { 0.5 } else { 0.28 })),
        Getting::Wanted => {
            canvas.fill_circle(cx, cy, r, accent);
            glyph(canvas, glyphs, cup::CHECKMARK, 11.0, 0xFF_FFFFFF);
        }
        Getting::Waiting | Getting::Coming(_) => {
            let here = if let Getting::Coming(here) = tongue.state { here.clamp(0.04, 1.0) } else { 0.0 };
            ring(canvas, 1.0, with_alpha(palette.primary, 0.18));
            ring(canvas, here, accent);
            // A press stops it.
            let half = (2.75 * s).round();
            canvas.fill_rounded_rect(RectF::new(cx - half, cy - half, half * 2.0, half * 2.0), 1.5 * s, accent);
        }
        Getting::Failed => glyph(canvas, glyphs, cup::ARROW_CLOCKWISE, 15.0, palette.destructive),
        Getting::Ready => glyph(canvas, glyphs, cup::CHECKMARK, 14.0, accent),
    }
}

/// A small Sonari window in the theme `n`: the automatic one is half of each.
fn draw_theme(canvas: &mut Canvas<'_>, rect: RectF, radius: f32, n: usize, layout: (usize, bool), look: &Look<'_>) {
    draw_window(canvas, rect, radius, n == 2, layout, look);
    if n == 0 {
        let half = RectF::new(rect.center_x().round(), rect.y, rect.width, rect.height);
        let mut right = canvas.with_clip(ClipRect::from_rect_f(half));
        draw_window(&mut right, rect, radius, true, layout, look);
    }
}

/// A small Sonari window with its tabs as the layout `n` has them, and Windows' buttons or ours.
fn draw_window(canvas: &mut Canvas<'_>, rect: RectF, radius: f32, dark: bool, (n, windows): (usize, bool), look: &Look<'_>) {
    let s = look.s * rect.height / (76.0 * look.s).max(1.0);
    let ink = if dark { 0xFF_FFFFFF } else { 0xFF_000000 };
    let soft = |amount: f32| with_alpha(ink, amount);
    canvas.fill_rounded_rect(rect, radius, if dark { 0xFF_1D1D20 } else { 0xFF_FFFFFF });
    // The toolbar, and the row of tabs under it where the layout has one.
    let bar_h = ((if matches!(n, 1 | 3) { 17.0 } else { 29.0 }) * s).round();
    {
        let mut top = canvas.with_clip(ClipRect::from_rect_f(RectF::new(rect.x, rect.y, rect.width, bar_h)));
        top.fill_rounded_rect(rect, radius, if dark { 0xFF_303034 } else { 0xFF_ECECEF });
    }
    let line = RectF::new(rect.x, rect.y + bar_h, rect.width, (0.75 * s).round().max(1.0));
    canvas.fill_rect(line, soft(0.10));
    let cy = rect.y + 8.5 * s;
    // What stands after the Marbles goes to the start where the buttons are at the end.
    let shift = if windows { 23.0 * s } else { 0.0 };
    if windows {
        let (r, line) = (1.9 * s, (0.8 * s).max(0.8));
        let at = |n: f32| rect.right() - (9.0 + 7.5 * n) * s;
        let area = |x: f32| RectF::new(x - r - line, cy - r - line, (r + line) * 2.0, (r + line) * 2.0);
        canvas.fill_sdf(area(at(2.0)), soft(0.7), |x, y| ((x - at(2.0)).abs() - r).max((y - cy).abs() - line * 0.5));
        canvas.fill_sdf(area(at(1.0)), soft(0.7), |x, y| ((x - at(1.0)).abs().max((y - cy).abs()) - r).abs() - line * 0.5);
        canvas.fill_sdf(area(at(0.0)), soft(0.7), |x, y| {
            let (dx, dy) = ((x - at(0.0)).abs(), (y - cy).abs());
            ((dx - dy).abs() * std::f32::consts::FRAC_1_SQRT_2 - line * 0.5).max(dx.max(dy) - r)
        });
    } else {
        for (n, dot) in [0xFF_FF5F57, 0xFF_FEBC2E, 0xFF_28C840].into_iter().enumerate() {
            canvas.fill_circle(rect.x + (9.0 + 6.5 * n as f32) * s, cy, 2.1 * s, dot);
        }
    }
    let pill = |canvas: &mut Canvas<'_>, x: f32, y: f32, w: f32, h: f32, argb: u32| {
        canvas.fill_rounded_rect(RectF::new(x, y - h * 0.5, w, h), h * 0.5, argb);
    };
    let (left, room) = (rect.x + 32.0 * s - shift, rect.width - 41.0 * s);
    match n {
        // One row: the tab in front is the address.
        1 => {
            let gap = 3.0 * s;
            let small = (room - gap * 2.0) * 0.24;
            pill(canvas, left, cy, room - (small + gap) * 2.0, 9.0 * s, soft(0.16));
            for n in 0..2 {
                pill(canvas, rect.right() - 9.0 * s - shift - small - (small + gap) * n as f32, cy, small, 9.0 * s, soft(0.07));
            }
        }
        // The tabs down the side.
        3 => {
            let field = rect.width * 0.46;
            pill(canvas, rect.center_x() - field * 0.5 + if windows { -6.0 * s } else { 6.0 * s }, cy, field, 9.0 * s, soft(0.12));
            for n in 0..3 {
                pill(canvas, rect.x + 7.0 * s, rect.y + (25.0 + 11.0 * n as f32) * s, rect.width * 0.24, 8.0 * s, soft(if n == 0 { 0.17 } else { 0.06 }));
            }
        }
        _ => {
            let field = rect.width * 0.46;
            pill(canvas, rect.center_x() - field * 0.5 + if windows { -6.0 * s } else { 6.0 * s }, cy, field, 9.0 * s, soft(0.12));
            let y = rect.y + 21.5 * s;
            if n == 0 {
                let (x, gap) = (rect.x + 7.0 * s, 3.0 * s);
                let w = (rect.width - 14.0 * s - gap * 2.0) / 3.0;
                for n in 0..3 {
                    pill(canvas, x + (w + gap) * n as f32, y, w, 9.0 * s, soft(if n == 0 { 0.17 } else { 0.06 }));
                }
            } else {
                // Drops: round ones, each a site, the one in front drawn out.
                let accent = look.palette.blue;
                let mut x = rect.center_x() - 34.0 * s;
                for (n, w) in [10.0, 30.0, 10.0, 10.0].into_iter().enumerate() {
                    pill(canvas, x, y, w * s, 10.0 * s, if n == 1 { with_alpha(accent, 0.85) } else { soft(0.16) });
                    x += (w + 3.0) * s;
                }
            }
        }
    }
    // A page of nothing in particular.
    let page = rect.y + bar_h;
    let left = rect.x + if n == 3 { rect.width * 0.24 + 16.0 * s } else { 12.0 * s };
    for (n, (w, amount)) in [(0.42, 0.20), (0.78, 0.09), (0.66, 0.09)].into_iter().enumerate() {
        let y = page + (11.0 + 8.5 * n as f32) * s;
        if y + 3.0 * s < rect.bottom() {
            pill(canvas, left, y, (rect.right() - 12.0 * s - left) * w, 3.5 * s, soft(amount));
        }
    }
    let edge = soft(if dark { 0.22 } else { 0.14 });
    canvas.stroke_rounded_rect_specular(rect, radius, edge, edge);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finder_fonts::Win32FontSource;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;
    use shell_core::sonari::settings::SonariSettings;
    use shell_core::sonari::translate;
    use shell_ports::FontSourcePort;

    /// Every language there is, in each of the ways one can be.
    fn tongues(t: &SonariStrings) -> Vec<Tongue> {
        let ways = [Getting::Ready, Getting::Coming(0.62), Getting::Waiting, Getting::Wanted, Getting::Offered, Getting::Failed, Getting::Offered, Getting::Offered];
        let all = translate::by_name(t.tongues, &translate::sources("pt"));
        let tongue = |(n, code): (usize, &&'static str)| Tongue { code, name: translate::name_alone(t.tongues, code), bytes: 104_800_000, state: ways[n % ways.len()] };
        all.iter().enumerate().map(tongue).collect()
    }

    fn page(step: Step, t: &SonariStrings) -> Page {
        let own = [Bringing::Offered, Bringing::Brought, Bringing::Busy, Bringing::Waiting, Bringing::Offered, Bringing::Offered];
        let all = [
            (Browser::Chrome, t.browser_chrome),
            (Browser::Edge, t.browser_edge),
            (Browser::Brave, t.browser_brave),
            (Browser::Firefox, t.browser_firefox),
        ];
        Page {
            step,
            languages: SonariSettings::languages().into_iter().map(|choice| super::super::language::language_name(choice, t)).collect(),
            language: 2,
            theme: 0,
            layout: 0,
            browsers: all.into_iter().zip(own).map(|((browser, name), state)| (browser, name, state)).collect(),
            file: Bringing::Offered,
            passwords: Bringing::Offered,
            status: String::new(),
            engine: Some(0),
            color_in_tab_bar: true,
            block_trackers: true,
            save_passwords: false,
            tabs_come_back: true,
            windows_buttons: false,
            download_folder: t.downloads_folder.to_string(),
            downloads_ask: false,
            tongues: tongues(t),
            popular: 11,
            picked: if step == Step::Tongues { 84_000_000 } else { 0 },
            path: Path::WHOLE,
            asked: false,
            news: String::new(),
            icons: 0,
            hover: None,
            pressed: None,
            focus: None,
            scroll: 0.0,
            motion: None,
            played: [news::STILL; Art::ALL.len()],
        }
    }

    fn texts() -> TextEngine {
        TextEngine::from_system_fonts(&Win32FontSource.load_ui_fonts())
    }

    #[test]
    fn the_steps_go_on_to_the_end_and_back_to_the_first() {
        let path = Path::WHOLE;
        let mut on = vec![path.first()];
        while let Some(next) = on.last().and_then(|&step| path.next(step)) {
            on.push(next);
        }
        assert_eq!(on, Step::ALL);
        let mut back = vec![Step::Done];
        while let Some(before) = back.last().and_then(|&step| path.back(step)) {
            back.push(before);
        }
        back.reverse();
        assert_eq!(back, Step::ALL);
    }

    #[test]
    fn tab_stops_once_at_each_set_of_choices_and_goes_round() {
        let t = sonari_strings_in(Language::EnUs);
        for step in Step::ALL {
            let page = page(step, t);
            let stops = page.stops();
            let (mut at, mut seen) = (None, Vec::new());
            for _ in 0..stops.len() {
                at = page.cycle(at, false);
                seen.extend(at);
            }
            assert_eq!(seen, stops, "{step:?}");
            assert_eq!(page.cycle(at, false), stops.first().copied(), "it goes round");
            assert_eq!(page.cycle(stops.first().copied(), true), stops.last().copied());
            assert_eq!(page.cycle(None, true), Some(Part::Next));
        }
        assert_eq!(page(Step::Language, t).stops(), [Part::Language(2), Part::Later, Part::Next]);
        let look = page(Step::Look, t).stops();
        assert_eq!(look, [Part::Theme(0), Part::Layout(0), Part::Switch(Key::WindowButtons), Part::Switch(Key::ColorInTabBar), Part::Back, Part::Later, Part::Next]);
        // With an engine of theirs none is chosen: the first of the set is where Tab stops.
        let own = Page { engine: None, ..page(Step::Basics, t) };
        assert_eq!(own.stops()[0], Part::Engine(0));
        assert_eq!(own.arrow(Some(Part::Engine(0)), false), Some(Part::Engine(0)), "the first arrow takes it");
        // Only what can be brought over now.
        assert_eq!(page(Step::Import, t).stops()[..3], [Part::Import(0), Part::ImportFile, Part::ImportPasswords]);
        assert_eq!(page(Step::Done, t).stops(), [Part::Back, Part::Next]);
    }

    /// Each picture is of the layout it sets, wherever the settings list it.
    #[test]
    fn a_layout_chosen_here_is_the_one_shown() {
        let names = SonariSettings::default();
        assert_eq!(LAYOUTS[0], names.tab_layout, "the first is what there is before a choice");
        assert_eq!(LAYOUTS, [TabLayout::Separate, TabLayout::Compact, TabLayout::Drops], "as the words under them");
    }

    #[test]
    fn a_long_folder_name_is_cut_in_its_button() {
        let t = sonari_strings_in(Language::PtBr);
        let of = |name: &str| Page { download_folder: name.into(), ..page(Step::Basics, t) }.folder();
        assert_eq!(of("Baixados"), "Baixados");
        assert_eq!(of("coração ".repeat(9).trim_end()).chars().count(), 24, "the space at the cut goes");
    }

    #[test]
    fn the_arrows_stay_in_their_set() {
        let t = sonari_strings_in(Language::EnUs);
        let look = page(Step::Look, t);
        assert_eq!(look.arrow(None, false), Some(Part::Theme(1)), "with no focus, the first set's");
        assert_eq!(look.arrow(Some(Part::Theme(0)), true), None);
        assert_eq!(look.arrow(Some(Part::Layout(0)), false), Some(Part::Layout(1)));
        let last = Page { layout: 2, ..look.clone() };
        assert_eq!(last.arrow(Some(Part::Layout(2)), false), None);
        assert_eq!(look.arrow(Some(Part::Next), false), None);
        assert_eq!(page(Step::Done, t).arrow(None, false), None);
        assert!(Part::Import(0).is_button() && Part::Next.is_button());
        assert!(!Part::Theme(0).is_button() && !Part::Switch(Key::BlockTrackers).is_button());
    }

    #[test]
    fn a_change_in_the_foot_leaves_the_page_as_it_is() {
        let t = sonari_strings_in(Language::EnUs);
        let still = page(Step::Look, t);
        let foot = Page { hover: Some(Part::Next), ..still.clone() };
        assert!(foot.above() == still.above() && foot.below(t) != still.below(t));
        let theme = Page { hover: Some(Part::Theme(1)), ..still.clone() };
        assert!(theme.above() != still.above() && theme.below(t) == still.below(t));
        // What is told of the downloads is the foot's alone.
        let told = Page { news: "1".into(), picked: 9, asked: true, ..still.clone() };
        assert!(told.above() == still.above() && told.below(t) != still.below(t));
    }

    /// In every language, at 100 % and 200 %: all of it is said whole, in its place, and takes the
    /// pointer where it is seen.
    #[test]
    fn every_page_fits_in_every_language() {
        let mut text = texts();
        for lang in Language::ALL {
            let t = sonari_strings_in(lang);
            for (step, s) in Step::ALL.into_iter().flat_map(|step| [(step, 1.0), (step, 1.5), (step, 2.0)]) {
                let mut page = page(step, t);
                let told = shell_core::i18n::fill(t.import_locked, &[&t.browser_edge]);
                for status in [String::new(), t.import_passwords_none.to_string(), format!("{} {told}", shell_core::i18n::fill(t.import_done, &[&t.browser_edge, &"1234", &"5000"]))] {
                    page.status = status;
                    let panel = panel(1240.0 * s, 840.0 * s, s);
                    assert_eq!((panel.width, panel.height), (WIDTH * s, HEIGHT * s));
                    let geom = geometry(&mut text, &page, t, panel.width, panel.height, s);
                    let what = format!("{lang:?} {step:?} {s}");
                    // The languages are many: they scroll, with the commonest seen at once.
                    if step == Step::Tongues {
                        let (_, last, _) = &geom.tiles[page.popular - 1];
                        assert!(last.bottom() < geom.view.bottom(), "{what}: {last:?} {:?}", geom.view);
                        continue;
                    }
                    assert_eq!(geom.most_scroll(), 0.0, "{what}: it fits without scrolling");
                    assert!(geom.detail.lines.len() <= 2, "{what}");
                    assert!(geom.dots.width > 0.0, "{what}: the dots have room");
                    let parts: Vec<Part> = page.parts().into_iter().chain(page.foot_parts()).collect();
                    let rects: Vec<RectF> = parts.iter().map(|&part| geom.target(part).expect("every part has its place")).collect();
                    let whole = RectF::new(0.0, 0.0, panel.width, panel.height);
                    for (n, (part, rect)) in parts.iter().zip(&rects).enumerate() {
                        assert_eq!(geom.part_at(&page, rect.center_x(), rect.center_y()), Some(*part), "{what}");
                        assert!(whole.contains(rect.x, rect.y) && whole.contains(rect.right(), rect.bottom()), "{what} {part:?}");
                        for (other, r) in parts.iter().zip(&rects).skip(n + 1) {
                            let apart = r.x >= rect.right() || rect.x >= r.right() || r.y >= rect.bottom() || rect.y >= r.bottom();
                            assert!(apart, "{what}: {part:?} and {other:?}");
                        }
                    }
                    let (w, h) = (panel.width as usize, panel.height as usize);
                    let mut px = vec![0u32; w * h];
                    let look = Look { palette: ThemeTokens::dark(), glass: GlassProfile::default(), s, lang: Language::PtBr, app: None, icons: Vec::new(), plates: None };
                    text.watch_cut();
                    let mut glyphs = SymbolAtlas::default();
                    draw_page(&mut Canvas::new(&mut px, w, h), &mut text, &mut glyphs, &page, &geom, t, &look);
                    draw_foot(&mut Canvas::new(&mut px, w, h), &mut text, &page, &geom, t, &look);
                    assert_eq!(text.take_cut(), Vec::<String>::new(), "{what}");
                    let words = geom.heads.iter().chain(geom.tiles.iter().map(|(.., name)| name)).chain(geom.rows.iter().map(|row| &row.label));
                    let words = words.chain([&geom.title, &geom.detail, &geom.note]);
                    let cut: Vec<&String> = words.flat_map(|w| &w.lines).filter(|line| line.ends_with('…')).collect();
                    assert!(cut.is_empty(), "{what}: {cut:?}");
                }
            }
        }
    }

    #[test]
    fn a_page_drawn_once_and_moved_is_the_page_drawn_there() {
        let (mut text, mut glyphs, t) = (texts(), SymbolAtlas::default(), sonari_strings_in(Language::EnUs));
        for s in [1.0f32, 1.5] {
            let still = page(Step::Tongues, t);
            let geom = geometry(&mut text, &still, t, WIDTH * s, HEIGHT * s, s);
            let look = Look { palette: ThemeTokens::dark(), glass: GlassProfile::default(), s, lang: Language::PtBr, app: None, icons: Vec::new(), plates: None };
            let (w, h, all) = (geom.width as usize, geom.foot as usize, geom.unrolled());
            let mut rolled = vec![0u32; w * all.foot as usize];
            draw_page(&mut Canvas::new(&mut rolled, w, all.foot as usize), &mut text, &mut glyphs, &still, &all, t, &look);
            assert!(geom.most_scroll() > 200.0);
            for scroll in [0.0, 9.0, 120.0, geom.most_scroll().floor()] {
                let (mut moved, mut there) = (vec![0u32; w * h], vec![0u32; w * h]);
                draw_rolled(&mut Canvas::new(&mut moved, w, h), &rolled, &geom, scroll, &look.palette, s);
                draw_page(&mut Canvas::new(&mut there, w, h), &mut text, &mut glyphs, &Page { scroll, ..still.clone() }, &geom, t, &look);
                let far = |a: u32, b: u32| (0..4).any(|n| (a >> (n * 8) & 0xFF).abs_diff(b >> (n * 8) & 0xFF) > 3);
                let other = moved.iter().zip(&there).position(|(&a, &b)| far(a, b));
                assert_eq!(other.map(|n| (n % w, n / w)), None, "{s} {scroll}");
            }
        }
    }

    /// The page of the languages, alone and among the others: every language is said whole, in
    /// whatever way it is, and is reached with the pointer and with the arrows.
    #[test]
    fn every_language_is_said_whole_and_can_be_reached() {
        let mut text = texts();
        for lang in Language::ALL {
            let t = sonari_strings_in(lang);
            for (alone, s) in [(false, 1.0f32), (true, 1.0), (true, 1.5), (false, 2.0)] {
                let news = fill(t.download_progress_open, &[&fill(t.tr_megabytes, &[&"1045"]), &fill(t.tr_megabytes, &[&"1048"])]);
                let mut page = Page { path: if alone { Path::TONGUES } else { Path::WHOLE }, asked: alone && s == 1.5, news: if alone { news } else { String::new() }, ..page(Step::Tongues, t) };
                let geom = geometry(&mut text, &page, t, WIDTH * s, HEIGHT * s, s);
                assert_eq!((geom.dots.width > 0.0, geom.back.is_some(), geom.later.is_some()), (!alone, !alone, !page.asked), "{lang:?} {s}");
                let (w, h) = (geom.width as usize, geom.height as usize);
                let look = Look { palette: ThemeTokens::dark(), glass: GlassProfile::default(), s, lang: Language::PtBr, app: None, icons: Vec::new(), plates: None };
                let mut glyphs = SymbolAtlas::default();
                for (n, part) in page.parts().into_iter().enumerate() {
                    page.scroll = geom.reveal(part, page.scroll, s);
                    let rect = geom.target(part).expect("every part has its place");
                    assert_eq!(geom.part_at(&page, rect.center_x(), rect.center_y() - page.scroll), Some(part), "{lang:?}");
                    if n % 9 == 0 || n + 1 == page.tongues.len() {
                        let mut px = vec![0u32; w * h];
                        text.watch_cut();
                        draw_page(&mut Canvas::new(&mut px, w, h), &mut text, &mut glyphs, &page, &geom, t, &look);
                        draw_foot(&mut Canvas::new(&mut px, w, h), &mut text, &page, &geom, t, &look);
                        assert_eq!(text.take_cut(), Vec::<String>::new(), "{lang:?} {s}");
                    }
                }
                let cut: Vec<&String> = geom.tiles.iter().flat_map(|(.., name)| &name.lines).filter(|line| line.ends_with('…')).collect();
                assert!(cut.is_empty(), "{lang:?} {s}: {cut:?}");
            }
        }
    }

    #[test]
    fn the_arrows_go_from_a_language_to_the_ones_beside_it() {
        let mut text = texts();
        let t = sonari_strings_in(Language::EnUs);
        let page = page(Step::Tongues, t);
        let geom = geometry(&mut text, &page, t, WIDTH, HEIGHT, 1.0);
        let to = |from: usize, way| geom.beside(from, way);
        let tongue = |n: usize| Some(Part::Tongue(n));
        assert_eq!([to(0, (1, 0)), to(1, (0, 1)), to(4, (0, -1)), to(4, (-1, 0))], [tongue(1), tongue(4), tongue(1), tongue(3)]);
        // The most common are eleven here, in rows of three: the last row has two.
        assert_eq!([to(8, (0, 1)), to(10, (0, 1)), to(13, (0, -1))], [tongue(10), tongue(12), tongue(10)], "from one part to the next");
        let last = page.tongues.len() - 1;
        assert_eq!([to(0, (-1, 0)), to(1, (0, -1)), to(last, (1, 0)), to(last, (0, 1))], [None; 4], "and no further");
        // Tab stops at them once, where they were left.
        let on = Page { focus: tongue(20), ..page.clone() };
        assert_eq!(on.stops(), [Part::Tongue(20), Part::Back, Part::Later, Part::Next]);
        assert_eq!((on.cycle(on.focus, false), on.cycle(on.focus, true)), (Some(Part::Back), Some(Part::Next)));
        assert!(!Part::Tongue(0).is_button(), "Return goes on");
    }

    #[test]
    fn the_way_on_says_what_it_does() {
        let t = sonari_strings_in(Language::EnUs);
        let of = |alone| if alone { Path::TONGUES } else { Path::WHOLE };
        let with = |alone, asked, picked| Page { path: of(alone), asked, picked, ..page(Step::Tongues, t) };
        assert_eq!(with(false, false, 0).way_on(t), t.welcome_continue);
        assert_eq!(with(false, false, 84_000_000).way_on(t), "Download 84 MB");
        assert_eq!((with(true, false, 0).way_on(t), with(true, true, 0).way_on(t)), (t.welcome_continue.into(), t.find_done.into()));
        assert_eq!(with(true, true, 0).foot_parts(), [Part::Next], "what is on its way is not left for later");
        assert_eq!(with(true, false, 0).foot_parts(), [Part::Later, Part::Next]);
        assert_eq!((with(true, false, 0).next(), with(true, false, 0).back()), (None, None));
        // Another page says its own whatever was chosen there.
        assert_eq!(Page { picked: 5, ..page(Step::Done, t) }.way_on(t), t.welcome_start);
    }

    /// The smallest window there can be: the page scrolls, and the keyboard's focus is always seen.
    #[test]
    fn in_a_small_window_everything_is_reached_by_scrolling() {
        let mut text = texts();
        for lang in Language::ALL {
            let t = sonari_strings_in(lang);
            for (step, s) in Step::ALL.into_iter().chain([Step::News]).flat_map(|step| [(step, 1.0), (step, 2.0)]) {
                let (w, h) = (super::super::MIN_SIZE.0 as f32 * s, super::super::MIN_SIZE.1 as f32 * s);
                let panel = panel(w, h, s);
                assert!(panel.x >= 0.0 && panel.y >= 0.0 && panel.right() <= w && panel.bottom() <= h);
                let mut page = page(step, t);
                if step == Step::News {
                    page.path = Path::NEWS;
                }
                let geom = geometry(&mut text, &page, t, panel.width, panel.height, s);
                for part in page.stops() {
                    page.scroll = geom.reveal(part, page.scroll, s);
                    assert!((0.0..=geom.most_scroll()).contains(&page.scroll));
                    let rect = geom.target(part).expect("every part has its place");
                    let y = rect.center_y() - if part.in_foot() { 0.0 } else { page.scroll };
                    assert_eq!(geom.part_at(&page, rect.center_x(), y), Some(part), "{lang:?} {step:?} {s} {part:?}");
                }
                assert!(geom.next.right() <= panel.width && geom.later.is_none_or(|r| geom.back.is_none_or(|b| b.right() <= r.x)), "{lang:?} {step:?}");
            }
        }
    }

    #[test]
    fn the_news_come_alone_or_with_the_languages_after_them() {
        let t = sonari_strings_in(Language::EnUs);
        let of = |path, step| Page { path, ..page(step, t) };
        let alone = of(Path::NEWS, Step::News);
        assert_eq!((alone.next(), alone.back(), alone.stops()), (None, None, vec![Part::Changes, Part::Next]));
        assert_eq!(alone.way_on(t), t.welcome_continue);
        let first = of(Path::NEWS_AND_TONGUES, Step::News);
        assert_eq!((first.next(), first.back(), first.way_on(t)), (Some(Step::Tongues), None, t.welcome_continue.to_string()));
        let then = Page { picked: 0, ..of(Path::NEWS_AND_TONGUES, Step::Tongues) };
        assert_eq!((then.next(), then.back()), (None, Some(Step::News)));
        assert_eq!(then.foot_parts(), [Part::Back, Part::Later, Part::Next]);
        assert_eq!(Page { asked: true, ..then }.way_on(t), t.find_done);
    }

    /// In every language and at every size: all that is told is told whole, each thing in its own
    /// place, and what leads on is seen without scrolling.
    #[test]
    fn the_news_are_said_whole_in_every_language() {
        let mut text = texts();
        for lang in Language::ALL {
            let t = sonari_strings_in(lang);
            for (s, width, height) in [(1.0f32, WIDTH, HEIGHT), (1.5, WIDTH, HEIGHT), (2.0, WIDTH, HEIGHT), (1.0, 396.0, 400.0), (2.0, 396.0, 400.0)] {
                let what = format!("{lang:?} {s} {width}");
                let page = Page { path: Path::NEWS, ..page(Step::News, t) };
                let geom = geometry(&mut text, &page, t, width * s, height * s, s);
                assert_eq!(geom.scenes.iter().map(|scene| scene.art).collect::<Vec<_>>(), Art::ALL, "{what}");
                for (n, scene) in geom.scenes.iter().enumerate() {
                    for inner in [scene.stage, scene.head.rect, scene.text.rect] {
                        let r = scene.rect;
                        assert!(inner.x >= r.x && inner.y >= r.y && inner.right() <= r.right() && inner.bottom() <= r.bottom(), "{what} {:?}", scene.art);
                    }
                    assert!(scene.rect.x >= 0.0 && scene.rect.right() <= geom.width, "{what}");
                    for other in &geom.scenes[n + 1..] {
                        let (a, b) = (scene.rect, other.rect);
                        assert!(a.right() < b.x || b.right() < a.x || a.bottom() < b.y || b.bottom() < a.y, "{what}: {:?} {:?}", scene.art, other.art);
                    }
                }
                let words = geom.scenes.iter().flat_map(|scene| [&scene.head, &scene.text]).chain(geom.heads.iter()).chain(geom.rows.iter().map(|row| &row.label)).chain([&geom.title, &geom.detail]);
                let cut: Vec<&String> = words.flat_map(|w| &w.lines).filter(|line| line.ends_with('…')).collect();
                assert!(cut.is_empty(), "{what}: {cut:?}");
                let changes = geom.changes.expect("all the changes");
                assert!(changes.right() < geom.next.x && changes.y > geom.foot, "{what}: {changes:?} {:?}", geom.next);
                assert_eq!(geom.part_at(&page, changes.center_x(), changes.center_y()), Some(Part::Changes));
                assert!(geom.most_scroll() > 0.0, "{what}");
                let first: Vec<usize> = begun(&geom, 0.0).collect();
                assert!(!first.is_empty() && !first.contains(&4), "{what}: those below wait to be seen, {first:?}");
                assert!(begun(&geom, geom.most_scroll()).all(|n| n >= 1), "{what}");
                let (w, h) = (geom.width as usize, geom.foot as usize);
                let look = Look { palette: ThemeTokens::light(), glass: GlassProfile::default(), s, lang, app: None, icons: Vec::new(), plates: None };
                let mut px = vec![0u32; w * h];
                text.watch_cut();
                draw_page(&mut Canvas::new(&mut px, w, h), &mut text, &mut SymbolAtlas::default(), &page, &geom, t, &look);
                assert_eq!(text.take_cut(), Vec::<String>::new(), "{what}");
            }
        }
    }

    /// Only the pictures on their way are drawn again: the page is the one drawn whole.
    #[test]
    fn a_picture_drawn_again_is_the_page_drawn_whole() {
        let (mut text, mut glyphs, t) = (texts(), SymbolAtlas::default(), sonari_strings_in(Language::EnUs));
        let plates = news::Plates::open();
        for s in [1.0f32, 1.5] {
            let at = |played| Page { path: Path::NEWS, played, ..page(Step::News, t) };
            let (before, now) = (at([0.4, 0.9, news::STILL, 0.0, 0.3, 0.6, 0.0, 0.0]), at([0.8, 1.3, news::STILL, 0.2, 0.9, 1.4, 0.0, 0.5]));
            let geom = geometry(&mut text, &now, t, WIDTH * s, HEIGHT * s, s).unrolled();
            let look = Look { palette: ThemeTokens::dark(), glass: GlassProfile::default(), s, lang: Language::EnUs, app: None, icons: Vec::new(), plates: Some(&plates) };
            let (w, h) = (geom.width as usize, geom.foot as usize);
            let (mut moved, mut whole) = (vec![0u32; w * h], vec![0u32; w * h]);
            draw_page(&mut Canvas::new(&mut moved, w, h), &mut text, &mut glyphs, &before, &geom, t, &look);
            draw_moved(&mut Canvas::new(&mut moved, w, h), &mut text, &now, &before.played, &geom, &look);
            draw_page(&mut Canvas::new(&mut whole, w, h), &mut text, &mut glyphs, &now, &geom, t, &look);
            let other = moved.iter().zip(&whole).position(|(a, b)| a != b);
            assert_eq!(other.map(|n| (n % w, n / w)), None, "{s}");
        }
    }

    /// The news whole, unrolled, as they come and once still:
    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows sonari_news_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNGs to look at"]
    fn sonari_news_snapshot() {
        let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map_or_else(std::env::temp_dir, std::path::PathBuf::from);
        let (mut text, mut glyphs) = (texts(), SymbolAtlas::default());
        let plates = news::Plates::open();
        for (lang, dark, s, ats) in [
            (Language::PtBr, true, 1.0f32, &[0.3f32, 0.7, 1.0, 1.3, news::STILL][..]),
            (Language::PtBr, false, 1.0, &[news::STILL]),
            (Language::DeDe, true, 2.0, &[news::STILL]),
            (Language::FrFr, false, 1.5, &[news::STILL]),
        ] {
            let t = sonari_strings_in(lang);
            let palette = if dark { ThemeTokens::dark() } else { ThemeTokens::light() };
            let look = Look { palette, glass: GlassProfile::default(), s, lang, app: None, icons: Vec::new(), plates: Some(&plates) };
            let behind = if dark { 0xFF_24262D } else { 0xFF_EEF1F6 };
            let mut page = Page { path: Path::NEWS, ..page(Step::News, t) };
            let geom = geometry(&mut text, &page, t, WIDTH * s, HEIGHT * s, s).unrolled();
            let (w, h) = (geom.width as usize, geom.foot as usize);
            let mut px = vec![behind; w * ats.len() * h];
            for (n, &at) in ats.iter().enumerate() {
                page.played = [at; Art::ALL.len()];
                let mut one = vec![0u32; w * h];
                let took = std::time::Instant::now();
                draw_page(&mut Canvas::new(&mut one, w, h), &mut text, &mut glyphs, &page, &geom, t, &look);
                eprintln!("{} {s} {at}: {:?}", lang.code(), took.elapsed());
                for (at, &over) in one.iter().enumerate() {
                    let to = &mut px[(at / w) * w * ats.len() + n * w + at % w];
                    let kept = 255 - (over >> 24);
                    let mix = |shift: u32| (((over >> shift) & 0xFF) + ((behind >> shift) & 0xFF) * kept / 255).min(255) << shift;
                    *to = 0xFF00_0000 | mix(16) | mix(8) | mix(0);
                }
            }
            let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            let name = format!("sonari-news-{}-{}-{s}.png", lang.code(), if dark { "dark" } else { "light" });
            std::fs::write(dir.join(name), crate::test_png::encode_png((w * ats.len()) as u32, h as u32, &rgb)).expect("a picture");
        }
    }

    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows sonari_welcome_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNGs to look at"]
    fn sonari_welcome_snapshot() {
        let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map_or_else(std::env::temp_dir, std::path::PathBuf::from);
        let mut text = texts();
        let mut glyphs = SymbolAtlas::default();
        for (lang, dark, s) in [(Language::PtBr, false, 1.0f32), (Language::PtBr, true, 1.0), (Language::DeDe, true, 2.0), (Language::FrFr, false, 2.0)] {
            let t = sonari_strings_in(lang);
            let palette = if dark { ThemeTokens::dark() } else { ThemeTokens::light() };
            // The pages beside one another, over a colour like a blurred page's.
            let (w, h) = ((WIDTH + 40.0) * s, (HEIGHT + 40.0) * s);
            let whole = (w as usize * Step::ALL.len(), h as usize);
            let mut px = vec![if dark { 0xFF_1B2230 } else { 0xFF_B9CDE6 }; whole.0 * whole.1];
            for step in Step::ALL {
                let mut page = page(step, t);
                page.focus = Some(if step == Step::Look { Part::Layout(0) } else { Part::Next });
                page.hover = Some(if step == Step::Language { Part::Language(4) } else { Part::Later });
                page.layout = Path::WHOLE.index(step) % 3;
                let geom = geometry(&mut text, &page, t, WIDTH * s, HEIGHT * s, s);
                let look = Look { palette, glass: GlassProfile::default(), s, lang: Language::PtBr, app: None, icons: Vec::new(), plates: None };
                let mut lay = |x: f32, y: f32, (lw, lh): (f32, f32), draw: &mut dyn FnMut(&mut Canvas<'_>)| {
                    let (lw, lh) = (lw as usize, lh as usize);
                    let mut layer = vec![0u32; lw * lh];
                    draw(&mut Canvas::new(&mut layer, lw, lh));
                    for (n, &over) in layer.iter().enumerate() {
                        let at = (y as usize + n / lw) * whole.0 + x as usize + n % lw;
                        let kept = 255 - (over >> 24);
                        let mix = |shift: u32| (((over >> shift) & 0xFF) + ((px[at] >> shift) & 0xFF) * kept / 255).min(255) << shift;
                        px[at] = 0xFF00_0000 | mix(16) | mix(8) | mix(0);
                    }
                };
                let left = w * Path::WHOLE.index(step) as f32;
                let pad = 20.0 * s;
                let body = RectF::new(pad, pad, WIDTH * s, HEIGHT * s);
                lay(left, 0.0, (w, h), &mut |canvas| draw_body(canvas, body, &palette, s));
                lay(left + pad, pad, (geom.width, geom.foot), &mut |canvas| draw_page(canvas, &mut text, &mut glyphs, &page, &geom, t, &look));
                lay(left + pad, pad + geom.foot, (geom.width, geom.height - geom.foot), &mut |canvas| draw_foot(canvas, &mut text, &page, &geom, t, &look));
            }
            let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            let name = format!("sonari-welcome-{}-{}-{s}.png", lang.code(), if dark { "dark" } else { "light" });
            std::fs::write(dir.join(name), crate::test_png::encode_png(whole.0 as u32, whole.1 as u32, &rgb)).expect("a picture");
        }
    }
}
