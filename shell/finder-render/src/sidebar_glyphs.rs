//! The Finder sidebar's line icons, rasterized from Mako's own vector shapes.
//!
//! At most one small part of an icon is solid. Sidebar rows show them at about 19 px.

use finder_core::SidebarIconKind;
use mako_ui::line_icons::Shape::{self, Circle, Dot, Path, Rect, Solid};
use mako_ui::line_icons::{CENTER, LIVE};

/// The shapes of `kind`'s icon. A tag's dot is not part of the set (the sidebar draws it as a
/// plain coloured circle).
fn shapes(kind: SidebarIconKind) -> &'static [Shape] {
    match kind {
        SidebarIconKind::Home => &[
            Path("M3 11.8L12 4l9 7.8"),
            Path("M5.6 9.6v8.2A2.2 2.2 0 0 0 7.8 20h8.4a2.2 2.2 0 0 0 2.2-2.2V9.6"),
            Solid(&[Path("M9.8 20v-4.8a1.2 1.2 0 0 1 1.2-1.2h2a1.2 1.2 0 0 1 1.2 1.2V20z")]),
        ],
        SidebarIconKind::Recents => &[Circle(12.0, 12.0, 8.5), Path("M12 7v5l3.3 2")],
        SidebarIconKind::Applications => &[
            Rect(3.4, 3.4, 6.6, 6.6, 1.9),
            Rect(14.0, 3.4, 6.6, 6.6, 1.9),
            Rect(3.4, 14.0, 6.6, 6.6, 1.9),
            Circle(17.3, 17.3, 3.3),
        ],
        SidebarIconKind::Desktop => &[
            Rect(3.0, 4.8, 18.0, 14.4, 2.6),
            Path("M3 8.4h18"),
            Solid(&[Rect(7.0, 13.8, 10.0, 2.6, 0.8)]),
        ],
        SidebarIconKind::Documents => &[
            Path(
                "M7.4 3h5.9L18.8 8.5v10.3a2.2 2.2 0 0 1-2.2 2.2H7.4a2.2 2.2 0 0 1-2.2-2.2V5.2A2.2 \
                 2.2 0 0 1 7.4 3z",
            ),
            Path("M13 3.2v3.8a1.8 1.8 0 0 0 1.8 1.8h3.8"),
        ],
        SidebarIconKind::Folder => &[
            Path(
                "M3 17V7a2.2 2.2 0 0 1 2.2-2.2h3.4a2.2 2.2 0 0 1 1.5.6l1 .9a2.2 2.2 0 0 0 \
                 1.5.6h6.2A2.2 2.2 0 0 1 21 9.1V17a2.2 2.2 0 0 1-2.2 2.2H5.2A2.2 2.2 0 0 1 3 17z",
            ),
            Path("M3 10.6h18"),
        ],
        SidebarIconKind::SmartFolder => &[
            Circle(10.4, 10.4, 6.6),
            Path("M15.3 15.3L20.4 20.4"),
        ],
        SidebarIconKind::Downloads => {
            &[Circle(12.0, 12.0, 8.5), Path("M12 7.4v8.8M8.7 12.9l3.3 3.3 3.3-3.3")]
        }
        SidebarIconKind::Pictures => &[
            Rect(3.0, 4.8, 18.0, 14.4, 2.6),
            Path("M4 18l5.2-5.6 3.6 3.8 2.6-2.6 5 4.6"),
            Dot(15.8, 9.0, 1.7),
        ],
        SidebarIconKind::Music => &[
            Path("M8.9 17.6V6.4l10.4-2.6v11.4M8.9 9.8l10.4-2.6"),
            Dot(6.5, 17.6, 2.8),
            Dot(16.9, 15.2, 2.8),
        ],
        SidebarIconKind::Videos => &[
            Rect(3.0, 4.8, 18.0, 14.4, 2.6),
            Path("M7.4 4.8v14.4M16.6 4.8v14.4"),
            Path("M3 9.6h4.4M3 14.4h4.4M16.6 9.6h4.4M16.6 14.4h4.4"),
        ],
        SidebarIconKind::ThisPc => &[
            Rect(3.0, 4.0, 18.0, 12.4, 2.4),
            Path("M12 16.4v3.6M8 20h8"),
        ],
        SidebarIconKind::Drive => &[
            Path(
                "M3 14.6l2.5-7.5A2.4 2.4 0 0 1 7.8 5.4h8.4a2.4 2.4 0 0 1 2.3 1.7l2.5 7.5v1.8a2.2 \
                 2.2 0 0 1-2.2 2.2H5.2A2.2 2.2 0 0 1 3 16.4z",
            ),
            Path("M3.4 13.4h17.2"),
            Dot(17.2, 16.1, 1.0),
        ],
        SidebarIconKind::ExternalDrive => &[
            Rect(5.2, 3.0, 13.6, 18.0, 2.6),
            Path("M5.2 15.8h13.6"),
            Dot(15.4, 18.4, 1.0),
        ],
        SidebarIconKind::OpticalDrive => &[Circle(12.0, 12.0, 9.0), Circle(12.0, 12.0, 2.8), Dot(12.0, 12.0, 1.2)],
        SidebarIconKind::Server => &[
            Rect(3.4, 4.0, 17.2, 7.0, 2.2),
            Rect(3.4, 13.0, 17.2, 7.0, 2.2),
            Dot(7.2, 7.5, 1.0),
            Dot(7.2, 16.5, 1.0),
        ],
        SidebarIconKind::Trash => &[
            Path("M4 6.4h16"),
            Path("M9 6.2V4.9A1.7 1.7 0 0 1 10.7 3.2h2.6A1.7 1.7 0 0 1 15 4.9v1.3"),
            Path("M5.8 6.6l.9 12.1a2.2 2.2 0 0 0 2.2 2.1h6.2a2.2 2.2 0 0 0 2.2-2.1l.9-12.1"),
            Path("M10 10.4v6.4M14 10.4v6.4"),
        ],
        SidebarIconKind::Eject => &[
            Path("M12 4.6l8 9.2H4z"),
            Solid(&[Path("M12 4.6l8 9.2H4z")]),
            Path("M4 19.2h16"),
        ],
        SidebarIconKind::OneDrive => &[Path(
            "M7.4 18.4h9.8a3.8 3.8 0 0 0 .7-7.5A6 6 0 0 0 6.6 9.8a4.4 4.4 0 0 0 .8 8.6z",
        )],
        SidebarIconKind::TagDot(_) => &[Dot(CENTER, CENTER, LIVE * 0.25)],
    }
}

