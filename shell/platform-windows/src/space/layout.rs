//! Geometry, hit-testing, and keyboard Tab order for Mako Space (`mako-space.exe`).
//!
//! All coordinates are computed in physical pixels from DIP constants scaled by `s`,
//! matching Mako's Golden Gate design system (Settings & Calendar).

use mako_chrome::{
    ChromeLayout, ChromeRect, ChromeStyle, TrafficLightMetrics, TrafficLightsLayout,
    WindowCapabilities,
};
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::widgets::chrome::NavButton;
use shell_core::active_language;
use shell_core::i18n::format::noun_in_a_sentence;
use shell_core::i18n::{SpaceStrings, fill};
use space_core::{Launch, LaunchFilter, SpaceViewRoute, format_iso_duration, format_utc_datetime};

use super::map::MapStyle;

pub(super) const SIDEBAR_W_DIP: f32 = 224.0;
pub(super) const TOOLBAR_H_DIP: f32 = 54.0;
pub(super) const HERO_H_DIP: f32 = 186.0;
pub(super) const ROW_H_DIP: f32 = 72.0;
pub(super) const DETAIL_HERO_H_DIP: f32 = 248.0;
pub(super) const DETAIL_MAP_H_DIP: f32 = 264.0;
pub(super) const DETAIL_MAP_EXPANDED_H_DIP: f32 = 440.0;

/// Every interactive target in Mako Space (hit list + keyboard Tab order).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Control {
    Nav(NavButton),
    SidebarLaunches,
    SidebarProvider(Option<String>),
    Filter(LaunchFilter),
    SearchField,
    SearchClear,
    HeroLaunch(String),
    LaunchRow(String),
    Retry,
    OpenUrl(String),
    MapStyle(MapStyle),
    MapZoomIn,
    MapZoomOut,
    MapRecenter,
    MapExpand,
}

/// One row in the sidebar's Providers filter list.
#[derive(Debug, Clone)]
pub(super) struct SidebarProviderItem {
    pub agency: Option<String>,
    pub label: String,
    pub count: usize,
    pub rect: RectF,
    pub active: bool,
}

/// One visible launch row in the minimalist list view.
#[derive(Debug, Clone)]
pub(super) struct LaunchRowLayout {
    pub launch_id: String,
    pub launch_idx: usize,
    pub rect: RectF,
    pub thumb_rect: RectF,
}

/// Accent tone for Bento highlight cards and progress indicators.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StatTone {
    Accent,
    Success,
    Warning,
    Destructive,
    Neutral,
}

/// One of the 4 Apple Bento highlight cards below the detail hero.
#[derive(Debug, Clone)]
pub(super) struct BentoStat {
    pub label: String,
    pub big_value: String,
    pub subtitle: String,
    pub progress: Option<f32>,
    pub tone: StatTone,
    pub rect: RectF,
}

/// Real cartographic Launchpad Map card with interactive pan/zoom, style pills, and recenter.
#[derive(Debug, Clone)]
pub(super) struct MapCardLayout {
    pub header_rect: RectF,
    pub rect: RectF,
    pub lat: f64,
    pub lon: f64,
    pub pad_name: String,
    pub site_line: String,
    pub coords_line: String,
    pub launches_badge: String,
    pub open_url: String,
    pub open_btn_rect: RectF,
    pub style_track: RectF,
    pub style_rects: [(MapStyle, RectF); 3],
    pub zoom_in_rect: RectF,
    pub zoom_out_rect: RectF,
    pub recenter_rect: RectF,
    pub expand_rect: RectF,
}

/// One metric tile inside a 3x2 Rocket Specs Bento grid.
#[derive(Debug, Clone)]
pub(super) struct MetricTile {
    pub label: String,
    pub value: String,
    pub rect: RectF,
}

/// Visual split success-rate progress bar inside Rocket or Provider cards.
#[derive(Debug, Clone)]
pub(super) struct SuccessRateBar {
    pub title: String,
    pub percent_label: String,
    pub summary: String,
    pub ratio: f32,
    pub rect: RectF,
}

/// One milestone in the visual vertical Mission Timeline.
#[derive(Debug, Clone)]
pub(super) struct TimelineItem {
    pub relative_time: String,
    pub description: String,
    pub rect: RectF,
}

/// One key-value, prose, metric grid, success bar, pills, or timeline row inside a detail card.
#[derive(Debug, Clone)]
pub(super) enum DetailRow {
    Pills {
        items: Vec<(String, StatTone)>,
        rect: RectF,
    },
    MetricsGrid {
        tiles: Vec<MetricTile>,
        rect: RectF,
    },
    SuccessBar(SuccessRateBar),
    Timeline {
        items: Vec<TimelineItem>,
        rect: RectF,
    },
    KeyValue {
        label: String,
        value: String,
        rect: RectF,
    },
    Prose {
        lines: Vec<String>,
        rect: RectF,
    },
    Link {
        title: String,
        subtitle: String,
        url: String,
        live: bool,
        rect: RectF,
    },
}

/// One macOS inset grouped card on the launch detail page.
#[derive(Debug, Clone)]
pub(super) struct DetailSection {
    pub title: String,
    pub header_rect: RectF,
    pub card_rect: RectF,
    pub rows: Vec<DetailRow>,
}

/// Hero action button on the detail page (Watch Live, Open Map, Wikipedia).
#[derive(Debug, Clone)]
pub(super) struct ActionButton {
    pub label: String,
    pub url: String,
    pub primary: bool,
    pub rect: RectF,
}

/// Full layout of the detail page for a selected launch.
#[derive(Debug, Clone)]
pub(super) struct DetailLayout {
    pub launch_idx: usize,
    pub hero_rect: RectF,
    pub actions: Vec<ActionButton>,
    pub bento: Vec<BentoStat>,
    pub map_card: Option<MapCardLayout>,
    pub sections: Vec<DetailSection>,
}

