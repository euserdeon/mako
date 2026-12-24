//! The Start Page's widgets: what each shows, where it and everything on it goes, and what is
//! under the pointer. They are drawn in [`draw`], and told what to show in [`live`].

pub(super) mod act;
pub(super) mod draw;
pub(super) mod edit;
pub(super) mod editing;
mod hands;
pub(super) mod live;
pub(super) mod over;
pub(super) mod panel;
pub(super) mod rows;
pub(super) mod sample;
mod sky;
mod weather;
pub(super) mod writing;

use mako_ui::geom::RectF;
use mako_ui::widgets::text_field::TextField;
use shell_core::calendar::date::Date;
use shell_core::sonari::start::layout::{Bounds, fit};
use shell_core::sonari::start::weather::Sky;
use shell_core::sonari::start::{Kind, Material, Place, Todo, WidgetId, WidgetLook};

use super::pages::{Entry, PageHit, Section};
use super::start_backdrop::Piece;

/// Something on a widget that is pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    /// All of it.
    Body,
    /// A page or a file it lists.
    Row(usize),
    /// The box of a line to do, and its cross.
    Tick(usize),
    Drop(usize),
    /// Another line to do.
    Add,
    /// Starts it or stops it.
    Play,
    Reset,
    Previous,
    Next,
}

/// What a clock says.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct ClockView {
    pub hour: u8,
    pub minute: u8,
    pub second: Option<u8>,
    pub text: String,
    /// The day under it, or a city's difference.
    pub detail: String,
    /// A city's name.
    pub name: String,
}

/// What is playing, without its cover (which is kept apart, being a picture).
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct MediaView {
    pub active: bool,
    pub playing: bool,
    pub title: String,
    pub artist: String,
    /// Counts the covers, to know one from another.
    pub cover: u64,
}

/// What the weather is, or why it is not known.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct WeatherView {
    pub city: String,
    pub degrees: String,
    pub sky: Sky,
    /// The sky, in words.
    pub said_sky: String,
    pub range: String,
    /// The next hours: when, how it is and how warm.
    pub hours: Vec<(String, Sky, String)>,
    /// In place of all that.
    pub said: String,
}

/// What a widget shows now.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum View {
    /// The search field or a section: what the page's own data says.
    Plain,
    /// Sonari's own monitor: each measure and what it says.
    Monitor([(String, String); 4]),
    /// Pages or folders as tiles, or as lines; with what is said when there is nothing.
    Tiles { title: String, entries: Vec<Entry>, nothing: String },
    Rows { title: String, entries: Vec<Entry>, nothing: String },
    Shortcut(Option<Entry>),
    Clock { hands: bool, now: ClockView },
    World(Vec<ClockView>),
    Date { weekday: String, day: String, month: String },
    Calendar { title: String, days: [&'static str; 7], grid: Box<[Date; 42]>, month: u8, today: Date },
    Countdown { name: String, number: String, unit: String, date: String },
    Timer { text: String, gone: f32, running: bool, over: bool },
    Stopwatch { text: String, running: bool, fresh: bool },
    /// With where the caret is and the words chosen begin, while it is written.
    Note { text: String, hint: String, at: Option<(usize, usize)> },
    /// With the line that is written.
    Todos { items: Vec<Todo>, hint: String, writing: Option<(usize, TextField)> },
    /// A picture by its number, or what to do for one.
    Photo { picture: Option<u64>, hint: String },
    Computer { cells: [(String, String, f32); 2] },
    Media(MediaView),
    Weather(WeatherView),
}

/// A widget on the page.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Item {
    pub id: WidgetId,
    pub kind: Kind,
    /// From the page's middle and its top, in DIPs.
    pub place: RectF,
    pub look: WidgetLook,
    pub title: bool,
    pub grows: bool,
    /// How far what it lists is scrolled, in DIPs.
    pub scroll: f32,
    pub view: View,
    /// How much of its size it has, while it comes or goes.
    pub pop: f32,
    /// Over the others: carried, or coming or going.
    pub lifted: bool,
}

/// Who says where the widgets are.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Laid {
    /// Sonari: the sections one under the other, each as tall as what it lists.
    #[default]
    BySonari,
    /// The user, in a page that leaves this margin; brought inside a narrower one.
    ByUser { margin: i32 },
    /// Exactly where each says, being moved.
    Exactly,
}

/// What the Start Page shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct StartData {
    pub favorites: Vec<Entry>,
    /// Whose they are, when there are several profiles.
    pub favorites_title: Option<String>,
    pub frequent: Vec<Entry>,
    pub reading: Vec<Entry>,
    pub closed: Vec<Entry>,
    /// Favorites end with a tile to add a shortcut.
    pub shortcut: bool,
    /// The picture behind has a credit to show.
    pub credit: bool,
    pub laid: Laid,
    pub items: Vec<Item>,
    /// How many pages there are and which this is, when there is more than one.
    pub pages: Option<(usize, usize)>,
}

impl StartData {
    pub(super) fn entry(&self, section: Section, index: usize) -> Option<&Entry> {
        self.section(section).get(index)
    }

