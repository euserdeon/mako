//! How the desktop answers: choosing, dragging, renaming, the keyboard and the menus. It only
//! says what should be done ([`Effect`]); the platform does it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use finder_core::{FileEntry, RenameState, TagColor, compare_natural};
use mako_ui::{RectF, TextEngine, inflate, snap_rect};
use shell_core::{DesktopPreferences, DesktopSort};

use crate::grid::{
    Display, GridMetrics, ICON_PAD, Node, NodeKey, NodeKind, PILL_EXTRA, Places, arrange, clean_up,
    shown_disks,
};
use crate::items::{DesktopItem, DiskKind, ItemKey};
use crate::labels::{Labels, Lines};
use crate::menu::{MenuAction, MenuKind};
use crate::motion::{Motion, Pose, pose};
use crate::stacks::Today;

/// The keys held down with a click or another key.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Mods {
    const fn none(self) -> bool {
        !self.ctrl && !self.shift && !self.alt
    }
}

/// A key the desktop knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Enter,
    Escape,
    Backspace,
    Delete,
    Space,
    Tab,
    F2,
    F5,
    /// The key that opens a menu.
    Menu,
    Letter(char),
}

/// Something for the platform to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    Open(Vec<PathBuf>),
    Rename {
        from: PathBuf,
        to: String,
    },
    /// Give [`DesktopUi::paste_text`] the text of the clipboard.
    PasteText,
    CopyText(String),
    NewFolder,
    /// A new folder that takes these in.
    NewFolderWith(Vec<PathBuf>),
    Trash(Vec<PathBuf>),
    DeleteForGood(Vec<PathBuf>),
    Duplicate(Vec<PathBuf>),
    Copy {
        paths: Vec<PathBuf>,
        cut: bool,
    },
    /// Paste the files of the clipboard, moving them when asked to (or when they were cut).
    Paste {
        moving: bool,
    },
    Undo,
    Redo,
    QuickLook(Vec<PathBuf>),
    GetInfo(Vec<PathBuf>),
    Eject(Vec<PathBuf>),
    Refresh,
    Menu {
        kind: MenuKind,
        display: usize,
        at: (f32, f32),
    },
    /// Hand these to a drag of the system. Empty when only disks are dragged, which are moved
    /// about the desktop and nowhere else.
    Drag {
        paths: Vec<PathBuf>,
    },
    /// Call [`DesktopUi::rename_due`] once a second click can no longer be a double click.
    RenameSoon,
    /// Forget the one before.
    NoRename,
    SavePlaces,
    SetPrefs(DesktopPreferences),
    ViewOptions,
    /// A click on the wallpaper, when that shows the desktop.
    RevealDesktop,
    /// The pointer is captured from here on (`true`), or let go.
    Capture(bool),
}

/// What a drop on the desktop comes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropPlan {
    /// Nothing happens here.
    Refuse,
    /// The items were only moved about the desktop.
    Placed,
    /// The files go onto the desktop itself.
    Desktop,
    /// The files go into this folder, or are opened with this program.
    Onto(PathBuf),
}

/// What the pointer is over, or went down on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hit {
    Icon(NodeKey),
    Label(NodeKey),
    Nothing,
}

impl Hit {
    pub fn key(&self) -> Option<&NodeKey> {
        match self {
            Self::Icon(key) | Self::Label(key) => Some(key),
            Self::Nothing => None,
        }
    }
}

#[derive(Debug, Clone)]
struct Press {
    display: usize,
    at: (f32, f32),
    hit: Hit,
    /// The only chosen item already, so a second, slower click on its name renames it.
    renames: bool,
    /// Letting go without a drag leaves only this one chosen.
    narrows: bool,
    /// The choice before a rubber band, which it adds to or takes from.
    before: BTreeSet<NodeKey>,
    dragging: bool,
}

/// The rubber band, from where it started to the pointer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Band {
    pub display: usize,
    pub from: (f32, f32),
    pub to: (f32, f32),
}

impl Band {
    pub fn rect(&self) -> RectF {
        RectF::new(
            self.from.0.min(self.to.0),
            self.from.1.min(self.to.1),
            (self.from.0 - self.to.0).abs(),
            (self.from.1 - self.to.1).abs(),
        )
    }
}

/// A name being edited in place.
#[derive(Debug, Clone)]
pub struct Renaming {
    pub key: NodeKey,
    pub from: PathBuf,
    pub state: RenameState,
}

/// Where the parts of a node are, in points.
#[derive(Debug, Clone, PartialEq)]
pub struct Parts {
    pub icon: RectF,
    /// Around the lines of the name, with the pill's padding.
    pub label: RectF,
    /// Around everything that is drawn.
    pub all: RectF,
    pub lines: Lines,
    /// On its way to where it lies, so between two pixels too.
    pub moving: bool,
}

/// How far the pointer moves before a press is a drag.
const DRAG_START: f32 = 4.0;
/// Around the text of a name, inside its pill.
pub const PILL_PAD: f32 = 5.0;
/// Between the edges of the field a name is edited in and its text.
const FIELD_PAD: f32 = 7.0;
/// How many lines a chosen item's name may take to show in full.
const MOST_LINES: usize = 6;
/// The most items Quick Look is given to go through.
const MOST_LOOKED_AT: usize = 100;
/// The most items of one drop that are given places.
const MOST_AWAITED: usize = 200;

pub struct DesktopUi {
    files: Vec<DesktopItem>,
    disks: Vec<(FileEntry, DiskKind)>,
    /// What each item's second line says, by its key.
    info: BTreeMap<ItemKey, String>,
    pub items: Vec<DesktopItem>,
    pub prefs: DesktopPreferences,
    pub displays: Vec<Display>,
    pub places: Places,
    pub nodes: Vec<Node>,
    pub labels: Labels,
    pub chosen: BTreeSet<NodeKey>,
    /// Where a range and the arrows start.
    lead: Option<NodeKey>,
    open_stacks: BTreeSet<String>,
    press: Option<Press>,
    pub band: Option<Band>,
    pub renaming: Option<Renaming>,
    /// The folder or the program a drag is over.
    pub drop_on: Option<NodeKey>,
    /// Dimmed, as they were cut.
    pub cut: BTreeSet<ItemKey>,
    /// Whether the desktop has the keyboard.
    pub active: bool,
    pub today: Today,
    /// The letters typed to find an item, and when the last one was (in milliseconds).
    typed: (String, u64),
    /// Where items on their way here will lie: their names, the display and the cell.
    awaited: Vec<(String, usize, (f32, f32))>,
    /// Chosen, and perhaps renamed, as soon as it appears.
    expected: Option<(ItemKey, bool)>,
    /// A menu or a drag is on, for what is chosen now: nothing else is chosen until it ends.
    held: bool,
    /// The displays to draw again.
    dirty: Vec<bool>,
    motion: Motion,
}