/// Complete frame geometry for Mako Space.
pub(super) struct Layout {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    pub lights: TrafficLightsLayout,
    pub sidebar_rect: RectF,
    pub sidebar_launches_rect: RectF,
    pub sidebar_providers_header: RectF,
    pub sidebar_providers: Vec<SidebarProviderItem>,
    pub sidebar_status_rect: RectF,
    pub sidebar_next_sync_rect: RectF,
    pub toolbar_rect: RectF,
    pub nav_pill: RectF,
    pub nav_back: RectF,
    pub nav_forward: RectF,
    pub title_rect: RectF,
    pub filter_track: RectF,
    pub filter_rects: [(LaunchFilter, RectF); 3],
    pub search_rect: RectF,
    pub search_clear_rect: RectF,
    pub content_viewport: RectF,
    pub max_scroll: f32,
    pub hero_rect: Option<(String, usize, RectF)>,
    pub list_header_rect: Option<RectF>,
    pub list_card_rect: Option<RectF>,
    pub rows: Vec<LaunchRowLayout>,
    pub retry_rect: Option<RectF>,
    pub detail: Option<DetailLayout>,
    /// Ordered list of focusable controls for Tab / Shift+Tab navigation.
    pub controls: Vec<(Control, RectF)>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_layout(
    width: u32,
    height: u32,
    scale: f32,
    route: &SpaceViewRoute,
    launches: &[Launch],
    filtered_indices: &[usize],
    top_providers: &[(String, usize)],
    active_provider: Option<&str>,
    has_search_query: bool,
    map_expanded: bool,
    scroll_y: f32,
    tz_offset_minutes: i32,
    months_short: &[&str; 12],
    strings: &SpaceStrings,
    text: &mut TextEngine,
) -> Layout {
    let w = width as f32;
    let h = height as f32;
    let s = scale.max(1.0);

    // Edge-to-edge translucent Golden Gate sidebar column.
    let sb_w = (SIDEBAR_W_DIP * s).round().min((w * 0.32).round());
    let sidebar_rect = RectF::new(0.0, 0.0, sb_w, h.max(1.0));

    let chrome = ChromeLayout::compute(
        w,
        h,
        s,
        ChromeStyle::SidebarIntegrated {
            sidebar_rect: ChromeRect::new(0.0, 0.0, sb_w, h.max(1.0)),
            inset_x_dip: 16.0,
            inset_y_dip: 18.0,
            titlebar_rect: ChromeRect::new(sb_w, 0.0, (w - sb_w).max(0.0), (TOOLBAR_H_DIP * s).round()),
        },
        WindowCapabilities::STANDARD,
        false,
        TrafficLightMetrics::MACOS_STANDARD,
    );
    let lights = chrome.traffic_lights;

    let pad_x = (12.0 * s).round();
    let row_w = (sidebar_rect.width - pad_x * 2.0).max(1.0);
    let mut sy = sidebar_rect.y + (52.0 * s).round();

    let sidebar_launches_rect = RectF::new(sidebar_rect.x + pad_x, sy, row_w, (32.0 * s).round());
    sy += (46.0 * s).round();

    let sidebar_providers_header = RectF::new(sidebar_rect.x + pad_x + (8.0 * s).round(), sy, row_w, (18.0 * s).round());
    sy += (22.0 * s).round();

    let mut sidebar_providers = Vec::new();
    let all_active = active_provider.is_none();
    sidebar_providers.push(SidebarProviderItem {
        agency: None,
        label: strings.sidebar_all_providers.to_string(),
        count: launches.len(),
        rect: RectF::new(sidebar_rect.x + pad_x, sy, row_w, (28.0 * s).round()),
        active: all_active,
    });
    sy += (30.0 * s).round();

    let footer_reserve = (58.0 * s).round();
    for (name, count) in top_providers {
        if sy + (28.0 * s).round() > sidebar_rect.bottom() - footer_reserve {
            break;
        }
        let active = active_provider.is_some_and(|a| a.eq_ignore_ascii_case(name));
        sidebar_providers.push(SidebarProviderItem {
            agency: Some(name.clone()),
            label: name.clone(),
            count: *count,
            rect: RectF::new(sidebar_rect.x + pad_x, sy, row_w, (28.0 * s).round()),
            active,
        });
        sy += (30.0 * s).round();
    }

    let sidebar_next_sync_rect = RectF::new(
        sidebar_rect.x + pad_x + (6.0 * s).round(),
        sidebar_rect.bottom() - pad_x - (16.0 * s).round(),
        row_w - (12.0 * s).round(),
        (16.0 * s).round(),
    );
    let sidebar_status_rect = RectF::new(
        sidebar_rect.x + pad_x + (6.0 * s).round(),
        sidebar_next_sync_rect.y - (18.0 * s).round(),
        row_w - (12.0 * s).round(),
        (16.0 * s).round(),
    );

    // Right main pane + unified toolbar.
    let main_x = sidebar_rect.right() + (12.0 * s).round();
    let main_w = (w - main_x - (16.0 * s).round()).max(1.0);
    let tb_h = (TOOLBAR_H_DIP * s).round();
    let toolbar_rect = RectF::new(main_x, (8.0 * s).round(), main_w, tb_h);

    let nav_w = (68.0 * s).round();
    let nav_h = (32.0 * s).round();
    let nav_y = toolbar_rect.y + ((tb_h - nav_h) * 0.5).round();
    let nav_pill = RectF::new(main_x, nav_y, nav_w, nav_h);
    let nav_back = RectF::new(nav_pill.x, nav_pill.y, (nav_w * 0.5).round(), nav_h);
    let nav_forward = RectF::new(nav_back.right(), nav_pill.y, nav_pill.right() - nav_back.right(), nav_h);

    let is_list = matches!(route, SpaceViewRoute::List);

    // Search capsule on the right of the toolbar (List view).
    let search_w = if is_list {
        (210.0 * s).round().min((main_w * 0.34).round())
    } else {
        0.0
    };
    let search_h = (30.0 * s).round();
    let search_y = toolbar_rect.y + ((tb_h - search_h) * 0.5).round();
    let search_rect = RectF::new(
        toolbar_rect.right() - search_w,
        search_y,
        search_w,
        search_h,
    );
    let clear_sz = (20.0 * s).round();
    let search_clear_rect = if is_list && has_search_query {
        RectF::new(
            search_rect.right() - clear_sz - (6.0 * s).round(),
            search_rect.y + ((search_h - clear_sz) * 0.5).round(),
            clear_sz,
            clear_sz,
        )
    } else {
        RectF::new(0.0, 0.0, 0.0, 0.0)
    };

    // Segmented filter control beside search (List view).
    let seg_w = if is_list && main_w > (520.0 * s) {
        (232.0 * s).round()
    } else {
        0.0
    };
    let seg_h = (28.0 * s).round();
    let seg_y = toolbar_rect.y + ((tb_h - seg_h) * 0.5).round();
    let filter_track = if seg_w > 0.0 {
        RectF::new(search_rect.x - (12.0 * s).round() - seg_w, seg_y, seg_w, seg_h)
    } else {
        RectF::new(0.0, 0.0, 0.0, 0.0)
    };
    let seg_pad = (2.0 * s).round();
    let each_w = ((filter_track.width - seg_pad * 2.0) / 3.0).max(0.0);
    let filter_rects = [
        (
            LaunchFilter::All,
            RectF::new(filter_track.x + seg_pad, filter_track.y + seg_pad, each_w, (seg_h - seg_pad * 2.0).max(0.0)),
        ),
        (
            LaunchFilter::Confirmed,
            RectF::new(filter_track.x + seg_pad + each_w, filter_track.y + seg_pad, each_w, (seg_h - seg_pad * 2.0).max(0.0)),
        ),
        (
            LaunchFilter::Reusable,
            RectF::new(filter_track.x + seg_pad + each_w * 2.0, filter_track.y + seg_pad, each_w, (seg_h - seg_pad * 2.0).max(0.0)),
        ),
    ];

    let title_right = if seg_w > 0.0 {
        filter_track.x - (12.0 * s).round()
    } else if search_w > 0.0 {
        search_rect.x - (12.0 * s).round()
    } else {
        toolbar_rect.right()
    };
    let title_x = nav_pill.right() + (14.0 * s).round();
    let title_rect = RectF::new(title_x, toolbar_rect.y, (title_right - title_x).max(1.0), tb_h);

    let content_viewport = RectF::new(
        main_x,
        toolbar_rect.bottom() + (6.0 * s).round(),
        main_w,
        (h - toolbar_rect.bottom() - (16.0 * s).round()).max(1.0),
    );

    let mut controls: Vec<(Control, RectF)> = Vec::new();
    controls.push((Control::Nav(NavButton::Back), nav_back));
    controls.push((Control::Nav(NavButton::Forward), nav_forward));
    if seg_w > 0.0 {
        for (f, r) in filter_rects {
            controls.push((Control::Filter(f), r));
        }
    }
    if is_list {
        controls.push((Control::SearchField, search_rect));
        if has_search_query {
            controls.push((Control::SearchClear, search_clear_rect));
        }
    }
    controls.push((Control::SidebarLaunches, sidebar_launches_rect));
    for item in &sidebar_providers {
        controls.push((Control::SidebarProvider(item.agency.clone()), item.rect));
    }

    let mut hero_rect = None;
    let mut list_header_rect = None;
    let mut list_card_rect = None;
    let mut rows = Vec::new();
    let mut retry_rect = None;
    let mut detail = None;
    let content_total_h: f32;

    match route {
        SpaceViewRoute::List => {
            let max_col_w = (820.0 * s).round().min(content_viewport.width);
            let col_x = content_viewport.x + ((content_viewport.width - max_col_w) * 0.5).round().max(0.0);
            let mut y = content_viewport.y + (6.0 * s).round() - scroll_y;

            if filtered_indices.is_empty() {
                let btn_w = (140.0 * s).round();
                let btn_h = (32.0 * s).round();
                let r = RectF::new(
                    col_x + ((max_col_w - btn_w) * 0.5).round(),
                    content_viewport.y + (160.0 * s).round(),
                    btn_w,
                    btn_h,
                );
                retry_rect = Some(r);
                controls.push((Control::Retry, r));
                content_total_h = (220.0 * s).round();
            } else {
                // Hero card for the very first matching launch.
                let hero_idx = filtered_indices[0];
                let hero_h = (HERO_H_DIP * s).round();
                let hr = RectF::new(col_x, y, max_col_w, hero_h);
                let hero_id = launches[hero_idx].id.clone();
                hero_rect = Some((hero_id.clone(), hero_idx, hr));
                controls.push((Control::HeroLaunch(hero_id), hr));
                y += hero_h + (22.0 * s).round();

                if filtered_indices.len() > 1 {
                    let hdr = RectF::new(col_x + (4.0 * s).round(), y, max_col_w, (22.0 * s).round());
                    list_header_rect = Some(hdr);
                    y += (26.0 * s).round();

                    let row_h = (ROW_H_DIP * s).round();
                    let list_start_y = y;
                    let thumb_sz = (48.0 * s).round();
                    let thumb_pad = (14.0 * s).round();

                    for &idx in &filtered_indices[1..] {
                        let rr = RectF::new(col_x, y, max_col_w, row_h);
                        let tr = RectF::new(
                            rr.x + thumb_pad,
                            rr.y + ((row_h - thumb_sz) * 0.5).round(),
                            thumb_sz,
                            thumb_sz,
                        );
                        let id = launches[idx].id.clone();
                        rows.push(LaunchRowLayout {
                            launch_id: id.clone(),
                            launch_idx: idx,
                            rect: rr,
                            thumb_rect: tr,
                        });
                        controls.push((Control::LaunchRow(id), rr));
                        y += row_h;
                    }
                    list_card_rect = Some(RectF::new(col_x, list_start_y, max_col_w, y - list_start_y));
                    y += (20.0 * s).round();
                }

                content_total_h = (y + scroll_y - content_viewport.y).max(0.0);
            }
        }
        SpaceViewRoute::Detail(id) => {
            if let Some(launch_idx) = launches.iter().position(|l| l.id == *id) {
                let launch = &launches[launch_idx];
                let max_col_w = (780.0 * s).round().min(content_viewport.width);
                let col_x = content_viewport.x + ((content_viewport.width - max_col_w) * 0.5).round().max(0.0);
                let mut y = content_viewport.y + (6.0 * s).round() - scroll_y;

                let hero_h = (DETAIL_HERO_H_DIP * s).round();
                let hr = RectF::new(col_x, y, max_col_w, hero_h);
                y += hero_h + (16.0 * s).round();

                // Primary action buttons (Watch Live / Open Webcast, Open Map, Wikipedia).
                let mut actions = Vec::new();
                let mut ax = col_x;
                let btn_h = (32.0 * s).round();
                let btn_gap = (10.0 * s).round();

                if let Some(vid) = launch.primary_webcast() {
                    let label = if vid.live || launch.webcast_live {
                        strings.btn_watch_live
                    } else {
                        strings.btn_open_webcast
                    };
                    let bw = (text.measure_width(label, FontFace::Semibold, 12.5 * s) + 32.0 * s)
                        .round()
                        .max(120.0 * s);
                    let r = RectF::new(ax, y, bw, btn_h);
                    actions.push(ActionButton {
                        label: label.to_string(),
                        url: vid.url.clone(),
                        primary: true,
                        rect: r,
                    });
                    controls.push((Control::OpenUrl(vid.url.clone()), r));
                    ax += bw + btn_gap;
                }
                if !launch.pad.map_url.is_empty() {
                    let label = strings.btn_open_map;
                    let bw = (text.measure_width(label, FontFace::Regular, 12.5 * s) + 28.0 * s)
                        .round()
                        .max(96.0 * s);
                    if ax + bw <= col_x + max_col_w {
                        let r = RectF::new(ax, y, bw, btn_h);
                        actions.push(ActionButton {
                            label: label.to_string(),
                            url: launch.pad.map_url.clone(),
                            primary: false,
                            rect: r,
                        });
                        controls.push((Control::OpenUrl(launch.pad.map_url.clone()), r));
                        ax += bw + btn_gap;
                    }
                }
                let wiki = if !launch.rocket.configuration.wiki_url.is_empty() {
                    &launch.rocket.configuration.wiki_url
                } else {
                    &launch.provider.wiki_url
                };
                if !wiki.is_empty() {
                    let label = strings.btn_open_wiki;
                    let bw = (text.measure_width(label, FontFace::Regular, 12.5 * s) + 28.0 * s)
                        .round()
                        .max(92.0 * s);
                    if ax + bw <= col_x + max_col_w {
                        let r = RectF::new(ax, y, bw, btn_h);
                        actions.push(ActionButton {
                            label: label.to_string(),
                            url: wiki.clone(),
                            primary: false,
                            rect: r,
                        });
                        controls.push((Control::OpenUrl(wiki.clone()), r));
                    }
                }
                if !actions.is_empty() {
                    y += btn_h + (18.0 * s).round();
                }

                // 4-Column Apple Bento Highlight Strip
                let bento = build_bento_strip(
                    launch,
                    col_x,
                    max_col_w,
                    &mut y,
                    s,
                    tz_offset_minutes,
                    months_short,
                    strings,
                );

                // Real Cartographic Launchpad Map Card (when coordinates exist)
                let map_card = build_map_card(
                    launch,
                    col_x,
                    max_col_w,
                    map_expanded,
                    &mut y,
                    s,
                    strings,
                    text,
                    &mut controls,
                );

                // Build every rich detail section from Launch Library 2 data.
                let sections = build_detail_sections(
                    launch,
                    col_x,
                    max_col_w,
                    &mut y,
                    s,
                    tz_offset_minutes,
                    months_short,
                    strings,
                    text,
                    &mut controls,
                );

                y += (24.0 * s).round();
                content_total_h = (y + scroll_y - content_viewport.y).max(0.0);
                detail = Some(DetailLayout {
                    launch_idx,
                    hero_rect: hr,
                    actions,
                    bento,
                    map_card,
                    sections,
                });
            } else {
                content_total_h = 0.0;
            }
        }
    }

    let max_scroll = (content_total_h - content_viewport.height).max(0.0);

    Layout {
        width: w,
        height: h,
        scale: s,
        lights,
        sidebar_rect,
        sidebar_launches_rect,
        sidebar_providers_header,
        sidebar_providers,
        sidebar_status_rect,
        sidebar_next_sync_rect,
        toolbar_rect,
        nav_pill,
        nav_back,
        nav_forward,
        title_rect,
        filter_track,
        filter_rects,
        search_rect,
        search_clear_rect,
        content_viewport,
        max_scroll,
        hero_rect,
        list_header_rect,
        list_card_rect,
        rows,
        retry_rect,
        detail,
        controls,
    }
}

impl Layout {
    /// Shifts all scrollable content rects in-place by `dy` pixels (`old_scroll - new_scroll`),
    /// avoiding any heap allocation or layout rebuild during 120 Hz scroll frames.
    pub(super) fn shift_scroll(&mut self, dy: f32) {
        if dy.abs() < f32::EPSILON {
            return;
        }
        if let Some((_, _, ref mut hr)) = self.hero_rect {
            hr.y += dy;
        }
        if let Some(ref mut hdr) = self.list_header_rect {
            hdr.y += dy;
        }
        if let Some(ref mut card) = self.list_card_rect {
            card.y += dy;
        }
        for row in &mut self.rows {
            row.rect.y += dy;
            row.thumb_rect.y += dy;
        }
        if let Some(ref mut detail) = self.detail {
            detail.hero_rect.y += dy;
            for act in &mut detail.actions {
                act.rect.y += dy;
            }
            for card in &mut detail.bento {
                card.rect.y += dy;
            }
            if let Some(ref mut map) = detail.map_card {
                map.header_rect.y += dy;
                map.rect.y += dy;
                map.open_btn_rect.y += dy;
                map.style_track.y += dy;
                for (_, r) in &mut map.style_rects {
                    r.y += dy;
                }
                map.zoom_in_rect.y += dy;
                map.zoom_out_rect.y += dy;
                map.recenter_rect.y += dy;
                map.expand_rect.y += dy;
            }
            for sec in &mut detail.sections {
                sec.header_rect.y += dy;
                sec.card_rect.y += dy;
                for row in &mut sec.rows {
                    match row {
                        DetailRow::Pills { rect, .. }
                        | DetailRow::KeyValue { rect, .. }
                        | DetailRow::Prose { rect, .. }
                        | DetailRow::Link { rect, .. } => rect.y += dy,
                        DetailRow::SuccessBar(bar) => bar.rect.y += dy,
                        DetailRow::MetricsGrid { tiles, rect } => {
                            rect.y += dy;
                            for t in tiles {
                                t.rect.y += dy;
                            }
                        }
                        DetailRow::Timeline { items, rect } => {
                            rect.y += dy;
                            for it in items {
                                it.rect.y += dy;
                            }
                        }
                    }
                }
            }
        }
        for (ctrl, rect) in &mut self.controls {
            if matches!(
                ctrl,
                Control::HeroLaunch(_)
                    | Control::LaunchRow(_)
                    | Control::OpenUrl(_)
                    | Control::MapStyle(_)
                    | Control::MapZoomIn
                    | Control::MapZoomOut
                    | Control::MapRecenter
                    | Control::MapExpand
            ) {
                rect.y += dy;
            }
        }
    }

