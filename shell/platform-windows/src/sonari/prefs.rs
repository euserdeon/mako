//! Sonari's settings (`mako://settings`, also `chrome://settings`): every section of Chrome's
//! settings with Safari's and Sonari's own, a list of sections on the left, a search over all
//! of them, and each section's options in grouped cards. An option is a switch, a pop-up menu,
//! a text field, a button or a value; what the engine cannot do yet is shown dimmed and says so.

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use mako_ui::widgets::card::draw_card;
use mako_ui::widgets::popup::{PopupButtonLook, PopupList, draw_button};
use mako_ui::widgets::scrollbar::draw_overlay_scrollbar;
use mako_ui::widgets::slider::{SliderLook, SliderMotion, draw_slider_track_and_knob};
use mako_ui::widgets::switch::{SwitchLook, SwitchMotion, draw_switch};
use mako_ui::widgets::text_field::{
    SearchFieldLook, TextField, TextInputLook, draw_search_field, draw_text_input,
};
use shell_core::i18n::fill;
use shell_core::sonari::groups::GroupId;
use shell_core::sonari::settings::{
    AutoPlay, DownloadsKept, HistoryKept, MemorySaver, NewPage, OpensWith, PAGE_LANGUAGES,
    PagesInTabs, Permission, PopUps, SearchEngine, SonariSettings, StartBackground, TabLayout, ThemeChoice,
    ThirdPartyCookies, TrackingLevel, UserAgent, ZOOM_STEPS,
};
use shell_core::sonari::downloads::format_size;
use shell_core::sonari::settings::PermissionKind;
use shell_core::sonari::site_list::Topic;
use shell_core::sonari::update::{Stage, Trouble};
use shell_core::{GlassProfile, SonariStrings};

use super::language::language_name;
use super::prefs_list::{ListGeom, ListHit, ListState, ListView, Mark, Room};
use super::prefs_lists::{Page, of_topic};
use super::prefs_places::Place;
use super::scene::Scene;

/// A section of the settings, as Chrome and Safari split them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Pane {
    #[default]
    General,
    Appearance,
    Tabs,
    Search,
    AutoFill,
    Privacy,
    Security,
    Websites,
    Extensions,
    Performance,
    Downloads,
    Languages,
    Accessibility,
    System,
    Advanced,
    Updates,
    About,
}

impl Pane {
    pub(super) const ALL: [Self; 17] = [
        Self::General,
        Self::Appearance,
        Self::Tabs,
        Self::Search,
        Self::AutoFill,
        Self::Privacy,
        Self::Security,
        Self::Websites,
        Self::Extensions,
        Self::Performance,
        Self::Downloads,
        Self::Languages,
        Self::Accessibility,
        Self::System,
        Self::Advanced,
        Self::Updates,
        Self::About,
    ];

    fn glyph(self) -> char {
        match self {
            Self::General => cup::GEAR_ALT,
            Self::Appearance => cup::CIRCLE_LEFTHALF_FILL,
            Self::Tabs => cup::SQUARE_SPLIT_2X1,
            Self::Search => cup::SEARCH,
            Self::AutoFill => cup::PENCIL,
            Self::Privacy => cup::EYE_SLASH,
            Self::Security => cup::LOCK_SHIELD,
            Self::Websites => cup::GLOBE,
            Self::Extensions => cup::SQUARE_GRID_2X2,
            Self::Performance => cup::BOLT,
            Self::Downloads => cup::ARROW_DOWN_CIRCLE,
            Self::Languages => cup::DOC,
            Self::Accessibility => cup::EYE,
            Self::System => cup::DESKTOPCOMPUTER,
            Self::Advanced => cup::SLIDER_HORIZONTAL_3,
            Self::Updates => cup::ARROW_CLOCKWISE,
            Self::About => cup::INFO_CIRCLE,
        }
    }

    pub(super) fn label(self, t: &SonariStrings) -> &'static str {
        match self {
            Self::General => t.pane_general,
            Self::Appearance => t.sec_appearance,
            Self::Tabs => t.pane_tabs,
            Self::Search => t.pane_search,
            Self::AutoFill => t.pane_autofill,
            Self::Privacy => t.pane_privacy,
            Self::Security => t.pane_security,
            Self::Websites => t.pane_websites,
            Self::Extensions => t.pane_extensions,
            Self::Performance => t.sec_performance,
            Self::Downloads => t.sec_downloads,
            Self::Languages => t.sec_languages,
            Self::Accessibility => t.sec_accessibility,
            Self::System => t.sec_system,
            Self::Advanced => t.pane_advanced,
            Self::Updates => t.about_updates,
            Self::About => t.sec_about,
        }
    }

    /// Its part of the address: `mako://settings/privacy`.
    pub(super) fn slug(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Appearance => "appearance",
            Self::Tabs => "tabs",
            Self::Search => "search",
            Self::AutoFill => "autofill",
            Self::Privacy => "privacy",
            Self::Security => "security",
            Self::Websites => "content",
            Self::Extensions => "extensions",
            Self::Performance => "performance",
            Self::Downloads => "downloads",
            Self::Languages => "languages",
            Self::Accessibility => "accessibility",
            Self::System => "system",
            Self::Advanced => "advanced",
            Self::Updates => "updates",
            Self::About => "help",
        }
    }

    /// The section an address names, with Chrome's names for them too.
    pub(super) fn from_slug(slug: &str) -> Option<Self> {
        let slug = slug
            .split(['/', '?', '#'])
            .next()
            .unwrap_or(slug)
            .to_ascii_lowercase();
        Some(match slug.as_str() {
            "general" | "onstartup" | "defaultbrowser" | "people" | "syncsetup" => Self::General,
            "appearance" | "fonts" => Self::Appearance,
            "tabs" => Self::Tabs,
            "search" | "searchengines" => Self::Search,
            "autofill" | "passwords" | "payments" | "addresses" => Self::AutoFill,
            "privacy" | "clearbrowserdata" | "cookies" | "trackingprevention" => Self::Privacy,
            "security" | "certificates" => Self::Security,
            "content" | "sites" | "websites" | "sitesettings" => Self::Websites,
            "extensions" => Self::Extensions,
            "performance" => Self::Performance,
            "downloads" => Self::Downloads,
            "languages" => Self::Languages,
            "accessibility" => Self::Accessibility,
            "system" | "reset" => Self::System,
            "advanced" | "developer" => Self::Advanced,
            "updates" | "update" => Self::Updates,
            "help" | "about" => Self::About,
            _ => return None,
        })
    }
}

/// One setting, as the rows and menus name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Key {
    OpensWith,
    /// The same choice, where the tabs are: on, it opens with those of last time.
    TabsComeBack,
    NewWindows,
    NewTabs,
    Homepage,
    SetHomepage,
    ShowHome,
    HistoryKept,
    DefaultBrowser,
    Welcome,
    Theme,
    ColorInTabBar,
    FavoritesBar,
    FavoritesButton,
    PrivacyButton,
    StatusBar,
    FullAddress,
    TabLayout,
    AlwaysTitles,
    PagesInTabs,
    CtrlClick,
    NewTabActive,
    CtrlNumber,
    WebsiteIcons,
    SearchEngine,
    EngineSuggestions,
    SonariSuggestions,
    ShowStartPage,
    SavePasswords,
    AutofillForms,
    ClearData,
    Tracking,
    ThirdPartyCookies,
    /// Trackers kept out; the Privacy Report.
    BlockTrackers,
    BlockAds,
    /// Pages that can be read open in the Reader by themselves.
    ReaderAlways,
    PrivacyReport,
    SafeBrowsing,
    HttpsFirst,
    JavaScript,
    Certificates,
    PageZoom,
    AutoPlay,
    Camera,
    Microphone,
    Location,
    Notifications,
    Sensors,
    SiteDownloads,
    FileEditing,
    Clipboard,
    LocalFonts,
    Midi,
    WindowManagement,
    Sound,
    Images,
    PopUps,
    /// The control of the `n`th entry of the page's list; the list's order; which it shows.
    Line(usize),
    ListOrder,
    ListShow,
    /// On a site's page: its own setting of a kind; an app it opens, `n`th, no longer; what it
    /// keeps here, gone; the site itself; every setting of its own, gone, and back.
    Own(Topic),
    AppRemove(usize),
    SiteClear,
    SiteOpen,
    SiteRestore,
    SiteUndo,
    /// Bring over the bookmarks and history of the other browser found `n`th.
    Import(usize),
    /// Bring over the links of a bookmarks HTML file.
    ImportFile,
    ImportPasswords,
    /// Shows the tabs that came from another browser.
    ImportedTabs,
    /// The installed extension `n`th: on or off, its page, remove it.
    ExtEnabled(usize),
    ExtOpen(usize),
    ExtRemove(usize),
    /// Open the Chrome Web Store, or add from a package or a folder.
    ExtStore,
    ExtPackage,
    ExtFolder,
    MemorySaver,
    ChangeFolder,
    DownloadsAsk,
    DownloadsShowDone,
    DownloadsInParts,
    DownloadsKept,
    OpenSafe,
    AppLanguage,
    PageLanguage,
    HardwareAcceleration,
    /// Starts Sonari again, for what was chosen to take effect.
    Relaunch,
    Proxy,
    Develop,
    UserAgent,
    Reset,
    /// Shown, not changed.
    Info,
    StartBackground,
    StartPicture,
    StartSoft,
    StartMonitor,
    ReduceMotion,
    /// The next step with a newer Sonari: look, bring, give up, start again.
    UpdateNow,
    AutoUpdate,
    /// What each version brought, on the page of the releases.
    UpdateNotes,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Control {
    Toggle(bool),
    /// The choices and the one chosen.
    Choice(Vec<String>, usize),
    /// Step `index` of `count`, and what it reads.
    Slider { index: usize, count: usize, label: String },
    Text,
    Button(String),
    /// A value to read.
    Info(String),
    /// Sonari itself, with its icon, how it stands with newer versions (how much of one came, while
    /// it does) and a button for what can be done; `main` when the button is what is waited for.
    Update {
        detail: String,
        progress: Option<f32>,
        caption: String,
        main: bool,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    pub key: Key,
    pub label: String,
    pub control: Control,
    /// The page a click on the row opens, and what it says of it.
    pub page: Option<(Place, String)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Group {
    pub title: String,
    pub rows: Vec<Row>,
    /// A line under the card.
    pub note: String,
}

pub(super) fn toggle(key: Key, label: &str, on: bool) -> Row {
    Row {
        key,
        label: label.to_string(),
        control: Control::Toggle(on),
        page: None,
    }
}

/// `row`, which opens `place`, about which it says `said`.
pub(super) fn leads(row: Row, place: Place, said: String) -> Row {
    Row { page: Some((place, said)), ..row }
}

fn choice(key: Key, label: &str, choices: &[&str], index: usize) -> Row {
    Row {
        key,
        label: label.to_string(),
        control: Control::Choice(choices.iter().map(|c| c.to_string()).collect(), index),
        page: None,
    }
}

fn slider(key: Key, label: &str, index: usize, count: usize, value: String) -> Row {
    Row {
        key,
        label: label.to_string(),
        control: Control::Slider { index, count, label: value },
        page: None,
    }
}

pub(super) fn button(key: Key, label: &str, caption: &str) -> Row {
    Row {
        key,
        label: label.to_string(),
        control: Control::Button(caption.to_string()),
        page: None,
    }
}

pub(super) fn info(label: &str, value: &str) -> Row {
    Row {
        key: Key::Info,
        label: label.to_string(),
        control: Control::Info(value.to_string()),
        page: None,
    }
}

pub(super) fn group(title: &str, rows: Vec<Row>) -> Group {
    Group {
        title: title.to_string(),
        rows,
        note: String::new(),
    }
}

pub(super) fn index_of<T: PartialEq + Copy>(all: &[T], value: T) -> usize {
    all.iter().position(|&v| v == value).unwrap_or(0)
}

const OPENS: [OpensWith; 4] = [
    OpensWith::NewWindow,
    OpensWith::NewPrivateWindow,
    OpensWith::LastSession,
    OpensWith::Homepage,
];
const NEW_PAGES: [NewPage; 4] = [
    NewPage::StartPage,
    NewPage::Homepage,
    NewPage::EmptyPage,
    NewPage::SamePage,
];
const LAYOUTS: [TabLayout; 3] = [TabLayout::Separate, TabLayout::Compact, TabLayout::Drops];
const IN_TABS: [PagesInTabs; 3] = [
    PagesInTabs::Never,
    PagesInTabs::Automatically,
    PagesInTabs::Always,
];
const THEMES: [ThemeChoice; 3] = [ThemeChoice::Device, ThemeChoice::Light, ThemeChoice::Dark];
const TRACKING: [TrackingLevel; 4] = [
    TrackingLevel::Off,
    TrackingLevel::Basic,
    TrackingLevel::Balanced,
    TrackingLevel::Strict,
];
const COOKIES: [ThirdPartyCookies; 3] = [
    ThirdPartyCookies::Allow,
    ThirdPartyCookies::BlockInPrivate,
    ThirdPartyCookies::Block,
];
const SAVERS: [MemorySaver; 4] = [
    MemorySaver::Off,
    MemorySaver::Moderate,
    MemorySaver::Balanced,
    MemorySaver::Maximum,
];

pub(super) fn zoom_label(zoom: f64) -> String {
    let percent = (zoom * 100.0).round().to_string();
    shell_core::i18n::format::format_percent(&percent, shell_core::i18n::active_language())
}

/// An extension of another browser, as its row offers it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct OfferRow {
    pub name: String,
    pub description: String,
    pub browsers: Vec<String>,
    /// The key of its icon in the extensions' icons.
    pub icon: String,
    /// Sonari already has it.
    pub added: bool,
}

/// An installed extension, as its card shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct ExtensionRow {
    /// The engine's id for it, which its icon is kept by.
    pub id: String,
    pub title: String,
    pub description: String,
    pub enabled: bool,
    /// It has a page to open (its button's popup, or its options).
    pub page: bool,
    /// What it may do, a line each.
    pub can: Vec<String>,
}

