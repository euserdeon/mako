//! The site panel, opened from the lock in the Smart Search field: how the connection is, what
//! the site may use (each permission's choice for this site, the ones the page asked for marked),
//! its cookies and data, and a way to clear them.

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::{ThemeTokens, Typography};
use mako_ui::widgets::segmented::{Segment, draw_segmented_sized};
use shell_core::SonariStrings;
use shell_core::i18n::fill;
use shell_core::sonari::settings::{Permission, PermissionKind, SonariSettings};

/// The permissions always shown; the others when the page asked for them or on "show all".
const MAIN: [PermissionKind; 4] = [
    PermissionKind::Camera,
    PermissionKind::Microphone,
    PermissionKind::Location,
    PermissionKind::Notifications,
];
/// The three choices, in the order shown.
pub(super) const CHOICES: [Permission; 3] = [Permission::Ask, Permission::Allow, Permission::Deny];

const WIDTH: f32 = 392.0;
const PAD: f32 = 16.0;
const ROW: f32 = 36.0;
const SHADOW: f32 = 44.0;

/// The panel while it is open.
pub(super) struct SitePanel {
    pub tab: u64,
    pub url: String,
    pub site: String,
    pub secure: bool,
    /// How many cookies the site has, once counted.
    pub cookies: Option<usize>,
    pub expanded: bool,
    pub hover: Option<Part>,
    /// A line said after an action ("Cleared").
    pub said: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Part {
    Choice(PermissionKind, Permission),
    ShowAll,
    Clear,
    Reset,
    AllSettings,
}

/// Where the panel's parts are.
#[derive(Clone, Debug, Default)]
pub(super) struct Geom {
    /// The layer, in the window; the rest in the layer.
    pub layer: RectF,
    pub panel: RectF,
    title: RectF,
    connection: RectF,
    section: RectF,
    rows: Vec<(PermissionKind, RectF, RectF)>,
    show_all: Option<RectF>,
    data_title: RectF,
    data_line: RectF,
    clear: RectF,
    reset: RectF,
    all: RectF,
}

pub(super) fn kind_label(t: &SonariStrings, kind: PermissionKind) -> &'static str {
    match kind {
        PermissionKind::Camera => t.site_camera,
        PermissionKind::Microphone => t.site_microphone,
        PermissionKind::Location => t.site_location,
        PermissionKind::Notifications => t.site_notifications,
        PermissionKind::Sensors => t.site_sensors,
        PermissionKind::AutoDownloads => t.site_auto_downloads,
        PermissionKind::FileEditing => t.site_file_editing,
        PermissionKind::Clipboard => t.site_clipboard,
        PermissionKind::LocalFonts => t.site_fonts,
        PermissionKind::Midi => t.site_midi,
        PermissionKind::WindowManagement => t.site_window_management,
    }
}

/// The permissions the panel lists: the main ones, those the page asked for, or all.
pub(super) fn shown_kinds(expanded: bool, asked: &[PermissionKind]) -> Vec<PermissionKind> {
    PermissionKind::ALL
        .into_iter()
        .filter(|k| expanded || MAIN.contains(k) || asked.contains(k))
        .collect()
}

impl Geom {
    /// The part under `(x, y)` of the window.
    pub(super) fn part_at(&self, x: f32, y: f32) -> Option<Part> {
        let (x, y) = (x - self.layer.x, y - self.layer.y);
        for (kind, _, track) in &self.rows {
            if track.contains(x, y) {
                let n = (((x - track.x) / track.width) * 3.0).floor().clamp(0.0, 2.0) as usize;
                return Some(Part::Choice(*kind, CHOICES[n]));
            }
        }
        [
            (self.show_all, Part::ShowAll),
            (Some(self.clear), Part::Clear),
            (Some(self.reset), Part::Reset),
            (Some(self.all), Part::AllSettings),
        ]
        .into_iter()
        .find_map(|(rect, part)| rect.filter(|r| r.contains(x, y)).map(|_| part))
    }

    pub(super) fn contains(&self, x: f32, y: f32) -> bool {
        self.panel.contains(x - self.layer.x, y - self.layer.y)
    }
}

