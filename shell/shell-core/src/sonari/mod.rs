//! Sonari, Mako's web browser: its tabs, what the address field means and what it keeps between
//! runs. No window, web engine or system call lives here.

pub mod autofill;
pub mod downloads;
pub mod drops;
pub mod extension_bar;
pub mod extensions;
pub mod favorites;
pub mod fedcm;
pub mod groups;
pub mod history;
pub mod import;
pub mod inspector;
pub mod left;
pub mod library;
pub mod links;
pub mod lists;
pub mod looks;
pub mod omnibox;
pub mod open_tabs;
pub mod parts;
pub mod privacy;
pub mod profiles;
pub mod reader;
pub mod responsive;
pub mod settings;
pub mod site_list;
pub mod start;
pub mod suggest;
pub mod trackers;
pub mod translate;
pub mod update;
pub mod web_apps;

use serde::{Deserialize, Serialize};

use self::settings::{SearchEngine, SonariSettings};

/// An empty page.
pub const BLANK_URL: &str = "about:blank";
/// Sonari's own Start Page (the new tab page), drawn by Sonari and not by the engine.
pub const START_URL: &str = "mako://newtab";
/// Sonari's settings, shown in a tab; a section follows a slash (`mako://settings/privacy`).
pub const SETTINGS_URL: &str = "mako://settings";
/// Sonari's downloads page.
pub const DOWNLOADS_URL: &str = "mako://downloads";
/// Sonari's History page.
pub const HISTORY_URL: &str = "mako://history";
/// Sonari's Favorites page; a folder's number follows a slash (`mako://favorites/12`).
pub const FAVORITES_URL: &str = "mako://favorites";

const OWN: &str = "mako://";

/// One of Sonari's own pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnPage<'a> {
    NewTab,
    /// The settings, at a section when one is named.
    Settings(Option<&'a str>),
    Downloads,
    History,
    /// The Favorites, at a folder when one is named.
    Favorites(Option<&'a str>),
}

/// Whether `url` is one of Sonari's own pages, which no engine loads.
pub fn is_own_page(url: &str) -> bool {
    own_page(url).is_some()
}

/// Which of Sonari's own pages `url` is.
pub fn own_page(url: &str) -> Option<OwnPage<'_>> {
    let rest = url
        .get(..OWN.len())
        .filter(|head| head.eq_ignore_ascii_case(OWN))
        .map(|_| &url[OWN.len()..])?;
    let rest = rest.trim_end_matches('/');
    let (page, section) = match rest.split_once('/') {
        Some((page, section)) => (page, Some(section).filter(|s| !s.is_empty())),
        None => (rest, None),
    };
    match page.to_ascii_lowercase().as_str() {
        "newtab" | "start" | "" => Some(OwnPage::NewTab),
        "settings" | "preferences" => Some(OwnPage::Settings(section)),
        "downloads" => Some(OwnPage::Downloads),
        "history" => Some(OwnPage::History),
        "favorites" | "bookmarks" => Some(OwnPage::Favorites(section)),
        _ => None,
    }
}

/// The address an internal one stands for: `chrome://` and `edge://` names of Sonari's own
/// pages become `mako://` ones, older `sonari:` addresses too, and the engine's other internal
/// pages (`chrome://gpu`, `mako://version`) are its `edge://` ones. `None` for any other.
pub fn internal_address(url: &str) -> Option<String> {
    let lower = url.trim().to_ascii_lowercase();
    let (scheme, rest) = lower.split_once(':')?;
    let rest = rest.trim_start_matches('/');
    let page = rest.split(['/', '?', '#']).next().unwrap_or("");
    // Extensions live in the settings, as `chrome://extensions` is Chrome's page for them.
    if page == "extensions" && matches!(scheme, "mako" | "sonari" | "chrome" | "edge" | "about") {
        return Some(format!("{SETTINGS_URL}/extensions"));
    }
    let ours = matches!(page, "newtab" | "start" | "settings" | "preferences" | "downloads" | "history" | "favorites" | "bookmarks" | "");
    // One name for each page.
    let canonical = || {
        let tail = &rest[page.len()..];
        let name = match page {
            "start" | "" => "newtab",
            "preferences" => "settings",
            "bookmarks" => "favorites",
            other => other,
        };
        format!("{OWN}{name}{tail}")
    };
    match scheme {
        "mako" | "sonari" if ours => Some(canonical()),
        "mako" => Some(format!("edge://{rest}")),
        "chrome" | "edge" | "about" if ours && !page.is_empty() => Some(canonical()),
        "chrome" => Some(format!("edge://{rest}")),
        _ => None,
    }
}

/// Schemes taken as they are typed.
const SCHEMES: &[&str] = &[
    "http:",
    "https:",
    "file:",
    "about:",
    "data:",
    "view-source:",
    "mailto:",
    "edge:",
    "chrome:",
    "mako:",
    "sonari:",
];

/// Endings of file names that are no top-level domain, so `notes.txt` is searched for.
const NOT_SITES: &[&str] = &[
    "txt", "exe", "dll", "pdf", "docx", "xlsx", "pptx", "png", "jpg", "jpeg", "gif", "zip", "json",
    "html", "htm",
];

