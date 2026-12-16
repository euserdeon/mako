//! Core math primitives, superellipse/blob SDFs, optical functions (Snell, Fresnel),
//! spring dynamics, and fast `u32` (0x00RRGGBB) pixel operations.

/// 2D single-precision vector.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

impl Vec2 {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };

    #[inline]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    #[inline]
    pub fn dot(self, rhs: Self) -> f32 {
        self.x * rhs.x + self.y * rhs.y
    }

    #[inline]
    pub fn length_sq(self) -> f32 {
        self.x * self.x + self.y * self.y
    }

    #[inline]
    pub fn length(self) -> f32 {
        self.length_sq().sqrt()
    }

    #[inline]
    pub fn normalize_or_zero(self) -> Self {
        let len_sq = self.length_sq();
        if len_sq > 1e-12 {
            let inv = len_sq.sqrt().recip();
            Self::new(self.x * inv, self.y * inv)
        } else {
            Self::ZERO
        }
    }
}

/// Linear-like normalized RGB color in `[0.0, 1.0]`.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ColorRgb {
    pub r: f32,
    pub g: f32,
    pub b: f32,
}

impl ColorRgb {
    pub const BLACK: Self = Self {
        r: 0.0,
        g: 0.0,
        b: 0.0,
    };
    pub const WHITE: Self = Self {
        r: 1.0,
        g: 1.0,
        b: 1.0,
    };

    #[inline]
    pub const fn new(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b }
    }

    #[inline]
    pub fn from_xrgb(px: u32) -> Self {
        const INV_255: f32 = 1.0 / 255.0;
        Self {
            r: ((px >> 16) & 0xFF) as f32 * INV_255,
            g: ((px >> 8) & 0xFF) as f32 * INV_255,
            b: (px & 0xFF) as f32 * INV_255,
        }
    }

    #[inline]
    pub fn to_xrgb(self) -> u32 {
        // 32-bit signed cvttss2si avoids 64-bit unsigned float-to-u32 range checks.
        let r = (self.r.clamp(0.0, 1.0) * 255.0 + 0.5) as i32 as u32;
        let g = (self.g.clamp(0.0, 1.0) * 255.0 + 0.5) as i32 as u32;
        let b = (self.b.clamp(0.0, 1.0) * 255.0 + 0.5) as i32 as u32;
        (r << 16) | (g << 8) | b
    }

    #[inline]
    pub fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            r: self.r + (other.r - self.r) * t,
            g: self.g + (other.g - self.g) * t,
            b: self.b + (other.b - self.b) * t,
        }
    }

    #[inline]
    pub fn add_scaled(self, other: Self, scale: f32) -> Self {
        Self {
            r: self.r + other.r * scale,
            g: self.g + other.g * scale,
            b: self.b + other.b * scale,
        }
    }

    /// Adjusts saturation around Rec.709 luma without leaving `[0, 1]` unnecessarily.
    #[inline]
    pub fn boost_saturation(self, factor: f32) -> Self {
        let luma = 0.2126 * self.r + 0.7152 * self.g + 0.0722 * self.b;
        Self {
            r: (luma + (self.r - luma) * factor).clamp(0.0, 1.0),
            g: (luma + (self.g - luma) * factor).clamp(0.0, 1.0),
            b: (luma + (self.b - luma) * factor).clamp(0.0, 1.0),
        }
    }
}

/// Hermite smoothstep mapping `edge0..edge1` to `0..1`.
#[inline]
pub fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let denom = edge1 - edge0;
    if denom.abs() < 1e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / denom).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Sanitizes an arbitrary float to a finite value within `[min, max]`.
#[inline]
pub fn sanitize_f32(value: f32, default: f32, min: f32, max: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        default.clamp(min, max)
    }
}

/// Corner reach multiplier for Apple-style continuous squircle corners.
///
/// A quartic superellipse (`|x/R|^4 + |y/R|^4 = 1`) meets each straight edge with zero curvature
/// (`G3` continuity), making corners fuller than a circular arc of the same radius. Extending the
/// corner span by `1.35x` (clamped to `min(half_x, half_y)`) preserves the expected visual corner
/// depth while providing the gradual continuous lead-in from straight sides.
pub const CONTINUOUS_CORNER_SPAN: f32 = 1.35;

