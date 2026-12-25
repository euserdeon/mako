//! Draws Sonari's chrome on the CPU canvas, in Safari's Separate and Compact layouts: the
//! toolbar and its buttons, the Smart Search field, the tabs (favicons, pinned tabs, the audio
//! button, a tab being dragged) and the Favorites bar, in light, dark and private windows, at
//! any scale. The page is the engine's; Sonari's own pages are drawn in `pages` and `prefs`.

use std::collections::HashMap;

use mako_chrome::{TrafficLightRasterCache, TrafficLightsLayout};
use mako_ui::canvas::{Canvas, ClipRect};
use mako_ui::color::with_alpha;
use mako_ui::cupertino as cup;
use mako_ui::geom::{RectF, inflate};
use mako_ui::icons::{SymbolAtlas, ToolbarIconAtlas};
use mako_ui::text::{FontFace, TextEngine};
use mako_ui::tokens::{ThemeTokens as Palette, Typography};
use mako_ui::widgets::button::ButtonPhysics;
use mako_ui::widgets::chrome::{Lights, draw_traffic_lights};
use shell_core::GlassProfile;
use mako_ui::widgets::text_field::{FieldStyle, TextField};
use shell_core::sonari::settings::{Permission, PermissionKind, TabLayout};
use shell_core::sonari::{
    OwnPage, Tab, Tabs, display_address, is_own_page, is_secure, own_page,
};
use shell_core::{IconBitmap, SonariStrings};
use shell_ui::WebIcon;
use shell_ports::SystemFonts;

use super::glass::{Weight, field_ink};
use super::layout::{Hit, Layout};
use super::pages::Entry;
use super::reader_ui::Mark;
use super::tells::Telling;
use super::toolbar_marks::{DOWNLOADS_RING, Icon, RELOAD, ROOM, STOP, ToolbarMarks};
use super::translate_ui;

/// How much larger the translation's sign is in the field than in a menu.
pub(super) const TRANSLATE: f32 = 1.16;

/// What the chrome shows now.
pub(super) struct View<'a> {
    pub lights: Lights,
    pub strings: &'a SonariStrings,
    pub tabs: &'a Tabs,
    pub field: &'a TextField,
    pub field_focused: bool,
    /// The rest of the Top Hit's address, completed after what was typed.
    pub completion: Option<&'a str>,
    pub hovered: Option<Hit>,
    /// How far the page in front has loaded, while it loads.
    pub progress: Option<f32>,
    /// Where the loading arcs of tabs are in their turn.
    pub spin: f32,
    /// How far the reload arrow has turned since it was pressed: 0 when still.
    pub reload_turn: f32,
    pub private: bool,
    pub icons: &'a HashMap<u64, IconBitmap>,
    pub show_icons: bool,
    pub always_titles: bool,
    pub full_address: bool,
    /// The page in front is an extension's in the store: the field offers to add it.
    pub add_extension: bool,
    /// The site panel is open (its lock stays lit).
    pub site_panel_open: bool,
    /// So is the card of the translation, and its button.
    pub translate_open: bool,
    /// What the page in front asked for and what it was told, shown before Reload.
    pub permits: Vec<(PermissionKind, Permission)>,
    /// The star: whether the page in front is a favorite, or nothing for one that cannot be.
    pub star: Option<bool>,
    /// How far the star is into its pop (0 at rest).
    pub star_pop: f32,
    /// Whether there is something to go back and forward to.
    pub history: (bool, bool),
    /// What the Favorites popover hangs from, while it is open.
    pub favorites_menu: Option<super::favorites_menu::Hung>,
    /// Where the favorite being dragged would land.
    pub fav_drop: Option<super::favorites::Drop>,
    /// Where on the tabs, or on the address, what is dragged from outside would land.
    pub landing: Option<super::favorites::Drop>,
    /// The extensions' buttons.
    pub extensions: super::extension_buttons::Shown<'a>,
    /// The Privacy Report's popover is open, and whether trackers are kept off this page.
    pub privacy: (bool, bool),
    /// A tab being dragged: its place and how far from it.
    pub drag: Option<(usize, f32)>,
    pub favorites: &'a [Entry],
    pub site_icons: &'a HashMap<String, IconBitmap>,
    /// A short word in the field instead of the address (a pop-up was blocked).
    pub notice: Option<&'a str>,
    /// The page can be read, or is being.
    pub reader: super::reader_ui::Mark,
    pub translate: translate_ui::Mark,
    /// The "+" that keeps the page.
    pub adder: super::adder::Shown,
    pub overview: bool,
    /// The Downloads button: whether files are coming, and how far they are together.
    /// Whether a download is coming, how far all of them are, and the bytes they have.
    pub downloads: Option<(bool, Option<f32>, u64)>,
    /// What an app's bar says: its page's title.
    pub app: Option<&'a str>,
    /// The page's own colour, which the toolbar and the tab bar take.
    pub tint: Option<u32>,
    /// The toolbar buttons' springs: hover, press and the swell of the glass.
    pub buttons: &'a ButtonPhysics<Hit>,
    pub glass: GlassProfile,
    /// Drops: the tabs with no page now (asleep), the drops, the swell (pointer x and how far
    /// it is up) and the drop being dragged (its index, how far, where it would land).
    pub asleep: &'a std::collections::HashSet<u64>,
    pub drop_list: &'a [shell_core::sonari::drops::Drop],
    pub lens: Option<(f32, f32)>,
    pub drop_drag: Option<(usize, f32, Option<super::layout::DropTarget>)>,
    /// A held tab was pulled off the row: it floats over the page, only its place shows here.
    pub drag_torn: bool,
    /// The sidebar (or a bar) is sliding: the toolbar's capsules move every frame.
    pub sliding: bool,
    /// The moving parts of Separate's tab bar.
    pub bar: super::tab_bar::Shown,
    /// The sidebar's button and what is beside it.
    pub start: super::start_buttons::StartView<'a>,
}

/// `a` toward `b` by `t`.
pub(super) fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |shift: u32| {
        let x = ((a >> shift) & 255) as f32;
        let y = ((b >> shift) & 255) as f32;
        ((x + (y - x) * t).round() as u32) << shift
    };
    0xFF00_0000 | ch(16) | ch(8) | ch(0)
}

/// `b` over `a`, `much` of it, both premultiplied and `b` opaque.
fn faded(a: u32, b: u32, much: f32) -> u32 {
    let k = (much.clamp(0.0, 1.0) * 256.0) as u32;
    let ch = |at: u32| ((((a >> at) & 255) * (256 - k) + ((b >> at) & 255) * k) >> 8) << at;
    ch(24) | ch(16) | ch(8) | ch(0)
}

/// The address field's text, also for finding where a click puts the caret.
pub(super) fn field_style(palette: &Palette, s: f32) -> FieldStyle {
    FieldStyle {
        face: FontFace::Regular,
        size_px: (Typography::BODY * s).round(),
        text: palette.primary,
        placeholder: with_alpha(palette.primary, 0.45),
        selection: with_alpha(palette.blue, 0.32),
        caret: palette.blue,
    }
}

/// The colours of a private window's field: dark, with white text, as in Safari.
const PRIVATE_FIELD: (u32, u32) = (0xFF_3A3A3E, 0xFF_2C2C30);

/// What goes before the name on what is dragged.
pub(super) enum Badge<'a> {
    /// A tab's icon, or a globe.
    Tab(Option<&'a IconBitmap>),
    Favorite(&'a Entry, &'a HashMap<String, IconBitmap>),
    /// A Tab Group's two squares.
    Group,
}

pub(super) struct Scene {
    pub(super) text: TextEngine,
    lights_cache: TrafficLightRasterCache,
    pub(super) glyphs: SymbolAtlas,
    /// The toolbar's and the field's own icons, as drawn for the scale the window is at.
    pub(super) marks: ToolbarMarks,
    /// The tabs' symbols at the sizes the Finder draws them.
    pub(super) fitted: super::glass::Fitted,
    /// The symbols of the panels that open over the page.
    pub(super) symbols: super::menu_marks::PanelMarks,
    /// The same a little larger, to be as strong as the star beside them in the field.
    pub(super) signs: super::menu_marks::PanelMarks,
    /// The sections of the settings.
    pub(super) pane_marks: super::pane_marks::PaneMarks,
    /// The symbols of the profiles.
    pub(super) profile_marks: super::profile_marks::ProfileMarks,
    pub(super) icons: ToolbarIconAtlas,
    /// The lock before the address, where the site panel opens, as last drawn; and whether the
    /// pointer is on it.
    pub(super) site_chip: Option<RectF>,
    pub(super) site_chip_hover: bool,
    /// The star, as last drawn, and whether the pointer is on it.
    pub(super) star_chip: Option<RectF>,
    pub(super) star_hover: bool,
    /// The speaker of the page in front, as last drawn.
    pub(super) sound_chip: Option<RectF>,
    /// The button of the page's translation, while there is something to say of it.
    pub(super) translate_chip: Option<RectF>,
    /// The permissions shown before Reload, as last drawn, and the one under the pointer.
    pub(super) permit_chips: Vec<RectF>,
    pub(super) permit_hover: Option<usize>,
    /// The toolbar's still part (its colour and the glass of its capsules), drawn once for a
    /// size, a colour and a theme: the glass is most of a frame's cost.
    base: Option<Base>,
    /// Drops' island glass over the row's colour, kept while the island stays as it is.
    pub(super) island: Option<IslandGlass>,
    /// The sidebar button's, Back and Forward's and the Tab Group's capsules, kept to be moved while
    /// the sidebar slides.
    moving: [Option<MovingCapsule>; 4],
}

/// What a toolbar capsule is made of: its glass, and what that is full of when it is not itself.
type Shell = (GlassProfile, Option<u32>);

/// A toolbar capsule's glass over the toolbar's colours, its margin round it, and what it was
/// drawn for (its size and height in the toolbar, not its place across).
struct MovingCapsule {
    key: (u32, u32, u32, (u32, u32), Shell, bool),
    margin: usize,
    width: usize,
    height: usize,
    pixels: Vec<u32>,
}

/// The island's glass as last drawn, and what it was drawn for.
pub(super) struct IslandGlass {
    pub key: (RectF, u32, GlassProfile, bool),
    pub area: RectF,
    pub pixels: Vec<u32>,
}

/// The colours of the toolbar's band, top and bottom: the page's when it gives one, a private
/// window's, else the window's own.
pub(super) fn band_colours(view: &View<'_>, palette: &Palette) -> (u32, u32) {
    match view.tint {
        Some(tint) if !view.private => (tint, tint),
        _ if view.private => (super::night::dusk(0xFF_242428), super::night::dusk(0xFF_1E1E22)),
        // The Finder's toolbar: the window's own colour, flat, under its capsules.
        _ => (palette.background | 0xFF00_0000, palette.background | 0xFF00_0000),
    }
}

/// What the toolbar's still part depends on.
#[derive(Clone, Copy, Debug, PartialEq)]
struct BaseKey {
    width: f32,
    height: f32,
    toolbar_x: f32,
    capsules: [RectF; 8],
    colours: (u32, u32),
    /// What its capsules are full of in the place of glass, over a profile's Start Page.
    full: Option<u32>,
    glass: GlassProfile,
    dark: bool,
    private: bool,
    /// Whether the sidebar button's glass is in it (it is not while it moves, or over the
    /// sidebar's own glass).
    sidebar_button: bool,
    /// Whether Back and Forward's capsule is in it (it is not while the sidebar slides, which
    /// moves it every frame).
    nav: bool,
    /// The sidebar slides: the Home button's capsule moves too.
    sliding: bool,
}

