use super::*;

// ===========================================================================
// 4b. Live Timers & Agenda Popover (Menu Bar Live Pill)
// ===========================================================================

pub(super) const LIVE_PRESET_MINUTES: [u32; 4] = [5, 10, 15, 25];
pub(super) const LIVE_MAX_TIMERS: usize = 3;
pub(super) const LIVE_MAX_EVENTS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LiveHit {
    TimerToggle(ItemId),
    TimerAddMin(ItemId),
    TimerRemove(ItemId),
    Preset(u32),
    Event(ItemId, Date),
    OpenTimers,
    OpenCalendar,
}

pub(super) struct LiveAgendaTimerPanel {
    pub(super) lang: Language,
    pub(super) use_24h: bool,
    pub(super) calendar: CalendarData,
    pub(super) runtime: Runtime,
    pub(super) now: DateTime,
    pub(super) now_ms: u64,
    pub(super) timers: Vec<LiveTimer>,
    pub(super) events: Vec<UpcomingEvent>,
    pub(super) hits: Vec<(UiRect, LiveHit)>,
    pub(super) focused: Option<LiveHit>,
    pub(super) pressed: Option<LiveHit>,
    /// When `true` (production), timer mutations also persist via `spawn_calendar_command`.
    pub(super) dispatch_ipc: bool,
}

impl LiveAgendaTimerPanel {
    pub(super) fn new(
        calendar: CalendarData,
        runtime: Runtime,
        now: DateTime,
        now_ms: u64,
        lang: Language,
        use_24h: bool,
        dispatch_ipc: bool,
    ) -> Self {
        let mut s = Self {
            lang,
            use_24h,
            calendar,
            runtime,
            now,
            now_ms,
            timers: Vec::new(),
            events: Vec::new(),
            hits: Vec::new(),
            focused: None,
            pressed: None,
            dispatch_ipc,
        };
        s.refresh_lists();
        s
    }

    pub(super) fn refresh_lists(&mut self) {
        self.timers = active_timers(&self.calendar, &self.runtime, self.now_ms);
        self.timers.truncate(LIVE_MAX_TIMERS);
        self.events = upcoming_events(&self.calendar, self.now, 2, LIVE_MAX_EVENTS);
        if let Some(foc) = self.focused
            && !self.order().contains(&foc)
        {
            self.focused = None;
        }
    }

    pub(super) fn order(&self) -> Vec<LiveHit> {
        let mut items = Vec::with_capacity(16);
        for timer in &self.timers {
            items.push(LiveHit::TimerToggle(timer.id));
            items.push(LiveHit::TimerAddMin(timer.id));
            items.push(LiveHit::TimerRemove(timer.id));
        }
        for m in LIVE_PRESET_MINUTES {
            items.push(LiveHit::Preset(m));
        }
        for ev in &self.events {
            items.push(LiveHit::Event(ev.event_id, ev.start.date));
        }
        items.push(LiveHit::OpenTimers);
        items.push(LiveHit::OpenCalendar);
        items
    }

    pub(super) fn hit_at(&self, lx: f32, ly: f32) -> Option<LiveHit> {
        self.hits
            .iter()
            .rev()
            .find(|(r, _)| r.contains(lx, ly))
            .map(|(_, hit)| *hit)
    }

    pub(super) fn step_focus(&mut self, delta: isize) -> bool {
        let order = self.order();
        if order.is_empty() {
            return false;
        }
        let next = match self
            .focused
            .and_then(|f| order.iter().position(|&x| x == f))
        {
            Some(idx) => order[(idx as isize + delta).rem_euclid(order.len() as isize) as usize],
            None => {
                if delta >= 0 {
                    order[0]
                } else {
                    order[order.len() - 1]
                }
            }
        };
        self.focused = Some(next);
        true
    }

