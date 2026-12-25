//! The panel of one kind of setting of the websites, as Safari's: what it is about, the box with the
//! sites open now and those with a choice of their own, and under it the buttons that take one away
//! and add one, with what every other site gets. What the list has is made in `prefs_lists.rs`, and
//! what it shares with every other list is in `prefs_list.rs`.

use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use mako_ui::widgets::text_field::{SearchFieldLook, TextInputLook, draw_search_field, draw_text_input};
use shell_core::SonariStrings;
use shell_core::i18n::fill;

use super::dialog::wrap;
use super::prefs::{Control, Key, control_text, control_width};
use super::prefs_form::{CHECK, Ink, PrefsGeom, RowGeom, Shape, written_palette};
use super::prefs_list::{Button, List, ListGeom, ListHit, ListView, Opens, Shown};
use super::prefs_lists::Page;
use super::scene::Scene;

/// What is left on each side of the panel, and where the box is in it.
const IN: f32 = 20.0;
const TOP: f32 = 42.0;
const FOOT: f32 = 52.0;
/// The middle of the words over the box, and the top of the buttons under it from the panel's end.
const WORDS_Y: f32 = 13.0;
const WORDS_H: f32 = 20.0;
const WORDS_LINE: f32 = 17.0;
const BUTTONS_UP: f32 = 41.0;
const BUTTON_H: f32 = 24.0;
const BUTTON_LEAST: f32 = 80.0;
const SEARCH: f32 = 170.0;
/// Inside the box: how far a line is from its sides, where its icon and its words are in it, and
/// what is kept at its end for the chevron.
const LINE_IN: f32 = 6.0;
const ICON: f32 = 16.0;
const ICON_X: f32 = 14.0;
const NAME_X: f32 = 36.0;
const CONTROL_H: f32 = 22.0;
/// The name of a part, down to the line under it.
const HEAD_H: f32 = 25.0;
const GUTTER: f32 = 20.0;
const RADIUS: f32 = 8.0;

/// Where the chevron of the line at `line` is, and what of it answers.
pub(super) fn chevron(line: RectF, s: f32) -> RectF {
    let w = (GUTTER * s).round();
    RectF::new(line.right() - w, line.y, w, line.height)
}

