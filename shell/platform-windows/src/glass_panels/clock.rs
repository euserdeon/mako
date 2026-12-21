use super::*;

/// One month on the calendar: the one in view, or one sliding away as another comes in.
#[derive(Clone, Copy, Debug)]
pub(super) struct MonthPage {
    pub(super) year: i32,
    pub(super) month: u8,
    /// Where it sits, in turns: 0 in place, -1 gone to the left, 1 waiting on the right.
    pub(super) slide: Spring,
}

impl MonthPage {
    /// How opaque its grid is where it sits: clear in place, dimming as it slides away.
    pub(super) fn grid_alpha(&self) -> f32 {
        smoothstep(0.0, 1.0, 1.0 - 0.7 * self.slide.value.abs())
    }

    /// How opaque its title is: gone before it is halfway, so two titles barely cross.
    pub(super) fn title_alpha(&self) -> f32 {
        smoothstep(0.4, 1.0, 1.0 - self.slide.value.abs())
    }
}

/// The calendar's buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CalButton {
    Previous,
    Today,
    Next,
    Notifications,
    DateSettings,
}

impl CalButton {
    pub(super) const ALL: [Self; 5] = [
        Self::Previous,
        Self::Today,
        Self::Next,
        Self::Notifications,
        Self::DateSettings,
    ];
}

/// The clock and calendar under the top bar's clock. Its glass pours out of the clock as
/// Control Center's does out of its icon (`CardPour`), its rows fading in from the top. The
/// clock's digits roll up as they change; months turn as a strip sliding under the grid's
/// edges, and turning back mid-slide brings the leaving month back from where it is; today's
/// mark pops as it appears and when Today is pressed.
/// Its buttons light up and press with springs, ‹ and › kicking the way they turn.
pub(super) struct ClockCalendarPanel {
    pub(super) lang: Language,
    pub(super) use_24h: bool,
    pub(super) now: LocalClockNow,
    /// The month in view: the last of `pages`.
    pub(super) view_year: i32,
    pub(super) view_month: u8,
    /// The month in view and any still sliding away from it, the oldest first.
    pub(super) pages: Vec<MonthPage>,
    /// The clock's text, and the one before it, whose changed digits roll away as the new
    /// ones roll in over `ROLL_TIME`, `roll` seconds in.
    pub(super) time_text: String,
    pub(super) time_from: String,
    pub(super) roll: f32,
    /// Today's mark, a jelly pop resting at 0.
    pub(super) today_pop: Spring,
    /// Whether today's mark has popped in as the panel opened.
    pub(super) today_shown: bool,
    pub(super) buttons: [Motion; 5],
    pub(super) pour: CardPour,
    /// Pixels per DIP, from the last draw: the layout follows it.
    pub(super) scale: f32,
}

impl ClockCalendarPanel {
    pub(super) const WIDTH: f32 = 316.0;
    pub(super) const HEIGHT: f32 = 358.0;
    pub(super) const CORNER: f32 = 16.0;
    pub(super) const PAD: f32 = 16.0;
    pub(super) const NAV_Y: f32 = Self::PAD + 58.0;
    pub(super) const WEEKDAYS_Y: f32 = Self::NAV_Y + 28.0;
    pub(super) const GRID_Y: f32 = Self::WEEKDAYS_Y + 20.0;
    pub(super) const ROW_H: f32 = 25.0;
    pub(super) const FOOT_Y: f32 = Self::GRID_Y + 6.0 * Self::ROW_H + 6.0;
    /// How far (DIPs) a month's grid slides over a whole turn: its width, the months side by
    /// side as a strip; and its title, which fades as it goes.
    pub(super) const GRID_SHIFT: f32 = Self::WIDTH - Self::PAD * 2.0;
    pub(super) const TITLE_SHIFT: f32 = 24.0;
    /// How far (DIPs) a clock digit rolls in from below, and away above: out of its band.
    pub(super) const ROLL: f32 = 18.0;
    /// How long (seconds) a digit takes to roll: a fixed ease-out, so the clock, ticking every
    /// second, draws only that long each second.
    pub(super) const ROLL_TIME: f32 = 0.24;
    /// The content's rows, top to bottom, which appear one after another as the glass pours
    /// out: the time, the date, the month with its buttons, the weekdays, six weeks, then the
    /// two actions.
    pub(super) const BANDS: usize = 12;

