//! Translates Win32 virtual keys and modifiers into platform-agnostic `mako-ui` input types.

use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

use mako_ui::widgets::state::{Key, Modifiers};

use crate::app_window::{WinModifiers, vk};

/// Whether the user has disabled client-area animations in Windows Accessibility settings
/// (`Settings -> Accessibility -> Visual effects`).
/// The character `unit` of a `WM_CHAR` ends, or nothing yet: an emoji comes in two halves, the first
/// of which waits in `half`.
pub(crate) fn whole_character(half: &mut u16, unit: u32) -> Option<char> {
    let first = u32::from(std::mem::take(half));
    match unit {
        0xD800..=0xDBFF => {
            *half = unit as u16;
            None
        }
        0xDC00..=0xDFFF if first != 0 => {
            char::from_u32(0x1_0000 + ((first - 0xD800) << 10) + (unit - 0xDC00))
        }
        _ => char::from_u32(unit),
    }
}

pub fn system_prefers_reduced_motion() -> bool {
    let mut animates = windows::core::BOOL(1);
    // SAFETY: Queries a single `BOOL` flag from Win32 `SystemParametersInfoW`.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut animates).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    ok.is_ok() && !animates.as_bool()
}

const KEY_A: u16 = b'A' as u16;
const KEY_C: u16 = b'C' as u16;
const KEY_V: u16 = b'V' as u16;
const KEY_X: u16 = b'X' as u16;

#[inline]
pub(crate) fn to_ui_modifiers(mods: WinModifiers) -> Modifiers {
    Modifiers {
        ctrl: mods.ctrl,
        shift: mods.shift,
        alt: mods.alt,
    }
}

#[inline]
pub(crate) fn to_ui_key(key: u16) -> Key {
    match key {
        vk::LEFT => Key::Left,
        vk::RIGHT => Key::Right,
        vk::UP => Key::Up,
        vk::DOWN => Key::Down,
        vk::HOME => Key::Home,
        vk::END => Key::End,
        vk::PAGE_UP => Key::PageUp,
        vk::PAGE_DOWN => Key::PageDown,
        vk::BACKSPACE => Key::Backspace,
        vk::DELETE => Key::Delete,
        vk::ENTER => Key::Enter,
        vk::SPACE => Key::Space,
        vk::ESCAPE => Key::Escape,
        vk::TAB => Key::Tab,
        KEY_A => Key::A,
        KEY_C => Key::C,
        KEY_V => Key::V,
        KEY_X => Key::X,
        _ => Key::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::whole_character;

    #[test]
    fn a_character_typed_in_two_halves_arrives_whole() {
        let mut half = 0;
        let typed = "a\u{1F480}\u{E9}\u{1F44D}\u{1F3FD}!";
        let heard: String = typed
            .encode_utf16()
            .filter_map(|unit| whole_character(&mut half, unit.into()))
            .collect();
        assert_eq!(heard, typed);
        // A half on its own is nothing, and what comes after it is not lost.
        let alone = [0xD83D, u32::from(b'a'), 0xDC80, u32::from(b'b')];
        let heard: String = alone
            .into_iter()
            .filter_map(|unit| whole_character(&mut half, unit))
            .collect();
        assert_eq!(heard, "ab");
    }
}
