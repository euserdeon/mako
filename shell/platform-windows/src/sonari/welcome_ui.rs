//! The welcome screen over the window: shown the first time Sonari opens and from the settings
//! after that. What it chooses are the settings themselves, taken up as they are chosen, and what
//! it brings over goes through the settings' own import.

use std::time::{Duration, Instant};

use mako_ui::canvas::Canvas;
use mako_ui::geom::RectF;
use mako_ui::widgets::switch::{SwitchMotion, SwitchPhysics, TRAVEL};
use shell_core::{Language, SonariStrings};
use shell_core::i18n::{LanguagePreference, fill, sonari_strings_in};
use shell_core::sonari::groups::GroupId;
use shell_core::sonari::settings::{OpensWith, SearchEngine, SonariSettings, ThemeChoice, WindowButtons};
use shell_core::sonari::translate::{self as tongues, Pack, megabytes};
use shell_core::sonari::{OwnPage, START_URL};

use super::glass_layer::GlassLayer;
use super::glide::Scrolls;
use super::import::{Browser, File, Outcome};
use super::language::language_name;
use super::prefs::{self, Key};
use super::prefs_translate::standing;
use super::translate_packs::{PackState, together};
use super::news::{self, Art, Played};
use super::welcome::{self, Bringing, Geom, Getting, Look, Page, Part, Path, Step, Tongue};
use super::{Damage, SonariApp, apps, browser_name, tokens};
use crate::app_window::{MakoAppWindow, WinModifiers, vk};
use crate::comp_backdrop::{Slide, WelcomeLayer, WelcomePanel};

/// How much black goes over the window behind the panel.
const SHADE: f32 = 0.22;
/// Its layer is let go once it has faded away.
const GONE: Duration = Duration::from_millis(260);
/// The panel is in its place before what is on it begins to move.
const SETTLES: Duration = Duration::from_millis(320);
/// How far an arrow goes through the news, in DIPs.
const LINE: f32 = 56.0;
/// The sides of the browsers' icons and of Sonari's own, in DIPs.
const BROWSER_ICON: f32 = 24.0;
const APP_ICON: f32 = 56.0;

/// What a picture of the panel depends on besides what is on its page.
#[derive(Clone, Copy, PartialEq)]
struct Ground {
    panel: WelcomePanel,
    dark: bool,
    accent: u32,
    lang: Language,
    /// Whether Sonari's own icon is here.
    icon: bool,
}

/// Why the screen opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Greet {
    /// The profile is new.
    New,
    /// Asked for from the settings: the end goes to the Start Page.
    Again,
    /// Sonari learned to translate after this profile was made: only the page of the languages.
    Tongues,
    /// This version has news to tell, and then the languages where they were not offered yet.
    News,
    /// The news again, asked for from the settings.
    NewsAgain,
}

struct Guide {
    step: Step,
    greet: Greet,
    path: Path,
    /// The languages chosen, to be brought once the way on is taken, and the packs asked for here.
    wanted: Vec<&'static str>,
    asked: Vec<&'static Pack>,
    languages: Vec<Option<LanguagePreference>>,
    /// The other browsers' programs, for their icons.
    programs: Vec<(Browser, String)>,
    hover: Option<Part>,
    pressed: Option<Part>,
    focus: Option<Part>,
    scroll: f32,
    slide: Slide,
    switches: SwitchPhysics<Key>,
    motion: Option<SwitchMotion<Key>>,
    /// What is on the layer now, and where its parts are.
    shown: Option<(Ground, Page, Geom)>,
    /// All of a page that scrolls, and what it was drawn with: scrolling only moves it.
    all: Option<(Page, Vec<u32>)>,
    /// Since when each picture of the news is on its way, and how far it is.
    begun: [Option<Instant>; Art::ALL.len()],
    played: Played,
    /// What they are made of, where this path tells the news.
    plates: Option<news::Plates>,
    /// When the screen opened.
    since: Instant,
}

/// Where something is brought over from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Browser(Browser),
    File(File),
}

impl Guide {
    /// Whether it is only what someone who knows Sonari already has not seen.
    fn alone(&self) -> bool {
        self.path.is_short()
    }

    /// Whether a picture of the news is on its way.
    fn playing(&self) -> bool {
        self.begun.iter().zip(self.played).any(|(begun, at)| begun.is_some() && at < news::STILL)
    }

    /// Begins the pictures that are seen now; at once where they are, when nothing is to `move`.
    fn begin(&mut self, seen: impl Iterator<Item = usize>, moves: bool, now: Instant) {
        for n in seen {
            if self.begun[n].is_none() {
                self.begun[n] = Some(now.max(self.since + SETTLES));
                if !moves {
                    self.played[n] = news::STILL;
                }
            }
        }
    }

    /// The pictures as they are at `now`. Whether any moved.
    fn play(&mut self, now: Instant) -> bool {
        let before = self.played;
        for (begun, at) in self.begun.iter().zip(&mut self.played) {
            if let Some(begun) = begun.filter(|_| *at < news::STILL) {
                *at = now.saturating_duration_since(begun).as_secs_f32().min(news::STILL);
            }
        }
        self.played != before
    }