/// What the About section says that the settings do not: the versions.
#[derive(Clone, Debug, Default)]
pub(super) struct About {
    pub sonari: String,
    pub engine: String,
    /// The other browsers found on this PC, by name.
    pub browsers: Vec<String>,
    /// How the last import went (or that one is going).
    pub import_status: String,
    /// The group with the tabs that came last, and the browser they came from.
    pub imported_tabs: Option<(GroupId, String)>,
    /// The same as `import_status`, of a passwords file alone.
    pub passwords_status: String,
    /// The extensions the engine has, and those the other browsers have (name and browser).
    pub extensions: Vec<ExtensionRow>,
    pub elsewhere: Vec<OfferRow>,
    /// An extension is being got ready or confirmed: no other can be added meanwhile.
    pub adding: bool,
    /// How the last extension added went.
    pub extension_status: String,
    /// How Sonari is with newer versions of itself, and the time of the last look that worked.
    pub update: Stage,
    pub update_checked: String,
    /// What was chosen that waits for Sonari to start again.
    pub waiting: Waiting,
}

/// The settings the engine takes only as it starts, and whether each was changed since.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Waiting {
    pub graphics: bool,
    pub auto_play: bool,
    pub page_language: bool,
}

impl Waiting {
    pub(super) fn between(started: &SonariSettings, now: &SonariSettings) -> Self {
        Self {
            graphics: started.hardware_acceleration != now.hardware_acceleration,
            auto_play: started.auto_play != now.auto_play,
            page_language: started.page_language != now.page_language,
        }
    }
}

/// `group` has a setting that takes effect when Sonari starts again: it says so, and once that was
/// changed (`waiting`) has a button for it right under the row of `key`.
fn restarts(mut group: Group, key: Key, waiting: bool, t: &SonariStrings) -> Group {
    group.note = if waiting { t.update_restart_tabs } else { t.restart_note }.to_string();
    if waiting {
        let at = group.rows.iter().position(|row| row.key == key).map_or(group.rows.len(), |n| n + 1);
        group.rows.insert(at, button(Key::Relaunch, t.restart_to_apply, t.update_restart));
    }
    group
}

/// The row of Sonari itself in the updates: what is known, and the button for what comes next.
fn update_row(t: &SonariStrings, about: &About) -> Row {
    let mark = t.decimal_mark.chars().next().unwrap_or('.');
    let bytes = |n: u64| format_size(n, mark);
    let here = if about.update_checked.is_empty() {
        fill(t.update_here, &[&about.sonari])
    } else {
        fill(t.update_checked, &[&about.sonari, &about.update_checked])
    };
    let mut progress = None;
    let (label, detail, caption, main) = match about.update {
        Stage::Unknown => (fill(t.update_unknown, &[&about.sonari]), String::new(), t.update_look, false),
        Stage::Looking => (t.update_looking.to_string(), here, "", false),
        Stage::Newest => (t.update_newest.to_string(), here, t.update_look, false),
        Stage::Found { version, size } => (fill(t.update_found, &[&version]), bytes(size), t.update_get, true),
        Stage::Coming { version, got, size } => {
            progress = Some((got as f64 / size.max(1) as f64).clamp(0.0, 1.0) as f32);
            (fill(t.update_coming, &[&version]), fill(t.download_progress_open, &[&bytes(got), &bytes(size)]), t.ask_cancel, false)
        }
        Stage::Ready { version } => (fill(t.update_ready, &[&version]), t.update_ready_detail.to_string(), t.update_restart, true),
        Stage::Failed(trouble) => {
            let (label, detail, caption) = match trouble {
                Trouble::Offline => (t.update_failed, t.update_offline, t.download_retry),
                Trouble::Unavailable => (t.update_failed, t.update_unavailable, t.download_retry),
                Trouble::Untrusted => (t.update_untrusted, t.update_untrusted_detail, t.download_retry),
                Trouble::Folder => (t.update_folder, t.update_folder_detail, t.update_open_page),
            };
            (label.to_string(), detail.to_string(), caption, false)
        }
    };
    Row {
        // Nothing to do while it looks.
        key: if caption.is_empty() { Key::Info } else { Key::UpdateNow },
        label,
        control: Control::Update { detail, progress, caption: caption.to_string(), main },
        page: None,
    }
}

/// How wide a row's control is, in pixels.
pub(super) fn control_width(text: &mut TextEngine, control: &Control, s: f32) -> f32 {
    let size = (Typography::BODY * s).round();
    match control {
        Control::Toggle(_) => (mako_ui::widgets::switch::TRACK_WIDTH * s).round(),
        Control::Text => 300.0 * s,
        Control::Slider { .. } => 240.0 * s,
        Control::Choice(choices, _) => {
            let widest = choices.iter().map(|c| text.measure_width(c, FontFace::Regular, size)).fold(0.0f32, f32::max);
            widest + 44.0 * s
        }
        Control::Button(caption) => text.measure_width(caption, FontFace::Regular, size) + 28.0 * s,
        Control::Info(value) => text.measure_width(value, FontFace::Regular, size) + 4.0 * s,
        Control::Update { caption, main, .. } => {
            let face = if *main { FontFace::Semibold } else { FontFace::Regular };
            text.measure_width(caption, face, size) + 32.0 * s
        }
    }
}

/// The kind of setting a site can have of its own that `key` is what every other site gets of.
fn topic_of(key: Key) -> Option<Topic> {
    Some(match key {
        Key::PageZoom => Topic::Zoom,
        Key::ReaderAlways => Topic::Reader,
        Key::AutoPlay => Topic::AutoPlay,
        Key::PopUps => Topic::PopUps,
        Key::Location => Topic::Permission(PermissionKind::Location),
        Key::Camera => Topic::Permission(PermissionKind::Camera),
        Key::Microphone => Topic::Permission(PermissionKind::Microphone),
        Key::Notifications => Topic::Permission(PermissionKind::Notifications),
        Key::Sensors => Topic::Permission(PermissionKind::Sensors),
        Key::SiteDownloads => Topic::Permission(PermissionKind::Downloads),
        Key::FileEditing => Topic::Permission(PermissionKind::FileEditing),
        Key::Clipboard => Topic::Permission(PermissionKind::Clipboard),
        Key::LocalFonts => Topic::Permission(PermissionKind::LocalFonts),
        Key::Midi => Topic::Permission(PermissionKind::Midi),
        Key::WindowManagement => Topic::Permission(PermissionKind::WindowManagement),
        _ => return None,
    })
}

