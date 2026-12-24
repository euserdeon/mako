//! Keys pressed together, as a menu writes them: `Ctrl+Shift+T`.

/// A key with those held down with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyCombo {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: Key,
}

/// A key: by what it types, as where that is on the keyboard differs by country, or by its place
/// for those that type nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// A letter, a digit or a sign.
    Types(char),
    /// F1 to F24.
    F(u8),
    Up,
    Down,
    Left,
    Right,
    Home,
    PageUp,
    PageDown,
    Delete,
    Escape,
    Tab,
}

impl KeyCombo {
    /// The keys `text` names, or `None` for what is not such a name.
    pub fn parse(text: &str) -> Option<Self> {
        let mut combo = Self { ctrl: false, shift: false, alt: false, key: Key::Tab };
        let mut rest = text;
        loop {
            let (name, after) = match rest.split_once('+') {
                // The key itself may be the plus: "Ctrl++".
                Some((name, after)) if !name.is_empty() && !after.is_empty() => (name, after),
                _ => break,
            };
            match name {
                "Ctrl" => combo.ctrl = true,
                "Shift" => combo.shift = true,
                "Alt" => combo.alt = true,
                _ => return None,
            }
            rest = after;
        }
        combo.key = match rest {
            "Up" => Key::Up,
            "Down" => Key::Down,
            "Left" => Key::Left,
            "Right" => Key::Right,
            "Home" => Key::Home,
            "PageUp" => Key::PageUp,
            "PageDown" => Key::PageDown,
            "Del" => Key::Delete,
            "Esc" => Key::Escape,
            "Tab" => Key::Tab,
            _ => {
                let mut chars = rest.chars();
                match (chars.next()?, chars.as_str()) {
                    (sign, "") => Key::Types(sign.to_ascii_uppercase()),
                    ('F', number) => Key::F(number.parse().ok().filter(|n| (1..=24).contains(n))?),
                    _ => return None,
                }
            }
        };
        Some(combo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_read_as_menus_write_them() {
        let read = |text| {
            let keys = KeyCombo::parse(text)?;
            Some((keys.ctrl, keys.shift, keys.alt, keys.key))
        };
        assert_eq!(read("Ctrl+T"), Some((true, false, false, Key::Types('T'))));
        assert_eq!(read("Ctrl+Shift+Del"), Some((true, true, false, Key::Delete)));
        assert_eq!(read("Alt+Shift+0"), Some((false, true, true, Key::Types('0'))));
        assert_eq!(read("Ctrl++"), Some((true, false, false, Key::Types('+'))));
        assert_eq!(read("Ctrl+-"), Some((true, false, false, Key::Types('-'))));
        assert_eq!(read("Ctrl+,"), Some((true, false, false, Key::Types(','))));
        assert_eq!(read("F11"), Some((false, false, false, Key::F(11))));
        assert_eq!(read("F"), Some((false, false, false, Key::Types('F'))));
        for not_keys in ["", "Ctrl+", "Meta+K", "F40", "Ctrl+Space bar"] {
            assert_eq!(read(not_keys), None, "{not_keys}");
        }
    }
}