/// Whether `input` would open as an address rather than be searched for.
pub fn is_address(input: &str) -> bool {
    let text = input.trim();
    let lower = text.to_ascii_lowercase();
    !text.is_empty()
        && (SCHEMES.iter().any(|scheme| lower.starts_with(scheme))
            || (!text.chars().any(char::is_whitespace) && looks_like_host(text)))
}

/// What the address field takes `input` to mean: the address to open, or `None` for nothing.
pub fn resolve_input(input: &str) -> Option<String> {
    resolve_input_with(input, SearchEngine::Google)
}

/// What a person typed in a field for addresses, or what another program asks to open: the same, and
/// a file of this computer by its path. `search` is as in [`resolve_input_by`].
pub fn resolve_typed_by(input: &str, search: impl FnOnce(&str) -> String) -> Option<String> {
    links::path_address(input).or_else(|| resolve_input_by(input, search))
}

/// Whether [`resolve_typed_by`] would open `input` rather than search for it.
pub fn is_typed_address(input: &str) -> bool {
    links::path_address(input).is_some() || is_address(input)
}

/// The same, searching with `engine`.
pub fn resolve_input_with(input: &str, engine: SearchEngine) -> Option<String> {
    resolve_input_by(input, |words| engine.search_url(words))
}

/// The same, `search` making the address of a search for the words typed.
pub fn resolve_input_by(input: &str, search: impl FnOnce(&str) -> String) -> Option<String> {
    let text = input.trim();
    if text.is_empty() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    if let Some(internal) = internal_address(text).filter(|_| !lower.starts_with("about:blank")) {
        return Some(internal);
    }
    if SCHEMES.iter().any(|scheme| lower.starts_with(scheme)) {
        return Some(text.to_string());
    }
    if !text.chars().any(char::is_whitespace) && looks_like_host(text) {
        let scheme = if is_local(text) { "http://" } else { "https://" };
        return Some(format!("{scheme}{text}"));
    }
    Some(search(text))
}

/// The host and port at the start of `text`, before any path, query or fragment.
fn host_part(text: &str) -> &str {
    let end = text.find(['/', '?', '#']).unwrap_or(text.len());
    &text[..end]
}

/// Whether `text` is a local name, which has no certificate to offer.
fn is_local(text: &str) -> bool {
    let host = host_part(text);
    let name = host.rsplit_once(':').map_or(host, |(name, _)| name);
    name.eq_ignore_ascii_case("localhost") || is_ipv4(name)
}

fn is_ipv4(name: &str) -> bool {
    let parts: Vec<&str> = name.split('.').collect();
    parts.len() == 4
        && parts
            .iter()
            .all(|part| !part.is_empty() && part.len() <= 3 && part.parse::<u8>().is_ok())
}

/// `example.com`, `sub.example.co.uk:8080/path`, `localhost:3000`, `192.168.0.1`.
fn looks_like_host(text: &str) -> bool {
    let host = host_part(text);
    let (name, port) = match host.rsplit_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (host, None),
    };
    if port.is_some_and(|port| port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit())) {
        return false;
    }
    if name.eq_ignore_ascii_case("localhost") || is_ipv4(name) {
        return true;
    }
    let labels: Vec<&str> = name.split('.').collect();
    let Some(tld) = labels.last() else {
        return false;
    };
    labels.len() >= 2
        && tld.len() >= 2
        && !NOT_SITES.iter().any(|ext| tld.eq_ignore_ascii_case(ext))
        && tld.chars().all(char::is_alphabetic)
        && labels.iter().all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|ch| ch.is_alphanumeric() || ch == '-')
        })
}

