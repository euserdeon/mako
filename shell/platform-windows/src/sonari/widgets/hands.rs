//! What the pointer and the keyboard come to while the Start Page is arranged: on the bar, on the
//! panel, on a widget, its sides or its badge, or on the page itself.

use std::time::Instant;

use mako_ui::geom::RectF;
use mako_ui::widgets::switch::TRAVEL;
use mako_ui::widgets::text_field::{FieldEvent, TextField, search_clear_rect, search_text_rect};
use shell_core::sonari::start::layout::Sides;
use shell_core::sonari::start::{Kind, Size, WidgetId, WidgetKind};
use shell_ui::WebIcon;

use super::editing::Typing;
use super::live::today;
use super::over::badge;
use super::panel::{COLORS, Command, Field, PanelHit, Row, Sign, Tab, next_stop};
use super::rows::{self, Value, offered};
use super::weather::Search;
use crate::app_kit::clipboard::SystemClipboard;
use crate::app_kit::input::{to_ui_key, to_ui_modifiers};
use crate::app_window::{MakoAppWindow, WinCursor, WinModifiers, vk};
use crate::sonari::menus::Action;
use crate::sonari::scene::field_style;
use crate::sonari::{Damage, SonariApp, Surface};

/// How far from a side it is held, outside and inside, and how far from a corner that is, in DIPs.
const BAND: f32 = 6.0;
const CORNER: f32 = 16.0;
/// How near the page's top or foot what is held has the page go by, and how fast at most.
const EDGE: f32 = 52.0;
const FASTEST: f32 = 1100.0;
/// How far a key takes a widget with Shift, in steps of the grid.
const LONG_STEPS: i32 = 5;

const VK_F6: u16 = 0x75;
const NWSE: u16 = 32642;
const NESW: u16 = 32643;

/// What is under the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Under {
    /// The bar, on one of its buttons or beside them.
    Bar(Option<usize>),
    Panel(PanelHit),
    /// The mark that takes a widget away.
    Badge(WidgetId),
    Sides(WidgetId, Sides),
    Widget(WidgetId),
    /// One of the dots, each a page.
    Dot(usize),
    Page,
}

/// Which sides of `rect` are held at a point, of those that go anywhere.
fn sides_at(rect: RectF, (x, y): (f32, f32), (across, down): (bool, bool), s: f32) -> Option<Sides> {
    let by = BAND * s;
    if x < rect.x - by || x > rect.right() + by || y < rect.y - by || y > rect.bottom() + by {
        return None;
    }
    let near = |at: f32, side: f32, much: f32| (at - side).abs() <= much * s;
    let on_side = near(x, rect.x, BAND) || near(x, rect.right(), BAND) || near(y, rect.y, BAND) || near(y, rect.bottom(), BAND);
    let corner = (near(x, rect.x, CORNER) || near(x, rect.right(), CORNER)) && (near(y, rect.y, CORNER) || near(y, rect.bottom(), CORNER));
    // By a corner both sides are held, a little inside it too.
    let much = if corner { CORNER } else { BAND };
    if !on_side && !(corner && near(x, rect.right(), CORNER) && near(y, rect.bottom(), CORNER)) {
        return None;
    }
    let sides = Sides {
        left: across && near(x, rect.x, much) && !near(x, rect.right(), much),
        right: across && near(x, rect.right(), much),
        top: down && near(y, rect.y, much) && !near(y, rect.bottom(), much),
        bottom: down && near(y, rect.bottom(), much),
    };
    (sides != Sides::default()).then_some(sides)
}

fn cursor_of(sides: Sides) -> WinCursor {
    match (sides.left || sides.right, sides.top || sides.bottom) {
        (true, true) if sides.left == sides.top => WinCursor::System(NWSE),
        (true, true) => WinCursor::System(NESW),
        (true, false) => WinCursor::ResizeEw,
        _ => WinCursor::ResizeNs,
    }
}

/// How fast the page goes by under something held at `y`, in pixels a second.
fn pull_at(y: f32, page: RectF, s: f32) -> f32 {
    let near = EDGE * s;
    let part = if y < page.y + near {
        -((page.y + near - y) / near)
    } else if y > page.bottom() - near {
        (y - page.bottom() + near) / near
    } else {
        0.0
    };
    let part = part.clamp(-1.0, 1.0);
    part * part.abs() * FASTEST * s
}

/// The step of `count` nearest `x` along `rail`.
fn step_at(rail: RectF, x: f32, count: usize) -> usize {
    let t = ((x - rail.x) / rail.width.max(1.0)).clamp(0.0, 1.0);
    (t * count.saturating_sub(1) as f32).round() as usize
}

impl SonariApp {
    fn under(&self, x: f32, y: f32) -> Under {
        let s = self.scale;
        let (Some(editing), Some((data, geom))) = (&self.editing, self.surfaces.start.as_ref()) else {
            return Under::Page;
        };
        if editing.bar.rect.contains(x, y) {
            return Under::Bar(editing.bar.buttons.iter().position(|b| b.rect.contains(x, y)));
        }
        if editing.panel_there()
            && let Some(hit) = editing.geom.hit(&editing.rows, x, y, s)
        {
            return Under::Panel(hit);
        }
        let page = editing.edit.page();
        let these = || geom.panels.iter().zip(&data.items).rev().filter_map(|(p, i)| Some((p.rect, page.widget(i.id)?)));
        let marked = |id: WidgetId| editing.edit.selected == [id] || editing.over_widget == Some(id);
        for (rect, widget) in these() {
            if marked(widget.id) && !widget.locked && badge(rect, s).contains(x, y) {
                return Under::Badge(widget.id);
            }
        }
        for (rect, widget) in these() {
            if marked(widget.id) && !widget.locked {
                let (least, most) = (widget.kind.kind().least(), widget.kind.kind().most());
                if let Some(sides) = sides_at(rect, (x, y), (least.0 < most.0, least.1 < most.1), s) {
                    return Under::Sides(widget.id, sides);
                }
            }
            if rect.contains(x, y) {
                return Under::Widget(widget.id);
            }
        }
        geom.dots.iter().position(|d| d.contains(x, y)).map_or(Under::Page, Under::Dot)
    }

