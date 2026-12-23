//! Spaces: the Windows virtual desktops as Mission Control shows them, along its top, as the Mac
//! does, without a window or a system call.
//!
//! - [`Spaces`]: the desktops in their order and the one in front, as Windows keeps them in the
//!   registry (`VirtualDesktopIDs`, `CurrentVirtualDesktop`).
//! - [`steps_to`], [`add_steps`] and [`remove_steps`]: what Windows' own keys have to do to go to
//!   a desktop, add one or take one away (Windows has no public way to do these).
//! - [`layout_strip`] and [`hit_strip`]: where the names, the pictures of the desktops and the
//!   `+` are, from closed (names only) to open (pictures, as the pointer comes to the top).

use crate::mission_control::ExposeRect;

/// A desktop's id, as Windows writes it (a GUID's 16 bytes).
pub type SpaceId = [u8; 16];

/// The desktops, in their order, and the one in front.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spaces {
    pub ids: Vec<SpaceId>,
    pub current: usize,
    /// The names given to them in Windows, when given.
    pub names: Vec<Option<String>>,
}

impl Default for Spaces {
    fn default() -> Self {
        Self { ids: vec![[0; 16]], current: 0, names: vec![None] }
    }
}

impl Spaces {
    /// From the registry's values: `VirtualDesktopIDs` (16 bytes each) and
    /// `CurrentVirtualDesktop`. Windows writes neither while there is one desktop.
    pub fn from_registry(ids: Option<&[u8]>, current: Option<&[u8]>) -> Self {
        let ids = ids.map(parse_space_ids).unwrap_or_default();
        let current_id = current.and_then(|bytes| parse_space_ids(bytes).into_iter().next());
        if ids.is_empty() {
            return Self { ids: vec![current_id.unwrap_or([0; 16])], current: 0, names: vec![None] };
        }
        let current = current_id
            .and_then(|id| ids.iter().position(|known| *known == id))
            .unwrap_or(0);
        let names = vec![None; ids.len()];
        Self { ids, current, names }
    }

    pub fn len(&self) -> usize {
        self.ids.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    pub fn current_id(&self) -> Option<SpaceId> {
        self.ids.get(self.current).copied()
    }
}

/// The ids in `bytes`, 16 bytes each (a trailing part is left out).
pub fn parse_space_ids(bytes: &[u8]) -> Vec<SpaceId> {
    bytes.as_chunks::<16>().0.to_vec()
}

/// The id as the registry names its key: `{1B1B76DC-F00C-4690-8AD9-AA1EA0AF62BA}`.
pub fn space_key_name(id: &SpaceId) -> String {
    let d1 = u32::from_le_bytes([id[0], id[1], id[2], id[3]]);
    let d2 = u16::from_le_bytes([id[4], id[5]]);
    let d3 = u16::from_le_bytes([id[6], id[7]]);
    format!(
        "{{{d1:08X}-{d2:04X}-{d3:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        id[8], id[9], id[10], id[11], id[12], id[13], id[14], id[15]
    )
}

// ---- What Windows' keys do ------------------------------------------------------------------

/// One of Windows' desktop keys: `Ctrl+Win+←`, `Ctrl+Win+→`, `Ctrl+Win+D` (adds one at the end
/// and goes to it) and `Ctrl+Win+F4` (takes the one in front away and goes to the one before it,
/// or after it when it was the first, with its windows).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpaceStep {
    Left,
    Right,
    New,
    Close,
}

/// The keys from desktop `from` to desktop `to`.
pub fn steps_to(from: usize, to: usize) -> Vec<SpaceStep> {
    if to >= from {
        vec![SpaceStep::Right; to - from]
    } else {
        vec![SpaceStep::Left; from - to]
    }
}

/// The keys that add a desktop at the end of `count` and come back to `current`.
pub fn add_steps(count: usize, current: usize) -> Vec<SpaceStep> {
    let mut steps = vec![SpaceStep::New];
    steps.extend(steps_to(count, current.min(count)));
    steps
}

