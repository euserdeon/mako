//! What the panel looks like.

use super::super::emoji::scene::melt;
use super::super::query_field::{FieldLooks, draw_query_field, measure_query};
use super::*;

const WHITE: (u8, u8, u8) = (255, 255, 255);
/// The rows melt away under the field, and over the card's end.
const TOP: f32 = 62.0;
const FOOT: f32 = 24.0;
/// How wide the text fades before the buttons over a row, and in how many steps.
const FADE: f32 = 20.0;
const FADE_STEPS: usize = 8;

/// A line of a row: its text, where it goes, and how.
struct Line<'a> {
    text: &'a str,
    at: UiRect,
    role: FontRole,
    rgb: (u8, u8, u8),
    alpha: f32,
}

/// How a row is to be drawn.
#[derive(Clone, Copy)]
struct Looks {
    /// How much of it there is.
    there: f32,
    /// How much of the chosen one's shade is on it.
    lit: f32,
    /// How much of the pointer's shade and buttons.
    lift: f32,
    is_gone: bool,
}

impl ClipboardPanel<'_> {
    /// How much is scrolled past the top, and is still to come under the end, 0 to 1.
    fn hidden(&self) -> [f32; 2] {
        let part = |px: f32| (px / self.px(16.0)).clamp(0.0, 1.0);
        [part(self.slid()), part(self.scroll_end() - self.slid())]
    }

    /// Whether `r` of the card is where the rows melt away now.
    pub(super) fn melts_at(&self, r: UiRect) -> bool {
        let [over, under] = self.hidden();
        (over > 0.0 && r.y < self.px(TOP)) || (under > 0.0 && r.bottom() > self.px(self.height - FOOT))
    }

    pub(super) fn draw_all(&mut self, c: &mut PanelCanvas<'_>) {
        self.draw_rows(c);
        // A part of the card that is drawn alone is never where the rows melt (`animate_dirty`).
        if c.clip.is_none() {
            self.draw_veil(c);
        }
        self.draw_field(c);
        self.draw_more(c);
        c.draw_overlay_scrollbar(
            self.view(),
            self.scroll.value.clamp(0.0, self.scroll_end()),
            self.scroll_end(),
            self.moves.bar.value,
        );
    }

    fn draw_rows(&mut self, c: &mut PanelCanvas<'_>) {
        if self.list.rows.is_empty() {
            self.draw_nothing(c);
        }
        let (w, h) = self.card();
        let slid = self.slid();
        let pill = self.moves.pill.now().map(|(r, there)| {
            (UiRect::new(r.x, r.y - slid, r.w, r.h), there)
        });
        let round = self.px(RADIUS - INSET);
        c.clipped(UiRect::new(0.0, 0.0, w, h), |c| {
            if let Some((r, there)) = pill {
                c.fill_rounded_rect(r, round, c.accent_rgb(), 0.90 * there);
            }
            let lit = |r: UiRect| {
                pill.map_or(0.0, |(pill, there)| {
                    let both = r.bottom().min(pill.bottom()) - r.y.max(pill.y);
                    // It turns white once most of it is on the shade.
                    ((both / r.h.max(1.0) - 0.3) / 0.4).clamp(0.0, 1.0) * there
                })
            };
            let ink = c.ink;
            let (ghosts, left) = self.moves.ghosts();
            let ghosts: Vec<(Clip, UiRect)> = ghosts
                .iter()
                .map(|ghost| (ghost.clip.clone(), UiRect::new(0.0, ghost.y - slid, w, ghost.h)))
                .collect();
            for (clip, r) in ghosts.into_iter().filter(|(_, r)| r.bottom() > 0.0 && r.y < h) {
                let looks = Looks { there: left, lit: 0.0, lift: 0.0, is_gone: false };
                self.draw_clip(c, &clip, r, looks);
            }
            for row in self.list.rows.clone() {
                let r = self.on_card(&row);
                if r.bottom() <= 0.0 || r.y >= h {
                    continue;
                }
                let there = self.moves.place(&row).1;
                match row.key {
                    Key::Title(part) => {
                        let title = part.title(ui_strings(self.lang));
                        let at = self.px(INSET + 10.0);
                        let at = UiRect::new(at, r.y + self.px(3.0), w - 2.0 * at, r.h - self.px(3.0));
                        c.ink = ink * there;
                        let grey = c.muted_rgb();
                        c.draw_text(title, at, FontRole::Small, TextAlign::Left, grey, 0.95);
                        c.ink = ink;
                    }
                    Key::Clip(id) => {
                        let Some(clip) = row.clip.map(|i| self.list.clips[i].clone()) else {
                            continue;
                        };
                        let is_gone = self.is_gone(&clip);
                        let looks = Looks { there, lit: lit(r), lift: self.moves.lift(id), is_gone };
                        self.draw_clip(c, &clip, r, looks);
                    }
                }
            }
        });
    }

    fn draw_clip(&mut self, c: &mut PanelCanvas<'_>, clip: &Clip, r: UiRect, looks: Looks) {
        let (ink, s) = (c.ink, self.scale);
        c.ink = ink * looks.there;
        if looks.lift > 0.0 && looks.lit < 1.0 {
            let alpha = c.hover_alpha() * looks.lift * (1.0 - looks.lit);
            let alpha = if self.pressed == Some(Spot::Row(clip.id)) { alpha * 1.45 } else { alpha };
            c.fill_rounded_rect(self.shade(r), (RADIUS - INSET) * s, c.hover_rgb(), alpha);
        }
        // What cannot be pasted any more is faint.
        let much = if looks.is_gone { 0.45 } else { 1.0 };
        self.draw_mark(c, clip, (self.px(16.0 + ICON * 0.5), r.cy()), looks.lit, much);

        let end = self.text_end(clip);
        if clip.kind == ClipKind::Image
            && let Some(Found::Here(picture)) = self.pictures.get(&Want::Image(clip.id))
        {
            let (w, h) = (picture.w as f32, picture.h as f32);
            let at = UiRect::new(self.px(TEXT_X[1]) - w, (r.cy() - h * 0.5).round(), w, h);
            c.blit_premul_rect(&picture.pixels, picture.w, picture.h, at);
        }

        let lines = self.list.lines(clip);
        let about = self.list.about(clip, self.clock, looks.is_gone);
        let (x, wide) = (self.px(TEXT_X[0]), end - self.px(TEXT_X[0]));
        let high = 17.0 * lines.len() as f32 + 16.0;
        let mut y = r.cy() - high * 0.5 * s;
        let [title, grey] = [c.text_rgb(), c.muted_rgb()].map(|rgb| mix_rgb(rgb, WHITE, looks.lit));
        let mut said: Vec<Line<'_>> = Vec::new();
        for text in &lines {
            let at = UiRect::new(x, y, wide, 17.0 * s);
            said.push(Line { text, at, role: FontRole::Regular, rgb: title, alpha: 0.98 * much });
            y += 17.0 * s;
        }
        let at = UiRect::new(x, y, wide, 16.0 * s);
        said.push(Line { text: &about, at, role: FontRole::Small, rgb: grey, alpha: 0.92 * much });

        let tools = self.tools(r, end);
        let until = tools[0].x - 2.0 * s;
        for line in &said {
            draw_fading(c, line, until, looks.lift, s);
        }
        if looks.lift > 0.0 {
            self.draw_tools(c, clip, tools, looks);
        }
        c.ink = ink;
    }

    /// The icon of the app it came from or of its file; with none, a drawing of what it is.
    fn draw_mark(
        &mut self,
        c: &mut PanelCanvas<'_>,
        clip: &Clip,
        at: (f32, f32),
        lit: f32,
        much: f32,
    ) {
        match self.pictures.get(&picture_of_clip(clip)) {
            Some(Found::Here(icon)) => {
                let (w, h) = (icon.w as f32, icon.h as f32);
                let r = UiRect::new((at.0 - w * 0.5).round(), (at.1 - h * 0.5).round(), w, h);
                c.blit_premul_rect(&icon.pixels, icon.w, icon.h, r);
            }
            Some(Found::Nothing | Found::Gone) => {
                let icon = match clip.kind {
                    ClipKind::Text => mako_ui::cupertino::DOC_ON_CLIPBOARD,
                    ClipKind::Link => mako_ui::cupertino::GLOBE,
                    ClipKind::Image => mako_ui::cupertino::PHOTO,
                    ClipKind::Files => mako_ui::cupertino::DOC,
                };
                let rgb = mix_rgb(c.muted_rgb(), WHITE, lit);
                c.draw_symbol(icon, at.0, at.1, self.px(20.0), rgb, 0.9 * much);
            }
            // It is on its way.
            None => {}
        }
    }

    fn draw_tools(
        &self,
        c: &mut PanelCanvas<'_>,
        clip: &Clip,
        [pin, delete]: [UiRect; 2],
        looks: Looks,
    ) {
        let rgb = mix_rgb(c.text_rgb(), WHITE, looks.lit);
        let shade = mix_rgb(c.hover_rgb(), WHITE, looks.lit);
        let can_pin = clip.pinned || self.clips.can_pin();
        let pin_icon = if clip.pinned {
            mako_ui::cupertino::PIN_SLASH
        } else {
            mako_ui::cupertino::PIN
        };
        let tools = [
            (pin, pin_icon, Spot::Pin(clip.id), can_pin),
            (delete, mako_ui::cupertino::TRASH, Spot::Delete(clip.id), true),
        ];
        for (r, icon, spot, is_on) in tools {
            if self.pointed == Some(spot) {
                let alpha = if self.pressed == Some(spot) { 0.30 } else { 0.18 };
                c.fill_circle(r.cx(), r.cy(), r.w * 0.5, shade, alpha * looks.lift);
            }
            let alpha = if is_on { 0.9 } else { 0.3 };
            c.draw_symbol(icon, r.cx(), r.cy(), self.px(14.0), rgb, alpha * looks.lift);
        }
    }

    /// There is nothing to list: nothing was copied, or found.
    fn draw_nothing(&self, c: &mut PanelCanvas<'_>) {
        let t = ui_strings(self.lang);
        let said = if self.query.is_empty() {
            t.launcher_clipboard_empty
        } else {
            t.emoji_none
        };
        let middle = (self.height + LIST_TOP) * 0.5;
        let grey = c.muted_rgb();
        let icon = mako_ui::cupertino::DOC_ON_CLIPBOARD;
        c.draw_symbol(icon, self.px(WIDTH * 0.5), self.px(middle - 20.0), self.px(30.0), grey, 0.75);
        let r = self.rect([16.0, middle + 6.0, WIDTH - 32.0, 20.0]);
        c.draw_text(said, r, FontRole::Regular, TextAlign::Center, grey, 0.95);
    }

    /// Blurs and fades the rows on their way under the field, and off the card's end.
    fn draw_veil(&mut self, c: &mut PanelCanvas<'_>) {
        let [over, under] = self.hidden();
        let (field, wide, height) = (self.rect(FIELD), self.px(WIDTH), self.height);
        if over > 0.0 {
            let veil = |y: f32| {
                let there = ((y - 10.0) / 46.0).clamp(0.0, 1.0).powf(0.7);
                let blur = ((46.0 - y).max(0.0) * 0.22).min(4.0);
                (1.0 - (1.0 - there) * over, blur * over)
            };
            melt(c, &mut self.blur, ([0.0, TOP], wide), field, veil, false);
        }
        if under > 0.0 {
            let veil = |y: f32| {
                // Gone before the card's round corners.
                let there = ((height - 5.0 - y) / (FOOT - 5.0)).clamp(0.0, 1.0);
                (1.0 - (1.0 - there) * under, 0.0)
            };
            melt(c, &mut self.blur, ([height - FOOT, height], wide), field, veil, false);
        }
    }

    fn draw_field(&mut self, c: &mut PanelCanvas<'_>) {
        self.query_xs = measure_query(c, self.query.text());
        let looks = FieldLooks {
            hint: ui_strings(self.lang).clips_search,
            ring: self.moves.ring.value,
            cross: self.moves.cross.value,
            has_caret: !self.on_more,
            clear_is_pressed: self.pressed == Some(Spot::Clear),
        };
        draw_query_field(c, &self.query, &self.query_xs, &self.field_places(), &looks);
    }

    /// The button with the rest: clear, and Settings.
    fn draw_more(&self, c: &mut PanelCanvas<'_>) {
        let (r, s) = (self.rect(MORE), self.scale);
        let grey = if c.dark { (100, 100, 100) } else { (174, 174, 176) };
        c.fill_rounded_rect(r, r.h * 0.5, grey, 0.26);
        let mut over = self.moves.more.value.clamp(0.0, 1.0);
        if self.pressed == Some(Spot::More) {
            over = 1.6;
        }
        c.fill_rounded_rect(r, r.h * 0.5, c.hover_rgb(), c.hover_alpha() * over);
        if self.on_more {
            c.draw_focus_ring(r, r.h * 0.5);
        }
        for x in [-5.0, 0.0, 5.0] {
            c.fill_circle(r.cx() + x * s, r.cy(), 1.45 * s, c.text_rgb(), 0.85);
        }
    }
}