/// Smoothly blends from a continuous squircle (`1.0`) for rounded rectangles down to an exact
/// circular arc (`0.0`) as `corner_radius` approaches `min(half_x, half_y)`.
///
/// This keeps full capsules, circular knobs, traffic lights, and liquid launch droplets perfectly
/// round while giving windows, cards, buttons, menus, tiles, and the Dock continuous corners.
#[inline]
pub fn continuous_corner_mix(half_size: Vec2, corner_radius: f32) -> f32 {
    let min_half = half_size.x.min(half_size.y);
    if min_half <= 0.0 || corner_radius <= 0.0 {
        return 0.0;
    }
    let r = corner_radius.min(min_half);
    let round_ratio = r / min_half;
    let t = ((round_ratio - 0.72) / (0.94 - 0.72)).clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}

/// Effective corner span along each axis for a continuous rounded rectangle.
///
/// Points with `|x| <= half_size.x - span` or `|y| <= half_size.y - span` lie strictly in the
/// flat straight-edge regions where the SDF depends on a single axis.
#[inline]
pub fn continuous_corner_span(half_size: Vec2, corner_radius: f32) -> f32 {
    let min_half = half_size.x.min(half_size.y).max(0.0);
    let r = corner_radius.clamp(0.0, min_half);
    if r <= 0.0 {
        return 0.0;
    }
    let mix = continuous_corner_mix(half_size, r);
    (r * (1.0 + (CONTINUOUS_CORNER_SPAN - 1.0) * mix)).min(min_half)
}

/// Signed distance field and outward unit normal for a continuous squircle rounded rectangle.
///
/// Automatically transitions from a `G3`-continuous quartic superellipse corner (`n = 4`) on
/// rounded rectangles to an exact circular arc (`n = 2`) on capsules and circles so full pills
/// never look boxy. Works accurately at any positive size, including sub-pixel radii.
#[inline]
pub fn sdf_continuous_rect_with_grad(p: Vec2, half_size: Vec2, corner_radius: f32) -> (f32, Vec2) {
    let a = half_size.x.max(0.0);
    let b = half_size.y.max(0.0);
    let half = Vec2::new(a, b);
    let mix = continuous_corner_mix(half, corner_radius);
    let r = continuous_corner_span(half, corner_radius);

    let qx = p.x.abs() - (a - r);
    let qy = p.y.abs() - (b - r);
    let sx = if p.x < 0.0 { -1.0 } else { 1.0 };
    let sy = if p.y < 0.0 { -1.0 } else { 1.0 };

    if qx <= 0.0 || qy <= 0.0 {
        return if qx > qy {
            (qx - r, Vec2::new(sx, 0.0))
        } else {
            (qy - r, Vec2::new(0.0, sy))
        };
    }

    let dist2 = (qx * qx + qy * qy).sqrt();
    let inv2 = dist2.max(1e-6).recip();
    let n2x = qx * inv2;
    let n2y = qy * inv2;
    let d2 = dist2 - r;

    if r <= 1e-4 || mix <= 1e-4 {
        return (d2, Vec2::new(sx * n2x, sy * n2y));
    }

    let qx2 = qx * qx;
    let qy2 = qy * qy;
    let sum4 = qx2 * qx2 + qy2 * qy2;
    let s2 = sum4.sqrt();
    let dist4 = s2.sqrt();
    let inv_d3 = (s2 * dist4).max(1e-12).recip();
    let gx = qx * qx2 * inv_d3;
    let gy = qy * qy2 * inv_d3;
    let slope = (gx * gx + gy * gy).sqrt().max(1e-6);
    let inv_slope = slope.recip();
    let n4x = gx * inv_slope;
    let n4y = gy * inv_slope;
    let d4 = (dist4 - r) * inv_slope;

    if mix >= 1.0 - 1e-4 {
        return (d4, Vec2::new(sx * n4x, sy * n4y));
    }

    let nx = n2x + (n4x - n2x) * mix;
    let ny = n2y + (n4y - n2y) * mix;
    let n_inv = (nx * nx + ny * ny).sqrt().max(1e-6).recip();
    let d = d2 + (d4 - d2) * mix;
    (d, Vec2::new(sx * nx * n_inv, sy * ny * n_inv))
}

