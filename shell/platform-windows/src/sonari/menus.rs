//! Sonari's menus, as Safari has them: a tab's, the page menu at the start of the Smart Search
//! field, Share, New Tab's, the sidebar's rows and the settings' pop-ups. They are Mako's glass
//! menus; what is chosen comes back as an [`Action`].

use super::downloads_view::Part;
use super::favorites::FavAction;
use super::left::Reopens;
use super::{media, media_menu};
use super::picture::Want;
use super::tab_groups::{GroupAction, Places};
use super::Command;
use super::translate_ui::{TranslateAct, TranslateNow};
use super::web_apps::AppAct;
use super::web::{MenuTarget, PageMenuItem, TargetKind};
use shell_core::i18n::fill;
use shell_core::sonari::Tab;
use shell_core::sonari::reader::{READER_ZOOM, ReaderFont, ReaderTheme};
use shell_core::sonari::settings::ZOOM_STEPS;
use shell_core::sonari::downloads::{Download, DownloadState};
use shell_core::sonari::settings::{Permission, PermissionKind, UserAgent};
use shell_core::sonari::web_apps::WebApp;
use shell_core::{Appearance, DockTheme, DockThemeMode, ScreenRect, SonariStrings, sonari::is_own_page};
use shell_ui::{AnchorPlacement, GlassMenuEntry, GlassMenuIcon, WebIcon};

/// What a menu item does.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Action {
    /// Something about the Tab Groups.
    Groups(GroupAction),
    /// Something about an extension.
    Extension(super::extension_buttons::ExtAction),
    NewTab,
    NewWindow,
    NewPrivateWindow,
    /// A window of the profile of this id.
    ProfileWindow(String),
    ManageProfiles,
    /// This window gives its place to one of that profile.
    SwitchProfile(String),
    ReopenTab,
    Reload(u64),
    Duplicate(u64),
    Pin(u64, bool),
    /// Takes the tab out of its stack (Drops).
    Unstack(u64),
    MoveToNewWindow(u64),
    /// The other windows' tabs come to this one.
    MergeWindows,
    Mute(u64, bool),
    CopyLink(u64),
    CloseTab(u64),
    CloseOthers(u64),
    CloseRight(u64),
    ShowAllTabs,
    /// Something done to a file of the Downloads, by its number.
    Download(u64, Part),
    /// The zoom of the page, or of the Reader in it, in hundredths.
    ZoomTo(u16),
    /// What a key does too.
    Run(Command),
    /// The Reader's paper and its letters.
    ReadOn(ReaderTheme),
    ReadIn(ReaderFont),
    /// What the site in front may do, and what was kept off the pages.
    SiteSettings,
    PrivacyReport,
    /// What the site of the panel that is open may do of one kind.
    SitePermission(PermissionKind, Permission),
    Settings,
    ToggleSidebar,
    ToggleFavoritesBar,
    ToggleStatusBar,
    /// The site in front let load trackers, or not.
    TrackersHere,
    ClearHistory,
    /// Clear the history from a time on (seconds since 1970).
    ClearHistorySince(i64),
    /// Something done to the Start Page's widgets.
    Widgets(super::widgets::panel::Command),
    ToggleFavorite,
    AddToReadingList,
    EmailLink,
    /// An address of a page's (a picture's) by e-mail.
    EmailAddress(String),
    /// The picture at this address of the page's, looked up with Google Lens or put on the
    /// desktop.
    UsePicture(String, Want),
    Open { url: String, new_tab: bool },
    /// Something done to a favorite, or to all of them.
    Favorite(FavAction),
    /// Something done to a line of a list of the settings, known by its id.
    Line(super::prefs_work::LineAct, String),
    /// A choice of a pop-up of the settings, by its place there.
    Pref(super::prefs::Key, usize),
    /// A folder of Favorites for the profile being made, by its place in the menu.
    SheetFolder(usize),
    /// Whose login the app being made uses, by its place in the menu.
    SheetLogin(usize),
    ShowFavorites,
    RemoveReading(usize),
    MarkRead(usize),
    RemoveVisit(String),
    /// An item of the page's own context menu.
    PageCommand(i32),
    /// The Web Inspector, opened on what is at this point of the page, in pixels.
    Inspect(i32, i32),
    /// An item of a menu of the Web Inspector's, by its number there.
    InspectorItem(i64),
    /// What was kept of every page to load it faster goes.
    EmptyCaches,
    /// The engine's own developer tools, for what the Web Inspector does not show yet.
    EngineTools,
    /// The viewport of the page in front.
    Viewport(super::responsive::Change),
    /// What sites are told the browser is.
    SayItIs(UserAgent),
    /// From a page's context menu: an address in a new tab (in the back, as Safari's), in a new
    /// window, kept for later, or copied; words searched; a page's source shown.
    OpenLinkInTab(String),
    OpenLinkInWindow(String),
    ReadLater { url: String, title: String },
    CopyText(String),
    SearchFor(String),
    ViewSource(String),
    /// An option of a page's `<select>`, by its index there.
    PickOption(i32),
    /// Back, Forward and Reload of the page under the pointer.
    PageBack,
    PageForward,
    PageReload,
    /// Start again, as the new version that is ready.
    RestartToUpdate,
    /// Something done to a film or sound of a tab's page.
    Media(u64, media::Spot, media::Act),
    /// Something of the sites that are apps.
    App(AppAct),
    /// Something about the language of the page in front.
    Translate(TranslateAct),
}

/// A menu waiting to be shown once the window is free (outside the message being handled).
pub(super) struct PendingMenu {
    pub anchor: (f32, f32),
    pub placement: AnchorPlacement,
    pub entries: Vec<GlassMenuEntry>,
    pub actions: Vec<(u32, Action)>,
    /// Where it goes on the screen, when `anchor` is not in this window.
    pub elsewhere: Option<Elsewhere>,
}

/// A point of the screen that a menu hangs from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Elsewhere {
    pub anchor: (i32, i32),
    /// The display it is on, and that one's scale.
    pub display: ScreenRect,
    pub scale: f32,
    /// It is over another window of Sonari's.
    pub apart: bool,
}

impl PendingMenu {
    pub(super) fn at(self, elsewhere: Elsewhere) -> Self {
        Self { elsewhere: Some(elsewhere), ..self }
    }

    pub(super) fn resolve(&self, id: u32) -> Option<Action> {
        self.actions
            .iter()
            .find(|(n, _)| *n == id)
            .map(|(_, a)| a.clone())
    }
}

#[derive(Default)]
pub(super) struct Builder {
    next: u32,
    pub actions: Vec<(u32, Action)>,
    pub entries: Vec<GlassMenuEntry>,
}

impl Builder {
    pub(super) fn item(&mut self, label: &str, icon: impl Into<GlassMenuIcon>, shortcut: Option<&str>, action: Action) -> &mut Self {
        self.item_with(label, icon, shortcut, action, false, true)
    }

    pub(super) fn item_with(
        &mut self,
        label: &str,
        icon: impl Into<GlassMenuIcon>,
        shortcut: Option<&str>,
        action: Action,
        checked: bool,
        enabled: bool,
    ) -> &mut Self {
        self.next += 1;
        self.actions.push((self.next, action));
        self.entries.push(GlassMenuEntry::Item {
            id: self.next,
            label: label.to_string(),
            icon: icon.into(),
            shortcut_text: shortcut.map(str::to_string),
            checked,
            destructive: false,
            enabled,
        });
        self
    }

    /// A submenu made by `fill`; nothing when it adds no items.
    pub(super) fn submenu(&mut self, label: &str, icon: impl Into<GlassMenuIcon>, fill: impl FnOnce(&mut Self)) -> &mut Self {
        let outer = std::mem::take(&mut self.entries);
        fill(self);
        let items = std::mem::replace(&mut self.entries, outer);
        if !items.is_empty() {
            self.entries.push(GlassMenuEntry::Submenu {
                label: label.to_string(),
                icon: icon.into(),
                items,
            });
        }
        self
    }

    /// A small heading over the rows that come.
    pub(super) fn section(&mut self, label: &str) -> &mut Self {
        self.entries.push(GlassMenuEntry::section(label));
        self
    }

    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub(super) fn separator(&mut self) -> &mut Self {
        if !matches!(self.entries.last(), None | Some(GlassMenuEntry::Separator)) {
            self.entries.push(GlassMenuEntry::Separator);
        }
        self
    }

    pub(super) fn pending(self, anchor: (f32, f32), placement: AnchorPlacement) -> PendingMenu {
        PendingMenu {
            anchor,
            placement,
            entries: self.entries,
            actions: self.actions,
            elsewhere: None,
        }
    }
}

/// When Clear History is chosen: now, and where the user's day began, in seconds since 1970.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Today {
    pub now: i64,
    pub began: i64,
}

/// Clear History's choices, as Safari offers them: the last hour, today, today and yesterday, or
/// all of it.
pub(super) fn clear_history_menu(t: &SonariStrings, today: Today) -> Builder {
    let mut b = Builder::default();
    clear_history(&mut b, t, today);
    b
}

