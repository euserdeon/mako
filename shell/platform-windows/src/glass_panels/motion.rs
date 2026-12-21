use super::*;

// 3. Control Center (`control_center/`), and the springs and shapes it shares with the
//    other panels that pour out of the top bar
// ===========================================================================

/// A spring toward `target`, stepped at a fixed rate so it moves the same at any frame rate.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Spring {
    pub(super) value: f32,
    pub(super) velocity: f32,
    pub(super) target: f32,
}

impl Spring {
    pub(super) const fn at(value: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
            target: value,
        }
    }

    pub(super) fn is_moving(&self) -> bool {
        (self.value - self.target).abs() > 1.0e-3 || self.velocity.abs() > 1.0e-2
    }

    /// Advances `dt` seconds with `stiffness` (per s²) and `damping` (1 is critical, with no
    /// overshoot; less bounces), then rests exactly on the target once it is close.
    pub(super) fn step(&mut self, dt: f32, stiffness: f32, damping: f32) {
        if self.is_moving() {
            spring_substep(
                &mut self.value,
                &mut self.velocity,
                self.target,
                stiffness,
                damping,
                dt.clamp(0.0, 0.05),
            );
        }
        if !self.is_moving() {
            self.value = self.target;
            self.velocity = 0.0;
        }
    }
}

/// How one piece of Control Center moves: hover and press, and for a toggle its state.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Motion {
    pub(super) hover: Spring,
    pub(super) press: Spring,
    pub(super) on: Spring,
    /// A jelly kick when a toggle flips, resting at 0.
    pub(super) pop: Spring,
}

impl Motion {
    pub(super) fn new(on: bool) -> Self {
        Self {
            on: Spring::at(if on { 1.0 } else { 0.0 }),
            ..Self::default()
        }
    }

    pub(super) fn set_on(&mut self, on: bool) {
        self.on.target = if on { 1.0 } else { 0.0 };
        self.pop.velocity += 7.0;
    }

    pub(super) fn step(&mut self, dt: f32) {
        self.hover.step(dt, 380.0, 1.0);
        self.press.step(dt, 900.0, 1.0);
        self.on.step(dt, 320.0, 0.86);
        self.pop.step(dt, 420.0, 0.36);
    }

    pub(super) fn is_moving(&self) -> bool {
        self.hover.is_moving()
            || self.press.is_moving()
            || self.on.is_moving()
            || self.pop.is_moving()
    }
}

/// Where one module's glass is drawn now, in card pixels, and how opaque its content is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct ModuleShape {
    pub(super) center: [f32; 2],
    pub(super) half_size: [f32; 2],
    pub(super) radius: f32,
    /// The content's opacity (`0..=1`): it fades in as the glass parts around it.
    pub(super) ink: f32,
    /// How far (pixels) below its place the content still sits as it fades in.
    pub(super) rise: f32,
}

impl ModuleShape {
    /// Its left, top, right and bottom edges.
    pub(super) fn bounds(&self) -> [f32; 4] {
        [
            self.center[0] - self.half_size[0],
            self.center[1] - self.half_size[1],
            self.center[0] + self.half_size[0],
            self.center[1] + self.half_size[1],
        ]
    }
}

/// An underdamped spring's step response `t` seconds after it sets off toward 1 (`zeta` its
/// damping ratio, `omega` its natural frequency in rad/s), eased onto 1 exactly by
/// `ControlCenterPanel::FLOW_SETTLE` so it lands without a snap.
pub(super) fn flow_curve(t: f32, (zeta, omega): (f32, f32)) -> f32 {
    let settle = ControlCenterPanel::FLOW_SETTLE;
    if t <= 0.0 {
        return 0.0;
    }
    if t >= settle {
        return 1.0;
    }
    let root = (1.0 - zeta * zeta).sqrt();
    let wd = omega * root;
    let residual = (-zeta * omega * t).exp() * ((wd * t).cos() + zeta / root * (wd * t).sin());
    1.0 - residual * (1.0 - smoothstep(settle - ControlCenterPanel::FLOW_LAND, settle, t))
}

/// An `0x00RRGGBB` colour as its channels.
pub(super) fn xrgb_to_rgb(xrgb: u32) -> (u8, u8, u8) {
    ((xrgb >> 16) as u8, (xrgb >> 8) as u8, xrgb as u8)
}

