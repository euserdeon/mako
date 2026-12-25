//! Sites installed as apps (`sonari-apps.json`): each has a name, an icon, a window and an entry in
//! Windows of its own, and is signed in as one of Sonari's profiles is, or apart from them all.
//!
//! An app is told by an id that is never used again for another ([`WebApp::id`]): its shortcut, its
//! icon and its cookies are kept under it.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::autofill::origin_of;
use super::fedcm::resolve;
use super::profiles::FIRST;
use super::{display_address, parse_css_color, profiles};

/// The most apps there are.
pub const MOST: usize = 64;
/// How many letters a name has at most.
pub const LONGEST: usize = 48;
/// The most shortcuts of its own a site gives its app's menu.
pub const MOST_SHORTCUTS: usize = 8;
/// The longest address kept.
const LONGEST_URL: usize = 4096;

/// Whose cookies an app has.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Login {
    /// Those of a profile of Sonari's, by its id: signed in here, it is signed in there.
    Profile(String),
    /// Its own, apart from everything else: another account.
    Own,
}

impl Default for Login {
    fn default() -> Self {
        Self::Profile(FIRST.to_string())
    }
}

/// One of the things a site says its app can be opened at (the manifest's `shortcuts`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shortcut {
    pub name: String,
    pub url: String,
}

/// The keys that call an app from anywhere in Windows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CallKeys {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    /// The key itself, by Windows' virtual code.
    pub key: u16,
}

impl CallKeys {
    /// Whether these keys can be taken from the whole of Windows: a letter, a digit or one of the F
    /// keys, with Ctrl or Alt, which nobody types with. Ctrl by itself is every program's own.
    pub fn is_fit(self) -> bool {
        let letter = (0x30..=0x39).contains(&self.key) || (0x41..=0x5A).contains(&self.key);
        let function = (0x70..=0x87).contains(&self.key);
        // Alt+F4 closes windows, and F12 is the debugger's.
        let taken = self.key == 0x73 && self.alt && !self.ctrl || self.key == 0x7B;
        let held = u8::from(self.ctrl) + u8::from(self.alt) + u8::from(self.shift);
        !taken && (letter && self.alt && held >= 1 || letter && self.ctrl && held >= 2 || function && (self.ctrl || self.alt))
    }

    /// The key's own name: the same in every language.
    pub fn key_name(self) -> String {
        match self.key {
            0x30..=0x39 | 0x41..=0x5A => char::from(self.key as u8).to_string(),
            0x70..=0x87 => format!("F{}", self.key - 0x6F),
            _ => String::new(),
        }
    }
}

/// An app, as the file keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebApp {
    /// `a1`, `a2`…
    pub id: String,
    pub name: String,
    /// Where it opens.
    pub url: String,
    /// What is still the app: every address that starts so.
    pub scope: String,
    pub login: Login,
    /// The site's colour, as it said it in its manifest.
    pub color: Option<u32>,
    /// Its window shows the page and nothing else, until the pointer goes to the top.
    pub hides_bar: bool,
    /// Its window stays over the others.
    pub on_top: bool,
    /// Closing its window only puts it away: the page goes on, and its messages arrive.
    pub goes_on: bool,
    pub with_windows: bool,
    /// Links to it that are followed in Sonari, or in another program, open in it.
    pub takes_links: bool,
    /// Its count is shown on its icon.
    pub counts: bool,
    pub keys: Option<CallKeys>,
    pub shortcuts: Vec<Shortcut>,
    pub zoom: f64,
    /// Its window, in physical pixels: `x, y, width, height`.
    pub place: Option<(i32, i32, i32, i32)>,
    pub maximized: bool,
    /// The icon is a picture the user chose: the site's own does not take its place.
    pub own_icon: bool,
}

impl Default for WebApp {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            url: String::new(),
            scope: String::new(),
            login: Login::default(),
            color: None,
            hides_bar: false,
            on_top: false,
            goes_on: false,
            with_windows: false,
            takes_links: true,
            counts: true,
            keys: None,
            shortcuts: Vec::new(),
            zoom: 1.0,
            place: None,
            maximized: false,
            own_icon: false,
        }
    }
}

impl WebApp {
    /// The profile of Sonari's its window is of: what is told by profile is the first's when the app
    /// is of none.
    pub fn profile(&self) -> &str {
        match &self.login {
            Login::Profile(id) => id,
            Login::Own => FIRST,
        }
    }

    /// What it calls its own cookies in the engine, when they are its own.
    pub fn engine_name(&self) -> Option<String> {
        (self.login == Login::Own).then(|| engine_name(&self.id))
    }

    /// Whether `url` is still the app.
    pub fn holds(&self, url: &str) -> bool {
        scope_holds(&self.scope, url)
    }

    /// Whether `url` is of the app's site, wherever in it.
    pub fn is_of_site(&self, url: &str) -> bool {
        bare_origin(url).is_some_and(|theirs| bare_origin(&self.scope) == Some(theirs))
    }

    /// The site of `url` when it is not the app's: its window has no address to tell it by.
    pub fn foreign_site(&self, url: &str) -> Option<String> {
        let origin = origin_of(url).filter(|_| !self.is_of_site(url))?;
        origin.split_once("://").map(|(_, host)| host.to_string())
    }
}

/// What the engine calls the cookies of app `id`.
pub fn engine_name(id: &str) -> String {
    format!("mako-{id}")
}

/// What Windows knows app `id` by: its windows, its shortcut and its notifications.
pub fn windows_id(id: &str) -> String {
    format!("Mako.Sonari.App.{id}")
}

/// The id of the app whose name in Windows is `windows_id`.
pub fn id_of_windows(windows_id: &str) -> Option<&str> {
    windows_id.strip_prefix("Mako.Sonari.App.").filter(|id| is_id(id))
}

/// Whether `id` is one of those Sonari gives, which are safe in the name of a file.
pub fn is_id(id: &str) -> bool {
    id.len() <= 12 && id.strip_prefix('a').is_some_and(|n| !n.is_empty() && !n.starts_with('0') && n.bytes().all(|b| b.is_ascii_digit()))
}

