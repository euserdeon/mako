//! The rows of the list: the titles of its parts and the copies, and how high each one is.

use std::collections::{HashMap, HashSet};

use shell_core::{Clip, ClipKind, ClipSection, arrange_clips, clip_title, clip_when};

use super::super::dialogs::wrap;
use super::*;

/// How high the rows are, in points: a part's title, a copy with a line of text or with two, and
/// an image.
pub(super) const TITLE: f32 = 26.0;
const ONE: f32 = 46.0;
const TWO: f32 = 62.0;
const IMAGE: f32 = 66.0;
/// Where the text of a copy is.
pub(super) const TEXT_X: [f32; 2] = [52.0, WIDTH - 18.0];

/// What a row is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Key {
    Title(ClipSection),
    Clip(u64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Row {
    pub key: Key,
    /// Which of the copies it is.
    pub clip: Option<usize>,
    /// From the top of the card with nothing scrolled, in pixels.
    pub y: f32,
    pub h: f32,
}

/// What time it is, and how to say it.
#[derive(Clone, Copy)]
pub(super) struct Clock {
    pub now: i64,
    pub utc_offset: i64,
    pub h24: bool,
}

/// What a copy is called, made once.
struct Titled {
    text: String,
    is_long: bool,
    /// Its one or two lines, once it was seen.
    lines: Vec<String>,
}

pub(super) struct List {
    pub clips: Vec<Clip>,
    pub rows: Vec<Row>,
    /// Where the last row ends.
    pub end: f32,
    titles: HashMap<u64, Titled>,
    lang: Language,
    scale: f32,
    fonts: PanelFonts,
}

impl List {
    pub(super) fn new(lang: Language, scale: f32) -> Self {
        Self {
            clips: Vec::new(),
            rows: Vec::new(),
            end: 0.0,
            titles: HashMap::new(),
            lang,
            scale,
            fonts: PanelFonts::new(scale),
        }
    }

    fn text_width(&self) -> f32 {
        (TEXT_X[1] - TEXT_X[0]) * self.scale
    }

    fn row_height(&mut self, i: usize) -> f32 {
        let clip = &self.clips[i];
        if clip.kind == ClipKind::Image {
            return IMAGE * self.scale;
        }
        let wide = (TEXT_X[1] - TEXT_X[0]) * self.scale;
        let titled = self.titles.entry(clip.id).or_insert_with(|| {
            let text = clip_title(clip, self.lang);
            // Of all the copies as the card opens, most of them never seen.
            let is_long = ui_text::is_wider(&text, self.fonts.style(FontRole::Regular), wide);
            Titled { text, is_long, lines: Vec::new() }
        });
        if titled.is_long { TWO * self.scale } else { ONE * self.scale }
    }

    /// Lists the copies that `query` finds.
    pub(super) fn arrange(&mut self, query: &str, clock: Clock) {
        let parts = arrange_clips(&self.clips, query, clock.now, clock.utc_offset, self.lang);
        let at: HashMap<u64, usize> =
            self.clips.iter().enumerate().map(|(i, clip)| (clip.id, i)).collect();
        let parts: Vec<(ClipSection, Vec<usize>)> = parts
            .into_iter()
            .map(|(part, clips)| (part, clips.iter().map(|clip| at[&clip.id]).collect()))
            .collect();
        let mut y = LIST_TOP * self.scale;
        self.rows.clear();
        for (part, clips) in parts {
            let h = TITLE * self.scale;
            self.rows.push(Row { key: Key::Title(part), clip: None, y, h });
            y += h;
            for i in clips {
                let h = self.row_height(i);
                self.rows.push(Row { key: Key::Clip(self.clips[i].id), clip: Some(i), y, h });
                y += h;
            }
        }
        self.end = y;
    }

    /// Forgets what the copies that are gone were called.
    pub(super) fn set_clips(&mut self, clips: Vec<Clip>) {
        let here: HashSet<u64> = clips.iter().map(|clip| clip.id).collect();
        self.titles.retain(|id, _| here.contains(id));
        self.clips = clips;
    }

    pub(super) fn ids(&self) -> impl DoubleEndedIterator<Item = u64> + '_ {
        self.rows.iter().filter_map(|row| match row.key {
            Key::Clip(id) => Some(id),
            Key::Title(_) => None,
        })
    }

    pub(super) fn row(&self, id: u64) -> Option<&Row> {
        self.rows.iter().find(|row| row.key == Key::Clip(id))
    }

    pub(super) fn clip(&self, id: u64) -> Option<&Clip> {
        self.clips.iter().find(|clip| clip.id == id)
    }

    /// The lines a copy's name takes.
    pub(super) fn lines(&mut self, clip: &Clip) -> Vec<String> {
        if clip.kind == ClipKind::Image {
            return vec![ui_strings(self.lang).clips_image.to_string()];
        }
        let wide = self.text_width();
        let style = self.fonts.style(FontRole::Regular);
        let Some(titled) = self.titles.get_mut(&clip.id) else {
            return Vec::new();
        };
        if titled.lines.is_empty() {
            titled.lines = if titled.is_long {
                // What does not fit is not measured whole: its letters would all be drawn for it.
                wrap(&titled.text, wide, 2, &mut |text| {
                    if ui_text::is_wider(text, style, wide) {
                        f32::INFINITY
                    } else {
                        ui_text::measure(text, style)
                    }
                })
            } else {
                vec![titled.text.clone()]
            };
        }
        titled.lines.clone()
    }

    /// What is said under it: the app it came from, what there is of it, and when.
    pub(super) fn about(&self, clip: &Clip, clock: Clock, is_gone: bool) -> String {
        let ui = ui_strings(self.lang);
        let app = clip.app.as_ref().map(|app| app.name.clone()).filter(|name| !name.is_empty());
        let much = match clip.kind {
            _ if is_gone => Some(ui.clips_gone.to_string()),
            ClipKind::Image => clip.size.map(|(w, h)| format!("{w} × {h}")),
            ClipKind::Files if clip.count > 1 => Some(format!("{} {}", clip.count, ui.clips_files)),
            _ => None,
        };
        let when = clip_when(clip.at, clock.now, clock.utc_offset, clock.h24, self.lang);
        let said: Vec<String> = [app, much, Some(when)].into_iter().flatten().collect();
        said.join(" · ")
    }
}