    /// How what was asked for on the page of the languages goes: nothing with nothing asked for, or
    /// all of it stopped.
    fn news(&self, state: impl Fn(&Pack) -> PackState, t: &SonariStrings) -> String {
        let asked: Vec<(&Pack, PackState)> = self.asked.iter().map(|&pack| (pack, state(pack))).filter(|(_, state)| *state != PackState::Missing).collect();
        if !self.alone() || asked.is_empty() {
            return String::new();
        }
        let all: u64 = asked.iter().map(|(pack, _)| pack.packed()).sum();
        let mb = |bytes: u64| fill(t.tr_megabytes, &[&megabytes(bytes)]);
        match together(&asked) {
            PackState::Ready => t.tr_ready.to_string(),
            PackState::Failed => t.tr_did_not.to_string(),
            PackState::Coming(here) => fill(t.download_progress_open, &[&mb((all as f64 * f64::from(here)) as u64), &mb(all)]),
            PackState::Waiting | PackState::Missing => t.tr_waiting.to_string(),
        }
    }
}

/// `all` the languages to translate from, the most common first, and how many those are.
fn offered(tongues: &'static str, all: &[&'static str]) -> (Vec<&'static str>, usize) {
    let mut codes: Vec<&'static str> = tongues::POPULAR.into_iter().filter(|code| all.contains(code)).collect();
    let popular = codes.len();
    codes.extend(tongues::by_name(tongues, all).into_iter().filter(|code| !tongues::POPULAR.contains(code)));
    (codes, popular)
}

#[derive(Default)]
pub(super) struct Welcome {
    guide: Option<Guide>,
    layer: Option<WelcomeLayer>,
    /// Since when the layer is fading away.
    going: Option<Instant>,
    /// What is being brought over from here, and what came.
    bringing: Option<Source>,
    brought: Vec<Source>,
    /// The group with the tabs that were open in another browser: what is shown at the end.
    pub(super) tabs: Option<GroupId>,
    pixels: Vec<u32>,
}

impl Welcome {
    pub(super) fn open(&self) -> bool {
        self.guide.is_some()
    }

    /// Whether `(x, y)` is on the panel, whatever is under it.
    pub(super) fn covers(&self, x: f32, y: f32) -> bool {
        self.at(x, y).is_some()
    }

    /// `(x, y)` in the panel, when it is there.
    fn at(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        let (ground, ..) = self.guide.as_ref()?.shown.as_ref()?;
        let rect = ground.panel.rect;
        rect.contains(x, y).then_some((x - rect.x, y - rect.y))
    }

    fn part_at(&self, x: f32, y: f32) -> Option<Part> {
        let (x, y) = self.at(x, y)?;
        let (_, page, geom) = self.guide.as_ref()?.shown.as_ref()?;
        geom.part_at(page, x, y)
    }

    /// Where the page shown is, and how far it goes; while a switch is held it stays.
    pub(super) fn scroll(&self) -> Option<(f32, f32)> {
        let guide = self.guide.as_ref().filter(|guide| !guide.switches.pressed)?;
        guide.shown.as_ref().map(|(_, _, geom)| (guide.scroll, geom.most_scroll()))
    }

    pub(super) fn scroll_to(&mut self, to: f32) {
        if let Some(guide) = self.guide.as_mut() {
            guide.scroll = to;
        }
    }

    pub(super) fn moving(&self) -> bool {
        self.going.is_some() || self.guide.as_ref().is_some_and(|guide| guide.switches.is_moving() || guide.playing())
    }

    /// The pointer was taken away: nothing stays held.
    pub(super) fn let_go(&mut self) {
        if let Some(guide) = self.guide.as_mut() {
            guide.pressed = None;
            guide.switches.cancel();
        }
    }

    /// The window has another surface, with no layers: the screen waits for the next time.
    pub(super) fn lose_layer(&mut self) {
        (self.guide, self.layer, self.going) = (None, None, None);
    }

    /// The device what it shows was drawn with is gone: all of it is drawn again.
    pub(super) fn draw_again(&mut self) {
        if let Some(guide) = self.guide.as_mut() {
            guide.shown = None;
        }
    }

    /// An import ended, wherever it was asked for.
    pub(super) fn came(&mut self, outcome: &Outcome) {
        self.bringing = None;
        // One whose history or tabs were in use is offered again, as its message says.
        let source = match outcome {
            Outcome::Read { from: Some(browser), history_locked: false, tabs: Some(_), .. } => Source::Browser(*browser),
            Outcome::Logins(_) => Source::File(File::Passwords),
            // There may be another file of bookmarks.
            _ => return,
        };
        if !self.brought.contains(&source) {
            self.brought.push(source);
        }
    }
}

/// The program of `browser`, by what Windows opens its files with.
fn program(browser: Browser) -> Option<String> {
    let kind = match browser {
        Browser::Chrome => "ChromeHTML",
        Browser::Edge => "MSEdgeHTM",
        Browser::Brave => "BraveHTML",
        Browser::Vivaldi => "VivaldiHTM",
        Browser::Opera => "OperaStable",
        // Not known for sure what Windows calls it: it has a globe.
        Browser::OperaGx => return None,
        // Named after the folder it is installed in; this is the usual one.
        Browser::Firefox => "FirefoxHTML-308046B0AF4A39CB",
    };
    apps::program(kind).map(|exe| exe.to_string_lossy().into_owned())
}

fn own_program() -> Option<String> {
    std::env::current_exe().ok().map(|exe| exe.to_string_lossy().into_owned())
}

