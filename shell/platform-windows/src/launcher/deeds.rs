//! What the launcher's actions page does, in one press each, and where on it each of them is.

use shell_core::calendar::Section;
use shell_core::{SettingsPage, SpotlightAction};

use super::side::{Quick, Side};
use super::{PanelAction, PanelOutcome, PowerAction, UiRect};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Deed {
    /// A timer of that many minutes.
    Timer(u32),
    Stopwatch,
    Wallpaper,
    Capture,
    Look,
    Focus,
    Downloads,
    Dock,
    Trash,
    Calendar,
    Lock,
    Customize,
}

pub(super) const MINUTES: [u32; 3] = [5, 10, 25];

/// Between two tiles, and from a tile's edge to what is on it, in DIPs.
const GAP: f32 = 12.0;
pub(super) const PAD: f32 = 14.0;

/// The corner radius of a tile `h` DIPs tall: the small ones are pills.
pub(super) fn corner(h: f32) -> f32 {
    if h < 64.0 { h * 0.5 } else { 22.0 }
}

impl Deed {
    pub(super) fn run(self, side: &mut Side) -> PanelAction {
        let pick = |action| PanelAction::Close(PanelOutcome::SpotlightAction(action));
        match self {
            Self::Timer(minutes) => pick(SpotlightAction::StartTimer {
                duration_ms: u64::from(minutes) * 60_000,
                label: String::new(),
            }),
            Self::Stopwatch => pick(SpotlightAction::OpenCalendarSection(Section::Stopwatch)),
            Self::Calendar => pick(SpotlightAction::OpenCalendarSection(Section::Calendar)),
            // Windows' own capture bar.
            Self::Capture => {
                PanelAction::Close(PanelOutcome::LaunchApp("ms-screenclip:".to_owned()))
            }
            Self::Look => side.flip(Quick::Look),
            Self::Focus => side.flip(Quick::Focus),
            Self::Wallpaper => pick(SpotlightAction::OpenSettingsPage(SettingsPage::Wallpaper)),
            Self::Downloads => match crate::stack_fs::default_downloads_folder() {
                Some(folder) => PanelAction::Close(PanelOutcome::OpenFinderFolder(
                    folder.to_string_lossy().into_owned(),
                )),
                None => PanelAction::None,
            },
            Self::Trash => pick(SpotlightAction::EmptyTrash),
            Self::Lock => PanelAction::Close(PanelOutcome::Power(PowerAction::Lock)),
            Self::Dock => pick(SpotlightAction::OpenSettingsPage(SettingsPage::DesktopDock)),
            Self::Customize => pick(SpotlightAction::OpenSettingsPage(SettingsPage::Launcher)),
        }
    }
}

/// The page's tiles, large and small, in DIPs.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Board {
    /// The timer's tile: its dial, then a round button for each of its times.
    pub timer: UiRect,
    pub deeds: Vec<(Deed, UiRect)>,
    pub h: f32,
}

impl Board {
    pub(super) fn within(area: UiRect) -> Self {
        let wide = area.w >= 460.0;
        let (cols, rows) = if wide { (4, 3) } else { (2, 6) };
        let each = |room: f32, count: usize| (room - GAP * (count - 1) as f32) / count as f32;
        let (w, h) = (each(area.w, cols), each(area.h, rows).clamp(106.0, 150.0));
        let at = |col: usize, row: usize, across: usize| {
            let x = area.x + col as f32 * (w + GAP);
            let y = area.y + row as f32 * (h + GAP);
            UiRect::new(x, y, w * across as f32 + GAP * (across - 1) as f32, h)
        };

        let timer = at(0, 0, 2);
        // The round buttons, beside the dial and level with its foot.
        let x = timer.x + PAD + (h - 2.0 * PAD) + 18.0;
        let room = timer.right() - PAD - x;
        let mut side = ((room - 24.0) / 4.0).min(44.0);
        let mut broad = side;
        let mut in_row = 4;
        if side < 34.0 {
            // Two over two where four would be too small to hit, under the tile's name.
            in_row = 2;
            side = ((h - 2.0 * PAD - 20.0 - 6.0) / 2.0).min(40.0);
            broad = ((room - 6.0) / 2.0).min(60.0);
        }
        let spare = (room - in_row as f32 * broad) / (in_row - 1) as f32;
        let between = spare.min(if in_row == 2 { 6.0 } else { GAP });
        let times = MINUTES.map(Deed::Timer).into_iter();
        let mut deeds: Vec<(Deed, UiRect)> = times
            .chain([Deed::Stopwatch])
            .enumerate()
            .map(|(i, deed)| {
                let x = x + (i % in_row) as f32 * (broad + between);
                let up = (3 - i) / in_row;
                let foot = timer.bottom() - PAD - 2.0 - up as f32 * (side + between);
                (deed, UiRect::new(x, foot - side, broad, side))
            })
            .collect();

        let squares = [Deed::Capture, Deed::Look, Deed::Focus, Deed::Downloads];
        let small = if wide {
            deeds.push((Deed::Wallpaper, at(2, 0, 2)));
            deeds.extend(squares.into_iter().enumerate().map(|(i, deed)| (deed, at(i, 1, 1))));
            deeds.push((Deed::Dock, at(0, 2, 2)));
            deeds.push((Deed::Trash, at(2, 2, 1)));
            at(3, 2, 1)
        } else {
            deeds.push((Deed::Wallpaper, at(0, 1, 2)));
            let squares = squares.into_iter().enumerate();
            deeds.extend(squares.map(|(i, deed)| (deed, at(i % 2, 2 + i / 2, 1))));
            deeds.push((Deed::Dock, at(0, 4, 2)));
            deeds.push((Deed::Trash, at(0, 5, 1)));
            at(1, 5, 1)
        };
        // Three pills, as tall together as a tile.
        let tall = (small.h - 16.0) / 3.0;
        let pills = [Deed::Calendar, Deed::Lock, Deed::Customize].into_iter();
        deeds.extend(pills.enumerate().map(|(i, deed)| {
            let y = small.y + i as f32 * (tall + 8.0);
            (deed, UiRect::new(small.x, y, small.w, tall))
        }));
        Self {
            timer,
            deeds,
            h: rows as f32 * (h + GAP) - GAP,
        }
    }
}
