//! The window's own buttons: Mako's Marbles on the left or, for who asks, minimize, maximize and
//! close as Windows 11 has them, at the right end of the bar and as tall as it is.
//!
//! Both are the same three rectangles to the rest of Sonari, so the pointer and the hit test are
//! one: [`TrafficLightSide::Right`] is Windows'.

use mako_chrome::{ChromeHitTarget, ChromeRect, TrafficLightKind, TrafficLightMetrics, TrafficLightSide, TrafficLightsLayout, WindowChromeState};
use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::sdf::rounded_rect_sdf;
use mako_ui::tokens::ThemeTokens as Palette;
use shell_core::sonari::settings::WindowButtons;
use windows::Win32::Foundation::POINT;
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    HTMAXBUTTON, WM_NCHITTEST, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSEMOVE,
};

use super::SonariApp;
use crate::app_window::{AppWindowEvent, AppWindowHandler, MakoAppWindow, current_modifiers};

const WM_NCMOUSELEAVE: u32 = 0x02A2;

/// Windows 11's own sizes, in DIPs: a button and the drawing in it.
const BUTTON_W: f32 = 46.0;
const GLYPH: f32 = 10.0;
/// Its red, under Close.
const RED: u32 = 0xFF_C42B1C;

/// Where they are, in a bar `width` by `height` pixels; the Marbles `inset` DIPs from its start. A
/// window that is only `closed` has of Windows' that button and no other; the Marbles are always
/// three, as on the Mac, those it has no use for grey.
pub(super) fn place(buttons: WindowButtons, width: f32, height: f32, inset: f32, s: f32, closed: bool) -> TrafficLightsLayout {
    let none = ChromeRect::default();
    match buttons {
        WindowButtons::Marbles => {
            let bar = ChromeRect::new(0.0, 0.0, width, height);
            let metrics = TrafficLightMetrics::default();
            // On the Mac those of the settings are a little larger, and further from one another.
            let metrics = if closed { TrafficLightMetrics { diameter: 14.0, spacing: 23.0, ..metrics } } else { metrics };
            TrafficLightsLayout::compute_centered_in_band(bar, TrafficLightSide::Left, inset, s, metrics)
        }
        WindowButtons::Windows => {
            let wide = (BUTTON_W * s).round();
            let cell = |from_end: f32| ChromeRect::new(width - wide * from_end, 0.0, wide, height);
            let many = if closed { 1.0 } else { 3.0 };
            TrafficLightsLayout {
                group_rect: ChromeRect::new(width - wide * many, 0.0, wide * many, height),
                close: cell(1.0),
                maximize: if closed { none } else { cell(2.0) },
                minimize: if closed { none } else { cell(3.0) },
                scale: s,
                side: TrafficLightSide::Right,
            }
        }
    }
}

/// How much of a bar's end they take, in DIPs.
pub(super) fn room(buttons: WindowButtons, closed: bool) -> f32 {
    match buttons {
        WindowButtons::Marbles => 0.0,
        WindowButtons::Windows if closed => BUTTON_W,
        WindowButtons::Windows => BUTTON_W * 3.0,
    }
}

pub(super) fn are_windows(at: &TrafficLightsLayout) -> bool {
    at.side == TrafficLightSide::Right
}