/// Signed distance for a continuous squircle rounded rectangle (negative inside, `0` on edge).
#[inline]
pub fn sdf_continuous_rect(p: Vec2, half_size: Vec2, corner_radius: f32) -> f32 {
    sdf_continuous_rect_with_grad(p, half_size, corner_radius).0
}

/// Exact horizontal half-extent of a continuous rounded rectangle at vertical offset `dy >= 0`
/// from its center. Returns `0.0` when `dy > half_y`.
#[inline]
pub fn continuous_corner_half_span(half_x: f32, half_y: f32, corner_radius: f32, dy: f32) -> f32 {
    let hx = half_x.max(0.0);
    let hy = half_y.max(0.0);
    let dy = dy.abs();
    if dy > hy {
        return 0.0;
    }
    let half = Vec2::new(hx, hy);
    let mix = continuous_corner_mix(half, corner_radius);
    let r = continuous_corner_span(half, corner_radius);
    let qy = (dy - (hy - r)).max(0.0);
    if qy <= 0.0 || r <= 1e-4 {
        return hx;
    }
    if qy >= r {
        return (hx - r).max(0.0);
    }
    let qx2 = (r * r - qy * qy).max(0.0).sqrt();
    if mix <= 1e-4 {
        return (hx - r) + qx2;
    }
    let r2 = r * r;
    let qy2 = qy * qy;
    let qx4 = (r2 * r2 - qy2 * qy2).max(0.0).sqrt().sqrt();
    if mix >= 1.0 - 1e-4 {
        return (hx - r) + qx4;
    }
    // Refine the blended zero-crossing with two Newton steps so hit masks match the SDF.
    let mut x = (hx - r) + qx2 + (qx4 - qx2) * mix;
    for _ in 0..2 {
        let (d, g) = sdf_continuous_rect_with_grad(Vec2::new(x, dy), half, corner_radius);
        if g.x.abs() > 1e-4 {
            x = (x - d / g.x).clamp((hx - r).max(0.0), hx);
        }
    }
    x
}

/// Point `(qx, qy)` on the first-quadrant corner curve (offset from the inner corner origin
/// `(half_x - span, half_y - span)`) at parameter `t` in `0.0..=1.0`, sweeping from `(span, 0)`
/// at `t = 0` to `(0, span)` at `t = 1`.
#[inline]
pub fn continuous_corner_point(half_size: Vec2, corner_radius: f32, t: f32) -> Vec2 {
    let t = t.clamp(0.0, 1.0);
    let r = continuous_corner_span(half_size, corner_radius);
    if r <= 1e-4 {
        return Vec2::ZERO;
    }
    let mix = continuous_corner_mix(half_size, corner_radius);
    let theta = t * std::f32::consts::FRAC_PI_2;
    let (sin_t, cos_t) = theta.sin_cos();
    let p2 = Vec2::new(r * cos_t, r * sin_t);
    if mix <= 1e-4 {
        return p2;
    }
    let p4 = Vec2::new(r * cos_t.max(0.0).sqrt(), r * sin_t.max(0.0).sqrt());
    if mix >= 1.0 - 1e-4 {
        return p4;
    }
    let mut q = Vec2::new(p2.x + (p4.x - p2.x) * mix, p2.y + (p4.y - p2.y) * mix);
    let inner = Vec2::new((half_size.x - r).max(0.0), (half_size.y - r).max(0.0));
    for _ in 0..2 {
        let (d, g) = sdf_continuous_rect_with_grad(
            Vec2::new(inner.x + q.x, inner.y + q.y),
            half_size,
            corner_radius,
        );
        q = Vec2::new((q.x - d * g.x).clamp(0.0, r), (q.y - d * g.y).clamp(0.0, r));
    }
    q
}

