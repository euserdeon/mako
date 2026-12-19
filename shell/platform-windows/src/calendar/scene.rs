//! Drawing of the Calendar window: the sidebar, the toolbar, the page of the view on show (a
//! month, the hours of a week or a day, a year) with its events, the selected day's agenda and
//! the event editor's glass card.

use std::collections::HashMap;

use mako_chrome::TrafficLightRasterCache;
use mako_ui::canvas::{Canvas, ClipRect as RenderClip};
use mako_ui::color::{blend_straight, straight_to_premul, with_alpha};
use mako_ui::geom::{RectF, inflate, inset_rect, pill_overlap};
use mako_ui::glass_surface::{Frost, GlassKeep, glass_rim};
use mako_ui::icons::{ToolbarIconAtlas, ToolbarIconKind, blit_toolbar_icon};
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::ThemeTokens as Palette;
use mako_ui::widgets::chrome::{Lights, NavButton, NavState, draw_nav_pill, draw_traffic_lights};
use mako_ui::widgets::sidebar::{
    SidebarMotion, draw_sidebar_material, draw_sidebar_pills, draw_sidebar_tile,
};
use mako_ui::widgets::switch::{SwitchLook, SwitchMotion, draw_switch};
use mako_ui::widgets::text_field::FieldStyle;
use shell_core::calendar::alerts::{alarm_sound_name, rings_in};
use shell_core::calendar::text::{
    alarm_days, day_and_month, format_time, month_title, occurrence_span, period_title,
};
use shell_core::calendar::{
    ALERT_CHOICES, CalendarData, CalendarStrings, CalendarView, Date, DateTime, ItemId, MonthChip,
    MonthPage, RepeatUnit, Runtime, Section, TimeOfDay, TimedBlock, Weekday,
};
use shell_core::{Appearance, Language, ScreenRect, UiStrings};
use shell_ports::SystemFonts;

use mako_ui::widgets::button::{
    ButtonMotion, ButtonPhysics, ButtonTone, GlassButtonLook, button_ink, draw_glass_button,
};
use mako_ui::widgets::popup::{self, PopupButtonLook, PopupItem, PopupList};
use mako_ui::widgets::scrollbar::draw_overlay_scrollbar;
use mako_ui::widgets::segmented::{GlassSegment, PillMotion, draw_glass_segmented};
use shell_core::calendar::alerts::ALARM_SOUNDS;

use super::alarms::{AlarmEditor, AlarmEditorLayout, AlarmField, AlarmHit, AlarmRow};
use super::editor::{Editor, EditorField, REPEAT_UNITS, alert_choices};
use super::glyphs::{self, Glyph};
use super::layout::{CalendarPopup, EditorHit, EditorLayout, Hit, Layout, MiniMonth, has_add};
use super::stopwatch::StopwatchHit;
use super::timeline::Timeline;
use super::timers::{ComposerField, TimerComposer, TimerHit};
use super::world::{CityPicker, WorldHit, WorldNow};
use super::year::YearLayout;

mod clocks;

/// A switch of the window, which the switch's springs move one at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Toggle {
    /// "All day" in the event editor.
    AllDay,
    /// An alarm's own switch, in its card.
    Alarm(ItemId),
    /// "Snooze" in the alarm editor.
    Snooze,
}

/// What the window shows that is the app's own to keep between frames.
pub(super) struct ViewState {
    pub appearance: Appearance,
    pub os_dark: bool,
    pub focused: bool,
    pub lights: Lights,
    /// The sidebar's selection and hover pills.
    pub sidebar: SidebarMotion,
    /// How bright the wallpaper behind the sidebar is (0..=1), once known.
    pub backdrop_luma: Option<f32>,
    pub nav: NavState,
    pub hovered: Option<Hit>,
    pub pressed: Option<Hit>,
    pub keyboard_focus: Option<Hit>,
    pub h24: bool,
    pub week_start: Weekday,
    pub today: Date,
    /// The time, to the minute: where the hours of today draw their "now" line.
    pub now: TimeOfDay,
    pub selected: Date,
    pub view: CalendarView,
    /// The switch whose knob is moving or liquid.
    pub switch_motion: Option<SwitchMotion<Toggle>>,
    pub drag: Option<DragView>,
    pub time_drag: Option<TimeDrag>,
}

impl ViewState {
    pub fn new(appearance: Appearance, os_dark: bool, today: Date) -> Self {
        Self {
            appearance,
            os_dark,
            focused: false,
            lights: Lights::default(),
            sidebar: SidebarMotion::default(),
            backdrop_luma: None,
            nav: NavState {
                can_back: true,
                can_forward: true,
                ..NavState::default()
            },
            hovered: None,
            pressed: None,
            keyboard_focus: None,
            h24: true,
            week_start: Weekday::Sunday,
            today,
            now: TimeOfDay::default(),
            selected: today,
            view: CalendarView::Month,
            switch_motion: None,
            drag: None,
            time_drag: None,
        }
    }

    pub fn dark(&self) -> bool {
        self.appearance.interface.dark(self.os_dark)
    }
}

/// An event being dragged to another day.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct DragView {
    pub event: ItemId,
    pub start: DateTime,
    /// The day under the pointer.
    pub target: Option<Date>,
    pub x: f32,
    pub y: f32,
}

/// A timed event being dragged among the hours: moved, or its lower edge pulled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TimeDrag {
    pub event: ItemId,
    /// The occurrence it was picked up by.
    pub start: DateTime,
    /// Where it would be let go now.
    pub from: DateTime,
    pub to: DateTime,
    /// Only its end moves.
    pub resize: bool,
}

/// How an event's bar is lit.
#[derive(Clone, Copy)]
struct BarLook {
    editing: bool,
    hovered: bool,
    /// Less than 1 for the piece of an event that is being dragged away.
    fade: f32,
    dark: bool,
}

/// The page that is leaving while another slides in.
#[derive(Clone, Copy)]
pub(super) struct Slide<'a> {
    pub layout: &'a Layout,
    pub page: &'a MonthPage,
    /// Where the leaving page is drawn, in pixels from its place.
    pub leaving_dx: f32,
    /// Where the arriving page is drawn, in pixels from its place.
    pub arriving_dx: f32,
}

/// The small month that is leaving while another slides in.
#[derive(Clone, Copy)]
pub(super) struct MiniSlide<'a> {
    pub mini: &'a MiniMonth,
    pub marks: &'a [(Date, u32)],
    pub leaving_dx: f32,
    pub arriving_dx: f32,
}

/// Everything one frame is drawn from.
pub(super) struct View<'a> {
    pub state: &'a ViewState,
    pub data: &'a CalendarData,
    pub strings: &'static CalendarStrings,
    pub ui: &'static UiStrings,
    /// First day of the period on show.
    pub period: Date,
    pub page: &'a MonthPage,
    /// Days of the sidebar's small month that have events, each with a colour.
    pub marks: &'a [(Date, u32)],
    pub editor: Option<&'a Editor>,
    pub slide: Option<Slide<'a>>,
    /// What the shell rang: one-time alarms that rang are off.
    pub runtime: &'a Runtime,
    pub alarm_editor: Option<&'a AlarmEditor>,
    /// The springs of the buttons that are moving.
    pub buttons: &'a ButtonPhysics<Hit>,
    /// The view switcher's selection pill, where it is gliding; `None` puts it on the view.
    pub pill: Option<PillMotion>,
    /// The month's selected-day tile, where it is gliding; `None` draws it on the day.
    pub selection: Option<RectF>,
    /// The small month's selected-day circle, likewise.
    pub mini_selection: Option<RectF>,
    /// The small month that was turned away from, sliding out.
    pub mini_slide: Option<MiniSlide<'a>>,
    /// The timer, the stopwatch and the world clock.
    pub clocks: ClockView<'a>,
    /// Whether the pane lies under the veil of a card opened like a sheet (`card_veil`).
    pub veil: bool,
    /// Open pop-up list anchored over a chooser button inside the event or alarm editor.
    pub popup: Option<&'a PopupList<CalendarPopup>>,
    /// Current scroll offsets (DIPs) and overlay scrollbar opacities for all 7 scrollable lists.
    pub scroll: ScrollView,
}

/// Scroll positions (DIPs) and overlay scrollbar opacities for every scrollable Calendar/Clock list.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct ScrollView {
    pub agenda: f32,
    pub alarms: f32,
    pub timers: f32,
    pub laps: f32,
    pub world: f32,
    pub hours_alpha: f32,
    pub agenda_alpha: f32,
    pub alarms_alpha: f32,
    pub timers_alpha: f32,
    pub laps_alpha: f32,
    pub world_alpha: f32,
    pub picker_alpha: f32,
}

/// What lies over the pane under the alarm editor and the city picker, as under a sheet: what
/// is behind recedes a little.
pub(super) const fn card_veil(dark: bool) -> u32 {
    if dark { 0x38_000000 } else { 0x14_000000 }
}

/// What the Timer, Stopwatch and World Clock sections are drawn from.
#[derive(Clone, Copy, Default)]
pub(super) struct ClockView<'a> {
    /// Now, to the millisecond (since the Unix epoch).
    pub now_ms: u64,
    pub composer: Option<&'a TimerComposer>,
    pub world: Option<WorldNow>,
    pub picker: Option<&'a CityPicker>,
}

impl View<'_> {
    fn hovered(&self, hit: Hit) -> bool {
        self.state.hovered == Some(hit)
    }

    fn pressed(&self, hit: Hit) -> bool {
        self.state.pressed == Some(hit) && self.state.hovered == Some(hit)
    }

    fn focused(&self, hit: Hit) -> bool {
        self.state.focused && self.state.keyboard_focus == Some(hit)
    }

    /// Where `hit`'s button springs are (a chooser's two halves are one button).
    fn motion(&self, hit: Hit) -> ButtonMotion {
        self.buttons.motion(button_key(hit))
    }
}

/// The button a hit belongs to.
pub(super) fn button_key(hit: Hit) -> Hit {
    hit
}

/// Whether `hit` is drawn as a button whose light and swell follow springs.
pub(super) fn animates(hit: Hit) -> bool {
    match button_key(hit) {
        Hit::Add | Hit::Today | Hit::View(_) | Hit::MiniPrev | Hit::MiniNext => true,
        Hit::Editor(EditorHit::Field(field)) => !matches!(
            field,
            EditorField::Title
                | EditorField::AllDay
                | EditorField::Repeat
                | EditorField::Alert
                | EditorField::Calendar
        ),
        Hit::Alarm(AlarmHit::Field(field)) => {
            !matches!(field, AlarmField::Snooze | AlarmField::Sound)
        }
        Hit::Alarm(AlarmHit::Row(_)) | Hit::CalendarToggle(_) | Hit::Agenda { .. } => true,
        Hit::Timer(TimerHit::Composer(field)) => {
            matches!(field, ComposerField::Start | ComposerField::Preset(_))
        }
        Hit::Timer(TimerHit::Primary(_) | TimerHit::Secondary(_)) => true,
        Hit::Stopwatch(StopwatchHit::Left | StopwatchHit::Right) => true,
        Hit::World(WorldHit::Row(_) | WorldHit::Remove(_)) => true,
        _ => false,
    }
}

/// Today's marker, as on every calendar: red, whatever the accent colour.
const fn today_red(dark: bool) -> u32 {
    if dark { 0xFF_FF453A } else { 0xFF_FF3B30 }
}

/// A sidebar section's tile: its glyph and colour.
const fn section_tile(section: Section) -> (Glyph, u32) {
    match section {
        Section::Calendar => (Glyph::Calendar, 0xFF_FF3B30),
        Section::Alarms => (Glyph::Alarm, 0xFF_FF9500),
        Section::Timer => (Glyph::Timer, 0xFF_34C759),
        Section::Stopwatch => (Glyph::Stopwatch, 0xFF_5E5CE6),
        Section::WorldClock => (Glyph::Globe, 0xFF_0A84FF),
    }
}

/// Text on an event's pastel bar: its calendar's colour, deep enough to read.
fn chip_ink(color: u32, dark: bool) -> u32 {
    if dark {
        blend_straight(color, 0xFF_FFFFFF, 0.55)
    } else {
        blend_straight(color, 0xFF_000000, 0.45)
    }
}

/// The keyboard focus ring: one band of `color` just clear of `rect`, concentric with its
/// rounded outline (a circle around a round button), so it reads on a filled control too.
/// How far the focus ring stands off its control, and how wide it is, in DIPs.
#[cfg(test)]
const FOCUS_RING_GAP: f32 = 1.0;
#[cfg(test)]
const FOCUS_RING_WIDTH: f32 = 2.0;

fn focus_ring(canvas: &mut Canvas<'_>, rect: RectF, radius: f32, color: u32, s: f32) {
    canvas.focus_ring(rect, radius, color, s);
}

fn drop_shadow(
    canvas: &mut Canvas<'_>,
    pane: RectF,
    radius: f32,
    spread: f32,
    drop: f32,
    argb: u32,
) {
    canvas.drop_shadow(pane, radius, spread, drop, argb);
}

/// An hour's label beside the hours: "09:00", or "9 AM" on a 12-hour clock.
fn hour_label(hour: u8, h24: bool) -> String {
    if h24 {
        return format!("{hour:02}:00");
    }
    let twelve = match hour % 12 {
        0 => 12,
        hour => hour,
    };
    format!("{twelve} {}", if hour < 12 { "AM" } else { "PM" })
}

fn shifted(rect: RectF, dx: f32) -> RectF {
    RectF::new(rect.x + dx, rect.y, rect.width, rect.height)
}

fn visible(canvas: &Canvas<'_>, rect: RectF) -> bool {
    !RenderClip::from_rect_f(rect)
        .intersect(canvas.clip)
        .is_empty()
}

pub(super) struct Scene {
    text: TextEngine,
    icons: ToolbarIconAtlas,
    traffic_cache: TrafficLightRasterCache,
    glyphs: HashMap<(Glyph, u32), Vec<u8>>,
    /// The open card's pane of glass (an editor's, or the city picker's), kept while the
    /// card's buttons move on it.
    card_glass: GlassKeep,
    /// Scratch buffer reused across `PopupList` fade frames (zero per-frame allocations).
    popup_scratch: Vec<u32>,
}

impl Scene {
    pub fn new(fonts: &SystemFonts) -> Self {
        Self {
            text: TextEngine::from_system_fonts(fonts),
            icons: ToolbarIconAtlas::new(),
            traffic_cache: TrafficLightRasterCache::new(),
            glyphs: HashMap::new(),
            card_glass: GlassKeep::default(),
            popup_scratch: Vec::new(),
        }
    }

