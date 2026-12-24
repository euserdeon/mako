//! Platform-agnostic geometry, hit-testing, and 120 Hz spring animation state
//! for the Mako top menu bar.
//!
//! Layout design:
//! - Slim 28 DIP edge-to-edge bar with NO fake camera notch and generous center breathing space.
//! - Left block: Mako's eyes, semibold active application name, and regular contextual menus.
//! - Right block: Battery (auto-hidden when absent), Wi-Fi/Network, Search, Control Center, Clock.
//! - Smooth `Spring1D` focus pill gliding across hovered/active items, contextual frost transition
//!   when a window touches below the bar, hysteresis-protected adaptive ink polarity, and smooth
//!   fullscreen auto-hide slide.

use shell_core::app_menus::BarMenu;
use shell_core::{
    MAX_PINNED_TRAY_BAR_ICONS, MenuBarLook, MenuBarShape, TopBarItemId, TopBarMenuKind, TopBarSystemItem,
};
use tidal_glass::math::{Spring1D, SpringParams};

use crate::dock_layout::RectF;

/// Canonical logical height of the Mako top menu bar in DIPs.
pub const MENU_BAR_HEIGHT_DIP: f32 = 28.0;

/// How far a floating bar is from the top of the display and from what is below it, in DIPs.
const FLOAT_GAP_DIP: f32 = 4.0;
/// How far its ends are from the sides of the display, in DIPs.
const FLOAT_SIDE_DIP: f32 = 8.0;
/// The widest the name of a menu gets, in DIPs.
const MENU_NAME_MAX_DIP: f32 = 180.0;
/// What stands for the menus there is no room for.
const MORE_MENUS: &str = "»";

/// How tall the strip is that the bar has to itself at the top of the display, in DIPs: a floating
/// one has room above and below it.
pub fn menu_bar_strip_dip(shape: MenuBarShape) -> f32 {
    match shape {
        MenuBarShape::Attached => MENU_BAR_HEIGHT_DIP,
        MenuBarShape::Floating => MENU_BAR_HEIGHT_DIP + 2.0 * FLOAT_GAP_DIP,
    }
}

/// The bar itself within that strip, `width` pixels wide, at `scale`.
pub fn menu_bar_plate(shape: MenuBarShape, width: f32, scale: f32) -> RectF {
    let height = (MENU_BAR_HEIGHT_DIP * scale).round();
    match shape {
        MenuBarShape::Attached => RectF::new(0.0, 0.0, width, height),
        MenuBarShape::Floating => {
            let side = (FLOAT_SIDE_DIP * scale).round();
            RectF::new(side, (FLOAT_GAP_DIP * scale).round(), width - 2.0 * side, height)
        }
    }
}

/// Outer horizontal edge margin in DIPs.
pub const MENU_BAR_EDGE_PAD_DIP: f32 = 10.0;

/// Minimum guaranteed center gap between left menus and right controls in DIPs.
pub const MENU_BAR_MIN_CENTER_GAP_DIP: f32 = 32.0;

/// How much better the other ink has to read before the bar changes to it: enough that content
/// moving behind the bar does not make it flicker, too little to keep an ink that is hard to read.
const INK_CHANGE_GAIN: f32 = 0.06;

/// The brightness of what is behind the bar, `0..=1`: its darker and its lighter parts, leaving
/// out the few that stand out.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BackdropLuma {
    pub darker: f32,
    pub lighter: f32,
}

/// What the bar draws over the desktop once frosted, as brightness.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BarVeil {
    /// How much of the desktop it covers.
    pub opacity: f32,
    /// How much of what covers it is `luma`; the rest is the desktop, blurred.
    pub tint: f32,
    pub luma: f32,
}

impl BarVeil {
    fn over(&self, desktop: f32) -> f32 {
        let frosted = desktop + (self.luma - desktop) * self.tint;
        desktop + (frosted - desktop) * self.opacity
    }
}

/// How well dark or light ink reads over a surface of brightness `luma` (APCA's perceived
/// contrast: over middle tones light text reads better than the WCAG ratio tells).
fn ink_reads(dark_ink: bool, luma: f32) -> f32 {
    let luma = luma.clamp(0.0, 1.0);
    if dark_ink {
        luma.powf(1.344) - 0.057
    } else {
        1.0 - luma.powf(1.56)
    }
}

/// A single laid-out interactive slot on the top menu bar (coordinates in physical bar pixels).
#[derive(Debug, Clone, PartialEq)]
pub struct MenuBarSlot {
    pub id: TopBarItemId,
    /// Full clickable pill bounds (hover/active capsule draws inside this rect).
    pub rect: RectF,
    /// Optional text label (empty for pure-icon items like Mako's eyes, Wi-Fi, Search, Control Center).
    pub label: String,
    /// Whether the label uses semibold emphasis (active application name).
    pub bold: bool,
    /// Width of any icon inside the slot (used by battery with optional percentage text).
    pub icon_width: f32,
}

/// Complete horizontal layout of a single monitor's top menu bar.
#[derive(Debug, Clone, Default)]
pub struct MenuBarLayout {
    pub width: f32,
    pub height: f32,
    pub dpi_scale: f32,
    pub slots: Vec<MenuBarSlot>,
    /// The bar itself: all of it but for the room around a floating one.
    pub plate: RectF,
}

