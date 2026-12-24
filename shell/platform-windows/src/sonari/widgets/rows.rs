//! What the panel has on it for what is chosen and for the page, and what each control of it does
//! to them. Pure: the words are measured by whom asks for them.

use shell_core::calendar::cities::{City, find_city, search_cities};
use shell_core::calendar::date::Date;
use shell_core::calendar::text::{format_date, parse_date};
use shell_core::i18n::format::format_percent;
use shell_core::i18n::{Language, fill};
use shell_core::sonari::settings::StartBackground;
use shell_core::sonari::start::layout::Align;
use shell_core::sonari::start::templates::Template;
use shell_core::sonari::start::weather::Found;
use shell_core::sonari::start::{
    CORNER, ClockFace, DEEPEST, Grid, Group, Kind, MOST_MARGIN, MOST_PAGES, Material, PageBackground, ROUNDEST, Size, StartBoard, Widget, WidgetKind, WidgetLook,
};
use shell_core::SonariStrings;

use super::edit::Edit;
use super::live::FASTEST_SLIDES;
use super::panel::{Card, Command, Field, Push, Row, Sign, Tab, Whose, read_color, written_color};
use super::weather::Search;
use crate::sonari::start_work::Background;

/// How far apart a slider's steps are.
const DEPTH_STEP: u16 = 5;
const BLUR_STEP: u8 = 2;
const MARGIN_STEP: u16 = 4;
/// How long a slide show may leave a picture, in seconds.
pub(super) const EVERY: [u32; 7] = [10, 30, 60, 300, 900, 1800, 3600];
/// The longest timer, in minutes.
const LONGEST: u32 = 24 * 60;
/// The most cities offered for what is typed, and shown by a world clock.
const OFFERED: usize = 5;
const MOST_CITIES: usize = 8;

/// All the rows are made from.
pub(super) struct Told<'a> {
    pub t: &'a SonariStrings,
    pub lang: Language,
    pub today: Date,
    pub edit: &'a Edit,
    /// What is behind the page now, whoever says it.
    pub background: Background,
    /// The name of the folder of Favorites the widget chosen shows.
    pub folder: String,
    pub weather: &'a Search,
    /// What is being typed in the panel.
    pub typing: Option<(Field, &'a str)>,
    pub search: &'a str,
    pub group: Option<Group>,
    pub card_size: Option<Size>,
    /// Whose the window's buttons are and where downloads go, as they are called.
    pub own: [String; 2],
}

/// What a control was set to.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Value<'a> {
    /// One of its choices, or a slider's step.
    At(usize),
    On(bool),
    Color(Option<u32>),
    Said(&'a str),
}

pub(in crate::sonari) fn kind_name(t: &SonariStrings, kind: Kind) -> &'static str {
    match kind {
        Kind::Search => t.widget_name_search,
        Kind::Favorites => t.start_favorites,
        Kind::Folder => t.widget_name_folder,
        Kind::Shortcut => t.widget_name_shortcut,
        Kind::Frequent => t.start_frequent,
        Kind::Closed => t.start_recently_closed,
        Kind::Reading => t.start_reading_list,
        Kind::Tabs => t.widget_tabs,
        Kind::Downloads => t.downloads_title,
        Kind::Monitor => t.monitor_title,
        Kind::Clock => t.widget_name_clock,
        Kind::World => t.widget_name_world,
        Kind::Date => t.widget_name_date,
        Kind::Calendar => t.widget_name_calendar,
        Kind::Countdown => t.widget_name_countdown,
        Kind::Timer => t.widget_name_timer,
        Kind::Stopwatch => t.widget_stopwatch,
        Kind::Note => t.widget_name_note,
        Kind::Todos => t.widget_todos,
        Kind::Photo => t.widget_name_photo,
        Kind::Slides => t.widget_name_slides,
        Kind::Computer => t.widget_name_computer,
        Kind::Media => t.widget_name_media,
        Kind::Weather => t.widget_name_weather,
    }
}

fn group_name(t: &SonariStrings, group: Option<Group>) -> &'static str {
    match group {
        None => t.widget_group_all,
        Some(Group::Browsing) => t.widget_group_browsing,
        Some(Group::Time) => t.widget_group_time,
        Some(Group::Writing) => t.widget_group_writing,
        Some(Group::Pictures) => t.widget_group_pictures,
        Some(Group::Computer) => t.widget_group_computer,
    }
}

/// The gallery's groups as they are offered: all, then each.
pub(super) fn groups() -> [Option<Group>; 6] {
    let [a, b, c, d, e] = Group::ALL;
    [None, Some(a), Some(b), Some(c), Some(d), Some(e)]
}

pub(super) fn template_name(t: &SonariStrings, template: Template) -> &'static str {
    match template {
        Template::Classic => t.page_template_classic,
        Template::Minimal => t.page_template_minimal,
        Template::Focus => t.page_template_focus,
        Template::Dashboard => t.page_template_dashboard,
        Template::Reader => t.page_template_reader,
    }
}

pub(super) fn page_name(t: &SonariStrings, page: &StartBoard, n: usize) -> String {
    if page.name.is_empty() { fill(t.page_number, &[&(n + 1)]) } else { page.name.clone() }
}

