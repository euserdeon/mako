//! A file brought in several parts at once: which connection brings which bytes, what one that is
//! done takes over from the others, what a server has to say for it to work, and what is written
//! down to go on another day.
//!
//! That a connection with nothing left halves what the slowest one still has is the way of AB Download
//! Manager (<https://github.com/amir1376/ab-download-manager>, Apache-2.0), written anew here.

use serde::{Deserialize, Serialize};

/// How many connections bring one file.
pub const CONNECTIONS: usize = 8;
/// A part is not split into less than this: a new connection has its price.
pub const LEAST_PART: u64 = 1 << 20;
/// A smaller file is in before the parts would be under way.
pub const LEAST_FILE: u64 = 10 << 20;
/// After this many failures in a row, with nothing come in between, it is given up for now.
pub const MOST_FAILURES: u32 = 6;

/// What tells one version of a file from another, as its server gives it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mark {
    Tag(String),
    Date(String),
}

impl Mark {
    /// The tag when there is one that says the bytes are the same (a weak one, `W/"…"`, does not),
    /// the date otherwise.
    pub fn of(etag: Option<&str>, modified: Option<&str>) -> Option<Self> {
        let said = |text: Option<&str>| text.map(str::trim).filter(|t| !t.is_empty()).map(String::from);
        said(etag)
            .filter(|tag| tag.starts_with('"'))
            .map(Self::Tag)
            .or_else(|| said(modified).map(Self::Date))
    }

    /// As `If-Range` takes it.
    pub fn text(&self) -> &str {
        match self {
            Self::Tag(text) | Self::Date(text) => text,
        }
    }
}

/// What a server answered to a request for some of a file's bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reply {
    pub status: u32,
    /// `Content-Range`, as it came.
    pub range: Option<String>,
    pub encoding: Option<String>,
    pub etag: Option<String>,
    pub modified: Option<String>,
}

/// What an answer means for the part it was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Good,
    /// Not now, or not so many at once.
    Busy,
    /// Not in parts, not to us, or no longer the same file.
    No,
}

/// `bytes 0-99/1234`: the first byte, the last one and the size of the whole file.
pub fn content_range(text: &str) -> Option<(u64, u64, u64)> {
    let text = text.trim();
    let unit = text.get(..5).filter(|unit| unit.eq_ignore_ascii_case("bytes"))?;
    let (span, total) = text[unit.len()..].trim().split_once('/')?;
    let (first, last) = span.split_once('-')?;
    let (first, last, total) = (first.trim().parse().ok()?, last.trim().parse().ok()?, total.trim().parse().ok()?);
    (first <= last && last < total).then_some((first, last, total))
}

impl Reply {
    pub fn mark(&self) -> Option<Mark> {
        Mark::of(self.etag.as_deref(), self.modified.as_deref())
    }

    /// Whether what comes is the file's bytes from `from` on, of a file of `total` bytes that is
    /// still the one `mark` tells of.
    pub fn verdict(&self, from: u64, total: u64, mark: Option<&Mark>) -> Verdict {
        match self.status {
            206 => {}
            408 | 425 | 429 | 500..=599 => return Verdict::Busy,
            _ => return Verdict::No,
        }
        // Packed on its way, the bytes would not be the file's.
        let plain = self.encoding.as_deref().is_none_or(|e| e.trim().is_empty() || e.trim().eq_ignore_ascii_case("identity"));
        let span = self.range.as_deref().and_then(content_range);
        let there = span.is_some_and(|(first, _, size)| first == from && size == total);
        let same = mark.is_none_or(|mark| self.mark().is_none_or(|now| now == *mark));
        if plain && there && same { Verdict::Good } else { Verdict::No }
    }
}

/// Some of a file's bytes, from `from` up to `to` (not included), in as far as `at`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub from: u64,
    pub at: u64,
    pub to: u64,
    /// How many bytes from `at` on are being written: they are not another's any more.
    #[serde(skip)]
    held: u64,
    /// A connection brings it.
    #[serde(skip)]
    busy: bool,
}

impl Part {
    fn new(from: u64, to: u64) -> Self {
        Self { from, at: from, to, ..Self::default() }
    }

    fn left(&self) -> u64 {
        self.to - self.at - self.held
    }

    fn is_done(&self) -> bool {
        self.at >= self.to
    }
}

/// How a file is brought. Its parts keep their numbers: one split off goes last.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub total: u64,
    pub mark: Option<Mark>,
    pub parts: Vec<Part>,
}

