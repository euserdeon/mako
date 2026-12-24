//! The menus of the app in front, for the menu bar.
//!
//! Windows has no place where apps say their menus, as macOS has. They come from what each app
//! gives: the classic menu of its window, or the one Mako's own apps publish
//! ([`AppMenus::Own`]); else a list of what the app is known to do ([`listed`]). An app that is
//! none of these gets no menus made up for it.
//!
//! Reading a window and running a command are the platform's. What a row says, which keys it
//! stands for and which menus the bar shows are here.

mod keys;
pub mod listed;

pub use keys::{Key, KeyCombo};
pub use listed::ListedApp;

use crate::i18n::{Language, UiStrings, ui_strings};
use crate::menu_bar::{ActiveAppInfo, TopBarMenuKind};

/// The most menus of an app the bar takes: more than any has.
pub const MAX_OWN_MENUS: usize = 40;

/// Where the menus of an app come from.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum AppMenus {
    /// It says none.
    #[default]
    None,
    /// Its window has them: their names, in order.
    Own(Vec<OwnMenu>),
    /// It keeps them to itself; what it does is known.
    Listed(ListedApp),
}

/// One menu of an app's window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnMenu {
    pub title: String,
    /// Its place among all that the window's menu holds, also what has no name.
    pub at: u32,
}

/// One row of a menu of an app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppMenuRow {
    Item {
        label: String,
        shortcut: Option<String>,
        checked: bool,
        enabled: bool,
        run: AppCommand,
    },
    Submenu {
        label: String,
        rows: Vec<AppMenuRow>,
    },
    Separator,
}

/// A menu one of Mako's own apps publishes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppMenu {
    pub title: String,
    pub rows: Vec<AppMenuRow>,
}

/// What choosing a row does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppCommand {
    /// The app's own command, by its number.
    Command(u32),
    /// The row in a place of a menu, for the windows that are told so.
    Place { menu: isize, at: u32 },
    /// The keys the app listens for.
    Keys(KeyCombo),
    /// A command of Office, by its name.
    Office(&'static str),
}

impl AppMenu {
    pub fn new(title: &str, rows: Vec<AppMenuRow>) -> Self {
        Self { title: title.to_string(), rows: tidy(rows) }
    }
}

impl AppMenuRow {
    pub fn new(label: &str, run: AppCommand) -> Self {
        Self::Item {
            label: label.to_string(),
            shortcut: None,
            checked: false,
            enabled: true,
            run,
        }
    }

    /// What the app does on `keys`, as a menu writes them: `Ctrl+N`.
    pub fn on_keys(label: &str, keys: &str) -> Self {
        let Some(combo) = KeyCombo::parse(keys) else {
            debug_assert!(false, "{label}: {keys} are no keys");
            return Self::Separator;
        };
        Self::new(label, AppCommand::Keys(combo)).shown_on(keys)
    }

    /// With `keys` beside it, which do the same.
    pub fn shown_on(mut self, keys: &str) -> Self {
        if let Self::Item { shortcut, .. } = &mut self {
            *shortcut = Some(keys.to_string());
        }
        self
    }

    pub fn checked_if(mut self, on: bool) -> Self {
        if let Self::Item { checked, .. } = &mut self {
            *checked = on;
        }
        self
    }

    pub fn enabled_if(mut self, on: bool) -> Self {
        if let Self::Item { enabled, .. } = &mut self {
            *enabled = on;
        }
        self
    }
}

/// What every text field does, for an app's *Edit*. `typing` is whether one has the keyboard.
pub fn text_rows(ui: &UiStrings, typing: bool) -> Vec<AppMenuRow> {
    [(ui.cut, "Ctrl+X"), (ui.copy, "Ctrl+C"), (ui.paste, "Ctrl+V"), (ui.select_all, "Ctrl+A")]
        .into_iter()
        .map(|(label, keys)| AppMenuRow::on_keys(label, keys).enabled_if(typing))
        .collect()
}

