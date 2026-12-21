//! The list under the Smart Search field while someone types, as Safari shows it: the Top Hit,
//! the search engine's suggestions, then Bookmarks and History. It is drawn into a layer of its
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
use shell_core::sonari::library::Library;
use shell_core::sonari::settings::SearchEngine;
use shell_core::sonari::suggest::{
    MOST_SUGGESTIONS, SuggestionKind, parse_engine_suggestions, split_https, suggest,
};
use shell_core::{IconBitmap, SonariStrings};

use super::scene::Scene;
use crate::app_window::AppWakeHandle;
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
    pub kind: SuggestionKind,
    pub title: String,
    /// The page to open; for a search, the words.
    pub target: String,
}

/// The list's sections, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Group {
    TopHit,
    Engine,
    Library,
}

fn group_of(kind: SuggestionKind) -> Group {
    match kind {
        SuggestionKind::TopHit => Group::TopHit,
        SuggestionKind::Search | SuggestionKind::Address => Group::Engine,
        SuggestionKind::Favorite | SuggestionKind::History => Group::Library,
    }
}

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
    let push = |out: &mut Vec<Line>, kind, title: &str, target: &str| {
        if !out.iter().any(|l: &Line| l.kind == kind && l.target.eq_ignore_ascii_case(target)) {
            out.push(Line {
                kind,
                title: title.to_string(),
                target: target.to_string(),
            });
        }
    };
    if ours {
        for s in local.iter().filter(|s| s.kind == SuggestionKind::TopHit) {
            push(&mut out, s.kind, &s.title, &s.target);
        }
    }
    for s in local.iter().filter(|s| s.kind == SuggestionKind::Address) {
        push(&mut out, s.kind, &s.title, &s.target);
    }
    push(&mut out, SuggestionKind::Search, typed, typed);
    for words in engine.iter().take(5) {
        push(&mut out, SuggestionKind::Search, words, words);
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
            .take(4)
        {
            push(&mut out, s.kind, &s.title, &s.target);
        }
    }
    out.truncate(MOST_SUGGESTIONS + 4);
    out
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

const ROW_H: f32 = 30.0;
const HEADING_H: f32 = 24.0;
const SHADOW: f32 = super::glass::SHADOW_PAD;