    pub(super) fn activate(&mut self, hit: LiveHit) -> PanelAction {
        match hit {
            LiveHit::TimerToggle(id) => {
                let is_running = self
                    .timers
                    .iter()
                    .find(|t| t.id == id)
                    .is_some_and(LiveTimer::is_running);
                if is_running {
                    self.calendar.pause_timer(id, self.now_ms);
                    if self.dispatch_ipc {
                        crate::ecosystem::spawn_calendar_command(
                            crate::ecosystem::CalendarCommand::PauseTimer { timer: id },
                            self.lang,
                        );
                    }
                } else {
                    self.calendar.resume_timer(id, self.now_ms);
                    if self.dispatch_ipc {
                        crate::ecosystem::spawn_calendar_command(
                            crate::ecosystem::CalendarCommand::ResumeTimer { timer: id },
                            self.lang,
                        );
                    }
                }
                self.refresh_lists();
                PanelAction::Redraw
            }
            LiveHit::TimerAddMin(id) => {
                self.calendar.add_timer_time(id, 60_000, self.now_ms);
                if self.dispatch_ipc {
                    crate::ecosystem::spawn_calendar_command(
                        crate::ecosystem::CalendarCommand::AddTimerTime {
                            timer: id,
                            extra_ms: 60_000,
                        },
                        self.lang,
                    );
                }
                self.refresh_lists();
                PanelAction::Redraw
            }
            LiveHit::TimerRemove(id) => {
                self.calendar.remove_timer(id);
                if self.dispatch_ipc {
                    crate::ecosystem::spawn_calendar_command(
                        crate::ecosystem::CalendarCommand::RemoveTimer { timer: id },
                        self.lang,
                    );
                }
                self.refresh_lists();
                PanelAction::Redraw
            }
            LiveHit::Preset(mins) => {
                let duration_ms = u64::from(mins) * 60_000;
                self.calendar
                    .start_quick_timer(duration_ms, String::new(), self.now_ms);
                if self.dispatch_ipc {
                    crate::ecosystem::spawn_calendar_command(
                        crate::ecosystem::CalendarCommand::StartTimer {
                            duration_ms,
                            label: String::new(),
                        },
                        self.lang,
                    );
                }
                self.refresh_lists();
                PanelAction::Redraw
            }
            LiveHit::Event(event_id, date) => PanelAction::Close(PanelOutcome::SpotlightAction(
                SpotlightAction::OpenCalendarEvent { event_id, date },
            )),
            LiveHit::OpenTimers => PanelAction::Close(PanelOutcome::SpotlightAction(
                SpotlightAction::OpenCalendarSection(Section::Timer),
            )),
            LiveHit::OpenCalendar => PanelAction::Close(PanelOutcome::SpotlightAction(
                SpotlightAction::OpenCalendarSection(Section::Calendar),
            )),
        }
    }

    pub(super) fn computed_height_dip(&self) -> f32 {
        let timer_rows = self.timers.len().max(1) as f32;
        let timers_h = if self.timers.is_empty() {
            34.0
        } else {
            timer_rows * 56.0
        };
        let events_h = if self.events.is_empty() {
            32.0
        } else {
            self.events.len() as f32 * 38.0
        };
        (16.0
            + 26.0
            + 20.0
            + timers_h
            + 4.0
            + 20.0
            + 30.0
            + 22.0
            + 20.0
            + events_h
            + 12.0
            + 28.0
            + 16.0)
            .clamp(280.0, 520.0)
    }
}

impl GlassPanelController for LiveAgendaTimerPanel {
    fn supports_scrub(&self) -> bool {
        true
    }

    fn size_dip(&self) -> (f32, f32) {
        (332.0, self.computed_height_dip())
    }

    fn wants_timer_ms(&self) -> Option<u32> {
        let ms = next_timer_tick_ms(&self.calendar, &self.runtime, self.now_ms)?;
        Some((ms.saturating_add(20)).clamp(40, 1_050) as u32)
    }

    fn on_timer(&mut self) -> bool {
        let (now, now_ms) = spotlight_now_snapshot();
        self.now = now;
        self.now_ms = now_ms;
        self.refresh_lists();
        true
    }

