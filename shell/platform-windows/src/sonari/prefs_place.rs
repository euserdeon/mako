//! Where everything of the settings' window goes: the row of sections, the forms with their names on
//! one side of an axis and what they set on the other, the pages listed on a panel beside the one
//! shown, the cards, and the few pages that are laid out in a way of their own. The numbers were
//! measured on a Mac. How it all looks is in `prefs_form.rs`.

use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::Typography;
use shell_core::SonariStrings;
use shell_core::i18n::fill;

use super::dialog::wrap;
use super::prefs::{Control, Key, Pane, Row, control_width};
use super::prefs_form::{BAR_H, CHECK, CHROME, Ink, PrefsGeom, RowGeom, Shape, SideGeom, TALL, WIDTH};
use super::prefs_list::{ListState, Room};
use super::prefs_lists::{Page, Side, SideMark, Style};
use super::profile_picks::{MARK, WELL};

const TAB_Y: f32 = 32.0;
const TAB_H: f32 = 48.0;
const TAB_LEAST: f32 = 55.0;
const TAB_GAP: f32 = 1.0;
/// What a section's name leaves on its two sides, together.
const TAB_ROOM: f32 = 13.0;
/// What is left around a page.
const MARGIN: f32 = 20.0;
/// The question mark in the corner, and how far its middle is from the bottom of the window.
const HELP: f32 = 24.0;
const HELP_UP: f32 = 32.0;
/// The same where what there is to list is what was added.
const HELP_LOW: f32 = 27.0;

/// In a form: from the names to the controls, how tall these are and how far apart.
const AXIS: f32 = 7.0;
const CONTROL_H: f32 = 24.0;
const CONTROL_GAP: f32 = 9.0;
const CHECK_GAP: f32 = 6.0;
/// Between checkboxes when one of them has something else on its line.
const JOINED_GAP: f32 = 4.0;
/// Between two groups, and between two that are near each other.
const GROUP_GAP: f32 = 22.0;
const NEAR_GAP: f32 = 14.0;
/// Where a checkbox's words start, and its note; from its words to what is on their line.
const CHECK_WORDS: f32 = 22.0;
const BESIDE: f32 = 8.0;
const NOTE_IN: f32 = 18.0;
const NOTE_LINE: f32 = 14.0;
const NOTE_WIDE: f32 = 340.0;
/// One that fits a line this wide is on it.
const NOTE_LONG: f32 = 430.0;
/// A line of what is only told, under the rows.
const TABLE_LINE: f32 = 16.0;
/// The narrowest and widest the pop-ups of a form are, where they are all as wide as one another;
/// the widest one is that is as wide as its words; and the most the names take.
const POPUP_LEAST: f32 = 335.0;
const POPUP_MOST: f32 = 360.0;
const FIELD_WIDE: f32 = 240.0;
const NAMES_MOST: f32 = 430.0;
/// What the symbol before a pop-up's words takes.
pub(super) const GLYPH_ROOM: f32 = 20.0;
/// Where one under another, how far the buttons are past the longest words, and how tall they are.
const COLUMN_GAP: f32 = 20.0;
const COLUMN_BUTTON: (f32, f32) = (68.0, 20.0);
/// The least two pop-ups are, whose words may be of any length.
const LONG_POPUP: f32 = 282.0;

/// The panel of pages beside the one shown: from it to the page, and what is left under both.
const SIDE_GAP: f32 = 10.0;
const SIDE_FOOT: f32 = 56.0;
const SIDE_LOW: f32 = 49.0;
const SIDE_HEAD: f32 = 22.0;
const SIDE_IN: f32 = 6.0;

/// The profiles: how tall the window is; where what is said over them starts, a line of it, and where
/// they are listed at the least and after more lines than usual; from the panel of the one shown to
/// that list and to its top; and the halves of that panel, on its upper edge.
const PROFILES: f32 = 478.0;
const OVER_Y: f32 = 21.0;
const OVER_LINE: f32 = 16.0;
const OVER_LIST: (f32, f32) = (72.0, 18.0);
const PROFILE_IN: (f32, f32) = (21.0, 10.0);
const PROFILES_FOOT: f32 = 48.0;
const HALF: (f32, f32) = (24.0, 11.0);
/// What a name leaves around it on its half, and where cards start under them.
const HALF_ROOM: f32 = 25.0;
const UNDER_HALVES: f32 = 16.0;
/// The controls of a profile are all as wide, and are further from its marks than from one another.
const PROFILE_WIDE: f32 = 236.0;
const MARKS_GAP: f32 = 13.0;

/// Cards: their column and their rows, and the row of Sonari itself.
const COLUMN: f32 = 680.0;
const ROW_H: f32 = 40.0;
const UPDATE_H: f32 = 84.0;
/// What the chevron of a row that opens a page takes at its end.
const LEAD: f32 = 18.0;