/// Draws Windows' three: no plate at rest, one under the pointer, red under Close.
pub(super) fn draw(canvas: &mut Canvas<'_>, at: &TrafficLightsLayout, state: &WindowChromeState, palette: &Palette) {
    let s = at.scale;
    let paper = if palette.dark { 0xFF_FFFFFF } else { 0xFF_000000 };
    for kind in TrafficLightKind::ALL {
        let rect = at.rect_for(kind);
        if rect.is_empty() {
            continue;
        }
        let rect = RectF::new(rect.x, rect.y, rect.width, rect.height);
        let over = state.hovered == Some(kind) && state.pressed.is_none_or(|p| p == kind);
        let held = over && state.pressed == Some(kind);
        let close = kind == TrafficLightKind::Close;
        if over {
            let plate = match (close, held) {
                (true, false) => RED,
                (true, true) => with_alpha(RED, 0.9),
                (false, false) => with_alpha(paper, 0.10),
                (false, true) => with_alpha(paper, 0.06),
            };
            canvas.fill_rect(rect, plate);
        }
        let ink = match (close && over, over || state.focused) {
            (true, _) => with_alpha(0xFF_FFFFFF, if held { 0.7 } else { 1.0 }),
            (_, true) => with_alpha(paper, if held { 0.62 } else { 0.9 }),
            (_, false) => with_alpha(paper, 0.36),
        };
        glyph(canvas, kind, state.maximized, rect, ink, s);
    }
}

fn glyph(canvas: &mut Canvas<'_>, kind: TrafficLightKind, maximized: bool, rect: RectF, ink: u32, s: f32) {
    let side = (GLYPH * s).round();
    // Whole pixels, for its lines to be as sharp as Windows'.
    let line = s.floor().max(1.0);
    let x = (rect.center_x() - side * 0.5).round();
    let y = (rect.center_y() - side * 0.5).round();
    let around = RectF::new(x - line, y - line, side + line * 2.0, side + line * 2.0);
    let round = 1.5 * s;
    // Signed distance to a square's outline, and to the square whole.
    let whole = |r: RectF| move |px: f32, py: f32| rounded_rect_sdf(px, py, r, round).0;
    match kind {
        TrafficLightKind::Minimize => canvas.fill_rect(RectF::new(x, y + ((side - line) * 0.5).round(), side, line), ink),
        TrafficLightKind::Maximize if !maximized => {
            let square = whole(RectF::new(x, y, side, side));
            canvas.fill_sdf(around, ink, |px, py| {
                let d = square(px, py);
                d.max(-line - d)
            });
        }
        TrafficLightKind::Maximize => {
            let step = (2.0 * s).round();
            let front = whole(RectF::new(x, y + step, side - step, side - step));
            let back = whole(RectF::new(x + step, y, side - step, side - step));
            canvas.fill_sdf(around, ink, |px, py| {
                let (f, b) = (front(px, py), back(px, py));
                // What is behind shows only round the one before it.
                f.max(-line - f).min(b.max(-line - b).max(-f))
            });
        }
        TrafficLightKind::Close => {
            let (cx, cy, half) = (x + side * 0.5, y + side * 0.5, side * 0.5);
            let thick = line * 0.55;
            canvas.fill_sdf(around, ink, |px, py| {
                let (dx, dy) = ((px - cx).abs(), (py - cy).abs());
                // Folded, both strokes are the one from the middle to a corner.
                let along = ((dx + dy) * 0.5).min(half);
                ((dx - along).powi(2) + (dy - along).powi(2)).sqrt() - thick
            });
        }
    }
}

