//! Pixel-snapped DIP layout, hit testing, and Tab focus order for Mako Media (`mako-media.exe`).
//!
//! Pure geometry with zero Win32 or GPU dependencies so every control rect, hover region, and
//! responsive breakpoint is unit-tested across 100%, 150%, and 200% DPI.

use mako_chrome::{
    ChromeLayout, ChromeStyle, TrafficLightMetrics, TrafficLightSide, WindowCapabilities,
};
use media_core::{PlaybackSpeed, VideoViewport};
use shell_ui::RectF;

use crate::media::SubtitleRenderContent;

/// Standard title bar height in DIPs.
pub(crate) const TOP_BAR_H_DIP: f32 = 44.0;
/// Floating bottom transport HUD capsule width cap in DIPs.
pub(crate) const HUD_MAX_W_DIP: f32 = 680.0;
/// Floating bottom transport HUD capsule height in DIPs.
pub(crate) const HUD_H_DIP: f32 = 90.0;
/// Margin below the floating HUD capsule in DIPs.
pub(crate) const HUD_BOTTOM_MARGIN_DIP: f32 = 20.0;
/// Collapsible right-side playlist drawer width in DIPs.
pub(crate) const PLAYLIST_W_DIP: f32 = 280.0;
/// Single playlist row height in DIPs.
pub(crate) const PLAYLIST_ROW_H_DIP: f32 = 40.0;

/// Interactive control identifiers shared by layout, hit-testing, Tab focus, and painting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Control {
    OpenFile,
    PlaylistToggle,
    TopSubtitlesMenu,
    TopOptionsMenu,
    SeekBar,
    Mute,
    VolumeSlider,
    Previous,
    StepBack,
    PlayPause,
    StepForward,
    Next,
    SpeedMenu,
    SubtitlesMenu,
    Fullscreen,
    PlaylistRepeat,
    PlaylistShuffle,
    PlaylistAdd,
    PlaylistRow(usize),
}

/// Layout inputs evaluated on resize, DPI change, media load, or playlist drawer animation.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LayoutInput {
    pub width: u32,
    pub height: u32,
    pub dpi_scale: f32,
    pub full_screen: bool,
    pub has_media: bool,
    pub has_video: bool,
    pub hud_alpha: f32,
    /// Animated `0.0..=1.0` playlist drawer reveal progress.
    pub playlist_progress: f32,
    pub playlist_len: usize,
    pub playlist_scroll_px: f32,
}

/// Hit-testable control entry in Tab traversal order.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ControlRect {
    pub control: Control,
    pub rect: RectF,
    pub enabled: bool,
}

/// Complete pixel-snapped layout frame for Mako Media.
#[derive(Debug, Clone)]
pub(crate) struct Layout {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    pub chrome: ChromeLayout,
    pub top_bar: RectF,
    pub title_rect: RectF,
    pub stage_rect: RectF,
    pub hud_capsule: RectF,
    /// The controls show on top of a film, and hide what is behind them.
    pub hud_over_film: bool,
    pub seek_track: RectF,
    pub seek_hit: RectF,
    pub time_elapsed_rect: RectF,
    pub time_total_rect: RectF,
    pub volume_track: RectF,
    pub volume_hit: RectF,
    pub empty_card: RectF,
    pub audio_medallion: RectF,
    pub audio_meta_rect: RectF,
    pub playlist_drawer: RectF,
    pub playlist_list_rect: RectF,
    pub controls: Vec<ControlRect>,
}