    /// The pointer holds something of the page's or of the panel's.
    pub(in crate::sonari) fn arrange_holds(&self) -> bool {
        self.editing.as_ref().is_some_and(|e| e.edit.is_holding() || e.slider.is_some() || e.switch.pressed || e.wording || e.pressed.is_some() || e.bar.pressed.is_some())
    }

    /// The pointer moved, the page being arranged and nothing else having it.
    pub(in crate::sonari) fn arrange_hover(&mut self, x: f32, y: f32) {
        if let Some(editing) = &mut self.editing {
            editing.pointer = (x, y);
        }
        if self.arrange_holds() {
            return self.arrange_drag(x, y);
        }
        let under = self.under(x, y);
        let Some(editing) = &mut self.editing else {
            return;
        };
        let panel = if let Under::Panel(hit) = under { Some(hit) } else { None };
        let widget = match under {
            Under::Badge(id) | Under::Sides(id, _) | Under::Widget(id) => Some(id),
            _ => None,
        };
        let bar = if let Under::Bar(button) = under { button } else { None };
        editing.cursor = match under {
            Under::Sides(_, sides) => cursor_of(sides),
            Under::Panel(PanelHit::Part { row, .. }) if matches!(editing.rows.get(row), Some(Row::Search | Row::Text { .. })) => WinCursor::Text,
            _ => WinCursor::Arrow,
        };
        if (editing.hover, editing.over_widget, editing.bar.hover) != (panel, widget, bar) {
            (editing.hover, editing.over_widget, editing.bar.hover) = (panel, widget, bar);
            self.mark_widgets();
        }
    }

    /// The pointer is somewhere else.
    pub(in crate::sonari) fn arrange_leave(&mut self) {
        let Some(editing) = self.editing.as_mut().filter(|e| e.hover.is_some() || e.over_widget.is_some() || e.bar.hover.is_some()) else {
            return;
        };
        (editing.hover, editing.over_widget, editing.bar.hover, editing.cursor) = (None, None, None, WinCursor::Arrow);
        self.mark_widgets();
    }

    /// The pointer moves with what it holds.
    fn arrange_drag(&mut self, x: f32, y: f32) {
        let (page, s, now) = (self.layout.page, self.scale, Instant::now());
        let Some(editing) = &mut self.editing else {
            return;
        };
        editing.pointer = (x, y);
        if let Some(field) = editing.slider.as_ref().map(|h| h.0) {
            editing.knob.track_pointer(now, x);
            self.slide_field(field, x);
            return;
        }
        if editing.switch.pressed {
            if editing.switch.drag(x, TRAVEL * s, s) {
                self.mark_widgets();
            }
            return;
        }
        if editing.wording {
            return self.word_at(x, true);
        }
        if editing.edit.is_holding() {
            // Once a frame is enough: what is held follows on the next.
            editing.drag_due = true;
            editing.edge = if editing.edit.is_carrying() || editing.edit.choosing.is_some() { pull_at(y, page, s) } else { 0.0 };
            self.mark_widgets();
            return;
        }
        let hover = if let Under::Panel(hit) = self.under(x, y) { Some(hit) } else { None };
        if let Some(editing) = self.editing.as_mut().filter(|e| e.hover != hover) {
            editing.hover = hover;
            self.mark_widgets();
        }
    }

    /// What is held goes to where the pointer is.
    pub(super) fn carry(&mut self) {
        let s = self.scale;
        let Some((x, y)) = self.editing.as_ref().map(|e| e.pointer) else {
            return;
        };
        let at = self.on_board(x, y);
        let free = crate::app_window::current_modifiers().alt;
        let _ = self.with_edit(|edit, shown, bounds| edit.drag(at, bounds, free, today(), shown));
        let Some(editing) = &mut self.editing else {
            return;
        };
        // The panel is no place for a widget: it makes way.
        let bringing = editing.edit.is_bringing();
        let into = editing.edit.is_carrying() && editing.geom.rect.contains(x, y + 1.0 * s);
        if editing.open && !editing.away && (bringing || into) {
            editing.away = true;
            editing.aim();
        }
        editing.rows_due = true;
    }

    /// The page goes by under what is held at its top or its foot.
    pub(super) fn pull_page(&mut self, dt: f32) {
        let room = self.layout.page.height;
        let tall = self.surfaces.start.as_ref().map_or(0.0, |(_, geom)| geom.height);
        let Some(editing) = self.editing.as_mut().filter(|e| e.edge != 0.0) else {
            return;
        };
        let to = (self.start_scroll + editing.edge * dt).clamp(0.0, (tall - room).max(0.0));
        if (to - self.start_scroll).abs() < 0.01 {
            editing.edge = 0.0;
            return;
        }
        self.start_scroll = to;
        editing.drag_due = true;
        self.damage.mark(Damage::Full);
    }

