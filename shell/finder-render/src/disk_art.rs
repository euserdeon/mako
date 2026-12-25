//! The disks in 3D. `assets/disks` has how they are made; here are the pictures, 256 pixels a side,
//! and what makes them as small as they are shown.

use shell_core::IconBitmap;
use shell_ports::DiskKind;

const SIDE: usize = 256;

type Art = [u8; SIDE * SIDE * 4];

/// Premultiplied BGRA.
static HARD: &Art = include_bytes!("disks/hard.bgra");
static EXTERNAL: &Art = include_bytes!("disks/external.bgra");
static OPTICAL: &Art = include_bytes!("disks/optical.bgra");
static SERVER: &Art = include_bytes!("disks/server.bgra");

/// The picture of a kind of disk, `size` pixels a side.
pub fn icon(kind: DiskKind, size: u32) -> IconBitmap {
    let art = match kind {
        DiskKind::Hard => HARD,
        DiskKind::External => EXTERNAL,
        DiskKind::Optical => OPTICAL,
        DiskKind::Server => SERVER,
    };
    let side = (size as usize).clamp(1, SIDE);
    IconBitmap::new(side as u32, side as u32, shrink(art, side))
}

/// Each pixel is the average of all of the picture that falls in it.
fn shrink(art: &Art, side: usize) -> Vec<u32> {
    let pixels = art.as_chunks::<4>().0;
    if side == SIDE {
        return pixels.iter().map(|px| u32::from_le_bytes(*px)).collect();
    }
    let step = SIDE as f32 / side as f32;
    // Which pixels of the picture fall in the `at`-th of the small one, and how much of each.
    let parts = |at: usize| {
        let (from, to) = (at as f32 * step, (at + 1) as f32 * step);
        let last = (to.ceil() as usize).min(SIDE);
        (from as usize..last).map(move |i| (i, (to.min((i + 1) as f32) - from.max(i as f32)).max(0.0)))
    };
    // Across first, then down.
    let mut rows = vec![[0f32; 4]; side * SIDE];
    for (row, line) in rows.chunks_exact_mut(side).zip(pixels.as_chunks::<SIDE>().0) {
        for (x, sum) in row.iter_mut().enumerate() {
            for (i, much) in parts(x) {
                for (sum, &byte) in sum.iter_mut().zip(&line[i]) {
                    *sum += f32::from(byte) * much;
                }
            }
        }
    }
    let mut out = Vec::with_capacity(side * side);
    for y in 0..side {
        for x in 0..side {
            let mut sum = [0f32; 4];
            for (i, much) in parts(y) {
                for (sum, value) in sum.iter_mut().zip(rows[i * side + x]) {
                    *sum += value * much;
                }
            }
            out.push(u32::from_le_bytes(sum.map(|value| (value / (step * step) + 0.5) as u8)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_disk_is_drawn_at_every_size_and_none_looks_like_another() {
        let kinds = [DiskKind::Hard, DiskKind::External, DiskKind::Optical, DiskKind::Server];
        for size in [14, 16, 18, 32, 48, 64, 128, 255, 256] {
            let icons = kinds.map(|kind| icon(kind, size));
            for (i, icon) in icons.iter().enumerate() {
                assert_eq!((icon.width, icon.height), (size, size));
                let inked = icon.bgra_premul.iter().filter(|&&px| px >> 24 > 128).count();
                assert!(inked * 4 > icon.bgra_premul.len(), "{:?} at {size} is seen", kinds[i]);
                // Premultiplied: no colour is over its alpha.
                let is_right = |px: &u32| px.to_le_bytes()[..3].iter().all(|&c| u32::from(c) <= (px >> 24) + 1);
                assert!(icon.bgra_premul.iter().all(is_right));
                assert!(icons[..i].iter().all(|other| other.bgra_premul != icon.bgra_premul));
            }
        }
    }
}