fn clear_history(b: &mut Builder, t: &SonariStrings, today: Today) {
    b.item(t.history_clear_hour, WebIcon::Clock, None, Action::ClearHistorySince(today.now - 3600))
        .item(t.history_today, WebIcon::Clock, None, Action::ClearHistorySince(today.began))
        .item(t.history_clear_two_days, WebIcon::Clock, None, Action::ClearHistorySince(today.began - 86_400))
        .separator()
        .item(t.history_clear_all, WebIcon::Trash, None, Action::ClearHistory);
}

/// How the page in front stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Page {
    /// One of Sonari's own, which none of what is done to a page is for.
    #[default]
    Own,
    /// There is no article in it.
    Plain,
    Can,
    /// It is being read.
    Open,
}

/// What the page's menu shows of the page and of the window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct PageNow {
    pub page: Page,
    pub paper: ReaderTheme,
    pub letters: ReaderFont,
    /// The Reader's zoom in it, the page's out of it, in hundredths.
    pub zoom: i32,
    pub favorite: bool,
    /// It is in the Reading List.
    pub kept: bool,
    /// What keeping ads and trackers off this site is called, and whether they are; none where
    /// they are kept off no site.
    pub block: Option<(&'static str, bool)>,
    pub sidebar: bool,
    pub favorites_bar: bool,
    pub status_bar: bool,
    /// The tools for who makes pages are on.
    pub develop: bool,
    /// The Web Inspector is on the page, and what sites are told the browser is.
    pub inspected: bool,
    /// Its Timelines are recording.
    pub recorded: bool,
    /// It is in Responsive Design Mode.
    pub responsive: bool,
    pub agent: UserAgent,
    /// A new version of Sonari is ready.
    pub update: bool,
    pub today: Today,
    /// How it stands with being read in another language; none for one of Sonari's own.
    pub translate: Option<TranslateNow>,
}

/// The menu of the button at the start of the Smart Search field. What most people do to a page is in
/// it, as in Safari's; what is done now and then waits in its last submenu, with what is the window's.
/// One of Sonari's own pages has only the window's. `film` is the film or
/// sound the page is most about.
pub(super) fn page_menu(t: &'static SonariStrings, now: &PageNow, film: Option<&media_menu::Subject>, apps: &Option<Vec<WebApp>>) -> Builder {
    let mut b = Builder::default();
    if now.update {
        b.item(t.update_menu, WebIcon::Reload, None, Action::RestartToUpdate).separator();
    }
    let reader = |b: &mut Builder, words: &str| {
        b.item(words, WebIcon::Reader, Some("Ctrl+Shift+R"), Action::Run(Command::Reader)).separator();
    };
    match now.page {
        Page::Own => window_lines(&mut b, t, now),
        Page::Open => {
            reader(&mut b, t.reader_hide);
            b.submenu(t.reader_theme, WebIcon::Contrast, |b| {
                for theme in ReaderTheme::ALL {
                    let name = match theme {
                        ReaderTheme::White => t.reader_white,
                        ReaderTheme::Sepia => t.reader_sepia,
                        ReaderTheme::Gray => t.reader_gray,
                        ReaderTheme::Night => t.reader_night,
                    };
                    b.item_with(name, GlassMenuIcon::None, None, Action::ReadOn(theme), theme == now.paper, true);
                }
            })
            .submenu(t.reader_font, WebIcon::Letters, |b| {
                for font in ReaderFont::ALL {
                    b.item_with(font.name(), GlassMenuIcon::None, None, Action::ReadIn(font), font == now.letters, true);
                }
            });
            zooms(&mut b, t, now);
            b.separator().item(t.reader_find, WebIcon::Find, Some("Ctrl+F"), Action::Run(Command::Find));
            translation(&mut b, t, now);
        }
        Page::Plain | Page::Can => {
            if now.page == Page::Can {
                reader(&mut b, t.reader_show);
            }
            if let Some(film) = film {
                media_menu::beside(&mut b, t, film);
                b.separator();
            }
            zooms(&mut b, t, now);
            let (star, words) = if now.favorite { (WebIcon::StarFull, t.menu_remove_favorite) } else { (WebIcon::Star, t.menu_add_favorite) };
            b.item(t.reader_find, WebIcon::Find, Some("Ctrl+F"), Action::Run(Command::Find));
            translation(&mut b, t, now);
            b.separator()
                .item(words, star, Some("Ctrl+D"), Action::ToggleFavorite)
                .item_with(t.menu_add_reading_list, WebIcon::Glasses, Some("Ctrl+Shift+D"), Action::AddToReadingList, false, !now.kept)
                .separator();
            if let Some((words, on)) = now.block {
                b.item_with(words, WebIcon::Shield, None, Action::TrackersHere, on, true);
            }
            b.item(t.reader_site, WebIcon::Gear, None, Action::SiteSettings).separator();
            develop(&mut b, t, now);
            b.submenu(t.reader_more, WebIcon::More, |b| {
                b.item(t.menu_print, WebIcon::Print, Some("Ctrl+P"), Action::Run(Command::Print))
                    .item(t.menu_save_as, WebIcon::Save, Some("Ctrl+S"), Action::Run(Command::SaveAs));
                if let Some(apps) = apps {
                    app_rows(b, t, apps);
                }
                b.separator();
                window_lines(b, t, now);
            });
        }
    }
    b
}

/// The zooms there are, the one it has ticked.
fn zooms(b: &mut Builder, t: &SonariStrings, now: &PageNow) {
    let steps: Vec<u16> = match now.page {
        Page::Open => READER_ZOOM.iter().map(|step| step.0).collect(),
        _ => ZOOM_STEPS.iter().map(|zoom| (zoom * 100.0).round() as u16).collect(),
    };
    b.submenu(&fill(t.reader_zoom, &[&now.zoom]), WebIcon::Zoom, |b| {
        for percent in steps {
            let keys = (percent == 100).then_some("Ctrl+0");
            b.item_with(&format!("{percent}%"), GlassMenuIcon::None, keys, Action::ZoomTo(percent), i32::from(percent) == now.zoom, true);
        }
    });
}

/// The page in another language, or as it was.
fn translation(b: &mut Builder, t: &'static SonariStrings, now: &PageNow) {
    if let Some(translate) = &now.translate {
        translate.first_line(b, t, true);
    }
}

/// How much of the history goes, beside its line. The dots would say that it asks something more.
fn clear_history_line(b: &mut Builder, t: &SonariStrings, now: &PageNow) {
    let words = t.menu_clear_history.trim_end_matches(['…', '\u{a0}', ' ']);
    b.submenu(words, WebIcon::Trash, |b| clear_history(b, t, now.today));
}

/// What is the window's own.
fn window_lines(b: &mut Builder, t: &SonariStrings, now: &PageNow) {
    b.item(if now.sidebar { t.menu_hide_sidebar } else { t.menu_show_sidebar }, WebIcon::SideBar, Some("Ctrl+Shift+L"), Action::ToggleSidebar)
        .item(if now.favorites_bar { t.menu_hide_favorites_bar } else { t.menu_show_favorites_bar }, WebIcon::TopBar, Some("Ctrl+Shift+B"), Action::ToggleFavoritesBar)
        .item(if now.status_bar { t.menu_hide_status_bar } else { t.menu_show_status_bar }, WebIcon::FootBar, Some("Ctrl+/"), Action::ToggleStatusBar)
        .separator()
        .item(t.fav_show_all, WebIcon::Book, Some("Ctrl+Shift+O"), Action::ShowFavorites)
        .item(t.menu_show_downloads, WebIcon::Down, Some("Ctrl+J"), Action::Run(Command::ShowDownloads));
    b.item(t.privacy_report_menu, WebIcon::Report, None, Action::PrivacyReport);
    clear_history_line(b, t, now);
    b.separator();
    if now.page == Page::Own {
        develop(b, t, now);
    }
    b.item(t.menu_settings, WebIcon::Gear, Some("Ctrl+,"), Action::Settings)
        .item(t.menu_extensions, WebIcon::Puzzle, None, Action::Extension(super::extension_buttons::ExtAction::All));
}

/// Safari's Develop menu, once it is turned on in the settings: what is for who makes sites.
fn develop(b: &mut Builder, t: &SonariStrings, now: &PageNow) {
    if now.develop {
        b.submenu(t.menu_develop, WebIcon::Code, |b| develop_lines(b, t, now));
    }
}

fn develop_lines(b: &mut Builder, t: &SonariStrings, now: &PageNow) {
    b.submenu(t.user_agent, WebIcon::Windows, |b| {
        for agent in UserAgent::ALL {
            let name = agent.name().unwrap_or(if agent == UserAgent::Engine { t.ua_engine } else { t.ua_default });
            b.item_with(name, GlassMenuIcon::None, None, Action::SayItIs(agent), agent == now.agent, true);
        }
    });
    if now.page != Page::Own {
        let words = if now.responsive { t.menu_responsive_exit } else { t.menu_responsive_enter };
        b.item(words, WebIcon::Devices, Some("Ctrl+Shift+M"), Action::Run(Command::Responsive));
    }
    b.separator().item(t.menu_empty_caches, WebIcon::Layers, None, Action::EmptyCaches);
    // There is nothing to look into in a page of Sonari's own.
    if now.page != Page::Own {
        let inspector = if now.inspected { t.menu_close_inspector } else { t.menu_web_inspector };
        let record = if now.recorded { t.menu_record_stop } else { t.menu_record_start };
        b.separator()
            .item(inspector, WebIcon::Code, Some("Ctrl+Shift+I"), Action::Run(Command::WebInspector))
            .item(t.menu_console, WebIcon::Console, Some("Ctrl+Shift+J"), Action::Run(Command::Console))
            .item(t.ctx_view_source, WebIcon::Document, Some("Ctrl+U"), Action::Run(Command::PageSource))
            .item(t.menu_page_resources, WebIcon::Folder, None, Action::Run(Command::PageResources))
            .separator()
            .item(record, WebIcon::Record, None, Action::Run(Command::RecordTimeline))
            .item(t.menu_pick_element, WebIcon::Find, Some("Ctrl+Shift+C"), Action::Run(Command::PickElement))
            .separator()
            .item(t.menu_engine_tools, WebIcon::Sliders, None, Action::EngineTools);
    }
}