    pub(super) fn hit_test(&self, x: f32, y: f32) -> Option<Control> {
        // Toolbar & sidebar controls first (not clipped by content scroll viewport).
        if self.nav_back.contains(x, y) {
            return Some(Control::Nav(NavButton::Back));
        }
        if self.nav_forward.contains(x, y) {
            return Some(Control::Nav(NavButton::Forward));
        }
        for (f, r) in self.filter_rects {
            if r.width > 0.0 && r.contains(x, y) {
                return Some(Control::Filter(f));
            }
        }
        if self.search_clear_rect.width > 0.0 && self.search_clear_rect.contains(x, y) {
            return Some(Control::SearchClear);
        }
        if self.search_rect.width > 0.0 && self.search_rect.contains(x, y) {
            return Some(Control::SearchField);
        }
        if self.sidebar_launches_rect.contains(x, y) {
            return Some(Control::SidebarLaunches);
        }
        for item in &self.sidebar_providers {
            if item.rect.contains(x, y) {
                return Some(Control::SidebarProvider(item.agency.clone()));
            }
        }

        // Scrollable content viewport controls.
        if !self.content_viewport.contains(x, y) {
            return None;
        }
        if let Some(r) = self.retry_rect
            && r.contains(x, y)
        {
            return Some(Control::Retry);
        }
        if let Some((id, _, hr)) = &self.hero_rect
            && hr.contains(x, y)
        {
            return Some(Control::HeroLaunch(id.clone()));
        }
        for row in &self.rows {
            if row.rect.contains(x, y) {
                return Some(Control::LaunchRow(row.launch_id.clone()));
            }
        }
        if let Some(detail) = &self.detail {
            for act in &detail.actions {
                if act.rect.contains(x, y) {
                    return Some(Control::OpenUrl(act.url.clone()));
                }
            }
            if let Some(map) = &detail.map_card {
                for (st, r) in map.style_rects {
                    if r.contains(x, y) {
                        return Some(Control::MapStyle(st));
                    }
                }
                if map.zoom_in_rect.contains(x, y) {
                    return Some(Control::MapZoomIn);
                }
                if map.zoom_out_rect.contains(x, y) {
                    return Some(Control::MapZoomOut);
                }
                if map.recenter_rect.contains(x, y) {
                    return Some(Control::MapRecenter);
                }
                if map.expand_rect.contains(x, y) {
                    return Some(Control::MapExpand);
                }
                if !map.open_url.is_empty() && map.open_btn_rect.contains(x, y) {
                    return Some(Control::OpenUrl(map.open_url.clone()));
                }
            }
            for sec in &detail.sections {
                for row in &sec.rows {
                    if let DetailRow::Link { url, rect, .. } = row
                        && rect.contains(x, y)
                    {
                        return Some(Control::OpenUrl(url.clone()));
                    }
                }
            }
        }
        None
    }

