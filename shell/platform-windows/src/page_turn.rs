//! One page of a panel giving way to the next: the two go by as one strip, so the page left is
//! still shown, as the picture it was, until it is out of its place.

use super::UiRect;

/// How a page is shown as it turns.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct PageLook {
    /// How far right of its place it is, in pixels.
    pub(super) shift: f32,
    /// `0..=1`.
    pub(super) opacity: f32,
    /// The top and the bottom of the part of it that scrolls, and how far into that what is
    /// scrolled fades out at each.
    pub(super) view: [f32; 2],
    pub(super) fades: [f32; 2],
}

/// A page just turned away from, whose picture is still what the panel shows.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct PageLeft {
    /// Where pages are shown, in the panel's pixels.
    pub(super) page: UiRect,
    /// What lies over the page there and is not part of it.
    pub(super) over: Option<UiRect>,
    pub(super) look: PageLook,
    /// The one before it was not gone yet: how far right its picture was, and its opacity.
    pub(super) before: Option<(f32, f32)>,
}

/// The picture of a page that goes: its place in the panel's pixels, and what is there.
#[derive(Debug, Clone, Default)]
pub(super) struct PagePicture {
    pub(super) at: [usize; 4],
    pub(super) pixels: Vec<u32>,
}

fn smoothstep(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from).max(1e-3)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `pixel` (premultiplied), with that much of it there.
fn part_of(pixel: u32, amount: f32) -> u32 {
    if amount >= 0.999 || pixel == 0 {
        return pixel;
    }
    let amount = (amount.max(0.0) * 256.0) as u32;
    let even = (((pixel & 0x00FF_00FF) * amount) >> 8) & 0x00FF_00FF;
    let odd = (((pixel >> 8) & 0x00FF_00FF) * amount) & 0xFF00_FF00;
    even | odd
}

/// Two premultiplied pixels, one over the other with nothing hidden.
fn both(a: u32, b: u32) -> u32 {
    if a == 0 || b == 0 {
        return a | b;
    }
    [0, 8, 16, 24].into_iter().fold(0, |sum, shift| {
        let part = ((a >> shift) & 0xFF) + ((b >> shift) & 0xFF);
        sum | part.min(0xFF) << shift
    })
}

/// What was shown where pages are, out of the panel's `pixels` (`size`, the panel's origin at
/// `origin` in them): `left` as it was turned, over what was still there of `before` it.
pub(super) fn picture_of(
    pixels: &[u32],
    size: (usize, usize),
    origin: (f32, f32),
    left: &PageLeft,
    before: &PagePicture,
) -> PagePicture {
    let within = |v: f32, most: usize| (v.round().max(0.0) as usize).min(most);
    let (ox, oy) = origin;
    let page = left.page;
    let (x0, x1) = (within(ox + page.x, size.0), within(ox + page.right(), size.0));
    let (y0, y1) = (within(oy + page.y, size.1), within(oy + page.bottom(), size.1));
    let (w, h) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
    let mut out = vec![0u32; w * h];
    if w == 0 || h == 0 {
        return PagePicture::default();
    }
    let look = left.look;
    // The columns of a picture that far right of its place which are still within it.
    let seen = |shift: i32| {
        let from = shift.clamp(0, w as i32) as usize;
        let to = (w as i32 + shift).clamp(0, w as i32) as usize;
        (from, to.max(from))
    };
    let shift = look.shift.round() as i32;
    let (from, to) = seen(shift);
    for y in 0..h {
        let row = y0 + y;
        let at = row as f32 + 0.5 - oy;
        let mut amount = look.opacity;
        if at >= look.view[0] && at < look.view[1] {
            amount *= smoothstep(0.0, look.fades[0], at - look.view[0])
                * smoothstep(0.0, look.fades[1], look.view[1] - at);
        }
        let hides = left.over.filter(|r| at >= r.y && at < r.bottom());
        for x in from..to {
            let source = x0 + (x as i32 - shift) as usize;
            let along = source as f32 + 0.5 - ox;
            if hides.is_some_and(|r| along >= r.x && along < r.right()) {
                continue;
            }
            out[y * w + x] = part_of(pixels[row * size.0 + source], amount);
        }
    }
    if let Some((shift, opacity)) = left.before.filter(|_| before.at == [x0, y0, w, h]) {
        let shift = shift.round() as i32;
        let (from, to) = seen(shift);
        for y in 0..h {
            for x in from..to {
                let was = before.pixels[y * w + (x as i32 - shift) as usize];
                let here = &mut out[y * w + x];
                *here = both(*here, part_of(was, opacity));
            }
        }
    }
    PagePicture {
        at: [x0, y0, w, h],
        pixels: out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 12;
    const H: usize = 6;
    const RED: u32 = 0xFFFF_0000;
    const BLUE: u32 = 0xFF00_00FF;

    fn left(shift: f32, fades: [f32; 2]) -> PageLeft {
        PageLeft {
            page: UiRect::new(1.0, 0.0, 8.0, 4.0),
            over: None,
            look: PageLook {
                shift,
                opacity: 1.0,
                view: [1.0, 4.0],
                fades,
            },
            before: None,
        }
    }

    fn picture(left: &PageLeft, color: u32, before: &PagePicture) -> PagePicture {
        picture_of(&vec![color; W * H], (W, H), (1.0, 1.0), left, before)
    }

    #[test]
    fn a_page_is_left_as_it_was_shown() {
        let still = picture(&left(0.0, [0.0; 2]), RED, &PagePicture::default());
        assert_eq!(still.at, [2, 1, 8, 4]);
        assert!(still.pixels.iter().all(|&p| p == RED));

        // What was scrolled fades where it did; the header over it does not.
        let faded = picture(&left(0.0, [2.0, 0.0]), RED, &PagePicture::default());
        assert_eq!(faded.pixels[0], RED);
        assert!(faded.pixels[8] >> 24 < 0x80, "{:08X}", faded.pixels[8]);
        assert_eq!(faded.pixels[3 * 8], RED);

        // Nor does what lay over it go along.
        let mut named = left(0.0, [0.0; 2]);
        named.over = Some(UiRect::new(3.0, 1.0, 2.0, 2.0));
        let named = picture(&named, RED, &PagePicture::default());
        assert_eq!((named.pixels[8 + 2], named.pixels[8 + 4]), (0, RED));
    }

    /// Turned again half way, the two pages on their way are one picture, each where it was.
    #[test]
    fn turned_again_half_way_both_pages_go_on_from_where_they_were() {
        let first = picture(&left(0.0, [0.0; 2]), RED, &PagePicture::default());
        let mut again = left(5.0, [0.0; 2]);
        again.before = Some((-3.0, 1.0));
        let both = picture(&again, BLUE, &first);
        let row: Vec<u32> = both.pixels[..8].to_vec();
        assert_eq!(row, [RED, RED, RED, RED, RED, BLUE, BLUE, BLUE]);
    }

    #[test]
    fn pictures_fading_into_each_other_never_run_over() {
        assert_eq!(both(part_of(0xFFFF_FFFF, 0.5), part_of(0xFFFF_FFFF, 0.5)), 0xFEFE_FEFE);
        assert_eq!(both(0xFFFF_FFFF, 0xFFFF_FFFF), 0xFFFF_FFFF);
    }
}
