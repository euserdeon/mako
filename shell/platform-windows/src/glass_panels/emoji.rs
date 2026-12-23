//! The emoji picker, as macOS has it: a small card of glass whose arrow is on the pointer, with
//! every emoji, a search and a row of buttons for the groups. The one picked is typed where the
//! cursor was (`crate::emoji`). Sizes, colours and times were measured on macOS 26, in points.

use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use shell_core::{
    EmojiGroup, EmojiHabits, SettingsPage, SkinTone, emoji_at, emoji_names, emoji_symbols, emojis,
    find_emojis,
};

use super::*;
use crate::app_kit::input::system_prefers_reduced_motion;
use crate::emoji::{
    EmojiPictures, Face, OnScreen, Picture, chevron, draw_ahead, group_marks, load_habits,
    official_name, pack, save_habits,
};
use crate::tracker::spawn_open_settings_page;

mod blur;
mod moves;
mod place;
mod scene;

use blur::Blur;
use moves::{Aims, Moves, Why, step_px};
use place::{Arrow, Side, place, pointer_box};
use scene::{BOTTOM, TOP};

const WIDTH: f32 = 320.0;
const HEIGHT: f32 = 444.0;
const RADIUS: f32 = 21.0;

const FIELD: [f32; 4] = [10.0, 11.0, 300.5, 26.5];
/// Where the query starts, and the middle of the button that clears it.
const QUERY_X: f32 = 37.5;
const CLEAR_X: f32 = 298.5;
const CLEAR: [f32; 4] = [CLEAR_X - 10.0, 14.25, 20.0, 20.0];
/// The cells can be picked from under the field to over the buttons.
const CELLS: [f32; 2] = [43.0, 408.0];
/// The last row goes no further up than this.
const REST: f32 = 405.0;
const SYMBOLS_REST: f32 = 392.0;
/// A face, in the square its picture is.
const FACE: f32 = 30.0;
const PICTURE: f32 = 36.0;
/// The type of the characters that are no emoji.
const SYMBOL: f32 = 25.0;
/// How large the type of a button's character is.
const MARK: f32 = 15.0;
/// The scroll bar's track.
const TRACK: [f32; 4] = [306.0, 58.0, 11.0, 344.0];
const THUMB: f32 = 20.0;
/// The middle of the row of buttons, the first and the last of them, and a button.
const BAR_Y: f32 = 424.6;
const BAR_X: [f32; 2] = [22.0, 300.5];
const BUTTON: [f32; 2] = [27.5, 20.0];
/// The second page's: the way back, the groups' and the last one.
const MORE_BAR_X: [f32; 7] = [19.5, 45.0, 77.0, 109.0, 141.0, 172.75, 300.5];
/// The skin tones: their capsule from the card's left, how high its middle is over the emoji's, and
/// where each one is in it.
const TONES: [f32; 3] = [-1.0, 322.0, 48.0];
const TONES_UP: f32 = 51.0;
const TONE_X: [f32; 6] = [30.0, 98.5, 147.0, 195.0, 243.0, 291.0];
/// How long an emoji is held for its tones, and the pointer rests for a name, in milliseconds.
const HOLD_MS: u32 = 200;
const REST_MS: u32 = 900;
/// How long the card takes to go, and how small it is by then.
const CLOSING: f32 = 0.25;
const SMALLEST: f32 = 0.05;
/// One line of the wheel.
const WHEEL_LINE: f32 = 34.0;
/// How far the window goes past the card: for its shadow, a name, and the arrow.
const PAD: f32 = 32.0;
const ARROW_PAD: f32 = 40.0;

/// What a run of cells is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Recent,
    Group(EmojiGroup),
    /// One of `emoji_symbols()`.
    Symbols(usize),
    Found,
}

/// How the cells of a run stand.
struct Grid {
    columns: usize,
    /// From one cell to the next.
    pitch: (f32, f32),
    first_x: f32,
    /// From the top of the card to the first row, once its button was pressed.
    inset: f32,
    /// Under the last row, before the next run.
    gap: f32,
    /// The shade under a chosen one.
    pill: (f32, f32),
}

impl Grid {
    /// Of emojis, a row every `pitch`.
    const fn six(pitch: f32, inset: f32, gap: f32) -> Self {
        Self {
            columns: 6,
            pitch: (48.0, pitch),
            first_x: 36.0,
            inset,
            gap,
            pill: (56.0, 42.0),
        }
    }
}

impl Kind {
    const fn grid(self) -> Grid {
        match self {
            Self::Recent => Grid::six(50.0, 59.0, 25.0),
            Self::Found => Grid::six(50.0, 50.5, 0.0),
            Self::Group(_) => Grid::six(42.0, 56.0, 28.0),
            Self::Symbols(_) => Grid {
                columns: 8,
                pitch: (37.0, 36.0),
                first_x: 30.0,
                inset: 55.0,
                gap: 21.0,
                pill: (42.0, 36.0),
            },
        }
    }
}

/// A run of cells, whose first row is at `y` before any scrolling, in pixels.
#[derive(Clone, Copy, Debug)]
struct Part {
    kind: Kind,
    first: usize,
    count: usize,
    y: f32,
}

/// A cell: which of `emojis()`, when it is one, and what it types.
struct Cell {
    at: Option<usize>,
    text: String,
}

/// What a click is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    Field,
    Clear,
    Cell(usize),
    Thumb,
    /// The scroll bar over its thumb, or under it.
    Track {
        down: bool,
    },
    Button(usize),
    Tone(usize),
}

/// What a button of the row is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Button {
    Go(Kind),
    More,
    Back,
    Settings,
}

/// What the clock was set for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Due {
    Name,
    Tones(usize),
}

/// The skins of the emoji of a cell, over it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Tones {
    cell: usize,
    /// The one reached with the keyboard.
    at: Option<usize>,
}

/// The name of what the pointer rests on.
struct Name {
    of: Spot,
    text: String,
    /// Where the pointer was.
    at: (f32, f32),
    /// How wide the text is, once it was drawn.
    wide: f32,
}

/// Where one was when the picker closed: the run at the top, and how far down it, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Left {
    kind: Kind,
    down: f32,
}

static LEFT: Mutex<Option<Left>> = Mutex::new(None);

