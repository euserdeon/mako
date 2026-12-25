//! The darker dark look (Settings, Appearance): every dark surface nearly black, each still as much
//! apart from the others as it was. Words, signs and colours stay as they are, and so do the
//! colours of profiles.

use mako_ui::tokens::ThemeTokens;

/// What a surface as dark as black keeps of its own light, and from how light on it keeps all.
const KEPT: f32 = 0.3;
const WHOLE: f32 = 160.0;
/// How much less of what is behind a dark sheet of glass shows through it.
const FULLER: f32 = 0.4;
/// The tone its true glass has at the least: with the usual one, what is behind lights it up.
const TONE: f32 = 0.60;

#[cfg(not(test))]
mod flag {
    use std::sync::atomic::{AtomicBool, Ordering};

    /// The windows share one Sonari, and one set of settings.
    static ON: AtomicBool = AtomicBool::new(false);

    pub fn get() -> bool {
        ON.load(Ordering::Relaxed)
    }

    pub fn set(on: bool) {
        ON.store(on, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod flag {
    use std::cell::Cell;

    thread_local! {
        /// Of a test alone: others draw at the same time.
        static ON: Cell<bool> = const { Cell::new(false) };
    }

    pub fn get() -> bool {
        ON.get()
    }

    pub fn set(on: bool) {
        ON.set(on);
    }
}

pub(super) use flag::{get as on, set};

/// The surface `argb` of the dark look, darker when that was asked for.
pub(super) fn dusk(argb: u32) -> u32 {
    if on() { darker(argb) } else { argb }
}

/// The colour the toolbar takes from a page, on the `dark` look: a pale page would light it up.
pub(super) fn under(argb: u32, dark: bool) -> u32 {
    if dark { dusk(argb) } else { argb }
}

fn darker(argb: u32) -> u32 {
    let parts = [16u32, 8, 0].map(|shift| (argb >> shift) & 0xFF);
    let most = parts.into_iter().max().unwrap_or(0) as f32;
    let much = KEPT + (1.0 - KEPT) * (most / WHOLE).min(1.0);
    let [r, g, b] = parts.map(|part| (part as f32 * much).round() as u32);
    let alpha = argb >> 24;
    // Only what is a sheet of its own: a faint shade over another stays one.
    let alpha = if (0x80..0xFF).contains(&alpha) { alpha + ((255 - alpha) as f32 * FULLER).round() as u32 } else { alpha };
    alpha << 24 | r << 16 | g << 8 | b
}

/// `palette`, its surfaces darker when it is dark and that was asked for.
pub(super) fn dressed(mut palette: ThemeTokens) -> ThemeTokens {
    if !on() || !palette.dark {
        return palette;
    }
    for surface in [
        &mut palette.background,
        &mut palette.sidebar,
        &mut palette.panel,
        &mut palette.popup_tint,
        &mut palette.track_fill,
        &mut palette.segment,
        &mut palette.card,
        &mut palette.control,
        &mut palette.control_hover,
        &mut palette.control_pressed,
        &mut palette.separator,
        &mut palette.track,
        &mut palette.switch_off,
        &mut palette.switch_off_hover,
        &mut palette.search,
        &mut palette.search_top,
        &mut palette.row_alt,
        &mut palette.row_selected_unfocused,
    ] {
        *surface = darker(*surface);
    }
    palette
}

/// The tone of the menus' glass for one of `level`. Glass its owner made clear stays as clear.
pub(super) fn tone(level: f32, usual: f32) -> f32 {
    if on() && level >= usual { level.max(TONE) } else { level }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn light(argb: u32) -> u32 {
        (argb >> 8) & 0xFF
    }

    #[test]
    fn every_dark_surface_is_darker_and_none_changes_places_with_another() {
        let mut last = 0;
        for level in 1..=255u32 {
            let grey = 0xFF00_0000 | (level * 0x01_0101);
            let now = light(darker(grey));
            assert!(now <= level && now >= last, "{level} gives {now}, after {last}");
            last = now;
        }
        assert_eq!(darker(0xFF_1C1C1E), 0xFF_0C0C0D, "the window's own is nearly black");
        assert!(light(darker(0xFF_2A2A2C)) >= light(darker(0xFF_1C1C1E)) + 6, "a card stands out of it still");
        assert_eq!(darker(0xFF_FFFFFF), 0xFF_FFFFFF);
    }

    #[test]
    fn a_sheet_of_glass_lets_less_through_and_a_faint_shade_stays_one() {
        assert_eq!(darker(0xB8_26262A) >> 24, 0xD4);
        assert_eq!(darker(0x40_1C1C20) >> 24, 0x40);
    }

    #[test]
    fn it_is_there_only_when_asked_for_and_only_in_the_dark() {
        assert_eq!(dusk(0xFF_1C1C1E), 0xFF_1C1C1E);
        assert_eq!(dressed(ThemeTokens::dark()), ThemeTokens::dark());
        assert_eq!(tone(0.055, 0.055), 0.055);
        set(true);
        let (dark, plain) = (dressed(ThemeTokens::dark()), ThemeTokens::dark());
        assert!(light(dark.background) < 16 && light(dark.background) < light(dark.card) && light(dark.card) < light(dark.control));
        assert_eq!((dark.primary, dark.blue, dark.destructive, dark.knob), (plain.primary, plain.blue, plain.destructive, plain.knob));
        assert_eq!(dressed(ThemeTokens::light()), ThemeTokens::light());
        assert_eq!((under(0xFF_2D2D2D, false), light(under(0xFF_2D2D2D, true)) < 24), (0xFF_2D2D2D, true), "a white page's toolbar");
        assert_eq!((tone(0.055, 0.055), tone(0.6, 0.055), tone(0.0, 0.055)), (TONE, 0.6, 0.0));
        set(false);
    }
}
