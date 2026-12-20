use super::*;

// ===========================================================================
// 2. Wi-Fi / Network Panel
// ===========================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NetworkControl {
    Toggle,
    Network(usize),
    Settings,
}

pub(super) struct NetworkPanel {
    pub(super) status: NetworkStatus,
    pub(super) lang: Language,
    pub(super) toggle_rect: UiRect,
    pub(super) net_rects: Vec<(UiRect, String)>,
    pub(super) settings_rect: UiRect,
    pub(super) focused: Option<NetworkControl>,
    pub(super) keyboard_focus_visible: bool,
    pub(super) pressed: Option<NetworkControl>,
}

impl NetworkPanel {
    pub(super) fn new(status: NetworkStatus, lang: Language) -> Self {
        Self {
            status,
            lang,
            toggle_rect: UiRect::new(0.0, 0.0, 0.0, 0.0),
            net_rects: Vec::new(),
            settings_rect: UiRect::new(0.0, 0.0, 0.0, 0.0),
            focused: None,
            keyboard_focus_visible: false,
            pressed: None,
        }
    }

    fn focus_order(&self) -> Vec<NetworkControl> {
        if !self.status.wifi_supported {
            return vec![NetworkControl::Settings];
        }
        let mut order = Vec::with_capacity(self.status.available_networks.len().min(6) + 2);
        order.push(NetworkControl::Toggle);
        for i in 0..self.status.available_networks.len().min(6) {
            order.push(NetworkControl::Network(i));
        }
        order.push(NetworkControl::Settings);
        order
    }

    fn hit_control(&self, lx: f32, ly: f32) -> Option<NetworkControl> {
        if self.toggle_rect.w > 0.0 && self.toggle_rect.contains(lx, ly) {
            return Some(NetworkControl::Toggle);
        }
        for (idx, (r, _)) in self.net_rects.iter().enumerate() {
            if r.contains(lx, ly) {
                return Some(NetworkControl::Network(idx));
            }
        }
        if self.settings_rect.w > 0.0 && self.settings_rect.contains(lx, ly) {
            return Some(NetworkControl::Settings);
        }
        None
    }

    fn activate(&mut self, ctrl: NetworkControl) -> PanelAction {
        match ctrl {
            NetworkControl::Toggle => {
                self.status.wifi_enabled = !self.status.wifi_enabled;
                if !cfg!(test) {
                    set_wifi_enabled(self.status.wifi_enabled);
                }
                PanelAction::Redraw
            }
            NetworkControl::Network(idx) => {
                let ssid = self
                    .net_rects
                    .get(idx)
                    .map(|(_, ssid)| ssid.clone())
                    .or_else(|| {
                        self.status
                            .available_networks
                            .get(idx)
                            .map(|net| net.ssid.clone())
                    });
                if let Some(ssid) = ssid {
                    if !cfg!(test) {
                        connect_wifi_network(&ssid);
                    }
                    PanelAction::Close(PanelOutcome::Closed)
                } else {
                    PanelAction::None
                }
            }
            NetworkControl::Settings => {
                if !cfg!(test) {
                    open_shell_target(if self.status.wifi_supported {
                        "ms-settings:network-wifi"
                    } else {
                        "ms-settings:network-ethernet"
                    });
                }
                PanelAction::Close(PanelOutcome::Closed)
            }
        }
    }