/// The keys that take desktop `target` away of `count`, from `current`, and where the user is
/// once they ran: back on the desktop they were on, or, when that is the one taken away, on the
/// one Windows goes to. `None` when there is only one desktop or no such one.
pub fn remove_steps(count: usize, current: usize, target: usize) -> Option<(Vec<SpaceStep>, usize)> {
    if count < 2 || target >= count || current >= count {
        return None;
    }
    let landing = target.saturating_sub(1);
    if target == current {
        return Some((vec![SpaceStep::Close], landing));
    }
    let mut steps = steps_to(current, target);
    steps.push(SpaceStep::Close);
    let back = if current > target { current - 1 } else { current };
    steps.extend(steps_to(landing, back));
    Some((steps, back))
}

// ---- The strip along the top ------------------------------------------------------------------

/// From the top of the display to the names, closed, in DIPs.
const STRIP_TOP_DIP: f32 = 12.0;
const LABEL_HEIGHT_DIP: f32 = 24.0;
const LABEL_WIDTH_DIP: f32 = 104.0;
const LABEL_GAP_DIP: f32 = 6.0;
/// The pictures, open: as wide as this share of the display, within these sizes, in DIPs.
const TILE_SHARE: f32 = 0.085;
const TILE_MIN_DIP: f32 = 112.0;
const TILE_MAX_DIP: f32 = 200.0;
const TILE_GAP_DIP: f32 = 22.0;
const TILE_TOP_DIP: f32 = 16.0;
const NAME_GAP_DIP: f32 = 6.0;
/// Under the strip, before the windows.
const STRIP_FOOT_DIP: f32 = 18.0;
/// The `+`, a square, from the right of the display.
const ADD_SIDE_DIP: f32 = 44.0;
const ADD_EDGE_DIP: f32 = 28.0;
/// The `×` on a picture, its radius and where its middle is from the picture's corner.
pub const REMOVE_RADIUS_DIP: f32 = 10.0;
const REMOVE_INSET_DIP: f32 = 2.0;

/// Where everything of the strip is (screen pixels) at one moment of its opening.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StripLayout {
    /// Each desktop's picture (no height while closed).
    pub tiles: Vec<ExposeRect>,
    /// Each desktop's name, under its picture.
    pub labels: Vec<ExposeRect>,
    /// The `+`, once the strip opens.
    pub add: Option<ExposeRect>,
    /// Where the strip ends: the windows go under it.
    pub bottom: f32,
    pub scale: f32,
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// The strip of `count` desktops along the top of `display` (screen pixels) at `scale`, `open`
/// of the way from closed (0) to open (1).
pub fn layout_strip(count: usize, display: ExposeRect, scale: f32, open: f32) -> StripLayout {
    let s = scale.max(0.5);
    let open = open.clamp(0.0, 1.0);
    let n = count.max(1) as f32;
    let label_w = LABEL_WIDTH_DIP * s;
    let label_h = LABEL_HEIGHT_DIP * s;
    let tile_w = (display.w * TILE_SHARE).clamp(TILE_MIN_DIP * s, TILE_MAX_DIP * s);
    let tile_h = tile_w * display.h / display.w.max(1.0);
    let tile_gap = TILE_GAP_DIP * s;
    let label_gap = LABEL_GAP_DIP * s;

    let closed_row = n * label_w + (n - 1.0) * label_gap;
    let open_row = n * tile_w + (n - 1.0) * tile_gap;
    let (cx, _) = display.center();
    let closed_x0 = cx - closed_row * 0.5;
    let open_x0 = cx - open_row * 0.5;
    let closed_y = display.y + STRIP_TOP_DIP * s;
    let tile_y = display.y + TILE_TOP_DIP * s;

    let mut tiles = Vec::with_capacity(count);
    let mut labels = Vec::with_capacity(count);
    for i in 0..count {
        let fi = i as f32;
        let closed_mid = closed_x0 + fi * (label_w + label_gap) + label_w * 0.5;
        let open_mid = open_x0 + fi * (tile_w + tile_gap) + tile_w * 0.5;
        let mid = lerp(closed_mid, open_mid, open);
        let w = lerp(label_w, tile_w, open);
        let h = tile_h * open;
        let tile = ExposeRect::new(mid - w * 0.5, lerp(closed_y, tile_y, open), w, h);
        let label_y = lerp(closed_y, tile.bottom() + NAME_GAP_DIP * s, open);
        labels.push(ExposeRect::new(mid - label_w * 0.5, label_y, label_w, label_h));
        tiles.push(tile);
    }
    let side = ADD_SIDE_DIP * s;
    let add = (open > 0.0).then(|| {
        let x = display.right() - ADD_EDGE_DIP * s - side;
        let y = tile_y + (tile_h - side) * 0.5;
        ExposeRect::new(x, y, side, side).scaled(open.max(0.01))
    });
    let closed_bottom = closed_y + label_h;
    let open_bottom = tile_y + tile_h + NAME_GAP_DIP * s + label_h;
    StripLayout {
        tiles,
        labels,
        add,
        bottom: lerp(closed_bottom, open_bottom, open) + STRIP_FOOT_DIP * s,
        scale: s,
    }
}