pub(super) struct EmojiPanel<'a> {
    lang: Language,
    scale: f32,
    dark: bool,
    /// Where the card goes and its arrow is, when it is known where the pointer is.
    origin: Option<((i32, i32), Arrow)>,
    query: TextField,
    /// Where each place between the query's characters is, from its start.
    query_xs: Vec<f32>,
    habits: EmojiHabits,
    /// Those used last, in the order they had when the panel opened.
    recent: Vec<String>,
    /// The emojis' font: Google's, or Windows' own.
    face: Face,
    emojis: Option<EmojiPictures>,
    symbols: Option<EmojiPictures>,
    /// The drawings on the buttons, and those of the way back and there.
    marks: Arc<[Vec<u8>]>,
    arrows: [Vec<u8>; 2],
    /// The window to wake when there are new pictures; 0 before there is one.
    wake: Arc<AtomicIsize>,
    /// The second page, of the characters that are no emoji.
    more: bool,
    cells: Vec<Cell>,
    parts: Vec<Part>,
    /// The cells whose pictures were asked for, where the page is and where it goes, and those on the card that still had none.
    asked: Option<[(usize, usize); 2]>,
    missing: Vec<usize>,
    scroll: Spring,
    /// The cell reached with the keyboard, or the first of the group just gone to.
    active: Option<usize>,
    /// The button that has the keyboard; the field and the cells have it otherwise.
    button: Option<usize>,
    pressed: Option<Spot>,
    /// Where the scroll and the pointer were when it took hold of the thumb.
    held: (f32, f32),
    tones: Option<Tones>,
    /// What the pointer is on, and where it is.
    pointed: Option<(Spot, (f32, f32))>,
    name: Option<Name>,
    due: Option<Due>,
    /// To set the clock to, once.
    alarm: Option<u32>,
    /// To type, and what types it as soon as the card starts to go; and what it was picked from.
    picked: Option<String>,
    picked_from: Option<Spot>,
    insert: &'a dyn Fn(String),
    asks_for_settings: bool,
    /// How long the card has been going, and how large it was then.
    going: Option<f32>,
    was: f32,
    moves: Moves,
    blur: Blur,
    /// When it was asked for, and how long it took to have all it opens with.
    asked_for: Instant,
    made_in: Duration,
}

impl<'a> EmojiPanel<'a> {
    fn new(
        (lang, scale, dark): (Language, f32, bool),
        origin: Option<((i32, i32), Arrow)>,
        habits: EmojiHabits,
        face: Face,
        left: Option<Left>,
        insert: &'a dyn Fn(String),
    ) -> Self {
        let asked_for = Instant::now();
        let scale = scale.clamp(1.0, 2.5);
        let mark = mark_side(scale);
        let mut panel = Self {
            lang,
            scale,
            dark,
            origin,
            query: TextField::new("", 60),
            query_xs: vec![0.0],
            recent: habits.recent.clone(),
            habits,
            face,
            emojis: None,
            symbols: None,
            marks: group_marks(mark, MARK * scale),
            arrows: [false, true].map(|right| chevron(mark, right)),
            wake: Arc::default(),
            more: matches!(
                left,
                Some(Left {
                    kind: Kind::Symbols(_),
                    ..
                })
            ),
            cells: Vec::new(),
            parts: Vec::new(),
            asked: None,
            missing: Vec::new(),
            scroll: Spring::at(0.0),
            active: None,
            button: None,
            pressed: None,
            held: (0.0, 0.0),
            tones: None,
            pointed: None,
            name: None,
            due: None,
            alarm: None,
            picked: None,
            picked_from: None,
            insert,
            asks_for_settings: false,
            going: None,
            was: 1.0,
            moves: Moves::new(system_prefers_reduced_motion() || cfg!(test)),
            blur: Blur::default(),
            asked_for,
            made_in: Duration::ZERO,
        };
        panel.open_pictures();
        // At first at the faces, with the recent ones over them.
        let left = left.unwrap_or(Left {
            kind: Kind::Group(EmojiGroup::ALL[0]),
            down: 0.0,
        });
        panel.jump_to(left.kind, left.down * scale);
        panel.made_in = asked_for.elapsed();
        panel
    }

    fn px(&self, points: f32) -> f32 {
        points * self.scale
    }

    fn rect(&self, [x, y, w, h]: [f32; 4]) -> UiRect {
        UiRect::new(self.px(x), self.px(y), self.px(w), self.px(h))
    }

    fn card(&self) -> (f32, f32) {
        (self.px(WIDTH).round(), self.px(HEIGHT).round())
    }

    // Pictures and what there is to show.

    fn open_pictures(&mut self) {
        let ink = if self.dark {
            (236, 238, 244)
        } else {
            (44, 50, 64)
        };
        let (faces, symbols) = (sizes(self.scale, FACE), sizes(self.scale, SYMBOL));
        let open = |face: Face, size: (u32, u32), ink: (u8, u8, u8)| {
            let wake = Arc::clone(&self.wake);
            EmojiPictures::new(face, size, ink, move || {
                let window = wake.load(Ordering::Acquire);
                if window != 0 {
                    PanelWake(window).wake();
                }
            })
        };
        // The old ones are put away before the new ones look for theirs.
        self.emojis = None;
        self.emojis = Some(open(self.face.clone(), faces, ink));
        self.symbols = None;
        if self.more {
            // In whatever colour the text is: only how much of it there is counts.
            self.symbols = Some(open(Face::Symbols, symbols, (0, 0, 0)));
        }
        self.list();
    }

    /// Lists the cells: those found, or all, group by group.
    fn list(&mut self) {
        let shows = |at: usize| {
            self.emojis
                .as_ref()
                .is_none_or(|pictures| pictures.shows(at))
        };
        let toned = |at: usize| Cell {
            at: Some(at),
            text: emojis()[at].text(self.habits.tone_of(&emojis()[at])),
        };
        let mut runs: Vec<(Kind, Vec<Cell>)> = Vec::new();
        if self.searching() {
            let found = find_emojis(self.query.text(), self.lang);
            runs.push((
                Kind::Found,
                found
                    .into_iter()
                    .filter(|&at| shows(at))
                    .map(toned)
                    .collect(),
            ));
        } else if self.more {
            for (i, group) in emoji_symbols().iter().enumerate() {
                let cells = group.iter().map(|text| Cell {
                    at: None,
                    text: (*text).to_string(),
                });
                runs.push((Kind::Symbols(i), cells.collect()));
            }
        } else {
            let last = self.recent.iter().filter_map(|text| {
                let (at, _) = emoji_at(text)?;
                shows(at).then(|| Cell {
                    at: Some(at),
                    text: text.clone(),
                })
            });
            runs.push((Kind::Recent, last.collect()));
            for group in EmojiGroup::ALL {
                let of = emojis()
                    .iter()
                    .enumerate()
                    .filter(|(_, emoji)| emoji.group == group);
                runs.push((
                    Kind::Group(group),
                    of.map(|(at, _)| at)
                        .filter(|&at| shows(at))
                        .map(toned)
                        .collect(),
                ));
            }
        }
        self.cells.clear();
        self.parts.clear();
        let mut y = 0.0;
        for (kind, cells) in runs.into_iter().filter(|(_, cells)| !cells.is_empty()) {
            let grid = kind.grid();
            if self.parts.is_empty() {
                y = self.px(grid.inset);
            }
            let (first, count) = (self.cells.len(), cells.len());
            self.parts.push(Part {
                kind,
                first,
                count,
                y,
            });
            y += self.px(count.div_ceil(grid.columns) as f32 * grid.pitch.1 + grid.gap);
            self.cells.extend(cells);
        }
        self.asked = None;
        self.missing.clear();
        self.moves.forget_cells();
        if !self.searching() {
            // The pages under this one are drawn before one is there.
            let emojis = self.cells.iter().filter(|cell| cell.at.is_some());
            if let Some(pictures) = &self.emojis {
                pictures.later(emojis.map(|cell| cell.text.clone()));
            }
        }
        self.active = self.active.filter(|&i| i < self.cells.len());
        self.scroll_at(self.scroll.target);
    }

