//! The picture behind the Start Page with the glass of its widgets on it, made on a thread of its
//! own: decoded, cut to the window, softened and seen through the glass, it takes longer than a
//! frame has, and is made before the page is asked for. A widget that moves is then drawn again
//! where it was and where it is, on the window's own thread, which takes a millisecond or two.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use mako_ui::canvas::Canvas;
use mako_ui::geom::RectF;
use shell_core::sonari::settings::StartBackground;
use shell_core::sonari::start::{Material, WidgetLook};
use shell_core::theme::DockThemeMode;
use shell_core::{Appearance, DockTheme, IconBitmap, ScreenRect};

use super::profile_marks;
use super::start_work::{Pattern, SourceKey};
use crate::app_kit::wallpaper::WallpaperProbe;
use crate::app_window::AppWakeHandle;
use crate::glass_menu::gpu::GlassTile;
use crate::glass_plate::{GlassPlate, PlateLook};

/// The largest the picture is decoded, on a side.
const MOST_SIDE: u32 = 3840;
/// How long the decoded picture is kept for another size of the window, and the glass's pictures
/// once the page is no longer shown.
const SOURCE_KEPT: Duration = Duration::from_secs(10);
/// How long until the glass is made again, when it could not be drawn with after that either.
const GLASS_AGAIN: Duration = Duration::from_secs(20);

/// All the page's background is made from, without the glass on it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct CoverKey {
    pub source: SourceKey,
    /// How large the picture is made: the page at its largest.
    pub width: u32,
    pub height: u32,
    /// The page it is put on, in its middle across and from its top.
    pub page: (u32, u32),
    pub dark: bool,
    /// It is the darker dark look.
    pub deeper: bool,
    /// How far out of focus it is and how much it is dimmed, in hundredths.
    pub blur: u8,
    pub dim: u8,
}

/// A piece of glass on the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Piece {
    pub rect: RectF,
    /// Its corners' radius, in pixels.
    pub radius: f32,
    pub look: WidgetLook,
    /// Over those before it, which are seen through it.
    pub over: bool,
}

/// The glass on the page.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Glass {
    pub pieces: Vec<Piece>,
    pub scale: f32,
    pub look: Appearance,
}

/// All the backdrop is made from: with the same it would be the same again.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct BackdropKey {
    pub cover: CoverKey,
    pub glass: Glass,
}

/// The page's background as it was made.
pub(super) struct Backdrop {
    pub picture: IconBitmap,
    /// The pieces are drawn on it: the page has no panels of its own to draw.
    pub glassy: bool,
}

/// What came of a key: `None` when its picture is not known yet (the wallpaper is still read).
type Made = (BackdropKey, Option<Backdrop>);

#[derive(Default)]
struct State {
    wanted: Option<BackdropKey>,
    /// What the thread is making now.
    making: Option<BackdropKey>,
    made: Option<Made>,
    /// The page is shown: its widgets may move, so what is behind them is kept at hand.
    shown: bool,
    /// What is to be put behind the glass again, let go of while the page was not shown.
    warm: Option<CoverKey>,
    /// The glass is ready: what was made without it is made again.
    ready: bool,
    closed: bool,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
    /// What draws the glass, once it is ready, and what it has behind it.
    studio: Mutex<Studio>,
}

#[derive(Default)]
struct Studio {
    plate: Option<GlassPlate>,
    behind: Option<CoverKey>,
}

pub(super) struct Maker {
    shared: Arc<Shared>,
    started: bool,
    wallpaper: WallpaperProbe,
    wake: AppWakeHandle,
}

impl Maker {
    /// The glass is got ready right away, on yet another thread: the display's driver may want a
    /// second for it the first time, and the page does not wait for that.
    pub(super) fn new(wallpaper: WallpaperProbe, wake: AppWakeHandle) -> Self {
        let shared: Arc<Shared> = Arc::default();
        let theirs = shared.clone();
        let _ = std::thread::Builder::new().name("sonari-glass".into()).spawn(move || {
            let mut plate = GlassPlate::new();
            if let Some(plate) = &mut plate {
                warm_up(plate);
            }
            let ready = plate.is_some();
            theirs.studio().plate = plate;
            theirs.lock().ready = ready;
            theirs.changed.notify_all();
        });
        Self { shared, started: false, wallpaper, wake }
    }