/// What on the strip is under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StripHit {
    /// A desktop: its picture or its name.
    Space(usize),
    /// Its `×`, which takes it away.
    Remove(usize),
    Add,
}

/// Where the `×` of picture `tile` is, as a square round its circle.
pub fn remove_button(tile: ExposeRect, scale: f32) -> ExposeRect {
    let r = REMOVE_RADIUS_DIP * scale.max(0.5);
    let inset = REMOVE_INSET_DIP * scale.max(0.5);
    ExposeRect::new(tile.x + inset - r * 0.5, tile.y + inset - r * 0.5, r * 2.0, r * 2.0)
}

/// What of `strip` is at `point`. The `×` only on an open strip of more than one desktop, and
/// only on the picture the pointer is on (`hovered`).
pub fn hit_strip(strip: &StripLayout, point: (f32, f32), hovered: Option<usize>) -> Option<StripHit> {
    let open = strip.tiles.first().is_some_and(|tile| tile.h > 1.0);
    if open
        && strip.tiles.len() > 1
        && let Some(i) = hovered
        && let Some(tile) = strip.tiles.get(i)
        && remove_button(*tile, strip.scale).contains(point)
    {
        return Some(StripHit::Remove(i));
    }
    if strip.add.is_some_and(|add| add.contains(point)) {
        return Some(StripHit::Add);
    }
    strip
        .tiles
        .iter()
        .zip(&strip.labels)
        .position(|(tile, label)| (open && tile.contains(point)) || label.contains(point))
        .map(StripHit::Space)
}

/// Whether the pointer at `y` (screen pixels) is in the band along the top that opens the strip:
/// over the names while closed, anywhere on it while open.
pub fn strip_band_holds(strip: &StripLayout, display_top: f32, y: f32) -> bool {
    y >= display_top && y < strip.bottom
}

/// How far the strip is open, on a spring: quick and without a bounce (critically damped at
/// 24 rad/s), as the Mac's opens under the pointer. Stops once there.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct StripMotion {
    value: f32,
    velocity: f32,
    target: f32,
}

/// How far the strip moves the windows, in pixels, for when it is there: under a third of one.
const STRIP_SPAN: f32 = 160.0;
const STRIP_STIFFNESS: f32 = 576.0;
const STRIP_DAMPING: f32 = 48.0;

impl StripMotion {
    /// Open (`true`) or closed, at once.
    pub const fn at(open: bool) -> Self {
        let v = if open { 1.0 } else { 0.0 };
        Self { value: v, velocity: 0.0, target: v }
    }

    /// Opens (`true`) or closes. Whether that is a change.
    pub fn set_open(&mut self, open: bool) -> bool {
        let target = if open { 1.0 } else { 0.0 };
        let changed = target != self.target;
        self.target = target;
        changed
    }

    pub fn is_open(&self) -> bool {
        self.target > 0.5
    }

