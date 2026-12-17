#![forbid(unsafe_code)]
//! The desktop Mako draws in place of Explorer's, made to look and behave as the one of macOS:
//! what lies on it and where, how it answers the pointer and the keyboard, its menus and its
//! drawing. No window, no file and no system call here: `platform-windows` has those, and
//! `mako-desktop.exe` joins the two.

pub mod grid;
pub mod items;
pub mod labels;
pub mod menu;
mod motion;
pub mod scene;
pub mod stacks;
pub mod ui;

pub use grid::{Display, Grid, GridMetrics, Node, NodeKey, NodeKind, Places};
pub use items::{DesktopItem, DiskKind, ItemKey, RawItem, merge};
pub use menu::{DesktopMenu, MenuAction, MenuKind};
pub use scene::{Look, Scene};
pub use ui::{DesktopUi, DropPlan, Effect, Key, Mods};