/// Signed distance field and exact unit outward gradient for an Apple-style continuous
/// rounded squircle (flat straight edges + superellipse corners of radius `corner_radius`).
#[inline]
pub fn sdf_rounded_squircle_with_grad(
    p: Vec2,
    half_size: Vec2,
    corner_radius: f32,
    exponent: f32,
) -> (f32, Vec2) {
    let a = half_size.x.max(2.0);
    let b = half_size.y.max(2.0);
    let r = corner_radius.clamp(0.0, a.min(b));

    if r < 1.0 {
        let qx = p.x.abs() - a;
        let qy = p.y.abs() - b;
        let sx = if p.x < 0.0 { -1.0 } else { 1.0 };
        let sy = if p.y < 0.0 { -1.0 } else { 1.0 };
        if qx > 0.0 && qy > 0.0 {
            let len = (qx * qx + qy * qy).sqrt();
            let inv = len.recip();
            return (len, Vec2::new(sx * qx * inv, sy * qy * inv));
        }
        return if qx > qy {
            (qx, Vec2::new(sx, 0.0))
        } else {
            (qy, Vec2::new(0.0, sy))
        };
    }

    let ax = p.x.abs();
    let ay = p.y.abs();
    let inner_x = (a - r).max(0.0);
    let inner_y = (b - r).max(0.0);
    let qx = ax - inner_x;
    let qy = ay - inner_y;
    let sx = if p.x < 0.0 { -1.0 } else { 1.0 };
    let sy = if p.y < 0.0 { -1.0 } else { 1.0 };

    if qx > 0.0 && qy > 0.0 {
        let (d, g) = sdf_superellipse_with_grad(Vec2::new(qx, qy), Vec2::new(r, r), exponent);
        (d, Vec2::new(sx * g.x, sy * g.y))
    } else if qx > qy {
        (qx - r, Vec2::new(sx, 0.0))
    } else {
        (qy - r, Vec2::new(0.0, sy))
    }
}

/// Evaluates the gradient-normalized superellipse SDF and its exact unit outward normal
/// in a single pass, avoiding finite-difference re-evaluations.
#[inline]
pub fn sdf_superellipse_with_grad(p: Vec2, half_size: Vec2, exponent: f32) -> (f32, Vec2) {
    let a = half_size.x.max(1.0);
    let b = half_size.y.max(1.0);
    let n = exponent.clamp(2.0, 16.0);

    let ax = p.x.abs();
    let ay = p.y.abs();
    let u = ax / a;
    let v = ay / b;

    if u < 1e-6 && v < 1e-6 {
        return (-a.min(b), Vec2::new(1.0, 0.0));
    }

    let (s, s_pow_1_minus_n, u_nm1, v_nm1) = if (n - 4.0).abs() < 1e-4 {
        let u2 = u * u;
        let v2 = v * v;
        let sum = u2 * u2 + v2 * v2;
        let s2 = sum.sqrt();
        let s = s2.sqrt();
        let s3 = s2 * s;
        (s, s3.recip(), u2 * u, v2 * v)
    } else if (n - 2.0).abs() < 1e-4 {
        let s = (u * u + v * v).sqrt();
        (s, s.recip(), u, v)
    } else {
        let u_n = u.powf(n);
        let v_n = v.powf(n);
        let s = (u_n + v_n).powf(n.recip());
        let nm1 = n - 1.0;
        let s_pow = s.powf(1.0 - n);
        (s, s_pow, u.powf(nm1), v.powf(nm1))
    };

    let gx_mag = s_pow_1_minus_n * u_nm1 / a;
    let gy_mag = s_pow_1_minus_n * v_nm1 / b;
    let grad_len = (gx_mag * gx_mag + gy_mag * gy_mag).sqrt().max(1e-6);
    let inv_grad = grad_len.recip();

    let d = ((s - 1.0) * inv_grad).max(-a.min(b));
    let gx = if p.x < 0.0 { -gx_mag } else { gx_mag } * inv_grad;
    let gy = if p.y < 0.0 { -gy_mag } else { gy_mag } * inv_grad;
    (d, Vec2::new(gx, gy))
}