struct Base {
    key: BaseKey,
    pixels: Vec<u32>,
    width: usize,
    height: usize,
    /// The same part drawn over two flat colours far apart, once its colour began to change: over
    /// any other it is between the two, with no glass to draw.
    tones: Option<[(u32, Vec<u32>); 2]>,
}

/// The toolbar's still part for `key`: its colour and the glass of the capsules in it.
fn base_pixels(layout: &Layout, key: &BaseKey, palette: &Palette) -> Vec<u32> {
    let s = layout.scale;
    let (w, h) = (key.width.max(1.0) as usize, key.height.max(1.0) as usize);
    let mut pixels = vec![0u32; w * h];
    let mut c = Canvas::new(&mut pixels, w, h);
    let band = RectF::new(key.toolbar_x, 0.0, key.width - key.toolbar_x, key.height);
    c.fill_rounded_gradient(band, 0.0, key.colours.0, key.colours.1);
    let mut shells = vec![layout.actions_group];
    if layout.app.is_none() {
        shells.push(layout.lead);
        shells.extend(layout.extensions_more);
    }
    if key.nav {
        shells.push(layout.nav_group);
    }
    if !key.sliding {
        shells.extend(layout.home);
    }
    if key.sidebar_button {
        shells.push(layout.sidebar_button);
        shells.extend(layout.start.group.filter(|_| key.capsules[1].width > 0.0));
    }
    if !key.private && layout.compact_row.is_none() && layout.app.is_none() {
        // The Smart Search field is the Finder's search field: a quiet fill and a hairline, no
        // lens of its own across the toolbar.
        shells.push(layout.address);
    }
    for rect in shells.into_iter().filter(|rect| rect.width > 0.0) {
        shell(&mut c, rect, palette, (key.glass, key.full), s);
    }
    pixels
}

/// An opaque colour as far as it gets from `colour` in each of its channels.
fn far_from(colour: u32) -> u32 {
    [16, 8, 0].iter().fold(0xFF00_0000, |c, &at| c | if colour >> at & 0xFF < 128 { 0xFF << at } else { 0 })
}

/// What `tones` (the same thing over two flat colours) shows over `colour`, into `out`: glass
/// over a flat colour goes in a straight line from one to the other.
fn between(tones: &[(u32, Vec<u32>); 2], colour: u32, out: &mut Vec<u32>) {
    let [(from, a), (to, b)] = tones;
    let channel = |c: u32, at: u32| (c >> at & 0xFF) as i32;
    // How far `colour` is from the first to the second, by channel, as a 16.16 fraction.
    let far = [16u32, 8, 0].map(|at| {
        let span = channel(*to, at) - channel(*from, at);
        (at, if span == 0 { 0 } else { ((channel(colour, at) - channel(*from, at)) << 16) / span })
    });
    let opaque = colour | 0xFF00_0000;
    out.clear();
    out.extend(a.iter().zip(b).map(|(&p, &q)| {
        if p == q {
            p
        } else if p == *from && q == *to {
            opaque
        } else {
            far.iter().fold(p & 0xFF00_0000, |c, &(at, k)| {
                let (p, q) = (channel(p, at), channel(q, at));
                let shown = ((p << 16) + (q - p) * k + 0x8000) >> 16;
                c | ((shown.clamp(0, 255) as u32) << at)
            })
        }
    }));
}

impl Scene {
    pub(super) fn new(fonts: &SystemFonts) -> Self {
        Self {
            text: TextEngine::from_system_fonts(fonts),
            lights_cache: TrafficLightRasterCache::default(),
            glyphs: SymbolAtlas::default(),
            marks: ToolbarMarks::default(),
            fitted: super::glass::Fitted::default(),
            symbols: Default::default(),
            signs: Default::default(),
            pane_marks: Default::default(),
            profile_marks: Default::default(),
            icons: ToolbarIconAtlas::default(),
            site_chip: None,
            site_chip_hover: false,
            star_chip: None,
            star_hover: false,
            sound_chip: None,
            translate_chip: None,
            permit_chips: Vec::new(),
            permit_hover: None,
            base: None,
            island: None,
            moving: [None, None, None, None],
        }
    }

    /// Copies the toolbar's still part into `canvas`, drawing it first when what it depends on
    /// changed. A change of its colour alone (it fades from page to page) draws no glass.
    fn draw_base(&mut self, canvas: &mut Canvas<'_>, layout: &Layout, key: BaseKey, palette: &Palette, from_x: f32) {
        if let Some(base) = self.base.as_mut()
            && base.key != key
            && (BaseKey { colours: key.colours, ..base.key }) == key
            && key.colours.0 == key.colours.1
            && base.key.colours.0 == base.key.colours.1
        {
            let tones = base.tones.get_or_insert_with(|| {
                let from = base.key.colours.0;
                let far = far_from(from);
                [(from, std::mem::take(&mut base.pixels)), (far, base_pixels(layout, &BaseKey { colours: (far, far), ..key }, palette))]
            });
            between(tones, key.colours.0, &mut base.pixels);
            base.key = key;
        }
        if self.base.as_ref().is_none_or(|b| b.key != key) {
            let (w, h) = (key.width.max(1.0) as usize, key.height.max(1.0) as usize);
            let pixels = base_pixels(layout, &key, palette);
            self.base = Some(Base {
                key,
                pixels,
                width: w,
                height: h,
                tones: None,
            });
        }
        let Some(base) = &self.base else {
            return;
        };
        let clip = canvas.clip;
        let x0 = clip.x0.max(from_x as i32).max(0) as usize;
        let x1 = (clip.x1.max(0) as usize).min(base.width).min(canvas.width);
        let y0 = clip.y0.max(0) as usize;
        let y1 = (clip.y1.max(0) as usize).min(base.height).min(canvas.height);
        if x0 >= x1 {
            return;
        }
        for y in y0..y1 {
            let from = &base.pixels[y * base.width + x0..y * base.width + x1];
            canvas.pixels[y * canvas.width + x0..y * canvas.width + x1].copy_from_slice(from);
        }
    }

    /// The colour of an app's bar and the glass of its two capsules, from the copy that is kept.
    pub(super) fn draw_app_base(&mut self, canvas: &mut Canvas<'_>, layout: &Layout, view: &View<'_>, palette: &Palette, dark: bool) {
        let none = RectF::default();
        let key = BaseKey {
            width: layout.width,
            height: layout.toolbar.height,
            toolbar_x: 0.0,
            capsules: [none, none, layout.nav_group, none, none, none, layout.actions_group, none],
            colours: band_colours(view, palette),
            full: None,
            glass: view.glass,
            dark,
            private: view.private,
            sidebar_button: false,
            nav: true,
            sliding: false,
        };
        self.draw_base(canvas, layout, key, palette, 0.0);
    }

    /// The window's own buttons, where there is no toolbar round them.
    pub(super) fn draw_lights(&mut self, canvas: &mut Canvas<'_>, at: &TrafficLightsLayout, lights: &Lights, palette: &Palette) {
        if super::win_buttons::are_windows(at) {
            super::win_buttons::draw(canvas, at, &lights.state, palette);
        } else {
            draw_traffic_lights(canvas, at, lights, palette, &mut self.lights_cache);
        }
    }

