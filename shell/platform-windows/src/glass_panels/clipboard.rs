//! What was copied, as Win+V shows it: a small card of glass by the text cursor with a search and
//! every copy that is kept, and beside each the app it came from. The one chosen is pasted where
//! one was typing (`crate::clipboard::paste`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, Ordering};

use shell_core::{Clip, ClipKind};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_DELETE;

use super::emoji::blur::Blur;
use super::emoji::moves::step_px;
use super::place::{Arrow, place, pointer_box};
use super::pour::{CLOSING, gone, pads, shrink};
use super::query_field::{FIELD_HEIGHT, FieldPlaces, place_in_query};
use super::*;
use crate::app_kit::input::system_prefers_reduced_motion;
use crate::clipboard::{ClipAim, Clips, panel_on_screen, unix_now};

mod list;
mod moves;
mod pictures;
mod scene;

use list::{Clock, Key, List, Row, TEXT_X, TITLE};
use moves::{Aims, Ghost, Moves};
use pictures::{Found, Pictures, Sizes, Want};

const WIDTH: f32 = 340.0;
const RADIUS: f32 = 21.0;
/// The card is as high as what it opens with, between these.
const HEIGHTS: [f32; 2] = [190.0, 440.0];
const FIELD: [f32; 4] = [10.0, 11.0, 285.5, FIELD_HEIGHT];
const MORE: [f32; 4] = [303.5, 11.0, 26.5, 26.5];
/// Where the list starts, and what is left under its end.
const LIST_TOP: f32 = 44.0;
const LIST_REST: f32 = 9.0;
/// From the card's edge to a row's shade.
const INSET: f32 = 8.0;
const ICON: f32 = 26.0;
/// The most an image's picture takes, and how round it is.
const THUMB: [f32; 2] = [84.0, 52.0];
const THUMB_ROUND: f32 = 5.0;
/// The buttons over a row: how large, and from one to the next.
const TOOL: f32 = 24.0;
const TOOL_STEP: f32 = 27.0;
/// One line of the wheel.
const WHEEL_LINE: f32 = 34.0;
/// "5 min ago" is said anew this often.
const CLOCK_MS: u32 = 30_000;

const MENU_PASTE: u32 = 1;
const MENU_PLAIN: u32 = 2;
const MENU_COPY: u32 = 3;
const MENU_PIN: u32 = 4;
const MENU_LINK: u32 = 5;
const MENU_REVEAL: u32 = 6;
const MENU_DELETE: u32 = 7;
const MENU_CLEAR: u32 = 8;
const MENU_SETTINGS: u32 = 9;

/// What was asked for as the panel closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ClipAsk {
    /// Without its format when `plain`.
    Paste { id: u64, plain: bool },
    Copy(u64),
    OpenLink(String),
    /// The first of these files that is still there.
    Reveal(Vec<PathBuf>),
    Settings,
}

/// What a click is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    Field,
    Clear,
    More,
    Row(u64),
    Pin(u64),
    Delete(u64),
    Thumb,
}

impl Spot {
    /// The copy whose row it is on.
    const fn clip(self) -> Option<u64> {
        match self {
            Self::Row(id) | Self::Pin(id) | Self::Delete(id) => Some(id),
            _ => None,
        }
    }
}

struct ClipboardPanel<'a> {
    lang: Language,
    scale: f32,
    height: f32,
    /// Where the card goes and its arrow is, when it is known where one types.
    origin: Option<((i32, i32), Arrow)>,
    clips: Clips,
    /// Which change of the copies the list is of (`Clips::changes`).
    seen: u64,
    list: List,
    clock: Clock,
    query: TextField,
    /// Where each place between the query's characters is, from its start.
    query_xs: Vec<f32>,
    /// The chosen copy.
    active: Option<u64>,
    /// The button beside the field has the keyboard.
    on_more: bool,
    scroll: Spring,
    pointer: Option<(f32, f32)>,
    pointed: Option<Spot>,
    pressed: Option<Spot>,
    /// Where the scroll and the pointer were when it took hold of the thumb.
    held: (f32, f32),
    /// The copy the menu is about; the button's own menu is about none.
    menu_of: Option<u64>,
    pictures: Pictures,
    /// The window to wake when something comes; 0 before there is one.
    wake: Arc<AtomicIsize>,
    asked: Option<ClipAsk>,
    ask: &'a dyn Fn(ClipAsk),
    /// How long the card has been going, and how large it was then.
    going: Option<f32>,
    was: f32,
    moves: Moves,
    blur: Blur,
}

