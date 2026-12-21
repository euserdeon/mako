//! What a page asks (a permission, alert, confirm, prompt, leaving, a sign-in), asked by Sonari's
//! own sheet instead of the engine's boxes: what it says, where its parts are, how it is drawn
//! and what the keyboard does in it.

use std::time::{Duration, Instant};

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::{ThemeTokens, Typography};
use mako_ui::widgets::button::{ButtonLook, ButtonVariant, draw_button};
use mako_ui::widgets::text_field::TextField;
use shell_core::SonariStrings;
use shell_core::i18n::fill;
use shell_core::sonari::settings::PermissionKind;

use super::scene::field_style;

/// How long after appearing a permission ignores clicks, so a page cannot put it under a click
/// that was meant for something else.
const ARM: Duration = Duration::from_millis(500);

const WIDTH: f32 = 420.0;
const PAD: f32 = 20.0;
const GAP: f32 = 8.0;
const BUTTON_H: f32 = 30.0;
const BUTTON_W: f32 = 108.0;
const FIELD_H: f32 = 30.0;
/// Past these many lines a page's message is cut.
const MOST_LINES: usize = 10;
const FIELD_MOST: usize = 2000;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum AskKind {
    Permission(PermissionKind),
    Alert,
    Confirm,
    Prompt { default: String },
    Leave,
    SignIn,
    /// Sonari's own: whether to add an extension, `origin` its name, `message` what it may do.
    Install,
    /// Sonari's own: a shortcut for Favorites, its address and its name typed.
    Shortcut,
    /// Sonari's own: a search engine to add, its address and its name typed.
    Engine,
}

/// What a page asks, as the engine reports it. `request` names it in the answer.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Ask {
    pub request: u64,
    pub tab: u64,
    /// The address asking.
    pub url: String,
    /// The site asking, as shown to the person.
    pub origin: String,
    pub kind: AskKind,
    /// The page's own words (alert, confirm and prompt).
    pub message: String,
}

/// What is told the engine.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Answer {
    Allow,
    Block,
    /// OK, with what was typed for a prompt.
    Accept(String),
    /// Cancel, or the page is gone.
    Cancel,
    SignIn { user: String, password: String },
    /// A name and an address typed (Sonari's own questions; never told the engine).
    Named { name: String, address: String },
    /// An item of the page's context menu.
    Command(i32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    Primary,
    Secondary,
    Field(usize),
}

/// A question on screen.
pub(super) struct Sheet {
    pub ask: Ask,
    pub fields: Vec<TextField>,
    pub focus: Option<Part>,
    pub hover: Option<Part>,
    pub pressed: Option<Part>,
    shown: Instant,
}

impl Sheet {
    pub(super) fn new(ask: Ask, now: Instant) -> Self {
        let fields = match &ask.kind {
            AskKind::Prompt { default } => vec![TextField::new(default, FIELD_MOST)],
            AskKind::SignIn => vec![TextField::new("", 200), TextField::new("", 200)],
            AskKind::Shortcut | AskKind::Engine => vec![TextField::new("", FIELD_MOST), TextField::new("", 200)],
            _ => Vec::new(),
        };
        let mut sheet = Self {
            focus: (!fields.is_empty()).then_some(Part::Field(0)),
            fields,
            ask,
            hover: None,
            pressed: None,
            shown: now,
        };
        if let Some(Part::Field(_)) = sheet.focus {
            sheet.fields[0].select_all();
        }
        sheet
    }

    /// Whether a click counts yet.
    pub(super) fn armed(&self, now: Instant) -> bool {
        !self.grants() || now.duration_since(self.shown) >= ARM
    }

    /// Saying yes gives something away: a permission, or an extension's reach.
    fn grants(&self) -> bool {
        matches!(self.ask.kind, AskKind::Permission(_) | AskKind::Install)
    }

    pub(super) fn has_secondary(&self) -> bool {
        self.ask.kind != AskKind::Alert
    }

    /// What `part` answers, when it is a button.
    pub(super) fn answer(&self, part: Part) -> Option<Answer> {
        match part {
            Part::Primary => Some(match &self.ask.kind {
                AskKind::Permission(_) | AskKind::Install => Answer::Allow,
                AskKind::Prompt { .. } => Answer::Accept(self.text(0)),
                AskKind::SignIn => Answer::SignIn {
                    user: self.text(0),
                    password: self.text(1),
                },
                AskKind::Shortcut | AskKind::Engine => Answer::Named {
                    address: self.text(0),
                    name: self.text(1),
                },
                _ => Answer::Accept(String::new()),
            }),
            Part::Secondary => Some(match self.ask.kind {
                AskKind::Permission(_) => Answer::Block,
                _ => Answer::Cancel,
            }),
            Part::Field(_) => None,
        }
    }

