//! What the launcher shows on its glass: a column with the time, the music and the quick controls,
//! its tabs (the apps used most and the files opened last, every app, every recent file, actions
//! and the clipboard), the account's page and, as soon as one types, the same search as Spotlight.
//! Which of them, and how large, is for `Settings -> Launcher` to say (`LauncherPreferences`).
//!
//! The glass itself (the drop out of the Dock, its neck, the raised cards, the drop under the
//! chosen tab and the one under the pointer, a page sliding in) moves on the GPU alone: the text
//! is drawn when it changes, not per frame.
//!
//! - `plan` is where everything goes.
//! - `side` is the column, `paint` draws the pages and the bar.
//! - `files` reads what is in the files opened last.
//! - `deeds` is what the actions do and where they are, `tiles` draws them.
//! - `split` is the power button coming apart into its options, `tab_icons` the bar's own icons.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use shell_core::i18n::{finder_strings, settings_strings, with_language};
use shell_core::{
    AppKind, ControlCenterState, DockThemeMode, IconBitmap, Language, LauncherCard,
    LauncherPreferences, LauncherStyle, LauncherTab, ScreenRect, SpotlightAction, SpotlightEntry, SpotlightItem,
    SpotlightItemKind, build_spotlight_results, fold_latin_lower, ui_strings,
};
use shell_ui::{GlassMenuEntry, GlassMenuIcon};
use tidal_glass::math::{Spring1D, SpringParams};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SPACE,
    VK_TAB, VK_UP,
};

use super::page_turn::{PageLeft, PageLook};
use super::stack_panel::{StackIconJob, StackIconWorker};
use super::{
    AnchorPlacement, CalendarData, ContentDirty, DateTime, DockTheme, FieldEvent,
    GlassBackdropContext, GlassDrop, GlassFace, GlassFuse, GlassPanelController, GlassTile,
    MediaCommand, MediaWatcher, Motion, PanelAction, PanelCanvas, PanelGlyph, PanelOutcome,
    PanelWake, PowerAction, Runtime, SECOND_SLACK_MS, SystemClipboard, TextAlign, TextField,
    UiRect, copy_text_to_clipboard, current_ui_modifiers, draw_result_badge, draw_search_icon,
    menu_item, mix_rgb, open_shell_target, panel_glyphs, prebake_rounded_bitmap, rgb_from_u32,
    run_glass_panel, send_media_command, set_bluetooth_enabled, set_dnd_enabled, set_master_mute,
    set_master_volume, set_monitor_brightness, set_wifi_enabled, smoothstep,
    spotlight_now_snapshot, to_ui_key,
};
use crate::finder_fs::reveal_path_in_explorer;
use crate::glass_menu::gpu::CardPlace;
use crate::installed_apps::file_of;
use crate::launcher::docks::{
    DockGlass, DockSide, OpenLauncher, Pouring, PouringGlass, dock_glass_on, keep_behind_dock,
    set_launcher_window,
};
use crate::launcher::pour::{CLOSE_S, CLOSE_SPRING, GAP, OPEN_SPRING, Pour, alone, pour};
use crate::launcher::usage::Usage;
use crate::settings::user_profile::{UserProfileView, load_windows_user_profile};
use crate::system_status::CatalogUpdates;

#[path = "launcher/cover.rs"]
pub(super) mod cover;
#[path = "launcher/deeds.rs"]
mod deeds;
#[path = "launcher/files.rs"]
mod files;
#[path = "launcher/paint.rs"]
mod paint;
#[path = "launcher/plan.rs"]
mod plan;
#[path = "launcher/side.rs"]
mod side;
#[path = "launcher/split.rs"]
mod split;
#[path = "launcher/tab_icons.rs"]
mod tab_icons;
#[path = "launcher/tiles.rs"]
mod tiles;

use deeds::Deed;
use files::{FileKind, FileLook, FileReader};
use paint::{Baked, width};
use plan::{
    ALONE_BACK_X, ALONE_BAR_H, ALONE_BUTTON, ALONE_FOUND_INSET, ALONE_MORE_X, Choice, Grid, Plan,
    SIDE_CORNER, SIDE_ROW_CORNER, dock_below, place,
};
use side::{Part, Side};
use split::{Drops, Split};

/// The raised drop gliding to what is pointed at.
const LENS_SPRING: SpringParams = SpringParams {
    stiffness: 560.0,
    damping: 40.0,
};
/// The two ends of the drop under the chosen tab: it sets off ahead of its tail.
const DROP_LEAD: SpringParams = SpringParams {
    stiffness: 520.0,
    damping: 38.0,
};
const DROP_TAIL: SpringParams = SpringParams {
    stiffness: 230.0,
    damping: 27.0,
};
const SCROLL_SPRING: SpringParams = SpringParams {
    stiffness: 340.0,
    damping: 37.0,
};
/// The strip of pages: it has some weight, so it runs a hair past its place and comes back.
const PAGE_SPRING: SpringParams = SpringParams {
    stiffness: 235.0,
    damping: 25.0,
};
/// The glass of a launcher by itself growing to what it shows.
const GROW_SPRING: SpringParams = SpringParams {
    stiffness: 340.0,
    damping: 34.0,
};
/// The light following the pointer.
const GLOW_SPRING: SpringParams = SpringParams {
    stiffness: 900.0,
    damping: 60.0,
};

// In DIPs.
const RESULT_H: f32 = 48.0;
const MAX_RESULTS: usize = 11;
/// On the apps' page of a launcher by itself those found are shown as the apps are, in so many rows at
/// the most, before all else that is.
const FOUND_ROWS: usize = 3;
/// What is between two pages of the strip they go by on, and how far what goes off an end of it
/// fades out there.
const PAGE_GAP: f32 = 34.0;
const PAGE_EDGE: f32 = 26.0;
/// How far what is scrolled fades at the ends of its view.
const SCROLL_FADE: f32 = 20.0;
const GLOW_RADIUS: f32 = 190.0;
/// How far the lens on the chosen tab reaches past its button, all round; in a row of controls it
/// stays within the glass it slides in.
const TAB_LENS: f32 = 2.0;
const ROW_TAB_LENS: f32 = -3.0;
/// The blur's deviation with its slider at the end.
const MOST_BLUR: f32 = 36.0;
/// Its own unless one is chosen, as measured on macOS's Spotlight: what is behind is still made out. And
/// the least it has, for its text to lie on.
const OWN_BLUR: f32 = 7.5;
const LEAST_BLUR: f32 = 3.0;
/// The least the display around is blurred by, when it is.
const LEAST_AROUND: f32 = 14.0;

/// How long the glass watches a Dock still sliding in or out under it.
const DOCK_SLIDE: Duration = Duration::from_millis(1500);

/// The most icons kept between openings.
const ICONS_KEPT: usize = 600;

/// What an icon is of, and its side in pixels.
type IconKey = (String, u32);

/// The icons already read, kept so that the launcher opens complete the next time.
static ICONS: LazyLock<Mutex<HashMap<IconKey, Arc<IconBitmap>>>> = LazyLock::new(Mutex::default);
/// As of which of `app_icons::changes` those are.
static ICONS_AS_OF: AtomicU32 = AtomicU32::new(0);
/// As of which of `custom_icons::changes` those are.
static CUSTOM_AS_OF: AtomicU32 = AtomicU32::new(0);

/// Forgets the icons kept if apps have others since.
fn drop_old_icons() {
    let changes = crate::app_icons::changes();
    let custom = crate::custom_icons::changes();
    let packs_changed = ICONS_AS_OF.swap(changes, Ordering::Relaxed) != changes;
    if packs_changed | (CUSTOM_AS_OF.swap(custom, Ordering::Relaxed) != custom) {
        ICONS.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }
}

/// What the launcher opens with.
pub struct LauncherOpening {
    pub monitor_rect: ScreenRect,
    pub hmon_raw: isize,
    pub dpi_scale: f32,
    pub lang: Language,
    pub use_24h: bool,
    pub quick_actions: bool,
    pub preferences: LauncherPreferences,
    /// Mako keeps what is copied (`Settings -> Spotlight`).
    pub keeps_clips: bool,
    pub catalog: Arc<[SpotlightItem]>,
    /// The same read again, as it opens.
    pub updates: CatalogUpdates,
    /// The PC's state as last read; it is read afresh as the launcher opens.
    pub control_center: ControlCenterState,
    /// Mako's animations are on (`Settings -> Desktop & Dock`).
    pub animated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Tab(LauncherTab),
    Account,
    Confirm(PowerAction),
}

const LAUNCHER_CTX_OPEN: u32 = 1;
const LAUNCHER_CTX_OPEN_IN_FINDER: u32 = 2;
const LAUNCHER_CTX_COPY_PATH: u32 = 3;
const LAUNCHER_CTX_REVEAL_EXPLORER: u32 = 4;
const LAUNCHER_CTX_COPY_TEXT: u32 = 5;
/// The first of the pages, in the order of the tabs.
const LAUNCHER_CTX_PAGE: u32 = 20;

enum LauncherContextTarget {
    Item {
        control: Control,
        path: Option<String>,
    },
    Clip {
        text: String,
    },
    Pages,
}

fn looks_like_fs_path(target: &str) -> bool {
    std::path::Path::new(target).is_absolute()
}

fn parent_folder_for(path: &str) -> String {
    let p = std::path::Path::new(path);
    if p.is_dir() {
        path.to_owned()
    } else {
        p.parent()
            .map(|parent| parent.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| path.to_owned())
    }
}

/// What can be pointed at, pressed or reached with the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Control {
    Back,
    /// A header's other end, which opens that tab.
    More(LauncherTab),
    Chip(usize),
    /// An app of the page's grid, by its place.
    App(usize),
    File(usize),
    Deed(Deed),
    Clip(usize),
    /// Forgets everything that was copied.
    ClearClips,
    Result(usize),
    Choose(PowerAction),
    Cancel,
    Confirm,
    Tab(LauncherTab),
    /// The menu of the other pages, where the tabs are not shown.
    Pages,
    Account,
    AccountSettings,
    Power,
    Part(Part),
}

/// The part of the panel a control is in. The arrows go through all there is of one that way before
/// they leave it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Area {
    Page,
    /// The side column.
    Column,
    /// The tabs, and what is beside them.
    Bar,
}

/// What the power button splits into, from the left.
const POWER_CHOICES: [Control; 3] = [
    Control::Choose(PowerAction::Sleep),
    Control::Choose(PowerAction::Restart),
    Control::Choose(PowerAction::ShutDown),
];
const ACCOUNT_CHOICES: [Control; 3] = [
    Control::AccountSettings,
    Control::Choose(PowerAction::Lock),
    Control::Choose(PowerAction::SignOut),
];

/// The user as last read, kept so that the launcher opens with their picture the next time.
static PROFILE: Mutex<Option<Arc<UserProfileView>>> = Mutex::new(None);

/// The user as known now: at first only by the name Windows has for the session.
fn profile_now() -> Arc<UserProfileView> {
    let kept = PROFILE.lock().unwrap_or_else(PoisonError::into_inner).clone();
    kept.unwrap_or_else(|| {
        let name = if cfg!(test) { Some("Ana Souza".to_owned()) } else { std::env::var("USERNAME").ok() };
        Arc::new(UserProfileView { name: name.unwrap_or_default(), ..UserProfileView::default() })
    })
}

/// Reads the user afresh on a thread: their picture is a file to decode.
fn read_profile(wake: PanelWake) {
    let _ = std::thread::Builder::new().name("mako-launcher-account".into()).spawn(move || {
        let _com = crate::tracker::ComStaGuard::init();
        let read = Arc::new(load_windows_user_profile());
        *PROFILE.lock().unwrap_or_else(PoisonError::into_inner) = Some(read);
        wake.wake();
    });
}

/// A spring jumping to `to` when what it moves is `appearing`, or going there.
fn send(spring: &mut Spring1D, to: f32, appearing: bool) {
    if appearing {
        *spring = Spring1D::new(to);
    }
    spring.set_target(to);
}

/// A raised piece of glass on the launcher's.
#[derive(Clone, Copy)]
struct Raised {
    r: UiRect,
    radius: f32,
    place: CardPlace,
    /// How much whiter than the others it is: the chosen one (`0..=1`).
    lift: f32,
    /// How much of the cover's colour it has (`0..=1`).
    dyed: f32,
}

/// The page turned away from, on its way out.
struct Leaving {
    /// Its raised glass, where it was as it was left.
    cards: Vec<Raised>,
    /// The top and the bottom of what scrolled there, and how far that fades in at each.
    view: [f32; 2],
    fades: [f32; 2],
}

struct LauncherPanel {
    lang: Language,
    use_24h: bool,
    quick_actions: bool,
    keeps_clips: bool,
    scale: f32,
    choice: Choice,
    /// The user: their name and their picture.
    profile: Arc<UserProfileView>,
    blur: f32,
    blur_dynamic: bool,
    blur_around: bool,
    plan: Plan,