impl Plan {
    /// A file of `total` bytes in as many equal parts as `connections`, none too small.
    pub fn new(total: u64, mark: Option<Mark>, connections: usize) -> Self {
        let count = (total / LEAST_PART).clamp(1, connections.max(1) as u64);
        let each = total / count;
        let parts = (0..count)
            .map(|n| Part::new(n * each, if n + 1 == count { total } else { (n + 1) * each }))
            .collect();
        Self { total, mark, parts }
    }

    /// How many bytes are in.
    pub fn received(&self) -> u64 {
        self.parts.iter().map(|p| p.at - p.from).sum()
    }

    pub fn is_done(&self) -> bool {
        self.parts.iter().all(Part::is_done)
    }

    /// The part a free connection is to bring: the first nobody does, or else the second half of the
    /// one with most left. `None` when there is nothing worth it.
    pub fn take(&mut self) -> Option<usize> {
        if let Some(n) = self.parts.iter().position(|p| !p.busy && !p.is_done()) {
            self.parts[n].busy = true;
            return Some(n);
        }
        let most = self.parts.iter_mut().max_by_key(|p| p.left())?;
        let half = most.left() / 2;
        if half < LEAST_PART {
            return None;
        }
        let to = most.to;
        most.to -= half;
        self.parts.push(Part { busy: true, ..Part::new(to - half, to) });
        Some(self.parts.len() - 1)
    }

    /// The bytes part `n` still needs, to ask the server for: the first and the last.
    pub fn needs(&self, n: usize) -> Option<(u64, u64)> {
        self.parts.get(n).filter(|p| !p.is_done()).map(|p| (p.at, p.to - 1))
    }

    /// `len` bytes came for part `n`: where they go and how many of them are its own. `None` when it
    /// needs no more, as when another connection took the rest over.
    pub fn hold(&mut self, n: usize, len: usize) -> Option<(u64, usize)> {
        let part = self.parts.get_mut(n)?;
        part.held = 0;
        let len = part.left().min(len as u64);
        part.held = len;
        (len > 0).then_some((part.at, len as usize))
    }

    /// The bytes held for part `n` are written.
    pub fn wrote(&mut self, n: usize) {
        if let Some(part) = self.parts.get_mut(n) {
            part.at += std::mem::take(&mut part.held);
        }
    }

    /// The connection that brought part `n` is gone.
    pub fn leave(&mut self, n: usize) {
        if let Some(part) = self.parts.get_mut(n) {
            (part.held, part.busy) = (0, false);
        }
    }

    /// Every connection is gone.
    pub fn leave_all(&mut self) {
        for n in 0..self.parts.len() {
            self.leave(n);
        }
    }

    /// Whether this, read from a disk, can be gone on with for a file the server now says has `total`
    /// bytes and `mark`: the parts are the whole file, once, and it is the same one for sure.
    pub fn goes_on_as(&self, total: u64, mark: Option<&Mark>) -> bool {
        let mut parts: Vec<&Part> = self.parts.iter().collect();
        parts.sort_by_key(|p| p.from);
        let mut next = 0;
        let whole = parts.iter().all(|p| {
            let follows = p.from == next && p.from <= p.at && p.at <= p.to;
            next = p.to;
            follows
        });
        whole && next == self.total && self.total == total && total > 0 && mark.is_some() && self.mark.as_ref() == mark
    }
}

/// What the site a file is on is told of the page that offered it, as browsers do unless the page
/// says otherwise: its address on the same site, only which site it is on another, and nothing when
/// that would go in the clear.
pub fn referrer(page: &str, file: &str) -> String {
    let site = |url: &str| {
        let (scheme, rest) = url.split_once("://")?;
        let scheme = scheme.to_ascii_lowercase();
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let host = rest[..end].rsplit('@').next().unwrap_or_default().to_ascii_lowercase();
        let known = matches!(scheme.as_str(), "http" | "https") && !host.is_empty();
        known.then(|| (format!("{scheme}://{host}"), rest[end..].split('#').next().unwrap_or_default().to_string()))
    };
    match (site(page), site(file)) {
        (Some((from, path)), Some((to, _))) if from == to => from + if path.is_empty() { "/" } else { &path },
        (Some((from, _)), Some((to, _))) if !(from.starts_with("https:") && to.starts_with("http:")) => from + "/",
        _ => String::new(),
    }
}

