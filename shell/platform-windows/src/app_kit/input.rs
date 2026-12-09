//! Translates Win32 virtual keys and modifiers into platform-agnostic `mako-ui` input types.

use mako_ui::widgets::state::{Key, Modifiers};

use crate::app_window::{WinModifiers, vk};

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