    pub(super) fn lights_dirty_rect(&self) -> RectF {
        let pad = (8.0 * self.scale).round();
        let x0 = (self.lights.close.x - pad).max(0.0);
        let y0 = (self.lights.close.y - pad).max(0.0);
        let x1 = (self.lights.maximize.right() + pad).min(self.sidebar_rect.right());
        let y1 = (self.lights.maximize.bottom() + pad).min(self.height);
        RectF::new(x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0))
    }

    pub(super) fn is_drag_area(&self, x: f32, y: f32) -> bool {
        if self.lights_dirty_rect().contains(x, y) || self.lights.contains_group(x, y) {
            return false;
        }
        if self.hit_test(x, y).is_some() {
            return false;
        }
        y <= self.toolbar_rect.bottom()
    }
}

/// Word-wraps prose into lines fitting within `max_width` pixels.
fn wrap_text(text: &mut TextEngine, raw: &str, face: FontFace, size_px: f32, max_width: f32) -> Vec<String> {
    let mut lines = Vec::new();
    let max_w = max_width.max(40.0);
    for para in raw.lines() {
        let trimmed = para.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut current = String::new();
        for word in trimmed.split_whitespace() {
            let candidate = if current.is_empty() {
                word.to_string()
            } else {
                format!("{current} {word}")
            };
            if text.measure_width(&candidate, face, size_px) <= max_w || current.is_empty() {
                current = candidate;
            } else {
                lines.push(current);
                current = word.to_string();
            }
        }
        if !current.is_empty() {
            lines.push(current);
        }
    }
    lines
}