    /// The chrome above the page (toolbar, Favorites bar, tab bar), or an app's bar.
    pub(super) fn draw_chrome(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
        dark: bool,
    ) {
        if !layout.has_chrome() || !canvas.is_visible(layout.chrome) {
            return;
        }
        if let Some(bar) = layout.app {
            return self.draw_app_bar(canvas, layout, &bar, view, palette, dark);
        }
        let s = layout.scale;
        let (top, bottom) = band_colours(view, palette);
        // The toolbar starts where the sidebar ends. Its still part comes from the cache; the
        // bars under it are drawn here.
        let band = RectF::new(layout.toolbar.x, 0.0, layout.width - layout.toolbar.x, layout.chrome.height);
        let at_rest = |hit| view.buttons.motion(hit) == Default::default();
        // A profile's capsule in its colour is drawn with what is on it, and lights on its own.
        let front = view.lights.state.focused;
        let coloured = layout.start.symbol && view.start.capsule(palette, front).is_some();
        let group = layout.start.group.filter(|_| !coloured);
        let sidebar_still = at_rest(Hit::Sidebar) && (coloured || at_rest(Hit::TabGroups)) && layout.sidebar.is_none() && !view.sliding;
        let full = view.start.face.and_then(|face| face.shell());
        let glass = (view.glass, full);
        // While the sidebar slides the capsules at the start move every frame: the kept part holds
        // only what stays (the field, the buttons at the end), and those two are drawn live, so
        // the toolbar's glass is not drawn whole again each frame.
        let more = layout.extensions_more.unwrap_or_default();
        // Compact's field is a tab, drawn with the others; its arrows may not be there.
        let field = if layout.compact_row.is_some() { RectF::default() } else { layout.address };
        let arrows = layout.nav_group.width > 0.0;
        let home = layout.home.unwrap_or_default();
        let key = BaseKey {
            width: layout.width,
            height: layout.toolbar.height,
            toolbar_x: if view.sliding { 0.0 } else { layout.toolbar.x },
            capsules: if view.sliding {
                [RectF::default(), RectF::default(), RectF::default(), RectF::default(), layout.lead, field, layout.actions_group, more]
            } else {
                [layout.sidebar_button, group.unwrap_or_default(), layout.nav_group, home, layout.lead, field, layout.actions_group, more]
            },
            colours: (top, bottom),
            full,
            glass: view.glass,
            dark,
            private: view.private,
            sidebar_button: sidebar_still,
            nav: !view.sliding && arrows,
            sliding: view.sliding,
        };
        self.draw_base(canvas, layout, key, palette, layout.toolbar.x);
        if view.sliding && arrows {
            self.moving_capsule(canvas, 1, layout.nav_group, layout.toolbar.height, (top, bottom), glass, palette, s, 1.0);
        }
        if let Some(home) = layout.home.filter(|_| view.sliding) {
            self.moving_capsule(canvas, 3, home, layout.toolbar.height, (top, bottom), glass, palette, s, 1.0);
        }
        if band.height > layout.toolbar.height {
            let below = RectF::new(band.x, layout.toolbar.height, band.width, band.height - layout.toolbar.height);
            canvas.fill_rounded_gradient(below, 0.0, bottom, bottom);
        }
        // A profile's Start Page and the toolbar are one, with no line between them.
        if !view.start.face.is_some_and(|face| face.over_page) {
            let line = s.round().max(1.0);
            canvas.fill_rect(
                RectF::new(band.x, layout.chrome.bottom() - line, band.width, line),
                with_alpha(palette.separator, if view.tint.is_some() { 0.5 } else { 1.0 }),
            );
        }

        if canvas.is_visible(inflate(layout.toolbar, 8.0 * s)) {
            self.draw_lights(canvas, &layout.lights, &view.lights, palette);
            let tab = view.tabs.active();
            // The sidebar button and the Tab Groups' arrow: at rest their glass is in the cached
            // part, and as the sidebar opens it goes.
            let glassy = super::start_buttons::left_of(layout.start.open);
            if !sidebar_still && glassy > 0.0 {
                // Swells a little while pressed, the Finder's capsule all the same.
                let shared = layout.start.group.is_none();
                let press = |hit| view.buttons.motion(hit).press.clamp(-0.3, 1.2);
                let own = if shared && press(Hit::TabGroups).abs() > press(Hit::Sidebar).abs() { press(Hit::TabGroups) } else { press(Hit::Sidebar) };
                for (n, rect, press) in [(0, Some(layout.sidebar_button), own), (2, group, press(Hit::TabGroups))] {
                    let Some(rect) = rect else {
                        continue;
                    };
                    let grow = press * 1.5 * s;
                    if grow.abs() < 0.01 {
                        self.moving_capsule(canvas, n, rect, layout.toolbar.height, (top, bottom), glass, palette, s, glassy);
                    } else {
                        shell(canvas, inflate(rect, grow), palette, glass, s);
                    }
                }
            }
            let ink = |weight: Weight, enabled: bool| super::glass::ink(palette.dark, weight, enabled, front);
            self.draw_start_buttons(canvas, layout, view, palette);
            let (back, forward) = view.history;
            // The Finder's `< >` pill: a line between its halves while neither is lit.
            let pill = layout.nav_group;
            let lit = |hit| {
                let motion = view.buttons.motion(hit);
                motion.hover + motion.press > 0.001
            };
            if arrows && !lit(Hit::Back) && !lit(Hit::Forward) {
                super::glass::divider(canvas, layout.back.right(), pill.center_y(), palette.dark, s);
            }
            if arrows {
                self.glass_group(canvas, view, palette, s, &[
                    (layout.back, Icon::Back, Hit::Back, ink(Weight::Soft, back), back),
                    (layout.forward, Icon::Forward, Hit::Forward, ink(Weight::Soft, forward), forward),
                ]);
            }
            if let Some(rect) = layout.home {
                self.glass_group(canvas, view, palette, s, &[(rect, Icon::Home, Hit::Home, ink(Weight::Soft, true), true)]);
            }
            let real = tab.is_some_and(|t| !is_own_page(&t.url));
            let mut items = Vec::with_capacity(4);
            let downloads = layout.downloads.zip(view.downloads);
            if let Some((rect, _)) = downloads {
                items.push((rect, Icon::Downloads, Hit::Downloads, ink(Weight::Full, true), true));
            }
            let overview_ink = if view.overview { palette.blue } else { ink(Weight::Full, true) };
            items.extend([
                (layout.share, Icon::Share, Hit::Share, ink(Weight::Full, real), real),
                (layout.new_tab, Icon::NewTab, Hit::NewTab, ink(Weight::Soft, true), true),
                (layout.overview, Icon::Overview, Hit::Overview, overview_ink, true),
            ]);
            self.glass_group(canvas, view, palette, s, &items);
            if let Some(rect) = layout.favorites_button {
                let motion = view.buttons.motion(Hit::Favorites);
                super::glass::well(canvas, rect, motion.hover, motion.press, palette.dark, s);
                let open = view.favorites_menu == Some(super::favorites_menu::Hung::Button);
                let color = if open { palette.blue } else { ink(Weight::Full, true) };
                super::marks::star_list(canvas, rect.center_x(), rect.center_y(), 17.5 * s, color);
            }
            if let Some(rect) = layout.privacy {
                let (open, on) = view.privacy;
                let motion = view.buttons.motion(Hit::Privacy);
                let held = if open { motion.hover.max(1.0) } else { motion.hover };
                super::glass::well(canvas, rect, held, motion.press, palette.dark, s);
                // As Safari's: its sides on whole pixels, and a little lower than the middle.
                let wide = 13.6 * s;
                let cx = (rect.center_x() - wide * 0.5).round() + wide * 0.5;
                super::marks::shield(canvas, cx, rect.center_y() + 0.73 * s, wide, 16.5 * s, 1.39 * s, ink(Weight::Full, on));
            }
            self.draw_extensions(canvas, layout, view, palette, layout.lead, 1.0);
            if let Some((rect, (true, done, got))) = downloads {
                // The progress runs round the symbol's own circle, so it can never be cut by the
                // capsule as a bar under it was.
                let (from, to) = match done {
                    Some(done) => (0.0, done.clamp(0.02, 1.0)),
                    None => {
                        let turn = (got / (512 * 1024)) as f32 * 0.07 % 1.0;
                        (turn, turn + 0.28)
                    }
                };
                let (cx, cy, radius) = DOWNLOADS_RING;
                super::marks::ring(canvas, rect.x + cx * s, rect.y + cy * s, radius * s, 1.9 * s, from, to, palette.blue);
            }
            if layout.compact_row.is_some() {
                self.draw_tab_bar(canvas, layout, view, palette, dark);
            } else {
                self.draw_address(canvas, layout, view, palette, dark);
            }
        }
        if let Some(bar) = layout.favorites_bar
            && canvas.is_visible(bar)
        {
            self.draw_favorites(&mut canvas.with_clip(below(layout.favorites_clip)), layout, view, palette);
        }
        if let Some(strip) = layout.tab_strip
            && canvas.is_visible(strip)
        {
            if layout.mode == TabLayout::Drops {
                self.draw_drops(&mut canvas.with_clip(below(layout.strip_clip)), layout, view, palette, dark);
            } else {
                self.draw_tab_bar(&mut canvas.with_clip(below(layout.strip_clip)), layout, view, palette, dark);
            }
        }
        if let Some(landing) = view.landing {
            super::favorites_menu::draw_drop(canvas, landing, (0.0, 0.0), palette, s);
        }
    }

    /// A toolbar capsule that moves with the sidebar, from a copy kept in slot `n`: drawn once
    /// for its size over the toolbar's colours, then put where it is each frame. Only what is
    /// not the toolbar's own colour (the glass, its shadow) is copied, so it never wipes what is
    /// beside it. `shown` is how much of it there is.
    #[allow(clippy::too_many_arguments)]
    fn moving_capsule(&mut self, canvas: &mut Canvas<'_>, n: usize, rect: RectF, band_h: f32, colours: (u32, u32), glass: Shell, palette: &Palette, s: f32, shown: f32) {
        let (w, h) = (rect.width.round() as u32, rect.height.round() as u32);
        let key = (w, h, rect.y.round() as u32, colours, glass, palette.dark);
        if self.moving[n].as_ref().is_none_or(|c| c.key != key) {
            let margin = (12.0 * s).ceil() as usize;
            let (width, height) = (w as usize + margin * 2, h as usize + margin * 2);
            let mut pixels = vec![0u32; width * height];
            {
                let mut c = Canvas::new(&mut pixels, width, height);
                // The toolbar's own colours, as they run down it, where the copy sits.
                let top = rect.y.round() - margin as f32;
                c.fill_rounded_gradient(RectF::new(0.0, -top, width as f32, band_h), 0.0, colours.0, colours.1);
                if top < 0.0 || top + height as f32 > band_h {
                    // Past the toolbar's edges: its bottom colour, as the bars under it have.
                    for y in 0..height {
                        let at = top + y as f32;
                        if at < 0.0 || at >= band_h {
                            c.fill_rect(RectF::new(0.0, y as f32, width as f32, 1.0), colours.1);
                        }
                    }
                }
                let at = RectF::new(margin as f32, margin as f32, w as f32, h as f32);
                shell(&mut c, at, palette, glass, s);
            }
            self.moving[n] = Some(MovingCapsule { key, margin, width, height, pixels });
        }
        let Some(kept) = self.moving[n].as_ref() else {
            return;
        };
        let (ax, ay) = (rect.x.round() as i32 - kept.margin as i32, rect.y.round() as i32 - kept.margin as i32);
        let clip = canvas.clip;
        let x0 = ax.max(clip.x0).max(0);
        let x1 = (ax + kept.width as i32).min(clip.x1).min(canvas.width as i32);
        let y0 = ay.max(clip.y0).max(0);
        let y1 = (ay + kept.height as i32).min(clip.y1).min(canvas.height as i32);
        for y in y0..y1 {
            let row = (y - ay) as usize * kept.width;
            // The row's first pixel is the toolbar's own colour there.
            let own = kept.pixels[row];
            for x in x0..x1 {
                let p = kept.pixels[row + (x - ax) as usize];
                if p != own {
                    let at = &mut canvas.pixels[y as usize * canvas.width + x as usize];
                    *at = if shown >= 1.0 { p } else { faded(*at, p, shown) };
                }
            }
        }
    }

    /// The buttons inside a glass capsule, each with a pill that lights on its own springs.
    /// The extensions' buttons, each on its way to its place `inside` its capsule, and the "»".
    /// `by` is how large they are beside the toolbar's.
    pub(super) fn draw_extensions(&mut self, canvas: &mut Canvas<'_>, layout: &Layout, view: &View<'_>, palette: &Palette, inside: RectF, by: f32) {
        let s = layout.scale * by;
        let shown = &view.extensions;
        let ink = super::glass::ink(palette.dark, Weight::Full, true, !shown.behind);
        // One on its way from outside the capsule comes in from under its edge.
        let mut within = canvas.with_clip(ClipRect::from_rect_f(inside));
        for (n, (&rect, button)) in layout.extensions.iter().zip(&shown.buttons).enumerate() {
            if button.away {
                continue;
            }
            let rect = RectF::new(rect.x + button.off, rect.y, rect.width, rect.height);
            let motion = view.buttons.motion(Hit::Extension(n));
            let held = if button.open { motion.hover.max(1.0) } else { motion.hover };
            super::glass::well(&mut within, rect, held, motion.press, palette.dark, s);
            match button.face {
                Some(face) => super::extension_buttons::draw_face(&mut within, rect, by, face, (ink, palette.blue), button.reads, shown.behind, button.seen),
                None => self.draw_extension_sign(&mut within, rect, with_alpha(ink, button.seen), s),
            }
        }
        if let Some(rect) = layout.extensions_more {
            let motion = view.buttons.motion(Hit::MoreExtensions);
            let held = if shown.more { motion.hover.max(1.0) } else { motion.hover };
            super::glass::well(canvas, rect, held, motion.press, palette.dark, s);
            for by in [-2.8, 2.8] {
                self.sign(canvas, cup::CHEVRON_RIGHT, 12.0 * s, rect.center_x() + by * s, rect.center_y(), ink);
            }
        }
    }

    /// The sign of an extension with no picture of its own, in the button at `rect`.
    pub(super) fn draw_extension_sign(&mut self, canvas: &mut Canvas<'_>, rect: RectF, color: u32, s: f32) {
        self.marks.draw(canvas, Icon::Extensions, rect.x, rect.y, color, s);
    }

    /// The capsule's glass is in the cached part: only the pills and the symbols are drawn.
    #[allow(clippy::type_complexity)]
    fn glass_group(
        &mut self,
        canvas: &mut Canvas<'_>,
        view: &View<'_>,
        palette: &Palette,
        s: f32,
        items: &[(RectF, Icon, Hit, u32, bool)],
    ) {
        for &(rect, icon, hit, color, enabled) in items {
            if enabled {
                let motion = view.buttons.motion(hit);
                super::glass::well(canvas, rect, motion.hover, motion.press, palette.dark, s);
            }
            self.marks.draw(canvas, icon, rect.x, rect.y, color, s);
        }
    }

