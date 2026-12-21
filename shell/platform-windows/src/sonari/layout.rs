//! Sonari's geometry in physical pixels, in Safari's two tab layouts.
//!
//! Separate: the toolbar (marbles, sidebar, back, forward, the Smart Search field centred,
//! share, new tab, tab overview), then the Favorites bar and the tab bar when shown.
//! Compact: the tabs sit in the toolbar itself and the tab in front is the Smart Search field.
//! The sidebar, when open, takes a column on the left under the toolbar.

use mako_chrome::{ChromeRect, TrafficLightMetrics, TrafficLightSide, TrafficLightsLayout};
use shell_core::sonari::settings::TabLayout;
use shell_ui::RectF;

use super::glass::{EDGE, GAP, ITEM};
use super::transitions::Slide;

/// Sizes in DIPs.
pub(super) const TOOLBAR_H: f32 = 52.0;
pub(super) const TAB_STRIP_H: f32 = 34.0;
pub(super) const FAVORITES_H: f32 = 28.0;
pub(super) const SIDEBAR_W: f32 = 264.0;
/// The height of every glass capsule of the toolbar, and the width of the buttons in them.
const CAPSULE_H: f32 = ITEM;
const ITEM_W: f32 = ITEM;
const FIELD_MOST_W: f32 = 640.0;
/// A pinned tab is a square of the bar's height.
const PINNED_W: f32 = 40.0;
const COMPACT_TAB_MOST: f32 = 240.0;
const COMPACT_TAB_LEAST: f32 = 34.0;
const COMPACT_FIELD_LEAST: f32 = 260.0;

/// A control of the chrome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hit {
    Sidebar,
    Back,
    Forward,
    PageMenu,
    Address,
    Reload,
    Share,
    Downloads,
    /// The extensions' corner.
    Extensions,
    NewTab,
    Overview,
    Tab(usize),
    TabClose(usize),
    TabAudio(usize),
    Favorite(usize),
}

impl Hit {
    /// A button that answers a click with a menu rather than an action of its own.
    pub(super) fn opens_menu(self) -> bool {
        matches!(self, Self::PageMenu | Self::Share)
    }
}

#[derive(Clone, Debug)]
pub(super) struct LayoutInput<'a> {
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub mode: TabLayout,
    pub tabs: usize,
    pub pinned: usize,
    /// The tab in front (Compact makes it the address field).
    pub active: usize,
    /// Each favorite's label width in pixels, when the Favorites bar shows.
    pub favorites: Option<&'a [f32]>,
    pub sidebar: bool,
    /// A page shows something full screen: no chrome at all.
    pub full_screen: bool,
    /// The Downloads button shows (the list has files).
    pub downloads: bool,
    /// The extensions' button shows (some are installed).
    pub extensions: bool,
    /// How far open the sliding parts are while they move; None when they are where they go.
    pub slide: Option<Slide>,
}

#[derive(Clone, Debug)]
pub(super) struct Layout {
    pub width: f32,
    pub scale: f32,
    pub mode: TabLayout,
    pub lights: TrafficLightsLayout,
    pub toolbar: RectF,
    pub sidebar_button: RectF,
    pub back: RectF,
    pub forward: RectF,
    /// The glass capsules around Back and Forward, and around the buttons at the end.
    pub nav_group: RectF,
    pub actions_group: RectF,
    /// The Smart Search field: in Compact, the tab in front.
    pub address: RectF,
    pub page_menu: RectF,
    /// Where the field's text goes, between the page menu and Reload.
    pub address_text: RectF,
    pub reload: RectF,
    pub share: RectF,
    pub downloads: Option<RectF>,
    pub extensions: Option<RectF>,
    pub new_tab: RectF,
    pub overview: RectF,
    pub favorites_bar: Option<RectF>,
    /// Above these lines the Favorites bar and the tab strip are hidden while they slide.
    pub favorites_clip: f32,
    pub strip_clip: f32,
    pub favorites: Vec<RectF>,
    pub tab_strip: Option<RectF>,
    pub tabs: Vec<RectF>,
    pub pinned: usize,
    pub sidebar: Option<RectF>,
    /// The toolbar, the Favorites bar and the tab bar together: what Sonari draws above.
    pub chrome: RectF,
    /// Where the page goes.
    pub page: RectF,
}