/// The card of the passwords: its width, and how far in its words are.
const NOTICE_W: f32 = 520.0;
const NOTICE_WORDS: f32 = 46.0;

/// How wide the panel beside the page is, how tall what is listed in it, and its mark.
pub(super) fn side_measures(side: &Side) -> (f32, f32, f32) {
    if side.items.iter().any(|item| matches!(item.mark, SideMark::Topic(_))) {
        (257.0, 39.0, 28.0)
    } else if is_of_profiles(side) {
        (210.0, 32.0, 14.0)
    } else {
        (205.0, 40.0, 28.0)
    }
}

/// Whether what is listed are the profiles, by their symbols alone.
pub(super) fn is_of_profiles(side: &Side) -> bool {
    side.items.iter().any(|item| matches!(item.mark, SideMark::Profile(..)))
}

/// Whether the panel is of the extensions, which goes a little further down.
fn is_low(side: &Side) -> bool {
    side.items.iter().any(|item| item.mark == SideMark::Add)
}

/// How tall the window is for `page`, in DIPs: as Safari's, a form is seen whole, and what scrolls
/// is always as tall.
pub(super) fn wanted(text: &mut TextEngine, page: &Page, t: &SonariStrings, s: f32) -> f32 {
    if page.side.as_ref().is_some_and(is_of_profiles) {
        return PROFILES;
    }
    if page.side.is_some() || page.list.is_some() || page.style == Style::Cards && page.title == t.settings_search {
        return TALL;
    }
    let state = ListState::default();
    let shape = Shape { scroll: 0.0, side_scroll: 0.0, inside: false, searching: false, state: &state, undo: false, end: 0.0 };
    let area = RectF::new(0.0, 0.0, (WIDTH * s).round(), (TALL * s).round());
    let tall = CHROME + (lay_out(text, area, s, page, &shape, t).height / s).ceil();
    if page.style == Style::Cards { tall.min(TALL) } else { tall }
}

/// Lays out the row of sections and `page` in `area`, the whole window.
pub(super) fn lay_out(text: &mut TextEngine, area: RectF, s: f32, page: &Page, shape: &Shape<'_>, t: &SonariStrings) -> PrefsGeom {
    let px = |v: f32| (v * s).round();
    let mut g = PrefsGeom { form: page.style != Style::Cards, scrolled: shape.scroll, ..PrefsGeom::default() };
    place_tabs(text, &mut g, area, s, shape, t);
    let top = area.y + px(CHROME);
    let mut content = RectF::new(area.x, top, area.width, (area.bottom() - top).max(0.0));
    if !page.help.is_empty() {
        let side = px(HELP);
        let up = match &page.side {
            Some(side) if is_of_profiles(side) => HELP,
            Some(side) if is_low(side) => HELP_LOW,
            _ => HELP_UP,
        };
        g.help = Some(RectF::new(area.right() - px(MARGIN) - side, (area.bottom() - px(up) - side * 0.5).round(), side, side));
    }
    if let Some(side) = &page.side {
        let of_profiles = is_of_profiles(side);
        let mut above = MARGIN;
        if of_profiles {
            let size = px(Typography::BODY);
            let mut y = top + px(OVER_Y);
            let wide = area.width - px(MARGIN) * 2.0;
            for words in wrap(&page.over, wide, 4, &mut |line| text.measure_width(line, FontFace::Regular, size)) {
                g.over.push((words, RectF::new(area.x + px(MARGIN), y, wide, px(OVER_LINE))));
                y += px(OVER_LINE);
            }
            above = OVER_LIST.0.max(OVER_Y + g.over.len() as f32 * OVER_LINE + OVER_LIST.1);
        }
        let rect = place_side(&mut g, side, content, above, shape.side_scroll, s);
        let (gap, lower) = if of_profiles { PROFILE_IN } else { (SIDE_GAP, 0.0) };
        let x = rect.right() + px(gap);
        content = RectF::new(x, rect.y + px(lower), (area.right() - px(MARGIN) - x).max(0.0), (rect.height - px(lower)).max(0.0));
        g.panel = Some(content);
        place_halves(text, &mut g, page, content, s);
        if !g.halves.is_empty() && page.style == Style::Cards {
            // What goes up is not seen behind them.
            let edge = s.round().max(1.0);
            content = RectF::new(content.x, content.y + px(UNDER_HALVES), content.width, (content.height - px(UNDER_HALVES) - edge).max(0.0));
        }
    }
    g.content = content;
    match page.style {
        Style::Form => place_form(text, &mut g, page, shape.scroll, s, t),
        Style::Intro => place_intro(text, &mut g, page, shape.scroll, s),
        Style::Notice => place_notice(text, &mut g, page, shape.scroll, s),
        Style::Explore => place_explore(text, &mut g, page, shape.scroll, s, t),
        Style::Boxed => super::prefs_sites::place(text, &mut g, page, shape, s, t),
        Style::Cards => place_cards(text, &mut g, page, shape, s, t),
    }
    g
}