impl MenuBarLayout {
    /// Computes the full edge-to-edge layout using caller-provided text measurement `measure_text(text, bold) -> width_px`.
    #[allow(clippy::too_many_arguments)]
    pub fn compute<F>(
        width_px: f32,
        dpi_scale: f32,
        active_app_name: &str,
        menus: &[BarMenu],
        show_battery: bool,
        battery_pct_text: Option<&str>,
        show_tray: bool,
        pinned_tray_count: usize,
        live_pill_text: Option<&str>,
        now_playing_text: Option<&str>,
        clock_text: &str,
        mut measure_text: F,
    ) -> Self
    where
        F: FnMut(&str, bool) -> f32,
    {
        let s = dpi_scale.clamp(0.75, 4.0);
        let height = (MENU_BAR_HEIGHT_DIP * s).round();
        let edge_pad = (MENU_BAR_EDGE_PAD_DIP * s).round();
        let pill_v_pad = (3.0 * s).round();
        let pill_h = (height - pill_v_pad * 2.0).max(16.0);
        let pill_y = ((height - pill_h) * 0.5).floor();
        let text_pad_x = (9.5 * s).round();
        let icon_pad_x = (8.0 * s).round();
        let item_gap = (1.5 * s).round();

        // 1. Lay out the right block first (right-to-left) so system controls never clip.
        let mut right_slots: Vec<MenuBarSlot> =
            Vec::with_capacity(6 + pinned_tray_count.min(MAX_PINNED_TRAY_BAR_ICONS));
        let mut cursor_r = width_px - edge_pad;

        // Clock (rightmost)
        let clock_text_w = measure_text(clock_text, false).ceil();
        let clock_w = clock_text_w + text_pad_x * 2.0;
        cursor_r -= clock_w;
        right_slots.push(MenuBarSlot {
            id: TopBarItemId::Right(TopBarSystemItem::Clock),
            rect: RectF::new(cursor_r, pill_y, clock_w, pill_h),
            label: clock_text.to_string(),
            bold: false,
            icon_width: 0.0,
        });
        cursor_r -= item_gap;

        // Control Center (two stacked toggles)
        let cc_icon_w = (16.5 * s).round();
        let cc_w = cc_icon_w + icon_pad_x * 2.0;
        cursor_r -= cc_w;
        right_slots.push(MenuBarSlot {
            id: TopBarItemId::Right(TopBarSystemItem::ControlCenter),
            rect: RectF::new(cursor_r, pill_y, cc_w, pill_h),
            label: String::new(),
            bold: false,
            icon_width: cc_icon_w,
        });
        cursor_r -= item_gap;

        // Search (magnifying glass)
        let search_icon_w = (14.5 * s).round();
        let search_w = search_icon_w + icon_pad_x * 2.0;
        cursor_r -= search_w;
        right_slots.push(MenuBarSlot {
            id: TopBarItemId::Right(TopBarSystemItem::Search),
            rect: RectF::new(cursor_r, pill_y, search_w, pill_h),
            label: String::new(),
            bold: false,
            icon_width: search_icon_w,
        });
        cursor_r -= item_gap;

        // Wi-Fi / Network
        let net_icon_w = (16.5 * s).round();
        let net_w = net_icon_w + icon_pad_x * 2.0;
        cursor_r -= net_w;
        right_slots.push(MenuBarSlot {
            id: TopBarItemId::Right(TopBarSystemItem::Network),
            rect: RectF::new(cursor_r, pill_y, net_w, pill_h),
            label: String::new(),
            bold: false,
            icon_width: net_icon_w,
        });
        cursor_r -= item_gap;

        // Battery (optional — auto-hidden on desktops without battery)
        if show_battery {
            let bat_icon_w = (23.5 * s).round();
            let pct_label = battery_pct_text.unwrap_or("");
            let pct_w = if pct_label.is_empty() {
                0.0
            } else {
                measure_text(pct_label, false).ceil() + (5.0 * s).round()
            };
            let bat_w = bat_icon_w + pct_w + icon_pad_x * 2.0;
            cursor_r -= bat_w;
            right_slots.push(MenuBarSlot {
                id: TopBarItemId::Right(TopBarSystemItem::Battery),
                rect: RectF::new(cursor_r, pill_y, bat_w, pill_h),
                label: pct_label.to_string(),
                bold: false,
                icon_width: bat_icon_w,
            });
            cursor_r -= item_gap;
        }

        // Leave guaranteed breathing room for the left Mako emblem + active app name + center gap.
        let min_left_reserve =
            edge_pad + (156.0 * s).round() + (MENU_BAR_MIN_CENTER_GAP_DIP * s).round();

        // Live Timer / Next Event pill (sits left of Battery so Clock/Search/CC never shift).
        if let Some(raw_live) = live_pill_text.map(str::trim).filter(|t| !t.is_empty()) {
            let live_icon_w = (13.5 * s).round();
            let live_gap = (5.0 * s).round();
            let live_pad_x = (8.5 * s).round();
            let max_live_text_w = ((cursor_r - min_left_reserve - live_icon_w - live_gap - live_pad_x * 2.0)
                .min(180.0 * s))
                .max(0.0);
            if max_live_text_w >= 28.0 * s {
                let label =
                    truncate_with_ellipsis(raw_live, max_live_text_w, |t| measure_text(t, false));
                let tw = measure_text(&label, false).ceil();
                let live_w = live_icon_w + live_gap + tw + live_pad_x * 2.0;
                if cursor_r - live_w >= min_left_reserve {
                    cursor_r -= live_w;
                    right_slots.push(MenuBarSlot {
                        id: TopBarItemId::Right(TopBarSystemItem::Live),
                        rect: RectF::new(cursor_r, pill_y, live_w, pill_h),
                        label,
                        bold: false,
                        icon_width: live_icon_w,
                    });
                    cursor_r -= item_gap;
                }
            }
        }

        // Compact Now Playing media pill (sits left of Live pill; drops cleanly when space is tight).
        if let Some(raw_np) = now_playing_text.map(str::trim).filter(|t| !t.is_empty()) {
            let np_icon_w = (13.0 * s).round();
            let np_gap = (5.0 * s).round();
            let np_pad_x = (8.5 * s).round();
            let max_np_text_w = ((cursor_r - min_left_reserve - np_icon_w - np_gap - np_pad_x * 2.0)
                .min(188.0 * s))
                .max(0.0);
            if max_np_text_w >= 44.0 * s {
                let label =
                    truncate_with_ellipsis(raw_np, max_np_text_w, |t| measure_text(t, false));
                let tw = measure_text(&label, false).ceil();
                let np_w = np_icon_w + np_gap + tw + np_pad_x * 2.0;
                if cursor_r - np_w >= min_left_reserve {
                    cursor_r -= np_w;
                    right_slots.push(MenuBarSlot {
                        id: TopBarItemId::Right(TopBarSystemItem::NowPlaying),
                        rect: RectF::new(cursor_r, pill_y, np_w, pill_h),
                        label,
                        bold: false,
                        icon_width: np_icon_w,
                    });
                    cursor_r -= item_gap;
                }
            }
        }

        // System Tray chevron + individually pinned tray icons (when visible).
        if show_tray {
            let tray_icon_w = (13.5 * s).round();
            let tray_w = tray_icon_w + icon_pad_x * 2.0;
            cursor_r -= tray_w;
            right_slots.push(MenuBarSlot {
                id: TopBarItemId::Right(TopBarSystemItem::Tray),
                rect: RectF::new(cursor_r, pill_y, tray_w, pill_h),
                label: String::new(),
                bold: false,
                icon_width: tray_icon_w,
            });
            cursor_r -= item_gap;

            let pin_icon_w = (18.0 * s).round();
            let pin_pad_x = (6.0 * s).round();
            let pin_w = pin_icon_w + pin_pad_x * 2.0;
            let max_pins = pinned_tray_count.min(MAX_PINNED_TRAY_BAR_ICONS);
            // Lay out right-to-left (pin N-1 down to 0) so after `reverse()` pins read 0..N-1 left-to-right.
            // If space is tight, keep the first pinned icons (lowest index) by checking how many fit first.
            let available_for_pins = (cursor_r - min_left_reserve).max(0.0);
            let fitting = ((available_for_pins + item_gap) / (pin_w + item_gap)).floor() as usize;
            let pin_count = max_pins.min(fitting);
            for idx in (0..pin_count).rev() {
                cursor_r -= pin_w;
                right_slots.push(MenuBarSlot {
                    id: TopBarItemId::TrayPin(idx as u8),
                    rect: RectF::new(cursor_r, pill_y, pin_w, pill_h),
                    label: String::new(),
                    bold: false,
                    icon_width: pin_icon_w,
                });
                cursor_r -= item_gap;
            }
        }

        right_slots.reverse();
        let left_limit = (cursor_r - (MENU_BAR_MIN_CENTER_GAP_DIP * s).round()).max(edge_pad + 64.0);

        // 2. Lay out the left block (left-to-right), keeping a guaranteed open center gap.
        let mut slots: Vec<MenuBarSlot> = Vec::with_capacity(8 + right_slots.len());
        let mut cursor_l = edge_pad;

        // Mako's eyes (extreme left)
        let mark_side = (25.0 * s).round();
        let mark_w = mark_side + (9.0 * s).round() * 2.0;
        slots.push(MenuBarSlot {
            id: TopBarItemId::Left(TopBarMenuKind::Mako),
            rect: RectF::new(cursor_l, pill_y, mark_w, pill_h),
            label: String::new(),
            bold: false,
            icon_width: mark_side,
        });
        cursor_l += mark_w + item_gap;

        // Active application name (semibold, gracefully truncated if exceptionally long)
        let max_app_text_w = ((left_limit - cursor_l - text_pad_x * 2.0).min(220.0 * s)).max(44.0 * s);
        let app_label = truncate_with_ellipsis(active_app_name, max_app_text_w, |t| {
            measure_text(t, true)
        });
        let app_w = measure_text(&app_label, true).ceil() + text_pad_x * 2.0;
        slots.push(MenuBarSlot {
            id: TopBarItemId::Left(TopBarMenuKind::App),
            rect: RectF::new(cursor_l, pill_y, app_w, pill_h),
            label: app_label,
            bold: true,
            icon_width: 0.0,
        });
        cursor_l += app_w + item_gap;

        // The app's menus. Those that do not fit go together into a last one.
        let names: Vec<(TopBarMenuKind, String, f32)> = menus
            .iter()
            .map(|menu| {
                let name = truncate_with_ellipsis(&menu.title, MENU_NAME_MAX_DIP * s, |t| {
                    measure_text(t, false)
                });
                let wide = measure_text(&name, false).ceil() + text_pad_x * 2.0;
                (menu.kind, name, wide)
            })
            .collect();
        let more = measure_text(MORE_MENUS, false).ceil() + text_pad_x * 2.0;
        let shown = menus_that_fit(names.iter().map(|name| name.2), left_limit - cursor_l, item_gap, more);
        let hides_some = shown < names.len();
        let last = hides_some.then(|| (TopBarMenuKind::More, MORE_MENUS.to_string(), more));
        for (kind, label, w) in names.into_iter().take(shown).chain(last) {
            if cursor_l + w > left_limit {
                break;
            }
            slots.push(MenuBarSlot {
                id: TopBarItemId::Left(kind),
                rect: RectF::new(cursor_l, pill_y, w, pill_h),
                label,
                bold: false,
                icon_width: 0.0,
            });
            cursor_l += w + item_gap;
        }

        slots.extend(right_slots);

        Self {
            width: width_px,
            height,
            dpi_scale: s,
            slots,
            plate: RectF::new(0.0, 0.0, width_px, height),
        }
    }

