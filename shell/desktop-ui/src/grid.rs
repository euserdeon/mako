//! Where things lie: the grid that fills from the top right corner down, and the places the
//! user gave the items. All in points (DIPs), local to the display.

use std::collections::HashMap;

use mako_ui::RectF;
use serde::{Deserialize, Serialize};
use shell_core::{DesktopPreferences, DesktopSort};

use crate::items::{DesktopItem, DiskKind, ItemKey, is_disk_shown, sort_places};
use crate::stacks::{Pile, Today, gather};

/// A display the desktop is on.
#[derive(Debug, Clone, PartialEq)]
pub struct Display {
    /// The system's name for it, which stays from one start to the next.
    pub id: String,
    pub width: f32,
    pub height: f32,
    /// What the menu bar and the Dock leave free.
    pub area: RectF,
    pub scale: f32,
    pub main: bool,
}

/// The sizes of a grid with these view options.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridMetrics {
    pub cell_w: f32,
    pub cell_h: f32,
    pub icon: f32,
    pub text: f32,
    pub line: f32,
    /// How wide a name may be.
    pub label_w: f32,
    pub label_right: bool,
    pub info: bool,
}

/// Between the area's edges and the first cells: the first icon is centred 67 points from the
/// right edge, and its box starts some 9 under the menu bar.
const MARGIN_X: f32 = 5.0;
const MARGIN_Y: f32 = 1.0;
/// Between an icon's box and its name.
pub const LABEL_GAP: f32 = 2.0;
/// A name's pill is this much taller than its lines.
pub const PILL_EXTRA: f32 = 1.5;
/// How far the box behind a chosen icon reaches past it.
pub const ICON_PAD: f32 = 4.0;
/// Between an icon and the name at its right.
const SIDE_GAP: f32 = 6.0;

impl GridMetrics {
    pub fn new(prefs: &DesktopPreferences) -> Self {
        let icon = prefs.icon_size;
        let text = prefs.text_size;
        let line = text * 1.29;
        // Finder's own setting goes from 1 to 100, and is 54 on a new Mac. There, with icons of
        // 64 points, the rows of the desktop are 112 points apart and the columns 124.
        let spacing = 1.0 + prefs.grid_spacing * 99.0;
        let lines = if prefs.item_info { 3.0 } else { 2.0 };
        if prefs.label_right {
            let label_w = text * 8.0 + spacing * 0.6;
            let content = (icon + ICON_PAD * 2.0).max(line * lines);
            return Self {
                cell_w: (ICON_PAD + icon + ICON_PAD + SIDE_GAP + label_w + 8.0).round(),
                cell_h: (content + spacing * 0.35).round(),
                icon,
                text,
                line,
                label_w: label_w.round(),
                label_right: true,
                info: prefs.item_info,
            };
        }
        // Two lines of a name never touch the icon below.
        let least_h = icon + ICON_PAD * 2.0 + LABEL_GAP + line * lines + PILL_EXTRA;
        let cell_w = (icon + spacing + 6.0).max(text * 6.5).round();
        Self {
            cell_w,
            cell_h: (icon + spacing - 6.0).max(least_h).round(),
            icon,
            text,
            line,
            label_w: cell_w - 8.0,
            label_right: false,
            info: prefs.item_info,
        }
    }

    /// The icon of the cell whose top left corner is `at`.
    pub fn icon_rect(&self, at: (f32, f32)) -> RectF {
        if self.label_right {
            return RectF::new(
                at.0 + ICON_PAD,
                at.1 + (self.cell_h - self.icon) * 0.5,
                self.icon,
                self.icon,
            );
        }
        let lines = if self.info { 3.0 } else { 2.0 };
        let content = self.icon + ICON_PAD * 2.0 + LABEL_GAP + self.line * lines + PILL_EXTRA;
        RectF::new(
            at.0 + (self.cell_w - self.icon) * 0.5,
            at.1 + ((self.cell_h - content) * 0.5).max(0.0) + ICON_PAD,
            self.icon,
            self.icon,
        )
    }

