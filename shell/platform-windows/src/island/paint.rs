//! What is drawn on the island, and where a press on it lands. Everything is laid out in DIPs from
//! its top left corner.

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::ThemeTokens;
use shell_core::calendar::{AgendaKind, AgendaLine, MenuBarLiveKind, MenuBarLivePill};
use shell_core::UiStrings;
use shell_core::{
    ISLAND_BESIDE_WORDS, ISLAND_TAB_PITCH, ISLAND_TRAVEL, IconBitmap, IslandModule, IslandNews, IslandPreferences,
    IslandSlide, IslandTab, IslandView, MediaPlaybackState,
};

use super::files::{Kept, ROOM, Tray};
use super::glyphs::{self, Glyph};
use super::notices::Notice;
use super::lyrics::Found;
use super::stats::{Gauges, HISTORY, speed};
use crate::system_status::MediaTimeline;

/// How many of what was copied are listed.
pub(super) const CLIPS: usize = 4;

const GREEN: u32 = 0xFF_5EE0A0;
const BLUE: u32 = 0xFF_6AA8FF;
const ORANGE: u32 = 0xFF_FFB35C;
const RED: u32 = 0xFF_FF5B57;
/// What a song with no cover has for one.
const PINK: u32 = 0xFF_FA3C6E;

/// Everything the island can say.
#[derive(Clone, Default)]
pub(super) struct Facts {
    pub media: MediaPlaybackState,
    /// The timer that runs, or what is about to begin.
    pub soon: Option<MenuBarLivePill>,
    /// What is ahead within a day.
    pub agenda: Vec<AgendaLine>,
    /// Where what plays is, and by when.
    pub timeline: Option<(MediaTimeline, std::time::Instant)>,
    pub files: Tray,
    /// What the sound comes out of.
    pub output: String,
    pub notice: Option<Notice>,
    pub clock: String,
    /// The day of the month, and that of the week from Sunday on.
    pub day: (u8, usize),
    pub volume: u8,
    pub muted: bool,
    pub brightness: u8,
    /// Which of the two the open island shows, having just changed.
    pub level: Option<IslandNews>,
    /// One line of each, the last copied first.
    pub clips: Vec<String>,
    pub stats: Gauges,
    /// How tall each of the moving bars is, `0..=1`.
    pub beat: [f32; 4],
    /// The colour of the moving bars, when it is the cover's.
    pub cover: Option<u32>,
    /// The words of what plays, when they are wanted.
    pub lyrics: Option<Found>,
    /// Where in the song they are, in seconds.
    pub sung_at: f32,
    /// The line in the middle, and a part of the next as it comes.
    pub lyric_row: f32,
    /// How much of the line is there in the small island: there is none in a pause.
    pub lyric_there: f32,
}

/// Something on the open island that can be pressed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Target {
    Tab(IslandTab),
    /// A card of the first page, which opens that tab.
    Card(IslandTab),
    Previous,
    PlayPause,
    Next,
    /// The line of time of what plays: where on it is told by the pointer.
    Seek,
    Clip(usize),
    File(usize),
    Discard(usize),
    /// Shows the words of the song, or not.
    Lyrics,
    OpenNotice,
    DismissNotice,
}

const EDGE: f32 = 16.0;
const GAP: f32 = 8.0;
const TABS_TOP: f32 = 12.0;
const TAB: (f32, f32) = (38.0, 28.0);
const PAGE_TOP: f32 = 50.0;
/// A card's corners: round the same middle as the island's own.
const CARD: f32 = 22.0;
const ROW: (f32, f32) = (40.0, 46.0);
/// How tall the player is, its words not counted.
const PLAYER: f32 = 238.0;
/// The words: how large on the page and in the small island, and from one line to the next.
const LYRIC: (f32, f32) = (17.0, 13.5);
const LYRIC_ROW: f32 = 27.0;

/// The first page: what plays large on one side, and the others in a grid beside it.
fn cards(prefs: &IslandPreferences, size: (f32, f32)) -> Vec<(IslandModule, RectF)> {
    let room = RectF::new(EDGE, PAGE_TOP, size.0 - 2.0 * EDGE, size.1 - PAGE_TOP - EDGE);
    let others: Vec<_> = [
        IslandModule::System,
        IslandModule::Timers,
        IslandModule::Clipboard,
        IslandModule::Files,
    ]
    .into_iter()
    .filter(|module| prefs.has(*module))
    .collect();
    let mut placed = Vec::new();
    let mut grid = room;
    if prefs.has(IslandModule::Music) {
        let wide = if others.is_empty() { room.width } else { room.height };
        placed.push((IslandModule::Music, RectF { width: wide, ..room }));
        grid.x += wide + GAP;
        grid.width -= wide + GAP;
    }
    let beside = !placed.is_empty();
    let rows: &[usize] = match others.len() {
        0 => &[],
        2 if beside => &[1, 1],
        count @ 1..=3 if !beside => &[[1], [2], [3]][count - 1],
        1 => &[1],
        3 => &[2, 1],
        _ => &[2, 2],
    };
    let tall = (grid.height - GAP * (rows.len().max(1) - 1) as f32) / rows.len().max(1) as f32;
    let mut left = others.into_iter();
    for (row, &count) in rows.iter().enumerate() {
        let wide = (grid.width - GAP * (count - 1) as f32) / count as f32;
        for (column, module) in left.by_ref().take(count).enumerate() {
            let x = grid.x + column as f32 * (wide + GAP);
            let y = grid.y + row as f32 * (tall + GAP);
            placed.push((module, RectF::new(x, y, wide, tall)));
        }
    }
    placed
}

fn clip_row(index: usize, width: f32) -> RectF {
    RectF::new(EDGE, PAGE_TOP + index as f32 * ROW.1, width - 2.0 * EDGE, ROW.0)
}

fn tab_place(index: usize) -> RectF {
    RectF::new(EDGE - 4.0 + index as f32 * ISLAND_TAB_PITCH, TABS_TOP, TAB.0, TAB.1)
}

/// The line of time, as tall as the pointer needs it.
fn time_line(size: (f32, f32)) -> RectF {
    RectF::new(EDGE + 58.0, PAGE_TOP + 104.0, size.0 - 2.0 * EDGE - 116.0, 18.0)
}

/// How far along it `x` is.
pub(super) fn along_time(x: f32, size: (f32, f32)) -> f32 {
    let line = time_line(size);
    ((x - line.x) / line.width).clamp(0.0, 1.0)
}

/// The places of the tray: the files', then the one to drop on.
fn file_tile(index: usize, width: f32) -> RectF {
    let wide = (width - 2.0 * EDGE - 3.0 * GAP) / 4.0;
    let (column, row) = ((index % 4) as f32, (index / 4) as f32);
    RectF::new(EDGE + column * (wide + GAP), PAGE_TOP + row * 90.0, wide, 82.0)
}

fn discard_button(tile: RectF) -> RectF {
    RectF::new(tile.right() - 23.0, tile.y + 3.0, 20.0, 20.0)
}

fn notice_buttons(size: (f32, f32)) -> [(Target, RectF); 2] {
    let wide = (size.0 - 2.0 * EDGE - GAP) * 0.5;
    let top = size.1 - 32.0 - 13.0;
    [
        (Target::OpenNotice, RectF::new(EDGE, top, wide, 32.0)),
        (Target::DismissNotice, RectF::new(EDGE + wide + GAP, top, wide, 32.0)),
    ]
}

fn player_buttons(size: (f32, f32)) -> [(Target, RectF); 3] {
    let middle = size.0 * 0.5;
    let at = |target, x: f32| (target, RectF::new(x - 23.0, PLAYER - 60.0, 46.0, 46.0));
    [
        at(Target::Previous, middle - 64.0),
        at(Target::PlayPause, middle),
        at(Target::Next, middle + 64.0),
    ]
}

/// Where the words are on the page of the music, `size` DIPs large.
fn lyrics_room(size: (f32, f32)) -> RectF {
    RectF::new(EDGE + 4.0, PLAYER - 4.0, size.0 - 2.0 * EDGE - 8.0, size.1 - PLAYER - 6.0)
}

fn small_lyrics_room(size: (f32, f32)) -> RectF {
    let (before, after) = ISLAND_BESIDE_WORDS;
    RectF::new(before, 0.0, size.0 - before - after, size.1)
}

/// What of `view` changes by itself while music plays, nothing else having happened: only that is
/// drawn again.
pub(super) fn moving(view: IslandView, size: (f32, f32), lyrics: bool) -> Vec<RectF> {
    let (w, h) = size;
    let bars = |cx: f32, cy: f32, tall: f32| {
        RectF::new(cx - 11.0, cy - tall * 0.5 - 1.0, 22.0, tall + 2.0)
    };
    let (mut parts, room) = match view {
        IslandView::Music => (vec![bars(w - 34.0, h * 0.5, 16.0)], small_lyrics_room(size)),
        IslandView::Open(IslandTab::Music) => {
            let line = time_line(size);
            let time = RectF { x: 0.0, width: w, ..line };
            (vec![bars(w - EDGE - 12.0, PAGE_TOP + 48.0, 24.0), time], lyrics_room(size))
        }
        _ => return Vec::new(),
    };
    if lyrics && room.height > 1.0 {
        parts.push(room);
    }
    parts
}

fn lyrics_button(size: (f32, f32)) -> RectF {
    RectF::new(size.0 - EDGE - 35.0, PLAYER - 53.0, 36.0, 32.0)
}