    pub(super) fn section(&self, section: Section) -> &[Entry] {
        match section {
            Section::Favorites => &self.favorites,
            Section::Frequent => &self.frequent,
            Section::Reading => &self.reading,
            Section::Closed => &self.closed,
        }
    }

    /// Whether widget `n` shows here what widget `m` shows in `other`.
    fn shows_as(&self, n: usize, other: &Self, m: usize) -> bool {
        let (a, b) = (&self.items[n], &other.items[m]);
        let section = section_of(a.kind);
        (a.kind, a.title, a.scroll, &a.view, a.look) == (b.kind, b.title, b.scroll, &b.view, b.look)
            && section.is_none_or(|of| self.section(of) == other.section(of))
            && (a.kind != Kind::Favorites || self.shortcut == other.shortcut)
    }
}

/// The section a widget is, when it is one the page has the pages of.
pub(super) const fn section_of(kind: Kind) -> Option<Section> {
    match kind {
        Kind::Favorites => Some(Section::Favorites),
        Kind::Frequent => Some(Section::Frequent),
        Kind::Reading => Some(Section::Reading),
        Kind::Closed => Some(Section::Closed),
        _ => None,
    }
}

/// A widget where it goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Panel {
    pub id: WidgetId,
    pub rect: RectF,
    /// Its corners' radius.
    pub radius: f32,
    /// What of it shows what it lists, the rest being scrolled out of sight; and how far that
    /// goes, in pixels.
    pub inside: RectF,
    pub over: f32,
}

/// Something to press, and the widget it is on, by its place among them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Spot {
    pub hit: PageHit,
    pub rect: RectF,
    pub panel: usize,
}

/// Where everything of the Start Page goes, scrolled by some pixels.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct StartGeom {
    /// The widgets, in the order of the page's.
    pub panels: Vec<Panel>,
    pub spots: Vec<Spot>,
    /// The buttons at the page's top right: Settings, then Customize.
    pub settings: RectF,
    pub customize: RectF,
    /// Where the picture's credit goes, at the page's foot.
    pub credit: Option<RectF>,
    /// The dots of the pages, at the page's foot.
    pub dots: Vec<RectF>,
    /// The glass over the widgets, while the page is arranged.
    pub over: Vec<Piece>,
    /// The whole content's height, for how far it scrolls.
    pub height: f32,
}

pub(super) const TILE_W: f32 = 92.0;
pub(super) const TILE_H: f32 = 98.0;
pub(super) const ICON: f32 = 60.0;
/// The room round what is on a widget.
pub(super) const PAD: f32 = 18.0;
/// How far a widget's shadow goes.
pub(super) const SHADOW: f32 = 28.0;
const HEADING: f32 = 28.0;
/// As wide as the page's own sections are, at most.
const COLUMN: f32 = 760.0;

/// The rectangle of a widget with the shadow round it.
pub(super) fn with_shadow(panel: RectF, s: f32) -> RectF {
    let by = SHADOW * s;
    RectF::new(panel.x - by, panel.y - by, panel.width + by * 2.0, panel.height + by * 2.0)
}

/// How a widget lists what it does.
#[derive(Clone, Copy, PartialEq)]
enum Listing {
    Tiles(usize),
    /// So many lines of this height, in DIPs.
    Lines(usize, f32),
}

fn listing(item: &Item, data: &StartData) -> Option<Listing> {
    match (&item.view, item.kind) {
        (View::Plain, Kind::Favorites) => Some(Listing::Tiles(data.favorites.len() + usize::from(data.shortcut))),
        (View::Plain, Kind::Frequent) => Some(Listing::Tiles(data.frequent.len())),
        (View::Plain, Kind::Reading) => Some(Listing::Lines(data.reading.len(), 46.0)),
        (View::Plain, Kind::Closed) => Some(Listing::Lines(data.closed.len(), 30.0)),
        (View::Tiles { entries, .. }, _) => Some(Listing::Tiles(entries.len())),
        (View::Rows { entries, .. }, kind) => Some(Listing::Lines(entries.len(), if kind == Kind::Downloads { 46.0 } else { 30.0 })),
        // The line to add one is there where one can be added.
        (View::Todos { items, hint, .. }, _) => Some(Listing::Lines(items.len() + usize::from(!hint.is_empty()), 30.0)),
        _ => None,
    }
}

fn per_row(width: f32, s: f32) -> usize {
    ((width / (TILE_W * s)).floor() as usize).max(1)
}

/// How tall what is listed is, on a widget `width` pixels across inside its padding.
fn listed_height(listing: Listing, width: f32, s: f32) -> f32 {
    match listing {
        // Nothing listed keeps a line for what is said instead.
        Listing::Tiles(0) | Listing::Lines(0, _) => 30.0 * s,
        Listing::Tiles(count) => count.div_ceil(per_row(width, s)) as f32 * TILE_H * s,
        Listing::Lines(count, tall) => count as f32 * ((tall * s).round() + 2.0 * s) - 2.0 * s,
    }
}

/// How far below a widget's top what it lists begins.
fn list_top(title: bool, listing: Listing, s: f32) -> f32 {
    if !title {
        return PAD * s;
    }
    let after = if matches!(listing, Listing::Tiles(_)) { 6.0 } else { 4.0 };
    PAD * s + (HEADING * s).round() + after * s
}

