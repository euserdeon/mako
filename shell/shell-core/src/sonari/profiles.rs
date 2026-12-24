//! Sonari's profiles, as Safari has them: school, work and the rest apart from one another, each
//! with cookies, a history, Favorites and extensions of its own.
//!
//! The first one is what Sonari always had: it has no name in the files ([`FIRST`]), so whoever
//! used Sonari before there were profiles goes on in it with everything where it was. The others
//! are in the settings, by an id that is never used again for another.

use serde::{Deserialize, Serialize};

use super::settings::NewPage;

/// The id of the profile that was always there.
pub const FIRST: &str = "";
/// The most profiles beside the first.
pub const MOST: usize = 12;
/// How many letters a name has at most.
pub const LONGEST: usize = 40;

/// What a profile is told by, beside its colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Symbol {
    #[default]
    Person,
    Badge,
    Study,
    Work,
    Tools,
    Building,
    Home,
    Star,
    Heart,
    Cart,
    Game,
    Leaf,
    Book,
    Card,
    Gift,
    Smile,
    Paw,
    Flame,
    Bulb,
    Plane,
    Bicycle,
    Fork,
    Pill,
    Snow,
    Globe,
    Music,
    Headphones,
    Tv,
    Film,
    Rocket,
    Pencil,
    Scissors,
    Sun,
    Moon,
    Bolt,
    Cloud,
}

impl Symbol {
    pub const ALL: [Self; 36] = [
        Self::Badge,
        Self::Study,
        Self::Work,
        Self::Tools,
        Self::Building,
        Self::Person,
        Self::Home,
        Self::Star,
        Self::Heart,
        Self::Cart,
        Self::Game,
        Self::Leaf,
        Self::Book,
        Self::Card,
        Self::Gift,
        Self::Smile,
        Self::Paw,
        Self::Flame,
        Self::Bulb,
        Self::Plane,
        Self::Bicycle,
        Self::Fork,
        Self::Pill,
        Self::Snow,
        Self::Globe,
        Self::Music,
        Self::Headphones,
        Self::Tv,
        Self::Film,
        Self::Rocket,
        Self::Pencil,
        Self::Scissors,
        Self::Sun,
        Self::Moon,
        Self::Bolt,
        Self::Cloud,
    ];
}

/// A profile's colour, one of Safari's sixteen: it is the same in the light and in the dark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Tint {
    /// None: the first profile looks as Sonari does with no profiles, another has the accent.
    #[default]
    None,
    Cyan,
    Purple,
    Orange,
    Slate,
    Lilac,
    Blue,
    Pink,
    Yellow,
    Sage,
    Sand,
    Violet,
    Red,
    Lime,
    Green,
    Graphite,
}

impl Tint {
    pub const ALL: [Self; 16] = [
        Self::None,
        Self::Cyan,
        Self::Purple,
        Self::Orange,
        Self::Slate,
        Self::Lilac,
        Self::Blue,
        Self::Pink,
        Self::Yellow,
        Self::Sage,
        Self::Sand,
        Self::Violet,
        Self::Red,
        Self::Lime,
        Self::Green,
        Self::Graphite,
    ];

    /// The colour itself, that of the toolbar's glass over a page of it, and that of the profile's
    /// own capsule there, as they were measured in Safari 27.
    const fn measured(self) -> Option<[u32; 3]> {
        Some(match self {
            Self::None => return None,
            Self::Cyan => [0xFF_4EC7E9, 0xFF_92FAFB, 0xFF_4DC5DE],
            Self::Purple => [0xFF_D486FC, 0xFF_EA89FF, 0xFF_C899FB],
            Self::Orange => [0xFF_FBA47B, 0xFF_FFD7AC, 0xFF_F79877],
            Self::Slate => [0xFF_9EB8BD, 0xFF_D8F3F9, 0xFF_9BB4B8],
            Self::Lilac => [0xFF_B8A6B8, 0xFF_FCEAFD, 0xFF_B1A5B3],
            Self::Blue => [0xFF_76A4FB, 0xFF_1273D7, 0xFF_79BFFB],
            Self::Pink => [0xFF_ED709E, 0xFF_D94B74, 0xFF_E78BA8],
            Self::Yellow => [0xFF_DFBE67, 0xFF_FFE78C, 0xFF_DEB06B],
            Self::Sage => [0xFF_B0C1AA, 0xFF_DFF2DA, 0xFF_AFBAA7],
            Self::Sand => [0xFF_BAB0A6, 0xFF_F6EBE1, 0xFF_B6AAA3],
            Self::Violet => [0xFF_B08CFD, 0xFF_957EF6, 0xFF_ADB1F9],
            Self::Red => [0xFF_FA8F81, 0xFF_C44135, 0xFF_FA9F97],
            Self::Lime => [0xFF_C4CD78, 0xFF_E8ED99, 0xFF_C6BD79],
            Self::Green => [0xFF_A5CD84, 0xFF_CBEEAA, 0xFF_A8BC7F],
            Self::Graphite => [0xFF_808080, 0xFF_424242, 0xFF_7F7F7F],
        })
    }