pub(super) fn geometry(field: RectF, window_w: f32, s: f32, lines: &[Line]) -> ListGeom {
    let width = field.width.max(440.0 * s).min(window_w - 16.0 * s).round();
    let x = field.x.min(window_w - width - 8.0 * s).max(8.0 * s).round();
    let top = (field.bottom() + 6.0 * s).round();
    let mut y = top + 6.0 * s;
    let mut headings = Vec::new();
    let mut rows = Vec::new();
    let mut last = None;
    for line in lines {
        let group = group_of(line.kind);
        if last != Some(group) {
            if last.is_some() {
                y += 4.0 * s;
            }
            headings.push((group, RectF::new(x + 14.0 * s, y, width - 28.0 * s, HEADING_H * s)));
            y += HEADING_H * s;
            last = Some(group);
        }
        rows.push(RectF::new(x + 6.0 * s, y, width - 12.0 * s, (ROW_H * s).round()));
        y += (ROW_H * s).round();
    }
    let panel = RectF::new(x, top, width, (y + 6.0 * s - top).round());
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
        dark: bool,
        s: f32,
    ) {
        let (w, h) = (geom.canvas.width as usize, geom.canvas.height as usize);
        pixels.fill(0);
        let mut canvas = Canvas::new(pixels, w, h);
        let shift = |r: RectF| RectF::new(r.x - geom.canvas.x, r.y - geom.canvas.y, r.width, r.height);
        let panel = shift(geom.panel);
        let radius = (14.0 * s).round();
        super::glass::panel_shadow(&mut canvas, panel, radius, dark, s);
        canvas.fill_rounded_rect(panel, radius, super::glass::popover_fill(dark));
        canvas.stroke_rounded_rect_specular(panel, radius, palette.panel_rim, palette.panel_rim_low);
        for &(group, rect) in &geom.headings {
            let title = match group {
                Group::TopHit => strings.suggest_top_hit.to_string(),
                Group::Engine => fill(strings.suggest_engine, &[&engine]),
                Group::Library => strings.suggest_library.to_string(),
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
        for (n, (line, &rect)) in lines.iter().zip(&geom.rows).enumerate() {
            let rect = shift(rect);
            let on = selected == Some(n);
            if on {
                canvas.fill_rounded_rect(rect, (7.0 * s).round(), palette.blue);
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
            match line.kind {
                SuggestionKind::Search | SuggestionKind::Address => {
                    self.text.draw_text_in_rect(&mut canvas, &line.title, RectF::new(x, rect.y, room, rect.height), FontFace::Regular, size, ink);
                }
                _ => {
                    // The page's title, then its site, softer.
                    let title_w = self.text.measure_width(&line.title, FontFace::Regular, size).min(room * 0.65);
                    self.text.draw_text_in_rect(&mut canvas, &line.title, RectF::new(x, rect.y, title_w + 2.0, rect.height), FontFace::Regular, size, ink);
                    let site = format!("\u{2014} {}", display_address(&line.target));
                    let sx = x + title_w + 8.0 * s;
                    self.text.draw_text_in_rect(&mut canvas, &site, RectF::new(sx, rect.y, (rect.right() - sx - 10.0 * s).max(4.0), rect.height), FontFace::Regular, size, soft);
                }
            }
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
    fn the_top_hit_leads_then_searches_then_bookmarks_and_history() {
        let engine = vec!["git commands".to_string(), "github copilot".to_string()];
        let l = lines("git", &library(), false, true, &engine);
        assert_eq!(l[0].kind, SuggestionKind::TopHit);
        assert_eq!(l[1], Line { kind: SuggestionKind::Search, title: "git".into(), target: "git".into() });
        assert_eq!(l[2].target, "git commands");
        assert!(l.iter().any(|x| x.target == "https://gitlab.com/explore"));
        assert_eq!(l.iter().filter(|x| x.target == "https://github.com").count(), 1, "the Top Hit is not listed again");
        let groups: Vec<Group> = l.iter().map(|x| group_of(x.kind)).collect();
        let mut sorted = groups.clone();
        sorted.dedup();
        assert_eq!(sorted, [Group::TopHit, Group::Engine, Group::Library], "one run per section");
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
        let l = lines("fala", &lib, false, true, &engine);
        for (dark, scale) in [(false, 1.0), (true, 1.0), (false, 2.0), (true, 2.0)] {
            let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
            let field = RectF::new(20.0 * scale, 10.0 * scale, 560.0 * scale, 32.0 * scale);
            let g = geometry(field, 640.0 * scale, scale, &l);
            let (w, h) = (g.canvas.width as usize, g.canvas.height as usize);
            let mut px = vec![0u32; w * h];
            let palette = Palette::from_appearance(&shell_core::Appearance::default(), dark);
            scene.draw_suggestions(&mut px, &g, &l, Some(2), "Google", sonari_strings_in(Language::PtBr), &Default::default(), &palette, dark, scale);
            let back = if dark { 30u32 } else { 236 };
            let rgb: Vec<u8> = px
                .iter()
                .flat_map(|&p| {
                    let a = p >> 24;
                    let mix = |c: u32| (c + back * (255 - a) / 255).min(255) as u8;
                    [mix((p >> 16) & 255), mix((p >> 8) & 255), mix(p & 255)]
                })
                .collect();
            let name = format!("sonari-suggestions-{}-{}x.png", if dark { "dark" } else { "light" }, scale);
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
        assert_eq!(g.headings.len(), 3);
        assert!(g.canvas.x < g.panel.x && g.canvas.right() > g.panel.right(), "room for the shadow");
        let r = g.rows[1];
        assert_eq!(g.row_at(r.center_x(), r.center_y()), Some(1));
        let narrow = geometry(RectF::new(10.0, 10.0, 200.0, 32.0), 500.0, 1.0, &l);
        assert!(narrow.panel.right() <= 500.0);
    }
}
