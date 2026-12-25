//! Sonari's Reader: its papers, its letters and its own zoom, with the values Safari 26 has them
//! at. The page's side is `reader.js`, which dresses the article as [`ReaderSettings::look`] says.

use serde::{Deserialize, Serialize};

/// The paper an article is read on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReaderTheme {
    #[default]
    White,
    Sepia,
    Gray,
    Night,
}

impl ReaderTheme {
    pub const ALL: [Self; 4] = [Self::White, Self::Sepia, Self::Gray, Self::Night];

    /// What `reader.js` calls it.
    pub fn name(self) -> &'static str {
        match self {
            Self::White => "white",
            Self::Sepia => "sepia",
            Self::Gray => "gray",
            Self::Night => "night",
        }
    }

    /// What is beside the paper, which the toolbar takes the colour of.
    pub fn back(self) -> [u8; 3] {
        match self {
            Self::White => [230, 230, 230],
            Self::Sepia => [224, 216, 200],
            Self::Gray => [50, 50, 51],
            Self::Night => [0, 0, 0],
        }
    }

    pub fn paper(self) -> [u8; 3] {
        match self {
            Self::White => [255, 255, 255],
            Self::Sepia => [248, 241, 227],
            Self::Gray => [74, 74, 77],
            Self::Night => [18, 18, 18],
        }
    }

    pub fn dark(self) -> bool {
        matches!(self, Self::Gray | Self::Night)
    }
}

/// The letters: Safari's nine where Windows has them too, and those of Windows nearest to the rest.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReaderFont {
    Cambria,
    Candara,
    Constantia,
    Corbel,
    Georgia,
    /// Mako's own, which goes to the page with the Reader. The settings keep it under the name of
    /// the one whose place it took: to a Sonari from before, sharing them, another name is a file
    /// it cannot read, and it would begin all of them anew.
    #[default]
    #[serde(rename = "SegoeUi")]
    Mako,
    Palatino,
    Sitka,
    TimesNewRoman,
}

impl ReaderFont {
    pub const ALL: [Self; 9] = [
        Self::Cambria,
        Self::Candara,
        Self::Constantia,
        Self::Corbel,
        Self::Georgia,
        Self::Mako,
        Self::Palatino,
        Self::Sitka,
        Self::TimesNewRoman,
    ];

    /// The name it goes by, which is also its family's.
    pub fn name(self) -> &'static str {
        match self {
            Self::Cambria => "Cambria",
            Self::Candara => "Candara",
            Self::Constantia => "Constantia",
            Self::Corbel => "Corbel",
            Self::Georgia => "Georgia",
            Self::Mako => "Mako iPanema",
            Self::Palatino => "Palatino Linotype",
            Self::Sitka => "Sitka",
            Self::TimesNewRoman => "Times New Roman",
        }
    }

    fn face(self) -> String {
        match self {
            Self::Mako => format!("\"{}\", \"Segoe UI\", sans-serif", self.name()),
            Self::Sitka => "\"Sitka Text\", Sitka, Georgia, serif".to_string(),
            Self::Candara | Self::Corbel => format!("{}, \"Segoe UI\", sans-serif", self.name()),
            _ => format!("\"{}\", Georgia, serif", self.name()),
        }
    }

    /// How wide the sheet is, in the letters' own size: Safari counts it in their x's.
    fn wide(self) -> &'static str {
        match self {
            Self::Mako => "43.76em",
            Self::Georgia => "94ex",
            Self::TimesNewRoman | Self::Palatino => "97ex",
            _ => "44.5em",
        }
    }
}

/// The Reader's zoom: how much, the letters' size, and the height of a line.
pub const READER_ZOOM: [(u16, f32, f32); 11] = [
    (50, 15.0, 25.0),
    (75, 16.0, 26.0),
    (85, 17.0, 27.0),
    (100, 18.0, 29.0),
    (115, 19.0, 30.5),
    (125, 20.0, 31.0),
    (150, 21.0, 32.0),
    (175, 23.0, 33.0),
    (200, 26.0, 38.0),
    (250, 28.0, 39.0),
    (300, 37.0, 51.0),
];

/// How the person reads: one paper for the light appearance and one for the dark, as Safari keeps
/// them, and the letters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReaderSettings {
    pub light: ReaderTheme,
    pub dark: ReaderTheme,
    pub font: ReaderFont,
    /// One of [`READER_ZOOM`]'s, in hundredths.
    pub zoom: u16,
    /// Pages that can be read open in it by themselves, on sites not set otherwise.
    pub always: bool,
}

impl Default for ReaderSettings {
    fn default() -> Self {
        Self { light: ReaderTheme::White, dark: ReaderTheme::Gray, font: ReaderFont::Mako, zoom: 100, always: false }
    }
}

/// Where the Reader shows: what it needs to know besides how the person reads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReaderPlace {
    /// The window's height, in the page's pixels before its zoom.
    pub window: f32,
    /// The page's zoom, which the Reader does not take.
    pub page_zoom: f64,
    /// Nothing moves: the person asked for less motion.
    pub still: bool,
}

impl ReaderSettings {
    pub fn sanitize(&mut self) {
        self.zoom = READER_ZOOM[self.step()].0;
    }

