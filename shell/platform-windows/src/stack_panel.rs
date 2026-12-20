//! Interactive Liquid Glass Dock Stack popover supporting Fan, Grid, and List views,
//! subfolder Back/Forward navigation, async Shell icon/thumbnail hydration, keyboard & pointer
//! controls, and viscous Tidal Glass morphing with `0.00%` idle GPU/CPU cost.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};

use shell_core::i18n::{fill, finder_strings, with_language};
use shell_core::{
    EffectiveStackView, IconBitmap, Language, PinnedStack, ScreenRect, StackEntry, StackNavState,
    StackViewMode, format_stack_file_size, ui_strings,
};
use shell_ui::{GlassMenuEntry, GlassMenuIcon};
use tidal_glass::math::{Spring1D, SpringParams};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_BACK, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT,
    VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};

use crate::finder_fs::reveal_path_in_explorer;
use crate::icons::{extract_path_icon_bitmap, generate_mako_folder_icon};
use crate::stack_fs::list_stack_directory;
use crate::tracker::ComStaGuard;

use super::{
    AnchorPlacement, ContentDirty, DockTheme, FontRole, GlassBackdropContext,
    GlassPanelController, GlassTile, PanelAction, PanelCanvas, PanelOutcome, PanelWake, TextAlign,
    UiRect, copy_text_to_clipboard, menu_item, run_glass_panel,
};

/// Viscous Liquid Glass open/close spring (`ζ ≈ 0.86`, crisp settle with zero Jell-O bounce).
const MORPH_SPRING: SpringParams = SpringParams {
    stiffness: 430.0,
    damping: 36.0,
};

/// Smooth gliding Liquid Glass highlight lens spring.
const LENS_SPRING: SpringParams = SpringParams {
    stiffness: 520.0,
    damping: 38.0,
};

const STACK_OPEN_SETTLE_EPS: f32 = 0.003;
const STACK_CLOSE_DURATION: f32 = 0.16;

const HEADER_H_DIP: f32 = 42.0;
const FOOTER_H_DIP: f32 = 40.0;
const PAD_DIP: f32 = 12.0;

const GRID_COLS: usize = 4;
const GRID_CELL_W_DIP: f32 = 104.0;
const GRID_CELL_H_DIP: f32 = 96.0;
const GRID_GAP_DIP: f32 = 6.0;
const GRID_MAX_VISIBLE_ROWS: usize = 4;

const LIST_ROW_H_DIP: f32 = 34.0;
const LIST_MAX_VISIBLE_ROWS: usize = 9;

const FAN_ROW_H_DIP: f32 = 42.0;

const CTX_OPEN: u32 = 1;
const CTX_OPEN_IN_FINDER: u32 = 2;
const CTX_COPY_PATH: u32 = 3;
const CTX_REVEAL_EXPLORER: u32 = 4;
const CTX_REMOVE_STACK: u32 = 5;

enum StackContextTarget {
    Item {
        idx: usize,
        path: String,
        is_dir: bool,
    },
    Background,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StackControl {
    Back,
    Forward,
    ViewFan,
    ViewGrid,
    ViewList,
    Item(usize),
    MoreInFinder,
    OpenInFinder,
    RemoveStack,
}

pub(super) struct StackIconJob {
    pub(super) generation: u64,
    pub(super) path: String,
    pub(super) is_dir: bool,
    pub(super) size: u32,
}

pub(super) struct StackIconWorker {
    tx: Option<Sender<StackIconJob>>,
    pub(super) rx: Receiver<(u64, String, IconBitmap)>,
}

impl StackIconWorker {
    pub(super) fn start(wake: PanelWake) -> Self {
        let (job_tx, job_rx) = mpsc::channel::<StackIconJob>();
        let (done_tx, done_rx) = mpsc::channel::<(u64, String, IconBitmap)>();
        let _ = std::thread::Builder::new()
            .name("mako-stack-panel-icons".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                let _com = ComStaGuard::init();
                while let Ok(job) = job_rx.recv() {
                    let bmp = extract_path_icon_bitmap(Path::new(&job.path), job.is_dir, job.size);
                    if done_tx.send((job.generation, job.path, bmp)).is_err() {
                        break;
                    }
                    wake.wake();
                }
            });
        Self {
            tx: Some(job_tx),
            rx: done_rx,
        }
    }

    pub(super) fn enqueue(&self, job: StackIconJob) {
        if let Some(ref tx) = self.tx {
            let _ = tx.send(job);
        }
    }
}

impl Drop for StackIconWorker {
    fn drop(&mut self) {
        self.tx = None;
    }
}

/// Interactive Tidal Glass Dock Stack popover controller.
pub(crate) struct StackPanel<'a> {
    stack: PinnedStack,
    lang: Language,
    scale: f32,
    nav: StackNavState,
    exists: bool,
    entries: Vec<StackEntry>,
    icons: HashMap<String, IconBitmap>,
    folder_icon: IconBitmap,
    icon_gen: u64,
    icon_worker: Option<StackIconWorker>,
    on_view_mode_changed: Option<&'a dyn Fn(StackViewMode)>,

    // Fixed panel dimensions computed at open so the window never jumps mid-navigation.
    panel_w_dip: f32,
    panel_h_dip: f32,

    // Scroll & interaction state.
    scroll_y: f32,
    hover_pt: Option<(f32, f32)>,
    pressed: Option<StackControl>,
    focused: Option<StackControl>,
    keyboard_focus_visible: bool,
    context_target: Option<StackContextTarget>,

    // Liquid Glass morph & gliding lens springs.
    morph: Spring1D,
    closing: bool,
    lens_x: Spring1D,
    lens_y: Spring1D,
    lens_w: Spring1D,
    lens_h: Spring1D,
    lens_alpha: Spring1D,
    lens_initialized: bool,
}

impl<'a> StackPanel<'a> {
    pub(crate) fn new(
        stack: PinnedStack,
        lang: Language,
        dpi_scale: f32,
        on_view_mode_changed: Option<&'a dyn Fn(StackViewMode)>,
    ) -> Self {
        let listing = list_stack_directory(Path::new(&stack.path), stack.sort_by);
        Self::from_listing(stack, listing.exists, listing.entries, lang, dpi_scale, on_view_mode_changed)
    }

    /// Deterministic constructor used by both live open and non-intrusive unit tests.
    pub(crate) fn from_listing(
        stack: PinnedStack,
        exists: bool,
        entries: Vec<StackEntry>,
        lang: Language,
        dpi_scale: f32,
        on_view_mode_changed: Option<&'a dyn Fn(StackViewMode)>,
    ) -> Self {
        let scale = dpi_scale.clamp(1.0, 2.5);
        let nav = StackNavState::new(stack.path.clone(), stack.name.clone());
        let view = stack.view_mode.resolve(entries.len(), false);
        let (panel_w_dip, panel_h_dip) = compute_panel_size_dip(view, exists, entries.len());
        let folder_icon = generate_mako_folder_icon(96);

        Self {
            stack,
            lang,
            scale,
            nav,
            exists,
            entries,
            icons: HashMap::new(),
            folder_icon,
            icon_gen: 1,
            icon_worker: None,
            on_view_mode_changed,
            panel_w_dip,
            panel_h_dip,
            scroll_y: 0.0,
            hover_pt: None,
            pressed: None,
            focused: None,
            keyboard_focus_visible: false,
            context_target: None,
            morph: Spring1D::new(1.0),
            closing: false,
            lens_x: Spring1D::new(0.0),
            lens_y: Spring1D::new(0.0),
            lens_w: Spring1D::new(0.0),
            lens_h: Spring1D::new(0.0),
            lens_alpha: Spring1D::new(0.0),
            lens_initialized: false,
        }
    }

    fn effective_view(&self) -> EffectiveStackView {
        self.stack
            .view_mode
            .resolve(self.entries.len(), !self.nav.is_at_root())
    }

