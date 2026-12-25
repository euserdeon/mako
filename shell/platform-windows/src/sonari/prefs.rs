//! Sonari's settings (`mako://settings`, also `chrome://settings`): a window of their own with a
//! row of sections over it, as Safari's, and every option of Chrome's, Safari's and Sonari's in
//! them. What each section has is here; the lists and the pages inside them are in
//! `prefs_lists.rs`, and where everything goes and how it looks in `prefs_form.rs`.

use shell_ui::WebIcon;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::Typography;
use shell_core::SonariStrings;
use shell_core::i18n::fill;
use shell_core::sonari::downloads::format_size;
use shell_core::sonari::groups::GroupId;
use shell_core::sonari::profiles::{Symbol, Tint};
use shell_core::sonari::settings::{
    AutoPlay, CloseTabs, DownloadsKept, FONT_SIZES, HistoryKept, MemorySaver, NewPage, OpensWith, PAGE_LANGUAGES,
    PagesInTabs, Permission, PermissionKind, PopUps, SearchEngine, SonariSettings, StartBackground, TabLayout, ThemeChoice, WindowButtons,
    ThirdPartyCookies, TrackingLevel, UserAgent, ZOOM_STEPS,
};
use shell_core::sonari::site_list::Topic;
use shell_core::sonari::translate::{Pack, Reader};
use shell_core::sonari::update::{Stage, Trouble};
use shell_core::sonari::web_apps::WebApp;

use super::language::language_name;
use super::prefs_list::ListHit;
use super::prefs_lists::of_topic;
use super::prefs_places::{Kept, Place};
use super::profile_picks::{MARK, MARK_IN, MARK_STEP, ON_LINE, WELL};
use super::translate_packs::PackState;

/// A section of the settings: Safari's, in its order, with the two of Sonari's own.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Pane {
    #[default]
    General,
    Appearance,
    Tabs,
    AutoFill,
    Passwords,
    Search,
    Security,
    Privacy,
    Websites,
    Profiles,
    Extensions,
    /// The sites that are apps.
    Apps,
    Advanced,
    About,
}

impl Pane {
    pub(super) const ALL: [Self; 14] = [
        Self::General,
        Self::Appearance,
        Self::Tabs,
        Self::AutoFill,
        Self::Passwords,
        Self::Search,
        Self::Security,
        Self::Privacy,
        Self::Websites,
        Self::Profiles,
        Self::Extensions,
        Self::Apps,
        Self::Advanced,
        Self::About,
    ];

