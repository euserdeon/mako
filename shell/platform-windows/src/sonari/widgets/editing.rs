//! The Start Page being arranged in Sonari's window: the bar over it, the panel beside it, and what
//! their controls, the keys and the menus do to the page. How a page is arranged is [`edit`]'s;
//! what the pointer and the keys come to is [`hands`]'s.
//!
//! [`edit`]: super::edit
//! [`hands`]: super::hands

use std::time::Instant;

use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::motion::{DampedSpring, MotionPreference, SmoothScroller, SpringSpec};
use mako_ui::text::FontFace;
use mako_ui::tokens::Typography;
use mako_ui::widgets::slider::KnobPhysics;
use mako_ui::widgets::switch::SwitchPhysics;
use mako_ui::widgets::text_field::TextField;
use shell_core::sonari::favorites::Bookmark;
use shell_core::sonari::start::change::sized;
use shell_core::sonari::start::layout::Bounds;
use shell_core::sonari::start::{
    Group, Kind, Material, PageBackground, Place, Size, StartBoard, StartPages, WidgetId, WidgetKind, WidgetLook, export_page, import_page,
};
use shell_ui::WebIcon;

use super::edit::Edit;
use super::live::{place_of, today};
use super::over::{Over, Previews};
use super::panel::{BarButton, BarView, Command, Field, MARGIN, PanelGeom, PanelHit, PanelView, RADIUS, Row, Tab, WIDTH, bar_rects, panel_geometry, panel_rect};
use super::rows::{self, EVERY, Told, Value, backgrounds, every_name, offered, page_name};
use super::weather::Search;
use super::{Laid, StartData, own_height, start_geometry};
use crate::app_window::{MakoAppWindow, WinCursor};
use crate::sonari::extensions_ui::Pick;
use crate::sonari::menus::{Action, Builder};
use crate::sonari::prefs::{self, Key};
use crate::sonari::start_backdrop::Piece;
use crate::sonari::{Damage, SonariApp, Surface};

/// Of the bar and the panel as they come and go, and of the panel's height.
const COME: SpringSpec = SpringSpec { stiffness: 380.0, zeta: 0.92, pos_eps: 0.001, vel_eps: 0.02 };
const TALL: SpringSpec = SpringSpec { stiffness: 520.0, zeta: 1.0, pos_eps: 0.4, vel_eps: 6.0 };
/// The room left under the page's last widget while it is arranged, in DIPs.
pub(super) const ROOM: f32 = 180.0;
/// How long the names of a page can be, and what is written in the panel.
const LONGEST: usize = 200;

/// Something being written in the panel. What it changes goes on until it is done: one step.
pub(super) struct Typing {
    pub field: Field,
    pub text: TextField,
    pub before: StartPages,
}

/// The Start Page being arranged in the window.
pub(in crate::sonari) struct Editing {
    pub edit: Edit,
    /// It is over, or was only one command of a menu's: what moves gets to its place, and that is
    /// all.
    pub over: bool,
    /// The panel is open, on the page's left or its right, and out of the way of what is carried.
    pub(super) open: bool,
    pub(super) left: bool,
    pub(super) away: bool,
    pub(super) tab: Tab,
    /// How much of the bar and of the panel is on the page.
    pub(super) bar_in: DampedSpring,
    pub(super) panel_in: DampedSpring,
    pub(super) tall: DampedSpring,
    pub(super) rows: Vec<Row>,
    /// What the rows say may have changed.
    pub(super) rows_due: bool,
    pub(super) geom: PanelGeom,
    pub(super) bar: BarView,
    pub(super) scroll: SmoothScroller,
    pub(super) hover: Option<PanelHit>,
    pub(super) pressed: Option<PanelHit>,
    pub(super) focus: Option<PanelHit>,
    /// The widget under the pointer.
    pub(super) over_widget: Option<WidgetId>,
    pub(super) group: Option<Group>,
    pub(super) card_size: Option<Size>,
    /// What is looked for in the gallery, and whether it is being written.
    pub(super) search: TextField,
    pub(super) searching: bool,
    pub(super) typing: Option<Typing>,
    /// The pointer chooses words in a field.
    pub(super) wording: bool,
    /// The slider held, and the pages before it was.
    pub(super) slider: Option<(Field, StartPages)>,
    pub(super) knob: KnobPhysics<Field>,
    pub(super) switch: SwitchPhysics<Field>,
    /// Where the pointer is, and that what it holds has yet to follow it there.
    pub(super) pointer: (f32, f32),
    pub(super) drag_due: bool,
    /// How fast the page goes by under what is held at its edge, in pixels a second.
    pub(super) edge: f32,
    pub(super) cursor: WinCursor,
    pub(in crate::sonari) previews: Previews,
    /// What is over the page as last drawn.
    pub(in crate::sonari) shown: Vec<Over>,
    /// How wide the page was when all was brought inside it, and the pages before and after that.
    width: i32,
    fitted: Option<(StartPages, StartPages)>,
}

impl Editing {
    fn new(edit: Edit, over: bool, width: i32) -> Self {
        Self {
            edit,
            over,
            open: false,
            left: false,
            away: false,
            tab: Tab::default(),
            bar_in: DampedSpring::new(0.0, COME),
            panel_in: DampedSpring::new(0.0, COME),
            tall: DampedSpring::new(0.0, TALL),
            rows: Vec::new(),
            rows_due: true,
            geom: PanelGeom::default(),
            bar: BarView::default(),
            scroll: SmoothScroller::new(),
            hover: None,
            pressed: None,
            focus: None,
            over_widget: None,
            group: None,
            card_size: None,
            search: TextField::new("", LONGEST),
            searching: false,
            typing: None,
            wording: false,
            slider: None,
            knob: KnobPhysics::default(),
            switch: SwitchPhysics::default(),
            pointer: (0.0, 0.0),
            drag_due: false,
            edge: 0.0,
            cursor: WinCursor::Arrow,
            previews: Previews::default(),
            shown: Vec::new(),
            width,
            fitted: None,
        }
    }