/// What a picture's sizes are at a scale.
fn sizes(scale: f32) -> Sizes {
    let px = |points: f32| (points * scale).round() as u32;
    Sizes {
        icon: px(ICON),
        image: (px(THUMB[0]), px(THUMB[1])),
        round: THUMB_ROUND * scale,
    }
}

impl<'a> ClipboardPanel<'a> {
    /// `most` is how high the card may be, in points; `origin` says where it goes once its size
    /// is known.
    fn new(
        (lang, scale, clock): (Language, f32, Clock),
        most: f32,
        clips: Clips,
        origin: impl FnOnce((i32, i32)) -> Option<((i32, i32), Arrow)>,
        ask: &'a dyn Fn(ClipAsk),
    ) -> Self {
        let wake: Arc<AtomicIsize> = Arc::default();
        let mut list = List::new(lang, scale);
        let seen = clips.changes();
        list.set_clips(clips.list());
        list.arrange("", clock);
        let height = (list.end / scale + LIST_REST).clamp(HEIGHTS[0], HEIGHTS[1].min(most)).round();
        let mut panel = Self {
            lang,
            scale,
            height,
            origin: None,
            pictures: Pictures::of(clips.clone(), sizes(scale), Arc::clone(&wake)),
            clips,
            seen,
            list,
            clock,
            query: TextField::new("", 60),
            query_xs: vec![0.0],
            active: None,
            on_more: false,
            scroll: Spring::at(0.0),
            pointer: None,
            pointed: None,
            pressed: None,
            held: (0.0, 0.0),
            menu_of: None,
            wake,
            asked: None,
            ask,
            going: None,
            was: 1.0,
            moves: Moves::new(stands_still()),
            blur: Blur::default(),
        };
        let (w, h) = panel.card();
        panel.origin = origin((w as i32, h as i32));
        panel.active = panel.first_choice();
        panel.show_active();
        panel.scroll = Spring::at(panel.scroll.target);
        panel
    }

    fn px(&self, points: f32) -> f32 {
        points * self.scale
    }

    fn rect(&self, [x, y, w, h]: [f32; 4]) -> UiRect {
        UiRect::new(self.px(x), self.px(y), self.px(w), self.px(h))
    }

    fn card(&self) -> (f32, f32) {
        (self.px(WIDTH).round(), self.px(self.height).round())
    }

    // The list.

    /// What Enter pastes with nothing done before: what was copied last.
    fn first_choice(&self) -> Option<u64> {
        if !self.query.is_empty() {
            return self.list.ids().next();
        }
        let loose = self.list.clips.iter().rev().filter(|clip| !clip.pinned);
        let loose = loose.max_by_key(|clip| clip.at);
        loose.map(|clip| clip.id).or_else(|| self.list.ids().next())
    }

    /// The query is another one.
    fn look_again(&mut self) {
        self.list.arrange(self.query.text(), self.clock);
        self.moves.forget_shift();
        self.on_more = false;
        self.active = self.first_choice();
        self.scroll = Spring::at(0.0);
        self.show_active();
        self.scroll = Spring::at(self.scroll.target);
    }

    /// Takes the list as it is kept now; whether it is another one.
    fn list_again(&mut self) -> bool {
        let seen = self.clips.changes();
        if std::mem::replace(&mut self.seen, seen) == seen {
            return false;
        }
        let clips = self.clips.list();
        if clips == self.list.clips {
            return false;
        }
        let from: Vec<(Key, f32)> =
            self.list.rows.iter().map(|row| (row.key, self.moves.place(row).0)).collect();
        let before: Vec<u64> = self.list.ids().collect();
        let old = std::mem::take(&mut self.list.clips);
        let old_rows = std::mem::take(&mut self.list.rows);
        // Those on their way out keep their names until they are gone.
        self.list.set_clips(clips);
        self.list.arrange(self.query.text(), self.clock);
        let here: Vec<u64> = self.list.ids().collect();
        let ghosts = old_rows.iter().filter_map(|row| {
            let clip = &old[row.clip?];
            let y = from.iter().find(|(key, _)| *key == row.key)?.1;
            (!here.contains(&clip.id)).then(|| Ghost { clip: clip.clone(), y, h: row.h })
        });
        self.moves.shift(from.clone(), ghosts.collect());
        // The chosen one is gone: the one after it, or before it when it was the last.
        if self.active.is_none_or(|id| !here.contains(&id)) {
            let at = self.active.and_then(|id| before.iter().position(|&one| one == id));
            let next = at.and_then(|at| {
                let (up, down) = before.split_at(at);
                let mut near = down.iter().chain(up.iter().rev());
                near.find(|id| here.contains(id)).copied()
            });
            self.active = next.or_else(|| self.first_choice());
        }
        self.scroll_to(self.scroll.target);
        true
    }