    fn show_header(&self) -> bool {
        !self.nav.is_at_root() || self.effective_view() != EffectiveStackView::Fan || !self.exists
    }

    fn content_rect_px(&self) -> UiRect {
        let s = self.scale;
        let w = self.panel_w_dip * s;
        let h = self.panel_h_dip * s;
        let top = if self.show_header() {
            HEADER_H_DIP * s
        } else {
            PAD_DIP * s
        };
        let bottom = h - FOOTER_H_DIP * s;
        UiRect::new(PAD_DIP * s, top, (w - PAD_DIP * 2.0 * s).max(1.0), (bottom - top).max(1.0))
    }

    fn header_controls_px(&self) -> (UiRect, UiRect, UiRect, UiRect, UiRect) {
        let s = self.scale;
        let w = self.panel_w_dip * s;
        let btn_h = 24.0 * s;
        let btn_y = ((HEADER_H_DIP * s) - btn_h) * 0.5;
        let nav_w = 24.0 * s;
        let back = UiRect::new(PAD_DIP * s, btn_y, nav_w, btn_h);
        let fwd = UiRect::new(back.right() + 4.0 * s, btn_y, nav_w, btn_h);

        let seg_w = 26.0 * s;
        let seg_gap = 2.0 * s;
        let right_edge = w - PAD_DIP * s;
        let v_list = UiRect::new(right_edge - seg_w, btn_y, seg_w, btn_h);
        let v_grid = UiRect::new(v_list.x - seg_gap - seg_w, btn_y, seg_w, btn_h);
        let v_fan = UiRect::new(v_grid.x - seg_gap - seg_w, btn_y, seg_w, btn_h);
        (back, fwd, v_fan, v_grid, v_list)
    }

    fn footer_button_px(&self) -> UiRect {
        let s = self.scale;
        let w = self.panel_w_dip * s;
        let h = self.panel_h_dip * s;
        let btn_h = 28.0 * s;
        let btn_y = h - FOOTER_H_DIP * s + (FOOTER_H_DIP * s - btn_h) * 0.5;
        UiRect::new(PAD_DIP * s, btn_y, (w - PAD_DIP * 2.0 * s).max(1.0), btn_h)
    }

    fn fan_visible_count(&self) -> usize {
        self.entries.len().min(StackViewMode::FAN_MAX_ITEMS)
    }

    fn has_fan_overflow(&self) -> bool {
        self.effective_view() == EffectiveStackView::Fan
            && self.entries.len() > StackViewMode::FAN_MAX_ITEMS
    }

    fn item_rect_px(&self, idx: usize) -> Option<UiRect> {
        let s = self.scale;
        let area = self.content_rect_px();
        match self.effective_view() {
            EffectiveStackView::Fan => {
                let shown = self.fan_visible_count();
                if idx >= shown {
                    return None;
                }
                let row_h = FAN_ROW_H_DIP * s;
                let extra_top = if self.has_fan_overflow() {
                    (LIST_ROW_H_DIP * s) + 4.0 * s
                } else {
                    0.0
                };
                // Fan stacks newest items closest to the Dock icon at the bottom (reverse visual
                // order feels natural when growing up from the Dock!).
                let visual_row = shown - 1 - idx;
                let y = area.y + extra_top + visual_row as f32 * row_h;
                Some(UiRect::new(area.x, y, area.w, row_h - 2.0 * s))
            }
            EffectiveStackView::Grid => {
                if idx >= self.entries.len() {
                    return None;
                }
                let col = idx % GRID_COLS;
                let row = idx / GRID_COLS;
                let gap = GRID_GAP_DIP * s;
                let cell_w = ((area.w - gap * (GRID_COLS - 1) as f32) / GRID_COLS as f32).max(40.0);
                let cell_h = GRID_CELL_H_DIP * s;
                let x = area.x + col as f32 * (cell_w + gap);
                let y = area.y + row as f32 * (cell_h + gap) - self.scroll_y;
                Some(UiRect::new(x, y, cell_w, cell_h))
            }
            EffectiveStackView::List => {
                if idx >= self.entries.len() {
                    return None;
                }
                let row_h = LIST_ROW_H_DIP * s;
                let y = area.y + idx as f32 * row_h - self.scroll_y;
                Some(UiRect::new(area.x, y, area.w - 6.0 * s, row_h - 2.0 * s))
            }
        }
    }

    fn fan_overflow_rect_px(&self) -> Option<UiRect> {
        if !self.has_fan_overflow() {
            return None;
        }
        let s = self.scale;
        let area = self.content_rect_px();
        Some(UiRect::new(area.x, area.y, area.w, LIST_ROW_H_DIP * s))
    }

    fn max_scroll_px(&self) -> f32 {
        let s = self.scale;
        let area = self.content_rect_px();
        let total_h = match self.effective_view() {
            EffectiveStackView::Fan => 0.0,
            EffectiveStackView::Grid => {
                let rows = self.entries.len().div_ceil(GRID_COLS);
                if rows == 0 {
                    0.0
                } else {
                    rows as f32 * (GRID_CELL_H_DIP * s)
                        + rows.saturating_sub(1) as f32 * (GRID_GAP_DIP * s)
                }
            }
            EffectiveStackView::List => self.entries.len() as f32 * (LIST_ROW_H_DIP * s),
        };
        (total_h - area.h).max(0.0)
    }

    fn clamp_scroll(&mut self) {
        let max_s = self.max_scroll_px();
        self.scroll_y = self.scroll_y.clamp(0.0, max_s);
    }

    fn ensure_item_visible(&mut self, idx: usize) {
        let Some(rect) = self.item_rect_px(idx) else {
            return;
        };
        let area = self.content_rect_px();
        if rect.y < area.y {
            self.scroll_y = (self.scroll_y - (area.y - rect.y)).max(0.0);
        } else if rect.bottom() > area.bottom() {
            self.scroll_y += rect.bottom() - area.bottom();
        }
        self.clamp_scroll();
    }

    fn hit_control(&self, lx: f32, ly: f32) -> Option<StackControl> {
        if self.show_header() {
            let (back, fwd, v_fan, v_grid, v_list) = self.header_controls_px();
            if back.contains(lx, ly) {
                return Some(StackControl::Back);
            }
            if fwd.contains(lx, ly) {
                return Some(StackControl::Forward);
            }
            if v_fan.contains(lx, ly) {
                return Some(StackControl::ViewFan);
            }
            if v_grid.contains(lx, ly) {
                return Some(StackControl::ViewGrid);
            }
            if v_list.contains(lx, ly) {
                return Some(StackControl::ViewList);
            }
        }

        let footer = self.footer_button_px();
        if footer.contains(lx, ly) {
            return Some(if self.exists {
                StackControl::OpenInFinder
            } else {
                StackControl::RemoveStack
            });
        }

        let area = self.content_rect_px();
        if area.contains(lx, ly) && self.exists {
            if let Some(more_r) = self.fan_overflow_rect_px()
                && more_r.contains(lx, ly)
            {
                return Some(StackControl::MoreInFinder);
            }
            let count = match self.effective_view() {
                EffectiveStackView::Fan => self.fan_visible_count(),
                EffectiveStackView::Grid | EffectiveStackView::List => self.entries.len(),
            };
            for idx in 0..count {
                if let Some(r) = self.item_rect_px(idx)
                    && r.contains(lx, ly)
                {
                    return Some(StackControl::Item(idx));
                }
            }
        }
        None
    }

    fn control_rect(&self, ctrl: StackControl) -> Option<UiRect> {
        let (back, fwd, v_fan, v_grid, v_list) = self.header_controls_px();
        match ctrl {
            StackControl::Back => self.show_header().then_some(back),
            StackControl::Forward => self.show_header().then_some(fwd),
            StackControl::ViewFan => self.show_header().then_some(v_fan),
            StackControl::ViewGrid => self.show_header().then_some(v_grid),
            StackControl::ViewList => self.show_header().then_some(v_list),
            StackControl::Item(idx) => self.item_rect_px(idx),
            StackControl::MoreInFinder => self.fan_overflow_rect_px(),
            StackControl::OpenInFinder | StackControl::RemoveStack => Some(self.footer_button_px()),
        }
    }