    /// A tab's icon: its favicon, or a sign for Sonari's own pages and for pages without one.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn tab_icon(
        &mut self,
        canvas: &mut Canvas<'_>,
        tab: &Tab,
        view: &View<'_>,
        palette: &Palette,
        cx: f32,
        cy: f32,
        side: f32,
    ) {
        // A tab loading turns an arc round its icon, which waits faded under it.
        let loading = tab.loading && !is_own_page(&tab.url);
        if loading {
            let s = side / 16.0;
            super::marks::ring(canvas, cx, cy, side * 0.62, 1.6 * s, 0.0, 1.0, with_alpha(palette.primary, 0.10));
            super::marks::spinner(canvas, cx, cy, side * 0.62, 1.7 * s, view.spin, palette.blue);
        }
        let faded = if loading { 0.45 } else { 1.0 };
        if let Some(icon) = view.icons.get(&tab.id).filter(|_| view.show_icons) {
            let shrink = if loading { 0.78 } else { 1.0 };
            let side = side * shrink;
            let r = RectF::new((cx - side * 0.5).round(), (cy - side * 0.5).round(), side.round(), side.round());
            canvas.blit_bitmap(icon, r, faded);
            return;
        }
        if loading {
            return;
        }
        // Sonari's own pages by their own signs, whatever section or address they are at.
        let glyph = match own_page(&tab.url) {
            Some(OwnPage::NewTab) => cup::HOUSE,
            Some(OwnPage::Settings(_)) => cup::GEAR_ALT,
            Some(OwnPage::Downloads) => cup::ARROW_DOWN_CIRCLE,
            Some(OwnPage::History) => cup::CLOCK,
            Some(OwnPage::Favorites(_)) => super::marks::STAR,
            None => cup::GLOBE,
        };
        self.sign(canvas, glyph, side * 0.85, cx, cy, with_alpha(palette.primary, 0.55));
    }

    /// A symbol of the font by its letter, or the star Sonari draws itself.
    pub(super) fn sign(&mut self, canvas: &mut Canvas<'_>, glyph: char, size: f32, cx: f32, cy: f32, ink: u32) {
        if glyph == super::marks::STAR {
            super::marks::star(canvas, cx, cy, size * 0.54, size * 0.095, 0.0, ink, |_, _| 0.0);
        } else {
            let mask = self.glyphs.mask(glyph, size.round() as u32);
            canvas.blit_centered_mask(mask, cx, cy, ink);
        }
    }

    /// The start of the field while the page in front is being read: a full sheet on a button of
    /// its own, at Safari's own colours.
    fn draw_reading(&self, canvas: &mut Canvas<'_>, field: RectF, radius: f32, over: bool, dark: bool, s: f32) {
        let button = super::reader_ui::segment(field);
        let (fill, sheet) = if dark { (0xFF_9B9B9B, 0xFF_1E1E1E) } else { (0xFF_7D7D7D, 0xFF_FFFFFF) };
        let fill = if over { mix(fill, if dark { 0xFF_FFFFFF } else { 0xFF_000000 }, 0.12) } else { fill };
        canvas.with_clip(ClipRect::from_rect_f(button)).fill_rounded_rect(field, radius, fill);
        super::reader_marks::sheet_full(canvas, button.center_x(), button.center_y(), sheet, fill, s);
    }

    fn draw_address(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
        dark: bool,
    ) {
        let field = layout.address;
        let s = layout.scale;
        (self.sound_chip, self.translate_chip) = (None, None);
        if field.width < 40.0 * s {
            return;
        }
        let radius = (field.height * 0.5).round();
        let (top, bottom, text_ink) = if view.private {
            (super::night::dusk(PRIVATE_FIELD.0), super::night::dusk(PRIVATE_FIELD.1), 0xFF_FFFFFF)
        } else {
            (0, 0, palette.primary)
        };
        if view.private {
            canvas.fill_rounded_gradient(field, radius, top, bottom);
            canvas.stroke_rounded_rect_specular(field, radius, palette.search_rim, palette.search_rim_low);
        }
        // Otherwise the Smart Search field's fill is in the cached part.
        let _ = (top, bottom);
        // No ring around the Smart Search field while typing, as in Safari 26: the caret says it.
        let tab = view.tabs.active();
        let url = tab.map_or("", |tab| tab.url.as_str());
        let sign_ink = field_ink(palette.dark);
        // The page menu.
        let menu = layout.page_menu;
        let over = matches!(view.hovered, Some(Hit::PageMenu));
        // How far what is said of the page is over its address.
        let telling = match view.reader {
            Mark::Told(telling) => telling,
            _ => Telling::default(),
        };
        let told = telling.over();
        let reading = view.reader == Mark::Open && !view.field_focused;
        if reading {
            self.draw_reading(canvas, field, radius, over, dark, s);
        } else if over && !view.field_focused {
            canvas.fill_rounded_rect(menu, (menu.height * 0.5).round(), with_alpha(text_ink, 0.10));
        }
        if reading {
            // Its button is there already.
        } else if view.field_focused || url.is_empty() || is_own_page(url) && view.notice.is_none() {
            self.marks.draw(canvas, Icon::Search, field.x, field.y, sign_ink, s);
        } else {
            self.marks.draw(canvas, Icon::Page, field.x, field.y, with_alpha(sign_ink, 1.0 - told), s);
            self.marks.draw(canvas, Icon::Sheet, field.x, field.y, with_alpha(sign_ink, telling.reader), s);
            if telling.translation > 0.0 {
                self.signs.draw(canvas, WebIcon::Translate, (menu.center_x(), menu.center_y()), with_alpha(sign_ink, telling.translation), s * TRANSLATE);
            }
        }

        let adder = view.adder;
        let plus = super::adder::place(menu, field, s);
        if adder.much > 0.0 && !view.field_focused {
            super::adder::draw(canvas, plus, adder, text_ink, 1.0 - told, s);
        }

        let mut style = field_style(palette, s);
        style.text = text_ink;
        style.placeholder = with_alpha(text_ink, 0.45);
        let mut room = layout.address_text;
        // An address that fills the field makes way for the "+" as it comes.
        if !view.field_focused {
            let by = (plus.right() - room.x).max(0.0) * adder.much;
            (room.x, room.width) = (room.x + by, (room.width - by).max(0.0));
        }
        self.site_chip = None;
        self.star_chip = None;
        self.permit_chips.clear();
        if view.field_focused {
            self.draw_typing(canvas, view, room, field.center_y(), &style, s);
        } else {
            let (words, color) = if let Some(notice) = view.notice {
                (notice.to_string(), with_alpha(text_ink, 0.7))
            } else {
                let shown = if view.full_address && !is_own_page(url) {
                    url.to_string()
                } else {
                    display_address(url)
                };
                if shown.is_empty() {
                    (placeholder(view).to_string(), style.placeholder)
                } else if !is_secure(url) && url.starts_with("http") {
                    (format!("{} \u{2014} {shown}", view.strings.not_secure), text_ink)
                } else {
                    (shown, text_ink)
                }
            };
            // What the page asked for (camera, microphone, location…) sits just before Reload, as
            // in Safari; a click opens the site panel, where it can be changed.
            let side = (20.0 * s).round();
            let mut x = layout.reload.x - (2.0 * s).round();
            if view.notice.is_none() && url.starts_with("http") && !view.permits.is_empty() {
                x = self.draw_permits(canvas, view, x, field.center_y(), text_ink, s);
                room.width = (x - 2.0 * s - room.x).max(0.0);
            }
            // The star: a click keeps the page in Favorites, and says where once it is one.
            if let Some(on) = view.star.filter(|_| view.notice.is_none() && !view.add_extension) {
                x -= side;
                let chip = RectF::new(x, field.center_y() - side * 0.5, side, side);
                if self.star_hover {
                    canvas.fill_rounded_rect(chip, side * 0.5, with_alpha(text_ink, 0.12));
                }
                let r = 7.25 * s * (1.0 + 0.45 * view.star_pop);
                let ink = if on { palette.blue } else { sign_ink };
                super::marks::star(canvas, chip.center_x(), chip.center_y(), r, 1.05 * s, if on { 1.0 } else { 0.0 }, ink, |_, _| 0.0);
                self.star_chip = Some(chip);
                room.width = (x - 4.0 * s - room.x).max(0.0);
            }
            if view.notice.is_none() && !view.add_extension && view.translate != translate_ui::Mark::None {
                x = self.draw_translate(canvas, view, (x - (2.0 * s).round(), field.center_y()), (text_ink, sign_ink, palette.blue), 1.0 - telling.held, s);
                room.width = (x - 4.0 * s - room.x).max(0.0);
            }
            // What the page in front says or plays: a click silences it, and the next lets it on.
            if let Some(tab) = tab.filter(|tab| super::tab_bar::sounds(tab)) {
                if view.add_extension {
                    x = x.min(layout.add_button().x - 2.0 * s);
                }
                let wide = (24.0 * s).round();
                x -= wide + (2.0 * s).round();
                let chip = RectF::new(x, field.center_y() - side * 0.5, wide, side);
                let motion = view.buttons.motion(Hit::Sound);
                let press = motion.press.clamp(0.0, 1.0);
                let glow = motion.hover.clamp(0.0, 1.0) * 0.12 + press * 0.06;
                if glow > 0.002 {
                    canvas.fill_rounded_rect(chip, side * 0.5, with_alpha(text_ink, glow));
                }
                super::tab_bar::tab_speaker(canvas, chip.center_x(), chip.center_y(), tab.muted, sign_ink, s * (1.0 - 0.12 * press));
                self.sound_chip = Some(chip);
                room.width = (x - 4.0 * s - room.x).max(0.0);
            }
            let color = with_alpha(color, 1.0 - told);
            for (words, there) in [(view.strings.reader_available, telling.reader), (view.strings.tr_available, telling.translation)] {
                if there <= 0.0 {
                    continue;
                }
                let ink = with_alpha(text_ink, there);
                let wide = self.text.measure_width(words, style.face, style.size_px);
                let x = (field.center_x() - wide * 0.5).round().max(room.x);
                let line = RectF::new(x - 4.0 * s, room.y, room.right() - x + 4.0 * s, room.height);
                self.text.draw_text_in_rect(canvas, words, line, style.face, style.size_px, ink);
            }
            let wide = self.text.measure_width(&words, style.face, style.size_px);
            // A web page's address comes after its lock, which opens the site panel.
            let lock = view.notice.is_none() && url.starts_with("http");
            let chip_w = if lock { (22.0 * s).round() } else { 0.0 };
            let centred = wide + chip_w + 8.0 * s < room.width
                && field.center_x() - (wide + chip_w) * 0.5 > room.x
                && field.center_x() + (wide + chip_w) * 0.5 < room.right();
            let text_x = if centred { (field.center_x() - (wide - chip_w) * 0.5).round() } else { room.x + chip_w };
            if lock {
                let side = (20.0 * s).round();
                let chip = RectF::new(text_x - chip_w - 1.0 * s, field.center_y() - side * 0.5, side, side);
                if self.site_chip_hover || view.site_panel_open {
                    canvas.fill_rounded_rect(chip, side * 0.5, with_alpha(text_ink, 0.12));
                }
                let (icon, ink) = if is_secure(url) { (Icon::Lock, sign_ink) } else { (Icon::OpenLock, 0xFF_FF9F0A) };
                let half = ROOM * 0.5 * s;
                self.marks.draw(canvas, icon, chip.center_x() - half, chip.center_y() - half, with_alpha(ink, 1.0 - told), s);
                self.site_chip = Some(chip);
            }
            let line = RectF::new(text_x - 4.0 * s, room.y, room.right() - text_x + 4.0 * s, room.height);
            self.text.draw_text_in_rect(canvas, &words, line, style.face, style.size_px, color);
        }

        let loading = tab.is_some_and(|tab| tab.loading);
        if tab.is_some_and(|t| !is_own_page(&t.url)) && (!view.field_focused || loading) {
            let motion = view.buttons.motion(Hit::Reload);
            let glow = motion.hover.clamp(0.0, 1.0) * 0.10 + motion.press.clamp(0.0, 1.0) * 0.06;
            let r = layout.reload;
            if glow > 0.002 {
                canvas.fill_rounded_rect(r, (r.height * 0.5).round(), with_alpha(text_ink, glow));
            }
            // Safari's place for each, from the end of the field; a press draws them in a little.
            let small = s * (1.0 - 0.12 * motion.press.clamp(0.0, 1.0));
            let at = |(from_end, down): (f32, f32)| (field.right() - from_end * s, field.y + down * s);
            // Stop while it loads; the arrow, which turns once as the page reloads, the rest of
            // the time.
            if loading && view.reload_turn == 0.0 {
                let (cx, cy) = at(STOP);
                super::marks::stop(canvas, cx, cy, small, sign_ink);
            } else {
                let (cx, cy) = at(RELOAD);
                super::marks::reload(canvas, cx, cy, small, view.reload_turn, sign_ink);
            }
        }
        if view.add_extension {
            // An extension's page in the store: add it from here.
            let button = layout.add_button();
            canvas.fill_rounded_rect(button, button.height * 0.5, palette.blue);
            let px = (Typography::FOOTNOTE * s).round();
            self.text.draw_text_centered(canvas, view.strings.ext_add, button, FontFace::Semibold, px, 0xFF_FFFFFF);
        }

        if let Some(done) = view.progress {
            let inset = radius * 0.6;
            let thick = (2.0 * s).round().max(1.0);
            let bar = RectF::new(
                field.x + inset,
                field.bottom() - thick - 1.0 * s,
                ((field.width - inset * 2.0) * done.clamp(0.0, 1.0)).max(thick),
                thick,
            );
            canvas.fill_rounded_rect(bar, thick * 0.5, palette.blue);
        }
        let _ = dark;
    }

    /// The button of the page's translation, ending at `end`: whether the page can be translated, how
    /// much of its language came, and that it was. Returns where it starts. The inks are those of
    /// the words, of the field's signs and of what is on; `there` is how far the button came.
    pub(super) fn draw_translate(&mut self, canvas: &mut Canvas<'_>, view: &View<'_>, (end, cy): (f32, f32), (words, sign, on): (u32, u32, u32), there: f32, s: f32) -> f32 {
        let (wide, tall) = ((24.0 * s).round(), (20.0 * s).round());
        let chip = RectF::new(end - wide, cy - tall * 0.5, wide, tall);
        let motion = view.buttons.motion(Hit::Translate);
        let press = motion.press.clamp(0.0, 1.0);
        let lit = if view.translate_open { 1.0 } else { motion.hover.clamp(0.0, 1.0) };
        let glow = lit * 0.12 + press * 0.06;
        if glow > 0.002 {
            canvas.fill_rounded_rect(chip, tall * 0.5, with_alpha(words, glow));
        }
        let (cx, cy) = (chip.center_x(), chip.center_y());
        match view.translate {
            translate_ui::Mark::Fetching(here) => {
                let (r, thick) = (5.6 * s, 1.5 * s);
                super::marks::ring(canvas, cx, cy, r, thick, 0.0, 1.0, with_alpha(sign, 0.22));
                super::marks::ring(canvas, cx, cy, r, thick, 0.0, here.clamp(0.04, 1.0), on);
            }
            mark => {
                let ink = match mark {
                    translate_ui::Mark::Shown => on,
                    translate_ui::Mark::Working => with_alpha(on, 0.5),
                    _ => with_alpha(sign, there),
                };
                self.signs.draw(canvas, WebIcon::Translate, (cx, cy), ink, s * TRANSLATE);
            }
        }
        // Its room is kept while the field says so in words.
        self.translate_chip = (there > 0.5 || view.translate_open || view.translate != translate_ui::Mark::Offer).then_some(chip);
        chip.x
    }

    /// What is typed in the field, in `room` around `cy`.
    pub(super) fn draw_typing(&mut self, canvas: &mut Canvas<'_>, view: &View<'_>, room: RectF, cy: f32, style: &FieldStyle, s: f32) {
        view.field.draw(&mut self.text, canvas, room, style, true, placeholder(view));
        // Safari completes the Top Hit's address after the caret, selected.
        if let Some(rest) = view.completion.filter(|r| !r.is_empty()) {
            let typed = self.text.measure_width(view.field.text(), style.face, style.size_px);
            // The field starts its text 4 px in at any scale.
            let x = room.x + 4.0 + typed;
            if x < room.right() - 8.0 * s {
                let wide = self.text.measure_width(rest, style.face, style.size_px).min(room.right() - x);
                let band = RectF::new(x, cy - style.size_px * 0.62, wide, style.size_px * 1.24);
                canvas.fill_rect(band, style.selection);
                self.text.draw_text_in_rect(canvas, rest, RectF::new(x, room.y, room.right() - x, room.height), style.face, style.size_px, style.text);
            }
        }
    }

    /// The marks of what the page asked for, the first ending at `x`. Returns where they start.
    pub(super) fn draw_permits(&mut self, canvas: &mut Canvas<'_>, view: &View<'_>, mut x: f32, cy: f32, ink: u32, s: f32) -> f32 {
        let (side, gap) = ((20.0 * s).round(), (2.0 * s).round());
        for (n, &(kind, said)) in view.permits.iter().take(4).enumerate() {
            x -= side;
            let chip = RectF::new(x, cy - side * 0.5, side, side);
            x -= gap;
            if self.permit_hover == Some(n) || view.site_panel_open {
                canvas.fill_rounded_rect(chip, side * 0.5, with_alpha(ink, 0.12));
            }
            let denied = said == Permission::Deny;
            let color = with_alpha(ink, if denied { 0.5 } else { 0.75 });
            self.permit_icon(canvas, kind, denied, chip.center_x(), chip.center_y(), (13.0 * s).round(), color);
            self.permit_chips.push(chip);
        }
        x
    }

    /// A permission's mark, `size` across: camera, microphone and location drawn here, the rest
    /// from the symbol font; a slash across it when it was refused.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn permit_icon(&mut self, canvas: &mut Canvas<'_>, kind: PermissionKind, denied: bool, cx: f32, cy: f32, size: f32, ink: u32) {
        let z = size;
        let glyph = match kind {
            PermissionKind::Camera => {
                let body = RectF::new(cx - 0.5 * z, cy - 0.3 * z, 0.64 * z, 0.6 * z);
                canvas.fill_rounded_rect(body, 0.14 * z, ink);
                let (x0, x1) = (cx + 0.2 * z, cx + 0.5 * z);
                super::marks::convex(canvas, &[(x0, cy - 0.09 * z), (x1, cy - 0.27 * z), (x1, cy + 0.27 * z), (x0, cy + 0.09 * z)], ink);
                None
            }
            PermissionKind::Microphone => {
                let w = 0.34 * z;
                canvas.fill_rounded_rect(RectF::new(cx - w * 0.5, cy - 0.52 * z, w, 0.58 * z), w * 0.5, ink);
                let thick = (0.09 * z).max(1.0);
                super::marks::ring(canvas, cx, cy - 0.14 * z, 0.32 * z, thick, 0.25, 0.75, ink);
                super::marks::stroke(canvas, (cx, cy + 0.2 * z), (cx, cy + 0.42 * z), thick, ink);
                super::marks::stroke(canvas, (cx - 0.16 * z, cy + 0.44 * z), (cx + 0.16 * z, cy + 0.44 * z), thick, ink);
                None
            }
            PermissionKind::Location => {
                // `location.fill`: an arrow pointing up and right, notched at its foot.
                let tip = (cx + 0.44 * z, cy - 0.44 * z);
                let notch = (cx - 0.02 * z, cy + 0.02 * z);
                super::marks::convex(canvas, &[tip, (cx - 0.46 * z, cy - 0.04 * z), notch], ink);
                super::marks::convex(canvas, &[tip, notch, (cx + 0.04 * z, cy + 0.46 * z)], ink);
                None
            }
            PermissionKind::Notifications => Some(if denied { cup::BELL_SLASH_FILL } else { cup::BELL_FILL }),
            PermissionKind::Clipboard => Some(cup::DOC_ON_CLIPBOARD_FILL),
            PermissionKind::Downloads => Some(cup::ARROW_DOWN_CIRCLE),
            PermissionKind::FileEditing => Some(cup::PENCIL),
            PermissionKind::Midi => Some(cup::MUSIC_NOTE),
            PermissionKind::WindowManagement => Some(cup::MACWINDOW),
            PermissionKind::Screen => Some(cup::TV),
            PermissionKind::LocalFonts => Some(cup::DOC),
            PermissionKind::Sensors => Some(cup::VIEWFINDER),
        };
        if let Some(glyph) = glyph {
            let mask = self.glyphs.mask(glyph, size.round() as u32);
            canvas.blit_centered_mask(mask, cx, cy, ink);
        }
        if denied && kind != PermissionKind::Notifications {
            let thick = (0.1 * z).max(1.0);
            super::marks::stroke(canvas, (cx - 0.48 * z, cy - 0.48 * z), (cx + 0.48 * z, cy + 0.48 * z), thick, ink);
        }
    }

    /// The × (at a tab's start, as on the Mac, or at its end) and the speaker: round buttons, lit when
    /// the pointer is on them. A tab shows its × while the pointer is on it.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn tab_extras(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: &Layout,
        view: &View<'_>,
        palette: &Palette,
        index: usize,
        tab: &Tab,
        over: bool,
    ) {
        let s = layout.scale;
        let dx = view.drag.filter(|(n, _)| *n == index).map_or(0.0, |(_, dx)| dx);
        let shift = |r: RectF| RectF::new(r.x + dx, r.y, r.width, r.height);
        let hover = view.buttons.motion(Hit::Tab(index)).hover.clamp(0.0, 1.0);
        // On the Mac a tab shows its × only while the pointer is on it.
        let shown = if over { hover.max(0.35) } else { hover };
        let lit = |on: bool| if on { with_alpha(palette.primary, if palette.dark { 0.16 } else { 0.10 }) } else { 0 };
        if shown > 0.01
            && let Some(close) = layout.tab_close(index).map(shift)
        {
            let on = view.hovered == Some(Hit::TabClose(index));
            if on {
                canvas.fill_circle(close.center_x(), close.center_y(), close.height * 0.5, lit(true));
            }
            let ink = if on { palette.primary } else { palette.secondary };
            self.fitted.draw(canvas, cup::XMARK, 8.0, close.center_x(), close.center_y(), with_alpha(ink, shown), s);
        }
        if super::tab_bar::has_speaker(tab, view.tabs.active_id(), layout.mode)
            && let Some(audio) = layout.tab_audio(index).map(shift)
        {
            let on = view.hovered == Some(Hit::TabAudio(index));
            if on {
                canvas.fill_circle(audio.center_x(), audio.center_y(), audio.height * 0.5, lit(true));
            }
            let glyph = if tab.muted { cup::SPEAKER_SLASH_FILL } else { cup::SPEAKER_2_FILL };
            let ink = if on { palette.primary } else { palette.secondary };
            self.fitted.draw(canvas, glyph, 11.0, audio.center_x(), audio.center_y(), ink, s);
        }
    }

    /// What is dragged (a tab pulled off the row, a favorite), floating over the page: a glass
    /// capsule with its icon and its name, into `pixels` (`w` by `h`, `rect` the
    /// capsule in it).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_ghost(
        &mut self,
        pixels: &mut [u32],
        w: usize,
        h: usize,
        rect: RectF,
        label: &str,
        badge: Badge<'_>,
        solid: bool,
        palette: &Palette,
        s: f32,
    ) {
        pixels.fill(0);
        let mut canvas = Canvas::new(pixels, w, h);
        let r = rect.height * 0.5;
        // Over other programs there is no glass under it.
        if solid {
            super::glass::panel_shadow(&mut canvas, rect, r, palette.dark, s);
            let under = mako_ui::geom::inflate(rect, 0.5);
            canvas.fill_rounded_rect(under, r + 0.5, 0x50_000000);
            canvas.fill_rounded_rect(rect, r, super::glass::popover_fill(palette.dark) | 0xFF00_0000);
            super::glass::panel_edge(&mut canvas, rect, r, palette.dark, s);
        }
        let side = (16.0 * s).round();
        let x = rect.x + 14.0 * s;
        let at = RectF::new(x.round(), (rect.center_y() - side * 0.5).round(), side, side);
        match badge {
            Badge::Tab(Some(icon)) => canvas.blit_bitmap(icon, at, 1.0),
            Badge::Tab(None) => self.sign(&mut canvas, cup::GLOBE, side * 0.85, at.center_x(), at.center_y(), with_alpha(palette.primary, 0.55)),
            Badge::Favorite(entry, icons) => self.draw_line_icon(&mut canvas, at, entry, icons, palette),
            Badge::Group => self.side_sign(&mut canvas, super::pages::Sign::Mark(Icon::Overview), at.center_x(), at.center_y() - s, palette.primary, s),
        }
        let text = RectF::new(x + side + 8.0 * s, rect.y, (rect.right() - 14.0 * s - x - side - 8.0 * s).max(4.0), rect.height);
        self.text.draw_text_in_rect(&mut canvas, label, text, FontFace::Semibold, (Typography::FOOTNOTE * s).round(), palette.primary);
    }

    fn draw_favorites(&mut self, canvas: &mut Canvas<'_>, layout: &Layout, view: &View<'_>, palette: &Palette) {
        use super::favorites_menu::Hung;
        let s = layout.scale;
        let size = (Typography::FOOTNOTE * s).round();
        let round = (6.0 * s).round();
        // Lit under the pointer, more while its popover is open.
        let lit = |hit: Hit, open: bool| {
            let glow = if open { 0.14 } else if view.hovered == Some(hit) { 0.08 } else { 0.0 };
            (glow > 0.0).then(|| with_alpha(palette.primary, glow))
        };
        for (n, (&rect, entry)) in layout.favorites.iter().zip(view.favorites).enumerate() {
            let folder = entry.folder.is_some();
            if let Some(glow) = lit(Hit::Favorite(n), folder && view.favorites_menu == Some(Hung::Bar(entry.favorite))) {
                canvas.fill_rounded_rect(rect, round, glow);
            }
            let side = (14.0 * s).round();
            let icon = RectF::new(rect.x + 4.0 * s, (rect.center_y() - side * 0.5).round(), side, side);
            self.draw_line_icon(canvas, icon, entry, view.site_icons, palette);
            let mark = if folder { 12.0 * s } else { 0.0 };
            let text = RectF::new(icon.right() + 5.0 * s, rect.y, rect.right() - icon.right() - 8.0 * s - mark, rect.height);
            self.text.draw_text_in_rect(canvas, &entry.title, text, FontFace::Regular, size, palette.primary);
            if folder {
                self.sign(canvas, cup::CHEVRON_DOWN, 8.0 * s, rect.right() - 9.0 * s, rect.center_y() + 0.5 * s, palette.secondary);
            }
        }
        if let Some(rect) = layout.favorites_more {
            if let Some(glow) = lit(Hit::FavoritesMore, view.favorites_menu == Some(Hung::More)) {
                canvas.fill_rounded_rect(rect, round, glow);
            }
            for by in [-2.5, 2.5] {
                self.sign(canvas, cup::CHEVRON_RIGHT, 10.0 * s, rect.center_x() + by * s, rect.center_y(), palette.secondary);
            }
        }
        let Some(bar) = layout.favorites_bar else {
            return;
        };
        if view.favorites.is_empty() && layout.favorites_more.is_none() {
            let hint = RectF::new(bar.x + 14.0 * s, bar.y, (bar.width - 28.0 * s).max(4.0), bar.height);
            self.text.draw_text_in_rect(canvas, view.strings.fav_bar_empty, hint, FontFace::Regular, size, palette.secondary);
        }
        if let Some(over) = view.fav_drop.filter(|o| bar.contains(o.rect().center_x(), o.rect().center_y())) {
            super::favorites_menu::draw_drop(canvas, over, (0.0, 0.0), palette, s);
        }
    }

    pub(super) fn draw_no_engine(&mut self, canvas: &mut Canvas<'_>, page: RectF, strings: &SonariStrings, palette: &Palette, s: f32) {
        let line = (22.0 * s).round();
        let title = RectF::new(page.x, page.center_y() - line, page.width, line);
        self.text.draw_text_centered(canvas, strings.runtime_missing, title, FontFace::Semibold, (Typography::BODY * s * 1.2).round(), palette.primary);
        let detail = RectF::new(page.x, title.bottom() + 4.0 * s, page.width, line);
        self.text.draw_text_centered(canvas, strings.runtime_missing_detail, detail, FontFace::Regular, (Typography::BODY * s).round(), palette.secondary);
    }
}

