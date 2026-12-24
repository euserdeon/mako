//! What the apps do that keep their menus to themselves.
//!
//! A row is here only when the app's maker says it is so: its own source, or its page of
//! shortcuts. A row with keys sends them; a browser made of Chromium and Office take the command
//! itself, with no key. Where each list comes from is said at it.

use super::{AppCommand, AppMenuRow, KeyCombo};
use crate::i18n::{AppMenuStrings, Language, SonariStrings, UiStrings, app_menu_strings, sonari_strings_in, ui_strings};

/// A text in the language asked for.
pub type Words = fn(Language) -> &'static str;

/// An app with a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListedApp {
    /// A browser made of Chromium.
    Chromium,
    Firefox,
    Sonari,
    /// VS Code, and the editors made of it.
    CodeEditor,
    Discord,
    Spotify,
    Terminal,
    Notepad,
    Word,
    Excel,
    PowerPoint,
}

/// One menu of a list.
#[derive(Debug)]
pub struct ListedMenu {
    pub title: Words,
    rows: &'static [Row],
}

/// One row of a list.
#[derive(Debug)]
enum Row {
    /// Sends the keys it shows.
    Keys(Words, &'static str),
    /// Shows keys, and gives the window the command of this number.
    Command(Words, &'static str, u32),
    /// Office's own, by name: Office says its label and whether it can be done now.
    Office(&'static str),
    Line,
}

use Row::{Command, Keys, Line, Office};

impl ListedApp {
    pub const ALL: [Self; 11] = [
        Self::Chromium,
        Self::Firefox,
        Self::Sonari,
        Self::CodeEditor,
        Self::Discord,
        Self::Spotify,
        Self::Terminal,
        Self::Notepad,
        Self::Word,
        Self::Excel,
        Self::PowerPoint,
    ];

    /// The app a program is, by the name of its file without `.exe`. The browsers made of Chromium
    /// and the editors made of VS Code are told by what they are, not by name.
    pub fn of_program(stem: &str) -> Option<Self> {
        Some(match stem.to_ascii_lowercase().as_str() {
            "firefox" => Self::Firefox,
            "mako-sonari" => Self::Sonari,
            "discord" | "discordptb" | "discordcanary" => Self::Discord,
            "spotify" => Self::Spotify,
            "windowsterminal" => Self::Terminal,
            "notepad" => Self::Notepad,
            "winword" => Self::Word,
            "excel" => Self::Excel,
            "powerpnt" => Self::PowerPoint,
            _ => return None,
        })
    }

    pub fn menus(self) -> &'static [ListedMenu] {
        match self {
            Self::Chromium => CHROMIUM,
            Self::Firefox => FIREFOX,
            Self::Sonari => SONARI,
            Self::CodeEditor => CODE_EDITOR,
            Self::Discord => DISCORD,
            Self::Spotify => SPOTIFY,
            Self::Terminal => TERMINAL,
            Self::Notepad => NOTEPAD,
            Self::Word => WORD,
            Self::Excel => EXCEL,
            Self::PowerPoint => POWER_POINT,
        }
    }

    /// Whether what it can do is asked of it as its menu opens.
    pub const fn is_office(self) -> bool {
        matches!(self, Self::Word | Self::Excel | Self::PowerPoint)
    }
}

impl ListedMenu {
    /// The commands of Office in it, to ask it about.
    pub fn office_commands(&self) -> Vec<&'static str> {
        let office = |row: &Row| match row {
            Office(name) => Some(*name),
            _ => None,
        };
        self.rows.iter().filter_map(office).collect()
    }

    /// Its rows. `office` says the label, whether it is on and whether it can be chosen of one of
    /// Office's commands; one it does not know is left out.
    pub fn rows(&self, lang: Language, office: impl Fn(&str) -> Option<(String, bool, bool)>) -> Vec<AppMenuRow> {
        let item = |label: String, keys: &str, checked, enabled, run| AppMenuRow::Item {
            label,
            shortcut: (!keys.is_empty()).then(|| keys.to_string()),
            checked,
            enabled,
            run,
        };
        let rows = self.rows.iter().filter_map(|row| {
            Some(match *row {
                Keys(label, keys) => {
                    item(label(lang).to_string(), keys, false, true, AppCommand::Keys(KeyCombo::parse(keys)?))
                }
                Command(label, keys, id) => {
                    item(label(lang).to_string(), keys, false, true, AppCommand::Command(id))
                }
                Office(name) => {
                    let (label, checked, enabled) = office(name)?;
                    item(label, "", checked, enabled, AppCommand::Office(name))
                }
                Line => AppMenuRow::Separator,
            })
        });
        super::tidy(rows.collect())
    }
}

/// One text of the bar's catalog.
macro_rules! ui {
    ($field:ident) => {
        |lang| { let t: &UiStrings = ui_strings(lang); t.$field }
    };
}
/// One text of the apps' menus.
macro_rules! t {
    ($field:ident) => {
        |lang| { let t: &AppMenuStrings = app_menu_strings(lang); t.$field }
    };
}
/// One text of Sonari.
macro_rules! sonari {
    ($field:ident) => {
        |lang| { let t: &SonariStrings = sonari_strings_in(lang); t.$field }
    };
}

/// What every text field of Windows does.
const EDITING: [Row; 6] = [
    Keys(ui!(undo), "Ctrl+Z"),
    Line,
    Keys(ui!(cut), "Ctrl+X"),
    Keys(ui!(copy), "Ctrl+C"),
    Keys(ui!(paste), "Ctrl+V"),
    Keys(ui!(select_all), "Ctrl+A"),
];

/// *Edit* of an app that says nothing.
pub const PLAIN_EDIT: ListedMenu = ListedMenu { title: ui!(menu_edit), rows: &EDITING };

/// The numbers are Chromium's (`chrome/app/chrome_command_ids.h`), which its browser window obeys
/// as a classic menu's (`BrowserView::ExecuteWindowsCommand`) and refuses when they cannot be done.
static CHROMIUM: &[ListedMenu] = &[
    ListedMenu {
        title: ui!(menu_file),
        rows: &[
            Command(t!(new_tab), "Ctrl+T", 34014),
            Command(ui!(new_window), "Ctrl+N", 34000),
            Command(t!(new_private_window), "Ctrl+Shift+N", 34001),
            Command(t!(reopen_tab), "Ctrl+Shift+T", 34028),
            Line,
            Command(t!(open_file), "Ctrl+O", 40000),
            Command(t!(open_location), "Ctrl+L", 39001),
            Line,
            Command(t!(close_tab), "Ctrl+W", 34015),
            Command(ui!(close_window), "Ctrl+Shift+W", 34012),
            Line,
            Command(t!(save_page_as), "Ctrl+S", 35004),
            Command(ui!(print), "Ctrl+P", 35003),
        ],
    },
    ListedMenu {
        title: ui!(menu_edit),
        rows: &[
            Keys(ui!(undo), "Ctrl+Z"),
            Line,
            Command(ui!(cut), "Ctrl+X", 36000),
            Command(ui!(copy), "Ctrl+C", 36001),
            Command(ui!(paste), "Ctrl+V", 36003),
            Keys(ui!(select_all), "Ctrl+A"),
            Line,
            Command(ui!(find), "Ctrl+F", 37000),
            Command(t!(find_next), "Ctrl+G", 37001),
            Command(t!(find_previous), "Ctrl+Shift+G", 37002),
        ],
    },
    ListedMenu {
        title: ui!(menu_view),
        rows: &[
            Command(t!(reload), "Ctrl+R", 33002),
            Command(t!(reload_anew), "Ctrl+Shift+R", 33007),
            Line,
            Command(ui!(actual_size), "Ctrl+0", 38002),
            Command(ui!(zoom_in), "Ctrl++", 38001),
            Command(ui!(zoom_out), "Ctrl+-", 38003),
            Line,
            Command(t!(bookmarks_bar), "Ctrl+Shift+B", 40009),
            Command(ui!(toggle_fullscreen), "F11", 34030),
            Line,
            Command(t!(page_source), "Ctrl+U", 35002),
            Command(t!(developer_tools), "Ctrl+Shift+I", 40004),
        ],
    },
    ListedMenu {
        title: t!(menu_history),
        rows: &[
            Command(t!(back), "Alt+Left", 33000),
            Command(t!(forward), "Alt+Right", 33001),
            Command(t!(home_page), "Alt+Home", 33003),
            Line,
            Command(t!(all_history), "Ctrl+H", 40010),
            Command(t!(clear_browsing), "Ctrl+Shift+Del", 40013),
        ],
    },
    ListedMenu {
        title: t!(menu_bookmarks),
        rows: &[
            Command(t!(bookmark_page), "Ctrl+D", 35000),
            Command(t!(bookmark_all), "Ctrl+Shift+D", 35001),
            Line,
            Command(t!(all_bookmarks), "Ctrl+Shift+O", 40011),
        ],
    },
    ListedMenu {
        title: t!(menu_tabs),
        rows: &[
            Command(t!(next_tab), "Ctrl+Tab", 34016),
            Command(t!(previous_tab), "Ctrl+Shift+Tab", 34017),
            Command(t!(duplicate_tab), "", 34027),
        ],
    },
    ListedMenu {
        title: t!(menu_tools),
        rows: &[
            Command(t!(downloads), "Ctrl+J", 40012),
            Command(t!(extensions), "", 40022),
            Command(t!(task_manager), "Shift+Esc", 40006),
            Line,
            Command(t!(settings), "", 40015),
        ],
    },
];

/// Mozilla's page of keyboard shortcuts.
static FIREFOX: &[ListedMenu] = &[
    ListedMenu {
        title: ui!(menu_file),
        rows: &[
            Keys(t!(new_tab), "Ctrl+T"),
            Keys(ui!(new_window), "Ctrl+N"),
            Keys(t!(new_private_window), "Ctrl+Shift+P"),
            Keys(t!(reopen_tab), "Ctrl+Shift+T"),
            Line,
            Keys(t!(open_file), "Ctrl+O"),
            Keys(t!(open_location), "Ctrl+L"),
            Line,
            Keys(t!(close_tab), "Ctrl+W"),
            Keys(ui!(close_window), "Ctrl+Shift+W"),
            Line,
            Keys(t!(save_page_as), "Ctrl+S"),
            Keys(ui!(print), "Ctrl+P"),
        ],
    },
    ListedMenu {
        title: ui!(menu_edit),
        rows: &[
            Keys(ui!(undo), "Ctrl+Z"),
            Keys(ui!(redo), "Ctrl+Y"),
            Line,
            Keys(ui!(cut), "Ctrl+X"),
            Keys(ui!(copy), "Ctrl+C"),
            Keys(ui!(paste), "Ctrl+V"),
            Keys(ui!(select_all), "Ctrl+A"),
            Line,
            Keys(ui!(find), "Ctrl+F"),
            Keys(t!(find_next), "F3"),
            Keys(t!(find_previous), "Shift+F3"),
        ],
    },
    ListedMenu {
        title: ui!(menu_view),
        rows: &[
            Keys(t!(reload), "Ctrl+R"),
            Keys(t!(reload_anew), "Ctrl+Shift+R"),
            Line,
            Keys(ui!(actual_size), "Ctrl+0"),
            Keys(ui!(zoom_in), "Ctrl++"),
            Keys(ui!(zoom_out), "Ctrl+-"),
            Line,
            Keys(t!(bookmarks_bar), "Ctrl+Shift+B"),
            Keys(ui!(toggle_fullscreen), "F11"),
            Line,
            Keys(t!(page_source), "Ctrl+U"),
            Keys(t!(developer_tools), "Ctrl+Shift+I"),
        ],
    },
    ListedMenu {
        title: t!(menu_history),
        rows: &[
            Keys(t!(back), "Alt+Left"),
            Keys(t!(forward), "Alt+Right"),
            Keys(t!(home_page), "Alt+Home"),
            Line,
            Keys(t!(all_history), "Ctrl+Shift+H"),
            Keys(t!(clear_browsing), "Ctrl+Shift+Del"),
        ],
    },
    ListedMenu {
        title: t!(menu_bookmarks),
        rows: &[
            Keys(t!(bookmark_page), "Ctrl+D"),
            Keys(t!(bookmark_all), "Ctrl+Shift+D"),
            Line,
            Keys(t!(all_bookmarks), "Ctrl+Shift+O"),
        ],
    },
    ListedMenu {
        title: t!(menu_tabs),
        rows: &[
            Keys(t!(next_tab), "Ctrl+PageDown"),
            Keys(t!(previous_tab), "Ctrl+PageUp"),
        ],
    },
    ListedMenu {
        title: t!(menu_tools),
        rows: &[
            Keys(t!(downloads), "Ctrl+J"),
            Keys(t!(extensions), "Ctrl+Shift+A"),
            Keys(t!(task_manager), "Shift+Esc"),
        ],
    },
];

/// Sonari's own keys (`command_for`), for one that does not publish its menus yet.
static SONARI: &[ListedMenu] = &[
    ListedMenu {
        title: ui!(menu_file),
        rows: &[
            Keys(sonari!(menu_new_tab), "Ctrl+T"),
            Keys(sonari!(menu_new_window), "Ctrl+N"),
            Keys(sonari!(menu_new_private_window), "Ctrl+Shift+N"),
            Keys(sonari!(menu_reopen_tab), "Ctrl+Shift+T"),
            Keys(t!(open_location), "Ctrl+L"),
            Line,
            Keys(sonari!(menu_close_tab), "Ctrl+W"),
            Line,
            Keys(sonari!(menu_save_as), "Ctrl+S"),
            Keys(sonari!(menu_print), "Ctrl+P"),
            Line,
            Keys(sonari!(menu_settings), "Ctrl+,"),
        ],
    },
    ListedMenu {
        title: ui!(menu_edit),
        rows: &[
            Keys(ui!(undo), "Ctrl+Z"),
            Line,
            Keys(ui!(cut), "Ctrl+X"),
            Keys(ui!(copy), "Ctrl+C"),
            Keys(ui!(paste), "Ctrl+V"),
            Keys(ui!(select_all), "Ctrl+A"),
            Line,
            Keys(ui!(find), "Ctrl+F"),
            Keys(t!(find_next), "Ctrl+G"),
            Keys(t!(find_previous), "Ctrl+Shift+G"),
        ],
    },
    ListedMenu {
        title: ui!(menu_view),
        rows: &[
            Keys(t!(sidebar), "Ctrl+Shift+L"),
            Keys(t!(favorites_bar), "Ctrl+Shift+B"),
            Keys(sonari!(menu_show_all_tabs), "Ctrl+Shift+\\"),
            Line,
            Keys(sonari!(menu_reload), "Ctrl+R"),
            Keys(ui!(actual_size), "Ctrl+0"),
            Keys(ui!(zoom_in), "Ctrl++"),
            Keys(ui!(zoom_out), "Ctrl+-"),
            Line,
            Keys(sonari!(menu_web_inspector), "Ctrl+Shift+I"),
        ],
    },
    ListedMenu {
        title: t!(menu_history),
        rows: &[
            Keys(t!(back), "Alt+Left"),
            Keys(t!(forward), "Alt+Right"),
            Keys(t!(home_page), "Alt+Home"),
            Line,
            Keys(t!(all_history), "Ctrl+Y"),
        ],
    },
    ListedMenu {
        title: t!(menu_favorites),
        rows: &[
            Keys(sonari!(menu_add_favorite), "Ctrl+D"),
            Keys(sonari!(menu_add_reading_list), "Ctrl+Shift+D"),
            Line,
        ],
    },
    ListedMenu {
        title: t!(menu_tabs),
        rows: &[
            Keys(t!(next_tab), "Ctrl+Tab"),
            Keys(t!(previous_tab), "Ctrl+Shift+Tab"),
            Line,
            Keys(sonari!(menu_show_downloads), "Ctrl+J"),
        ],
    },
];

/// VS Code's default keys for Windows (its reference sheet).
static CODE_EDITOR: &[ListedMenu] = &[
    ListedMenu {
        title: ui!(menu_file),
        rows: &[
            Keys(t!(new_file), "Ctrl+N"),
            Keys(ui!(new_window), "Ctrl+Shift+N"),
            Line,
            Keys(t!(open_file), "Ctrl+O"),
            Keys(t!(go_to_file), "Ctrl+P"),
            Line,
            Keys(ui!(save), "Ctrl+S"),
            Keys(t!(save_as), "Ctrl+Shift+S"),
            Line,
            Keys(t!(settings), "Ctrl+,"),
            Line,
            Keys(t!(close_editor), "Ctrl+F4"),
            Keys(t!(reopen_editor), "Ctrl+Shift+T"),
        ],
    },
    ListedMenu {
        title: ui!(menu_edit),
        rows: &[
            Keys(ui!(undo), "Ctrl+Z"),
            Keys(ui!(redo), "Ctrl+Y"),
            Line,
            Keys(ui!(cut), "Ctrl+X"),
            Keys(ui!(copy), "Ctrl+C"),
            Keys(ui!(paste), "Ctrl+V"),
            Line,
            Keys(ui!(find), "Ctrl+F"),
            Keys(t!(replace), "Ctrl+H"),
            Keys(t!(find_in_files), "Ctrl+Shift+F"),
            Keys(t!(replace_in_files), "Ctrl+Shift+H"),
            Line,
            Keys(t!(format_document), "Alt+Shift+F"),
        ],
    },
    ListedMenu {
        title: t!(menu_selection),
        rows: &[
            Keys(ui!(select_all), "Ctrl+A"),
            Line,
            Keys(t!(copy_line_up), "Alt+Shift+Up"),
            Keys(t!(copy_line_down), "Alt+Shift+Down"),
            Keys(t!(move_line_up), "Alt+Up"),
            Keys(t!(move_line_down), "Alt+Down"),
            Line,
            Keys(t!(next_occurrence), "Ctrl+D"),
            Keys(t!(all_occurrences), "Ctrl+Shift+L"),
        ],
    },
    ListedMenu {
        title: ui!(menu_view),
        rows: &[
            Keys(t!(command_palette), "Ctrl+Shift+P"),
            Line,
            Keys(t!(view_explorer), "Ctrl+Shift+E"),
            Keys(t!(view_source_control), "Ctrl+Shift+G"),
            Keys(t!(view_run), "Ctrl+Shift+D"),
            Keys(t!(extensions), "Ctrl+Shift+X"),
            Keys(t!(view_problems), "Ctrl+Shift+M"),
            Line,
            Keys(t!(sidebar), "Ctrl+B"),
            Keys(t!(word_wrap), "Alt+Z"),
            Line,
            Keys(ui!(zoom_in), "Ctrl++"),
            Keys(ui!(zoom_out), "Ctrl+-"),
            Keys(ui!(toggle_fullscreen), "F11"),
        ],
    },
    ListedMenu {
        title: ui!(menu_go),
        rows: &[
            Keys(t!(back), "Alt+Left"),
            Keys(t!(forward), "Alt+Right"),
            Line,
            Keys(t!(go_to_file), "Ctrl+P"),
            Keys(t!(go_to_symbol), "Ctrl+Shift+O"),
            Keys(t!(go_to_line), "Ctrl+G"),
            Line,
            Keys(t!(go_to_definition), "F12"),
            Keys(t!(go_to_references), "Shift+F12"),
            Line,
            Keys(t!(next_problem), "F8"),
            Keys(t!(previous_problem), "Shift+F8"),
        ],
    },
    ListedMenu {
        title: t!(menu_run),
        rows: &[
            Keys(t!(start_debugging), "F5"),
            Keys(t!(run_without_debugging), "Ctrl+F5"),
            Line,
            Keys(t!(breakpoint), "F9"),
            Line,
            Keys(t!(run_build_task), "Ctrl+Shift+B"),
        ],
    },
];

/// *File*, *View* and *Help* are what Discord itself tells Windows its menu is, which it draws
/// nowhere (its Help has no keys, so it is not here). The rest is its page of keyboard shortcuts.
static DISCORD: &[ListedMenu] = &[
    ListedMenu {
        title: ui!(menu_file),
        rows: &[
            Keys(t!(new_server), "Ctrl+Shift+N"),
            Keys(t!(upload_file), "Ctrl+Shift+U"),
            Line,
            Keys(t!(settings), "Ctrl+,"),
        ],
    },
    PLAIN_EDIT,
    ListedMenu {
        title: ui!(menu_view),
        rows: &[
            Keys(t!(reload), "Ctrl+R"),
            Line,
            Keys(t!(pinned_messages), "Ctrl+P"),
            Keys(t!(inbox), "Ctrl+I"),
            Keys(t!(member_list), "Ctrl+U"),
            Line,
            Keys(ui!(toggle_fullscreen), "F11"),
        ],
    },
    ListedMenu {
        title: ui!(menu_go),
        rows: &[
            Keys(t!(find_conversation), "Ctrl+K"),
            Line,
            Keys(t!(previous_channel), "Alt+Up"),
            Keys(t!(next_channel), "Alt+Down"),
            Keys(t!(previous_unread), "Alt+Shift+Up"),
            Keys(t!(next_unread), "Alt+Shift+Down"),
        ],
    },
    ListedMenu {
        title: t!(menu_voice),
        rows: &[
            Keys(t!(mute), "Ctrl+Shift+M"),
            Keys(t!(deafen), "Ctrl+Shift+D"),
        ],
    },
];

/// Spotify's page of keyboard shortcuts.
static SPOTIFY: &[ListedMenu] = &[
    ListedMenu {
        title: ui!(menu_file),
        rows: &[Keys(t!(settings), "Ctrl+,")],
    },
    PLAIN_EDIT,
    ListedMenu {
        title: ui!(menu_view),
        rows: &[
            Keys(t!(library_sidebar), "Alt+Shift+L"),
            Keys(t!(now_playing_view), "Alt+Shift+R"),
            Line,
            Keys(t!(filter), "Ctrl+F"),
        ],
    },
    ListedMenu {
        title: t!(menu_playback),
        rows: &[
            Keys(t!(shuffle), "Ctrl+S"),
            Keys(t!(repeat), "Ctrl+R"),
            Line,
            Keys(t!(like_song), "Alt+Shift+B"),
        ],
    },
    ListedMenu {
        title: ui!(menu_go),
        rows: &[
            Keys(t!(search), "Ctrl+K"),
            Keys(t!(home_page), "Alt+Shift+H"),
            Line,
            Keys(t!(now_playing), "Alt+Shift+J"),
            Keys(t!(queue), "Alt+Shift+Q"),
            Line,
            Keys(t!(liked_songs), "Alt+Shift+S"),
            Keys(t!(playlists), "Alt+Shift+1"),
            Keys(t!(podcasts), "Alt+Shift+2"),
            Keys(t!(artists), "Alt+Shift+3"),
            Keys(t!(albums), "Alt+Shift+4"),
            Keys(t!(audiobooks), "Alt+Shift+5"),
            Line,
            Keys(t!(made_for_you), "Alt+Shift+M"),
            Keys(t!(new_releases), "Alt+Shift+N"),
            Keys(t!(charts), "Alt+Shift+C"),
        ],
    },
];

/// Windows Terminal's default actions.
static TERMINAL: &[ListedMenu] = &[
    ListedMenu {
        title: ui!(menu_file),
        rows: &[
            Keys(t!(new_tab), "Ctrl+Shift+T"),
            Keys(ui!(new_window), "Ctrl+Shift+N"),
            Keys(t!(duplicate_tab), "Ctrl+Shift+D"),
            Line,
            Keys(t!(close_pane), "Ctrl+Shift+W"),
            Line,
            Keys(t!(settings), "Ctrl+,"),
        ],
    },
    ListedMenu {
        title: ui!(menu_edit),
        rows: &[
            Keys(ui!(copy), "Ctrl+Shift+C"),
            Keys(ui!(paste), "Ctrl+Shift+V"),
            Keys(ui!(select_all), "Ctrl+Shift+A"),
            Line,
            Keys(ui!(find), "Ctrl+Shift+F"),
        ],
    },
    ListedMenu {
        title: ui!(menu_view),
        rows: &[
            Keys(t!(command_palette), "Ctrl+Shift+P"),
            Line,
            Keys(ui!(zoom_in), "Ctrl++"),
            Keys(ui!(zoom_out), "Ctrl+-"),
            Keys(ui!(actual_size), "Ctrl+0"),
            Line,
            Keys(ui!(toggle_fullscreen), "F11"),
        ],
    },
    ListedMenu {
        title: t!(menu_tabs),
        rows: &[
            Keys(t!(next_tab), "Ctrl+Tab"),
            Keys(t!(previous_tab), "Ctrl+Shift+Tab"),
        ],
    },
];

/// Windows 11's Notepad, by Microsoft's list. The one before it has a classic menu, which wins.
static NOTEPAD: &[ListedMenu] = &[
    ListedMenu {
        title: ui!(menu_file),
        rows: &[
            Keys(t!(new_tab), "Ctrl+N"),
            Keys(ui!(new_window), "Ctrl+Shift+N"),
            Keys(t!(open_file), "Ctrl+O"),
            Line,
            Keys(ui!(save), "Ctrl+S"),
            Keys(t!(save_as), "Ctrl+Shift+S"),
            Keys(t!(save_all), "Ctrl+Alt+S"),
            Line,
            Keys(ui!(print), "Ctrl+P"),
            Line,
            Keys(t!(close_tab), "Ctrl+W"),
            Keys(ui!(close_window), "Ctrl+Shift+W"),
        ],
    },
    ListedMenu {
        title: ui!(menu_edit),
        rows: &[
            Keys(ui!(undo), "Ctrl+Z"),
            Line,
            Keys(ui!(cut), "Ctrl+X"),
            Keys(ui!(copy), "Ctrl+C"),
            Keys(ui!(paste), "Ctrl+V"),
            Keys(ui!(select_all), "Ctrl+A"),
            Line,
            Keys(ui!(find), "Ctrl+F"),
            Keys(t!(find_next), "F3"),
            Keys(t!(find_previous), "Shift+F3"),
            Keys(t!(replace), "Ctrl+H"),
            Keys(t!(go_to_line), "Ctrl+G"),
            Line,
            Keys(t!(time_and_date), "F5"),
        ],
    },
    ListedMenu {
        title: ui!(menu_view),
        rows: &[
            Keys(ui!(zoom_in), "Ctrl++"),
            Keys(ui!(zoom_out), "Ctrl+-"),
            Keys(ui!(actual_size), "Ctrl+0"),
        ],
    },
];

/// Office's commands, by the names Microsoft publishes (`office-fluent-ui-command-identifiers`).
static WORD: &[ListedMenu] = &[
    ListedMenu {
        title: ui!(menu_file),
        rows: &[
            Office("FileNewDefault"),
            Office("FileOpen"),
            Office("FileClose"),
            Line,
            Office("FileSave"),
            Office("FileSaveAs"),
            Line,
            Office("FilePrintPreview"),
            Office("FilePrintQuick"),
        ],
    },
    ListedMenu {
        title: ui!(menu_edit),
        rows: &[
            Office("Undo"),
            Office("RedoOrRepeat"),
            Line,
            Office("Cut"),
            Office("Copy"),
            Office("Paste"),
            Office("PasteSpecialDialog"),
            Office("SelectAll"),
            Line,
            Office("FindDialog"),
            Office("ReplaceDialog"),
            Office("GoTo"),
        ],
    },
    ListedMenu {
        title: ui!(menu_view),
        rows: &[
            Office("ViewPrintLayoutView"),
            Office("ViewWebLayoutView"),
            Office("ViewOutlineView"),
            Office("ViewDraftView"),
            Line,
            Office("ViewRulerWord"),
            Office("NavigationPaneShowHide"),
            Line,
            Office("ZoomDialog"),
            Office("ZoomPageWidth"),
        ],
    },
    ListedMenu {
        title: t!(menu_insert),
        rows: &[
            Office("PictureInsertFromFile"),
            Office("TableInsertDialogWord"),
            Office("HyperlinkInsert"),
            Office("BookmarkInsert"),
            Line,
            Office("PageBreakInsertWord"),
            Office("FootnoteInsert"),
            Office("SymbolsDialog"),
        ],
    },
    ListedMenu {
        title: t!(menu_format),
        rows: &[
            Office("Bold"),
            Office("Italic"),
            Office("Underline"),
            Line,
            Office("FontDialog"),
            Office("ParagraphDialog"),
            Office("FormatPainter"),
        ],
    },
    ListedMenu {
        title: t!(menu_tools),
        rows: &[
            Office("SpellingAndGrammar"),
            Office("Thesaurus"),
            Office("WordCount"),
            Line,
            Office("ReviewTrackChanges"),
            Office("ReviewNewComment"),
        ],
    },
];

static EXCEL: &[ListedMenu] = &[
    ListedMenu {
        title: ui!(menu_file),
        rows: &[
            Office("FileNewDefault"),
            Office("FileOpen"),
            Office("FileClose"),
            Line,
            Office("FileSave"),
            Office("FileSaveAs"),
            Line,
            Office("FilePrintPreview"),
            Office("FilePrintQuick"),
        ],
    },
    ListedMenu {
        title: ui!(menu_edit),
        rows: &[
            Office("Undo"),
            Office("Redo"),
            Line,
            Office("Cut"),
            Office("Copy"),
            Office("Paste"),
            Office("PasteSpecialDialog"),
            Line,
            Office("FindDialogExcel"),
            Office("ReplaceDialog"),
            Office("GoTo"),
        ],
    },
    ListedMenu {
        title: ui!(menu_view),
        rows: &[
            Office("ViewNormalViewExcel"),
            Office("ViewPageLayoutView"),
            Office("ViewPageBreakPreviewView"),
            Line,
            Office("ViewGridlinesToggleExcel"),
            Office("ViewFormulaBar"),
            Line,
            Office("ZoomDialog"),
            Office("ZoomCurrent100"),
        ],
    },
    ListedMenu {
        title: t!(menu_insert),
        rows: &[
            Office("CellsInsertDialog"),
            Office("SheetInsert"),
            Line,
            Office("TableInsertExcel"),
            Office("PivotTableInsert"),
            Office("PictureInsertFromFile"),
            Office("HyperlinkInsert"),
            Office("FunctionWizard"),
        ],
    },
    ListedMenu {
        title: t!(menu_format),
        rows: &[
            Office("Bold"),
            Office("Italic"),
            Office("Underline"),
            Line,
            Office("FormatCellsDialog"),
            Office("FormatPainter"),
        ],
    },
    ListedMenu {
        title: t!(menu_data),
        rows: &[
            Office("SortAscendingExcel"),
            Office("SortDescendingExcel"),
            Office("SortDialog"),
            Office("Filter"),
            Line,
            Office("CalculateNow"),
            Office("Spelling"),
        ],
    },
];

static POWER_POINT: &[ListedMenu] = &[
    ListedMenu {
        title: ui!(menu_file),
        rows: &[
            Office("FileNewDefault"),
            Office("FileOpen"),
            Office("FileClose"),
            Line,
            Office("FileSave"),
            Office("FileSaveAs"),
            Line,
            Office("FilePrintPreview"),
            Office("FilePrintQuick"),
        ],
    },
    ListedMenu {
        title: ui!(menu_edit),
        rows: &[
            Office("Undo"),
            Office("RedoOrRepeat"),
            Line,
            Office("Cut"),
            Office("Copy"),
            Office("Paste"),
            Office("PasteSpecialDialog"),
            Office("SelectAll"),
            Line,
            Office("FindDialog"),
            Office("ReplaceDialog"),
        ],
    },
    ListedMenu {
        title: ui!(menu_view),
        rows: &[
            Office("ViewSlideSorterView"),
            Office("ViewNotesPageView"),
            Line,
            Office("ViewGridlinesPowerPoint"),
            Office("ZoomDialog"),
            Office("ZoomFitToWindow"),
        ],
    },
    ListedMenu {
        title: t!(menu_insert),
        rows: &[
            Office("SlideNew"),
            Office("DuplicateSelectedSlides"),
            Line,
            Office("PictureInsertFromFile"),
            Office("TableInsert"),
            Office("ChartInsert"),
            Office("HyperlinkInsert"),
        ],
    },
    ListedMenu {
        title: t!(menu_format),
        rows: &[
            Office("Bold"),
            Office("Italic"),
            Office("Underline"),
            Line,
            Office("FontDialogPowerPoint"),
            Office("PowerPointParagraphDialog"),
            Office("FormatPainter"),
        ],
    },
    ListedMenu {
        title: t!(menu_slide_show),
        rows: &[
            Office("SlideShowFromBeginning"),
            Office("SlideShowFromCurrent"),
            Line,
            Office("SlideShowSetUpDialog"),
            Office("SlideShowRehearseTimings"),
        ],
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_can_be_run() {
        for app in ListedApp::ALL {
            for menu in app.menus() {
                for row in menu.rows {
                    let (keys, sent) = match row {
                        Keys(_, keys) => (*keys, true),
                        Command(_, keys, id) => {
                            assert!((1..=0xffff).contains(id), "{app:?}: {id}");
                            (*keys, false)
                        }
                        Office(_) | Line => continue,
                    };
                    assert!((!sent && keys.is_empty()) || KeyCombo::parse(keys).is_some(), "{app:?}: {keys}");
                }
                assert!(!menu.rows(Language::EnUs, |name| Some((name.into(), false, true))).is_empty());
            }
        }
    }

    #[test]
    fn a_menu_never_says_the_same_twice() {
        for app in ListedApp::ALL {
            for lang in Language::ALL {
                for menu in app.menus() {
                    let mut labels: Vec<String> = menu
                        .rows(lang, |name| Some((name.into(), false, true)))
                        .into_iter()
                        .filter_map(|row| match row {
                            AppMenuRow::Item { label, .. } => Some(label),
                            _ => None,
                        })
                        .collect();
                    let count = labels.len();
                    labels.sort();
                    labels.dedup();
                    assert_eq!(count, labels.len(), "{app:?} {lang:?} {}", (menu.title)(lang));
                }
            }
        }
    }

    #[test]
    fn what_office_does_not_know_is_left_out() {
        let rows = WORD[0].rows(Language::EnUs, |name| {
            (name == "FileSave").then(|| ("Save".to_string(), false, false))
        });
        assert_eq!(
            rows,
            [AppMenuRow::Item {
                label: "Save".into(),
                shortcut: None,
                checked: false,
                enabled: false,
                run: AppCommand::Office("FileSave"),
            }]
        );
    }

    #[test]
    fn a_program_is_known_by_its_file() {
        assert_eq!(ListedApp::of_program("Discord"), Some(ListedApp::Discord));
        assert_eq!(ListedApp::of_program("WINWORD"), Some(ListedApp::Word));
        assert_eq!(ListedApp::of_program("discorddevelopment"), None);
    }
}