impl DesktopUi {
    pub fn new(text: TextEngine, prefs: DesktopPreferences, places: Places, today: Today) -> Self {
        Self {
            files: Vec::new(),
            disks: Vec::new(),
            info: BTreeMap::new(),
            items: Vec::new(),
            prefs: prefs.sanitize(),
            displays: Vec::new(),
            places,
            nodes: Vec::new(),
            labels: Labels::new(text),
            chosen: BTreeSet::new(),
            lead: None,
            open_stacks: BTreeSet::new(),
            press: None,
            band: None,
            renaming: None,
            drop_on: None,
            cut: BTreeSet::new(),
            active: false,
            today,
            typed: (String::new(), 0),
            awaited: Vec::new(),
            expected: None,
            held: false,
            dirty: Vec::new(),
            motion: Motion::default(),
        }
    }

    pub fn metrics(&self) -> GridMetrics {
        GridMetrics::new(&self.prefs)
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.motion.set_reduced_motion(reduced);
    }

    // What the desktop holds.

    /// Returns whether the places are to be saved, as an effect.
    pub fn set_displays(&mut self, displays: Vec<Display>) -> Vec<Effect> {
        if self.displays == displays {
            return Vec::new();
        }
        self.press = None;
        self.band = None;
        self.displays = displays;
        // Nothing glides over a display that is only just there, or of another size.
        self.motion = Motion::default();
        self.refresh_items()
    }

    pub fn set_files(&mut self, files: Vec<DesktopItem>) -> Vec<Effect> {
        self.files = files;
        self.refresh_items()
    }

    pub fn set_disks(&mut self, disks: Vec<(FileEntry, DiskKind)>) -> Vec<Effect> {
        self.disks = disks;
        self.refresh_items()
    }

    pub fn set_prefs(&mut self, prefs: DesktopPreferences) -> Vec<Effect> {
        let prefs = prefs.sanitize();
        if self.prefs == prefs {
            return Vec::new();
        }
        // From an order or the grid to places of one's own, everything stays where it lies.
        if prefs.sort_by.is_free() && prefs.sort_by != self.prefs.sort_by && !self.prefs.use_stacks {
            self.keep_places();
        }
        self.prefs = prefs;
        self.refresh_items()
    }

    /// What the line under a name says (`Show item info`).
    pub fn set_info(&mut self, key: &ItemKey, info: String) {
        if let Some(item) = self.items.iter_mut().find(|item| item.key == *key) {
            item.info = Some(info.clone());
            if self.prefs.item_info {
                self.draw_all();
            }
        }
        self.info.insert(key.clone(), info);
    }

    pub fn set_active(&mut self, active: bool) -> Vec<Effect> {
        if self.active == active {
            return Vec::new();
        }
        self.active = active;
        self.draw_all();
        if active {
            Vec::new()
        } else {
            self.end_rename(true)
        }
    }

    fn refresh_items(&mut self) -> Vec<Effect> {
        let mut items = shown_disks(&self.disks, &self.prefs);
        items.extend(self.files.iter().cloned());
        for item in &mut items {
            item.info = self.info.get(&item.key).cloned();
        }
        let before = self.places.clone();
        // What was dropped here lies where it was let go.
        if !self.awaited.is_empty() {
            let metrics = self.metrics();
            let known: BTreeSet<&ItemKey> = self.items.iter().map(|item| &item.key).collect();
            for item in items.iter().filter(|item| !known.contains(&item.key)) {
                let found = self
                    .awaited
                    .iter()
                    .position(|(awaited, ..)| came_as(&item.entry.name, awaited));
                if let Some(found) = found {
                    let (_, display, corner) = self.awaited.remove(found);
                    if let Some(display) = self.displays.get(display) {
                        self.places.put(&item.key, display, &metrics, corner);
                    }
                }
            }
        }
        self.items = items;
        self.places.tidy(&self.items);
        self.lay_out();

        self.choose_expected();
        if self.places == before {
            Vec::new()
        } else {
            vec![Effect::SavePlaces]
        }
    }

    /// Chooses the item that was waited for, once it is there.
    fn choose_expected(&mut self) {
        if self.held {
            return;
        }
        if let Some((key, rename)) = self.expected.clone() {
            let key = NodeKey::Item(key);
            if self.node(&key).is_some() {
                self.expected = None;
                self.choose_only(&key);
                if rename {
                    self.start_rename();
                }
            }
        }
    }

    /// A menu or a drag for what is chosen begins or ends: meanwhile a file that arrives is not
    /// chosen in its place.
    pub fn hold(&mut self, held: bool) {
        self.held = held;
        self.choose_expected();
    }

    /// Whether `chosen` is still what is chosen: some of it may be gone since a menu opened.
    pub fn still_chosen(&self, chosen: &BTreeSet<NodeKey>) -> bool {
        self.chosen == *chosen
    }

    /// Lays everything out again: the items, the options, the displays or the day changed.
    pub fn lay_out(&mut self) {
        self.nodes = arrange(
            &self.items,
            &self.prefs,
            &self.displays,
            &mut self.places,
            &self.open_stacks,
            self.today,
        );
        let here: BTreeSet<&NodeKey> = self.nodes.iter().map(|node| &node.key).collect();
        self.chosen.retain(|key| here.contains(key));
        for key in [&mut self.lead, &mut self.drop_on] {
            if key.as_ref().is_some_and(|key| !here.contains(key)) {
                *key = None;
            }
        }
        let renamed = self.renaming.as_ref().map(|renaming| &renaming.key);
        if renamed.is_some_and(|key| !here.contains(key)) {
            self.renaming = None;
        }
        let nodes = std::mem::take(&mut self.nodes);
        let lying = nodes
            .iter()
            .map(|node| (node.key.clone(), node.display, self.pose(node)))
            .collect();
        self.nodes = nodes;
        self.motion.lie(lying);
        self.draw_all();
    }

    /// Where a node comes to rest, on whole pixels as it is drawn then.
    fn pose(&mut self, node: &Node) -> Pose {
        let parts = self.parts(node);
        let scale = self.displays.get(node.display).map_or(1.0, |display| display.scale);
        let pixels = |rect: RectF, by: f32| {
            RectF::new(rect.x * by, rect.y * by, rect.width * by, rect.height * by)
        };
        pose(pixels(snap_rect(pixels(parts.icon, scale)), 1.0 / scale), parts.label)
    }