/// What there is around a tab, for what its menu offers.
#[derive(Clone, Debug, Default)]
pub(super) struct Around {
    /// Tabs that Close Other Tabs closes, and those after it.
    pub(super) others: bool,
    pub(super) right: bool,
    /// It is in a stack (Drops).
    pub(super) stacked: bool,
    /// Its window has more tabs, and there are more windows like it.
    pub(super) can_leave: bool,
    pub(super) can_merge: bool,
    /// The Tab Groups it can go to.
    pub(super) places: Places,
    /// The film or sound its page is most about.
    pub(super) film: Option<media_menu::Subject>,
}

/// A tab's menu (a right click on it).
pub(super) fn tab_menu(t: &SonariStrings, tab: &Tab, around: &Around) -> Builder {
    let mut b = Builder::default();
    let id = tab.id;
    b.item(t.menu_new_tab, WebIcon::NewTab, Some("Ctrl+T"), Action::NewTab)
        .separator()
        .item(t.menu_reload, WebIcon::Reload, Some("Ctrl+R"), Action::Reload(id))
        .item(t.menu_duplicate, WebIcon::Duplicate, None, Action::Duplicate(id));
    if tab.pinned {
        b.item(t.menu_unpin, WebIcon::Unpin, None, Action::Pin(id, false));
    } else {
        b.item(t.menu_pin, WebIcon::Pin, None, Action::Pin(id, true));
    }
    if around.stacked {
        b.item(t.menu_unstack, WebIcon::Layers, None, Action::Unstack(id));
    }
    if tab.playing_audio || tab.muted {
        let label = if tab.muted { t.menu_unmute } else { t.menu_mute };
        b.item(label, if tab.muted { WebIcon::Sound } else { WebIcon::Mute }, None, Action::Mute(id, !tab.muted));
    }
    if let Some(film) = &around.film {
        media_menu::beside(&mut b, t, film);
    }
    b.item_with(t.menu_copy_link, WebIcon::Link, None, Action::CopyLink(id), false, !is_own_page(&tab.url))
        .separator()
        .item(t.menu_close_tab, WebIcon::Close, Some("Ctrl+W"), Action::CloseTab(id))
        .item_with(t.menu_close_others, WebIcon::Close, None, Action::CloseOthers(id), false, around.others)
        .item_with(t.menu_close_right, WebIcon::Close, None, Action::CloseRight(id), false, around.right)
        .separator();
    around.places.add_to(&mut b, t, id);
    b.item_with(t.menu_tab_to_window, WebIcon::ToWindow, None, Action::MoveToNewWindow(id), false, around.can_leave)
        .item_with(t.menu_merge_windows, WebIcon::Windows, None, Action::MergeWindows, false, around.can_merge)
        .separator()
        .item(t.menu_show_all_tabs, WebIcon::Overview, Some("Ctrl+Shift+\\"), Action::ShowAllTabs)
        .item(t.fav_add_tabs, WebIcon::TabsAdd, None, Action::Favorite(FavAction::AddTabs));
    b
}

/// What Sonari's menus are drawn with: as light or as dark as its window, whatever Mako's own glass
/// is fixed to, and dynamic where that is.
pub(super) fn theme(appearance: Appearance, dark: bool) -> DockTheme {
    let mode = match (appearance.glass_mode(dark).is_dynamic(), dark) {
        (false, false) => DockThemeMode::Light,
        (false, true) => DockThemeMode::Dark,
        (true, false) => DockThemeMode::DynamicLight,
        (true, true) => DockThemeMode::DynamicDark,
    };
    let theme = DockTheme::from_mode(mode).with_appearance(appearance, dark).with_mode(mode);
    let level = if dark { super::night::tone(theme.tint_level, mode.default_tint_level()) } else { theme.tint_level };
    theme.with_tint_level(Some(level))
}