/// A Liquid Glass capsule: its shadow, its glass over what is under it, and its rim.
/// Everything from the line `y` down.
fn below(y: f32) -> ClipRect {
    ClipRect {
        x0: i32::MIN,
        y0: y.round() as i32,
        x1: i32::MAX,
        y1: i32::MAX,
    }
}

/// A toolbar capsule with the Finder's glass.
/// A capsule of the toolbar: of glass, or full of a colour over a profile's page.
fn shell(canvas: &mut Canvas<'_>, rect: RectF, palette: &Palette, (glass, full): Shell, s: f32) {
    match full {
        Some(fill) => super::glass::full(canvas, rect, fill, 1.0),
        None => glass_shell(canvas, rect, palette, glass, s),
    }
}

fn glass_shell(canvas: &mut Canvas<'_>, rect: RectF, palette: &Palette, glass: GlassProfile, s: f32) {
    super::glass::capsule(canvas, rect, glass, palette.dark, s);
}

pub(super) fn placeholder<'a>(view: &View<'a>) -> &'a str {
    if view.private {
        view.strings.private_placeholder
    } else {
        view.strings.address_placeholder
    }
}

#[cfg(test)]
mod bench {
    use super::*;
    use crate::finder_fonts::Win32FontSource;
    use mako_ui::widgets::text_field::TextField;
    use shell_core::Language;
    use shell_core::i18n::sonari_strings_in;
    use shell_core::sonari::settings::TabLayout;
    use shell_ports::FontSourcePort;

