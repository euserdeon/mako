//! The Start Page as a workspace: what it shows behind (the wallpaper, the space picture of the
//! day, a picture of the user's own, or none, softly out of focus or sharp), the system monitor,
//! the shortcut added from it and its Settings button.

use std::collections::HashMap;
use shell_core::i18n::fill;
use shell_core::sonari::display_address;
use shell_core::sonari::library::{Bookmark, Place};
use shell_core::sonari::profiles::{Symbol, Tint};
use shell_core::sonari::settings::{NewPage, StartBackground};
use shell_core::sonari::start::{Kind, PageBackground};
use mako_ui::geom::RectF;

use super::dialog::{Ask, AskKind};
use super::profile_face::page_colour;
use super::start_backdrop::{BackdropKey, CoverKey, Glass, SOFT};
use super::start_slide::{Painter, ShotKey, StartShot, drawn_on};
use super::widgets::draw::{DARK_EDGE, LIGHT_EDGE, PageLook};
use super::widgets::{StartData, StartGeom, View};
use super::{Surface, SonariApp, now_secs};
use crate::app_window::MakoAppWindow;

/// How much of the Start Page is drawn ahead at once: these rows, until this long has passed.
const ROWS_AT_ONCE: usize = 48;
const AHEAD_FOR: std::time::Duration = std::time::Duration::from_millis(2);

/// Where the backdrop's picture comes from, to know when it must be made again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct SourceKey {
    pub background: Option<StartBackground>,
    pub path: String,
    pub stamp: i64,
    /// Two colours in place of a picture, the page's top and its foot.
    pub colors: Option<(u32, u32)>,
    /// What is repeated all over them.
    pub pattern: Option<Pattern>,
}

/// The symbol of a profile all over its Start Page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Pattern {
    pub symbol: Symbol,
    /// It is darker than what it is on, not lighter.
    pub dark: bool,
    /// Hundredths of a pixel for each point.
    pub scale: u32,
}

/// What is behind the page in front.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Background {
    pub from: StartBackground,
    pub path: String,
    pub colors: Option<(u32, u32)>,
    pub pattern: Option<Pattern>,
    /// How far out of focus and how much dimmed, in hundredths.
    pub blur: u8,
    pub dim: u8,
}

/// Whether what is behind the Start Page changed.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Behind {
    Same,
    /// Only the glass did, there.
    Parts(Vec<RectF>),
    New,
    /// It is still being made.
    NotYet,
}

/// How the Start Page's middle was brought up to date: how far it is moved from where it is kept,
/// where on it something changed, and whether all of it was drawn.
pub(super) struct Kept {
    pub by: (f32, f32),
    pub parts: Vec<RectF>,
    pub anew: bool,
}

impl SonariApp {
    /// Asks a shortcut's address and name, to add it to Favorites.
    pub(super) fn ask_shortcut(&mut self, window: &mut MakoAppWindow) {
        let Some(tab) = self.tabs.active_id() else {
            return;
        };
        let ask = Ask {
            request: 0,
            tab,
            url: String::new(),
            origin: String::new(),
            kind: AskKind::Shortcut,
            message: String::new(),
        };
        self.ask(window, ask);
    }

    /// Asks a search engine's address and name, to add it and search with it, or to change the one
    /// listed `n`th.
    pub(super) fn ask_engine(&mut self, window: &mut MakoAppWindow, n: Option<usize>) {
        let Some(tab) = self.tabs.active_id() else {
            return;
        };
        let ask = Ask {
            request: 0,
            tab,
            url: String::new(),
            origin: String::new(),
            kind: AskKind::Engine(n.and_then(|n| self.settings().custom_engines.get(n).cloned())),
            message: String::new(),
        };
        self.ask(window, ask);
    }

    /// The engine asked for is added and searched with from now on; the one there `was` is changed
    /// where it is.
    pub(super) fn add_engine(&mut self, window: &mut MakoAppWindow, was: Option<&shell_core::sonari::settings::CustomEngine>, name: &str, address: &str) {
        let Some(engine) = shell_core::sonari::settings::CustomEngine::new(name, address) else {
            return;
        };
        let set = &mut self.prefs.settings;
        match was.and_then(|was| set.custom_engines.iter().position(|known| known == was)) {
            Some(n) => set.custom_engines[n] = engine,
            None => {
                set.custom_engines.push(engine);
                set.custom_engine = Some(set.custom_engines.len() - 1);
            }
        }
        self.settings_changed(window);
        self.damage.mark(super::Damage::Full);
    }