/// What `pane` shows, from the settings as they are: its rows, without the lists and the ways to
/// them, which `prefs_lists.rs` adds.
pub(super) fn groups(
    pane: Pane,
    set: &SonariSettings,
    t: &SonariStrings,
    about: &About,
) -> Vec<Group> {
    let pages = [t.page_start, t.page_homepage, t.page_empty, t.page_same];
    let kept = [
        t.after_one_day,
        t.after_one_week,
        t.after_two_weeks,
        t.after_one_month,
        t.after_one_year,
        t.manually,
    ];
    let perms = [t.ask, t.deny, t.allow];
    let perm = |key: Key, label: &str, value: Permission| {
        choice(key, label, &perms, index_of(&Permission::ALL, value))
    };
    match pane {
        Pane::General => vec![
            group(
                "",
                vec![
                    choice(
                        Key::OpensWith,
                        t.opens_with,
                        &[
                            t.opens_new_window,
                            t.opens_new_private_window,
                            t.opens_last_session,
                            t.opens_homepage,
                        ],
                        index_of(&OPENS, set.opens_with),
                    ),
                    choice(Key::NewWindows, t.new_windows_open_with, &pages, index_of(&NEW_PAGES, set.new_windows)),
                    choice(Key::NewTabs, t.new_tabs_open_with, &pages, index_of(&NEW_PAGES, set.new_tabs)),
                    Row {
                        key: Key::Homepage,
                        label: t.homepage.to_string(),
                        control: Control::Text,
                        page: None,
                    },
                    button(Key::SetHomepage, "", t.set_to_current_page),
                    toggle(Key::ShowHome, t.show_home_button, set.show_home_button),
                ],
            ),
            group(
                "",
                vec![
                    choice(Key::HistoryKept, t.remove_history_items, &kept, index_of(&HistoryKept::ALL, set.history_kept)),
                    button(Key::DefaultBrowser, t.default_browser, t.make_default),
                    button(Key::Welcome, t.welcome_row, t.open_button),
                ],
            ),
            {
                let mut rows: Vec<Row> = about
                    .browsers
                    .iter()
                    .enumerate()
                    .map(|(n, name)| button(Key::Import(n), name, t.import_action))
                    .collect();
                if rows.is_empty() {
                    rows.push(info(t.import_none, ""));
                }
                if let Some((_, browser)) = &about.imported_tabs {
                    rows.push(button(Key::ImportedTabs, &fill(t.import_tabs_row, &[browser]), t.open_button));
                }
                rows.push(button(Key::ImportFile, t.import_file, t.import_choose));
                rows.push(button(Key::ImportPasswords, t.import_passwords, t.import_choose));
                let mut import = group(t.import_title, rows);
                import.note = if about.import_status.is_empty() {
                    format!("{} {}", t.import_note, t.import_passwords_how)
                } else {
                    about.import_status.clone()
                };
                import
            },
        ],
        Pane::Appearance => vec![
            group(
                "",
                vec![
                    choice(Key::Theme, t.theme_mode, &[t.theme_device, t.theme_light, t.theme_dark], index_of(&THEMES, set.theme)),
                    toggle(Key::ColorInTabBar, t.color_in_tab_bar, set.color_in_tab_bar),
                    toggle(Key::FavoritesBar, t.show_favorites_bar, set.favorites_bar),
                    toggle(Key::FavoritesButton, t.show_favorites_button, set.favorites_button),
                    toggle(Key::PrivacyButton, t.privacy_button_row, set.privacy_button),
                    toggle(Key::StatusBar, t.show_status_bar, set.status_bar),
                    toggle(Key::FullAddress, t.show_full_address, set.show_full_address),
                ],
            ),
            group(
                t.page_start,
                vec![
                    choice(
                        Key::StartBackground,
                        t.start_bg_title,
                        &[t.start_bg_wallpaper, t.start_bg_space, t.start_bg_picture, t.start_bg_plain],
                        index_of(&StartBackground::ALL, set.start_background),
                    ),
                    button(Key::StartPicture, t.start_picture_row, t.ext_choose),
                    toggle(Key::StartSoft, t.start_soft_row, set.start_soft),
                    toggle(Key::StartMonitor, t.start_monitor_row, set.shows_start_monitor()),
                ],
            ),
        ],
        Pane::Tabs => vec![group(
            "",
            vec![
                choice(Key::TabLayout, t.tab_layout, &[t.layout_separate, t.layout_compact, t.layout_drops], index_of(&LAYOUTS, set.tab_layout)),
                toggle(Key::TabsComeBack, t.tabs_come_back, set.opens_with == OpensWith::LastSession),
                toggle(Key::AlwaysTitles, t.always_show_titles, set.always_show_titles),
                choice(Key::PagesInTabs, t.pages_in_tabs, &[t.never, t.automatically, t.always], index_of(&IN_TABS, set.pages_in_tabs)),
                toggle(Key::CtrlClick, t.ctrl_click_tab, set.ctrl_click_opens_tab),
                toggle(Key::NewTabActive, t.new_tab_active, set.new_tab_comes_forward),
                toggle(Key::CtrlNumber, t.ctrl_number_tabs, set.ctrl_number_switches_tabs),
                toggle(Key::WebsiteIcons, t.website_icons, set.website_icons_in_tabs),
            ],
        )],
        Pane::Search => {
            let engines: Vec<&str> = SearchEngine::ALL
                .iter()
                .map(|e| e.name())
                .chain(set.custom_engines.iter().map(|c| c.name.as_str()))
                .collect();
            let chosen = match set.chosen_custom() {
                Some(_) => SearchEngine::ALL.len() + set.custom_engine.unwrap_or(0),
                None => index_of(&SearchEngine::ALL, set.search_engine),
            };
            vec![group(
                "",
                vec![
                    choice(Key::SearchEngine, t.search_engine, &engines, chosen),
                    toggle(Key::EngineSuggestions, t.engine_suggestions, set.engine_suggestions),
                    toggle(Key::SonariSuggestions, t.sonari_suggestions, set.sonari_suggestions),
                    toggle(Key::ShowStartPage, t.show_start_page, set.show_favorites_in_search),
                ],
            )]
        }
        Pane::AutoFill => {
            let mut g = group(
                t.autofill_caption,
                vec![
                    toggle(Key::SavePasswords, t.autofill_passwords, set.save_passwords),
                    toggle(Key::AutofillForms, t.autofill_forms, set.autofill_forms),
                ],
            );
            g.note = t.forms_note.to_string();
            vec![g]
        }
        Pane::Privacy => vec![
            {
                let mut kept_out = group(
                    "",
                    vec![
                        toggle(Key::BlockTrackers, t.prevent_tracking, set.block_trackers),
                        toggle(Key::BlockAds, t.block_ads, set.block_ads),
                        button(Key::PrivacyReport, t.privacy_report, t.privacy_show_report),
                    ],
                );
                kept_out.note = t.block_ads_note.to_string();
                kept_out
            },
            {
                let none = set.sites_with_trackers().next().is_none();
                let mut allowed = group("", vec![of_topic(info(t.privacy_sites_allowed, ""), Topic::Trackers, set, t)]);
                if none {
                    allowed.note = fill(t.privacy_sites_allowed_none, &[&super::privacy_ui::here(t, set)]);
                }
                allowed
            },
            group(
                "",
                vec![
                    button(Key::ClearData, t.clear_browsing_data, t.clear_now),
                    choice(
                        Key::Tracking,
                        t.tracking_level,
                        &[t.tracking_off, t.tracking_basic, t.tracking_balanced, t.tracking_strict],
                        index_of(&TRACKING, set.tracking),
                    ),
                    choice(
                        Key::ThirdPartyCookies,
                        t.third_party_cookies,
                        &[t.cookies_allow, t.cookies_block_private, t.cookies_block],
                        index_of(&COOKIES, set.third_party_cookies),
                    ),
                ],
            ),
        ],
        Pane::Security => vec![
            group(
                "",
                vec![
                    choice(Key::SafeBrowsing, t.safe_browsing, &[t.safe_standard, t.safe_off], usize::from(!set.fraud_warning)),
                    toggle(Key::HttpsFirst, t.https_first, set.https_first),
                    toggle(Key::JavaScript, t.javascript, set.javascript),
                    button(Key::Certificates, t.manage_certificates, t.open_button),
                ],
            ),
        ],
        Pane::Websites => {
            let mut permissions = group(
                t.permissions_title,
                vec![
                    perm(Key::Location, t.site_location, set.location),
                    perm(Key::Camera, t.site_camera, set.camera),
                    perm(Key::Microphone, t.site_microphone, set.microphone),
                    perm(Key::Notifications, t.site_notifications, set.notifications),
                    perm(Key::Sensors, t.site_sensors, set.sensors),
                    perm(Key::SiteDownloads, t.site_downloads, set.downloads),
                    perm(Key::FileEditing, t.site_file_editing, set.file_editing),
                    perm(Key::Clipboard, t.site_clipboard, set.clipboard),
                    perm(Key::LocalFonts, t.site_fonts, set.local_fonts),
                    perm(Key::Midi, t.site_midi, set.midi),
                    perm(Key::WindowManagement, t.site_window_management, set.window_management),
                ],
            );
            let mut content = group(
                t.content_title,
                vec![
                    slider(
                        Key::PageZoom,
                        t.site_page_zoom,
                        ZOOM_STEPS
                            .iter()
                            .position(|&z| (z - set.page_zoom).abs() < 0.001)
                            .unwrap_or(3),
                        ZOOM_STEPS.len(),
                        zoom_label(set.page_zoom),
                    ),
                    choice(
                        Key::AutoPlay,
                        t.site_auto_play,
                        &[t.allow_all_auto_play, t.stop_media_with_sound, t.never_auto_play],
                        index_of(&AutoPlay::ALL, set.auto_play),
                    ),
                    toggle(Key::ReaderAlways, t.reader_auto, set.reader.always),
                    toggle(Key::Sound, t.site_sound, set.sound),
                    toggle(Key::Images, t.site_images, set.images),
                    choice(
                        Key::PopUps,
                        t.site_pop_ups,
                        &[t.block_and_notify, t.block, t.allow],
                        index_of(&PopUps::ALL, set.pop_ups),
                    ),
                ],
            );
            content = restarts(content, Key::AutoPlay, about.waiting.auto_play, t);
            // Each opens the sites with a choice of their own of it.
            let lead = |row: Row| match topic_of(row.key) {
                Some(topic) => of_topic(row, topic, set, t),
                None => row,
            };
            let apps = of_topic(info(t.site_apps, ""), Topic::Apps, set, t);
            permissions.rows = permissions.rows.into_iter().map(lead).chain([apps]).collect();
            content.rows = content.rows.into_iter().map(lead).collect();
            vec![permissions, content]
        }
        Pane::Extensions => {
            let rows = vec![
                button(Key::ExtStore, t.ext_store, t.ext_store_open),
                button(Key::ExtPackage, t.ext_package, t.ext_choose),
                button(Key::ExtFolder, t.ext_folder, t.ext_choose),
            ];
            let mut add = group(t.ext_add_group, rows);
            add.note = if about.extension_status.is_empty() { t.ext_store_note.to_string() } else { about.extension_status.clone() };
            vec![add]
        }
        Pane::Performance => vec![
            Group {
                title: String::new(),
                rows: vec![choice(
                    Key::MemorySaver,
                    t.memory_saver,
                    &[t.saver_off, t.saver_moderate, t.saver_balanced, t.saver_maximum],
                    index_of(&SAVERS, set.memory_saver),
                )],
                note: t.memory_note.to_string(),
            },
        ],
        Pane::Downloads => {
            let folder = if set.download_folder.is_empty() {
                t.downloads_folder.to_string()
            } else {
                set.download_folder.clone()
            };
            vec![group(
                "",
                vec![
                    info(t.download_location, &folder),
                    button(Key::ChangeFolder, "", t.change_button),
                    toggle(Key::DownloadsAsk, t.downloads_ask, set.downloads_ask),
                    toggle(Key::DownloadsShowDone, t.downloads_show_done, set.downloads_show_done),
                    toggle(Key::DownloadsInParts, t.downloads_in_parts, set.downloads_in_parts),
                    choice(
                        Key::DownloadsKept,
                        t.remove_download_items,
                        &[t.after_one_day, t.when_sonari_quits, t.upon_success, t.manually],
                        index_of(&DownloadsKept::ALL, set.downloads_kept),
                    ),
                    toggle(Key::OpenSafe, t.open_safe_files, set.open_safe_downloads),
                ],
            )]
        }
        Pane::Languages => {
            let spoken = SonariSettings::languages();
            let said: Vec<&str> = spoken.iter().map(|&choice| language_name(choice, t)).collect();
            let own = group("", vec![choice(Key::AppLanguage, t.app_language, &said, index_of(&spoken, set.language))]);
            let mut names: Vec<&str> = vec![t.language_sonari];
            names.extend(PAGE_LANGUAGES.iter().map(|(_, name)| *name));
            let current = PAGE_LANGUAGES
                .iter()
                .position(|(tag, _)| *tag == set.page_language)
                .map_or(0, |n| n + 1);
            let g = group(
                "",
                vec![
                    choice(Key::PageLanguage, t.page_language, &names, current),
                ],
            );
            vec![own, restarts(g, Key::PageLanguage, about.waiting.page_language, t)]
        }
        Pane::Accessibility => {
            let mut g = group("", vec![toggle(Key::ReduceMotion, t.reduce_motion_row, set.reduce_motion)]);
            g.note = t.reduce_motion_note.to_string();
            vec![g]
        }
        Pane::System => {
            let g = group(
                "",
                vec![
                    toggle(Key::HardwareAcceleration, t.hardware_acceleration, set.hardware_acceleration),
                    button(Key::Proxy, t.proxy_settings, t.open_button),
                ],
            );
            vec![restarts(g, Key::HardwareAcceleration, about.waiting.graphics, t)]
        }
        Pane::Advanced => {
            let agents: Vec<&str> = UserAgent::ALL
                .iter()
                .map(|a| match a {
                    UserAgent::Default | UserAgent::Chrome => t.ua_default,
                    UserAgent::Engine => t.ua_engine,
                    other => other.name().unwrap_or_default(),
                })
                .collect();
            vec![
                group(
                    t.developer_title,
                    vec![
                        toggle(Key::Develop, t.show_develop, set.show_develop),
                        choice(Key::UserAgent, t.user_agent, &agents, index_of(&UserAgent::ALL, set.user_agent)),
                    ],
                ),
                group("", vec![button(Key::Reset, t.reset_settings, t.reset_button)]),
            ]
        }
        Pane::Updates => {
            let mut auto = group("", vec![toggle(Key::AutoUpdate, t.update_auto, set.auto_update)]);
            auto.note = t.update_auto_note.to_string();
            vec![
                group("", vec![update_row(t, about)]),
                auto,
                group("", vec![button(Key::UpdateNotes, t.update_notes, t.open_button)]),
            ]
        }
        Pane::About => vec![group(
            "",
            vec![
                info(t.about_version, &about.sonari),
                info(t.about_engine, &about.engine),
                info(t.about_engine_updates, t.about_updates_value),
            ],
        )],
    }
}

