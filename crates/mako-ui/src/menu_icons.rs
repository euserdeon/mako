//! The menus' icons the symbol set has none for, drawn by Mako: a command has an icon of its own
//! instead of another command's.

use shell_ui::GlassMenuIcon;

use crate::line_icons;
use crate::line_icons::Shape::{self, Circle, Dot, Path, Rect, Solid};

/// A window, and the line under its title.
const WINDOW: Shape = Rect(3.0, 4.6, 18.0, 14.8, 2.6);
const TITLE: Shape = Path("M3 9h18");
/// The line round a window's tabs, the first of them open.
const TABS: Shape = Path("M12 4.6V9h9");
const FOLDER: Shape = Path(
    "M3 17V7a2.2 2.2 0 0 1 2.2-2.2h3.4a2.2 2.2 0 0 1 1.5.6l1 .9a2.2 2.2 0 0 0 1.5.6h6.2A2.2 2.2 0 0 1 \
     21 9.1V17a2.2 2.2 0 0 1-2.2 2.2H5.2A2.2 2.2 0 0 1 3 17z",
);
/// What a window is about, in the middle of what is under its title.
const PLUS: Shape = Path("M9.6 14.2h4.8M12 11.8v4.8");
const ONWARD: Shape = Path("M8.4 14.2h7.2M13 11.6l2.6 2.6-2.6 2.6");
const CROSS: Shape = Path("M9.7 11.9l4.6 4.6M14.3 11.9l-4.6 4.6");
/// A magnifying glass.
const LENS: Shape = Circle(10.4, 10.4, 7.0);
const HANDLE: Shape = Path("M15.6 15.6l5 5");
const DROP: Shape = Path("M12 3.2l5.2 7.2a6.4 6.4 0 1 1-10.4 0z");