#[allow(clippy::too_many_arguments)]
fn build_bento_strip(
    launch: &Launch,
    col_x: f32,
    col_w: f32,
    y: &mut f32,
    s: f32,
    tz_offset_minutes: i32,
    months_short: &[&str; 12],
    strings: &SpaceStrings,
) -> Vec<BentoStat> {
    let gap = (10.0 * s).round();
    let cols = if col_w >= 620.0 * s { 4 } else { 2 };
    let card_w = ((col_w - gap * (cols - 1) as f32) / cols as f32).floor();
    let card_h = (86.0 * s).round();

    // 1. Target Orbit
    let (orbit_big, orbit_sub) = match &launch.mission {
        Some(m) if !m.orbit_abbrev.is_empty() => (m.orbit_abbrev.clone(), m.orbit_name.clone()),
        Some(m) if !m.orbit_name.is_empty() => (m.orbit_name.clone(), m.mission_type.clone()),
        _ => (strings.bento_tbd.to_string(), String::new()),
    };

    // 2. Weather Probability or NET Precision
    let (prob_label, prob_big, prob_sub, prob_bar, prob_tone) = match launch.probability {
        Some(p) if p >= 0 => {
            let tone = if p >= 70 {
                StatTone::Success
            } else if p >= 40 {
                StatTone::Warning
            } else {
                StatTone::Destructive
            };
            let sub = if !launch.weather_concerns.is_empty() {
                launch.weather_concerns.clone()
            } else {
                launch.net_precision_name.clone()
            };
            (
                strings.bento_weather.to_string(),
                format!("{p}%"),
                sub,
                Some((p as f32 / 100.0).clamp(0.0, 1.0)),
                tone,
            )
        }
        _ => (
            strings.field_precision.to_string(),
            if !launch.net_precision_abbrev.is_empty() {
                launch.net_precision_abbrev.clone()
            } else if !launch.net_precision_name.is_empty() {
                launch.net_precision_name.clone()
            } else {
                strings.bento_tbd.to_string()
            },
            launch.net_precision_name.clone(),
            None,
            StatTone::Accent,
        ),
    };

    // 3. Launch Window / Local Time
    let (win_big, win_sub) = match (launch.window_start_unix_ms, launch.window_end_unix_ms) {
        (Some(ws), Some(we)) if we > ws => {
            let start = space_core::time::format_local_hm(ws, tz_offset_minutes);
            let end = space_core::time::format_local_hm(we, tz_offset_minutes);
            let date = format_utc_datetime(ws, tz_offset_minutes, months_short);
            (format!("{start} \u{2013} {end}"), date)
        }
        _ => match launch.net_unix_ms {
            Some(net) => (
                space_core::time::format_local_hm(net, tz_offset_minutes),
                format_utc_datetime(net, tz_offset_minutes, months_short),
            ),
            None => (strings.bento_tbd.to_string(), String::new()),
        },
    };

    // 4. Vehicle / Reusability
    let rc = &launch.rocket.configuration;
    let veh_big = if !rc.name.is_empty() {
        rc.name.clone()
    } else {
        launch.split_titles().0.to_string()
    };
    let (veh_sub, veh_tone) = if launch.is_reusable() {
        let sub = if let Some(st) = launch.rocket.launcher_stages.first()
            && !st.serial_number.is_empty()
        {
            format!("{} · {}", strings.value_reusable_badge, st.serial_number)
        } else {
            strings.value_reusable_badge.to_string()
        };
        (sub, StatTone::Success)
    } else {
        (
            if !rc.manufacturer_name.is_empty() {
                rc.manufacturer_name.clone()
            } else {
                launch.provider.name.clone()
            },
            StatTone::Neutral,
        )
    };

    let raw = [
        (strings.bento_orbit.to_string(), orbit_big, orbit_sub, None, StatTone::Accent),
        (prob_label, prob_big, prob_sub, prob_bar, prob_tone),
        (strings.bento_window.to_string(), win_big, win_sub, None, StatTone::Neutral),
        (strings.bento_vehicle.to_string(), veh_big, veh_sub, None, veh_tone),
    ];

    let mut out = Vec::with_capacity(4);
    for (idx, (label, big_value, subtitle, progress, tone)) in raw.into_iter().enumerate() {
        let c = idx % cols;
        let r = idx / cols;
        let x = col_x + c as f32 * (card_w + gap);
        let cy = *y + r as f32 * (card_h + gap);
        let w = if c == cols - 1 {
            (col_x + col_w - x).max(card_w)
        } else {
            card_w
        };
        out.push(BentoStat {
            label,
            big_value,
            subtitle,
            progress,
            tone,
            rect: RectF::new(x, cy, w, card_h),
        });
    }
    let rows_used = 4usize.div_ceil(cols);
    *y += rows_used as f32 * card_h + (rows_used.saturating_sub(1)) as f32 * gap + (20.0 * s).round();
    out
}