pub(super) fn place(text: &mut TextEngine, g: &mut PrefsGeom, page: &Page, shape: &Shape<'_>, s: f32, t: &SonariStrings) {
    let px = |v: f32| (v * s).round();
    let Some(list) = &page.list else {
        return;
    };
    let (panel, state) = (g.content, shape.state);
    let body = px(Typography::BODY);
    let (left, right) = (panel.x + px(IN), panel.right() - px(IN));
    let column = right - left;
    let mut at = ListGeom { boxed: true, scale: s, ..ListGeom::default() };
    let caption_w = |text: &mut TextEngine, caption: &str| (text.measure_width(caption, FontFace::Regular, body) + 24.0 * s).round();

    // The words, and at the end of their line how the list is looked at, when it is long.
    let mut y = panel.y + px(WORDS_Y);
    let mut tools: Vec<(Key, f32)> = Vec::new();
    if list.has_tools() {
        for (key, several) in [(Key::ListOrder, list.orders.len() > 1), (Key::ListShow, list.shows.len() > 1)] {
            if let Some(row) = list.row(key, t).filter(|_| several) {
                let now = Control::Choice(vec![control_text(&row).to_string()], 0);
                tools.push((key, control_width(text, &now, s).min(column * 0.32).round()));
            }
        }
    }
    let undo = caption_w(text, t.ctx_undo);
    let own = text.measure_width(&page.about, FontFace::Regular, body).ceil();
    let taken = if list.has_tools() { tools.iter().map(|(_, w)| w + px(8.0)).sum::<f32>() + px(SEARCH) } else { 0.0 };
    let beside = taken > 0.0 && own + taken + px(16.0) <= column;
    let words_w = if beside { column - taken - px(16.0) } else { column };
    if shape.undo {
        // What was just done is said where it was.
        at.said = RectF::new(left, y, words_w - undo - px(8.0), px(WORDS_H));
        at.buttons.push(Button { hit: ListHit::Undo, rect: RectF::new(left + words_w - undo, y - px(2.0), undo, px(BUTTON_H)), caption: t.ctx_undo, strong: false, off: false });
        y += px(WORDS_H);
    } else {
        let lines = wrap(&page.about, words_w, 3, &mut |line| text.measure_width(line, FontFace::Regular, body));
        let one = lines.len() == 1;
        for words in lines {
            g.words.push((words, RectF::new(left, y, words_w, px(if one { WORDS_H } else { WORDS_LINE })), Ink::Body));
            y += px(if one { WORDS_H } else { WORDS_LINE });
        }
    }
    if taken > 0.0 {
        let line = if beside { panel.y + px(WORDS_Y) } else { y + px(8.0) };
        let mut end = right;
        for (key, w) in tools {
            let rect = RectF::new(end - w, line - px(2.0), w, px(BUTTON_H));
            at.controls.push((key, rect, rect));
            end = rect.x - px(8.0);
        }
        let from = if beside { end - px(SEARCH) } else { left };
        at.search = Some(RectF::new(from, line - px(2.0), end - from, px(BUTTON_H)));
        y = y.max(line + px(WORDS_H));
    }

    // The box, with only the lines seen in it.
    let top = (panel.y + px(TOP)).max(y + px(9.0));
    let bounds = RectF::new(left, top, column, (panel.bottom() - px(FOOT) - top).max(px(60.0)));
    (at.left, at.column) = (bounds.x + px(LINE_IN), bounds.width - px(LINE_IN) * 2.0);
    let headed = matches!(list.rows.first(), Some(Shown::Head(_)));
    let over = if headed { 0.0 } else { px(4.0) };
    at.top = bounds.y + over - shape.scroll;
    if list.rows.is_empty() {
        at.empty = Some(bounds);
        g.height = 0.0;
    } else {
        place_lines(text, &mut at, list, shape, bounds);
        g.height = over + (list.tops[list.rows.len()] + state.gap(usize::MAX)) * s + px(4.0);
    }

    // Under it, what can be done.
    let foot = panel.bottom() - px(BUTTONS_UP);
    let mut button = |hit: ListHit, x: f32, w: f32, caption: &'static str, off: bool| {
        at.buttons.push(Button { hit, rect: RectF::new(x, foot, w, px(BUTTON_H)), caption, strong: false, off });
        x + w + px(8.0)
    };
    if let Some(typed) = &state.adding {
        let (add, cancel) = (caption_w(text, t.ext_add), caption_w(text, t.ask_cancel));
        let x = button(ListHit::AddOk, right - cancel - px(8.0) - add, add, t.ext_add, typed.is_empty());
        button(ListHit::AddCancel, x, cancel, t.ask_cancel, false);
        at.add_field = Some(RectF::new(left, foot, column - add - cancel - px(18.0), px(BUTTON_H)));
        if state.wrong {
            at.wrong = Some(RectF::new(left + px(2.0), foot + px(BUTTON_H + 1.0), column - px(4.0), px(14.0)));
        }
        g.content = bounds;
        g.list = Some(at);
        return;
    }
    // What every other site gets, at the end of the line, its words before it as long as they fit.
    let row = page.groups.iter().flat_map(|group| &group.rows).next();
    let check = row.is_some_and(|row| matches!(row.control, Control::Toggle(_)));
    let control = row.map_or(0.0, |row| if check { px(CHECK) } else { control_width(text, &row.control, s).round() });
    let label = row.map_or(String::new(), |row| if check { row.label.clone() } else { fill(t.form_label, &[&row.label]) });
    let label_w = text.measure_width(&label, FontFace::Regular, body).ceil() + 2.0;
    let wanted = control + px(6.0) + label_w + px(16.0);
    let remove = caption_w(text, t.menu_remove).max(px(BUTTON_LEAST));
    let add = list.add.map(|add| {
        let long = caption_w(text, add);
        // Long words leave the button the short ones.
        if remove + px(8.0) + long + wanted <= column { (add, long) } else { (t.ext_add, caption_w(text, t.ext_add)) }
    });
    // Where even that is too much for the line, the buttons are closer to their words.
    let over = remove + add.map_or(0.0, |(_, w)| px(8.0) + w) + wanted > column;
    let closer = if over { px(8.0) } else { 0.0 };
    let (remove, add) = (remove - closer, add.map(|(caption, w)| (caption, w - closer)));
    let mut x = button(ListHit::Remove, left, remove, t.menu_remove, state.going(list).is_empty());
    if let Some((caption, w)) = add {
        x = button(ListHit::Add, x, w, caption, false);
    }
    if let Some(row) = row {
        let label_w = label_w.min(right - x - px(8.0) - control - px(6.0)).max(0.0);
        let (control, label_at) = if check {
            let from = right - label_w - px(6.0) - control;
            (RectF::new(from, foot + ((px(BUTTON_H) - control) * 0.5).round(), control, control), RectF::new(from + control + px(6.0), foot, label_w, px(BUTTON_H)))
        } else {
            (RectF::new(right - control, foot, control, px(BUTTON_H)), RectF::default())
        };
        if !check {
            g.words.push((label, RectF::new(control.x - px(6.0) - label_w, foot, label_w, px(BUTTON_H)), Ink::Name));
        }
        g.rows.push(RowGeom { key: row.key, rect: RectF::new(control.x, foot, right - control.x, px(BUTTON_H)), control, label: label_at, open: None });
    }
    g.content = bounds;
    g.list = Some(at);
}