    /// These names will appear: they lie where they were let go, the first one at `at`.
    pub fn await_drop(&mut self, names: &[String], display: usize, at: (f32, f32)) {
        let metrics = self.metrics();
        let corner = (at.0 - metrics.cell_w * 0.5, at.1 - metrics.cell_h * 0.45);
        let rows = self.displays.get(display).map_or(1, |display| {
            (((display.area.bottom() - corner.1) / metrics.cell_h).max(1.0)) as usize
        });
        self.awaited = names
            .iter()
            .take(MOST_AWAITED)
            .enumerate()
            .map(|(n, name)| {
                let place = (
                    corner.0 - (n / rows) as f32 * metrics.cell_w,
                    corner.1 + (n % rows) as f32 * metrics.cell_h,
                );
                (name.clone(), display, place)
            })
            .collect();
    }

    /// Choose this one when it appears, and edit its name if asked to.
    pub fn expect(&mut self, key: ItemKey, rename: bool) -> Vec<Effect> {
        self.expected = Some((key, rename));
        self.refresh_items()
    }

    // What is drawn.

    pub fn draw_all(&mut self) {
        self.dirty = vec![true; self.displays.len()];
    }

    /// Draw one of them again.
    pub fn draw_one(&mut self, display: usize) {
        if let Some(dirty) = self.dirty.get_mut(display) {
            *dirty = true;
        }
    }

    /// Whether a display must be drawn again; it counts as drawn from here on.
    pub fn take_dirty(&mut self, display: usize) -> bool {
        self.dirty.get_mut(display).is_some_and(std::mem::take)
    }

    pub fn node(&self, key: &NodeKey) -> Option<&Node> {
        self.nodes.iter().find(|node| node.key == *key)
    }

    /// What a node is called.
    pub fn title(&self, node: &Node) -> String {
        match &node.kind {
            NodeKind::Item(at) => self.items[*at].label.clone(),
            NodeKind::Stack { title, .. } => title.clone(),
        }
    }

    /// The second line of a node, when the desktop shows them.
    pub fn info_of(&self, node: &Node) -> Option<String> {
        if !self.prefs.item_info {
            return None;
        }
        match &node.kind {
            NodeKind::Item(at) => self.items[*at].info.clone(),
            NodeKind::Stack { members, .. } => Some(crate::scene::count_of_items(members.len())),
        }
    }

    pub fn parts(&mut self, node: &Node) -> Parts {
        let metrics = self.metrics();
        let scale = self
            .displays
            .get(node.display)
            .map_or(1.0, |display| display.scale);
        let title = self.title(node);
        let info = self.info_of(node);
        // A chosen item shows its whole name.
        let most = if self.chosen.contains(&node.key) {
            MOST_LINES
        } else {
            2
        };
        let wide = metrics.label_w - PILL_PAD * 2.0;
        let lines = self.labels.lines(&title, wide, metrics.text, scale, most);
        let icon = metrics.icon_rect(node.at);
        let place = metrics.label_rect(node.at);
        let info_w = info.as_ref().map_or(0.0, |info| {
            self.labels.width(info, metrics.text - 1.0, scale) + PILL_PAD * 2.0
        });
        let info_h = if info.is_some() { metrics.line } else { 0.0 };
        let width = lines.width() + PILL_PAD * 2.0;
        let height = lines.lines.len() as f32 * metrics.line + PILL_EXTRA;
        let label = if metrics.label_right {
            RectF::new(
                place.x,
                icon.center_y() - (height + info_h) * 0.5,
                width,
                height,
            )
        } else {
            RectF::new(place.center_x() - width * 0.5, place.y, width, height)
        };
        let boxed = inflate(icon, ICON_PAD);
        // The line under the name is not cut, and may be the widest of all.
        let (from, to) = if metrics.label_right {
            (label.x, label.x + info_w)
        } else {
            let half = info_w * 0.5;
            (place.x.min(label.center_x() - half), label.center_x() + half)
        };
        let left = boxed.x.min(from);
        let top = boxed.y.min(label.y);
        let right = boxed.right().max(place.right()).max(label.right()).max(to);
        let bottom = boxed.bottom().max(label.bottom() + info_h);
        Parts {
            icon,
            label,
            // The shadows reach a little further.
            all: RectF::new(left - 8.0, top - 4.0, right - left + 16.0, bottom - top + 12.0),
            lines,
            moving: false,
        }
    }

    /// The same as it is right now, while it glides there.
    pub fn parts_shown(&mut self, node: &Node) -> Parts {
        let parts = self.parts(node);
        let Some([x, y, size, name_x, name_y]) = self.motion.shown(&node.key) else {
            return parts;
        };
        let icon = RectF::new(x - size * 0.5, y - size * 0.5, size, size);
        let by = (name_x - parts.label.center_x(), name_y - parts.label.y);
        let moved = |rect: RectF| RectF::new(rect.x + by.0, rect.y + by.1, rect.width, rect.height);
        // What goes with the name, and what goes with the icon.
        let (all, boxed) = (moved(parts.all), inflate(icon, ICON_PAD + 4.0));
        let (left, top) = (all.x.min(boxed.x), all.y.min(boxed.y));
        let (right, bottom) = (all.right().max(boxed.right()), all.bottom().max(boxed.bottom()));
        Parts {
            icon,
            label: moved(parts.label),
            all: RectF::new(left, top, right - left, bottom - top),
            lines: parts.lines,
            moving: true,
        }
    }

    /// Whether something glides, so that frames are to follow.
    pub fn is_moving(&self) -> bool {
        !self.motion.displays().is_empty()
    }

    /// The displays something glides on.
    pub fn moving_displays(&self) -> BTreeSet<usize> {
        self.motion.displays()
    }

    /// `dt` seconds went by since the last frame.
    pub fn tick(&mut self, dt: f32) {
        for display in self.motion.step(dt) {
            if let Some(dirty) = self.dirty.get_mut(display) {
                *dirty = true;
            }
        }
    }

