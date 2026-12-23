//! Reads the title bar of another app from a picture of it: how tall it is, where its own
//! buttons are, and how much of its left end has to move for the traffic lights to fit.
//!
//! Apps that draw their own bar rarely say where anything is, so this looks at the pixels. It
//! is given them, and touches no window.

use super::paint::mean;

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
        // The first row is the window's edge, not its bar.
        (0..height)
            .map(|y| self.at(x, y.max(1).min(height - 1)) | 0xFF00_0000)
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

/// What Windows puts in place of the wallpaper behind a window that is not the one in front: dark,
/// light, and light in a window with tabs.
const PLAIN_BACKDROPS: [u32; 3] = [0x20_2020, 0xF3_F3F3, 0xE8_E8E8];

/// Whether a bar lets through what Windows draws behind its window, told from how it was `behind`
/// others and in `front`. Many an app asks for that and paints over it.
pub(super) fn lets_through(behind: Option<&Reading>, front: Option<&Reading>) -> bool {
    let (Some(behind), Some(front)) = (behind, front) else {
        return false;
    };
    // Up to the buttons: those may be lit.
    let bar = |look: &'_ Reading| {
        let end = look.tint.len() * look.buttons.max(0) as usize / look.width.max(1) as usize;
        look.tint[..end.min(look.tint.len())].to_vec()
    };
    let (behind, front) = (bar(behind), bar(front));
    let only = |tint: &[u32], plain: u32| tint.iter().all(|ink| difference(*ink, plain) == 0);
    !behind.is_empty()
        && PLAIN_BACKDROPS.iter().any(|plain| only(&behind, *plain) && !only(&front, *plain))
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
    /// It can be minimized or zoomed, so it has more than a button to close it.
    pub many: bool,
}

/// How the left end of the bar makes room.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Room {
    /// Nothing is there.
    Free,
    /// What is left of this moves into the space after it.
    Piece(i32),
    /// There is no space to move into but that of the window's own buttons, or there are tabs,
    /// which come, go and change their size: all of it moves.
    Whole,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Reading {
    pub width: i32,
    pub height: i32,
    /// The middle of what is in the bar: where the traffic lights go.
    pub middle: i32,
    /// Where its own buttons start, to the right end.
    pub buttons: i32,
    pub room: Room,
    /// The colours of the bar at its left end, and behind its buttons, from the top down.
    pub left_ink: Vec<u32>,
    pub right_ink: Vec<u32>,
    /// The colour of the bar itself in every column, with what is drawn on it left out: one that
    /// lets the desktop through has another at each place.
    pub tint: Vec<u32>,
    /// Stretches with nothing in them.
    plain: Vec<(i32, i32)>,
    /// Where there is nothing but the bar, and how wide that is: at its left end, and by its
    /// buttons. Shown live in place of what is painted there, where one colour goes for all of it.
    pub live: [Option<(i32, i32)>; 2],
    /// The bar is the same at both ends: the left one, which stays where it is at any width, goes
    /// for both.
    pub even: bool,
    /// Where something starts that goes on from the bar into what is below it.
    pub across: Option<i32>,
    /// It has tabs.
    pub tabs: bool,
    /// Where the bar starts after the window's edge, which some apps draw as a rim of their own a few
    /// pixels wide: `None` when that is not known.
    pub edge: Option<i32>,
    /// The middle row of the window's own buttons, where all three of them were seen.
    drawn: Option<i32>,
    /// Whether the app has a picture at the left end, and behind its buttons, in place of the bar: the
    /// colours there are then not from what was seen.
    pictured: [bool; 2],
    /// Whether the app has something else than the bar at its left end, and where its buttons are, with
    /// those out of sight, as a picture shown over all of its window: there is nothing to cover then,
    /// and what covers it would be seen on that.
    pub gone: [bool; 2],
    /// What the lights are on then, as wide as they are: empty while the bar is there.
    pub under_lights: Vec<u32>,
    /// What there is in place of all of the bar, blurred: a colour for each column. Empty while any of
    /// the bar is there.
    pub frosted: Vec<u32>,
}

/// What there is where the bar was, as its buttons are out of sight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum There {
    /// The bar as it was.
    Bar,
    /// One colour, which is not the one it had: all of the window is lit or dimmed.
    OtherColour,
    /// Something of the app's own.
    Else,
}

impl There {
    /// What is in the columns `from..to`, where the bar had the colours `was` and nothing in it but the
    /// buttons.
    fn look(picture: &Picture, (from, to): (i32, i32), height: i32, was: &[u32]) -> Self {
        // Between the buttons of a window there is always more than this, with one of them lit too.
        let enough = |count: usize| count as i32 * 5 >= (to - from) * 2;
        let rows = 4..height - 3;
        let off = |x: i32, ink: &dyn Fn(i32) -> u32| {
            rows.clone().map(|y| difference(picture.at(x, y), ink(y))).max().unwrap_or(0)
        };
        let as_it_was = |y: i32| was.get(y as usize).copied().unwrap_or(0);
        if enough((from..to).filter(|&x| off(x, &as_it_was) <= 12).count()) {
            return Self::Bar;
        }
        let one_colour = (1..8).map(|n| from + (to - from) * n / 8).any(|like| {
            let ink = |y: i32| picture.at(like, y);
            let off: Vec<u32> = (from..to).map(|x| off(x, &ink)).collect();
            // Buttons may be left in it, too faint to be seen as such.
            !is_pictured(picture, like, height)
                && enough(off.iter().filter(|off| **off <= 2).count())
                && off.iter().all(|off| *off <= FAINT)
        });
        if one_colour { Self::OtherColour } else { Self::Else }
    }
}

impl Reading {
    /// One kept from an earlier look: its width, height, middle and buttons, how it makes room,
    /// whether it has tabs, whether nothing was drawn in it, and its colours.
    pub fn kept(
        (width, height, middle, buttons): (i32, i32, i32, i32),
        room: Room,
        tabs: bool,
        blank: bool,
        left_ink: Vec<u32>,
        right_ink: Vec<u32>,
        tint: Vec<u32>,
    ) -> Self {
        Self {
            width,
            height,
            middle,
            buttons,
            room,
            left_ink,
            right_ink,
            tint,
            plain: if blank { vec![(2, buttons)] } else { Vec::new() },
            live: [None; 2],
            even: false,
            across: None,
            tabs,
            edge: None,
            drawn: None,
            pictured: [false; 2],
            gone: [false; 2],
            under_lights: Vec::new(),
            frosted: Vec::new(),
        }
    }

    /// How much of the left end moves.
    pub fn cut(&self) -> i32 {
        match self.room {
            Room::Free => 0,
            Room::Piece(cut) => cut,
            Room::Whole => self.buttons,
        }
    }

    /// Whether a window `width` wide may have the same bar.
    pub fn suits(&self, width: i32, shift: i32) -> bool {
        match self.room {
            // All of it moves: at another width it is laid out in another way.
            Room::Whole => (width - self.width).abs() < shift,
            Room::Free | Room::Piece(_) => width > self.cut() + shift * 2 + self.width - self.buttons,
        }
    }

    /// The bar there was before what is in place of it now, in a window that is `width` wide by now: its
    /// buttons are as far from the right end. One that is there is left as it is.
    pub fn at_width(&self, width: i32) -> Self {
        let mut now = self.clone();
        if self.gone == [true; 2] && width != self.width && !self.tint.is_empty() {
            now.buttons = (width - (self.width - self.buttons)).max(0);
            now.width = width;
            now.plain.clear();
            now.live = [None; 2];
            now.tint = (0..width.max(1) as usize)
                .map(|x| self.tint[x * self.tint.len() / width.max(1) as usize])
                .collect();
        }
        now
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

    /// How much of the bar right before its buttons has nothing in it.
    pub fn free_before_buttons(&self) -> i32 {
        self.plain
            .iter()
            .find(|(from, to)| *from < self.buttons && *to >= self.buttons - 2)
            .map_or(0, |(from, _)| (self.buttons - from - 6).max(0))
    }

    pub fn plain(&self) -> &[(i32, i32)] {
        &self.plain
    }

    /// Whether the bar has the very same colour in both at every place.
    pub fn is_of_the_tint_of(&self, other: &Self) -> bool {
        self.tint == other.tint
    }

    /// Takes the colours of another look at the same kind of bar, in a window of any width. `false`
    /// when they are of another bar.
    pub fn take_colours_of(&mut self, other: &Self) -> bool {
        // A bar may be told to be a little less tall behind others than in front: it is the same one.
        let near = (self.height - other.height).abs() <= 16;
        if !near || other.tint.is_empty() || other.left_ink.is_empty() || other.right_ink.is_empty()
        {
            return false;
        }
        let (left_ink, right_ink) =
            (as_tall(&other.left_ink, self.height), as_tall(&other.right_ink, self.height));
        let (here, there) = (self.width.max(1) as usize, other.tint.len());
        self.tint = (0..here).map(|x| other.tint[x * there / here]).collect();
        (self.left_ink, self.right_ink) = (left_ink, right_ink);
        true
    }

    /// Where this look found a picture in place of the bar, the bar is as it was in the `last` one: it
    /// is there again as soon as the picture goes, which nothing may tell of. Unless the app went dark
    /// or light since: the other end tells, if it is less like it was than like this one.
    pub fn recall(&mut self, last: &Self) {
        let apart = |a: &[u32], b: &[u32]| difference(flat(a)[0], flat(b)[0]);
        let between_ends = apart(&last.left_ink, &last.right_ink);
        let since = [
            apart(&self.right_ink, &last.right_ink),
            apart(&self.left_ink, &last.left_ink),
        ];
        let [left, right] = [0, 1].map(|end| {
            let changed = !self.pictured[1 - end] && since[end] > between_ends;
            self.pictured[end] && !last.pictured[end] && !changed
        });
        if left && !last.left_ink.is_empty() {
            self.left_ink = as_tall(&last.left_ink, self.height);
            let half = self.tint.len().min(last.tint.len()) / 2;
            self.tint[..half].copy_from_slice(&last.tint[..half]);
            self.pictured[0] = false;
        }
        if right && !last.right_ink.is_empty() {
            self.right_ink = as_tall(&last.right_ink, self.height);
            // As far from the right end as it was, at any width.
            let own = (self.width - self.buttons).max(0) as usize;
            let own = own.min(self.tint.len()).min(last.tint.len());
            let (here, there) = (self.tint.len() - own, last.tint.len() - own);
            self.tint[here..].copy_from_slice(&last.tint[there..]);
            self.pictured[1] = false;
        }
    }

    /// Whether the window has its own buttons where this look had them, as far as can be seen: with
    /// something over them there is no telling, and they are taken to be there still.
    pub fn is_bar_of(&self, picture: &Picture, told: Told, scale: f32) -> bool {
        let px = |dip: f32| (dip * scale).round() as i32;
        let near = |a: i32, b: i32| (a - b).abs() <= px(3.0);
        let own = self.width - self.buttons;
        if told.exact {
            return told.buttons.is_none_or(|(left, _)| near(picture.width - left, own));
        }
        let Some((left, middle, 3)) = drawn_buttons(picture, scale) else {
            return true;
        };
        // One that was not read from all three is as tall as a bar with those may be.
        let level = self.drawn.map_or_else(
            || (middle + 1..=(middle * 2).max(px(22.0)) + px(REACH)).contains(&self.height),
            |was| near(middle, was),
        );
        near(picture.width - left, own) && level
    }

    /// What there is at the two ends of this bar, if its own buttons are not to be seen where they were:
    /// they do not move in a window that keeps its size.
    fn out_of_sight(&self, picture: &Picture, told: Told, shift: i32, scale: f32) -> Option<[There; 2]> {
        let was = self.drawn?;
        if told.standard || self.width != picture.width || self.height >= picture.height {
            return None;
        }
        let near = |a: i32, b: i32| (a - b).abs() <= (3.0 * scale).round() as i32;
        if told.exact && told.buttons.is_none_or(|(left, _)| !near(left, self.buttons)) {
            return None;
        }
        let own = There::look(picture, (self.buttons, self.width - 3), self.height, &self.right_ink);
        match drawn_buttons(picture, scale) {
            Some((left, middle, 3)) if near(left, self.buttons) && near(middle, was) => return None,
            // Three marks of a picture may lie as buttons do. Those of a bar have the bar around them.
            Some((.., 3)) if own != There::Else => return None,
            _ => {}
        }
        // The room the marbles are given had nothing in it.
        let cut = self.cut();
        let start = match self.room {
            Room::Whole => own,
            _ => There::look(picture, (cut + 3, cut + shift - 3), self.height, &self.left_ink),
        };
        // One colour after a picture, and no buttons in it, is no bar that is back: the picture was
        // moved, or made smaller, and that is what is around it.
        let went_on = |end: usize, there: There| {
            if self.gone[end] && there == There::OtherColour { There::Else } else { there }
        };
        Some([went_on(0, start), went_on(1, own)])
    }

    /// Whether the app has something else where its buttons were.
    pub fn is_gone(&self, picture: &Picture, told: Told, shift: i32, scale: f32) -> bool {
        self.out_of_sight(picture, told, shift, scale).is_some_and(|there| there[1] == There::Else)
    }

    /// Whether nothing is drawn from its left end to the window's buttons.
    pub fn is_blank(&self) -> bool {
        matches!(self.plain[..], [(from, to)] if from <= 4 && to >= self.buttons - 4)
    }

    pub fn is_plain(&self, x: i32) -> bool {
        self.plain
            .iter()
            .any(|(from, to)| (*from..*to).contains(&x))
    }
}

/// How much further down than its buttons tell a bar may end, in points.
const REACH: f32 = 14.0;

/// How far from what is around it something has to be to be taken for a mark, as of a button.
const FAINT: u32 = 60;

/// The colours of a bar from the top down, for one `height` tall.
fn as_tall(ink: &[u32], height: i32) -> Vec<u32> {
    let last = ink.last().copied().unwrap_or(0xFF00_0000);
    (0..height.max(0) as usize).map(|y| ink.get(y).copied().unwrap_or(last)).collect()
}

/// Whether what is in column `x` is a picture and no bar. A bar is one colour from the top down, or
/// goes from one to another little by little, with a line across it at most.
fn is_pictured(picture: &Picture, x: i32, height: i32) -> bool {
    const LINES: usize = 4;
    (5..height - 3)
        .filter(|&y| difference(picture.at(x, y), picture.at(x, y - 1)) > 10)
        .nth(LINES)
        .is_some()
}

/// One colour for a column: what all of it comes to.
fn flat(ink: &[u32]) -> Vec<u32> {
    vec![mean(ink); ink.len()]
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
            let off_left = difference(here, left) > FAINT;
            let beside = off_left && (difference(here, right) > FAINT || difference(left, right) < 20);
            // A minimize dash is wider than what is looked at beside it.
            let stacked = y > above && y + above < h && {
                let up = picture.at(from + x, y - above);
                let down = picture.at(from + x, y + above);
                difference(here, up) > FAINT
                    && difference(here, down) > FAINT
                    && difference(up, down) < 12
            };
            ink[(y * w + x) as usize] = beside || stacked;
        }
    }
    let mut found = shapes(&mut ink, w, h);
    for mark in &mut found {
        mark.left += from;
        mark.right += from;
    }
    found
}