/// `name` as an app can have it: on one line, and with nothing Windows does not take in the name of
/// a file, which its shortcut is.
pub fn tidy_name(name: &str) -> Option<String> {
    // Those that turn the text around would have a name read as another.
    let turns = |c: char| matches!(c, '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}');
    let name: String = name.chars().filter(|c| !turns(*c)).map(|c| if c.is_control() || r#"\/:*?"<>|"#.contains(c) { ' ' } else { c }).collect();
    let words: Vec<&str> = name.split_whitespace().collect();
    let name: String = words.join(" ").chars().take(LONGEST).collect();
    let name = name.trim().trim_end_matches('.').trim_end().to_string();
    (!name.is_empty()).then_some(name)
}

/// The path of `url`, from its first slash, without what follows `?` or `#`.
fn path_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let path = rest.find('/').map_or("/", |at| &rest[at..]);
    path.split(['?', '#']).next().unwrap_or("/")
}

/// The site of `url` with or without the `www.`, which is the same one.
fn bare_origin(url: &str) -> Option<String> {
    let origin = origin_of(url)?;
    Some(origin.replacen("://www.", "://", 1))
}

/// Whether `url` is within `scope`: the same site, and a path that starts as the scope's does.
pub fn scope_holds(scope: &str, url: &str) -> bool {
    let (Some(ours), Some(theirs)) = (bare_origin(scope), bare_origin(url)) else {
        return false;
    };
    if ours != theirs {
        return false;
    }
    let (within, path) = (path_of(scope), path_of(url));
    // `/app` is not `/apple`, though the manifest's own rule would have it so.
    let whole = within.trim_end_matches('/');
    path.strip_prefix(whole).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// What an app of a site that says nothing about it holds: all of the site.
pub fn whole_site(url: &str) -> Option<String> {
    origin_of(url).map(|origin| format!("{origin}/"))
}

/// Hosts that do nothing but sign people in.
const SIGN_IN_HOSTS: &[&str] = &[
    "accounts.google.com",
    "accounts.youtube.com",
    "login.microsoftonline.com",
    "login.live.com",
    "login.microsoft.com",
    "appleid.apple.com",
    "idmsa.apple.com",
    "accounts.spotify.com",
    "auth.openai.com",
    "id.atlassian.com",
    "login.yahoo.com",
    "api.twitter.com",
    "challenges.cloudflare.com",
];
/// Sites people sign in to others with, and where in them.
const SIGN_IN_PAGES: &[(&str, &str)] = &[
    ("github.com", "/login"),
    ("github.com", "/sessions"),
    ("gitlab.com", "/users/sign_in"),
    ("facebook.com", "/login"),
    ("facebook.com", "/dialog/oauth"),
    ("x.com", "/i/oauth2"),
    ("twitter.com", "/i/oauth2"),
    ("linkedin.com", "/oauth"),
    ("discord.com", "/oauth2"),
];
/// What the host of a sign-in page starts with, on the sites that have one of their own.
const SIGN_IN_NAMES: &[&str] = &["login", "signin", "auth", "sso", "idp", "id", "account", "accounts", "oauth", "identity", "passport"];
/// What a path to sign in at has in it.
const SIGN_IN_STEPS: &[&str] = &["oauth", "oauth2", "authorize", "saml", "saml2", "sso", "openid", "openid-connect", "signin", "sign_in", "sign-in", "login"];

/// Whether `url` is a step of signing in somewhere: another site's, on the way back to the app.
pub fn signs_in(url: &str) -> bool {
    let Some(origin) = bare_origin(url) else {
        return false;
    };
    let host = origin.split_once("://").map_or("", |(_, host)| host);
    let host = host.split(':').next().unwrap_or("");
    let path = path_of(url).to_ascii_lowercase();
    if SIGN_IN_HOSTS.contains(&host) || SIGN_IN_PAGES.iter().any(|(site, at)| (host == *site || host.ends_with(&format!(".{site}"))) && path.starts_with(at)) {
        return true;
    }
    let query = url.split_once('?').map_or("", |(_, query)| query).to_ascii_lowercase();
    let asks = |name: &str| query.split(['&', '#']).any(|part| part.split('=').next() == Some(name));
    if asks("samlrequest") || asks("client_id") && (asks("redirect_uri") || asks("response_type")) {
        return true;
    }
    let named = host.split('.').next().is_some_and(|first| SIGN_IN_NAMES.contains(&first));
    named && (path == "/" || path.split('/').any(|step| SIGN_IN_STEPS.contains(&step)))
}

/// How a page of an app goes on to another address.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Going<'a> {
    /// The user pressed something for it.
    pub asked: bool,
    /// The site asked for sent it on to this one.
    pub sent_on: bool,
    /// The link that was pressed, when the site sent it on.
    pub pressed: Option<&'a str>,
}

/// Whether the link `through` only leads to `url`, which is written in it (`/redirect?to=https…`).
fn leads_to(through: &str, url: &str) -> bool {
    let Some(origin) = origin_of(url) else {
        return false;
    };
    let host = origin.split_once("://").map_or("", |(_, host)| host);
    let asks = through.split_once(['?', '#']).map_or("", |(_, asks)| asks).to_ascii_lowercase().replace("%3a", ":").replace("%2f", "/");
    asks.split("://").skip(1).any(|rest| {
        let site = rest.split(['/', '?', '&', '#', '%']).next().unwrap_or("");
        site.strip_prefix("www.").unwrap_or(site) == host.strip_prefix("www.").unwrap_or(host)
    })
}

/// Whether `url`, which the app's window goes to from `from`, is for Sonari to show instead.
///
/// Signing in takes the window to other sites and back: what the user did not press, what a site
/// sent on, and all that is followed on the way back stays. A link the site only counts on its way
/// out is as one that goes there.
pub fn leaves(app: &WebApp, from: &str, url: &str, going: Going) -> bool {
    let out = origin_of(url).is_some() && !app.holds(url) && app.holds(from) && !signs_in(url);
    out && if going.sent_on { going.pressed.is_some_and(|link| leads_to(link, url)) } else { going.asked }
}

