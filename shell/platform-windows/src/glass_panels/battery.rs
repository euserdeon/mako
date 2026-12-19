use super::*;

// ===========================================================================
// 1. Battery Panel
// ===========================================================================

pub(super) struct BatteryPanel {
    pub(super) status: BatteryStatus,
    pub(super) lang: Language,
    pub(super) mode_rects: [(UiRect, PowerMode); 3],
}

impl BatteryPanel {
    pub(super) fn new(status: BatteryStatus, lang: Language) -> Self {
        Self {
            status,
            lang,
            mode_rects: [
                (UiRect::new(0.0, 0.0, 0.0, 0.0), PowerMode::PowerSaver),
                (UiRect::new(0.0, 0.0, 0.0, 0.0), PowerMode::Balanced),
                (UiRect::new(0.0, 0.0, 0.0, 0.0), PowerMode::HighPerformance),
            ],
        }
    }
}

impl GlassPanelController for BatteryPanel {
    fn size_dip(&self) -> (f32, f32) {
        (286.0, 178.0)
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let str_tbl = ui_strings(self.lang);
        let pad = 16.0 * s;
        let inner_w = 286.0 * s - pad * 2.0;

        // Title + Big Percentage
        c.draw_text(
            str_tbl.battery_title,
            UiRect::new(pad, pad, inner_w * 0.6, 22.0 * s),
            FontRole::Semibold,
            TextAlign::Left,
            c.text_rgb(),
            0.96,
        );
        let pct_str = format!("{}%", self.status.percent);
        c.draw_text(
            &pct_str,
            UiRect::new(pad + inner_w * 0.5, pad - 4.0 * s, inner_w * 0.5, 28.0 * s),
            FontRole::LargeNum,
            TextAlign::Right,
            c.text_rgb(),
            0.98,
        );

        // Battery visual + source / remaining time
        let source_text = if self.status.ac_online {
            str_tbl.power_source_ac
        } else {
            str_tbl.power_source_battery
        };
        c.draw_text(
            source_text,
            UiRect::new(pad, pad + 32.0 * s, inner_w - 36.0 * s, 18.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.92,
        );

        let detail = if self.status.charging {
            str_tbl.charging.to_string()
        } else if self.status.ac_online && self.status.percent >= 99 {
            str_tbl.fully_charged.to_string()
        } else if let Some(secs) = self.status.remaining_secs {
            format!(
                "{} {}",
                format_remaining_time(secs),
                str_tbl.remaining_suffix
            )
        } else {
            str_tbl.calculating_time.to_string()
        };
        c.draw_text(
            &detail,
            UiRect::new(pad, pad + 51.0 * s, inner_w - 36.0 * s, 18.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.88,
        );

        draw_battery_icon(
            c.buf,
            c.w,
            c.h,
            c.ox + pad + inner_w - 26.0 * s,
            c.oy + pad + 40.0 * s,
            s,
            self.status,
            c.text_rgb(),
            0.95,
            0.0,
        );

        c.draw_divider(pad, pad + inner_w, pad + 78.0 * s);

        // Power Mode Section
        c.draw_text(
            str_tbl.power_mode_label,
            UiRect::new(pad, pad + 88.0 * s, inner_w, 18.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.92,
        );

        let modes = [
            (PowerMode::PowerSaver, str_tbl.power_saver),
            (PowerMode::Balanced, str_tbl.power_balanced),
            (PowerMode::HighPerformance, str_tbl.power_performance),
        ];
        let gap = 6.0 * s;
        let btn_w = (inner_w - gap * 2.0) / 3.0;
        let btn_y = pad + 112.0 * s;
        let btn_h = 34.0 * s;
        for (idx, (mode, label)) in modes.iter().enumerate() {
            let r = UiRect::new(pad + idx as f32 * (btn_w + gap), btn_y, btn_w, btn_h);
            self.mode_rects[idx] = (r, *mode);
            let active = self.status.power_mode == *mode;
            let hovered = c.over(hover_pt, r);
            if active {
                c.fill_rounded_rect(r, 9.0 * s, c.accent_rgb(), 0.92);
                c.draw_text(
                    label,
                    r,
                    FontRole::Small,
                    TextAlign::Center,
                    (255, 255, 255),
                    0.98,
                );
            } else {
                c.draw_card(r, 9.0 * s, hovered);
                c.draw_text(
                    label,
                    r,
                    FontRole::Small,
                    TextAlign::Center,
                    c.text_rgb(),
                    0.94,
                );
            }
        }
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        for (rect, mode) in self.mode_rects {
            if rect.contains(lx, ly) {
                self.status.power_mode = mode;
                set_power_mode(mode);
                return PanelAction::Redraw;
            }
        }
        PanelAction::None
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show_battery_panel(
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    status: BatteryStatus,
    lang: Language,
    backdrop: GlassBackdropContext<'_>,
    scrub_targets: &[BarScrubTarget],
    scrub_current: Option<TopBarItemId>,
) -> PanelOutcome {
    let mut panel = BatteryPanel::new(status, lang);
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