/// Gradient-normalized superellipse signed distance field in pixel units.
///
/// Negative inside the shape, `0.0` on the boundary, positive outside.
/// `half_size` holds `(a, b) > 0`; `exponent` controls squircle sharpness (`2.0` = ellipse,
/// `4.0` = Apple-like continuous squircle, higher = sharper corners).
#[inline]
pub fn sdf_superellipse(p: Vec2, half_size: Vec2, exponent: f32) -> f32 {
    sdf_superellipse_with_grad(p, half_size, exponent).0
}

/// Polynomial smooth minimum (Inigo Quilez) for fluid blob merging.
///
/// `k` is the smooth blend radius in pixels (`k <= 0` reduces to exact union `min(a, b)`).
#[inline]
pub fn smin_poly(a: f32, b: f32, k: f32) -> f32 {
    if k <= 1e-5 {
        return a.min(b);
    }
    let h = (k - (a - b).abs()).max(0.0) / k;
    a.min(b) - h * h * k * 0.25
}

/// Analytic polynomial smooth minimum returning both merged distance and exact gradient.
#[inline]
pub fn smin_poly_with_grad(a: f32, ga: Vec2, b: f32, gb: Vec2, k: f32) -> (f32, Vec2) {
    if k <= 1e-5 {
        return if a <= b { (a, ga) } else { (b, gb) };
    }
    let diff = (a - b).abs();
    if diff >= k {
        return if a <= b { (a, ga) } else { (b, gb) };
    }
    let h = (k - diff) / k;
    let d = a.min(b) - h * h * k * 0.25;
    let w = 0.5 * h;
    let inv_w = 1.0 - w;
    let grad = if a <= b {
        Vec2::new(ga.x * inv_w + gb.x * w, ga.y * inv_w + gb.y * w)
    } else {
        Vec2::new(gb.x * inv_w + ga.x * w, gb.y * inv_w + ga.y * w)
    };
    (d, grad)
}

/// Schlick Fresnel reflection factor for a dielectric surface given `cos_theta = N.z` and `ior`.
#[inline]
pub fn fresnel_schlick(cos_theta: f32, ior: f32) -> f32 {
    let ior = ior.clamp(1.0, 3.0);
    let r0_root = (ior - 1.0) / (ior + 1.0);
    let f0 = r0_root * r0_root;
    let one_minus = (1.0 - cos_theta.clamp(0.0, 1.0)).clamp(0.0, 1.0);
    let m2 = one_minus * one_minus;
    f0 + (1.0 - f0) * (m2 * m2 * one_minus)
}

/// Computes 2D pixel refraction displacement via Snell's law for a vertical camera ray `(0, 0, -1)`
/// entering a surface with unit normal `(nx, ny, nz)` (`nz > 0`) and optical thickness `thickness`.
#[inline]
pub fn refract_offset_2d(nx: f32, ny: f32, nz: f32, ior: f32, thickness: f32) -> Vec2 {
    let eta = ior.clamp(1.0, 2.5).recip();
    let cos_i = nz.clamp(0.05, 1.0);
    let sin_t_sq = eta * eta * (1.0 - cos_i * cos_i);
    let cos_t = (1.0 - sin_t_sq).max(0.04).sqrt();
    // Refracted ray R = eta * I + (eta * cos_i - cos_t) * N, with I = (0, 0, -1).
    let factor = eta * cos_i - cos_t;
    let rx = factor * nx;
    let ry = factor * ny;
    let rz = (-eta + factor * cos_i).min(-0.15);
    // Project ray to background plane at distance `thickness`.
    let scale = thickness / (-rz);
    Vec2::new(rx * scale, ry * scale)
}

/// Parameters for a damped harmonic oscillator (spring).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpringParams {
    /// Spring stiffness `k` (N/m equivalent). Typical range: `40.0..600.0`.
    pub stiffness: f32,
    /// Viscous damping `c`. Typical range: `4.0..60.0`.
    pub damping: f32,
}