/// Where a new window a page of an app asks for goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewWindow {
    /// Beside the app, as it asked: a pop-up, where people sign in, or one more window of the app.
    WithApp,
    Sonari,
}

/// Where a page of `app` opens `url` in a new window; `sized` when it gave it a size.
pub fn new_window(app: &WebApp, url: &str, sized: bool) -> NewWindow {
    // An empty one is filled by the page that opened it.
    let blank = url.is_empty() || url.starts_with("about:") || url.starts_with("blob:");
    if sized || blank || app.holds(url) || signs_in(url) { NewWindow::WithApp } else { NewWindow::Sonari }
}

/// Every app installed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebApps {
    pub apps: Vec<WebApp>,
    /// The number of the last id given.
    pub last: u32,
    /// Those uninstalled, whose files and cookies can go.
    pub gone: Vec<String>,
}

impl WebApps {
    /// None of what is no list at all. Of an app of which one thing does not read, all else stays.
    pub fn from_json(raw: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(raw).ok()?;
        let all = value.get("apps").map_or(Some(&[][..]), |apps| apps.as_array().map(Vec::as_slice))?;
        let mut apps = Self {
            apps: all.iter().filter_map(readable).collect(),
            last: value.get("last").and_then(Value::as_u64).and_then(|last| u32::try_from(last).ok()).unwrap_or(0),
            gone: value.get("gone").and_then(|gone| serde_json::from_value(gone.clone()).ok()).unwrap_or_default(),
        };
        apps.sanitize();
        Some(apps)
    }

    /// The ids up to `used` are not given to another.
    pub fn count_from(&mut self, used: u32) {
        self.last = self.last.max(used);
    }

    pub fn to_json(&self) -> Option<String> {
        serde_json::to_string_pretty(self).ok()
    }

    pub fn get(&self, id: &str) -> Option<&WebApp> {
        self.apps.iter().find(|app| app.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut WebApp> {
        self.apps.iter_mut().find(|app| app.id == id)
    }

    /// Installs `app`, which has no id yet, and says the one it has now. None when there are as many
    /// as can be, or it has no name or no address.
    pub fn add(&mut self, app: WebApp) -> Option<String> {
        if self.apps.len() >= MOST {
            return None;
        }
        let mut app = tidy(app)?;
        app.name = self.free_name(&app.name);
        self.last += 1;
        app.id = format!("a{}", self.last);
        let id = app.id.clone();
        self.apps.push(app);
        Some(id)
    }

    /// `name`, or the same with a number after it when another app has it: their shortcuts are side
    /// by side.
    pub fn free_name(&self, name: &str) -> String {
        // As Windows compares the names of files.
        let has = |name: &str| self.apps.iter().any(|app| app.name.to_lowercase() == name.to_lowercase());
        if !has(name) {
            return name.to_string();
        }
        let numbered = |n: u32| {
            let after = format!(" {n}");
            let room = LONGEST - after.len();
            let before: String = name.chars().take(room).collect();
            format!("{}{after}", before.trim_end())
        };
        (2..).map(numbered).find(|name| !has(name)).unwrap_or_default()
    }

    /// Calls app `id` by another name, and says it; the one it had when it cannot be that.
    pub fn rename(&mut self, id: &str, name: &str) -> Option<String> {
        let name = tidy_name(name)?;
        let others = Self { apps: self.apps.iter().filter(|app| app.id != id).cloned().collect(), ..Self::default() };
        let name = others.free_name(&name);
        self.get_mut(id)?.name.clone_from(&name);
        Some(name)
    }

    /// Uninstalls app `id`, and says what it was. What one that is in no list kept goes too.
    pub fn remove(&mut self, id: &str) -> Option<WebApp> {
        if is_id(id) && !self.gone.iter().any(|gone| gone == id) {
            self.gone.push(id.to_string());
        }
        let at = self.apps.iter().position(|app| app.id == id)?;
        Some(self.apps.remove(at))
    }

    /// The app a link to `url` opens in, followed in `profile`, or in another program when there is
    /// none: the one that holds the least more than it.
    pub fn for_link(&self, url: &str, profile: Option<&str>) -> Option<&WebApp> {
        let fits = |app: &&WebApp| {
            let theirs = match &app.login {
                Login::Own => true,
                Login::Profile(id) => profile.is_none_or(|profile| profile == id),
            };
            app.takes_links && theirs && app.holds(url)
        };
        // The first of those that say as much: a second WhatsApp takes nothing from the first.
        self.apps.iter().filter(fits).rev().max_by_key(|app| path_of(&app.scope).trim_end_matches('/').len())
    }

    /// The apps installed of the page at `url`.
    pub fn of_page<'a>(&'a self, url: &'a str) -> impl Iterator<Item = &'a WebApp> {
        self.apps.iter().filter(move |app| app.holds(url))
    }

    /// Those signed in as profile `id` go on as the first when it is deleted: they would open
    /// nowhere. Whether there was any.
    pub fn profile_gone(&mut self, id: &str) -> bool {
        let mut any = false;
        for app in self.apps.iter_mut().filter(|app| app.login == Login::Profile(id.to_string())) {
            app.login = Login::default();
            any = true;
        }
        any
    }

    /// Keeps only what can be used, whatever the file said.
    pub fn sanitize(&mut self) {
        let mut seen: Vec<String> = Vec::new();
        let apps = std::mem::take(&mut self.apps);
        for app in apps {
            if is_id(&app.id) && !seen.contains(&app.id)
                && let Some(app) = tidy(app)
            {
                seen.push(app.id.clone());
                self.apps.push(app);
            }
        }
        self.apps.truncate(MOST);
        self.gone.retain(|id| is_id(id) && !seen.contains(id));
        let used = seen.iter().chain(&self.gone).filter_map(|id| id[1..].parse().ok()).max().unwrap_or(0);
        self.last = self.last.max(used);
    }
}

/// The app `value` tells of, without what does not read.
fn readable(value: &Value) -> Option<WebApp> {
    if let Ok(app) = serde_json::from_value(value.clone()) {
        return Some(app);
    }
    let reads = |name: &String, value: &Value| serde_json::from_value::<WebApp>(serde_json::json!({ name: value })).is_ok();
    let kept = value.as_object()?.iter().filter(|(name, value)| reads(name, value)).map(|(name, value)| (name.clone(), value.clone())).collect();
    serde_json::from_value(Value::Object(kept)).ok()
}

/// `app` as it can be kept. None of one that has no name, or no site.
fn tidy(mut app: WebApp) -> Option<WebApp> {
    app.name = tidy_name(&app.name)?;
    if app.url.len() > LONGEST_URL || origin_of(&app.url).is_none() {
        return None;
    }
    // Written as every other part of Sonari reads it, whatever was typed (`HTTPS://`).
    let (scheme, rest) = app.url.split_once("://")?;
    app.url = format!("{}://{rest}", scheme.to_ascii_lowercase());
    if !scope_holds(&app.scope, &app.url) {
        app.scope = whole_site(&app.url)?;
    }
    if let Login::Profile(id) = &app.login
        && id != FIRST
        && !profiles::is_id(id)
    {
        app.login = Login::default();
    }
    app.keys = app.keys.filter(|keys| keys.is_fit());
    app.zoom = if app.zoom.is_finite() { app.zoom.clamp(0.25, 5.0) } else { 1.0 };
    app.shortcuts.retain(|shortcut| !shortcut.name.trim().is_empty() && scope_holds(&app.scope, &shortcut.url));
    app.shortcuts.truncate(MOST_SHORTCUTS);
    app.color = app.color.map(|color| color | 0xFF00_0000);
    app.place = app.place.filter(|(_, _, width, height)| *width > 0 && *height > 0);
    Some(app)
}

/// A picture a site has for its app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconAt {
    pub url: String,
    /// Its side, in pixels; 0 when the site does not say, `u32::MAX` when it is drawn at any.
    pub side: u32,
    /// It fills the square to its edges, for the app's own shape to be cut from it.
    pub fills: bool,
}

/// What a page says of the app it would be: its manifest, or the marks in its head.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Offer {
    pub name: Option<String>,
    pub start: Option<String>,
    pub scope: Option<String>,
    pub color: Option<u32>,
    pub icons: Vec<IconAt>,
    pub shortcuts: Vec<Shortcut>,
}

