//! The island at the top of the display: what it shows and when, its shape, and how it moves from
//! one to the next. Its window, its drawing and where its news comes from are elsewhere.

use serde::{Deserialize, Serialize};

use crate::menu_bar::MenuBarHideMode;

/// What the island is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IslandLook {
    #[default]
    Black,
    /// The Dock's glass.
    Glass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IslandShape {
    /// Part of the top edge of the display, which curves down into it on both sides.
    #[default]
    Notch,
    /// On its own, a little below the edge.
    Pill,
}

/// What is there while nothing is going on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IslandIdle {
    #[default]
    Hidden,
    Small,
    Clock,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IslandDisplay {
    #[default]
    Main,
    /// The one the pointer is on.
    Pointer,
}

/// What opens it all the way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IslandOpening {
    #[default]
    Click,
    Hover,
}

/// Something the island can show, each of which can be turned off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IslandModule {
    Music,
    Levels,
    Clipboard,
    System,
    /// Timers, alarms and what comes next in the calendar.
    Timers,
    /// Files dropped on it, kept at hand.
    Files,
    /// What other apps notify of.
    Notices,
}

impl IslandModule {
    pub const ALL: [Self; 7] = [
        Self::Music,
        Self::Notices,
        Self::Levels,
        Self::Timers,
        Self::Clipboard,
        Self::Files,
        Self::System,
    ];
}

/// Settings → Island.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IslandPreferences {
    pub enabled: bool,
    pub look: IslandLook,
    pub shape: IslandShape,
    pub idle: IslandIdle,
    /// When it is away, to come with news or with the pointer, as the menu bar has it.
    pub hide: MenuBarHideMode,
    pub display: IslandDisplay,
    pub opening: IslandOpening,
    /// In hundredths of its own size.
    pub size: u8,
    /// How round it is, in hundredths of as round as it comes.
    pub corners: u8,
    /// How much it overshoots as it moves, in hundredths.
    pub bounce: u8,
    /// Its moving bars take the colour of the cover of what plays.
    pub cover_color: bool,
    /// Volume and brightness show over an app in full screen too.
    pub over_full_screen: bool,
    /// The words of the song, under what plays. They are looked for on the internet, so the
    /// service learns what plays: they come turned off.
    pub lyrics: bool,
    /// And in the island as it is while nobody touches it.
    pub lyrics_small: bool,
    /// How much sooner than the player says the words are sung, in tenths of a second from
    /// two seconds later.
    pub lyrics_sooner: u8,
    pub music: bool,
    pub levels: bool,
    pub clipboard: bool,
    pub system: bool,
    pub timers: bool,
    pub files: bool,
    pub notices: bool,
}

impl Default for IslandPreferences {
    fn default() -> Self {
        Self {
            enabled: false,
            look: IslandLook::default(),
            shape: IslandShape::default(),
            idle: IslandIdle::default(),
            hide: MenuBarHideMode::default(),
            display: IslandDisplay::default(),
            opening: IslandOpening::default(),
            size: 100,
            corners: 100,
            bounce: 60,
            cover_color: true,
            over_full_screen: true,
            lyrics: false,
            lyrics_small: false,
            lyrics_sooner: 20,
            music: true,
            levels: true,
            clipboard: true,
            system: true,
            timers: true,
            files: true,
            notices: true,
        }
    }
}

impl IslandPreferences {
    pub const SIZES: (u8, u8) = (85, 135);
    pub const CORNERS: (u8, u8) = (30, 130);
    pub const SOONER: (u8, u8) = (0, 40);

    #[must_use]
    pub fn sanitize(self) -> Self {
        Self {
            size: self.size.clamp(Self::SIZES.0, Self::SIZES.1),
            corners: self.corners.clamp(Self::CORNERS.0, Self::CORNERS.1),
            bounce: self.bounce.min(100),
            lyrics_sooner: self.lyrics_sooner.min(Self::SOONER.1),
            ..self
        }
    }

    pub fn scale(&self) -> f32 {
        f32::from(self.size.clamp(Self::SIZES.0, Self::SIZES.1)) / 100.0
    }

    /// How much sooner the words are sung than the player says, in seconds.
    pub fn lyrics_shift(&self) -> f32 {
        (f32::from(self.lyrics_sooner.min(Self::SOONER.1)) - 20.0) / 10.0
    }

    /// Whether the words of what plays are wanted, with its page open or not.
    pub fn wants_lyrics(&self, page_open: bool) -> bool {
        self.has(IslandModule::Music) && self.lyrics && (page_open || self.lyrics_small)
    }

    fn roundness(&self) -> f32 {
        f32::from(self.corners.clamp(Self::CORNERS.0, Self::CORNERS.1)) / 100.0
    }

    /// Whether `module` is there to be shown.
    pub const fn has(&self, module: IslandModule) -> bool {
        self.enabled
            && match module {
                IslandModule::Music => self.music,
                IslandModule::Levels => self.levels,
                IslandModule::Clipboard => self.clipboard,
                IslandModule::System => self.system,
                IslandModule::Timers => self.timers,
                IslandModule::Files => self.files,
                IslandModule::Notices => self.notices,
            }
    }

    pub const fn module(&self, module: IslandModule) -> bool {
        Self { enabled: true, ..*self }.has(module)
    }

    pub const fn toggle(&mut self, module: IslandModule) {
        let on = match module {
            IslandModule::Music => &mut self.music,
            IslandModule::Levels => &mut self.levels,
            IslandModule::Clipboard => &mut self.clipboard,
            IslandModule::System => &mut self.system,
            IslandModule::Timers => &mut self.timers,
            IslandModule::Files => &mut self.files,
            IslandModule::Notices => &mut self.notices,
        };
        *on = !*on;
    }
}

/// A page of the open island.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IslandTab {
    Home,
    Music,
    Clipboard,
    System,
    Files,
    Agenda,
}