    /// The pointer lets go of whatever it held. Whether it held anything.
    pub(in crate::sonari) fn arrange_release(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) -> bool {
        if !self.arrange_holds() {
            return false;
        }
        let under = self.under(x, y);
        let Some(editing) = &mut self.editing else {
            return false;
        };
        editing.edge = 0.0;
        if let Some(n) = editing.bar.pressed.take() {
            if under == Under::Bar(Some(n)) {
                self.press_bar(window, n);
            }
            self.mark_editing();
            return true;
        }
        if let Some((_, before)) = editing.slider.take() {
            editing.knob.pointer = None;
            let changed = editing.edit.changed_since(before);
            self.arranged(window, changed);
            return true;
        }
        if editing.switch.pressed {
            let field = editing.switch.control;
            let dragged = editing.switch.release();
            let pressed = editing.pressed.take();
            if let Some(field) = field
                && let Some(Row::Switch { on, .. }) = editing.row_of(field).and_then(|n| editing.rows.get(n))
            {
                let to = dragged.unwrap_or(!on);
                if to != *on && (dragged.is_some() || pressed.is_some_and(|p| under == Under::Panel(p))) {
                    self.set_field(window, field, &Value::On(to));
                }
            }
            self.mark_editing();
            return true;
        }
        if std::mem::take(&mut editing.wording) {
            editing.pressed = None;
            return true;
        }
        if editing.edit.is_holding() {
            if std::mem::take(&mut editing.drag_due) {
                self.carry();
            }
            let pressed = self.editing.as_mut().and_then(|e| e.pressed.take());
            let bringing = self.editing.as_ref().is_some_and(|e| e.edit.is_bringing());
            let changed = self.with_edit(|edit, shown, _| edit.drop_held(shown)) == Some(true);
            if let Some(editing) = &mut self.editing {
                editing.away = false;
                editing.aim();
            }
            self.arranged(window, changed);
            if !changed
                && !bringing
                && let Some(hit) = pressed
                && under == Under::Panel(hit)
            {
                self.press_part(window, hit);
            }
            // One that was only clicked shows what it can be told, where the panel is open.
            if !changed
                && matches!(under, Under::Widget(_) | Under::Sides(..))
                && self.editing.as_ref().is_some_and(|e| e.open && e.tab != Tab::Selected && !e.edit.selected.is_empty())
            {
                self.show_tab(window, Tab::Selected);
            }
            return true;
        }
        if let Some(hit) = editing.pressed.take()
            && under == Under::Panel(hit)
        {
            self.press_part(window, hit);
        }
        self.mark_editing();
        true
    }

    /// The pointer was taken from the window: what it held goes back.
    pub(in crate::sonari) fn arrange_lost(&mut self) {
        if self.editing.is_none() {
            return;
        }
        let slid = self.editing.as_mut().and_then(|e| e.slider.take());
        let _ = self.with_edit(|edit, shown, _| match slid {
            Some((_, before)) => edit.put_back(before, shown),
            None => {
                edit.cancel(shown);
            }
        });
        let Some(editing) = &mut self.editing else {
            return;
        };
        editing.knob.pointer = None;
        editing.switch.cancel();
        (editing.pressed, editing.bar.pressed, editing.wording, editing.edge, editing.away) = (None, None, false, 0.0, false);
        editing.aim();
        self.mark_editing();
    }

    pub(in crate::sonari) fn arrange_press(&mut self, window: &mut MakoAppWindow, (x, y): (f32, f32), mods: WinModifiers, double: bool) {
        self.blur_address();
        window.take_keyboard_focus();
        let under = self.under(x, y);
        let at = self.on_board(x, y);
        // What was being written is done, unless it is written on.
        let kept = match under {
            Under::Panel(PanelHit::Part { row, .. }) => self.editing.as_ref().is_some_and(|e| {
                let field = e.rows.get(row).and_then(Row::field);
                field.is_some() && field == e.typing.as_ref().map(|t| t.field) || matches!(e.rows.get(row), Some(Row::Line { command: Some(Command::AddCity(_)), .. }))
                    || matches!(e.rows.get(row), Some(Row::Buttons(b)) if b.iter().any(|b| b.command == Command::FindCity))
            }),
            _ => false,
        };
        if !kept {
            self.commit_typing(window);
        }
        window.capture_pointer();
        let Some(editing) = &mut self.editing else {
            return;
        };
        editing.pointer = (x, y);
        editing.focus = None;
        let adding = mods.ctrl || mods.shift;
        match under {
            Under::Bar(button) => {
                editing.bar.pressed = button.filter(|&n| editing.bar.buttons.get(n).is_some_and(|b| b.enabled));
            }
            Under::Panel(hit) => self.press_panel(hit, (x, y), double),
            Under::Badge(id) => {
                editing.edit.selected = vec![id];
                self.widget_command(window, Command::Remove);
            }
            Under::Sides(id, sides) if !adding => editing.edit.press_sides(id, sides, at),
            Under::Widget(id) | Under::Sides(id, _) => {
                editing.searching = false;
                if double && !adding {
                    editing.edit.selected = vec![id];
                    self.show_tab(window, Tab::Selected);
                } else {
                    editing.edit.press_widget(id, at, adding);
                }
            }
            Under::Dot(n) => self.widget_command(window, Command::GoTo(n)),
            Under::Page => {
                editing.searching = false;
                editing.edit.press_page(at, adding);
            }
        }
        self.mark_editing();
    }

    fn press_bar(&mut self, window: &mut MakoAppWindow, n: usize) {
        if let Some(command) = self.editing.as_ref().and_then(|e| e.bar.buttons.get(n)).filter(|b| b.enabled).map(|b| b.command.clone()) {
            self.widget_command(window, command);
        }
    }

