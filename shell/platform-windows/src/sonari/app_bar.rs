//! The slim bar over an app: the window's buttons, Back and Forward, the page's title and what is
//! done with it, in the toolbar's own glass at a smaller size. With the bar put away there is only
//! what moves and closes the window, in the site's colour.

use mako_ui::canvas::Canvas;
use mako_ui::color::with_alpha;
use mako_ui::geom::RectF;
use mako_ui::text::FontFace;
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use shell_core::sonari::extension_bar::fitting;
use shell_core::sonari::settings::TabLayout;

use super::glass::{self, EDGE, ITEM, Weight, ink};
use super::layout::{Hit, Layout, LayoutInput, snap};
use super::scene::{Scene, View};
use super::start_buttons::Beside;
use super::toolbar_marks::{DOWNLOADS_RING, Icon};
use super::win_buttons;

const BAR_H: f32 = 40.0;
/// What is left of it when it is put away.
const STRIP_H: f32 = 30.0;
/// One of its buttons, a smaller toolbar's.
const CELL: f32 = 30.0;
/// The least room a title is worth.
const TITLE_LEAST: f32 = 48.0;

/// How tall what is over the page is.
pub(super) fn height(hides_bar: bool) -> f32 {
    if hides_bar { STRIP_H } else { BAR_H }
}

/// What an app's bar has that Sonari's toolbar has not.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct AppBar {
    pub hidden: bool,
    /// The app's own menu.
    pub more: RectF,
    pub title: RectF,
}

impl Layout {
    /// The window of an app. What only Sonari's toolbar has is nowhere.
    pub(super) fn of_app(input: LayoutInput<'_>, hidden: bool) -> Self {
        let bare = LayoutInput {
            mode: TabLayout::Separate,
            tabs: 0,
            pinned: 0,
            active: 0,
            favorites: None,
            sidebar: false,
            home: false,
            favorites_button: false,
            privacy_button: false,
            slide: None,
            drops: &[],
            ..input
        };
        let (downloads, extensions) = (input.downloads, input.extensions);
        let mut l = Self::compute_with(bare, Beside::Arrow);
        let (s, w, h) = (l.scale, l.width, input.height.max(1) as f32);
        for rect in [&mut l.sidebar_button, &mut l.nav_group, &mut l.back, &mut l.forward, &mut l.actions_group, &mut l.address, &mut l.page_menu, &mut l.address_text] {
            *rect = RectF::default();
        }
        for rect in [&mut l.reload, &mut l.share, &mut l.new_tab, &mut l.overview] {
            *rect = RectF::default();
        }
        (l.downloads, l.extensions, l.extensions_more, l.lead) = (None, Vec::new(), None, RectF::default());
        l.start = Default::default();
        let mut bar = AppBar { hidden, more: RectF::default(), title: RectF::default() };
        if l.has_chrome() {
            let bar_h = (height(hidden) * s).round();
            l.toolbar = RectF::new(0.0, 0.0, w, bar_h);
            l.chrome = l.toolbar;
            l.page = RectF::new(0.0, bar_h, w, (h - bar_h).max(0.0));
            (l.favorites_clip, l.strip_clip) = (bar_h, bar_h);
            l.lights = win_buttons::place(input.buttons, w, bar_h, 14.0, s, false);
            if hidden {
                // What hangs from the bar's title hangs from the middle of what is left of it.
                l.address = l.toolbar;
            } else {
                l.place_buttons(&mut bar, downloads, extensions);
            }
        }
        l.app = Some(bar);
        l
    }

    fn place_buttons(&mut self, bar: &mut AppBar, downloads: bool, extensions: usize) {
        let s = self.scale;
        let theirs = win_buttons::are_windows(&self.lights);
        let (start, end) = if theirs { (EDGE * s, self.lights.group_rect.x - EDGE * s) } else { (self.lights.group_rect.right() + 14.0 * s, self.width - EDGE * s) };
        let side = (CELL * s).round();
        let top = ((self.toolbar.height - side) * 0.5).round();
        let cell = |x: f32| snap(RectF::new(x, top, side, side));
        self.nav_group = snap(RectF::new(start, top, side * 2.0, side));
        self.back = cell(self.nav_group.x);
        self.forward = cell(self.nav_group.x + side);
        let mut next = snap(RectF::new(end, 0.0, 0.0, 0.0)).x;
        let mut before = || {
            next -= side;
            cell(next)
        };
        bar.more = before();
        self.share = before();
        // What hangs from the page's own button elsewhere hangs from the app's here.
        self.page_menu = bar.more;
        self.downloads = downloads.then(&mut before);
        // The title keeps the least it is worth.
        let taken = 2 + usize::from(downloads);
        let room = end - side * taken as f32 - self.nav_group.right() - (EDGE * 2.0 + TITLE_LEAST) * s;
        let shown = fitting(extensions, side, room, side);
        self.extensions_more = (shown < extensions).then(&mut before);
        self.extensions = (0..shown).map(|_| before()).collect();
        self.extensions.reverse();
        self.actions_group = snap(RectF::new(next, top, end - next, side));
        // In the middle of the window, as far as both ends leave it there.
        let gap = EDGE * s;
        let room = (self.width * 0.5 - self.nav_group.right() - gap).min(self.actions_group.x - gap - self.width * 0.5);
        let (from, to) = (self.nav_group.right() + gap, self.actions_group.x - gap);
        bar.title = if room * 2.0 >= (to - from) * 0.6 {
            snap(RectF::new(self.width * 0.5 - room, 0.0, room * 2.0, self.toolbar.height))
        } else {
            snap(RectF::new(from, 0.0, (to - from).max(0.0), self.toolbar.height))
        };
        // What hangs from the address elsewhere hangs from the title here.
        self.address = snap(RectF::new(bar.title.x, top, bar.title.width, side));
    }

