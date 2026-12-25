//! The places of Sonari's settings: each section, and the pages of those that have several (all the
//! websites, one website, one permission, what AutoFill keeps, an extension, a profile). Each has
//! an address of its own, the section it is part of and the place it goes back up to; the places
//! seen are what Back and Forward go through.

use shell_core::sonari::SETTINGS_URL;
use shell_core::sonari::profiles;
use shell_core::sonari::settings::site_key;
use shell_core::sonari::site_list::{Topic, typed_site};
use shell_core::sonari::web_apps;

use super::prefs::{Pane, PrefHit};
use super::prefs_list::{Order, Show};

/// What AutoFill keeps, a list each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kept {
    Passwords,
    /// What was typed into other forms.
    Entries,
    /// The sites never asked about.
    Never,
}

impl Kept {
    pub(super) const ALL: [Self; 3] = [Self::Passwords, Self::Entries, Self::Never];

    const fn slug(self) -> &'static str {
        match self {
            Self::Passwords => "passwords",
            Self::Entries => "forms",
            Self::Never => "never",
        }
    }
}

/// A place in the settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Place {
    Pane(Pane),
    /// Every site with settings of its own.
    Sites,
    /// The sites with a choice of their own of one kind, under what every other site gets.
    Topic(Topic),
    /// One site, by the key its settings are kept under, with all it can be set to.
    Site(String),
    Kept(Kept),
    /// The search engines added by hand.
    Engines,
    /// The sites searched in from the address field.
    Quick,
    /// What every site keeps on this PC.
    Data,
    /// The other browsers' extensions, to add from.
    Offers,
    /// One extension, by the engine's id for it.
    Extension(String),
    /// One profile, by its id, and the extensions it has.
    Profile(String),
    ProfileExtensions(String),
    /// One of the sites that are apps, by its id.
    App(String),
    /// Pages in other languages, and the languages on this computer.
    Translation,
}

impl Default for Place {
    fn default() -> Self {
        Self::Pane(Pane::default())
    }
}

const ALL_SITES: &str = "all";
const ONE_SITE: &str = "site";
/// Chrome's page of one site: `siteDetails?site=https://example.com`.
const CHROME_SITE: &str = "sitedetails";
const OFFERS: &str = "browsers";
const ENGINES: &str = "engines";
const QUICK: &str = "websites";
const DATA: &str = "data";
const TRANSLATION: &str = "translation";
const PASSWORDS: &str = "list";
/// The profile that was always there, whose id is no word.
const FIRST_PROFILE: &str = "first";
const OWN_EXTENSIONS: &str = "extensions";

impl Place {
    /// Where a section starts: one that is all lists starts in one of them.
    pub(super) fn of(pane: Pane) -> Self {
        match pane {
            Pane::Websites => Self::Topic(Topic::Reader),
            other => Self::Pane(other),
        }
    }

    /// The section it is part of, lit in the row on top.
    pub(super) fn pane(&self) -> Pane {
        match self {
            Self::Pane(pane) => *pane,
            Self::Sites | Self::Site(_) | Self::Topic(_) => Pane::Websites,
            Self::Kept(Kept::Passwords) => Pane::Passwords,
            Self::Kept(_) => Pane::AutoFill,
            Self::Engines | Self::Quick => Pane::Search,
            Self::Data => Pane::Privacy,
            Self::Offers | Self::Extension(_) => Pane::Extensions,
            Self::Profile(_) | Self::ProfileExtensions(_) => Pane::Profiles,
            Self::App(_) => Pane::Apps,
            Self::Translation => Pane::Appearance,
        }
    }

    /// Where the way up goes; none from a section, nor from what is listed beside its page.
    pub(super) fn up(&self) -> Option<Self> {
        match self {
            Self::Site(_) => Some(Self::Sites),
            Self::Kept(_) | Self::Engines | Self::Quick | Self::Data | Self::Offers | Self::Translation => Some(Self::of(self.pane())),
            _ => None,
        }
    }