/// How `icon` is drawn; `None` for one of the symbol set's.
fn shapes(icon: GlassMenuIcon) -> Option<&'static [Shape]> {
    use GlassMenuIcon as I;
    Some(match icon {
        I::Compress => &[
            Rect(3.0, 4.2, 18.0, 5.0, 1.4),
            Path("M4.6 9.2v8.6A2.2 2.2 0 0 0 6.8 20h10.4a2.2 2.2 0 0 0 2.2-2.2V9.2"),
            Path("M9.4 13.4h5.2"),
        ],
        // The same box, open, and what comes out of it.
        I::Extract => &[
            Path("M2.8 8.4l1.8 3v6.6a2.2 2.2 0 0 0 2.2 2.2h10.4a2.2 2.2 0 0 0 2.2-2.2v-6.6l1.8-3"),
            Path("M12 15.8V3.6M8.4 7.2L12 3.6l3.6 3.6"),
        ],
        I::Print => &[
            Path("M7 8.4V3.6h10v4.8"),
            Path(
                "M7 17H5.2A2.2 2.2 0 0 1 3 14.8v-4.2a2.2 2.2 0 0 1 2.2-2.2h13.6a2.2 2.2 0 0 1 2.2 2.2v4.2a2.2 \
                 2.2 0 0 1-2.2 2.2H17",
            ),
            Path("M7 13.4h10v7H7z"),
        ],
        I::Alias => &[Path("M4 19.6v-2.8A7.4 7.4 0 0 1 11.4 9.4H20M15.4 4.8L20 9.4 15.4 14")],
        I::CopyPath => &[
            Circle(5.6, 18.2, 2.4),
            Circle(18.4, 5.8, 2.4),
            Path("M8 18.2h7.4a3.1 3.1 0 0 0 0-6.2H8.6a3.1 3.1 0 0 1 0-6.2H16"),
        ],
        I::Explorer => &[FOLDER, Path("M9.6 16.2l4.8-4.8M10.4 11.4h4v4")],
        I::NewWindow => &[WINDOW, TITLE, PLUS],
        I::OpenInWindow => &[WINDOW, TITLE, ONWARD],
        I::CloseWindow => &[WINDOW, TITLE, CROSS],
        I::NewTab => &[WINDOW, TABS, PLUS],
        I::OpenInTab => &[WINDOW, TABS, ONWARD],
        I::CloseTab => &[WINDOW, TABS, CROSS],
        I::CloseOthers => &[
            Rect(3.0, 8.2, 12.8, 12.8, 2.6),
            Path("M6.6 11.8l5.6 5.6M12.2 11.8l-5.6 5.6"),
            Path("M8.2 4.4A2.6 2.6 0 0 1 10 3.4h8.4A2.6 2.6 0 0 1 21 6v8.4a2.6 2.6 0 0 1-1 1.8"),
        ],
        I::NextTab => &[Path("M3.4 12h13M12 7.6l4.4 4.4-4.4 4.4"), Path("M20.6 5.2v13.6")],
        I::PreviousTab => &[Path("M20.6 12h-13M12 7.6L7.6 12l4.4 4.4"), Path("M3.4 5.2v13.6")],
        I::Summary => &[Rect(3.4, 3.4, 17.2, 17.2, 4.0), Path("M12 7.2v1M12 11.4v5.4")],
        I::Applications | I::OpenWith => &[
            Rect(3.4, 3.4, 6.6, 6.6, 1.9),
            Rect(14.0, 3.4, 6.6, 6.6, 1.9),
            Rect(3.4, 14.0, 6.6, 6.6, 1.9),
            Circle(17.3, 17.3, 3.3),
        ],
        I::FolderOfChosen => &[FOLDER, Path("M8.8 13.6l2.4 2.4 4.2-4.6")],
        I::ParentFolder => &[FOLDER, Path("M12 16.6v-6M9.2 13.2l2.8-2.8 2.8 2.8")],
        I::GoToFolder => &[FOLDER, Path("M8.4 13.2h7.2M13 10.6l2.6 2.6-2.6 2.6")],
        I::MoveHere => &[FOLDER, Path("M12 10.2v6M9.2 13.6l2.8 2.8 2.8-2.8")],
        I::SmartFolder => &[FOLDER, Circle(11.2, 12.4, 2.5), Path("M13.2 14.4l2.4 2.4")],
        I::Sidebar => &[WINDOW, Path("M8.8 4.6v14.8")],
        I::SidebarAdd => &[WINDOW, Path("M8.8 4.6v14.8"), Path("M12.6 12h5.2M15.2 9.4v5.2")],
        I::SidebarRemove => &[WINDOW, Path("M8.8 4.6v14.8"), Path("M11.8 12h6.4")],
        I::PreviewPane => &[WINDOW, Path("M15.2 4.6v14.8")],
        I::TabBar => &[WINDOW, TABS],
        I::PathBar => &[WINDOW, Path("M3 13h18"), Path("M6.4 16.2h1.6M11.2 16.2h1.6M16 16.2h1.6")],
        I::StatusBar => {
            &[WINDOW, Path("M3 14.8h18"), Solid(&[Path("M3 14.8h18v2a2.6 2.6 0 0 1-2.6 2.6H5.6A2.6 2.6 0 0 1 3 16.8z")])]
        }
        I::EmptyTrash => &[
            Path("M6 10l.8 8.6A2.2 2.2 0 0 0 9 20.6h6a2.2 2.2 0 0 0 2.2-2L18 10z"),
            Path("M4.6 7.4l13-4"),
        ],
        I::Eject => &[
            Path("M12 4.6l8 9.2H4z"),
            Solid(&[Path("M12 4.6l8 9.2H4z")]),
            Path("M4 19.2h16"),
        ],
        I::Erase => &[
            Path(
                "M9.6 19.8l-5.4-5.4a2 2 0 0 1 0-2.8l7-7a2 2 0 0 1 2.8 0l5.6 5.6a2 2 0 0 1 0 2.8L12.6 19.8z",
            ),
            Path("M7.8 8l8.4 8.4M9.6 19.8h10.8"),
        ],
        I::Clipboard => &[
            Path("M9 4.8H7.4A2.2 2.2 0 0 0 5.2 7v11.4a2.2 2.2 0 0 0 2.2 2.2h9.2a2.2 2.2 0 0 0 2.2-2.2V7a2.2 2.2 0 0 0-2.2-2.2H15"),
            Rect(9.0, 3.0, 6.0, 3.6, 1.2),
            Path("M8.8 11.4h6.4M8.8 15.6h6.4"),
        ],
        I::DeselectAll => &[
            Path("M3.6 6.4a2.8 2.8 0 0 1 2.8-2.8M17.6 3.6a2.8 2.8 0 0 1 2.8 2.8"),
            Path("M20.4 17.6a2.8 2.8 0 0 1-2.8 2.8M6.4 20.4a2.8 2.8 0 0 1-2.8-2.8"),
            Path("M11 3.6h2M11 20.4h2M3.6 11v2M20.4 11v2"),
        ],
        I::Sort => &[
            Path("M7.4 19.8V4.2M3.8 7.8l3.6-3.6L11 7.8"),
            Path("M16.6 4.2v15.6M13 16.2l3.6 3.6 3.6-3.6"),
        ],
        I::Group => &[
            Rect(3.2, 4.0, 7.4, 16.0, 1.9),
            Rect(14.0, 4.0, 6.8, 6.2, 1.9),
            Rect(14.0, 13.8, 6.8, 6.2, 1.9),
        ],
        I::FoldersFirst => &[
            Path(
                "M3.6 10.4v-5a1.6 1.6 0 0 1 1.6-1.6h2.4l1.8 1.8h5.4a1.6 1.6 0 0 1 1.6 1.6v3.2a1.6 1.6 0 0 1-1.6 \
                 1.6H5.2a1.6 1.6 0 0 1-1.6-1.6z",
            ),
            Path("M3.6 16h16.8M3.6 20.2h16.8"),
        ],
        I::ZoomIn => &[LENS, HANDLE, Path("M7.4 10.4h6M10.4 7.4v6")],
        I::ZoomOut => &[LENS, HANDLE, Path("M7.4 10.4h6")],
        I::ActualSize => &[LENS, HANDLE, Path("M7.6 8.8h5.6M7.6 12h5.6")],
        I::Server => &[
            Rect(3.4, 4.0, 17.2, 7.0, 2.2),
            Rect(3.4, 13.0, 17.2, 7.0, 2.2),
            Dot(7.2, 7.5, 1.0),
            Dot(7.2, 16.5, 1.0),
        ],
        I::TurnLeft => &[
            Path("M5.4 7.6A8 8 0 1 1 4 12.4M4.6 3.2v4.8h4.8"),
            Rect(9.4, 9.6, 5.2, 5.2, 0.8),
        ],
        I::TurnRight => &[
            Path("M18.6 7.6A8 8 0 1 0 20 12.4M19.4 3.2v4.8h-4.8"),
            Rect(9.4, 9.6, 5.2, 5.2, 0.8),
        ],
        I::Pdf => &[
            Path(
                "M7.4 3h5.9l5.5 5.5v10.3a2.2 2.2 0 0 1-2.2 2.2H7.4a2.2 2.2 0 0 1-2.2-2.2V5.2A2.2 2.2 0 0 1 7.4 3z",
            ),
            Path("M8.6 12.2h6.8M8.6 16.4h6.8"),
        ],
        I::Terminal => &[WINDOW, Path("M6.8 9.2l2.8 2.8-2.8 2.8M12.4 15h4.6")],
        I::HideOthers => &[
            Rect(3.0, 9.6, 12.0, 11.0, 2.4),
            Path("M8.6 5.2A2.4 2.4 0 0 1 10.6 3.4h1M15 3.4h2.4M20.2 4.6a2.4 2.4 0 0 1 .8 1.6v1.2M21 10.6v2.6"),
        ],
        I::Light => &[
            Circle(12.0, 12.0, 4.2),
            Path("M12 2.8v2M12 19.2v2M2.8 12h2M19.2 12h2"),
            Path("M5.5 5.5l1.4 1.4M17.1 17.1l1.4 1.4M5.5 18.5l1.4-1.4M17.1 6.9l1.4-1.4"),
        ],
        I::GlassLight => &[DROP],
        I::GlassDark => &[DROP, Solid(&[DROP])],
        _ => return None,
    })
}

