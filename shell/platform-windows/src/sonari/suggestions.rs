//! The list under the Smart Search field while someone types, as Safari shows it: the Top Hit, what
//! was typed with the engine that would look for it, that engine's suggestions, then Bookmarks and
//! History. The line that Enter opens is lit from the start. It is drawn into a layer of its
//! own above the page, and the engine's suggestions are asked for off the window's thread.

use std::sync::mpsc::{Receiver, Sender, channel};

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::text::FontFace;
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use shell_core::i18n::fill;
use shell_core::sonari::display_address;
use shell_core::sonari::library::{Bookmark, Library};
use shell_core::sonari::settings::SearchEngine;
use shell_core::sonari::suggest::{
    SuggestionKind, parse_engine_suggestions, split_https, suggest,
};
use shell_core::{IconBitmap, SonariStrings};

use super::menu_look;
use super::scene::Scene;
use crate::app_window::AppWakeHandle;
use crate::pointer_rest::PointerRest;
use crate::web::{Answer, get};

/// The engine's suggestions for what was typed, asked for on a thread of their own.
pub(super) struct Fetcher {
    tx: Sender<(u64, Vec<String>)>,
    rx: Receiver<(u64, Vec<String>)>,
    wake: AppWakeHandle,
    asked: u64,
}

impl Fetcher {
    pub(super) fn new(wake: AppWakeHandle) -> Self {
        let (tx, rx) = channel();
        Self {
            tx,
            rx,
            wake,
            asked: 0,
        }
    }

    /// The window is another one now.
    pub(super) fn wakes(&mut self, wake: AppWakeHandle) {
        self.wake = wake;
    }

    /// Asks `engine` about `words`; any answer to an earlier question is thrown away.
    pub(super) fn ask(&mut self, engine: SearchEngine, words: &str) {
        self.asked += 1;
        let turn = self.asked;
        if words.trim().is_empty() {
            return;
        }
        let url = engine.suggest_url(words);
        let (tx, wake) = (self.tx.clone(), self.wake);
        let _ = std::thread::Builder::new()
            .name("sonari-suggest".into())
            .spawn(move || {
                let Some((host, path)) = split_https(&url) else {
                    return;
                };
                if let Answer::Text(text) = get(host, path) {
                    let _ = tx.send((turn, parse_engine_suggestions(&text)));
                    wake.wake();
                }
            });
    }

    /// Stops waiting for answers (the field closed).
    pub(super) fn forget(&mut self) {
        self.asked += 1;
    }

    /// The latest answer to the latest question, when it came.
    pub(super) fn take(&mut self) -> Option<Vec<String>> {
        let mut latest = None;
        while let Ok((turn, list)) = self.rx.try_recv() {
            if turn == self.asked {
                latest = Some(list);
            }
        }
        latest
    }
}

/// A line of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Line {
    pub group: Group,
    pub kind: SuggestionKind,
    pub title: String,
    /// The page to open; for a search, the words.
    pub target: String,
}

/// The list's sections, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Group {
    TopHit,
    /// What was typed: to open, or to look for with the engine. It has no heading.
    Typed,
    Engine,
    Library,
    /// With nothing typed: what the Start Page has.
    Favorites,
    Frequent,
}

/// The most searches of the engine's, and the most pages of Bookmarks and History.
const MOST_SEARCHES: usize = 5;
const MOST_PAGES: usize = 4;
/// The same with nothing typed.
const MOST_FAVORITES: usize = 7;
const MOST_FREQUENT: usize = 4;