/// What is behind the page as it is offered: as Settings has it, then each; the last is colours.
pub(super) fn backgrounds(t: &SonariStrings) -> [&'static str; 6] {
    [t.page_bg_settings, t.page_bg_wallpaper, t.page_bg_space, t.page_bg_picture, t.page_bg_plain, t.page_bg_colors]
}

/// Which of [`backgrounds`] the page has.
pub(super) fn background_at(page: &StartBoard) -> usize {
    match page.background {
        None => 0,
        Some(PageBackground::Wallpaper) => 1,
        Some(PageBackground::Space) => 2,
        Some(PageBackground::Picture { .. }) => 3,
        Some(PageBackground::Plain) => 4,
        Some(PageBackground::Colors { .. }) => 5,
    }
}

pub(super) fn every_name(t: &SonariStrings, secs: u32) -> String {
    match secs {
        3600 => t.option_every_hour.to_string(),
        60 => t.option_every_minute.to_string(),
        s if s >= 60 => fill(t.option_every_minutes, &[&(s / 60)]),
        s => fill(t.option_every_seconds, &[&s]),
    }
}

/// Whether what is written in `text` is in `name`, whatever the case and the accents.
fn names(name: &str, text: &str) -> bool {
    let plain = |s: &str| shell_core::menu_bar::fold_latin_lower(s);
    text.split_whitespace().all(|word| plain(name).contains(&plain(word)))
}

/// The gallery's widgets for what is looked for.
pub(super) fn cards(told: &Told<'_>) -> Vec<Card> {
    let page = told.edit.page();
    Kind::ALL
        .into_iter()
        .filter(|kind| told.group.is_none_or(|g| kind.group() == g))
        .filter(|&kind| names(kind_name(told.t, kind), told.search) || names(group_name(told.t, Some(kind.group())), told.search) && !told.search.trim().is_empty())
        .map(|kind| Card { kind, size: told.card_size.unwrap_or(kind.first_size()), there: !page.takes(kind) })
        .collect()
}

/// What all of `these` have in common.
fn common<T: PartialEq>(mut these: impl Iterator<Item = T>) -> Option<T> {
    let first = these.next()?;
    these.all(|other| other == first).then_some(first)
}

fn strings<const N: usize>(names: [&str; N]) -> Vec<String> {
    names.map(str::to_string).to_vec()
}

fn push(label: &str, command: Command, enabled: bool) -> Push {
    Push { label: label.to_string(), command, enabled, strong: false }
}

