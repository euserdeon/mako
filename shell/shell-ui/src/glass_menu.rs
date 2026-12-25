//! Shared platform-agnostic Liquid Glass popup menu model, icons, and edge-flipping
//! anchor placement geometry for Mako Shell (Dock, Finder, and future surfaces).

use shell_core::ScreenRect;

/// Standard height of an interactive menu or pop-up row, in DIPs.
pub const MENU_ITEM_HEIGHT_DIPS: f32 = 28.0;

/// Compact height of a non-interactive section header row, in DIPs.
pub const MENU_SECTION_HEIGHT_DIPS: f32 = 20.0;

/// How long a popup that does not grow as a droplet takes to fade in (seconds).
pub const OPEN_FADE_DURATION: f32 = 0.220;

/// How long a popup takes to fade out (seconds).
pub const CLOSE_FADE_DURATION: f32 = 0.120;

/// Keeps the selection pill arcs concentric with the outer menu corners at the first and last rows.
/// Returns `(outer_radius, inset, pill_radius)` in physical pixels for `scale`.
#[inline]
pub fn concentric_menu_radii(scale: f32) -> (f32, f32, f32) {
    let inset = (6.0 * scale).round();
    let pill_radius = (MENU_ITEM_HEIGHT_DIPS * scale).round() * 0.5;
    (pill_radius + inset, inset, pill_radius)
}

/// A popup's opacity `elapsed` seconds into its fade-in: a smooth S-curve from 0 to 1 over
/// [`OPEN_FADE_DURATION`].
#[inline]
pub fn open_fade_alpha(elapsed: f32) -> f32 {
    let u = (elapsed / OPEN_FADE_DURATION).clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

/// A popup's opacity `elapsed` seconds into its fade-out: quick at first, then easing out to 0
/// over [`CLOSE_FADE_DURATION`].
#[inline]
pub fn close_fade_alpha(elapsed: f32) -> f32 {
    let inv = 1.0 - (elapsed / CLOSE_FADE_DURATION).clamp(0.0, 1.0);
    inv * inv * inv
}

/// Preferred placement of a floating glass menu relative to its screen anchor point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnchorPlacement {
    #[default]
    Above,
    Below,
    /// Below the anchor, left-aligned to `anchor.0` (used by left-side top menu bar dropdowns).
    BelowLeft,
    /// Below the anchor, right-aligned to `anchor.0` (used by right-side top menu bar panels).
    BelowRight,
    Left,
    Right,
    /// Cursor-anchored context menu: opens down-right from the pointer and flips up/left
    /// automatically when near monitor edges.
    Cursor,
    /// Over what it is of: the menu's own top left corner is the anchor, and near the monitor's
    /// edges it moves only as far as it has to.
    Over,
}

impl AnchorPlacement {
    /// Returns the opposite edge when the preferred placement overflows the monitor bounds.
    #[inline]
    pub const fn flipped(self) -> Self {
        match self {
            Self::Above => Self::Below,
            Self::Below | Self::BelowLeft | Self::BelowRight => Self::Above,
            Self::Left => Self::Right,
            Self::Right => Self::Left,
            Self::Cursor => Self::Above,
            Self::Over => Self::Over,
        }
    }
}