/// Every section's rows whose label has every word of `query`, each group named after its
/// section, as Chrome's settings search shows them.
pub(super) fn search(
    query: &str,
    set: &SonariSettings,
    t: &SonariStrings,
    about: &About,
) -> Vec<Group> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for pane in Pane::ALL {
        let mut before = false;
        let rows: Vec<Row> = groups(pane, set, t, about)
            .into_iter()
            .flat_map(|g| g.rows)
            .filter(|row| {
                // The updates' row says how they stand, not what it is.
                let named = if matches!(row.control, Control::Update { .. }) { pane.label(t) } else { "" };
                let hay = format!("{named} {} {}", row.label, control_text(row)).to_lowercase();
                // The button that starts Sonari again comes with the row it is for.
                before = if row.key == Key::Relaunch { before } else { !row.label.is_empty() && words.iter().all(|w| hay.contains(w.as_str())) };
                before
            })
            .collect();
        if !rows.is_empty() {
            out.push(group(pane.label(t), rows));
        }
    }
    out
}

/// Turns a switch.
pub(super) fn set_toggle(set: &mut SonariSettings, key: Key, on: bool) {
    match key {
        Key::ShowHome => set.show_home_button = on,
        Key::ColorInTabBar => set.color_in_tab_bar = on,
        Key::FavoritesBar => set.favorites_bar = on,
        Key::FavoritesButton => set.favorites_button = on,
        Key::PrivacyButton => set.privacy_button = on,
        Key::BlockTrackers => set.block_trackers = on,
        Key::BlockAds => set.block_ads = on,
        Key::ReaderAlways => set.reader.always = on,
        Key::StartSoft => set.start_soft = on,
        Key::StartMonitor => set.show_start_monitor(on),
        Key::ReduceMotion => set.reduce_motion = on,
        Key::StatusBar => set.status_bar = on,
        Key::FullAddress => set.show_full_address = on,
        Key::AlwaysTitles => set.always_show_titles = on,
        Key::CtrlClick => set.ctrl_click_opens_tab = on,
        Key::NewTabActive => set.new_tab_comes_forward = on,
        Key::CtrlNumber => set.ctrl_number_switches_tabs = on,
        Key::WebsiteIcons => set.website_icons_in_tabs = on,
        Key::EngineSuggestions => set.engine_suggestions = on,
        Key::SonariSuggestions => set.sonari_suggestions = on,
        Key::ShowStartPage => set.show_favorites_in_search = on,
        Key::SavePasswords => set.save_passwords = on,
        Key::AutofillForms => set.autofill_forms = on,
        Key::HttpsFirst => set.https_first = on,
        Key::JavaScript => set.javascript = on,
        Key::Sound => set.sound = on,
        Key::Images => set.images = on,
        Key::DownloadsAsk => set.downloads_ask = on,
        Key::DownloadsShowDone => set.downloads_show_done = on,
        Key::DownloadsInParts => set.downloads_in_parts = on,
        Key::OpenSafe => set.open_safe_downloads = on,
        Key::HardwareAcceleration => set.hardware_acceleration = on,
        Key::TabsComeBack => set.opens_with = if on { OpensWith::LastSession } else { OpensWith::NewWindow },
        Key::Develop => set.show_develop = on,
        Key::AutoUpdate => set.auto_update = on,
        _ => {}
    }
}

fn pick<T: Copy>(all: &[T], index: usize) -> Option<T> {
    all.get(index).copied()
}

/// Picks choice `index` of a pop-up menu.
pub(super) fn set_choice(set: &mut SonariSettings, key: Key, index: usize) {
    let perm = pick(&Permission::ALL, index).unwrap_or_default();
    match key {
        Key::OpensWith => set.opens_with = pick(&OPENS, index).unwrap_or_default(),
        Key::NewWindows => set.new_windows = pick(&NEW_PAGES, index).unwrap_or_default(),
        Key::NewTabs => set.new_tabs = pick(&NEW_PAGES, index).unwrap_or_default(),
        Key::HistoryKept => set.history_kept = pick(&HistoryKept::ALL, index).unwrap_or_default(),
        Key::DownloadsKept => {
            set.downloads_kept = pick(&DownloadsKept::ALL, index).unwrap_or_default();
        }
        Key::Theme => set.theme = pick(&THEMES, index).unwrap_or_default(),
        Key::StartBackground => set.start_background = pick(&StartBackground::ALL, index).unwrap_or_default(),
        Key::TabLayout => set.tab_layout = pick(&LAYOUTS, index).unwrap_or_default(),
        Key::PagesInTabs => set.pages_in_tabs = pick(&IN_TABS, index).unwrap_or_default(),
        Key::SearchEngine => match index.checked_sub(SearchEngine::ALL.len()) {
            Some(own) if own < set.custom_engines.len() => set.custom_engine = Some(own),
            _ => {
                set.search_engine = pick(&SearchEngine::ALL, index).unwrap_or_default();
                set.custom_engine = None;
            }
        },
        Key::Tracking => set.tracking = pick(&TRACKING, index).unwrap_or_default(),
        Key::ThirdPartyCookies => {
            set.third_party_cookies = pick(&COOKIES, index).unwrap_or_default();
        }
        Key::SafeBrowsing => set.fraud_warning = index == 0,
        Key::PageZoom => set.page_zoom = ZOOM_STEPS.get(index).copied().unwrap_or(1.0),
        Key::AutoPlay => set.auto_play = pick(&AutoPlay::ALL, index).unwrap_or_default(),
        Key::Camera => set.camera = perm,
        Key::Microphone => set.microphone = perm,
        Key::Location => set.location = perm,
        Key::Notifications => set.notifications = perm,
        Key::Sensors => set.sensors = perm,
        Key::SiteDownloads => set.downloads = perm,
        Key::FileEditing => set.file_editing = perm,
        Key::Clipboard => set.clipboard = perm,
        Key::LocalFonts => set.local_fonts = perm,
        Key::Midi => set.midi = perm,
        Key::WindowManagement => set.window_management = perm,
        Key::PopUps => set.pop_ups = pick(&PopUps::ALL, index).unwrap_or_default(),
        Key::MemorySaver => set.memory_saver = pick(&SAVERS, index).unwrap_or_default(),
        Key::AppLanguage => set.language = SonariSettings::languages().get(index).copied().flatten(),
        Key::PageLanguage => {
            set.page_language = index
                .checked_sub(1)
                .and_then(|n| PAGE_LANGUAGES.get(n))
                .map_or(String::new(), |(tag, _)| (*tag).to_string());
        }
        Key::UserAgent => set.user_agent = pick(&UserAgent::ALL, index).unwrap_or_default(),
        _ => {}
    }
}

/// Something clickable on the settings page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PrefHit {
    Pane(Pane),
    Search,
    Control(Key),
    /// The way back up from a page inside a section.
    Up,
    /// The `n`th row, which opens a page.
    Page(usize),
    /// Something of the list that ends the page.
    List(ListHit),
}

#[derive(Clone, Debug, Default)]
pub(super) struct PrefsGeom {
    /// The list of sections on the left, and its search field.
    pub nav: RectF,
    pub search: RectF,
    pub panes: Vec<(Pane, RectF)>,
    /// The way back up and the icon before the heading, where there are.
    pub up: Option<RectF>,
    pub mark: Option<RectF>,
    pub heading: RectF,
    pub titles: Vec<(String, RectF)>,
    pub notes: Vec<(String, RectF)>,
    pub cards: Vec<RectF>,
    /// Each row: its key, the row and its control; then the controls of the list.
    pub rows: Vec<(Key, RectF, RectF)>,
    /// The rows that open a page.
    pub leads: Vec<usize>,
    pub list: Option<ListGeom>,
    /// The area that scrolls.
    pub content: RectF,
    pub height: f32,
}

/// Where the heading is below the top of the page.
const TOP: f32 = 22.0;
const ROW_H: f32 = 42.0;
/// What the chevron of a row that opens a page takes at its end.
const LEAD: f32 = 18.0;
/// The row of Sonari itself, with its icon.
const UPDATE_H: f32 = 84.0;
pub(super) const UPDATE_ICON: f32 = 52.0;
const NAV_W: f32 = 232.0;
const NAV_ROW: f32 = 30.0;
/// The least a section's row is squeezed to, for all of them to be seen in a low window.
const NAV_ROW_LEAST: f32 = 22.0;

/// The width of the section list, and of the column of groups beside it.
fn columns(area: RectF, s: f32) -> (f32, f32) {
    let nav = (NAV_W * s).round().min(area.width * 0.36);
    (nav, (680.0 * s).min(area.width - nav - 48.0 * s).max(220.0 * s))
}

/// What the layout of a page goes by besides the page: how far down it is, whether there is a way
/// up from it, what was done to its list and whether that can be undone.
pub(super) struct Shape<'a> {
    pub scroll: f32,
    pub inside: bool,
    pub state: &'a ListState,
    pub undo: bool,
}

