//! Golden Gate / Apple-style renderer for Mako Space (`mako-space.exe`).
//!
//! Draws both the minimalist Launches list view and the rich Launch Detail view in
//! Light and Dark themes at any DPI scale (100%, 150%, 200%), with anti-aliased rounded
//! photo blitting and zero heap bloat in the steady-state frame path.

use std::collections::HashMap;

use mako_chrome::TrafficLightRasterCache;
use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::with_alpha;
use mako_ui::geom::{RectF, inset_rect};
use mako_ui::icons::ToolbarIconAtlas;
use mako_ui::sdf::rounded_rect_sdf;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::{CornerRadius, ThemeTokens, Typography};
use mako_ui::widgets::button::{ButtonLook, ButtonVariant, draw_button};
use mako_ui::widgets::chrome::{Lights, NavState, draw_nav_pill, draw_traffic_lights};
use mako_ui::widgets::segmented::{Segment, draw_segmented};
use mako_ui::widgets::sidebar::draw_sidebar_material;
use shell_core::i18n::{Language, SpaceStrings, fill, space_strings, ui_strings};
use shell_core::{Appearance, GlassProfile, IconBitmap};
use shell_ports::SystemFonts;
use space_core::{
    CountdownParts, Launch, LaunchFilter, LaunchStatusKind, SpaceViewRoute,
    format_countdown_compact, format_countdown_full, format_utc_datetime,
};

use super::layout::{BentoStat, Control, DetailRow, Layout, MapCardLayout, StatTone};
use super::map::{MapStyle, MapViewport, TileKey, draw_slippy_map};

pub(super) struct SpaceView<'a> {
    pub appearance: Appearance,
    pub os_dark: bool,
    pub has_glass_backdrop: bool,
    pub language: Language,
    pub lights: Lights,
    pub nav: NavState,
    pub route: &'a SpaceViewRoute,
    pub filter: LaunchFilter,
    pub search_query: &'a str,
    pub search_focused: bool,
    pub hovered: Option<&'a Control>,
    pub pressed: Option<&'a Control>,
    pub keyboard_focus: Option<&'a Control>,
    pub launches: &'a [Launch],
    pub total_count: usize,
    pub syncing: bool,
    pub sync_failed: bool,
    pub rate_limited: bool,
    pub fetched_at_unix_ms: i64,
    pub now_unix_ms: i64,
    pub tz_offset_minutes: i32,
    pub images: &'a HashMap<String, IconBitmap>,
    pub map_tiles: &'a HashMap<TileKey, IconBitmap>,
    pub map_viewport: &'a MapViewport,
    pub backdrop_luma: Option<f32>,
}

pub(super) struct Scene {
    pub text: TextEngine,
    toolbar_icons: ToolbarIconAtlas,
    traffic_cache: TrafficLightRasterCache,
}

impl Scene {
    pub(super) fn new(fonts: &SystemFonts) -> Self {
        Self {
            text: TextEngine::from_system_fonts(fonts),
            toolbar_icons: ToolbarIconAtlas::default(),
            traffic_cache: TrafficLightRasterCache::default(),
        }
    }