    /// Where the name goes: its first line starts at the top under an icon, and beside one the
    /// lines are centred by whoever draws them.
    pub fn label_rect(&self, at: (f32, f32)) -> RectF {
        let icon = self.icon_rect(at);
        let lines = if self.info { 3.0 } else { 2.0 };
        if self.label_right {
            return RectF::new(
                icon.right() + ICON_PAD + SIDE_GAP,
                at.1,
                self.label_w,
                self.cell_h,
            );
        }
        RectF::new(
            at.0 + (self.cell_w - self.label_w) * 0.5,
            icon.bottom() + ICON_PAD + LABEL_GAP,
            self.label_w,
            self.line * lines + PILL_EXTRA,
        )
    }
}

/// The cells of one display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Grid {
    pub metrics: GridMetrics,
    pub area: RectF,
    pub columns: usize,
    pub rows: usize,
}

impl Grid {
    pub fn new(metrics: GridMetrics, area: RectF) -> Self {
        let fit = |space: f32, cell: f32| ((space / cell).floor() as usize).max(1);
        Self {
            metrics,
            area,
            columns: fit(area.width - MARGIN_X * 2.0, metrics.cell_w),
            rows: fit(area.height - MARGIN_Y, metrics.cell_h),
        }
    }

    pub fn cells(&self) -> usize {
        self.columns * self.rows
    }

    /// The top left corner of the `n`th cell, down the columns from the right. Past the last one
    /// they start again a little aside, so that nothing is ever out of reach.
    pub fn cell(&self, n: usize) -> (f32, f32) {
        let pass = (n / self.cells()).min(4) as f32;
        let n = n % self.cells();
        let (column, row) = (n / self.rows, n % self.rows);
        (
            self.area.right() - MARGIN_X - (column + 1) as f32 * self.metrics.cell_w - pass * 12.0,
            self.area.y + MARGIN_Y + row as f32 * self.metrics.cell_h + pass * 12.0,
        )
    }

    /// The column, from the right, and the row of a cell.
    fn place_of(&self, n: usize) -> [u16; 2] {
        let n = n % self.cells();
        [n / self.rows, n % self.rows].map(|n| n.min(usize::from(u16::MAX)) as u16)
    }

    /// The cell at a column and a row, if there are as many.
    fn cell_at(&self, [column, row]: [u16; 2]) -> Option<usize> {
        let (column, row) = (usize::from(column), usize::from(row));
        (column < self.columns && row < self.rows).then_some(column * self.rows + row)
    }

    /// Where the cell at a column and a row would be, also past the last ones.
    fn corner_at(&self, [column, row]: [u16; 2]) -> (f32, f32) {
        (
            self.area.right() - MARGIN_X - (f32::from(column) + 1.0) * self.metrics.cell_w,
            self.area.y + MARGIN_Y + f32::from(row) * self.metrics.cell_h,
        )
    }

    /// The cells by how near they are to a cell put at `at`.
    fn nearest_free(&self, at: (f32, f32), taken: &[bool]) -> Option<usize> {
        (0..self.cells()).filter(|&n| !taken[n]).min_by(|&a, &b| {
            let far = |n| {
                let (x, y) = self.cell(n);
                (x - at.0).powi(2) + (y - at.1).powi(2)
            };
            far(a).total_cmp(&far(b))
        })
    }

    /// Keeps a cell inside the display, whatever it was when the place was chosen.
    fn inside(&self, at: (f32, f32)) -> (f32, f32) {
        let (w, h) = (self.metrics.cell_w, self.metrics.cell_h);
        let most_x = (self.area.right() - w).max(self.area.x);
        let most_y = (self.area.bottom() - h).max(self.area.y);
        (
            at.0.clamp(self.area.x, most_x),
            at.1.clamp(self.area.y, most_y),
        )
    }
}

/// Where the user left an item: how far its cell's centre is from the top right corner of what
/// the display leaves free, so that it stays put when the display grows or the Dock moves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Spot {
    pub display: String,
    pub right: f32,
    pub top: f32,
    /// The column and the row it has while items snap to the grid, which counts then: with larger
    /// icons the cells are elsewhere, and each item stays in its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cell: Option<[u16; 2]>,
}

/// The user's places, kept by Mako in a file of its own. Explorer's are never touched.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Places {
    #[serde(default)]
    spots: HashMap<String, Spot>,
}

/// The most places remembered, for items that have left the desktop too.
const MOST_PLACES: usize = 4_000;

impl Places {
    pub fn from_json(text: &str) -> Self {
        let mut places: Self = serde_json::from_str(text).unwrap_or_default();
        places
            .spots
            .retain(|_, spot| spot.right.is_finite() && spot.top.is_finite());
        places
    }