impl IslandTab {
    pub const ALL: [Self; 6] =
        [Self::Home, Self::Music, Self::Clipboard, Self::System, Self::Files, Self::Agenda];

    const fn module(self) -> Option<IslandModule> {
        match self {
            Self::Home => None,
            Self::Music => Some(IslandModule::Music),
            Self::Clipboard => Some(IslandModule::Clipboard),
            Self::System => Some(IslandModule::System),
            Self::Files => Some(IslandModule::Files),
            Self::Agenda => Some(IslandModule::Timers),
        }
    }
}

/// Something that shows for a moment and goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IslandNews {
    Volume,
    Brightness,
    /// The sound comes out of something else now: headphones came or went.
    Output,
    Copied,
    /// A file was dropped on it.
    Dropped,
    Notice,
}

impl IslandNews {
    const fn module(self) -> IslandModule {
        match self {
            Self::Volume | Self::Brightness | Self::Output => IslandModule::Levels,
            Self::Copied => IslandModule::Clipboard,
            Self::Dropped => IslandModule::Files,
            Self::Notice => IslandModule::Notices,
        }
    }

    /// How long it stays, in seconds.
    const fn stays(self) -> f32 {
        match self {
            Self::Volume | Self::Brightness => 1.6,
            Self::Copied | Self::Dropped => 2.2,
            Self::Output => 2.8,
            Self::Notice => 5.5,
        }
    }
}

/// What is on the island.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IslandView {
    /// Nothing: it is up past the edge.
    Away,
    /// The pointer found it at the edge, or it is always there.
    Small,
    Clock,
    System,
    Music,
    /// A timer that runs, or what comes next in the calendar.
    Timer,
    News(IslandNews),
    Open(IslandTab),
}

impl IslandView {
    /// Its width, height and corners as it comes, in DIPs.
    const fn shape(self) -> (f32, f32, f32) {
        match self {
            Self::Away => (64.0, 0.0, 12.0),
            Self::Small => (96.0, 26.0, 13.0),
            Self::Clock => (104.0, 33.0, 16.0),
            Self::System => (196.0, 33.0, 16.0),
            Self::Music => (182.0, 33.0, 16.0),
            Self::Timer => (172.0, 33.0, 16.0),
            Self::News(IslandNews::Notice) => (372.0, 118.0, 30.0),
            Self::News(IslandNews::Output) => (292.0, 58.0, 26.0),
            Self::News(_) => (304.0, 44.0, 20.0),
            Self::Open(IslandTab::Home) => (500.0, 248.0, 38.0),
            Self::Open(IslandTab::Music) => (430.0, 238.0, 38.0),
            Self::Open(IslandTab::Clipboard) => (430.0, 246.0, 38.0),
            Self::Open(IslandTab::System) => (430.0, 212.0, 38.0),
            Self::Open(IslandTab::Files) => (430.0, 236.0, 38.0),
            Self::Open(IslandTab::Agenda) => (430.0, 246.0, 38.0),
        }
    }

    pub const fn is_open(self) -> bool {
        matches!(self, Self::Open(_))
    }
}

/// How much larger it gets under the pointer, in DIPs.
const HOVER_GROWS: (f32, f32) = (18.0, 4.0);
/// How much taller the page of the music is with the words under it, in DIPs.
pub const ISLAND_LYRICS: f32 = 84.0;
/// What is beside the words in the small island, and how wide it gets for them at most, in DIPs.
pub const ISLAND_BESIDE_WORDS: (f32, f32) = (40.0, 54.0);
const WORDS_WIDEST: f32 = 460.0;
/// How far a pill is from the edge, in DIPs.
const PILL_GAP: f32 = 5.0;
/// How wide the curve is that brings a notch out of the edge, in DIPs.
const SHOULDER: f32 = 12.0;
/// How much wider it is on a taller island, to this at most.
const SHOULDER_GROWS: f32 = 0.05;
const SHOULDER_MOST: f32 = 20.0;
/// The drop beside the island: how wide, and how far from it, in DIPs.
const DROP: f32 = 33.0;
const DROP_GAP: f32 = 8.0;
/// How long the open island waits for the pointer to come back, in seconds.
const CLOSES_AFTER: f32 = 0.35;
/// How long what was paused still has the island, to be played again, in seconds.
const PAUSED_STAYS: f32 = 4.0;
/// How long one view takes to give way to the next, in seconds.
const FADES_IN: f32 = 0.2;
/// How far a page comes from as it pushes the one before out, in DIPs: wider than any of them.
pub const ISLAND_TRAVEL: f32 = 520.0;
/// From one tab to the next, in DIPs.
pub const ISLAND_TAB_PITCH: f32 = 42.0;
/// How the pages slide: they go a little too far and come back, whatever the island itself does.
const SLIDES: f32 = 2.0 * 18.166 * 0.82;

#[derive(Debug, Clone, Copy)]
struct Spring {
    value: f32,
    speed: f32,
    target: f32,
}

impl Spring {
    const fn at(value: f32) -> Self {
        Self { value, speed: 0.0, target: value }
    }

    fn step(&mut self, dt: f32, damping: f32) {
        const STIFFNESS: f32 = 330.0;
        if self.is_still() {
            return;
        }
        for _ in 0..4 {
            let dt = dt / 4.0;
            self.speed += ((self.target - self.value) * STIFFNESS - self.speed * damping) * dt;
            self.value += self.speed * dt;
        }
        if (self.target - self.value).abs() < 0.05 && self.speed.abs() < 0.5 {
            *self = Self::at(self.target);
        }
    }

    fn is_still(&self) -> bool {
        self.value == self.target && self.speed == 0.0
    }
}

/// Where the island is now, in DIPs from the middle of the top edge of its display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IslandGeometry {
    pub width: f32,
    pub height: f32,
    pub top: f32,
    pub radius: f32,
    /// The curves at the edge of the display on both sides of a notch: their radius, or 0.
    pub shoulder: f32,
    /// The drop beside it: its middle and its radius, or no radius.
    pub drop: [f32; 3],
}

