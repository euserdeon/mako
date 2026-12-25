//! The extensions' buttons in the toolbar, one for each, as Safari has them: which show and in
//! what order, the pages each may read, and how its picture is made to sit with the others.

use serde::{Deserialize, Serialize};

use crate::window::IconBitmap;

/// More than anybody has: a file made by hand does not grow without end.
const MOST: usize = 500;
/// Channels this close to each other are a grey. Safari takes one of 24 for a picture of one
/// colour and one of 45 for a coloured one; what is between them nobody has measured.
const GREY: u32 = 34;
/// Colours this close are the same one.
const SAME: u32 = 24;
/// Pixels fainter than this do not say what colour a picture is, nor where it ends.
const SEEN: u32 = 128;
const TRACE: u32 = 8;

/// Where the buttons are, as the person left them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExtensionBar {
    /// The engine's ids, from the first button to the last. One that is not here goes after them.
    order: Vec<String>,
    /// Those whose button was taken out, the extension still on.
    hidden: Vec<String>,
}

impl ExtensionBar {
    pub fn shows(&self, id: &str) -> bool {
        !self.hidden.iter().any(|h| h == id)
    }

    /// Takes the button of `id` out, or puts it back.
    pub fn show(&mut self, id: &str, on: bool) {
        self.hidden.retain(|h| h != id);
        if !on {
            self.hidden.push(id.to_string());
        }
    }

    /// Of `ids`, those with a button, in the order of the buttons.
    pub fn row<'a>(&self, ids: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
        let mut row: Vec<&str> = ids.into_iter().filter(|id| self.shows(id)).collect();
        row.sort_by_key(|id| self.order.iter().position(|o| o == id).unwrap_or(usize::MAX));
        row
    }

    /// The buttons were left in the order of `row`. What is not on it (off, or taken out) keeps
    /// its place among them.
    pub fn arrange(&mut self, row: &[String]) {
        let mut next = row.iter();
        for slot in self.order.iter_mut().filter(|o| row.contains(o)) {
            if let Some(id) = next.next() {
                slot.clone_from(id);
            }
        }
        self.order.extend(next.cloned());
    }

    /// The extension is gone, and what was kept of it.
    pub fn forget(&mut self, id: &str) {
        self.order.retain(|o| o != id);
        self.hidden.retain(|h| h != id);
    }

    pub fn sanitize(&mut self) {
        for list in [&mut self.order, &mut self.hidden] {
            let mut seen = std::collections::HashSet::new();
            list.retain(|id| !id.is_empty() && seen.insert(id.clone()));
            list.truncate(MOST);
        }
    }
}

/// How many buttons there is room for, of `count` each `item` wide: all of them when they fit in
/// `room`, else as many as leave `more` for the "»" with the others.
pub fn fitting(count: usize, item: f32, room: f32, more: f32) -> usize {
    let fit = |room: f32| (room.max(0.0) / item.max(1.0) + 0.01) as usize;
    if fit(room) >= count { count } else { fit(room - more).min(count) }
}

/// The place in a row of `count` buttons, each `item` wide from `start`, that `x` is over.
pub fn slot_at(x: f32, start: f32, item: f32, count: usize) -> usize {
    (((x - start) / item.max(1.0)).max(0.0) as usize).min(count.saturating_sub(1))
}

/// Whether an extension with these match patterns may read the page at `url`.
pub fn reaches(hosts: &[String], url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    if !matches!(scheme, "http" | "https") {
        return false;
    }
    let (authority, path) = rest.find(['/', '?', '#']).map_or((rest, "/"), |at| rest.split_at(at));
    let authority = authority.rsplit('@').next().unwrap_or_default().to_ascii_lowercase();
    let host = authority.split_once(':').map_or(authority.as_str(), |(host, _)| host);
    let path = path.split('#').next().unwrap_or_default();
    // No extension goes into the shop they come from.
    if host == "chromewebstore.google.com" || (host == "chrome.google.com" && path.starts_with("/webstore")) {
        return false;
    }
    hosts.iter().any(|pattern| {
        if pattern == "<all_urls>" {
            return true;
        }
        let Some((theirs, rest)) = pattern.split_once("://") else {
            return false;
        };
        let (at, there) = rest.find('/').map_or((rest, "/*"), |n| rest.split_at(n));
        let at = at.to_ascii_lowercase();
        let same_host = match at.strip_prefix("*.") {
            _ if at == "*" || at == "*:*" => true,
            Some(domain) => host == domain || host.strip_suffix(domain).is_some_and(|sub| sub.ends_with('.')),
            None => at == host || at == authority || at.strip_suffix(":*") == Some(host),
        };
        (theirs == "*" || theirs == scheme) && same_host && globs(there.as_bytes(), path.as_bytes())
    })
}