/// Lays out the section list and `page` in `area`: each control as wide as its words, a note on as
/// many lines as it takes, and the list after all of it.
pub(super) fn lay_out(text: &mut TextEngine, area: RectF, s: f32, page: &Page, shape: &Shape<'_>, t: &SonariStrings) -> PrefsGeom {
    let groups = &page.groups;
    let (_, column) = columns(area, s);
    let size = (Typography::FOOTNOTE * s).round();
    let notes: Vec<Vec<String>> = groups
        .iter()
        .map(|group| super::dialog::wrap(&group.note, column - 8.0 * s, 4, &mut |t| text.measure_width(t, FontFace::Regular, size)))
        .collect();
    // The choices of a site are one under another: all as wide as the widest, for their words to
    // start at the same place.
    let is_own = |row: &Row| matches!((row.key, &row.control), (Key::Own(_), Control::Choice(..)));
    let of_site = groups.iter().flat_map(|g| &g.rows).filter(|row| is_own(row)).map(|row| control_width(text, &row.control, s)).fold(0.0, f32::max);
    let mut geom = place(area, s, groups, &notes, shape.scroll, |row| if is_own(row) { of_site } else { control_width(text, &row.control, s) });
    let line = geom.heading;
    if shape.inside {
        // Beside the heading, or before it where there is no room there.
        let side = (28.0 * s).round();
        let out = line.x - 4.0 * s - side - 8.0 * s;
        let fits = out >= geom.content.x + 6.0 * s;
        let x = if fits { out } else { line.x - 4.0 * s };
        geom.up = Some(RectF::new(x.round(), (line.center_y() - side * 0.5).round(), side, side));
        if !fits {
            geom.heading.x += side + 6.0 * s;
            geom.heading.width -= side + 6.0 * s;
        }
    }
    if page.mark.is_some() {
        let side = (28.0 * s).round();
        geom.mark = Some(RectF::new(geom.heading.x.round(), (line.center_y() - side * 0.5).round(), side, side));
        geom.heading.x += side + 10.0 * s;
        geom.heading.width -= side + 10.0 * s;
    }
    if let Some(list) = &page.list {
        let end = geom.content.y + geom.height - 20.0 * s - shape.scroll;
        let room = Room { left: line.x - 4.0 * s, column, top: end, view: geom.content, scale: s };
        let list = super::prefs_list::lay_out(text, list, shape.state, shape.undo, t, &room);
        geom.height = list.bottom + shape.scroll - geom.content.y + 24.0 * s;
        geom.rows.extend_from_slice(&list.controls);
        geom.list = Some(list);
    }
    geom
}

/// [`lay_out`] with the controls' widths given by `control_w` and every note on one line.
#[cfg(test)]
fn geometry(area: RectF, s: f32, groups: &[Group], scroll: f32, control_w: impl FnMut(&Row) -> f32) -> PrefsGeom {
    let notes: Vec<Vec<String>> = groups.iter().map(|group| vec![group.note.clone()]).collect();
    place(area, s, groups, &notes, scroll, control_w)
}

fn place(
    area: RectF,
    s: f32,
    groups: &[Group],
    notes: &[Vec<String>],
    scroll: f32,
    mut control_w: impl FnMut(&Row) -> f32,
) -> PrefsGeom {
    let mut geom = PrefsGeom::default();
    let (nav_w, column) = columns(area, s);
    geom.nav = RectF::new(area.x, area.y, nav_w, area.height);
    geom.search = RectF::new(
        area.x + 14.0 * s,
        area.y + 14.0 * s,
        nav_w - 28.0 * s,
        (30.0 * s).round(),
    );
    let mut y = geom.search.bottom() + 12.0 * s;
    let room = (area.bottom() - y - 10.0 * s) / Pane::ALL.len() as f32;
    let nav_row = room.clamp(NAV_ROW_LEAST * s, NAV_ROW * s).floor();
    for pane in Pane::ALL {
        geom.panes.push((pane, RectF::new(area.x + 10.0 * s, y, nav_w - 20.0 * s, nav_row)));
        y += nav_row;
    }
    let content = RectF::new(area.x + nav_w, area.y, area.width - nav_w, area.height);
    geom.content = content;
    let left = (content.x + (content.width - column) * 0.5).round();
    let mut y = content.y + TOP * s - scroll;
    geom.heading = RectF::new(left + 4.0 * s, y, column, 30.0 * s);
    y += 44.0 * s;
    let row_h = (ROW_H * s).round();
    for (group, note) in groups.iter().zip(notes) {
        if !group.title.is_empty() {
            geom.titles.push((
                group.title.clone(),
                RectF::new(left + 4.0 * s, y, column, 22.0 * s),
            ));
            y += 26.0 * s;
        }
        if !group.rows.is_empty() {
            let height = |row: &Row| match row.control {
                Control::Update { .. } => (UPDATE_H * s).round(),
                _ => row_h,
            };
            let card = RectF::new(left, y, column, group.rows.iter().map(height).sum());
            geom.cards.push(card);
            let mut top = y;
            // Its controls stay under one another, whether or not each row opens a page.
            let lead = if group.rows.iter().any(|row| row.page.is_some()) { LEAD * s } else { 0.0 };
            for row in &group.rows {
                let rect = RectF::new(left, top, column, height(row));
                top += rect.height;
                let wide = control_w(row).min(column * 0.6);
                let tall = match row.control {
                    Control::Toggle(_) => (mako_ui::widgets::switch::TRACK_HEIGHT * s).round(),
                    Control::Update { .. } => (28.0 * s).round(),
                    _ => (26.0 * s).round(),
                };
                let control = RectF::new(
                    (rect.right() - 14.0 * s - lead - wide).round(),
                    (rect.center_y() - tall * 0.5).round(),
                    wide.round(),
                    tall,
                );
                if row.page.is_some() {
                    geom.leads.push(geom.rows.len());
                }
                geom.rows.push((row.key, rect, control));
            }
            y = card.bottom();
        }
        if !group.note.is_empty() {
            for line in note {
                geom.notes.push((line.clone(), RectF::new(left + 4.0 * s, y + 4.0 * s, column, 20.0 * s)));
                y += 16.0 * s;
            }
            y += 8.0 * s;
        }
        // One with no rows is over the list that ends the page, or says nothing.
        y += match group.rows.is_empty() {
            false => 18.0 * s,
            true if group.title.is_empty() && group.note.is_empty() => 0.0,
            true => 6.0 * s,
        };
    }
    geom.height = y + scroll - content.y + 20.0 * s;
    geom
}

impl PrefsGeom {
    pub(super) fn hit(&self, x: f32, y: f32) -> Option<PrefHit> {
        if self.search.contains(x, y) {
            return Some(PrefHit::Search);
        }
        if let Some((pane, _)) = self.panes.iter().find(|(_, r)| r.contains(x, y)) {
            return Some(PrefHit::Pane(*pane));
        }
        if !self.content.contains(x, y) {
            return None;
        }
        if self.up.is_some_and(|up| up.contains(x, y)) {
            return Some(PrefHit::Up);
        }
        let controls = self.rows.iter().enumerate().filter(|(_, (key, _, _))| *key != Key::Info);
        if let Some((_, (key, _, _))) = controls.clone().find(|(_, (_, _, control))| control.contains(x, y)) {
            return Some(PrefHit::Control(*key));
        }
        if let Some(&n) = self.leads.iter().find(|&&n| self.rows[n].1.contains(x, y)) {
            return Some(PrefHit::Page(n));
        }
        // Sonari is brought up to date and started again by their buttons alone, not by the whole
        // row, and a line of the list has more to click than its control.
        controls
            .filter(|(_, (key, _, _))| !matches!(key, Key::UpdateNow | Key::Relaunch | Key::Line(_) | Key::ListOrder | Key::ListShow))
            .find(|(_, (_, row, _))| row.contains(x, y))
            .map(|(_, (key, _, _))| PrefHit::Control(*key))
    }

    /// What is at `(x, y)` of `page`, laid out so. What is in a line of its list waits while lines
    /// are chosen (`choosing`), and what only says something there takes no click: the line does.
    pub(super) fn hit_on(&self, page: &Page, choosing: bool, x: f32, y: f32) -> Option<PrefHit> {
        let on = self.hit(x, y);
        let list = page.list.as_ref();
        let of_line = match on {
            Some(PrefHit::Control(Key::Line(n))) => choosing || list.and_then(|list| list.entries.get(n)).is_none_or(|entry| matches!(entry.control, Some(Control::Info(_)))),
            _ => false,
        };
        if (on.is_some() && !of_line) || !self.content.contains(x, y) {
            return on;
        }
        self.list.as_ref()?.hit(list?, choosing, x, y).map(PrefHit::List)
    }

    /// Everything beside the list of sections moved sideways, as a page comes in.
    pub(super) fn slide(&mut self, by: f32) {
        let rects = [&mut self.heading].into_iter().chain(self.up.as_mut()).chain(self.mark.as_mut()).chain(&mut self.cards);
        let rects = rects.chain(self.titles.iter_mut().map(|(_, r)| r)).chain(self.notes.iter_mut().map(|(_, r)| r));
        for rect in rects {
            rect.x += by;
        }
        for (_, row, control) in &mut self.rows {
            row.x += by;
            control.x += by;
        }
        if let Some(list) = &mut self.list {
            list.slide(by);
        }
    }

    /// Where `at` is and how round it is, for the ring of the keyboard's focus; none for what shows
    /// it in its own way (a field).
    pub(super) fn ring(&self, page: &Page, at: PrefHit, s: f32) -> Option<(RectF, f32)> {
        let pill = |r: RectF| (r, (r.height * 0.5).round());
        Some(match at {
            PrefHit::Search | PrefHit::List(ListHit::Search | ListHit::AddField) => return None,
            PrefHit::Control(Key::Homepage) => return None,
            PrefHit::Pane(pane) => (self.panes.iter().find(|(p, _)| *p == pane)?.1, (7.0 * s).round()),
            PrefHit::Up => pill(self.up?),
            PrefHit::Page(n) => {
                let row = self.rows.get(n)?.1;
                (RectF::new(row.x + 4.0 * s, row.y + 3.0 * s, row.width - 8.0 * s, row.height - 6.0 * s), (8.0 * s).round())
            }
            PrefHit::List(hit) => {
                let r = self.list.as_ref()?.rect_of(page.list.as_ref()?, hit)?;
                match hit {
                    ListHit::Line(_) | ListHit::Check(_) | ListHit::Drop(_) => (RectF::new(r.x + 4.0 * s, r.y + 3.0 * s, r.width - 8.0 * s, r.height - 6.0 * s), (8.0 * s).round()),
                    _ => pill(r),
                }
            }
            PrefHit::Control(key) => {
                let r = self.control(key)?;
                let round = page.groups.iter().flat_map(|g| &g.rows).find(|row| row.key == key).is_some_and(|row| matches!(row.control, Control::Toggle(_) | Control::Slider { .. } | Control::Update { .. }));
                if round { pill(r) } else { (r, (7.0 * s).round()) }
            }
        })
    }

    pub(super) fn control(&self, key: Key) -> Option<RectF> {
        self.rows
            .iter()
            .find(|(k, _, _)| *k == key)
            .map(|(_, _, c)| *c)
    }
}