/// Where the heading of a widget at `rect` goes.
pub(super) fn heading(rect: RectF, s: f32) -> RectF {
    RectF::new(rect.x + PAD * s, rect.y + PAD * s, rect.width - PAD * s * 2.0, (HEADING * s).round())
}

/// The page as Sonari lays it out: one widget under the other, in a column.
fn by_sonari(area: RectF, s: f32, data: &StartData, scroll: f32) -> Vec<RectF> {
    let column = (COLUMN * s).min(area.width - 96.0 * s).max(200.0 * s);
    let left = (area.x + (area.width - column) * 0.5).round();
    let pad = PAD * s;
    let mut y = area.y + 56.0 * s - scroll;
    let mut foot = y;
    data.items
        .iter()
        .map(|item| match (&item.view, item.kind) {
            (_, Kind::Search) => {
                let wide = (600.0 * s).min(column);
                let rect = RectF::new((area.x + (area.width - wide) * 0.5).round(), y, wide, (46.0 * s).round());
                foot = rect.bottom();
                y = foot + 48.0 * s;
                rect
            }
            (_, Kind::Monitor) => {
                // As wide as the sections' panels, what is on them on the same line.
                let rect = RectF::new(left - pad, foot + 26.0 * s, column + pad * 2.0, (80.0 * s).round());
                y = rect.bottom() + 40.0 * s;
                rect
            }
            _ => {
                let listing = listing(item, data).unwrap_or(Listing::Tiles(0));
                let tall = list_top(true, listing, s) + listed_height(listing, column, s) + pad;
                let rect = RectF::new(left - pad, y - pad, column + pad * 2.0, tall);
                y = rect.bottom() - pad + 46.0 * s;
                rect
            }
        })
        .collect()
}

/// How tall widget `item` is on a page of the user's, `width` DIPs across, in DIPs; what it lists
/// takes whole pixels at scale `s`.
fn own_height(item: &Item, data: &StartData, width: i32, s: f32) -> i32 {
    let tall = item.place.height.round() as i32;
    match listing(item, data) {
        Some(listing) if item.grows => {
            let inside = (width as f32 - PAD * 2.0) * s;
            ((list_top(item.title, listing, s) + listed_height(listing, inside, s)) / s + PAD).ceil() as i32
        }
        _ => tall,
    }
}

/// `place`, in DIPs from the page's middle and top, on the page.
pub(super) fn on_page(place: RectF, area: RectF, s: f32, scroll: f32) -> RectF {
    let middle = (area.x + area.width * 0.5).round();
    let (x, y) = ((middle + place.x * s).round(), (area.y + place.y * s - scroll).round());
    let (right, bottom) = ((middle + place.right() * s).round(), (area.y + place.bottom() * s - scroll).round());
    RectF::new(x, y, right - x, bottom - y)
}

/// Where the widgets of `data` go on `area`, in pixels.
fn rects(area: RectF, s: f32, data: &StartData, scroll: f32) -> Vec<RectF> {
    match data.laid {
        Laid::BySonari => by_sonari(area, s, data, scroll),
        Laid::Exactly => data.items.iter().map(|i| on_page(i.place, area, s, scroll)).collect(),
        Laid::ByUser { margin } => {
            let bounds = Bounds::of((area.width / s) as i32, margin);
            let places: Vec<Place> = data
                .items
                .iter()
                .map(|item| {
                    let r = item.place;
                    let wide = (r.width.round() as i32).min(bounds.width());
                    Place::new(r.x.round() as i32, r.y.round() as i32, wide, own_height(item, data, wide, s))
                })
                .collect();
            fit(&places, bounds).into_iter().map(|p| on_page(RectF::new(p.x as f32, p.y as f32, p.w as f32, p.h as f32), area, s, scroll)).collect()
        }
    }
}

/// Where everything of a page of `data` goes on `area`, at scale `s`.
pub(super) fn start_geometry(area: RectF, s: f32, data: &StartData, scroll: f32) -> StartGeom {
    let mut geom = StartGeom::default();
    // Settings and Customize stay at the page's top right, as Chrome's New Tab has them.
    let button_h = (30.0 * s).round();
    geom.customize = RectF::new((area.right() - 24.0 * s - 132.0 * s).round(), (area.y + 16.0 * s).round(), (132.0 * s).round(), button_h);
    geom.settings = RectF::new(geom.customize.x - 8.0 * s - button_h, geom.customize.y, button_h, button_h);
    if data.credit {
        geom.credit = Some(RectF::new(area.x + 24.0 * s, area.bottom() - 34.0 * s, area.width - 48.0 * s, 22.0 * s));
    }
    if let Some((_, count)) = data.pages {
        let step = 18.0 * s;
        let left = area.x + (area.width - step * count as f32) * 0.5;
        geom.dots = (0..count).map(|n| RectF::new((left + step * n as f32).round(), (area.bottom() - 34.0 * s).round(), step, 22.0 * s)).collect();
    }
    let mut foot = area.y - scroll;
    for (n, (item, rect)) in data.items.iter().zip(rects(area, s, data, scroll)).enumerate() {
        foot = foot.max(rect.bottom());
        let radius = match item.kind {
            Kind::Search if item.look.corner.is_none() => rect.height * 0.5,
            _ => (item.look.corner() * s).min(rect.height * 0.5).min(rect.width * 0.5),
        };
        geom.panels.push(Panel { id: item.id, rect, radius: radius.round(), inside: rect, over: 0.0 });
        lay(&mut geom, n, item, data, s);
    }
    let below = if data.laid == Laid::BySonari { 48.0 * s } else { 40.0 * s };
    geom.height = foot + scroll - area.y + below;
    geom
}

