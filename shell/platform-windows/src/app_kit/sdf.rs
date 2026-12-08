//! Small glyphs drawn from signed distances: the shapes they are built from and the
//! rasterizer that turns a distance function into an alpha mask.

/// Rasterizes a white alpha mask, `size` pixels a side (8 to 64), from `distance(x, y,
/// stroke)`: the signed distance to the glyph at a point of the square `-1..=1`, with the
/// half-width of a stroke in the same units.
pub(crate) fn glyph_mask(size: u32, distance: impl Fn(f32, f32, f32) -> f32) -> Vec<u8> {
    let side = size.clamp(8, 64) as f32;
    let mut mask = vec![0u8; side as usize * side as usize];
    let stroke = (side * 0.085).clamp(1.0, 2.1) / (side * 0.5);

    for y in 0..side as usize {
        let ny = ((y as f32 + 0.5) / side) * 2.0 - 1.0;
        for x in 0..side as usize {
            let nx = ((x as f32 + 0.5) / side) * 2.0 - 1.0;
            let distance = distance(nx, ny, stroke);
            let coverage = (0.5 - distance * (side * 0.5)).clamp(0.0, 1.0);
            mask[y * side as usize + x] = (coverage * 255.0 + 0.5) as u8;
        }
    }
    mask
}

pub(crate) fn segment(x: f32, y: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let pax = x - ax;
    let pay = y - ay;
    let bax = bx - ax;
    let bay = by - ay;
    let len = (bax * bax + bay * bay).max(1e-6);
    let h = ((pax * bax + pay * bay) / len).clamp(0.0, 1.0);
    ((pax - bax * h).powi(2) + (pay - bay * h).powi(2)).sqrt()
}

pub(crate) fn circle(x: f32, y: f32, radius: f32) -> f32 {
    (x * x + y * y).sqrt() - radius
}

pub(crate) fn ring(x: f32, y: f32, radius: f32, stroke: f32) -> f32 {
    ((x * x + y * y).sqrt() - radius).abs() - stroke
}

pub(crate) fn rounded_box(x: f32, y: f32, half_x: f32, half_y: f32, radius: f32) -> f32 {
    let qx = x.abs() - half_x + radius;
    let qy = y.abs() - half_y + radius;
    (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - radius
}

pub(crate) fn rounded_box_outline(
    x: f32,
    y: f32,
    half_x: f32,
    half_y: f32,
    radius: f32,
    stroke: f32,
) -> f32 {
    rounded_box(x, y, half_x, half_y, radius).abs() - stroke
}