    fn press_panel(&mut self, hit: PanelHit, (x, y): (f32, f32), double: bool) {
        let (s, now, reduced) = (self.scale, Instant::now(), self.reduced_motion());
        let at = self.on_board(x, y);
        let Some(editing) = &mut self.editing else {
            return;
        };
        editing.pressed = Some(hit);
        let PanelHit::Part { row, part } = hit else {
            return;
        };
        let (Some(what), Some(rect)) = (editing.rows.get(row).cloned(), editing.geom.rows.get(row).copied()) else {
            return;
        };
        if !matches!(what, Row::Search) {
            editing.searching = false;
        }
        match what {
            Row::Slider { field, .. } => {
                editing.knob.set_reduced_motion(reduced);
                editing.knob.track_pointer(now, x);
                editing.slider = Some((field, editing.edit.pages.clone()));
                editing.pressed = None;
                self.slide_field(field, x);
            }
            Row::Switch { field, on, .. } => {
                editing.switch.set_reduced_motion(reduced);
                editing.switch.press(field, on, Some(x));
            }
            Row::Cards(cards) => {
                if let Some(card) = cards.get(part).filter(|c| !c.there) {
                    editing.edit.press_card(card.kind, card.size, at);
                }
            }
            Row::Search => {
                editing.pressed = None;
                if !editing.search.is_empty() && search_clear_rect(what.parts(rect, s)[0], s).contains(x, y) {
                    editing.search.set_text("");
                    editing.scroll.jump_to(0.0);
                }
                editing.searching = true;
                editing.wording = true;
                self.word_at(x, false);
            }
            Row::Text { field, .. } => {
                editing.pressed = None;
                let new = editing.typing.as_ref().is_none_or(|t| t.field != field);
                if new {
                    self.begin_typing(field);
                }
                if let Some(editing) = &mut self.editing {
                    editing.wording = true;
                    if double && let Some(text) = editing.field() {
                        text.select_all();
                        editing.wording = false;
                    } else {
                        self.word_at(x, false);
                    }
                }
            }
            _ => {}
        }
    }

    /// Puts the caret of what is written at `x`, or chooses words up to there.
    fn word_at(&mut self, x: f32, extend: bool) {
        let style = field_style(&self.palette(), self.scale);
        let s = self.scale;
        let Some(editing) = &mut self.editing else {
            return;
        };
        let searching = editing.typing.is_none();
        let row = match &editing.typing {
            Some(typing) => editing.row_of(typing.field),
            None => editing.row_of(Field::Search),
        };
        let Some(rect) = row.and_then(|row| editing.geom.part(&editing.rows, row, 0, s)) else {
            return;
        };
        let rect = if searching { search_text_rect(rect, !editing.search.is_empty(), s) } else { RectF::new(rect.x + 6.0 * s, rect.y, rect.width - 12.0 * s, rect.height) };
        if let Some(text) = editing.field() {
            let at = text.index_at(&mut self.scene.text, rect, x, &style);
            text.move_to(at, extend);
        }
        self.mark_editing();
    }

    /// Begins to write what `field` holds.
    pub(super) fn begin_typing(&mut self, field: Field) {
        let (lang, t) = (self.lang, self.strings());
        let Some(editing) = &mut self.editing else {
            return;
        };
        editing.searching = false;
        let mut text = TextField::new(&rows::text_of(&editing.edit, field, lang, t), 2048);
        text.select_all();
        editing.typing = Some(Typing { field, text, before: editing.edit.pages.clone() });
        self.live.weather.search = Search::Nothing;
        self.mark_editing();
    }

    /// What was being written is done: it is kept as it is.
    pub(in crate::sonari) fn commit_typing(&mut self, window: &MakoAppWindow) {
        let Some(typing) = self.editing.as_mut().and_then(|e| e.typing.take()) else {
            return;
        };
        let lang = self.lang;
        if typing.field == Field::Address {
            // As in the address field: what is not an address is looked for.
            let address = Some(typing.text.text().trim()).filter(|t| !t.is_empty()).map(|t| self.settings().resolve_input(t).unwrap_or_else(|| t.to_string()));
            if let Some(editing) = &mut self.editing {
                rows::put(&mut editing.edit, Field::Address, &Value::Said(address.as_deref().unwrap_or_default()), lang, today());
            }
        }
        if typing.field == Field::City {
            self.live.weather.search = Search::Nothing;
        }
        let changed = self.editing.as_mut().is_some_and(|e| e.edit.changed_since(typing.before));
        self.arranged(window, changed);
    }

    /// What was written in the panel changed.
    fn typed_in_panel(&mut self) {
        let lang = self.lang;
        let Some(editing) = &mut self.editing else {
            return;
        };
        match &editing.typing {
            Some(typing) if matches!(typing.field, Field::Address) => {}
            Some(typing) if typing.field == Field::City => {
                // What was found was for something else.
                self.live.weather.search = Search::Nothing;
            }
            Some(typing) => {
                rows::put(&mut editing.edit, typing.field, &Value::Said(typing.text.text()), lang, today());
                if matches!(typing.field, Field::Top | Field::Foot) {
                    self.forget_source();
                }
            }
            None => editing.scroll.jump_to(0.0),
        }
        self.mark_editing();
    }

    /// The slider of `field`, held, is at `x`.
    fn slide_field(&mut self, field: Field, x: f32) {
        let (s, lang) = (self.scale, self.lang);
        let wide = (self.layout.page.width / s) as i32;
        let Some(editing) = &self.editing else {
            return;
        };
        let Some((at, steps, rail)) = editing.row_of(field).and_then(|n| match (&editing.rows[n], editing.geom.rows.get(n)) {
            (row @ Row::Slider { at, steps, .. }, Some(rect)) => Some((*at, *steps, row.rail(*rect, s))),
            _ => None,
        }) else {
            return;
        };
        let to = step_at(rail, x, steps);
        if to != at {
            self.set_step(field, to, wide, lang);
        }
        self.mark_editing();
    }

    /// Sets a slider's step, as part of a change that goes on.
    fn set_step(&mut self, field: Field, to: usize, wide: i32, lang: shell_core::i18n::Language) {
        let _ = self.with_edit(|edit, shown, _| {
            rows::put(edit, field, &Value::At(to), lang, today());
            if field == Field::Margin {
                edit.refit(wide, shown);
            }
        });
        self.mark_editing();
    }