/// `a` blended toward `b` by `t` (`0..=1`).
pub(super) fn mix_rgb(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> (u8, u8, u8) {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    (mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2))
}

// ===========================================================================
// 4. Date & Time + Navigable Monthly Mini-Calendar & Notifications Panel
// ===========================================================================

/// A one-piece panel's glass pouring out of its top-bar item, or gathering back into it.
#[derive(Clone, Copy, Debug)]
pub(super) enum CardFlow {
    /// The card in its place.
    Rest,
    /// Pouring out, this many seconds since the panel opened.
    Opening(f32),
    /// Gathering back, `elapsed` seconds since the panel began to close, from the shape its
    /// glass had then, and how far into the opening it was (`None`: it had opened).
    Closing {
        elapsed: f32,
        from: ModuleShape,
        opened_for: Option<f32>,
    },
}

/// A one-piece panel's glass leaving the top bar as Control Center's does: one droplet under
/// its item that blooms into the card, tall before wide, on the same viscous springs, its
/// content fading in and rising into place row by row from the top; and gathering back into a
/// droplet the item takes in, its content gone first. Only the glass's shape moves: its
/// material stays the panel's own.
#[derive(Clone, Copy, Debug)]
pub(super) struct CardPour {
    /// The item's bottom center on screen; `None` pours out of the card's top center.
    pub(super) icon: Option<(i32, i32)>,
    /// The same in card pixels, once the panel is placed (`open`).
    pub(super) source: Option<(f32, f32)>,
    pub(super) flow: CardFlow,
}

impl CardPour {
    /// The content's top row fades in from `INK_START` seconds into the opening and its bottom
    /// row `INK_CASCADE` later, each over `INK_FADE` seconds as it rises `INK_RISE` DIPs into
    /// place.
    pub(super) const INK_START: f32 = 0.2;
    pub(super) const INK_CASCADE: f32 = 0.16;
    pub(super) const INK_FADE: f32 = 0.2;
    pub(super) const INK_RISE: f32 = 8.0;

    pub(super) const fn new(icon: Option<(i32, i32)>) -> Self {
        Self {
            icon,
            source: None,
            flow: CardFlow::Rest,
        }
    }

    /// How long the card takes to pour out: its width settles last.
    pub(super) const fn length() -> f32 {
        ControlCenterPanel::FLOW_WIDTH_LAG + ControlCenterPanel::FLOW_SETTLE
    }

    /// Places the item over the card (its top-left `card` on screen) and pours out, or rests
    /// at once when the panel opens without animating (scrubbing from another one).
    pub(super) fn open(&mut self, animated: bool, card: (i32, i32)) {
        self.source = self
            .icon
            .map(|(x, y)| ((x - card.0) as f32, (y - card.1) as f32));
        self.flow = if animated {
            CardFlow::Opening(0.0)
        } else {
            CardFlow::Rest
        };
    }

    /// Starts gathering back from wherever the glass is (`rest` the card in its place); how
    /// long it takes.
    pub(super) fn close(&mut self, rest: ModuleShape, scale: f32) -> f32 {
        let opened_for = match self.flow {
            CardFlow::Rest => None,
            CardFlow::Opening(elapsed) => Some(elapsed),
            CardFlow::Closing { opened_for, .. } => opened_for,
        };
        let from = self.shape(rest, scale);
        self.flow = CardFlow::Closing {
            elapsed: 0.0,
            from,
            opened_for,
        };
        ControlCenterPanel::GATHER
    }

    pub(super) fn step(&mut self, dt: f32) {
        match &mut self.flow {
            CardFlow::Rest => {}
            CardFlow::Opening(elapsed) => {
                *elapsed += dt;
                if *elapsed >= Self::length() {
                    self.flow = CardFlow::Rest;
                }
            }
            CardFlow::Closing { elapsed, .. } => {
                *elapsed = (*elapsed + dt).min(ControlCenterPanel::GATHER);
            }
        }
    }

    pub(super) fn is_moving(&self) -> bool {
        match self.flow {
            CardFlow::Rest => false,
            CardFlow::Opening(_) => true,
            CardFlow::Closing { elapsed, .. } => elapsed < ControlCenterPanel::GATHER,
        }
    }

    /// Seconds into the opening, while the glass pours out.
    pub(super) fn opening(&self) -> Option<f32> {
        match self.flow {
            CardFlow::Opening(elapsed) => Some(elapsed),
            _ => None,
        }
    }

