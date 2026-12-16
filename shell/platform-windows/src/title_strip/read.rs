//! Reads the title bar of another app from a picture of it: how tall it is, where its own
//! buttons are, and how much of its left end has to move for the traffic lights to fit.
//!
//! Apps that draw their own bar rarely say where anything is, so this looks at the pixels. It
//! is given them, and touches no window.

/// The top of a window, `0xAARRGGBB`, from its visible top left corner.
pub(super) struct Picture {
    pub pixels: Vec<u32>,
    pub width: i32,
    pub height: i32,
}

impl Picture {
    fn at(&self, x: i32, y: i32) -> u32 {
        self.pixels[(y * self.width + x) as usize]
    }

    /// Whether column `x` is one plain colour, or a smooth gradient, from `top` to `bottom`.
    fn plain(&self, x: i32, top: i32, bottom: i32) -> bool {
        (top + 1..bottom).all(|y| difference(self.at(x, y), self.at(x, y - 1)) <= 10)
    }

    fn column(&self, x: i32, height: i32) -> Vec<u32> {
        let x = x.clamp(0, self.width - 1);
        // The first rows are the window's edge, not its bar.
        (0..height)
            .map(|y| self.at(x, y.max(2).min(height - 1)) | 0xFF00_0000)
            .collect()
    }
}

/// How far apart two colours are: `0` the same, `765` black and white.
fn difference(a: u32, b: u32) -> u32 {
    [0, 8, 16]
        .map(|shift| ((a >> shift) & 255).abs_diff((b >> shift) & 255))
        .iter()
        .sum()
}

/// What the window itself tells about its buttons, before its picture is looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Told {
    /// Where its buttons start and how far down they go.
    pub buttons: Option<(i32, i32)>,
    /// The app answered where each button is, so the picture may not move them.
    pub exact: bool,
    /// Windows draws the bar: it ends where the buttons do.
    pub standard: bool,
}

/// How the left end of the bar makes room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Room {
    /// Nothing is there.
    Free,
    /// What is left of this moves into the space after it.
    Piece(i32),
    /// There is no space to move into but that of the window's own buttons: all of it moves.
    Whole,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Reading {
    pub width: i32,
    pub height: i32,
    /// The middle of the window's own buttons: where the traffic lights go.
    pub middle: i32,
    /// Where its own buttons start, to the right end.
    pub buttons: i32,
    pub room: Room,
    /// The colours of the bar at its left end, and behind its buttons, from the top down.
    pub left_ink: Vec<u32>,
    pub right_ink: Vec<u32>,
    /// Stretches with nothing in them.
    plain: Vec<(i32, i32)>,
}

impl Reading {
    /// How much of the left end moves.
    pub fn cut(&self) -> i32 {
        match self.room {
            Room::Free => 0,
            Room::Piece(cut) => cut,
            Room::Whole => self.buttons,
        }
    }

    /// Whether two readings would be shown the same.
    pub fn same_shape(&self, other: &Self) -> bool {
        self.width == other.width
            && self.height == other.height
            && self.middle == other.middle
            && self.buttons == other.buttons
            && std::mem::discriminant(&self.room) == std::mem::discriminant(&other.room)
            && (self.cut() - other.cut()).abs() <= 1
    }

    pub fn plain(&self) -> &[(i32, i32)] {
        &self.plain
    }

    pub fn is_plain(&self, x: i32) -> bool {
        self.plain
            .iter()
            .any(|(from, to)| (*from..*to).contains(&x))
    }
}

/// Columns of the picture that hold a close, minimize or zoom glyph.
#[derive(Debug, Clone, Copy)]
struct Mark {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    pixels: i32,
}

impl Mark {
    fn width(self) -> i32 {
        self.right - self.left
    }

    fn height(self) -> i32 {
        self.bottom - self.top
    }

    fn center_x(self) -> i32 {
        (self.left + self.right) / 2
    }

    fn center_y(self) -> i32 {
        (self.top + self.bottom) / 2
    }
}

