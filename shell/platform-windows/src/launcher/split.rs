//! The power button as it splits into its options: pressed, it swells and drops of its own glass pull
//! out of it one after the other, each taking on its colour as it lets go, while its sign turns into a
//! cross; closed, they run back into it and are one again. Every drop has its own spring, so it can be
//! turned back half way and goes on from where it is.

use tidal_glass::math::{Spring1D, SpringParams};

use super::{Control, POWER_CHOICES, PowerAction, UiRect};
use super::paint::Rgb;
use crate::glass_menu::gpu::{GlassSplit, SplitPiece};

/// How many drops there are.
pub(super) const DROPS: usize = POWER_CHOICES.len();

/// The first drop out, next to the button; those beyond it are a little slower.
const OUT: SpringParams = SpringParams { stiffness: 128.0, damping: 15.6 };
const BEYOND: SpringParams = SpringParams { stiffness: -13.0, damping: -0.7 };
/// Back in: quicker, and never past the button.
const IN: SpringParams = SpringParams { stiffness: 250.0, damping: 31.0 };
const POINTED: SpringParams = SpringParams { stiffness: 480.0, damping: 32.0 };

/// The names under the drops, in DIPs.
const NAME_GAP: f32 = 3.0;
pub(super) const NAME_H: f32 = 14.0;

/// How large the drops are, in DIPs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Drops {
    /// From one drop's middle to the next.
    apart: f32,
    pub drop_r: f32,
    /// The button's own, having given some of its glass away.
    cross_r: f32,
    /// How readily drops run into each other (`GlassSplit::blend`).
    blend: f32,
    /// Their icons' side.
    pub icon: f32,
    /// Each has its name under it.
    pub named: bool,
    /// How much whiter the button is than what it lies on, which is raised glass itself.
    over: f32,
}

impl Drops {
    /// In the bar along the bottom, where everything has its name.
    pub(super) const NAMED: Self =
        Self { apart: 64.0, drop_r: 23.0, cross_r: 24.0, blend: 8.5, icon: 22.0, named: true, over: 0.0 };
    /// In a row of controls as tall as a toolbar's.
    pub(super) const IN_BAR: Self =
        Self { apart: 45.0, drop_r: 18.0, cross_r: 17.5, blend: 6.4, icon: 17.0, named: false, over: 0.0 };
    /// At the foot of the sidebar, over its glass.
    pub(super) const IN_SIDEBAR: Self =
        Self { apart: 38.0, drop_r: 15.0, cross_r: 15.0, blend: 5.4, icon: 15.0, named: false, over: 0.20 };

    /// How far to the left of the right end of the button, `h` tall, the drops reach.
    pub(super) fn reach(self, h: f32) -> f32 {
        let last = if self.named { self.apart * 0.5 } else { self.drop_r };
        DROPS as f32 * self.apart + h * 0.5 + last
    }
}

fn ease(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// What each drop is coloured with: at rest, sunrise, and stop.
fn colour(action: PowerAction) -> Rgb {
    match action {
        PowerAction::Restart => (250, 146, 26),
        PowerAction::ShutDown => (255, 72, 66),
        _ => (98, 96, 236),
    }
}

/// One drop now, in the panel's pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Drop {
    pub action: PowerAction,
    pub x: f32,
    pub y: f32,
    pub r: f32,
    /// How much of its colour it has.
    pub dyed: f32,
    /// How much of its icon and of its name is there.
    pub icon: f32,
    pub name: f32,
}

#[derive(Debug, Clone)]
pub(super) struct Split {
    open: bool,
    /// How far out each drop is, from the left: `0` in the button, `1` in its place.
    out: [Spring1D; DROPS],
    /// How much each, and the button after them, rises to the pointer.
    risen: [Spring1D; DROPS + 1],
    /// It changes at once instead of moving.
    still: bool,
    pub size: Drops,
}

