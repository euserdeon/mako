//! The page of a new tab in a private window: no widgets, no picture behind and nothing of the
//! user's, only a face that knows (`private_face.rs`), what it says, and what private browsing
//! does. The face lifts its hat to a new tab and follows the pointer with its eyes; once both
//! are still nothing is drawn.

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::ThemeTokens;
use mako_ui::widgets::button::{ButtonLook, ButtonVariant, draw_button};
use shell_core::SonariStrings;
use tidal_glass::math::{Spring1D, SpringParams};

use super::dialog::wrap;
use super::private_face::{BOX, DISC, EYES, Face, Pose, side};
use super::{SonariApp, Surface};

const SAYS_PX: f32 = 28.0;
const DETAIL_PX: f32 = 13.0;
const DETAIL_WIDTH: f32 = 430.0;
/// Between the face and its words, and between those and the note.
const GAP: f32 = 22.0;
const NOTE_GAP: f32 = 8.0;
/// The button of a locked window, and what is over it.
const UNLOCK_H: f32 = 30.0;
const UNLOCK_GAP: f32 = 20.0;
/// Around it all.
const MARGIN: f32 = 20.0;
/// The most and the least points a unit of the face is; the note goes before it is any smaller.
const UNIT: (f32, f32) = (0.3, 1.0);
const UNIT_WITH_NOTE: f32 = 0.5;

/// Where it looks with no pointer to follow: aside.
const ASIDE: (f32, f32) = (1.0, -0.1);
/// How far the pointer is for its eyes to go seven tenths of their way, in the face's units.
const NEAR: f32 = 80.0;
/// How much higher its hat is as it greets.
pub(super) const HAT_UP: f32 = -10.0;

const LOOK: SpringParams = SpringParams { stiffness: 190.0, damping: 26.0 };
const HAT: SpringParams = SpringParams { stiffness: 150.0, damping: 15.0 };

/// Where the page's parts are, in the window.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Geom {
    /// All the face may cover, from a whole pixel.
    pub face: RectF,
    /// How many pixels each of its units is.
    unit: f32,
    says: RectF,
    says_px: f32,
    note: Vec<(String, RectF)>,
    /// The button that shows the tabs again, when the window is locked.
    pub unlock: Option<RectF>,
}

/// What the page says: hello, or that the window is locked.
fn words(t: &SonariStrings, locked: bool) -> (&'static str, &'static str) {
    if locked { (t.lock_title, t.lock_detail) } else { (t.private_hello, t.private_detail) }
}

pub(super) fn geometry(text: &mut TextEngine, t: &SonariStrings, page: RectF, s: f32, locked: bool) -> Geom {
    let (hello, detail) = words(t, locked);
    let button_h = if locked { (UNLOCK_H * s).round() } else { 0.0 };
    let button_room = if locked { button_h + (UNLOCK_GAP * s).round() } else { 0.0 };
    let room = (page.width - MARGIN * 2.0 * s).max(1.0);
    let px = (SAYS_PX * s).round();
    let wide = text.measure_width(hello, FontFace::Semibold, px).max(1.0);
    let says_px = px * (room / wide).min(1.0);
    let says_h = (says_px * 1.3).round();
    let note_px = (DETAIL_PX * s).round();
    let line = (note_px * 1.5).round();
    let mut note = wrap(detail, (DETAIL_WIDTH * s).min(room), 6, &mut |w| text.measure_width(w, FontFace::Regular, note_px));
    let fits = |note: usize| {
        let below = GAP * s + says_h + button_room + if note > 0 { NOTE_GAP * s + line * note as f32 } else { 0.0 };
        let left = page.height - MARGIN * 2.0 * s - below;
        (left.min(room) / (DISC * 2.0) / s, below)
    };
    let (mut unit, mut below) = fits(note.len());
    if unit < UNIT_WITH_NOTE {
        note.clear();
        (unit, below) = fits(0);
    }
    // In steps, not to be painted again for each pixel of a window that is being resized.
    let unit = (unit.clamp(UNIT.0, UNIT.1) * 20.0 + 1e-3).floor() / 20.0 * s;
    let top = page.y + ((page.height - DISC * 2.0 * unit - below) * 0.42).max(MARGIN * 0.5 * s);
    let middle = page.center_x();
    let wide = side(unit) as f32;
    let face = RectF::new((middle - BOX * unit).round(), (top - (BOX - DISC) * unit).round(), wide, wide);
    let mut y = (top + DISC * 2.0 * unit + GAP * s).round();
    let says = RectF::new(page.x, y, page.width, says_h);
    y += says_h + (NOTE_GAP * s).round();
    let under = y + line * note.len() as f32 + (UNLOCK_GAP * s).round();
    let unlock = locked.then(|| {
        let wide = (text.measure_width(t.lock_open, FontFace::Semibold, note_px) + 40.0 * s).max(120.0 * s).min(room).round();
        RectF::new((middle - wide / 2.0).round(), under, wide, button_h)
    });
    let note = note
        .into_iter()
        .enumerate()
        .map(|(n, words)| (words, RectF::new(page.x, y + line * n as f32, page.width, line)))
        .collect();
    Geom { face, unit, says, says_px, note, unlock }
}

