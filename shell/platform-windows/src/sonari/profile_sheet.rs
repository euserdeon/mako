//! The sheet a profile is made with: its name, its symbol, its colour and whose Favorites it shows,
//! laid out as Safari's, with the numbers measured on a Mac. The question itself is one of
//! `dialog.rs`; how it is asked and answered is in `sheets.rs`.

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::geom::{RectF, inflate};
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use mako_ui::widgets::text_field::{TextInputLook, draw_text_input};
use shell_core::SonariStrings;
use shell_core::i18n::fill;
use shell_core::sonari::library::{Library, TOP};
use shell_core::sonari::profiles::{self, Profiles, Symbol, Tint};
use shell_ui::{AnchorPlacement, WebIcon};

use super::dialog::{Answer, Ask, AskKind, Geom, Part, Sheet, Words};
use super::menus::{Action, Builder};
use super::prefs::index_of;
use super::prefs_form::{CHROME, written_palette};
use super::prefs_list::button_ink;
use super::prefs_places::Place;
use super::prefs_work::folder_names;
use super::profile_picks::{ON_LINE, Of, WELL, beside_on_line, line_cells, on_line};
use super::profile_work;
use super::scene::Scene;
use super::together::{Opening, Order};
use super::{Damage, SonariApp};
use crate::app_window::MakoAppWindow;

/// The panel with the shortest words, and what is around what is on it, in DIPs.
const WIDTH: f32 = 410.0;
const PAD: f32 = 20.0;
/// Where the names end at the least, from there to what they name, and what is left after that.
const NAMES: f32 = 116.0;
const AXIS: f32 = 8.0;
const AFTER: f32 = 50.0;
/// The field, the pop-up and the buttons.
const FIELD_W: f32 = 236.0;
const CONTROL_H: f32 = 24.0;
const FOLDER_W: f32 = 216.0;
const BUTTON_LEAST: f32 = 79.0;
/// How tall it is, and what is left under it in the window.
const HEIGHT: f32 = 265.0;
const UNDER: f32 = 14.0;
const RADIO: f32 = 16.0;

/// The profile being made, as it is on the sheet so far; its name is in the sheet's field.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct NewProfile {
    pub symbol: Symbol,
    pub tint: Tint,
    /// It shows the first profile's Favorites, from this folder of theirs.
    pub shares: bool,
    pub folder: u64,
    /// Those there are to choose from, with their names set in by how deep they are.
    pub folders: Vec<(u64, String)>,
}

impl NewProfile {
    /// One that looks like none of `all`.
    fn unlike(all: &Profiles, theirs: &Library) -> Self {
        let symbol = Symbol::ALL.into_iter().find(|&symbol| all.all().all(|p| p.symbol != symbol)).unwrap_or_default();
        // Never none of them: that is how the first one is told from the rest.
        let tint = Tint::ALL.into_iter().find(|&tint| tint != Tint::None && all.all().all(|p| p.tint != tint)).unwrap_or_default();
        Self { symbol, tint, shares: false, folder: TOP, folders: folder_names(theirs) }
    }

    /// What Tab goes through between the name and the buttons: of what is chosen one from, the one
    /// chosen.
    pub(super) fn stops(&self) -> Vec<Part> {
        let mut stops = vec![Part::Mark(index_of(&Symbol::ALL, self.symbol)), Part::MoreMarks, Part::Colour, Part::Share(self.shares)];
        if self.shares {
            stops.push(Part::Folder);
        }
        stops
    }

    /// `part` was clicked, or the space bar pressed on it, or it was chosen in its balloon: where the
    /// keyboard is after it. Balloons and menus are opened by whoever has the window.
    pub(super) fn take(&mut self, part: Part) -> Part {
        match part {
            Part::Mark(n) => self.symbol = Symbol::ALL.get(n).copied().unwrap_or(self.symbol),
            Part::Tint(n) => {
                self.tint = Tint::ALL.get(n).copied().unwrap_or(self.tint);
                return Part::Colour;
            }
            Part::Share(shares) => self.shares = shares,
            _ => {}
        }
        part
    }