    /// Has `change` done to the pages as they are and as they were, wherever they are kept.
    fn each(&mut self, change: impl FnMut(&mut StartPages)) {
        let Self { edit, typing, slider, fitted, .. } = self;
        let written = typing.iter_mut().map(|t| &mut t.before).chain(slider.iter_mut().map(|s| &mut s.1));
        edit.each(written.chain(fitted.iter_mut().flat_map(|(before, after)| [before, after])), change);
    }

    /// Something of it moves, or is still to be drawn.
    pub(in crate::sonari) fn moving(&self) -> bool {
        self.over || self.sliding() || self.edit.moving() || self.scroll.is_animating() || self.knob.is_moving() || self.switch.is_moving() || self.drag_due || self.edge != 0.0 || self.previews.due
    }

    fn sliding(&self) -> bool {
        self.bar_in.is_moving() || self.panel_in.is_moving() || self.tall.is_moving()
    }

    /// Where the bar and the panel are to be.
    pub(super) fn aim(&mut self) {
        let on = |yes: bool| if yes { 1.0 } else { 0.0 };
        self.bar_in.set_target(on(!self.over));
        self.panel_in.set_target(on(!self.over && self.open && !self.away));
    }

    /// Whether the panel is on the page, some of it at least.
    pub(super) fn panel_there(&self) -> bool {
        self.panel_in.value > 0.002
    }

    /// The glass of the bar and of the panel.
    pub(super) fn pieces(&self, s: f32) -> Vec<Piece> {
        // Words are read on them whatever is behind.
        let look = WidgetLook { material: Some(Material::Tinted), ..WidgetLook::default() };
        let mut pieces = Vec::new();
        if self.bar_in.value > 0.002 {
            pieces.push(Piece { rect: self.bar.rect, radius: (self.bar.rect.height * 0.5).round(), look, over: true });
        }
        if self.panel_there() {
            pieces.push(Piece { rect: self.geom.rect, radius: (RADIUS * s).round(), look, over: true });
        }
        pieces
    }

    /// The panel as it is to be drawn.
    pub(super) fn panel_view(&self) -> PanelView {
        PanelView {
            geom: self.geom.clone(),
            rows: self.rows.clone(),
            tab: self.tab,
            scroll: self.scroll.offset(),
            hover: self.hover,
            pressed: self.pressed,
            focus: self.focus,
            search: self.search.clone(),
            searching: self.searching,
            typing: self.typing.as_ref().map(|t| (t.field, t.text.clone())),
            knob: self.knob.motion(),
            switch: self.switch.motion(),
            previews: self.previews.made,
        }
    }

    /// The field that is written in.
    pub(super) fn field(&mut self) -> Option<&mut TextField> {
        match &mut self.typing {
            Some(typing) => Some(&mut typing.text),
            None => self.searching.then_some(&mut self.search),
        }
    }

    /// The row that sets `field`: its last, where a field to write in is under its colours.
    pub(super) fn row_of(&self, field: Field) -> Option<usize> {
        self.rows.iter().rposition(|row| row.field() == Some(field))
    }
}

/// The folders of `these` and of the folders in them, each with how deep it is.
pub(in crate::sonari) fn folders<'a>(these: &'a [Bookmark], deep: usize, found: &mut Vec<(&'a Bookmark, usize)>) {
    for one in these {
        if let Some(items) = &one.items {
            found.push((one, deep));
            folders(items, deep + 1, found);
        }
    }
}

impl SonariApp {
    /// The Start Page is being arranged, the bar over it.
    pub(in crate::sonari) fn arranging(&self) -> bool {
        self.editing.as_ref().is_some_and(|e| !e.over) && self.surface() == Surface::Start
    }

    /// The Start Page's pages, as they are being arranged when they are.
    pub(in crate::sonari) fn start_pages(&self) -> &StartPages {
        self.editing.as_ref().map_or(&self.prefs.settings.start_pages, |e| &e.edit.pages)
    }

    /// How wide the page is, in DIPs.
    pub(super) fn wide(&self) -> i32 {
        (self.layout.page.width / self.scale) as i32
    }

    /// How far the page in front goes, at this width.
    pub(super) fn bounds(&self) -> Bounds {
        let margin = self.board().map_or(StartBoard::default().margin, |b| b.margin);
        Bounds::of(self.wide(), i32::from(margin))
    }

    /// A point of the window in DIPs from the page's middle and its top.
    pub(super) fn on_board(&self, x: f32, y: f32) -> (f32, f32) {
        let (page, s) = (self.layout.page, self.scale);
        let middle = (page.x + page.width * 0.5).round();
        ((x - middle) / s, (y - page.y + self.start_scroll) / s)
    }

    /// The page as Sonari lays it out by itself, written as one of the user's.
    fn own_pages(&self) -> StartPages {
        let data = self.start_data_of(None);
        let (page, s) = (self.layout.page, self.scale);
        let geom = start_geometry(page, s, &data, 0.0);
        let widgets = data
            .items
            .iter()
            .zip(&geom.panels)
            .map(|(item, panel)| {
                let place = sized(item.kind, place_of(panel.rect, page, s));
                let mut widget = shell_core::sonari::start::Widget::new(item.id, WidgetKind::new(item.kind, today()), place);
                widget.grows = item.kind.grows();
                widget
            })
            .collect();
        StartPages { pages: vec![StartBoard { widgets, ..StartBoard::default() }], current: 0 }
    }