impl Geom {
    /// Where the pointer has its eyes look.
    fn towards(&self, (x, y): (f32, f32)) -> (f32, f32) {
        let u = self.unit.max(1e-3);
        let (dx, dy) = ((x - self.face.x) / u - BOX - EYES.0, (y - self.face.y) / u - BOX - EYES.1);
        let far = (dx * dx + dy * dy + NEAR * NEAR).sqrt();
        (dx / far, dy / far)
    }
}

/// The face at work.
pub(super) struct Host {
    /// Painted for the size it was last drawn at.
    face: Option<Face>,
    /// The tab it greeted last.
    greeted: Option<u64>,
    gaze: [Spring1D; 2],
    hat: Spring1D,
    /// The window is locked, and its eyes closed.
    asleep: bool,
}

impl Default for Host {
    fn default() -> Self {
        Self {
            face: None,
            greeted: None,
            gaze: [ASIDE.0, ASIDE.1].map(Spring1D::new),
            hat: Spring1D::new(0.0),
            asleep: false,
        }
    }
}

impl Host {
    fn springs(&mut self) -> [(&mut Spring1D, SpringParams); 3] {
        let [x, y] = &mut self.gaze;
        [(x, LOOK), (y, LOOK), (&mut self.hat, HAT)]
    }

    pub(super) fn moving(&self) -> bool {
        self.gaze.iter().chain([&self.hat]).any(|s| s.value != s.target || s.velocity != 0.0)
    }

    pub(super) fn step(&mut self, dt: f32) {
        for (spring, params) in self.springs() {
            spring.step(dt, params);
        }
    }

    /// Where it was going, at once.
    fn settle(&mut self) {
        for (spring, _) in self.springs() {
            *spring = Spring1D::new(spring.target);
        }
    }

    /// Tab `front` has the page in front, or none does. A new one is greeted, unless it is `still`.
    /// Whether anything moves for it.
    fn meet(&mut self, front: Option<u64>, still: bool) -> bool {
        if front.is_some() && front != self.greeted {
            self.greeted = front;
            [self.gaze[0].value, self.gaze[1].value] = [0.0, 0.3];
            self.hat.value = HAT_UP;
        }
        if front.is_none() || still {
            self.settle();
        }
        self.moving()
    }

    /// It sleeps while the window is locked, and greets who opens it. Whether that is another look.
    fn sleeps(&mut self, asleep: bool, still: bool) -> bool {
        if self.asleep == asleep {
            return false;
        }
        self.asleep = asleep;
        self.settle();
        if !asleep && !still {
            self.hat.value = HAT_UP;
        }
        true
    }

    /// Its eyes go to `gaze`, or aside; `still` they stay aside. Whether they move.
    fn look(&mut self, gaze: Option<(f32, f32)>, still: bool) -> bool {
        let (x, y) = gaze.filter(|_| !still).unwrap_or(ASIDE);
        self.gaze[0].set_target(x);
        self.gaze[1].set_target(y);
        if still {
            self.settle();
        }
        self.moving()
    }

    fn pose(&self) -> Pose {
        Pose { gaze: (self.gaze[0].value, self.gaze[1].value), hat: self.hat.value, asleep: self.asleep }
    }

    /// Draws the page over its background. Whether the face had to be painted first.
    pub(super) fn draw(&mut self, canvas: &mut Canvas<'_>, text: &mut TextEngine, t: &SonariStrings, (geom, s): (&Geom, f32), palette: &ThemeTokens, (glass, over_button): (shell_core::GlassProfile, bool)) -> bool {
        let anew = canvas.is_visible(geom.face) && self.face.as_ref().is_none_or(|f| f.unit != geom.unit);
        if anew {
            self.face = Some(Face::new(geom.unit));
        }
        if let Some(face) = self.face.as_ref().filter(|_| canvas.is_visible(geom.face)) {
            face.draw(canvas, (geom.face.x, geom.face.y), &self.pose());
        }
        if canvas.is_visible(geom.says) {
            text.draw_text_centered(canvas, words(t, geom.unlock.is_some()).0, geom.says, FontFace::Semibold, geom.says_px, palette.primary);
        }
        for (words, rect) in &geom.note {
            if canvas.is_visible(*rect) {
                text.draw_text_centered(canvas, words, *rect, FontFace::Regular, (DETAIL_PX * s).round(), with_alpha(palette.primary, 0.55));
            }
        }
        if let Some(rect) = geom.unlock.filter(|rect| canvas.is_visible(*rect)) {
            let look = ButtonLook { hovered: over_button, pressed: false, focused: false, disabled: false };
            draw_button(canvas, text, rect, t.lock_open, ButtonVariant::Primary, look, glass, palette, s);
        }
        anew
    }
}

