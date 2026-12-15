//! Mako's launcher: one tap of the Windows key and a drop wells up out of the Dock and opens, in
//! one motion, into a panel of apps, recent files and search that never leaves the Dock's glass.
//!
//! - `win_key` hears the lone tap (and keeps Start shut).
//! - `docks` is where every Dock says where its glass is, and hears that the launcher is open on
//!   its display (a hidden Dock then comes up with it).
//! - `pour` is the shape of the glass and its motion.
//! - `usage` tells which apps are used most.
//!
//! What it shows is `glass_panels`' `launcher_panel`.

pub(crate) mod docks;
pub(crate) mod pour;
pub(crate) mod usage;
pub(crate) mod win_key;

#[cfg(test)]
pub(crate) mod snapshots;

pub use docks::{
    DockGlass, DockSide, close_launcher, dock_glass_on, forget_dock_glass, launcher_open,
    launcher_open_on, publish_dock_glass,
};
pub use win_key::LauncherKey;
