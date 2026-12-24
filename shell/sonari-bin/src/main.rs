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
    run_sonari_app(urls, env!("CARGO_PKG_VERSION")).context("running Sonari")
}

#[cfg(test)]
mod tests {
    const ICO: &[u8] = include_bytes!("../assets/mako-sonari.ico");

    #[test]
    fn app_icon_has_all_standard_windows_resolutions() {
        assert_eq!(u16::from_le_bytes([ICO[0], ICO[1]]), 0);
        assert_eq!(u16::from_le_bytes([ICO[2], ICO[3]]), 1);
        let count = usize::from(u16::from_le_bytes([ICO[4], ICO[5]]));
        let expected: &[u32] = &[16, 20, 24, 32, 40, 48, 64, 128, 256];
        assert_eq!(count, expected.len());

        let mut sizes = Vec::with_capacity(count);
        for index in 0..count {
            let dir = 6 + index * 16;
            let width = if ICO[dir] == 0 { 256 } else { u32::from(ICO[dir]) };
            let height = if ICO[dir + 1] == 0 { 256 } else { u32::from(ICO[dir + 1]) };
            assert_eq!(width, height, "icon entry {index} must be square");
            let len = u32::from_le_bytes([ICO[dir + 8], ICO[dir + 9], ICO[dir + 10], ICO[dir + 11]]) as usize;
            let off = u32::from_le_bytes([ICO[dir + 12], ICO[dir + 13], ICO[dir + 14], ICO[dir + 15]]) as usize;
            assert!(off + len <= ICO.len(), "icon entry {index} out of bounds");
            assert_eq!(&ICO[off..off + 8], b"\x89PNG\r\n\x1a\n", "icon entry {index} must be PNG");
            sizes.push(width);
        }
        sizes.sort_unstable();
        assert_eq!(sizes, expected);
    }
}