/// Computes the top-left screen coordinates `(x, y)` and resolved `AnchorPlacement` for a menu
/// capsule of `menu_size = (w, h)` anchored at `anchor = (ax, ay)` within `monitor_rect`.
///
/// Automatically flips along the primary axis when the preferred placement would overflow
/// `monitor_rect` (while the opposite side fits), and clamps both axes inside `margin`.
pub fn compute_menu_origin(
    anchor: (i32, i32),
    menu_size: (i32, i32),
    monitor_rect: ScreenRect,
    preferred: AnchorPlacement,
    margin: i32,
    gap: i32,
) -> (i32, i32, AnchorPlacement) {
    let (ax, ay) = anchor;
    let (w, h) = menu_size;
    let min_x = monitor_rect.x + margin;
    let max_x = (monitor_rect.right() - w - margin).max(min_x);
    let min_y = monitor_rect.y + margin;
    let max_y = (monitor_rect.bottom() - h - margin).max(min_y);

    let (desired_x, desired_y, resolved) = match preferred {
        AnchorPlacement::Above => {
            let above_y = ay - h - gap;
            let below_y = ay + gap;
            if above_y < min_y && below_y + h <= monitor_rect.bottom() - margin {
                (ax - w / 2, below_y, AnchorPlacement::Below)
            } else {
                (ax - w / 2, above_y, AnchorPlacement::Above)
            }
        }
        AnchorPlacement::Below => {
            let below_y = ay + gap;
            let above_y = ay - h - gap;
            if below_y + h > monitor_rect.bottom() - margin && above_y >= min_y {
                (ax - w / 2, above_y, AnchorPlacement::Above)
            } else {
                (ax - w / 2, below_y, AnchorPlacement::Below)
            }
        }
        AnchorPlacement::BelowLeft => {
            let below_y = ay + gap;
            let above_y = ay - h - gap;
            if below_y + h > monitor_rect.bottom() - margin && above_y >= min_y {
                (ax, above_y, AnchorPlacement::Above)
            } else {
                (ax, below_y, AnchorPlacement::Below)
            }
        }
        AnchorPlacement::BelowRight => {
            let below_y = ay + gap;
            let above_y = ay - h - gap;
            if below_y + h > monitor_rect.bottom() - margin && above_y >= min_y {
                (ax - w, above_y, AnchorPlacement::Above)
            } else {
                (ax - w, below_y, AnchorPlacement::Below)
            }
        }
        AnchorPlacement::Right => {
            let right_x = ax + gap;
            let left_x = ax - w - gap;
            if right_x + w > monitor_rect.right() - margin && left_x >= min_x {
                (left_x, ay, AnchorPlacement::Left)
            } else {
                (right_x, ay, AnchorPlacement::Right)
            }
        }
        AnchorPlacement::Left => {
            let left_x = ax - w - gap;
            let right_x = ax + gap;
            if left_x < min_x && right_x + w <= monitor_rect.right() - margin {
                (right_x, ay, AnchorPlacement::Right)
            } else {
                (left_x, ay, AnchorPlacement::Left)
            }
        }
        AnchorPlacement::Over => (ax, ay, AnchorPlacement::Over),
        AnchorPlacement::Cursor => {
            let right_x = ax + gap;
            let left_x = ax - w - gap;
            let x = if right_x + w > monitor_rect.right() - margin && left_x >= min_x {
                left_x
            } else {
                right_x
            };
            let below_y = ay + gap;
            let above_y = ay - h - gap;
            if below_y + h > monitor_rect.bottom() - margin && above_y >= min_y {
                (x, above_y, AnchorPlacement::Above)
            } else {
                (x, below_y, AnchorPlacement::Below)
            }
        }
    };

    (
        desired_x.clamp(min_x, max_x),
        desired_y.clamp(min_y, max_y),
        resolved,
    )
}

/// Minimal monochrome SF-Symbol-style vector icon for shared Liquid Glass menu rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum GlassMenuIcon {
    #[default]
    None,
    // Dock icons
    Pin,
    Unpin,
    Close,
    Taskbar,
    Autostart,
    Appearance,
    Quit,
    // Finder & general shell icons
    Open,
    QuickLook,
    NewFolder,
    Cut,
    Copy,
    Paste,
    Rename,
    Trash,
    Delete,
    Terminal,
    Reveal,
    Info,
    Tag,
    NewTab,
    Folder,
    File,
    // Top Menu Bar & System icons
    Settings,
    ForceQuit,
    Sleep,
    Restart,
    Shutdown,
    Lock,
    Hide,
    ShowAll,
    Undo,
    Redo,
    SelectAll,
    Search,
    Home,
    Desktop,
    Downloads,
    Computer,
    Minimize,
    Maximize,
    TileLeft,
    TileRight,
    Center,
    Help,
    Refresh,
    ViewIcons,
    ViewList,
    ViewColumns,
    /// A smiling face.
    Emoji,
    /// Sonari's Tab Groups: two squares, one behind the other.
    TabGroup,
    /// One of Sonari's own.
    Web(WebIcon),
    /// A language, by the two letters of its code, on a plate.
    Tongue([u8; 2]),
    /// What a profile of Sonari is told by.
    Profile(shell_core::sonari::profiles::Symbol),
}

