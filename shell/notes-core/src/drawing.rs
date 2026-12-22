//! Vector drawing / Markup model for inline sketches (macOS Tahoe 26 tool palette).
//!
//! Includes all nine drawing tools: Pen, Monoline, Marker, Pencil, Crayon, Fountain Pen,
//! Reed Pen (angled calligraphic nib), Watercolor, and Eraser.

use serde::{Deserialize, Serialize};

use crate::model::StrokeId;

/// Drawing tool palette matching Apple Notes Markup (macOS Tahoe 26).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DrawingTool {
    Pen,
    #[default]
    Monoline,
    Marker,
    Pencil,
    Crayon,
    FountainPen,
    /// Angled calligraphic reed nib introduced in macOS Tahoe 26.
    Reed,
    Watercolor,
    Eraser,
}

impl DrawingTool {
    pub const ALL: [Self; 9] = [
        Self::Pen,
        Self::Monoline,
        Self::Marker,
        Self::Pencil,
        Self::Crayon,
        Self::FountainPen,
        Self::Reed,
        Self::Watercolor,
        Self::Eraser,
    ];

    /// Default opacity multiplier (`0.0..=1.0`) for each tool.
    pub const fn default_opacity(self) -> f32 {
        match self {
            Self::Marker => 0.42,
            Self::Pencil => 0.78,
            Self::Crayon => 0.85,
            Self::Watercolor => 0.35,
            _ => 1.0,
        }
    }

    /// Whether the nib is angled/calligraphic (uses stroke direction + fixed nib angle).
    pub const fn is_calligraphic(self) -> bool {
        matches!(self, Self::Reed | Self::FountainPen)
    }

    /// Whether this tool erases existing ink instead of adding new ink.
    pub const fn is_eraser(self) -> bool {
        matches!(self, Self::Eraser)
    }
}

/// Five preset stroke widths shown at the top of the Markup tool popover (in DIPs).
pub const STROKE_WIDTH_PRESETS: [f32; 5] = [1.5, 3.0, 5.5, 9.0, 15.0];

/// Single sampled point along a stroke.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StrokePoint {
    pub x: f32,
    pub y: f32,
    /// Normalized pen pressure (`0.0..=1.0`; mouse input uses `0.5`).
    #[serde(default = "default_pressure")]
    pub pressure: f32,
    /// Milliseconds since the stroke started.
    #[serde(default)]
    pub t_ms: u32,
}

const fn default_pressure() -> f32 {
    0.5
}

impl StrokePoint {
    pub const fn new(x: f32, y: f32, pressure: f32, t_ms: u32) -> Self {
        Self {
            x,
            y,
            pressure,
            t_ms,
        }
    }
}

/// Axis-aligned bounding box in drawing-canvas DIPs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoundsF {
    pub min_x: f32,
    pub min_y: f32,
    pub max_x: f32,
    pub max_y: f32,
}

impl BoundsF {
    pub fn contains_point(self, x: f32, y: f32) -> bool {
        x >= self.min_x && x <= self.max_x && y >= self.min_y && y <= self.max_y
    }

    pub fn center(self) -> (f32, f32) {
        ((self.min_x + self.max_x) * 0.5, (self.min_y + self.max_y) * 0.5)
    }
}

/// A single freehand stroke drawn in a Markup canvas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    pub id: StrokeId,
    pub tool: DrawingTool,
    /// `0xRRGGBB` stroke color.
    pub color: u32,
    pub width: f32,
    #[serde(default = "default_one")]
    pub opacity: f32,
    pub points: Vec<StrokePoint>,
}

const fn default_one() -> f32 {
    1.0
}

impl Stroke {
    pub fn bounding_box(&self) -> Option<BoundsF> {
        let first = self.points.first()?;
        let pad = self.width.max(1.0) * 0.5;
        let mut b = BoundsF {
            min_x: first.x,
            min_y: first.y,
            max_x: first.x,
            max_y: first.y,
        };
        for p in &self.points[1..] {
            b.min_x = b.min_x.min(p.x);
            b.min_y = b.min_y.min(p.y);
            b.max_x = b.max_x.max(p.x);
            b.max_y = b.max_y.max(p.y);
        }
        b.min_x -= pad;
        b.min_y -= pad;
        b.max_x += pad;
        b.max_y += pad;
        Some(b)
    }

    pub fn hit_test(&self, x: f32, y: f32, tolerance: f32) -> bool {
        let r = (self.width.max(1.0) * 0.5 + tolerance).max(1.0);
        let r_sq = r * r;
        if self.points.len() == 1 {
            let p = self.points[0];
            let dx = x - p.x;
            let dy = y - p.y;
            return dx * dx + dy * dy <= r_sq;
        }
        self.points
            .windows(2)
            .any(|seg| point_to_segment_dist_sq(x, y, seg[0].x, seg[0].y, seg[1].x, seg[1].y) <= r_sq)
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        for p in &mut self.points {
            p.x += dx;
            p.y += dy;
        }
    }
}

