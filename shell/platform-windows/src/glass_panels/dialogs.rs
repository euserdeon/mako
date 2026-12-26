use super::*;

// ===========================================================================
// 6. About Mako / Info Card Liquid Glass Dialog
// ===========================================================================

pub(super) struct AboutMakoPanel {
    pub(super) info: SystemInfoSnapshot,
    pub(super) lang: Language,
    pub(super) close_btn: UiRect,
    pub(super) pressed: bool,
    pub(super) focused: bool,
}

impl GlassPanelController for AboutMakoPanel {
    fn supports_scrub(&self) -> bool {
        false
    }

    fn size_dip(&self) -> (f32, f32) {
        (340.0, 278.0)
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let str_tbl = ui_strings(self.lang);
        let pad = 20.0 * s;
        let inner_w = 340.0 * s - pad * 2.0;

        let side = 60.0 * s;
        let logo = UiRect::new(170.0 * s - side * 0.5, pad - 5.0 * s, side, side);
        c.draw_bitmap_rounded(&mako_logo(c.dark), logo, 0.0);

        c.draw_text(
            "Mako Shell",
            UiRect::new(pad, pad + 58.0 * s, inner_w, 24.0 * s),
            FontRole::Title,
            TextAlign::Center,
            c.text_rgb(),
            0.98,
        );
        c.draw_text(
            &format!("{} {}", str_tbl.version_label, self.info.version),
            UiRect::new(pad, pad + 82.0 * s, inner_w, 18.0 * s),
            FontRole::Small,
            TextAlign::Center,
            c.muted_rgb(),
            0.90,
        );

        c.draw_divider(pad, pad + inner_w, pad + 108.0 * s);

        let rows = [
            (str_tbl.system_label, self.info.os_name.as_str()),
            (str_tbl.processor_label, self.info.cpu_summary.as_str()),
            (str_tbl.memory_label, self.info.ram_summary.as_str()),
            (str_tbl.display_label, self.info.display_summary.as_str()),
        ];
        let mut y = pad + 116.0 * s;
        for (k, v) in rows {
            c.draw_text(
                k,
                UiRect::new(pad, y, inner_w * 0.36, 20.0 * s),
                FontRole::Small,
                TextAlign::Left,
                c.muted_rgb(),
                0.88,
            );
            c.draw_text(
                v,
                UiRect::new(pad + inner_w * 0.36, y, inner_w * 0.64, 20.0 * s),
                FontRole::Small,
                TextAlign::Right,
                c.text_rgb(),
                0.95,
            );
            y += 22.0 * s;
        }

        self.close_btn = UiRect::new(
            170.0 * s - 56.0 * s,
            278.0 * s - 46.0 * s,
            112.0 * s,
            30.0 * s,
        );
        let hov = c.over(hover_pt, self.close_btn);
        let prs = self.pressed;
        c.draw_card(self.close_btn, 9.0 * s, hov || prs);
        if prs {
            c.fill_rounded_rect(self.close_btn, 9.0 * s, c.hover_rgb(), 0.14);
        }
        if self.focused {
            c.draw_focus_ring(self.close_btn, 9.0 * s);
        }
        c.draw_text(
            str_tbl.close_btn,
            self.close_btn,
            FontRole::Semibold,
            TextAlign::Center,
            c.text_rgb(),
            0.96,
        );
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        if self.close_btn.contains(lx, ly) {
            self.pressed = true;
            self.focused = true;
            return PanelAction::Redraw;
        }
        PanelAction::None
    }

    fn on_release(&mut self, lx: f32, ly: f32) -> PanelAction {
        if self.pressed {
            self.pressed = false;
            if self.close_btn.contains(lx, ly) {
                return PanelAction::Close(PanelOutcome::Closed);
            }
            return PanelAction::Redraw;
        }
        PanelAction::None
    }

    fn on_drag_end(&mut self) {
        self.pressed = false;
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_TAB.0 {
            self.focused = true;
            PanelAction::Redraw
        } else if vk == VK_ESCAPE.0 || vk == VK_RETURN.0 || vk == VK_SPACE.0 {
            PanelAction::Close(PanelOutcome::Closed)
        } else {
            PanelAction::None
        }
    }
}

pub fn show_about_mako_dialog(
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    info: SystemInfoSnapshot,
    lang: Language,
    backdrop: GlassBackdropContext<'_>,
) {
    let mut panel = AboutMakoPanel {
        info,
        lang,
        close_btn: UiRect::new(0.0, 0.0, 0.0, 0.0),
        pressed: false,
        focused: false,
    };
    let _ = run_glass_panel(
        (monitor_rect.x, monitor_rect.y),
        AnchorPlacement::Below,
        true,
        monitor_rect,
        theme,
        dpi_scale,
        backdrop,
        &[],
        None,
        &mut panel,
        None,
    );
}

// ===========================================================================
// 7. Generic Info Card Dialog (About Active App / Mako Shortcuts)
// ===========================================================================

pub(super) struct InfoCardPanel {
    pub(super) title: String,
    pub(super) lines: Vec<(String, String)>,
    pub(super) close_label: String,
    pub(super) close_btn: UiRect,
    pub(super) pressed: bool,
    pub(super) focused: bool,
}

impl GlassPanelController for InfoCardPanel {
    fn supports_scrub(&self) -> bool {
        false
    }