    /// Laid out for a bar as wide as `plate`, it is put where `plate` is in its strip, which is
    /// `width` by `height`.
    pub fn placed(mut self, plate: RectF, width: f32, height: f32) -> Self {
        for slot in &mut self.slots {
            slot.rect.x += plate.x;
            slot.rect.y += plate.y;
        }
        self.plate = plate;
        self.width = width;
        self.height = height;
        self
    }

    /// Hit-tests local bar coordinates `(lx, ly)` against interactive item slots.
    pub fn hit_test(&self, lx: f32, ly: f32) -> Option<TopBarItemId> {
        if ly < 0.0 || ly > self.height {
            return None;
        }
        // Use generous full-height hit bands horizontally matching each slot's pill so Fitts's law
        // works right up to `y = 0` at the top edge of the monitor!
        self.slots
            .iter()
            .find(|slot| lx >= slot.rect.x && lx <= slot.rect.right())
            .map(|slot| slot.id)
    }

    pub fn slot_for(&self, id: TopBarItemId) -> Option<&MenuBarSlot> {
        self.slots.iter().find(|s| s.id == id)
    }

    /// Returns the adjacent item to the left (`delta < 0`) or right (`delta > 0`), wrapping cleanly.
    pub fn step_item(&self, current: TopBarItemId, delta: i32) -> Option<TopBarItemId> {
        if self.slots.is_empty() {
            return None;
        }
        let idx = self.slots.iter().position(|s| s.id == current)?;
        let len = self.slots.len() as i32;
        let next = (idx as i32 + delta).rem_euclid(len) as usize;
        Some(self.slots[next].id)
    }
}

