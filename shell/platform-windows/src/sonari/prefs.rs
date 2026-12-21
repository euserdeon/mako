//! Sonari's settings (`mako://settings`, also `chrome://settings`): every section of Chrome's
//! settings with Safari's and Sonari's own, a list of sections on the left, a search over all
//! of them, and each section's options in grouped cards. An option is a switch, a pop-up menu,
//! a text field, a button or a value; what the engine cannot do yet is shown dimmed and says so.

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::RectF;
use mako_ui::text::FontFace;
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use mako_ui::widgets::card::draw_card;
use mako_ui::widgets::popup::{PopupButtonLook, PopupList, draw_button};
use mako_ui::widgets::slider::{SliderLook, SliderMotion, draw_slider_track_and_knob};
use mako_ui::widgets::switch::{SwitchLook, SwitchMotion, draw_switch};
use mako_ui::widgets::text_field::{
    SearchFieldLook, TextField, TextInputLook, draw_search_field, draw_text_input,
};
use shell_core::sonari::settings::{
    AutoPlay, DownloadsKept, HistoryKept, MemorySaver, NewPage, OpensWith, PAGE_LANGUAGES,
    PagesInTabs, Permission, PopUps, SearchEngine, SonariSettings, StartBackground, TabLayout, ThemeChoice,
    ThirdPartyCookies, TrackingLevel, UserAgent, ZOOM_STEPS,
};
use shell_core::{GlassProfile, SonariStrings};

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
    About,
}

impl Pane {
    pub(super) const ALL: [Self; 16] = [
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
            "help" | "about" => Self::About,
            _ => return None,
        })
    }
}

/// One setting, as the rows and menus name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Key {
    OpensWith,
    NewWindows,
    NewTabs,
    Homepage,
    SetHomepage,
    ShowHome,
    HistoryKept,
    DefaultBrowser,
    Theme,
    ColorInTabBar,
    FavoritesBar,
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
    PreloadTopHit,
    ShowStartPage,
    SavePasswords,
    AutofillForms,
    ClearData,
    Tracking,
    ThirdPartyCookies,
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
    AutoDownloads,
    FileEditing,
    Clipboard,
    LocalFonts,
    Midi,
    WindowManagement,
    Sound,
    Images,
    PopUps,
    /// A configured site's own settings: forget them.
    ForgetSite(usize),
    /// Bring over the bookmarks and history of the other browser found `n`th.
    Import(usize),
    /// Bring over the links of a bookmarks HTML file.
    ImportFile,
    /// The installed extension `n`th: on or off, its page, remove it.
    ExtEnabled(usize),
    ExtOpen(usize),
    ExtRemove(usize),
    /// Open the Chrome Web Store, or add from a package or a folder.
    ExtStore,
    ExtPackage,
    ExtFolder,
    /// Add the extension another browser has, `n`th in the list.
    ExtFrom(usize),
    MemorySaver,
    ChangeFolder,
    DownloadsAsk,
    DownloadsShowDone,
    DownloadsKept,
    OpenSafe,
    PageLanguage,
    HardwareAcceleration,
    Proxy,
    Develop,
    UserAgent,
    Reset,
    /// Shown, not changed.
    Info,
    StartBackground,
    StartPicture,
    EngineAdd,
    EngineRemove(usize),
    StartSoft,
    StartMonitor,
    ReduceMotion,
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
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    pub key: Key,
    pub label: String,
    pub control: Control,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Group {
    pub title: String,
    pub rows: Vec<Row>,
    /// A line under the card.
    pub note: String,
    /// An extension whose own icon heads the card, and whether it is on.
    pub icon: Option<(String, bool)>,
}

fn toggle(key: Key, label: &str, on: bool) -> Row {
    Row {
        key,
        label: label.to_string(),
        control: Control::Toggle(on),
    }
}

fn choice(key: Key, label: &str, choices: &[&str], index: usize) -> Row {
    Row {
        key,
        label: label.to_string(),
        control: Control::Choice(choices.iter().map(|c| c.to_string()).collect(), index),
    }
}

