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

use super::app_sheet::NewApp;
use super::favorites::FavoriteAsk;
use super::prefs_work::{Gone, RemoveAsk};
use super::profile_sheet::NewProfile;
use super::tab_groups::GroupAsk;
use shell_core::sonari::settings::CustomEngine;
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
/// An alert's width, icon and small text, in DIPs.
const ALERT_W: f32 = 280.0;
const ALERT_ICON: f32 = 76.0;
const ALERT_TEXT: f32 = 12.0;
/// A question with its words on the left, as macOS 26 lays its alerts out, in DIPs: its width, the
/// width it may take in a low window, how far in its words and its buttons are, its icon, and its
/// title's and its message's sizes and lines.
const ASIDE_W: f32 = 288.0;
const ASIDE_LOW_W: f32 = 396.0;
const ASIDE_WORDS: f32 = 22.0;
const ASIDE_BUTTONS: f32 = 16.0;
const ASIDE_ICON: f32 = 64.0;
const ASIDE_TITLE: (f32, f32) = (13.0, 16.0);
const ASIDE_TEXT: (f32, f32) = (11.0, 14.0);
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
    /// Sonari's own: a search engine to add, its address and its name typed, or one to change, as
    /// it was.
    Engine(Option<CustomEngine>),
    /// Sonari's own: whether to remove extensions.
    Remove(RemoveAsk),
    /// Sonari's own: a site wants to open an app with a link (`url`, `roblox-player:…`), `app`
    /// the app's name as Windows has it and `site` the address asking.
    OpenApp { app: String, site: String },
    /// Sonari's own: something about Favorites.
    Favorite(FavoriteAsk),
    /// Sonari's own: whether a site may put files on this PC, in the middle of the page.
    Files,
    /// Sonari's own: whether to delete a Tab Group with pages in it.
    Group(GroupAsk),
    /// Sonari's own: its last window closes with this many files still coming, all of which can go
    /// on another day when `kept`.
    Downloads { files: usize, kept: bool },
    /// Sonari's own: whether to start again for its new version, with what that costs: files still
    /// coming, private windows.
    Restart { files: bool, private: bool },
    /// Sonari's own: whether to keep the password just sent, in the middle of the page as a Mac's
    /// alert.
    Password(Login),
    /// Sonari's own: what a profile to be made is like.
    Profile(NewProfile),
    /// Sonari's own: what the app to be made of a site is like.
    App(Box<NewApp>),
    /// Sonari's own, and only to be read: what a section of the settings is, `origin` its name and
    /// `message` what there is to know.
    Help,
}

/// A password just sent to a site, and whether it is another one than was saved for it.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Login {
    pub origin: String,
    pub username: String,
    pub password: String,
    pub update: bool,
}

/// The password never gets into a log.
impl std::fmt::Debug for Login {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct(stringify!(Login)).field("origin", &self.origin).field("update", &self.update).finish_non_exhaustive()
    }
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
    /// Yes to what is waiting, and asked again the next time (Sonari's own; the engine is told
    /// [`Answer::Allow`]).
    Once,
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
    /// The answer between the two ("never", "only this time"), where a question has one.
    Third,
    Field(usize),
    /// The sheet's box to tick ("always allow").
    Check,
    /// Of the profile to be made: a symbol, what brings all of them out, the well of its colour, a
    /// colour of those that come out of it, whether it shares the first's Favorites, and which folder
    /// of them.
    Mark(usize),
    MoreMarks,
    Colour,
    Tint(usize),
    Share(bool),
    Folder,
    /// Of the app to be made: whose login it uses, a picture for its icon, and the site's own again.
    Login,
    Picture,
    SitePicture,
}

impl Part {
    /// Whether it is one of those a profile or an app is chosen by: the space bar uses it, and the
    /// arrows go from one to another.
    pub(super) fn is_choice(self) -> bool {
        matches!(self, Self::Mark(_) | Self::MoreMarks | Self::Colour | Self::Tint(_) | Self::Share(_) | Self::Folder | Self::Login | Self::Picture | Self::SitePicture)
    }
}

/// The side of an app's icon over its question, in DIPs.
const APP_ICON: f32 = 48.0;

/// A question on screen.
pub(super) struct Sheet {
    pub ask: Ask,
    pub fields: Vec<TextField>,
    pub focus: Option<Part>,
    pub hover: Option<Part>,
    pub pressed: Option<Part>,
    /// Its box is ticked.
    pub checked: bool,
    shown: Instant,
}

impl Sheet {
    pub(super) fn new(ask: Ask, now: Instant) -> Self {
        let fields = match &ask.kind {
            AskKind::Prompt { default } => vec![TextField::new(default, FIELD_MOST)],
            AskKind::SignIn => vec![TextField::new("", 200), TextField::new("", 200)],
            AskKind::Engine(Some(was)) => vec![TextField::new(&was.address, FIELD_MOST), TextField::new(&was.name, 200)],
            AskKind::Shortcut | AskKind::Engine(None) => vec![TextField::new("", FIELD_MOST), TextField::new("", 200)],
            AskKind::Profile(_) => vec![TextField::new("", shell_core::sonari::profiles::LONGEST)],
            AskKind::App(new) => vec![TextField::new(&new.name, shell_core::sonari::web_apps::LONGEST), TextField::new(&new.start, FIELD_MOST)],
            AskKind::Favorite(what) => what.fields().iter().map(|text| TextField::new(text, FIELD_MOST)).collect(),
            _ => Vec::new(),
        };
        let mut sheet = Self {
            focus: (!fields.is_empty()).then_some(Part::Field(0)),
            fields,
            ask,
            hover: None,
            pressed: None,
            checked: false,
            shown: now,
        };
        if let Some(Part::Field(_)) = sheet.focus {
            sheet.fields[0].select_all();
        }
        sheet
    }