/// The connected shapes of `ink`, `w` by `h`, all but specks.
fn shapes(ink: &mut [bool], w: i32, h: i32) -> Vec<Mark> {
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
            found.push(mark);
        }
    }
    found
}

/// The middle of the window's own buttons as drawn, where all three are.
pub(super) fn glyphs_middle(picture: &Picture, scale: f32) -> Option<i32> {
    drawn_buttons(picture, scale).filter(|(.., count)| *count == 3).map(|(_, middle, _)| middle)
}

/// The window's own buttons as drawn: where they start, their middle and how many were found.
fn drawn_buttons(picture: &Picture, scale: f32) -> Option<(i32, i32, usize)> {
    let (usual, arranged) = (usual_buttons(picture, scale), arranged_buttons(picture, scale));
    match (usual, arranged) {
        // Icons of the app's in the row below may lie just as the buttons of most: a dash, something
        // and a cross above them are the window's.
        (Some((_, row, 3)), Some((_, above, _))) if row - above > (6.0 * scale) as i32 => arranged,
        (Some((.., 3)), _) => usual,
        _ => arranged.or(usual),
    }
}

/// The three buttons by how they lie, of any size, strength and distance: a dash, something and a
/// cross, level and as far from each other, up to the right end. No two apps draw them the same,
/// and this is what they all have.
fn arranged_buttons(picture: &Picture, scale: f32) -> Option<(i32, i32, usize)> {
    let px = |dip: f32| (dip * scale).round() as i32;
    let from = (picture.width - px(260.0)).max(0);
    let (w, h) = (picture.width - from, px(62.0).min(picture.height));
    let mut ink = Vec::with_capacity((w * h).max(0) as usize);
    for y in 0..h {
        // What most of the row has is the bar.
        let mut row: Vec<u32> = (0..w).map(|x| picture.at(from + x, y) & 0xFF_FFFF).collect();
        row.sort_unstable();
        let bar = row
            .chunk_by(|a, b| a == b)
            .max_by_key(|same| same.len())
            .map_or(0, |same| same[0]);
        // The line around the window is not the app's, and would tie what is beside it together.
        let inside = |x: i32| y >= 2 && x + 2 < w;
        ink.extend((0..w).map(|x| inside(x) && difference(picture.at(from + x, y), bar) > 36));
    }
    let drawn = ink.clone();
    let at = |x: i32, y: i32| drawn[(y * w + x) as usize];
    let marks = joined(shapes(&mut ink, w, h));
    let alike = |a: i32, b: i32| a * 5 >= b * 2 && a <= b * 2;
    for close in marks.iter().filter(|mark| mark.width() >= 4 && crosses(mark, (w, h), at)) {
        let size = close.width();
        let (x, y) = (close.center_x(), close.center_y());
        for dash in &marks {
            let step = (x - dash.center_x()) / 2;
            let slack = (step / 10).max(2);
            let flat = dash.height() <= (dash.width() / 4).max(2);
            // Each is in the middle of its button, and the last one is at the end of the bar.
            let last = (w - x) * 5 >= step && (w - x) <= step + slack;
            if step * 2 < size * 3
                || !last
                || !flat
                || !alike(dash.width(), size)
                || !(close.top - 2..=close.bottom + 2).contains(&dash.center_y())
            {
                continue;
            }
            let between = marks.iter().any(|mark| {
                (mark.center_x() - (x - step)).abs() <= slack
                    && (mark.center_y() - y).abs() <= (size / 2).max(2)
                    && alike(mark.width(), size)
                    && alike(mark.height(), size)
            });
            if between {
                return Some(((from + dash.center_x() - step / 2).max(0), y, 3));
            }
        }
    }
    None
}

/// Shapes a pixel or so apart are of one drawing, as the two sheets of the button that restores.
fn joined(mut marks: Vec<Mark>) -> Vec<Mark> {
    let mut n = 0;
    while n < marks.len() {
        let one = marks[n];
        let other = (n + 1..marks.len()).find(|&other| {
            let other = marks[other];
            other.left <= one.right + 1
                && one.left <= other.right + 1
                && other.top <= one.bottom + 1
                && one.top <= other.bottom + 1
        });
        let Some(other) = other else {
            n += 1;
            continue;
        };
        let other = marks.swap_remove(other);
        marks[n] = Mark {
            left: one.left.min(other.left),
            top: one.top.min(other.top),
            right: one.right.max(other.right),
            bottom: one.bottom.max(other.bottom),
            pixels: one.pixels + other.pixels,
        };
        // Larger now, it may touch one that was looked at already.
        n = 0;
    }
    marks
}

