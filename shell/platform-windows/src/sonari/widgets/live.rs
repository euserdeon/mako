//! What the Start Page's widgets show now: their words, from Sonari's own data, the clock, the
//! computer and the files they were given; and what wakes the window when any of it changes.
//! Nothing runs while no widget that needs it is seen.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use mako_ui::geom::RectF;
use shell_core::calendar::cities::find_city;
use shell_core::calendar::clocks::format_offset;
use shell_core::calendar::date::{Date, TimeOfDay, Weekday, month_grid};
use shell_core::calendar::text::{day_and_month, format_time};
use shell_core::calendar::calendar_strings;
use shell_core::i18n::format::format_percent;
use shell_core::i18n::{fill, ui_strings};
use shell_core::sonari::downloads::{DownloadState, format_size};
use shell_core::sonari::display_address;
use shell_core::sonari::settings::StartBackground;
use shell_core::sonari::start::{ClockFace, Kind, Place, StartBoard, Widget, WidgetId, WidgetKind, WidgetLook};
use shell_core::{IconBitmap, MediaPlaybackState};

use super::{ClockView, Item, Laid, MediaView, StartData, StartGeom, View, start_geometry};
use crate::app_window::{AppWakeHandle, MakoAppWindow};
use crate::sonari::favorites::entry_of;
use crate::sonari::pages::Entry;
use crate::sonari::{SonariApp, Surface};
use crate::system_status::{LocalClockNow, MediaWatcher};

/// How many pages the Reading List and the closed tabs show when Sonari lays the page out, and at
/// most in a widget of the user's.
const FEW: usize = 6;
const MANY: usize = 40;
/// The most sites Frequently Visited shows.
const FREQUENT: usize = 12;
/// The largest a photo is decoded, on a side.
const MOST_PHOTO: u32 = 1600;
/// The files a slide show takes from its folder.
const PICTURES: [&str; 8] = ["jpg", "jpeg", "png", "webp", "bmp", "gif", "heic", "tiff"];
/// The least a slide show leaves a picture, in seconds.
pub(in crate::sonari) const FASTEST_SLIDES: u32 = 5;
/// The sound a timer ends with.
const TIMER_SOUND: u8 = 1;

/// Wakes the window at a moment, asleep until then.
struct Ticker {
    shared: Arc<(Mutex<Tick>, Condvar)>,
    wake: AppWakeHandle,
    started: bool,
}

#[derive(Default)]
struct Tick {
    at: Option<Instant>,
    rang: bool,
    closed: bool,
}

impl Ticker {
    fn new(wake: AppWakeHandle) -> Self {
        Self { shared: Arc::default(), wake, started: false }
    }

    fn set(&mut self, at: Option<Instant>) {
        if at.is_none() && !self.started {
            return;
        }
        let mut tick = self.shared.0.lock().unwrap_or_else(PoisonError::into_inner);
        if tick.at == at {
            return;
        }
        // Later than what it waits for: it finds out when it wakes by itself.
        let sooner = tick.at.is_none_or(|was| at.is_some_and(|at| at < was));
        tick.at = at;
        drop(tick);
        if !self.started {
            let (shared, wake) = (self.shared.clone(), self.wake);
            self.started = std::thread::Builder::new().name("sonari-ticker".into()).spawn(move || tick_on(&shared, || wake.wake())).is_ok();
        } else if sooner {
            self.shared.1.notify_all();
        }
    }

    /// Whether the moment came since this was last asked.
    fn rang(&self) -> bool {
        self.started && std::mem::take(&mut self.shared.0.lock().unwrap_or_else(PoisonError::into_inner).rang)
    }
}

impl Drop for Ticker {
    fn drop(&mut self) {
        self.shared.0.lock().unwrap_or_else(PoisonError::into_inner).closed = true;
        self.shared.1.notify_all();
    }
}

fn tick_on(shared: &(Mutex<Tick>, Condvar), wake: impl Fn()) {
    let mut tick = shared.0.lock().unwrap_or_else(PoisonError::into_inner);
    while !tick.closed {
        let now = Instant::now();
        tick = match tick.at {
            Some(at) if at <= now => {
                tick.at = None;
                tick.rang = true;
                wake();
                tick
            }
            Some(at) => shared.1.wait_timeout(tick, at - now).unwrap_or_else(PoisonError::into_inner).0,
            None => shared.1.wait(tick).unwrap_or_else(PoisonError::into_inner),
        };
    }
}

/// A picture wanted: its file, and how large on a side.
type Wanted = (PathBuf, u32);

/// What the photos' thread is asked for, and what it says.
enum Ask {
    Picture(Wanted),
    Folder(String),
}

enum Said {
    /// None when the file is no picture.
    Picture(Wanted, Option<IconBitmap>),
    Folder(String, Vec<PathBuf>),
}

/// The files of a slide show's folder, in order.
#[derive(Default)]
struct Listing {
    files: Vec<PathBuf>,
    /// It was read, once at least, and it is not to be read again now.
    known: bool,
    fresh: bool,
}

