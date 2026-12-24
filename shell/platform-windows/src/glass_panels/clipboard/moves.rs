//! How the panel moves: the shade under the chosen copy, the buttons over the one pointed at,
//! and the rows on their way when the list changes. All of it comes to rest.

use shell_core::Clip;

use super::super::emoji::moves::Glide;
use super::super::pour::Opening;
use super::list::{Key, Row};
use super::*;

/// Sends a spring there; at once, when nothing is to move.
fn go(spring: &mut Spring, to: f32, calm: bool) {
    spring.target = to;
    if calm {
        *spring = Spring::at(to);
    }
}

/// A row pointed at, or no longer: how much there is of its shade and its buttons.
struct Lift {
    id: u64,
    there: Spring,
}

/// A row that left the list, fading where it was.
pub(super) struct Ghost {
    pub clip: Clip,
    pub y: f32,
    pub h: f32,
}

/// The list turning into another one: where the rows were, and how much of the way is left.
struct Shift {
    from: Vec<(Key, f32)>,
    ghosts: Vec<Ghost>,
    left: Spring,
}

/// Where things are to go.
pub(super) struct Aims {
    /// The chosen row, before any scrolling.
    pub pill: Option<UiRect>,
    pub ring: bool,
    pub cross: bool,
    /// The pointer is on the button beside the field.
    pub more: bool,
    pub bar: bool,
    pub over: Option<u64>,
}

/// What a step changed.
#[derive(Default)]
pub(super) struct Step {
    pub rows: bool,
    pub pill: bool,
    pub top: bool,
    pub bar: bool,
    pub lifted: Vec<u64>,
}

pub(super) struct Moves {
    /// Nothing moves: Windows was asked for less of it.
    pub calm: bool,
    opening: Option<Opening>,
    pub pill: Glide,
    pub ring: Spring,
    pub cross: Spring,
    pub more: Spring,
    pub bar: Spring,
    lifts: Vec<Lift>,
    shift: Option<Shift>,
}

impl Moves {
    pub(super) fn new(calm: bool) -> Self {
        Self {
            calm,
            opening: None,
            pill: Glide::NONE,
            ring: Spring::at(0.0),
            cross: Spring::at(0.0),
            more: Spring::at(0.0),
            bar: Spring::at(0.0),
            lifts: Vec::new(),
            shift: None,
        }
    }

    pub(super) fn open(&mut self) {
        if !self.calm {
            self.opening = Some(Opening::now());
        }
    }

    pub(super) fn opened(&self) -> Option<([f32; 2], f32)> {
        self.opening.as_ref().map(Opening::grown)
    }

    pub(super) fn aim(&mut self, to: &Aims) {
        let calm = self.calm;
        self.pill.aim(to.pill, calm);
        let there = |is: bool| if is { 1.0 } else { 0.0 };
        go(&mut self.ring, there(to.ring), calm);
        go(&mut self.cross, there(to.cross), calm);
        go(&mut self.more, there(to.more), calm);
        go(&mut self.bar, there(to.bar), calm);
        if let Some(id) = to.over
            && !self.lifts.iter().any(|lift| lift.id == id)
        {
            self.lifts.push(Lift { id, there: Spring::at(0.0) });
        }
        for lift in &mut self.lifts {
            go(&mut lift.there, there(to.over == Some(lift.id)), calm);
        }
        self.lifts.retain(|lift| lift.there.target > 0.0 || lift.there.is_moving());
    }

    /// How much of the pointer's shade and buttons a row has, 0 to 1.
    pub(super) fn lift(&self, id: u64) -> f32 {
        let lift = self.lifts.iter().find(|lift| lift.id == id);
        lift.map_or(0.0, |lift| lift.there.value.clamp(0.0, 1.0))
    }

    /// The rows were at `from` and are to go to their new places.
    pub(super) fn shift(&mut self, from: Vec<(Key, f32)>, ghosts: Vec<Ghost>) {
        let left = Spring { target: 0.0, ..Spring::at(1.0) };
        self.shift = (!self.calm).then_some(Shift { from, ghosts, left });
    }

    pub(super) fn forget_shift(&mut self) {
        self.shift = None;
    }

    /// Where a row is now, and how much there is of it.
    pub(super) fn place(&self, row: &Row) -> (f32, f32) {
        let Some(shift) = &self.shift else {
            return (row.y, 1.0);
        };
        let left = shift.left.value;
        match shift.from.iter().find(|(key, _)| *key == row.key) {
            Some((_, from)) => (row.y + (from - row.y) * left, 1.0),
            None => (row.y, (1.0 - left).clamp(0.0, 1.0)),
        }
    }

    /// The rows that left, and how much there still is of them.
    pub(super) fn ghosts(&self) -> (&[Ghost], f32) {
        self.shift.as_ref().map_or((&[], 0.0), |shift| {
            (&shift.ghosts, (shift.left.value * 1.6 - 0.6).clamp(0.0, 1.0))
        })
    }

    pub(super) fn is_moving(&self) -> bool {
        self.opening.is_some()
            || self.shift.is_some()
            || self.pill.is_moving()
            || self.lifts.iter().any(|lift| lift.there.is_moving())
            || [&self.ring, &self.cross, &self.more, &self.bar].into_iter().any(Spring::is_moving)
    }

    pub(super) fn step(&mut self, dt: f32) -> Step {
        // The glass takes what is on it along.
        self.opening.take_if(|opening| !opening.step(dt));
        let mut step = Step {
            rows: self.shift.is_some(),
            pill: self.pill.is_moving(),
            top: [&self.ring, &self.cross, &self.more].into_iter().any(Spring::is_moving),
            bar: self.bar.is_moving(),
            lifted: Vec::new(),
        };
        self.shift.take_if(|shift| {
            // As the shade goes, so it stays under its row.
            shift.left.step(dt, 620.0, 0.8);
            !shift.left.is_moving()
        });
        if step.pill {
            self.pill.step(dt);
        }
        self.ring.step(dt, 520.0, 0.8);
        self.cross.step(dt, 700.0, 0.75);
        self.more.step(dt, 700.0, 1.0);
        // It comes at once and goes slowly.
        self.bar.step(dt, if self.bar.target > 0.0 { 700.0 } else { 60.0 }, 1.0);
        for lift in self.lifts.iter_mut().filter(|lift| lift.there.is_moving()) {
            lift.there.step(dt, 700.0, 1.0);
            step.lifted.push(lift.id);
        }
        self.lifts.retain(|lift| lift.there.target > 0.0 || lift.there.is_moving());
        step
    }
}