/// How many of the menus this wide fit in `room`, `gap` apart; where not all do, one `more` wide
/// goes after them.
fn menus_that_fit(widths: impl Iterator<Item = f32> + Clone, room: f32, gap: f32, more: f32) -> usize {
    let all: f32 = widths.clone().map(|wide| wide + gap).sum();
    if all - gap <= room {
        return widths.count();
    }
    let mut used = more;
    widths
        .take_while(|wide| {
            used += wide + gap;
            used <= room
        })
        .count()
}

fn truncate_with_ellipsis<F>(text: &str, max_width: f32, mut measure: F) -> String
where
    F: FnMut(&str) -> f32,
{
    let clean = text.trim();
    if clean.is_empty() {
        return "Finder".to_string();
    }
    if measure(clean) <= max_width {
        return clean.to_string();
    }
    let chars: Vec<char> = clean.chars().collect();
    let mut lo = 1usize;
    let mut hi = chars.len();
    let mut best = "…".to_string();
    while lo <= hi {
        let mid = (lo + hi) / 2;
        let mut cand: String = chars[..mid].iter().collect();
        cand.push('…');
        if measure(&cand) <= max_width {
            best = cand;
            lo = mid + 1;
        } else {
            if mid == 0 {
                break;
            }
            hi = mid - 1;
        }
    }
    best
}

/// Live spring-driven visual state for a single monitor's top menu bar.
#[derive(Debug, Clone)]
pub struct MenuBarUiState {
    pub hovered: Option<TopBarItemId>,
    pub active: Option<TopBarItemId>,
    pub is_primary_monitor: bool,
    pub monitor_focused: bool,

    // Gliding focus pill springs
    pub pill_x: Spring1D,
    pub pill_w: Spring1D,
    pub pill_alpha: Spring1D,
    pill_initialized: bool,

    // Contextual surface frost (0.0 = airy transparent over wallpaper, 1.0 = subtle frosted veil)
    pub frost_mix: Spring1D,
    /// A window is right under the bar.
    window_under: bool,
    look: MenuBarLook,

    // Adaptive ink polarity (0.0 = luminous white ink, 1.0 = deep dark ink)
    pub dark_ink_target: bool,
    pub ink_darkness: Spring1D,
    backdrop: Option<BackdropLuma>,
    veil: BarVeil,

    // Auto-hide slide (0.0 = visible, 1.0 = hidden above top edge)
    pub hide_fraction: Spring1D,

    // Secondary monitor dimming (1.0 = full crispness, 0.72 = subtly quieter secondary bar)
    pub content_opacity: Spring1D,
}

