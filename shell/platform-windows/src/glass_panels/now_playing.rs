use super::*;

// ===========================================================================
// 4c. Now Playing Media Popover (Interactive Liquid Glass Transport Controls)
// ===========================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NpButton {
    Previous,
    PlayPause,
    Next,
}

impl NpButton {
    pub(super) const ALL: [Self; 3] = [Self::Previous, Self::PlayPause, Self::Next];
}

pub(super) struct NowPlayingPanel {
    pub(super) media: MediaPlaybackState,
    pub(super) lang: Language,
    pub(super) media_watch: Option<MediaWatcher>,
    pub(super) cover_cache: Option<CachedCoverArt>,
    /// The colour of the cover, which the glass is of.
    pub(super) dye: Dye,
    pub(super) scale: f32,
    pub(super) pressed: Option<NpButton>,
    pub(super) focused: Option<NpButton>,
}

impl NowPlayingPanel {
    pub(super) const WIDTH: f32 = 304.0;
    pub(super) const HEIGHT: f32 = 148.0;

    pub(super) fn new(media: MediaPlaybackState, lang: Language) -> Self {
        let mut dye = Dye::none();
        dye.take(media.cover(), true);
        Self {
            media,
            lang,
            media_watch: None,
            cover_cache: None,
            dye,
            scale: 1.0,
            pressed: None,
            focused: None,
        }
    }

    pub(super) fn button_rect(&self, button: NpButton) -> UiRect {
        let s = self.scale;
        let w = Self::WIDTH * s;
        let cx = w * 0.5;
        let cy = 114.0 * s;
        let play_sz = 38.0 * s;
        let side_sz = 34.0 * s;
        let step = 54.0 * s;
        match button {
            NpButton::Previous => UiRect::new(
                cx - step - side_sz * 0.5,
                cy - side_sz * 0.5,
                side_sz,
                side_sz,
            ),
            NpButton::PlayPause => {
                UiRect::new(cx - play_sz * 0.5, cy - play_sz * 0.5, play_sz, play_sz)
            }
            NpButton::Next => UiRect::new(
                cx + step - side_sz * 0.5,
                cy - side_sz * 0.5,
                side_sz,
                side_sz,
            ),
        }
    }

    pub(super) fn trigger(&mut self, button: NpButton) -> PanelAction {
        if !self.media.active {
            return PanelAction::None;
        }
        let cmd = match button {
            NpButton::Previous => MediaCommand::Previous,
            NpButton::PlayPause => {
                self.media.playing = !self.media.playing;
                MediaCommand::PlayPause
            }
            NpButton::Next => MediaCommand::Next,
        };
        send_media_command(cmd);
        if let Some(watch) = &self.media_watch {
            watch.kick();
        }
        PanelAction::Redraw
    }

    pub(super) fn refresh_media(&mut self) -> bool {
        match self.media_watch.as_ref().and_then(MediaWatcher::take) {
            Some(next) if next != self.media => {
                self.media = next;
                self.cover_cache = None;
                self.dye.take(self.media.cover(), false);
                true
            }
            _ => false,
        }
    }
}

impl GlassPanelController for NowPlayingPanel {
    fn size_dip(&self) -> (f32, f32) {
        (Self::WIDTH, Self::HEIGHT)
    }

    fn corner_radius_dip(&self) -> f32 {
        22.0
    }

    fn glass_dye(&self) -> Option<(usize, [f32; 4])> {
        let dye = self.dye.now();
        (dye[3] > 0.0).then_some((0, dye))
    }

    fn animate_dirty(&mut self, dt: f32) -> ContentDirty {
        let before = self.dye.ink();
        self.dye.step(dt);
        if before == self.dye.ink() {
            ContentDirty::None
        } else {
            ContentDirty::All
        }
    }

    fn is_animating(&self) -> bool {
        self.dye.is_moving()
    }

    fn wake_with(&mut self, wake: PanelWake) {
        if let Some(watch) = &self.media_watch {
            watch.on_change(move || wake.wake());
        }
    }

    fn on_wake(&mut self) -> bool {
        self.refresh_media()
    }