fn snap(rect: RectF) -> RectF {
    let x = rect.x.round();
    let y = rect.y.round();
    RectF::new(
        x,
        y,
        (rect.right().round() - x).max(0.0),
        (rect.bottom().round() - y).max(0.0),
    )
}

impl Layout {
    pub(super) fn compute(input: LayoutInput<'_>) -> Self {
        let s = input.scale.max(0.5);
        let w = input.width.max(1) as f32;
        let h = input.height.max(1) as f32;
        let toolbar_h = (TOOLBAR_H * s).round();
        let lights = TrafficLightsLayout::compute_centered_in_band(
            ChromeRect::new(0.0, 0.0, w, toolbar_h),
            TrafficLightSide::Left,
            18.0,
            s,
            TrafficLightMetrics::default(),
        );
        let middle = |height: f32| ((toolbar_h - height) * 0.5).round();
        // Every glass capsule of the toolbar is one height, and every button in them one
        // width, as in Safari 26.
        let capsule = (CAPSULE_H * s).round();
        let item = (ITEM_W * s).round();
        let top = middle(capsule);
        let cell = |x: f32| snap(RectF::new(x, top, item, capsule));
        // The sidebar runs the window's height, as in Safari: the marbles sit on it, and the
        // toolbar starts where it ends. While it slides, the toolbar goes with its edge.
        let slide = input.slide.unwrap_or_else(|| input.settled());
        let open = if input.full_screen { 0.0 } else { slide.sidebar };
        let sidebar_w = (SIDEBAR_W * s).round().min(w * 0.5);
        let left = (sidebar_w * open).round();
        // The sidebar button carries a chevron for its menu.
        let wide_button = (item * 1.5).round();
        let closed_x = lights.group_rect.right() + 14.0 * s;
        let open_x = sidebar_w - GAP * s - wide_button;
        let sidebar_x = closed_x + (open_x - closed_x) * open;
        let sidebar_button = snap(RectF::new(sidebar_x, top, wide_button, capsule));
        // Back and Forward share one capsule, and so do the buttons at the end.
        let nav_group = snap(RectF::new(sidebar_button.right().max(left) + GAP * s, top, item * 2.0, capsule));
        let back = cell(nav_group.x);
        let forward = cell(nav_group.x + item);
        let count = 3.0 + f32::from(u8::from(input.downloads)) + f32::from(u8::from(input.extensions));
        let actions_group = snap(RectF::new(w - EDGE * s - item * count, top, item * count, capsule));
        let extensions = input.extensions.then(|| cell(actions_group.x));
        let downloads = input.downloads.then(|| cell(actions_group.x + if input.extensions { item } else { 0.0 }));
        let share = cell(actions_group.right() - item * 3.0);
        let new_tab = cell(actions_group.right() - item * 2.0);
        let overview = cell(actions_group.right() - item);

        let room_left = nav_group.right() + EDGE * s;
        let room_right = actions_group.x - EDGE * s;
        let field_h = capsule;

        let toolbar = RectF::new(left, 0.0, w - left, toolbar_h);
        let mut y = toolbar_h;
        let mut tabs = Vec::new();
        let mut tab_strip = None;
        let address;
        match input.mode {
            TabLayout::Separate => {
                let field_w = (room_right - room_left).min(FIELD_MOST_W * s).max(0.0);
                let field_x = (w * 0.5 - field_w * 0.5)
                    .min(room_right - field_w)
                    .max(room_left);
                address = snap(RectF::new(field_x, middle(field_h), field_w, field_h));
            }
            TabLayout::Compact => {
                let (row, field) = compact_tabs(&input, room_left, room_right, s, |wide| {
                    RectF::new(0.0, middle(field_h), wide, field_h)
                });
                tabs = row;
                address = field;
            }
        }
        // A part that slides comes down from under what is above it, clipped there.
        let favorites_clip = y;
        let favorites_bar = (slide.favorites > 0.0).then(|| {
            let full = (FAVORITES_H * s).round();
            let shown = (full * slide.favorites).round();
            let bar = RectF::new(left, y + shown - full, w - left, full);
            y += shown;
            bar
        });
        let favorites = match (favorites_bar, input.favorites) {
            (Some(bar), Some(widths)) => {
                let mut x = left + EDGE * s;
                let item_h = (22.0 * s).round();
                widths
                    .iter()
                    .map(|&label| {
                        let wide = (label + 20.0 * s).min(200.0 * s);
                        let rect = snap(RectF::new(
                            x,
                            bar.y + ((bar.height - item_h) * 0.5).round(),
                            wide,
                            item_h,
                        ));
                        x += wide + 2.0 * s;
                        rect
                    })
                    .filter(|r| r.right() <= w - EDGE * s)
                    .collect()
            }
            _ => Vec::new(),
        };
        let strip_clip = y;
        if input.mode == TabLayout::Separate && slide.strip > 0.0 && input.tabs >= 1 {
            let full = (TAB_STRIP_H * s).round();
            let shown = (full * slide.strip).round();
            let strip = RectF::new(left, y + shown - full, w - left, full);
            y += shown;
            tabs = separate_tabs(&input, strip, s);
            tab_strip = Some(strip);
        }

        let side = (input.icon_px(s) as f32 + 6.0 * s).round();
        let page_menu = snap(RectF::new(
            address.x + 4.0 * s,
            address.y + ((address.height - side) * 0.5).round(),
            side,
            side,
        ));
        let reload_side = (24.0 * s).round();
        let reload = snap(RectF::new(
            address.right() - 4.0 * s - reload_side,
            address.y + ((address.height - reload_side) * 0.5).round(),
            reload_side,
            reload_side,
        ));
        let text_x = page_menu.right() + 4.0 * s;
        let address_text = RectF::new(
            text_x,
            address.y,
            (reload.x - 4.0 * s - text_x).max(4.0),
            address.height,
        );

        let chrome_bottom = y;
        let sidebar = (left > 0.0).then(|| RectF::new(left - sidebar_w, 0.0, sidebar_w, h));
        let (chrome, page) = if input.full_screen {
            (RectF::new(0.0, 0.0, w, 0.0), RectF::new(0.0, 0.0, w, h))
        } else {
            (
                RectF::new(0.0, 0.0, w, chrome_bottom),
                RectF::new(left, chrome_bottom, w - left, (h - chrome_bottom).max(0.0)),
            )
        };
        Self {
            width: w,
            scale: s,
            mode: input.mode,
            lights,
            toolbar,
            sidebar_button,
            back,
            forward,
            nav_group,
            actions_group,
            address,
            page_menu,
            address_text,
            reload,
            share,
            downloads,
            extensions,
            new_tab,
            overview,
            favorites_bar,
            favorites,
            favorites_clip,
            strip_clip,
            tab_strip,
            tabs,
            pinned: input.pinned.min(input.tabs),
            sidebar,
            chrome,
            page,
        }
    }