    pub fn to_json(&self) -> String {
        // Sorted, so that the same places always make the same file.
        let spots: std::collections::BTreeMap<_, _> = self.spots.iter().collect();
        serde_json::to_string_pretty(&serde_json::json!({ "spots": spots })).unwrap_or_default()
    }

    pub fn get(&self, key: &ItemKey) -> Option<&Spot> {
        self.spots.get(&key.0)
    }

    /// Puts the cell of `key` with its top left corner at `at`.
    pub fn put(&mut self, key: &ItemKey, display: &Display, metrics: &GridMetrics, at: (f32, f32)) {
        if self.spots.len() >= MOST_PLACES && !self.spots.contains_key(&key.0) {
            return;
        }
        self.spots.insert(
            key.0.clone(),
            Spot {
                display: display.id.clone(),
                right: display.area.right() - (at.0 + metrics.cell_w * 0.5),
                top: at.1 + metrics.cell_h * 0.5 - display.area.y,
                cell: None,
            },
        );
    }

    /// The cell an item has from now on, where it already has a place.
    fn settle(&mut self, key: &ItemKey, cell: [u16; 2]) {
        if let Some(spot) = self.spots.get_mut(&key.0) {
            spot.cell = Some(cell);
        }
    }

    /// An item was renamed: it stays where it is.
    pub fn renamed(&mut self, from: &ItemKey, to: &ItemKey) {
        if let Some(spot) = self.spots.remove(&from.0) {
            self.spots.insert(to.0.clone(), spot);
        }
    }

    pub fn forget(&mut self, key: &ItemKey) {
        self.spots.remove(&key.0);
    }

    /// Drops the places of items gone for good, once there are many.
    pub fn tidy(&mut self, items: &[DesktopItem]) {
        if self.spots.len() > MOST_PLACES / 2 {
            let here: std::collections::HashSet<&str> =
                items.iter().map(|item| item.key.0.as_str()).collect();
            self.spots.retain(|key, _| here.contains(key.as_str()));
        }
    }

    fn corner(spot: &Spot, display: &Display, metrics: &GridMetrics) -> (f32, f32) {
        (
            display.area.right() - spot.right - metrics.cell_w * 0.5,
            display.area.y + spot.top - metrics.cell_h * 0.5,
        )
    }
}

/// What a node is: an item, or a stack by its id.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NodeKey {
    Item(ItemKey),
    Stack(String),
}

