//! What the launcher shows and in which order, as chosen in `Settings -> Launcher`, and the kinds
//! its list of apps is sorted into.

use serde::{Deserialize, Serialize};

use crate::i18n::{SettingsStrings, UiStrings};
use crate::menu_bar::fold_latin_lower;

/// A page of the launcher, with a button beside its search field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LauncherTab {
    /// The apps used most and the files opened last.
    Home,
    Apps,
    Files,
    Actions,
    Clipboard,
}

impl LauncherTab {
    pub const ALL: [Self; 5] = [
        Self::Home,
        Self::Apps,
        Self::Files,
        Self::Actions,
        Self::Clipboard,
    ];

    pub const fn label(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::Home => t.launcher_tab_home,
            Self::Apps => t.launcher_tab_apps,
            Self::Files => t.launcher_tab_files,
            Self::Actions => t.launcher_tab_actions,
            Self::Clipboard => t.launcher_tab_clipboard,
        }
    }

    /// The same, short enough to go under its icon in the launcher's bar.
    pub const fn short_label(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::Clipboard => t.launcher_tab_clipboard_short,
            _ => self.label(t),
        }
    }
}

/// A card of the launcher's side column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LauncherCard {
    /// The time, the date and the week.
    Clock,
    Music,
    /// Wi-Fi, Bluetooth, Do Not Disturb and the appearance.
    Controls,
    /// The next events and the timers running.
    Upcoming,
    /// Volume and brightness.
    Levels,
}

impl LauncherCard {
    pub const ALL: [Self; 5] = [
        Self::Clock,
        Self::Music,
        Self::Controls,
        Self::Upcoming,
        Self::Levels,
    ];

    pub const fn label(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::Clock => t.launcher_card_clock,
            Self::Music => t.launcher_card_music,
            Self::Controls => t.launcher_card_controls,
            Self::Upcoming => t.launcher_card_upcoming,
            Self::Levels => t.launcher_card_levels,
        }
    }
}

/// How large the launcher opens, where the display has the room.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LauncherSize {
    Compact,
    #[default]
    Standard,
    Large,
}

impl LauncherSize {
    pub const ALL: [Self; 3] = [Self::Compact, Self::Standard, Self::Large];

    pub const fn label(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::Compact => t.launcher_size_compact,
            Self::Standard => t.launcher_size_standard,
            Self::Large => t.launcher_size_large,
        }
    }
}

/// What the launcher looks like. The pages are the same in all of them.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LauncherStyle {
    /// The search on top, the tabs, the account and the power button in a bar below.
    #[default]
    Classic,
    /// All of it in one row on top, as in a window's toolbar.
    Bar,
    /// The tabs with their names, the account and the power button in a sidebar.
    Sidebar,
    /// Only the search, in the middle of the display; it grows with what is found.
    Spotlight,
    /// The same, opened on the apps.
    Tahoe,
}

impl LauncherStyle {
    pub const ALL: [Self; 5] = [
        Self::Classic,
        Self::Bar,
        Self::Sidebar,
        Self::Spotlight,
        Self::Tahoe,
    ];

    pub const fn label(self, t: &SettingsStrings) -> &'static str {
        match self {
            Self::Classic => t.launcher_style_classic,
            Self::Bar => t.launcher_style_bar,
            Self::Sidebar => t.launcher_style_sidebar,
            Self::Spotlight => t.launcher_style_spotlight,
            Self::Tahoe => t.launcher_style_tahoe,
        }
    }

    /// Whether it stands by itself in the middle of the display instead of coming out of the Dock.
    /// Its size is its own, and it has no side column, account or power button.
    pub const fn floats(self) -> bool {
        matches!(self, Self::Spotlight | Self::Tahoe)
    }

    /// Whether it is as calm as a window: a section's name opens the rest of it, its tabs are plain
    /// signs, and a long file name keeps its ending.
    pub const fn is_calm(self) -> bool {
        !matches!(self, Self::Classic)
    }
}

/// How many places there are for tabs, and for cards.
pub const LAUNCHER_PLACES: usize = 5;