/// Draws a line that gives way to what comes over its end, from `until` on, by as much as `gone`.
fn draw_fading(c: &mut PanelCanvas<'_>, line: &Line<'_>, until: f32, gone: f32, s: f32) {
    let draw = |c: &mut PanelCanvas<'_>| {
        c.draw_text(line.text, line.at, line.role, TextAlign::Left, line.rgb, line.alpha);
    };
    if gone <= 0.0 {
        return draw(c);
    }
    let (ink, from) = (c.ink, until - FADE * s);
    // On whole pixels, so no two of the parts share one.
    let edge = |i: usize| (from + (until - from) * i as f32 / FADE_STEPS as f32).round();
    let r = line.at;
    let part = |x0: f32, x1: f32| UiRect::new(x0, r.y - 4.0 * s, (x1 - x0).max(0.0), r.h + 8.0 * s);
    c.clipped(part(r.x - 2.0 * s, edge(0)), draw);
    for i in 0..FADE_STEPS {
        c.ink = ink * (1.0 - gone * (i as f32 + 0.5) / FADE_STEPS as f32);
        c.clipped(part(edge(i), edge(i + 1)), draw);
    }
    c.ink = ink * (1.0 - gone);
    c.clipped(part(edge(FADE_STEPS), r.right() + 4.0 * s), draw);
    c.ink = ink;
}