/// Whether `text` is as `pattern` says, whose `*` is any run of letters.
fn globs(pattern: &[u8], text: &[u8]) -> bool {
    let (mut p, mut t) = (0, 0);
    let mut back = None;
    while t < text.len() {
        if pattern.get(p) == Some(&b'*') {
            back = Some((p, t));
            p += 1;
        } else if pattern.get(p) == Some(&text[t]) {
            p += 1;
            t += 1;
        } else if let Some((star, from)) = back {
            back = Some((star, from + 1));
            p = star + 1;
            t = from + 1;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&b| b == b'*')
}

/// An extension's picture, at the size of a button's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Face {
    pub picture: IconBitmap,
    /// Of one colour only: it takes the toolbar's, or the accent on a page it may read.
    pub plain: bool,
}

/// `icon` as Safari shows it: what is empty round it does not count, its longer side is `side`, and
/// it is in the middle of a square. None when there is nothing in it.
pub fn face(icon: &IconBitmap, side: u32) -> Option<Face> {
    let (w, h) = (icon.width as usize, icon.height as usize);
    if side == 0 || w == 0 || h == 0 || icon.bgra_premul.len() != w * h {
        return None;
    }
    let inside = |&(_, &p): &(usize, &u32)| p >> 24 >= TRACE;
    let seen = || icon.bgra_premul.iter().enumerate().filter(inside).map(|(n, _)| (n % w, n / w));
    let (x0, x1) = (seen().map(|p| p.0).min()?, seen().map(|p| p.0).max()? + 1);
    let (y0, y1) = (seen().map(|p| p.1).min()?, seen().map(|p| p.1).max()? + 1);
    let long = (x1 - x0).max(y1 - y0) as f32;
    let from = ((x0 + x1) as f32 * 0.5 - long * 0.5, (y0 + y1) as f32 * 0.5 - long * 0.5);
    let step = long / side as f32;
    let picture = resampled(icon, from, step, side);
    let plain = is_plain(&picture);
    let picture = if plain { cut_details(&picture) } else { picture };
    Some(Face { picture, plain })
}

/// The square of `side` pixels that starts at `from` of `icon`, each of them `step` of its wide.
fn resampled(icon: &IconBitmap, from: (f32, f32), step: f32, side: u32) -> IconBitmap {
    // Each pixel is what is under it, and no more: the edges stay whole.
    let half = step * 0.5;
    let weights = |at: f32, most: u32| -> Vec<(usize, f32)> {
        let (a, b) = (at - half, at + half);
        (a.floor().max(0.0) as usize..(b.ceil().max(0.0) as usize).min(most as usize))
            .map(|n| (n, ((n as f32 + 1.0).min(b) - (n as f32).max(a)).max(0.0) / (2.0 * half)))
            .collect()
    };
    let spans = |start: f32, most: u32| -> Vec<Vec<(usize, f32)>> {
        (0..side).map(|n| weights(start + (n as f32 + 0.5) * step, most)).collect()
    };
    let (across, down) = (spans(from.0, icon.width), spans(from.1, icon.height));
    let mut out = Vec::with_capacity((side * side) as usize);
    for ys in &down {
        for xs in &across {
            let mut sum = [0.0f32; 4];
            for &(y, wy) in ys {
                for &(x, wx) in xs {
                    let p = icon.bgra_premul[y * icon.width as usize + x];
                    for (n, part) in sum.iter_mut().enumerate() {
                        *part += (p >> (24 - n * 8) & 0xFF) as f32 * wx * wy;
                    }
                }
            }
            out.push(sum.iter().fold(0, |c, part| c << 8 | (part.round() as u32).min(255)));
        }
    }
    IconBitmap::new(side, side, out)
}

/// The red, green and blue of a premultiplied pixel, as they were.
fn colour(p: u32) -> [u32; 3] {
    let a = (p >> 24).max(1);
    [16, 8, 0].map(|at| (((p >> at & 0xFF) * 255 + a / 2) / a).min(255))
}

fn light([r, g, b]: [u32; 3]) -> u32 {
    (r * 77 + g * 150 + b * 29) >> 8
}

/// Whether the picture is of greys only, or of a single colour.
fn is_plain(picture: &IconBitmap) -> bool {
    let seen: Vec<[u32; 3]> = picture.bgra_premul.iter().filter(|&&p| p >> 24 >= SEEN).map(|&p| colour(p)).collect();
    if seen.is_empty() {
        return true;
    }
    // A few pixels on an edge do not make a picture another.
    let few = seen.len() / 50;
    let apart = |[r, g, b]: [u32; 3]| r.max(g).max(b) - r.min(g).min(b);
    if seen.iter().filter(|&&c| apart(c) > GREY).count() <= few {
        return true;
    }
    let mean = [0, 1, 2].map(|n| seen.iter().map(|c| c[n]).sum::<u32>() / seen.len() as u32);
    seen.iter().filter(|c| (0..3).any(|n| c[n].abs_diff(mean[n]) > SAME)).count() <= few
}