/// The launcher as chosen in `Settings -> Launcher`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LauncherPreferences {
    pub style: LauncherStyle,
    /// Its tabs in order, empty places left out. The first is what it opens with.
    pub tabs: [Option<LauncherTab>; LAUNCHER_PLACES],
    /// The side column's cards from the top, empty places left out.
    pub cards: [Option<LauncherCard>; LAUNCHER_PLACES],
    /// Whether there is a side column at all.
    pub show_column: bool,
    pub show_most_used: bool,
    pub show_recent_files: bool,
    pub show_power: bool,
    pub size: LauncherSize,
    /// Its glass is blurred as macOS's Spotlight's is: `blur` is not used.
    pub blur_dynamic: bool,
    /// How much what is behind its glass is blurred, `0..=1`.
    pub blur: f32,
    /// Blur the rest of the display around it too.
    pub blur_around: bool,
}

impl Default for LauncherPreferences {
    fn default() -> Self {
        Self {
            style: LauncherStyle::Classic,
            // The clipboard is there for who wants it.
            tabs: [
                Some(LauncherTab::Home),
                Some(LauncherTab::Apps),
                Some(LauncherTab::Files),
                Some(LauncherTab::Actions),
                None,
            ],
            cards: [
                Some(LauncherCard::Clock),
                Some(LauncherCard::Music),
                Some(LauncherCard::Controls),
                None,
                None,
            ],
            show_column: true,
            show_most_used: true,
            show_recent_files: true,
            show_power: true,
            size: LauncherSize::Standard,
            blur_dynamic: true,
            blur: Self::DEFAULT_BLUR,
            blur_around: false,
        }
    }
}

/// Puts `what` in the place `at`; what was there goes where `what` came from.
fn put<T: Copy + PartialEq>(places: &mut [Option<T>], at: usize, what: Option<T>) {
    if at >= places.len() {
        return;
    }
    match places.iter().position(|place| what.is_some() && *place == what) {
        Some(from) => places.swap(from, at),
        None => places[at] = what,
    }
}

/// Keeps each only in the first place it is in.
fn once_each<T: Copy + PartialEq>(places: &mut [Option<T>]) {
    for at in 1..places.len() {
        if places[at].is_some() && places[..at].contains(&places[at]) {
            places[at] = None;
        }
    }
}

impl LauncherPreferences {
    pub const DEFAULT_BLUR: f32 = 0.2;

    /// The same with nothing twice, at least one tab and something on the first page.
    pub fn sanitize(mut self) -> Self {
        once_each(&mut self.tabs);
        once_each(&mut self.cards);
        if self.tabs.iter().all(Option::is_none) {
            self.tabs[0] = Some(LauncherTab::Home);
        }
        if !self.show_most_used && !self.show_recent_files {
            self.show_most_used = true;
        }
        self.blur = if self.blur.is_finite() {
            self.blur.clamp(0.0, 1.0)
        } else {
            Self::DEFAULT_BLUR
        };
        self
    }

    /// The tabs it has, in order.
    pub fn shown_tabs(&self) -> Vec<LauncherTab> {
        self.sanitize().tabs.into_iter().flatten().collect()
    }

    /// Whether `tab` is one of them.
    pub fn has_tab(&self, tab: LauncherTab) -> bool {
        self.tabs.contains(&Some(tab))
    }

    /// The side column's cards, from the top; none without one.
    pub fn shown_cards(&self) -> Vec<LauncherCard> {
        let cards = self.sanitize().cards.into_iter().flatten();
        cards.filter(|_| self.show_column).collect()
    }

    /// Puts `tab` (or nothing) in a place, trading places with one already in another. The last
    /// tab stays.
    pub fn put_tab(&mut self, at: usize, tab: Option<LauncherTab>) {
        let before = self.tabs;
        put(&mut self.tabs, at, tab);
        if self.tabs.iter().all(Option::is_none) {
            self.tabs = before;
        }
    }

    /// Puts `card` (or nothing) in a place, trading places with one already in another.
    pub fn put_card(&mut self, at: usize, card: Option<LauncherCard>) {
        put(&mut self.cards, at, card);
    }

    /// Shows or hides the apps used most; one of the first page's two parts always shows.
    pub fn toggle_most_used(&mut self) {
        self.show_most_used = !self.show_most_used;
        self.show_recent_files |= !self.show_most_used;
    }

    /// Shows or hides the files opened last; one of the first page's two parts always shows.
    pub fn toggle_recent_files(&mut self) {
        self.show_recent_files = !self.show_recent_files;
        self.show_most_used |= !self.show_recent_files;
    }
}

/// What an app is for, as the launcher's list of them is sorted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppKind {
    Create,
    Games,
    Chat,
    Internet,
    Work,
    Tools,
}

