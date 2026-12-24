//! A mouse lying still chooses nothing. A list that opens or changes under it, and a window that
//! comes up there, are told by Windows as the mouse moving: a row would be chosen that nobody
//! pointed at, over the one the keyboard has. What the keyboard and the pointer both choose from
//! asks here whether the pointer has a say.

use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

/// How far (DIPs) the pointer has to go before it means something: more than a mouse that is only
/// nudged, or touched to be held.
pub(crate) const POINTER_REACH_DIP: f32 = 4.0;

/// The pointer's place on the screen.
pub(crate) fn pointer_at() -> (i32, i32) {
    let mut at = POINT::default();
    // SAFETY: Read-only cursor query into a local.
    let _ = unsafe { GetCursorPos(&mut at) };
    (at.x, at.y)
}

/// Whether the key `vk` is only held along with another or with a click (Shift, Ctrl, Alt, the
/// Windows key): it repeats while the pointer goes on choosing, and is no typing.
pub(crate) fn is_modifier(vk: u16) -> bool {
    matches!(vk, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

/// Where the pointer was left, while it is only lying there. Places are the screen's: a window
/// that moves under a still pointer changes the pointer's place in it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct PointerRest {
    at: Option<(i32, i32)>,
    /// Where it was said to be last.
    last: Option<(i32, i32)>,
    /// Moved since what it is asked for opened.
    used: bool,
}

impl PointerRest {
    /// Something opened with the pointer at `at`.
    pub(crate) fn opened(at: (i32, i32)) -> Self {
        Self { at: Some(at), ..Self::default() }
    }

    /// A key was typed, or a list opened: the pointer, wherever it lies, does not take the choice
    /// back.
    pub(crate) fn rest(&mut self, at: (i32, i32)) {
        self.at = Some(at);
    }

    /// Windows says the pointer is at `at`. Whether it chooses what it is over: not until it has
    /// gone `reach` pixels from where it was left. The same place told twice is no movement.
    pub(crate) fn told(&mut self, at: (i32, i32), reach: f32) -> bool {
        let repeated = self.last.replace(at) == Some(at);
        if let Some((x, y)) = self.at {
            let gone = ((at.0 - x) as f32).hypot((at.1 - y) as f32);
            if repeated || gone < reach {
                return false;
            }
            self.at = None;
        }
        self.used = true;
        true
    }

    /// Whether the pointer chooses what it is over.
    pub(crate) fn chooses(&self) -> bool {
        self.at.is_none()
    }

    /// Whether it was moved at all since what it is asked for opened.
    pub(crate) fn used(&self) -> bool {
        self.used
    }

    /// What is chosen now, `under` being under the pointer and `chosen` what was chosen before.
    pub(crate) fn choose<T>(&self, under: Option<T>, chosen: Option<T>) -> Option<T> {
        if self.chooses() { under } else { chosen }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REACH: f32 = POINTER_REACH_DIP;

    #[test]
    fn a_list_that_opens_under_a_still_pointer_has_nothing_chosen() {
        let mut pointer = PointerRest::opened((500, 400));
        assert!(!pointer.told((500, 400), REACH));
        assert_eq!(pointer.choose(Some(3), None), None);
        // Only nudged, as a desk typed at does.
        assert!(!pointer.told((502, 401), REACH));
        assert_eq!(pointer.choose(Some(3), None), None);
    }

    #[test]
    fn the_same_place_told_again_is_no_movement() {
        let mut pointer = PointerRest::default();
        assert!(pointer.told((500, 400), REACH));
        // Typed with the cursor said to be elsewhere by then: the list still has not been pointed at.
        pointer.rest((900, 700));
        for _ in 0..3 {
            assert!(!pointer.told((500, 400), REACH));
            assert_eq!(pointer.choose(Some(3), Some(1)), Some(1));
        }
        assert!(pointer.told((506, 400), REACH));
    }

    #[test]
    fn a_pointer_that_moves_chooses_and_goes_on_choosing() {
        let mut pointer = PointerRest::opened((500, 400));
        assert!(pointer.told((500, 406), REACH));
        assert_eq!(pointer.choose(Some(3), None), Some(3));
        // From then on by however little it goes, and off the rows there is nothing.
        assert!(pointer.told((500, 407), REACH));
        assert_eq!(pointer.choose(None, Some(3)), None);
        // Slowly, a pixel at a time, it gets there too.
        let mut slow = PointerRest::opened((500, 400));
        let said: Vec<bool> = (1..=5).map(|by| slow.told((500 + by, 400), REACH)).collect();
        assert_eq!(said, [false, false, false, true, true]);
    }

    #[test]
    fn typing_takes_the_choice_back_until_it_moves_again() {
        let mut pointer = PointerRest::opened((500, 400));
        assert!(pointer.told((500, 430), REACH));
        pointer.rest((500, 430));
        assert!(!pointer.chooses());
        assert!(!pointer.told((500, 430), REACH));
        assert_eq!(pointer.choose(Some(4), None), None);
        assert!(pointer.used(), "its buttons go on working");
        assert!(pointer.told((500, 440), REACH));
        assert_eq!(pointer.choose(Some(4), None), Some(4));
    }

    #[test]
    fn ctrl_held_for_a_click_is_no_typing() {
        assert!([0x10, 0x11, 0x12, 0x5B, 0xA2].into_iter().all(is_modifier));
        // Letters, the arrows, Return and the menu key are.
        assert!(![0x41, 0x28, 0x0D, 0x5D].into_iter().any(is_modifier));
    }
}