    fn start(&mut self) {
        if !self.started {
            let (shared, wallpaper, wake) = (self.shared.clone(), self.wallpaper.clone(), self.wake);
            self.started = std::thread::Builder::new()
                .name("sonari-backdrop".into())
                .spawn(move || work(&shared, |source, key| source_of(&wallpaper, source, key), || wake.wake()))
                .is_ok();
        }
    }

    /// Has the backdrop of `key` made, unless it is already; the window is woken when it is there.
    pub(super) fn ask(&mut self, key: &BackdropKey) {
        self.start();
        self.shared.ask(key);
    }

    /// Whether that of `key` is there to be taken.
    pub(super) fn has(&self, key: &BackdropKey) -> bool {
        self.shared.lock().made.as_ref().is_some_and(|(k, _)| k == key)
    }

    /// The backdrop of `key`, each time it is made (without its glass, then with it); with `wait`,
    /// as soon as it is.
    pub(super) fn take(&self, key: &BackdropKey, wait: bool) -> Option<Option<Backdrop>> {
        self.shared.take(key, wait && self.started)
    }

    /// The page is shown, on `cover`, or not any more: what its glass is drawn with is kept at
    /// hand while it is, and let go of a while after.
    pub(super) fn set_shown(&mut self, cover: Option<&CoverKey>) {
        let mut state = self.shared.lock();
        if state.shown == cover.is_some() {
            return;
        }
        state.shown = cover.is_some();
        state.warm = cover.cloned();
        drop(state);
        self.shared.changed.notify_all();
        if cover.is_some() {
            self.start();
        }
    }

    /// Makes `picture`, a page with the glass `was` on it, have `now`: only where they differ is
    /// drawn again, which is told. `None` when what is behind is not at hand.
    pub(super) fn redraw(&self, picture: &mut IconBitmap, cover: &CoverKey, was: &Glass, now: &Glass) -> Option<Vec<RectF>> {
        let mut studio = self.shared.studio();
        if studio.behind.as_ref() != Some(cover) || (was.scale, was.look) != (now.scale, now.look) {
            return None;
        }
        let parts = apart(&was.pieces, &now.pieces, now.scale);
        let plate = studio.plate.as_mut()?;
        let rects: Vec<ScreenRect> = parts.iter().map(|r| whole_pixels(*r)).collect();
        if plate.draw(&mut picture.bgra_premul, &groups(now, cover.dark), &rects).is_err() {
            // The display is gone: all is made again, with another.
            studio.behind = None;
            return None;
        }
        Some(parts)
    }
}

/// Draws a little piece nobody sees: the display's driver makes what it draws with the first time
/// it is asked to, not when it is told of it.
fn warm_up(plate: &mut GlassPlate) {
    const SIDE: usize = 96;
    let mut page = vec![0xFF80_8080; SIDE * SIDE];
    let piece = Piece { rect: RectF::new(16.0, 16.0, 64.0, 64.0), radius: 16.0, look: WidgetLook::default(), over: false };
    let glass = Glass { pieces: vec![piece], scale: 1.0, look: Appearance::default() };
    if plate.put_behind(&page.clone(), SIDE).is_ok() {
        let _ = plate.draw(&mut page, &groups(&glass, true), &[ScreenRect::new(0, 0, SIDE as i32, SIDE as i32)]);
    }
    plate.rest();
}

impl Drop for Maker {
    fn drop(&mut self) {
        self.shared.lock().closed = true;
        self.shared.changed.notify_all();
    }
}

fn whole_pixels(r: RectF) -> ScreenRect {
    let (x, y) = (r.x.floor() as i32, r.y.floor() as i32);
    ScreenRect::new(x, y, r.right().ceil() as i32 - x, r.bottom().ceil() as i32 - y)
}

/// Where a page with the pieces `was` is not one with `now`, each part once.
fn apart(was: &[Piece], now: &[Piece], scale: f32) -> Vec<RectF> {
    let mut parts: Vec<RectF> = Vec::new();
    let differ = was.iter().filter(|p| !now.contains(p)).chain(now.iter().filter(|p| !was.contains(p)));
    for piece in differ.filter(|p| p.look.material() != Material::Bare) {
        let by = GlassPlate::REACH * scale;
        let r = piece.rect;
        let mut part = RectF::new(r.x - by, r.y - by, r.width + by * 2.0, r.height + by * 2.0);
        // Those that touch are drawn as one.
        while let Some(n) = parts.iter().position(|p| p.x < part.right() && part.x < p.right() && p.y < part.bottom() && part.y < p.bottom()) {
            part = both(parts.swap_remove(n), part);
        }
        parts.push(part);
    }
    parts
}

