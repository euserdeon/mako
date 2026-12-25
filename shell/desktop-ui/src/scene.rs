//! Draws the desktop over nothing: the wallpaper shows through wherever no item is. Only what
//! changed since the last frame is drawn again, and the caller is told where that is.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;

use finder_core::{FileKind, FinderTheme};
use finder_render::{FileIconVariant, MacIconAtlas};
use mako_ui::color::{straight_to_premul, with_alpha};
use mako_ui::glass_surface::box_blur;
use mako_ui::{Canvas, ClipRect, FontFace, RectF, inflate, snap_rect};
use shell_core::i18n::{desktop_strings, fill};
use shell_core::{Appearance, IconBitmap};

use crate::grid::{ICON_PAD, Node, NodeKind};
use crate::items::DesktopItem;
use crate::labels::{FACE, Labels};
use crate::ui::{DesktopUi, PILL_PAD, Parts};

/// Around a chosen icon: 30% of black inside a 2 point line of light grey.
const CHOSEN_FILL: u32 = 0x4D_000000;
const CHOSEN_LINE: u32 = 0x4D_DFDFDF;
const CHOSEN_LINE_W: f32 = 2.0;
const CHOSEN_RADIUS: f32 = 6.0;
const PILL_RADIUS: f32 = 4.5;
/// How far a name's shadow reaches.
const SHADOW: f32 = 8.0;
/// Previews are made once at this size, whatever the icons' size is.
pub const PREVIEW_SIZE: u32 = 128;
/// An item that was cut.
const CUT_ALPHA: f32 = 0.45;

/// The colours that follow the theme and the accent.
#[derive(Debug, Clone)]
pub struct Look {
    pub dark: bool,
    /// Behind the name of a chosen item, opaque.
    pub accent: u32,
    theme: FinderTheme,
}

impl Look {
    pub fn new(appearance: &Appearance, os_dark: bool) -> Self {
        Self {
            dark: appearance.interface.dark(os_dark),
            accent: 0xFF00_0000 | appearance.accent.selection(),
            theme: FinderTheme::from_appearance(appearance, os_dark),
        }
    }

    /// Behind a chosen name, and the name on it, while another app has the keyboard.
    const fn resting(&self) -> (u32, u32) {
        if self.dark {
            (0xFF_464646, 0xFF_FFFFFF)
        } else {
            (0xFF_DCDCDC, 0xFF_262626)
        }
    }
}

/// The files whose icon is a picture of what is in them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Previewed {
    Picture,
    /// Its first page.
    Pdf,
    /// One of its frames.
    Film,
}

impl Previewed {
    fn of(extension: &str) -> Option<Self> {
        if FileKind::is_previewable_image(extension) {
            Some(Self::Picture)
        } else if FileKind::is_previewable_pdf(extension) {
            Some(Self::Pdf)
        } else {
            FileKind::is_previewable_film(extension).then_some(Self::Film)
        }
    }
}