    catalog: Arc<[SpotlightItem]>,
    updates: CatalogUpdates,
    usage: Usage,
    calendar: CalendarData,
    runtime: Runtime,
    now: (DateTime, u64),
    /// Places in `catalog`: the apps of the chosen kind by name, the ones used most, the files
    /// opened last, those of the chosen kind, and what was copied.
    apps: Vec<usize>,
    most_used: Vec<usize>,
    recents: Vec<usize>,
    files: Vec<usize>,
    clips: Vec<usize>,
    /// How many of `apps` are the ones used most, before all of them by name.
    suggested: usize,
    /// The kinds there are apps of, and the one chosen.
    kinds: Vec<AppKind>,
    kind: Option<AppKind>,
    files_of: FileKind,
    chips: Vec<UiRect>,
    /// The left and the right edge of the drop on the chosen chip, and whether it last went right.
    chip: [Spring1D; 2],
    chip_right: bool,
    side: Side,

    query: TextField,
    results: Vec<SpotlightEntry>,
    /// Results are shown, in place of the page.
    sought: bool,
    page: Page,
    /// The pages Back and Forward go through, and how far down each was left.
    past: Vec<(Page, f32)>,
    ahead: Vec<(Page, f32)>,
    /// Under the pointer, or reached with the keyboard: whichever moved last.
    active: Option<Control>,
    /// `active` was reached with the keyboard. Enter opens only that: an app that happened to
    /// be under a still pointer is nobody's choice (keys meant for a game land here too).
    by_keys: bool,
    pressed: Option<Control>,
    /// The pointer is selecting text in the search field.
    selecting: bool,
    context_target: Option<LauncherContextTarget>,

    icons: HashMap<IconKey, Arc<IconBitmap>>,
    asked: HashSet<IconKey>,
    worker: Option<StackIconWorker>,
    looks: HashMap<String, FileLook>,
    reader: Option<FileReader>,
    /// The files' pictures as their cards show them.
    covers: HashMap<String, Baked>,
    /// Its own window, once it has one.
    window: isize,

    display: ScreenRect,
    /// The card on screen.
    card: ScreenRect,
    dock: DockGlass,
    /// Until when the Dock may still be sliding.
    dock_until: Instant,
    open: Spring1D,
    /// How wide and how tall the glass of a launcher by itself has grown, in DIPs.
    grown: [Spring1D; 2],
    closing: bool,
    /// What the Dock draws along with it, until its glass is back in there.
    pouring: Option<PouringGlass>,
    /// The Dock stays up on this display while this is here.
    holds_dock: Option<OpenLauncher>,
    scroll: Spring1D,
    /// How far in the page has come, in hundredths, and from which side: `-1..=1` (`0`: it does
    /// not slide, it fades in over the one before).
    entering: Spring1D,
    from_side: f32,
    /// The page it takes the place of, and that one's picture, to be taken before anything else
    /// is drawn.
    leaving: Option<Leaving>,
    left: Option<PageLeft>,
    /// The raised drop's centre, half size and how much of it is there.
    lens: [Spring1D; 5],
    lens_radius: f32,
    /// The front and the back of the drop under the chosen tab, and how much of it is there.
    drop: [Spring1D; 3],
    /// How much of the tabs in the bar by itself is there: they come with the pointer.
    tabs_in: Spring1D,
    /// Whether the pointer is on the glass.
    hovered: bool,
    /// The power button, whole or split into its options.
    split: Split,
    /// Everything moves: without it, what the bar does is done at once.
    animated: bool,
    /// How many minutes the timer's dial shows.
    dial: Spring1D,
    /// The desktop's wallpaper, as a file.
    wallpaper: Option<String>,
    /// The light under the pointer, and how much of it is there.
    glow: [Spring1D; 3],
    /// What was drawn and is no longer so, to be drawn again with the next frame.
    stale: ContentDirty,
    /// Without the GPU's glass the cards are drawn with the text.
    draws_cards: bool,
}

impl LauncherPanel {
    fn new(
        opening: &LauncherOpening,
        mode: DockThemeMode,
        dock: DockGlass,
        usage: Usage,
        (calendar, runtime): (CalendarData, Runtime),
        now: (DateTime, u64),
    ) -> Self {
        drop_old_icons();
        let scale = opening.dpi_scale.clamp(1.0, 2.5);
        let preferences = opening.preferences.sanitize();
        let mut choice = Choice::of(&preferences);
        let profile = profile_now();
        choice.account = paint::account_width(&profile.name);
        let (card, plan) = place(opening.monitor_rect, dock, scale, &choice);
        let mut side = Side::new(
            opening.control_center.clone(),
            mode,
            opening.hmon_raw,
            opening.lang,
            opening.use_24h,
        );
        side.look_ahead(&calendar, &runtime, now);
        let page = Page::Tab(match choice.style {
            // The bar by itself, with nothing under it yet.
            LauncherStyle::Spotlight => LauncherTab::Home,
            LauncherStyle::Tahoe => LauncherTab::Apps,
            _ => choice.tabs[0],
        });
        let drops = match choice.style {
            LauncherStyle::Bar => Drops::IN_BAR,
            LauncherStyle::Sidebar => Drops::IN_SIDEBAR,
            _ => Drops::NAMED,
        };
        let mut panel = Self {
            lang: opening.lang,
            use_24h: opening.use_24h,
            quick_actions: opening.quick_actions,
            keeps_clips: opening.keeps_clips,
            scale,
            page,
            choice,
            profile,
            blur: preferences.blur,
            blur_dynamic: preferences.blur_dynamic,
            blur_around: preferences.blur_around,
            plan,
            catalog: Arc::clone(&opening.catalog),
            updates: opening.updates.clone(),
            usage,
            calendar,
            runtime,
            now,
            apps: Vec::new(),
            most_used: Vec::new(),
            recents: Vec::new(),
            files: Vec::new(),
            clips: Vec::new(),
            suggested: 0,
            kinds: Vec::new(),
            kind: None,
            files_of: FileKind::All,
            chips: Vec::new(),
            chip: [Spring1D::new(0.0); 2],
            chip_right: false,
            side,
            query: TextField::new("", 96),
            results: Vec::new(),
            sought: false,
            past: Vec::new(),
            ahead: Vec::new(),
            active: None,
            by_keys: false,
            pressed: None,
            selecting: false,
            context_target: None,
            icons: HashMap::new(),
            asked: HashSet::new(),
            worker: None,
            looks: HashMap::new(),
            reader: None,
            covers: HashMap::new(),
            window: 0,
            display: opening.monitor_rect,
            card,
            dock,
            dock_until: Instant::now() + DOCK_SLIDE,
            open: Spring1D::new(0.0),
            grown: [Spring1D::new(0.0); 2],
            closing: false,
            pouring: None,
            holds_dock: None,
            scroll: Spring1D::new(0.0),
            entering: Spring1D::new(100.0),
            from_side: 0.0,
            leaving: None,
            left: None,
            lens: [Spring1D::new(0.0); 5],
            lens_radius: 0.0,
            drop: [Spring1D::new(0.0); 3],
            tabs_in: Spring1D::new(0.0),
            hovered: false,
            split: Split::new(drops, !opening.animated),
            animated: opening.animated,
            dial: Spring1D::new(deeds::MINUTES[0] as f32),
            wallpaper: None,
            glow: [Spring1D::new(0.0); 3],
            stale: ContentDirty::None,
            draws_cards: false,
        };
        panel.sort_catalog();
        panel.aim_chip(true);
        panel.aim_drop();
        panel.grown = panel.wants().map(Spring1D::new);
        panel
    }

    /// Finds what the pages show in the catalog.
    fn sort_catalog(&mut self) {
        let catalog = Arc::clone(&self.catalog);
        let of_kind = |kind: SpotlightItemKind| {
            let items = catalog.iter().enumerate();
            items
                .filter(move |(_, item)| item.kind == kind)
                .map(|(i, _)| i)
        };
        // One of each: an app's 32 bit twin is left to the search.
        let names: HashSet<String> =
            of_kind(SpotlightItemKind::App).map(|i| fold_latin_lower(&catalog[i].title)).collect();
        let twin = |i: &usize| {
            let name = fold_latin_lower(&catalog[*i].title);
            name.strip_suffix("(x86)").is_some_and(|own| names.contains(own.trim_end()))
        };
        let apps: Vec<usize> = of_kind(SpotlightItemKind::App).filter(|i| !twin(i)).collect();
        let usage_of = |i: usize| (self.usage.of(&catalog[i].target, &catalog[i].title), i);
        // A tool of Windows' is among them for who uses it.
        let tools = of_kind(SpotlightItemKind::Tool).map(usage_of).filter(|(uses, _)| *uses > 0.0);
        let mut used: Vec<(f32, usize)> = apps.iter().map(|&i| usage_of(i)).chain(tools).collect();
        // Apps never used keep the catalog's order, which begins with the Dock's own.
        used.sort_by(|a, b| b.0.total_cmp(&a.0));
        let shown = self.plan.used.map_or(0, |grid| grid.fits());
        let first: Vec<usize> = used.iter().take(self.plan.suggested).map(|&(_, i)| i).collect();
        self.most_used = used.into_iter().take(shown).map(|(_, i)| i).collect();
        self.recents = of_kind(SpotlightItemKind::RecentFile).collect();
        self.clips = of_kind(SpotlightItemKind::Clipboard).collect();

        let kind_of = |i: usize| AppKind::of(&catalog[i].title, &catalog[i].target);
        let mut all: Vec<(Option<AppKind>, usize)> = apps.iter().map(|&i| (kind_of(i), i)).collect();
        all.sort_by_cached_key(|&(_, i)| fold_latin_lower(&catalog[i].title));
        self.kinds = AppKind::ALL
            .into_iter()
            .filter(|&kind| all.iter().any(|(own, _)| *own == Some(kind)))
            .collect();
        self.kind = self.kind.filter(|kind| self.kinds.contains(kind));
        // Of a kind there are few, and with no more than a row all of them are seen anyway.
        let first = if self.kind.is_none() && all.len() > first.len() { first } else { Vec::new() };
        self.suggested = first.len();
        let of_kind = all.into_iter().filter(|(own, _)| self.kind.is_none() || *own == self.kind);
        self.apps = first.into_iter().chain(of_kind.map(|(_, i)| i)).collect();
        self.sort_files();
        self.lay_chips();
    }

    fn sort_files(&mut self) {
        let folder = |link: &str| self.looks.get(link).map(|look| look.folder);
        let wanted = |&&i: &&usize| {
            let item = &self.catalog[i];
            self.files_of.has(&item.title, folder(&item.target))
        };
        self.files = self.recents.iter().filter(wanted).copied().collect();
    }

    /// Takes the catalog read since it opened; whether anything on it is other than before.
    fn take_updates(&mut self) -> bool {
        // Never under a press: what is let go on must be what was pressed.
        let Some(fresh) = (self.pressed.is_none() && !self.closing)
            .then(|| self.updates.take())
            .flatten()
        else {
            return false;
        };
        // The open windows and the clipboard are not part of what is read again.
        let own = |item: &&SpotlightItem| {
            matches!(
                item.kind,
                SpotlightItemKind::OpenWindow | SpotlightItemKind::Clipboard
            )
        };
        let merged: Arc<[SpotlightItem]> = self
            .catalog
            .iter()
            .filter(own)
            .chain(fresh.iter())
            .cloned()
            .collect();
        if merged == self.catalog {
            return false;
        }
        self.catalog = merged;
        self.sort_catalog();
        self.aim_chip(true);
        let active = self.active;
        if self.searching() {
            self.find();
            self.aim_pane();
        }
        // The selection stays where it is, if there is still something there.
        let active = active.filter(|&control| self.rect_of(control).is_some());
        self.point_at(active);
        self.scroll_to(self.scroll.target);
        self.aim_lens();
        true
    }

    // ---- Where everything is -------------------------------------------------------------

    /// Takes the user as read since it opened; whether they are other than before.
    fn take_profile(&mut self) -> bool {
        let kept = PROFILE.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let Some(read) = kept.filter(|read| !Arc::ptr_eq(read, &self.profile)) else {
            return false;
        };
        let same = read.name == self.profile.name;
        self.profile = read;
        if !same {
            self.choice.account = paint::account_width(&self.profile.name);
            self.plan = place(self.display, self.dock, self.scale, &self.choice).1;
            self.aim_drop();
            self.aim_lens();
        }
        true
    }

    fn searching(&self) -> bool {
        self.sought
    }

    /// A place of the plan, in pixels.
    fn px(&self, r: UiRect) -> UiRect {
        let s = self.scale;
        UiRect::new(r.x * s, r.y * s, r.w * s, r.h * s)
    }

    /// How large the glass of a launcher by itself is to be with what it shows, in DIPs.
    fn wants(&self) -> [f32; 2] {
        let plan = &self.plan;
        match (self.on_bar(), self.searching()) {
            (true, true) => plan.with_results(self.results.len()),
            (true, false) => plan.as_bar(),
            _ => [plan.w, plan.h],
        }
    }

    /// Whether it is a launcher by itself with no page open: the bar, and what it finds.
    fn on_bar(&self) -> bool {
        self.plan.style.floats() && self.page == Page::Tab(LauncherTab::Home)
    }

    /// Has the bar's tabs come, or go: there while the pointer is on it or the keyboard on one of them.
    fn aim_tabs(&mut self) {
        let reached = self.by_keys && matches!(self.active, Some(Control::Tab(_)));
        let there = self.on_bar() && !self.searching() && (self.hovered || reached);
        send(&mut self.tabs_in, f32::from(u8::from(there)), !self.animated);
        if !self.animated {
            self.mark(self.plan.style.floats().then(|| self.field_rect()));
        }
    }