    /// Where an arrow key goes from `part`, among those one is chosen from: `(across, down)`.
    pub(super) fn beside(&self, part: Part, (across, down): (isize, isize)) -> Option<Part> {
        match part {
            Part::Mark(n) if across != 0 => beside_on_line(self.symbol, n, across).map(Part::Mark),
            Part::Share(shares) => Some(across + down > 0).filter(|&to| to != shares).map(Part::Share),
            _ => None,
        }
    }

    /// What the pop-up of the folders says, and which of its rows that is.
    fn chosen_folder<'a>(&'a self, t: &'a SonariStrings) -> (&'a str, usize) {
        let at = self.folders.iter().position(|&(id, _)| id == self.folder);
        at.map_or((t.start_favorites, 0), |n| (self.folders[n].1.trim_start(), n + 1))
    }
}

/// The names down the left of the sheet, each with what it is of.
fn names(t: &SonariStrings) -> [String; 4] {
    [t.profile_name, t.profile_symbol, t.profile_tint, t.profile_favorites].map(|name| fill(t.form_label, &[&name]))
}

/// How tall a window has to be for the sheet not to be cut, in DIPs.
pub(super) const ROOM: f32 = CHROME + HEIGHT + UNDER;

/// Lays the sheet out over a page of `page_w` by `page_h` pixels.
pub(super) fn geometry(text: &mut TextEngine, words: &Words, new: &NewProfile, t: &SonariStrings, (page_w, page_h): (f32, f32), s: f32) -> Geom {
    let px = |v: f32| (v * s).round();
    let body = px(Typography::BODY);
    let mut wide = |said: &str| text.measure_width(said, FontFace::Regular, body);
    let longest = names(t).iter().map(|name| wide(name)).fold(0.0, f32::max);
    let start = px(NAMES).max(longest.ceil() + px(PAD)) + px(AXIS);
    let radios = [t.profile_favorites_new.to_string(), fill(t.form_label, &[&t.profile_favorites_existing])];
    let said = radios.iter().map(|words| wide(words)).fold(0.0, f32::max).ceil() + px(RADIO + 6.0);
    let edge = px(12.0);
    let width = px(WIDTH).max(start + (said + px(PAD)).max(px(FIELD_W + AFTER))).min(page_w - edge * 2.0);
    let height = px(HEIGHT);
    let x = ((page_w - width) * 0.5).round();
    // It hangs from the row of sections, while there is room.
    let y = px(CHROME).min(page_h - height - edge).max(edge);
    let left = x + start;
    let mut geom = Geom { panel: RectF::new(x, y, width, height), ..Geom::default() };
    let mut name = |middle: f32| geom.labels.push(RectF::new(x, y + middle - px(9.0), start - px(AXIS), px(18.0)));
    name(px(32.0));
    name(px(60.0));
    name(px(104.0));
    name(px(139.0));
    geom.fields.push(RectF::new(left, y + px(20.0), px(FIELD_W).min(x + width - px(PAD) - left), px(CONTROL_H)));

    let cells = line_cells(left, y + px(56.0), s);
    let marks = on_line(new.symbol).map(|symbol| Part::Mark(index_of(&Symbol::ALL, symbol)));
    geom.parts.extend(marks.into_iter().zip(cells));
    geom.parts.push((Part::MoreMarks, cells[ON_LINE]));
    geom.parts.push((Part::Colour, RectF::new(left, y + px(96.0), px(WELL.0), px(WELL.1))));
    for (n, said) in radios.iter().enumerate() {
        let wide = (px(RADIO + 6.0) + wide(said).ceil() + px(2.0)).min(x + width - px(PAD) - left);
        geom.parts.push((Part::Share(n == 1), RectF::new(left, y + px(129.0 + n as f32 * 24.0), wide, px(20.0))));
    }
    let folder = left + px(20.0);
    geom.parts.push((Part::Folder, RectF::new(folder, y + px(177.0), px(FOLDER_W).min(x + width - px(PAD) - folder), px(CONTROL_H))));

    let mut button = |caption: &str, right: f32| {
        let wide = px(BUTTON_LEAST).max(wide(caption).ceil() + px(24.0));
        RectF::new(right - wide, y + px(221.0), wide, px(CONTROL_H))
    };
    geom.primary = button(words.primary, x + width - px(PAD));
    geom.secondary = Some(button(words.secondary, geom.primary.x - px(12.0)));
    geom
}