    fn scroll_end(&self) -> f32 {
        (self.list.end + self.px(LIST_REST) - self.card().1).max(0.0)
    }

    fn scroll_to(&mut self, to: f32) {
        self.scroll.target = to.clamp(0.0, self.scroll_end()).round();
        if self.moves.calm {
            self.scroll = Spring::at(self.scroll.target);
        }
    }

    fn slid(&self) -> f32 {
        self.scroll.value.round()
    }

    /// Brings the chosen row in, with the title over it when it is the first of its part.
    fn show_active(&mut self) {
        let Some(row) = self.active.and_then(|id| self.list.row(id)).copied() else {
            return;
        };
        let at = self.list.rows.iter().position(|one| one.key == row.key).unwrap_or(0);
        let is_first = at > 0 && matches!(self.list.rows[at - 1].key, Key::Title(_));
        let top = row.y - self.px(LIST_TOP) - if is_first { self.px(TITLE) } else { self.px(6.0) };
        let end = row.y + row.h + self.px(LIST_REST) - self.card().1;
        self.scroll_to(self.scroll.target.min(top).max(end));
    }

    fn choose(&mut self, id: Option<u64>) {
        if id.is_some() {
            self.active = id;
            self.show_active();
        }
    }

    /// The chosen one `by` rows further down, no further than the ends.
    fn go_by(&mut self, by: isize) {
        let ids: Vec<u64> = self.list.ids().collect();
        let at = self.active.and_then(|id| ids.iter().position(|&one| one == id));
        let last = ids.len().saturating_sub(1);
        let to = at.map_or(0, |at| at.saturating_add_signed(by).min(last));
        self.choose(ids.get(to).copied());
    }

    /// About a card further down or up.
    fn page(&mut self, down: bool) {
        let Some(row) = self.active.and_then(|id| self.list.row(id)).copied() else {
            return self.go_by(0);
        };
        let far = self.card().1 - self.px(LIST_TOP + LIST_REST);
        let to = row.y + if down { far } else { -far };
        let rows = self.list.rows.iter().filter(|row| row.clip.is_some());
        let near = rows.min_by(|a, b| (a.y - to).abs().total_cmp(&(b.y - to).abs()));
        if let Some(Key::Clip(id)) = near.map(|row| row.key) {
            self.choose(Some(id));
        }
    }

    /// None of a copy's files is there any more, as far as is known.
    fn is_gone(&mut self, clip: &Clip) -> bool {
        clip.kind == ClipKind::Files
            && matches!(self.pictures.get(&picture_of_clip(clip)), Some(Found::Gone))
    }

    // Where things are.

    /// Where a row is on the card now.
    fn on_card(&self, row: &Row) -> UiRect {
        let (y, _) = self.moves.place(row);
        UiRect::new(0.0, y - self.slid(), self.px(WIDTH), row.h)
    }

    /// The shade of a row at `r`.
    fn shade(&self, r: UiRect) -> UiRect {
        UiRect::new(r.x + self.px(INSET), r.y, r.w - self.px(2.0 * INSET), r.h)
    }

    /// The buttons over a row at `r` whose text ends at `end`: pin and delete.
    fn tools(&self, r: UiRect, end: f32) -> [UiRect; 2] {
        let side = self.px(TOOL);
        [1.0, 0.0].map(|n| {
            let x = end + self.px(4.0) - side - n * self.px(TOOL_STEP);
            UiRect::new(x, r.cy() - side * 0.5, side, side)
        })
    }

    /// Where the text of a copy ends: before its picture, when it has one.
    fn text_end(&mut self, clip: &Clip) -> f32 {
        let end = self.px(TEXT_X[1]);
        if clip.kind != ClipKind::Image {
            return end;
        }
        match self.pictures.get(&Want::Image(clip.id)) {
            Some(Found::Here(picture)) => end - picture.w as f32 - self.px(10.0),
            _ => end,
        }
    }

    fn field_places(&self) -> FieldPlaces {
        FieldPlaces::of(self.rect(FIELD), self.scale, self.query.is_empty())
    }

