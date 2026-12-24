use super::*;

// ===========================================================================
// 5. Spotlight Universal Search (Floating Central Liquid Glass Bar)
// ===========================================================================

pub(super) const SPOTLIGHT_MAX_ROWS: usize = 7;

pub(super) struct SpotlightPanel {
    pub(super) lang: Language,
    pub(super) use_24h: bool,
    pub(super) quick_actions: bool,
    pub(super) query: TextField,
    pub(super) catalog: Arc<[SpotlightItem]>,
    pub(super) calendar: CalendarData,
    pub(super) runtime: Runtime,
    pub(super) now: DateTime,
    pub(super) now_ms: u64,
    pub(super) results: Vec<SpotlightEntry>,
    pub(super) selected: usize,
    pub(super) pressed: Option<usize>,
    pub(super) input_rect: UiRect,
    pub(super) input_scroll_x: f32,
    /// Cumulative x-offset (px, un-scrolled) for each character boundary `0..=query.len()`.
    pub(super) char_xs: Vec<f32>,
    pub(super) row_rects: Vec<UiRect>,
}

pub(super) fn current_ui_modifiers() -> UiModifiers {
    // Tests press keys of their own: whoever types on the PC meanwhile is not part of them.
    if cfg!(test) {
        return UiModifiers { ctrl: false, shift: false, alt: false };
    }
    // SAFETY: `GetKeyState` queries the thread's synchronous key state table without side effects.
    unsafe {
        UiModifiers {
            ctrl: GetKeyState(VK_CONTROL.0 as i32) < 0,
            shift: GetKeyState(VK_SHIFT.0 as i32) < 0,
            alt: GetKeyState(VK_MENU.0 as i32) < 0,
        }
    }
}

pub(super) fn spotlight_now_snapshot() -> (DateTime, u64) {
    let clock = LocalClockNow::now();
    let local = DateTime {
        date: Date::new(clock.year, clock.month, clock.day),
        time: TimeOfDay::new(clock.hour, clock.minute),
    };
    let unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64);
    (local, unix_ms)
}

pub(super) fn rgb_from_u32(hex: u32) -> (u8, u8, u8) {
    (
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
    )
}

/// The round mark of a search result with no icon of its own, centred on `bcx`, `bcy`.
pub(super) fn draw_result_badge(
    c: &mut PanelCanvas<'_>,
    item: &SpotlightEntry,
    bcx: f32,
    bcy: f32,
    is_sel: bool,
) {
    let s = c.scale;
    let (badge_bg, badge_bg_alpha, badge_fg) = if is_sel {
        ((255, 255, 255), 0.24, (255, 255, 255))
    } else if let Some(rgb) = item.accent_rgb {
        let tint = rgb_from_u32(rgb);
        (tint, 0.20, tint)
    } else {
        match item.kind {
            SpotlightItemKind::Timer => ((255, 159, 10), 0.20, (255, 159, 10)),
            SpotlightItemKind::Alarm => ((255, 105, 97), 0.20, (255, 105, 97)),
            SpotlightItemKind::Action => {
                let glyph = if c.dark {
                    mix_rgb(c.accent_rgb(), (255, 255, 255), 0.45)
                } else {
                    c.accent_rgb()
                };
                (c.accent_rgb(), 0.18, glyph)
            }
            SpotlightItemKind::Calculator | SpotlightItemKind::Converter => {
                ((48, 209, 88), 0.18, (48, 209, 88))
            }
            SpotlightItemKind::OpenWindow => ((64, 156, 255), 0.20, (64, 156, 255)),
            SpotlightItemKind::Clipboard => ((175, 130, 255), 0.20, (175, 130, 255)),
            _ => (c.hover_rgb(), 0.14, c.text_rgb()),
        }
    };
    c.fill_circle(bcx, bcy, 13.0 * s, badge_bg, badge_bg_alpha);
    use mako_ui::cupertino as set;
    let icon = match item.kind {
        SpotlightItemKind::Action => set::BOLT_FILL,
        SpotlightItemKind::Setting => set::SLIDER_HORIZONTAL_3,
        SpotlightItemKind::Clipboard => set::DOC_ON_CLIPBOARD_FILL,
        SpotlightItemKind::Timer => set::TIMER,
        SpotlightItemKind::Alarm => set::ALARM,
        SpotlightItemKind::CalendarEvent => set::CALENDAR,
        SpotlightItemKind::Calculator => set::EQUAL,
        SpotlightItemKind::Converter => set::ARROW_RIGHT_ARROW_LEFT,
        SpotlightItemKind::OpenWindow => set::MACWINDOW,
        SpotlightItemKind::App | SpotlightItemKind::Tool => set::SQUARE_GRID_2X2_FILL,
        SpotlightItemKind::Folder => set::FOLDER,
        SpotlightItemKind::RecentFile => set::DOC_FILL,
    };
    c.draw_symbol(icon, bcx, bcy, 14.0 * s, badge_fg, 0.96);
}