/// Puts on widget `n` what it lists and what is pressed on it.
fn lay(geom: &mut StartGeom, n: usize, item: &Item, data: &StartData, s: f32) {
    let rect = geom.panels[n].rect;
    let mut spots: Vec<(PageHit, RectF)> = Vec::new();
    let id = item.id;
    let own = |part: Part| PageHit::Widget(id, part);
    if let Some(listing) = listing(item, data) {
        let top = list_top(item.title, listing, s);
        let width = rect.width - PAD * s * 2.0;
        let room = rect.height - top;
        let tall = listed_height(listing, width, s) + PAD * s;
        let over = if tall > room + 1.0 { tall - room } else { 0.0 };
        geom.panels[n].inside = RectF::new(rect.x, rect.y + top - 4.0 * s, rect.width, (room + 4.0 * s).max(0.0));
        geom.panels[n].over = over;
        let (left, mut y) = (rect.x + PAD * s, rect.y + top - (item.scroll * s).round().clamp(0.0, over));
        match listing {
            Listing::Tiles(count) => {
                let across = per_row(width, s);
                for at in 0..count {
                    let tile = RectF::new(left + (at % across) as f32 * TILE_W * s, y + (at / across) as f32 * TILE_H * s, TILE_W * s, TILE_H * s);
                    let hit = match section_of(item.kind) {
                        Some(Section::Favorites) if at == data.favorites.len() => PageHit::StartAddShortcut,
                        Some(section) => PageHit::Start(section, at),
                        None => own(Part::Row(at)),
                    };
                    spots.push((hit, tile));
                }
            }
            Listing::Lines(count, line) => {
                let line = (line * s).round();
                for at in 0..count {
                    let row = RectF::new(left, y, width, line);
                    y += line + 2.0 * s;
                    match (&item.view, section_of(item.kind)) {
                        (View::Todos { items, .. }, _) if at == items.len() => spots.push((own(Part::Add), row)),
                        (View::Todos { .. }, _) => {
                            spots.push((own(Part::Row(at)), row));
                            spots.push((own(Part::Tick(at)), RectF::new(row.x, row.y, line, line)));
                            spots.push((own(Part::Drop(at)), RectF::new(row.right() - line, row.y, line, line)));
                        }
                        (_, Some(section)) => spots.push((PageHit::Start(section, at), row)),
                        (_, None) => spots.push((own(Part::Row(at)), row)),
                    }
                }
            }
        }
    }
    match &item.view {
        View::Plain if item.kind == Kind::Search => spots.push((PageHit::StartSearch, rect)),
        View::Shortcut(_) | View::Note { .. } | View::Photo { .. } => spots.push((own(Part::Body), rect)),
        // Until they are told of where.
        View::World(cities) if cities.is_empty() => spots.push((own(Part::Body), rect)),
        View::Weather(weather) if weather.city.is_empty() => spots.push((own(Part::Body), rect)),
        View::Calendar { .. } => {
            let (previous, next) = calendar_steps(rect, s);
            spots.push((own(Part::Previous), previous));
            spots.push((own(Part::Next), next));
        }
        View::Timer { .. } | View::Stopwatch { .. } => {
            let (play, reset) = timer_buttons(rect, s);
            spots.push((own(Part::Play), play));
            spots.push((own(Part::Reset), reset));
        }
        View::Media(media) if media.active => {
            let [previous, play, next] = media_buttons(rect, s);
            spots.push((own(Part::Previous), previous));
            spots.push((own(Part::Play), play));
            spots.push((own(Part::Next), next));
        }
        _ => {}
    }
    geom.spots.extend(spots.into_iter().map(|(hit, rect)| Spot { hit, rect, panel: n }));
}

/// The two arrows of a calendar at `rect`: the month before and the next.
pub(super) fn calendar_steps(rect: RectF, s: f32) -> (RectF, RectF) {
    let side = 24.0 * s;
    let (right, y) = (rect.right() - 12.0 * s, rect.y + 11.0 * s);
    (RectF::new(right - side * 2.0, y, side, side), RectF::new(right - side, y, side, side))
}

/// The buttons of a timer or a stopwatch at `rect`: start or stop, and from the beginning.
pub(super) fn timer_buttons(rect: RectF, s: f32) -> (RectF, RectF) {
    let side = (34.0 * s).round();
    let y = rect.bottom() - side - 12.0 * s;
    if rect.width > rect.height * 1.4 {
        // Beside the time.
        let x = rect.right() - 16.0 * s - side;
        let mid = rect.center_y();
        return (RectF::new(x, (mid - side - 4.0 * s).round(), side, side), RectF::new(x, (mid + 4.0 * s).round(), side, side));
    }
    (RectF::new(rect.right() - 14.0 * s - side, y, side, side), RectF::new(rect.x + 14.0 * s, y, side, side))
}

