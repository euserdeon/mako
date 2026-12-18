//! How Control Center's glass moves: pouring out of its top-bar icon and gathering back into it,
//! and a module opening into the sheet of its list while the others melt into it.

use super::*;

/// The modules pouring out of the top-bar icon, or gathering back into it.
#[derive(Clone, Debug)]
pub(in crate::glass_panels) enum Flow {
    /// Each module in its place.
    Rest,
    /// Pouring out, this many seconds since the panel opened.
    Opening(f32),
    /// Gathering back, `elapsed` seconds since the panel began to close, from where each module
    /// was then (mid-opening included, so it never jumps).
    Closing {
        elapsed: f32,
        from: Box<[ModuleShape; MODULES]>,
    },
}

impl Flow {
    pub(super) fn step(&mut self, dt: f32) {
        match self {
            Self::Opening(elapsed) => {
                *elapsed += dt;
                if *elapsed >= ControlCenterPanel::flow_length() {
                    *self = Self::Rest;
                }
            }
            Self::Closing { elapsed, .. } => {
                *elapsed = (*elapsed + dt).min(ControlCenterPanel::GATHER);
            }
            Self::Rest => {}
        }
    }

    pub(super) fn is_moving(&self) -> bool {
        match self {
            Self::Rest => false,
            Self::Opening(_) => true,
            Self::Closing { elapsed, .. } => *elapsed < ControlCenterPanel::GATHER,
        }
    }
}

/// The bounds of all of `shapes` together.
fn span(shapes: &[ModuleShape]) -> [f32; 4] {
    shapes
        .iter()
        .map(ModuleShape::bounds)
        .fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |a, b| {
            [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
        })
}

impl ControlCenterPanel {
    /// The droplet's center as it leaves the top bar, in card pixels: just under the icon, kept
    /// over the card.
    fn drop_center(&self) -> [f32; 2] {
        let s = self.scale;
        let r = Self::DROP * 0.5 * s;
        // The bar's lower edge sits the panel's gap (4 DIPs) above the card.
        let (x, y) = self.source.unwrap_or((GRID_W * 0.5 * s, -4.0 * s));
        [x.clamp(r, GRID_W * s - r), y + r]
    }

    /// The module in its place.
    pub(super) fn rest_shape(&self, module: Module) -> ModuleShape {
        let (r, radius) = self.tile_px(module);
        let half_size = [r.w * 0.5, r.h * 0.5];
        ModuleShape {
            center: [r.cx(), r.cy()],
            half_size,
            radius: radius.min(half_size[0]).min(half_size[1]),
            ink: 1.0,
            rise: 0.0,
        }
    }

    /// When the module sets off after the droplet leaves the bar: the farther its place from the
    /// icon, the later, so the glass pours down and outward.
    fn flow_delay(&self, module: Module) -> f32 {
        let [sx, sy] = self.drop_center();
        let dist = |m: Module| {
            let c = self.rest_shape(m).center;
            (c[0] - sx).hypot(c[1] - sy)
        };
        let farthest = Module::ALL.into_iter().map(dist).fold(1.0f32, f32::max);
        Self::FLOW_STAGGER * dist(module) / farthest
    }

    /// How long the modules take to pour out, from the droplet leaving the bar to the last one at
    /// rest.
    pub(super) const fn flow_length() -> f32 {
        Self::FLOW_STAGGER + Self::FLOW_SETTLE
    }

    /// How far the sheet has split into the modules `elapsed` seconds into the opening.
    fn opening_split(elapsed: f32) -> f32 {
        smoothstep(0.21, 0.41, elapsed)
    }

    /// How far the module's content has faded in `elapsed` seconds into the opening (`0..=1`).
    fn reveal(&self, module: Module, elapsed: f32) -> f32 {
        let order = self.flow_delay(module) / Self::FLOW_STAGGER;
        ((elapsed - Self::INK_START - Self::INK_STAGGER * order) / Self::INK_FADE).clamp(0.0, 1.0)
    }