    fn draw(&mut self, c: &mut PanelCanvas<'_>, hover_pt: Option<(f32, f32)>) {
        self.scale = c.scale;
        let s = c.scale;
        let ui = ui_strings(self.lang);
        let pad = 16.0 * s;
        let art = UiRect::new(pad, pad, 62.0 * s, 62.0 * s);
        let active = self.media.active;
        let (on_dye, dyed) = self.dye.ink();
        let ink = mix_rgb(c.text_rgb(), on_dye, dyed);
        let quiet = mix_rgb(c.muted_rgb(), on_dye, dyed);
        let hover = mix_rgb(c.hover_rgb(), on_dye, dyed);

        match self.media.thumbnail.as_ref().filter(|_| active) {
            Some(bitmap) => {
                let radius = 12.0 * s;
                let (dw, dh) = (
                    art.w.round().max(1.0) as usize,
                    art.h.round().max(1.0) as usize,
                );
                let key = (
                    bitmap.width,
                    bitmap.height,
                    bitmap.bgra_premul.as_ptr() as usize,
                    dw as u32,
                    dh as u32,
                    radius.to_bits(),
                );
                if self
                    .cover_cache
                    .as_ref()
                    .is_none_or(|cached| cached.key != key)
                {
                    let pixels = prebake_rounded_bitmap(bitmap, dw, dh, radius);
                    self.cover_cache = Some(CachedCoverArt {
                        key,
                        w: dw,
                        h: dh,
                        pixels,
                    });
                }
                if let Some(cached) = &self.cover_cache {
                    c.blit_premul_rect(&cached.pixels, cached.w, cached.h, art);
                }
            }
            None => {
                let bg_alpha = if c.dark { 0.14 } else { 0.55 };
                c.fill_rounded_rect(art, 12.0 * s, (255, 255, 255), bg_alpha);
                c.draw_glyph(PanelGlyph::Note, art.cx(), art.cy(), 24.0 * s, quiet, 0.92);
            }
        }

        let tx = art.right() + 12.0 * s;
        let tw = (Self::WIDTH * s - tx - pad).max(40.0 * s);
        c.draw_text(
            ui.now_playing,
            UiRect::new(tx, pad + 2.0 * s, tw, 15.0 * s),
            FontRole::Small,
            TextAlign::Left,
            quiet,
            0.84,
        );
        if active && !self.media.title.trim().is_empty() {
            c.draw_text(
                &self.media.title,
                UiRect::new(tx, pad + 20.0 * s, tw, 20.0 * s),
                FontRole::Semibold,
                TextAlign::Left,
                ink,
                0.98,
            );
            if !self.media.artist.trim().is_empty() {
                c.draw_text(
                    &self.media.artist,
                    UiRect::new(tx, pad + 42.0 * s, tw, 16.0 * s),
                    FontRole::Small,
                    TextAlign::Left,
                    quiet,
                    0.90,
                );
            }
        } else {
            c.draw_text(
                ui.nothing_playing,
                UiRect::new(tx, pad + 22.0 * s, tw, 20.0 * s),
                FontRole::Semibold,
                TextAlign::Left,
                quiet,
                0.88,
            );
        }

        c.draw_divider(pad, Self::WIDTH * s - pad, 88.0 * s);

        let play_glyph = if self.media.playing {
            PanelGlyph::Pause
        } else {
            PanelGlyph::Play
        };
        for (button, glyph, glyph_sz) in [
            (NpButton::Previous, PanelGlyph::Backward, 17.0),
            (NpButton::PlayPause, play_glyph, 19.0),
            (NpButton::Next, PanelGlyph::Forward, 17.0),
        ] {
            let rect = self.button_rect(button);
            let hov = active && c.over(hover_pt, rect);
            let prs = active && self.pressed == Some(button);
            let foc = self.focused == Some(button);
            let squish = if prs { 0.90 } else { 1.0 };

            if button == NpButton::PlayPause && active {
                let bg_alpha = if prs {
                    0.34
                } else if hov {
                    0.26
                } else if c.dark {
                    0.16
                } else {
                    0.12
                };
                c.fill_circle(rect.cx(), rect.cy(), rect.w * 0.5 * squish, hover, bg_alpha);
            } else if hov || prs {
                c.fill_circle(
                    rect.cx(),
                    rect.cy(),
                    rect.w * 0.5 * squish,
                    hover,
                    if prs { 0.30 } else { c.hover_alpha() * 1.2 },
                );
            }

            if foc {
                c.stroke_rounded_rect(rect, rect.w * 0.5, 1.5 * s, c.accent_rgb(), 0.95);
            }

            let (rgb, alpha) = if active { (ink, 0.98) } else { (quiet, 0.55) };
            c.draw_glyph(
                glyph,
                rect.cx(),
                rect.cy(),
                glyph_sz * s * squish,
                rgb,
                alpha,
            );
        }
    }

    fn on_click(&mut self, lx: f32, ly: f32) -> PanelAction {
        let hit = NpButton::ALL
            .into_iter()
            .find(|&b| self.button_rect(b).contains(lx, ly));
        if self.pressed != hit {
            self.pressed = hit;
            return PanelAction::Redraw;
        }
        PanelAction::None
    }

    fn on_release(&mut self, lx: f32, ly: f32) -> PanelAction {
        let Some(pressed) = self.pressed.take() else {
            return PanelAction::None;
        };
        if self.button_rect(pressed).contains(lx, ly) {
            self.trigger(pressed)
        } else {
            PanelAction::Redraw
        }
    }

    fn on_drag_end(&mut self) {
        self.pressed = None;
    }

    fn on_key(&mut self, vk: u16) -> PanelAction {
        if vk == VK_ESCAPE.0 {
            return PanelAction::Close(PanelOutcome::Closed);
        }
        if vk == VK_TAB.0 {
            let delta = if current_ui_modifiers().shift { -1 } else { 1 };
            let next_idx = match self.focused {
                None => {
                    if delta > 0 {
                        0
                    } else {
                        NpButton::ALL.len() - 1
                    }
                }
                Some(b) => {
                    let cur = NpButton::ALL.iter().position(|&x| x == b).unwrap_or(1) as isize;
                    (cur + delta).rem_euclid(NpButton::ALL.len() as isize) as usize
                }
            };
            self.focused = Some(NpButton::ALL[next_idx]);
            return PanelAction::Redraw;
        }
        if vk == VK_SPACE.0 || vk == VK_RETURN.0 {
            let target = self.focused.unwrap_or(NpButton::PlayPause);
            return self.trigger(target);
        }
        PanelAction::None
    }
}

#[allow(clippy::too_many_arguments)]
pub fn show_now_playing_panel(
    anchor: (i32, i32),
    monitor_rect: ScreenRect,
    theme: &DockTheme,
    dpi_scale: f32,
    initial_media: MediaPlaybackState,
    lang: Language,
    backdrop: GlassBackdropContext<'_>,
    scrub_targets: &[BarScrubTarget],
    scrub_current: Option<TopBarItemId>,
) -> PanelOutcome {
    let mut panel = NowPlayingPanel::new(initial_media.clone(), lang);
    panel.media_watch = Some(MediaWatcher::start(initial_media));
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