/// Encodes a search for a query string: letters, digits and `-_.~` stay, spaces become `+`.
pub fn encode_query(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// What the address field shows of `url` while nobody types in it: the site's name, as Safari
/// does. Nothing for a blank page.
pub fn display_address(url: &str) -> String {
    if url.is_empty() || url.eq_ignore_ascii_case(BLANK_URL) || own_page(url) == Some(OwnPage::NewTab) {
        return String::new();
    }
    if is_own_page(url) || url.to_ascii_lowercase().starts_with("edge://") {
        // Sonari's own pages show their address, as Chrome shows chrome://settings.
        return url.trim_end_matches('/').to_ascii_lowercase();
    }
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    let Some(rest) = rest else {
        return url.to_string();
    };
    let host = host_part(rest);
    let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
    host.strip_prefix("www.").unwrap_or(host).to_string()
}

/// What the address field holds when someone starts typing in it: the whole address.
pub fn editable_address(url: &str) -> String {
    if url.eq_ignore_ascii_case(BLANK_URL) || own_page(url) == Some(OwnPage::NewTab) {
        String::new()
    } else {
        url.to_string()
    }
}

/// A page's colour as CSS writes it (`#1a1a1a`, `#fff`, `rgb(0, 0, 0)`, `rgba(…)`), as
/// opaque `0xAARRGGBB`; `None` for what cannot be read or is see-through.
pub fn parse_css_color(text: &str) -> Option<u32> {
    let text = text.trim().trim_matches('"').trim();
    if let Some(hex) = text.strip_prefix('#') {
        let digits: Vec<u32> = hex.chars().map(|c| c.to_digit(16)).collect::<Option<_>>()?;
        let (r, g, b) = match digits.len() {
            3 | 4 => (digits[0] * 17, digits[1] * 17, digits[2] * 17),
            6 | 8 => (
                digits[0] * 16 + digits[1],
                digits[2] * 16 + digits[3],
                digits[4] * 16 + digits[5],
            ),
            _ => return None,
        };
        let alpha = match digits.len() {
            4 => digits[3] * 17,
            8 => digits[6] * 16 + digits[7],
            _ => 255,
        };
        return (alpha >= 200).then_some(0xFF00_0000 | (r << 16) | (g << 8) | b);
    }
    let lower = text.to_ascii_lowercase();
    let inner = lower
        .strip_prefix("rgba(")
        .or_else(|| lower.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let parts: Vec<f32> = inner
        .split([',', ' ', '/'])
        .filter(|p| !p.is_empty())
        .map(|p| p.trim_end_matches('%').parse::<f32>().ok())
        .collect::<Option<_>>()?;
    if parts.len() < 3 {
        return None;
    }
    let alpha = parts.get(3).copied().unwrap_or(1.0);
    let alpha = if alpha > 1.0 { alpha / 255.0 } else { alpha };
    if alpha < 0.8 {
        return None;
    }
    let c = |v: f32| v.round().clamp(0.0, 255.0) as u32;
    Some(0xFF00_0000 | (c(parts[0]) << 16) | (c(parts[1]) << 8) | c(parts[2]))
}

/// Whether text on `argb` should be light: the colour is dark.
pub fn is_dark_color(argb: u32) -> bool {
    let r = ((argb >> 16) & 255) as f32;
    let g = ((argb >> 8) & 255) as f32;
    let b = (argb & 255) as f32;
    0.2126 * r + 0.7152 * g + 0.0722 * b < 140.0
}

/// Whether `url` came over a secure connection.
pub fn is_secure(url: &str) -> bool {
    url.len() >= 8 && url[..8].eq_ignore_ascii_case("https://")
}

/// One tab and what its page last said about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tab {
    pub id: u64,
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub can_back: bool,
    pub can_forward: bool,
    /// Kept at the start of the tab bar, small, and across launches.
    pub pinned: bool,
    pub playing_audio: bool,
    pub muted: bool,
    /// What it stacks with in the Drops layout.
    pub stack: drops::StackMark,
    /// Its number in its Tab Group, 0 in none.
    pub key: u64,
    /// When it was last looked at, in seconds since 1970; 0 when nobody wrote it down.
    pub seen: i64,
}

impl Tab {
    fn new(id: u64, url: &str) -> Self {
        Self {
            id,
            url: url.to_string(),
            title: String::new(),
            loading: false,
            can_back: false,
            can_forward: false,
            pinned: false,
            playing_audio: false,
            muted: false,
            stack: drops::StackMark::Auto,
            key: 0,
            seen: 0,
        }
    }

    /// The tab's name: the page's title, else its site, else `untitled`.
    pub fn label<'a>(&'a self, untitled: &'a str) -> std::borrow::Cow<'a, str> {
        let title = self.title.trim();
        if !title.is_empty() && !title.eq_ignore_ascii_case(BLANK_URL) {
            return title.into();
        }
        let site = display_address(&self.url);
        if site.is_empty() {
            untitled.into()
        } else {
            site.into()
        }
    }
}

/// The most closed tabs kept for Reopen.
const CLOSED_KEPT: usize = 20;

/// A tab closed: its address, and where it was.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Closed {
    pub url: String,
    /// The Tab Group it was in, `None` for the window's own tabs.
    pub group: Option<groups::GroupId>,
    pub at: usize,
    /// When it closed, in seconds since 1970.
    pub when: i64,
}

/// A window's tabs, in order, and which one is in front. With a Tab Group in front ([`groups`]) the
/// others wait behind: the order, the places and the one in front are of those in front, and a tab
/// is found by its number wherever it is.
#[derive(Clone, Debug, Default)]
pub struct Tabs {
    tabs: Vec<Tab>,
    active: usize,
    next_id: u64,
    closed: Vec<Closed>,
    group: Option<groups::GroupId>,
    behind: Vec<groups::TabSet>,
    /// What was last known of the address of each tab of a group.
    heard: std::collections::HashMap<u64, groups::Address>,
}

impl Tabs {
    pub fn new() -> Self {
        Self {
            next_id: 1,
            ..Self::default()
        }
    }

