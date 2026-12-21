//! Control Center, as macOS 27 draws it: no panel behind, each module its own piece of Liquid
//! Glass on a grid of four columns (Wi-Fi, Bluetooth and Nearby Sharing as capsules, Now Playing,
//! four round ones, Focus, then Display and Sound across), and Edit Controls under it. A module
//! that has more (Wi-Fi, Bluetooth, Nearby Sharing, Focus, Display, Sound) opens into one sheet of
//! glass with its list, the others melting into it, and closes back the same way.
//!
//! It opens as one droplet of glass leaving the top bar under its icon, which blooms into a sheet
//! the grid's shape and splits into the modules, each module's content fading in as it parts; it
//! closes by melting them back into the droplet the icon takes in.

use super::*;
use crate::system_status::{
    open_cast_flyout, open_task_view, query_network_status, set_bluetooth_device_connected,
    set_default_audio_output, set_nearby_sharing,
};
use detail::RowAction;
use shell_core::{BluetoothKind, NearbySharing};

mod detail;
mod draw;
mod flow;

pub(super) use flow::Flow;

/// One grid cell's side, the gap between cells, and the step from one to the next (DIPs), as
/// measured on macOS 27 (63.5 pt cells, 11.5 pt apart).
pub(super) const CELL: f32 = 63.5;
pub(super) const GAP: f32 = 11.5;
pub(super) const PITCH: f32 = CELL + GAP;
/// The grid: four cells across, six down.
pub(super) const GRID_W: f32 = CELL * 4.0 + GAP * 3.0;
pub(super) const GRID_H: f32 = CELL * 6.0 + GAP * 5.0;
/// Edit Controls under the grid: this far below it, this tall, at least this wide.
const EDIT_GAP: f32 = 16.0;
const EDIT_H: f32 = 23.5;
const EDIT_W: f32 = 94.0;
/// The whole panel, Edit Controls included.
pub(super) const PANEL_H: f32 = GRID_H + EDIT_GAP + EDIT_H;
/// The corner of the four-wide modules and of Now Playing.
const WIDE_RADIUS: f32 = 22.0;
const MEDIA_RADIUS: f32 = 27.0;
/// The sheet a module opens into: its corners.
pub(super) const SHEET_RADIUS: f32 = 24.0;

/// Control Center's modules, each its own piece of glass, in reading order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Module {
    Wifi,
    Media,
    Bluetooth,
    Nearby,
    Stage,
    Mirror,
    Appearance,
    Capture,
    Focus,
    Display,
    Sound,
    Edit,
}

pub(super) const MODULES: usize = 12;

impl Module {
    pub(super) const ALL: [Self; MODULES] = [
        Self::Wifi,
        Self::Media,
        Self::Bluetooth,
        Self::Nearby,
        Self::Stage,
        Self::Mirror,
        Self::Appearance,
        Self::Capture,
        Self::Focus,
        Self::Display,
        Self::Sound,
        Self::Edit,
    ];

    /// Its cells: first column and row, then how many across and down.
    fn cells(self) -> (u8, u8, u8, u8) {
        match self {
            Self::Wifi => (0, 0, 2, 1),
            Self::Media => (2, 0, 2, 2),
            Self::Bluetooth => (0, 1, 2, 1),
            Self::Nearby => (0, 2, 2, 1),
            Self::Stage => (2, 2, 1, 1),
            Self::Mirror => (3, 2, 1, 1),
            Self::Appearance => (0, 3, 1, 1),
            Self::Capture => (1, 3, 1, 1),
            Self::Focus => (2, 3, 2, 1),
            Self::Display => (0, 4, 4, 1),
            Self::Sound => (0, 5, 4, 1),
            // Not on the grid: under it (`frame`).
            Self::Edit => (0, 6, 4, 1),
        }
    }

    /// Its place in DIPs from the panel's top-left, and its corner radius.
    pub(super) fn frame(self) -> (UiRect, f32) {
        if self == Self::Edit {
            let r = UiRect::new(
                (GRID_W - EDIT_W) * 0.5,
                GRID_H + EDIT_GAP,
                EDIT_W,
                EDIT_H,
            );
            return (r, EDIT_H * 0.5);
        }
        let (col, row, across, down) = self.cells();
        let w = CELL * f32::from(across) + GAP * f32::from(across - 1);
        let h = CELL * f32::from(down) + GAP * f32::from(down - 1);
        let r = UiRect::new(PITCH * f32::from(col), PITCH * f32::from(row), w, h);
        let radius = match self {
            Self::Media => MEDIA_RADIUS,
            Self::Display | Self::Sound => WIDE_RADIUS,
            // Capsules and circles.
            _ => h * 0.5,
        };
        (r, radius)
    }

    /// A capsule with a disc and two lines, which toggles from its disc and opens from its text.
    pub(super) fn is_capsule(self) -> bool {
        matches!(self, Self::Wifi | Self::Bluetooth | Self::Nearby | Self::Focus)
    }

    /// A round module of one glyph.
    pub(super) fn is_circle(self) -> bool {
        matches!(
            self,
            Self::Stage | Self::Mirror | Self::Appearance | Self::Capture
        )
    }