impl Scene {
    /// Draws what is on the sheet. The veil and the glass are its layer's.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_new_profile(&mut self, canvas: &mut Canvas<'_>, words: &Words, sheet: &Sheet, geom: &Geom, t: &SonariStrings, palette: &Palette, s: f32) {
        let AskKind::Profile(new) = &sheet.ask.kind else {
            return;
        };
        let body = (Typography::BODY * s).round();
        let ink = with_alpha(palette.primary, 0.92);
        for (name, rect) in names(t).iter().zip(&geom.labels) {
            self.text.draw_text_right(canvas, name, *rect, FontFace::Regular, body, ink);
        }
        for (field, rect) in sheet.fields.iter().zip(&geom.fields) {
            let look = TextInputLook { focused: sheet.focus == Some(Part::Field(0)), radius_dip: 6.0, ..TextInputLook::default() };
            draw_text_input(canvas, &mut self.text, *rect, field, "", look, &written_palette(palette), s);
        }
        for &(part, rect) in &geom.parts {
            let over = sheet.hover == Some(part);
            let held = over && sheet.pressed == Some(part);
            let mut ring = (rect, (rect.height * 0.5).round());
            match part {
                Part::Mark(n) => {
                    let on = Symbol::ALL[n] == new.symbol;
                    self.draw_symbol(canvas, Symbol::ALL[n], rect, 0.11, on, over, held, palette, s);
                    if on {
                        ring = (inflate(rect, 4.0 * s), (rect.height * 0.5 + 4.0 * s).round());
                    }
                }
                Part::MoreMarks => self.draw_more(canvas, rect, over, held, palette, s),
                Part::Colour => self.draw_well(canvas, new.tint, rect, over, held, palette, s),
                Part::Share(shares) => {
                    let (x, y, radius) = (rect.x + RADIO * 0.5 * s, rect.center_y(), RADIO * 0.5 * s);
                    if shares == new.shares {
                        canvas.fill_circle(x, y, radius, if held { palette.blue_hover } else { palette.blue });
                        canvas.fill_circle(x, y, 2.8 * s, 0xFF_FFFFFF);
                    } else {
                        canvas.fill_circle(x, y, radius, with_alpha(palette.primary, if held { 0.24 } else { 0.13 }));
                    }
                    let said = if shares { fill(t.form_label, &[&t.profile_favorites_existing]) } else { t.profile_favorites_new.to_string() };
                    let from = rect.x + (RADIO + 6.0) * s;
                    self.text.draw_text_in_rect(canvas, &said, RectF::new(from, rect.y, rect.right() - from + s, rect.height), FontFace::Regular, body, ink);
                    ring = (RectF::new((x - radius).round(), (y - radius).round(), radius * 2.0, radius * 2.0), radius.round());
                }
                Part::Folder => {
                    let (caption, row) = new.chosen_folder(t);
                    self.draw_popup(canvas, rect, caption, true, !new.shares, over, held, palette, s);
                    let glyph = if row == 0 { WebIcon::Star } else { WebIcon::Folder };
                    let ink = with_alpha(palette.primary, if new.shares { 0.9 } else { 0.4 });
                    self.symbols.draw(canvas, glyph, (rect.x + 19.0 * s, rect.center_y()), ink, s);
                    ring.1 = (6.0 * s).round();
                }
                _ => {}
            }
            if sheet.focus == Some(part) {
                canvas.focus_ring(ring.0, ring.1, with_alpha(palette.blue, 0.6), s);
            }
        }
        let buttons = [(Part::Secondary, geom.secondary, words.secondary), (Part::Primary, Some(geom.primary), words.primary)];
        for (part, rect, caption) in buttons {
            let Some(rect) = rect else {
                continue;
            };
            let off = part == Part::Primary && sheet.missing().is_some();
            let over = sheet.hover == Some(part) && !off;
            // Off, the main one is as any other that is off.
            let (fill, ink) = button_ink(palette, part == Part::Primary && !off, off, over, over && sheet.pressed == Some(part));
            canvas.fill_rounded_rect(rect, (6.0 * s).round(), fill);
            self.text.draw_text_centered(canvas, caption, rect, FontFace::Regular, body, ink);
            if sheet.focus == Some(part) {
                canvas.focus_ring(rect, (6.0 * s).round(), with_alpha(palette.blue, 0.6), s);
            }
        }
    }
}