    pub(super) fn new(lang: Language, use_24h: bool) -> Self {
        Self::at(lang, use_24h, LocalClockNow::now())
    }

    /// The panel as it opens at `now`.
    pub(super) fn at(lang: Language, use_24h: bool, now: LocalClockNow) -> Self {
        let time_text = Self::time_text(&now, use_24h);
        Self {
            lang,
            use_24h,
            now,
            view_year: now.year,
            view_month: now.month,
            pages: vec![MonthPage {
                year: now.year,
                month: now.month,
                slide: Spring::at(0.0),
            }],
            time_from: time_text.clone(),
            time_text,
            roll: Self::ROLL_TIME,
            today_pop: Spring::default(),
            today_shown: true,
            buttons: [Motion::default(); 5],
            pour: CardPour::new(None),
            scale: 1.0,
        }
    }

    pub(super) fn time_text(now: &LocalClockNow, use_24h: bool) -> String {
        if use_24h {
            format!("{:02}:{:02}:{:02}", now.hour, now.minute, now.second)
        } else {
            let suffix = if now.hour < 12 { "AM" } else { "PM" };
            let h12 = match now.hour % 12 {
                0 => 12,
                h => h,
            };
            format!("{h12}:{:02}:{:02} {suffix}", now.minute, now.second)
        }
    }

    pub(super) fn inner_w() -> f32 {
        Self::WIDTH - Self::PAD * 2.0
    }

    /// A rectangle given in DIPs, in card pixels.
    pub(super) fn px(&self, x: f32, y: f32, w: f32, h: f32) -> UiRect {
        let s = self.scale;
        UiRect::new(x * s, y * s, w * s, h * s)
    }

    /// A button's rectangle, in card pixels.
    pub(super) fn button_rect(&self, button: CalButton) -> UiRect {
        let right = Self::PAD + Self::inner_w();
        let row = |x: f32, y: f32, h: f32| self.px(x, y, Self::inner_w() + 8.0, h);
        match button {
            CalButton::Next => self.px(right - 24.0, Self::NAV_Y, 24.0, 24.0),
            CalButton::Today => self.px(right - 76.0, Self::NAV_Y, 48.0, 24.0),
            CalButton::Previous => self.px(right - 104.0, Self::NAV_Y, 24.0, 24.0),
            CalButton::Notifications => row(Self::PAD - 4.0, Self::FOOT_Y + 8.0, 28.0),
            CalButton::DateSettings => row(Self::PAD - 4.0, Self::FOOT_Y + 38.0, 26.0),
        }
    }

    pub(super) fn button_at(&self, lx: f32, ly: f32) -> Option<CalButton> {
        CalButton::ALL
            .into_iter()
            .find(|&b| self.button_rect(b).contains(lx, ly))
    }

    /// The card in its place, in card pixels, as the window draws it.
    pub(super) fn rest(&self) -> ModuleShape {
        let s = self.scale;
        let (w, h) = ((Self::WIDTH * s).round(), (Self::HEIGHT * s).round());
        ModuleShape {
            center: [w * 0.5, h * 0.5],
            half_size: [w * 0.5, h * 0.5],
            radius: (Self::CORNER * s).round(),
            ink: 1.0,
            rise: 0.0,
        }
    }

    /// Turns to `year`/`month`, sliding the month in view out the way the calendar turns and
    /// the new one in from the other side.
    pub(super) fn show_month(&mut self, year: i32, month: u8) {
        let target = (year, month);
        if target == (self.view_year, self.view_month) {
            return;
        }
        let dir = if target > (self.view_year, self.view_month) {
            1.0
        } else {
            -1.0
        };
        (self.view_year, self.view_month) = target;
        // The month in view leaves the way the calendar turns; one already leaving keeps going.
        for page in &mut self.pages {
            if page.slide.target.abs() < 0.5 {
                page.slide.target = -dir;
            }
        }
        if let Some(i) = self.pages.iter().position(|p| (p.year, p.month) == target) {
            // Turning back to a month still sliding away: it comes back from where it is.
            let mut page = self.pages.remove(i);
            page.slide.target = 0.0;
            self.pages.push(page);
        } else {
            self.pages.push(MonthPage {
                year,
                month,
                slide: Spring {
                    value: dir,
                    velocity: 0.0,
                    target: 0.0,
                },
            });
        }
        // Turning fast, the months furthest gone go at once: no more than three slide.
        while self.pages.len() > 3 {
            self.pages.remove(0);
        }
    }