    /// Where the list shows, for its scroll bar.
    fn view(&self) -> UiRect {
        let top = self.px(LIST_TOP);
        UiRect::new(0.0, top, self.px(WIDTH), self.card().1 - top - self.px(LIST_REST))
    }

    fn thumb(&self) -> Option<UiRect> {
        let view = self.view();
        let view = mako_ui::RectF::new(view.x, view.y, view.w, view.h);
        let (at, end) = (self.scroll.value, self.scroll_end());
        let thumb = mako_ui::widgets::scrollbar::overlay_scrollbar_thumb;
        thumb(view, at, end, false, self.scale).map(|r| UiRect::new(r.x, r.y, r.width, r.height))
    }

    fn spot(&mut self, x: f32, y: f32) -> Option<Spot> {
        if self.rect(MORE).contains(x, y) {
            return Some(Spot::More);
        }
        let places = self.field_places();
        if !self.query.is_empty() && places.clear.contains(x, y) {
            return Some(Spot::Clear);
        }
        if places.field.contains(x, y) {
            return Some(Spot::Field);
        }
        let (w, h) = self.card();
        if y < self.px(LIST_TOP) || y > h || x < 0.0 || x > w {
            return None;
        }
        if self.moves.bar.target > 0.0
            && self.thumb().is_some_and(|thumb| thumb.inflate(self.px(4.0)).contains(x, y))
        {
            return Some(Spot::Thumb);
        }
        let row = self.list.rows.iter().find(|row| {
            row.clip.is_some() && self.shade(self.on_card(row)).contains(x, y)
        })?;
        let (r, clip) = (self.on_card(row), self.list.clips[row.clip?].clone());
        let end = self.text_end(&clip);
        let [pin, delete] = self.tools(r, end);
        Some(if pin.contains(x, y) && (clip.pinned || self.clips.can_pin()) {
            Spot::Pin(clip.id)
        } else if delete.contains(x, y) {
            Spot::Delete(clip.id)
        } else {
            Spot::Row(clip.id)
        })
    }

    /// Tells what moves where it is to go now.
    fn aim(&mut self) {
        self.pointed = self.pointer.and_then(|(x, y)| self.spot(x, y));
        let pill = self.active.and_then(|id| self.list.row(id));
        let pill = pill.map(|row| self.shade(UiRect::new(0.0, row.y, self.px(WIDTH), row.h)));
        let near = self.pointer.is_some_and(|(x, y)| {
            x > self.px(WIDTH - 16.0) && y > self.px(LIST_TOP) && self.pressed.is_none()
        });
        let can_scroll = self.scroll_end() > 0.0;
        let aims = Aims {
            pill: pill.filter(|_| !self.on_more),
            ring: !self.on_more,
            cross: !self.query.is_empty(),
            more: self.pointed == Some(Spot::More),
            bar: can_scroll
                && (near || self.scroll.is_moving() || self.pressed == Some(Spot::Thumb)),
            over: self.pointed.and_then(Spot::clip),
        };
        self.moves.aim(&aims);
    }

    /// Where the card comes from and goes to, in pixels from its top-left: the tip of its arrow.
    fn tip(&self) -> [f32; 2] {
        let (w, h) = self.card();
        self.origin
            .map_or([w * 0.5, h * 0.5], |(_, arrow)| arrow.tip((w, h), self.scale))
    }

    // What is done to a copy.

    fn close_with(&mut self, ask: ClipAsk) -> PanelAction {
        self.asked = Some(ask);
        PanelAction::Close(PanelOutcome::Closed)
    }

    fn paste(&mut self, id: u64, plain: bool) -> PanelAction {
        let Some(clip) = self.list.clip(id).cloned() else {
            return PanelAction::None;
        };
        self.active = Some(id);
        if self.is_gone(&clip) {
            return PanelAction::Redraw;
        }
        // An image has nothing to leave out.
        let plain = plain && clip.has_plain_text();
        self.close_with(ClipAsk::Paste { id, plain })
    }

    fn turn_pin(&mut self, id: u64) -> PanelAction {
        let Some(pinned) = self.list.clip(id).map(|clip| clip.pinned) else {
            return PanelAction::None;
        };
        self.clips.pin(id, !pinned);
        self.changed()
    }

    fn delete(&mut self, id: u64) -> PanelAction {
        self.clips.remove(id);
        self.changed()
    }

    fn changed(&mut self) -> PanelAction {
        if self.list_again() {
            self.show_active();
        }
        PanelAction::Redraw
    }