    /// What is at a point. The last laid out is on top.
    pub fn hit(&mut self, display: usize, at: (f32, f32)) -> Hit {
        let inside = |rect: RectF| {
            at.0 >= rect.x && at.0 < rect.right() && at.1 >= rect.y && at.1 < rect.bottom()
        };
        let metrics = self.metrics();
        // A name in full reaches past its cell.
        let reach = metrics.cell_w.max(metrics.cell_h) + metrics.line * MOST_LINES as f32;
        for n in (0..self.nodes.len()).rev() {
            let node = &self.nodes[n];
            if node.display != display
                || (node.at.0 - at.0).abs() > reach
                || (node.at.1 - at.1).abs() > reach
            {
                continue;
            }
            let node = node.clone();
            let parts = self.parts(&node);
            if inside(inflate(parts.icon, ICON_PAD)) {
                return Hit::Icon(node.key);
            }
            if inside(parts.label) {
                return Hit::Label(node.key);
            }
        }
        Hit::Nothing
    }

    /// The item at a point whose picture may play there: none while something else is being done
    /// with the pointer.
    pub fn at_rest_under(&mut self, display: usize, at: (f32, f32)) -> Option<&DesktopItem> {
        let is_busy = self.band.is_some() || self.renaming.is_some() || self.held;
        if is_busy || self.motion.is_reduced() {
            return None;
        }
        let hit = self.hit(display, at);
        let node = self.nodes.iter().find(|node| Some(&node.key) == hit.key() && node.display == display)?;
        match node.kind {
            NodeKind::Item(item) => self.items.get(item),
            NodeKind::Stack { .. } => None,
        }
    }

    // Choosing.

    fn choose_only(&mut self, key: &NodeKey) {
        self.chosen.clear();
        self.chosen.insert(key.clone());
        self.lead = Some(key.clone());
        self.draw_all();
    }

    fn choose_none(&mut self) {
        if !self.chosen.is_empty() {
            self.chosen.clear();
            self.draw_all();
        }
        self.lead = None;
    }

    /// Whether the items lie in an order, so that there is a "between" two of them.
    fn is_ordered(&self) -> bool {
        self.prefs.use_stacks || !self.prefs.sort_by.is_free()
    }

    /// Adds everything from the last one chosen to `key`.
    fn choose_between(&mut self, key: &NodeKey) -> bool {
        let place = |key: &NodeKey| self.nodes.iter().position(|node| node.key == *key);
        let (Some(from), Some(to)) = (self.lead.as_ref().and_then(place), place(key)) else {
            return false;
        };
        let between = self.nodes[from.min(to)..=from.max(to)].iter();
        self.chosen.extend(between.map(|node| node.key.clone()));
        true
    }

    pub fn choose_all(&mut self) {
        self.chosen = self.nodes.iter().map(|node| node.key.clone()).collect();
        self.draw_all();
    }

    /// The items chosen, in the order they lie; a closed stack stands for all of its files.
    pub fn chosen_items(&self) -> Vec<&DesktopItem> {
        let mut out: Vec<&DesktopItem> = Vec::new();
        for node in &self.nodes {
            if !self.chosen.contains(&node.key) {
                continue;
            }
            match &node.kind {
                NodeKind::Item(at) => out.push(&self.items[*at]),
                NodeKind::Stack { members, .. } => {
                    out.extend(members.iter().map(|&at| &self.items[at]));
                }
            }
        }
        let mut seen = BTreeSet::new();
        out.retain(|item| seen.insert(&item.key));
        out
    }

    /// The paths chosen, without disks, which are no files of the desktop.
    pub fn chosen_files(&self) -> Vec<PathBuf> {
        self.chosen_items()
            .into_iter()
            .filter(|item| item.disk.is_none())
            .map(|item| item.path().clone())
            .collect()
    }

    fn chosen_paths(&self) -> Vec<PathBuf> {
        self.chosen_items()
            .into_iter()
            .map(|item| item.path().clone())
            .collect()
    }

    /// What Quick Look goes through: the chosen items, or with one chosen, the whole desktop
    /// from that one on.
    fn paths_to_look_at(&self) -> Vec<PathBuf> {
        let chosen = self.chosen_paths();
        let [only] = &chosen[..] else {
            return chosen;
        };
        let mut all: Vec<PathBuf> = self
            .nodes
            .iter()
            .filter_map(|node| match node.kind {
                NodeKind::Item(at) => Some(self.items[at].path().clone()),
                NodeKind::Stack { .. } => None,
            })
            .collect();
        match all.iter().position(|path| path == only) {
            Some(at) => all.rotate_left(at),
            None => return chosen,
        }
        all.truncate(MOST_LOOKED_AT);
        all
    }

    fn toggle_stack(&mut self, id: &str, all: bool) {
        let open = !self.open_stacks.contains(id);
        if all {
            self.open_stacks.clear();
            if open {
                self.open_stacks
                    .extend(self.nodes.iter().filter_map(|node| match &node.key {
                        NodeKey::Stack(id) => Some(id.clone()),
                        NodeKey::Item(_) => None,
                    }));
            }
        } else if open {
            self.open_stacks.insert(id.to_string());
        } else {
            self.open_stacks.remove(id);
        }
        self.lay_out();
    }

    // The pointer.

    pub fn pointer_down(
        &mut self,
        display: usize,
        at: (f32, f32),
        mods: Mods,
        clicks: u8,
    ) -> Vec<Effect> {
        let mut effects = vec![Effect::NoRename];
        if self.renaming.is_some() {
            if self.click_name(display, at, clicks) {
                return effects;
            }
            effects.extend(self.end_rename(true));
        }
        let hit = self.hit(display, at);
        self.typed.0.clear();
        let Some(key) = hit.key().cloned() else {
            let before = if mods.ctrl || mods.shift {
                self.chosen.clone()
            } else {
                self.choose_none();
                BTreeSet::new()
            };
            self.press = Some(Press {
                display,
                at,
                hit,
                renames: false,
                narrows: false,
                before,
                dragging: false,
            });
            effects.push(Effect::Capture(true));
            return effects;
        };
        // Alt opens or closes every stack at once.
        if let NodeKey::Stack(id) = &key
            && mods.alt
        {
            self.toggle_stack(id, true);
            return effects;
        }
        if clicks >= 2 && mods.none() && matches!(key, NodeKey::Item(_)) {
            self.press = None;
            self.choose_only(&key);
            effects.push(Effect::Open(self.chosen_paths()));
            return effects;
        }
        let was_chosen = self.chosen.contains(&key);
        let alone = was_chosen && self.chosen.len() == 1;
        if mods.shift && self.is_ordered() && self.choose_between(&key) {
            self.draw_all();
        } else if mods.ctrl || mods.shift {
            if was_chosen {
                self.chosen.remove(&key);
            } else {
                self.chosen.insert(key.clone());
                self.lead = Some(key);
            }
            self.draw_all();
        } else if !was_chosen {
            self.choose_only(&key);
        }
        self.press = Some(Press {
            display,
            at,
            renames: alone && mods.none() && matches!(hit, Hit::Label(_)),
            narrows: was_chosen && mods.none(),
            hit,
            before: BTreeSet::new(),
            dragging: false,
        });
        effects.push(Effect::Capture(true));
        effects
    }