/// The symbols of Sonari's menus and of its panels, drawn there to the shapes and the weight
/// Safari's have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WebIcon {
    Add,
    PrivateWindow,
    NewTab,
    Duplicate,
    Overview,
    Grid,
    Document,
    Close,
    Trash,
    Save,
    Share,
    Print,
    Book,
    BookAdd,
    Pencil,
    TabsAdd,
    Folder,
    FolderAdd,
    Glasses,
    Star,
    StarFull,
    Pin,
    Unpin,
    ToWindow,
    Open,
    Arrange,
    Link,
    Windows,
    Layers,
    Mute,
    Sound,
    Reload,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Emoji,
    Mail,
    Pause,
    Down,
    Check,
    Picture,
    PictureInPicture,
    Back,
    Forward,
    Desktop,
    Lock,
    Unlock,
    Sliders,
    Contrast,
    Lines,
    Code,
    Zoom,
    Find,
    Lens,
    Gear,
    /// Up and down, at the end of what a list opens from.
    Choose,
    More,
    Shield,
    Report,
    SideBar,
    TopBar,
    FootBar,
    Reader,
    Camera,
    Microphone,
    Place,
    Bell,
    Sensors,
    Letters,
    Keys,
    Cookie,
    Play,
    Speed,
    SkipBack,
    SkipForward,
    Repeat,
    FullScreen,
    Captions,
    Film,
    /// What is said, and the same in another writing.
    Translate,
    /// What is said, as it was written.
    Original,
    /// What is not to be said in another language.
    LeaveTongue,
    Globe,
    LeaveSite,
    /// The writing of a page.
    PageTongue,
    Clock,
    Console,
    /// A tablet and a phone.
    Devices,
    Record,
    /// A piece of a puzzle: an extension.
    Puzzle,
}

impl GlassMenuIcon {
    /// The plate of the language with this code; none for what is not one.
    pub fn tongue(code: &str) -> Self {
        let mut letters = code.bytes().map(|letter| letter.to_ascii_uppercase());
        match (letters.next(), letters.next()) {
            (Some(a), Some(b)) if a.is_ascii_uppercase() && b.is_ascii_uppercase() => Self::Tongue([a, b]),
            _ => Self::None,
        }
    }
}

impl From<WebIcon> for GlassMenuIcon {
    fn from(icon: WebIcon) -> Self {
        Self::Web(icon)
    }
}

impl WebIcon {
    pub const ALL: [Self; 92] = [
        Self::Add,
        Self::PrivateWindow,
        Self::NewTab,
        Self::Duplicate,
        Self::Overview,
        Self::Grid,
        Self::Document,
        Self::Close,
        Self::Trash,
        Self::Save,
        Self::Share,
        Self::Print,
        Self::Book,
        Self::BookAdd,
        Self::Pencil,
        Self::TabsAdd,
        Self::Folder,
        Self::FolderAdd,
        Self::Glasses,
        Self::Star,
        Self::StarFull,
        Self::Pin,
        Self::Unpin,
        Self::ToWindow,
        Self::Open,
        Self::Arrange,
        Self::Link,
        Self::Windows,
        Self::Layers,
        Self::Mute,
        Self::Sound,
        Self::Reload,
        Self::Undo,
        Self::Redo,
        Self::Cut,
        Self::Copy,
        Self::Paste,
        Self::SelectAll,
        Self::Emoji,
        Self::Mail,
        Self::Pause,
        Self::Down,
        Self::Check,
        Self::Picture,
        Self::PictureInPicture,
        Self::Back,
        Self::Forward,
        Self::Desktop,
        Self::Lock,
        Self::Unlock,
        Self::Sliders,
        Self::Contrast,
        Self::Lines,
        Self::Code,
        Self::Zoom,
        Self::Find,
        Self::Lens,
        Self::Gear,
        Self::Choose,
        Self::More,
        Self::Shield,
        Self::Report,
        Self::SideBar,
        Self::TopBar,
        Self::FootBar,
        Self::Reader,
        Self::Camera,
        Self::Microphone,
        Self::Place,
        Self::Bell,
        Self::Sensors,
        Self::Letters,
        Self::Keys,
        Self::Cookie,
        Self::Play,
        Self::Speed,
        Self::SkipBack,
        Self::SkipForward,
        Self::Repeat,
        Self::FullScreen,
        Self::Captions,
        Self::Film,
        Self::Translate,
        Self::Original,
        Self::LeaveTongue,
        Self::Globe,
        Self::LeaveSite,
        Self::PageTongue,
        Self::Clock,
        Self::Console,
        Self::Devices,
        Self::Record,
    ];
}