    /// Lists the cells without those that are no longer to be: the one reached stays the one reached.
    fn list_again(&mut self) {
        let reached = self.active.map(|i| (i, self.cells[i].text.clone()));
        self.forget_pointer();
        self.tones = None;
        self.list();
        self.active = reached.and_then(|(i, text)| {
            let up_to = self.cells.len().min(i + 1);
            self.cells[..up_to].iter().rposition(|cell| cell.text == text)
        });
    }

    fn searching(&self) -> bool {
        !self.query.text().trim().is_empty()
    }

    /// Something else is looked for: from the top.
    fn look_again(&mut self) {
        self.active = None;
        self.forget_pointer();
        let before: Vec<(String, (f32, f32))> = self
            .seen(0.0)
            .filter_map(|i| {
                // One still on its way goes on from where it is; one yet to come out was not there.
                let r = self.cell(i)?;
                let come = self.moves.come((r.cx() / self.scale, r.cy() / self.scale));
                let there = || (come.ink > 0.5).then_some((0.0, 0.0));
                let on = self.moves.still(i).or_else(there)?;
                Some((self.cells[i].text.clone(), (r.x + on.0, r.y + on.1)))
            })
            .collect();
        self.scroll = Spring::at(0.0);
        self.list();
        self.moves.ripple_from((FIELD[0], FIELD[1]), Why::Found);
        let stayed = self.seen(0.0).filter_map(|i| {
            let (_, was) = before.iter().find(|(text, _)| *text == self.cells[i].text)?;
            let r = self.cell(i)?;
            Some((i, (was.0 - r.x, was.1 - r.y)))
        });
        self.moves.stay(stayed.collect());
    }

    // Where things are.

    fn field(&self) -> UiRect {
        self.rect(FIELD)
    }

    fn field_text(&self) -> UiRect {
        let field = self.field();
        let end = if self.query.is_empty() {
            FIELD[0] + FIELD[2] - 10.0
        } else {
            CLEAR_X - 10.0
        };
        UiRect::new(self.px(QUERY_X), field.y, self.px(end - QUERY_X), field.h)
    }

    fn clear(&self) -> Option<UiRect> {
        (!self.query.is_empty()).then(|| self.rect(CLEAR))
    }

    fn buttons(&self) -> usize {
        if self.more {
            MORE_BAR_X.len()
        } else {
            EmojiGroup::ALL.len() + 2
        }
    }

    /// The button at `i` of the row: the middle of it, and what it is for.
    fn button(&self, i: usize) -> (f32, Button) {
        if self.more {
            let of = match i {
                0 => Button::Back,
                i if i + 1 == MORE_BAR_X.len() => Button::Settings,
                i => Button::Go(Kind::Symbols(i - 1)),
            };
            return (MORE_BAR_X[i.min(MORE_BAR_X.len() - 1)], of);
        }
        let last = self.buttons() - 1;
        let of = match i {
            0 => Button::Go(Kind::Recent),
            i if i >= last => Button::More,
            i => Button::Go(Kind::Group(EmojiGroup::ALL[i - 1])),
        };
        (
            BAR_X[0] + (BAR_X[1] - BAR_X[0]) * i.min(last) as f32 / last as f32,
            of,
        )
    }

    fn button_rect(&self, i: usize) -> UiRect {
        let (x, _) = self.button(i);
        self.rect([
            x - BUTTON[0] * 0.5,
            BAR_Y - BUTTON[1] * 0.5,
            BUTTON[0],
            BUTTON[1],
        ])
    }

    /// The button of the run at the top; none while something is looked for.
    fn button_now(&self) -> Option<usize> {
        let top = self.scroll.target + self.px(100.0);
        let now = self
            .parts
            .iter()
            .rev()
            .find(|part| part.y <= top)
            .or(self.parts.first())?;
        // The last ones may be too few to reach the top.
        let end = self.scroll_end() > 0.0 && self.scroll.target >= self.scroll_end();
        let now = if end { self.parts.last()? } else { now };
        (0..self.buttons()).find(|&i| self.button(i).1 == Button::Go(now.kind))
    }

    /// How far the page is slid up now, in whole pixels.
    fn slid(&self) -> f32 {
        self.scroll.value.round() - self.moves.past.value.round()
    }

    /// The cell at `i`, where it is now.
    fn cell(&self, i: usize) -> Option<UiRect> {
        let part = self.parts.iter().rev().find(|part| part.first <= i)?;
        let grid = part.kind.grid();
        let n = i - part.first;
        let x = self.px(grid.first_x + ((n % grid.columns) as f32 - 0.5) * grid.pitch.0);
        let y = part.y + self.px((n / grid.columns) as f32 * grid.pitch.1) - self.slid();
        Some(UiRect::new(
            x,
            y,
            self.px(grid.pitch.0),
            self.px(grid.pitch.1),
        ))
    }

    /// The shade under the cell at `i` when it is the one chosen.
    fn pill(&self, i: usize) -> Option<UiRect> {
        let part = self.parts.iter().rev().find(|part| part.first <= i)?;
        let ((w, h), r) = (part.kind.grid().pill, self.cell(i)?);
        let (w, h) = (self.px(w), self.px(h));
        Some(UiRect::new(r.cx() - w * 0.5, r.cy() - h * 0.5, w, h))
    }

    fn cell_at(&self, x: f32, y: f32) -> Option<usize> {
        let [top, bottom] = CELLS.map(|y| self.px(y));
        if !(top..bottom).contains(&y) {
            return None;
        }
        self.seen(0.0)
            .find(|&i| self.cell(i).is_some_and(|r| r.contains(x, y)))
    }