/// One thing drawn: where its cell is, and what it holds.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub key: NodeKey,
    pub kind: NodeKind,
    /// By its place in the list of displays.
    pub display: usize,
    pub at: (f32, f32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeKind {
    Item(usize),
    /// A pile. Its members lie after it while it is open.
    Stack {
        title: String,
        members: Vec<usize>,
        open: bool,
    },
}

/// Lays the desktop out. Items without a place of their own take the first free cell, and those
/// cells are written into `places` while the user places the items.
pub fn arrange(
    items: &[DesktopItem],
    prefs: &DesktopPreferences,
    displays: &[Display],
    places: &mut Places,
    open_stacks: &std::collections::BTreeSet<String>,
    today: Today,
) -> Vec<Node> {
    let Some(main) = displays.iter().position(|display| display.main).or(
        // A desktop between two layouts of the displays.
        (!displays.is_empty()).then_some(0),
    ) else {
        return Vec::new();
    };
    let metrics = GridMetrics::new(prefs);
    let grids: Vec<Grid> = displays
        .iter()
        .map(|display| Grid::new(metrics, display.area))
        .collect();
    if prefs.use_stacks {
        return lay_stacks(items, prefs, &grids[main], main, open_stacks, today);
    }
    let of_item = |at: usize, display: usize, corner: (f32, f32)| Node {
        key: NodeKey::Item(items[at].key.clone()),
        kind: NodeKind::Item(at),
        display,
        at: corner,
    };
    // The display an item was put on, or the main one when that is gone.
    let home = |item: &DesktopItem, places: &Places| {
        places
            .get(&item.key)
            .and_then(|spot| displays.iter().position(|display| display.id == spot.display))
    };
    let mut order: Vec<usize> = (0..items.len()).collect();
    sort_places(items, &mut order, prefs.sort_by);

    if !prefs.sort_by.is_free() {
        let mut next = vec![0usize; displays.len()];
        return order
            .into_iter()
            .map(|at| {
                let display = home(&items[at], places).unwrap_or(main);
                let cell = grids[display].cell(next[display]);
                next[display] += 1;
                of_item(at, display, cell)
            })
            .collect();
    }

    let snap = prefs.sort_by == DesktopSort::SnapToGrid;
    let mut taken: Vec<Vec<bool>> = grids.iter().map(|grid| vec![false; grid.cells()]).collect();
    // By their place in `order`, which is the order they are drawn in.
    let mut laid: Vec<Option<Node>> = vec![None; order.len()];
    let mut homeless = Vec::new();
    let mut unsettled = Vec::new();
    let mut crowded_out = Vec::new();
    for (n, &at) in order.iter().enumerate() {
        let item = &items[at];
        let Some((display, spot)) = home(item, places).zip(places.get(&item.key)) else {
            homeless.push(n);
            continue;
        };
        let grid = &grids[display];
        if snap {
            // Those that have a cell keep it. What was just put down, or finds no cell there with
            // icons this large, looks for a free one after that.
            match spot.cell {
                None => unsettled.push((n, display)),
                Some(place) => match grid.cell_at(place).filter(|&cell| !taken[display][cell]) {
                    Some(cell) => {
                        taken[display][cell] = true;
                        laid[n] = Some(of_item(at, display, grid.cell(cell)));
                    }
                    None => crowded_out.push((n, display, place)),
                },
            }
            continue;
        }
        let corner = match spot.cell {
            // It was in a cell until now: from here on it has a place of its own.
            Some(place) => {
                let corner = grid.corner_at(place);
                places.put(&item.key, &displays[display], &metrics, corner);
                corner
            }
            None => Places::corner(spot, &displays[display], &metrics),
        };
        let corner = grid.inside(corner);
        // Whatever cells it lies over are no place for a new item.
        for (n, cell) in taken[display].iter_mut().enumerate() {
            let (x, y) = grid.cell(n);
            *cell |= (x - corner.0).abs() < metrics.cell_w * 0.5
                && (y - corner.1).abs() < metrics.cell_h * 0.5;
        }
        laid[n] = Some(of_item(at, display, corner));
    }
    for (n, display) in unsettled {
        let (item, grid) = (&items[order[n]], &grids[display]);
        let mut corner = places.get(&item.key).map_or((0.0, 0.0), |spot| {
            grid.inside(Places::corner(spot, &displays[display], &metrics))
        });
        if let Some(cell) = grid.nearest_free(corner, &taken[display]) {
            taken[display][cell] = true;
            corner = grid.cell(cell);
            places.settle(&item.key, grid.place_of(cell));
        }
        laid[n] = Some(of_item(order[n], display, corner));
    }
    // Their own cells are not forgotten: with smaller icons they are back in them.
    for (n, display, place) in crowded_out {
        let grid = &grids[display];
        let mut corner = grid.inside(grid.corner_at(place));
        if let Some(cell) = grid.nearest_free(corner, &taken[display]) {
            taken[display][cell] = true;
            corner = grid.cell(cell);
        }
        laid[n] = Some(of_item(order[n], display, corner));
    }
    let mut past = grids[main].cells();
    for n in homeless {
        let item = &items[order[n]];
        let free = taken[main].iter().position(|taken| !taken);
        let cell = free.unwrap_or_else(|| {
            past += 1;
            past - 1
        });
        if let Some(cell) = taken[main].get_mut(cell) {
            *cell = true;
        }
        let corner = grids[main].cell(cell);
        // An item whose display is away keeps its place there for when it is back.
        if places.get(&item.key).is_none() {
            places.put(&item.key, &displays[main], &metrics, corner);
            if snap && free.is_some() {
                places.settle(&item.key, grids[main].place_of(cell));
            }
        }
        laid[n] = Some(of_item(order[n], main, corner));
    }
    laid.into_iter().flatten().collect()
}

fn lay_stacks(
    items: &[DesktopItem],
    prefs: &DesktopPreferences,
    grid: &Grid,
    display: usize,
    open_stacks: &std::collections::BTreeSet<String>,
    today: Today,
) -> Vec<Node> {
    let mut nodes = Vec::with_capacity(items.len());
    let mut push = |key: NodeKey, kind: NodeKind| {
        let at = grid.cell(nodes.len());
        nodes.push(Node {
            key,
            kind,
            display,
            at,
        });
    };
    for pile in gather(items, prefs, today) {
        match pile {
            Pile::Single(at) => push(NodeKey::Item(items[at].key.clone()), NodeKind::Item(at)),
            Pile::Stack(stack) => {
                let open = open_stacks.contains(&stack.id);
                push(
                    NodeKey::Stack(stack.id),
                    NodeKind::Stack {
                        title: stack.title,
                        members: stack.members.clone(),
                        open,
                    },
                );
                if open {
                    for at in stack.members {
                        push(NodeKey::Item(items[at].key.clone()), NodeKind::Item(at));
                    }
                }
            }
        }
    }
    nodes
}

/// `Clean Up`: the items (all, or only `chosen`) go to the nearest free cells. `Clean Up By`
/// lays them all out again in an order, once.
pub fn clean_up(
    items: &[DesktopItem],
    nodes: &[Node],
    prefs: &DesktopPreferences,
    displays: &[Display],
    places: &mut Places,
    by: Option<DesktopSort>,
    chosen: &dyn Fn(&ItemKey) -> bool,
) {
    let metrics = GridMetrics::new(prefs);
    for (at, display) in displays.iter().enumerate() {
        let grid = Grid::new(metrics, display.area);
        let mut here: Vec<(usize, (f32, f32))> = nodes
            .iter()
            .filter(|node| node.display == at)
            .filter_map(|node| match node.kind {
                NodeKind::Item(item) => Some((item, node.at)),
                NodeKind::Stack { .. } => None,
            })
            .collect();
        if let Some(by) = by {
            let mut order: Vec<usize> = here.iter().map(|(item, _)| *item).collect();
            sort_places(items, &mut order, by);
            for (n, item) in order.into_iter().enumerate() {
                places.put(&items[item].key, display, &metrics, grid.cell(n));
            }
            continue;
        }
        // From the top right corner, as they are read: the first ones move least.
        here.sort_by(|(_, a), (_, b)| b.0.total_cmp(&a.0).then(a.1.total_cmp(&b.1)));
        let mut taken = vec![false; grid.cells()];
        // What stays keeps the cells under it.
        for (item, corner) in here.iter().filter(|(item, _)| !chosen(&items[*item].key)) {
            let _ = item;
            for (n, cell) in taken.iter_mut().enumerate() {
                let (x, y) = grid.cell(n);
                *cell |= (x - corner.0).abs() < metrics.cell_w * 0.5
                    && (y - corner.1).abs() < metrics.cell_h * 0.5;
            }
        }
        for (item, corner) in here.iter().filter(|(item, _)| chosen(&items[*item].key)) {
            let Some(cell) = grid.nearest_free(*corner, &taken) else {
                break;
            };
            taken[cell] = true;
            places.put(&items[*item].key, display, &metrics, grid.cell(cell));
        }
    }
}

/// Disks that may show, by the user's choice.
pub fn shown_disks<'a>(
    disks: impl IntoIterator<Item = &'a (finder_core::FileEntry, DiskKind)>,
    prefs: &DesktopPreferences,
) -> Vec<DesktopItem> {
    disks
        .into_iter()
        .filter(|(_, kind)| is_disk_shown(*kind, prefs))
        .map(|(entry, kind)| DesktopItem::from_disk(entry.clone(), *kind))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::items::testing::{disk, item};
    use std::collections::BTreeSet;

    const TODAY: Today = Today {
        unix_secs: 1_797_336_000,
        utc_offset_secs: 0,
    };

    fn display(id: &str, main: bool) -> Display {
        Display {
            id: id.into(),
            width: 1920.0,
            height: 1080.0,
            area: RectF::new(0.0, 28.0, 1920.0, 970.0),
            scale: 1.0,
            main,
        }
    }

    fn lay(
        items: &[DesktopItem],
        prefs: &DesktopPreferences,
        displays: &[Display],
        places: &mut Places,
    ) -> Vec<Node> {
        arrange(items, prefs, displays, places, &BTreeSet::new(), TODAY)
    }

    fn at(nodes: &[Node], items: &[DesktopItem], name: &str) -> (usize, (f32, f32)) {
        let node = nodes
            .iter()
            .find(|node| {
                matches!(node.kind, NodeKind::Item(at) if items[at].label == name)
            })
            .expect(name);
        (node.display, node.at)
    }

    fn files(count: usize) -> Vec<DesktopItem> {
        (0..count)
            .map(|n| item(&format!("{n}.txt"), false, n as i64))
            .collect()
    }

    #[test]
    fn the_grid_fills_down_the_right_column_first() {
        let items = files(12);
        let nodes = lay(
            &items,
            &DesktopPreferences {
                sort_by: DesktopSort::Name,
                ..DesktopPreferences::default()
            },
            &[display("a", true)],
            &mut Places::default(),
        );
        let grid = Grid::new(
            GridMetrics::new(&DesktopPreferences::default()),
            display("a", true).area,
        );
        let (_, first) = at(&nodes, &items, "0.txt");
        let (_, second) = at(&nodes, &items, "1.txt");
        assert!(first.0 + grid.metrics.cell_w > 1900.0, "by the right edge");
        assert_eq!(first.0, second.0);
        assert!(second.1 > first.1);
        let (_, next) = at(&nodes, &items, &format!("{}.txt", grid.rows));
        assert_eq!((next.0, next.1), (first.0 - grid.metrics.cell_w, first.1));
    }

    #[test]
    fn a_dropped_item_stays_where_it_was_put_and_a_new_one_takes_a_free_cell() {
        let mut items = files(3);
        let prefs = DesktopPreferences::default();
        let displays = [display("a", true), display("b", false)];
        let mut places = Places::default();
        lay(&items, &prefs, &displays, &mut places);
        let metrics = GridMetrics::new(&prefs);
        places.put(&items[0].key, &displays[1], &metrics, (300.0, 400.0));
        items.push(item("new.txt", false, 9));
        let nodes = lay(&items, &prefs, &displays, &mut places);
        assert_eq!(at(&nodes, &items, "0.txt"), (1, (300.0, 400.0)));
        let (shown, new) = at(&nodes, &items, "new.txt");
        assert_eq!(shown, 0);
        assert_ne!(new, at(&nodes, &items, "1.txt").1);
        assert_eq!(
            new,
            Grid::new(metrics, displays[0].area).cell(0),
            "the cell the first one left"
        );

        // Its display goes away and comes back: so does the item.
        let alone = lay(&items, &prefs, &displays[..1], &mut places);
        assert_eq!(at(&alone, &items, "0.txt").0, 0);
        let back = lay(&items, &prefs, &displays, &mut places);
        assert_eq!(at(&back, &items, "0.txt"), (1, (300.0, 400.0)));
    }

    #[test]
    fn places_follow_the_top_right_corner_and_stay_on_the_display() {
        let items = files(1);
        let prefs = DesktopPreferences::default();
        let wide = display("a", true);
        let metrics = GridMetrics::new(&prefs);
        let mut places = Places::default();
        places.put(&items[0].key, &wide, &metrics, (100.0, 700.0));
        let small = Display {
            width: 1280.0,
            height: 720.0,
            area: RectF::new(0.0, 28.0, 1280.0, 620.0),
            ..wide.clone()
        };
        let (_, corner) = at(
            &lay(&items, &prefs, std::slice::from_ref(&small), &mut places),
            &items,
            "0.txt",
        );
        assert!(corner.0 >= 0.0 && corner.1 + metrics.cell_h <= small.area.bottom());
        let (_, again) = at(&lay(&items, &prefs, &[wide], &mut places), &items, "0.txt");
        assert_eq!(again, (100.0, 700.0), "the small display changed nothing");
    }

    #[test]
    fn snapping_gives_each_item_a_cell_of_its_own() {
        let items = files(2);
        let displays = [display("a", true)];
        let prefs = DesktopPreferences {
            sort_by: DesktopSort::SnapToGrid,
            ..DesktopPreferences::default()
        };
        let metrics = GridMetrics::new(&prefs);
        let mut places = Places::default();
        for item in &items {
            places.put(&item.key, &displays[0], &metrics, (500.0, 500.0));
        }
        let nodes = lay(&items, &prefs, &displays, &mut places);
        let grid = Grid::new(metrics, displays[0].area);
        assert_ne!(nodes[0].at, nodes[1].at);
        for node in &nodes {
            assert!((0..grid.cells()).any(|n| grid.cell(n) == node.at));
        }
    }

    #[test]
    fn an_open_stack_lays_its_files_out_after_itself() {
        let items = [
            item("a.png", false, 1),
            item("b.png", false, 2),
            item("c.txt", false, 1),
            item("d.txt", false, 2),
        ];
        let prefs = DesktopPreferences {
            use_stacks: true,
            ..DesktopPreferences::default()
        };
        let displays = [display("a", true)];
        let keys = |open: &[&str]| -> Vec<NodeKey> {
            let open = open.iter().map(|id| id.to_string()).collect();
            arrange(&items, &prefs, &displays, &mut Places::default(), &open, TODAY)
                .into_iter()
                .map(|node| node.key)
                .collect()
        };
        assert_eq!(
            keys(&[]),
            [
                NodeKey::Stack("kind:documents".into()),
                NodeKey::Stack("kind:images".into())
            ]
        );
        assert_eq!(
            keys(&["kind:documents"]),
            [
                NodeKey::Stack("kind:documents".into()),
                NodeKey::Item(items[3].key.clone()),
                NodeKey::Item(items[2].key.clone()),
                NodeKey::Stack("kind:images".into())
            ]
        );
    }

    #[test]
    fn cleaning_up_moves_to_the_nearest_cells_or_into_an_order() {
        let items = files(3);
        let displays = [display("a", true)];
        let prefs = DesktopPreferences::default();
        let metrics = GridMetrics::new(&prefs);
        let grid = Grid::new(metrics, displays[0].area);
        let mut places = Places::default();
        places.put(&items[0].key, &displays[0], &metrics, (640.0, 333.0));
        places.put(&items[1].key, &displays[0], &metrics, (650.0, 340.0));
        places.put(&items[2].key, &displays[0], &metrics, (20.0, 33.0));
        let nodes = lay(&items, &prefs, &displays, &mut places);
        let only_first = |key: &ItemKey| *key == items[0].key;
        let mut some = places.clone();
        clean_up(&items, &nodes, &prefs, &displays, &mut some, None, &only_first);
        assert_eq!(some.get(&items[2].key), places.get(&items[2].key));
        assert_ne!(some.get(&items[0].key), places.get(&items[0].key));

        clean_up(&items, &nodes, &prefs, &displays, &mut places, None, &|_| true);
        let tidy = lay(&items, &prefs, &displays, &mut places);
        let first = at(&tidy, &items, "0.txt").1;
        let second = at(&tidy, &items, "1.txt").1;
        assert_ne!(first, second);
        assert!((first.0 - 640.0).abs() <= metrics.cell_w);

        clean_up(
            &items,
            &tidy,
            &prefs,
            &displays,
            &mut places,
            Some(DesktopSort::Name),
            &|_| true,
        );
        let sorted = lay(&items, &prefs, &displays, &mut places);
        for (n, name) in ["0.txt", "1.txt", "2.txt"].iter().enumerate() {
            let (x, y) = at(&sorted, &items, name).1;
            let (cx, cy) = grid.cell(n);
            assert!((x - cx).abs() < 0.01 && (y - cy).abs() < 0.01);
        }
    }

    #[test]
    fn more_items_than_cells_stay_on_the_display() {
        let items = files(900);
        let displays = [display("a", true)];
        for sort_by in [DesktopSort::Name, DesktopSort::None] {
            let prefs = DesktopPreferences {
                sort_by,
                icon_size: 128.0,
                grid_spacing: 1.0,
                ..DesktopPreferences::default()
            };
            for node in lay(&items, &prefs, &displays, &mut Places::default()) {
                assert!(node.at.0 >= -60.0 && node.at.1 < 1000.0, "{:?}", node.at);
            }
        }
    }

    #[test]
    fn places_survive_their_file_and_a_rename() {
        let prefs = DesktopPreferences::default();
        let mut places = Places::default();
        let (from, to) = (item("a", true, 0).key, item("b", true, 0).key);
        places.put(&from, &display("a", true), &GridMetrics::new(&prefs), (9.0, 99.0));
        places.renamed(&from, &to);
        let read = Places::from_json(&places.to_json());
        assert_eq!(read, places);
        assert!(read.get(&from).is_none() && read.get(&to).is_some());
        assert_eq!(Places::from_json("not a file"), Places::default());
    }

    #[test]
    fn only_the_disks_asked_for_are_shown() {
        let disks = [
            (disk("C", DiskKind::Hard).entry, DiskKind::Hard),
            (disk("E", DiskKind::External).entry, DiskKind::External),
            (disk("Z", DiskKind::Server).entry, DiskKind::Server),
        ];
        let shown = shown_disks(&disks, &DesktopPreferences::default());
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].disk, Some(DiskKind::External));
    }
}