    /// Something of the panel is pressed and let go, or chosen with a key.
    fn press_part(&mut self, window: &mut MakoAppWindow, hit: PanelHit) {
        let (row, part) = match hit {
            PanelHit::Close => return self.close_panel(window),
            PanelHit::Tab(tab) => {
                self.show_tab(window, tab);
                return self.mark_editing();
            }
            PanelHit::Body => return,
            PanelHit::Part { row, part } => (row, part),
        };
        let Some(editing) = &self.editing else {
            return;
        };
        let (Some(what), Some(rect)) = (editing.rows.get(row).cloned(), editing.geom.rows.get(row).copied()) else {
            return;
        };
        match what {
            Row::Segments { field: Field::CardSize, .. } => {
                if let Some(editing) = &mut self.editing {
                    editing.card_size = part.checked_sub(1).and_then(|n| Size::ALL.get(n)).copied();
                }
                self.mark_editing();
            }
            Row::Segments { field: Field::Size, .. } => {
                if let Some(&size) = Size::ALL.get(part) {
                    self.widget_command(window, Command::Size(size));
                }
            }
            Row::Segments { field, .. } => self.set_field(window, field, &Value::At(part)),
            Row::Colors { field, .. } => match part {
                0 => self.set_color(window, field, None),
                n if n <= COLORS.len() => self.set_color(window, field, Some(COLORS[n - 1])),
                _ => self.begin_typing(field),
            },
            Row::Switch { field, on, .. } => self.set_field(window, field, &Value::On(!on)),
            Row::Choice { field, .. } => self.choice_menu(field, rect),
            Row::Buttons(buttons) => {
                if let Some(button) = buttons.into_iter().nth(part).filter(|b| b.enabled) {
                    self.widget_command(window, button.command);
                }
            }
            Row::Signs(signs) => {
                if let Some((sign, true)) = signs.get(part) {
                    self.widget_command(window, match *sign {
                        Sign::Align(how) => Command::Align(how),
                        Sign::Distribute(across) => Command::Distribute(across),
                    });
                }
            }
            Row::Line { command, remove, .. } => {
                if let Some(command) = if part == 1 { remove } else { command } {
                    self.widget_command(window, command);
                }
            }
            Row::Cards(cards) => {
                if let Some(card) = cards.get(part).filter(|c| !c.there) {
                    self.add_card(window, card.kind, card.size);
                }
            }
            Row::Text { field, .. } => self.begin_typing(field),
            Row::Search => {
                if let Some(editing) = &mut self.editing {
                    editing.searching = true;
                }
                self.mark_editing();
            }
            Row::Slider { .. } | Row::Heading(_) | Row::Words(_) => {}
        }
    }

    fn set_color(&mut self, window: &MakoAppWindow, field: Field, rgb: Option<u32>) {
        self.set_field(window, field, &Value::Color(rgb));
        if matches!(field, Field::Top | Field::Foot) {
            self.forget_source();
        }
    }

    /// Puts one of the gallery's where there is room for it, in what is seen of the page.
    fn add_card(&mut self, window: &MakoAppWindow, kind: Kind, size: Size) {
        let from = (self.start_scroll / self.scale) as i32;
        let changed = self.with_edit(|edit, shown, bounds| {
            edit.change(shown, |edit| {
                let id = edit.next_id();
                if edit.page_mut().add(id, kind, size, from, bounds, today()) {
                    edit.selected = vec![id];
                }
            })
        }) == Some(true);
        self.arranged(window, changed);
        self.see_chosen();
    }

    /// Scrolls the page to where the widgets chosen are.
    pub(super) fn see_chosen(&mut self) {
        let (page, s) = (self.layout.page, self.scale);
        let Some(all) = self.editing.as_ref().and_then(|e| {
            let page = e.edit.page();
            e.edit.selected.iter().filter_map(|&id| Some(page.widget(id)?.place)).reduce(shell_core::sonari::start::Place::around)
        }) else {
            return;
        };
        let (top, foot) = ((all.y as f32 - 24.0) * s, (all.bottom() as f32 + 24.0) * s);
        // What the bar is over is not seen.
        let room = page.height - (super::panel::BAR + super::panel::MARGIN) * s;
        let to = if foot - top > room || top < self.start_scroll { top } else { self.start_scroll.max(foot - room) };
        let to = to.max(0.0).round();
        if to != self.start_scroll {
            self.start_scroll = to;
            self.damage.mark(Damage::Full);
        }
    }

    /// The wheel, over the panel or over a widget that has more to show. Whether it was for them.
    pub(in crate::sonari) fn widget_wheel(&mut self, x: f32, y: f32, by: f32) -> bool {
        let s = self.scale;
        if self.arranging() {
            if let Some(editing) = self.editing.as_mut().filter(|e| e.panel_there() && e.geom.rect.contains(x, y)) {
                editing.scroll.scroll_by(by);
                self.mark_widgets();
                return true;
            }
            // Under what is held the page goes by, and what is held stays under the pointer.
            if let Some(editing) = self.editing.as_mut().filter(|e| e.edit.is_holding()) {
                editing.drag_due = true;
                return false;
            }
        }
        let Some(id) = self.widget_at(x, y) else {
            return false;
        };
        let listed = self.surfaces.start.as_ref().and_then(|(_, geom)| geom.panels.iter().find(|p| p.id == id)).map_or(0.0, |p| p.over / s);
        let most = if listed > 0.5 { listed } else { self.note_over(id) };
        if most < 0.5 {
            return false;
        }
        let now = self.live.scroll.get(&id).copied().unwrap_or(0.0).min(most);
        let to = (now + by / s).clamp(0.0, most);
        // At its end the page goes on.
        if (to - now).abs() < 0.5 {
            return false;
        }
        self.live.scroll.insert(id, to);
        self.page_hover = None;
        self.mark_widgets();
        true
    }

    /// The widget under a point of the page, arranged or not.
    pub(in crate::sonari) fn widget_at(&self, x: f32, y: f32) -> Option<WidgetId> {
        let (data, geom) = self.surfaces.start.as_ref()?;
        data.items.get(geom.panel_at(x, y)?).map(|item| item.id)
    }