impl Split {
    pub(super) fn new(size: Drops, still: bool) -> Self {
        Self {
            open: false,
            out: [Spring1D::new(0.0); DROPS],
            risen: [Spring1D::new(0.0); DROPS + 1],
            still,
            size,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    /// Splits the button, or has it whole again; whether that is a change.
    pub(super) fn set_open(&mut self, open: bool) -> bool {
        if self.open == open {
            return false;
        }
        self.open = open;
        for out in &mut self.out {
            out.set_target(f32::from(u8::from(open)));
            if self.still {
                *out = Spring1D::new(out.target);
            }
        }
        true
    }

    /// Follows the pointer (or the keyboard) onto one of them, `pressed` or not.
    pub(super) fn point_at(&mut self, control: Option<Control>, pressed: bool) {
        for (at, risen) in self.risen.iter_mut().enumerate() {
            let own = POWER_CHOICES.get(at).copied().unwrap_or(Control::Power);
            let to = match control == Some(own) {
                true if pressed => 1.5,
                true => 1.0,
                false => 0.0,
            };
            risen.set_target(to);
            if self.still {
                *risen = Spring1D::new(to);
            }
        }
    }

    pub(super) fn is_moving(&self) -> bool {
        self.out.iter().chain(&self.risen).any(|spring| !spring.is_settled())
    }

    /// Whether what is drawn over the glass moves with it: its icons, its names and its sign.
    pub(super) fn is_parting(&self) -> bool {
        self.out.iter().any(|spring| !spring.is_settled())
    }

    pub(super) fn step(&mut self, dt: f32) {
        for (at, out) in self.out.iter_mut().enumerate() {
            let beyond = (DROPS - 1 - at) as f32;
            let spring = if self.open {
                SpringParams {
                    stiffness: OUT.stiffness + BEYOND.stiffness * beyond,
                    damping: OUT.damping + BEYOND.damping * beyond,
                }
            } else {
                IN
            };
            out.step(dt, spring);
        }
        for risen in &mut self.risen {
            risen.step(dt, POINTED);
        }
    }

    /// How far open it is as a whole.
    pub(super) fn opened(&self) -> f32 {
        let sum: f32 = self.out.iter().map(|out| out.value).sum();
        (sum / DROPS as f32).clamp(0.0, 1.0)
    }

    /// How much is left of what stands where the drops go.
    pub(super) fn room_left(&self) -> f32 {
        let most = self.out.iter().fold(0.0f32, |most, out| most.max(out.value));
        1.0 - ease(0.02, 0.34, most)
    }

    /// Whether the drop at `at` is far enough out to be pressed.
    pub(super) fn is_out(&self, at: usize) -> bool {
        self.open && self.out[at].value > 0.6
    }

    /// The button's middle and its radius now, `whole` being the closed one's box.
    pub(super) fn button(&self, whole: UiRect, s: f32) -> (f32, f32, f32) {
        let open = self.opened();
        let r = mix(whole.h * 0.5, self.size.cross_r * s, open);
        // It swells with what is leaving it, or coming back.
        let swollen = 1.0 + 0.10 * 4.0 * open * (1.0 - open);
        let risen = 1.0 + 0.035 * self.risen[DROPS].value;
        (whole.cx(), mix(whole.cy(), self.row_y(whole, s), open), r * swollen * risen)
    }

    /// The middle of the drops: up where their names leave room for them.
    fn row_y(&self, whole: UiRect, s: f32) -> f32 {
        if self.size.named { whole.y + self.size.drop_r * s } else { whole.cy() }
    }

    /// Where the drop at `at` rests, with its name under it.
    pub(super) fn place(&self, at: usize, whole: UiRect, s: f32) -> UiRect {
        let Drops { apart, drop_r, named, .. } = self.size;
        let x = whole.cx() - (DROPS - at) as f32 * apart * s;
        let w = (apart - 2.0) * s;
        let under = if named { NAME_GAP + NAME_H } else { 0.0 };
        let top = self.row_y(whole, s) - drop_r * s;
        UiRect::new(x - w * 0.5, top, w, (2.0 * drop_r + under) * s)
    }

    /// The button once split: what closes it.
    pub(super) fn cross(&self, whole: UiRect, s: f32) -> UiRect {
        let r = self.size.cross_r * s;
        UiRect::new(whole.cx() - r, self.row_y(whole, s) - r, 2.0 * r, 2.0 * r)
    }

    /// Where the name under the drops is, from their tops.
    pub(super) fn name_top(&self) -> f32 {
        2.0 * self.size.drop_r + NAME_GAP
    }

    /// Everything that is drawn with it, from the farthest drop to the button.
    pub(super) fn room(&self, whole: UiRect, s: f32) -> UiRect {
        let far = self.place(0, whole, s);
        let x = far.x - 8.0 * s;
        let y = whole.y - 8.0 * s;
        UiRect::new(x, y, whole.right() + 6.0 * s - x, far.bottom().max(whole.bottom()) + 2.0 * s - y)
    }

    pub(super) fn drops(&self, whole: UiRect, s: f32) -> [Drop; DROPS] {
        let (from_x, from_y, _) = self.button(whole, s);
        std::array::from_fn(|at| {
            let out = self.out[at].value.max(0.0);
            let there = self.place(at, whole, s);
            let risen = self.risen[at].value;
            let Control::Choose(action) = POWER_CHOICES[at] else { unreachable!() };
            Drop {
                action,
                x: mix(from_x, there.cx(), out),
                y: mix(from_y, self.row_y(whole, s), out.min(1.0)),
                r: self.size.drop_r * s * mix(0.52, 1.0, ease(-0.1, 1.0, out)) * (1.0 + 0.05 * risen),
                dyed: ease(0.10, 0.70, out),
                icon: ease(0.36, 0.82, out),
                // Nearer than their places the names would run into each other.
                name: ease(0.88, 0.99, out),
            }
        })
    }

    /// The glass of it all.
    pub(super) fn glass(&self, whole: UiRect, s: f32) -> GlassSplit {
        let mut glass = GlassSplit::default();
        let (x, y, r) = self.button(whole, s);
        let lift = self.size.over + 0.30 * self.risen[DROPS].value;
        glass.lay(SplitPiece { center: [x, y], radius: r, colour: [1.0; 3], dyed: 0.0, lift });
        if self.out.iter().any(|out| out.value > 0.001) {
            for (drop, risen) in self.drops(whole, s).iter().zip(&self.risen) {
                let (r, g, b) = colour(drop.action);
                glass.lay(SplitPiece {
                    center: [drop.x, drop.y],
                    radius: drop.r,
                    colour: [r, g, b].map(|part| f32::from(part) / 255.0),
                    dyed: drop.dyed,
                    lift: 0.28 * risen.value.max(0.0),
                });
            }
        }
        // In their places they are round and apart, and all in the button there is nothing to join.
        let least = self.out.iter().fold(1.0f32, |least, out| least.min(out.value));
        let most = self.out.iter().fold(0.0f32, |most, out| most.max(out.value));
        glass.blend = self.size.blend * s * (1.0 - ease(0.72, 0.985, least)) * ease(0.0, 0.06, most);
        glass.others = self.room_left();
        glass
    }
}

pub(super) fn rgb_of(action: PowerAction) -> Rgb {
    colour(action)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHOLE: UiRect = UiRect { x: 800.0, y: 500.0, w: 56.0, h: 56.0 };

    fn run(split: &mut Split, frames: usize) -> usize {
        for frame in 0..frames {
            if !split.is_moving() {
                return frame;
            }
            split.step(1.0 / 120.0);
        }
        frames
    }

    #[test]
    fn the_drops_leave_the_button_settle_in_a_row_and_come_back_into_it() {
        let mut split = Split::new(Drops::NAMED, false);
        assert!(!split.is_moving(), "nothing moves until it is pressed");
        let shut = split.glass(WHOLE, 1.0);
        assert_eq!((shut.count, shut.blend, shut.others), (1, 0.0, 1.0));
        assert_eq!(shut.pieces[0].radius, 28.0);

        assert!(split.set_open(true) && !split.set_open(true));
        let frames = run(&mut split, 600);
        assert!(frames < 150, "opening took {frames} frames at 120 Hz");
        let open = split.glass(WHOLE, 1.0);
        assert_eq!((open.count, open.blend, open.others), (DROPS + 1, 0.0, 0.0));
        for (at, drop) in split.drops(WHOLE, 1.0).iter().enumerate() {
            let there = split.place(at, WHOLE, 1.0);
            assert!((drop.x - there.cx()).abs() < 0.6 && (drop.r - 23.0).abs() < 0.1, "{drop:?}");
            assert!(drop.dyed > 0.99 && drop.icon > 0.99 && drop.name > 0.99);
        }
        // They lie apart, the button too.
        for pair in open.pieces[1..open.count].windows(2) {
            assert!(pair[1].center[0] - pair[0].center[0] > pair[0].radius + pair[1].radius + 8.0);
        }
        let last = open.pieces[DROPS];
        assert!(open.pieces[0].center[0] - last.center[0] > open.pieces[0].radius + last.radius + 8.0);

        split.set_open(false);
        let frames = run(&mut split, 600);
        assert!(frames < 90, "closing took {frames} frames at 120 Hz");
        assert_eq!(split.glass(WHOLE, 1.0), shut, "whole again, as it was");
    }

    #[test]
    fn turned_back_half_way_it_goes_on_from_where_it_is() {
        for frames in [3, 12, 24, 40, 60] {
            let mut split = Split::new(Drops::NAMED, false);
            split.set_open(true);
            run(&mut split, frames);
            for open in [false, true, false] {
                let before = split.drops(WHOLE, 1.0);
                split.set_open(open);
                assert_eq!(split.drops(WHOLE, 1.0), before, "pressing alone moves nothing");
                split.step(1.0 / 120.0);
                for (now, was) in split.drops(WHOLE, 1.0).iter().zip(&before) {
                    assert!((now.x - was.x).abs() < 16.0 && (now.r - was.r).abs() < 1.5, "{now:?} {was:?}");
                }
                run(&mut split, 7);
            }
            run(&mut split, 600);
            assert!(!split.is_moving() && split.glass(WHOLE, 1.0).count == 1);
        }
    }

    #[test]
    fn without_animations_it_changes_at_once() {
        let mut split = Split::new(Drops::NAMED, true);
        split.set_open(true);
        split.point_at(Some(POWER_CHOICES[0]), false);
        assert!(!split.is_moving() && split.is_out(0));
        assert_eq!(split.glass(WHOLE, 1.0).blend, 0.0);
        split.set_open(false);
        assert!(!split.is_moving());
    }

    /// Smaller, without their names, they lie apart in one row with the button.
    #[test]
    fn small_drops_lie_apart_in_a_row_with_the_button() {
        for (size, h) in [(Drops::IN_BAR, 36.0), (Drops::IN_SIDEBAR, 32.0)] {
            let whole = UiRect::new(700.0, 14.0, h, h);
            let mut split = Split::new(size, false);
            split.set_open(true);
            run(&mut split, 600);
            let open = split.glass(whole, 1.0);
            assert_eq!((open.count, open.blend, open.others), (DROPS + 1, 0.0, 0.0));
            for piece in &open.pieces[..open.count] {
                assert!((piece.center[1] - whole.cy()).abs() < 0.1, "{piece:?}");
            }
            for pair in open.pieces[1..open.count].windows(2) {
                let gap = pair[1].center[0] - pair[0].center[0] - pair[0].radius - pair[1].radius;
                assert!(gap > 6.0, "{gap} between two of {size:?}");
            }
            let first = open.pieces[1];
            assert!(first.center[0] - first.radius >= whole.right() - size.reach(h) - 0.6);
            let room = split.room(whole, 1.0);
            assert!(room.x <= first.center[0] - first.radius && room.bottom() >= whole.bottom());
            split.set_open(false);
            run(&mut split, 600);
            assert_eq!(split.glass(whole, 1.0).pieces[0].radius, h * 0.5, "whole again");
        }
    }
}