impl MenuBarUiState {
    const PILL_SPRING: SpringParams = SpringParams {
        stiffness: 460.0,
        damping: 36.0,
    };
    const SURFACE_SPRING: SpringParams = SpringParams {
        stiffness: 180.0,
        damping: 26.0,
    };
    const SLIDE_SPRING: SpringParams = SpringParams {
        stiffness: 290.0,
        damping: 30.0,
    };

    pub fn new(is_primary_monitor: bool) -> Self {
        let opacity = if is_primary_monitor { 1.0 } else { 0.72 };
        Self {
            hovered: None,
            active: None,
            is_primary_monitor,
            monitor_focused: is_primary_monitor,
            pill_x: Spring1D::new(0.0),
            pill_w: Spring1D::new(0.0),
            pill_alpha: Spring1D::new(0.0),
            pill_initialized: false,
            frost_mix: Spring1D::new(0.0),
            window_under: false,
            look: MenuBarLook::default(),
            dark_ink_target: false,
            ink_darkness: Spring1D::new(0.0),
            backdrop: None,
            veil: BarVeil::default(),
            hide_fraction: Spring1D::new(0.0),
            content_opacity: Spring1D::new(opacity),
        }
    }

    /// What is behind the bar, as last measured.
    pub fn update_backdrop_luminance(&mut self, backdrop: BackdropLuma) {
        self.backdrop = Some(backdrop);
        self.choose_ink();
    }

    /// What the bar's frost looks like in the theme it is drawn with.
    pub fn set_veil(&mut self, veil: BarVeil) {
        if self.veil != veil {
            self.veil = veil;
            self.choose_ink();
        }
    }

    /// The ink that reads better where each reads worst, over what is really under the text: the
    /// desktop, and the bar's own frost when it shows.
    fn choose_ink(&mut self) {
        let frosted = self.frost_mix.target > 0.5;
        let backdrop = match self.backdrop {
            Some(backdrop) => backdrop,
            // Not measured (yet): the frost has to do for any desktop.
            None if frosted => BackdropLuma { darker: 0.0, lighter: 1.0 },
            None => return,
        };
        let under = |luma: f32| if frosted { self.veil.over(luma) } else { luma };
        let gain = ink_reads(true, under(backdrop.darker)) - ink_reads(false, under(backdrop.lighter));
        if self.dark_ink_target {
            self.dark_ink_target = gain > -INK_CHANGE_GAIN;
        } else {
            self.dark_ink_target = gain > INK_CHANGE_GAIN;
        }
        self.ink_darkness
            .set_target(if self.dark_ink_target { 1.0 } else { 0.0 });
    }

    /// Updates contextual frost target (`true` when a maximized or top-touching window sits below).
    pub fn set_window_touching_top(&mut self, touching: bool) {
        self.window_under = touching;
        self.follow_look();
    }

    /// The look chosen in Settings: what the bar is made of comes or goes with it.
    pub fn set_look(&mut self, look: MenuBarLook) {
        self.look = look;
        self.follow_look();
    }

    fn follow_look(&mut self) {
        let target = if self.look.shows(self.window_under) { 1.0 } else { 0.0 };
        if self.frost_mix.target != target {
            self.frost_mix.set_target(target);
            self.choose_ink();
        }
    }

    /// Slides it above the edge of the screen (`true`) or back.
    pub fn set_hidden(&mut self, hidden: bool) {
        self.hide_fraction.set_target(if hidden { 1.0 } else { 0.0 });
    }

    /// Updates hover / active item and steers the gliding focus pill springs.
    pub fn set_focus_state(
        &mut self,
        hovered: Option<TopBarItemId>,
        active: Option<TopBarItemId>,
        monitor_focused: bool,
        layout: &MenuBarLayout,
    ) {
        self.hovered = hovered;
        self.active = active;
        self.monitor_focused = monitor_focused;

        let target_item = active.or(hovered);
        if let Some(id) = target_item
            && let Some(slot) = layout.slot_for(id)
        {
            if !self.pill_initialized || self.pill_alpha.value < 0.04 {
                self.pill_x = Spring1D::new(slot.rect.x);
                self.pill_w = Spring1D::new(slot.rect.width);
                self.pill_initialized = true;
            } else {
                self.pill_x.set_target(slot.rect.x);
                self.pill_w.set_target(slot.rect.width);
            }
            self.pill_alpha
                .set_target(if active.is_some() { 1.0 } else { 0.68 });
        } else {
            self.pill_alpha.set_target(0.0);
        }

        let target_op = if self.is_primary_monitor
            || self.monitor_focused
            || self.hovered.is_some()
            || self.active.is_some()
        {
            1.0
        } else {
            0.72
        };
        self.content_opacity.set_target(target_op);
    }

    /// Returns `true` if any spring is currently in motion (keeps 0% CPU when false).
    pub fn is_animating(&self) -> bool {
        !self.pill_x.is_settled()
            || !self.pill_w.is_settled()
            || !self.pill_alpha.is_settled()
            || !self.frost_mix.is_settled()
            || !self.ink_darkness.is_settled()
            || !self.hide_fraction.is_settled()
            || !self.content_opacity.is_settled()
    }