impl Told<'_> {
    /// The panel's rows. `wrap` puts words in lines.
    pub(super) fn rows(&self, tab: Tab, wrap: &mut dyn FnMut(&str) -> Vec<String>) -> Vec<Row> {
        match tab {
            Tab::Widgets => self.gallery(wrap),
            Tab::Selected => self.selected(wrap),
            Tab::Page => self.page(wrap),
        }
    }

    fn gallery(&self, wrap: &mut dyn FnMut(&str) -> Vec<String>) -> Vec<Row> {
        let t = self.t;
        let mut rows = vec![Row::Search];
        for part in groups().chunks(3) {
            let chip = |&group: &Option<Group>| Push {
                label: group_name(t, group).to_string(),
                command: Command::Pick(Field::Group, groups().iter().position(|g| *g == group).unwrap_or(0)),
                enabled: true,
                strong: group == self.group,
            };
            rows.push(Row::Buttons(part.iter().map(chip).collect()));
        }
        rows.push(Row::Segments {
            field: Field::CardSize,
            name: String::new(),
            names: strings([t.widget_size_ideal, t.widget_size_s, t.widget_size_m, t.widget_size_l, t.widget_size_xl]),
            at: Some(self.card_size.and_then(|s| Size::ALL.iter().position(|&o| o == s)).map_or(0, |n| n + 1)),
        });
        let cards = cards(self);
        rows.push(Row::Words(wrap(if cards.is_empty() { t.arrange_none_found } else { t.arrange_hint })));
        rows.extend(cards.chunks(2).map(|two| Row::Cards(two.to_vec())));
        rows
    }

    fn chosen(&self) -> Vec<&Widget> {
        let page = self.edit.page();
        self.edit.selected.iter().filter_map(|&id| page.widget(id)).collect()
    }

    fn selected(&self, wrap: &mut dyn FnMut(&str) -> Vec<String>) -> Vec<Row> {
        let t = self.t;
        let chosen = self.chosen();
        let mut rows = Vec::new();
        match chosen.as_slice() {
            [] => {
                let page = self.edit.page();
                let said = if page.widgets.is_empty() { t.arrange_empty } else { t.arrange_nothing };
                rows.push(Row::Words(wrap(said)));
                rows.push(Row::Buttons(vec![push(t.arrange_select_all, Command::SelectAll, !page.widgets.is_empty()), push(t.arrange_add, Command::Show(Tab::Widgets), true)]));
                return rows;
            }
            [one] => {
                rows.push(Row::Heading(kind_name(t, one.kind.kind()).to_string()));
                rows.push(self.size_row(&chosen));
                self.options(&one.kind, wrap, &mut rows);
            }
            many => {
                rows.push(Row::Heading(fill(t.arrange_many, &[&many.len()])));
                rows.push(self.size_row(&chosen));
                let loose = many.iter().filter(|w| !w.locked).count();
                rows.push(Row::Heading(t.arrange_heading.to_string()));
                rows.push(Row::Signs([Align::Left, Align::Middle, Align::Right, Align::Top, Align::Center, Align::Bottom].map(|how| (Sign::Align(how), loose > 1)).to_vec()));
                rows.push(Row::Signs([true, false].map(|across| (Sign::Distribute(across), loose > 2)).to_vec()));
                rows.push(Row::Buttons(vec![push(t.arrange_same_size, Command::SameSize, loose > 1)]));
            }
        }
        self.looks(Whose::Widgets, &mut rows);
        if chosen.iter().any(|w| w.kind.kind().has_title()) {
            rows.push(Row::Switch { field: Field::Title, name: t.look_title.to_string(), on: chosen.iter().filter(|w| w.kind.kind().has_title()).all(|w| w.title) });
        }
        if chosen.iter().any(|w| w.kind.kind().grows()) {
            rows.push(Row::Switch { field: Field::Grows, name: t.look_grows.to_string(), on: chosen.iter().filter(|w| w.kind.kind().grows()).all(|w| w.grows) });
        }
        rows.push(Row::Switch { field: Field::Locked, name: t.look_locked.to_string(), on: chosen.iter().all(|w| w.locked) });
        if chosen.iter().any(|w| w.look != WidgetLook::default()) {
            rows.push(Row::Buttons(vec![push(t.look_same, Command::PlainLook, true)]));
        }
        let twice = chosen.iter().any(|w| !w.kind.kind().only_once());
        rows.push(Row::Buttons(vec![push(t.arrange_duplicate, Command::Duplicate, twice), push(t.arrange_remove, Command::Remove, true)]));
        rows
    }

    fn size_row(&self, chosen: &[&Widget]) -> Row {
        let t = self.t;
        let size = |w: &&Widget| w.kind.kind().size_of((w.place.w, w.place.h));
        Row::Segments {
            field: Field::Size,
            name: t.widget_size.to_string(),
            names: strings([t.widget_size_s, t.widget_size_m, t.widget_size_l, t.widget_size_xl]),
            at: common(chosen.iter().map(size)).flatten().and_then(|s| Size::ALL.iter().position(|&o| o == s)),
        }
    }

    fn text(&self, field: Field, name: &str, kept: String, hint: &str, right: impl Fn(&str) -> bool) -> Row {
        let typed = self.typing.filter(|(f, _)| *f == field).map(|(_, text)| text);
        Row::Text { field, name: name.to_string(), wrong: typed.is_some_and(|text| !text.trim().is_empty() && !right(text)), value: kept, hint: hint.to_string() }
    }

    /// Colours to choose from; the user's own is written in a field under them.
    fn colors(&self, field: Field, name: &str, value: Option<u32>, rows: &mut Vec<Row>) {
        rows.push(Row::Colors { field, name: name.to_string(), value });
        if self.typing.is_some_and(|(f, _)| f == field) {
            rows.push(self.text(field, "", value.map(written_color).unwrap_or_default(), self.t.look_code, |text| read_color(text).is_some()));
        }
    }

    /// What this kind of widget alone has to be set.
    fn options(&self, kind: &WidgetKind, wrap: &mut dyn FnMut(&str) -> Vec<String>, rows: &mut Vec<Row>) {
        let t = self.t;
        let typed = |field: Field| self.typing.filter(|(f, _)| *f == field).map_or("", |(_, text)| text);
        let mut own = Vec::new();
        match kind {
            WidgetKind::Clock { face, seconds } => {
                own.push(Row::Segments {
                    field: Field::Face,
                    name: t.option_face.to_string(),
                    names: strings([t.option_digital, t.option_hands]),
                    at: Some(usize::from(*face == ClockFace::Hands)),
                });
                own.push(Row::Switch { field: Field::Seconds, name: t.option_seconds.to_string(), on: *seconds });
            }
            WidgetKind::World { cities } => {
                for (n, name) in cities.iter().enumerate() {
                    let city = find_city(name);
                    own.push(Row::Line {
                        name: city.map_or(name.as_str(), |c| c.name(self.lang)).to_string(),
                        detail: city.map(|c| c.country(self.lang).to_string()).unwrap_or_default(),
                        command: None,
                        remove: Some(Command::RemoveCity(n)),
                        on: false,
                    });
                }
                if cities.len() < MOST_CITIES {
                    own.push(self.text(Field::City, t.option_add_city, String::new(), t.option_city, |_| true));
                    let text = typed(Field::City);
                    let found = offered(cities, text, self.lang);
                    if found.is_empty() && !text.trim().is_empty() {
                        own.push(Row::Words(wrap(t.option_no_city)));
                    }
                    own.extend(found.into_iter().enumerate().map(|(n, city)| Row::Line {
                        name: city.name(self.lang).to_string(),
                        detail: city.country(self.lang).to_string(),
                        command: Some(Command::AddCity(n)),
                        remove: None,
                        on: false,
                    }));
                }
            }
            WidgetKind::Countdown { name, day } => {
                own.push(self.text(Field::Name, t.option_name, name.clone(), t.option_name, |_| true));
                own.push(self.text(Field::Day, t.option_day, format_date(*day, self.lang), &format_date(*day, self.lang), |text| parse_date(text, self.lang, self.today).is_some()));
            }
            WidgetKind::Timer { seconds, .. } => own.push(self.text(Field::Minutes, t.option_minutes, minutes(*seconds, t), "5", |text| read_minutes(text).is_some())),
            WidgetKind::Note { .. } => own.push(Row::Words(wrap(t.option_note))),
            WidgetKind::Todos { .. } => own.push(Row::Words(wrap(t.option_todos))),
            WidgetKind::Photo { .. } => own.push(Row::Buttons(vec![push(t.option_choose_photo, Command::ChoosePhoto, true)])),
            WidgetKind::Slides { every, .. } => {
                own.push(Row::Buttons(vec![push(t.option_choose_pictures, Command::ChoosePictures, true)]));
                own.push(Row::Choice { field: Field::Every, name: t.option_every.to_string(), value: every_name(t, *every) });
            }
            WidgetKind::Folder { .. } => own.push(Row::Choice { field: Field::Folder, name: t.option_folder.to_string(), value: self.folder.clone() }),
            WidgetKind::Shortcut { url, name } => {
                own.push(self.text(Field::Address, t.shortcut_address, url.clone(), t.shortcut_address, |_| true));
                own.push(self.text(Field::Name, t.shortcut_name, name.clone(), t.shortcut_name, |_| true));
            }
            WidgetKind::Weather { city, fahrenheit, .. } => {
                if !city.is_empty() {
                    own.push(Row::Line { name: city.clone(), detail: String::new(), command: None, remove: Some(Command::RemoveCity(0)), on: true });
                }
                own.push(self.text(Field::City, t.option_city, String::new(), t.option_city, |_| true));
                own.push(Row::Buttons(vec![push(t.option_find_city, Command::FindCity, typed(Field::City).trim().chars().count() > 1)]));
                match self.weather {
                    Search::Nothing => {}
                    Search::Busy => own.push(Row::Words(wrap(t.option_looking))),
                    Search::Failed => own.push(Row::Words(wrap(t.widget_weather_none))),
                    Search::Found(found) if found.is_empty() => own.push(Row::Words(wrap(t.option_no_city))),
                    Search::Found(found) => own.extend(found.iter().take(OFFERED).enumerate().map(|(n, Found { name, detail, .. })| Row::Line {
                        name: name.clone(),
                        detail: detail.clone(),
                        command: Some(Command::AddCity(n)),
                        remove: None,
                        on: false,
                    })),
                }
                own.push(Row::Words(wrap(t.option_weather_note)));
                own.push(Row::Segments {
                    field: Field::Unit,
                    name: t.option_unit.to_string(),
                    names: strings([t.option_celsius, t.option_fahrenheit]),
                    at: Some(usize::from(*fahrenheit)),
                });
            }
            _ => {}
        }
        if !own.is_empty() {
            rows.push(Row::Heading(t.option_heading.to_string()));
            rows.append(&mut own);
        }
    }

    fn looks(&self, whose: Whose, rows: &mut Vec<Row>) {
        let t = self.t;
        let page = self.edit.page();
        let looks: Vec<WidgetLook> = match whose {
            Whose::Page => vec![page.look],
            Whose::Widgets => self.chosen().iter().map(|w| w.look.over(page.look)).collect(),
        };
        let name = if whose == Whose::Page { t.page_look } else { t.look_heading };
        rows.push(Row::Heading(name.to_string()));
        let material = common(looks.iter().map(|l| l.material()));
        rows.push(Row::Segments {
            field: Field::Material(whose),
            name: String::new(),
            names: strings([t.look_glass, t.look_clear, t.look_tinted, t.look_solid, t.look_bare]),
            at: material.and_then(|m| Material::ALL.iter().position(|&o| o == m)),
        });
        let first = looks.first().copied().unwrap_or_default();
        // Neither has a glass to bend.
        if !matches!(material, Some(Material::Solid | Material::Bare)) {
            let depth = (first.depth() * 100.0).round() as u16;
            rows.push(Row::Slider {
                field: Field::Depth(whose),
                name: t.look_depth.to_string(),
                value: format_percent(&depth.to_string(), self.lang),
                at: usize::from(depth / DEPTH_STEP),
                steps: usize::from(DEEPEST / DEPTH_STEP) + 1,
            });
        }
        if material != Some(Material::Bare) {
            let corner = first.corner().round() as u16;
            rows.push(Row::Slider { field: Field::Corner(whose), name: t.look_corner.to_string(), value: corner.to_string(), at: usize::from(corner), steps: usize::from(ROUNDEST) + 1 });
            self.colors(Field::Tint(whose), t.look_tint, common(looks.iter().map(|l| l.tint)).flatten(), rows);
        }
        self.colors(Field::Accent(whose), t.look_accent, common(looks.iter().map(|l| l.accent)).flatten(), rows);
    }

    fn page(&self, wrap: &mut dyn FnMut(&str) -> Vec<String>) -> Vec<Row> {
        let t = self.t;
        let page = self.edit.page();
        let pages = &self.edit.pages.pages;
        let behind = &self.background;
        let mut rows = vec![
            Row::Heading(t.page_background.to_string()),
            Row::Choice { field: Field::Background, name: t.page_background.to_string(), value: backgrounds(t)[background_at(page)].to_string() },
        ];
        if let Some(PageBackground::Colors { top, bottom }) = page.background {
            self.colors(Field::Top, t.page_top, Some(top), &mut rows);
            self.colors(Field::Foot, t.page_foot, Some(bottom), &mut rows);
        }
        if behind.from != StartBackground::Plain {
            rows.push(Row::Slider {
                field: Field::Blur,
                name: t.page_blur.to_string(),
                value: format_percent(&behind.blur.to_string(), self.lang),
                at: usize::from(behind.blur / BLUR_STEP),
                steps: usize::from(100 / BLUR_STEP) + 1,
            });
            rows.push(Row::Slider { field: Field::Dim, name: t.page_dim.to_string(), value: format_percent(&behind.dim.to_string(), self.lang), at: usize::from(behind.dim), steps: 101 });
        }
        rows.push(Row::Heading(t.page_window.to_string()));
        let [buttons, downloads] = &self.own;
        rows.push(Row::Choice { field: Field::WindowButtons, name: t.caption_buttons.to_string(), value: buttons.clone() });
        rows.push(Row::Choice { field: Field::Downloads, name: t.page_save_to.to_string(), value: downloads.clone() });

        rows.push(Row::Heading(t.page_layout.to_string()));
        rows.push(Row::Segments {
            field: Field::Grid,
            name: t.page_grid.to_string(),
            names: strings([t.page_grid_free, t.page_grid_fine, t.page_grid_medium, t.page_grid_wide]),
            at: Grid::ALL.iter().position(|&g| g == page.grid),
        });
        rows.push(Row::Slider {
            field: Field::Margin,
            name: t.page_margin.to_string(),
            value: page.margin.to_string(),
            at: usize::from(page.margin / MARGIN_STEP),
            steps: usize::from(MOST_MARGIN / MARGIN_STEP) + 1,
        });
        rows.push(Row::Buttons(vec![push(t.arrange_tidy, Command::Tidy, page.widgets.len() > 1)]));
        self.looks(Whose::Page, &mut rows);
        rows.push(Row::Words(wrap(t.page_look_note)));

        rows.push(Row::Heading(t.page_pages.to_string()));
        let (at, count) = (self.edit.pages.current, pages.len());
        if count > 1 {
            rows.extend(pages.iter().enumerate().map(|(n, p)| Row::Line { name: page_name(t, p, n), detail: String::new(), command: Some(Command::GoTo(n)), remove: None, on: n == at }));
            rows.push(self.text(Field::PageName, t.option_name, page.name.clone(), &fill(t.page_number, &[&(at + 1)]), |_| true));
            rows.push(Row::Buttons(vec![push(t.page_up, Command::MovePage(true), at > 0), push(t.page_down, Command::MovePage(false), at + 1 < count)]));
        }
        rows.push(Row::Buttons(vec![push(t.page_new, Command::NewPage, count < MOST_PAGES), push(t.page_duplicate, Command::DuplicatePage, count < MOST_PAGES)]));
        if count > 1 {
            rows.push(Row::Buttons(vec![push(t.page_remove, Command::RemovePage, true)]));
        }

        rows.push(Row::Heading(t.page_templates.to_string()));
        rows.push(Row::Words(wrap(t.page_template_note)));
        let template = |&one: &Template| push(template_name(t, one), Command::Template(one), true);
        rows.extend(Template::ALL.chunks(2).map(|two| Row::Buttons(two.iter().map(template).collect())));

        rows.push(Row::Heading(t.page_file.to_string()));
        rows.push(Row::Words(wrap(t.page_file_note)));
        rows.push(Row::Buttons(vec![push(t.page_export, Command::Export, true), push(t.page_import, Command::Import, count < MOST_PAGES)]));
        rows.push(Row::Buttons(vec![push(t.page_reset, Command::Reset, !self.edit.is_own())]));
        rows
    }
}