fn place_lines(text: &mut TextEngine, at: &mut ListGeom, list: &List, shape: &Shape<'_>, bounds: RectF) {
    let (s, state) = (at.scale, shape.state);
    let gap = state.gap(usize::MAX);
    for row in list.visible((bounds.y - at.top) / s - gap, (bounds.bottom() - at.top) / s) {
        let y = (at.top + (list.tops[row] + state.gap(row)) * s).round();
        match list.rows[row] {
            Shown::Head(part) => at.heads.push((part, RectF::new(bounds.x, y, bounds.width, (HEAD_H * s).round()))),
            Shown::Line(n) => {
                let rect = RectF::new(at.left, y, at.column, (list.line_h() * s).round());
                at.lines.push((n, rect));
                if let Some(control) = &list.entries[n].control {
                    let (w, h) = (control_width(text, control, s).min(rect.width * 0.5).round(), (CONTROL_H * s).round());
                    at.controls.push((Key::Line(n), rect, RectF::new(chevron(rect, s).x - w, (rect.center_y() - h * 0.5).round(), w, h)));
                }
            }
        }
    }
}

/// The box the lines scroll in.
pub(super) fn draw_box(canvas: &mut Canvas<'_>, rect: RectF, palette: &Palette, s: f32) {
    let radius = (RADIUS * s).round();
    canvas.fill_rounded_rect(rect, radius, palette.background);
    let rim = if palette.dark { 0xFF_4A4A4D } else { 0xFF_D4D4D7 };
    canvas.stroke_rounded_rect_specular(rect, radius, rim, rim);
}

/// The colours over a line that is chosen, which is in the accent.
pub(super) fn on_accent(palette: &Palette) -> Palette {
    Palette { primary: 0xFF_FFFFFF, secondary: 0xCC_FFFFFF, ..*palette }
}

