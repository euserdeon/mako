//! The desktop in place of Explorer's (`mako-desktop.exe`): its windows, its files and what it
//! asks of Windows. What it looks like and how it answers is in the `desktop-ui` crate.

mod app;
mod drop_target;
mod explorer_icons;
pub(crate) mod files;
mod frames;
mod keep_alive;
mod quick_look;
mod service;
pub(crate) mod shell_open;
#[cfg(test)]
mod snapshot;
mod stacking;
mod surface;
mod window;

pub use app::run_desktop_app;
pub use explorer_icons::restore_explorer_icons;
pub use service::DesktopService;