/// Lays the panel out under the Smart Search field `field`, in a window `width` wide.
pub(super) fn geometry(
    text: &mut TextEngine,
    t: &SonariStrings,
    panel: &SitePanel,
    asked: &[PermissionKind],
    field: RectF,
    width: f32,
    s: f32,
) -> Geom {
    let w = (WIDTH * s).round();
    let pad = (PAD * s).round();
    let row = (ROW * s).round();
    let shadow = (SHADOW * s).round();
    let kinds = shown_kinds(panel.expanded, asked);
    let mut y = pad;
    let title = RectF::new(pad, y, w - pad * 2.0, (22.0 * s).round());
    y = title.bottom();
    let connection = RectF::new(pad, y, w - pad * 2.0, (20.0 * s).round());
    y = connection.bottom() + (14.0 * s).round();
    let section = RectF::new(pad, y, w - pad * 2.0, (20.0 * s).round());
    y = section.bottom() + (2.0 * s).round();
    let track_w = (204.0 * s).round();
    let track_h = (24.0 * s).round();
    let mut rows = Vec::new();
    for kind in kinds {
        let label = RectF::new(pad, y, w - pad * 3.0 - track_w, row);
        let track = RectF::new(w - pad - track_w, y + ((row - track_h) * 0.5).round(), track_w, track_h);
        rows.push((kind, label, track));
        y += row;
    }
    let show_all = (!panel.expanded).then(|| {
        let words = fill(t.site_all_count, &[&PermissionKind::ALL.len()]);
        let wide = text.measure_width(&words, FontFace::Regular, (Typography::CAPTION * s).round()) + 8.0 * s;
        let r = RectF::new(pad - 4.0 * s, y, wide, (24.0 * s).round());
        y = r.bottom();
        r
    });
    y += (14.0 * s).round();
    let data_title = RectF::new(pad, y, w - pad * 2.0, (20.0 * s).round());
    let clear_w = (text.measure_width(t.site_clear, FontFace::Regular, (Typography::BODY * s).round()) + 28.0 * s).ceil();
    let clear = RectF::new(w - pad - clear_w, y + (6.0 * s).round(), clear_w, (28.0 * s).round());
    y = data_title.bottom();
    let data_line = RectF::new(pad, y, w - pad * 2.0 - clear_w - 8.0 * s, (20.0 * s).round());
    y = data_line.bottom().max(clear.bottom()) + (14.0 * s).round();
    let footer_h = (28.0 * s).round();
    let small = (Typography::CAPTION * s).round();
    let reset_w = text.measure_width(t.site_reset, FontFace::Regular, small) + 12.0 * s;
    let all_w = text.measure_width(t.site_all_settings, FontFace::Regular, small) + 12.0 * s;
    let reset = RectF::new(pad - 6.0 * s, y, reset_w, footer_h);
    let all = RectF::new(w - pad + 6.0 * s - all_w, y, all_w, footer_h);
    y = reset.bottom() + (10.0 * s).round();
    let h = y;
    // Under the field's start, as a popover of it; within the window.
    let left = (field.x - shadow).max(0.0).min((width - w - shadow * 2.0).max(0.0));
    let layer = RectF::new(left, field.bottom() + (6.0 * s).round() - shadow * 0.5, w + shadow * 2.0, h + shadow * 1.5);
    let at = |r: RectF| RectF::new(r.x + shadow, r.y + shadow * 0.5, r.width, r.height);
    Geom {
        layer,
        panel: at(RectF::new(0.0, 0.0, w, h)),
        title: at(title),
        connection: at(connection),
        section: at(section),
        rows: rows.into_iter().map(|(k, l, t)| (k, at(l), at(t))).collect(),
        show_all: show_all.map(at),
        data_title: at(data_title),
        data_line: at(data_line),
        clear: at(clear),
        reset: at(reset),
        all: at(all),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    t: &SonariStrings,
    panel: &SitePanel,
    geom: &Geom,
    settings: &SonariSettings,
    asked: &[PermissionKind],
    palette: &ThemeTokens,
    s: f32,
) {
    let dark = palette.dark;
    let radius = (16.0 * s).round();
    super::glass::panel_shadow(canvas, geom.panel, radius, dark, s);
    canvas.fill_rounded_rect(geom.panel, radius, super::glass::popover_fill(dark));
    canvas.stroke_rounded_rect_specular(geom.panel, radius, palette.panel_rim, palette.panel_rim_low);
    let body = (Typography::BODY * s).round();
    let small = (Typography::CAPTION * s).round();
    let ink = palette.primary;
    let quiet = with_alpha(ink, 0.6);
    text.draw_text_in_rect(canvas, &panel.site, geom.title, FontFace::Semibold, (15.0 * s).round(), ink);
    let (words, color) = if panel.secure {
        (t.site_secure, 0xFF_34C759)
    } else {
        (t.site_not_secure, 0xFF_FF9F0A)
    };
    let dot = (7.0 * s).round();
    canvas.fill_rounded_rect(
        RectF::new(geom.connection.x, geom.connection.center_y() - dot * 0.5, dot, dot),
        dot * 0.5,
        color,
    );
    let line = RectF::new(geom.connection.x + dot + 6.0 * s, geom.connection.y, geom.connection.width, geom.connection.height);
    text.draw_text_in_rect(canvas, words, line, FontFace::Regular, small, quiet);
    text.draw_text_in_rect(canvas, t.site_permissions, geom.section, FontFace::Semibold, small, quiet);
    let labels = [t.ask, t.allow, t.deny];
    let rule = s.round().max(1.0);
    for (n, (kind, label, track)) in geom.rows.iter().enumerate() {
        if n > 0 {
            canvas.fill_rect(RectF::new(label.x, label.y, geom.panel.width - (label.x - geom.panel.x) * 2.0, rule), palette.separator);
        }
        let was_asked = asked.contains(kind);
        let mut name = *label;
        if was_asked {
            // A blue dot: the page asked for this.
            canvas.fill_rounded_rect(RectF::new(label.x, label.center_y() - 3.0 * s, 6.0 * s, 6.0 * s), 3.0 * s, palette.blue);
            name.x += 12.0 * s;
            name.width -= 12.0 * s;
        }
        text.draw_text_in_rect(canvas, kind_label(t, *kind), name, FontFace::Regular, body, ink);
        let current = settings.permission_for(&panel.url, *kind);
        let third = track.width / 3.0;
        let segments: Vec<Segment<'_>> = CHOICES
            .iter()
            .enumerate()
            .map(|(i, choice)| Segment {
                rect: RectF::new(track.x + third * i as f32, track.y, third, track.height),
                label: labels[i],
                selected: current == *choice,
                hovered: panel.hover == Some(Part::Choice(*kind, *choice)),
                focused: false,
                dimmed: false,
            })
            .collect();
        draw_segmented_sized(canvas, text, *track, &segments, 11.5, palette, s);
    }
    if let Some(r) = geom.show_all {
        let words = fill(t.site_all_count, &[&PermissionKind::ALL.len()]);
        if panel.hover == Some(Part::ShowAll) {
            canvas.fill_rounded_rect(r, (6.0 * s).round(), with_alpha(ink, 0.07));
        }
        text.draw_text_centered(canvas, &words, r, FontFace::Regular, small, palette.blue);
    }
    canvas.fill_rect(
        RectF::new(geom.data_title.x, geom.data_title.y - 8.0 * s, geom.data_title.width, rule),
        palette.separator,
    );
    text.draw_text_in_rect(canvas, t.site_data, geom.data_title, FontFace::Semibold, small, quiet);
    let count = match (panel.said, panel.cookies) {
        (Some(said), _) => said.to_string(),
        (None, Some(n)) => fill(t.site_cookie_count, &[&n]),
        (None, None) => t.site_counting.to_string(),
    };
    text.draw_text_in_rect(canvas, &count, geom.data_line, FontFace::Regular, body, ink);
    let over = panel.hover == Some(Part::Clear);
    canvas.fill_rounded_rect(geom.clear, geom.clear.height * 0.5, with_alpha(0xFF_FF453A, if over { 0.22 } else { 0.14 }));
    text.draw_text_centered(canvas, t.site_clear, geom.clear, FontFace::Regular, body, 0xFF_FF453A);
    for (rect, words, part) in [(geom.reset, t.site_reset, Part::Reset), (geom.all, t.site_all_settings, Part::AllSettings)] {
        if panel.hover == Some(part) {
            canvas.fill_rounded_rect(rect, (6.0 * s).round(), with_alpha(ink, 0.07));
        }
        text.draw_text_centered(canvas, words, rect, FontFace::Regular, small, palette.blue);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_main_permissions_show_and_asked_ones_join_them() {
        assert_eq!(shown_kinds(false, &[]), MAIN.to_vec());
        let with = shown_kinds(false, &[PermissionKind::Clipboard]);
        assert!(with.contains(&PermissionKind::Clipboard) && with.len() == 5);
        assert_eq!(shown_kinds(true, &[]).len(), PermissionKind::ALL.len());
    }

    #[test]
    fn a_click_on_a_track_picks_its_third() {
        let t = shell_core::i18n::sonari_strings_in(shell_core::Language::EnUs);
        let fonts = shell_ports::FontSourcePort::load_ui_fonts(&crate::finder_fonts::Win32FontSource);
        let mut text = TextEngine::from_system_fonts(&fonts);
        let panel = SitePanel {
            tab: 1,
            url: "https://a.com/".into(),
            site: "a.com".into(),
            secure: true,
            cookies: None,
            expanded: false,
            hover: None,
            said: None,
        };
        let g = geometry(&mut text, t, &panel, &[], RectF::new(300.0, 10.0, 600.0, 36.0), 1400.0, 1.0);
        let (kind, _, track) = g.rows[0];
        let at = |f: f32| g.part_at(g.layer.x + track.x + track.width * f, g.layer.y + track.center_y());
        assert_eq!(at(0.1), Some(Part::Choice(kind, Permission::Ask)));
        assert_eq!(at(0.5), Some(Part::Choice(kind, Permission::Allow)));
        assert_eq!(at(0.9), Some(Part::Choice(kind, Permission::Deny)));
        assert!(g.layer.right() <= 1400.0);
    }
}