/// Empties `pixels` to a picture of that size and draws on it.
fn paint(pixels: &mut Vec<u32>, (w, h): (f32, f32), draw: impl FnOnce(&mut Canvas<'_>)) -> (usize, usize) {
    let (w, h) = (w.max(1.0) as usize, h.max(1.0) as usize);
    pixels.clear();
    pixels.resize(w * h, 0);
    draw(&mut Canvas::new(pixels, w, h));
    (w, h)
}

impl SonariApp {
    /// Tells who has Sonari already what is new in it, once, and offers the languages it translates.
    pub(super) fn tell_news(&mut self, window: &mut MakoAppWindow) {
        let set = self.settings();
        if self.private {
            return;
        }
        if set.has_news(news::OF) {
            self.open_welcome(window, Greet::News);
        } else if set.welcomed && !set.translate.offered {
            self.open_welcome(window, Greet::Tongues);
        }
    }

    /// Opens the welcome screen for what `greet` says. A window without a compositor has no place for
    /// it, and leaves it for another time.
    pub(super) fn open_welcome(&mut self, window: &mut MakoAppWindow, greet: Greet) {
        if self.welcome.open() {
            return;
        }
        let Some(mut layer) = window.welcome_layer(self.top_layer.as_ref().map(GlassLayer::plain)) else {
            return;
        };
        layer.set_animated(!self.reduced_motion());
        self.close_popovers();
        self.close_card();
        self.blur_address();
        self.find_browsers();
        if !self.importer.busy {
            self.about.import_status.clear();
        }
        let mako = self.settings().language.is_none();
        let languages = SonariSettings::languages().into_iter().filter(|choice| mako || choice.is_some()).collect();
        let programs: Vec<(Browser, String)> =
            self.browsers.iter().filter_map(|found| Some((found.browser, program(found.browser)?))).collect();
        let side = |dip: f32| (dip * self.scale).round() as u32;
        let (small, large) = (side(BROWSER_ICON), side(APP_ICON));
        self.file_icons.ask(programs.iter().map(|(_, exe)| exe.clone()), small);
        self.file_icons.ask(own_program(), large);
        self.welcome.layer = Some(layer);
        self.welcome.going = None;
        self.welcome.tabs = None;
        let path = match greet {
            Greet::New | Greet::Again => Path::WHOLE,
            Greet::Tongues => Path::TONGUES,
            Greet::News if !self.settings().translate.offered => Path::NEWS_AND_TONGUES,
            Greet::News | Greet::NewsAgain => Path::NEWS,
        };
        self.welcome.guide = Some(Guide {
            step: path.first(),
            greet,
            path,
            wanted: Vec::new(),
            asked: Vec::new(),
            languages,
            programs,
            hover: None,
            pressed: None,
            focus: None,
            scroll: 0.0,
            slide: Slide::Stay,
            switches: SwitchPhysics::default(),
            motion: None,
            shown: None,
            all: None,
            begun: Default::default(),
            played: Played::default(),
            plates: path.has(Step::News).then(news::Plates::open),
            since: Instant::now(),
        });
        self.take_keyboard(window);
        self.leave_controls();
        self.list_dirty = true;
        self.mark_chrome();
    }

    /// Puts the screen away for good: gone through (`done`), or left for later.
    fn end_welcome(&mut self, window: &mut MakoAppWindow, done: bool) {
        if done {
            // Chosen, and gone past without the button.
            self.fetch_wanted();
        }
        let Some(guide) = self.welcome.guide.take() else {
            return;
        };
        if let Some(layer) = self.welcome.layer.as_mut() {
            layer.hide();
            self.welcome.going = Some(Instant::now());
        }
        self.welcome.pixels = Vec::new();
        self.popover_panel = None;
        self.list_dirty = true;
        self.mark_chrome();
        let set = &mut self.prefs.settings;
        if !set.welcomed || !set.translate.offered || set.has_news(news::OF) {
            // Who has just met Sonari has no news to be told.
            (set.welcomed, set.translate.offered, set.news_told) = (true, true, news::OF.to_string());
            self.settings_changed(window);
        }
        let tabs = self.welcome.tabs.take().filter(|_| done);
        if tabs.is_some() {
            self.show_set(window, tabs, true);
        } else if done && guide.greet == Greet::Again {
            self.open_own(window, START_URL, |page| matches!(page, OwnPage::NewTab));
        } else {
            self.focus_page(window);
        }
    }

    /// The page as it is now.
    fn welcome_page(&self, guide: &Guide) -> Page {
        let set = self.settings();
        let t = self.strings();
        let busy = self.importer.busy;
        let bringing = |what: Source| match self.welcome.bringing {
            Some(now) if busy && now == what => Bringing::Busy,
            _ if self.welcome.brought.contains(&what) => Bringing::Brought,
            // One at a time, and none into a private window.
            _ if busy || self.private => Bringing::Waiting,
            _ => Bringing::Offered,
        };
        let place = |theme: bool| match theme {
            true => [ThemeChoice::Device, ThemeChoice::Light, ThemeChoice::Dark].iter().position(|&c| c == set.theme),
            false => welcome::LAYOUTS.iter().position(|&l| l == set.tab_layout),
        };
        let (tongues, popular, picked) = if guide.step == Step::Tongues { self.tongues_offered(guide) } else { Default::default() };
        Page {
            step: guide.step,
            tongues,
            popular,
            picked,
            path: guide.path,
            asked: !guide.asked.is_empty(),
            news: guide.news(|pack| self.web.packs().state(pack), t),
            languages: guide.languages.iter().map(|&choice| language_name(choice, t)).collect(),
            language: guide.languages.iter().position(|&choice| choice == set.language).unwrap_or(0),
            theme: place(true).unwrap_or(0),
            // Vertical is none of those shown there.
            layout: place(false).unwrap_or(3),
            browsers: self
                .browsers
                .iter()
                .map(|found| (found.browser, browser_name(t, found.browser), bringing(Source::Browser(found.browser))))
                .collect(),
            file: bringing(Source::File(File::Bookmarks)),
            passwords: bringing(Source::File(File::Passwords)),
            status: match self.private {
                true => t.welcome_import_private.to_string(),
                false => self.about.import_status.clone(),
            },
            engine: match set.custom_engine {
                Some(_) => None,
                None => SearchEngine::ALL.iter().position(|&engine| engine == set.search_engine),
            },
            color_in_tab_bar: set.color_in_tab_bar,
            block_trackers: set.block_trackers,
            save_passwords: set.save_passwords,
            tabs_come_back: set.opens_with == OpensWith::LastSession,
            windows_buttons: set.window_buttons == WindowButtons::Windows,
            download_folder: prefs::download_folder(set, t).to_string(),
            downloads_ask: set.downloads_ask,
            icons: guide.programs.iter().filter(|(_, exe)| self.file_icons.get(exe).is_some()).count(),
            hover: guide.hover,
            pressed: guide.pressed,
            focus: guide.focus,
            scroll: guide.scroll,
            motion: guide.motion,
            played: guide.played,
        }
    }

    /// The languages of their page, how many are the most common, and how much those chosen take to
    /// download.
    fn tongues_offered(&self, guide: &Guide) -> (Vec<Tongue>, usize, u64) {
        let (names, into) = (self.strings().tongues, self.reads_in());
        let known = self.web.packs().known();
        let (codes, popular) = offered(names, &self.settings().translate.sources(self.reader()));
        let tongue = |&code: &&'static str| {
            let (state, bytes) = standing(&known, code, into);
            let state = match state {
                PackState::Ready => Getting::Ready,
                PackState::Coming(here) => Getting::Coming(here),
                PackState::Waiting => Getting::Waiting,
                _ if guide.wanted.contains(&code) => Getting::Wanted,
                PackState::Failed => Getting::Failed,
                PackState::Missing => Getting::Offered,
            };
            Tongue { code, name: tongues::name_alone(names, code), bytes, state }
        };
        let picked = self.wanted_packs(guide).iter().map(|pack| pack.packed()).sum();
        (codes.iter().map(tongue).collect(), popular, picked)
    }

    /// What the languages chosen take that is neither here nor on its way.
    fn wanted_packs(&self, guide: &Guide) -> Vec<&'static Pack> {
        let (packs, into) = (self.web.packs(), self.reads_in());
        // The language pages are read in may be another since they were chosen.
        let from: Vec<&'static str> = tongues::sources(into).into_iter().filter(|code| guide.wanted.contains(code)).collect();
        tongues::needed(&from, into).into_iter().filter(|pack| matches!(packs.state(pack), PackState::Missing | PackState::Failed)).collect()
    }

    /// Brings what was chosen. False when that is nothing.
    fn fetch_wanted(&mut self) -> bool {
        let wanted = self.welcome.guide.as_ref().map(|guide| self.wanted_packs(guide)).unwrap_or_default();
        let Some(guide) = self.welcome.guide.as_mut().filter(|_| !wanted.is_empty()) else {
            return false;
        };
        guide.wanted.clear();
        guide.asked.extend(wanted.iter().filter(|pack| !guide.asked.contains(pack)).copied().collect::<Vec<_>>());
        self.web.packs().get(&wanted);
        true
    }

    /// Language `n` of the page: chosen or not, or brought no more.
    fn press_tongue(&mut self, n: usize) {
        let into = self.reads_in();
        let Some(&code) = offered(self.strings().tongues, &self.settings().translate.sources(self.reader())).0.get(n) else {
            return;
        };
        match standing(&self.web.packs().known(), code, into).0 {
            PackState::Ready => {}
            PackState::Coming(_) | PackState::Waiting => self.stop_language(code),
            PackState::Missing | PackState::Failed => {
                if let Some(guide) = self.welcome.guide.as_mut() {
                    match guide.wanted.iter().position(|one| *one == code) {
                        Some(at) => drop(guide.wanted.remove(at)),
                        None => guide.wanted.push(code),
                    }
                }
            }
        }
    }

    /// Draws what changed of the screen into its layer. False when it is not open.
    pub(super) fn show_welcome(&mut self) -> bool {
        let Some(mut guide) = self.welcome.guide.take() else {
            return false;
        };
        let mut pixels = std::mem::take(&mut self.welcome.pixels);
        self.draw_welcome(&mut guide, &mut pixels);
        self.welcome.pixels = pixels;
        self.welcome.guide = Some(guide);
        true
    }

    fn draw_welcome(&mut self, guide: &mut Guide, pixels: &mut Vec<u32>) {
        let (w, h, s, dark) = (self.width as f32, self.height as f32, self.scale, self.dark());
        let palette = tokens(&self.appearance, dark);
        let t = sonari_strings_in(self.lang);
        let own = own_program();
        let app = own.as_ref().and_then(|exe| self.file_icons.get(exe));
        let ground = Ground {
            panel: WelcomePanel {
                rect: welcome::panel(w, h, s),
                radius: (welcome::RADIUS * s).round(),
                pad: (super::glass::SHADOW_PAD * s).round(),
                window: (w, h),
                shade: SHADE,
                scale: s,
            },
            dark,
            accent: palette.blue,
            lang: self.lang,
            icon: app.is_some(),
        };
        let mut page = self.welcome_page(guide);
        let fresh = guide.shown.as_ref().is_none_or(|(before, ..)| *before != ground);
        if !fresh && guide.shown.as_ref().is_some_and(|(_, before, _)| *before == page) {
            return;
        }
        let rect = ground.panel.rect;
        // Scrolling moves what is there: to measure every name again took most of each frame.
        let laid = guide.shown.as_ref().filter(|(_, before, _)| !fresh && before.laid_as(&page));
        let geom = match laid {
            Some((.., geom)) => geom.clone(),
            None => welcome::geometry(&mut self.scene.text, &page, t, rect.width, rect.height, s),
        };
        page.scroll = page.scroll.clamp(0.0, geom.most_scroll());
        guide.scroll = page.scroll;
        guide.begin(welcome::begun(&geom, page.scroll), !self.reduced_motion(), Instant::now());
        page.played = guide.played;
        let icon_of = |browser: Browser| {
            let exe = guide.programs.iter().find(|(b, _)| *b == browser).map(|(_, exe)| exe)?;
            self.file_icons.get(exe)
        };
        let look = Look {
            palette,
            glass: self.appearance.glass,
            s,
            lang: self.lang,
            app,
            icons: page.browsers.iter().map(|(browser, ..)| icon_of(*browser)).collect(),
            plates: guide.plates.as_ref(),
        };
        let Some(layer) = self.welcome.layer.as_mut() else {
            return;
        };
        if fresh {
            let pad = ground.panel.pad;
            let body = RectF::new(pad, pad, rect.width, rect.height);
            let size = paint(pixels, (rect.width + pad * 2.0, rect.height + pad * 2.0), |canvas| welcome::draw_body(canvas, body, &palette, s));
            let _ = layer.show(ground.panel, size, pixels);
        }
        let before = guide.shown.as_ref().map(|(_, page, _)| page).filter(|_| !fresh);
        if before.is_none_or(|before| before.above() != page.above()) {
            let scene = &mut self.scene;
            let mut draw = |canvas: &mut Canvas<'_>, page: &Page, geom: &Geom| welcome::draw_page(canvas, &mut scene.text, &mut scene.glyphs, page, geom, t, &look);
            let size = if geom.most_scroll() > 0.0 {
                let still = Page { scroll: 0.0, ..page.above() };
                let of = |page: &Page| Page { played: Played::default(), ..page.clone() };
                let kept = guide.all.take().filter(|(before, _)| !fresh && of(before) == of(&still));
                let whole = geom.unrolled();
                let kept = match kept {
                    Some((before, mut all)) if before.played != still.played => {
                        // Only the pictures on their way are drawn again.
                        let (w, h) = (rect.width as usize, whole.foot as usize);
                        welcome::draw_moved(&mut Canvas::new(&mut all, w, h), &mut scene.text, &still, &before.played, &whole, &look);
                        (still, all)
                    }
                    Some(kept) => kept,
                    None => {
                        let mut all = Vec::new();
                        paint(&mut all, (rect.width, whole.foot), |canvas| draw(canvas, &still, &whole));
                        (still, all)
                    }
                };
                let (_, all) = guide.all.insert(kept);
                paint(pixels, (rect.width, geom.foot), |canvas| welcome::draw_rolled(canvas, all, &geom, page.scroll, &palette, s))
            } else {
                guide.all = None;
                paint(pixels, (rect.width, geom.foot), |canvas| draw(canvas, &page, &geom))
            };
            let _ = layer.page(size, pixels, std::mem::replace(&mut guide.slide, Slide::Stay));
        }
        if before.is_none_or(|before| before.below(t) != page.below(t)) {
            let text = &mut self.scene.text;
            let size = paint(pixels, (rect.width, geom.height - geom.foot), |canvas| welcome::draw_foot(canvas, text, &page, &geom, t, &look));
            let _ = layer.foot((0.0, geom.foot), size, pixels);
        }
        guide.shown = Some((ground, page, geom));
    }

    /// The screen covers the window: what hung over the page gives way to it.
    pub(super) fn under_welcome(&mut self) {
        self.list = None;
        self.popover_panel = Some(RectF::new(0.0, 0.0, self.width as f32, self.height as f32));
        self.show_status();
    }

    /// Whether what the pointer and the keys do is the screen's. A question of Sonari's own is
    /// over it.
    fn welcome_answers(&self) -> bool {
        self.welcome.open() && self.front_sheet().is_none()
    }

    pub(super) fn welcome_hover(&mut self, x: f32, y: f32) -> bool {
        if !self.welcome_answers() {
            return false;
        }
        let part = self.welcome.part_at(x, y);
        let s = self.scale;
        if let Some(guide) = self.welcome.guide.as_mut() {
            if guide.switches.pressed {
                self.list_dirty |= guide.switches.drag(x, TRAVEL * s, s);
            }
            self.list_dirty |= std::mem::replace(&mut guide.hover, part) != part;
        }
        true
    }

    pub(super) fn welcome_press(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) -> bool {
        if !self.welcome_answers() {
            return false;
        }
        // The marbles go on working beside the panel.
        if !self.welcome.covers(x, y) && self.layout.has_chrome() && self.layout.lights.hit_button(x, y).is_some() {
            return false;
        }
        let part = self.welcome.part_at(x, y);
        let reduced = self.reduced_motion();
        let on = self.welcome_switch(part);
        if let Some(guide) = self.welcome.guide.as_mut() {
            guide.pressed = part;
            guide.hover = part;
            guide.focus = None;
            if let Some((key, on)) = on {
                guide.switches.set_reduced_motion(reduced);
                guide.switches.press(key, on, Some(x));
            }
        }
        window.capture_pointer();
        self.list_dirty = true;
        true
    }

    pub(super) fn welcome_release(&mut self, window: &mut MakoAppWindow, x: f32, y: f32) -> bool {
        if !self.welcome_answers() || self.chrome_state.is_capturing() {
            return false;
        }
        window.release_pointer();
        let over = self.welcome.part_at(x, y);
        let Some(guide) = self.welcome.guide.as_mut() else {
            return true;
        };
        self.list_dirty = true;
        let pressed = guide.pressed.take();
        let dragged = if guide.switches.pressed { guide.switches.release() } else { None };
        match (pressed, dragged) {
            // Dragged to one side: it stays there, wherever the pointer is let go.
            (Some(Part::Switch(key)), Some(on)) => {
                prefs::set_toggle(&mut self.prefs.settings, key, on);
                self.settings_changed(window);
            }
            (Some(part), _) if over == pressed => self.welcome_act(window, part),
            _ => {}
        }
        true
    }

    pub(super) fn welcome_wheel(&mut self, by: f32) -> bool {
        if !self.welcome_answers() {
            return false;
        }
        self.glide_by(Scrolls::Welcome, by);
        true
    }

    /// The switch `part` is, and whether it is on.
    fn welcome_switch(&self, part: Option<Part>) -> Option<(Key, bool)> {
        let Some(Part::Switch(key)) = part else {
            return None;
        };
        let guide = self.welcome.guide.as_ref()?;
        Some((key, self.welcome_page(guide).switch(key)?))
    }

    /// Keys while the screen is open: Tab goes through what answers, the arrows through a set of
    /// choices, Return goes on, Escape leaves it for later.
    pub(super) fn welcome_key(&mut self, window: &mut MakoAppWindow, key: u16, mods: WinModifiers) -> bool {
        if !self.welcome_answers() {
            return false;
        }
        let Some(guide) = self.welcome.guide.as_ref() else {
            return true;
        };
        let (page, focus) = (self.welcome_page(guide), guide.focus);
        let room = guide.shown.as_ref().map_or(0.0, |(_, _, geom)| geom.view.height * 0.8);
        let most = guide.shown.as_ref().map_or(0.0, |(_, _, geom)| geom.most_scroll());
        let tongue = focus.and_then(|part| if let Part::Tongue(n) = part { Some(n) } else { None });
        match key {
            vk::TAB if !mods.ctrl && !mods.alt => self.welcome_focus(page.cycle(focus, mods.shift)),
            vk::LEFT if mods.alt => self.welcome_go(page.back()),
            vk::RIGHT if mods.alt => self.welcome_go(page.next()),
            vk::OEM_OPEN_BRACKET if mods.ctrl => self.welcome_go(page.back()),
            vk::OEM_CLOSE_BRACKET if mods.ctrl => self.welcome_go(page.next()),
            vk::BROWSER_BACK => self.welcome_go(page.back()),
            vk::BROWSER_FORWARD => self.welcome_go(page.next()),
            // Among the languages they only go: Space is what chooses.
            vk::LEFT | vk::UP | vk::RIGHT | vk::DOWN if tongue.is_some() && !mods.ctrl && !mods.alt => {
                let way = match key {
                    vk::LEFT => (-1, 0),
                    vk::RIGHT => (1, 0),
                    vk::UP => (0, -1),
                    _ => (0, 1),
                };
                let geom = guide.shown.as_ref().map(|(_, _, geom)| geom);
                if let Some(part) = tongue.zip(geom).and_then(|(n, geom)| geom.beside(n, way)) {
                    self.welcome_focus(Some(part));
                }
            }
            vk::LEFT | vk::UP | vk::RIGHT | vk::DOWN if !mods.ctrl && !mods.alt => {
                if let Some(part) = page.arrow(focus, matches!(key, vk::LEFT | vk::UP)) {
                    self.welcome_focus(Some(part));
                    self.welcome_act(window, part);
                }
            }
            // Nothing on the page of the news takes them: they go through it.
            vk::UP | vk::DOWN | vk::SPACE if page.step == Step::News && focus.is_none() && !mods.ctrl && !mods.alt => {
                let by = if key == vk::SPACE { room } else { LINE * self.scale };
                let back = key == vk::UP || (key == vk::SPACE && mods.shift);
                self.glide_by(Scrolls::Welcome, if back { -by } else { by });
            }
            vk::HOME | vk::END => {
                let to = if key == vk::HOME { 0.0 } else { most };
                self.glide_to(Scrolls::Welcome, to);
            }
            vk::PAGE_UP | vk::PAGE_DOWN => {
                self.glide_by(Scrolls::Welcome, if key == vk::PAGE_UP { -room } else { room });
            }
            vk::SPACE => {
                if let Some(part) = focus {
                    if let Some((key, on)) = self.welcome_switch(focus) {
                        let reduced = self.reduced_motion();
                        if let Some(guide) = self.welcome.guide.as_mut() {
                            guide.switches.set_reduced_motion(reduced);
                            guide.switches.begin(key, on);
                        }
                    }
                    self.welcome_act(window, part);
                }
            }
            vk::ENTER => {
                let button = focus.filter(|part| part.is_button());
                self.welcome_act(window, button.unwrap_or(Part::Next));
            }
            vk::ESCAPE => self.end_welcome(window, false),
            _ => {}
        }
        true
    }

    /// The keyboard's focus goes to `part`, scrolled to where it is seen.
    fn welcome_focus(&mut self, part: Option<Part>) {
        let s = self.scale;
        if let Some(guide) = self.welcome.guide.as_mut() {
            guide.focus = part;
            let shown = part.zip(guide.shown.as_ref()).map(|(part, (_, _, geom))| geom.reveal(part, guide.scroll, s));
            self.list_dirty = true;
            if let Some(to) = shown {
                self.glide_to(Scrolls::Welcome, to);
            }
        }
    }

    /// The mouse's own buttons for back and forward.
    pub(super) fn welcome_side(&mut self, forward: bool) {
        if self.welcome_answers()
            && let Some((path, step)) = self.welcome.guide.as_ref().map(|guide| (guide.path, guide.step))
        {
            self.welcome_go(if forward { path.next(step) } else { path.back(step) });
        }
    }

    fn welcome_go(&mut self, to: Option<Step>) {
        let Some((guide, to)) = self.welcome.guide.as_mut().zip(to) else {
            return;
        };
        let path = guide.path;
        guide.slide = if path.index(to) > path.index(guide.step) { Slide::Forward } else { Slide::Back };
        guide.step = to;
        guide.scroll = 0.0;
        self.glide.stop();
        // The keyboard stays on the button it pressed, where the next page has it too.
        guide.focus = guide.focus.filter(|&part| part == Part::Next || (part == Part::Back && path.back(to).is_some()) || (part == Part::Later && path.next(to).is_some()));
        guide.hover = None;
        self.list_dirty = true;
    }

    /// Does what `part` says.
    fn welcome_act(&mut self, window: &mut MakoAppWindow, part: Part) {
        let Some(guide) = self.welcome.guide.as_ref() else {
            return;
        };
        let (step, path, alone) = (guide.step, guide.path, guide.alone());
        match part {
            Part::Language(n) => {
                let Some(&choice) = guide.languages.get(n) else {
                    return;
                };
                self.prefs.settings.language = choice;
                self.settings_changed(window);
            }
            Part::Theme(n) => {
                prefs::set_choice(&mut self.prefs.settings, Key::Theme, n);
                self.settings_changed(window);
                self.damage.mark(Damage::Full);
            }
            Part::Layout(n) => {
                self.prefs.settings.tab_layout = welcome::LAYOUTS[n];
                self.settings_changed(window);
            }
            Part::Engine(n) => {
                prefs::set_choice(&mut self.prefs.settings, Key::SearchEngine, n);
                self.settings_changed(window);
            }
            Part::Switch(key) => {
                if let Some((key, on)) = self.welcome_switch(Some(Part::Switch(key))) {
                    prefs::set_toggle(&mut self.prefs.settings, key, !on);
                    self.settings_changed(window);
                }
            }
            Part::Import(n) => {
                if let Some(found) = self.browsers.get(n).filter(|_| !self.importer.busy) {
                    self.welcome.bringing = Some(Source::Browser(found.browser));
                    self.import_browser(n);
                }
            }
            Part::ImportFile | Part::ImportPasswords => {
                let file = if part == Part::ImportFile { File::Bookmarks } else { File::Passwords };
                self.welcome.bringing = Some(Source::File(file));
                self.ask_import(file);
            }
            Part::DownloadFolder => self.pending_folder = true,
            Part::DefaultBrowser => super::input::make_default_browser(),
            Part::Tongue(n) => self.press_tongue(n),
            Part::Back => self.welcome_go(path.back(step)),
            Part::Changes => {
                self.end_welcome(window, false);
                self.open_tab(window, &super::update::page_of(news::OF), true);
                self.after_switch(window);
            }
            Part::Later => self.end_welcome(window, false),
            // Alone, the page stays to show them come.
            Part::Next if step == Step::Tongues && self.fetch_wanted() && alone => {}
            Part::Next => match path.next(step) {
                Some(next) => self.welcome_go(Some(next)),
                None => self.end_welcome(window, true),
            },
        }
        self.list_dirty = true;
    }

    /// One frame of what moves in the screen itself; its pages are the compositor's to move.
    pub(super) fn step_welcome(&mut self, now: Instant) {
        if self.welcome.going.is_some_and(|since| since.elapsed() >= GONE) {
            (self.welcome.layer, self.welcome.going) = (None, None);
        }
        if let Some(guide) = self.welcome.guide.as_mut().filter(|guide| guide.playing()) {
            self.list_dirty |= guide.play(now);
        }
        let Some(key) = self.welcome.guide.as_ref().and_then(|guide| guide.switches.control) else {
            return;
        };
        let on = self.welcome_switch(Some(Part::Switch(key))).map(|(_, on)| on);
        if let Some(guide) = self.welcome.guide.as_mut() {
            let moved = guide.switches.step(now, on);
            let motion = guide.switches.motion();
            if moved || motion != guide.motion {
                guide.motion = motion;
                self.list_dirty = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn guide() -> Guide {
        Guide {
            step: Step::default(),
            greet: Greet::New,
            path: Path::WHOLE,
            wanted: Vec::new(),
            asked: Vec::new(),
            languages: Vec::new(),
            programs: Vec::new(),
            hover: None,
            pressed: None,
            focus: None,
            scroll: 0.0,
            slide: Slide::Stay,
            switches: SwitchPhysics::default(),
            motion: None,
            shown: None,
            all: None,
            begun: Default::default(),
            played: Played::default(),
            plates: None,
            since: Instant::now(),
        }
    }

    #[test]
    fn the_commonest_languages_come_first_and_each_is_there_once() {
        for lang in Language::ALL {
            let names = sonari_strings_in(lang).tongues;
            for into in ["pt", "en", "sq"] {
                let (codes, popular) = offered(names, &tongues::sources(into));
                assert_eq!(popular, if into == "sq" { 12 } else { 11 }, "the one read in is not among them");
                assert!(!codes.contains(&into) && codes.len() == tongues::sources(into).len(), "{lang:?} {into}");
                let mut once = codes.clone();
                once.sort_unstable();
                once.dedup();
                assert_eq!(once.len(), codes.len());
            }
        }
    }

    #[test]
    fn the_foot_tells_how_what_was_asked_for_goes() {
        let t = sonari_strings_in(Language::EnUs);
        let pack = |from, into| tongues::pack(from, into).expect("listed");
        let (es, en) = (pack("es", "en"), pack("en", "pt"));
        let of = |greet, asked: &[&'static Pack], states: [PackState; 2]| {
            let path = if greet == Greet::Tongues { Path::TONGUES } else { Path::WHOLE };
            let guide = Guide { greet, path, asked: asked.to_vec(), ..guide() };
            guide.news(|one| states[usize::from(one != es)], t)
        };
        use PackState::{Coming, Failed, Missing, Ready, Waiting};
        assert_eq!(of(Greet::Tongues, &[], [Ready; 2]), "", "nothing was asked for");
        assert_eq!(of(Greet::New, &[es, en], [Ready; 2]), "", "the dots are there");
        assert_eq!(of(Greet::Tongues, &[es, en], [Ready; 2]), t.tr_ready);
        assert_eq!(of(Greet::Tongues, &[es, en], [Ready, Failed]), t.tr_did_not);
        assert_eq!(of(Greet::Tongues, &[es, en], [Missing; 2]), "", "all of it was stopped");
        assert_eq!(of(Greet::Tongues, &[es, en], [Ready, Missing]), t.tr_ready, "what was stopped is not waited for");
        let half = of(Greet::Tongues, &[es, en], [Ready, Waiting]);
        let all = megabytes(es.packed() + en.packed());
        assert!(half.ends_with(&format!("of {all} MB")) || half == t.tr_waiting, "{half}");
        assert!(of(Greet::Tongues, &[es, en], [Ready, Coming(0.5)]).ends_with(&format!("of {all} MB")));
    }

    #[test]
    fn it_asks_for_frames_only_while_a_switch_moves_or_it_goes_away() {
        let mut welcome = Welcome::default();
        assert!(!welcome.open() && !welcome.moving() && !welcome.covers(10.0, 10.0));
        welcome.guide = Some(guide());
        assert!(welcome.open() && !welcome.moving(), "open and still");
        let mut now = Instant::now();
        if let Some(guide) = welcome.guide.as_mut() {
            guide.switches.begin(Key::BlockTrackers, false);
        }
        assert!(welcome.moving());
        for _ in 0..600 {
            now += Duration::from_millis(16);
            if let Some(guide) = welcome.guide.as_mut() {
                guide.switches.step(now, Some(true));
            }
        }
        assert!(!welcome.moving(), "the switch settles");
        (welcome.guide, welcome.going) = (None, Some(now));
        assert!(welcome.moving() && !welcome.open(), "until its layer is gone");
        welcome.lose_layer();
        assert!(!welcome.moving());
    }

    #[test]
    fn the_pictures_of_the_news_move_once_when_they_are_seen() {
        let start = Instant::now();
        let ms = |n: u64| start + Duration::from_millis(n);
        let mut guide = Guide { path: Path::NEWS, step: Step::News, since: start, ..guide() };
        assert!(!guide.playing() && !guide.play(ms(50)), "nothing is seen yet");
        guide.begin([0, 1].into_iter(), true, start);
        assert!(guide.playing() && !guide.play(ms(300)), "the panel is still coming");
        assert!(guide.play(ms(700)) && guide.played[0] > 0.3 && guide.played[2] == 0.0);
        guide.play(ms(10_000));
        assert_eq!(guide.played[..3], [news::STILL, news::STILL, 0.0]);
        assert!(!guide.playing(), "it settles");
        // One further down begins once it is there, and those before stay as they are.
        guide.begin([1, 2].into_iter(), true, ms(10_000));
        guide.play(ms(10_500));
        assert!(guide.playing() && guide.played[1] == news::STILL && (guide.played[2] - 0.5).abs() < 0.01);
        // With nothing to move it is where it stays at once.
        guide.begin([3, 4].into_iter(), false, ms(10_500));
        guide.play(ms(20_000));
        assert!(!guide.playing() && guide.played == [news::STILL; Art::ALL.len()]);
    }

    #[test]
    fn what_was_brought_over_is_marked_unless_its_history_was_in_use() {
        let read = |from, history_locked| Outcome::Read { from, imported: Default::default(), history_locked, tabs: Some(Vec::new()) };
        let mut welcome = Welcome { bringing: Some(Source::Browser(Browser::Chrome)), ..Welcome::default() };
        welcome.came(&read(Some(Browser::Chrome), true));
        assert!(welcome.brought.is_empty() && welcome.bringing.is_none());
        welcome.came(&Outcome::Read { from: Some(Browser::Chrome), imported: Default::default(), history_locked: false, tabs: None });
        assert!(welcome.brought.is_empty(), "its tabs were in use");
        for _ in 0..2 {
            welcome.came(&read(Some(Browser::Chrome), false));
        }
        welcome.came(&read(None, false));
        welcome.came(&Outcome::Failed(Some(Browser::Edge)));
        welcome.came(&Outcome::NoLogins);
        assert_eq!(welcome.brought, [Source::Browser(Browser::Chrome)]);
    }
}