impl Layout {
    /// Computes pixel-snapped layout geometry for `input`.
    pub(crate) fn compute(input: LayoutInput) -> Self {
        let s = input.dpi_scale.clamp(1.0, 3.0);
        let snap = |dip: f32| (dip * s).round();
        let w = input.width.max(1) as f32;
        let h = input.height.max(1) as f32;

        let chrome = ChromeLayout::compute(
            w,
            h,
            s,
            ChromeStyle::UnifiedTitlebar {
                height_dip: TOP_BAR_H_DIP,
                side: TrafficLightSide::Left,
                margin_x_dip: 14.0,
            },
            WindowCapabilities::STANDARD,
            input.full_screen,
            TrafficLightMetrics::MACOS_STANDARD,
        );
        let top_h = snap(TOP_BAR_H_DIP);
        let top_bar = RectF::new(0.0, 0.0, w, top_h);

        // Collapsible right-side playlist drawer.
        let drawer_w = snap(PLAYLIST_W_DIP).min((w * 0.42).round());
        let drawer_vis = input.playlist_progress.clamp(0.0, 1.0);
        let drawer_x = (w - drawer_w * drawer_vis).round();
        let playlist_drawer = RectF::new(drawer_x, top_h, drawer_w, (h - top_h).max(0.0));

        // Stage region occupied by video or audio/empty hero.
        let stage_w = if input.has_video && !input.has_media {
            w
        } else {
            (w - drawer_w * drawer_vis).max(1.0)
        };
        let stage_rect = RectF::new(0.0, 0.0, stage_w, h);

        let mut controls = Vec::with_capacity(24);
        let hud_interactive = !input.has_video || !input.has_media || input.hud_alpha > 0.15;

        // Top-right utility buttons (always pixel-snapped inside top_bar).
        let top_btn = snap(28.0);
        let top_gap = snap(6.0);
        let top_y = ((top_h - top_btn) * 0.5).round();
        let right_margin = snap(14.0);
        let options_rect = RectF::new(w - right_margin - top_btn, top_y, top_btn, top_btn);
        let top_subs_rect = RectF::new(options_rect.x - top_gap - top_btn, top_y, top_btn, top_btn);
        let playlist_btn_rect =
            RectF::new(top_subs_rect.x - top_gap - top_btn, top_y, top_btn, top_btn);

        let lights_right = if input.full_screen {
            snap(16.0)
        } else {
            snap(82.0)
        };
        let title_w = (playlist_btn_rect.x - lights_right - snap(16.0)).max(0.0);
        let title_rect = RectF::new(lights_right + snap(8.0), 0.0, title_w, top_h);

        if hud_interactive {
            controls.push(ControlRect {
                control: Control::PlaylistToggle,
                rect: playlist_btn_rect,
                enabled: true,
            });
            controls.push(ControlRect {
                control: Control::TopSubtitlesMenu,
                rect: top_subs_rect,
                enabled: input.has_media,
            });
            controls.push(ControlRect {
                control: Control::TopOptionsMenu,
                rect: options_rect,
                enabled: true,
            });
        }

        // Empty state centered drop/open card.
        let card_w = snap(400.0).min((stage_w - snap(32.0)).max(200.0));
        let card_h = snap(220.0).min((h - top_h - snap(32.0)).max(150.0));
        let empty_card = RectF::new(
            ((stage_w - card_w) * 0.5).round(),
            (top_h + ((h - top_h - card_h) * 0.48)).round(),
            card_w,
            card_h,
        );
        if !input.has_media {
            let open_w = snap(152.0);
            let open_h = snap(34.0);
            let open_rect = RectF::new(
                (empty_card.center_x() - open_w * 0.5).round(),
                (empty_card.bottom() - snap(24.0) - open_h).round(),
                open_w,
                open_h,
            );
            controls.push(ControlRect {
                control: Control::OpenFile,
                rect: open_rect,
                enabled: true,
            });
        }

        // Audio-only hero medallion & metadata block.
        let med_size = snap(176.0)
            .min((stage_w * 0.36).round())
            .min((h * 0.32).round());
        let audio_medallion = RectF::new(
            ((stage_w - med_size) * 0.5).round(),
            (top_h
                + ((h - top_h - snap(HUD_H_DIP + HUD_BOTTOM_MARGIN_DIP + 76.0) - med_size) * 0.45))
                .max(top_h + snap(18.0))
                .round(),
            med_size,
            med_size,
        );
        let audio_meta_rect = RectF::new(
            snap(24.0),
            audio_medallion.bottom() + snap(18.0),
            (stage_w - snap(48.0)).max(80.0),
            snap(64.0),
        );

        // Floating Liquid Glass bottom transport capsule.
        let hud_w = snap(HUD_MAX_W_DIP).min((stage_w - snap(32.0)).max(snap(300.0)));
        let hud_h = snap(HUD_H_DIP);
        let hud_x = ((stage_w - hud_w) * 0.5).round();
        let hud_y = (h - snap(HUD_BOTTOM_MARGIN_DIP) - hud_h)
            .max(top_h + snap(8.0))
            .round();
        let hud_capsule = RectF::new(hud_x, hud_y, hud_w, hud_h);

        let pad_x = snap(16.0);
        let time_w = snap(52.0);
        let seek_row_y = hud_y + snap(12.0);
        let seek_row_h = snap(22.0);
        let time_elapsed_rect = RectF::new(hud_x + pad_x, seek_row_y, time_w, seek_row_h);
        let time_total_rect = RectF::new(
            hud_capsule.right() - pad_x - time_w,
            seek_row_y,
            time_w,
            seek_row_h,
        );
        let seek_x = time_elapsed_rect.right() + snap(8.0);
        let seek_w = (time_total_rect.x - snap(8.0) - seek_x).max(snap(48.0));
        let track_h = snap(5.0).max(4.0);
        let seek_track = RectF::new(
            seek_x,
            (seek_row_y + (seek_row_h - track_h) * 0.5).round(),
            seek_w,
            track_h,
        );
        let seek_hit = RectF::new(
            seek_x - snap(4.0),
            seek_row_y,
            seek_w + snap(8.0),
            seek_row_h,
        );

        // Transport controls row inside capsule.
        let ctrl_cy = (hud_y + snap(60.0)).round();
        let btn_sm = snap(28.0);
        let btn_play = snap(36.0);
        let btn_gap = snap(8.0);

        // Left: Mute + Volume slider.
        let mute_rect = RectF::new(
            hud_x + pad_x,
            (ctrl_cy - btn_sm * 0.5).round(),
            btn_sm,
            btn_sm,
        );
        let vol_w = if hud_w >= snap(520.0) {
            snap(76.0)
        } else {
            snap(48.0)
        };
        let vol_x = mute_rect.right() + snap(6.0);
        let volume_track = RectF::new(vol_x, (ctrl_cy - track_h * 0.5).round(), vol_w, track_h);
        let volume_hit = RectF::new(
            vol_x - snap(4.0),
            ctrl_cy - snap(12.0),
            vol_w + snap(8.0),
            snap(24.0),
        );

        // Center: Previous, StepBack, PlayPause, StepForward, Next.
        let play_rect = RectF::new(
            (hud_capsule.center_x() - btn_play * 0.5).round(),
            (ctrl_cy - btn_play * 0.5).round(),
            btn_play,
            btn_play,
        );
        let step_back_rect = RectF::new(
            play_rect.x - btn_gap - btn_sm,
            (ctrl_cy - btn_sm * 0.5).round(),
            btn_sm,
            btn_sm,
        );
        let prev_rect = RectF::new(
            step_back_rect.x - btn_gap - btn_sm,
            (ctrl_cy - btn_sm * 0.5).round(),
            btn_sm,
            btn_sm,
        );
        let step_fwd_rect = RectF::new(
            play_rect.right() + btn_gap,
            (ctrl_cy - btn_sm * 0.5).round(),
            btn_sm,
            btn_sm,
        );
        let next_rect = RectF::new(
            step_fwd_rect.right() + btn_gap,
            (ctrl_cy - btn_sm * 0.5).round(),
            btn_sm,
            btn_sm,
        );

        // Right: Speed badge, Subtitles button, Fullscreen button.
        let fs_rect = RectF::new(
            hud_capsule.right() - pad_x - btn_sm,
            (ctrl_cy - btn_sm * 0.5).round(),
            btn_sm,
            btn_sm,
        );
        let subs_rect = RectF::new(
            fs_rect.x - btn_gap - btn_sm,
            (ctrl_cy - btn_sm * 0.5).round(),
            btn_sm,
            btn_sm,
        );
        let speed_w = snap(42.0);
        let speed_rect = RectF::new(
            subs_rect.x - btn_gap - speed_w,
            (ctrl_cy - btn_sm * 0.5).round(),
            speed_w,
            btn_sm,
        );

        if input.has_media && hud_interactive {
            let has_multi = input.playlist_len > 1;
            controls.push(ControlRect {
                control: Control::SeekBar,
                rect: seek_hit,
                enabled: true,
            });
            controls.push(ControlRect {
                control: Control::Mute,
                rect: mute_rect,
                enabled: true,
            });
            controls.push(ControlRect {
                control: Control::VolumeSlider,
                rect: volume_hit,
                enabled: true,
            });
            controls.push(ControlRect {
                control: Control::Previous,
                rect: prev_rect,
                enabled: has_multi || input.has_media,
            });
            controls.push(ControlRect {
                control: Control::StepBack,
                rect: step_back_rect,
                enabled: input.has_video,
            });
            controls.push(ControlRect {
                control: Control::PlayPause,
                rect: play_rect,
                enabled: true,
            });
            controls.push(ControlRect {
                control: Control::StepForward,
                rect: step_fwd_rect,
                enabled: input.has_video,
            });
            controls.push(ControlRect {
                control: Control::Next,
                rect: next_rect,
                enabled: has_multi,
            });
            controls.push(ControlRect {
                control: Control::SpeedMenu,
                rect: speed_rect,
                enabled: true,
            });
            controls.push(ControlRect {
                control: Control::SubtitlesMenu,
                rect: subs_rect,
                enabled: true,
            });
            controls.push(ControlRect {
                control: Control::Fullscreen,
                rect: fs_rect,
                enabled: true,
            });
        }

        // Playlist drawer header & rows when visible.
        let header_h = snap(42.0);
        let playlist_list_rect = RectF::new(
            playlist_drawer.x,
            playlist_drawer.y + header_h,
            playlist_drawer.width,
            (playlist_drawer.height - header_h).max(0.0),
        );
        if drawer_vis > 0.5 {
            let p_btn = snap(26.0);
            let p_y = playlist_drawer.y + ((header_h - p_btn) * 0.5).round();
            let add_rect = RectF::new(
                playlist_drawer.right() - snap(12.0) - p_btn,
                p_y,
                p_btn,
                p_btn,
            );
            let shuf_rect = RectF::new(add_rect.x - snap(6.0) - p_btn, p_y, p_btn, p_btn);
            let rep_rect = RectF::new(shuf_rect.x - snap(6.0) - p_btn, p_y, p_btn, p_btn);
            controls.push(ControlRect {
                control: Control::PlaylistRepeat,
                rect: rep_rect,
                enabled: true,
            });
            controls.push(ControlRect {
                control: Control::PlaylistShuffle,
                rect: shuf_rect,
                enabled: true,
            });
            controls.push(ControlRect {
                control: Control::PlaylistAdd,
                rect: add_rect,
                enabled: true,
            });

            let row_h = snap(PLAYLIST_ROW_H_DIP);
            let pad = snap(8.0);
            for idx in 0..input.playlist_len {
                let ry = playlist_list_rect.y + idx as f32 * row_h - input.playlist_scroll_px;
                if ry + row_h < playlist_list_rect.y || ry > playlist_list_rect.bottom() {
                    continue;
                }
                controls.push(ControlRect {
                    control: Control::PlaylistRow(idx),
                    rect: RectF::new(
                        playlist_list_rect.x + pad,
                        ry.round(),
                        (playlist_list_rect.width - pad * 2.0).max(20.0),
                        (row_h - snap(2.0)).max(16.0),
                    ),
                    enabled: true,
                });
            }
        }

        Self {
            width: w,
            height: h,
            scale: s,
            chrome,
            top_bar,
            title_rect,
            stage_rect,
            hud_capsule,
            hud_over_film: hud_interactive && input.has_video && input.has_media,
            seek_track,
            seek_hit,
            time_elapsed_rect,
            time_total_rect,
            volume_track,
            volume_hit,
            empty_card,
            audio_medallion,
            audio_meta_rect,
            playlist_drawer,
            playlist_list_rect,
            controls,
        }
    }