    fn size_dip(&self) -> (f32, f32) {
        let w = if self.lines.len() >= 6 { 456.0 } else { 360.0 };
        (
            w,
            (118.0 + self.lines.len() as f32 * 26.0).clamp(180.0, 440.0),
        )
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let (dw, dh) = self.size_dip();
        let pad = 18.0 * s;
        let inner_w = dw * s - pad * 2.0;

        c.draw_text(
            &self.title,
            UiRect::new(pad, pad, inner_w, 24.0 * s),
            FontRole::Title,
            TextAlign::Left,
            c.text_rgb(),
            0.98,
        );
        c.draw_divider(pad, pad + inner_w, pad + 32.0 * s);

        let mut y = pad + 42.0 * s;
        for (left, right) in &self.lines {
            c.draw_text(
                left,
                UiRect::new(pad, y, inner_w * 0.56, 20.0 * s),
                FontRole::Regular,
                TextAlign::Left,
                c.text_rgb(),
                0.94,
            );
            c.draw_text(
                right,
                UiRect::new(pad + inner_w * 0.56, y, inner_w * 0.44, 20.0 * s),
                FontRole::Small,
                TextAlign::Right,
                c.muted_rgb(),
                0.90,
            );
            y += 26.0 * s;
        }

        self.close_btn = UiRect::new(
            dw * s * 0.5 - 56.0 * s,
            dh * s - 46.0 * s,
            112.0 * s,
            30.0 * s,
        );
        let hov = c.over(hover_pt, self.close_btn);
        let prs = self.pressed;
        c.draw_card(self.close_btn, 9.0 * s, hov || prs);
        if prs {
            c.fill_rounded_rect(self.close_btn, 9.0 * s, c.hover_rgb(), 0.14);
        }
        if self.focused {
            c.draw_focus_ring(self.close_btn, 9.0 * s);
        }
        c.draw_text(
            &self.close_label,
            self.close_btn,
            FontRole::Semibold,
            TextAlign::Center,
            c.text_rgb(),
            0.96,
        );
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        if self.close_btn.contains(lx, ly) {
            self.pressed = true;
            self.focused = true;
            return PanelAction::Redraw;
        }
        PanelAction::None
    }

    fn on_release(&mut self, lx: f32, ly: f32) -> PanelAction {
        if self.pressed {
            self.pressed = false;
            if self.close_btn.contains(lx, ly) {
                return PanelAction::Close(PanelOutcome::Closed);
            }
            return PanelAction::Redraw;
        }
        PanelAction::None
    }

    fn on_drag_end(&mut self) {
        self.pressed = false;
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_TAB.0 {
            self.focused = true;
            PanelAction::Redraw
        } else if vk == VK_ESCAPE.0 || vk == VK_RETURN.0 || vk == VK_SPACE.0 {
            PanelAction::Close(PanelOutcome::Closed)
        } else {
            PanelAction::None
        }
    }
}

pub fn show_info_card_dialog(
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    title: String,
    lines: Vec<(String, String)>,
    lang: Language,
    backdrop: GlassBackdropContext<'_>,
) {
    let mut panel = InfoCardPanel {
        title,
        lines,
        close_label: ui_strings(lang).close_btn.to_string(),
        close_btn: UiRect::new(0.0, 0.0, 0.0, 0.0),
        pressed: false,
        focused: false,
    };
    let _ = run_glass_panel(
        (monitor_rect.x, monitor_rect.y),
        AnchorPlacement::Below,
        true,
        monitor_rect,
        theme,
        dpi_scale,
        backdrop,
        &[],
        None,
        &mut panel,
        None,
    );
}

// ===========================================================================
// 7b. First-Run Welcome / Onboarding Liquid Glass Dialog
// ===========================================================================

/// Action chosen by the user when closing the Liquid Glass Welcome dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WelcomeOutcome {
    Dismissed,
    OpenSettings,
}

pub(super) struct WelcomePanel {
    pub(super) lang: Language,
    pub(super) spotlight_hotkey: String,
    pub(super) open_settings_btn: UiRect,
    pub(super) start_btn: UiRect,
    pub(super) focus_idx: usize, // 0 = Get Started (primary), 1 = Open Settings
    pub(super) pressed: Option<usize>,
    pub(super) outcome: WelcomeOutcome,
}

impl GlassPanelController for WelcomePanel {
    fn supports_scrub(&self) -> bool {
        false
    }