    /// The cells on the card, and those less than `beyond` cards away.
    fn seen(&self, beyond: f32) -> impl Iterator<Item = usize> + '_ {
        self.seen_at(self.slid(), beyond)
    }

    /// The same with the page slid up by `slid`.
    fn seen_at(&self, slid: f32, beyond: f32) -> impl Iterator<Item = usize> + '_ {
        let tall = self.px(HEIGHT);
        let from = slid - tall * beyond;
        let to = slid + tall * (1.0 + beyond);
        self.parts.iter().flat_map(move |part| {
            let grid = part.kind.grid();
            let row = |y: f32| ((y - part.y) / self.px(grid.pitch.1)).max(0.0);
            let first = row(from).floor() as usize * grid.columns;
            let end = row(to).ceil() as usize * grid.columns;
            (first.min(part.count)..end.min(part.count)).map(|n| part.first + n)
        })
    }

    fn thumb(&self) -> Option<UiRect> {
        let (track, end) = (self.rect(TRACK), self.scroll_end());
        if end <= 0.0 {
            return None;
        }
        let h = (track.h * track.h / (track.h + end)).max(self.px(THUMB));
        let y = track.y + (track.h - h) * (self.scroll.value / end).clamp(0.0, 1.0);
        Some(UiRect::new(track.x, y, track.w, h))
    }

    /// The capsule of the tones that are open, and where its arrow points.
    fn tones_rect(&self) -> Option<(UiRect, f32)> {
        self.tones_of(self.tones?)
    }

    fn tones_of(&self, tones: Tones) -> Option<(UiRect, f32)> {
        let emoji = self.cell(tones.cell)?;
        let [x, w, h] = TONES;
        Some((
            UiRect::new(
                self.px(x),
                emoji.cy() - self.px(TONES_UP + h * 0.5),
                self.px(w),
                self.px(h),
            ),
            emoji.cx(),
        ))
    }

    fn spot(&self, x: f32, y: f32) -> Option<Spot> {
        if let Some((r, _)) = self.tones_rect() {
            let near = |at: &f32| (x - self.px(*at)).abs() < self.px(24.0);
            return TONE_X
                .iter()
                .position(near)
                .filter(|_| r.contains(x, y))
                .map(Spot::Tone);
        }
        if self.clear().is_some_and(|r| r.contains(x, y)) {
            return Some(Spot::Clear);
        }
        if self.field().contains(x, y) {
            return Some(Spot::Field);
        }
        // The buttons take all the room between them.
        if y >= self.px(CELLS[1]) {
            let off = |i: usize| (x - self.px(self.button(i).0)).abs();
            let nearest = (0..self.buttons()).min_by(|&a, &b| off(a).total_cmp(&off(b)))?;
            return (off(nearest) <= self.px(16.0)).then_some(Spot::Button(nearest));
        }
        let track = self.rect(TRACK);
        if let Some(thumb) = self
            .thumb()
            .filter(|_| x >= track.x && (track.y..track.bottom()).contains(&y))
        {
            return Some(if y < thumb.y {
                Spot::Track { down: false }
            } else if y >= thumb.bottom() {
                Spot::Track { down: true }
            } else {
                Spot::Thumb
            });
        }
        self.cell_at(x, y).map(Spot::Cell)
    }

    // Moving about.

    fn scroll_end(&self) -> f32 {
        let Some(last) = self.parts.last() else {
            return 0.0;
        };
        let grid = last.kind.grid();
        let rest = if matches!(last.kind, Kind::Symbols(_)) {
            SYMBOLS_REST
        } else {
            REST
        };
        let bottom = last.y + self.px(last.count.div_ceil(grid.columns) as f32 * grid.pitch.1);
        (bottom - self.px(rest)).max(0.0).round()
    }

    /// Goes there at once.
    fn scroll_at(&mut self, to: f32) {
        self.scroll = Spring::at(to.clamp(0.0, self.scroll_end()).round());
    }

    fn scroll_to(&mut self, to: f32) {
        self.scroll.target = to.clamp(0.0, self.scroll_end()).round();
        if self.moves.calm {
            self.scroll = Spring::at(self.scroll.target);
        }
    }

    /// Goes there, from no further than a card and a half away.
    fn glide_to(&mut self, to: f32) {
        self.scroll_to(to);
        let (to, far) = (self.scroll.target, self.card().1 * 1.5);
        self.scroll.value = self.scroll.value.clamp(to - far, to + far);
    }

    /// Where the run of `kind` begins.
    fn start_of(&self, kind: Kind) -> Option<f32> {
        let part = self.parts.iter().find(|part| part.kind == kind)?;
        Some(part.y - self.px(kind.grid().inset))
    }

    /// To the run of `kind`, or `down` pixels under its start, at once.
    fn jump_to(&mut self, kind: Kind, down: f32) {
        if let Some(start) = self.start_of(kind) {
            self.scroll_at(start + down);
        }
    }

    /// Turns to the emojis, or to the characters that are none.
    fn turn(&mut self, more: bool) {
        self.query.set_text("");
        self.more = more;
        self.open_pictures();
        self.look_again();
        // The way back is where the way there was.
        self.button = self
            .button
            .map(|_| if more { 0 } else { self.buttons() - 1 });
        self.go_to(if more {
            Kind::Symbols(0)
        } else {
            Kind::Group(EmojiGroup::ALL[0])
        });
        // The other page is there at once, and comes out of the button that turned to it.
        self.scroll = Spring::at(self.scroll.target);
        let from = if more { BAR_X[1] } else { MORE_BAR_X[0] };
        self.moves.ripple_from((from, BAR_Y), Why::Turned);
        // All of it is new, whatever the search made of its cells.
        self.moves.stay(Vec::new());
    }

    /// The button of a group: its first row at the top, its first one chosen.
    fn go_to(&mut self, kind: Kind) {
        if self.searching() {
            self.query.set_text("");
            self.look_again();
        }
        self.active = self
            .parts
            .iter()
            .find(|part| part.kind == kind)
            .map(|part| part.first);
        // To the top when none was used yet.
        self.glide_to(self.start_of(kind).unwrap_or(0.0));
    }

    /// Brings the active cell into view.
    fn show_active(&mut self) {
        let Some(r) = self.active.and_then(|i| self.cell(i)) else {
            return;
        };
        let y = r.y + self.slid();
        // Under the field, or as the first row stands, and up to the buttons.
        let top = if y <= self.px(60.0) {
            0.0
        } else {
            y - self.px(50.0)
        };
        let to = self
            .scroll
            .target
            .min(top)
            .max(y + r.h - self.px(CELLS[1] - 3.0));
        self.scroll_to(to);
    }

    /// Goes a row down, or up, across the groups; `false` when there are no more.
    fn step_rows(&mut self, down: bool) -> bool {
        let Some(now) = self.active else { return false };
        let Some(p) = self.parts.iter().rposition(|part| part.first <= now) else {
            return false;
        };
        let part = self.parts[p];
        let columns = part.kind.grid().columns;
        let (row, column) = ((now - part.first) / columns, (now - part.first) % columns);
        let last_row = (part.count - 1) / columns;
        let at = |part: Part, row: usize| part.first + (row * columns + column).min(part.count - 1);
        let next = if down && row < last_row {
            Some(at(part, row + 1))
        } else if !down && row > 0 {
            Some(at(part, row - 1))
        } else if down {
            self.parts.get(p + 1).map(|&next| at(next, 0))
        } else {
            p.checked_sub(1)
                .map(|p| at(self.parts[p], (self.parts[p].count - 1) / columns))
        };
        self.active = next.or(self.active);
        next.is_some()
    }

    /// The first of the cells that are whole on the card.
    fn first_seen(&self) -> Option<usize> {
        let top = self.px(CELLS[0]);
        self.seen(0.0)
            .find(|&i| self.cell(i).is_some_and(|r| r.y >= top))
    }

    fn arrow(&mut self, vk: u16) {
        let Some(now) = self.active else {
            self.active = self.first_seen();
            self.show_active();
            return;
        };
        let last = self.cells.len().saturating_sub(1);
        match vk {
            v if v == VK_LEFT.0 => self.active = Some(now.saturating_sub(1)),
            v if v == VK_RIGHT.0 => self.active = Some((now + 1).min(last)),
            v if v == VK_DOWN.0 => _ = self.step_rows(true),
            // From the first row, back to the field.
            _ => {
                if !self.step_rows(false) {
                    self.active = None;
                }
            }
        }
        self.show_active();
    }

    fn page(&mut self, down: bool) {
        if self.active.is_none() {
            self.active = self.first_seen();
        }
        for _ in 0..7 {
            if !self.step_rows(down) {
                break;
            }
        }
        self.show_active();
    }

    // Doing.

    /// Closes with this one to type.
    fn pick(&mut self, text: String) -> PanelAction {
        // Some of the other characters are emojis too, in colour.
        if !self.more || self.searching() {
            self.habits.used(&text);
        }
        self.picked = Some(text);
        PanelAction::Close(PanelOutcome::Closed)
    }

    fn pick_cell(&mut self, i: usize) -> PanelAction {
        self.picked_from = Some(Spot::Cell(i));
        match self.cells.get(i).map(|cell| cell.text.clone()) {
            Some(text) => self.pick(text),
            None => PanelAction::None,
        }
    }

    /// The emoji of the open tones, in the one at `n`: that one from now on.
    fn pick_tone(&mut self, n: usize) -> PanelAction {
        let of = self
            .tones
            .take()
            .and_then(|tones| self.cells.get(tones.cell)?.at);
        let (Some(at), Some(&tone)) = (of, SkinTone::ALL.get(n)) else {
            return PanelAction::Redraw;
        };
        self.habits.choose_tone(&emojis()[at], tone);
        self.pick(emojis()[at].text(tone))
    }

    fn has_picture(&self, i: usize) -> bool {
        let Some(cell) = self.cells.get(i) else {
            return true;
        };
        let pictures = if cell.at.is_some() {
            &self.emojis
        } else {
            &self.symbols
        };
        pictures
            .as_ref()
            .is_none_or(|pictures| !matches!(pictures.get(&cell.text), Picture::Waiting))
    }

    /// How far gone the card is, 0 to 1, once it is going.
    fn gone(&self) -> Option<f32> {
        let gone = self.going? / CLOSING;
        Some(mako_ui::motion::bezier(0.25, 0.1, 0.25, 1.0, gone))
    }

    fn has_skin(&self, i: usize) -> bool {
        self.cells
            .get(i)
            .and_then(|cell| cell.at)
            .is_some_and(|at| emojis()[at].has_skin())
    }

    /// Opens the skins of the emoji at `i`; `by_key` when they are to be gone through with keys.
    fn open_tones(&mut self, i: usize, by_key: bool) {
        if !self.has_skin(i) {
            return;
        }
        self.forget_pointer();
        self.active = Some(i);
        // With room over it.
        self.show_active();
        let cell = &self.cells[i];
        let now = |tone: &SkinTone| {
            cell.at
                .is_some_and(|at| emojis()[at].text(*tone) == cell.text)
        };
        let at = by_key.then(|| SkinTone::ALL.iter().position(now).unwrap_or(0));
        self.tones = Some(Tones { cell: i, at });
        self.asked = None;
    }

    fn act(&mut self, spot: Spot) -> PanelAction {
        match spot {
            Spot::Cell(i) => return self.pick_cell(i),
            Spot::Tone(n) => return self.pick_tone(n),
            Spot::Button(i) => match self.button(i).1 {
                Button::Go(kind) => self.go_to(kind),
                Button::More => self.turn(true),
                Button::Back => self.turn(false),
                Button::Settings => {
                    self.asks_for_settings = true;
                    return PanelAction::Close(PanelOutcome::Closed);
                }
            },
            Spot::Clear => {
                self.query.set_text("");
                self.look_again();
            }
            Spot::Field | Spot::Thumb | Spot::Track { .. } => {}
        }
        PanelAction::Redraw
    }

    fn copy(&self, i: usize) {
        if let Some(cell) = self.cells.get(i).filter(|_| !cfg!(test)) {
            copy_text_to_clipboard(&cell.text);
        }
    }

    /// Tells what moves where it is to go now.
    fn aim(&mut self) {
        let slid = self.slid();
        let pill = self.active.and_then(|i| self.pill(i));
        let aims = Aims {
            pill: pill.map(|r| UiRect::new(r.x, r.y + slid, r.w, r.h)),
            tab: self.button_now().map(|i| self.button_rect(i)),
            ring: self.button.is_none(),
            cross: !self.query.is_empty(),
            name: self.name.is_some(),
            tones: self.tones,
            // With the skins open, they are all there is to point at.
            pointed: self.pointed.map(|(spot, _)| spot),
            pressed: self.pressed,
        };
        self.moves.aim(&aims);
    }

    /// Where the card comes from and goes to, in pixels from its top-left: the tip of its arrow.
    fn tip(&self) -> [f32; 2] {
        let (w, h) = self.card();
        self.origin.map_or([w * 0.5, h * 0.5], |(_, arrow)| {
            arrow.tip((w, h), self.scale)
        })
    }

    // Names.

    /// What the pointer rests on is told after a while; nothing is until then.
    fn forget_pointer(&mut self) {
        self.pointed = None;
        self.name = None;
        self.due = None;
    }

    fn name_of(&self, spot: Spot) -> Option<String> {
        let t = ui_strings(self.lang);
        let named = match spot {
            Spot::Cell(i) => {
                let cell = self.cells.get(i)?;
                match cell.at {
                    Some(at) => emoji_names(self.lang).name(at).to_string(),
                    None => official_name(cell.text.chars().next()?)?,
                }
            }
            Spot::Button(i) => match self.button(i).1 {
                Button::Go(Kind::Group(group)) => {
                    t.emoji_groups[EmojiGroup::ALL.iter().position(|&g| g == group)?].to_string()
                }
                Button::Go(Kind::Symbols(n)) => (*t.emoji_symbols.get(n)?).to_string(),
                Button::Go(_) => t.emoji_recent.to_string(),
                Button::More => t.emoji_more.to_string(),
                Button::Back => t.emoji_title.to_string(),
                Button::Settings => t.emoji_settings.to_string(),
            },
            _ => return None,
        };
        Some(named).filter(|name| !name.is_empty())
    }

    /// Where the place between two characters of the query nearest to `x` is.
    fn place_at(&self, x: f32) -> usize {
        let at = x - self.field_text().x + self.query_slid();
        let off = |i: usize| (self.query_xs[i] - at).abs();
        (0..self.query_xs.len())
            .min_by(|&a, &b| off(a).total_cmp(&off(b)))
            .unwrap_or(0)
    }

    /// Where one is, for the next time.
    fn left(&self) -> Option<Left> {
        if self.searching() {
            return None;
        }
        let top = |part: &Part| part.y - self.px(part.kind.grid().inset);
        let part = self
            .parts
            .iter()
            .rev()
            .find(|part| top(part) <= self.scroll.target)
            .or(self.parts.first())?;
        Some(Left {
            kind: part.kind,
            down: (self.scroll.target - top(part)) / self.scale,
        })
    }

    fn key_in_tones(&mut self, mut tones: Tones, vk: u16) -> PanelAction {
        let last = TONE_X.len() - 1;
        match vk {
            v if v == VK_RETURN.0 || v == VK_SPACE.0 => {
                return tones.at.map_or(PanelAction::None, |n| self.pick_tone(n));
            }
            v if v == VK_LEFT.0 => tones.at = Some(tones.at.map_or(0, |n| n.saturating_sub(1))),
            v if v == VK_RIGHT.0 => tones.at = Some(tones.at.map_or(0, |n| (n + 1).min(last))),
            v if v == VK_HOME.0 => tones.at = Some(0),
            v if v == VK_END.0 => tones.at = Some(last),
            _ => {
                self.tones = None;
                return PanelAction::Redraw;
            }
        }
        self.tones = Some(tones);
        PanelAction::Redraw
    }

    fn key_on_buttons(&mut self, i: usize, vk: u16) -> PanelAction {
        let all = self.buttons();
        match vk {
            v if v == VK_RETURN.0 || v == VK_SPACE.0 => return self.act(Spot::Button(i)),
            v if v == VK_LEFT.0 => self.button = Some((i + all - 1) % all),
            v if v == VK_RIGHT.0 => self.button = Some((i + 1) % all),
            v if v == VK_HOME.0 => self.button = Some(0),
            v if v == VK_END.0 => self.button = Some(all - 1),
            v if v == VK_UP.0 => {
                self.button = None;
                self.active = self.active.or_else(|| self.first_seen());
                self.show_active();
            }
            _ => return PanelAction::None,
        }
        PanelAction::Redraw
    }
}