    /// Enter: the focused button, else the sheet's main one. A permission is never granted by a
    /// stray Enter: only by the button that was chosen.
    pub(super) fn enter(&self) -> Option<Answer> {
        match self.focus {
            Some(part @ (Part::Primary | Part::Secondary)) => self.answer(part),
            _ if self.grants() => None,
            _ => self.answer(Part::Primary),
        }
    }

    pub(super) fn escape(&self) -> Answer {
        self.answer(if self.has_secondary() { Part::Secondary } else { Part::Primary })
            .unwrap_or(Answer::Cancel)
    }

    /// Tab (or Shift+Tab, `back`) moves through the fields, then the buttons.
    pub(super) fn cycle(&mut self, back: bool) {
        let mut order: Vec<Part> = (0..self.fields.len()).map(Part::Field).collect();
        if self.has_secondary() {
            order.push(Part::Secondary);
        }
        order.push(Part::Primary);
        let next = match self.focus.and_then(|f| order.iter().position(|&p| p == f)) {
            Some(at) if back => (at + order.len() - 1) % order.len(),
            Some(at) => (at + 1) % order.len(),
            None if back => order.len() - 1,
            None => 0,
        };
        self.focus = Some(order[next]);
    }

    pub(super) fn field_mut(&mut self) -> Option<&mut TextField> {
        match self.focus {
            Some(Part::Field(n)) => self.fields.get_mut(n),
            _ => None,
        }
    }

    fn text(&self, n: usize) -> String {
        self.fields.get(n).map(|f| f.text().to_string()).unwrap_or_default()
    }
}

/// What a sheet says.
pub(super) struct Words {
    pub title: String,
    pub message: String,
    pub labels: Vec<&'static str>,
    pub primary: &'static str,
    pub secondary: &'static str,
}

fn permission_words(t: &SonariStrings, kind: PermissionKind) -> &'static str {
    match kind {
        PermissionKind::Camera => t.perm_camera,
        PermissionKind::Microphone => t.perm_microphone,
        PermissionKind::Location => t.perm_location,
        PermissionKind::Notifications => t.perm_notifications,
        PermissionKind::Sensors => t.perm_sensors,
        PermissionKind::AutoDownloads => t.perm_downloads,
        PermissionKind::FileEditing => t.perm_files,
        PermissionKind::Clipboard => t.perm_clipboard,
        PermissionKind::LocalFonts => t.perm_fonts,
        PermissionKind::Midi => t.perm_midi,
        PermissionKind::WindowManagement => t.perm_windows,
    }
}

pub(super) fn words(t: &SonariStrings, ask: &Ask) -> Words {
    let origin = &ask.origin.as_str();
    let (title, message, labels, primary, secondary) = match &ask.kind {
        AskKind::Permission(kind) => (
            fill(t.ask_permission, &[origin, &permission_words(t, *kind)]),
            String::new(),
            Vec::new(),
            t.ask_allow,
            t.ask_dont_allow,
        ),
        AskKind::Alert | AskKind::Confirm => (
            fill(t.ask_says, &[origin]),
            ask.message.clone(),
            Vec::new(),
            t.ask_ok,
            t.ask_cancel,
        ),
        AskKind::Prompt { .. } => (
            fill(t.ask_says, &[origin]),
            ask.message.clone(),
            vec![""],
            t.ask_ok,
            t.ask_cancel,
        ),
        AskKind::Leave => (
            t.ask_leave_title.to_string(),
            t.ask_leave_message.to_string(),
            Vec::new(),
            t.ask_leave,
            t.ask_stay,
        ),
        AskKind::Install => (
            fill(t.ext_add_title, &[origin]),
            ask.message.clone(),
            Vec::new(),
            t.ext_add,
            t.ask_cancel,
        ),
        AskKind::Shortcut => (
            t.shortcut_title.to_string(),
            String::new(),
            vec![t.shortcut_address, t.shortcut_name],
            t.ext_add,
            t.ask_cancel,
        ),
        AskKind::Engine => (
            t.engine_title.to_string(),
            String::new(),
            vec![t.engine_address, t.shortcut_name],
            t.ext_add,
            t.ask_cancel,
        ),
        AskKind::SignIn => (
            fill(t.ask_sign_in_title, &[origin]),
            t.ask_sign_in_message.to_string(),
            vec![t.ask_user, t.ask_password],
            t.ask_sign_in,
            t.ask_cancel,
        ),
    };
    Words {
        title,
        message,
        labels,
        primary,
        secondary,
    }
}