    /// Steps all springs forward by `dt` seconds and returns `true` while still animating.
    pub fn step(&mut self, dt: f32) -> bool {
        let dt = dt.clamp(0.001, 0.05);
        self.pill_x.step(dt, Self::PILL_SPRING);
        self.pill_w.step(dt, Self::PILL_SPRING);
        self.pill_alpha.step(dt, Self::PILL_SPRING);
        self.frost_mix.step(dt, Self::SURFACE_SPRING);
        self.ink_darkness.step(dt, Self::SURFACE_SPRING);
        self.hide_fraction.step(dt, Self::SLIDE_SPRING);
        self.content_opacity.step(dt, Self::SURFACE_SPRING);
        self.is_animating()
    }

    /// Returns the live focus pill rectangle `(x, y, width, height, alpha)` if visible.
    pub fn pill_visual(&self, layout: &MenuBarLayout) -> Option<(RectF, f32)> {
        let alpha = self.pill_alpha.value.clamp(0.0, 1.0);
        if alpha <= 0.005 || self.pill_w.value < 4.0 {
            return None;
        }
        let s = layout.dpi_scale;
        let pad_y = (3.0 * s).round();
        let h = (layout.plate.height - pad_y * 2.0).max(16.0);
        let y = layout.plate.y + ((layout.plate.height - h) * 0.5).floor();
        Some((RectF::new(self.pill_x.value, y, self.pill_w.value, h), alpha))
    }
}

#[cfg(test)]
mod tests {
    use shell_core::app_menus::{AppMenus, OwnMenu, bar_menus};
    use shell_core::{ActiveAppInfo, Language};

    use super::*;

    fn finder(lang: Language) -> Vec<BarMenu> {
        bar_menus(&ActiveAppInfo::finder_desktop(), lang)
    }

    fn fake_measure(text: &str, bold: bool) -> f32 {
        let per_char = if bold { 7.6 } else { 7.0 };
        text.chars().count() as f32 * per_char
    }

    #[test]
    fn a_floating_bar_is_pressed_up_to_the_top_edge_and_its_pill_is_in_it() {
        for scale in [1.0, 1.5, 2.0] {
            let width = 1920.0 * scale;
            let at = |shape| {
                let plate = menu_bar_plate(shape, width, scale);
                let height = (menu_bar_strip_dip(shape) * scale).round();
                let layout = MenuBarLayout::compute(
                    plate.width, scale, "Finder", &finder(Language::EnUs), false, None, false, 0, None, None,
                    "09:41", fake_measure,
                );
                layout.placed(plate, width, height)
            };
            let attached = at(MenuBarShape::Attached);
            assert_eq!((attached.plate.x, attached.plate.y), (0.0, 0.0));
            assert_eq!((attached.plate.width, attached.plate.height), (width, attached.height));

            let floating = at(MenuBarShape::Floating);
            let plate = floating.plate;
            assert!(plate.x > 0.0 && plate.y > 0.0);
            assert!(plate.right() < width && plate.bottom() < floating.height);
            assert_eq!(plate.height, attached.plate.height, "as tall either way");
            for slot in &floating.slots {
                assert!(slot.rect.x >= plate.x && slot.rect.right() <= plate.right());
                assert!(slot.rect.y >= plate.y && slot.rect.bottom() <= plate.bottom());
                let hit = floating.hit_test(slot.rect.center_x(), 0.0);
                assert_eq!(hit, Some(slot.id), "the pointer against the top of the display");
            }
            let mut ui = MenuBarUiState::new(true);
            let clock = floating.slots.last().unwrap();
            ui.set_focus_state(Some(clock.id), None, true, &floating);
            while ui.step(0.016) {}
            let (pill, _) = ui.pill_visual(&floating).unwrap();
            assert_eq!((pill.y, pill.height), (clock.rect.y, clock.rect.height));
        }
    }

    #[test]
    fn what_the_bar_is_made_of_shows_when_its_look_has_it() {
        use shell_core::{MenuBarBackground, MenuBarStyle};
        let of = |style, background| MenuBarLook { style, background, ..Default::default() };
        let mut ui = MenuBarUiState::new(true);
        ui.set_look(of(MenuBarStyle::Frosted, MenuBarBackground::Always));
        assert_eq!(ui.frost_mix.target, 1.0, "with no window under it");
        ui.set_look(of(MenuBarStyle::LiquidGlass, MenuBarBackground::WithWindow));
        assert_eq!(ui.frost_mix.target, 0.0);
        ui.set_window_touching_top(true);
        assert_eq!(ui.frost_mix.target, 1.0);
        ui.set_look(of(MenuBarStyle::Clear, MenuBarBackground::Always));
        assert_eq!(ui.frost_mix.target, 0.0, "never");
        // Settled, it asks for no more frames.
        while ui.step(0.016) {}
        assert!(!ui.is_animating());
    }