    /// Begins to arrange the page, with the bar and the panel or, `over`, for one command only.
    fn begin_arranging(&mut self, window: &MakoAppWindow, over: bool) -> bool {
        // A private window leaves nothing behind.
        if self.private || self.surface() != Surface::Start {
            return false;
        }
        if let Some(editing) = &mut self.editing {
            editing.over &= over;
            return true;
        }
        self.end_writing(window);
        // A world clock may be put on it.
        crate::calendar::read_zones_ahead();
        let (page, s) = (self.layout.page, self.scale);
        let own = self.own_pages();
        let data = self.start_data();
        let geom = start_geometry(page, s, &data, 0.0);
        let places: Vec<(WidgetId, Place)> = data.items.iter().zip(&geom.panels).map(|(i, p)| (i.id, place_of(p.rect, page, s))).collect();
        let users = self.board().is_some();
        let mut edit = Edit::new(self.settings().start_pages.clone(), own).with_steps(std::mem::take(&mut self.page_steps));
        if users {
            edit.take_places(&places);
        }
        self.page_hover = None;
        self.editing = Some(Editing::new(edit, over, (page.width / s) as i32));
        self.damage.mark(Damage::Full);
        true
    }

    /// Arranges the page, with the panel showing `tab`.
    pub(in crate::sonari) fn arrange(&mut self, window: &mut MakoAppWindow, tab: Option<Tab>) {
        if !self.begin_arranging(window, false) {
            return;
        }
        self.close_favorites_menu();
        self.blur_address();
        window.take_keyboard_focus();
        if let Some(tab) = tab {
            self.show_tab(window, tab);
        }
        self.mark_editing();
    }

    /// Opens the panel at `tab`, on the side that leaves what is chosen in sight.
    pub(super) fn show_tab(&mut self, window: &MakoAppWindow, tab: Tab) {
        self.commit_typing(window);
        let (page, s) = (self.layout.page, self.scale);
        let chosen = self.editing.as_ref().and_then(|e| e.edit.chosen()).map(|w| w.place);
        let Some(editing) = &mut self.editing else {
            return;
        };
        if !editing.open && !editing.panel_there() {
            let half = page.width / s * 0.5;
            let under = |p: Place| (p.right() as f32 > half - WIDTH - MARGIN * 2.0) && (p.x as f32 > -half + WIDTH + MARGIN * 2.0);
            editing.left = chosen.is_some_and(under);
        }
        if editing.tab != tab || !editing.open {
            editing.scroll.jump_to(0.0);
            editing.focus = None;
        }
        (editing.tab, editing.open, editing.rows_due) = (tab, true, true);
        editing.aim();
    }

    /// The page is as it is wanted.
    pub(in crate::sonari) fn done_arranging(&mut self, window: &MakoAppWindow) {
        self.commit_typing(window);
        let _ = self.with_edit(|edit, shown, _| edit.cancel(shown));
        if let Some(editing) = &mut self.editing {
            editing.over = true;
            (editing.open, editing.away, editing.edge) = (false, false, 0.0);
            (editing.hover, editing.focus, editing.pressed, editing.over_widget) = (None, None, None, None);
            editing.edit.selected.clear();
            editing.aim();
        }
        // The buttons at the page's edge are there again.
        self.damage.mark(Damage::Full);
        self.mark_editing();
    }

    /// Something of what is arranged, or of the panel, is to be drawn again.
    pub(in crate::sonari) fn mark_editing(&mut self) {
        if let Some(editing) = &mut self.editing {
            editing.rows_due = true;
        }
        self.mark_widgets();
    }

    /// Has `act` arrange the page, told what is shown of it and how far it goes.
    pub(super) fn with_edit<R>(&mut self, act: impl FnOnce(&mut Edit, &StartData, Bounds) -> R) -> Option<R> {
        let bounds = self.bounds();
        let shown = self.surfaces.start.take();
        let nothing = StartData::default();
        let did = self.editing.as_mut().map(|e| act(&mut e.edit, shown.as_ref().map_or(&nothing, |s| &s.0), bounds));
        self.surfaces.start = shown;
        did
    }

    /// The pages were arranged: they are kept, when that changed them, and shown.
    pub(super) fn arranged(&mut self, window: &MakoAppWindow, changed: bool) {
        self.regrow();
        if let Some(editing) = self.editing.as_ref().filter(|_| changed) {
            self.prefs.settings.start_pages = editing.edit.written();
            self.pages_dirty = true;
            self.persist(window);
        }
        self.mark_editing();
    }

    /// Widgets that are as tall as what they list are made so.
    fn regrow(&mut self) {
        let Some(editing) = self.editing.as_ref().filter(|e| !e.edit.is_holding()) else {
            return;
        };
        let growing: Vec<(WidgetId, i32)> = editing.edit.page().widgets.iter().filter(|w| w.grows).map(|w| (w.id, w.place.w)).collect();
        if growing.is_empty() {
            return;
        }
        let (data, s) = (self.start_data(), self.scale);
        let tall: Vec<(WidgetId, i32)> = growing
            .into_iter()
            .filter_map(|(id, wide)| {
                let item = data.items.iter().find(|i| i.id == id)?;
                let own = own_height(item, &data, wide, s);
                Some((id, sized(item.kind, Place::new(0, 0, wide, own)).h))
            })
            .collect();
        let _ = self.with_edit(|edit, shown, bounds| edit.grow(&tall, bounds, shown));
    }

    /// The page is as wide as it was, or all is brought inside it; from what was there before the
    /// last time that was done, so that a sidebar that comes and goes leaves all as it was.
    fn refit(&mut self, shown: &StartData) {
        let wide = self.wide();
        if self.transitions.moving() {
            return;
        }
        let Some(editing) = self.editing.as_mut().filter(|e| e.width != wide && !e.edit.is_holding()) else {
            return;
        };
        editing.width = wide;
        let before = match editing.fitted.take() {
            Some((before, after)) if after == editing.edit.pages => before,
            _ => editing.edit.pages.clone(),
        };
        editing.edit.pages.clone_from(&before);
        editing.edit.refit(wide, shown);
        editing.fitted = Some((before, editing.edit.pages.clone()));
    }