    /// The two buttons of the bar by itself while a page is open: back to the bar, and the other pages.
    fn page_buttons(&self) -> [UiRect; 2] {
        let (s, f) = (self.scale, self.field_rect());
        let side = ALONE_BUTTON * s;
        [f.x + ALONE_BACK_X * s, f.right() - ALONE_MORE_X * s]
            .map(|x| UiRect::new(x - side * 0.5, f.cy() - side * 0.5, side, side))
    }

    /// Has it grow, or shrink, to that.
    fn aim_pane(&mut self) {
        let (still, wants) = (!self.animated, self.wants());
        for (spring, to) in self.grown.iter_mut().zip(wants) {
            send(spring, to, still);
        }
    }

    /// Where the open panel is: all of its card, but for one by itself, which has as much of it as it
    /// has grown to.
    fn pane(&self) -> UiRect {
        let (w, h) = (self.card.width as f32, self.card.height as f32);
        if !self.plan.style.floats() {
            return UiRect::new(0.0, 0.0, w, h);
        }
        let [own_w, own_h] = self.grown.map(|spring| spring.value * self.scale);
        UiRect::new((w - own_w) * 0.5, 0.0, own_w, own_h)
    }

    /// The search field, and a tab's button: at the two ends of a panel by itself, however wide it is.
    fn field_rect(&self) -> UiRect {
        let field = self.px(self.plan.field);
        if !self.plan.style.floats() {
            return field;
        }
        let pane = self.pane();
        UiRect::new(pane.x, field.y, pane.w, field.h)
    }

    fn tab_rect(&self, tab: UiRect) -> UiRect {
        let r = self.px(tab);
        UiRect::new(r.x - self.pane().x, r.y, r.w, r.h)
    }

    /// Where the pages are.
    fn page_rect(&self) -> UiRect {
        self.px(self.plan.page)
    }

    /// The page without its header or its chips: what scrolls.
    fn view_rect(&self) -> UiRect {
        let header = match self.page {
            Page::Tab(LauncherTab::Apps | LauncherTab::Files) => self.plan.chips_h,
            _ => self.plan.header_h,
        } * self.scale;
        let page = self.page_rect();
        UiRect::new(page.x, page.y + header, page.w, page.h - header)
    }

    /// The page's cells that scroll, and how many there are.
    fn cells(&self) -> Option<(Grid, usize)> {
        if self.searching() {
            return None;
        }
        match self.page {
            Page::Tab(LauncherTab::Apps) => {
                Some((Grid { lead: self.suggested, ..self.plan.apps }, self.apps.len()))
            }
            Page::Tab(LauncherTab::Files) => Some((self.plan.files, self.files.len())),
            Page::Tab(LauncherTab::Clipboard) => Some((self.plan.clips, self.clips.len())),
            _ => None,
        }
    }

    /// Where the cell `at` of `grid` is now.
    fn cell_now(&self, grid: &Grid, at: usize) -> UiRect {
        let cell = self.px(grid.cell(at));
        UiRect::new(cell.x, cell.y - self.scroll.value, cell.w, cell.h)
    }

    fn results_shown(&self) -> usize {
        ((self.plan.found.h / RESULT_H).floor() as usize).clamp(1, MAX_RESULTS)
    }

    /// Where results go: over a page of a launcher by itself, as wide as that is.
    fn found_rect(&self) -> UiRect {
        let found = self.px(self.plan.found);
        if !self.plan.style.floats() || self.on_bar() {
            return found;
        }
        let inset = ALONE_FOUND_INSET * self.scale;
        UiRect::new(inset, found.y, self.card.width as f32 - 2.0 * inset, found.h)
    }

    /// Whether apps that are found are shown as on the page they are looked for on.
    fn finds_tiles(&self) -> bool {
        self.plan.style.floats() && self.page == Page::Tab(LauncherTab::Apps)
    }

    /// How many of the first results are shown so, and how.
    fn found_tiles(&self) -> (Grid, usize) {
        let grid = Grid { y: self.plan.found.y, lead: 0, ..self.plan.apps };
        let app = |entry: &&SpotlightEntry| entry.kind == SpotlightItemKind::App;
        let shown = self.finds_tiles().then(|| self.results.iter().take_while(app).count());
        (grid, shown.unwrap_or(0))
    }

    fn result_rect(&self, at: usize) -> UiRect {
        let (grid, tiles) = self.found_tiles();
        if at < tiles {
            return self.px(grid.cell(at));
        }
        let (found, h) = (self.found_rect(), RESULT_H * self.scale);
        let y = found.y + grid.height(tiles) * self.scale;
        UiRect::new(found.x, y + (at - tiles) as f32 * h, found.w, h)
    }

    /// Around the picture of an app whose cell is `cell`, as its pointed one is marked by itself.
    fn around_icon(&self, cell: UiRect) -> (UiRect, f32) {
        let (s, side) = (self.scale, self.plan.app_icon);
        let half = (side * 0.5 + 4.5) * s;
        let cy = cell.y + (9.0 + side * 0.5) * s;
        (UiRect::new(cell.cx() - half, cy - half, 2.0 * half, 2.0 * half), 18.5 * s)
    }

    /// Whether a section's name is itself what opens the rest of it.
    fn titles_open(&self) -> bool {
        self.plan.style.is_calm()
    }

    /// Such a name, whose header's top is at `y`, with the arrow after it.
    fn title_rect(&self, title: &str, y: f32) -> UiRect {
        let s = self.scale;
        let w = width(title, paint::TITLE_FONT, s) + 36.0 * s;
        UiRect::new(self.page_rect().x - 6.0 * s, y - 2.0 * s, w, 30.0 * s)
    }

    /// The other end of a header whose top is at `y`, as wide as `text`.
    fn more_rect(&self, text: &str, y: f32) -> UiRect {
        let s = self.scale;
        let w = width(text, (false, 12.5), s) + 40.0 * s;
        UiRect::new(self.page_rect().right() - w, y - 2.0 * s, w, 30.0 * s)
    }