impl SonariApp {
    /// Asks what the profile to be made is like.
    pub(super) fn add_profile(&mut self, window: &mut MakoAppWindow) {
        self.commit_field(window);
        let Some(tab) = self.tabs.active_id().filter(|_| self.prefs.settings.profiles.others.len() + 1 < profiles::MOST) else {
            return;
        };
        let new = if self.profile == profiles::FIRST {
            NewProfile::unlike(&self.prefs.settings.profiles, &self.library)
        } else {
            NewProfile::unlike(&self.prefs.settings.profiles, &profile_work::first_library().unwrap_or_default())
        };
        self.sheets.retain(|sheet| !matches!(sheet.ask.kind, AskKind::Profile(_)));
        self.ask(window, Ask { request: 0, tab, url: String::new(), origin: String::new(), kind: AskKind::Profile(new), message: String::new() });
        self.damage.mark(Damage::Full);
    }

    /// Yes makes the profile, and goes to its page.
    pub(super) fn profile_answered(&mut self, window: &mut MakoAppWindow, new: &NewProfile, answer: &Answer) {
        self.damage.mark(Damage::Full);
        let Answer::Named { name, .. } = answer else {
            return;
        };
        let all = &mut self.prefs.settings.profiles;
        // What an older one left on this PC is not the new one's.
        all.last = profile_work::highest().max(all.last);
        let Some(id) = all.add(name, new.symbol, new.tint, new.shares) else {
            return;
        };
        if let Some(made) = all.get_mut(&id).filter(|_| new.shares) {
            made.start_folder = new.folder;
        }
        self.settings_changed(window);
        // A window of it opens, as in Safari, with its page behind it.
        self.go_to(Place::Profile(id.clone()));
        self.shared.order(Order::Open(Opening { profile: id, ..Opening::default() }));
    }

    /// `part` of the sheet in front was used, with the keyboard or not: the choice is taken, or the
    /// balloon of the symbols, that of the colours or the menu of the folders opened.
    pub(super) fn use_sheet_part(&mut self, n: usize, part: Part, keys: bool) {
        let Some(sheet) = self.sheets.get_mut(n) else {
            return;
        };
        if matches!(sheet.ask.kind, AskKind::App(_)) {
            sheet.focus = Some(part);
            return self.use_app_part(n, part);
        }
        let AskKind::Profile(new) = &mut sheet.ask.kind else {
            return;
        };
        if part == Part::Folder {
            if new.shares {
                sheet.focus = Some(part);
                self.open_sheet_folders(n);
            }
            return;
        }
        sheet.focus = Some(new.take(part));
        let (symbol, tint) = (index_of(&Symbol::ALL, new.symbol), index_of(&Tint::ALL, new.tint));
        self.list_dirty = true;
        self.mark_chrome();
        if let (Part::MoreMarks | Part::Colour, Some(from)) = (part, self.sheet_rect(part)) {
            let (of, chosen) = if part == Part::MoreMarks { (Of::Symbols, symbol) } else { (Of::Tints, tint) };
            self.open_picks(of, from, chosen, true, keys);
        }
    }

    /// Where `part` of the sheet in front is in the window.
    pub(super) fn sheet_rect(&self, part: Part) -> Option<RectF> {
        let (_, rect) = self.sheet_geom.as_ref()?.parts.iter().find(|(p, _)| *p == part)?;
        Some(RectF::new(rect.x + self.layout.page.x, rect.y + self.layout.page.y, rect.width, rect.height))
    }

