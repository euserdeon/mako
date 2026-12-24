//! The weather widget's forecasts and the cities looked for, asked of Open-Meteo on a thread. Only
//! for a city the user chose, having read what is sent, and only while the widget is seen.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use shell_core::calendar::date::TimeOfDay;
use shell_core::calendar::text::format_time;
use shell_core::i18n::{Language, fill};
use shell_core::sonari::start::weather::{CITIES_HOST, FORECAST_HOST, Forecast, Found, Sky, cities_path, degrees, forecast_path, read_cities, read_forecast};
use shell_core::{SonariStrings, UiStrings};

use super::WeatherView;
use crate::app_window::AppWakeHandle;

/// How long a forecast is good for, and how long until another is asked for after none came.
const GOOD_FOR: Duration = Duration::from_secs(30 * 60);
const AGAIN_AFTER: Duration = Duration::from_secs(5 * 60);
const MOST_ANSWER: usize = 1 << 20;

/// A place, in tenths of a degree.
type Spot = (i32, i32);

enum Said {
    Forecast(Spot, Option<Forecast>),
    /// The cities found for what was typed; none when nobody answered.
    Cities(String, Option<Vec<Found>>),
}

struct Known {
    asked: Instant,
    /// The answer is still to come.
    waiting: bool,
    forecast: Option<Forecast>,
}

/// What a search for a city came to.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::sonari) enum Search {
    #[default]
    Nothing,
    Busy,
    Found(Vec<Found>),
    Failed,
}

pub(in crate::sonari) struct Weather {
    known: HashMap<Spot, Known>,
    pub search: Search,
    looked_for: String,
    said: (Sender<Said>, Receiver<Said>),
    wake: AppWakeHandle,
}

impl Weather {
    pub(super) fn new(wake: AppWakeHandle) -> Self {
        Self { known: HashMap::new(), search: Search::Nothing, looked_for: String::new(), said: channel(), wake }
    }

    /// Wakes another window from now on. What did not come yet is asked for again.
    pub(super) fn wakes(&mut self, wake: AppWakeHandle) {
        self.wake = wake;
        self.known.retain(|_, k| !k.waiting || k.forecast.is_some());
        for known in self.known.values_mut().filter(|k| k.waiting) {
            known.waiting = false;
            known.asked = Instant::now().checked_sub(known.lasts()).unwrap_or(known.asked);
        }
        if self.search == Search::Busy {
            self.search = Search::Failed;
        }
    }

    fn ask(&self, name: &str, work: impl FnOnce() -> Said + Send + 'static) {
        let (say, wake) = (self.said.0.clone(), self.wake);
        let _ = std::thread::Builder::new().name(name.into()).spawn(move || {
            if say.send(work()).is_ok() {
                wake.wake();
            }
        });
    }

    /// Asks for the forecast of `spot` unless there is a good one.
    pub(super) fn want(&mut self, spot: Spot) {
        if self.known.get(&spot).is_some_and(|k| k.waiting || k.asked.elapsed() < k.lasts()) {
            return;
        }
        let forecast = self.known.remove(&spot).and_then(|k| k.forecast);
        self.known.insert(spot, Known { asked: Instant::now(), waiting: true, forecast });
        self.ask("sonari-weather", move || {
            let raw = crate::web::download(FORECAST_HOST, &forecast_path(spot), MOST_ANSWER);
            Said::Forecast(spot, raw.and_then(|raw| read_forecast(&raw)))
        });
    }

    /// Looks for a city by its name.
    pub(in crate::sonari) fn look_for(&mut self, name: &str, lang: Language) {
        let name = name.trim().to_string();
        if name.chars().count() < 2 {
            self.search = Search::Nothing;
            return;
        }
        if name == self.looked_for && !matches!(self.search, Search::Failed | Search::Nothing) {
            return;
        }
        self.looked_for = name.clone();
        self.search = Search::Busy;
        self.ask("sonari-cities", move || {
            let raw = crate::web::download(CITIES_HOST, &cities_path(&crate::web::escaped(&name), lang), MOST_ANSWER);
            Said::Cities(name, raw.map(|raw| read_cities(&raw)))
        });
    }

    /// Whether an answer came.
    pub(super) fn take(&mut self) -> bool {
        let mut any = false;
        while let Ok(said) = self.said.1.try_recv() {
            any = true;
            match said {
                Said::Forecast(spot, forecast) => {
                    if let Some(known) = self.known.get_mut(&spot) {
                        known.waiting = false;
                        known.asked = Instant::now();
                        // An old one is better than none.
                        known.forecast = forecast.or(known.forecast.take());
                    }
                }
                Said::Cities(name, found) if name == self.looked_for => self.search = found.map_or(Search::Failed, Search::Found),
                Said::Cities(..) => {}
            }
        }
        any
    }

