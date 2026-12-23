//! What moves in the picker, and how: the card pours out of its arrow, the emojis come out as a
//! ripple from there, and what is chosen or pointed at gives way. All of it comes to rest, and
//! nothing is drawn after.

use super::*;

/// How much later than its height the card's width grows, in seconds, and how small it begins.
const LATER: f32 = 0.028;
const FIRST: f32 = 0.08;
/// How long an emoji that a search still finds takes to its new place.
const GLIDES: f32 = 0.24;
/// No cell is further than this from anywhere on the card, in points.
const FAR: f32 = 560.0;
/// How long a picture that was waited for takes to come out.
const POPS: f32 = 0.24;
/// How much larger what is pointed at is, and how much smaller while pressed.
const LIFTED: f32 = 0.17;
const HELD: f32 = 0.15;

/// 0 to 1, a little past it on the way.
fn springy(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0) - 1.0;
    1.0 + 2.5 * t * t * t + 1.5 * t * t
}

/// A spring of pixels: the rest is less than what one sees.
pub(super) fn step_px(spring: &mut Spring, dt: f32, stiffness: f32, damping: f32) {
    spring.step(dt, stiffness, damping);
    if (spring.value - spring.target).abs() < 0.3 && spring.velocity.abs() < 18.0 {
        *spring = Spring::at(spring.target);
    }
}

fn rest(spring: &mut Spring) {
    *spring = Spring::at(spring.target);
}

/// The shade under what is chosen, which glides from one to the next.
#[derive(Clone, Copy)]
pub(super) struct Glide {
    /// Its middle, and how large it is.
    at: [Spring; 4],
    there: Spring,
}

impl Glide {
    const NONE: Self = Self {
        at: [Spring::at(0.0); 4],
        there: Spring::at(0.0),
    };

    fn aim(&mut self, to: Option<UiRect>, calm: bool) {
        self.there.target = if to.is_some() { 1.0 } else { 0.0 };
        if let Some(r) = to {
            let to = [r.cx(), r.cy(), r.w, r.h];
            // With none shown it comes out where it is to be.
            if calm || self.there.value < 0.02 {
                self.at = to.map(Spring::at);
            }
            for (spring, to) in self.at.iter_mut().zip(to) {
                spring.target = to;
            }
        }
        if calm {
            rest(&mut self.there);
        }
    }

    /// Where it is, and how much of it there is.
    pub(super) fn now(&self) -> Option<(UiRect, f32)> {
        let there = self.there.value.clamp(0.0, 1.0);
        let [cx, cy, w, h] = self.at.map(|spring| spring.value);
        let (w, h) = (w * (0.6 + 0.4 * there), h * (0.6 + 0.4 * there));
        (there > 0.01).then(|| (UiRect::new(cx - w * 0.5, cy - h * 0.5, w, h), there))
    }

    fn is_moving(&self) -> bool {
        self.there.is_moving() || self.at.iter().any(Spring::is_moving)
    }

    fn step(&mut self, dt: f32) {
        self.there.step(dt, 700.0, 1.0);
        for spring in &mut self.at {
            step_px(spring, dt, 620.0, 0.8);
        }
    }
}

/// What the pointer is on, or was.
struct Lift {
    of: Spot,
    over: Spring,
    held: Spring,
}

/// Why the emojis come out.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Why {
    Opened,
    /// The page is another one.
    Turned,
    /// A search found them. Nothing else on the card changes for it.
    Found,
}

impl Why {
    /// How long one of them takes, how much later it starts for each point it is away from where
    /// the ripple does, and how large it is and how much of it there is at first.
    const fn times(self) -> (f32, f32, (f32, f32)) {
        match self {
            Self::Opened => (0.26, 0.000_42, (0.35, 0.0)),
            Self::Turned => (0.2, 0.000_28, (0.5, 0.0)),
            Self::Found => (0.16, 0.000_2, (0.7, 0.0)),
        }
    }
}

/// The emojis coming out, as rings from a point of the card, in points.
#[derive(Clone, Copy)]
struct Ripple {
    age: f32,
    from: (f32, f32),
    why: Why,
}

/// How much of one of them has come out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Come {
    pub(super) zoom: f32,
    pub(super) ink: f32,
}

pub(super) struct Moves {
    /// Everything is where it goes at once.
    pub(super) calm: bool,
    /// The card's height and its width as it opens, and how long it has been.
    opening: Option<([Spring; 2], f32)>,
    ripple: Option<Ripple>,
    /// Under the chosen cell, before any scrolling, and under the button of the group at the top.
    pub(super) pill: Glide,
    pub(super) tab: Glide,
    /// The ring of the field, the cross that clears it, the thumb pointed at, and a name: 0 or 1.
    pub(super) ring: Spring,
    pub(super) cross: Spring,
    pub(super) thumb: Spring,
    pub(super) name: Spring,
    /// The tones' capsule, and which it is or was.
    pub(super) tones: Spring,
    pub(super) tones_of: Option<Tones>,
    /// How far past its end the wheel has pulled the page, in pixels.
    pub(super) past: Spring,
    lifts: Vec<Lift>,
    /// The cells whose picture has just come, and for how long.
    pops: Vec<(usize, f32)>,
    /// The cells that were on the card before the search went on, and how far from here, in pixels.
    stayed: Vec<(usize, (f32, f32))>,
}