impl SonariApp {
    /// The face greets a tab that has its page in front, and rests with none.
    pub(super) fn meet_private(&mut self) {
        if !self.private {
            return;
        }
        let front = self.tabs.active_id().filter(|_| self.surface() == Surface::Private);
        let still = self.reduced_motion();
        let locked = self.is_locked();
        if self.private_page.meet(front, still) | self.private_page.sleeps(locked, still) {
            self.damage.mark(super::Damage::Widgets);
        }
    }

    /// The pointer is at `at`, or left the window: the face's eyes follow.
    pub(super) fn private_look(&mut self, at: Option<(f32, f32)>) {
        if self.surface() != Surface::Private || self.is_locked() {
            return;
        }
        let gaze = at.and_then(|at| self.surfaces.private.as_ref().map(|geom| geom.towards(at)));
        let still = self.reduced_motion();
        if self.private_page.look(gaze, still) {
            self.damage.mark(super::Damage::Widgets);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::i18n::{Language, sonari_strings_in};
    use shell_ports::FontSourcePort;

    fn engine() -> TextEngine {
        TextEngine::from_system_fonts(&crate::finder_fonts::Win32FontSource.load_ui_fonts())
    }

    fn run(host: &mut Host) -> usize {
        (0..2000)
            .find(|_| {
                host.step(1.0 / 120.0);
                !host.moving()
            })
            .expect("it settles")
    }

    #[test]
    fn everything_is_inside_the_page_in_every_language_and_size() {
        let mut text = engine();
        for lang in Language::ALL {
            let t = sonari_strings_in(lang);
            for s in [1.0, 1.25, 1.5, 2.0] {
                for (w, h) in [(560.0, 290.0), (300.0, 290.0), (900.0, 600.0), (1920.0, 960.0), (420.0, 1000.0)] {
                    let page = RectF::new(37.0, 88.0, w * s, h * s);
                    let locked = lang == Language::DeDe || w < 400.0;
                    let geom = geometry(&mut text, t, page, s, locked);
                    if let Some(button) = geom.unlock {
                        assert!(button.x >= page.x && button.right() <= page.right() && button.bottom() <= page.bottom(), "{lang:?} {w}x{h} at {s}: {button:?}");
                        assert!(geom.note.iter().all(|(_, line)| line.bottom() <= button.y) && geom.says.bottom() <= button.y);
                    }
                    assert_eq!(geom.unlock.is_some(), locked);
                    let u = geom.unit;
                    let top = geom.face.y + (BOX - DISC) * u;
                    let chin = top + DISC * 2.0 * u;
                    let last = geom.note.last().map_or(geom.says, |n| n.1);
                    assert!(top >= page.y && last.bottom() <= page.bottom(), "{lang:?} {w}x{h} at {s}: {geom:?}");
                    assert!(chin < geom.says.y && geom.says.bottom() <= last.bottom());
                    let left = geom.face.x + (BOX - DISC) * u;
                    assert!(left >= page.x && left + DISC * 2.0 * u <= page.right(), "{lang:?} {w}x{h} at {s}");
                    assert!((left + DISC * u - page.center_x()).abs() <= 1.0);
                    for (words, px, face) in std::iter::once((t.private_hello, geom.says_px, FontFace::Semibold))
                        .chain(geom.note.iter().map(|n| (n.0.as_str(), (DETAIL_PX * s).round(), FontFace::Regular)))
                    {
                        assert!(text.measure_width(words, face, px) <= page.width, "{lang:?}: {words}");
                    }
                    // Only the smallest page has no room for what private browsing does.
                    assert!(!geom.note.is_empty() || w < 400.0 && h < 300.0, "{lang:?} {w}x{h} at {s}");
                }
            }
        }
    }

    #[test]
    fn a_window_resized_a_little_keeps_the_face_it_has() {
        let mut text = engine();
        let t = sonari_strings_in(Language::EnUs);
        let sizes: std::collections::HashSet<u32> =
            (0..100).map(|h| geometry(&mut text, t, RectF::new(0.0, 0.0, 800.0, 400.0 + h as f32), 1.0, false).unit.to_bits()).collect();
        assert!(sizes.len() <= 8, "{}", sizes.len());
    }

    #[test]
    fn it_greets_each_tab_once_and_then_nothing_moves() {
        let mut host = Host::default();
        assert!(!host.moving(), "nothing moves before it is seen");
        assert!(host.meet(Some(1), false));
        let frames = run(&mut host);
        assert!((30..240).contains(&frames), "{frames} frames");
        assert_eq!(host.pose(), Pose { gaze: ASIDE, ..Pose::default() });
        assert!(!host.meet(Some(1), false), "the same tab is not greeted again");
        assert!(!host.meet(None, false) && !host.meet(Some(1), false), "nor when it comes back");
        assert!(host.meet(Some(2), false));
        assert!(!host.meet(None, false), "out of sight it is still at once");
    }

    #[test]
    fn its_eyes_follow_the_pointer_and_go_aside_when_it_leaves() {
        let mut text = engine();
        let geom = geometry(&mut text, sonari_strings_in(Language::EnUs), RectF::new(0.0, 80.0, 1200.0, 800.0), 1.0, false);
        let eyes = (geom.face.x + (BOX + EYES.0) * geom.unit, geom.face.y + (BOX + EYES.1) * geom.unit);
        let still = geom.towards(eyes);
        assert!(still.0.abs() < 1e-3 && still.1.abs() < 1e-3);
        let (left, up) = (geom.towards((0.0, eyes.1)), geom.towards((eyes.0, 0.0)));
        assert!(left.0 < -0.95 && left.1.abs() < 1e-3 && up.1 < -0.8 && up.0.abs() < 1e-3, "{left:?} {up:?}");
        let mut host = Host::default();
        assert!(host.look(Some(left), false));
        run(&mut host);
        assert_eq!(host.pose().gaze, left);
        assert!(!host.look(Some(left), false), "a pointer that stays moves nothing");
        assert!(host.look(None, false));
        run(&mut host);
        assert_eq!(host.pose().gaze, ASIDE);
    }

    #[test]
    fn it_sleeps_while_the_window_is_locked_and_greets_who_opens_it() {
        let mut host = Host::default();
        host.meet(Some(1), false);
        assert!(host.sleeps(true, false) && host.pose().asleep && !host.moving(), "nothing moves in its sleep");
        assert!(!host.sleeps(true, false));
        assert!(host.sleeps(false, false) && !host.pose().asleep && host.moving());
        run(&mut host);
        assert!(host.sleeps(true, true) && host.sleeps(false, true) && !host.moving());
    }

    #[test]
    fn with_reduced_motion_it_only_stands_there() {
        let mut host = Host::default();
        assert!(!host.meet(Some(1), true));
        assert!(!host.look(Some((-1.0, 0.0)), true));
        assert_eq!(host.pose(), Pose { gaze: ASIDE, ..Pose::default() });
    }

    /// Pictures of it, for the eye:
    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows --lib sonari_private_snapshot -- --ignored --nocapture`
    #[test]
    #[ignore = "writes pictures"]
    fn sonari_private_snapshot() {
        let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
        std::fs::create_dir_all(&dir).unwrap();
        // A private window is dark whatever the theme is.
        let palette = super::super::tokens(&shell_core::Appearance::default(), true);
        let mut text = engine();
        let looks = [("aside", ASIDE, 0.0), ("left", (-1.0, 0.3), 0.0), ("hello", (0.0, 0.3), HAT_UP), ("locked", ASIDE, 0.0)];
        for (lang, s, w, h) in [(Language::PtBr, 1.0, 1100, 760), (Language::DeDe, 1.5, 1100, 760), (Language::EnUs, 2.0, 1100, 760), (Language::PtBr, 1.0, 560, 290)] {
            let (pw, ph) = ((w as f32 * s) as usize, (h as f32 * s) as usize);
            let page = RectF::new(0.0, 0.0, pw as f32, ph as f32);
            let t = sonari_strings_in(lang);
            let mut host = Host::default();
            for (name, gaze, hat) in looks {
                let geom = geometry(&mut text, t, page, s, name == "locked");
                [host.gaze[0], host.gaze[1]] = [gaze.0, gaze.1].map(Spring1D::new);
                host.hat = Spring1D::new(hat);
                host.asleep = name == "locked";
                let mut px = vec![palette.background | 0xFF00_0000; pw * ph];
                let began = std::time::Instant::now();
                let anew = host.draw(&mut Canvas::new(&mut px, pw, ph), &mut text, t, (&geom, s), &palette, (shell_core::GlassProfile::default(), false));
                println!("{w}x{h} at {s} {name}: unit {} {:?} anew {anew}", geom.unit, began.elapsed());
                let rgb: Vec<u8> = px.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
                let file = format!("private-{name}-{w}-{}.png", (s * 100.0) as i32);
                std::fs::write(dir.join(file), crate::test_png::encode_png(pw as u32, ph as u32, &rgb)).unwrap();
            }
        }
    }
}