/// The label and the shortcut a classic menu writes as one text: `&New\tCtrl+N`.
///
/// `&` marks the letter of the keyboard, `&&` is an `&`. In Asian languages that letter follows
/// the label in brackets, `新規(&N)`, and goes with them.
pub fn label_and_shortcut(text: &str) -> (String, Option<String>) {
    let (label, shortcut) = match text.split_once(['\t', '\u{8}']) {
        Some((label, shortcut)) => (label, Some(shortcut.trim())),
        None => (text, None),
    };
    let mut chars = label.chars().peekable();
    let mut plain = String::with_capacity(label.len());
    while let Some(ch) = chars.next() {
        match ch {
            '&' if chars.peek() == Some(&'&') => plain.extend(chars.next()),
            // Before a space it marks no letter: it is an "and" of someone who forgot to double it.
            '&' if chars.peek().is_some_and(|next| next.is_whitespace()) => plain.push('&'),
            '&' => {}
            '(' if chars.peek() == Some(&'&') => {
                let mut ahead = chars.clone();
                ahead.next();
                let letter = ahead.next();
                if letter.is_some() && ahead.next() == Some(')') {
                    chars = ahead;
                } else {
                    plain.push('(');
                }
            }
            ch if ch.is_control() => plain.push(' '),
            ch => plain.push(ch),
        }
    }
    let shortcut = shortcut.filter(|keys| !keys.is_empty()).map(str::to_string);
    (plain.trim().to_string(), shortcut)
}

/// `rows` without a line at an end or beside another, as what was between them may have had no
/// name.
pub fn tidy(rows: Vec<AppMenuRow>) -> Vec<AppMenuRow> {
    let mut tidied: Vec<AppMenuRow> = Vec::with_capacity(rows.len());
    for row in rows {
        if row == AppMenuRow::Separator
            && matches!(tidied.last(), None | Some(AppMenuRow::Separator))
        {
            continue;
        }
        tidied.push(row);
    }
    if tidied.last() == Some(&AppMenuRow::Separator) {
        tidied.pop();
    }
    tidied
}

/// The same rows with none that can be chosen: the app does not take commands from Mako.
pub fn out_of_reach(rows: Vec<AppMenuRow>) -> Vec<AppMenuRow> {
    rows.into_iter()
        .map(|row| match row {
            AppMenuRow::Item { label, shortcut, checked, run, .. } => {
                AppMenuRow::Item { label, shortcut, checked, enabled: false, run }
            }
            AppMenuRow::Submenu { label, rows } => {
                AppMenuRow::Submenu { label, rows: out_of_reach(rows) }
            }
            AppMenuRow::Separator => AppMenuRow::Separator,
        })
        .collect()
}

/// A menu of the bar, left to right after the app's name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BarMenu {
    pub kind: TopBarMenuKind,
    pub title: String,
}

/// The menus the bar shows for `app`.
///
/// *Window* and *Help* are always there: what they do is Mako's, so it is true of every app. An
/// app that has its own of these two keeps its place and its name for them, and gets Mako's rows
/// in it ([`own_named`]). An app that says nothing has *Edit* too, with what every text field of
/// Windows does.
pub fn bar_menus(app: &ActiveAppInfo, lang: Language) -> Vec<BarMenu> {
    use TopBarMenuKind as Kind;
    let ui = ui_strings(lang);
    let menu = |kind, title: &str| BarMenu { kind, title: title.to_string() };
    let mut menus = Vec::new();
    if app.is_finder_or_desktop {
        menus.extend([
            menu(Kind::File, ui.menu_file),
            menu(Kind::Edit, ui.menu_edit),
            menu(Kind::View, ui.menu_view),
            menu(Kind::Go, ui.menu_go),
        ]);
    } else {
        match &app.menus {
            AppMenus::None => menus.push(menu(Kind::Edit, ui.menu_edit)),
            AppMenus::Own(own) => {
                let window = own_named(app, |ui| ui.menu_window);
                let help = own_named(app, |ui| ui.menu_help);
                menus.extend(own.iter().take(MAX_OWN_MENUS).enumerate().map(|(n, own)| {
                    let kind = match Some(n) {
                        n if n == window => Kind::Window,
                        n if n == help => Kind::Help,
                        _ => Kind::Own(n as u8),
                    };
                    menu(kind, &own.title)
                }));
            }
            AppMenus::Listed(listed) => {
                menus.extend(listed.menus().iter().enumerate().map(|(n, listed)| {
                    menu(Kind::Own(n as u8), (listed.title)(lang))
                }));
            }
        }
    }
    for (kind, title) in [(Kind::Window, ui.menu_window), (Kind::Help, ui.menu_help)] {
        if !menus.iter().any(|menu| menu.kind == kind) {
            menus.push(menu(kind, title));
        }
    }
    menus
}