    pub fn pointer_move(&mut self, display: usize, at: (f32, f32)) -> Vec<Effect> {
        let Some(press) = &mut self.press else {
            return Vec::new();
        };
        let far = (at.0 - press.at.0).hypot(at.1 - press.at.1) >= DRAG_START;
        if press.hit == Hit::Nothing {
            // The band stays on the display it started on.
            if display != press.display || (!far && self.band.is_none()) {
                return Vec::new();
            }
            press.dragging = true;
            let band = Band {
                display,
                from: press.at,
                to: at,
            };
            let before = press.before.clone();
            self.band = Some(band);
            self.choose_band(band.rect(), display, &before);
            self.dirty.resize(self.displays.len(), false);
            if let Some(dirty) = self.dirty.get_mut(display) {
                *dirty = true;
            }
            return Vec::new();
        }
        // An item Ctrl just took out of the choice is not dragged.
        let held = press.hit.key().is_some_and(|key| self.chosen.contains(key));
        if !far || press.dragging || !held {
            return Vec::new();
        }
        // The press lives on: it says where the drag was picked up, until `drag_ended`.
        press.dragging = true;
        vec![
            Effect::NoRename,
            Effect::Capture(false),
            Effect::Drag {
                paths: self.chosen_files(),
            },
        ]
    }

    fn choose_band(&mut self, band: RectF, display: usize, before: &BTreeSet<NodeKey>) {
        let mut under = BTreeSet::new();
        for n in 0..self.nodes.len() {
            if self.nodes[n].display != display {
                continue;
            }
            let node = self.nodes[n].clone();
            let parts = self.parts(&node);
            let meets = |rect: RectF| {
                rect.x < band.right()
                    && band.x < rect.right()
                    && rect.y < band.bottom()
                    && band.y < rect.bottom()
            };
            if meets(parts.icon) || meets(parts.label) {
                under.insert(node.key);
            }
        }
        // Over items chosen before, a band with Ctrl or Shift takes them out.
        self.chosen = before.symmetric_difference(&under).cloned().collect();
    }

    pub fn pointer_up(&mut self) -> Vec<Effect> {
        let Some(press) = self.press.take() else {
            return Vec::new();
        };
        let mut effects = vec![Effect::Capture(false)];
        if self.band.take().is_some() {
            self.lead = self.chosen.first().cloned();
            self.draw_all();
            return effects;
        }
        if press.dragging {
            return effects;
        }
        let Some(key) = press.hit.key() else {
            if press.before.is_empty() && self.prefs.click_reveals {
                effects.push(Effect::RevealDesktop);
            }
            return effects;
        };
        match key {
            // A stack opens and closes with one click.
            NodeKey::Stack(id) if self.chosen.contains(key) && self.chosen.len() == 1 => {
                self.toggle_stack(id, false);
            }
            _ if press.narrows && self.chosen.len() > 1 => self.choose_only(key),
            _ if press.renames && self.can_rename() => effects.push(Effect::RenameSoon),
            _ => {}
        }
        effects
    }

    /// The capture was lost, or the desktop went away under a press.
    pub fn pointer_cancel(&mut self) {
        if self.band.take().is_some() {
            self.press = None;
            self.draw_all();
        } else if self.press.as_ref().is_some_and(|press| !press.dragging) {
            self.press = None;
        }
    }

    /// The system's drag this desktop started is over, wherever it ended.
    pub fn drag_ended(&mut self) {
        self.press = None;
        self.drop_on = None;
        self.draw_all();
    }

    /// Where the drag was picked up, for the picture that follows the pointer.
    pub fn picked_up_at(&self) -> Option<(usize, (f32, f32))> {
        self.press.as_ref().map(|press| (press.display, press.at))
    }

    /// Opens the menu for what is at a point, as a right click does.
    pub fn menu_at(&mut self, display: usize, at: (f32, f32)) -> Vec<Effect> {
        let mut effects = vec![Effect::NoRename];
        effects.extend(self.end_rename(true));
        self.press = None;
        self.band = None;
        let hit = self.hit(display, at);
        match hit.key() {
            None => self.choose_none(),
            Some(key) if !self.chosen.contains(key) => self.choose_only(key),
            Some(_) => {}
        }
        effects.push(Effect::Menu {
            kind: self.menu_kind(),
            display,
            at,
        });
        effects
    }

    /// The menu for what is chosen. That of a stack is the one of all its files.
    fn menu_kind(&self) -> MenuKind {
        let chosen = self.chosen_items();
        match chosen[..] {
            [] => MenuKind::Desktop,
            [item] if item.disk.is_some() => MenuKind::Disk {
                name: item.label.clone(),
                ejects: item.disk.is_some_and(DiskKind::ejects),
            },
            [item] if item.entry.is_dir => MenuKind::Folder {
                tags: item.entry.tags.clone(),
                name: item.label.clone(),
            },
            [item] => MenuKind::File {
                path: item.path().clone(),
                tags: item.entry.tags.clone(),
                name: item.label.clone(),
            },
            _ => MenuKind::Several {
                files: chosen.iter().filter(|item| item.disk.is_none()).count(),
                // Only a tag all of them have is ticked.
                tags: TagColor::ALL
                    .into_iter()
                    .filter(|tag| chosen.iter().all(|item| item.entry.tags.contains(tag)))
                    .collect(),
            },
        }
    }