fn place_tabs(text: &mut TextEngine, g: &mut PrefsGeom, area: RectF, s: f32, shape: &Shape<'_>, t: &SonariStrings) {
    let end = area.right() - (shape.end * s).round();
    g.bar = RectF::new(area.x, area.y, area.width, (BAR_H * s).round());
    g.search = if shape.searching {
        RectF::new((end - 190.0 * s).round(), (area.y + 4.0 * s).round(), (180.0 * s).round(), (24.0 * s).round())
    } else {
        let side = (24.0 * s).round();
        RectF::new((end - 10.0 * s).round() - side, (area.y + 4.0 * s).round(), side, side)
    };
    let size = (Typography::FOOTNOTE * s).round();
    let widths: Vec<f32> = Pane::ALL.iter().map(|pane| text.measure_width(pane.label(t), FontFace::Regular, size)).collect();
    let gap = (TAB_GAP * s).round();
    let least = TAB_LEAST * s;
    let all = |room: f32| widths.iter().map(|w| (w + room).max(least).round() + gap).sum::<f32>() - gap;
    // Long names leave less beside them, for all the sections to be there.
    let mut room = TAB_ROOM * s;
    while all(room) > area.width - 16.0 * s && room > 2.0 * s {
        room -= s * 0.5;
    }
    let mut x = (area.x + (area.width - all(room)) * 0.5).round();
    for (pane, w) in Pane::ALL.into_iter().zip(&widths) {
        let w = (w + room).max(least).round();
        g.panes.push((pane, RectF::new(x, (area.y + TAB_Y * s).round(), w, (TAB_H * s).round())));
        x += w + gap;
    }
}

/// The names of the halves of `panel`, side by side over its upper edge.
fn place_halves(text: &mut TextEngine, g: &mut PrefsGeom, page: &Page, panel: RectF, s: f32) {
    let px = |v: f32| (v * s).round();
    let size = px(Typography::BODY);
    let wide: Vec<f32> = page.halves.iter().map(|(name, _)| (text.measure_width(name, FontFace::Regular, size) + HALF_ROOM * s).round()).collect();
    let mut x = (panel.center_x() - wide.iter().sum::<f32>() * 0.5).round();
    for w in wide {
        g.halves.push(RectF::new(x, panel.y - px(HALF.1), w, px(HALF.0)));
        x += w;
    }
}

/// Places the panel of pages `above` DIPs down, and says where it is.
fn place_side(g: &mut PrefsGeom, side: &Side, content: RectF, above: f32, scroll: f32, s: f32) -> RectF {
    let px = |v: f32| (v * s).round();
    let (wide, row, _) = side_measures(side);
    let of_profiles = is_of_profiles(side);
    let foot = if of_profiles { PROFILES_FOOT } else if is_low(side) { SIDE_LOW } else { SIDE_FOOT };
    let rect = RectF::new(content.x + px(MARGIN), content.y + px(above), px(wide), (content.height - px(above) - px(foot)).max(0.0));
    let mut at = SideGeom { rect, scrolled: scroll, ..SideGeom::default() };
    // A name is by the edge of the panel, as in Safari's; a line keeps from it.
    let named = side.items.first().is_some_and(|item| !item.head.is_empty());
    let mut y = rect.y + if named { 0.0 } else { px(SIDE_IN) } - scroll;
    for (n, item) in side.items.iter().enumerate() {
        if !item.head.is_empty() {
            if n > 0 {
                y += px(8.0);
            }
            at.heads.push((n, RectF::new(rect.x + px(14.0), y, rect.width - px(24.0), px(SIDE_HEAD))));
            y += px(SIDE_HEAD);
        }
        at.items.push((n, RectF::new(rect.x + px(SIDE_IN), y, rect.width - px(SIDE_IN) * 2.0, px(row))));
        y += px(row);
    }
    at.height = y + px(SIDE_IN) + scroll - rect.y;
    if side.adds || side.removes {
        // One button in two, with a line between them.
        let (w, h) = (px(30.0), px(24.0));
        let y = rect.bottom() + px(12.0);
        at.add = Some(RectF::new(rect.x, y, w, h));
        at.remove = Some(RectF::new(rect.x + w + s.round().max(1.0), y, w, h));
    }
    g.side = Some(at);
    rect
}

/// What is said before a row of a form: its name, or its group's when it is the first checkbox.
fn name_of(row: &Row, title: &str, first: bool) -> Option<String> {
    let name = match row.control {
        Control::Toggle(_) if !first => "",
        Control::Toggle(_) => title,
        _ if row.joined => "",
        _ => row.label.as_str(),
    };
    let name = name.trim_end_matches([':', '\u{a0}', ' ']);
    (!name.is_empty()).then(|| name.to_string())
}

