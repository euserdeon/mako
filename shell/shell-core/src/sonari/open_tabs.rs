//! The tabs another browser had open, from the file it keeps to open them again: Chromium's
//! `Session_*`, a list of what was done to its windows and tabs, and Firefox's `sessionstore`.

use std::collections::BTreeMap;

use serde_json::Value;

/// How many tabs of another browser come over.
const MOST_TABS: usize = 500;
/// What a Firefox session is never larger than, whatever the file says.
const MOST_BYTES: usize = 256 << 20;

/// A page another browser had open.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenTab {
    pub url: String,
    pub title: String,
}

/// Those of `tabs` that are of the web, in their order.
fn of_the_web(tabs: impl Iterator<Item = OpenTab>) -> Vec<OpenTab> {
    tabs.filter(|tab| tab.url.starts_with("http://") || tab.url.starts_with("https://")).take(MOST_TABS).collect()
}

/// Reads one value after another from what a file holds.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }

    fn byte(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn short(&mut self) -> Option<usize> {
        self.take(2).map(|b| usize::from(u16::from_le_bytes([b[0], b[1]])))
    }

    fn int(&mut self) -> Option<i32> {
        self.take(4).map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// `count` things of `size` bytes, and what fills them up to four.
    fn padded(&mut self, count: i32, size: usize) -> Option<&'a [u8]> {
        let bytes = usize::try_from(count).ok()?.checked_mul(size)?;
        let taken = self.take(bytes)?;
        self.take(bytes.next_multiple_of(4) - bytes)?;
        Some(taken)
    }
}

#[derive(Default)]
struct ChromiumTab {
    window: i32,
    at: i32,
    /// Its history, and where in it the tab is.
    pages: BTreeMap<i32, OpenTab>,
    now: i32,
}

/// The tabs that were open when a Chromium browser (Chrome, Edge, Brave, Vivaldi, Opera) wrote its
/// session `file`: window by window, in the order of their tab bars. None when it is not one, or is
/// of a kind not known.
pub fn chromium_open_tabs(file: &[u8]) -> Option<Vec<OpenTab>> {
    let mut file = Reader(file);
    // 2 and 4 are encrypted.
    if file.take(4)? != b"SNSS" || !matches!(file.int()?, 1 | 3) {
        return None;
    }
    let mut tabs: BTreeMap<i32, ChromiumTab> = BTreeMap::new();
    let mut kinds: BTreeMap<i32, i32> = BTreeMap::new();
    // The last of it may have been cut short.
    while let Some(line) = file.short().and_then(|size| file.take(size)) {
        let mut line = Reader(line);
        let Some(command) = line.byte() else {
            continue;
        };
        // What a page is comes in a parcel, its size first.
        if command == 6 {
            line.int();
        }
        let (Some(id), second) = (line.int(), line.int()) else {
            continue;
        };
        match (command, second) {
            (0, Some(tab)) => tabs.entry(tab).or_default().window = id,
            (2, Some(at)) => tabs.entry(id).or_default().at = at,
            // The pages from one on were dropped.
            (5, Some(from)) => tabs.entry(id).or_default().pages.retain(|&at, _| at < from),
            (6, Some(at)) => {
                if let Some(page) = chromium_page(&mut line) {
                    tabs.entry(id).or_default().pages.insert(at, page);
                }
            }
            (7, Some(now)) => tabs.entry(id).or_default().now = now,
            (9, Some(kind)) => {
                kinds.insert(id, kind);
            }
            (11, Some(count)) => tabs.entry(id).or_default().drop_pages(0, count),
            (16, _) => {
                tabs.remove(&id);
            }
            (17, _) => tabs.retain(|_, tab| tab.window != id),
            (24, Some(from)) => {
                if let Some(count) = line.int() {
                    tabs.entry(id).or_default().drop_pages(from, count);
                }
            }
            _ => {}
        }
    }
    // Windows with a tab bar: not pop-ups, apps or developer tools.
    let mut tabs: Vec<ChromiumTab> = tabs.into_values().filter(|tab| kinds.get(&tab.window).is_none_or(|&kind| kind == 0)).collect();
    tabs.sort_by_key(|tab| (tab.window, tab.at));
    Some(of_the_web(tabs.into_iter().filter_map(ChromiumTab::page)))
}

impl ChromiumTab {
    /// `count` pages from `from` on are gone, and those after them take their place.
    fn drop_pages(&mut self, from: i32, count: i32) {
        let end = from.saturating_add(count.max(0));
        if self.now >= end {
            self.now -= end - from;
        } else if self.now >= from {
            self.now = from - 1;
        }
        self.pages = std::mem::take(&mut self.pages)
            .into_iter()
            .filter(|(at, _)| !(from..end).contains(at))
            .map(|(at, page)| (if at >= end { at - (end - from) } else { at }, page))
            .collect();
    }

