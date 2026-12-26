//! Interactive Tidal Glass floating panels & dialogs for the Mako top menu bar.
//!
//! Every panel renders through the exact same `MenuShader` (`menu_glass.hlsl`) + `DCompContext` +
//! `CaptureSource` material as the Dock and context menus, with automatic CPU layered fallback,
//! smooth hover highlights, draggable sliders, keyboard navigation, and seamless top-bar
//! horizontal menu scrubbing.

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use shell_core::calendar::{
    CalendarData, Date, DateTime, ItemId, LiveTimer, Runtime, Section, TimeOfDay, UpcomingEvent,
    active_timers, calendar_strings, next_timer_tick_ms, upcoming_events,
};
use shell_core::i18n::fill;
use shell_core::{
    BatteryStatus, CalendarMonth, ControlCenterState, DockTheme, DockThemeMode, IconBitmap,
    Language, MediaPlaybackState, NetworkKind, NetworkStatus, PowerMode, ScreenRect,
    SpotlightAction, SpotlightEntry, SpotlightItem, SpotlightItemKind, TopBarItemId, TrayIconEntry,
    build_spotlight_results, format_calendar_heading, format_event_when, format_remaining_time,
    ui_strings,
};
use shell_ui::{AnchorPlacement, GlassMenuEntry, GlassMenuIcon, RectF, compute_menu_origin};
use windows::Win32::Foundation::{
    COLORREF, HANDLE, HWND, LPARAM, LRESULT, POINT, SIZE, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
};
use windows::Win32::Graphics::Dwm::{DWMWA_TRANSITIONS_FORCEDISABLED, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION, GetDC, ReleaseDC, ValidateRect,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_APPS, VK_BROWSER_BACK,
    VK_BROWSER_FORWARD, VK_CONTROL, VK_DOWN, VK_END, VK_ESCAPE, VK_F5, VK_F10, VK_HOME, VK_LEFT,
    VK_MENU, VK_NEXT, VK_OEM_4, VK_OEM_6, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE,
    VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GWLP_USERDATA, GetForegroundWindow, GetWindowLongPtrW, HTTRANSPARENT,
    HWND_TOPMOST, IDC_ARROW, KillTimer, LoadCursorW, MSG, MWMO_INPUTAVAILABLE,
    MsgWaitForMultipleObjectsEx, PostMessageW, QS_ALLINPUT, RegisterClassExW,
    SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetForegroundWindow, SetTimer,
    SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    ULW_ALPHA, UpdateLayeredWindow, WA_INACTIVE, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WM_ACTIVATE,
    WM_CANCELMODE, WM_CHAR, WM_CLOSE, WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCHITTEST, WM_PAINT, WM_RBUTTONDOWN,
    WM_SYSKEYDOWN, WM_TIMER, WM_XBUTTONDOWN, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use mako_ui::ThemeTokens;
use mako_ui::motion::spring_substep;
use mako_ui::widgets::state::Modifiers as UiModifiers;
use mako_ui::widgets::text_field::{FieldEvent, TextField};

use self::page_turn::{PageLeft, PagePicture, picture_of};
use crate::app_kit::clipboard::SystemClipboard;
use crate::app_kit::input::to_ui_key;
use crate::display_clock::DisplayClock;
use crate::dock_capture::CaptureSource;
use crate::gdi_dib::DibSurface;
use crate::glass_ink::{GlassInk, MENU, POPOVER, Reach, SHEET, TILES};
use crate::glass_menu::gpu::{
    Easing, GlassArrow, GlassDrop, GlassFace, GlassFuse, GlassText, GlassTile, MAX_GLASS_TILES, MenuMaterial,
    MenuShader, TileFlow, as_picture,
};
use crate::glass_menu::{
    CLOSE_FADE_DURATION, GlassBackdropContext, GlassMenuOutcome, HighResTimer, LiquidMorphFrame, OPEN_FADE_DURATION,
    WM_APP_DISMISS_POPUP, close_fade_alpha, compute_fade_morph_frame, open_fade_alpha,
    park_foreground_for_next_popup, primary_refresh_period, show_glass_menu_with_scrub,
};
use crate::live_backdrop::WM_APP_LIVE_FRAME;
use crate::menu_bar_icons::{
    blend_over, draw_battery_icon, mako_logo, draw_search_icon, draw_wifi,
    plot_ink_pixel, premul_argb, sd_rounded_box,
};
use crate::menu_bar_window::BarScrubTarget;
use crate::menu_styler::MenuPalette;
use crate::msg_wait::{Pump, pump_for_frame, wait_and_pump};
use crate::panel_glyphs::{self, PanelGlyph};
use crate::probe_dwm_visual::set_excluded_from_live_preview;
use crate::system_status::{
    LocalClockNow, MediaCommand, MediaWatcher, SystemInfoSnapshot, connect_wifi_network,
    copy_text_to_clipboard, force_terminate_pid, open_shell_target, send_media_command,
    set_bluetooth_enabled, set_dnd_enabled, set_master_mute, set_master_volume,
    set_monitor_brightness, set_power_mode, set_wifi_enabled, trigger_windows_notification_center,
};
use crate::system_tray::{
    TrayAction, invoke_tray_icon, open_native_tray_overflow, query_tray_icons,
};
use crate::tracker::Front;
use crate::win_anim::gaps::{Gaps, Part};
use crate::ui_text::{self, Align, TextStyle};

#[path = "../page_turn.rs"]
mod page_turn;
#[path = "../stack_panel.rs"]
mod stack_panel;
pub use stack_panel::show_stack_panel;

#[path = "../launcher_panel.rs"]
mod launcher_panel;
#[path = "../control_center/mod.rs"]
mod control_center;
use control_center::ControlCenterPanel;
pub use control_center::show_control_center_panel;
use launcher_panel::cover::Dye;
pub use launcher_panel::{LauncherOpening, show_launcher_panel};

/// Result returned by top-bar and Dock popover panels (supporting live menu scrubbing & actions).
#[derive(Debug, Clone, PartialEq)]
pub enum PanelOutcome {
    Closed,
    ScrubTo(TopBarItemId),
    NavigateHorizontal(i32),
    OpenFinderFolder(String),
    LaunchApp(String),
    RemoveStack(String),
    SpotlightAction(SpotlightAction),
    Power(PowerAction),
}

/// What the launcher's power page does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerAction {
    Lock,
    Sleep,
    Restart,
    ShutDown,
    SignOut,
}