    /// The menu of what is under the pointer while the page is arranged.
    pub(in crate::sonari) fn arrange_menu(&mut self, x: f32, y: f32) {
        let builder = match self.under(x, y) {
            Under::Bar(_) | Under::Panel(_) => None,
            Under::Badge(id) | Under::Sides(id, _) | Under::Widget(id) => {
                if let Some(editing) = self.editing.as_mut().filter(|e| !e.edit.selected.contains(&id)) {
                    editing.edit.selected = vec![id];
                }
                if self.editing.as_ref().is_some_and(|e| e.edit.selected.len() > 1) { Some(self.many_menu()) } else { self.widget_menu(id) }
            }
            Under::Dot(_) | Under::Page => self.board_menu(),
        };
        self.mark_editing();
        if let Some(builder) = builder {
            self.pending_menu = Some(builder.pending((x, y), shell_ui::AnchorPlacement::Cursor));
        }
    }

    pub(in crate::sonari) fn arrange_cursor(&self) -> Option<WinCursor> {
        self.editing.as_ref().filter(|_| self.arranging()).map(|e| e.cursor)
    }

    pub(in crate::sonari) fn arrange_char(&mut self, ch: char) -> bool {
        if !self.arranging() || self.field_focused {
            return false;
        }
        let Some(field) = self.editing.as_mut().and_then(|e| e.field()) else {
            return false;
        };
        if field.char(ch) == FieldEvent::Edited {
            self.typed_in_panel();
        }
        true
    }

    /// The keyboard goes to a part of the panel: it is brought in sight, and written in if it is a
    /// field.
    fn focus_part(&mut self, hit: PanelHit) {
        let s = self.scale;
        let Some(editing) = &mut self.editing else {
            return;
        };
        editing.focus = Some(hit);
        editing.searching = false;
        if let PanelHit::Part { row, .. } = hit
            && let Some(rect) = editing.geom.rows.get(row)
        {
            let top = rect.y - editing.geom.list.y + editing.scroll.offset().round();
            editing.scroll.ensure_visible(top - 24.0 * s, top + rect.height + 24.0 * s, editing.geom.list.height);
            match &editing.rows[row] {
                Row::Text { field, .. } => {
                    let field = *field;
                    self.begin_typing(field);
                }
                Row::Search => {
                    editing.searching = true;
                    editing.search.select_all();
                }
                _ => {}
            }
        }
        self.mark_editing();
    }

    /// The keyboard goes on from where it is in the panel.
    fn focus_next(&mut self, window: &MakoAppWindow, back: bool) {
        self.commit_typing(window);
        let Some(editing) = &self.editing else {
            return;
        };
        let next = next_stop(&editing.rows, editing.tab, editing.focus, back);
        self.focus_part(next);
    }

    /// Ctrl+Z and Ctrl+Y on the page, not being arranged: what a menu did to it is undone. Where
    /// something is written, they are for that.
    fn step_pages(&mut self, window: &mut MakoAppWindow, key: u16, mods: WinModifiers) -> bool {
        let command = match (key, mods.ctrl, mods.shift) {
            (0x5A, true, false) => Command::Undo,
            (0x59, true, false) | (0x5A, true, true) => Command::Redo,
            _ => return false,
        };
        let written = self.writing.is_some() || (self.field_focused && !self.field.text().is_empty());
        if written || mods.alt || self.surface() != Surface::Start || !self.can_step_pages(command == Command::Undo) {
            return false;
        }
        self.widget_command(window, command);
        true
    }

    /// A key while the page is arranged. Whether it was for that.
    pub(in crate::sonari) fn arrange_key(&mut self, window: &mut MakoAppWindow, key: u16, mods: WinModifiers) -> bool {
        if !self.arranging() {
            return self.step_pages(window, key, mods);
        }
        if self.field_focused {
            return false;
        }
        let Some(editing) = &mut self.editing else {
            return false;
        };
        if key == vk::ESCAPE {
            self.step_back(window);
            return true;
        }
        if key == VK_F6 {
            if editing.focus.is_some() {
                (editing.focus, editing.searching) = (None, false);
                self.commit_typing(window);
            } else {
                if !editing.open {
                    let tab = editing.tab;
                    self.show_tab(window, tab);
                }
                self.focus_next(window, false);
            }
            self.mark_editing();
            return true;
        }
        // Written in, a field has the keys but those that leave it.
        if editing.field().is_some() {
            match key {
                vk::TAB if !mods.ctrl => {
                    if editing.focus.is_none() {
                        editing.focus = editing.typing.as_ref().and_then(|t| editing.row_of(t.field)).or_else(|| editing.row_of(Field::Search)).map(|row| PanelHit::Part { row, part: 0 });
                    }
                    self.focus_next(window, mods.shift);
                    return true;
                }
                vk::ENTER => {
                    self.enter_typed(window);
                    return true;
                }
                _ => {}
            }
            let mut clipboard = SystemClipboard;
            let event = editing.field().map(|f| f.key(to_ui_key(key), to_ui_modifiers(mods), &mut clipboard));
            return match event {
                Some(FieldEvent::Edited) => {
                    self.typed_in_panel();
                    true
                }
                Some(FieldEvent::Moved | FieldEvent::Kept) => {
                    self.mark_editing();
                    true
                }
                // Undoing goes on under it, once it is done.
                _ if mods.ctrl && matches!(key, 0x5A | 0x59) => {
                    self.commit_typing(window);
                    self.arrange_shortcut(window, key, mods)
                }
                _ => !mods.ctrl && !mods.alt,
            };
        }
        if let Some(focus) = editing.focus {
            match key {
                vk::TAB if !mods.ctrl => {
                    self.focus_next(window, mods.shift);
                    return true;
                }
                vk::ENTER | vk::SPACE => {
                    self.press_part(window, focus);
                    return true;
                }
                vk::LEFT | vk::RIGHT | vk::UP | vk::DOWN | vk::HOME | vk::END if !mods.ctrl && !mods.alt => {
                    self.turn_control(window, focus, key);
                    return true;
                }
                _ => {}
            }
        }
        self.arrange_shortcut(window, key, mods)
    }