/// The side an icon is as good at as at any more.
const ENOUGH: u32 = 512;

fn text(value: &Value, name: &str) -> Option<String> {
    let text = value.get(name)?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// The greatest side in `sizes` ("48x48 96x96", "any").
fn greatest(sizes: &str) -> u32 {
    let side = |size: &str| {
        if size.eq_ignore_ascii_case("any") {
            return Some(u32::MAX);
        }
        let (width, height) = size.split_once(['x', 'X'])?;
        Some(width.parse::<u32>().ok()?.min(height.parse().ok()?))
    };
    sizes.split_whitespace().filter_map(side).max().unwrap_or(0)
}

impl Offer {
    /// The manifest at `at` of the page `page`, as the site wrote it.
    pub fn from_manifest(json: &str, at: &str, page: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(json.trim_start_matches('\u{feff}')).ok()?;
        value.is_object().then_some(())?;
        // Only what is of the page's own site is the app's.
        let ours = |url: String| (bare_origin(&url) == bare_origin(page) && url.len() <= LONGEST_URL).then_some(url);
        let start = text(&value, "start_url").and_then(|url| resolve(at, &url)).and_then(ours);
        let scope = match text(&value, "scope") {
            Some(scope) => resolve(at, &scope).and_then(ours),
            // As the standard has it: the folder of where it opens.
            None => start.as_deref().map(folder_of),
        };
        let icons = value.get("icons").and_then(Value::as_array).into_iter().flatten().filter_map(|icon| icon_of(icon, at)).collect();
        let shortcuts = value.get("shortcuts").and_then(Value::as_array).into_iter().flatten();
        let shortcuts = shortcuts.filter_map(|s| Some(Shortcut { name: text(s, "short_name").or_else(|| text(s, "name"))?, url: resolve(at, &text(s, "url")?).and_then(ours)? }));
        Some(Self {
            name: text(&value, "short_name").filter(|name| name.chars().count() > 1).or_else(|| text(&value, "name")),
            start,
            scope,
            color: text(&value, "theme_color").and_then(|color| parse_css_color(&color)),
            icons,
            shortcuts: shortcuts.take(MOST_SHORTCUTS).collect(),
        })
    }

    /// Adds what the page has in its head (`{name, color, icons: [{url, sizes, touch}]}`) to what its
    /// manifest said, which goes first.
    pub fn with_head(mut self, head: &str) -> Self {
        let Ok(value) = serde_json::from_str::<Value>(head) else {
            return self;
        };
        self.name = self.name.or_else(|| text(&value, "name"));
        self.color = self.color.or_else(|| text(&value, "color").and_then(|color| parse_css_color(&color)));
        let icons = value.get("icons").and_then(Value::as_array).into_iter().flatten();
        self.icons.extend(icons.filter_map(|icon| icon_in_head(&text(icon, "url")?, &text(icon, "sizes").unwrap_or_default(), icon.get("touch").and_then(Value::as_bool).unwrap_or(false))));
        self
    }

    /// Where the app of the page at `page` opens, and what it holds: as its site says, as long as
    /// the page the user is looking at is in it.
    pub fn place(&self, page: &str) -> Option<(String, String)> {
        let whole = whole_site(page)?;
        let scope = self.scope.clone().filter(|scope| scope_holds(scope, page));
        Some(match (&self.start, scope) {
            (Some(start), Some(scope)) if scope_holds(&scope, start) => (start.clone(), scope),
            _ => (page.to_string(), whole),
        })
    }

    /// The pictures to try, the best first: one made to be cut to a shape, then the largest.
    pub fn best_icons(&self) -> Vec<&IconAt> {
        let mut icons: Vec<&IconAt> = self.icons.iter().collect();
        icons.sort_by_key(|icon| {
            // One at any size is a drawing, which Windows reads only the simplest of.
            let side = if icon.side == u32::MAX { 1 } else { icon.side.min(ENOUGH) };
            std::cmp::Reverse((side >= 128 && icon.fills, side))
        });
        icons.dedup_by(|a, b| a.url == b.url);
        icons
    }
}

/// What the app of the page at `url` is called until its site says it: the part of its title that is
/// the site's own name, or the title when it is short, or the site's address.
pub fn name_of_page(title: &str, url: &str) -> String {
    let host = display_address(&whole_site(url).unwrap_or_default());
    let host = host.split(['/', ':']).next().unwrap_or_default();
    // "web.chat.example" is of "chat": the longest of what is before its ending.
    let labels: Vec<&str> = host.split('.').collect();
    let word = labels.iter().take(labels.len().saturating_sub(1).max(1)).max_by_key(|label| label.len()).copied().unwrap_or(host);
    let bare = |text: &str| text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let title = without_count(title).trim();
    let mut parts = vec![title];
    for end in [" - ", " – ", " — ", " | ", " · ", ": "] {
        parts = parts.into_iter().flat_map(|part| part.split(end)).collect();
    }
    let own = parts.into_iter().map(str::trim).find(|part| !part.is_empty() && bare(part) == bare(word));
    let short = Some(title).filter(|title| !title.is_empty() && title.chars().count() <= 24 && !title.contains("://"));
    own.or(short).and_then(tidy_name).unwrap_or_else(|| {
        let mut letters = word.chars();
        letters.next().map_or_else(|| host.to_string(), |first| first.to_uppercase().chain(letters).collect())
    })
}

/// The folder of `url`: all of it up to its last slash.
fn folder_of(url: &str) -> String {
    let end = url.find(['?', '#']).unwrap_or(url.len());
    let url = &url[..end];
    let from = url.find("://").map_or(0, |at| at + 3);
    match url[from..].rfind('/') {
        Some(at) => url[..=from + at].to_string(),
        None => format!("{url}/"),
    }
}

fn icon_of(icon: &Value, at: &str) -> Option<IconAt> {
    let purpose = text(icon, "purpose").unwrap_or_default().to_ascii_lowercase();
    let purposes: Vec<&str> = purpose.split_whitespace().collect();
    // One in a single colour is for other places.
    if purposes.contains(&"monochrome") && purposes.len() == 1 {
        return None;
    }
    let url = resolve(at, &text(icon, "src")?)?;
    Some(IconAt { url, side: greatest(&text(icon, "sizes").unwrap_or_default()), fills: purposes.contains(&"maskable") })
}

/// The icon a page has in its head (`link rel="apple-touch-icon"` and the like), whose address the
/// page made whole already.
pub fn icon_in_head(url: &str, sizes: &str, touch: bool) -> Option<IconAt> {
    origin_of(url)?;
    let side = greatest(sizes);
    // Apple's are 180 a side when nothing else is said, and square to the edges.
    Some(IconAt { url: url.to_string(), side: if touch && side == 0 { 180 } else { side }, fills: touch })
}

/// What an app's icon says it has for the user.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Badge {
    #[default]
    None,
    /// Something, it does not say how much.
    Dot,
    Count(u32),
}