    /// What it opens into, if it has more to show.
    pub(super) fn detail(self) -> Option<Detail> {
        Some(match self {
            Self::Wifi => Detail::Wifi,
            Self::Bluetooth => Detail::Bluetooth,
            Self::Nearby => Detail::Nearby,
            Self::Focus => Detail::Focus,
            Self::Display => Detail::Display,
            Self::Sound => Detail::Sound,
            _ => return None,
        })
    }
}

/// A module opened into its list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Detail {
    Wifi,
    Bluetooth,
    Nearby,
    Focus,
    Display,
    Sound,
}

impl Detail {
    /// The module it opens from, and closes back into.
    pub(super) fn module(self) -> Module {
        match self {
            Self::Wifi => Module::Wifi,
            Self::Bluetooth => Module::Bluetooth,
            Self::Nearby => Module::Nearby,
            Self::Focus => Module::Focus,
            Self::Display => Module::Display,
            Self::Sound => Module::Sound,
        }
    }
}

/// The round buttons inside modules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Button {
    Previous,
    PlayPause,
    Next,
    Output,
    Mute,
}

impl Button {
    pub(super) const ALL: [Self; 5] = [
        Self::Previous,
        Self::PlayPause,
        Self::Next,
        Self::Output,
        Self::Mute,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DragSlider {
    None,
    Brightness,
    Volume,
}

/// What the pointer went down on, acted on when it comes up over the same thing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hit {
    /// A capsule's disc: its toggle.
    Disc(Module),
    /// A module's body: a circle's action, or a capsule's text (which opens its list).
    Body(Module),
    Button(Button),
    /// A row of the open list.
    Row(usize),
    /// The open list's switch.
    Switch,
}

/// What has the keyboard: one of these at a time, drawn with a ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Focus {
    Module(Module),
    Button(Button),
    Row(usize),
    Switch,
}

/// Wi-Fi networks found for the open list: `None` while still looking.
type Scan = Arc<std::sync::Mutex<Option<NetworkStatus>>>;

pub(super) struct ControlCenterPanel {
    pub(super) state: ControlCenterState,
    pub(super) theme_mode: DockThemeMode,
    pub(super) hmon_raw: isize,
    pub(super) lang: Language,
    pub(super) dragging_slider: DragSlider,
    /// Pixels per DIP, from the last draw: the layout follows it.
    pub(super) scale: f32,
    pub(super) modules: [Motion; MODULES],
    pub(super) buttons: [Motion; 5],
    pub(super) brightness_shown: Spring,
    pub(super) volume_shown: Spring,
    /// The sliders thicken under the pointer or a drag (`0..=1`).
    pub(super) brightness_grow: Spring,
    pub(super) volume_grow: Spring,
    /// The Appearance glyph between light (0) and dark (1).
    pub(super) night: Spring,
    /// The top-bar icon on screen (its bottom center), which the glass pours out of.
    pub(super) icon: Option<(i32, i32)>,
    /// The icon's bottom center in card pixels, once the panel is placed (`on_open`).
    pub(super) source: Option<(f32, f32)>,
    pub(super) flow: Flow,
    pub(super) media_watch: Option<MediaWatcher>,
    pub(super) cover_cache: Option<CachedCoverArt>,
    /// Drawn with no glass shader: modules paint a card of their own.
    pub(super) plain: bool,
    /// The list open, or last open while it closes.
    pub(super) detail: Option<Detail>,
    /// 0 the grid, 1 the list open: a spring between.
    pub(super) expand: Spring,
    /// Under the pointer in the open list.
    pub(super) row_hover: Option<usize>,
    pub(super) rows_hover: Spring,
    pub(super) pressed: Option<Hit>,
    pub(super) focus: Option<Focus>,
    /// Whether the focus ring shows: only once the keyboard moved it.
    pub(super) focus_shown: bool,
    pub(super) scan: Option<Scan>,
    /// The networks the last scan found.
    pub(super) networks: Option<NetworkStatus>,
    pub(super) wake: Option<PanelWake>,
}

impl ControlCenterPanel {
    /// The droplet each module pours out as, and gathers back into (DIPs across).
    pub(super) const DROP: f32 = 14.0;
    pub(super) const DROP_END: f32 = 9.0;
    /// The farthest part of the glass sets off this long after the droplet leaves the bar.
    pub(super) const FLOW_STAGGER: f32 = 0.0625;
    /// How long a module takes to come to rest once it sets off.
    pub(super) const FLOW_SETTLE: f32 = 0.55;
    /// The last stretch of `FLOW_SETTLE` over which a spring is eased onto 1.
    pub(super) const FLOW_LAND: f32 = 0.15;
    /// How the glass grows tall, then wide: viscous springs (damping ratio, rad/s).
    pub(super) const FLOW_HEIGHT: (f32, f32) = (0.74, 18.4);
    pub(super) const FLOW_WIDTH: (f32, f32) = (0.76, 13.6);
    pub(super) const FLOW_WIDTH_LAG: f32 = 0.056;
    /// A module's content fades in over `INK_FADE` seconds as its glass parts from the sheet.
    pub(super) const INK_START: f32 = 0.27;
    pub(super) const INK_STAGGER: f32 = 0.07;
    pub(super) const INK_FADE: f32 = 0.2;
    pub(super) const INK_RISE: f32 = 8.0;
    /// While the glass is one sheet, each module reaches this far (DIPs) past its neighbours.
    pub(super) const SHEET_JOIN: f32 = 30.0;
    pub(super) const FLOW_SHEET_RADIUS: f32 = 26.0;
    /// How long the modules take to gather back into the icon as the panel closes.
    pub(super) const GATHER: f32 = 0.21;
    /// How near (DIPs) the modules melt together while they part or meet.
    pub(super) const BRIDGE: f32 = 22.0;
    /// The knob of the launcher's sliders (`draw_thin_slider`), which Control Center no longer has.
    pub(super) const KNOB: f32 = 8.0;
    /// A slider's track: this thick at rest, and this much thicker under the pointer.
    const TRACK: f32 = 4.0;
    const TRACK_GROW: f32 = 2.0;
    /// The keyboard's steps along a slider.
    const SLIDER_STEP: u8 = 6;