    /// The droplet's center as it leaves the bar, in card pixels: just under the item, kept
    /// over the card (`rest`).
    pub(super) fn drop_center(&self, rest: &ModuleShape, scale: f32) -> [f32; 2] {
        let r = ControlCenterPanel::DROP * 0.5 * scale;
        let [x0, y0, x1, _] = rest.bounds();
        // The bar's lower edge sits the panel's gap (4 DIPs) above the card.
        let (x, y) = self.source.unwrap_or((rest.center[0], y0 - 4.0 * scale));
        [x.clamp(x0 + r, x1 - r), y + r]
    }

    /// The glass now; `rest`, the card in its place, once it has poured out.
    pub(super) fn shape(&self, rest: ModuleShape, scale: f32) -> ModuleShape {
        match self.flow {
            CardFlow::Rest => rest,
            CardFlow::Opening(elapsed) => self.bloomed(rest, scale, elapsed),
            CardFlow::Closing { elapsed, from, .. } => {
                let e = smoothstep(0.0, 1.0, elapsed / ControlCenterPanel::GATHER);
                let to = self.drop_center(&rest, scale);
                let end = ControlCenterPanel::DROP_END * 0.5 * scale;
                let mix = |a: f32, b: f32| a + (b - a) * e;
                let half_size = [mix(from.half_size[0], end), mix(from.half_size[1], end)];
                ModuleShape {
                    center: [mix(from.center[0], to[0]), mix(from.center[1], to[1])],
                    half_size,
                    radius: mix(from.radius, end).min(half_size[0]).min(half_size[1]),
                    ..rest
                }
            }
        }
    }

    /// The card `elapsed` seconds into the opening: grown about the droplet, tall before wide
    /// (and, liquid keeping its volume, thinning as it widens past its place), as round as a
    /// droplet until it nears its size.
    pub(super) fn bloomed(&self, rest: ModuleShape, scale: f32, elapsed: f32) -> ModuleShape {
        let wide = flow_curve(
            elapsed - ControlCenterPanel::FLOW_WIDTH_LAG,
            ControlCenterPanel::FLOW_WIDTH,
        );
        let tall =
            flow_curve(elapsed, ControlCenterPanel::FLOW_HEIGHT) - 0.28 * (wide - 1.0).max(0.0);
        let drop = ControlCenterPanel::DROP * 0.5 * scale;
        let from = self.drop_center(&rest, scale);
        let half_size = [
            (rest.half_size[0] * wide).max(drop),
            (rest.half_size[1] * tall).max(drop),
        ];
        let round = half_size[0].min(half_size[1]);
        let grown = (half_size[0] / rest.half_size[0])
            .min(half_size[1] / rest.half_size[1])
            .min(1.0);
        ModuleShape {
            center: [
                from[0] + (rest.center[0] - from[0]) * wide,
                from[1] + (rest.center[1] - from[1]) * tall,
            ],
            half_size,
            radius: (round + (rest.radius - round) * smoothstep(0.55, 1.0, grown)).min(round),
            ..rest
        }
    }

    /// When the content's row `order` (0 its top row, 1 its bottom one) starts to fade in,
    /// in seconds into the opening.
    pub(super) fn content_start(order: f32) -> f32 {
        Self::INK_START + Self::INK_CASCADE * order
    }

    /// How opaque the content's row `order` is now (`0..=1`), and how far (pixels) below its
    /// place it still sits.
    pub(super) fn content(&self, order: f32, scale: f32) -> (f32, f32) {
        let at = |elapsed: f32| {
            let reveal = ((elapsed - Self::content_start(order)) / Self::INK_FADE).clamp(0.0, 1.0);
            // Fading in softly, it rises into place, most of the way while still faint.
            (
                smoothstep(0.0, 1.0, reveal),
                Self::INK_RISE * scale * (1.0 - reveal) * (1.0 - reveal),
            )
        };
        match self.flow {
            CardFlow::Rest => (1.0, 0.0),
            CardFlow::Opening(elapsed) => at(elapsed),
            CardFlow::Closing {
                elapsed,
                opened_for,
                ..
            } => {
                let (ink, rise) = opened_for.map_or((1.0, 0.0), at);
                let gone = smoothstep(0.0, 0.5, elapsed / ControlCenterPanel::GATHER);
                (ink * (1.0 - gone), rise)
            }
        }
    }
}