/// What there is to be heard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum IslandMusic {
    #[default]
    None,
    /// Something could be played again: nothing goes on.
    Paused,
    Playing,
}

/// How many there are of what is listed, which is how tall its page is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IslandLists {
    pub clips: usize,
    pub files: usize,
    pub agenda: usize,
}

/// The island itself.
#[derive(Debug, Clone)]
pub struct Island {
    prefs: IslandPreferences,
    /// Whether the music has a place on it.
    music: bool,
    /// How long it still has it, once paused.
    music_goes_in: Option<f32>,
    timer: bool,
    full_screen: bool,
    /// Away for another reason, until there is news or the pointer comes.
    away: bool,
    /// Something of Mako's own has the whole display, until it goes.
    aside: bool,
    hovered: bool,
    open: Option<IslandTab>,
    last_tab: IslandTab,
    news: Option<(IslandNews, f32)>,
    closes_in: Option<f32>,
    lists: IslandLists,
    /// Whether the page of the music has the words under it.
    lyrics: bool,
    /// How wide the line is that the small island shows, in DIPs.
    words: Option<f32>,
    view: IslandView,
    /// The view before this one, while it still fades.
    before: IslandView,
    /// `0..=1`, from the view before to this one.
    fade: f32,
    width: Spring,
    height: Spring,
    radius: Spring,
    /// How far out the drop is (`0..=1`).
    drop: Spring,
    /// How far the open page still has to come, in DIPs.
    slide: Spring,
    /// The page it pushes out, and from which side it comes: 1 from the right, -1 from the left.
    pushes: (IslandTab, f32),
    /// Where the mark of the open tab is, in DIPs from the first.
    mark: Spring,
}

/// A view as it gives way to another, or comes in its place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IslandPart {
    pub view: IslandView,
    /// How much of it is to be seen.
    pub much: f32,
    /// How large it is next to itself at rest, when it grows and shrinks with the island. Without
    /// it, it is as large as ever and keeps to the island's edges.
    pub scale: Option<f32>,
}

/// A page on its way in, which pushes another out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IslandSlide {
    pub pushes: IslandTab,
    /// 1 from the right, -1 from the left.
    pub from: f32,
    /// How much of the way is left: 1 to 0, and a little past it.
    pub left: f32,
}

impl Island {
    pub fn new(prefs: IslandPreferences) -> Self {
        let (width, height, radius) = IslandView::Away.shape();
        let mut island = Self {
            prefs,
            music: false,
            music_goes_in: None,
            timer: false,
            full_screen: false,
            away: false,
            aside: false,
            hovered: false,
            open: None,
            last_tab: IslandTab::Home,
            news: None,
            closes_in: None,
            lists: IslandLists::default(),
            lyrics: false,
            words: None,
            view: IslandView::Away,
            before: IslandView::Away,
            fade: 1.0,
            width: Spring::at(width),
            height: Spring::at(height),
            radius: Spring::at(radius),
            drop: Spring::at(0.0),
            slide: Spring::at(0.0),
            pushes: (IslandTab::Home, 1.0),
            mark: Spring::at(0.0),
        };
        island.settle();
        island
    }

    pub fn set_prefs(&mut self, prefs: IslandPreferences) {
        self.prefs = prefs;
        if self.open.is_some_and(|tab| !self.has_tab(tab)) {
            self.open = Some(IslandTab::Home);
        }
        if self.news.is_some_and(|(news, _)| !prefs.has(news.module())) {
            self.news = None;
        }
        self.settle();
    }

    /// What plays has a place on the island, and gives it up a little after it was paused.
    pub fn set_music(&mut self, music: IslandMusic) {
        self.music_goes_in = match music {
            IslandMusic::Paused if self.music => self.music_goes_in.or(Some(PAUSED_STAYS)),
            _ => None,
        };
        self.music = music == IslandMusic::Playing || self.music_goes_in.is_some();
        self.settle();
    }

    pub fn set_timer(&mut self, there: bool) {
        self.timer = there;
        self.settle();
    }

    pub fn set_lists(&mut self, lists: IslandLists) {
        if self.lists != lists {
            self.lists = lists;
            self.settle();
        }
    }

    /// Whether the page of the music has room for the words, and how wide the line is that the
    /// small island shows, if it does.
    pub fn set_lyrics(&mut self, page: bool, words: Option<f32>) {
        if (self.lyrics, self.words) != (page, words) {
            (self.lyrics, self.words) = (page, words);
            self.settle();
        }
    }

    /// The width and height of `view` at rest, in DIPs of its own size.
    pub fn size_of(&self, view: IslandView) -> (f32, f32) {
        let (width, height, _) = view.shape();
        // A page is its tabs, its rows and its foot; with no rows there is a word on that.
        let rows = |count: usize, most: usize, each: f32| {
            height - (most - count.clamp(1, most)) as f32 * each
        };
        let height = match view {
            IslandView::Open(IslandTab::Clipboard) => rows(self.lists.clips, 4, 46.0),
            IslandView::Open(IslandTab::Agenda) => rows(self.lists.agenda, 4, 46.0),
            // One place more, to drop on.
            IslandView::Open(IslandTab::Files) => rows(self.lists.files / 4 + 1, 2, 90.0),
            IslandView::Open(IslandTab::Music) if self.lyrics => height + ISLAND_LYRICS,
            _ => height,
        };
        let width = match (view, self.words) {
            (IslandView::Music, Some(words)) => {
                let beside = ISLAND_BESIDE_WORDS.0 + ISLAND_BESIDE_WORDS.1;
                (words + beside).clamp(width, WORDS_WIDEST)
            }
            _ => width,
        };
        (width, height)
    }

    /// Whether an app fills its display, and whether a window lies where it is.
    pub fn set_behind(&mut self, full_screen: bool, window_under: bool) {
        let hide = self.prefs.hide;
        let full = full_screen && hide != MenuBarHideMode::Never;
        let away = hide.hides(full_screen, window_under);
        if (self.full_screen, self.away) == (full, away) {
            return;
        }
        (self.full_screen, self.away) = (full, away);
        if full {
            self.open = None;
        }
        self.settle();
    }