/// The same by what most apps have: glyphs of about 10 points, 46 from one to the next.
fn usual_buttons(picture: &Picture, scale: f32) -> Option<(i32, i32, usize)> {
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

/// The first column at the left end with nothing but the bar in it.
fn plain_end(picture: &Picture, height: i32, scale: f32) -> Option<i32> {
    // A thin line of another colour along the window's edge, its rim, is no part of the bar: the
    // bar is as it is a little further in too.
    let middle = height / 2;
    let bar = |x: i32| {
        picture.plain(x, 4, height - 3)
            && (1..=2).all(|by| difference(picture.at(x, middle), picture.at(x + by, middle)) <= 2)
    };
    (2..(14.0 * scale) as i32).find(|&x| bar(x))
}

/// The colours of the bar at its left end, from the top down.
pub(super) fn left_ink(picture: &Picture, height: i32, scale: f32) -> Option<Vec<u32>> {
    plain_end(picture, height, scale).map(|x| picture.column(x, height))
}

/// The colour of the bar in every column of `picture`: that of each free one as it is, and between
/// two of them, where something is drawn, the steps from one to the other. `behind` are the free ones among the window's buttons.
/// With none free it is `end`, that of the left end, all over.
fn tint(
    picture: &Picture,
    middle: i32,
    plain: &[(i32, i32)],
    behind: &[i32],
    end: u32,
) -> Vec<u32> {
    let free = plain.iter().flat_map(|&(from, to)| from + 1..to - 1);
    let known: Vec<(i32, u32)> = free
        .chain(behind.iter().copied())
        .map(|x| (x, picture.at(x, middle) | 0xFF00_0000))
        .collect();
    let mut after = 0;
    (0..picture.width)
        .map(|x| {
            while after < known.len() && known[after].0 < x {
                after += 1;
            }
            match (after.checked_sub(1).map(|n| known[n]), known.get(after)) {
                (Some((a, from)), Some(&(b, to))) => mix(from, to, (x - a) as f32 / (b - a).max(1) as f32),
                (Some((_, ink)), None) | (None, Some(&(_, ink))) => ink,
                (None, None) => end | 0xFF00_0000,
            }
        })
        .collect()
}

fn mix(from: u32, to: u32, part: f32) -> u32 {
    let channel = |shift: u32| {
        let (a, b) = (((from >> shift) & 255) as f32, ((to >> shift) & 255) as f32);
        ((a + (b - a) * part).round() as u32) << shift
    };
    0xFF00_0000 | channel(0) | channel(8) | channel(16)
}

/// Whether the app has traffic lights of its own at the left end (by its theme or by a style of
/// the user's): three discs of one size, evenly apart.
pub(super) fn has_own_lights(picture: &Picture, scale: f32) -> bool {
    let px = |dip: f32| (dip * scale).round() as i32;
    let (w, h) = (px(120.0).min(picture.width), px(60.0).min(picture.height));
    let edge = px(2.0);
    if w <= edge || h <= edge {
        return false;
    }
    let mut ink: Vec<bool> = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .map(|(x, y)| y >= 3 && x > edge && difference(picture.at(x, y), picture.at(edge, y)) > 24)
        .collect();
    let mut discs: Vec<Mark> = shapes(&mut ink, w, h)
        .into_iter()
        .filter(|m| {
            let box_of = m.width() * m.height();
            (px(8.0)..=px(18.0)).contains(&m.width())
                && (m.width() - m.height()).abs() <= px(1.0).max(1)
                // A disc fills this much of the square around it; an icon or a letter does not.
                && (box_of * 68..=box_of * 90).contains(&(m.pixels * 100))
        })
        .collect();
    discs.sort_by_key(|m| m.left);
    discs.windows(3).any(|three| {
        let apart = [three[1].left - three[0].left, three[2].left - three[1].left];
        (px(14.0)..=px(34.0)).contains(&apart[0])
            && (apart[0] - apart[1]).abs() <= px(1.0).max(1)
            && three.iter().all(|m| {
                (m.center_y() - three[0].center_y()).abs() <= 1
                    && (m.width() - three[0].width()).abs() <= px(1.0).max(1)
            })
    })
}

/// The middle row of what is drawn from `from` to `to`: half of its upright strokes are above.
/// `None` with next to nothing there.
fn middle_of_ink(picture: &Picture, height: i32, from: i32, to: i32) -> Option<i32> {
    let rows: Vec<usize> = (3..height - 3)
        .map(|y| {
            (from.max(1)..to)
                .filter(|&x| difference(picture.at(x, y), picture.at(x - 1, y)) > 60)
                .count()
        })
        .collect();
    let all: usize = rows.iter().sum();
    if all < 24 {
        return None;
    }
    let mut above = 0;
    rows.iter()
        .position(|row| {
            above += row;
            above * 2 >= all
        })
        .map(|row| row as i32 + 3)
}

/// Whether there are tabs at the left end of the bar, seen between two rows: after the name of one
/// comes some space and the cross that closes it.
fn has_tabs(picture: &Picture, top: i32, bottom: i32, buttons: i32, scale: f32) -> bool {
    let px = |dip: f32| (dip * scale).round() as i32;
    let to = px(520.0).min(buttons).min(picture.width - 1);
    if bottom >= picture.height {
        return false;
    }
    let mut free = 0;
    (2..to).any(|x| {
        let across = difference(picture.at(x, top), picture.at(x - 1, top)) <= 10;
        if across && picture.plain(x, top, bottom) {
            free += 1;
            return false;
        }
        std::mem::take(&mut free) >= px(6.0) && is_cross(picture, x, (top, bottom), scale)
    })
}

/// Whether the next thing drawn from `x` on, between two rows, is a small cross.
fn is_cross(picture: &Picture, x: i32, (top, bottom): (i32, i32), scale: f32) -> bool {
    let px = |dip: f32| (dip * scale).round() as i32;
    let from = (x - 2).max(1);
    let (w, h) = (px(24.0).min(picture.width - from), bottom - top);
    if w < 4 || h < 4 {
        return false;
    }
    let mut ink: Vec<bool> = (0..h)
        .flat_map(|y| (0..w).map(move |x| (x, y)))
        .map(|(x, y)| {
            difference(picture.at(from + x, top + y), picture.at(from, top + y)) > 60
        })
        .collect();
    let drawn = ink.clone();
    let shapes = shapes(&mut ink, w, h);
    let Some(mark) = shapes.iter().min_by_key(|mark| mark.left) else {
        return false;
    };
    (px(5.0)..=px(13.0)).contains(&mark.width())
        && crosses(mark, (w, h), |x, y| drawn[(y * w + x) as usize])
}

/// Whether `mark` is a cross, in a picture `w` by `h` that is drawn on where `at` says.
fn crosses(mark: &Mark, (w, h): (i32, i32), at: impl Fn(i32, i32) -> bool) -> bool {
    let (mw, mh) = (mark.width(), mark.height());
    let near = |x: i32, y: i32| {
        (-1..=1)
            .flat_map(|dy| (-1..=1).map(move |dx| (x + dx, y + dy)))
            .any(|(x, y)| (0..w).contains(&x) && (0..h).contains(&y) && at(x, y))
    };
    let (left, right) = (mark.left, mark.right - 1);
    let (up, down) = (mark.top, mark.bottom - 1);
    let (mx, my) = (mark.center_x(), mark.center_y());
    (mw - mh).abs() <= (mw / 10).max(1)
        && near(mx, my)
        && [(left, up), (right, up), (left, down), (right, down)]
            .iter()
            .all(|&(x, y)| near(x, y))
        && !at(mx, up)
        && !at(mx, down)
        && !at(left, my)
        && !at(right, my)
}

/// Where a box starts that lies over the bar and goes on below it, as a palette or a search does:
/// its sides cross the end of the bar, and do not come from the top of the window as a line
/// between two columns of the app would.
pub(super) fn across(picture: &Picture, height: i32, scale: f32) -> Option<i32> {
    let px = |dip: f32| (dip * scale).round() as i32;
    let (top, bottom) = ((height - px(8.0)).max(5), height + px(14.0));
    if bottom >= picture.height {
        return None;
    }
    let side = |x: &i32| {
        let edge = |y: i32| difference(picture.at(*x, y), picture.at(*x - 1, y)) > 8;
        (top..bottom).all(edge) && !(1..4).all(edge)
    };
    let first = (px(4.0)..picture.width - px(4.0)).find(side)?;
    (first + px(160.0)..picture.width - px(4.0))
        .any(|x| side(&x))
        .then_some(first)
}

/// Whether something drawn in the first `to` columns of the bar goes on below it, at least `least`
/// columns wide: at the end of the bar it is not of the bar's colour, and past it not of what the app
/// has below the bar where the bar ends with nothing drawn. A line under all of the bar is no such
/// thing: there is nowhere the bar ends with nothing drawn.
fn goes_on_below(picture: &Picture, to: i32, height: i32, bars: &[u32], least: i32) -> bool {
    let (inside, past, deeper) = (height - 2, height + 1, height + 6);
    let to = to.min(picture.width);
    if to <= least || inside < 1 || deeper >= picture.height {
        return false;
    }
    let of_bar = |ink: u32| bars.iter().any(|bar| difference(ink, *bar) <= 26);
    // What the app has below the bar, where the bar ends with nothing drawn: some of it is enough.
    let ground: Vec<u32> = (1..to)
        .step_by(4)
        .filter(|x| of_bar(picture.at(*x, inside)))
        .map(|x| picture.at(x, past))
        .collect();
    if ground.is_empty() {
        return false;
    }
    let of_ground = |ink: u32| {
        let alike = ground.iter().filter(|it| difference(ink, **it) <= 16).count();
        alike * 4 >= ground.len()
    };
    let crosses = |x: i32| {
        !of_bar(picture.at(x, inside))
            && !of_ground(picture.at(x, past))
            && !of_ground(picture.at(x, deeper))
    };
    let mut run = 0;
    (1..to).any(|x| {
        run = if crosses(x) { run + 1 } else { 0 };
        run >= least
    })
}

/// Reads the bar in `picture`. `shift` is how much room the traffic lights take, `scale` the
/// size of one point, `before` what is shown now (how much of it is moved is kept while it fits), and `drags` tells whether the app lets the window be dragged by a place
/// of the bar (`None` when it does not say). `None` when the window has no buttons of its own.
#[cfg(test)]
pub(super) fn read(
    picture: &Picture,
    told: Told,
    shift: i32,
    scale: f32,
    before: Option<&Reading>,
    drags: impl Fn(i32) -> Option<bool>,
) -> Option<Reading> {
    read_bar(picture, told, shift, scale, before, drags).ok()
}

/// Why a bar is not one to put the marbles on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unread {
    /// No buttons of its own, or too little of it to tell yet.
    Nothing,
    /// What is at its start goes on below it, and moved over for the marbles it would be torn in
    /// two: the window keeps its own buttons, whatever was seen of it before it was drawn.
    NoRoom,
}