    /// The keys of the page itself: those that move what is chosen, and the usual commands.
    fn arrange_shortcut(&mut self, window: &mut MakoAppWindow, key: u16, mods: WinModifiers) -> bool {
        let Some(editing) = &mut self.editing else {
            return false;
        };
        let nothing = editing.edit.selected.is_empty();
        let command = match (key, mods.ctrl, mods.shift) {
            (vk::DELETE | vk::BACKSPACE, false, _) => Command::Remove,
            (0x41, true, false) => Command::SelectAll,
            (0x43, true, false) => Command::Copy,
            (0x44, true, false) => Command::Duplicate,
            (0x56, true, false) => Command::Paste,
            (0x58, true, false) => Command::Cut,
            (0x59, true, false) | (0x5A, true, true) => Command::Redo,
            (0x5A, true, false) => Command::Undo,
            (vk::TAB, false, back) => {
                editing.edit.choose_next(back);
                self.see_chosen();
                self.mark_editing();
                return true;
            }
            (vk::ENTER, false, _) if !nothing => {
                self.show_tab(window, Tab::Selected);
                self.focus_next(window, false);
                return true;
            }
            (vk::LEFT | vk::RIGHT | vk::UP | vk::DOWN, false, long) if !nothing => {
                let step = editing.edit.page().grid.step();
                let step = if long { if step == 1 { 10 } else { step * LONG_STEPS } } else { step };
                let by = match key {
                    vk::LEFT => (-step, 0),
                    vk::RIGHT => (step, 0),
                    vk::UP => (0, -step),
                    _ => (0, step),
                };
                let ids = editing.edit.selected.clone();
                let changed = self.with_edit(|edit, shown, bounds| {
                    edit.change(shown, |edit| {
                        let page = edit.page_mut();
                        if mods.alt { page.stretch(&ids, by, bounds) } else { page.nudge(&ids, by, bounds) }
                    })
                }) == Some(true);
                self.arranged(window, changed);
                self.see_chosen();
                return true;
            }
            (vk::PAGE_DOWN | vk::PAGE_UP, false, false) => {
                let (count, at) = (editing.edit.pages.pages.len(), editing.edit.pages.current);
                let to = if key == vk::PAGE_DOWN { at + 1 } else { at.wrapping_sub(1) };
                if to < count {
                    self.widget_command(window, Command::GoTo(to));
                }
                return true;
            }
            _ => return false,
        };
        self.widget_command(window, command);
        true
    }

    /// Enter in a field: what is written is kept, or looked for.
    fn enter_typed(&mut self, window: &mut MakoAppWindow) {
        let lang = self.lang;
        let Some(editing) = &mut self.editing else {
            return;
        };
        let Some(typing) = &editing.typing else {
            // In the gallery's search, the first that was found has the keyboard.
            let row = editing.rows.iter().position(|r| matches!(r, Row::Cards(_)));
            if let Some(row) = row {
                self.focus_part(PanelHit::Part { row, part: 0 });
            }
            return;
        };
        if typing.field != Field::City {
            return self.commit_typing(window);
        }
        let text = typing.text.text().to_string();
        let command = match editing.edit.chosen().map(|w| &w.kind) {
            Some(WidgetKind::World { cities }) => (!offered(cities, &text, lang).is_empty()).then_some(Command::AddCity(0)),
            Some(WidgetKind::Weather { .. }) => match &self.live.weather.search {
                Search::Found(found) if !found.is_empty() => Some(Command::AddCity(0)),
                Search::Busy => None,
                _ => Some(Command::FindCity),
            },
            _ => None,
        };
        if let Some(command) = command {
            self.widget_command(window, command);
        }
    }

    /// An arrow on a control that has the keyboard.
    fn turn_control(&mut self, window: &mut MakoAppWindow, focus: PanelHit, key: u16) {
        let on = matches!(key, vk::RIGHT | vk::DOWN);
        let (wide, lang) = ((self.layout.page.width / self.scale) as i32, self.lang);
        let Some(editing) = &self.editing else {
            return;
        };
        let turned = |at: usize, count: usize| match key {
            vk::HOME => 0,
            vk::END => count.saturating_sub(1),
            _ if on => (at + 1).min(count.saturating_sub(1)),
            _ => at.saturating_sub(1),
        };
        let (row, part) = match focus {
            PanelHit::Tab(tab) => {
                let at = Tab::ALL.iter().position(|&t| t == tab).unwrap_or(0);
                let to = Tab::ALL[turned(at, Tab::ALL.len())];
                self.show_tab(window, to);
                return self.focus_part(PanelHit::Tab(to));
            }
            PanelHit::Part { row, part } => (row, part),
            _ => return,
        };
        match editing.rows.get(row) {
            Some(Row::Slider { field, at, steps, .. }) => {
                let (field, to) = (*field, turned(*at, *steps));
                if to != *at {
                    let before = editing.edit.pages.clone();
                    self.set_step(field, to, wide, lang);
                    let changed = self.editing.as_mut().is_some_and(|e| e.edit.changed_since(before));
                    self.arranged(window, changed);
                }
            }
            Some(Row::Segments { names, .. }) => {
                let hit = PanelHit::Part { row, part: turned(part, names.len()) };
                self.press_part(window, hit);
                if let Some(editing) = &mut self.editing {
                    editing.focus = Some(hit);
                }
            }
            Some(Row::Colors { .. }) => {
                // The last begins to be written only when it is pressed.
                let hit = PanelHit::Part { row, part: turned(part, COLORS.len() + 2) };
                if hit != (PanelHit::Part { row, part: COLORS.len() + 1 }) {
                    self.press_part(window, hit);
                }
                if let Some(editing) = &mut self.editing {
                    editing.focus = Some(hit);
                }
            }
            Some(_) => {
                let next = next_stop(&editing.rows, editing.tab, Some(focus), !on);
                self.focus_part(next);
            }
            None => {}
        }
        self.mark_editing();
    }