    pub(super) fn has_chrome(&self) -> bool {
        self.chrome.height > 0.0
    }

    fn is_pinned(&self, index: usize) -> bool {
        index < self.pinned
    }

    /// "Add" near the end of the address field, on an extension's page in the store.
    pub(super) fn add_button(&self) -> RectF {
        let s = self.scale;
        let width = (88.0 * s).round();
        let inset = (4.0 * s).round();
        RectF::new(
            self.reload.x - width - inset,
            self.address.y + inset,
            width,
            self.address.height - inset * 2.0,
        )
    }

    /// The × that closes tab `index`, at its leading end (none on pinned tabs).
    pub(super) fn tab_close(&self, index: usize) -> Option<RectF> {
        if self.is_pinned(index) {
            return None;
        }
        let tab = self.tabs.get(index)?;
        let side = (16.0 * self.scale).round();
        Some(snap(RectF::new(
            tab.x + 6.0 * self.scale,
            tab.y + ((tab.height - side) * 0.5).round(),
            side,
            side,
        )))
    }

    /// The speaker that mutes tab `index`, at its trailing end.
    pub(super) fn tab_audio(&self, index: usize) -> Option<RectF> {
        if self.is_pinned(index) {
            return None;
        }
        let tab = self.tabs.get(index)?;
        let side = (16.0 * self.scale).round();
        Some(snap(RectF::new(
            tab.right() - 6.0 * self.scale - side,
            tab.y + ((tab.height - side) * 0.5).round(),
            side,
            side,
        )))
    }