    /// Lets the open card's kept pane of glass go: what lies under it is changing.
    pub fn forget_card_glass(&mut self) {
        self.card_glass.forget();
    }

    /// Keeps `page`, `w` by `h`, blurred all over for the card's glass to be drawn from while
    /// it is carried over it; a page already held is kept.
    pub fn hold_card_page(
        &mut self,
        page: &[u32],
        (w, h): (usize, usize),
        layout: &Layout,
        view: &View<'_>,
    ) {
        if !self.card_glass.holds_page() {
            let glass = view.state.appearance.glass;
            let all = RectF::new(0.0, 0.0, w as f32, h as f32);
            let frost = Frost::under(page, w, h, all, layout.scale, glass);
            self.card_glass.hold_page(frost);
        }
    }

    /// The card's glass is drawn from what is under it again.
    pub fn let_card_page_go(&mut self) {
        self.card_glass.let_page_go();
    }

    /// The text engine, for finding the character under the pointer in a field.
    pub fn text(&mut self) -> &mut TextEngine {
        &mut self.text
    }

    /// How the editor's text fields are drawn, and so how a click in one is read.
    pub fn field_style(field: EditorField, palette: &Palette, s: f32) -> FieldStyle {
        let title = field == EditorField::Title;
        FieldStyle {
            face: if title {
                FontFace::Semibold
            } else {
                FontFace::Regular
            },
            size_px: ((if title { 17.0 } else { 12.5 }) * s).round(),
            text: palette.primary,
            placeholder: with_alpha(palette.secondary, 0.6),
            selection: with_alpha(palette.blue, 0.34),
            caret: palette.blue,
        }
    }

    /// How the alarm editor's text fields are drawn: the time large, the name as any field.
    pub fn alarm_field_style(field: AlarmField, palette: &Palette, s: f32) -> FieldStyle {
        let time = field == AlarmField::Time;
        FieldStyle {
            face: if time {
                FontFace::Semibold
            } else {
                FontFace::Regular
            },
            size_px: ((if time { 34.0 } else { 12.5 }) * s).round(),
            text: palette.primary,
            placeholder: with_alpha(palette.secondary, 0.6),
            selection: with_alpha(palette.blue, 0.34),
            caret: palette.blue,
        }
    }

    /// Where a text field of the alarm editor draws `text`: the time in the middle of its
    /// well, the name from the left.
    pub fn alarm_text_rect(
        &mut self,
        field: AlarmField,
        rect: RectF,
        text: &str,
        style: &FieldStyle,
        s: f32,
    ) -> RectF {
        let inner = AlarmEditorLayout::text_rect(rect, s);
        if field != AlarmField::Time {
            return inner;
        }
        // Room for the text, the field's own inset each side and the caret.
        let width = (self.text.measure_width(text, style.face, style.size_px) + 8.0 + 4.0 * s)
            .min(inner.width);
        RectF::new(
            (inner.center_x() - width * 0.5).round(),
            inner.y,
            width,
            inner.height,
        )
    }

    pub fn palette(state: &ViewState) -> Palette {
        Palette::from_appearance(&state.appearance, state.os_dark)
    }

    pub fn draw(
        &mut self,
        frame: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        backdrop: bool,
        damage: ScreenRect,
    ) {
        let palette = Self::palette(view.state);
        let damage = RectF::new(
            damage.x as f32,
            damage.y as f32,
            damage.width as f32,
            damage.height as f32,
        );
        let mut canvas = frame.with_clip(RenderClip::from_rect_f(damage));
        if damage.x < layout.pane.x {
            self.draw_sidebar(&mut canvas, layout, view, &palette, backdrop);
        }
        let mut pane = canvas.with_clip(RenderClip::from_rect_f(layout.pane));
        if !pane.clip.is_empty() {
            self.draw_pane(&mut pane, layout, view, &palette);
        }
        self.draw_open_card(&mut canvas, layout, view, &palette);
        self.draw_popup(&mut canvas, layout, view, &palette);
    }