/// The lines for `typed`: Sonari's own (Top Hit, Favorites, History) when `ours`, and the
/// engine's searches.
pub(super) fn lines(
    typed: &str,
    library: &Library,
    looks_like_address: bool,
    ours: bool,
    engine: &[String],
) -> Vec<Line> {
    let typed = typed.trim();
    if typed.is_empty() {
        return Vec::new();
    }
    let local = suggest(typed, library, looks_like_address);
    let mut out: Vec<Line> = Vec::new();
    let push = |out: &mut Vec<Line>, group, kind, title: &str, target: &str| {
        if !out.iter().any(|l: &Line| l.kind == kind && l.target.eq_ignore_ascii_case(target)) {
            out.push(Line {
                group,
                kind,
                title: title.to_string(),
                target: target.to_string(),
            });
        }
    };
    if ours {
        for s in local.iter().filter(|s| s.kind == SuggestionKind::TopHit) {
            push(&mut out, Group::TopHit, s.kind, &s.title, &s.target);
        }
    }
    for s in local.iter().filter(|s| s.kind == SuggestionKind::Address) {
        push(&mut out, Group::Typed, s.kind, &s.title, &s.target);
    }
    push(&mut out, Group::Typed, SuggestionKind::Search, typed, typed);
    for words in engine.iter().filter(|w| !w.eq_ignore_ascii_case(typed)).take(MOST_SEARCHES) {
        push(&mut out, Group::Engine, SuggestionKind::Search, words, words);
    }
    if ours {
        let top = out
            .iter()
            .find(|l| l.kind == SuggestionKind::TopHit)
            .map(|l| l.target.clone());
        for s in local
            .iter()
            .filter(|s| matches!(s.kind, SuggestionKind::Favorite | SuggestionKind::History))
            .filter(|s| Some(&s.target) != top.as_ref())
            .take(MOST_PAGES)
        {
            push(&mut out, Group::Library, s.kind, &s.title, &s.target);
        }
    }
    out
}

/// The lines with nothing typed: the pages of `favorites`, and those visited the most when they are
/// `known` here (a private window tells of no visits).
pub(super) fn at_rest(favorites: &[Bookmark], library: &Library, known: bool) -> Vec<Line> {
    let line = |group, kind, title: String, url: &str| Line { group, kind, title, target: url.to_string() };
    let saved = favorites.iter().filter(|b| !b.is_folder()).take(MOST_FAVORITES);
    let mut out: Vec<Line> = saved.map(|b| line(Group::Favorites, SuggestionKind::Favorite, b.label(), &b.url)).collect();
    let visits = if known { library.frequently_visited(MOST_FREQUENT) } else { Vec::new() };
    out.extend(visits.iter().map(|v| line(Group::Frequent, SuggestionKind::History, v.title.clone(), &v.url)));
    out
}

/// The line Enter opens before one is chosen: the Top Hit when the field was `completed` with it,
/// or what was typed.
pub(super) fn first(lines: &[Line], completed: bool) -> Option<usize> {
    match lines.first()?.group {
        Group::TopHit if completed => Some(0),
        _ => lines.iter().position(|l| l.group == Group::Typed),
    }
}

/// Where the list and its lines go, in the window's pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct ListGeom {
    /// The panel itself.
    pub panel: RectF,
    /// The pixels drawn (the panel with room for its shadow).
    pub canvas: RectF,
    pub headings: Vec<(Group, RectF)>,
    pub rows: Vec<RectF>,
}

const ROW_H: f32 = menu_look::ROW;
const HEADING_H: f32 = menu_look::HEADING;
const SHADOW: f32 = super::glass::SHADOW_PAD;

pub(super) fn geometry(field: RectF, window_w: f32, s: f32, lines: &[Line]) -> ListGeom {
    let width = field.width.max(440.0 * s).min(window_w - 16.0 * s).round();
    let x = field.x.min(window_w - width - 8.0 * s).max(8.0 * s).round();
    let top = (field.bottom() + 6.0 * s).round();
    let (_, inset, _) = menu_look::radii(s);
    let mut y = top + inset;
    let mut headings = Vec::new();
    let mut rows = Vec::new();
    let mut last = None;
    for line in lines {
        if last != Some(line.group) {
            if last.is_some() && line.group != Group::Typed {
                y += 4.0 * s;
            }
            if line.group != Group::Typed {
                headings.push((line.group, RectF::new(x + inset + 10.0 * s, y, width - (inset + 10.0 * s) * 2.0, HEADING_H * s)));
                y += HEADING_H * s;
            }
            last = Some(line.group);
        }
        rows.push(RectF::new(x + inset, y, width - inset * 2.0, (ROW_H * s).round()));
        y += (ROW_H * s).round();
    }
    let panel = RectF::new(x, top, width, (y + inset - top).round());
    let pad = (SHADOW * s).round();
    ListGeom {
        panel,
        canvas: RectF::new(panel.x - pad, panel.y - pad * 0.5, panel.width + pad * 2.0, panel.height + pad * 1.5),
        headings,
        rows,
    }
}

impl ListGeom {
    pub(super) fn row_at(&self, x: f32, y: f32) -> Option<usize> {
        self.rows.iter().position(|r| r.contains(x, y))
    }