    fn tab_order(&self) -> Vec<StackControl> {
        let mut order = Vec::new();
        if self.show_header() {
            if self.nav.can_go_back() {
                order.push(StackControl::Back);
            }
            if self.nav.can_go_forward() {
                order.push(StackControl::Forward);
            }
            order.push(StackControl::ViewFan);
            order.push(StackControl::ViewGrid);
            order.push(StackControl::ViewList);
        }
        if self.exists && !self.entries.is_empty() {
            order.push(StackControl::Item(0));
        }
        if self.has_fan_overflow() {
            order.push(StackControl::MoreInFinder);
        }
        order.push(if self.exists {
            StackControl::OpenInFinder
        } else {
            StackControl::RemoveStack
        });
        order
    }

    fn reload_current_folder(&mut self, restored_scroll: f32) {
        let path = PathBuf::from(self.nav.current_path());
        let listing = list_stack_directory(&path, self.stack.sort_by);
        self.exists = listing.exists;
        self.entries = listing.entries;
        self.scroll_y = restored_scroll;
        self.clamp_scroll();
        self.pressed = None;
        self.focused = None;
        self.lens_alpha.set_target(0.0);
        self.lens_initialized = false;
        self.enqueue_visible_icons();
    }

    fn enqueue_visible_icons(&mut self) {
        self.icon_gen = self.icon_gen.wrapping_add(1).max(1);
        self.icons.clear();
        let Some(ref worker) = self.icon_worker else {
            return;
        };
        let icon_px = match self.effective_view() {
            EffectiveStackView::Grid => (52.0 * self.scale).round().clamp(48.0, 96.0) as u32,
            EffectiveStackView::Fan => (32.0 * self.scale).round().clamp(32.0, 64.0) as u32,
            EffectiveStackView::List => (24.0 * self.scale).round().clamp(24.0, 48.0) as u32,
        };
        // Cap initial background queue to first 48 visible items to stay snappy and light on RAM.
        for entry in self.entries.iter().take(48) {
            if entry.is_dir {
                continue;
            }
            worker.enqueue(StackIconJob {
                generation: self.icon_gen,
                path: entry.path.clone(),
                is_dir: false,
                size: icon_px,
            });
        }
    }

    fn set_view_mode(&mut self, mode: StackViewMode) -> PanelAction {
        if self.stack.view_mode == mode {
            return PanelAction::None;
        }
        self.stack.view_mode = mode;
        self.scroll_y = 0.0;
        self.clamp_scroll();
        self.pressed = None;
        self.lens_initialized = false;
        if let Some(cb) = self.on_view_mode_changed {
            cb(mode);
        }
        self.enqueue_visible_icons();
        PanelAction::Redraw
    }

    fn activate_control(&mut self, ctrl: StackControl) -> PanelAction {
        match ctrl {
            StackControl::Back => {
                if let Some(scroll) = self.nav.go_back(self.scroll_y) {
                    self.reload_current_folder(scroll);
                    PanelAction::Redraw
                } else {
                    PanelAction::None
                }
            }
            StackControl::Forward => {
                if let Some(scroll) = self.nav.go_forward(self.scroll_y) {
                    self.reload_current_folder(scroll);
                    PanelAction::Redraw
                } else {
                    PanelAction::None
                }
            }
            StackControl::ViewFan => self.set_view_mode(StackViewMode::Fan),
            StackControl::ViewGrid => self.set_view_mode(StackViewMode::Grid),
            StackControl::ViewList => self.set_view_mode(StackViewMode::List),
            StackControl::Item(idx) => {
                let Some(entry) = self.entries.get(idx).cloned() else {
                    return PanelAction::None;
                };
                if entry.is_dir {
                    self.nav.navigate_to(entry.path, entry.name, self.scroll_y);
                    self.reload_current_folder(0.0);
                    PanelAction::Redraw
                } else {
                    PanelAction::Close(PanelOutcome::LaunchApp(entry.path))
                }
            }
            StackControl::MoreInFinder | StackControl::OpenInFinder => {
                PanelAction::Close(PanelOutcome::OpenFinderFolder(
                    self.nav.current_path().to_string(),
                ))
            }
            StackControl::RemoveStack => {
                PanelAction::Close(PanelOutcome::RemoveStack(self.stack.id.clone()))
            }
        }
    }

    fn update_lens_target(&mut self) {
        let active_item = match self.hover_pt.and_then(|(x, y)| self.hit_control(x, y)) {
            Some(ctrl @ (StackControl::Item(_) | StackControl::MoreInFinder)) => Some(ctrl),
            _ => match self.focused {
                Some(ctrl @ (StackControl::Item(_) | StackControl::MoreInFinder))
                    if self.keyboard_focus_visible =>
                {
                    Some(ctrl)
                }
                _ => None,
            },
        };
        if let Some(ctrl) = active_item
            && let Some(r) = self.control_rect(ctrl)
        {
            let area = self.content_rect_px();
            if r.bottom() > area.y && r.y < area.bottom() {
                if !self.lens_initialized {
                    self.lens_x = Spring1D::new(r.x);
                    self.lens_y = Spring1D::new(r.y);
                    self.lens_w = Spring1D::new(r.w);
                    self.lens_h = Spring1D::new(r.h);
                    self.lens_initialized = true;
                } else {
                    self.lens_x.set_target(r.x);
                    self.lens_y.set_target(r.y);
                    self.lens_w.set_target(r.w);
                    self.lens_h.set_target(r.h);
                }
                self.lens_alpha.set_target(1.0);
                return;
            }
        }
        self.lens_alpha.set_target(0.0);
    }

