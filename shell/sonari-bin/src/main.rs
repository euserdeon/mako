#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! Sonari entry point (`mako-sonari.exe`), Mako's web browser.
//!
//! Each launch opens a window with a tab for every address or file given on the command line,
//! or one new tab. All OS interop lives in `platform-windows`.

#[cfg(not(windows))]
fn main() -> anyhow::Result<()> {
    anyhow::bail!("mako-sonari currently targets Windows");
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use anyhow::Context;
    use platform_windows::{enable_per_monitor_v2, run_sonari_app};

    enable_per_monitor_v2();
    let urls: Vec<String> = std::env::args().skip(1).collect();
    run_sonari_app(urls).context("running Sonari")
}