/// Where a sheet's parts are, in its own layer's coordinates (the layer covers the page).
#[derive(Clone, Debug, Default)]
pub(super) struct Geom {
    pub panel: RectF,
    pub title: Vec<(String, RectF)>,
    pub message: Vec<(String, RectF)>,
    pub labels: Vec<RectF>,
    pub fields: Vec<RectF>,
    pub primary: RectF,
    pub secondary: Option<RectF>,
}

impl Geom {
    pub(super) fn part_at(&self, x: f32, y: f32) -> Option<Part> {
        if self.primary.contains(x, y) {
            return Some(Part::Primary);
        }
        if self.secondary.is_some_and(|r| r.contains(x, y)) {
            return Some(Part::Secondary);
        }
        self.fields.iter().position(|r| r.contains(x, y)).map(Part::Field)
    }
}

/// Splits `text` into lines no wider than `width`, keeping its own line breaks, cutting after
/// `most` lines.
pub(super) fn wrap(text: &str, width: f32, most: usize, measure: &mut dyn FnMut(&str) -> f32) -> Vec<String> {
    let mut lines = Vec::new();
    'all: for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split_whitespace() {
            let joined = if line.is_empty() {
                word.to_string()
            } else {
                format!("{line} {word}")
            };
            if measure(&joined) <= width {
                line = joined;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            // A word wider than the sheet (an address, a key) is cut by characters.
            for ch in word.chars() {
                line.push(ch);
                if measure(&line) > width && line.chars().count() > 1 {
                    line.pop();
                    lines.push(std::mem::take(&mut line));
                    line.push(ch);
                }
                if lines.len() > most {
                    break 'all;
                }
            }
        }
        lines.push(line);
        if lines.len() > most {
            break;
        }
    }
    if lines.len() > most {
        lines.truncate(most);
        if let Some(last) = lines.last_mut() {
            last.push('…');
        }
    }
    lines
}

/// Lays `sheet` out over a page of `page_w` by `page_h` pixels at scale `s`.
pub(super) fn geometry(
    text: &mut TextEngine,
    words: &Words,
    sheet: &Sheet,
    page_w: f32,
    page_h: f32,
    s: f32,
) -> Geom {
    let title_px = (Typography::CARD_TITLE * s).round();
    let body_px = (Typography::BODY * s).round();
    let width = (WIDTH * s).round().min(page_w - 24.0 * s).max(200.0 * s);
    let pad = (PAD * s).round();
    let inner = width - pad * 2.0;
    let gap = (GAP * s).round();
    let title = wrap(&words.title, inner, 3, &mut |t| text.measure_width(t, FontFace::Semibold, title_px));
    let message = wrap(&words.message, inner, MOST_LINES, &mut |t| text.measure_width(t, FontFace::Regular, body_px));
    let title_h = (title_px * 1.45).round();
    let body_h = (body_px * 1.5).round();
    let field_h = (FIELD_H * s).round();
    let button_h = (BUTTON_H * s).round();
    let mut height = pad + title.len() as f32 * title_h;
    if !message.is_empty() {
        height += gap + message.len() as f32 * body_h;
    }
    for label in &words.labels {
        height += gap + if label.is_empty() { 0.0 } else { body_h } + field_h;
    }
    height += (gap * 2.0) + button_h + pad;

    let x = ((page_w - width) * 0.5).round();
    let permission = matches!(sheet.ask.kind, AskKind::Permission(_));
    // A permission sits just under the toolbar, by the address it is about; the rest in the
    // upper part of the page.
    let y = if permission {
        (12.0 * s).round()
    } else {
        ((page_h - height) * 0.3).round().max((12.0 * s).round())
    };
    let panel = RectF::new(x, y, width, height);
    let left = x + pad;
    let mut cursor = y + pad;
    let mut geom = Geom {
        panel,
        ..Geom::default()
    };
    for line in title {
        geom.title.push((line, RectF::new(left, cursor, inner, title_h)));
        cursor += title_h;
    }
    if !message.is_empty() {
        cursor += gap;
        for line in message {
            geom.message.push((line, RectF::new(left, cursor, inner, body_h)));
            cursor += body_h;
        }
    }
    for label in &words.labels {
        cursor += gap;
        if !label.is_empty() {
            geom.labels.push(RectF::new(left, cursor, inner, body_h));
            cursor += body_h;
        }
        geom.fields.push(RectF::new(left, cursor, inner, field_h));
        cursor += field_h;
    }
    cursor += gap * 2.0;
    let button_w = (BUTTON_W * s).round().min((inner - gap) * 0.5);
    geom.primary = RectF::new(left + inner - button_w, cursor, button_w, button_h);
    geom.secondary = sheet
        .has_secondary()
        .then(|| RectF::new(geom.primary.x - gap - button_w, cursor, button_w, button_h));
    geom
}