    /// The page it shows: the one it is at, or the nearest there is.
    fn page(mut self) -> Option<OpenTab> {
        let at = self.pages.range(self.now..).next().or_else(|| self.pages.iter().next_back()).map(|(&at, _)| at)?;
        self.pages.remove(&at)
    }
}

fn chromium_page(line: &mut Reader<'_>) -> Option<OpenTab> {
    let count = line.int()?;
    let url = String::from_utf8_lossy(line.padded(count, 1)?).into_owned();
    let title = line.int().and_then(|count| line.padded(count, 2)).unwrap_or_default();
    let title: Vec<u16> = title.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    Some(OpenTab { url, title: String::from_utf16_lossy(&title) })
}

/// The tabs that were open when Firefox wrote its session `file` (`sessionstore.jsonlz4`).
pub fn firefox_open_tabs(file: &[u8]) -> Option<Vec<OpenTab>> {
    let mut file = Reader(file);
    if file.take(8)? != b"mozLz40\0" {
        return None;
    }
    let size = usize::try_from(file.int()?).ok().filter(|&size| size <= MOST_BYTES)?;
    let session: Value = serde_json::from_slice(&unpack(file, size)?).ok()?;
    let list = |of: &Value, name: &str| of.get(name).and_then(Value::as_array).cloned().unwrap_or_default();
    let windows = list(&session, "windows");
    let shown = |tab: &Value| {
        let pages = list(tab, "entries");
        // Counted from one.
        let at = tab.get("index").and_then(Value::as_u64).and_then(|n| usize::try_from(n).ok()).unwrap_or(pages.len());
        let page = pages.get(at.saturating_sub(1)).or_else(|| pages.last())?;
        let text = |name: &str| page.get(name).and_then(Value::as_str).unwrap_or_default().to_string();
        Some(OpenTab { url: text("url"), title: text("title") })
    };
    let tabs: Vec<Value> = windows.iter().flat_map(|window| list(window, "tabs")).collect();
    Some(of_the_web(tabs.iter().filter_map(shown)))
}