    /// What a menu's entry does to what is chosen. The platform does the ones that need more
    /// than that (`Open With`, tags, `Compress`…) itself.
    pub fn act(&mut self, action: &MenuAction) -> Vec<Effect> {
        let files = self.chosen_files();
        let some = |effect: fn(Vec<PathBuf>) -> Effect, files: Vec<PathBuf>| {
            if files.is_empty() {
                Vec::new()
            } else {
                vec![effect(files)]
            }
        };
        let mut prefs = self.prefs;
        match action {
            MenuAction::NewFolder => vec![Effect::NewFolder],
            MenuAction::NewFolderWith => some(Effect::NewFolderWith, files),
            MenuAction::Open => some(Effect::Open, self.chosen_paths()),
            MenuAction::Trash => some(Effect::Trash, files),
            MenuAction::Duplicate => some(Effect::Duplicate, files),
            MenuAction::Copy => some(|paths| Effect::Copy { paths, cut: false }, files),
            MenuAction::Paste => vec![Effect::Paste { moving: false }],
            MenuAction::QuickLook => some(Effect::QuickLook, self.paths_to_look_at()),
            MenuAction::GetInfo => some(Effect::GetInfo, self.chosen_paths()),
            MenuAction::Eject => some(Effect::Eject, self.chosen_paths()),
            MenuAction::Undo => vec![Effect::Undo],
            MenuAction::Redo => vec![Effect::Redo],
            MenuAction::ViewOptions => vec![Effect::ViewOptions],
            MenuAction::Rename => {
                self.start_rename();
                Vec::new()
            }
            MenuAction::UseStacks => {
                prefs.use_stacks = !prefs.use_stacks;
                self.choose_prefs(prefs)
            }
            MenuAction::StackBy(by) => {
                prefs.stack_by = *by;
                prefs.use_stacks = true;
                self.choose_prefs(prefs)
            }
            MenuAction::SortBy(by) => {
                prefs.sort_by = *by;
                self.choose_prefs(prefs)
            }
            MenuAction::CleanUp => self.clean_up(None, false),
            MenuAction::CleanUpChosen => self.clean_up(None, true),
            MenuAction::CleanUpBy(by) => self.clean_up(Some(*by), false),
            _ => Vec::new(),
        }
    }

    fn choose_prefs(&mut self, prefs: DesktopPreferences) -> Vec<Effect> {
        let mut effects = self.set_prefs(prefs);
        effects.push(Effect::SetPrefs(self.prefs));
        effects
    }

    /// Writes down where everything lies now.
    fn keep_places(&mut self) {
        let metrics = self.metrics();
        for node in &self.nodes {
            if let (NodeKind::Item(at), Some(display)) =
                (&node.kind, self.displays.get(node.display))
            {
                self.places
                    .put(&self.items[*at].key, display, &metrics, node.at);
            }
        }
    }

    fn clean_up(&mut self, by: Option<DesktopSort>, only_chosen: bool) -> Vec<Effect> {
        if !self.prefs.sort_by.is_free() || self.prefs.use_stacks {
            return Vec::new();
        }
        let chosen = &self.chosen;
        let is_chosen =
            |key: &ItemKey| !only_chosen || chosen.contains(&NodeKey::Item(key.clone()));
        clean_up(
            &self.items,
            &self.nodes,
            &self.prefs,
            &self.displays,
            &mut self.places,
            by,
            &is_chosen,
        );
        self.lay_out();
        vec![Effect::SavePlaces]
    }

    // Dropping.

    /// A drag is over the desktop. `own` when it started here. Returns what a drop would do, and
    /// rings the folder under it.
    pub fn drag_over(&mut self, display: usize, at: (f32, f32), own: bool) -> DropPlan {
        let key = self.hit(display, at).key().cloned();
        let onto = key.and_then(|key| {
            if own && self.chosen.contains(&key) {
                return None;
            }
            let NodeKind::Item(item) = self.node(&key)?.kind else {
                return None;
            };
            let item = &self.items[item];
            item.takes_drops().then(|| (key, item.path().clone()))
        });
        // Disks are only moved about.
        let only_disks = own && self.chosen_files().is_empty();
        let (ring, plan) = match onto {
            Some((key, path)) if !only_disks => (Some(key), DropPlan::Onto(path)),
            _ if own => (None, DropPlan::Placed),
            _ => (None, DropPlan::Desktop),
        };
        if self.drop_on != ring {
            self.drop_on = ring;
            self.draw_all();
        }
        plan
    }

    pub fn drag_left(&mut self) {
        if self.drop_on.take().is_some() {
            self.draw_all();
        }
    }

    /// The drag was let go here. Items of the desktop itself are moved at once; for the rest the
    /// platform follows the plan.
    pub fn dropped(&mut self, display: usize, at: (f32, f32), own: bool) -> (DropPlan, Vec<Effect>) {
        let plan = self.drag_over(display, at, own);
        self.drop_on = None;
        self.draw_all();
        if plan != DropPlan::Placed {
            return (plan, Vec::new());
        }
        let (Some(press), Some(to)) = (self.press.take(), self.displays.get(display)) else {
            return (DropPlan::Refuse, Vec::new());
        };
        // In an order or in stacks, nothing stays where it is put, but the display can change.
        if self.prefs.use_stacks || (!self.prefs.sort_by.is_free() && display == press.display) {
            return (DropPlan::Refuse, Vec::new());
        }
        let moved = (at.0 - press.at.0, at.1 - press.at.1);
        let metrics = self.metrics();
        let mut let_go = Vec::new();
        for node in &self.nodes {
            if let NodeKind::Item(item) = node.kind
                && self.chosen.contains(&node.key)
            {
                let corner = (node.at.0 + moved.0, node.at.1 + moved.1);
                self.places.put(&self.items[item].key, to, &metrics, corner);
                let_go.push(Node { display, at: corner, ..node.clone() });
            }
        }
        // They go to their cells from where they were let go, not from where they lay.
        for node in let_go {
            let pose = self.pose(&node);
            self.motion.put(&node.key, display, pose);
        }
        self.lay_out();
        (DropPlan::Placed, vec![Effect::SavePlaces])
    }

    // Renaming.

    fn can_rename(&self) -> bool {
        self.chosen.len() == 1
            && matches!(self.chosen.first(), Some(NodeKey::Item(_)))
            && self
                .chosen_items()
                .first()
                .is_some_and(|item| item.disk.is_none())
    }

    /// A slow second click on a name was one: edit it.
    pub fn rename_due(&mut self) {
        if self.press.is_none() && self.active {
            self.start_rename();
        }
    }

    pub fn start_rename(&mut self) {
        if !self.can_rename() {
            return;
        }
        let item = self.chosen_items()[0];
        // What is edited is the name that shows; what it hides is put back at the end.
        let mut shown = item.entry.clone();
        shown.name.clone_from(&item.label);
        self.renaming = Some(Renaming {
            key: NodeKey::Item(item.key.clone()),
            from: item.path().clone(),
            state: RenameState::for_entry(0, &shown),
        });
        self.draw_all();
    }