/// What everything goes to.
pub(super) struct Aims {
    pub(super) pill: Option<UiRect>,
    pub(super) tab: Option<UiRect>,
    pub(super) ring: bool,
    pub(super) cross: bool,
    pub(super) name: bool,
    pub(super) tones: Option<Tones>,
    pub(super) pointed: Option<Spot>,
    pub(super) pressed: Option<Spot>,
}

impl Moves {
    pub(super) fn new(calm: bool) -> Self {
        Self {
            calm,
            opening: None,
            ripple: None,
            pill: Glide::NONE,
            tab: Glide::NONE,
            ring: Spring::at(0.0),
            cross: Spring::at(0.0),
            thumb: Spring::at(0.0),
            name: Spring::at(0.0),
            tones: Spring::at(0.0),
            tones_of: None,
            past: Spring::at(0.0),
            lifts: Vec::new(),
            pops: Vec::new(),
            stayed: Vec::new(),
        }
    }

    /// The card pours out, and the emojis from `tip`.
    pub(super) fn open(&mut self, tip: (f32, f32)) {
        if !self.calm {
            let grows = Spring {
                target: 1.0,
                ..Spring::at(0.0)
            };
            self.opening = Some(([grows; 2], 0.0));
            self.ripple_from(tip, Why::Opened);
        }
    }

    pub(super) fn ripple_from(&mut self, from: (f32, f32), why: Why) {
        self.ripple = (!self.calm).then_some(Ripple {
            age: 0.0,
            from,
            why,
        });
    }

    /// These were on the card already, that far from where they are now: they glide here.
    pub(super) fn stay(&mut self, stayed: Vec<(usize, (f32, f32))>) {
        if !self.calm {
            self.stayed = stayed;
        }
    }

    /// How far `cell` still is from its place, when it was on the card before.
    pub(super) fn still(&self, cell: usize) -> Option<(f32, f32)> {
        let age = self.ripple?.age;
        let (_, (dx, dy)) = self.stayed.iter().find(|(of, _)| *of == cell)?;
        let left = 1.0 - springy(age / GLIDES);
        Some((dx * left, dy * left))
    }

    /// Other cells are listed: what moved among the last ones does no more.
    pub(super) fn forget_cells(&mut self) {
        self.pill = Glide::NONE;
        self.pops.clear();
        self.stayed.clear();
        self.lifts.retain(|lift| matches!(lift.of, Spot::Button(_)));
        self.tones = Spring::at(0.0);
        self.tones_of = None;
        self.past = Spring::at(0.0);
    }

    pub(super) fn pop(&mut self, cell: usize) {
        if !self.calm {
            self.pops.push((cell, 0.0));
        }
    }

    /// The wheel pulls `by` pixels past the end of the page.
    pub(super) fn pull(&mut self, by: f32, scale: f32) {
        if !self.calm {
            let most = 1700.0 * scale;
            self.past.velocity = (self.past.velocity - by * 6.5).clamp(-most, most);
        }
    }

    pub(super) fn aim(&mut self, to: &Aims) {
        let calm = self.calm;
        self.pill.aim(to.pill, calm);
        self.tab.aim(to.tab, calm);
        if to.name && self.name.target == 0.0 {
            self.name = Spring::at(0.0);
        }
        if to.tones.is_some() {
            self.tones_of = to.tones;
        }
        let on = |on: bool| if on { 1.0 } else { 0.0 };
        let thumb = [to.pointed, to.pressed].contains(&Some(Spot::Thumb));
        for (spring, target) in [
            (&mut self.ring, on(to.ring)),
            (&mut self.cross, on(to.cross)),
            (&mut self.thumb, on(thumb)),
            (&mut self.name, on(to.name)),
            (&mut self.tones, on(to.tones.is_some())),
        ] {
            spring.target = target;
            if calm {
                rest(spring);
            }
        }
        // A name goes at once with what it is the name of.
        if !to.name {
            self.name = Spring::at(0.0);
        }
        if to.tones.is_none() && !self.tones.is_moving() {
            self.tones_of = None;
        }
        if calm {
            return;
        }
        for spot in [to.pointed, to.pressed].into_iter().flatten() {
            let lifts = matches!(spot, Spot::Cell(_) | Spot::Button(_) | Spot::Tone(_));
            if lifts && !self.lifts.iter().any(|lift| lift.of == spot) {
                self.lifts.push(Lift {
                    of: spot,
                    over: Spring::at(0.0),
                    held: Spring::at(0.0),
                });
            }
        }
        for lift in &mut self.lifts {
            lift.over.target = on(to.pointed == Some(lift.of));
            lift.held.target = on(to.pressed == Some(lift.of));
        }
    }