    /// What there is to choose from on the account's page.
    fn choices(&self) -> &'static [Control] {
        match self.page {
            Page::Account => &ACCOUNT_CHOICES,
            _ => &[],
        }
    }

    /// The page that is gone back from, by name.
    fn back_title(&self) -> &str {
        match self.page {
            Page::Account | Page::Confirm(PowerAction::SignOut) => &self.profile.name,
            _ => ui_strings(self.lang).launcher_power,
        }
    }

    fn choice_rect(&self, at: usize) -> UiRect {
        let s = self.scale;
        let page = self.page_rect();
        let gap = 14.0 * s;
        let w = ((page.w - 3.0 * gap) / 4.0).min(156.0 * s);
        let h = (w * 0.92).min(page.h * 0.6);
        let x = page.cx() - (w * 3.0 + gap * 2.0) * 0.5;
        UiRect::new(x + at as f32 * (w + gap), page.cy() - h * 0.5, w, h)
    }

    /// Cancel, then confirm.
    fn answer_rect(&self, at: usize) -> UiRect {
        let s = self.scale;
        let page = self.page_rect();
        let (w, gap) = (164.0 * s, 14.0 * s);
        let x = page.cx() - w - gap * 0.5 + at as f32 * (w + gap);
        UiRect::new(x, page.cy() + 18.0 * s, w, 44.0 * s)
    }

    fn side_cards(&self) -> Vec<(LauncherCard, UiRect)> {
        let cards = self.plan.cards.iter();
        cards.map(|&(card, r)| (card, self.px(r))).collect()
    }

    fn side_card(&self, wanted: LauncherCard) -> Option<UiRect> {
        let cards = self.side_cards();
        cards
            .into_iter()
            .find(|(card, _)| *card == wanted)
            .map(|(_, r)| r)
    }

    /// Everything on the panel in the order Tab goes through it, where it is now.
    fn controls(&self) -> Vec<(Control, UiRect)> {
        let mut all = Vec::new();
        let s = self.scale;
        let t = ui_strings(self.lang);
        let page = self.page_rect();
        if self.searching() {
            all.extend((0..self.results.len()).map(|i| (Control::Result(i), self.result_rect(i))));
        } else {
            match self.page {
                Page::Tab(LauncherTab::Home) => self.home_controls(&mut all),
                Page::Account | Page::Confirm(_) => {
                    let w = (width(self.back_title(), (true, 15.0), s) + 46.0 * s).min(page.w);
                    let back = UiRect::new(page.x - 4.0 * s, page.y - 2.0 * s, w, 30.0 * s);
                    all.push((Control::Back, back));
                }
                _ => {}
            }
            all.extend(
                self.chips
                    .iter()
                    .enumerate()
                    .map(|(i, &r)| (Control::Chip(i), r)),
            );
            if self.page == Page::Tab(LauncherTab::Actions) {
                let tiles = self.tiles().into_iter();
                all.extend(tiles.filter_map(|(deed, r)| Some((Control::Deed(deed?), r))));
            }
            if let Some((grid, count)) = self.cells() {
                let of = |at: usize| match self.page {
                    Page::Tab(LauncherTab::Apps) => Control::App(at),
                    Page::Tab(LauncherTab::Files) => Control::File(at),
                    _ => Control::Clip(at),
                };
                all.extend((0..count).map(|at| (of(at), self.cell_now(&grid, at))));
            }
            match self.page {
                Page::Tab(LauncherTab::Clipboard) if !self.clips.is_empty() => {
                    let w = width(t.launcher_clipboard_clear, (false, 12.5), s) + 28.0 * s;
                    let r = UiRect::new(page.right() - w, page.y - 2.0 * s, w, 30.0 * s);
                    all.push((Control::ClearClips, r));
                }
                Page::Account => {
                    let choices = self.choices().iter().enumerate();
                    all.extend(choices.map(|(i, &control)| (control, self.choice_rect(i))));
                }
                Page::Confirm(_) => {
                    all.push((Control::Cancel, self.answer_rect(0)));
                    all.push((Control::Confirm, self.answer_rect(1)));
                }
                Page::Tab(_) => {}
            }
        }
        if self.plan.style.floats() && !self.on_bar() {
            let [back, more] = self.page_buttons();
            all.push((Control::Back, back));
            all.extend((self.choice.tabs.len() > 1).then_some((Control::Pages, more)));
        } else if !(self.on_bar() && self.searching()) {
            let tabs = self.plan.tabs.iter();
            all.extend(tabs.map(|&(tab, r)| (Control::Tab(tab), self.tab_rect(r))));
        }
        // Split, the power button has its drops where the account is.
        match self.plan.power.map(|r| self.px(r)) {
            Some(whole) if self.split.is_open() => {
                let drops = POWER_CHOICES.into_iter().enumerate();
                all.extend(drops.map(|(at, own)| (own, self.split.place(at, whole, s))));
                all.push((Control::Power, self.split.cross(whole, s)));
            }
            power => {
                all.extend(self.plan.account.map(|r| (Control::Account, self.px(r))));
                all.extend(power.map(|r| (Control::Power, r)));
            }
        }
        let parts = self.side.parts(&self.side_cards(), s);
        all.extend(parts.into_iter().map(|(part, r)| (Control::Part(part), r)));
        all
    }

    fn home_controls(&self, all: &mut Vec<(Control, UiRect)>) {
        let t = ui_strings(self.lang);
        let more = |tab: LauncherTab, title: &str, text: &str, y: f32| {
            let there = self.choice.tabs.contains(&tab);
            let r = if self.titles_open() { self.title_rect(title, y) } else { self.more_rect(text, y) };
            there.then_some((Control::More(tab), r))
        };
        if let Some(grid) = self.plan.used {
            let apps = 0..self.most_used.len();
            all.extend(apps.map(|i| (Control::App(i), self.px(grid.cell(i)))));
            let y = self.page_rect().y;
            all.extend(more(LauncherTab::Apps, t.launcher_most_used, t.launcher_all_apps, y));
        }
        if let Some(grid) = self.plan.recents {
            let files = 0..self.recents.len().min(grid.fits());
            all.extend(files.map(|i| (Control::File(i), self.px(grid.cell(i)))));
            let y = self.plan.recents_y * self.scale;
            all.extend(more(LauncherTab::Files, t.launcher_recent_files, t.launcher_files_more, y));
        }
    }

    /// Whether `control` is one of the cells that scroll.
    fn scrolls(&self, control: Control) -> bool {
        match control {
            Control::Deed(_) => true,
            Control::App(_) | Control::File(_) | Control::Clip(_) => self.cells().is_some(),
            _ => false,
        }
    }

    fn hit(&self, x: f32, y: f32) -> Option<Control> {
        let view = self.view_rect();
        self.controls()
            .into_iter()
            .find(|&(control, r)| {
                let cut = self.scrolls(control) && !view.contains(x, y);
                // A drop is there to press once it is out.
                let drop = POWER_CHOICES.iter().position(|&own| own == control);
                let gone = drop.is_some_and(|at| !self.split.is_out(at));
                r.contains(x, y) && !cut && !gone
            })
            .map(|(control, _)| control)
    }

    fn rect_of(&self, wanted: Control) -> Option<UiRect> {
        self.controls()
            .into_iter()
            .find(|(control, _)| *control == wanted)
            .map(|(_, r)| r)
    }

    // ---- Moving about --------------------------------------------------------------------

    /// What is drawn differently with the selection where it is: what the glass cannot show.
    fn pointed_room(&self) -> Option<UiRect> {
        match self.active? {
            Control::Part(part) if self.side.paints(part) => {
                let r = self.rect_of(Control::Part(part))?;
                Some(r.inflate(12.0 * self.scale))
            }
            // The timer's tile says which of the two it is.
            Control::Deed(Deed::Stopwatch) => Some(self.dial_rects().1),
            Control::Deed(Deed::Wallpaper) => self.rect_of(self.active?),
            // The field says what the tab is called.
            Control::Tab(_) if self.plan.style.floats() => Some(self.text_rect().inflate(2.0 * self.scale)),
            _ => self.tip_room(),
        }
    }

    /// Where the power button and its drops are drawn.
    fn split_room(&self) -> Option<UiRect> {
        self.plan.power.map(|power| self.split.room(self.px(power), self.scale))
    }

    /// Splits the power button into its options, or has them run back into it.
    fn set_split(&mut self, open: bool) {
        let named = self.tip_room();
        if !self.split.set_open(open) {
            return;
        }
        self.mark(self.split_room());
        // What was pointed at may be gone, or be something else.
        let there = self.active.filter(|&active| self.rect_of(active).is_some());
        self.point_at(there);
        self.mark(named);
        self.mark(self.tip_room());
    }

    /// Whether `control` is the power button or one of its drops.
    fn of_split(control: Option<Control>) -> bool {
        control.is_some_and(|control| control == Control::Power || POWER_CHOICES.contains(&control))
    }

    fn mark(&mut self, r: Option<UiRect>) {
        if let Some(r) = r {
            self.stale = self.stale.merge(ContentDirty::Rect(r));
        }
    }

    /// Moves the selection.
    fn point_at(&mut self, control: Option<Control>) {
        if control == self.active {
            return;
        }
        let before = self.pointed_room();
        let was = self.active;
        self.active = control;
        let after = self.pointed_room();
        self.mark(before);
        self.mark(after);
        // The ring the keyboard has around them.
        if self.by_keys && (Self::of_split(was) || Self::of_split(control)) {
            self.mark(self.split_room());
        }
        if let Some(Control::Deed(Deed::Timer(minutes))) = control {
            self.dial.set_target(minutes as f32);
        }
        self.aim_tabs();
        self.side.point_at(match control {
            Some(Control::Part(part)) => Some(part),
            _ => None,
        });
    }

    /// Where a page is among the tabs; the account's and the questions come after them all.
    fn order(&self, page: Page) -> usize {
        match page {
            Page::Tab(tab) => {
                let at = self.choice.tabs.iter().position(|&own| own == tab);
                at.unwrap_or(0)
            }
            Page::Account => self.choice.tabs.len(),
            Page::Confirm(_) => self.choice.tabs.len() + 1,
        }
    }

    /// Shows `page`, scrolled as far as `scrolled`.
    fn turn_to(&mut self, page: Page, scrolled: f32) -> PanelAction {
        // The bar by itself is beside no page: what it opens fades in as it grows.
        let bar = Page::Tab(LauncherTab::Home);
        let alone = self.plan.style.floats() && (page == bar || self.page == bar);
        self.turn(match self.order(page).cmp(&self.order(self.page)) {
            _ if alone => 0.0,
            std::cmp::Ordering::Less => -1.0,
            std::cmp::Ordering::Equal => 0.0,
            std::cmp::Ordering::Greater => 1.0,
        });
        self.page = page;
        if !self.query.is_empty() {
            self.query.set_text("");
            self.results.clear();
        }
        self.sought = false;
        self.lay_chips();
        self.aim_chip(true);
        self.scroll = Spring1D::new(scrolled.clamp(0.0, self.scroll_end()));
        self.set_split(false);
        // The safe answer first.
        let safe = matches!(page, Page::Confirm(_)).then_some(Control::Cancel);
        self.point_at(safe);
        self.by_keys = safe.is_some();
        self.aim_tabs();
        self.aim_drop();
        self.aim_pane();
        PanelAction::Redraw
    }

    fn go(&mut self, page: Page) -> PanelAction {
        // One question takes the place of another: answering it leads back to what was before both.
        let asks = |page| matches!(page, Page::Confirm(_));
        if page != self.page && !(asks(page) && asks(self.page)) {
            self.past.push((self.page, self.scroll.target));
            self.ahead.clear();
        }
        self.turn_to(page, 0.0)
    }

    /// Has what is shown from now on come in from `side`, and what is shown now go: called
    /// before anything of it changes.
    fn turn(&mut self, side: f32) {
        // Turned twice between two frames, what is on screen is still the first.
        if self.left.is_none() {
            self.leave();
        }
        // The strip keeps its speed: turned on before it is there it goes on as fast, and turned
        // back it has to be stopped first.
        let speed = self.entering.velocity * self.from_side * side;
        self.pressed = None;
        self.scroll = Spring1D::new(0.0);
        self.entering = Spring1D::new(0.0);
        self.entering.velocity = speed;
        self.entering.set_target(100.0);
        self.from_side = side;
    }

    /// Keeps the page as it is shown now, with what is still there of the one before it, as the
    /// one that goes.
    fn leave(&mut self) {
        let ([shift, opacity], before) = self.turning();
        let view = self.view_rect();
        let look = PageLook {
            shift,
            opacity,
            view: [view.y, view.bottom()],
            fades: self.scroll_fades(),
        };
        let moved = |card: Raised, by: f32| Raised {
            r: UiRect::new(card.r.x + by, card.r.y, card.r.w, card.r.h),
            ..card
        };
        let own = self.raised().into_iter();
        let own = own.filter(|card| !matches!(card.place, CardPlace::Still | CardPlace::Yielding));
        let mut cards: Vec<Raised> = own.map(|card| moved(card, shift)).collect();
        if let Some(leaving) = &self.leaving {
            cards.extend(leaving.cards.iter().map(|&card| moved(card, before[0])));
        }
        let place = self.page_place();
        cards.retain(|card| card.r.right() > place.x && card.r.x < place.right());
        self.left = Some(PageLeft {
            page: place,
            over: self.tip_room(),
            look,
            before: self.leaving.as_ref().map(|_| (before[0], before[1])),
        });
        self.leaving = Some(Leaving {
            cards,
            view: look.view,
            fades: look.fades,
        });
    }

    /// Where the page is as it turns, and the one before it: how far right of its place, and its
    /// opacity.
    fn turning(&self) -> ([f32; 2], [f32; 2]) {
        if self.leaving.is_none() {
            return ([0.0, 1.0], [0.0, 0.0]);
        }
        let come = self.entering.value * 0.01;
        if self.from_side == 0.0 {
            let come = come.clamp(0.0, 1.0);
            return ([0.0, come], [0.0, 1.0 - come]);
        }
        let apart = self.from_side * (self.page_place().w + PAGE_GAP * self.scale);
        ([(1.0 - come) * apart, 1.0], [-come * apart, 1.0])
    }

    /// Where pages are shown: theirs, and a little around it for what is raised at its edge.
    fn page_place(&self) -> UiRect {
        self.page_rect().inflate(6.0 * self.scale)
    }

    /// How far what is scrolled fades out at the top and the bottom of its view: as far as there
    /// is more of it there.
    fn scroll_fades(&self) -> [f32; 2] {
        [self.scroll.value, self.scroll_end() - self.scroll.value]
            .map(|hidden| hidden.clamp(0.0, SCROLL_FADE * self.scale))
    }

    /// One page back (or forward again); `None` with none there.
    fn back(&mut self, forward: bool) -> Option<PanelAction> {
        if !forward && !self.query.is_empty() {
            self.query.set_text("");
            self.search();
            return Some(PanelAction::Redraw);
        }
        let (from, to) = if forward {
            (&mut self.ahead, &mut self.past)
        } else {
            (&mut self.past, &mut self.ahead)
        };
        let (page, scrolled) = from.pop()?;
        to.push((self.page, self.scroll.target));
        Some(self.turn_to(page, scrolled))
    }

    /// Looks for the query.
    fn find(&mut self) {
        self.results = build_spotlight_results(
            self.query.text(),
            &self.catalog,
            &self.calendar,
            &self.runtime,
            self.now.0,
            self.now.1,
            self.lang,
            self.use_24h,
            self.quick_actions,
            if self.finds_tiles() { 2 * MAX_RESULTS } else { self.results_shown() },
        );
        if self.finds_tiles() {
            // The apps before all else, as many as there are rows for, and of that as much as fits.
            let app = |entry: &SpotlightEntry| entry.kind == SpotlightItemKind::App;
            self.results.sort_by_key(|entry| !app(entry));
            let most = FOUND_ROWS * self.plan.apps.cols;
            let mut apps = 0;
            self.results.retain(|entry| {
                apps += usize::from(app(entry));
                !app(entry) || apps <= most
            });
            let bottom = self.found_rect().bottom() + 0.5;
            let fits = (0..self.results.len()).take_while(|&at| self.result_rect(at).bottom() <= bottom);
            self.results.truncate(fits.count());
        }
    }

    /// The query changed: what it finds, or the page it covered once it is empty.
    fn search(&mut self) {
        self.pressed = None;
        self.set_split(false);
        // The results come in once, then follow what is typed in place.
        let searching = !self.query.text().trim().is_empty();
        if searching != self.sought {
            self.turn(0.0);
            self.sought = searching;
        }
        self.scroll = Spring1D::new(0.0);
        if self.searching() {
            self.find();
            let first = (!self.results.is_empty()).then_some(Control::Result(0));
            self.point_at(first);
            self.by_keys = true;
        } else {
            self.results.clear();
            self.point_at(None);
        }
        self.aim_tabs();
        self.aim_drop();
        self.aim_pane();
    }

    /// How far the page scrolls.
    fn scroll_end(&self) -> f32 {
        let tall = if self.page == Page::Tab(LauncherTab::Actions) && !self.searching() {
            self.plan.actions.h
        } else {
            self.cells().map_or(0.0, |(grid, count)| grid.height(count))
        };
        if tall <= 0.0 {
            return 0.0;
        }
        ((tall + self.plan.beyond) * self.scale - self.view_rect().h).max(0.0)
    }

    fn scroll_to(&mut self, to: f32) {
        self.scroll.set_target(to.clamp(0.0, self.scroll_end()));
    }

    /// Brings what was reached with the keyboard into view.
    fn show_active(&mut self) {
        let Some(control) = self.active.filter(|&control| self.scrolls(control)) else {
            return;
        };
        let Some(now) = self.rect_of(control) else {
            return;
        };
        let view = self.view_rect();
        let y = now.y + self.scroll.value;
        let to = self
            .scroll
            .target
            .min(y - view.y)
            .max(y + now.h - view.bottom());
        self.scroll_to(to);
    }

    fn area_of(&self, control: Control) -> Area {
        match control {
            Control::Part(_) => Area::Column,
            Control::Tab(_) | Control::Pages | Control::Account | Control::Power => Area::Bar,
            Control::Back if self.plan.style.floats() => Area::Bar,
            _ => Area::Page,
        }
    }

    /// Whether left and right move the selection. In a list of what was found they are the text's.
    fn steps_aside(&self) -> bool {
        self.query.is_empty()
            || match self.active.filter(|_| self.by_keys) {
                Some(Control::Result(at)) => at < self.found_tiles().1,
                other => other.is_some(),
            }
    }

    /// Moves the selection to the nearest thing that way (`dx`, `dy`: one of them 1 or -1): among the
    /// cells it scrolls with, in the part of the panel it is in, or else in one that lies that way. From
    /// a result, only to another.
    fn step(&mut self, dx: f32, dy: f32) {
        self.by_keys = true;
        let mut controls = self.controls();
        let from = self
            .active
            .and_then(|active| controls.iter().find(|(c, _)| *c == active).copied());
        let Some((active, from)) = from else {
            // The page's own first, before its chips and the way back.
            let own = |c: &Control| !matches!(c, Control::Back | Control::Chip(_));
            let first = controls.iter().map(|(c, _)| *c).find(own);
            self.point_at(first);
            self.show_active();
            return;
        };
        if matches!(active, Control::Result(_)) {
            controls.retain(|(c, _)| matches!(c, Control::Result(_)));
        }
        let (slack, sideways, sign) = (4.0 * self.scale, dx != 0.0, dx + dy);
        // From where to where it is along the way, and across it.
        let spans = |r: UiRect| {
            let (across, down) = ([r.x, r.right()], [r.y, r.bottom()]);
            if sideways { (across, down) } else { (down, across) }
        };
        let middle = |[a, b]: [f32; 2]| (a + b) * 0.5;
        let past = |a: [f32; 2], b: [f32; 2]| {
            if sign > 0.0 { b[0] >= a[1] - slack } else { b[1] <= a[0] + slack }
        };
        let (own_way, own_side) = spans(from);
        // How far each is, one off the way there counting for more. `None`: it is not that way.
        let far = |r: UiRect, anywhere: bool| {
            let (way, side) = spans(r);
            let ahead = (middle(way) - middle(own_way)) * sign;
            let aside = (side[0] - own_side[1]).max(own_side[0] - side[1]);
            let drift = (middle(side) - middle(own_side)).abs();
            // Beside it is in the same row, and not only up against it.
            let in_line = aside <= if sideways { -slack } else { 0.0 };
            let there = in_line || anywhere || (!sideways && past(own_way, way));
            (ahead > slack && there).then_some(ahead + aside.max(0.0) * 3.0 + drift * 0.3)
        };
        let nearest = |all: &mut dyn Iterator<Item = (Control, UiRect)>, anywhere: bool| {
            all.filter_map(|(c, r)| Some((c, far(r, anywhere)?)))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(c, _)| c)
        };
        let here = self.area_of(active);
        let own = |c: Control| c != active && self.area_of(c) == here;
        let rows = self.scrolls(active);
        let mut row = controls.iter().copied().filter(|&(c, _)| rows && own(c) && self.scrolls(c));
        let to = nearest(&mut row, false);
        // From anywhere else there is only what is in sight, and as much of it as is.
        let view = self.view_rect();
        for (_, r) in controls.iter_mut().filter(|(c, _)| self.scrolls(*c)) {
            let (top, end) = (r.y.max(view.y), r.bottom().min(view.bottom()));
            (r.y, r.h) = (top, end - top);
        }
        controls.retain(|(_, r)| r.h > 0.0);
        let to = to.or_else(|| nearest(&mut controls.iter().copied().filter(|at| own(at.0)), false)).or_else(|| {
            let reach = |area: Area| {
                let all = controls.iter().filter(|(c, _)| self.area_of(*c) == area);
                all.map(|(_, r)| spans(*r).0).reduce(|a, b| [a[0].min(b[0]), a[1].max(b[1])])
            };
            let from = reach(here)?;
            let [there, other] = match here {
                Area::Page => [Area::Column, Area::Bar],
                Area::Column => [Area::Page, Area::Bar],
                Area::Bar => [Area::Page, Area::Column],
            }
            .map(|area| reach(area).is_some_and(|there| past(from, there)).then_some(area));
            let lies_there = |c: Control| [there, other].contains(&Some(self.area_of(c)));
            nearest(&mut controls.iter().copied().filter(|at| lies_there(at.0)), true)
        });
        if to.is_some() {
            self.point_at(to);
            self.show_active();
        }
    }

    fn step_in_order(&mut self, back: bool) {
        self.by_keys = true;
        let controls = self.controls();
        let count = controls.len();
        if count == 0 {
            return;
        }
        let at = self
            .active
            .and_then(|active| controls.iter().position(|(c, _)| *c == active));
        let next = match (at, back) {
            (None, false) => 0,
            (None, true) => count - 1,
            (Some(at), false) => (at + 1) % count,
            (Some(at), true) => (at + count - 1) % count,
        };
        self.point_at(Some(controls[next].0));
        self.show_active();
    }

    /// The keys while the power button is split: they stay among its options, as in a menu. Whether
    /// `vk` was one of them.
    fn split_key(&mut self, vk: u16, shift: bool) -> bool {
        let count = POWER_CHOICES.len() + 1;
        let own = |at: usize| POWER_CHOICES.get(at).copied().unwrap_or(Control::Power);
        let at = (0..count).find(|&at| self.active == Some(own(at)));
        let back = vk == VK_LEFT.0 || vk == VK_UP.0 || (vk == VK_TAB.0 && shift);
        let next = vk == VK_RIGHT.0 || vk == VK_DOWN.0 || vk == VK_TAB.0;
        let to = if vk == VK_ESCAPE.0 {
            self.by_keys = true;
            self.set_split(false);
            self.point_at(Some(Control::Power));
            return true;
        } else if vk == VK_HOME.0 {
            0
        } else if vk == VK_END.0 {
            count - 1
        } else if back {
            at.map_or(count - 1, |at| (at + count - 1) % count)
        } else if next {
            at.map_or(0, |at| (at + 1) % count)
        } else {
            return false;
        };
        // The ring comes with the first key, even onto what was pointed at already.
        self.by_keys = true;
        self.mark(self.split_room());
        self.point_at(Some(own(to)));
        true
    }

    /// The tab beside the one shown, round and round.
    fn step_tab(&mut self, back: bool) -> PanelAction {
        let tabs = &self.choice.tabs;
        let at = match self.page {
            Page::Tab(tab) => tabs.iter().position(|&own| own == tab),
            _ => Some(0),
        };
        let next = match at {
            Some(at) => (if back { at + tabs.len() - 1 } else { at + 1 }) % tabs.len(),
            // From the bar by itself, the first or the last.
            None if back => tabs.len() - 1,
            None => 0,
        };
        let tab = tabs[next];
        self.go(Page::Tab(tab))
    }

    fn launch(&self, at: Option<&usize>) -> PanelAction {
        match at {
            Some(&i) => {
                PanelAction::Close(PanelOutcome::LaunchApp(self.catalog[i].target.clone()))
            }
            None => PanelAction::None,
        }
    }

    fn open_result(&self, at: usize) -> PanelAction {
        let Some(entry) = self.results.get(at) else {
            return PanelAction::None;
        };
        PanelAction::Close(match &entry.action {
            SpotlightAction::CopyText(text) => {
                copy_text_to_clipboard(text);
                PanelOutcome::Closed
            }
            SpotlightAction::OpenFinderPath(path) => PanelOutcome::OpenFinderFolder(path.clone()),
            SpotlightAction::LaunchTarget(target) => PanelOutcome::LaunchApp(target.clone()),
            action => PanelOutcome::SpotlightAction(action.clone()),
        })
    }

    fn choose_chip(&mut self, at: usize) -> PanelAction {
        // Without one for them all, the chosen one is let go of by pressing it again.
        let chosen = self.chosen_chip();
        let at = if chosen == Some(at) && self.without_all() == 1 { 0 } else { at + self.without_all() };
        match self.page {
            Page::Tab(LauncherTab::Apps) => {
                self.kind = at.checked_sub(1).and_then(|at| self.kinds.get(at).copied());
                self.sort_catalog();
            }
            Page::Tab(LauncherTab::Files) => {
                self.files_of = FileKind::ALL.get(at).copied().unwrap_or(FileKind::All);
                self.sort_files();
            }
            _ => {}
        }
        self.aim_chip(chosen.is_none());
        self.scroll = Spring1D::new(0.0);
        PanelAction::Redraw
    }

    /// How many of the chips are left out: by itself, as on the Mac, the one for them all.
    fn without_all(&self) -> usize {
        usize::from(self.plan.style.floats())
    }

    /// Which chip is chosen, on a page that has them.
    fn chosen_chip(&self) -> Option<usize> {
        let at = match self.page {
            Page::Tab(LauncherTab::Files) => {
                FileKind::ALL.iter().position(|&kind| kind == self.files_of)
            }
            _ => self.kind.and_then(|kind| {
                let at = self.kinds.iter().position(|&own| own == kind);
                at.map(|at| at + 1)
            }),
        };
        at.unwrap_or(0).checked_sub(self.without_all())
    }

    /// Sends the drop to the chosen chip, its front ahead of its back, or has it there at once.
    fn aim_chip(&mut self, appearing: bool) {
        let Some(&r) = self.chosen_chip().and_then(|at| self.chips.get(at)) else {
            return;
        };
        self.chip_right = r.x > self.chip[0].target;
        send(&mut self.chip[0], r.x, appearing);
        send(&mut self.chip[1], r.right(), appearing);
    }

    fn activate(&mut self, control: Control) -> PanelAction {
        match control {
            Control::Back if self.plan.style.floats() => self.go(Page::Tab(LauncherTab::Home)),
            Control::Pages => self.pages_menu(),
            Control::Back | Control::Cancel => self.back(false).unwrap_or(PanelAction::None),
            Control::More(tab) | Control::Tab(tab) => self.go(Page::Tab(tab)),
            Control::Chip(at) => self.choose_chip(at),
            Control::App(i) => match self.page {
                Page::Tab(LauncherTab::Apps) => self.launch(self.apps.get(i)),
                _ => self.launch(self.most_used.get(i)),
            },
            Control::File(i) => match self.page {
                Page::Tab(LauncherTab::Files) => self.launch(self.files.get(i)),
                _ => self.launch(self.recents.get(i)),
            },
            Control::Deed(deed) => deed.run(&mut self.side),
            Control::Clip(i) => {
                if let Some(&at) = self.clips.get(i) {
                    copy_text_to_clipboard(&self.catalog[at].target);
                }
                PanelAction::Close(PanelOutcome::Closed)
            }
            Control::ClearClips => {
                let clear = SpotlightAction::ClearClipboardHistory;
                PanelAction::Close(PanelOutcome::SpotlightAction(clear))
            }
            Control::Result(i) => self.open_result(i),
            Control::AccountSettings => {
                let target = "ms-settings:yourinfo".to_owned();
                PanelAction::Close(PanelOutcome::SpotlightAction(SpotlightAction::LaunchTarget(target)))
            }
            Control::Account => match self.page {
                Page::Account | Page::Confirm(PowerAction::SignOut) if !self.searching() => {
                    let first = self.choice.tabs[0];
                    self.go(Page::Tab(first))
                }
                _ => self.go(Page::Account),
            },
            Control::Power => {
                self.set_split(!self.split.is_open());
                PanelAction::None
            }
            Control::Choose(action) => match action {
                PowerAction::Lock | PowerAction::Sleep => {
                    PanelAction::Close(PanelOutcome::Power(action))
                }
                PowerAction::Restart | PowerAction::ShutDown | PowerAction::SignOut => {
                    self.go(Page::Confirm(action))
                }
            },
            Control::Confirm => match self.page {
                Page::Confirm(action) => PanelAction::Close(PanelOutcome::Power(action)),
                _ => PanelAction::None,
            },
            Control::Part(part) => self.side.press(part),
        }
    }

    /// The pages there are, the one open marked.
    fn pages_menu(&mut self) -> PanelAction {
        let words = settings_strings(self.lang);
        let row = |(at, &tab): (usize, &LauncherTab)| GlassMenuEntry::Item {
            id: LAUNCHER_CTX_PAGE + at as u32,
            label: tab.label(words).to_string(),
            icon: GlassMenuIcon::None,
            shortcut_text: None,
            checked: self.page == Page::Tab(tab),
            destructive: false,
            enabled: true,
        };
        let entries = self.choice.tabs.iter().enumerate().map(row).collect();
        let [_, button] = self.page_buttons();
        self.context_target = Some(LauncherContextTarget::Pages);
        PanelAction::ContextMenu { x: button.x, y: button.bottom(), entries }
    }

    // ---- Pictures ------------------------------------------------------------------------

    /// The icon of `target`, asked for when it is not here yet.
    fn icon(&mut self, target: &str, is_dir: bool, size: u32) -> Option<Arc<IconBitmap>> {
        let key = (target.to_owned(), size);
        if let Some(icon) = self.icons.get(&key) {
            return Some(Arc::clone(icon));
        }
        if !self.asked.insert(key.clone()) {
            return None;
        }
        let kept = ICONS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .cloned();
        if let Some(icon) = kept {
            self.icons.insert(key, Arc::clone(&icon));
            return Some(icon);
        }
        if let Some(worker) = &self.worker {
            worker.enqueue(StackIconJob {
                generation: u64::from(size),
                path: key.0,
                is_dir,
                size,
            });
        }
        None
    }

    /// How wide the files' pictures are read.
    fn look_side(&self) -> u32 {
        (self.plan.files.cell_w * self.scale).ceil().clamp(64.0, 512.0) as u32
    }

    /// What is in the file behind `link`: as it was the last time, and read again once.
    fn look_of(&mut self, link: &str) -> Option<FileLook> {
        self.look_at(link, self.look_side())
    }

    /// The same, its picture `side` pixels wide.
    fn look_at(&mut self, link: &str, side: u32) -> Option<FileLook> {
        // Its icon and its picture are never asked for under the same key: no app is `?`.
        let key = (format!("?{link}"), side);
        if self.asked.insert(key) {
            if let Some(reader) = &self.reader {
                reader.ask(link, side);
            }
            if !self.looks.contains_key(link)
                && let Some(look) = files::kept(link, side)
            {
                self.looks.insert(link.to_owned(), look);
            }
        }
        self.looks.get(link).cloned()
    }

    // ---- The glass -----------------------------------------------------------------------

    /// The Dock in pixels from the card's top-left.
    fn dock_here(&self) -> DockGlass {
        let (cx, cy) = (self.card.x as f32, self.card.y as f32);
        let shift = |[x, y, w, h]: [f32; 4]| [x - cx, y - cy, w, h];
        DockGlass {
            now: shift(self.dock.now),
            rest: shift(self.dock.rest),
            ..self.dock
        }
    }

    fn glass(&self) -> Pour {
        let UiRect { x, y, w, h } = self.pane();
        let (open, corner) = (self.open.value, self.plan.corner);
        if self.plan.style.floats() {
            return alone([x, y, w, h], open, corner, self.scale);
        }
        pour([x, y, w, h], corner, self.dock_here(), open, self.scale)
    }

    /// The raised pieces of glass, each over those before it.
    fn raised(&self) -> Vec<Raised> {
        let s = self.scale;
        let piece = |r: UiRect, radius: f32, place: CardPlace| Raised {
            r,
            radius,
            place,
            lift: 0.0,
            dyed: 0.0,
        };
        let corner = self.plan.card_radius * s;
        let cards = self.side.glass(&self.side_cards(), corner, s).into_iter();
        let mut all: Vec<_> = cards
            .map(|(r, radius, dyed)| Raised {
                dyed,
                ..piece(r, radius, CardPlace::Still)
            })
            .collect();
        let side = self.plan.side.map(|r| self.px(r));
        all.extend(side.map(|r| piece(r, SIDE_CORNER * s, CardPlace::Still)));
        // By itself the bar is all field, and in the sidebar the account is one of its rows.
        let field = (!self.plan.style.floats()).then_some(self.plan.field);
        let account = self.plan.account.filter(|_| side.is_none());
        let bar = [field, self.plan.tab_bar, account];
        all.extend(bar.into_iter().flatten().map(|r| {
            // The field is let into the glass: one writes in it. The others lie on it.
            let lift = if Some(r) == field { -1.0 } else { 0.0 };
            let yields = Some(r) == account;
            let r = self.px(r);
            let place = if yields { CardPlace::Yielding } else { CardPlace::Still };
            Raised { lift, ..piece(r, r.h * 0.5, place) }
        }));
        if self.searching() {
            return all;
        }
        let view = self.view_rect();
        let seen = |r: &UiRect| r.bottom() > view.y && r.y < view.bottom();
        match self.page {
            Page::Tab(LauncherTab::Clipboard) => {
                let (grid, count) = self.cells().unwrap_or_default();
                let cells = (0..count).map(|at| self.cell_now(&grid, at));
                all.extend(
                    cells
                        .filter(seen)
                        .map(|r| piece(r, 22.0 * s, CardPlace::Scrolled)),
                );
            }
            Page::Tab(LauncherTab::Actions) => {
                let tiles = self.tiles().into_iter().filter(|(_, r)| seen(r));
                all.extend(tiles.map(|(_, r)| {
                    piece(r, deeds::corner(r.h / s) * s, CardPlace::Scrolled)
                }));
            }
            Page::Tab(LauncherTab::Apps | LauncherTab::Files) => {
                let chips = self.chips.iter();
                let round = self.plan.chip_radius * s;
                all.extend(chips.map(|&r| piece(r, round, CardPlace::OnPage)));
                let chosen = self.chosen_chip().and_then(|_| self.chips.first());
                all.extend(chosen.map(|first| {
                    let [left, right] = self.chip.map(|spring| spring.value);
                    let r = UiRect::new(left, first.y, (right - left).max(first.h), first.h);
                    Raised {
                        lift: 1.0,
                        ..piece(r, round, CardPlace::OnPage)
                    }
                }));
            }
            Page::Account => all.extend((0..self.choices().len()).map(|i| {
                piece(self.choice_rect(i), corner, CardPlace::OnPage)
            })),
            Page::Confirm(_) => all.extend((0..2).map(|i| {
                let r = self.answer_rect(i);
                piece(r, r.h * 0.5, CardPlace::OnPage)
            })),
            Page::Tab(LauncherTab::Home) => {}
        }
        all
    }

    /// How far what is behind its glass is to be blurred, in DIPs: as chosen, or as macOS's is.
    fn own_blur(&self) -> f32 {
        if self.blur_dynamic { OWN_BLUR } else { (MOST_BLUR * self.blur).max(LEAST_BLUR) }
    }

    /// How far what is behind is blurred now, in pixels, and how much of it is drawn so around
    /// the glass: with the display blurred, all of it at once, further and further as it opens.
    fn blur_now(&self) -> (f32, f32) {
        if !self.blur_around {
            return (self.own_blur() * self.scale, 0.0);
        }
        let open = smoothstep(0.0, 0.92, self.open.value);
        let most = self.own_blur().max(LEAST_AROUND) * self.scale;
        // Hardly blurred it looks as it is, so all of it can be drawn so early on.
        (most * open, smoothstep(0.0, 0.08, open))
    }

    /// What the Dock draws of this moment.
    fn pour_now(&self) -> Pouring {
        let glass = self.glass();
        if self.plan.style.floats() {
            // It is nowhere near it: they only share the blur.
            let (blur, blurred) = self.blur_now();
            let blur = if blurred > 0.0 { blur } else { 0.0 };
            return Pouring { blur, blurred, moving: !self.open.is_settled(), ..Pouring::default() };
        }
        let (cx, cy) = (self.card.x as f32, self.card.y as f32);
        let on_screen = |tile: GlassTile| GlassTile {
            center: [tile.center[0] + cx, tile.center[1] + cy],
            ..tile
        };
        let (blur, blurred) = self.blur_now();
        Pouring {
            blur: if blurred > 0.0 { blur } else { 0.0 },
            blurred,
            body: on_screen(glass.body),
            neck: on_screen(glass.fuse.neck),
            blend: if glass.fuse.blend > 0.5 { glass.fuse.blend } else { 0.0 },
            moving: !self.open.is_settled(),
        }
    }

    fn face(&self) -> GlassFace {
        let s = self.scale;
        let [x, y, light] = self.glow.map(|spring| spring.value);
        let ([slid, shown], going) = self.turning();
        let (page, view) = (self.page_place(), self.view_rect());
        let (blur, around) = self.blur_now();
        let mut face = GlassFace {
            calm: 1.0,
            frost: 1.0,
            blur,
            around,
            tip: self.tip_room().map_or([0.0; 4], |r| [r.x, r.y, r.right(), r.bottom()]),
            glow: [x, y, GLOW_RADIUS * s, light.clamp(0.0, 1.0)],
            page: [page.x, page.y, page.right(), page.bottom()],
            slid,
            shown,
            view: [view.y, view.bottom()],
            fades: self.scroll_fades(),
            going,
            edge: PAGE_EDGE * s,
            dye: self.side.dye.now(),
            drop: self.tab_drop(),
            split: self.plan.power.map(|r| self.split.glass(self.px(r), s)).unwrap_or_default(),
            ..GlassFace::default()
        };
        if let Some(leaving) = &self.leaving {
            face.going_view = leaving.view;
            face.going_fades = leaving.fades;
        }
        let gone = self.leaving.iter().flat_map(|leaving| &leaving.cards);
        let gone = gone.map(|&card| Raised {
            place: match card.place {
                CardPlace::Scrolled => CardPlace::GoingScrolled,
                _ => CardPlace::Going,
            },
            ..card
        });
        for raised in self.raised().into_iter().chain(gone) {
            let r = raised.r;
            let half = [r.w * 0.5, r.h * 0.5];
            let tile = GlassTile {
                center: [r.cx(), r.cy()],
                half_size: half,
                radius: raised.radius.min(half[0]).min(half[1]),
                lift: raised.lift,
            };
            face.lay(tile, raised.place, raised.dyed);
        }
        face
    }

    /// The chosen tab's button, when a tab is what is shown; by its place in the plan, wherever a panel by
    /// itself has it now.
    fn chosen_tab(&self) -> Option<UiRect> {
        let shown = self.page;
        // By itself it shows them only while none of them is open.
        let tabs = self.plan.tabs.iter().filter(|_| !self.plan.style.floats());
        let mut chosen = tabs.filter(|&&(tab, _)| !self.searching() && shown == Page::Tab(tab));
        chosen.next().map(|&(_, r)| self.px(r))
    }

    /// Sends the drop to the chosen tab.
    fn aim_drop(&mut self) {
        let Some(r) = self.chosen_tab() else {
            self.drop[2].set_target(0.0);
            return;
        };
        let appearing = self.drop[2].value < 0.02 || !self.animated;
        // Across a row of tabs, or down a column of them.
        let at = if self.plan.side.is_some() { r.cy() } else { r.cx() };
        send(&mut self.drop[0], at, appearing);
        send(&mut self.drop[1], at, appearing);
        self.drop[2].set_target(1.0);
    }

    fn tab_drop(&self) -> GlassDrop {
        let Some(&(_, r)) = self.plan.tabs.first() else {
            return GlassDrop::default();
        };
        let r = self.px(r);
        let [lead, tail, shown] = self.drop.map(|spring| spring.value);
        let shown = shown.clamp(0.0, 1.0);
        if self.plan.side.is_some() {
            // As wide as its column, it only draws out from one row to the next.
            let small = 0.94 + 0.06 * shown;
            let tall = (r.h + (lead - tail).abs()) * 0.5 * small;
            let end = [r.cx(), (lead + tail) * 0.5, r.w * 0.5 * small, tall];
            let radius = SIDE_ROW_CORNER * self.scale;
            return GlassDrop {
                lead: end,
                tail: end,
                lead_radius: radius,
                tail_radius: radius,
                waist: tall,
                alpha: shown,
            };
        }
        let [lead, tail] = [lead, tail].map(|x| x - self.pane().x);
        // A little larger than the bar it lies on, as a lens laid over it.
        let over = match self.plan.style {
            LauncherStyle::Classic => TAB_LENS,
            LauncherStyle::Bar => ROW_TAB_LENS,
            _ => 0.0,
        } * self.scale;
        let (half_w, half_h) = (r.w * 0.5 + over, r.h * 0.5 + over);
        // Drawn out it thins, as a drop does.
        let apart = (lead - tail).abs() / r.w;
        let tall = half_h * (1.0 - 0.10 * apart.min(1.0));
        // Its ends still over each other, it has no waist yet.
        let waist = 1.0 - 0.42 * smoothstep(0.25, 1.1, apart);
        let small = 0.86 + 0.14 * shown;
        let end = |x: f32| [x, r.cy(), half_w * small, tall * small];
        GlassDrop {
            lead: end(lead),
            tail: end(tail),
            lead_radius: tall * small,
            tail_radius: tall * small,
            waist: tall * small * waist,
            alpha: shown,
        }
    }

    /// Where the raised drop belongs now: its box and its corner radius.
    fn lens_target(&self) -> Option<(UiRect, f32)> {
        let s = self.scale;
        let control = self.active?;
        let r = self.rect_of(control)?;
        // Cut where the page's view ends, as what is in it.
        let cut = |r: UiRect, radius: f32| {
            if !self.scrolls(control) {
                return Some((r, radius));
            }
            let view = self.view_rect();
            let (top, bottom) = (r.y.max(view.y), r.bottom().min(view.bottom()));
            let shown = UiRect::new(r.x, top, r.w, bottom - top);
            (shown.h > 8.0 * s).then_some((shown, radius))
        };
        match control {
            Control::App(_) if self.plan.style.floats() => {
                let (r, radius) = self.around_icon(r);
                cut(r, radius)
            }
            Control::Result(at) if at < self.found_tiles().1 => Some(self.around_icon(r)),
            Control::App(_) => cut(r.inflate(-2.0 * s), 24.0 * s),
            Control::File(_) | Control::Clip(_) => cut(r, 22.0 * s),
            // It has no glass to see a drop on.
            Control::Deed(Deed::Wallpaper) => None,
            Control::Deed(_) => cut(r, deeds::corner(r.h / s) * s),
            Control::Result(_) => Some((r.inflate(-s), 18.0 * s)),
            // Those have glass of their own, which rises to the pointer.
            control if Self::of_split(Some(control)) => None,
            Control::Choose(_) | Control::AccountSettings => Some((r, self.plan.card_radius * s)),
            // The drop is under the chosen one already; the keyboard is seen on it all the same.
            Control::Tab(tab) if self.page == Page::Tab(tab) && !self.searching() && !self.by_keys => None,
            Control::Tab(_) => {
                let within = |by: f32| (r.inflate(-by * s), r.h * 0.5 - by * s);
                Some(match self.plan.style {
                    LauncherStyle::Classic => within(4.0),
                    LauncherStyle::Bar => within(-ROW_TAB_LENS),
                    LauncherStyle::Sidebar => (r, SIDE_ROW_CORNER * s),
                    _ => within(0.0),
                })
            }
            Control::Part(part) if self.side.paints(part) => None,
            Control::Part(Part::Clock) => Some((r, self.plan.card_radius * s)),
            Control::Part(Part::Coming(_)) => Some((r, 20.0 * s)),
            Control::Chip(_) => Some((r, self.plan.chip_radius * s)),
            _ => Some((r, r.h * 0.5)),
        }
    }

    /// Sends the raised drop to the selection; one just appearing starts there.
    fn aim_lens(&mut self) {
        self.split.point_at(self.active.filter(|_| !self.closing), self.pressed.is_some());
        let target = self.lens_target().filter(|_| !self.closing);
        let Some((r, radius)) = target else {
            self.lens[4].set_target(0.0);
            return;
        };
        // Held down, it gives a little.
        let press = if self.pressed.is_some() {
            2.5 * self.scale
        } else {
            0.0
        };
        let to = [r.cx(), r.cy(), r.w * 0.5 - press, r.h * 0.5 - press];
        let appearing = self.lens[4].value < 0.02;
        for (spring, to) in self.lens.iter_mut().zip(to) {
            send(spring, to, appearing);
        }
        self.lens_radius = radius;
        self.lens[4].set_target(1.0);
    }

    fn tell_dock(&self) {
        if let Some(pouring) = &self.pouring {
            pouring.publish(self.pour_now());
        }
    }

    fn dock_sliding(&self) -> bool {
        self.dock.now != self.dock.rest && Instant::now() < self.dock_until
    }

    /// Whether nothing of the page or of the column is in `clip`, the panel's top-left being at `at`.
    fn is_off_page(&self, clip: [f32; 4], at: (f32, f32)) -> bool {
        let s = self.scale;
        match (self.plan.style, self.plan.side, self.plan.account) {
            (LauncherStyle::Classic, _, Some(account)) => {
                clip[1] >= at.1 + self.px(account).y - 8.0 * s - 1.0
            }
            (_, Some(side), _) => clip[2] <= at.0 + self.px(side).right() + 1.0,
            // What is pointed at reaches a little out of the page.
            _ => clip[3] <= at.1 + self.page_rect().y - 7.0 * s,
        }
    }

    /// Whether the column shows the time, or what is timed by it.
    fn tells_time(&self) -> bool {
        let timed = [LauncherCard::Clock, LauncherCard::Upcoming];
        timed.into_iter().any(|card| self.side_card(card).is_some())
    }
}