    /// Has `data` show the page as it is being arranged, and lays out what is over it.
    pub(in crate::sonari) fn rearrange(&mut self, data: &mut StartData) {
        self.refit(data);
        let Some(editing) = &self.editing else {
            return;
        };
        let page = editing.edit.page();
        data.items = page.widgets.iter().map(|w| self.item_of(w, page.look)).collect();
        data.laid = Laid::Exactly;
        let pages = &editing.edit.pages;
        data.pages = (pages.pages.len() > 1).then_some((pages.current, pages.pages.len()));
        editing.edit.arrange(data);
        self.lay_over(data);
    }

    /// Lays the bar and the panel out, with what they say now.
    pub(in crate::sonari) fn lay_over(&mut self, data: &StartData) {
        let background = self.background_now();
        let (page, s, t, lang) = (self.layout.page, self.scale, self.strings(), self.lang);
        let folder = match self.editing.as_ref().and_then(|e| e.edit.chosen()).map(|w| &w.kind) {
            Some(WidgetKind::Folder { folder }) => self.library.favorite(*folder).map_or_else(|| t.widget_choose_folder.to_string(), Bookmark::label),
            _ => String::new(),
        };
        let Some(editing) = &mut self.editing else {
            return;
        };
        if std::mem::take(&mut editing.rows_due) && !editing.over {
            let told = Told {
                t,
                lang,
                today: today(),
                edit: &editing.edit,
                background,
                folder,
                weather: &self.live.weather.search,
                typing: editing.typing.as_ref().map(|t| (t.field, t.text.text())),
                search: editing.search.text(),
                group: editing.group,
                card_size: editing.card_size,
                own: prefs::own_names(&self.prefs.settings, t),
            };
            let (scene, wide, size) = (&mut self.scene, (WIDTH - 34.0) * s, (Typography::FOOTNOTE * s).round());
            let rows = told.rows(editing.tab, &mut |text| scene.wrapped(text, wide, size, FontFace::Regular));
            editing.rows = rows;
        }
        // The panel, coming from the side it is on.
        let whole = panel_rect(page, &editing.rows, editing.left, s);
        if editing.panel_there() {
            editing.tall.set_target(whole.height);
        } else {
            editing.tall.snap(whole.height);
        }
        let out = ((1.0 - editing.panel_in.value) * (WIDTH + MARGIN * 2.0) * s).round();
        let rect = RectF { x: whole.x + if editing.left { -out } else { out }, height: editing.tall.value.round().min(page.height - MARGIN * s), ..whole };
        let geom = panel_geometry(rect, &editing.rows, 0.0, s);
        editing.scroll.set_bounds(geom.height, geom.list.height);
        editing.geom = panel_geometry(rect, &editing.rows, editing.scroll.offset().round(), s);
        // The bar, from over the page; in the middle of what the panel leaves when it is in its way.
        let size = (Typography::BODY * s).round();
        let mut buttons = self.bar_buttons(size);
        let Some(editing) = &mut self.editing else {
            return;
        };
        let widths: Vec<f32> = buttons.iter().map(|b| b.1).collect();
        let glyphs: Vec<bool> = buttons.iter().map(|b| b.0.glyph.is_some()).collect();
        let (mut bar, mut rects) = bar_rects(page, &widths, &glyphs, s);
        let by = 8.0 * s;
        if editing.open && !editing.over && bar.right() + by > whole.x && bar.x - by < whole.right() {
            let taken = whole.width + MARGIN * s;
            let rest = RectF { x: page.x + if editing.left { taken } else { 0.0 }, width: page.width - taken, ..page };
            (bar, rects) = bar_rects(rest, &widths, &glyphs, s);
        }
        let down = ((1.0 - editing.bar_in.value) * (page.bottom() - bar.y + 12.0 * s)).round();
        for ((button, _), rect) in buttons.iter_mut().zip(rects) {
            button.rect = RectF { y: rect.y + down, ..rect };
        }
        editing.bar.rect = RectF { y: bar.y + down, ..bar };
        editing.bar.buttons = buttons.into_iter().map(|b| b.0).collect();
        self.preview_cards(data);
    }

    /// The bar's buttons, each with how wide its words are.
    fn bar_buttons(&mut self, size: f32) -> Vec<(BarButton, f32)> {
        let t = self.strings();
        let Some(editing) = &self.editing else {
            return Vec::new();
        };
        let open = |tab: Tab| editing.open && editing.tab == tab;
        let button = |glyph: Option<char>, label: &'static str, command: Command, enabled: bool, on: bool| BarButton { rect: RectF::default(), glyph, label, command, enabled, on };
        let these = [
            button(Some(cup::PLUS), t.arrange_widgets, Command::Show(Tab::Widgets), true, open(Tab::Widgets)),
            button(Some(cup::SLIDER_HORIZONTAL_3), t.arrange_page, Command::Show(Tab::Page), true, open(Tab::Page)),
            button(Some(cup::ARROW_UTURN_LEFT), "", Command::Undo, editing.edit.can_undo(), false),
            button(Some(cup::ARROW_UTURN_RIGHT), "", Command::Redo, editing.edit.can_redo(), false),
            button(None, t.arrange_done, Command::Done, true, true),
        ];
        let text = &mut self.scene.text;
        these.into_iter().map(|b| if b.label.is_empty() { (b, 0.0) } else { let wide = text.measure_width(b.label, FontFace::Semibold, size); (b, wide) }).collect()
    }

    /// One frame of what moves while the page is arranged.
    pub(in crate::sonari) fn step_editing(&mut self, dt: f32, now: Instant) {
        if !self.editing.as_ref().is_some_and(Editing::moving) {
            return;
        }
        let reduced = self.reduced_motion();
        let (motion, scale) = (MotionPreference::from_reduced(reduced), self.scale);
        self.pull_page(dt);
        if self.editing.as_mut().is_some_and(|e| std::mem::take(&mut e.drag_due)) {
            self.carry();
        }
        let Some(editing) = &mut self.editing else {
            return;
        };
        editing.edit.step(dt, motion);
        for spring in [&mut editing.bar_in, &mut editing.panel_in, &mut editing.tall] {
            spring.step_with_motion(dt, motion);
        }
        editing.scroll.set_reduced_motion(reduced);
        editing.scroll.step(dt);
        editing.knob.step(now, editing.slider.as_ref().map(|s| s.0), scale);
        let on = editing.switch.control.and_then(|field| {
            editing.rows.iter().find_map(|row| match row {
                Row::Switch { field: f, on, .. } if *f == field => Some(*on),
                _ => None,
            })
        });
        editing.switch.step(now, on);
        if editing.over && !editing.sliding() && !editing.edit.moving() {
            self.stop_arranging();
            return;
        }
        self.mark_widgets();
    }