    fn draw_nav_chevron(
        c: &mut PanelCanvas<'_>,
        r: UiRect,
        right_pointing: bool,
        rgb: (u8, u8, u8),
        alpha: f32,
    ) {
        let s = c.scale;
        let cx = r.cx();
        let cy = r.cy();
        let arm = 3.4 * s;
        let steps = (arm * 3.0).ceil().max(6.0) as i32;
        let dir = if right_pointing { 1.0 } else { -1.0 };
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let dx = dir * (-arm * 0.45 + arm * t);
            let dy = arm * (1.0 - t);
            c.fill_circle(cx + dx, cy - dy, 0.9 * s, rgb, alpha);
            c.fill_circle(cx + dx, cy + dy, 0.9 * s, rgb, alpha);
        }
    }

    fn draw_view_glyph(
        c: &mut PanelCanvas<'_>,
        r: UiRect,
        mode: EffectiveStackView,
        rgb: (u8, u8, u8),
        alpha: f32,
    ) {
        use mako_ui::cupertino as set;
        let icon = match mode {
            EffectiveStackView::Fan => set::SQUARE_STACK_3D_UP,
            EffectiveStackView::Grid => set::SQUARE_GRID_2X2,
            EffectiveStackView::List => set::LIST_BULLET,
        };
        c.draw_symbol(icon, r.cx(), r.cy(), 14.0 * c.scale, rgb, alpha);
    }

    fn draw_focus_ring(c: &mut PanelCanvas<'_>, r: UiRect, radius: f32) {
        let s = c.scale;
        let accent = c.accent_rgb();
        // Crisp 2 DIP inset accent ring (legible on both light and dark Liquid Glass).
        let outer = UiRect::new(r.x + 0.5 * s, r.y + 0.5 * s, (r.w - s).max(1.0), (r.h - s).max(1.0));
        c.fill_rounded_rect(
            UiRect::new(outer.x, outer.y, outer.w, 1.8 * s),
            radius.min(1.8 * s),
            accent,
            0.85,
        );
        c.fill_rounded_rect(
            UiRect::new(outer.x, outer.bottom() - 1.8 * s, outer.w, 1.8 * s),
            radius.min(1.8 * s),
            accent,
            0.85,
        );
        c.fill_rounded_rect(
            UiRect::new(outer.x, outer.y, 1.8 * s, outer.h),
            radius.min(1.8 * s),
            accent,
            0.85,
        );
        c.fill_rounded_rect(
            UiRect::new(outer.right() - 1.8 * s, outer.y, 1.8 * s, outer.h),
            radius.min(1.8 * s),
            accent,
            0.85,
        );
    }

    fn draw_header(&self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = self.scale;
        let (back, fwd, v_fan, v_grid, v_list) = self.header_controls_px();
        let active_view = self.effective_view();

        let nav_buttons = [
            (StackControl::Back, back, false, self.nav.can_go_back()),
            (StackControl::Forward, fwd, true, self.nav.can_go_forward()),
        ];
        for (ctrl, r, right, enabled) in nav_buttons {
            let hovered = enabled && c.over(hover_pt, r);
            let is_pressed = enabled && self.pressed == Some(ctrl);
            let is_focused = enabled && self.keyboard_focus_visible && self.focused == Some(ctrl);
            if is_pressed {
                c.fill_rounded_rect(r, 7.0 * s, c.hover_rgb(), c.hover_alpha() * 1.65);
            } else if hovered {
                c.fill_rounded_rect(r, 7.0 * s, c.hover_rgb(), c.hover_alpha());
            }
            Self::draw_nav_chevron(c, r, right, c.text_rgb(), if enabled { 0.92 } else { 0.28 });
            if is_focused {
                Self::draw_focus_ring(c, r, 7.0 * s);
            }
        }

        // View mode switcher pill on the right.
        let pill_bg = UiRect::new(
            v_fan.x - 2.0 * s,
            v_fan.y - 2.0 * s,
            (v_list.right() - v_fan.x) + 4.0 * s,
            v_fan.h + 4.0 * s,
        );
        c.fill_rounded_rect(
            pill_bg,
            8.0 * s,
            c.hover_rgb(),
            if c.dark { 0.10 } else { 0.06 },
        );
        let segs = [
            (StackControl::ViewFan, v_fan, EffectiveStackView::Fan),
            (StackControl::ViewGrid, v_grid, EffectiveStackView::Grid),
            (StackControl::ViewList, v_list, EffectiveStackView::List),
        ];
        for (ctrl, r, mode) in segs {
            let hovered = c.over(hover_pt, r);
            let selected = active_view == mode;
            let is_pressed = self.pressed == Some(ctrl);
            let is_focused = self.keyboard_focus_visible && self.focused == Some(ctrl);
            if selected {
                c.fill_rounded_rect(
                    r,
                    6.5 * s,
                    (255, 255, 255),
                    if c.dark { 0.22 } else { 0.82 },
                );
            } else if is_pressed {
                c.fill_rounded_rect(r, 6.5 * s, c.hover_rgb(), c.hover_alpha() * 1.5);
            } else if hovered {
                c.fill_rounded_rect(r, 6.5 * s, c.hover_rgb(), c.hover_alpha());
            }
            let glyph_rgb = if selected {
                c.text_rgb()
            } else {
                c.muted_rgb()
            };
            Self::draw_view_glyph(c, r, mode, glyph_rgb, if selected { 0.96 } else { 0.80 });
            if is_focused {
                Self::draw_focus_ring(c, r, 6.5 * s);
            }
        }

        // Title + subtle item count centered between nav buttons and view switcher.
        let title_x = fwd.right() + 8.0 * s;
        let title_w = (pill_bg.x - title_x - 8.0 * s).max(20.0);
        let strings = ui_strings(self.lang);
        let count_str = if !self.exists {
            String::new()
        } else if self.entries.len() == 1 {
            strings.stack_item_count_one.to_string()
        } else {
            fill(strings.stack_item_count_many, &[&self.entries.len()])
        };
        let heading = if count_str.is_empty() {
            self.nav.current_title().to_string()
        } else {
            format!("{} · {count_str}", self.nav.current_title())
        };
        c.draw_text(
            &heading,
            UiRect::new(title_x, 0.0, title_w, HEADER_H_DIP * s),
            FontRole::Semibold,
            TextAlign::Left,
            c.text_rgb(),
            0.96,
        );

        // Hairline divider below header.
        c.fill_rounded_rect(
            UiRect::new(PAD_DIP * s, HEADER_H_DIP * s - 1.0, (self.panel_w_dip - PAD_DIP * 2.0) * s, 1.0),
            0.0,
            c.hover_rgb(),
            if c.dark { 0.14 } else { 0.08 },
        );
    }

    fn draw_empty_or_missing(&self, c: &mut PanelCanvas<'_>) {
        let s = self.scale;
        let area = self.content_rect_px();
        let strings = ui_strings(self.lang);
        let icon_side = (44.0 * s).round();
        let icon_r = UiRect::new(
            area.cx() - icon_side * 0.5,
            area.cy() - 42.0 * s,
            icon_side,
            icon_side,
        );
        c.draw_bitmap_rounded(&self.folder_icon, icon_r, 8.0 * s);
        let (title, hint) = if self.exists {
            (strings.stack_empty, strings.stack_empty_hint)
        } else {
            (strings.stack_missing, strings.stack_missing_hint)
        };
        c.draw_text(
            title,
            UiRect::new(area.x + 8.0 * s, icon_r.bottom() + 8.0 * s, area.w - 16.0 * s, 20.0 * s),
            FontRole::Semibold,
            TextAlign::Center,
            c.text_rgb(),
            0.92,
        );
        c.draw_text(
            hint,
            UiRect::new(area.x + 8.0 * s, icon_r.bottom() + 28.0 * s, area.w - 16.0 * s, 18.0 * s),
            FontRole::Small,
            TextAlign::Center,
            c.muted_rgb(),
            0.85,
        );
    }

    fn draw_scrollbar(&self, c: &mut PanelCanvas<'_>, area: UiRect) {
        c.draw_overlay_scrollbar(area, self.scroll_y, self.max_scroll_px(), 0.90);
    }

    fn draw_gliding_lens(&self, c: &mut PanelCanvas<'_>) {
        let a = self.lens_alpha.value.clamp(0.0, 1.0);
        if a <= 0.01 {
            return;
        }
        let s = self.scale;
        let r = UiRect::new(
            self.lens_x.value,
            self.lens_y.value,
            self.lens_w.value,
            self.lens_h.value,
        );
        let radius = match self.effective_view() {
            EffectiveStackView::Grid => 11.0 * s,
            EffectiveStackView::Fan | EffectiveStackView::List => 9.0 * s,
        };
        let is_pressed = matches!(
            self.pressed,
            Some(StackControl::Item(_) | StackControl::MoreInFinder)
        );
        let base_a = if is_pressed {
            c.hover_alpha() * 1.65
        } else {
            c.hover_alpha() * 1.15
        };
        c.fill_rounded_rect(r, radius, c.hover_rgb(), base_a * a);
        // Subtle top specular meniscus highlight inside the gliding lens.
        c.fill_rounded_rect(
            UiRect::new(r.x + 6.0 * s, r.y + 0.5 * s, (r.w - 12.0 * s).max(1.0), 1.0 * s),
            0.5 * s,
            (255, 255, 255),
            (if c.dark { 0.16 } else { 0.38 }) * a,
        );
    }

    fn draw_item_icon(&self, c: &mut PanelCanvas<'_>, entry: &StackEntry, rect: UiRect, radius: f32) {
        if entry.is_dir {
            c.draw_bitmap_rounded(&self.folder_icon, rect, radius);
        } else if let Some(bmp) = self.icons.get(&entry.path) {
            c.draw_bitmap_rounded(bmp, rect, radius);
        } else {
            // Crisp instant document card placeholder until the COM STA icon thread wakes us.
            let s = self.scale;
            c.fill_rounded_rect(
                rect,
                radius.max(5.0 * s),
                if c.dark { (225, 232, 245) } else { (255, 255, 255) },
                if c.dark { 0.18 } else { 0.78 },
            );
            let ext_badge = if entry.extension.is_empty() {
                "•".to_string()
            } else {
                entry.extension.chars().take(4).collect::<String>().to_ascii_uppercase()
            };
            c.draw_text(
                &ext_badge,
                rect,
                FontRole::Small,
                TextAlign::Center,
                c.muted_rgb(),
                0.85,
            );
        }
    }

    fn draw_items(&self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = self.scale;
        let area = self.content_rect_px();
        let view = self.effective_view();
        let strings = ui_strings(self.lang);

        c.clipped(area, |c| {
            self.draw_gliding_lens(c);

            // Optional "+N more in Finder" row at top of Fan view.
            if let Some(more_r) = self.fan_overflow_rect_px() {
                let _ = c.over(hover_pt, more_r);
                let extra = self.entries.len().saturating_sub(StackViewMode::FAN_MAX_ITEMS);
                let label = fill(strings.stack_more_in_finder, &[&extra]);
                c.draw_text(
                    &label,
                    UiRect::new(more_r.x + 10.0 * s, more_r.y, more_r.w - 28.0 * s, more_r.h),
                    FontRole::Semibold,
                    TextAlign::Left,
                    c.accent_rgb(),
                    0.96,
                );
                Self::draw_nav_chevron(
                    c,
                    UiRect::new(more_r.right() - 22.0 * s, more_r.y, 18.0 * s, more_r.h),
                    true,
                    c.accent_rgb(),
                    0.90,
                );
                if self.keyboard_focus_visible && self.focused == Some(StackControl::MoreInFinder) {
                    Self::draw_focus_ring(c, more_r, 9.0 * s);
                }
            }

            let count = match view {
                EffectiveStackView::Fan => self.fan_visible_count(),
                EffectiveStackView::Grid | EffectiveStackView::List => self.entries.len(),
            };

            for idx in 0..count {
                let Some(r) = self.item_rect_px(idx) else {
                    continue;
                };
                if r.bottom() < area.y - 2.0 || r.y > area.bottom() + 2.0 {
                    continue;
                }
                let _ = c.over(hover_pt, r);
                let entry = &self.entries[idx];
                let is_focused =
                    self.keyboard_focus_visible && self.focused == Some(StackControl::Item(idx));

                match view {
                    EffectiveStackView::Grid => {
                        let icon_side = (50.0 * s).round();
                        let icon_r = UiRect::new(
                            r.cx() - icon_side * 0.5,
                            r.y + 8.0 * s,
                            icon_side,
                            icon_side,
                        );
                        self.draw_item_icon(c, entry, icon_r, 8.0 * s);
                        c.draw_text(
                            &entry.name,
                            UiRect::new(
                                r.x + 4.0 * s,
                                icon_r.bottom() + 5.0 * s,
                                (r.w - 8.0 * s).max(12.0),
                                24.0 * s,
                            ),
                            FontRole::Small,
                            TextAlign::Center,
                            c.text_rgb(),
                            0.95,
                        );
                        if is_focused {
                            Self::draw_focus_ring(c, r, 11.0 * s);
                        }
                    }
                    EffectiveStackView::Fan | EffectiveStackView::List => {
                        let icon_side = if view == EffectiveStackView::Fan {
                            (30.0 * s).round()
                        } else {
                            (22.0 * s).round()
                        };
                        let icon_r = UiRect::new(
                            r.x + 8.0 * s,
                            r.cy() - icon_side * 0.5,
                            icon_side,
                            icon_side,
                        );
                        self.draw_item_icon(c, entry, icon_r, 5.0 * s);

                        let right_w = if entry.is_dir { 22.0 * s } else { 58.0 * s };
                        let text_x = icon_r.right() + 9.0 * s;
                        let text_w = (r.right() - text_x - right_w - 6.0 * s).max(20.0);
                        c.draw_text(
                            &entry.name,
                            UiRect::new(text_x, r.y, text_w, r.h),
                            FontRole::Regular,
                            TextAlign::Left,
                            c.text_rgb(),
                            0.96,
                        );
                        if entry.is_dir {
                            Self::draw_nav_chevron(
                                c,
                                UiRect::new(r.right() - 22.0 * s, r.y, 18.0 * s, r.h),
                                true,
                                c.muted_rgb(),
                                0.78,
                            );
                        } else {
                            let sz = format_stack_file_size(entry.size_bytes);
                            c.draw_text(
                                &sz,
                                UiRect::new(r.right() - right_w - 6.0 * s, r.y, right_w, r.h),
                                FontRole::Small,
                                TextAlign::Right,
                                c.muted_rgb(),
                                0.76,
                            );
                        }
                        if is_focused {
                            Self::draw_focus_ring(c, r, 9.0 * s);
                        }
                    }
                }
            }

            self.draw_scrollbar(c, area);
        });
    }

    fn draw_footer(&self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = self.scale;
        let btn = self.footer_button_px();
        let ctrl = if self.exists {
            StackControl::OpenInFinder
        } else {
            StackControl::RemoveStack
        };
        let hovered = c.over(hover_pt, btn);
        let is_pressed = self.pressed == Some(ctrl);
        let is_focused = self.keyboard_focus_visible && self.focused == Some(ctrl);

        // Hairline divider above footer.
        c.fill_rounded_rect(
            UiRect::new(
                PAD_DIP * s,
                self.panel_h_dip * s - FOOTER_H_DIP * s,
                (self.panel_w_dip - PAD_DIP * 2.0) * s,
                1.0,
            ),
            0.0,
            c.hover_rgb(),
            if c.dark { 0.14 } else { 0.08 },
        );

        let (bg_rgb, bg_a) = if !self.exists {
            let red = c.destructive_rgb();
            let a = if is_pressed {
                0.28
            } else if hovered {
                0.20
            } else {
                0.12
            };
            (red, a)
        } else {
            let a = if is_pressed {
                c.hover_alpha() * 1.75
            } else if hovered {
                c.hover_alpha() * 1.15
            } else {
                if c.dark { 0.06 } else { 0.045 }
            };
            (c.hover_rgb(), a)
        };
        c.fill_rounded_rect(btn, 9.0 * s, bg_rgb, bg_a);

        let strings = ui_strings(self.lang);
        let label = if self.exists {
            strings.stack_open_in_finder
        } else {
            strings.stack_remove_from_dock
        };
        let label_rgb = if self.exists {
            c.text_rgb()
        } else {
            c.destructive_rgb()
        };
        c.draw_text(
            label,
            btn,
            FontRole::Semibold,
            TextAlign::Center,
            label_rgb,
            0.96,
        );
        if is_focused {
            Self::draw_focus_ring(c, btn, 9.0 * s);
        }
    }
}