impl GlassPanelController for EmojiPanel<'_> {
    fn size_dip(&self) -> (f32, f32) {
        (WIDTH, HEIGHT)
    }

    fn corner_radius_dip(&self) -> f32 {
        RADIUS
    }

    fn supports_scrub(&self) -> bool {
        false
    }

    /// Opened by a key pressed in another app.
    fn insists_on_foreground(&self) -> bool {
        true
    }

    fn card_origin(&self) -> Option<(i32, i32)> {
        self.origin.map(|(at, _)| at)
    }

    fn window_pads(&self) -> Option<[i32; 4]> {
        let side = self.origin.map(|(_, arrow)| arrow.side);
        let pad = |of: Side| {
            self.px(if side == Some(of) { ARROW_PAD } else { PAD })
                .round() as i32
        };
        Some([Side::Left, Side::Top, Side::Right, Side::Bottom].map(pad))
    }

    fn is_popover(&self) -> bool {
        true
    }

    fn glass_arrow(&self) -> Option<GlassArrow> {
        self.origin
            .map(|(_, arrow)| arrow.glass(self.card(), self.scale))
    }

    fn loose_part(&self) -> Option<UiRect> {
        // With the capsule's shadow.
        self.name_rect()
            .or_else(|| Some(self.tones_drawn()?.at.inflate(self.px(14.0))))
    }

    fn morphs_open(&self) -> bool {
        true
    }

    fn without_gpu(&mut self) {
        self.moves.calm = true;
    }

    fn on_open(&mut self, animated: bool, _card: (i32, i32)) {
        self.moves.calm |= !animated;
        let [x, y] = self.tip().map(|at| at / self.scale);
        self.moves.open((x, y));
    }

    fn on_close(&mut self) -> Option<f32> {
        // Typed as the card goes: nobody waits for it.
        if let Some(text) = self.picked.take() {
            (self.insert)(text);
        }
        self.forget_pointer();
        self.tones = None;
        self.pressed = None;
        if self.origin.is_none() || self.moves.calm {
            return None;
        }
        // From as far as it had come.
        self.was = self.glass_shrink().map_or(1.0, |shrink| shrink.zoom);
        self.going = Some(0.0);
        Some(CLOSING)
    }

    fn fades_closing(&self) -> bool {
        false
    }

    fn glass_shrink(&self) -> Option<Shrink> {
        let to = self.tip();
        let whole = Shrink {
            to,
            zoom: 1.0,
            alpha: 1.0,
            stretch: [1.0; 2],
            drop: 0.0,
        };
        if let Some(gone) = self.gone() {
            return Some(Shrink {
                zoom: self.was * (1.0 - (1.0 - SMALLEST) * gone),
                alpha: 1.0 - gone,
                ..whole
            });
        }
        // It pours out of the arrow, and widens as it does.
        let ([long, wide], alpha) = self.moves.opened()?;
        let zoom = long.min(wide);
        let aside = matches!(
            self.origin,
            Some((_, Arrow { side: Side::Left | Side::Right, .. }))
        );
        let (across, down) = if aside { (long, wide) } else { (wide, long) };
        Some(Shrink {
            zoom,
            alpha,
            stretch: [across / zoom, down / zoom],
            drop: (1.0 - wide).clamp(0.0, 1.0).powi(2),
            ..whole
        })
    }

    fn wake_with(&mut self, wake: PanelWake) {
        self.wake.store(wake.0, Ordering::Release);
    }

    fn on_shown(&mut self) {
        let ms = |took: Duration| took.as_secs_f32() * 1000.0;
        crate::probe_dwm_visual::capture_log(&format!(
            "emoji_picker: on screen in {:.1} ms, {:.1} of them its own; {} of what it shows still to come",
            ms(self.asked_for.elapsed()),
            ms(self.made_in),
            self.missing.len()
        ));
    }

    /// Those that were waited for come out; one off the card changes nothing on it.
    fn on_wake(&mut self) -> bool {
        // The font has just told what it lacks: that is not listed.
        if self.emojis.as_mut().is_some_and(EmojiPictures::learn) {
            self.list_again();
            return true;
        }
        let before = self.missing.len();
        for i in std::mem::take(&mut self.missing) {
            if self.has_picture(i) {
                self.moves.pop(i);
            } else {
                self.missing.push(i);
            }
        }
        self.missing.len() < before || self.moves.tones_of.is_some()
    }

    fn alarm(&mut self) -> Option<u32> {
        self.alarm.take()
    }

    fn on_alarm(&mut self) -> bool {
        match self.due.take() {
            Some(Due::Name) => {
                let Some((of, at)) = self.pointed else {
                    return false;
                };
                self.name = self.name_of(of).map(|text| Name {
                    of,
                    text,
                    at,
                    wide: 0.0,
                });
                self.name.is_some()
            }
            Some(Due::Tones(i)) => {
                self.open_tones(i, false);
                true
            }
            None => false,
        }
    }

    fn on_hover(&mut self, pt: Option<(f32, f32)>) {
        let spot = pt.and_then(|(x, y)| self.spot(x, y));
        let was = self.pointed.map(|(spot, _)| spot);
        self.pointed = spot.zip(pt);
        if spot != was {
            self.name = None;
            self.due = matches!(spot, Some(Spot::Cell(_) | Spot::Button(_))).then_some(Due::Name);
            self.alarm = self.due.map(|_| REST_MS);
        }
        self.aim();
    }

    fn is_animating(&self) -> bool {
        match self.going {
            Some(gone) => gone < CLOSING,
            None => self.scroll.is_moving() || self.moves.is_moving(),
        }
    }

    fn animate_dirty(&mut self, dt: f32) -> ContentDirty {
        if let Some(gone) = &mut self.going {
            // The glass takes what is on it along; only the one picked goes on by itself.
            *gone = (*gone + dt).min(CLOSING);
            return if self.picked_from.is_some() && !self.moves.calm {
                ContentDirty::All
            } else {
                ContentDirty::None
            };
        }
        let pill = |panel: &Self| {
            let (r, _) = panel.moves.pill.now()?;
            Some(UiRect::new(r.x, r.y - panel.slid(), r.w, r.h))
        };
        let (before, was) = (self.slid(), pill(self));
        step_px(&mut self.scroll, dt, 420.0, 1.0);
        let step = self.moves.step(dt);
        // The group at the top may be another one now.
        self.aim();
        if step.all || self.slid() != before {
            return ContentDirty::All;
        }
        let pills = [was, pill(self)].into_iter().flatten().filter(|_| step.pill);
        let cells = step.cells.iter().filter_map(|&i| self.cell(i));
        let changed = pills.chain(cells).map(|r| r.inflate(self.px(3.0)));
        let dirty = changed.fold(ContentDirty::None, |dirty, r| {
            dirty.merge(ContentDirty::Rect(r))
        });
        match dirty {
            // Under the field and the buttons the rows melt away as a whole.
            ContentDirty::Rect(r) if r.y < self.px(TOP) || r.bottom() > self.px(BOTTOM[0]) => {
                ContentDirty::All
            }
            dirty => dirty,
        }
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover: Option<(f32, f32)>) {
        if c.dark != self.dark {
            self.dark = c.dark;
            let scroll = self.scroll;
            self.open_pictures();
            self.scroll = scroll;
        }
        self.want_pictures();
        self.aim();
        self.draw_all(c, hover);
    }

    fn on_click(&mut self, x: f32, y: f32) -> PanelAction {
        self.pressed = self.spot(x, y);
        let pointed = self.pointed;
        self.forget_pointer();
        self.pointed = pointed;
        if self.tones.is_some() {
            // Off the tones, only they go.
            if self.pressed.is_none() && self.tones_rect().is_none_or(|(r, _)| !r.contains(x, y)) {
                self.tones = None;
            }
            return PanelAction::Redraw;
        }
        match self.pressed {
            Some(Spot::Field) => {
                self.button = None;
                self.active = None;
                let place = self.place_at(x);
                self.query.move_to(place, current_ui_modifiers().shift);
            }
            Some(Spot::Cell(i)) if self.has_skin(i) => {
                self.due = Some(Due::Tones(i));
                self.alarm = Some(HOLD_MS);
            }
            Some(Spot::Thumb) => self.held = (self.scroll.value, y),
            Some(Spot::Track { down }) => {
                let page = self.px(REST - CELLS[0] - 21.0);
                self.scroll_to(self.scroll.target + if down { page } else { -page });
            }
            _ => {}
        }
        PanelAction::Redraw
    }

    fn on_drag(&mut self, x: f32, y: f32) -> bool {
        match self.pressed {
            Some(Spot::Thumb) => {
                let (from, held_y) = self.held;
                let room = self
                    .thumb()
                    .map_or(1.0, |thumb| self.px(TRACK[3]) - thumb.h)
                    .max(1.0);
                self.scroll_at(from + (y - held_y) * self.scroll_end() / room);
                true
            }
            Some(Spot::Field) => {
                let place = self.place_at(x);
                self.query.move_to(place, true)
            }
            // Off the emoji that was pressed, it is no longer held.
            Some(Spot::Cell(i))
                if self.tones.is_none() && self.spot(x, y) != Some(Spot::Cell(i)) =>
            {
                self.due = None;
                false
            }
            _ => false,
        }
    }

    fn on_release(&mut self, x: f32, y: f32) -> PanelAction {
        self.due = None;
        let (pressed, now) = (self.pressed.take(), self.spot(x, y));
        match (pressed, now) {
            // Held until its tones came, and let go on one of them, or to choose one next.
            (Some(Spot::Cell(_)), Some(Spot::Tone(n))) => self.pick_tone(n),
            (Some(pressed), Some(now)) if pressed == now => self.act(pressed),
            _ => PanelAction::Redraw,
        }
    }

    fn on_right_click(&mut self, x: f32, y: f32) -> PanelAction {
        match self.spot(x, y) {
            Some(Spot::Cell(i)) if self.has_skin(i) => self.open_tones(i, false),
            _ if self.tones.is_some() => self.tones = None,
            _ => return PanelAction::None,
        }
        PanelAction::Redraw
    }

    fn on_wheel(&mut self, lines: f32) -> bool {
        if self.tones.is_some() {
            return false;
        }
        let named = self.name.is_some();
        self.forget_pointer();
        let to = self.scroll.target - lines * self.px(WHEEL_LINE);
        self.scroll_to(to);
        // At its end the page gives a little, and comes back.
        if (self.scroll.value - self.scroll.target).abs() < self.px(24.0) {
            self.moves.pull(to - self.scroll.target, self.scale);
        }
        self.aim();
        // The spring draws it; with none, this does.
        named || !self.is_animating()
    }

    fn on_navigate_history(&mut self, _delta: i32) -> PanelAction {
        PanelAction::None
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        let mods = current_ui_modifiers();
        self.forget_pointer();
        if let Some(tones) = self.tones {
            return self.key_in_tones(tones, vk);
        }
        match vk {
            v if v == VK_ESCAPE.0 => {
                if !self.query.is_empty() {
                    return self.act(Spot::Clear);
                }
                return PanelAction::Close(PanelOutcome::Closed);
            }
            v if v == VK_TAB.0 => {
                self.button = match self.button {
                    Some(_) => None,
                    None => Some(self.button_now().unwrap_or(0)),
                };
                return PanelAction::Redraw;
            }
            _ => {}
        }
        if let Some(i) = self.button {
            return self.key_on_buttons(i, vk);
        }
        match vk {
            // With none chosen nothing is typed, as on macOS.
            v if v == VK_RETURN.0 => {
                return self.active.map_or(PanelAction::None, |i| self.pick_cell(i));
            }
            v if v == VK_APPS.0 || (v == VK_F10.0 && mods.shift) => {
                let Some(i) = self.active.filter(|&i| self.has_skin(i)) else {
                    return PanelAction::None;
                };
                self.open_tones(i, true);
            }
            v if v == VK_PRIOR.0 || v == VK_NEXT.0 => self.page(v == VK_NEXT.0),
            v if v == VK_DOWN.0 => self.arrow(v),
            v if [VK_LEFT.0, VK_RIGHT.0, VK_UP.0].contains(&v)
                && self.active.is_some()
                && !mods.ctrl
                && !mods.shift =>
            {
                self.arrow(v);
            }
            v if (v == VK_HOME.0 || v == VK_END.0)
                && (self.active.is_some() || self.query.is_empty()) =>
            {
                let last = self.cells.len().saturating_sub(1);
                self.active =
                    (!self.cells.is_empty()).then_some(if v == VK_HOME.0 { 0 } else { last });
                self.show_active();
            }
            v if v == u16::from(b'C') && mods.ctrl && self.query.selection().is_none() => {
                if let Some(i) = self.active {
                    self.copy(i);
                }
                return PanelAction::None;
            }
            _ => {
                return match self.query.key(to_ui_key(vk), mods, &mut SystemClipboard) {
                    FieldEvent::Edited => {
                        self.look_again();
                        PanelAction::Redraw
                    }
                    FieldEvent::Moved => PanelAction::Redraw,
                    FieldEvent::Kept | FieldEvent::Ignored => PanelAction::None,
                };
            }
        }
        PanelAction::Redraw
    }

    fn on_char(&mut self, ch: char) -> bool {
        // A space on a button, or among the tones, was a key. Anything else goes to the field.
        if (self.button.is_some() || self.tones.is_some()) && (ch == ' ' || ch.is_control()) {
            return false;
        }
        match self.query.char(ch) {
            FieldEvent::Edited => {
                self.button = None;
                self.tones = None;
                self.look_again();
                true
            }
            FieldEvent::Moved => true,
            FieldEvent::Kept | FieldEvent::Ignored => false,
        }
    }
}