fn slider(key: Key, label: &str, index: usize, count: usize, value: String) -> Row {
    Row {
        key,
        label: label.to_string(),
        control: Control::Slider { index, count, label: value },
    }
}

fn button(key: Key, label: &str, caption: &str) -> Row {
    Row {
        key,
        label: label.to_string(),
        control: Control::Button(caption.to_string()),
    }
}

fn info(label: &str, value: &str) -> Row {
    Row {
        key: Key::Info,
        label: label.to_string(),
        control: Control::Info(value.to_string()),
    }
}

fn group(title: &str, rows: Vec<Row>) -> Group {
    Group {
        title: title.to_string(),
        rows,
        note: String::new(),
        icon: None,
    }
}

fn index_of<T: PartialEq + Copy>(all: &[T], value: T) -> usize {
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
const LAYOUTS: [TabLayout; 2] = [TabLayout::Separate, TabLayout::Compact];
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

fn extension_groups(t: &SonariStrings, about: &About) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    if about.extensions.is_empty() {
        groups.push(group(t.ext_installed, vec![info(t.ext_none, "")]));
    }
    for (n, ext) in about.extensions.iter().enumerate() {
        let mut rows = vec![toggle(Key::ExtEnabled(n), t.ext_enabled, ext.enabled)];
        if ext.page {
            rows.push(button(Key::ExtOpen(n), t.ext_page, t.ext_open));
        }
        rows.push(button(Key::ExtRemove(n), t.ext_remove_row, t.ext_remove));
        let mut card = group(&ext.title, rows);
        card.note = ext.description.clone();
        card.icon = Some((ext.id.clone(), ext.enabled));
        groups.push(card);
    }
    let mut add = group(
        t.ext_add_group,
        vec![
            button(Key::ExtStore, t.ext_store, t.ext_store_open),
            button(Key::ExtPackage, t.ext_package, t.ext_choose),
            button(Key::ExtFolder, t.ext_folder, t.ext_choose),
        ],
    );
    add.note = if about.extension_status.is_empty() {
        t.ext_store_note.to_string()
    } else {
        about.extension_status.clone()
    };
    groups.push(add);
    if !about.elsewhere.is_empty() {
        let rows = about
            .elsewhere
            .iter()
            .enumerate()
            .map(|(n, name)| button(Key::ExtFrom(n), name, t.ext_add))
            .collect();
        groups.push(group(t.ext_from_browsers, rows));
    }
    groups
}

fn zoom_label(zoom: f64) -> String {
    format!("{}%", (zoom * 100.0).round() as i32)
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
    /// The extensions the engine has, and those the other browsers have (name and browser).
    pub extensions: Vec<ExtensionRow>,
    pub elsewhere: Vec<String>,
    /// How the last extension added went.
    pub extension_status: String,
}