/// A picture of one colour is only its shape. What is drawn inside it in another tone (white
/// letters on a grey plate) would be lost: it is cut out.
fn cut_details(picture: &IconBitmap) -> IconBitmap {
    let mut tones: Vec<u32> = picture.bgra_premul.iter().filter(|&&p| p >> 24 >= SEEN).map(|&p| light(colour(p))).collect();
    if tones.is_empty() {
        return picture.clone();
    }
    tones.sort_unstable();
    let most = tones[tones.len() / 2];
    let cut = |&p: &u32| {
        let a = p >> 24;
        let far = (light(colour(p)).abs_diff(most) as f32 - 64.0) / 64.0;
        let a = (a as f32 * (1.0 - far.clamp(0.0, 1.0))).round() as u32;
        a << 24
    };
    IconBitmap::new(picture.width, picture.height, picture.bgra_premul.iter().map(cut).collect())
}

/// The shape of `picture` in `argb`.
pub fn tinted(picture: &IconBitmap, argb: u32) -> IconBitmap {
    let own = argb >> 24;
    let tint = |&p: &u32| {
        let a = ((p >> 24) * own + 127) / 255;
        [16, 8, 0].iter().fold(a << 24, |c, &at| c | (((argb >> at & 0xFF) * a + 127) / 255) << at)
    };
    IconBitmap::new(picture.width, picture.height, picture.bgra_premul.iter().map(tint).collect())
}