/// As [`read`], and why when it is not a bar for the marbles.
pub(super) fn read_bar(
    picture: &Picture,
    told: Told,
    shift: i32,
    scale: f32,
    before: Option<&Reading>,
    drags: impl Fn(i32) -> Option<bool>,
) -> Result<Reading, Unread> {
    let px = |dip: f32| (dip * scale).round() as i32;
    let width = picture.width;
    if width < shift * 3 || picture.height < px(22.0) {
        return Err(Unread::Nothing);
    }
    let mut drawn = drawn_buttons(picture, scale);
    // One mark alone, in a window that should have more, is some icon of the app's where nothing is
    // said of buttons, and below where they are said to be.
    let astray = |middle: i32| told.buttons.is_none_or(|(_, bottom)| middle > bottom);
    if told.many && drawn.is_some_and(|(_, middle, count)| count == 1 && astray(middle)) {
        drawn = None;
    }
    // What was seen of its buttons is still so when they are out of sight, as under a picture the
    // app shows over all of its window. The bar stays as it was, all but its colours.
    let there = before.and_then(|before| before.out_of_sight(picture, told, shift, scale));
    if there.is_some() {
        drawn = None;
    }
    let gone = there.map_or([false; 2], |there| there.map(|there| there == There::Else));
    let hidden = before.filter(|_| there.is_some());
    // An app that tells of its buttons does so with the bar there, and has another if it says so.
    let held = hidden.filter(|_| !told.exact || gone.contains(&true));
    let all_drawn = drawn.filter(|(.., count)| *count == 3 && !told.standard).map(|(_, middle, _)| middle);
    let tallest = px(118.0).min(picture.height);
    let mut height = told.buttons.map_or(px(32.0), |(_, bottom)| bottom);
    let (mut buttons, mut middle) = match told.buttons {
        Some((left, _)) => (left, height / 2),
        None if held.is_some() => (0, 0),
        None => (drawn.ok_or(Unread::Nothing)?.0, height / 2),
    };
    if let Some((left, center, _)) = drawn {
        middle = center;
        if told.exact || told.standard {
            // Never less than what answers as a button: an app may draw its glyphs near the top of
            // buttons that go on further down, and what is left out there is still pressed.
            if (center * 2 - height).abs() <= px(14.0) && !told.standard {
                height = height.max(center * 2);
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
        // The buttons of a maximized window may not be in the middle of its bar.
        let least = if told.exact { height } else { (middle + px(9.0)).min(height) };
        height = end_of_bar(picture, (least, height), tallest, px(REACH), buttons);
    }
    if let Some(before) = held {
        (height, middle, buttons) = (before.height, before.middle, before.buttons);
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

    let behind = behind_buttons(picture, (buttons, height), middle, px(3.0));
    let end = plain_end(picture, height, scale);
    // The bar may have a colour over each column of the app: any of them is the bar.
    let bars = [behind, (buttons - px(5.0)).max(0), end.unwrap_or(behind)]
        .map(|x| picture.at(x, middle));
    // An empty tab looks like an empty bar; only the bar drags the window.
    let says = plain.iter().any(|(a, b)| drags((a + b) / 2) == Some(true));
    // Inside of a tab there is room that looks the same, up to the cross that closes it.
    let in_a_tab = |end: i32| is_cross(picture, end, (4, height - 3), scale);
    let room_at = |&&(a, b): &&(i32, i32)| {
        let ink = picture.at(a + 3, middle);
        b - a >= shift + px(6.0)
            && bars.iter().any(|bar| difference(ink, *bar) < 26)
            && if says {
                [4, shift / 2, shift]
                    .iter()
                    .all(|at| drags(a + at) == Some(true))
            } else {
                !in_a_tab(b)
            }
    };
    // Level with what is beside them: up to the first wide gap after something is drawn.
    let gaps = plain
        .iter()
        .filter(|(a, b)| b - a >= px(40.0) && *a > px(14.0))
        .map(|(a, _)| *a);
    let beside = gaps
        .chain([buttons])
        .map(|to| to.min(px(460.0)))
        .find_map(|to| middle_of_ink(picture, height, px(6.0), to));
    // Moved up to its end, a bar with tabs needs no other look when one opens or closes: what is
    // seen of it is what the app draws at that moment.
    let level = beside.unwrap_or(middle);
    let tabs = !told.standard
        && has_tabs(picture, (level - px(8.0)).max(3), level + px(8.0), buttons, scale);
    let room = match plain.first() {
        _ if tabs => Room::Whole,
        Some(&(a, b)) if a <= 3 && b >= shift + 2 => Room::Free,
        _ => plain
            .iter()
            .find(room_at)
            // An app may keep to itself bar that is as free: moving into it leaves the rest of
            // the bar over what it belongs to.
            .or_else(|| {
                plain.iter().find(|&&(a, b)| {
                    let ink = picture.at(a + 3, middle);
                    b - a >= shift + px(6.0)
                        && a < width / 2
                        && bars.iter().any(|bar| difference(ink, *bar) <= 6)
                        && !in_a_tab(b)
                })
            })
            .map_or(Room::Whole, |&(a, _)| Room::Piece(a + 3)),
    };
    let room = match (before.map(Reading::cut), room) {
        (Some(cut), Room::Whole | Room::Piece(_))
            if !tabs && cut > 0 && still_fits(picture, cut, shift, height, middle, &bars, px(22.0)) =>
        {
            Room::Piece(cut)
        }
        _ => room,
    };
    let (room, tabs) = held.map_or((room, tabs), |before| (before.room, before.tabs));
    // What is moved over for the marbles is only as tall as the bar: something there that goes on
    // below it would be torn in two, its top beside the marbles and the rest under them.
    let moved = match room {
        Room::Free => 0,
        Room::Piece(cut) => cut,
        Room::Whole => buttons,
    };
    if held.is_none() && !tabs && !told.standard && goes_on_below(picture, moved, height, &bars, px(12.0)) {
        return Err(Unread::NoRoom);
    }
    // The lights are at the left end, and so is the colour behind them.
    let left = end.unwrap_or(match room {
        Room::Free => px(10.0),
        Room::Piece(cut) => cut + px(6.0),
        Room::Whole => behind,
    });
    if !told.standard
        && held.is_none()
        && let Some(ink) = beside
        && (ink - middle).abs() > px(2.0)
        && (ink - middle).abs() <= px(16.0)
    {
        middle = ink.clamp(px(7.0), height - px(7.0));
    }
    let mut pictured =
        [left, behind].map(|x| !told.standard && is_pictured(picture, x, height));
    let between = if pictured[1] {
        Vec::new()
    } else {
        between_buttons(picture, (buttons, behind), (middle, height), px(3.0))
    };
    // A picture has no colour to go on with over the buttons: one row of it drawn out is stripes. The
    // other end is still the bar, or it is one colour for all.
    let [left_ink, right_ink] = [left, behind].map(|x| picture.column(x, height));
    let (left_ink, right_ink) = match pictured {
        [false, false] => (left_ink, right_ink),
        [false, true] => (left_ink.clone(), left_ink),
        [true, false] => (right_ink.clone(), right_ink),
        [true, true] => (flat(&left_ink), flat(&right_ink)),
    };
    let tint = tint(picture, middle, &plain, &between, left_ink[middle as usize]);
    let mut live = [(left, 0, shift + px(2.0)), (behind, buttons, width)]
        .map(|(x, from, to)| same_around(picture, (x, middle), height, &tint[from as usize..to as usize]));
    for (end, there) in there.into_iter().flatten().enumerate() {
        // Nor is it known what colour the bar has under that, but where all of it has another now. Only
        // a place known to have nothing in it is good to be shown live later too.
        if there == There::Else {
            (live[end], pictured[end]) = (None, true);
        } else if let Some(before) = held {
            live[end] = live[end].and(before.live[end]);
            pictured[end] |= there == There::Bar && live[end].is_none();
        }
    }
    let under_lights = if gone[0] {
        (0..height).flat_map(|y| (0..shift).map(move |x| picture.at(x, y) | 0xFF00_0000)).collect()
    } else {
        Vec::new()
    };
    let frosted = if gone == [true; 2] { frosted(picture, height) } else { Vec::new() };
    Ok(Reading {
        width,
        height,
        middle,
        buttons,
        room,
        live,
        even: held.is_none_or(|before| before.even)
            && (2..height).all(|y| difference(picture.at(left, y), picture.at(behind, y)) == 0),
        left_ink,
        right_ink,
        tint,
        plain,
        across: held.map_or_else(|| across(picture, height, scale), |before| before.across),
        tabs,
        edge: held.map_or(end, |before| before.edge),
        drawn: all_drawn.or(hidden.and_then(|before| before.drawn)),
        pictured,
        gone,
        under_lights,
        frosted,
    })
}

/// The first `height` rows of a picture as they are seen through frosted glass: one colour a column.
fn frosted(picture: &Picture, height: i32) -> Vec<u32> {
    let columns: Vec<u32> = (0..picture.width).map(|x| mean(&picture.column(x, height))).collect();
    let around = height.max(1) as usize;
    // Twice over there are no edges left of the first time.
    (0..2).fold(columns, |ink, _| {
        let near = |x: usize| x.saturating_sub(around)..(x + around + 1).min(ink.len());
        (0..ink.len()).map(|x| mean(&ink[near(x)])).collect()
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
    bars: &[u32],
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
        && bars
            .iter()
            .any(|bar| difference(picture.at(cut + 3, middle), *bar) < 26)
        && !clear((cut - near).max(2), cut - 4)
}

/// Where the bar ends, at or a little below `height`: the first row that is one smooth colour up
/// to the window's buttons, as the tab in use goes down to the end wherever it is. An app with
/// columns below its bar has none, and half the way has to do.
fn end_of_bar(
    picture: &Picture,
    (least, height): (i32, i32),
    tallest: i32,
    reach: i32,
    buttons: i32,
) -> i32 {
    let half = (picture.width / 2).max(200).min(picture.width);
    let first = |to: i32| {
        (height..=(height + reach).min(tallest - 1)).find(|&y| {
            let from = past_fade(picture, y, 7, to);
            (from..to).all(|x| difference(picture.at(x, y), picture.at(x - 1, y)) <= 6)
        })
    };
    // What is below has another colour, at both ends of the bar: that may be sooner too.
    let ends = [3, buttons - 4];
    let below = (least.max(1)..(height + reach).min(tallest)).find(|&y| {
        let other = |&x: &i32| difference(picture.at(x, y), picture.at(x, y - 1)) > 12;
        ends.iter().all(other)
    });
    let smooth = first(buttons).or_else(|| first(half));
    let end = match (smooth, below) {
        (Some(smooth), Some(below)) => smooth.min(below),
        (smooth, below) => smooth.or(below).unwrap_or(height),
    };
    panels_begin(picture, least, end, buttons).unwrap_or(end)
}

/// Whether the bar goes on in the rows `from` one up to another: no line or other colour begins in them
/// at either of its ends.
pub(super) fn goes_on(picture: &Picture, (from, to): (i32, i32), buttons: i32) -> bool {
    (from.max(1)..to.min(picture.height)).all(|y| {
        [3, buttons - 4].iter().all(|&x| difference(picture.at(x, y), picture.at(x, y - 1)) <= 12)
    })
}

/// Where a row settles, from `x` on, past the fade that a round corner of what lies below the bar
/// starts its first row with: from the bar's colour to its own a step at a time, every step the same
/// way. Anything else drawn there is no fade, and the row settles where it is.
fn past_fade(picture: &Picture, y: i32, x: i32, to: i32) -> i32 {
    let light = |x: i32| {
        let ink = picture.at(x, y);
        [0, 8, 16].map(|shift| i64::from((ink >> shift) & 255)).iter().sum::<i64>()
    };
    let way = (light(x) - light(x - 1)).signum();
    (x..to)
        .find(|&x| {
            difference(picture.at(x, y), picture.at(x - 1, y)) <= 6
                || (light(x) - light(x - 1)).signum() != way
        })
        .unwrap_or(to)
}

/// Where the panels below the bar begin, before its `end`: most of the bar's own colour gives way to
/// another at one row. They may start a little way in, so nothing changes at the ends of the bar;
/// and what is under a tab is the bar again.
fn panels_begin(picture: &Picture, from: i32, end: i32, buttons: i32) -> Option<i32> {
    let (left, right) = (7, buttons - 7);
    // A row sooner is only how the edge is drawn.
    (from.max(6)..end - 1).find(|&y| {
        let gives_way = |&x: &i32| {
            let (bar, over) = (picture.at(x, 3), picture.at(x, y - 1));
            y + 2 < picture.height
                && difference(over, bar) <= 6
                && difference(picture.at(x, y), over) > 4
                && difference(picture.at(x, y + 2), bar) > 12
        };
        (left..right).filter(gives_way).count() as i32 * 2 > right - left
    })
}

/// The columns among the window's own buttons that have nothing but the bar, with `behind`, the one
/// its colour is taken from.
fn between_buttons(
    picture: &Picture,
    (buttons, behind): (i32, i32),
    (middle, height): (i32, i32),
    skip: i32,
) -> Vec<i32> {
    let mut found = follow_the_bar(picture, buttons, (middle, height), skip).unwrap_or_default();
    found.extend((behind >= buttons).then_some(behind));
    found.sort_unstable();
    found.dedup();
    found
}

/// The columns from its buttons on that go on as the bar is right before them. `None` when something
/// is drawn there, so that nobody can tell.
///
/// A button has a ground of its own as the pointer is on it, and for a moment after, and in some apps
/// all of them have one as their window is in front: it is the bar but for a shade, from one end of
/// the button to the other. So the bar is followed from before them on, and what does not go on from
/// there as it was is left out.
fn follow_the_bar(
    picture: &Picture,
    buttons: i32,
    (middle, height): (i32, i32),
    skip: i32,
) -> Option<Vec<i32>> {
    let ink = |x: i32| picture.at(x, middle);
    // What is drawn has softer edges, which are none of the bar.
    let free = |x: i32| {
        x > 1
            && x < picture.width - 3
            && picture.plain(x, 4, height - 3)
            && difference(ink(x), ink(x - 1)) <= 6
            && difference(ink(x + 1), ink(x)) <= 6
    };
    let step = |a: u32, b: u32| {
        [0, 8, 16].map(|at| ((a >> at) & 255).abs_diff((b >> at) & 255)).into_iter().fold(0, u32::max)
    };
    let before = (buttons - 4 * skip..buttons - 1).rev().find(|&x| free(x))?;
    let (mut last, mut at, mut lit) = (ink(before), before, false);
    let mut found = Vec::new();
    for x in (buttons - 1..picture.width - skip).filter(|&x| free(x)) {
        // Over a glyph the bar may have gone on a little; from one column to the next it has not.
        let most = if x - at > 2 && !lit { 2 } else { 1 };
        lit = step(ink(x), last) > most;
        if !lit {
            (last, at) = (ink(x), x);
            if x >= buttons {
                found.push(x);
            }
        }
    }
    Some(found)
}

/// The columns around `x` that have nothing but the bar in them and are all the same, if the bar
/// has that colour all over `tint`.
fn same_around(
    picture: &Picture,
    (x, middle): (i32, i32),
    height: i32,
    tint: &[u32],
) -> Option<(i32, i32)> {
    const WIDE: i32 = 6;
    let same = |other: i32| {
        (2..picture.width - 2).contains(&other)
            && (1..height).all(|y| difference(picture.at(other, y), picture.at(x, y)) == 0)
    };
    let ink = picture.at(x, middle);
    if !picture.plain(x, 4, height - 3) || tint.iter().any(|at| difference(*at, ink) > 0) {
        return None;
    }
    let from = (1..WIDE).take_while(|n| same(x - n)).last().map_or(x, |n| x - n);
    let to = (1..WIDE).take_while(|n| same(x + n)).last().map_or(x, |n| x + n);
    // What is right beside it is left out: Windows blends what it stretches with that.
    (to - from >= 4).then_some((from + 1, to - from - 1))
}

/// A column with nothing but the bar behind the window's own buttons. One is taken from each
/// button and the one in between is kept, so a lit close button does not count.
///
/// The buttons may have a ground of their own, less tall than the bar and lighter: that is theirs
/// and goes with them. The bar is then as it is right before them.
fn behind_buttons(
    picture: &Picture,
    (buttons, height): (i32, i32),
    middle: i32,
    skip: i32,
) -> i32 {
    if let Some(bar) = follow_the_bar(picture, buttons, (middle, height), skip) {
        // With a ground under all of them there is none.
        return bar.get(bar.len() / 2).copied().unwrap_or_else(|| {
            let whole = |x: &i32| *x > 2 && picture.plain(*x, 4, height - 3);
            (buttons - 4 * skip..buttons - 1).rev().find(whole).unwrap_or(buttons - 4)
        });
    }
    let each = ((picture.width - buttons) / 3).max(1);
    let bottom = (2 * middle - 2).min(picture.height);
    let whole = |x: i32| picture.plain(x, 4, height - 3);
    let mut found: Vec<i32> = (0..3)
        .filter_map(|button| {
            let start = buttons + each * button;
            (start + skip..start + each / 2)
                .find(|&x| x < picture.width - 3 && picture.plain(x, 4, bottom))
        })
        .collect();
    if found.iter().any(|&x| !whole(x)) {
        let before = (1..=each).map(|n| buttons - n).find(|&x| x > 2 && whole(x));
        found.retain(|&x| whole(x));
        if let Some(before) = before.filter(|_| found.is_empty()) {
            return before;
        }
    }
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
pub(super) mod tests {
    use super::*;

    const BAR: u32 = 0x202124;
    const INK: u32 = 0xF0F0F0;
    const SHIFT: i32 = 70;

    pub struct Draw(pub(in super::super) Picture);

    impl Draw {
        pub fn bar(width: i32, height: i32) -> Self {
            let mut draw = Self(Picture {
                pixels: vec![BAR; (width * 140) as usize],
                width,
                height: 140,
            });
            draw.fill(0, height, width, 140, 0x101010);
            draw
        }

        pub fn fill(&mut self, left: i32, top: i32, right: i32, bottom: i32, ink: u32) {
            for y in top..bottom {
                for x in left..right {
                    self.0.pixels[(y * self.0.width + x) as usize] = ink;
                }
            }
        }

        /// Minimize, zoom and close, the last one centered `step / 2` from the right end.
        fn buttons(self, middle: i32, step: i32, size: i32) -> Self {
            self.buttons_in(INK, middle, step, size)
        }

        fn buttons_in(mut self, ink: u32, middle: i32, step: i32, size: i32) -> Self {
            let half = size / 2;
            let close = self.0.width - step / 2;
            for n in -half..=half {
                for x in [close + n, close - n] {
                    self.fill(x, middle + n, x + 1, middle + n + 1, ink);
                }
            }
            let (l, r) = (close - step - half, close - step + half);
            let (t, b) = (middle - half, middle + half);
            self.fill(l, t, r, t + 1, ink);
            self.fill(l, b, r + 1, b + 1, ink);
            self.fill(l, t, l + 1, b, ink);
            self.fill(r, t, r + 1, b, ink);
            let dash = close - 2 * step;
            self.fill(dash - half, middle, dash + half, middle + 1, ink);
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
        many: true,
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
        let before = look(&bar(120), SILENT);
        let shown = before.cut();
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
        let kept = read(&draw.0, SILENT, SHIFT, 1.0, Some(&before), silent).unwrap();
        assert_eq!(kept.room, Room::Piece(shown));
        // Something really there does move it, and less of it too.
        let more = read(&bar(170).0, SILENT, SHIFT, 1.0, Some(&before), silent).unwrap();
        assert!(more.cut() > shown);
        let less = read(&bar(60).0, SILENT, SHIFT, 1.0, Some(&before), silent).unwrap();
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
            many: true,
        };
        let read = read(&draw.0, told, SHIFT, 1.0, None, drags).unwrap();
        assert!(
            matches!(read.room, Room::Piece(cut) if cut > 318),
            "{:?}",
            read.room
        );
    }

    /// The start of a bar that goes on below it, as a picture of someone beside their name, cannot
    /// be moved over for the marbles: what is below the bar would stay where it is.
    #[test]
    fn what_goes_on_below_the_bar_is_not_moved() {
        let told = Told { buttons: Some((147, 30)), exact: true, standard: false, many: true };
        let mut picture = Draw::bar(300, 30);
        picture.fill(8, 6, 56, 56, 0x3A3A3A);
        let picture = picture.words(64, 140, 15).buttons(15, 28, 8);
        let no_room = read_bar(&picture.0, told, SHIFT, 1.0, None, silent);
        assert_eq!(no_room.err(), Some(Unread::NoRoom));
        // A face, of many colours.
        let mut face = Draw::bar(300, 30);
        for y in 4..44 {
            let ink = [0xC0_4030, 0x60_2018, 0xE0_A080, 0x30_1010][(y / 3 % 4) as usize];
            face.fill(6, y, 46, y + 1, ink);
        }
        let face = face.words(56, 120, 15).buttons(15, 28, 8);
        assert_eq!(read(&face.0, told, SHIFT, 1.0, None, silent), None);
        // Something that ends in the bar is moved, and so is a line that ends the whole bar.
        let mut icon = Draw::bar(300, 30);
        icon.fill(8, 6, 26, 24, 0x3A3A3A);
        let icon = icon.words(64, 140, 15).buttons(15, 28, 8);
        assert!(read(&icon.0, told, SHIFT, 1.0, None, silent).is_some());
        let mut line = Draw::bar(300, 30);
        line.fill(0, 28, 300, 30, 0x3A3A3A);
        line.fill(0, 30, 300, 140, 0x3A3A3A);
        let line = line.words(8, 60, 15).buttons(15, 28, 8);
        assert!(read(&line.0, told, SHIFT, 1.0, None, silent).is_some());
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
            many: true,
        };
        let read = look(&draw, told);
        assert!(
            read.right_ink.iter().all(|ink| ink & 0xFF_FFFF == BAR),
            "{:x?}",
            read.right_ink
        );
    }

    /// The Task Manager, not maximized: its glyphs are near the top of a tall bar, and its
    /// buttons go on below them.
    #[test]
    fn all_that_answers_as_a_button_is_covered() {
        let draw = Draw::bar(986, 48).words(60, 180, 26).buttons(15, 46, 10);
        let told = Told { buttons: Some((846, 42)), exact: true, standard: false, many: true };
        let read = look(&draw, told);
        assert!(read.height >= 42, "{} leaves some of it to be pressed", read.height);
        assert!(read.height <= 48, "{} goes over what is below", read.height);
    }

    /// The Task Manager, looked at as the red of its close button went.
    #[test]
    fn a_button_that_was_lit_gives_the_bar_none_of_its_colour() {
        let told = Told { buttons: Some((862, 42)), exact: true, standard: false, many: true };
        for (shade, name) in [(0x24_2020, "nearly gone"), (0x30_1E1E, "red"), (0x2D_2D2D, "grey")] {
            for button in 0..3 {
                let mut draw = Draw::bar(1000, 48);
                draw.fill(0, 0, 1000, 48, 0x20_2020);
                draw.fill(862 + 46 * button, 0, 862 + 46 * (button + 1), 42, shade);
                let seen = look(&draw.words(60, 180, 26).buttons(15, 46, 10), told);
                assert!(
                    seen.tint.iter().all(|ink| *ink == 0xFF20_2020),
                    "{name} on {button}: {:x?}",
                    seen.tint.iter().find(|ink| **ink != 0xFF20_2020)
                );
                assert!(seen.right_ink.iter().all(|ink| *ink == 0xFF20_2020), "{name} {button}");
            }
        }
    }

    /// The Task Manager in front: its buttons answer as far down as their ground goes, so that there
    /// is nothing of the bar below them to tell the two apart by.
    #[test]
    fn a_ground_as_tall_as_the_buttons_is_not_the_bar() {
        let told = Told { buttons: Some((796, 31)), exact: true, standard: false, many: true };
        for (ground, name) in [(0x26_2B34, "a shade"), (0x1E_232C, "a little"), (0x5A_5A5A, "a lot")] {
            let mut draw = Draw::bar(936, 48);
            draw.fill(0, 0, 936, 48, 0x1B_2029);
            draw.fill(796, 0, 936, 31, ground);
            let seen = look(&draw.words(88, 250, 24).buttons(15, 46, 10), told);
            let off = |ink: &&u32| **ink != 0xFF1B_2029;
            assert_eq!(seen.right_ink.iter().find(off), None, "{name}");
            assert_eq!(seen.tint.iter().find(off), None, "{name}");
        }
    }

    /// As the Task Manager, Notepad, Claude and Vsync were read.
    #[test]
    fn a_bar_that_lets_the_wallpaper_through_is_told_by_its_two_looks() {
        let look = |tint: &[u32]| {
            let sizes = (900, 42, 21, 762);
            let tint = tint.iter().map(|ink| ink | 0xFF00_0000).collect();
            Reading::kept(sizes, Room::Free, false, true, vec![], vec![], tint)
        };
        let told = |behind: &[u32], front: &[u32]| {
            lets_through(Some(&look(behind)), Some(&look(front)))
        };
        assert!(told(&[0x202020; 4], &[0x1C2029, 0x1B212B, 0x1A212C, 0x1A212C]));
        assert!(told(&[0xF3F3F3; 4], &[0xF6F2F0, 0xF7F1EF, 0xF7F2F0, 0xF8F1EE]));
        assert!(!told(&[0x1F1F1F, 0x191919, 0x191919], &[0x1F1F1F, 0x191919, 0x191919]));
        assert!(!told(&[0x121214; 4], &[0x121214; 4]));
        assert!(!told(&[0x202020; 4], &[0x202020; 4]), "with no wallpaper there is nothing to see");
        assert!(!lets_through(None, Some(&look(&[0x1C2029; 4]))), "not yet known");
    }

    /// A bar of one colour is shown live behind the lights and over the buttons, from where there
    /// is nothing but the bar. One that changes along its length is painted.
    #[test]
    fn only_a_bar_of_one_colour_is_shown_live() {
        let told = Told { buttons: Some((862, 42)), exact: true, standard: false, many: true };
        let draw = Draw::bar(1000, 48).words(90, 200, 20).buttons(20, 46, 10);
        let [left, right] = look(&draw, told).live;
        assert!(left.is_some_and(|(x, wide)| x >= 2 && x + wide <= 72 && wide >= 2), "{left:?}");
        let (x, wide) = right.unwrap();
        assert!(x >= 862 && x + wide < 1000 && wide >= 2, "{right:?}");
        let column = |x: i32| (2..48).map(|y| draw.0.at(x, y)).collect::<Vec<_>>();
        assert!((x - 1..=x + wide).all(|at| column(at).iter().all(|ink| *ink == BAR)));

        let mut draw = Draw::bar(1000, 48);
        for x in 0..1000 {
            let ink = 0x0020_2124 + (x / 8) as u32 * 0x01_0101;
            draw.fill(x, 0, x + 1, 48, ink);
        }
        let seen = look(&draw.words(90, 200, 20).buttons(20, 46, 10), told);
        assert_eq!(seen.live[1], None);
        assert!(!seen.even, "its ends are not alike");
    }

    #[test]
    fn what_is_free_before_the_buttons_is_known() {
        let told = Told { buttons: Some((862, 42)), exact: true, standard: false, many: true };
        let seen = look(&Draw::bar(1000, 48).words(90, 600, 20).buttons(20, 46, 10), told);
        assert!(seen.even);
        assert!((250..=262).contains(&seen.free_before_buttons()), "{}", seen.free_before_buttons());
        let full = look(&Draw::bar(1000, 48).words(90, 861, 20).buttons(20, 46, 10), told);
        assert_eq!(full.free_before_buttons(), 0);
    }

    /// Vsync says nothing of its buttons, and maximized draws the middle one 6 pixels wide.
    #[test]
    fn a_middle_button_drawn_smaller_is_one_of_the_three() {
        let smaller = |dash: bool| {
            let mut draw = Draw::bar(1920, 44).words(90, 300, 22);
            let close = 1900;
            for n in -4..4 {
                for x in [close + n, close - 1 - n] {
                    draw.fill(x, 22 + n, x + 1, 23 + n, INK);
                }
            }
            let (l, t) = (close - 37, 19);
            draw.fill(l, t, l + 6, t + 6, INK);
            draw.fill(l + 1, t + 1, l + 5, t + 5, BAR);
            if dash {
                draw.fill(close - 72, 22, close - 64, 23, INK);
            }
            draw.0
        };
        let (left, middle, count) = drawn_buttons(&smaller(true), 1.0).unwrap();
        assert_eq!((middle, count), (22, 3));
        assert!((1810..=1822).contains(&left), "{left}");
        // With nothing as far again, something so small is not taken for a button.
        assert_eq!(drawn_buttons(&smaller(false), 1.0).unwrap().2, 1);
    }

    /// No app is asked to draw them at a size, strength or distance of our liking.
    #[test]
    fn the_buttons_are_known_by_how_they_lie() {
        let mut missed = Vec::new();
        for size in (6..=20).step_by(2) {
            for step in ((size * 2).max(18)..=72).step_by(3) {
                for (bar, ink) in [(0x20_2124, 0x50_5154), (0x20_2124, INK), (0xF3F3F3, 0xA0A0A0)] {
                    let mut draw = Draw::bar(1400, 48);
                    draw.fill(0, 0, 1400, 48, bar);
                    let draw = draw.buttons_in(ink, 22, step, size);
                    let found = drawn_buttons(&draw.0, 1.0);
                    let start = 1400 - 3 * step;
                    if !found.is_some_and(|(left, middle, count)| {
                        count == 3 && (left - start).abs() <= 4 && (middle - 22).abs() <= 1
                    }) {
                        missed.push((size, step, ink, found));
                    }
                }
            }
        }
        assert!(missed.is_empty(), "{} missed: {:x?}", missed.len(), &missed[..missed.len().min(6)]);
    }

    /// Icons of the app's own that only look a little like them.
    #[test]
    fn other_icons_are_not_taken_for_the_buttons() {
        let three = |change: fn(&mut Draw)| {
            let mut draw = Draw::bar(1400, 48).buttons_in(INK, 22, 30, 6);
            change(&mut draw);
            arranged_buttons(&draw.0, 1.0)
        };
        assert!(three(|_| {}).is_some());
        assert_eq!(three(|draw| draw.fill(1320, 16, 1330, 30, INK)), None, "no dash");
        assert_eq!(three(|draw| draw.fill(1345, 10, 1366, 40, BAR)), None, "nothing between");
        assert_eq!(three(|draw| draw.fill(1380, 18, 1390, 28, INK)), None, "no cross");
        // A cross that is far from the end, with the app's icons after it.
        let mut far = Draw::bar(1400, 48);
        let near = Draw::bar(1300, 48).buttons_in(INK, 22, 30, 6);
        for y in 0..48 {
            for x in 0..1300 {
                far.fill(x, y, x + 1, y + 1, near.0.at(x, y));
            }
        }
        assert_eq!(arranged_buttons(&far.0, 1.0), None);
    }

    /// The Task Manager again: a ground a little lighter than the bar is behind its buttons alone,
    /// and ends above the end of the bar.
    #[test]
    fn the_ground_of_the_buttons_is_not_the_colour_of_the_bar() {
        let mut draw = Draw::bar(986, 48).words(60, 180, 26);
        draw.fill(848, 0, 986, 30, 0x2D2E31);
        let told = Told { buttons: Some((846, 42)), exact: true, standard: false, many: true };
        let seen = look(&draw.buttons(15, 46, 10), told);
        assert!(seen.right_ink.iter().all(|ink| ink & 0xFF_FFFF == BAR), "{:x?}", seen.right_ink);
        for x in [850, 900, 980] {
            assert_eq!(seen.tint[x] & 0xFF_FFFF, BAR, "at {x}");
        }
    }

    #[test]
    fn the_colour_behind_the_buttons_goes_on_as_that_of_the_bar() {
        // One that lets the desktop through: bluer to the right.
        let shade = |x: i32| 0x202020 + (x / 12) as u32;
        let mut draw = Draw::bar(1000, 32);
        for x in 0..1000 {
            draw.fill(x, 0, x + 1, 32, shade(x));
        }
        let told = Told { buttons: Some((862, 32)), exact: true, standard: false, many: true };
        let seen = look(&draw.words(20, 60, 16).buttons(16, 46, 10), told);
        for x in [864, 900, 931, 950, 996] {
            let (is, was) = (seen.tint[x as usize], shade(x));
            assert!(difference(is, was) <= 5, "at {x}: {is:x} for {was:x}");
        }

        // With the pointer on the close button, the rest still says how it goes on.
        let mut lit = Draw::bar(1000, 32).words(20, 60, 16);
        lit.fill(954, 0, 1000, 32, 0xC42B1C);
        let seen = look(&lit.buttons(16, 46, 10), told);
        assert!(difference(seen.tint[980], BAR) <= 2, "{:x}", seen.tint[980]);
    }

    /// As Steam's: a line of another colour down the window's edge, and the bar after it.
    #[test]
    fn the_rim_of_the_window_is_not_the_colour_behind_the_marbles() {
        let mut draw = Draw::bar(1000, 32).words(40, 120, 16);
        draw.fill(0, 0, 2, 32, 0x1D232C);
        draw.fill(2, 0, 3, 32, 0x1A2028);
        let read = look(&draw.buttons(16, 46, 10), SILENT);
        assert_eq!(read.left_ink[16] & 0xFF_FFFF, BAR & 0xFF_FFFF, "{:x}", read.left_ink[16]);
    }

    #[test]
    fn a_bar_of_two_colours_keeps_each_at_its_end() {
        let mut draw = Draw::bar(1000, 28);
        draw.fill(0, 0, 600, 28, 0xFFFFFF);
        let read = look(&draw.buttons(14, 46, 10), SILENT);
        assert_eq!(read.left_ink[14] & 0xFF_FFFF, 0xFFFFFF);
        assert_eq!(read.right_ink[14] & 0xFF_FFFF, BAR);
    }

    /// Three round buttons of the app's own, `size` across and `step` apart.
    fn discs(mut draw: Draw, left: i32, middle: i32, step: i32, size: i32) -> Draw {
        for (n, ink) in [0xFF5F57, 0xFEBC2E, 0x28C840].into_iter().enumerate() {
            let (x0, y0) = (left + step * n as i32, middle - size / 2);
            for y in 0..size {
                for x in 0..size {
                    let r = size as f32 / 2.0;
                    let (dx, dy) = (x as f32 + 0.5 - r, y as f32 + 0.5 - r);
                    if dx.hypot(dy) <= r {
                        draw.fill(x0 + x, y0 + y, x0 + x + 1, y0 + y + 1, ink);
                    }
                }
            }
        }
        draw
    }

    #[test]
    fn an_app_with_traffic_lights_of_its_own_is_known() {
        for (middle, step, size) in [(21, 20, 12), (14, 20, 12), (26, 24, 14), (16, 18, 10)] {
            let draw = discs(Draw::bar(1000, middle * 2), 14, middle, step, size);
            assert!(has_own_lights(&draw.0, 1.0), "{middle} {step} {size}");
        }
        let large = discs(Draw::bar(2000, 80), 28, 40, 40, 24);
        assert!(has_own_lights(&large.0, 2.0));
        // Icons, a title, a tab and one round picture are not that.
        let others = [
            Draw::bar(1000, 32).words(20, 110, 16),
            Draw::bar(1000, 40).buttons(20, 46, 10),
            {
                let mut tab = Draw::bar(1000, 40).words(40, 90, 22);
                tab.fill(10, 8, 110, 40, 0x404040);
                tab
            },
            {
                let mut icons = Draw::bar(1000, 32);
                for x in [14, 38, 62] {
                    icons.fill(x, 10, x + 12, 22, INK);
                    icons.fill(x + 2, 12, x + 10, 20, BAR);
                }
                icons
            },
        ];
        for (n, draw) in others.iter().enumerate() {
            assert!(!has_own_lights(&draw.0, 1.0), "{n}");
        }
    }

    #[test]
    fn an_icon_at_the_end_of_a_bar_without_buttons_is_not_a_close_button() {
        let mut draw = Draw::bar(1000, 42);
        for n in -6..=6 {
            for x in [970 + n, 970 - n] {
                draw.fill(x, 21 + n, x + 1, 22 + n, INK);
            }
        }
        assert_eq!(read(&draw.0, SILENT, SHIFT, 1.0, None, silent), None);
        // A window that cannot do more than close has just that one.
        let closes = Told { many: false, ..SILENT };
        assert!(read(&draw.0, closes, SHIFT, 1.0, None, silent).is_some());
    }

    #[test]
    fn each_column_of_an_app_may_have_a_bar_of_its_own_colour() {
        let mut draw = Draw::bar(1000, 58);
        draw.fill(0, 0, 300, 140, 0x3A3A3A);
        let draw = draw
            .words(20, 130, 29)
            .words(250, 290, 29)
            .words(340, 840, 29)
            .buttons(29, 46, 10);
        let read = look(&draw, SILENT);
        assert!(
            matches!(read.room, Room::Piece(cut) if (129..140).contains(&cut)),
            "into the room beside it: {:?}",
            read.room
        );
        assert_eq!(read.left_ink[29] & 0xFF_FFFF, 0x3A3A3A, "its colour is the one there");
        assert_eq!(read.right_ink[29] & 0xFF_FFFF, BAR);
    }

    #[test]
    fn room_the_app_keeps_to_itself_will_do_but_not_inside_a_tab() {
        let told = Told { buttons: Some((862, 34)), exact: true, ..SILENT };
        let drags = |x: i32| Some(x > 840);
        let bar = || Draw::bar(1000, 34).words(20, 60, 17).words(330, 838, 17).buttons(17, 46, 10);
        let plain = read(&bar().0, told, SHIFT, 1.0, None, drags).unwrap();
        assert!(matches!(plain.room, Room::Piece(cut) if cut < 70), "{:?}", plain.room);
        // The same, but what comes after is the cross of a tab.
        let mut tab = bar();
        for n in -4..=4 {
            tab.fill(250 + n, 17 + n, 251 + n, 18 + n, INK);
            tab.fill(250 - n, 17 + n, 251 - n, 18 + n, INK);
        }
        for silent in [false, true] {
            let drags = |x: i32| if silent { Some(false) } else { drags(x) };
            let read = read(&tab.0, told, SHIFT, 1.0, None, drags).unwrap();
            assert!(!matches!(read.room, Room::Piece(cut) if cut < 250), "{:?}", read.room);
        }
    }

    #[test]
    fn all_of_a_bar_with_tabs_moves_however_many_there_are() {
        let cross = |draw: &mut Draw, x: i32| {
            for n in -4..=4 {
                draw.fill(x + n, 24 + n, x + 1 + n, 25 + n, INK);
                draw.fill(x - n, 24 + n, x + 1 - n, 25 + n, INK);
            }
        };
        let told = Told { buttons: Some((1062, 40)), exact: true, ..SILENT };
        for tabs in 1..4 {
            let mut draw = Draw::bar(1200, 40);
            for n in 0..tabs {
                draw = draw.words(30 + n * 240, 120 + n * 240, 24);
                cross(&mut draw, 220 + n * 240);
            }
            let read = look(&draw.buttons(20, 46, 10), told);
            assert!(read.tabs && read.room == Room::Whole, "{tabs}: {:?}", read.room);
            assert_eq!(read.cut(), read.buttons, "{tabs}");
        }
        let none = look(&Draw::bar(1200, 40).words(30, 120, 24).buttons(20, 46, 10), told);
        assert!(!none.tabs);
        // The tab in use has a colour of its own, down from a little below the top.
        let mut one = Draw::bar(1200, 40);
        one.fill(8, 8, 250, 40, 0x404040);
        let mut one = one.words(30, 120, 24);
        cross(&mut one, 220);
        assert!(look(&one.buttons(20, 46, 10), told).tabs);
        // A cross far along is not at the end of a tab here.
        let mut far = Draw::bar(1200, 40).words(30, 120, 24).words(700, 800, 24);
        cross(&mut far, 820);
        assert!(!look(&far.buttons(20, 46, 10), told).tabs);
    }

    #[test]
    fn the_lights_are_level_with_what_is_in_the_bar() {
        // Tabs further down than the buttons of the window, as in Explorer.
        let mut draw = Draw::bar(1000, 40);
        draw.fill(10, 8, 220, 40, 0x404040);
        let draw = draw.words(30, 110, 24).buttons(15, 46, 10);
        let told = Told { buttons: Some((862, 30)), ..SILENT };
        let read = look(&draw, told);
        assert!((read.middle - 24).abs() <= 1, "{}", read.middle);
        // What is further along does not count, such as a notice in the middle of the bar.
        let mut notice = Draw::bar(1000, 48);
        notice.fill(0, 47, 1000, 48, 0x404040);
        let notice = notice.words(16, 66, 24).words(170, 480, 34).buttons(24, 46, 10);
        let notice = look(&notice, Told { buttons: Some((862, 48)), ..SILENT });
        assert!((notice.middle - 24).abs() <= 1, "{}", notice.middle);
        // With nothing to be level with, it is with the buttons.
        let empty = look(&Draw::bar(1000, 40).buttons(15, 46, 10), told);
        assert!((empty.middle - 15).abs() <= 1, "{}", empty.middle);
    }

    #[test]
    fn a_palette_over_the_bar_is_found_and_a_column_of_the_app_is_not() {
        let mut draw = Draw::bar(1000, 34).words(20, 60, 17).buttons(17, 46, 10);
        assert_eq!(across(&draw.0, 34, 1.0), None);
        // A line from the top to the bottom, between two columns.
        draw.fill(240, 0, 1000, 140, 0x303030);
        assert_eq!(across(&draw.0, 34, 1.0), None);
        draw.fill(300, 10, 760, 130, 0x505050);
        assert_eq!(across(&draw.0, 34, 1.0), Some(300));
        // A tab ends with the bar.
        let mut tab = Draw::bar(1000, 40);
        tab.fill(200, 8, 420, 40, 0x505050);
        assert_eq!(across(&tab.0, 40, 1.0), None);
    }

    #[test]
    fn the_bar_goes_down_to_where_the_tab_in_use_does() {
        for tab in [20, 300, 620] {
            let mut draw = Draw::bar(1000, 40);
            for n in 0..5 {
                draw = draw.words(30 + n * 150, 90 + n * 150, 24);
            }
            draw.fill(tab, 8, tab + 140, 40, 0x404040);
            let draw = draw.words(tab + 20, tab + 80, 24).buttons(15, 46, 10);
            let told = Told { buttons: Some((862, 30)), ..SILENT };
            assert_eq!(look(&draw, told).height, 40, "the one at {tab}");
        }
    }

    #[test]
    fn the_bar_ends_where_the_next_one_begins_even_with_something_in_its_first_rows() {
        let mut draw = Draw::bar(1000, 40);
        draw.fill(20, 8, 200, 40, 0x404040);
        let mut draw = draw.words(30, 90, 24).buttons(15, 46, 10);
        // A round foot of the tab in use and the top of a search box, in the rows below.
        draw.fill(200, 40, 204, 46, 0x909090);
        draw.fill(700, 41, 800, 60, 0x707070);
        let told = Told { buttons: Some((862, 30)), ..SILENT };
        let read = look(&draw, told);
        assert_eq!(read.height, 40);
        assert!(matches!(read.room, Room::Piece(_)), "{:?}", read.room);
        // Maximized, the buttons are lower in the same bar.
        let low = Draw::bar(1000, 40).words(30, 90, 24).buttons(22, 46, 10);
        assert_eq!(look(&low, told).height, 40);
    }

    #[test]
    fn the_bar_ends_where_the_round_corner_of_what_is_below_fades_in() {
        // As a browser's toolbar: its first row fades in from the bar a step at a time a few pixels
        // in, and each row after starts further left.
        let mut draw = Draw::bar(1000, 40);
        for (x, ink) in [(5, 0x1E1E20), (6, 0x1A1A1C), (7, 0x161618), (8, 0x131314)] {
            draw.fill(x, 40, x + 1, 41, ink);
        }
        draw.fill(0, 40, 5, 41, BAR);
        draw.fill(0, 41, 3, 42, BAR);
        draw.fill(3, 41, 4, 42, 0x181819);
        let draw = draw.words(30, 90, 24).buttons(20, 46, 10);
        let told = Told { buttons: Some((862, 40)), exact: true, standard: false, many: true };
        assert_eq!(look(&draw, told).height, 40, "not a row of what is below more");
        // What is drawn at the start of a row of the bar is not such a fade: the bar goes on.
        let mut draw = Draw::bar(1000, 42);
        for (x, ink) in [(7, 0xF0F0F0), (8, 0x202124), (9, 0xF0F0F0)] {
            draw.fill(x, 40, x + 1, 41, ink);
        }
        let draw = draw.words(30, 90, 24).buttons(21, 46, 10);
        assert_eq!(look(&draw, told).height, 42);
    }

    #[test]
    fn a_bar_with_nothing_free_is_of_one_colour() {
        let read = look(&Draw::bar(1000, 32).words(2, 858, 16).buttons(16, 46, 10), SILENT);
        assert!(read.tint.iter().all(|ink| *ink == read.tint[0]), "never the text in it");
    }

    #[test]
    fn the_bar_keeps_the_colour_it_has_at_each_place() {
        let mut draw = Draw::bar(1000, 32);
        for x in 0..1000 {
            draw.fill(x, 0, x + 1, 32, 0x202020 + (x as u32 / 10));
        }
        let read = look(&draw.words(20, 300, 16).buttons(16, 46, 10), SILENT);
        assert_eq!(read.tint.len(), 1000);
        for x in [5usize, 150, 500, 800] {
            let blue = (read.tint[x] & 255) as i32;
            assert!((blue - (0x20 + x as i32 / 10)).abs() <= 2, "{x}: {blue:#x}");
        }
    }

    #[test]
    fn a_bar_takes_the_colours_it_had_in_a_window_of_another_width() {
        let bar = |width: i32, ink: u32| {
            let mut draw = Draw::bar(width, 32);
            draw.fill(0, 0, width, 32, ink);
            look(&draw.words(20, 60, 16).buttons(16, 46, 10), SILENT)
        };
        let mut now = bar(1400, 0x202020);
        assert!(now.take_colours_of(&bar(1000, 0x181030)));
        assert_eq!((now.tint.len(), now.tint[700] & 0xFF_FFFF), (1400, 0x181030));
        assert_eq!((now.left_ink[16] & 0xFF_FFFF, now.right_ink[16] & 0xFF_FFFF), (0x181030, 0x181030));
        assert_eq!(now.width, 1400);
    }

    #[test]
    fn a_bar_ends_where_the_panels_below_it_begin_a_little_way_in() {
        // Buttons in the middle of 58 rows, over panels with round corners from the 55th on.
        let mut draw = Draw::bar(1400, 140);
        draw.fill(12, 55, 298, 140, 0x2A2A2F);
        draw.fill(315, 55, 1400, 140, 0x070708);
        let draw = draw.words(30, 200, 29).buttons(29, 38, 10);
        assert_eq!(look(&draw, SILENT).height, 55);
        // Under tabs it is the bar again.
        let mut draw = Draw::bar(1400, 44);
        draw.fill(10, 6, 1200, 38, 0x404448);
        let draw = draw.words(30, 200, 22).buttons(22, 46, 10);
        assert_eq!(look(&draw, SILENT).height, 44);
    }

    #[test]
    fn a_bar_not_drawn_yet_is_blank() {
        let blank = look(&Draw::bar(1000, 32).buttons(16, 46, 10), SILENT);
        assert!(blank.is_blank() && blank.room == Room::Free);
        let drawn = look(&Draw::bar(1000, 32).words(400, 440, 16).buttons(16, 46, 10), SILENT);
        assert!(!drawn.is_blank());
    }

    #[test]
    fn a_bar_is_remembered_for_windows_it_fits() {
        let piece = look(&Draw::bar(1000, 32).words(20, 120, 16).buttons(16, 46, 10), SILENT);
        assert!(piece.suits(1400, SHIFT) && piece.suits(600, SHIFT));
        assert!(!piece.suits(300, SHIFT));
        let whole = look(&Draw::bar(1000, 32).words(20, 850, 16).buttons(16, 46, 10), SILENT);
        assert!(whole.suits(1000, SHIFT) && !whole.suits(1400, SHIFT));
    }

    #[test]
    fn the_standard_frame_ends_with_its_buttons() {
        let mut draw = Draw::bar(1000, 30).words(10, 160, 15).buttons(15, 46, 10);
        draw.fill(0, 30, 1000, 51, 0xFFFFFF);
        let told = Told {
            buttons: Some((862, 30)),
            exact: false,
            standard: true,
            many: true,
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

    /// What Windows says of the buttons of an app that draws its own: wider and taller than they are.
    const BY_WINDOWS: Told =
        Told { buttons: Some((853, 22)), exact: false, standard: false, many: true };

    /// A chat app: small buttons in a low bar, and under it the name of the place, with a search
    /// whose icon is near the end of the row.
    pub fn chat() -> Draw {
        let mut draw = Draw::bar(1000, 140);
        for (left, top, right, bottom) in
            [(48, 22, 1000, 23), (48, 23, 49, 140), (48, 55, 1000, 56), (290, 56, 291, 140)]
        {
            draw.fill(left, top, right, bottom, 0x404146);
        }
        for top in [58, 100] {
            draw.fill(10, top, 38, top + 28, 0x4682B4);
        }
        draw.fill(24, 6, 33, 15, INK);
        let mut draw = draw.words(59, 180, 38);
        cross(&mut draw, 977, 37, 4);
        small_buttons(draw)
    }

    /// Six pixels each, 24 from one to the next.
    fn small_buttons(mut draw: Draw) -> Draw {
        let end = draw.0.width;
        for n in 0..6 {
            draw.fill(end - 14 + n, 7 + n, end - 13 + n, 8 + n, INK);
            draw.fill(end - 9 - n, 7 + n, end - 8 - n, 8 + n, INK);
        }
        draw.fill(end - 39, 7, end - 31, 15, INK);
        draw.fill(end - 38, 8, end - 32, 14, BAR);
        draw.fill(end - 63, 10, end - 55, 11, INK);
        draw
    }

    fn cross(draw: &mut Draw, x: i32, y: i32, half: i32) {
        for n in -half..=half {
            draw.fill(x + n, y + n, x + n + 1, y + n + 1, INK);
            draw.fill(x - n, y + n, x - n + 1, y + n + 1, INK);
        }
    }

    /// The same window with a picture over all of it but its left, and a cross to close that.
    fn picture_over(from: i32) -> Draw {
        let mut draw = Draw::bar(1000, 140);
        for y in 0..140 {
            let light = [0x00_0000, 0x40_3A20, 0x12_1208, 0x55_5014][(y % 4) as usize];
            let ink = if y < 36 { 0x96_8CB8 } else { 0x80_7860 };
            draw.fill(from, y, 1000, y + 1, ink + light);
        }
        cross(&mut draw, 977, 37, 4);
        draw
    }

    #[test]
    fn an_icon_below_the_buttons_is_not_one_of_them() {
        let read = look(&chat(), BY_WINDOWS);
        assert_eq!((read.height, read.width - read.buttons), (22, 71));
        // The app's own are out of sight, and that icon is all that is left at the end.
        for from in [300, 2] {
            let read = look(&picture_over(from), BY_WINDOWS);
            assert!(read.height <= 36, "{} rows, from {from}", read.height);
        }
    }

    /// Icons of the next row that lie as buttons do, as far from each other as most apps have them.
    #[test]
    fn a_row_of_icons_below_the_buttons_is_not_them() {
        let mut draw = chat();
        for x in [951, 925] {
            draw.fill(x - 5, 32, x + 5, 42, INK);
            draw.fill(x - 4, 33, x + 4, 41, BAR);
        }
        assert_eq!(usual_buttons(&draw.0, 1.0).map(|(_, middle, count)| (middle, count)), Some((37, 3)));
        let read = look(&draw, BY_WINDOWS);
        assert_eq!((read.height, read.width - read.buttons), (22, 71));
    }

    /// The line Windows draws around a window goes down its last columns, and the frame of a search
    /// up to it: together they are around the cross of the app, and no part of it.
    #[test]
    fn the_edge_of_the_window_is_no_part_of_its_buttons() {
        let mut draw = chat();
        draw.fill(999, 0, 1000, 140, 0x7A7A7A);
        draw.fill(790, 28, 990, 29, 0x7A7A7A);
        draw.fill(790, 48, 990, 49, 0x7A7A7A);
        let read = look(&draw, BY_WINDOWS);
        assert_eq!((read.height, read.width - read.buttons), (22, 71));
    }

    /// The same window in the other appearance.
    pub fn light(mut draw: Draw) -> Draw {
        draw.0.pixels.iter_mut().for_each(|ink| *ink = 0xFF_FFFF - (*ink & 0xFF_FFFF));
        draw
    }

    /// The same window on a display of twice the scale.
    fn twice(draw: &Draw) -> Draw {
        let (width, height) = (draw.0.width * 2, draw.0.height * 2);
        let at = |n: i32| draw.0.at(n % width / 2, n / width / 2);
        Draw(Picture { pixels: (0..width * height).map(at).collect(), width, height })
    }

    fn is_striped(ink: &[u32]) -> bool {
        ink.windows(2).skip(4).any(|two| difference(two[0], two[1]) > 10)
    }

    /// The report: a picture over all of a chat app, and stripes of it over the buttons from then on.
    #[test]
    fn a_picture_is_never_the_colour_of_the_bar() {
        for from in [300, 2] {
            for draw in [picture_over(from), light(picture_over(from))] {
                assert!(is_striped(&draw.0.column(900, 22)), "the picture is one");
                let read = look(&draw, BY_WINDOWS);
                assert!(!is_striped(&read.right_ink), "from {from}: {:06x?}", read.right_ink);
                assert!(!is_striped(&read.left_ink), "from {from}: {:06x?}", read.left_ink);
                assert_eq!(read.live[1], None, "nor is it shown live");
            }
        }
        // A bar that goes from one colour to another is no picture, nor is one with a line across.
        let mut bar = Draw::bar(1000, 48);
        for y in 0..48 {
            bar.fill(0, y, 1000, y + 1, 0x202020 + y as u32 * 0x03_0303);
        }
        bar.fill(0, 30, 1000, 31, 0x101010);
        let read = look(&bar.buttons(18, 46, 10), SILENT);
        assert_eq!(read.pictured, [false; 2]);
        assert!(difference(read.right_ink[8], read.right_ink[26]) > 100, "it goes on as it does");
    }

    #[test]
    fn what_hides_the_buttons_of_a_window_moves_nothing_in_its_bar() {
        for (page, over) in [
            (chat(), picture_over(300)),
            (chat(), picture_over(2)),
            (light(chat()), light(picture_over(300))),
            // All of it dark, as behind something large, and with nothing drawn.
            (chat(), { let mut dark = Draw::bar(1000, 140); dark.fill(0, 0, 1000, 140, 0x0A0A0B); dark }),
        ] {
            let bar = look(&page, BY_WINDOWS);
            let mut under = read(&over.0, BY_WINDOWS, SHIFT, 1.0, Some(&bar), silent).unwrap();
            assert!(under.same_shape(&bar), "{:?} for {:?}", under.room, bar.room);
            under.recall(&bar);
            for ink in [&under.right_ink, &under.left_ink] {
                assert!(!is_striped(ink), "{ink:06x?}");
            }
            // What is shown live is from where the bar is known to have nothing in it.
            for end in 0..2 {
                assert!(under.live[end].is_none() || under.live[end] == bar.live[end]);
            }
            // Look after look, and then the page is there again.
            let still = read(&over.0, BY_WINDOWS, SHIFT, 1.0, Some(&under), silent).unwrap();
            assert!(still.same_shape(&bar));
            let mut back = read(&page.0, BY_WINDOWS, SHIFT, 1.0, Some(&still), silent).unwrap();
            back.recall(&still);
            assert!(back.same_shape(&bar) && back.right_ink == bar.right_ink && back.live == bar.live);
        }
    }

    /// The app goes from dark to light, or back, just as the picture is over its buttons.
    #[test]
    fn a_colour_from_before_the_app_changed_its_own_is_not_recalled() {
        for (page, over) in
            [(chat(), light(picture_over(300))), (light(chat()), picture_over(300))]
        {
            let bar = look(&page, BY_WINDOWS);
            let mut under = read(&over.0, BY_WINDOWS, SHIFT, 1.0, Some(&bar), silent).unwrap();
            under.recall(&bar);
            let now = over.0.at(150, 11);
            assert!(difference(now, bar.left_ink[11]) > 300, "it is another appearance");
            assert!(under.right_ink.iter().skip(4).all(|&ink| difference(ink, now) < 12));
            let own = under.buttons as usize;
            assert!(under.tint[own..].iter().all(|&ink| difference(ink, now) < 12), "all along it");
            // Nor at the look after that one.
            let mut still = read(&over.0, BY_WINDOWS, SHIFT, 1.0, Some(&under), silent).unwrap();
            still.recall(&under);
            assert_eq!((&still.right_ink, &still.tint[own..]), (&under.right_ink, &under.tint[own..]));
        }
    }

    /// Buttons that are seen say where they are, whatever was known: only those out of sight are where
    /// they were, and not in a window of another width.
    #[test]
    fn a_bar_that_changed_is_read_again() {
        let bar = look(&chat(), BY_WINDOWS);
        let taller = Draw::bar(1000, 48).words(20, 120, 24).buttons(24, 46, 10);
        let now = read(&taller.0, SILENT, SHIFT, 1.0, Some(&bar), silent).unwrap();
        assert_eq!((now.height, now.width - now.buttons), (48, 138));
        let narrower = Draw::bar(900, 140);
        let told = Told { buttons: Some((762, 30)), ..BY_WINDOWS };
        let now = read(&narrower.0, told, SHIFT, 1.0, Some(&bar), silent).unwrap();
        assert_eq!(now.buttons, 762, "as Windows has it");
    }

    #[test]
    fn colours_that_are_recalled_stay_at_their_end() {
        let shade = |width: i32| {
            let mut draw = Draw::bar(width, 32);
            for x in 0..width {
                draw.fill(x, 0, x + 1, 32, 0x202020 + ((width - x) / 12) as u32);
            }
            look(&draw.words(20, 60, 16).buttons(16, 46, 10), SILENT)
        };
        let last = shade(1000);
        let mut now = shade(1400);
        now.pictured = [false, true];
        now.tint.fill(0xFF80_60C0);
        now.right_ink.fill(0xFF80_60C0);
        now.recall(&last);
        assert_eq!(now.tint[1400 - 138..], last.tint[1000 - 138..]);
        assert_eq!(now.right_ink, last.right_ink);
        assert_eq!(now.tint[0], 0xFF80_60C0, "the other end was seen");
        assert_eq!(now.pictured, [false; 2]);
    }

    #[test]
    fn a_window_is_known_by_where_its_buttons_are() {
        let right = look(&chat(), BY_WINDOWS);
        for draw in [chat(), light(chat())] {
            assert!(right.is_bar_of(&draw.0, BY_WINDOWS, 1.0));
        }
        assert!(right.is_bar_of(&picture_over(300).0, BY_WINDOWS, 1.0), "there is no telling");
        // As it was read before: from a cross over the picture.
        let ink = vec![0xFF2C_2D32; 74];
        let wrong = Reading::kept((1000, 74, 37, 954), Room::Free, false, false, ink.clone(), ink.clone(), ink);
        assert!(!wrong.is_bar_of(&chat().0, BY_WINDOWS, 1.0));
        // In the right place, but three times as tall as a bar with those buttons is.
        let ink = vec![0xFF2C_2D32; 74];
        let tall = Reading::kept((1000, 74, 37, 929), Room::Free, false, false, ink.clone(), ink.clone(), ink);
        assert!(!tall.is_bar_of(&chat().0, BY_WINDOWS, 1.0));
        // The app itself tells.
        let exact = Told { buttons: Some((929, 22)), exact: true, ..BY_WINDOWS };
        assert!(right.is_bar_of(&picture_over(300).0, exact, 1.0));
        assert!(!wrong.is_bar_of(&picture_over(300).0, exact, 1.0));
        // At twice the size.
        let (large, told) = (twice(&chat()), Told { buttons: Some((1706, 44)), ..BY_WINDOWS });
        let read = read(&large.0, told, SHIFT * 2, 2.0, None, silent).unwrap();
        assert_eq!((read.height, read.width - read.buttons), (44, 142));
        assert!(read.is_bar_of(&large.0, told, 2.0));
    }

    /// A photograph over all of a window, with something upright in it and a cross to close it: smooth
    /// for the most part, but no two columns of it are the same.
    pub fn photo() -> Draw {
        photo_in(1000)
    }

    /// The same in a window `width` wide.
    fn photo_in(width: i32) -> Draw {
        let mut draw = Draw::bar(width, 140);
        for y in 0..140i32 {
            for x in 0..width {
                let grain = ((x * 73 + y * 151) ^ (x * y)) & 3;
                let ink = |r: i32, g: i32, b: i32| ((r << 16) | (g << 8) | b) as u32;
                let ink = match x {
                    0..630 => ink(150 - x / 20 + grain, 142 - x / 16 + grain, 132 - x / 12 + grain),
                    630..640 => 0x18_1618,
                    _ if y < 16 => ink(150 + (x + y * 5) % 40, 60 + grain, 66 + grain),
                    _ => ink(100 - y / 3 + (x * 7 % 13), 44 + grain, 60 + grain),
                };
                draw.fill(x, y, x + 1, y + 1, ink);
            }
        }
        draw.fill(width - 36, 24, width - 10, 50, 0x101012);
        cross(&mut draw, width - 23, 37, 4);
        draw
    }

    /// The report: a photo opened in a chat app, and a piece of its bar at each end of it.
    #[test]
    fn a_bar_that_is_gone_is_not_painted_on_what_is_there() {
        for page in [chat(), light(chat())] {
            let bar = look(&page, BY_WINDOWS);
            assert_eq!(bar.gone, [false; 2]);
            for (over, gone) in [
                (photo(), [true, true]),
                (light(photo()), [true, true]),
                (picture_over(2), [true, true]),
            ] {
                let mut last = bar.clone();
                // Look after look, for as long as it is there.
                for _ in 0..3 {
                    let mut now = read(&over.0, BY_WINDOWS, SHIFT, 1.0, Some(&last), silent).unwrap();
                    now.recall(&last);
                    assert!(now.same_shape(&bar));
                    assert_eq!(now.gone, gone);
                    assert_eq!((&now.left_ink, &now.right_ink), (&bar.left_ink, &bar.right_ink));
                    assert_eq!(now.under_lights.len(), (SHIFT * now.height) as usize);
                    assert_eq!(now.under_lights[70 * 5 + 9] & 0xFF_FFFF, over.0.at(9, 5) & 0xFF_FFFF);
                    assert_eq!(now.frosted.len(), now.width as usize);
                    let steps = now.frosted.windows(2).map(|two| difference(two[0], two[1]));
                    assert!(steps.max().unwrap() <= 12, "nothing in it has an edge");
                    last = now;
                }
                let back = read(&page.0, BY_WINDOWS, SHIFT, 1.0, Some(&last), silent).unwrap();
                assert!(back.same_shape(&bar) && back.gone == [false; 2] && back.under_lights.is_empty() && back.frosted.is_empty());
            }
        }
        // Its start is still there under the marbles, and only what was over the buttons goes.
        let bar = look(&chat(), BY_WINDOWS);
        let now = read(&picture_over(300).0, BY_WINDOWS, SHIFT, 1.0, Some(&bar), silent).unwrap();
        assert_eq!(now.gone, [false, true]);
        assert!(now.frosted.is_empty(), "there is some of the bar left");
    }

    /// With a photo open the window is made larger, or maximized: that was read as a bar of its own, and
    /// painted on it at both ends.
    #[test]
    fn a_window_that_changes_its_size_under_a_photo_has_the_bar_it_had() {
        let bar = look(&chat(), BY_WINDOWS);
        let mut open = read(&photo().0, BY_WINDOWS, SHIFT, 1.0, Some(&bar), silent).unwrap();
        open.recall(&bar);
        for width in [1366, 700] {
            let over = photo_in(width);
            let last = open.at_width(width);
            let mut now = read(&over.0, BY_WINDOWS, SHIFT, 1.0, Some(&last), silent).unwrap();
            now.recall(&open);
            assert_eq!((now.width, now.gone), (width, [true; 2]));
            assert_eq!((now.height, now.middle, now.width - now.buttons), (bar.height, bar.middle, 71));
            assert_eq!((&now.left_ink, now.tint.len()), (&bar.left_ink, width as usize));
            assert!(last.is_gone(&over.0, BY_WINDOWS, SHIFT, 1.0) && !open.is_gone(&over.0, BY_WINDOWS, SHIFT, 1.0));
        }
        // A bar that is there is laid out anew by the app, and read so.
        assert_eq!(bar.at_width(1366), bar);
    }

    /// A photo that is made smaller, or moved aside, has the dark around it at the ends of the window: it
    /// is still open, and the pieces of the bar are not to come and go as it moves.
    #[test]
    fn what_is_around_a_photo_is_not_the_bar_that_came_back() {
        for page in [chat(), light(chat())] {
            let bar = look(&page, BY_WINDOWS);
            let mut around = photo();
            around.fill(0, 0, 200, 140, 0x0A_0A0C);
            around.fill(800, 0, 1000, 140, 0x0A_0A0C);
            let look = |over: &Draw, last: &Reading| {
                read(&over.0, BY_WINDOWS, SHIFT, 1.0, Some(last), silent).unwrap()
            };
            let open = look(&photo(), &bar);
            let moved = look(&around, &open);
            assert_eq!(moved.gone, [true; 2]);
            assert_eq!(look(&photo(), &moved).gone, [true; 2]);
            assert_eq!(look(&page, &moved).gone, [false; 2], "it closed");
            // The app went light or dark meanwhile: the bar has its buttons in it.
            let other = if page.0.at(3, 3) == chat().0.at(3, 3) { light(chat()) } else { chat() };
            assert_eq!(look(&other, &moved).gone, [false; 2]);
            // With the bar there until then it is all of the window that went dark, the bar with it.
            assert_eq!(look(&around, &bar).gone, [false; 2]);
        }
    }

    /// Where the bar goes on, or has another colour all over, what covers the buttons stays.
    #[test]
    fn a_bar_that_is_there_is_not_gone() {
        let bar = look(&chat(), BY_WINDOWS);
        let mut dark = chat();
        dark.0.pixels.iter_mut().for_each(|ink| *ink = (*ink >> 2) & 0x3F_3F3F);
        // A button that is lit, with its glyph in it, and one that is not seen: not three marks.
        let mut lit = chat();
        lit.fill(977, 0, 1000, 22, 0xC4_2B1C);
        lit.fill(953, 0, 976, 22, BAR);
        for (what, draw) in [("dark", dark), ("light", light(Draw::bar(1000, 140))), ("lit", lit)] {
            let now = read(&draw.0, BY_WINDOWS, SHIFT, 1.0, Some(&bar), silent).unwrap();
            assert_eq!(now.gone, [false; 2], "{what}");
        }
        // Another bar, taller and with larger buttons, is read as it is.
        let taller = Draw::bar(1000, 48).words(20, 120, 24).buttons(24, 46, 10);
        let now = read(&taller.0, BY_WINDOWS, SHIFT, 1.0, Some(&bar), silent).unwrap();
        assert_eq!((now.gone, now.height), ([false; 2], 48));
    }

    /// The same in an app that tells where its buttons are, and goes on doing so.
    #[test]
    fn a_bar_that_is_gone_is_so_whatever_the_app_tells() {
        let told = Told { buttons: Some((929, 22)), exact: true, standard: false, many: true };
        let bar = read(&chat().0, told, SHIFT, 1.0, None, silent).unwrap();
        let mut last = bar.clone();
        for _ in 0..2 {
            let mut now = read(&photo().0, told, SHIFT, 1.0, Some(&last), silent).unwrap();
            now.recall(&last);
            assert_eq!(now.gone, [true; 2]);
            assert!(now.same_shape(&bar) && now.right_ink == bar.right_ink);
            last = now;
        }
        let back = read(&chat().0, told, SHIFT, 1.0, Some(&last), silent).unwrap();
        assert!(back.gone == [false; 2] && back.same_shape(&bar));
        // Windows' own bar is never the app's to draw over.
        let told = Told { standard: true, ..told };
        assert_eq!(read(&photo().0, told, SHIFT, 1.0, Some(&bar), silent).unwrap().gone, [false; 2]);
    }

    #[test]
    fn a_bar_that_is_gone_is_told_at_twice_the_size() {
        let told = Told { buttons: Some((1706, 44)), ..BY_WINDOWS };
        let bar = read(&twice(&chat()).0, told, SHIFT * 2, 2.0, None, silent).unwrap();
        let now = read(&twice(&photo()).0, told, SHIFT * 2, 2.0, Some(&bar), silent).unwrap();
        assert_eq!(now.gone, [true; 2]);
        let back = read(&twice(&chat()).0, told, SHIFT * 2, 2.0, Some(&now), silent).unwrap();
        assert_eq!(back.gone, [false; 2]);
    }
}