    /// The page is no longer arranged, all being in its place.
    pub(in crate::sonari) fn stop_arranging(&mut self) {
        if let Some(editing) = self.editing.take() {
            self.page_steps = editing.edit.into_steps();
            self.start_due = true;
            self.damage.mark(Damage::Full);
        }
    }

    /// Changes the pages by `change`, as one step.
    fn change_pages(&mut self, window: &MakoAppWindow, change: impl FnOnce(&mut Edit, Bounds)) {
        let (at, count) = (self.start_pages().current, self.start_pages().pages.len());
        let changed = self.with_edit(|edit, shown, bounds| edit.change(shown, |edit| change(edit, bounds))) == Some(true);
        self.arranged(window, changed);
        self.turned(at, count);
    }

    /// Another page may be in front than the `at`th of `count`: it is shown from its top.
    fn turned(&mut self, at: usize, count: usize) {
        let pages = self.start_pages();
        if (pages.current, pages.pages.len()) != (at, count) {
            self.start_scroll = 0.0;
            self.damage.mark(Damage::Full);
        }
    }

    /// Sets what a control of the panel sets, as one step.
    pub(super) fn set_field(&mut self, window: &MakoAppWindow, field: Field, value: &Value<'_>) {
        let (lang, wide) = (self.lang, self.wide());
        self.change_pages(window, |edit, _| {
            rows::put(edit, field, value, lang, today());
            if field == Field::Margin {
                edit.bring_inside(wide);
            }
        });
    }

    /// Something is chosen, on the page or in the panel, or written, or done to what is chosen.
    pub(in crate::sonari) fn widget_command(&mut self, window: &mut MakoAppWindow, command: Command) {
        match command {
            Command::Show(tab) if !self.arranging() => return self.arrange(window, Some(tab)),
            Command::Show(tab) => {
                let same = self.editing.as_ref().is_some_and(|e| e.open && e.tab == tab);
                if same { self.close_panel(window) } else { self.show_tab(window, tab) }
                return self.mark_editing();
            }
            Command::Edit(id) => {
                self.arrange(window, None);
                if let Some(editing) = &mut self.editing {
                    editing.edit.selected = vec![id];
                }
                self.show_tab(window, Tab::Selected);
                return self.mark_editing();
            }
            Command::With(id, inner) => {
                if self.begin_arranging(window, !self.arranging())
                    && let Some(editing) = &mut self.editing
                {
                    if !editing.edit.selected.contains(&id) {
                        editing.edit.selected = vec![id];
                    }
                    self.widget_command(window, *inner);
                }
                return;
            }
            _ => {}
        }
        // One command of a menu's, the page not being arranged.
        if !self.begin_arranging(window, !self.arranging()) {
            return;
        }
        if !matches!(command, Command::AddCity(_) | Command::FindCity) {
            self.commit_typing(window);
        }
        let (lang, wide) = (self.lang, self.wide());
        let (at, count) = (self.start_pages().current, self.start_pages().pages.len());
        let ids = self.editing.as_ref().map(|e| e.edit.selected.clone()).unwrap_or_default();
        match command {
            Command::Show(_) | Command::Edit(_) | Command::With(..) => {}
            Command::Done => self.done_arranging(window),
            Command::Undo | Command::Redo => {
                let back = command == Command::Undo;
                let changed = self.with_edit(|edit, shown, _| if back { edit.undo(shown) } else { edit.redo(shown) }) == Some(true);
                self.arranged(window, changed);
                self.turned(at, count);
                // It may be from when the page was wider.
                if let Some(editing) = &mut self.editing {
                    editing.width = 0;
                }
            }
            Command::Copy | Command::Cut => {
                let copies = self.editing.as_ref().map(|e| e.edit.page().copies(&ids)).unwrap_or_default();
                if !copies.is_empty() {
                    self.copied_widgets = copies;
                }
                if command == Command::Cut {
                    self.change_pages(window, |edit, _| edit.page_mut().remove(&ids));
                }
                self.mark_editing();
            }
            Command::Paste => {
                let these = self.copied_widgets.clone();
                let changed = self.with_edit(|edit, shown, bounds| edit.put_copies(&these, bounds, shown)) == Some(true);
                self.arranged(window, changed);
                self.see_chosen();
            }
            Command::Duplicate => {
                let changed = self.with_edit(|edit, shown, bounds| edit.duplicate(bounds, shown)) == Some(true);
                self.arranged(window, changed);
                self.see_chosen();
            }
            Command::Remove => self.change_pages(window, |edit, _| edit.page_mut().remove(&ids)),
            Command::SelectAll => {
                if let Some(editing) = &mut self.editing {
                    editing.edit.selected = editing.edit.page().widgets.iter().map(|w| w.id).collect();
                }
                self.mark_editing();
            }
            Command::Size(size) => self.change_pages(window, |edit, bounds| edit.page_mut().resize(&ids, size, bounds)),
            Command::SameSize => self.change_pages(window, |edit, bounds| edit.same_size(bounds)),
            Command::Align(how) => {
                let changed = self.with_edit(|edit, shown, bounds| edit.align(how, bounds, shown)) == Some(true);
                self.arranged(window, changed);
            }
            Command::Distribute(across) => self.change_pages(window, |edit, bounds| edit.page_mut().distribute(&ids, across, bounds)),
            Command::Tidy => self.change_pages(window, |edit, bounds| edit.page_mut().tidy(bounds)),
            Command::Lock(on) => self.set_field(window, Field::Locked, &Value::On(on)),
            Command::Title(on) => self.set_field(window, Field::Title, &Value::On(on)),
            Command::PlainLook => self.change_pages(window, |edit, _| {
                edit.page_mut().widgets.iter_mut().filter(|w| ids.contains(&w.id)).for_each(|w| w.look = WidgetLook::default());
            }),
            Command::MoveToPage(n) => self.change_pages(window, |edit, _| edit.send_to(n, wide)),
            Command::Pick(field, n) => self.picked_choice(window, field, n),
            Command::Folder(id) => self.change_pages(window, |edit, _| {
                for widget in edit.page_mut().widgets.iter_mut().filter(|w| ids.contains(&w.id)) {
                    if let WidgetKind::Folder { folder } = &mut widget.kind {
                        *folder = id;
                    }
                }
            }),
            Command::AddCity(n) => self.add_city(window, n),
            Command::RemoveCity(n) => self.change_pages(window, |edit, _| {
                for widget in edit.page_mut().widgets.iter_mut().filter(|w| ids.contains(&w.id)) {
                    match &mut widget.kind {
                        WidgetKind::World { cities } if n < cities.len() => {
                            cities.remove(n);
                        }
                        // From then on nothing is asked for it.
                        WidgetKind::Weather { city, latitude, longitude, .. } => (*city, *latitude, *longitude) = (String::new(), 0, 0),
                        _ => {}
                    }
                }
            }),
            Command::FindCity => {
                if let Some(text) = self.editing.as_ref().and_then(|e| e.typing.as_ref()).filter(|t| t.field == Field::City).map(|t| t.text.text().to_string()) {
                    self.live.weather.look_for(&text, lang);
                }
                self.mark_editing();
            }
            Command::ChoosePhoto => self.pick_for(ids.first().copied(), Pick::Photo),
            Command::ChoosePictures => self.pick_for(ids.first().copied(), Pick::Pictures),
            Command::GoTo(n) => {
                let _ = self.with_edit(|edit, shown, _| edit.turn_to(n, shown));
                self.arranged(window, n != at);
                self.turned(at, count);
            }
            Command::NewPage => self.change_pages(window, |edit, _| edit.insert_page(StartBoard::default())),
            Command::DuplicatePage => self.change_pages(window, |edit, _| {
                let copy = StartBoard { name: String::new(), ..edit.page().clone() };
                edit.insert_page(copy);
            }),
            Command::RemovePage => self.change_pages(window, |edit, _| {
                if edit.pages.pages.len() > 1 {
                    let current = edit.pages.current;
                    edit.pages.pages.remove(current);
                    edit.pages.current = current.min(edit.pages.pages.len() - 1);
                }
            }),
            Command::MovePage(up) => self.change_pages(window, |edit, _| {
                let from = edit.pages.current;
                let to = if up { from.saturating_sub(1) } else { (from + 1).min(edit.pages.pages.len() - 1) };
                edit.pages.pages.swap(from, to);
                edit.pages.current = to;
            }),
            Command::Template(template) => {
                self.change_pages(window, |edit, _| {
                    let made = template.page(edit.next_id(), today());
                    let page = edit.page_mut();
                    (page.widgets, page.grid, page.margin) = (made.widgets, made.grid, made.margin);
                    edit.bring_inside(wide);
                });
                self.start_scroll = 0.0;
            }
            Command::Reset => {
                let changed = self.with_edit(|edit, shown, _| edit.reset(shown)) == Some(true);
                self.arranged(window, changed);
                self.turned(at, count);
            }
            Command::Export => self.pending_pick = Some(Pick::SavePage),
            Command::Import => self.pending_pick = Some(Pick::OpenPage),
        }
    }