/// What the button of a form's row that opens a page says.
pub(super) fn open_caption<'a>(row: &'a Row, t: &'a SonariStrings) -> Option<&'a str> {
    let (_, said) = row.page.as_ref()?;
    Some(if said.is_empty() { t.list_edit } else { said })
}

/// A row that only opens a page has its name where the words of the checkboxes over it are.
fn is_plain_opener(page: &Page, row: &Row) -> bool {
    page.columns && row.page.is_some() && matches!(row.control, Control::Info(_))
}

/// A form is laid out from its axis, as if the first control were at 0, and then put in the middle.
fn place_form(text: &mut TextEngine, g: &mut PrefsGeom, page: &Page, scroll: f32, s: f32, t: &SonariStrings) {
    let px = |v: f32| (v * s).round();
    let (body, small) = (px(Typography::BODY), px(Typography::FOOTNOTE));
    let content = g.content;
    let rows = || page.groups.iter().filter(|group| !group.foot).flat_map(|group| group.rows.iter().enumerate().map(move |(n, row)| (group, n, row)));
    // The names, all ending at the same place.
    let mut names = 0.0f32;
    for (group, n, row) in rows().filter(|(_, _, row)| !is_plain_opener(page, row)) {
        if let Some(name) = name_of(row, &group.title, n == 0) {
            names = names.max(text.measure_width(&fill(t.form_label, &[&name]), FontFace::Regular, body));
        }
    }
    for (keys, _) in page.groups.iter().flat_map(|group| &group.table) {
        names = names.max(text.measure_width(&fill(t.form_label, &[keys]), FontFace::Regular, small));
    }
    let names = names.ceil().min(NAMES_MOST * s);
    let room = content.width - px(MARGIN) * 2.0 - names - px(AXIS);
    let popup_w = |text: &mut TextEngine, row: &Row| control_width(text, &row.control, s) + if row.glyph.is_some() { GLYPH_ROOM * s } else { 0.0 };
    let even = rows().filter(|(_, _, row)| matches!(row.control, Control::Choice(..))).map(|(_, _, row)| popup_w(text, row)).fold(0.0f32, f32::max);
    let of_profile = !page.halves.is_empty();
    let even = match page.even {
        true if of_profile => PROFILE_WIDE * s,
        true => even.clamp(POPUP_LEAST * s, POPUP_MOST * s),
        false => FIELD_WIDE * s,
    };
    let even = even.round().min(room);
    let caption_w = |text: &mut TextEngine, words: &str| (text.measure_width(words, FontFace::Regular, body) + 24.0 * s).round();
    let words_w = |text: &mut TextEngine, words: &str| text.measure_width(words, FontFace::Regular, body).ceil() + 2.0;
    // Where the buttons one under another are: past the longest words before them.
    let column = page.columns.then(|| {
        let longest = rows().filter(|(_, _, row)| row.page.is_some()).map(|(_, _, row)| words_w(text, &row.label)).fold(0.0f32, f32::max);
        (px(CHECK_WORDS) + longest + px(COLUMN_GAP)).round()
    });
    let notes = |text: &mut TextEngine, note: &str, most: f32| {
        let mut measure = |line: &str| text.measure_width(line, FontFace::Regular, small);
        let whole = measure(note);
        let wide = if !page.even && whole <= (NOTE_LONG * s).min(most) { whole + 1.0 } else { (NOTE_WIDE * s).min(most) };
        wrap(note, wide, 5, &mut measure)
    };

    let first = content.y + px(MARGIN + page.top) - scroll;
    let (mut y, mut wide) = (first, 0.0f32);
    // What the last thing placed was, for how far the next one goes from it: a checkbox, with
    // something else on its line; and where that line is and ends.
    let mut last: Option<(bool, bool)> = None;
    let mut after_marks = false;
    let (mut line_y, mut line_h, mut line_end) = (first, 0.0f32, 0.0f32);
    for group in page.groups.iter().filter(|group| !group.foot) {
        for (n, row) in group.rows.iter().enumerate() {
            let check = matches!(row.control, Control::Toggle(_));
            let opener = is_plain_opener(page, row);
            let open = open_caption(row, t).map(str::to_string);
            let next_joins = group.rows.get(n + 1).is_some_and(|next| next.joined);
            let tall = match row.control {
                Control::Toggle(_) if open.is_none() && !next_joins => px(CHECK),
                Control::Pictures(..) => px(70.0),
                Control::Symbols(_) => px(MARK),
                Control::Tints(_) => px(WELL.1),
                _ => px(CONTROL_H),
            };
            let marks = matches!(row.control, Control::Symbols(_) | Control::Tints(_));
            if row.joined {
                let w = match row.control {
                    Control::Choice(..) => popup_w(text, row),
                    _ => control_width(text, &row.control, s),
                };
                let w = w.round().min((room - line_end - px(BESIDE)).max(px(CONTROL_H)));
                let control = RectF::new((line_end + px(BESIDE)).round(), (line_y + (line_h - px(CONTROL_H)) * 0.5).round(), w, px(CONTROL_H));
                line_end = control.right();
                wide = wide.max(line_end);
                g.rows.push(RowGeom { key: row.key, rect: control, control, label: RectF::default(), open: None });
                continue;
            }
            if let Some((was_check, was_joined)) = last {
                y += px(match (n, group.near) {
                    (0, true) => NEAR_GAP,
                    (0, false) => GROUP_GAP,
                    _ if marks || after_marks => MARKS_GAP,
                    _ if page.columns => CHECK_GAP,
                    _ if !check || !was_check => if check { CHECK_GAP } else { CONTROL_GAP },
                    _ if was_joined || tall > px(CHECK) => JOINED_GAP,
                    _ => CHECK_GAP,
                });
            }
            if let Some(name) = name_of(row, &group.title, n == 0).filter(|_| !opener) {
                let at = match row.control {
                    Control::Pictures(..) => RectF::new(-names, y + px(12.0), names, px(CONTROL_H)),
                    _ => RectF::new(-names, y, names, tall),
                };
                g.words.push((fill(t.form_label, &[&name]), at, Ink::Name));
            }
            let open_w = open.as_ref().map_or(0.0, |caption| if page.columns { px(COLUMN_BUTTON.0).max(text.measure_width(caption, FontFace::Regular, small) + 24.0 * s).round() } else { caption_w(text, caption) });
            let (control, label) = match &row.control {
                Control::Info(_) if opener => {
                    let own = words_w(text, &row.label);
                    (RectF::new(0.0, y, 0.0, tall), RectF::new(px(CHECK_WORDS), y, own.min(column.unwrap_or(room) - px(CHECK_WORDS) - px(BESIDE)), tall))
                }
                Control::Toggle(_) => {
                    let side = px(CHECK);
                    let after = if open_w > 0.0 { open_w + px(BESIDE) } else { 0.0 };
                    let own = words_w(text, &row.label).min(room - px(CHECK_WORDS) - after);
                    (RectF::new(0.0, (y + (tall - side) * 0.5).round(), side, side), RectF::new(px(CHECK_WORDS), y, own, tall))
                }
                Control::Text => (RectF::new(0.0, y, even, tall), RectF::default()),
                Control::Choice(..) => {
                    let least = if matches!(row.key, Key::StyleSheet | Key::UserAgent) { LONG_POPUP * s } else { 0.0 };
                    let w = if page.even { even } else { popup_w(text, row).max(least).round().min(room) };
                    (RectF::new(0.0, y, w, tall), RectF::default())
                }
                Control::Info(_) => (RectF::new(0.0, y, 0.0, tall), RectF::default()),
                other => (RectF::new(0.0, y, control_width(text, other, s).round().min(room), tall), RectF::default()),
            };
            let mut end = control.right().max(label.right());
            let open = open.map(|_| {
                let h = if page.columns { px(COLUMN_BUTTON.1) } else { px(CONTROL_H) };
                let x = match column {
                    Some(x) => x.min(room - open_w),
                    None if check => end + px(BESIDE),
                    None => 0.0,
                };
                RectF::new(x.round(), (y + (tall - h) * 0.5).round(), open_w, h)
            });
            end = end.max(open.map_or(0.0, |open| open.right()));
            wide = wide.max(end);
            (line_y, line_h, line_end) = (y, tall, end);
            g.rows.push(RowGeom { key: row.key, rect: RectF::new(0.0, y, end, tall), control, label, open });
            y += tall;
            if !row.note.is_empty() {
                y += px(if check { 6.0 } else { 3.0 });
                let x = if check { px(NOTE_IN) } else { 0.0 };
                for words in notes(text, &row.note, room - x) {
                    let w = text.measure_width(&words, FontFace::Regular, small).ceil() + 2.0;
                    wide = wide.max(x + w);
                    g.words.push((words, RectF::new(x, y, w, px(NOTE_LINE)), Ink::Note));
                    y += px(NOTE_LINE);
                }
                y += px(1.0);
            }
            last = Some((check, tall > px(CHECK)));
            after_marks = marks;
        }
        if !group.note.is_empty() {
            y += px(8.0);
            for words in notes(text, &group.note, room) {
                let w = text.measure_width(&words, FontFace::Regular, small).ceil() + 2.0;
                wide = wide.max(w);
                g.words.push((words, RectF::new(0.0, y, w, px(NOTE_LINE)), Ink::Note));
                y += px(NOTE_LINE);
            }
        }
        if !group.table.is_empty() {
            y += px(5.0);
        }
        for (keys, does) in &group.table {
            let w = (text.measure_width(does, FontFace::Regular, small).ceil() + 2.0).min(room);
            wide = wide.max(w);
            g.words.push((fill(t.form_label, &[keys]), RectF::new(-names, y, names, px(TABLE_LINE)), Ink::Keys));
            g.words.push((does.clone(), RectF::new(0.0, y, w, px(TABLE_LINE)), Ink::Small));
            y += px(TABLE_LINE);
        }
    }
    // Names, axis and controls, all of them in the middle.
    let left = (content.x + (content.width - names - px(AXIS) - wide) * 0.5 + names + px(AXIS)).round();
    for (_, rect, ink) in &mut g.words {
        rect.x += if matches!(ink, Ink::Name | Ink::Keys) { left - px(AXIS) } else { left };
    }
    for row in &mut g.rows {
        for rect in [&mut row.rect, &mut row.control, &mut row.label].into_iter().chain(row.open.as_mut()) {
            rect.x += left;
        }
    }
    let foot: Vec<&Row> = page.groups.iter().filter(|group| group.foot).flat_map(|group| &group.rows).collect();
    if !foot.is_empty() {
        y += px(GROUP_GAP);
        // The first on the left; the others go up to the question mark, which is on their line.
        if let Some(help) = &mut g.help {
            help.y = y;
        }
        let mut right = g.help.map_or(content.right() - px(MARGIN), |help| help.x - px(12.0));
        let mut placed = Vec::new();
        for (n, row) in foot.iter().enumerate().rev() {
            let w = control_width(text, &row.control, s).round();
            let control = RectF::new(if n == 0 { content.x + px(MARGIN) } else { right - w }, y, w, px(CONTROL_H));
            right = control.x - px(10.0);
            placed.push(RowGeom { key: row.key, rect: control, control, label: RectF::default(), open: None });
        }
        g.rows.extend(placed.into_iter().rev());
        y += px(CONTROL_H);
    }
    g.height = y + scroll - content.y + px(if of_profile { MARGIN * 0.5 } else { MARGIN });
}