/// What can be pressed on `view`, `size` DIPs large, the topmost first.
pub(super) fn targets(
    view: IslandView,
    size: (f32, f32),
    tabs: &[IslandTab],
    prefs: &IslandPreferences,
    (clips, files): (usize, usize),
) -> Vec<(Target, RectF)> {
    let tab = match view {
        IslandView::Open(tab) => tab,
        IslandView::News(IslandNews::Notice) => return notice_buttons(size).into(),
        _ => return Vec::new(),
    };
    let mut targets: Vec<(Target, RectF)> = tabs
        .iter()
        .enumerate()
        .map(|(i, tab)| (Target::Tab(*tab), tab_place(i)))
        .collect();
    match tab {
        IslandTab::Home => targets.extend(cards(prefs, size).into_iter().filter_map(|(module, rect)| {
            let tab = match module {
                IslandModule::Music => IslandTab::Music,
                IslandModule::System => IslandTab::System,
                IslandModule::Clipboard => IslandTab::Clipboard,
                IslandModule::Timers => IslandTab::Agenda,
                IslandModule::Files => IslandTab::Files,
                IslandModule::Levels | IslandModule::Notices => return None,
            };
            Some((Target::Card(tab), rect))
        })),
        IslandTab::Music => {
            targets.extend(player_buttons(size));
            targets.push((Target::Seek, time_line(size)));
            targets.push((Target::Lyrics, lyrics_button(size)));
        }
        IslandTab::Clipboard => {
            targets.extend((0..clips.min(CLIPS)).map(|i| (Target::Clip(i), clip_row(i, size.0))));
        }
        IslandTab::Files => {
            for index in 0..files.min(ROOM) {
                let tile = file_tile(index, size.0);
                targets.push((Target::Discard(index), discard_button(tile)));
                targets.push((Target::File(index), tile));
            }
        }
        IslandTab::System | IslandTab::Agenda => {}
    }
    targets
}

/// The pointer's current hover and active press targets on the island.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) struct PointerState {
    pub hovered: Option<Target>,
    pub pressed: Option<Target>,
}

impl PointerState {
    #[inline]
    fn is_hovered(self, target: Target) -> bool {
        self.hovered == Some(target)
    }

    #[inline]
    fn is_pressed(self, target: Target) -> bool {
        self.pressed == Some(target) && self.hovered == Some(target)
    }
}

/// The colour of what is written: light (on dark glass) or dark (on light glass),
/// carrying `ThemeTokens` including the user's live `AccentColor`.
#[derive(Clone, Copy)]
pub(super) struct Ink {
    pub light: bool,
    pub tokens: ThemeTokens,
}

impl Ink {
    pub fn new(light: bool, accent: u32) -> Self {
        Self {
            light,
            tokens: ThemeTokens::new(light).with_accent(accent),
        }
    }

    fn at(self, much: f32) -> u32 {
        with_alpha(self.tokens.primary, much)
    }

    /// A colour made to be seen on black: on light glass it is darker.
    fn tint(self, argb: u32) -> u32 {
        if self.light {
            return argb;
        }
        let part = |shift: u32| ((((argb >> shift) & 0xFF) * 5 / 8) << shift) & (0xFF << shift);
        (argb & 0xFF00_0000) | part(16) | part(8) | part(0)
    }
}

/// Where a view is drawn: its top left corner in pixels, how many of them make a DIP, and its size.
#[derive(Clone, Copy)]
pub(super) struct Place {
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    pub size: (f32, f32),
}

impl Place {
    fn rect(&self, r: RectF) -> RectF {
        let s = self.scale;
        RectF::new(self.x + r.x * s, self.y + r.y * s, r.width * s, r.height * s)
    }

    /// The whole pixels `r` is on.
    pub fn pixels(&self, r: RectF) -> ClipRect {
        let r = self.rect(r);
        ClipRect {
            x0: r.x.floor() as i32,
            y0: r.y.floor() as i32,
            x1: r.right().ceil() as i32,
            y1: r.bottom().ceil() as i32,
        }
    }
}

/// How a page is there: at rest, or pushing another out or pushed, and with the tabs over it or not.
#[derive(Clone, Copy, Default)]
pub(super) struct Page {
    slide: Option<(IslandSlide, bool)>,
    /// Where the mark of the open tab is and how fast it goes.
    mark: Option<(f32, f32)>,
    /// How wide the island is now, in DIPs, when that is not the page's own width yet.
    wide: Option<f32>,
}

impl Page {
    pub fn rests(mark: (f32, f32)) -> Self {
        Self { mark: Some(mark), ..Self::default() }
    }

    pub fn comes(slide: IslandSlide, mark: (f32, f32)) -> Self {
        Self { slide: Some((slide, true)), mark: Some(mark), wide: None }
    }

    /// The tabs stay, so only the one that comes has them.
    pub fn goes(slide: IslandSlide) -> Self {
        Self { slide: Some((slide, false)), ..Self::default() }
    }

    /// With its tabs and its clock at the edges of an island that is `wide` now.
    pub fn on(self, wide: Option<f32>) -> Self {
        Self { wide, ..self }
    }

    /// Where the tabs are over a page that is `at`.
    fn over(self, at: Place) -> Place {
        let wide = self.wide.unwrap_or(at.size.0);
        Place { x: at.x + (at.size.0 - wide) * 0.5 * at.scale, size: (wide, at.size.1), ..at }
    }

    /// How far from its place something is, in DIPs, which is `across` the page (`0..=1`). What is
    /// ahead arrives first and leaves first: each thing is seen to slide, not one picture of them.
    fn drift(self, across: f32) -> f32 {
        let Some((slide, comes)) = self.slide else {
            return 0.0;
        };
        let behind = if slide.from > 0.0 { across } else { 1.0 - across };
        let (way, lag) = if comes { (slide.left, behind) } else { (slide.left - 1.0, 1.0 - behind) };
        slide.from * ISLAND_TRAVEL * way * (1.0 + 0.42 * lag)
    }
}

pub(super) struct Painter {
    pub text: TextEngine,
}

impl Painter {
    /// How wide `line` is in the small island, in DIPs of which each is `scale` pixels: at the size
    /// it is drawn, as characters are whole pixels wide in some fonts.
    pub fn lyric_width(&mut self, line: &str, scale: f32) -> f32 {
        let size = (LYRIC.1 * scale).round();
        self.text.measure_width(line, FontFace::Semibold, size) / scale + 1.0
    }
}

/// One drawing: the canvas, and all it is drawn from.
struct Sheet<'a, 'b> {
    canvas: &'a mut Canvas<'b>,
    text: &'a mut TextEngine,
    at: Place,
    /// Where the page is at rest.
    home: Place,
    page: Page,
    facts: &'a Facts,
    ink: Ink,
    t: &'a UiStrings,
}

impl Painter {
    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &mut self,
        canvas: &mut Canvas<'_>,
        view: IslandView,
        at: Place,
        facts: &Facts,
        ink: Ink,
        t: &UiStrings,
        open: (&[IslandTab], &IslandPreferences, PointerState),
        page: Page,
    ) {
        let text = &mut self.text;
        let mut sheet = Sheet { canvas, text, at, home: at, page, facts, ink, t };
        let (w, h) = at.size;
        match view {
            IslandView::Away | IslandView::Small => {}
            IslandView::Clock => {
                let all = RectF::new(0.0, 0.0, w, h);
                sheet.centered(&facts.clock, all, true, 13.0, 1.0);
            }
            IslandView::System => {
                sheet.glyph(Glyph::Chip, 20.0, h * 0.5, 17.0, sheet.ink.tint(GREEN));
                sheet.words(&percent(facts.stats.shown.cpu), RectF::new(34.0, 0.0, 44.0, h), true, 13.0, 1.0);
                let memory = percent(facts.stats.shown.memory);
                sheet.right(&memory, RectF::new(w - 60.0, 0.0, 46.0, h), true, 13.0, 1.0);
                sheet.right(t.island_ram, RectF::new(w - 112.0, 0.0, 56.0, h), false, 12.0, 0.6);
            }
            IslandView::Music => {
                sheet.cover(RectF::new(8.0, h * 0.5 - 11.0, 22.0, 22.0), 6.0);
                sheet.bars(w - 34.0, h * 0.5, 16.0);
                sheet.lyrics(small_lyrics_room(at.size), h * 0.8, true);
            }
            IslandView::Timer => sheet.live(RectF::new(0.0, 0.0, w, h)),
            IslandView::News(IslandNews::Notice) => sheet.notice(open.2),
            IslandView::News(news) => sheet.news(news, w, h),
            IslandView::Open(tab) => {
                let (tabs, prefs, pointer) = open;
                match tab {
                    IslandTab::Home => sheet.home(prefs, pointer),
                    IslandTab::Music => sheet.player(pointer),
                    IslandTab::Clipboard => sheet.clips(pointer),
                    IslandTab::System => sheet.system(),
                    IslandTab::Files => sheet.files(pointer),
                    IslandTab::Agenda => sheet.agenda(),
                }
                sheet.at = page.over(at);
                if let Some(mark) = page.mark {
                    sheet.tabs(tabs, pointer, mark);
                    sheet.corner();
                }
            }
        }
    }

    /// What is in the drop beside the island: `size` DIPs across.
    pub fn paint_drop(
        &mut self,
        canvas: &mut Canvas<'_>,
        at: Place,
        facts: &Facts,
        ink: Ink,
        t: &UiStrings,
    ) {
        let (text, page) = (&mut self.text, Page::default());
        let mut sheet = Sheet { canvas, text, at, home: at, page, facts, ink, t };
        let side = at.size.0 - 12.0;
        if side > 4.0 {
            sheet.cover(RectF::new(6.0, 6.0, side, side), side * 0.5);
        }
    }
}