/// An icon only the system can give.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IconNeed {
    /// What is in a file.
    Preview { path: PathBuf, of: Previewed },
    /// The icon a file has of its own.
    Own { path: PathBuf },
    /// The icon of every file with this extension.
    Kind { extension: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IconWant {
    /// Hand the icon to [`Scene::put_icon`] under this name.
    pub key: String,
    pub need: IconNeed,
    pub size: u32,
}

struct Icon {
    bitmap: IconBitmap,
    /// Another number for another picture, so that what shows it is drawn again.
    print: u64,
}

/// A line of text with its shadow, ready to be put anywhere.
struct Stamp {
    bitmap: IconBitmap,
    /// From the text's top left corner to the bitmap's, in pixels.
    reach: i32,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct StampKey {
    text: String,
    size_q: u32,
    colour: u32,
    shadow: bool,
}

/// What one thing on a display looked like when it was drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Print {
    area: [i32; 4],
    look: u64,
}

/// One display's picture.
#[derive(Default)]
struct Sheet {
    size: (usize, usize),
    pixels: Vec<u32>,
    prints: Vec<Print>,
}

pub struct Scene {
    atlas: MacIconAtlas,
    icons: HashMap<String, Icon>,
    /// The icons asked for, and how large.
    asked: HashMap<String, u32>,
    stamps: HashMap<StampKey, Stamp>,
    /// The frame that a film is at, under the name of the still picture it plays in place of.
    film: Option<(String, Icon)>,
    /// The pictures of stacks, by what they are made of.
    piles: HashMap<u64, IconBitmap>,
    sheets: Vec<Sheet>,
    next_print: u64,
}

impl Default for Scene {
    fn default() -> Self {
        Self::new()
    }
}

/// How many previews a preview may come from: larger files keep the icon of their kind.
const MOST_PREVIEW_BYTES: u64 = 40 * 1024 * 1024;

impl Scene {
    pub fn new() -> Self {
        Self {
            atlas: MacIconAtlas::new(),
            icons: HashMap::new(),
            asked: HashMap::new(),
            stamps: HashMap::new(),
            film: None,
            piles: HashMap::new(),
            sheets: Vec::new(),
            next_print: 1,
        }
    }

    // Icons.

    /// The icons the system has to give for what is shown now, each asked for once.
    pub fn wants(&mut self, ui: &DesktopUi) -> Vec<IconWant> {
        let scale = ui
            .displays
            .iter()
            .map(|display| display.scale)
            .fold(1.0, f32::max);
        let size = ((ui.prefs.icon_size * scale).ceil() as u32).clamp(32, 256);
        let needed: Vec<(String, IconNeed)> = ui
            .items
            .iter()
            .filter_map(|item| need_of(item, ui.prefs.icon_preview))
            .collect();
        let keys: HashSet<&str> = needed.iter().map(|(key, _)| key.as_str()).collect();
        self.icons.retain(|key, _| keys.contains(key.as_str()));
        self.asked.retain(|key, _| keys.contains(key.as_str()));
        let mut wants = Vec::new();
        for (key, need) in needed {
            let size = match need {
                IconNeed::Preview { .. } => PREVIEW_SIZE,
                // One of the sizes icons come in.
                _ => size.next_power_of_two().min(256),
            };
            // Larger icons, or a display that shows them larger, want it again.
            if self.asked.get(&key).is_some_and(|&asked| asked >= size) {
                continue;
            }
            self.asked.insert(key.clone(), size);
            wants.push(IconWant { key, need, size });
        }
        // Films take much longer than the rest, which does not wait for them.
        wants.sort_by_key(|want| matches!(want.need, IconNeed::Preview { of: Previewed::Film, .. }));
        wants
    }

    /// Ask for every icon again: their size, or what they show, changed.
    pub fn forget_asked(&mut self) {
        self.asked.clear();
    }

    pub fn put_icon(&mut self, key: String, bitmap: IconBitmap) {
        if bitmap.is_valid() {
            self.next_print += 1;
            let print = self.next_print;
            self.icons.insert(key, Icon { bitmap, print });
        }
    }

    /// The film that an item is, and the name of its still picture. One that has none cannot be
    /// read, and does not play.
    pub fn film_of(&self, item: &DesktopItem, preview: bool) -> Option<(String, PathBuf)> {
        match need_of(item, preview)? {
            (key, IconNeed::Preview { path, of: Previewed::Film }) if self.icons.contains_key(&key) => Some((key, path)),
            _ => None,
        }
    }

    /// Shows the frame that a film is at in place of the still picture called `key`, or the still
    /// one again. Returns whether anything looks different.
    pub fn show_frame(&mut self, frame: Option<(String, IconBitmap)>) -> bool {
        let had_one = self.film.is_some();
        self.film = frame.filter(|(_, bitmap)| bitmap.is_valid()).map(|(key, bitmap)| {
            self.next_print += 1;
            (key, Icon { bitmap, print: self.next_print })
        });
        had_one || self.film.is_some()
    }

    /// The frame an item shows, when it is the film that plays.
    fn frame_of(&self, item: &DesktopItem, preview: bool) -> Option<&Icon> {
        let (playing, frame) = self.film.as_ref()?;
        need_of(item, preview).is_some_and(|(key, _)| key == *playing).then_some(frame)
    }

    /// Which of the system's icons an item shows: 0 for one of Mako's own.
    fn icon_print(&self, item: &DesktopItem, preview: bool) -> u64 {
        need_of(item, preview)
            .and_then(|(key, _)| self.icons.get(&key))
            .map_or(0, |icon| icon.print)
    }

    fn paint_icon(
        &mut self,
        canvas: &mut Canvas<'_>,
        item: &DesktopItem,
        // Where it goes, how large one of Mako's own is drawn for that, and whether it moves.
        (rect, size, moving): (RectF, u32, bool),
        preview: bool,
        look: &Look,
        alpha: f32,
    ) {
        let entry = &item.entry;
        if item.is_folder() {
            let folder = self
                .atlas
                .folder_icon(entry.folder_glyph, size, &look.theme);
            blit(canvas, folder, rect, alpha, moving);
            return;
        }
        if let Some((key, _)) = need_of(item, preview)
            && let Some(icon) = self.icons.get(&key)
        {
            blit(canvas, &icon.bitmap, rect, alpha, moving);
            return;
        }
        let own = self.atlas.file_icon(entry.kind, &entry.extension, size);
        blit(canvas, own, rect, alpha, moving);
    }

    // Names.

    fn stamp(
        &mut self,
        labels: &mut Labels,
        text: &str,
        size_px: f32,
        colour: u32,
        shadow: bool,
        scale: f32,
    ) -> &Stamp {
        let key = StampKey {
            text: text.to_string(),
            size_q: (size_px * 4.0) as u32,
            colour,
            shadow,
        };
        if self.stamps.len() > 2_000 {
            self.stamps.clear();
        }
        self.stamps
            .entry(key)
            .or_insert_with(|| make_stamp(labels, text, size_px, colour, shadow, scale))
    }

    // Frames.

    /// Draws `display` again and returns its pixels (premultiplied, `0xAARRGGBB`), its size and
    /// the parts that changed, in pixels: none when it is as it was.
    pub fn draw(
        &mut self,
        ui: &mut DesktopUi,
        display: usize,
        look: &Look,
    ) -> (&[u32], (usize, usize), Vec<ClipRect>) {
        let Some(shown) = ui.displays.get(display).cloned() else {
            return (&[], (0, 0), Vec::new());
        };
        if self.sheets.len() <= display {
            self.sheets.resize_with(display + 1, Sheet::default);
        }
        self.sheets.truncate(ui.displays.len());
        let scale = shown.scale;
        let size = (
            (shown.width * scale).round().max(1.0) as usize,
            (shown.height * scale).round().max(1.0) as usize,
        );
        let mut sheet = std::mem::take(&mut self.sheets[display]);
        let whole = sheet.size != size;
        if whole {
            sheet = Sheet {
                size,
                pixels: vec![0; size.0 * size.1],
                prints: Vec::new(),
            };
        }

        // What there is, from the bottom up.
        let nodes = nodes_where(ui, |node, _| node.display == display);
        let mut prints: Vec<Print> = nodes
            .iter()
            .map(|(node, parts)| self.print_of(ui, node, parts, look, scale))
            .collect();
        let field = ui
            .rename_field()
            .and_then(|(on, field)| (on == display).then_some(field));
        if let (Some(renaming), Some(field)) = (&ui.renaming, field) {
            let state = &renaming.state;
            let mut hasher = DefaultHasher::new();
            (state.field.text(), state.field.cursor(), state.field.selection()).hash(&mut hasher);
            (look.accent, look.dark).hash(&mut hasher);
            prints.push(Print {
                area: pixels(inflate(field, 5.0), scale),
                look: hasher.finish(),
            });
        }
        let band = ui.band.filter(|band| band.display == display);
        if let Some(band) = band {
            prints.push(Print {
                area: pixels(inflate(band.rect(), 2.0), scale),
                look: 1,
            });
        }

        let damage = if whole {
            vec![ClipRect::from_size(size.0, size.1)]
        } else {
            changed(&sheet.prints, &prints, size)
        };
        for &area in &damage {
            let mut canvas = Canvas::new(&mut sheet.pixels, size.0, size.1);
            let mut canvas = canvas.with_clip(area);
            let cleared = RectF::new(
                area.x0 as f32,
                area.y0 as f32,
                (area.x1 - area.x0) as f32,
                (area.y1 - area.y0) as f32,
            );
            canvas.clear_rect(cleared);
            for ((node, parts), print) in nodes.iter().zip(&prints) {
                if !clip_of(print.area).intersect(area).is_empty() {
                    self.paint_node(&mut canvas, ui, node, parts, look, scale);
                }
            }
            if let Some(field) = field {
                paint_field(&mut canvas, ui, field, look, scale);
            }
            if let Some(band) = band {
                paint_band(&mut canvas, band.rect(), scale);
            }
        }
        sheet.prints = prints;
        self.sheets[display] = sheet;
        let sheet = &self.sheets[display];
        (&sheet.pixels, size, damage)
    }

    /// The surface of every display was lost: the next frames are drawn whole.
    pub fn forget_frames(&mut self) {
        self.sheets.clear();
    }

    fn print_of(
        &self,
        ui: &DesktopUi,
        node: &Node,
        parts: &Parts,
        look: &Look,
        scale: f32,
    ) -> Print {
        let mut hasher = DefaultHasher::new();
        let mut all = parts.all;
        (&node.key, &parts.lines.lines, look.accent, look.dark).hash(&mut hasher);
        (parts.icon.x.to_bits(), parts.icon.y.to_bits()).hash(&mut hasher);
        (parts.icon.width.to_bits(), ui.prefs.text_size.to_bits()).hash(&mut hasher);
        (parts.label.x.to_bits(), parts.label.y.to_bits(), parts.moving).hash(&mut hasher);
        (
            ui.chosen.contains(&node.key),
            ui.active,
            ui.drop_on.as_ref() == Some(&node.key),
            ui.renaming
                .as_ref()
                .is_some_and(|renaming| renaming.key == node.key),
            ui.info_of(node),
            ui.prefs.icon_preview,
        )
            .hash(&mut hasher);
        match &node.kind {
            NodeKind::Item(at) => {
                let item = &ui.items[*at];
                (
                    self.icon_print(item, ui.prefs.icon_preview),
                    self.frame_of(item, ui.prefs.icon_preview).map(|frame| frame.print),
                    ui.cut.contains(&item.key),
                    &item.entry.extension,
                )
                    .hash(&mut hasher);
                for tag in &item.entry.tags {
                    tag.argb().hash(&mut hasher);
                }
                if !item.entry.tags.is_empty() {
                    let room = 22.0;
                    all = RectF::new(all.x - room, all.y, all.width + room, all.height);
                }
            }
            NodeKind::Stack { open, .. } => {
                (open, self.pile_key(ui, node, 0, look)).hash(&mut hasher);
            }
        }
        Print {
            area: pixels(all, scale),
            look: hasher.finish(),
        }
    }

    fn paint_node(
        &mut self,
        canvas: &mut Canvas<'_>,
        ui: &mut DesktopUi,
        node: &Node,
        parts: &Parts,
        look: &Look,
        scale: f32,
    ) {
        let chosen = ui.chosen.contains(&node.key) || ui.drop_on.as_ref() == Some(&node.key);
        let renaming = ui
            .renaming
            .as_ref()
            .is_some_and(|renaming| renaming.key == node.key);
        let icon = scaled(parts.icon, scale);
        let icon = if parts.moving { icon } else { snap_rect(icon) };
        if chosen {
            let around = inflate(icon, (ICON_PAD * scale).round());
            let radius = CHOSEN_RADIUS * scale;
            canvas.fill_rounded_rect(around, radius, CHOSEN_FILL);
            outline(canvas, around, radius, CHOSEN_LINE_W * scale, CHOSEN_LINE);
        }
        match &node.kind {
            NodeKind::Item(at) => {
                let item = &ui.items[*at];
                let alpha = if ui.cut.contains(&item.key) {
                    CUT_ALPHA
                } else {
                    1.0
                };
                let place = (icon, drawn_size(icon, parts.moving), parts.moving);
                // Not in a stack's pile, which would be made again for each frame.
                if let Some(frame) = self.frame_of(item, ui.prefs.icon_preview) {
                    blit(canvas, &frame.bitmap, icon, alpha, parts.moving);
                } else {
                    self.paint_icon(canvas, item, place, ui.prefs.icon_preview, look, alpha);
                }
            }
            NodeKind::Stack { .. } => {
                let pile = self.pile(ui, node, drawn_size(icon, parts.moving), look);
                blit(canvas, pile, icon, 1.0, parts.moving);
            }
        }
        if renaming {
            return;
        }

        // The name: white with a shadow over any wallpaper, or on the pill of a chosen item.
        let (pill, ink) = if ui.active || ui.drop_on.as_ref() == Some(&node.key) {
            (look.accent, 0xFF_FFFFFF)
        } else {
            look.resting()
        };
        let line = ui.metrics().line;
        let boxes: Vec<RectF> = parts
            .lines
            .widths
            .iter()
            .enumerate()
            .map(|(n, &width)| {
                let x = if ui.prefs.label_right {
                    parts.label.x
                } else {
                    parts.label.center_x() - width * 0.5 - PILL_PAD
                };
                RectF::new(
                    x,
                    parts.label.y + n as f32 * line,
                    width + PILL_PAD * 2.0,
                    line + crate::grid::PILL_EXTRA,
                )
            })
            .map(|rect| scaled(rect, scale))
            .collect();
        if chosen {
            paint_pill(canvas, &boxes, PILL_RADIUS * scale, pill);
        }
        let ink = if chosen { ink } else { 0xFF_FFFFFF };
        let size_px = (ui.prefs.text_size * scale).max(8.0);
        for (text, rect) in parts.lines.lines.iter().zip(&boxes) {
            let stamp = self.stamp(&mut ui.labels, text, size_px, ink, !chosen, scale);
            let at = (rect.x + PILL_PAD * scale, rect.center_y() - size_px * 0.5);
            put(canvas, stamp, at, parts.moving);
        }
        if let Some(info) = ui.info_of(node) {
            let size_px = ((ui.prefs.text_size - 1.0) * scale).max(8.0);
            let wide = ui.labels.width(&info, ui.prefs.text_size - 1.0, scale);
            let under = parts.label.bottom() + line * 0.5 - 1.0;
            let x = if ui.prefs.label_right {
                parts.label.x + PILL_PAD
            } else {
                parts.label.center_x() - wide * 0.5
            };
            let stamp = self.stamp(&mut ui.labels, &info, size_px, 0xFF_FFFFFF, true, scale);
            let at = (x * scale, under * scale - size_px * 0.5);
            put(canvas, stamp, at, parts.moving);
        }
        if let NodeKind::Item(at) = &node.kind
            && let Some(first) = boxes.first()
        {
            paint_tags(canvas, &ui.items[*at], *first, scale);
        }
    }

    // Stacks.

    fn pile_key(&self, ui: &DesktopUi, node: &Node, size: u32, look: &Look) -> u64 {
        let mut hasher = DefaultHasher::new();
        (size, look.dark).hash(&mut hasher);
        if let NodeKind::Stack { members, open, .. } = &node.kind {
            open.hash(&mut hasher);
            for &at in members.iter().take(3) {
                let item = &ui.items[at];
                let print = self.icon_print(item, ui.prefs.icon_preview);
                (&item.key, print).hash(&mut hasher);
            }
        }
        hasher.finish()
    }

    /// A stack's icon: its first files on top of each other, the lower ones turned a little, or
    /// a sheet with an arrow down while it is open.
    fn pile(&mut self, ui: &DesktopUi, node: &Node, size: u32, look: &Look) -> &IconBitmap {
        let key = self.pile_key(ui, node, size, look);
        if !self.piles.contains_key(&key) {
            if self.piles.len() > 64 {
                self.piles.clear();
            }
            let made = self.make_pile(ui, node, size, look);
            self.piles.insert(key, made);
        }
        &self.piles[&key]
    }

    fn make_pile(&mut self, ui: &DesktopUi, node: &Node, size: u32, look: &Look) -> IconBitmap {
        let side = size as usize;
        let full = size as f32;
        let mut pixels = vec![0u32; side * side];
        let NodeKind::Stack { members, open, .. } = &node.kind else {
            return IconBitmap::new(size, size, pixels);
        };
        // The lowest first. The angles and the share of the room are those of the Finder's.
        let turns = [(6.0f32, 0.80f32), (-5.0, 0.84), (0.0, 0.88)];
        if *open {
            let sheet = open_sheet(size, false, look.dark);
            for &(degrees, share) in &turns[..2] {
                turned(&mut pixels, side, &sheet, degrees, share * 0.98);
            }
            turned(&mut pixels, side, &open_sheet(size, true, look.dark), 0.0, 0.84);
            return IconBitmap::new(size, size, pixels);
        }
        let shown: Vec<usize> = members.iter().copied().take(3).collect();
        for (n, &at) in shown.iter().enumerate().rev() {
            let (degrees, share) = turns[2 - n];
            let mut one = vec![0u32; side * side];
            let mut canvas = Canvas::new(&mut one, side, side);
            self.paint_icon(
                &mut canvas,
                &ui.items[at],
                (RectF::new(0.0, 0.0, full, full), size.max(14), false),
                ui.prefs.icon_preview,
                look,
                1.0,
            );
            let one = IconBitmap::new(size, size, one);
            turned(&mut pixels, side, &one, degrees, share);
        }
        IconBitmap::new(size, size, pixels)
    }

    /// The picture that follows the pointer while the chosen items are dragged, and where in it
    /// the pointer is, in pixels.
    pub fn drag_picture(
        &mut self,
        ui: &mut DesktopUi,
        look: &Look,
    ) -> Option<(IconBitmap, (i32, i32))> {
        /// Windows keeps the picture of a drag in memory for each of its frames.
        const MOST: f32 = 480.0;
        let (display, at) = ui.picked_up_at()?;
        let scale = ui.displays.get(display)?.scale;
        let nodes = nodes_where(ui, |node, ui| {
            node.display == display && ui.chosen.contains(&node.key)
        });
        let count = ui.chosen_items().len();
        // Around the pointer, with room for the number.
        let half = MOST * 0.5;
        let near = RectF::new(at.0 - half, at.1 - half, MOST, MOST);
        let mut bounds: Option<(f32, f32, f32, f32)> = Some((at.0, at.1, at.0 + 22.0, at.1 + 22.0));
        for (_, parts) in &nodes {
            let all = parts.all;
            let (x0, y0, x1, y1) = bounds?;
            bounds = Some((
                x0.min(all.x).max(near.x),
                y0.min(all.y).max(near.y),
                x1.max(all.right()).min(near.right()),
                y1.max(all.bottom()).min(near.bottom()),
            ));
        }
        let (x0, y0, x1, y1) = bounds?;
        let size = (
            ((x1 - x0) * scale).ceil().max(1.0) as usize,
            ((y1 - y0) * scale).ceil().max(1.0) as usize,
        );
        let mut pixels = vec![0u32; size.0 * size.1];
        let mut canvas = Canvas::new(&mut pixels, size.0, size.1);
        let chosen = std::mem::take(&mut ui.chosen);
        for (node, parts) in &nodes {
            // As it lies there, not chosen: macOS drags the bare icon and its name.
            let moved = moved_parts(parts, (-x0, -y0));
            self.paint_node(&mut canvas, ui, node, &moved, look, scale);
        }
        ui.chosen = chosen;
        for pixel in canvas.pixels.iter_mut() {
            *pixel = faded(*pixel, 0.72);
        }
        if count > 1 {
            let badge = (
                (at.0 - x0 + 11.0) * scale,
                (at.1 - y0 + 11.0) * scale,
                9.0 * scale,
            );
            canvas.fill_circle(badge.0, badge.1, badge.2, 0xFF_FF3B30);
            let text = count.min(999).to_string();
            ui.labels.text.draw_text_centered(
                &mut canvas,
                &text,
                RectF::new(
                    badge.0 - badge.2,
                    badge.1 - badge.2,
                    badge.2 * 2.0,
                    badge.2 * 2.0,
                ),
                FontFace::Semibold,
                (if count > 99 { 8.0 } else { 11.0 }) * scale,
                0xFF_FFFFFF,
            );
        }
        let hot = (
            ((at.0 - x0) * scale).round() as i32,
            ((at.1 - y0) * scale).round() as i32,
        );
        let picture = IconBitmap::new(size.0 as u32, size.1 as u32, pixels);
        Some((picture, hot))
    }
}

/// The nodes to draw, with where their parts are.
fn nodes_where(ui: &mut DesktopUi, wanted: impl Fn(&Node, &DesktopUi) -> bool) -> Vec<(Node, Parts)> {
    let nodes: Vec<Node> = ui
        .nodes
        .iter()
        .filter(|node| wanted(node, ui))
        .cloned()
        .collect();
    nodes
        .into_iter()
        .map(|node| {
            let parts = ui.parts_shown(&node);
            (node, parts)
        })
        .collect()
}

/// `n items`, as the line under a folder or a stack says it.
pub fn count_of_items(count: usize) -> String {
    let t = desktop_strings();
    if count == 1 {
        t.one_item.to_string()
    } else {
        fill(t.items, &[&count])
    }
}

/// The icon the system has to give for an item, if Mako has none of its own for it.
fn need_of(item: &DesktopItem, preview: bool) -> Option<(String, IconNeed)> {
    let entry = &item.entry;
    if entry.is_dir {
        return None;
    }
    if preview
        && let Some(of) = Previewed::of(&entry.extension)
        // Of a film only one place is read, however long it is.
        && (entry.size_bytes <= MOST_PREVIEW_BYTES || of == Previewed::Film)
    {
        // The date too: a picture saved again shows what it is now.
        return Some((
            format!("preview:{}:{}", item.key.0, entry.modified_unix_secs),
            IconNeed::Preview {
                path: entry.path.clone(),
                of,
            },
        ));
    }
    // A site kept here may bring its icon, as a game does: Mako's is for one that has none.
    if entry.extension != "url"
        && FileIconVariant::from_kind_and_ext(entry.kind, &entry.extension).is_macos_styled()
    {
        return None;
    }
    if matches!(entry.extension.as_str(), "exe" | "ico" | "lnk" | "url") {
        return Some((
            format!("own:{}:{}", item.key.0, entry.modified_unix_secs),
            IconNeed::Own {
                path: entry.path.clone(),
            },
        ));
    }
    Some((
        format!("kind:{}", entry.extension),
        IconNeed::Kind {
            extension: entry.extension.clone(),
        },
    ))
}

// Geometry.

fn scaled(rect: RectF, scale: f32) -> RectF {
    RectF::new(
        rect.x * scale,
        rect.y * scale,
        rect.width * scale,
        rect.height * scale,
    )
}

fn pixels(rect: RectF, scale: f32) -> [i32; 4] {
    let rect = scaled(rect, scale);
    [
        rect.x.floor() as i32,
        rect.y.floor() as i32,
        rect.right().ceil() as i32,
        rect.bottom().ceil() as i32,
    ]
}

fn clip_of([x0, y0, x1, y1]: [i32; 4]) -> ClipRect {
    ClipRect { x0, y0, x1, y1 }
}

fn moved_parts(parts: &Parts, by: (f32, f32)) -> Parts {
    let moved = |rect: RectF| RectF::new(rect.x + by.0, rect.y + by.1, rect.width, rect.height);
    Parts {
        icon: moved(parts.icon),
        label: moved(parts.label),
        all: moved(parts.all),
        lines: parts.lines.clone(),
        moving: parts.moving,
    }
}

/// Where two frames differ. Many small parts, or a large share of the display, become one.
fn changed(before: &[Print], now: &[Print], size: (usize, usize)) -> Vec<ClipRect> {
    const MOST_PARTS: usize = 24;
    let mut left: HashMap<Print, i32> = HashMap::new();
    for print in before {
        *left.entry(*print).or_default() += 1;
    }
    for print in now {
        *left.entry(*print).or_default() -= 1;
    }
    let whole = ClipRect::from_size(size.0, size.1);
    let mut parts: Vec<ClipRect> = left
        .into_iter()
        .filter(|(_, count)| *count != 0)
        .map(|(print, _)| clip_of(print.area).intersect(whole))
        .filter(|part| !part.is_empty())
        .collect();
    parts.sort_by_key(|part| (part.y0, part.x0, part.y1, part.x1));
    parts.dedup();
    if parts.len() > MOST_PARTS {
        let all = parts.iter().skip(1).fold(parts[0], |all, part| ClipRect {
            x0: all.x0.min(part.x0),
            y0: all.y0.min(part.y0),
            x1: all.x1.max(part.x1),
            y1: all.y1.max(part.y1),
        });
        return vec![all];
    }
    parts
}

// Shapes.

/// A line of `width` inside the edge of a rounded rectangle.
fn outline(canvas: &mut Canvas<'_>, rect: RectF, radius: f32, width: f32, argb: u32) {
    canvas.fill_sdf(inflate(rect, 1.0), argb, |x, y| {
        let (d, _, _) = mako_ui::sdf::rounded_rect_sdf(x, y, rect, radius);
        // Inside the edge, but no deeper than the line.
        d.max(-d - width)
    });
}

/// One shape behind all the lines of a name, with their inner corners rounded too.
fn paint_pill(canvas: &mut Canvas<'_>, lines: &[RectF], radius: f32, argb: u32) {
    let Some(first) = lines.first() else {
        return;
    };
    if lines.len() == 1 {
        canvas.fill_rounded_rect(*first, radius, argb);
        return;
    }
    let bounds = lines.iter().fold(*first, |all, line| {
        let x = all.x.min(line.x);
        let y = all.y.min(line.y);
        RectF::new(
            x,
            y,
            all.right().max(line.right()) - x,
            all.bottom().max(line.bottom()) - y,
        )
    });
    let soft = radius * 0.9;
    canvas.fill_sdf(inflate(bounds, 1.0), argb, |x, y| {
        let mut all = f32::MAX;
        for line in lines {
            let (d, _, _) = mako_ui::sdf::rounded_rect_sdf(x, y, *line, radius);
            // A smooth union fills the corner where a short line meets a long one.
            let h = (soft - (all - d).abs()).max(0.0) / soft;
            all = all.min(d) - h * h * soft * 0.25;
        }
        // The union grows past the outer edges where lines lie over each other.
        all.max(bounds.x - x).max(x - bounds.right())
    });
}

/// The tags, as dots before the name: the first ones, each partly over the one before.
fn paint_tags(canvas: &mut Canvas<'_>, item: &DesktopItem, line: RectF, scale: f32) {
    let radius = 4.0 * scale;
    let shown = item.entry.tags.len().min(3);
    for (n, tag) in item.entry.tags.iter().take(shown).enumerate() {
        let x = line.x - radius - (shown - 1 - n) as f32 * radius * 1.1;
        let y = line.center_y();
        canvas.fill_circle(x, y, radius + 0.8 * scale, 0xE6_FFFFFF);
        canvas.fill_circle(x, y, radius, tag.argb());
    }
}

/// The rubber band of macOS: a faint white sheet with a thin line around it.
fn paint_band(canvas: &mut Canvas<'_>, rect: RectF, scale: f32) {
    let rect = snap_rect(scaled(rect, scale));
    canvas.fill_rect(rect, 0x33_FFFFFF);
    let line = scale.round().max(1.0);
    let colour = 0x99_FFFFFF;
    canvas.fill_rect(RectF::new(rect.x, rect.y, rect.width, line), colour);
    canvas.fill_rect(
        RectF::new(rect.x, rect.bottom() - line, rect.width, line),
        colour,
    );
    let inner = (rect.height - line * 2.0).max(0.0);
    canvas.fill_rect(RectF::new(rect.x, rect.y + line, line, inner), colour);
    canvas.fill_rect(
        RectF::new(rect.right() - line, rect.y + line, line, inner),
        colour,
    );
}

fn paint_field(canvas: &mut Canvas<'_>, ui: &mut DesktopUi, field: RectF, look: &Look, scale: f32) {
    let Some(renaming) = &ui.renaming else {
        return;
    };
    let rect = snap_rect(scaled(field, scale));
    let (paper, ink, marked) = if look.dark {
        (0xFF_1E1E1E, 0xFF_FFFFFF, with_alpha(look.accent, 0.45))
    } else {
        (0xFF_FFFFFF, 0xFF_000000, with_alpha(look.accent, 0.30))
    };
    let ring = 3.0 * scale;
    canvas.fill_rounded_rect(
        inflate(rect, ring),
        3.0 * scale + ring,
        with_alpha(look.accent, 0.55),
    );
    canvas.fill_rounded_rect(rect, 3.0 * scale, paper);
    let state = &renaming.state;
    let style = mako_ui::widgets::text_field::FieldStyle {
        face: FACE,
        size_px: (ui.prefs.text_size * scale).max(8.0),
        text: ink,
        placeholder: ink,
        selection: marked,
        caret: ink,
    };
    state.field.draw(
        &mut ui.labels.text,
        canvas,
        inflate(rect, -scale),
        &style,
        true,
        "",
    );
}

// Pictures.

fn faded(premul: u32, by: f32) -> u32 {
    let share = (by * 256.0) as u32;
    let of = |shift: u32| (((premul >> shift) & 0xFF) * share) >> 8;
    (of(24) << 24) | (of(16) << 16) | (of(8) << 8) | of(0)
}

/// At rest a text starts on a whole pixel, and is sharp. While it moves it goes between them too:
/// from one to the next it would tremble.
fn put(canvas: &mut Canvas<'_>, stamp: &Stamp, at: (f32, f32), moving: bool) {
    let at = if moving { at } else { (at.0.round(), at.1.round()) };
    let rect = RectF::new(
        at.0 - stamp.reach as f32,
        at.1 - stamp.reach as f32,
        stamp.bitmap.width as f32,
        stamp.bitmap.height as f32,
    );
    blit(canvas, &stamp.bitmap, rect, 1.0, moving);
}

fn blit(canvas: &mut Canvas<'_>, bitmap: &IconBitmap, rect: RectF, alpha: f32, moving: bool) {
    if moving {
        canvas.blit_bitmap_between(bitmap, rect, alpha);
    } else {
        canvas.blit_bitmap(bitmap, rect, alpha);
    }
}

/// The size in pixels Mako's own icons are drawn at to be shown in `icon`. While that changes they
/// are drawn a little larger and shrunk: anew for every frame, they would change shape on the way.
fn drawn_size(icon: RectF, moving: bool) -> u32 {
    let size = icon.width.round() as u32;
    let size = if moving { size.next_multiple_of(16) } else { size };
    size.clamp(14, 256)
}

/// A line of text, and under it the two shadows of the Finder's: a tight one that keeps the
/// letters readable on white, and a soft one around them.
fn make_stamp(
    labels: &mut Labels,
    text: &str,
    size_px: f32,
    colour: u32,
    shadow: bool,
    scale: f32,
) -> Stamp {
    let reach = if shadow { (SHADOW * scale).ceil() as usize } else { 1 };
    let wide = labels.text.measure_width(text, FACE, size_px).ceil() as usize + 2;
    let high = (size_px * 1.35).ceil() as usize;
    let (w, h) = (wide + reach * 2, high + reach * 2);
    let line = RectF::new(reach as f32, reach as f32, wide as f32 + 1.0, size_px);
    let draw = |labels: &mut Labels, colour: u32| {
        let mut pixels = vec![0u32; w * h];
        // Taller than its line, so that nothing of a letter is cut.
        let room = RectF::new(line.x, 0.0, line.width, line.y * 2.0 + line.height);
        labels.text.draw_text_in_rect(
            &mut Canvas::new(&mut pixels, w, h),
            text,
            room,
            FACE,
            size_px,
            colour,
        );
        pixels
    };
    let letters = draw(labels, colour);
    if !shadow {
        return Stamp {
            bitmap: IconBitmap::new(w as u32, h as u32, letters),
            reach: reach as i32,
        };
    }
    let mask: Vec<[f32; 4]> = letters
        .iter()
        .map(|pixel| [(pixel >> 24) as f32 / 255.0, 0.0, 0.0, 0.0])
        .collect();
    let blurred = |radius: f32, times: usize| {
        let mut planes = mask.clone();
        let radius = (radius * scale).round().max(1.0) as usize;
        for _ in 0..times {
            box_blur(&mut planes, w, h, radius, true);
            box_blur(&mut planes, w, h, radius, false);
        }
        planes
    };
    let (tight, soft) = (blurred(0.7, 1), blurred(1.9, 2));
    let down = scale.round().max(1.0) as usize;
    let mut pixels = vec![0u32; w * h];
    for y in 0..h {
        for x in 0..w {
            let above = y.checked_sub(down).map(|y| y * w + x);
            let Some(from) = above else {
                continue;
            };
            let a = (tight[from][0] * 1.05).min(0.72);
            let b = (soft[from][0] * 1.1).min(0.5);
            let dark = a + b - a * b;
            pixels[y * w + x] = ((dark * 255.0 + 0.5) as u32) << 24;
        }
    }
    let mut canvas = Canvas::new(&mut pixels, w, h);
    let whole = RectF::new(0.0, 0.0, w as f32, h as f32);
    canvas.blit_bitmap(&IconBitmap::new(w as u32, h as u32, letters), whole, 1.0);
    Stamp {
        bitmap: IconBitmap::new(w as u32, h as u32, pixels),
        reach: reach as i32,
    }
}

/// The sheet an open stack shows: light grey with a line around it, and an arrow on the top one.
fn open_sheet(size: u32, arrow: bool, dark: bool) -> IconBitmap {
    let tokens = mako_ui::ThemeTokens::new(dark);
    let side = size as usize;
    let full = size as f32;
    let mut pixels = vec![0u32; side * side];
    let mut canvas = Canvas::new(&mut pixels, side, side);
    let sheet = RectF::new(full * 0.10, full * 0.10, full * 0.80, full * 0.80);
    let radius = full * 0.12;
    canvas.draw_rounded_shadow(sheet, radius, full * 0.06, full * 0.015, 0x40_000000);
    let fill = match (dark, arrow) {
        (false, true) => 0xF2_E9E9EB,
        (false, false) => 0xE6_CFCFD3,
        (true, true) => 0xF2_2E3036,
        (true, false) => 0xE6_202228,
    };
    let rim = if arrow {
        tokens.panel_rim
    } else if dark {
        0x50_FFFFFF
    } else {
        0xB3_F4F4F6
    };
    canvas.fill_rounded_rect(sheet, radius, fill);
    outline(
        &mut canvas,
        sheet,
        radius,
        (full * 0.028).max(1.0),
        rim,
    );
    if arrow {
        let (cx, cy, reach) = (full * 0.5, full * 0.52, full * 0.17);
        let glyph_color = if dark { tokens.primary } else { 0xFF_7C7C82 };
        canvas.fill_sdf(sheet, glyph_color, |x, y| {
            let left = mako_ui::sdf::segment(x, y, cx - reach, cy - reach * 0.5, cx, cy + reach * 0.5);
            let right = mako_ui::sdf::segment(x, y, cx + reach, cy - reach * 0.5, cx, cy + reach * 0.5);
            left.min(right) - full * 0.032
        });
    }
    IconBitmap::new(size, size, pixels)
}

/// Puts `picture` in the middle of a square of `side`, at a share of its size and turned.
fn turned(pixels: &mut [u32], side: usize, picture: &IconBitmap, degrees: f32, share: f32) {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let half = side as f32 * 0.5;
    let width = picture.width as usize;
    let height = picture.height as usize;
    let at = |x: i32, y: i32| -> u32 {
        if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
            0
        } else {
            picture.bgra_premul[y as usize * width + x as usize]
        }
    };
    for y in 0..side {
        for x in 0..side {
            let (dx, dy) = (x as f32 + 0.5 - half, y as f32 + 0.5 - half);
            let (u, v) = (dx * cos + dy * sin, dy * cos - dx * sin);
            let sx = u / share * (width as f32 / side as f32) + width as f32 * 0.5 - 0.5;
            let sy = v / share * (height as f32 / side as f32) + height as f32 * 0.5 - 0.5;
            let (x0, y0) = (sx.floor(), sy.floor());
            let (tx, ty) = (sx - x0, sy - y0);
            let (x0, y0) = (x0 as i32, y0 as i32);
            let corners = [
                (at(x0, y0), (1.0 - tx) * (1.0 - ty)),
                (at(x0 + 1, y0), tx * (1.0 - ty)),
                (at(x0, y0 + 1), (1.0 - tx) * ty),
                (at(x0 + 1, y0 + 1), tx * ty),
            ];
            let mut mixed = [0.0f32; 4];
            for (pixel, weight) in corners {
                for (n, sum) in mixed.iter_mut().enumerate() {
                    *sum += ((pixel >> (24 - n * 8)) & 0xFF) as f32 * weight;
                }
            }
            let [a, r, g, b] = mixed.map(|value| (value + 0.5) as u32);
            if a > 0 {
                let over = (a << 24) | (r.min(a) << 16) | (g.min(a) << 8) | b.min(a);
                let under = &mut pixels[y * side + x];
                *under = mako_ui::color::blend_premul_over(*under, over);
            }
        }
    }
}

/// Puts a frame over a solid colour, for the tests that look at it on a wallpaper.
#[doc(hidden)]
pub fn over(frame: &[u32], wallpaper: impl Fn(usize) -> u32) -> Vec<u32> {
    frame
        .iter()
        .enumerate()
        .map(|(n, &pixel)| {
            mako_ui::color::blend_premul_over(straight_to_premul(wallpaper(n)), pixel)
        })
        .collect()
}