/// Three marks over a few words and a button, all in the middle.
fn place_intro(text: &mut TextEngine, g: &mut PrefsGeom, page: &Page, scroll: f32, s: f32) {
    let px = |v: f32| (v * s).round();
    let small = px(Typography::FOOTNOTE);
    let content = g.content;
    let wide = px(502.0).min(content.width - px(MARGIN) * 2.0);
    let x = (content.center_x() - wide * 0.5).round();
    let mut y = content.y - scroll;
    let mark = px(42.0);
    for n in 0..3 {
        let cx = content.center_x() + (n as f32 - 1.0) * 60.0 * s;
        g.marks.push(RectF::new((cx - mark * 0.5).round(), y + px(21.0), mark, mark));
    }
    y += px(76.0);
    for words in wrap(&page.about, wide, 12, &mut |t| text.measure_width(t, FontFace::Regular, small)) {
        g.words.push((words, RectF::new(x, y, wide, px(NOTE_LINE)), Ink::Note));
        y += px(NOTE_LINE);
    }
    y += px(12.0);
    for row in page.groups.iter().flat_map(|group| &group.rows) {
        let w = control_width(text, &row.control, s).round();
        let control = RectF::new((content.center_x() - w * 0.5).round(), y, w, px(CONTROL_H));
        g.rows.push(RowGeom { key: row.key, rect: control, control, label: RectF::default(), open: None });
        y += px(CONTROL_H);
    }
    g.height = y + scroll - content.y + px(MARGIN);
}