    /// Opens a [`PopupList`] anchored over `id`'s chooser button inside the event or alarm editor.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn open_popup(
        &mut self,
        id: CalendarPopup,
        button: RectF,
        layout: &Layout,
        data: &CalendarData,
        editor: Option<&Editor>,
        alarm_editor: Option<&AlarmEditor>,
        strings: &'static CalendarStrings,
        now: std::time::Instant,
    ) -> Option<PopupList<CalendarPopup>> {
        let (items, checked) = popup_items(id, data, editor, alarm_editor, strings)?;
        let s = layout.scale;
        let widest = items.iter().fold(0.0, |acc: f32, item| {
            acc.max(popup::label_width(&mut self.text, &item.label, s))
        });
        let bounds = RectF::new(0.0, 0.0, layout.pane.right(), layout.pane.bottom());
        Some(PopupList::open(id, button, items, checked, widest, bounds, s, now))
    }

    fn draw_popup(
        &mut self,
        canvas: &mut Canvas<'_>,
        _layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
    ) {
        if let Some(list) = view.popup {
            popup::draw_list_with_scratch(
                canvas,
                &mut self.text,
                list,
                view.state.appearance.glass,
                palette,
                &mut self.popup_scratch,
            );
        }
    }

    /// The card open over the window, whichever it is: over the sidebar as over the pane.
    fn draw_open_card(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
    ) {
        let s = layout.scale;
        match layout.section {
            Section::Calendar => {
                if let (Some(editor), Some(card)) = (view.editor, layout.editor.as_ref()) {
                    self.draw_editor(canvas, card, editor, view, palette, s);
                }
            }
            Section::Alarms => {
                let card = layout.alarms.as_ref().and_then(|list| list.editor.as_ref());
                if let (Some(editor), Some(card)) = (view.alarm_editor, card) {
                    self.draw_alarm_editor(canvas, card, editor, view, palette, s);
                }
            }
            Section::WorldClock => {
                let card = layout
                    .world
                    .as_ref()
                    .and_then(|world| world.picker.as_ref());
                if let (Some(picker), Some(card)) = (view.clocks.picker, card) {
                    self.draw_city_picker(canvas, card, picker, view, palette, s);
                }
            }
            Section::Timer | Section::Stopwatch => {}
        }
    }

    /// The open card alone over `frame`, inside `damage`: its glass is drawn from what `frame`
    /// holds under it, so a card being carried shows what it is over.
    pub fn draw_card_over(
        &mut self,
        frame: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        damage: ScreenRect,
    ) {
        let palette = Self::palette(view.state);
        let damage = RectF::new(
            damage.x as f32,
            damage.y as f32,
            damage.width as f32,
            damage.height as f32,
        );
        let mut canvas = frame.with_clip(RenderClip::from_rect_f(damage));
        if canvas.clip.is_empty() {
            return;
        }
        self.draw_open_card(&mut canvas, layout, view, &palette);
        self.draw_popup(&mut canvas, layout, view, &palette);
    }

    fn draw_sidebar(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
        backdrop: bool,
    ) {
        let s = layout.scale;
        let mut column = canvas.with_clip(RenderClip::from_rect_f(layout.column));
        let canvas = &mut column;
        draw_sidebar_material(
            canvas,
            layout.column,
            palette,
            backdrop.then_some(view.state.backdrop_luma),
            s,
        );
        draw_traffic_lights(
            canvas,
            &layout.lights,
            &view.state.lights,
            palette,
            &mut self.traffic_cache,
        );

        let motion = view.state.sidebar;
        let selection_y = motion.selection_y.or_else(|| {
            layout
                .section_rows
                .iter()
                .find(|row| row.section == layout.section)
                .map(|row| row.rect.center_y())
        });
        // Every row shares one x, width and height: the pills are drawn from the first.
        if let Some(model) = layout.section_rows.first().map(|row| row.rect) {
            draw_sidebar_pills(canvas, model, &motion, selection_y, palette, s);
        }
        for row in &layout.section_rows {
            let (glyph, color) = section_tile(row.section);
            let icon_size = (21.0 * s).round();
            let icon = RectF::new(
                row.rect.x + (9.0 * s).round(),
                row.rect.center_y() - icon_size * 0.5,
                icon_size,
                icon_size,
            );
            draw_sidebar_tile(canvas, icon, color, s);
            self.blit_glyph(
                canvas,
                glyph,
                (15.0 * s).round() as u32,
                icon.center_x(),
                icon.center_y(),
                0xFF_FFFFFF,
            );
            // As in the context menu, a label turns white as the gliding pill covers it.
            let covered = selection_y.map_or(0.0, |y| {
                pill_overlap(row.rect.y, row.rect.height, y, row.rect.height * 0.5)
            });
            // Sections that are not built yet keep their colours; only their labels recede.
            let resting = if row.ready {
                palette.primary
            } else {
                with_alpha(palette.primary, 0.5)
            };
            self.text.draw_text_in_rect(
                canvas,
                view.strings.sections[row.section.index()],
                RectF::new(
                    row.rect.x + (35.0 * s).round(),
                    row.rect.y,
                    row.rect.width - (40.0 * s).round(),
                    row.rect.height,
                ),
                if row.section == layout.section {
                    FontFace::Semibold
                } else {
                    FontFace::Regular
                },
                (13.5 * s).round(),
                blend_straight(resting, 0xFF_FFFFFF, covered),
            );
        }
        // The small month and the calendars belong to the Calendar section.
        if layout.section == Section::Calendar {
            self.draw_mini_month(canvas, layout, view, palette, s);
            self.draw_calendar_list(canvas, layout, view, palette, s);
        }
    }

    fn draw_mini_month(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        let mini = &layout.mini;
        // Turned, the old month slides out as the new one slides in, its name too.
        match view.mini_slide {
            Some(slide) => {
                let mut title = canvas.with_clip(RenderClip::from_rect_f(mini.title));
                self.draw_mini_title(&mut title, slide.mini, slide.leaving_dx, view, palette, s);
                self.draw_mini_title(&mut title, mini, slide.arriving_dx, view, palette, s);
            }
            None => self.draw_mini_title(canvas, mini, 0.0, view, palette, s),
        }
        for (hit, rect, icon) in [
            (Hit::MiniPrev, mini.prev, ToolbarIconKind::Back),
            (Hit::MiniNext, mini.next, ToolbarIconKind::Forward),
        ] {
            // A well that fades in under the pointer and swells when pressed.
            let motion = view.motion(hit);
            let lit = motion.hover.clamp(0.0, 1.0) * 0.08 + motion.press.max(0.0) * 0.08;
            if lit > 0.002 {
                let well = inflate(rect, 1.5 * s * (motion.press + motion.pop));
                canvas.fill_rounded_rect(
                    well,
                    (6.0 * s).round() + 1.5 * s * motion.press.max(0.0),
                    with_alpha(palette.primary, lit),
                );
            }
            blit_toolbar_icon(
                canvas,
                &mut self.icons,
                icon,
                (10.0 * s).round() as u32,
                rect.center_x(),
                rect.center_y(),
                with_alpha(palette.primary, 0.7),
            );
        }
        let first = usize::from(view.state.week_start.index());
        for (col, rect) in mini.weekdays.iter().enumerate() {
            self.text.draw_text_centered(
                canvas,
                view.ui.weekdays_letter[(first + col) % 7],
                *rect,
                FontFace::Regular,
                (10.5 * s).round(),
                with_alpha(palette.secondary, 0.75),
            );
        }
        match view.mini_slide {
            Some(slide) => {
                let (top, bottom) = (mini.days[0].1, mini.days[41].1);
                let grid = inflate(
                    RectF::new(
                        top.x,
                        top.y,
                        bottom.right() - top.x,
                        bottom.bottom() - top.y,
                    ),
                    3.0 * s,
                );
                let mut days = canvas.with_clip(RenderClip::from_rect_f(grid));
                let leaving = (slide.mini, slide.marks, slide.leaving_dx, false);
                self.draw_mini_days(&mut days, leaving, view, palette, s);
                let arriving = (mini, view.marks, slide.arriving_dx, false);
                self.draw_mini_days(&mut days, arriving, view, palette, s);
            }
            None => {
                // The selected day's circle glides from day to day.
                if let Some(circle) = view.mini_selection {
                    canvas.fill_rounded_rect(
                        circle,
                        circle.width.min(circle.height) * 0.5,
                        with_alpha(palette.primary, 0.16),
                    );
                }
                self.draw_mini_days(canvas, (mini, view.marks, 0.0, true), view, palette, s);
            }
        }
    }

    /// A small month's name, `dx` pixels from where it is laid out.
    fn draw_mini_title(
        &mut self,
        canvas: &mut Canvas<'_>,
        mini: &MiniMonth,
        dx: f32,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        let (month, year) = month_title(mini.month, view.ui);
        self.text.draw_text_in_rect(
            canvas,
            &format!("{month} {year}"),
            shifted(mini.title, dx),
            FontFace::Semibold,
            (12.5 * s).round(),
            palette.primary,
        );
    }

    /// A small month's days with their marks, `dx` pixels from where they are laid out; `live`
    /// is the month the pointer acts on (the one at rest).
    fn draw_mini_days(
        &mut self,
        canvas: &mut Canvas<'_>,
        (mini, marks, dx, live): (&MiniMonth, &[(Date, u32)], f32, bool),
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        let dark = view.state.dark();
        for &(date, cell) in &mini.days {
            let rect = shifted(cell, dx);
            let in_month = date.month == mini.month.month && date.year == mini.month.year;
            let today = date == view.state.today;
            let selected = date == view.state.selected;
            let (cx, cy) = (rect.center_x().round(), rect.center_y().round());
            let radius = (rect.width.min(rect.height) * 0.5 - s).floor();
            if today {
                if selected {
                    canvas.fill_circle(cx, cy, radius + 2.0 * s, with_alpha(today_red(dark), 0.3));
                }
                canvas.fill_circle(cx, cy, radius, today_red(dark));
            } else if selected {
                if !(live && view.mini_selection.is_some()) {
                    canvas.fill_circle(cx, cy, radius, with_alpha(palette.primary, 0.16));
                }
            } else if live && view.hovered(Hit::MiniDay(date)) {
                canvas.fill_circle(cx, cy, radius, with_alpha(palette.primary, 0.07));
            }
            let color = if today {
                0xFF_FFFFFF
            } else if in_month {
                palette.primary
            } else {
                with_alpha(palette.secondary, 0.42)
            };
            let number = RectF::new(rect.x, rect.y - s, rect.width, rect.height);
            self.text.draw_text_centered(
                canvas,
                &date.day.to_string(),
                number,
                if today {
                    FontFace::Semibold
                } else {
                    FontFace::Regular
                },
                (11.5 * s).round(),
                color,
            );
            if let Some(&(_, mark)) = marks.iter().find(|(day, _)| *day == date) {
                let dot = if today {
                    0xFF_FFFFFF
                } else if in_month {
                    mark
                } else {
                    with_alpha(mark, 0.45)
                };
                canvas.fill_circle(cx, cy + (8.0 * s).round(), (1.5 * s).max(1.25), dot);
            }
        }
    }

    fn draw_calendar_list(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        if layout.calendar_rows.is_empty() {
            return;
        }
        self.text.draw_text_in_rect(
            canvas,
            view.strings.calendars,
            layout.calendars_title,
            FontFace::Semibold,
            (11.0 * s).round(),
            with_alpha(palette.secondary, 0.85),
        );
        for row in &layout.calendar_rows {
            let Some(calendar) = view.data.calendar(row.id) else {
                continue;
            };
            let hit = Hit::CalendarToggle(row.id);
            let radius = (6.0 * s).round();
            let motion = view.motion(hit);
            let lit = 0.06 * motion.hover.clamp(0.0, 1.0) + 0.06 * motion.press.max(0.0);
            if lit > 0.002 {
                canvas.fill_rounded_rect(row.rect, radius, with_alpha(palette.primary, lit));
            }
            if view.focused(hit) {
                focus_ring(
                    canvas,
                    inset_rect(row.rect, 2.0 * s),
                    radius,
                    with_alpha(palette.blue, 0.75),
                    s,
                );
            }
            let corner = (4.0 * s).round();
            // The box sinks a little when pressed and bounces when ticked or cleared.
            let check = inflate(
                row.check,
                s * (2.0 * motion.pop - 0.8 * motion.press.max(0.0)),
            );
            if calendar.visible {
                canvas.fill_rounded_rect(check, corner, calendar.color);
                self.blit_glyph(
                    canvas,
                    Glyph::Check,
                    (row.check.width - 2.0 * s).round() as u32,
                    check.center_x(),
                    check.center_y(),
                    0xFF_FFFFFF,
                );
            } else {
                canvas.stroke_rounded_rect_specular(check, corner, calendar.color, calendar.color);
                canvas.stroke_rounded_rect_specular(
                    inset_rect(check, 1.0),
                    (corner - 1.0).max(1.0),
                    calendar.color,
                    calendar.color,
                );
            }
            self.text.draw_text_in_rect(
                canvas,
                &calendar.name,
                row.label,
                FontFace::Regular,
                (13.0 * s).round(),
                if calendar.visible {
                    palette.primary
                } else {
                    with_alpha(palette.primary, 0.55)
                },
            );
        }
    }

    fn draw_pane(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
    ) {
        let s = layout.scale;
        canvas.fill_rect(layout.pane, palette.background);
        self.draw_toolbar(canvas, layout, view, palette, s);
        match layout.section {
            Section::Alarms => return self.draw_alarms(canvas, layout, view, palette, s),
            Section::Timer => return self.draw_timers(canvas, layout, view, palette, s),
            Section::Stopwatch => return self.draw_stopwatch(canvas, layout, view, palette, s),
            Section::WorldClock => return self.draw_world(canvas, layout, view, palette, s),
            Section::Calendar => {}
        }
        match layout.view {
            CalendarView::Month => self.draw_month(canvas, layout, view, palette, s),
            CalendarView::Week | CalendarView::Day => {
                self.draw_timeline(canvas, layout, view, palette, s)
            }
            CalendarView::Year => self.draw_year(canvas, layout, view, palette, s),
        }
        if layout.has_agenda {
            self.draw_agenda(canvas, layout, view, palette, s);
        }
        if let Some(drag) = view.state.drag {
            self.draw_drag(canvas, layout, view, drag, s);
        }
    }

    /// A Liquid Glass button: it lifts under the pointer, swells like a drop when pressed and
    /// bounces when it turns on or off. Returns where it was drawn, to centre its label on.
    #[allow(clippy::too_many_arguments)]
    fn glass_button(
        &mut self,
        canvas: &mut Canvas<'_>,
        rect: RectF,
        radius: f32,
        hit: Hit,
        tone: ButtonTone,
        focused: bool,
        dimmed: bool,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) -> RectF {
        draw_glass_button(
            canvas,
            rect,
            radius,
            GlassButtonLook {
                tone,
                motion: view.motion(hit),
                focused,
                dimmed,
            },
            view.state.appearance.glass,
            palette,
            s,
        )
    }

    fn draw_toolbar(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        if has_add(layout.section) {
            let add = self.glass_button(
                canvas,
                layout.add,
                layout.add.height * 0.5,
                Hit::Add,
                ButtonTone::Plain,
                view.focused(Hit::Add),
                false,
                view,
                palette,
                s,
            );
            blit_toolbar_icon(
                canvas,
                &mut self.icons,
                ToolbarIconKind::PlusSmall,
                (13.0 * s).round() as u32,
                add.center_x(),
                add.center_y(),
                with_alpha(palette.primary, 0.82),
            );
        }
        // The other sections have no views and no periods: "+" and their name.
        if layout.section != Section::Calendar {
            self.text.draw_text_in_rect(
                canvas,
                view.strings.sections[layout.section.index()],
                layout.title,
                FontFace::Semibold,
                (26.0 * s).round(),
                palette.primary,
            );
            return;
        }

        // The view switcher: a capsule of glass whose pill glides, liquid, to the view chosen.
        let segments: [GlassSegment<'_>; 4] = std::array::from_fn(|index| {
            let (kind, rect) = layout.view_segments[index];
            let motion = view.motion(Hit::View(kind));
            GlassSegment {
                rect,
                label: view.strings.views[index],
                hover: (motion.hover + motion.press.max(0.0) * 0.6)
                    * f32::from(kind != view.state.view),
                focused: view.focused(Hit::View(kind)),
                dimmed: false,
            }
        });
        let pill = view.pill.or_else(|| {
            let (_, rect) = *layout
                .view_segments
                .iter()
                .find(|(kind, _)| *kind == view.state.view)?;
            Some(PillMotion {
                center: rect.center_x(),
                width: rect.width,
                morph: 0.0,
                stretch: 0.0,
            })
        });
        draw_glass_segmented(
            canvas,
            &mut self.text,
            layout.view_track,
            &segments,
            pill,
            view.state.appearance.glass,
            palette,
            s,
        );

        let today = self.glass_button(
            canvas,
            layout.today,
            layout.today.height * 0.5,
            Hit::Today,
            ButtonTone::Plain,
            view.focused(Hit::Today),
            false,
            view,
            palette,
            s,
        );
        self.text.draw_text_centered(
            canvas,
            view.strings.today,
            today,
            FontFace::Regular,
            (12.5 * s).round(),
            with_alpha(palette.primary, 0.9),
        );

        draw_nav_pill(
            canvas,
            &mut self.icons,
            layout.nav_pill,
            layout.nav_back,
            layout.nav_forward,
            view.state.nav,
            view.state.appearance.glass,
            palette,
            s,
        );
        for (button, half) in [
            (NavButton::Back, layout.nav_back),
            (NavButton::Forward, layout.nav_forward),
        ] {
            if view.focused(Hit::Nav(button)) {
                let well = inset_rect(half, 3.0 * s);
                focus_ring(
                    canvas,
                    well,
                    (well.height * 0.5).round(),
                    with_alpha(palette.blue, 0.75),
                    s,
                );
            }
        }

        // The period on show: the month (or the day, or the year) in full weight, the year
        // beside it, lighter.
        let (main, beside) = period_title(
            view.state.view,
            view.period,
            view.state.week_start,
            view.ui,
            view.strings,
        );
        let size = (26.0 * s).round();
        let main_width = self.text.measure_width(&main, FontFace::Semibold, size);
        self.text.draw_text_in_rect(
            canvas,
            &main,
            layout.title,
            FontFace::Semibold,
            size,
            palette.primary,
        );
        if beside.is_empty() {
            return;
        }
        let beside_x = layout.title.x + main_width + (8.0 * s).round();
        self.text.draw_text_in_rect(
            canvas,
            &beside,
            RectF::new(
                beside_x,
                layout.title.y,
                (layout.title.right() - beside_x).max(1.0),
                layout.title.height,
            ),
            FontFace::Regular,
            size,
            with_alpha(palette.secondary, 0.9),
        );
    }

    fn draw_month(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        let first = usize::from(view.state.week_start.index());
        for (col, rect) in layout.weekdays.iter().enumerate() {
            let day = (first + col) % 7;
            let weekend = day == 0 || day == 6;
            self.text.draw_text_right(
                canvas,
                view.ui.weekdays_short[day],
                RectF::new(rect.x, rect.y, (rect.width - 9.0 * s).max(1.0), rect.height),
                FontFace::Regular,
                (11.5 * s).round(),
                with_alpha(palette.secondary, if weekend { 0.6 } else { 0.9 }),
            );
        }

        let top = layout.cells[0].1.y;
        let weeks = RectF::new(
            layout.grid.x,
            top,
            layout.grid.width,
            layout.cells[41].1.bottom() - top,
        );
        if !visible(canvas, weeks) {
            return;
        }
        let radius = (12.0 * s).round();
        canvas.fill_rect(weeks, palette.card);
        {
            let mut inner = canvas.with_clip(RenderClip::from_rect_f(weeks));
            match view.slide {
                Some(slide) => {
                    self.draw_month_page(
                        &mut inner,
                        slide.layout,
                        slide.page,
                        view,
                        palette,
                        slide.leaving_dx,
                        false,
                    );
                    self.draw_month_page(
                        &mut inner,
                        layout,
                        view.page,
                        view,
                        palette,
                        slide.arriving_dx,
                        false,
                    );
                }
                None => {
                    // The selected day's tile glides from day to day under the page.
                    if let Some(tile) = view.selection {
                        let dark = view.state.dark();
                        inner.fill_rounded_rect(
                            tile,
                            (8.0 * s).round().min(tile.width.min(tile.height) * 0.5),
                            with_alpha(palette.blue, if dark { 0.26 } else { 0.13 }),
                        );
                    }
                    self.draw_month_page(&mut inner, layout, view.page, view, palette, 0.0, true)
                }
            }
        }
        canvas.round_corners(
            weeks,
            radius,
            straight_to_premul(palette.background),
        );
        canvas.stroke_rounded_rect_specular(weeks, radius, palette.card_rim, palette.card_rim_low);
    }

    /// One month's days and events, `dx` pixels from where they are laid out. `live` is the
    /// page the pointer acts on (the one at rest).
    #[allow(clippy::too_many_arguments)]
    fn draw_month_page(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        page: &MonthPage,
        view: &View<'_>,
        palette: &Palette,
        dx: f32,
        live: bool,
    ) {
        let s = layout.scale;
        let dark = view.state.dark();
        let state = view.state;
        let line = palette.separator;
        let hairline = s.round().max(1.0);
        for (index, &(date, cell)) in layout.cells.iter().enumerate() {
            let rect = shifted(cell, dx);
            if !visible(canvas, rect) {
                continue;
            }
            let in_month = date.month == page.month.month && date.year == page.month.year;
            if matches!(date.weekday(), Weekday::Saturday | Weekday::Sunday) {
                canvas.fill_rect(
                    rect,
                    with_alpha(palette.primary, if dark { 0.045 } else { 0.028 }),
                );
            }
            let tile = inset_rect(rect, (2.0 * s).round());
            let tile_radius = (8.0 * s).round();
            let dropping = live && state.drag.is_some_and(|drag| drag.target == Some(date));
            if date == state.selected {
                // Gliding, the tile is drawn under the page instead.
                if !(live && view.selection.is_some()) {
                    canvas.fill_rounded_rect(
                        tile,
                        tile_radius,
                        with_alpha(palette.blue, if dark { 0.26 } else { 0.13 }),
                    );
                }
            } else if live && view.hovered(Hit::Day(date)) && state.drag.is_none() {
                canvas.fill_rounded_rect(tile, tile_radius, with_alpha(palette.primary, 0.04));
            }
            if dropping {
                canvas.fill_rounded_rect(
                    tile,
                    tile_radius,
                    with_alpha(palette.blue, if dark { 0.22 } else { 0.12 }),
                );
                focus_ring(
                    canvas,
                    inset_rect(tile, 2.0 * s),
                    tile_radius,
                    with_alpha(palette.blue, 0.8),
                    s,
                );
            }
            if live && view.focused(Hit::Day(date)) {
                focus_ring(
                    canvas,
                    inset_rect(tile, 2.0 * s),
                    tile_radius,
                    with_alpha(palette.blue, 0.75),
                    s,
                );
            }
            if index % 7 < 6 {
                canvas.fill_rect(
                    RectF::new(rect.right() - hairline, rect.y, hairline, rect.height),
                    line,
                );
            }
            if index < 35 {
                canvas.fill_rect(
                    RectF::new(rect.x, rect.bottom() - hairline, rect.width, hairline),
                    line,
                );
            }

            // The day's number, top right; today's in its red circle.
            let badge = (22.0 * s).round();
            let number = RectF::new(
                rect.right() - badge - (6.0 * s).round(),
                rect.y + (4.0 * s).round(),
                badge,
                badge,
            );
            let today = date == state.today;
            if today {
                canvas.fill_circle(
                    number.center_x(),
                    number.center_y(),
                    badge * 0.5,
                    today_red(dark),
                );
            }
            self.text.draw_text_centered(
                canvas,
                &date.day.to_string(),
                number,
                if today {
                    FontFace::Semibold
                } else {
                    FontFace::Regular
                },
                (12.5 * s).round(),
                if today {
                    0xFF_FFFFFF
                } else if in_month {
                    palette.primary
                } else {
                    with_alpha(palette.secondary, 0.5)
                },
            );
            if date.day == 1 {
                // The first of a month says which month it is.
                self.text.draw_text_right(
                    canvas,
                    view.ui.months_short[usize::from(date.month.clamp(1, 12)) - 1],
                    RectF::new(
                        rect.x + 6.0 * s,
                        number.y,
                        (number.x - rect.x - 9.0 * s).max(1.0),
                        number.height,
                    ),
                    FontFace::Regular,
                    (11.5 * s).round(),
                    with_alpha(palette.secondary, if in_month { 0.9 } else { 0.5 }),
                );
            }
        }

        let small = (11.5 * s).round();
        let radius = (5.0 * s).round();
        for placed in &layout.chips {
            let rect = shifted(placed.rect, dx);
            if !visible(canvas, rect) {
                continue;
            }
            let chip = placed.chip;
            let Some(event) = view.data.event(chip.event) else {
                continue;
            };
            let color = view.data.calendar_color(event.calendar);
            let same = |id: ItemId, start: DateTime| id == chip.event && start == chip.start;
            let editing = view
                .editor
                .is_some_and(|editor| editor.id == Some(chip.event) && editor.opened == chip.start);
            let dragged = state.drag.is_some_and(|drag| same(drag.event, drag.start));
            let hovered = live
                && state.drag.is_none()
                && matches!(state.hovered, Some(Hit::Chip { event, start, .. }) if same(event, start));
            // The piece being dragged stays where it was, faded, while its copy follows the
            // pointer.
            let fade = if dragged { 0.35 } else { 1.0 };
            if chip.bar {
                let look = BarLook {
                    editing,
                    hovered,
                    fade,
                    dark,
                };
                self.draw_bar(canvas, rect, &chip, &event.title, color, look, s);
                continue;
            }
            if editing {
                canvas.fill_rounded_rect(rect, radius, color);
            } else if hovered {
                canvas.fill_rounded_rect(rect, radius, with_alpha(palette.primary, 0.08));
            }
            canvas.fill_circle(
                rect.x + (7.0 * s).round(),
                rect.center_y(),
                3.5 * s,
                if editing {
                    0xFF_FFFFFF
                } else {
                    with_alpha(color, fade)
                },
            );
            let time = format_time(chip.start.time, state.h24);
            let time_size = (10.5 * s).round();
            let time_width = self.text.measure_width(&time, FontFace::Regular, time_size);
            // The time gives way to the title when the day is narrow.
            let shows_time = rect.width >= time_width + 76.0 * s;
            if shows_time {
                self.text.draw_text_right(
                    canvas,
                    &time,
                    RectF::new(rect.x, rect.y, (rect.width - 5.0 * s).max(1.0), rect.height),
                    FontFace::Regular,
                    time_size,
                    if editing {
                        0xE0_FFFFFF
                    } else {
                        with_alpha(palette.secondary, 0.85 * fade)
                    },
                );
            }
            let title_x = rect.x + (14.0 * s).round();
            let title_end = if shows_time {
                rect.right() - time_width - 10.0 * s
            } else {
                rect.right() - 4.0 * s
            };
            self.text.draw_text_in_rect(
                canvas,
                &event.title,
                RectF::new(title_x, rect.y, (title_end - title_x).max(1.0), rect.height),
                FontFace::Regular,
                small,
                if editing {
                    0xFF_FFFFFF
                } else {
                    with_alpha(palette.primary, fade)
                },
            );
        }

        for &(day, hidden, more) in &layout.more {
            let rect = shifted(more, dx);
            if !visible(canvas, rect) {
                continue;
            }
            let hovered = live && view.hovered(Hit::More(day));
            if hovered {
                canvas.fill_rounded_rect(rect, radius, with_alpha(palette.primary, 0.08));
            }
            self.text.draw_text_in_rect(
                canvas,
                &format!("+{hidden} {}", view.strings.more),
                RectF::new(
                    rect.x + 5.0 * s,
                    rect.y,
                    (rect.width - 8.0 * s).max(1.0),
                    rect.height,
                ),
                FontFace::Semibold,
                (10.5 * s).round(),
                with_alpha(palette.secondary, if hovered { 1.0 } else { 0.85 }),
            );
        }
    }

    /// An event's pastel bar with its title on it. An end the event goes on past is cut
    /// square, flush with the cell.
    #[allow(clippy::too_many_arguments)]
    fn draw_bar(
        &mut self,
        canvas: &mut Canvas<'_>,
        rect: RectF,
        chip: &MonthChip,
        title: &str,
        color: u32,
        look: BarLook,
        s: f32,
    ) {
        let radius = (5.0 * s).round();
        let fill = if look.editing {
            color
        } else {
            let base = if look.dark { 0.36 } else { 0.22 };
            with_alpha(
                color,
                (base + if look.hovered { 0.1 } else { 0.0 }) * look.fade,
            )
        };
        let mut body = rect;
        if !chip.opens {
            body.x -= radius + 1.0;
            body.width += radius + 1.0;
        }
        if !chip.closes {
            body.width += radius + 1.0;
        }
        let mut bar = canvas.with_clip(RenderClip::from_rect_f(rect));
        bar.fill_rounded_rect(body, radius, fill);
        let ink = if look.editing {
            0xFF_FFFFFF
        } else {
            with_alpha(chip_ink(color, look.dark), look.fade)
        };
        self.text.draw_text_in_rect(
            &mut bar,
            title,
            RectF::new(
                rect.x + 6.0 * s,
                rect.y,
                (rect.width - 10.0 * s).max(1.0),
                rect.height,
            ),
            FontFace::Semibold,
            (11.0 * s).round(),
            ink,
        );
    }

    /// The week or the day by the hour: the days' names, then a card that holds the strip of
    /// whole-day events and, under it, the hours.
    fn draw_timeline(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        let Some(timeline) = layout.timeline.as_ref() else {
            return;
        };
        let leaving = view
            .slide
            .and_then(|slide| Some((slide.layout.timeline.as_ref()?, slide)));
        // The days' names slide with their days, over the pane's own background.
        let names = RectF::new(
            timeline.strip.x,
            timeline.area.y,
            timeline.area.right() - timeline.strip.x,
            timeline.strip.y - timeline.area.y,
        );
        {
            let mut row = canvas.with_clip(RenderClip::from_rect_f(names));
            if !row.clip.is_empty() {
                match leaving {
                    Some((old, slide)) => {
                        self.draw_day_names(&mut row, old, view, palette, slide.leaving_dx, false);
                        self.draw_day_names(
                            &mut row,
                            timeline,
                            view,
                            palette,
                            slide.arriving_dx,
                            false,
                        );
                    }
                    None => self.draw_day_names(&mut row, timeline, view, palette, 0.0, true),
                }
            }
        }

        let card = RectF::new(
            timeline.area.x,
            timeline.strip.y,
            timeline.area.width,
            timeline.area.bottom() - timeline.strip.y,
        );
        if !visible(canvas, card) {
            return;
        }
        let radius = (12.0 * s).round();
        let hairline = s.round().max(1.0);
        canvas.fill_rect(card, palette.card);
        {
            let mut inner = canvas.with_clip(RenderClip::from_rect_f(card));
            let days = RectF::new(
                timeline.strip.x,
                card.y,
                card.right() - timeline.strip.x,
                card.height,
            );
            {
                let mut region = inner.with_clip(RenderClip::from_rect_f(days));
                match leaving {
                    Some((old, slide)) => {
                        self.draw_hours_page(
                            &mut region,
                            old,
                            view,
                            palette,
                            slide.leaving_dx,
                            false,
                        );
                        self.draw_hours_page(
                            &mut region,
                            timeline,
                            view,
                            palette,
                            slide.arriving_dx,
                            false,
                        );
                    }
                    None => self.draw_hours_page(&mut region, timeline, view, palette, 0.0, true),
                }
            }
            // What never slides: the hours' labels, the line under the strip and the one
            // between the labels and the days.
            self.draw_gutter(&mut inner, timeline, view, palette, s);
            inner.fill_rect(
                RectF::new(card.x, timeline.view.y, card.width, hairline),
                palette.separator,
            );
            inner.fill_rect(
                RectF::new(timeline.strip.x, card.y, hairline, card.height),
                palette.separator,
            );
            if timeline.max_scroll > 0.5 && view.scroll.hours_alpha > 0.01 {
                draw_overlay_scrollbar(
                    &mut inner,
                    timeline.view,
                    timeline.scroll,
                    timeline.max_scroll * s,
                    view.scroll.hours_alpha,
                    false,
                    palette,
                    s,
                );
            }
        }
        canvas.round_corners(card, radius, straight_to_premul(palette.background));
        canvas.stroke_rounded_rect_specular(card, radius, palette.card_rim, palette.card_rim_low);
    }

    /// Each day's name and number over its column, `dx` pixels from its place; today's
    /// number in its red circle, the selected day's lit.
    fn draw_day_names(
        &mut self,
        canvas: &mut Canvas<'_>,
        timeline: &Timeline,
        view: &View<'_>,
        palette: &Palette,
        dx: f32,
        live: bool,
    ) {
        let s = timeline.scale;
        let state = view.state;
        let dark = state.dark();
        // A day alone writes its weekday in full, from the left; a week centres each name.
        let single = timeline.headers.len() == 1;
        let size = (13.0 * s).round();
        let badge = (24.0 * s).round();
        let gap = (6.0 * s).round();
        for &(date, header) in &timeline.headers {
            let rect = shifted(header, dx);
            if !visible(canvas, rect) {
                continue;
            }
            let hit = Hit::DayHeader(date);
            let tile = inset_rect(rect, (4.0 * s).round());
            let tile_radius = (8.0 * s).round();
            if live && !single && view.hovered(hit) {
                canvas.fill_rounded_rect(
                    tile,
                    tile_radius,
                    with_alpha(palette.primary, if view.pressed(hit) { 0.1 } else { 0.05 }),
                );
            }
            if live && view.focused(hit) {
                focus_ring(canvas, tile, tile_radius, with_alpha(palette.blue, 0.75), s);
            }
            let weekday = usize::from(date.weekday().index());
            let name = if single {
                view.ui.weekdays_full[weekday]
            } else {
                view.ui.weekdays_short[weekday]
            };
            let number = date.day.to_string();
            let today = date == state.today;
            let selected = !single && date == state.selected;
            let weekend = matches!(date.weekday(), Weekday::Saturday | Weekday::Sunday);
            let name_w = self.text.measure_width(name, FontFace::Regular, size);
            let number_w = self
                .text
                .measure_width(&number, FontFace::Semibold, size)
                .max(badge);
            let x = if single {
                rect.x + (12.0 * s).round()
            } else {
                (rect.center_x() - (name_w + gap + number_w) * 0.5).round()
            };
            self.text.draw_text_in_rect(
                canvas,
                name,
                RectF::new(x, rect.y, name_w + 2.0 * s, rect.height),
                FontFace::Regular,
                size,
                if today {
                    today_red(dark)
                } else {
                    with_alpha(palette.secondary, if weekend { 0.6 } else { 0.9 })
                },
            );
            let center = (x + name_w + gap + number_w * 0.5).round();
            let cy = rect.center_y().round();
            if today {
                canvas.fill_circle(center, cy, badge * 0.5, today_red(dark));
            } else if selected {
                canvas.fill_circle(
                    center,
                    cy,
                    badge * 0.5,
                    with_alpha(palette.blue, if dark { 0.3 } else { 0.16 }),
                );
            }
            self.text.draw_text_centered(
                canvas,
                &number,
                RectF::new(center - badge * 0.5, cy - badge * 0.5, badge, badge),
                FontFace::Semibold,
                size,
                if today { 0xFF_FFFFFF } else { palette.primary },
            );
        }
    }

    /// The column left of the days: the strip's caption and each hour's label, with the time
    /// in red where the "now" line is.
    fn draw_gutter(
        &mut self,
        canvas: &mut Canvas<'_>,
        timeline: &Timeline,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        let state = view.state;
        let ink = with_alpha(palette.secondary, 0.85);
        let right_pad = (8.0 * s).round();
        let label = timeline.strip_label;
        let room = (label.width - right_pad - (4.0 * s).round()).max(1.0);
        // The caption shrinks to fit the gutter rather than run under the days.
        let mut size = (10.5 * s).round();
        let width = self
            .text
            .measure_width(view.strings.all_day_short, FontFace::Regular, size);
        if width > room {
            size = (size * room / width).max(8.5 * s).floor();
        }
        self.text.draw_text_right(
            canvas,
            view.strings.all_day_short,
            RectF::new(
                label.x,
                label.y + (4.0 * s).round(),
                (label.width - right_pad).max(1.0),
                (19.0 * s).round(),
            ),
            FontFace::Regular,
            size,
            ink,
        );

        let gutter = RectF::new(
            timeline.area.x,
            timeline.view.y,
            timeline.strip.x - timeline.area.x,
            timeline.view.height,
        );
        let mut hours = canvas.with_clip(RenderClip::from_rect_f(gutter));
        let size = (10.5 * s).round();
        let line_h = (14.0 * s).round();
        let now = timeline
            .columns
            .iter()
            .any(|&(date, _)| date == state.today)
            .then(|| timeline.y_of(state.now.minutes() as f32).round());
        let text_rect = |y: f32| {
            RectF::new(
                gutter.x,
                (y - line_h * 0.5).round(),
                (gutter.width - right_pad).max(1.0),
                line_h,
            )
        };
        for hour in 0..24u8 {
            let y = timeline.y_of(f32::from(hour) * 60.0).round();
            // The time now takes the place of an hour it would cover.
            if now.is_some_and(|now| (now - y).abs() < line_h) {
                continue;
            }
            self.text.draw_text_right(
                &mut hours,
                &hour_label(hour, state.h24),
                text_rect(y),
                FontFace::Regular,
                size,
                ink,
            );
        }
        if let Some(y) = now {
            self.text.draw_text_right(
                &mut hours,
                &format_time(state.now, state.h24),
                text_rect(y),
                FontFace::Semibold,
                size,
                today_red(state.dark()),
            );
        }
    }

    /// One page of days by the hour, `dx` pixels from where it is laid out: the strip of
    /// whole-day events, the hours and their events, the "now" line. `live` is the page the
    /// pointer acts on (the one at rest).
    fn draw_hours_page(
        &mut self,
        canvas: &mut Canvas<'_>,
        timeline: &Timeline,
        view: &View<'_>,
        palette: &Palette,
        dx: f32,
        live: bool,
    ) {
        let s = timeline.scale;
        let state = view.state;
        let dark = state.dark();
        let hairline = s.round().max(1.0);
        let week = timeline.columns.len() > 1;
        let Some(&(_, last)) = timeline.columns.last() else {
            return;
        };
        let left = timeline.columns[0].1.x + dx;
        let right = last.right() + dx;

        // The days: weekends tinted, the selected day of a week lit, a line between days.
        for (col, &(date, column)) in timeline.columns.iter().enumerate() {
            let whole = shifted(
                RectF::new(
                    column.x,
                    timeline.strip.y,
                    column.width,
                    column.bottom() - timeline.strip.y,
                ),
                dx,
            );
            if !visible(canvas, whole) {
                continue;
            }
            if week && matches!(date.weekday(), Weekday::Saturday | Weekday::Sunday) {
                canvas.fill_rect(
                    whole,
                    with_alpha(palette.primary, if dark { 0.045 } else { 0.028 }),
                );
            }
            if week && date == state.selected {
                canvas.fill_rect(
                    whole,
                    with_alpha(palette.blue, if dark { 0.1 } else { 0.05 }),
                );
            }
            if live && state.drag.is_some_and(|drag| drag.target == Some(date)) {
                canvas.fill_rect(
                    whole,
                    with_alpha(palette.blue, if dark { 0.16 } else { 0.09 }),
                );
            }
            if col > 0 {
                canvas.fill_rect(
                    RectF::new(whole.x, whole.y, hairline, whole.height),
                    palette.separator,
                );
            }
        }

        // A new whole-day event, before it is saved: its days in the strip, in its colour.
        if live
            && let Some(editor) = view.editor
            && editor.id.is_none()
            && editor.all_day
        {
            let color = view.data.calendar_color(editor.calendar);
            for &(date, cell) in &timeline.strip_cells {
                if date >= editor.start.date && date <= editor.end.date {
                    canvas.fill_rounded_rect(
                        inset_rect(cell, (3.0 * s).round()),
                        (6.0 * s).round(),
                        with_alpha(color, if dark { 0.4 } else { 0.28 }),
                    );
                }
            }
        }

        // The strip: whole-day events as bars, as on the month page.
        for placed in &timeline.bars {
            let rect = shifted(placed.rect, dx);
            if !visible(canvas, rect) {
                continue;
            }
            let chip = placed.chip;
            let Some(event) = view.data.event(chip.event) else {
                continue;
            };
            let same = |id: ItemId, start: DateTime| id == chip.event && start == chip.start;
            let look = BarLook {
                editing: view.editor.is_some_and(|editor| {
                    editor.id == Some(chip.event) && editor.opened == chip.start
                }),
                hovered: live
                    && state.drag.is_none()
                    && matches!(state.hovered, Some(Hit::Chip { event, start, .. }) if same(event, start)),
                fade: if state.drag.is_some_and(|drag| same(drag.event, drag.start)) {
                    0.35
                } else {
                    1.0
                },
                dark,
            };
            let color = view.data.calendar_color(event.calendar);
            self.draw_bar(canvas, rect, &chip, &event.title, color, look, s);
            if live
                && state.focused
                && matches!(state.keyboard_focus, Some(Hit::Chip { event, start, .. }) if same(event, start))
            {
                focus_ring(
                    canvas,
                    rect,
                    (5.0 * s).round(),
                    with_alpha(palette.blue, 0.75),
                    s,
                );
            }
        }
        for &(day, hidden, more) in &timeline.more {
            let rect = shifted(more, dx);
            if !visible(canvas, rect) {
                continue;
            }
            let hovered = live && view.hovered(Hit::More(day));
            if hovered {
                canvas.fill_rounded_rect(
                    rect,
                    (5.0 * s).round(),
                    with_alpha(palette.primary, 0.08),
                );
            }
            self.text.draw_text_in_rect(
                canvas,
                &format!("+{hidden} {}", view.strings.more),
                RectF::new(
                    rect.x + 5.0 * s,
                    rect.y,
                    (rect.width - 8.0 * s).max(1.0),
                    rect.height,
                ),
                FontFace::Semibold,
                (10.5 * s).round(),
                with_alpha(palette.secondary, if hovered { 1.0 } else { 0.85 }),
            );
        }

        // The hours, which scroll under the strip.
        let mut hours = canvas.with_clip(RenderClip::from_rect_f(timeline.view));
        if hours.clip.is_empty() {
            return;
        }
        for hour in 0..=24u8 {
            let y = timeline.y_of(f32::from(hour) * 60.0).round();
            hours.fill_rect(
                RectF::new(left, y, right - left, hairline),
                palette.separator,
            );
        }
        for placed in &timeline.blocks {
            let rect = shifted(placed.rect, dx);
            if !visible(&hours, rect) {
                continue;
            }
            let block = placed.block;
            let Some(event) = view.data.event(block.event) else {
                continue;
            };
            let same = |id: ItemId, start: DateTime| id == block.event && start == block.start;
            let look = BarLook {
                editing: view.editor.is_some_and(|editor| {
                    editor.id == Some(block.event) && editor.opened == block.start
                }),
                hovered: live
                    && state.drag.is_none()
                    && state.time_drag.is_none()
                    && matches!(
                        state.hovered,
                        Some(Hit::Block { event, start, .. } | Hit::BlockEnd { event, start, .. })
                            if same(event, start)
                    ),
                fade: if state
                    .time_drag
                    .is_some_and(|drag| same(drag.event, drag.start))
                {
                    0.35
                } else {
                    1.0
                },
                dark,
            };
            let color = view.data.calendar_color(event.calendar);
            self.draw_block(&mut hours, rect, &block, &event.title, color, look, view, s);
            if live
                && state.focused
                && matches!(state.keyboard_focus, Some(Hit::Block { event, start, .. }) if same(event, start))
            {
                focus_ring(
                    &mut hours,
                    rect,
                    (5.0 * s).round(),
                    with_alpha(palette.blue, 0.75),
                    s,
                );
            }
        }

        // Now: a red line across today, faint across the rest of the week.
        if let Some(&(_, column)) = timeline
            .columns
            .iter()
            .find(|&&(date, _)| date == state.today)
        {
            let red = today_red(dark);
            let y = timeline.y_of(state.now.minutes() as f32).round();
            let thick = (1.5 * s).round().max(1.0);
            if week {
                hours.fill_rect(
                    RectF::new(left, y, right - left, hairline),
                    with_alpha(red, 0.4),
                );
            }
            let column = shifted(column, dx);
            hours.fill_rect(
                RectF::new(column.x, y - (thick * 0.5).floor(), column.width, thick),
                red,
            );
            hours.fill_circle(column.x + (4.0 * s).round(), y, (4.0 * s).round(), red);
        }

        if !live {
            return;
        }
        // An event being dragged, where it would land, with when it would be.
        let ghost = state
            .time_drag
            .and_then(|drag| {
                let event = view.data.event(drag.event)?;
                Some((
                    drag.from,
                    drag.to,
                    event.title.clone(),
                    view.data.calendar_color(event.calendar),
                    true,
                ))
            })
            // A new event, before it is saved, where it would go.
            .or_else(|| {
                let editor = view
                    .editor
                    .filter(|editor| editor.id.is_none() && !editor.all_day)?;
                let title = editor.title.text().trim();
                Some((
                    editor.start,
                    editor.end.max(editor.start.add_minutes(15)),
                    if title.is_empty() {
                        view.strings.new_event.to_string()
                    } else {
                        title.to_string()
                    },
                    view.data.calendar_color(editor.calendar),
                    false,
                ))
            });
        if let Some((from, to, title, color, lifted)) = ghost {
            let radius = (5.0 * s).round();
            for (index, rect) in timeline.span_rects(from, to).into_iter().enumerate() {
                if lifted {
                    drop_shadow(&mut hours, rect, radius, 10.0 * s, 3.0 * s, 0x40_000000);
                }
                hours.fill_rounded_rect(
                    rect,
                    radius,
                    if lifted {
                        color
                    } else {
                        with_alpha(color, 0.85)
                    },
                );
                if index > 0 {
                    continue;
                }
                let text_x = rect.x + (7.0 * s).round();
                let text_w = (rect.right() - text_x - (4.0 * s).round()).max(1.0);
                let line = (15.0 * s).round();
                let mut text = hours.with_clip(RenderClip::from_rect_f(rect));
                self.text.draw_text_in_rect(
                    &mut text,
                    &title,
                    RectF::new(text_x, rect.y + (2.0 * s).round(), text_w, line),
                    FontFace::Semibold,
                    (11.5 * s).round(),
                    0xFF_FFFFFF,
                );
                self.text.draw_text_in_rect(
                    &mut text,
                    &format!(
                        "{} \u{2013} {}",
                        format_time(from.time, state.h24),
                        format_time(to.time, state.h24)
                    ),
                    RectF::new(text_x, rect.y + (2.0 * s).round() + line, text_w, line),
                    FontFace::Regular,
                    (10.5 * s).round(),
                    0xE0_FFFFFF,
                );
            }
        }
    }

    /// A timed event's piece among the hours: a pastel block with its calendar's colour down
    /// the left, its title and, when there is room, when it starts.
    #[allow(clippy::too_many_arguments)]
    fn draw_block(
        &mut self,
        canvas: &mut Canvas<'_>,
        rect: RectF,
        block: &TimedBlock,
        title: &str,
        color: u32,
        look: BarLook,
        view: &View<'_>,
        s: f32,
    ) {
        let radius = (5.0 * s).round();
        // A piece the event goes on past (into the next day, or from the last) is cut square.
        let mut body = rect;
        if !block.opens {
            body.y -= radius + 1.0;
            body.height += radius + 1.0;
        }
        if !block.closes {
            body.height += radius + 1.0;
        }
        let mut clip = canvas.with_clip(RenderClip::from_rect_f(rect));
        let fill = if look.editing {
            color
        } else {
            let base = if look.dark { 0.3 } else { 0.18 };
            with_alpha(
                color,
                (base + if look.hovered { 0.08 } else { 0.0 }) * look.fade,
            )
        };
        clip.fill_rounded_rect(body, radius, fill);
        let edge = (3.0 * s).round().max(2.0);
        if !look.editing {
            let mut left = clip.with_clip(RenderClip::from_rect_f(RectF::new(
                rect.x,
                rect.y,
                edge,
                rect.height,
            )));
            left.fill_rounded_rect(body, radius, with_alpha(color, look.fade));
        }
        let ink = if look.editing {
            0xFF_FFFFFF
        } else {
            with_alpha(chip_ink(color, look.dark), look.fade)
        };
        let text_x = rect.x + edge + (4.0 * s).round();
        let text_w = (rect.right() - text_x - (3.0 * s).round()).max(1.0);
        let line = (15.0 * s).round();
        // A short piece holds its title alone, in the middle.
        let title_y = if rect.height < line + 4.0 * s {
            rect.y + ((rect.height - line) * 0.5).round()
        } else {
            rect.y + (2.0 * s).round()
        };
        self.text.draw_text_in_rect(
            &mut clip,
            title,
            RectF::new(text_x, title_y, text_w, line),
            FontFace::Semibold,
            (11.5 * s).round(),
            ink,
        );
        if block.opens && rect.height >= line * 2.0 + 4.0 * s {
            self.text.draw_text_in_rect(
                &mut clip,
                &format_time(block.start.time, view.state.h24),
                RectF::new(text_x, title_y + line, text_w, line),
                FontFace::Regular,
                (10.5 * s).round(),
                if look.editing {
                    0xE0_FFFFFF
                } else {
                    with_alpha(ink, 0.8)
                },
            );
        }
    }

    /// The year: twelve small months on a card.
    fn draw_year(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        let Some(year) = layout.year.as_ref() else {
            return;
        };
        let card = year.area;
        if !visible(canvas, card) {
            return;
        }
        let radius = (12.0 * s).round();
        canvas.fill_rect(card, palette.card);
        {
            let mut inner = canvas.with_clip(RenderClip::from_rect_f(card));
            let leaving = view
                .slide
                .and_then(|slide| Some((slide.layout.year.as_ref()?, slide)));
            match leaving {
                Some((old, slide)) => {
                    self.draw_year_page(&mut inner, old, view, palette, slide.leaving_dx, false);
                    self.draw_year_page(&mut inner, year, view, palette, slide.arriving_dx, false);
                }
                None => self.draw_year_page(&mut inner, year, view, palette, 0.0, true),
            }
        }
        canvas.round_corners(card, radius, straight_to_premul(palette.background));
        canvas.stroke_rounded_rect_specular(card, radius, palette.card_rim, palette.card_rim_low);
    }

    /// One year's months, `dx` pixels from where they are laid out: each month's name (red
    /// for this month), its weekdays and its days, with a dot on the days that have events.
    fn draw_year_page(
        &mut self,
        canvas: &mut Canvas<'_>,
        year: &YearLayout,
        view: &View<'_>,
        palette: &Palette,
        dx: f32,
        live: bool,
    ) {
        let s = year.scale;
        let state = view.state;
        let dark = state.dark();
        let first = usize::from(state.week_start.index());
        let title_size = (15.0 * s).round();
        let letter_size = (9.5 * s).round();
        let day_size = (11.0 * s).round();
        for month in &year.months {
            if !visible(canvas, shifted(month.rect, dx)) {
                continue;
            }
            let hit = Hit::YearMonth(month.month);
            let title = shifted(month.title, dx);
            let current =
                month.month.year == state.today.year && month.month.month == state.today.month;
            let (name, _) = month_title(month.month, view.ui);
            let name_w = self
                .text
                .measure_width(name, FontFace::Semibold, title_size);
            let pill = RectF::new(
                title.x - (6.0 * s).round(),
                title.y + (1.0 * s).round(),
                name_w + (12.0 * s).round(),
                title.height - (2.0 * s).round(),
            );
            let hovered = live && view.hovered(hit);
            if hovered {
                canvas.fill_rounded_rect(
                    pill,
                    (pill.height * 0.5).round(),
                    with_alpha(palette.primary, if view.pressed(hit) { 0.12 } else { 0.06 }),
                );
            }
            if live && view.focused(hit) {
                focus_ring(
                    canvas,
                    pill,
                    (pill.height * 0.5).round(),
                    with_alpha(palette.blue, 0.75),
                    s,
                );
            }
            self.text.draw_text_in_rect(
                canvas,
                name,
                RectF::new(
                    title.x,
                    title.y,
                    title.width.max(name_w + 2.0),
                    title.height,
                ),
                FontFace::Semibold,
                title_size,
                if current {
                    today_red(dark)
                } else if hovered {
                    palette.blue
                } else {
                    palette.primary
                },
            );
            for (col, rect) in month.weekdays.iter().enumerate() {
                self.text.draw_text_centered(
                    canvas,
                    view.ui.weekdays_letter[(first + col) % 7],
                    shifted(*rect, dx),
                    FontFace::Regular,
                    letter_size,
                    with_alpha(palette.secondary, 0.7),
                );
            }
            for &(date, cell) in &month.days {
                if date.year != month.month.year || date.month != month.month.month {
                    continue;
                }
                let rect = shifted(cell, dx);
                let (cx, cy) = (rect.center_x().round(), rect.center_y().round());
                let radius = (rect.width.min(rect.height) * 0.5 - s).floor().max(2.0);
                let today = date == state.today;
                let selected = date == state.selected;
                if today {
                    if selected {
                        canvas.fill_circle(
                            cx,
                            cy,
                            radius + 2.0 * s,
                            with_alpha(today_red(dark), 0.3),
                        );
                    }
                    canvas.fill_circle(cx, cy, radius, today_red(dark));
                } else if selected {
                    canvas.fill_circle(
                        cx,
                        cy,
                        radius,
                        with_alpha(palette.blue, if dark { 0.34 } else { 0.18 }),
                    );
                } else if live && view.hovered(Hit::YearDay(date)) {
                    canvas.fill_circle(cx, cy, radius, with_alpha(palette.primary, 0.08));
                }
                let weekend = matches!(date.weekday(), Weekday::Saturday | Weekday::Sunday);
                self.text.draw_text_centered(
                    canvas,
                    &date.day.to_string(),
                    RectF::new(rect.x, rect.y - s, rect.width, rect.height),
                    if today {
                        FontFace::Semibold
                    } else {
                        FontFace::Regular
                    },
                    day_size,
                    if today {
                        0xFF_FFFFFF
                    } else if weekend {
                        with_alpha(palette.primary, 0.6)
                    } else {
                        palette.primary
                    },
                );
                if let Some(mark) = year.mark(date) {
                    canvas.fill_circle(
                        cx,
                        cy + (radius * 0.72).round(),
                        (1.5 * s).max(1.25),
                        if today { 0xFF_FFFFFF } else { mark },
                    );
                }
            }
        }
    }

    fn draw_agenda(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        if !visible(canvas, layout.agenda) {
            return;
        }
        let state = view.state;
        let radius = (12.0 * s).round();
        canvas.fill_rounded_rect(layout.agenda, radius, palette.card);
        canvas.stroke_rounded_rect_specular(
            layout.agenda,
            radius,
            palette.card_rim,
            palette.card_rim_low,
        );
        let day = state.selected;
        self.text.draw_text_in_rect(
            canvas,
            view.ui.weekdays_full[usize::from(day.weekday().index())],
            layout.agenda_title,
            FontFace::Semibold,
            (15.0 * s).round(),
            if day == state.today {
                today_red(state.dark())
            } else {
                palette.primary
            },
        );
        let date = day_and_month(day, view.ui, view.strings);
        let date = match view.strings.lang {
            Language::PtBr => format!("{date} de {}", day.year),
            Language::EnUs => format!("{date}, {}", day.year),
        };
        self.text.draw_text_in_rect(
            canvas,
            &date,
            layout.agenda_subtitle,
            FontFace::Regular,
            (12.0 * s).round(),
            with_alpha(palette.secondary, 0.9),
        );
        let rule_y = layout.agenda_view.y - (5.0 * s).round();
        canvas.fill_rect(
            RectF::new(
                layout.agenda_title.x,
                rule_y,
                layout.agenda_title.width,
                s.round().max(1.0),
            ),
            palette.separator,
        );

        let mut list = canvas.with_clip(RenderClip::from_rect_f(layout.agenda_view));
        if layout.agenda_rows.is_empty() {
            self.text.draw_text_centered(
                &mut list,
                view.strings.no_events,
                RectF::new(
                    layout.agenda_view.x,
                    layout.agenda_view.y,
                    layout.agenda_view.width,
                    (64.0 * s).min(layout.agenda_view.height),
                ),
                FontFace::Regular,
                (13.0 * s).round(),
                with_alpha(palette.secondary, 0.7),
            );
            return;
        }
        for row in &layout.agenda_rows {
            if !visible(&list, row.rect) {
                continue;
            }
            let occurrence = row.occurrence;
            let Some(event) = view.data.event(occurrence.event) else {
                continue;
            };
            let hit = Hit::Agenda {
                event: occurrence.event,
                start: occurrence.start,
            };
            let color = view.data.calendar_color(event.calendar);
            let corner = (8.0 * s).round();
            let editing = view.editor.is_some_and(|editor| {
                editor.id == Some(occurrence.event) && editor.opened == occurrence.start
            });
            let motion = view.motion(hit);
            let lit = 0.055 * motion.hover.clamp(0.0, 1.0) + 0.045 * motion.press.max(0.0);
            if editing {
                list.fill_rounded_rect(row.rect, corner, with_alpha(color, 0.2));
            } else if lit > 0.002 {
                list.fill_rounded_rect(row.rect, corner, with_alpha(palette.primary, lit));
            }
            if view.focused(hit) {
                focus_ring(
                    &mut list,
                    inset_rect(row.rect, 2.0 * s),
                    corner,
                    with_alpha(palette.blue, 0.75),
                    s,
                );
            }
            let bar_w = (3.5 * s).round().max(3.0);
            list.fill_rounded_rect(
                RectF::new(
                    row.rect.x + (7.0 * s).round(),
                    row.rect.y + (7.0 * s).round(),
                    bar_w,
                    row.rect.height - (14.0 * s).round(),
                ),
                bar_w * 0.5,
                color,
            );
            let text_x = row.rect.x + (18.0 * s).round();
            let text_w = (row.rect.right() - text_x - 8.0 * s).max(1.0);
            self.text.draw_text_in_rect(
                &mut list,
                &event.title,
                RectF::new(
                    text_x,
                    row.rect.y + (6.0 * s).round(),
                    text_w,
                    (18.0 * s).round(),
                ),
                FontFace::Semibold,
                (13.0 * s).round(),
                palette.primary,
            );
            let mut detail = occurrence_span(
                occurrence.start,
                occurrence.end,
                event.all_day,
                day,
                state.h24,
                view.strings,
            );
            if !event.location.is_empty() {
                detail.push_str("  ·  ");
                detail.push_str(&event.location);
            }
            self.text.draw_text_in_rect(
                &mut list,
                &detail,
                RectF::new(
                    text_x,
                    row.rect.y + (24.0 * s).round(),
                    text_w,
                    (16.0 * s).round(),
                ),
                FontFace::Regular,
                (11.5 * s).round(),
                with_alpha(palette.secondary, 0.9),
            );
        }
        if layout.agenda_max_scroll > 0.5 && view.scroll.agenda_alpha > 0.01 {
            draw_overlay_scrollbar(
                &mut list,
                layout.agenda_view,
                view.scroll.agenda * s,
                layout.agenda_max_scroll * s,
                view.scroll.agenda_alpha,
                false,
                palette,
                s,
            );
        }
    }

    /// The copy of a dragged event that follows the pointer.
    fn draw_drag(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        drag: DragView,
        s: f32,
    ) {
        let Some(event) = view.data.event(drag.event) else {
            return;
        };
        let color = view.data.calendar_color(event.calendar);
        let width = (layout.day_width() - (10.0 * s).round()).max(24.0 * s);
        let rect = RectF::new(
            (drag.x - width * 0.5).round(),
            (drag.y - 10.0 * s).round(),
            width,
            (20.0 * s).round(),
        );
        let radius = (6.0 * s).round();
        drop_shadow(canvas, rect, radius, 12.0 * s, 4.0 * s, 0x50_000000);
        canvas.fill_rounded_rect(rect, radius, color);
        self.text.draw_text_in_rect(
            canvas,
            &event.title,
            RectF::new(
                rect.x + 7.0 * s,
                rect.y,
                (rect.width - 12.0 * s).max(1.0),
                rect.height,
            ),
            FontFace::Semibold,
            (11.0 * s).round(),
            0xFF_FFFFFF,
        );
    }

    fn draw_editor(
        &mut self,
        canvas: &mut Canvas<'_>,
        card: &EditorLayout,
        editor: &Editor,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        let state = view.state;
        let dark = state.dark();
        let strings = view.strings;
        let radius = (16.0 * s).round();
        card_shadow(canvas, card.card, radius, s, dark, false, 1.0);
        // A thick pane of glass: the month shows through as blurred colour, never as text.
        let tint = if dark { 0xD6_2A2A2E } else { 0xDE_F6F6F8 };
        self.card_glass
            .panel(canvas, card.card, radius, s, state.appearance.glass, tint);
        glass_rim(
            canvas,
            card.card,
            radius,
            palette.panel_rim,
            palette.panel_rim_low,
        );
        let mut inner = canvas.with_clip(RenderClip::from_rect_f(card.card));
        let canvas = &mut inner;

        let line = with_alpha(palette.primary, if dark { 0.14 } else { 0.1 });
        canvas.fill_rect(card.rule, line);
        canvas.fill_rect(card.button_rule, line);
        // A text well lightens under the pointer, by its spring.
        let well = |lit: f32| {
            with_alpha(
                palette.primary,
                if dark {
                    0.1 + 0.05 * lit
                } else {
                    0.06 + 0.04 * lit
                },
            )
        };
        let ring = with_alpha(palette.blue, 0.8);

        for &(field, rect) in &card.labels {
            let label = match field {
                EditorField::AllDay => strings.all_day,
                EditorField::StartDate => strings.starts,
                EditorField::EndDate => strings.ends,
                EditorField::Repeat => strings.repeat,
                EditorField::Alert => strings.alert,
                EditorField::Calendar => strings.calendar,
                EditorField::Location => strings.location,
                EditorField::Notes => strings.notes,
                _ => continue,
            };
            self.text.draw_text_in_rect(
                canvas,
                label,
                rect,
                FontFace::Regular,
                (12.5 * s).round(),
                with_alpha(palette.primary, 0.78),
            );
        }
        if let Some(prompt) = card.prompt {
            self.text.draw_text_in_rect(
                canvas,
                strings.delete_which,
                prompt,
                FontFace::Regular,
                (12.5 * s).round(),
                palette.primary,
            );
        }

        for &(field, rect) in &card.fields {
            let active = card.active.contains(&field);
            let focused = state.focused && active && editor.focus == field;
            let hovered = active
                && matches!(
                    state.hovered,
                    Some(Hit::Editor(EditorHit::Field(id))) if id == field
                );
            let box_radius = (7.0 * s).round();
            match field {
                EditorField::Title => {
                    let color = view.data.calendar_color(editor.calendar);
                    canvas.fill_circle(
                        rect.x + (12.0 * s).round(),
                        rect.center_y(),
                        5.0 * s,
                        color,
                    );
                    if let Some(text) = editor.text_field(field) {
                        text.draw(
                            &mut self.text,
                            canvas,
                            EditorLayout::text_rect(field, rect, s),
                            &Self::field_style(field, palette, s),
                            focused,
                            strings.new_event,
                        );
                    }
                }
                EditorField::AllDay => {
                    let motion = state
                        .switch_motion
                        .filter(|motion| motion.control == Toggle::AllDay);
                    let (position, morph, stretch) = motion
                        .map_or((if editor.all_day { 1.0 } else { 0.0 }, 0.0, 0.0), |m| {
                            (m.position, m.morph, m.stretch)
                        });
                    draw_switch(
                        canvas,
                        rect,
                        SwitchLook {
                            position,
                            morph,
                            stretch,
                            hovered,
                            focused,
                            dimmed: !active,
                        },
                        state.appearance.glass,
                        palette,
                        s,
                    );
                }
                EditorField::StartDate
                | EditorField::StartTime
                | EditorField::EndDate
                | EditorField::EndTime
                | EditorField::Location
                | EditorField::Notes => {
                    let lit = if focused {
                        1.0
                    } else {
                        view.motion(Hit::Editor(EditorHit::Field(field))).hover
                    };
                    canvas.fill_rounded_rect(rect, box_radius, well(lit));
                    if focused {
                        focus_ring(canvas, rect, box_radius, ring, s);
                    }
                    if let Some(text) = editor.text_field(field) {
                        text.draw(
                            &mut self.text,
                            canvas,
                            EditorLayout::text_rect(field, rect, s),
                            &Self::field_style(field, palette, s),
                            focused,
                            "",
                        );
                    }
                }
                EditorField::Repeat | EditorField::Alert | EditorField::Calendar => {
                    let (value, dot) = chooser_value(editor, field, view);
                    let popup_id = match field {
                        EditorField::Repeat => CalendarPopup::Repeat,
                        EditorField::Alert => CalendarPopup::Alert,
                        _ => CalendarPopup::Calendar,
                    };
                    let list = view.popup.filter(|list| list.id == popup_id);
                    popup::draw_button(
                        canvas,
                        &mut self.text,
                        rect,
                        &value,
                        PopupButtonLook {
                            hovered,
                            open: list.is_some_and(PopupList::is_open),
                            focused,
                            dimmed: !active,
                            covered: list.map_or(0.0, PopupList::shown),
                            dot,
                        },
                        palette,
                        s,
                    );
                }
                EditorField::Delete
                | EditorField::Cancel
                | EditorField::Save
                | EditorField::DeleteThis
                | EditorField::DeleteAll => {
                    let (label, tone, face) = match field {
                        EditorField::Save => {
                            (strings.save, ButtonTone::Prominent, FontFace::Semibold)
                        }
                        EditorField::Cancel => {
                            (strings.cancel, ButtonTone::Plain, FontFace::Regular)
                        }
                        other => (
                            match other {
                                EditorField::DeleteThis => strings.delete_this,
                                EditorField::DeleteAll => strings.delete_all,
                                _ => strings.delete,
                            },
                            ButtonTone::Destructive,
                            FontFace::Regular,
                        ),
                    };
                    let drawn = self.glass_button(
                        canvas,
                        rect,
                        rect.height * 0.5,
                        Hit::Editor(EditorHit::Field(field)),
                        tone,
                        focused,
                        false,
                        view,
                        palette,
                        s,
                    );
                    self.text.draw_text_centered(
                        canvas,
                        label,
                        drawn,
                        face,
                        (12.5 * s).round(),
                        button_ink(tone, palette, false),
                    );
                }
            }
        }
    }

    /// The Alarms section: a card for each alarm, or a word on how to add one, and the alarm
    /// editor's card over them.
    fn draw_alarms(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        let Some(list) = layout.alarms.as_ref() else {
            return;
        };
        let dark = view.state.dark();
        if let Some([tile, title, hint]) = list.empty {
            let (glyph, color) = section_tile(Section::Alarms);
            let radius = (12.0 * s).round();
            canvas.draw_rounded_shadow(tile, radius, 4.0 * s, 1.0 * s, 0x2A_000000);
            canvas.fill_rounded_rect(tile, radius, color);
            canvas.stroke_rounded_rect_specular(tile, radius, 0x55_FFFFFF, 0x1A_000000);
            self.blit_glyph(
                canvas,
                glyph,
                (32.0 * s).round() as u32,
                tile.center_x(),
                tile.center_y(),
                0xFF_FFFFFF,
            );
            self.text.draw_text_centered(
                canvas,
                view.strings.no_alarms,
                title,
                FontFace::Semibold,
                (17.0 * s).round(),
                palette.primary,
            );
            self.text.draw_text_centered(
                canvas,
                view.strings.no_alarms_hint,
                hint,
                FontFace::Regular,
                (12.5 * s).round(),
                palette.secondary,
            );
        }
        {
            // The cards scroll under the title; their focus ring may stand out of the list.
            let mut clipped =
                canvas.with_clip(RenderClip::from_rect_f(inflate(list.area, 4.0 * s)));
            let now = DateTime {
                date: view.state.today,
                time: view.state.now,
            };
            for row in &list.rows {
                if visible(&clipped, inflate(row.rect, 4.0 * s)) {
                    self.draw_alarm_row(&mut clipped, row, now, view, palette, s);
                }
            }
        }
        if list.max_scroll > 0.5 && view.scroll.alarms_alpha > 0.01 {
            draw_overlay_scrollbar(
                canvas,
                list.area,
                view.scroll.alarms * s,
                list.max_scroll * s,
                view.scroll.alarms_alpha,
                false,
                palette,
                s,
            );
        }
        if view.veil {
            canvas.fill_rect(layout.pane, card_veil(dark));
        }
    }

    fn draw_alarm_row(
        &mut self,
        canvas: &mut Canvas<'_>,
        row: &AlarmRow,
        now: DateTime,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        let Some(alarm) = view.data.alarm(row.id) else {
            return;
        };
        let state = view.state;
        let active = alarm.is_active(view.runtime);
        let hit = Hit::Alarm(AlarmHit::Row(row.id));
        let switch_hit = Hit::Alarm(AlarmHit::Switch(row.id));
        let radius = (14.0 * s).round();
        // Under the pointer the card rises a little (its shadow grows); pressed, it settles.
        let motion = view.motion(hit);
        let lift = (motion.hover - motion.press.max(0.0) * 0.7).clamp(0.0, 1.0);
        drop_shadow(
            canvas,
            row.rect,
            radius,
            (6.0 + 6.0 * lift) * s,
            (1.0 + 2.0 * lift) * s,
            with_alpha(palette.panel_shadow, 0.85 + 0.15 * lift),
        );
        canvas.fill_rounded_rect(row.rect, radius, palette.card);
        let lit = 0.035 * motion.hover.clamp(0.0, 1.0) + 0.035 * motion.press.max(0.0);
        if lit > 0.001 {
            canvas.fill_rounded_rect(row.rect, radius, with_alpha(palette.primary, lit));
        }
        canvas.stroke_rounded_rect_specular(
            row.rect,
            radius,
            palette.card_rim,
            palette.card_rim_low,
        );
        if view.focused(hit) {
            focus_ring(canvas, row.rect, radius, with_alpha(palette.blue, 0.75), s);
        }

        // An alarm that is off keeps its time, faded.
        let ink = if active {
            palette.primary
        } else {
            with_alpha(palette.primary, 0.42)
        };
        let sub = if active {
            palette.secondary
        } else {
            with_alpha(palette.secondary, 0.62)
        };
        let time = format_time(alarm.time, state.h24);
        let (main, suffix) = match time.rsplit_once(' ') {
            Some((main, suffix)) if !state.h24 => (main.to_string(), suffix.to_string()),
            _ => (time.clone(), String::new()),
        };
        let size = (40.0 * s).round();
        self.text
            .draw_text_in_rect(canvas, &main, row.time, FontFace::Regular, size, ink);
        if !suffix.is_empty() {
            // "AM" small, on the time's line.
            let small = (17.0 * s).round();
            let x = row.time.x + self.text.measure_width(&main, FontFace::Regular, size) + 4.0 * s;
            self.text.draw_text_in_rect(
                canvas,
                &suffix,
                RectF::new(
                    x,
                    row.time.y + (size - small) * 0.3,
                    (row.time.right() - x).max(1.0),
                    row.time.height,
                ),
                FontFace::Regular,
                small,
                ink,
            );
        }

        let name = if alarm.label.trim().is_empty() {
            view.strings.alarm
        } else {
            alarm.label.trim()
        };
        let days = alarm_days(alarm.days, state.week_start, view.ui, view.strings);
        let detail_size = (12.5 * s).round();
        let detail = self.text.ellipsize(
            &format!("{name} · {days}"),
            FontFace::Regular,
            detail_size,
            row.detail.width,
        );
        self.text.draw_text_in_rect(
            canvas,
            &detail,
            row.detail,
            FontFace::Regular,
            detail_size,
            sub,
        );

        // When it rings next, while it is on; "Snooze" while it waits out one.
        let rings = if !active {
            None
        } else if view.runtime.snoozed.contains_key(&row.id) {
            Some((
                view.strings.snoozed.to_string(),
                section_tile(Section::Alarms).1,
            ))
        } else {
            alarm
                .next_ring(view.runtime, now)
                .map(|ring| (rings_in(now.minutes_until(ring), view.strings), sub))
        };
        if let Some((text, color)) = rings {
            self.text.draw_text_right(
                canvas,
                &text,
                row.rings,
                FontFace::Regular,
                (11.5 * s).round(),
                color,
            );
        }

        let motion = state
            .switch_motion
            .filter(|motion| motion.control == Toggle::Alarm(row.id));
        let (position, morph, stretch) = motion
            .map_or((if active { 1.0 } else { 0.0 }, 0.0, 0.0), |m| {
                (m.position, m.morph, m.stretch)
            });
        draw_switch(
            canvas,
            row.switch,
            SwitchLook {
                position,
                morph,
                stretch,
                hovered: view.hovered(switch_hit),
                focused: view.focused(switch_hit),
                dimmed: false,
            },
            state.appearance.glass,
            palette,
            s,
        );
    }

    /// The alarm editor: a card of glass in the middle of the pane.
    fn draw_alarm_editor(
        &mut self,
        canvas: &mut Canvas<'_>,
        card: &AlarmEditorLayout,
        editor: &AlarmEditor,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
    ) {
        let state = view.state;
        let dark = state.dark();
        let strings = view.strings;
        let radius = (18.0 * s).round();
        card_shadow(canvas, card.card, radius, s, dark, true, 1.0);
        let tint = if dark { 0xD6_2A2A2E } else { 0xDE_F6F6F8 };
        self.card_glass
            .panel(canvas, card.card, radius, s, state.appearance.glass, tint);
        glass_rim(
            canvas,
            card.card,
            radius,
            palette.panel_rim,
            palette.panel_rim_low,
        );
        let mut inner = canvas.with_clip(RenderClip::from_rect_f(card.card));
        let canvas = &mut inner;

        self.text.draw_text_centered(
            canvas,
            if editor.id.is_some() {
                strings.alarm
            } else {
                strings.new_alarm
            },
            card.heading,
            FontFace::Semibold,
            (14.5 * s).round(),
            palette.primary,
        );
        let line = with_alpha(palette.primary, if dark { 0.14 } else { 0.1 });
        canvas.fill_rect(card.rule, line);
        let well = |lit: f32| {
            with_alpha(
                palette.primary,
                if dark {
                    0.1 + 0.05 * lit
                } else {
                    0.06 + 0.04 * lit
                },
            )
        };
        let ring = with_alpha(palette.blue, 0.8);
        for &(field, rect) in &card.labels {
            let label = match field {
                AlarmField::Label => strings.label,
                AlarmField::Sound => strings.sound,
                AlarmField::Snooze => strings.snooze,
                _ => continue,
            };
            self.text.draw_text_in_rect(
                canvas,
                label,
                rect,
                FontFace::Regular,
                (12.5 * s).round(),
                with_alpha(palette.primary, 0.78),
            );
        }

        for &(field, rect) in &card.fields {
            let focused = state.focused && editor.focus == field;
            let hovered = matches!(
                state.hovered,
                Some(Hit::Alarm(AlarmHit::Field(id))) if id == field
            );
            match field {
                AlarmField::Time | AlarmField::Label => {
                    let box_radius =
                        (if field == AlarmField::Time { 12.0 } else { 7.0 } * s).round();
                    let lit = if focused {
                        1.0
                    } else {
                        view.motion(Hit::Alarm(AlarmHit::Field(field))).hover
                    };
                    canvas.fill_rounded_rect(rect, box_radius, well(lit));
                    if focused {
                        focus_ring(canvas, rect, box_radius, ring, s);
                    }
                    if let Some(text) = editor.text_field(field) {
                        let style = Self::alarm_field_style(field, palette, s);
                        let at = self.alarm_text_rect(field, rect, text.text(), &style, s);
                        text.draw(
                            &mut self.text,
                            canvas,
                            at,
                            &style,
                            focused,
                            if field == AlarmField::Label {
                                strings.alarm
                            } else {
                                ""
                            },
                        );
                    }
                }
                AlarmField::Day(day) => {
                    // A drop of glass: accent-filled while the day is on; it bounces when
                    // turned on or off.
                    let on = editor.days.contains(day);
                    let tone = if on {
                        ButtonTone::Prominent
                    } else {
                        ButtonTone::Plain
                    };
                    let drawn = self.glass_button(
                        canvas,
                        rect,
                        rect.width * 0.5,
                        Hit::Alarm(AlarmHit::Field(field)),
                        tone,
                        focused,
                        false,
                        view,
                        palette,
                        s,
                    );
                    self.text.draw_text_centered(
                        canvas,
                        view.ui.weekdays_short[usize::from(day.index())],
                        drawn,
                        if on {
                            FontFace::Semibold
                        } else {
                            FontFace::Regular
                        },
                        (11.0 * s).round(),
                        if on { 0xFF_FFFFFF } else { palette.primary },
                    );
                }
                AlarmField::Sound => {
                    let list = view.popup.filter(|list| list.id == CalendarPopup::Sound);
                    let label = alarm_sound_name(editor.sound, strings);
                    popup::draw_button(
                        canvas,
                        &mut self.text,
                        rect,
                        &label,
                        PopupButtonLook {
                            hovered,
                            open: list.is_some_and(PopupList::is_open),
                            focused,
                            dimmed: false,
                            covered: list.map_or(0.0, PopupList::shown),
                            dot: None,
                        },
                        palette,
                        s,
                    );
                }
                AlarmField::Snooze => {
                    let motion = state
                        .switch_motion
                        .filter(|motion| motion.control == Toggle::Snooze);
                    let (position, morph, stretch) = motion
                        .map_or((if editor.snooze { 1.0 } else { 0.0 }, 0.0, 0.0), |m| {
                            (m.position, m.morph, m.stretch)
                        });
                    draw_switch(
                        canvas,
                        rect,
                        SwitchLook {
                            position,
                            morph,
                            stretch,
                            hovered,
                            focused,
                            dimmed: false,
                        },
                        state.appearance.glass,
                        palette,
                        s,
                    );
                }
                AlarmField::Delete | AlarmField::Cancel | AlarmField::Save => {
                    let (label, tone, face) = match field {
                        AlarmField::Save => {
                            (strings.save, ButtonTone::Prominent, FontFace::Semibold)
                        }
                        AlarmField::Cancel => {
                            (strings.cancel, ButtonTone::Plain, FontFace::Regular)
                        }
                        _ => (strings.delete, ButtonTone::Destructive, FontFace::Regular),
                    };
                    let drawn = self.glass_button(
                        canvas,
                        rect,
                        rect.height * 0.5,
                        Hit::Alarm(AlarmHit::Field(field)),
                        tone,
                        focused,
                        false,
                        view,
                        palette,
                        s,
                    );
                    self.text.draw_text_centered(
                        canvas,
                        label,
                        drawn,
                        face,
                        (12.5 * s).round(),
                        button_ink(tone, palette, false),
                    );
                }
            }
        }
    }

    fn blit_glyph(
        &mut self,
        canvas: &mut Canvas<'_>,
        glyph: Glyph,
        size: u32,
        cx: f32,
        cy: f32,
        color: u32,
    ) {
        let mask = self
            .glyphs
            .entry((glyph, size))
            .or_insert_with(|| glyphs::mask(glyph, size));
        let side = size as i32;
        let x = (cx - side as f32 * 0.5).round() as i32;
        let y = (cy - side as f32 * 0.5).round() as i32;
        canvas.blit_alpha_mask(mask, size as usize, size as usize, x, y, color);
    }
}