/// Names apps are known by, folded (`fold_latin_lower`). Windows tells no kinds of them.
const KNOWN: [(AppKind, &[&str]); 6] = [
    (
        AppKind::Chat,
        &[
            "discord", "legcord", "vesktop", "whatsapp", "telegram", "signal", "slack", "teams",
            "skype", "zoom", "messenger", "teamspeak", "guilded", "element",
        ],
    ),
    (
        AppKind::Create,
        &[
            "photoshop", "illustrator", "premiere", "after effects", "lightroom", "blender", "gimp",
            "krita", "inkscape", "figma", "aseprite", "fl studio", "ableton", "audacity", "reaper",
            "davinci", "resolve", "obs", "paint", "canva", "clip studio", "unity", "unreal",
            "godot", "roblox studio", "gamemaker", "cinema 4d", "maya", "zbrush", "capcut", "coreldraw",
            "affinity", "fotos", "photos", "clipchamp", "beepbox",
        ],
    ),
    (
        AppKind::Games,
        &[
            "steam", "epic games", "xbox", "battle net", "riot", "valorant", "league of legends",
            "minecraft", "roblox", "roblox player", "gog galaxy", "ubisoft", "ea", "ea app",
            "rockstar", "fortnite", "counter strike", "playnite", "retroarch", "solitaire", "hydra",
            "curseforge", "modrinth",
        ],
    ),
    (
        AppKind::Internet,
        &[
            "firefox", "chrome", "brave", "edge", "opera", "vivaldi", "tor browser", "chatgpt",
            "claude", "gemini", "copilot", "qbittorrent", "spotify", "netflix", "youtube", "twitch",
            "deezer", "prime video", "disney", "stremio", "outlook", "thunderbird", "mail", "email",
        ],
    ),
    (
        AppKind::Work,
        &[
            "word", "excel", "powerpoint", "onenote", "access", "publisher", "notion", "obsidian",
            "visual studio code", "visual studio", "cursor", "antigravity", "intellij", "pycharm",
            "android studio", "sublime text", "notepad++", "github desktop", "gitkraken", "docker",
            "docker desktop", "postman", "trello", "acrobat", "libreoffice", "bloco de notas",
            "notepad", "calendar", "calendario", "zed", "windsurf", "rider", "clion", "webstorm",
        ],
    ),
    (
        AppKind::Tools,
        &[
            "calculadora", "calculator", "terminal", "powershell", "cmd", "prompt de comando",
            "command prompt", "explorador de arquivos", "file explorer", "finder", "7 zip", "winrar",
            "configuracoes", "settings", "ajustes", "relogio", "clock", "camera", "sharex",
            "everything", "powertoys", "cpu z", "gpu z", "hwinfo", "msi afterburner", "crystaldiskinfo",
            "rufus", "vlc", "gerenciador de tarefas", "task manager", "activity monitor",
            "monitor de atividade", "painel de controle",
            "control panel", "ferramenta de captura", "snipping tool", "mapa de caracteres",
            "amd software", "nvidia", "logitech g hub", "bitwarden", "1password",
        ],
    ),
];

impl AppKind {
    pub const ALL: [Self; 6] = [
        Self::Create,
        Self::Games,
        Self::Chat,
        Self::Internet,
        Self::Work,
        Self::Tools,
    ];