/// The page's context menu, as the engine offers it, in Sonari's glass.
/// The page's context menu, as Safari's: for a link, a picture, a sound or film, words chosen, a
/// field, or the page itself. Sonari does what it can itself (new tabs, searching, copying an
/// address); the rest is the engine's own command for it, when it offers one.
pub(super) fn page_context_menu(t: &'static SonariStrings, target: &MenuTarget, items: &[PageMenuItem], engine: &str, develop: bool, history: (bool, bool)) -> Builder {
    let mut b = Builder::default();
    // The engine's item `name`, wherever it sits in its menu.
    fn find<'a>(items: &'a [PageMenuItem], name: &str) -> Option<&'a PageMenuItem> {
        items.iter().find_map(|i| if i.name == name { Some(i) } else { find(&i.children, name) })
    }
    let engine_item = |b: &mut Builder, label: &str, name: &str| {
        let icon = match name {
            "undo" => WebIcon::Undo.into(),
            "redo" => WebIcon::Redo.into(),
            "cut" => WebIcon::Cut.into(),
            "copy" => WebIcon::Copy.into(),
            "paste" | "pasteAndMatchStyle" => WebIcon::Paste.into(),
            "selectAll" => WebIcon::SelectAll.into(),
            "emoji" => WebIcon::Emoji.into(),
            "saveAs" | "saveLinkAs" | "saveImageAs" | "saveMediaAs" => WebIcon::Save.into(),
            "copyImage" => WebIcon::Picture.into(),
            "pictureInPicture" => WebIcon::PictureInPicture.into(),
            "loop" => WebIcon::Repeat.into(),
            "showAllControls" => WebIcon::Sliders.into(),
            "print" => WebIcon::Print.into(),
            _ => GlassMenuIcon::None,
        };
        if let Some(item) = find(items, name) {
            let shortcut = (!item.shortcut.is_empty()).then_some(item.shortcut.as_str());
            b.item_with(label, icon, shortcut, Action::PageCommand(item.command), item.checked, item.enabled);
        }
    };
    if target.editable {
        // What the engine puts before its editing items: a misspelt word's suggestions and
        // Add to Dictionary, in its own words.
        const EDITING: [&str; 8] = ["emoji", "undo", "redo", "cut", "copy", "paste", "pasteAndMatchStyle", "selectAll"];
        for item in items.iter().take_while(|i| !EDITING.contains(&i.name.as_str())) {
            if item.separator {
                b.separator();
            } else if !item.label.is_empty() && item.children.is_empty() {
                b.item_with(&item.label, GlassMenuIcon::None, None, Action::PageCommand(item.command), item.checked, item.enabled);
            }
        }
        b.separator();
        engine_item(&mut b, t.ctx_undo, "undo");
        engine_item(&mut b, t.ctx_redo, "redo");
        b.separator();
        engine_item(&mut b, t.ctx_cut, "cut");
        engine_item(&mut b, t.ctx_copy, "copy");
        engine_item(&mut b, t.ctx_paste, "paste");
        engine_item(&mut b, t.ctx_paste_plain, "pasteAndMatchStyle");
        engine_item(&mut b, t.ctx_select_all, "selectAll");
        b.separator();
        engine_item(&mut b, t.ctx_emoji, "emoji");
        b.separator();
    }
    if let Some(link) = &target.link {
        b.item(t.ctx_open_link_tab, WebIcon::NewTab, None, Action::OpenLinkInTab(link.clone()))
            .item(t.ctx_open_link_window, WebIcon::ToWindow, None, Action::OpenLinkInWindow(link.clone()))
            .separator();
        engine_item(&mut b, t.ctx_download_link, "saveLinkAs");
        b.item(t.ctx_read_later, WebIcon::Glasses, None, Action::ReadLater { url: link.clone(), title: target.link_text.clone() })
            .item(t.fav_add_link, WebIcon::BookAdd, None, Action::Favorite(FavAction::AddLink { url: link.clone(), title: target.link_text.clone() }))
            .item(t.menu_copy_link, WebIcon::Link, None, Action::CopyText(link.clone()))
            .separator();
    }
    let covered = target.film.as_ref().is_some_and(|film| film.found.media.covered);
    if let Some(film) = &target.film {
        if covered {
            media_menu::beside(&mut b, t, film);
        } else {
            media_menu::lines(&mut b, t, film, |b| engine_item(b, t.ctx_save_media, "saveMediaAs"));
        }
        b.separator();
    }
    let source = target.source.as_ref();
    // An address that says something outside this page (not a `data:` or a `blob:` one).
    let hosted = source.filter(|s| s.starts_with("http"));
    match target.kind {
        TargetKind::Image => {
            if let Some(source) = source {
                b.item(t.ctx_open_image_tab, WebIcon::NewTab, None, Action::OpenLinkInTab(source.clone()));
            }
            engine_item(&mut b, t.ctx_save_image, "saveImageAs");
            engine_item(&mut b, t.ctx_copy_image, "copyImage");
            if let Some(source) = source {
                b.item(t.ctx_copy_image_address, WebIcon::Link, None, Action::CopyText(source.clone()));
            }
            if let Some(source) = hosted {
                b.item(t.ctx_email_image, WebIcon::Mail, None, Action::EmailAddress(source.clone()));
            }
            if let Some(source) = source {
                b.separator()
                    .item(t.ctx_lens, WebIcon::Lens, None, Action::UsePicture(source.clone(), Want::Lens))
                    .separator()
                    .item(t.ctx_desktop_image, WebIcon::Desktop, None, Action::UsePicture(source.clone(), Want::Background));
            }
            b.separator();
        }
        // One the page could not be asked about: what the engine can do itself.
        TargetKind::Media if target.film.is_none() => {
            engine_item(&mut b, t.ctx_loop, "loop");
            engine_item(&mut b, t.ctx_show_controls, "showAllControls");
            engine_item(&mut b, t.ctx_pip, "pictureInPicture");
            b.separator();
            engine_item(&mut b, t.ctx_save_media, "saveMediaAs");
            if let Some(source) = hosted {
                b.item(t.ctx_copy_media_address, WebIcon::Link, None, Action::CopyText(source.clone()));
            }
            b.separator();
        }
        _ => {}
    }
    if let Some(words) = target.selection.as_ref().filter(|w| !w.trim().is_empty()) {
        if !target.editable {
            engine_item(&mut b, t.ctx_copy, "copy");
        }
        let line = words.split_whitespace().collect::<Vec<_>>().join(" ");
        let shown = if line.chars().count() > 24 { format!("{}…", line.chars().take(24).collect::<String>()) } else { line.clone() };
        b.item(&fill(t.ctx_search_with, &[&engine, &shown]), WebIcon::Lens, None, Action::SearchFor(line))
            .separator();
    }
    // The page itself, when the click was on nothing else of it.
    let plain = target.link.is_none() && target.selection.is_none() && !target.editable && target.kind == TargetKind::Page && (covered || target.film.is_none());
    if plain {
        b.item_with(t.ctx_back, WebIcon::Back, Some("Alt+←"), Action::PageBack, false, history.0)
            .item_with(t.ctx_forward, WebIcon::Forward, Some("Alt+→"), Action::PageForward, false, history.1)
            .item(t.ctx_reload, WebIcon::Reload, Some("Ctrl+R"), Action::PageReload)
            .separator();
        if let Some(now) = &target.translate {
            now.first_line(&mut b, t, false);
            b.separator();
        }
        engine_item(&mut b, t.ctx_save_page, "saveAs");
        engine_item(&mut b, t.menu_print, "print");
        b.separator();
        if !target.page.is_empty() {
            b.item(t.ctx_view_source, WebIcon::Code, Some("Ctrl+U"), Action::ViewSource(target.page.clone()));
        }
    }
    // Extensions' own items (an ad blocker's Block Element), under each one's name.
    b.separator();
    for item in items.iter().filter(|i| i.name == "extension" && !i.label.is_empty()) {
        if item.children.is_empty() {
            b.item_with(&item.label, GlassMenuIcon::None, None, Action::PageCommand(item.command), item.checked, item.enabled);
        } else {
            b.submenu(&item.label, GlassMenuIcon::None, |b| {
                for child in item.children.iter().filter(|c| !c.label.is_empty() || c.separator) {
                    if child.separator {
                        b.separator();
                    } else {
                        b.item_with(&child.label, GlassMenuIcon::None, None, Action::PageCommand(child.command), child.checked, child.enabled);
                    }
                }
            });
        }
    }
    if develop {
        b.separator();
        b.item(t.ctx_inspect, WebIcon::Find, None, Action::Inspect(target.at.0, target.at.1));
    }
    // No doubled lines, none first or last.
    let mut tidy: Vec<GlassMenuEntry> = Vec::with_capacity(b.entries.len());
    for entry in b.entries.drain(..) {
        let line = matches!(entry, GlassMenuEntry::Separator);
        if line && (tidy.is_empty() || matches!(tidy.last(), Some(GlassMenuEntry::Separator))) {
            continue;
        }
        tidy.push(entry);
    }
    while matches!(tidy.last(), Some(GlassMenuEntry::Separator)) {
        tidy.pop();
    }
    b.entries = tidy;
    b
}

/// The menu of a field of Sonari's own, or of what is selected in it: its editing, and no more.
pub(super) fn own_field_menu(t: &SonariStrings, target: &MenuTarget, items: &[PageMenuItem]) -> Builder {
    let mut b = Builder::default();
    let rows: &[(&str, &str, WebIcon)] = if target.editable {
        &[
            (t.ctx_undo, "undo", WebIcon::Undo),
            (t.ctx_redo, "redo", WebIcon::Redo),
            ("", "", WebIcon::Undo),
            (t.ctx_cut, "cut", WebIcon::Cut),
            (t.ctx_copy, "copy", WebIcon::Copy),
            (t.ctx_paste, "paste", WebIcon::Paste),
            (t.ctx_select_all, "selectAll", WebIcon::SelectAll),
        ]
    } else if target.selection.is_some() {
        &[(t.ctx_copy, "copy", WebIcon::Copy)]
    } else {
        &[]
    };
    for (label, name, icon) in rows {
        if name.is_empty() {
            b.separator();
        } else if let Some(item) = items.iter().find(|item| item.name == *name) {
            let keys = (!item.shortcut.is_empty()).then_some(item.shortcut.as_str());
            b.item_with(label, *icon, keys, Action::PageCommand(item.command), false, item.enabled);
        }
    }
    b
}

/// A row of a page's `<select>` list: an option (with its index there), a group's name, or a line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SelectRow {
    Option { label: String, index: i32, enabled: bool },
    Group(String),
    Line,
}

/// A page's `<select>` list, its chosen option ticked, as a menu of Sonari's own.
pub(super) fn select_menu(rows: &[SelectRow], chosen: i32) -> Builder {
    let mut b = Builder::default();
    for row in rows {
        match row {
            SelectRow::Option { label, index, enabled } => {
                let label = if label.trim().is_empty() { "\u{00A0}" } else { label.as_str() };
                b.item_with(label, GlassMenuIcon::None, None, Action::PickOption(*index), *index == chosen, *enabled);
            }
            SelectRow::Group(label) => b.entries.push(GlassMenuEntry::section(label.clone())),
            SelectRow::Line => {
                b.separator();
            }
        }
    }
    b
}

/// The menu of an app, on its bar: what is done to its page, and to it.
pub(super) fn app_menu(t: &'static SonariStrings, app: &WebApp, now: &PageNow, film: Option<&media_menu::Subject>) -> Builder {
    let mut b = Builder::default();
    let act = Action::App;
    b.item(t.menu_reload, WebIcon::Reload, Some("Ctrl+R"), Action::PageReload).item(t.app_home, WebIcon::Desktop, Some("Alt+Home"), act(AppAct::Home)).separator();
    for shortcut in &app.shortcuts {
        b.item(&shortcut.name, GlassMenuIcon::None, None, act(AppAct::At(shortcut.url.clone())));
    }
    b.separator();
    if matches!(now.page, Page::Can | Page::Open) {
        let words = if now.page == Page::Open { t.reader_hide } else { t.reader_show };
        b.item(words, WebIcon::Reader, Some("Ctrl+Shift+R"), Action::Run(Command::Reader));
    }
    if let Some(film) = film {
        media_menu::beside(&mut b, t, film);
        b.separator();
    }
    zooms(&mut b, t, now);
    b.item(t.reader_find, WebIcon::Find, Some("Ctrl+F"), Action::Run(Command::Find)).item(t.menu_print, WebIcon::Print, Some("Ctrl+P"), Action::Run(Command::Print));
    translation(&mut b, t, now);
    if let Some((words, on)) = now.block {
        b.item_with(words, WebIcon::Shield, None, Action::TrackersHere, on, true);
    }
    b.item(t.reader_site, WebIcon::Sliders, None, Action::SiteSettings)
        .separator()
        .item(t.app_in_sonari, WebIcon::Open, None, act(AppAct::InSonari))
        .item(t.app_to_tab, WebIcon::TabsAdd, None, act(AppAct::ToTab))
        .separator()
        .item_with(t.app_on_top, WebIcon::Pin, None, act(AppAct::OnTop(!app.on_top)), app.on_top, true)
        .submenu(t.app_this, WebIcon::Gear, |b| {
            b.item_with(t.app_goes_on, WebIcon::Play, None, act(AppAct::GoesOn(!app.goes_on)), app.goes_on, true)
                .item_with(t.app_with_windows, WebIcon::Desktop, None, act(AppAct::WithWindows(!app.with_windows)), app.with_windows, true)
                .item_with(t.app_hide_bar, WebIcon::TopBar, None, act(AppAct::HidesBar(!app.hides_bar)), app.hides_bar, true)
                .separator()
                .item(t.app_options, WebIcon::Gear, None, act(AppAct::Options))
                .item(t.app_remove, WebIcon::Trash, None, act(AppAct::Remove));
        });
    if app.goes_on {
        // Closing it only takes its window away.
        b.separator().item(&fill(t.app_quit, &[&app.name]), WebIcon::Close, None, act(AppAct::Quit));
    }
    b
}

