//! Blurs what is already drawn, each row by as much as is asked: the emojis on their way under the
//! field and the buttons, and those behind the skin tones.

/// Its buffers are kept from one frame to the next.
#[derive(Default)]
pub(in crate::glass_panels) struct Blur {
    pixels: Vec<[f32; 4]>,
    next: Vec<[f32; 4]>,
    sums: Vec<[f32; 4]>,
}

/// How far a mean reaches to each side for two of them to blur by `sigma`.
fn reach(sigma: f32) -> f32 {
    ((6.0 * sigma * sigma + 1.0).sqrt() - 1.0) * 0.5
}

impl Blur {
    /// What `area` (left, top, right, bottom) of `buf`, `w` pixels wide, is with the row `y` of the
    /// buffer blurred by `sigma(y)` pixels: premultiplied blue, green, red and alpha, row by row.
    /// Past the area there is nothing.
    pub(in crate::glass_panels) fn of(
        &mut self,
        buf: &[u32],
        w: usize,
        [x0, y0, x1, y1]: [usize; 4],
        sigma: impl Fn(usize) -> f32,
    ) -> &[[f32; 4]] {
        let (bw, bh) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
        self.pixels.clear();
        for y in y0..y0 + bh {
            self.pixels.extend(
                buf[y * w + x0..y * w + x0 + bw]
                    .iter()
                    .map(|px| px.to_le_bytes().map(f32::from)),
            );
        }
        for _ in 0..2 {
            self.across(bw, bh, |y| reach(sigma(y0 + y)));
            self.down(bw, bh, |y| reach(sigma(y0 + y)));
        }
        &self.pixels
    }

    fn across(&mut self, bw: usize, bh: usize, reach: impl Fn(usize) -> f32) {
        self.next.clear();
        for (y, row) in self.pixels.chunks_exact(bw.max(1)).take(bh).enumerate() {
            let r = reach(y);
            if r < 0.05 {
                self.next.extend_from_slice(row);
                continue;
            }
            self.sums.clear();
            self.sums.push([0.0; 4]);
            let mut sum = [0.0f32; 4];
            for px in row {
                sum = std::array::from_fn(|c| sum[c] + px[c]);
                self.sums.push(sum);
            }
            let sums = &self.sums;
            self.next
                .extend((0..bw).map(|x| mean(x, bw, r, |i| sums[i], |i| row[i])));
        }
        std::mem::swap(&mut self.pixels, &mut self.next);
    }

    fn down(&mut self, bw: usize, bh: usize, reach: impl Fn(usize) -> f32) {
        self.sums.clear();
        self.sums.resize(bw, [0.0; 4]);
        for y in 0..bh {
            for x in 0..bw {
                let (above, px) = (self.sums[y * bw + x], self.pixels[y * bw + x]);
                self.sums.push(std::array::from_fn(|c| above[c] + px[c]));
            }
        }
        self.next.clear();
        for y in 0..bh {
            let r = reach(y);
            if r < 0.05 {
                self.next
                    .extend_from_slice(&self.pixels[y * bw..(y + 1) * bw]);
                continue;
            }
            let (sums, pixels) = (&self.sums, &self.pixels);
            self.next.extend(
                (0..bw).map(|x| mean(y, bh, r, |i| sums[i * bw + x], |i| pixels[i * bw + x])),
            );
        }
        std::mem::swap(&mut self.pixels, &mut self.next);
    }
}

/// The mean of those within `r` of `at`, of `all` in a line, whose running `sum`s are known.
fn mean(
    at: usize,
    all: usize,
    r: f32,
    sum: impl Fn(usize) -> [f32; 4],
    one: impl Fn(usize) -> [f32; 4],
) -> [f32; 4] {
    let whole = r.floor() as usize;
    let part = r - whole as f32;
    let (from, to) = (at.saturating_sub(whole), (at + whole + 1).min(all));
    let (low, high) = (sum(from), sum(to));
    let before = if at > whole {
        one(at - whole - 1)
    } else {
        [0.0; 4]
    };
    let after = if at + whole + 1 < all {
        one(at + whole + 1)
    } else {
        [0.0; 4]
    };
    let share = 1.0 / (2.0 * r + 1.0);
    std::array::from_fn(|c| (high[c] - low[c] + part * (before[c] + after[c])) * share)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_spreads_a_dot_by_as_much_as_asked_and_loses_none_of_it() {
        let (w, h) = (60usize, 60usize);
        let mut buf = vec![0u32; w * h];
        for y in 28..32 {
            for x in 28..32 {
                buf[y * w + x] = 0xFFFF_FFFF;
            }
        }
        let mut blur = Blur::default();
        for sigma in [0.0f32, 1.3, 3.0, 4.0] {
            let out = blur.of(&buf, w, [0, 0, w, h], |_| sigma);
            let total: f32 = out.iter().map(|px| px[3]).sum();
            assert!((total - 16.0 * 255.0).abs() < 4.0, "{sigma}: {total}");
            let spread = |of: &dyn Fn(usize) -> f32| {
                let square = |(i, px): (usize, &[f32; 4])| px[3] * (of(i) - 29.5).powi(2);
                (out.iter().enumerate().map(square).sum::<f32>() / total).sqrt()
            };
            // A dot 4 pixels wide has a spread of its own.
            let wanted = (sigma * sigma + 1.25).sqrt();
            for got in [spread(&|i| (i % w) as f32), spread(&|i| (i / w) as f32)] {
                assert!((got - wanted).abs() < 0.12, "{sigma}: {got}, not {wanted}");
            }
        }
        // Row by row: what is not to be blurred is left as it is.
        let out = blur.of(&buf, w, [0, 0, w, h], |y| if y < 40 { 0.0 } else { 3.0 });
        assert_eq!(out[30 * w + 30], [255.0; 4]);
        assert_eq!(out[30 * w + 33], [0.0; 4]);
    }
}