    pub(super) fn new(
        state: ControlCenterState,
        theme_mode: DockThemeMode,
        hmon_raw: isize,
        lang: Language,
    ) -> Self {
        let mut modules = [Motion::default(); MODULES];
        let brightness = f32::from(state.brightness.unwrap_or(100).min(100)) / 100.0;
        let volume = Self::shown_volume(&state);
        let mut panel = Self {
            state,
            theme_mode,
            hmon_raw,
            lang,
            dragging_slider: DragSlider::None,
            scale: 1.0,
            modules,
            buttons: [Motion::default(); 5],
            brightness_shown: Spring::at(brightness),
            volume_shown: Spring::at(volume),
            brightness_grow: Spring::default(),
            volume_grow: Spring::default(),
            night: Spring::at(if theme_mode.is_dark() { 1.0 } else { 0.0 }),
            icon: None,
            source: None,
            flow: Flow::Rest,
            media_watch: None,
            cover_cache: None,
            plain: false,
            detail: None,
            expand: Spring::default(),
            row_hover: None,
            rows_hover: Spring::default(),
            pressed: None,
            focus: None,
            focus_shown: false,
            scan: None,
            networks: None,
            wake: None,
        };
        for module in Module::ALL {
            modules[module as usize] = Motion::new(panel.is_on(module));
        }
        panel.modules = modules;
        panel
    }

    /// Whether a module that toggles is on now.
    pub(super) fn is_on(&self, module: Module) -> bool {
        let s = &self.state;
        match module {
            Module::Wifi if s.wifi_supported => s.wifi_enabled,
            Module::Wifi => s.ethernet_connected,
            Module::Bluetooth => s.bluetooth_enabled,
            Module::Nearby => matches!(
                s.nearby_sharing,
                NearbySharing::MyDevices | NearbySharing::Everyone
            ),
            Module::Focus => s.dnd_enabled,
            Module::Appearance => self.theme_mode.is_dark(),
            _ => false,
        }
    }

    /// Shows `mode` as the Appearance module's: on when dark, its glyph morphing there.
    pub(super) fn set_theme_mode(&mut self, mode: DockThemeMode) {
        self.theme_mode = mode;
        self.modules[Module::Appearance as usize].set_on(mode.is_dark());
        self.night.target = if mode.is_dark() { 1.0 } else { 0.0 };
    }

    pub(super) fn media_command(&self, cmd: MediaCommand) {
        send_media_command(cmd);
        if let Some(watch) = &self.media_watch {
            watch.kick();
        }
    }

    pub(super) fn refresh_media(&mut self) -> bool {
        match self.media_watch.as_ref().and_then(MediaWatcher::take) {
            Some(media) if media != self.state.media => {
                self.state.media = media;
                self.cover_cache = None;
                true
            }
            _ => false,
        }
    }

    pub(super) fn shown_volume(state: &ControlCenterState) -> f32 {
        if state.muted {
            0.0
        } else {
            f32::from(state.volume.min(100)) / 100.0
        }
    }