    /// Opens the folders there are over the sheet's pop-up, that of now where it was.
    fn open_sheet_folders(&mut self, n: usize) {
        let Some(AskKind::Profile(new)) = self.sheets.get(n).map(|sheet| &sheet.ask.kind) else {
            return;
        };
        let Some(rect) = self.sheet_rect(Part::Folder) else {
            return;
        };
        let t = self.strings();
        let (_, chosen) = new.chosen_folder(t);
        let mut menu = Builder::default();
        menu.item_with(t.start_favorites, WebIcon::Star, None, Action::SheetFolder(0), chosen == 0, true);
        for (n, (_, name)) in new.folders.iter().enumerate() {
            menu.item_with(name, WebIcon::Folder, None, Action::SheetFolder(n + 1), chosen == n + 1, true);
        }
        self.pending_menu = Some(menu.pending(super::prefs_press::over(rect, chosen, true, self.scale), AnchorPlacement::Over));
    }

    /// Row `n` of that menu.
    pub(super) fn pick_sheet_folder(&mut self, n: usize) {
        let Some(at) = self.front_sheet() else {
            return;
        };
        if let AskKind::Profile(new) = &mut self.sheets[at].ask.kind {
            new.folder = n.checked_sub(1).and_then(|n| new.folders.get(n)).map_or(TOP, |(id, _)| *id);
        }
        self.list_dirty = true;
        self.mark_chrome();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;
    use std::time::Instant;

    fn new() -> NewProfile {
        NewProfile {
            symbol: Symbol::ALL[1],
            tint: Tint::ALL[2],
            shares: false,
            folder: TOP,
            folders: vec![(4, "Work".into()), (9, "\u{2003}Reports".into())],
        }
    }

    fn sheet(new: NewProfile) -> Sheet {
        let ask = Ask { request: 0, tab: 1, url: String::new(), origin: String::new(), kind: AskKind::Profile(new), message: String::new() };
        Sheet::new(ask, Instant::now())
    }

    fn typed(sheet: &mut Sheet, name: &str) {
        sheet.fields[0] = mako_ui::widgets::text_field::TextField::new(name, profiles::LONGEST);
    }

    #[test]
    fn a_profile_is_made_only_once_it_has_a_name() {
        let mut s = sheet(new());
        assert_eq!((s.focus, s.missing()), (Some(Part::Field(0)), Some(0)), "its name is typed first");
        assert_eq!((s.enter(), s.answer(Part::Primary), s.escape()), (None, None, Answer::Cancel));
        typed(&mut s, "   ");
        assert_eq!(s.enter(), None);
        typed(&mut s, "Work");
        assert_eq!(s.enter(), Some(Answer::Named { name: "Work".into(), address: String::new() }));
    }

    #[test]
    fn tab_goes_through_all_of_it_and_the_arrows_choose() {
        let mut s = sheet(new());
        let round = |s: &mut Sheet| {
            let first = s.focus;
            let mut seen = Vec::new();
            loop {
                s.cycle(false);
                seen.push(s.focus.unwrap());
                if s.focus == first {
                    return seen;
                }
            }
        };
        assert_eq!(round(&mut s), [Part::Mark(1), Part::MoreMarks, Part::Colour, Part::Share(false), Part::Secondary, Part::Field(0)]);
        typed(&mut s, "Work");
        let AskKind::Profile(new) = &mut s.ask.kind else { unreachable!() };
        assert_eq!(new.take(Part::MoreMarks), Part::MoreMarks);
        assert_eq!(new.take(Part::Share(true)), Part::Share(true));
        assert_eq!(round(&mut s), [Part::Mark(1), Part::MoreMarks, Part::Colour, Part::Share(true), Part::Folder, Part::Secondary, Part::Primary, Part::Field(0)]);

        let AskKind::Profile(new) = &mut s.ask.kind else { unreachable!() };
        assert_eq!((new.beside(Part::Mark(1), (1, 0)), new.beside(Part::Mark(1), (0, 1))), (Some(Part::Mark(2)), None));
        assert_eq!(new.beside(Part::Mark(0), (-1, 0)), None);
        assert_eq!(new.beside(Part::Mark(4), (1, 0)), None, "those not seen are not chosen unseen");
        assert_eq!((new.beside(Part::Share(false), (0, 1)), new.beside(Part::Share(true), (0, 1))), (Some(Part::Share(true)), None));
        // From the balloons, the keyboard goes back to what they came out of.
        assert_eq!((new.take(Part::Tint(5)), new.tint), (Part::Colour, Tint::ALL[5]));
        assert_eq!((new.take(Part::Mark(30)), new.symbol), (Part::Mark(30), Symbol::ALL[30]));
        assert_eq!(new.stops()[0], Part::Mark(30));
        assert_eq!(new.beside(Part::Mark(30), (-1, 0)), Some(Part::Mark(3)), "it is the last one on the line");
    }

    #[test]
    fn a_new_profile_looks_like_none_there_is() {
        let mut all = Profiles::default();
        for n in 0..profiles::MOST - 1 {
            let new = NewProfile::unlike(&all, &Library::default());
            assert!(all.all().all(|p| p.symbol != new.symbol), "{n}");
            assert!(new.tint != Tint::None && all.all().all(|p| p.tint != new.tint), "{n}");
            all.add("x", new.symbol, new.tint, false).unwrap();
        }
    }

    #[test]
    fn the_sheet_is_as_safaris_and_whole_in_every_language() {
        use crate::finder_fonts::Win32FontSource;
        use shell_ports::FontSourcePort;
        let mut text = TextEngine::from_system_fonts(&Win32FontSource.load_ui_fonts());
        for lang in Language::ALL {
            let t = sonari_strings_in(lang);
            for symbol in [Symbol::ALL[0], Symbol::ALL[30]] {
                for s in [1.0f32, 1.25, 1.5, 2.0] {
                    let new = NewProfile { symbol, ..new() };
                    let sheet = sheet(new.clone());
                    let words = super::super::dialog::words(t, &sheet.ask);
                    let (w, h) = (973.0 * s, ROOM * s);
                    let g = geometry(&mut text, &words, &new, t, (w, h), s);
                    assert!(g.panel.bottom() < h && g.panel.x > 0.0, "{lang:?} {s} {:?}", g.panel);
                    let all: Vec<(Part, RectF)> = g.parts.iter().copied().chain([(Part::Field(0), g.fields[0]), (Part::Primary, g.primary), (Part::Secondary, g.secondary.unwrap())]).collect();
                    for (n, &(part, a)) in all.iter().enumerate() {
                        assert!(a.x > g.panel.x && a.right() <= g.panel.right() - 19.0 * s && a.y > g.panel.y && a.bottom() < g.panel.bottom(), "{lang:?} {s} {part:?} {a:?} in {:?}", g.panel);
                        assert_eq!(g.part_at(a.center_x(), a.center_y()), Some(part));
                        for &(other, b) in &all[n + 1..] {
                            let apart = a.right() <= b.x || b.right() <= a.x || a.bottom() <= b.y || b.bottom() <= a.y;
                            assert!(apart, "{lang:?} {s} {part:?} over {other:?}");
                        }
                    }
                    for (name, rect) in names(t).iter().zip(&g.labels) {
                        assert!(text.measure_width(name, FontFace::Regular, (Typography::BODY * s).round()) <= rect.width, "{lang:?} {name}");
                        assert!(rect.right() < g.fields[0].x);
                    }
                }
            }
        }
        let t = sonari_strings_in(Language::PtBr);
        let sheet = sheet(new());
        let g = geometry(&mut text, &super::super::dialog::words(t, &sheet.ask), &new(), t, (973.0, 380.0), 1.0);
        let at = |part: Part| g.parts.iter().find(|(p, _)| *p == part).unwrap().1;
        let from = |r: RectF| (r.x - g.panel.x, r.y - g.panel.y, r.width, r.height);
        assert_eq!((g.panel.width, g.panel.height, g.panel.y), (410.0, 265.0, 88.0));
        assert_eq!(from(g.fields[0]), (124.0, 20.0, 236.0, 24.0));
        assert_eq!((at(Part::Mark(0)).center_x() - g.panel.x, at(Part::MoreMarks).center_x() - g.panel.x), (142.0, 342.0));
        assert_eq!(from(at(Part::Folder)), (144.0, 177.0, 216.0, 24.0));
        assert_eq!((g.primary.right() - g.panel.x, g.primary.y - g.panel.y), (390.0, 221.0));
    }
}