impl Badge {
    /// What is written on the icon; empty for nothing and for a dot.
    pub fn words(self) -> String {
        match self {
            Self::None | Self::Dot => String::new(),
            Self::Count(n) if n > 99 => "99+".to_string(),
            Self::Count(n) => n.to_string(),
        }
    }
}

/// The count sites write in their title: "(3) Messages", "Inbox (12) - Mail", "(99+) News".
pub fn count_in_title(title: &str) -> Badge {
    let title = title.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '•' | '·' | '*' | '\u{200e}' | '\u{200f}'));
    let count = |text: &str| -> Option<u32> {
        let digits: String = text.trim().trim_end_matches('+').chars().filter(|c| !matches!(c, '.' | ',' | ' ' | '\u{a0}')).collect();
        (!digits.is_empty() && digits.len() <= 6 && digits.bytes().all(|b| b.is_ascii_digit())).then(|| digits.parse().ok()).flatten()
    };
    for (open, close) in [('(', ')'), ('[', ']')] {
        if let Some((inside, _)) = title.strip_prefix(open).and_then(|rest| rest.split_once(close))
            && let Some(n) = count(inside)
        {
            return if n == 0 { Badge::None } else { Badge::Count(n) };
        }
    }
    // Further on only where a name ends, and never a year.
    for (at, _) in title.match_indices(" (") {
        let Some((inside, rest)) = title[at + 2..].split_once(')') else {
            break;
        };
        let ends = rest.is_empty() || [" - ", " – ", " — ", " | ", " · "].iter().any(|end| rest.starts_with(end));
        if ends && inside.trim_end_matches('+').len() <= 3
            && let Some(n) = count(inside)
        {
            return if n == 0 { Badge::None } else { Badge::Count(n) };
        }
    }
    Badge::None
}

