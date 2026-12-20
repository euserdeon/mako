use super::*;

// ===========================================================================
// 2. Wi-Fi / Network Panel
// ===========================================================================

pub(super) struct NetworkPanel {
    pub(super) status: NetworkStatus,
    pub(super) lang: Language,
    pub(super) toggle_rect: UiRect,
    pub(super) net_rects: Vec<(UiRect, String)>,
    pub(super) settings_rect: UiRect,
}

impl NetworkPanel {
    pub(super) fn new(status: NetworkStatus, lang: Language) -> Self {
        Self {
            status,
            lang,
            toggle_rect: UiRect::new(0.0, 0.0, 0.0, 0.0),
            net_rects: Vec::new(),
            settings_rect: UiRect::new(0.0, 0.0, 0.0, 0.0),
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
        if c.over(hover_pt, srect) {
            c.fill_rounded_rect(srect, 8.0 * s, c.hover_rgb(), c.hover_alpha());
        }
        c.draw_text(
            str_tbl.network_settings,
            UiRect::new(srect.x + 4.0 * s, srect.y, srect.w - 8.0 * s, srect.h),
            FontRole::Regular,
            TextAlign::Left,
            c.text_rgb(),
            0.94,
        );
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
        c.draw_toggle_switch(sw, self.status.wifi_enabled);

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
            for net in self.status.available_networks.iter().take(6) {
                let row = UiRect::new(pad - 4.0 * s, y, inner_w + 8.0 * s, 30.0 * s);
                self.net_rects.push((row, net.ssid.clone()));
                let hovered = c.over(hover_pt, row);
                if hovered {
                    c.fill_rounded_rect(row, 8.0 * s, c.hover_rgb(), c.hover_alpha());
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
                y += 32.0 * s;
            }
        }

        c.draw_divider(pad, pad + inner_w, y + 4.0 * s);
        let srect = UiRect::new(pad - 4.0 * s, y + 10.0 * s, inner_w + 8.0 * s, 28.0 * s);
        self.settings_rect = srect;
        if c.over(hover_pt, srect) {
            c.fill_rounded_rect(srect, 8.0 * s, c.hover_rgb(), c.hover_alpha());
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
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        if self.toggle_rect.contains(lx, ly) {
            self.status.wifi_enabled = !self.status.wifi_enabled;
            set_wifi_enabled(self.status.wifi_enabled);
            return PanelAction::Redraw;
        }
        for (r, ssid) in &self.net_rects {
            if r.contains(lx, ly) {
                connect_wifi_network(ssid);
                return PanelAction::Close(PanelOutcome::Closed);
            }
        }
        if self.settings_rect.contains(lx, ly) {
            open_shell_target(if self.status.wifi_supported {
                "ms-settings:network-wifi"
            } else {
                "ms-settings:network-ethernet"
            });
            return PanelAction::Close(PanelOutcome::Closed);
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