    fn on_wake(&mut self) -> bool {
        if !self.dispatch_ipc {
            return false;
        }
        let (now, now_ms) = spotlight_now_snapshot();
        self.now = now;
        self.now_ms = now_ms;
        self.refresh_lists();
        true
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        let s = c.scale;
        let ui = ui_strings(self.lang);
        let cal = calendar_strings(self.lang);
        let pad = 16.0 * s;
        let total_w = 332.0 * s;
        let inner_w = total_w - pad * 2.0;

        self.hits.clear();
        let mut y = pad;

        // Title
        c.draw_text(
            ui.menubar_live_title,
            UiRect::new(pad, y, inner_w, 22.0 * s),
            FontRole::Title,
            TextAlign::Left,
            c.text_rgb(),
            0.98,
        );
        y += 26.0 * s;

        // Section 1: Active Timers
        c.draw_text(
            ui.menubar_live_active_timers,
            UiRect::new(pad, y, inner_w, 16.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.86,
        );
        y += 20.0 * s;

        if self.timers.is_empty() {
            c.draw_text(
                ui.menubar_live_no_timers,
                UiRect::new(pad, y + 4.0 * s, inner_w, 22.0 * s),
                FontRole::Regular,
                TextAlign::Left,
                c.muted_rgb(),
                0.76,
            );
            y += 34.0 * s;
        } else {
            let amber = (255u8, 159u8, 10u8);
            for timer in &self.timers {
                let card = UiRect::new(pad, y, inner_w, 50.0 * s);
                c.fill_rounded_rect(
                    card,
                    11.0 * s,
                    c.hover_rgb(),
                    if c.dark { 0.14 } else { 0.08 },
                );

                // Countdown & label
                let rem_text = timer.formatted_remaining();
                let name = if timer.label.is_empty() {
                    cal.timer
                } else {
                    timer.label.as_str()
                };
                c.draw_text(
                    &rem_text,
                    UiRect::new(card.x + 12.0 * s, card.y + 5.0 * s, 116.0 * s, 22.0 * s),
                    FontRole::Title,
                    TextAlign::Left,
                    c.text_rgb(),
                    if timer.is_paused() { 0.72 } else { 0.98 },
                );
                c.draw_text(
                    name,
                    UiRect::new(card.x + 12.0 * s, card.y + 26.0 * s, 116.0 * s, 16.0 * s),
                    FontRole::Small,
                    TextAlign::Left,
                    c.muted_rgb(),
                    0.86,
                );

                // Action buttons on right: Pause/Resume, +1m, Remove
                let btn_h = 26.0 * s;
                let btn_y = card.y + (card.h - 4.0 * s - btn_h) * 0.5;
                let gap = 5.0 * s;
                let rm_w = 26.0 * s;
                let add_w = 38.0 * s;
                let tog_w = 32.0 * s;
                let rm_rect = UiRect::new(card.right() - 10.0 * s - rm_w, btn_y, rm_w, btn_h);
                let add_rect = UiRect::new(rm_rect.x - gap - add_w, btn_y, add_w, btn_h);
                let tog_rect = UiRect::new(add_rect.x - gap - tog_w, btn_y, tog_w, btn_h);

                let tog_hit = LiveHit::TimerToggle(timer.id);
                let add_hit = LiveHit::TimerAddMin(timer.id);
                let rm_hit = LiveHit::TimerRemove(timer.id);

                use mako_ui::cupertino as set;
                for (rect, hit, icon, text, primary) in [
                    (
                        tog_rect,
                        tog_hit,
                        Some(if timer.is_running() {
                            set::PAUSE_FILL
                        } else {
                            set::PLAY_FILL
                        }),
                        "",
                        true,
                    ),
                    (add_rect, add_hit, None, ui.menubar_live_plus_one_min, false),
                    (rm_rect, rm_hit, Some(set::XMARK), "", false),
                ] {
                    self.hits.push((rect, hit));
                    let hov = c.over(hover_pt, rect);
                    let prs = self.pressed == Some(hit);
                    let foc = self.focused == Some(hit);
                    let (bg, alpha, fg) = if primary {
                        let a = if prs {
                            0.72
                        } else if hov {
                            0.98
                        } else {
                            0.86
                        };
                        (amber, a, (255, 255, 255))
                    } else {
                        let a = if prs {
                            0.36
                        } else if hov {
                            (c.hover_alpha() * 1.45).min(0.42)
                        } else if c.dark {
                            0.18
                        } else {
                            0.12
                        };
                        (c.hover_rgb(), a, c.text_rgb())
                    };
                    c.fill_rounded_rect(rect, 8.0 * s, bg, alpha);
                    if foc {
                        c.stroke_rounded_rect(rect, 8.0 * s, 1.5 * s, c.accent_rgb(), 0.95);
                    }
                    if let Some(sym) = icon {
                        c.draw_symbol(sym, rect.cx(), rect.cy(), 11.0 * s, fg, 0.96);
                    } else {
                        c.draw_text(text, rect, FontRole::Small, TextAlign::Center, fg, 0.96);
                    }
                }

                // Subtle bottom progress bar
                let frac = if timer.duration_ms > 0 {
                    (timer.remaining_ms as f32 / timer.duration_ms as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let bar_track = UiRect::new(
                    card.x + 10.0 * s,
                    card.bottom() - 5.0 * s,
                    card.w - 20.0 * s,
                    2.5 * s,
                );
                c.fill_rounded_rect(bar_track, 1.25 * s, c.hover_rgb(), 0.16);
                if frac > 0.01 {
                    let bar_fill = UiRect::new(
                        bar_track.x,
                        bar_track.y,
                        (bar_track.w * frac).max(3.0 * s),
                        bar_track.h,
                    );
                    c.fill_rounded_rect(
                        bar_fill,
                        1.25 * s,
                        amber,
                        if timer.is_paused() { 0.55 } else { 0.92 },
                    );
                }

                y += 56.0 * s;
            }
        }

        // Section 2: Quick Timer Presets (5m, 10m, 15m, 25m)
        y += 4.0 * s;
        c.draw_text(
            ui.menubar_live_quick_timers,
            UiRect::new(pad, y, inner_w, 16.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.86,
        );
        y += 20.0 * s;

        let preset_gap = 8.0 * s;
        let preset_w = (inner_w - preset_gap * 3.0) / 4.0;
        let preset_h = 30.0 * s;
        for (idx, &mins) in LIVE_PRESET_MINUTES.iter().enumerate() {
            let rect = UiRect::new(
                pad + idx as f32 * (preset_w + preset_gap),
                y,
                preset_w,
                preset_h,
            );
            let hit = LiveHit::Preset(mins);
            self.hits.push((rect, hit));
            let hov = c.over(hover_pt, rect);
            let prs = self.pressed == Some(hit);
            let foc = self.focused == Some(hit);
            let alpha = if prs {
                0.38
            } else if hov {
                (c.hover_alpha() * 1.45).min(0.42)
            } else if c.dark {
                0.15
            } else {
                0.10
            };
            c.fill_rounded_rect(rect, 9.0 * s, c.hover_rgb(), alpha);
            if foc {
                c.stroke_rounded_rect(rect, 9.0 * s, 1.5 * s, c.accent_rgb(), 0.95);
            }
            let m_str = mins.to_string();
            let label = fill(ui.menubar_live_in_minutes, &[&m_str]);
            c.draw_text(
                &label,
                rect,
                FontRole::Semibold,
                TextAlign::Center,
                c.text_rgb(),
                0.95,
            );
        }
        y += preset_h + 12.0 * s;

        c.draw_divider(pad, pad + inner_w, y);
        y += 10.0 * s;

        // Section 3: Upcoming Agenda
        c.draw_text(
            ui.menubar_live_up_next,
            UiRect::new(pad, y, inner_w, 16.0 * s),
            FontRole::Small,
            TextAlign::Left,
            c.muted_rgb(),
            0.86,
        );
        y += 20.0 * s;

        if self.events.is_empty() {
            c.draw_text(
                ui.menubar_live_no_events,
                UiRect::new(pad, y + 4.0 * s, inner_w, 22.0 * s),
                FontRole::Regular,
                TextAlign::Left,
                c.muted_rgb(),
                0.76,
            );
            y += 32.0 * s;
        } else {
            for ev in &self.events {
                let row = UiRect::new(pad - 4.0 * s, y, inner_w + 8.0 * s, 36.0 * s);
                let hit = LiveHit::Event(ev.event_id, ev.start.date);
                self.hits.push((row, hit));
                let hov = c.over(hover_pt, row);
                let prs = self.pressed == Some(hit);
                let foc = self.focused == Some(hit);
                if prs {
                    c.fill_rounded_rect(row, 9.0 * s, c.accent_rgb(), 0.24);
                } else if hov {
                    c.fill_rounded_rect(row, 9.0 * s, c.hover_rgb(), c.hover_alpha());
                }
                if foc {
                    c.stroke_rounded_rect(row, 9.0 * s, 1.5 * s, c.accent_rgb(), 0.95);
                }

                let dot_rgb = rgb_from_u32(ev.color & 0x00FF_FFFF);
                c.fill_circle(row.x + 12.0 * s, row.cy(), 4.0 * s, dot_rgb, 0.95);

                let when = format_event_when(ev, self.now, self.lang, self.use_24h);
                let when_w = c.measure_text_w(&when, FontRole::Small).min(110.0 * s);
                let title_w = (row.w - 30.0 * s - when_w - 10.0 * s).max(40.0 * s);
                c.draw_text(
                    &ev.title,
                    UiRect::new(row.x + 24.0 * s, row.y, title_w, row.h),
                    FontRole::Semibold,
                    TextAlign::Left,
                    c.text_rgb(),
                    0.96,
                );
                c.draw_text(
                    &when,
                    UiRect::new(row.right() - when_w - 8.0 * s, row.y, when_w, row.h),
                    FontRole::Small,
                    TextAlign::Right,
                    c.muted_rgb(),
                    0.88,
                );
                y += 38.0 * s;
            }
        }

        // Footer: Open Timers / Open Calendar
        y += 4.0 * s;
        c.draw_divider(pad, pad + inner_w, y);
        y += 8.0 * s;
        let half_w = (inner_w - 8.0 * s) * 0.5;
        let foot_h = 28.0 * s;
        for (idx, (hit, label)) in [
            (LiveHit::OpenTimers, ui.menubar_live_open_timers),
            (LiveHit::OpenCalendar, ui.menubar_live_open_calendar),
        ]
        .into_iter()
        .enumerate()
        {
            let rect = UiRect::new(pad + idx as f32 * (half_w + 8.0 * s), y, half_w, foot_h);
            self.hits.push((rect, hit));
            let hov = c.over(hover_pt, rect);
            let prs = self.pressed == Some(hit);
            let foc = self.focused == Some(hit);
            if prs {
                c.fill_rounded_rect(rect, 8.0 * s, c.accent_rgb(), 0.24);
            } else if hov {
                c.fill_rounded_rect(rect, 8.0 * s, c.hover_rgb(), c.hover_alpha());
            }
            if foc {
                c.stroke_rounded_rect(rect, 8.0 * s, 1.5 * s, c.accent_rgb(), 0.95);
            }
            c.draw_text(
                label,
                rect,
                FontRole::Small,
                TextAlign::Center,
                c.text_rgb(),
                0.92,
            );
        }
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        let hit = self.hit_at(lx, ly);
        self.pressed = hit;
        if let Some(h) = hit {
            self.focused = Some(h);
            PanelAction::Redraw
        } else {
            PanelAction::None
        }
    }

    fn on_release(&mut self, lx: f32, ly: f32) -> PanelAction {
        let Some(pressed) = self.pressed.take() else {
            return PanelAction::None;
        };
        if self.hit_at(lx, ly) == Some(pressed) {
            return self.activate(pressed);
        }
        PanelAction::Redraw
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 {
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if vk == VK_DOWN.0 {
            return if self.step_focus(1) {
                PanelAction::Redraw
            } else {
                PanelAction::None
            };
        }
        if vk == VK_UP.0 {
            return if self.step_focus(-1) {
                PanelAction::Redraw
            } else {
                PanelAction::None
            };
        }
        if vk == VK_TAB.0 {
            let delta = if current_ui_modifiers().shift { -1 } else { 1 };
            return if self.step_focus(delta) {
                PanelAction::Redraw
            } else {
                PanelAction::None
            };
        }
        if vk == VK_RETURN.0 || vk == VK_SPACE.0 {
            if let Some(foc) = self.focused {
                return self.activate(foc);
            }
            return PanelAction::None;
        }
        PanelAction::None
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show_live_agenda_timer_panel(
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    lang: Language,
    use_24h: bool,
    backdrop: GlassBackdropContext<'_>,
    scrub_targets: &[BarScrubTarget],
    scrub_current: Option<TopBarItemId>,
) -> PanelOutcome {
    let (calendar, runtime) = crate::ecosystem::load_calendar_snapshot();
    let (now, now_ms) = spotlight_now_snapshot();
    let mut panel = LiveAgendaTimerPanel::new(calendar, runtime, now, now_ms, lang, use_24h, true);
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

