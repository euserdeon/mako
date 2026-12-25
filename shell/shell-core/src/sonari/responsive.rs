//! Responsive Design Mode: a page in a viewport of the size of another screen, with its pixels.
//! Sizes are in CSS pixels.

use serde::{Deserialize, Serialize};

/// What a viewport's side can be.
pub const LEAST: i32 = 50;
pub const MOST: i32 = 9999;
/// How near a size goes to that of a preset by itself.
const NEAR: i32 = 6;
/// The smallest a viewport is drawn: a window of any size shows something of it.
const LEAST_ZOOM: f32 = 0.05;

/// The screens a viewport takes the size of.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Preset {
    IPhoneSe,
    #[default]
    IPhone,
    IPhonePlus,
    IPhonePro,
    IPhoneProMax,
    IPadMini,
    IPad11,
    IPad13,
    /// The user's own.
    Custom,
}

impl Preset {
    pub const PHONES: [Self; 5] = [Self::IPhoneSe, Self::IPhone, Self::IPhonePlus, Self::IPhonePro, Self::IPhoneProMax];
    pub const TABLETS: [Self; 3] = [Self::IPadMini, Self::IPad11, Self::IPad13];

    fn screens() -> impl Iterator<Item = Self> {
        Self::PHONES.into_iter().chain(Self::TABLETS)
    }

    /// Whose size it is, by the name it is sold under, with its inches where the name is of more than
    /// one. None for the user's own.
    pub fn device(self) -> Option<(&'static str, Option<u8>)> {
        Some(match self {
            Self::IPhoneSe => ("iPhone SE", None),
            Self::IPhone => ("iPhone", None),
            Self::IPhonePlus => ("iPhone Plus", None),
            Self::IPhonePro => ("iPhone Pro", None),
            Self::IPhoneProMax => ("iPhone Pro Max", None),
            Self::IPadMini => ("iPad mini", None),
            Self::IPad11 => ("iPad", Some(11)),
            Self::IPad13 => ("iPad", Some(13)),
            Self::Custom => return None,
        })
    }

    /// Its size, upright, and how many pixels of the screen go to one of its own.
    fn screen(self) -> Option<((i32, i32), u8)> {
        Some(match self {
            Self::IPhoneSe => ((375, 667), 2),
            Self::IPhone => ((393, 852), 3),
            Self::IPhonePlus => ((430, 932), 3),
            Self::IPhonePro => ((402, 874), 3),
            Self::IPhoneProMax => ((440, 956), 3),
            Self::IPadMini => ((744, 1133), 2),
            Self::IPad11 => ((834, 1210), 2),
            Self::IPad13 => ((1032, 1376), 2),
            Self::Custom => return None,
        })
    }

    pub fn size(self) -> Option<(i32, i32)> {
        self.screen().map(|(size, _)| size)
    }
}

/// How a size being dragged goes to those of the presets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Snap {
    /// When it is near one.
    #[default]
    Near,
    /// To them and to no other.
    Only,
    Never,
}

/// What a viewport is dragged by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Handle {
    Left,
    Right,
    Bottom,
    BottomLeft,
    BottomRight,
}

impl Handle {
    pub const ALL: [Self; 5] = [Self::BottomLeft, Self::BottomRight, Self::Left, Self::Right, Self::Bottom];

    /// Which way each side of the viewport grows as the pointer goes right and down.
    fn pulls(self) -> (i32, i32) {
        match self {
            Self::Left => (-1, 0),
            Self::Right => (1, 0),
            Self::Bottom => (0, 1),
            Self::BottomLeft => (-1, 1),
            Self::BottomRight => (1, 1),
        }
    }
}

/// The viewport of a page, and what is remembered for the next one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Viewport {
    pub preset: Preset,
    /// On its side.
    pub rotated: bool,
    /// The pixels of the screen to one of the page's.
    pub ratio: u8,
    /// The user's own size, as it was left.
    pub custom: (i32, i32),
}

impl Default for Viewport {
    fn default() -> Self {
        Self { preset: Preset::IPhone, rotated: false, ratio: 3, custom: (800, 600) }
    }
}

impl Viewport {
    pub const RATIOS: [u8; 3] = [1, 2, 3];

    /// As it can be used, whatever was on the disk.
    pub fn sound(self) -> Self {
        let side = |v: i32| v.clamp(LEAST, MOST);
        Self { ratio: self.ratio.clamp(1, 3), custom: (side(self.custom.0), side(self.custom.1)), ..self }
    }

    pub fn size(&self) -> (i32, i32) {
        match self.preset.size() {
            Some((width, height)) if self.rotated => (height, width),
            Some(size) => size,
            None => self.custom,
        }
    }

    /// Takes the size and the pixels of `preset`, upright.
    pub fn choose(&mut self, preset: Preset) {
        self.preset = preset;
        self.rotated = false;
        if let Some((_, ratio)) = preset.screen() {
            self.ratio = ratio;
        }
    }

    pub fn rotate(&mut self) {
        if self.preset == Preset::Custom {
            self.custom = (self.custom.1, self.custom.0);
        } else {
            self.rotated = !self.rotated;
        }
    }

    /// Takes a size: that of a screen when it is one, else the user's own, which is kept.
    pub fn set_size(&mut self, (width, height): (i32, i32)) {
        let size = (width.clamp(LEAST, MOST), height.clamp(LEAST, MOST));
        if size == self.size() {
            return;
        }
        let known = Preset::screens().find_map(|preset| {
            let (width, height) = preset.size()?;
            if size == (width, height) {
                Some((preset, false))
            } else {
                (size == (height, width)).then_some((preset, true))
            }
        });
        match known {
            Some((preset, rotated)) => (self.preset, self.rotated) = (preset, rotated),
            None => (self.preset, self.rotated, self.custom) = (Preset::Custom, false, size),
        }
    }

