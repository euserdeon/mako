//! A module opened into its list: Wi-Fi's networks, Bluetooth's devices, Nearby Sharing's
//! choices, Focus, Display's brightness and look, and Sound's level and outputs.

use super::*;

/// A list's sides and the height of its parts (DIPs).
const PAD: f32 = 14.0;
const HEADER_H: f32 = 44.0;
const SECTION_H: f32 = 24.0;
const ROW_H: f32 = 32.0;
const SLIDER_H: f32 = 40.0;
const FOOTER_GAP: f32 = 9.0;
/// The most rows a list shows; past them, the ones that matter least are left out.
const MOST_ROWS: usize = 8;

/// What one line of a list does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::glass_panels) enum RowAction {
    /// A heading or a note.
    None,
    /// Connect to the network at this index of the scan.
    Network(usize),
    /// Connect or disconnect the device at this index.
    Device(usize),
    /// Make the output at this index the default.
    Output(usize),
    Nearby(NearbySharing),
    DoNotDisturb,
    DarkMode,
    /// The list's slider (brightness or volume).
    Slider,
    /// Open this page of Windows' settings.
    Settings(&'static str),
}

impl RowAction {
    /// Whether the pointer lights it up.
    pub(super) fn hovers(self) -> bool {
        !matches!(self, Self::None | Self::Slider)
    }
}

/// How a line of a list is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RowLook {
    /// A small heading over the rows under it.
    Section,
    /// A disc with a glyph (lit when `on`), then the text.
    Item { glyph: PanelGlyph, on: bool },
    /// A choice, ticked when picked.
    Choice { picked: bool },
    /// Text with a switch at its end.
    Switch { on: bool },
    /// A note in quiet text.
    Note,
    Slider,
    /// The settings link at the end, under a line.
    Footer,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Row {
    pub(super) text: String,
    /// Quiet text at its end.
    pub(super) trailing: String,
    pub(super) look: RowLook,
    pub(super) action: RowAction,
}

impl Row {
    fn new(text: &str, look: RowLook, action: RowAction) -> Self {
        Self {
            text: text.to_string(),
            trailing: String::new(),
            look,
            action,
        }
    }

    fn height(&self) -> f32 {
        match self.look {
            RowLook::Section => SECTION_H,
            RowLook::Slider => SLIDER_H,
            RowLook::Footer => ROW_H + FOOTER_GAP,
            _ => ROW_H,
        }
    }
}

impl ControlCenterPanel {
    /// Opens `detail`'s list, growing out of its module.
    pub(in crate::glass_panels) fn open_detail(&mut self, detail: Detail) {
        if detail == Detail::Wifi {
            self.start_scan();
        }
        self.detail = Some(detail);
        self.expand.target = 1.0;
        self.row_hover = None;
        self.rows_hover = Spring::default();
        self.pressed = None;
        for m in self.modules.iter_mut() {
            m.hover.target = 0.0;
            m.press.target = 0.0;
        }
        // The keyboard starts at the list's first control when it came from the keyboard.
        if self.focus_shown {
            self.focus = None;
            self.move_focus(1);
        } else {
            self.focus = None;
        }
    }

    /// Back to the grid, the list melting back into its module.
    pub(in crate::glass_panels) fn close_detail(&mut self) {
        let from = self.detail.map(Detail::module);
        self.expand.target = 0.0;
        self.row_hover = None;
        self.rows_hover.target = 0.0;
        self.pressed = None;
        self.dragging_slider = DragSlider::None;
        self.focus = from.map(Focus::Module).filter(|_| self.focus_shown);
    }

    /// Looks for Wi-Fi networks on another thread; the panel wakes when they are found.
    fn start_scan(&mut self) {
        // What was found before stays shown while it looks again.
        let Some(wake) = self.wake else {
            // No window to wake (tests): what the panel opened with stands.
            return;
        };
        let scan: Scan = Arc::new(std::sync::Mutex::new(None));
        let found = Arc::clone(&scan);
        let started = std::thread::Builder::new()
            .name("mako-cc-wifi-scan".to_string())
            .spawn(move || {
                let status = query_network_status(true);
                if let Ok(mut slot) = found.lock() {
                    *slot = Some(status);
                }
                wake.wake();
            });
        if started.is_ok() {
            self.scan = Some(scan);
        }
    }

