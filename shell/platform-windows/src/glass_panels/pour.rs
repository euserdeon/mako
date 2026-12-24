//! How a card with an arrow comes and goes: it pours out of the arrow's tip, its width a hair
//! after its height, and shrinks back into it.

use super::place::{Arrow, Side};
use super::*;

/// How much later than its height the card's width grows, in seconds, and how small it begins.
const LATER: f32 = 0.028;
const FIRST: f32 = 0.08;
/// How long the card takes to go, and how small it is by then.
pub(super) const CLOSING: f32 = 0.25;
pub(super) const SMALLEST: f32 = 0.05;
/// How far the window goes past the card: for its shadow, a name, and the arrow.
pub(super) const PAD: f32 = 32.0;
pub(super) const ARROW_PAD: f32 = 40.0;

/// A card that is opening: its height and its width, and how long it has been.
pub(super) struct Opening([Spring; 2], f32);

impl Opening {
    pub(super) fn now() -> Self {
        let grows = Spring {
            target: 1.0,
            ..Spring::at(0.0)
        };
        Self([grows; 2], 0.0)
    }

    /// Goes on by `dt` seconds; `false` once it is all there.
    pub(super) fn step(&mut self, dt: f32) -> bool {
        let Self(springs, age) = self;
        *age += dt;
        springs[0].step(dt, 340.0, 0.74);
        if *age > LATER {
            springs[1].step(dt, 340.0, 0.74);
        }
        springs.iter().any(Spring::is_moving)
    }

    /// How large the card's height and width are, and how much of it there is.
    pub(super) fn grown(&self) -> ([f32; 2], f32) {
        let grown = self.0.map(|spring| FIRST + (1.0 - FIRST) * spring.value.max(0.0));
        (grown, (self.0[0].value * 2.4).clamp(0.0, 1.0))
    }
}

/// How far gone a card is, 0 to 1, `age` seconds after it was closed.
pub(super) fn gone(age: f32) -> f32 {
    mako_ui::motion::bezier(0.25, 0.1, 0.25, 1.0, age / CLOSING)
}

/// The card on its way: `to` is the arrow's tip, `opened` what [`Opening::grown`] says, and
/// `going` how far gone it is and how large it was when it was closed.
pub(super) fn shrink(
    to: [f32; 2],
    arrow: Option<Arrow>,
    opened: Option<([f32; 2], f32)>,
    going: Option<(f32, f32)>,
) -> Option<Shrink> {
    let whole = Shrink {
        to,
        zoom: 1.0,
        alpha: 1.0,
        stretch: [1.0; 2],
        drop: 0.0,
    };
    if let Some((gone, was)) = going {
        return Some(Shrink {
            zoom: was * (1.0 - (1.0 - SMALLEST) * gone),
            alpha: 1.0 - gone,
            ..whole
        });
    }
    let ([long, wide], alpha) = opened?;
    let zoom = long.min(wide);
    let aside = arrow.is_some_and(|arrow| matches!(arrow.side, Side::Left | Side::Right));
    let (across, down) = if aside { (long, wide) } else { (wide, long) };
    Some(Shrink {
        zoom,
        alpha,
        stretch: [across / zoom, down / zoom],
        drop: (1.0 - wide).clamp(0.0, 1.0).powi(2),
        ..whole
    })
}

/// How far the window of a card with this arrow reaches past it (`GlassPanelController::window_pads`).
pub(super) fn pads(arrow: Option<Arrow>, scale: f32) -> [i32; 4] {
    let side = arrow.map(|arrow| arrow.side);
    [Side::Left, Side::Top, Side::Right, Side::Bottom].map(|of| {
        let pad = if side == Some(of) { ARROW_PAD } else { PAD };
        (pad * scale).round() as i32
    })
}
