//! Sites' icons kept on disk, so History and the address field show a site's own icon long after
//! its tab closed. One small file per site: its size, then its premultiplied pixels. A file is
//! read only when a line of that site comes on screen.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use shell_core::IconBitmap;

/// The largest icon kept, on a side.
const MOST: u32 = 256;

pub(super) struct Store {
    dir: Option<PathBuf>,
    /// Sites with no icon on disk, not looked for again.
    missing: HashSet<String>,
}

impl Store {
    /// Icons in `dir`, or none kept at all (a private window).
    pub(super) fn new(dir: Option<PathBuf>) -> Self {
        Self { dir, missing: HashSet::new() }
    }

    fn path(dir: &Path, site: &str) -> PathBuf {
        let name: String = site
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' })
            .collect();
        dir.join(format!("{name}.icon"))
    }

    /// Keeps `icon` as `site`'s.
    pub(super) fn save(&mut self, site: &str, icon: &IconBitmap) {
        let Some(dir) = &self.dir else {
            return;
        };
        if icon.width == 0 || icon.height == 0 || icon.width > MOST || icon.height > MOST {
            return;
        }
        let _ = std::fs::create_dir_all(dir);
        let _ = std::fs::write(Self::path(dir, site), encode(icon));
        self.missing.remove(site);
    }

    /// Where they are kept; nowhere in a private window.
    pub(super) fn dir(&self) -> Option<PathBuf> {
        self.dir.clone()
    }

    /// Whether `site` has one kept.
    pub(super) fn has(&self, site: &str) -> bool {
        self.dir.as_ref().is_some_and(|dir| Self::path(dir, site).is_file())
    }

    /// Sites that had none are looked for again: another window, or an import, may have kept theirs.
    pub(super) fn look_again(&mut self) {
        self.missing.clear();
    }

    /// `site`'s icon from disk, if one was kept.
    pub(super) fn load(&mut self, site: &str) -> Option<IconBitmap> {
        let dir = self.dir.as_ref()?;
        if self.missing.contains(site) {
            return None;
        }
        let icon = std::fs::read(Self::path(dir, site)).ok().and_then(|bytes| decode(&bytes));
        if icon.is_none() {
            self.missing.insert(site.to_string());
        }
        icon
    }

    /// Forgets every kept icon.
    pub(super) fn clear(&mut self) {
        if let Some(dir) = &self.dir {
            let _ = std::fs::remove_dir_all(dir);
        }
        self.missing.clear();
    }
}

fn encode(icon: &IconBitmap) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + icon.bgra_premul.len() * 4);
    out.extend(icon.width.to_le_bytes());
    out.extend(icon.height.to_le_bytes());
    for px in &icon.bgra_premul {
        out.extend(px.to_le_bytes());
    }
    out
}

fn decode(bytes: &[u8]) -> Option<IconBitmap> {
    let word = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let (w, h) = (word(0)?, word(4)?);
    if w == 0 || h == 0 || w > MOST || h > MOST || bytes.len() != 8 + (w * h * 4) as usize {
        return None;
    }
    let (words, _) = bytes[8..].as_chunks::<4>();
    let pixels = words.iter().map(|w| u32::from_le_bytes(*w)).collect();
    Some(IconBitmap::new(w, h, pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_comes_back_as_it_was_kept_and_a_bad_file_is_none() {
        let dir = std::env::temp_dir().join(format!("sonari-favicons-{}", std::process::id()));
        let mut store = Store::new(Some(dir.clone()));
        let icon = IconBitmap::new(2, 2, vec![0xFF_102030, 0x80_406080, 0, 0xFF_FFFFFF]);
        store.save("www.example.com", &icon);
        assert_eq!(store.load("www.example.com"), Some(icon));
        assert_eq!(store.load("nowhere.example"), None);
        assert!(store.has("www.example.com") && !store.has("nowhere.example"));
        // Another window keeps one for a site this one had looked for.
        Store::new(Some(dir.clone())).save("nowhere.example", &IconBitmap::new(1, 1, vec![0xFF_010203]));
        assert_eq!(store.load("nowhere.example"), None, "not read from disk at each letter typed");
        store.look_again();
        assert!(store.load("nowhere.example").is_some());
        assert!(decode(&[1, 0, 0, 0, 1, 0, 0, 0, 9]).is_none(), "a cut file");
        store.clear();
        assert_eq!(Store::new(Some(dir)).load("www.example.com"), None);
        assert_eq!(Store::new(None).load("www.example.com"), None, "a private window keeps none");
    }
}