#[allow(clippy::too_many_arguments)]
fn build_map_card(
    launch: &Launch,
    col_x: f32,
    col_w: f32,
    expanded: bool,
    y: &mut f32,
    s: f32,
    strings: &SpaceStrings,
    text: &mut TextEngine,
    controls: &mut Vec<(Control, RectF)>,
) -> Option<MapCardLayout> {
    let (lat, lon) = (launch.pad.latitude?, launch.pad.longitude?);
    if !lat.is_finite() || !lon.is_finite() {
        return None;
    }
    let header_rect = RectF::new(col_x + (6.0 * s).round(), *y, col_w, (20.0 * s).round());
    *y += (24.0 * s).round();

    let map_h = ((if expanded {
        DETAIL_MAP_EXPANDED_H_DIP
    } else {
        DETAIL_MAP_H_DIP
    }) * s)
        .round();
    let rect = RectF::new(col_x, *y, col_w, map_h);
    *y += map_h + (20.0 * s).round();

    let lat_dir = if lat >= 0.0 { "N" } else { "S" };
    let lon_dir = if lon >= 0.0 { "E" } else { "W" };
    let coords_line = format!(
        "{:.4}\u{00b0} {}, {:.4}\u{00b0} {}",
        lat.abs(),
        lat_dir,
        lon.abs(),
        lon_dir
    );
    let site_line = if !launch.pad.location_name.is_empty() && !launch.pad.country_name.is_empty()
        && !launch.pad.location_name.contains(&launch.pad.country_name)
    {
        format!("{} \u{00b7} {}", launch.pad.location_name, launch.pad.country_name)
    } else if !launch.pad.location_name.is_empty() {
        launch.pad.location_name.clone()
    } else {
        launch.pad.country_name.clone()
    };
    let launches_badge = launch
        .pad
        .total_launch_count
        .filter(|&c| c > 0)
        .map(|c| fill(strings.map_launches_from_pad, &[&c]))
        .unwrap_or_default();

    let open_url = if !launch.pad.map_url.is_empty() {
        launch.pad.map_url.clone()
    } else {
        format!("https://www.google.com/maps?q={lat:.5},{lon:.5}")
    };
    let pad = (12.0 * s).round();

    // Top-left frosted Map Style switcher: Map | Satellite | Hybrid
    let style_w = (204.0 * s).round();
    let style_h = (28.0 * s).round();
    let style_track = RectF::new(rect.x + pad, rect.y + pad, style_w, style_h);
    let sp = (2.0 * s).round();
    let sw = ((style_w - sp * 2.0) / 3.0).floor();
    let sh = (style_h - sp * 2.0).max(1.0);
    let style_rects = [
        (MapStyle::Standard, RectF::new(style_track.x + sp, style_track.y + sp, sw, sh)),
        (MapStyle::Satellite, RectF::new(style_track.x + sp + sw, style_track.y + sp, sw, sh)),
        (
            MapStyle::Hybrid,
            RectF::new(
                style_track.x + sp + sw * 2.0,
                style_track.y + sp,
                (style_track.right() - sp - (style_track.x + sp + sw * 2.0)).max(sw),
                sh,
            ),
        ),
    ];
    for (st, r) in style_rects {
        controls.push((Control::MapStyle(st), r));
    }

    // Top-right vertical Apple Maps tool cluster (+, -, Recenter, Expand)
    let tool_sz = (30.0 * s).round();
    let tool_x = rect.right() - pad - tool_sz;
    let zoom_in_rect = RectF::new(tool_x, rect.y + pad, tool_sz, tool_sz);
    let zoom_out_rect = RectF::new(tool_x, zoom_in_rect.bottom(), tool_sz, tool_sz);
    let recenter_rect = RectF::new(tool_x, zoom_out_rect.bottom() + (8.0 * s).round(), tool_sz, tool_sz);
    let expand_rect = RectF::new(tool_x, recenter_rect.bottom() + (6.0 * s).round(), tool_sz, tool_sz);
    controls.push((Control::MapZoomIn, zoom_in_rect));
    controls.push((Control::MapZoomOut, zoom_out_rect));
    controls.push((Control::MapRecenter, recenter_rect));
    controls.push((Control::MapExpand, expand_rect));

    let btn_w = (text.measure_width(strings.btn_open_map, FontFace::Semibold, 12.0 * s) + 38.0 * s)
        .round()
        .max(106.0 * s);
    let btn_h = (30.0 * s).round();
    let open_btn_rect = RectF::new(
        rect.right() - pad - btn_w,
        rect.bottom() - pad - btn_h,
        btn_w,
        btn_h,
    );
    controls.push((Control::OpenUrl(open_url.clone()), open_btn_rect));

    Some(MapCardLayout {
        header_rect,
        rect,
        lat,
        lon,
        pad_name: if !launch.pad.name.is_empty() {
            launch.pad.name.clone()
        } else {
            strings.section_pad.to_string()
        },
        site_line,
        coords_line,
        launches_badge,
        open_url,
        open_btn_rect,
        style_track,
        style_rects,
        zoom_in_rect,
        zoom_out_rect,
        recenter_rect,
        expand_rect,
    })
}

fn format_thousands(val: f64) -> String {
    let n = val.round() as i64;
    let neg = n < 0;
    let digits = n.unsigned_abs().to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push('.');
        }
        out.push(ch);
    }
    let formatted: String = out.chars().rev().collect();
    if neg {
        format!("-{formatted}")
    } else {
        formatted
    }
}