/// One card with a mark, a title, what it is about and a button under a line.
fn place_notice(text: &mut TextEngine, g: &mut PrefsGeom, page: &Page, scroll: f32, s: f32) {
    let px = |v: f32| (v * s).round();
    let small = px(Typography::FOOTNOTE);
    let content = g.content;
    let w = px(NOTICE_W).min(content.width - px(MARGIN) * 2.0);
    let x = (content.center_x() - w * 0.5).round();
    let top = content.y + px(MARGIN) - scroll;
    g.marks.push(RectF::new(x + px(10.0), top + px(19.0), px(26.0), px(26.0)));
    let (left, end) = (x + px(NOTICE_WORDS), x + w - px(10.0));
    let mut y = top + px(14.0);
    g.words.push((page.title.clone(), RectF::new(left, y, end - left, px(17.0)), Ink::Title));
    y += px(18.0);
    for words in wrap(&page.about, px(440.0).min(end - left), 6, &mut |t| text.measure_width(t, FontFace::Regular, small)) {
        g.words.push((words, RectF::new(left, y, end - left, px(NOTE_LINE)), Ink::Note));
        y += px(NOTE_LINE);
    }
    y += px(12.0);
    g.line = Some(RectF::new(left, y, end - left, s.round().max(1.0)));
    y += px(9.0);
    let mut right = end;
    for row in page.groups.iter().flat_map(|group| &group.rows) {
        let wide = control_width(text, &row.control, s).round();
        let control = RectF::new(right - wide, y, wide, px(CONTROL_H));
        right = control.x - px(BESIDE);
        g.rows.push(RowGeom { key: row.key, rect: control, control, label: RectF::default(), open: None });
    }
    y += px(CONTROL_H) + px(10.0);
    g.cards.push(RectF::new(x, top, w, y - top));
    g.height = y + scroll - content.y + px(MARGIN);
}