    /// How far inside its section it is.
    fn depth(&self) -> u8 {
        u8::from(self.up().is_some())
    }

    pub(super) fn address(&self) -> String {
        let pane = self.pane().slug();
        match self {
            Self::Pane(_) => format!("{SETTINGS_URL}/{pane}"),
            Self::Sites => format!("{SETTINGS_URL}/{pane}/{ALL_SITES}"),
            Self::Topic(topic) => format!("{SETTINGS_URL}/{}/{}", Pane::Websites.slug(), topic.slug()),
            Self::Site(site) => format!("{SETTINGS_URL}/{pane}/{ONE_SITE}/{site}"),
            Self::Kept(Kept::Passwords) => format!("{SETTINGS_URL}/{pane}/{PASSWORDS}"),
            Self::Kept(kept) => format!("{SETTINGS_URL}/{pane}/{}", kept.slug()),
            Self::Engines => format!("{SETTINGS_URL}/{pane}/{ENGINES}"),
            Self::Quick => format!("{SETTINGS_URL}/{pane}/{QUICK}"),
            Self::Data => format!("{SETTINGS_URL}/{pane}/{DATA}"),
            Self::Translation => format!("{SETTINGS_URL}/{pane}/{TRANSLATION}"),
            Self::Offers => format!("{SETTINGS_URL}/{pane}/{OFFERS}"),
            Self::Extension(id) | Self::App(id) => format!("{SETTINGS_URL}/{pane}/{id}"),
            Self::Profile(id) if id == profiles::FIRST => format!("{SETTINGS_URL}/{pane}/{FIRST_PROFILE}"),
            Self::Profile(id) => format!("{SETTINGS_URL}/{pane}/{id}"),
            Self::ProfileExtensions(id) => format!("{}/{OWN_EXTENSIONS}", Self::Profile(id.clone()).address()),
        }
    }

    /// The place the settings' part of an address names (`content/camera`), with Chrome's names
    /// too. What names no page inside its section is the section.
    pub(super) fn parse(section: &str) -> Option<Self> {
        let pane = Pane::from_slug(section)?;
        let rest = section.split_once('/').map_or("", |(_, rest)| rest).trim_end_matches('/');
        let first = rest.split(['/', '?', '#']).next().unwrap_or_default().to_ascii_lowercase();
        let after = rest.get(first.len()..).unwrap_or_default();
        let inside = match (pane, first.as_str()) {
            (_, "") => None,
            (Pane::Websites, ALL_SITES) => Some(Self::Sites),
            (Pane::Websites, ONE_SITE) => typed_site(after.trim_start_matches('/')).map(Self::Site),
            (Pane::Websites, CHROME_SITE) => after.split_once("site=").and_then(|(_, url)| site_key(url.split('&').next()?)).map(Self::Site),
            (Pane::Websites, slug) => Topic::from_slug(slug).map(Self::Topic),
            (Pane::AutoFill, slug) => Kept::ALL.into_iter().find(|kept| kept.slug() == slug).map(Self::Kept),
            (Pane::Passwords, PASSWORDS) => Some(Self::Kept(Kept::Passwords)),
            (Pane::Search, ENGINES) => Some(Self::Engines),
            (Pane::Search, QUICK) => Some(Self::Quick),
            (Pane::Privacy, DATA) => Some(Self::Data),
            (Pane::Appearance, TRANSLATION) => Some(Self::Translation),
            (Pane::Profiles, id) if id == FIRST_PROFILE || profiles::is_id(id) => {
                let id = if id == FIRST_PROFILE { profiles::FIRST } else { id }.to_string();
                Some(if after.trim_matches('/') == OWN_EXTENSIONS { Self::ProfileExtensions(id) } else { Self::Profile(id) })
            }
            (Pane::Apps, id) if web_apps::is_id(id) => Some(Self::App(id.to_string())),
            (Pane::Extensions, OFFERS) => Some(Self::Offers),
            (Pane::Extensions, id) if id.len() == 32 && id.bytes().all(|b| b.is_ascii_lowercase()) => Some(Self::Extension(id.to_string())),
            _ => None,
        };
        Some(inside.unwrap_or(Self::of(pane)))
    }
}