    pub(super) fn label(self, t: &SonariStrings) -> &'static str {
        match self {
            Self::General => t.pane_general,
            Self::Appearance => t.sec_appearance,
            Self::Tabs => t.pane_tabs,
            Self::AutoFill => t.pane_autofill,
            Self::Passwords => t.pane_passwords,
            Self::Search => t.pane_search,
            Self::Security => t.pane_security,
            Self::Privacy => t.pane_privacy,
            Self::Websites => t.pane_websites,
            Self::Profiles => t.pane_profiles,
            Self::Extensions => t.pane_extensions,
            Self::Apps => t.pane_apps,
            Self::Advanced => t.pane_advanced,
            Self::About => t.pane_about,
        }
    }

    /// Its part of the address: `mako://settings/privacy`.
    pub(super) fn slug(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Appearance => "appearance",
            Self::Tabs => "tabs",
            Self::AutoFill => "autofill",
            Self::Passwords => "passwords",
            Self::Search => "search",
            Self::Security => "security",
            Self::Privacy => "privacy",
            Self::Websites => "content",
            Self::Profiles => "profiles",
            Self::Extensions => "extensions",
            Self::Apps => "apps",
            Self::Advanced => "advanced",
            Self::About => "help",
        }
    }

    /// The section an address names, with Chrome's names for them too, and those Sonari's sections
    /// had before they were as Safari's.
    pub(super) fn from_slug(slug: &str) -> Option<Self> {
        let slug = slug
            .split(['/', '?', '#'])
            .next()
            .unwrap_or(slug)
            .to_ascii_lowercase();
        Some(match slug.as_str() {
            "general" | "onstartup" | "defaultbrowser" | "syncsetup" | "downloads" | "importdata" => Self::General,
            "appearance" | "fonts" | "languages" | "accessibility" => Self::Appearance,
            "tabs" | "performance" => Self::Tabs,
            "autofill" | "payments" | "addresses" => Self::AutoFill,
            "passwords" => Self::Passwords,
            "search" | "searchengines" => Self::Search,
            "security" | "certificates" => Self::Security,
            "privacy" | "clearbrowserdata" | "cookies" | "trackingprevention" => Self::Privacy,
            "content" | "sites" | "websites" | "sitesettings" => Self::Websites,
            "profiles" | "people" | "manageprofile" => Self::Profiles,
            "extensions" => Self::Extensions,
            "apps" | "webapps" => Self::Apps,
            "advanced" | "developer" | "system" | "reset" => Self::Advanced,
            "help" | "about" | "updates" | "update" => Self::About,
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
    /// Where downloads go: a folder, asked each time, or another folder.
    DownloadPlace,
    DefaultBrowser,
    Welcome,
    Theme,
    DeeperDark,
    /// Mako's Marbles, or the buttons Windows has.
    WindowButtons,
    ColorInTabBar,
    FavoritesBar,
    FavoritesButton,
    PrivacyButton,
    StatusBar,
    FullAddress,
    TabLayout,
    AlwaysTitles,
    CloseAtEnd,
    PagesInTabs,
    CtrlClick,
    NewTabActive,
    CtrlNumber,
    WebsiteIcons,
    /// Tabs not looked at for long close by themselves.
    CloseTabs,
    SearchEngine,
    /// A private window searches as the others do; what it searches with else.
    PrivateSame,
    PrivateEngine,
    QuickSearch,
    PreloadTop,
    OfflineReading,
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
    BlockCookies,
    /// Private tabs left alone ask who is there.
    LockPrivate,
    HttpsFirst,
    JavaScript,
    Certificates,
    PageZoom,
    AutoPlay,
    Camera,
    Microphone,
    Location,
    Notifications,
    Screen,
    Darken,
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
    /// Everything that can be brought from the other browsers and from files, in a menu.
    Import,
    ImportPasswords,
    /// The installed extension `n`th: on or off, its page, remove it.
    ExtEnabled(usize),
    /// Its button is in the toolbar.
    ExtShown(usize),
    ExtOpen(usize),
    ExtRemove(usize),
    /// Open the Chrome Web Store, or add from a package or a folder.
    ExtStore,
    ExtPackage,
    ExtFolder,
    MemorySaver,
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
    /// No letters smaller than so many points, and how many.
    LeastFontOn,
    LeastFont,
    StyleSheet,
    Reset,
    /// Shown, not changed.
    Info,
    /// The first profile beside the one that was always there; the one shown: its name, its symbol,
    /// its colour, which Favorites it shows, and what its new windows and tabs open with.
    ProfileStart,
    ProfileName,
    ProfileSymbol,
    ProfileTint,
    ProfileFavorites,
    ProfileWindows,
    ProfileTabs,
    /// The folder of Favorites the Start Page shows, in the window's own profile.
    StartFolder,
    /// From the privacy to what is had of it in the last section.
    MorePrivacy,
    /// The list of passwords, from the section of them.
    PasswordsOpen,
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
    /// Of the app whose page is shown.
    App(AppKey),
    /// The language pages in others are read in; whether they are translated by themselves, and
    /// whether that is offered; the `n`th language left alone, no longer.
    TranslateInto,
    TranslateOffer,
    TranslateAgain(usize),
}

/// What there is to change of an app, or to do with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AppKey {
    Name,
    /// Another picture for its icon, or its site's own again.
    Icon,
    Open,
    HidesBar,
    OnTop,
    TakesLinks,
    Counts,
    GoesOn,
    WithWindows,
    /// The keys that call it.
    Calls,
    Clear,
    Remove,
    /// Makes one of the page in front.
    New,
}

/// How the choosing of the keys that call an app goes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) enum KeysAsk {
    #[default]
    No,
    /// The next ones pressed are taken.
    Asking,
    /// Those pressed cannot be, or are another app's, by its name; others are waited for.
    Unfit,
    Others(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Control {
    /// A checkbox, as every switch of Safari's settings.
    Toggle(bool),
    /// The choices and the one chosen, in a menu.
    Choice(Vec<String>, usize),
    /// The same as small pictures one beside the other, each with its name.
    Pictures(Vec<String>, usize),
    /// A few of a profile's symbols, with the one it has, and the button for all of them.
    Symbols(Symbol),
    /// The well of its colour, which opens them all.
    Tints(Tint),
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
    /// What it means, in small words under it.
    pub note: String,
    /// It waits for another setting: dimmed, and takes no click.
    pub off: bool,
    /// The page a click on the row (or its own button, in a form) opens, and what it says of it.
    pub page: Option<(Place, String)>,
    /// In a form it goes on the line of the row before it, after that one's words.
    pub joined: bool,
    /// The symbol before what a pop-up says.
    pub glyph: Option<WebIcon>,
}

impl Row {
    pub(super) fn new(key: Key, label: &str, control: Control) -> Self {
        Self { key, label: label.to_string(), control, note: String::new(), off: false, page: None, joined: false, glyph: None }
    }

    pub(super) fn noted(self, note: &str) -> Self {
        Self { note: note.to_string(), ..self }
    }

    fn off_when(self, off: bool) -> Self {
        Self { off, ..self }
    }

    fn joined(self) -> Self {
        Self { joined: true, ..self }
    }

    pub(super) fn with_glyph(self, glyph: WebIcon) -> Self {
        Self { glyph: Some(glyph), ..self }
    }
}

/// Settings that go together. In a form its title is what is said before the first of them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Group {
    pub title: String,
    pub rows: Vec<Row>,
    /// A line under them all.
    pub note: String,
    /// In a form: nearer to the group before it than others are; at the very foot of the window.
    pub near: bool,
    pub foot: bool,
    /// In a form: what is only told, as names and what they are, in small words under the rows.
    pub table: Vec<(String, String)>,
}

pub(super) fn toggle(key: Key, label: &str, on: bool) -> Row {
    Row::new(key, label, Control::Toggle(on))
}

/// `row`, which opens `place`, about which it says `said`.
pub(super) fn leads(row: Row, place: Place, said: String) -> Row {
    Row { page: Some((place, said)), ..row }
}

fn choice(key: Key, label: &str, choices: &[&str], index: usize) -> Row {
    Row::new(key, label, Control::Choice(choices.iter().map(|c| c.to_string()).collect(), index))
}

pub(super) fn button(key: Key, label: &str, caption: &str) -> Row {
    Row::new(key, label, Control::Button(caption.to_string()))
}

pub(super) fn info(label: &str, value: &str) -> Row {
    Row::new(Key::Info, label, Control::Info(value.to_string()))
}

pub(super) fn group(title: &str, rows: Vec<Row>) -> Group {
    Group {
        title: title.to_string(),
        rows,
        ..Group::default()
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
pub(super) const NEW_PAGES: [NewPage; 4] = [
    NewPage::StartPage,
    NewPage::Homepage,
    NewPage::EmptyPage,
    NewPage::SamePage,
];

/// What each of them is called.
pub(super) fn new_page_names(t: &SonariStrings) -> [&'static str; 4] {
    [t.page_start, t.page_homepage, t.page_empty, t.page_same]
}

const LAYOUTS: [TabLayout; 4] = [TabLayout::Separate, TabLayout::Compact, TabLayout::Vertical, TabLayout::Drops];
const IN_TABS: [PagesInTabs; 3] = [
    PagesInTabs::Never,
    PagesInTabs::Automatically,
    PagesInTabs::Always,
];
const BUTTONS: [WindowButtons; 2] = [WindowButtons::Marbles, WindowButtons::Windows];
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
/// The sizes a page's letters can be held to; without the first of all, which is none.
const LEAST_FONTS: &[u8] = FONT_SIZES.split_at(1).1;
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
    /// Its button is in the toolbar.
    pub shown: bool,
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
    /// A page is in front in a window of the browser, which the homepage can be set to.
    pub page_open: bool,
    /// The folders of Favorites, by id and name, and which one the Start Page shows (0 is all).
    pub folders: Vec<(u64, String)>,
    pub start_folder: u64,
    /// Those of the first profile, which others may show, as they were when its page was opened.
    pub first_folders: Vec<(u64, String)>,
    /// The engine was asked which extensions it has, and did not say yet.
    pub listing: bool,
    /// The sites that are apps, how the choosing of the keys of the one shown goes, and whether those
    /// it has are another program's.
    pub apps: Vec<WebApp>,
    pub app_keys: KeysAsk,
    pub app_keys_taken: bool,
    /// What the person reads, and the languages Sonari translates that are here or on their way.
    pub reader: Reader,
    pub packs: Vec<(&'static Pack, PackState)>,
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

/// `row` takes effect when Sonari starts again: it says so, and once it was changed (`waiting`) has
/// a button for that right under it.
fn restarts(row: Row, waiting: bool, t: &SonariStrings) -> Vec<Row> {
    if waiting {
        vec![row, button(Key::Relaunch, "", t.update_restart).noted(t.update_restart_tabs)]
    } else {
        vec![row.noted(t.restart_note)]
    }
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
    // Nothing to do while it looks.
    let key = if caption.is_empty() { Key::Info } else { Key::UpdateNow };
    Row::new(key, &label, Control::Update { detail, progress, caption: caption.to_string(), main })
}

/// How wide the control of a row of a list is, in pixels.
pub(super) fn control_width(text: &mut TextEngine, control: &Control, s: f32) -> f32 {
    let size = (Typography::BODY * s).round();
    match control {
        Control::Toggle(_) => (super::prefs_form::CHECK * s).round(),
        Control::Text => 300.0 * s,
        Control::Choice(choices, _) => {
            let widest = choices.iter().map(|c| text.measure_width(c, FontFace::Regular, size)).fold(0.0f32, f32::max);
            widest + super::prefs_form::POPUP_ROOM * s
        }
        Control::Pictures(choices, _) => choices.len() as f32 * super::prefs_form::PICTURE_STEP * s,
        Control::Symbols(_) => (MARK_IN * 2.0 + ON_LINE as f32 * MARK_STEP + MARK) * s,
        Control::Tints(_) => WELL.0 * s,
        Control::Button(caption) => text.measure_width(caption, FontFace::Regular, size) + 24.0 * s,
        Control::Info(value) => text.measure_width(value, FontFace::Regular, size) + 4.0 * s,
        Control::Update { caption, main, .. } => {
            let face = if *main { FontFace::Semibold } else { FontFace::Regular };
            text.measure_width(caption, face, size) + 32.0 * s
        }
    }
}

/// The engines as a list has them, those added by hand last, and which is searched with.
fn engine_choices(set: &SonariSettings) -> (Vec<&str>, usize) {
    let engines = SearchEngine::ALL.iter().map(|e| e.name()).chain(set.custom_engines.iter().map(|c| c.name.as_str())).collect();
    let chosen = match set.chosen_custom() {
        Some(_) => SearchEngine::ALL.len() + set.custom_engine.unwrap_or(0),
        None => index_of(&SearchEngine::ALL, set.search_engine),
    };
    (engines, chosen)
}

/// The last part of a path: what a folder or a file is called.
/// A choice whose names are made elsewhere too.
fn named(key: Key, label: &str, (names, at): (Vec<String>, usize)) -> Row {
    choice(key, label, &names.iter().map(String::as_str).collect::<Vec<_>>(), at)
}

/// The window's buttons there are to choose from, and which are had.
pub(super) fn window_buttons(set: &SonariSettings, t: &SonariStrings) -> (Vec<String>, usize) {
    ([t.caption_marbles, t.caption_windows].map(str::to_string).into(), index_of(&BUTTONS, set.window_buttons))
}

/// The folder downloads go to, as it is called.
pub(super) fn download_folder<'a>(set: &'a SonariSettings, t: &SonariStrings) -> &'a str {
    if set.download_folder.is_empty() { t.downloads_folder } else { last_part(&set.download_folder) }
}

/// Where downloads can go: their folder, where each is told to, or another folder, which is asked
/// for.
pub(super) fn download_places(set: &SonariSettings, t: &SonariStrings) -> (Vec<String>, usize) {
    ([download_folder(set, t), t.download_each, t.form_other].map(str::to_string).into(), usize::from(set.downloads_ask))
}

/// What is had of the two, in the few letters the Start Page's panel has room for.
pub(super) fn own_names(set: &SonariSettings, t: &SonariStrings) -> [String; 2] {
    let buttons = [t.page_marbles, t.page_windows][index_of(&BUTTONS, set.window_buttons)];
    [buttons, if set.downloads_ask { t.page_ask } else { download_folder(set, t) }].map(str::to_string)
}

fn last_part(path: &str) -> &str {
    path.trim_end_matches(['\\', '/']).rsplit(['\\', '/']).next().filter(|name| !name.is_empty()).unwrap_or(path)
}

/// What every site not set otherwise gets of `topic`, as the end of its list has it.
pub(super) fn default_row(topic: Topic, set: &SonariSettings, t: &SonariStrings) -> Option<Row> {
    let on_off = [t.choice_on, t.choice_off];
    let label = t.when_visiting_other;
    Some(match topic {
        Topic::Reader => choice(Key::ReaderAlways, label, &on_off, usize::from(!set.reader.always)),
        Topic::Darken => choice(Key::Darken, label, &on_off, usize::from(!set.darken)),
        Topic::Trackers => toggle(Key::BlockTrackers, t.prevent_tracking, set.block_trackers),
        Topic::Translation => toggle(Key::TranslateOffer, t.translate, !set.translate.quiet),
        Topic::Zoom => {
            let steps: Vec<String> = ZOOM_STEPS.iter().map(|&zoom| zoom_label(zoom)).collect();
            let now = ZOOM_STEPS.iter().position(|&z| (z - set.page_zoom).abs() < 0.001).unwrap_or(3);
            Row::new(Key::PageZoom, label, Control::Choice(steps, now))
        }
        Topic::AutoPlay => choice(Key::AutoPlay, label, &[t.allow_all_auto_play, t.stop_media_with_sound, t.never_auto_play], index_of(&AutoPlay::ALL, set.auto_play)),
        Topic::PopUps => choice(Key::PopUps, label, &[t.block_and_notify, t.block, t.allow], index_of(&PopUps::ALL, set.pop_ups)),
        Topic::Apps | Topic::Profile => return None,
        Topic::Permission(kind) => {
            let key = match kind {
                PermissionKind::Camera => Key::Camera,
                PermissionKind::Microphone => Key::Microphone,
                PermissionKind::Location => Key::Location,
                PermissionKind::Notifications => Key::Notifications,
                PermissionKind::Sensors => Key::Sensors,
                PermissionKind::Downloads => Key::SiteDownloads,
                PermissionKind::FileEditing => Key::FileEditing,
                PermissionKind::Clipboard => Key::Clipboard,
                PermissionKind::LocalFonts => Key::LocalFonts,
                PermissionKind::Midi => Key::Midi,
                PermissionKind::WindowManagement => Key::WindowManagement,
                PermissionKind::Screen => Key::Screen,
            };
            choice(key, label, &[t.ask, t.deny, t.allow], index_of(&Permission::ALL, set.default_permission(kind)))
        }
    })
}

/// What `pane` shows, from the settings as they are: its rows, without the lists, which
/// `prefs_lists.rs` adds. A section that is all lists has here what each of its pages starts with,
/// for the search to find it.
pub(super) fn groups(
    pane: Pane,
    set: &SonariSettings,
    t: &SonariStrings,
    about: &About,
) -> Vec<Group> {
    let pages = new_page_names(t);
    match pane {
        Pane::General => {
            let kept = [t.after_one_day, t.after_one_week, t.after_two_weeks, t.after_one_month, t.after_one_year, t.manually];
            let folders: Vec<&str> = std::iter::once(t.start_favorites).chain(about.folders.iter().map(|(_, name)| name.as_str())).collect();
            let shown = about.folders.iter().position(|&(id, _)| id == about.start_folder).map_or(0, |n| n + 1);
            let place = named(Key::DownloadPlace, t.download_location, download_places(set, t));
            let opens = [t.opens_new_window, t.opens_new_private_window, t.opens_last_session, t.opens_homepage];
            vec![
                group(
                    "",
                    vec![
                        choice(Key::OpensWith, t.opens_with, &opens, index_of(&OPENS, set.opens_with)),
                        choice(Key::NewWindows, t.new_windows_open_with, &pages, index_of(&NEW_PAGES, set.new_windows)),
                        choice(Key::NewTabs, t.new_tabs_open_with, &pages, index_of(&NEW_PAGES, set.new_tabs)),
                        Row::new(Key::Homepage, t.homepage, Control::Text),
                        button(Key::SetHomepage, "", t.set_to_current_page).off_when(!about.page_open),
                    ],
                ),
                group(
                    "",
                    vec![
                        choice(Key::HistoryKept, t.remove_history_items, &kept, index_of(&HistoryKept::ALL, set.history_kept)),
                        choice(Key::StartFolder, t.favorites_on_start, &folders, shown).with_glyph(if shown == 0 { WebIcon::Star } else { WebIcon::Folder }),
                    ],
                ),
                group(
                    "",
                    vec![
                        if set.downloads_ask { place } else { place.with_glyph(WebIcon::Folder) },
                        choice(
                            Key::DownloadsKept,
                            t.remove_download_items,
                            &[t.after_one_day, t.when_sonari_quits, t.upon_success, t.manually],
                            index_of(&DownloadsKept::ALL, set.downloads_kept),
                        ),
                    ],
                ),
                Group { near: true, ..group("", vec![toggle(Key::OpenSafe, t.open_safe_files, set.open_safe_downloads).noted(t.open_safe_note)]) },
                group(
                    "",
                    vec![
                        button(Key::DefaultBrowser, t.default_browser, t.make_default),
                        button(Key::Import, t.import_title, t.import_open).noted(&about.import_status),
                    ],
                ),
            ]
        }
        Pane::Appearance => {
            let spoken = SonariSettings::languages();
            let said: Vec<&str> = spoken.iter().map(|&choice| language_name(choice, t)).collect();
            let mut names: Vec<&str> = vec![t.language_sonari];
            names.extend(PAGE_LANGUAGES.iter().map(|(_, name)| *name));
            let current = PAGE_LANGUAGES.iter().position(|(tag, _)| *tag == set.page_language).map_or(0, |n| n + 1);
            let mut first = vec![
                choice(Key::Theme, t.theme_mode, &[t.theme_device, t.theme_light, t.theme_dark], index_of(&THEMES, set.theme)),
                toggle(Key::DeeperDark, t.deeper_dark, set.deeper_dark).noted(t.deeper_dark_note),
                named(Key::WindowButtons, t.caption_buttons, window_buttons(set, t)),
                choice(Key::AppLanguage, t.app_language, &said, index_of(&spoken, set.language)),
            ];
            first.extend(restarts(choice(Key::PageLanguage, t.page_language, &names, current), about.waiting.page_language, t));
            let mut start = vec![choice(
                Key::StartBackground,
                t.form_start_background,
                &[t.start_bg_wallpaper, t.start_bg_space, t.start_bg_picture, t.start_bg_plain],
                index_of(&StartBackground::ALL, set.start_background),
            )];
            start.push(button(Key::StartPicture, t.start_picture_row, t.ext_choose));
            start.push(toggle(Key::StartSoft, t.start_soft_row, set.start_soft));
            start.push(toggle(Key::StartMonitor, t.start_monitor_row, set.shows_start_monitor()));
            let translated = toggle(Key::TranslateOffer, t.translate, !set.translate.quiet).noted(t.tr_offer_detail);
            vec![
                group("", first),
                group(t.translation, vec![leads(translated, Place::Translation, t.tr_settings.to_string())]),
                group(
                    t.form_toolbar,
                    vec![
                        toggle(Key::ShowHome, t.show_home_button, set.show_home_button),
                        toggle(Key::FavoritesBar, t.show_favorites_bar, set.favorites_bar),
                        toggle(Key::FavoritesButton, t.show_favorites_button, set.favorites_button),
                        toggle(Key::PrivacyButton, t.privacy_button_row, set.privacy_button),
                        toggle(Key::StatusBar, t.show_status_bar, set.status_bar),
                    ],
                ),
                group("", start),
                group(t.sec_accessibility, vec![toggle(Key::ReduceMotion, t.reduce_motion_row, set.reduce_motion).noted(t.reduce_motion_note)]),
            ]
        }
        Pane::Tabs => {
            // What the keys do with a click, as Safari tells it here too: Shift turns round whether the
            // new tab is gone to.
            let (plain, turned) = if set.new_tab_comes_forward { (t.click_tab_active, t.click_tab) } else { (t.click_tab, t.click_tab_active) };
            let tabs = [(t.keys_ctrl, plain), (t.keys_ctrl_shift, turned)].into_iter().filter(|_| set.ctrl_click_opens_tab);
            let clicks = tabs.chain([(t.keys_shift, t.click_window)]).map(|(keys, does)| (keys.to_string(), does.to_string())).collect();
            vec![
                group(
                    "",
                    vec![
                        choice(Key::PagesInTabs, t.pages_in_tabs, &[t.never, t.automatically, t.always], index_of(&IN_TABS, set.pages_in_tabs)),
                        choice(Key::CloseTabs, t.close_tabs, &[t.manually, t.after_one_day, t.after_one_week, t.after_one_month], index_of(&CloseTabs::ALL, set.close_tabs)),
                        choice(Key::MemorySaver, t.memory_saver, &[t.saver_off, t.saver_moderate, t.saver_balanced, t.saver_maximum], index_of(&SAVERS, set.memory_saver)).noted(t.memory_note),
                    ],
                ),
                group(
                    "",
                    vec![
                        Row::new(Key::TabLayout, t.tab_layout, Control::Pictures([t.layout_separate, t.layout_compact, t.layout_vertical, t.layout_drops].map(str::to_string).into(), index_of(&LAYOUTS, set.tab_layout))),
                        toggle(Key::ColorInTabBar, t.color_in_tab_bar, set.color_in_tab_bar),
                        toggle(Key::AlwaysTitles, t.always_show_titles, set.always_show_titles),
                        toggle(Key::CloseAtEnd, t.close_at_end, set.close_at_end),
                        toggle(Key::WebsiteIcons, t.website_icons, set.website_icons_in_tabs),
                    ],
                ),
                Group {
                    near: true,
                    table: clicks,
                    ..group(
                        t.form_navigation,
                        vec![
                            toggle(Key::CtrlClick, t.ctrl_click_tab, set.ctrl_click_opens_tab),
                            toggle(Key::NewTabActive, t.new_tab_active, set.new_tab_comes_forward),
                            toggle(Key::CtrlNumber, t.ctrl_number_tabs, set.ctrl_number_switches_tabs),
                            toggle(Key::TabsComeBack, t.tabs_come_back, set.opens_with == OpensWith::LastSession),
                        ],
                    )
                },
            ]
        }
        Pane::AutoFill => vec![group(
            t.autofill_caption,
            vec![
                leads(toggle(Key::SavePasswords, t.autofill_passwords, set.save_passwords), Place::Kept(Kept::Passwords), String::new()),
                leads(toggle(Key::AutofillForms, t.autofill_forms, set.autofill_forms), Place::Kept(Kept::Entries), String::new()),
                leads(info(t.kept_never, ""), Place::Kept(Kept::Never), String::new()),
            ],
        )],
        Pane::Passwords => vec![{
            let how = if about.passwords_status.is_empty() { t.import_passwords_how } else { about.passwords_status.as_str() };
            let mut own = group("", vec![toggle(Key::SavePasswords, t.autofill_passwords, set.save_passwords), button(Key::ImportPasswords, t.import_title, t.import_choose)]);
            own.note = format!("{} {how}", t.forms_note);
            own
        }],
        Pane::Search => {
            let (engines, chosen) = engine_choices(set);
            let built_in: Vec<&str> = SearchEngine::ALL.iter().map(|e| e.name()).collect();
            let private = set.private_engine.unwrap_or(set.search_engine);
            vec![
                group(
                    "",
                    vec![
                        choice(Key::SearchEngine, t.search_engine, &engines, chosen),
                        toggle(Key::PrivateSame, t.private_same, set.private_engine.is_none()),
                    ],
                ),
                group("", vec![choice(Key::PrivateEngine, t.private_engine, &built_in, index_of(&SearchEngine::ALL, private)).off_when(set.private_engine.is_none())]),
                group(
                    t.form_address,
                    vec![
                        toggle(Key::EngineSuggestions, t.engine_suggestions, set.engine_suggestions),
                        toggle(Key::SonariSuggestions, t.sonari_suggestions, set.sonari_suggestions),
                        leads(toggle(Key::QuickSearch, t.quick_search, set.quick_search), Place::Quick, t.form_manage_websites.to_string()),
                        toggle(Key::PreloadTop, t.preload_top, set.preload_top),
                        toggle(Key::ShowStartPage, t.show_start_page, set.show_favorites_in_search),
                    ],
                ),
                group("", vec![leads(info(t.engines_custom_title, ""), Place::Engines, String::new())]),
            ]
        }
        Pane::Security => vec![
            group(t.form_fraud, vec![toggle(Key::SafeBrowsing, t.fraud_row, set.fraud_warning).noted(t.fraud_note)]),
            group(
                t.form_web_content,
                vec![
                    toggle(Key::JavaScript, t.javascript, set.javascript),
                    toggle(Key::Images, t.site_images, set.images),
                    toggle(Key::Sound, t.site_sound, set.sound),
                ],
            ),
            group(t.form_connections, vec![toggle(Key::HttpsFirst, t.https_first, set.https_first)]),
            group("", vec![button(Key::Certificates, t.manage_certificates, t.open_button)]),
        ],
        Pane::Privacy => vec![
            group(
                t.form_tracking,
                vec![
                    toggle(Key::BlockTrackers, t.prevent_tracking, set.block_trackers),
                    leads(toggle(Key::BlockAds, t.block_ads, set.block_ads).noted(t.block_ads_note), Place::Topic(Topic::Trackers), t.form_manage_websites.to_string()),
                ],
            ),
            group("", vec![leads(info(t.form_website_data, ""), Place::Data, t.form_manage_data.to_string()), button(Key::ClearData, "", t.clear_now).joined()]),
            group(t.form_private, vec![toggle(Key::LockPrivate, t.lock_private, set.lock_private).noted(t.lock_private_note)]),
            Group { foot: true, ..group("", vec![button(Key::MorePrivacy, "", t.form_advanced), button(Key::PrivacyReport, t.privacy_report, t.privacy_show_report)]) },
        ],
        Pane::Websites => {
            let rows = Topic::ALL.into_iter().filter_map(|topic| {
                let row = default_row(topic, set, t)?;
                // Trackers are found in the section of the privacy.
                (topic != Topic::Trackers).then(|| of_topic(Row { label: super::prefs_lists::topic_label(t, topic).to_string(), ..row }, topic, set, t))
            });
            // What every other site gets of these is not to be chosen.
            let alone = [(t.topic_profile, Topic::Profile), (t.site_apps, Topic::Apps)].into_iter().filter(|(_, topic)| *topic != Topic::Profile || set.profiles.several());
            vec![group("", rows.chain(alone.map(|(label, topic)| of_topic(info(label, ""), topic, set, t))).collect())]
        }
        Pane::Profiles => vec![group("", vec![button(Key::ProfileStart, t.pane_profiles, t.profiles_start)])],
        Pane::Apps => vec![group("", vec![button(Key::App(AppKey::New), "", t.app_add).off_when(!about.page_open)])],
        Pane::Extensions => vec![{
            let mut add = group(
                t.ext_add_group,
                vec![
                    button(Key::ExtStore, t.ext_store, t.ext_store_open),
                    button(Key::ExtPackage, t.ext_package, t.ext_choose),
                    button(Key::ExtFolder, t.ext_folder, t.ext_choose),
                ],
            );
            add.note = if about.extension_status.is_empty() { t.ext_store_note.to_string() } else { about.extension_status.clone() };
            add
        }],
        Pane::Advanced => {
            let agents: Vec<&str> = UserAgent::ALL
                .iter()
                .map(|a| match a {
                    UserAgent::Default | UserAgent::Chrome => t.ua_default,
                    UserAgent::Engine => t.ua_engine,
                    other => other.name().unwrap_or_default(),
                })
                .collect();
            let sizes: Vec<String> = LEAST_FONTS.iter().map(u8::to_string).collect();
            let sheet = last_part(&set.style_sheet);
            let sheets: Vec<&str> = std::iter::once(t.form_none).chain((!sheet.is_empty()).then_some(sheet)).chain([t.form_other]).collect();
            vec![
                group(t.form_address, vec![toggle(Key::FullAddress, t.show_full_address, set.show_full_address)]),
                group(
                    t.sec_accessibility,
                    vec![
                        toggle(Key::LeastFontOn, t.least_font, set.least_font != 0),
                        Row::new(Key::LeastFont, t.least_font, Control::Choice(sizes, index_of(LEAST_FONTS, set.least_font))).joined().off_when(set.least_font == 0),
                    ],
                ),
                group(
                    t.pane_privacy,
                    vec![
                        toggle(Key::BlockCookies, t.block_cookies, set.block_cookies).noted(t.block_cookies_note),
                        choice(
                            Key::ThirdPartyCookies,
                            t.third_party_cookies,
                            &[t.cookies_allow, t.cookies_block_private, t.cookies_block],
                            index_of(&COOKIES, set.third_party_cookies),
                        )
                        .off_when(set.block_cookies),
                        choice(
                            Key::Tracking,
                            t.tracking_level,
                            &[t.tracking_off, t.tracking_basic, t.tracking_balanced, t.tracking_strict],
                            index_of(&TRACKING, set.tracking),
                        ),
                    ],
                ),
                group(t.sidebar_reading_list, vec![toggle(Key::OfflineReading, t.offline_reading, set.offline_reading)]),
                group(
                    "",
                    vec![
                        choice(Key::StyleSheet, t.style_sheet, &sheets, usize::from(!sheet.is_empty())),
                        button(Key::Proxy, t.form_proxies, t.form_change),
                    ],
                ),
                group(
                    t.sec_downloads,
                    vec![
                        toggle(Key::DownloadsShowDone, t.downloads_show_done, set.downloads_show_done),
                        toggle(Key::DownloadsInParts, t.downloads_in_parts, set.downloads_in_parts),
                    ],
                ),
                Group {
                    near: true,
                    ..group(t.sec_performance, restarts(toggle(Key::HardwareAcceleration, t.hardware_acceleration, set.hardware_acceleration), about.waiting.graphics, t))
                },
                group(
                    "",
                    vec![
                        choice(Key::UserAgent, t.user_agent, &agents, index_of(&UserAgent::ALL, set.user_agent)),
                        toggle(Key::Develop, t.show_develop, set.show_develop),
                    ],
                ),
                group("", vec![button(Key::Reset, t.reset_settings, t.reset_button)]),
            ]
        }
        Pane::About => {
            let mut auto = group("", vec![toggle(Key::AutoUpdate, t.update_auto, set.auto_update)]);
            auto.note = t.update_auto_note.to_string();
            vec![
                group("", vec![update_row(t, about)]),
                auto,
                group(
                    "",
                    vec![
                        info(t.about_version, &about.sonari),
                        info(t.about_engine, &about.engine),
                        info(t.about_engine_updates, t.about_updates_value),
                        button(Key::UpdateNotes, t.update_notes, t.open_button),
                        button(Key::Welcome, t.welcome_row, t.open_button),
                    ],
                ),
            ]
        }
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
                let named = if matches!(row.control, Control::Update { .. }) { [t.update_auto, t.about_engine_updates] } else { [""; 2] };
                let hay = format!("{} {} {}", named.join(" "), row.label, control_text(row)).to_lowercase();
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
        Key::StartSoft => set.start_soft = on,
        Key::StartMonitor => set.show_start_monitor(on),
        Key::ReduceMotion => set.reduce_motion = on,
        Key::StatusBar => set.status_bar = on,
        Key::WindowButtons => set.window_buttons = BUTTONS[usize::from(on)],
        Key::DownloadPlace => set.downloads_ask = on,
        Key::FullAddress => set.show_full_address = on,
        Key::AlwaysTitles => set.always_show_titles = on,
        Key::CloseAtEnd => set.close_at_end = on,
        Key::DeeperDark => set.deeper_dark = on,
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
        Key::DownloadsShowDone => set.downloads_show_done = on,
        Key::DownloadsInParts => set.downloads_in_parts = on,
        Key::OpenSafe => set.open_safe_downloads = on,
        Key::HardwareAcceleration => set.hardware_acceleration = on,
        Key::TabsComeBack => set.opens_with = if on { OpensWith::LastSession } else { OpensWith::NewWindow },
        Key::Develop => set.show_develop = on,
        Key::AutoUpdate => set.auto_update = on,
        Key::SafeBrowsing => set.fraud_warning = on,
        Key::PrivateSame => set.private_engine = (!on).then_some(set.search_engine),
        Key::QuickSearch => set.quick_search = on,
        Key::PreloadTop => set.preload_top = on,
        Key::OfflineReading => set.offline_reading = on,
        Key::BlockCookies => set.block_cookies = on,
        Key::LeastFontOn => set.least_font = if on { LEAST_FONTS[0] } else { 0 },
        Key::LockPrivate => set.lock_private = on,
        Key::TranslateOffer => set.translate.quiet = !on,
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
        Key::WindowButtons => set.window_buttons = pick(&BUTTONS, index).unwrap_or_default(),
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
        // The third is another folder, which is asked for.
        Key::DownloadPlace => set.downloads_ask = index == 1,
        Key::CloseTabs => set.close_tabs = pick(&CloseTabs::ALL, index).unwrap_or_default(),
        Key::PrivateEngine => set.private_engine = pick(&SearchEngine::ALL, index),
        Key::ReaderAlways => set.reader.always = index == 0,
        Key::Darken => set.darken = index == 0,
        Key::Screen => set.screen = perm,
        Key::LeastFont => set.least_font = pick(LEAST_FONTS, index).unwrap_or_default(),
        // The others are the sheet there is and another file, which is asked for.
        Key::StyleSheet if index == 0 => set.style_sheet.clear(),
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
    /// The glass at the end of the title, or the field it opens.
    Search,
    Control(Key),
    /// One of the pictures of a setting shown as pictures.
    Picture(Key, usize),
    /// The way back up from a page inside a section.
    Up,
    /// The `n`th row, which opens a page.
    Page(usize),
    /// The `n`th of the halves the page is in.
    Half(usize),
    /// The `n`th of what is listed beside the page, and its box; what adds one there, or takes one
    /// away.
    Side(usize),
    SideCheck(usize),
    SideAdd,
    SideRemove,
    /// The question mark in the corner, which tells what the section is for.
    Help,
    /// Something of the list that ends the page.
    List(ListHit),
}

/// The text of a pop-up's current choice, a button's caption or a value.
pub(super) fn control_text(row: &Row) -> &str {
    match &row.control {
        Control::Choice(choices, index) | Control::Pictures(choices, index) => choices.get(*index).map_or("", String::as_str),
        Control::Button(caption) | Control::Info(caption) | Control::Update { caption, .. } => caption,
        _ => "",
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;
    use shell_core::sonari::settings::{OpensWith, UserAgent};
    use shell_core::sonari::update::{Trouble, Version};

    const NEXT: Version = Version { major: 0, minor: 2, patch: 0 };

    pub(in crate::sonari) fn stages() -> [(&'static str, Stage); 9] {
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

    #[test]
    fn the_updates_say_how_they_stand_and_their_button_does_what_comes_next() {
        for lang in Language::ALL {
            let t = sonari_strings_in(lang);
            let mut said = std::collections::HashSet::new();
            for (name, stage) in stages() {
                let about = About { sonari: "0.1.0".into(), update: stage, ..About::default() };
                let groups = groups(Pane::About, &SonariSettings::default(), t, &about);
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
            }
        }
    }

    #[test]
    fn every_section_has_rows_and_every_choice_and_switch_lands_in_the_settings() {
        let t = sonari_strings_in(Language::EnUs);
        let about = About::default();
        let mut set = SonariSettings::default();
        let mut keys = Vec::new();
        for pane in Pane::ALL {
            let shown = groups(pane, &set, t, &about);
            for row in shown.iter().flat_map(|g| &g.rows) {
                keys.push(row.key);
                let now = |set: &SonariSettings| groups(pane, set, t, &about).into_iter().flat_map(|g| g.rows).find(|r| r.key == row.key).unwrap().control;
                match &row.control {
                    Control::Toggle(on) => {
                        set_toggle(&mut set, row.key, !on);
                        assert_eq!(now(&set), Control::Toggle(!on), "{:?}", row.key);
                    }
                    // Its last choice asks for a folder, a file or a picture first.
                    Control::Choice(..) if matches!(row.key, Key::DownloadPlace | Key::StyleSheet | Key::StartBackground) => {}
                    Control::Choice(choices, _) => {
                        let last = choices.len() - 1;
                        set_choice(&mut set, row.key, last);
                        assert_eq!(now(&set), Control::Choice(choices.clone(), last), "{:?}", row.key);
                    }
                    Control::Pictures(names, _) => {
                        set_choice(&mut set, row.key, names.len() - 1);
                        assert_eq!(now(&set), Control::Pictures(names.clone(), names.len() - 1), "{:?}", row.key);
                    }
                    _ => {}
                }
            }
            assert_eq!(Pane::from_slug(pane.slug()), Some(pane));
        }
        assert_eq!(set.user_agent, UserAgent::SafariIphone);
        assert_eq!(Pane::from_slug("clearBrowserData"), Some(Pane::Privacy));
        // What Sonari had before its settings were as Safari's is all here still.
        for key in [
            Key::OpensWith, Key::TabsComeBack, Key::NewWindows, Key::NewTabs, Key::Homepage, Key::SetHomepage, Key::ShowHome, Key::HistoryKept, Key::DownloadPlace,
            Key::DefaultBrowser, Key::Welcome, Key::Theme, Key::DeeperDark, Key::WindowButtons, Key::ColorInTabBar, Key::FavoritesBar, Key::FavoritesButton, Key::PrivacyButton, Key::StatusBar, Key::FullAddress,
            Key::TabLayout, Key::AlwaysTitles, Key::CloseAtEnd, Key::PagesInTabs, Key::CtrlClick, Key::NewTabActive, Key::CtrlNumber, Key::WebsiteIcons, Key::SearchEngine,
            Key::EngineSuggestions, Key::SonariSuggestions, Key::ShowStartPage, Key::SavePasswords, Key::AutofillForms, Key::ClearData, Key::Tracking, Key::ThirdPartyCookies,
            Key::BlockTrackers, Key::BlockAds, Key::PrivacyReport, Key::SafeBrowsing, Key::HttpsFirst, Key::JavaScript, Key::Certificates, Key::Import, Key::MemorySaver,
            Key::DownloadsShowDone, Key::DownloadsInParts, Key::DownloadsKept, Key::OpenSafe, Key::AppLanguage, Key::PageLanguage, Key::HardwareAcceleration, Key::Proxy,
            Key::Develop, Key::UserAgent, Key::Reset, Key::StartBackground, Key::StartSoft, Key::StartMonitor, Key::ReduceMotion, Key::UpdateNow, Key::AutoUpdate, Key::UpdateNotes,
        ] {
            assert!(keys.contains(&key), "{key:?} is nowhere");
        }
    }

    #[test]
    fn what_waits_for_a_new_start_has_a_button_for_it() {
        let t = sonari_strings_in(Language::PtBr);
        let started = SonariSettings::default();
        assert_eq!(Waiting::between(&started, &started), Waiting::default());
        type Change = fn(&mut SonariSettings);
        let changes: [(Pane, Key, Change); 2] = [
            (Pane::Advanced, Key::HardwareAcceleration, |set| set.hardware_acceleration = false),
            (Pane::Appearance, Key::PageLanguage, |set| set.page_language = "fr".into()),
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
    fn the_start_pages_folder_is_among_those_there_are() {
        let t = sonari_strings_in(Language::EnUs);
        let shown = |about: &About| {
            let rows = groups(Pane::General, &SonariSettings::default(), t, about).into_iter().flat_map(|g| g.rows);
            rows.into_iter().find(|row| row.key == Key::StartFolder).unwrap().control
        };
        assert_eq!(shown(&About::default()), Control::Choice(vec!["Favorites".into()], 0));
        let about = About { folders: vec![(4, "Work".into()), (9, "\u{2003}Reports".into())], start_folder: 9, ..About::default() };
        let names = vec!["Favorites".to_string(), "Work".into(), "\u{2003}Reports".into()];
        assert_eq!(shown(&about), Control::Choice(names.clone(), 2));
        // One that is gone shows as all of them, which is what the Start Page has then.
        assert_eq!(shown(&About { start_folder: 5, ..about }), Control::Choice(names, 0));
    }

    #[test]
    fn the_tabs_section_says_what_each_key_does_with_a_click() {
        let t = sonari_strings_in(Language::EnUs);
        let told = |set: SonariSettings| {
            let tables: Vec<_> = groups(Pane::Tabs, &set, t, &About::default()).into_iter().flat_map(|g| g.table).collect();
            let of = |keys: &str| tables.iter().find(|(k, _)| k == keys).map(|(_, does)| does.clone());
            [t.keys_ctrl, t.keys_ctrl_shift, t.keys_shift].map(of)
        };
        let set = SonariSettings::default();
        let (tab, active, window) = (Some(t.click_tab.to_string()), Some(t.click_tab_active.to_string()), Some(t.click_window.to_string()));
        assert_eq!(told(set.clone()), [tab.clone(), active.clone(), window.clone()]);
        assert_eq!(told(SonariSettings { new_tab_comes_forward: true, ..set.clone() }), [active, tab, window.clone()], "the other way round");
        assert_eq!(told(SonariSettings { ctrl_click_opens_tab: false, ..set })[2], window, "a window whatever Ctrl does");
    }

    #[test]
    fn search_finds_rows_in_every_section_by_their_words() {
        let t = sonari_strings_in(Language::PtBr);
        let (set, about) = (SonariSettings::default(), About::default());
        let found = search("cookies", &set, t, &about);
        assert!(!found.is_empty());
        assert!(found.iter().all(|g| !g.title.is_empty()), "named after their section");
        assert!(search("", &set, t, &about).is_empty());
        assert!(search("zzzz qqqq", &set, t, &about).is_empty());
        assert!(!search("câmera", &set, t, &about).is_empty());
        // However the updates stand, they are found by their name.
        for (name, update) in stages() {
            let about = About { update, ..About::default() };
            let found = search("atualizações", &set, t, &about);
            assert!(found.iter().flat_map(|g| &g.rows).any(|row| matches!(row.control, Control::Update { .. })), "{name}");
        }
    }
}