    /// `r` (DIPs) in card pixels, its edges on whole pixels so it is as sharp at 150% as at 100%.
    pub(super) fn snap(&self, r: UiRect) -> UiRect {
        let s = self.scale;
        let (x0, y0) = ((r.x * s).round(), (r.y * s).round());
        let (x1, y1) = ((r.right() * s).round(), (r.bottom() * s).round());
        UiRect::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// The module's rectangle in card pixels, and its corner radius in pixels.
    pub(super) fn tile_px(&self, module: Module) -> (UiRect, f32) {
        let (r, radius) = module.frame();
        let px = self.snap(r);
        (px, (radius * self.scale).min(px.w * 0.5).min(px.h * 0.5))
    }

    /// A capsule's disc: its center and radius, in card pixels.
    pub(super) fn disc(&self, module: Module) -> (f32, f32, f32) {
        let (r, _) = self.tile_px(module);
        let radius = 17.25 * self.scale;
        (r.x + 14.0 * self.scale + radius, r.cy(), radius)
    }

    /// A capsule's disc, as a square to hit.
    fn disc_rect(&self, module: Module) -> UiRect {
        let (cx, cy, radius) = self.disc(module);
        let reach = radius + 4.0 * self.scale;
        UiRect::new(cx - reach, cy - reach, reach * 2.0, reach * 2.0)
    }

    /// The brightness slider's track (where it is drawn), in card pixels: in its module, or in the
    /// open Display list.
    pub(super) fn bright_line(&self) -> UiRect {
        if self.detail == Some(Detail::Display) && self.expand.target > 0.5 {
            return self.detail_slider_line();
        }
        let (r, _) = self.tile_px(Module::Display);
        let s = self.scale;
        UiRect::new(r.x + 35.5 * s, r.y + 40.0 * s, r.w - 76.0 * s, 0.0)
    }

    /// The volume slider's track, in card pixels.
    pub(super) fn vol_line(&self) -> UiRect {
        if self.detail == Some(Detail::Sound) && self.expand.target > 0.5 {
            return self.detail_slider_line();
        }
        let (r, _) = self.tile_px(Module::Sound);
        let s = self.scale;
        UiRect::new(r.x + 39.0 * s, r.y + 40.0 * s, r.w - 89.0 * s, 0.0)
    }

    /// A slider's hit area around its track `line`: its full length, a finger tall.
    fn grab(&self, line: UiRect) -> UiRect {
        let s = self.scale;
        UiRect::new(line.x - 6.0 * s, line.y - 12.0 * s, line.w + 12.0 * s, 24.0 * s)
    }

    pub(super) fn bright_track(&self) -> UiRect {
        self.grab(self.bright_line())
    }

    pub(super) fn vol_track(&self) -> UiRect {
        self.grab(self.vol_line())
    }

    /// How thick a track is drawn, `grow` (`0..=1`) of the way to its thickest.
    pub(super) fn track_thickness(&self, grow: f32) -> f32 {
        (Self::TRACK + Self::TRACK_GROW * grow) * self.scale
    }

    /// A round button's square, in card pixels.
    pub(super) fn button_rect(&self, button: Button) -> UiRect {
        let s = self.scale;
        let square =
            |cx: f32, cy: f32, side: f32| UiRect::new(cx - side * 0.5, cy - side * 0.5, side, side);
        match button {
            Button::Previous | Button::PlayPause | Button::Next => {
                let (r, _) = self.tile_px(Module::Media);
                let step = match button {
                    Button::Previous => -1.0,
                    Button::PlayPause => 0.0,
                    _ => 1.0,
                };
                square(r.cx() + step * 40.5 * s, r.y + 108.5 * s, 34.0 * s)
            }
            Button::Output => {
                let (r, _) = self.tile_px(Module::Sound);
                square(r.right() - 28.5 * s, r.y + 41.5 * s, 26.0 * s)
            }
            Button::Mute => {
                let (r, _) = self.tile_px(Module::Sound);
                square(r.x + 23.0 * s, r.y + 40.0 * s, 26.0 * s)
            }
        }
    }

    /// The value (`0..=100`) under `lx` along the track `line`.
    pub(super) fn slider_value(line: UiRect, lx: f32) -> u8 {
        let span = line.w.max(1.0);
        (((lx - line.x) / span).clamp(0.0, 1.0) * 100.0).round() as u8
    }

    pub(super) fn set_brightness(&mut self, pct: u8) -> bool {
        if self.state.brightness.is_none() || self.state.brightness == Some(pct) {
            return false;
        }
        self.state.brightness = Some(pct);
        self.brightness_shown.target = f32::from(pct) / 100.0;
        set_monitor_brightness(self.hmon_raw, pct);
        true
    }

    pub(super) fn set_volume(&mut self, pct: u8) -> bool {
        if self.state.volume == pct && !self.state.muted {
            return false;
        }
        self.state.volume = pct;
        self.state.muted = pct == 0;
        self.volume_shown.target = Self::shown_volume(&self.state);
        set_master_volume(pct);
        true
    }

    pub(super) fn apply_slider_at(&mut self, lx: f32) -> bool {
        match self.dragging_slider {
            DragSlider::Brightness => self.set_brightness(Self::slider_value(self.bright_line(), lx)),
            DragSlider::Volume => self.set_volume(Self::slider_value(self.vol_line(), lx)),
            DragSlider::None => false,
        }
    }

    /// Whether the grid takes the pointer now: not while a list is open or opening.
    pub(super) fn grid_live(&self) -> bool {
        self.expand.target < 0.5 && self.expand.value < 0.5
    }

    /// Whether the open list takes the pointer now.
    pub(super) fn detail_live(&self) -> bool {
        self.detail.is_some() && self.expand.target > 0.5 && self.expand.value > 0.5
    }

    /// What is under `(lx, ly)` in card pixels.
    pub(super) fn hit(&self, lx: f32, ly: f32) -> Option<Hit> {
        if self.detail_live() {
            if self.switch_rect().is_some_and(|r| r.contains(lx, ly)) {
                return Some(Hit::Switch);
            }
            return self.row_at(lx, ly).map(Hit::Row);
        }
        if !self.grid_live() {
            return None;
        }
        if let Some(button) = Button::ALL
            .into_iter()
            .find(|&b| self.button_rect(b).contains(lx, ly))
        {
            return Some(Hit::Button(button));
        }
        let module = Module::ALL
            .into_iter()
            .find(|&m| self.tile_px(m).0.contains(lx, ly))?;
        if module.is_capsule() && self.disc_rect(module).contains(lx, ly) {
            return Some(Hit::Disc(module));
        }
        Some(Hit::Body(module))
    }

    /// Toggles a capsule from its disc.
    fn toggle(&mut self, module: Module) -> PanelAction {
        match module {
            Module::Wifi if !self.state.wifi_supported => {
                // Nothing to toggle on a wired-only PC: its network settings instead.
                open_shell_target("ms-settings:network-ethernet");
                PanelAction::Close(PanelOutcome::Closed)
            }
            Module::Wifi => {
                self.state.wifi_enabled = !self.state.wifi_enabled;
                set_wifi_enabled(self.state.wifi_enabled);
                self.modules[Module::Wifi as usize].set_on(self.state.wifi_enabled);
                PanelAction::Redraw
            }
            Module::Bluetooth if !self.state.bluetooth_available => {
                open_shell_target("ms-settings:bluetooth");
                PanelAction::Close(PanelOutcome::Closed)
            }
            Module::Bluetooth => {
                self.state.bluetooth_enabled = !self.state.bluetooth_enabled;
                set_bluetooth_enabled(self.state.bluetooth_enabled);
                self.modules[Module::Bluetooth as usize].set_on(self.state.bluetooth_enabled);
                PanelAction::Redraw
            }
            Module::Nearby if self.state.nearby_sharing == NearbySharing::Unavailable => {
                open_shell_target("ms-settings:crossdevice");
                PanelAction::Close(PanelOutcome::Closed)
            }
            Module::Nearby => {
                let next = if self.is_on(Module::Nearby) {
                    NearbySharing::Off
                } else {
                    NearbySharing::MyDevices
                };
                self.set_nearby(next);
                PanelAction::Redraw
            }
            Module::Focus => {
                self.state.dnd_enabled = !self.state.dnd_enabled;
                set_dnd_enabled(self.state.dnd_enabled);
                self.modules[Module::Focus as usize].set_on(self.state.dnd_enabled);
                PanelAction::Redraw
            }
            _ => PanelAction::None,
        }
    }

    pub(super) fn set_nearby(&mut self, to: NearbySharing) {
        self.state.nearby_sharing = to;
        set_nearby_sharing(to);
        let on = self.is_on(Module::Nearby);
        self.modules[Module::Nearby as usize].set_on(on);
    }

    /// Flips light and dark; dynamic or not stays as Settings has it.
    fn flip_theme(&mut self) -> PanelAction {
        let next = match self.theme_mode {
            DockThemeMode::Light => DockThemeMode::Dark,
            DockThemeMode::Dark => DockThemeMode::Light,
            DockThemeMode::DynamicLight => DockThemeMode::DynamicDark,
            DockThemeMode::DynamicDark => DockThemeMode::DynamicLight,
        };
        self.set_theme_mode(next);
        // Applied at once, the panel staying open to try the next look.
        PanelAction::SetTheme(next)
    }

    /// What a module's body does: a circle's action, or a capsule's (or a slider's title) list.
    fn activate(&mut self, module: Module) -> PanelAction {
        match module {
            Module::Stage => {
                open_task_view();
                PanelAction::Close(PanelOutcome::Closed)
            }
            Module::Mirror => {
                open_cast_flyout();
                PanelAction::Close(PanelOutcome::Closed)
            }
            Module::Capture => {
                // Once the panel has gathered away, so the screenshot does not take it.
                let _ = std::thread::Builder::new()
                    .name("mako-screen-clip".to_string())
                    .spawn(|| {
                        std::thread::sleep(Duration::from_millis(360));
                        open_shell_target("ms-screenclip:");
                    });
                PanelAction::Close(PanelOutcome::Closed)
            }
            Module::Appearance => self.flip_theme(),
            Module::Media | Module::Edit => PanelAction::None,
            _ => match module.detail() {
                Some(detail) => {
                    self.open_detail(detail);
                    PanelAction::Redraw
                }
                None => PanelAction::None,
            },
        }
    }

    fn press_button(&mut self, button: Button) -> PanelAction {
        match button {
            Button::Mute => {
                self.state.muted = !self.state.muted;
                self.volume_shown.target = Self::shown_volume(&self.state);
                set_master_mute(self.state.muted);
                PanelAction::Redraw
            }
            Button::Output => {
                self.open_detail(Detail::Sound);
                PanelAction::Redraw
            }
            Button::Previous => {
                self.media_command(MediaCommand::Previous);
                PanelAction::Redraw
            }
            Button::PlayPause => {
                // Shown at once; the watcher confirms it once the player has acted.
                self.state.media.playing = !self.state.media.playing;
                self.media_command(MediaCommand::PlayPause);
                PanelAction::Redraw
            }
            Button::Next => {
                self.media_command(MediaCommand::Next);
                PanelAction::Redraw
            }
        }
    }

    /// Does what `hit` stands for.
    pub(super) fn act(&mut self, hit: Hit) -> PanelAction {
        match hit {
            Hit::Disc(module) => self.toggle(module),
            Hit::Body(module) if module.is_capsule() && !self.has_list(module) => {
                self.toggle(module)
            }
            Hit::Body(module) => self.activate(module),
            Hit::Button(button) => {
                let media = matches!(
                    button,
                    Button::Previous | Button::PlayPause | Button::Next
                );
                if media && !self.state.media.active {
                    return PanelAction::None;
                }
                self.press_button(button)
            }
            Hit::Row(index) => self.act_on_row(index),
            Hit::Switch => self.flip_switch(),
        }
    }

    /// Whether a capsule's text opens a list on this PC.
    fn has_list(&self, module: Module) -> bool {
        match module {
            Module::Wifi => self.state.wifi_supported,
            Module::Bluetooth => self.state.bluetooth_available,
            Module::Nearby => self.state.nearby_sharing != NearbySharing::Unavailable,
            _ => module.detail().is_some(),
        }
    }

    /// What the keyboard moves through, in order, in the view shown now.
    pub(super) fn focus_order(&self) -> Vec<Focus> {
        if self.detail.is_some() && self.expand.target > 0.5 {
            let mut order = Vec::new();
            if self.switch_rect().is_some() {
                order.push(Focus::Switch);
            }
            order.extend(
                self.detail_rows()
                    .iter()
                    .enumerate()
                    .filter(|(_, row)| row.action != RowAction::None)
                    .map(|(i, _)| Focus::Row(i)),
            );
            return order;
        }
        let mut order = Vec::new();
        for module in Module::ALL {
            match module {
                Module::Media => {
                    if self.state.media.active {
                        order.push(Focus::Button(Button::Previous));
                        order.push(Focus::Button(Button::PlayPause));
                        order.push(Focus::Button(Button::Next));
                    }
                }
                Module::Edit => {}
                Module::Display if self.state.brightness.is_none() => {}
                Module::Sound => {
                    order.push(Focus::Module(Module::Sound));
                    order.push(Focus::Button(Button::Output));
                }
                _ => order.push(Focus::Module(module)),
            }
        }
        order
    }

    /// Moves the keyboard's focus `step` places along `focus_order`, round the ends.
    pub(super) fn move_focus(&mut self, step: i32) {
        let order = self.focus_order();
        if order.is_empty() {
            self.focus = None;
            return;
        }
        let at = self
            .focus
            .and_then(|f| order.iter().position(|&o| o == f));
        let len = order.len() as i32;
        let next = match at {
            Some(i) => (i as i32 + step).rem_euclid(len),
            None if step < 0 => len - 1,
            None => 0,
        };
        self.focus = Some(order[next as usize]);
        self.focus_shown = true;
    }

    /// The focused control's rectangle and corner radius, in card pixels, for its ring.
    pub(super) fn focus_rect(&self) -> Option<(UiRect, f32)> {
        if !self.focus_shown {
            return None;
        }
        Some(match self.focus? {
            Focus::Module(m) => self.tile_px(m),
            Focus::Button(b) => {
                let r = self.button_rect(b);
                (r, r.w * 0.5)
            }
            Focus::Row(i) => (self.row_rect(i)?, 8.0 * self.scale),
            Focus::Switch => {
                let r = self.switch_rect()?;
                (r, r.h * 0.5)
            }
        })
    }

    /// A slider's keyboard step, `dir` -1 or 1.
    fn step_slider(&mut self, slider: DragSlider, dir: i32) -> bool {
        let step = |v: u8| -> u8 {
            let v = i32::from(v) + dir * i32::from(Self::SLIDER_STEP);
            v.clamp(0, 100) as u8
        };
        match slider {
            DragSlider::Brightness => match self.state.brightness {
                Some(v) => self.set_brightness(step(v)),
                None => false,
            },
            DragSlider::Volume => {
                let from = if self.state.muted { 0 } else { self.state.volume };
                self.set_volume(step(from))
            }
            DragSlider::None => false,
        }
    }

    /// What the focused control's slider is, if it has one.
    fn focused_slider(&self) -> DragSlider {
        match self.focus {
            Some(Focus::Module(Module::Display)) => DragSlider::Brightness,
            Some(Focus::Module(Module::Sound)) => DragSlider::Volume,
            Some(Focus::Row(i)) => match self.detail_rows().get(i).map(|r| r.action) {
                Some(RowAction::Slider) if self.detail == Some(Detail::Display) => {
                    DragSlider::Brightness
                }
                Some(RowAction::Slider) => DragSlider::Volume,
                _ => DragSlider::None,
            },
            _ => DragSlider::None,
        }
    }

    /// What Enter or Space does on the focused control.
    fn activate_focus(&mut self) -> PanelAction {
        match self.focus {
            Some(Focus::Module(m)) if m.is_capsule() => self.toggle(m),
            Some(Focus::Module(m @ (Module::Display | Module::Sound))) => {
                self.open_detail(m.detail().unwrap_or(Detail::Display));
                PanelAction::Redraw
            }
            Some(Focus::Module(m)) => self.activate(m),
            Some(Focus::Button(b)) => self.act(Hit::Button(b)),
            Some(Focus::Row(i)) => self.act_on_row(i),
            Some(Focus::Switch) => self.flip_switch(),
            None => PanelAction::None,
        }
    }

    /// Sets every hover target from the pointer at `pt` (card pixels).
    pub(super) fn hover_at(&mut self, pt: Option<(f32, f32)>) {
        let inside = |r: UiRect| pt.is_some_and(|(x, y)| r.contains(x, y));
        let grid = self.grid_live();
        for module in Module::ALL {
            let over = grid && module != Module::Edit && inside(self.tile_px(module).0);
            self.modules[module as usize].hover.target = if over { 1.0 } else { 0.0 };
        }
        for button in Button::ALL {
            let over = grid && inside(self.button_rect(button));
            self.buttons[button as usize].hover.target = if over { 1.0 } else { 0.0 };
        }
        let live = self.detail_live();
        let bright = self.state.brightness.is_some()
            && (self.dragging_slider == DragSlider::Brightness
                || ((grid || (live && self.detail == Some(Detail::Display)))
                    && inside(self.bright_track())));
        self.brightness_grow.target = if bright { 1.0 } else { 0.0 };
        let volume = self.dragging_slider == DragSlider::Volume
            || ((grid || (live && self.detail == Some(Detail::Sound))) && inside(self.vol_track()));
        self.volume_grow.target = if volume { 1.0 } else { 0.0 };
        let row = if live {
            pt.and_then(|(x, y)| self.row_at(x, y))
                .filter(|&i| self.detail_rows()[i].action.hovers())
        } else {
            None
        };
        if row.is_some() {
            self.row_hover = row;
        }
        self.rows_hover.target = if row.is_some() { 1.0 } else { 0.0 };
    }

    pub(super) fn step_motion(&mut self, dt: f32) {
        self.flow.step(dt);
        for m in self.modules.iter_mut().chain(self.buttons.iter_mut()) {
            m.step(dt);
        }
        self.brightness_shown.step(dt, 520.0, 1.0);
        self.volume_shown.step(dt, 520.0, 1.0);
        self.brightness_grow.step(dt, 420.0, 1.0);
        self.volume_grow.step(dt, 420.0, 1.0);
        // The moon swells in with a little bounce.
        self.night.step(dt, 150.0, 0.72);
        // A list opens as heavy glass: a little overshoot, settled in about 0.4 s.
        self.expand.step(dt, 210.0, 0.82);
        self.rows_hover.step(dt, 520.0, 1.0);
        if self.expand.target == 0.0 && !self.expand.is_moving() {
            self.detail = None;
        }
    }

    pub(super) fn any_motion(&self) -> bool {
        self.flow.is_moving()
            || self
                .modules
                .iter()
                .chain(self.buttons.iter())
                .any(Motion::is_moving)
            || [
                self.brightness_shown,
                self.volume_shown,
                self.brightness_grow,
                self.volume_grow,
                self.night,
                self.expand,
                self.rows_hover,
            ]
            .iter()
            .any(Spring::is_moving)
    }
}

impl GlassPanelController for ControlCenterPanel {
    fn size_dip(&self) -> (f32, f32) {
        (GRID_W, PANEL_H)
    }

