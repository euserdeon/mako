//! Liquid Glass Golden Gate scene renderer for Mako Media (`mako-media.exe`).
//!
//! Renders the empty state, audio-only album stage, transparent video overlay with auto-hiding
//! cinema glass top bar & floating transport capsule, hover thumbnail scrub popover, status/error
//! banner, and collapsible playlist drawer into `MakoAppWindow`'s premultiplied BGRA buffer.
//!
//! Every user-visible string comes strictly from [`shell_core::i18n::MediaStrings`].

use mako_chrome::TrafficLightRasterCache;
use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::{CornerRadius, ThemeTokens, Typography};
use mako_ui::widgets::chrome::{Lights, draw_traffic_lights};
use media_core::{
    Chapter, PlaybackSpeed, PlaybackState, RepeatMode, SubtitleStyle, ThumbnailImage, Volume,
};
use shell_core::ScreenRect;
use shell_core::i18n::MediaStrings;
use shell_ports::SystemFonts;
use shell_ui::RectF;

use super::layout::{Control, Layout, format_speed, format_time_us};
use crate::media::subtitles::{SubtitleCompositor, SubtitleRenderContent};

/// Read-only view snapshot passed to [`MediaScene::paint`].
pub(crate) struct MediaView<'a> {
    pub strings: &'a MediaStrings,
    pub tokens: &'a ThemeTokens,
    pub lights: &'a Lights,
    pub title: &'a str,
    pub subtitle_caption: Option<&'a str>,
    pub state: &'a PlaybackState,
    pub has_media: bool,
    pub has_video: bool,
    pub position_us: i64,
    pub duration_us: Option<i64>,
    pub volume: Volume,
    pub muted: bool,
    pub speed: PlaybackSpeed,
    pub full_screen: bool,
    pub subtitles_active: bool,
    pub repeat: RepeatMode,
    pub shuffle: bool,
    pub hud_alpha: f32,
    pub seek_knob_scale: f32,
    pub vol_knob_scale: f32,
    pub playlist_progress: f32,
    pub playlist_titles: &'a [String],
    pub playlist_current: Option<usize>,
    pub chapters: &'a [Chapter],
    pub hovered: Option<Control>,
    pub pressed: Option<Control>,
    pub focused: Option<Control>,
    pub scrub_hover_fraction: Option<f64>,
    pub scrub_hover_pts_us: i64,
    pub scrub_chapter_title: Option<&'a str>,
    pub scrub_thumbnail: Option<&'a ThumbnailImage>,
    pub status_banner: Option<&'a str>,
    pub audio_artist_album: Option<&'a str>,
    pub audio_codec_badge: Option<&'a str>,
    pub subtitle_style: &'a SubtitleStyle,
    pub subtitle_content: &'a SubtitleRenderContent<'a>,
}

/// Stateful CPU canvas renderer holding cached font glyphs and traffic-light rasters.
pub(crate) struct MediaScene {
    text: TextEngine,
    lights_cache: TrafficLightRasterCache,
    subtitles: SubtitleCompositor,
}

impl MediaScene {
    pub(crate) fn new(fonts: &SystemFonts) -> Self {
        Self {
            text: TextEngine::from_system_fonts(fonts),
            lights_cache: TrafficLightRasterCache::default(),
            subtitles: SubtitleCompositor::new(),
        }
    }

    pub(crate) fn invalidate_subtitles(&mut self) {
        self.subtitles.invalidate();
    }