    /// Turns `delta` months (-1 back, 1 on), kicking the arrow that turns that way.
    pub(super) fn step_month(&mut self, delta: i32) {
        let (year, month) = if delta < 0 {
            CalendarMonth::prev_month(self.view_year, self.view_month)
        } else {
            CalendarMonth::next_month(self.view_year, self.view_month)
        };
        let arrow = if delta < 0 {
            CalButton::Previous
        } else {
            CalButton::Next
        };
        self.buttons[arrow as usize].pop.velocity += 7.0;
        self.show_month(year, month);
    }

    /// Back to this month; today's mark pops either way.
    pub(super) fn go_today(&mut self) {
        self.show_month(self.now.year, self.now.month);
        self.today_pop.velocity += 7.0;
    }

    /// Takes the clock's reading `next`; whether anything shown changed. Changed digits roll.
    pub(super) fn tick(&mut self, next: LocalClockNow) -> bool {
        let day = |n: &LocalClockNow| (n.year, n.month, n.day);
        let new_day = day(&next) != day(&self.now);
        self.now = next;
        if new_day {
            // Today's mark moves on to the new day with a pop.
            self.today_pop.velocity += 7.0;
        }
        let text = Self::time_text(&next, self.use_24h);
        if text == self.time_text {
            return new_day;
        }
        self.time_from = std::mem::replace(&mut self.time_text, text);
        self.roll = 0.0;
        true
    }

    /// Sets the canvas for the content's row `band` (`BANDS` of them, top to bottom), as the
    /// glass pours out or gathers back; whether it shows at all.
    pub(super) fn enter_band(&self, c: &mut PanelCanvas<'_>, base_oy: f32, band: usize) -> bool {
        let order = band as f32 / (Self::BANDS - 1) as f32;
        let (ink, rise) = self.pour.content(order, c.scale);
        c.ink = ink;
        c.oy = base_oy + rise;
        ink > 0.003
    }

    /// The content's row that today's mark sits in, when today is in view.
    pub(super) fn today_band(&self) -> Option<usize> {
        if (self.view_year, self.view_month) != (self.now.year, self.now.month) {
            return None;
        }
        let today = (self.now.year, self.now.month, self.now.day);
        let cal = CalendarMonth::build(self.view_year, self.view_month, today);
        cal.cells.iter().position(|c| c.is_today).map(|i| 4 + i / 7)
    }