    pub const fn label(self, t: &UiStrings) -> &'static str {
        match self {
            Self::Create => t.launcher_kind_create,
            Self::Games => t.launcher_kind_games,
            Self::Chat => t.launcher_kind_chat,
            Self::Internet => t.launcher_kind_internet,
            Self::Work => t.launcher_kind_work,
            Self::Tools => t.launcher_kind_tools,
        }
    }

    /// The kind of the app shown as `title` and started by `target`; `None` for one not known.
    pub fn of(title: &str, target: &str) -> Option<Self> {
        let words = |text: &str| -> String {
            let folded = fold_latin_lower(text);
            let spaced = folded.chars().map(|c| if c.is_alphanumeric() || c == '+' { c } else { ' ' });
            let spaced: String = spaced.collect();
            let words: Vec<&str> = spaced.split_whitespace().collect();
            format!(" {} ", words.join(" "))
        };
        let title = words(title);
        // The longest name in it tells: "Roblox Studio" is not "Roblox".
        let known = KNOWN
            .iter()
            .flat_map(|(kind, names)| names.iter().map(move |name| (name.len(), *kind, *name)))
            .filter(|(_, _, name)| title.contains(&format!(" {name} ")))
            .max_by_key(|(len, _, _)| *len)
            .map(|(_, kind, _)| kind);
        // Steam puts its games' shortcuts in a folder of its own.
        let target = target.to_ascii_lowercase();
        let game = || {
            let from_steam = [r"\programs\steam\", r"\steamapps\", "steam://rungameid"];
            from_steam.iter().any(|part| target.contains(part))
        };
        known.or_else(|| game().then_some(Self::Games))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choosing_one_already_shown_trades_places_and_the_last_tab_stays() {
        let mut p = LauncherPreferences::default();
        p.put_tab(0, Some(LauncherTab::Files));
        assert_eq!(p.tabs[0], Some(LauncherTab::Files));
        assert_eq!(p.tabs[2], Some(LauncherTab::Home));
        for at in 0..LAUNCHER_PLACES {
            p.put_tab(at, None);
        }
        assert_eq!(p.shown_tabs(), vec![LauncherTab::Actions]);

        p.put_card(0, None);
        p.put_card(3, Some(LauncherCard::Music));
        assert_eq!(
            p.shown_cards(),
            vec![LauncherCard::Controls, LauncherCard::Music]
        );
        p.show_column = false;
        assert!(p.shown_cards().is_empty());
    }

    #[test]
    fn the_clipboard_is_a_tab_only_for_who_asks_for_it() {
        let mut p = LauncherPreferences::default();
        assert!(!p.has_tab(LauncherTab::Clipboard));
        assert_eq!(p.shown_tabs().len(), LauncherTab::ALL.len() - 1);
        p.put_tab(4, Some(LauncherTab::Clipboard));
        assert_eq!(p.shown_tabs(), LauncherTab::ALL);
    }

    #[test]
    fn one_part_of_the_first_page_always_shows() {
        let mut p = LauncherPreferences::default();
        p.toggle_most_used();
        assert!(!p.show_most_used && p.show_recent_files);
        p.toggle_recent_files();
        assert!(p.show_most_used && !p.show_recent_files);
    }

    #[test]
    fn a_saved_launcher_keeps_its_look_until_another_is_chosen() {
        // Written before there were styles.
        let p: LauncherPreferences = serde_json::from_str(r#"{"size":"large"}"#).unwrap();
        assert_eq!((p.style, p.size), (LauncherStyle::Classic, LauncherSize::Large));
        for style in LauncherStyle::ALL {
            let chosen = LauncherPreferences { style, ..p };
            let saved = serde_json::to_string(&chosen).unwrap();
            assert_eq!(serde_json::from_str::<LauncherPreferences>(&saved).unwrap(), chosen);
            assert_eq!(chosen.sanitize().style, style);
        }
    }

    #[test]
    fn a_config_that_says_too_little_or_too_much_still_opens_something() {
        let p: LauncherPreferences = serde_json::from_str("{}").unwrap();
        assert_eq!(p, LauncherPreferences::default());
        let odd = LauncherPreferences {
            tabs: [None; LAUNCHER_PLACES],
            cards: [Some(LauncherCard::Clock); LAUNCHER_PLACES],
            show_most_used: false,
            show_recent_files: false,
            blur: f32::NAN,
            ..LauncherPreferences::default()
        }
        .sanitize();
        assert_eq!(odd.shown_tabs(), vec![LauncherTab::Home]);
        assert_eq!(odd.shown_cards(), vec![LauncherCard::Clock]);
        assert!(odd.show_most_used && (0.0..=1.0).contains(&odd.blur));
    }

    #[test]
    fn apps_are_sorted_by_the_names_they_are_known_by() {
        for (title, kind) in [
            ("Roblox Studio", Some(AppKind::Create)),
            ("Roblox Player", Some(AppKind::Games)),
            ("Visual Studio Code", Some(AppKind::Work)),
            ("Configurações", Some(AppKind::Tools)),
            ("Discord", Some(AppKind::Chat)),
            ("Mozilla Firefox", Some(AppKind::Internet)),
            ("Steamroller 3000", None),
        ] {
            assert_eq!(AppKind::of(title, r"C:\a.lnk"), kind, "{title}");
        }
        let game = r"C:\Start Menu\Programs\Steam\Some Game.url";
        assert_eq!(AppKind::of("Some Game", game), Some(AppKind::Games));
    }
}