    fn act(&mut self, spot: Spot) -> PanelAction {
        match spot {
            Spot::Row(id) => return self.paste(id, current_ui_modifiers().shift),
            Spot::Pin(id) => return self.turn_pin(id),
            Spot::Delete(id) => return self.delete(id),
            Spot::More => return self.more_menu(),
            Spot::Clear => {
                self.query.set_text("");
                self.look_again();
            }
            Spot::Field | Spot::Thumb => {}
        }
        PanelAction::Redraw
    }

    fn more_menu(&mut self) -> PanelAction {
        let t = ui_strings(self.lang);
        let has_loose = self.list.clips.iter().any(|clip| !clip.pinned);
        let clear = menu_item(MENU_CLEAR, t.clips_clear, GlassMenuIcon::Trash, true);
        let entries = vec![
            enabled_if(clear, has_loose),
            GlassMenuEntry::Separator,
            menu_item(MENU_SETTINGS, t.clips_settings, GlassMenuIcon::Settings, false),
        ];
        self.menu_of = None;
        let button = self.rect(MORE);
        PanelAction::ContextMenu { x: button.x, y: button.bottom() + self.px(4.0), entries }
    }

    /// The menu of a copy, at a point of the card.
    fn clip_menu(&mut self, id: u64, (x, y): (f32, f32)) -> PanelAction {
        let Some(clip) = self.list.clip(id).cloned() else {
            return PanelAction::None;
        };
        self.active = Some(id);
        self.on_more = false;
        self.menu_of = Some(id);
        let is_here = !self.is_gone(&clip);
        let t = ui_strings(self.lang);
        let keyed = |id, label, icon, keys: &str| with_keys(menu_item(id, label, icon, false), keys);
        let mut entries = vec![enabled_if(
            keyed(MENU_PASTE, t.clips_paste, GlassMenuIcon::Paste, "Enter"),
            is_here,
        )];
        if clip.has_plain_text() {
            let plain = keyed(MENU_PLAIN, t.clips_paste_plain, GlassMenuIcon::Clipboard, "Shift+Enter");
            entries.push(plain);
        }
        let copy = keyed(MENU_COPY, t.clips_copy, GlassMenuIcon::Copy, "Ctrl+C");
        entries.push(enabled_if(copy, is_here));
        entries.push(GlassMenuEntry::Separator);
        entries.push(if clip.pinned {
            keyed(MENU_PIN, t.clips_unpin, GlassMenuIcon::Unpin, "Ctrl+P")
        } else {
            let pin = keyed(MENU_PIN, t.clips_pin, GlassMenuIcon::Pin, "Ctrl+P");
            enabled_if(pin, self.clips.can_pin())
        });
        match clip.kind {
            ClipKind::Link => {
                entries.push(menu_item(MENU_LINK, t.clips_open_link, GlassMenuIcon::Open, false));
            }
            ClipKind::Files => {
                let reveal = menu_item(MENU_REVEAL, t.clips_reveal, GlassMenuIcon::Reveal, false);
                entries.push(enabled_if(reveal, is_here));
            }
            ClipKind::Text | ClipKind::Image => {}
        }
        entries.push(GlassMenuEntry::Separator);
        let delete = menu_item(MENU_DELETE, t.clips_delete, GlassMenuIcon::Trash, true);
        entries.push(with_keys(delete, "Del"));
        PanelAction::ContextMenu { x, y, entries }
    }

    fn place_at(&self, x: f32) -> usize {
        place_in_query(&self.query_xs, &self.query, self.field_places().room, self.scale, x)
    }

    /// Delete takes a copy away, unless there is something for it to do in the field.
    fn deletes_a_copy(&self) -> bool {
        self.query.selection().is_none() && self.query.cursor() == self.query.len()
    }
}

/// The picture beside a copy.
fn picture_of_clip(clip: &Clip) -> Want {
    if clip.kind == ClipKind::Files {
        return Want::Files(clip.files().map(str::to_string).collect());
    }
    Want::App(clip.app.as_ref().map(|app| app.path.clone()).unwrap_or_default())
}

fn enabled_if(mut entry: GlassMenuEntry, is: bool) -> GlassMenuEntry {
    if let GlassMenuEntry::Item { enabled, .. } = &mut entry {
        *enabled = is;
    }
    entry
}

fn with_keys(mut entry: GlassMenuEntry, keys: &str) -> GlassMenuEntry {
    if let GlassMenuEntry::Item { shortcut_text, .. } = &mut entry {
        *shortcut_text = Some(keys.to_string());
    }
    entry
}