    pub(super) fn close_panel(&mut self, window: &MakoAppWindow) {
        self.commit_typing(window);
        if let Some(editing) = &mut self.editing {
            (editing.open, editing.focus, editing.searching) = (false, None, false);
            editing.aim();
        }
        self.mark_editing();
    }

    /// One of a menu's choices, of the control that sets `field`.
    fn picked_choice(&mut self, window: &mut MakoAppWindow, field: Field, n: usize) {
        match field {
            Field::Group => {
                if let Some(editing) = &mut self.editing {
                    editing.group = rows::groups().get(n).copied().flatten();
                    editing.scroll.jump_to(0.0);
                }
                self.mark_editing();
            }
            Field::WindowButtons => self.pick_pref(window, Key::WindowButtons, n),
            Field::Downloads => self.pick_pref(window, Key::DownloadPlace, n),
            Field::Background if n == 3 => self.pending_pick = Some(Pick::PagePicture),
            Field::Background => {
                let dark = self.dark();
                let background = match n {
                    0 => None,
                    1 => Some(PageBackground::Wallpaper),
                    2 => Some(PageBackground::Space),
                    4 => Some(PageBackground::Plain),
                    _ if dark => Some(PageBackground::Colors { top: 0x2B3A67, bottom: 0x101223 }),
                    _ => Some(PageBackground::Colors { top: 0x9CC9FF, bottom: 0xF3D9FF }),
                };
                self.set_page_background(window, background);
            }
            _ => self.set_field(window, field, &Value::At(n)),
        }
    }

    fn set_page_background(&mut self, window: &mut MakoAppWindow, background: Option<PageBackground>) {
        self.change_pages(window, |edit, _| edit.page_mut().background = background);
        self.forget_source();
        self.mark_widgets();
    }