/// Builds the dynamic `PopupItem` rows and currently checked index for `id`.
pub(super) fn popup_items(
    id: CalendarPopup,
    data: &CalendarData,
    editor: Option<&Editor>,
    alarm_editor: Option<&AlarmEditor>,
    strings: &'static CalendarStrings,
) -> Option<(Vec<PopupItem>, Option<usize>)> {
    match id {
        CalendarPopup::Repeat => {
            let editor = editor?;
            let items = strings
                .repeat_units
                .iter()
                .map(|&label| PopupItem::label(label))
                .collect();
            let checked = REPEAT_UNITS.iter().position(|&unit| unit == editor.repeat);
            Some((items, checked))
        }
        CalendarPopup::Alert => {
            let editor = editor?;
            let choices = alert_choices(editor.alert);
            let items = choices
                .iter()
                .map(|&choice| match ALERT_CHOICES.iter().position(|c| *c == choice) {
                    Some(index) => PopupItem::label(strings.alerts[index]),
                    None => PopupItem::label(format!("{} min", choice.unwrap_or(0))),
                })
                .collect();
            let checked = choices.iter().position(|&c| c == editor.alert);
            Some((items, checked))
        }
        CalendarPopup::Calendar => {
            let editor = editor?;
            let items = editor
                .calendars()
                .iter()
                .map(|&cal_id| {
                    let name = data
                        .calendar(cal_id)
                        .map(|cal| cal.name.clone())
                        .unwrap_or_default();
                    let color = data.calendar_color(cal_id);
                    PopupItem::with_dot(name, color)
                })
                .collect();
            let checked = editor
                .calendars()
                .iter()
                .position(|&cal_id| cal_id == editor.calendar);
            Some((items, checked))
        }
        CalendarPopup::Sound => {
            let editor = alarm_editor?;
            let items = (1..=ALARM_SOUNDS)
                .map(|sound| PopupItem::label(alarm_sound_name(sound, strings)))
                .collect();
            let checked = Some(usize::from(editor.sound.clamp(1, ALARM_SOUNDS) - 1));
            Some((items, checked))
        }
    }
}