impl Scene {
    /// The list of `view` in its box, `bounds`, and what is around it.
    pub(super) fn draw_sites(&mut self, canvas: &mut Canvas<'_>, view: &ListView<'_>, bounds: RectF, palette: &Palette, s: f32) {
        let (g, list, t) = (view.geom, view.list, view.strings);
        let (body, small) = ((Typography::BODY * s).round(), (Typography::FOOTNOTE * s).round());
        if let Some(rect) = g.search {
            let look = SearchFieldLook { focused: view.state.search_focused, ..SearchFieldLook::default() };
            draw_search_field(canvas, &mut self.text, &mut self.icons, rect, &view.state.search, list.names.search, look, palette, s);
        }
        if let Some(said) = view.said.filter(|_| g.said.width > 0.0) {
            self.text.draw_text_in_rect(canvas, said, g.said, FontFace::Regular, body, palette.primary);
        }
        for button in &g.buttons {
            self.draw_push(canvas, button.rect, button.caption, Typography::BODY, view.over(button.hit), view.held(button.hit), button.off, palette, s);
        }
        if let (Some(rect), Some(field)) = (g.add_field, view.state.adding.as_ref()) {
            let look = TextInputLook { focused: view.state.add_focused, invalid: view.state.wrong, ..TextInputLook::default() };
            draw_text_input(canvas, &mut self.text, rect, field, t.list_add_hint, look, &written_palette(palette), s);
        }
        if let Some(rect) = g.wrong {
            self.text.draw_text_in_rect(canvas, t.list_add_wrong, rect, FontFace::Regular, small, palette.destructive);
        }
        if let Some(rect) = g.empty {
            let (title, detail) = if list.entries.is_empty() { (list.names.empty, list.names.empty_detail) } else { (t.find_none, "") };
            let line = |y: f32| RectF::new(rect.x + 12.0 * s, rect.center_y() + y * s, rect.width - 24.0 * s, 20.0 * s);
            let first = if detail.is_empty() { -10.0 } else { -20.0 };
            self.text.draw_text_centered(canvas, title, line(first), FontFace::Regular, body, palette.secondary);
            self.text.draw_text_centered(canvas, detail, line(0.0), FontFace::Regular, small, with_alpha(palette.primary, 0.42));
        }
        // Not over the edge of the box.
        let edge = s.round().max(1.0);
        let inside = RectF::new(bounds.x + edge, bounds.y + edge, bounds.width - edge * 2.0, bounds.height - edge * 2.0);
        let mut canvas = canvas.with_clip(ClipRect::from_rect_f(inside));
        for (part, rect) in &g.heads {
            let words = RectF::new(rect.x + 20.0 * s, rect.y, rect.width - 40.0 * s, rect.height);
            self.text.draw_text_in_rect(&mut canvas, &list.parts[*part], words, FontFace::Semibold, small, with_alpha(palette.primary, 0.6));
            canvas.fill_rect(RectF::new(rect.x, rect.bottom() - edge, rect.width, edge), palette.separator);
        }
        for &(n, rect) in &g.lines {
            if canvas.is_visible(rect) {
                self.draw_site_line(&mut canvas, view, n, rect, palette, s);
            }
        }
    }