    /// How far (pixels) each module reaches past its inner edges toward its neighbours while the
    /// sheet has `split` into modules.
    fn reach(&self, split: f32) -> f32 {
        (GAP * 0.5 * (1.0 - smoothstep(0.35, 1.0, split))
            + Self::SHEET_JOIN * (1.0 - smoothstep(0.0, 0.4, split)))
            * self.scale
    }

    /// `shape` reaching `reach` pixels toward its neighbours, never past `sheet` (the bounds of
    /// all the glass): the sheet's outer edges stay the modules' own.
    fn joined(module: Module, shape: ModuleShape, reach: f32, sheet: [f32; 4]) -> ModuleShape {
        if reach <= 0.0 {
            return shape;
        }
        let (r, _) = module.frame();
        let [x0, y0, x1, y1] = shape.bounds();
        let left = if r.x > 0.5 { (x0 - reach).max(sheet[0]).min(x0) } else { x0 };
        let top = if r.y > 0.5 { (y0 - reach).max(sheet[1]).min(y0) } else { y0 };
        let right = if r.right() < GRID_W - 0.5 {
            (x1 + reach).min(sheet[2]).max(x1)
        } else {
            x1
        };
        let bottom = if r.bottom() < PANEL_H - 0.5 {
            (y1 + reach).min(sheet[3]).max(y1)
        } else {
            y1
        };
        ModuleShape {
            center: [(left + right) * 0.5, (top + bottom) * 0.5],
            half_size: [(right - left) * 0.5, (bottom - top) * 0.5],
            ..shape
        }
    }

    /// The module `elapsed` seconds into the opening, before it reaches toward the others: its
    /// place scaled about the droplet, tall before wide, its corners round until it blooms.
    fn bloomed(&self, module: Module, elapsed: f32) -> ModuleShape {
        let rest = self.rest_shape(module);
        let s = self.scale;
        let wide = flow_curve(elapsed - Self::FLOW_WIDTH_LAG, Self::FLOW_WIDTH);
        // Liquid keeps its volume: widening past its place, it thins.
        let tall = flow_curve(elapsed - self.flow_delay(module), Self::FLOW_HEIGHT)
            - 0.28 * (wide - 1.0).max(0.0);
        let split = Self::opening_split(elapsed);
        let reveal = self.reveal(module, elapsed);
        let sheet_radius = rest.radius.min(Self::FLOW_SHEET_RADIUS * s);
        let drop = Self::DROP * 0.5 * s;
        let from = self.drop_center();
        let half_size = [
            (rest.half_size[0] * wide).max(drop),
            (rest.half_size[1] * tall).max(drop),
        ];
        let round = half_size[0].min(half_size[1]);
        ModuleShape {
            center: [
                from[0] + (rest.center[0] - from[0]) * wide,
                from[1] + (rest.center[1] - from[1]) * tall,
            ],
            half_size,
            radius: (sheet_radius + (rest.radius - sheet_radius) * split).min(round),
            ink: smoothstep(0.0, 1.0, reveal),
            rise: Self::INK_RISE * s * (1.0 - reveal) * (1.0 - reveal),
        }
    }

    fn opening_shape(&self, module: Module, elapsed: f32) -> ModuleShape {
        let shape = self.bloomed(module, elapsed);
        let reach = self.reach(Self::opening_split(elapsed));
        if reach <= 0.0 {
            return shape;
        }
        let sheet = span(&Module::ALL.map(|m| self.bloomed(m, elapsed)));
        Self::joined(module, shape, reach, sheet)
    }