    /// Its size once `handle` was dragged by `moved`, from a viewport of `from` drawn at `zoom`.
    /// It stays in the middle: a side goes twice as far as the pointer.
    pub fn dragged(from: (i32, i32), handle: Handle, moved: (f32, f32), zoom: f32, snap: Snap) -> (i32, i32) {
        let (across, down) = handle.pulls();
        let grown = |from: i32, pull: i32, moved: f32| (from as f32 + pull as f32 * moved / zoom.max(LEAST_ZOOM)).round() as i32;
        let lying = from.0 > from.1;
        let sides = |wide: bool| Preset::screens().filter_map(Preset::size).map(move |(short, long)| if wide == lying { long } else { short });
        let width = if across == 0 { from.0 } else { snapped(grown(from.0, across, moved.0 * 2.0), sides(true), snap) };
        let height = if down == 0 { from.1 } else { snapped(grown(from.1, down, moved.1), sides(false), snap) };
        (width.clamp(LEAST, MOST), height.clamp(LEAST, MOST))
    }

    /// How large it is drawn in a room of `room`: as it is, or less for all of it to fit.
    pub fn zoom(&self, room: (f32, f32)) -> f32 {
        let (width, height) = self.size();
        (room.0 / width as f32).min(room.1 / height as f32).clamp(LEAST_ZOOM, 1.0)
    }
}

fn snapped(side: i32, to: impl Iterator<Item = i32>, snap: Snap) -> i32 {
    if snap == Snap::Never {
        return side;
    }
    to.min_by_key(|known| (known - side).abs()).filter(|known| snap == Snap::Only || (known - side).abs() <= NEAR).unwrap_or(side)
}

/// A side of the viewport as it was typed, when it can be one.
pub fn side(typed: &str) -> Option<i32> {
    typed.trim().parse().ok().filter(|side| (LEAST..=MOST).contains(side))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_lends_its_size_and_pixels() {
        let mut view = Viewport::default();
        assert_eq!((view.size(), view.ratio), ((393, 852), 3));
        view.choose(Preset::IPadMini);
        assert_eq!((view.size(), view.ratio), ((744, 1133), 2));
        view.rotate();
        assert_eq!(view.size(), (1133, 744));
        view.choose(Preset::IPhoneSe);
        assert_eq!((view.size(), view.rotated), ((375, 667), false));
        view.choose(Preset::Custom);
        assert_eq!((view.size(), view.ratio), ((800, 600), 2));
        view.rotate();
        assert_eq!((view.size(), view.rotated), ((600, 800), false));
    }

    #[test]
    fn a_size_is_the_users_own_unless_a_screen_has_it() {
        let mut view = Viewport::default();
        view.set_size((500, 700));
        assert_eq!((view.preset, view.custom), (Preset::Custom, (500, 700)));
        view.set_size((874, 402));
        assert_eq!((view.preset, view.rotated, view.custom), (Preset::IPhonePro, true, (500, 700)));
        view.set_size((1, 1_000_000));
        assert_eq!(view.size(), (LEAST, MOST));
    }

    #[test]
    fn dragging_follows_the_pointer() {
        let from = (500, 700);
        let to = |handle, moved, zoom| Viewport::dragged(from, handle, moved, zoom, Snap::Never);
        assert_eq!(to(Handle::Right, (10.0, 40.0), 1.0), (520, 700));
        assert_eq!(to(Handle::Left, (10.0, 40.0), 1.0), (480, 700));
        assert_eq!(to(Handle::Bottom, (10.0, 40.0), 0.5), (500, 780));
        assert_eq!(to(Handle::BottomLeft, (-10.0, -40.0), 1.0), (520, 660));
        assert_eq!(to(Handle::BottomRight, (-4000.0, -4000.0), 1.0), (LEAST, LEAST));
    }

    #[test]
    fn it_goes_to_the_sizes_of_the_screens() {
        let to = |from, x, snap| Viewport::dragged(from, Handle::Right, (x, 0.0), 1.0, snap).0;
        assert_eq!(to((500, 700), -32.0, Snap::Near), 440);
        assert_eq!(to((500, 700), -32.0, Snap::Never), 436);
        assert_eq!(to((500, 700), 20.0, Snap::Near), 540);
        assert_eq!(to((500, 700), 20.0, Snap::Only), 440);
        // On its side, the long sides are across.
        assert_eq!(to((900, 400), -12.0, Snap::Near), 874);
    }

    #[test]
    fn it_is_drawn_smaller_to_fit() {
        let view = Viewport { preset: Preset::Custom, custom: (1000, 500), ..Viewport::default() };
        assert_eq!(view.zoom((2000.0, 2000.0)), 1.0);
        assert_eq!(view.zoom((500.0, 2000.0)), 0.5);
        assert_eq!(view.zoom((2000.0, 100.0)), 0.2);
        assert_eq!(view.zoom((-10.0, 100.0)), LEAST_ZOOM);
    }

    #[test]
    fn what_is_typed_is_a_side_or_nothing() {
        assert_eq!([side("390"), side(" 1024 "), side("49"), side("10000"), side(""), side("3x")], [Some(390), Some(1024), None, None, None, None]);
        let odd = Viewport { ratio: 0, custom: (0, 90_000), ..Viewport::default() }.sound();
        assert_eq!((odd.ratio, odd.custom), (1, (LEAST, MOST)));
    }
}