    /// How large the card's height and width are as it opens, and how much of it there is.
    pub(super) fn opened(&self) -> Option<([f32; 2], f32)> {
        let (springs, _) = self.opening?;
        let grown = springs.map(|spring| FIRST + (1.0 - FIRST) * spring.value.max(0.0));
        Some((grown, (springs[0].value * 2.4).clamp(0.0, 1.0)))
    }

    /// How much of what is at `x`, `y` points of the card has come out.
    pub(super) fn come(&self, (x, y): (f32, f32)) -> Come {
        let Some(ripple) = self.ripple else {
            return Come {
                zoom: 1.0,
                ink: 1.0,
            };
        };
        let away = (x - ripple.from.0).hypot(y - ripple.from.1);
        let (long, later, least) = ripple.why.times();
        let t = ((ripple.age - away * later) / long).clamp(0.0, 1.0);
        Come {
            zoom: least.0 + (1.0 - least.0) * springy(t),
            ink: least.1 + (1.0 - least.1) * (t * 2.2).min(1.0),
        }
    }

    /// The same of what is around the emojis, which a search leaves alone.
    pub(super) fn come_around(&self, at: (f32, f32)) -> Come {
        if self.ripple.is_some_and(|ripple| ripple.why == Why::Found) {
            return Come {
                zoom: 1.0,
                ink: 1.0,
            };
        }
        self.come(at)
    }

    /// How large `spot` is for the pointer on it.
    pub(super) fn lift(&self, spot: Spot) -> f32 {
        self.lifts
            .iter()
            .find(|lift| lift.of == spot)
            .map_or(1.0, |lift| {
                1.0 + LIFTED * lift.over.value - HELD * lift.held.value
            })
    }

    /// How much of the picture of `cell` has come out, when it was waited for.
    pub(super) fn popped(&self, cell: usize) -> Come {
        let age = self.pops.iter().find(|(of, _)| *of == cell);
        let t = age.map_or(1.0, |(_, age)| age / POPS);
        Come {
            zoom: 0.4 + 0.6 * springy(t),
            ink: (t * 2.5).min(1.0),
        }
    }

    pub(super) fn is_moving(&self) -> bool {
        let ones = [
            &self.ring,
            &self.cross,
            &self.thumb,
            &self.name,
            &self.tones,
            &self.past,
        ];
        self.opening.is_some()
            || self.ripple.is_some()
            || !self.pops.is_empty()
            || self.pill.is_moving()
            || self.tab.is_moving()
            || ones.into_iter().any(Spring::is_moving)
            || self
                .lifts
                .iter()
                .any(|lift| lift.over.is_moving() || lift.held.is_moving())
    }

    /// Goes on by `dt` seconds. What is drawn anew for it: with `Some`, only the cells it has.
    pub(super) fn step(&mut self, dt: f32) -> Step {
        if let Some((springs, age)) = &mut self.opening {
            *age += dt;
            springs[0].step(dt, 340.0, 0.74);
            if *age > LATER {
                springs[1].step(dt, 340.0, 0.74);
            }
            // The glass takes what is on it along.
            if springs.iter().all(|spring| !spring.is_moving()) {
                self.opening = None;
            }
        }
        let mut step = Step::default();
        if let Some(ripple) = &mut self.ripple {
            ripple.age += dt;
            let (long, later, _) = ripple.why.times();
            let end = long + FAR * later;
            step.all = true;
            if ripple.age >= end {
                self.ripple = None;
            }
        }
        for (spring, stiffness, damping) in [
            (&mut self.ring, 420.0, 0.8),
            (&mut self.cross, 640.0, 0.66),
            (&mut self.thumb, 520.0, 1.0),
            (&mut self.name, 620.0, 1.0),
            (&mut self.tones, 560.0, 0.74),
        ] {
            step.all |= spring.is_moving();
            spring.step(dt, stiffness, damping);
        }
        step.all |= self.past.is_moving() || self.tab.is_moving();
        step_px(&mut self.past, dt, 300.0, 1.0);
        self.tab.step(dt);
        step.pill = self.pill.is_moving();
        self.pill.step(dt);
        for (cell, age) in &mut self.pops {
            *age += dt;
            step.cells.push(*cell);
        }
        self.pops.retain(|(_, age)| *age < POPS);
        for lift in &mut self.lifts {
            if lift.over.is_moving() || lift.held.is_moving() {
                match lift.of {
                    Spot::Cell(cell) => step.cells.push(cell),
                    _ => step.all = true,
                }
            }
            lift.over.step(dt, 560.0, 0.55);
            lift.held.step(dt, 900.0, 0.8);
        }
        self.lifts.retain(|lift| {
            [&lift.over, &lift.held]
                .into_iter()
                .any(|spring| spring.is_moving() || spring.target > 0.0)
        });
        step
    }
}

/// What a step of `Moves` has changed.
#[derive(Default)]
pub(super) struct Step {
    pub(super) all: bool,
    /// The shade under the chosen cell.
    pub(super) pill: bool,
    pub(super) cells: Vec<usize>,
}