impl GlassPanelController for LauncherPanel {
    fn supports_scrub(&self) -> bool {
        false
    }

    fn size_dip(&self) -> (f32, f32) {
        (self.plan.w, self.plan.h)
    }

    fn corner_radius_dip(&self) -> f32 {
        self.plan.corner
    }

    fn insists_on_foreground(&self) -> bool {
        true
    }

    fn card_origin(&self) -> Option<(i32, i32)> {
        Some((self.card.x, self.card.y))
    }

    fn window_pads(&self) -> Option<[i32; 4]> {
        let (display, card) = (self.display, self.card);
        let whole = [
            card.x - display.x,
            card.y - display.y,
            display.right() - card.right(),
            display.bottom() - card.bottom(),
        ];
        if self.blur_around {
            return Some(whole.map(|pad| pad.max(0)));
        }
        if self.plan.style.floats() {
            // All of its shadow, which falls downwards.
            let room = [44.0, 26.0, 44.0, 62.0].map(|pad: f32| (pad * self.scale).round() as i32);
            return Some(std::array::from_fn(|side| room[side].min(whole[side].max(0))));
        }
        let shadow = (28.0 * self.scale).round() as i32;
        // Only as far over the Dock as they are joined, so it keeps its clicks; all the way to
        // the display's edge when the Dock is still to come in from there.
        let joined = ((GAP + 8.0) * self.scale).round() as i32;
        let side = match self.dock.side {
            DockSide::Left => 0,
            DockSide::Right => 2,
            DockSide::Bottom => 3,
        };
        let mut pads = [shadow; 4];
        pads[side] = if self.dock.now == self.dock.rest {
            joined
        } else {
            whole[side].max(joined)
        };
        Some(pads)
    }