impl Default for SpringParams {
    fn default() -> Self {
        Self {
            stiffness: 180.0,
            damping: 20.0,
        }
    }
}

impl SpringParams {
    #[inline]
    pub fn sanitized(self) -> Self {
        Self {
            stiffness: sanitize_f32(self.stiffness, 180.0, 1.0, 2000.0),
            damping: sanitize_f32(self.damping, 20.0, 0.5, 200.0),
        }
    }

    /// Critical damping value `2 * sqrt(k)` for unit mass.
    #[inline]
    pub fn critical_damping(self) -> f32 {
        2.0 * self.stiffness.max(1.0).sqrt()
    }
}

/// 1D spring animator using sub-stepped semi-implicit Euler for unconditional stability
/// across high stiffness values and frame spikes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring1D {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
}

impl Spring1D {
    #[inline]
    pub const fn new(initial: f32) -> Self {
        Self {
            value: initial,
            velocity: 0.0,
            target: initial,
        }
    }

    #[inline]
    pub fn set_target(&mut self, target: f32) {
        if target.is_finite() {
            self.target = target;
        }
    }

    /// Advances the spring by `dt` seconds. Large `dt` values are clamped and sub-stepped.
    #[inline]
    pub fn step(&mut self, dt: f32, params: SpringParams) -> f32 {
        let dt = sanitize_f32(dt, 0.0, 0.0, 0.1);
        if dt <= 0.0 {
            return self.value;
        }
        let p = params.sanitized();
        // Sub-step at <= 4 ms so stiff springs (up to k=2000) never diverge.
        const MAX_SUBSTEP: f32 = 0.004;
        let steps = ((dt / MAX_SUBSTEP).ceil() as u32).clamp(1, 32);
        let h = dt / steps as f32;

        for _ in 0..steps {
            let accel = (self.target - self.value) * p.stiffness - self.velocity * p.damping;
            self.velocity += accel * h;
            self.value += self.velocity * h;
        }

        // Snap cleanly once settled to avoid sub-pixel micro-jitter and f32 ULP stalling
        // on large pixel coordinates (e.g. x ~ 500..2000) under stiff springs.
        if (self.target - self.value).abs() < 2e-3 && self.velocity.abs() < 2e-2 {
            self.value = self.target;
            self.velocity = 0.0;
        }
        self.value
    }

    #[inline]
    pub fn is_settled(&self) -> bool {
        (self.target - self.value).abs() < 2e-3 && self.velocity.abs() < 2e-2
    }
}

/// 2D spring animator for smooth fluid glass lens / blob motion.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring2D {
    pub x: Spring1D,
    pub y: Spring1D,
}

impl Spring2D {
    #[inline]
    pub const fn new(initial: Vec2) -> Self {
        Self {
            x: Spring1D::new(initial.x),
            y: Spring1D::new(initial.y),
        }
    }

    #[inline]
    pub fn set_target(&mut self, target: Vec2) {
        self.x.set_target(target.x);
        self.y.set_target(target.y);
    }

    #[inline]
    pub fn value(&self) -> Vec2 {
        Vec2::new(self.x.value, self.y.value)
    }