/// Anything drawn at the right end of the bar, each a connected shape.
fn marks(picture: &Picture, scale: f32) -> Vec<Mark> {
    let px = |dip: f32| (dip * scale).round() as i32;
    let from = (picture.width - px(230.0)).max(0);
    let (w, h) = (picture.width - from, px(62.0).min(picture.height));
    let (near, above) = (px(9.0), px(5.0));
    let mut ink = vec![false; (w * h) as usize];
    for y in 3..h {
        for x in 2..w - 2 {
            let here = picture.at(from + x, y);
            let left = picture.at(from + (x - near).max(0), y);
            let right = picture.at(from + (x + near).min(w - 1), y);
            let off_left = difference(here, left) > 60;
            let beside = off_left && (difference(here, right) > 60 || difference(left, right) < 20);
            // A minimize dash is wider than what is looked at beside it.
            let stacked = y > above && y + above < h && {
                let up = picture.at(from + x, y - above);
                let down = picture.at(from + x, y + above);
                difference(here, up) > 60
                    && difference(here, down) > 60
                    && difference(up, down) < 12
            };
            ink[(y * w + x) as usize] = beside || stacked;
        }
    }
    let mut found = Vec::new();
    let mut stack = Vec::new();
    for start in 0..ink.len() {
        if !std::mem::take(&mut ink[start]) {
            continue;
        }
        stack.push(start as i32);
        let mut mark = Mark {
            left: w,
            top: h,
            right: 0,
            bottom: 0,
            pixels: 0,
        };
        while let Some(at) = stack.pop() {
            let (x, y) = (at % w, at / w);
            mark.left = mark.left.min(x);
            mark.right = mark.right.max(x + 1);
            mark.top = mark.top.min(y);
            mark.bottom = mark.bottom.max(y + 1);
            mark.pixels += 1;
            for (dx, dy) in (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (dx, dy))) {
                let (nx, ny) = (x + dx, y + dy);
                if (0..w).contains(&nx)
                    && (0..h).contains(&ny)
                    && std::mem::take(&mut ink[(ny * w + nx) as usize])
                {
                    stack.push(ny * w + nx);
                }
            }
        }
        if mark.pixels >= 5 {
            mark.left += from;
            mark.right += from;
            found.push(mark);
        }
    }
    found
}

/// The window's own buttons as drawn: where they start, their middle and how many were found.
fn drawn_buttons(picture: &Picture, scale: f32) -> Option<(i32, i32, usize)> {
    let px = |dip: f32| (dip * scale).round() as i32;
    let marks = marks(picture, scale);
    let glyph = px(6.5)..=px(16.0);
    let close = marks
        .iter()
        .filter(|m| {
            glyph.contains(&m.width())
                && (m.width() - m.height()).abs() <= px(2.0).max(2)
                && m.right > picture.width - px(46.0)
                && m.top < px(34.0)
                // An X is mostly holes, unlike a picture or a badge.
                && m.pixels * 4 < m.width() * m.height() * 3
        })
        .max_by_key(|m| m.left)?;
    let mut beside: Vec<&Mark> = marks
        .iter()
        .filter(|m| {
            m.right < close.left - px(8.0)
                && glyph.contains(&m.width())
                && m.height() <= px(16.0)
                && (m.center_y() - close.center_y()).abs() <= px(6.0)
        })
        .collect();
    beside.sort_by_key(|m| -m.left);

    let (mut last, mut step, mut count) = (close.center_x(), 0, 1);
    for mark in beside {
        let apart = last - mark.center_x();
        if step == 0 {
            if !(px(24.0)..=px(52.0)).contains(&apart) {
                continue;
            }
            step = apart;
        } else if (apart - step).abs() > px(3.0) {
            continue;
        }
        last = mark.center_x();
        count += 1;
        if count == 3 {
            break;
        }
    }
    if step == 0 {
        step = 2 * (picture.width - close.center_x());
    }
    Some(((last - step / 2).max(0), close.center_y(), count))
}