    /// The clock, its changed digits rolling: the old ones up and away, the new ones in from
    /// below, inside its `line`.
    pub(super) fn draw_clock(&self, c: &mut PanelCanvas<'_>, line: UiRect) {
        let role = FontRole::LargeNum;
        let rgb = c.text_rgb();
        // Eased out: quick off the mark, settling into place.
        let roll = 1.0 - (1.0 - (self.roll / Self::ROLL_TIME).clamp(0.0, 1.0)).powi(3);
        let lift = Self::ROLL * c.scale;
        let to: Vec<char> = self.time_text.chars().collect();
        let from: Vec<char> = self.time_from.chars().collect();
        // Digits share one width, so a ticking time keeps its layout; one that changes length
        // (9:59:59 to 10:00:00) rolls as a whole.
        let whole = from.len() != to.len();
        // Each character where the whole line lays it out: after the text before it.
        let xs = |c: &PanelCanvas<'_>, text: &str| {
            text.char_indices()
                .map(|(i, _)| line.x + c.measure_text_w(&text[..i], role))
                .collect::<Vec<f32>>()
        };
        let (to_x, from_x) = (xs(c, &self.time_text), xs(c, &self.time_from));
        let glyph = |c: &mut PanelCanvas<'_>, ch: char, x: f32, dy: f32, alpha: f32| {
            if alpha > 0.003 {
                let mut buf = [0u8; 4];
                let r = UiRect::new(x, line.y + dy, line.right() - x, line.h);
                c.draw_text(
                    ch.encode_utf8(&mut buf),
                    r,
                    role,
                    TextAlign::Left,
                    rgb,
                    0.98 * alpha,
                );
            }
        };
        // The digits' own band (they stand 6 to 21 DIPs down their line): one rolling away
        // leaves it as the next comes in, the two never in it together.
        let s = c.scale;
        let band = UiRect::new(line.x, line.y + 4.5 * s, line.w, 18.0 * s);
        c.clipped(band, |c| {
            for (i, &ch) in to.iter().enumerate() {
                if !whole && from.get(i) == Some(&ch) {
                    glyph(c, ch, to_x[i], 0.0, 1.0);
                } else {
                    glyph(c, ch, to_x[i], (1.0 - roll) * lift, roll.clamp(0.0, 1.0));
                }
            }
            for (i, &ch) in from.iter().enumerate() {
                if whole || to.get(i) != Some(&ch) {
                    glyph(c, ch, from_x[i], -roll * lift, (1.0 - roll).clamp(0.0, 1.0));
                }
            }
        });
    }

    /// A button's highlight: it lights up under the pointer and darkens, shrinking a touch, as
    /// it is pressed.
    pub(super) fn draw_button_glow(&self, c: &mut PanelCanvas<'_>, button: CalButton, radius: f32) {
        let m = self.buttons[button as usize];
        let glow = (m.hover.value + 0.6 * m.press.value).clamp(0.0, 1.6);
        if glow <= 0.003 {
            return;
        }
        let r = self.button_rect(button);
        let k = 0.05 * m.press.value;
        let r = UiRect::new(
            r.x + r.w * k * 0.5,
            r.y + r.h * k * 0.5,
            r.w * (1.0 - k),
            r.h * (1.0 - k),
        );
        c.fill_rounded_rect(r, radius, c.hover_rgb(), c.hover_alpha() * glow);
    }
}

impl GlassPanelController for ClockCalendarPanel {
    fn size_dip(&self) -> (f32, f32) {
        (Self::WIDTH, Self::HEIGHT)
    }

    fn corner_radius_dip(&self) -> f32 {
        Self::CORNER
    }

    /// Opened only by a click, as Control Center: it keeps the bar's other items from opening
    /// under the pointer (`menu_bar_controller::scrubs_to`).
    fn supports_scrub(&self) -> bool {
        false
    }

    /// Timed to the turn of each second, so the seconds roll on time with one wake a second.
    fn wants_timer_ms(&self) -> Option<u32> {
        Some(ms_to_next_second(self.now.millisecond))
    }

    fn on_timer(&mut self) -> bool {
        self.tick(LocalClockNow::now())
    }

    fn glass_body(&self) -> Option<GlassTile> {
        if matches!(self.pour.flow, CardFlow::Rest) {
            return None;
        }
        let shape = self.pour.shape(self.rest(), self.scale);
        Some(GlassTile {
            center: shape.center,
            half_size: shape.half_size,
            radius: shape.radius,
            lift: 0.0,
        })
    }

    fn morphs_open(&self) -> bool {
        true
    }

    fn on_open(&mut self, animated: bool, card: (i32, i32)) {
        self.pour.open(animated, card);
        self.today_shown = !animated;
    }

    fn on_close(&mut self) -> Option<f32> {
        Some(self.pour.close(self.rest(), self.scale))
    }

    fn on_hover(&mut self, pt: Option<(f32, f32)>) {
        let over = pt.and_then(|(x, y)| self.button_at(x, y));
        for button in CalButton::ALL {
            self.buttons[button as usize].hover.target =
                if over == Some(button) { 1.0 } else { 0.0 };
        }
    }

    fn animate(&mut self, dt: f32) {
        self.pour.step(dt);
        if !self.today_shown {
            // Today's mark pops as its row fades in.
            match (self.pour.opening(), self.today_band()) {
                (Some(elapsed), Some(band)) => {
                    let order = band as f32 / (Self::BANDS - 1) as f32;
                    if elapsed >= CardPour::content_start(order) + 0.08 {
                        self.today_pop.velocity += 7.0;
                        self.today_shown = true;
                    }
                }
                _ => self.today_shown = true,
            }
        }
        for page in &mut self.pages {
            page.slide.step(dt, 240.0, 0.84);
        }
        // Months that slid all the way out are gone.
        let last = self.pages.len().saturating_sub(1);
        let mut index = 0;
        self.pages.retain(|page| {
            let keep = index == last || page.slide.is_moving() || page.slide.value.abs() < 0.999;
            index += 1;
            keep
        });
        self.roll = (self.roll + dt).min(Self::ROLL_TIME);
        self.today_pop.step(dt, 420.0, 0.36);
        for m in &mut self.buttons {
            m.step(dt);
        }
    }