    pub(super) fn draw(
        &mut self,
        pixels: &mut [u32],
        width: usize,
        height: usize,
        dirty: ClipRect,
        layout: &Layout,
        view: &SpaceView<'_>,
    ) {
        let tokens = ThemeTokens::from_appearance(&view.appearance, view.os_dark);
        let glass = view.appearance.glass;
        let strings = space_strings(view.language);
        let ui = ui_strings(view.language);
        let s = layout.scale;

        let full_clip = ClipRect::from_size(width, height);
        let clip = dirty.intersect(full_clip);
        if clip.is_empty() {
            return;
        }

        let mut root = Canvas::new(pixels, width, height);
        let mut canvas = root.with_clip(clip);

        // Only fill background outside the sidebar (sidebar paints its own glass material).
        let right_bg = RectF::new(
            layout.sidebar_rect.right(),
            0.0,
            (layout.width - layout.sidebar_rect.right()).max(0.0),
            layout.height,
        );
        if canvas.is_visible(right_bg) {
            canvas.fill_rect(right_bg, tokens.background);
        }

        // 1. Translucent Golden Gate Sidebar (skipped completely on content-only repaints!)
        if canvas.is_visible(layout.sidebar_rect) {
            self.draw_sidebar(&mut canvas, layout, view, &tokens, strings, s);
        }

        // 2. Traffic Lights
        if canvas.is_visible(layout.lights_dirty_rect()) {
            draw_traffic_lights(
                &mut canvas,
                &layout.lights,
                &view.lights,
                &tokens,
                &mut self.traffic_cache,
            );
        }

        // 3. Unified Top Toolbar (skipped completely on content-only repaints!)
        if canvas.is_visible(layout.toolbar_rect) {
            self.draw_toolbar(&mut canvas, layout, view, &tokens, glass, strings, s);
        }

        // 4. Scrollable Content Area (clipped cleanly to viewport & dirty rect)
        let vp_clip = ClipRect::from_rect_f(layout.content_viewport).intersect(clip);
        if !vp_clip.is_empty() {
            let mut content = canvas.with_clip(vp_clip);
            match view.route {
                SpaceViewRoute::List => {
                    self.draw_list_content(
                        &mut content,
                        layout,
                        view,
                        &tokens,
                        glass,
                        strings,
                        &ui.months_short,
                        s,
                    );
                }
                SpaceViewRoute::Detail(_) => {
                    self.draw_detail_content(
                        &mut content,
                        layout,
                        view,
                        &tokens,
                        glass,
                        strings,
                        &ui.months_short,
                        s,
                    );
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_sidebar(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &SpaceView<'_>,
        tokens: &ThemeTokens,
        strings: &SpaceStrings,
        s: f32,
    ) {
        let sb = layout.sidebar_rect;
        let backdrop = view.has_glass_backdrop.then_some(view.backdrop_luma);
        draw_sidebar_material(canvas, sb, tokens, backdrop, s);

        // App name subtle header beside traffic lights
        let brand_x = sb.x + (82.0 * s).round();
        let brand_rect = RectF::new(
            brand_x,
            sb.y + (13.0 * s).round(),
            (sb.right() - brand_x - 10.0 * s).max(1.0),
            (22.0 * s).round(),
        );
        self.text.draw_text_in_rect(
            canvas,
            strings.app_name,
            brand_rect,
            FontFace::Semibold,
            Typography::BODY * s,
            tokens.secondary,
        );

        // Primary "Launches" row
        let launches_r = layout.sidebar_launches_rect;
        let is_list = matches!(view.route, SpaceViewRoute::List);
        let launches_ctrl = Control::SidebarLaunches;
        let launches_hovered = view.hovered == Some(&launches_ctrl);
        let launches_focused = view.keyboard_focus == Some(&launches_ctrl);
        if is_list {
            canvas.fill_rounded_rect(launches_r, CornerRadius::ROW_PILL * s, tokens.blue_row);
        } else if launches_hovered {
            canvas.fill_rounded_rect(launches_r, CornerRadius::ROW_PILL * s, tokens.row_hover);
        }
        if launches_focused {
            canvas.focus_ring(
                launches_r,
                CornerRadius::ROW_PILL * s,
                with_alpha(tokens.blue, 0.75),
                s,
            );
        }
        let dot_cx = launches_r.x + (14.0 * s).round();
        let dot_cy = launches_r.y + launches_r.height * 0.5;
        canvas.fill_circle(
            dot_cx,
            dot_cy,
            (4.0 * s).round(),
            if is_list { 0xFF_FFFFFF } else { tokens.secondary },
        );

        let label_r = RectF::new(
            launches_r.x + (28.0 * s).round(),
            launches_r.y,
            (launches_r.width - 72.0 * s).max(1.0),
            launches_r.height,
        );
        self.text.draw_text_in_rect(
            canvas,
            strings.nav_launches,
            label_r,
            if is_list { FontFace::Semibold } else { FontFace::Regular },
            Typography::SIDEBAR * s,
            if is_list { 0xFF_FFFFFF } else { tokens.primary },
        );
        if !view.launches.is_empty() {
            let count_str = view.launches.len().to_string();
            let count_r = RectF::new(
                launches_r.right() - (46.0 * s).round(),
                launches_r.y,
                (36.0 * s).round(),
                launches_r.height,
            );
            self.text.draw_text_right(
                canvas,
                &count_str,
                count_r,
                FontFace::Regular,
                Typography::FOOTNOTE * s,
                if is_list { 0xD8_FFFFFF } else { tokens.muted },
            );
        }

        // Providers section header
        self.text.draw_text_in_rect(
            canvas,
            strings.sidebar_providers,
            layout.sidebar_providers_header,
            FontFace::Semibold,
            Typography::FOOTNOTE * s,
            tokens.muted,
        );

        // Provider filter rows
        for item in &layout.sidebar_providers {
            let ctrl = Control::SidebarProvider(item.agency.clone());
            let hovered = view.hovered == Some(&ctrl);
            let focused = view.keyboard_focus == Some(&ctrl);
            if item.active {
                canvas.fill_rounded_rect(item.rect, CornerRadius::ROW_PILL * s, tokens.row_hover);
            } else if hovered {
                canvas.fill_rounded_rect(
                    item.rect,
                    CornerRadius::ROW_PILL * s,
                    with_alpha(tokens.primary, 0.05),
                );
            }
            if focused {
                canvas.focus_ring(
                    item.rect,
                    CornerRadius::ROW_PILL * s,
                    with_alpha(tokens.blue, 0.75),
                    s,
                );
            }
            let txt_r = RectF::new(
                item.rect.x + (10.0 * s).round(),
                item.rect.y,
                (item.rect.width - 48.0 * s).max(1.0),
                item.rect.height,
            );
            self.text.draw_text_in_rect(
                canvas,
                &item.label,
                txt_r,
                if item.active { FontFace::Semibold } else { FontFace::Regular },
                Typography::CAPTION * s,
                if item.active { tokens.primary } else { tokens.secondary },
            );
            let cnt_r = RectF::new(
                item.rect.right() - (38.0 * s).round(),
                item.rect.y,
                (28.0 * s).round(),
                item.rect.height,
            );
            self.text.draw_text_right(
                canvas,
                &item.count.to_string(),
                cnt_r,
                FontFace::Regular,
                Typography::FOOTNOTE * s,
                tokens.muted,
            );
        }

        // Bottom sync status caption
        let status_text = if view.syncing {
            if view.total_count > 0 && !view.launches.is_empty() {
                fill(
                    strings.launches_loading_progress,
                    &[&view.launches.len(), &view.total_count],
                )
            } else {
                strings.refreshing.to_string()
            }
        } else if view.rate_limited {
            fill(strings.rate_limited_notice, &[&view.launches.len()])
        } else if view.sync_failed && !view.launches.is_empty() {
            strings.offline_cache_notice.to_string()
        } else if view.fetched_at_unix_ms > 0 {
            let age_min = ((view.now_unix_ms - view.fetched_at_unix_ms).max(0)) / 60_000;
            if age_min < 1 {
                strings.updated_just_now.to_string()
            } else if age_min < 60 {
                fill(strings.updated_minutes_ago, &[&age_min])
            } else {
                fill(strings.updated_hours_ago, &[&(age_min / 60)])
            }
        } else {
            String::new()
        };
        if !status_text.is_empty() {
            self.text.draw_text_in_rect(
                canvas,
                &status_text,
                layout.sidebar_status_rect,
                FontFace::Regular,
                Typography::MICRO * s,
                tokens.muted,
            );
        }

        // Next scheduled automatic sync (1.6h interval persisted across restarts)
        if !view.syncing && view.fetched_at_unix_ms > 0 {
            let elapsed = view.now_unix_ms.saturating_sub(view.fetched_at_unix_ms);
            let remaining_min = ((super::worker::SYNC_INTERVAL_MS - elapsed).max(0) + 59_999) / 60_000;
            let next_text = if remaining_min >= 60 {
                fill(strings.next_sync_in_hm, &[&(remaining_min / 60), &(remaining_min % 60)])
            } else {
                fill(strings.next_sync_in_m, &[&remaining_min.max(1)])
            };
            self.text.draw_text_in_rect(
                canvas,
                &next_text,
                layout.sidebar_next_sync_rect,
                FontFace::Regular,
                Typography::MICRO * s,
                tokens.muted,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_toolbar(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &SpaceView<'_>,
        tokens: &ThemeTokens,
        glass: GlassProfile,
        strings: &SpaceStrings,
        s: f32,
    ) {
        draw_nav_pill(
            canvas,
            &mut self.toolbar_icons,
            layout.nav_pill,
            layout.nav_back,
            layout.nav_forward,
            view.nav,
            glass,
            tokens,
            s,
        );

        let title = match view.route {
            SpaceViewRoute::List => strings.nav_launches.to_string(),
            SpaceViewRoute::Detail(id) => view
                .launches
                .iter()
                .find(|l| l.id == *id)
                .map(|l| {
                    let (rocket, mission) = l.split_titles();
                    if mission.is_empty() {
                        rocket.to_string()
                    } else {
                        format!("{rocket} \u{00b7} {mission}")
                    }
                })
                .unwrap_or_else(|| strings.nav_launches.to_string()),
        };
        self.text.draw_text_in_rect(
            canvas,
            &title,
            layout.title_rect,
            FontFace::Semibold,
            Typography::PAGE_TITLE * s,
            tokens.primary,
        );

        if layout.filter_track.width > 0.0 {
            let labels = [
                (LaunchFilter::All, strings.filter_all),
                (LaunchFilter::Confirmed, strings.filter_confirmed),
                (LaunchFilter::Reusable, strings.filter_reusable),
            ];
            let segs: Vec<Segment<'_>> = layout
                .filter_rects
                .iter()
                .zip(labels.iter())
                .map(|((f, r), (_, label))| {
                    let ctrl = Control::Filter(*f);
                    Segment {
                        rect: *r,
                        label,
                        selected: view.filter == *f,
                        hovered: view.hovered == Some(&ctrl),
                        focused: view.keyboard_focus == Some(&ctrl),
                        dimmed: false,
                    }
                })
                .collect();
            draw_segmented(canvas, &mut self.text, layout.filter_track, &segs, tokens, s);
        }

        if layout.search_rect.width > 0.0 {
            let sr = layout.search_rect;
            let rad = (sr.height * 0.5).round();
            canvas.fill_rounded_rect(sr, rad, tokens.search);
            canvas.stroke_rounded_rect_specular(sr, rad, tokens.search_rim, tokens.search_rim_low);
            if view.search_focused || view.keyboard_focus == Some(&Control::SearchField) {
                canvas.focus_ring(sr, rad, with_alpha(tokens.blue, 0.78), s);
            }
            let text_pad_r = if layout.search_clear_rect.width > 0.0 {
                (28.0 * s).round()
            } else {
                (12.0 * s).round()
            };
            let text_r = RectF::new(
                sr.x + (12.0 * s).round(),
                sr.y,
                (sr.width - (12.0 * s).round() - text_pad_r).max(1.0),
                sr.height,
            );
            if view.search_query.is_empty() {
                self.text.draw_text_in_rect(
                    canvas,
                    strings.search_placeholder,
                    text_r,
                    FontFace::Regular,
                    Typography::CAPTION * s,
                    tokens.muted,
                );
            } else {
                self.text.draw_text_in_rect(
                    canvas,
                    view.search_query,
                    text_r,
                    FontFace::Regular,
                    Typography::CAPTION * s,
                    tokens.primary,
                );
            }

            if layout.search_clear_rect.width > 0.0 {
                let cr = layout.search_clear_rect;
                let hovered = view.hovered == Some(&Control::SearchClear);
                canvas.fill_circle(
                    cr.x + cr.width * 0.5,
                    cr.y + cr.height * 0.5,
                    (7.5 * s).round(),
                    with_alpha(tokens.secondary, if hovered { 0.35 } else { 0.2 }),
                );
                self.text.draw_text_centered(
                    canvas,
                    "\u{00d7}",
                    cr,
                    FontFace::Semibold,
                    Typography::CAPTION * s,
                    tokens.primary,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_list_content(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &SpaceView<'_>,
        tokens: &ThemeTokens,
        glass: GlassProfile,
        strings: &SpaceStrings,
        months_short: &[&str; 12],
        s: f32,
    ) {
        if layout.hero_rect.is_none() {
            let msg = if view.syncing {
                strings.empty_loading
            } else if view.sync_failed && view.launches.is_empty() {
                strings.empty_offline
            } else {
                strings.empty_no_results
            };
            let msg_rect = RectF::new(
                layout.content_viewport.x + (24.0 * s).round(),
                layout.content_viewport.y + (116.0 * s).round(),
                (layout.content_viewport.width - 48.0 * s).max(1.0),
                (32.0 * s).round(),
            );
            self.text.draw_text_centered(
                canvas,
                msg,
                msg_rect,
                FontFace::Regular,
                Typography::BODY * s,
                tokens.secondary,
            );
            if let Some(rr) = layout.retry_rect
                && !view.syncing
                && view.launches.is_empty()
            {
                let ctrl = Control::Retry;
                draw_button(
                    canvas,
                    &mut self.text,
                    rr,
                    strings.retry,
                    ButtonVariant::Primary,
                    ButtonLook {
                        hovered: view.hovered == Some(&ctrl),
                        pressed: view.pressed == Some(&ctrl),
                        focused: view.keyboard_focus == Some(&ctrl),
                        disabled: false,
                    },
                    glass,
                    tokens,
                    s,
                );
            }
            return;
        }

        // Next Launch Hero Card
        if let Some((id, idx, hr)) = &layout.hero_rect
            && canvas.is_visible(*hr)
        {
            let launch = &view.launches[*idx];
            let ctrl = Control::HeroLaunch(id.clone());
            let hovered = view.hovered == Some(&ctrl);
            let pressed = view.pressed == Some(&ctrl);
            let focused = view.keyboard_focus == Some(&ctrl);
            self.draw_hero_card(
                canvas,
                *hr,
                launch,
                view,
                tokens,
                strings,
                months_short,
                hovered,
                pressed,
                focused,
                true,
                s,
            );
        }

        // "Upcoming Launches" section header
        if let Some(hdr) = layout.list_header_rect
            && canvas.is_visible(hdr)
        {
            let total_rest = layout.rows.len();
            let header_label = format!(
                "{}  \u{00b7}  {}",
                strings.upcoming_launches,
                fill(strings.launches_count, &[&(total_rest + 1)])
            );
            self.text.draw_text_in_rect(
                canvas,
                &header_label,
                hdr,
                FontFace::Semibold,
                Typography::BODY * s,
                tokens.secondary,
            );
        }

        // Minimalist inset grouped card for all remaining launches (clipped tightly to viewport
        // so even 500+ launches never pay SDF/shadow cost off-screen).
        if let Some(card_r) = layout.list_card_rect {
            let rad = CornerRadius::CARD * s;
            let vp = layout.content_viewport;
            let vis_top = card_r.y.max(vp.y - rad * 2.0);
            let vis_bottom = card_r.bottom().min(vp.bottom() + rad * 2.0);
            if vis_bottom > vis_top {
                let vis_card = RectF::new(card_r.x, vis_top, card_r.width, vis_bottom - vis_top);
                canvas.fill_rounded_rect(vis_card, rad, tokens.card);
                canvas.stroke_rounded_rect_specular(vis_card, rad, tokens.card_rim, tokens.card_rim_low);
            }

            let total_rows = layout.rows.len();
            // Binary-search / compute the exact visible slice in O(1) instead of scanning all 500 rows.
            let row_h = (super::layout::ROW_H_DIP * s).round().max(1.0);
            let first_i = ((vp.y - card_r.y) / row_h).floor().max(0.0) as usize;
            let last_i = (((vp.bottom() - card_r.y) / row_h).ceil().max(0.0) as usize + 1).min(total_rows);

            for (i, row) in layout.rows.iter().enumerate().take(last_i).skip(first_i) {
                if !canvas.is_visible(row.rect) {
                    continue;
                }
                let launch = &view.launches[row.launch_idx];
                let ctrl = Control::LaunchRow(row.launch_id.clone());
                let hovered = view.hovered == Some(&ctrl);
                let pressed = view.pressed == Some(&ctrl);
                let focused = view.keyboard_focus == Some(&ctrl);

                if hovered || pressed {
                    let bg = if pressed {
                        tokens.control_pressed
                    } else {
                        tokens.row_hover
                    };
                    let inset = inset_rect(row.rect, (3.0 * s).round());
                    canvas.fill_rounded_rect(inset, CornerRadius::ROW_PILL * s, bg);
                }
                if focused {
                    let inset = inset_rect(row.rect, (2.0 * s).round());
                    canvas.focus_ring(
                        inset,
                        CornerRadius::ROW_PILL * s,
                        with_alpha(tokens.blue, 0.78),
                        s,
                    );
                }

                // Hairline separator between rows
                if i + 1 < total_rows {
                    canvas.fill_rect(
                        RectF::new(
                            row.thumb_rect.right() + (14.0 * s).round(),
                            row.rect.bottom() - s.round().max(1.0),
                            (row.rect.right() - row.thumb_rect.right() - 28.0 * s).max(1.0),
                            s.round().max(1.0),
                        ),
                        tokens.separator,
                    );
                }

                // Rounded square photo thumbnail
                let thumb_rad = (10.0 * s).round();
                let thumb_key = format!("thumb:{}", launch.id);
                if let Some(bmp) = view.images.get(&thumb_key) {
                    blit_rounded_bitmap(canvas, bmp, row.thumb_rect, thumb_rad);
                } else {
                    canvas.fill_rounded_gradient(
                        row.thumb_rect,
                        thumb_rad,
                        0xFF_1B2538,
                        0xFF_0D1321,
                    );
                    let (st_color, _) = status_visual(launch.status.kind, tokens, strings);
                    canvas.fill_circle(
                        row.thumb_rect.x + row.thumb_rect.width * 0.5,
                        row.thumb_rect.y + row.thumb_rect.height * 0.5,
                        (5.0 * s).round(),
                        with_alpha(st_color, 0.85),
                    );
                }

                // Text column (minimalist 2-line Apple row)
                let right_col_w = (128.0 * s).round();
                let text_x = row.thumb_rect.right() + (14.0 * s).round();
                let text_w = (row.rect.right() - right_col_w - text_x - 10.0 * s).max(40.0);
                let (rocket, mission) = launch.split_titles();
                let primary_title = if mission.is_empty() {
                    rocket.to_string()
                } else {
                    format!("{rocket}  \u{00b7}  {mission}")
                };
                let title_r = RectF::new(
                    text_x,
                    row.rect.y + (15.0 * s).round(),
                    text_w,
                    (20.0 * s).round(),
                );
                self.text.draw_text_in_rect(
                    canvas,
                    &primary_title,
                    title_r,
                    FontFace::Semibold,
                    Typography::BODY * s,
                    tokens.primary,
                );

                // Subtitle: Provider \u{00b7} Location \u{00b7} Local date
                let date_str = launch
                    .net_unix_ms
                    .map(|ms| format_utc_datetime(ms, view.tz_offset_minutes, months_short))
                    .unwrap_or_default();
                let mut sub_parts = Vec::new();
                if !launch.provider.name.is_empty() {
                    sub_parts.push(launch.provider.name.as_str());
                }
                if !launch.pad.location_name.is_empty() {
                    sub_parts.push(launch.pad.location_name.as_str());
                }
                if !date_str.is_empty() {
                    sub_parts.push(date_str.as_str());
                }
                let sub = sub_parts.join("  \u{00b7}  ");
                let sub_r = RectF::new(
                    text_x,
                    row.rect.y + (38.0 * s).round(),
                    text_w,
                    (18.0 * s).round(),
                );
                self.text.draw_text_in_rect(
                    canvas,
                    &sub,
                    sub_r,
                    FontFace::Regular,
                    Typography::FOOTNOTE * s,
                    tokens.secondary,
                );

                // Right column: Compact Countdown + Status + Disclosure chevron
                let (st_color, st_label) = status_visual(launch.status.kind, tokens, strings);
                let cd_text = launch
                    .net_unix_ms
                    .map(|ms| format_countdown_compact(view.now_unix_ms, ms))
                    .unwrap_or_else(|| st_label.to_string());
                let cd_r = RectF::new(
                    row.rect.right() - right_col_w - (24.0 * s).round(),
                    row.rect.y + (16.0 * s).round(),
                    right_col_w,
                    (20.0 * s).round(),
                );
                self.text.draw_text_right(
                    canvas,
                    &cd_text,
                    cd_r,
                    FontFace::Semibold,
                    Typography::CAPTION * s,
                    tokens.primary,
                );

                let st_r = RectF::new(
                    row.rect.right() - right_col_w - (24.0 * s).round(),
                    row.rect.y + (38.0 * s).round(),
                    right_col_w,
                    (16.0 * s).round(),
                );
                self.text.draw_text_right(
                    canvas,
                    if launch.webcast_live { strings.status_live } else { st_label },
                    st_r,
                    FontFace::Regular,
                    Typography::MICRO * s,
                    if launch.webcast_live { tokens.destructive } else { st_color },
                );

                let chev_r = RectF::new(
                    row.rect.right() - (22.0 * s).round(),
                    row.rect.y,
                    (14.0 * s).round(),
                    row.rect.height,
                );
                self.text.draw_text_centered(
                    canvas,
                    "\u{203a}",
                    chev_r,
                    FontFace::Regular,
                    17.0 * s,
                    tokens.muted,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_hero_card(
        &mut self,
        canvas: &mut Canvas<'_>,
        rect: RectF,
        launch: &Launch,
        view: &SpaceView<'_>,
        tokens: &ThemeTokens,
        strings: &SpaceStrings,
        months_short: &[&str; 12],
        hovered: bool,
        pressed: bool,
        focused: bool,
        clickable: bool,
        s: f32,
    ) {
        let rad = (16.0 * s).round();

        let hero_key = format!("hero:{}", launch.id);
        let thumb_key = format!("thumb:{}", launch.id);
        if let Some(bmp) = view.images.get(&hero_key).or_else(|| view.images.get(&thumb_key)) {
            blit_rounded_bitmap(canvas, bmp, rect, rad);
        } else {
            canvas.fill_rounded_rect(rect, rad, 0xFF_11192B);
        }

        // Fast bottom dark scrim (integer interior blend, SDF only on bottom 2 corners)
        apply_bottom_scrim(canvas, rect, rad);

        if clickable && (hovered || pressed) {
            canvas.fill_rounded_rect(
                rect,
                rad,
                with_alpha(0xFF_FFFFFF, if pressed { 0.08 } else { 0.04 }),
            );
        }
        canvas.stroke_rounded_rect_specular(rect, rad, 0x3A_FFFFFF, 0x16_FFFFFF);
        if focused {
            canvas.focus_ring(rect, rad, with_alpha(tokens.blue, 0.85), s);
        }

        let pad = (20.0 * s).round();
        let white = 0xFF_FFFFFF;
        let white_sub = 0xD8_FFFFFF;

        // Top-left status pill
        let (st_color, st_label) = status_visual(launch.status.kind, tokens, strings);
        let pill_text = if launch.webcast_live {
            strings.status_live
        } else {
            st_label
        };
        let pill_color = if launch.webcast_live {
            tokens.destructive
        } else {
            st_color
        };
        let pill_w =
            (self.text.measure_width(pill_text, FontFace::Semibold, Typography::MICRO * s)
                + 26.0 * s)
                .round();
        let pill_h = (22.0 * s).round();
        let pill_r = RectF::new(rect.x + pad, rect.y + pad, pill_w, pill_h);
        canvas.fill_rounded_rect(pill_r, pill_h * 0.5, with_alpha(0xFF_0B1018, 0.72));
        canvas.fill_circle(
            pill_r.x + (10.0 * s).round(),
            pill_r.y + pill_h * 0.5,
            (3.5 * s).round(),
            pill_color,
        );
        self.text.draw_text_in_rect(
            canvas,
            pill_text,
            RectF::new(pill_r.x + (18.0 * s).round(), pill_r.y, pill_w - 20.0 * s, pill_h),
            FontFace::Semibold,
            Typography::MICRO * s,
            white,
        );

        // Top-right "Next Launch" subtle caption in list mode
        if clickable {
            let tag_r = RectF::new(
                rect.right() - (160.0 * s).round() - pad,
                rect.y + pad,
                (160.0 * s).round(),
                pill_h,
            );
            self.text.draw_text_right(
                canvas,
                strings.next_launch,
                tag_r,
                FontFace::Semibold,
                Typography::FOOTNOTE * s,
                white_sub,
            );
        }

        // Bottom-right countdown: sleek 4-tile frosted Bento clock in Detail view,
        // or crisp single-line tabular countdown in List Hero.
        let cd_w = if clickable { (220.0 * s).round() } else { (252.0 * s).round() };
        if let Some(net_ms) = launch.net_unix_ms {
            if clickable {
                let cd = format_countdown_full(view.now_unix_ms, net_ms);
                let cd_r = RectF::new(
                    rect.right() - cd_w - pad,
                    rect.bottom() - pad - (34.0 * s).round(),
                    cd_w,
                    (34.0 * s).round(),
                );
                self.text.draw_text_right(
                    canvas,
                    &cd,
                    cd_r,
                    FontFace::Semibold,
                    21.0 * s,
                    white,
                );
            } else {
                let parts = CountdownParts::between(view.now_unix_ms, net_ms);
                let sign = if parts.future { "" } else { "+" };
                let boxes = [
                    (format!("{sign}{:02}", parts.days), strings.cd_days),
                    (format!("{:02}", parts.hours), strings.cd_hours),
                    (format!("{:02}", parts.minutes), strings.cd_minutes),
                    (format!("{:02}", parts.seconds), strings.cd_seconds),
                ];
                let gap = (6.0 * s).round();
                let bw = ((cd_w - gap * 3.0) / 4.0).floor();
                let bh = (52.0 * s).round();
                let bx0 = rect.right() - pad - (bw * 4.0 + gap * 3.0);
                let by = rect.bottom() - pad - bh;
                let tile_rad = (10.0 * s).round();
                for (idx, (val, unit)) in boxes.iter().enumerate() {
                    let br = RectF::new(bx0 + idx as f32 * (bw + gap), by, bw, bh);
                    canvas.fill_rounded_rect(br, tile_rad, with_alpha(0xFF_0A0F1A, 0.72));
                    canvas.stroke_rounded_rect_specular(br, tile_rad, 0x38_FFFFFF, 0x12_FFFFFF);
                    let val_r = RectF::new(br.x, br.y + (6.0 * s).round(), br.width, (24.0 * s).round());
                    self.text.draw_text_centered(
                        canvas,
                        val,
                        val_r,
                        FontFace::Semibold,
                        18.5 * s,
                        white,
                    );
                    let unit_r = RectF::new(br.x, br.y + (31.0 * s).round(), br.width, (14.0 * s).round());
                    self.text.draw_text_centered(
                        canvas,
                        unit,
                        unit_r,
                        FontFace::Semibold,
                        8.5 * s,
                        0xB8_FFFFFF,
                    );
                }
            }
        }

        // Bottom-left Rocket & Mission title + Provider \u{00b7} Pad \u{00b7} Date
        let left_w = (rect.width - pad * 2.0 - cd_w - 16.0 * s).max(120.0);
        let (rocket, mission) = launch.split_titles();
        let main_title = if mission.is_empty() { rocket } else { mission };
        let title_r = RectF::new(
            rect.x + pad,
            rect.bottom() - pad - (52.0 * s).round(),
            left_w,
            (28.0 * s).round(),
        );
        self.text.draw_text_in_rect(
            canvas,
            main_title,
            title_r,
            FontFace::Semibold,
            20.0 * s,
            white,
        );

        let date_s = launch
            .net_unix_ms
            .map(|ms| format_utc_datetime(ms, view.tz_offset_minutes, months_short))
            .unwrap_or_default();
        let mut meta = Vec::new();
        if !rocket.is_empty() && rocket != main_title {
            meta.push(rocket);
        }
        if !launch.provider.name.is_empty() {
            meta.push(launch.provider.name.as_str());
        }
        if !launch.pad.location_name.is_empty() {
            meta.push(launch.pad.location_name.as_str());
        }
        if !date_s.is_empty() {
            meta.push(date_s.as_str());
        }
        let meta_line = meta.join("  \u{00b7}  ");
        let meta_r = RectF::new(
            rect.x + pad,
            rect.bottom() - pad - (22.0 * s).round(),
            left_w,
            (20.0 * s).round(),
        );
        self.text.draw_text_in_rect(
            canvas,
            &meta_line,
            meta_r,
            FontFace::Regular,
            Typography::CAPTION * s,
            white_sub,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_detail_content(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &SpaceView<'_>,
        tokens: &ThemeTokens,
        glass: GlassProfile,
        strings: &SpaceStrings,
        months_short: &[&str; 12],
        s: f32,
    ) {
        let Some(detail) = &layout.detail else {
            return;
        };
        let launch = &view.launches[detail.launch_idx];

        // 1. Detail Hero Banner
        if canvas.is_visible(detail.hero_rect) {
            self.draw_hero_card(
                canvas,
                detail.hero_rect,
                launch,
                view,
                tokens,
                strings,
                months_short,
                false,
                false,
                false,
                false,
                s,
            );
        }

        // 2. Action Buttons (Watch Live, Open Map, Wikipedia)
        for act in &detail.actions {
            if !canvas.is_visible(act.rect) {
                continue;
            }
            let ctrl = Control::OpenUrl(act.url.clone());
            draw_button(
                canvas,
                &mut self.text,
                act.rect,
                &act.label,
                if act.primary {
                    ButtonVariant::Primary
                } else {
                    ButtonVariant::Secondary
                },
                ButtonLook {
                    hovered: view.hovered == Some(&ctrl),
                    pressed: view.pressed == Some(&ctrl),
                    focused: view.keyboard_focus == Some(&ctrl),
                    disabled: false,
                },
                glass,
                tokens,
                s,
            );
        }

        // 2b. 4-Column Apple Bento Stat Strip
        for stat in &detail.bento {
            if canvas.is_visible(stat.rect) {
                self.draw_bento_stat(canvas, stat, tokens, s);
            }
        }

        // 2c. Real Cartographic Launchpad Map Card
        if let Some(map) = &detail.map_card {
            if canvas.is_visible(map.header_rect) {
                self.text.draw_text_in_rect(
                    canvas,
                    strings.section_pad,
                    map.header_rect,
                    FontFace::Semibold,
                    Typography::BODY * s,
                    tokens.secondary,
                );
            }
            if canvas.is_visible(map.rect) {
                self.draw_map_card(canvas, map, view, tokens, strings, s);
            }
        }

        // 3. Inset Grouped Detail Cards
        let rad = CornerRadius::CARD * s;
        let pad_x = (16.0 * s).round();
        let line_h = (19.5 * s).round();
        let prose_pad = (14.0 * s).round();

        for sec in &detail.sections {
            if canvas.is_visible(sec.header_rect) {
                self.text.draw_text_in_rect(
                    canvas,
                    &sec.title,
                    sec.header_rect,
                    FontFace::Semibold,
                    Typography::BODY * s,
                    tokens.secondary,
                );
            }
            if !canvas.is_visible(sec.card_rect) {
                continue;
            }
            canvas.fill_rounded_rect(sec.card_rect, rad, tokens.card);
            canvas.stroke_rounded_rect_specular(sec.card_rect, rad, tokens.card_rim, tokens.card_rim_low);

            let count = sec.rows.len();
            for (i, row) in sec.rows.iter().enumerate() {
                let row_rect = match row {
                    DetailRow::Pills { rect, .. }
                    | DetailRow::MetricsGrid { rect, .. }
                    | DetailRow::Timeline { rect, .. }
                    | DetailRow::KeyValue { rect, .. }
                    | DetailRow::Prose { rect, .. }
                    | DetailRow::Link { rect, .. } => *rect,
                    DetailRow::SuccessBar(bar) => bar.rect,
                };
                if !canvas.is_visible(row_rect) {
                    continue;
                }
                if i + 1 < count {
                    canvas.fill_rect(
                        RectF::new(
                            row_rect.x + pad_x,
                            row_rect.bottom() - s.round().max(1.0),
                            (row_rect.width - pad_x * 2.0).max(1.0),
                            s.round().max(1.0),
                        ),
                        tokens.separator,
                    );
                }

                match row {
                    DetailRow::Pills { items, rect } => {
                        let mut px = rect.x + pad_x;
                        let ph = (24.0 * s).round();
                        let py = rect.y + ((rect.height - ph) * 0.5).round();
                        let gap = (8.0 * s).round();
                        for (label, tone) in items {
                            let color = tone_color(*tone, tokens);
                            let pw = (self.text.measure_width(label, FontFace::Semibold, Typography::FOOTNOTE * s)
                                + 20.0 * s)
                                .round();
                            if px + pw > rect.right() - pad_x {
                                break;
                            }
                            let pr = RectF::new(px, py, pw, ph);
                            canvas.fill_rounded_rect(pr, ph * 0.5, with_alpha(color, if tokens.dark { 0.18 } else { 0.13 }));
                            self.text.draw_text_centered(
                                canvas,
                                label,
                                pr,
                                FontFace::Semibold,
                                Typography::FOOTNOTE * s,
                                color,
                            );
                            px += pw + gap;
                        }
                    }
                    DetailRow::MetricsGrid { tiles, .. } => {
                        let tile_rad = (10.0 * s).round();
                        let tile_bg = if tokens.dark {
                            with_alpha(0xFF_FFFFFF, 0.045)
                        } else {
                            with_alpha(0xFF_000000, 0.035)
                        };
                        for tile in tiles {
                            if !canvas.is_visible(tile.rect) {
                                continue;
                            }
                            canvas.fill_rounded_rect(tile.rect, tile_rad, tile_bg);
                            let tx = tile.rect.x + (12.0 * s).round();
                            let tw = (tile.rect.width - 24.0 * s).max(20.0);
                            let lbl_r = RectF::new(tx, tile.rect.y + (9.0 * s).round(), tw, (15.0 * s).round());
                            self.text.draw_text_in_rect(
                                canvas,
                                &tile.label,
                                lbl_r,
                                FontFace::Semibold,
                                Typography::MICRO * s,
                                tokens.muted,
                            );
                            let val_r = RectF::new(tx, tile.rect.y + (28.0 * s).round(), tw, (24.0 * s).round());
                            self.text.draw_text_in_rect(
                                canvas,
                                &tile.value,
                                val_r,
                                FontFace::Semibold,
                                16.5 * s,
                                tokens.primary,
                            );
                        }
                    }
                    DetailRow::SuccessBar(bar) => {
                        let inner_x = bar.rect.x + pad_x;
                        let inner_w = (bar.rect.width - pad_x * 2.0).max(40.0);
                        let top_r = RectF::new(inner_x, bar.rect.y + (11.0 * s).round(), inner_w, (18.0 * s).round());
                        self.text.draw_text_in_rect(
                            canvas,
                            &bar.title,
                            top_r,
                            FontFace::Semibold,
                            Typography::CAPTION * s,
                            tokens.secondary,
                        );
                        let pct_color = if bar.ratio >= 0.90 {
                            tokens.success
                        } else if bar.ratio >= 0.70 {
                            tokens.warning
                        } else {
                            tokens.destructive
                        };
                        self.text.draw_text_right(
                            canvas,
                            &bar.percent_label,
                            top_r,
                            FontFace::Semibold,
                            Typography::CARD_TITLE * s,
                            pct_color,
                        );

                        let bar_h = (8.0 * s).round();
                        let bar_y = bar.rect.y + (34.0 * s).round();
                        let track_r = RectF::new(inner_x, bar_y, inner_w, bar_h);
                        let fail_bg = if bar.ratio < 0.999 {
                            with_alpha(tokens.destructive, 0.55)
                        } else {
                            tokens.track_fill
                        };
                        canvas.fill_rounded_rect(track_r, bar_h * 0.5, fail_bg);
                        let fill_w = (inner_w * bar.ratio).round().clamp(bar_h, inner_w);
                        if bar.ratio > 0.0 {
                            let fill_r = RectF::new(inner_x, bar_y, fill_w, bar_h);
                            canvas.fill_rounded_rect(fill_r, bar_h * 0.5, pct_color);
                        }

                        let sum_r = RectF::new(inner_x, bar.rect.y + (46.0 * s).round(), inner_w, (16.0 * s).round());
                        self.text.draw_text_in_rect(
                            canvas,
                            &bar.summary,
                            sum_r,
                            FontFace::Regular,
                            Typography::FOOTNOTE * s,
                            tokens.muted,
                        );
                    }
                    DetailRow::Timeline { items, .. } => {
                        let rail_x = items
                            .first()
                            .map_or(0.0, |it| it.rect.x + pad_x + (78.0 * s).round());
                        if items.len() > 1 {
                            let y_start = items.first().unwrap().rect.center_y();
                            let y_end = items.last().unwrap().rect.center_y();
                            canvas.fill_rect(
                                RectF::new(
                                    rail_x - s.round().max(1.0),
                                    y_start,
                                    (2.0 * s).round().max(1.0),
                                    (y_end - y_start).max(1.0),
                                ),
                                with_alpha(tokens.blue, 0.32),
                            );
                        }
                        for item in items {
                            if !canvas.is_visible(item.rect) {
                                continue;
                            }
                            let t_r = RectF::new(
                                item.rect.x + pad_x,
                                item.rect.y,
                                (64.0 * s).round(),
                                item.rect.height,
                            );
                            self.text.draw_text_right(
                                canvas,
                                &item.relative_time,
                                t_r,
                                FontFace::Semibold,
                                Typography::FOOTNOTE * s,
                                tokens.blue,
                            );
                            let cy = item.rect.center_y();
                            canvas.fill_circle(rail_x, cy, (5.5 * s).round(), with_alpha(tokens.blue, 0.25));
                            canvas.fill_circle(rail_x, cy, (3.0 * s).round(), tokens.blue);

                            let dx = rail_x + (14.0 * s).round();
                            let dw = (item.rect.right() - pad_x - dx).max(40.0);
                            let d_r = RectF::new(dx, item.rect.y, dw, item.rect.height);
                            self.text.draw_text_in_rect(
                                canvas,
                                &item.description,
                                d_r,
                                FontFace::Regular,
                                Typography::VALUE * s,
                                tokens.primary,
                            );
                        }
                    }
                    DetailRow::KeyValue { label, value, rect } => {
                        let key_w = (rect.width * 0.36).round().min(220.0 * s);
                        let key_r = RectF::new(rect.x + pad_x, rect.y, key_w, rect.height);
                        let val_x = key_r.right() + (12.0 * s).round();
                        let val_w = (rect.right() - pad_x - val_x).max(40.0);
                        let val_r = RectF::new(val_x, rect.y, val_w, rect.height);

                        self.text.draw_text_in_rect(
                            canvas,
                            label,
                            key_r,
                            FontFace::Regular,
                            Typography::BODY * s,
                            tokens.secondary,
                        );
                        if !value.is_empty() {
                            self.text.draw_text_right(
                                canvas,
                                value,
                                val_r,
                                FontFace::Semibold,
                                Typography::VALUE * s,
                                tokens.primary,
                            );
                        }
                    }
                    DetailRow::Prose { lines, rect } => {
                        let mut ly = rect.y + prose_pad;
                        for line in lines {
                            let lr = RectF::new(
                                rect.x + pad_x,
                                ly,
                                (rect.width - pad_x * 2.0).max(1.0),
                                line_h,
                            );
                            self.text.draw_text_in_rect(
                                canvas,
                                line,
                                lr,
                                FontFace::Regular,
                                Typography::VALUE * s,
                                tokens.primary,
                            );
                            ly += line_h;
                        }
                    }
                    DetailRow::Link {
                        title,
                        subtitle,
                        url,
                        live,
                        rect,
                    } => {
                        let ctrl = Control::OpenUrl(url.clone());
                        let hovered = view.hovered == Some(&ctrl);
                        let pressed = view.pressed == Some(&ctrl);
                        let focused = view.keyboard_focus == Some(&ctrl);
                        if hovered || pressed {
                            let inset = inset_rect(*rect, (3.0 * s).round());
                            canvas.fill_rounded_rect(
                                inset,
                                CornerRadius::ROW_PILL * s,
                                if pressed { tokens.control_pressed } else { tokens.row_hover },
                            );
                        }
                        if focused {
                            let inset = inset_rect(*rect, (2.0 * s).round());
                            canvas.focus_ring(
                                inset,
                                CornerRadius::ROW_PILL * s,
                                with_alpha(tokens.blue, 0.78),
                                s,
                            );
                        }

                        let text_w = (rect.width - pad_x * 2.0 - 70.0 * s).max(60.0);
                        let t_r = RectF::new(
                            rect.x + pad_x,
                            rect.y + (7.0 * s).round(),
                            text_w,
                            (18.0 * s).round(),
                        );
                        self.text.draw_text_in_rect(
                            canvas,
                            title,
                            t_r,
                            FontFace::Semibold,
                            Typography::BODY * s,
                            tokens.blue,
                        );
                        if !subtitle.is_empty() {
                            let s_r = RectF::new(
                                rect.x + pad_x,
                                rect.y + (26.0 * s).round(),
                                text_w,
                                (16.0 * s).round(),
                            );
                            self.text.draw_text_in_rect(
                                canvas,
                                subtitle,
                                s_r,
                                FontFace::Regular,
                                Typography::FOOTNOTE * s,
                                tokens.secondary,
                            );
                        }

                        let action_label = if *live { strings.status_live } else { strings.btn_open_link };
                        let right_r = RectF::new(
                            rect.right() - pad_x - (64.0 * s).round(),
                            rect.y,
                            (64.0 * s).round(),
                            rect.height,
                        );
                        self.text.draw_text_right(
                            canvas,
                            action_label,
                            right_r,
                            FontFace::Semibold,
                            Typography::FOOTNOTE * s,
                            if *live { tokens.destructive } else { tokens.secondary },
                        );
                    }
                }
            }
        }
    }

    fn draw_bento_stat(
        &mut self,
        canvas: &mut Canvas<'_>,
        stat: &BentoStat,
        tokens: &ThemeTokens,
        s: f32,
    ) {
        let rad = CornerRadius::CARD * s;
        canvas.fill_rounded_rect(stat.rect, rad, tokens.card);
        canvas.stroke_rounded_rect_specular(stat.rect, rad, tokens.card_rim, tokens.card_rim_low);

        let pad = (14.0 * s).round();
        let inner_w = (stat.rect.width - pad * 2.0).max(20.0);
        let accent = tone_color(stat.tone, tokens);

        let lbl_r = RectF::new(stat.rect.x + pad, stat.rect.y + (10.0 * s).round(), inner_w, (15.0 * s).round());
        self.text.draw_text_in_rect(
            canvas,
            &stat.label,
            lbl_r,
            FontFace::Semibold,
            Typography::MICRO * s,
            tokens.muted,
        );

        let val_color = match stat.tone {
            StatTone::Neutral => tokens.primary,
            _ => accent,
        };
        let val_r = RectF::new(stat.rect.x + pad, stat.rect.y + (28.0 * s).round(), inner_w, (26.0 * s).round());
        self.text.draw_text_in_rect(
            canvas,
            &stat.big_value,
            val_r,
            FontFace::Semibold,
            18.5 * s,
            val_color,
        );

        if let Some(ratio) = stat.progress {
            let bar_h = (5.0 * s).round();
            let bar_y = stat.rect.bottom() - (16.0 * s).round();
            let track_r = RectF::new(stat.rect.x + pad, bar_y, inner_w, bar_h);
            canvas.fill_rounded_rect(track_r, bar_h * 0.5, tokens.track_fill);
            let fw = (inner_w * ratio).round().clamp(bar_h, inner_w);
            if ratio > 0.0 {
                canvas.fill_rounded_rect(RectF::new(stat.rect.x + pad, bar_y, fw, bar_h), bar_h * 0.5, accent);
            }
        } else if !stat.subtitle.is_empty() {
            let sub_r = RectF::new(
                stat.rect.x + pad,
                stat.rect.bottom() - (24.0 * s).round(),
                inner_w,
                (16.0 * s).round(),
            );
            self.text.draw_text_in_rect(
                canvas,
                &stat.subtitle,
                sub_r,
                FontFace::Regular,
                Typography::FOOTNOTE * s,
                tokens.secondary,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_map_card(
        &mut self,
        canvas: &mut Canvas<'_>,
        map: &MapCardLayout,
        view: &SpaceView<'_>,
        tokens: &ThemeTokens,
        strings: &SpaceStrings,
        s: f32,
    ) {
        let rad = (16.0 * s).round();
        let bg = if tokens.dark || view.map_viewport.style != MapStyle::Standard {
            0xFF_0E1523
        } else {
            0xFF_DCE8F2
        };
        canvas.fill_rounded_rect(map.rect, rad, bg);

        let drew_tiles = draw_slippy_map(
            canvas,
            map.rect,
            rad,
            view.map_viewport,
            tokens.dark,
            s,
            view.map_tiles,
        );

        if !drew_tiles {
            let grid_c = if tokens.dark { 0x18_FFFFFF } else { 0x18_000000 };
            let step = (36.0 * s).round().max(16.0);
            let mut gx = map.rect.x + step;
            while gx < map.rect.right() - 8.0 {
                canvas.fill_rect(RectF::new(gx, map.rect.y + 8.0, 1.0, map.rect.height - 16.0), grid_c);
                gx += step;
            }
            let mut gy = map.rect.y + step;
            while gy < map.rect.bottom() - 8.0 {
                canvas.fill_rect(RectF::new(map.rect.x + 8.0, gy, map.rect.width - 16.0, 1.0), grid_c);
                gy += step;
            }
            let loading_r = RectF::new(
                map.rect.x,
                map.rect.y + (50.0 * s).round(),
                map.rect.width,
                (18.0 * s).round(),
            );
            self.text.draw_text_centered(
                canvas,
                strings.map_loading,
                loading_r,
                FontFace::Regular,
                Typography::FOOTNOTE * s,
                tokens.muted,
            );
        }

        // Exact Apple Maps glowing Launchpad Pin projected from live (center_x, center_y, zoom)
        let (pin_x, pin_y) = view.map_viewport.project(map.lat, map.lon, map.rect, s);
        if map.rect.contains(pin_x, pin_y) {
            let pin_clip = ClipRect::from_rect_f(map.rect).intersect(canvas.clip);
            let mut pin_canvas = canvas.with_clip(pin_clip);
            pin_canvas.fill_circle(pin_x, pin_y, (22.0 * s).round(), with_alpha(tokens.blue, 0.22));
            pin_canvas.fill_circle(pin_x, pin_y, (12.0 * s).round(), with_alpha(tokens.blue, 0.38));
            pin_canvas.fill_circle(pin_x, pin_y, (7.0 * s).round(), 0xFF_FFFFFF);
            pin_canvas.fill_circle(pin_x, pin_y, (4.8 * s).round(), tokens.destructive);
        }

        let map_dark_chrome = tokens.dark || view.map_viewport.style != MapStyle::Standard;
        let glass_bg = if map_dark_chrome {
            with_alpha(0xFF_12161F, 0.84)
        } else {
            with_alpha(0xFF_FFFFFF, 0.90)
        };
        let glass_hover = if map_dark_chrome {
            with_alpha(0xFF_262E3E, 0.94)
        } else {
            with_alpha(0xFF_F0F4FA, 0.96)
        };
        let glass_fg = if map_dark_chrome { 0xFF_FFFFFF } else { 0xFF_1D1D1F };
        let glass_sub = if map_dark_chrome { 0xB8_FFFFFF } else { 0xFF_6E6E73 };
        let glass_rim = if map_dark_chrome { 0x34_FFFFFF } else { 0x24_000000 };

        // Top-left frosted Map Style Switcher: Map | Satellite | Hybrid
        let st_rad = map.style_track.height * 0.5;
        canvas.fill_rounded_rect(map.style_track, st_rad, glass_bg);
        canvas.stroke_rounded_rect_specular(map.style_track, st_rad, glass_rim, 0x10_FFFFFF);
        let style_labels = [
            strings.map_style_standard,
            strings.map_style_satellite,
            strings.map_style_hybrid,
        ];
        for ((st, r), label) in map.style_rects.iter().zip(style_labels.iter()) {
            let ctrl = Control::MapStyle(*st);
            let selected = view.map_viewport.style == *st;
            let hovered = view.hovered == Some(&ctrl);
            let focused = view.keyboard_focus == Some(&ctrl);
            let r_rad = r.height * 0.5;
            if selected {
                canvas.fill_rounded_rect(*r, r_rad, tokens.blue);
            } else if hovered {
                canvas.fill_rounded_rect(*r, r_rad, with_alpha(glass_fg, 0.12));
            }
            if focused {
                canvas.focus_ring(*r, r_rad, with_alpha(tokens.blue, 0.85), s);
            }
            self.text.draw_text_centered(
                canvas,
                label,
                *r,
                if selected { FontFace::Semibold } else { FontFace::Regular },
                Typography::FOOTNOTE * s,
                if selected { 0xFF_FFFFFF } else { glass_fg },
            );
        }

        // Top-right vertical Apple Maps controls (+, -, Recenter, Expand)
        let zoom_box = RectF::new(
            map.zoom_in_rect.x,
            map.zoom_in_rect.y,
            map.zoom_in_rect.width,
            map.zoom_out_rect.bottom() - map.zoom_in_rect.y,
        );
        let tool_rad = (9.0 * s).round();
        canvas.fill_rounded_rect(zoom_box, tool_rad, glass_bg);
        canvas.stroke_rounded_rect_specular(zoom_box, tool_rad, glass_rim, 0x10_FFFFFF);
        canvas.fill_rect(
            RectF::new(
                zoom_box.x + (5.0 * s).round(),
                map.zoom_in_rect.bottom(),
                zoom_box.width - (10.0 * s).round(),
                1.0,
            ),
            glass_rim,
        );

        let tool_buttons = [
            (Control::MapZoomIn, map.zoom_in_rect, MapIcon::Plus, false),
            (Control::MapZoomOut, map.zoom_out_rect, MapIcon::Minus, false),
            (Control::MapRecenter, map.recenter_rect, MapIcon::Recenter, true),
            (
                Control::MapExpand,
                map.expand_rect,
                if view.map_viewport.expanded {
                    MapIcon::Collapse
                } else {
                    MapIcon::Expand
                },
                true,
            ),
        ];
        for (ctrl, br, icon, standalone) in tool_buttons {
            let hovered = view.hovered == Some(&ctrl);
            let pressed = view.pressed == Some(&ctrl);
            let focused = view.keyboard_focus == Some(&ctrl);
            if standalone {
                canvas.fill_rounded_rect(
                    br,
                    tool_rad,
                    if pressed {
                        tokens.blue
                    } else if hovered {
                        glass_hover
                    } else {
                        glass_bg
                    },
                );
                canvas.stroke_rounded_rect_specular(br, tool_rad, glass_rim, 0x10_FFFFFF);
            } else if pressed || hovered {
                let inset = inset_rect(br, (2.0 * s).round());
                canvas.fill_rounded_rect(
                    inset,
                    (6.0 * s).round(),
                    if pressed {
                        tokens.blue
                    } else {
                        with_alpha(glass_fg, 0.14)
                    },
                );
            }
            if focused {
                canvas.focus_ring(br, tool_rad, with_alpha(tokens.blue, 0.85), s);
            }
            let fg = if pressed { 0xFF_FFFFFF } else { glass_fg };
            draw_map_icon(canvas, br, icon, fg, s);
        }

        // Bottom-left frosted floating location card
        let pad = (12.0 * s).round();
        let pill_w = (map.open_btn_rect.x - map.rect.x - pad * 2.0).max(160.0);
        let has_badge = !map.launches_badge.is_empty();
        let card_h = if has_badge { (72.0 * s).round() } else { (56.0 * s).round() };
        let info_r = RectF::new(
            map.rect.x + pad,
            map.rect.bottom() - pad - card_h,
            pill_w.min(430.0 * s),
            card_h,
        );
        let info_rad = (12.0 * s).round();
        canvas.fill_rounded_rect(info_r, info_rad, glass_bg);
        canvas.stroke_rounded_rect_specular(info_r, info_rad, glass_rim, 0x10_FFFFFF);

        let ix = info_r.x + (12.0 * s).round();
        let iw = (info_r.width - 24.0 * s).max(40.0);
        self.text.draw_text_in_rect(
            canvas,
            &map.pad_name,
            RectF::new(ix, info_r.y + (8.0 * s).round(), iw, (18.0 * s).round()),
            FontFace::Semibold,
            Typography::BODY * s,
            glass_fg,
        );
        let meta = if !map.site_line.is_empty() {
            format!("{}  \u{00b7}  {}", map.site_line, map.coords_line)
        } else {
            map.coords_line.clone()
        };
        self.text.draw_text_in_rect(
            canvas,
            &meta,
            RectF::new(ix, info_r.y + (28.0 * s).round(), iw, (16.0 * s).round()),
            FontFace::Regular,
            Typography::FOOTNOTE * s,
            glass_sub,
        );
        if has_badge {
            self.text.draw_text_in_rect(
                canvas,
                &map.launches_badge,
                RectF::new(ix, info_r.y + (47.0 * s).round(), iw, (16.0 * s).round()),
                FontFace::Semibold,
                Typography::MICRO * s,
                tokens.blue,
            );
        }

        // Bottom-right clickable frosted "Open Map" pill
        let ctrl = Control::OpenUrl(map.open_url.clone());
        let hovered = view.hovered == Some(&ctrl);
        let pressed = view.pressed == Some(&ctrl);
        let focused = view.keyboard_focus == Some(&ctrl);
        let btn_r = map.open_btn_rect;
        let btn_rad = btn_r.height * 0.5;
        let btn_bg = if pressed {
            tokens.blue
        } else if hovered {
            glass_hover
        } else {
            glass_bg
        };
        canvas.fill_rounded_rect(btn_r, btn_rad, btn_bg);
        canvas.stroke_rounded_rect_specular(btn_r, btn_rad, glass_rim, 0x10_FFFFFF);
        if focused {
            canvas.focus_ring(btn_r, btn_rad, with_alpha(tokens.blue, 0.8), s);
        }
        let fg = if pressed { 0xFF_FFFFFF } else { glass_fg };
        let label_r = RectF::new(
            btn_r.x + (12.0 * s).round(),
            btn_r.y,
            (btn_r.width - 28.0 * s).max(20.0),
            btn_r.height,
        );
        self.text.draw_text_in_rect(
            canvas,
            strings.btn_open_map,
            label_r,
            FontFace::Semibold,
            Typography::CAPTION * s,
            fg,
        );
        let arrow_box = RectF::new(
            btn_r.right() - (22.0 * s).round(),
            btn_r.y,
            (16.0 * s).round(),
            btn_r.height,
        );
        draw_map_icon(canvas, arrow_box, MapIcon::ExternalLink, fg, s);

        // Outer map frame specular rim
        canvas.stroke_rounded_rect_specular(map.rect, rad, tokens.card_rim, tokens.card_rim_low);
    }
}

#[derive(Clone, Copy)]
enum MapIcon {
    Plus,
    Minus,
    Recenter,
    Expand,
    Collapse,
    ExternalLink,
}

/// Draws crisp vector map toolbar icons directly on `Canvas` so no font tofu boxes ever appear.
fn draw_map_icon(canvas: &mut Canvas<'_>, rect: RectF, icon: MapIcon, color: u32, s: f32) {
    let cx = rect.center_x().round();
    let cy = rect.center_y().round();
    let t = (1.6 * s).round().max(1.0);
    let half_t = (t * 0.5).floor();
    match icon {
        MapIcon::Plus => {
            let len = (10.0 * s).round();
            let hl = (len * 0.5).floor();
            canvas.fill_rect(RectF::new(cx - hl, cy - half_t, len, t), color);
            canvas.fill_rect(RectF::new(cx - half_t, cy - hl, t, len), color);
        }
        MapIcon::Minus => {
            let len = (10.0 * s).round();
            let hl = (len * 0.5).floor();
            canvas.fill_rect(RectF::new(cx - hl, cy - half_t, len, t), color);
        }
        MapIcon::Recenter => {
            // Crisp crosshair ring (drawn as thin circle outline + 4 cardinal ticks + center dot)
            let r_out = (5.5 * s).round();
            let r_in = (r_out - t).max(1.5);
            let x0 = (cx - r_out - 1.0) as i32;
            let x1 = (cx + r_out + 1.0) as i32;
            let y0 = (cy - r_out - 1.0) as i32;
            let y1 = (cy + r_out + 1.0) as i32;
            for py in y0..=y1 {
                for px in x0..=x1 {
                    let dist = (px as f32 - cx).hypot(py as f32 - cy);
                    if dist >= r_in - 0.5 && dist <= r_out + 0.5 {
                        let cov = (r_out + 0.5 - dist).min(dist - (r_in - 0.5)).clamp(0.0, 1.0);
                        if cov > 0.05 {
                            canvas.blend_pixel(px, py, with_alpha(color, cov));
                        }
                    }
                }
            }
            let tick = (3.0 * s).round().max(2.0);
            canvas.fill_rect(RectF::new(cx - half_t, cy - r_out - tick + 1.0, t, tick), color);
            canvas.fill_rect(RectF::new(cx - half_t, cy + r_out - 1.0, t, tick), color);
            canvas.fill_rect(RectF::new(cx - r_out - tick + 1.0, cy - half_t, tick, t), color);
            canvas.fill_rect(RectF::new(cx + r_out - 1.0, cy - half_t, tick, t), color);
            canvas.fill_circle(cx, cy, (1.8 * s).max(1.2), color);
        }
        MapIcon::Expand => {
            let d = (5.0 * s).round();
            let arm = (4.5 * s).round();
            // Top-right corner bracket
            canvas.fill_rect(RectF::new(cx + d - arm, cy - d, arm, t), color);
            canvas.fill_rect(RectF::new(cx + d - t, cy - d, t, arm), color);
            // Bottom-left corner bracket
            canvas.fill_rect(RectF::new(cx - d, cy + d - t, arm, t), color);
            canvas.fill_rect(RectF::new(cx - d, cy + d - arm, t, arm), color);
            // Diagonal stroke connecting corners
            draw_diag_line(canvas, cx - d + t, cy + d - t, cx + d - t, cy - d + t, t, color);
        }
        MapIcon::Collapse => {
            let d = (5.0 * s).round();
            let arm = (4.0 * s).round();
            // Inward corner arrows pointing toward center
            canvas.fill_rect(RectF::new(cx + 1.0, cy - 1.0 - t, arm, t), color);
            canvas.fill_rect(RectF::new(cx + 1.0, cy - 1.0 - arm, t, arm), color);
            canvas.fill_rect(RectF::new(cx - 1.0 - arm, cy + 1.0, arm, t), color);
            canvas.fill_rect(RectF::new(cx - 1.0 - t, cy + 1.0, t, arm), color);
            draw_diag_line(canvas, cx + 1.0, cy - 1.0, cx + d, cy - d, t, color);
            draw_diag_line(canvas, cx - 1.0, cy + 1.0, cx - d, cy + d, t, color);
        }
        MapIcon::ExternalLink => {
            let d = (3.8 * s).round();
            let arm = (4.5 * s).round();
            canvas.fill_rect(RectF::new(cx + d - arm, cy - d, arm, t), color);
            canvas.fill_rect(RectF::new(cx + d - t, cy - d, t, arm), color);
            draw_diag_line(canvas, cx - d, cy + d, cx + d - t * 0.5, cy - d + t * 0.5, t, color);
        }
    }
}

fn draw_diag_line(canvas: &mut Canvas<'_>, x0: f32, y0: f32, x1: f32, y1: f32, thickness: f32, color: u32) {
    let steps = (x1 - x0).hypot(y1 - y0).ceil().max(1.0) as i32;
    let r = (thickness * 0.5).max(0.7);
    for i in 0..=steps {
        let frac = i as f32 / steps as f32;
        let px = x0 + (x1 - x0) * frac;
        let py = y0 + (y1 - y0) * frac;
        canvas.fill_circle(px, py, r, color);
    }
}

fn tone_color(tone: StatTone, tokens: &ThemeTokens) -> u32 {
    match tone {
        StatTone::Accent => tokens.blue,
        StatTone::Success => tokens.success,
        StatTone::Warning => tokens.warning,
        StatTone::Destructive => tokens.destructive,
        StatTone::Neutral => tokens.secondary,
    }
}

fn status_visual<'a>(
    kind: LaunchStatusKind,
    tokens: &ThemeTokens,
    strings: &'a SpaceStrings,
) -> (u32, &'a str) {
    match kind {
        LaunchStatusKind::Go => (tokens.success, strings.status_go),
        LaunchStatusKind::Tbc => (tokens.warning, strings.status_tbc),
        LaunchStatusKind::Tbd => (tokens.muted, strings.status_tbd),
        LaunchStatusKind::InFlight => (tokens.destructive, strings.status_in_flight),
        LaunchStatusKind::Success => (tokens.success, strings.status_success),
        LaunchStatusKind::Failure => (tokens.destructive, strings.status_failure),
        LaunchStatusKind::Hold => (tokens.warning, strings.status_hold),
        LaunchStatusKind::PartialFailure => (tokens.warning, strings.status_partial_failure),
        LaunchStatusKind::Deployed => (tokens.success, strings.status_deployed),
        LaunchStatusKind::Unknown => (tokens.muted, strings.status_tbd),
    }
}

/// Fast Apple TV-style dark bottom gradient scrim for hero banners.
/// Uses pure integer darkening on interior rows and only evaluates SDF on the bottom 2 corners.
fn apply_bottom_scrim(canvas: &mut Canvas<'_>, rect: RectF, radius: f32) {
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return;
    }
    let start_y = rect.y + rect.height * 0.30;
    let x0 = (rect.x.floor() as i32).max(canvas.clip.x0);
    let y0 = (start_y.floor() as i32).max(canvas.clip.y0);
    let x1 = (rect.right().ceil() as i32).min(canvas.clip.x1);
    let y1 = (rect.bottom().ceil() as i32).min(canvas.clip.y1);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let r = radius.min(rect.width * 0.5).min(rect.height * 0.5).max(0.0);
    let inner_x0 = rect.x + r;
    let inner_x1 = rect.right() - r;
    let bottom_corner_y = rect.bottom() - r;
    let span = (rect.bottom() - start_y).max(1.0);

    for py in y0..y1 {
        let fy = py as f32 + 0.5;
        let t = ((fy - start_y) / span).clamp(0.0, 1.0);
        // Smooth ease-in darkness from 0% to ~84% black at the bottom edge.
        let alpha_f = t * t * 0.84;
        let inv_256 = ((1.0 - alpha_f) * 256.0).round() as u32;
        let add_b = (alpha_f * 14.0).round() as u32;
        let add_g = (alpha_f * 10.0).round() as u32;
        let add_r = (alpha_f * 8.0).round() as u32;
        let in_bottom_corner = fy > bottom_corner_y;
        let row_off = (py as usize) * canvas.width;

        for px in x0..x1 {
            let fx = px as f32 + 0.5;
            if in_bottom_corner && (fx < inner_x0 || fx > inner_x1) {
                let (d, _, _) = rounded_rect_sdf(fx, fy, rect, r);
                if d >= 0.5 {
                    continue;
                }
            }
            let idx = row_off + px as usize;
            let dst = canvas.pixels[idx];
            let a = (dst >> 24) & 0xFF;
            let dr = ((((dst >> 16) & 0xFF) * inv_256) >> 8) + add_r;
            let dg = ((((dst >> 8) & 0xFF) * inv_256) >> 8) + add_g;
            let db = (((dst & 0xFF) * inv_256) >> 8) + add_b;
            canvas.pixels[idx] = (a << 24) | (dr.min(255) << 16) | (dg.min(255) << 8) | db.min(255);
        }
    }
}

/// Blits a PBGRA `IconBitmap` into `dst` clipped cleanly to an anti-aliased rounded rectangle.
/// Fast path: interior rows/columns skip SDF completely; SDF only runs in the 4 corner boxes.
fn blit_rounded_bitmap(canvas: &mut Canvas<'_>, bmp: &IconBitmap, dst: RectF, radius: f32) {
    if bmp.width == 0 || bmp.height == 0 || dst.width <= 0.0 || dst.height <= 0.0 {
        return;
    }
    let x0 = (dst.x.floor() as i32).max(canvas.clip.x0);
    let y0 = (dst.y.floor() as i32).max(canvas.clip.y0);
    let x1 = (dst.right().ceil() as i32).min(canvas.clip.x1);
    let y1 = (dst.bottom().ceil() as i32).min(canvas.clip.y1);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let hx = dst.width * 0.5;
    let hy = dst.height * 0.5;
    let r = radius.min(hx).min(hy).max(0.0);
    let bw = bmp.width as usize;
    let bh = bmp.height as usize;
    let inv_w = (bw as f32) / dst.width;
    let inv_h = (bh as f32) / dst.height;

    let inner_x0 = dst.x + r;
    let inner_x1 = dst.right() - r;
    let inner_y0 = dst.y + r;
    let inner_y1 = dst.bottom() - r;

    for py in y0..y1 {
        let fy = py as f32 + 0.5;
        let sy = (((fy - dst.y) * inv_h) as usize).min(bh - 1);
        let src_row = sy * bw;
        let in_y_corner = fy < inner_y0 || fy > inner_y1;
        let dst_row = (py as usize) * canvas.width;

        for px in x0..x1 {
            let fx = px as f32 + 0.5;
            let sx = (((fx - dst.x) * inv_w) as usize).min(bw - 1);
            let src_px = bmp.bgra_premul[src_row + sx];

            if !in_y_corner || (fx >= inner_x0 && fx <= inner_x1) {
                // Pure interior fast path: opaque pixels copy straight into the framebuffer!
                if (src_px >> 24) == 255 {
                    canvas.pixels[dst_row + px as usize] = src_px;
                } else {
                    canvas.blend_pixel(px, py, src_px);
                }
                continue;
            }

            let (d, _, _) = rounded_rect_sdf(fx, fy, dst, r);
            if d >= 0.5 {
                continue;
            }
            let cov = (0.5 - d).clamp(0.0, 1.0);
            if cov >= 0.999 && (src_px >> 24) == 255 {
                canvas.pixels[dst_row + px as usize] = src_px;
                continue;
            }
            let a = (src_px >> 24) & 0xFF;
            let r_ch = (src_px >> 16) & 0xFF;
            let g = (src_px >> 8) & 0xFF;
            let b = src_px & 0xFF;
            let alpha = ((a as f32 * cov).round() as u32).min(255);
            if alpha == 0 {
                continue;
            }
            let pr = ((r_ch as f32 * cov).round() as u32).min(255);
            let pg = ((g as f32 * cov).round() as u32).min(255);
            let pb = ((b as f32 * cov).round() as u32).min(255);
            canvas.blend_pixel(px, py, (alpha << 24) | (pr << 16) | (pg << 8) | pb);
        }
    }
}
