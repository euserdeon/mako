//! Where the Web Inspector goes: along a side of the page it is about, or in a window of its own.
//! Sizes are in CSS pixels; those it opens with, and the least of each, are WebKit's.

use serde::{Deserialize, Serialize};

const LEAST_HEIGHT: i32 = 250;
const LEAST_WIDTH: i32 = 500;
/// What it leaves of the page beside it.
const PAGE_WIDTH: i32 = 320;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum InspectorSide {
    #[default]
    Bottom,
    Right,
    Left,
    /// In a window of its own.
    Window,
}

impl InspectorSide {
    pub const ALL: [Self; 4] = [Self::Bottom, Self::Right, Self::Left, Self::Window];

    /// What the inspector calls it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Bottom => "bottom",
            Self::Right => "right",
            Self::Left => "left",
            Self::Window => "undocked",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|side| side.name() == name)
    }

    /// Whether a page of this size has room for the inspector on this side.
    pub fn fits(self, width: i32, height: i32) -> bool {
        match self {
            Self::Bottom => height * 3 / 4 >= LEAST_HEIGHT,
            Self::Right | Self::Left => width >= LEAST_WIDTH + PAGE_WIDTH,
            Self::Window => true,
        }
    }
}

/// How the inspector was left, for the next one to open so.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InspectorPlace {
    pub side: InspectorSide,
    /// Below the page, and beside it.
    pub height: i32,
    pub width: i32,
    /// Its own window: left, top, width and height on the desktop, in pixels.
    pub window: Option<[i32; 4]>,
}

impl Default for InspectorPlace {
    fn default() -> Self {
        Self { side: InspectorSide::Bottom, height: 300, width: 750, window: None }
    }
}

impl InspectorPlace {
    /// How much of a page of `width` by `height` it takes on `side`: across for a side, up from the
    /// bottom. A page keeps a quarter of its height, or [`PAGE_WIDTH`], whatever is asked.
    pub fn takes(&self, side: InspectorSide, width: i32, height: i32) -> i32 {
        match side {
            InspectorSide::Bottom => self.height.max(LEAST_HEIGHT).min(height * 3 / 4).max(0),
            InspectorSide::Right | InspectorSide::Left => self.width.max(LEAST_WIDTH).min(width - PAGE_WIDTH).max(0),
            InspectorSide::Window => 0,
        }
    }

    /// The side it opens on by a page of `width` by `height`: where it was left, or a window of its
    /// own when there is no room for it there.
    pub fn opens(&self, width: i32, height: i32) -> InspectorSide {
        if self.side.fits(width, height) { self.side } else { InspectorSide::Window }
    }

    /// It was dragged to `size` on `side`.
    pub fn sized(&mut self, side: InspectorSide, size: i32) {
        match side {
            InspectorSide::Bottom => self.height = size.max(LEAST_HEIGHT),
            InspectorSide::Right | InspectorSide::Left => self.width = size.max(LEAST_WIDTH),
            InspectorSide::Window => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_leaves_the_page_some_room() {
        let mut place = InspectorPlace::default();
        assert_eq!(place.takes(InspectorSide::Bottom, 1200, 800), 300);
        assert_eq!(place.takes(InspectorSide::Right, 1200, 800), 750);
        place.sized(InspectorSide::Bottom, 4000);
        place.sized(InspectorSide::Left, 4000);
        assert_eq!((place.takes(InspectorSide::Bottom, 1200, 800), place.takes(InspectorSide::Left, 1200, 800)), (600, 880));
        place.sized(InspectorSide::Bottom, 10);
        place.sized(InspectorSide::Right, 10);
        assert_eq!((place.height, place.width), (LEAST_HEIGHT, LEAST_WIDTH));
        assert_eq!(place.takes(InspectorSide::Window, 1200, 800), 0);
        // A page smaller than what it leaves.
        assert_eq!(place.takes(InspectorSide::Right, 200, 800), 0);
    }

    #[test]
    fn it_opens_apart_where_it_has_no_room() {
        let place = InspectorPlace { side: InspectorSide::Right, ..InspectorPlace::default() };
        assert_eq!(place.opens(1200, 300), InspectorSide::Right);
        assert_eq!(place.opens(700, 900), InspectorSide::Window);
        assert_eq!(InspectorPlace::default().opens(1200, 300), InspectorSide::Window);
    }

    #[test]
    fn its_sides_have_names() {
        for side in InspectorSide::ALL {
            assert_eq!(InspectorSide::from_name(side.name()), Some(side));
        }
        assert_eq!(InspectorSide::from_name("top"), None);
    }

    /// What `text` has to be filled in with, in no order: a language may turn it around.
    fn marks(text: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for piece in text.replace("%%", "").split('%').skip(1) {
            let piece = piece.split_once('$').filter(|(place, _)| place.bytes().all(|b| b.is_ascii_digit())).map_or(piece, |(_, rest)| rest);
            // "% Progress" is only a sign.
            if let Some(end) = piece.find(|c: char| c.is_ascii_alphabetic()).filter(|end| piece[..*end].bytes().all(|b| b.is_ascii_digit() || b == b'.')) {
                out.push(piece[..=end].to_string());
            }
        }
        out.sort();
        out
    }

    #[test]
    fn it_says_the_same_in_every_language() {
        type Words = std::collections::BTreeMap<String, String>;
        let read = |json: &str| serde_json::from_str::<Words>(json).unwrap();
        let english = read(include_str!("../i18n/inspector/en_us.json"));
        assert!(english.len() > 1700);
        for (name, json) in [
            ("de_de", include_str!("../i18n/inspector/de_de.json")),
            ("es_es", include_str!("../i18n/inspector/es_es.json")),
            ("fr_fr", include_str!("../i18n/inspector/fr_fr.json")),
            ("it_it", include_str!("../i18n/inspector/it_it.json")),
            ("pt_br", include_str!("../i18n/inspector/pt_br.json")),
        ] {
            let words = read(json);
            assert!(words.keys().eq(english.keys()), "{name}");
            for (key, text) in &words {
                assert!(!text.trim().is_empty() || english[key].trim().is_empty(), "{name}: {key}");
                assert_eq!(marks(text), marks(&english[key]), "{name}: {key}");
            }
        }
        assert_eq!(marks("%2$s of %1$d, %.2f%%"), [".2f", "d", "s"]);
    }
}