    /// Finds the topmost enabled control containing `(x, y)`.
    pub(crate) fn hit_test(&self, x: f32, y: f32) -> Option<Control> {
        self.controls
            .iter()
            .rev()
            .find(|c| c.enabled && c.rect.contains(x, y))
            .map(|c| c.control)
    }

    /// Finds the rect for `control` regardless of enabled state (for painting dimmed disabled buttons).
    pub(crate) fn rect_of(&self, control: Control) -> Option<ControlRect> {
        self.controls.iter().find(|c| c.control == control).copied()
    }

    /// Returns all currently enabled focusable controls in Tab order.
    pub(crate) fn focusable_controls(&self) -> Vec<Control> {
        self.controls
            .iter()
            .filter(|c| c.enabled)
            .map(|c| c.control)
            .collect()
    }

    /// Computes normalized seek fraction (`0.0..=1.0`) for pointer coordinate `x`.
    pub(crate) fn seek_fraction_at(&self, x: f32) -> f64 {
        if self.seek_track.width <= 1.0 {
            return 0.0;
        }
        ((x - self.seek_track.x) / self.seek_track.width).clamp(0.0, 1.0) as f64
    }

    /// Computes normalized volume (`0.0..=1.0`) for pointer coordinate `x`.
    pub(crate) fn volume_at(&self, x: f32) -> f32 {
        if self.volume_track.width <= 1.0 {
            return 0.0;
        }
        ((x - self.volume_track.x) / self.volume_track.width).clamp(0.0, 1.0)
    }

