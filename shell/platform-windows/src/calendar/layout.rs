//! Geometry of the Calendar window and what the pointer is over: the sidebar (sections, a
//! small month, the calendars), the toolbar, the page of the view on show (a month, the hours
//! of a week or a day, a year), the day's agenda and the event editor.

use mako_chrome::{TrafficLightMetrics, TrafficLightSide, TrafficLightsLayout};
use shell_core::calendar::{
    Alarm, CalendarInfo, CalendarView, Date, DateTime, ItemId, MonthChip, MonthPage, Occurrence,
    Section, TimeGrid, Timer, Weekday, WorldClock, month_grid,
};
use mako_ui::widgets::toolbar::ToolbarMetrics;
use shell_ui::RectF;

use super::alarms::{AlarmEditor, AlarmHit, AlarmsLayout};
use super::editor::{Editor, EditorField};
use super::stopwatch::{StopwatchHit, StopwatchLayout};
use super::timeline::Timeline;
use super::timers::{TimerHit, TimersLayout};
use super::world::{CityPicker, WorldHit, WorldLayout};
use super::year::YearLayout;
use mako_ui::widgets::chrome::NavButton;
use mako_ui::widgets::sidebar::SidebarRows;
use mako_ui::widgets::switch;

/// Sections that are built: the others show in the sidebar, dimmed, until they are.
pub(super) const fn section_ready(section: Section) -> bool {
    matches!(
        section,
        Section::Calendar
            | Section::Alarms
            | Section::Timer
            | Section::Stopwatch
            | Section::WorldClock
    )
}

/// Whether a section's toolbar has "+": the stopwatch has nothing to add.
pub(super) const fn has_add(section: Section) -> bool {
    !matches!(section, Section::Stopwatch)
}

/// Whether a view keeps the selected day's agenda beside its page. A week and a year need the
/// whole width.
pub(super) const fn has_agenda(view: CalendarView) -> bool {
    matches!(view, CalendarView::Month | CalendarView::Day)
}

/// The views from the finest to the coarsest, as the toolbar lists them.
pub(super) const VIEWS: [CalendarView; 4] = [
    CalendarView::Day,
    CalendarView::Week,
    CalendarView::Month,
    CalendarView::Year,
];

// Everything below is in DIPs.
const SIDEBAR_INSET: f32 = 8.0;
const SECTION_ROW_H: f32 = 28.0;
const SECTION_STRIDE: f32 = 30.0;
const MINI_TITLE_H: f32 = 24.0;
const MINI_WEEKDAYS_H: f32 = 18.0;
const MINI_ROW_H: f32 = 24.0;
const CALENDAR_ROW_H: f32 = 26.0;
/// Where the page's content starts, under the toolbar and the title.
const CONTENT_TOP: f32 = 100.0;
const CONTENT_MARGIN: f32 = 14.0;
const WEEKDAYS_H: f32 = 24.0;
/// The band at the top of a day's cell that holds its number.
const DAY_NUMBER_H: f32 = 28.0;
const LANE_H: f32 = 19.0;
const LANE_GAP: f32 = 2.0;
const AGENDA_HEADER_H: f32 = 66.0;
const AGENDA_ROW_H: f32 = 46.0;
const AGENDA_ROW_GAP: f32 = 2.0;
const EDITOR_W: f32 = 344.0;
const EDITOR_ROW_H: f32 = 32.0;
const EDITOR_ROWS_TOP: f32 = 58.0;
const EDITOR_LABEL_W: f32 = 84.0;