fn compute_panel_size_dip(
    view: EffectiveStackView,
    exists: bool,
    item_count: usize,
) -> (f32, f32) {
    if !exists || item_count == 0 {
        return (336.0, HEADER_H_DIP + 150.0 + FOOTER_H_DIP);
    }
    match view {
        EffectiveStackView::Fan => {
            let shown = item_count.min(StackViewMode::FAN_MAX_ITEMS);
            let more_h = if item_count > StackViewMode::FAN_MAX_ITEMS {
                LIST_ROW_H_DIP + 4.0
            } else {
                0.0
            };
            let h = PAD_DIP + more_h + shown as f32 * FAN_ROW_H_DIP + FOOTER_H_DIP + 6.0;
            (324.0, h.clamp(160.0, 448.0))
        }
        EffectiveStackView::Grid => {
            let rows = item_count.div_ceil(GRID_COLS).clamp(1, GRID_MAX_VISIBLE_ROWS);
            let grid_w = PAD_DIP * 2.0
                + GRID_COLS as f32 * GRID_CELL_W_DIP
                + (GRID_COLS - 1) as f32 * GRID_GAP_DIP;
            let grid_h = rows as f32 * GRID_CELL_H_DIP
                + rows.saturating_sub(1) as f32 * GRID_GAP_DIP;
            (grid_w, HEADER_H_DIP + grid_h + FOOTER_H_DIP + 10.0)
        }
        EffectiveStackView::List => {
            let rows = item_count.clamp(1, LIST_MAX_VISIBLE_ROWS);
            let list_h = rows as f32 * LIST_ROW_H_DIP;
            (364.0, HEADER_H_DIP + list_h + FOOTER_H_DIP + 8.0)
        }
    }
}