    fn passes_click(&self, lx: f32, ly: f32) -> bool {
        let [x, y, w, h] = self.dock_here().now;
        UiRect::new(x, y, w, h).contains(lx, ly)
    }

    fn morphs_open(&self) -> bool {
        // By itself it comes out of nothing, and fades in.
        !self.plan.style.floats()
    }

    fn clips_to_body(&self) -> bool {
        false
    }

    fn fades_closing(&self) -> bool {
        false
    }

    fn glass_body(&self) -> Option<GlassTile> {
        Some(self.glass().body)
    }

    fn glass_fuse(&self) -> Option<GlassFuse> {
        let mut fuse = self.glass().fuse;
        let [x, y, w, h, shown] = self.lens.map(|spring| spring.value);
        let half = [w.max(1.0), h.max(1.0)];
        fuse.lens = GlassTile {
            center: [x, y],
            half_size: half,
            radius: self.lens_radius.min(half[0]).min(half[1]),
            lift: shown.clamp(0.0, 1.0) * smoothstep(0.75, 1.0, self.open.value),
        };
        Some(fuse)
    }

    fn glass_face(&self) -> Option<GlassFace> {
        Some(self.face())
    }

    fn without_gpu(&mut self) {
        self.draws_cards = true;
    }

    fn on_open(&mut self, animated: bool, _card: (i32, i32)) {
        self.holds_dock = Some(if self.plan.style.floats() {
            OpenLauncher::alone_on(self.display)
        } else {
            OpenLauncher::on(self.display)
        });
        self.pouring = Some(PouringGlass::on(self.display));
        set_launcher_window(self.window);
        if !animated {
            self.open = Spring1D::new(1.0);
        }
        self.open.set_target(1.0);
        self.tell_dock();
    }