/// Live app entry displayed in the Force Quit modal.
#[derive(Debug, Clone)]
pub struct ForceQuitAppEntry {
    pub app_id: String,
    pub name: String,
    pub pid: u32,
    pub window_count: usize,
}

mod canvas;
mod host;
mod motion;

use canvas::*;
use host::*;
use motion::*;

// ---------------------------------------------------------------------------
// Generic Modal Tidal Glass Panel Runner
// ---------------------------------------------------------------------------

trait GlassPanelController {
    fn size_dip(&self) -> (f32, f32);
    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>);
    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction;
    fn on_release(&mut self, _lx: f32, _ly: f32) -> PanelAction {
        PanelAction::None
    }
    fn on_navigate_history(&mut self, _delta: i32) -> PanelAction {
        PanelAction::None
    }
    fn on_right_click(&mut self, _lx: f32, _ly: f32) -> PanelAction {
        PanelAction::None
    }
    /// Called after the user selects an item from a `PanelAction::ContextMenu` popup.
    fn on_context_menu(&mut self, _id: u32) -> PanelAction {
        PanelAction::None
    }
    fn on_wheel(&mut self, _delta_lines: f32) -> bool {
        false
    }
    fn on_drag(&mut self, _lx: f32, _ly: f32) -> bool {
        false
    }
    /// Drag variant returning the dirty card-local region so slider drags only redraw and upload
    /// their own module.
    fn drag_dirty(&mut self, lx: f32, ly: f32) -> ContentDirty {
        if self.on_drag(lx, ly) {
            ContentDirty::All
        } else {
            ContentDirty::None
        }
    }
    fn on_drag_end(&mut self) {}
    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 {
            PanelAction::Close(PanelOutcome::Closed)
        } else {
            PanelAction::None
        }
    }
    fn on_char(&mut self, _ch: char) -> bool {
        false
    }
    fn on_timer(&mut self) -> bool {
        false
    }
    /// How long until the panel's next `on_timer`, asked again after each one so a panel can
    /// time its ticks (the clock, to the turn of the second); `None` sets no timer.
    fn wants_timer_ms(&self) -> Option<u32> {
        None
    }
    /// Asked after every message: in how many milliseconds `on_alarm` is wanted, once. A new
    /// answer takes the place of the last one; `None` leaves it be.
    fn alarm(&mut self) -> Option<u32> {
        None
    }
    /// The time asked for with `alarm` has come; whether to redraw.
    fn on_alarm(&mut self) -> bool {
        false
    }
    /// Hands the panel a way to wake itself from another thread: `on_wake` then runs on the
    /// panel's own. Panels that watch nothing ignore it.
    fn wake_with(&mut self, _wake: PanelWake) {}
    /// Something the panel watches changed (`wake_with`); whether to redraw.
    fn on_wake(&mut self) -> bool {
        false
    }
    fn supports_scrub(&self) -> bool {
        true
    }
    /// The panel's corner radius: concentric with its inner modules, as macOS draws them.
    fn corner_radius_dip(&self) -> f32 {
        16.0
    }
    /// The panel's glass as separate pieces, in pixels from the card's top-left, written into
    /// `out`; returns how many. None, the default, keeps one card of glass.
    fn glass_tiles(&self, _out: &mut [GlassTile; MAX_GLASS_TILES]) -> usize {
        0
    }
    /// Which of the glass pieces (`0` when it is one) is of a colour of its own, and which: its
    /// red, green and blue, and how much of it there is.
    fn glass_dye(&self) -> Option<(usize, [f32; 4])> {
        None
    }
    /// How the glass pieces flow together while they pour out or gather back
    /// (`MenuMaterial::with_tile_flow`); the default keeps them apart.
    fn glass_flow(&self) -> TileFlow {
        TileFlow::default()
    }
    /// The card's glass while it pours out or gathers back, in pixels from the card's
    /// top-left; its content is drawn only inside it. `None`, the default, is the card itself.
    fn glass_body(&self) -> Option<GlassTile> {
        None
    }
    /// The arrow from the card to what it is about, in pixels from the card's top-left.
    fn glass_arrow(&self) -> Option<GlassArrow> {
        None
    }
    /// Whether its glass is a popover's, denser than a menu's.
    fn is_popover(&self) -> bool {
        false
    }
    /// How far the card has shrunk as it closes (`on_close`), or has yet to grow as it opens
    /// (`morphs_open`), its glass and all on it.
    fn glass_shrink(&self) -> Option<Shrink> {
        None
    }
    /// The part of the content that shows past the glass too (a name by the pointer), in pixels
    /// from the card's top-left.
    fn loose_part(&self) -> Option<UiRect> {
        None
    }
    /// The Dock this panel has grown out of and stays joined to, in pixels from the card's
    /// top-left (`MenuMaterial::with_fuse`); `None`, the default, is a panel on its own.
    fn glass_fuse(&self) -> Option<GlassFuse> {
        None
    }
    /// What lies on the glass of a panel with a `glass_fuse` (raised cards, the light under the
    /// pointer, a page turning), in pixels from the card's top-left.
    fn glass_face(&self) -> Option<GlassFace> {
        None
    }
    /// There is no GPU glass to draw it on: what the glass was to show, the panel draws.
    fn without_gpu(&mut self) {}
    /// Whether the content is drawn only inside `glass_body`. A panel whose glass moves it along
    /// (`GlassFuse::content`) draws it whole, once.
    fn clips_to_body(&self) -> bool {
        true
    }
    /// Opened by a key no window of Mako's heard, over whatever is in front: Windows would not
    /// give it the keyboard for the asking.
    fn insists_on_foreground(&self) -> bool {
        false
    }
    /// Where the card goes on screen, in place of beside the anchor.
    fn card_origin(&self) -> Option<(i32, i32)> {
        None
    }
    /// How far the window reaches past the card (left, top, right, bottom, in pixels), in place
    /// of just its shadow.
    fn window_pads(&self) -> Option<[i32; 4]> {
        None
    }
    /// Whether the panel's own closing motion ends in a fade; one that ends out of sight needs
    /// none.
    fn fades_closing(&self) -> bool {
        true
    }
    /// Whether a click at a point off the card is for a window of ours under it (the Dock).
    fn passes_click(&self, _lx: f32, _ly: f32) -> bool {
        false
    }
    /// Whether the panel's glass grows in by itself as it opens (in `animate`), in place of the
    /// fade in.
    fn morphs_open(&self) -> bool {
        false
    }
    /// Called once before the panel first shows; `animated` is false when it opens at once
    /// (scrubbing from another panel). `card` is the card's top-left on screen.
    fn on_open(&mut self, _animated: bool, _card: (i32, i32)) {}
    /// Its window has come up, in front of everything.
    fn on_shown(&mut self) {}
    /// The page just turned away from, once: its picture is taken before the next is drawn, and
    /// goes on being shown as `GlassFace::going` says.
    fn page_left(&mut self) -> Option<PageLeft> {
        None
    }
    /// Starts the panel's own closing motion, which `animate` plays; how long it lasts in
    /// seconds, the panel fading out over its end. `None`, the default, just fades out.
    fn on_close(&mut self) -> Option<f32> {
        None
    }
    /// The pointer moved to `pt` (card pixels), or left the card (`None`).
    fn on_hover(&mut self, _pt: Option<(f32, f32)>) {}
    /// Advances the panel's own animations by `dt` seconds.
    fn animate(&mut self, _dt: f32) {}
    /// Advances animations by `dt` seconds and reports which CPU-drawn content region changed
    /// (`ContentDirty::None` for pure-GPU tile/morph frames; `ContentDirty::Rect` for partial
    /// module redraws & `D3D11_BOX` uploads).
    fn animate_dirty(&mut self, dt: f32) -> ContentDirty {
        self.animate(dt);
        ContentDirty::All
    }
    /// Whether the panel's own animations still need frames; `false` once they have settled.
    fn is_animating(&self) -> bool {
        false
    }
}


mod agenda;
mod battery;
mod clipboard;
mod clock;
mod dialogs;
mod emoji;
mod network;
mod now_playing;
mod place;
mod pour;
mod query_field;
mod spotlight;
mod tray;

#[cfg(test)]
pub(crate) use tests::render_compact_alert_cpu_bgra;
#[cfg(test)]
mod tests;

pub use agenda::show_live_agenda_timer_panel;
pub use battery::show_battery_panel;
pub(crate) use clipboard::{ClipAsk, show_clipboard_panel};
pub use clock::show_clock_calendar_panel;
pub use dialogs::{
    Answer, WelcomeOutcome, show_about_mako_dialog, show_allow_tools_dialog, show_choice_dialog,
    show_confirm_dialog, show_confirm_dialog_styled, show_force_quit_dialog, show_info_card_dialog, show_welcome_dialog,
};
pub use emoji::prepare_emoji_picker;
pub(crate) use emoji::show_emoji_picker;
pub use network::show_network_panel;
pub use now_playing::show_now_playing_panel;
pub use spotlight::show_spotlight_search;
use spotlight::{current_ui_modifiers, draw_result_badge, rgb_from_u32, spotlight_now_snapshot};
pub use tray::show_tray_panel;

// ===========================================================================