    /// Computes the pixel-snapped hover scrub popover rect anchored above `fraction` on the
    /// seekbar, clamped cleanly inside window margins.
    ///
    /// When `has_video` is `false` (audio-only media), returns a compact timestamp/chapter pill
    /// without reserving an empty `160×90` video thumbnail box.
    pub(crate) fn scrub_popover_rect(
        &self,
        fraction: f64,
        has_video: bool,
        thumb_w: u32,
        thumb_h: u32,
        has_chapter_label: bool,
    ) -> RectF {
        let s = self.scale;
        let (pop_w, pop_h) = if !has_video {
            let pad_y = (5.0 * s).round();
            let label_h = if has_chapter_label {
                (32.0 * s).round()
            } else {
                (18.0 * s).round()
            };
            let w = if has_chapter_label {
                (148.0 * s).round()
            } else {
                (76.0 * s).round()
            };
            (w, label_h + pad_y * 2.0)
        } else {
            let pad = (6.0 * s).round();
            let label_h = if has_chapter_label {
                (36.0 * s).round()
            } else {
                (22.0 * s).round()
            };
            let img_w = if thumb_w > 0 {
                (thumb_w as f32).min((184.0 * s).round())
            } else {
                (160.0 * s).round()
            };
            let img_h = if thumb_w > 0 && thumb_h > 0 {
                (img_w * (thumb_h as f32 / thumb_w as f32))
                    .round()
                    .clamp((64.0 * s).round(), (116.0 * s).round())
            } else {
                (90.0 * s).round()
            };
            (img_w + pad * 2.0, img_h + label_h + pad * 2.0)
        };

        let anchor_x =
            self.seek_track.x + self.seek_track.width * (fraction.clamp(0.0, 1.0) as f32);
        let margin = (12.0 * s).round();
        let x = (anchor_x - pop_w * 0.5)
            .clamp(margin, (self.stage_rect.width - pop_w - margin).max(margin))
            .round();
        let y = (self.hud_capsule.y - pop_h - (10.0 * s).round())
            .max(self.top_bar.bottom() + (6.0 * s).round())
            .round();
        RectF::new(x, y, pop_w, pop_h)
    }