    use super::super::layout::{Layout, LayoutInput};

    /// Drops in every state, light, dark and private, at 1x and 2x, and what a frame of them costs:
    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows --lib sonari_drops_snapshot -- --ignored --nocapture`
    #[test]
    #[ignore = "writes PNGs to look at"]
    fn sonari_drops_snapshot() {
        use super::super::layout::DropTarget;
        let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        let field = TextField::new("", 100);
        let buttons = ButtonPhysics::default();
        let site_icons = HashMap::new();
        // Round coloured marks for icons, one colour a site.
        let mark = |argb: u32, side: u32| {
            let mut px = vec![0u32; (side * side) as usize];
            for (i, p) in px.iter_mut().enumerate() {
                let (x, y) = ((i as u32 % side) as f32 - side as f32 / 2.0 + 0.5, (i as u32 / side) as f32 - side as f32 / 2.0 + 0.5);
                if x * x + y * y <= (side as f32 / 2.0).powi(2) {
                    *p = argb;
                }
            }
            shell_core::IconBitmap::new(side, side, px)
        };
        let sites: [(&str, u32); 6] = [
            ("https://github.com/", 0xFF_24292F),
            ("https://en.wikipedia.org/wiki/Nebula", 0xFF_9A9A9A),
            ("https://github.com/features", 0xFF_24292F),
            ("https://www.roblox.com/", 0xFF_335FFF),
            ("https://en.wikipedia.org/wiki/Star", 0xFF_9A9A9A),
            ("https://example.com/", 0xFF_E0703A),
        ];
        // (name, theme, tint, private)
        type Look<'a> = (&'a str, bool, Option<u32>, bool);
        let looks: [Look; 4] = [("dark", true, None, false), ("light", false, None, false), ("private", true, None, true), ("tinted", false, Some(0xFF_C8102E), false)];
        for scale in [1.0f32, 2.0] {
            let mut tabs = Tabs::new();
            for (url, _) in sites {
                tabs.open(url, true);
            }
            let pin = tabs.all()[5].id;
            tabs.set_pinned(pin, true);
            tabs.select(1);
            let side = (16.0 * scale) as u32;
            let icons: HashMap<u64, shell_core::IconBitmap> = tabs
                .all()
                .iter()
                .map(|t| (t.id, mark(sites.iter().find(|(u, _)| *u == t.url).map_or(0xFF_888888, |(_, c)| *c), side)))
                .collect();
            let mut asleep = std::collections::HashSet::new();
            asleep.insert(tabs.all()[4].id);
            asleep.insert(tabs.all()[5].id);
            let drops = shell_core::sonari::drops::drops(tabs.all());
            let (w, band) = ((1000.0 * scale) as u32, (100.0 * scale) as u32);
            let layout = Layout::compute(LayoutInput {
                width: w,
                height: (700.0 * scale) as u32,
                scale,
                mode: TabLayout::Drops,
                tabs: tabs.len(),
                pinned: tabs.pinned_count(),
                active: tabs.active_index(),
                favorites: None,
                sidebar: false,
                full_screen: false,
                close_right: false,
                downloads: false,
                slide: None,
                extensions: 0,
                home: false,
                favorites_button: false,
                privacy_button: false,
                buttons: Default::default(),
                drops: &drops,
            });
            let second = layout.drops.iter().find(|d| !d.pill && !d.pinned).unwrap();
            let lens_x = second.rect.center_x();
            let onto = layout.drops.iter().rev().find(|d| !d.pill && !d.pinned).unwrap().index;
            // (state, lens, drag)
            type DropDrag = Option<(usize, f32, Option<DropTarget>)>;
            type State<'a> = (&'a str, Option<(f32, f32)>, DropDrag);
            let states: [State; 3] = [
                ("rest", None, None),
                ("lens", Some((lens_x, 1.0)), None),
                ("drag", None, Some((second.index, 40.0 * scale, Some(DropTarget::Onto(onto))))),
            ];
            for (look, dark, tint, private) in looks {
                let rows = states.len() as u32;
                let mut sheet = vec![0u32; (w * band * rows) as usize];
                for (row, (state, lens, drag)) in states.iter().enumerate() {
                    let view = View {
                        lights: Lights::default(),
                        strings: sonari_strings_in(Language::PtBr),
                        tabs: &tabs,
                        field: &field,
                        field_focused: false,
                        completion: None,
                        hovered: None,
                        progress: None,
                        app: None,
                        spin: 0.0,
                        reload_turn: 0.0,
                        private,
                        icons: &icons,
                        show_icons: true,
                        always_titles: false,
                        full_address: false,
                        add_extension: false,
                        site_panel_open: false,
                        translate_open: false,
                        permits: Vec::new(),
                        star: Some(false),
                        star_pop: 0.0,
                        history: (false, false),
                        favorites_menu: None,
                        fav_drop: None,
                        landing: None,
                        extensions: Default::default(),
                        privacy: (false, true),
                        drag: None,
                        favorites: &[],
                        site_icons: &site_icons,
                        notice: None,
                        reader: Default::default(),
                        translate: Default::default(),
                        adder: Default::default(),
                        overview: false,
                        downloads: None,
                        tint,
                        buttons: &buttons,
                        glass: shell_core::GlassProfile::default(),
                        asleep: &asleep,
                        drop_list: &drops,
                        lens: *lens,
                        drop_drag: *drag,
                        drag_torn: false,
                        sliding: false,
                        bar: Default::default(),
                        start: Default::default(),
                    };
                    let palette = Palette::from_appearance(&shell_core::Appearance::default(), dark || private);
                    let mut px = vec![palette.background | 0xFF00_0000; (w * (700.0 * scale) as u32) as usize];
                    let frames = 20;
                    let started = std::time::Instant::now();
                    for _ in 0..frames {
                        let mut canvas = Canvas::new(&mut px, w as usize, (700.0 * scale) as usize);
                        scene.draw_chrome(&mut canvas, &layout, &view, &palette, dark || private);
                    }
                    let each = started.elapsed().as_secs_f64() * 1000.0 / f64::from(frames);
                    println!("drops {look} {state} {scale}x: {each:.2} ms a chrome frame");
                    let top = (layout.chrome.bottom() - band as f32).max(0.0) as usize;
                    for y in 0..band as usize {
                        let from = (top + y) * w as usize;
                        let to = (row * band as usize + y) * w as usize;
                        sheet[to..to + w as usize].copy_from_slice(&px[from..from + w as usize]);
                    }
                }
                let rgb: Vec<u8> = sheet.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
                let name = format!("sonari-drops-{look}-{scale}x.png");
                std::fs::write(dir.join(name), crate::test_png::encode_png(w, band * rows, &rgb)).unwrap();
            }
        }
    }

    /// The tab row in every state, light, dark, private and tinted, in Safari's window's width:
    /// `MAKO_SETTINGS_SNAPSHOT_DIR=<dir> cargo test -p platform-windows --lib sonari_tabs_snapshot -- --ignored`
    #[test]
    #[ignore = "writes PNGs to look at"]
    fn sonari_tabs_snapshot() {
        draw_tab_sheets(TabLayout::Separate);
    }

    #[test]
    #[ignore = "writes PNGs to look at"]
    fn sonari_compact_snapshot() {
        draw_tab_sheets(TabLayout::Compact);
    }

    /// Every state of the tab bar of `mode`, under each other, one picture for each look and scale.
    fn draw_tab_sheets(mode: TabLayout) {
        let compact = mode == TabLayout::Compact;
        let mut typed = TextField::new("https://example.com/1", 100);
        typed.select_all();
        let dir = std::env::var_os("MAKO_SETTINGS_SNAPSHOT_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        let field = TextField::new("", 100);
        let site_icons = HashMap::new();
        let mark = |argb: u32, side: u32| {
            let mut px = vec![0u32; (side * side) as usize];
            for (i, p) in px.iter_mut().enumerate() {
                let (x, y) = ((i as u32 % side) as f32 - side as f32 / 2.0 + 0.5, (i as u32 / side) as f32 - side as f32 / 2.0 + 0.5);
                if x * x + y * y <= (side as f32 / 2.0).powi(2) {
                    *p = argb;
                }
            }
            shell_core::IconBitmap::new(side, side, px)
        };
        type Look<'a> = (&'a str, bool, Option<u32>, bool);
        let looks: [Look; 8] = [
            ("white", false, Some(0xFF_FFFFFF), false),
            ("dark", true, None, false),
            ("light", false, None, false),
            ("private", true, None, true),
            ("tinted", true, Some(0xFF_C8102E), false),
            ("grey", false, Some(0xFF_E6E6E6), false),
            ("night", true, Some(0xFF_1E1E1E), false),
            ("behind", false, None, false),
        ];
        for scale in [1.0f32, 1.5, 2.0] {
            let mut tabs = Tabs::new();
            for (url, title) in [
                ("https://example.com/0", "Exemplo"),
                ("https://example.com/1", "Um título de tamanho médio"),
                ("https://example.com/2", "Notas"),
                ("https://example.com/3", "Um título muito comprido que não cabe em aba nenhuma de jeito nenhum, nem na janela inteira"),
                ("https://example.com/4", "Fotos"),
            ] {
                let id = tabs.open(url, true);
                tabs.get_mut(id).unwrap().title = title.into();
            }
            tabs.select(1);
            let mut start = Tabs::new();
            for (url, title) in [("mako://newtab", ""), ("https://a.com", "Roblox"), ("https://b.com", "Um título de tamanho médio"), ("https://c.com", "Exemplo"), ("https://d.com", "Página com cor")] {
                let id = start.open(url, true);
                start.get_mut(id).unwrap().title = title.into();
            }
            let mut pinned = tabs.clone();
            for n in [2, 4] {
                let id = pinned.all()[n].id;
                pinned.set_pinned(id, true);
            }
            let sounding = pinned.all()[3].id;
            pinned.get_mut(sounding).unwrap().playing_audio = true;
            let muted = pinned.all()[4].id;
            pinned.get_mut(muted).unwrap().muted = true;
            pinned.select(2);
            let mut many = tabs.clone();
            for n in 0..9 {
                let id = many.open("https://example.org/", false);
                many.get_mut(id).unwrap().title = format!("Aba {n}");
            }
            let loading = many.all()[7].id;
            (many.get_mut(loading).unwrap().loading, many.get_mut(loading).unwrap().title) = (true, String::new());
            let mut crowd = many.clone();
            for _ in 0..40 {
                crowd.open("https://example.net/", false);
            }
            let mut end = crowd.clone();
            end.select(crowd.len() - 1);
            let side = (16.0 * scale) as u32;
            let colours = [0xFF_37975B, 0xFF_335FFF, 0xFF_AA3CC8, 0xFF_DC2846, 0xFF_14A0B4];
            let icons: HashMap<u64, shell_core::IconBitmap> = tabs.all().iter().take(5).enumerate().map(|(n, t)| (t.id, mark(colours[n], side))).collect();
            let (w, h) = ((1251.0 * scale) as u32, (110.0 * scale) as u32);
            let lay = |tabs: &Tabs| Layout::compute(LayoutInput {
                width: w,
                height: (655.0 * scale) as u32,
                scale,
                mode,
                tabs: tabs.len(),
                pinned: tabs.pinned_count(),
                active: tabs.active_index(),
                favorites: None,
                sidebar: false,
                full_screen: false,
                close_right: false,
                downloads: false,
                slide: None,
                extensions: 0,
                home: false,
                favorites_button: false,
                privacy_button: false,
                buttons: Default::default(),
                drops: &[],
            });
            let band = (lay(&tabs).chrome.bottom() + 6.0 * scale) as u32;
            // (state, its tabs, hovered, dragged)
            type State<'a> = (&'a str, &'a Tabs, Option<Hit>, Option<(usize, f32)>);
            let mut states: Vec<State> = vec![
                ("rest", &tabs, None, None),
                ("hover", &tabs, Some(Hit::Tab(2)), None),
                ("close", &tabs, Some(Hit::TabClose(1)), None),
                ("behind close", &tabs, Some(Hit::TabClose(0)), None),
                ("drag", &tabs, None, Some((1, 120.0 * scale))),
                ("start", &start, None, None),
                ("pinned", &pinned, Some(Hit::TabAudio(3)), None),
                ("many", &many, None, None),
                ("crowd", &crowd, None, None),
                ("crowd's end", &end, None, None),
            ];
            if compact {
                states.extend([
                    ("front", &tabs, Some(Hit::Address), None),
                    ("typing", &tabs, None, None),
                    ("typing over", &tabs, Some(Hit::Address), None),
                    ("coming in", &end, None, None),
                    ("coming from the start", &tabs, None, None),
                ]);
            }
            for (look, dark, tint, private) in looks {
                let mut sheet = vec![0u32; (w * band * states.len() as u32) as usize];
                for (row, (state, tabs, hovered, drag)) in states.iter().enumerate() {
                    let mut layout = lay(tabs);
                    if compact {
                        let moved = match *state {
                            "coming in" => 90.0,
                            "coming from the start" => -240.0,
                            _ => 0.0,
                        };
                        layout.tabs[tabs.active_index()].x += moved * scale;
                        layout.field_on_front();
                    }
                    let typing = compact && (state.starts_with("typing") || *state == "start");
                    let over = layout.tab_of(*hovered).and_then(|n| tabs.all().get(n)).map(|t| (t.id, 1.0));
                    let mut lights = Lights::default();
                    lights.state.focused = look != "behind";
                    let mut buttons = ButtonPhysics::default();
                    let lit = match hovered {
                        Some(Hit::Tab(n) | Hit::TabClose(n)) => Some(Hit::Tab(*n)),
                        other => *other,
                    };
                    buttons.set_hovered(lit);
                    let t0 = std::time::Instant::now();
                    for k in 1..60 {
                        buttons.step(t0 + std::time::Duration::from_millis(k * 16));
                    }
                    let asleep = std::collections::HashSet::new();
                    let view = View {
                        lights,
                        strings: sonari_strings_in(Language::PtBr),
                        tabs,
                        field: if *state == "start" { &field } else { &typed },
                        field_focused: typing,
                        completion: None,
                        hovered: *hovered,
                        progress: None,
                        app: None,
                        spin: 0.0,
                        reload_turn: 0.0,
                        private,
                        icons: &icons,
                        show_icons: true,
                        always_titles: false,
                        full_address: false,
                        add_extension: false,
                        site_panel_open: false,
                        translate_open: false,
                        permits: Vec::new(),
                        star: Some(false),
                        star_pop: 0.0,
                        history: (false, false),
                        favorites_menu: None,
                        fav_drop: None,
                        landing: None,
                        extensions: Default::default(),
                        privacy: (false, true),
                        drag: *drag,
                        favorites: &[],
                        site_icons: &site_icons,
                        notice: None,
                        reader: Default::default(),
                        translate: Default::default(),
                        adder: Default::default(),
                        overview: false,
                        downloads: None,
                        tint,
                        buttons: &buttons,
                        glass: shell_core::GlassProfile::default(),
                        asleep: &asleep,
                        drop_list: &[],
                        lens: None,
                        drop_drag: None,
                        drag_torn: false,
                        sliding: false,
                        bar: super::super::tab_bar::Shown { crosses: over.into_iter().collect(), ..Default::default() },
                        start: Default::default(),
                    };
                    let palette = Palette::from_appearance(&shell_core::Appearance::default(), dark || private);
                    let mut px = vec![palette.background | 0xFF00_0000; (w * h) as usize];
                    {
                        let mut canvas = Canvas::new(&mut px, w as usize, h as usize);
                        scene.draw_chrome(&mut canvas, &layout, &view, &palette, dark || private);
                    }
                    // What a frame of this state costs, once the kept glass is made.
                    if look == "dark" {
                        let frames = 10;
                        let started = std::time::Instant::now();
                        for _ in 0..frames {
                            let mut canvas = Canvas::new(&mut px, w as usize, h as usize);
                            scene.draw_chrome(&mut canvas, &layout, &view, &palette, true);
                        }
                        let each = started.elapsed().as_secs_f64() * 1000.0 / f64::from(frames);
                        println!("tabs {} {scale}x: {each:.2} ms a chrome frame", states[row].0);
                    }
                    for y in 0..band as usize {
                        let from = y * w as usize;
                        let to = (row * band as usize + y) * w as usize;
                        sheet[to..to + w as usize].copy_from_slice(&px[from..from + w as usize]);
                    }
                }
                // The tab pulled off the row, as it floats over the page.
                {
                    let palette = Palette::from_appearance(&shell_core::Appearance::default(), dark || private);
                    let (gw, gh) = ((260.0 * scale) as usize, (60.0 * scale) as usize);
                    let mut ghost = vec![0u32; gw * gh];
                    let tab = &tabs.all()[2];
                    scene.draw_ghost(&mut ghost, gw, gh, RectF::new(20.0 * scale, 14.0 * scale, 220.0 * scale, 32.0 * scale), &tab.label(""), Badge::Tab(icons.get(&tab.id)), false, &palette, scale);
                    let back = palette.background | 0xFF00_0000;
                    let rgb: Vec<u8> = ghost
                        .iter()
                        .flat_map(|&p| {
                            let a = (p >> 24) as f32 / 255.0;
                            let mixc = |sh: u32| (((p >> sh) & 255) as f32 * a + ((back >> sh) & 255) as f32 * (1.0 - a)) as u8;
                            [mixc(16), mixc(8), mixc(0)]
                        })
                        .collect();
                    std::fs::write(dir.join(format!("sonari-ghost-{look}-{scale}x.png")), crate::test_png::encode_png(gw as u32, gh as u32, &rgb)).unwrap();
                }
                let rgb: Vec<u8> = sheet.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
                let name = format!("sonari-{}-{look}-{scale}x.png", if compact { "compact" } else { "tabs" });
                std::fs::write(dir.join(name), crate::test_png::encode_png(w, band * states.len() as u32, &rgb)).unwrap();
            }
        }
    }

    #[test]
    fn the_toolbars_glass_follows_a_colour_as_if_drawn_over_it() {
        let layout = Layout::compute(LayoutInput {
            width: 1340,
            height: 730,
            scale: 1.0,
            mode: TabLayout::Separate,
            tabs: 1,
            pinned: 0,
            active: 0,
            favorites: None,
            sidebar: false,
            full_screen: false,
            close_right: false,
            downloads: true,
            slide: None,
            extensions: 1,
            home: false,
            favorites_button: false,
            privacy_button: false,
            buttons: Default::default(),
            drops: &[],
        });
        for (dark, from, others) in [
            (true, 0xFF_1C1C1E, [0xFF_202830, 0xFF_000000, 0xFF_5A1030]),
            (false, 0xFF_FFFFFF, [0xFF_FBFBFB, 0xFF_E0F0C8, 0xFF_90A0FF]),
        ] {
            let palette = Palette::from_appearance(&shell_core::Appearance::default(), dark);
            let key = |colour: u32| BaseKey {
                width: layout.width,
                height: layout.toolbar.height,
                toolbar_x: 0.0,
                capsules: [layout.sidebar_button, RectF::default(), layout.nav_group, RectF::default(), RectF::default(), layout.address, layout.actions_group, RectF::default()],
                colours: (colour, colour),
                glass: GlassProfile::default(),
                full: None,
                dark,
                private: false,
                sidebar_button: true,
                nav: true,
                sliding: false,
            };
            let far = far_from(from);
            let tones = [(from, base_pixels(&layout, &key(from), &palette)), (far, base_pixels(&layout, &key(far), &palette))];
            let mut shown = Vec::new();
            for colour in others.into_iter().chain([from]) {
                between(&tones, colour, &mut shown);
                let drawn = base_pixels(&layout, &key(colour), &palette);
                // Rounding alone: by a level or two of 255, and on almost no pixel by more.
                let off: Vec<u32> = shown.iter().zip(&drawn).map(|(&a, &b)| [24, 16, 8, 0].map(|at| (a >> at & 0xFF).abs_diff(b >> at & 0xFF)).into_iter().max().unwrap_or(0)).collect();
                let over = |level: u32| off.iter().filter(|&&d| d > level).count();
                assert_eq!(over(3), 0, "{colour:08X}");
                assert!(over(1) < off.len() / 1000, "{colour:08X}: {} pixels", over(1));
            }
        }
    }

    /// What a frame of the sidebar sliding open costs the chrome:
    /// `cargo test --release -p platform-windows --lib sonari_sidebar_bench -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn sonari_sidebar_bench() {
        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        let mut tabs = Tabs::new();
        for site in ["https://www.roblox.com", "https://github.com", "https://example.com"] {
            tabs.open(site, true);
        }
        let field = TextField::new("", 100);
        let buttons = ButtonPhysics::default();
        let icons = HashMap::new();
        let site_icons = HashMap::new();
        let asleep = std::collections::HashSet::new();
        for scale in [1.0f32, 2.0] {
            let (w, h) = ((1920.0 * scale) as u32, (1040.0 * scale) as u32);
            let palette = Palette::from_appearance(&shell_core::Appearance::default(), true);
            let mut px = vec![0u32; (w * h) as usize];
            let frames = 30;
            for still in [true, false] {
            let started = std::time::Instant::now();
            for k in 0..frames {
                let open = if still { 0.0 } else { k as f32 / frames as f32 };
                let layout = Layout::compute(LayoutInput {
                    width: w,
                    height: h,
                    scale,
                    mode: TabLayout::Separate,
                    tabs: 3,
                    pinned: 0,
                    active: 0,
                    favorites: None,
                    sidebar: true,
                    full_screen: false,
                    close_right: false,
                    downloads: false,
                    slide: Some(super::super::transitions::Slide { sidebar: open, strip: 1.0, favorites: 0.0 }),
                    extensions: 0,
                    home: false,
                    favorites_button: false,
                    privacy_button: false,
                    buttons: Default::default(),
                    drops: &[],
                });
                let view = View {
                    lights: Lights::default(),
                    strings: sonari_strings_in(Language::PtBr),
                    tabs: &tabs,
                    field: &field,
                    field_focused: false,
                    completion: None,
                    hovered: None,
                    progress: None,
                    app: None,
                    spin: 0.0,
                    reload_turn: 0.0,
                    private: false,
                    icons: &icons,
                    show_icons: true,
                    always_titles: false,
                    full_address: false,
                    add_extension: false,
                    site_panel_open: false,
                    translate_open: false,
                    permits: Vec::new(),
                    star: Some(false),
                    star_pop: 0.0,
                    history: (false, false),
                    favorites_menu: None,
                    fav_drop: None,
                    landing: None,
                    extensions: Default::default(),
                    privacy: (false, true),
                    drag: None,
                    favorites: &[],
                    site_icons: &site_icons,
                    notice: None,
                    reader: Default::default(),
                    translate: Default::default(),
                    adder: Default::default(),
                    overview: false,
                    downloads: None,
                    tint: None,
                    buttons: &buttons,
                    glass: shell_core::GlassProfile::default(),
                    asleep: &asleep,
                    drop_list: &[],
                    lens: None,
                    drop_drag: None,
                    drag_torn: false,
                    sliding: !still,
                    bar: Default::default(),
                    start: Default::default(),
                };
                let mut canvas = Canvas::new(&mut px, w as usize, h as usize);
                scene.draw_chrome(&mut canvas, &layout, &view, &palette, true);
            }
            let each = started.elapsed().as_secs_f64() * 1000.0 / f64::from(frames);
            let what = if still { "still" } else { "sliding" };
            println!("sidebar {what} {scale}x ({w}x{h}): {each:.2} ms of chrome a frame");
            }
        }
    }