    pub(super) fn hit_test(&self, x: f32, y: f32, audio: &[bool]) -> Option<Hit> {
        if !self.has_chrome() || !self.chrome.contains(x, y) {
            return None;
        }
        for (rect, hit) in [
            (self.sidebar_button, Hit::Sidebar),
            (self.back, Hit::Back),
            (self.forward, Hit::Forward),
            (self.page_menu, Hit::PageMenu),
            (self.reload, Hit::Reload),
            (self.share, Hit::Share),
            (self.new_tab, Hit::NewTab),
            (self.overview, Hit::Overview),
        ] {
            if rect.contains(x, y) {
                return Some(hit);
            }
        }
        if self.downloads.is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::Downloads);
        }
        if self.extensions.is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::Extensions);
        }
        if self.address.contains(x, y) {
            return Some(Hit::Address);
        }
        if let Some(index) = self.favorites.iter().position(|r| r.contains(x, y)) {
            return Some(Hit::Favorite(index));
        }
        let index = self.tabs.iter().position(|tab| tab.contains(x, y))?;
        if self.tab_close(index).is_some_and(|r| r.contains(x, y)) {
            return Some(Hit::TabClose(index));
        }
        if audio.get(index).copied().unwrap_or(false)
            && self.tab_audio(index).is_some_and(|r| r.contains(x, y))
        {
            return Some(Hit::TabAudio(index));
        }
        Some(Hit::Tab(index))
    }

    /// Where dragging moves the window: the toolbar and the bars outside their controls.
    pub(super) fn is_drag_area(&self, x: f32, y: f32) -> bool {
        self.has_chrome()
            && self.chrome.contains(x, y)
            && self.lights.hit_button(x, y).is_none()
            && self.hit_test(x, y, &[]).is_none()
    }

    /// The tab a dragged tab would take the place of, with the pointer at `x`.
    pub(super) fn tab_slot(&self, x: f32) -> Option<usize> {
        if self.tabs.is_empty() {
            return None;
        }
        Some(
            self.tabs
                .iter()
                .position(|tab| x < tab.center_x())
                .unwrap_or(self.tabs.len())
                .min(self.tabs.len() - 1),
        )
    }

    /// The physical pixels the page covers.
    pub(super) fn page_bounds(&self) -> super::web::Bounds {
        super::web::Bounds {
            x: self.page.x as i32,
            y: self.page.y as i32,
            width: self.page.width as i32,
            height: self.page.height as i32,
        }
    }
}

impl LayoutInput<'_> {
    /// Where the sliding parts go.
    pub(super) fn settled(&self) -> Slide {
        let open = |b: bool| if b { 1.0 } else { 0.0 };
        Slide {
            sidebar: open(self.sidebar && !self.full_screen),
            strip: open(self.mode == TabLayout::Separate && self.tabs >= 2),
            favorites: open(self.favorites.is_some()),
        }
    }

    fn icon_px(&self, s: f32) -> u32 {
        (16.0 * s).round() as u32
    }
}

/// Separate: pinned tabs as squares at the start, the others share the rest equally.
fn separate_tabs(input: &LayoutInput<'_>, strip: RectF, s: f32) -> Vec<RectF> {
    let pinned = input.pinned.min(input.tabs);
    let left = strip.x + 8.0 * s;
    let pin_w = (PINNED_W * s).round();
    let rest = input.tabs - pinned;
    let start = left + pinned as f32 * (pin_w + 2.0 * s);
    let each = if rest > 0 {
        ((strip.right() - 8.0 * s - start) / rest as f32).max(1.0)
    } else {
        0.0
    };
    let y = strip.y + 4.0 * s;
    let tab_h = strip.height - 8.0 * s;
    (0..input.tabs)
        .map(|n| {
            if n < pinned {
                snap(RectF::new(
                    left + n as f32 * (pin_w + 2.0 * s),
                    y,
                    pin_w,
                    tab_h,
                ))
            } else {
                let k = (n - pinned) as f32;
                snap(RectF::new(
                    start + each * k + 1.0 * s,
                    y,
                    each - 2.0 * s,
                    tab_h,
                ))
            }
        })
        .collect()
}