    #[test]
    fn layout_never_overlaps_left_and_right_blocks() {
        let layout = MenuBarLayout::compute(
            1920.0,
            1.0,
            "Visual Studio Code",
            &finder(Language::PtBr),
            true,
            None,
            true,
            3,
            None,
            None,
            "Qua 1 Abr  09:41",
            fake_measure,
        );
        let last_left = layout
            .slots
            .iter()
            .filter(|s| matches!(s.id, TopBarItemId::Left(_)))
            .map(|s| s.rect.right())
            .fold(0.0f32, f32::max);
        let first_right = layout
            .slots
            .iter()
            .filter(|s| matches!(s.id, TopBarItemId::Right(_) | TopBarItemId::TrayPin(_)))
            .map(|s| s.rect.x)
            .fold(f32::INFINITY, f32::min);
        assert!(first_right - last_left >= MENU_BAR_MIN_CENTER_GAP_DIP - 1.0);
        // Pinned tray icons sit left-to-right (0, 1, 2) immediately before the Tray chevron.
        let pin0 = layout.slot_for(TopBarItemId::TrayPin(0)).unwrap();
        let pin2 = layout.slot_for(TopBarItemId::TrayPin(2)).unwrap();
        let tray = layout
            .slot_for(TopBarItemId::Right(TopBarSystemItem::Tray))
            .unwrap();
        assert!(pin0.rect.x < pin2.rect.x && pin2.rect.right() <= tray.rect.x);

        // Even on a very narrow screen with an ultra-long app name & 8 pins, blocks stay separated.
        let narrow = MenuBarLayout::compute(
            640.0,
            1.0,
            "Aplicativo Com Um Nome Absurdamente Extenso Para Testar Truncamento",
            &finder(Language::PtBr),
            true,
            Some("88%"),
            true,
            8,
            Some("04:32"),
            Some("Instant Crush — Daft Punk"),
            "Qua 1 Abr  09:41",
            fake_measure,
        );
        let n_left = narrow
            .slots
            .iter()
            .filter(|s| matches!(s.id, TopBarItemId::Left(_)))
            .map(|s| s.rect.right())
            .fold(0.0f32, f32::max);
        let n_right = narrow
            .slots
            .iter()
            .filter(|s| matches!(s.id, TopBarItemId::Right(_) | TopBarItemId::TrayPin(_)))
            .map(|s| s.rect.x)
            .fold(f32::INFINITY, f32::min);
        assert!(n_right - n_left >= MENU_BAR_MIN_CENTER_GAP_DIP - 1.0);
    }

    /// A backdrop all of one brightness.
    fn plain(luma: f32) -> BackdropLuma {
        BackdropLuma { darker: luma, lighter: luma }
    }

    /// The veil of the light theme, near its default settings.
    const LIGHT_VEIL: BarVeil = BarVeil { opacity: 0.86, tint: 0.46, luma: 0.97 };
    const DARK_VEIL: BarVeil = BarVeil { opacity: 0.86, tint: 0.36, luma: 0.12 };

    #[test]
    fn content_moving_behind_the_bar_does_not_make_its_ink_flicker() {
        let mut ui = MenuBarUiState::new(true);
        ui.update_backdrop_luminance(plain(0.65));
        assert!(!ui.dark_ink_target, "as good as even: it stays");
        ui.update_backdrop_luminance(plain(0.75));
        assert!(ui.dark_ink_target);
        ui.update_backdrop_luminance(plain(0.64));
        assert!(ui.dark_ink_target, "as good as even: it stays");
        ui.update_backdrop_luminance(plain(0.38));
        assert!(!ui.dark_ink_target);
    }

    #[test]
    fn the_ink_of_the_last_app_does_not_stay_over_the_wallpaper() {
        // A wallpaper of middle tones, where both inks used to be left as they were.
        let wallpaper = BackdropLuma { darker: 0.45, lighter: 0.59 };
        let mut ui = MenuBarUiState::new(true);
        for app in [0.95, 0.05] {
            ui.update_backdrop_luminance(plain(app));
            ui.update_backdrop_luminance(wallpaper);
            assert!(!ui.dark_ink_target, "after an app of brightness {app}");
        }
    }

    #[test]
    fn the_ink_reads_over_the_bars_own_frost() {
        let wallpaper = BackdropLuma { darker: 0.45, lighter: 0.59 };
        let mut ui = MenuBarUiState::new(true);
        ui.set_veil(LIGHT_VEIL);
        ui.update_backdrop_luminance(wallpaper);
        assert!(!ui.dark_ink_target, "clear, over the wallpaper");
        // An app under the bar brings the frost, with nothing new measured behind it.
        ui.set_window_touching_top(true);
        assert!(ui.dark_ink_target, "over the light frost");
        ui.set_veil(DARK_VEIL);
        assert!(!ui.dark_ink_target, "as the theme turns dark under it");
        ui.set_veil(LIGHT_VEIL);
        ui.set_window_touching_top(false);
        assert!(!ui.dark_ink_target, "and back on the desktop");
        while ui.step(0.016) {}
        assert!(!ui.is_animating());
    }

    #[test]
    fn frost_over_a_desktop_not_measured_still_has_ink_that_reads() {
        let mut ui = MenuBarUiState::new(true);
        ui.set_veil(LIGHT_VEIL);
        ui.set_window_touching_top(true);
        assert!(ui.dark_ink_target);
        ui.set_veil(DARK_VEIL);
        assert!(!ui.dark_ink_target);
    }

    #[test]
    fn battery_hidden_when_absent_and_step_wraps_items() {
        let layout = MenuBarLayout::compute(
            1440.0,
            1.0,
            "Finder",
            &finder(Language::EnUs),
            false,
            None,
            false,
            0,
            None,
            None,
            "Wed Apr 1  9:41 AM",
            fake_measure,
        );
        assert!(
            layout
                .slot_for(TopBarItemId::Right(TopBarSystemItem::Battery))
                .is_none()
        );
        assert!(
            layout
                .slot_for(TopBarItemId::Right(TopBarSystemItem::Tray))
                .is_none()
        );
        let first = layout.slots.first().unwrap().id;
        let last = layout.slots.last().unwrap().id;
        assert_eq!(layout.step_item(first, -1), Some(last));
        assert_eq!(layout.step_item(last, 1), Some(first));
    }