impl GlassPanelController for StackPanel<'_> {
    fn size_dip(&self) -> (f32, f32) {
        (self.panel_w_dip, self.panel_h_dip)
    }

    fn corner_radius_dip(&self) -> f32 {
        18.0
    }

    fn supports_scrub(&self) -> bool {
        false
    }

    fn morphs_open(&self) -> bool {
        true
    }

    fn on_open(&mut self, animated: bool, _card: (i32, i32)) {
        self.closing = false;
        if animated {
            self.morph = Spring1D::new(0.08);
            self.morph.set_target(1.0);
        } else {
            self.morph = Spring1D::new(1.0);
        }
    }

    fn on_close(&mut self) -> Option<f32> {
        self.closing = true;
        self.morph.set_target(0.10);
        Some(STACK_CLOSE_DURATION)
    }

    fn glass_body(&self) -> Option<GlassTile> {
        let t = self.morph.value.clamp(0.05, 1.05);
        if !self.closing && (t - 1.0).abs() < STACK_OPEN_SETTLE_EPS && self.morph.velocity.abs() < 0.02 {
            return None;
        }
        let w = self.panel_w_dip * self.scale;
        let h = self.panel_h_dip * self.scale;
        // Phase-lag width slightly behind height so the Liquid Glass droplet rises vertically
        // out of the Dock icon before unfurling horizontally.
        let ht = t.clamp(0.18, 1.04);
        let wt = (0.36 + 0.64 * ((t - 0.12) / 0.88).clamp(0.0, 1.05)).clamp(0.24, 1.03);
        let cur_w = (w * wt).max(36.0 * self.scale);
        let cur_h = (h * ht).max(36.0 * self.scale);
        let radius = (self.corner_radius_dip() * self.scale).min(cur_w * 0.5).min(cur_h * 0.5);
        Some(GlassTile {
            center: [w * 0.5, h - cur_h * 0.5],
            half_size: [cur_w * 0.5, cur_h * 0.5],
            radius,
            lift: 0.0,
        })
    }

    fn wake_with(&mut self, wake: PanelWake) {
        self.icon_worker = Some(StackIconWorker::start(wake));
        self.enqueue_visible_icons();
    }

    fn on_wake(&mut self) -> bool {
        let Some(ref worker) = self.icon_worker else {
            return false;
        };
        let mut changed = false;
        while let Ok((job_gen, path, bmp)) = worker.rx.try_recv() {
            if job_gen == self.icon_gen && bmp.is_valid() {
                self.icons.insert(path, bmp);
                changed = true;
            }
        }
        changed
    }

    fn on_hover(&mut self, pt: Option<(f32, f32)>) {
        self.hover_pt = pt;
        if pt.is_some() {
            self.keyboard_focus_visible = false;
        }
        self.update_lens_target();
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        self.keyboard_focus_visible = false;
        let hit = self.hit_control(lx, ly);
        // Reject pressing disabled Back/Forward buttons.
        match hit {
            Some(StackControl::Back) if !self.nav.can_go_back() => {
                self.pressed = None;
                return PanelAction::None;
            }
            Some(StackControl::Forward) if !self.nav.can_go_forward() => {
                self.pressed = None;
                return PanelAction::None;
            }
            _ => {}
        }
        self.pressed = hit;
        if hit.is_some() {
            PanelAction::Redraw
        } else {
            PanelAction::None
        }
    }

    fn on_release(&mut self, lx: f32, ly: f32) -> PanelAction {
        let Some(pressed) = self.pressed.take() else {
            return PanelAction::None;
        };
        if self.hit_control(lx, ly) == Some(pressed) {
            self.activate_control(pressed)
        } else {
            PanelAction::Redraw
        }
    }

    fn on_right_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        let f = with_language(self.lang, finder_strings);
        let u = ui_strings(self.lang);
        if let Some(StackControl::Item(idx)) = self.hit_control(lx, ly)
            && let Some(entry) = self.entries.get(idx)
        {
            self.context_target = Some(StackContextTarget::Item {
                idx,
                path: entry.path.clone(),
                is_dir: entry.is_dir,
            });
            return PanelAction::ContextMenu {
                x: lx,
                y: ly,
                entries: vec![
                    menu_item(CTX_OPEN, f.open, GlassMenuIcon::Open, false),
                    menu_item(
                        CTX_OPEN_IN_FINDER,
                        u.stack_open_in_finder,
                        GlassMenuIcon::Folder,
                        false,
                    ),
                    GlassMenuEntry::Separator,
                    menu_item(CTX_COPY_PATH, f.copy_path, GlassMenuIcon::Copy, false),
                    menu_item(
                        CTX_REVEAL_EXPLORER,
                        f.reveal_in_explorer,
                        GlassMenuIcon::Reveal,
                        false,
                    ),
                ],
            };
        }
        self.context_target = Some(StackContextTarget::Background);
        PanelAction::ContextMenu {
            x: lx,
            y: ly,
            entries: vec![
                menu_item(
                    CTX_OPEN_IN_FINDER,
                    u.stack_open_in_finder,
                    GlassMenuIcon::Folder,
                    false,
                ),
                GlassMenuEntry::Separator,
                menu_item(
                    CTX_REMOVE_STACK,
                    u.stack_remove_from_dock,
                    GlassMenuIcon::Unpin,
                    true,
                ),
            ],
        }
    }

    fn on_context_menu(&mut self, id: u32) -> PanelAction {
        let Some(target) = self.context_target.take() else {
            return PanelAction::None;
        };
        match (target, id) {
            (StackContextTarget::Item { idx, .. }, CTX_OPEN) => {
                self.activate_control(StackControl::Item(idx))
            }
            (StackContextTarget::Item { path, is_dir: true, .. }, CTX_OPEN_IN_FINDER) => {
                PanelAction::Close(PanelOutcome::OpenFinderFolder(path))
            }
            (StackContextTarget::Item { is_dir: false, .. } | StackContextTarget::Background, CTX_OPEN_IN_FINDER) => {
                PanelAction::Close(PanelOutcome::OpenFinderFolder(
                    self.nav.current_path().to_string(),
                ))
            }
            (StackContextTarget::Item { path, .. }, CTX_COPY_PATH) => {
                if !cfg!(test) {
                    copy_text_to_clipboard(&path);
                }
                PanelAction::None
            }
            (StackContextTarget::Item { path, .. }, CTX_REVEAL_EXPLORER) => {
                reveal_path_in_explorer(Path::new(&path));
                PanelAction::Close(PanelOutcome::Closed)
            }
            (StackContextTarget::Background, CTX_REMOVE_STACK) => {
                PanelAction::Close(PanelOutcome::RemoveStack(self.stack.id.clone()))
            }
            _ => PanelAction::None,
        }
    }

    fn on_wheel(&mut self, delta_lines: f32) -> bool {
        let max_s = self.max_scroll_px();
        if max_s <= 0.5 {
            return false;
        }
        let step = match self.effective_view() {
            EffectiveStackView::Grid => 34.0 * self.scale,
            EffectiveStackView::List => 28.0 * self.scale,
            EffectiveStackView::Fan => return false,
        };
        let prev = self.scroll_y;
        self.scroll_y = (self.scroll_y - delta_lines * step).clamp(0.0, max_s);
        if (self.scroll_y - prev).abs() > 0.1 {
            self.update_lens_target();
            true
        } else {
            false
        }
    }

    fn on_navigate_history(&mut self, delta: i32) -> PanelAction {
        if delta < 0 {
            self.activate_control(StackControl::Back)
        } else if delta > 0 {
            self.activate_control(StackControl::Forward)
        } else {
            PanelAction::None
        }
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 {
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if vk == VK_BACK.0 {
            return self.activate_control(StackControl::Back);
        }
        if vk == VK_TAB.0 {
            let shift = unsafe {
                windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(VK_SHIFT.0 as i32) < 0
            };
            let order = self.tab_order();
            if order.is_empty() {
                return PanelAction::None;
            }
            let next = match self.focused.and_then(|f| {
                order.iter().position(|&c| {
                    c == f || (matches!(f, StackControl::Item(_)) && matches!(c, StackControl::Item(_)))
                })
            }) {
                Some(idx) => {
                    if shift {
                        if idx == 0 { order.len() - 1 } else { idx - 1 }
                    } else {
                        (idx + 1) % order.len()
                    }
                }
                None => 0,
            };
            self.focused = Some(order[next]);
            self.keyboard_focus_visible = true;
            if let Some(StackControl::Item(i)) = self.focused {
                self.ensure_item_visible(i);
            }
            self.update_lens_target();
            return PanelAction::Redraw;
        }
        if vk == VK_RETURN.0 || vk == VK_SPACE.0 {
            if let Some(ctrl) = self.focused {
                return self.activate_control(ctrl);
            }
            return PanelAction::None;
        }

        let count = match self.effective_view() {
            EffectiveStackView::Fan => self.fan_visible_count(),
            EffectiveStackView::Grid | EffectiveStackView::List => self.entries.len(),
        };
        if !self.exists || count == 0 {
            return PanelAction::None;
        }

        let view = self.effective_view();
        let cur = match self.focused {
            Some(StackControl::Item(i)) => i.min(count - 1),
            _ => 0,
        };
        let next_idx = match vk {
            v if v == VK_HOME.0 => Some(0),
            v if v == VK_END.0 => Some(count - 1),
            v if v == VK_PRIOR.0 => {
                let page = if view == EffectiveStackView::Grid {
                    GRID_COLS * GRID_MAX_VISIBLE_ROWS
                } else {
                    LIST_MAX_VISIBLE_ROWS
                };
                Some(cur.saturating_sub(page))
            }
            v if v == VK_NEXT.0 => {
                let page = if view == EffectiveStackView::Grid {
                    GRID_COLS * GRID_MAX_VISIBLE_ROWS
                } else {
                    LIST_MAX_VISIBLE_ROWS
                };
                Some((cur + page).min(count - 1))
            }
            v if v == VK_LEFT.0 => match view {
                EffectiveStackView::Grid => Some(cur.saturating_sub(1)),
                EffectiveStackView::List | EffectiveStackView::Fan => {
                    return self.activate_control(StackControl::Back);
                }
            },
            v if v == VK_RIGHT.0 => match view {
                EffectiveStackView::Grid => Some((cur + 1).min(count - 1)),
                EffectiveStackView::List | EffectiveStackView::Fan => {
                    if self.entries.get(cur).is_some_and(|e| e.is_dir) {
                        return self.activate_control(StackControl::Item(cur));
                    }
                    None
                }
            },
            v if v == VK_UP.0 => match view {
                EffectiveStackView::Grid => Some(cur.saturating_sub(GRID_COLS)),
                EffectiveStackView::List => Some(cur.saturating_sub(1)),
                // Visual Fan rows are stacked bottom-to-top, so Up moves toward older (higher idx).
                EffectiveStackView::Fan => Some((cur + 1).min(count - 1)),
            },
            v if v == VK_DOWN.0 => match view {
                EffectiveStackView::Grid => Some((cur + GRID_COLS).min(count - 1)),
                EffectiveStackView::List => Some((cur + 1).min(count - 1)),
                EffectiveStackView::Fan => Some(cur.saturating_sub(1)),
            },
            _ => None,
        };

        if let Some(ni) = next_idx {
            self.focused = Some(StackControl::Item(ni));
            self.keyboard_focus_visible = true;
            self.ensure_item_visible(ni);
            self.update_lens_target();
            PanelAction::Redraw
        } else {
            PanelAction::None
        }
    }

    fn animate(&mut self, dt: f32) {
        let dt = dt.clamp(0.0, 0.05);
        self.morph.step(dt, MORPH_SPRING);
        if !self.closing
            && (self.morph.value - 1.0).abs() < STACK_OPEN_SETTLE_EPS
            && self.morph.velocity.abs() < 0.02
        {
            self.morph = Spring1D::new(1.0);
        }
        self.lens_x.step(dt, LENS_SPRING);
        self.lens_y.step(dt, LENS_SPRING);
        self.lens_w.step(dt, LENS_SPRING);
        self.lens_h.step(dt, LENS_SPRING);
        self.lens_alpha.step(dt, LENS_SPRING);
    }

    fn animate_dirty(&mut self, dt: f32) -> ContentDirty {
        let lens_was_moving = !self.lens_x.is_settled()
            || !self.lens_y.is_settled()
            || !self.lens_w.is_settled()
            || !self.lens_h.is_settled()
            || !self.lens_alpha.is_settled();
        self.animate(dt);
        if lens_was_moving {
            ContentDirty::Rect(self.content_rect_px())
        } else {
            ContentDirty::None
        }
    }

    fn is_animating(&self) -> bool {
        !self.morph.is_settled()
            || !self.lens_x.is_settled()
            || !self.lens_y.is_settled()
            || !self.lens_w.is_settled()
            || !self.lens_h.is_settled()
            || !self.lens_alpha.is_settled()
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        self.hover_pt = hover_pt;
        self.update_lens_target();
        if self.show_header() {
            self.draw_header(c, hover_pt);
        }
        if !self.exists || self.entries.is_empty() {
            self.draw_empty_or_missing(c);
        } else {
            self.draw_items(c, hover_pt);
        }
        self.draw_footer(c, hover_pt);
    }
}