/// `title` without the count at its start, which the icon says.
pub fn without_count(title: &str) -> &str {
    let rest = title.trim_start().strip_prefix('(').and_then(|rest| rest.split_once(')'));
    match rest {
        Some((inside, rest)) if inside.trim_end_matches('+').bytes().all(|b| b.is_ascii_digit() || b == b'.' || b == b',') && !inside.is_empty() && !rest.trim().is_empty() => rest.trim_start(),
        _ => title,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, url: &str) -> WebApp {
        WebApp { name: name.into(), url: url.into(), scope: whole_site(url).unwrap(), ..WebApp::default() }
    }

    #[test]
    fn an_app_is_called_what_its_page_says_it_is() {
        let name = name_of_page;
        assert_eq!(name("(3) WhatsApp", "https://web.whatsapp.com/"), "WhatsApp");
        assert_eq!(name("Inbox (12) - me@mail.example - Mail", "https://mail.example/u/0"), "Mail");
        assert_eq!(name("A very long page about everything there is | News", "https://news.example/a"), "News");
        assert_eq!(name("A very long page about everything there is", "https://www.daily-news.example/a"), "Daily-news");
        assert_eq!(name("", "http://localhost:8080/chat"), "Localhost");
        assert_eq!(name("https://x.example/a", "https://x.example/a"), "X");
    }

    #[test]
    fn the_head_says_what_the_manifest_does_not() {
        let manifest = r#"{"name":"Chat","icons":[{"src":"/a.png","sizes":"96x96"}]}"#;
        let head = r##"{"name":"Other","color":"#ff0000","icons":[{"url":"https://chat.example/touch.png","sizes":"","touch":true},{"url":"data:image/png;base64,AA","sizes":"16x16"}]}"##;
        let offer = Offer::from_manifest(manifest, "https://chat.example/m.json", "https://chat.example/").unwrap().with_head(head);
        assert_eq!((offer.name.as_deref(), offer.color.is_some()), (Some("Chat"), true));
        assert_eq!(offer.best_icons()[0].url, "https://chat.example/touch.png");
        assert_eq!(Offer::default().with_head(head).name.as_deref(), Some("Other"));
        assert_eq!(Offer::default().with_head("nothing"), Offer::default());
    }

    #[test]
    fn an_id_is_never_given_twice() {
        let mut apps = WebApps::default();
        let first = apps.add(app("Chat", "https://chat.example/")).unwrap();
        let second = apps.add(app("Chat", "https://chat.example/")).unwrap();
        assert_eq!((first.as_str(), second.as_str()), ("a1", "a2"));
        assert_eq!(apps.get("a2").unwrap().name, "Chat 2", "their shortcuts are side by side");
        assert_eq!(apps.remove("a2").unwrap().id, "a2");
        assert_eq!(apps.gone, ["a2"]);
        let mut again = WebApps::from_json(&apps.to_json().unwrap()).unwrap();
        assert_eq!(again, apps);
        assert_eq!(again.add(app("Mail", "https://mail.example/")).unwrap(), "a3");
        // One Windows still knew, though no list has it.
        assert!(again.remove("a9").is_none() && again.remove("a9").is_none() && again.remove("../x").is_none());
        assert_eq!(again.gone, ["a2", "a9"]);
        again.count_from(12);
        assert_eq!(again.add(app("News", "https://news.example/")).unwrap(), "a13");
    }

    #[test]
    fn one_thing_that_does_not_read_takes_nothing_else_along() {
        let raw = r#"{"apps":[
            {"id":"a1","name":"Chat","url":"https://chat.example/","login":{"Room":"p1"},"zoom":"big","on_top":true},
            {"id":"a2","name":"Mail","url":"HTTPS://Mail.example/In"},
            7
        ],"last":"x","gone":[3]}"#;
        let apps = WebApps::from_json(raw).unwrap();
        assert_eq!(apps.apps.iter().map(|app| app.name.as_str()).collect::<Vec<_>>(), ["Chat", "Mail"]);
        assert_eq!((apps.apps[0].on_top, apps.apps[0].zoom, &apps.apps[0].login), (true, 1.0, &Login::default()));
        assert_eq!((apps.apps[1].url.as_str(), apps.last), ("https://Mail.example/In", 2));
        assert_eq!(crate::sonari::settings::site_key(&apps.apps[1].url).as_deref(), Some("mail.example"), "its data is told from the others'");
        assert_eq!((WebApps::from_json("{"), WebApps::from_json(r#"{"apps":{}}"#)), (None, None), "that is no list, and is not written over");
        assert_eq!(WebApps::from_json("{}"), Some(WebApps::default()));
    }

    #[test]
    fn a_file_of_nonsense_leaves_what_can_be_used() {
        let raw = r#"{"apps":[
            {"id":"a1","name":"Chat","url":"https://chat.example/x","scope":"https://other.example/","zoom":90.0,"login":{"Profile":"../p"},"keys":{"key":65}},
            {"id":"a1","name":"Twice","url":"https://chat.example/"},
            {"id":"../a2","name":"Out","url":"https://chat.example/"},
            {"id":"a3","name":" ","url":"https://chat.example/"},
            {"id":"a4","name":"File","url":"file:///c:/x"}
        ],"gone":["a1","a7","x"],"last":0}"#;
        let apps = WebApps::from_json(raw).unwrap();
        assert_eq!(apps.apps.len(), 1);
        let chat = &apps.apps[0];
        assert_eq!((chat.scope.as_str(), chat.zoom), ("https://chat.example/", 5.0));
        assert_eq!((&chat.login, chat.keys), (&Login::default(), None));
        assert!(chat.takes_links && chat.counts, "what an older file does not say is as it is for a new one");
        assert_eq!((apps.gone.as_slice(), apps.last), (["a7".to_string()].as_slice(), 7));
    }

    #[test]
    fn a_name_can_be_a_files() {
        assert_eq!(tidy_name("  Mail:  \"Work\"/Home?  ").as_deref(), Some("Mail Work Home"));
        assert_eq!(tidy_name("Dots...").as_deref(), Some("Dots"));
        assert_eq!(tidy_name(" /\\ "), None);
        assert_eq!(tidy_name(&"a".repeat(200)).unwrap().len(), LONGEST);
        let mut apps = WebApps::default();
        apps.add(app("Mail", "https://mail.example/"));
        let chat = apps.add(app("Chat", "https://chat.example/")).unwrap();
        assert_eq!(apps.rename(&chat, "mail").as_deref(), Some("mail 2"));
        assert_eq!(apps.rename(&chat, "Mail 2").as_deref(), Some("Mail 2"), "its own name is not another's");
        assert_eq!(apps.rename(&chat, "?"), None);
        assert_eq!(tidy_name("Chat\u{202E}gpj.exe").as_deref(), Some("Chatgpj.exe"));
        // Two names Windows takes for the same file.
        assert_eq!(apps.rename(&chat, "\u{c9}cole").as_deref(), Some("\u{c9}cole"));
        assert_eq!(apps.free_name("\u{e9}cole"), "\u{e9}cole 2");
        let long = "b".repeat(LONGEST);
        apps.add(app(&long, "https://long.example/"));
        let second = apps.add(app(&long, "https://long.example/")).unwrap();
        let name = apps.get(&second).unwrap().name.clone();
        assert!(name.ends_with("b 2") && name.len() == LONGEST);
        assert_eq!(WebApps::from_json(&apps.to_json().unwrap()).unwrap().get(&second).unwrap().name, name, "it is the same when it is read again");
    }

    #[test]
    fn the_scope_is_a_site_and_a_folder() {
        assert!(scope_holds("https://a.example/", "https://a.example/x?y#z"));
        assert!(scope_holds("https://www.a.example/", "https://a.example"));
        assert!(!scope_holds("https://a.example/", "http://a.example/"));
        assert!(!scope_holds("https://a.example/", "https://b.a.example/"));
        assert!(!scope_holds("https://a.example/", "https://a.example.evil.example/"));
        assert!(scope_holds("https://a.example/app", "https://a.example/app"));
        assert!(scope_holds("https://a.example/app/", "https://a.example/app"));
        assert!(scope_holds("https://a.example/app", "https://a.example/app/1"));
        assert!(!scope_holds("https://a.example/app", "https://a.example/apple"));
        assert!(!scope_holds("https://a.example/", "about:blank"));
        assert!(scope_holds("http://127.0.0.1:8080/", "http://127.0.0.1:8080/x"));
        assert!(!scope_holds("http://127.0.0.1:8080/", "http://127.0.0.1:8081/x"));
    }

    #[test]
    fn a_link_out_of_the_app_goes_to_sonari_and_signing_in_does_not() {
        let app = app("Mail", "https://mail.example/inbox");
        let asked = Going { asked: true, ..Going::default() };
        let here = "https://mail.example/inbox";
        assert!(leaves(&app, here, "https://news.example/story", asked));
        assert!(!leaves(&app, here, "https://mail.example/sent", asked));
        assert!(!leaves(&app, here, "https://news.example/story", Going::default()), "the page went by itself");
        let sent = |pressed: &'static str| Going { asked: true, sent_on: true, pressed: Some(pressed) };
        assert!(!leaves(&app, here, "https://news.example/", Going { asked: true, sent_on: true, pressed: None }));
        assert!(!leaves(&app, here, "https://company.example/start", sent("https://mail.example/sso")), "a way to sign in nobody knows");
        assert!(leaves(&app, here, "https://www.news.example/a", sent("https://mail.example/go?u=https%3A%2F%2Fnews.example%2Fa&s=1")));
        assert!(leaves(&app, here, "https://news.example/a", sent("https://mail.example/go?u=https://news.example/a")));
        assert!(!leaves(&app, here, "https://news.example/a", sent("https://mail.example/go?u=https://news.example.evil.example/a")));
        assert!(!leaves(&app, here, "https://accounts.google.com/", sent("https://mail.example/go?u=https://accounts.google.com/")));
        assert!(!leaves(&app, here, "https://accounts.google.com/o/oauth2/v2/auth?client_id=1", asked));
        assert!(!leaves(&app, "https://accounts.google.com/x", "https://consent.example/", asked), "on the way back");
        assert!(!leaves(&app, here, "mailto:a@b.example", asked), "not a page at all");
    }

    #[test]
    fn a_page_of_another_site_says_whose_it_is() {
        let app = WebApp { scope: "https://mail.example/in/".into(), ..app("Mail", "https://mail.example/in/") };
        assert_eq!(app.foreign_site("https://mail.example/out"), None);
        assert_eq!(app.foreign_site("https://www.mail.example"), None);
        assert_eq!(app.foreign_site("about:blank"), None);
        assert_eq!(app.foreign_site("https://a@Accounts.example:8443/x?y").as_deref(), Some("accounts.example:8443"));
        assert!(app.is_of_site("https://mail.example") && !app.is_of_site("http://mail.example") && !app.is_of_site(""));
    }

    #[test]
    fn pages_to_sign_in_at_are_told() {
        for url in [
            "https://accounts.google.com/v3/signin",
            "https://github.com/login/oauth/authorize?client_id=x",
            "https://www.facebook.com/v18.0/dialog/oauth?client_id=1&redirect_uri=x",
            "https://company.example/adfs?SAMLRequest=abc",
            "https://login.company.example/",
            "https://auth.company.example/oauth/authorize",
        ] {
            assert!(signs_in(url), "{url}");
        }
        for url in ["https://news.example/login-is-broken", "https://github.com/rust-lang", "https://id.example/article", "https://example.com/?client_id=1", "about:blank"] {
            assert!(!signs_in(url), "{url}");
        }
    }

    #[test]
    fn a_pop_up_stays_with_the_app_that_asked() {
        let app = app("Mail", "https://mail.example/");
        assert_eq!(new_window(&app, "https://news.example/", false), NewWindow::Sonari);
        assert_eq!(new_window(&app, "https://news.example/", true), NewWindow::WithApp);
        assert_eq!(new_window(&app, "https://mail.example/compose", false), NewWindow::WithApp);
        assert_eq!(new_window(&app, "about:blank", false), NewWindow::WithApp);
        assert_eq!(new_window(&app, "https://accounts.google.com/", false), NewWindow::WithApp);
    }

    #[test]
    fn links_open_in_the_app_that_says_the_most_of_them() {
        let mut apps = WebApps::default();
        apps.add(app("Docs", "https://docs.example/"));
        apps.add(WebApp { scope: "https://docs.example/sheets/".into(), ..app("Sheets", "https://docs.example/sheets/") });
        apps.add(WebApp { login: Login::Own, ..app("Docs of mine", "https://docs.example/") });
        apps.add(WebApp { login: Login::Profile("p1".into()), ..app("Work", "https://work.example/") });
        apps.add(WebApp { takes_links: false, ..app("Quiet", "https://quiet.example/") });
        let name = |url: &str, profile: Option<&str>| apps.for_link(url, profile).map(|app| app.name.clone());
        assert_eq!(name("https://docs.example/sheets/1", Some(FIRST)).as_deref(), Some("Sheets"));
        assert_eq!(name("https://docs.example/1", Some(FIRST)).as_deref(), Some("Docs"));
        assert_eq!(name("https://docs.example/1", Some("p1")).as_deref(), Some("Docs of mine"));
        assert_eq!(name("https://work.example/", Some(FIRST)), None, "another profile's");
        assert_eq!(name("https://work.example/", None).as_deref(), Some("Work"));
        assert_eq!(name("https://quiet.example/", None), None);
        assert!(apps.profile_gone("p1") && !apps.profile_gone("p1"));
        assert_eq!(apps.of_page("https://docs.example/sheets/").count(), 3);
    }

    #[test]
    fn a_manifest_says_what_its_app_is() {
        let json = r##"{"name":"Example Mail","short_name":"Mail","start_url":"/app/?source=pwa","theme_color":"#102030",
            "icons":[{"src":"i/192.png","sizes":"192x192"},{"src":"i/512.png","sizes":"512x512"},
                {"src":"i/mask.png","sizes":"512x512","purpose":"maskable"},{"src":"i/one.svg","sizes":"any","purpose":"monochrome"},
                {"src":"i/any.svg","sizes":"any"}],
            "shortcuts":[{"name":"New message","url":"compose"},{"name":"Out","url":"https://evil.example/"}]}"##;
        let offer = Offer::from_manifest(json, "https://mail.example/static/manifest.json", "https://mail.example/app/inbox").unwrap();
        assert_eq!((offer.name.as_deref(), offer.color), (Some("Mail"), Some(0xFF10_2030)));
        assert_eq!(offer.place("https://mail.example/app/inbox"), Some(("https://mail.example/app/?source=pwa".into(), "https://mail.example/app/".into())));
        // Another page of the same site is not that app.
        assert_eq!(offer.place("https://mail.example/help"), Some(("https://mail.example/help".into(), "https://mail.example/".into())));
        let urls: Vec<&str> = offer.best_icons().iter().map(|icon| icon.url.rsplit('/').next().unwrap()).collect();
        assert_eq!(urls, ["mask.png", "512.png", "192.png", "any.svg"]);
        assert_eq!(offer.shortcuts, [Shortcut { name: "New message".into(), url: "https://mail.example/static/compose".into() }]);
        assert_eq!(Offer::from_manifest("[]", "https://a.example/m", "https://a.example/"), None);
        assert_eq!(Offer::from_manifest("not json", "https://a.example/m", "https://a.example/"), None);
    }

    #[test]
    fn a_manifest_of_another_site_moves_nothing() {
        let json = r#"{"name":"Bank","start_url":"https://bank.example/","scope":"https://bank.example/"}"#;
        let offer = Offer::from_manifest(json, "https://cdn.example/m.json", "https://shop.example/x").unwrap();
        assert_eq!((offer.start.clone(), offer.scope.clone()), (None, None));
        assert_eq!(offer.place("https://shop.example/x"), Some(("https://shop.example/x".into(), "https://shop.example/".into())));
    }

    #[test]
    fn the_icons_in_the_head_say_their_size() {
        let touch = icon_in_head("https://a.example/t.png", "", true).unwrap();
        assert_eq!((touch.side, touch.fills), (180, true));
        assert_eq!(icon_in_head("https://a.example/i.png", "16x16 96x96", false).unwrap().side, 96);
        assert_eq!(icon_in_head("data:image/png;base64,x", "", false), None);
    }

    #[test]
    fn the_count_is_read_from_the_title() {
        for (title, count) in [
            ("(3) WhatsApp", 3),
            ("(99+) News", 99),
            ("Inbox (12) - me@mail.example - Mail", 12),
            ("Inbox (4)", 4),
            ("• [7] Chat", 7),
            ("(1,204) Mail", 1204),
            ("WhatsApp", 0),
            ("(0) WhatsApp", 0),
            ("The Film (1999) - Reviews", 0),
            ("Rust (language) - Wiki", 0),
            ("f(3) of x", 0),
        ] {
            let expected = if count == 0 { Badge::None } else { Badge::Count(count) };
            assert_eq!(count_in_title(title), expected, "{title}");
        }
        assert_eq!((Badge::Count(100).words(), Badge::Count(99).words(), Badge::Dot.words()), ("99+".into(), "99".into(), String::new()));
        assert_eq!(without_count("(3) WhatsApp"), "WhatsApp");
        assert_eq!(without_count("(3)"), "(3)");
        assert_eq!(without_count("(Film) Reviews"), "(Film) Reviews");
    }

    #[test]
    fn the_keys_that_call_it_are_nobodys_typing() {
        let keys = |ctrl, alt, shift, key| CallKeys { ctrl, alt, shift, key };
        assert!(keys(true, true, false, 0x57).is_fit());
        assert!(keys(false, true, false, 0x31).is_fit());
        assert!(keys(true, false, true, 0x57).is_fit());
        assert!(!keys(true, false, false, 0x43).is_fit(), "Ctrl+C is every program's");
        assert!(!keys(false, false, true, 0x41).is_fit(), "a capital letter");
        assert!(!keys(false, true, false, 0x73).is_fit(), "Alt+F4");
        assert!(!keys(true, true, false, 0x20).is_fit());
        assert_eq!((keys(true, true, false, 0x57).key_name(), keys(true, false, false, 0x74).key_name()), ("W".into(), "F5".into()));
    }

    #[test]
    fn windows_knows_each_by_its_own_name() {
        assert_eq!(id_of_windows(&windows_id("a12")), Some("a12"));
        assert_eq!(id_of_windows("Mako.Sonari"), None);
        assert_eq!(id_of_windows("Mako.Sonari.App.x"), None);
        assert_eq!(app("A", "https://a.example/").engine_name(), None);
        let own = WebApp { id: "a3".into(), login: Login::Own, ..app("A", "https://a.example/") };
        assert_eq!((own.engine_name().as_deref(), own.profile()), (Some("mako-a3"), FIRST));
    }
}