/// The photo widgets' pictures, decoded on a thread of their own.
struct Photos {
    /// What each file came to: its number, or none when it is no picture.
    known: HashMap<Wanted, Option<u64>>,
    asked: HashSet<Wanted>,
    folders: HashMap<String, Listing>,
    pictures: HashMap<u64, IconBitmap>,
    next: u64,
    ask: Option<Sender<Ask>>,
    said: (Sender<Said>, Receiver<Said>),
    wake: AppWakeHandle,
}

impl Photos {
    fn new(wake: AppWakeHandle) -> Self {
        Self {
            known: HashMap::new(),
            asked: HashSet::new(),
            folders: HashMap::new(),
            pictures: HashMap::new(),
            next: 0,
            ask: None,
            said: channel(),
            wake,
        }
    }

    /// Wakes another window from now on. What did not come yet is asked for again.
    fn wakes(&mut self, wake: AppWakeHandle) {
        self.wake = wake;
        self.ask = None;
        self.asked.clear();
        for listing in self.folders.values_mut().filter(|l| !l.known) {
            listing.fresh = false;
        }
    }

    fn want(&mut self, wanted: Wanted) {
        if !self.known.contains_key(&wanted) && self.asked.insert(wanted.clone()) {
            self.ask(Ask::Picture(wanted));
        }
    }

    fn ask(&mut self, what: Ask) {
        let ask = self.ask.get_or_insert_with(|| {
            let (ask, asked) = channel::<Ask>();
            let (say, wake) = (self.said.0.clone(), self.wake);
            let _ = std::thread::Builder::new().name("sonari-photos".into()).spawn(move || {
                for what in asked {
                    let said = match what {
                        Ask::Picture((path, most)) => {
                            let picture = std::fs::read(&path).ok().and_then(|bytes| crate::sonari::image::decode_away(&bytes, most));
                            Said::Picture((path, most), picture)
                        }
                        Ask::Folder(folder) => {
                            let files = pictures_in(Path::new(&folder));
                            Said::Folder(folder, files)
                        }
                    };
                    if say.send(said).is_err() {
                        return;
                    }
                    wake.wake();
                }
            });
            ask
        });
        let _ = ask.send(what);
    }

    /// Whether any came.
    fn take(&mut self) -> bool {
        let mut any = false;
        while let Ok(said) = self.said.1.try_recv() {
            any = true;
            match said {
                Said::Picture(wanted, picture) => {
                    self.asked.remove(&wanted);
                    let number = picture.map(|p| {
                        self.next += 1;
                        self.pictures.insert(self.next, p);
                        self.next
                    });
                    self.known.insert(wanted, number);
                }
                Said::Folder(folder, files) => {
                    if let Some(listing) = self.folders.get_mut(&folder) {
                        (listing.files, listing.known) = (files, true);
                    }
                }
            }
        }
        any
    }

    /// Lets go of all but `used`.
    fn keep(&mut self, used: &HashSet<Wanted>) {
        self.known.retain(|wanted, _| used.contains(wanted));
        let numbers: HashSet<u64> = self.known.values().flatten().copied().collect();
        self.pictures.retain(|n, _| numbers.contains(n));
    }

    /// What `folder` has, as last read; none before that. It is read again when it was forgotten.
    fn folder(&mut self, folder: &str) -> Option<&[PathBuf]> {
        if !self.folders.get(folder).is_some_and(|l| l.fresh) {
            self.folders.entry(folder.to_string()).or_default().fresh = true;
            self.ask(Ask::Folder(folder.to_string()));
        }
        self.folders.get(folder).filter(|l| l.known).map(|l| l.files.as_slice())
    }
}

/// The pictures in `folder`, by name.
fn pictures_in(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|f| f.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| PICTURES.contains(&e.to_lowercase().as_str())))
        .take(5000)
        .collect();
    files.sort();
    files
}

/// Which of `count` pictures a slide show is at, `skipped` further by hand.
fn slide_at(secs: u64, every: u32, skipped: usize, count: usize) -> usize {
    ((secs / u64::from(every.max(FASTEST_SLIDES))) as usize).wrapping_add(skipped) % count.max(1)
}

/// What the widgets have beyond the page itself.
pub(in crate::sonari) struct Live {
    /// How far each widget's list is scrolled, and how many months a calendar is from this one.
    pub scroll: HashMap<WidgetId, f32>,
    months: HashMap<WidgetId, i64>,
    /// How many pictures a slide show was moved on by hand.
    skipped: HashMap<WidgetId, usize>,
    ticker: Ticker,
    photos: Photos,
    media: Option<MediaWatcher>,
    playing: MediaPlaybackState,
    cover: u64,
    pub weather: super::weather::Weather,
}

impl Live {
    pub(in crate::sonari) fn new(wake: AppWakeHandle) -> Self {
        Self {
            scroll: HashMap::new(),
            months: HashMap::new(),
            skipped: HashMap::new(),
            ticker: Ticker::new(wake),
            photos: Photos::new(wake),
            media: None,
            playing: MediaPlaybackState::default(),
            cover: 0,
            weather: super::weather::Weather::new(wake),
        }
    }

    /// The window is another one now: it is the one woken, for what is still waited for too.
    pub(in crate::sonari) fn wakes(&mut self, wake: AppWakeHandle) {
        self.ticker = Ticker::new(wake);
        self.photos.wakes(wake);
        self.weather.wakes(wake);
        // Started again when next needed.
        self.media = None;
    }