/// The address a link opens, when it is one that a browser or the mail opens: what is copied may
/// come from anywhere, and is never run.
fn address_of(link: &str) -> Option<String> {
    let link = link.trim();
    let lower = link.to_ascii_lowercase();
    if lower.starts_with("www.") {
        return Some(format!("https://{link}"));
    }
    ["http://", "https://", "ftp://", "mailto:"]
        .iter()
        .any(|start| lower.starts_with(start))
        .then(|| link.to_string())
}

impl GlassPanelController for ClipboardPanel<'_> {
    fn size_dip(&self) -> (f32, f32) {
        (WIDTH, self.height)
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
        Some(pads(self.origin.map(|(_, arrow)| arrow), self.scale))
    }

    fn is_popover(&self) -> bool {
        true
    }

    fn glass_arrow(&self) -> Option<GlassArrow> {
        self.origin.map(|(_, arrow)| arrow.glass(self.card(), self.scale))
    }

    fn morphs_open(&self) -> bool {
        true
    }

    fn without_gpu(&mut self) {
        self.moves.calm = true;
    }

    fn on_open(&mut self, animated: bool, _card: (i32, i32)) {
        self.moves.calm |= !animated;
        self.moves.open();
    }

    fn on_close(&mut self) -> Option<f32> {
        // Done as the card goes: nobody waits for it.
        if let Some(asked) = self.asked.take() {
            (self.ask)(asked);
        }
        self.pointer = None;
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
        let arrow = self.origin.map(|(_, arrow)| arrow);
        let going = self.going.map(|age| (gone(age), self.was));
        shrink(self.tip(), arrow, self.moves.opened(), going)
    }

    fn wake_with(&mut self, wake: PanelWake) {
        self.wake.store(wake.0, Ordering::Release);
    }

    /// A picture came, or something was copied meanwhile.
    fn on_wake(&mut self) -> bool {
        self.list_again();
        true
    }

    fn wants_timer_ms(&self) -> Option<u32> {
        Some(CLOCK_MS)
    }

    fn on_timer(&mut self) -> bool {
        self.clock.now = unix_now();
        !self.list.clips.is_empty()
    }

    fn on_hover(&mut self, pt: Option<(f32, f32)>) {
        self.pointer = pt;
        self.aim();
    }

    fn is_animating(&self) -> bool {
        match self.going {
            Some(age) => age < CLOSING,
            None => self.scroll.is_moving() || self.moves.is_moving(),
        }
    }

    fn animate_dirty(&mut self, dt: f32) -> ContentDirty {
        if let Some(age) = &mut self.going {
            *age = (*age + dt).min(CLOSING);
            return ContentDirty::None;
        }
        let pill = |panel: &Self| {
            let (r, _) = panel.moves.pill.now()?;
            Some(UiRect::new(r.x, r.y - panel.slid(), r.w, r.h))
        };
        let (before, was) = (self.slid(), pill(self));
        step_px(&mut self.scroll, dt, 420.0, 1.0);
        let step = self.moves.step(dt);
        // The rows go by under the pointer, and the bar goes once they stop.
        self.aim();
        if step.rows || self.slid() != before {
            return ContentDirty::All;
        }
        let pills = [was, pill(self)].into_iter().flatten().filter(|_| step.pill);
        let lifted = step.lifted.iter().filter_map(|&id| {
            Some(self.shade(self.on_card(self.list.row(id)?)))
        });
        let top = self.rect([0.0, 0.0, WIDTH, LIST_TOP]);
        let bar = self.view();
        let bar = UiRect::new(bar.right() - self.px(16.0), bar.y, self.px(16.0), bar.h);
        let changed = pills
            .chain(lifted)
            .map(|r| r.inflate(self.px(3.0)))
            .chain(step.top.then_some(top))
            .chain(step.bar.then_some(bar));
        let dirty = changed.fold(ContentDirty::None, |dirty, r| dirty.merge(ContentDirty::Rect(r)));
        match dirty {
            // Where the rows melt away they are drawn as a whole.
            ContentDirty::Rect(r) if self.melts_at(r) => ContentDirty::All,
            dirty => dirty,
        }
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, _hover: Option<(f32, f32)>) {
        self.aim();
        self.draw_all(c);
    }

    fn on_click(&mut self, x: f32, y: f32) -> PanelAction {
        self.pointer = Some((x, y));
        self.pressed = self.spot(x, y);
        match self.pressed {
            Some(Spot::Field) => {
                self.on_more = false;
                let place = self.place_at(x);
                self.query.move_to(place, current_ui_modifiers().shift);
            }
            Some(Spot::Row(id)) => {
                self.on_more = false;
                self.active = Some(id);
            }
            Some(Spot::Thumb) => self.held = (self.scroll.value, y),
            _ => {}
        }
        PanelAction::Redraw
    }

    fn on_drag(&mut self, x: f32, y: f32) -> bool {
        self.pointer = Some((x, y));
        match self.pressed {
            Some(Spot::Thumb) => {
                let (from, held_y) = self.held;
                let room = self.view().h - self.thumb().map_or(0.0, |thumb| thumb.h);
                let to = from + (y - held_y) * self.scroll_end() / room.max(1.0);
                self.scroll = Spring::at(to.clamp(0.0, self.scroll_end()));
                true
            }
            Some(Spot::Field) => {
                let place = self.place_at(x);
                self.query.move_to(place, true)
            }
            _ => false,
        }
    }

    fn on_release(&mut self, x: f32, y: f32) -> PanelAction {
        let pressed = self.pressed.take();
        match (pressed, self.spot(x, y)) {
            (Some(pressed), Some(now)) if pressed == now => self.act(pressed),
            _ => PanelAction::Redraw,
        }
    }

    fn on_right_click(&mut self, x: f32, y: f32) -> PanelAction {
        match self.spot(x, y).and_then(Spot::clip) {
            Some(id) => self.clip_menu(id, (x, y)),
            None => PanelAction::None,
        }
    }

    fn on_context_menu(&mut self, id: u32) -> PanelAction {
        let of = self.menu_of.take();
        match (id, of) {
            (MENU_CLEAR, _) => {
                self.clips.clear();
                self.changed()
            }
            (MENU_SETTINGS, _) => self.close_with(ClipAsk::Settings),
            (MENU_PASTE | MENU_PLAIN, Some(clip)) => self.paste(clip, id == MENU_PLAIN),
            (MENU_COPY, Some(clip)) => self.close_with(ClipAsk::Copy(clip)),
            (MENU_PIN, Some(clip)) => self.turn_pin(clip),
            (MENU_DELETE, Some(clip)) => self.delete(clip),
            (MENU_LINK, Some(clip)) => {
                match self.list.clip(clip).and_then(|clip| address_of(&clip.text)) {
                    Some(address) => self.close_with(ClipAsk::OpenLink(address)),
                    None => PanelAction::None,
                }
            }
            (MENU_REVEAL, Some(clip)) => {
                let files = self.list.clip(clip).into_iter().flat_map(Clip::files);
                let files = files.map(PathBuf::from).collect();
                self.close_with(ClipAsk::Reveal(files))
            }
            _ => PanelAction::None,
        }
    }

    fn on_wheel(&mut self, lines: f32) -> bool {
        let to = self.scroll.target - lines * self.px(WHEEL_LINE);
        self.scroll_to(to);
        let past = to - self.scroll.target;
        // At its end the list gives a little, and comes back.
        if past != 0.0
            && !self.moves.calm
            && self.scroll_end() > 0.0
            && (self.scroll.value - self.scroll.target).abs() < self.px(24.0)
        {
            let most = self.px(700.0);
            self.scroll.velocity = (self.scroll.velocity + past * 6.5).clamp(-most, most);
        }
        self.aim();
        // The spring draws it; with none, this does.
        !self.is_animating()
    }

    fn on_navigate_history(&mut self, _delta: i32) -> PanelAction {
        PanelAction::None
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        let mods = current_ui_modifiers();
        match vk {
            v if v == VK_ESCAPE.0 => {
                if !self.query.is_empty() {
                    return self.act(Spot::Clear);
                }
                return PanelAction::Close(PanelOutcome::Closed);
            }
            v if v == VK_TAB.0 => {
                self.on_more = !self.on_more;
                return PanelAction::Redraw;
            }
            _ => {}
        }
        if self.on_more {
            return match vk {
                v if [VK_RETURN.0, VK_SPACE.0, VK_DOWN.0, VK_APPS.0].contains(&v) => {
                    self.more_menu()
                }
                v if v == VK_LEFT.0 || v == VK_UP.0 => {
                    self.on_more = false;
                    PanelAction::Redraw
                }
                _ => PanelAction::None,
            };
        }
        let letter = |key: u8| vk == u16::from(key) && mods.ctrl && !mods.shift;
        match vk {
            v if v == VK_RETURN.0 => {
                return self.active.map_or(PanelAction::None, |id| self.paste(id, mods.shift));
            }
            v if v == VK_APPS.0 || (v == VK_F10.0 && mods.shift) => {
                let row = self.active.and_then(|id| Some((id, *self.list.row(id)?)));
                let Some((id, row)) = row else {
                    return PanelAction::None;
                };
                self.show_active();
                let y = row.y - self.scroll.target + row.h;
                return self.clip_menu(id, (self.px(TEXT_X[0]), y));
            }
            v if v == VK_UP.0 || v == VK_DOWN.0 => self.go_by(if v == VK_DOWN.0 { 1 } else { -1 }),
            v if v == VK_PRIOR.0 || v == VK_NEXT.0 => self.page(v == VK_NEXT.0),
            v if (v == VK_HOME.0 || v == VK_END.0) && self.query.is_empty() => {
                let id = if v == VK_HOME.0 {
                    self.list.ids().next()
                } else {
                    self.list.ids().next_back()
                };
                self.choose(id);
            }
            v if v == VK_DELETE.0 && self.deletes_a_copy() => {
                return self.active.map_or(PanelAction::None, |id| self.delete(id));
            }
            _ if letter(b'P') => {
                return self.active.map_or(PanelAction::None, |id| self.turn_pin(id));
            }
            _ if letter(b'C') && self.query.selection().is_none() => {
                let clip = self.active.and_then(|id| self.list.clip(id)).cloned();
                return match clip {
                    Some(clip) if !self.is_gone(&clip) => self.close_with(ClipAsk::Copy(clip.id)),
                    _ => PanelAction::None,
                };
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
        // A space on the button was a key. Anything else goes to the field.
        if self.on_more && (ch == ' ' || ch.is_control()) {
            return false;
        }
        match self.query.char(ch) {
            FieldEvent::Edited => {
                self.look_again();
                true
            }
            FieldEvent::Moved => true,
            FieldEvent::Kept | FieldEvent::Ignored => false,
        }
    }
}

/// Whether nothing glides: the user asked Windows for that, or it is a test that says nothing.
fn stands_still() -> bool {
    #[cfg(test)]
    if !tests::MOVES.get() {
        return true;
    }
    system_prefers_reduced_motion()
}

/// Shows the copies with the card's arrow on the text cursor, on the pointer when there is none,
/// or in the middle of the screen, until one is chosen: `ask` has what to do as the card starts to
/// go. Whether there was something to do.
pub(crate) fn show_clipboard_panel(
    aim: ClipAim,
    (monitor_rect, dpi_scale): (ScreenRect, f32),
    theme: &DockTheme,
    (lang, h24): (Language, bool),
    clips: &Clips,
    ask: &dyn Fn(ClipAsk),
    backdrop: GlassBackdropContext<'_>,
) -> bool {
    let scale = dpi_scale.clamp(1.0, 2.5);
    let clock = Clock {
        now: unix_now(),
        utc_offset: i64::from(crate::finder_fs::local_utc_offset_secs()),
        h24,
    };
    let asked = std::cell::Cell::new(false);
    let ask = |what: ClipAsk| {
        asked.set(true);
        ask(what);
    };
    let aim = aim.caret.or_else(|| aim.pointer.map(|at| pointer_box(at, scale)));
    let _open = panel_on_screen();
    let most = monitor_rect.height as f32 / scale - 40.0;
    let mut panel = ClipboardPanel::new(
        (lang, scale, clock),
        most,
        clips.clone(),
        |size| aim.map(|aim| place(aim, monitor_rect, size, scale)),
        &ask,
    );
    let wake = Arc::clone(&panel.wake);
    let told = clips.on_change(Box::new(move || {
        let window = wake.load(Ordering::Acquire);
        if window != 0 {
            PanelWake(window).wake();
        }
    }));
    run_glass_panel(
        (monitor_rect.x, monitor_rect.y),
        AnchorPlacement::Below,
        true,
        monitor_rect,
        theme,
        dpi_scale,
        // Whoever pastes it hands the foreground back, and does not wait for the card.
        GlassBackdropContext {
            hands_back_foreground: false,
            ..backdrop
        },
        &[],
        None,
        &mut panel,
        None,
    );
    clips.tell_no_more(told);
    // Closed at once, it had no time to.
    if let Some(what) = panel.asked.take() {
        ask(what);
    }
    asked.get()
}

#[cfg(test)]
mod tests;