/// Compact: the tabs in the toolbar between `left` and `right`; the one in front is wide
/// enough to type in and is the address field.
fn compact_tabs(
    input: &LayoutInput<'_>,
    left: f32,
    right: f32,
    s: f32,
    shape: impl Fn(f32) -> RectF,
) -> (Vec<RectF>, RectF) {
    let count = input.tabs.max(1);
    let active = input.active.min(count - 1);
    let pinned = input.pinned.min(count);
    let room = (right - left).max(0.0);
    let pin_w = (PINNED_W * s).round();
    let others = count - 1;
    let pinned_others = if active < pinned { pinned - 1 } else { pinned };
    let plain_others = others - pinned_others;
    let after_pins = room - pinned_others as f32 * (pin_w + 2.0 * s);
    // The field takes what it needs; the other tabs share the rest, down to icons.
    let field_least = (COMPACT_FIELD_LEAST * s).min(after_pins);
    let each = if plain_others > 0 {
        ((after_pins - field_least) / plain_others as f32 - 2.0 * s)
            .clamp(COMPACT_TAB_LEAST * s, COMPACT_TAB_MOST * s)
    } else {
        0.0
    };
    let field_w = (after_pins - plain_others as f32 * (each + 2.0 * s))
        .min(FIELD_MOST_W * s)
        .max(field_least.min(after_pins))
        .max(0.0);
    let template = shape(field_w);
    let mut x = left;
    let mut out = Vec::with_capacity(count);
    let mut field = RectF::default();
    for n in 0..count {
        let wide = if n == active {
            field_w
        } else if n < pinned {
            pin_w
        } else {
            each
        };
        let rect = snap(RectF::new(x, template.y, wide, template.height));
        if n == active {
            field = rect;
        }
        out.push(rect);
        x += wide + 2.0 * s;
    }
    // A lone tab's field is centred, as in Separate.
    if count == 1 {
        let wide = field_w.min(FIELD_MOST_W * s);
        let cx = ((left + right) * 0.5 - wide * 0.5).max(left);
        field = snap(RectF::new(cx, template.y, wide, template.height));
        out[0] = field;
    }
    if input.tabs == 0 {
        out.clear();
    }
    (out, field)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(width: u32, scale: f32, mode: TabLayout, tabs: usize, pinned: usize) -> Layout {
        Layout::compute(LayoutInput {
            width,
            height: 800,
            scale,
            mode,
            tabs,
            pinned,
            active: tabs.saturating_sub(1),
            favorites: None,
            sidebar: false,
            full_screen: false,
            downloads: false,
            slide: None,
            extensions: false,
        })
    }

    #[test]
    fn the_toolbar_has_safaris_buttons_in_order_and_the_field_between() {
        for scale in [1.0, 1.5, 2.0] {
            for mode in [TabLayout::Separate, TabLayout::Compact] {
                let l = layout((1400.0 * scale) as u32, scale, mode, 3, 0);
                let order = [
                    l.sidebar_button,
                    l.back,
                    l.forward,
                    l.address,
                    l.share,
                    l.new_tab,
                    l.overview,
                ];
                for pair in order.windows(2) {
                    assert!(pair[0].right() <= pair[1].x, "{mode:?} {scale}");
                }
                assert!(l.lights.group_rect.right() < l.sidebar_button.x);
                assert!(l.page_menu.right() <= l.address_text.x);
                assert!(l.address_text.right() <= l.reload.x);
            }
        }
        let wide = layout(1400, 1.0, TabLayout::Separate, 1, 0);
        assert!((wide.address.center_x() - 700.0).abs() <= 1.0, "centred");
    }

    #[test]
    fn every_glass_capsule_is_one_height_on_one_line() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for downloads in [false, true] {
                let l = Layout::compute(LayoutInput {
                    width: (1300.0 * scale) as u32,
                    height: 800,
                    scale,
                    mode: TabLayout::Separate,
                    tabs: 2,
                    pinned: 0,
                    active: 0,
                    favorites: None,
                    sidebar: false,
                    full_screen: false,
                    downloads,
                    slide: None,
                    extensions: false,
                });
                let capsules = [l.sidebar_button, l.nav_group, l.address, l.actions_group];
                for c in capsules {
                    assert_eq!(c.height, capsules[0].height, "{scale}");
                    assert_eq!(c.center_y(), capsules[0].center_y(), "{scale}");
                }
                let mut buttons = vec![l.back, l.forward, l.share, l.new_tab, l.overview];
                buttons.extend(l.downloads);
                for b in &buttons {
                    assert_eq!(b.width, l.back.width, "one width for every button");
                    assert!(l.nav_group.contains(b.center_x(), b.center_y()) || l.actions_group.contains(b.center_x(), b.center_y()));
                }
            }
        }
    }

    #[test]
    fn separate_shows_the_tab_bar_from_two_tabs_with_pins_first() {
        let one = layout(1200, 1.0, TabLayout::Separate, 1, 0);
        assert!(one.tab_strip.is_none());
        assert_eq!(one.page.y, TOOLBAR_H);
        let l = layout(1200, 1.0, TabLayout::Separate, 4, 2);
        assert_eq!(l.page.y, TOOLBAR_H + TAB_STRIP_H);
        assert_eq!(l.tabs[0].width, PINNED_W);
        assert!(l.tabs[2].width > l.tabs[0].width);
        assert!(l.tab_close(0).is_none(), "pinned tabs do not close from the bar");
        assert!(l.tab_close(2).is_some());
        for pair in l.tabs.windows(2) {
            assert!(pair[0].right() <= pair[1].x);
        }
    }

    #[test]
    fn compact_puts_the_tabs_in_the_toolbar_and_the_front_one_is_the_field() {
        let l = layout(1400, 1.0, TabLayout::Compact, 5, 1);
        assert!(l.tab_strip.is_none());
        assert_eq!(l.page.y, TOOLBAR_H, "no second row");
        assert_eq!(l.tabs.len(), 5);
        assert_eq!(l.address, l.tabs[4]);
        assert!(l.address.width >= COMPACT_FIELD_LEAST);
        assert!(l.tabs[1].width < l.address.width);
        assert!(l.tabs.last().unwrap().right() <= l.share.x);
        // Many tabs shrink to icons but never past the share button.
        let crowded = layout(1000, 1.0, TabLayout::Compact, 30, 0);
        assert!(crowded.tabs.iter().all(|t| t.width >= COMPACT_TAB_LEAST - 1.0));
    }

    #[test]
    fn the_favorites_bar_and_the_sidebar_push_the_page() {
        let widths = [40.0, 60.0, 80.0];
        let l = Layout::compute(LayoutInput {
            width: 1200,
            height: 800,
            scale: 1.0,
            mode: TabLayout::Separate,
            tabs: 2,
            pinned: 0,
            active: 0,
            favorites: Some(&widths),
            sidebar: true,
            full_screen: false,
            downloads: true,
            slide: None,
            extensions: false,
        });
        assert_eq!(l.favorites.len(), 3);
        assert_eq!(l.page.y, TOOLBAR_H + FAVORITES_H + TAB_STRIP_H);
        assert_eq!(l.page.x, SIDEBAR_W);
        assert_eq!(l.hit_test(l.favorites[1].center_x(), l.favorites[1].center_y(), &[]), Some(Hit::Favorite(1)));
    }

    #[test]
    fn every_control_is_hit_where_it_is_drawn_and_the_rest_moves_the_window() {
        let l = layout(1200, 1.5, TabLayout::Separate, 2, 0);
        let centre = |r: RectF| (r.center_x(), r.center_y());
        for (rect, hit) in [
            (l.sidebar_button, Hit::Sidebar),
            (l.back, Hit::Back),
            (l.forward, Hit::Forward),
            (l.page_menu, Hit::PageMenu),
            (l.reload, Hit::Reload),
            (l.address_text, Hit::Address),
            (l.share, Hit::Share),
            (l.new_tab, Hit::NewTab),
            (l.overview, Hit::Overview),
            (l.tab_close(1).unwrap(), Hit::TabClose(1)),
        ] {
            let (x, y) = centre(rect);
            assert_eq!(l.hit_test(x, y, &[]), Some(hit));
            assert!(!l.is_drag_area(x, y));
        }
        let audio = l.tab_audio(0).unwrap();
        let (x, y) = centre(audio);
        assert_eq!(l.hit_test(x, y, &[true, false]), Some(Hit::TabAudio(0)));
        assert_eq!(l.hit_test(x, y, &[false, false]), Some(Hit::Tab(0)));
        let gap = (l.address.right() + l.share.x) * 0.5;
        assert!(l.is_drag_area(gap, l.toolbar.center_y()));
        assert_eq!(l.hit_test(600.0, 600.0, &[]), None);
        assert_eq!(l.tab_slot(l.tabs[1].right() - 1.0), Some(1));
        assert_eq!(l.tab_slot(0.0), Some(0));
    }

    #[test]
    fn full_screen_gives_the_page_the_whole_window() {
        let l = Layout::compute(LayoutInput {
            width: 1200,
            height: 800,
            scale: 1.0,
            mode: TabLayout::Compact,
            tabs: 3,
            pinned: 0,
            active: 0,
            favorites: None,
            sidebar: true,
            full_screen: true,
            downloads: false,
            slide: None,
            extensions: false,
        });
        assert!(!l.has_chrome() && l.sidebar.is_none());
        assert_eq!((l.page.x, l.page.y, l.page.height), (0.0, 0.0, 800.0));
    }
}