    fn corner_radius_dip(&self) -> f32 {
        SHEET_RADIUS
    }

    /// Opened only by a click, it keeps the bar's other items from opening under the pointer.
    fn supports_scrub(&self) -> bool {
        false
    }

    fn wake_with(&mut self, wake: PanelWake) {
        self.wake = Some(wake);
        if let Some(watch) = &self.media_watch {
            watch.on_change(move || wake.wake());
        }
    }

    fn on_wake(&mut self) -> bool {
        let media = self.refresh_media();
        let scanned = self.take_scan();
        media || scanned
    }

    fn glass_tiles(&self, out: &mut [GlassTile; MAX_GLASS_TILES]) -> usize {
        self.tiles_now(out)
    }

    fn without_gpu(&mut self) {
        self.plain = true;
    }

    fn glass_flow(&self) -> TileFlow {
        self.flow_now()
    }

    fn morphs_open(&self) -> bool {
        true
    }

    fn on_open(&mut self, animated: bool, card: (i32, i32)) {
        self.source = self
            .icon
            .map(|(x, y)| ((x - card.0) as f32, (y - card.1) as f32));
        self.flow = if animated {
            Flow::Opening(0.0)
        } else {
            Flow::Rest
        };
    }

    fn on_close(&mut self) -> Option<f32> {
        let from = Box::new(Module::ALL.map(|m| self.module_shape(m)));
        self.flow = Flow::Closing { elapsed: 0.0, from };
        Some(Self::GATHER)
    }