/// How the list of a place was looked at, and what the keyboard was on there.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Left {
    pub search: String,
    pub order: Order,
    pub show: Show,
    pub focus: Option<PrefHit>,
    /// The line it was on goes by its name: its place may be another by the time it is back.
    pub line: Option<String>,
}

/// A place seen, how far down it was and what was being looked for: over all of them, and there.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Step {
    pub place: Place,
    pub scroll: f32,
    pub query: String,
    pub left: Left,
}

/// How many places back are kept.
const MOST_STEPS: usize = 60;

/// The places seen in the settings before and after the one shown, of one tab.
#[derive(Debug, Default)]
pub(super) struct Steps {
    tab: Option<u64>,
    back: Vec<Step>,
    forward: Vec<Step>,
}

impl Steps {
    /// The settings are in tab `tab` now. Another one's steps are not its own: False then.
    pub(super) fn on_tab(&mut self, tab: Option<u64>) -> bool {
        let same = self.tab == tab;
        if !same {
            *self = Self { tab, ..Self::default() };
        }
        same
    }

    /// Leaves `step` for a place chosen there.
    pub(super) fn leave(&mut self, step: Step) {
        self.back.push(step);
        if self.back.len() > MOST_STEPS {
            self.back.remove(0);
        }
        self.forward.clear();
    }

    pub(super) fn can(&self, tab: u64, forward: bool) -> bool {
        self.tab == Some(tab) && !if forward { &self.forward } else { &self.back }.is_empty()
    }

    /// The place before (or after) `now`, skipping those that are gone.
    pub(super) fn step(&mut self, now: Step, forward: bool, there: impl Fn(&Place) -> bool) -> Option<Step> {
        let (from, to) = if forward { (&mut self.forward, &mut self.back) } else { (&mut self.back, &mut self.forward) };
        while let Some(step) = from.pop() {
            if (step.place != now.place || step.query != now.query) && there(&step.place) {
                to.push(now);
                return Some(step);
            }
        }
        None
    }