/// What there is to say low in the middle of the panel, the button for it, and under it the other
/// ways to the same, side by side.
fn place_explore(text: &mut TextEngine, g: &mut PrefsGeom, page: &Page, scroll: f32, s: f32, t: &SonariStrings) {
    let px = |v: f32| (v * s).round();
    let (big, body, small) = (px(super::prefs_form::BIG), px(Typography::BODY), px(Typography::FOOTNOTE));
    let content = g.content;
    let centre = content.center_x();
    let inner = content.width - px(MARGIN) * 2.0;
    let rows: Vec<&Row> = page.groups.iter().flat_map(|group| &group.rows).collect();
    let Some((main, others)) = rows.split_first() else {
        return;
    };
    // The others, as many on a line as there is room for.
    let gap = px(BESIDE);
    let mut lines: Vec<(f32, Vec<(&Row, f32)>)> = Vec::new();
    for &row in others {
        let caption = open_caption(row, t).unwrap_or_else(|| super::prefs::control_text(row));
        let w = (text.measure_width(caption, FontFace::Regular, body) + 24.0 * s).round();
        match lines.last_mut() {
            Some((wide, line)) if *wide + gap + w <= inner => {
                *wide += gap + w;
                line.push((row, w));
            }
            _ => lines.push((w, vec![(row, w)])),
        }
    }
    let wide = px(270.0).min(inner);
    let said = wrap(&page.about, wide, 7, &mut |t| text.measure_width(t, FontFace::Regular, big));
    let note = page.groups.first().map_or("", |group| group.note.as_str());
    let notes = wrap(note, px(560.0).min(inner), 3, &mut |t| text.measure_width(t, FontFace::Regular, small));

    // Where Safari has it, or as much higher as what is under it asks for.
    let under = px(12.0) + notes.len() as f32 * px(NOTE_LINE) + px(12.0) + lines.len() as f32 * px(CONTROL_H + CONTROL_GAP);
    let tall = said.len() as f32 * px(20.5) + px(36.0 + 28.0) + under;
    let mut y = content.y + px(236.0).min(content.height - tall - px(6.0)).max(px(MARGIN)) - scroll;
    let x = (centre - wide * 0.5).round();
    for words in said {
        g.words.push((words, RectF::new(x, y, wide, px(20.5)), Ink::Big));
        y += px(20.5);
    }
    y += px(36.0);
    let w = (control_width(text, &main.control, s) + 28.0 * s).round();
    let control = RectF::new((centre - w * 0.5).round(), y, w, px(28.0));
    g.rows.push(RowGeom { key: main.key, rect: control, control, label: RectF::default(), open: None });
    y += px(28.0 + 12.0);
    for words in notes {
        g.words.push((words, RectF::new(content.x + px(MARGIN), y, inner, px(NOTE_LINE)), Ink::Centred));
        y += px(NOTE_LINE);
    }
    y += px(12.0);
    for (wide, line) in lines {
        let mut x = (centre - wide * 0.5).round();
        for (row, w) in line {
            let button = RectF::new(x, y, w, px(CONTROL_H));
            let opens = row.page.is_some();
            let control = if opens { RectF::new(x, y, 0.0, px(CONTROL_H)) } else { button };
            g.rows.push(RowGeom { key: row.key, rect: button, control, label: RectF::default(), open: opens.then_some(button) });
            x += w + gap;
        }
        y += px(CONTROL_H + CONTROL_GAP);
    }
    g.height = y + scroll - content.y;
}