    fn on_hover(&mut self, pt: Option<(f32, f32)>) {
        self.hover_at(pt);
    }

    fn animate(&mut self, dt: f32) {
        self.step_motion(dt);
    }

    fn animate_dirty(&mut self, dt: f32) -> ContentDirty {
        let was_flowing = !matches!(self.flow, Flow::Rest);
        let before_ink = was_flowing && self.any_ink();
        let expanding = self.expand.is_moving();
        let before = self.look();
        self.step_motion(dt);
        if was_flowing || !matches!(self.flow, Flow::Rest) {
            return if !before_ink && !self.any_ink() {
                ContentDirty::None
            } else {
                ContentDirty::All
            };
        }
        if expanding || self.expand.is_moving() {
            return ContentDirty::All;
        }
        let after = self.look();
        self.dirty_between(&before, &after)
    }

    fn is_animating(&self) -> bool {
        self.any_motion()
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, _hover_pt: Option<(f32, f32)>) {
        self.scale = c.scale;
        self.draw_all(c);
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        self.focus_shown = false;
        let hit = self.hit(lx, ly);
        self.pressed = hit;
        match hit {
            Some(Hit::Disc(m) | Hit::Body(m)) if m != Module::Edit => {
                self.modules[m as usize].press.target = 1.0;
            }
            Some(Hit::Button(b)) => self.buttons[b as usize].press.target = 1.0,
            _ => {}
        }
        // A slider moves as soon as it is pressed, and follows the drag.
        let detail_slider = self.detail_live()
            && matches!(hit, Some(Hit::Row(i)) if self.detail_rows()[i].action == RowAction::Slider);
        let on_bright = self.state.brightness.is_some()
            && self.bright_track().contains(lx, ly)
            && (self.grid_live() || (detail_slider && self.detail == Some(Detail::Display)));
        let on_volume = self.vol_track().contains(lx, ly)
            && !matches!(hit, Some(Hit::Button(_)))
            && (self.grid_live() || (detail_slider && self.detail == Some(Detail::Sound)));
        if on_bright {
            self.pressed = None;
            self.dragging_slider = DragSlider::Brightness;
            self.brightness_grow.target = 1.0;
            self.apply_slider_at(lx);
            return PanelAction::Redraw;
        }
        if on_volume {
            self.pressed = None;
            self.dragging_slider = DragSlider::Volume;
            self.volume_grow.target = 1.0;
            self.apply_slider_at(lx);
            return PanelAction::Redraw;
        }
        if hit.is_none() && self.detail_live() && !self.sheet_px().contains(lx, ly) {
            // Beside the open list: back to the grid.
            self.close_detail();
            return PanelAction::Redraw;
        }
        PanelAction::Redraw
    }