/// The buttons under what is playing, on a widget at `rect`: the one before, play or pause, next.
pub(super) fn media_buttons(rect: RectF, s: f32) -> [RectF; 3] {
    let side = (32.0 * s).round();
    let text = media_text(rect, s);
    if media_centred(rect, s) {
        let (step, y) = (side + 14.0 * s, (rect.bottom() - side - 14.0 * s).round());
        return std::array::from_fn(|n| RectF::new((rect.center_x() - side * 0.5 + step * (n as f32 - 1.0)).round(), y, side, side));
    }
    // By the foot, or under the words where there is much room below them.
    let y = (rect.bottom() - side - 12.0 * s).min(text.bottom() + 40.0 * s).round();
    let step = (side + 6.0 * s).min((text.width - side) * 0.5);
    let left = text.x - 7.0 * s;
    std::array::from_fn(|n| RectF::new((left + step * n as f32).round(), y, side, side))
}

/// Where the words of what is playing go: beside its cover on a wide widget, under it on a tall one.
pub(super) fn media_text(rect: RectF, s: f32) -> RectF {
    let cover = media_cover(rect, s);
    if cover.width > 0.0 && rect.width > rect.height * 1.3 {
        let large = rect.height > 230.0 * s;
        let x = cover.right() + if large { 24.0 } else { 14.0 } * s;
        let (tall, y) = if large { (52.0 * s, rect.center_y() - 72.0 * s) } else { (40.0 * s, rect.y + 16.0 * s) };
        RectF::new(x, y, rect.right() - x - 14.0 * s, tall)
    } else {
        let y = if cover.width > 0.0 { cover.bottom() + 8.0 * s } else { rect.y + 16.0 * s };
        RectF::new(rect.x + 16.0 * s, y, rect.width - 32.0 * s, 40.0 * s)
    }
}

/// Whether what is playing is told in the middle, under its cover: on a large widget as tall as wide.
pub(super) fn media_centred(rect: RectF, s: f32) -> bool {
    rect.width <= rect.height * 1.3 && rect.height > 230.0 * s
}

/// Where the cover of what is playing goes; nowhere on a widget too small for it.
pub(super) fn media_cover(rect: RectF, s: f32) -> RectF {
    let pad = 14.0 * s;
    if rect.width > rect.height * 1.3 {
        let side = rect.height - pad * 2.0;
        return RectF::new(rect.x + pad, rect.y + pad, side, side);
    }
    let side = (rect.height - 118.0 * s).min(rect.width - pad * 2.0);
    if side < 40.0 * s {
        return RectF::new(rect.x, rect.y, 0.0, 0.0);
    }
    let x = if media_centred(rect, s) { rect.center_x() - side * 0.5 } else { rect.x + pad };
    RectF::new(x.round(), rect.y + pad, side.round(), side.round())
}

/// `rect` made so much smaller or larger, about its middle.
pub(super) fn scaled(rect: RectF, by: f32) -> RectF {
    if by == 1.0 {
        return rect;
    }
    let (w, h) = (rect.width * by, rect.height * by);
    RectF::new(rect.center_x() - w * 0.5, rect.center_y() - h * 0.5, w, h)
}

/// `parts` with those that are mostly over each other made one: what is in many of them is drawn
/// once. Two are joined where that is no more to draw than each by itself.
pub(super) fn joined(mut parts: Vec<RectF>) -> Vec<RectF> {
    let area = |r: RectF| r.width * r.height;
    let mut n = 0;
    while n < parts.len() {
        let part = parts[n];
        let other = (n + 1..parts.len()).find(|&m| area(super::start_backdrop::both(part, parts[m])) <= area(part) + area(parts[m]));
        match other {
            // It is larger now: those before it may be joined with it too.
            Some(m) => {
                parts[n] = super::start_backdrop::both(part, parts.swap_remove(m));
                n = 0;
            }
            None => n += 1,
        }
    }
    parts
}

/// What the two have in common.
pub(super) fn meet(a: RectF, b: RectF) -> Option<RectF> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let (right, bottom) = (a.right().min(b.right()), a.bottom().min(b.bottom()));
    (x < right && y < bottom).then(|| RectF::new(x, y, right - x, bottom - y))
}

impl StartGeom {
    /// The same page put `by` pixels away, for its parts that follow its middle and its top.
    /// `None` when `other` is not that: laid out for another width, or something else on it.
    pub(super) fn moved_to(&self, other: &Self) -> Option<(f32, f32)> {
        let (Some(first), Some(there)) = (self.panels.first(), other.panels.first()) else {
            return (self.panels.is_empty() && other.panels.is_empty()).then_some((0.0, 0.0));
        };
        let by = (there.rect.x - first.rect.x, there.rect.y - first.rect.y);
        let same = |a: RectF, b: RectF| {
            (a.x + by.0 - b.x).abs() < 0.5 && (a.y + by.1 - b.y).abs() < 0.5 && (a.width - b.width).abs() < 0.5 && (a.height - b.height).abs() < 0.5
        };
        (self.panels.len() == other.panels.len()
            && self.panels.iter().zip(&other.panels).all(|(a, b)| a.id == b.id && same(a.rect, b.rect))
            && self.spots.len() == other.spots.len()
            && self.spots.iter().zip(&other.spots).all(|(a, b)| a.hit == b.hit && same(a.rect, b.rect)))
        .then_some(by)
    }