    /// The module `elapsed` seconds into the closing, gathering from `from` back into a droplet
    /// under the icon, its content gone first.
    fn closing_shape(
        &self,
        module: Module,
        from: &[ModuleShape; MODULES],
        elapsed: f32,
    ) -> ModuleShape {
        let s = self.scale;
        let u = (elapsed / Self::GATHER).clamp(0.0, 1.0);
        let e = smoothstep(0.0, 1.0, u);
        let melt = smoothstep(0.0, 0.45, u);
        let start = from[module as usize];
        let sheet_radius = start.radius.min(Self::FLOW_SHEET_RADIUS * s);
        let sheet = Self::joined(
            module,
            ModuleShape {
                radius: start.radius + (sheet_radius - start.radius) * melt,
                ..start
            },
            self.reach(1.0 - melt),
            span(from),
        );
        let to = self.drop_center();
        let end = Self::DROP_END * 0.5 * s;
        let mix = |a: f32, b: f32| a + (b - a) * e;
        let half_size = [mix(sheet.half_size[0], end), mix(sheet.half_size[1], end)];
        ModuleShape {
            center: [mix(sheet.center[0], to[0]), mix(sheet.center[1], to[1])],
            half_size,
            radius: mix(sheet.radius, end).min(half_size[0]).min(half_size[1]),
            ink: start.ink * (1.0 - smoothstep(0.0, 0.5, u)),
            rise: start.rise,
        }
    }

    /// The sheet a list opens into, in card pixels.
    pub(super) fn sheet_px(&self) -> UiRect {
        let h = self.detail.map_or(GRID_H, |d| self.detail_height(d));
        self.snap(UiRect::new(0.0, 0.0, GRID_W, h))
    }

    /// The module as a list opens (`expand` 0 to 1): the one it opens from grows into the sheet,
    /// the others shrink into droplets that melt into it and are gone.
    fn expanded_shape(&self, module: Module, rest: ModuleShape) -> ModuleShape {
        let t = self.expand.value;
        let Some(detail) = self.detail else {
            return rest;
        };
        if module == detail.module() {
            let sheet = self.sheet_px();
            let to = ModuleShape {
                center: [sheet.cx(), sheet.cy()],
                half_size: [sheet.w * 0.5, sheet.h * 0.5],
                radius: SHEET_RADIUS * self.scale,
                ink: 1.0,
                rise: 0.0,
            };
            let mix = |a: f32, b: f32| a + (b - a) * t;
            let half_size = [
                mix(rest.half_size[0], to.half_size[0]).max(1.0),
                mix(rest.half_size[1], to.half_size[1]).max(1.0),
            ];
            return ModuleShape {
                center: [mix(rest.center[0], to.center[0]), mix(rest.center[1], to.center[1])],
                half_size,
                radius: mix(rest.radius, to.radius).min(half_size[0]).min(half_size[1]),
                // Its own content gives way to the list's.
                ink: 1.0 - smoothstep(0.0, 0.35, t),
                rise: 0.0,
            };
        }
        // The others shrink toward the sheet's middle as they go.
        let k = 1.0 - smoothstep(0.0, 0.75, t);
        let sheet = self.sheet_px();
        let pull = smoothstep(0.0, 1.0, t) * 0.25;
        let center = [
            rest.center[0] + (sheet.cx() - rest.center[0]) * pull,
            rest.center[1] + (sheet.cy() - rest.center[1]) * pull,
        ];
        let half_size = [rest.half_size[0] * k, rest.half_size[1] * k];
        ModuleShape {
            center,
            half_size,
            radius: (rest.radius * k).min(half_size[0]).min(half_size[1]),
            ink: 1.0 - smoothstep(0.0, 0.3, t),
            rise: 0.0,
        }
    }

    /// Where the module's glass is drawn now, and how opaque its content is.
    pub(super) fn module_shape(&self, module: Module) -> ModuleShape {
        let rest = match &self.flow {
            Flow::Rest => self.rest_shape(module),
            Flow::Opening(elapsed) => self.opening_shape(module, *elapsed),
            Flow::Closing { elapsed, from } => return self.closing_shape(module, from, *elapsed),
        };
        if self.detail.is_some() {
            return self.expanded_shape(module, rest);
        }
        rest
    }