/// The cities offered for `text`, but those there already.
pub(super) fn offered(there: &[String], text: &str, lang: Language) -> Vec<&'static City> {
    if text.trim().is_empty() {
        return Vec::new();
    }
    search_cities(text, lang).into_iter().filter(|city| !there.iter().any(|t| t == city.name_en)).take(OFFERED).collect()
}

/// A timer's time in minutes, with what is over them.
fn minutes(seconds: u32, t: &SonariStrings) -> String {
    match seconds % 60 {
        0 => (seconds / 60).to_string(),
        _ => format!("{:.2}", f64::from(seconds) / 60.0).trim_end_matches('0').replace('.', t.decimal_mark),
    }
}

/// `5`, `1,5` or `1:30` as seconds.
fn read_minutes(text: &str) -> Option<u32> {
    let text = text.trim();
    let seconds = match text.split_once(':') {
        Some((m, s)) => m.trim().parse::<u32>().ok()?.checked_mul(60)?.checked_add(s.trim().parse::<u32>().ok().filter(|s| *s < 60)?)?,
        None => {
            let minutes = text.replace(',', ".").parse::<f64>().ok().filter(|m| (0.0..=f64::from(LONGEST)).contains(m))?;
            (minutes * 60.0).round() as u32
        }
    };
    (1..=LONGEST * 60).contains(&seconds).then_some(seconds)
}