/// How many seconds to wait after the `failures`th failure in a row.
pub fn wait_after(failures: u32) -> u64 {
    1 << failures.saturating_sub(1).min(4)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;

    fn reply(status: u32, range: &str) -> Reply {
        Reply { status, range: Some(range.into()), etag: Some("\"a\"".into()), ..Reply::default() }
    }

    fn tag(text: &str) -> Mark {
        Mark::Tag(text.into())
    }

    #[test]
    fn a_file_is_cut_in_equal_parts_that_are_the_whole_of_it() {
        let plan = Plan::new(100 * MB + 3, Some(tag("\"a\"")), 8);
        assert_eq!(plan.parts.len(), 8);
        assert!(plan.goes_on_as(100 * MB + 3, Some(&tag("\"a\""))));
        assert_eq!((plan.received(), plan.is_done()), (0, false));
        // None is too small to be worth a connection.
        assert_eq!(Plan::new(3 * MB + 5, None, 8).parts.len(), 3);
        assert_eq!(Plan::new(5, None, 8).parts, vec![Part::new(0, 5)]);
    }

    #[test]
    fn a_connection_that_is_done_takes_half_of_what_the_slowest_has_left() {
        let mut plan = Plan::new(20 * MB, None, 2);
        let (fast, slow) = (plan.take().unwrap(), plan.take().unwrap());
        assert_eq!((fast, slow), (0, 1));
        while plan.hold(fast, 64 << 10).is_some() {
            plan.wrote(fast);
        }
        plan.leave(fast);
        // The slow one has two megabytes in and some more being written just now.
        for _ in 0..2 {
            plan.hold(slow, MB as usize).unwrap();
            plan.wrote(slow);
        }
        let (at, held) = plan.hold(slow, 4096).unwrap();
        assert_eq!((at, held), (12 * MB, 4096));
        let new = plan.take().unwrap();
        assert_eq!(new, 2);
        let (first, last) = plan.needs(new).unwrap();
        assert_eq!(last, 20 * MB - 1);
        assert_eq!(plan.parts[slow].to, first);
        assert!(first > 12 * MB + 4096, "what is being written is not another's");
        assert_eq!(20 * MB - first, (8 * MB - 4096) / 2);
        assert!(plan.goes_on_as(20 * MB, None) || plan.mark.is_none());
    }

    #[test]
    fn every_byte_is_brought_once_whatever_the_order() {
        let total = 23 * MB + 17;
        let mut plan = Plan::new(total, None, 5);
        let mut seen = vec![0u8; total as usize];
        let mut at_work: Vec<usize> = std::iter::from_fn(|| plan.take()).take(5).collect();
        let mut turn = 0usize;
        while !plan.is_done() {
            turn += 1;
            // The later ones are slower, and one goes now and then.
            let who = (turn * turn + turn / 3) % at_work.len();
            let part = at_work[who];
            let gone = turn.is_multiple_of(97);
            if !gone && let Some((at, len)) = plan.hold(part, (30_000 + 11_000 * part) & !7) {
                seen[at as usize..at as usize + len].iter_mut().for_each(|b| *b += 1);
                plan.wrote(part);
                continue;
            }
            plan.leave(part);
            match plan.take() {
                Some(next) => at_work[who] = next,
                None if at_work.len() > 1 => drop(at_work.remove(who)),
                None => break,
            }
        }
        assert!(plan.is_done());
        assert!(seen.iter().all(|&n| n == 1));
        assert_eq!(plan.received(), total);
        assert!(plan.parts.len() > 5, "some were split");
    }

    #[test]
    fn what_another_took_over_is_not_written_twice() {
        let mut plan = Plan::new(4 * MB, None, 1);
        let one = plan.take().unwrap();
        let two = plan.take().unwrap();
        assert_eq!(plan.needs(two), Some((2 * MB, 4 * MB - 1)));
        // The first asked for the whole file and gets more than is still its own.
        assert_eq!(plan.hold(one, 3 * MB as usize), Some((0, 2 * MB as usize)));
        plan.wrote(one);
        assert_eq!(plan.hold(one, 4096), None);
        assert_eq!(plan.needs(one), None);
        // Too little left to split.
        plan.hold(two, 3 * MB as usize / 2).unwrap();
        plan.wrote(two);
        assert_eq!(plan.take(), None);
    }

    #[test]
    fn it_goes_on_from_what_was_written_down_only_with_the_same_file() {
        let mark = tag("\"a\"");
        let mut plan = Plan::new(40 * MB, Some(mark.clone()), 4);
        let n = plan.take().unwrap();
        plan.hold(n, 5000).unwrap();
        plan.wrote(n);
        plan.hold(n, 7000).unwrap();
        let read: Plan = serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
        assert_eq!(read.received(), 5000, "what was only being written is asked for again");
        assert!(read.goes_on_as(40 * MB, Some(&mark)));
        assert!(!read.goes_on_as(40 * MB, Some(&tag("\"b\""))));
        assert!(!read.goes_on_as(41 * MB, Some(&mark)));
        assert!(!read.goes_on_as(40 * MB, None), "it cannot be known to be the same");
        let mut again = read.clone();
        assert_eq!(again.take(), Some(0), "nobody brings it");
        // A hole, or more than there is.
        let mut broken = read.clone();
        broken.parts.remove(1);
        assert!(!broken.goes_on_as(40 * MB, Some(&mark)));
        let mut broken = read;
        broken.parts[0].at = broken.parts[0].to + 1;
        assert!(!broken.goes_on_as(40 * MB, Some(&mark)));
    }

    #[test]
    fn a_server_has_to_give_the_bytes_asked_for_of_the_same_file() {
        let mark = tag("\"a\"");
        let ok = reply(206, "bytes 100-199/1000");
        assert_eq!(ok.verdict(100, 1000, Some(&mark)), Verdict::Good);
        assert_eq!(ok.verdict(100, 1000, None), Verdict::Good);
        assert_eq!(ok.verdict(0, 1000, Some(&mark)), Verdict::No, "other bytes");
        assert_eq!(ok.verdict(100, 999, Some(&mark)), Verdict::No, "another size");
        assert_eq!(ok.verdict(100, 1000, Some(&tag("\"b\""))), Verdict::No, "it changed");
        assert_eq!(reply(200, "").verdict(0, 1000, None), Verdict::No, "all of it, always");
        for status in [301, 302, 401, 403, 404, 410, 416] {
            assert_eq!(reply(status, "bytes 0-0/1000").verdict(0, 1000, None), Verdict::No, "{status}");
        }
        for status in [429, 500, 503] {
            assert_eq!(reply(status, "").verdict(0, 1000, None), Verdict::Busy, "{status}");
        }
        let packed = Reply { encoding: Some("gzip".into()), ..reply(206, "bytes 0-0/1000") };
        assert_eq!(packed.verdict(0, 1000, None), Verdict::No);
        let plain = Reply { encoding: Some("identity".into()), ..reply(206, "bytes 0-0/1000") };
        assert_eq!(plain.verdict(0, 1000, None), Verdict::Good);
    }

    #[test]
    fn content_ranges_are_read_and_odd_ones_are_not() {
        assert_eq!(content_range("bytes 0-0/5"), Some((0, 0, 5)));
        assert_eq!(content_range(" Bytes 10 - 19 / 20 "), Some((10, 19, 20)));
        for odd in ["", "bytes */5", "bytes 0-0/*", "bytes 5-4/9", "bytes 0-9/9", "items 0-0/5", "byte", "bytés 0-0/5"] {
            assert_eq!(content_range(odd), None, "{odd}");
        }
    }

    #[test]
    fn only_a_mark_that_vouches_for_the_bytes_counts() {
        assert_eq!(Mark::of(Some("\"x\""), Some("Mon")), Some(tag("\"x\"")));
        assert_eq!(Mark::of(Some("W/\"x\""), Some("Mon")), Some(Mark::Date("Mon".into())));
        assert_eq!(Mark::of(Some("W/\"x\""), None), None);
        assert_eq!(Mark::of(Some(" "), Some("")), None);
        assert_eq!(tag("\"x\"").text(), "\"x\"");
    }

    #[test]
    fn another_site_is_told_only_where_the_page_is() {
        let page = "https://me:pw@A.com/list?q=x#here";
        assert_eq!(referrer(page, "https://a.com/f.zip"), "https://a.com/list?q=x");
        assert_eq!(referrer("https://a.com", "https://a.com/f.zip"), "https://a.com/");
        assert_eq!(referrer(page, "https://cdn.a.com/f.zip"), "https://a.com/");
        assert_eq!(referrer("http://a.com/list", "https://a.com/f.zip"), "http://a.com/");
        assert_eq!(referrer(page, "http://a.com/f.zip"), "");
        for own in ["about:blank", "", "sonari://start", "data:text/html,x", "https://"] {
            assert_eq!(referrer(own, "https://a.com/f.zip"), "", "{own}");
        }
    }

    #[test]
    fn it_waits_longer_after_each_failure() {
        assert_eq!((1..=7).map(wait_after).collect::<Vec<_>>(), vec![1, 2, 4, 8, 16, 16, 16]);
    }
}