    /// Whether any module's content shows.
    pub(super) fn any_ink(&self) -> bool {
        Module::ALL
            .iter()
            .any(|&m| self.module_shape(m).ink > 0.003)
            || self.detail_ink() > 0.003
    }

    /// How much of the open list's content shows (`0..=1`).
    pub(super) fn detail_ink(&self) -> f32 {
        if self.detail.is_none() || !matches!(self.flow, Flow::Rest) {
            return match (&self.flow, self.detail) {
                (Flow::Closing { elapsed, .. }, Some(_)) => {
                    let u = (elapsed / Self::GATHER).clamp(0.0, 1.0);
                    smoothstep(0.55, 1.0, self.expand.value) * (1.0 - smoothstep(0.0, 0.5, u))
                }
                _ => 0.0,
            };
        }
        smoothstep(0.55, 1.0, self.expand.value)
    }

    /// The glass as the shader draws it now.
    pub(super) fn tiles_now(&self, out: &mut [GlassTile; MAX_GLASS_TILES]) -> usize {
        let mut count = 0;
        for module in Module::ALL {
            let shape = self.module_shape(module);
            // A droplet melted away is not drawn at all.
            if shape.half_size[0].min(shape.half_size[1]) < 0.75 * self.scale {
                continue;
            }
            let m = self.modules[module as usize];
            let grow = match module {
                Module::Display => self.brightness_grow.value,
                Module::Sound => self.volume_grow.value,
                _ => 0.0,
            };
            let lift_by = if module.is_capsule() || module.is_circle() { 0.55 } else { 0.30 };
            let k = if self.detail.is_some() {
                1.0
            } else {
                1.0 + 0.014 * m.hover.value - 0.04 * m.press.value
            };
            out[count] = GlassTile {
                center: shape.center,
                half_size: [shape.half_size[0] * k, shape.half_size[1] * k],
                radius: shape.radius * k,
                lift: (lift_by * m.hover.value + 0.45 * m.press.value + 0.30 * grow)
                    .clamp(0.0, 1.0),
            };
            count += 1;
            if count == MAX_GLASS_TILES {
                break;
            }
        }
        count
    }

    /// How the pieces flow together now.
    pub(super) fn flow_now(&self) -> TileFlow {
        let bridges =
            |split: f32| smoothstep(0.38, 0.55, split) * (1.0 - smoothstep(0.7, 1.0, split));
        let (split, sheet) = match &self.flow {
            Flow::Rest => {
                // A list opening: the shrinking modules melt into the growing sheet.
                if self.detail.is_some() && self.expand.is_moving() {
                    let t = self.expand.value.clamp(0.0, 1.0);
                    let melt = smoothstep(0.0, 0.3, t) * (1.0 - smoothstep(0.6, 1.0, t));
                    return TileFlow {
                        blend: Self::BRIDGE * self.scale * melt,
                        sheet: 0.0,
                        sheet_radius: SHEET_RADIUS * self.scale,
                    };
                }
                return TileFlow::default();
            }
            Flow::Opening(t) => {
                let split = Self::opening_split(*t);
                (split, 1.0 - smoothstep(0.0, 0.5, split))
            }
            Flow::Closing { elapsed, .. } => {
                let melt = smoothstep(0.0, 0.45, *elapsed / Self::GATHER);
                (1.0 - melt, melt)
            }
        };
        let s = self.scale;
        let shapes = Module::ALL.map(|m| self.module_shape(m));
        let [x0, y0, x1, y1] = span(&shapes);
        let (w, h) = (x1 - x0, y1 - y0);
        let grown = (w / (GRID_W * s)).min(h / (PANEL_H * s)).min(1.0);
        let round = w.min(h) * 0.5;
        TileFlow {
            blend: Self::BRIDGE * s * bridges(split),
            sheet,
            sheet_radius: round
                + (Self::FLOW_SHEET_RADIUS * s - round) * smoothstep(0.55, 1.0, grown),
        }
    }
}