    /// Where the name being edited is: its display and its field.
    pub fn rename_field(&mut self) -> Option<(usize, RectF)> {
        let renaming = self.renaming.as_ref()?;
        let text = renaming.state.field.text().to_string();
        let node = self.node(&renaming.key)?.clone();
        let metrics = self.metrics();
        let shown = self.displays.get(node.display)?;
        let (scale, width) = (shown.scale, shown.width);
        let wide = self.labels.width(&text, self.prefs.text_size, scale) + FIELD_PAD * 2.0;
        let wide = wide.clamp(56.0, metrics.label_w.max(150.0));
        let height = metrics.line + 5.0;
        let label = self.parts(&node).label;
        let y = label.y - 1.0;
        let x = if metrics.label_right {
            label.x
        } else {
            // The first column is close to the edge.
            (label.center_x() - wide * 0.5).min(width - wide - 6.0)
        };
        Some((node.display, RectF::new(x.max(6.0), y, wide, height)))
    }

    /// A click in the name being edited: the caret goes there, or all of it is marked by two.
    /// Returns whether the click was in it.
    fn click_name(&mut self, display: usize, at: (f32, f32), clicks: u8) -> bool {
        let Some((on, field)) = self.rename_field() else {
            return false;
        };
        if on != display || !inflate(field, 3.0).contains(at.0, at.1) {
            return false;
        }
        let scale = self.displays[display].scale;
        let Some(renaming) = &mut self.renaming else {
            return false;
        };
        if clicks >= 2 {
            renaming.state.select_all();
            self.draw_all();
            return true;
        }
        let letters: Vec<char> = renaming.state.field.text().chars().collect();
        // A name longer than its field is shown from where its caret is.
        let size = self.prefs.text_size;
        let mut width_of = |count: usize| {
            let text: String = letters[..count].iter().collect();
            self.labels.width(&text, size, scale)
        };
        let shown_to = width_of(renaming.state.field.cursor().min(letters.len()));
        let hidden = (shown_to - (field.width - FIELD_PAD * 2.0)).max(0.0);
        let x = at.0 - field.x - FIELD_PAD * 0.7 + hidden;
        let place = (0..=letters.len())
            .min_by(|&a, &b| (width_of(a) - x).abs().total_cmp(&(width_of(b) - x).abs()))
            .unwrap_or_default();
        renaming.state.field.move_to(place, false);
        self.draw_all();
        true
    }

    /// Puts text from the clipboard into the name being edited: its first line, without what a
    /// name cannot hold.
    pub fn paste_text(&mut self, text: &str) {
        for letter in text.lines().next().unwrap_or_default().chars() {
            self.letter(letter, 0);
        }
    }

    /// Ends the edit, keeping the new name or not.
    pub fn end_rename(&mut self, keep: bool) -> Vec<Effect> {
        let Some(renaming) = self.renaming.take() else {
            return Vec::new();
        };
        self.draw_all();
        let item = self
            .items
            .iter()
            .find(|item| NodeKey::Item(item.key.clone()) == renaming.key);
        let name = renaming.state.field.text().trim().to_string();
        let Some(item) = item.filter(|item| keep && !name.is_empty() && name != item.label) else {
            return Vec::new();
        };
        // What the name that shows leaves out: `.lnk`, or an extension the user hides. A name
        // the system translates is no part of the real one, but its extension is still hidden.
        let extension = &item.entry.extension;
        let dotted = format!(".{extension}");
        let shows_it = item.label.to_lowercase().ends_with(&dotted);
        let hidden = match item.entry.name.strip_prefix(item.label.as_str()) {
            Some(rest) => rest.to_string(),
            None if !extension.is_empty() && !shows_it => dotted,
            None => String::new(),
        };
        vec![Effect::Rename {
            from: renaming.from,
            to: format!("{name}{hidden}"),
        }]
    }

    /// It is called this now: it stays where it is, and chosen.
    pub fn renamed(&mut self, from: &ItemKey, to: &ItemKey) {
        self.places.renamed(from, to);
        if self.chosen.remove(&NodeKey::Item(from.clone())) {
            self.expected = Some((to.clone(), false));
        }
    }

    // The keyboard.