/// What a chooser row of the editor says, and the colour dot before it (a calendar's).
fn chooser_value(editor: &Editor, field: EditorField, view: &View<'_>) -> (String, Option<u32>) {
    let strings = view.strings;
    match field {
        EditorField::Repeat => {
            let index = match editor.repeat {
                RepeatUnit::Never => 0,
                RepeatUnit::Day => 1,
                RepeatUnit::Week => 2,
                RepeatUnit::Month => 3,
                RepeatUnit::Year => 4,
            };
            (strings.repeat_units[index].to_string(), None)
        }
        EditorField::Alert => {
            let value = match ALERT_CHOICES
                .iter()
                .position(|choice| *choice == editor.alert)
            {
                Some(index) => strings.alerts[index].to_string(),
                // A lead time the file holds that the chooser does not offer.
                None => format!("{} min", editor.alert.unwrap_or(0)),
            };
            (value, None)
        }
        _ => (
            view.data
                .calendar(editor.calendar)
                .map(|calendar| calendar.name.clone())
                .unwrap_or_default(),
            Some(view.data.calendar_color(editor.calendar)),
        ),
    }
}

/// The shadows under an editor's card, `alpha` of them: a wide, faint one under a tight one,
/// so the card floats over the page. The alarm editor's, a sheet over the pane, is deeper.
pub(super) fn card_shadow(
    canvas: &mut Canvas<'_>,
    card: RectF,
    radius: f32,
    s: f32,
    dark: bool,
    alarm: bool,
    alpha: f32,
) {
    let (spread, drop, wide) = match (alarm, dark) {
        (true, true) => (48.0, 16.0, 0x58_000000),
        (true, false) => (48.0, 16.0, 0x2A_000000),
        (false, true) => (44.0, 14.0, 0x50_000000),
        (false, false) => (44.0, 14.0, 0x26_000000),
    };
    let tight = if dark { 0x40_000000 } else { 0x1C_000000 };
    drop_shadow(
        canvas,
        card,
        radius,
        spread * s,
        drop * s,
        with_alpha(wide, alpha),
    );
    drop_shadow(
        canvas,
        card,
        radius,
        7.0 * s,
        1.5 * s,
        with_alpha(tight, alpha),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::finder_fonts::Win32FontSource;
    use shell_core::calendar::{Event, TimeGrid, calendar_strings, day_agenda, marked_days};
    use shell_core::ui_strings;
    use shell_ports::FontSourcePort;

    use super::super::layout::Content;
    use super::super::timeline::{STRIP_LANES, scroll_to_minute};

    const DAY: Date = Date::new(2026, 12, 7);

    #[test]
    fn the_calendar_rasterizes_an_opaque_pane_and_a_translucent_sidebar_offscreen() {
        let mut data = CalendarData::default();
        data.ensure_calendars(&[("Pessoal", 0xFF_0A84FF), ("Trabalho", 0xFF_AF52DE)]);
        let id = data.new_id();
        data.events.push(Event {
            id,
            calendar: data.calendars[0].id,
            title: "Dentista".into(),
            start: DAY.at(15, 0),
            end: DAY.at(16, 0),
            ..Event::default()
        });
        let (w, h, scale) = (1040u32, 700u32, 1.0f32);
        let page = MonthPage::new(
            &data,
            DAY,
            Weekday::Sunday,
            Layout::month_lanes(w, h, scale),
        );
        let agenda = day_agenda(&data, DAY);
        let marks = marked_days(&data, page.days[0], page.days[41].add_days(1));
        let editor = Editor::new_event(&data, DAY.at(9, 0), Language::PtBr, true);
        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        for (dark, with_editor) in [(false, false), (true, false), (false, true), (true, true)] {
            let layout = Layout::new(
                w,
                h,
                scale,
                Section::Calendar,
                &Content {
                    view: CalendarView::Month,
                    page: &page,
                    grid: None,
                    hours_scroll: 0.0,
                    year: DAY.year,
                    year_marks: &[],
                    mini: DAY,
                    week_start: Weekday::Sunday,
                    calendars: &data.calendars,
                    agenda: &agenda,
                    agenda_scroll: 0.0,
                    editor: with_editor.then_some((&editor, DAY)),
                    alarms: &[],
                    alarms_scroll: 0.0,
                    alarm_editor: None,
                    card_at: None,
                    clocks: super::super::layout::ClockContent::default(),
                },
            );
            let state = ViewState {
                focused: true,
                ..ViewState::new(
                    Appearance {
                        interface: if dark {
                            shell_core::InterfaceTheme::Dark
                        } else {
                            shell_core::InterfaceTheme::Light
                        },
                        ..Appearance::default()
                    },
                    dark,
                    DAY,
                )
            };
            let view = View {
                state: &state,
                data: &data,
                strings: calendar_strings(Language::PtBr),
                ui: ui_strings(Language::PtBr),
                period: DAY.first_of_month(),
                page: &page,
                marks: &marks,
                editor: with_editor.then_some(&editor),
                slide: None,
                runtime: &Runtime::default(),
                alarm_editor: None,
                veil: false,
                buttons: &ButtonPhysics::default(),
                pill: None,
                selection: None,
                mini_selection: None,
                mini_slide: None,
                clocks: ClockView::default(),
                popup: None,
                scroll: ScrollView::default(),
            };
            let mut frame = vec![0u32; (w * h) as usize];
            scene.draw(
                &mut Canvas::new(&mut frame, w as usize, h as usize),
                &layout,
                &view,
                true,
                ScreenRect::new(0, 0, w as i32, h as i32),
            );
            let alpha = |x: f32, y: f32| frame[y as usize * w as usize + x as usize] >> 24;
            // The pane is opaque everywhere; the sidebar lets the desktop through.
            for (_, cell) in layout.cells {
                assert_eq!(alpha(cell.center_x(), cell.center_y()), 0xFF, "dark {dark}");
            }
            assert_eq!(
                alpha(layout.agenda.center_x(), layout.agenda.center_y()),
                0xFF
            );
            assert_eq!(alpha(layout.title.x, layout.title.center_y()), 0xFF);
            let gap = layout.calendar_rows.last().unwrap().rect;
            assert!(
                alpha(gap.center_x(), gap.bottom() + 40.0) < 0xFF,
                "the sidebar is a translucent material (dark {dark})"
            );
            // Today's circle is drawn in the month and in the small month.
            let today = layout.cell(DAY).unwrap();
            let badge = (today.right() - 17.0, today.y + 15.0);
            if !with_editor {
                let px = frame[badge.1 as usize * w as usize + badge.0 as usize];
                assert!(
                    (px >> 16) & 0xFF > 0xC0 && (px >> 8) & 0xFF > 0x80,
                    "white number on today's red circle: {px:08X}"
                );
            }
            if let Some(card) = &layout.editor {
                // The editor's card covers the month with glass that is all but opaque.
                assert_eq!(alpha(card.card.center_x(), card.card.center_y()), 0xFF);
            }
        }
    }

    #[test]
    fn the_focus_ring_is_round_around_a_round_button_and_clear_of_it() {
        for s in [1.0f32, 1.5, 2.0] {
            let side = (40.0 * s) as usize + 20;
            let mut frame = vec![0u32; side * side];
            let mut canvas = Canvas::new(&mut frame, side, side);
            let d = (34.0 * s).round();
            let c = side as f32 * 0.5;
            let button = RectF::new(c - d * 0.5, c - d * 0.5, d, d);
            focus_ring(&mut canvas, button, d * 0.5, 0xFF_0A84FF, s);
            let alpha = |x: f32, y: f32| frame[y as usize * side + x as usize] >> 24;
            let r = d * 0.5;
            let middle = r + (FOCUS_RING_GAP + FOCUS_RING_WIDTH * 0.5) * s;
            // Across and on the diagonal, the band is as far from the centre: a circle.
            let diagonal = middle / std::f32::consts::SQRT_2;
            for (x, y) in [
                (c + middle, c),
                (c - middle, c),
                (c, c + middle),
                (c + diagonal, c + diagonal),
                (c - diagonal, c - diagonal),
            ] {
                assert!(alpha(x, y) > 0xC0, "scale {s}: ring at ({x}, {y})");
            }
            // Inside the button nothing is drawn (the button shows), nor far outside.
            assert_eq!(alpha(c, c), 0, "scale {s}");
            assert_eq!(alpha(c + r * 0.6, c + r * 0.6), 0, "scale {s}");
            let past = middle + FOCUS_RING_WIDTH * s + 2.0;
            assert_eq!(alpha(c + past, c), 0, "scale {s}");
        }
    }

    #[test]
    fn the_hours_and_the_year_rasterize_their_events_today_and_now() {
        let mut data = CalendarData::default();
        data.ensure_calendars(&[("Pessoal", 0xFF_0A84FF)]);
        let id = data.new_id();
        data.events.push(Event {
            id,
            calendar: data.calendars[0].id,
            title: "Dentista".into(),
            start: DAY.at(15, 0),
            end: DAY.at(16, 0),
            ..Event::default()
        });
        let (w, h, scale) = (1040u32, 700u32, 1.0f32);
        let page = MonthPage::new(&data, DAY, Weekday::Sunday, 0);
        let marks = marked_days(&data, page.days[0], page.days[41].add_days(1));
        let year_marks = marked_days(&data, Date::new(2026, 1, 1), Date::new(2027, 1, 1));
        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        for (view_kind, dark) in [
            (CalendarView::Week, false),
            (CalendarView::Week, true),
            (CalendarView::Day, false),
            (CalendarView::Year, true),
        ] {
            let grid = match view_kind {
                CalendarView::Week => Some(TimeGrid::new(&data, DAY.add_days(-1), 7, STRIP_LANES)),
                CalendarView::Day => Some(TimeGrid::new(&data, DAY, 1, STRIP_LANES)),
                _ => None,
            };
            let agenda = day_agenda(&data, DAY);
            let layout = Layout::new(
                w,
                h,
                scale,
                Section::Calendar,
                &Content {
                    view: view_kind,
                    page: &page,
                    grid: grid.as_ref(),
                    hours_scroll: scroll_to_minute(9 * 60),
                    year: 2026,
                    year_marks: &year_marks,
                    mini: DAY,
                    week_start: Weekday::Sunday,
                    calendars: &data.calendars,
                    agenda: &agenda,
                    agenda_scroll: 0.0,
                    editor: None,
                    alarms: &[],
                    alarms_scroll: 0.0,
                    alarm_editor: None,
                    card_at: None,
                    clocks: super::super::layout::ClockContent::default(),
                },
            );
            let mut state = ViewState::new(
                Appearance {
                    interface: if dark {
                        shell_core::InterfaceTheme::Dark
                    } else {
                        shell_core::InterfaceTheme::Light
                    },
                    ..Appearance::default()
                },
                dark,
                DAY,
            );
            state.view = view_kind;
            state.now = TimeOfDay::new(10, 30);
            let view = View {
                state: &state,
                data: &data,
                strings: calendar_strings(Language::PtBr),
                ui: ui_strings(Language::PtBr),
                period: match view_kind {
                    CalendarView::Week => DAY.add_days(-1),
                    CalendarView::Year => Date::new(2026, 1, 1),
                    _ => DAY,
                },
                page: &page,
                marks: &marks,
                editor: None,
                slide: None,
                runtime: &Runtime::default(),
                alarm_editor: None,
                veil: false,
                buttons: &ButtonPhysics::default(),
                pill: None,
                selection: None,
                mini_selection: None,
                mini_slide: None,
                clocks: ClockView::default(),
                popup: None,
                scroll: ScrollView::default(),
            };
            let mut frame = vec![0u32; (w * h) as usize];
            scene.draw(
                &mut Canvas::new(&mut frame, w as usize, h as usize),
                &layout,
                &view,
                true,
                ScreenRect::new(0, 0, w as i32, h as i32),
            );
            let at = |x: f32, y: f32| frame[y as usize * w as usize + x as usize];
            let red = today_red(dark) & 0xFF_FFFF;
            let reddish = |px: u32| {
                let (r, g, b) = ((px >> 16) & 0xFF, (px >> 8) & 0xFF, px & 0xFF);
                r > 0xC0 && g < 0x70 && b < 0x70
            };
            let what = format!("{view_kind:?} dark {dark}");
            assert_eq!(
                at(layout.grid.center_x(), layout.grid.bottom() - 4.0) >> 24,
                0xFF,
                "{what}"
            );
            match view_kind {
                CalendarView::Week | CalendarView::Day => {
                    let timeline = layout.timeline.as_ref().unwrap();
                    // The event's block shows its calendar's colour down its left edge.
                    let block = timeline.block(id, DAY.at(15, 0)).unwrap();
                    let edge = at(block.x + 1.0, block.center_y());
                    assert!(
                        edge & 0xFF > 0xC0 && (edge >> 16) & 0xFF < 0x40,
                        "{what}: blue edge {edge:08X}"
                    );
                    // The "now" line crosses today's column in red.
                    let column = timeline.column(DAY).unwrap();
                    let y = timeline.y_of(10.0 * 60.0 + 30.0).round();
                    let line = at(column.center_x(), y);
                    assert!(reddish(line), "{what}: now line {line:08X} (red {red:06X})");
                    // Today's number sits in its red circle in the day's header.
                    let header = timeline.header(DAY).unwrap();
                    let reds = (header.x as usize..header.right() as usize)
                        .filter(|&x| reddish(at(x as f32, header.center_y())))
                        .count();
                    assert!(reds > 6, "{what}: today's circle");
                }
                _ => {
                    let year = layout.year.as_ref().unwrap();
                    let today = year.day(DAY).unwrap();
                    let center = at(today.center_x() + 4.0, today.center_y() + 4.0);
                    assert!(reddish(center), "{what}: today {center:08X}");
                    // A day with an event and none: a dot, and nothing under the number.
                    assert!(year.mark(DAY).is_some());
                }
            }
        }
    }
}
