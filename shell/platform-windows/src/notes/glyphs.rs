//! Icons for Mako Notes: reuses `mako_ui::cupertino` where available and adds crisp SDF
//! rasterizers for toolbar glyphs absent from the subset (`NewNote`, `SidebarToggle`,
//! `Checklist`, `Table`, `Paperclip`, `Markup`, `FormatAa`).

use mako_ui::cupertino as set;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum NoteGlyph {
    SidebarToggle,
    FolderPlus,
    AllNotes,
    QuickNote,
    Folder,
    Trash,
    Tag,
    Pin,
    Lock,
    NewNote,
    FormatAa,
    Checklist,
    Table,
    Paperclip,
    Markup,
    Share,
    More,
    Search,
    ChevronDown,
    ChevronRight,
    Check,
    #[allow(dead_code)]
    Cross,
    Lasso,
    Shapes,
    TextBox,
    Signature,
}

/// Rasterizes `glyph` into a centered `size x size` `u8` alpha mask.
pub(crate) fn mask(glyph: NoteGlyph, size: u32) -> Vec<u8> {
    let side = size.clamp(8, 128);
    match glyph {
        NoteGlyph::FolderPlus => mako_ui::cupertino::mask(set::FOLDER_BADGE_PLUS, side),
        NoteGlyph::AllNotes => mako_ui::cupertino::mask(set::DOC_ON_DOC, side),
        NoteGlyph::QuickNote => mako_ui::cupertino::mask(set::DOC_ON_CLIPBOARD, side),
        NoteGlyph::Folder => mako_ui::cupertino::mask(set::FOLDER, side),
        NoteGlyph::Trash => mako_ui::cupertino::mask(set::TRASH, side),
        NoteGlyph::Tag => mako_ui::cupertino::mask(set::TAG, side),
        NoteGlyph::Pin => mako_ui::cupertino::mask(set::PIN_SLASH, side),
        NoteGlyph::Lock => mako_ui::cupertino::mask(set::LOCK_FILL, side),
        NoteGlyph::Share => mako_ui::cupertino::mask(set::SHARE, side),
        NoteGlyph::More => mako_ui::cupertino::mask(set::ELLIPSIS_CIRCLE, side),
        NoteGlyph::Search => mako_ui::cupertino::mask(set::SEARCH, side),
        NoteGlyph::ChevronDown => mako_ui::cupertino::mask(set::CHEVRON_DOWN, side),
        NoteGlyph::ChevronRight => mako_ui::cupertino::mask(set::CHEVRON_RIGHT, side),
        NoteGlyph::Check => mako_ui::cupertino::mask(set::CHECKMARK, side),
        NoteGlyph::Cross => mako_ui::cupertino::mask(set::XMARK, side),
        NoteGlyph::SidebarToggle => draw_sidebar_toggle(side),
        NoteGlyph::NewNote => draw_new_note(side),
        NoteGlyph::FormatAa => draw_format_aa(side),
        NoteGlyph::Checklist => draw_checklist(side),
        NoteGlyph::Table => draw_table(side),
        NoteGlyph::Paperclip => draw_paperclip(side),
        NoteGlyph::Markup => draw_markup(side),
        NoteGlyph::Lasso => draw_lasso(side),
        NoteGlyph::Shapes => draw_shapes(side),
        NoteGlyph::TextBox => draw_text_box(side),
        NoteGlyph::Signature => draw_signature(side),
    }
}

fn seg_dist(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let abx = bx - ax;
    let aby = by - ay;
    let len_sq = abx * abx + aby * aby;
    let t = if len_sq <= f32::EPSILON {
        0.0
    } else {
        (((px - ax) * abx + (py - ay) * aby) / len_sq).clamp(0.0, 1.0)
    };
    let dx = px - (ax + abx * t);
    let dy = py - (ay + aby * t);
    (dx * dx + dy * dy).sqrt()
}