/// Draws `sheet` into its layer's canvas, which covers the page: a veil, then the panel.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    words: &Words,
    sheet: &Sheet,
    geom: &Geom,
    palette: &ThemeTokens,
    glass: shell_core::GlassProfile,
    s: f32,
) {
    let dark = palette.dark;
    let permission = matches!(sheet.ask.kind, AskKind::Permission(_));
    let whole = RectF::new(0.0, 0.0, canvas.width as f32, canvas.height as f32);
    canvas.fill_rect(whole, if permission { 0x24_000000 } else { 0x59_000000 });
    let radius = (20.0 * s).round();
    super::glass::panel_shadow(canvas, geom.panel, radius, dark, s);
    canvas.fill_rounded_rect(geom.panel, radius, if dark { 0xFF_2C2C2F } else { 0xFF_F9F9FB });
    canvas.stroke_rounded_rect_specular(geom.panel, radius, palette.panel_rim, palette.panel_rim_low);
    let title_px = (Typography::CARD_TITLE * s).round();
    let body_px = (Typography::BODY * s).round();
    for (line, rect) in &geom.title {
        text.draw_text_in_rect(canvas, line, *rect, FontFace::Semibold, title_px, palette.primary);
    }
    for (line, rect) in &geom.message {
        text.draw_text_in_rect(canvas, line, *rect, FontFace::Regular, body_px, with_alpha(palette.primary, 0.75));
    }
    for (label, rect) in words.labels.iter().filter(|l| !l.is_empty()).zip(&geom.labels) {
        text.draw_text_in_rect(canvas, label, *rect, FontFace::Regular, body_px, palette.secondary);
    }
    for (n, (field, rect)) in sheet.fields.iter().zip(&geom.fields).enumerate() {
        let radius = (8.0 * s).round();
        let focused = sheet.focus == Some(Part::Field(n));
        canvas.fill_rounded_rect(*rect, radius, if dark { 0xFF_1C1C1E } else { 0xFF_FFFFFF });
        canvas.stroke_rounded_rect_specular(*rect, radius, with_alpha(palette.primary, 0.16), with_alpha(palette.primary, 0.16));
        if focused {
            canvas.focus_ring(*rect, radius, with_alpha(palette.blue, 0.75), s);
        }
        let secret = sheet.ask.kind == AskKind::SignIn && n == 1;
        let inner = RectF::new(rect.x + 4.0 * s, rect.y, rect.width - 8.0 * s, rect.height);
        let style = field_style(palette, s);
        if secret {
            // The password is drawn as dots; the caret sits after them.
            let dots: String = std::iter::repeat_n('•', field.len()).collect();
            let mut shown = TextField::new(&dots, FIELD_MOST);
            shown.move_to(usize::MAX, false);
            shown.draw(text, canvas, inner, &style, focused, "");
        } else {
            field.draw(text, canvas, inner, &style, focused, "");
        }
    }
    let look = |part: Part| ButtonLook {
        hovered: sheet.hover == Some(part),
        pressed: sheet.pressed == Some(part) && sheet.hover == Some(part),
        focused: sheet.focus == Some(part),
        disabled: false,
    };
    draw_button(canvas, text, geom.primary, words.primary, ButtonVariant::Primary, look(Part::Primary), glass, palette, s);
    if let Some(rect) = geom.secondary {
        draw_button(canvas, text, rect, words.secondary, ButtonVariant::Secondary, look(Part::Secondary), glass, palette, s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(kind: AskKind) -> Sheet {
        Sheet::new(
            Ask {
                request: 1,
                tab: 1,
                url: "https://example.com/".into(),
                origin: "example.com".into(),
                kind,
                message: "hi".into(),
            },
            Instant::now(),
        )
    }

    #[test]
    fn a_stray_enter_never_grants_a_permission() {
        let mut s = sheet(AskKind::Permission(PermissionKind::Camera));
        assert_eq!(s.enter(), None);
        s.focus = Some(Part::Primary);
        assert_eq!(s.enter(), Some(Answer::Allow));
        assert_eq!(s.escape(), Answer::Block);
    }

    #[test]
    fn a_permission_takes_a_moment_before_clicks_count() {
        let s = sheet(AskKind::Permission(PermissionKind::Location));
        assert!(!s.armed(Instant::now()));
        assert!(s.armed(Instant::now() + ARM));
        assert!(sheet(AskKind::Alert).armed(Instant::now()));
    }

    #[test]
    fn an_alert_has_one_button_and_a_prompt_answers_its_text() {
        let alert = sheet(AskKind::Alert);
        assert!(!alert.has_secondary());
        assert_eq!(alert.enter(), Some(Answer::Accept(String::new())));
        assert_eq!(alert.escape(), Answer::Accept(String::new()));
        let prompt = sheet(AskKind::Prompt { default: "abc".into() });
        assert_eq!(prompt.focus, Some(Part::Field(0)));
        assert_eq!(prompt.enter(), Some(Answer::Accept("abc".into())));
        assert_eq!(prompt.escape(), Answer::Cancel);
    }

    #[test]
    fn tab_goes_through_the_fields_then_the_buttons() {
        let mut s = sheet(AskKind::SignIn);
        let mut seen = vec![s.focus.unwrap()];
        for _ in 0..3 {
            s.cycle(false);
            seen.push(s.focus.unwrap());
        }
        assert_eq!(seen, [Part::Field(0), Part::Field(1), Part::Secondary, Part::Primary]);
        s.cycle(false);
        assert_eq!(s.focus, Some(Part::Field(0)));
        s.cycle(true);
        assert_eq!(s.focus, Some(Part::Primary));
    }

    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows sonari_sheet_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNGs to look at"]
    fn sonari_sheet_snapshot() {
        use crate::finder_fonts::Win32FontSource;
        use shell_core::Language;
        use shell_core::i18n::sonari_strings_in;
        use shell_ports::FontSourcePort;
        let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let t = sonari_strings_in(Language::PtBr);
        let (w, h) = (900usize, 460usize);
        let asks = [
            ("permission", AskKind::Permission(PermissionKind::Location), ""),
            ("confirm", AskKind::Confirm, "Tem certeza de que quer excluir este arquivo? Esta ação não pode ser desfeita e o conteúdo se perde para sempre."),
            ("signin", AskKind::SignIn, ""),
            ("install", AskKind::Install, "Ela pode:\n•  Ler e alterar todos os seus dados em todos os sites\n•  Ver as abas abertas e seus endereços\n•  Gerenciar seus downloads"),
        ];
        for (name, kind, message) in asks {
            for dark in [true, false] {
                let mut text = TextEngine::from_system_fonts(&Win32FontSource.load_ui_fonts());
                let mut sheet = sheet(kind.clone());
                sheet.ask.message = message.into();
                if name == "install" {
                    sheet.ask.origin = "uBlock Origin Lite".into();
                }
                if let Some(field) = sheet.fields.get_mut(0) {
                    field.set_text("maria");
                }
                if let Some(field) = sheet.fields.get_mut(1) {
                    field.set_text("segredo");
                }
                let words = words(t, &sheet.ask);
                let geom = geometry(&mut text, &words, &sheet, w as f32, h as f32, 1.0);
                let palette = ThemeTokens::from_appearance(&shell_core::Appearance::default(), dark);
                let mut px = vec![0u32; w * h];
                {
                    let mut canvas = Canvas::new(&mut px, w, h);
                    draw(&mut canvas, &mut text, &words, &sheet, &geom, &palette, shell_core::GlassProfile::default(), 1.0);
                }
                let back = if dark { 30u32 } else { 236 };
                let rgb: Vec<u8> = px
                    .iter()
                    .flat_map(|&p| {
                        let a = p >> 24;
                        let mix = |c: u32| (c + back * (255 - a) / 255).min(255) as u8;
                        [mix((p >> 16) & 255), mix((p >> 8) & 255), mix(p & 255)]
                    })
                    .collect();
                let file = format!("sonari-sheet-{name}-{}.png", if dark { "dark" } else { "light" });
                std::fs::write(dir.join(file), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
            }
        }
    }

    #[test]
    fn long_text_wraps_and_is_cut() {
        let mut measure = |t: &str| t.chars().count() as f32;
        assert_eq!(wrap("aaa bbb ccc", 7.0, 10, &mut measure), ["aaa bbb", "ccc"]);
        assert_eq!(wrap("abcdefgh", 3.0, 10, &mut measure), ["abc", "def", "gh"]);
        assert_eq!(wrap("one\ntwo", 10.0, 10, &mut measure), ["one", "two"]);
        let cut = wrap("a b c d e f", 1.0, 3, &mut measure);
        assert_eq!(cut.len(), 3);
        assert!(cut[2].ends_with('…'));
    }
}