/// Geometric shapes available in the Markup toolbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShapeKind {
    Line,
    Arrow,
    Rect,
    Ellipse,
}

/// A vector shape placed on a Markup canvas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrawingShape {
    pub id: StrokeId,
    pub kind: ShapeKind,
    pub color: u32,
    pub width: f32,
    #[serde(default)]
    pub fill: Option<u32>,
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl DrawingShape {
    pub fn bounding_box(&self) -> BoundsF {
        let pad = self.width.max(1.0) * 0.5;
        BoundsF {
            min_x: self.x0.min(self.x1) - pad,
            min_y: self.y0.min(self.y1) - pad,
            max_x: self.x0.max(self.x1) + pad,
            max_y: self.y0.max(self.y1) + pad,
        }
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        self.x0 += dx;
        self.y0 += dy;
        self.x1 += dx;
        self.y1 += dy;
    }
}

/// A floating text box inside a Markup canvas.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DrawingTextBox {
    pub id: StrokeId,
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub color: u32,
    pub font_size: f32,
}

impl DrawingTextBox {
    pub fn translate(&mut self, dx: f32, dy: f32) {
        self.x += dx;
        self.y += dy;
    }
}

/// Complete vector drawing embedded as a block inside a note.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DrawingData {
    pub width: f32,
    pub height: f32,
    pub strokes: Vec<Stroke>,
    pub shapes: Vec<DrawingShape>,
    pub text_boxes: Vec<DrawingTextBox>,
    pub next_id: StrokeId,
}

impl Default for DrawingData {
    fn default() -> Self {
        Self {
            width: 560.0,
            height: 280.0,
            strokes: Vec::new(),
            shapes: Vec::new(),
            text_boxes: Vec::new(),
            next_id: 1,
        }
    }
}