    fn draw_site_line(&mut self, canvas: &mut Canvas<'_>, view: &ListView<'_>, n: usize, rect: RectF, palette: &Palette, s: f32) {
        let Some(entry) = view.list.entries.get(n) else {
            return;
        };
        let chosen = view.state.chosen.contains(&entry.id);
        let hovered = matches!(view.hovered, Some(ListHit::Line(k) | ListHit::Open(k)) if k == n);
        let radius = (6.0 * s).round();
        let palette = &if chosen { on_accent(palette) } else { *palette };
        if chosen {
            canvas.fill_rounded_rect(rect, radius, palette.blue);
        } else if hovered {
            canvas.fill_rounded_rect(rect, radius, with_alpha(palette.primary, 0.05));
        }
        let (body, small) = ((Typography::BODY * s).round(), (Typography::FOOTNOTE * s).round());
        let side = (ICON * s).round();
        let icon = RectF::new((rect.x + ICON_X * s).round(), (rect.center_y() - side * 0.5).round(), side, side);
        self.draw_mark(canvas, &entry.mark, icon, view, palette, s);
        let opens = entry.opens != Opens::Nothing;
        let arrow = chevron(rect, s);
        let control = view.geom.controls.iter().find(|(key, _, _)| *key == Key::Line(n)).map(|(_, _, control)| *control);
        let end = control.map_or(arrow.x, |control| control.x) - 10.0 * s;
        let x = rect.x + NAME_X * s;
        // What it has of its own is in a column after the names.
        let halves = !entry.detail.is_empty();
        let split = if halves { (x + (end - x) * 0.42).round() } else { end };
        let words = |from: f32, to: f32| RectF::new(from, rect.y, (to - from).max(4.0), rect.height);
        self.text.draw_text_in_rect(canvas, &entry.title, words(x, split - if halves { 10.0 * s } else { 0.0 }), FontFace::Regular, body, palette.primary);
        if halves {
            self.text.draw_text_in_rect(canvas, &entry.detail, words(split, end), FontFace::Regular, small, palette.secondary);
        }
        // The way to all that a site has of its own; where there is something else to click, only
        // once it is looked at.
        if opens && (hovered || chosen || control.is_none()) {
            let hit = ListHit::Open(n);
            let ink = if view.held(hit) { 1.0 } else if view.over(hit) || chosen { 0.8 } else { 0.35 };
            let mask = self.glyphs.mask(cup::CHEVRON_RIGHT, (10.0 * s).round() as u32);
            canvas.blit_centered_mask(mask, arrow.center_x(), arrow.center_y(), with_alpha(palette.primary, ink));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::prefs_list::ListState;
    use super::super::prefs_lists::{self, tests::Sample};
    use super::super::prefs_places::Place;
    use super::super::{prefs::PrefHit, prefs_place};
    use super::*;
    use mako_ui::widgets::text_field::TextField;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;
    use shell_core::sonari::settings::{Permission, PermissionKind};
    use shell_core::sonari::site_list::Topic;
    use shell_ports::FontSourcePort;

    const CAMERA: Topic = Topic::Permission(PermissionKind::Camera);

    fn sample(count: usize) -> Sample {
        let mut sample = Sample::default();
        for n in 0..count {
            sample.set.edit_site(&format!("https://site{n:03}.example/"), |own| own.set_permission(PermissionKind::Camera, Some(Permission::Allow)));
        }
        sample.open = ["novo.example".to_string()].into();
        sample
    }

    fn laid(place: &Place, sample: &Sample, state: &ListState, undo: bool, scroll: f32, lang: Language, s: f32) -> (Page, PrefsGeom) {
        let t = sonari_strings_in(lang);
        let mut text = TextEngine::from_system_fonts(&crate::finder_fonts::Win32FontSource.load_ui_fonts());
        let mut page = prefs_lists::page(place, &sample.facts(t));
        page.list.as_mut().unwrap().arrange(state);
        let shape = Shape { scroll, side_scroll: 0.0, inside: false, searching: false, state, undo, end: 0.0 };
        let area = RectF::new(0.0, 0.0, 973.0 * s, 600.0 * s);
        let g = prefs_place::lay_out(&mut text, area, s, &page, &shape, t);
        (page, g)
    }

    /// Where Safari has them, at the same size of window.
    #[test]
    fn the_box_and_what_is_around_it_are_where_safaris_are() {
        let (page, g) = laid(&Place::Topic(CAMERA), &sample(3), &ListState::default(), false, 0.0, Language::PtBr, 1.0);
        let near = |rect: RectF, x: f32, y: f32, w: f32, h: f32| {
            assert!((rect.x - x).abs() <= 2.0 && (rect.y - y).abs() <= 2.0 && (rect.width - w).abs() <= 2.0 && (rect.height - h).abs() <= 2.0, "{rect:?} is not {x} {y} {w} {h}");
        };
        near(g.side.as_ref().unwrap().rect, 20.0, 108.0, 257.0, 436.0);
        near(g.panel.unwrap(), 287.0, 108.0, 666.0, 436.0);
        near(g.content, 307.0, 150.0, 626.0, 342.0);
        let list = g.list.as_ref().unwrap();
        near(list.buttons.iter().find(|b| b.hit == ListHit::Remove).unwrap().rect, 307.0, 503.0, 80.0, 24.0);
        assert!((g.rows[0].control.right() - 933.0).abs() < 1.0 && (g.rows[0].control.y - 503.0).abs() < 1.0);
        near(list.heads[0].1, 307.0, 150.0, 626.0, 25.0);
        near(list.lines[0].1, 313.0, 184.0, 614.0, 29.0);
        near(g.side.as_ref().unwrap().items[0].1, 26.0, 130.0, 245.0, 39.0);
        assert!(page.about.ends_with(':'), "{}", page.about);
        // The one open now is first, and can be given a choice there.
        assert_eq!(list.heads.len(), 2);
        assert_eq!(page.list.as_ref().unwrap().entries[list.lines[0].0].id, "novo.example");
    }

    #[test]
    fn nothing_lies_over_anything_else_in_any_language_nor_out_of_the_panel() {
        for lang in Language::ALL {
            for (place, count) in [(Place::Topic(CAMERA), 3), (Place::Topic(CAMERA), 40), (Place::Topic(Topic::Trackers), 3), (Place::Topic(Topic::PopUps), 0), (Place::Sites, 40)] {
                for (adding, undo) in [(false, false), (true, false), (false, true)] {
                    let mut state = ListState::default();
                    (state.adding, state.wrong) = (adding.then(|| TextField::new("a", 200)), adding);
                    let (_, g) = laid(&place, &sample(count), &state, undo, 0.0, lang, 1.0);
                    let (panel, list) = (g.panel.unwrap(), g.list.as_ref().unwrap());
                    let mut all: Vec<RectF> = list.buttons.iter().map(|b| b.rect).chain(list.search).chain(list.add_field).chain([g.content]).collect();
                    all.extend(list.controls.iter().filter(|(key, ..)| !matches!(key, Key::Line(_))).map(|(_, _, rect)| *rect));
                    all.extend(g.rows.iter().map(|row| row.rect).chain(g.words.iter().map(|(_, rect, _)| *rect)));
                    all.extend([list.said].into_iter().filter(|said| said.width > 0.0));
                    for (n, a) in all.iter().enumerate() {
                        assert!(a.x >= panel.x && a.right() <= panel.right() + 0.5 && a.y >= panel.y && a.bottom() <= panel.bottom(), "{lang:?} {place:?}: {a:?} is out of {panel:?}");
                        for b in &all[n + 1..] {
                            let apart = a.right() <= b.x + 0.6 || b.right() <= a.x + 0.6 || a.bottom() <= b.y + 0.6 || b.bottom() <= a.y + 0.6;
                            assert!(apart, "{lang:?} {place:?} adding {adding}: {a:?} over {b:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_line_answers_in_the_box_only_and_its_chevron_apart() {
        let sample = sample(60);
        for s in [1.0f32, 1.5] {
            let (page, g) = laid(&Place::Topic(CAMERA), &sample, &ListState::default(), false, 300.0 * s, Language::PtBr, s);
            let list = g.list.as_ref().unwrap();
            assert!(list.lines.len() < 25, "only those seen are placed: {}", list.lines.len());
            let &(n, rect) = list.lines.iter().find(|(_, r)| r.y > g.content.y + 20.0 * s).unwrap();
            assert_eq!(g.hit_on(&page, false, rect.x + 60.0 * s, rect.center_y()), Some(PrefHit::List(ListHit::Line(n))));
            assert_eq!(g.hit_on(&page, false, rect.right() - 4.0 * s, rect.center_y()), Some(PrefHit::List(ListHit::Open(n))));
            let control = g.control(Key::Line(n)).unwrap();
            assert_eq!(g.hit_on(&page, false, control.center_x(), control.center_y()), Some(PrefHit::Control(Key::Line(n))));
            // One that is out of it, placed for a quick scroll, takes no click of what is there.
            for &(n, rect) in list.lines.iter().filter(|(_, r)| r.bottom() < g.content.y || r.y > g.content.bottom()) {
                let hit = g.hit_on(&page, false, rect.x + 60.0 * s, rect.center_y());
                assert_ne!(hit, Some(PrefHit::List(ListHit::Line(n))));
            }
        }
    }

    #[test]
    fn remove_waits_for_a_line_that_can_go() {
        let sample = sample(3);
        let mut state = ListState::default();
        let is_off = |state: &ListState| laid(&Place::Topic(CAMERA), &sample, state, false, 0.0, Language::PtBr, 1.0).1.list.unwrap().buttons.iter().find(|b| b.hit == ListHit::Remove).unwrap().off;
        assert!(is_off(&state));
        state.chosen = ["novo.example".to_string()].into();
        assert!(is_off(&state), "one open now, as every other site");
        state.chosen = ["site001.example".to_string()].into();
        assert!(!is_off(&state));
    }
}