/// A white alpha mask of `kind`'s icon, `size` pixels square.
pub(crate) fn mask(kind: SidebarIconKind, size: u32) -> Vec<u8> {
    mako_ui::line_icons::mask(shapes(kind), size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use finder_core::TagColor;
    use mako_ui::line_icons::Outline;

    const KINDS: [SidebarIconKind; 20] = [
        SidebarIconKind::Recents,
        SidebarIconKind::Applications,
        SidebarIconKind::Desktop,
        SidebarIconKind::Documents,
        SidebarIconKind::Folder,
        SidebarIconKind::SmartFolder,
        SidebarIconKind::Downloads,
        SidebarIconKind::Pictures,
        SidebarIconKind::Music,
        SidebarIconKind::Videos,
        SidebarIconKind::Home,
        SidebarIconKind::OneDrive,
        SidebarIconKind::ThisPc,
        SidebarIconKind::Drive,
        SidebarIconKind::ExternalDrive,
        SidebarIconKind::OpticalDrive,
        SidebarIconKind::Server,
        SidebarIconKind::Trash,
        SidebarIconKind::Eject,
        SidebarIconKind::TagDot(TagColor::Blue),
    ];
    /// The sidebar's icons at 100%, 125%, 150% and 200%.
    const SIDEBAR_SIZES: [u32; 4] = [19, 24, 29, 38];

    #[test]
    fn every_icon_has_its_own_mask_at_every_size() {
        for size in 8..=64 {
            let masks = KINDS.map(|kind| mask(kind, size));
            for (i, mask) in masks.iter().enumerate() {
                assert_eq!(mask.len(), (size * size) as usize);
                assert!(mask.iter().any(|&a| a > 200), "{:?} is faint at {size}", KINDS[i]);
                assert!(!masks[..i].contains(mask), "{:?} repeats at {size}", KINDS[i]);
            }
        }
    }

    #[test]
    fn no_icon_is_cut_at_the_edges() {
        for kind in KINDS {
            for size in 8..=64 {
                let glyph = Outline::of(shapes(kind)).fit(size);
                let edge = size as f32;
                // The distance to the ink just outside the mask, all the way round.
                for i in 0..=size * 4 {
                    let along = i as f32 * 0.25;
                    for (x, y) in [(along, 0.0), (along, edge), (0.0, along), (edge, along)] {
                        let d = glyph.distance(x, y);
                        assert!(d > -0.01, "{kind:?} at {size} runs out at {x},{y} by {d}");
                    }
                }
            }
        }
    }

    #[test]
    fn straight_strokes_are_sharp_at_every_scale() {
        // The folder's three level lines: rows of solid pixels, and the rows beside them nearly
        // clear.
        for size in SIDEBAR_SIZES {
            let side = size as usize;
            let mask = mask(SidebarIconKind::Folder, size);
            let column: Vec<u8> = (0..side).map(|y| mask[y * side + side * 3 / 5]).collect();
            let solid = column.iter().filter(|&&a| a > 215).count();
            let smeared = column.iter().filter(|&&a| (90..=200).contains(&a)).count();
            assert!(solid >= 3, "a line is not solid at {size}: {column:?}");
            assert_eq!(smeared, 0, "smeared at {size}: {column:?}");
        }
    }

    #[test]
    fn symmetric_icons_stay_symmetric() {
        for kind in [SidebarIconKind::Home, SidebarIconKind::Downloads, SidebarIconKind::ThisPc] {
            for size in SIDEBAR_SIZES {
                let glyph = Outline::of(shapes(kind)).fit(size);
                let axis = glyph.segments.iter().flat_map(|&(a, b)| [a.0, b.0]);
                let (low, high) =
                    axis.fold((f32::MAX, f32::MIN), |(l, h), x| (l.min(x), h.max(x)));
                let center = (low + high) * 0.5;
                for i in 0..size {
                    let (x, y) = (i as f32, size as f32 * 0.6);
                    let (left, right) =
                        (glyph.distance(center - x, y), glyph.distance(center + x, y));
                    assert!((left - right).abs() < 0.05, "{kind:?} at {size}");
                }
            }
        }
    }
}