    /// Escape: out of the last thing gone into.
    fn step_back(&mut self, window: &MakoAppWindow) {
        if self.with_edit(|edit, shown, _| edit.cancel(shown)) == Some(true) {
            window.release_pointer();
            if let Some(editing) = &mut self.editing {
                (editing.away, editing.pressed, editing.edge, editing.drag_due) = (false, None, 0.0, false);
                editing.aim();
            }
            return self.mark_editing();
        }
        let Some(editing) = &mut self.editing else {
            return;
        };
        if let Some(typing) = editing.typing.take() {
            // As it was before it was written.
            let background = matches!(typing.field, Field::Top | Field::Foot);
            let _ = self.with_edit(|edit, shown, _| edit.put_back(typing.before, shown));
            self.live.weather.search = Search::Nothing;
            if background {
                self.forget_source();
            }
        } else if editing.searching && !editing.search.is_empty() {
            editing.search.set_text("");
            editing.scroll.jump_to(0.0);
        } else if editing.searching || editing.focus.is_some() {
            (editing.searching, editing.focus) = (false, None);
        } else if !editing.edit.selected.is_empty() {
            editing.edit.selected.clear();
        } else if editing.open {
            return self.close_panel(window);
        } else {
            return self.done_arranging(window);
        }
        self.mark_editing();
    }

    /// The menu of several widgets chosen.
    fn many_menu(&self) -> crate::sonari::menus::Builder {
        use shell_core::sonari::start::layout::Align;
        let t = self.strings();
        let icon = shell_ui::GlassMenuIcon::None;
        let does = Action::Widgets;
        let mut b = crate::sonari::menus::Builder::default();
        b.item(t.arrange_copy, WebIcon::Copy, None, does(Command::Copy));
        b.item(t.arrange_duplicate, WebIcon::Duplicate, None, does(Command::Duplicate));
        b.separator();
        b.submenu(t.arrange_heading, WebIcon::Lines, |b| {
            for (how, name) in [
                (Align::Left, t.align_left),
                (Align::Middle, t.align_middle),
                (Align::Right, t.align_right),
                (Align::Top, t.align_top),
                (Align::Center, t.align_center),
                (Align::Bottom, t.align_bottom),
            ] {
                b.item(name, icon, None, does(Command::Align(how)));
            }
            b.separator();
            b.item(t.align_across, icon, None, does(Command::Distribute(true)));
            b.item(t.align_down, icon, None, does(Command::Distribute(false)));
        });
        b.item(t.arrange_same_size, WebIcon::Overview, None, does(Command::SameSize));
        let locked = self.editing.as_ref().is_some_and(|e| {
            let page = e.edit.page();
            e.edit.selected.iter().filter_map(|&id| page.widget(id)).all(|w| w.locked)
        });
        b.item(if locked { t.arrange_unlock } else { t.arrange_lock }, if locked { WebIcon::Unlock } else { WebIcon::Lock }, None, does(Command::Lock(!locked)));
        b.separator();
        b.item(t.arrange_remove, WebIcon::Trash, None, does(Command::Remove));
        b
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECT: RectF = RectF { x: 100.0, y: 100.0, width: 200.0, height: 120.0 };

    fn at(x: f32, y: f32) -> Option<Sides> {
        sides_at(RECT, (x, y), (true, true), 1.0)
    }

    #[test]
    fn a_slider_snaps_to_its_nearest_step() {
        let r = RectF::new(46.0, 11.0, 144.0, 4.0);
        assert_eq!(step_at(r, r.x - 50.0, 9), 0);
        assert_eq!(step_at(r, r.right() + 50.0, 9), 8);
        assert_eq!(step_at(r, r.x + r.width * 0.5, 9), 4);
    }

    #[test]
    fn a_side_is_held_by_its_edge_and_a_corner_holds_two() {
        let none = Sides::default();
        assert_eq!(at(97.0, 160.0), Some(Sides { left: true, ..none }));
        assert_eq!(at(303.0, 160.0), Some(Sides { right: true, ..none }));
        assert_eq!(at(200.0, 104.0), Some(Sides { top: true, ..none }));
        assert_eq!(at(302.0, 210.0), Some(Sides { right: true, bottom: true, ..none }));
        assert_eq!(at(290.0, 212.0), Some(Sides { right: true, bottom: true, ..none }), "by the mark of its corner");
        assert_eq!(at(110.0, 98.0), Some(Sides { left: true, top: true, ..none }));
        assert_eq!((at(200.0, 160.0), at(112.0, 112.0), at(80.0, 160.0)), (None, None, None));
        // One that is always as wide has its top and its foot only.
        assert_eq!(sides_at(RECT, (97.0, 160.0), (false, true), 1.0), None);
        assert_eq!(sides_at(RECT, (302.0, 218.0), (false, true), 1.0), Some(Sides { bottom: true, ..none }));
    }

    #[test]
    fn a_corner_s_pointer_goes_the_way_it_is_pulled() {
        let sides = |left, right, top, bottom| Sides { left, right, top, bottom };
        assert_eq!(cursor_of(sides(true, false, true, false)), WinCursor::System(NWSE));
        assert_eq!(cursor_of(sides(false, true, false, true)), WinCursor::System(NWSE));
        assert_eq!(cursor_of(sides(false, true, true, false)), WinCursor::System(NESW));
        assert_eq!(cursor_of(sides(false, true, false, false)), WinCursor::ResizeEw);
        assert_eq!(cursor_of(sides(false, false, false, true)), WinCursor::ResizeNs);
    }

    #[test]
    fn the_page_goes_by_faster_the_nearer_the_edge() {
        let page = RectF::new(0.0, 80.0, 1000.0, 700.0);
        assert_eq!(pull_at(400.0, page, 1.0), 0.0);
        assert!(pull_at(90.0, page, 1.0) < pull_at(120.0, page, 1.0) && pull_at(120.0, page, 1.0) < 0.0);
        assert_eq!(pull_at(2000.0, page, 1.0), FASTEST);
    }
}