    fn on_shown(&mut self) {
        keep_behind_dock(self.window, self.display);
    }

    fn on_close(&mut self) -> Option<f32> {
        self.closing = true;
        self.open.set_target(0.0);
        self.glow[2].set_target(0.0);
        self.aim_lens();
        // A Dock that came for this goes with it.
        self.holds_dock = None;
        self.dock_until = Instant::now() + DOCK_SLIDE;
        // By itself it just fades out.
        (!self.plan.style.floats()).then_some(CLOSE_S)
    }

    fn wake_with(&mut self, wake: PanelWake) {
        self.window = wake.0;
        self.worker = Some(StackIconWorker::start(wake));
        self.reader = Some(FileReader::start(wake));
        read_profile(wake);
        if !self.plan.cards.is_empty() || self.choice.tabs.contains(&LauncherTab::Actions) {
            let plays = self.side_card(LauncherCard::Music).is_some();
            let acts = self.choice.tabs.contains(&LauncherTab::Actions);
            self.side.go_live(plays, acts, wake);
        }
        if self.choice.tabs.contains(&LauncherTab::Actions) {
            let path = crate::wallpaper::current_wallpaper_info().0;
            self.wallpaper = path.map(|path| path.to_string_lossy().into_owned());
        }
        self.updates.wake_by(move || wake.wake());
    }

    fn on_wake(&mut self) -> bool {
        if self.closing {
            return false;
        }
        let mut came = self.take_updates() | self.side.take_news() | self.take_profile();
        if let Some(worker) = &self.worker {
            while let Ok((size, path, icon)) = worker.rx.try_recv() {
                let (key, icon) = ((path, size as u32), Arc::new(icon));
                let mut kept = ICONS.lock().unwrap_or_else(PoisonError::into_inner);
                if kept.len() >= ICONS_KEPT {
                    kept.clear();
                }
                kept.insert(key.clone(), Arc::clone(&icon));
                drop(kept);
                self.icons.insert(key, icon);
                came = true;
            }
        }
        let mut read = false;
        while let Some((link, look)) = self.reader.as_ref().and_then(|r| r.read.try_recv().ok()) {
            self.covers.remove(&link);
            self.covers.remove(tiles::WALLPAPER);
            self.looks.insert(link, look);
            read = true;
        }
        // Now that they are known, a folder may belong among the folders.
        if read && self.pressed.is_none() && self.files_of != FileKind::All {
            self.sort_files();
            self.scroll_to(self.scroll.target);
        }
        came | read
    }

    fn wants_timer_ms(&self) -> Option<u32> {
        if self.closing || !self.tells_time() {
            return None;
        }
        let counts = self.side_card(LauncherCard::Upcoming).is_some() && self.side.counts_down();
        let every = if counts { 1_000 } else { 60_000 };
        let now_ms = spotlight_now_snapshot().1;
        Some((every - now_ms % every) as u32 + SECOND_SLACK_MS)
    }

    fn on_timer(&mut self) -> bool {
        self.now = spotlight_now_snapshot();
        self.side.look_ahead(&self.calendar, &self.runtime, self.now);
        self.mark(self.side_card(LauncherCard::Clock));
        self.mark(self.side_card(LauncherCard::Upcoming));
        // Only they are drawn again, with a frame of their own.
        false
    }

    fn page_left(&mut self) -> Option<PageLeft> {
        self.left.take()
    }

    fn is_animating(&self) -> bool {
        let springs = [&self.open, &self.scroll, &self.entering, &self.dial, &self.tabs_in];
        let moving = springs
            .into_iter()
            .chain(&self.lens)
            .chain(&self.drop)
            .chain(&self.chip)
            .chain(&self.glow)
            .chain(&self.grown)
            .any(|spring| !spring.is_settled());
        let parts = self.side.is_moving() || self.split.is_moving();
        moving || parts || self.stale.is_dirty() || self.dock_sliding()
    }

    fn animate_dirty(&mut self, dt: f32) -> ContentDirty {
        if let Some(dock) = dock_glass_on(self.display) {
            self.dock = dock;
        }
        let spring = if self.closing {
            CLOSE_SPRING
        } else {
            OPEN_SPRING
        };
        self.open.step(dt, spring);
        keep_behind_dock(self.window, self.display);
        self.tell_dock();
        let (left, right) = if self.chip_right {
            (DROP_TAIL, DROP_LEAD)
        } else {
            (DROP_LEAD, DROP_TAIL)
        };
        self.chip[0].step(dt, left);
        self.chip[1].step(dt, right);
        let scrolls = !self.scroll.is_settled();
        self.scroll.step(dt, SCROLL_SPRING);
        self.entering.step(dt, PAGE_SPRING);
        if self.entering.is_settled() {
            self.leaving = None;
            self.left = None;
        }
        self.drop[0].step(dt, DROP_LEAD);
        self.drop[1].step(dt, DROP_TAIL);
        self.drop[2].step(dt, LENS_SPRING);
        for spring in &mut self.glow {
            spring.step(dt, GLOW_SPRING);
        }
        if !self.tabs_in.is_settled() {
            self.tabs_in.step(dt, GLOW_SPRING);
            self.mark(Some(self.field_rect()));
        }
        let acts = self.page == Page::Tab(LauncherTab::Actions) && !self.searching();
        if !self.dial.is_settled() {
            self.dial.step(dt, DROP_TAIL);
            self.mark(acts.then(|| self.dial_rects().0));
        }
        if self.side.is_moving() {
            if self.side.dye.is_moving() {
                self.mark(self.side_card(LauncherCard::Music));
            }
            self.side.step(dt);
            if acts {
                for deed in [Deed::Look, Deed::Focus] {
                    self.mark(self.rect_of(Control::Deed(deed)));
                }
            }
            for card in [LauncherCard::Controls, LauncherCard::Levels] {
                self.mark(self.side_card(card).map(|r| r.inflate(6.0 * self.scale)));
            }
        }
        if self.split.is_moving() {
            // Its signs and its names ride on the glass; a drop that only rises has none to move.
            let parting = self.split.is_parting();
            self.split.step(dt);
            if parting || (self.by_keys && Self::of_split(self.active)) {
                self.mark(self.split_room());
            }
        }
        if self.grown.iter().any(|spring| !spring.is_settled()) {
            for spring in &mut self.grown {
                spring.step(dt, GROW_SPRING);
            }
            // What is in the bar goes with its two ends.
            let bar = UiRect::new(0.0, 0.0, self.card.width as f32, (ALONE_BAR_H + 1.0) * self.scale);
            self.mark(Some(bar));
            self.aim_lens();
        }
        if scrolls {
            // The raised drop stays on what it is on as the page slides under it.
            self.aim_lens();
            // The page, and the scroll bar beside it.
            self.mark(Some(self.page_rect().inflate(13.0 * self.scale)));
        }
        for spring in &mut self.lens {
            spring.step(dt, LENS_SPRING);
        }
        std::mem::replace(&mut self.stale, ContentDirty::None)
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, _hover_pt: Option<(f32, f32)>) {
        self.stale = ContentDirty::None;
        if self.draws_cards {
            let shut = self.split.room_left() > 0.5;
            for raised in self.raised().into_iter().filter(|r| shut || r.place != CardPlace::Yielding) {
                c.draw_card(raised.r, raised.radius, raised.lift > 0.0);
                if raised.dyed > 0.0 {
                    let [r, g, b, _] = self.side.dye.now().map(|part| (part * 255.0) as u8);
                    c.fill_rounded_rect(raised.r, raised.radius, (r, g, b), raised.dyed * 0.9);
                }
            }
            if let Some(r) = self.chosen_tab() {
                let r = UiRect::new(r.x - self.pane().x, r.y, r.w, r.h).inflate(-4.0 * self.scale);
                c.draw_card(r, r.h * 0.5, true);
            }
        }
        // The page is not drawn again for what only the bar beside it does.
        if c.clip.is_some_and(|clip| self.is_off_page(clip, (c.ox, c.oy))) {
            self.draw_bar(c);
            self.draw_tip(c);
            return;
        }
        self.draw_page(c);
        let active = match self.active {
            Some(Control::Part(part)) => Some(part),
            _ => None,
        };
        let cards = self.side_cards();
        self.side.draw(c, &cards, self.now.0, active);
        self.draw_bar(c);
        self.draw_tip(c);
    }