    /// How long one toolbar frame takes:
    /// `cargo test -p platform-windows --lib sonari_chrome_bench -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn sonari_chrome_bench() {
        let mut scene = Scene::new(&Win32FontSource.load_ui_fonts());
        let mut tabs = Tabs::new();
        for site in ["https://www.masterclass.com", "https://github.com", "https://ccmagazine.es"] {
            tabs.open(site, true);
        }
        let field = TextField::new("", 100);
        let buttons = ButtonPhysics::default();
        let icons = HashMap::new();
        let site_icons = HashMap::new();
        for scale in [1.0f32, 2.0] {
            let (w, h) = ((1340.0 * scale) as u32, (730.0 * scale) as u32);
            let layout = Layout::compute(LayoutInput {
                width: w,
                height: h,
                scale,
                mode: TabLayout::Separate,
                tabs: 3,
                pinned: 0,
                active: 0,
                favorites: None,
                sidebar: false,
                full_screen: false,
                close_right: false,
                downloads: false,
                slide: None,
                extensions: 0,
                home: false,
                favorites_button: false,
                privacy_button: false,
                buttons: Default::default(),
                drops: &[],
            });
            let asleep = std::collections::HashSet::new();
            let view = View {
                lights: Lights::default(),
                strings: sonari_strings_in(Language::PtBr),
                tabs: &tabs,
                field: &field,
                field_focused: false,
                completion: None,
                hovered: Some(Hit::Back),
                progress: Some(0.4),
                app: None,
                spin: 0.0,
                reload_turn: 0.0,
                private: false,
                icons: &icons,
                show_icons: true,
                always_titles: false,
                full_address: false,
                add_extension: false,
                site_panel_open: false,
                translate_open: false,
                permits: Vec::new(),
                star: Some(false),
                star_pop: 0.0,
                history: (false, false),
                favorites_menu: None,
                fav_drop: None,
                landing: None,
                extensions: Default::default(),
                privacy: (false, true),
                drag: None,
                favorites: &[],
                site_icons: &site_icons,
                notice: None,
                reader: Default::default(),
                translate: Default::default(),
                adder: Default::default(),
                overview: false,
                downloads: None,
                tint: Some(0xFF_101010),
                buttons: &buttons,
                glass: shell_core::GlassProfile::default(),
                asleep: &asleep,
                drop_list: &[],
                lens: None,
                drop_drag: None,
                drag_torn: false,
                sliding: false,
                bar: Default::default(),
                start: Default::default(),
            };
            let palette = Palette::from_appearance(&shell_core::Appearance::default(), true);
            let mut px = vec![0u32; (w * h) as usize];
            let frames = 30;
            let started = std::time::Instant::now();
            for _ in 0..frames {
                let mut canvas = Canvas::new(&mut px, w as usize, h as usize);
                scene.draw_chrome(&mut canvas, &layout, &view, &palette, true);
            }
            let each = started.elapsed().as_secs_f64() * 1000.0 / f64::from(frames);
            println!("chrome {scale}x ({w}x{}): {each:.2} ms a frame", layout.chrome.height);
            let time = |label: &str, px: &mut Vec<u32>, f: &mut dyn FnMut(&mut Canvas<'_>)| {
                let started = std::time::Instant::now();
                for _ in 0..frames {
                    let mut canvas = Canvas::new(px, w as usize, h as usize);
                    f(&mut canvas);
                }
                let each = started.elapsed().as_secs_f64() * 1000.0 / f64::from(frames);
                println!("  {label}: {each:.2} ms");
            };
            let glass = shell_core::GlassProfile::default();
            time("background", &mut px, &mut |c| c.fill_rounded_gradient(layout.chrome, 0.0, 0xFF_101010, 0xFF_101010));
            time("4 toolbar glass", &mut px, &mut |c| {
                for r in [layout.sidebar_button, layout.nav_group, layout.address, layout.actions_group] {
                    glass_shell(c, r, &palette, glass, scale);
                }
            });
            time("lights", &mut px, &mut |c| {
                let mut cache = TrafficLightRasterCache::default();
                draw_traffic_lights(c, &layout.lights, &Lights::default(), &palette, &mut cache);
            });
        }
    }
}