    /// The shortcut asked for goes into Favorites, which the Start Page shows first.
    pub(super) fn add_shortcut(&mut self, name: &str, address: &str) {
        let Some(url) = self.settings().resolve_typed(address.trim()) else {
            return;
        };
        let title = match name.trim() {
            "" => display_address(&url),
            name => name.to_string(),
        };
        let place = Place { folder: self.start_folder(), at: usize::MAX };
        if !self.library.is_favorite(&url) && self.library.add_favorite(Bookmark::page(&title, &url), place).is_some() {
            self.touch_library();
        }
        self.relayout();
        self.damage.mark(super::Damage::Full);
    }

    pub(super) fn set_start_background(&mut self, window: &mut MakoAppWindow, background: StartBackground) {
        self.prefs.settings.start_background = background;
        self.start_changed(window);
    }

    /// The Start Page's settings changed: its picture is made again.
    pub(super) fn start_changed(&mut self, window: &mut MakoAppWindow) {
        self.forget_source();
        self.settings_changed(window);
        self.damage.mark(super::Damage::Full);
    }

    /// Where the picture behind the page comes from is looked at again; the one there stays until
    /// another takes its place.
    pub(super) fn forget_source(&mut self) {
        if let Some((key, _)) = &mut self.start_backdrop {
            key.cover.source.background = None;
        }
    }

    /// The picture chosen for behind the Start Page.
    pub(super) fn start_picture_chosen(&mut self, window: &mut MakoAppWindow, path: &str) {
        self.prefs.settings.start_picture = path.to_string();
        self.set_start_background(window, StartBackground::Picture);
    }

    /// What is behind the page in front: what that page says, else the profile's own colour, else
    /// what Settings does.
    pub(super) fn background_now(&self) -> Background {
        if let Some((tint, symbol)) = self.profile_page() {
            let (dark, scale) = (self.dark(), (self.scale * 100.0).round() as u32);
            let colour = page_colour(tint, dark) & 0xFF_FFFF;
            let pattern = Pattern { symbol, dark: tint == Tint::None && !dark, scale };
            return Background { from: StartBackground::Plain, path: String::new(), colors: Some((colour, colour)), pattern: Some(pattern), blur: 0, dim: 0 };
        }
        let set = self.settings();
        let page = self.board();
        let own = page.and_then(|p| p.background.as_ref());
        let (from, path, colors) = match own {
            Some(PageBackground::Wallpaper) => (StartBackground::Wallpaper, String::new(), None),
            Some(PageBackground::Space) => (StartBackground::Space, String::new(), None),
            Some(PageBackground::Picture { path }) => (StartBackground::Picture, path.clone(), None),
            Some(PageBackground::Plain) => (StartBackground::Plain, String::new(), None),
            Some(PageBackground::Colors { top, bottom }) => (StartBackground::Plain, String::new(), Some((*top, *bottom))),
            None => (set.start_background, set.start_picture.clone(), None),
        };
        // Softly out of focus, as Safari's background picture behind the Start Page; sharp, it is
        // only veiled enough for what is over it to read.
        let (blur, dim) = match (set.start_soft, self.dark()) {
            (true, true) => (SOFT, if self.settings().deeper_dark { 70 } else { 50 }),
            (true, false) => (SOFT, 40),
            (false, true) => (0, if self.settings().deeper_dark { 52 } else { 31 }),
            (false, false) => (0, 22),
        };
        Background {
            from,
            path,
            colors,
            pattern: None,
            blur: page.and_then(|p| p.blur).unwrap_or(blur),
            // Colours were chosen to be seen.
            dim: page.and_then(|p| p.dim).unwrap_or(if colors.is_some() { 0 } else { dim }),
        }
    }