/// What a point of the window is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hit {
    Section(Section),
    MiniPrev,
    MiniNext,
    MiniDay(Date),
    CalendarToggle(ItemId),
    Add,
    View(CalendarView),
    Today,
    Nav(NavButton),
    /// A day of the month page, or a day's cell of the whole-day strip over the hours.
    Day(Date),
    /// An event's piece on the month page or in the whole-day strip; `day` is the day under
    /// the pointer.
    Chip {
        event: ItemId,
        start: DateTime,
        day: Date,
    },
    More(Date),
    /// A day's name and number over its hours, in the week.
    DayHeader(Date),
    /// A timed event among the hours; `day` is the day of the piece under the pointer.
    Block {
        event: ItemId,
        start: DateTime,
        day: Date,
    },
    /// The lower edge of a timed event: dragging it changes when the event ends.
    BlockEnd {
        event: ItemId,
        start: DateTime,
        day: Date,
    },
    /// An empty half hour.
    Slot(DateTime),
    /// A month's name in the year.
    YearMonth(Date),
    /// A day of a month in the year.
    YearDay(Date),
    Agenda {
        event: ItemId,
        start: DateTime,
    },
    Editor(EditorHit),
    /// The Alarms section: its cards, their switches and the alarm editor.
    Alarm(AlarmHit),
    /// The Timer section: the card that starts one, and the timers.
    Timer(TimerHit),
    Stopwatch(StopwatchHit),
    /// The World Clock section: the cities and the card that finds one.
    World(WorldHit),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EditorHit {
    Field(EditorField),
    /// The "previous" chevron of a chooser row.
    Previous(EditorField),
    /// The card itself, between its controls.
    Card,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SectionRow {
    pub section: Section,
    pub rect: RectF,
    pub ready: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct MiniMonth {
    pub month: Date,
    pub title: RectF,
    pub prev: RectF,
    pub next: RectF,
    pub weekdays: [RectF; 7],
    pub days: [(Date, RectF); 42],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct CalendarRow {
    pub id: ItemId,
    pub rect: RectF,
    pub check: RectF,
    pub label: RectF,
}

/// A piece of an event on the month page, placed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ChipRect {
    pub chip: MonthChip,
    /// The first day it covers.
    pub first_day: Date,
    pub rect: RectF,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct AgendaRow {
    pub occurrence: Occurrence,
    pub rect: RectF,
}

/// The card open over the window, whichever it is (an event's editor, an alarm's, the city
/// picker): all it takes to carry it about. A card that is one of these can be dragged.
pub(super) trait FloatingCard {
    /// The card itself.
    fn card(&self) -> RectF;

    /// Moves the card and everything on it.
    fn shift(&mut self, dx: f32, dy: f32);

    /// Puts the card's corner at `at` (pixels), as far as it stays inside a window `width` by
    /// `height`.
    fn place(&mut self, at: (f32, f32), width: f32, height: f32, s: f32) {
        let card = self.card();
        let margin = (CARD_MARGIN * s).round();
        let inside = |at: f32, size: f32, room: f32| {
            at.clamp(margin, (room - size - margin).max(margin)).round()
        };
        self.shift(
            inside(at.0, card.width, width) - card.x,
            inside(at.1, card.height, height) - card.y,
        );
    }
}

/// How near the window's edges a card can be carried, in DIPs.
const CARD_MARGIN: f32 = 12.0;

/// Moves each of `rects` by `(dx, dy)`.
pub(super) fn shift_all<'a>(rects: impl IntoIterator<Item = &'a mut RectF>, dx: f32, dy: f32) {
    for rect in rects {
        *rect = RectF::new(rect.x + dx, rect.y + dy, rect.width, rect.height);
    }
}

impl FloatingCard for EditorLayout {
    fn card(&self) -> RectF {
        self.card
    }

    /// The day it points at stays where it is.
    fn shift(&mut self, dx: f32, dy: f32) {
        shift_all(
            [&mut self.card, &mut self.rule, &mut self.button_rule]
                .into_iter()
                .chain(&mut self.prompt)
                .chain(self.labels.iter_mut().map(|(_, rect)| rect))
                .chain(self.fields.iter_mut().map(|(_, rect)| rect)),
            dx,
            dy,
        );
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct EditorLayout {
    pub card: RectF,
    /// The day's cell it points at, when that day is on the page.
    pub anchor: Option<RectF>,
    pub rule: RectF,
    pub button_rule: RectF,
    /// Row labels, named by the first field of their row.
    pub labels: Vec<(EditorField, RectF)>,
    /// Every control on show, top to bottom.
    pub fields: Vec<(EditorField, RectF)>,
    /// The controls that take the focus and clicks now: all of them, or only the answers
    /// while a delete is being confirmed.
    pub active: Vec<EditorField>,
    /// The question over the buttons while a delete is being confirmed.
    pub prompt: Option<RectF>,
}

impl EditorLayout {
    pub fn field(&self, field: EditorField) -> Option<RectF> {
        self.fields
            .iter()
            .find(|(id, _)| *id == field)
            .map(|&(_, rect)| rect)
    }

    /// Where a field's text is drawn inside its box: the title leaves room for its calendar's
    /// colour, the others for a margin.
    pub fn text_rect(field: EditorField, rect: RectF, s: f32) -> RectF {
        let (left, right) = match field {
            EditorField::Title => ((24.0 * s).round(), (4.0 * s).round()),
            _ => ((4.0 * s).round(), (4.0 * s).round()),
        };
        RectF::new(
            rect.x + left,
            rect.y,
            (rect.width - left - right).max(1.0),
            rect.height,
        )
    }

    /// The "previous" chevron's part of a chooser row.
    pub fn previous_zone(rect: RectF) -> RectF {
        RectF::new(rect.x, rect.y, rect.height, rect.height)
    }

    /// The "next" chevron's part of a chooser row.
    pub fn next_zone(rect: RectF) -> RectF {
        RectF::new(rect.right() - rect.height, rect.y, rect.height, rect.height)
    }
}

/// What the layout is of: the app's state as far as geometry goes.
pub(super) struct Content<'a> {
    pub view: CalendarView,
    pub page: &'a MonthPage,
    /// The week or the day by the hour, in those views.
    pub grid: Option<&'a TimeGrid>,
    /// How far the hours are scrolled, in DIPs.
    pub hours_scroll: f32,
    /// The year of the year view, and its days that have events.
    pub year: i32,
    pub year_marks: &'a [(Date, u32)],
    /// First day of the sidebar's small month.
    pub mini: Date,
    pub week_start: Weekday,
    pub calendars: &'a [CalendarInfo],
    pub agenda: &'a [Occurrence],
    /// How far the agenda is scrolled, in DIPs.
    pub agenda_scroll: f32,
    /// The open editor and the day it points at.
    pub editor: Option<(&'a Editor, Date)>,
    /// The Alarms section: the alarms, how far their list is scrolled (DIPs), and the alarm
    /// editor when it is open.
    pub alarms: &'a [Alarm],
    pub alarms_scroll: f32,
    pub alarm_editor: Option<&'a AlarmEditor>,
    /// The timer, the stopwatch and the world clock.
    pub clocks: ClockContent<'a>,
    /// Where the open card was carried to by hand, in DIPs from the window's corner.
    pub card_at: Option<(f32, f32)>,
}

/// What the Timer, Stopwatch and World Clock sections are laid out from. Scrolls are in DIPs.
#[derive(Clone, Copy, Default)]
pub(super) struct ClockContent<'a> {
    pub timers: &'a [Timer],
    pub timers_scroll: f32,
    /// How many laps were marked, and whether one is under way (the stopwatch is not at zero).
    pub laps: usize,
    pub lap_under_way: bool,
    pub laps_scroll: f32,
    /// The cities on the world clock.
    pub cities: &'a [WorldClock],
    pub world_scroll: f32,
    pub picker: Option<&'a CityPicker>,
}

#[derive(Clone, Debug)]
pub(super) struct Layout {
    pub scale: f32,
    pub section: Section,
    pub view: CalendarView,
    /// The sidebar's column, edge to edge.
    pub column: RectF,
    pub lights: TrafficLightsLayout,
    pub section_rows: Vec<SectionRow>,
    pub mini: MiniMonth,
    pub calendars_title: RectF,
    pub calendar_rows: Vec<CalendarRow>,
    pub pane: RectF,
    pub add: RectF,
    pub view_track: RectF,
    pub view_segments: [(CalendarView, RectF); 4],
    pub today: RectF,
    pub nav_pill: RectF,
    pub nav_back: RectF,
    pub nav_forward: RectF,
    pub title: RectF,
    /// The view's page: in the month view, the weekday names and the six weeks under them.
    pub grid: RectF,
    pub weekdays: [RectF; 7],
    pub cells: [(Date, RectF); 42],
    pub chips: Vec<ChipRect>,
    /// "+N more", per day that has events left out.
    pub more: Vec<(Date, u16, RectF)>,
    /// The hours of the week or the day view.
    pub timeline: Option<Timeline>,
    pub year: Option<YearLayout>,
    /// Whether the agenda is on show beside the page.
    pub has_agenda: bool,
    pub agenda: RectF,
    pub agenda_title: RectF,
    pub agenda_subtitle: RectF,
    pub agenda_view: RectF,
    pub agenda_rows: Vec<AgendaRow>,
    /// How far the agenda can scroll, in DIPs.
    pub agenda_max_scroll: f32,
    pub editor: Option<EditorLayout>,
    /// The Alarms section's list and editor, while it is on show.
    pub alarms: Option<AlarmsLayout>,
    pub timers: Option<TimersLayout>,
    pub stopwatch: Option<StopwatchLayout>,
    pub world: Option<WorldLayout>,
}

/// The parts of the window that only its size decides, in DIPs.
struct Frame {
    width: f32,
    height: f32,
    column_width: f32,
    grid: RectF,
    agenda: RectF,
}

impl Frame {
    fn new(width: u32, height: u32, scale: f32, with_agenda: bool) -> Self {
        let width = width as f32 / scale;
        let height = height as f32 / scale;
        let column_width = (width * 0.24).clamp(208.0, 240.0).round();
        let pane_width = (width - column_width).max(1.0);
        let content_height = (height - CONTENT_TOP - CONTENT_MARGIN).max(1.0);
        let agenda_width = if with_agenda {
            (pane_width * 0.30).clamp(216.0, 280.0).round()
        } else {
            0.0
        };
        let agenda = RectF::new(
            width - CONTENT_MARGIN - agenda_width,
            CONTENT_TOP,
            agenda_width,
            content_height,
        );
        let grid_x = column_width + CONTENT_MARGIN;
        let grid_right = if with_agenda {
            agenda.x - 12.0
        } else {
            width - CONTENT_MARGIN
        };
        let grid = RectF::new(
            grid_x,
            CONTENT_TOP,
            (grid_right - grid_x).max(7.0),
            content_height,
        );
        Self {
            width,
            height,
            column_width,
            grid,
            agenda,
        }
    }

    fn cell_height(&self) -> f32 {
        ((self.grid.height - WEEKDAYS_H) / 6.0).max(1.0)
    }

    fn lanes(&self) -> usize {
        let room = self.cell_height() - DAY_NUMBER_H - 2.0;
        (room / (LANE_H + LANE_GAP)).floor().max(0.0) as usize
    }
}

impl Layout {
    /// How many events a day of the month page has room for in a window this size.
    pub fn month_lanes(width: u32, height: u32, scale: f32) -> usize {
        Frame::new(width, height, scale, has_agenda(CalendarView::Month)).lanes()
    }

    pub fn new(
        width: u32,
        height: u32,
        scale: f32,
        section: Section,
        content: &Content<'_>,
    ) -> Self {
        let view = content.view;
        let with_agenda = has_agenda(view);
        let frame = Frame::new(width, height, scale, with_agenda);
        let (w, h) = (frame.width, frame.height);
        let px = |r: RectF| pixels(r, scale);

        // Sidebar.
        let column = px(RectF::new(0.0, 0.0, frame.column_width, h));
        let sidebar = px(RectF::new(
            SIDEBAR_INSET,
            SIDEBAR_INSET,
            frame.column_width - SIDEBAR_INSET * 2.0,
            (h - SIDEBAR_INSET * 2.0).max(0.0),
        ));
        let lights = TrafficLightsLayout::compute_at(
            sidebar.x + (15.0 * scale).round(),
            sidebar.y + (16.0 * scale).round(),
            scale,
            TrafficLightMetrics::MACOS_STANDARD,
            TrafficLightSide::Left,
        );
        let rows_top = lights.close.bottom() / scale + 20.0;
        let row_x = SIDEBAR_INSET * 2.0;
        let row_w = (frame.column_width - SIDEBAR_INSET * 4.0).max(1.0);
        let section_rows: Vec<SectionRow> = Section::ALL
            .iter()
            .enumerate()
            .map(|(index, &row_section)| SectionRow {
                section: row_section,
                rect: px(RectF::new(
                    row_x,
                    rows_top + index as f32 * SECTION_STRIDE,
                    row_w,
                    SECTION_ROW_H,
                )),
                ready: section_ready(row_section),
            })
            .collect();

        let mini_top = rows_top + Section::ALL.len() as f32 * SECTION_STRIDE + 14.0;
        let mini_cell_w = row_w / 7.0;
        let mini_days_top = mini_top + MINI_TITLE_H + MINI_WEEKDAYS_H;
        let mini_dates = month_grid(content.mini.year, content.mini.month, content.week_start);
        let mini = MiniMonth {
            month: content.mini.first_of_month(),
            title: px(RectF::new(
                row_x + 6.0,
                mini_top,
                row_w - 6.0 - 52.0,
                MINI_TITLE_H,
            )),
            prev: px(RectF::new(row_x + row_w - 48.0, mini_top + 1.0, 22.0, 22.0)),
            next: px(RectF::new(row_x + row_w - 24.0, mini_top + 1.0, 22.0, 22.0)),
            weekdays: std::array::from_fn(|col| {
                px(RectF::new(
                    row_x + col as f32 * mini_cell_w,
                    mini_top + MINI_TITLE_H,
                    mini_cell_w,
                    MINI_WEEKDAYS_H,
                ))
            }),
            days: std::array::from_fn(|index| {
                let (row, col) = (index / 7, index % 7);
                (
                    mini_dates[index],
                    px(RectF::new(
                        row_x + col as f32 * mini_cell_w,
                        mini_days_top + row as f32 * MINI_ROW_H,
                        mini_cell_w,
                        MINI_ROW_H,
                    )),
                )
            }),
        };

        let calendars_top = mini_days_top + 6.0 * MINI_ROW_H + 12.0;
        let calendars_title = px(RectF::new(row_x + 6.0, calendars_top, row_w - 12.0, 20.0));
        let calendar_rows: Vec<CalendarRow> = content
            .calendars
            .iter()
            .enumerate()
            .map(|(index, calendar)| {
                let y = calendars_top + 22.0 + index as f32 * CALENDAR_ROW_H;
                CalendarRow {
                    id: calendar.id,
                    rect: px(RectF::new(row_x, y, row_w, CALENDAR_ROW_H)),
                    check: px(RectF::new(
                        row_x + 7.0,
                        y + (CALENDAR_ROW_H - 14.0) * 0.5,
                        14.0,
                        14.0,
                    )),
                    label: px(RectF::new(row_x + 30.0, y, row_w - 36.0, CALENDAR_ROW_H)),
                }
            })
            // A short window drops the rows it has no room for.
            .filter(|row| row.rect.bottom() <= sidebar.bottom())
            .collect();

        // Toolbar: everything shares the traffic lights' centre line.
        let pane_x = frame.column_width;
        let pane = px(RectF::new(pane_x, 0.0, (w - pane_x).max(1.0), h));
        let center = (lights.close.center_y() / scale).round();
        // macOS 27 toolbar items (`ToolbarMetrics`): 36 pt tall, cells 36 wide, 9 apart.
        let item = ToolbarMetrics::ITEM;
        let cell = ToolbarMetrics::CELL;
        let gap = ToolbarMetrics::GAP;
        let top = center - item * 0.5;
        let add = px(RectF::new(pane_x + 10.0, top, cell, item));
        let nav_w = cell * 2.0;
        let nav_pill = px(RectF::new(w - CONTENT_MARGIN - nav_w, top, nav_w, item));
        let nav_half = (nav_pill.width * 0.5).round();
        let nav_back = RectF::new(nav_pill.x, nav_pill.y, nav_half, nav_pill.height);
        let nav_forward = RectF::new(
            nav_pill.x + nav_half,
            nav_pill.y,
            nav_pill.width - nav_half,
            nav_pill.height,
        );
        let today_w = 66.0;
        let today = px(RectF::new(
            w - CONTENT_MARGIN - nav_w - gap - today_w,
            top,
            today_w,
            item,
        ));
        let track_w = 248.0;
        let track_x = (pane_x + (w - pane_x - track_w) * 0.5)
            .min(w - CONTENT_MARGIN - nav_w - gap - today_w - 12.0 - track_w)
            .max(pane_x + 10.0 + cell + 12.0);
        let view_track = px(RectF::new(track_x, top, track_w, item));
        // Each segment is a cell the full height of the track; its pill is inset when drawn.
        let inset = (ToolbarMetrics::SEGMENT_INSET * scale).round();
        let segment_w = (view_track.width - inset * 2.0) / VIEWS.len() as f32;
        let view_segments = std::array::from_fn(|index| {
            let x0 = (view_track.x + inset + index as f32 * segment_w).round();
            let x1 = (view_track.x + inset + (index + 1) as f32 * segment_w).round();
            (
                VIEWS[index],
                RectF::new(x0, view_track.y, x1 - x0, view_track.height),
            )
        });
        let title = px(RectF::new(
            pane_x + CONTENT_MARGIN + 6.0,
            center + 22.0,
            (w - pane_x - CONTENT_MARGIN * 2.0 - 12.0).max(1.0),
            40.0,
        ));

        // The month page. Column and row edges are rounded once, so neighbours share them.
        let grid = px(frame.grid);
        let cell_w = frame.grid.width / 7.0;
        let cell_h = frame.cell_height();
        let xs: [f32; 8] =
            std::array::from_fn(|col| ((frame.grid.x + col as f32 * cell_w) * scale).round());
        let weeks_top = frame.grid.y + WEEKDAYS_H;
        let ys: [f32; 7] =
            std::array::from_fn(|row| ((weeks_top + row as f32 * cell_h) * scale).round());
        let weekdays = std::array::from_fn(|col| {
            RectF::new(xs[col], grid.y, xs[col + 1] - xs[col], ys[0] - grid.y)
        });
        let cells = std::array::from_fn(|index| {
            let (row, col) = (index / 7, index % 7);
            (
                content.page.days[index],
                RectF::new(
                    xs[col],
                    ys[row],
                    xs[col + 1] - xs[col],
                    ys[row + 1] - ys[row],
                ),
            )
        });
        // Only the month view has events in its days' cells.
        let lanes = if view == CalendarView::Month {
            frame.lanes()
        } else {
            0
        };
        let lane_rect = |row: usize, first: usize, last: usize, lane: usize| {
            let y = ys[row] + ((DAY_NUMBER_H + lane as f32 * (LANE_H + LANE_GAP)) * scale).round();
            RectF::new(
                xs[first],
                y,
                xs[last + 1] - xs[first],
                (LANE_H * scale).round(),
            )
        };
        let pad = (3.0 * scale).round();
        let mut chips = Vec::new();
        let mut more = Vec::new();
        let weeks = if view == CalendarView::Month {
            &content.page.weeks[..]
        } else {
            &[]
        };
        for (row, week) in weeks.iter().enumerate() {
            for chip in &week.chips {
                let (first, last) = (usize::from(chip.first_col), usize::from(chip.last_col));
                let mut rect = lane_rect(row, first, last, usize::from(chip.lane));
                // A bar that goes on past this piece runs to the cell's edge.
                let (left, right) = (
                    if chip.opens || !chip.bar { pad } else { 0.0 },
                    if chip.closes || !chip.bar { pad } else { 0.0 },
                );
                rect.x += left;
                rect.width = (rect.width - left - right).max(1.0);
                chips.push(ChipRect {
                    chip: *chip,
                    first_day: content.page.days[row * 7 + first],
                    rect,
                });
            }
            if lanes == 0 {
                continue;
            }
            for (col, &hidden) in week.hidden.iter().enumerate() {
                if hidden > 0 {
                    let mut rect = lane_rect(row, col, col, lanes - 1);
                    rect.x += pad;
                    rect.width = (rect.width - pad * 2.0).max(1.0);
                    more.push((content.page.days[row * 7 + col], hidden, rect));
                }
            }
        }

        // The selected day's agenda.
        let agenda = px(frame.agenda);
        let agenda_title = px(RectF::new(
            frame.agenda.x + 16.0,
            frame.agenda.y + 13.0,
            frame.agenda.width - 32.0,
            22.0,
        ));
        let agenda_subtitle = px(RectF::new(
            frame.agenda.x + 16.0,
            frame.agenda.y + 35.0,
            frame.agenda.width - 32.0,
            18.0,
        ));
        let view_dips = RectF::new(
            frame.agenda.x + 8.0,
            frame.agenda.y + AGENDA_HEADER_H,
            frame.agenda.width - 16.0,
            (frame.agenda.height - AGENDA_HEADER_H - 8.0).max(1.0),
        );
        let agenda_view = px(view_dips);
        let stride = AGENDA_ROW_H + AGENDA_ROW_GAP;
        let agenda_items = if with_agenda { content.agenda } else { &[] };
        let agenda_max_scroll =
            (agenda_items.len() as f32 * stride - AGENDA_ROW_GAP - view_dips.height).max(0.0);
        let scroll = content.agenda_scroll.clamp(0.0, agenda_max_scroll);
        let agenda_rows = agenda_items
            .iter()
            .enumerate()
            .map(|(index, &occurrence)| AgendaRow {
                occurrence,
                rect: px(RectF::new(
                    view_dips.x,
                    view_dips.y + index as f32 * stride - scroll,
                    view_dips.width,
                    AGENDA_ROW_H,
                )),
            })
            .collect();

        let timeline = match (view, content.grid) {
            (CalendarView::Week | CalendarView::Day, Some(grid)) => {
                Some(Timeline::new(frame.grid, grid, content.hours_scroll, scale))
            }
            _ => None,
        };
        let year = (view == CalendarView::Year).then(|| {
            let mut year = YearLayout::new(frame.grid, content.year, content.week_start, scale);
            year.marks = content.year_marks.to_vec();
            year
        });

        let editor = content.editor.map(|(editor, day)| {
            let anchor = match view {
                CalendarView::Month => cells
                    .iter()
                    .find(|(date, _)| *date == day)
                    .map(|&(_, rect)| rect),
                CalendarView::Week | CalendarView::Day => timeline.as_ref().and_then(|timeline| {
                    timeline.anchor(editor.id, editor.opened, editor.all_day, day)
                }),
                CalendarView::Year => year.as_ref().and_then(|year| year.day(day)),
            };
            editor_layout(editor, anchor, pane, w * scale, h * scale, scale)
        });
        // The sections other than the calendar: everything under the title.
        let area = RectF::new(
            frame.column_width + CONTENT_MARGIN,
            CONTENT_TOP,
            (w - frame.column_width - CONTENT_MARGIN * 2.0).max(1.0),
            (h - CONTENT_TOP - CONTENT_MARGIN).max(1.0),
        );
        let alarms = (section == Section::Alarms).then(|| {
            AlarmsLayout::new(
                area,
                content.alarms,
                content.alarms_scroll,
                content.alarm_editor,
                pane,
                scale,
            )
        });
        let clocks = &content.clocks;
        let timers = (section == Section::Timer)
            .then(|| TimersLayout::new(area, clocks.timers, clocks.timers_scroll, scale));
        let stopwatch = (section == Section::Stopwatch).then(|| {
            StopwatchLayout::new(
                area,
                clocks.laps,
                clocks.lap_under_way,
                clocks.laps_scroll,
                scale,
            )
        });
        let world = (section == Section::WorldClock).then(|| {
            let ids: Vec<ItemId> = clocks.cities.iter().map(|city| city.id).collect();
            WorldLayout::new(area, &ids, clocks.world_scroll, clocks.picker, pane, scale)
        });

        let mut layout = Self {
            scale,
            section,
            view,
            column,
            lights,
            section_rows,
            mini,
            calendars_title,
            calendar_rows,
            pane,
            add,
            view_track,
            view_segments,
            today,
            nav_pill,
            nav_back,
            nav_forward,
            title,
            grid,
            weekdays,
            cells,
            chips,
            more,
            timeline,
            year,
            has_agenda: with_agenda,
            agenda,
            agenda_title,
            agenda_subtitle,
            agenda_view,
            agenda_rows,
            agenda_max_scroll,
            editor,
            alarms,
            timers,
            stopwatch,
            world,
        };
        if let (Some((x, y)), Some(card)) = (content.card_at, layout.floating_card()) {
            card.place((x * scale, y * scale), w * scale, h * scale, scale);
        }
        layout
    }

    /// The card open over the window.
    fn floating_card(&mut self) -> Option<&mut dyn FloatingCard> {
        match self.section {
            Section::Calendar => self.editor.as_mut().map(|card| card as _),
            Section::Alarms => {
                let card = self.alarms.as_mut()?.editor.as_mut()?;
                Some(card)
            }
            Section::WorldClock => {
                let card = self.world.as_mut()?.picker.as_mut()?;
                Some(card)
            }
            Section::Timer | Section::Stopwatch => None,
        }
    }

    /// Where the card open over the window is.
    pub fn card(&self) -> Option<RectF> {
        match self.section {
            Section::Calendar => Some(self.editor.as_ref()?.card),
            Section::Alarms => Some(self.alarms.as_ref()?.editor.as_ref()?.card),
            Section::WorldClock => Some(self.world.as_ref()?.picker.as_ref()?.card),
            Section::Timer | Section::Stopwatch => None,
        }
    }

    /// The day of the page at a point: a day of the month, or the day whose column of hours
    /// the point is over.
    pub fn day_at(&self, x: f32, y: f32) -> Option<Date> {
        match self.view {
            CalendarView::Month => self.month_day_at(x, y),
            CalendarView::Week | CalendarView::Day => self.timeline.as_ref()?.day_at(x, y),
            CalendarView::Year => None,
        }
    }

    fn month_day_at(&self, x: f32, y: f32) -> Option<Date> {
        self.cells
            .iter()
            .find(|(_, rect)| rect.contains(x, y))
            .map(|&(date, _)| date)
    }

    /// How wide one day of the page is.
    pub fn day_width(&self) -> f32 {
        match (&self.timeline, self.view) {
            (Some(timeline), CalendarView::Week | CalendarView::Day) => timeline.columns[0].1.width,
            (_, CalendarView::Year) => (self.grid.width / 7.0).round(),
            _ => self.cells[0].1.width,
        }
    }

    /// Where the page shows the days from `first`, `days` of them: their cells, their columns
    /// of hours or their days in the year, together. For the zoom between two views.
    pub fn span_rect(&self, first: Date, days: i64) -> Option<RectF> {
        let mut span: Option<RectF> = None;
        for offset in 0..days.max(1) {
            let day = first.add_days(offset);
            let rect = match self.view {
                CalendarView::Month => self.cell(day),
                CalendarView::Week | CalendarView::Day => self
                    .timeline
                    .as_ref()
                    .and_then(|timeline| timeline.column(day)),
                CalendarView::Year => self.year.as_ref().and_then(|year| year.day(day)),
            };
            if let Some(rect) = rect {
                span = Some(span.map_or(rect, |span| {
                    let (x, y) = (span.x.min(rect.x), span.y.min(rect.y));
                    RectF::new(
                        x,
                        y,
                        span.right().max(rect.right()) - x,
                        span.bottom().max(rect.bottom()) - y,
                    )
                }));
            }
        }
        span
    }

    pub fn cell(&self, day: Date) -> Option<RectF> {
        self.cells
            .iter()
            .find(|(date, _)| *date == day)
            .map(|&(_, rect)| rect)
    }

    /// What is at a point, topmost first.
    pub fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        match self.section {
            Section::Alarms => return self.alarms_hit(x, y),
            Section::Timer | Section::Stopwatch | Section::WorldClock => {
                return self.clock_hit(x, y);
            }
            Section::Calendar => {}
        }
        if let Some(editor) = &self.editor
            && editor.card.contains(x, y)
        {
            let field = editor
                .fields
                .iter()
                .find(|(field, rect)| editor.active.contains(field) && rect.contains(x, y));
            return Some(Hit::Editor(match field {
                Some(&(field, rect))
                    if matches!(
                        field,
                        EditorField::Repeat | EditorField::Alert | EditorField::Calendar
                    ) && EditorLayout::previous_zone(rect).contains(x, y) =>
                {
                    EditorHit::Previous(field)
                }
                Some(&(field, _)) => EditorHit::Field(field),
                None => EditorHit::Card,
            }));
        }
        if x < self.pane.x {
            return self.sidebar_hit(x, y);
        }
        if self.add.contains(x, y) {
            return Some(Hit::Add);
        }
        if self.today.contains(x, y) {
            return Some(Hit::Today);
        }
        if self.nav_back.contains(x, y) {
            return Some(Hit::Nav(NavButton::Back));
        }
        if self.nav_forward.contains(x, y) {
            return Some(Hit::Nav(NavButton::Forward));
        }
        if let Some(&(view, _)) = self
            .view_segments
            .iter()
            .find(|(_, rect)| rect.contains(x, y))
        {
            return Some(Hit::View(view));
        }
        if self.has_agenda && self.agenda_view.contains(x, y) {
            return self
                .agenda_rows
                .iter()
                .find(|row| row.rect.contains(x, y))
                .map(|row| Hit::Agenda {
                    event: row.occurrence.event,
                    start: row.occurrence.start,
                });
        }
        match self.view {
            CalendarView::Week | CalendarView::Day => {
                return self.timeline.as_ref()?.hit(x, y);
            }
            CalendarView::Year => return self.year.as_ref()?.hit(x, y),
            CalendarView::Month => {}
        }
        let day = self.month_day_at(x, y)?;
        if let Some(chip) = self.chips.iter().find(|chip| chip.rect.contains(x, y)) {
            return Some(Hit::Chip {
                event: chip.chip.event,
                start: chip.chip.start,
                day,
            });
        }
        if self.more.iter().any(|(_, _, rect)| rect.contains(x, y)) {
            return Some(Hit::More(day));
        }
        Some(Hit::Day(day))
    }

    /// The Alarms section: the editor's card over everything, then the sidebar, the "+" and
    /// the list (which does not answer under an open editor).
    fn alarms_hit(&self, x: f32, y: f32) -> Option<Hit> {
        let alarms = self.alarms.as_ref()?;
        if alarms
            .editor
            .as_ref()
            .is_some_and(|card| card.card.contains(x, y))
        {
            return alarms.hit(x, y).map(Hit::Alarm);
        }
        if x < self.pane.x {
            return self.sidebar_hit(x, y);
        }
        if self.add.contains(x, y) {
            return Some(Hit::Add);
        }
        alarms.hit(x, y).map(Hit::Alarm)
    }

    /// The Timer, Stopwatch and World Clock sections: the city picker's card over everything,
    /// then the sidebar, the "+" and the section's own controls.
    fn clock_hit(&self, x: f32, y: f32) -> Option<Hit> {
        if let Some(world) = &self.world
            && world
                .picker
                .as_ref()
                .is_some_and(|card| card.card.contains(x, y))
        {
            return world.hit(x, y).map(Hit::World);
        }
        if x < self.pane.x {
            return self.sidebar_hit(x, y);
        }
        if has_add(self.section) && self.add.contains(x, y) {
            return Some(Hit::Add);
        }
        match self.section {
            Section::Timer => self.timers.as_ref()?.hit(x, y).map(Hit::Timer),
            Section::Stopwatch => self.stopwatch.as_ref()?.hit(x, y).map(Hit::Stopwatch),
            Section::WorldClock => self.world.as_ref()?.hit(x, y).map(Hit::World),
            _ => None,
        }
    }

    fn sidebar_hit(&self, x: f32, y: f32) -> Option<Hit> {
        if let Some(row) = self
            .section_rows
            .iter()
            .find(|row| row.ready && row.rect.contains(x, y))
        {
            return Some(Hit::Section(row.section));
        }
        // The small month and the calendars belong to the Calendar section.
        if self.section != Section::Calendar {
            return None;
        }
        if self.mini.prev.contains(x, y) {
            return Some(Hit::MiniPrev);
        }
        if self.mini.next.contains(x, y) {
            return Some(Hit::MiniNext);
        }
        if let Some(&(date, _)) = self.mini.days.iter().find(|(_, rect)| rect.contains(x, y)) {
            return Some(Hit::MiniDay(date));
        }
        self.calendar_rows
            .iter()
            .find(|row| row.rect.contains(x, y))
            .map(|row| Hit::CalendarToggle(row.id))
    }

    /// Where a hit is drawn: what its focus ring goes around.
    pub fn rect_of(&self, hit: Hit) -> Option<RectF> {
        match hit {
            Hit::Add => Some(self.add),
            Hit::Today => Some(self.today),
            Hit::MiniPrev => Some(self.mini.prev),
            Hit::MiniNext => Some(self.mini.next),
            Hit::Nav(NavButton::Back) => Some(self.nav_back),
            Hit::Nav(NavButton::Forward) => Some(self.nav_forward),
            Hit::View(view) => self
                .view_segments
                .iter()
                .find(|(id, _)| *id == view)
                .map(|&(_, rect)| rect),
            Hit::CalendarToggle(id) => self
                .calendar_rows
                .iter()
                .find(|row| row.id == id)
                .map(|row| row.rect),
            Hit::Agenda { event, start } => self
                .agenda_rows
                .iter()
                .find(|row| row.occurrence.event == event && row.occurrence.start == start)
                .map(|row| row.rect),
            Hit::Day(day) | Hit::More(day) => match self.view {
                CalendarView::Month => self.cell(day),
                _ => self.timeline.as_ref()?.strip_cell(day),
            },
            Hit::Chip { event, start, .. } => match self.view {
                CalendarView::Month => self
                    .chips
                    .iter()
                    .find(|chip| chip.chip.event == event && chip.chip.start == start)
                    .map(|chip| chip.rect),
                _ => self
                    .timeline
                    .as_ref()?
                    .bars
                    .iter()
                    .find(|bar| bar.chip.event == event && bar.chip.start == start)
                    .map(|bar| bar.rect),
            },
            Hit::Block { event, start, .. } | Hit::BlockEnd { event, start, .. } => {
                self.timeline.as_ref()?.block_on_show(event, start)
            }
            Hit::DayHeader(day) => self.timeline.as_ref()?.header(day),
            Hit::YearMonth(month) => self.year.as_ref()?.month(month).map(|month| month.title),
            Hit::YearDay(day) => self.year.as_ref()?.day(day),
            Hit::Alarm(hit) => self.alarms.as_ref()?.rect_of(hit),
            Hit::Timer(hit) => self.timers.as_ref()?.rect_of(hit),
            Hit::Stopwatch(hit) => Some(self.stopwatch.as_ref()?.rect_of(hit)),
            Hit::World(hit) => self.world.as_ref()?.rect_of(hit),
            _ => None,
        }
    }

    /// What Tab walks through while the editor is closed, in order.
    pub fn focus_order(&self) -> Vec<Hit> {
        if let Some(stopwatch) = &self.stopwatch {
            return stopwatch
                .focus_order()
                .into_iter()
                .map(Hit::Stopwatch)
                .collect();
        }
        let mut order = vec![Hit::Add];
        if let Some(alarms) = &self.alarms {
            order.extend(alarms.focus_order().into_iter().map(Hit::Alarm));
            return order;
        }
        if let Some(timers) = &self.timers {
            order.extend(timers.focus_order().into_iter().map(Hit::Timer));
            return order;
        }
        if let Some(world) = &self.world {
            order.extend(world.focus_order().into_iter().map(Hit::World));
            return order;
        }
        order.extend(VIEWS.iter().map(|&view| Hit::View(view)));
        order.extend([
            Hit::Today,
            Hit::Nav(NavButton::Back),
            Hit::Nav(NavButton::Forward),
        ]);
        order.extend(
            self.calendar_rows
                .iter()
                .map(|row| Hit::CalendarToggle(row.id)),
        );
        // The page's own stops: the week's days and its events on show, the year's months.
        if let (CalendarView::Week, Some(timeline)) = (self.view, &self.timeline) {
            order.extend(timeline.headers.iter().map(|&(day, _)| Hit::DayHeader(day)));
            for bar in &timeline.bars {
                let hit = Hit::Chip {
                    event: bar.chip.event,
                    start: bar.chip.start,
                    day: bar.first_day,
                };
                if !order.contains(&hit) {
                    order.push(hit);
                }
            }
            for placed in &timeline.blocks {
                let (event, start) = (placed.block.event, placed.block.start);
                let seen = order.iter().any(|stop| {
                    matches!(*stop, Hit::Block { event: e, start: s, .. } if e == event && s == start)
                });
                if !seen && timeline.block_on_show(event, start).is_some() {
                    order.push(Hit::Block {
                        event,
                        start,
                        day: timeline.date_of(placed.block.day),
                    });
                }
            }
        }
        if let Some(year) = &self.year {
            order.extend(year.months.iter().map(|month| Hit::YearMonth(month.month)));
        }
        order.extend(self.agenda_rows.iter().map(|row| Hit::Agenda {
            event: row.occurrence.event,
            start: row.occurrence.start,
        }));
        order
    }

    /// Whether a point drags the window: the empty toolbar, above the page.
    pub fn is_drag_area(&self, x: f32, y: f32) -> bool {
        x >= self.pane.x
            && y < self.title.y
            && self.hit(x, y).is_none()
            && !self.view_track.contains(x, y)
            && !self.nav_pill.contains(x, y)
    }
}

impl SidebarRows<Section> for Layout {
    fn current(&self) -> Section {
        self.section
    }

    fn row_center(&self, section: Section) -> Option<f32> {
        self.section_rows
            .iter()
            .find(|row| row.section == section)
            .map(|row| row.rect.center_y())
    }
}

/// The editor's card, beside the day it points at, and everything on it.
fn editor_layout(
    editor: &Editor,
    anchor: Option<RectF>,
    pane: RectF,
    width: f32,
    height: f32,
    s: f32,
) -> EditorLayout {
    let rows: f32 = 8.0;
    // Asked "delete which?", the question takes a line of its own over the answers.
    let prompt_h = if editor.confirm_delete { 30.0 } else { 0.0 };
    let buttons_top = EDITOR_ROWS_TOP + rows * EDITOR_ROW_H + 12.0 + prompt_h;
    let card_w = (EDITOR_W * s).round();
    let card_h = ((buttons_top + 30.0 + 14.0) * s).round();
    let margin = (12.0 * s).round();
    let gap = (8.0 * s).round();
    let x = match anchor {
        Some(cell) if cell.right() + gap + card_w <= width - margin => cell.right() + gap,
        Some(cell) if cell.x - gap - card_w >= pane.x + margin => cell.x - gap - card_w,
        // Too wide to sit beside (a day's hours): over the side that leaves more of it clear.
        Some(cell) if cell.center_x() < pane.x + pane.width * 0.5 => width - margin - card_w,
        Some(_) => pane.x + margin,
        None => pane.x + ((pane.width - card_w) * 0.5).round(),
    };
    let y = anchor.map_or((height - card_h) * 0.5, |cell| cell.y - (24.0 * s).round());
    let x = x
        .clamp(margin, (width - card_w - margin).max(margin))
        .round();
    let y = y
        .clamp(margin, (height - card_h - margin).max(margin))
        .round();
    let card = RectF::new(x, y, card_w, card_h);
    // Positions inside the card, from DIPs.
    let at = |dx: f32, dy: f32, w: f32, h: f32| {
        let x0 = (x + dx * s).round();
        let y0 = (y + dy * s).round();
        RectF::new(
            x0,
            y0,
            ((x + (dx + w) * s).round() - x0).max(1.0),
            ((y + (dy + h) * s).round() - y0).max(1.0),
        )
    };
    let inner = EDITOR_W - 32.0;
    let right = EDITOR_W - 16.0;
    let row_y = |row: usize| EDITOR_ROWS_TOP + row as f32 * EDITOR_ROW_H;
    let label = |row: usize| at(16.0, row_y(row), EDITOR_LABEL_W, EDITOR_ROW_H);
    let control = |row: usize, w: f32, from_right: f32| {
        at(
            right - from_right - w,
            row_y(row) + 3.0,
            w,
            EDITOR_ROW_H - 6.0,
        )
    };
    use EditorField::*;
    let mut fields = vec![(Title, at(12.0, 12.0, EDITOR_W - 24.0, 34.0))];
    let mut labels = Vec::new();

    labels.push((AllDay, label(0)));
    fields.push((
        AllDay,
        at(
            right - switch::TRACK_WIDTH,
            row_y(0) + (EDITOR_ROW_H - switch::TRACK_HEIGHT) * 0.5,
            switch::TRACK_WIDTH,
            switch::TRACK_HEIGHT,
        ),
    ));
    let (date_w, time_w) = (104.0, 82.0);
    for (row, date, time) in [(1, StartDate, StartTime), (2, EndDate, EndTime)] {
        labels.push((date, label(row)));
        if editor.all_day {
            fields.push((date, control(row, date_w, 0.0)));
        } else {
            fields.push((date, control(row, date_w, time_w + 6.0)));
            fields.push((time, control(row, time_w, 0.0)));
        }
    }
    for (row, field) in [(3, Repeat), (4, Alert), (5, Calendar)] {
        labels.push((field, label(row)));
        fields.push((field, control(row, 192.0, 0.0)));
    }
    for (row, field) in [(6, Location), (7, Notes)] {
        labels.push((field, label(row)));
        fields.push((field, control(row, inner - EDITOR_LABEL_W, 0.0)));
    }

    let button = |w: f32, from_right: f32| at(right - from_right - w, buttons_top, w, 30.0);
    let mut prompt = None;
    if editor.confirm_delete {
        prompt = Some(at(16.0, buttons_top - prompt_h - 2.0, inner, 26.0));
        fields.push((Cancel, button(84.0, 222.0)));
        fields.push((DeleteThis, button(112.0, 104.0)));
        fields.push((DeleteAll, button(98.0, 0.0)));
    } else {
        if editor.id.is_some() {
            fields.push((Delete, at(16.0, buttons_top, 78.0, 30.0)));
        }
        fields.push((Cancel, button(88.0, 86.0)));
        fields.push((Save, button(80.0, 0.0)));
    }
    EditorLayout {
        card,
        anchor,
        rule: at(16.0, 50.0, inner, 1.0),
        button_rule: at(16.0, buttons_top - prompt_h - 8.0, inner, 1.0),
        labels,
        fields,
        active: editor.fields(),
        prompt,
    }
}

pub(super) fn pixels(r: RectF, scale: f32) -> RectF {
    let x = (r.x * scale).round();
    let y = (r.y * scale).round();
    RectF::new(
        x,
        y,
        ((r.right() * scale).round() - x).max(1.0),
        ((r.bottom() * scale).round() - y).max(1.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::Language;
    use shell_core::calendar::{CalendarData, Event, day_agenda, marked_days};

    use super::super::timeline::{STRIP_LANES, scroll_to_minute};

    const DEC: Date = Date::new(2026, 12, 1);
    const DAY: Date = Date::new(2026, 12, 7);

    fn data() -> CalendarData {
        let mut data = CalendarData::default();
        data.ensure_calendars(&[
            ("Pessoal", 0xFF_0A84FF),
            ("Trabalho", 0xFF_AF52DE),
            ("Família", 0xFF_34C759),
        ]);
        for (title, hour) in [("Academia", 7), ("Dentista", 15)] {
            let id = data.new_id();
            data.events.push(Event {
                id,
                calendar: data.calendars[0].id,
                title: title.into(),
                start: DAY.at(hour, 0),
                end: DAY.at(hour + 1, 0),
                ..Event::default()
            });
        }
        data
    }

    fn layout_at(
        data: &CalendarData,
        width: u32,
        height: u32,
        scale: f32,
        editor: Option<&Editor>,
    ) -> Layout {
        layout_in(data, CalendarView::Month, width, height, scale, editor)
    }

    /// The window in `view`, around `DAY`, its hours scrolled to 07:00.
    fn layout_in(
        data: &CalendarData,
        view: CalendarView,
        width: u32,
        height: u32,
        scale: f32,
        editor: Option<&Editor>,
    ) -> Layout {
        let lanes = Layout::month_lanes(width, height, scale);
        let page = MonthPage::new(data, DEC, Weekday::Sunday, lanes);
        let agenda = day_agenda(data, DAY);
        let grid = match view {
            CalendarView::Week => Some(TimeGrid::new(
                data,
                DAY.start_of_week(Weekday::Sunday),
                7,
                STRIP_LANES,
            )),
            CalendarView::Day => Some(TimeGrid::new(data, DAY, 1, STRIP_LANES)),
            _ => None,
        };
        let year_marks = marked_days(data, Date::new(2026, 1, 1), Date::new(2027, 1, 1));
        Layout::new(
            width,
            height,
            scale,
            Section::Calendar,
            &Content {
                view,
                page: &page,
                grid: grid.as_ref(),
                hours_scroll: scroll_to_minute(7 * 60),
                year: 2026,
                year_marks: &year_marks,
                mini: DEC,
                week_start: Weekday::Sunday,
                calendars: &data.calendars,
                agenda: &agenda,
                agenda_scroll: 0.0,
                editor: editor.map(|editor| (editor, DAY)),
                alarms: &[],
                alarms_scroll: 0.0,
                alarm_editor: None,
                card_at: None,
                clocks: ClockContent::default(),
            },
        )
    }

    fn inside(outer: RectF, inner: RectF) -> bool {
        inner.x >= outer.x - 0.5
            && inner.y >= outer.y - 0.5
            && inner.right() <= outer.right() + 0.5
            && inner.bottom() <= outer.bottom() + 0.5
    }

    #[test]
    fn the_window_is_laid_out_without_overlaps_at_every_size_and_scale() {
        let data = data();
        for (width, height, scale) in [
            (1040, 700, 1.0),
            (880, 560, 1.0),
            (1560, 1050, 1.5),
            (1320, 840, 1.5),
            (2080, 1400, 2.0),
            (1760, 1120, 2.0),
            (2560, 1400, 1.0),
        ] {
            let layout = layout_at(&data, width, height, scale, None);
            let window = RectF::new(0.0, 0.0, width as f32, height as f32);
            let at = format!("{width}x{height}@{scale}");
            // Toolbar: left to right, nothing touching.
            assert!(layout.add.x >= layout.pane.x, "{at}");
            assert!(layout.add.right() < layout.view_track.x, "{at}");
            assert!(layout.view_track.right() < layout.today.x, "{at}");
            assert!(layout.today.right() < layout.nav_pill.x, "{at}");
            assert!(layout.nav_pill.right() <= window.right(), "{at}");
            assert!(layout.title.bottom() <= layout.grid.y + 0.5, "{at}");
            // Page and agenda side by side inside the pane.
            assert!(
                layout.grid.x >= layout.pane.x && layout.grid.right() < layout.agenda.x,
                "{at}"
            );
            assert!(inside(window, layout.agenda), "{at}");
            assert!(inside(layout.agenda, layout.agenda_view), "{at}");
            // The 42 days tile the page under the weekday names.
            for index in 0..42 {
                let (_, cell) = layout.cells[index];
                assert!(inside(layout.grid, cell), "{at} cell {index}");
                if index % 7 > 0 {
                    assert_eq!(
                        layout.cells[index - 1].1.right(),
                        cell.x,
                        "{at} cell {index}"
                    );
                }
                if index >= 7 {
                    assert_eq!(
                        layout.cells[index - 7].1.bottom(),
                        cell.y,
                        "{at} cell {index}"
                    );
                }
            }
            assert!(Layout::month_lanes(width, height, scale) >= 1, "{at}");
            // Sidebar: everything inside its column, top to bottom.
            let last_section = layout.section_rows.last().unwrap().rect;
            assert!(
                layout.lights.close.bottom() < layout.section_rows[0].rect.y,
                "{at}"
            );
            assert!(last_section.bottom() < layout.mini.title.y, "{at}");
            assert!(
                layout.mini.days[41].1.bottom() < layout.calendars_title.y,
                "{at}"
            );
            assert_eq!(layout.calendar_rows.len(), 3, "{at}");
            for row in &layout.calendar_rows {
                assert!(inside(layout.column, row.rect), "{at}");
            }
            assert!(layout.mini.next.right() <= layout.column.right(), "{at}");
        }
    }

    #[test]
    fn a_days_events_are_placed_in_its_cell_and_found_under_the_pointer() {
        let data = data();
        let layout = layout_at(&data, 1040, 700, 1.0, None);
        let cell = layout.cell(DAY).unwrap();
        assert_eq!(layout.chips.len(), 2);
        for chip in &layout.chips {
            assert!(inside(cell, chip.rect), "{:?} in {cell:?}", chip.rect);
            assert_eq!(chip.first_day, DAY);
        }
        assert!(layout.chips[0].rect.bottom() <= layout.chips[1].rect.y);
        let first = layout.chips[0];
        let (x, y) = (first.rect.center_x(), first.rect.center_y());
        assert_eq!(
            layout.hit(x, y),
            Some(Hit::Chip {
                event: first.chip.event,
                start: DAY.at(7, 0),
                day: DAY,
            })
        );
        // The day's number band and the room under its events are the day itself.
        assert_eq!(layout.hit(cell.x + 4.0, cell.y + 4.0), Some(Hit::Day(DAY)));
        assert_eq!(
            layout.hit(cell.center_x(), cell.bottom() - 3.0),
            Some(Hit::Day(DAY))
        );
        // The agenda lists the same two, in order.
        assert_eq!(layout.agenda_rows.len(), 2);
        let row = layout.agenda_rows[1];
        assert_eq!(
            layout.hit(row.rect.center_x(), row.rect.center_y()),
            Some(Hit::Agenda {
                event: row.occurrence.event,
                start: DAY.at(15, 0),
            })
        );
    }

    #[test]
    fn toolbar_sidebar_and_small_month_answer_the_pointer() {
        let data = data();
        let layout = layout_at(&data, 1040, 700, 1.0, None);
        let center = |r: RectF| (r.center_x(), r.center_y());
        let hit = |r: RectF| layout.hit(center(r).0, center(r).1);
        assert_eq!(hit(layout.add), Some(Hit::Add));
        assert_eq!(hit(layout.today), Some(Hit::Today));
        assert_eq!(hit(layout.nav_back), Some(Hit::Nav(NavButton::Back)));
        assert_eq!(hit(layout.nav_forward), Some(Hit::Nav(NavButton::Forward)));
        assert_eq!(
            hit(layout.view_segments[2].1),
            Some(Hit::View(CalendarView::Month))
        );
        assert_eq!(
            hit(layout.section_rows[0].rect),
            Some(Hit::Section(Section::Calendar))
        );
        assert_eq!(
            hit(layout.section_rows[1].rect),
            Some(Hit::Section(Section::Alarms))
        );
        // Every section takes clicks.
        for (row, section) in layout.section_rows.iter().zip(Section::ALL) {
            assert_eq!(hit(row.rect), Some(Hit::Section(section)));
        }
        assert_eq!(hit(layout.mini.prev), Some(Hit::MiniPrev));
        assert_eq!(hit(layout.mini.next), Some(Hit::MiniNext));
        let (date, rect) = layout.mini.days[8];
        assert_eq!(date, DAY);
        assert_eq!(hit(rect), Some(Hit::MiniDay(DAY)));
        let row = layout.calendar_rows[1];
        assert_eq!(
            hit(row.rect),
            Some(Hit::CalendarToggle(data.calendars[1].id))
        );
        // The empty toolbar drags the window; its controls do not.
        let gap_x = (layout.add.right() + layout.view_track.x) * 0.5;
        assert!(layout.is_drag_area(gap_x, layout.add.center_y()));
        assert!(!layout.is_drag_area(layout.add.center_x(), layout.add.center_y()));
        assert!(!layout.is_drag_area(layout.view_track.x + 1.0, layout.view_track.center_y()));
        assert!(!layout.is_drag_area(layout.grid.center_x(), layout.grid.center_y()));
        // Tab reaches every control once.
        let order = layout.focus_order();
        // Add, the four views, Today, back and forward; the calendars; the day's events.
        assert_eq!(order.len(), 8 + 3 + 2);
        for hit in order {
            assert!(layout.rect_of(hit).is_some(), "{hit:?}");
        }
    }

    #[test]
    fn the_editor_card_stays_in_the_window_and_covers_what_is_under_it() {
        let data = data();
        let mut editor = Editor::new_event(&data, DAY.at(9, 0), Language::PtBr, true);
        for (width, height, scale) in [(1040, 700, 1.0), (880, 560, 1.0), (1760, 1120, 2.0)] {
            let layout = layout_at(&data, width, height, scale, Some(&editor));
            let card = layout.editor.as_ref().unwrap();
            let window = RectF::new(0.0, 0.0, width as f32, height as f32);
            assert!(inside(window, card.card), "{width}x{height}");
            assert_eq!(card.anchor, layout.cell(DAY));
            for (field, rect) in &card.fields {
                assert!(inside(card.card, *rect), "{field:?} at {width}x{height}");
            }
            // Fields never overlap one another.
            for (i, (a, ra)) in card.fields.iter().enumerate() {
                for (b, rb) in &card.fields[i + 1..] {
                    let apart = ra.right() <= rb.x
                        || rb.right() <= ra.x
                        || ra.bottom() <= rb.y
                        || rb.bottom() <= ra.y;
                    assert!(apart, "{a:?} overlaps {b:?} at {width}x{height}");
                }
            }
            assert_eq!(
                card.fields
                    .iter()
                    .map(|(field, _)| *field)
                    .collect::<Vec<_>>(),
                editor.fields()
            );
            let (x, y) = (card.card.x + 3.0, card.card.y + 3.0);
            assert_eq!(layout.hit(x, y), Some(Hit::Editor(EditorHit::Card)));
            let repeat = card.field(EditorField::Repeat).unwrap();
            assert_eq!(
                layout.hit(repeat.x + 4.0, repeat.center_y()),
                Some(Hit::Editor(EditorHit::Previous(EditorField::Repeat)))
            );
            assert_eq!(
                layout.hit(repeat.right() - 4.0, repeat.center_y()),
                Some(Hit::Editor(EditorHit::Field(EditorField::Repeat)))
            );
        }
        // All day hides the times; confirming a delete swaps the buttons.
        editor.set_all_day(true);
        let layout = layout_at(&data, 1040, 700, 1.0, Some(&editor));
        let card = layout.editor.as_ref().unwrap();
        assert!(card.field(EditorField::StartTime).is_none());
        assert!(card.field(EditorField::StartDate).is_some());
        assert!(card.prompt.is_none());
        editor.confirm_delete = true;
        let layout = layout_at(&data, 1040, 700, 1.0, Some(&editor));
        let card = layout.editor.as_ref().unwrap();
        assert!(card.prompt.is_some() && card.field(EditorField::Save).is_none());
        // The rest stays on show, and only the answers take a click.
        let title = card.field(EditorField::Title).unwrap();
        assert_eq!(
            layout.hit(title.center_x(), title.center_y()),
            Some(Hit::Editor(EditorHit::Card))
        );
        let this = card.field(EditorField::DeleteThis).unwrap();
        assert!(card.prompt.unwrap().bottom() <= this.y);
        assert_eq!(
            layout.hit(this.center_x(), this.center_y()),
            Some(Hit::Editor(EditorHit::Field(EditorField::DeleteThis)))
        );
        for (field, rect) in &card.fields {
            assert!(inside(card.card, *rect), "{field:?} while confirming");
        }
    }

    #[test]
    fn events_that_do_not_fit_leave_a_count_in_the_last_lane() {
        let mut data = data();
        for hour in 8..14 {
            let id = data.new_id();
            data.events.push(Event {
                id,
                title: format!("Extra {hour}"),
                start: DAY.at(hour, 0),
                end: DAY.at(hour + 1, 0),
                ..Event::default()
            });
        }
        let layout = layout_at(&data, 1040, 700, 1.0, None);
        let cell = layout.cell(DAY).unwrap();
        let lanes = Layout::month_lanes(1040, 700, 1.0);
        assert_eq!(layout.chips.len(), lanes - 1);
        let &(day, hidden, rect) = layout.more.first().unwrap();
        assert_eq!((day, usize::from(hidden)), (DAY, 8 - (lanes - 1)));
        assert!(inside(cell, rect));
        assert!(layout.chips.iter().all(|chip| chip.rect.bottom() <= rect.y));
        assert_eq!(
            layout.hit(rect.center_x(), rect.center_y()),
            Some(Hit::More(DAY))
        );
        // The agenda scrolls when the day has more than fits.
        let layout = layout_at(&data, 880, 560, 1.0, None);
        assert!(layout.agenda_max_scroll > 0.0);
    }

    #[test]
    fn the_week_and_the_year_take_the_agendas_room_and_the_day_keeps_it() {
        let data = data();
        for (width, height, scale) in [(1040, 700, 1.0), (1320, 840, 1.5), (1760, 1120, 2.0)] {
            let at = format!("{width}x{height}@{scale}");
            let month = layout_in(&data, CalendarView::Month, width, height, scale, None);
            for view in VIEWS {
                let layout = layout_in(&data, view, width, height, scale, None);
                assert_eq!(layout.has_agenda, has_agenda(view), "{at} {view:?}");
                if layout.has_agenda {
                    assert_eq!(layout.grid, month.grid, "{at} {view:?}");
                    assert!(layout.grid.right() < layout.agenda.x, "{at} {view:?}");
                } else {
                    assert!(layout.grid.width > month.grid.width, "{at} {view:?}");
                    assert!(layout.agenda_rows.is_empty(), "{at} {view:?}");
                    // Nothing of the agenda answers the pointer where it is not.
                    let (x, y) = (month.agenda.center_x(), month.agenda.center_y());
                    assert!(
                        !matches!(layout.hit(x, y), Some(Hit::Agenda { .. })),
                        "{at} {view:?}"
                    );
                }
                assert!(
                    layout.title.bottom() <= layout.grid.y + 0.5,
                    "{at} {view:?}"
                );
                match view {
                    CalendarView::Week | CalendarView::Day => {
                        let timeline = layout.timeline.as_ref().expect("the hours");
                        assert!(inside(layout.grid, timeline.area), "{at} {view:?}");
                        assert!(layout.year.is_none() && layout.chips.is_empty());
                    }
                    CalendarView::Year => {
                        let year = layout.year.as_ref().expect("the year");
                        assert!(inside(layout.grid, year.area), "{at}");
                        for month in &year.months {
                            assert!(inside(year.area, month.rect), "{at}");
                        }
                        assert!(layout.timeline.is_none() && layout.chips.is_empty());
                    }
                    CalendarView::Month => assert!(layout.timeline.is_none()),
                }
            }
        }
    }

    #[test]
    fn the_week_answers_the_pointer_by_day_hour_and_event() {
        let mut data = data();
        let id = data.new_id();
        data.events.push(Event {
            id,
            calendar: data.calendars[1].id,
            title: "Feira".into(),
            start: DAY.midnight(),
            end: DAY.add_days(2).midnight(),
            all_day: true,
            ..Event::default()
        });
        let layout = layout_in(&data, CalendarView::Week, 1040, 700, 1.0, None);
        let timeline = layout.timeline.as_ref().unwrap();
        assert_eq!(timeline.columns.len(), 7);
        assert_eq!(timeline.columns[1].0, DAY);
        // A day's name leads to that day.
        let header = timeline.header(DAY).unwrap();
        assert_eq!(
            layout.hit(header.center_x(), header.center_y()),
            Some(Hit::DayHeader(DAY))
        );
        // The whole-day event is a bar across its two days of the strip.
        let bar = timeline
            .bars
            .iter()
            .find(|bar| bar.chip.event == id)
            .unwrap();
        assert!(bar.rect.width > timeline.columns[1].1.width);
        assert!(matches!(
            layout.hit(bar.rect.right() - 4.0, bar.rect.center_y()),
            Some(Hit::Chip { event, day, .. }) if event == id && day == DAY.add_days(1)
        ));
        // The dentist at 15:00: its body moves it, its lower edge changes when it ends.
        let dentist = data.events[1].id;
        let block = timeline.block(dentist, DAY.at(15, 0)).unwrap();
        assert!(inside(timeline.columns[1].1, block));
        assert!(matches!(
            layout.hit(block.center_x(), block.y + 8.0),
            Some(Hit::Block { event, day, .. }) if event == dentist && day == DAY
        ));
        assert!(matches!(
            layout.hit(block.center_x(), block.bottom() - 2.0),
            Some(Hit::BlockEnd { event, .. }) if event == dentist
        ));
        // An empty half hour, a day later.
        let column = timeline.columns[2].1;
        let y = timeline.y_of(9.0 * 60.0 + 40.0);
        assert_eq!(
            layout.hit(column.center_x(), y),
            Some(Hit::Slot(DAY.add_days(1).at(9, 30)))
        );
        assert_eq!(layout.day_at(column.center_x(), y), Some(DAY.add_days(1)));
        assert_eq!(layout.day_width(), column.width);
        // Tab walks the days and then the events on show.
        let order = layout.focus_order();
        let first_header = order
            .iter()
            .position(|hit| matches!(hit, Hit::DayHeader(_)))
            .unwrap();
        assert!(
            order[first_header..first_header + 7]
                .iter()
                .all(|hit| matches!(hit, Hit::DayHeader(_)))
        );
        assert!(
            order
                .iter()
                .any(|hit| matches!(hit, Hit::Chip { event, .. } if *event == id))
        );
        assert!(
            order
                .iter()
                .any(|hit| matches!(hit, Hit::Block { event, .. } if *event == dentist))
        );
        // Every stop has a place to draw its ring.
        for hit in order {
            assert!(layout.rect_of(hit).is_some(), "{hit:?}");
        }
    }

    #[test]
    fn the_editor_points_at_the_event_among_the_hours() {
        let data = data();
        let dentist = &data.events[1];
        let editor = Editor::for_event(&data, dentist, DAY.at(15, 0), Language::PtBr, true);
        for view in [CalendarView::Week, CalendarView::Day] {
            let layout = layout_in(&data, view, 1040, 700, 1.0, Some(&editor));
            let block = layout
                .timeline
                .as_ref()
                .unwrap()
                .block(dentist.id, DAY.at(15, 0))
                .unwrap();
            let card = layout.editor.as_ref().unwrap();
            assert_eq!(card.anchor, Some(block), "{view:?}");
            if view == CalendarView::Week {
                assert!(
                    card.card.x >= block.right() || card.card.right() <= block.x,
                    "the card sits beside the event"
                );
            } else {
                // A day's event is too wide to sit beside: the card leaves its title clear.
                assert!(card.card.x >= block.x + 120.0, "{:?} {block:?}", card.card);
            }
        }
        // A new event points at where it would go.
        let editor = Editor::new_event(&data, DAY.at(11, 0), Language::PtBr, true);
        let layout = layout_in(&data, CalendarView::Day, 1040, 700, 1.0, Some(&editor));
        let timeline = layout.timeline.as_ref().unwrap();
        let anchor = layout.editor.as_ref().unwrap().anchor.unwrap();
        assert_eq!(anchor.y, timeline.y_of(11.0 * 60.0));
    }

    #[test]
    fn the_year_answers_by_month_and_by_day() {
        let data = data();
        let layout = layout_in(&data, CalendarView::Year, 1040, 700, 1.0, None);
        let year = layout.year.as_ref().unwrap();
        assert_eq!(year.months.len(), 12);
        let december = year.month(DEC).unwrap();
        assert_eq!(
            layout.hit(december.title.x + 10.0, december.title.center_y()),
            Some(Hit::YearMonth(DEC))
        );
        let day = year.day(DAY).unwrap();
        assert_eq!(
            layout.hit(day.center_x(), day.center_y()),
            Some(Hit::YearDay(DAY))
        );
        // The days of the year with events are marked in their calendar's colour.
        assert_eq!(year.mark(DAY), Some(0xFF_0A84FF));
        assert_eq!(year.mark(DAY.add_days(1)), None);
        let months: Vec<Hit> = layout
            .focus_order()
            .into_iter()
            .filter(|hit| matches!(hit, Hit::YearMonth(_)))
            .collect();
        assert_eq!(months.len(), 12);
        assert_eq!(layout.span_rect(DAY, 1), Some(day));
    }
}