    /// Milliseconds until the forecast of one of `spots`, those on screen, is to be asked for again.
    pub(super) fn next_look(&self, spots: &[Spot]) -> Option<u64> {
        let left = |k: &Known| k.lasts().saturating_sub(k.asked.elapsed()).as_millis() as u64 + 50;
        spots.iter().filter_map(|spot| self.known.get(spot)).filter(|k| !k.waiting).map(left).min()
    }

    pub(super) fn view(&self, t: &SonariStrings, ui: &UiStrings, city: &str, spot: Spot, fahrenheit: bool, h24: bool) -> WeatherView {
        let _ = ui;
        let mut view = WeatherView { city: city.to_string(), ..WeatherView::default() };
        if city.is_empty() {
            view.said = t.widget_choose_city.to_string();
            return view;
        }
        let known = self.known.get(&spot);
        let Some(forecast) = known.and_then(|k| k.forecast.as_ref()) else {
            let waiting = known.is_none_or(|k| k.waiting);
            view.said = if waiting { t.widget_weather_loading } else { t.widget_weather_none }.to_string();
            return view;
        };
        let say = |warm: f32| degrees(warm, fahrenheit);
        view.sky = forecast.sky;
        view.degrees = say(forecast.warm);
        view.said_sky = sky_name(t, forecast.sky).to_string();
        view.range = fill(t.widget_weather_range, &[&say(forecast.most), &say(forecast.least)]);
        let hour = |h: u8| if h24 { format!("{h:02}h") } else { format_time(TimeOfDay::new(h, 0), false).replace(":00", "") };
        view.hours = forecast.hours.iter().map(|h| (hour(h.hour), h.sky, say(h.warm))).collect();
        view
    }
}

impl Known {
    fn lasts(&self) -> Duration {
        if self.forecast.is_some() { GOOD_FOR } else { AGAIN_AFTER }
    }
}

fn sky_name(t: &SonariStrings, sky: Sky) -> &'static str {
    match sky {
        Sky::Clear | Sky::ClearNight => t.sky_clear,
        Sky::Partly | Sky::PartlyNight => t.sky_partly,
        Sky::Cloudy => t.sky_cloudy,
        Sky::Fog => t.sky_fog,
        Sky::Drizzle => t.sky_drizzle,
        Sky::Rain => t.sky_rain,
        Sky::Snow => t.sky_snow,
        Sky::Storm => t.sky_storm,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::i18n::ui_strings;

    #[test]
    fn it_says_what_it_waits_for_and_shows_what_came() {
        let lang = Language::PtBr;
        let (t, ui) = (shell_core::sonari_strings_in(lang), ui_strings(lang));
        let mut weather = Weather::new(AppWakeHandle::noop_for_test());
        let spot = (-235, -466);
        let said = |w: &Weather, city: &str| w.view(t, ui, city, spot, false, true).said;
        assert_eq!(said(&weather, ""), t.widget_choose_city);
        assert_eq!(said(&weather, "São Paulo"), t.widget_weather_loading);
        weather.known.insert(spot, Known { asked: Instant::now(), waiting: false, forecast: None });
        assert_eq!(said(&weather, "São Paulo"), t.widget_weather_none);
        weather.said.0.send(Said::Forecast(spot, Some(Forecast { warm: 27.4, most: 31.0, least: 19.0, ..Forecast::default() }))).unwrap();
        assert!(weather.take() && !weather.take());
        let view = weather.view(t, ui, "São Paulo", spot, false, true);
        assert_eq!((view.degrees.as_str(), view.said.as_str()), ("27°", ""));
        assert!(view.range.contains("31°") && view.range.contains("19°"));
        // It is asked for again while on screen; a city no longer there wakes nobody, however old.
        assert!(weather.next_look(&[spot]).is_some_and(|ms| ms > 60_000));
        assert_eq!((weather.next_look(&[(0, 0)]), weather.next_look(&[])), (None, None));
        // None came the next time: the last one stays.
        weather.said.0.send(Said::Forecast(spot, None)).unwrap();
        weather.take();
        assert_eq!(weather.view(t, ui, "São Paulo", spot, false, true).degrees, "27°");
    }
}