    /// Returns whether `(x, y)` sits over interactive HUD or playlist chrome (keeps HUD visible).
    pub(crate) fn is_over_chrome(&self, x: f32, y: f32, playlist_visible: bool) -> bool {
        self.top_bar.contains(x, y)
            || self.hud_capsule.contains(x, y)
            || (playlist_visible && self.playlist_drawer.contains(x, y))
    }

    /// Returns the `VideoViewport` covering the stage area for subtitle compositing.
    pub(crate) fn subtitle_viewport(&self) -> VideoViewport {
        VideoViewport {
            x: self.stage_rect.x,
            y: self.stage_rect.y,
            width: self.stage_rect.width,
            height: self.stage_rect.height,
        }
    }

    /// Where `content` is painted. Plain words move above the controls while these show; pictures
    /// and styled subtitles have a place of their own on the film.
    pub(crate) fn subtitle_place(&self, content: &SubtitleRenderContent<'_>) -> VideoViewport {
        let mut place = self.subtitle_viewport();
        if self.hud_over_film && matches!(content, SubtitleRenderContent::Text(_)) {
            place.height = (self.hud_capsule.y - place.y).clamp(0.0, place.height);
        }
        place
    }
}

/// Formats microseconds into compact `MM:SS` or `H:MM:SS` playback timestamps.
pub(crate) fn format_time_us(us: i64) -> String {
    let total_secs = (us.max(0) / 1_000_000) as u64;
    let hours = total_secs / 3_600;
    let mins = (total_secs % 3_600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

/// Formats playback speed cleanly (`1×`, `1.25×`, `1.5×`, `0.75×`).
pub(crate) fn format_speed(speed: PlaybackSpeed) -> String {
    let v = speed.as_f32();
    if (v - v.round()).abs() < 0.01 {
        format!("{:.0}\u{00D7}", v.round())
    } else if ((v * 10.0) - (v * 10.0).round()).abs() < 0.01 {
        format!("{v:.1}\u{00D7}")
    } else {
        format!("{v:.2}\u{00D7}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_go_above_the_controls_while_these_show_and_come_back() {
        let shown = |hud_alpha| {
            Layout::compute(LayoutInput {
                width: 1040,
                height: 640,
                dpi_scale: 1.0,
                full_screen: false,
                has_media: true,
                has_video: true,
                hud_alpha,
                playlist_progress: 0.0,
                playlist_len: 1,
                playlist_scroll_px: 0.0,
            })
        };
        let words = SubtitleRenderContent::Text(Vec::new());
        let (with, without) = (shown(1.0), shown(0.0));
        let place = with.subtitle_place(&words);
        assert_eq!(place.y + place.height, with.hud_capsule.y);
        assert_eq!(without.subtitle_place(&words), without.subtitle_viewport());
        // What has a place of its own on the film stays there.
        let own = with.subtitle_place(&SubtitleRenderContent::Empty);
        assert_eq!(own, with.subtitle_viewport());
    }

    #[test]
    fn layout_builds_pixel_snapped_controls_and_tab_order_across_dpis() {
        for scale in [1.0_f32, 1.5, 2.0] {
            let layout = Layout::compute(LayoutInput {
                width: (960.0 * scale) as u32,
                height: (600.0 * scale) as u32,
                dpi_scale: scale,
                full_screen: false,
                has_media: true,
                has_video: true,
                hud_alpha: 1.0,
                playlist_progress: 1.0,
                playlist_len: 3,
                playlist_scroll_px: 0.0,
            });
            let focusable = layout.focusable_controls();
            assert!(focusable.contains(&Control::PlayPause));
            assert!(focusable.contains(&Control::SeekBar));
            assert!(focusable.contains(&Control::VolumeSlider));
            assert!(focusable.contains(&Control::PlaylistRow(0)));
            assert!(focusable.contains(&Control::PlaylistRow(2)));

            // Hit-testing every enabled control's center resolves back to itself.
            for entry in &layout.controls {
                if entry.enabled {
                    assert_eq!(
                        layout.hit_test(entry.rect.center_x(), entry.rect.center_y()),
                        Some(entry.control),
                        "center hit mismatch for {:?} at scale {scale}",
                        entry.control
                    );
                }
            }

            // Scrub popover stays strictly within stage bounds at 0% and 100%.
            let pop_left = layout.scrub_popover_rect(0.0, true, 240, 135, true);
            let pop_right = layout.scrub_popover_rect(1.0, true, 240, 135, false);
            assert!(pop_left.x >= 0.0);
            assert!(pop_right.right() <= layout.stage_rect.width);
        }
    }

    #[test]
    fn audio_scrub_popover_is_compact_time_pill_without_video_box() {
        for scale in [1.0_f32, 1.5, 2.0] {
            let layout = Layout::compute(LayoutInput {
                width: (960.0 * scale) as u32,
                height: (600.0 * scale) as u32,
                dpi_scale: scale,
                full_screen: false,
                has_media: true,
                has_video: false,
                hud_alpha: 1.0,
                playlist_progress: 0.0,
                playlist_len: 1,
                playlist_scroll_px: 0.0,
            });
            let audio_pill = layout.scrub_popover_rect(0.5, false, 0, 0, false);
            let audio_chapter = layout.scrub_popover_rect(0.5, false, 0, 0, true);
            let video_pop = layout.scrub_popover_rect(0.5, true, 0, 0, false);

            assert!(
                audio_pill.height < 40.0 * scale,
                "audio scrub pill should be compact, got height={}",
                audio_pill.height
            );
            assert!(audio_pill.width < video_pop.width);
            assert!(audio_pill.height < video_pop.height * 0.4);
            assert!(audio_chapter.height > audio_pill.height);
            assert!(audio_chapter.height < video_pop.height * 0.5);
            assert!(audio_pill.x >= 0.0 && audio_pill.right() <= layout.stage_rect.width);
        }
    }

    #[test]
    fn audio_only_disables_step_frame_and_time_speed_formatters_are_clean() {
        let layout = Layout::compute(LayoutInput {
            width: 800,
            height: 500,
            dpi_scale: 1.0,
            full_screen: false,
            has_media: true,
            has_video: false,
            hud_alpha: 1.0,
            playlist_progress: 0.0,
            playlist_len: 1,
            playlist_scroll_px: 0.0,
        });
        assert!(!layout.rect_of(Control::StepForward).unwrap().enabled);
        assert!(!layout.rect_of(Control::StepBack).unwrap().enabled);
        assert!(!layout.rect_of(Control::Next).unwrap().enabled);

        assert_eq!(format_time_us(0), "00:00");
        assert_eq!(format_time_us(65_000_000), "01:05");
        assert_eq!(format_time_us(3_661_000_000), "1:01:01");
        assert_eq!(format_speed(PlaybackSpeed::new(1.0)), "1\u{00D7}");
        assert_eq!(format_speed(PlaybackSpeed::new(1.5)), "1.5\u{00D7}");
        assert_eq!(format_speed(PlaybackSpeed::new(1.25)), "1.25\u{00D7}");
    }
}