/// `3:08`, or `1:02:45` from an hour on.
fn minutes(seconds: f32) -> String {
    let whole = seconds.max(0.0) as u32;
    let (hours, minutes, seconds) = (whole / 3600, whole / 60 % 60, whole % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// The picture and the colour of something ahead.
fn kind_look(line: &AgendaLine) -> (Glyph, u32) {
    match line.kind {
        AgendaKind::Timer => (Glyph::Timer, ORANGE),
        AgendaKind::Alarm => (Glyph::Bell, ORANGE),
        AgendaKind::Event => (Glyph::Calendar, line.color.map_or(BLUE, |rgb| 0xFF00_0000 | rgb)),
    }
}

fn percent(share: f32) -> String {
    format!("{:.0}%", share * 100.0)
}

impl Sheet<'_, '_> {
    fn face(bold: bool) -> FontFace {
        if bold { FontFace::Semibold } else { FontFace::Regular }
    }

    /// What is drawn next belongs to `r`, and slides with it.
    fn with(&mut self, r: RectF) {
        let across = (r.center_x() / self.home.size.0).clamp(0.0, 1.0);
        // Each row a little after the one above it.
        let down = (r.y - PAGE_TOP).max(0.0) / 900.0;
        self.at.x = self.home.x + self.page.drift(across + down) * self.home.scale;
    }

    fn px(&self, dips: f32) -> f32 {
        (dips * self.at.scale).round()
    }

    fn words(&mut self, text: &str, r: RectF, bold: bool, size: f32, much: f32) {
        let (rect, size) = (self.at.rect(r), self.px(size));
        self.text.draw_text_in_rect(self.canvas, text, rect, Self::face(bold), size, self.ink.at(much));
    }

    fn right(&mut self, text: &str, r: RectF, bold: bool, size: f32, much: f32) {
        let (rect, size) = (self.at.rect(r), self.px(size));
        self.text.draw_text_right(self.canvas, text, rect, Self::face(bold), size, self.ink.at(much));
    }

    fn centered(&mut self, text: &str, r: RectF, bold: bool, size: f32, much: f32) {
        let (rect, size) = (self.at.rect(r), self.px(size));
        self.text.draw_text_centered(self.canvas, text, rect, Self::face(bold), size, self.ink.at(much));
    }

    fn glyph(&mut self, glyph: Glyph, cx: f32, cy: f32, size: f32, argb: u32) {
        let s = self.at.scale;
        let (x, y) = (self.at.x + cx * s, self.at.y + cy * s);
        glyphs::draw(self.canvas, glyph, x, y, size * s, argb);
    }

    fn card(&mut self, r: RectF, radius: f32, much: f32) {
        let rect = self.at.rect(r);
        self.canvas.fill_rounded_rect(rect, radius * self.at.scale, self.ink.at(much));
    }

    /// A light of `color` out of `(cx, cy)`, gone `far` from there.
    fn glow(&mut self, cx: f32, cy: f32, far: f32, color: u32, much: f32) {
        let s = self.at.scale;
        let (x0, y0, far) = (self.at.x + cx * s, self.at.y + cy * s, far * s);
        // As far as the island goes, which is wider than the page while it changes.
        let clip = self.canvas.clip;
        let (left, right) = (clip.x0.max((x0 - far) as i32), clip.x1.min((x0 + far) as i32));
        let (top, bottom) = (clip.y0.max((y0 - far) as i32), clip.y1.min((y0 + far) as i32));
        for y in top..bottom {
            for x in left..right {
                let away = (x as f32 + 0.5 - x0).hypot(y as f32 + 0.5 - y0) / far;
                let light = (1.0 - away).max(0.0);
                let alpha = much * light * light;
                if alpha > 0.004 {
                    let part = |shift: u32| {
                        ((((color >> shift) & 0xFF) as f32 * alpha) as u32) << shift
                    };
                    let px = (((alpha * 255.0) as u32) << 24) | part(16) | part(8) | part(0);
                    self.canvas.blend_pixel(x, y, px);
                }
            }
        }
    }

    /// `share` of a ring in `color`, from the top on, its ends round.
    fn ring(&mut self, (cx, cy): (f32, f32), radius: f32, thick: f32, share: f32, color: u32) {
        let s = self.at.scale;
        let (cx, cy) = (self.at.x + cx * s, self.at.y + cy * s);
        let (radius, half) = (radius * s, thick * 0.5 * s);
        let side = radius + half + 1.0;
        let bounds = RectF::new(cx - side, cy - side, 2.0 * side, 2.0 * side);
        let color = self.ink.tint(color);
        let around = |x: f32, y: f32| ((x - cx).hypot(y - cy) - radius).abs() - half;
        self.canvas.fill_sdf(bounds, with_alpha(color, 0.22), around);
        let share = share.clamp(0.0, 1.0);
        if share <= 0.0 {
            return;
        }
        let turn = std::f32::consts::TAU * share;
        self.canvas.fill_sdf(bounds, color, |x, y| {
            // From the top, clockwise.
            let angle = (x - cx).atan2(cy - y).rem_euclid(std::f32::consts::TAU);
            if angle <= turn {
                return around(x, y);
            }
            let end = |angle: f32| {
                let (sin, cos) = angle.sin_cos();
                (x - cx - radius * sin).hypot(y - cy + radius * cos) - half
            };
            end(0.0).min(end(turn))
        });
    }

    /// `text` on as many as two lines.
    fn two_lines(&mut self, text: &str, r: RectF, size: f32, much: f32) {
        let px = self.px(size);
        let room = r.width * self.at.scale;
        let mut first = String::new();
        let mut rest = text;
        if self.text.measure_width(text, FontFace::Regular, px) > room {
            let mut end = 0;
            for (at, ch) in text.char_indices() {
                first.push(ch);
                if self.text.measure_width(&first, FontFace::Regular, px) > room {
                    break;
                }
                end = at + ch.len_utf8();
            }
            // Between two words, when there are some on the line.
            let cut = text[..end].rfind(' ').filter(|at| *at * 3 > end).unwrap_or(end);
            first = text[..cut].to_string();
            rest = text[cut..].trim_start();
        }
        let line = size * 1.36;
        if first.is_empty() || rest.is_empty() {
            self.words(text, RectF { height: line, ..r }, false, size, much);
            return;
        }
        self.words(&first, RectF { height: line, ..r }, false, size, much);
        let under = RectF { y: r.y + line, height: line, ..r };
        self.words(rest, under, false, size, much);
    }

    /// The cover of what plays, or a note in its place.
    fn cover(&mut self, r: RectF, radius: f32) {
        if let Some(cover) = self.facts.media.cover() {
            let rect = self.at.rect(r);
            blit_rounded(self.canvas, cover, rect, radius * self.at.scale);
        } else {
            self.card(r, radius, 0.16);
            self.glyph(Glyph::Note, r.center_x(), r.center_y(), r.width * 0.62, self.ink.at(0.8));
        }
    }

    /// The bars that move with what plays, `tall` at most.
    fn bars(&mut self, cx: f32, cy: f32, tall: f32) {
        let color = self.facts.cover.unwrap_or(self.ink.at(1.0));
        self.bars_in(cx, cy, tall, color);
    }

    fn bars_in(&mut self, cx: f32, cy: f32, tall: f32, color: u32) {
        for (i, beat) in self.facts.beat.into_iter().enumerate() {
            let height = (tall * beat).max(3.0);
            let bar = RectF::new(cx + i as f32 * 5.4 - 9.6, cy - height * 0.5, 3.0, height);
            let rect = self.at.rect(bar);
            self.canvas.fill_rounded_rect(rect, rect.width * 0.5, color);
        }
    }

    /// The timer that runs, or what comes next.
    fn live(&mut self, r: RectF) {
        let Some(live) = self.facts.soon.clone() else {
            return;
        };
        let timer = matches!(live.kind, MenuBarLiveKind::TimerRunning | MenuBarLiveKind::TimerPaused);
        let color = live.accent_rgb.map_or(ORANGE, |rgb| 0xFF00_0000 | rgb);
        let glyph = if timer { Glyph::Timer } else { Glyph::Calendar };
        self.glyph(glyph, r.x + 20.0, r.center_y(), 18.0, self.ink.tint(color));
        let words = RectF::new(r.x + 36.0, r.y, r.width - 50.0, r.height);
        let much = if live.kind == MenuBarLiveKind::TimerPaused { 0.6 } else { 1.0 };
        self.right(&live.label, words, true, 13.0, much);
    }

    fn news(&mut self, news: IslandNews, w: f32, h: f32) {
        let middle = h * 0.5;
        match news {
            IslandNews::Volume | IslandNews::Brightness => {
                let (value, glyph) = self.level_of(news);
                self.glyph(glyph, 26.0, middle, 20.0, self.ink.at(1.0));
                self.level(f32::from(value) / 100.0, RectF::new(48.0, middle - 3.0, w - 48.0 - 60.0, 6.0));
                let room = RectF::new(w - 56.0, 0.0, 40.0, h);
                self.right(&format!("{value}%"), room, true, 13.0, 1.0);
            }
            IslandNews::Copied => {
                let clip = self.facts.clips.first().cloned().unwrap_or_default();
                self.said(Glyph::Copy, self.ink.tint(BLUE), &clip, self.t.island_copied);
            }
            IslandNews::Dropped => {
                let kept = self.facts.files.all().first();
                let glyph = if kept.is_some_and(|kept| kept.icon.is_none()) { Glyph::Words } else { Glyph::File };
                let name = kept.map(|kept| kept.name.clone()).unwrap_or_default();
                self.said(glyph, self.ink.tint(ORANGE), &name, self.t.island_in_tray);
            }
            IslandNews::Output => {
                self.glyph(Glyph::Headphones, 32.0, middle, 26.0, self.ink.at(1.0));
                let room = RectF::new(58.0, middle - 19.0, w - 58.0 - 20.0, 20.0);
                self.words(&self.facts.output.clone(), room, true, 14.0, 1.0);
                let under = RectF { y: middle + 1.0, height: 17.0, ..room };
                self.words(self.t.island_output, under, false, 12.0, 0.62);
            }
            IslandNews::Notice => {}
        }
    }

    /// One line of something new, and at its end what became of it.
    fn said(&mut self, glyph: Glyph, color: u32, what: &str, said: &str) {
        let (w, h) = self.at.size;
        self.glyph(glyph, 25.0, h * 0.5, 18.0, color);
        let size = self.px(12.0);
        let wide = self.text.measure_width(said, FontFace::Semibold, size) / self.at.scale + 4.0;
        self.right(said, RectF::new(w - 18.0 - wide, 0.0, wide, h), true, 12.0, 0.6);
        self.words(what, RectF::new(43.0, 0.0, w - 43.0 - wide - 30.0, h), false, 13.0, 1.0);
    }

    /// What another app notifies of, and the two things to do about it.
    fn notice(&mut self, pointer: PointerState) {
        let Some(notice) = self.facts.notice.clone() else {
            return;
        };
        let size = self.at.size;
        let icon = RectF::new(EDGE, 14.0, 40.0, 40.0);
        if let Some(picture) = &notice.icon {
            let rect = self.at.rect(icon);
            blit_rounded(self.canvas, picture, rect, 10.0 * self.at.scale);
        } else {
            self.card(icon, 10.0, 0.16);
            self.glyph(Glyph::Bell, icon.center_x(), icon.center_y(), 23.0, self.ink.at(0.85));
        }
        let x = icon.right() + 12.0;
        let wide = size.0 - x - EDGE;
        let app = RectF::new(x + wide * 0.55, 14.0, wide * 0.45, 19.0);
        self.right(&notice.app, app, false, 11.5, 0.55);
        self.words(&notice.title, RectF::new(x, 14.0, wide * 0.53, 20.0), true, 14.0, 1.0);
        self.words(&notice.body, RectF::new(x, 35.0, wide, 19.0), false, 13.0, 0.8);
        let tokens = self.ink.tokens;
        for (target, rect) in notice_buttons(size) {
            let over = pointer.is_hovered(target);
            let down = pointer.is_pressed(target);
            if target == Target::DismissNotice {
                let fill = if down { 0.30 } else if over { 0.24 } else { 0.15 };
                self.card(rect, 16.0, fill);
                self.centered(self.t.island_dismiss, rect, true, 13.5, 1.0);
                continue;
            }
            let accent = if down {
                tokens.blue_row
            } else if over {
                tokens.blue_hover
            } else {
                tokens.blue
            };
            let whole = self.at.rect(rect);
            self.canvas.fill_rounded_rect(whole, 16.0 * self.at.scale, accent);
            let ink = std::mem::replace(&mut self.ink, Ink::new(true, tokens.blue));
            self.centered(self.t.island_open, rect, true, 13.5, 1.0);
            self.ink = ink;
        }
    }

    fn files(&mut self, pointer: PointerState) {
        let (w, _) = self.at.size;
        let files = self.facts.files.all().to_vec();
        for (index, kept) in files.iter().enumerate() {
            let tile = file_tile(index, w);
            self.with(tile);
            let off = pointer.is_hovered(Target::Discard(index));
            let off_down = pointer.is_pressed(Target::Discard(index));
            let over = off || pointer.is_hovered(Target::File(index));
            let down = pointer.is_pressed(Target::File(index));
            let card_a = if down { 0.26 } else if over { 0.18 } else { 0.1 };
            self.card(tile, 18.0, card_a);
            let side = 36.0;
            let icon = RectF::new(tile.center_x() - side * 0.5, tile.y + 11.0, side, side);
            self.kept(kept, icon);
            let name = RectF::new(tile.x + 7.0, tile.y + 54.0, tile.width - 14.0, 18.0);
            self.centered(&kept.name, name, false, 11.5, 0.9);
            if over {
                let button = discard_button(tile);
                let btn_a = if off_down { 0.42 } else if off { 0.3 } else { 0.16 };
                self.card(button, 10.0, btn_a);
                self.glyph(Glyph::Cross, button.center_x(), button.center_y(), 11.0, self.ink.at(1.0));
            }
        }
        // There is always a place left to drop on.
        let tile = if files.is_empty() {
            RectF::new(EDGE, PAGE_TOP, w - 2.0 * EDGE, 82.0)
        } else {
            file_tile(files.len(), w)
        };
        self.with(tile);
        let rect = self.at.rect(tile);
        let (s, color) = (self.at.scale, self.ink.at(0.2));
        let (cx, cy) = (rect.x + rect.width * 0.5, rect.y + rect.height * 0.5);
        self.canvas.fill_sdf(rect, color, |x, y| {
            let half = (rect.width * 0.5 - s, rect.height * 0.5 - s);
            let d = crate::menu_bar_icons::sd_rounded_box(x - cx, y - cy, half.0, half.1, 18.0 * s);
            d.abs() - 0.7 * s
        });
        self.centered(self.t.island_drop_here, tile, false, 12.0, 0.6);
    }

    fn agenda(&mut self) {
        let (w, h) = self.at.size;
        let none = RectF::new(EDGE, PAGE_TOP, w - 2.0 * EDGE, h - PAGE_TOP - EDGE);
        self.with(none);
        if self.facts.agenda.is_empty() {
            self.centered(self.t.island_nothing_next, none, false, 13.5, 0.6);
        }
        for (index, line) in self.facts.agenda.clone().iter().take(CLIPS).enumerate() {
            let row = clip_row(index, w);
            self.with(row);
            self.card(row, 14.0, 0.1);
            let (glyph, color) = kind_look(line);
            let color = self.ink.tint(color);
            let rect = self.at.rect(RectF::new(row.x + 9.0, row.y + 9.0, 4.0, row.height - 18.0));
            self.canvas.fill_rounded_rect(rect, 2.0 * self.at.scale, color);
            self.glyph(glyph, row.x + 29.0, row.center_y(), 18.0, color);
            let x = row.x + 46.0;
            let lead = RectF::new(row.right() - 114.0, row.y, 100.0, row.height);
            self.right(&line.lead, lead, true, 15.0, 1.0);
            let wide = lead.x - x - 6.0;
            let title = self.title_of(line);
            if line.when.is_empty() {
                self.words(&title, RectF::new(x, row.y, wide, row.height), true, 13.5, 1.0);
            } else {
                self.words(&title, RectF::new(x, row.y + 4.0, wide, 17.0), true, 13.5, 1.0);
                self.words(&line.when, RectF::new(x, row.y + 20.0, wide, 15.0), false, 11.5, 0.62);
            }
        }
    }

    /// What it is called, or what it is when it has no name.
    fn title_of(&self, line: &AgendaLine) -> String {
        if !line.title.trim().is_empty() {
            return line.title.clone();
        }
        match line.kind {
            AgendaKind::Timer => self.t.island_timer,
            AgendaKind::Alarm => self.t.island_alarm,
            AgendaKind::Event => self.t.island_next,
        }
        .to_string()
    }

    /// How loud or bright it is, in hundredths, and its picture.
    fn level_of(&self, news: IslandNews) -> (u8, Glyph) {
        let volume = self.facts.volume.min(100);
        match news {
            IslandNews::Brightness => (self.facts.brightness.min(100), Glyph::Sun),
            _ if self.facts.muted => (0, Glyph::Muted),
            _ => (volume, Glyph::Speaker(volume.div_ceil(50))),
        }
    }

    /// `share` of `track`, filled.
    fn level(&mut self, share: f32, track: RectF) {
        self.card(track, track.height * 0.5, 0.2);
        let width = track.width * share.clamp(0.0, 1.0);
        if width > 0.0 {
            let level = RectF { width: width.max(track.height), ..track };
            self.card(level, track.height * 0.5, 1.0);
        }
    }

    /// Beside the tabs: the time, or the volume when it was just turned.
    fn corner(&mut self) {
        let (w, _) = self.at.size;
        let row = RectF::new(w - EDGE - 110.0, TABS_TOP, 106.0, TAB.1);
        if let Some(news) = self.facts.level {
            let (value, glyph) = self.level_of(news);
            self.glyph(glyph, row.x + 10.0, row.center_y(), 17.0, self.ink.at(1.0));
            let track = RectF::new(row.x + 26.0, row.center_y() - 2.5, row.width - 26.0, 5.0);
            self.level(f32::from(value) / 100.0, track);
        } else {
            self.right(&self.facts.clock.clone(), row, true, 15.0, 0.9);
        }
    }

    /// The tabs, and the mark under the open one, which runs from one to the next.
    fn tabs(&mut self, tabs: &[IslandTab], pointer: PointerState, (mark, speed): (f32, f32)) {
        let first = tab_place(0);
        // Longer as it runs, as a drop is.
        let longer = (speed.abs() * 0.016).min(16.0);
        let under = RectF::new(first.x + mark - longer * 0.5, first.y, first.width + longer, first.height);
        self.card(under, TAB.1 * 0.5, 0.18);
        for (i, tab) in tabs.iter().enumerate() {
            let rect = tab_place(i);
            let near = 1.0 - ((i as f32 * ISLAND_TAB_PITCH - mark).abs() / ISLAND_TAB_PITCH).min(1.0);
            let over = pointer.is_hovered(Target::Tab(*tab));
            let down = pointer.is_pressed(Target::Tab(*tab));
            let glyph = match tab {
                IslandTab::Home => Glyph::Home,
                IslandTab::Music => Glyph::Note,
                IslandTab::Clipboard => Glyph::Copy,
                IslandTab::System => Glyph::Chip,
                IslandTab::Files => Glyph::File,
                IslandTab::Agenda => Glyph::Calendar,
            };
            if down {
                self.card(rect, TAB.1 * 0.5, 0.24);
            }
            let much = (0.5 + 0.5 * near).max(if down { 1.0 } else if over { 0.85 } else { 0.0 });
            self.glyph(glyph, rect.center_x(), rect.center_y(), 18.0, self.ink.at(much));
        }
    }

    fn home(&mut self, prefs: &IslandPreferences, pointer: PointerState) {
        for (module, r) in cards(prefs, self.at.size) {
            self.with(r);
            let opens = match module {
                IslandModule::Music => IslandTab::Music,
                IslandModule::System => IslandTab::System,
                IslandModule::Clipboard => IslandTab::Clipboard,
                IslandModule::Files => IslandTab::Files,
                _ => IslandTab::Agenda,
            };
            let over = pointer.is_hovered(Target::Card(opens));
            let down = pointer.is_pressed(Target::Card(opens));
            if module == IslandModule::Music {
                self.record(r, over, down);
                continue;
            }
            self.card(r, CARD, if down { 0.24 } else if over { 0.17 } else { 0.1 });
            let inside = RectF::new(r.x + 13.0, r.y + 11.0, r.width - 26.0, r.height - 22.0);
            match module {
                IslandModule::System => self.rings(inside),
                IslandModule::Timers => self.day(inside),
                IslandModule::Clipboard => self.copied(inside),
                _ => self.tray(inside),
            }
        }
    }

    /// What plays, its cover the whole card.
    fn record(&mut self, r: RectF, over: bool, down: bool) {
        let media = &self.facts.media;
        let playing = media.active && !media.title.is_empty();
        if !playing || r.width > r.height * 1.3 {
            self.card(r, CARD, if down { 0.24 } else if over { 0.17 } else { 0.1 });
            let side = (r.height - 26.0).min(64.0);
            if playing || r.width > r.height * 1.3 {
                self.cover(RectF::new(r.x + 13.0, r.center_y() - side * 0.5, side, side), 14.0);
                let x = r.x + side + 27.0;
                self.now_playing(x, r.center_y(), r.right() - x - 14.0);
            } else {
                let note = self.ink.at(0.45);
                self.glyph(Glyph::Note, r.center_x(), r.center_y() - 12.0, 42.0, note);
                let under = RectF::new(r.x + 8.0, r.center_y() + 22.0, r.width - 16.0, 20.0);
                self.centered(self.t.island_nothing_plays, under, false, 12.5, 0.6);
            }
            return;
        }
        let (title, artist) = (media.title.clone(), media.artist.clone());
        let none = self.facts.cover.unwrap_or(PINK);
        let rect = self.at.rect(r);
        let bright = if down { 0.88 } else if over { 1.12 } else { 1.0 };
        // Darker towards its foot, for what is written there.
        let shade = move |down: f32| {
            let foot = ((down - 0.38) / 0.62).clamp(0.0, 1.0);
            bright * (1.0 - 0.82 * foot * foot * (3.0 - 2.0 * foot))
        };
        picture(self.canvas, self.facts.media.cover().ok_or(none), rect, CARD * self.at.scale, shade);
        // On a picture it is always light.
        let accent = self.ink.tokens.blue;
        let ink = std::mem::replace(&mut self.ink, Ink::new(true, accent));
        if self.facts.media.cover().is_none() {
            self.glyph(Glyph::Note, r.center_x(), r.y + r.height * 0.4, 58.0, self.ink.at(0.92));
        }
        let wide = r.width - 28.0;
        let foot = r.bottom() - if artist.is_empty() { 32.0 } else { 47.0 };
        self.words(&title, RectF::new(r.x + 14.0, foot, wide, 20.0), true, 15.0, 1.0);
        if !artist.is_empty() {
            self.words(&artist, RectF::new(r.x + 14.0, foot + 19.0, wide, 17.0), false, 12.5, 0.78);
        }
        let badge = RectF::new(r.right() - 43.0, r.y + 11.0, 32.0, 26.0);
        let dark = self.at.rect(badge);
        self.canvas.fill_rounded_rect(dark, 13.0 * self.at.scale, 0x78_000000);
        let color = self.facts.cover.unwrap_or(self.ink.at(1.0));
        self.bars_in(badge.center_x(), badge.center_y(), 14.0, color);
        self.ink = ink;
    }

    /// How busy the computer is: three rings, the processor's outside.
    fn rings(&mut self, r: RectF) {
        let stats = &self.facts.stats.shown;
        let parts = [(stats.cpu, GREEN), (stats.memory, BLUE), (stats.video, ORANGE)];
        let outer = (r.height * 0.5 - 1.0).min(32.0);
        let middle = (r.x + outer + 1.0, r.center_y());
        let x = middle.0 + outer + 10.0;
        for (i, (value, color)) in parts.into_iter().enumerate() {
            self.ring(middle, outer - 3.5 - i as f32 * 8.6, 6.6, value, color);
            let row = RectF::new(x, r.center_y() - 27.0 + i as f32 * 18.0, r.right() - x + 6.0, 18.0);
            let (text, color) = (self.share(value), self.ink.tint(color));
            let rect = self.at.rect(row);
            let size = self.px(13.0);
            self.text.draw_text_in_rect(self.canvas, &text, rect, FontFace::Semibold, size, color);
        }
    }

    /// Today, and what is next in it.
    fn day(&mut self, r: RectF) {
        let (day, week) = self.facts.day;
        let name = self.t.weekdays_short[week % 7].to_uppercase();
        let rect = self.at.rect(RectF::new(r.x, r.y - 1.0, r.width * 0.5, 14.0));
        let (size, red) = (self.px(11.0), self.ink.tint(RED));
        self.text.draw_text_in_rect(self.canvas, &name, rect, FontFace::Semibold, size, red);
        self.words(&day.to_string(), RectF::new(r.x, r.y + 12.0, 46.0, 32.0), true, 28.0, 1.0);
        let next = self.facts.agenda.first().cloned();
        let (title, lead) = next.map_or_else(
            || (self.t.island_nothing_next.to_string(), String::new()),
            |line| (self.title_of(&line), line.lead),
        );
        self.right(&lead, RectF::new(r.x + 40.0, r.y + 15.0, r.width - 40.0, 26.0), true, 14.0, 1.0);
        let foot = RectF::new(r.x, r.bottom() - 15.0, r.width, 16.0);
        self.words(&title, foot, false, 12.0, 0.65);
    }

    /// The last that was copied.
    fn copied(&mut self, r: RectF) {
        let head = RectF::new(r.x, r.y - 1.0, r.width, 14.0);
        self.words(self.t.island_last_copied, head, true, 11.0, 0.5);
        let body = RectF::new(r.x, r.y + 19.0, r.width, r.height - 19.0);
        match self.facts.clips.first().cloned() {
            Some(clip) => {
                let colour = swatch(&clip);
                if let Some(color) = colour {
                    let rect = self.at.rect(RectF::new(r.x, body.y + 2.0, 30.0, 30.0));
                    self.canvas.fill_rounded_rect(rect, 9.0 * self.at.scale, color);
                }
                let left = if colour.is_some() { 38.0 } else { 0.0 };
                let room = RectF::new(body.x + left, body.y + left * 0.2, body.width - left, body.height);
                self.two_lines(&clip, room, 13.0, 1.0);
            }
            None => self.two_lines(self.t.island_nothing_copied, body, 12.5, 0.6),
        }
    }

    /// The files in the tray, one over the other.
    fn tray(&mut self, r: RectF) {
        let head = RectF::new(r.x, r.y - 1.0, r.width, 14.0);
        self.words(self.t.island_tray, head, true, 11.0, 0.5);
        let body = RectF::new(r.x, r.y + 16.0, r.width, r.height - 16.0);
        let files = self.facts.files.all().to_vec();
        if files.is_empty() {
            self.glyph(Glyph::File, r.x + 10.0, body.center_y() + 1.0, 22.0, self.ink.at(0.45));
            let words = RectF::new(r.x + 28.0, body.y + 1.0, r.width - 28.0, body.height);
            self.words(self.t.island_drop_here, words, false, 12.5, 0.6);
            return;
        }
        let shown = files.len().min(3);
        for index in (0..shown).rev() {
            let x = r.x + index as f32 * 26.0;
            self.kept(&files[index], RectF::new(x, body.center_y() - 18.0, 37.0, 37.0));
        }
        let count = RectF::new(r.x, body.y, r.width, body.height);
        self.right(&files.len().to_string(), count, true, 19.0, 0.9);
    }

    /// The picture of something in the tray: a file's own, or that of a text or a link.
    fn kept(&mut self, kept: &Kept, r: RectF) {
        if let Some(icon) = &kept.icon {
            self.icon(icon, r);
            return;
        }
        let (color, glyph) = match kept.link() {
            Some(_) => (self.ink.tokens.blue, Glyph::Link),
            None => (0xFF_77787E, Glyph::Words),
        };
        let inside = RectF::new(r.x + 2.0, r.y + 2.0, r.width - 4.0, r.height - 4.0);
        let rect = self.at.rect(inside);
        self.canvas.fill_rounded_rect(rect, 9.0 * self.at.scale, color);
        self.glyph(glyph, r.center_x(), r.center_y(), r.width * 0.58, 0xFF_FFFFFF);
    }

    fn icon(&mut self, icon: &IconBitmap, r: RectF) {
        let rect = self.at.rect(r);
        let whole = RectF::new(rect.x.round(), rect.y.round(), rect.width.round(), rect.height.round());
        self.canvas.blit_bitmap(icon, whole, 1.0);
    }

    /// The title over the artist around `cy`.
    fn now_playing(&mut self, x: f32, cy: f32, wide: f32) {
        let media = &self.facts.media;
        if !media.active || media.title.is_empty() {
            let nothing = self.t.island_nothing_plays;
            self.words(nothing, RectF::new(x, cy - 12.0, wide, 24.0), false, 12.5, 0.6);
            return;
        }
        let (title, artist) = (media.title.clone(), media.artist.clone());
        if artist.is_empty() {
            self.words(&title, RectF::new(x, cy - 11.0, wide, 22.0), true, 14.0, 1.0);
        } else {
            self.words(&title, RectF::new(x, cy - 19.0, wide, 20.0), true, 14.0, 1.0);
            self.words(&artist, RectF::new(x, cy + 1.0, wide, 18.0), false, 12.5, 0.62);
        }
    }

    fn player(&mut self, pointer: PointerState) {
        let (w, _) = self.at.size;
        let art = RectF::new(EDGE, PAGE_TOP + 2.0, 92.0, 92.0);
        self.with(art);
        if self.facts.media.active {
            // Its colour is in the air around it.
            let color = self.facts.cover.unwrap_or(PINK);
            let much = if self.ink.light { 0.42 } else { 0.5 };
            self.glow(art.center_x(), art.center_y(), 250.0, color, much);
        }
        self.cover(art, 20.0);
        let x = art.right() + 16.0;
        let words = RectF::new(x, art.y, w - x - EDGE, art.height);
        self.with(words);
        let media = &self.facts.media;
        if media.active && !media.title.is_empty() {
            let (title, artist) = (media.title.clone(), media.artist.clone());
            let wide = words.width - 42.0;
            let top = art.center_y() - if artist.is_empty() { 12.0 } else { 23.0 };
            self.words(&title, RectF::new(x, top, wide, 24.0), true, 18.0, 1.0);
            self.words(&artist, RectF::new(x, top + 24.0, wide, 20.0), false, 14.0, 0.65);
            self.bars(w - EDGE - 12.0, art.center_y(), 24.0);
        } else {
            self.now_playing(x, art.center_y(), words.width);
        }
        self.with(time_line(self.at.size));
        self.time_line(pointer.is_hovered(Target::Seek));
        let active = self.facts.media.active;
        self.lyrics_page(pointer.is_hovered(Target::Lyrics), pointer.is_pressed(Target::Lyrics));
        let accent = self.ink.tokens.blue;
        for (target, rect) in player_buttons(self.at.size) {
            self.with(rect);
            let over = pointer.is_hovered(target);
            let down = pointer.is_pressed(target);
            if target == Target::PlayPause {
                // The one that matters is a button of its own.
                let much = if !active { 0.25 } else if down { 0.76 } else if over { 1.0 } else { 0.94 };
                self.card(rect, 23.0, much);
                let glyph = if self.facts.media.playing { Glyph::Pause } else { Glyph::Play };
                // A triangle's weight is left of its middle.
                let nudge = if self.facts.media.playing { 0.0 } else { 1.0 };
                let inverse = Ink::new(!self.ink.light, accent).at(1.0);
                self.glyph(glyph, rect.center_x() + nudge, rect.center_y(), 25.0, inverse);
                continue;
            }
            if down {
                self.card(rect, 23.0, 0.24);
            } else if over {
                self.card(rect, 23.0, 0.14);
            }
            let glyph = if target == Target::Previous { Glyph::Previous } else { Glyph::Next };
            let much = if active { 1.0 } else { 0.35 };
            self.glyph(glyph, rect.center_x(), rect.center_y(), 25.0, self.ink.at(much));
        }
    }

    /// How far what plays is, when the player tells.
    /// The button for the words of the song, and the words under the player.
    fn lyrics_page(&mut self, over: bool, down: bool) {
        let button = lyrics_button(self.at.size);
        self.with(button);
        let on = self.facts.lyrics.is_some();
        if on || over || down {
            let a = if down { 0.28 } else if on { 0.2 } else { 0.12 };
            self.card(button, 13.0, a);
        }
        let much = if on { 1.0 } else if over { 0.85 } else { 0.55 };
        self.glyph(Glyph::Words, button.center_x(), button.center_y(), 20.0, self.ink.at(much));

        let room = lyrics_room(self.at.size);
        if room.height < LYRIC_ROW {
            return;
        }
        self.with(room);
        let say = match &self.facts.lyrics {
            Some(Found::Words(_)) => {
                self.lyrics(room, LYRIC_ROW, false);
                return;
            }
            Some(Found::Looking) => self.t.island_lyrics_search,
            Some(Found::Nothing) => self.t.island_no_lyrics,
            Some(Found::Unreachable) => self.t.island_lyrics_offline,
            None => return,
        };
        self.centered(say, room, false, 14.0, 0.55);
    }

    /// The lines around the one that is sung, `apart` from each other, as far as `room` goes: one
    /// alone in the small island, or with the last and the next beside it.
    fn lyrics(&mut self, room: RectF, apart: f32, alone: bool) {
        let Some(words) = self.facts.lyrics.as_ref().and_then(Found::words).cloned() else {
            return;
        };
        let (row, at) = (self.facts.lyric_row, self.facts.sung_at);
        let around = (row - 2.0).floor().max(0.0) as usize..(row + 3.0).max(0.0) as usize;
        for (i, line) in words.lines.iter().enumerate().take(around.end).skip(around.start) {
            let off = i as f32 - row;
            let much = if alone {
                (1.0 - off.abs() * 1.25).max(0.0) * self.facts.lyric_there
            } else if off.abs() < 1.0 {
                1.0 - off.abs() * 0.5
            } else {
                (0.5 - (off.abs() - 1.0) * 0.9).max(0.0)
            };
            if much < 0.02 {
                continue;
            }
            let place = RectF { y: room.y + off * apart, ..room };
            self.lyric(&line.text, line.sung(at), place, room, much, alone);
        }
    }

    /// One line, painted as far as it is sung. What does not fit goes by as it is sung.
    fn lyric(&mut self, line: &str, sung: f32, place: RectF, room: RectF, much: f32, alone: bool) {
        let face = FontFace::Semibold;
        let size = self.px(if alone { LYRIC.1 } else { LYRIC.0 });
        let (place, room) = (self.at.rect(place), self.at.rect(room));
        let wide = self.text.measure_width(line, face, size);
        let mut chars = line.chars();
        let before: String = chars.by_ref().take(sung as usize).collect();
        let next = chars.next().map_or(0.0, |ch| {
            self.text.measure_width(ch.encode_utf8(&mut [0; 4]), face, size)
        });
        let painted = self.text.measure_width(&before, face, size) + next * sung.fract();
        let x = if wide > room.width {
            place.x - (painted - room.width * 0.45).clamp(0.0, wide - room.width)
        } else if alone {
            place.x + (room.width - wide) * 0.5
        } else {
            place.x
        };
        let mut canvas = self.canvas.with_clip(ClipRect::from_rect_f(room));
        let line_at = RectF { x, width: wide + size, ..place };
        let mut draw_part = |from: f32, to: f32, part: f32| {
            let on = ClipRect::from_rect_f(RectF { x: from, width: to - from, ..room });
            if to - from >= 1.0 && part > 0.01 {
                let mut canvas = canvas.with_clip(on);
                let ink = self.ink.at(part * much);
                self.text.draw_text_in_rect(&mut canvas, line, line_at, face, size, ink);
            }
        };
        // Where it goes on past an edge it fades out there.
        let fade = (size * 0.22).round().max(1.0);
        let goes_on = [x < room.x - 0.5, x + wide > room.right() + 0.5];
        let mut draw = |from: f32, to: f32, part: f32| {
            let (mut left, mut right) = (from, to);
            for i in 0..5 {
                let (near, much) = (fade * i as f32, (i as f32 + 0.5) / 5.0);
                if goes_on[0] {
                    let (start, end) = (room.x + near, room.x + near + fade);
                    draw_part(start.max(from), end.min(to), part * much);
                    left = left.max(end);
                }
                if goes_on[1] {
                    let (start, end) = (room.right() - near - fade, room.right() - near);
                    draw_part(start.max(from), end.min(to), part * much);
                    right = right.min(start);
                }
            }
            draw_part(left, right, part);
        };
        draw(room.x, room.right(), 0.36);
        if sung <= 0.0 {
            return;
        }
        if painted >= wide - 0.5 {
            draw(room.x, room.right(), 1.0);
            return;
        }
        // It ends softly: the last of it in steps, each fainter.
        const STEPS: i32 = 6;
        let step = (size * 0.14).round().max(1.0);
        let end = (x + painted + step * STEPS as f32 * 0.5).round();
        let soft = end - step * STEPS as f32;
        draw(room.x, soft.max(room.x), 1.0);
        for i in 0..STEPS {
            let from = (soft + step * i as f32).max(room.x);
            let to = (soft + step * (i + 1) as f32).min(room.right());
            draw(from, to, 1.0 - (i as f32 + 0.5) / STEPS as f32);
        }
    }

    fn time_line(&mut self, over: bool) {
        let Some((timeline, now)) = self.facts.timeline else {
            return;
        };
        let at = timeline.at(now);
        let line = time_line(self.at.size);
        let tall = if over { 7.0 } else { 5.0 };
        let track = RectF { y: line.center_y() - tall * 0.5, height: tall, ..line };
        self.level(at / timeline.length, track);
        let row = RectF { height: line.height, ..line };
        let left = RectF { x: EDGE, width: 54.0, ..row };
        self.words(&minutes(at), left, true, 11.5, 0.62);
        let right = RectF { x: line.right() + 4.0, width: 54.0, ..row };
        self.right(&minutes(timeline.length), right, true, 11.5, 0.62);
    }

    fn clips(&mut self, pointer: PointerState) {
        let (w, h) = self.at.size;
        let none = RectF::new(EDGE, PAGE_TOP, w - 2.0 * EDGE, h - PAGE_TOP - EDGE);
        self.with(none);
        if self.facts.clips.is_empty() {
            self.centered(self.t.island_nothing_copied, none, false, 13.5, 0.6);
        }
        let link_accent = self.ink.tokens.blue;
        for (i, clip) in self.facts.clips.iter().take(CLIPS).enumerate() {
            let row = clip_row(i, w);
            self.with(row);
            let card_a = if pointer.is_pressed(Target::Clip(i)) {
                0.28
            } else if pointer.is_hovered(Target::Clip(i)) {
                0.2
            } else {
                0.1
            };
            self.card(row, 14.0, card_a);
            // What kind of thing it is, at a glance: a colour is itself.
            let badge = RectF::new(row.x + 7.0, row.y + 7.0, 26.0, 26.0);
            let link = clip.starts_with("http://") || clip.starts_with("https://");
            let color = swatch(clip).unwrap_or(if link { link_accent } else { 0xFF_77787E });
            let rect = self.at.rect(badge);
            self.canvas.fill_rounded_rect(rect, 8.0 * self.at.scale, color);
            if swatch(clip).is_none() {
                self.glyph(Glyph::Copy, badge.center_x(), badge.center_y(), 16.0, 0xFF_FFFFFF);
            }
            let words = RectF::new(badge.right() + 11.0, row.y, row.right() - badge.right() - 25.0, row.height);
            self.words(clip, words, false, 13.5, 1.0);
        }
    }

    fn system(&mut self) {
        let (w, h) = self.at.size;
        let wide = (w - 2.0 * EDGE - 2.0 * GAP) / 3.0;
        let stats = &self.facts.stats.shown;
        let parts = [
            (self.t.island_cpu, stats.cpu, GREEN),
            (self.t.island_memory, stats.memory, BLUE),
            (self.t.island_video, stats.video, ORANGE),
        ];
        let foot = 24.0;
        for (i, (name, value, color)) in parts.into_iter().enumerate() {
            let x = EDGE + i as f32 * (wide + GAP);
            let card = RectF::new(x, PAGE_TOP, wide, h - PAGE_TOP - foot - 12.0);
            self.with(card);
            self.card(card, CARD, 0.1);
            let middle = (card.center_x(), card.y + 44.0);
            self.ring(middle, 29.0, 7.5, value, color);
            let inside = RectF::new(middle.0 - 26.0, middle.1 - 13.0, 52.0, 26.0);
            self.centered(&self.share(value), inside, true, 15.0, 1.0);
            let under = RectF::new(card.x + 6.0, card.y + 81.0, card.width - 12.0, 16.0);
            self.centered(name, under, true, 12.0, 0.7);
            let past = self.facts.stats.history[i].clone();
            let top = under.bottom() + 1.0;
            let line = RectF::new(card.x + 18.0, top, card.width - 36.0, card.bottom() - top - 8.0);
            self.graph(&past, line, color);
        }
        let line = RectF::new(EDGE + 6.0, h - foot - 5.0, w - 2.0 * EDGE - 12.0, 18.0);
        self.with(line);
        self.words(&format!("\u{2193} {}", speed(self.facts.stats.shown.down)), line, true, 12.0, 0.65);
        self.right(&format!("\u{2191} {}", speed(self.facts.stats.shown.up)), line, true, 12.0, 0.65);
    }

    /// How much of it is in use, once that is known.
    fn share(&self, value: f32) -> String {
        if self.facts.stats.known() { percent(value) } else { "–".into() }
    }

    /// The past of a share, the last at the right, where it comes in as the others move on.
    fn graph(&mut self, past: &[f32], r: RectF, color: u32) {
        if past.len() < 2 || r.width < 8.0 || r.height < 4.0 {
            return;
        }
        let color = self.ink.tint(color);
        let rect = self.at.rect(r);
        let stroke = 1.5 * self.at.scale;
        let inside = rect.height - stroke;
        // The first readings share the room there is, rather than huddle at its end.
        let there = past.len() as f32 - self.facts.stats.coming;
        let step = rect.width / (there.clamp(12.0, HISTORY as f32) - 1.0);
        let first = rect.right() - step * (there - 1.0);
        // How high it is at `x`, between the two readings around it.
        let level = |x: f32| {
            let at = ((x - first) / step).clamp(0.0, (past.len() - 1) as f32);
            let before = (at as usize).min(past.len() - 2);
            let part = at - before as f32;
            let part = part * part * (3.0 - 2.0 * part);
            let value = past[before] + (past[before + 1] - past[before]) * part;
            (rect.bottom() - stroke * 0.5 - value.clamp(0.0, 1.0) * inside, past[before + 1] - past[before])
        };
        let drawn = RectF::new(first.max(rect.x), rect.y, rect.right() - first.max(rect.x), rect.height);
        self.canvas.fill_sdf(drawn, with_alpha(color, 0.22), |x, y| level(x).0 - y);
        self.canvas.fill_sdf(drawn, color, |x, y| {
            let (line, rise) = level(x);
            // Along a steep part the line is nearer than straight above.
            let slope = 1.5 * rise * inside / step;
            (y - line).abs() / slope.hypot(1.0) - stroke * 0.5
        });
    }
}

/// The colour `text` is the name of: `#3D7BFF`.
fn swatch(text: &str) -> Option<u32> {
    let digits = text.trim().strip_prefix('#').filter(|digits| digits.len() == 6)?;
    u32::from_str_radix(digits, 16).ok().map(|rgb| 0xFF00_0000 | rgb)
}

/// Draws `bitmap` over `rect` with round corners. What is under it stays in the corners.
fn blit_rounded(canvas: &mut Canvas<'_>, bitmap: &IconBitmap, rect: RectF, radius: f32) {
    picture(canvas, Ok(bitmap), rect, radius, |_| 1.0);
}

/// A bitmap, or a colour with light falling on it from above, over `rect` with round corners, as
/// bright as `shade` has it from its top (0) to its foot (1).
fn picture(
    canvas: &mut Canvas<'_>,
    of: Result<&IconBitmap, u32>,
    rect: RectF,
    radius: f32,
    shade: impl Fn(f32) -> f32,
) {
    // A pixel around it, as it is put on whole ones.
    if !canvas.is_visible(RectF::new(rect.x - 1.0, rect.y - 1.0, rect.width + 2.0, rect.height + 2.0)) {
        return;
    }
    let (w, h) = (rect.width.round().max(1.0) as usize, rect.height.round().max(1.0) as usize);
    let mut picture = vec![0u32; w * h];
    let scaled = |px: u32, much: f32| {
        let part = |shift: u32| {
            (((px >> shift) & 0xFF) as f32 * much).round().min(255.0) as u32 * (1 << shift)
        };
        (px & 0xFF00_0000) | part(16) | part(8) | part(0)
    };
    match of {
        Ok(bitmap) => {
            let whole = RectF::new(0.0, 0.0, w as f32, h as f32);
            Canvas::new(&mut picture, w, h).blit_bitmap(bitmap, whole, 1.0);
        }
        Err(color) => {
            for (y, row) in picture.chunks_exact_mut(w).enumerate() {
                row.fill(scaled(0xFF00_0000 | color, 1.0 - 0.45 * y as f32 / h as f32));
            }
        }
    }
    let (left, top) = (rect.x.round() as i32, rect.y.round() as i32);
    let half = (w as f32 * 0.5, h as f32 * 0.5);
    let radius = radius.min(half.0).min(half.1);
    for (y, row) in picture.chunks_exact(w).enumerate() {
        let much = shade((y as f32 + 0.5) / h as f32);
        for (x, &px) in row.iter().enumerate() {
            let from = (x as f32 + 0.5 - half.0, y as f32 + 0.5 - half.1);
            let d = crate::menu_bar_icons::sd_rounded_box(from.0, from.1, half.0, half.1, radius);
            let cover = (0.5 - d).clamp(0.0, 1.0);
            if cover > 0.0 {
                let px = if much == 1.0 { px } else { scaled(px, much) };
                let part = |shift: u32| {
                    ((((px >> shift) & 0xFF) as f32 * cover).round() as u32) << shift
                };
                let faded = part(24) | part(16) | part(8) | part(0);
                canvas.blend_pixel(left + x as i32, top + y as i32, faded);
            }
        }
    }
}

/// The colour a cover is remembered by: its most vivid, light enough to be seen on black.
pub(super) fn cover_color(cover: &IconBitmap) -> Option<u32> {
    let mut sum = [0.0f32; 3];
    let mut taken = 0.0;
    for px in cover.bgra_premul.iter().step_by(7) {
        let [r, g, b] = [16, 8, 0].map(|shift| ((px >> shift) & 0xFF) as f32 / 255.0);
        let (most, least) = (r.max(g).max(b), r.min(g).min(b));
        // Vivid ones count, and next to nothing else.
        let much = ((most - least) * most).powi(2) + 0.0005;
        for (sum, part) in sum.iter_mut().zip([r, g, b]) {
            *sum += part * much;
        }
        taken += much;
    }
    (taken > 0.0).then(|| {
        let mean = sum.map(|part| part / taken);
        let most = mean.iter().copied().fold(0.05, f32::max);
        let lift = (0.92 / most).max(1.0);
        mean.iter().fold(0xFF, |argb, part| {
            (argb << 8) | ((part * lift).min(1.0) * 255.0).round() as u32
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::files::Brought;
    use super::super::stats::Stats;
    use shell_core::{Lyrics, Song};
    use shell_core::{Island, IslandLists, Language, ui_strings};
    use shell_ports::FontSourcePort;

    fn island() -> Island {
        let mut island = Island::new(IslandPreferences { enabled: true, ..Default::default() });
        island.set_lists(IslandLists { clips: 4, files: 5, agenda: 4 });
        island.set_lyrics(true, Some(150.0));
        island
    }

    fn views() -> Vec<IslandView> {
        let news = [
            IslandNews::Volume,
            IslandNews::Brightness,
            IslandNews::Output,
            IslandNews::Copied,
            IslandNews::Dropped,
            IslandNews::Notice,
        ];
        let resting = [IslandView::Clock, IslandView::System, IslandView::Music, IslandView::Timer];
        news.map(IslandView::News)
            .into_iter()
            .chain(resting)
            .chain(IslandTab::ALL.map(IslandView::Open))
            .collect()
    }

    fn facts() -> Facts {
        let line = AgendaLine {
            kind: AgendaKind::Event,
            title: "A meeting with a name far longer than there is room for on its line".into(),
            when: "15:00 – 15:30".into(),
            lead: "1h 15m".into(),
            color: Some(0xFF8800),
        };
        let mut files = Tray::default();
        files.take(Brought::Files(vec!["C:\\nowhere at all\\a file with a long name.txt".into()]));
        files.take(Brought::Text("a text that is dropped, longer than its place".into()));
        files.take(Brought::Text("https://example.com/somewhere/far/away".into()));
        let mut stats = Gauges::default();
        stats.take(Stats { cpu: 0.5, ..Default::default() }, std::time::Instant::now(), false);
        stats.history = [vec![0.2, 0.9, 0.4], vec![0.5; HISTORY + 1], vec![0.0, 1.0]];
        stats.coming = 0.4;
        let words = r#"[{"trackName":"A","artistName":"B","duration":9,"syncedLyrics":
            "[00:01.00] The first of them\n[00:03.00] One that is a good deal longer than there is room for, so that it goes by while it is sung\n[00:05.00] The last"}]"#
            .replace("\n            ", " ");
        let song = Song { title: "A".into(), artist: "B".into(), length: 9.0 };
        let words = Lyrics::find(&words, &song).expect("words");
        Facts {
            lyrics: Some(Found::Words(words.into())),
            sung_at: 3.9,
            lyric_row: 0.8,
            lyric_there: 1.0,
            media: MediaPlaybackState {
                active: true,
                playing: true,
                title: "A song whose name does not fit anywhere at all, not even here".into(),
                artist: "Someone".into(),
                thumbnail: Some(IconBitmap::new(8, 8, vec![0xFF_20_60_C0; 64])),
            },
            soon: Some(MenuBarLivePill {
                kind: MenuBarLiveKind::TimerRunning,
                label: "04:32".into(),
                accent_rgb: None,
            }),
            agenda: vec![line; 4],
            clock: "12:46".into(),
            volume: 62,
            brightness: 100,
            clips: vec!["something copied that is quite long, longer than its row is".into(); 4],
            stats,
            beat: [0.2, 0.5, 0.8, 1.0],
            files,
            output: "Headphones (with a very long name that Windows made up)".into(),
            notice: Some(Notice {
                id: 1,
                app: "Messages".into(),
                app_id: String::new(),
                title: "Ana".into(),
                body: "Shall we play tonight? There are four of us already, come along".into(),
                icon: None,
            }),
            ..Default::default()
        }
    }

    #[test]
    fn every_view_is_drawn_and_stays_within_the_island() {
        let fonts = crate::finder_fonts::Win32FontSource.load_ui_fonts();
        let mut painter = Painter { text: TextEngine::from_system_fonts(&fonts) };
        let (island, facts) = (island(), facts());
        let tabs: Vec<_> = island.tabs().collect();
        for view in views() {
            for light in [true, false] {
                let size = island.size_of(view);
                let (w, h) = (size.0 as usize + 40, size.1 as usize + 40);
                let mut pixels = vec![0u32; w * h];
                let at = Place { x: 20.0, y: 20.0, scale: 1.0, size };
                painter.paint(
                    &mut Canvas::new(&mut pixels, w, h),
                    view,
                    at,
                    &facts,
                    Ink::new(light, 0xFF_007AFF),
                    ui_strings(Language::PtBr),
                    (&tabs, island.prefs(), PointerState::default()),
                    Page::rests((0.0, 0.0)),
                );
                assert!(pixels.iter().filter(|px| **px != 0).count() > 60, "{view:?} is empty");
                let out = pixels.iter().enumerate().any(|(i, px)| {
                    let (x, y) = (i % w, i / w);
                    // The light around a cover goes as far as the island, which cuts it.
                    px >> 24 > 130 && !((20..w - 20).contains(&x) && (20..h - 20).contains(&y))
                });
                assert!(!out, "{view:?} goes past its edges");
            }
        }
    }

    #[test]
    fn drawing_only_what_moves_leaves_it_as_drawing_it_all() {
        let mut painter = Painter {
            text: TextEngine::from_system_fonts(&crate::Win32FontSource.load_ui_fonts()),
        };
        let (mut island, mut before) = (island(), facts());
        let now = std::time::Instant::now();
        let time = |at| Some((MediaTimeline { at, length: 200.0, read: now, playing: false }, now));
        before.timeline = time(59.0);
        let mut after = Facts { timeline: time(130.0), ..before.clone() };
        (after.beat, after.sung_at, after.lyric_row) = ([0.9, 0.3, 0.6, 0.2], 4.4, 0.95);
        for view in [IslandView::Music, IslandView::Open(IslandTab::Music)] {
            for wide in [None, Some(150.0)] {
                island.set_lyrics(wide.is_some(), wide);
                let size = island.size_of(view);
                let (scale, tabs) = (1.35, island.tabs().collect::<Vec<_>>());
                let (w, h) = ((size.0 * scale) as usize + 9, (size.1 * scale) as usize + 5);
                let at = Place { x: 4.3, y: 2.0, scale, size };
                let mut paint = |pixels: &mut Vec<u32>, facts: &Facts, on: ClipRect| {
                    let mut whole = Canvas::new(pixels, w, h);
                    let t = ui_strings(Language::EnUs);
                    let open = (&tabs[..], island.prefs(), PointerState::default());
                    let page = Page::rests((0.0, 0.0));
                    painter.paint(&mut whole.with_clip(on), view, at, facts, Ink::new(true, 0xFF_007AFF), t, open, page);
                };
                let all = ClipRect::from_size(w, h);
                let (mut whole, mut parts) = (vec![0; w * h], vec![0; w * h]);
                paint(&mut whole, &after, all);
                paint(&mut parts, &before, all);
                assert!(whole != parts, "{view:?}: something moved");
                for part in moving(view, size, true) {
                    let on = at.pixels(part).intersect(all);
                    for y in on.y0..on.y1 {
                        parts[y as usize * w..][on.x0 as usize..on.x1 as usize].fill(0);
                    }
                    paint(&mut parts, &after, on);
                }
                let wrong = whole.iter().zip(&parts).position(|(one, other)| one != other);
                assert_eq!(wrong.map(|i| (i % w, i / w)), None, "{view:?} {wide:?}");
            }
        }
    }

    #[test]
    fn what_can_be_pressed_is_on_the_island_and_each_is_found_in_its_place() {
        let island = island();
        let tabs: Vec<_> = island.tabs().collect();
        for view in views() {
            let size = island.size_of(view);
            let targets = targets(view, size, &tabs, island.prefs(), (4, 5));
            let pressable = view.is_open() || view == IslandView::News(IslandNews::Notice);
            assert_eq!(!targets.is_empty(), pressable, "{view:?}");
            for (i, (target, rect)) in targets.iter().enumerate() {
                // Two that were the same would light up together.
                assert!(targets[..i].iter().all(|(other, _)| other != target), "{view:?} {target:?} twice");
                assert!(rect.x >= 0.0 && rect.right() <= size.0, "{view:?} {target:?}");
                assert!(rect.y >= 0.0 && rect.bottom() <= size.1, "{view:?} {target:?}");
                let (x, y) = match target {
                    // Its button to take it out is in its corner.
                    Target::File(_) => (rect.x + 4.0, rect.bottom() - 4.0),
                    _ => (rect.center_x(), rect.center_y()),
                };
                let found = targets.iter().find(|(_, rect)| rect.contains(x, y)).unwrap();
                assert_eq!(found.0, *target, "{view:?}");
            }
        }
    }

    #[test]
    fn a_first_page_with_few_modules_fills_its_room_and_with_none_is_empty() {
        let mut prefs = IslandPreferences { enabled: true, ..Default::default() };
        let size = island().size_of(IslandView::Open(IslandTab::Home));
        assert_eq!(cards(&prefs, size).len(), 5);
        for module in IslandModule::ALL {
            if module != IslandModule::Files {
                prefs.toggle(module);
            }
        }
        let [(module, rect)] = cards(&prefs, size)[..] else { panic!("one card") };
        assert_eq!((module, rect.width), (IslandModule::Files, size.0 - 2.0 * EDGE));
        prefs.toggle(IslandModule::Files);
        assert!(cards(&prefs, size).is_empty());
    }

    #[test]
    fn a_cover_is_remembered_by_its_vivid_part_and_time_reads_as_time() {
        let mut pixels = vec![0xFF_40_40_40; 400];
        pixels[..60].fill(0xFF_A0_10_10);
        let color = cover_color(&IconBitmap::new(20, 20, pixels)).unwrap();
        let [r, g, b] = [16, 8, 0].map(|shift| (color >> shift) & 0xFF);
        assert!(r > 200 && g < 110 && b < 110, "{color:08X}");
        assert_eq!((minutes(0.0), minutes(188.4), minutes(36000.0)), ("0:00".into(), "3:08".into(), "10:00:00".into()));
        assert_eq!((along_time(0.0, (430.0, 238.0)), along_time(999.0, (430.0, 238.0))), (0.0, 1.0));
    }

    #[test]
    fn the_page_that_comes_never_lies_over_the_one_it_pushes_out() {
        for from in [1.0, -1.0] {
            for left in [1.0, 0.7, 0.3, 0.0] {
                let slide = IslandSlide { pushes: IslandTab::Home, from, left };
                let (goes, comes) = (Page::goes(slide), Page::comes(slide, (0.0, 0.0)));
                // Where they meet: the last of the one that goes and the first that comes.
                let (last, first) = if from > 0.0 { (1.0, 0.0) } else { (0.0, 1.0) };
                let gap = (comes.drift(first) - goes.drift(last)) * from;
                assert!((gap - ISLAND_TRAVEL).abs() < 0.01, "{from} {left}: {gap}");
                assert!(comes.drift(last) * from >= comes.drift(first) * from, "the rest behind it");
                assert!(goes.drift(first) * from <= goes.drift(last) * from, "what is ahead is gone");
            }
            let there = IslandSlide { pushes: IslandTab::Home, from, left: 0.0 };
            assert_eq!(Page::comes(there, (0.0, 0.0)).drift(0.5), 0.0);
        }
        assert_eq!(Page::rests((0.0, 0.0)).drift(0.3), 0.0);

        // The tabs go along with both edges of the island, and are at rest where the page has them.
        let at = Place { x: 100.0, y: 0.0, scale: 2.0, size: (430.0, 238.0) };
        let over = |wide| Page::rests((0.0, 0.0)).on(wide).over(at);
        assert_eq!((over(None).x, over(None).size.0), (100.0, 430.0));
        let wider = over(Some(500.0));
        assert_eq!((wider.x, wider.x + wider.size.0 * 2.0), (30.0, 1030.0));
    }

    #[test]
    fn a_colour_that_was_copied_is_known_as_one() {
        assert_eq!(swatch("#3D7BFF"), Some(0xFF_3D7BFF));
        assert_eq!((swatch("#3D7BF"), swatch("3D7BFF"), swatch("#zzzzzz")), (None, None, None));
    }

    #[test]
    fn notice_buttons_reflect_accent_color_and_pressed_state() {
        let mut painter = Painter {
            text: TextEngine::from_system_fonts(&crate::Win32FontSource.load_ui_fonts()),
        };
        let island = island();
        let facts = facts();
        let view = IslandView::News(IslandNews::Notice);
        let size = island.size_of(view);
        let (w, h) = (size.0 as usize + 20, size.1 as usize + 20);
        let at = Place { x: 10.0, y: 10.0, scale: 1.0, size };
        let tabs: Vec<_> = island.tabs().collect();
        let t = ui_strings(Language::EnUs);
        let paint_with = |painter: &mut Painter, accent: u32, pointer: PointerState| {
            let mut pixels = vec![0u32; w * h];
            painter.paint(
                &mut Canvas::new(&mut pixels, w, h),
                view,
                at,
                &facts,
                Ink::new(true, accent),
                t,
                (&tabs, island.prefs(), pointer),
                Page::rests((0.0, 0.0)),
            );
            pixels
        };
        let blue_rest = paint_with(&mut painter, 0xFF_007AFF, PointerState::default());
        let purple_rest = paint_with(&mut painter, 0xFF_AF52DE, PointerState::default());
        let purple_pressed = paint_with(
            &mut painter,
            0xFF_AF52DE,
            PointerState {
                hovered: Some(Target::OpenNotice),
                pressed: Some(Target::OpenNotice),
            },
        );
        assert_ne!(blue_rest, purple_rest, "notice accent button must respect AccentColor");
        assert_ne!(purple_rest, purple_pressed, "pressed notice button must render distinct state");
    }
}