    /// 0 closed .. 1 open.
    pub fn value(&self) -> f32 {
        self.value.clamp(0.0, 1.0)
    }

    pub fn is_moving(&self) -> bool {
        (self.value - self.target).abs() * STRIP_SPAN >= 0.3 || self.velocity.abs() * STRIP_SPAN >= 3.0
    }

    /// Steps it `dt` seconds; whether it still moves.
    pub fn step(&mut self, dt: f32) -> bool {
        let dt = if dt.is_finite() { dt.clamp(0.0, 0.05) } else { 0.0 };
        if !self.is_moving() {
            self.value = self.target;
            self.velocity = 0.0;
            return false;
        }
        let substeps = ((dt / 0.004).ceil() as usize).clamp(1, 16);
        let h = dt / substeps as f32;
        for _ in 0..substeps {
            let accel = -STRIP_STIFFNESS * (self.value - self.target) - STRIP_DAMPING * self.velocity;
            self.velocity += accel * h;
            self.value += self.velocity * h;
        }
        if !self.is_moving() {
            self.value = self.target;
            self.velocity = 0.0;
        }
        self.is_moving()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u8) -> SpaceId {
        [n; 16]
    }

    #[test]
    fn the_registry_gives_the_desktops_and_the_one_in_front() {
        let mut bytes = Vec::new();
        for n in 1..=3 {
            bytes.extend_from_slice(&id(n));
        }
        bytes.push(9); // a stray byte is left out
        let spaces = Spaces::from_registry(Some(&bytes), Some(&id(2)));
        assert_eq!(spaces.ids, vec![id(1), id(2), id(3)]);
        assert_eq!(spaces.current, 1);
        assert_eq!(spaces.current_id(), Some(id(2)));
        // One desktop: Windows writes no list.
        let one = Spaces::from_registry(None, None);
        assert_eq!(one.len(), 1);
        assert_eq!(one.current, 0);
        // A current one not in the list: the first.
        assert_eq!(Spaces::from_registry(Some(&bytes), Some(&id(7))).current, 0);
    }

    #[test]
    fn a_desktops_key_is_its_guid_as_windows_writes_it() {
        let bytes = [
            0xDC, 0x76, 0x1B, 0x1B, 0x0C, 0xF0, 0x90, 0x46, 0x8A, 0xD9, 0xAA, 0x1E, 0xA0, 0xAF, 0x62, 0xBA,
        ];
        assert_eq!(space_key_name(&bytes), "{1B1B76DC-F00C-4690-8AD9-AA1EA0AF62BA}");
    }

    #[test]
    fn the_keys_go_to_add_and_take_away_desktops() {
        use SpaceStep::*;
        assert_eq!(steps_to(0, 2), vec![Right, Right]);
        assert_eq!(steps_to(3, 1), vec![Left, Left]);
        assert!(steps_to(1, 1).is_empty());
        // Added at the end and gone to: back from there.
        assert_eq!(add_steps(3, 1), vec![New, Left, Left]);
        assert_eq!(add_steps(1, 0), vec![New, Left]);
        // The one in front: Windows goes to the one before it.
        assert_eq!(remove_steps(3, 2, 2), Some((vec![Close], 1)));
        assert_eq!(remove_steps(3, 0, 0), Some((vec![Close], 0)));
        // One after: there, away, back.
        assert_eq!(remove_steps(4, 1, 3), Some((vec![Right, Right, Close, Left], 1)));
        // One before: the user's moves one to the left.
        assert_eq!(remove_steps(4, 3, 1), Some((vec![Left, Left, Close, Right, Right], 2)));
        assert_eq!(remove_steps(3, 2, 0), Some((vec![Left, Left, Close, Right], 1)));
        // Never the last one.
        assert_eq!(remove_steps(1, 0, 0), None);
        assert_eq!(remove_steps(2, 0, 5), None);
    }