#[allow(clippy::too_many_arguments)]
fn build_detail_sections(
    launch: &Launch,
    col_x: f32,
    col_w: f32,
    y: &mut f32,
    s: f32,
    tz_offset_minutes: i32,
    months_short: &[&str; 12],
    strings: &SpaceStrings,
    text: &mut TextEngine,
    controls: &mut Vec<(Control, RectF)>,
) -> Vec<DetailSection> {
    let mut sections = Vec::new();
    let kv_h = (38.0 * s).round();
    let link_h = (50.0 * s).round();
    let prose_line_h = (19.5 * s).round();
    let prose_pad = (14.0 * s).round();
    let prose_max_w = (col_w - 32.0 * s).max(120.0);
    let section_gap = (20.0 * s).round();
    let pad_x = (16.0 * s).round();

    let push_section = |sections: &mut Vec<DetailSection>,
                        y: &mut f32,
                        title: &str,
                        items: Vec<PendingRow>,
                        controls: &mut Vec<(Control, RectF)>,
                        text: &mut TextEngine| {
        if items.is_empty() {
            return;
        }
        let header_rect = RectF::new(col_x + (6.0 * s).round(), *y, col_w, (20.0 * s).round());
        *y += (24.0 * s).round();
        let card_top = *y;
        let mut rows = Vec::with_capacity(items.len());
        for item in items {
            match item {
                PendingRow::Pills(pills) => {
                    if !pills.is_empty() {
                        let h = (44.0 * s).round();
                        let r = RectF::new(col_x, *y, col_w, h);
                        rows.push(DetailRow::Pills {
                            items: pills,
                            rect: r,
                        });
                        *y += h;
                    }
                }
                PendingRow::MetricsGrid(metrics) => {
                    if !metrics.is_empty() {
                        let cols = if col_w >= 540.0 * s { 3 } else { 2 };
                        let gap = (10.0 * s).round();
                        let tile_h = (60.0 * s).round();
                        let inner_w = (col_w - pad_x * 2.0).max(80.0);
                        let tile_w = ((inner_w - gap * (cols - 1) as f32) / cols as f32).floor();
                        let rows_n = metrics.len().div_ceil(cols);
                        let grid_top = *y + (14.0 * s).round();
                        let mut tiles = Vec::with_capacity(metrics.len());
                        for (idx, (label, value)) in metrics.into_iter().enumerate() {
                            let c = idx % cols;
                            let r = idx / cols;
                            let tx = col_x + pad_x + c as f32 * (tile_w + gap);
                            let ty = grid_top + r as f32 * (tile_h + gap);
                            let tw = if c == cols - 1 {
                                (col_x + col_w - pad_x - tx).max(tile_w)
                            } else {
                                tile_w
                            };
                            tiles.push(MetricTile {
                                label,
                                value,
                                rect: RectF::new(tx, ty, tw, tile_h),
                            });
                        }
                        let total_h = (28.0 * s).round()
                            + rows_n as f32 * tile_h
                            + rows_n.saturating_sub(1) as f32 * gap;
                        let r = RectF::new(col_x, *y, col_w, total_h);
                        rows.push(DetailRow::MetricsGrid { tiles, rect: r });
                        *y += total_h;
                    }
                }
                PendingRow::SuccessBar {
                    title,
                    percent_label,
                    summary,
                    ratio,
                } => {
                    let h = (68.0 * s).round();
                    let r = RectF::new(col_x, *y, col_w, h);
                    rows.push(DetailRow::SuccessBar(SuccessRateBar {
                        title,
                        percent_label,
                        summary,
                        ratio,
                        rect: r,
                    }));
                    *y += h;
                }
                PendingRow::Timeline(events) => {
                    if !events.is_empty() {
                        let item_h = (36.0 * s).round();
                        let top_pad = (10.0 * s).round();
                        let mut tl_items = Vec::with_capacity(events.len());
                        let mut iy = *y + top_pad;
                        for (t, desc) in events {
                            tl_items.push(TimelineItem {
                                relative_time: t,
                                description: desc,
                                rect: RectF::new(col_x, iy, col_w, item_h),
                            });
                            iy += item_h;
                        }
                        let total_h = top_pad * 2.0 + tl_items.len() as f32 * item_h;
                        let r = RectF::new(col_x, *y, col_w, total_h);
                        rows.push(DetailRow::Timeline {
                            items: tl_items,
                            rect: r,
                        });
                        *y += total_h;
                    }
                }
                PendingRow::Kv(k, v) => {
                    let r = RectF::new(col_x, *y, col_w, kv_h);
                    rows.push(DetailRow::KeyValue {
                        label: k,
                        value: v,
                        rect: r,
                    });
                    *y += kv_h;
                }
                PendingRow::Prose(body) => {
                    let lines = wrap_text(text, &body, FontFace::Regular, 12.5 * s, prose_max_w);
                    if !lines.is_empty() {
                        let h = (lines.len() as f32) * prose_line_h + prose_pad * 2.0;
                        let r = RectF::new(col_x, *y, col_w, h);
                        rows.push(DetailRow::Prose { lines, rect: r });
                        *y += h;
                    }
                }
                PendingRow::Link {
                    title,
                    subtitle,
                    url,
                    live,
                } => {
                    let r = RectF::new(col_x, *y, col_w, link_h);
                    controls.push((Control::OpenUrl(url.clone()), r));
                    rows.push(DetailRow::Link {
                        title,
                        subtitle,
                        url,
                        live,
                        rect: r,
                    });
                    *y += link_h;
                }
            }
        }
        let card_rect = RectF::new(col_x, card_top, col_w, *y - card_top);
        sections.push(DetailSection {
            title: title.to_string(),
            header_rect,
            card_rect,
            rows,
        });
        *y += section_gap;
    };

    // 1. Mission (Editorial Card: colored tag pills + spacious mission story)
    if let Some(m) = &launch.mission {
        let mut items = Vec::new();
        let mut pills = Vec::new();
        if !m.mission_type.is_empty() {
            pills.push((m.mission_type.clone(), StatTone::Accent));
        }
        if !m.orbit_name.is_empty() {
            let orb = if !m.orbit_abbrev.is_empty() {
                format!("{} ({})", m.orbit_name, m.orbit_abbrev)
            } else {
                m.orbit_name.clone()
            };
            pills.push((orb, StatTone::Success));
        }
        for p in &launch.programs {
            pills.push((p.name.clone(), StatTone::Warning));
        }
        if !pills.is_empty() {
            items.push(PendingRow::Pills(pills));
        }
        if !m.description.is_empty() {
            items.push(PendingRow::Prose(m.description.clone()));
        }
        if !m.agencies.is_empty() {
            items.push(PendingRow::Kv(
                strings.field_customers.into(),
                m.agencies.join(", "),
            ));
        }
        push_section(&mut sections, y, strings.section_mission, items, controls, text);
    }

    // 2. Rocket & Specifications (3x2 Metric Tiles + Visual Success Rate Bar + Metadata)
    let rc = &launch.rocket.configuration;
    let mut rocket_items = Vec::new();
    let mut metrics = Vec::new();
    if let Some(len) = rc.length_m {
        metrics.push((strings.field_height.into(), format!("{len:.1} m")));
    }
    if let Some(dia) = rc.diameter_m {
        metrics.push((strings.field_diameter.into(), format!("{dia:.2} m")));
    }
    if let Some(mass) = rc.launch_mass_t {
        metrics.push((strings.field_launch_mass.into(), format!("{} t", format_thousands(mass))));
    }
    if let Some(thrust) = rc.to_thrust_kn {
        metrics.push((strings.field_thrust.into(), format!("{} kN", format_thousands(thrust))));
    }
    if let Some(leo) = rc.leo_capacity_kg {
        metrics.push((strings.field_leo_capacity.into(), format!("{} kg", format_thousands(leo))));
    }
    if let Some(gto) = rc.gto_capacity_kg {
        metrics.push((strings.field_gto_capacity.into(), format!("{} kg", format_thousands(gto))));
    }
    if !metrics.is_empty() {
        rocket_items.push(PendingRow::MetricsGrid(metrics));
    }
    if let Some(total) = rc.total_launch_count
        && total > 0
    {
        let succ = rc.successful_launches.unwrap_or(0);
        let fail = rc.failed_launches.unwrap_or(0);
        let ratio = (succ as f32 / total as f32).clamp(0.0, 1.0);
        let mut summary = fill(strings.value_record_summary, &[&total, &succ, &fail]);
        if let Some(landings) = rc.successful_landings
            && landings > 0
        {
            summary.push_str(&format!(" · {landings} {}", noun_in_a_sentence(strings.field_landings_record, active_language())));
        }
        rocket_items.push(PendingRow::SuccessBar {
            title: strings.bento_success_rate.into(),
            percent_label: format!("{:.1}%", ratio * 100.0),
            summary,
            ratio,
        });
    }
    if !rc.full_name.is_empty() {
        rocket_items.push(PendingRow::Kv(strings.field_vehicle.into(), rc.full_name.clone()));
    }
    if !rc.manufacturer_name.is_empty() {
        rocket_items.push(PendingRow::Kv(
            strings.field_manufacturer.into(),
            rc.manufacturer_name.clone(),
        ));
    }
    if !rc.family.is_empty() {
        let fam = if !rc.variant.is_empty() {
            format!("{} · {}", rc.family, rc.variant)
        } else {
            rc.family.clone()
        };
        rocket_items.push(PendingRow::Kv(strings.field_family.into(), fam));
    }
    if let Some(max_s) = rc.max_stage {
        let stages = match rc.min_stage {
            Some(min_s) if min_s != max_s => format!("{min_s}–{max_s}"),
            _ => max_s.to_string(),
        };
        rocket_items.push(PendingRow::Kv(strings.field_stages.into(), stages));
    }
    if !rc.maiden_flight.is_empty() {
        rocket_items.push(PendingRow::Kv(strings.field_maiden_flight.into(), rc.maiden_flight.clone()));
    }
    if !rc.launch_cost.is_empty() {
        rocket_items.push(PendingRow::Kv(strings.field_launch_cost.into(), rc.launch_cost.clone()));
    }
    if !rc.description.is_empty() {
        rocket_items.push(PendingRow::Prose(rc.description.clone()));
    }
    push_section(&mut sections, y, strings.section_rocket, rocket_items, controls, text);

    // 3. First Stage / Booster & Recovery (Semantic Pills + Recovery Details)
    if !launch.rocket.launcher_stages.is_empty() {
        let mut booster_items = Vec::new();
        for st in &launch.rocket.launcher_stages {
            let mut pills = Vec::new();
            if !st.serial_number.is_empty() {
                pills.push((st.serial_number.clone(), StatTone::Accent));
            }
            if let Some(flt) = st.launcher_flight_number {
                pills.push((fill(strings.value_flight_number, &[&flt]), StatTone::Neutral));
            }
            if st.reused == Some(true) {
                pills.push((strings.value_reusable_badge.to_string(), StatTone::Success));
            }
            if !st.landing_type.is_empty() {
                pills.push((st.landing_type.clone(), StatTone::Warning));
            }
            if !pills.is_empty() {
                booster_items.push(PendingRow::Pills(pills));
            }
            if !st.landing_location.is_empty() {
                booster_items.push(PendingRow::Kv(
                    strings.field_landing_location.into(),
                    st.landing_location.clone(),
                ));
            }
            if !st.landing_description.is_empty() {
                booster_items.push(PendingRow::Prose(st.landing_description.clone()));
            }
        }
        push_section(&mut sections, y, strings.section_booster, booster_items, controls, text);
    }

    // 4. Spacecraft
    if let Some(sc) = &launch.rocket.spacecraft_stage {
        let mut sc_items = Vec::new();
        if !sc.spacecraft_name.is_empty() {
            sc_items.push(PendingRow::Kv(
                strings.field_spacecraft_name.into(),
                sc.spacecraft_name.clone(),
            ));
        }
        if !sc.spacecraft_serial.is_empty() {
            sc_items.push(PendingRow::Kv(
                strings.field_spacecraft_serial.into(),
                sc.spacecraft_serial.clone(),
            ));
        }
        if !sc.destination.is_empty() {
            sc_items.push(PendingRow::Kv(
                strings.field_spacecraft_destination.into(),
                sc.destination.clone(),
            ));
        }
        if sc.crew_count > 0 {
            sc_items.push(PendingRow::Kv(
                strings.field_spacecraft_crew.into(),
                fill(strings.value_crew_count, &[&sc.crew_count]),
            ));
        }
        push_section(&mut sections, y, strings.section_spacecraft, sc_items, controls, text);
    }

    // 5. Schedule & Telemetry Details
    let mut sched = Vec::new();
    if let Some(net_ms) = launch.net_unix_ms {
        sched.push(PendingRow::Kv(
            strings.field_net_local.into(),
            format_utc_datetime(net_ms, tz_offset_minutes, months_short),
        ));
    }
    if !launch.net_iso.is_empty() {
        sched.push(PendingRow::Kv(
            strings.field_net_utc.into(),
            launch.net_iso.replace('T', " "),
        ));
    }
    if !launch.holdreason.is_empty() {
        sched.push(PendingRow::Kv(strings.field_hold_reason.into(), launch.holdreason.clone()));
    }
    if !launch.failreason.is_empty() {
        sched.push(PendingRow::Kv(strings.field_fail_reason.into(), launch.failreason.clone()));
    }
    if !launch.pad_turnaround.is_empty() {
        sched.push(PendingRow::Kv(
            strings.field_pad_turnaround.into(),
            format_iso_duration(&launch.pad_turnaround),
        ));
    }
    if let Some(yr) = launch.orbital_launch_attempt_count_year {
        sched.push(PendingRow::Kv(strings.field_year_attempts.into(), format!("#{yr}")));
    }
    if !launch.pad.timezone_name.is_empty() {
        sched.push(PendingRow::Kv(strings.field_timezone.into(), launch.pad.timezone_name.clone()));
    }
    push_section(&mut sections, y, strings.section_schedule, sched, controls, text);

    // 6. Launch Service Provider (with Success Rate Bar)
    let ag = &launch.provider;
    let mut ag_items = Vec::new();
    if let Some(total) = ag.total_launch_count
        && total > 0
    {
        let succ = ag.successful_launches.unwrap_or(0);
        let fail = ag.failed_launches.unwrap_or(0);
        let ratio = (succ as f32 / total as f32).clamp(0.0, 1.0);
        ag_items.push(PendingRow::SuccessBar {
            title: if !ag.name.is_empty() {
                ag.name.clone()
            } else {
                strings.bento_success_rate.into()
            },
            percent_label: format!("{:.1}%", ratio * 100.0),
            summary: fill(strings.value_record_summary, &[&total, &succ, &fail]),
            ratio,
        });
    } else if !ag.name.is_empty() {
        ag_items.push(PendingRow::Kv(strings.field_agency_name.into(), ag.name.clone()));
    }
    if !ag.countries.is_empty() {
        ag_items.push(PendingRow::Kv(strings.field_country.into(), ag.countries.join(", ")));
    }
    if !ag.administrator.is_empty() {
        ag_items.push(PendingRow::Kv(strings.field_administrator.into(), ag.administrator.clone()));
    }
    if let Some(yr) = ag.founding_year {
        ag_items.push(PendingRow::Kv(strings.field_founded.into(), yr.to_string()));
    }
    if !ag.description.is_empty() {
        ag_items.push(PendingRow::Prose(ag.description.clone()));
    }
    push_section(&mut sections, y, strings.section_provider, ag_items, controls, text);

    // 7. Visual Vertical Mission Timeline
    if !launch.timeline.is_empty() {
        let events: Vec<(String, String)> = launch
            .timeline
            .iter()
            .map(|ev| {
                let t = format_iso_duration(&ev.relative_time);
                let desc = if !ev.description.is_empty() {
                    ev.description.clone()
                } else {
                    ev.event_type.clone()
                };
                (t, desc)
            })
            .collect();
        push_section(
            &mut sections,
            y,
            strings.section_timeline,
            vec![PendingRow::Timeline(events)],
            controls,
            text,
        );
    }

    // 8. Recent Updates (latest 6)
    if !launch.updates.is_empty() {
        let mut upd_items = Vec::new();
        for u in launch.updates.iter().take(6) {
            let header = if !u.created_by.is_empty() {
                format!("{} — {}", u.created_by, u.created_on.get(..10).unwrap_or(&u.created_on))
            } else {
                u.created_on.get(..10).unwrap_or(&u.created_on).to_string()
            };
            upd_items.push(PendingRow::Prose(format!("{header}\n{}", u.comment)));
        }
        push_section(&mut sections, y, strings.section_updates, upd_items, controls, text);
    }

    // 9. Webcasts & Info Links
    let mut link_items = Vec::new();
    for v in &launch.vid_urls {
        let title = if !v.title.is_empty() {
            v.title.clone()
        } else {
            v.url.clone()
        };
        let sub = if !v.publisher.is_empty() {
            format!("{} · {}", v.publisher, v.link_type)
        } else {
            v.source.clone()
        };
        link_items.push(PendingRow::Link {
            title,
            subtitle: sub,
            url: v.url.clone(),
            live: v.live,
        });
    }
    for info in &launch.info_urls {
        let title = if !info.title.is_empty() {
            info.title.clone()
        } else {
            info.source.clone()
        };
        link_items.push(PendingRow::Link {
            title,
            subtitle: info.link_type.clone(),
            url: info.url.clone(),
            live: false,
        });
    }
    push_section(&mut sections, y, strings.section_links, link_items, controls, text);

    sections
}

enum PendingRow {
    Pills(Vec<(String, StatTone)>),
    MetricsGrid(Vec<(String, String)>),
    SuccessBar {
        title: String,
        percent_label: String,
        summary: String,
        ratio: f32,
    },
    Timeline(Vec<(String, String)>),
    Kv(String, String),
    Prose(String),
    Link {
        title: String,
        subtitle: String,
        url: String,
        live: bool,
    },
}