    fn animate_dirty(&mut self, dt: f32) -> ContentDirty {
        let was_pouring = !matches!(self.pour.flow, CardFlow::Rest);
        let before_any_ink = was_pouring
            && (0..Self::BANDS).any(|band| {
                let order = band as f32 / (Self::BANDS - 1) as f32;
                self.pour.content(order, self.scale).0 > 0.003
            });
        let before_pages = self.pages.len() > 1 || self.pages.iter().any(|p| p.slide.is_moving());
        let before_roll = self.roll;
        let before_today_pop = self.today_pop.value;
        let before_buttons = self
            .buttons
            .map(|m| (m.hover.value, m.press.value, m.pop.value));

        self.animate(dt);

        let now_pouring = !matches!(self.pour.flow, CardFlow::Rest);
        if was_pouring || now_pouring {
            let after_any_ink = (0..Self::BANDS).any(|band| {
                let order = band as f32 / (Self::BANDS - 1) as f32;
                self.pour.content(order, self.scale).0 > 0.003
            });
            return if !before_any_ink && !after_any_ink {
                ContentDirty::None
            } else {
                ContentDirty::All
            };
        }

        let moved = |a: f32, b: f32| (a - b).abs() > 1e-6;
        let now_pages = self.pages.len() > 1 || self.pages.iter().any(|p| p.slide.is_moving());
        if before_pages || now_pages || moved(before_today_pop, self.today_pop.value) {
            return ContentDirty::All;
        }

        let s = self.scale;
        let pad = Self::PAD * s;
        let inner_w = Self::inner_w() * s;
        let mut dirty = ContentDirty::None;
        if moved(before_roll, self.roll) {
            // Strictly covers `draw_clock`'s clip band (`[pad + 2.5*s, pad + 20.5*s]`) without
            // overlapping Band 1 (`pad + 26.0*s`).
            dirty = dirty.merge(ContentDirty::Rect(UiRect::new(
                pad - 2.0 * s,
                pad + 1.0 * s,
                inner_w + 4.0 * s,
                21.0 * s,
            )));
        }
        for button in CalButton::ALL {
            let i = button as usize;
            let (bh, bpr, bp) = before_buttons[i];
            let m = self.buttons[i];
            if moved(bh, m.hover.value) || moved(bpr, m.press.value) || moved(bp, m.pop.value) {
                // `14.0 * s` covers the `12.0 * s` arrow kick nudge and rounded highlight glow.
                dirty = dirty.merge(ContentDirty::Rect(
                    self.button_rect(button).inflate(14.0 * s),
                ));
            }
        }
        dirty
    }

    fn is_animating(&self) -> bool {
        self.pour.is_moving()
            || self.pages.len() > 1
            || self.pages.iter().any(|p| p.slide.is_moving())
            || self.roll < Self::ROLL_TIME
            || self.today_pop.is_moving()
            || self.buttons.iter().any(Motion::is_moving)
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, _hover_pt: Option<(f32, f32)>) {
        self.scale = c.scale;
        let s = c.scale;
        let strings = ui_strings(self.lang);
        let pad = Self::PAD * s;
        let inner_w = Self::inner_w() * s;
        let base_oy = c.oy;

        let band_visible = |c: &PanelCanvas<'_>, y0: f32, y1: f32| {
            c.clip
                .is_none_or(|clip| c.oy + y0 < clip[3] && c.oy + y1 > clip[1])
        };