    /// The city offered `n`th for what was written goes to the world clock or the weather chosen.
    fn add_city(&mut self, window: &MakoAppWindow, n: usize) {
        let lang = self.lang;
        let Some(editing) = &mut self.editing else {
            return;
        };
        let text = editing.typing.as_ref().filter(|t| t.field == Field::City).map(|t| t.text.text().to_string()).unwrap_or_default();
        let found = match &self.live.weather.search {
            Search::Found(found) => found.get(n).cloned(),
            _ => None,
        };
        if let Some(typing) = &mut editing.typing {
            typing.text.set_text("");
        }
        self.change_pages(window, |edit, _| {
            let Some(id) = edit.chosen().map(|w| w.id) else {
                return;
            };
            match edit.page_mut().widget_mut(id).map(|w| &mut w.kind) {
                Some(WidgetKind::World { cities }) => {
                    if let Some(city) = offered(cities, &text, lang).get(n) {
                        cities.push(city.name_en.to_string());
                    }
                }
                Some(WidgetKind::Weather { city, latitude, longitude, .. }) => {
                    if let Some(found) = found {
                        *city = found.name;
                        (*latitude, *longitude) = found.place;
                    }
                }
                _ => {}
            }
        });
        self.live.weather.search = Search::Nothing;
        self.commit_typing(window);
    }

    /// Asks for a file or a folder for widget `id`.
    pub(super) fn pick_for(&mut self, id: Option<WidgetId>, pick: Pick) {
        self.picking = id;
        self.pending_pick = Some(pick);
    }

    /// Changes what widget `id` is, whether the page is being arranged or not.
    pub(super) fn set_widget(&mut self, window: &MakoAppWindow, id: WidgetId, change: impl FnOnce(&mut WidgetKind)) {
        if self.editing.is_some() {
            self.change_pages(window, |edit, _| {
                if let Some(widget) = edit.page_mut().widget_mut(id) {
                    change(&mut widget.kind);
                }
            });
        } else {
            self.change_widget(window, id, change);
        }
    }

    /// A file or a folder asked for the Start Page was chosen.
    pub(in crate::sonari) fn start_picked(&mut self, window: &mut MakoAppWindow, pick: Pick, path: String) {
        match pick {
            Pick::Photo | Pick::Pictures => {
                self.live.forget_folders();
                if let Some(id) = self.picking.take() {
                    self.set_widget(window, id, |kind| match kind {
                        WidgetKind::Photo { path: own } | WidgetKind::Slides { folder: own, .. } => *own = path,
                        _ => {}
                    });
                }
            }
            Pick::PagePicture if self.begin_arranging(window, !self.arranging()) => {
                self.set_page_background(window, Some(PageBackground::Picture { path }));
            }
            Pick::SavePage => {
                let page = self.board().and_then(|b| export_page(b, false));
                if page.is_some_and(|page| std::fs::write(&path, page).is_ok()) {
                    self.notice = Some((self.strings().page_exported, Instant::now()));
                    self.mark_chrome();
                }
            }
            Pick::OpenPage => {
                let next = self.start_pages().next_id();
                let read = std::fs::metadata(&path).ok().filter(|m| m.len() < 1 << 20).and_then(|_| std::fs::read_to_string(&path).ok());
                let wide = self.wide();
                match read.and_then(|text| import_page(&text, next)) {
                    Some(page) if self.begin_arranging(window, !self.arranging()) => self.change_pages(window, |edit, _| {
                        edit.insert_page(page);
                        edit.bring_inside(wide);
                    }),
                    Some(_) => {}
                    None => {
                        self.notice = Some((self.strings().page_import_wrong, Instant::now()));
                        self.mark_chrome();
                    }
                }
            }
            _ => {}
        }
    }

    /// The menu of a control that has one, under it.
    pub(super) fn choice_menu(&mut self, field: Field, under: RectF) {
        let t = self.strings();
        let icon = shell_ui::GlassMenuIcon::None;
        let Some(editing) = &self.editing else {
            return;
        };
        let mut b = Builder::default();
        let mut choice = |label: &str, command: Command, on: bool| {
            b.item_with(label, icon, None, Action::Widgets(command), on, true);
        };
        match field {
            Field::Background => {
                let at = rows::background_at(editing.edit.page());
                for (n, label) in backgrounds(t).into_iter().enumerate() {
                    choice(label, Command::Pick(field, n), n == at);
                }
            }
            Field::WindowButtons | Field::Downloads => {
                let set = &self.prefs.settings;
                let (names, at) = if field == Field::Downloads { prefs::download_places(set, t) } else { prefs::window_buttons(set, t) };
                for (n, name) in names.iter().enumerate() {
                    choice(name, Command::Pick(field, n), n == at);
                }
            }
            Field::Every => {
                let now = editing.edit.chosen().and_then(|w| if let WidgetKind::Slides { every, .. } = w.kind { Some(every) } else { None });
                for (n, secs) in EVERY.into_iter().enumerate() {
                    choice(&every_name(t, secs), Command::Pick(field, n), Some(secs) == now);
                }
            }
            Field::Folder => {
                let now = editing.edit.chosen().and_then(|w| if let WidgetKind::Folder { folder } = w.kind { Some(folder) } else { None });
                let mut found = Vec::new();
                folders(&self.library.favorites, 0, &mut found);
                for (folder, deep) in &found {
                    let label = format!("{}{}", "\u{2003}".repeat(*deep), folder.label());
                    choice(&label, Command::Folder(folder.id), Some(folder.id) == now);
                }
                if found.is_empty() {
                    b.item_with(t.widget_nothing_yet, icon, None, Action::Widgets(Command::Folder(0)), false, false);
                }
            }
            _ => return,
        }
        self.menu_below(under, b);
    }

    /// Changes something of the pages wherever they are: those kept, those being arranged, and as
    /// they were before what can be undone.
    pub(in crate::sonari) fn each_pages(&mut self, mut change: impl FnMut(&mut StartPages)) {
        change(&mut self.prefs.settings.start_pages);
        match &mut self.editing {
            Some(editing) => editing.each(change),
            None => self.page_steps.each(change),
        }
    }