/// What the field for `field` holds when it is begun to be typed in.
pub(super) fn text_of(edit: &Edit, field: Field, lang: Language, t: &SonariStrings) -> String {
    let look = |whose: Whose| match whose {
        Whose::Page => edit.page().look,
        Whose::Widgets => edit.chosen().map(|w| w.look).unwrap_or_default(),
    };
    let color = |rgb: Option<u32>| rgb.map(written_color).unwrap_or_default();
    match field {
        Field::PageName => return edit.page().name.clone(),
        Field::Tint(whose) => return color(look(whose).tint),
        Field::Accent(whose) => return color(look(whose).accent),
        Field::Top | Field::Foot => {
            return match edit.page().background {
                Some(PageBackground::Colors { top, bottom }) => written_color(if field == Field::Top { top } else { bottom }),
                _ => String::new(),
            };
        }
        _ => {}
    }
    match (edit.chosen().map(|w| &w.kind), field) {
        (Some(WidgetKind::Countdown { name, .. } | WidgetKind::Shortcut { name, .. }), Field::Name) => name.clone(),
        (Some(WidgetKind::Countdown { day, .. }), Field::Day) => format_date(*day, lang),
        (Some(WidgetKind::Timer { seconds, .. }), Field::Minutes) => minutes(*seconds, t),
        (Some(WidgetKind::Shortcut { url, .. }), Field::Address) => url.clone(),
        _ => String::new(),
    }
}