    /// Where the picture behind the Start Page comes from now. The space picture is looked for
    /// when the kept one is old and the page is `shown`.
    pub(super) fn source_key(&mut self, behind: &Background, width: u32, height: u32, shown: bool) -> SourceKey {
        let (background, picture) = (behind.from, behind.path.clone());
        match background {
            // Soft, a small picture is enough: it is blurred anyway.
            StartBackground::Wallpaper => SourceKey {
                background: Some(background),
                path: String::new(),
                stamp: if behind.blur >= SOFT { 0 } else { i64::from(width) << 32 | i64::from(height) },
                ..SourceKey::default()
            },
            StartBackground::Space => {
                let now = now_secs();
                let kept = self.space.kept();
                if shown && kept.as_ref().is_none_or(|p| !p.is_fresh(now)) && !self.private {
                    self.space.fetch(now);
                }
                let key = SourceKey {
                    background: Some(background),
                    path: kept.as_ref().map(|p| p.path.to_string_lossy().into_owned()).unwrap_or_default(),
                    stamp: kept.as_ref().map_or(0, |p| p.fetched),
                    ..SourceKey::default()
                };
                self.space_picture = kept;
                key
            }
            StartBackground::Picture => SourceKey {
                background: Some(background),
                stamp: std::fs::metadata(&picture)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs() as i64),
                path: picture,
                ..SourceKey::default()
            },
            StartBackground::Plain => {
                SourceKey { background: Some(background), colors: behind.colors, pattern: behind.pattern, ..SourceKey::default() }
            }
        }
    }

    /// The space picture came (or there was none to get): the Start Page shows it.
    pub(super) fn space_arrived(&mut self) {
        if let Some(got) = self.space.take() {
            if got.is_some() {
                self.forget_source();
            }
            if self.surface() == Surface::Start {
                self.damage.mark(super::Damage::Full);
            }
        }
    }

    /// The Start Page's background, made on its own thread for the window's size and the theme as
    /// they are, with the glass of a page of `area` laid out as `geom`. With the page `shown` the
    /// first is waited for; one that takes the place of another comes when it is there, the one
    /// before being shown until then.
    pub(super) fn refresh_start_backdrop(&mut self, area: RectF, geom: &StartGeom, data: &StartData, shown: bool) -> Behind {
        let whole = self.start_whole();
        let (width, height) = (whole.width as u32, whole.height as u32);
        let page = (area.width as u32, area.height as u32);
        if width == 0 || height == 0 || page.0 == 0 || page.1 == 0 {
            return Behind::Same;
        }
        let dark = self.dark();
        let glass = Glass { pieces: geom.pieces(data), scale: self.scale, look: self.appearance };
        let behind = self.background_now();
        // The one there is, while nothing it is made from changed: a file is not looked at each
        // time a widget moves.
        let source = match &self.start_backdrop {
            Some((had, _)) if had.cover.source.is_of(&behind) && (had.cover.width, had.cover.height) == (width, height) => had.cover.source.clone(),
            _ => self.source_key(&behind, width, height, shown),
        };
        let cover = CoverKey { source, width, height, page, dark, deeper: self.settings().deeper_dark, blur: behind.blur, dim: behind.dim };
        let key = BackdropKey { cover, glass };
        // What was asked for and came: the one with the glass, or on another picture.
        let came = self.start_wanted.as_ref() == Some(&key);
        if came
            && let Some(Some(made)) = self.backdrops.take(&key, false)
        {
            return self.put_backdrop(key, made);
        }
        let mut wait = shown;
        if let Some((had, made)) = &mut self.start_backdrop {
            let same = had.cover == key.cover;
            if same && had.glass == key.glass {
                // One made before the glass was ready gives way to the one with it.
                if !made.glassy {
                    self.start_wanted = Some(key);
                }
                return Behind::Same;
            }
            if !same {
                self.backdrops.ask(&key);
                self.start_wanted = Some(key.clone());
            }
            // Of the same size and theme, the one before does until then.
            let does = had.cover.page == key.cover.page && had.cover.dark == dark;
            if does && !made.glassy {
                had.glass = key.glass.clone();
                if same {
                    self.backdrops.ask(&key);
                    self.start_wanted = Some(key);
                }
                return Behind::Same;
            }
            if does
                && let Some(parts) = self.backdrops.redraw(&mut made.picture, &had.cover, &had.glass, &key.glass)
            {
                had.glass = key.glass;
                return Behind::Parts(parts);
            }
            wait &= same || !does;
        }
        self.backdrops.ask(&key);
        match self.backdrops.take(&key, wait) {
            Some(Some(made)) => self.put_backdrop(key, made),
            // Not known yet: the wallpaper is still read.
            Some(None) => Behind::Same,
            None => {
                self.start_wanted = Some(key);
                Behind::NotYet
            }
        }
    }

    fn put_backdrop(&mut self, key: BackdropKey, made: super::start_backdrop::Backdrop) -> Behind {
        // One without the glass is followed by one with it.
        self.start_wanted = (!made.glassy).then(|| key.clone());
        self.start_backdrop = Some((key, made));
        self.start_pictures += 1;
        Behind::New
    }

    /// All the Start Page's middle is drawn from now besides what it shows, on a page of `area`.
    pub(super) fn shot_key(&self, area: RectF) -> ShotKey {
        ShotKey {
            width: area.width,
            height: area.height,
            scale: self.scale,
            scroll: self.start_scroll,
            dark: self.dark(),
            deeper: self.settings().deeper_dark,
            look: self.appearance,
            lang: self.lang,
            picture: self.start_pictures,
            icons: self.icons_seen,
        }
    }

    /// Has the Start Page's middle kept as it is to be, showing `data` laid out as `geom`: drawn
    /// where something changed, or, not `shown`, only got ready to be drawn.
    pub(super) fn keep_shot(&mut self, data: &StartData, geom: &StartGeom, shown: bool) -> Option<Kept> {
        let (area, there, by) = drawn_on(self.start_whole(), self.layout.page, geom, data, self.start_scroll, self.scale)?;
        let mut parts = match self.refresh_start_backdrop(area, &there, data, shown) {
            Behind::Parts(parts) => parts,
            Behind::NotYet if !shown => return None,
            _ => Vec::new(),
        };
        parts.extend(self.read_inks(&there, data));
        let key = self.shot_key(area);
        let mut shot = match self.start_shot.take() {
            Some(mut shot) if shot.key == key => {
                parts.extend(shot.take(data, there));
                shot
            }
            before => {
                parts.clear();
                StartShot::new(key, data.clone(), there, before)
            }
        };
        let parts = super::widgets::joined(parts);
        let anew = !shot.is_whole();
        if !parts.is_empty() || (anew && shown) {
            // What is not drawn yet will be with the rest.
            let drawn = RectF::new(0.0, 0.0, area.width, shot.drawn as f32);
            let strings = self.strings();
            let (palette, credit) = (self.palette(), self.space_credit());
            let mut painter = Painter {
                scene: &mut self.scene,
                picture: self.start_backdrop.as_ref().map(|b| &b.1.picture),
                look: PageLook {
                    strings,
                    palette: &palette,
                    scale: self.scale,
                    icons: &self.site_icons,
                    pictures: self.live.pictures(),
                    cover: self.live.cover(),
                    credit: credit.as_deref(),
                    glassy: self.start_backdrop.as_ref().is_some_and(|b| b.1.glassy),
                    inks: Some(&self.start_inks),
                },
                credit: 0.0,
            };
            for &part in parts.iter().filter(|p| p.y < drawn.height) {
                painter.draw_part(&mut shot, RectF { height: part.height.min(drawn.height - part.y), ..part });
            }
            if shown {
                painter.draw_rows(&mut shot, usize::MAX);
            }
        }
        self.start_shot = Some(shot);
        Some(Kept { by, parts, anew })
    }

    /// Looks at what is behind each widget for the words on it to be read: where they change, in
    /// the pixels of the picture.
    fn read_inks(&mut self, there: &StartGeom, data: &StartData) -> Vec<RectF> {
        let dark = self.dark();
        // On a profile's colour the words are white where Safari's are, whatever the theme.
        let (dark, edge) = match self.profile_page() {
            Some((tint, _)) if tint != Tint::None => (tint.is_deep(), if tint.is_deep() { 0.47 } else { LIGHT_EDGE }),
            _ => (dark, if dark { DARK_EDGE } else { LIGHT_EDGE }),
        };
        let mut inks = HashMap::with_capacity(data.items.len());
        let mut changed = Vec::new();
        if let Some((_, made)) = self.start_backdrop.as_ref().filter(|(_, made)| made.glassy) {
            let rects: Vec<_> = there.panels.iter().map(|p| (p.rect, self.start_inks.get(&p.id).map(|u| u.light))).collect();
            let unders = super::widgets::draw::unders(&made.picture, &rects, dark, edge);
            for ((panel, item), now) in there.panels.iter().zip(&data.items).zip(unders) {
                let were = self.start_inks.get(&item.id);
                if were.is_none_or(|were| were.light != now.light || (item.kind == Kind::Date && were.level != now.level)) {
                    changed.push(panel.rect);
                }
                inks.insert(item.id, now);
            }
        }
        self.start_inks = inks;
        changed
    }

    /// The widgets show what they do now: where the window has to be drawn for it, in pixels.
    /// `None` when all of it does.
    pub(super) fn renew_widgets(&mut self) -> Option<Vec<RectF>> {
        self.widgets_due = false;
        let (mut data, was) = self.surfaces.start.take()?;
        let arranging = self.editing.is_some();
        if arranging {
            self.rearrange(&mut data);
        } else {
            self.refresh_views(&mut data);
        }
        let geom = self.start_geom(&data);
        let kept = self.keep_shot(&data, &geom, true);
        let page = self.layout.page;
        let mut parts: Option<Vec<RectF>> = kept.filter(|k| !k.anew).map(|k| {
            let moved = |r: &RectF| RectF::new(r.x + k.by.0, r.y + k.by.1, r.width, r.height);
            k.parts.iter().map(moved).filter_map(|r| super::widgets::meet(r, page)).collect()
        });
        if arranging {
            let (now, s) = (self.overlay(&data, &geom), self.scale);
            if let (Some(editing), Some(parts)) = (&self.editing, &mut parts) {
                parts.extend(super::widgets::over::changed(&editing.shown, &now, s).into_iter().filter_map(|r| super::widgets::meet(r, page)));
            }
            if let Some(editing) = &mut self.editing {
                editing.shown = now;
            }
        }
        let same = (arranging || was.height == geom.height) && was.dots == geom.dots && was.credit == geom.credit;
        self.surfaces.start = Some((data, geom));
        parts.filter(|_| same).map(super::widgets::joined)
    }

    /// The words of the Space picture's credit, when that is behind.
    pub(super) fn space_credit(&self) -> Option<String> {
        let t = self.strings();
        self.space_behind().then(|| match &self.space_picture {
            Some(p) if p.credit.is_empty() => fill(t.start_space_credit, &[&p.title]),
            Some(p) => fill(t.start_space_credit_by, &[&p.title, &p.credit]),
            None => t.start_space_loading.to_string(),
        })
    }

    /// Reads the icons kept for the sites of `data`.
    pub(super) fn seek_start_icons(&mut self, data: &StartData) {
        let own = data.items.iter().flat_map(|item| match &item.view {
            View::Tiles { entries, .. } | View::Rows { entries, .. } => entries.as_slice(),
            View::Shortcut(Some(entry)) => std::slice::from_ref(entry),
            _ => &[],
        });
        for entry in data.favorites.iter().chain(&data.frequent).chain(&data.reading).chain(&data.closed).chain(own) {
            self.seek_icon(&entry.url);
            for (url, _) in entry.folder.iter().flatten() {
                self.seek_icon(url);
            }
        }
    }

    /// Draws the Start Page ahead while another page is in front and nothing moves, a few rows at
    /// a time: shown, it only has to be copied. Nothing is asked of outside services for it.
    pub(super) fn prepare_start(&mut self, window: &MakoAppWindow) {
        // A private window has none.
        if self.private || self.surface() != Surface::Web || self.closing || window.is_minimized() || self.needs_animation() {
            return;
        }
        if self.opens_with(true) != NewPage::StartPage && self.start_shot.is_none() {
            return;
        }
        if self.start_due {
            let data = self.start_data();
            self.seek_start_icons(&data);
            let geom = self.start_geom(&data);
            if self.keep_shot(&data, &geom, false).is_none() {
                return;
            }
            self.start_due = false;
        }
        let Some(mut shot) = self.start_shot.take_if(|shot| !shot.is_whole()) else {
            return;
        };
        let began = std::time::Instant::now();
        let (palette, strings) = (self.palette(), self.strings());
        let mut painter = Painter {
            scene: &mut self.scene,
            picture: self.start_backdrop.as_ref().map(|b| &b.1.picture),
            look: PageLook {
                strings,
                palette: &palette,
                scale: self.scale,
                icons: &self.site_icons,
                pictures: self.live.pictures(),
                cover: self.live.cover(),
                credit: None,
                glassy: self.start_backdrop.as_ref().is_some_and(|b| b.1.glassy),
                inks: Some(&self.start_inks),
            },
            credit: 0.0,
        };
        while painter.draw_rows(&mut shot, ROWS_AT_ONCE) && began.elapsed() < AHEAD_FOR {}
        let more = !shot.is_whole();
        self.start_shot = Some(shot);
        if more {
            window.wake_handle().wake();
        }
    }

    /// A measure came: its row is drawn again, and the frames drawn since are counted.
    pub(super) fn monitor_arrived(&mut self) {
        let Some(stats) = self.monitor.take() else {
            return;
        };
        let elapsed = self.frames_since.elapsed().as_secs_f32().max(0.001);
        self.frame_rate = self.frames_drawn as f32 / elapsed;
        self.frames_drawn = 0;
        self.frames_since = std::time::Instant::now();
        self.monitor_stats = Some(stats);
        if self.surface() == Surface::Start {
            self.mark_widgets();
        }
    }
}

impl SourceKey {
    /// Whether it is where `behind` says its picture comes from.
    fn is_of(&self, behind: &Background) -> bool {
        self.background == Some(behind.from)
            && self.colors == behind.colors
            && self.pattern == behind.pattern
            && match behind.from {
                StartBackground::Picture => self.path == behind.path,
                // Out of focus, it is made from a small one.
                StartBackground::Wallpaper => (self.stamp == 0) == (behind.blur >= SOFT),
                _ => true,
            }
    }
}
