//! Settings → Default Apps → Clipboard: what Win+V opens, and for how long it is kept.

use shell_core::i18n::SettingsStrings;
use shell_core::{ClipKeep, ClipboardPreferences};

use super::defaults_page::{Part, Row};
use super::layout::{CardKind, Control, DynamicSubtitle, Popup};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ClipsControl {
    /// Win+V opens Mako's, and there is a history.
    WinV,
    /// A choice of the list.
    Keep(ClipKeep),
    AcrossRestarts,
    /// Empties the history, but for what is pinned.
    Clear,
}

impl ClipsControl {
    /// A switch's state, `(on, dimmed)`.
    pub const fn toggle_state(self, prefs: &ClipboardPreferences) -> Option<(bool, bool)> {
        match self {
            Self::WinV => Some((prefs.win_v, false)),
            // With no history there is nothing to keep.
            Self::AcrossRestarts => Some((prefs.across_restarts && prefs.win_v, !prefs.win_v)),
            Self::Keep(_) | Self::Clear => None,
        }
    }

    pub fn is_chosen(self, prefs: &ClipboardPreferences) -> bool {
        self == Self::Keep(prefs.keep)
    }

    pub const fn activate(self, prefs: &mut ClipboardPreferences) {
        match self {
            Self::WinV => prefs.win_v = !prefs.win_v,
            Self::Keep(keep) => prefs.keep = keep,
            Self::AcrossRestarts if prefs.win_v => prefs.across_restarts = !prefs.across_restarts,
            Self::AcrossRestarts | Self::Clear => {}
        }
    }
}

pub(super) fn part(t: &'static SettingsStrings) -> Part {
    let switch = |control, label, subtitle| Row::Switch {
        control: Control::Clips(control),
        label,
        subtitle,
    };
    let keeps = ClipKeep::ALL.into_iter().zip(t.defaults_clips_keeps);
    Part {
        title: t.defaults_clips_section,
        card: CardKind::DefaultsClips,
        rows: vec![
            switch(ClipsControl::WinV, t.defaults_clips_key, t.defaults_clips_key_hint),
            Row::List {
                id: Popup::ClipsKeep,
                label: t.defaults_clips_keep,
                choices: keeps
                    .map(|(keep, says)| (Control::Clips(ClipsControl::Keep(keep)), says))
                    .collect(),
            },
            switch(
                ClipsControl::AcrossRestarts,
                t.defaults_clips_restart,
                t.defaults_clips_restart_hint,
            ),
            Row::Action {
                control: Control::Clips(ClipsControl::Clear),
                label: t.defaults_clips_clear,
                subtitle: t.defaults_clips_clear_hint,
                dynamic_sub: Some(DynamicSubtitle::ClipsCleared),
                button: t.defaults_clips_clear_button,
                width: 92.0,
            },
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turned_off_the_rest_of_the_card_does_nothing() {
        let mut prefs = ClipboardPreferences::default();
        ClipsControl::WinV.activate(&mut prefs);
        assert_eq!(ClipsControl::WinV.toggle_state(&prefs), Some((false, false)));
        assert_eq!(ClipsControl::AcrossRestarts.toggle_state(&prefs), Some((false, true)));
        ClipsControl::AcrossRestarts.activate(&mut prefs);
        ClipsControl::WinV.activate(&mut prefs);
        assert_eq!(prefs, ClipboardPreferences::default(), "it comes back as it was");
    }

    #[test]
    fn one_of_the_times_is_chosen() {
        let mut prefs = ClipboardPreferences::default();
        for keep in ClipKeep::ALL {
            ClipsControl::Keep(keep).activate(&mut prefs);
            let chosen = |of: &ClipKeep| ClipsControl::Keep(*of).is_chosen(&prefs);
            assert_eq!(ClipKeep::ALL.into_iter().filter(chosen).collect::<Vec<_>>(), [keep]);
        }
    }
}