/// The pieces as the plate draws them: those of a look together.
pub(super) fn groups(glass: &Glass, dark: bool) -> Vec<(PlateLook, Vec<GlassTile>)> {
    let mode = if dark { DockThemeMode::Dark } else { DockThemeMode::Light };
    // The words on it follow the window's theme, and so does the glass.
    let theme = DockTheme::from_appearance(glass.look, dark).with_mode(mode);
    let mut groups: Vec<(PlateLook, Vec<GlassTile>)> = Vec::new();
    for piece in &glass.pieces {
        let Some(look) = plate_look(piece.look, &theme, glass.scale) else {
            continue;
        };
        let r = piece.rect;
        let tile = GlassTile { center: [r.center_x(), r.center_y()], half_size: [r.width * 0.5, r.height * 0.5], radius: piece.radius, lift: 0.0 };
        match groups.iter_mut().find(|(l, _)| !piece.over && *l == look) {
            Some((_, tiles)) => tiles.push(tile),
            None => groups.push((look, vec![tile])),
        }
    }
    groups
}

/// How a widget of `look` is drawn; `None` for one without a panel.
fn plate_look(look: WidgetLook, theme: &DockTheme, scale: f32) -> Option<PlateLook> {
    let dark = theme.mode.is_dark();
    let part = |shift: u32| look.tint.map_or(0.0, |c| ((c >> shift) & 0xFF) as f32 / 255.0);
    let tint = |much: f32| if look.tint.is_some() { [part(16), part(8), part(0), much] } else { [0.0; 4] };
    // A coat of no colour of its own, or of a light one, is as those of macOS 27's widgets: even, and
    // white where the theme is light. A deep colour is lit as a cover's is.
    let even = if look.tint.is_some() { paleness(tint(1.0)) } else { 1.0 };
    let (theme, dye, even, blur) = match look.material() {
        Material::Glass => (theme.clone(), tint(0.30), 0.0, None),
        Material::Clear => (theme.clone().with_tint_level(Some(0.0)), tint(0.16), 0.0, None),
        Material::Tinted => {
            let own = if dark { [0.11, 0.11, 0.12, 0.62] } else { [0.913, 0.913, 0.913, 0.552] };
            (theme.clone(), if look.tint.is_some() { tint(0.62) } else { own }, even, (even > 0.5).then_some(FROST))
        }
        Material::Solid => {
            let own = if dark { [0.11, 0.11, 0.12, 1.0] } else { [1.0; 4] };
            (theme.clone(), if look.tint.is_some() { tint(1.0) } else { own }, even, None)
        }
        Material::Bare => return None,
    };
    Some(PlateLook { theme, scale, depth: look.depth(), blur, dye, even })
}

/// How far macOS 27's frosted glass blurs what is behind it, in DIPs (a deviation).
const FROST: f32 = 12.0;