    /// The colour itself, `0xFF_RRGGBB`.
    pub const fn argb(self) -> Option<u32> {
        match self.measured() {
            Some([argb, ..]) => Some(argb),
            None => None,
        }
    }

    /// The toolbar's glass over a page of this colour, and the profile's capsule there and over a site.
    pub const fn over_itself(self) -> Option<(u32, u32)> {
        match self.measured() {
            Some([_, glass, capsule]) => Some((glass, capsule)),
            None => None,
        }
    }

    /// Whether words on a page of this colour are white. In the dark, only a page of one of these
    /// colours goes on up into the toolbar.
    pub const fn is_deep(self) -> bool {
        matches!(self, Self::Purple | Self::Blue | Self::Pink | Self::Violet | Self::Red | Self::Graphite)
    }
}

/// A profile, as the settings keep it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    /// What its files and its cookies are kept under: `p1`, `p2`… Empty for the first.
    pub id: String,
    /// As the user wrote it; empty for a first one that was not given any.
    pub name: String,
    pub symbol: Symbol,
    pub tint: Tint,
    /// It shows the first profile's Favorites and Reading List, and not some of its own.
    pub shares_favorites: bool,
    /// The folder of Favorites the Start Page shows: 0 is all of them, from the first level.
    pub start_folder: u64,
    /// Its Start Page has what Settings says behind it, and not its own colour with its symbol.
    pub plain_start: bool,
    /// What its new windows and tabs open with, where that is not what Settings says of all.
    pub new_windows: Option<NewPage>,
    pub new_tabs: Option<NewPage>,
}

impl Profile {
    /// The colour and the symbol behind its Start Page. The first profile has them once it is given
    /// a colour: until then that page is as it was before there were profiles.
    pub fn start_look(&self) -> Option<(Tint, Symbol)> {
        let own = self.id != FIRST || self.tint != Tint::None;
        (own && !self.plain_start).then_some((self.tint, self.symbol))
    }
}

/// `name` as it can be kept: on one line, without spaces around, not too long. None when nothing is
/// left of it.
pub fn tidy_name(name: &str) -> Option<String> {
    let words: Vec<&str> = name.split_whitespace().collect();
    let name: String = words.join(" ").chars().filter(|c| !c.is_control()).take(LONGEST).collect();
    let name = name.trim_end().to_string();
    (!name.is_empty()).then_some(name)
}