        // The live clock and today's date.
        if self.enter_band(c, base_oy, 0) && band_visible(c, pad - 2.0 * s, pad + 26.0 * s) {
            self.draw_clock(c, UiRect::new(pad, pad - 2.0 * s, inner_w, 28.0 * s));
        }
        if self.enter_band(c, base_oy, 1) && band_visible(c, pad + 26.0 * s, pad + 44.0 * s) {
            let heading = format_calendar_heading(
                self.now.month,
                self.now.day,
                self.now.weekday_sun0,
                self.lang,
            );
            c.draw_text(
                &heading,
                UiRect::new(pad, pad + 26.0 * s, inner_w, 18.0 * s),
                FontRole::Small,
                TextAlign::Left,
                c.muted_rgb(),
                0.92,
            );
        }

        // The month, turning, and its ‹ Today › buttons.
        let nav_y = Self::NAV_Y * s;
        if self.enter_band(c, base_oy, 2) && band_visible(c, pad + 48.0 * s, nav_y + 30.0 * s) {
            c.draw_divider(pad, pad + inner_w, pad + 50.0 * s);
            let prev = self.button_rect(CalButton::Previous);
            let title = UiRect::new(pad, nav_y, prev.x - pad - 4.0 * s, 24.0 * s);
            let text_rgb = c.text_rgb();
            c.clipped(
                UiRect::new(title.x, title.y - 4.0 * s, title.w, title.h + 8.0 * s),
                |c| {
                    for page in &self.pages {
                        let a = page.title_alpha();
                        if a <= 0.003 {
                            continue;
                        }
                        let name = format!(
                            "{} {}",
                            strings.months_full[(page.month.saturating_sub(1) as usize) % 12],
                            page.year
                        );
                        let dx = page.slide.value * Self::TITLE_SHIFT * s;
                        c.draw_text(
                            &name,
                            UiRect::new(title.x + dx, title.y, title.w, title.h),
                            FontRole::Semibold,
                            TextAlign::Left,
                            text_rgb,
                            0.96 * a,
                        );
                    }
                },
            );
            use mako_ui::cupertino as set;
            for (button, icon, label, dir) in [
                (CalButton::Previous, Some(set::CHEVRON_LEFT), "", -1.0),
                (CalButton::Today, None, strings.today, 0.0),
                (CalButton::Next, Some(set::CHEVRON_RIGHT), "", 1.0),
            ] {
                self.draw_button_glow(c, button, 6.0 * s);
                let r = self.button_rect(button);
                // The arrows kick the way they turn the calendar.
                let nudge = dir * 12.0 * s * self.buttons[button as usize].pop.value;
                if let Some(sym) = icon {
                    c.draw_symbol(sym, r.cx() + nudge, r.cy(), 11.0 * s, c.text_rgb(), 0.94);
                } else {
                    c.draw_text(
                        label,
                        UiRect::new(r.x + nudge, r.y, r.w, r.h),
                        FontRole::Small,
                        TextAlign::Center,
                        c.text_rgb(),
                        0.94,
                    );
                }
            }
        }

        // The weekdays' letters.
        let col_w = inner_w / 7.0;
        let wd_y = Self::WEEKDAYS_Y * s;
        if self.enter_band(c, base_oy, 3) && band_visible(c, wd_y - 2.0 * s, wd_y + 20.0 * s) {
            for (col, letter) in strings.weekdays_letter.iter().enumerate() {
                c.draw_text(
                    letter,
                    UiRect::new(pad + col as f32 * col_w, wd_y, col_w, 18.0 * s),
                    FontRole::Small,
                    TextAlign::Center,
                    c.muted_rgb(),
                    0.84,
                );
            }
        }