    /// Takes the networks a scan found; whether there were any new.
    pub(super) fn take_scan(&mut self) -> bool {
        let Some(scan) = &self.scan else {
            return false;
        };
        let found = scan.lock().ok().and_then(|mut slot| slot.take());
        match found {
            Some(status) => {
                self.state.wifi_enabled = status.wifi_enabled;
                self.networks = Some(status);
                self.scan = None;
                true
            }
            None => false,
        }
    }

    /// The list's lines, as `detail` shows them now.
    pub(super) fn detail_rows(&self) -> Vec<Row> {
        let Some(detail) = self.detail else {
            return Vec::new();
        };
        let t = ui_strings(self.lang);
        let mut rows = Vec::new();
        match detail {
            Detail::Wifi => {
                if !self.state.wifi_enabled {
                    rows.push(Row::new(t.wifi_off, RowLook::Note, RowAction::None));
                } else {
                    rows.push(Row::new(t.available_networks, RowLook::Section, RowAction::None));
                    match &self.networks {
                        None if self.scan.is_some() => {
                            rows.push(Row::new(t.cc_searching, RowLook::Note, RowAction::None));
                        }
                        None => {
                            rows.push(Row::new(t.no_networks_found, RowLook::Note, RowAction::None))
                        }
                        Some(status) if status.available_networks.is_empty() => {
                            rows.push(Row::new(t.no_networks_found, RowLook::Note, RowAction::None))
                        }
                        Some(status) => {
                            for (i, net) in status.available_networks.iter().enumerate().take(MOST_ROWS) {
                                let mut row = Row::new(
                                    &net.ssid,
                                    RowLook::Item {
                                        glyph: PanelGlyph::Wifi,
                                        on: net.connected,
                                    },
                                    RowAction::Network(i),
                                );
                                if net.secured {
                                    row.trailing = format!("{}%", net.signal_pct);
                                }
                                rows.push(row);
                            }
                        }
                    }
                }
                rows.push(Row::new(
                    t.cc_wifi_settings,
                    RowLook::Footer,
                    RowAction::Settings("ms-settings:network-wifi"),
                ));
            }
            Detail::Bluetooth => {
                if self.state.bluetooth_enabled {
                    rows.push(Row::new(t.cc_devices, RowLook::Section, RowAction::None));
                    if self.state.bluetooth_devices.is_empty() {
                        rows.push(Row::new(t.cc_no_devices, RowLook::Note, RowAction::None));
                    }
                    for (i, device) in self.state.bluetooth_devices.iter().enumerate().take(MOST_ROWS) {
                        let mut row = Row::new(
                            &device.name,
                            RowLook::Item {
                                glyph: bluetooth_glyph(device.kind),
                                on: device.connected,
                            },
                            RowAction::Device(i),
                        );
                        if device.connected {
                            row.trailing = t.connected_label.to_string();
                        }
                        rows.push(row);
                    }
                }
                rows.push(Row::new(
                    t.cc_bluetooth_settings,
                    RowLook::Footer,
                    RowAction::Settings("ms-settings:bluetooth"),
                ));
            }
            Detail::Nearby => {
                let now = self.state.nearby_sharing;
                for (text, choice) in [
                    (t.off_label, NearbySharing::Off),
                    (t.cc_nearby_my_devices, NearbySharing::MyDevices),
                    (t.cc_nearby_everyone, NearbySharing::Everyone),
                ] {
                    rows.push(Row::new(
                        text,
                        RowLook::Choice {
                            picked: now == choice,
                        },
                        RowAction::Nearby(choice),
                    ));
                }
                rows.push(Row::new(
                    t.cc_nearby_settings,
                    RowLook::Footer,
                    RowAction::Settings("ms-settings:crossdevice"),
                ));
            }
            Detail::Focus => {
                rows.push(Row::new(
                    t.dnd_on,
                    RowLook::Item {
                        glyph: PanelGlyph::Moon,
                        on: self.state.dnd_enabled,
                    },
                    RowAction::DoNotDisturb,
                ));
                rows.push(Row::new(
                    t.cc_focus_settings,
                    RowLook::Footer,
                    RowAction::Settings("ms-settings:notifications"),
                ));
            }
            Detail::Display => {
                if self.state.brightness.is_some() {
                    rows.push(Row::new("", RowLook::Slider, RowAction::Slider));
                } else {
                    rows.push(Row::new(t.brightness_unavailable, RowLook::Note, RowAction::None));
                }
                rows.push(Row::new(
                    t.cc_dark_mode,
                    RowLook::Switch {
                        on: self.theme_mode.is_dark(),
                    },
                    RowAction::DarkMode,
                ));
                rows.push(Row::new(
                    t.cc_display_settings,
                    RowLook::Footer,
                    RowAction::Settings("ms-settings:display"),
                ));
            }
            Detail::Sound => {
                rows.push(Row::new("", RowLook::Slider, RowAction::Slider));
                rows.push(Row::new(t.cc_output, RowLook::Section, RowAction::None));
                for (i, device) in self.state.audio_devices.iter().enumerate().take(MOST_ROWS) {
                    rows.push(Row::new(
                        &device.name,
                        RowLook::Choice {
                            picked: device.is_default,
                        },
                        RowAction::Output(i),
                    ));
                }
                rows.push(Row::new(
                    t.sound_settings,
                    RowLook::Footer,
                    RowAction::Settings("ms-settings:sound"),
                ));
            }
        }
        rows
    }