/// The rows of a page that may be an app: the ones there are of it, and one that makes another.
pub(super) fn app_rows(b: &mut Builder, t: &SonariStrings, apps: &[WebApp]) {
    for app in apps {
        b.item(&fill(t.app_open_in, &[&app.name]), WebIcon::Open, None, Action::App(AppAct::Open(app.id.clone())));
    }
    b.item(t.app_add, WebIcon::Desktop, None, Action::App(AppAct::Add));
}

/// The Share button's menu, in the window of an app with only what is of its page.
pub(super) fn share_menu(t: &SonariStrings, favorite: bool, in_reading_list: bool, apps: Option<&[WebApp]>) -> Builder {
    let mut b = Builder::default();
    if let Some(apps) = apps {
        app_rows(&mut b, t, apps);
        b.separator();
    }
    let fav = if favorite { t.menu_remove_favorite } else { t.menu_add_favorite };
    b.item(fav, if favorite { WebIcon::Trash } else { WebIcon::BookAdd }, Some("Ctrl+D"), Action::ToggleFavorite)
        .item_with(t.menu_add_reading_list, WebIcon::Glasses, Some("Ctrl+Shift+D"), Action::AddToReadingList, false, !in_reading_list)
        .separator()
        .item(t.menu_copy_link, WebIcon::Link, None, Action::CopyLink(0))
        .item(t.menu_email_link, WebIcon::Mail, None, Action::EmailLink);
    b
}

/// New Tab's menu (a right click on +).
pub(super) fn new_menu(t: &SonariStrings, reopens: Option<Reopens>) -> Builder {
    let reopen = if reopens == Some(Reopens::Window) { t.menu_reopen_window } else { t.menu_reopen_tab };
    let mut b = Builder::default();
    b.item(t.menu_new_tab, WebIcon::NewTab, Some("Ctrl+T"), Action::NewTab)
        .item(t.menu_new_window, WebIcon::Add, Some("Ctrl+N"), Action::NewWindow)
        .item(t.menu_new_private_window, WebIcon::PrivateWindow, Some("Ctrl+Shift+N"), Action::NewPrivateWindow)
        .separator()
        .item_with(reopen, WebIcon::Undo, Some("Ctrl+Shift+T"), Action::ReopenTab, false, reopens.is_some());
    b
}

/// What can be done to a row of the sidebar or the Start Page.
pub(super) enum RowKind {
    Reading(usize),
    History,
    Other,
}

/// A file's menu, in the Downloads popover and on its page: what can be done with it as it is now.
pub(super) fn download_menu(t: &SonariStrings, d: &Download) -> Builder {
    let mut b = Builder::default();
    let there = d.state == DownloadState::Completed && !d.missing;
    let act = |part: Part| Action::Download(d.id, part);
    if there {
        b.item(t.download_open, WebIcon::Open, Some("Enter"), act(Part::Open)).item(t.download_show, WebIcon::Folder, None, act(Part::Show));
    }
    if d.state == DownloadState::InProgress {
        b.item(t.download_pause, WebIcon::Pause, None, act(Part::Pause));
    } else if d.can_go_on() {
        b.item(t.download_resume, WebIcon::Down, None, act(Part::Resume));
    }
    if !there && !d.is_active() && d.can_retry() {
        b.item(t.download_retry, WebIcon::Reload, None, act(Part::Retry));
    }
    if d.is_active() {
        b.item(t.download_cancel, WebIcon::Close, Some("Del"), act(Part::Cancel))
            .separator()
            .item_with(t.download_open_done, WebIcon::Open, None, act(Part::OpenDone), d.open_done, true);
    }
    b.separator().item_with(t.menu_copy_link, WebIcon::Link, None, act(Part::Copy), false, d.can_retry());
    if !d.is_active() {
        b.separator().item(t.download_remove, WebIcon::Close, Some("Del"), act(Part::Remove));
        if there {
            b.item(t.download_trash, WebIcon::Trash, None, act(Part::Trash));
        }
    }
    b
}