    /// Whether Back goes out of `place`: to what it was opened from, be it the list of all sites,
    /// that of one permission or the section.
    pub(super) fn is_out_of(&self, place: &Place) -> bool {
        self.back.last().is_some_and(|step| step.place.pane() == place.pane() && step.place.depth() < place.depth())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::sonari::{OwnPage, internal_address, own_page};

    fn every_place() -> Vec<Place> {
        let mut places: Vec<Place> = Pane::ALL.into_iter().map(Place::of).collect();
        places.extend([Place::Sites, Place::Engines, Place::Quick, Place::Data, Place::App("a1".into()), Place::App("a12".into())]);
        places.extend([profiles::FIRST, "p1", "p23"].into_iter().flat_map(|id| [Place::Profile(id.into()), Place::ProfileExtensions(id.into())]));
        places.extend(Topic::ALL.map(Place::Topic));
        places.extend(["example.com", "localhost:8080", "news.example.com"].map(|site| Place::Site(site.into())));
        places.extend(Kept::ALL.map(Place::Kept));
        places.push(Place::Offers);
        places.push(Place::Translation);
        places.push(Place::Extension("abcdefghijklmnopabcdefghijklmnop".into()));
        places
    }

    /// An address typed, kept in the session or written by the page itself brings its place back.
    #[test]
    fn every_place_has_an_address_that_brings_it_back() {
        for place in every_place() {
            let address = place.address();
            let Some(OwnPage::Settings(Some(section))) = own_page(&address) else {
                panic!("{address} is no page of the settings");
            };
            assert_eq!(Place::parse(section), Some(place), "{address}");
            // Typed in the address field, it goes through here first.
            assert_eq!(internal_address(&address).as_deref(), Some(address.as_str()));
        }
    }

    #[test]
    fn chromes_addresses_find_their_place_and_an_unknown_page_its_section() {
        for (address, place) in [
            ("chrome://settings/content/all", Place::Sites),
            ("chrome://settings/content/popups", Place::Topic(Topic::PopUps)),
            ("chrome://settings/content/siteDetails?site=https%3A%2F%2Fexample.com", Place::of(Pane::Websites)),
            ("chrome://settings/content/siteDetails?site=https://www.example.com/", Place::Site("example.com".into())),
            ("chrome://settings/passwords", Place::Pane(Pane::Passwords)),
            ("chrome://settings/autofill/passwords", Place::Kept(Kept::Passwords)),
            ("chrome://settings/content/nothing-like-it", Place::of(Pane::Websites)),
            ("chrome://settings/content/site/", Place::of(Pane::Websites)),
            // Where they were before the settings were as Safari's.
            ("chrome://settings/languages", Place::Pane(Pane::Appearance)),
            ("chrome://settings/downloads", Place::Pane(Pane::General)),
            ("chrome://settings/updates", Place::Pane(Pane::About)),
            ("chrome://settings/profiles/../x", Place::Pane(Pane::Profiles)),
            ("chrome://settings/privacy", Place::Pane(Pane::Privacy)),
        ] {
            let own = internal_address(address).unwrap();
            let Some(OwnPage::Settings(Some(section))) = own_page(&own) else {
                panic!("{own}");
            };
            assert_eq!(Place::parse(section), Some(place), "{address}");
        }
        assert_eq!(Place::parse("nowhere"), None);
    }

    #[test]
    fn the_way_up_ends_at_a_section_that_is_lit_all_along() {
        for place in every_place() {
            let mut now = place.clone();
            let mut steps = 0;
            while let Some(up) = now.up() {
                assert_ne!(up, now);
                now = up;
                steps += 1;
                assert!(steps < 4, "{place:?} never gets to the top");
            }
            assert_eq!(now.pane(), place.pane(), "{place:?} leaves its section");
        }
    }

    fn step(place: Place, scroll: f32) -> Step {
        Step { place, scroll, ..Step::default() }
    }

    #[test]
    fn back_and_forward_go_through_the_places_seen_where_they_were_scrolled() {
        let site = Place::Site("example.com".into());
        let mut steps = Steps::default();
        steps.on_tab(Some(1));
        assert!(!steps.can(1, false) && !steps.can(1, true));
        steps.leave(step(Place::of(Pane::Websites), 120.0));
        steps.leave(step(Place::Sites, 900.0));
        assert!(steps.can(1, false) && !steps.can(1, true) && !steps.can(2, false));
        let all = steps.step(step(site.clone(), 0.0), false, |_| true).unwrap();
        assert_eq!(all, step(Place::Sites, 900.0));
        assert!(steps.is_out_of(&site));
        assert!(!steps.is_out_of(&Place::Sites) && !steps.is_out_of(&Place::Offers));
        assert_eq!(steps.step(all, true, |_| true), Some(step(site.clone(), 0.0)));
        // A new choice drops what was ahead.
        let all = steps.step(step(site, 0.0), false, |_| true).unwrap();
        steps.leave(all);
        assert!(!steps.can(1, true));
        // Another tab has steps of its own.
        assert!(!steps.on_tab(Some(2)));
        assert!(!steps.can(2, false));
    }

    #[test]
    fn a_place_that_is_gone_is_skipped() {
        let gone = Place::Extension("abcdefghijklmnopabcdefghijklmnop".into());
        let mut steps = Steps::default();
        steps.on_tab(Some(1));
        steps.leave(step(Place::Pane(Pane::Extensions), 0.0));
        steps.leave(step(gone.clone(), 0.0));
        let found = steps.step(step(Place::Sites, 0.0), false, |place| *place != gone).unwrap();
        assert_eq!(found.place, Place::Pane(Pane::Extensions));
        assert!(steps.step(found, false, |_| true).is_none());
    }
}