    /// The list's title, and whether its header has a switch (and how it stands).
    pub(super) fn header(&self, detail: Detail) -> (&'static str, Option<bool>) {
        let t = ui_strings(self.lang);
        match detail {
            Detail::Wifi => (t.wifi_title, Some(self.state.wifi_enabled)),
            Detail::Bluetooth => (t.bluetooth, Some(self.state.bluetooth_enabled)),
            Detail::Nearby => (t.cc_nearby_detail_title, None),
            Detail::Focus => (t.focus_dnd, None),
            Detail::Display => (t.display_brightness, None),
            Detail::Sound => (t.sound_volume, None),
        }
    }

    /// The list's height in DIPs.
    pub(super) fn detail_height(&self, detail: Detail) -> f32 {
        let saved = self.detail;
        // `detail_rows` reads `self.detail`; the height of another list is asked for only in tests.
        debug_assert!(saved.is_none() || saved == Some(detail));
        let rows: f32 = self.detail_rows().iter().map(Row::height).sum();
        (HEADER_H + rows + PAD * 0.5).min(PANEL_H)
    }

    /// Each line's rectangle in DIPs from the sheet's top-left.
    fn row_frames(&self) -> Vec<UiRect> {
        let mut y = HEADER_H;
        self.detail_rows()
            .iter()
            .map(|row| {
                let h = row.height();
                let top = if row.look == RowLook::Footer { y + FOOTER_GAP } else { y };
                let r = UiRect::new(PAD * 0.5, top, GRID_W - PAD, h - (top - y));
                y += h;
                r
            })
            .collect()
    }

    /// Line `index`'s rectangle in card pixels.
    pub(in crate::glass_panels) fn row_rect(&self, index: usize) -> Option<UiRect> {
        self.row_frames().get(index).map(|&r| self.snap(r))
    }

    /// The line of the open list under `(lx, ly)`, if it does something.
    pub(super) fn row_at(&self, lx: f32, ly: f32) -> Option<usize> {
        let rows = self.detail_rows();
        self.row_frames()
            .iter()
            .position(|&r| self.snap(r).contains(lx, ly))
            .filter(|&i| rows[i].action != RowAction::None)
    }

    /// The header's switch, in card pixels, where the list has one.
    pub(in crate::glass_panels) fn switch_rect(&self) -> Option<UiRect> {
        let detail = self.detail?;
        self.header(detail).1?;
        Some(self.snap(UiRect::new(GRID_W - PAD - 38.0, 12.0, 38.0, 22.0)))
    }

    /// A line's switch, in card pixels.
    pub(super) fn row_switch(&self, row: UiRect) -> UiRect {
        let s = self.scale;
        UiRect::new(row.right() - 44.0 * s, row.cy() - 11.0 * s, 38.0 * s, 22.0 * s)
    }

    /// The open list's slider track, in card pixels.
    pub(super) fn detail_slider_line(&self) -> UiRect {
        let rows = self.detail_rows();
        let at = rows.iter().position(|r| r.look == RowLook::Slider);
        let Some(r) = at.and_then(|i| self.row_rect(i)) else {
            return UiRect::new(0.0, 0.0, 0.0, 0.0);
        };
        let s = self.scale;
        UiRect::new(r.x + 34.0 * s, r.cy(), r.w - 68.0 * s, 0.0)
    }