    pub fn theme(&self, dark: bool) -> ReaderTheme {
        if dark { self.dark } else { self.light }
    }

    pub fn set_theme(&mut self, dark: bool, theme: ReaderTheme) {
        *(if dark { &mut self.dark } else { &mut self.light }) = theme;
    }

    /// Which of the steps the zoom is at: the nearest.
    fn step(&self) -> usize {
        let far = |n: &usize| READER_ZOOM[*n].0.abs_diff(self.zoom);
        (0..READER_ZOOM.len()).min_by_key(far).unwrap_or(3)
    }

    /// Whether the zoom can go up, or down, from here.
    pub fn can_zoom(&self, up: bool) -> bool {
        if up { self.step() + 1 < READER_ZOOM.len() } else { self.step() > 0 }
    }

    pub fn zoom_step(&mut self, up: bool) {
        let step = self.step();
        let next = if up { (step + 1).min(READER_ZOOM.len() - 1) } else { step.saturating_sub(1) };
        self.zoom = READER_ZOOM[next].0;
    }

    /// What `reader.js` is told: the paper, the letters, their size and the sheet's.
    pub fn look(&self, dark: bool, place: ReaderPlace) -> String {
        let (_, size, line) = READER_ZOOM[self.step()];
        let zoom = if place.page_zoom.is_finite() && place.page_zoom > 0.0 { place.page_zoom } else { 1.0 };
        serde_json::json!({
            "theme": self.theme(dark).name(),
            "face": self.font.face(),
            "wide": self.font.wide(),
            "size": size,
            "line": line,
            "window": place.window.max(1.0).round(),
            "page": zoom,
            "still": place.still,
        })
        .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLACE: ReaderPlace = ReaderPlace { window: 768.0, page_zoom: 1.0, still: false };

    #[test]
    fn the_zoom_walks_its_steps_and_stops_at_the_ends() {
        let mut set = ReaderSettings::default();
        assert!(set.can_zoom(true) && set.can_zoom(false));
        set.zoom_step(true);
        assert_eq!(set.zoom, 115);
        for _ in 0..20 {
            set.zoom_step(true);
        }
        assert_eq!(set.zoom, 300);
        assert!(!set.can_zoom(true) && set.can_zoom(false));
        for _ in 0..20 {
            set.zoom_step(false);
        }
        assert_eq!(set.zoom, 50);
        assert!(!set.can_zoom(false));
        assert!(READER_ZOOM.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 < w[1].1 && w[0].2 < w[1].2));
    }

    #[test]
    fn nonsense_from_a_file_becomes_the_nearest_step() {
        for (was, now) in [(0, 50), (101, 100), (9999, 300)] {
            let mut set = ReaderSettings { zoom: was, ..Default::default() };
            set.sanitize();
            assert_eq!(set.zoom, now);
        }
    }

    #[test]
    fn each_appearance_keeps_its_own_paper() {
        let mut set = ReaderSettings::default();
        assert_eq!((set.theme(false), set.theme(true)), (ReaderTheme::White, ReaderTheme::Gray));
        set.set_theme(true, ReaderTheme::Night);
        set.set_theme(false, ReaderTheme::Sepia);
        assert_eq!((set.theme(false), set.theme(true)), (ReaderTheme::Sepia, ReaderTheme::Night));
    }

    #[test]
    fn it_is_kept_and_an_older_file_still_loads() {
        let set = ReaderSettings { font: ReaderFont::Georgia, zoom: 150, always: true, light: ReaderTheme::Sepia, dark: ReaderTheme::Night };
        let text = serde_json::to_string(&set).unwrap();
        assert_eq!(serde_json::from_str::<ReaderSettings>(&text).unwrap(), set);
        assert_eq!(serde_json::from_str::<ReaderSettings>("{}").unwrap(), ReaderSettings::default());
        // Mako's letters take the place of Windows', and an older Sonari can still read the file.
        let was: ReaderSettings = serde_json::from_str(r#"{"font":"SegoeUi"}"#).unwrap();
        assert_eq!(was.font, ReaderFont::Mako);
        assert!(serde_json::to_string(&was).unwrap().contains(r#""font":"SegoeUi""#));
    }

    #[test]
    fn the_page_is_told_everything_it_dresses_with() {
        let look: serde_json::Value = serde_json::from_str(&ReaderSettings::default().look(false, PLACE)).unwrap();
        assert_eq!(look["theme"], "white");
        assert_eq!((look["size"].as_f64(), look["line"].as_f64()), (Some(18.0), Some(29.0)));
        assert_eq!((look["window"].as_f64(), look["page"].as_f64()), (Some(768.0), Some(1.0)));
        assert!(look["face"].as_str().unwrap().starts_with("\"Mako iPanema\""));
        let odd = ReaderPlace { window: 0.0, page_zoom: f64::NAN, still: true };
        let look: serde_json::Value = serde_json::from_str(&ReaderSettings::default().look(true, odd)).unwrap();
        assert_eq!((look["theme"].as_str(), look["page"].as_f64(), look["still"].as_bool()), (Some("gray"), Some(1.0), Some(true)));
        for font in ReaderFont::ALL {
            let set = ReaderSettings { font, ..Default::default() };
            assert!(set.look(false, PLACE).contains(font.name()), "{font:?} is asked for by its name");
        }
    }
}