fn rbox_sdf(px: f32, py: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let qx = (px - cx).abs() - hw + r;
    let qy = (py - cy).abs() - hh + r;
    let ox = qx.max(0.0);
    let oy = qy.max(0.0);
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

fn bake(size: u32, mut dist: impl FnMut(f32, f32) -> f32) -> Vec<u8> {
    let s = size as usize;
    let mut out = vec![0u8; s * s];
    let inv = 1.0 / size as f32;
    let aa = 1.25 * inv;
    for y in 0..s {
        for x in 0..s {
            let u = (x as f32 + 0.5) * inv;
            let v = (y as f32 + 0.5) * inv;
            let d = dist(u, v);
            let cov = ((0.5 - d / aa).clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            out[y * s + x] = cov;
        }
    }
    out
}

fn stroke(d: f32, half_w: f32) -> f32 {
    d.abs() - half_w
}

fn draw_sidebar_toggle(size: u32) -> Vec<u8> {
    bake(size, |u, v| {
        let outer = stroke(rbox_sdf(u, v, 0.5, 0.5, 0.36, 0.28, 0.08), 0.036);
        let div = seg_dist(u, v, 0.39, 0.22, 0.39, 0.78) - 0.034;
        let l1 = seg_dist(u, v, 0.22, 0.36, 0.32, 0.36) - 0.028;
        let l2 = seg_dist(u, v, 0.22, 0.48, 0.32, 0.48) - 0.028;
        let l3 = seg_dist(u, v, 0.22, 0.60, 0.30, 0.60) - 0.028;
        outer.min(div).min(l1).min(l2).min(l3)
    })
}

fn draw_new_note(size: u32) -> Vec<u8> {
    bake(size, |u, v| {
        // Rounded square with opening at top-right corner for diagonal pencil.
        let box_d = stroke(rbox_sdf(u, v, 0.46, 0.54, 0.30, 0.30, 0.08), 0.036);
        let gap = rbox_sdf(u, v, 0.74, 0.26, 0.16, 0.16, 0.02);
        let frame = box_d.max(-gap);
        let pen = seg_dist(u, v, 0.47, 0.53, 0.80, 0.20) - 0.042;
        frame.min(pen)
    })
}

fn draw_format_aa(size: u32) -> Vec<u8> {
    bake(size, |u, v| {
        // Capital 'A' on the left
        let a_left = seg_dist(u, v, 0.14, 0.74, 0.31, 0.26) - 0.036;
        let a_right = seg_dist(u, v, 0.31, 0.26, 0.48, 0.74) - 0.036;
        let a_bar = seg_dist(u, v, 0.21, 0.58, 0.41, 0.58) - 0.032;
        // Lowercase 'a' on the right
        let bowl = stroke(
            ((u - 0.70).powi(2) / 0.115_f32.powi(2) + (v - 0.61).powi(2) / 0.125_f32.powi(2))
                .sqrt()
                * 0.115
                - 0.115,
            0.032,
        );
        let stem = seg_dist(u, v, 0.81, 0.45, 0.81, 0.74) - 0.032;
        a_left.min(a_right).min(a_bar).min(bowl).min(stem)
    })
}

fn draw_checklist(size: u32) -> Vec<u8> {
    bake(size, |u, v| {
        let mut d = f32::MAX;
        for (idx, cy) in [0.28_f32, 0.50, 0.72].into_iter().enumerate() {
            let circ = stroke(((u - 0.24).powi(2) + (v - cy).powi(2)).sqrt() - 0.072, 0.028);
            let bar = seg_dist(u, v, 0.40, cy, 0.83, cy) - 0.030;
            d = d.min(circ).min(bar);
            if idx == 0 {
                let tick = seg_dist(u, v, 0.20, cy + 0.005, 0.235, cy + 0.035)
                    .min(seg_dist(u, v, 0.235, cy + 0.035, 0.285, cy - 0.028))
                    - 0.022;
                d = d.min(tick);
            }
        }
        d
    })
}

fn draw_table(size: u32) -> Vec<u8> {
    bake(size, |u, v| {
        let outer = stroke(rbox_sdf(u, v, 0.5, 0.5, 0.34, 0.28, 0.07), 0.034);
        let h1 = seg_dist(u, v, 0.16, 0.41, 0.84, 0.41) - 0.026;
        let h2 = seg_dist(u, v, 0.16, 0.60, 0.84, 0.60) - 0.026;
        let v1 = seg_dist(u, v, 0.50, 0.22, 0.50, 0.78) - 0.026;
        outer.min(h1).min(h2).min(v1)
    })
}

fn draw_paperclip(size: u32) -> Vec<u8> {
    bake(size, |u, v| {
        // Rotated paperclip silhouette using capsule loops.
        let ca = std::f32::consts::FRAC_1_SQRT_2;
        let dx = u - 0.5;
        let dy = v - 0.5;
        let rx = dx * ca + dy * ca;
        let ry = -dx * ca + dy * ca;
        let outer = stroke(rbox_sdf(rx, ry, 0.0, 0.0, 0.14, 0.33, 0.135), 0.034);
        let inner = stroke(rbox_sdf(rx, ry, 0.0, -0.05, 0.07, 0.21, 0.068), 0.032);
        let cut = rbox_sdf(rx, ry, 0.08, 0.24, 0.09, 0.10, 0.01);
        outer.max(-cut).min(inner)
    })
}

fn draw_markup(size: u32) -> Vec<u8> {
    bake(size, |u, v| {
        let ring = stroke(((u - 0.5).powi(2) + (v - 0.5).powi(2)).sqrt() - 0.35, 0.034);
        let nib_l = seg_dist(u, v, 0.50, 0.24, 0.36, 0.58) - 0.030;
        let nib_r = seg_dist(u, v, 0.50, 0.24, 0.64, 0.58) - 0.030;
        let base = seg_dist(u, v, 0.36, 0.58, 0.64, 0.58) - 0.030;
        let grip = seg_dist(u, v, 0.38, 0.58, 0.38, 0.78)
            .min(seg_dist(u, v, 0.62, 0.58, 0.62, 0.78))
            - 0.030;
        ring.min(nib_l).min(nib_r).min(base).min(grip)
    })
}

fn draw_lasso(size: u32) -> Vec<u8> {
    bake(size, |u, v| {
        let mut d = f32::MAX;
        // Dashed rounded rectangle representing lasso selection (ref. 5).
        let dashes = [
            (0.24_f32, 0.24_f32, 0.42_f32, 0.24_f32),
            (0.58, 0.24, 0.76, 0.24),
            (0.76, 0.24, 0.76, 0.42),
            (0.76, 0.58, 0.76, 0.76),
            (0.76, 0.76, 0.58, 0.76),
            (0.42, 0.76, 0.24, 0.76),
            (0.24, 0.76, 0.24, 0.58),
            (0.24, 0.42, 0.24, 0.24),
        ];
        for (ax, ay, bx, by) in dashes {
            d = d.min(seg_dist(u, v, ax, ay, bx, by) - 0.032);
        }
        d
    })
}

fn draw_shapes(size: u32) -> Vec<u8> {
    bake(size, |u, v| {
        let sq = stroke(rbox_sdf(u, v, 0.40, 0.42, 0.21, 0.21, 0.04), 0.032);
        let circ = stroke(((u - 0.63).powi(2) + (v - 0.62).powi(2)).sqrt() - 0.19, 0.032);
        sq.min(circ)
    })
}

fn draw_text_box(size: u32) -> Vec<u8> {
    bake(size, |u, v| {
        let frame = stroke(rbox_sdf(u, v, 0.5, 0.5, 0.31, 0.31, 0.07), 0.030);
        let al = seg_dist(u, v, 0.37, 0.68, 0.50, 0.32) - 0.032;
        let ar = seg_dist(u, v, 0.50, 0.32, 0.63, 0.68) - 0.032;
        let ab = seg_dist(u, v, 0.42, 0.56, 0.58, 0.56) - 0.028;
        frame.min(al).min(ar).min(ab)
    })
}

fn draw_signature(size: u32) -> Vec<u8> {
    bake(size, |u, v| {
        let line = seg_dist(u, v, 0.18, 0.72, 0.82, 0.72) - 0.026;
        let s1 = seg_dist(u, v, 0.20, 0.60, 0.34, 0.30) - 0.032;
        let s2 = seg_dist(u, v, 0.34, 0.30, 0.46, 0.58) - 0.032;
        let s3 = seg_dist(u, v, 0.46, 0.58, 0.60, 0.38) - 0.030;
        let s4 = seg_dist(u, v, 0.60, 0.38, 0.78, 0.54) - 0.028;
        line.min(s1).min(s2).min(s3).min(s4)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_notes_glyph_rasterizes_visible_ink() {
        for glyph in [
            NoteGlyph::SidebarToggle,
            NoteGlyph::FolderPlus,
            NoteGlyph::AllNotes,
            NoteGlyph::QuickNote,
            NoteGlyph::Folder,
            NoteGlyph::Trash,
            NoteGlyph::Tag,
            NoteGlyph::Pin,
            NoteGlyph::Lock,
            NoteGlyph::NewNote,
            NoteGlyph::FormatAa,
            NoteGlyph::Checklist,
            NoteGlyph::Table,
            NoteGlyph::Paperclip,
            NoteGlyph::Markup,
            NoteGlyph::Share,
            NoteGlyph::More,
            NoteGlyph::Search,
            NoteGlyph::ChevronDown,
            NoteGlyph::ChevronRight,
            NoteGlyph::Check,
            NoteGlyph::Cross,
            NoteGlyph::Lasso,
            NoteGlyph::Shapes,
            NoteGlyph::TextBox,
            NoteGlyph::Signature,
        ] {
            for size in [14, 18, 28] {
                let m = mask(glyph, size);
                assert_eq!(m.len(), (size * size) as usize);
                let ink = m.iter().filter(|&&a| a > 128).count();
                assert!(ink >= 4, "{glyph:?} empty at {size}px");
            }
        }
    }
}