    /// The page's pieces of glass.
    pub(super) fn pieces(&self, data: &StartData) -> Vec<Piece> {
        let of = |lifted: bool| {
            let on = self.panels.iter().zip(&data.items);
            on.filter(move |(_, item)| item.lifted == lifted && item.look.material() != Material::Bare && item.pop > 0.02).map(move |(panel, item)| Piece {
                rect: scaled(panel.rect, item.pop),
                radius: panel.radius * item.pop,
                // Its accent is of what is on it, not of the glass.
                look: WidgetLook { accent: None, corner: None, ..item.look },
                over: lifted,
            })
        };
        of(false).chain(of(true)).chain(self.over.iter().copied()).collect()
    }

    /// What is pressed at a point.
    pub(super) fn hit(&self, x: f32, y: f32) -> Option<PageHit> {
        if self.customize.contains(x, y) {
            return Some(PageHit::StartCustomize);
        }
        if self.settings.contains(x, y) {
            return Some(PageHit::StartSettings);
        }
        if let Some(n) = self.dots.iter().position(|d| d.contains(x, y)) {
            return Some(PageHit::StartPage(n));
        }
        // What is over another was put there after it.
        self.spots.iter().rev().find(|spot| spot.rect.contains(x, y) && self.panels[spot.panel].inside.contains(x, y)).map(|spot| spot.hit)
    }

    /// The widget at a point, by its place among them.
    pub(super) fn panel_at(&self, x: f32, y: f32) -> Option<usize> {
        self.panels.iter().rposition(|p| p.rect.contains(x, y))
    }

    /// Where `hit` is, what is scrolled out of sight aside.
    pub(super) fn rect_of(&self, hit: PageHit) -> Option<RectF> {
        let spot = self.spots.iter().find(|spot| spot.hit == hit)?;
        meet(spot.rect, self.panels[spot.panel].inside)
    }

    /// Where `hit` is lit when the pointer is over it, of the parts that move with the middle.
    pub(super) fn lit(&self, hit: PageHit) -> Option<RectF> {
        match hit {
            // A line's cross is only there while the pointer is on the line.
            PageHit::Widget(id, Part::Tick(n) | Part::Drop(n)) => self.rect_of(PageHit::Widget(id, Part::Row(n))),
            _ => self.rect_of(hit),
        }
    }

    /// Where the parts that stay by the page's edges are (the two buttons with their shadow, the
    /// credit, `wide` pixels of it, and the dots).
    pub(super) fn edges(&self, wide: f32, s: f32) -> impl Iterator<Item = RectF> + use<> {
        let by = 12.0 * s;
        let buttons = RectF::new(self.settings.x - by, self.settings.y - by, self.customize.right() - self.settings.x + by * 2.0, self.settings.height + by * 2.0);
        let credit = self.credit.map(|r| RectF::new(r.x - 12.0 * s, r.y - 2.0, wide + 24.0 * s, r.height + 4.0));
        let dots = self.dots.first().zip(self.dots.last()).map(|(a, b)| RectF::new(a.x - by, a.y - by, b.right() - a.x + by * 2.0, a.height + by * 2.0));
        std::iter::once(buttons).chain(credit).chain(dots)
    }

    /// Where a page of `was`, laid out as `self`, does not show what one of `now` does, laid out
    /// as `then`; the glass behind aside.
    pub(super) fn differs(&self, was: &StartData, then: &Self, now: &StartData, s: f32) -> Vec<RectF> {
        let mut parts = Vec::new();
        for (n, panel) in self.panels.iter().enumerate() {
            let there = then.panels.iter().position(|p| p.id == panel.id);
            // Those over the page are not on it.
            let (lifted, lifts) = (was.items[n].lifted, there.is_none_or(|m| now.items[m].lifted));
            let same = there.is_some_and(|m| then.panels[m] == *panel && was.shows_as(n, now, m)) && lifted == lifts;
            if !same {
                parts.extend((!lifted).then(|| with_shadow(panel.rect, s)));
                parts.extend(there.filter(|_| !lifts).map(|m| with_shadow(then.panels[m].rect, s)));
            }
        }
        let new = then.panels.iter().zip(&now.items).filter(|(p, item)| !item.lifted && !self.panels.iter().any(|q| q.id == p.id));
        parts.extend(new.map(|(p, _)| with_shadow(p.rect, s)));
        parts
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in crate::sonari) fn item(id: WidgetId, kind: Kind, view: View) -> Item {
        let (w, h) = kind.size(kind.first_size());
        Item { id, kind, place: RectF::new(0.0, 0.0, w as f32, h as f32), look: WidgetLook::default(), title: true, grows: false, scroll: 0.0, view, pop: 1.0, lifted: false }
    }