/// Shows the interactive Liquid Glass Stack popover anchored cleanly above the Dock pill.
#[allow(clippy::too_many_arguments)]
pub fn show_stack_panel(
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    stack: PinnedStack,
    lang: Language,
    backdrop: GlassBackdropContext<'_>,
    on_view_mode_changed: &dyn Fn(StackViewMode),
) -> PanelOutcome {
    let mut panel = StackPanel::new(stack, lang, dpi_scale, Some(on_view_mode_changed));
    run_glass_panel(
        anchor,
        AnchorPlacement::Above,
        false,
        monitor_rect,
        theme,
        dpi_scale,
        backdrop,
        &[],
        None,
        &mut panel,
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::PanelFonts;

    fn sample_entries(n: usize) -> Vec<StackEntry> {
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let is_dir = i == 0;
            let name = if is_dir {
                "Subfolder".to_string()
            } else {
                format!("Document_{i}.pdf")
            };
            out.push(StackEntry {
                path: format!(r"C:\Dl\{name}"),
                extension: StackEntry::extension_from_name(&name, is_dir),
                name,
                is_dir,
                size_bytes: if is_dir { 0 } else { (i as u64 + 1) * 4096 },
                modified_unix: 1_700_000_000 + i as i64 * 60,
                created_unix: 1_700_000_000 + i as i64 * 60,
            });
        }
        out
    }

    fn render_panel_offscreen(panel: &mut StackPanel<'_>, dark: bool, hover: Option<(f32, f32)>) {
        let (dw, dh) = panel.size_dip();
        let w = (dw * panel.scale).round() as usize;
        let h = (dh * panel.scale).round() as usize;
        let mut buf = vec![0u32; w * h];
        let mut fonts = PanelFonts::new(panel.scale);
        let mut canvas = PanelCanvas {
            buf: &mut buf,
            w,
            h,
            ox: 0.0,
            oy: 0.0,
            scale: panel.scale,
            dark,
            fonts: &mut fonts,
            accent: (10, 132, 255),
            ink: 1.0,
            clip: None,
            hot: Vec::new(),
        };
        panel.draw(&mut canvas, hover);
        assert!(
            buf.iter().any(|&px| (px >> 24) > 32),
            "stack panel must paint visible pixels (dark={dark})"
        );
    }

    #[test]
    fn stack_panel_renders_all_views_empty_and_missing_across_themes_and_dpis() {
        for mode in [
            StackViewMode::Auto,
            StackViewMode::Fan,
            StackViewMode::Grid,
            StackViewMode::List,
        ] {
            for &scale in &[1.0_f32, 1.5, 2.0] {
                for &dark in &[false, true] {
                    let mut stack = PinnedStack::from_folder_path(r"C:\Dl").unwrap();
                    stack.view_mode = mode;
                    let mut panel = StackPanel::from_listing(
                        stack,
                        true,
                        sample_entries(14),
                        Language::EnUs,
                        scale,
                        None,
                    );
                    let hover = panel.item_rect_px(0).map(|r| (r.cx(), r.cy()));
                    render_panel_offscreen(&mut panel, dark, hover);
                }
            }
        }

        // Empty and missing folder states in Portuguese as well.
        for &exists in &[true, false] {
            let stack = PinnedStack::from_folder_path(r"C:\Missing").unwrap();
            let mut panel = StackPanel::from_listing(
                stack,
                exists,
                Vec::new(),
                Language::PtBr,
                1.5,
                None,
            );
            render_panel_offscreen(&mut panel, false, None);
            render_panel_offscreen(&mut panel, true, None);
        }
    }

    #[test]
    fn stack_panel_morph_and_hover_lens_settle_to_zero_idle() {
        let mut stack = PinnedStack::from_folder_path(r"C:\Dl").unwrap();
        stack.view_mode = StackViewMode::Grid;
        let mut panel = StackPanel::from_listing(
            stack,
            true,
            sample_entries(16),
            Language::EnUs,
            1.25,
            None,
        );
        panel.on_open(true, (400, 500));
        assert!(panel.is_animating());
        assert!(panel.glass_body().is_some());

        for _ in 0..240 {
            let _ = panel.animate_dirty(1.0 / 120.0);
            if !panel.is_animating() {
                break;
            }
        }
        assert!(!panel.is_animating(), "open morph must settle to 0% GPU/CPU idle");
        assert!(panel.glass_body().is_none(), "settled open card uses exact full bounds");

        // Hover over tile 1 wakes lens spring, then settles cleanly to idle.
        let tile = panel.item_rect_px(1).unwrap();
        panel.on_hover(Some((tile.cx(), tile.cy())));
        assert!(panel.is_animating());
        for _ in 0..240 {
            let _ = panel.animate_dirty(1.0 / 120.0);
            if !panel.is_animating() {
                break;
            }
        }
        assert!(!panel.is_animating(), "hover lens must settle cleanly to idle");
    }

    #[test]
    fn stack_panel_keyboard_press_cancel_and_back_forward_work() {
        let mut stack = PinnedStack::from_folder_path(r"C:\Dl").unwrap();
        stack.view_mode = StackViewMode::Grid;
        let mut panel = StackPanel::from_listing(
            stack,
            true,
            sample_entries(12),
            Language::EnUs,
            1.0,
            None,
        );

        // Press on tile 1 and release on tile 2 cancels cleanly (does not activate).
        let r1 = panel.item_rect_px(1).unwrap();
        let r2 = panel.item_rect_px(2).unwrap();
        assert!(matches!(panel.on_click(r1.cx(), r1.cy()), PanelAction::Redraw));
        assert!(matches!(panel.on_release(r2.cx(), r2.cy()), PanelAction::Redraw));

        // Press and release on tile 1 activates file open.
        assert!(matches!(panel.on_click(r1.cx(), r1.cy()), PanelAction::Redraw));
        assert!(matches!(
            panel.on_release(r1.cx(), r1.cy()),
            PanelAction::Close(PanelOutcome::LaunchApp(ref p)) if p.ends_with("Document_1.pdf")
        ));

        // Keyboard arrows + Enter on file item.
        assert!(matches!(panel.on_key(VK_RIGHT.0), PanelAction::Redraw));
        assert_eq!(panel.focused, Some(StackControl::Item(1)));
        assert!(matches!(panel.on_key(VK_DOWN.0), PanelAction::Redraw));
        assert_eq!(panel.focused, Some(StackControl::Item(5)));
        assert!(matches!(panel.on_key(VK_ESCAPE.0), PanelAction::Close(PanelOutcome::Closed)));

        // Disabled Back/Forward cannot be pressed at root.
        let (back, fwd, _, _, _) = panel.header_controls_px();
        assert!(matches!(panel.on_click(back.cx(), back.cy()), PanelAction::None));
        assert!(matches!(panel.on_click(fwd.cx(), fwd.cy()), PanelAction::None));
    }

    #[test]
    fn stack_panel_right_click_opens_context_menu_and_dispatches_actions() {
        let mut stack = PinnedStack::from_folder_path(r"C:\Dl").unwrap();
        stack.view_mode = StackViewMode::Grid;
        let mut panel = StackPanel::from_listing(
            stack,
            true,
            sample_entries(6),
            Language::EnUs,
            1.0,
            None,
        );

        let file_r = panel.item_rect_px(1).unwrap();
        match panel.on_right_click(file_r.cx(), file_r.cy()) {
            PanelAction::ContextMenu { entries, .. } => {
                let ids: Vec<u32> = entries
                    .iter()
                    .filter_map(|e| match e {
                        GlassMenuEntry::Item { id, .. } => Some(*id),
                        _ => None,
                    })
                    .collect();
                assert_eq!(ids, vec![CTX_OPEN, CTX_OPEN_IN_FINDER, CTX_COPY_PATH, CTX_REVEAL_EXPLORER]);
            }
            _ => panic!("right-clicking a stack item must open a context menu"),
        }
        assert!(matches!(
            panel.on_context_menu(CTX_OPEN),
            PanelAction::Close(PanelOutcome::LaunchApp(ref p)) if p.ends_with("Document_1.pdf")
        ));

        // Copy Path keeps the stack popover open.
        assert!(matches!(
            panel.on_right_click(file_r.cx(), file_r.cy()),
            PanelAction::ContextMenu { .. }
        ));
        assert!(matches!(panel.on_context_menu(CTX_COPY_PATH), PanelAction::None));

        // Right-clicking a folder item and choosing Open in Finder targets that subfolder.
        let dir_r = panel.item_rect_px(0).unwrap();
        assert!(matches!(
            panel.on_right_click(dir_r.cx(), dir_r.cy()),
            PanelAction::ContextMenu { .. }
        ));
        assert!(matches!(
            panel.on_context_menu(CTX_OPEN_IN_FINDER),
            PanelAction::Close(PanelOutcome::OpenFinderFolder(ref p)) if p.ends_with("Subfolder")
        ));

        // Right-clicking empty background offers Open in Finder & Remove from Dock.
        match panel.on_right_click(2.0, 2.0) {
            PanelAction::ContextMenu { entries, .. } => {
                let ids: Vec<u32> = entries
                    .iter()
                    .filter_map(|e| match e {
                        GlassMenuEntry::Item { id, .. } => Some(*id),
                        _ => None,
                    })
                    .collect();
                assert_eq!(ids, vec![CTX_OPEN_IN_FINDER, CTX_REMOVE_STACK]);
            }
            _ => panic!("right-clicking background must offer stack actions"),
        }
        assert!(matches!(
            panel.on_context_menu(CTX_REMOVE_STACK),
            PanelAction::Close(PanelOutcome::RemoveStack(_))
        ));
    }
}