    fn on_release(&mut self, lx: f32, ly: f32) -> PanelAction {
        let Some(pressed) = self.pressed.take() else {
            return PanelAction::Redraw;
        };
        // Released elsewhere: nothing happens.
        if self.hit(lx, ly) != Some(pressed) {
            return PanelAction::Redraw;
        }
        self.act(pressed)
    }

    fn on_drag(&mut self, lx: f32, _ly: f32) -> bool {
        self.apply_slider_at(lx)
    }

    fn drag_dirty(&mut self, lx: f32, _ly: f32) -> ContentDirty {
        if !self.apply_slider_at(lx) {
            return ContentDirty::None;
        }
        if self.detail_live() {
            return ContentDirty::All;
        }
        let pad = 10.0 * self.scale;
        match self.dragging_slider {
            DragSlider::Brightness => {
                ContentDirty::Rect(self.tile_px(Module::Display).0.inflate(pad))
            }
            DragSlider::Volume => ContentDirty::Rect(self.tile_px(Module::Sound).0.inflate(pad)),
            DragSlider::None => ContentDirty::All,
        }
    }

    fn on_drag_end(&mut self) {
        self.dragging_slider = DragSlider::None;
        self.brightness_grow.target = 0.0;
        self.volume_grow.target = 0.0;
        for m in self.modules.iter_mut().chain(self.buttons.iter_mut()) {
            m.press.target = 0.0;
        }
    }