/// The text of a pop-up's current choice, a button's caption or a value.
pub(super) fn control_text(row: &Row) -> &str {
    match &row.control {
        Control::Choice(choices, index) => choices.get(*index).map_or("", String::as_str),
        Control::Button(caption) | Control::Info(caption) | Control::Update { caption, .. } => caption,
        _ => "",
    }
}

pub(super) struct PrefsView<'a> {
    pub pane: Pane,
    /// The extensions' own icons, by id, and the sites'.
    pub icons: &'a std::collections::HashMap<String, shell_core::IconBitmap>,
    pub site_icons: &'a std::collections::HashMap<String, shell_core::IconBitmap>,
    /// Sonari's own icon, once read, and whether a new version of it waits for the person.
    pub app_icon: Option<&'a shell_core::IconBitmap>,
    pub update_waits: bool,
    pub page: &'a Page,
    pub geom: &'a PrefsGeom,
    pub state: &'a ListState,
    /// What was last done to the list, said over it.
    pub said: Option<&'a str>,
    pub hovered: Option<PrefHit>,
    pub pressed: Option<PrefHit>,
    /// What the keyboard is on, once it was used to get there.
    pub focus: Option<PrefHit>,
    /// How much of a page coming in is still covered.
    pub veil: f32,
    pub field: Option<&'a TextField>,
    pub homepage: &'a str,
    pub search: &'a TextField,
    pub search_focused: bool,
    pub strings: &'a SonariStrings,
    pub glass: GlassProfile,
    /// The switch riding its spring, the list open over a button, and the held slider.
    pub switch: Option<SwitchMotion<Key>>,
    pub list: Option<&'a PopupList<Key>>,
    pub slider: Option<SliderMotion<Key>>,
}

impl Scene {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_prefs(
        &mut self,
        canvas: &mut Canvas<'_>,
        area: RectF,
        view: &PrefsView<'_>,
        palette: &Palette,
        dark: bool,
        s: f32,
    ) {
        let t = view.strings;
        let mut canvas = canvas.with_clip(mako_ui::canvas::ClipRect::from_rect_f(area));
        // The list of sections, on a sidebar's grey.
        let nav = view.geom.nav;
        canvas.fill_rect(nav, if dark { 0xFF_202023 } else { 0xFF_F0F0F3 });
        let line = s.round().max(1.0);
        canvas.fill_rect(
            RectF::new(nav.right() - line, nav.y, line, nav.height),
            palette.separator,
        );
        let searching = !view.search.is_empty();
        draw_search_field(
            &mut canvas,
            &mut self.text,
            &mut self.icons,
            view.geom.search,
            view.search,
            t.settings_search,
            SearchFieldLook {
                focused: view.search_focused,
                ..SearchFieldLook::default()
            },
            palette,
            s,
        );
        let size = (Typography::BODY * s).round();
        for &(pane, rect) in &view.geom.panes {
            let on = pane == view.pane && !searching;
            let over = view.hovered == Some(PrefHit::Pane(pane));
            if on {
                canvas.fill_rounded_rect(rect, (7.0 * s).round(), palette.blue);
            } else if over {
                canvas.fill_rounded_rect(rect, (7.0 * s).round(), with_alpha(palette.primary, 0.07));
            }
            let ink = if on { 0xFF_FFFFFF } else { palette.primary };
            let mask = self.glyphs.mask(pane.glyph(), (15.0 * s).round() as u32);
            canvas.blit_centered_mask(
                mask,
                rect.x + 18.0 * s,
                rect.center_y(),
                if on { ink } else { with_alpha(palette.blue, 0.9) },
            );
            self.text.draw_text_in_rect(
                &mut canvas,
                pane.label(t),
                RectF::new(rect.x + 36.0 * s, rect.y, rect.width - 40.0 * s, rect.height),
                FontFace::Regular,
                size,
                ink,
            );
            if pane == Pane::Updates && view.update_waits {
                self.draw_badge(&mut canvas, rect, dark, s);
            }
        }
        let mut content = canvas.with_clip(mako_ui::canvas::ClipRect::from_rect_f(view.geom.content));
        let held = |hit: PrefHit| view.pressed == Some(hit) && view.hovered == Some(hit);
        if let Some(up) = view.geom.up {
            let over = view.hovered == Some(PrefHit::Up);
            let (fill, ink) = super::prefs_list::button_ink(palette, false, false, over, held(PrefHit::Up));
            content.fill_circle(up.center_x(), up.center_y(), up.width * 0.5, fill);
            let mask = self.glyphs.mask(cup::CHEVRON_LEFT, (13.0 * s).round() as u32);
            content.blit_centered_mask(mask, up.center_x() - s, up.center_y(), ink);
        }
        match (&view.page.mark, view.geom.mark) {
            (Some(Mark::Site(site)), Some(rect)) => self.draw_site_mark(&mut content, site, rect, view.site_icons),
            (Some(Mark::Extension(id, on)), Some(rect)) => self.draw_extension_mark(&mut content, id, *on, rect, view.icons, palette, s),
            _ => {}
        }
        self.text.draw_text_in_rect(
            &mut content,
            &view.page.title,
            view.geom.heading,
            FontFace::Semibold,
            (20.0 * s).round(),
            palette.primary,
        );
        if searching && view.page.groups.is_empty() {
            let r = RectF::new(
                view.geom.heading.x,
                view.geom.heading.bottom() + 16.0 * s,
                view.geom.heading.width,
                22.0 * s,
            );
            self.text.draw_text_in_rect(&mut content, t.settings_no_results, r, FontFace::Regular, size, palette.secondary);
        }
        for (title, rect) in &view.geom.titles {
            self.text.draw_text_in_rect(&mut content, title, *rect, FontFace::Semibold, size, palette.primary);
        }
        for card in &view.geom.cards {
            draw_card(&mut content, *card, palette, s);
        }
        let rows = view.page.groups.iter().flat_map(|g| g.rows.iter());
        let mut last_bottom = f32::MIN;
        for (n, (row, &(key, rect, control))) in rows.zip(&view.geom.rows).enumerate() {
            let joined = (rect.y - last_bottom).abs() < 0.5;
            last_bottom = rect.bottom();
            if !content.is_visible(rect) {
                continue;
            }
            if joined {
                let inset = 14.0 * s;
                content.fill_rect(
                    RectF::new(rect.x + inset, rect.y, rect.width - inset - 14.0 * s, line),
                    palette.separator,
                );
            }
            if matches!(row.control, Control::Update { .. }) {
                let over = view.hovered == Some(PrefHit::Control(key));
                self.draw_update(&mut content, row, rect, control, view.app_icon, over, palette, s);
                continue;
            }
            let mut label_right = control.x - 10.0 * s;
            if let Some((_, said)) = &row.page {
                let over = view.hovered == Some(PrefHit::Page(n));
                if over {
                    let inset = RectF::new(rect.x + 4.0 * s, rect.y + 3.0 * s, rect.width - 8.0 * s, rect.height - 6.0 * s);
                    content.fill_rounded_rect(inset, (8.0 * s).round(), with_alpha(palette.primary, if held(PrefHit::Page(n)) { 0.09 } else { 0.05 }));
                }
                let mask = self.glyphs.mask(cup::CHEVRON_RIGHT, (11.0 * s).round() as u32);
                content.blit_centered_mask(mask, rect.right() - 18.0 * s, rect.center_y(), with_alpha(palette.primary, if over { 0.55 } else { 0.3 }));
                // What it says of the page gives way to the name of the row.
                let named = self.text.measure_width(&row.label, FontFace::Regular, size) + 14.0 * s;
                let room = (label_right - rect.x - 14.0 * s - named).max(0.0);
                let wide = (self.text.measure_width(said, FontFace::Regular, size) + 2.0).min(room);
                let words = RectF::new(label_right - wide, rect.y, wide, rect.height);
                self.text.draw_text_in_rect(&mut content, said, words, FontFace::Regular, size, palette.secondary);
                label_right = words.x - 6.0 * s;
            }
            let label = RectF::new(
                rect.x + 14.0 * s,
                rect.y,
                (label_right - rect.x - 14.0 * s).max(4.0),
                rect.height,
            );
            self.text.draw_text_in_rect(
                &mut content,
                &row.label,
                label,
                FontFace::Regular,
                size,
                palette.primary,
            );
            let over = view.hovered == Some(PrefHit::Control(key));
            match &row.control {
                Control::Toggle(on) => {
                    let motion = view.switch.filter(|m| m.control == key);
                    draw_switch(
                        &mut content,
                        control,
                        SwitchLook {
                            position: motion.map_or(if *on { 1.0 } else { 0.0 }, |m| m.position),
                            morph: motion.map_or(0.0, |m| m.morph),
                            stretch: motion.map_or(0.0, |m| m.stretch),
                            hovered: over,
                            ..SwitchLook::default()
                        },
                        view.glass,
                        palette,
                        s,
                    )
                }
                Control::Slider { index, count, label } => {
                    let rail = super::controls::rail(control, s);
                    self.text.draw_text_in_rect(
                        &mut content,
                        label,
                        RectF::new(control.x, control.y, rail.x - control.x - 8.0 * s, control.height),
                        FontFace::Regular,
                        size,
                        palette.secondary,
                    );
                    let motion = view.slider.filter(|m| m.id == key);
                    draw_slider_track_and_knob(
                        &mut content,
                        rail,
                        SliderLook {
                            fraction: *index as f32 / (count.saturating_sub(1).max(1)) as f32,
                            morph: motion.map_or(0.0, |m| m.morph),
                            stretch: motion.map_or(0.0, |m| m.stretch),
                            ..SliderLook::default()
                        },
                        view.glass,
                        palette,
                        s,
                    );
                }
                Control::Choice(..) => draw_button(
                    &mut content,
                    &mut self.text,
                    control,
                    control_text(row),
                    PopupButtonLook {
                        hovered: over,
                        covered: view.list.filter(|l| l.id == key).map_or(0.0, PopupList::shown),
                        ..PopupButtonLook::default()
                    },
                    palette,
                    s,
                ),
                Control::Button(caption) => {
                    content.fill_rounded_rect(
                        control,
                        (7.0 * s).round(),
                        with_alpha(palette.primary, if held(PrefHit::Control(key)) { 0.18 } else if over { 0.13 } else { 0.08 }),
                    );
                    self.text.draw_text_centered(&mut content, caption, control, FontFace::Regular, size, palette.primary);
                }
                Control::Info(value) => {
                    self.text.draw_text_right(&mut content, value, control, FontFace::Regular, size, palette.secondary);
                }
                Control::Update { .. } => {}
                Control::Text => {
                    let shown = TextField::new(view.homepage, 2048);
                    draw_text_input(
                        &mut content,
                        &mut self.text,
                        control,
                        view.field.unwrap_or(&shown),
                        "",
                        TextInputLook {
                            focused: view.field.is_some(),
                            ..TextInputLook::default()
                        },
                        palette,
                        s,
                    );
                }
            }
        }
        for (note, rect) in &view.geom.notes {
            self.text.draw_text_in_rect(
                &mut content,
                note,
                *rect,
                FontFace::Regular,
                (Typography::FOOTNOTE * s).round(),
                palette.secondary,
            );
        }
        if let (Some(list), Some(geom)) = (&view.page.list, &view.geom.list) {
            let of_list = |hit: Option<PrefHit>| match hit {
                Some(PrefHit::List(hit)) => Some(hit),
                Some(PrefHit::Control(Key::Line(n))) => Some(ListHit::Line(n)),
                _ => None,
            };
            let shown = ListView {
                list,
                geom,
                state: view.state,
                hovered: of_list(view.hovered),
                // One of its controls is held, and not the line it is in.
                pressed: view.pressed.filter(|hit| matches!(hit, PrefHit::List(_))).and_then(|hit| of_list(Some(hit))),
                sites: view.site_icons,
                extensions: view.icons,
                strings: t,
                said: view.said,
            };
            self.draw_list(&mut content, &shown, palette, s);
            for &(key, rect, control) in &geom.controls {
                if content.is_visible(rect) {
                    self.draw_list_control(&mut content, view, list, key, control, palette, s);
                }
            }
        }
        if let Some((rect, radius)) = view.focus.and_then(|at| view.geom.ring(view.page, at, s)) {
            let of_nav = matches!(view.focus, Some(PrefHit::Pane(_)));
            let on = if of_nav { nav } else { view.geom.content };
            canvas.with_clip(mako_ui::canvas::ClipRect::from_rect_f(on)).focus_ring(rect, radius, with_alpha(palette.blue, 0.7), s);
        }
        let most = (view.geom.height - view.geom.content.height).max(0.0);
        let scrolled = view.geom.content.y + TOP * s - view.geom.heading.y;
        draw_overlay_scrollbar(&mut canvas.with_clip(mako_ui::canvas::ClipRect::from_rect_f(view.geom.content)), view.geom.content, scrolled, most, 1.0, false, palette, s);
        if view.veil > 0.004 {
            canvas.fill_rect(view.geom.content, with_alpha(palette.background | 0xFF00_0000, view.veil.min(1.0)));
        }
        // The open list over everything else of the page.
        if let Some(list) = view.list {
            let mut scratch = Vec::new();
            mako_ui::widgets::popup::draw_list_with_scratch(
                &mut canvas,
                &mut self.text,
                list,
                view.glass,
                palette,
                &mut scratch,
            );
        }
    }
}