    pub(in crate::sonari) fn pictures(&self) -> &HashMap<u64, IconBitmap> {
        &self.photos.pictures
    }

    pub(in crate::sonari) fn cover(&self) -> Option<&IconBitmap> {
        self.playing.cover()
    }

    /// Looks into a slide show's folder again when it is next shown.
    pub(in crate::sonari) fn forget_folders(&mut self) {
        for listing in self.photos.folders.values_mut() {
            listing.fresh = false;
        }
    }

    /// Turns calendar `id` by so many months; none brings it back to this one.
    pub(in crate::sonari) fn turn_month(&mut self, id: WidgetId, by: i64) {
        let months = self.months.entry(id).or_default();
        *months = if by == 0 { 0 } else { (*months + by).clamp(-1200, 1200) };
    }

    pub(in crate::sonari) fn next_slide(&mut self, id: WidgetId) {
        *self.skipped.entry(id).or_default() += 1;
    }
}

/// Milliseconds since 1970.
pub(in crate::sonari) fn unix_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

pub(in crate::sonari) fn today() -> Date {
    let now = LocalClockNow::now();
    Date::new(now.year, now.month, now.day)
}

/// What `rect` of `area` is in DIPs from the page's middle and top: what [`super::on_page`] undoes.
pub(in crate::sonari) fn place_of(rect: RectF, area: RectF, s: f32) -> Place {
    let middle = (area.x + area.width * 0.5).round();
    let dips = |px: f32| (px / s).round() as i32;
    let (x, y) = (dips(rect.x - middle), dips(rect.y - area.y));
    Place::new(x, y, dips(rect.right() - middle) - x, dips(rect.bottom() - area.y) - y)
}

/// Milliseconds left of a timer; `None` once it is over.
pub(in crate::sonari) fn timer_left(seconds: u32, ends: Option<u64>, left: Option<u64>, now: u64) -> Option<u64> {
    let all = u64::from(seconds) * 1000;
    match (ends, left) {
        (Some(ends), _) => (ends > now).then(|| (ends - now).min(all)),
        (None, Some(0)) => None,
        (None, Some(left)) => Some(left.min(all)),
        (None, None) => Some(all),
    }
}