/// How far `dye` is a light colour, which has no room to be lit in: its top would be all white and
/// its foot a grey patch in a white frame.
fn paleness([r, g, b, _]: [f32; 4]) -> f32 {
    let light = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let t = ((light - 0.45) / 0.40).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn studio(&self) -> MutexGuard<'_, Studio> {
        self.studio.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ask(&self, key: &BackdropKey) {
        let mut state = self.lock();
        let there = state.made.as_ref().is_some_and(|(k, _)| k == key);
        let coming = match &state.wanted {
            Some(wanted) => wanted == key,
            None => state.making.as_ref() == Some(key),
        };
        if !there && !coming {
            state.wanted = Some(key.clone());
            self.changed.notify_all();
        }
    }

    fn take(&self, key: &BackdropKey, wait: bool) -> Option<Option<Backdrop>> {
        let mut state = self.lock();
        loop {
            if state.made.as_ref().is_some_and(|(k, _)| k == key) {
                return state.made.take().map(|(_, picture)| picture);
            }
            let coming = state.wanted.as_ref() == Some(key) || state.making.as_ref() == Some(key);
            if !wait || !coming {
                return None;
            }
            state = self.changed.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// What the thread has to do next.
enum Task {
    Make(Box<BackdropKey>),
    /// Puts what is behind the glass there again.
    Warm(CoverKey),
}

/// Makes the last backdrop asked for, asleep in between. One made before the glass was ready is
/// made again once it is.
fn work(shared: &Shared, source_of: impl Fn(Option<Source>, &CoverKey) -> Option<Source>, tell: impl Fn()) {
    let mut source: Option<Source> = None;
    let mut kept: Option<(CoverKey, IconBitmap)> = None;
    let mut bare: Option<BackdropKey> = None;
    // The glass has pictures as large as the page.
    let mut laden = false;
    let mut remade: Option<Instant> = None;
    loop {
        let task = {
            let mut state = shared.lock();
            loop {
                if state.closed {
                    return;
                }
                if let Some(key) = state.wanted.take() {
                    state.making = Some(key.clone());
                    break Task::Make(Box::new(key));
                }
                if state.ready
                    && let Some(key) = bare.take()
                {
                    break Task::Make(Box::new(key));
                }
                if state.ready
                    && let Some(cover) = state.warm.take()
                {
                    break Task::Warm(cover);
                }
                let shown = state.shown;
                state = if source.is_some() || kept.is_some() || (laden && !shown) {
                    let (state, slept) = shared.changed.wait_timeout(state, SOURCE_KEPT).unwrap_or_else(PoisonError::into_inner);
                    if slept.timed_out() {
                        (source, kept) = (None, None);
                        if !state.shown && laden {
                            drop(state);
                            let mut studio = shared.studio();
                            studio.behind = None;
                            if let Some(plate) = &mut studio.plate {
                                plate.rest();
                            }
                            laden = false;
                            drop(studio);
                            shared.lock()
                        } else {
                            state
                        }
                    } else {
                        state
                    }
                } else {
                    shared.changed.wait(state).unwrap_or_else(PoisonError::into_inner)
                };
            }
        };
        let cover_key = match &task {
            Task::Make(key) => &key.cover,
            Task::Warm(cover) => cover,
        };
        if matches!(task, Task::Warm(_)) && shared.studio().behind.as_ref() == Some(cover_key) {
            continue;
        }
        if kept.as_ref().is_none_or(|(k, _)| k != cover_key) {
            source = source_of(source.take(), cover_key);
            kept = source.as_ref().map(|s| (cover_key.clone(), on_page(&cover(&s.picture, cover_key), cover_key)));
        }
        let glass = match &task {
            Task::Make(key) => Some(&key.glass),
            Task::Warm(_) => None,
        };
        let made = kept.as_ref().map(|(_, page)| {
            let mut studio = shared.studio();
            let made = seen_through(page, cover_key, glass, &mut studio);
            // The display it was drawn with went (its driver was changed, or began again): another
            // is made. Not each time, or a page that cannot have glass would have it made over and over.
            let had = studio.plate.is_some() || remade.is_some();
            if made.glassy || !had || remade.is_some_and(|at| at.elapsed() < GLASS_AGAIN) {
                return made;
            }
            remade = Some(Instant::now());
            (studio.plate, studio.behind) = (GlassPlate::new(), None);
            seen_through(page, cover_key, glass, &mut studio)
        });
        laden |= made.as_ref().is_some_and(|m| m.glassy);
        let Task::Make(key) = task else {
            continue;
        };
        let key = *key;
        bare = made.as_ref().is_some_and(|m| !m.glassy).then(|| key.clone());
        let there = made.is_some();
        let mut state = shared.lock();
        // Drawn without glass though that is ready: it cannot be had for this page.
        if state.ready {
            bare = None;
        }
        state.making = None;
        state.made = Some((key, made));
        drop(state);
        shared.changed.notify_all();
        // One not known yet is asked for again when the wallpaper comes, which wakes the window.
        if there {
            tell();
        }
    }
}

/// The rectangle round the two.
pub(super) fn both(a: RectF, b: RectF) -> RectF {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    RectF::new(x, y, a.right().max(b.right()) - x, a.bottom().max(b.bottom()) - y)
}

/// `picture` on the page of `key`.
fn on_page(picture: &IconBitmap, key: &CoverKey) -> IconBitmap {
    let (w, h) = key.page;
    let mut pixels = vec![0u32; w as usize * h as usize];
    let area = RectF::new(0.0, 0.0, w as f32, h as f32);
    let mut canvas = Canvas::new(&mut pixels, w as usize, h as usize);
    match key.source.colors {
        Some((top, bottom)) => {
            canvas.fill_rounded_gradient(area, 0.0, 0xFF00_0000 | top, 0xFF00_0000 | bottom);
            canvas.fill_rect(area, veil(key));
            if let Some(pattern) = key.source.pattern {
                strew(&mut canvas, (w as f32, h as f32), pattern);
            }
        }
        None => super::start_slide::backdrop(&mut canvas, area, Some(picture), key.dark),
    }
    IconBitmap::new(w, h, pixels)
}

/// How far apart the symbols on a profile's page are, across and down, how far from its top the
/// first of them, and how tall. Safari's, measured.
const APART: (f32, f32) = (120.0, 80.0);
const FIRST_AT: f32 = 30.0;
const TALL: f32 = 40.0;

/// The symbol of a profile all over a page of that size: every other row is moved by half, and one
/// is fainter than the next. A symbol is in the page's middle, where it stays as it grows wider.
fn strew(canvas: &mut Canvas<'_>, (w, h): (f32, f32), pattern: Pattern) {
    let s = pattern.scale as f32 / 100.0;
    let mark = profile_marks::drawn(pattern.symbol, TALL * s / profile_marks::INK);
    let inks = if pattern.dark { [0x0D_000000, 0x05_000000] } else { [0x2E_FFFFFF, 0x16_FFFFFF] };
    let (across, down) = (APART.0 * s, APART.1 * s);
    let half = (w * 0.5 / across).ceil() as i32 + 1;
    for row in 0..=(h / down).ceil() as i32 {
        let shift = if row % 2 == 0 { 0.0 } else { across * 0.5 };
        for n in -half..=half {
            let at = (w * 0.5 + n as f32 * across + shift, FIRST_AT * s + row as f32 * down);
            let faint = (n + row / 2).rem_euclid(2) == 0;
            profile_marks::put(canvas, &mark, at, inks[usize::from(faint)]);
        }
    }
}

/// `page` behind the glass of `studio` when there is one, and `glass` drawn over it.
fn seen_through(page: &IconBitmap, key: &CoverKey, glass: Option<&Glass>, studio: &mut Studio) -> Backdrop {
    let mut picture = page.clone();
    let mut glassy = false;
    if let Some(plate) = &mut studio.plate {
        if studio.behind.as_ref() != Some(key) {
            studio.behind = plate.put_behind(&page.bgra_premul, page.width as usize).is_ok().then(|| key.clone());
        }
        if studio.behind.is_some() {
            glassy = glass.is_none_or(|glass| {
                let parts: Vec<ScreenRect> = apart(&[], &glass.pieces, glass.scale).into_iter().map(whole_pixels).collect();
                plate.draw(&mut picture.bgra_premul, &groups(glass, key.dark), &parts).is_ok()
            });
            if !glassy {
                studio.behind = None;
            }
        }
    }
    Backdrop { picture, glassy }
}

/// A picture decoded, where it came from, and the longest side it was decoded for.
struct Source {
    key: SourceKey,
    most: u32,
    picture: IconBitmap,
}

/// The picture `key` is made from: `kept` when that is it.
fn source_of(wallpaper: &WallpaperProbe, kept: Option<Source>, key: &CoverKey) -> Option<Source> {
    let most = key.width.max(key.height).clamp(320, MOST_SIDE);
    if let Some(kept) = kept.filter(|s| s.key == key.source && s.most == most) {
        return Some(kept);
    }
    let picture = match key.source.background {
        // Soft, a small picture is enough: it is blurred anyway.
        Some(StartBackground::Wallpaper) if key.blur >= SOFT => Some(wallpaper.thumbnail(160, 90)?),
        Some(StartBackground::Wallpaper) => Some(wallpaper.thumbnail(key.width, key.height)?),
        Some(StartBackground::Space | StartBackground::Picture) if !key.source.path.is_empty() => {
            std::fs::read(&key.source.path).ok().and_then(|bytes| super::image::decode_away(&bytes, most))
        }
        _ => None,
    };
    // No picture to be had: the page's own colours.
    let picture = picture.unwrap_or_else(|| IconBitmap::new(1, 1, vec![0]));
    Some(Source { key: key.source.clone(), most, picture })
}

/// How far out of focus the background is when it is soft, as Safari's is behind its Start Page.
pub(super) const SOFT: u8 = 50;

/// What dims the background: the theme's black or white, so much of it.
fn veil(key: &CoverKey) -> u32 {
    let much = (f32::from(key.dim.min(100)) * 2.55).round() as u32;
    much << 24 | if key.dark { 0 } else { 0xFF_FFFF }
}

/// `picture` over the whole of the page, its middle in its middle, out of focus as far as `key`
/// says, under a veil of the theme. A picture of one pixel (there is none) stays that.
fn cover(picture: &IconBitmap, key: &CoverKey) -> IconBitmap {
    if picture.width <= 1 {
        return IconBitmap::new(1, 1, vec![0]);
    }
    let (w, h) = (key.width as usize, key.height as usize);
    let (fw, fh) = (w as f32, h as f32);
    let mut pixels = vec![0u32; w * h];
    let k = (fw / picture.width as f32).max(fh / picture.height as f32);
    let (cw, ch) = (picture.width as f32 * k, picture.height as f32 * k);
    Canvas::new(&mut pixels, w, h).blit_bitmap(picture, RectF::new((fw - cw) * 0.5, (fh - ch) * 0.5, cw, ch), 1.0);
    if key.blur > 0 {
        let radius = (fw.max(fh) / 60.0 * f32::from(key.blur) / f32::from(SOFT)).max(1.0) as usize;
        super::soften(&mut pixels, w, h, radius);
        super::soften(&mut pixels, w, h, radius);
    }
    if key.dim > 0 {
        Canvas::new(&mut pixels, w, h).fill_rect(RectF::new(0.0, 0.0, fw, fh), veil(key));
    }
    IconBitmap::new(key.width, key.height, pixels)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(width: u32) -> BackdropKey {
        let cover = CoverKey { source: SourceKey::default(), width, height: 4, page: (width, 4), dark: true, deeper: false, blur: 0, dim: 0 };
        BackdropKey { cover, glass: Glass { scale: 1.0, ..Glass::default() } }
    }

    #[test]
    fn a_profiles_symbol_is_all_over_its_page() {
        use shell_core::sonari::profiles::Symbol;
        for (scale, s) in [(100, 1.0f32), (150, 1.5)] {
            let (w, h) = ((600.0 * s) as u32, (320.0 * s) as u32);
            let pattern = Pattern { symbol: Symbol::Badge, dark: false, scale };
            let source = SourceKey { background: Some(StartBackground::Plain), colors: Some((0xED_709E, 0xED_709E)), pattern: Some(pattern), ..SourceKey::default() };
            let cover = CoverKey { source, width: w, height: h, page: (w, h), dark: true, deeper: false, blur: 0, dim: 0 };
            let page = on_page(&IconBitmap::new(1, 1, vec![0]), &cover);
            let inked = |cx: f32, cy: f32| {
                let near = |x: f32, y: f32| page.bgra_premul[(y * s) as usize * w as usize + (x * s) as usize];
                (0..400).map(|n| near(cx - 20.0 + (n % 20) as f32 * 2.0, cy - 20.0 + (n / 20) as f32 * 2.0)).max().unwrap()
            };
            // One in the middle, those of the next row between them, and one fainter than the next.
            let (here, beside, below, between) = (inked(300.0, 30.0), inked(420.0, 30.0), inked(360.0, 110.0), inked(360.0, 30.0));
            assert_eq!(between, 0xFF_ED709E);
            assert!(here > between && beside > here && below > between, "{here:X} {beside:X} {below:X}");
        }
    }

    /// A thread that makes a flat picture, slowly enough for more to be asked meanwhile.
    fn maker() -> Arc<Shared> {
        let shared = Arc::new(Shared::default());
        let theirs = shared.clone();
        std::thread::spawn(move || {
            let flat = |_: Option<Source>, key: &CoverKey| {
                std::thread::sleep(Duration::from_millis(20));
                Some(Source { key: key.source.clone(), most: 0, picture: IconBitmap::new(2, 2, vec![0xFF_808080; 4]) })
            };
            work(&theirs, flat, || {});
        });
        shared
    }

    #[test]
    fn waiting_gives_the_backdrop_asked_for_last() {
        let shared = maker();
        for width in [4, 5, 6] {
            shared.ask(&key(width));
        }
        let made = shared.take(&key(6), true).flatten().expect("made");
        assert_eq!((made.picture.width, made.picture.height, made.glassy), (6, 4, false));
        assert!(shared.take(&key(6), true).is_none(), "given once, and nothing is coming: no wait");
        shared.lock().closed = true;
        shared.changed.notify_all();
    }

    #[test]
    fn what_was_not_asked_for_is_not_waited_for() {
        let shared = Shared::default();
        assert!(shared.take(&key(4), true).is_none());
    }

    #[test]
    fn a_picture_not_known_yet_can_be_asked_for_again() {
        let shared = Arc::new(Shared::default());
        let theirs = shared.clone();
        std::thread::spawn(move || work(&theirs, |_, _| None, || {}));
        for _ in 0..2 {
            shared.ask(&key(4));
            assert!(matches!(shared.take(&key(4), true), Some(None)));
        }
        shared.lock().closed = true;
        shared.changed.notify_all();
    }

    #[test]
    fn the_veil_darkens_the_picture_and_no_picture_stays_none() {
        let white = IconBitmap::new(2, 2, vec![0xFF_FFFFFF; 4]);
        let key = CoverKey { dim: 31, ..key(8).cover };
        let made = cover(&white, &key);
        assert_eq!((made.width, made.height), (8, 4));
        assert!(made.bgra_premul.iter().all(|p| p & 0xFF < 0xC0 && p >> 24 == 0xFF));
        assert_eq!(cover(&IconBitmap::new(1, 1, vec![0]), &key).width, 1);
    }

    /// White is macOS 27's, by the numbers. Its widgets in full colour are white to their very edge,
    /// with a close shadow the same all round (from the picture in Apple's Mac User Guide). Its
    /// frosted glass makes black 52% and white 94%, evenly between, blurred by 12 DIPs.
    #[test]
    fn white_is_as_macos_has_it() {
        let (w, h) = (424usize, 244usize);
        let theme = DockTheme::from_appearance(Appearance::default(), false).with_mode(DockThemeMode::Light);
        let mut plate = GlassPlate::new().expect("a plate");
        // The tile is from 40 to 384 across and from 40 to 204 down.
        let mut drawn = |material: Material, behind: &dyn Fn(usize) -> u32| {
            let mut page: Vec<u32> = (0..w * h).map(|n| 0xFF00_0000 | (behind(n % w) * 0x01_0101)).collect();
            plate.put_behind(&page, w).unwrap();
            let look = plate_look(WidgetLook { material: Some(material), ..WidgetLook::default() }, &theme, 1.0).unwrap();
            let tile = GlassTile { center: [212.0, 122.0], half_size: [172.0, 82.0], radius: 20.0, lift: 0.0 };
            plate.draw(&mut page, &[(look, vec![tile])], &[ScreenRect::new(0, 0, w as i32, h as i32)]).unwrap();
            move |x: usize, y: usize| ((page[y * w + x] >> 8) & 0xFF) as f32
        };
        for grey in [0u32, 128, 255] {
            let glass = drawn(Material::Tinted, &|_| grey)(212, 122);
            let theirs = 255.0 * 0.52 + 0.42 * grey as f32;
            assert!((glass - theirs).abs() <= 4.0, "{grey}: {glass}, not {theirs}");
            let card = drawn(Material::Solid, &|_| grey);
            assert!((40..384).all(|x| card(x, 122) >= 254.0) && (40..204).all(|y| card(212, y) >= 254.0), "over {grey}");
        }
        // Over an edge, a Gaussian of 12 DIPs is a sixth of the way at one deviation from it.
        let glass = drawn(Material::Tinted, &|x| if x < 212 { 0 } else { 255 });
        let way = |x: usize| (glass(x, 122) - glass(140, 122)) / (glass(284, 122) - glass(140, 122));
        assert!((way(200) - 0.16).abs() < 0.04 && (way(224) - 0.84).abs() < 0.04, "{} and {}", way(200), way(224));
        let card = drawn(Material::Solid, &|_| 224);
        for out in 1..=12usize {
            let there = [card(40 - out, 122), card(383 + out, 122), card(212, 40 - out), card(212, 203 + out)].map(|v| v / 224.0);
            assert!(there.iter().all(|v| (v - there[0]).abs() < 0.01), "{out} out: {there:?}");
            let least = [0.70, 0.92, 0.94, 0.95, 0.96, 0.97, 0.98, 0.98, 0.99].get(out - 1).copied().unwrap_or(0.995);
            assert!((least..least + 0.07).contains(&there[0]), "{out} out: {}", there[0]);
        }
    }
}
