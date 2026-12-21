//! "Sonari Can't Open the Page", as Safari says it: when a whole page fails to load, Sonari's own
//! page stands over the engine's. Certificate trouble keeps the engine's page, with its details.

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::ThemeTokens;
use mako_ui::widgets::button::{ButtonLook, ButtonVariant, draw_button};
use shell_core::SonariStrings;
use shell_core::i18n::fill;

use super::dialog::wrap;

/// Why a page did not load.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PageError {
    /// No server by that name.
    NotFound,
    /// The server refused or dropped the connection.
    Unreachable,
    Timeout,
    Offline,
}

impl PageError {
    /// From the engine's `COREWEBVIEW2_WEB_ERROR_STATUS`. None for what Sonari leaves to the
    /// engine (certificates, a sign-in) or has no words for. Not an aborted or canceled load: the
    /// engine says that of any navigation it gave up for another, or for a download.
    pub(super) fn from_status(status: i32) -> Option<Self> {
        match status {
            13 => Some(Self::NotFound),
            6 | 10 | 12 | 15 => Some(Self::Unreachable),
            7 => Some(Self::Timeout),
            11 => Some(Self::Offline),
            _ => None,
        }
    }

    fn detail(self, t: &SonariStrings, host: &str) -> String {
        let text = match self {
            Self::NotFound => t.error_not_found,
            Self::Unreachable => t.error_unreachable,
            Self::Timeout => t.error_timeout,
            Self::Offline => return t.error_offline.to_string(),
        };
        fill(text, &[&host])
    }
}

/// Where the error page's parts are, in the window.
#[derive(Clone, Debug, Default)]
pub(super) struct ErrorGeom {
    title: Vec<(String, RectF)>,
    detail: Vec<(String, RectF)>,
    pub retry: RectF,
}

const TITLE_PX: f32 = 22.0;
const BODY_PX: f32 = 14.0;
const WIDTH: f32 = 520.0;

pub(super) fn geometry(text: &mut TextEngine, t: &SonariStrings, error: PageError, host: &str, page: RectF, s: f32) -> ErrorGeom {
    let width = (WIDTH * s).min(page.width - 48.0 * s).max(120.0 * s);
    let x = (page.center_x() - width * 0.5).round();
    let title_px = (TITLE_PX * s).round();
    let body_px = (BODY_PX * s).round();
    let title = wrap(t.error_title, width, 3, &mut |w| text.measure_width(w, FontFace::Semibold, title_px));
    let detail = wrap(&error.detail(t, host), width, 5, &mut |w| text.measure_width(w, FontFace::Regular, body_px));
    let title_h = (title_px * 1.4).round();
    let body_h = (body_px * 1.55).round();
    let height = title.len() as f32 * title_h + detail.len() as f32 * body_h + 62.0 * s;
    let mut y = (page.y + (page.height - height) * 0.38).round();
    let mut geom = ErrorGeom::default();
    for line in title {
        geom.title.push((line, RectF::new(x, y, width, title_h)));
        y += title_h;
    }
    y += (8.0 * s).round();
    for line in detail {
        geom.detail.push((line, RectF::new(x, y, width, body_h)));
        y += body_h;
    }
    let button = (150.0 * s).round();
    geom.retry = RectF::new((page.center_x() - button * 0.5).round(), y + (18.0 * s).round(), button, (32.0 * s).round());
    geom
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    canvas: &mut Canvas<'_>,
    text: &mut TextEngine,
    t: &SonariStrings,
    geom: &ErrorGeom,
    page: RectF,
    hovered: bool,
    palette: &ThemeTokens,
    glass: shell_core::GlassProfile,
    s: f32,
) {
    canvas.fill_rect(page, palette.background | 0xFF00_0000);
    let title_px = (TITLE_PX * s).round();
    let body_px = (BODY_PX * s).round();
    for (line, rect) in &geom.title {
        text.draw_text_centered(canvas, line, *rect, FontFace::Semibold, title_px, palette.primary);
    }
    for (line, rect) in &geom.detail {
        text.draw_text_centered(canvas, line, *rect, FontFace::Regular, body_px, with_alpha(palette.primary, 0.6));
    }
    let look = ButtonLook {
        hovered,
        pressed: false,
        focused: false,
        disabled: false,
    };
    draw_button(canvas, text, geom.retry, t.error_retry, ButtonVariant::Secondary, look, glass, palette, s);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_failures_get_sonaris_page_and_certificates_keep_the_engines() {
        assert_eq!(PageError::from_status(13), Some(PageError::NotFound));
        assert_eq!(PageError::from_status(12), Some(PageError::Unreachable));
        assert_eq!(PageError::from_status(7), Some(PageError::Timeout));
        assert_eq!(PageError::from_status(11), Some(PageError::Offline));
        for certificate in 1..=5 {
            assert_eq!(PageError::from_status(certificate), None);
        }
        assert_eq!(PageError::from_status(14), None, "a canceled load is not an error page");
        assert_eq!(PageError::from_status(9), None, "nor an aborted one, as a redirect leaves");
    }
}