        // Six weeks of each month on the page, sliding under the grid's edges as it turns.
        let (grid_y, row_h) = (Self::GRID_Y * s, Self::ROW_H * s);
        let grid_visible = c.clip.is_none_or(|clip| {
            let top = base_oy + grid_y - row_h;
            let bot = base_oy + grid_y + 7.0 * row_h + CardPour::INK_RISE * s;
            top < clip[3] && bot > clip[1]
        });
        if grid_visible {
            let today = (self.now.year, self.now.month, self.now.day);
            let months: Vec<(MonthPage, CalendarMonth)> = self
                .pages
                .iter()
                .map(|p| (*p, CalendarMonth::build(p.year, p.month, today)))
                .collect();
            let pop = 1.0 + 0.4 * self.today_pop.value;
            for row in 0..6 {
                if !self.enter_band(c, base_oy, 4 + row) {
                    continue;
                }
                let y = grid_y + row as f32 * row_h;
                if !band_visible(c, y - row_h, y + row_h * 2.0) {
                    continue;
                }
                let (text_rgb, muted_rgb, accent) = (c.text_rgb(), c.muted_rgb(), c.accent_rgb());
                c.clipped(UiRect::new(pad, y - row_h, inner_w, row_h * 3.0), |c| {
                    for (page, cal) in &months {
                        let a = page.grid_alpha();
                        if a <= 0.003 {
                            continue;
                        }
                        let dx = page.slide.value * Self::GRID_SHIFT * s;
                        for col in 0..7 {
                            let cell = cal.cells[row * 7 + col];
                            let r = UiRect::new(pad + col as f32 * col_w + dx, y, col_w, row_h);
                            if cell.is_today {
                                c.fill_circle(r.cx(), r.cy(), 11.0 * s * pop, accent, 0.94 * a);
                            }
                            let (fg, alpha) = if cell.is_today {
                                ((255, 255, 255), 0.96)
                            } else if cell.in_current_month {
                                (text_rgb, 0.96)
                            } else {
                                (muted_rgb, 0.45)
                            };
                            c.draw_text(
                                &cell.day.to_string(),
                                r,
                                if cell.is_today {
                                    FontRole::Semibold
                                } else {
                                    FontRole::Small
                                },
                                TextAlign::Center,
                                fg,
                                alpha * a,
                            );
                        }
                    }
                });
            }
        }

        // Notifications, and Date & Time Settings.
        for (band, button, label) in [
            (10, CalButton::Notifications, strings.open_notifications),
            // A menu item like the one above it, as macOS's "Date & Time Settings…".
            (11, CalButton::DateSettings, strings.open_calendar_settings),
        ] {
            if !self.enter_band(c, base_oy, band)
                || !band_visible(c, Self::FOOT_Y * s - 2.0 * s, Self::HEIGHT * s)
            {
                continue;
            }
            if button == CalButton::Notifications {
                c.draw_divider(pad, pad + inner_w, Self::FOOT_Y * s);
            }
            self.draw_button_glow(c, button, 8.0 * s);
            let r = self.button_rect(button);
            c.draw_text(
                label,
                UiRect::new(r.x + 4.0 * s, r.y, r.w - 8.0 * s, r.h),
                FontRole::Regular,
                TextAlign::Left,
                c.text_rgb(),
                0.94,
            );
        }
        c.ink = 1.0;
        c.oy = base_oy;
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        let Some(button) = self.button_at(lx, ly) else {
            return PanelAction::None;
        };
        self.buttons[button as usize].press.target = 1.0;
        match button {
            CalButton::Previous => self.step_month(-1),
            CalButton::Next => self.step_month(1),
            CalButton::Today => self.go_today(),
            CalButton::Notifications => {
                trigger_windows_notification_center();
                return PanelAction::Close(PanelOutcome::Closed);
            }
            CalButton::DateSettings => {
                open_shell_target("ms-settings:dateandtime");
                return PanelAction::Close(PanelOutcome::Closed);
            }
        }
        PanelAction::Redraw
    }

    fn on_drag_end(&mut self) {
        for m in &mut self.buttons {
            m.press.target = 0.0;
        }
    }

    /// Page Up and Page Down turn the months, and Home comes back to this one.
    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 {
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if vk == VK_PRIOR.0 {
            self.step_month(-1);
        } else if vk == VK_NEXT.0 {
            self.step_month(1);
        } else if vk == VK_HOME.0 {
            self.go_today();
        } else {
            return PanelAction::None;
        }
        PanelAction::Redraw
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show_clock_calendar_panel(
    anchor: (i32, i32),
    icon: (i32, i32),
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    lang: Language,
    use_24h: bool,
    backdrop: GlassBackdropContext<'_>,
    scrub_targets: &[BarScrubTarget],
    scrub_current: Option<TopBarItemId>,
) -> PanelOutcome {
    let mut panel = ClockCalendarPanel::new(lang, use_24h);
    // Its glass pours out of the clock (`icon`, its bottom center).
    panel.pour = CardPour::new(Some(icon));
    // Laid out at the window's scale from the first frame, before it draws.
    panel.scale = dpi_scale.clamp(1.0, 2.5);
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