impl Scene {
    /// A control of the list that ends the page: of a line, or the list's own order and filter.
    #[allow(clippy::too_many_arguments)]
    fn draw_list_control(&mut self, canvas: &mut Canvas<'_>, view: &PrefsView<'_>, list: &super::prefs_list::List, key: Key, control: RectF, palette: &Palette, s: f32) {
        let Some(row) = list.row(key, view.strings) else {
            return;
        };
        let hit = PrefHit::Control(key);
        let over = view.hovered == Some(hit);
        let size = (Typography::BODY * s).round();
        // While lines are chosen, what is in them waits.
        let waits = view.state.choosing && matches!(key, Key::Line(_));
        match &row.control {
            Control::Toggle(on) => {
                let motion = view.switch.filter(|m| m.control == key);
                let look = SwitchLook {
                    position: motion.map_or(if *on { 1.0 } else { 0.0 }, |m| m.position),
                    morph: motion.map_or(0.0, |m| m.morph),
                    stretch: motion.map_or(0.0, |m| m.stretch),
                    hovered: over,
                    dimmed: waits,
                    ..SwitchLook::default()
                };
                draw_switch(canvas, control, look, view.glass, palette, s);
            }
            Control::Choice(..) => {
                let covered = view.list.filter(|l| l.id == key).map_or(0.0, PopupList::shown);
                let look = PopupButtonLook { hovered: over, covered, dimmed: waits, ..PopupButtonLook::default() };
                draw_button(canvas, &mut self.text, control, control_text(&row), look, palette, s);
            }
            Control::Button(caption) => {
                let held = over && view.pressed == Some(hit);
                let faded = if waits { 0.4 } else { 1.0 };
                canvas.fill_rounded_rect(control, (7.0 * s).round(), with_alpha(palette.primary, if held { 0.18 } else if over { 0.13 } else { 0.08 } * faded));
                self.text.draw_text_centered(canvas, caption, control, FontFace::Regular, size, with_alpha(palette.primary, faded));
            }
            Control::Info(value) => self.text.draw_text_right(canvas, value, control, FontFace::Regular, size, palette.secondary),
            _ => {}
        }
    }

    /// One thing waits in the section of `row`: the red mark at its end, as on a Mac.
    fn draw_badge(&mut self, canvas: &mut Canvas<'_>, row: RectF, dark: bool, s: f32) {
        let side = (18.0 * s).round();
        let mark = RectF::new((row.right() - 8.0 * s - side).round(), (row.center_y() - side * 0.5).round(), side, side);
        canvas.fill_rounded_rect(mark, side * 0.5, if dark { 0xFF_FF453A } else { 0xFF_FF3B30 });
        self.text.draw_text_centered(canvas, "1", mark, FontFace::Semibold, (Typography::FOOTNOTE * s).round(), 0xFF_FFFFFF);
    }

    /// The row of Sonari itself: its icon, how it stands with newer versions, how much of one came
    /// and the button for what comes next.
    #[allow(clippy::too_many_arguments)]
    fn draw_update(
        &mut self,
        canvas: &mut Canvas<'_>,
        row: &Row,
        rect: RectF,
        button: RectF,
        icon: Option<&shell_core::IconBitmap>,
        over: bool,
        palette: &Palette,
        s: f32,
    ) {
        let Control::Update { detail, progress, caption, main } = &row.control else {
            return;
        };
        let side = (UPDATE_ICON * s).round();
        let icon_rect = RectF::new((rect.x + 14.0 * s).round(), (rect.center_y() - side * 0.5).round(), side, side);
        if let Some(icon) = icon {
            canvas.blit_bitmap(icon, icon_rect, 1.0);
        }
        let x = icon_rect.right() + 14.0 * s;
        let end = if caption.is_empty() { rect.right() - 14.0 * s } else { button.x - 14.0 * s };
        let wide = (end - x).max(4.0);
        let body = (Typography::BODY * s).round();
        let small = (Typography::FOOTNOTE * s).round();
        let line_h = (18.0 * s).round();
        let bar_h = (4.0 * s).round().max(2.0);
        // The lines there are, one under the other, in the middle of the row.
        let gap = (if progress.is_some() { 6.0 } else { 2.0 } * s).round();
        let mut tall = line_h;
        if progress.is_some() {
            tall += gap + bar_h;
        }
        if !detail.is_empty() {
            tall += gap + line_h;
        }
        let mut y = (rect.center_y() - tall * 0.5).round();
        self.text.draw_text_in_rect(canvas, &row.label, RectF::new(x, y, wide, line_h), FontFace::Semibold, body, palette.primary);
        y += line_h + gap;
        if let Some(progress) = progress {
            let rail = RectF::new(x, y, wide, bar_h);
            canvas.fill_rounded_rect(rail, bar_h * 0.5, palette.track);
            let done = (wide * progress).round();
            if done >= 1.0 {
                canvas.fill_rounded_rect(RectF::new(x, y, done.max(bar_h), bar_h), bar_h * 0.5, palette.blue);
            }
            y += bar_h + gap;
        }
        if !detail.is_empty() {
            self.text.draw_text_in_rect(canvas, detail, RectF::new(x, y, wide, line_h), FontFace::Regular, small, palette.secondary);
        }
        if caption.is_empty() {
            return;
        }
        if *main {
            let fill = if over { super::scene::mix(palette.blue, 0xFF_FFFFFF, 0.14) } else { palette.blue };
            canvas.fill_rounded_rect(button, (button.height * 0.5).round(), fill);
            self.text.draw_text_centered(canvas, caption, button, FontFace::Semibold, body, 0xFF_FFFFFF);
        } else {
            canvas.fill_rounded_rect(button, (7.0 * s).round(), with_alpha(palette.primary, if over { 0.13 } else { 0.08 }));
            self.text.draw_text_centered(canvas, caption, button, FontFace::Regular, body, palette.primary);
        }
    }

}