    /// A PC without Wi-Fi: its wired connection, then a link to the network settings.
    pub(super) fn draw_wired(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let str_tbl = ui_strings(self.lang);
        let pad = 14.0 * s;
        let inner_w = 300.0 * s - pad * 2.0;
        self.toggle_rect = UiRect::new(0.0, 0.0, 0.0, 0.0);
        self.net_rects.clear();
        let connected = matches!(self.status.kind, NetworkKind::Ethernet);
        let badge = (pad + 13.0 * s, pad + 20.0 * s);
        c.fill_circle(
            badge.0,
            badge.1,
            13.0 * s,
            if connected {
                c.accent_rgb()
            } else {
                c.hover_rgb()
            },
            if connected { 0.95 } else { 0.14 },
        );
        let ink = if connected {
            (255, 255, 255)
        } else {
            c.text_rgb()
        };
        c.draw_glyph(PanelGlyph::Ethernet, badge.0, badge.1, 16.0 * s, ink, 1.0);
        let text_x = pad + 34.0 * s;
        c.draw_text(
            str_tbl.ethernet_title,
            UiRect::new(text_x, pad + 1.0 * s, inner_w - 34.0 * s, 20.0 * s),
            FontRole::Semibold,
            TextAlign::Left,
            c.text_rgb(),
            0.96,
        );
        c.draw_text(
            if connected {
                str_tbl.connected_label
            } else {
                str_tbl.disconnected
            },
            UiRect::new(text_x, pad + 21.0 * s, inner_w - 34.0 * s, 18.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.90,
        );
        let y = pad + 50.0 * s;
        c.draw_divider(pad, pad + inner_w, y);
        let srect = UiRect::new(pad - 4.0 * s, y + 10.0 * s, inner_w + 8.0 * s, 28.0 * s);
        self.settings_rect = srect;
        let pressed = self.pressed == Some(NetworkControl::Settings);
        if c.over(hover_pt, srect) || pressed {
            c.fill_rounded_rect(
                srect,
                8.0 * s,
                c.hover_rgb(),
                if pressed { c.hover_alpha() * 1.45 } else { c.hover_alpha() },
            );
        }
        c.draw_text(
            str_tbl.network_settings,
            UiRect::new(srect.x + 4.0 * s, srect.y, srect.w - 8.0 * s, srect.h),
            FontRole::Regular,
            TextAlign::Left,
            c.text_rgb(),
            0.94,
        );
        if self.keyboard_focus_visible && self.focused == Some(NetworkControl::Settings) {
            c.draw_focus_ring(srect, 8.0 * s);
        }
    }
}

impl GlassPanelController for NetworkPanel {
    fn size_dip(&self) -> (f32, f32) {
        if !self.status.wifi_supported {
            return (300.0, 116.0);
        }
        let rows = self.status.available_networks.len().clamp(1, 6) as f32;
        (300.0, 128.0 + rows * 32.0)
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let str_tbl = ui_strings(self.lang);
        let pad = 14.0 * s;
        let inner_w = 300.0 * s - pad * 2.0;
        if !self.status.wifi_supported {
            self.draw_wired(c, hover_pt);
            return;
        }

        // Header + Wi-Fi Toggle Switch
        c.draw_text(
            str_tbl.wifi_title,
            UiRect::new(pad, pad, inner_w - 50.0 * s, 22.0 * s),
            FontRole::Semibold,
            TextAlign::Left,
            c.text_rgb(),
            0.96,
        );
        let sw = UiRect::new(pad + inner_w - 38.0 * s, pad + 1.0 * s, 38.0 * s, 21.0 * s);
        self.toggle_rect = sw;
        let sw_hov = c.over(hover_pt, sw);
        if sw_hov {
            c.fill_rounded_rect(sw.inflate(2.5 * s), sw.h * 0.5 + 2.5 * s, c.hover_rgb(), c.hover_alpha());
        }
        c.draw_toggle_switch(sw, self.status.wifi_enabled);
        if self.keyboard_focus_visible && self.focused == Some(NetworkControl::Toggle) {
            c.draw_focus_ring(sw, sw.h * 0.5);
        }

        // Current connection summary line
        let summary = match &self.status.kind {
            NetworkKind::Wifi { ssid, signal_pct } => {
                format!("{ssid}  •  {signal_pct}%")
            }
            NetworkKind::Ethernet => str_tbl.ethernet_connected.to_string(),
            NetworkKind::Disconnected => {
                if self.status.wifi_enabled {
                    str_tbl.disconnected.to_string()
                } else {
                    str_tbl.wifi_off.to_string()
                }
            }
        };
        c.draw_text(
            &summary,
            UiRect::new(pad, pad + 26.0 * s, inner_w, 18.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.90,
        );

        c.draw_divider(pad, pad + inner_w, pad + 50.0 * s);

        c.draw_text(
            str_tbl.available_networks,
            UiRect::new(pad, pad + 57.0 * s, inner_w, 18.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.88,
        );

        self.net_rects.clear();
        let mut y = pad + 78.0 * s;
        if self.status.available_networks.is_empty() {
            c.draw_text(
                str_tbl.no_networks_found,
                UiRect::new(pad, y, inner_w, 28.0 * s),
                FontRole::Small,
                TextAlign::Left,
                c.muted_rgb(),
                0.78,
            );
            y += 32.0 * s;
        } else {
            for (idx, net) in self.status.available_networks.iter().take(6).enumerate() {
                let row = UiRect::new(pad - 4.0 * s, y, inner_w + 8.0 * s, 30.0 * s);
                self.net_rects.push((row, net.ssid.clone()));
                let hovered = c.over(hover_pt, row);
                let is_pressed = self.pressed == Some(NetworkControl::Network(idx));
                if hovered || is_pressed {
                    c.fill_rounded_rect(
                        row,
                        8.0 * s,
                        c.hover_rgb(),
                        if is_pressed {
                            c.hover_alpha() * 1.45
                        } else {
                            c.hover_alpha()
                        },
                    );
                }
                let badge_cx = row.x + 15.0 * s;
                let badge_cy = row.cy();
                c.fill_circle(
                    badge_cx,
                    badge_cy,
                    11.0 * s,
                    if net.connected {
                        c.accent_rgb()
                    } else {
                        c.hover_rgb()
                    },
                    if net.connected { 0.92 } else { 0.14 },
                );
                draw_wifi(
                    c.buf,
                    (c.w, c.h),
                    (c.ox + badge_cx, c.oy + badge_cy),
                    s * 0.86,
                    net.signal_pct,
                    if net.connected { (255, 255, 255) } else { c.text_rgb() },
                    0.96,
                    0.0,
                );
                c.draw_text(
                    &net.ssid,
                    UiRect::new(row.x + 34.0 * s, row.y, row.w - 72.0 * s, row.h),
                    if net.connected {
                        FontRole::Semibold
                    } else {
                        FontRole::Regular
                    },
                    TextAlign::Left,
                    c.text_rgb(),
                    0.96,
                );
                if net.connected {
                    c.draw_symbol(
                        mako_ui::cupertino::CHECKMARK,
                        row.right() - 16.0 * s,
                        row.cy(),
                        12.0 * s,
                        c.accent_rgb(),
                        0.94,
                    );
                } else {
                    let right_tag = if net.secured {
                        format!("• {}%", net.signal_pct)
                    } else {
                        format!("{}%", net.signal_pct)
                    };
                    c.draw_text(
                        &right_tag,
                        UiRect::new(row.right() - 42.0 * s, row.y, 34.0 * s, row.h),
                        FontRole::Small,
                        TextAlign::Right,
                        c.muted_rgb(),
                        0.94,
                    );
                }
                if self.keyboard_focus_visible && self.focused == Some(NetworkControl::Network(idx))
                {
                    c.draw_focus_ring(row, 8.0 * s);
                }
                y += 32.0 * s;
            }
        }

        c.draw_divider(pad, pad + inner_w, y + 4.0 * s);
        let srect = UiRect::new(pad - 4.0 * s, y + 10.0 * s, inner_w + 8.0 * s, 28.0 * s);
        self.settings_rect = srect;
        let settings_pressed = self.pressed == Some(NetworkControl::Settings);
        if c.over(hover_pt, srect) || settings_pressed {
            c.fill_rounded_rect(
                srect,
                8.0 * s,
                c.hover_rgb(),
                if settings_pressed {
                    c.hover_alpha() * 1.45
                } else {
                    c.hover_alpha()
                },
            );
        }
        c.draw_text(
            str_tbl.network_settings,
            // In line with the rows above (the hover pill reaches 4 dip past them).
            UiRect::new(srect.x + 4.0 * s, srect.y, srect.w - 8.0 * s, srect.h),
            FontRole::Regular,
            TextAlign::Left,
            c.text_rgb(),
            0.94,
        );
        if self.keyboard_focus_visible && self.focused == Some(NetworkControl::Settings) {
            c.draw_focus_ring(srect, 8.0 * s);
        }
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        self.keyboard_focus_visible = false;
        self.pressed = self.hit_control(lx, ly);
        if self.pressed.is_some() {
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
            self.activate(pressed)
        } else {
            PanelAction::Redraw
        }
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 {
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if vk == VK_TAB.0 || vk == VK_DOWN.0 || vk == VK_UP.0 {
            let order = self.focus_order();
            if order.is_empty() {
                return PanelAction::None;
            }
            let backward = vk == VK_UP.0 || (vk == VK_TAB.0 && current_ui_modifiers().shift);
            let next = match self
                .focused
                .and_then(|cur| order.iter().position(|&item| item == cur))
            {
                Some(idx) if self.keyboard_focus_visible => {
                    if backward {
                        (idx + order.len() - 1) % order.len()
                    } else {
                        (idx + 1) % order.len()
                    }
                }
                _ => {
                    if backward {
                        order.len() - 1
                    } else {
                        0
                    }
                }
            };
            self.focused = Some(order[next]);
            self.keyboard_focus_visible = true;
            return PanelAction::Redraw;
        }
        if (vk == VK_RETURN.0 || vk == VK_SPACE.0)
            && let Some(ctrl) = self.focused.filter(|_| self.keyboard_focus_visible)
        {
            return self.activate(ctrl);
        }
        PanelAction::None
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show_network_panel(
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    status: NetworkStatus,
    lang: Language,
    backdrop: GlassBackdropContext<'_>,
    scrub_targets: &[BarScrubTarget],
    scrub_current: Option<TopBarItemId>,
) -> PanelOutcome {
    let mut panel = NetworkPanel::new(status, lang);
    run_glass_panel(
        anchor,
        AnchorPlacement::BelowRight,
        false,
        monitor_rect,
        theme,
        dpi_scale,
        backdrop,
        scrub_targets,
        scrub_current,
        &mut panel,
        None,
    )
}