/// Unpacks a block of LZ4 into the `size` bytes it says it has.
fn unpack(mut block: Reader<'_>, size: usize) -> Option<Vec<u8>> {
    let mut out: Vec<u8> = Vec::new();
    // Fifteen means that more of the length follows.
    let long = |block: &mut Reader<'_>, short: u8| {
        let mut length = usize::from(short);
        if short == 15 {
            loop {
                let more = block.byte()?;
                length += usize::from(more);
                if more != 255 {
                    break;
                }
            }
        }
        Some(length)
    };
    while let Some(token) = block.byte() {
        let plain = long(&mut block, token >> 4)?;
        out.extend_from_slice(block.take(plain)?);
        // The last piece has nothing to repeat.
        if block.0.is_empty() {
            break;
        }
        let back = block.short()?;
        let again = long(&mut block, token & 15)? + 4;
        let from = out.len().checked_sub(back).filter(|_| back > 0)?;
        if out.len() + again > size {
            return None;
        }
        for n in 0..again {
            out.push(out[from + n]);
        }
    }
    (out.len() == size).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session file with `lines`: each a command and what it holds.
    fn session(version: i32, lines: &[(u8, Vec<u8>)]) -> Vec<u8> {
        let mut file = b"SNSS".to_vec();
        file.extend(version.to_le_bytes());
        for (command, held) in lines {
            file.extend((held.len() as u16 + 1).to_le_bytes());
            file.push(*command);
            file.extend(held);
        }
        file
    }

    fn ints(numbers: &[i32]) -> Vec<u8> {
        numbers.iter().flat_map(|n| n.to_le_bytes()).collect()
    }

    fn page(tab: i32, at: i32, url: &str, title: &str) -> (u8, Vec<u8>) {
        let mut held = ints(&[0, tab, at, url.len() as i32]);
        held.extend(url.bytes());
        held.resize(held.len().next_multiple_of(4), 0);
        let title: Vec<u16> = title.encode_utf16().collect();
        held.extend((title.len() as i32).to_le_bytes());
        held.extend(title.iter().flat_map(|c| c.to_le_bytes()));
        held.resize(held.len().next_multiple_of(4), 0);
        held.extend([1, 2, 3, 4]);
        (6, held)
    }

    fn urls(tabs: Option<Vec<OpenTab>>) -> Vec<String> {
        tabs.expect("a session").into_iter().map(|tab| tab.url).collect()
    }

    #[test]
    fn a_chromium_session_gives_the_tabs_still_open_in_their_order() {
        let lines = [
            (9, ints(&[1, 0])),
            (0, ints(&[1, 11])),
            (2, ints(&[11, 1])),
            page(11, 0, "https://a.com/", "A"),
            page(11, 1, "https://a.com/then", "Ação"),
            (7, ints(&[11, 1])),
            (0, ints(&[1, 12])),
            (2, ints(&[12, 0])),
            page(12, 0, "https://b.com/", "B"),
            // Closed; the browser's own page; a pop-up's; and a window closed before the others.
            (0, ints(&[1, 13])),
            page(13, 0, "https://closed.com/", ""),
            (16, ints(&[13, 0, 0, 0])),
            (0, ints(&[1, 14])),
            page(14, 0, "chrome://newtab/", "New Tab"),
            (9, ints(&[2, 1])),
            (0, ints(&[2, 21])),
            page(21, 0, "https://popup.com/", ""),
            (0, ints(&[3, 31])),
            page(31, 0, "https://gone.com/", ""),
            (17, ints(&[3, 0, 0, 0])),
        ];
        let file = session(3, &lines);
        let tabs = chromium_open_tabs(&file).expect("a session");
        assert_eq!(tabs, [
            OpenTab { url: "https://b.com/".into(), title: "B".into() },
            OpenTab { url: "https://a.com/then".into(), title: "Ação".into() },
        ]);
        // Cut anywhere, it is read as far as it goes.
        for end in 0..file.len() {
            let _ = chromium_open_tabs(&file[..end]);
        }
        assert_eq!(chromium_open_tabs(&session(2, &[])), None, "encrypted");
        assert_eq!(chromium_open_tabs(b"something else"), None);
        assert_eq!(chromium_open_tabs(b""), None);
    }

    #[test]
    fn a_chromium_tab_is_at_the_page_it_went_back_to() {
        let pages = |after: &[(u8, Vec<u8>)]| {
            let mut lines = vec![(0, ints(&[1, 5]))];
            lines.extend((0..4).map(|n| page(5, n, &format!("https://s.com/{n}"), "")));
            lines.extend_from_slice(after);
            urls(chromium_open_tabs(&session(1, &lines)))
        };
        assert_eq!(pages(&[(7, ints(&[5, 2]))]), ["https://s.com/2"]);
        assert_eq!(pages(&[(7, ints(&[5, 3])), (5, ints(&[5, 2]))]), ["https://s.com/1"], "the nearest there is");
        assert_eq!(pages(&[(7, ints(&[5, 3])), (11, ints(&[5, 2]))]), ["https://s.com/3"]);
        assert_eq!(pages(&[(7, ints(&[5, 3])), (24, ints(&[5, 1, 2]))]), ["https://s.com/3"]);
        assert_eq!(pages(&[(7, ints(&[5, 2])), (24, ints(&[5, 1, 2]))]), ["https://s.com/0"]);
        assert!(pages(&[(24, ints(&[5, 0, i32::MAX]))]).is_empty());
        assert_eq!(pages(&[(7, ints(&[5, 0])), (24, ints(&[5, -9, i32::MIN]))]), ["https://s.com/0"]);
    }

    /// The simplest LZ4 there is: all of it plain, but for one piece repeated at its start.
    fn packed(text: &str) -> Vec<u8> {
        let mut file = b"mozLz40\0".to_vec();
        file.extend((text.len() as i32 + 8).to_le_bytes());
        // Two spaces, then eight more made of them.
        file.extend([(2 << 4) | 4, b' ', b' ', 2, 0]);
        let rest = &text.as_bytes()[2..];
        file.push(15 << 4);
        let mut left = rest.len() - 15;
        while left >= 255 {
            file.push(255);
            left -= 255;
        }
        file.push(left as u8);
        file.extend(rest);
        file
    }

    #[test]
    fn a_firefox_session_gives_the_page_each_tab_shows() {
        let json = r#"  {"windows":[{"tabs":[
            {"entries":[{"url":"https://a.com/","title":"A"},{"url":"https://a.com/2","title":"A2"}],"index":1},
            {"entries":[{"url":"about:newtab"}],"index":1},{"entries":[]},
            {"entries":[{"url":"https://b.com/","title":"Olá"}]}]},
            {"tabs":[{"entries":[{"url":"https://c.com/"}],"index":9}]}],
            "_closedWindows":[{"tabs":[{"entries":[{"url":"https://closed.com/"}],"index":1}]}]}"#;
        let file = packed(json);
        assert_eq!(urls(firefox_open_tabs(&file)), ["https://a.com/", "https://b.com/", "https://c.com/"]);
        for end in 0..file.len() {
            assert_eq!(firefox_open_tabs(&file[..end]), None);
        }
        let mut wrong = file.clone();
        wrong[15] = 9;
        assert_eq!(firefox_open_tabs(&wrong), None, "it repeats what is not there");
        assert_eq!(firefox_open_tabs(b"{}"), None);
    }
}