    /// Whether something of Mako's own has the whole display, as Mission Control. There is nothing of
    /// it then, whatever it hides for: neither the pointer nor news bring it, only the levels.
    pub fn set_aside(&mut self, aside: bool) {
        if self.aside == aside {
            return;
        }
        self.aside = aside;
        if aside {
            (self.open, self.closes_in, self.hovered) = (None, None, false);
            self.news = self.news.filter(|(news, _)| news.module() == IslandModule::Levels);
        }
        self.settle();
    }

    pub const fn is_aside(&self) -> bool {
        self.aside
    }

    pub fn set_hovered(&mut self, hovered: bool) {
        self.hovered = hovered;
        self.closes_in = (!hovered && self.open.is_some()).then_some(CLOSES_AFTER);
        if hovered
            && self.open.is_none()
            && self.prefs.opening == IslandOpening::Hover
            && !self.full_screen
            && !self.aside
        {
            self.open(self.last_tab);
        }
        self.settle();
    }

    /// Shows `news`. Returns whether it is to be shown at all.
    pub fn tell(&mut self, news: IslandNews) -> bool {
        let levels = news.module() == IslandModule::Levels;
        if !self.prefs.has(news.module())
            || (self.full_screen && !(levels && self.prefs.over_full_screen))
            || (self.aside && !levels)
        {
            return false;
        }
        // The open island is not shut for it: it shows the same there.
        if self.open.is_none() {
            self.news = Some((news, news.stays()));
        }
        self.settle();
        true
    }

    pub fn open(&mut self, tab: IslandTab) {
        let tab = if self.has_tab(tab) { tab } else { IslandTab::Home };
        self.open = Some(tab);
        self.last_tab = tab;
        self.news = None;
        self.closes_in = None;
        self.settle();
    }

    pub fn close(&mut self) {
        self.open = None;
        self.closes_in = None;
        self.settle();
    }

    /// What it tells of has been answered.
    pub fn silence(&mut self) {
        self.news = None;
        self.settle();
    }

    /// The page a press on it as it is now opens.
    pub fn pressed_opens(&self) -> IslandTab {
        match self.view {
            IslandView::News(IslandNews::Copied) => IslandTab::Clipboard,
            IslandView::News(IslandNews::Dropped) => IslandTab::Files,
            IslandView::Timer => IslandTab::Agenda,
            IslandView::System => IslandTab::System,
            _ => IslandTab::Home,
        }
    }

    pub fn has_tab(&self, tab: IslandTab) -> bool {
        tab.module().is_none_or(|module| self.prefs.has(module))
    }