    #[test]
    fn live_pill_appears_without_shifting_right_corner_controls() {
        let without = MenuBarLayout::compute(
            1920.0,
            1.0,
            "Finder",
            &finder(Language::EnUs),
            true,
            None,
            true,
            2,
            None,
            None,
            "Sun Dec 13  09:41",
            fake_measure,
        );
        let with = MenuBarLayout::compute(
            1920.0,
            1.0,
            "Finder",
            &finder(Language::EnUs),
            true,
            None,
            true,
            2,
            Some("04:32"),
            None,
            "Sun Dec 13  09:41",
            fake_measure,
        );
        assert!(without.slot_for(TopBarItemId::Right(TopBarSystemItem::Live)).is_none());
        let live = with.slot_for(TopBarItemId::Right(TopBarSystemItem::Live)).unwrap();
        let bat = with.slot_for(TopBarItemId::Right(TopBarSystemItem::Battery)).unwrap();
        let tray = with.slot_for(TopBarItemId::Right(TopBarSystemItem::Tray)).unwrap();
        assert!(tray.rect.right() <= live.rect.x && live.rect.right() <= bat.rect.x);
        // Rightmost corner controls stay at the exact same pixel coordinates (zero jump).
        for sys in [
            TopBarSystemItem::Battery,
            TopBarSystemItem::Network,
            TopBarSystemItem::Search,
            TopBarSystemItem::ControlCenter,
            TopBarSystemItem::Clock,
        ] {
            assert_eq!(
                without.slot_for(TopBarItemId::Right(sys)).unwrap().rect,
                with.slot_for(TopBarItemId::Right(sys)).unwrap().rect,
                "{sys:?} must not shift when Live pill toggles"
            );
        }
    }

    #[test]
    fn now_playing_pill_coexists_with_live_pill_without_overlap() {
        let layout = MenuBarLayout::compute(
            1920.0,
            1.0,
            "Finder",
            &finder(Language::EnUs),
            true,
            None,
            true,
            2,
            Some("04:32"),
            Some("Instant Crush — Daft Punk"),
            "Sun Dec 13  09:41",
            fake_measure,
        );
        let tray = layout.slot_for(TopBarItemId::Right(TopBarSystemItem::Tray)).unwrap();
        let np = layout
            .slot_for(TopBarItemId::Right(TopBarSystemItem::NowPlaying))
            .unwrap();
        let live = layout.slot_for(TopBarItemId::Right(TopBarSystemItem::Live)).unwrap();
        let bat = layout
            .slot_for(TopBarItemId::Right(TopBarSystemItem::Battery))
            .unwrap();
        assert!(tray.rect.right() <= np.rect.x);
        assert!(np.rect.right() <= live.rect.x);
        assert!(live.rect.right() <= bat.rect.x);
        assert!(!np.label.is_empty());
    }

    #[test]
    fn the_menus_that_do_not_fit_go_into_the_last_one() {
        let own = |count: u32| {
            let own = (0..count).map(|at| OwnMenu { title: format!("Menu {at}"), at }).collect();
            let app = ActiveAppInfo {
                is_finder_or_desktop: false,
                menus: AppMenus::Own(own),
                ..ActiveAppInfo::finder_desktop()
            };
            bar_menus(&app, Language::EnUs)
        };
        let shown = |width: f32, menus: &[BarMenu]| -> Vec<TopBarMenuKind> {
            let layout = MenuBarLayout::compute(
                width, 1.0, "App", menus, false, None, false, 0, None, None, "09:41", fake_measure,
            );
            let left: Vec<&MenuBarSlot> =
                layout.slots.iter().filter(|slot| matches!(slot.id, TopBarItemId::Left(_))).collect();
            let right = layout.slots.iter().find(|slot| matches!(slot.id, TopBarItemId::Right(_)));
            assert!(left.last().unwrap().rect.right() < right.unwrap().rect.x);
            left.iter()
                .filter_map(|slot| match slot.id {
                    TopBarItemId::Left(kind) => Some(kind),
                    _ => None,
                })
                .skip(2)
                .collect()
        };
        let few = own(3);
        assert_eq!(shown(1920.0, &few), few.iter().map(|menu| menu.kind).collect::<Vec<_>>());
        let many = own(30);
        let kinds = shown(1366.0, &many);
        assert_eq!(kinds.last(), Some(&TopBarMenuKind::More));
        assert!(kinds.len() > 5 && kinds.len() < many.len(), "{}", kinds.len());
        assert_eq!(kinds[0], TopBarMenuKind::Own(0));
    }

    #[test]
    fn a_menu_is_left_out_only_where_there_is_no_room_for_it() {
        let fit = |room| menus_that_fit([50.0, 50.0, 50.0].into_iter(), room, 2.0, 20.0);
        assert_eq!(fit(154.0), 3);
        assert_eq!(fit(153.0), 2);
        assert_eq!(fit(124.0), 2);
        assert_eq!(fit(123.0), 1);
        assert_eq!(fit(30.0), 0);
    }
}