/// What `pane` shows, from the settings as they are.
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
                rows.push(button(Key::ImportFile, t.import_file, t.import_choose));
                let mut import = group(t.import_title, rows);
                import.note = if about.import_status.is_empty() {
                    t.import_note.to_string()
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
                    toggle(Key::StartMonitor, t.start_monitor_row, set.start_monitor),
                ],
            ),
        ],
        Pane::Tabs => vec![group(
            "",
            vec![
                choice(Key::TabLayout, t.tab_layout, &[t.layout_separate, t.layout_compact], index_of(&LAYOUTS, set.tab_layout)),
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
            let mut own: Vec<Row> = set
                .custom_engines
                .iter()
                .enumerate()
                .map(|(n, c)| button(Key::EngineRemove(n), &c.name, t.ext_remove))
                .collect();
            own.push(button(Key::EngineAdd, "", t.engine_add));
            let mut custom = group(t.engines_custom_title, own);
            custom.note = t.engine_note.to_string();
            vec![group(
                "",
                vec![
                    choice(Key::SearchEngine, t.search_engine, &engines, chosen),
                    toggle(Key::EngineSuggestions, t.engine_suggestions, set.engine_suggestions),
                    toggle(Key::SonariSuggestions, t.sonari_suggestions, set.sonari_suggestions),
                    toggle(Key::PreloadTopHit, t.preload_top_hit, set.preload_top_hit),
                    toggle(Key::ShowStartPage, t.show_start_page, set.show_favorites_in_search),
                ],
            ), custom]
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
            let permissions = group(
                t.permissions_title,
                vec![
                    perm(Key::Location, t.site_location, set.location),
                    perm(Key::Camera, t.site_camera, set.camera),
                    perm(Key::Microphone, t.site_microphone, set.microphone),
                    perm(Key::Notifications, t.site_notifications, set.notifications),
                    perm(Key::Sensors, t.site_sensors, set.sensors),
                    perm(Key::AutoDownloads, t.site_auto_downloads, set.auto_downloads),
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
            content.note = t.restart_note.to_string();
            let sites: Vec<Row> = set
                .sites
                .iter()
                .enumerate()
                .map(|(n, (site, own))| {
                    let mut parts = Vec::new();
                    if let Some(z) = own.zoom {
                        parts.push(format!("{} {}", t.site_page_zoom, zoom_label(z)));
                    }
                    if own.pop_ups.is_some() {
                        parts.push(t.site_pop_ups.to_string());
                    }
                    let label = if parts.is_empty() {
                        site.clone()
                    } else {
                        format!("{site} \u{2014} {}", parts.join(", "))
                    };
                    button(Key::ForgetSite(n), &label, t.menu_remove)
                })
                .collect();
            let configured = Group {
                title: t.configured_websites.to_string(),
                note: if sites.is_empty() {
                    t.no_configured_websites.to_string()
                } else {
                    String::new()
                },
                rows: sites,
                icon: None,
            };
            vec![permissions, content, configured]
        }
        Pane::Extensions => extension_groups(t, about),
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
                icon: None,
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
            let mut names: Vec<&str> = vec![t.language_mako];
            names.extend(PAGE_LANGUAGES.iter().map(|(_, name)| *name));
            let current = PAGE_LANGUAGES
                .iter()
                .position(|(tag, _)| *tag == set.page_language)
                .map_or(0, |n| n + 1);
            let mut g = group(
                "",
                vec![
                    choice(Key::PageLanguage, t.page_language, &names, current),
                ],
            );
            g.note = t.restart_note.to_string();
            vec![g]
        }
        Pane::Accessibility => {
            let mut g = group("", vec![toggle(Key::ReduceMotion, t.reduce_motion_row, set.reduce_motion)]);
            g.note = t.reduce_motion_note.to_string();
            vec![g]
        }
        Pane::System => {
            let mut g = group(
                "",
                vec![
                    toggle(Key::HardwareAcceleration, t.hardware_acceleration, set.hardware_acceleration),
                    button(Key::Proxy, t.proxy_settings, t.open_button),
                ],
            );
            g.note = t.restart_note.to_string();
            vec![g]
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
        Pane::About => vec![group(
            "",
            vec![
                info(t.about_version, &about.sonari),
                info(t.about_engine, &about.engine),
                info(t.about_updates, t.about_updates_value),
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
        let rows: Vec<Row> = groups(pane, set, t, about)
            .into_iter()
            .flat_map(|g| g.rows)
            .filter(|row| {
                let hay = format!("{} {}", row.label, control_text(row)).to_lowercase();
                !row.label.is_empty() && words.iter().all(|w| hay.contains(w.as_str()))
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
        Key::StartSoft => set.start_soft = on,
        Key::StartMonitor => set.start_monitor = on,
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
        Key::PreloadTopHit => set.preload_top_hit = on,
        Key::ShowStartPage => set.show_favorites_in_search = on,
        Key::SavePasswords => set.save_passwords = on,
        Key::AutofillForms => set.autofill_forms = on,
        Key::HttpsFirst => set.https_first = on,
        Key::JavaScript => set.javascript = on,
        Key::Sound => set.sound = on,
        Key::Images => set.images = on,
        Key::DownloadsAsk => set.downloads_ask = on,
        Key::DownloadsShowDone => set.downloads_show_done = on,
        Key::OpenSafe => set.open_safe_downloads = on,
        Key::HardwareAcceleration => set.hardware_acceleration = on,
        Key::Develop => set.show_develop = on,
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
        Key::AutoDownloads => set.auto_downloads = perm,
        Key::FileEditing => set.file_editing = perm,
        Key::Clipboard => set.clipboard = perm,
        Key::LocalFonts => set.local_fonts = perm,
        Key::Midi => set.midi = perm,
        Key::WindowManagement => set.window_management = perm,
        Key::PopUps => set.pop_ups = pick(&PopUps::ALL, index).unwrap_or_default(),
        Key::MemorySaver => set.memory_saver = pick(&SAVERS, index).unwrap_or_default(),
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
}

#[derive(Clone, Debug, Default)]
pub(super) struct PrefsGeom {
    /// The list of sections on the left, and its search field.
    pub nav: RectF,
    pub search: RectF,
    pub panes: Vec<(Pane, RectF)>,
    pub heading: RectF,
    pub titles: Vec<(String, RectF)>,
    /// The extensions' icons heading their cards: their id, whether on, and where.
    pub icons: Vec<(String, bool, RectF)>,
    pub notes: Vec<(String, RectF)>,
    pub cards: Vec<RectF>,
    /// Each row: its key, the row and its control.
    pub rows: Vec<(Key, RectF, RectF)>,
    /// The area that scrolls.
    pub content: RectF,
    pub height: f32,
}

const ROW_H: f32 = 42.0;
const NAV_W: f32 = 232.0;
const NAV_ROW: f32 = 30.0;

/// Lays out the section list and `groups` in `area`, the groups scrolled by `scroll`.
/// `control_w` gives each control's width.
pub(super) fn geometry(
    area: RectF,
    s: f32,
    groups: &[Group],
    scroll: f32,
    mut control_w: impl FnMut(&Row) -> f32,
) -> PrefsGeom {
    let mut geom = PrefsGeom::default();
    let nav_w = (NAV_W * s).round().min(area.width * 0.36);
    geom.nav = RectF::new(area.x, area.y, nav_w, area.height);
    geom.search = RectF::new(
        area.x + 14.0 * s,
        area.y + 14.0 * s,
        nav_w - 28.0 * s,
        (30.0 * s).round(),
    );
    let mut y = geom.search.bottom() + 12.0 * s;
    for pane in Pane::ALL {
        geom.panes.push((
            pane,
            RectF::new(area.x + 10.0 * s, y, nav_w - 20.0 * s, (NAV_ROW * s).round()),
        ));
        y += (NAV_ROW * s).round();
    }
    let content = RectF::new(area.x + nav_w, area.y, area.width - nav_w, area.height);
    geom.content = content;
    let column = (680.0 * s).min(content.width - 48.0 * s).max(220.0 * s);
    let left = (content.x + (content.width - column) * 0.5).round();
    let mut y = content.y + 22.0 * s - scroll;
    geom.heading = RectF::new(left + 4.0 * s, y, column, 30.0 * s);
    y += 44.0 * s;
    let row_h = (ROW_H * s).round();
    for group in groups {
        if let Some((id, on)) = &group.icon {
            // An extension's card: its own icon, then its name.
            let side = (24.0 * s).round();
            geom.icons.push((id.clone(), *on, RectF::new(left + 4.0 * s, y, side, side)));
            geom.titles.push((group.title.clone(), RectF::new(left + 4.0 * s + side + 10.0 * s, y + 1.0 * s, column - side - 14.0 * s, 22.0 * s)));
            y += 32.0 * s;
        } else if !group.title.is_empty() {
            geom.titles.push((
                group.title.clone(),
                RectF::new(left + 4.0 * s, y, column, 22.0 * s),
            ));
            y += 26.0 * s;
        }
        if !group.rows.is_empty() {
            let card = RectF::new(left, y, column, row_h * group.rows.len() as f32);
            geom.cards.push(card);
            for (n, row) in group.rows.iter().enumerate() {
                let rect = RectF::new(left, y + row_h * n as f32, column, row_h);
                let wide = control_w(row).min(column * 0.6);
                let tall = match row.control {
                    Control::Toggle(_) => (mako_ui::widgets::switch::TRACK_HEIGHT * s).round(),
                    _ => (26.0 * s).round(),
                };
                let control = RectF::new(
                    (rect.right() - 14.0 * s - wide).round(),
                    (rect.center_y() - tall * 0.5).round(),
                    wide.round(),
                    tall,
                );
                geom.rows.push((row.key, rect, control));
            }
            y = card.bottom();
        }
        if !group.note.is_empty() {
            geom.notes.push((
                group.note.clone(),
                RectF::new(left + 4.0 * s, y + 4.0 * s, column, 20.0 * s),
            ));
            y += 24.0 * s;
        }
        y += 18.0 * s;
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
        self.rows
            .iter()
            .find(|(key, row, control)| {
                !matches!(key, Key::Info)
                    && (control.contains(x, y) || row.contains(x, y))
            })
            .map(|(key, _, _)| PrefHit::Control(*key))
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
        Control::Button(caption) | Control::Info(caption) => caption,
        _ => "",
    }
}

pub(super) struct PrefsView<'a> {
    pub pane: Pane,
    /// The extensions' own icons, by id.
    pub icons: &'a std::collections::HashMap<String, shell_core::IconBitmap>,
    pub groups: &'a [Group],
    pub geom: &'a PrefsGeom,
    pub hovered: Option<PrefHit>,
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
        }
        let mut content = canvas.with_clip(mako_ui::canvas::ClipRect::from_rect_f(view.geom.content));
        let heading = if searching { t.settings_search } else { view.pane.label(t) };
        self.text.draw_text_in_rect(
            &mut content,
            heading,
            view.geom.heading,
            FontFace::Semibold,
            (20.0 * s).round(),
            palette.primary,
        );
        if searching && view.groups.is_empty() {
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
        for (id, on, rect) in &view.geom.icons {
            let faded = if *on { 1.0 } else { 0.4 };
            match view.icons.get(id) {
                Some(icon) => content.blit_bitmap(icon, *rect, faded),
                None => {
                    content.fill_rounded_rect(*rect, (6.0 * s).round(), with_alpha(palette.blue, 0.85 * faded));
                    let mask = self.glyphs.mask(mako_ui::cupertino::SQUARE_GRID_2X2, (13.0 * s).round() as u32);
                    content.blit_centered_mask(mask, rect.center_x(), rect.center_y(), 0xFF_FFFFFF);
                }
            }
        }
        for card in &view.geom.cards {
            draw_card(&mut content, *card, palette, s);
        }
        let rows = view.groups.iter().flat_map(|g| g.rows.iter());
        let mut last_bottom = f32::MIN;
        for (row, &(key, rect, control)) in rows.zip(&view.geom.rows) {
            let joined = (rect.y - last_bottom).abs() < 0.5;
            last_bottom = rect.bottom();
            if !content.is_visible(rect) {
                continue;
            }
            if joined {
                content.fill_rect(
                    RectF::new(rect.x + 14.0 * s, rect.y, rect.width - 28.0 * s, line),
                    palette.separator,
                );
            }
            let label_right = control.x - 10.0 * s;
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
                        with_alpha(palette.primary, if over { 0.13 } else { 0.08 }),
                    );
                    self.text.draw_text_centered(&mut content, caption, control, FontFace::Regular, size, palette.primary);
                }
                Control::Info(value) => {
                    self.text.draw_text_right(&mut content, value, control, FontFace::Regular, size, palette.secondary);
                }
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
        for (name, pane, dark, open) in [("sites", Pane::Websites, true, true), ("general", Pane::General, false, false)] {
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
            let view = PrefsView {
                icons: &icons,
                pane,
                groups: &groups,
                geom: &geom,
                hovered: None,
                field: None,
                homepage: "",
                search: &search,
                search_focused: false,
                strings: t,
                glass: shell_core::GlassProfile::default(),
                switch: None,
                list: list.as_ref(),
                slider: None,
            };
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

    use super::*;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;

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
        assert_eq!(set.tab_layout, TabLayout::Compact);
        assert_eq!(set.user_agent, UserAgent::SafariIphone);
        assert_eq!(Pane::from_slug("clearBrowserData"), Some(Pane::Privacy));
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