    /// The line chosen once Windows says the pointer is at `(x, y)`, `chosen` being so before. Off
    /// the lines, the last one stays.
    pub(super) fn pointed(&self, (x, y): (f32, f32), pointer: &PointerRest, chosen: Option<usize>) -> Option<usize> {
        pointer.choose(self.row_at(x, y), chosen).or(chosen)
    }
}

impl Scene {
    /// Draws the list into `pixels`, a buffer the size of `geom.canvas`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_suggestions(
        &mut self,
        pixels: &mut [u32],
        geom: &ListGeom,
        lines: &[Line],
        selected: Option<usize>,
        engine: &str,
        strings: &SonariStrings,
        site_icons: &std::collections::HashMap<String, IconBitmap>,
        palette: &Palette,
        s: f32,
    ) {
        let (w, h) = (geom.canvas.width as usize, geom.canvas.height as usize);
        pixels.fill(0);
        let mut canvas = Canvas::new(pixels, w, h);
        let shift = |r: RectF| RectF::new(r.x - geom.canvas.x, r.y - geom.canvas.y, r.width, r.height);
        for &(group, rect) in &geom.headings {
            let title = match group {
                Group::TopHit => strings.suggest_top_hit.to_string(),
                Group::Typed => continue,
                Group::Engine => fill(strings.suggest_from, &[&engine]),
                Group::Library => strings.suggest_library.to_string(),
                Group::Favorites => strings.start_favorites.to_string(),
                Group::Frequent => strings.start_frequent.to_string(),
            };
            self.text.draw_text_in_rect(
                &mut canvas,
                &title,
                shift(rect),
                FontFace::Semibold,
                (Typography::FOOTNOTE * s).round(),
                palette.secondary,
            );
        }
        let size = (Typography::BODY * s).round();
        let (_, _, pill) = menu_look::radii(s);
        let with = format!("\u{2014} {}", fill(strings.suggest_engine, &[&engine]));
        for (n, (line, &rect)) in lines.iter().zip(&geom.rows).enumerate() {
            let rect = shift(rect);
            let on = selected == Some(n);
            if on {
                canvas.fill_rounded_rect(rect, pill, palette.blue);
            }
            let ink = if on { 0xFF_FFFFFF } else { palette.primary };
            let soft = if on { with_alpha(0xFF_FFFFFF, 0.8) } else { palette.secondary };
            let icon = RectF::new(rect.x + 8.0 * s, rect.center_y() - 9.0 * s, 18.0 * s, 18.0 * s);
            match line.kind {
                SuggestionKind::Search => {
                    let mask = self.glyphs.mask(cup::SEARCH, (13.0 * s).round() as u32);
                    canvas.blit_centered_mask(mask, icon.center_x(), icon.center_y(), soft);
                }
                SuggestionKind::Address => {
                    let mask = self.glyphs.mask(cup::GLOBE, (14.0 * s).round() as u32);
                    canvas.blit_centered_mask(mask, icon.center_x(), icon.center_y(), soft);
                }
                _ => self.draw_site_icon(&mut canvas, icon, &line.target, &line.title, site_icons, palette),
            }
            let x = icon.right() + 10.0 * s;
            let room = rect.right() - x - 10.0 * s;
            // What it opens, softer: the engine that looks for what was typed, or the page's site.
            let after = match (line.kind, line.group) {
                (SuggestionKind::Search, Group::Typed) => Some(with.clone()),
                (SuggestionKind::Search | SuggestionKind::Address, _) => None,
                _ => Some(format!("\u{2014} {}", display_address(&line.target))),
            };
            let Some(after) = after else {
                self.text.draw_text_in_rect(&mut canvas, &line.title, RectF::new(x, rect.y, room, rect.height), FontFace::Regular, size, ink);
                continue;
            };
            let gap = 6.0 * s;
            let after_w = self.text.measure_width(&after, FontFace::Regular, size) + 2.0;
            // The words keep their room before a site does; the engine's name is always whole.
            let kept = if line.group == Group::Typed { room - after_w - gap } else { (room * 0.65).max(room - after_w - gap) };
            let title_w = self.text.measure_width(&line.title, FontFace::Regular, size).min(kept.max(0.0));
            self.text.draw_text_in_rect(&mut canvas, &line.title, RectF::new(x, rect.y, title_w + 2.0, rect.height), FontFace::Regular, size, ink);
            let sx = x + title_w + gap;
            self.text.draw_text_in_rect(&mut canvas, &after, RectF::new(sx, rect.y, (rect.right() - sx - 10.0 * s).max(4.0), rect.height), FontFace::Regular, size, soft);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> Library {
        let mut lib = Library::default();
        lib.toggle_favorite("https://github.com", "GitHub");
        // Visited just now: Chrome offers a page seen in the last three days.
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        lib.record_visit("https://gitlab.com/explore", "Explore GitLab", now);
        lib
    }

    #[test]
    fn with_nothing_typed_the_start_pages_favorites_show() {
        let mut lib = library();
        for n in 0..9 {
            lib.toggle_favorite(&format!("https://site{n}.example"), &format!("Site {n}"));
        }
        let l = at_rest(&lib.favorites, &lib, true);
        assert_eq!(l.iter().filter(|x| x.group == Group::Favorites).count(), MOST_FAVORITES);
        assert_eq!(l[0].target, "https://github.com");
        assert_eq!(first(&l, false), None, "Enter keeps the page's own address");
        assert!(at_rest(&lib.favorites, &lib, false).iter().all(|x| x.group == Group::Favorites));
        assert!(at_rest(&[], &Library::default(), true).is_empty());
    }

    #[test]
    fn the_top_hit_leads_then_searches_then_bookmarks_and_history() {
        let engine = vec!["git commands".to_string(), "github copilot".to_string()];
        let l = lines("git", &library(), false, true, &engine);
        assert_eq!(l[0].kind, SuggestionKind::TopHit);
        assert_eq!(l[1], Line { group: Group::Typed, kind: SuggestionKind::Search, title: "git".into(), target: "git".into() });
        assert_eq!(l[2].target, "git commands");
        assert!(l.iter().any(|x| x.target == "https://gitlab.com/explore"));
        assert_eq!(l.iter().filter(|x| x.target == "https://github.com").count(), 1, "the Top Hit is not listed again");
        let mut runs: Vec<Group> = l.iter().map(|x| x.group).collect();
        runs.dedup();
        assert_eq!(runs, [Group::TopHit, Group::Typed, Group::Engine, Group::Library], "one run per section");
    }

    #[test]
    fn what_was_typed_is_not_among_the_suggestions_again() {
        let engine = ["Fala", "fala pessoal", "fala meme", "fala bebe", "fala um", "fala dois", "fala tres"].map(String::from);
        let l = lines("fala", &Library::default(), false, true, &engine);
        assert_eq!(l.iter().filter(|x| x.target.eq_ignore_ascii_case("fala")).count(), 1);
        assert_eq!(l.iter().filter(|x| x.group == Group::Engine).count(), MOST_SEARCHES);
    }

    /// The list came up under the mouse, and Return opened the line there and not what was typed.
    #[test]
    fn return_opens_what_was_typed_until_the_mouse_moves_over_the_list() {
        let l = lines("git", &library(), false, true, &["git commands".into(), "github copilot".into()]);
        let geom = geometry(RectF::new(300.0, 10.0, 500.0, 30.0), 1200.0, 1.0, &l);
        let on = |n: usize| (geom.rows[n].center_x(), geom.rows[n].center_y());
        // The window is somewhere on the screen, and its places with it.
        let screen = |(x, y): (f32, f32)| (x as i32 - 1366, y as i32 + 40);
        let reach = 4.0;
        let mut pointer = PointerRest::default();
        assert!(pointer.told(screen(on(2)), reach));

        // Typed: the list opens under it, and Windows tells the same place, more than once.
        pointer.rest(screen(on(2)));
        let mut chosen = None;
        for _ in 0..3 {
            pointer.told(screen(on(2)), reach);
            chosen = geom.pointed(on(2), &pointer, chosen);
            assert_eq!(chosen, None);
        }
        // A click opens the line it lies on all the same.
        assert_eq!(geom.row_at(on(2).0, on(2).1), Some(2));

        // Really moved, it chooses; off the lines, the last one stays.
        pointer.told(screen(on(3)), reach);
        chosen = geom.pointed(on(3), &pointer, chosen);
        assert_eq!(chosen, Some(3));
        pointer.told(screen((geom.panel.x + 1.0, on(3).1)), reach);
        assert_eq!(geom.pointed((geom.panel.x + 1.0, on(3).1), &pointer, chosen), Some(3));

        // Typed again, it is the keyboard's: the mouse lies there until it moves once more.
        pointer.rest(screen(on(3)));
        pointer.told(screen(on(3)), reach);
        assert_eq!(geom.pointed(on(3), &pointer, None), None);
        // The arrows' line is not taken back either.
        assert_eq!(geom.pointed(on(3), &pointer, Some(1)), Some(1));
        pointer.told(screen(on(4)), reach);
        assert_eq!(geom.pointed(on(4), &pointer, Some(1)), Some(4));
    }

    #[test]
    fn the_line_enter_opens_is_lit_before_one_is_chosen() {
        let l = lines("git", &library(), false, true, &[]);
        assert_eq!(first(&l, true), Some(0), "the Top Hit the field was completed with");
        assert_eq!(first(&l, false), Some(1), "the search, once the completion was refused");
        let address = lines("example.com", &Library::default(), true, true, &[]);
        assert_eq!(first(&address, false).map(|n| address[n].kind), Some(SuggestionKind::Address));
        assert_eq!(first(&[], true), None);
    }

    #[test]
    fn without_sonari_suggestions_only_searches_are_listed() {
        let l = lines("git", &library(), false, false, &[]);
        assert!(l.iter().all(|x| x.kind == SuggestionKind::Search));
        assert!(lines("  ", &library(), false, true, &[]).is_empty());
    }

    /// Draws the list in light and dark at 1x and 2x for a look:
    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows sonari_suggestions_snapshot -- --ignored`
    #[test]
    #[ignore]
    fn sonari_suggestions_snapshot() {
        use crate::finder_fonts::Win32FontSource;
        use shell_core::Language;
        use shell_core::i18n::sonari_strings_in;
        use shell_ports::FontSourcePort;
        let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let engine = vec!["fala pessoal significado".to_string(), "fala pessoal podcast".to_string(), "fala pessoal meme".to_string()];
        let mut lib = library();
        lib.toggle_favorite("https://www.falapessoal.com.br", "Fala Pessoal");
        let typed = lines("fala", &lib, false, true, &engine);
        let rest = at_rest(&lib.favorites, &lib, true);
        let looks = [(false, 1.0), (true, 1.0), (false, 2.0), (true, 2.0)];
        for (l, (dark, scale), kind) in looks.iter().flat_map(|&look| [(&typed, look, ""), (&rest, look, "rest-")]) {
            let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
            let field = RectF::new(20.0 * scale, 10.0 * scale, 560.0 * scale, 32.0 * scale);
            let g = geometry(field, 640.0 * scale, scale, l);
            let (w, h) = (g.canvas.width as usize, g.canvas.height as usize);
            let mut px = vec![0u32; w * h];
            let palette = super::super::glass_layer::inks(Palette::from_appearance(&shell_core::Appearance::default(), dark));
            scene.draw_suggestions(&mut px, &g, l, first(l, kind.is_empty()), "Google", sonari_strings_in(Language::PtBr), &Default::default(), &palette, scale);
            let glass = super::super::glass::panel_glass(g.panel, g.canvas, super::super::menu_look::radii(scale).0);
            let rgb = super::super::glass_layer::picture(&px, (w, h), glass, dark, scale);
            let name = format!("sonari-suggestions-{kind}{}-{}x.png", if dark { "dark" } else { "light" }, scale);
            std::fs::write(dir.join(name), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
        }
    }

    #[test]
    fn the_list_hangs_under_the_field_with_a_heading_per_section() {
        let engine = vec!["git commands".to_string()];
        let l = lines("git", &library(), false, true, &engine);
        let field = RectF::new(300.0, 10.0, 600.0, 32.0);
        let g = geometry(field, 1200.0, 1.0, &l);
        assert!(g.panel.y > field.bottom());
        assert_eq!(g.rows.len(), l.len());
        assert_eq!(g.headings.len(), 3, "what was typed has none");
        assert!(g.canvas.x < g.panel.x && g.canvas.right() > g.panel.right(), "room for the shadow");
        let r = g.rows[1];
        assert_eq!(g.row_at(r.center_x(), r.center_y()), Some(1));
        let narrow = geometry(RectF::new(10.0, 10.0, 200.0, 32.0), 500.0, 1.0, &l);
        assert!(narrow.panel.right() <= 500.0);
    }
}
