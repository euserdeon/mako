#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! `mako-desktop.exe`: the desktop in place of Explorer's. The Dock starts it while
//! `Settings → Desktop` is on, and it goes when the Dock does.

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    platform_windows::run_desktop_app().map_err(|why| anyhow::anyhow!(why))
}

#[cfg(not(windows))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("mako-desktop runs on Windows only");
}