/// Reads the bar in `picture`. `shift` is how much room the traffic lights take, `scale` the
/// size of one point, `shown` how much is moved now (kept while it fits), and `drags` tells whether the app lets the window be dragged by a place
/// of the bar (`None` when it does not say). `None` when the window has no buttons of its own.
pub(super) fn read(
    picture: &Picture,
    told: Told,
    shift: i32,
    scale: f32,
    shown: Option<i32>,
    drags: impl Fn(i32) -> Option<bool>,
) -> Option<Reading> {
    let px = |dip: f32| (dip * scale).round() as i32;
    let width = picture.width;
    if width < shift * 3 || picture.height < px(22.0) {
        return None;
    }
    let drawn = drawn_buttons(picture, scale);
    let tallest = px(118.0).min(picture.height);
    let mut height = told.buttons.map_or(px(32.0), |(_, bottom)| bottom);
    let (mut buttons, mut middle) = match told.buttons {
        Some((left, _)) => (left, height / 2),
        None => (drawn?.0, height / 2),
    };
    if let Some((left, center, _)) = drawn {
        middle = center;
        if told.exact || told.standard {
            if (center * 2 - height).abs() <= px(14.0) && !told.standard {
                height = center * 2;
            }
        } else {
            buttons = left;
            height = center * 2;
        }
    }
    height = height.clamp(px(22.0), tallest);
    middle = middle.clamp(px(7.0), height - px(7.0));
    buttons = buttons.clamp(shift, width - 1);
    if !told.standard {
        height = end_of_bar(picture, height, tallest, px(14.0));
    }

    let (top, bottom) = (4, height - 3);
    let mut plain = Vec::new();
    let mut from = None;
    for x in 2..=buttons {
        let empty = x < buttons
            && picture.plain(x, top, bottom)
            && difference(picture.at(x, height / 2), picture.at(x - 1, height / 2)) <= 6;
        match (empty, from) {
            (true, None) => from = Some(x),
            (false, Some(start)) => {
                if x - start >= px(12.0) {
                    plain.push((start, x));
                }
                from = None;
            }
            _ => {}
        }
    }

    let behind = behind_buttons(picture, buttons, middle, px(3.0));
    let bar = picture.at(behind, middle);
    let beside = picture.at((buttons - px(5.0)).max(0), middle);
    // An empty tab looks like an empty bar; only the bar drags the window.
    let says = plain.iter().any(|(a, b)| drags((a + b) / 2) == Some(true));
    let room_at = |&&(a, b): &&(i32, i32)| {
        let ink = picture.at(a + 3, middle);
        b - a >= shift + px(6.0)
            && (difference(ink, bar) < 26 || difference(ink, beside) < 26)
            && (!says
                || [4, shift / 2, shift]
                    .iter()
                    .all(|at| drags(a + at) == Some(true)))
    };
    let room = match plain.first() {
        Some(&(a, b)) if a <= 3 && b >= shift + 2 => Room::Free,
        _ => plain
            .iter()
            .find(room_at)
            .map_or(Room::Whole, |&(a, _)| Room::Piece(a + 3)),
    };
    let room = match (shown, room) {
        (Some(cut), Room::Whole | Room::Piece(_))
            if cut > 0 && still_fits(picture, cut, shift, height, middle, bar, px(22.0)) =>
        {
            Room::Piece(cut)
        }
        _ => room,
    };
    let left = match room {
        Room::Free => px(10.0),
        Room::Piece(cut) => cut + px(6.0),
        Room::Whole => behind,
    };
    Some(Reading {
        width,
        height,
        middle,
        buttons,
        room,
        left_ink: picture.column(left, height),
        right_ink: picture.column(behind, height),
        plain,
    })
}

/// Whether the space after `cut` is still there, and what it follows too. An open menu throws
/// its shadow on the bar, which is no reason to move anything.
fn still_fits(
    picture: &Picture,
    cut: i32,
    shift: i32,
    height: i32,
    middle: i32,
    bar: u32,
    near: i32,
) -> bool {
    let clear = |from: i32, to: i32| {
        to < picture.width
            && (5..height - 10).all(|y| {
                let first = picture.at(from, y);
                (from..to).all(|x| difference(picture.at(x, y), first) <= 6)
            })
    };
    clear(cut, cut + shift)
        && difference(picture.at(cut + 3, middle), bar) < 26
        && !clear((cut - near).max(2), cut - 4)
}

/// Where the bar ends, at or a little below `height`: the first row that is one smooth colour
/// along the left half.
fn end_of_bar(picture: &Picture, height: i32, tallest: i32, reach: i32) -> i32 {
    let across = 7..(picture.width / 2).max(200).min(picture.width);
    (height..=(height + reach).min(tallest - 1))
        .find(|&y| {
            across
                .clone()
                .all(|x| difference(picture.at(x, y), picture.at(x - 1, y)) <= 6)
        })
        .unwrap_or(height)
}