#[cfg(test)]
mod tests {
    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows sonari_prefs_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNGs to look at"]
    fn sonari_prefs_snapshot() {
        use crate::finder_fonts::Win32FontSource;
        use mako_ui::widgets::popup::{PopupItem, PopupList};
        use mako_ui::widgets::text_field::TextField;
        use shell_ports::FontSourcePort;
        let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let t = shell_core::i18n::sonari_strings_in(shell_core::Language::PtBr);
        let set = SonariSettings::default();
        let about = About::default();
        let shown = [
            ("sites", Pane::Websites, true, true),
            ("general", Pane::General, false, false),
            ("downloads", Pane::Downloads, false, false),
            ("downloads-dark", Pane::Downloads, true, false),
        ];
        for (name, pane, dark, open) in shown {
            let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
            let groups = groups(pane, &set, t, &about);
            let area = RectF::new(0.0, 0.0, 1000.0, 640.0);
            let scroll = if pane == Pane::Websites { 460.0 } else { 0.0 };
            let geom = geometry(area, 1.0, &groups, scroll, |row| match row.control {
                Control::Toggle(_) => 50.0,
                Control::Slider { .. } => 240.0,
                _ => 130.0,
            });
            let list = (open && scroll == 0.0).then(|| {
                let rect = geom.control(Key::Camera).unwrap_or(geom.control(geom.rows[1].0).unwrap());
                let items = ["Perguntar", "Recusar", "Permitir"].map(PopupItem::label);
                let mut list = PopupList::open(Key::Camera, rect, items, Some(0), 70.0, area, 1.0, std::time::Instant::now());
                list.step(std::time::Instant::now() + std::time::Duration::from_secs(1));
                list
            });
            let search = TextField::new("", 10);
            let palette = Palette::from_appearance(&shell_core::Appearance::default(), dark);
            let icons = std::collections::HashMap::new();
            let (page, state) = (Page { title: pane.label(t).to_string(), groups, ..Page::default() }, ListState::default());
            let view = PrefsView { list: list.as_ref(), ..at_rest(pane, &page, &geom, &state, &search, &icons, t) };
            let (w, h) = (1000usize, 640usize);
            let mut px = vec![palette.background | 0xFF00_0000; w * h];
            {
                let mut canvas = Canvas::new(&mut px, w, h);
                scene.draw_prefs(&mut canvas, area, &view, &palette, dark, 1.0);
            }
            let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            std::fs::write(dir.join(format!("sonari-prefs-{name}.png")), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
        }
    }

    use super::super::prefs_page_tests::at_rest;
    use super::*;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;

    const NEXT: shell_core::sonari::update::Version = shell_core::sonari::update::Version { major: 0, minor: 2, patch: 0 };

    fn stages() -> [(&'static str, Stage); 9] {
        [
            ("unknown", Stage::Unknown),
            ("looking", Stage::Looking),
            ("newest", Stage::Newest),
            ("found", Stage::Found { version: NEXT, size: 9_983_488 }),
            ("coming", Stage::Coming { version: NEXT, got: 4_200_000, size: 9_983_488 }),
            ("ready", Stage::Ready { version: NEXT }),
            ("offline", Stage::Failed(Trouble::Offline)),
            ("untrusted", Stage::Failed(Trouble::Untrusted)),
            ("folder", Stage::Failed(Trouble::Folder)),
        ]
    }

    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows sonari_updates_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNGs to look at"]
    fn sonari_updates_snapshot() {
        use crate::finder_fonts::Win32FontSource;
        use shell_ports::FontSourcePort;
        let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        // SAFETY: Starts COM on this test's own thread, for WIC.
        let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED) };
        let icon = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../sonari-bin/assets/mako-sonari.ico")).unwrap();
        for (look, dark, s, lang) in [("dark", true, 1.0f32, Language::PtBr), ("light", false, 1.0, Language::EnUs), ("dark-2x", true, 2.0, Language::PtBr)] {
            let t = sonari_strings_in(lang);
            // The last picture in the file is the largest.
            let largest = icon.windows(4).rposition(|w| w == b"\x89PNG").unwrap();
            let icon = super::super::image::decode_bytes(&icon[largest..], (UPDATE_ICON * s) as u32);
            for (name, stage) in stages() {
                if s > 1.0 && name != "coming" {
                    continue;
                }
                let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
                let about = About { sonari: "0.1.0".into(), update: stage, update_checked: "14:02".into(), ..About::default() };
                let groups = groups(Pane::Updates, &SonariSettings::default(), t, &about);
                let (w, h) = ((900.0 * s) as usize, (590.0 * s) as usize);
                let area = RectF::new(0.0, 0.0, w as f32, h as f32);
                let geom = geometry(area, s, &groups, 0.0, |row| match &row.control {
                    Control::Toggle(_) => 50.0 * s,
                    control => {
                        let main = matches!(control, Control::Update { main: true, .. });
                        let face = if main { FontFace::Semibold } else { FontFace::Regular };
                        scene.text.measure_width(control_text(row), face, (Typography::BODY * s).round()) + 32.0 * s
                    }
                });
                let search = TextField::new("", 10);
                let palette = Palette::from_appearance(&shell_core::Appearance::default(), dark);
                let icons = std::collections::HashMap::new();
                let pane = if name == "found" { Pane::About } else { Pane::Updates };
                let (page, state) = (Page { title: pane.label(t).to_string(), groups, ..Page::default() }, ListState::default());
                let view = PrefsView {
                    app_icon: icon.as_ref(),
                    update_waits: stage.is_waiting(),
                    hovered: (name == "ready").then_some(PrefHit::Control(Key::UpdateNow)),
                    ..at_rest(pane, &page, &geom, &state, &search, &icons, t)
                };
                let mut px = vec![palette.background | 0xFF00_0000; w * h];
                scene.draw_prefs(&mut Canvas::new(&mut px, w, h), area, &view, &palette, dark, s);
                let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
                std::fs::write(dir.join(format!("sonari-updates-{name}-{look}.png")), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
            }
        }
    }

    #[test]
    fn the_updates_say_how_they_stand_and_their_button_does_what_comes_next() {
        for lang in Language::ALL {
            let t = sonari_strings_in(lang);
            let mut said = std::collections::HashSet::new();
            for (name, stage) in stages() {
                let about = About { sonari: "0.1.0".into(), update: stage, ..About::default() };
                let groups = groups(Pane::Updates, &SonariSettings::default(), t, &about);
                let row = &groups[0].rows[0];
                let Control::Update { detail, progress, caption, main } = &row.control else {
                    panic!("{name}: {row:?}");
                };
                assert!(said.insert(format!("{} {detail}", row.label)), "{name} reads as another");
                assert_eq!(progress.is_some(), matches!(stage, Stage::Coming { .. }), "{name}");
                assert_eq!(*main, stage.is_waiting(), "{name}: the button shines when it is waited for");
                // While it looks there is nothing to press.
                assert_eq!((row.key, caption.is_empty()), if stage == Stage::Looking { (Key::Info, true) } else { (Key::UpdateNow, false) }, "{name}");
                assert!(!format!("{}{detail}{caption}", row.label).contains(['{', '}']), "{name}");
                let area = RectF::new(0.0, 0.0, 1000.0, 700.0);
                let geom = geometry(area, 1.0, &groups, 0.0, |_| 120.0);
                let (_, whole, button) = geom.rows[0];
                assert_eq!(geom.hit(whole.x + 90.0, whole.center_y()), None, "{name}: only the button is pressed");
                let hit = geom.hit(button.center_x(), button.center_y());
                assert_eq!(hit, (stage != Stage::Looking).then_some(PrefHit::Control(Key::UpdateNow)), "{name}");
            }
        }
    }

    #[test]
    fn every_section_is_seen_in_a_low_window() {
        let t = sonari_strings_in(Language::PtBr);
        let groups = groups(Pane::Updates, &SonariSettings::default(), t, &About::default());
        for (height, s) in [(900.0f32, 1.0f32), (470.0, 1.0), (590.0, 1.25)] {
            let area = RectF::new(0.0, 52.0 * s, 1000.0 * s, height);
            let geom = geometry(area, s, &groups, 0.0, |_| 120.0);
            let last = geom.panes.last().unwrap();
            assert_eq!(last.0, Pane::About);
            assert!(last.1.bottom() <= area.bottom(), "{height} at {s}: {last:?}");
            assert!(geom.panes.windows(2).all(|p| p[0].1.bottom() <= p[1].1.y), "one under the other");
        }
    }

    #[test]
    fn every_section_has_rows_and_every_choice_and_switch_lands_in_the_settings() {
        let t = sonari_strings_in(Language::EnUs);
        let about = About::default();
        let mut set = SonariSettings::default();
        let mut rows = 0;
        for pane in Pane::ALL {
            let groups = groups(pane, &set, t, &about);
            assert!(groups.iter().any(|g| !g.rows.is_empty()), "{pane:?}");
            for row in groups.iter().flat_map(|g| &g.rows) {
                rows += 1;
                match &row.control {
                    Control::Toggle(on) => {
                        set_toggle(&mut set, row.key, !on);
                        let again = super::groups(pane, &set, t, &about);
                        let now = again.iter().flat_map(|g| &g.rows).find(|r| r.key == row.key).unwrap();
                        assert_eq!(now.control, Control::Toggle(!on), "{:?}", row.key);
                    }
                    Control::Choice(choices, _) => {
                        let last = choices.len() - 1;
                        set_choice(&mut set, row.key, last);
                        let again = super::groups(pane, &set, t, &about);
                        let now = again.iter().flat_map(|g| &g.rows).find(|r| r.key == row.key).unwrap();
                        assert_eq!(now.control, Control::Choice(choices.clone(), last), "{:?}", row.key);
                    }
                    _ => {}
                }
            }
            assert_eq!(Pane::from_slug(pane.slug()), Some(pane));
        }
        // Every row does what it says: none is there only to look like Chrome's.
        assert!(rows >= 70, "Chrome's settings and Safari's that Sonari has: {rows} rows");
        assert_eq!(set.tab_layout, TabLayout::Drops);
        assert_eq!(set.user_agent, UserAgent::SafariIphone);
        assert_eq!(Pane::from_slug("clearBrowserData"), Some(Pane::Privacy));
    }

    #[test]
    fn what_waits_for_a_new_start_has_a_button_for_it() {
        let t = sonari_strings_in(Language::PtBr);
        let started = SonariSettings::default();
        assert_eq!(Waiting::between(&started, &started), Waiting::default());
        type Change = fn(&mut SonariSettings);
        let changes: [(Pane, Key, Change); 3] = [
            (Pane::System, Key::HardwareAcceleration, |set| set.hardware_acceleration = false),
            (Pane::Languages, Key::PageLanguage, |set| set.page_language = "fr".into()),
            (Pane::Websites, Key::AutoPlay, |set| set.auto_play = AutoPlay::NeverAutoPlay),
        ];
        for (pane, key, change) in changes {
            let mut set = started.clone();
            change(&mut set);
            let about = About { waiting: Waiting::between(&started, &set), ..About::default() };
            let shown = |about: &About, pane| groups(pane, &set, t, about).into_iter().flat_map(|g| g.rows).map(|row| row.key).collect::<Vec<_>>();
            let keys = shown(&about, pane);
            let at = keys.iter().position(|&k| k == key).unwrap();
            assert_eq!(keys[at + 1], Key::Relaunch, "right under what was changed");
            assert!(!shown(&About::default(), pane).contains(&Key::Relaunch), "put back, it is gone");
            let elsewhere = Pane::ALL.into_iter().filter(|&other| other != pane);
            assert!(elsewhere.into_iter().all(|other| !shown(&about, other).contains(&Key::Relaunch)));
        }
        // Found by the words of the setting, and there only.
        let about = About { waiting: Waiting { graphics: true, ..Waiting::default() }, ..About::default() };
        let found = |words| search(words, &started, t, &about).into_iter().flat_map(|g| g.rows).any(|row| row.key == Key::Relaunch);
        assert!(found("aceleração") && !found("proxy"));
    }

    #[test]
    fn the_tabs_come_back_from_either_of_two_places() {
        let mut set = SonariSettings::default();
        set_toggle(&mut set, Key::TabsComeBack, true);
        assert_eq!(set.opens_with, OpensWith::LastSession);
        set_toggle(&mut set, Key::TabsComeBack, false);
        assert_eq!(set.opens_with, OpensWith::NewWindow);
    }

    #[test]
    fn search_finds_rows_in_every_section_by_their_words() {
        let t = sonari_strings_in(Language::PtBr);
        let set = SonariSettings::default();
        let about = About::default();
        let found = search("cookies", &set, t, &about);
        assert!(!found.is_empty());
        assert!(found.iter().all(|g| !g.title.is_empty()), "named after their section");
        assert!(search("", &set, t, &about).is_empty());
        assert!(search("zzzz qqqq", &set, t, &about).is_empty());
        assert_eq!(search("câmera", &set, t, &about).len(), 1);
        // However the updates stand, they are found by their name.
        for (name, update) in stages() {
            let about = About { update, ..About::default() };
            let found = search("atualizações", &set, t, &about);
            assert!(matches!(found[0].rows[0].control, Control::Update { .. }), "{name}");
        }
    }

    #[test]
    fn the_section_list_and_rows_are_hit_where_they_are_drawn() {
        let t = sonari_strings_in(Language::EnUs);
        let set = SonariSettings::default();
        let groups = groups(Pane::Tabs, &set, t, &About::default());
        let area = RectF::new(0.0, 52.0, 1200.0, 900.0);
        let g = geometry(area, 1.0, &groups, 0.0, |_| 120.0);
        assert_eq!(g.panes.len(), Pane::ALL.len());
        let (pane, rect) = g.panes[5];
        assert_eq!(g.hit(rect.center_x(), rect.center_y()), Some(PrefHit::Pane(pane)));
        assert_eq!(g.hit(g.search.center_x(), g.search.center_y()), Some(PrefHit::Search));
        let (key, _, control) = g.rows[0];
        assert_eq!(g.hit(control.center_x(), control.center_y()), Some(PrefHit::Control(key)));
        assert!(g.rows.iter().all(|(_, r, _)| r.x >= g.nav.right()), "rows stay right of the list");
    }
}