/// Which of the menus of `app`'s own window is the one called `name`, in whatever language the
/// app speaks. *Help* is a mere `?` in some.
pub fn own_named(app: &ActiveAppInfo, name: fn(&UiStrings) -> &'static str) -> Option<usize> {
    let AppMenus::Own(own) = &app.menus else {
        return None;
    };
    let names: Vec<String> =
        Language::ALL.iter().map(|&lang| name(ui_strings(lang)).to_lowercase()).collect();
    let is_help = names.iter().any(|name| name == &ui_strings(Language::EnUs).menu_help.to_lowercase());
    own.iter().position(|menu| {
        let title = menu.title.to_lowercase();
        names.contains(&title) || (is_help && title == "?")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(label: &str) -> AppMenuRow {
        AppMenuRow::Item {
            label: label.to_string(),
            shortcut: None,
            checked: false,
            enabled: true,
            run: AppCommand::Command(1),
        }
    }

    fn app(menus: AppMenus) -> ActiveAppInfo {
        ActiveAppInfo { is_finder_or_desktop: false, menus, ..ActiveAppInfo::default() }
    }

    fn own(titles: &[&str]) -> AppMenus {
        AppMenus::Own(
            titles
                .iter()
                .enumerate()
                .map(|(at, title)| OwnMenu { title: title.to_string(), at: at as u32 })
                .collect(),
        )
    }

    fn titles(menus: &[BarMenu]) -> Vec<&str> {
        menus.iter().map(|menu| menu.title.as_str()).collect()
    }

    #[test]
    fn a_classic_text_is_a_label_and_a_shortcut() {
        let read = |text| {
            let (label, shortcut) = label_and_shortcut(text);
            (label, shortcut.unwrap_or_default())
        };
        let is = |label: &str, shortcut: &str| (label.to_string(), shortcut.to_string());
        assert_eq!(read("&New\tCtrl+N"), is("New", "Ctrl+N"));
        assert_eq!(read("Save &As..."), is("Save As...", ""));
        assert_eq!(read("Find && Replace\t"), is("Find & Replace", ""));
        assert_eq!(read("&Spelling & Grammar"), is("Spelling & Grammar", ""));
        assert_eq!(read("新規(&N)\tCtrl+N"), is("新規", "Ctrl+N"));
        assert_eq!(read("Fill (&left)"), is("Fill (left)", ""));
        assert_eq!(read("Quit&"), is("Quit", ""));
        assert_eq!(read(""), is("", ""));
    }

    #[test]
    fn lines_only_part_what_is_there() {
        let line = AppMenuRow::Separator;
        let rows = vec![line.clone(), item("a"), line.clone(), line.clone(), item("b"), line.clone()];
        assert_eq!(tidy(rows), [item("a"), line.clone(), item("b")]);
        assert_eq!(tidy(vec![line.clone(), line]), []);
    }

    #[test]
    fn what_cannot_be_reached_cannot_be_chosen() {
        let rows = out_of_reach(vec![AppMenuRow::Submenu { label: "s".into(), rows: vec![item("a")] }]);
        let AppMenuRow::Submenu { rows, .. } = &rows[0] else { panic!() };
        assert!(matches!(rows[0], AppMenuRow::Item { enabled: false, .. }));
    }

    #[test]
    fn an_app_that_says_nothing_has_no_file_nor_view() {
        let menus = bar_menus(&app(AppMenus::None), Language::EnUs);
        assert_eq!(titles(&menus), ["Edit", "Window", "Help"]);
        assert!(!menus.iter().any(|menu| menu.kind == TopBarMenuKind::File));
    }

    #[test]
    fn the_finder_keeps_its_own() {
        let menus = bar_menus(&ActiveAppInfo::finder_desktop(), Language::EnUs);
        assert_eq!(titles(&menus), ["File", "Edit", "View", "Go", "Window", "Help"]);
    }

    #[test]
    fn an_apps_window_and_help_are_the_bars_too() {
        let menus = bar_menus(&app(own(&["Datei", "Fenster", "Extras", "?"])), Language::PtBr);
        assert_eq!(titles(&menus), ["Datei", "Fenster", "Extras", "?"]);
        let kinds: Vec<_> = menus.iter().map(|menu| menu.kind).collect();
        assert_eq!(
            kinds,
            [TopBarMenuKind::Own(0), TopBarMenuKind::Window, TopBarMenuKind::Own(2), TopBarMenuKind::Help]
        );
        // One that lacks them gets Mako's at the end, in Mako's language.
        let menus = bar_menus(&app(own(&["File"])), Language::PtBr);
        assert_eq!(titles(&menus), ["File", "Janela", "Ajuda"]);
    }

    #[test]
    fn an_app_with_a_menu_too_many_stays_within_the_bar() {
        let names = vec!["x"; 90];
        let menus = bar_menus(&app(own(&names)), Language::EnUs);
        assert_eq!(menus.len(), MAX_OWN_MENUS + 2);
    }
}
