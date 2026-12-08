//! Platform-agnostic input keys, modifiers, control states, and bounded page history.

use crate::widgets::chrome::NavButton;

/// Platform-agnostic modifier key flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// Platform-agnostic navigation & editing keys consumed by `mako-ui` widgets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Backspace,
    Delete,
    Enter,
    Space,
    Escape,
    Tab,
    A,
    C,
    V,
    X,
    Other,
}

/// Common interactive visual state flags shared by Golden Gate widgets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ControlState {
    pub hovered: bool,
    pub pressed: bool,
    pub selected: bool,
    pub focused: bool,
    pub disabled: bool,
    pub dimmed: bool,
}

/// Bounded Back/Forward page history stack (restoring each visited page's scroll offset).
#[derive(Clone, Debug, PartialEq)]
pub struct PageHistory<P> {
    back: Vec<P>,
    forward: Vec<P>,
    limit: usize,
}

impl<P> Default for PageHistory<P> {
    fn default() -> Self {
        Self::new(64)
    }
}

impl<P> PageHistory<P> {
    pub const DEFAULT_LIMIT: usize = 64;

    pub fn new(limit: usize) -> Self {
        Self {
            back: Vec::new(),
            forward: Vec::new(),
            limit: limit.max(1),
        }
    }

    pub fn can_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn can(&self, direction: NavButton) -> bool {
        match direction {
            NavButton::Back => self.can_back(),
            NavButton::Forward => self.can_forward(),
        }
    }

    pub fn back_len(&self) -> usize {
        self.back.len()
    }

    /// Records the page being left and clears any Forward history.
    pub fn visit(&mut self, leaving: P) {
        self.forward.clear();
        if self.back.len() >= self.limit {
            self.back.remove(0);
        }
        self.back.push(leaving);
    }

    /// Moves Back or Forward, storing `current` on the opposite stack.
    pub fn step(&mut self, direction: NavButton, current: P) -> Option<P> {
        let (from, to) = match direction {
            NavButton::Back => (&mut self.back, &mut self.forward),
            NavButton::Forward => (&mut self.forward, &mut self.back),
        };
        let target = from.pop()?;
        if to.len() >= self.limit {
            to.remove(0);
        }
        to.push(current);
        Some(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_history_navigates_and_clears_forward_on_new_visit() {
        let mut h = PageHistory::new(4);
        assert!(!h.can_back());
        assert!(!h.can_forward());

        h.visit(("a", 10.0));
        h.visit(("b", 20.0));
        assert!(h.can_back());
        assert_eq!(h.step(NavButton::Back, ("c", 30.0)), Some(("b", 20.0)));
        assert!(h.can_forward());
        assert_eq!(h.step(NavButton::Forward, ("b", 20.0)), Some(("c", 30.0)));
        assert_eq!(h.step(NavButton::Back, ("c", 30.0)), Some(("b", 20.0)));
        h.visit(("b", 20.0));
        assert!(!h.can_forward());
    }
}
