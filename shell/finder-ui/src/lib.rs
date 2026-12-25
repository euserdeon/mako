#![forbid(unsafe_code)]
//! Layout geometry, viewport virtualization, smooth spring scrolling, hit-testing,
//! and interaction controller for Mako Finder.

pub mod controller;
pub mod hit_test;
pub mod layout;
pub mod repaint;
pub mod scroll;

pub use controller::{
    ContextMenuKind, DirtyRegion, FinderCommand, FinderController, FinderEffect, FinderFocus,
    KeyCode, MenuFacts, Modifiers, MouseButton, Place, Spacing, UiInput,
};
pub use hit_test::{FinderHitTarget, InspectorActionKind, TrafficLightKind, hit_test};
pub use layout::{
    StripButton, StripDeed, StripLayout,
    BatchRenameLayout, ColumnHeaderLayout, FinderLayout, GoToFolderLayout, IconCellLayout,
    ListRowLayout, MillerColumnLayout, MillerInspectorLayout, PathBarSegmentLayout,
    PickerFooterLayout, PreviewInspectorLayout, QuickLookLayout, SidebarItemLayout,
    SidebarSectionLayout, TabItemLayout, ToolbarLayout, TrafficLightsLayout, visible_index_range,
};
pub use mako_chrome::{ChromeHitTarget, ChromeLayout, WindowChromeState};
pub use repaint::{FilesRepaint, Slide};
pub use scroll::SmoothScroller;