    #[inline]
    pub fn step(&mut self, dt: f32, params: SpringParams) -> Vec2 {
        Vec2::new(self.x.step(dt, params), self.y.step(dt, params))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn superellipse_sdf_boundary_and_interior_are_consistent() {
        let half = Vec2::new(100.0, 60.0);
        // Center is strictly inside.
        let center = sdf_superellipse(Vec2::ZERO, half, 4.0);
        assert!(center < -50.0, "center={center}");

        // Exact cardinal boundary points have zero distance.
        assert!(sdf_superellipse(Vec2::new(100.0, 0.0), half, 4.0).abs() < 1e-4);
        assert!(sdf_superellipse(Vec2::new(0.0, 60.0), half, 4.0).abs() < 1e-4);

        // One pixel outside cardinal boundary should be ~+1.0 px (unit gradient).
        let out_x = sdf_superellipse(Vec2::new(101.0, 0.0), half, 4.0);
        assert!((out_x - 1.0).abs() < 0.05, "out_x={out_x}");
        let out_y = sdf_superellipse(Vec2::new(0.0, 61.0), half, 4.0);
        assert!((out_y - 1.0).abs() < 0.05, "out_y={out_y}");

        // Higher exponent yields fuller corners than ellipse (n=2).
        let corner = Vec2::new(80.0, 48.0);
        let d_ellipse = sdf_superellipse(corner, half, 2.0);
        let d_squircle = sdf_superellipse(corner, half, 4.0);
        assert!(d_squircle < d_ellipse);
    }

    #[test]
    fn smin_poly_merges_smoothly_and_never_exceeds_hard_min() {
        let d_hard = 5.0_f32.min(7.0);
        let d_smooth = smin_poly(5.0, 7.0, 24.0);
        assert!(d_smooth < d_hard);
        // When shapes are far apart (> k), smin equals exact min.
        assert_eq!(smin_poly(0.0, 50.0, 20.0), 0.0);
        // k = 0 reduces to hard min.
        assert_eq!(smin_poly(3.0, 4.0, 0.0), 3.0);
    }

    #[test]
    fn fresnel_increases_at_grazing_angles() {
        let normal_incidence = fresnel_schlick(1.0, 1.5);
        let grazing = fresnel_schlick(0.05, 1.5);
        assert!((normal_incidence - 0.04).abs() < 1e-4);
        assert!(grazing > 0.75);
    }

    #[test]
    fn refract_offset_is_zero_on_flat_surface_and_scales_with_ior() {
        let flat = refract_offset_2d(0.0, 0.0, 1.0, 1.45, 24.0);
        assert!(flat.length() < 1e-5);

        let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;
        let bent_low = refract_offset_2d(inv_sqrt2, 0.0, inv_sqrt2, 1.15, 24.0);
        let bent_high = refract_offset_2d(inv_sqrt2, 0.0, inv_sqrt2, 1.65, 24.0);
        assert!(bent_high.x.abs() > bent_low.x.abs());
    }

    #[test]
    fn spring_1d_converges_critically_and_with_underdamped_overshoot() {
        // Underdamped spring should overshoot target before settling.
        let underdamped = SpringParams {
            stiffness: 250.0,
            damping: 8.0,
        };
        let mut s = Spring1D::new(0.0);
        s.set_target(100.0);
        let mut max_val = 0.0_f32;
        for _ in 0..300 {
            let v = s.step(1.0 / 60.0, underdamped);
            max_val = max_val.max(v);
        }
        assert!(max_val > 105.0, "expected overshoot, got {max_val}");
        assert!((s.value - 100.0).abs() < 0.2, "did not settle: {}", s.value);

        // Overdamped/critically damped spring should converge without overshoot.
        let critical = SpringParams {
            stiffness: 200.0,
            damping: 2.0 * 200.0_f32.sqrt(),
        };
        let mut sc = Spring1D::new(0.0);
        sc.set_target(100.0);
        for _ in 0..180 {
            let v = sc.step(1.0 / 60.0, critical);
            assert!(v <= 100.5, "unexpected overshoot: {v}");
        }
        assert!(sc.is_settled());
    }

    #[test]
    fn spring_survives_nan_and_huge_dt() {
        let mut s = Spring1D::new(10.0);
        s.set_target(f32::NAN);
        assert_eq!(s.target, 10.0);
        s.set_target(50.0);
        let v = s.step(
            999.0,
            SpringParams {
                stiffness: 2000.0,
                damping: 10.0,
            },
        );
        assert!(v.is_finite());
    }

    #[test]
    fn continuous_rect_is_squircle_for_rounded_rects_and_exact_circle_for_capsules() {
        // Standard card/window corner (`round_ratio` well below 0.72): full continuous squircle.
        let card = Vec2::new(100.0, 60.0);
        let r = 16.0;
        assert!((continuous_corner_mix(card, r) - 1.0).abs() < 1e-5);
        let span = continuous_corner_span(card, r);
        assert!((span - r * CONTINUOUS_CORNER_SPAN).abs() < 1e-4);

        // Straight cardinal edges have exact 0 distance and unit normals.
        let (dx, gx) = sdf_continuous_rect_with_grad(Vec2::new(card.x, 0.0), card, r);
        assert!(dx.abs() < 1e-5 && (gx.x - 1.0).abs() < 1e-5 && gx.y.abs() < 1e-5);
        let (dy, gy) = sdf_continuous_rect_with_grad(Vec2::new(0.0, -card.y), card, r);
        assert!(dy.abs() < 1e-5 && gy.x.abs() < 1e-5 && (gy.y + 1.0).abs() < 1e-5);

        // At the 45-degree corner diagonal, a continuous squircle extends further toward the box
        // vertex than a circular arc of radius `r`, giving a softer transition from the sides.
        let inset = r * (1.0 - std::f32::consts::FRAC_1_SQRT_2);
        let diag_circ = Vec2::new(card.x - inset, card.y - inset);
        let (d_sq, g_sq) = sdf_continuous_rect_with_grad(diag_circ, card, r);
        assert!(d_sq < -0.5, "squircle should be fuller at 45°: d={d_sq}");
        assert!((g_sq.length() - 1.0).abs() < 1e-4, "unit normal: {g_sq:?}");

        // Full capsule (`r == half_y`) stays an exact semicircular pill (`mix == 0`).
        let pill = Vec2::new(40.0, 14.0);
        assert_eq!(continuous_corner_mix(pill, 14.0), 0.0);
        assert_eq!(continuous_corner_span(pill, 14.0), 14.0);
        let pill_diag = Vec2::new(
            (40.0 - 14.0) + 14.0 * std::f32::consts::FRAC_1_SQRT_2,
            14.0 * std::f32::consts::FRAC_1_SQRT_2,
        );
        assert!(sdf_continuous_rect(pill_diag, pill, 14.0).abs() < 1e-4);

        // Full circle (`half_x == half_y == r`) stays an exact circle.
        let circle = Vec2::new(12.0, 12.0);
        assert_eq!(continuous_corner_mix(circle, 12.0), 0.0);
        let c_diag = Vec2::new(
            12.0 * std::f32::consts::FRAC_1_SQRT_2,
            12.0 * std::f32::consts::FRAC_1_SQRT_2,
        );
        assert!(sdf_continuous_rect(c_diag, circle, 12.0).abs() < 1e-4);
    }

    #[test]
    fn continuous_corner_half_span_and_curve_points_lie_on_sdf_zero_level() {
        let cases = [
            (Vec2::new(120.0, 40.0), 16.0),  // card / Dock pill (mix = 1)
            (Vec2::new(80.0, 24.0), 20.0),   // transition zone (0 < mix < 1)
            (Vec2::new(50.0, 14.0), 14.0),   // full capsule (mix = 0)
            (Vec2::new(400.0, 300.0), 26.0), // Golden Gate window (mix = 1)
        ];
        for (half, r) in cases {
            let span = continuous_corner_span(half, r);
            let inner = Vec2::new(half.x - span, half.y - span);
            for i in 0..=16 {
                let t = i as f32 / 16.0;
                let c = continuous_corner_point(half, r, t);
                let pt = Vec2::new(inner.x + c.x, inner.y + c.y);
                let d = sdf_continuous_rect(pt, half, r);
                assert!(
                    d.abs() < 1e-2,
                    "curve point off zero level for half={half:?} r={r} t={t}: d={d}"
                );
            }
            for step in 0..=20 {
                let dy = half.y * (step as f32 / 20.0);
                let hx = continuous_corner_half_span(half.x, half.y, r, dy);
                if dy < half.y - 1e-3 {
                    let d = sdf_continuous_rect(Vec2::new(hx, dy), half, r);
                    assert!(
                        d.abs() < 1e-2,
                        "half_span off zero level for half={half:?} r={r} dy={dy}: hx={hx}, d={d}"
                    );
                }
            }
        }
    }

    #[test]
    fn color_xrgb_roundtrip() {
        let px = 0x00_3A_7F_E2;
        assert_eq!(ColorRgb::from_xrgb(px).to_xrgb(), px);
    }
}
