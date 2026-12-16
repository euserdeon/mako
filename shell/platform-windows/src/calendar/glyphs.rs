//! Procedural monochrome glyphs for the Calendar app: its sidebar tiles and the tick of a
//! calendar's checkbox.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Glyph {
    Calendar,
    Alarm,
    Timer,
    Stopwatch,
    Globe,
    Check,
    /// The "x" that takes something away.
    Cross,
}

/// The alpha mask of a glyph at the requested physical size.
pub(crate) fn mask(kind: Glyph, size: u32) -> Vec<u8> {
    use mako_ui::cupertino as set;
    let icon = match kind {
        Glyph::Calendar => set::CALENDAR,
        Glyph::Alarm => set::ALARM,
        Glyph::Timer => set::HOURGLASS,
        Glyph::Stopwatch => set::STOPWATCH,
        Glyph::Globe => set::GLOBE,
        Glyph::Check => set::CHECKMARK,
        Glyph::Cross => set::XMARK,
    };
    set::mask(icon, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_calendar_glyph_rasterizes_a_visible_mark_inside_its_square() {
        for glyph in [
            Glyph::Calendar,
            Glyph::Alarm,
            Glyph::Timer,
            Glyph::Stopwatch,
            Glyph::Globe,
            Glyph::Check,
            Glyph::Cross,
        ] {
            for size in [12, 15, 23, 30] {
                let mask = mask(glyph, size);
                assert_eq!(mask.len(), (size * size) as usize);
                assert!(
                    mask.iter().filter(|coverage| **coverage > 160).count() >= 6,
                    "{glyph:?} is visually empty at {size}px"
                );
                // Nothing is cut off: the outermost ring of pixels stays clear.
                let side = size as usize;
                let edge = (0..side)
                    .flat_map(|i| [i, (side - 1) * side + i, i * side, i * side + side - 1]);
                assert!(
                    edge.into_iter().all(|at| mask[at] < 128),
                    "{glyph:?} touches the edge at {size}px"
                );
            }
        }
    }
}