/// How large the square of a button's drawing is, in pixels.
fn mark_side(scale: f32) -> u32 {
    (20.0 * scale).round() as u32
}

/// How large the square of a picture is, and what is `size` points large in it, in pixels.
fn sizes(scale: f32, size: f32) -> (u32, u32) {
    let px = |points: f32| (points * scale).round() as u32;
    (px(PICTURE), px(size))
}

fn face_wanted(wants_pack: bool) -> Face {
    let pack = wants_pack.then(pack::font).flatten();
    pack.map_or(Face::Windows, Face::File)
}

/// Draws what the picker opens with before it ever does, on a thread of its own and with what the
/// PC has to spare: the first time takes as long as any other then. What was drawn once is in a
/// file, so from the second start of Mako on there is next to nothing to do.
pub fn prepare_emoji_picker(wants_pack: bool) {
    /// Mako and the PC have just started: they have better things to do.
    const AFTER: Duration = Duration::from_secs(12);
    let _ = std::thread::Builder::new()
        .name("mako-emoji-ahead".into())
        .spawn(move || {
            std::thread::sleep(AFTER);
            let mut done = Vec::new();
            for monitor in crate::all_monitors_metrics() {
                let scale = monitor.metrics.dpi_scale.clamp(1.0, 2.5);
                let size = sizes(scale, FACE);
                if !done.contains(&size) {
                    group_marks(mark_side(scale), MARK * scale);
                    draw_ahead(face_wanted(wants_pack), size);
                    done.push(size);
                }
            }
            // The fonts took tens of megabytes, and Mako's own start left some behind too.
            crate::dpi::give_back_freed_memory();
        });
}