    /// Whether something done to the pages can be undone (or done again), arranging them or not.
    pub(super) fn can_step_pages(&self, back: bool) -> bool {
        let steps = |undo: bool, redo: bool| if back { undo } else { redo };
        !self.private
            && match &self.editing {
                Some(editing) => steps(editing.edit.can_undo(), editing.edit.can_redo()),
                None => steps(self.page_steps.can_undo(), self.page_steps.can_redo()),
            }
    }

    /// The pages were changed elsewhere: they are shown as they are now.
    pub(in crate::sonari) fn pages_came(&mut self) {
        let _ = self.with_edit(|edit, shown, _| edit.came(shown));
        self.mark_editing();
        self.damage.mark(Damage::Full);
    }

    /// A page of the menus: what can be done with widget `id`.
    pub(in crate::sonari) fn widget_menu(&self, id: WidgetId) -> Option<Builder> {
        if self.private {
            return None;
        }
        let t = self.strings();
        let pages = self.start_pages();
        let kind = self.widget_kind(id)?;
        let users = self.board().and_then(|b| b.widget(id));
        let (locked, title) = (users.is_some_and(|w| w.locked), users.is_none_or(|w| w.title));
        let now = self.shown_size(id);
        let with = |command: Command| Action::Widgets(Command::With(id, Box::new(command)));
        let icon = shell_ui::GlassMenuIcon::None;
        let mut b = Builder::default();
        b.item(t.arrange_edit, WebIcon::Sliders, None, Action::Widgets(Command::Edit(id)));
        match kind {
            Kind::Photo => {
                b.item(t.option_choose_photo, icon, None, with(Command::ChoosePhoto));
            }
            Kind::Slides => {
                b.item(t.option_choose_pictures, icon, None, with(Command::ChoosePictures));
            }
            _ => {}
        }
        b.separator();
        for (size, name) in Size::ALL.into_iter().zip([t.widget_size_small, t.widget_size_medium, t.widget_size_large, t.widget_size_extra]) {
            b.item_with(name, icon, None, with(Command::Size(size)), now == Some(size), !locked);
        }
        b.separator();
        if kind.has_title() {
            b.item_with(t.look_title, icon, None, with(Command::Title(!title)), title, true);
        }
        b.item(if locked { t.arrange_unlock } else { t.arrange_lock }, if locked { WebIcon::Unlock } else { WebIcon::Lock }, None, with(Command::Lock(!locked)));
        if !kind.only_once() {
            b.item(t.arrange_duplicate, WebIcon::Duplicate, None, with(Command::Duplicate));
        }
        if pages.pages.len() > 1 {
            b.submenu(t.arrange_move_to, WebIcon::Open, |b| {
                for (n, page) in pages.pages.iter().enumerate() {
                    b.item_with(&page_name(t, page, n), icon, None, with(Command::MoveToPage(n)), n == pages.current, n != pages.current && page.takes(kind));
                }
            });
        }
        b.separator();
        b.item_with(t.arrange_remove, WebIcon::Trash, None, with(Command::Remove), false, !locked);
        Some(b)
    }

    /// The menu of the page itself, where no widget is.
    pub(in crate::sonari) fn board_menu(&self) -> Option<Builder> {
        if self.private {
            return None;
        }
        let t = self.strings();
        let does = |command: Command| Action::Widgets(command);
        let icon = shell_ui::GlassMenuIcon::None;
        let pages = self.start_pages();
        let mut b = Builder::default();
        b.item(t.arrange_add, WebIcon::NewTab, None, does(Command::Show(Tab::Widgets)));
        b.item(t.arrange_page_edit, WebIcon::Sliders, None, does(Command::Show(Tab::Page)));
        b.item_with(t.arrange_paste, WebIcon::Paste, None, does(Command::Paste), false, !self.copied_widgets.is_empty());
        b.item_with(t.arrange_undo, WebIcon::Undo, Some("Ctrl+Z"), does(Command::Undo), false, self.can_step_pages(true));
        b.separator();
        let at = pages.page().map_or(0, rows::background_at);
        b.submenu(t.page_background, WebIcon::Picture, |b| {
            for (n, label) in backgrounds(t).into_iter().enumerate() {
                b.item_with(label, icon, None, does(Command::Pick(Field::Background, n)), n == at, true);
            }
        });
        b.submenu(t.page_templates, WebIcon::Overview, |b| {
            for template in shell_core::sonari::start::templates::Template::ALL {
                b.item(rows::template_name(t, template), icon, None, does(Command::Template(template)));
            }
        });
        b.item(t.arrange_tidy, WebIcon::Grid, None, does(Command::Tidy));
        b.separator();
        let set = &self.prefs.settings;
        for (field, label, sign, (names, at)) in [
            (Field::WindowButtons, t.caption_buttons, WebIcon::Overview, prefs::window_buttons(set, t)),
            (Field::Downloads, t.page_downloads, WebIcon::Down, prefs::download_places(set, t)),
        ] {
            b.submenu(label, sign, |b| {
                for (n, name) in names.iter().enumerate() {
                    b.item_with(name, icon, None, does(Command::Pick(field, n)), n == at, true);
                }
            });
        }
        b.separator();
        for (n, page) in pages.pages.iter().enumerate().filter(|_| pages.pages.len() > 1) {
            b.item_with(&page_name(t, page, n), icon, None, does(Command::GoTo(n)), n == pages.current, true);
        }
        b.item(t.page_new, WebIcon::Add, None, does(Command::NewPage));
        Some(b)
    }

    /// What widget `id` of the page shown is, whoever laid it out.
    pub(super) fn widget_kind(&self, id: WidgetId) -> Option<Kind> {
        self.surfaces.start.as_ref()?.0.items.iter().find(|i| i.id == id).map(|i| i.kind)
    }

    fn shown_size(&self, id: WidgetId) -> Option<Size> {
        let (data, geom) = self.surfaces.start.as_ref()?;
        let (item, panel) = data.items.iter().zip(&geom.panels).find(|(i, _)| i.id == id)?;
        let place = place_of(panel.rect, self.layout.page, self.scale);
        item.kind.size_of((place.w, place.h))
    }
}