    /// Paints the complete Mako Media overlay into `pixels` (`width x height` premultiplied BGRA).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn paint(
        &mut self,
        pixels: &mut [u32],
        width: usize,
        height: usize,
        layout: &Layout,
        view: &MediaView<'_>,
    ) {
        if width == 0 || height == 0 {
            return;
        }
        let full = [ScreenRect::new(0, 0, width as i32, height as i32)];
        self.paint_rects(pixels, width, height, layout, view, &full);
    }

    /// Paints only the requested `dirty_rects` into `pixels`, clipping every layer and skipping
    /// sections outside each dirty rect while keeping pixel output identical to a full repaint.
    pub(crate) fn paint_rects(
        &mut self,
        pixels: &mut [u32],
        width: usize,
        height: usize,
        layout: &Layout,
        view: &MediaView<'_>,
        dirty_rects: &[ScreenRect],
    ) {
        if dirty_rects.is_empty()
            || width == 0
            || height == 0
            || pixels.len() < width.saturating_mul(height)
        {
            return;
        }
        let s = layout.scale;
        let tokens = view.tokens;
        let full_clip = ClipRect::from_size(width, height);
        let bg_rect = RectF::new(0.0, 0.0, width as f32, height as f32);
        let sub_vp = layout.subtitle_viewport();
        let sub_vp_clip =
            ClipRect::from_rect_f(RectF::new(sub_vp.x, sub_vp.y, sub_vp.width, sub_vp.height));
        let hud_alpha = if !view.has_media || !view.has_video {
            1.0
        } else {
            view.hud_alpha.clamp(0.0, 1.0)
        };
        let empty_bounds = empty_card_bounds(layout);
        let audio_bounds = audio_stage_bounds(layout);
        let top_bounds = top_bar_bounds(layout);
        let hud_bounds = hud_capsule_bounds(layout);
        let banner_bounds = status_banner_band(layout);
        let scrub_bounds = view.scrub_hover_fraction.map(|frac| {
            let (tw, th) = if view.has_video {
                view.scrub_thumbnail.map_or((0, 0), |t| (t.width, t.height))
            } else {
                (0, 0)
            };
            scrub_popover_bounds(
                layout,
                frac,
                view.has_video,
                tw,
                th,
                view.scrub_chapter_title.is_some(),
            )
        });

        for dirty in dirty_rects {
            let clip = ClipRect {
                x0: dirty.x,
                y0: dirty.y,
                x1: dirty.x.saturating_add(dirty.width),
                y1: dirty.y.saturating_add(dirty.height),
            }
            .intersect(full_clip);
            if clip.is_empty() {
                continue;
            }

            // 1. Base background inside the dirty rect:
            //    - Active video: transparent (0x0000_0000) so the hardware D3D11 SwapChainLayer
            //      below shines through with zero overdraw.
            //    - Empty / Audio-only: translucent Golden Gate tinted canvas over HostBackdrop.
            for y in clip.y0..clip.y1 {
                let row = (y as usize) * width;
                pixels[row + clip.x0 as usize..row + clip.x1 as usize].fill(0);
            }
            if !view.has_video || !view.has_media {
                let mut full = Canvas::new(&mut pixels[..width * height], width, height);
                let mut bg_canvas = full.with_clip(clip);
                let bg_top = if tokens.dark {
                    0xDA_18181B
                } else {
                    0xDC_F5F5F7
                };
                let bg_bot = if tokens.dark {
                    0xE6_121215
                } else {
                    0xE8_EAEAEE
                };
                bg_canvas.fill_rounded_gradient(bg_rect, 0.0, bg_top, bg_bot);
            }

            // 2. Subtitles painted over the video stage BEFORE floating HUD chrome, clipped to the
            //    dirty rect so untouched subtitle regions are never double-blended.
            if view.has_video
                && view.has_media
                && !matches!(view.subtitle_content, SubtitleRenderContent::Empty)
                && !sub_vp_clip.intersect(clip).is_empty()
            {
                self.subtitles.paint_clipped(
                    pixels,
                    width,
                    height,
                    layout.subtitle_place(view.subtitle_content),
                    s,
                    view.subtitle_style,
                    view.subtitle_content,
                    clip,
                );
            }

            let mut full = Canvas::new(&mut pixels[..width * height], width, height);
            let mut canvas = full.with_clip(clip);

            // 3. Stage hero (empty state or audio-only album stage).
            if !view.has_media {
                if canvas.is_visible(empty_bounds) {
                    self.paint_empty_state(&mut canvas, layout, view);
                }
            } else if !view.has_video && canvas.is_visible(audio_bounds) {
                self.paint_audio_stage(&mut canvas, layout, view);
            }

            // 4. Collapsible playlist drawer.
            if view.playlist_progress > 0.01 && canvas.is_visible(layout.playlist_drawer) {
                self.paint_playlist_drawer(&mut canvas, layout, view);
            }

            // 5. Auto-hiding top bar (always visible when empty or audio-only).
            if hud_alpha > 0.02 && canvas.is_visible(top_bounds) {
                self.paint_top_bar(&mut canvas, layout, view, hud_alpha);
            }

            // 6. Auto-hiding floating Liquid Glass transport HUD + hover scrub popover.
            if view.has_media && hud_alpha > 0.02 {
                if canvas.is_visible(hud_bounds) {
                    self.paint_transport_hud(&mut canvas, layout, view, hud_alpha);
                }
                if let (Some(frac), Some(pop_bounds)) = (view.scrub_hover_fraction, scrub_bounds)
                    && canvas.is_visible(pop_bounds)
                {
                    self.paint_scrub_popover(&mut canvas, layout, view, frac, hud_alpha);
                }
            }

            // 7. Transient status / error banner (always visible when present).
            if let Some(msg) = view.status_banner
                && !msg.is_empty()
                && canvas.is_visible(banner_bounds)
            {
                self.paint_status_banner(&mut canvas, layout, view, msg);
            }
        }
    }

    fn paint_empty_state(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &MediaView<'_>,
    ) {
        let s = layout.scale;
        let tokens = view.tokens;
        let card = layout.empty_card;
        let radius = (CornerRadius::SHEET * s).round();

        canvas.drop_shadow(
            card,
            radius,
            (18.0 * s).round(),
            (6.0 * s).round(),
            if tokens.dark {
                0x55_000000
            } else {
                0x22_000000
            },
        );
        let card_fill = if tokens.dark {
            0xCC_242428
        } else {
            0xD8_FFFFFF
        };
        canvas.fill_rounded_rect(card, radius, card_fill);
        canvas.stroke_rounded_rect_specular(
            card,
            radius,
            if tokens.dark {
                0x36_FFFFFF
            } else {
                0x80_FFFFFF
            },
            if tokens.dark {
                0x16_FFFFFF
            } else {
                0x22_000000
            },
        );

        // Hero play-in-circle emblem.
        let icon_r = (26.0 * s).round();
        let icon_cx = card.center_x();
        let icon_cy = card.y + (54.0 * s).round();
        canvas.fill_circle(icon_cx, icon_cy, icon_r, with_alpha(tokens.blue, 0.16));
        draw_play_triangle(
            canvas,
            icon_cx + (2.0 * s),
            icon_cy,
            (11.0 * s).round(),
            tokens.blue,
        );

        // Title and hint text (from MediaStrings).
        let title_rect = RectF::new(
            card.x + (20.0 * s).round(),
            icon_cy + icon_r + (12.0 * s).round(),
            card.width - (40.0 * s).round(),
            (24.0 * s).round(),
        );
        self.text.draw_text_centered(
            canvas,
            view.strings.empty_title,
            title_rect,
            FontFace::Semibold,
            (Typography::PAGE_TITLE * s).round(),
            tokens.primary,
        );

        let hint_rect = RectF::new(
            card.x + (20.0 * s).round(),
            title_rect.bottom() + (4.0 * s).round(),
            card.width - (40.0 * s).round(),
            (20.0 * s).round(),
        );
        self.text.draw_text_centered(
            canvas,
            view.strings.empty_hint,
            hint_rect,
            FontFace::Regular,
            (Typography::CAPTION * s).round(),
            tokens.secondary,
        );

        // Primary "Open File..." pill button with hover / pressed / focus states.
        if let Some(btn) = layout.rect_of(Control::OpenFile) {
            let hovered = view.hovered == Some(Control::OpenFile);
            let pressed = view.pressed == Some(Control::OpenFile);
            let focused = view.focused == Some(Control::OpenFile);
            let fill = if pressed {
                darken_argb(tokens.blue, 0.16)
            } else if hovered {
                tokens.blue_hover
            } else {
                tokens.blue
            };
            let btn_r = btn.rect.height * 0.5;
            canvas.fill_rounded_rect(btn.rect, btn_r, fill);
            self.text.draw_text_centered(
                canvas,
                view.strings.open_file,
                btn.rect,
                FontFace::Semibold,
                (Typography::BODY * s).round(),
                0xFF_FFFFFF,
            );
            if focused {
                canvas.focus_ring(btn.rect, btn_r, tokens.blue, s);
            }
        }
    }

    fn paint_audio_stage(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &MediaView<'_>,
    ) {
        let s = layout.scale;
        let tokens = view.tokens;
        let med = layout.audio_medallion;
        let radius = (22.0 * s).round();

        canvas.drop_shadow(
            med,
            radius,
            (22.0 * s).round(),
            (8.0 * s).round(),
            if tokens.dark {
                0x60_000000
            } else {
                0x26_000000
            },
        );
        let top_col = if tokens.dark {
            mix_argb(0xFF_26262C, tokens.blue, 0.24)
        } else {
            mix_argb(0xFF_FFFFFF, tokens.blue, 0.12)
        };
        let bot_col = if tokens.dark {
            0xFF_1B1B20
        } else {
            0xFF_E6E8EE
        };
        canvas.fill_rounded_gradient(med, radius, top_col, bot_col);
        canvas.stroke_rounded_rect_specular(
            med,
            radius,
            if tokens.dark {
                0x3C_FFFFFF
            } else {
                0x90_FFFFFF
            },
            if tokens.dark {
                0x16_FFFFFF
            } else {
                0x22_000000
            },
        );

        // Stylized music note glyph inside medallion.
        draw_music_emblem(
            canvas,
            med.center_x(),
            med.center_y(),
            med.width * 0.26,
            tokens.blue,
        );

        let meta = layout.audio_meta_rect;
        let title_r = RectF::new(meta.x, meta.y, meta.width, (26.0 * s).round());
        self.text.draw_text_centered(
            canvas,
            view.title,
            title_r,
            FontFace::Semibold,
            (Typography::PAGE_TITLE * s).round(),
            tokens.primary,
        );
        if let Some(sub) = view.audio_artist_album {
            let sub_r = RectF::new(
                meta.x,
                title_r.bottom() + (4.0 * s).round(),
                meta.width,
                (20.0 * s).round(),
            );
            self.text.draw_text_centered(
                canvas,
                sub,
                sub_r,
                FontFace::Regular,
                (Typography::BODY * s).round(),
                tokens.secondary,
            );
        }
        if let Some(badge) = view.audio_codec_badge {
            let badge_r = RectF::new(
                meta.x,
                title_r.bottom() + (26.0 * s).round(),
                meta.width,
                (18.0 * s).round(),
            );
            self.text.draw_text_centered(
                canvas,
                badge,
                badge_r,
                FontFace::Regular,
                (Typography::FOOTNOTE * s).round(),
                tokens.muted,
            );
        }
    }

    fn paint_top_bar(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &MediaView<'_>,
        alpha: f32,
    ) {
        let s = layout.scale;
        let cinema = view.has_video && view.has_media;
        let dark_surface = cinema || view.tokens.dark;

        if cinema {
            canvas.fill_rounded_gradient(
                layout.top_bar,
                0.0,
                with_alpha(0xFF_0A0A0C, 0.72 * alpha),
                with_alpha(0xFF_0A0A0C, 0.0),
            );
        }

        if !view.full_screen {
            draw_traffic_lights(
                canvas,
                &layout.chrome.traffic_lights,
                view.lights,
                view.tokens,
                &mut self.lights_cache,
            );
        }

        let title_col = if dark_surface {
            with_alpha(0xFF_FFFFFF, 0.94 * alpha)
        } else {
            with_alpha(view.tokens.primary, alpha)
        };
        let sub_col = if dark_surface {
            with_alpha(0xFF_D0D0D6, 0.74 * alpha)
        } else {
            with_alpha(view.tokens.secondary, alpha)
        };

        if let Some(caption) = view.subtitle_caption {
            let t_rect = RectF::new(
                layout.title_rect.x,
                layout.title_rect.y + (4.0 * s).round(),
                layout.title_rect.width,
                (20.0 * s).round(),
            );
            let c_rect = RectF::new(
                layout.title_rect.x,
                t_rect.bottom(),
                layout.title_rect.width,
                (16.0 * s).round(),
            );
            self.text.draw_text_centered(
                canvas,
                view.title,
                t_rect,
                FontFace::Semibold,
                (Typography::BODY * s).round(),
                title_col,
            );
            self.text.draw_text_centered(
                canvas,
                caption,
                c_rect,
                FontFace::Regular,
                (Typography::FOOTNOTE * s).round(),
                sub_col,
            );
        } else {
            self.text.draw_text_centered(
                canvas,
                view.title,
                layout.title_rect,
                FontFace::Semibold,
                (Typography::BODY * s).round(),
                title_col,
            );
        }

        for ctrl in [
            Control::PlaylistToggle,
            Control::TopSubtitlesMenu,
            Control::TopOptionsMenu,
        ] {
            if let Some(entry) = layout.rect_of(ctrl) {
                let selected = (ctrl == Control::PlaylistToggle && view.playlist_progress > 0.5)
                    || (ctrl == Control::TopSubtitlesMenu && view.subtitles_active);
                self.paint_icon_button(
                    canvas,
                    entry.rect,
                    ctrl,
                    entry.enabled,
                    selected,
                    dark_surface,
                    alpha,
                    layout.scale,
                    view,
                );
            }
        }
    }

    fn paint_transport_hud(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &MediaView<'_>,
        alpha: f32,
    ) {
        let s = layout.scale;
        let cap = layout.hud_capsule;
        let radius = (18.0 * s).round();
        let cinema = view.has_video;
        let dark_surface = cinema || view.tokens.dark;

        // Floating Liquid Glass capsule shell.
        canvas.drop_shadow(
            cap,
            radius,
            (20.0 * s).round(),
            (6.0 * s).round(),
            with_alpha(
                0xFF_000000,
                (if dark_surface { 0.44 } else { 0.16 }) * alpha,
            ),
        );
        let fill_top = if dark_surface {
            with_alpha(0xFF_1E1E22, 0.84 * alpha)
        } else {
            with_alpha(0xFF_FFFFFF, 0.86 * alpha)
        };
        let fill_bot = if dark_surface {
            with_alpha(0xFF_141418, 0.90 * alpha)
        } else {
            with_alpha(0xFF_F0F0F4, 0.92 * alpha)
        };
        canvas.fill_rounded_gradient(cap, radius, fill_top, fill_bot);
        canvas.stroke_rounded_rect_specular(
            cap,
            radius,
            with_alpha(
                0xFF_FFFFFF,
                (if dark_surface { 0.24 } else { 0.85 }) * alpha,
            ),
            with_alpha(
                if dark_surface {
                    0xFF_FFFFFF
                } else {
                    0xFF_000000
                },
                (if dark_surface { 0.08 } else { 0.12 }) * alpha,
            ),
        );

        // 1. Seekbar track, chapter ticks, accent progress, and spring-swelling knob.
        let frac = match view.duration_us {
            Some(dur) if dur > 0 => (view.position_us as f64 / dur as f64).clamp(0.0, 1.0) as f32,
            _ => 0.0,
        };
        let track = layout.seek_track;
        let track_r = track.height * 0.5;
        let track_bg = if dark_surface {
            with_alpha(0xFF_FFFFFF, 0.22 * alpha)
        } else {
            with_alpha(0xFF_000000, 0.14 * alpha)
        };
        canvas.fill_rounded_rect(track, track_r, track_bg);

        let filled_w = (track.width * frac).max(0.0);
        if filled_w >= 1.0 {
            canvas.fill_rounded_rect(
                RectF::new(track.x, track.y, filled_w.max(track.height), track.height),
                track_r,
                with_alpha(view.tokens.blue, alpha),
            );
        }

        // Chapter notch markers along the seekbar.
        if let Some(dur) = view.duration_us
            && dur > 0
        {
            for chapter in view.chapters {
                if chapter.start_us <= 0 || chapter.start_us >= dur {
                    continue;
                }
                let cf = (chapter.start_us as f64 / dur as f64).clamp(0.0, 1.0) as f32;
                let cx = (track.x + track.width * cf).round();
                canvas.fill_rect(
                    RectF::new(
                        cx,
                        track.y - (1.0 * s),
                        (1.5 * s).max(1.0),
                        track.height + (2.0 * s),
                    ),
                    with_alpha(0xFF_FFFFFF, 0.65 * alpha),
                );
            }
        }

        // Liquid knob swells smoothly with hover/drag spring.
        let knob_r = ((5.0 + 3.0 * view.seek_knob_scale.clamp(0.0, 1.2)) * s).round();
        let knob_cx = track.x + filled_w;
        let knob_cy = track.center_y();
        canvas.fill_circle(
            knob_cx,
            knob_cy + (1.0 * s),
            knob_r,
            with_alpha(0xFF_000000, 0.26 * alpha),
        );
        canvas.fill_circle(knob_cx, knob_cy, knob_r, with_alpha(0xFF_FFFFFF, alpha));
        if view.focused == Some(Control::SeekBar) {
            canvas.focus_ring(layout.seek_hit, (6.0 * s).round(), view.tokens.blue, s);
        }

        // Elapsed and total duration labels.
        let time_col = if dark_surface {
            with_alpha(0xFF_E6E6EC, 0.88 * alpha)
        } else {
            with_alpha(view.tokens.secondary, alpha)
        };
        let elapsed_str = format_time_us(view.position_us);
        let total_str = format_time_us(view.duration_us.unwrap_or(0));
        self.text.draw_tabular(
            canvas,
            &elapsed_str,
            layout.time_elapsed_rect,
            FontFace::Regular,
            (Typography::FOOTNOTE * s).round(),
            time_col,
            0.0,
        );
        self.text.draw_tabular(
            canvas,
            &total_str,
            layout.time_total_rect,
            FontFace::Regular,
            (Typography::FOOTNOTE * s).round(),
            time_col,
            1.0,
        );

        // 2. Volume slider.
        let vol_frac = if view.muted {
            0.0
        } else {
            view.volume.as_f32()
        };
        let vtrack = layout.volume_track;
        let v_r = vtrack.height * 0.5;
        canvas.fill_rounded_rect(vtrack, v_r, track_bg);
        let vfill_w = (vtrack.width * vol_frac).max(0.0);
        if vfill_w >= 1.0 {
            canvas.fill_rounded_rect(
                RectF::new(
                    vtrack.x,
                    vtrack.y,
                    vfill_w.max(vtrack.height),
                    vtrack.height,
                ),
                v_r,
                with_alpha(
                    if dark_surface {
                        0xFF_FFFFFF
                    } else {
                        view.tokens.blue
                    },
                    alpha,
                ),
            );
        }
        let vknob_r = ((4.5 + 2.0 * view.vol_knob_scale.clamp(0.0, 1.2)) * s).round();
        canvas.fill_circle(
            vtrack.x + vfill_w,
            vtrack.center_y(),
            vknob_r,
            with_alpha(0xFF_FFFFFF, alpha),
        );
        if view.focused == Some(Control::VolumeSlider) {
            canvas.focus_ring(layout.volume_hit, (6.0 * s).round(), view.tokens.blue, s);
        }

        // 3. Transport & utility buttons.
        for ctrl in [
            Control::Mute,
            Control::Previous,
            Control::StepBack,
            Control::PlayPause,
            Control::StepForward,
            Control::Next,
            Control::SpeedMenu,
            Control::SubtitlesMenu,
            Control::Fullscreen,
        ] {
            if let Some(entry) = layout.rect_of(ctrl) {
                let selected = (ctrl == Control::SubtitlesMenu && view.subtitles_active)
                    || (ctrl == Control::Fullscreen && view.full_screen)
                    || (ctrl == Control::SpeedMenu && !view.speed.is_normal());
                self.paint_icon_button(
                    canvas,
                    entry.rect,
                    ctrl,
                    entry.enabled,
                    selected,
                    dark_surface,
                    alpha,
                    s,
                    view,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_icon_button(
        &mut self,
        canvas: &mut Canvas<'_>,
        rect: RectF,
        ctrl: Control,
        enabled: bool,
        selected: bool,
        dark_surface: bool,
        hud_alpha: f32,
        s: f32,
        view: &MediaView<'_>,
    ) {
        let hovered = enabled && view.hovered == Some(ctrl);
        let pressed = enabled && view.pressed == Some(ctrl);
        let focused = enabled && view.focused == Some(ctrl);
        let radius = if ctrl == Control::PlayPause {
            rect.height * 0.5
        } else {
            (CornerRadius::ROW_PILL * s).round()
        };

        let bg = if ctrl == Control::PlayPause {
            if pressed {
                with_alpha(darken_argb(view.tokens.blue, 0.16), hud_alpha)
            } else if hovered {
                with_alpha(view.tokens.blue_hover, hud_alpha)
            } else {
                with_alpha(view.tokens.blue, hud_alpha)
            }
        } else if pressed {
            with_alpha(
                if dark_surface {
                    0xFF_FFFFFF
                } else {
                    0xFF_000000
                },
                (if dark_surface { 0.24 } else { 0.14 }) * hud_alpha,
            )
        } else if hovered {
            with_alpha(
                if dark_surface {
                    0xFF_FFFFFF
                } else {
                    0xFF_000000
                },
                (if dark_surface { 0.15 } else { 0.08 }) * hud_alpha,
            )
        } else if selected {
            with_alpha(view.tokens.blue, 0.24 * hud_alpha)
        } else {
            0
        };
        if (bg >> 24) > 0 {
            canvas.fill_rounded_rect(rect, radius, bg);
        }

        let ink_alpha = if enabled { 1.0 } else { 0.34 } * hud_alpha;
        let ink = if ctrl == Control::PlayPause {
            with_alpha(0xFF_FFFFFF, ink_alpha)
        } else if selected {
            with_alpha(
                if dark_surface {
                    0xFF_7EC0FF
                } else {
                    view.tokens.blue
                },
                ink_alpha,
            )
        } else if dark_surface {
            with_alpha(0xFF_FFFFFF, 0.92 * ink_alpha)
        } else {
            with_alpha(view.tokens.primary, ink_alpha)
        };

        let cx = rect.center_x();
        let cy = rect.center_y();
        let r = (7.0 * s).round();

        match ctrl {
            Control::PlayPause => {
                if matches!(view.state, PlaybackState::Playing) {
                    draw_pause_bars(canvas, cx, cy, (6.5 * s).round(), ink);
                } else {
                    draw_play_triangle(canvas, cx + (1.5 * s), cy, (7.5 * s).round(), ink);
                }
            }
            Control::Previous => draw_skip_icon(canvas, cx, cy, r, false, ink),
            Control::Next => draw_skip_icon(canvas, cx, cy, r, true, ink),
            Control::StepBack => draw_step_icon(canvas, cx, cy, r, false, ink),
            Control::StepForward => draw_step_icon(canvas, cx, cy, r, true, ink),
            Control::Mute => draw_volume_icon(
                canvas,
                cx,
                cy,
                r,
                view.muted || view.volume.as_f32() < 0.01,
                ink,
            ),
            Control::SpeedMenu => {
                let label = format_speed(view.speed);
                self.text.draw_text_centered(
                    canvas,
                    &label,
                    rect,
                    FontFace::Semibold,
                    (Typography::FOOTNOTE * s).round(),
                    ink,
                );
            }
            Control::SubtitlesMenu | Control::TopSubtitlesMenu => {
                draw_subtitles_icon(canvas, cx, cy, r, ink);
            }
            Control::Fullscreen => draw_fullscreen_icon(canvas, cx, cy, r, view.full_screen, ink),
            Control::PlaylistToggle => draw_playlist_icon(canvas, cx, cy, r, ink),
            Control::TopOptionsMenu => draw_more_dots_icon(canvas, cx, cy, (1.8 * s).max(1.5), ink),
            Control::PlaylistRepeat => draw_repeat_icon(
                canvas,
                cx,
                cy,
                (6.0 * s).round(),
                view.repeat == RepeatMode::One,
                ink,
            ),
            Control::PlaylistShuffle => draw_shuffle_icon(canvas, cx, cy, (6.0 * s).round(), ink),
            Control::PlaylistAdd => draw_plus_icon(canvas, cx, cy, (5.5 * s).round(), ink),
            _ => {}
        }

        if focused {
            canvas.focus_ring(rect, radius, view.tokens.blue, s);
        }
    }

    fn paint_scrub_popover(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &MediaView<'_>,
        fraction: f64,
        alpha: f32,
    ) {
        let s = layout.scale;
        let (tw, th) = if view.has_video {
            view.scrub_thumbnail.map_or((0, 0), |t| (t.width, t.height))
        } else {
            (0, 0)
        };
        let pop = layout.scrub_popover_rect(
            fraction,
            view.has_video,
            tw,
            th,
            view.scrub_chapter_title.is_some(),
        );
        let dark_surface = view.has_video || view.tokens.dark;
        let radius = if view.has_video {
            (CornerRadius::CARD * s).round()
        } else {
            (pop.height * 0.5).min((CornerRadius::CARD * s).round())
        };

        canvas.drop_shadow(
            pop,
            radius,
            (16.0 * s).round(),
            (6.0 * s).round(),
            with_alpha(
                0xFF_000000,
                (if dark_surface { 0.45 } else { 0.16 }) * alpha,
            ),
        );
        let fill = if dark_surface {
            with_alpha(0xFF_18181C, 0.94 * alpha)
        } else {
            with_alpha(0xFF_FFFFFF, 0.94 * alpha)
        };
        canvas.fill_rounded_rect(pop, radius, fill);
        canvas.stroke_rounded_rect_specular(
            pop,
            radius,
            with_alpha(
                0xFF_FFFFFF,
                (if dark_surface { 0.28 } else { 0.90 }) * alpha,
            ),
            with_alpha(
                if dark_surface {
                    0xFF_FFFFFF
                } else {
                    0xFF_000000
                },
                (if dark_surface { 0.08 } else { 0.12 }) * alpha,
            ),
        );

        let ts_color = if dark_surface {
            with_alpha(0xFF_FFFFFF, 0.94 * alpha)
        } else {
            with_alpha(view.tokens.primary, alpha)
        };
        let ch_color = if dark_surface {
            with_alpha(0xFF_C4C4CC, 0.85 * alpha)
        } else {
            with_alpha(view.tokens.secondary, alpha)
        };
        let ts = format_time_us(view.scrub_hover_pts_us);

        if view.has_video {
            let pad = (6.0 * s).round();
            let label_h = if view.scrub_chapter_title.is_some() {
                (36.0 * s).round()
            } else {
                (22.0 * s).round()
            };
            let img_rect = RectF::new(
                pop.x + pad,
                pop.y + pad,
                (pop.width - pad * 2.0).max(8.0),
                (pop.height - label_h - pad * 2.0).max(8.0),
            );
            canvas.fill_rounded_rect(img_rect, (6.0 * s).round(), with_alpha(0xFF_28282E, alpha));
            if let Some(thumb) = view.scrub_thumbnail {
                blit_thumbnail_into_canvas(canvas, thumb, img_rect, alpha);
            }

            let ts_rect = RectF::new(
                pop.x + pad,
                img_rect.bottom() + (3.0 * s).round(),
                pop.width - pad * 2.0,
                (16.0 * s).round(),
            );
            self.text.draw_tabular(
                canvas,
                &ts,
                ts_rect,
                FontFace::Regular,
                (Typography::FOOTNOTE * s).round(),
                ts_color,
                0.5,
            );
            if let Some(ch) = view.scrub_chapter_title {
                let ch_rect = RectF::new(
                    pop.x + pad,
                    ts_rect.bottom(),
                    pop.width - pad * 2.0,
                    (15.0 * s).round(),
                );
                self.text.draw_text_centered(
                    canvas,
                    ch,
                    ch_rect,
                    FontFace::Regular,
                    (Typography::MICRO * s).round(),
                    ch_color,
                );
            }
        } else {
            let pad_x = (8.0 * s).round();
            let pad_y = (5.0 * s).round();
            let inner_w = (pop.width - pad_x * 2.0).max(16.0);
            if let Some(ch) = view.scrub_chapter_title {
                let ts_rect = RectF::new(pop.x + pad_x, pop.y + pad_y, inner_w, (16.0 * s).round());
                let ch_rect =
                    RectF::new(pop.x + pad_x, ts_rect.bottom(), inner_w, (15.0 * s).round());
                self.text.draw_tabular(
                    canvas,
                    &ts,
                    ts_rect,
                    FontFace::Regular,
                    (Typography::FOOTNOTE * s).round(),
                    ts_color,
                    0.5,
                );
                self.text.draw_text_centered(
                    canvas,
                    ch,
                    ch_rect,
                    FontFace::Regular,
                    (Typography::MICRO * s).round(),
                    ch_color,
                );
            } else {
                let ts_rect = RectF::new(pop.x + pad_x, pop.y, inner_w, pop.height);
                self.text.draw_tabular(
                    canvas,
                    &ts,
                    ts_rect,
                    FontFace::Regular,
                    (Typography::FOOTNOTE * s).round(),
                    ts_color,
                    0.5,
                );
            }
        }
    }

    fn paint_playlist_drawer(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &MediaView<'_>,
    ) {
        let s = layout.scale;
        let drawer = layout.playlist_drawer;
        let dark_surface = (view.has_video && view.has_media) || view.tokens.dark;
        let bg = if dark_surface {
            0xE6_1C1C20
        } else {
            0xEA_F5F5F7
        };
        canvas.fill_rect(drawer, bg);
        canvas.fill_rect(
            RectF::new(drawer.x, drawer.y, s.max(1.0), drawer.height),
            if dark_surface {
                0x24_FFFFFF
            } else {
                0x1A_000000
            },
        );

        let header_h = (42.0 * s).round();
        let header_title = RectF::new(
            drawer.x + (14.0 * s).round(),
            drawer.y,
            (drawer.width - (116.0 * s).round()).max(40.0),
            header_h,
        );
        let primary = if dark_surface {
            0xFF_FFFFFF
        } else {
            view.tokens.primary
        };
        let secondary = if dark_surface {
            0xFF_B4B4BE
        } else {
            view.tokens.secondary
        };
        self.text.draw_text_in_rect(
            canvas,
            view.strings.menu_playlist,
            header_title,
            FontFace::Semibold,
            (Typography::BODY * s).round(),
            primary,
        );

        for ctrl in [
            Control::PlaylistRepeat,
            Control::PlaylistShuffle,
            Control::PlaylistAdd,
        ] {
            if let Some(entry) = layout.rect_of(ctrl) {
                let selected = (ctrl == Control::PlaylistRepeat && view.repeat != RepeatMode::Off)
                    || (ctrl == Control::PlaylistShuffle && view.shuffle);
                self.paint_icon_button(
                    canvas,
                    entry.rect,
                    ctrl,
                    entry.enabled,
                    selected,
                    dark_surface,
                    1.0,
                    s,
                    view,
                );
            }
        }

        let mut list_canvas = canvas.with_clip(ClipRect::from_rect_f(layout.playlist_list_rect));
        for (idx, title) in view.playlist_titles.iter().enumerate() {
            let Some(entry) = layout.rect_of(Control::PlaylistRow(idx)) else {
                continue;
            };
            let is_cur = view.playlist_current == Some(idx);
            let hovered = view.hovered == Some(Control::PlaylistRow(idx));
            let focused = view.focused == Some(Control::PlaylistRow(idx));
            let row_r = (CornerRadius::ROW_PILL * s).round();

            if is_cur {
                list_canvas.fill_rounded_rect(
                    entry.rect,
                    row_r,
                    with_alpha(view.tokens.blue, 0.24),
                );
            } else if hovered {
                list_canvas.fill_rounded_rect(
                    entry.rect,
                    row_r,
                    if dark_surface {
                        0x16_FFFFFF
                    } else {
                        0x10_000000
                    },
                );
            }

            let text_rect = RectF::new(
                entry.rect.x + (10.0 * s).round(),
                entry.rect.y,
                (entry.rect.width - (20.0 * s).round()).max(20.0),
                entry.rect.height,
            );
            self.text.draw_text_in_rect(
                &mut list_canvas,
                title,
                text_rect,
                if is_cur {
                    FontFace::Semibold
                } else {
                    FontFace::Regular
                },
                (Typography::CAPTION * s).round(),
                if is_cur { primary } else { secondary },
            );
            if focused {
                list_canvas.focus_ring(entry.rect, row_r, view.tokens.blue, s);
            }
        }
    }

    fn paint_status_banner(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &MediaView<'_>,
        msg: &str,
    ) {
        let s = layout.scale;
        let tw =
            self.text
                .measure_width(msg, FontFace::Semibold, (Typography::CAPTION * s).round());
        let pad_x = (16.0 * s).round();
        let pill_w = (tw + pad_x * 2.0).min((layout.stage_rect.width - (32.0 * s)).max(120.0));
        let pill_h = (30.0 * s).round();
        let pill = RectF::new(
            ((layout.stage_rect.width - pill_w) * 0.5).round(),
            layout.top_bar.bottom() + (10.0 * s).round(),
            pill_w,
            pill_h,
        );
        let r = pill_h * 0.5;
        let is_err = matches!(view.state, PlaybackState::Error(_));
        let fill = if is_err { 0xE6_8B1E24 } else { 0xD8_1C1C22 };
        canvas.fill_rounded_rect(pill, r, fill);
        canvas.stroke_rounded_rect_specular(pill, r, 0x36_FFFFFF, 0x14_FFFFFF);
        self.text.draw_text_centered(
            canvas,
            msg,
            pill,
            FontFace::Semibold,
            (Typography::CAPTION * s).round(),
            0xFF_FFFFFF,
        );
    }
}

fn shadow_bounds(rect: RectF, spread: f32, drop: f32) -> RectF {
    let pad_x = spread + 2.0;
    let pad_top = spread + 2.0;
    let pad_bottom = spread + drop.min(1.0) + 2.0;
    RectF::new(
        rect.x - pad_x,
        rect.y - pad_top,
        rect.width + pad_x * 2.0,
        rect.height + pad_top + pad_bottom,
    )
}

fn empty_card_bounds(layout: &Layout) -> RectF {
    let s = layout.scale;
    shadow_bounds(layout.empty_card, (18.0 * s).round(), (6.0 * s).round())
}

fn audio_stage_bounds(layout: &Layout) -> RectF {
    let s = layout.scale;
    let med = shadow_bounds(
        layout.audio_medallion,
        (22.0 * s).round(),
        (8.0 * s).round(),
    );
    let meta = layout.audio_meta_rect;
    let meta_bottom = meta.y + meta.height.max((72.0 * s).round());
    let x0 = med.x.min(meta.x);
    let y0 = med.y.min(meta.y);
    let x1 = med.right().max(meta.right());
    let y1 = med.bottom().max(meta_bottom);
    RectF::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
}

pub(crate) fn top_bar_bounds(layout: &Layout) -> RectF {
    let pad = (4.0 * layout.scale).ceil();
    RectF::new(
        layout.top_bar.x,
        layout.top_bar.y,
        layout.top_bar.width,
        layout.top_bar.height + pad,
    )
}

pub(crate) fn hud_capsule_bounds(layout: &Layout) -> RectF {
    let s = layout.scale;
    shadow_bounds(layout.hud_capsule, (20.0 * s).round(), (6.0 * s).round())
}

pub(crate) fn scrub_popover_bounds(
    layout: &Layout,
    fraction: f64,
    has_video: bool,
    thumb_w: u32,
    thumb_h: u32,
    has_chapter: bool,
) -> RectF {
    let s = layout.scale;
    let pop = layout.scrub_popover_rect(fraction, has_video, thumb_w, thumb_h, has_chapter);
    shadow_bounds(pop, (16.0 * s).round(), (6.0 * s).round())
}

pub(crate) fn status_banner_band(layout: &Layout) -> RectF {
    let s = layout.scale;
    RectF::new(
        0.0,
        layout.top_bar.bottom() + (8.0 * s).round(),
        layout.stage_rect.width,
        (34.0 * s).round(),
    )
}

fn blit_thumbnail_into_canvas(
    canvas: &mut Canvas<'_>,
    thumb: &ThumbnailImage,
    dst: RectF,
    opacity: f32,
) {
    let sw = thumb.width as usize;
    let sh = thumb.height as usize;
    if sw == 0 || sh == 0 || dst.width < 1.0 || dst.height < 1.0 {
        return;
    }
    let x0 = (dst.x.floor() as i32).clamp(canvas.clip.x0, canvas.clip.x1);
    let y0 = (dst.y.floor() as i32).clamp(canvas.clip.y0, canvas.clip.y1);
    let x1 = (dst.right().ceil() as i32).clamp(canvas.clip.x0, canvas.clip.x1);
    let y1 = (dst.bottom().ceil() as i32).clamp(canvas.clip.y0, canvas.clip.y1);
    let alpha_u32 = (opacity.clamp(0.0, 1.0) * 255.0).round() as u32;

    for py in y0..y1 {
        let sy = ((((py as f32 + 0.5) - dst.y) / dst.height) * sh as f32)
            .floor()
            .clamp(0.0, (sh - 1) as f32) as usize;
        for px in x0..x1 {
            let sx = ((((px as f32 + 0.5) - dst.x) / dst.width) * sw as f32)
                .floor()
                .clamp(0.0, (sw - 1) as f32) as usize;
            let idx = (sy * sw + sx) * 4;
            let b = (u32::from(thumb.pixels_bgra[idx]) * alpha_u32) / 255;
            let g = (u32::from(thumb.pixels_bgra[idx + 1]) * alpha_u32) / 255;
            let r = (u32::from(thumb.pixels_bgra[idx + 2]) * alpha_u32) / 255;
            let a = (u32::from(thumb.pixels_bgra[idx + 3]) * alpha_u32) / 255;
            let premul = (a << 24) | (r << 16) | (g << 8) | b;
            canvas.blend_pixel(px, py, premul);
        }
    }
}

fn with_alpha(argb: u32, alpha: f32) -> u32 {
    let base_a = ((argb >> 24) & 0xFF) as f32 / 255.0;
    let a = ((base_a * alpha).clamp(0.0, 1.0) * 255.0).round() as u32;
    (a << 24) | (argb & 0x00FF_FFFF)
}

fn darken_argb(argb: u32, amount: f32) -> u32 {
    let f = (1.0 - amount).clamp(0.0, 1.0);
    let a = (argb >> 24) & 0xFF;
    let r = (((argb >> 16) & 0xFF) as f32 * f).round() as u32;
    let g = (((argb >> 8) & 0xFF) as f32 * f).round() as u32;
    let b = ((argb & 0xFF) as f32 * f).round() as u32;
    (a << 24) | (r << 16) | (g << 8) | b
}

fn mix_argb(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    let ch = |shift: u32| -> u32 {
        let ca = ((a >> shift) & 0xFF) as f32;
        let cb = ((b >> shift) & 0xFF) as f32;
        (ca * inv + cb * t).round().clamp(0.0, 255.0) as u32
    };
    (ch(24) << 24) | (ch(16) << 16) | (ch(8) << 8) | ch(0)
}

// --- Crisp Vector SDF Transport Glyphs ---

fn draw_play_triangle(canvas: &mut Canvas<'_>, cx: f32, cy: f32, r: f32, argb: u32) {
    let bounds = RectF::new(cx - r - 2.0, cy - r - 2.0, r * 2.0 + 4.0, r * 2.0 + 4.0);
    let x0 = cx - r * 0.65;
    let x1 = cx + r * 0.85;
    let half_h = r * 0.86;
    canvas.fill_sdf(bounds, argb, |px, py| {
        let t = ((px - x0) / (x1 - x0).max(1.0)).clamp(0.0, 1.0);
        let limit_y = half_h * (1.0 - t);
        let dx_left = x0 - px;
        let dx_right = px - x1;
        let dy = (py - cy).abs() - limit_y;
        dx_left.max(dx_right).max(dy)
    });
}

fn draw_pause_bars(canvas: &mut Canvas<'_>, cx: f32, cy: f32, r: f32, argb: u32) {
    let bar_w = (r * 0.42).max(2.0).round();
    let bar_h = (r * 1.65).round();
    let gap = (r * 0.36).max(2.0).round();
    let y = (cy - bar_h * 0.5).round();
    let rad = (bar_w * 0.35).max(1.0);
    canvas.fill_rounded_rect(
        RectF::new(cx - gap * 0.5 - bar_w, y, bar_w, bar_h),
        rad,
        argb,
    );
    canvas.fill_rounded_rect(RectF::new(cx + gap * 0.5, y, bar_w, bar_h), rad, argb);
}

fn draw_skip_icon(canvas: &mut Canvas<'_>, cx: f32, cy: f32, r: f32, next: bool, argb: u32) {
    let bar_w = (r * 0.26).max(1.5).round();
    let bar_h = (r * 1.3).round();
    let tri_r = r * 0.68;
    if next {
        draw_play_triangle(canvas, cx - r * 0.22, cy, tri_r, argb);
        canvas.fill_rounded_rect(
            RectF::new(cx + r * 0.48, cy - bar_h * 0.5, bar_w, bar_h),
            1.0,
            argb,
        );
    } else {
        draw_mirrored_triangle(canvas, cx + r * 0.22, cy, tri_r, argb);
        canvas.fill_rounded_rect(
            RectF::new(cx - r * 0.48 - bar_w, cy - bar_h * 0.5, bar_w, bar_h),
            1.0,
            argb,
        );
    }
}

fn draw_step_icon(canvas: &mut Canvas<'_>, cx: f32, cy: f32, r: f32, forward: bool, argb: u32) {
    let bar_w = (r * 0.24).max(1.5).round();
    let bar_h = (r * 1.15).round();
    let tri_r = r * 0.58;
    if forward {
        canvas.fill_rounded_rect(
            RectF::new(cx - r * 0.55, cy - bar_h * 0.5, bar_w, bar_h),
            1.0,
            argb,
        );
        draw_play_triangle(canvas, cx + r * 0.16, cy, tri_r, argb);
    } else {
        draw_mirrored_triangle(canvas, cx - r * 0.16, cy, tri_r, argb);
        canvas.fill_rounded_rect(
            RectF::new(cx + r * 0.55 - bar_w, cy - bar_h * 0.5, bar_w, bar_h),
            1.0,
            argb,
        );
    }
}

fn draw_mirrored_triangle(canvas: &mut Canvas<'_>, cx: f32, cy: f32, r: f32, argb: u32) {
    let bounds = RectF::new(cx - r - 2.0, cy - r - 2.0, r * 2.0 + 4.0, r * 2.0 + 4.0);
    let x0 = cx - r * 0.85;
    let x1 = cx + r * 0.65;
    let half_h = r * 0.86;
    canvas.fill_sdf(bounds, argb, |px, py| {
        let t = ((x1 - px) / (x1 - x0).max(1.0)).clamp(0.0, 1.0);
        let limit_y = half_h * (1.0 - t);
        let dx_left = x0 - px;
        let dx_right = px - x1;
        let dy = (py - cy).abs() - limit_y;
        dx_left.max(dx_right).max(dy)
    });
}

fn draw_volume_icon(canvas: &mut Canvas<'_>, cx: f32, cy: f32, r: f32, muted: bool, argb: u32) {
    // Speaker body + cone.
    let body_w = (r * 0.45).max(2.0);
    let body_h = (r * 0.68).max(3.0);
    canvas.fill_rounded_rect(
        RectF::new(cx - r * 0.85, cy - body_h * 0.5, body_w, body_h),
        1.0,
        argb,
    );
    draw_mirrored_triangle(canvas, cx - r * 0.15, cy, r * 0.68, argb);
    if muted {
        let stroke = (r * 0.2).max(1.5);
        let x0 = cx + r * 0.25;
        let x1 = cx + r * 0.85;
        let bounds = RectF::new(x0 - 2.0, cy - r * 0.5, x1 - x0 + 4.0, r);
        canvas.fill_sdf(bounds, argb, |px, py| {
            let ux = px - (x0 + x1) * 0.5;
            let uy = py - cy;
            let d1 = (ux - uy).abs() * std::f32::consts::FRAC_1_SQRT_2 - stroke * 0.5;
            let d2 = (ux + uy).abs() * std::f32::consts::FRAC_1_SQRT_2 - stroke * 0.5;
            d1.min(d2).max(ux.abs() - r * 0.32).max(uy.abs() - r * 0.32)
        });
    } else {
        let arc_cx = cx + r * 0.15;
        let stroke = (r * 0.16).max(1.2);
        let bounds = RectF::new(arc_cx, cy - r * 0.75, r * 0.85, r * 1.5);
        canvas.fill_sdf(bounds, argb, |px, py| {
            let dx = px - arc_cx;
            let dy = py - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            let ring1 = (dist - r * 0.42).abs() - stroke * 0.5;
            let ring2 = (dist - r * 0.72).abs() - stroke * 0.5;
            ring1.min(ring2).max(-dx + 0.5)
        });
    }
}

fn draw_subtitles_icon(canvas: &mut Canvas<'_>, cx: f32, cy: f32, r: f32, argb: u32) {
    let w = (r * 2.0).round();
    let h = (r * 1.45).round();
    let box_r = RectF::new((cx - w * 0.5).round(), (cy - h * 0.5).round(), w, h);
    let t = (r * 0.2).max(1.5).round();
    // Outer frame via 4 edges.
    canvas.fill_rect(RectF::new(box_r.x, box_r.y, box_r.width, t), argb);
    canvas.fill_rect(
        RectF::new(box_r.x, box_r.bottom() - t, box_r.width, t),
        argb,
    );
    canvas.fill_rect(RectF::new(box_r.x, box_r.y, t, box_r.height), argb);
    canvas.fill_rect(
        RectF::new(box_r.right() - t, box_r.y, t, box_r.height),
        argb,
    );
    // Two subtitle caption lines inside.
    let inner_x = box_r.x + (t * 1.6).round();
    let inner_w = (box_r.width - t * 3.2).max(3.0);
    canvas.fill_rect(
        RectF::new(inner_x, box_r.bottom() - t * 3.2, inner_w * 0.65, t),
        argb,
    );
    canvas.fill_rect(
        RectF::new(inner_x, box_r.bottom() - t * 2.0, inner_w, t),
        argb,
    );
}

fn draw_fullscreen_icon(canvas: &mut Canvas<'_>, cx: f32, cy: f32, r: f32, exit: bool, argb: u32) {
    let t = (r * 0.22).max(1.5).round();
    let arm = (r * 0.65).round();
    let half = (r * 0.85).round();
    let (x0, y0, x1, y1) = (cx - half, cy - half, cx + half, cy + half);
    if !exit {
        // Outward corner brackets.
        canvas.fill_rect(RectF::new(x0, y0, arm, t), argb);
        canvas.fill_rect(RectF::new(x0, y0, t, arm), argb);
        canvas.fill_rect(RectF::new(x1 - arm, y0, arm, t), argb);
        canvas.fill_rect(RectF::new(x1 - t, y0, t, arm), argb);
        canvas.fill_rect(RectF::new(x0, y1 - t, arm, t), argb);
        canvas.fill_rect(RectF::new(x0, y1 - arm, t, arm), argb);
        canvas.fill_rect(RectF::new(x1 - arm, y1 - t, arm, t), argb);
        canvas.fill_rect(RectF::new(x1 - t, y1 - arm, t, arm), argb);
    } else {
        // Inward exit-fullscreen brackets.
        let m = (r * 0.22).round();
        canvas.fill_rect(RectF::new(x0, cy - m - t, arm, t), argb);
        canvas.fill_rect(RectF::new(cx - m - t, y0, t, arm), argb);
        canvas.fill_rect(RectF::new(x1 - arm, cy - m - t, arm, t), argb);
        canvas.fill_rect(RectF::new(cx + m, y0, t, arm), argb);
        canvas.fill_rect(RectF::new(x0, cy + m, arm, t), argb);
        canvas.fill_rect(RectF::new(cx - m - t, y1 - arm, t, arm), argb);
        canvas.fill_rect(RectF::new(x1 - arm, cy + m, arm, t), argb);
        canvas.fill_rect(RectF::new(cx + m, y1 - arm, t, arm), argb);
    }
}

fn draw_playlist_icon(canvas: &mut Canvas<'_>, cx: f32, cy: f32, r: f32, argb: u32) {
    let w = (r * 1.7).round();
    let h = (r * 0.22).max(1.5).round();
    let x = (cx - w * 0.5).round();
    let gap = (r * 0.55).round();
    for dy in [-gap, 0.0, gap] {
        canvas.fill_rounded_rect(RectF::new(x, (cy + dy - h * 0.5).round(), w, h), 1.0, argb);
    }
}

fn draw_more_dots_icon(canvas: &mut Canvas<'_>, cx: f32, cy: f32, dot_r: f32, argb: u32) {
    let step = (dot_r * 3.0).round();
    canvas.fill_circle(cx - step, cy, dot_r, argb);
    canvas.fill_circle(cx, cy, dot_r, argb);
    canvas.fill_circle(cx + step, cy, dot_r, argb);
}

fn draw_repeat_icon(canvas: &mut Canvas<'_>, cx: f32, cy: f32, r: f32, one: bool, argb: u32) {
    let w = (r * 1.7).round();
    let h = (r * 1.1).round();
    let t = (r * 0.22).max(1.5).round();
    let rx = (cx - w * 0.5).round();
    let ry = (cy - h * 0.5).round();
    canvas.fill_rect(RectF::new(rx, ry, w, t), argb);
    canvas.fill_rect(RectF::new(rx, ry + h - t, w, t), argb);
    canvas.fill_rect(RectF::new(rx, ry, t, h * 0.5), argb);
    canvas.fill_rect(RectF::new(rx + w - t, ry + h * 0.5, t, h * 0.5), argb);
    if one {
        canvas.fill_circle(cx, cy, (t * 0.9).max(1.5), argb);
    }
}

fn draw_shuffle_icon(canvas: &mut Canvas<'_>, cx: f32, cy: f32, r: f32, argb: u32) {
    let stroke = (r * 0.22).max(1.5);
    let bounds = RectF::new(cx - r, cy - r * 0.75, r * 2.0, r * 1.5);
    canvas.fill_sdf(bounds, argb, |px, py| {
        let ux = px - cx;
        let uy = py - cy;
        let d1 = (ux * 0.55 - uy).abs() - stroke * 0.65;
        let d2 = (ux * 0.55 + uy).abs() - stroke * 0.65;
        d1.min(d2).max(ux.abs() - r * 0.85).max(uy.abs() - r * 0.55)
    });
}

fn draw_plus_icon(canvas: &mut Canvas<'_>, cx: f32, cy: f32, r: f32, argb: u32) {
    let t = (r * 0.28).max(1.6).round();
    let len = (r * 1.8).round();
    canvas.fill_rounded_rect(
        RectF::new((cx - len * 0.5).round(), (cy - t * 0.5).round(), len, t),
        1.0,
        argb,
    );
    canvas.fill_rounded_rect(
        RectF::new((cx - t * 0.5).round(), (cy - len * 0.5).round(), t, len),
        1.0,
        argb,
    );
}

fn draw_music_emblem(canvas: &mut Canvas<'_>, cx: f32, cy: f32, r: f32, argb: u32) {
    let stem_w = (r * 0.14).max(3.0).round();
    let head_r = (r * 0.24).max(5.0).round();
    let left_x = (cx - r * 0.42).round();
    let right_x = (cx + r * 0.42).round();
    let top_y = (cy - r * 0.65).round();
    let bot_y = (cy + r * 0.42).round();

    canvas.fill_circle(left_x, bot_y, head_r, argb);
    canvas.fill_circle(right_x, bot_y - (r * 0.12).round(), head_r, argb);
    canvas.fill_rect(
        RectF::new(
            left_x + head_r - stem_w,
            top_y + (r * 0.12).round(),
            stem_w,
            bot_y - top_y - (r * 0.12).round(),
        ),
        argb,
    );
    canvas.fill_rect(
        RectF::new(
            right_x + head_r - stem_w,
            top_y,
            stem_w,
            bot_y - top_y - (r * 0.12).round(),
        ),
        argb,
    );
    canvas.fill_rounded_rect(
        RectF::new(
            left_x + head_r - stem_w,
            top_y,
            (right_x - left_x) + stem_w,
            (stem_w * 1.6).round(),
        ),
        2.0,
        argb,
    );
}

#[cfg(test)]
mod tests {
    use media_core::parse_srt;
    use shell_core::i18n::{Language, media_strings_in};
    use shell_ports::FontSourcePort;

    use super::*;
    use crate::finder_fonts::Win32FontSource;
    use crate::media::ui::layout::LayoutInput;

    #[test]
    fn scene_renders_empty_audio_and_video_states_in_light_and_dark_themes() {
        let fonts = Win32FontSource.load_ui_fonts();
        let mut scene = MediaScene::new(&fonts);
        let strings = media_strings_in(Language::EnUs);
        let lights = Lights::default();
        let sub_style = SubtitleStyle::default();
        let tl = parse_srt("1\n00:00:01,000 --> 00:00:05,000\nHello Mako Media\n");
        let sub_content = SubtitleRenderContent::Text(tl.active_cues_at(2_000_000, 0));
        let thumb = ThumbnailImage::new(80, 45, 30_000_000, vec![0x90; 80 * 45 * 4]).unwrap();
        let playlist = vec!["Episode 01.mkv".to_string(), "Episode 02.mkv".to_string()];

        for dark in [false, true] {
            let tokens = ThemeTokens::new(dark);
            let mut pixels = vec![0u32; 800 * 500];

            // 1. Empty state.
            let empty_layout = Layout::compute(LayoutInput {
                width: 800,
                height: 500,
                dpi_scale: 1.0,
                full_screen: false,
                has_media: false,
                has_video: false,
                hud_alpha: 1.0,
                playlist_progress: 0.0,
                playlist_len: 0,
                playlist_scroll_px: 0.0,
            });
            scene.paint(
                &mut pixels,
                800,
                500,
                &empty_layout,
                &MediaView {
                    strings,
                    tokens: &tokens,
                    lights: &lights,
                    title: strings.app_title,
                    subtitle_caption: None,
                    state: &PlaybackState::Idle,
                    has_media: false,
                    has_video: false,
                    position_us: 0,
                    duration_us: None,
                    volume: Volume::FULL,
                    muted: false,
                    speed: PlaybackSpeed::NORMAL,
                    full_screen: false,
                    subtitles_active: false,
                    repeat: RepeatMode::Off,
                    shuffle: false,
                    hud_alpha: 1.0,
                    seek_knob_scale: 0.0,
                    vol_knob_scale: 0.0,
                    playlist_progress: 0.0,
                    playlist_titles: &[],
                    playlist_current: None,
                    chapters: &[],
                    hovered: Some(Control::OpenFile),
                    pressed: None,
                    focused: Some(Control::OpenFile),
                    scrub_hover_fraction: None,
                    scrub_hover_pts_us: 0,
                    scrub_chapter_title: None,
                    scrub_thumbnail: None,
                    status_banner: None,
                    audio_artist_album: None,
                    audio_codec_badge: None,
                    subtitle_style: &sub_style,
                    subtitle_content: &SubtitleRenderContent::Empty,
                },
            );
            assert!(pixels.iter().any(|&p| (p >> 24) > 200));

            // 2. Active video state with subtitles, HUD, scrub popover, and playlist drawer.
            let video_layout = Layout::compute(LayoutInput {
                width: 800,
                height: 500,
                dpi_scale: 1.0,
                full_screen: false,
                has_media: true,
                has_video: true,
                hud_alpha: 1.0,
                playlist_progress: 1.0,
                playlist_len: playlist.len(),
                playlist_scroll_px: 0.0,
            });
            scene.paint(
                &mut pixels,
                800,
                500,
                &video_layout,
                &MediaView {
                    strings,
                    tokens: &tokens,
                    lights: &lights,
                    title: "Episode 01",
                    subtitle_caption: Some("Chapter 1"),
                    state: &PlaybackState::Playing,
                    has_media: true,
                    has_video: true,
                    position_us: 30_000_000,
                    duration_us: Some(120_000_000),
                    volume: Volume::new(0.8),
                    muted: false,
                    speed: PlaybackSpeed::new(1.25),
                    full_screen: false,
                    subtitles_active: true,
                    repeat: RepeatMode::All,
                    shuffle: true,
                    hud_alpha: 1.0,
                    seek_knob_scale: 1.0,
                    vol_knob_scale: 0.0,
                    playlist_progress: 1.0,
                    playlist_titles: &playlist,
                    playlist_current: Some(0),
                    chapters: &[],
                    hovered: Some(Control::PlayPause),
                    pressed: None,
                    focused: Some(Control::SeekBar),
                    scrub_hover_fraction: Some(0.25),
                    scrub_hover_pts_us: 30_000_000,
                    scrub_chapter_title: Some("Opening"),
                    scrub_thumbnail: Some(&thumb),
                    status_banner: Some(strings.status_buffering),
                    audio_artist_album: None,
                    audio_codec_badge: None,
                    subtitle_style: &sub_style,
                    subtitle_content: &sub_content,
                },
            );
            // Center of video stage (outside HUD/banner/subtitles) remains transparent so
            // the hardware D3D11 SwapChainLayer below shines through cleanly.
            assert_eq!(pixels[200 * 800 + 100], 0);
            // HUD capsule pixels are opaque.
            let hy = video_layout.hud_capsule.center_y() as usize;
            let hx = video_layout.hud_capsule.center_x() as usize;
            assert!((pixels[hy * 800 + hx] >> 24) > 150);
        }
    }

    #[test]
    fn paint_rects_matches_full_paint_and_preserves_outside_pixels() {
        let fonts = Win32FontSource.load_ui_fonts();
        let mut scene = MediaScene::new(&fonts);
        let strings = media_strings_in(Language::EnUs);
        let lights = Lights::default();
        let tokens = ThemeTokens::new(true);
        let sub_style = SubtitleStyle::default();
        let tl = parse_srt("1\n00:00:01,000 --> 00:00:05,000\nHello Mako Media\n");
        let sub_content = SubtitleRenderContent::Text(tl.active_cues_at(2_000_000, 0));
        let w = 800usize;
        let h = 500usize;
        let sentinel = 0xDE_AD_BE_EFu32;

        // Verify both audio-only (opaque gradient + drop shadow) and video+subtitle modes.
        for has_video in [false, true] {
            let layout = Layout::compute(LayoutInput {
                width: w as u32,
                height: h as u32,
                dpi_scale: 1.0,
                full_screen: false,
                has_media: true,
                has_video,
                hud_alpha: 1.0,
                playlist_progress: 0.0,
                playlist_len: 0,
                playlist_scroll_px: 0.0,
            });
            let view = MediaView {
                strings,
                tokens: &tokens,
                lights: &lights,
                title: "Track 01",
                subtitle_caption: None,
                state: &PlaybackState::Playing,
                has_media: true,
                has_video,
                position_us: 30_000_000,
                duration_us: Some(120_000_000),
                volume: Volume::new(0.75),
                muted: false,
                speed: PlaybackSpeed::NORMAL,
                full_screen: false,
                subtitles_active: has_video,
                repeat: RepeatMode::Off,
                shuffle: false,
                hud_alpha: 1.0,
                seek_knob_scale: 0.0,
                vol_knob_scale: 0.0,
                playlist_progress: 0.0,
                playlist_titles: &[],
                playlist_current: None,
                chapters: &[],
                hovered: None,
                pressed: None,
                focused: None,
                scrub_hover_fraction: None,
                scrub_hover_pts_us: 0,
                scrub_chapter_title: None,
                scrub_thumbnail: None,
                status_banner: None,
                audio_artist_album: Some("Artist — Album"),
                audio_codec_badge: Some("AAC 48 kHz"),
                subtitle_style: &sub_style,
                subtitle_content: if has_video {
                    &sub_content
                } else {
                    &SubtitleRenderContent::Empty
                },
            };

            let mut expected = vec![0u32; w * h];
            scene.paint(&mut expected, w, h, &layout, &view);

            let dirty_f = hud_capsule_bounds(&layout);
            let x0 = (dirty_f.x.floor() as i32).clamp(0, w as i32);
            let y0 = (dirty_f.y.floor() as i32).clamp(0, h as i32);
            let x1 = (dirty_f.right().ceil() as i32).clamp(0, w as i32);
            let y1 = (dirty_f.bottom().ceil() as i32).clamp(0, h as i32);
            let dirty = ScreenRect::new(x0, y0, x1 - x0, y1 - y0);

            let mut partial = vec![sentinel; w * h];
            scene.paint_rects(&mut partial, w, h, &layout, &view, &[dirty]);

            for y in 0..h {
                for x in 0..w {
                    let inside =
                        (x as i32) >= x0 && (x as i32) < x1 && (y as i32) >= y0 && (y as i32) < y1;
                    let idx = y * w + x;
                    if inside {
                        assert_eq!(
                            partial[idx], expected[idx],
                            "pixel mismatch inside dirty rect at ({x}, {y}) has_video={has_video}"
                        );
                    } else {
                        assert_eq!(
                            partial[idx], sentinel,
                            "outside pixel modified at ({x}, {y}) has_video={has_video}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn audio_scrub_popover_renders_compact_pill_without_video_box() {
        let fonts = Win32FontSource.load_ui_fonts();
        let mut scene = MediaScene::new(&fonts);
        let strings = media_strings_in(Language::EnUs);
        let lights = Lights::default();
        let sub_style = SubtitleStyle::default();
        let w = 800usize;
        let h = 500usize;
        let layout = Layout::compute(LayoutInput {
            width: w as u32,
            height: h as u32,
            dpi_scale: 1.0,
            full_screen: false,
            has_media: true,
            has_video: false,
            hud_alpha: 1.0,
            playlist_progress: 0.0,
            playlist_len: 0,
            playlist_scroll_px: 0.0,
        });

        for dark in [false, true] {
            let tokens = ThemeTokens::new(dark);
            let mut baseline = vec![0u32; w * h];
            let mut with_hover = vec![0u32; w * h];
            let make_view = |hover: Option<f64>| MediaView {
                strings,
                tokens: &tokens,
                lights: &lights,
                title: "Track 01",
                subtitle_caption: None,
                state: &PlaybackState::Playing,
                has_media: true,
                has_video: false,
                position_us: 30_000_000,
                duration_us: Some(120_000_000),
                volume: Volume::new(0.8),
                muted: false,
                speed: PlaybackSpeed::NORMAL,
                full_screen: false,
                subtitles_active: false,
                repeat: RepeatMode::Off,
                shuffle: false,
                hud_alpha: 1.0,
                seek_knob_scale: 0.0,
                vol_knob_scale: 0.0,
                playlist_progress: 0.0,
                playlist_titles: &[],
                playlist_current: None,
                chapters: &[],
                hovered: None,
                pressed: None,
                focused: None,
                scrub_hover_fraction: hover,
                scrub_hover_pts_us: 45_000_000,
                scrub_chapter_title: None,
                scrub_thumbnail: None,
                status_banner: None,
                audio_artist_album: Some("Artist"),
                audio_codec_badge: Some("MP3 44100 Hz"),
                subtitle_style: &sub_style,
                subtitle_content: &SubtitleRenderContent::Empty,
            };

            scene.paint(&mut baseline, w, h, &layout, &make_view(None));
            scene.paint(&mut with_hover, w, h, &layout, &make_view(Some(0.4)));

            let pill = layout.scrub_popover_rect(0.4, false, 0, 0, false);
            let cx = pill.center_x() as usize;
            let cy = pill.center_y() as usize;
            // Inside the compact time pill, pixels differ from baseline.
            assert_ne!(with_hover[cy * w + cx], baseline[cy * w + cx]);

            // Above the compact pill where a 160x90 video thumbnail box would have stood, pixels
            // remain identical to the baseline audio stage (no ghost video box!).
            let ghost_y = (pill.y - 45.0).max(0.0) as usize;
            assert_eq!(with_hover[ghost_y * w + cx], baseline[ghost_y * w + cx]);
        }
    }
}