    fn on_hover(&mut self, pt: Option<(f32, f32)>) {
        self.hovered = pt.is_some_and(|(x, y)| self.pane().contains(x, y)) && !self.closing;
        self.aim_tabs();
        let over = pt.and_then(|(x, y)| self.hit(x, y));
        // Off everything, a search keeps the result Enter would open.
        if over.is_some() || !self.searching() {
            if self.by_keys && Self::of_split(self.active) {
                self.mark(self.split_room());
            }
            self.by_keys = matches!(over, Some(Control::Result(_)));
            self.point_at(over);
        }
        if let Some((x, y)) = pt.filter(|_| !self.closing) {
            let appearing = self.glow[2].value < 0.02;
            send(&mut self.glow[0], x, appearing);
            send(&mut self.glow[1], y, appearing);
        }
        let light = f32::from(u8::from(pt.is_some() && !self.closing));
        self.glow[2].set_target(light);
        self.aim_lens();
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        // A press on anything else has the drops run back, and is still a press there.
        if self.split.is_open() && !Self::of_split(self.hit(lx, ly)) {
            self.set_split(false);
        }
        // Its card is as large as it may grow: around the glass is outside.
        if !self.pane().contains(lx, ly) {
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if self.field_rect().contains(lx, ly) && self.hit(lx, ly).is_none() {
            self.selecting = true;
            let at = self.char_at(lx);
            self.query.move_to(at, current_ui_modifiers().shift);
            return PanelAction::Redraw;
        }
        let pressed = self.hit(lx, ly);
        if let Some(Control::Part(Part::Level(level))) = pressed {
            self.side.hold(Some(level));
            self.point_at(pressed);
            return match self.drag_dirty(lx, ly) {
                ContentDirty::None => PanelAction::None,
                _ => PanelAction::Redraw,
            };
        }
        self.pressed = pressed;
        if self.pressed.is_some() {
            self.point_at(self.pressed);
        }
        self.aim_lens();
        PanelAction::None
    }

    fn drag_dirty(&mut self, lx: f32, _ly: f32) -> ContentDirty {
        if let Some(level) = self.side.held() {
            let Some(track) = self.rect_of(Control::Part(Part::Level(level))) else {
                return ContentDirty::None;
            };
            let moved = self.side.drag_to(lx, track, self.scale);
            return match self.side_card(LauncherCard::Levels).filter(|_| moved) {
                Some(card) => ContentDirty::Rect(card.inflate(4.0 * self.scale)),
                None => ContentDirty::None,
            };
        }
        if self.selecting && self.query.move_to(self.char_at(lx), true) {
            return ContentDirty::Rect(self.field_rect());
        }
        ContentDirty::None
    }

    fn on_drag_end(&mut self) {
        self.side.hold(None);
        self.selecting = false;
    }

    fn on_release(&mut self, lx: f32, ly: f32) -> PanelAction {
        let mut action = match self.pressed.take() {
            Some(control) if self.hit(lx, ly) == Some(control) => self.activate(control),
            _ => PanelAction::None,
        };
        if matches!(action, PanelAction::Redraw) && !self.by_keys {
            // A new page under a still pointer: what it is over now.
            let over = self.hit(lx, ly);
            self.point_at(over);
        }
        if matches!(action, PanelAction::None) && self.take_updates() {
            action = PanelAction::Redraw;
        }
        self.aim_lens();
        action
    }

    fn on_right_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        let Some(control) = self.hit(lx, ly) else {
            return PanelAction::None;
        };
        let f = with_language(self.lang, finder_strings);
        let u = ui_strings(self.lang);
        let path_menu = |target: &str| {
            let mut entries = vec![menu_item(LAUNCHER_CTX_OPEN, f.open, GlassMenuIcon::Open, false)];
            if looks_like_fs_path(target) {
                entries.push(menu_item(
                    LAUNCHER_CTX_OPEN_IN_FINDER,
                    u.stack_open_in_finder,
                    GlassMenuIcon::Folder,
                    false,
                ));
                entries.push(GlassMenuEntry::Separator);
                entries.push(menu_item(
                    LAUNCHER_CTX_COPY_PATH,
                    f.copy_path,
                    GlassMenuIcon::CopyPath,
                    false,
                ));
                entries.push(menu_item(
                    LAUNCHER_CTX_REVEAL_EXPLORER,
                    f.reveal_in_explorer,
                    GlassMenuIcon::Explorer,
                    false,
                ));
            } else {
                entries.push(GlassMenuEntry::Separator);
                entries.push(menu_item(
                    LAUNCHER_CTX_COPY_PATH,
                    f.copy_path,
                    GlassMenuIcon::CopyPath,
                    false,
                ));
            }
            entries
        };

        let entries = match control {
            Control::App(i) => {
                let idx = match self.page {
                    Page::Tab(LauncherTab::Apps) => self.apps.get(i),
                    _ => self.most_used.get(i),
                };
                let Some(&cat_idx) = idx else {
                    return PanelAction::None;
                };
                // Where the app itself is, not its entry in Windows' list.
                let listed = &self.catalog[cat_idx].target;
                let target = file_of(listed).unwrap_or_else(|| listed.clone());
                let entries = path_menu(&target);
                self.context_target = Some(LauncherContextTarget::Item {
                    control,
                    path: Some(target),
                });
                entries
            }
            Control::File(i) => {
                let idx = match self.page {
                    Page::Tab(LauncherTab::Files) => self.files.get(i),
                    _ => self.recents.get(i),
                };
                let Some(&cat_idx) = idx else {
                    return PanelAction::None;
                };
                let target = self.catalog[cat_idx].target.clone();
                let entries = path_menu(&target);
                self.context_target = Some(LauncherContextTarget::Item {
                    control,
                    path: Some(target),
                });
                entries
            }
            Control::Clip(i) => {
                let Some(&cat_idx) = self.clips.get(i) else {
                    return PanelAction::None;
                };
                self.context_target = Some(LauncherContextTarget::Clip {
                    text: self.catalog[cat_idx].target.clone(),
                });
                vec![menu_item(
                    LAUNCHER_CTX_COPY_TEXT,
                    f.copy,
                    GlassMenuIcon::Copy,
                    false,
                )]
            }
            Control::Result(i) => {
                let Some(entry) = self.results.get(i) else {
                    return PanelAction::None;
                };
                match &entry.action {
                    SpotlightAction::OpenFinderPath(path) | SpotlightAction::LaunchTarget(path) => {
                        let target = file_of(path).unwrap_or_else(|| path.clone());
                        let entries = path_menu(&target);
                        self.context_target = Some(LauncherContextTarget::Item {
                            control,
                            path: Some(target),
                        });
                        entries
                    }
                    SpotlightAction::CopyText(text) => {
                        self.context_target = Some(LauncherContextTarget::Clip {
                            text: text.clone(),
                        });
                        vec![menu_item(
                            LAUNCHER_CTX_COPY_TEXT,
                            f.copy,
                            GlassMenuIcon::Copy,
                            false,
                        )]
                    }
                    _ => {
                        self.context_target = Some(LauncherContextTarget::Item {
                            control,
                            path: None,
                        });
                        vec![menu_item(
                            LAUNCHER_CTX_OPEN,
                            f.open,
                            GlassMenuIcon::Open,
                            false,
                        )]
                    }
                }
            }
            _ => return PanelAction::None,
        };

        PanelAction::ContextMenu {
            x: lx,
            y: ly,
            entries,
        }
    }

    fn on_context_menu(&mut self, id: u32) -> PanelAction {
        let Some(target) = self.context_target.take() else {
            return PanelAction::None;
        };
        match (target, id) {
            (LauncherContextTarget::Pages, id) => {
                let at = id.checked_sub(LAUNCHER_CTX_PAGE).map(|at| at as usize);
                match at.and_then(|at| self.choice.tabs.get(at)).copied() {
                    Some(tab) if self.page != Page::Tab(tab) || self.searching() => self.go(Page::Tab(tab)),
                    _ => PanelAction::None,
                }
            }
            (LauncherContextTarget::Item { control, .. }, LAUNCHER_CTX_OPEN) => {
                self.activate(control)
            }
            (LauncherContextTarget::Item { path: Some(path), .. }, LAUNCHER_CTX_OPEN_IN_FINDER) => {
                PanelAction::Close(PanelOutcome::OpenFinderFolder(parent_folder_for(&path)))
            }
            (LauncherContextTarget::Item { path: Some(path), .. }, LAUNCHER_CTX_COPY_PATH) => {
                if !cfg!(test) {
                    copy_text_to_clipboard(&path);
                }
                PanelAction::None
            }
            (LauncherContextTarget::Item { path: Some(path), .. }, LAUNCHER_CTX_REVEAL_EXPLORER) => {
                if !cfg!(test) {
                    reveal_path_in_explorer(std::path::Path::new(&path));
                }
                PanelAction::Close(PanelOutcome::Closed)
            }
            (LauncherContextTarget::Clip { text }, LAUNCHER_CTX_COPY_TEXT) => {
                if !cfg!(test) {
                    copy_text_to_clipboard(&text);
                }
                PanelAction::Close(PanelOutcome::Closed)
            }
            _ => PanelAction::None,
        }
    }

    fn on_wheel(&mut self, delta_lines: f32) -> bool {
        self.scroll_to(self.scroll.target - delta_lines * 34.0 * self.scale);
        false
    }

    fn on_navigate_history(&mut self, delta: i32) -> PanelAction {
        let action = self.back(delta > 0).unwrap_or(PanelAction::None);
        self.aim_lens();
        action
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        let mods = current_ui_modifiers();
        let view_h = self.view_rect().h;
        let typed = !self.query.is_empty();
        let aside = self.steps_aside() && !(typed && (mods.shift || mods.ctrl));
        let scrolls = self.scroll_end() > 0.0;
        let level = match self.active.filter(|_| self.by_keys) {
            Some(Control::Part(Part::Level(level))) => Some(level),
            _ => None,
        };
        if !mods.ctrl && self.split.is_open() && self.split_key(vk, mods.shift) {
            self.aim_lens();
            return PanelAction::None;
        }
        let mut action = PanelAction::None;
        // Ctrl+1 to Ctrl+5: the tabs in order.
        let numbered = (mods.ctrl && (0x31..=0x39).contains(&vk))
            .then(|| self.choice.tabs.get(usize::from(vk - 0x31)).copied())
            .flatten();
        if let Some(tab) = numbered {
            action = self.go(Page::Tab(tab));
        } else if vk == VK_TAB.0 && mods.ctrl {
            action = self.step_tab(mods.shift);
        } else if vk == VK_ESCAPE.0 {
            let within = typed || !matches!(self.page, Page::Tab(_));
            let bar = Page::Tab(LauncherTab::Home);
            if !within && self.plan.style == LauncherStyle::Spotlight && self.page != bar {
                // Out of what the bar opened, to the bar.
                action = self.go(bar);
            } else {
                let back = within.then(|| self.back(false)).flatten();
                action = back.unwrap_or(PanelAction::Close(PanelOutcome::Closed));
            }
        } else if vk == VK_DOWN.0 {
            self.step(0.0, 1.0);
        } else if vk == VK_UP.0 {
            self.step(0.0, -1.0);
        } else if let Some(level) = level.filter(|_| vk == VK_LEFT.0 || vk == VK_RIGHT.0) {
            let by = if vk == VK_LEFT.0 { -5 } else { 5 };
            if self.side.nudge(level, by) {
                self.mark(self.side_card(LauncherCard::Levels));
            }
        } else if vk == VK_LEFT.0 && aside {
            self.step(-1.0, 0.0);
        } else if vk == VK_RIGHT.0 && aside {
            self.step(1.0, 0.0);
        } else if vk == VK_TAB.0 {
            self.step_in_order(mods.shift);
        } else if vk == VK_RETURN.0 || (vk == VK_SPACE.0 && (!typed || self.split.is_open())) {
            if let Some(control) = self.active.filter(|_| self.by_keys) {
                action = self.activate(control);
                self.by_keys = true;
            }
        } else if scrolls && vk == VK_NEXT.0 {
            self.scroll_to(self.scroll.target + view_h);
        } else if scrolls && vk == VK_PRIOR.0 {
            self.scroll_to(self.scroll.target - view_h);
        } else if scrolls && vk == VK_HOME.0 {
            self.scroll_to(0.0);
        } else if scrolls && vk == VK_END.0 {
            self.scroll_to(f32::MAX);
        } else {
            match self.query.key(to_ui_key(vk), mods, &mut SystemClipboard) {
                FieldEvent::Edited => {
                    self.search();
                    action = PanelAction::Redraw;
                }
                FieldEvent::Moved => action = PanelAction::Redraw,
                FieldEvent::Kept | FieldEvent::Ignored => {}
            }
        }
        self.aim_lens();
        action
    }

    fn on_char(&mut self, ch: char) -> bool {
        if ch == ' ' && (self.query.is_empty() || self.split.is_open()) {
            return false;
        }
        let changed = match self.query.char(ch) {
            FieldEvent::Edited => {
                self.search();
                true
            }
            FieldEvent::Moved => true,
            FieldEvent::Kept | FieldEvent::Ignored => false,
        };
        self.aim_lens();
        changed
    }
}

/// Whether Windows animates what is in windows (`Settings -> Accessibility -> Visual effects`).
fn windows_animates() -> bool {
    !crate::app_kit::input::system_prefers_reduced_motion()
}

/// Opens the launcher out of the Dock on its display, and returns once it is back in it.
/// `on_theme` has the shell follow an appearance picked in it.
pub fn show_launcher_panel(
    opening: &LauncherOpening,
    theme: &DockTheme,
    backdrop: GlassBackdropContext<'_>,
    on_theme: &dyn Fn(DockThemeMode),
) -> PanelOutcome {
    let display = opening.monitor_rect;
    let scale = opening.dpi_scale.clamp(1.0, 2.5);
    let dock = dock_glass_on(display).unwrap_or_else(|| dock_below(display, scale));
    let now = spotlight_now_snapshot();
    let mut panel = LauncherPanel::new(
        opening,
        theme.mode,
        dock,
        Usage::read(now.1 / 1000),
        crate::ecosystem::load_calendar_snapshot(),
        now,
    );
    if !windows_animates() {
        panel.animated = false;
        panel.split = Split::new(panel.split.size, true);
    }
    run_glass_panel(
        (display.x, display.y),
        AnchorPlacement::Above,
        false,
        display,
        theme,
        opening.dpi_scale,
        backdrop,
        &[],
        None,
        &mut panel,
        Some(on_theme),
    )
}

#[cfg(test)]
#[path = "launcher/panel_tests.rs"]
mod tests;