/// The mask of `icon` in the middle of a square of `side`, its ink about `ink` pixels a side;
/// `None` for one of the symbol set's.
pub fn mask(icon: GlassMenuIcon, side: u32, ink: f32) -> Option<Vec<u8>> {
    let shapes = shapes(icon)?;
    let size = (ink.round() as u32).clamp(1, side);
    let drawn = line_icons::mask(shapes, size);
    let (side, size) = (side as usize, size as usize);
    let start = (side - size) / 2;
    let mut mask = vec![0u8; side * side];
    for (row, line) in drawn.chunks(size).enumerate() {
        mask[(start + row) * side + start..][..size].copy_from_slice(line);
    }
    Some(mask)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line_icons::Outline;

    const OWN: [GlassMenuIcon; 49] = {
        use GlassMenuIcon as I;
        [
            I::Compress, I::Extract, I::Print, I::Alias, I::CopyPath, I::Explorer, I::NewWindow, I::OpenInWindow,
            I::CloseWindow, I::NewTab, I::OpenInTab, I::CloseTab, I::CloseOthers, I::NextTab, I::PreviousTab,
            I::Summary, I::Applications, I::FolderOfChosen, I::ParentFolder, I::GoToFolder, I::MoveHere,
            I::SmartFolder, I::Sidebar, I::SidebarAdd, I::SidebarRemove, I::PreviewPane, I::TabBar, I::PathBar,
            I::StatusBar, I::EmptyTrash, I::Eject, I::Erase, I::Clipboard, I::DeselectAll, I::Sort, I::Group,
            I::FoldersFirst, I::ZoomIn, I::ZoomOut, I::ActualSize, I::Server, I::TurnLeft, I::TurnRight, I::Pdf,
            I::Terminal, I::HideOthers, I::Light, I::GlassLight, I::GlassDark,
        ]
    };

    /// At 100 %, 125 %, 150 % and 200 %.
    const SIZES: [u32; 4] = [13, 17, 20, 27];

    #[test]
    fn each_has_a_mask_of_its_own() {
        for size in SIZES {
            let masks = OWN.map(|icon| mask(icon, size + 8, size as f32).unwrap());
            for (i, mask) in masks.iter().enumerate() {
                assert!(mask.iter().any(|&a| a > 200), "{:?} is faint at {size}", OWN[i]);
                // By no less than what makes a minus a plus.
                for (j, other) in masks[..i].iter().enumerate() {
                    let apart: u32 = mask.iter().zip(other).map(|(a, b)| u32::from(a.abs_diff(*b))).sum();
                    assert!(apart > 255 * 4, "{:?} looks like {:?} at {size}: {apart}", OWN[i], OWN[j]);
                }
            }
        }
        assert_eq!(mask(GlassMenuIcon::Copy, 22, 14.0), None);
    }

    #[test]
    fn none_is_cut_at_the_edges() {
        for icon in OWN {
            for size in SIZES {
                let (glyph, edge) = (Outline::of(shapes(icon).unwrap()).fit(size), size as f32);
                for i in 0..=size * 4 {
                    let along = i as f32 * 0.25;
                    for (x, y) in [(along, 0.0), (along, edge), (0.0, along), (edge, along)] {
                        let d = glyph.distance(x, y);
                        assert!(d > -0.01, "{icon:?} at {size} runs out at {x},{y} by {d}");
                    }
                }
            }
        }
    }
}