    #[test]
    fn the_strip_opens_from_names_into_pictures_in_the_middle_of_the_top() {
        let display = ExposeRect::new(0.0, 0.0, 1920.0, 1080.0);
        let closed = layout_strip(3, display, 1.0, 0.0);
        assert!(closed.tiles.iter().all(|tile| tile.h == 0.0));
        assert!(closed.add.is_none());
        let open = layout_strip(3, display, 1.0, 1.0);
        assert!(open.bottom > closed.bottom + 100.0, "the windows go down as it opens");
        let (first, last) = (open.tiles[0], open.tiles[2]);
        assert!(((first.x + last.right()) * 0.5 - 960.0).abs() < 0.5, "centred");
        assert!((first.w / first.h - 1920.0 / 1080.0).abs() < 0.01, "the display's shape");
        for (tile, label) in open.tiles.iter().zip(&open.labels) {
            assert!(label.y >= tile.bottom(), "names under the pictures");
            assert!((label.center().0 - tile.center().0).abs() < 0.5);
        }
        for pair in open.tiles.windows(2) {
            assert!(!pair[0].overlaps(pair[1]));
        }
        let add = open.add.unwrap();
        assert!(add.right() <= 1920.0 && !open.tiles[2].overlaps(add));
        // Halfway, everything is between.
        let half = layout_strip(3, display, 1.0, 0.5);
        assert!(half.bottom > closed.bottom && half.bottom < open.bottom);
        // At 200% it is twice the size.
        let big = layout_strip(1, ExposeRect::new(0.0, 0.0, 3840.0, 2160.0), 2.0, 0.0);
        assert!((big.labels[0].h - 2.0 * closed.labels[0].h).abs() < 0.01);
    }

    #[test]
    fn the_strip_opens_and_closes_without_a_bounce_and_then_stops() {
        let mut strip = StripMotion::at(false);
        assert!(!strip.step(1.0 / 120.0), "closed and still: no frame");
        assert!(strip.set_open(true));
        assert!(!strip.set_open(true), "no change");
        let mut frames = 0;
        while strip.step(1.0 / 120.0) {
            frames += 1;
            assert!(strip.value() <= 1.0);
            assert!(frames < 120);
        }
        assert_eq!(strip.value(), 1.0);
        assert!((15..60).contains(&frames), "a quarter of a second or so: {frames}");
        strip.set_open(false);
        while strip.step(1.0 / 120.0) {}
        assert_eq!(strip.value(), 0.0);
        assert!(!strip.is_moving());
    }

    #[test]
    fn the_pointer_finds_a_desktop_its_cross_and_the_plus() {
        let display = ExposeRect::new(0.0, 0.0, 1920.0, 1080.0);
        let open = layout_strip(3, display, 1.0, 1.0);
        let tile = open.tiles[1];
        assert_eq!(hit_strip(&open, tile.center(), None), Some(StripHit::Space(1)));
        assert_eq!(hit_strip(&open, open.labels[2].center(), None), Some(StripHit::Space(2)));
        let cross = remove_button(tile, 1.0).center();
        assert_eq!(hit_strip(&open, cross, Some(1)), Some(StripHit::Remove(1)));
        assert_eq!(hit_strip(&open, cross, None), Some(StripHit::Space(1)), "only on the hovered one");
        assert_eq!(hit_strip(&open, open.add.unwrap().center(), None), Some(StripHit::Add));
        assert_eq!(hit_strip(&open, (5.0, 500.0), None), None);
        // A single desktop has no cross; a closed strip only names.
        let one = layout_strip(1, display, 1.0, 1.0);
        let cross = remove_button(one.tiles[0], 1.0).center();
        assert_eq!(hit_strip(&one, cross, Some(0)), Some(StripHit::Space(0)));
        let closed = layout_strip(3, display, 1.0, 0.0);
        assert_eq!(hit_strip(&closed, closed.labels[0].center(), None), Some(StripHit::Space(0)));
        assert!(strip_band_holds(&closed, 0.0, closed.bottom - 1.0));
        assert!(!strip_band_holds(&closed, 0.0, closed.bottom + 1.0));
    }
}