pub(super) fn row_menu(t: &SonariStrings, url: &str, kind: RowKind) -> Builder {
    let mut b = Builder::default();
    b.item(t.menu_open, WebIcon::Open, None, Action::Open { url: url.to_string(), new_tab: false })
        .item(t.menu_open_new_tab, WebIcon::NewTab, None, Action::Open { url: url.to_string(), new_tab: true })
        .item(t.fav_open_window, WebIcon::ToWindow, None, Action::OpenLinkInWindow(url.to_string()))
        .separator()
        .item(t.menu_copy_link, WebIcon::Link, None, Action::CopyText(url.to_string()));
    match kind {
        RowKind::Reading(n) => {
            b.separator()
                .item(t.menu_mark_read, WebIcon::Check, None, Action::MarkRead(n))
                .item(t.menu_remove, WebIcon::Trash, None, Action::RemoveReading(n));
        }
        RowKind::History => {
            b.separator().item(t.menu_delete, WebIcon::Trash, None, Action::RemoveVisit(url.to_string()));
        }
        RowKind::Other => {}
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;
    use shell_core::sonari::Tabs;
    use shell_core::sonari::web_apps::Shortcut;

    #[test]
    fn menus_are_as_dark_as_the_window_whatever_makos_glass_is_fixed_to() {
        use shell_core::GlassMode;
        for style in GlassMode::ALL {
            let mut mako = Appearance::default();
            mako.glass.style = style;
            for dark in [false, true] {
                let theme = theme(mako, dark);
                assert_eq!(theme.mode.is_dark(), dark, "{style:?}");
                assert_eq!(theme.mode.is_dynamic(), matches!(style, GlassMode::DynamicLight | GlassMode::DynamicDark));
                assert_eq!(theme.accent, mako.accent);
            }
        }
    }

    #[test]
    fn a_row_opens_in_every_way_and_ends_in_no_line() {
        let t = sonari_strings_in(Language::PtBr);
        for (kind, many) in [(RowKind::Other, 4), (RowKind::History, 5), (RowKind::Reading(0), 6)] {
            let menu = row_menu(t, "https://a.com/", kind);
            assert_eq!(menu.actions.len(), many);
            assert!(menu.actions.iter().any(|(_, a)| *a == Action::OpenLinkInWindow("https://a.com/".into())));
            assert!(menu.actions.iter().any(|(_, a)| *a == Action::CopyText("https://a.com/".into())));
            assert!(!matches!(menu.entries.last(), Some(GlassMenuEntry::Separator)));
        }
    }

    #[test]
    fn a_files_menu_offers_what_it_can_do_now() {
        use shell_core::sonari::downloads::{Downloads, Stopped};
        use shell_core::sonari::settings::DownloadsKept;
        let t = sonari_strings_in(Language::PtBr);
        let mut list = Downloads::default();
        let id = list.start("https://a.com/a.dmg", "C:/dl/a.dmg", Some(100), 1);
        let parts = |list: &Downloads| {
            let menu = download_menu(t, list.get(id).unwrap());
            assert!(!matches!(menu.entries.first(), Some(GlassMenuEntry::Separator)) && !matches!(menu.entries.last(), Some(GlassMenuEntry::Separator)));
            menu.actions.iter().map(|(_, a)| if let Action::Download(n, part) = a { assert_eq!(*n, id); *part } else { panic!("{a:?}") }).collect::<Vec<_>>()
        };
        assert_eq!(parts(&list), [Part::Pause, Part::Cancel, Part::OpenDone, Part::Copy]);
        list.pause(id);
        assert_eq!(parts(&list), [Part::Resume, Part::Cancel, Part::OpenDone, Part::Copy]);
        list.interrupt(id, Stopped::Connection, true, 2);
        assert_eq!(parts(&list), [Part::Resume, Part::Retry, Part::Copy, Part::Remove]);
        list.finish(id, DownloadState::Canceled, 3, DownloadsKept::Manually);
        assert_eq!(parts(&list), [Part::Retry, Part::Copy, Part::Remove]);
        list.finish(id, DownloadState::Completed, 3, DownloadsKept::Manually);
        assert_eq!(parts(&list), [Part::Open, Part::Show, Part::Copy, Part::Remove, Part::Trash]);
        list.look_for_files(|_| false);
        assert_eq!(parts(&list), [Part::Retry, Part::Copy, Part::Remove]);
    }

    fn engine(name: &str, command: i32) -> PageMenuItem {
        PageMenuItem {
            name: name.into(),
            label: name.into(),
            command,
            enabled: true,
            checked: false,
            separator: false,
            shortcut: String::new(),
            children: Vec::new(),
        }
    }

    /// What the engine offers on any page: its own items, an extension's, More Tools.
    fn engine_menu(extra: &[(&str, i32)]) -> Vec<PageMenuItem> {
        let mut items: Vec<PageMenuItem> = extra.iter().map(|&(n, c)| engine(n, c)).collect();
        let mut blocker = engine("extension", 49000);
        blocker.label = "AdBlock".into();
        blocker.children = vec![engine("extension", 49001)];
        let mut more = engine("moreTools", 52890);
        more.children = vec![engine("share", 50460)];
        items.extend([blocker, more]);
        items
    }

    fn rows(b: &Builder) -> Vec<(String, bool, bool)> {
        b.entries
            .iter()
            .filter_map(|e| match e {
                GlassMenuEntry::Item { label, enabled, checked, .. } => Some((label.clone(), *enabled, *checked)),
                GlassMenuEntry::Submenu { label, .. } => Some((format!("{label} >"), true, false)),
                GlassMenuEntry::Section { label } => Some((format!("[{label}]"), false, false)),
                GlassMenuEntry::Separator => None,
            })
            .collect()
    }

    fn labels(b: &Builder) -> Vec<String> {
        rows(b).into_iter().map(|(l, _, _)| l).collect()
    }

    fn tidy(b: &Builder) {
        fn check(entries: &[GlassMenuEntry]) {
            let lines: Vec<bool> = entries.iter().map(|e| matches!(e, GlassMenuEntry::Separator)).collect();
            assert!(!lines.first().copied().unwrap_or(false) && !lines.last().copied().unwrap_or(false), "no line first or last");
            assert!(!lines.windows(2).any(|w| w[0] && w[1]), "no doubled line");
            for entry in entries {
                if let GlassMenuEntry::Submenu { items, .. } = entry {
                    check(items);
                }
            }
        }
        check(&b.entries);
    }

    /// The rows of the submenu `label`, or of the menu itself.
    fn within<'a>(b: &'a Builder, label: Option<&str>) -> Vec<(&'a str, &'a Action, bool, bool)> {
        fn find<'a>(entries: &'a [GlassMenuEntry], name: &str) -> Option<&'a Vec<GlassMenuEntry>> {
            entries.iter().find_map(|e| match e {
                GlassMenuEntry::Submenu { label, items, .. } if label == name => Some(items),
                GlassMenuEntry::Submenu { items, .. } => find(items, name),
                _ => None,
            })
        }
        let entries = match label {
            None => &b.entries,
            Some(name) => find(&b.entries, name).unwrap_or_else(|| panic!("no {name}")),
        };
        let action = |id: u32| &b.actions.iter().find(|(n, _)| *n == id).expect("an action").1;
        entries
            .iter()
            .filter_map(|e| match e {
                GlassMenuEntry::Item { id, label, checked, enabled, .. } => Some((label.as_str(), action(*id), *checked, *enabled)),
                _ => None,
            })
            .collect()
    }

    fn page_now(page: Page) -> PageNow {
        let today = Today { now: 1_000_000, began: 900_000 };
        PageNow { page, zoom: 115, block: Some(("Block", true)), develop: true, today, ..PageNow::default() }
    }

    #[test]
    fn the_menu_of_an_app_ends_it_only_when_closing_it_does_not() {
        let t = sonari_strings_in(Language::EnUs);
        let mut app = super::super::app_prefs::sample().remove(1);
        app.shortcuts = vec![Shortcut { name: "New chat".into(), url: "https://conversas.example/new".into() }];
        let quits = |b: &Builder| b.actions.iter().any(|(_, action)| *action == Action::App(AppAct::Quit));
        for goes_on in [false, true] {
            app.goes_on = goes_on;
            let b = app_menu(t, &app, &page_now(Page::Can), None);
            tidy(&b);
            assert_eq!(quits(&b), goes_on);
            let said = labels(&b);
            assert!(said.iter().any(|row| row == "New chat"), "the site's own shortcuts are in it");
            assert_eq!(said.iter().any(|row| row == "Quit Conversas 2"), goes_on);
            assert!(!said.iter().any(|row| [t.menu_add_favorite, t.menu_new_tab, t.app_add].contains(&row.as_str())), "an app has no tabs and no Favorites");
        }
    }

    #[test]
    fn only_a_page_of_a_site_can_be_an_app() {
        let t = sonari_strings_in(Language::EnUs);
        let adds = |b: &Builder| b.actions.iter().any(|(_, action)| *action == Action::App(AppAct::Add));
        for (apps, can) in [(Some(Vec::new()), true), (Some(super::super::app_prefs::sample()), true), (None, false)] {
            for menu in [page_menu(t, &page_now(Page::Plain), None, &apps), share_menu(t, false, false, apps.as_deref())] {
                tidy(&menu);
                assert_eq!(adds(&menu), can);
            }
        }
    }

    #[test]
    fn the_pages_menu_is_one_menu_with_the_windows_own_in_a_submenu() {
        let t = sonari_strings_in(Language::EnUs);
        let b = page_menu(t, &page_now(Page::Plain), None, &Some(Vec::new()));
        tidy(&b);
        assert_eq!(
            labels(&b),
            [
                "Zoom: 115% >",
                t.reader_find,
                t.menu_add_favorite,
                t.menu_add_reading_list,
                "Block",
                t.reader_site,
                "Develop >",
                "More Options >",
            ]
        );
        // What is for who makes sites is there for them alone.
        let common = page_menu(t, &PageNow { develop: false, ..page_now(Page::Plain) }, None, &Some(Vec::new()));
        assert!(!labels(&common).contains(&"Develop >".to_string()));
        let more = within(&b, Some(t.reader_more));
        assert_eq!(
            more.iter().map(|row| row.1.clone()).collect::<Vec<_>>(),
            [
                Action::Run(Command::Print),
                Action::Run(Command::SaveAs),
                Action::App(AppAct::Add),
                Action::ToggleSidebar,
                Action::ToggleFavoritesBar,
                Action::ToggleStatusBar,
                Action::ShowFavorites,
                Action::Run(Command::ShowDownloads),
                Action::PrivacyReport,
                Action::Settings,
                Action::Extension(super::super::extension_buttons::ExtAction::All),
            ]
        );
        let develop = within(&b, Some(t.menu_develop));
        assert_eq!(
            develop.iter().map(|row| (row.0, row.1.clone())).collect::<Vec<_>>(),
            [
                ("Enter Responsive Design Mode", Action::Run(Command::Responsive)),
                ("Empty Caches", Action::EmptyCaches),
                ("Show Web Inspector", Action::Run(Command::WebInspector)),
                ("Show JavaScript Console", Action::Run(Command::Console)),
                ("Show Page Source", Action::Run(Command::PageSource)),
                ("Show Page Resources", Action::Run(Command::PageResources)),
                ("Start Timeline Recording", Action::Run(Command::RecordTimeline)),
                ("Start Element Selection", Action::Run(Command::PickElement)),
                ("Show Chromium Developer Tools", Action::EngineTools),
            ]
        );
        let agents = within(&b, Some(t.user_agent));
        assert_eq!(agents.iter().filter(|row| row.2).map(|row| row.1.clone()).collect::<Vec<_>>(), [Action::SayItIs(UserAgent::Default)]);
        assert_eq!(agents.len(), UserAgent::ALL.len());
        let open = page_menu(t, &PageNow { inspected: true, ..page_now(Page::Plain) }, None, &None);
        assert_eq!(within(&open, Some(t.menu_develop))[2].0, "Close Web Inspector");
        let recording = page_menu(t, &PageNow { recorded: true, ..page_now(Page::Plain) }, None, &None);
        assert_eq!(within(&recording, Some(t.menu_develop))[6].0, "Stop Timeline Recording");
        let small = page_menu(t, &PageNow { responsive: true, ..page_now(Page::Plain) }, None, &None);
        assert_eq!(within(&small, Some(t.menu_develop))[0].0, "Exit Responsive Design Mode");
        // How much goes is chosen there and then, and all of it is the last.
        let history: Vec<Action> = within(&b, Some("Clear History")).iter().map(|row| row.1.clone()).collect();
        assert_eq!(history, [Action::ClearHistorySince(996_400), Action::ClearHistorySince(900_000), Action::ClearHistorySince(813_600), Action::ClearHistory]);
        // Only the zoom it has is ticked.
        let zooms = within(&b, Some("Zoom: 115%"));
        assert_eq!(zooms.iter().filter(|row| row.2).map(|row| row.1).collect::<Vec<_>>(), [&Action::ZoomTo(115)]);
        assert_eq!(zooms.len(), ZOOM_STEPS.len());
    }

    #[test]
    fn the_pages_menu_offers_what_there_is_to_do_now() {
        let t = sonari_strings_in(Language::PtBr);
        let has = |now: &PageNow, action: Action| page_menu(t, now, None, &Some(Vec::new())).actions.iter().any(|(_, a)| *a == action);
        let of_a_page = [Action::Run(Command::Find), Action::Run(Command::Print), Action::ToggleFavorite, Action::TrackersHere, Action::SiteSettings];
        for action in of_a_page {
            assert!(has(&page_now(Page::Plain), action.clone()) && has(&page_now(Page::Can), action.clone()) && !has(&page_now(Page::Own), action.clone()), "{action:?}");
        }
        // The Reader only where there is an article, and out of it again.
        let reader = Action::Run(Command::Reader);
        assert!(!has(&page_now(Page::Plain), reader.clone()) && !has(&page_now(Page::Own), reader.clone()));
        assert!(has(&page_now(Page::Can), reader.clone()) && has(&page_now(Page::Open), reader));
        // The window's own things are in every one but the Reader's.
        for action in [Action::ToggleSidebar, Action::ShowFavorites, Action::ClearHistory, Action::PrivacyReport, Action::Settings] {
            assert!(has(&page_now(Page::Own), action.clone()) && has(&page_now(Page::Plain), action.clone()), "{action:?}");
        }
        for page in [Page::Own, Page::Plain, Page::Can, Page::Open] {
            let now = page_now(page);
            tidy(&page_menu(t, &now, None, &Some(Vec::new())));
            // A new version is offered first, and only once it is ready.
            assert!(!has(&now, Action::RestartToUpdate));
            let ready = page_menu(t, &PageNow { update: true, ..now }, None, &Some(Vec::new()));
            assert_eq!(ready.actions[0].1, Action::RestartToUpdate);
        }
        let less = PageNow { block: None, develop: false, kept: true, favorite: true, ..page_now(Page::Plain) };
        assert!(!has(&less, Action::TrackersHere) && !has(&less, Action::Run(Command::WebInspector)));
        // It is in the Reading List already, and can leave the favorites.
        let rows = page_menu(t, &less, None, &Some(Vec::new()));
        let rows = within(&rows, None);
        assert!(rows.iter().any(|row| *row.1 == Action::AddToReadingList && !row.3));
        assert!(rows.iter().any(|row| *row.1 == Action::ToggleFavorite && row.0 == t.menu_remove_favorite));
    }

    #[test]
    fn a_page_being_read_has_the_readers_paper_letters_and_zoom_in_every_language() {
        for lang in Language::ALL {
            let t = sonari_strings_in(lang);
            let now = PageNow { paper: ReaderTheme::Gray, letters: ReaderFont::Georgia, ..page_now(Page::Open) };
            let b = page_menu(t, &now, None, &Some(Vec::new()));
            let ticked = |label: &str| within(&b, Some(label)).iter().filter(|row| row.2).map(|row| row.1.clone()).collect::<Vec<_>>();
            assert_eq!(ticked(t.reader_theme), [Action::ReadOn(ReaderTheme::Gray)]);
            assert_eq!(ticked(t.reader_font), [Action::ReadIn(ReaderFont::Georgia)]);
            assert_eq!(ticked(&fill(t.reader_zoom, &[&115])), [Action::ZoomTo(115)]);
            assert_eq!(within(&b, Some(t.reader_theme)).len(), 4);
            // A submenu does not say that it asks something more.
            let page = page_menu(t, &page_now(Page::Plain), None, &Some(Vec::new()));
            let submenus = page.entries.iter().filter(|e| matches!(e, GlassMenuEntry::Submenu { .. }));
            assert!(submenus.filter_map(GlassMenuEntry::label).all(|label| !label.ends_with(['…', ' ', '\u{a0}'])), "{lang:?}");
        }
    }

    #[test]
    fn a_link_opens_in_a_new_tab_or_window_and_is_kept_or_copied() {
        let t = sonari_strings_in(Language::PtBr);
        let target = MenuTarget {
            link: Some("https://a.com/x".into()),
            link_text: "X".into(),
            page: "https://a.com/".into(),
            ..MenuTarget::default()
        };
        let items = engine_menu(&[("openLinkInNewWindow", 50101), ("saveLinkAs", 50103), ("copyLinkLocation", 50104)]);
        let b = page_context_menu(t, &target, &items, "Google", false, (true, false));
        let shown = labels(&b);
        for want in [t.ctx_open_link_tab, t.ctx_open_link_window, t.ctx_download_link, t.ctx_read_later, t.menu_copy_link] {
            assert!(shown.iter().any(|l| l == want), "{want} in {shown:?}");
        }
        assert!(shown.contains(&"AdBlock >".to_string()), "an extension's items stay, under its name");
        assert!(!shown.iter().any(|l| l == t.ctx_back || l == "moreTools >"), "no page items, no More Tools: {shown:?}");
        let menu = b.pending((0.0, 0.0), AnchorPlacement::Cursor);
        assert!(menu.actions.iter().any(|(_, a)| *a == Action::OpenLinkInTab("https://a.com/x".into())));
        assert!(menu.actions.iter().any(|(_, a)| *a == Action::PageCommand(50103)), "Download Linked File is the engine's");
    }

    #[test]
    fn the_page_itself_goes_back_reloads_saves_prints_and_shows_its_source() {
        let t = sonari_strings_in(Language::EnUs);
        let target = MenuTarget { page: "https://a.com/".into(), ..MenuTarget::default() };
        let items = engine_menu(&[("back", 33000), ("forward", 33001), ("reload", 33002), ("saveAs", 35004), ("print", 35003), ("inspectElement", 1)]);
        let b = page_context_menu(t, &target, &items, "Google", false, (true, false));
        let r = rows(&b);
        assert_eq!(r[0], (t.ctx_back.to_string(), true, false));
        assert_eq!(r[1], (t.ctx_forward.to_string(), false, false), "nothing ahead: Forward is off");
        let shown = labels(&b);
        for want in [t.ctx_reload, t.ctx_save_page, t.menu_print, t.ctx_view_source] {
            assert!(shown.iter().any(|l| l == want), "{want} in {shown:?}");
        }
        assert!(!shown.iter().any(|l| l == t.ctx_inspect), "Inspect Element only with Develop shown");
        let develop = page_context_menu(t, &target, &items, "Google", true, (true, false));
        assert!(labels(&develop).iter().any(|l| l == t.ctx_inspect));
        tidy(&b);
        tidy(&develop);
    }

    #[test]
    fn a_picture_can_be_opened_kept_copied_looked_up_and_put_on_the_desktop() {
        let t = sonari_strings_in(Language::EnUs);
        let items = engine_menu(&[("saveImageAs", 50120), ("copyImage", 50122), ("copyImageLocation", 50121)]);
        let inline = MenuTarget { kind: TargetKind::Image, source: Some("data:image/png;base64,AAAA".into()), ..MenuTarget::default() };
        let menu = page_context_menu(t, &inline, &items, "Google", false, (false, false));
        tidy(&menu);
        let shown = labels(&menu);
        // A search's pictures come as `data:` ones: they have everything but the e-mail.
        for want in [t.ctx_open_image_tab, t.ctx_save_image, t.ctx_copy_image, t.ctx_copy_image_address, t.ctx_lens, t.ctx_desktop_image] {
            assert!(shown.iter().any(|l| l == want), "{want} in {shown:?}");
        }
        assert!(!shown.iter().any(|l| l == t.ctx_email_image), "{shown:?}");
        let hosted = MenuTarget { source: Some("https://a.com/p.png".into()), ..inline };
        let menu = page_context_menu(t, &hosted, &items, "Google", false, (false, false));
        assert!(labels(&menu).iter().any(|l| l == t.ctx_email_image));
        let menu = menu.pending((0.0, 0.0), AnchorPlacement::Cursor);
        assert!(menu.actions.iter().any(|(_, a)| *a == Action::UsePicture("https://a.com/p.png".into(), Want::Lens)));
    }

    #[test]
    fn chosen_words_are_copied_or_searched_with_the_engine_in_use() {
        let t = sonari_strings_in(Language::EnUs);
        let words = "Palavras   escolhidas para buscar na web pelo menu";
        let target = MenuTarget { kind: TargetKind::Text, selection: Some(words.into()), ..MenuTarget::default() };
        let b = page_context_menu(t, &target, &engine_menu(&[("copy", 50150)]), "DuckDuckGo", false, (false, false));
        let shown = labels(&b);
        assert_eq!(shown[0], t.ctx_copy);
        assert!(shown[1].contains("DuckDuckGo") && shown[1].contains("…"), "{}", shown[1]);
        let menu = b.pending((0.0, 0.0), AnchorPlacement::Cursor);
        let whole = "Palavras escolhidas para buscar na web pelo menu".to_string();
        assert!(menu.actions.iter().any(|(_, a)| *a == Action::SearchFor(whole.clone())), "the whole words are searched");
    }

    #[test]
    fn a_field_puts_the_spelling_first_then_editing() {
        let t = sonari_strings_in(Language::EnUs);
        let target = MenuTarget { editable: true, ..MenuTarget::default() };
        let mut suggestion = engine("other", 41000);
        suggestion.label = "Gato".into();
        let mut items = vec![suggestion];
        items.extend(engine_menu(&[("emoji", 50220), ("undo", 50154), ("redo", 50155), ("cut", 50151), ("copy", 50150), ("paste", 50152), ("selectAll", 50156)]));
        let b = page_context_menu(t, &target, &items, "Google", false, (false, false));
        let shown = labels(&b);
        assert_eq!(shown[0], "Gato");
        for want in [t.ctx_undo, t.ctx_cut, t.ctx_copy, t.ctx_paste, t.ctx_select_all, t.ctx_emoji] {
            assert!(shown.iter().any(|l| l == want), "{want} in {shown:?}");
        }
        tidy(&b);
    }

    #[test]
    fn a_select_list_ticks_its_choice_and_keeps_groups_and_lines() {
        let rows_in = vec![
            SelectRow::Option { label: "Maçã".into(), index: 0, enabled: true },
            SelectRow::Option { label: "Banana".into(), index: 1, enabled: true },
            SelectRow::Option { label: "Caju".into(), index: 2, enabled: false },
            SelectRow::Line,
            SelectRow::Group("Cítricas".into()),
            SelectRow::Option { label: " ".into(), index: 3, enabled: true },
        ];
        let b = select_menu(&rows_in, 1);
        assert_eq!(
            rows(&b),
            vec![
                ("Maçã".to_string(), true, false),
                ("Banana".to_string(), true, true),
                ("Caju".to_string(), false, false),
                ("[Cítricas]".to_string(), false, false),
                ("\u{00A0}".to_string(), true, false),
            ]
        );
        let menu = b.pending((0.0, 0.0), AnchorPlacement::BelowLeft);
        assert!(menu.actions.iter().any(|(_, a)| *a == Action::PickOption(3)));
    }

    #[test]
    fn a_tab_menu_offers_what_the_tab_can_do() {
        let t = sonari_strings_in(Language::EnUs);
        let mut tabs = Tabs::new();
        let id = tabs.open("https://a.com", true);
        let tab = tabs.get(id).unwrap();
        let menu = tab_menu(t, tab, &Around::default()).pending((0.0, 0.0), AnchorPlacement::Cursor);
        let labels: Vec<&str> = menu
            .entries
            .iter()
            .filter_map(|e| match e {
                GlassMenuEntry::Item { label, .. } => Some(label.as_str()),
                _ => None,
            })
            .collect();
        assert!(labels.contains(&t.menu_pin));
        let enabled = |around: &Around, action: Action| {
            let menu = tab_menu(t, tab, around).pending((0.0, 0.0), AnchorPlacement::Cursor);
            let id = menu.actions.iter().find(|(_, a)| *a == action).unwrap().0;
            menu.entries.iter().any(|e| matches!(e, GlassMenuEntry::Item { id: i, enabled: true, .. } if *i == id))
        };
        // Alone in the only window, it has nowhere to go and nothing to call.
        assert!(!enabled(&Around::default(), Action::MoveToNewWindow(id)) && !enabled(&Around::default(), Action::MergeWindows));
        let around = Around { can_leave: true, can_merge: true, ..Around::default() };
        assert!(enabled(&around, Action::MoveToNewWindow(id)) && enabled(&around, Action::MergeWindows));
        assert!(!labels.contains(&t.menu_mute), "no sound, nothing to mute");
        let close = menu.actions.iter().find(|(_, a)| *a == Action::CloseTab(id)).unwrap().0;
        assert_eq!(menu.resolve(close), Some(Action::CloseTab(id)));
        assert_eq!(menu.resolve(999), None);
        assert!(
            !matches!(menu.entries.first(), Some(GlassMenuEntry::Separator)),
            "no separator first"
        );
    }

    /// Pictures of the menus' lines with their symbols, for the eye: the glass is not there. Run by
    /// hand with `MAKO_SETTINGS_SNAPSHOT_DIR` set.
    #[test]
    #[ignore = "writes pictures"]
    fn sonari_menus_snapshot() {
        use crate::sonari::menu_marks::{Weight, mask, room};
        use mako_ui::canvas::Canvas;
        use mako_ui::color::with_alpha;
        use mako_ui::geom::RectF;
        use mako_ui::text::{FontFace, TextEngine};
        use shell_core::sonari::downloads::Downloads;
        let Some(dir) = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(std::path::PathBuf::from) else {
            return;
        };
        let t = sonari_strings_in(Language::PtBr);
        let mut tabs = Tabs::new();
        let id = tabs.open("https://a.com", true);
        let around = Around { others: true, right: true, stacked: true, can_leave: true, can_merge: true, ..Default::default() };
        let page = || "https://a.com/".to_string();
        let link = MenuTarget { link: Some("https://a.com/x".into()), link_text: "X".into(), page: page(), ..Default::default() };
        let picture = MenuTarget { source: Some("https://a.com/x.png".into()), kind: TargetKind::Image, page: page(), ..Default::default() };
        let plain = MenuTarget { page: page(), ..Default::default() };
        let words = MenuTarget { editable: true, selection: Some("uma busca".into()), page: page(), ..Default::default() };
        let mut list = Downloads::default();
        let file = list.start("https://a.com/a.dmg", "C:/dl/a.dmg", Some(100), 1);
        let edits = engine_menu(&[("emoji", 1), ("undo", 2), ("redo", 3), ("cut", 4), ("copy", 5), ("paste", 6), ("selectAll", 7)]);
        let now = |page: Page| PageNow { page, zoom: 100, block: Some((t.privacy_block_here, true)), update: true, develop: true, ..Default::default() };
        let menus = [
            page_menu(t, &now(Page::Can), None, &Some(Vec::new())),
            page_menu(t, &now(Page::Open), None, &Some(Vec::new())),
            page_menu(t, &now(Page::Own), None, &Some(Vec::new())),
            tab_menu(t, tabs.get(id).unwrap(), &around),
            new_menu(t, Some(Reopens::Window)),
            share_menu(t, false, false, Some(&super::super::app_prefs::sample()[..2])),
            page_context_menu(t, &link, &engine_menu(&[("saveLinkAs", 1)]), "Google", false, (true, false)),
            page_context_menu(t, &picture, &engine_menu(&[("saveImageAs", 1), ("copyImage", 2)]), "Google", false, (true, false)),
            page_context_menu(t, &plain, &engine_menu(&[("saveAs", 1), ("print", 2), ("inspectElement", 3)]), "Google", true, (true, false)),
            page_context_menu(t, &words, &edits, "Google", false, (true, false)),
            download_menu(t, list.get(file).unwrap()),
            row_menu(t, "https://a.com/", RowKind::Reading(0)),
            app_menu(t, &WebApp { shortcuts: vec![Shortcut { name: "Nova conversa".into(), url: page() }], ..super::super::app_prefs::sample().remove(0) }, &now(Page::Can), None),
        ];
        let fonts = shell_ports::FontSourcePort::load_ui_fonts(&crate::finder_fonts::Win32FontSource);
        let mut text = TextEngine::from_system_fonts(&fonts);
        for (name, dark, s) in [("light", false, 1.0f32), ("dark", true, 1.0), ("light2x", false, 2.0)] {
            let (ink, paper, behind) = if dark { (0xFF_EDEDEDu32, 0xFF_2A2A2Eu32, 0xFF_18181Au32) } else { (0xFF_252525, 0xFF_F6F6F6, 0xFF_C9D5D3) };
            let (across, down) = (318.0 * s, 470.0 * s);
            let (w, h) = ((across * 3.0) as usize, (down * 5.0) as usize);
            let mut px = vec![behind; w * h];
            let mut canvas = Canvas::new(&mut px, w, h);
            for (n, menu) in menus.iter().enumerate() {
                let (left, top) = ((n % 3) as f32 * across + 8.0 * s, (n / 3) as f32 * down + 8.0 * s);
                let tall = |entry: &GlassMenuEntry| if matches!(entry, GlassMenuEntry::Separator) { 11.0 * s } else { 28.0 * s };
                let height: f32 = menu.entries.iter().map(tall).sum();
                canvas.fill_rounded_rect(RectF::new(left, top, across - 16.0 * s, height + 10.0 * s), 14.0 * s, paper);
                let mut y = top + 5.0 * s;
                for entry in &menu.entries {
                    let (label, icon, keys, enabled) = match entry {
                        GlassMenuEntry::Item { label, icon, shortcut_text, enabled, .. } => (label, *icon, shortcut_text.clone(), *enabled),
                        GlassMenuEntry::Submenu { label, icon, .. } => (label, *icon, Some("›".to_string()), true),
                        GlassMenuEntry::Section { label } => (label, GlassMenuIcon::None, None, false),
                        GlassMenuEntry::Separator => {
                            canvas.fill_rect(RectF::new(left + 14.0 * s, y + 5.0 * s, across - 44.0 * s, s), with_alpha(ink, 0.15));
                            y += tall(entry);
                            continue;
                        }
                    };
                    let ink = if enabled { ink } else { with_alpha(ink, 0.35) };
                    if let GlassMenuIcon::Web(icon) = icon {
                        let side = room(s);
                        let at = |middle: f32| (middle - side as f32 * 0.5).round() as i32;
                        canvas.blit_alpha_mask(&mask(icon, Weight::Menu, s), side, side, at(left + 20.0 * s), at(y + 14.0 * s), ink);
                    }
                    text.draw_text_in_rect(&mut canvas, label, RectF::new(left + 34.0 * s, y, across - 60.0 * s, 28.0 * s), FontFace::Regular, 13.0 * s, ink);
                    if let Some(keys) = keys {
                        let wide = text.measure_width(&keys, FontFace::Regular, 12.0 * s);
                        let at = RectF::new(left + across - 30.0 * s - wide, y, wide + 8.0 * s, 28.0 * s);
                        text.draw_text_in_rect(&mut canvas, &keys, at, FontFace::Regular, 12.0 * s, with_alpha(ink, 0.45));
                    }
                    y += tall(entry);
                }
            }
            let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            std::fs::write(dir.join(format!("menus-{name}.png")), crate::test_png::encode_png(w as u32, h as u32, &rgb)).unwrap();
        }
    }
}
