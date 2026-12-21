//! The strip over a window as the pictures of that window need it: the animations show a picture
//! Windows takes of the app alone, and without this the traffic lights would be gone, and the
//! window's own buttons back, for as long as one lasts.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, ID3D11DeviceContext, ID3D11Resource, ID3D11Texture2D,
};

use super::paint::Outline;

/// What the strip of one window looks like, in pixels from the window's corner.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Dress {
    pub height: i32,
    /// The room of the lights, and how much of the bar moves after them.
    pub shift: i32,
    pub cut: i32,
    /// The first pixels of the moved piece are the edge of the window.
    pub edge: i32,
    /// How wide the window's own buttons are, at its right end.
    pub buttons: i32,
    /// What stays the window's own: its outline, and the square its round corners are in.
    pub outline: Outline,
    /// The lights over the bar, `shift` wide, and the bar behind the window's buttons.
    pub lights: Vec<u32>,
    pub ink: Vec<u32>,
}

static WORN: Mutex<Option<HashMap<isize, Dress>>> = Mutex::new(None);

pub(super) fn wear(hwnd: isize, dress: Dress) {
    let mut worn = WORN.lock().unwrap_or_else(PoisonError::into_inner);
    worn.get_or_insert_default().insert(hwnd, dress);
}

pub(super) fn take_off(hwnd: isize) {
    if let Some(worn) = &mut *WORN.lock().unwrap_or_else(PoisonError::into_inner) {
        worn.remove(&hwnd);
    }
}

/// A rectangle of pixels to put in a picture.
#[derive(Debug, PartialEq)]
struct Patch {
    x: i32,
    y: i32,
    width: i32,
    pixels: Vec<u32>,
}

impl Dress {
    /// What is painted on a picture `width` wide: the lights, then the bar over the window's own
    /// buttons, each without the corner that stays as it is.
    fn patches(&self, width: i32) -> Vec<Patch> {
        let rim = self.outline.rim;
        let (top, corner) = (rim, self.outline.corner.max(rim).min(self.height));
        let mut patches = Vec::new();
        // The moved piece starts a little after the lights: the bar goes on until there.
        let wide = (self.shift + if self.cut > 0 { self.edge } else { 0 }).min(width);
        let light = |x: i32, y: i32| {
            let row = y * self.shift;
            self.lights[(row + x.min(self.shift - 1)) as usize] | 0xFF00_0000
        };
        let own = self.buttons.min((width - wide).max(0));
        let start = width - own;
        for (from, to, inset) in [(top, corner, corner), (corner, self.height, rim)] {
            if from >= to {
                continue;
            }
            if wide > inset {
                patches.push(Patch {
                    x: inset,
                    y: from,
                    width: wide - inset,
                    pixels: (from..to)
                        .flat_map(|y| (inset..wide).map(move |x| (x, y)))
                        .map(|(x, y)| light(x, y))
                        .collect(),
                });
            }
        }
        // Over the buttons it goes on into the round corner, or they would be seen there.
        let rows = (top..corner).map(|y| (y, y + 1, self.outline.inset(y)));
        for (from, to, inset) in rows.chain([(corner, self.height, rim)]) {
            if from < to && own > inset {
                patches.push(Patch {
                    x: start,
                    y: from,
                    width: own - inset,
                    pixels: (from..to)
                        .flat_map(|y| {
                            std::iter::repeat_n(self.ink[y as usize], (own - inset) as usize)
                        })
                        .collect(),
                });
            }
        }
        patches
    }
}

/// Dresses `picture`, the part `crop` of `source`, as the window `hwnd` is on the screen. A window
/// with no strip is left as it is.
pub(crate) fn dress(
    context: &ID3D11DeviceContext,
    hwnd: isize,
    picture: &ID3D11Texture2D,
    source: &ID3D11Texture2D,
    crop: &D3D11_BOX,
) {
    let dress = {
        let worn = WORN.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(dress) = worn.as_ref().and_then(|worn| worn.get(&hwnd)) else {
            return;
        };
        dress.clone()
    };
    let (width, height) = ((crop.right - crop.left) as i32, (crop.bottom - crop.top) as i32);
    if dress.height > height
        || dress.shift <= 0
        || dress.shift * 2 > width
        || dress.edge < 0
        || dress.outline.rim < 0
        || dress.outline.rim >= dress.height
    {
        return;
    }
    let target: &ID3D11Resource = picture;
    let piece = (dress.cut - dress.edge).min(width - dress.shift - dress.edge);
    // SAFETY: Boxes inside of both textures, which are of one format; the pixels outlive the calls.
    unsafe {
        if piece > 0 {
            let from = D3D11_BOX {
                left: crop.left + dress.edge as u32,
                top: crop.top + dress.outline.rim as u32,
                front: 0,
                right: crop.left + (dress.edge + piece) as u32,
                bottom: crop.top + dress.height as u32,
                back: 1,
            };
            let x = (dress.shift + dress.edge) as u32;
            context.CopySubresourceRegion(target, 0, x, dress.outline.rim as u32, 0, source, 0, Some(&from));
        }
        for patch in dress.patches(width) {
            let rows = patch.pixels.len() as u32 / patch.width as u32;
            let at = D3D11_BOX {
                left: patch.x as u32,
                top: patch.y as u32,
                front: 0,
                right: (patch.x + patch.width) as u32,
                bottom: patch.y as u32 + rows,
                back: 1,
            };
            let pixels = patch.pixels.as_ptr().cast();
            context.UpdateSubresource(target, 0, Some(&at), pixels, patch.width as u32 * 4, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lights_and_the_bar_go_at_the_ends_and_the_corners_stay() {
        let dress = Dress {
            height: 30,
            shift: 70,
            cut: 100,
            edge: 2,
            buttons: 138,
            outline: Outline::new(1, true, 1.0),
            lights: vec![0x11; 70 * 30],
            ink: vec![0xFF00_0022; 30],
        };
        let patches = dress.patches(800);
        let places: Vec<_> = patches.iter().map(|p| (p.x, p.y, p.width, p.pixels.len() as i32 / p.width)).collect();
        assert_eq!(places[..2], [(8, 1, 64, 7), (1, 8, 71, 22)]);
        // The bar over the buttons goes into the round corner, a row at a time.
        let own = &places[2..];
        assert!(own[..7].iter().zip(1..).all(|(p, y)| (p.0, p.1, p.3) == (662, y, 1)), "{own:?}");
        assert!(own.windows(2).all(|p| p[0].2 <= p[1].2) && own[0].2 >= 130, "{own:?}");
        assert_eq!(own[7..], [(662, 8, 137, 22)]);
        assert!(patches.iter().all(|p| p.pixels.iter().all(|ink| ink >> 24 == 0xFF)));

        // Maximized there is nothing to leave.
        let full = Dress { outline: Outline::new(0, false, 1.0), cut: 0, ..dress };
        let places: Vec<_> = full.patches(800).iter().map(|p| (p.x, p.y, p.width)).collect();
        assert_eq!(places, [(0, 0, 70), (662, 0, 138)]);
    }

    #[test]
    fn narrow_window_never_produces_negative_button_patch() {
        let dress = Dress {
            height: 30,
            shift: 70,
            cut: 100,
            edge: 4,
            buttons: 138,
            outline: Outline::new(1, true, 1.0),
            lights: vec![0x11; 70 * 30],
            ink: vec![0xFF00_0022; 30],
        };
        let patches = dress.patches(50);
        assert!(patches.iter().all(|p| p.width > 0 && p.x >= 0 && p.x + p.width <= 50));
    }
}