/// Sets `field` of what is chosen on the page, or of the page. Whether there was such a thing to
/// set, to such a value.
pub(super) fn put(edit: &mut Edit, field: Field, value: &Value<'_>, lang: Language, today: Date) -> bool {
    let ids = edit.selected.clone();
    let page = edit.page_mut();
    let look = |page: &mut StartBoard, whose: Whose, set: &dyn Fn(&mut WidgetLook)| {
        match whose {
            Whose::Page => set(&mut page.look),
            Whose::Widgets => page.widgets.iter_mut().filter(|w| ids.contains(&w.id)).for_each(|w| set(&mut w.look)),
        }
        true
    };
    match (field, value) {
        (Field::Material(whose), &Value::At(n)) => Material::ALL.get(n).is_some_and(|&m| look(page, whose, &|l| l.material = Some(m))),
        (Field::Depth(whose), &Value::At(n)) => look(page, whose, &|l| l.depth = Some((n as u16 * DEPTH_STEP).min(DEEPEST))),
        (Field::Corner(whose), &Value::At(n)) => look(page, whose, &|l| l.corner = Some((n as u16).min(ROUNDEST)).filter(|&c| whose == Whose::Widgets || c != CORNER)),
        (Field::Tint(whose), &Value::Color(rgb)) => look(page, whose, &|l| l.tint = rgb),
        (Field::Accent(whose), &Value::Color(rgb)) => look(page, whose, &|l| l.accent = rgb),
        (Field::Tint(_) | Field::Accent(_) | Field::Top | Field::Foot, &Value::Said(text)) => read_color(text).is_some_and(|rgb| put(edit, field, &Value::Color(Some(rgb)), lang, today)),
        (Field::Top | Field::Foot, &Value::Color(Some(rgb))) => match &mut page.background {
            Some(PageBackground::Colors { top, bottom }) => {
                *(if field == Field::Top { top } else { bottom }) = rgb;
                true
            }
            _ => false,
        },
        (Field::PageName, &Value::Said(text)) => {
            page.name = text.trim().to_string();
            true
        }
        (Field::Blur, &Value::At(n)) => {
            page.blur = Some((n as u8 * BLUR_STEP).min(100));
            true
        }
        (Field::Dim, &Value::At(n)) => {
            page.dim = Some((n as u8).min(100));
            true
        }
        (Field::Grid, &Value::At(n)) => Grid::ALL.get(n).is_some_and(|&g| {
            page.grid = g;
            true
        }),
        (Field::Margin, &Value::At(n)) => {
            page.margin = (n as u16 * MARGIN_STEP).min(MOST_MARGIN);
            true
        }
        _ => {
            let mut any = false;
            for widget in page.widgets.iter_mut().filter(|w| ids.contains(&w.id)) {
                any |= put_own(widget, field, value, lang, today);
            }
            any
        }
    }
}