/// Shows the emojis with their arrow on `pointer`, or in the middle of the screen, until one is
/// picked: `insert` has it as the card starts to go. Whether one was, or something else took over.
pub(crate) fn show_emoji_picker(
    pointer: Option<(i32, i32)>,
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    (lang, wants_pack): (Language, bool),
    insert: &dyn Fn(String),
    backdrop: GlassBackdropContext<'_>,
) -> bool {
    let scale = dpi_scale.clamp(1.0, 2.5);
    let size = (
        (WIDTH * scale).round() as i32,
        (HEIGHT * scale).round() as i32,
    );
    let origin = pointer.map(|at| place(pointer_box(at, scale), monitor_rect, size, scale));
    let _open = OnScreen::now();
    let face = face_wanted(wants_pack);
    let habits = load_habits();
    let left = *LEFT.lock().unwrap_or_else(PoisonError::into_inner);
    let inserted = std::cell::Cell::new(false);
    let insert = |text: String| {
        inserted.set(true);
        insert(text);
    };
    let mut panel = EmojiPanel::new(
        (lang, scale, theme.mode.is_dark()),
        origin,
        habits.clone(),
        face,
        left,
        &insert,
    );
    run_glass_panel(
        (monitor_rect.x, monitor_rect.y),
        AnchorPlacement::Below,
        true,
        monitor_rect,
        theme,
        dpi_scale,
        // Whoever types it hands the foreground back, and does not wait for the card.
        GlassBackdropContext {
            hands_back_foreground: false,
            ..backdrop
        },
        &[],
        None,
        &mut panel,
        None,
    );
    // Closed at once, it had no time to.
    if let Some(text) = panel.picked.take() {
        insert(text);
    }
    if panel.habits != habits {
        save_habits(&panel.habits);
    }
    if let Some(left) = panel.left() {
        *LEFT.lock().unwrap_or_else(PoisonError::into_inner) = Some(left);
    }
    if panel.asks_for_settings {
        spawn_open_settings_page(SettingsPage::Defaults);
    }
    inserted.get() || panel.asks_for_settings
}

#[cfg(test)]
mod tests;