    /// Whether a click counts yet.
    pub(super) fn armed(&self, now: Instant) -> bool {
        // A password is asked about by the very Enter that sent it, which may still be repeating.
        !(self.grants() || self.is_alert()) || now.duration_since(self.shown) >= ARM
    }

    /// Saying yes does away with a profile and all that is in it.
    fn is_for_good(&self) -> bool {
        matches!(&self.ask.kind, AskKind::Remove(asked) if matches!(asked.what, Gone::Profile | Gone::LastProfile | Gone::App { own: true } | Gone::AppData { .. }))
    }

    /// Saying yes gives something away: a permission, an extension's reach, a program run.
    fn grants(&self) -> bool {
        matches!(self.ask.kind, AskKind::Permission(_) | AskKind::Install | AskKind::OpenApp { .. } | AskKind::Files)
    }

    /// Whether it is laid out as a Mac's alert: in the middle of the page, its icon over its words.
    pub(super) fn is_alert(&self) -> bool {
        matches!(self.ask.kind, AskKind::Password(_) | AskKind::Files)
    }

    /// Whether it is an alert with its words on the left; the others have them on one axis with the
    /// icon. Both have three answers, one under the other.
    fn is_aside(&self) -> bool {
        matches!(self.ask.kind, AskKind::Files)
    }

    /// Whether the sheet has a box to tick.
    pub(super) fn has_check(&self) -> bool {
        matches!(self.ask.kind, AskKind::OpenApp { .. })
    }

    pub(super) fn has_secondary(&self) -> bool {
        !matches!(self.ask.kind, AskKind::Alert | AskKind::Help)
    }

    /// The first field that still has to be filled in before Sonari's own question can be said
    /// yes to: its main button stays off until then.
    pub(super) fn missing(&self) -> Option<usize> {
        let needed = match &self.ask.kind {
            AskKind::App(_) => return super::app_sheet::missing(&self.text(0), &self.text(1)),
            AskKind::Shortcut | AskKind::Engine(_) => 0,
            AskKind::Favorite(FavoriteAsk::Add { .. } | FavoriteAsk::Edit { .. }) => 1,
            AskKind::Favorite(FavoriteAsk::Rename { .. }) | AskKind::Profile(_) => 0,
            _ => return None,
        };
        self.text(needed).trim().is_empty().then_some(needed)
    }

    /// What `part` answers, when it is a button that is on.
    pub(super) fn answer(&self, part: Part) -> Option<Answer> {
        match part {
            Part::Primary if self.missing().is_some() => None,
            Part::Primary => Some(match &self.ask.kind {
                AskKind::Permission(_) | AskKind::Install | AskKind::Group(_) | AskKind::Remove(_) | AskKind::OpenApp { .. } | AskKind::Password(_) | AskKind::Files => Answer::Allow,
                AskKind::Prompt { .. } => Answer::Accept(self.text(0)),
                AskKind::SignIn => Answer::SignIn {
                    user: self.text(0),
                    password: self.text(1),
                },
                AskKind::Shortcut | AskKind::Engine(_) => Answer::Named {
                    address: self.text(0),
                    name: self.text(1),
                },
                AskKind::Favorite(_) if self.fields.is_empty() => Answer::Allow,
                AskKind::Profile(_) => Answer::Named {
                    name: self.text(0),
                    address: String::new(),
                },
                AskKind::Favorite(_) | AskKind::App(_) => Answer::Named {
                    name: self.text(0),
                    address: self.text(1),
                },
                _ => Answer::Accept(String::new()),
            }),
            Part::Secondary => Some(match self.ask.kind {
                // For these no is an answer of its own: Escape only takes the question away.
                AskKind::Permission(_) | AskKind::Downloads { .. } => Answer::Block,
                _ => Answer::Cancel,
            }),
            Part::Third => match self.ask.kind {
                AskKind::Files => Some(Answer::Once),
                AskKind::Password(_) => Some(Answer::Block),
                _ => None,
            },
            Part::Field(_) | Part::Check | Part::Mark(_) | Part::MoreMarks | Part::Colour | Part::Tint(_) | Part::Share(_) | Part::Folder | Part::Login | Part::Picture | Part::SitePicture => None,
        }
    }

    /// Enter: the focused button, else the sheet's main one. A permission is never granted by a
    /// stray Enter: only by the button that was chosen. Files are let come by it, as on a Mac, once
    /// the question has been there for a moment ([`Sheet::armed`]). Nor does it delete a profile, with
    /// all that is in it.
    pub(super) fn enter(&self) -> Option<Answer> {
        match self.focus {
            Some(part @ (Part::Primary | Part::Secondary | Part::Third)) => self.answer(part),
            _ if self.grants() && !self.is_aside() || self.is_for_good() => None,
            _ => self.answer(Part::Primary),
        }
    }

    /// Whether one of its buttons has the keyboard.
    pub(super) fn on_button(&self) -> bool {
        matches!(self.focus, Some(Part::Primary | Part::Secondary | Part::Third))
    }

    pub(super) fn escape(&self) -> Answer {
        // Closing is chosen, never fallen into.
        if matches!(self.ask.kind, AskKind::Downloads { .. }) {
            return Answer::Cancel;
        }
        self.answer(if self.has_secondary() { Part::Secondary } else { Part::Primary })
            .unwrap_or(Answer::Cancel)
    }