    /// What of an app's bar is at a point.
    pub(super) fn app_hit(&self, bar: &AppBar, x: f32, y: f32) -> Option<Hit> {
        let on = |rect: RectF| rect.width > 0.0 && rect.contains(x, y);
        let some = |rect: Option<RectF>| rect.is_some_and(on);
        if let Some(n) = self.extensions.iter().position(|&r| on(r)) {
            return Some(Hit::Extension(n));
        }
        [
            (on(self.back), Hit::Back),
            (on(self.forward), Hit::Forward),
            (some(self.extensions_more), Hit::MoreExtensions),
            (some(self.downloads), Hit::Downloads),
            (on(self.share), Hit::Share),
            (on(bar.more), Hit::AppMenu),
        ]
        .into_iter()
        .find_map(|(there, hit)| there.then_some(hit))
    }
}

impl Scene {
    pub(super) fn draw_app_bar(&mut self, canvas: &mut Canvas<'_>, layout: &Layout, bar: &AppBar, view: &View<'_>, palette: &Palette, dark: bool) {
        let s = layout.scale;
        self.draw_app_base(canvas, layout, view, palette, dark);
        let line = s.round().max(1.0);
        let foot = layout.chrome.bottom() - line;
        canvas.fill_rect(RectF::new(0.0, foot, layout.width, line), with_alpha(palette.separator, if view.tint.is_some() { 0.5 } else { 1.0 }));
        self.draw_lights(canvas, &layout.lights, &view.lights, palette);
        if let Some(done) = view.progress {
            let thick = (2.0 * s).round().max(1.0);
            canvas.fill_rect(RectF::new(0.0, layout.chrome.bottom() - thick, (layout.width * done.clamp(0.0, 1.0)).max(thick), thick), palette.blue);
        }
        if bar.hidden {
            return;
        }
        let front = view.lights.state.focused;
        let small = s * CELL / ITEM;
        let ink = |weight: Weight, enabled: bool| ink(palette.dark, weight, enabled, front);
        let lit = |hit| {
            let motion = view.buttons.motion(hit);
            motion.hover + motion.press > 0.001
        };
        if !lit(Hit::Back) && !lit(Hit::Forward) {
            glass::divider(canvas, layout.back.right(), layout.nav_group.center_y(), palette.dark, small);
        }
        let (back, forward) = view.history;
        let buttons = [
            (Some(layout.back), Icon::Back, Hit::Back, ink(Weight::Soft, back), back),
            (Some(layout.forward), Icon::Forward, Hit::Forward, ink(Weight::Soft, forward), forward),
            (layout.downloads, Icon::Downloads, Hit::Downloads, ink(Weight::Full, true), true),
            (Some(layout.share), Icon::Share, Hit::Share, ink(Weight::Full, true), true),
        ];
        for (rect, icon, hit, color, enabled) in buttons {
            let Some(rect) = rect else {
                continue;
            };
            if enabled {
                let motion = view.buttons.motion(hit);
                glass::well(canvas, rect, motion.hover, motion.press, palette.dark, small);
            }
            self.marks.draw(canvas, icon, rect.x, rect.y, color, small);
        }
        self.draw_extensions(canvas, layout, view, palette, layout.actions_group, CELL / ITEM);
        if let Some((rect, (true, done, got))) = layout.downloads.zip(view.downloads) {
            // Round the symbol's own circle, as in the toolbar.
            let (from, to) = done.map_or_else(
                || {
                    let turn = (got / (512 * 1024)) as f32 * 0.07 % 1.0;
                    (turn, turn + 0.28)
                },
                |done| (0.0, done.clamp(0.02, 1.0)),
            );
            let (cx, cy, radius) = DOWNLOADS_RING;
            super::marks::ring(canvas, rect.x + cx * small, rect.y + cy * small, radius * small, 1.9 * small, from, to, palette.blue);
        }
        let motion = view.buttons.motion(Hit::AppMenu);
        glass::well(canvas, bar.more, motion.hover, motion.press, palette.dark, small);
        let dot = 2.9 * s;
        for n in [-1.0, 0.0, 1.0] {
            let cx = bar.more.center_x() + n * 5.0 * s;
            canvas.fill_rounded_rect(RectF::new(cx - dot * 0.5, bar.more.center_y() - dot * 0.5, dot, dot), dot * 0.5, ink(Weight::Full, true));
        }
        let title = view.notice.or(view.app).unwrap_or_default();
        if bar.title.width >= TITLE_LEAST * s {
            let size = (Typography::BODY * s).round();
            let wide = self.text.measure_width(title, FontFace::Semibold, size).ceil().min(bar.title.width);
            // One pixel more: a title that just fits is not to end in dots.
            let at = RectF::new((bar.title.center_x() - wide * 0.5).round(), bar.title.y, wide + 1.0, bar.title.height);
            self.text.draw_text_in_rect(canvas, title, at, FontFace::Semibold, size, with_alpha(palette.primary, if front { 0.88 } else { 0.42 }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell_core::sonari::settings::WindowButtons;

    fn input(width: u32, scale: f32, buttons: WindowButtons) -> LayoutInput<'static> {
        LayoutInput {
            width: (width as f32 * scale) as u32,
            height: (600.0 * scale) as u32,
            scale,
            mode: TabLayout::Compact,
            tabs: 3,
            pinned: 1,
            active: 1,
            favorites: None,
            sidebar: true,
            full_screen: false,
            close_right: false,
            downloads: true,
            extensions: 2,
            home: true,
            favorites_button: true,
            privacy_button: true,
            buttons,
            slide: None,
            drops: &[],
        }
    }

    #[test]
    fn every_button_is_hit_where_it_is_and_the_rest_moves_the_window() {
        for buttons in [WindowButtons::Marbles, WindowButtons::Windows] {
            for scale in [1.0, 1.25, 1.5, 2.0] {
                for width in [360, 420, 900, 1600] {
                    let l = Layout::of_app(input(width, scale, buttons), false);
                    let bar = l.app.unwrap();
                    // The extensions give way to the title, under a button of their own.
                    assert_eq!(l.extensions_more.is_some(), l.extensions.len() < 2, "{width} {scale}");
                    assert!(width < 900 || l.extensions.len() == 2);
                    let mut all = vec![
                        (l.back, Hit::Back),
                        (l.forward, Hit::Forward),
                        (l.downloads.unwrap(), Hit::Downloads),
                        (l.share, Hit::Share),
                        (bar.more, Hit::AppMenu),
                    ];
                    all.extend(l.extensions.iter().enumerate().map(|(n, &r)| (r, Hit::Extension(n))));
                    all.extend(l.extensions_more.map(|r| (r, Hit::MoreExtensions)));
                    for (n, (rect, hit)) in all.iter().enumerate() {
                        assert_eq!(l.hit_test(rect.center_x(), rect.center_y(), &[]), Some(*hit));
                        assert!(rect.x >= 0.0 && rect.right() <= l.width && rect.bottom() <= l.chrome.height);
                        assert!(all[n + 1..].iter().all(|(other, _)| other.x >= rect.right() || other.right() <= rect.x), "{width} {scale} {hit:?}");
                    }
                    assert!(bar.title.x >= l.nav_group.right() && bar.title.right() <= l.actions_group.x || bar.title.width == 0.0);
                    if bar.title.width > 0.0 {
                        assert!(l.is_drag_area(bar.title.center_x(), bar.title.center_y()), "the title is where the window is held");
                    }
                    assert_eq!(l.page.y, l.chrome.height);
                    assert_eq!(l.page.bottom(), (600.0 * scale).floor());
                }
            }
        }
    }

    #[test]
    fn without_its_bar_the_window_can_still_be_moved_and_closed() {
        let l = Layout::of_app(input(500, 1.0, WindowButtons::Marbles), true);
        assert_eq!(l.chrome.height, STRIP_H);
        let close = l.lights.close;
        assert!(l.lights.hit_button(close.x + close.width * 0.5, close.y + close.height * 0.5).is_some());
        assert!(l.is_drag_area(300.0, 15.0));
        assert_eq!(l.hit_test(300.0, 15.0, &[]), None);
        assert_eq!(l.actions_group.width, 0.0);
    }

    #[test]
    fn a_page_in_full_screen_has_all_of_the_window() {
        let l = Layout::of_app(LayoutInput { full_screen: true, ..input(500, 1.0, WindowButtons::Marbles) }, false);
        assert!(!l.has_chrome());
        assert_eq!((l.page.y, l.page.height), (0.0, 600.0));
    }
}