/// Sets an option of one widget.
fn put_own(widget: &mut Widget, field: Field, value: &Value<'_>, lang: Language, today: Date) -> bool {
    let kind = widget.kind.kind();
    match (field, value) {
        (Field::Title, &Value::On(on)) if kind.has_title() => widget.title = on,
        (Field::Locked, &Value::On(on)) => widget.locked = on,
        (Field::Grows, &Value::On(on)) if kind.grows() => widget.grows = on,
        _ => match (&mut widget.kind, field, value) {
            (WidgetKind::Clock { face, .. }, Field::Face, &Value::At(n)) => *face = if n == 0 { ClockFace::Digital } else { ClockFace::Hands },
            (WidgetKind::Clock { seconds, .. }, Field::Seconds, &Value::On(on)) => *seconds = on,
            (WidgetKind::Countdown { name, .. } | WidgetKind::Shortcut { name, .. }, Field::Name, &Value::Said(text)) => *name = text.trim().to_string(),
            (WidgetKind::Countdown { day, .. }, Field::Day, &Value::Said(text)) => match parse_date(text, lang, today) {
                Some(date) => *day = date,
                None => return false,
            },
            (WidgetKind::Timer { seconds, ends, left }, Field::Minutes, &Value::Said(text)) => match read_minutes(text) {
                Some(secs) if secs != *seconds => (*seconds, *ends, *left) = (secs, None, None),
                Some(_) => {}
                None => return false,
            },
            (WidgetKind::Shortcut { url, .. }, Field::Address, &Value::Said(text)) => *url = text.trim().to_string(),
            (WidgetKind::Slides { every, .. }, Field::Every, &Value::At(n)) => match EVERY.get(n) {
                Some(&secs) => *every = secs.max(FASTEST_SLIDES),
                None => return false,
            },
            (WidgetKind::Weather { fahrenheit, .. }, Field::Unit, &Value::At(n)) => *fahrenheit = n == 1,
            _ => return false,
        },
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::sonari::start::{Place, StartPages};
    use shell_core::sonari::settings::{SonariSettings, WindowButtons};
    use shell_core::sonari_strings_in;

    const TODAY: Date = Date::new(2026, 12, 22);

    fn edit(kinds: &[Kind]) -> Edit {
        let widgets = kinds.iter().enumerate().map(|(n, &kind)| Widget::new(n as u64 + 1, WidgetKind::new(kind, TODAY), Place::new(-300, 24 + 400 * n as i32, 164, 164))).collect();
        let page = StartBoard { widgets, ..StartBoard::default() };
        Edit::new(StartPages { pages: vec![page], current: 0 }, StartPages { pages: vec![StartBoard::default()], current: 0 })
    }

    fn told<'a>(edit: &'a Edit, lang: Language, search: &'a str) -> Told<'a> {
        Told {
            t: sonari_strings_in(lang),
            lang,
            today: TODAY,
            edit,
            background: Background { from: StartBackground::Wallpaper, path: String::new(), colors: None, blur: 0, dim: 31, pattern: None },
            folder: String::new(),
            weather: &Search::Nothing,
            typing: None,
            search,
            group: None,
            card_size: None,
            own: crate::sonari::prefs::own_names(&SonariSettings::default(), sonari_strings_in(lang)),
        }
    }

    fn rows(told: &Told<'_>, tab: Tab) -> Vec<Row> {
        told.rows(tab, &mut |text| vec![text.to_string()])
    }

    #[test]
    fn the_gallery_finds_by_name_in_the_users_language_and_by_group() {
        let edit = edit(&[Kind::Search]);
        let found = |lang, text| cards(&told(&edit, lang, text)).iter().map(|c| c.kind).collect::<Vec<_>>();
        assert_eq!(found(Language::PtBr, "relogio mundial"), [Kind::World]);
        assert!(found(Language::EnUs, "clock").contains(&Kind::Clock));
        assert_eq!(found(Language::PtBr, "").len(), Kind::ALL.len());
        assert!(found(Language::PtBr, "xyz").is_empty());
        let one = cards(&Told { group: Some(Group::Writing), ..told(&edit, Language::PtBr, "") });
        assert_eq!(one.iter().map(|c| c.kind).collect::<Vec<_>>(), [Kind::Note, Kind::Todos]);
        assert!(cards(&told(&edit, Language::EnUs, "")).iter().all(|c| c.there == (c.kind == Kind::Search)), "one page has one search field");
    }

    /// What a translation made too long for the panel, of all the languages at once.
    #[test]
    fn no_words_of_the_panel_are_cut_short() {
        use mako_ui::canvas::Canvas;
        use mako_ui::geom::RectF;
        use mako_ui::text::FontFace;
        use mako_ui::tokens::{ThemeTokens, Typography};
        use mako_ui::widgets::text_field::TextField;
        use shell_ports::FontSourcePort;
        use std::collections::HashMap;

        use super::super::draw::PageLook;
        use super::super::over::Previews;
        use super::super::panel::{PanelView, WIDTH, panel_geometry};

        let mut scene = crate::sonari::scene::Scene::new(&crate::finder_fonts::Win32FontSource.load_ui_fonts());
        let palette = ThemeTokens::light();
        let (icons, pictures) = (HashMap::new(), HashMap::new());
        let mut all = Vec::new();
        let chosen = |kinds: &[Kind], n: u64| {
            let mut edit = edit(kinds);
            edit.selected = (1..=n).collect();
            edit
        };
        let mut edits: Vec<(String, Tab, Edit)> = Kind::ALL.iter().map(|&kind| (format!("{kind:?}"), Tab::Selected, chosen(&[kind], 1))).collect();
        edits.extend([
            ("nothing".into(), Tab::Selected, chosen(&[], 0)),
            ("none chosen".into(), Tab::Selected, chosen(&[Kind::Clock], 0)),
            ("many".into(), Tab::Selected, chosen(&[Kind::Clock, Kind::Note, Kind::Date], 3)),
            ("page".into(), Tab::Page, chosen(&[Kind::Clock], 0)),
            ("the other choices".into(), Tab::Page, chosen(&[Kind::Clock], 0)),
            ("gallery".into(), Tab::Widgets, chosen(&[Kind::Clock], 0)),
        ]);
        for (lang, (what, tab, edit)) in Language::ALL.into_iter().flat_map(|lang| edits.iter().map(move |edit| (lang, edit))) {
            let mut told = Told { background: Background { from: StartBackground::Space, ..told(edit, lang, "").background }, ..told(edit, lang, "") };
            if what == "the other choices" {
                let set = SonariSettings { window_buttons: WindowButtons::Windows, downloads_ask: true, ..Default::default() };
                told.own = crate::sonari::prefs::own_names(&set, told.t);
            }
            let rows = told.rows(*tab, &mut |text| scene.wrapped(text, WIDTH - 34.0, Typography::FOOTNOTE, FontFace::Regular));
            let area = RectF::new(0.0, 0.0, WIDTH, 2600.0);
            let view = PanelView {
                geom: panel_geometry(area, &rows, 0.0, 1.0),
                rows,
                tab: *tab,
                scroll: 0.0,
                hover: None,
                pressed: None,
                focus: None,
                search: TextField::new("", 64),
                searching: false,
                typing: None,
                knob: None,
                switch: None,
                previews: 0,
            };
            let look = PageLook { strings: told.t, palette: &palette, scale: 1.0, icons: &icons, pictures: &pictures, cover: None, credit: None, glassy: false, inks: None };
            let mut px = vec![0u32; WIDTH as usize * 2600];
            scene.text.watch_cut();
            scene.draw_panel(&mut Canvas::new(&mut px, WIDTH as usize, 2600), &view, &look, &palette, &Previews::default(), shell_core::GlassProfile::default());
            all.extend(scene.text.take_cut().into_iter().map(|words| format!("{lang:?} {what}: {words}")));
        }
        all.dedup();
        assert!(all.is_empty(), "{}", all.join("\n"));
    }

    #[test]
    fn every_kind_has_its_rows_in_every_language() {
        for lang in Language::ALL {
            for kind in Kind::ALL {
                let mut edit = edit(&[kind]);
                edit.selected = vec![1];
                let rows = rows(&told(&edit, lang, ""), Tab::Selected);
                let has = |f: Field| rows.iter().any(|r| matches!(r, Row::Segments { field, .. } | Row::Switch { field, .. } if *field == f));
                assert!(has(Field::Size) && has(Field::Material(Whose::Widgets)) && has(Field::Locked), "{kind:?}");
                assert_eq!(has(Field::Title), kind.has_title(), "{kind:?}");
                assert_eq!(has(Field::Grows), kind.grows(), "{kind:?}");
            }
        }
    }

    #[test]
    fn a_look_goes_to_all_that_are_chosen_and_to_no_other() {
        let mut edit = edit(&[Kind::Clock, Kind::Note, Kind::Date]);
        edit.selected = vec![1, 2];
        assert!(put(&mut edit, Field::Material(Whose::Widgets), &Value::At(3), Language::EnUs, TODAY));
        assert!(put(&mut edit, Field::Tint(Whose::Widgets), &Value::Said("#112233"), Language::EnUs, TODAY));
        assert!(!put(&mut edit, Field::Tint(Whose::Widgets), &Value::Said("#1122"), Language::EnUs, TODAY));
        let looks: Vec<_> = edit.page().widgets.iter().map(|w| (w.look.material, w.look.tint)).collect();
        assert_eq!(looks, [(Some(Material::Solid), Some(0x112233)), (Some(Material::Solid), Some(0x112233)), (None, None)]);
        // The page's is what those that say nothing follow.
        assert!(put(&mut edit, Field::Depth(Whose::Page), &Value::At(40), Language::EnUs, TODAY));
        assert_eq!(edit.page().look.depth(), 2.0);
        edit.selected = vec![1, 3];
        let rows = rows(&told(&edit, Language::EnUs, ""), Tab::Selected);
        assert!(rows.iter().any(|r| matches!(r, Row::Segments { field: Field::Material(_), at: None, .. })), "they are not the same");
    }

    #[test]
    fn options_are_set_from_what_is_written() {
        let mut edit = edit(&[Kind::Countdown, Kind::Timer, Kind::Shortcut]);
        let mut say = |id: u64, field: Field, text: &str| {
            edit.selected = vec![id];
            (put(&mut edit, field, &Value::Said(text), Language::PtBr, TODAY), edit.chosen().unwrap().kind.clone())
        };
        assert_eq!(say(1, Field::Day, "02/02/2027"), (true, WidgetKind::Countdown { name: String::new(), day: Date::new(2027, 2, 2) }));
        assert!(!say(1, Field::Day, "31/31").0);
        assert_eq!(say(1, Field::Name, " Praia ").1, WidgetKind::Countdown { name: "Praia".into(), day: Date::new(2027, 2, 2) });
        for (text, secs) in [("1,5", 90), ("1:30", 90), ("25", 1500)] {
            assert_eq!(say(2, Field::Minutes, text), (true, WidgetKind::Timer { seconds: secs, ends: None, left: None }));
        }
        for wrong in ["", "0", "-3", "abc", "1:75", "99999999999"] {
            assert!(!say(2, Field::Minutes, wrong).0, "{wrong}");
        }
        assert!(!say(2, Field::Address, "a.com").0, "a timer has no address");
        assert_eq!(minutes(90, sonari_strings_in(Language::PtBr)), "1,5");
    }

    #[test]
    fn the_page_tab_offers_what_can_be_done_with_so_many_pages() {
        let mut edit = edit(&[Kind::Clock]);
        let labels = |edit: &Edit| {
            let rows = rows(&told(edit, Language::EnUs, ""), Tab::Page);
            rows.into_iter().filter_map(|r| if let Row::Buttons(b) = r { Some(b) } else { None }).flatten().filter(|b| b.enabled).map(|b| b.command).collect::<Vec<_>>()
        };
        assert!(labels(&edit).contains(&Command::NewPage) && !labels(&edit).contains(&Command::RemovePage));
        edit.pages.pages.push(StartBoard::default());
        assert!(labels(&edit).contains(&Command::RemovePage) && labels(&edit).contains(&Command::MovePage(false)) && !labels(&edit).contains(&Command::MovePage(true)));
    }
}