impl SpotlightPanel {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        catalog: Arc<[SpotlightItem]>,
        calendar: CalendarData,
        runtime: Runtime,
        now: DateTime,
        now_ms: u64,
        lang: Language,
        use_24h: bool,
        quick_actions: bool,
    ) -> Self {
        let mut s = Self {
            lang,
            use_24h,
            quick_actions,
            query: TextField::new("", 96),
            catalog,
            calendar,
            runtime,
            now,
            now_ms,
            results: Vec::new(),
            selected: 0,
            pressed: None,
            input_rect: UiRect::new(0.0, 0.0, 0.0, 0.0),
            input_scroll_x: 0.0,
            char_xs: vec![0.0],
            row_rects: Vec::new(),
        };
        s.recompute_results();
        s
    }

    pub(super) fn recompute_results(&mut self) {
        self.results = build_spotlight_results(
            self.query.text(),
            &self.catalog,
            &self.calendar,
            &self.runtime,
            self.now,
            self.now_ms,
            self.lang,
            self.use_24h,
            self.quick_actions,
            SPOTLIGHT_MAX_ROWS,
        );
        self.pressed = None;
        if self.selected >= self.results.len() {
            self.selected = 0;
        }
    }

    pub(super) fn hit_row(&self, lx: f32, ly: f32) -> Option<usize> {
        self.row_rects.iter().position(|r| r.contains(lx, ly))
    }

    pub(super) fn step_selection(&mut self, delta: isize) -> bool {
        if self.results.is_empty() {
            return false;
        }
        let len = self.results.len() as isize;
        let next = (self.selected as isize + delta).rem_euclid(len) as usize;
        if next != self.selected {
            self.selected = next;
            return true;
        }
        false
    }

    pub(super) fn activate_index(&self, idx: usize) -> PanelAction {
        let Some(entry) = self.results.get(idx) else {
            return PanelAction::None;
        };
        match &entry.action {
            SpotlightAction::CopyText(text) => {
                copy_text_to_clipboard(text);
                PanelAction::Close(PanelOutcome::Closed)
            }
            SpotlightAction::OpenFinderPath(path) => {
                PanelAction::Close(PanelOutcome::OpenFinderFolder(path.clone()))
            }
            SpotlightAction::LaunchTarget(target) => {
                PanelAction::Close(PanelOutcome::LaunchApp(target.clone()))
            }
            action => PanelAction::Close(PanelOutcome::SpotlightAction(action.clone())),
        }
    }
}

impl GlassPanelController for SpotlightPanel {
    fn supports_scrub(&self) -> bool {
        false
    }