/// Single entry inside a shared Tidal Glass popup menu (supports shortcuts, disabled items,
/// section headers, and nested submenus).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlassMenuEntry {
    Item {
        id: u32,
        label: String,
        icon: GlassMenuIcon,
        shortcut_text: Option<String>,
        checked: bool,
        destructive: bool,
        enabled: bool,
    },
    Submenu {
        label: String,
        icon: GlassMenuIcon,
        items: Vec<GlassMenuEntry>,
    },
    /// Non-interactive compact section header dividing groups of related items.
    Section {
        label: String,
    },
    Separator,
}

impl GlassMenuEntry {
    /// Creates a non-interactive section header row.
    #[inline]
    pub fn section(label: impl Into<String>) -> Self {
        Self::Section {
            label: label.into(),
        }
    }

    /// Returns `true` for interactive rows (enabled `Item` or non-empty `Submenu`).
    #[inline]
    pub fn is_interactive(&self) -> bool {
        match self {
            Self::Item { enabled, .. } => *enabled,
            Self::Submenu { items, .. } => !items.is_empty(),
            Self::Section { .. } | Self::Separator => false,
        }
    }

    /// Returns the display label of an item, submenu, or section header.
    #[inline]
    pub fn label(&self) -> Option<&str> {
        match self {
            Self::Item { label, .. }
            | Self::Submenu { label, .. }
            | Self::Section { label } => Some(label.as_str()),
            Self::Separator => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchor_placement_flips_automatically_on_all_monitor_edges() {
        let monitor = ScreenRect::new(0, 0, 1920, 1080);
        let menu = (220, 260);
        let margin = 8;
        let gap = 12;

        // 1. Above near top edge -> flips to Below
        let (x, y, resolved) =
            compute_menu_origin((500, 100), menu, monitor, AnchorPlacement::Above, margin, gap);
        assert_eq!(resolved, AnchorPlacement::Below);
        assert_eq!(y, 112);
        assert_eq!(x, 390);

        // 2. Below near bottom edge -> flips to Above
        let (x, y, resolved) =
            compute_menu_origin((500, 1000), menu, monitor, AnchorPlacement::Below, margin, gap);
        assert_eq!(resolved, AnchorPlacement::Above);
        assert_eq!(y, 1000 - 260 - 12);
        assert_eq!(x, 390);

        // 3. Right near right edge -> flips to Left
        let (x, y, resolved) =
            compute_menu_origin((1850, 400), menu, monitor, AnchorPlacement::Right, margin, gap);
        assert_eq!(resolved, AnchorPlacement::Left);
        assert_eq!(x, 1850 - 220 - 12);
        assert_eq!(y, 400);

        // 4. Left near left edge -> flips to Right
        let (x, y, resolved) =
            compute_menu_origin((100, 400), menu, monitor, AnchorPlacement::Left, margin, gap);
        assert_eq!(resolved, AnchorPlacement::Right);
        assert_eq!(x, 112);
        assert_eq!(y, 400);

        // 5. Cross-axis clamping keeps menu inside monitor bounds
        let (x, _, resolved) =
            compute_menu_origin((20, 900), menu, monitor, AnchorPlacement::Above, margin, gap);
        assert_eq!(resolved, AnchorPlacement::Above);
        assert_eq!(x, margin);

        // 6. Cursor placement opens down-right and flips left/up near bottom-right corner
        let (x, y, resolved) =
            compute_menu_origin((400, 300), menu, monitor, AnchorPlacement::Cursor, margin, 2);
        assert_eq!(resolved, AnchorPlacement::Below);
        assert_eq!((x, y), (402, 302));

        let (x, y, resolved) =
            compute_menu_origin((1850, 980), menu, monitor, AnchorPlacement::Cursor, margin, 2);
        assert_eq!(resolved, AnchorPlacement::Above);
        assert_eq!((x, y), (1850 - 220 - 2, 980 - 260 - 2));

        // 7. Over a button the menu's corner is where it is told, and never off the monitor
        let over = |at| compute_menu_origin(at, menu, monitor, AnchorPlacement::Over, margin, gap);
        assert_eq!(over((400, 300)), (400, 300, AnchorPlacement::Over));
        let (x, y, _) = over((1850, 980));
        assert_eq!((x, y), (1920 - margin - 220, 1080 - margin - 260));
    }

    #[test]
    fn recursive_submenu_and_shortcut_text_build_cleanly() {
        let entry = GlassMenuEntry::Submenu {
            label: "Tags".to_string(),
            icon: GlassMenuIcon::Tag,
            items: vec![
                GlassMenuEntry::Item {
                    id: 1,
                    label: "Copy".to_string(),
                    icon: GlassMenuIcon::Copy,
                    shortcut_text: Some("Ctrl+C".to_string()),
                    checked: false,
                    destructive: false,
                    enabled: true,
                },
                GlassMenuEntry::Separator,
            ],
        };
        assert!(entry.is_interactive());
        if let GlassMenuEntry::Submenu { items, .. } = entry {
            assert_eq!(items.len(), 2);
            assert!(items[0].is_interactive());
            assert!(!items[1].is_interactive());
        } else {
            panic!("expected Submenu");
        }
    }

    #[test]
    fn disabled_items_sections_and_empty_submenus_are_not_interactive() {
        let disabled = GlassMenuEntry::Item {
            id: 10,
            label: "Quit".to_string(),
            icon: GlassMenuIcon::Quit,
            shortcut_text: None,
            checked: false,
            destructive: true,
            enabled: false,
        };
        let section = GlassMenuEntry::section("View");
        let empty_sub = GlassMenuEntry::Submenu {
            label: "Empty".to_string(),
            icon: GlassMenuIcon::None,
            items: Vec::new(),
        };

        assert!(!disabled.is_interactive());
        assert_eq!(disabled.label(), Some("Quit"));
        assert!(!section.is_interactive());
        assert_eq!(section.label(), Some("View"));
        assert!(!empty_sub.is_interactive());
        assert_eq!(empty_sub.label(), Some("Empty"));
        assert_eq!(GlassMenuEntry::Separator.label(), None);
    }

    #[test]
    fn concentric_menu_radii_and_fade_curves_hold() {
        assert_eq!(concentric_menu_radii(1.0), (20.0, 6.0, 14.0));
        for scale in [1.0_f32, 1.1, 1.25, 1.5, 2.0, 2.5] {
            let (outer_r, inset, inner_r) = concentric_menu_radii(scale);
            assert_eq!(outer_r - inset, inner_r);
            assert_eq!(inner_r * 2.0, (MENU_ITEM_HEIGHT_DIPS * scale).round());
        }
        assert_eq!(open_fade_alpha(0.0), 0.0);
        assert_eq!(open_fade_alpha(OPEN_FADE_DURATION), 1.0);
        assert_eq!(close_fade_alpha(0.0), 1.0);
        assert_eq!(close_fade_alpha(CLOSE_FADE_DURATION), 0.0);
    }
}