/// Whether `id` is one of those Sonari gives, which are safe in the name of a file and of an
/// engine's profile.
pub fn is_id(id: &str) -> bool {
    id.len() <= 12 && id.strip_prefix('p').is_some_and(|n| !n.is_empty() && !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Every profile: the first, then those the user made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profiles {
    pub first: Profile,
    pub others: Vec<Profile>,
    /// The number of the last id given: one deleted leaves files that take a while to go, and what
    /// is made after it is not to find them.
    pub last: u32,
    /// Those deleted, whose files can go.
    pub gone: Vec<String>,
    /// Which colours the file is of: 0 is before there was none, when the first profile was blue
    /// with nobody having said so.
    #[serde(default)]
    pub colors: u32,
}

/// The colours of now, for [`Profiles::colors`].
const COLORS: u32 = 1;

impl Default for Profiles {
    fn default() -> Self {
        Self { first: Profile::default(), others: Vec::new(), last: 0, gone: Vec::new(), colors: COLORS }
    }
}

impl Profiles {
    /// Whether there is any besides the first.
    pub fn several(&self) -> bool {
        !self.others.is_empty()
    }

    pub fn all(&self) -> impl Iterator<Item = &Profile> {
        std::iter::once(&self.first).chain(&self.others)
    }

    pub fn get(&self, id: &str) -> Option<&Profile> {
        self.all().find(|profile| profile.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Profile> {
        if id == FIRST { Some(&mut self.first) } else { self.others.iter_mut().find(|profile| profile.id == id) }
    }

    /// Makes one, and says its id. None when there are as many as can be, or it has no name.
    pub fn add(&mut self, name: &str, symbol: Symbol, tint: Tint, shares_favorites: bool) -> Option<String> {
        let name = tidy_name(name)?;
        if self.others.len() >= MOST {
            return None;
        }
        self.last += 1;
        let id = format!("p{}", self.last);
        self.others.push(Profile { id: id.clone(), name, symbol, tint, shares_favorites, ..Profile::default() });
        Some(id)
    }

    /// Takes one away. The first always stays.
    pub fn remove(&mut self, id: &str) -> Option<Profile> {
        let n = self.others.iter().position(|profile| profile.id == id)?;
        self.gone.push(id.to_string());
        Some(self.others.remove(n))
    }

    /// Keeps only what can be used, whatever the file said.
    pub fn sanitize(&mut self) {
        self.first.id.clear();
        self.first.shares_favorites = false;
        self.first.name = tidy_name(&self.first.name).unwrap_or_default();
        if self.colors == 0 && self.first.tint == Tint::Blue {
            self.first.tint = Tint::None;
        }
        self.colors = COLORS;
        let mut seen: Vec<String> = Vec::new();
        self.others.retain_mut(|profile| {
            let fine = is_id(&profile.id) && !seen.contains(&profile.id);
            let Some(name) = tidy_name(&profile.name).filter(|_| fine) else {
                return false;
            };
            profile.name = name;
            seen.push(profile.id.clone());
            true
        });
        self.others.truncate(MOST);
        // One that is there was not deleted, and a name that is none of ours is no file's.
        self.gone.retain(|id| is_id(id) && !seen.contains(id));
        let used = seen.iter().chain(&self.gone).filter_map(|id| id[1..].parse().ok()).max().unwrap_or(0);
        self.last = self.last.max(used);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_had_no_profiles_goes_on_in_the_first() {
        let profiles: Profiles = serde_json::from_str("{}").unwrap();
        assert!(!profiles.several());
        assert_eq!(profiles.all().count(), 1);
        assert_eq!(profiles.get(FIRST), Some(&Profile::default()));
        assert!(profiles.get("p1").is_none());
    }

    #[test]
    fn a_profile_from_before_the_start_pages_folder_shows_all_favorites() {
        let old: Profiles = serde_json::from_str(r#"{"others":[{"id":"p1","name":"Work","shares_favorites":true}],"last":1}"#).unwrap();
        assert!(old.all().all(|profile| profile.start_folder == 0));
        let mut chosen = old.clone();
        chosen.get_mut("p1").unwrap().start_folder = 7;
        let back: Profiles = serde_json::from_str(&serde_json::to_string(&chosen).unwrap()).unwrap();
        assert_eq!(back.get("p1").unwrap().start_folder, 7);
        assert_eq!(back.get(FIRST).unwrap().start_folder, 0);
    }

    #[test]
    fn colours_kept_before_there_was_none_are_read() {
        // As the first version with profiles wrote them: nobody had made the first one blue.
        let old = r#"{"first":{"tint":"Blue"},"others":[{"id":"p1","name":"A","tint":"Blue"},{"id":"p2","name":"B","tint":"Graphite","symbol":"Leaf"}],"last":2}"#;
        let mut profiles: Profiles = serde_json::from_str(old).unwrap();
        profiles.sanitize();
        let tints: Vec<Tint> = profiles.all().map(|profile| profile.tint).collect();
        assert_eq!(tints, [Tint::None, Tint::Blue, Tint::Graphite]);
        // Made blue from now on, it stays so.
        profiles.first.tint = Tint::Blue;
        let mut back: Profiles = serde_json::from_str(&serde_json::to_string(&profiles).unwrap()).unwrap();
        back.sanitize();
        assert_eq!(back.first.tint, Tint::Blue);
        for name in ["Blue", "Purple", "Pink", "Red", "Orange", "Yellow", "Green", "Graphite"] {
            assert!(serde_json::from_str::<Tint>(&format!("\"{name}\"")).is_ok(), "{name}");
        }
    }

    #[test]
    fn every_symbol_and_colour_can_be_chosen() {
        for (n, symbol) in Symbol::ALL.iter().enumerate() {
            assert!(!Symbol::ALL[..n].contains(symbol), "{symbol:?} twice");
        }
        assert_eq!(Tint::ALL.iter().filter(|tint| tint.argb().is_none()).count(), 1);
        assert_eq!(Tint::ALL.iter().filter(|tint| tint.is_deep()).count(), 6);
        for (n, tint) in Tint::ALL.iter().enumerate() {
            assert!(!Tint::ALL[..n].iter().any(|other| other.argb() == tint.argb()), "{tint:?} twice");
        }
    }

    #[test]
    fn the_first_profile_has_a_page_of_its_own_once_it_has_a_colour() {
        let mut profiles = Profiles::default();
        let id = profiles.add("Escola", Symbol::Study, Tint::None, false).unwrap();
        assert_eq!(profiles.first.start_look(), None);
        assert_eq!(profiles.get(&id).unwrap().start_look(), Some((Tint::None, Symbol::Study)));
        profiles.first.tint = Tint::Pink;
        assert_eq!(profiles.first.start_look(), Some((Tint::Pink, Symbol::Person)));
        profiles.first.plain_start = true;
        assert_eq!(profiles.first.start_look(), None);
    }

    #[test]
    fn an_id_is_never_given_twice() {
        let mut profiles = Profiles::default();
        let first = profiles.add("  Escola ", Symbol::Study, Tint::Green, false).unwrap();
        assert_eq!((first.as_str(), profiles.get(&first).unwrap().name.as_str()), ("p1", "Escola"));
        assert_eq!(profiles.remove(&first).unwrap().name, "Escola");
        let second = profiles.add("Trabalho", Symbol::Work, Tint::Blue, true).unwrap();
        assert_ne!(first, second, "what the one that went left is not the new one's");
        assert!(profiles.remove(FIRST).is_none(), "the first always stays");
        assert_eq!(profiles.gone, std::slice::from_ref(&first), "its files can go");
        assert!(profiles.add(" \n ", Symbol::Star, Tint::Red, false).is_none());
        let back: Profiles = serde_json::from_str(&serde_json::to_string(&profiles).unwrap()).unwrap();
        assert_eq!(back, profiles);
        for n in 0..MOST {
            profiles.add(&format!("{n}"), Symbol::Star, Tint::Red, false);
        }
        assert_eq!(profiles.others.len(), MOST);
    }

    #[test]
    fn a_file_gone_wrong_names_no_other_file() {
        let bad = r#"{"first":{"id":"p9","shares_favorites":true},"others":[
            {"id":"../x","name":"A"},{"id":"p2","name":"B"},{"id":"p2","name":"C"},{"id":"p07","name":"D"},{"id":"p3","name":"  "},{"id":"p5","name":"E\nF"}]}"#;
        let mut profiles: Profiles = serde_json::from_str(bad).unwrap();
        profiles.sanitize();
        let ids: Vec<&str> = profiles.all().map(|profile| profile.id.as_str()).collect();
        assert_eq!(ids, ["", "p2", "p5"]);
        assert_eq!(profiles.get("p5").unwrap().name, "E F");
        assert!(!profiles.first.shares_favorites);
        assert_eq!(profiles.add("G", Symbol::Star, Tint::Red, false).as_deref(), Some("p6"));
    }
}