    /// The page as Sonari lays it out, with so many pages in its sections.
    pub(in crate::sonari) fn page(favorites: usize, frequent: usize, reading: usize, closed: usize) -> StartData {
        let list = |name: &str, count: usize| (0..count).map(|n| Entry::new(name, &format!("https://{name}{n}.com"))).collect::<Vec<_>>();
        let mut data = StartData {
            favorites: list("s", favorites),
            frequent: list("f", frequent),
            reading: list("r", reading),
            closed: list("c", closed),
            shortcut: true,
            ..StartData::default()
        };
        let kinds = [
            (Kind::Search, true),
            (Kind::Monitor, true),
            (Kind::Favorites, true),
            (Kind::Frequent, frequent > 0),
            (Kind::Reading, reading > 0),
            (Kind::Closed, closed > 0),
        ];
        data.items = kinds.iter().filter(|k| k.1).enumerate().map(|(n, k)| item(n as u64 + 1, k.0, View::Plain)).collect();
        data
    }

    fn panel(geom: &StartGeom, data: &StartData, kind: Kind) -> RectF {
        geom.panels[data.items.iter().position(|i| i.kind == kind).expect("there")].rect
    }

    #[test]
    fn the_page_nobody_moved_is_where_it_always_was() {
        // Measured on Sonari's page as it was before it had widgets, 1920 by 994 pixels.
        let data = page(2, 12, 0, 0);
        let geom = start_geometry(RectF::new(0.0, 86.0, 1920.0, 994.0), 1.0, &data, 0.0);
        assert_eq!(panel(&geom, &data, Kind::Search), RectF::new(660.0, 142.0, 600.0, 46.0));
        assert_eq!(panel(&geom, &data, Kind::Monitor), RectF::new(562.0, 214.0, 796.0, 80.0));
        assert_eq!(panel(&geom, &data, Kind::Favorites), RectF::new(562.0, 316.0, 796.0, 168.0));
        assert_eq!(panel(&geom, &data, Kind::Frequent), RectF::new(562.0, 494.0, 796.0, 266.0));
        let tile = geom.rect_of(PageHit::Start(Section::Frequent, 8)).expect("in the second row");
        assert_eq!(tile, RectF::new(580.0, 644.0, 92.0, 98.0));
    }

    #[test]
    fn parts_over_each_other_are_drawn_once_and_those_apart_by_themselves() {
        let r = RectF::new;
        // A widget where it was and where it is, a pixel on; what is chosen of it; one far away.
        let parts = vec![r(10.0, 10.0, 200.0, 100.0), r(11.0, 12.0, 200.0, 100.0), r(20.0, 20.0, 50.0, 50.0), r(900.0, 10.0, 60.0, 60.0)];
        let mut got = joined(parts.clone());
        got.sort_by(|a, b| a.x.total_cmp(&b.x));
        assert_eq!(got, [r(10.0, 10.0, 201.0, 102.0), r(900.0, 10.0, 60.0, 60.0)]);
        // Corner to corner: one round both would be mostly of neither.
        let corners = vec![r(0.0, 0.0, 100.0, 100.0), r(90.0, 90.0, 100.0, 100.0)];
        assert_eq!(joined(corners.clone()), corners);
        for part in parts {
            assert!(got.iter().any(|g| meet(*g, part) == Some(part)));
        }
        assert!(joined(Vec::new()).is_empty());
    }

    #[test]
    fn tiles_wrap_in_rows_and_scroll_with_the_page() {
        let area = RectF::new(0.0, 52.0, 1000.0, 700.0);
        let data = page(12, 0, 2, 0);
        let geom = start_geometry(area, 1.0, &data, 0.0);
        let tiles: Vec<RectF> = (0..12).filter_map(|n| geom.rect_of(PageHit::Start(Section::Favorites, n))).collect();
        assert_eq!(tiles.len(), 12);
        assert!(tiles[8].y > tiles[0].y, "a second row");
        assert!(tiles.iter().all(|t| t.x >= 0.0 && t.right() <= 1000.0));
        let scrolled = start_geometry(area, 1.0, &data, 100.0);
        assert_eq!(scrolled.panels[0].rect.y, geom.panels[0].rect.y - 100.0);
        assert_eq!(scrolled.height, geom.height);
        assert_eq!(geom.moved_to(&scrolled), Some((0.0, -100.0)));
    }

    /// `data` as a page of the user's, each widget where it is on `area`.
    pub(in crate::sonari) fn taken_over(data: &StartData, area: RectF, s: f32) -> StartData {
        let geom = start_geometry(area, s, data, 0.0);
        let mut own = data.clone();
        own.laid = Laid::ByUser { margin: 24 };
        for (item, panel) in own.items.iter_mut().zip(&geom.panels) {
            let place = live::place_of(panel.rect, area, s);
            item.place = RectF::new(place.x as f32, place.y as f32, place.w as f32, place.h as f32);
            item.grows = item.kind.grows();
        }
        own
    }