    pub fn tabs(&self) -> impl Iterator<Item = IslandTab> + '_ {
        IslandTab::ALL.into_iter().filter(|tab| self.has_tab(*tab))
    }

    pub const fn prefs(&self) -> &IslandPreferences {
        &self.prefs
    }

    pub const fn view(&self) -> IslandView {
        self.view
    }

    /// What the drop beside the island has in it, when two things go on at once.
    pub fn companion(&self) -> Option<IslandView> {
        (self.view == IslandView::Timer && self.shows_music()).then_some(IslandView::Music)
    }

    /// The view that goes and the one that comes, while there are both.
    pub fn fading(&self) -> Option<[IslandPart; 2]> {
        let smooth = |t: f32| {
            let t = t.clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let parts = |(left, goes), (there, comes)| {
            let part = |view, much, scale| IslandPart { view, much, scale };
            [part(self.before, left, goes), part(self.view, there, comes)]
        };
        (self.fade < 1.0).then(|| {
            let Some((grows, scale, share)) = self.growth() else {
                let (left, there) = (self.fade / 0.45, (self.fade - 0.2) / 0.8);
                return parts((1.0 - smooth(left), None), (smooth(there), None));
            };
            // Only by how large the island is, so that it can turn back at any time.
            let large = (smooth((share - 0.12) / 0.5), Some(scale));
            let small = (1.0 - smooth(share / 0.35), None);
            if grows { parts(small, large) } else { parts(large, small) }
        })
    }

    /// Of two views of which one is much larger: whether that is the one that comes, how large it
    /// can be on the island as it is now, and how far the island is from the small one's size (0)
    /// to the large one's (1).
    fn growth(&self) -> Option<(bool, f32, f32)> {
        let (before, view) = (self.size_of(self.before), self.size_of(self.view));
        let grows = view.0 * view.1 > before.0 * before.1;
        let (small, large) = if grows { (before, view) } else { (view, before) };
        let fits = |size: (f32, f32)| (size.0 / large.0).min(size.1 / large.1);
        // As large as the small one may be, under the pointer.
        let least = fits((small.0 + HOVER_GROWS.0, small.1 + HOVER_GROWS.1));
        if least > 0.8 {
            return None;
        }
        let scale = fits((self.width.value, self.height.value)).clamp(0.0, 1.0);
        Some((grows, scale, (scale - least) / (1.0 - least)))
    }

    fn shows_music(&self) -> bool {
        self.music && self.prefs.has(IslandModule::Music)
    }

    fn wanted(&self) -> IslandView {
        if !self.prefs.enabled {
            return IslandView::Away;
        }
        if let Some((news, _)) = self.news {
            return IslandView::News(news);
        }
        if self.full_screen || self.aside {
            return IslandView::Away;
        }
        if let Some(tab) = self.open {
            return IslandView::Open(tab);
        }
        if self.away && !self.hovered {
            return IslandView::Away;
        }
        if self.timer && self.prefs.has(IslandModule::Timers) {
            return IslandView::Timer;
        }
        if self.shows_music() {
            return IslandView::Music;
        }
        match self.prefs.idle {
            IslandIdle::Clock => IslandView::Clock,
            IslandIdle::System if self.prefs.has(IslandModule::System) => IslandView::System,
            IslandIdle::Hidden if !self.hovered => IslandView::Away,
            _ => IslandView::Small,
        }
    }

    /// Where it is to go from here.
    fn settle(&mut self) {
        let view = self.wanted();
        if view != self.view {
            if let (IslandView::Open(old), IslandView::Open(new)) = (self.view, view) {
                self.push(old, new);
            } else {
                self.slide = Spring::at(0.0);
                self.fade = 0.0;
            }
            self.before = self.view;
            self.view = view;
        }
        if let IslandView::Open(tab) = view {
            let place = self.tabs().position(|one| one == tab).unwrap_or(0);
            let place = place as f32 * ISLAND_TAB_PITCH;
            if self.before.is_open() {
                self.mark.target = place;
            } else {
                self.mark = Spring::at(place);
            }
        }
        let (mut width, mut height) = self.size_of(view);
        let (_, _, radius) = view.shape();
        if self.hovered && !view.is_open() && view != IslandView::Away {
            width += HOVER_GROWS.0;
            height += HOVER_GROWS.1;
        }
        self.width.target = width;
        self.height.target = height;
        self.radius.target = radius * self.prefs.roundness();
        self.drop.target = if self.companion().is_some() { 1.0 } else { 0.0 };
    }

    /// The page `new` pushes `old` out, from the side its tab is on.
    fn push(&mut self, old: IslandTab, new: IslandTab) {
        let from = if (new as u8) > (old as u8) { 1.0 } else { -1.0 };
        let turns_back = !self.slide.is_still() && self.pushes == (new, -from);
        self.slide = if turns_back {
            // The one that was going comes back from where it is.
            Spring {
                value: ISLAND_TRAVEL - self.slide.value,
                speed: -self.slide.speed,
                target: 0.0,
            }
        } else {
            Spring { value: ISLAND_TRAVEL, speed: 0.0, target: 0.0 }
        };
        self.pushes = (old, from);
        self.fade = 1.0;
    }

    /// The page that comes and the one it pushes out, while they move.
    pub fn sliding(&self) -> Option<IslandSlide> {
        let (pushes, from) = self.pushes;
        (!self.slide.is_still() && self.view.is_open()).then_some(IslandSlide {
            pushes,
            from,
            left: self.slide.value / ISLAND_TRAVEL,
        })
    }

    /// How wide it is on its way from one open page to another, in DIPs of its own size: the tabs
    /// and the clock keep to its edges.
    pub fn between_pages(&self) -> Option<f32> {
        let turns = self.before.is_open() && self.view.is_open();
        (turns && !self.width.is_still()).then_some(self.width.value)
    }

    /// Where the mark of the open tab is, in DIPs from the first, and how fast it goes.
    pub const fn mark(&self) -> (f32, f32) {
        (self.mark.value, self.mark.speed)
    }

    /// `dt` seconds later. Returns whether it is still moving.
    pub fn step(&mut self, dt: f32) -> bool {
        if let Some((_, left)) = &mut self.news {
            // It waits under the pointer.
            if !self.hovered {
                *left -= dt;
            }
            if *left <= 0.0 {
                self.news = None;
            }
        }
        if let Some(left) = self.music_goes_in.as_mut().filter(|_| !self.hovered) {
            *left -= dt;
            if *left <= 0.0 {
                (self.music, self.music_goes_in) = (false, None);
            }
        }
        if let Some(left) = &mut self.closes_in {
            *left -= dt;
            if *left <= 0.0 {
                self.close();
            }
        }
        self.settle();
        let moved = dt.min(0.034);
        let bounce = f32::from(self.prefs.bounce.min(100)) / 100.0;
        let damping = 2.0 * 330.0_f32.sqrt() * (1.02 - 0.55 * bounce);
        for spring in [&mut self.width, &mut self.height, &mut self.radius, &mut self.drop] {
            spring.step(moved, damping);
        }
        for spring in [&mut self.slide, &mut self.mark] {
            spring.step(moved, SLIDES);
        }
        self.fade = match self.growth() {
            None => (self.fade + moved / FADES_IN).min(1.0),
            Some((grows, scale, share)) => {
                let there = if grows { scale >= 1.0 } else { share <= 0.0 };
                if there || (self.width.is_still() && self.height.is_still()) { 1.0 } else { self.fade }
            }
        };
        self.is_moving()
    }

    pub fn is_moving(&self) -> bool {
        self.fade < 1.0
            || [&self.width, &self.height, &self.radius, &self.drop, &self.slide, &self.mark]
                .iter()
                .any(|s| !s.is_still())
    }

    /// How long until it changes by itself, in seconds, with nothing moving.
    pub fn changes_in(&self) -> Option<f32> {
        let news = self.news.filter(|_| !self.hovered).map(|(_, left)| left);
        let music = self.music_goes_in.filter(|_| !self.hovered);
        [news, music, self.closes_in].into_iter().flatten().reduce(f32::min)
    }

    /// Whether none of it is to be seen.
    pub fn is_gone(&self) -> bool {
        self.view == IslandView::Away && !self.is_moving()
    }

    /// Where it is now.
    pub fn geometry(&self) -> IslandGeometry {
        self.shaped(self.width.value, self.height.value, self.radius.value, self.drop.value)
    }

    /// Where it will be once at rest.
    pub fn geometry_at_rest(&self) -> IslandGeometry {
        self.shaped(self.width.target, self.height.target, self.radius.target, self.drop.target)
    }

    fn shaped(&self, width: f32, height: f32, radius: f32, drop: f32) -> IslandGeometry {
        let scale = self.prefs.scale();
        let (width, height) = (width.max(0.0) * scale, height.max(0.0) * scale);
        let notch = self.prefs.shape == IslandShape::Notch;
        let top = if notch { 0.0 } else { PILL_GAP * scale * (height / (20.0 * scale)).min(1.0) };
        let radius = (radius * scale).min(width * 0.5).min(if notch { height } else { height * 0.5 });
        let shoulder = if notch {
            let taller = (height / scale - IslandView::Music.shape().1).max(0.0);
            let wide = (SHOULDER + taller * SHOULDER_GROWS).min(SHOULDER_MOST);
            (wide * self.prefs.roundness() * scale).min(height * 0.45)
        } else {
            0.0
        };
        let out = drop.clamp(0.0, 1.2);
        let size = DROP * scale * out.min(1.0) * 0.5;
        // It comes out of the island's end, and is as tall as the island is there.
        let from = width * 0.5 - size;
        let to = width * 0.5 + (shoulder.max(DROP_GAP * scale)) + size;
        let drop = [
            from + (to - from) * out,
            top + (height * 0.5).max(size + if notch { 2.0 * scale } else { 0.0 }),
            size,
        ];
        IslandGeometry { width, height, top, radius, shoulder, drop }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on() -> IslandPreferences {
        IslandPreferences { enabled: true, ..Default::default() }
    }

    /// As many seconds as that, frame by frame.
    fn run(island: &mut Island, seconds: f32) {
        for _ in 0..(seconds * 60.0).ceil() as u32 {
            island.step(1.0 / 60.0);
        }
    }

    #[test]
    fn its_settings_are_kept_and_a_file_without_them_has_it_off() {
        let none: IslandPreferences = serde_json::from_str("{}").unwrap();
        assert_eq!(none, IslandPreferences::default());
        assert!(!none.enabled);
        let mut prefs = IslandPreferences {
            enabled: true,
            look: IslandLook::Glass,
            shape: IslandShape::Pill,
            idle: IslandIdle::System,
            display: IslandDisplay::Pointer,
            opening: IslandOpening::Hover,
            size: 120,
            ..Default::default()
        };
        prefs.toggle(IslandModule::Clipboard);
        let back = serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert_eq!(prefs, back);
        assert!(!back.has(IslandModule::Clipboard) && back.has(IslandModule::Music));
        let wild: IslandPreferences = serde_json::from_str(r#"{"size":250,"corners":0}"#).unwrap();
        assert_eq!((wild.scale(), wild.roundness()), (1.35, 0.30));
    }

    #[test]
    fn off_it_shows_nothing_whatever_happens() {
        let mut island = Island::new(IslandPreferences::default());
        island.set_music(IslandMusic::Playing);
        assert!(!island.tell(IslandNews::Volume));
        island.set_hovered(true);
        run(&mut island, 1.0);
        assert!(island.is_gone());
        assert_eq!(island.geometry().height, 0.0);
    }

    #[test]
    fn what_matters_more_has_the_island_and_the_other_the_drop() {
        let mut island = Island::new(on());
        assert_eq!(island.view(), IslandView::Away);
        island.set_music(IslandMusic::Playing);
        assert_eq!((island.view(), island.companion()), (IslandView::Music, None));
        island.set_timer(true);
        assert_eq!(island.view(), IslandView::Timer);
        assert_eq!(island.companion(), Some(IslandView::Music));
        run(&mut island, 2.0);
        let rest = island.geometry();
        assert!(rest.drop[0] - rest.drop[2] > rest.width * 0.5, "clear of it: {rest:?}");

        assert!(island.tell(IslandNews::Volume));
        assert_eq!((island.view(), island.companion()), (IslandView::News(IslandNews::Volume), None));
        run(&mut island, 2.0);
        assert_eq!(island.view(), IslandView::Timer, "and back by itself");
        island.set_timer(false);
        island.set_music(IslandMusic::None);
        run(&mut island, 2.0);
        assert!(island.is_gone(), "settled to 0% idle");
        assert_eq!(island.changes_in(), None);
    }

    #[test]
    fn news_waits_under_the_pointer() {
        let mut island = Island::new(on());
        island.tell(IslandNews::Copied);
        island.set_hovered(true);
        run(&mut island, 5.0);
        assert_eq!(island.view(), IslandView::News(IslandNews::Copied));
        assert_eq!(island.changes_in(), None);
        assert_eq!(island.pressed_opens(), IslandTab::Clipboard);
        island.set_hovered(false);
        assert!(island.changes_in().is_some());
        run(&mut island, 3.0);
        assert!(island.is_gone());
    }

    #[test]
    fn what_is_paused_gives_the_island_up_after_a_while_and_played_again_has_it_back() {
        let mut island = Island::new(IslandPreferences { idle: IslandIdle::Small, ..on() });
        island.set_music(IslandMusic::Paused);
        assert_eq!(island.view(), IslandView::Small, "paused since before");
        island.set_music(IslandMusic::Playing);
        assert_eq!((island.view(), island.changes_in()), (IslandView::Music, None));

        island.set_music(IslandMusic::Paused);
        run(&mut island, 2.5);
        assert_eq!(island.view(), IslandView::Music, "in reach to be played again");
        // Told of it once more: it does not count from the start.
        island.set_music(IslandMusic::Paused);
        assert!(island.changes_in().is_some_and(|left| left < 2.0));
        island.set_hovered(true);
        run(&mut island, 5.0);
        assert_eq!(island.view(), IslandView::Music, "under the pointer it waits");
        island.set_hovered(false);
        run(&mut island, 3.0);
        assert_eq!((island.view(), island.changes_in()), (IslandView::Small, None));
        assert!(!island.is_moving());
        island.set_music(IslandMusic::Paused);
        assert_eq!(island.view(), IslandView::Small, "another title, still paused");

        island.set_music(IslandMusic::Playing);
        island.set_music(IslandMusic::Paused);
        run(&mut island, 1.0);
        island.set_music(IslandMusic::Playing);
        run(&mut island, 9.0);
        assert_eq!(island.view(), IslandView::Music, "played again in time");
    }

    #[test]
    fn what_is_on_it_grows_and_shrinks_with_it_without_a_jump() {
        let mut island = Island::new(IslandPreferences { bounce: 0, ..on() });
        island.set_music(IslandMusic::Playing);
        run(&mut island, 2.0);
        assert!(island.fading().is_none());
        // How much of the open page there is, and how large: none of it before it comes.
        let page = |island: &Island| match (island.view(), island.fading()) {
            (_, Some(parts)) => parts
                .into_iter()
                .find(|part| part.view.is_open())
                .map_or((0.0, 0.0), |part| (part.much, part.scale.unwrap())),
            (view, None) => if view.is_open() { (1.0, 1.0) } else { (0.0, 0.0) },
        };
        let mut before = page(&island);
        let mut frames = |island: &mut Island, count: u32, way: f32| {
            for frame in 0..count {
                island.step(1.0 / 120.0);
                let now = page(island);
                assert!((now.0 - before.0) * way >= 0.0, "{frame}: {before:?} to {now:?}");
                assert!((now.0 - before.0).abs() < 0.25, "{frame}: {before:?} to {now:?}");
                let size = island.size_of(IslandView::Open(IslandTab::Home));
                assert!(size.1 * now.1 <= island.geometry().height + 0.5, "on the island");
                before = now;
            }
        };
        island.open(IslandTab::Home);
        frames(&mut island, 20, 1.0);
        assert!(page(&island).0 > 0.3 && page(&island).1 < 1.0, "on its way: {:?}", page(&island));
        island.close();
        // It still goes the way it went for a moment.
        for _ in 0..4 {
            island.step(1.0 / 120.0);
        }
        before = page(&island);
        let mut back = |island: &mut Island, count: u32| {
            for frame in 0..count {
                island.step(1.0 / 120.0);
                let now = page(island);
                assert!(now.0 <= before.0 && before.0 - now.0 < 0.25, "{frame}: {before:?} to {now:?}");
                before = now;
            }
        };
        back(&mut island, 240);
        assert!(island.fading().is_none() && !island.is_moving());

        // The cover and the bars shrink too as the music gives the island up.
        let mut island = Island::new(IslandPreferences { idle: IslandIdle::Small, ..on() });
        island.set_music(IslandMusic::Playing);
        run(&mut island, 2.0);
        island.set_music(IslandMusic::None);
        island.step(0.03);
        island.step(0.03);
        let [goes, _] = island.fading().unwrap();
        assert!(goes.view == IslandView::Music && goes.scale.unwrap() < 1.0, "{goes:?}");
        // Two of about one size only fade.
        let mut island = Island::new(on());
        island.set_music(IslandMusic::Playing);
        run(&mut island, 2.0);
        island.set_timer(true);
        island.step(0.03);
        assert!(island.fading().unwrap().iter().all(|part| part.scale.is_none()));
    }

    #[test]
    fn there_is_room_for_the_words_where_they_are_wanted() {
        let mut prefs = IslandPreferences { lyrics: true, ..on() };
        assert!(prefs.wants_lyrics(true) && !prefs.wants_lyrics(false));
        prefs.lyrics_small = true;
        assert!(prefs.wants_lyrics(false));
        prefs.music = false;
        assert!(!prefs.wants_lyrics(true), "nothing of it without the music");
        assert!(!on().wants_lyrics(true), "off until asked for");
        assert_eq!((on().lyrics_shift(), IslandPreferences { lyrics_sooner: 25, ..on() }.lyrics_shift()), (0.0, 0.5));

        let mut island = Island::new(on());
        island.set_music(IslandMusic::Playing);
        let page = IslandView::Open(IslandTab::Music);
        let (small, tall) = (island.size_of(IslandView::Music), island.size_of(page));
        island.set_lyrics(true, Some(200.0));
        assert_eq!(island.size_of(page), (tall.0, tall.1 + ISLAND_LYRICS));
        assert_eq!(island.size_of(IslandView::Music), (294.0, small.1));
        run(&mut island, 2.0);
        assert_eq!(island.geometry().width, 294.0, "the island goes along");
        island.set_lyrics(false, Some(5.0));
        assert_eq!(island.size_of(IslandView::Music), small, "never smaller than without");
        island.set_lyrics(false, Some(2000.0));
        assert_eq!(island.size_of(IslandView::Music).0, WORDS_WIDEST);
    }

    #[test]
    fn open_it_closes_a_little_after_the_pointer_left() {
        let mut island = Island::new(on());
        island.set_hovered(true);
        assert_eq!(island.view(), IslandView::Small, "found at the edge");
        island.open(IslandTab::System);
        run(&mut island, 2.0);
        assert!(island.view().is_open() && !island.is_moving());
        island.set_hovered(false);
        run(&mut island, 0.3);
        island.set_hovered(true);
        run(&mut island, 2.0);
        assert!(island.view().is_open(), "back in time");
        island.set_hovered(false);
        run(&mut island, 2.5);
        assert!(island.is_gone());
    }

    #[test]
    fn a_page_that_is_turned_off_is_not_stayed_on() {
        let mut island = Island::new(on());
        island.open(IslandTab::Clipboard);
        let mut prefs = on();
        prefs.toggle(IslandModule::Clipboard);
        island.set_prefs(prefs);
        assert_eq!(island.view(), IslandView::Open(IslandTab::Home));
        assert!(!island.tabs().any(|tab| tab == IslandTab::Clipboard));
        island.open(IslandTab::Clipboard);
        assert_eq!(island.view(), IslandView::Open(IslandTab::Home));
    }

    #[test]
    fn over_full_screen_only_the_levels_show_when_they_may() {
        let mut island = Island::new(on());
        island.set_music(IslandMusic::Playing);
        island.set_behind(true, true);
        assert_eq!(island.view(), IslandView::Away);
        assert!(!island.tell(IslandNews::Copied));
        assert!(island.tell(IslandNews::Volume));
        assert_eq!(island.view(), IslandView::News(IslandNews::Volume));
        island.set_prefs(IslandPreferences { over_full_screen: false, ..on() });
        run(&mut island, 3.0);
        assert!(!island.tell(IslandNews::Brightness));
        island.set_behind(false, true);
        assert_eq!(island.view(), IslandView::Music, "a window under it is no reason yet");
    }

    #[test]
    fn there_is_nothing_of_it_while_mission_control_is_open() {
        // Whatever it is set to hide for, and also where it never does.
        use MenuBarHideMode::{Always, FullScreen, Never, WithWindow};
        for hide in [Never, FullScreen, WithWindow, Always] {
            let opening = IslandOpening::Hover;
            let mut island = Island::new(IslandPreferences { hide, opening, ..on() });
            island.set_music(IslandMusic::Playing);
            island.set_behind(false, false);
            run(&mut island, 2.0);
            let before = island.view();
            island.open(IslandTab::Home);
            island.set_aside(true);
            run(&mut island, 2.0);
            assert!(island.is_gone(), "{hide:?}: nothing of it, and nothing to draw");
            island.set_hovered(true);
            assert_eq!(island.view(), IslandView::Away, "{hide:?}: the pointer is for the desktops");
            island.set_hovered(false);
            assert!(!island.tell(IslandNews::Copied));
            assert!(island.tell(IslandNews::Volume), "the keys of the volume still answer");
            run(&mut island, 4.0);
            assert!(island.is_gone());
            island.set_aside(false);
            assert_eq!(island.view(), before, "{hide:?}: back as it was, and not open");
        }

        // What it was telling goes with it.
        let mut island = Island::new(on());
        assert!(island.tell(IslandNews::Copied));
        island.set_aside(true);
        assert_eq!(island.view(), IslandView::Away);
    }

    #[test]
    fn it_is_away_when_it_is_told_to_and_comes_with_news_and_the_pointer() {
        let shown = |hide, full, under| {
            let mut island = Island::new(IslandPreferences { hide, ..on() });
            island.set_music(IslandMusic::Playing);
            island.set_behind(full, under);
            island.view() == IslandView::Music
        };
        use MenuBarHideMode::{Always, FullScreen, Never, WithWindow};
        assert!(shown(Never, true, true) && shown(FullScreen, false, true));
        assert!(!shown(FullScreen, true, true) && !shown(WithWindow, false, true));
        assert!(shown(WithWindow, false, false) && !shown(Always, false, false));

        let mut island = Island::new(IslandPreferences { hide: Always, ..on() });
        island.set_music(IslandMusic::Playing);
        island.set_behind(false, false);
        run(&mut island, 2.0);
        assert!(island.is_gone(), "nothing of it, and nothing to draw");
        assert!(island.tell(IslandNews::Copied));
        assert_eq!(island.view(), IslandView::News(IslandNews::Copied));
        run(&mut island, 4.0);
        assert!(island.is_gone());
        island.set_hovered(true);
        assert_eq!(island.view(), IslandView::Music, "found at the edge");
        island.open(IslandTab::Home);
        run(&mut island, 1.0);
        assert!(island.view().is_open(), "open it stays");
        island.set_hovered(false);
        run(&mut island, 3.0);
        assert!(island.is_gone());
    }

    #[test]
    fn a_notch_curves_out_of_the_edge_and_a_pill_keeps_off_it() {
        for size in [85, 100, 135] {
            let rest = |shape| {
                let mut island = Island::new(IslandPreferences { shape, size, ..on() });
                island.open(IslandTab::Home);
                run(&mut island, 2.0);
                assert_eq!(island.geometry(), island.geometry_at_rest());
                island.geometry()
            };
            let notch = rest(IslandShape::Notch);
            assert_eq!(notch.top, 0.0);
            assert!(notch.shoulder > 5.0 && notch.radius > notch.shoulder);
            let pill = rest(IslandShape::Pill);
            assert!(pill.top > 2.0 && pill.shoulder == 0.0);
            assert_eq!((pill.width, pill.height), (notch.width, notch.height));
        }
    }

    #[test]
    fn it_overshoots_as_much_as_it_is_told_to_and_always_settles() {
        let most = |bounce| {
            let mut island = Island::new(IslandPreferences { bounce, ..on() });
            island.open(IslandTab::Home);
            let end = island.geometry_at_rest().width;
            let mut most = 0.0_f32;
            for _ in 0..240 {
                island.step(1.0 / 120.0);
                most = most.max(island.geometry().width / end);
            }
            run(&mut island, 2.0);
            assert!(!island.is_moving(), "{bounce}");
            most
        };
        assert!(most(0) < 1.005);
        assert!(most(100) > 1.05 && most(100) > most(60));
    }

    #[test]
    fn a_page_pushes_the_other_out_from_the_side_of_its_tab_and_can_turn_back() {
        let mut island = Island::new(on());
        island.open(IslandTab::Home);
        assert!(island.sliding().is_none(), "the first page has none to push");
        run(&mut island, 2.0);
        island.open(IslandTab::System);
        assert!(island.fading().is_none(), "a page slides, it does not fade");
        let wide = island.between_pages().unwrap();
        let (old, new) = (island.size_of(IslandView::Open(IslandTab::Home)).0, island.size_of(island.view()).0);
        assert!(new <= wide && wide <= old && new < old, "{new} {wide} {old}");
        let slide = island.sliding().unwrap();
        assert_eq!((slide.pushes, slide.from, slide.left), (IslandTab::Home, 1.0, 1.0));
        run(&mut island, 0.08);
        let half = island.sliding().unwrap().left;
        assert!((0.1..0.95).contains(&half), "{half}");
        // Back before it is there: the first comes from where it is, not from outside.
        island.open(IslandTab::Home);
        let back = island.sliding().unwrap();
        assert_eq!((back.pushes, back.from), (IslandTab::System, -1.0));
        assert!((back.left - (1.0 - half)).abs() < 0.001);
        run(&mut island, 2.0);
        assert!(island.sliding().is_none() && !island.is_moving(), "and it comes to rest");
        assert_eq!(island.mark(), (0.0, 0.0));
    }
}
