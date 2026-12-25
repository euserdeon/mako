//! "Sonari Can't Open the Page", as Safari says it: when a whole page fails to load, Sonari's own
//! page stands over the engine's, until another page comes in its place. Certificate trouble keeps
//! the engine's page, with its details.

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::ThemeTokens;
use mako_ui::widgets::button::{ButtonLook, ButtonVariant, draw_button};
use shell_core::SonariStrings;
use shell_core::i18n::fill;
use shell_core::sonari::links::file_named;
use shell_core::sonari::settings::site_key;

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
    /// A file of this computer.
    File,
    /// The server sent an error with this number, and no page of its own with it.
    Answer(u16),
    /// Whatever else the engine has no kind for: a server that refuses, one that says nothing.
    Other,
}

/// A page that did not load, for as long as no other came in its place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Failed {
    /// Why. Until the engine says it, only Sonari's background covers what the engine puts up.
    pub why: Option<PageError>,
    /// What did not load: its server, or the file.
    pub what: String,
    /// Whether the engine said why of the last load: it puts up its page first.
    pub told: bool,
}

impl Failed {
    pub(super) fn of(url: &str, why: Option<PageError>) -> Self {
        let what = site_key(url).or_else(|| file_named(url)).unwrap_or_else(|| url.to_string());
        Self { why, what, told: why.is_some() }
    }

    /// The engine put its page up for `url`, and says why in a moment. What stood there for the same
    /// (`before`) stays meanwhile.
    pub(super) fn coming(url: &str, before: Option<&Self>) -> Self {
        let now = Self::of(url, None);
        let why = before.filter(|before| before.what == now.what).and_then(|before| before.why);
        Self { why, ..now }
    }
}

/// How a load that ended leaves a tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ended {
    /// What the engine shows is to be seen: the page, or a warning of its own to be read.
    Shown,
    Failed(PageError),
    /// It came to nothing (a download, a load given up for another): what was there stays.
    AsItWas,
}

impl Ended {
    /// From how the engine says it went: `ok`, or its error status and the server's answer (`http`,
    /// 0 for none). `covered`: the engine put up a page of its own to say so, not the server's.
    pub(super) fn of(ok: bool, status: i32, http: i32, url: &str, covered: bool) -> Self {
        // Certificates, and a sign-in.
        if ok || matches!(status, 1..=5) || (matches!(status, 17 | 18) && !covered) {
            return Self::Shown;
        }
        if let Some(error) = PageError::from_status(status) {
            return Self::Failed(error);
        }
        if !covered {
            return Self::AsItWas;
        }
        Self::Failed(match u16::try_from(http) {
            Ok(answer) if answer >= 400 => PageError::Answer(answer),
            _ if file_named(url).is_some() => PageError::File,
            _ => PageError::Other,
        })
    }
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
            Self::File => t.error_file,
            Self::Answer(number) => return fill(t.error_answer, &[&host, &number]),
            Self::Other => t.error_other,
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
    // Why is not known yet.
    if geom.title.is_empty() {
        return;
    }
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

    #[test]
    fn no_failure_leaves_the_engines_page_in_sight_but_a_warning() {
        let site = "https://a.com/x";
        let file = "file:///C:/Users/Ana/nada.html";
        let ended = |status, http, url| Ended::of(false, status, http, url, true);
        // Refused, or nothing said: of no kind the engine names.
        assert_eq!(ended(0, 0, site), Ended::Failed(PageError::Other));
        assert_eq!(ended(8, 0, site), Ended::Failed(PageError::Other));
        assert_eq!(ended(0, 0, file), Ended::Failed(PageError::File));
        assert_eq!(ended(0, 500, site), Ended::Failed(PageError::Answer(500)));
        assert_eq!(ended(13, 0, site), Ended::Failed(PageError::NotFound));
        assert_eq!(ended(17, 401, site), Ended::Failed(PageError::Answer(401)));
        // Given up once the engine had its page up: that one is not to show either.
        assert_eq!(ended(9, 0, site), Ended::Failed(PageError::Other));
        for certificate in 1..=5 {
            assert_eq!(ended(certificate, 0, site), Ended::Shown);
        }
        // A page the site itself sent with its error is the site's.
        assert_eq!(Ended::of(false, 0, 404, site, false), Ended::AsItWas);
        assert_eq!(Ended::of(false, 17, 401, site, false), Ended::Shown);
        assert_eq!(Ended::of(false, 9, 0, site, false), Ended::AsItWas, "a download leaves what was there");
        assert_eq!(Ended::of(true, 0, 200, site, true), Ended::Shown);
    }

    #[test]
    fn what_did_not_load_is_named_as_a_person_would() {
        let named = |url: &str| Failed::of(url, None).what;
        assert_eq!(named("https://www.a.com/b?c"), "a.com");
        assert_eq!(named("file:///C:/Meus%20arquivos/nada.html"), r"C:\Meus arquivos\nada.html");
        assert_eq!(named("data:text/html,a"), "data:text/html,a");
    }

    #[test]
    fn trying_again_keeps_what_was_said_until_there_is_something_new() {
        let said = Failed::of("https://a.com/", Some(PageError::Offline));
        assert!(said.told);
        let again = Failed::coming("https://a.com/other", Some(&said));
        assert_eq!((again.why, again.told), (Some(PageError::Offline), false));
        let elsewhere = Failed::coming("https://b.com/", Some(&said));
        assert_eq!((elsewhere.why, elsewhere.what.as_str(), elsewhere.told), (None, "b.com", false));
        assert_eq!(Failed::coming("https://a.com/", None), Failed::of("https://a.com/", None));
    }
}