/// A column with nothing but the bar behind the window's own buttons. One is taken from each
/// button and the one in between is kept, so a lit close button does not count.
fn behind_buttons(picture: &Picture, buttons: i32, middle: i32, skip: i32) -> i32 {
    let each = ((picture.width - buttons) / 3).max(1);
    let bottom = (2 * middle - 2).min(picture.height);
    let mut found: Vec<i32> = (0..3)
        .filter_map(|button| {
            let start = buttons + each * button;
            (start + skip..start + each / 2)
                .find(|&x| x < picture.width - 3 && picture.plain(x, 4, bottom))
        })
        .collect();
    let light = |x: &i32| {
        let ink = picture.at(*x, middle);
        ((ink >> 16) & 255) * 3 + (ink & 255)
    };
    found.sort_by_key(light);
    match found.len() {
        0 => (buttons - 4).max(0),
        // Of two, the one that is most like the bar beside them.
        2 => {
            let beside = picture.at((buttons - 4).max(0), middle);
            found
                .into_iter()
                .min_by_key(|x| difference(picture.at(*x, middle), beside))
                .unwrap_or(0)
        }
        n => found[n / 2],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BAR: u32 = 0x202124;
    const INK: u32 = 0xF0F0F0;
    const SHIFT: i32 = 70;

    struct Draw(Picture);

    impl Draw {
        fn bar(width: i32, height: i32) -> Self {
            let mut draw = Self(Picture {
                pixels: vec![BAR; (width * 140) as usize],
                width,
                height: 140,
            });
            draw.fill(0, height, width, 140, 0x101010);
            draw
        }

        fn fill(&mut self, left: i32, top: i32, right: i32, bottom: i32, ink: u32) {
            for y in top..bottom {
                for x in left..right {
                    self.0.pixels[(y * self.0.width + x) as usize] = ink;
                }
            }
        }

        /// Minimize, zoom and close, the last one centered `step / 2` from the right end.
        fn buttons(mut self, middle: i32, step: i32, size: i32) -> Self {
            let half = size / 2;
            let close = self.0.width - step / 2;
            for n in -half..=half {
                for x in [close + n, close - n] {
                    self.fill(x, middle + n, x + 1, middle + n + 1, INK);
                }
            }
            let (l, r) = (close - step - half, close - step + half);
            let (t, b) = (middle - half, middle + half);
            self.fill(l, t, r, t + 1, INK);
            self.fill(l, b, r + 1, b + 1, INK);
            self.fill(l, t, l + 1, b, INK);
            self.fill(r, t, r + 1, b, INK);
            let dash = close - 2 * step;
            self.fill(dash - half, middle, dash + half, middle + 1, INK);
            self
        }

        /// Something like text from `left` to `right`.
        fn words(mut self, left: i32, right: i32, middle: i32) -> Self {
            for x in (left..right).step_by(3) {
                self.fill(x, middle - 5, x + 1, middle + 5, INK);
            }
            self
        }
    }

    const SILENT: Told = Told {
        buttons: None,
        exact: false,
        standard: false,
    };

    fn silent(_: i32) -> Option<bool> {
        None
    }

    fn look(draw: &Draw, told: Told) -> Reading {
        read(&draw.0, told, SHIFT, 1.0, None, silent).expect("a bar")
    }

    #[test]
    fn buttons_are_found_in_an_app_that_tells_nothing() {
        for (middle, step, size) in [(16, 46, 10), (14, 42, 12), (24, 48, 10), (13, 28, 8)] {
            let draw = Draw::bar(1000, middle * 2)
                .words(20, 60, middle)
                .buttons(middle, step, size);
            let read = look(&draw, SILENT);
            assert!(
                (read.middle - middle).abs() <= 1,
                "{middle}: {}",
                read.middle
            );
            assert!(
                (read.height - middle * 2).abs() <= 2,
                "{middle}: {}",
                read.height
            );
            let start = 1000 - step * 3;
            assert!(
                (read.buttons - start).abs() <= 2,
                "{step}: {} {start}",
                read.buttons
            );
        }
    }

    #[test]
    fn at_twice_the_size_it_reads_the_same() {
        let draw = Draw::bar(2000, 80).words(40, 120, 40).buttons(40, 92, 20);
        let read = read(&draw.0, SILENT, SHIFT * 2, 2.0, None, silent).unwrap();
        assert!(
            (read.middle - 40).abs() <= 1 && (read.height - 80).abs() <= 3,
            "{read:?}"
        );
        assert!((read.buttons - (2000 - 92 * 3)).abs() <= 3);
        assert!(
            matches!(read.room, Room::Piece(cut) if (118..130).contains(&cut)),
            "{:?}",
            read.room
        );
    }

    #[test]
    fn only_what_is_in_the_way_moves() {
        let bar = || Draw::bar(1000, 32).buttons(16, 46, 10);
        assert_eq!(look(&bar().words(200, 300, 16), SILENT).room, Room::Free);

        let piece = look(&bar().words(20, 120, 16).words(400, 600, 16), SILENT);
        assert!(
            matches!(piece.room, Room::Piece(cut) if (119..130).contains(&cut)),
            "{:?}",
            piece.room
        );

        let full = look(&bar().words(20, 850, 16), SILENT);
        assert_eq!(full.room, Room::Whole);
        assert_eq!(full.cut(), full.buttons, "up to its own buttons, which go");
    }

    #[test]
    fn the_shadow_of_a_menu_moves_nothing() {
        let bar = |to| {
            Draw::bar(1000, 40)
                .words(20, to, 16)
                .words(300, 600, 16)
                .buttons(20, 46, 10)
        };
        let shown = look(&bar(120), SILENT).cut();
        let mut draw = bar(120);
        for x in 20..260 {
            draw.fill(x, 32, x + 1, 40, 0x080808 + (x as u32 % 2) * 0x202020);
        }
        let alone = look(&draw, SILENT);
        assert!(
            alone.cut() > shown + SHIFT,
            "on its own it would: {:?}",
            alone.room
        );
        let kept = read(&draw.0, SILENT, SHIFT, 1.0, Some(shown), silent).unwrap();
        assert_eq!(kept.room, Room::Piece(shown));
        // Something really there does move it, and less of it too.
        let more = read(&bar(170).0, SILENT, SHIFT, 1.0, Some(shown), silent).unwrap();
        assert!(more.cut() > shown);
        let less = read(&bar(60).0, SILENT, SHIFT, 1.0, Some(shown), silent).unwrap();
        assert!(less.cut() < shown, "{}", less.cut());
    }

    #[test]
    fn an_empty_tab_is_not_room() {
        let draw = Draw::bar(1000, 40)
            .words(20, 60, 20)
            .words(300, 320, 20)
            .buttons(20, 46, 10);
        // From 60 to 300 is a tab; the bar is after 320.
        let drags = |x: i32| Some(x > 322);
        let told = Told {
            buttons: Some((862, 40)),
            exact: true,
            standard: false,
        };
        let read = read(&draw.0, told, SHIFT, 1.0, None, drags).unwrap();
        assert!(
            matches!(read.room, Room::Piece(cut) if cut > 318),
            "{:?}",
            read.room
        );
    }

    #[test]
    fn a_window_without_buttons_is_left_alone() {
        let draw = Draw::bar(1000, 40).words(20, 200, 20);
        assert_eq!(read(&draw.0, SILENT, SHIFT, 1.0, None, silent), None);
        let narrow = Draw::bar(150, 32).buttons(16, 46, 10);
        assert_eq!(read(&narrow.0, SILENT, SHIFT, 1.0, None, silent), None);
    }

    #[test]
    fn a_lit_close_button_does_not_colour_the_bar() {
        let mut draw = Draw::bar(1000, 32).words(20, 60, 16);
        draw.fill(954, 0, 1000, 32, 0xC42B1C);
        let draw = draw.buttons(16, 46, 10);
        let told = Told {
            buttons: Some((862, 32)),
            exact: true,
            standard: false,
        };
        let read = look(&draw, told);
        assert!(
            read.right_ink.iter().all(|ink| ink & 0xFF_FFFF == BAR),
            "{:x?}",
            read.right_ink
        );
    }

    #[test]
    fn a_bar_of_two_colours_keeps_each_at_its_end() {
        let mut draw = Draw::bar(1000, 28);
        draw.fill(0, 0, 600, 28, 0xFFFFFF);
        let read = look(&draw.buttons(14, 46, 10), SILENT);
        assert_eq!(read.left_ink[14] & 0xFF_FFFF, 0xFFFFFF);
        assert_eq!(read.right_ink[14] & 0xFF_FFFF, BAR);
    }

    #[test]
    fn the_standard_frame_ends_with_its_buttons() {
        let mut draw = Draw::bar(1000, 30).words(10, 160, 15).buttons(15, 46, 10);
        draw.fill(0, 30, 1000, 51, 0xFFFFFF);
        let told = Told {
            buttons: Some((862, 30)),
            exact: false,
            standard: true,
        };
        let read = look(&draw, told);
        assert_eq!((read.height, read.buttons), (30, 862));
        assert!(matches!(read.room, Room::Piece(_)));
    }

    #[test]
    fn a_reading_that_moved_by_a_hair_is_the_same() {
        let draw = |to| Draw::bar(1000, 32).words(20, to, 16).buttons(16, 46, 10);
        let first = look(&draw(120), SILENT);
        assert!(first.same_shape(&look(&draw(121), SILENT)));
        assert!(!first.same_shape(&look(&draw(180), SILENT)));
        assert!(first.is_plain(400) && !first.is_plain(60));
    }
}