impl SonariApp {
    /// Windows offers its layouts over a maximize button it knows of. So Windows' own is told to it
    /// as one, and what the mouse then does there, which comes as news of the frame, is taken as
    /// what it does in the window.
    pub(super) fn caption_message(&mut self, window: &mut MakoAppWindow, msg: u32, wparam: usize, lparam: isize) -> Option<isize> {
        if msg == WM_NCMOUSELEAVE {
            if are_windows(&self.layout.lights) {
                self.on_event(window, AppWindowEvent::MouseLeave);
            }
            return None;
        }
        if !matches!(msg, WM_NCHITTEST | WM_NCMOUSEMOVE | WM_NCLBUTTONDOWN | WM_NCLBUTTONUP | WM_NCLBUTTONDBLCLK) || !are_windows(&self.layout.lights) {
            return None;
        }
        let mut at = POINT { x: i32::from(lparam as i16), y: i32::from((lparam >> 16) as i16) };
        // SAFETY: Turns a point of the screen into one of this thread's own window.
        let _ = unsafe { ScreenToClient(window.hwnd(), &mut at) };
        let (x, y) = (at.x as f32, at.y as f32);
        if msg == WM_NCHITTEST {
            let maximize = ChromeHitTarget::TrafficLight(TrafficLightKind::Maximize);
            return (self.chrome_hit_test(x, y) == maximize).then_some(HTMAXBUTTON as isize);
        }
        if wparam != HTMAXBUTTON as usize {
            return None;
        }
        let mods = current_modifiers();
        let event = match msg {
            WM_NCMOUSEMOVE => {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE | TME_NONCLIENT,
                    hwndTrack: window.hwnd(),
                    dwHoverTime: 0,
                };
                // SAFETY: Asks to be told when the mouse leaves this window's frame.
                let _ = unsafe { TrackMouseEvent(&mut track) };
                AppWindowEvent::MouseMove { x, y, mods }
            }
            WM_NCLBUTTONUP => AppWindowEvent::MouseUp { x, y, button: 0, mods },
            WM_NCLBUTTONDBLCLK => AppWindowEvent::DoubleClick { x, y, mods },
            _ => AppWindowEvent::MouseDown { x, y, button: 0, mods },
        };
        self.on_event(window, event);
        Some(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mako_chrome::{ChromeAnimation, WindowCapabilities};
    use mako_ui::tokens::ThemeTokens;

    #[test]
    fn windows_buttons_fill_the_bars_end_in_windows_order() {
        for s in [1.0f32, 1.25, 1.5, 2.0] {
            let (w, h) = ((900.0 * s).round(), (52.0 * s).round());
            let at = place(WindowButtons::Windows, w, h, 18.0, s, false);
            assert!(are_windows(&at));
            assert_eq!(at.close.right(), w, "up to the corner, where a pointer thrown there lands");
            assert_eq!((at.minimize.right(), at.maximize.right()), (at.maximize.x, at.close.x));
            assert_eq!(at.hit_button(w - 0.5, 0.0), Some(TrafficLightKind::Close));
            assert_eq!(at.hit_button(at.maximize.center_x(), h - 0.5), Some(TrafficLightKind::Maximize));
            assert_eq!(at.hit_button(at.minimize.x - 0.5, h * 0.5), None);
            assert!((room(WindowButtons::Windows, false) * s - at.group_rect.width).abs() < 2.0, "{s}");
        }
    }

    #[test]
    fn a_window_that_only_closes_has_that_button_alone() {
        let of = |buttons, closed| place(buttons, 700.0, 32.0, 8.0, 1.0, closed);
        let (all, one) = (of(WindowButtons::Windows, false), of(WindowButtons::Windows, true));
        assert_eq!(one.close, all.close, "where it is in any window");
        for gone in [all.minimize, all.maximize] {
            assert_eq!(one.hit_button(gone.center_x(), gone.center_y()), None);
            assert!(!one.contains_group(gone.center_x(), gone.center_y()));
        }
        assert!(one.minimize.is_empty() && one.maximize.is_empty());
        assert!(one.contains_group(one.close.center_x(), one.close.center_y()));
    }

    /// As on the Mac: the red one lit, the other two there, grey from the first frame and dead.
    #[test]
    fn of_the_marbles_of_a_window_that_only_closes_two_are_grey_and_dead() {
        let at = place(WindowButtons::Marbles, 973.0, 32.0, 9.0, 1.0, true);
        for (n, one) in [at.close, at.minimize, at.maximize].iter().enumerate() {
            assert_eq!((one.center_x(), one.center_y(), one.width, one.height), (16.0 + 23.0 * n as f32, 16.0, 14.0, 14.0), "where Safari has them");
        }
        let mut state = WindowChromeState::new(WindowCapabilities::DIALOG);
        assert_eq!(ChromeAnimation::from_state(&state).snapshot().disabled_t, [0.0, 1.0, 1.0], "never lit, not even for a moment");
        for dead in [at.minimize, at.maximize] {
            assert!(!dead.is_empty());
            state.on_pointer_move(&at, dead.center_x(), dead.center_y());
            assert!(state.hovered.is_none());
            assert!(!state.on_pointer_down(&at, dead.center_x(), dead.center_y()) || state.pressed.is_none());
        }
        state.on_pointer_down(&at, at.close.center_x(), at.close.center_y());
        assert_eq!(state.pressed, Some(TrafficLightKind::Close));
    }

    fn shot(state: &WindowChromeState, dark: bool, s: f32) -> (Vec<u32>, usize, TrafficLightsLayout) {
        let palette = if dark { ThemeTokens::dark() } else { ThemeTokens::light() };
        let (w, h) = ((160.0 * s) as usize, (52.0 * s) as usize);
        let at = place(WindowButtons::Windows, w as f32, h as f32, 0.0, s, false);
        let mut px = vec![if dark { 0xFF_202020 } else { 0xFF_F3F3F3 }; w * h];
        draw(&mut Canvas::new(&mut px, w, h), &at, state, &palette);
        (px, w, at)
    }

    #[test]
    fn only_the_one_under_the_pointer_has_a_plate_and_closes_is_red() {
        for dark in [false, true] {
            let mut state = WindowChromeState::new(WindowCapabilities::STANDARD);
            state.focused = true;
            let rest = shot(&state, dark, 1.0);
            let corner = |shot: &(Vec<u32>, usize, TrafficLightsLayout), kind| {
                let r = shot.2.rect_for(kind);
                shot.0[(r.y as usize + 2) * shot.1 + r.x as usize + 2]
            };
            let paper = rest.0[0];
            assert!(TrafficLightKind::ALL.iter().all(|&k| corner(&rest, k) == paper), "nothing under them at rest");
            state.hovered = Some(TrafficLightKind::Close);
            let red = shot(&state, dark, 1.0);
            assert_eq!(corner(&red, TrafficLightKind::Close), RED);
            assert_eq!(corner(&red, TrafficLightKind::Maximize), paper);
            state.hovered = Some(TrafficLightKind::Minimize);
            let lit = shot(&state, dark, 1.0);
            assert_ne!(corner(&lit, TrafficLightKind::Minimize), paper);
            // Held and taken off it, it is as at rest: letting go there does nothing.
            (state.hovered, state.pressed) = (Some(TrafficLightKind::Close), Some(TrafficLightKind::Minimize));
            assert_eq!(corner(&shot(&state, dark, 1.0), TrafficLightKind::Close), paper);
        }
    }

    #[test]
    fn a_maximized_window_shows_the_way_back() {
        let mut state = WindowChromeState::new(WindowCapabilities::STANDARD);
        let whole = shot(&state, true, 1.0).0;
        state.maximized = true;
        assert_ne!(whole, shot(&state, true, 1.0).0);
    }

    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows --lib win_buttons_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNGs to look at"]
    fn win_buttons_snapshot() {
        let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
        for s in [1.0f32, 1.5, 2.0] {
            let (mut sheet, mut wide) = (Vec::new(), 0);
            for dark in [false, true] {
                for n in 0..6 {
                    let mut state = WindowChromeState::new(WindowCapabilities::STANDARD);
                    state.focused = n != 1;
                    state.maximized = n == 2;
                    state.hovered = [None, None, None, Some(TrafficLightKind::Minimize), Some(TrafficLightKind::Maximize), Some(TrafficLightKind::Close)][n];
                    let (px, w, _) = shot(&state, dark, s);
                    wide = w;
                    sheet.extend(px);
                }
            }
            let rgb: Vec<u8> = sheet.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
            let png = crate::test_png::encode_png(wide as u32, (sheet.len() / wide) as u32, &rgb);
            std::fs::write(dir.join(format!("win-buttons-{}.png", (s * 100.0) as u32)), png).unwrap();
        }
    }
}