    /// The header switch flipped.
    pub(super) fn flip_switch(&mut self) -> PanelAction {
        match self.detail {
            Some(Detail::Wifi) => {
                let action = self.toggle_from_list(Module::Wifi);
                if self.state.wifi_enabled {
                    self.start_scan();
                }
                action
            }
            Some(Detail::Bluetooth) => self.toggle_from_list(Module::Bluetooth),
            _ => PanelAction::None,
        }
    }

    fn toggle_from_list(&mut self, module: Module) -> PanelAction {
        match module {
            Module::Wifi => {
                self.state.wifi_enabled = !self.state.wifi_enabled;
                set_wifi_enabled(self.state.wifi_enabled);
                self.modules[Module::Wifi as usize].set_on(self.state.wifi_enabled);
            }
            Module::Bluetooth => {
                self.state.bluetooth_enabled = !self.state.bluetooth_enabled;
                set_bluetooth_enabled(self.state.bluetooth_enabled);
                self.modules[Module::Bluetooth as usize].set_on(self.state.bluetooth_enabled);
            }
            _ => {}
        }
        PanelAction::Redraw
    }

    /// Does what line `index` stands for.
    pub(super) fn act_on_row(&mut self, index: usize) -> PanelAction {
        let Some(row) = self.detail_rows().into_iter().nth(index) else {
            return PanelAction::None;
        };
        match row.action {
            RowAction::None | RowAction::Slider => PanelAction::None,
            RowAction::Network(i) => {
                let ssid = self
                    .networks
                    .as_ref()
                    .and_then(|s| s.available_networks.get(i))
                    .map(|n| n.ssid.clone());
                if let Some(ssid) = ssid {
                    connect_wifi_network(&ssid);
                }
                PanelAction::Close(PanelOutcome::Closed)
            }
            RowAction::Device(i) => {
                let Some(device) = self.state.bluetooth_devices.get(i).cloned() else {
                    return PanelAction::None;
                };
                if set_bluetooth_device_connected(&device.id, !device.connected) {
                    if let Some(d) = self.state.bluetooth_devices.get_mut(i) {
                        d.connected = !device.connected;
                    }
                    PanelAction::Redraw
                } else {
                    open_shell_target("ms-settings:bluetooth");
                    PanelAction::Close(PanelOutcome::Closed)
                }
            }
            RowAction::Output(i) => {
                let Some(id) = self.state.audio_devices.get(i).map(|d| d.id.clone()) else {
                    return PanelAction::None;
                };
                if set_default_audio_output(&id) {
                    for (j, d) in self.state.audio_devices.iter_mut().enumerate() {
                        d.is_default = j == i;
                    }
                }
                PanelAction::Redraw
            }
            RowAction::Nearby(choice) => {
                self.set_nearby(choice);
                PanelAction::Redraw
            }
            RowAction::DoNotDisturb => {
                self.state.dnd_enabled = !self.state.dnd_enabled;
                set_dnd_enabled(self.state.dnd_enabled);
                self.modules[Module::Focus as usize].set_on(self.state.dnd_enabled);
                PanelAction::Redraw
            }
            RowAction::DarkMode => {
                let next = match self.theme_mode {
                    DockThemeMode::Light => DockThemeMode::Dark,
                    DockThemeMode::Dark => DockThemeMode::Light,
                    DockThemeMode::DynamicLight => DockThemeMode::DynamicDark,
                    DockThemeMode::DynamicDark => DockThemeMode::DynamicLight,
                };
                self.set_theme_mode(next);
                PanelAction::SetTheme(next)
            }
            RowAction::Settings(page) => {
                open_shell_target(page);
                PanelAction::Close(PanelOutcome::Closed)
            }
        }
    }
}

/// The glyph a Bluetooth device of `kind` is drawn with.
fn bluetooth_glyph(kind: BluetoothKind) -> PanelGlyph {
    match kind {
        BluetoothKind::Headphones => PanelGlyph::Headphones,
        BluetoothKind::Speaker => PanelGlyph::Speaker,
        _ => PanelGlyph::Bluetooth,
    }
}
