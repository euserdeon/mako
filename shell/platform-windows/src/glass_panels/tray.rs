use super::*;

// ---------------------------------------------------------------------------
// 7. System Tray Panel (Liquid Glass popover with individual Menu Bar pinning)
// ---------------------------------------------------------------------------

pub(super) type TrayPinChangeCb<'a> = &'a dyn Fn(&[String], &[TrayIconEntry]);

pub(super) struct TrayPanel<'a> {
    pub(super) items: Vec<TrayIconEntry>,
    pub(super) pinned_keys: Vec<String>,
    pub(super) lang: Language,
    pub(super) scale: f32,
    pub(super) focused: Option<usize>,
    pub(super) scroll_y: f32,
    pub(super) scroll_target: f32,
    /// Animated highlight pill position & visibility (spring-driven, settles to 0% idle).
    pub(super) pill_y: f32,
    pub(super) pill_vel: f32,
    pub(super) pill_alpha: f32,
    pub(super) pill_alpha_vel: f32,
    pub(super) pill_target_y: f32,
    pub(super) pill_visible: bool,
    /// Cached interactive rects in card coordinates (updated during `draw`).
    pub(super) refresh_rect: UiRect,
    pub(super) footer_rect: UiRect,
    pub(super) list_viewport: UiRect,
    pub(super) row_rects: Vec<(usize, UiRect, UiRect, UiRect)>, // (item_idx, row, pin_btn, menu_btn)
    pub(super) on_pins_changed: Option<TrayPinChangeCb<'a>>,
}

impl<'a> TrayPanel<'a> {
    pub(super) const WIDTH_DIP: f32 = 308.0;
    pub(super) const HEADER_H_DIP: f32 = 42.0;
    pub(super) const ROW_H_DIP: f32 = 42.0;
    pub(super) const FOOTER_H_DIP: f32 = 42.0;
    pub(super) const MAX_VISIBLE_ROWS: usize = 7;

    pub(super) fn new(
        items: Vec<TrayIconEntry>,
        pinned_keys: Vec<String>,
        lang: Language,
        scale: f32,
        on_pins_changed: Option<TrayPinChangeCb<'a>>,
    ) -> Self {
        Self {
            items,
            pinned_keys,
            lang,
            scale: scale.clamp(1.0, 2.5),
            focused: None,
            scroll_y: 0.0,
            scroll_target: 0.0,
            pill_y: 0.0,
            pill_vel: 0.0,
            pill_alpha: 0.0,
            pill_alpha_vel: 0.0,
            pill_target_y: 0.0,
            pill_visible: false,
            refresh_rect: UiRect::new(0.0, 0.0, 0.0, 0.0),
            footer_rect: UiRect::new(0.0, 0.0, 0.0, 0.0),
            list_viewport: UiRect::new(0.0, 0.0, 0.0, 0.0),
            row_rects: Vec::new(),
            on_pins_changed,
        }
    }

    pub(super) fn list_height_dip(&self) -> f32 {
        if self.items.is_empty() {
            92.0
        } else {
            let visible = self.items.len().clamp(1, Self::MAX_VISIBLE_ROWS) as f32;
            visible * Self::ROW_H_DIP + 8.0
        }
    }

    pub(super) fn content_height_px(&self, s: f32) -> f32 {
        self.items.len() as f32 * Self::ROW_H_DIP * s + 8.0 * s
    }

    pub(super) fn max_scroll_px(&self, s: f32) -> f32 {
        (self.content_height_px(s) - self.list_height_dip() * s).max(0.0)
    }

    pub(super) fn clamp_scroll(&mut self) {
        let max_s = self.max_scroll_px(self.scale);
        self.scroll_target = self.scroll_target.clamp(0.0, max_s);
        self.scroll_y = self.scroll_y.clamp(0.0, max_s);
    }