    fn size_dip(&self) -> (f32, f32) {
        (468.0, 386.0)
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let (dw, dh) = self.size_dip();
        let w = dw * s;
        let h = dh * s;
        let pad = 20.0 * s;
        let inner_w = w - pad * 2.0;
        let str_tbl = ui_strings(self.lang);

        c.draw_text(
            str_tbl.welcome_title,
            UiRect::new(pad, pad, inner_w, 26.0 * s),
            FontRole::Title,
            TextAlign::Left,
            c.text_rgb(),
            0.98,
        );
        c.draw_text(
            str_tbl.welcome_subtitle,
            UiRect::new(pad, pad + 26.0 * s, inner_w, 18.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.90,
        );
        c.draw_divider(pad, pad + inner_w, pad + 52.0 * s);

        let cards = [
            (
                str_tbl.welcome_spotlight_title,
                str_tbl.welcome_spotlight_desc,
                self.spotlight_hotkey.as_str(),
            ),
            (
                str_tbl.welcome_windows_title,
                str_tbl.welcome_windows_desc,
                "Alt+Tab",
            ),
            (
                str_tbl.welcome_apps_title,
                str_tbl.welcome_apps_desc,
                "Ctrl+Shift+P",
            ),
            (
                str_tbl.welcome_recovery_title,
                str_tbl.welcome_recovery_desc,
                "Ctrl+Alt+Shift+F11",
            ),
        ];

        let card_h = 54.0 * s;
        let card_gap = 8.0 * s;
        let mut y = pad + 64.0 * s;
        for (title, desc, badge) in cards {
            let r = UiRect::new(pad, y, inner_w, card_h);
            c.draw_card(r, 11.0 * s, false);

            let badge_w = ((badge.chars().count() as f32) * 6.4 + 18.0).clamp(58.0, 128.0) * s;
            let badge_r = UiRect::new(
                r.right() - badge_w - 10.0 * s,
                r.y + 10.0 * s,
                badge_w,
                20.0 * s,
            );
            c.fill_rounded_rect(badge_r, 6.0 * s, c.hover_rgb(), c.hover_alpha().max(0.14));
            c.draw_text(
                badge,
                badge_r,
                FontRole::Small,
                TextAlign::Center,
                c.text_rgb(),
                0.88,
            );

            c.draw_text(
                title,
                UiRect::new(
                    r.x + 12.0 * s,
                    r.y + 8.0 * s,
                    r.w - badge_w - 28.0 * s,
                    19.0 * s,
                ),
                FontRole::Semibold,
                TextAlign::Left,
                c.text_rgb(),
                0.96,
            );
            c.draw_text(
                desc,
                UiRect::new(r.x + 12.0 * s, r.y + 28.0 * s, r.w - 24.0 * s, 18.0 * s),
                FontRole::Small,
                TextAlign::Left,
                c.muted_rgb(),
                0.88,
            );
            y += card_h + card_gap;
        }

        let btn_h = 32.0 * s;
        let btn_y = h - pad - btn_h;
        let start_w = 128.0 * s;
        let settings_w = 138.0 * s;
        self.start_btn = UiRect::new(pad + inner_w - start_w, btn_y, start_w, btn_h);
        self.open_settings_btn = UiRect::new(
            self.start_btn.x - 10.0 * s - settings_w,
            btn_y,
            settings_w,
            btn_h,
        );

        let settings_hov = c.over(hover_pt, self.open_settings_btn);
        let settings_prs = self.pressed == Some(1);
        c.draw_card(
            self.open_settings_btn,
            9.0 * s,
            settings_hov || settings_prs,
        );
        if settings_prs {
            c.fill_rounded_rect(self.open_settings_btn, 9.0 * s, c.hover_rgb(), 0.14);
        }
        if self.focus_idx == 1 {
            c.draw_focus_ring(self.open_settings_btn, 9.0 * s);
        }
        c.draw_text(
            str_tbl.welcome_open_settings,
            self.open_settings_btn,
            FontRole::Semibold,
            TextAlign::Center,
            c.text_rgb(),
            0.95,
        );

        let start_hov = c.over(hover_pt, self.start_btn);
        let start_prs = self.pressed == Some(0);
        let start_alpha = if start_prs {
            0.76
        } else if start_hov {
            0.98
        } else {
            0.90
        };
        c.fill_rounded_rect(self.start_btn, 9.0 * s, c.accent_rgb(), start_alpha);
        if self.focus_idx == 0 {
            c.draw_focus_ring(self.start_btn, 9.0 * s);
        }
        c.draw_text(
            str_tbl.welcome_get_started,
            self.start_btn,
            FontRole::Semibold,
            TextAlign::Center,
            (255, 255, 255),
            0.98,
        );
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        if self.open_settings_btn.contains(lx, ly) {
            self.focus_idx = 1;
            self.pressed = Some(1);
            return PanelAction::Redraw;
        }
        if self.start_btn.contains(lx, ly) {
            self.focus_idx = 0;
            self.pressed = Some(0);
            return PanelAction::Redraw;
        }
        self.pressed = None;
        PanelAction::None
    }

    fn on_release(&mut self, lx: f32, ly: f32) -> PanelAction {
        let Some(pressed) = self.pressed.take() else {
            return PanelAction::None;
        };
        if pressed == 1 && self.open_settings_btn.contains(lx, ly) {
            self.outcome = WelcomeOutcome::OpenSettings;
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if pressed == 0 && self.start_btn.contains(lx, ly) {
            self.outcome = WelcomeOutcome::Dismissed;
            return PanelAction::Close(PanelOutcome::Closed);
        }
        PanelAction::Redraw
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 {
            self.outcome = WelcomeOutcome::Dismissed;
            PanelAction::Close(PanelOutcome::Closed)
        } else if vk == VK_TAB.0 || vk == VK_LEFT.0 || vk == VK_RIGHT.0 {
            self.focus_idx = 1 - self.focus_idx;
            PanelAction::Redraw
        } else if vk == VK_RETURN.0 || vk == VK_SPACE.0 {
            self.outcome = if self.focus_idx == 1 {
                WelcomeOutcome::OpenSettings
            } else {
                WelcomeOutcome::Dismissed
            };
            PanelAction::Close(PanelOutcome::Closed)
        } else {
            PanelAction::None
        }
    }
}

/// Shows Mako's centered Liquid Glass first-run Welcome dialog.
pub fn show_welcome_dialog(
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    lang: Language,
    spotlight_hotkey: String,
    backdrop: GlassBackdropContext<'_>,
) -> WelcomeOutcome {
    let mut panel = WelcomePanel {
        lang,
        spotlight_hotkey,
        open_settings_btn: UiRect::new(0.0, 0.0, 0.0, 0.0),
        start_btn: UiRect::new(0.0, 0.0, 0.0, 0.0),
        focus_idx: 0,
        pressed: None,
        outcome: WelcomeOutcome::Dismissed,
    };
    let _ = run_glass_panel(
        (monitor_rect.x, monitor_rect.y),
        AnchorPlacement::Below,
        true,
        monitor_rect,
        theme,
        dpi_scale,
        backdrop,
        &[],
        None,
        &mut panel,
        None,
    );
    panel.outcome
}

// ===========================================================================
// 8. Force Quit Applications Liquid Glass Dialog
// ===========================================================================

pub(super) const FORCE_QUIT_VISIBLE_ROWS: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ForceQuitFocus {
    List,
    Cancel,
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ForceQuitButton {
    Cancel,
    Quit,
}

pub(super) struct ForceQuitPanel {
    pub(super) apps: Vec<ForceQuitAppEntry>,
    pub(super) selected: usize,
    pub(super) scroll_offset: usize,
    pub(super) focus: ForceQuitFocus,
    pub(super) pressed: Option<ForceQuitButton>,
    pub(super) lang: Language,
    pub(super) row_rects: Vec<(usize, UiRect)>,
    pub(super) quit_btn: UiRect,
    pub(super) cancel_btn: UiRect,
}

impl GlassPanelController for ForceQuitPanel {
    fn supports_scrub(&self) -> bool {
        false
    }

    fn size_dip(&self) -> (f32, f32) {
        (380.0, 340.0)
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let str_tbl = ui_strings(self.lang);
        let pad = 18.0 * s;
        let inner_w = 380.0 * s - pad * 2.0;

        c.draw_text(
            str_tbl.force_quit_title,
            UiRect::new(pad, pad, inner_w, 22.0 * s),
            FontRole::Title,
            TextAlign::Left,
            c.text_rgb(),
            0.98,
        );
        c.draw_text(
            str_tbl.force_quit_subtitle,
            UiRect::new(pad, pad + 24.0 * s, inner_w, 18.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.90,
        );

        let list_box = UiRect::new(pad, pad + 50.0 * s, inner_w, 206.0 * s);
        c.draw_card(list_box, 12.0 * s, false);
        if self.focus == ForceQuitFocus::List {
            c.draw_focus_ring(list_box, 12.0 * s);
        }

        self.clamp_scroll();
        self.row_rects.clear();
        if self.apps.is_empty() {
            c.draw_text(
                str_tbl.no_open_apps,
                list_box,
                FontRole::Regular,
                TextAlign::Center,
                c.muted_rgb(),
                0.80,
            );
        } else {
            let has_scroll = self.apps.len() > FORCE_QUIT_VISIBLE_ROWS;
            let right_pad = if has_scroll { 18.0 * s } else { 12.0 * s };
            let start = self.scroll_offset;
            let end = (start + FORCE_QUIT_VISIBLE_ROWS).min(self.apps.len());
            let mut y = list_box.y + 6.0 * s;
            for idx in start..end {
                let app = &self.apps[idx];
                let r = UiRect::new(list_box.x + 6.0 * s, y, list_box.w - right_pad, 31.0 * s);
                self.row_rects.push((idx, r));
                let is_sel = idx == self.selected;
                let hov = c.over(hover_pt, r);
                if is_sel {
                    c.fill_rounded_rect(r, 8.0 * s, c.accent_rgb(), 0.90);
                } else if hov {
                    c.fill_rounded_rect(r, 8.0 * s, c.hover_rgb(), c.hover_alpha());
                }
                let fg = if is_sel {
                    (255, 255, 255)
                } else {
                    c.text_rgb()
                };
                let sub = if is_sel {
                    (232, 242, 255)
                } else {
                    c.muted_rgb()
                };
                c.draw_text(
                    &app.name,
                    UiRect::new(r.x + 10.0 * s, r.y, r.w - 86.0 * s, r.h),
                    FontRole::Semibold,
                    TextAlign::Left,
                    fg,
                    0.96,
                );
                c.draw_text(
                    &format!("PID {}", app.pid),
                    UiRect::new(r.right() - 78.0 * s, r.y, 68.0 * s, r.h),
                    FontRole::Small,
                    TextAlign::Right,
                    sub,
                    0.88,
                );
                y += 33.0 * s;
            }
            if has_scroll {
                let row_step = 33.0 * s;
                let max_scroll =
                    (self.apps.len() - FORCE_QUIT_VISIBLE_ROWS) as f32 * row_step;
                c.draw_overlay_scrollbar(
                    list_box,
                    self.scroll_offset as f32 * row_step,
                    max_scroll,
                    0.95,
                );
            }
        }

        let btn_y = 340.0 * s - 50.0 * s;
        self.quit_btn = UiRect::new(pad + inner_w - 156.0 * s, btn_y, 156.0 * s, 32.0 * s);
        self.cancel_btn = UiRect::new(self.quit_btn.x - 104.0 * s, btn_y, 94.0 * s, 32.0 * s);

        let cancel_hov = c.over(hover_pt, self.cancel_btn);
        let cancel_prs = self.pressed == Some(ForceQuitButton::Cancel);
        c.draw_card(self.cancel_btn, 9.0 * s, cancel_hov || cancel_prs);
        if cancel_prs {
            c.fill_rounded_rect(self.cancel_btn, 9.0 * s, c.hover_rgb(), 0.14);
        }
        if self.focus == ForceQuitFocus::Cancel {
            c.draw_focus_ring(self.cancel_btn, 9.0 * s);
        }
        c.draw_text(
            str_tbl.cancel_btn,
            self.cancel_btn,
            FontRole::Regular,
            TextAlign::Center,
            c.text_rgb(),
            0.94,
        );

        let can_quit = !self.apps.is_empty();
        let quit_hov = c.over(hover_pt, self.quit_btn) && can_quit;
        let quit_prs = self.pressed == Some(ForceQuitButton::Quit) && can_quit;
        let quit_alpha = if !can_quit {
            0.32
        } else if quit_prs {
            0.72
        } else if quit_hov {
            0.98
        } else {
            0.88
        };
        c.fill_rounded_rect(self.quit_btn, 9.0 * s, c.destructive_rgb(), quit_alpha);
        if self.focus == ForceQuitFocus::Quit && can_quit {
            c.draw_focus_ring(self.quit_btn, 9.0 * s);
        }
        c.draw_text(
            str_tbl.force_quit_btn,
            self.quit_btn,
            FontRole::Semibold,
            TextAlign::Center,
            (255, 255, 255),
            if can_quit { 0.98 } else { 0.55 },
        );
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        if self.cancel_btn.contains(lx, ly) {
            self.focus = ForceQuitFocus::Cancel;
            self.pressed = Some(ForceQuitButton::Cancel);
            return PanelAction::Redraw;
        }
        for &(idx, r) in &self.row_rects {
            if r.contains(lx, ly) {
                self.selected = idx;
                self.focus = ForceQuitFocus::List;
                self.pressed = None;
                return PanelAction::Redraw;
            }
        }
        if self.quit_btn.contains(lx, ly) && !self.apps.is_empty() {
            self.focus = ForceQuitFocus::Quit;
            self.pressed = Some(ForceQuitButton::Quit);
            return PanelAction::Redraw;
        }
        self.pressed = None;
        PanelAction::None
    }

    fn on_release(&mut self, lx: f32, ly: f32) -> PanelAction {
        let Some(pressed) = self.pressed.take() else {
            return PanelAction::None;
        };
        match pressed {
            ForceQuitButton::Cancel if self.cancel_btn.contains(lx, ly) => {
                PanelAction::Close(PanelOutcome::Closed)
            }
            ForceQuitButton::Quit if self.quit_btn.contains(lx, ly) => self.force_quit_selected(),
            _ => PanelAction::Redraw,
        }
    }

    fn on_wheel(&mut self, delta_lines: f32) -> bool {
        let max_off = self.max_scroll_offset();
        if max_off == 0 {
            return false;
        }
        let step = if delta_lines > 0.0 { -1isize } else { 1isize };
        let next = (self.scroll_offset as isize + step).clamp(0, max_off as isize) as usize;
        if next != self.scroll_offset {
            self.scroll_offset = next;
            true
        } else {
            false
        }
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 {
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if vk == VK_TAB.0 {
            let reverse = current_ui_modifiers().shift;
            let order: &[ForceQuitFocus] = if self.apps.is_empty() {
                &[ForceQuitFocus::Cancel]
            } else {
                &[
                    ForceQuitFocus::List,
                    ForceQuitFocus::Cancel,
                    ForceQuitFocus::Quit,
                ]
            };
            let pos = order.iter().position(|&f| f == self.focus).unwrap_or(0) as isize;
            let next = (pos + if reverse { -1 } else { 1 }).rem_euclid(order.len() as isize);
            self.focus = order[next as usize];
            return PanelAction::Redraw;
        }
        if vk == VK_RETURN.0 || vk == VK_SPACE.0 {
            if self.focus == ForceQuitFocus::Cancel {
                return PanelAction::Close(PanelOutcome::Closed);
            }
            return self.force_quit_selected();
        }
        if self.apps.is_empty() {
            return PanelAction::None;
        }
        let len = self.apps.len();
        if vk == VK_DOWN.0 {
            self.selected = (self.selected + 1) % len;
            self.ensure_selected_visible();
            return PanelAction::Redraw;
        }
        if vk == VK_UP.0 {
            self.selected = (self.selected + len - 1) % len;
            self.ensure_selected_visible();
            return PanelAction::Redraw;
        }
        if vk == VK_HOME.0 {
            self.selected = 0;
            self.ensure_selected_visible();
            return PanelAction::Redraw;
        }
        if vk == VK_END.0 {
            self.selected = len - 1;
            self.ensure_selected_visible();
            return PanelAction::Redraw;
        }
        if vk == VK_PRIOR.0 {
            self.selected = self.selected.saturating_sub(FORCE_QUIT_VISIBLE_ROWS);
            self.ensure_selected_visible();
            return PanelAction::Redraw;
        }
        if vk == VK_NEXT.0 {
            self.selected = (self.selected + FORCE_QUIT_VISIBLE_ROWS).min(len - 1);
            self.ensure_selected_visible();
            return PanelAction::Redraw;
        }
        PanelAction::None
    }
}

impl ForceQuitPanel {
    pub(super) fn max_scroll_offset(&self) -> usize {
        self.apps.len().saturating_sub(FORCE_QUIT_VISIBLE_ROWS)
    }

    pub(super) fn clamp_scroll(&mut self) {
        self.scroll_offset = self.scroll_offset.min(self.max_scroll_offset());
    }

    pub(super) fn ensure_selected_visible(&mut self) {
        if self.selected < self.scroll_offset {
            self.scroll_offset = self.selected;
        } else if self.selected >= self.scroll_offset + FORCE_QUIT_VISIBLE_ROWS {
            self.scroll_offset = self.selected + 1 - FORCE_QUIT_VISIBLE_ROWS;
        }
        self.clamp_scroll();
    }

    pub(super) fn force_quit_selected(&mut self) -> PanelAction {
        if let Some(app) = self.apps.get(self.selected)
            && force_terminate_pid(app.pid)
        {
            self.apps.remove(self.selected);
            if self.selected >= self.apps.len() && !self.apps.is_empty() {
                self.selected = self.apps.len() - 1;
            }
            self.clamp_scroll();
            return PanelAction::Redraw;
        }
        PanelAction::None
    }
}

pub fn show_force_quit_dialog(
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    apps: Vec<ForceQuitAppEntry>,
    lang: Language,
    backdrop: GlassBackdropContext<'_>,
) {
    let zero = UiRect::new(0.0, 0.0, 0.0, 0.0);
    let mut panel = ForceQuitPanel {
        apps,
        selected: 0,
        scroll_offset: 0,
        focus: ForceQuitFocus::List,
        pressed: None,
        lang,
        row_rects: Vec::new(),
        quit_btn: zero,
        cancel_btn: zero,
    };
    let _ = run_glass_panel(
        (monitor_rect.x, monitor_rect.y),
        AnchorPlacement::Below,
        true,
        monitor_rect,
        theme,
        dpi_scale,
        backdrop,
        &[],
        None,
        &mut panel,
        None,
    );
}

// ===========================================================================
// 9. Power Action Confirmation Liquid Glass Modal
// ===========================================================================

pub(super) struct ConfirmPanel {
    pub(super) title: String,
    pub(super) body: String,
    pub(super) confirm_label: String,
    pub(super) cancel_label: String,
    pub(super) destructive: bool,
    /// Optional explicit confirm button RGB (e.g. Calculator orange `#FF9F0A` / `#FF9500`).
    pub(super) confirm_rgb_override: Option<(u8, u8, u8)>,
    /// Compact `264×158` pill alert geometry matching macOS 26 Tahoe (`pasted-image-1.png`).
    pub(super) compact_pill: bool,
    /// A third answer, to the left of the others. Empty where there is none.
    pub(super) other_label: String,
    pub(super) confirmed: bool,
    pub(super) other: bool,
    pub(super) focus_idx: usize, // 0 = Confirm, 1 = Cancel, 2 = the third
    pub(super) pressed: Option<usize>,
    pub(super) ok_btn: UiRect,
    pub(super) cancel_btn: UiRect,
    pub(super) other_btn: UiRect,
}

impl GlassPanelController for ConfirmPanel {
    fn supports_scrub(&self) -> bool {
        false
    }

    fn size_dip(&self) -> (f32, f32) {
        if self.compact_pill {
            (264.0, 158.0)
        } else {
            (if self.other_label.is_empty() { 360.0 } else { 412.0 }, 168.0)
        }
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        if self.compact_pill {
            let (dw, dh) = self.size_dip();
            let pad = 16.0 * s;
            let inner_w = dw * s - pad * 2.0;
            let mut measure_title = |text: &str| c.measure_text_w(text, FontRole::Semibold);
            let title_lines = wrap(&self.title, inner_w, 2, &mut measure_title);
            let title_h = 18.0 * s;
            let mut ty = pad + 4.0 * s;
            for line in &title_lines {
                c.draw_text(
                    line,
                    UiRect::new(pad, ty, inner_w, title_h),
                    FontRole::Semibold,
                    TextAlign::Left,
                    c.text_rgb(),
                    0.98,
                );
                ty += title_h;
            }
            let body_lines = Self::body_lines(c, &self.body, inner_w);
            let body_h = 16.0 * s;
            let mut by = ty + 8.0 * s;
            for line in &body_lines {
                c.draw_text(
                    line,
                    UiRect::new(pad, by, inner_w, body_h),
                    FontRole::Small,
                    TextAlign::Left,
                    c.muted_rgb(),
                    0.92,
                );
                by += body_h;
            }
            let btn_h = 32.0 * s;
            let btn_r = 16.0 * s;
            let gap = 10.0 * s;
            let btn_w = (inner_w - gap) * 0.5;
            let btn_y = dh * s - pad - btn_h;
            self.cancel_btn = UiRect::new(pad, btn_y, btn_w, btn_h);
            self.ok_btn = UiRect::new(pad + btn_w + gap, btn_y, btn_w, btn_h);

            let cancel_prs = self.pressed == Some(1);
            let cancel_hov = c.over(hover_pt, self.cancel_btn);
            let cancel_rgb = if c.dark { (255, 255, 255) } else { (0, 0, 0) };
            let cancel_alpha = match (c.dark, cancel_prs, cancel_hov) {
                (true, true, _) => 0.34,
                (true, false, true) => 0.28,
                (true, false, false) => 0.20,
                (false, true, _) => 0.22,
                (false, false, true) => 0.14,
                (false, false, false) => 0.09,
            };
            c.fill_rounded_rect(self.cancel_btn, btn_r, cancel_rgb, cancel_alpha);
            if self.focus_idx == 1 {
                c.draw_focus_ring(self.cancel_btn, btn_r);
            }
            c.draw_text(
                &self.cancel_label,
                self.cancel_btn,
                FontRole::Semibold,
                TextAlign::Center,
                c.text_rgb(),
                0.96,
            );

            let ok_rgb = self.confirm_rgb_override.unwrap_or_else(|| {
                if self.destructive {
                    c.destructive_rgb()
                } else {
                    c.accent_rgb()
                }
            });
            let ok_hov = c.over(hover_pt, self.ok_btn);
            let ok_prs = self.pressed == Some(0);
            let ok_alpha = if ok_prs { 0.78 } else if ok_hov { 1.0 } else { 0.94 };
            c.fill_rounded_rect(self.ok_btn, btn_r, ok_rgb, ok_alpha);
            if self.focus_idx == 0 {
                c.draw_focus_ring(self.ok_btn, btn_r);
            }
            c.draw_text(
                &self.confirm_label,
                self.ok_btn,
                FontRole::Semibold,
                TextAlign::Center,
                (255, 255, 255),
                0.99,
            );
            return;
        }

        let pad = 20.0 * s;
        let inner_w = self.size_dip().0 * s - pad * 2.0;

        c.draw_text(
            &self.title,
            UiRect::new(pad, pad, inner_w, 24.0 * s),
            FontRole::Title,
            TextAlign::Left,
            c.text_rgb(),
            0.98,
        );
        let lines = Self::body_lines(c, &self.body, inner_w);
        let line_h = 18.0 * s;
        let mut line_y = pad + 53.0 * s - line_h * lines.len() as f32 / 2.0;
        for line in &lines {
            c.draw_text(
                line,
                UiRect::new(pad, line_y, inner_w, line_h),
                FontRole::Small,
                TextAlign::Left,
                c.muted_rgb(),
                0.92,
            );
            line_y += line_h;
        }

        let btn_y = 168.0 * s - 50.0 * s;
        self.ok_btn = UiRect::new(pad + inner_w - 116.0 * s, btn_y, 116.0 * s, 32.0 * s);
        let has_cancel = !self.cancel_label.is_empty();
        if !has_cancel {
            self.cancel_btn = UiRect::new(0.0, 0.0, 0.0, 0.0);
        } else {
            self.cancel_btn = UiRect::new(self.ok_btn.x - 108.0 * s, btn_y, 98.0 * s, 32.0 * s);
            self.draw_plain(c, hover_pt, 1);
        }
        if !self.other_label.is_empty() {
            self.other_btn = UiRect::new(pad, btn_y, self.cancel_btn.x - 10.0 * s - pad, 32.0 * s);
            self.draw_plain(c, hover_pt, 2);
        }

        let ok_rgb = self.confirm_rgb_override.unwrap_or_else(|| {
            if self.destructive {
                c.destructive_rgb()
            } else {
                c.accent_rgb()
            }
        });
        let ok_hov = c.over(hover_pt, self.ok_btn);
        let ok_prs = self.pressed == Some(0);
        let ok_alpha = if ok_prs {
            0.74
        } else if ok_hov {
            0.98
        } else {
            0.90
        };
        c.fill_rounded_rect(self.ok_btn, 9.0 * s, ok_rgb, ok_alpha);
        if self.focus_idx == 0 || !has_cancel {
            c.draw_focus_ring(self.ok_btn, 9.0 * s);
        }
        c.draw_text(
            &self.confirm_label,
            self.ok_btn,
            FontRole::Semibold,
            TextAlign::Center,
            (255, 255, 255),
            0.98,
        );
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        if self.ok_btn.contains(lx, ly) {
            self.focus_idx = 0;
            self.pressed = Some(0);
            return PanelAction::Redraw;
        }
        if !self.cancel_label.is_empty() && self.cancel_btn.contains(lx, ly) {
            self.focus_idx = 1;
            self.pressed = Some(1);
            return PanelAction::Redraw;
        }
        if !self.other_label.is_empty() && self.other_btn.contains(lx, ly) {
            self.focus_idx = 2;
            self.pressed = Some(2);
            return PanelAction::Redraw;
        }
        self.pressed = None;
        PanelAction::None
    }

    fn on_release(&mut self, lx: f32, ly: f32) -> PanelAction {
        let Some(pressed) = self.pressed.take() else {
            return PanelAction::None;
        };
        if pressed == 0 && self.ok_btn.contains(lx, ly) {
            self.confirmed = true;
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if pressed == 1 && !self.cancel_label.is_empty() && self.cancel_btn.contains(lx, ly) {
            self.confirmed = false;
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if pressed == 2 && self.other_btn.contains(lx, ly) {
            self.other = true;
            return PanelAction::Close(PanelOutcome::Closed);
        }
        PanelAction::Redraw
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 {
            self.confirmed = false;
            PanelAction::Close(PanelOutcome::Closed)
        } else if (vk == VK_TAB.0 || vk == VK_LEFT.0 || vk == VK_RIGHT.0)
            && !self.cancel_label.is_empty()
        {
            // As they are from left to right.
            let order: &[usize] = if self.other_label.is_empty() { &[1, 0] } else { &[2, 1, 0] };
            let at = order.iter().position(|&one| one == self.focus_idx).unwrap_or(0);
            let step = if vk == VK_LEFT.0 { order.len() - 1 } else { 1 };
            self.focus_idx = order[(at + step) % order.len()];
            PanelAction::Redraw
        } else if vk == VK_RETURN.0 || vk == VK_SPACE.0 {
            self.confirmed = self.focus_idx == 0 || self.cancel_label.is_empty();
            self.other = self.focus_idx == 2;
            PanelAction::Close(PanelOutcome::Closed)
        } else {
            PanelAction::None
        }
    }
}

/// What was chosen of three.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// Goes ahead with what was asked.
    Yes,
    No,
    /// The third one, which is on the left.
    Other,
}

/// Asks something that has a third answer: `labels` are to go ahead, not to, and the third, which has
/// the focus, as it does no harm.
pub fn show_choice_dialog(
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    (title, body): (&str, &str),
    [confirm, cancel, other]: [&str; 3],
    backdrop: GlassBackdropContext<'_>,
) -> Answer {
    let panel = ConfirmPanel::choice(title, body, [confirm, cancel, other]);
    let panel = run_confirm_panel(panel, monitor_rect, theme, dpi_scale, backdrop);
    match panel {
        ConfirmPanel { other: true, .. } => Answer::Other,
        ConfirmPanel { confirmed: true, .. } => Answer::Yes,
        _ => Answer::No,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show_confirm_dialog(
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    title: &str,
    body: &str,
    confirm_label: &str,
    cancel_label: &str,
    destructive: bool,
    backdrop: GlassBackdropContext<'_>,
) -> bool {
    let panel = ConfirmPanel::new(title, body, confirm_label, cancel_label, destructive);
    run_confirm_panel(panel, monitor_rect, theme, dpi_scale, backdrop).confirmed
}

/// Shows a compact `264×158` pill confirmation alert on Mako's Liquid Glass with a custom confirm
/// button accent (e.g. Calculator delete orange `#FF9F0A` / `#FF9500`). Starts focus on Cancel.
#[allow(clippy::too_many_arguments)]
pub fn show_confirm_dialog_styled(
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    title: &str,
    body: &str,
    confirm_label: &str,
    cancel_label: &str,
    confirm_rgb: (u8, u8, u8),
    backdrop: GlassBackdropContext<'_>,
) -> bool {
    let mut panel = ConfirmPanel::new(title, body, confirm_label, cancel_label, false);
    panel.confirm_rgb_override = Some(confirm_rgb);
    panel.compact_pill = true;
    panel.focus_idx = 1;
    run_confirm_panel(panel, monitor_rect, theme, dpi_scale, backdrop).confirmed
}

/// Asks the user to let `mako-ctl` control this Mako, which has the rights of an administrator. It
/// starts on the button that says no: a key meant for something else does not say yes.
pub fn show_allow_tools_dialog(
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    lang: Language,
    backdrop: GlassBackdropContext<'_>,
) -> bool {
    run_confirm_panel(ConfirmPanel::allow_tools(lang), monitor_rect, theme, dpi_scale, backdrop).confirmed
}

/// Splits `text` into lines no wider than `width`, keeping its own line breaks, cutting after
/// `most` lines.
pub(super) fn wrap(text: &str, width: f32, most: usize, measure: &mut dyn FnMut(&str) -> f32) -> Vec<String> {
    let mut lines = Vec::new();
    'all: for paragraph in text.lines() {
        let mut line = String::new();
        // A space that does not break holds its words together ("Quitter ?").
        let breaks = |ch: char| ch.is_whitespace() && !matches!(ch, '\u{a0}' | '\u{202f}');
        for word in paragraph.split(breaks).filter(|word| !word.is_empty()) {
            let joined = if line.is_empty() {
                word.to_string()
            } else {
                format!("{line} {word}")
            };
            if measure(&joined) <= width {
                line = joined;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            // A word wider than the sheet (an address, a key) is cut by characters.
            for ch in word.chars() {
                line.push(ch);
                if measure(&line) > width && line.chars().count() > 1 {
                    line.pop();
                    lines.push(std::mem::take(&mut line));
                    line.push(ch);
                }
                if lines.len() > most {
                    break 'all;
                }
            }
        }
        lines.push(line);
        if lines.len() > most {
            break;
        }
    }
    if lines.len() > most {
        lines.truncate(most);
        if let Some(last) = lines.last_mut() {
            last.push('…');
        }
    }
    lines
}

impl ConfirmPanel {
    pub(super) fn choice(title: &str, body: &str, [confirm, cancel, other]: [&str; 3]) -> Self {
        Self { other_label: other.to_string(), focus_idx: 2, ..Self::new(title, body, confirm, cancel, false) }
    }

    /// One of the buttons that do not go ahead: 1 cancels, 2 is the third.
    fn draw_plain(&self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>, which: usize) {
        let s = c.scale;
        let (rect, label) =
            if which == 1 { (self.cancel_btn, &self.cancel_label) } else { (self.other_btn, &self.other_label) };
        let pressed = self.pressed == Some(which);
        let hovered = c.over(hover_pt, rect);
        c.draw_card(rect, 9.0 * s, hovered || pressed);
        if pressed {
            c.fill_rounded_rect(rect, 9.0 * s, c.hover_rgb(), 0.14);
        }
        if self.focus_idx == which {
            c.draw_focus_ring(rect, 9.0 * s);
        }
        c.draw_text(label, rect, FontRole::Regular, TextAlign::Center, c.text_rgb(), 0.94);
    }

    /// The body in as many lines as there is room for between the title and the buttons.
    pub(super) fn body_lines(c: &PanelCanvas<'_>, body: &str, width: f32) -> Vec<String> {
        let mut measure = |text: &str| c.measure_text_w(text, FontRole::Small);
        wrap(body, width, 2, &mut measure)
    }

    fn new(title: &str, body: &str, confirm: &str, cancel: &str, destructive: bool) -> Self {
        let zero = UiRect::new(0.0, 0.0, 0.0, 0.0);
        Self {
            title: title.to_string(),
            body: body.to_string(),
            confirm_label: confirm.to_string(),
            cancel_label: cancel.to_string(),
            destructive,
            confirm_rgb_override: None,
            compact_pill: false,
            other_label: String::new(),
            confirmed: false,
            other: false,
            focus_idx: 0,
            pressed: None,
            ok_btn: zero,
            cancel_btn: zero,
            other_btn: zero,
        }
    }

    pub(super) fn allow_tools(lang: Language) -> Self {
        let s = ui_strings(lang);
        let (title, body) = (s.allow_tools_title, s.allow_tools_body);
        let panel = Self::new(title, body, s.allow_tools_yes, s.allow_tools_no, false);
        Self { focus_idx: 1, ..panel }
    }
}

fn run_confirm_panel(
    mut panel: ConfirmPanel,
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    backdrop: GlassBackdropContext<'_>,
) -> ConfirmPanel {
    let _ = run_glass_panel(
        (monitor_rect.x, monitor_rect.y),
        AnchorPlacement::Below,
        true,
        monitor_rect,
        theme,
        dpi_scale,
        backdrop,
        &[],
        None,
        &mut panel,
        None,
    );
    panel
}