fn place_cards(text: &mut TextEngine, g: &mut PrefsGeom, page: &Page, shape: &Shape<'_>, s: f32, t: &SonariStrings) {
    let px = |v: f32| (v * s).round();
    let (body, small) = (px(Typography::BODY), px(Typography::FOOTNOTE));
    let content = g.content;
    let column = px(COLUMN).min(content.width - px(MARGIN) * 2.0);
    // On a half of a panel, that is the name it has.
    let halved = !page.halves.is_empty();
    let beside = page.side.is_some() && !halved;
    let left = (content.x + (content.width - column) * 0.5).round();
    let mut y = content.y + px(if beside || halved { 14.0 } else { MARGIN }) - shape.scroll;
    if beside || shape.inside {
        let mut x = left + px(4.0);
        let side = px(26.0);
        let line = RectF::new(x, y, column - px(8.0), px(28.0));
        let square = |x: f32| RectF::new(x.round(), (line.center_y() - side * 0.5).round(), side, side);
        if shape.inside {
            g.up = Some(square(x - px(4.0)));
            x += side + px(4.0);
        }
        if page.mark.is_some() {
            g.mark = Some(square(x));
            x += side + px(10.0);
        }
        g.heading = Some(RectF::new(x, line.y, line.right() - x, line.height));
        y = line.bottom() + px(6.0);
        for words in wrap(&page.about, column - px(8.0), 6, &mut |t| text.measure_width(t, FontFace::Regular, body)) {
            g.words.push((words, RectF::new(left + px(4.0), y, column - px(8.0), px(17.0)), Ink::About));
            y += px(17.0);
        }
        y += px(10.0);
    }
    // The choices of a site are one under another: all as wide as the widest, for their words to
    // start at the same place.
    let is_own = |row: &Row| matches!((row.key, &row.control), (Key::Own(_), Control::Choice(..)));
    let of_site = page.groups.iter().flat_map(|group| &group.rows).filter(|row| is_own(row)).map(|row| control_width(text, &row.control, s)).fold(0.0f32, f32::max);
    for group in &page.groups {
        if !group.title.is_empty() {
            g.words.push((group.title.clone(), RectF::new(left + px(4.0), y, column - px(8.0), px(20.0)), Ink::Title));
            y += px(25.0);
        }
        if !group.rows.is_empty() {
            let mut top = y;
            // Its controls stay under one another, whether or not each row opens a page.
            let lead = if group.rows.iter().any(|row| row.page.is_some()) { LEAD * s } else { 0.0 };
            for row in &group.rows {
                let notes = if row.note.is_empty() {
                    Vec::new()
                } else {
                    wrap(&row.note, column * 0.62, 3, &mut |t| text.measure_width(t, FontFace::Regular, small))
                };
                let tall = match row.control {
                    Control::Update { .. } => px(UPDATE_H),
                    Control::Pictures(..) => px(90.0),
                    _ => px(ROW_H) + notes.len() as f32 * px(NOTE_LINE),
                };
                let rect = RectF::new(left, top, column, tall);
                top += tall;
                let check = matches!(row.control, Control::Toggle(_));
                let wide = (if is_own(row) { of_site } else { control_width(text, &row.control, s) + if row.glyph.is_some() { GLYPH_ROOM * s } else { 0.0 } }).min(column * 0.66).round();
                let own_h = match row.control {
                    Control::Toggle(_) => px(CHECK),
                    Control::Update { .. } => px(28.0),
                    Control::Pictures(..) => px(70.0),
                    Control::Symbols(_) => px(MARK),
                    _ => px(CONTROL_H),
                };
                // The name is on the first line, with its note under it, both in the middle.
                let words_h = px(18.0) + notes.len() as f32 * px(NOTE_LINE);
                let line = (rect.center_y() - words_h * 0.5).round();
                let control = if check {
                    RectF::new(left + px(14.0), line + ((px(18.0) - own_h) * 0.5).round(), own_h, own_h)
                } else {
                    RectF::new((rect.right() - 14.0 * s - lead - wide).round(), (rect.center_y() - own_h * 0.5).round(), wide, own_h)
                };
                let x = if check { control.right() + px(9.0) } else { left + px(14.0) };
                let words_end = if check { rect.right() - px(14.0) - lead } else { control.x - px(10.0) };
                let mut under = line + px(18.0);
                for words in notes {
                    g.words.push((words, RectF::new(x, under, (words_end - x).max(4.0), px(NOTE_LINE)), Ink::Note));
                    under += px(NOTE_LINE);
                }
                let label = RectF::new(x, line, (words_end - x).max(4.0), px(18.0));
                g.rows.push(RowGeom { key: row.key, rect, control, label, open: None });
            }
            g.cards.push(RectF::new(left, y, column, top - y));
            y = top;
        }
        if !group.note.is_empty() {
            y += px(6.0);
            for words in wrap(&group.note, column - px(8.0), 5, &mut |t| text.measure_width(t, FontFace::Regular, small)) {
                g.words.push((words, RectF::new(left + px(4.0), y, column - px(8.0), px(15.0)), Ink::Note));
                y += px(15.0);
            }
        }
        // One with nothing in it says nothing.
        if !group.rows.is_empty() || !group.title.is_empty() || !group.note.is_empty() {
            y += px(16.0);
        }
    }
    if let Some(list) = &page.list {
        let room = Room { left, column, top: y, view: content, scale: s };
        let list = super::prefs_list::lay_out(text, list, shape.state, shape.undo, t, &room);
        y = list.bottom + px(4.0);
        g.list = Some(list);
    }
    g.height = y + shape.scroll - content.y + px(4.0);
}