    pub(super) fn ensure_focused_visible(&mut self) {
        let Some(idx) = self.focused else {
            return;
        };
        let s = self.scale;
        let row_h = Self::ROW_H_DIP * s;
        let top = idx as f32 * row_h;
        let bot = top + row_h;
        let view_h = (self.list_height_dip() - 8.0) * s;
        if top < self.scroll_target {
            self.scroll_target = top;
        } else if bot > self.scroll_target + view_h {
            self.scroll_target = (bot - view_h).max(0.0);
        }
        self.clamp_scroll();
    }

    pub(super) fn toggle_pin_at(&mut self, idx: usize) {
        let Some(item) = self.items.get_mut(idx) else {
            return;
        };
        let key = item.id.clone();
        if let Some(pos) = self
            .pinned_keys
            .iter()
            .position(|k| k.trim().eq_ignore_ascii_case(&key))
        {
            self.pinned_keys.remove(pos);
            item.is_pinned = false;
        } else {
            self.pinned_keys.push(key);
            item.is_pinned = true;
        }
        // Re-sync `is_pinned` flags for all entries sharing the same key & keep order stable.
        for it in &mut self.items {
            it.is_pinned = self
                .pinned_keys
                .iter()
                .any(|k| k.trim().eq_ignore_ascii_case(&it.id));
        }
        if let Some(cb) = self.on_pins_changed {
            cb(&self.pinned_keys, &self.items);
        }
    }

    pub(super) fn refresh_live(&mut self) {
        let fresh = query_tray_icons(&self.pinned_keys);
        self.items = fresh;
        if let Some(idx) = self.focused
            && idx >= self.items.len()
        {
            self.focused = self.items.len().checked_sub(1);
        }
        self.clamp_scroll();
        if let Some(cb) = self.on_pins_changed {
            cb(&self.pinned_keys, &self.items);
        }
    }

    pub(super) fn invoke_row(&self, idx: usize, action: TrayAction) -> PanelAction {
        let Some(item) = self.items.get(idx) else {
            return PanelAction::None;
        };
        let _ = invoke_tray_icon(&item.uia_name, item.exe_path.as_deref(), action);
        PanelAction::Close(PanelOutcome::Closed)
    }

    pub(super) fn draw_pin_glyph(
        c: &mut PanelCanvas<'_>,
        r: UiRect,
        pinned: bool,
        rgb: (u8, u8, u8),
        alpha: f32,
    ) {
        let s = c.scale;
        let cx = r.cx();
        let cy = r.cy();
        if pinned {
            // Solid accent-tinted diamond/pin badge when pinned to the top menu bar.
            c.fill_circle(cx, cy, 4.2 * s, rgb, alpha);
            c.fill_circle(cx, cy, 1.8 * s, (255, 255, 255), 0.95);
        } else {
            // Crisp hollow ring when unpinned.
            c.stroke_circle(cx, cy, 4.0 * s, rgb, alpha);
        }
    }

    pub(super) fn draw_dots_glyph(c: &mut PanelCanvas<'_>, r: UiRect, rgb: (u8, u8, u8), alpha: f32) {
        let s = c.scale;
        let cy = r.cy();
        let dot_r = 1.25 * s;
        for dx in [-4.0, 0.0, 4.0] {
            c.fill_circle(r.cx() + dx * s, cy, dot_r, rgb, alpha);
        }
    }

    pub(super) fn draw_refresh_glyph(c: &mut PanelCanvas<'_>, r: UiRect, rgb: (u8, u8, u8), alpha: f32) {
        let s = c.scale;
        let cx = r.cx();
        let cy = r.cy();
        c.stroke_circle(cx, cy, 4.8 * s, rgb, alpha);
        c.fill_circle(cx + 3.4 * s, cy - 3.4 * s, 1.5 * s, rgb, alpha);
    }
}