    fn size_dip(&self) -> (f32, f32) {
        (600.0, 444.0)
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let str_tbl = ui_strings(self.lang);
        let pad = 16.0 * s;
        let inner_w = 600.0 * s - pad * 2.0;

        // Top Search Input Bar
        let input_h = 46.0 * s;
        draw_search_icon(
            c.buf,
            c.w,
            c.h,
            c.ox + pad + 12.0 * s,
            c.oy + pad + input_h * 0.5,
            s * 1.15,
            c.text_rgb(),
            0.85,
            0.0,
        );
        let text_rect = UiRect::new(pad + 34.0 * s, pad, inner_w - 40.0 * s, input_h);
        self.input_rect = text_rect;
        let query = self.query.text().to_string();
        self.char_xs.clear();
        self.char_xs.push(0.0);
        if query.is_empty() {
            self.input_scroll_x = 0.0;
            c.draw_text(
                str_tbl.search_placeholder,
                text_rect,
                FontRole::Title,
                TextAlign::Left,
                c.muted_rgb(),
                0.72,
            );
            let caret = UiRect::new(
                text_rect.x + 1.0 * s,
                text_rect.y + 11.0 * s,
                1.8 * s,
                24.0 * s,
            );
            c.fill_rounded_rect(caret, 1.0 * s, c.accent_rgb(), 0.92);
        } else {
            let mut acc = 0.0f32;
            let mut ch_buf = [0u8; 4];
            for ch in query.chars() {
                acc += c.measure_text_w(ch.encode_utf8(&mut ch_buf), FontRole::Title);
                self.char_xs.push(acc);
            }
            let total_w = self.char_xs.last().copied().unwrap_or(0.0);
            let avail_w = (text_rect.w - 4.0 * s).max(16.0);
            let caret_idx = self.query.cursor().min(self.char_xs.len().saturating_sub(1));
            let caret_x = self.char_xs[caret_idx];
            if total_w <= avail_w {
                self.input_scroll_x = 0.0;
            } else {
                let margin = 12.0 * s;
                if caret_x - self.input_scroll_x > avail_w - margin {
                    self.input_scroll_x = (caret_x - (avail_w - margin)).max(0.0);
                } else if caret_x - self.input_scroll_x < margin {
                    self.input_scroll_x = (caret_x - margin).max(0.0);
                }
                self.input_scroll_x = self.input_scroll_x.clamp(0.0, (total_w - avail_w).max(0.0));
            }
            let scroll_x = self.input_scroll_x;
            let sel = self.query.selection();
            let char_xs = &self.char_xs;
            c.clipped(text_rect, |c| {
                if let Some((from, to)) = sel {
                    let x0 = char_xs.get(from).copied().unwrap_or(0.0) - scroll_x;
                    let x1 = char_xs.get(to).copied().unwrap_or(total_w) - scroll_x;
                    if x1 > x0 {
                        c.fill_rounded_rect(
                            UiRect::new(
                                text_rect.x + x0,
                                text_rect.y + 9.0 * s,
                                (x1 - x0).max(2.0 * s),
                                28.0 * s,
                            ),
                            5.0 * s,
                            c.accent_rgb(),
                            0.32,
                        );
                    }
                }
                c.draw_text(
                    &query,
                    UiRect::new(
                        text_rect.x - scroll_x,
                        text_rect.y,
                        total_w.max(text_rect.w) + 8.0 * s,
                        text_rect.h,
                    ),
                    FontRole::Title,
                    TextAlign::Left,
                    c.text_rgb(),
                    0.98,
                );
                // Crisp caret line at the exact scrolled TextField cursor position
                let caret = UiRect::new(
                    text_rect.x + (caret_x - scroll_x) + 1.0 * s,
                    text_rect.y + 11.0 * s,
                    1.8 * s,
                    24.0 * s,
                );
                c.fill_rounded_rect(caret, 1.0 * s, c.accent_rgb(), 0.92);
            });
        }

        c.draw_divider(pad, pad + inner_w, pad + input_h + 6.0 * s);

        // Results List
        self.row_rects.clear();
        let mut y = pad + input_h + 14.0 * s;
        if self.results.is_empty() {
            c.draw_text(
                str_tbl.search_no_results,
                UiRect::new(pad, y + 20.0 * s, inner_w, 24.0 * s),
                FontRole::Regular,
                TextAlign::Center,
                c.muted_rgb(),
                0.78,
            );
        } else {
            for (idx, item) in self.results.iter().enumerate() {
                let row = UiRect::new(pad - 4.0 * s, y, inner_w + 8.0 * s, 44.0 * s);
                self.row_rects.push(row);
                let is_sel = idx == self.selected;
                let is_pressed = self.pressed == Some(idx);
                let is_hov = c.over(hover_pt, row);
                if is_sel {
                    let alpha = if is_pressed { 0.76 } else { 0.90 };
                    c.fill_rounded_rect(row, 10.0 * s, c.accent_rgb(), alpha);
                } else if is_pressed {
                    c.fill_rounded_rect(
                        row,
                        10.0 * s,
                        c.hover_rgb(),
                        (c.hover_alpha() * 1.45).min(0.45),
                    );
                } else if is_hov {
                    c.fill_rounded_rect(row, 10.0 * s, c.hover_rgb(), c.hover_alpha());
                }

                draw_result_badge(c, item, row.x + 22.0 * s, row.cy(), is_sel);

                let fg = if is_sel {
                    (255, 255, 255)
                } else {
                    c.text_rgb()
                };
                // Nearer to the text than elsewhere: clear glass may be of any tone under it.
                let sub_fg = if is_sel {
                    (235, 244, 255)
                } else {
                    mix_rgb(c.muted_rgb(), c.text_rgb(), 0.5)
                };
                c.draw_text(
                    &item.title,
                    UiRect::new(
                        row.x + 44.0 * s,
                        row.y + 4.0 * s,
                        row.w - 56.0 * s,
                        20.0 * s,
                    ),
                    FontRole::Semibold,
                    TextAlign::Left,
                    fg,
                    0.98,
                );
                c.draw_text(
                    &item.subtitle,
                    UiRect::new(
                        row.x + 44.0 * s,
                        row.y + 23.0 * s,
                        row.w - 56.0 * s,
                        16.0 * s,
                    ),
                    FontRole::Small,
                    TextAlign::Left,
                    sub_fg,
                    0.88,
                );
                y += 46.0 * s;
            }
        }

        // Bottom keyboard hint bar
        let footer_y = 444.0 * s - 32.0 * s;
        c.draw_divider(pad, pad + inner_w, footer_y);
        c.draw_text(
            str_tbl.search_footer_hint,
            UiRect::new(pad, footer_y + 6.0 * s, inner_w, 18.0 * s),
            FontRole::Small,
            TextAlign::Center,
            c.muted_rgb(),
            0.78,
        );
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        if self.input_rect.contains(lx, ly) {
            let target_x = (lx - self.input_rect.x + self.input_scroll_x).max(0.0);
            let idx = self
                .char_xs
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| {
                    (**a - target_x)
                        .abs()
                        .total_cmp(&(**b - target_x).abs())
                })
                .map_or(0, |(i, _)| i);
            self.query.move_to(idx, current_ui_modifiers().shift);
            self.pressed = None;
            return PanelAction::Redraw;
        }
        if let Some(idx) = self.hit_row(lx, ly) {
            self.selected = idx;
            self.pressed = Some(idx);
            return PanelAction::Redraw;
        }
        self.pressed = None;
        PanelAction::None
    }

    fn on_release(&mut self, lx: f32, ly: f32) -> PanelAction {
        let Some(pressed) = self.pressed.take() else {
            return PanelAction::None;
        };
        if self.hit_row(lx, ly) == Some(pressed) {
            self.selected = pressed;
            return self.activate_index(pressed);
        }
        PanelAction::Redraw
    }

    fn on_wheel(&mut self, delta_lines: f32) -> bool {
        if delta_lines > 0.0 {
            self.step_selection(-1)
        } else if delta_lines < 0.0 {
            self.step_selection(1)
        } else {
            false
        }
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 {
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if vk == VK_DOWN.0 {
            return if self.step_selection(1) {
                PanelAction::Redraw
            } else {
                PanelAction::None
            };
        }
        if vk == VK_UP.0 {
            return if self.step_selection(-1) {
                PanelAction::Redraw
            } else {
                PanelAction::None
            };
        }
        if vk == VK_TAB.0 {
            let delta = if current_ui_modifiers().shift { -1 } else { 1 };
            return if self.step_selection(delta) {
                PanelAction::Redraw
            } else {
                PanelAction::None
            };
        }
        if vk == VK_PRIOR.0 && !self.results.is_empty() && self.selected != 0 {
            self.selected = 0;
            return PanelAction::Redraw;
        }
        if vk == VK_NEXT.0 && !self.results.is_empty() && self.selected + 1 != self.results.len() {
            self.selected = self.results.len() - 1;
            return PanelAction::Redraw;
        }
        if vk == VK_RETURN.0 {
            return self.activate_index(self.selected);
        }
        let mut clipboard = SystemClipboard;
        match self
            .query
            .key(to_ui_key(vk), current_ui_modifiers(), &mut clipboard)
        {
            FieldEvent::Edited => {
                self.recompute_results();
                PanelAction::Redraw
            }
            FieldEvent::Moved => PanelAction::Redraw,
            FieldEvent::Kept | FieldEvent::Ignored => PanelAction::None,
        }
    }

    fn on_char(&mut self, ch: char) -> bool {
        match self.query.char(ch) {
            FieldEvent::Edited => {
                self.recompute_results();
                true
            }
            FieldEvent::Moved => true,
            FieldEvent::Kept | FieldEvent::Ignored => false,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show_spotlight_search(
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    catalog: Arc<[SpotlightItem]>,
    lang: Language,
    use_24h: bool,
    quick_actions: bool,
    backdrop: GlassBackdropContext<'_>,
) -> PanelOutcome {
    let (calendar, runtime) = crate::ecosystem::load_calendar_snapshot();
    let (now, now_ms) = spotlight_now_snapshot();
    let mut panel = SpotlightPanel::new(
        catalog,
        calendar,
        runtime,
        now,
        now_ms,
        lang,
        use_24h,
        quick_actions,
    );
    run_glass_panel(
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
    )
}