    fn on_navigate_history(&mut self, delta: i32) -> PanelAction {
        // Back leaves an open list; there is nothing forward of the grid.
        if delta < 0 && self.detail.is_some() && self.expand.target > 0.5 {
            self.close_detail();
            return PanelAction::Redraw;
        }
        PanelAction::None
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 };
        match vk {
            v if v == VK_ESCAPE.0 => {
                if self.detail.is_some() && self.expand.target > 0.5 {
                    self.close_detail();
                    PanelAction::Redraw
                } else {
                    PanelAction::Close(PanelOutcome::Closed)
                }
            }
            v if v == VK_TAB.0 => {
                self.move_focus(if shift { -1 } else { 1 });
                PanelAction::Redraw
            }
            v if v == VK_DOWN.0 || v == VK_UP.0 => {
                // Up and down go on to the next control, a slider's too.
                self.move_focus(if v == VK_DOWN.0 { 1 } else { -1 });
                PanelAction::Redraw
            }
            v if v == VK_LEFT.0 || v == VK_RIGHT.0 => {
                let dir = if v == VK_RIGHT.0 { 1 } else { -1 };
                let slider = self.focused_slider();
                if slider != DragSlider::None {
                    self.focus_shown = true;
                    self.step_slider(slider, dir);
                } else {
                    self.move_focus(dir);
                }
                PanelAction::Redraw
            }
            v if v == VK_RETURN.0 || v == VK_SPACE.0 => {
                self.focus_shown = true;
                self.activate_focus()
            }
            _ => PanelAction::None,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show_control_center_panel(
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    hmon_raw: isize,
    theme: &DockTheme,
    dpi_scale: f32,
    state: ControlCenterState,
    lang: Language,
    backdrop: GlassBackdropContext<'_>,
    scrub_targets: &[BarScrubTarget],
    scrub_current: Option<TopBarItemId>,
    on_theme: &dyn Fn(DockThemeMode),
) -> PanelOutcome {
    let mut panel = ControlCenterPanel::new(state, theme.mode, hmon_raw, lang);
    // Its glass pours out of the icon it opened from (`anchor`, the icon's bottom center).
    panel.icon = Some(anchor);
    // The snapshot can be a moment old (play/pause, the track): read the player afresh now
    // and keep it current while the panel is open.
    panel.media_watch = Some(MediaWatcher::start(panel.state.media.clone()));
    // Control Center sits in the screen's top-right corner, as on macOS, whichever top-bar
    // item it opened from; the placement keeps the usual margin from the edge.
    let corner = (monitor_rect.right(), anchor.1);
    run_glass_panel(
        corner,
        AnchorPlacement::BelowRight,
        false,
        monitor_rect,
        theme,
        dpi_scale,
        backdrop,
        scrub_targets,
        scrub_current,
        &mut panel,
        Some(on_theme),
    )
}

#[cfg(test)]
mod tests;