/// `picture` without its colours.
pub fn greyed(picture: &IconBitmap) -> IconBitmap {
    let grey = |&p: &u32| {
        let tone = light([p >> 16 & 0xFF, p >> 8 & 0xFF, p & 0xFF]);
        p & 0xFF00_0000 | tone << 16 | tone << 8 | tone
    };
    IconBitmap::new(picture.width, picture.height, picture.bgra_premul.iter().map(grey).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| id.to_string()).collect()
    }

    fn picture(w: u32, h: u32, at: impl Fn(u32, u32) -> u32) -> IconBitmap {
        IconBitmap::new(w, h, (0..w * h).map(|n| at(n % w, n / w)).collect())
    }

    #[test]
    fn a_new_extension_goes_after_those_already_there() {
        let mut bar = ExtensionBar::default();
        assert_eq!(bar.row(["b", "a"]), ["b", "a"], "as they come until one is moved");
        bar.arrange(&ids(&["a", "b"]));
        assert_eq!(bar.row(["b", "a", "new"]), ["a", "b", "new"]);
    }

    #[test]
    fn a_button_taken_out_comes_back_to_its_place() {
        let mut bar = ExtensionBar::default();
        bar.arrange(&ids(&["a", "b", "c"]));
        bar.show("b", false);
        assert_eq!(bar.row(["a", "b", "c"]), ["a", "c"]);
        // Moving the others does not lose the one that is out.
        bar.arrange(&ids(&["c", "a"]));
        assert_eq!(bar.row(["a", "b", "c"]), ["c", "a"]);
        bar.show("b", true);
        assert_eq!(bar.row(["a", "b", "c"]), ["c", "b", "a"]);
        assert!(bar.shows("never seen"));
    }

    #[test]
    fn what_is_kept_survives_the_file_and_a_bad_one() {
        let mut bar = ExtensionBar::default();
        bar.arrange(&ids(&["a", "b"]));
        bar.show("a", false);
        let json = serde_json::to_string(&bar).unwrap();
        assert_eq!(serde_json::from_str::<ExtensionBar>(&json).unwrap(), bar);
        assert_eq!(serde_json::from_str::<ExtensionBar>("{}").unwrap(), ExtensionBar::default());
        let mut bad: ExtensionBar = serde_json::from_str(r#"{"order":["a","","a","b"],"hidden":["",""]}"#).unwrap();
        bad.sanitize();
        assert_eq!(bad, ExtensionBar { order: ids(&["a", "b"]), hidden: Vec::new() });
        bar.forget("a");
        assert_eq!(bar.row(["a", "b"]), ["b", "a"], "nothing is left of it");
    }

    #[test]
    fn those_that_do_not_fit_leave_room_for_the_more_button() {
        assert_eq!(fitting(3, 36.0, 108.0, 45.0), 3, "exactly");
        assert_eq!(fitting(3, 36.0, 107.0, 45.0), 1, "two and the button do not");
        assert_eq!(fitting(3, 36.0, 40.0, 45.0), 0);
        assert_eq!(fitting(0, 36.0, -5.0, 45.0), 0);
        assert_eq!(slot_at(100.0, 100.0, 36.0, 3), 0);
        assert_eq!(slot_at(137.0, 100.0, 36.0, 3), 1);
        assert_eq!((slot_at(0.0, 100.0, 36.0, 3), slot_at(999.0, 100.0, 36.0, 3)), (0, 2));
    }

    #[test]
    fn an_extension_reads_only_the_pages_it_asked_for() {
        let on = |hosts: &[&str], url: &str| reaches(&ids(hosts), url);
        assert!(on(&["<all_urls>"], "https://a.com/x"));
        assert!(on(&["*://*/*"], "http://a.com"));
        assert!(on(&["https://*.a.com/*"], "https://a.com/") && on(&["https://*.a.com/*"], "https://b.a.com/x?y#z"));
        assert!(!on(&["https://*.a.com/*"], "https://nota.com/") && !on(&["https://*.a.com/*"], "http://a.com/"));
        assert!(on(&["*://a.com/watch*"], "https://a.com/watch?v=1") && !on(&["*://a.com/watch*"], "https://a.com/other"));
        assert!(on(&["http://localhost:*/*"], "http://localhost:8080/x") && on(&["http://localhost/*"], "http://localhost:8080/x"));
        assert!(on(&["*://A.com/*"], "https://user@a.COM/"), "names ignore case");
        for url in ["sonari://start", "about:blank", "", "chrome-extension://abc/p.html", "file:///C:/a.html"] {
            assert!(!on(&["<all_urls>"], url), "{url}");
        }
        assert!(!on(&["<all_urls>"], "https://chromewebstore.google.com/detail/x") && !on(&["<all_urls>"], "https://chrome.google.com/webstore/x"));
        assert!(!on(&[], "https://a.com/"));
    }

    #[test]
    fn a_picture_is_cut_to_what_is_in_it() {
        // A bar 40 by 20 in a corner of an empty 128: its longer side is the button's.
        let icon = picture(128, 128, |x, y| if (10..50).contains(&x) && (90..110).contains(&y) { 0xFFFF_0000 } else { 0 });
        let face = face(&icon, 20).unwrap();
        assert_eq!((face.picture.width, face.picture.height), (20, 20));
        let filled = |y: usize| face.picture.bgra_premul[y * 20..(y + 1) * 20].iter().filter(|&&p| p >> 24 == 255).count();
        assert_eq!((filled(0), filled(10), filled(19)), (0, 20, 0), "in the middle, from side to side");
        assert!(super::face(&picture(8, 8, |_, _| 0), 20).is_none());
        // One smaller than the button is made larger, its edges whole.
        assert!(super::face(&picture(4, 4, |_, _| 0xFF00_00FF), 19).unwrap().picture.bgra_premul.iter().all(|p| p >> 24 == 255));
    }

    #[test]
    fn greys_and_a_single_colour_are_plain_and_two_colours_are_not() {
        let plain = |f: &dyn Fn(u32, u32) -> u32| face(&picture(32, 32, f), 19).unwrap().plain;
        assert!(plain(&|_, _| 0xFF82_8282));
        assert!(plain(&|x, _| if x < 16 { 0xFF20_2020 } else { 0xFFE0_E0E0 }), "greys, however far apart");
        assert!(plain(&|_, _| 0xFF82_8282 + 0x18), "a spread of 24");
        assert!(plain(&|_, _| 0xFF80_0000), "a single colour");
        assert!(!plain(&|x, _| if x < 16 { 0xFF80_0000 } else { 0xFFFF_FFFF }), "white on it is another");
        assert!(!plain(&|x, _| if x < 16 { 0xFF40_80F0 } else { 0xFFF0_8040 }));
    }

    #[test]
    fn a_plain_picture_keeps_what_is_drawn_inside_it() {
        // White letters on a grey plate.
        let icon = picture(20, 20, |x, y| if (8..12).contains(&x) && (4..16).contains(&y) { 0xFFFF_FFFF } else { 0xFF60_6060 });
        let face = face(&icon, 20).unwrap();
        let shape = tinted(&face.picture, 0xFF00_7AFF);
        assert_eq!((shape.bgra_premul[0], shape.bgra_premul[10 * 20 + 10]), (0xFF00_7AFF, 0));
        let faint = tinted(&face.picture, 0x80FF_FFFF);
        assert_eq!(faint.bgra_premul[0], 0x8080_8080, "still multiplied by its own");
    }

    #[test]
    fn without_its_colours_a_picture_keeps_its_shape() {
        let grey = greyed(&picture(2, 1, |x, _| if x == 0 { 0x8000_8000 } else { 0 }));
        let p = grey.bgra_premul[0];
        assert_eq!((p >> 24, p & 0xFF, grey.bgra_premul[1]), (0x80, p >> 16 & 0xFF, 0));
        assert!(p & 0xFF <= 0x80);
    }
}