impl GlassPanelController for TrayPanel<'_> {
    fn size_dip(&self) -> (f32, f32) {
        (
            Self::WIDTH_DIP,
            Self::HEADER_H_DIP + self.list_height_dip() + Self::FOOTER_H_DIP + 4.0,
        )
    }

    fn on_hover(&mut self, pt: Option<(f32, f32)>) {
        if let Some((lx, ly)) = pt
            && let Some(&(idx, row, _, _)) = self
                .row_rects
                .iter()
                .find(|(_, row, _, _)| row.contains(lx, ly))
        {
            self.focused = Some(idx);
            if !self.pill_visible {
                self.pill_y = row.y;
                self.pill_vel = 0.0;
            }
            self.pill_target_y = row.y;
            self.pill_visible = true;
            return;
        }
        self.pill_visible = false;
    }

    fn animate(&mut self, dt: f32) {
        let dt = dt.clamp(0.001, 0.05);
        // Smooth scroll spring
        let diff = self.scroll_target - self.scroll_y;
        if diff.abs() > 0.25 {
            self.scroll_y += diff * (1.0 - (-18.0 * dt).exp());
        } else {
            self.scroll_y = self.scroll_target;
        }
        // Hover pill Y + opacity springs (viscous Liquid Glass settling)
        let target_a = if self.pill_visible { 1.0 } else { 0.0 };
        spring_substep(
            &mut self.pill_y,
            &mut self.pill_vel,
            self.pill_target_y,
            280.0,
            29.0,
            dt,
        );
        spring_substep(
            &mut self.pill_alpha,
            &mut self.pill_alpha_vel,
            target_a,
            240.0,
            26.0,
            dt,
        );
        if (self.pill_y - self.pill_target_y).abs() < 0.2 && self.pill_vel.abs() < 1.5 {
            self.pill_y = self.pill_target_y;
            self.pill_vel = 0.0;
        }
        if (self.pill_alpha - target_a).abs() < 0.01 && self.pill_alpha_vel.abs() < 0.05 {
            self.pill_alpha = target_a;
            self.pill_alpha_vel = 0.0;
        }
    }

    fn is_animating(&self) -> bool {
        let target_a = if self.pill_visible { 1.0 } else { 0.0 };
        (self.scroll_target - self.scroll_y).abs() > 0.25
            || (self.pill_y - self.pill_target_y).abs() > 0.2
            || self.pill_vel.abs() > 1.5
            || (self.pill_alpha - target_a).abs() > 0.01
            || self.pill_alpha_vel.abs() > 0.05
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        self.scale = c.scale;
        let s = c.scale;
        let w = Self::WIDTH_DIP * s;
        let pad = 12.0 * s;
        let strings = ui_strings(self.lang);
        let text = c.text_rgb();
        let muted = c.muted_rgb();
        let accent = c.accent_rgb();
        let hover_rgb = c.hover_rgb();
        let hover_a = c.hover_alpha();

        // 1. Header: title + live item count pill + refresh icon button.
        let header_h = Self::HEADER_H_DIP * s;
        let title_rect = UiRect::new(pad + 2.0 * s, 10.0 * s, w - pad * 2.0 - 44.0 * s, 22.0 * s);
        let title_str = if self.items.is_empty() {
            strings.tray_title.to_string()
        } else {
            format!("{}  ({})", strings.tray_title, self.items.len())
        };
        c.draw_text(
            &title_str,
            title_rect,
            FontRole::Title,
            TextAlign::Left,
            text,
            0.98,
        );

        let refresh_sz = 26.0 * s;
        let refresh_rect = UiRect::new(w - pad - refresh_sz, 8.0 * s, refresh_sz, refresh_sz);
        self.refresh_rect = refresh_rect;
        let refresh_hov = c.over(hover_pt, refresh_rect);
        if refresh_hov {
            c.fill_rounded_rect(refresh_rect, 7.0 * s, hover_rgb, hover_a * 1.15);
        }
        Self::draw_refresh_glyph(
            c,
            refresh_rect,
            if refresh_hov { text } else { muted },
            0.90,
        );

        c.draw_divider(pad, w - pad, header_h);

        // 2. Scrollable tray items list (or calm empty state).
        let list_top = header_h + 4.0 * s;
        let list_h = self.list_height_dip() * s;
        let viewport = UiRect::new(pad - 4.0 * s, list_top, w - (pad - 4.0 * s) * 2.0, list_h);
        self.list_viewport = viewport;
        self.row_rects.clear();

        if self.items.is_empty() {
            c.draw_text(
                strings.tray_empty,
                UiRect::new(pad, list_top + 22.0 * s, w - pad * 2.0, 20.0 * s),
                FontRole::Semibold,
                TextAlign::Center,
                text,
                0.90,
            );
            c.draw_text(
                strings.tray_empty_hint,
                UiRect::new(
                    pad + 4.0 * s,
                    list_top + 44.0 * s,
                    w - (pad + 4.0 * s) * 2.0,
                    18.0 * s,
                ),
                FontRole::Small,
                TextAlign::Center,
                muted,
                0.85,
            );
        } else {
            let max_scroll = self.max_scroll_px(s);
            let has_scroll = max_scroll > 0.5;
            let row_h = Self::ROW_H_DIP * s;
            let row_x = pad - 2.0 * s;
            let row_w = w - row_x * 2.0 - if has_scroll { 7.0 * s } else { 0.0 };
            let scroll = self.scroll_y;
            let pill_a = self.pill_alpha.clamp(0.0, 1.0);
            let pill_y = self.pill_y;
            let focused = self.focused;
            let items = &self.items;
            let mut rects_out = Vec::with_capacity(items.len());

            c.clipped(viewport, |c| {
                // Smooth gliding Liquid Glass hover pill behind the active row.
                if pill_a > 0.01 {
                    let pill_r = UiRect::new(row_x, pill_y, row_w, row_h - 2.0 * s);
                    c.fill_rounded_rect(pill_r, 10.0 * s, hover_rgb, hover_a * pill_a);
                }

                for (idx, item) in items.iter().enumerate() {
                    let ry = list_top + 4.0 * s + idx as f32 * row_h - scroll;
                    if ry + row_h < viewport.y || ry > viewport.bottom() {
                        continue;
                    }
                    let row = UiRect::new(row_x, ry, row_w, row_h - 2.0 * s);
                    let _ = c.over(hover_pt, row);
                    let btn_sz = 24.0 * s;
                    let menu_btn = UiRect::new(
                        row.right() - btn_sz - 6.0 * s,
                        row.cy() - btn_sz * 0.5,
                        btn_sz,
                        btn_sz,
                    );
                    let pin_btn = UiRect::new(
                        menu_btn.x - btn_sz - 4.0 * s,
                        row.cy() - btn_sz * 0.5,
                        btn_sz,
                        btn_sz,
                    );
                    rects_out.push((idx, row, pin_btn, menu_btn));

                    let is_focused = focused == Some(idx);
                    if is_focused && pill_a <= 0.05 {
                        c.fill_rounded_rect(row, 10.0 * s, hover_rgb, hover_a * 0.85);
                    }
                    if is_focused {
                        c.stroke_rounded_rect(row, 10.0 * s, 1.25 * s, accent, 0.55);
                    }

                    // App icon (24 DIP rounded) or crisp accent-tinted monogram fallback.
                    let icon_sz = 24.0 * s;
                    let icon_r =
                        UiRect::new(row.x + 8.0 * s, row.cy() - icon_sz * 0.5, icon_sz, icon_sz);
                    if let Some(bmp) = &item.icon {
                        c.draw_bitmap_rounded(bmp, icon_r, 6.0 * s);
                    } else {
                        c.fill_rounded_rect(
                            icon_r,
                            6.0 * s,
                            accent,
                            if c.dark { 0.30 } else { 0.18 },
                        );
                        let initial = item
                            .title
                            .chars()
                            .find(|ch| ch.is_alphanumeric())
                            .unwrap_or('•')
                            .to_uppercase()
                            .to_string();
                        c.draw_text(
                            &initial,
                            icon_r,
                            FontRole::Semibold,
                            TextAlign::Center,
                            text,
                            0.94,
                        );
                    }

                    // Title + live tooltip subtitle (skip duplicate subtitle if identical to title).
                    let tx = icon_r.right() + 9.0 * s;
                    let tw = (pin_btn.x - tx - 6.0 * s).max(24.0 * s);
                    let has_sub =
                        !item.tooltip.is_empty() && !item.tooltip.eq_ignore_ascii_case(&item.title);
                    if has_sub {
                        c.draw_text(
                            &item.title,
                            UiRect::new(tx, row.y + 4.0 * s, tw, 17.0 * s),
                            FontRole::Semibold,
                            TextAlign::Left,
                            text,
                            0.98,
                        );
                        c.draw_text(
                            &item.tooltip,
                            UiRect::new(tx, row.y + 21.0 * s, tw, 15.0 * s),
                            FontRole::Small,
                            TextAlign::Left,
                            muted,
                            0.86,
                        );
                    } else {
                        c.draw_text(
                            &item.title,
                            UiRect::new(tx, row.y + 10.0 * s, tw, 19.0 * s),
                            FontRole::Semibold,
                            TextAlign::Left,
                            text,
                            0.98,
                        );
                    }

                    // Pin to Menu Bar button (live toggle!)
                    let pin_hov = c.over(hover_pt, pin_btn);
                    if pin_hov {
                        c.fill_rounded_rect(pin_btn, 6.0 * s, hover_rgb, hover_a * 1.25);
                    }
                    let pin_rgb = if item.is_pinned {
                        accent
                    } else if pin_hov {
                        text
                    } else {
                        muted
                    };
                    Self::draw_pin_glyph(
                        c,
                        pin_btn,
                        item.is_pinned,
                        pin_rgb,
                        if item.is_pinned { 0.98 } else { 0.78 },
                    );

                    // Native context-menu (`...`) button
                    let menu_hov = c.over(hover_pt, menu_btn);
                    if menu_hov {
                        c.fill_rounded_rect(menu_btn, 6.0 * s, hover_rgb, hover_a * 1.25);
                    }
                    Self::draw_dots_glyph(c, menu_btn, if menu_hov { text } else { muted }, 0.84);
                }
            });
            if has_scroll {
                c.draw_overlay_scrollbar(viewport, scroll, max_scroll, 0.92);
            }
            self.row_rects = rects_out;
        }

        // 3. Footer divider + "Open Windows Tray…" escape-hatch button.
        let footer_y = list_top + list_h + 2.0 * s;
        c.draw_divider(pad, w - pad, footer_y);
        let footer_rect = UiRect::new(
            pad - 2.0 * s,
            footer_y + 6.0 * s,
            w - (pad - 2.0 * s) * 2.0,
            28.0 * s,
        );
        self.footer_rect = footer_rect;
        let footer_hov = c.over(hover_pt, footer_rect);
        if footer_hov {
            c.fill_rounded_rect(footer_rect, 8.0 * s, hover_rgb, hover_a);
        }
        c.draw_text(
            strings.tray_open_windows,
            UiRect::new(
                footer_rect.x + 8.0 * s,
                footer_rect.y + 4.0 * s,
                footer_rect.w - 16.0 * s,
                20.0 * s,
            ),
            FontRole::Regular,
            TextAlign::Left,
            if footer_hov { text } else { muted },
            0.94,
        );
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        if self.refresh_rect.contains(lx, ly) {
            self.refresh_live();
            return PanelAction::Redraw;
        }
        if self.footer_rect.contains(lx, ly) {
            open_native_tray_overflow();
            return PanelAction::Close(PanelOutcome::Closed);
        }
        for &(idx, row, pin_btn, menu_btn) in &self.row_rects {
            if pin_btn.contains(lx, ly) {
                self.focused = Some(idx);
                self.toggle_pin_at(idx);
                return PanelAction::Redraw;
            }
            if menu_btn.contains(lx, ly) {
                self.focused = Some(idx);
                return self.invoke_row(idx, TrayAction::ContextMenu);
            }
            if row.contains(lx, ly) {
                self.focused = Some(idx);
                return self.invoke_row(idx, TrayAction::Primary);
            }
        }
        PanelAction::None
    }

    fn on_right_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        for &(idx, row, _, _) in &self.row_rects {
            if row.contains(lx, ly) {
                self.focused = Some(idx);
                return self.invoke_row(idx, TrayAction::ContextMenu);
            }
        }
        PanelAction::None
    }

    fn on_wheel(&mut self, delta_lines: f32) -> bool {
        let max_s = self.max_scroll_px(self.scale);
        if max_s <= 0.5 {
            return false;
        }
        let prev = self.scroll_target;
        self.scroll_target = (self.scroll_target
            - delta_lines * Self::ROW_H_DIP * self.scale * 0.55)
            .clamp(0.0, max_s);
        (self.scroll_target - prev).abs() > 0.25
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 {
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if vk == VK_F5.0 {
            self.refresh_live();
            return PanelAction::Redraw;
        }
        if self.items.is_empty() {
            return PanelAction::None;
        }
        let len = self.items.len();
        if vk == VK_DOWN.0 {
            self.focused = Some(self.focused.map_or(0, |i| (i + 1) % len));
            self.ensure_focused_visible();
            return PanelAction::Redraw;
        }
        if vk == VK_UP.0 {
            self.focused = Some(self.focused.map_or(len - 1, |i| (i + len - 1) % len));
            self.ensure_focused_visible();
            return PanelAction::Redraw;
        }
        if vk == VK_HOME.0 {
            self.focused = Some(0);
            self.ensure_focused_visible();
            return PanelAction::Redraw;
        }
        if vk == VK_END.0 {
            self.focused = Some(len - 1);
            self.ensure_focused_visible();
            return PanelAction::Redraw;
        }
        if vk == VK_PRIOR.0 {
            self.focused = Some(
                self.focused
                    .unwrap_or(0)
                    .saturating_sub(Self::MAX_VISIBLE_ROWS),
            );
            self.ensure_focused_visible();
            return PanelAction::Redraw;
        }
        if vk == VK_NEXT.0 {
            self.focused = Some((self.focused.unwrap_or(0) + Self::MAX_VISIBLE_ROWS).min(len - 1));
            self.ensure_focused_visible();
            return PanelAction::Redraw;
        }
        if (vk == VK_RETURN.0 || vk == VK_SPACE.0)
            && let Some(idx) = self.focused
        {
            return self.invoke_row(idx, TrayAction::Primary);
        }
        let shift_down = unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0;
        if (vk == VK_APPS.0 || (vk == VK_F10.0 && shift_down))
            && let Some(idx) = self.focused
        {
            return self.invoke_row(idx, TrayAction::ContextMenu);
        }
        // 'P' toggles pinning the keyboard-focused tray icon onto the top menu bar.
        if vk == b'P' as u16
            && let Some(idx) = self.focused
        {
            self.toggle_pin_at(idx);
            return PanelAction::Redraw;
        }
        PanelAction::None
    }
}

/// Shows the interactive Liquid Glass System Tray popover below the top menu bar.
#[allow(clippy::too_many_arguments)]
pub fn show_tray_panel(
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    items: Vec<TrayIconEntry>,
    pinned_keys: Vec<String>,
    lang: Language,
    backdrop: GlassBackdropContext<'_>,
    scrub_targets: &[BarScrubTarget],
    scrub_current: Option<TopBarItemId>,
    on_pins_changed: &dyn Fn(&[String], &[TrayIconEntry]),
) -> PanelOutcome {
    let mut panel = TrayPanel::new(items, pinned_keys, lang, dpi_scale, Some(on_pins_changed));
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