impl DrawingData {
    pub fn new(width: f32, height: f32) -> Self {
        Self {
            width: width.max(120.0),
            height: height.max(80.0),
            ..Self::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.strokes.is_empty() && self.shapes.is_empty() && self.text_boxes.is_empty()
    }

    pub fn alloc_id(&mut self) -> StrokeId {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        id
    }

    pub fn add_stroke(
        &mut self,
        tool: DrawingTool,
        color: u32,
        width: f32,
        opacity: f32,
        points: Vec<StrokePoint>,
    ) -> StrokeId {
        let id = self.alloc_id();
        self.strokes.push(Stroke {
            id,
            tool,
            color: color & 0x00FF_FFFF,
            width: width.clamp(0.5, 64.0),
            opacity: opacity.clamp(0.05, 1.0),
            points,
        });
        id
    }

    pub fn add_shape(&mut self, mut shape: DrawingShape) -> StrokeId {
        let id = self.alloc_id();
        shape.id = id;
        shape.color &= 0x00FF_FFFF;
        shape.width = shape.width.clamp(0.5, 64.0);
        shape.fill = shape.fill.map(|c| c & 0x00FF_FFFF);
        self.shapes.push(shape);
        id
    }

    pub fn add_text_box(
        &mut self,
        text: String,
        x: f32,
        y: f32,
        width: f32,
        color: u32,
        font_size: f32,
    ) -> StrokeId {
        let id = self.alloc_id();
        self.text_boxes.push(DrawingTextBox {
            id,
            text,
            x,
            y,
            width: width.max(40.0),
            color: color & 0x00FF_FFFF,
            font_size: font_size.clamp(8.0, 96.0),
        });
        id
    }

    pub fn remove_by_ids(&mut self, ids: &[StrokeId]) -> usize {
        let before = self.strokes.len() + self.shapes.len() + self.text_boxes.len();
        self.strokes.retain(|s| !ids.contains(&s.id));
        self.shapes.retain(|s| !ids.contains(&s.id));
        self.text_boxes.retain(|t| !ids.contains(&t.id));
        before - (self.strokes.len() + self.shapes.len() + self.text_boxes.len())
    }

    /// Erases strokes touched by `(x, y)` within `radius`, returning the removed ids.
    pub fn erase_at(&mut self, x: f32, y: f32, radius: f32) -> Vec<StrokeId> {
        let mut removed = Vec::new();
        self.strokes.retain(|s| {
            if s.hit_test(x, y, radius) {
                removed.push(s.id);
                false
            } else {
                true
            }
        });
        removed
    }

    pub fn translate_by_ids(&mut self, ids: &[StrokeId], dx: f32, dy: f32) {
        for s in &mut self.strokes {
            if ids.contains(&s.id) {
                s.translate(dx, dy);
            }
        }
        for sh in &mut self.shapes {
            if ids.contains(&sh.id) {
                sh.translate(dx, dy);
            }
        }
        for tb in &mut self.text_boxes {
            if ids.contains(&tb.id) {
                tb.translate(dx, dy);
            }
        }
    }

    /// Returns ids of strokes, shapes, and text boxes enclosed by a lasso polygon.
    pub fn select_in_lasso(&self, polygon: &[(f32, f32)]) -> Vec<StrokeId> {
        if polygon.len() < 3 {
            return Vec::new();
        }
        let mut selected = Vec::new();
        for s in &self.strokes {
            if s.points.iter().any(|p| point_in_polygon(p.x, p.y, polygon)) {
                selected.push(s.id);
            }
        }
        for sh in &self.shapes {
            let (cx, cy) = sh.bounding_box().center();
            if point_in_polygon(cx, cy, polygon) {
                selected.push(sh.id);
            }
        }
        for tb in &self.text_boxes {
            if point_in_polygon(tb.x + tb.width * 0.5, tb.y + tb.font_size * 0.5, polygon) {
                selected.push(tb.id);
            }
        }
        selected
    }
}

fn point_to_segment_dist_sq(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let abx = bx - ax;
    let aby = by - ay;
    let len_sq = abx * abx + aby * aby;
    if len_sq <= f32::EPSILON {
        let dx = px - ax;
        let dy = py - ay;
        return dx * dx + dy * dy;
    }
    let t = (((px - ax) * abx + (py - ay) * aby) / len_sq).clamp(0.0, 1.0);
    let cx = ax + abx * t;
    let cy = ay + aby * t;
    let dx = px - cx;
    let dy = py - cy;
    dx * dx + dy * dy
}

/// Ray-casting point-in-polygon test.
pub fn point_in_polygon(x: f32, y: f32, polygon: &[(f32, f32)]) -> bool {
    let mut inside = false;
    let n = polygon.len();
    if n < 3 {
        return false;
    }
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = polygon[i];
        let (xj, yj) = polygon[j];
        let crosses_y = (yi > y) != (yj > y);
        if crosses_y {
            let hit_x = (xj - xi) * (y - yi) / (yj - yi) + xi;
            if x < hit_x {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawing_tool_palette_matches_tahoe_spec() {
        assert_eq!(DrawingTool::ALL.len(), 9);
        assert!(DrawingTool::Reed.is_calligraphic());
        assert!(DrawingTool::FountainPen.is_calligraphic());
        assert!(!DrawingTool::Monoline.is_calligraphic());
        assert!(DrawingTool::Eraser.is_eraser());
        assert!(DrawingTool::Marker.default_opacity() < 0.6);
        assert!(DrawingTool::Watercolor.default_opacity() < 0.5);
    }

    #[test]
    fn add_erase_translate_and_lasso_select_work() {
        let mut d = DrawingData::new(400.0, 300.0);
        assert!(d.is_empty());

        let s1 = d.add_stroke(
            DrawingTool::Reed,
            0x112233,
            4.0,
            1.0,
            vec![
                StrokePoint::new(20.0, 20.0, 0.7, 0),
                StrokePoint::new(60.0, 20.0, 0.8, 16),
            ],
        );
        let s2 = d.add_stroke(
            DrawingTool::Pencil,
            0x445566,
            2.0,
            0.8,
            vec![
                StrokePoint::new(250.0, 200.0, 0.5, 0),
                StrokePoint::new(280.0, 210.0, 0.5, 16),
            ],
        );
        let sh = d.add_shape(DrawingShape {
            id: 0,
            kind: ShapeKind::Rect,
            color: 0x000000,
            width: 2.0,
            fill: None,
            x0: 10.0,
            y0: 10.0,
            x1: 50.0,
            y1: 50.0,
        });

        let lasso = vec![(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)];
        let picked = d.select_in_lasso(&lasso);
        assert!(picked.contains(&s1));
        assert!(picked.contains(&sh));
        assert!(!picked.contains(&s2));

        d.translate_by_ids(&[s1], 10.0, 5.0);
        assert_eq!(d.strokes[0].points[0].x, 30.0);
        assert_eq!(d.strokes[0].points[0].y, 25.0);

        let erased = d.erase_at(265.0, 205.0, 3.0);
        assert_eq!(erased, vec![s2]);
        assert_eq!(d.strokes.len(), 1);
    }

    #[test]
    fn serde_round_trip_preserves_drawing_data() {
        let mut d = DrawingData::new(500.0, 250.0);
        d.add_stroke(
            DrawingTool::Reed,
            0xFFD60A,
            5.5,
            1.0,
            vec![StrokePoint::new(12.0, 18.0, 0.65, 0)],
        );
        d.add_text_box("Nova".into(), 40.0, 50.0, 120.0, 0x1D1D22, 14.0);
        let json = serde_json::to_string(&d).unwrap();
        let back: DrawingData = serde_json::from_str(&json).unwrap();
        assert_eq!(back, d);
    }
}