    /// Tab (or Shift+Tab, `back`) moves through the fields, then the buttons.
    pub(super) fn cycle(&mut self, back: bool) {
        let mut order: Vec<Part> = (0..self.fields.len()).map(Part::Field).collect();
        if let AskKind::Profile(new) = &self.ask.kind {
            order.extend(new.stops());
        }
        if let AskKind::App(new) = &self.ask.kind {
            order.extend(new.stops());
        }
        let stacked = self.is_alert();
        if stacked {
            order.extend([Part::Primary, Part::Third]);
        }
        if self.has_check() {
            order.push(Part::Check);
        }
        if self.has_secondary() {
            order.push(Part::Secondary);
        }
        if self.missing().is_none() && !stacked {
            order.push(Part::Primary);
        }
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
    pub third: &'static str,
    /// The box to tick, when the sheet has one.
    pub check: Option<&'static str>,
}

pub(super) fn permission_words(t: &SonariStrings, kind: PermissionKind) -> &'static str {
    match kind {
        PermissionKind::Camera => t.perm_camera,
        PermissionKind::Microphone => t.perm_microphone,
        PermissionKind::Location => t.perm_location,
        PermissionKind::Notifications => t.perm_notifications,
        PermissionKind::Sensors => t.perm_sensors,
        PermissionKind::Downloads => t.perm_downloads,
        PermissionKind::FileEditing => t.perm_files,
        PermissionKind::Clipboard => t.perm_clipboard,
        PermissionKind::LocalFonts => t.perm_fonts,
        PermissionKind::Midi => t.perm_midi,
        PermissionKind::WindowManagement => t.perm_windows,
        PermissionKind::Screen => t.perm_screen,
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
        AskKind::Engine(was) => (
            if was.is_some() { t.engine_edit_title } else { t.engine_title }.to_string(),
            String::new(),
            vec![t.engine_address, t.shortcut_name],
            if was.is_some() { t.engine_save } else { t.ext_add },
            t.ask_cancel,
        ),
        AskKind::Profile(_) => (String::new(), String::new(), Vec::new(), t.profile_create, t.ask_cancel),
        AskKind::App(_) => (t.app_sheet_title.to_string(), t.app_sheet_text.to_string(), Vec::new(), t.app_add_button, t.ask_cancel),
        AskKind::Help => (ask.origin.clone(), ask.message.clone(), Vec::new(), t.ask_ok, t.ask_cancel),
        AskKind::Favorite(what) => {
            let (title, message, primary) = what.words(t);
            let labels = [t.shortcut_name, t.shortcut_address].into_iter().take(what.fields().len()).collect();
            (title, message, labels, primary, t.ask_cancel)
        }
        AskKind::Group(what) => {
            let (title, message, primary) = what.words(t);
            (title, message, Vec::new(), primary, t.ask_cancel)
        }
        AskKind::Remove(what) => {
            let (title, message, primary) = what.words(t);
            (title, message, Vec::new(), primary, t.ask_cancel)
        }
        AskKind::Password(login) => {
            let site = shell_core::sonari::autofill::site_of(&login.origin);
            let who = if login.username.is_empty() { site.to_string() } else { fill(t.password_for_site, &[&login.username, &site]) };
            (
                if login.update { t.password_update_title } else { t.password_save_title }.to_string(),
                format!("{who}\n{}", t.password_save_message),
                Vec::new(),
                if login.update { t.password_update } else { t.password_save },
                t.password_not_now,
            )
        }
        AskKind::Files => (
            fill(t.ask_downloads_title, &[origin]),
            fill(t.ask_downloads_message, &[&t.pane_websites]),
            Vec::new(),
            t.ask_allow_always,
            t.ask_cancel,
        ),
        AskKind::Downloads { files, kept } => (
            if *files == 1 { t.downloads_leaving_one.to_string() } else { fill(t.downloads_leaving_many, &[files]) },
            if *kept { t.downloads_leaving_kept } else { t.downloads_leaving_message }.to_string(),
            Vec::new(),
            t.downloads_stay,
            t.downloads_leave,
        ),
        AskKind::Restart { files, private } => {
            let said = [Some(t.update_restart_tabs), files.then_some(t.update_restart_files), private.then_some(t.update_restart_private)];
            (
                t.update_restart_title.to_string(),
                said.into_iter().flatten().collect::<Vec<_>>().join("\n"),
                Vec::new(),
                t.update_restart,
                t.ask_cancel,
            )
        }
        AskKind::SignIn => (
            fill(t.ask_sign_in_title, &[origin]),
            t.ask_sign_in_message.to_string(),
            vec![t.ask_user, t.ask_password],
            t.ask_sign_in,
            t.ask_cancel,
        ),
        AskKind::OpenApp { app, .. } => (
            fill(t.app_open_title, &[app]),
            fill(t.app_open_message, &[origin]),
            Vec::new(),
            t.app_open,
            t.ask_cancel,
        ),
    };
    let check = matches!(ask.kind, AskKind::OpenApp { .. }).then_some(t.app_always);
    Words {
        title,
        message,
        labels,
        primary,
        secondary,
        third: match ask.kind {
            AskKind::Files => t.ask_allow_once,
            _ => t.password_never,
        },
        check,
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
    pub third: Option<RectF>,
    /// The app's icon over the title, and the box to tick with its words.
    pub icon: Option<RectF>,
    pub check: Option<RectF>,
    /// What a sheet has besides, of which there is no more than one kind.
    pub parts: Vec<(Part, RectF)>,
}

impl Geom {
    pub(super) fn part_at(&self, x: f32, y: f32) -> Option<Part> {
        if self.primary.contains(x, y) {
            return Some(Part::Primary);
        }
        if self.secondary.is_some_and(|r| r.contains(x, y)) {
            return Some(Part::Secondary);
        }
        if self.third.is_some_and(|r| r.contains(x, y)) {
            return Some(Part::Third);
        }
        if self.check.is_some_and(|r| r.contains(x, y)) {
            return Some(Part::Check);
        }
        let other = self.parts.iter().find(|(_, r)| r.contains(x, y)).map(|(part, _)| *part);
        other.or_else(|| self.fields.iter().position(|r| r.contains(x, y)).map(Part::Field))
    }
}

/// Splits `text` into lines no wider than `width`, keeping its own line breaks, cutting after
/// `most` lines.
pub(crate) fn wrap(text: &str, width: f32, most: usize, measure: &mut dyn FnMut(&str) -> f32) -> Vec<String> {
    let mut lines = Vec::new();
    'all: for paragraph in text.lines() {
        let mut line = String::new();
        // A space that does not break holds its words together ("Quitter ?").
        let breaks = |ch: char| ch.is_whitespace() && !matches!(ch, '\u{a0}' | '\u{202f}');
        for word in paragraph.split(breaks).filter(|word| !word.is_empty()) {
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

/// Lays a Mac's alert out in the middle of a page: its icon, its words and its buttons, all on one
/// axis.
fn alert_geometry(text: &mut TextEngine, words: &Words, page_w: f32, page_h: f32, s: f32) -> Geom {
    let title_px = (Typography::CARD_TITLE * s).round();
    let small_px = (ALERT_TEXT * s).round();
    let edge = (12.0 * s).round();
    let width = (ALERT_W * s).round().min(page_w - edge * 2.0).max(180.0 * s);
    let pad = (18.0 * s).round();
    let inner = width - pad * 2.0;
    let gap = (GAP * s).round();
    let title = wrap(&words.title, inner, 2, &mut |t| text.measure_width(t, FontFace::Semibold, title_px));
    let message = wrap(&words.message, inner, 5, &mut |t| text.measure_width(t, FontFace::Regular, small_px));
    let (title_h, line_h) = ((title_px * 1.35).round(), (small_px * 1.45).round());
    let button_h = (32.0 * s).round();
    let words_h = title.len() as f32 * title_h + (6.0 * s).round() + message.len() as f32 * line_h;
    let buttons_h = button_h * 3.0 + gap * 2.0;
    let rest = pad * 2.0 + words_h + (16.0 * s).round() + buttons_h;
    // In a low window the icon gives way before anything the person has to read or press.
    let icon = (ALERT_ICON * s).round().min((page_h - edge * 2.0 - rest - gap).max(0.0));
    let icon = if icon < 32.0 * s { 0.0 } else { icon };
    let height = rest + if icon > 0.0 { icon + gap } else { 0.0 };
    let x = ((page_w - width) * 0.5).round();
    let y = ((page_h - height) * 0.5).round().max((8.0 * s).round());
    let mut geom = Geom { panel: RectF::new(x, y, width, height), ..Geom::default() };
    let left = x + pad;
    let mut cursor = y + pad;
    if icon > 0.0 {
        geom.icon = Some(RectF::new((x + (width - icon) * 0.5).round(), cursor, icon, icon));
        cursor += icon + gap;
    }
    for line in title {
        geom.title.push((line, RectF::new(left, cursor, inner, title_h)));
        cursor += title_h;
    }
    cursor += (6.0 * s).round();
    for line in message {
        geom.message.push((line, RectF::new(left, cursor, inner, line_h)));
        cursor += line_h;
    }
    cursor += (16.0 * s).round();
    let button = |n: f32| RectF::new(left, cursor + (button_h + gap) * n, inner, button_h);
    geom.primary = button(0.0);
    geom.third = Some(button(1.0));
    geom.secondary = Some(button(2.0));
    geom
}

/// Lays an alert out as macOS 26 does one with three answers: its icon, its title and its message
/// down the left, and the answers one under the other below them, the main one first.
fn aside_geometry(text: &mut TextEngine, words: &Words, icon: f32, page_w: f32, page_h: f32, s: f32) -> Geom {
    let px = |v: f32| (v * s).round();
    let edge = px(12.0);
    let (title_px, title_h) = (px(ASIDE_TITLE.0), px(ASIDE_TITLE.1));
    let (text_px, text_h) = (px(ASIDE_TEXT.0), px(ASIDE_TEXT.1));
    let button_h = px(28.0);
    // The room over the words, under the title, over the answers, between them and under them.
    let mut lay = |most: f32, [top, under, over, between, foot]: [f32; 5]| {
        let width = px(most).min(page_w - edge * 2.0).max(180.0 * s);
        let inner = width - px(ASIDE_WORDS) * 2.0;
        let title = wrap(&words.title, inner, 4, &mut |t| text.measure_width(t, FontFace::Semibold, title_px));
        let message = wrap(&words.message, inner, 5, &mut |t| text.measure_width(t, FontFace::Regular, text_px));
        let words_h = title.len() as f32 * title_h + px(under) + message.len() as f32 * text_h;
        let rest = px(top) + words_h + px(over) + button_h * 3.0 + px(between) * 2.0 + px(foot);
        (width, inner, title, message, rest, [top, under, over, between, foot].map(px))
    };
    let mut laid = lay(ASIDE_W, [20.0, 10.0, 16.0, GAP, ASIDE_BUTTONS]);
    // In a low window it takes the page's width, so that its answers are still all in it.
    if laid.4 > page_h - edge * 2.0 {
        laid = lay(ASIDE_LOW_W, [14.0, 6.0, 10.0, 6.0, 12.0]);
    }
    let (width, inner, title, message, rest, [top, under, over, between, foot]) = laid;
    // The icon gives way before anything the person has to read or press.
    let icon = px(icon).min((page_h - edge * 2.0 - rest - px(16.0)).max(0.0));
    let icon = if icon < 32.0 * s { 0.0 } else { icon };
    let height = rest + if icon > 0.0 { icon + px(16.0) } else { 0.0 };
    let x = ((page_w - width) * 0.5).round();
    let y = ((page_h - height) * 0.5).round().max(px(8.0));
    let mut geom = Geom { panel: RectF::new(x, y, width, height), ..Geom::default() };
    let left = x + px(ASIDE_WORDS);
    let mut cursor = y + top;
    if icon > 0.0 {
        geom.icon = Some(RectF::new(left, cursor, icon, icon));
        cursor += icon + px(16.0);
    }
    for line in title {
        geom.title.push((line, RectF::new(left, cursor, inner, title_h)));
        cursor += title_h;
    }
    cursor += under;
    for line in message {
        geom.message.push((line, RectF::new(left, cursor, inner, text_h)));
        cursor += text_h;
    }
    cursor += over;
    let button = |n: f32| RectF::new(x + px(ASIDE_BUTTONS), cursor + (button_h + between) * n, width - px(ASIDE_BUTTONS) * 2.0, button_h);
    geom.primary = button(0.0);
    geom.third = Some(button(1.0));
    geom.secondary = Some(button(2.0));
    debug_assert!(geom.panel.bottom() - button(2.0).bottom() - foot < 1.0);
    geom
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
    if sheet.is_aside() {
        // A site is asked about beside the browser's icon; a language with its words alone, as on a Mac.
        let icon = if sheet.ask.kind == AskKind::Files { ASIDE_ICON } else { 0.0 };
        return aside_geometry(text, words, icon, page_w, page_h, s);
    }
    if sheet.is_alert() {
        return alert_geometry(text, words, page_w, page_h, s);
    }
    let title_px = (Typography::CARD_TITLE * s).round();
    let body_px = (Typography::BODY * s).round();
    let width = (WIDTH * s).round().min(page_w - 24.0 * s).max(200.0 * s);
    let pad = (PAD * s).round();
    let inner = width - pad * 2.0;
    let gap = (GAP * s).round();
    let title = wrap(&words.title, inner, 3, &mut |t| text.measure_width(t, FontFace::Semibold, title_px));
    // What was written here is never cut.
    let most = if sheet.ask.kind == AskKind::Help { 40 } else { MOST_LINES };
    let message = wrap(&words.message, inner, most, &mut |t| text.measure_width(t, FontFace::Regular, body_px));
    let title_h = (title_px * 1.45).round();
    let body_h = (body_px * 1.5).round();
    let field_h = (FIELD_H * s).round();
    let button_h = (BUTTON_H * s).round();
    let app = matches!(sheet.ask.kind, AskKind::OpenApp { .. });
    let icon_side = (APP_ICON * s).round();
    let check_h = (24.0 * s).round();
    let mut height = pad + title.len() as f32 * title_h;
    if app {
        height += icon_side + gap;
    }
    if words.check.is_some() {
        height += gap + check_h;
    }
    if !message.is_empty() {
        height += gap + message.len() as f32 * body_h;
    }
    for label in &words.labels {
        height += gap + if label.is_empty() { 0.0 } else { body_h } + field_h;
    }
    height += (gap * 2.0) + button_h + pad;

    let x = ((page_w - width) * 0.5).round();
    let permission = matches!(sheet.ask.kind, AskKind::Permission(_) | AskKind::OpenApp { .. });
    // A permission (and a site's app) sits just under the toolbar, by the address it is about;
    // the rest in the upper part of the page.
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
    if app {
        // The app's own icon over the title, as a Mac's question about an app has it.
        geom.icon = Some(RectF::new(left, cursor, icon_side, icon_side));
        cursor += icon_side + gap;
    }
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
    if words.check.is_some() {
        cursor += gap;
        geom.check = Some(RectF::new(left - 4.0 * s, cursor, inner + 8.0 * s, check_h));
        cursor += check_h;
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
    // Two of one width, wide enough for the longer caption.
    let widest = [&words.primary, &words.secondary]
        .into_iter()
        .map(|caption| text.measure_width(caption, FontFace::Semibold, body_px))
        .fold(0.0, f32::max);
    let button_w = (BUTTON_W * s).max(widest + 32.0 * s).round().min((inner - gap) * 0.5);
    geom.primary = RectF::new(left + inner - button_w, cursor, button_w, button_h);
    geom.secondary = sheet
        .has_secondary()
        .then(|| RectF::new(geom.primary.x - gap - button_w, cursor, button_w, button_h));
    geom
}

/// The radius of a sheet's corners.
pub(super) fn panel_radius(sheet: &Sheet, s: f32) -> f32 {
    let dips = if sheet.is_alert() {
        26.0
    } else if matches!(sheet.ask.kind, AskKind::Profile(_) | AskKind::App(_)) {
        22.0
    } else {
        20.0
    };
    (dips * s).round()
}

/// What dims the page behind `sheet`.
pub(super) fn veil(sheet: &Sheet) -> u32 {
    let permission = matches!(sheet.ask.kind, AskKind::Permission(_) | AskKind::OpenApp { .. });
    if permission || sheet.is_alert() { 0x24_000000 } else { 0x59_000000 }
}

/// The tick of a ticked box, in two strokes, over the box at `rect`.
pub(super) fn draw_tick(canvas: &mut Canvas<'_>, rect: RectF, argb: u32, s: f32) {
    let at = |x: f32, y: f32| (rect.x + rect.width * x, rect.y + rect.width * y);
    super::marks::stroke(canvas, at(0.26, 0.52), at(0.43, 0.69), 1.8 * s, argb);
    super::marks::stroke(canvas, at(0.43, 0.69), at(0.75, 0.33), 1.8 * s, argb);
}

/// Draws what lies on `sheet` into its layer's canvas, which covers the page. The veil and the glass
/// are the layer's.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    words: &Words,
    sheet: &Sheet,
    geom: &Geom,
    icon: Option<&shell_core::IconBitmap>,
    pending: bool,
    palette: &ThemeTokens,
    glass: shell_core::GlassProfile,
    s: f32,
) {
    let dark = palette.dark;
    let alert = sheet.is_alert();
    // Words on one axis with the icon over them, or down the left.
    let centred = alert && !sheet.is_aside();
    let title_px = (if sheet.is_aside() { ASIDE_TITLE.0 } else { Typography::CARD_TITLE } * s).round();
    let small_px = (if sheet.is_aside() { ASIDE_TEXT.0 } else { ALERT_TEXT } * s).round();
    let body_px = (Typography::BODY * s).round();
    if let Some(rect) = geom.icon {
        match icon {
            Some(icon) => canvas.blit_bitmap(icon, rect, 1.0),
            // Still being read.
            None if pending => {}
            None => {
                // No icon of its own: an app's rounded square in the accent.
                canvas.fill_rounded_rect(rect, (rect.height * 0.22).round(), with_alpha(palette.blue, 0.9));
            }
        }
    }
    for (line, rect) in &geom.title {
        if centred {
            text.draw_text_centered(canvas, line, *rect, FontFace::Semibold, title_px, palette.primary);
        } else {
            text.draw_text_in_rect(canvas, line, *rect, FontFace::Semibold, title_px, palette.primary);
        }
    }
    let ink = with_alpha(palette.primary, 0.75);
    for (line, rect) in &geom.message {
        if centred {
            text.draw_text_centered(canvas, line, *rect, FontFace::Regular, small_px, ink);
        } else {
            text.draw_text_in_rect(canvas, line, *rect, FontFace::Regular, if alert { small_px } else { body_px }, ink);
        }
    }
    for (label, rect) in words.labels.iter().filter(|l| !l.is_empty()).zip(&geom.labels) {
        text.draw_text_in_rect(canvas, label, *rect, FontFace::Regular, body_px, palette.secondary);
    }
    for (n, (field, rect)) in sheet.fields.iter().zip(&geom.fields).enumerate() {
        let radius = (8.0 * s).round();
        let focused = sheet.focus == Some(Part::Field(n));
        canvas.fill_rounded_rect(*rect, radius, if dark { super::night::dusk(0xFF_1C1C1E) } else { 0xFF_FFFFFF });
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
    if let (Some(row), Some(words)) = (geom.check, words.check) {
        // A Mac's tick box: an accent square with a check when ticked, a hairline one when not.
        let side = (16.0 * s).round();
        let tick = RectF::new(row.x + 4.0 * s, (row.center_y() - side * 0.5).round(), side, side);
        let radius = (4.0 * s).round();
        let lit = sheet.hover == Some(Part::Check);
        if sheet.checked {
            canvas.fill_rounded_rect(tick, radius, palette.blue);
            draw_tick(canvas, tick, 0xFF_FFFFFF, s);
        } else {
            canvas.fill_rounded_rect(tick, radius, if dark { super::night::dusk(0xFF_1C1C1E) } else { 0xFF_FFFFFF });
            let edge = with_alpha(palette.primary, if lit { 0.38 } else { 0.24 });
            canvas.stroke_rounded_rect_specular(tick, radius, edge, edge);
        }
        if sheet.focus == Some(Part::Check) {
            canvas.focus_ring(tick, radius, with_alpha(palette.blue, 0.75), s);
        }
        let label = RectF::new(tick.right() + 8.0 * s, row.y, row.right() - tick.right() - 8.0 * s, row.height);
        text.draw_text_in_rect(canvas, words, label, FontFace::Regular, body_px, palette.primary);
    }
    let look = |part: Part| ButtonLook {
        hovered: sheet.hover == Some(part),
        pressed: sheet.pressed == Some(part) && sheet.hover == Some(part),
        focused: sheet.focus == Some(part),
        disabled: part == Part::Primary && sheet.missing().is_some(),
    };
    if sheet.is_for_good() {
        // Red, as on a Mac, and not the look of the one Enter presses: it does not.
        let (red, ink, much) = if dark { (0xFF_8E1420, 0xFF_FF6961, [0.62, 0.76, 0.9]) } else { (0xFF_FF3B30, 0xFF_D70015, [0.22, 0.3, 0.4]) };
        let [control, control_hover, control_pressed] = much.map(|much| with_alpha(red, much));
        let palette = ThemeTokens { control, control_hover, control_pressed, primary: ink, ..*palette };
        draw_button(canvas, text, geom.primary, words.primary, ButtonVariant::Secondary, look(Part::Primary), glass, &palette, s);
    } else {
        draw_button(canvas, text, geom.primary, words.primary, ButtonVariant::Primary, look(Part::Primary), glass, palette, s);
    }
    if let Some(rect) = geom.secondary {
        draw_button(canvas, text, rect, words.secondary, ButtonVariant::Secondary, look(Part::Secondary), glass, palette, s);
    }
    if let Some(rect) = geom.third {
        draw_button(canvas, text, rect, words.third, ButtonVariant::Secondary, look(Part::Third), glass, palette, s);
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

    fn login() -> Login {
        Login { origin: "https://character.ai".into(), username: "ana@example.com".into(), password: "segredo".into(), update: false }
    }

    #[test]
    fn closing_with_files_coming_is_chosen_by_its_button_and_nothing_else() {
        let s = sheet(AskKind::Downloads { files: 1, kept: true });
        assert_eq!(s.answer(Part::Secondary), Some(Answer::Block), "Close Sonari");
        for other in [s.escape(), s.enter().unwrap(), s.answer(Part::Primary).unwrap()] {
            assert_ne!(other, Answer::Block);
        }
    }

    #[test]
    fn a_password_is_asked_about_in_the_middle_with_its_three_answers() {
        use crate::finder_fonts::Win32FontSource;
        use shell_core::Language;
        use shell_core::i18n::sonari_strings_in;
        use shell_ports::FontSourcePort;
        let mut text = TextEngine::from_system_fonts(&Win32FontSource.load_ui_fonts());
        let mut s = sheet(AskKind::Password(login()));
        for (lang, scale) in [(Language::PtBr, 1.0), (Language::EnUs, 1.5), (Language::PtBr, 2.0)] {
            let words = words(sonari_strings_in(lang), &s.ask);
            assert!(words.message.contains("ana@example.com") && !words.message.contains("segredo"));
            for (w, h) in [(1280.0, 720.0), (420.0, 260.0)] {
                let (w, h) = (w * scale, h * scale);
                let g = geometry(&mut text, &words, &s, w, h, scale);
                assert!((g.panel.center_x() - w * 0.5).abs() <= 1.0 && (g.panel.center_y() - h * 0.5).abs() <= 1.0, "{:?}", g.panel);
                assert!(g.panel.y >= 0.0 && g.panel.bottom() <= h);
                let (third, last) = (g.third.unwrap(), g.secondary.unwrap());
                assert!(g.primary.bottom() < third.y && third.bottom() < last.y && last.bottom() < g.panel.bottom());
                for (rect, part) in [(g.primary, Part::Primary), (third, Part::Third), (last, Part::Secondary)] {
                    assert_eq!(g.part_at(rect.center_x(), rect.center_y()), Some(part));
                }
                assert_eq!(g.icon.is_some(), h > 600.0 * scale, "it gives way in a low window");
            }
        }
        assert!(!s.armed(s.shown) && s.armed(s.shown + ARM), "the Enter that sent it does not answer it");
        assert_eq!((s.enter(), s.escape()), (Some(Answer::Allow), Answer::Cancel));
        let mut seen = Vec::new();
        for _ in 0..4 {
            s.cycle(false);
            seen.push(s.focus.unwrap());
        }
        assert_eq!(seen, [Part::Primary, Part::Third, Part::Secondary, Part::Primary]);
        assert_eq!(s.answer(Part::Third), Some(Answer::Block));
        assert!(!format!("{:?}", s.ask).contains("segredo"), "never in a log");
        assert_eq!(sheet(AskKind::Confirm).answer(Part::Third), None);
    }

    #[test]
    fn whether_a_site_may_download_is_asked_with_three_answers_one_under_the_other() {
        use crate::finder_fonts::Win32FontSource;
        use shell_core::Language;
        use shell_core::i18n::sonari_strings_in;
        use shell_ports::FontSourcePort;
        let mut text = TextEngine::from_system_fonts(&Win32FontSource.load_ui_fonts());
        let mut s = sheet(AskKind::Files);
        s.ask.origin = "downloads.a-very-long-name-for-a-site.example.com".into();
        for lang in [Language::EnUs, Language::PtBr, Language::DeDe, Language::EsEs, Language::FrFr, Language::ItIt] {
            let words = words(sonari_strings_in(lang), &s.ask);
            for scale in [1.0, 1.5, 2.0] {
                for (w, h) in [(1280.0, 720.0), (420.0, 230.0), (320.0, 270.0)] {
                    let (w, h) = (w * scale, h * scale);
                    let g = geometry(&mut text, &words, &s, w, h, scale);
                    assert!((g.panel.center_x() - w * 0.5).abs() <= 1.0 && (g.panel.center_y() - h * 0.5).abs() <= 1.0, "{:?}", g.panel);
                    assert!(g.panel.x >= 0.0 && g.panel.y >= 0.0 && g.panel.bottom() <= h, "{lang:?} {scale} {:?}", g.panel);
                    let (once, no) = (g.third.unwrap(), g.secondary.unwrap());
                    assert!(g.primary.bottom() < once.y && once.bottom() < no.y && no.bottom() < g.panel.bottom());
                    assert!(no.x > g.panel.x && no.right() < g.panel.right() && no.width == g.primary.width && once.width == no.width);
                    let last = g.message.last().map(|(_, r)| r.bottom()).unwrap();
                    assert!(last < g.primary.y && g.title.last().unwrap().1.bottom() < g.message[0].1.y);
                    for caption in [words.primary, words.third, words.secondary] {
                        assert!(text.measure_width(caption, FontFace::Semibold, (Typography::CAPTION * scale).round()) < no.width - 16.0 * scale, "{caption}");
                    }
                    for (rect, part) in [(g.primary, Part::Primary), (once, Part::Third), (no, Part::Secondary)] {
                        assert_eq!(g.part_at(rect.center_x(), rect.center_y()), Some(part));
                    }
                    assert_eq!(g.icon.is_some(), h > 600.0 * scale, "it gives way in a low window");
                }
            }
        }
        assert!(!s.armed(s.shown) && s.armed(s.shown + ARM), "not under a click meant for the page");
        assert_eq!((s.enter(), s.escape(), s.answer(Part::Third)), (Some(Answer::Allow), Answer::Cancel, Some(Answer::Once)));
        for (part, answer) in [(Part::Primary, Answer::Allow), (Part::Third, Answer::Once), (Part::Secondary, Answer::Cancel), (Part::Primary, Answer::Allow)] {
            s.cycle(false);
            assert_eq!((s.focus, s.enter()), (Some(part), Some(answer)));
        }
        s.cycle(true);
        assert_eq!(s.focus, Some(Part::Secondary));
    }

    #[test]
    fn starting_again_is_asked_in_every_language_in_a_low_window_too() {
        use crate::finder_fonts::Win32FontSource;
        use shell_core::i18n::sonari_strings_in;
        use shell_ports::FontSourcePort;
        let mut text = TextEngine::from_system_fonts(&Win32FontSource.load_ui_fonts());
        let s = sheet(AskKind::Restart { files: true, private: true });
        for lang in shell_core::Language::ALL {
            let words = words(sonari_strings_in(lang), &s.ask);
            assert_eq!(words.message.lines().count(), 3, "{lang:?}");
            for scale in [1.0, 1.5, 2.0] {
                for (w, h) in [(1280.0, 720.0), (480.0, 320.0)] {
                    let g = geometry(&mut text, &words, &s, w * scale, h * scale, scale);
                    assert!(g.panel.y >= 0.0 && g.panel.bottom() <= h * scale, "{lang:?} {scale} {:?}", g.panel);
                    let no = g.secondary.unwrap();
                    assert!(no.x > g.panel.x && no.right() < g.primary.x && g.primary.right() < g.panel.right());
                    for (caption, button) in [(words.primary, g.primary), (words.secondary, no)] {
                        assert!(text.measure_width(caption, FontFace::Semibold, (Typography::CAPTION * scale).round()) < button.width, "{caption}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_stray_enter_never_deletes_a_profile() {
        let asked = |what| sheet(AskKind::Remove(RemoveAsk { what, ids: vec!["p1".into()], name: "Work".into() }));
        let mut alert = asked(Gone::Profile);
        assert_eq!(alert.enter(), None);
        alert.cycle(false);
        assert_ne!(alert.enter(), Some(Answer::Allow), "the other one is first");
        alert.cycle(false);
        assert_eq!(alert.enter(), Some(Answer::Allow), "its button was chosen");
        assert_ne!(alert.escape(), Answer::Allow);
        assert_eq!(asked(Gone::Data).enter(), Some(Answer::Allow));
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
    fn a_favorite_without_an_address_is_not_added_yet() {
        let mut s = sheet(AskKind::Favorite(FavoriteAsk::Add { folder: 0 }));
        s.fields[0].set_text("Mako");
        assert_eq!((s.missing(), s.enter()), (Some(1), None));
        s.cycle(false);
        s.cycle(false);
        assert_eq!(s.focus, Some(Part::Secondary));
        s.cycle(false);
        assert_eq!(s.focus, Some(Part::Field(0)), "a button that is off is passed over");
        s.fields[1].set_text("mako.com");
        assert_eq!(s.enter(), Some(Answer::Named { name: "Mako".into(), address: "mako.com".into() }));
        assert_eq!(s.escape(), Answer::Cancel);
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
            ("password", AskKind::Password(login()), ""),
            ("files", AskKind::Files, ""),
            ("restart", AskKind::Restart { files: true, private: true }, ""),
            ("forgood", AskKind::Remove(RemoveAsk { what: Gone::Profile, ids: vec!["p1".into()], name: "Escola".into() }), t.profile_delete_message),
            ("openapp", AskKind::OpenApp { app: "Roblox Game Client".into(), site: "https://www.roblox.com/".into() }, ""),
        ];
        for (name, kind, message) in asks {
            for dark in [true, false] {
                let mut text = TextEngine::from_system_fonts(&Win32FontSource.load_ui_fonts());
                let mut sheet = sheet(kind.clone());
                sheet.ask.message = message.into();
                if name == "install" {
                    sheet.ask.origin = "uBlock Origin Lite".into();
                }
                if name == "openapp" {
                    sheet.ask.origin = "roblox.com".into();
                    sheet.checked = !dark;
                    sheet.hover = Some(Part::Primary);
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
                let palette = super::super::glass_layer::inks(palette);
                let mut px = vec![0u32; w * h];
                {
                    let mut canvas = Canvas::new(&mut px, w, h);
                    draw(&mut canvas, &mut text, &words, &sheet, &geom, (name == "password").then(|| super::super::key_icon::draw(76)).as_ref(), false, &palette, shell_core::GlassProfile::default(), 1.0);
                }
                let whole = RectF::new(0.0, 0.0, w as f32, h as f32);
                let glass = super::super::glass::panel_glass(geom.panel, whole, panel_radius(&sheet, 1.0));
                let rgb = super::super::glass_layer::picture(&px, (w, h), glass, dark, 1.0);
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