    /// No tabs yet, the first to come numbered `first`: windows that hand tabs to one another
    /// number theirs apart.
    pub fn numbered_from(first: u64) -> Self {
        Self {
            next_id: first.max(1),
            ..Self::default()
        }
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn all(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn active(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    pub fn active_id(&self) -> Option<u64> {
        self.active().map(|tab| tab.id)
    }

    pub fn get(&self, id: u64) -> Option<&Tab> {
        self.everything().find(|tab| tab.id == id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().chain(self.behind.iter_mut().flat_map(|s| s.all_mut())).find(|tab| tab.id == id)
    }

    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    /// Opens a tab on `url` after all the others, and brings it to the front if `activate`. Returns
    /// its id.
    pub fn open(&mut self, url: &str, activate: bool) -> u64 {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        self.tabs.push(Tab::new(id, url));
        if activate || self.tabs.len() == 1 {
            self.active = self.tabs.len() - 1;
        }
        id
    }

    /// The window's own tabs that nobody has looked at since `before`, to be closed. Never the one
    /// in front, a pinned one, or one of a Tab Group, which was made to keep it.
    pub fn unseen_since(&self, before: i64) -> Vec<u64> {
        let front = self.active_id();
        let own = if self.group.is_none() { self.tabs.as_slice() } else { &[] };
        let old = own.iter().filter(|t| !t.pinned && Some(t.id) != front && !t.playing_audio && !t.loading && t.seen > 0 && t.seen <= before);
        old.map(|t| t.id).collect()
    }

    /// Closes tab `id`. The one after it comes to the front, or the one before when it was the
    /// last, as in Safari. Returns whether it was there.
    pub fn close(&mut self, id: u64) -> bool {
        let Some(at) = self.index_of(id) else {
            return self.close_behind(id);
        };
        let tab = self.tabs.remove(at);
        self.heard.remove(&id);
        self.remember_closed(tab, self.group, at);
        if at < self.active || (at == self.active && self.active >= self.tabs.len()) {
            self.active = self.active.saturating_sub(1);
        }
        true
    }

    fn remember_closed(&mut self, tab: Tab, group: Option<groups::GroupId>, at: usize) {
        if !tab.url.is_empty() && !tab.url.eq_ignore_ascii_case(BLANK_URL) && !is_own_page(&tab.url) {
            self.closed.push(Closed { url: tab.url, group, at, when: suggest::now_secs() });
            if self.closed.len() > CLOSED_KEPT {
                self.closed.remove(0);
            }
        }
    }

    /// Takes tab `id` out for another window: gone from here, and not among the closed ones. The
    /// tab in front after it is the one [`Tabs::close`] leaves.
    pub fn take(&mut self, id: u64) -> Option<Tab> {
        let mut tab = self.get(id)?.clone();
        tab.key = 0;
        let closed = std::mem::take(&mut self.closed);
        self.close(id);
        self.closed = closed;
        Some(tab)
    }

    /// Puts `tab`, taken out of another window, in the `at`th place, with the pinned ones first,
    /// and brings it to the front if `activate`. Returns where it is.
    pub fn put(&mut self, tab: Tab, at: usize, activate: bool) -> usize {
        let pinned = self.pinned_count();
        let at = if tab.pinned { at.min(pinned) } else { at.clamp(pinned, self.tabs.len()) };
        let first = self.tabs.is_empty();
        self.tabs.insert(at, tab);
        if activate || first {
            self.active = at;
        } else if at <= self.active {
            self.active += 1;
        }
        at
    }

    /// The addresses of the tabs closed lately, the last one first.
    pub fn closed(&self) -> impl Iterator<Item = &str> {
        self.closed.iter().rev().map(|c| c.url.as_str())
    }

    /// Takes `url` off the closed tabs (it was opened again).
    pub fn forget_closed(&mut self, url: &str) {
        if let Some(at) = self.closed.iter().rposition(|c| c.url == url) {
            self.closed.remove(at);
        }
    }

    /// The address of the last tab closed, taken off the list.
    pub fn take_closed(&mut self) -> Option<String> {
        self.closed.pop().map(|c| c.url)
    }

    /// The tabs closed lately, the last one last.
    pub fn closed_tabs(&self) -> &[Closed] {
        &self.closed
    }

    /// The tabs closed in the window this one is, before it was opened again: older than its own.
    pub fn closed_before(&mut self, mut before: Vec<Closed>) {
        before.append(&mut self.closed);
        before.drain(..before.len().saturating_sub(CLOSED_KEPT));
        self.closed = before;
    }

    /// The history from `since` on was cleared, or all of it: the tabs closed since then go too.
    pub fn forget_closed_since(&mut self, since: Option<i64>) {
        self.closed.retain(|tab| since.is_some_and(|since| tab.when < since));
    }

    /// The last tab closed, taken off the list, with where it was.
    pub fn take_closed_tab(&mut self) -> Option<Closed> {
        self.closed.pop()
    }

    /// Brings tab `index` to the front. Returns whether that changed anything.
    pub fn select(&mut self, index: usize) -> bool {
        if index < self.tabs.len() && index != self.active {
            self.active = index;
            true
        } else {
            false
        }
    }

    /// How many tabs are pinned (they come first).
    pub fn pinned_count(&self) -> usize {
        self.tabs.iter().take_while(|tab| tab.pinned).count()
    }

    /// Moves the tab at `from` to `to`, keeping pinned tabs before the others and the same tab
    /// in front. Returns whether anything moved.
    pub fn move_tab(&mut self, from: usize, to: usize) -> bool {
        if from >= self.tabs.len() || to >= self.tabs.len() || from == to {
            return false;
        }
        let pinned = self.pinned_count();
        let to = if self.tabs[from].pinned {
            to.min(pinned.saturating_sub(1))
        } else {
            to.max(pinned)
        };
        if to == from {
            return false;
        }
        let front = self.active_id();
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        if let Some(index) = front.and_then(|id| self.index_of(id)) {
            self.active = index;
        }
        true
    }

    /// Pins or unpins tab `id`, moving it to the end of the pinned tabs or just after them.
    pub fn set_pinned(&mut self, id: u64, pinned: bool) {
        let Some(at) = self.index_of(id) else {
            return;
        };
        if self.tabs[at].pinned == pinned {
            return;
        }
        let front = self.active_id();
        let mut tab = self.tabs.remove(at);
        tab.pinned = pinned;
        let to = self.pinned_count();
        self.tabs.insert(to, tab);
        if let Some(index) = front.and_then(|id| self.index_of(id)) {
            self.active = index;
        }
    }

    /// The ids of every tab but `id` and the pinned ones (Close Other Tabs).
    pub fn others(&self, id: u64) -> Vec<u64> {
        self.tabs
            .iter()
            .filter(|tab| tab.id != id && !tab.pinned)
            .map(|tab| tab.id)
            .collect()
    }

    /// The ids of the unpinned tabs after `id` (Close Tabs to the Right).
    pub fn after(&self, id: u64) -> Vec<u64> {
        let Some(at) = self.index_of(id) else {
            return Vec::new();
        };
        self.tabs[at + 1..]
            .iter()
            .filter(|tab| !tab.pinned)
            .map(|tab| tab.id)
            .collect()
    }

    /// The next tab (`step` 1) or the one before (-1), wrapping around.
    pub fn cycle(&mut self, step: isize) -> bool {
        let count = self.tabs.len() as isize;
        if count < 2 {
            return false;
        }
        let next = (self.active as isize + step).rem_euclid(count) as usize;
        self.select(next)
    }
}

/// What Sonari keeps between runs (`sonari.json`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SonariPreferences {
    /// The window's last place and size, in physical pixels: `x, y, width, height`.
    pub window_rect: Option<(i32, i32, i32, i32)>,
    pub settings: SonariSettings,
    /// The pinned tabs' pages, opened again at every launch.
    pub pinned: Vec<String>,
    /// The other tabs open when Sonari last quit, for "opens with all windows from last session".
    pub session: Vec<String>,
    /// What each of those stacked with, in the same order (none in files of older Sonaris).
    pub session_stacks: Vec<drops::StackMark>,
    /// The Tab Group in front of the window that closed last, `None` for its own tabs.
    pub session_group: Option<groups::GroupId>,
    /// The pinned tabs of the profiles besides the first, by its id.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub other_pins: std::collections::BTreeMap<String, Vec<String>>,
    /// Where the top left corner of the Settings window last was, in physical pixels.
    pub settings_spot: Option<(i32, i32)>,
}

impl SonariPreferences {
    pub fn from_json(raw: &str) -> Option<Self> {
        // A file saved by Notepad starts with a byte-order mark.
        let mut prefs: Self = serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()?;
        prefs.settings.sanitize();
        // The tab row is the default again: a file the Sonari of Drops-by-default moved there comes
        // back once; a choice made after that is kept.
        if !prefs.settings.glass_tabs {
            if prefs.settings.drops_offered && prefs.settings.tab_layout == settings::TabLayout::Drops {
                prefs.settings.tab_layout = settings::TabLayout::Separate;
            }
            prefs.settings.glass_tabs = true;
        }
        Some(prefs)
    }

    pub fn to_json_pretty(&self) -> Option<String> {
        serde_json::to_string_pretty(self).ok()
    }

    /// The pinned tabs of `profile`.
    pub fn pins(&self, profile: &str) -> &[String] {
        let pins = if profile == profiles::FIRST { Some(&self.pinned) } else { self.other_pins.get(profile) };
        pins.map_or(&[], Vec::as_slice)
    }

    pub fn set_pins(&mut self, profile: &str, pins: Vec<String>) {
        if profile == profiles::FIRST {
            self.pinned = pins;
        } else if pins.is_empty() {
            self.other_pins.remove(profile);
        } else {
            self.other_pins.insert(profile.to_string(), pins);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOGLE: &str = "https://www.google.com/search?q=";

    #[test]
    fn only_tabs_nobody_looked_at_are_old() {
        let mut tabs = Tabs::new();
        let ids: Vec<u64> = (0..6).map(|n| tabs.open(&format!("https://{n}.com/"), false)).collect();
        for &id in &ids {
            tabs.get_mut(id).unwrap().seen = 100;
        }
        tabs.set_pinned(ids[1], true);
        tabs.get_mut(ids[2]).unwrap().playing_audio = true;
        tabs.get_mut(ids[3]).unwrap().seen = 300;
        tabs.get_mut(ids[4]).unwrap().seen = 0;
        tabs.select(tabs.index_of(ids[0]).unwrap());
        assert_eq!(tabs.unseen_since(200), [ids[5]], "in front, pinned, heard, seen since and unknown ones stay");
        assert!(tabs.unseen_since(99).is_empty());
    }

    #[test]
    fn a_new_tab_comes_after_all_the_pinned_ones() {
        let mut tabs = Tabs::new();
        for url in ["https://a.com/", "https://b.com/", "https://c.com/"] {
            let id = tabs.open(url, true);
            tabs.set_pinned(id, url != "https://c.com/");
        }
        // As Sonari opens: the first pinned one in front.
        tabs.select(0);
        let behind = tabs.open("https://d.com/", false);
        assert_eq!((tabs.pinned_count(), tabs.index_of(behind)), (2, Some(3)));
        assert_eq!(tabs.active().map(|t| t.url.as_str()), Some("https://a.com/"), "still in front");
        let front = tabs.open("https://e.com/", true);
        assert_eq!((tabs.pinned_count(), tabs.active_id()), (2, Some(front)));
    }

    #[test]
    fn a_tab_goes_to_another_window_with_its_number_and_leaves_no_trace_behind() {
        let mut from = Tabs::new();
        let ids: Vec<u64> = ["https://a.com/", "https://b.com/", "https://c.com/"].iter().map(|u| from.open(u, true)).collect();
        from.select(1);
        let mut to = Tabs::numbered_from(1 << 32);
        let there = to.open("https://z.com/", true);
        to.set_pinned(there, true);
        assert!(there > 1 << 31, "numbered apart from the other window's");

        let tab = from.take(ids[1]).unwrap();
        assert_eq!(from.active_id(), Some(ids[2]), "the next one comes forward");
        assert_eq!(from.closed().count(), 0, "it was not closed");
        assert!(from.take(ids[1]).is_none());

        // Never before the pinned ones, and in front.
        assert_eq!(to.put(tab, 0, true), 1);
        assert_eq!(to.active_id(), Some(ids[1]));
        // In the back, the same one stays in front.
        let tab = from.take(ids[0]).unwrap();
        assert_eq!(to.put(tab, 1, false), 1);
        assert_eq!(to.active_id(), Some(ids[1]));
        let last = from.take(ids[2]).unwrap();
        assert!(from.is_empty());
        assert_eq!(to.put(last, 99, false), 3);
        assert_eq!(to.all().iter().map(|t| t.id).collect::<Vec<_>>(), [there, ids[0], ids[1], ids[2]]);
    }

    #[test]
    fn the_tab_row_is_the_default_and_a_file_moved_to_drops_comes_back_once() {
        use settings::TabLayout;
        assert_eq!(SonariPreferences::default().settings.tab_layout, TabLayout::Separate);
        // A file of before Drops keeps its choice.
        let old = SonariPreferences::from_json(r#"{"settings":{"tab_layout":"Compact"}}"#).unwrap();
        assert_eq!(old.settings.tab_layout, TabLayout::Compact);
        // One moved to Drops by the Sonari of Drops-by-default comes back to the row, once.
        let moved = SonariPreferences::from_json(r#"{"settings":{"tab_layout":"Drops","drops_offered":true}}"#).unwrap();
        assert_eq!(moved.settings.tab_layout, TabLayout::Separate);
        assert!(moved.settings.glass_tabs);
        let mut chosen = moved.clone();
        chosen.settings.tab_layout = TabLayout::Drops;
        let again = SonariPreferences::from_json(&chosen.to_json_pretty().unwrap()).unwrap();
        assert_eq!(again.settings.tab_layout, TabLayout::Drops, "Drops chosen in Settings stays");
        chosen.settings.tab_layout = TabLayout::Vertical;
        let again = SonariPreferences::from_json(&chosen.to_json_pretty().unwrap()).unwrap();
        assert_eq!(again.settings.tab_layout, TabLayout::Vertical);
    }

    #[test]
    fn session_stacks_round_trip_and_old_files_load() {
        let old = SonariPreferences::from_json(r#"{"session":["https://a.com/"]}"#).unwrap();
        assert_eq!(old.session, ["https://a.com/"]);
        assert!(old.session_stacks.is_empty());
        let mut prefs = old;
        prefs.session_stacks = vec![drops::StackMark::With(3)];
        let back = SonariPreferences::from_json(&prefs.to_json_pretty().unwrap()).unwrap();
        assert_eq!(back.session_stacks, [drops::StackMark::With(3)]);
    }

    #[test]
    fn internal_addresses_lead_to_sonaris_pages_or_the_engines() {
        let open = |text: &str| resolve_input(text).unwrap();
        assert_eq!(open("mako://settings"), "mako://settings");
        assert_eq!(open("chrome://settings/privacy"), "mako://settings/privacy");
        assert_eq!(open("edge://settings"), "mako://settings");
        assert_eq!(open("chrome://downloads"), "mako://downloads");
        assert_eq!(open("chrome://history"), "mako://history");
        assert_eq!(open("chrome://bookmarks"), "mako://favorites");
        assert_eq!(open("edge://favorites"), "mako://favorites");
        assert_eq!(own_page("mako://favorites"), Some(OwnPage::Favorites(None)));
        assert_eq!(own_page("mako://favorites/12"), Some(OwnPage::Favorites(Some("12"))));
        assert_eq!(open("chrome://extensions"), "mako://settings/extensions");
        assert_eq!(open("chrome://newtab"), "mako://newtab");
        assert_eq!(open("sonari:start"), "mako://newtab");
        assert_eq!(open("chrome://gpu"), "edge://gpu");
        assert_eq!(open("mako://version"), "edge://version");
        assert_eq!(open("about:blank"), "about:blank");
        assert_eq!(own_page("mako://settings/privacy/"), Some(OwnPage::Settings(Some("privacy"))));
        assert_eq!(own_page("mako://downloads"), Some(OwnPage::Downloads));
        assert_eq!(own_page("mako://history"), Some(OwnPage::History));
        assert_eq!(own_page("mako://newtab"), Some(OwnPage::NewTab));
        assert_eq!(own_page("https://mako.com"), None);
        assert_eq!(display_address("mako://settings"), "mako://settings");
        assert_eq!(display_address("mako://newtab"), "", "the new tab's field stays empty");
        assert_eq!(display_address("edge://gpu/"), "edge://gpu");
        assert_eq!(editable_address("mako://downloads"), "mako://downloads");
    }

    #[test]
    fn page_colours_are_read_as_css_writes_them() {
        assert_eq!(parse_css_color("#1A1A1A"), Some(0xFF1A_1A1A));
        assert_eq!(parse_css_color("\"#fff\""), Some(0xFFFF_FFFF));
        assert_eq!(parse_css_color("rgb(12, 34, 56)"), Some(0xFF0C_2238));
        assert_eq!(parse_css_color("rgba(0, 0, 0, 0)"), None, "see-through is no colour");
        assert_eq!(parse_css_color("rgb(10 20 30 / 1)"), Some(0xFF0A_141E));
        assert_eq!(parse_css_color("#12345680"), None);
        assert_eq!(parse_css_color("blue"), None);
        assert!(is_dark_color(0xFF10_1010) && !is_dark_color(0xFFF0_F0F0));
        assert!(!is_dark_color(0xFFA6_DC86), "a light green page has dark text");
    }

    #[test]
    fn pinned_tabs_stay_first_and_moving_keeps_the_front_tab() {
        let mut tabs = Tabs::new();
        let a = tabs.open("https://a.com", true);
        let b = tabs.open("https://b.com", true);
        let c = tabs.open("https://c.com", true);
        tabs.set_pinned(c, true);
        let order: Vec<u64> = tabs.all().iter().map(|t| t.id).collect();
        assert_eq!(order, [c, a, b]);
        assert_eq!(tabs.active_id(), Some(c));
        assert!(!tabs.move_tab(1, 0), "an unpinned tab cannot go before a pinned one");
        assert!(tabs.move_tab(2, 1));
        let order: Vec<u64> = tabs.all().iter().map(|t| t.id).collect();
        assert_eq!(order, [c, b, a]);
        assert_eq!(tabs.active_id(), Some(c));
        assert_eq!(tabs.others(b), vec![a]);
        assert_eq!(tabs.after(b), vec![a]);
        tabs.set_pinned(c, false);
        assert_eq!(tabs.pinned_count(), 0);
        assert!(is_own_page("Mako://Settings") && !is_own_page("https://a"));
        assert!(is_address("github.com") && !is_address("rust book"));
    }

    #[test]
    fn addresses_open_as_they_are_and_everything_else_is_searched() {
        let open = |text: &str| resolve_input(text).unwrap();
        assert_eq!(open("github.com"), "https://github.com");
        assert_eq!(open("  www.rust-lang.org/learn "), "https://www.rust-lang.org/learn");
        assert_eq!(open("http://example.com"), "http://example.com");
        assert_eq!(open("HTTPS://Example.com/a?b=c"), "HTTPS://Example.com/a?b=c");
        assert_eq!(open("localhost:3000/api"), "http://localhost:3000/api");
        assert_eq!(open("192.168.0.1"), "http://192.168.0.1");
        assert_eq!(open("about:blank"), "about:blank");
        assert_eq!(open("file:///C:/notes.txt"), "file:///C:/notes.txt");
        assert_eq!(open("rust"), format!("{GOOGLE}rust"));
        assert_eq!(open("how to cook rice"), format!("{GOOGLE}how+to+cook+rice"));
        assert_eq!(open("c++ vs rust"), format!("{GOOGLE}c%2B%2B+vs+rust"));
        assert_eq!(open("pão de queijo"), format!("{GOOGLE}p%C3%A3o+de+queijo"));
        // A dot is not enough to be a site.
        assert_eq!(open("3.14"), format!("{GOOGLE}3.14"));
        assert_eq!(open("file.txt"), format!("{GOOGLE}file.txt"));
        assert_eq!(open("example.com:abc"), format!("{GOOGLE}example.com%3Aabc"));
        assert_eq!(resolve_input("   "), None);
    }

    #[test]
    fn a_path_opens_its_file_only_where_someone_typed_it() {
        let typed = |text: &str| resolve_typed_by(text, |words| format!("search {words}")).unwrap();
        let path = r"C:\Users\Ana\Downloads\conta 1.pdf";
        assert_eq!(typed(path), "file:///C:/Users/Ana/Downloads/conta%201.pdf");
        assert_eq!(typed(&format!("\"{path}\"")), "file:///C:/Users/Ana/Downloads/conta%201.pdf");
        assert_eq!(typed("file:///C:/a.pdf"), "file:///C:/a.pdf");
        assert_eq!(typed("github.com"), "https://github.com");
        // A name alone says no folder to look in.
        assert_eq!(typed("index.html"), "search index.html");
        // Nothing of a path is sent to the engine while it is typed.
        assert!(is_typed_address(path) && is_typed_address(r"C:\U") && is_typed_address(r#""C:\Users\Ana B"#));
        assert!(is_typed_address("github.com") && !is_typed_address("index.html"));
        // The rest of Sonari also resolves what pages say: there a path leads to no file.
        assert!(!is_address(path) && resolve_input(path).unwrap().starts_with(GOOGLE));
    }

    #[test]
    fn the_address_field_shows_the_site_until_someone_types() {
        assert_eq!(display_address("https://www.github.com/rust-lang/rust"), "github.com");
        assert_eq!(display_address("http://localhost:3000/"), "localhost:3000");
        assert_eq!(display_address("https://user@example.com/x"), "example.com");
        assert_eq!(display_address("about:blank"), "");
        assert_eq!(display_address("file:///C:/a.txt"), "file:///C:/a.txt");
        assert_eq!(editable_address("about:blank"), "");
        assert_eq!(editable_address("https://a.com/b"), "https://a.com/b");
        assert!(is_secure("https://a.com") && is_secure("HTTPS://a.com"));
        assert!(!is_secure("http://a.com") && !is_secure("about:blank"));
    }

    #[test]
    fn a_tab_is_named_by_its_title_then_its_site() {
        let mut tab = Tab::new(1, "https://www.example.com/page");
        assert_eq!(tab.label("New Tab"), "example.com");
        tab.title = "  Example Domain ".into();
        assert_eq!(tab.label("New Tab"), "Example Domain");
        let blank = Tab::new(2, BLANK_URL);
        assert_eq!(blank.label("New Tab"), "New Tab");
    }

    #[test]
    fn new_tabs_open_after_all_the_others() {
        let mut tabs = Tabs::new();
        let a = tabs.open("https://a.com", true);
        let b = tabs.open("https://b.com", true);
        assert_eq!(tabs.active_id(), Some(b));
        tabs.select(0);
        // Opened behind, at the end: the one in front stays there.
        let c = tabs.open("https://c.com", false);
        assert_eq!(tabs.active_id(), Some(a));
        // And in front, from the first of them.
        let d = tabs.open("https://d.com", true);
        let order: Vec<u64> = tabs.all().iter().map(|tab| tab.id).collect();
        assert_eq!(order, [a, b, c, d]);
        assert_eq!(tabs.active_id(), Some(d));
        // With only pinned ones, after them.
        let mut pinned = Tabs::new();
        let one = pinned.open("https://a.com", true);
        pinned.set_pinned(one, true);
        let two = pinned.open("https://b.com", false);
        assert_eq!((pinned.index_of(one), pinned.index_of(two), pinned.active_id()), (Some(0), Some(1), Some(one)));
    }

    #[test]
    fn closing_brings_the_next_tab_forward_and_can_be_undone() {
        let mut tabs = Tabs::new();
        let a = tabs.open("https://a.com", true);
        let b = tabs.open("https://b.com", true);
        let c = tabs.open("https://c.com", true);
        tabs.select(1);
        assert!(tabs.close(b));
        assert_eq!(tabs.active_id(), Some(c), "the one after comes forward");
        assert!(tabs.close(c));
        assert_eq!(tabs.active_id(), Some(a), "the last one closed: the one before");
        assert!(!tabs.close(c), "already gone");
        assert_eq!(tabs.take_closed().as_deref(), Some("https://c.com"));
        assert_eq!(tabs.take_closed().as_deref(), Some("https://b.com"));
        assert_eq!(tabs.take_closed(), None);
        // Closing a tab behind the front one keeps the front one in front.
        let d = tabs.open("https://d.com", true);
        tabs.select(1);
        assert!(tabs.close(a));
        assert_eq!(tabs.active_id(), Some(d));
        assert!(tabs.close(d));
        assert!(tabs.is_empty() && tabs.active().is_none());
    }

    #[test]
    fn blank_tabs_are_not_kept_for_reopen() {
        let mut tabs = Tabs::new();
        let id = tabs.open(BLANK_URL, true);
        tabs.close(id);
        assert_eq!(tabs.take_closed(), None);
    }

    #[test]
    fn tabs_cycle_both_ways_and_wrap() {
        let mut tabs = Tabs::new();
        for site in ["a", "b", "c"] {
            tabs.open(&format!("https://{site}.com"), true);
        }
        assert_eq!(tabs.active_index(), 2);
        assert!(tabs.cycle(1));
        assert_eq!(tabs.active_index(), 0);
        assert!(tabs.cycle(-1));
        assert_eq!(tabs.active_index(), 2);
        assert!(!tabs.select(2), "already in front");
        assert!(!tabs.select(9), "no such tab");
    }

    #[test]
    fn preferences_round_trip_and_old_files_load() {
        let prefs = SonariPreferences {
            window_rect: Some((10, 20, 1200, 800)),
            pinned: vec!["https://a.com".into()],
            ..SonariPreferences::default()
        };
        let json = prefs.to_json_pretty().unwrap();
        assert_eq!(SonariPreferences::from_json(&json), Some(prefs));
        assert_eq!(
            SonariPreferences::from_json("{}"),
            Some(SonariPreferences::default())
        );
        assert_eq!(
            SonariPreferences::from_json("\u{feff}{}"),
            Some(SonariPreferences::default()),
            "a byte-order mark is no reason to forget everything"
        );
        assert_eq!(
            SonariPreferences::from_json(r#"{"window_rect":null,"later":1}"#),
            Some(SonariPreferences::default())
        );
    }
}