    /// A letter typed: into the name being edited, or to find an item by its name.
    pub fn letter(&mut self, letter: char, now_ms: u64) {
        if letter.is_control() {
            return;
        }
        if let Some(renaming) = &mut self.renaming {
            if !r#"\/:*?"<>|"#.contains(letter) {
                renaming.state.insert_char(letter);
                self.draw_all();
            }
            return;
        }
        if now_ms.saturating_sub(self.typed.1) > 1_000 {
            self.typed.0.clear();
        }
        if letter == ' ' && self.typed.0.is_empty() {
            return;
        }
        self.typed.1 = now_ms;
        self.typed.0.extend(letter.to_lowercase());
        let typed = self.typed.0.as_str();
        let mut names: Vec<(String, &NodeKey)> = self
            .nodes
            .iter()
            .map(|node| (self.title(node).to_lowercase(), &node.key))
            .collect();
        names.sort();
        // The first that starts with it, or else the first after it.
        let found = names
            .iter()
            .find(|(name, _)| name.starts_with(typed))
            .or_else(|| names.iter().find(|(name, _)| name.as_str() >= typed))
            .or(names.last())
            .map(|(_, key)| (*key).clone());
        if let Some(key) = found {
            self.choose_only(&key);
        }
    }

    /// Whether letters are being typed to find an item, so that a space belongs to them.
    pub fn is_typing(&self, now_ms: u64) -> bool {
        self.renaming.is_some()
            || (!self.typed.0.is_empty() && now_ms.saturating_sub(self.typed.1) <= 1_000)
    }

    pub fn key(&mut self, key: Key, mods: Mods) -> Vec<Effect> {
        if self.renaming.is_some() {
            return self.rename_key(key, mods);
        }
        let files = self.chosen_files();
        let action = match key {
            Key::Down if mods.ctrl => MenuAction::Open,
            Key::Up | Key::Down | Key::Left | Key::Right => {
                self.step(key, mods.shift);
                return Vec::new();
            }
            Key::Home | Key::End | Key::Tab => {
                self.step_name(key, mods.shift);
                return Vec::new();
            }
            Key::Escape => {
                self.typed.0.clear();
                self.choose_none();
                return Vec::new();
            }
            Key::Menu => return self.menu_from_keyboard(),
            Key::F5 => return vec![Effect::Refresh],
            Key::Delete if mods.shift && !files.is_empty() => {
                return vec![Effect::DeleteForGood(files)];
            }
            Key::Letter('a') if mods.ctrl => {
                self.choose_all();
                return Vec::new();
            }
            Key::Letter('x') if mods.ctrl && !files.is_empty() => {
                return vec![Effect::Copy {
                    paths: files,
                    cut: true,
                }];
            }
            Key::Letter('v') if mods.ctrl => return vec![Effect::Paste { moving: mods.alt }],
            Key::Enter if mods.alt => MenuAction::GetInfo,
            Key::Enter => MenuAction::Open,
            Key::F2 => MenuAction::Rename,
            Key::Space => MenuAction::QuickLook,
            Key::Delete => MenuAction::Trash,
            Key::Backspace if mods.ctrl => MenuAction::Trash,
            Key::Letter(letter) if mods.ctrl => match letter {
                'c' => MenuAction::Copy,
                'd' => MenuAction::Duplicate,
                'e' => MenuAction::Eject,
                'i' => MenuAction::GetInfo,
                'j' => MenuAction::ViewOptions,
                'n' if mods.shift => MenuAction::NewFolder,
                'o' => MenuAction::Open,
                'y' => MenuAction::Redo,
                'z' if mods.shift => MenuAction::Redo,
                'z' => MenuAction::Undo,
                _ => return Vec::new(),
            },
            Key::Letter(_) | Key::Backspace => return Vec::new(),
        };
        self.act(&action)
    }

    fn rename_key(&mut self, key: Key, mods: Mods) -> Vec<Effect> {
        let Some(renaming) = &mut self.renaming else {
            return Vec::new();
        };
        let state = &mut renaming.state;
        match key {
            Key::Enter | Key::Tab => return self.end_rename(true),
            Key::Escape => return self.end_rename(false),
            Key::Backspace => state.backspace(),
            Key::Delete => state.delete_forward(),
            Key::Left => state.move_left(),
            Key::Right => state.move_right(),
            Key::Home | Key::Up => state.move_home(),
            Key::End | Key::Down => state.move_end(),
            Key::Letter('a') if mods.ctrl => state.select_all(),
            Key::Letter('v') if mods.ctrl => return vec![Effect::PasteText],
            Key::Letter(letter @ ('c' | 'x')) if mods.ctrl => {
                let Some((a, b)) = state.field.selection() else {
                    return Vec::new();
                };
                let (from, to) = (a.min(b), a.max(b));
                let text = state
                    .field
                    .text()
                    .chars()
                    .skip(from)
                    .take(to.saturating_sub(from))
                    .collect();
                if letter == 'x' {
                    state.field.delete_back(false);
                    self.draw_all();
                }
                return vec![Effect::CopyText(text)];
            }
            _ => return Vec::new(),
        }
        self.draw_all();
        Vec::new()
    }

    fn menu_from_keyboard(&mut self) -> Vec<Effect> {
        let on = self
            .lead
            .as_ref()
            .filter(|key| self.chosen.contains(key))
            .or_else(|| self.chosen.first())
            .and_then(|key| self.node(key));
        let (display, rect) = match on {
            Some(node) => (node.display, self.metrics().icon_rect(node.at)),
            None => {
                let Some(display) = self.displays.iter().position(|display| display.main) else {
                    return Vec::new();
                };
                (display, self.displays[display].area)
            }
        };
        vec![Effect::Menu {
            kind: self.menu_kind(),
            display,
            at: (rect.center_x(), rect.center_y()),
        }]
    }

    /// To the nearest item in a direction. Shift keeps the ones passed.
    fn step(&mut self, key: Key, extend: bool) {
        let from = self
            .lead
            .as_ref()
            .or_else(|| self.chosen.first())
            .and_then(|key| self.node(key));
        let Some(from) = from else {
            if let Some(first) = self.nodes.first().map(|node| node.key.clone()) {
                self.choose_only(&first);
            }
            return;
        };
        let (x, y) = from.at;
        let next = self
            .nodes
            .iter()
            .filter(|node| node.display == from.display && node.key != from.key)
            .filter_map(|node| {
                let (dx, dy) = (node.at.0 - x, node.at.1 - y);
                let (ahead, aside) = match key {
                    Key::Up => (-dy, dx),
                    Key::Down => (dy, dx),
                    Key::Left => (-dx, dy),
                    _ => (dx, dy),
                };
                // Straight ahead first: something aside counts as twice as far.
                (ahead > 1.0).then(|| (ahead + aside.abs() * 2.0, node.key.clone()))
            })
            .min_by(|(a, _), (b, _)| a.total_cmp(b))
            .map(|(_, key)| key);
        if let Some(next) = next {
            self.step_to(next, extend);
        }
    }

    /// `Tab` goes through the names in order, `Home` and `End` to the first and the last placed.
    fn step_name(&mut self, key: Key, back: bool) {
        if key != Key::Tab {
            let node = if key == Key::Home {
                self.nodes.first()
            } else {
                self.nodes.last()
            };
            if let Some(key) = node.map(|node| node.key.clone()) {
                self.step_to(key, false);
            }
            return;
        }
        let mut names: Vec<(String, NodeKey)> = self
            .nodes
            .iter()
            .map(|node| (self.title(node), node.key.clone()))
            .collect();
        names.sort_by(|(a, x), (b, y)| compare_natural(a, b).then_with(|| x.cmp(y)));
        let count = names.len();
        if count == 0 {
            return;
        }
        let at = self
            .lead
            .as_ref()
            .and_then(|lead| names.iter().position(|(_, key)| key == lead));
        let next = match (at, back) {
            (None, false) => 0,
            (None, true) => count - 1,
            (Some(at), false) => (at + 1) % count,
            (Some(at), true) => (at + count - 1) % count,
        };
        let key = names.swap_remove(next).1;
        self.step_to(key, false);
    }

    fn step_to(&mut self, key: NodeKey, extend: bool) {
        if extend {
            self.chosen.insert(key.clone());
            self.lead = Some(key);
            self.draw_all();
        } else {
            self.choose_only(&key);
        }
    }
}

/// Whether a file called `name` is the one awaited as `awaited`: the system may have added a
/// number or a word before the extension so as not to replace another.
fn came_as(name: &str, awaited: &str) -> bool {
    let cut = |text: &str| -> (String, String) {
        let text = text.to_lowercase();
        match text.rsplit_once('.') {
            Some((stem, ext)) => (stem.to_string(), ext.to_string()),
            None => (text, String::new()),
        }
    };
    let ((stem, ext), (wanted, wanted_ext)) = (cut(name), cut(awaited));
    ext == wanted_ext && stem.starts_with(&wanted)
}

#[cfg(test)]
#[path = "ui_tests.rs"]
mod tests;