/// A time to go or gone, in seconds: `5:00`, `1:02:03`.
pub(in crate::sonari) fn span(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// The digits alone of a time as the user reads them: a 12-hour clock's halves are left out.
fn clock_text(time: TimeOfDay, h24: bool) -> String {
    let text = format_time(time, h24);
    text.split_once(' ').map_or(text.clone(), |(digits, _)| digits.to_string())
}

/// When a widget next shows something else, in milliseconds from `now` (milliseconds since 1970);
/// `minute` and `day` are how far the clock's next ones are.
fn next_change(kind: &WidgetKind, now: u64, minute: u64, day: u64) -> Option<u64> {
    // A little after, so that the clock is past it for certain.
    const PAST: u64 = 15;
    match kind {
        WidgetKind::Clock { seconds: true, .. } => Some(1000 - now % 1000 + PAST),
        WidgetKind::Clock { .. } | WidgetKind::World { .. } => Some(minute + PAST),
        // The day may also change by hand, or while the computer sleeps.
        WidgetKind::Date | WidgetKind::Calendar | WidgetKind::Countdown { .. } => Some(day.min(3_600_000) + PAST),
        WidgetKind::Timer { ends: Some(ends), .. } => Some(ends.saturating_sub(now) % 1000 + PAST),
        WidgetKind::Stopwatch { since: Some(since), gathered } => Some(1000 - (now.saturating_sub(*since) + gathered) % 1000 + PAST),
        WidgetKind::Slides { every, folder } if !folder.is_empty() => {
            let every = u64::from((*every).max(FASTEST_SLIDES)) * 1000;
            Some(every - now % every + PAST)
        }
        _ => None,
    }
}

impl SonariApp {
    /// Whether the user's clock has 24 hours.
    fn h24(&self) -> bool {
        self.appearance.menu_bar.clock_24h.unwrap_or_else(crate::system_prefers_24h_clock)
    }

    /// The Start Page's page in front, when the user has pages of their own.
    pub(in crate::sonari) fn board(&self) -> Option<&StartBoard> {
        self.start_pages().page()
    }

    /// What the Start Page shows.
    pub(in crate::sonari) fn start_data(&self) -> StartData {
        self.start_data_of(self.board())
    }

    /// What it shows with the widgets of `board`, or as Sonari lays it out by itself.
    pub(super) fn start_data_of(&self, board: Option<&StartBoard>) -> StartData {
        let mut data = StartData {
            favorites: self.start_favorites(),
            favorites_title: self.profile_told().map(|name| fill(self.strings().start_favorites_of, &[&name])),
            shortcut: !self.private,
            credit: self.space_behind(),
            ..StartData::default()
        };
        let pages = self.start_pages();
        if pages.pages.len() > 1 {
            data.pages = Some((pages.current, pages.pages.len()));
        }
        // While it is arranged any may be put on it.
        let has = |kind: Kind| self.editing.is_some() || board.is_none_or(|b| b.has(kind));
        let rows = if board.is_some() { MANY } else { FEW };
        if !self.private && has(Kind::Frequent) {
            data.frequent = self.library.frequently_visited(FREQUENT).iter().map(|v| Entry::new(&v.title, &v.url)).collect();
        }
        if !self.private && has(Kind::Reading) {
            let unread = self.library.reading_list.iter().filter(|r| !r.read).take(rows);
            data.reading = unread.map(|r| Entry { detail: display_address(&r.url), ..Entry::new(&r.title, &r.url) }).collect();
        }
        if has(Kind::Closed) {
            data.closed = self.tabs.closed().take(rows).map(|url| Entry::new("", url)).collect();
        }
        match board {
            Some(board) => {
                data.laid = Laid::ByUser { margin: i32::from(board.margin) };
                data.items = board.widgets.iter().map(|w| self.item_of(w, board.look)).collect();
            }
            None => {
                let kinds = [
                    (WidgetKind::Search, true),
                    (WidgetKind::Monitor, self.settings().start_monitor),
                    (WidgetKind::Reading, self.private),
                    (WidgetKind::Favorites, true),
                    (WidgetKind::Frequent, !data.frequent.is_empty()),
                    (WidgetKind::Reading, !data.reading.is_empty()),
                    (WidgetKind::Closed, !data.closed.is_empty()),
                ];
                data.items = kinds
                    .into_iter()
                    .enumerate()
                    .filter(|(_, (_, shown))| *shown)
                    .map(|(n, (kind, _))| self.item_of(&Widget::new(n as WidgetId + 1, kind, Place::default()), WidgetLook::default()))
                    .collect();
            }
        }
        data
    }

    pub(super) fn item_of(&self, widget: &Widget, page: WidgetLook) -> Item {
        let place = widget.place;
        Item {
            id: widget.id,
            kind: widget.kind.kind(),
            place: RectF::new(place.x as f32, place.y as f32, place.w as f32, place.h as f32),
            look: widget.look.over(page),
            title: widget.title,
            grows: widget.grows,
            scroll: self.live.scroll.get(&widget.id).copied().unwrap_or(0.0),
            view: self.view(widget.id, &widget.kind),
            pop: 1.0,
            lifted: false,
        }
    }

    pub(in crate::sonari) fn start_geom(&self, data: &StartData) -> StartGeom {
        let mut geom = start_geometry(self.layout.page, self.scale, data, self.start_scroll);
        if let Some(editing) = &self.editing {
            if !editing.over {
                // The bar is there, and does what they do.
                (geom.settings, geom.customize) = (RectF::default(), RectF::default());
                geom.height += super::editing::ROOM * self.scale;
                // The dots stand on the bar.
                let up = ((super::panel::BAR + super::panel::MARGIN) * self.scale).round();
                for dot in &mut geom.dots {
                    dot.y -= up;
                }
            }
            geom.over = editing.pieces(self.scale);
        }
        geom
    }

    /// What the widgets of `data` show now, their pages and files aside.
    pub(in crate::sonari) fn refresh_views(&self, data: &mut StartData) {
        let board = self.board();
        for item in &mut data.items {
            let kind = match (item.kind, board) {
                (Kind::Monitor, None) => WidgetKind::Monitor,
                (_, Some(board)) => match board.widget(item.id) {
                    Some(widget) => widget.kind.clone(),
                    None => continue,
                },
                _ => continue,
            };
            item.view = self.view(item.id, &kind);
        }
    }

    /// The picture behind the page in front is NASA's.
    pub(in crate::sonari) fn space_behind(&self) -> bool {
        self.background_now().from == StartBackground::Space
    }

    /// What widget `id`, of `kind`, shows now.
    pub(in crate::sonari) fn view(&self, id: WidgetId, kind: &WidgetKind) -> View {
        let t = self.strings();
        let ui = ui_strings(self.lang);
        let cal = calendar_strings(self.lang);
        let month_name = |date: Date| ui.months_full[usize::from(date.month.clamp(1, 12)) - 1];
        match kind {
            WidgetKind::Search | WidgetKind::Favorites | WidgetKind::Frequent | WidgetKind::Closed | WidgetKind::Reading => View::Plain,
            WidgetKind::Folder { folder } => {
                let inside = self.library.favorites_in(*folder).filter(|_| *folder != 0);
                View::Tiles {
                    title: self.library.favorite(*folder).map_or_else(|| t.widget_folder.to_string(), |f| f.label()),
                    nothing: if inside.is_some() { t.widget_nothing_yet } else { t.widget_choose_folder }.to_string(),
                    entries: inside.unwrap_or_default().iter().map(entry_of).collect(),
                }
            }
            WidgetKind::Shortcut { url, name } => View::Shortcut((!url.is_empty()).then(|| Entry::new(name, url))),
            WidgetKind::Tabs => View::Rows {
                title: t.widget_tabs.to_string(),
                entries: self
                    .tabs
                    .all()
                    .iter()
                    .enumerate()
                    .map(|(n, tab)| Entry { dimmed: n == self.tabs.active_index(), ..Entry::new(&tab.label(t.new_tab), &tab.url) })
                    .collect(),
                nothing: String::new(),
            },
            WidgetKind::Downloads => View::Rows {
                title: t.downloads_title.to_string(),
                entries: self.library.downloads.items.iter().take(MANY).map(|d| self.download_entry(d)).collect(),
                nothing: t.widget_no_downloads.to_string(),
            },
            WidgetKind::Monitor => View::Monitor(self.monitor_cells()),
            WidgetKind::Clock { face, seconds } => {
                let now = LocalClockNow::now();
                let mut text = clock_text(TimeOfDay::new(now.hour, now.minute), self.h24());
                if *seconds {
                    text = format!("{text}:{:02}", now.second);
                }
                let date = Date::new(now.year, now.month, now.day);
                let detail = shell_core::calendar::text::long_date(date, ui, cal);
                View::Clock {
                    hands: *face == ClockFace::Hands,
                    now: ClockView { hour: now.hour, minute: now.minute, second: seconds.then_some(now.second), text, detail, name: String::new() },
                }
            }
            WidgetKind::World { cities } => View::World(cities.iter().filter_map(|city| self.city(city)).collect()),
            WidgetKind::Date => {
                let date = today();
                View::Date {
                    weekday: ui.weekdays_full[usize::from(date.weekday().index())].to_string(),
                    day: date.day.to_string(),
                    month: month_name(date).to_string(),
                }
            }
            WidgetKind::Calendar => {
                let today = today();
                let shown = today.first_of_month().add_months(self.live.months.get(&id).copied().unwrap_or(0));
                let first = Weekday::Sunday;
                View::Calendar {
                    title: if shown.year == today.year { month_name(shown).to_string() } else { format!("{} {}", month_name(shown), shown.year) },
                    days: std::array::from_fn(|n| ui.weekdays_letter[(usize::from(first.index()) + n) % 7]),
                    grid: Box::new(month_grid(shown.year, shown.month, first)),
                    month: shown.month,
                    today,
                }
            }
            WidgetKind::Countdown { name, day } => {
                let left = day.to_days() - today().to_days();
                let unit = match left {
                    0 => t.widget_day_is_today,
                    1 => t.widget_day_left,
                    2.. => t.widget_days_left,
                    -1 => t.widget_day_since,
                    _ => t.widget_days_since,
                };
                View::Countdown {
                    name: if name.is_empty() { day_and_month(*day, ui, cal) } else { name.clone() },
                    number: left.abs().to_string(),
                    unit: unit.to_string(),
                    date: format!("{}, {}", day_and_month(*day, ui, cal), day.year),
                }
            }
            WidgetKind::Timer { seconds, ends, left } => {
                let now = unix_ms();
                let rest = timer_left(*seconds, *ends, *left, now);
                let all = u64::from((*seconds).max(1)) * 1000;
                View::Timer {
                    text: span(rest.unwrap_or(0).div_ceil(1000)),
                    gone: 1.0 - rest.unwrap_or(0) as f32 / all as f32,
                    running: ends.is_some() && rest.is_some(),
                    over: rest.is_none(),
                }
            }
            WidgetKind::Stopwatch { since, gathered } => {
                let ms = gathered + since.map_or(0, |since| unix_ms().saturating_sub(since));
                let mark = t.decimal_mark;
                View::Stopwatch {
                    // The tenths would have it drawn ten times a second: they are told once it stops.
                    text: if since.is_some() || ms == 0 { span(ms / 1000) } else { format!("{}{mark}{}", span(ms / 1000), ms / 100 % 10) },
                    running: since.is_some(),
                    fresh: ms == 0,
                }
            }
            WidgetKind::Note { text } => View::Note {
                text: text.clone(),
                hint: if self.private { String::new() } else { t.widget_write_here.to_string() },
                at: self.writing.as_ref().and_then(|w| w.note(id)),
            },
            WidgetKind::Todos { items } => View::Todos {
                items: items.clone(),
                hint: if self.private { String::new() } else { t.widget_add_todo.to_string() },
                writing: self.writing.as_ref().and_then(|w| w.todo(id)),
            },
            WidgetKind::Photo { path } => View::Photo { picture: self.photo(Path::new(path)), hint: t.widget_choose_photo.to_string() },
            WidgetKind::Slides { folder, every } => {
                let files = self.live.photos.folders.get(folder);
                let skipped = self.live.skipped.get(&id).copied().unwrap_or(0);
                let file = files.and_then(|l| l.files.get(slide_at(unix_ms() / 1000, *every, skipped, l.files.len())));
                let nothing = files.is_some_and(|l| l.known && l.files.is_empty()) && !folder.is_empty();
                View::Photo {
                    picture: file.and_then(|f| self.photo(f)),
                    hint: if nothing { t.widget_no_pictures } else { t.widget_choose_pictures }.to_string(),
                }
            }
            WidgetKind::Computer => {
                let stats = self.monitor_stats.unwrap_or_default();
                let cell = |name: &str, part: f32| (name.to_string(), format_percent(&format!("{:.0}", part * 100.0), self.lang), part);
                View::Computer { cells: [cell(t.monitor_cpu, stats.busy), cell(t.monitor_memory, stats.used)] }
            }
            WidgetKind::Media => {
                let p = &self.live.playing;
                View::Media(MediaView { active: p.active, playing: p.playing, title: p.title.clone(), artist: p.artist.clone(), cover: self.live.cover })
            }
            WidgetKind::Weather { city, latitude, longitude, fahrenheit } => {
                View::Weather(self.live.weather.view(t, ui, city, (*latitude, *longitude), *fahrenheit, self.h24()))
            }
        }
    }

    /// The picture of `path` as it was last decoded.
    fn photo(&self, path: &Path) -> Option<u64> {
        // The one of the size asked for now, else another still kept.
        let of = |(at, _): &(&Wanted, &Option<u64>)| at.0 == path;
        self.live.photos.known.iter().filter(of).filter_map(|(_, n)| *n).max()
    }

    fn city(&self, name: &str) -> Option<ClockView> {
        let cal = calendar_strings(self.lang);
        let city = find_city(name)?;
        let (at, day, diff) = crate::calendar::city_now(city.zone)?;
        let day = match day {
            ..0 => cal.yesterday,
            0 => cal.today,
            _ => cal.tomorrow,
        };
        let far = if diff == 0 { cal.same_time.to_string() } else { format_offset(diff, self.lang) };
        Some(ClockView {
            hour: at.time.hour,
            minute: at.time.minute,
            second: None,
            text: clock_text(at.time, self.h24()),
            detail: format!("{day}, {far}"),
            name: city.name(self.lang).to_string(),
        })
    }

    fn download_entry(&self, d: &shell_core::sonari::downloads::Download) -> Entry {
        let t = self.strings();
        let mark = t.decimal_mark.chars().next().unwrap_or('.');
        let size = format_size(d.total.unwrap_or(d.received), mark);
        let detail = match d.state {
            DownloadState::InProgress | DownloadState::Paused => match d.fraction() {
                Some(part) => format!("{:.0}% \u{00B7} {size}", part * 100.0),
                None => size,
            },
            DownloadState::Completed => size,
            _ => t.download_failed.to_string(),
        };
        Entry { title: d.name.clone(), detail, dimmed: d.state != DownloadState::Completed, ..Entry::default() }
    }

    /// Each measure of the monitor's, and what it says now.
    fn monitor_cells(&self) -> [(String, String); 4] {
        let t = self.strings();
        let mark = t.decimal_mark.chars().next().unwrap_or('.');
        let said = |what: Option<String>| what.unwrap_or_else(|| "\u{2014}".to_string());
        let stats = self.monitor_stats;
        [
            (t.monitor_memory.to_string(), said(stats.map(|s| format_size(s.memory, mark)))),
            (t.monitor_processes.to_string(), said(stats.map(|s| s.processes.to_string()))),
            (t.monitor_cpu.to_string(), said(stats.map(|s| format_percent(&format!("{:.1}", s.cpu).replace('.', &mark.to_string()), self.lang)))),
            (t.monitor_frames.to_string(), said(stats.map(|_| fill(t.monitor_per_second, &[&self.frame_rate.round()])))),
        ]
    }

    /// Has what the widgets on screen need, and nothing else, kept up to date.
    pub(in crate::sonari) fn sync_live(&mut self, window: &MakoAppWindow) {
        let seen = self.surface() == Surface::Start && !window.is_minimized() && !self.closing;
        let widgets: Vec<(WidgetId, WidgetKind, Place)> = match self.board() {
            Some(board) if seen => board.widgets.iter().map(|w| (w.id, w.kind.clone(), w.place)).collect(),
            _ => Vec::new(),
        };
        let has = |kind: Kind| widgets.iter().any(|(_, k, _)| k.kind() == kind);
        let monitor = if self.board().is_some() { has(Kind::Monitor) } else { seen && self.settings().start_monitor };
        self.monitor.set_on(monitor, has(Kind::Computer));
        if !monitor && !has(Kind::Computer) {
            self.monitor_stats = None;
        }
        if !has(Kind::Media) {
            self.live.media = None;
        } else if self.live.media.is_none() {
            let watcher = MediaWatcher::start(self.live.playing.clone());
            let wake = window.wake_handle();
            watcher.on_change(move || wake.wake());
            self.live.media = Some(watcher);
        }
        self.sync_photos(&widgets, seen);
        // A private window asks nobody for anything of its own.
        let spots: Vec<_> = widgets
            .iter()
            .filter_map(|(_, kind, _)| match kind {
                WidgetKind::Weather { city, latitude, longitude, .. } if !city.is_empty() && !self.private => Some((*latitude, *longitude)),
                _ => None,
            })
            .collect();
        for &spot in &spots {
            self.live.weather.want(spot);
        }
        // The next thing to change, among what is seen; and the end of any timer, seen or not.
        let (now, clock) = (unix_ms(), LocalClockNow::now());
        let minute = 60_000 - (u64::from(clock.second) * 1000 + u64::from(clock.millisecond)).min(59_999);
        let day = minute + (23 * 60 + 59 - u64::from(clock.hour) * 60 - u64::from(clock.minute)) * 60_000;
        let mut next = widgets.iter().filter_map(|(_, kind, _)| next_change(kind, now, minute, day)).min();
        for widget in self.start_pages().pages.iter().flat_map(|p| &p.widgets) {
            if let WidgetKind::Timer { ends: Some(ends), .. } = widget.kind {
                let left = ends.saturating_sub(now) + 15;
                next = Some(next.map_or(left, |n| n.min(left)));
            }
        }
        next = [next, self.live.weather.next_look(&spots)].into_iter().flatten().min();
        // To the same moment while nothing changes, or the thread would be told anew each frame.
        let at = next.map(|ms| Instant::now() + Duration::from_millis(ms));
        let near = |a: Instant, b: Instant| if a > b { a - b } else { b - a } < Duration::from_millis(12);
        let set = self.live.ticker.shared.0.lock().unwrap_or_else(PoisonError::into_inner).at;
        if !matches!((set, at), (Some(a), Some(b)) if near(a, b)) {
            self.live.ticker.set(at);
        }
    }

    fn sync_photos(&mut self, widgets: &[(WidgetId, WidgetKind, Place)], seen: bool) {
        let scale = self.scale;
        let side = |place: Place| {
            // By steps, so that one being made larger is not decoded anew all along.
            let longest = place.w.max(place.h) as f32 * scale * 1.35;
            ((longest / 256.0).ceil() as u32 * 256).clamp(256, MOST_PHOTO)
        };
        let secs = unix_ms() / 1000;
        let mut used = HashSet::new();
        let mut waiting = false;
        for (id, kind, place) in widgets {
            let path = match kind {
                WidgetKind::Photo { path } if !path.is_empty() => PathBuf::from(path),
                WidgetKind::Slides { folder, every } if !folder.is_empty() => {
                    let skipped = self.live.skipped.get(id).copied().unwrap_or(0);
                    let Some(files) = self.live.photos.folder(folder) else {
                        waiting = true;
                        continue;
                    };
                    let Some(path) = files.get(slide_at(secs, *every, skipped, files.len())) else {
                        continue;
                    };
                    path.clone()
                }
                _ => continue,
            };
            let wanted = (path, side(*place));
            self.live.photos.want(wanted.clone());
            used.insert(wanted);
        }
        // What one shows until the next is there is kept until then.
        waiting |= used.iter().any(|w| !self.live.photos.known.contains_key(w));
        if !waiting && (seen || !self.live.photos.pictures.is_empty()) {
            self.live.photos.keep(&used);
        }
        if !seen && !self.live.photos.folders.is_empty() {
            self.live.forget_folders();
        }
    }

    /// Something the widgets show may have changed: what woke the window is taken in.
    pub(in crate::sonari) fn live_arrived(&mut self) {
        let mut any = self.live.ticker.rang();
        any |= self.live.photos.take();
        if self.live.weather.take() {
            any = true;
            // The panel lists the cities found.
            if let Some(editing) = &mut self.editing {
                editing.rows_due = true;
            }
        }
        if let Some(playing) = self.live.media.as_ref().and_then(MediaWatcher::take) {
            if playing.thumbnail != self.live.playing.thumbnail {
                self.live.cover += 1;
            }
            self.live.playing = playing;
            any = true;
        }
        if any {
            self.end_timers();
            if self.surface() == Surface::Start {
                self.mark_widgets();
            }
        }
    }

    /// More of a file came: the widget of the downloads tells how much.
    pub(in crate::sonari) fn download_came(&mut self) {
        if self.surface() == Surface::Start && self.board().is_some_and(|b| b.has(Kind::Downloads)) {
            self.mark_widgets();
        }
    }

    /// Rings for the timers whose time is up.
    fn end_timers(&mut self) {
        let now = unix_ms();
        let ended = |kind: &WidgetKind| if let WidgetKind::Timer { ends: Some(ends), .. } = kind { now.checked_sub(*ends) } else { None };
        // One that ended long ago, with Sonari closed, only says so.
        let rung = self.start_pages().pages.iter().flat_map(|p| &p.widgets).any(|w| ended(&w.kind).is_some_and(|ago| ago < 60_000));
        self.each_pages(|pages| {
            for widget in pages.pages.iter_mut().flat_map(|p| &mut p.widgets) {
                if ended(&widget.kind).is_some()
                    && let WidgetKind::Timer { ends, left, .. } = &mut widget.kind
                {
                    (*ends, *left) = (None, Some(0));
                }
            }
        });
        if rung {
            crate::alerts::preview(TIMER_SOUND);
            self.notice = Some((self.strings().widget_timer_over, Instant::now()));
            self.mark_chrome();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_goes_to_the_page_and_back() {
        for s in [1.0f32, 1.25, 1.5, 2.0] {
            for width in [1366.0f32, 1919.0, 2560.0] {
                let area = RectF::new(37.0, 86.0, width, 900.0);
                for place in [Place::new(-398, 128, 796, 80), Place::new(13, 0, 165, 171)] {
                    let rect = RectF::new(place.x as f32, place.y as f32, place.w as f32, place.h as f32);
                    assert_eq!(place_of(super::super::on_page(rect, area, s, 0.0), area, s), place, "{width} at {s}");
                }
            }
        }
    }

    #[test]
    fn a_timer_counts_down_stops_and_is_over() {
        assert_eq!(timer_left(300, None, None, 5), Some(300_000));
        assert_eq!(timer_left(300, Some(10_000), None, 4_000), Some(6_000));
        assert_eq!(timer_left(300, Some(10_000), None, 10_000), None);
        assert_eq!(timer_left(300, None, Some(1_500), 0), Some(1_500));
        assert_eq!(timer_left(300, None, Some(0), 0), None);
        assert_eq!((span(5), span(300), span(3_723)), ("0:05".into(), "5:00".into(), "1:02:03".into()));
    }

    #[test]
    fn each_widget_changes_when_what_it_shows_does() {
        let (minute, day) = (30_000, 40_000_000);
        let next = |kind: WidgetKind| next_change(&kind, 1_000_250, minute, day);
        assert_eq!(next(WidgetKind::Clock { face: ClockFace::Digital, seconds: false }), Some(30_015));
        assert_eq!(next(WidgetKind::Clock { face: ClockFace::Hands, seconds: true }), Some(765));
        assert_eq!(next(WidgetKind::Date), Some(3_600_015));
        assert_eq!(next(WidgetKind::Timer { seconds: 60, ends: Some(1_005_000), left: None }), Some(765));
        assert_eq!(next(WidgetKind::Slides { folder: "f".into(), every: 60 }), Some(19_765));
        for still in [
            WidgetKind::Timer { seconds: 60, ends: None, left: None },
            WidgetKind::Stopwatch { since: None, gathered: 9 },
            WidgetKind::Note { text: String::new() },
            WidgetKind::Slides { folder: String::new(), every: 60 },
        ] {
            assert_eq!(next(still.clone()), None, "{still:?}");
        }
    }

    #[test]
    fn a_folder_is_read_away_from_the_window_and_kept_until_read_again() {
        let folder = std::env::temp_dir().join(format!("mako-slides-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for name in ["b.png", "a.JPG", "notas.txt"] {
            std::fs::write(folder.join(name), b"x").unwrap();
        }
        let path = folder.to_string_lossy().into_owned();
        let mut photos = Photos::new(AppWakeHandle::noop_for_test());
        let read = |photos: &mut Photos| {
            let until = Instant::now() + Duration::from_secs(20);
            while !photos.take() {
                assert!(Instant::now() < until, "never read");
                std::thread::sleep(Duration::from_millis(2));
            }
        };
        assert!(photos.folder(&path).is_none(), "nothing waits for the disk");
        read(&mut photos);
        let names = |files: &[PathBuf]| files.iter().map(|f| f.file_name().unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(names(photos.folder(&path).unwrap()), ["a.JPG", "b.png"]);
        // Read again, it shows what it had until then.
        std::fs::remove_file(folder.join("b.png")).unwrap();
        photos.folders.values_mut().for_each(|l| l.fresh = false);
        assert_eq!(photos.folder(&path).unwrap().len(), 2);
        read(&mut photos);
        assert_eq!(names(photos.folder(&path).unwrap()), ["a.JPG"]);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_slide_show_goes_round() {
        assert_eq!([0, 60, 120, 180].map(|secs| slide_at(secs, 60, 0, 3)), [0, 1, 2, 0]);
        assert_eq!(slide_at(60, 60, 1, 3), 2);
        assert_eq!(slide_at(60, 0, 0, 0), 0);
    }

    #[test]
    fn a_window_made_again_is_woken_for_what_is_waited_for() {
        let mut live = Live::new(AppWakeHandle::noop_for_test());
        let nowhere = std::env::temp_dir().join("sonari-no-such-folder");
        live.ticker.set(Some(Instant::now() + Duration::from_secs(3600)));
        live.photos.want((nowhere.join("a.png"), 64));
        assert!(live.photos.folder(&nowhere.to_string_lossy()).is_none());
        let before = live.ticker.shared.clone();
        live.wakes(AppWakeHandle::noop_for_test());
        assert!(before.0.lock().unwrap().closed, "the thread that wakes the old window ends");
        assert!(!live.ticker.started && live.ticker.shared.0.lock().unwrap().at.is_none());
        assert!(live.photos.ask.is_none() && live.photos.asked.is_empty());
        assert!(live.photos.folders.values().all(|l| !l.fresh), "read again when next shown");
    }

    #[test]
    fn the_ticker_wakes_once_at_its_moment() {
        let shared: Arc<(Mutex<Tick>, Condvar)> = Arc::default();
        shared.0.lock().unwrap().at = Some(Instant::now() + Duration::from_millis(20));
        let (say, said) = channel();
        let theirs = shared.clone();
        let thread = std::thread::spawn(move || tick_on(&theirs, || say.send(()).unwrap()));
        said.recv_timeout(Duration::from_secs(5)).expect("woken");
        assert!(said.recv_timeout(Duration::from_millis(60)).is_err(), "once");
        assert!(shared.0.lock().unwrap().rang);
        shared.0.lock().unwrap().closed = true;
        shared.1.notify_all();
        thread.join().unwrap();
    }
}