    #[test]
    fn taken_over_by_the_user_everything_stays_where_it_is() {
        let data = page(10, 12, 3, 5);
        for s in [1.0f32, 1.25, 1.5, 2.0] {
            let area = RectF::new(0.0, 0.0, 1400.0 * s, 900.0 * s);
            let own = taken_over(&data, area, s);
            let (before, after) = (start_geometry(area, s, &data, 0.0), start_geometry(area, s, &own, 0.0));
            for (a, b) in before.panels.iter().zip(&after.panels) {
                let far = [a.rect.x - b.rect.x, a.rect.y - b.rect.y, a.rect.right() - b.rect.right(), a.rect.bottom() - b.rect.bottom()];
                assert!(far.iter().all(|d| d.abs() <= 1.0 * s), "{:?} to {:?} at {s}", a.rect, b.rect);
            }
        }
    }

    #[test]
    fn a_section_that_grows_pushes_down_what_is_below() {
        let area = RectF::new(0.0, 0.0, 1400.0, 900.0);
        let mut own = taken_over(&page(3, 4, 0, 0), area, 1.0);
        let before = start_geometry(area, 1.0, &own, 0.0);
        own.favorites = page(20, 0, 0, 0).favorites;
        let after = start_geometry(area, 1.0, &own, 0.0);
        assert!(panel(&after, &own, Kind::Frequent).y >= panel(&after, &own, Kind::Favorites).bottom());
        assert!(panel(&after, &own, Kind::Frequent).y > panel(&before, &own, Kind::Frequent).y);
        assert_eq!(panel(&after, &own, Kind::Search), panel(&before, &own, Kind::Search));
    }

    #[test]
    fn what_does_not_fit_scrolls_inside_the_widget() {
        let mut data = page(30, 0, 0, 0);
        data.laid = Laid::Exactly;
        data.items[2].place = RectF::new(-172.0, 300.0, 344.0, 168.0);
        let area = RectF::new(0.0, 0.0, 1400.0, 900.0);
        let geom = start_geometry(area, 1.0, &data, 0.0);
        let panel = geom.panels[2];
        assert!(panel.over > 0.0);
        assert_eq!(geom.rect_of(PageHit::Start(Section::Favorites, 29)), None, "out of sight");
        assert_eq!(geom.hit(panel.rect.x + 40.0, panel.rect.bottom() + 60.0), None, "and not pressed");
        data.items[2].scroll = 9999.0;
        let end = start_geometry(area, 1.0, &data, 0.0);
        let last = end.rect_of(PageHit::StartAddShortcut).expect("scrolled to the end");
        assert!(last.bottom() <= panel.rect.bottom());
    }

    #[test]
    fn only_the_widget_that_changed_is_drawn_again() {
        let area = RectF::new(0.0, 0.0, 1400.0, 900.0);
        let was = page(3, 4, 0, 2);
        let geom = start_geometry(area, 1.0, &was, 0.0);
        assert!(geom.differs(&was, &geom, &was, 1.0).is_empty());
        let mut now = was.clone();
        now.frequent[1].title = "Another".into();
        let then = start_geometry(area, 1.0, &now, 0.0);
        let parts = geom.differs(&was, &then, &now, 1.0);
        assert!(!parts.is_empty() && parts.iter().all(|p| *p == with_shadow(panel(&geom, &was, Kind::Frequent), 1.0)));
        // One more, and one less.
        let more = page(3, 4, 1, 2);
        let then = start_geometry(area, 1.0, &more, 0.0);
        assert!(geom.differs(&was, &then, &more, 1.0).len() >= 2);
    }

    #[test]
    fn everything_pressed_is_on_its_widget() {
        let mut data = page(5, 5, 0, 0);
        let media = MediaView { active: true, ..MediaView::default() };
        let timer = View::Timer { text: "5:00".into(), gone: 0.0, running: false, over: false };
        let today = Date::new(2026, 12, 22);
        let calendar = View::Calendar { title: "M".into(), days: ["D"; 7], grid: Box::new([today; 42]), month: 12, today };
        let todos = View::Todos { items: vec![Todo::default(); 3], hint: "+".into(), writing: None };
        data.laid = Laid::Exactly;
        for (n, (kind, view)) in [(Kind::Media, View::Media(media)), (Kind::Timer, timer), (Kind::Calendar, calendar), (Kind::Todos, todos)].into_iter().enumerate() {
            for (m, size) in shell_core::sonari::start::Size::ALL.into_iter().enumerate() {
                let (w, h) = kind.size(size);
                let mut item = item(100 + n as u64 * 10 + m as u64, kind, view.clone());
                item.place = RectF::new(-600.0, 0.0, w as f32, h as f32);
                data.items.push(item);
            }
        }
        for s in [1.0, 1.5] {
            let geom = start_geometry(RectF::new(0.0, 0.0, 1400.0 * s, 900.0 * s), s, &data, 0.0);
            for spot in geom.spots.iter().filter(|spot| matches!(spot.hit, PageHit::Widget(..))) {
                let rect = geom.panels[spot.panel].rect;
                assert!(spot.rect.x >= rect.x && spot.rect.right() <= rect.right() + 0.5, "{spot:?} on {rect:?}");
            }
        }
    }
}
